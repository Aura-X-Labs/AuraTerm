use super::{
    Auth, BookmarkLogin, CredentialSecret, CredentialStore, Route, Zeroizing, binding, device_key,
    encryption, read,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PasswordSource {
    Native,
    Legacy,
}

#[derive(Debug, PartialEq, Eq)]
pub enum PasswordError {
    Missing,
    Unavailable,
    MasterRequired(PasswordSource),
    DeviceDenied,
    DeviceUnsupported,
}

use PasswordError::*;

impl BookmarkLogin {
    /// Reveal only the selected target. Always require fresh authentication.
    /// The device prompt and password verification must run off the UI thread.
    pub fn view_password(
        &self,
        route: &Route,
        master: Option<(PasswordSource, &str)>,
        reason: &str,
    ) -> Result<(Zeroizing<String>, Option<&'static str>), PasswordError> {
        self.view_with(route, master, || authenticate_device(reason))
    }

    pub(super) fn view_with(
        &self,
        route: &Route,
        master: Option<(PasswordSource, &str)>,
        authenticate: impl FnOnce() -> Result<(), PasswordError>,
    ) -> Result<(Zeroizing<String>, Option<&'static str>), PasswordError> {
        use PasswordSource::*;
        if self.id.is_empty()
            || route.validate().is_err()
            || route.hosts().any(|h| h.host_fingerprint.is_empty())
        {
            return Err(Unavailable);
        }
        if !matches!(route.target.auth_type, Auth::Password | Auth::KeyPassword) {
            return Err(Missing);
        }
        let supplied = |source| {
            master
                .filter(|(s, p)| *s == source && !p.is_empty())
                .map(|(_, p)| p)
                .ok_or(MasterRequired(source))
        };
        if self.file().try_exists().map_err(|_| Unavailable)? {
            let key = self.vault.view_key(supplied(Native).ok(), authenticate)?;
            let store = self.local_with_key(&key).map_err(|_| Unavailable)?;
            return target_password(store, &binding(&self.id, route, route.jump_hosts.len()))
                .map(|p| (p, None));
        }

        let dir = self.legacy.as_deref().ok_or(Missing)?;
        let file = dir.join("credentials.enc");
        if !file.try_exists().map_err(|_| Unavailable)? {
            return Err(Missing);
        }
        let source = self
            .legacy_source(dir, route)
            .map_err(|_| Unavailable)?
            .ok_or(Missing)?;
        let bytes = read(&file).map_err(|_| Unavailable)?;
        let protected = encryption::requires_master_password(&bytes).map_err(|_| Unavailable)?;
        let secret = if protected {
            CredentialSecret::Password(Zeroizing::new(supplied(Legacy)?.to_owned()))
        } else {
            authenticate()?;
            CredentialSecret::LocalKey(device_key(dir).map_err(|_| Unavailable)?)
        };
        let (store, _) = encryption::decode_store(&bytes, &secret).map_err(|_| {
            if protected {
                MasterRequired(Legacy)
            } else {
                Unavailable
            }
        })?;
        let record = self
            .legacy_record(&store)
            .map_err(|_| Unavailable)?
            .ok_or(Missing)?;
        let legacy_master = match &secret {
            CredentialSecret::Password(password) => Some(password.as_str()),
            CredentialSecret::LocalKey(_) => None,
        };
        let message = match self.migrate_one(route, &source, record, legacy_master) {
            Ok(true) => Some("SSH passwords migrated for this bookmark"),
            Ok(false) => None,
            Err(()) => Some("Migrate SSH passwords in Settings → Security"),
        };
        target_password(store, &self.id).map(|p| (p, message))
    }
}

fn target_password(
    mut store: CredentialStore,
    id: &str,
) -> Result<Zeroizing<String>, PasswordError> {
    let mut matches = store
        .credentials
        .iter_mut()
        .filter(|c| c.connection_id == id);
    let entry = matches.next().ok_or(Missing)?;
    if matches.next().is_some() {
        return Err(Unavailable);
    }
    entry
        .password
        .take()
        .map(Zeroizing::new)
        .filter(|p| !p.is_empty())
        .ok_or(Missing)
}

#[cfg(not(target_os = "macos"))]
fn authenticate_device(_: &str) -> Result<(), PasswordError> {
    Err(DeviceUnsupported)
}

#[cfg(target_os = "macos")]
fn authenticate_device(reason: &str) -> Result<(), PasswordError> {
    use objc2::runtime::Bool;
    use objc2_foundation::{NSError, NSString};
    use objc2_local_authentication::{LAContext, LAPolicy};
    let (tx, rx) = std::sync::mpsc::channel();
    let reply = block2::RcBlock::new(move |ok: Bool, _: *mut NSError| {
        let _ = tx.send(ok.as_bool());
    });
    // SAFETY: The block captures only a thread-safe Sender and never accesses the error pointer.
    unsafe {
        let context = LAContext::new();
        context.evaluatePolicy_localizedReason_reply(
            LAPolicy::DeviceOwnerAuthentication,
            &NSString::from_str(reason),
            &reply,
        );
        let result = rx.recv_timeout(std::time::Duration::from_secs(60));
        context.invalidate();
        if result == Ok(true) {
            Ok(())
        } else {
            Err(DeviceDenied)
        }
    }
}
