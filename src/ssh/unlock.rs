//! Opt-in unlock of the read-only legacy store. Only the default workspace
//! gets an OS credential entry. Imports and isolated profiles use memory only.
use auraterm_services::encryption::MasterPasswordState;
use std::path::Path;
use zeroize::Zeroizing;

#[derive(Default)]
pub struct MasterUnlock {
    session: MasterPasswordState,
    locked: std::sync::atomic::AtomicBool,
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    device: Option<device::Device>,
}

impl MasterUnlock {
    #[cfg(all(test, any(target_os = "macos", target_os = "windows")))]
    pub(super) fn simulated(profile: &Path, entry: std::sync::Arc<keyring::Entry>) -> Self {
        Self {
            locked: Default::default(),
            session: Default::default(),
            device: Some(device::Device::with_entry(profile, entry)),
        }
    }

    pub fn lock(&self) {
        self.locked
            .store(true, std::sync::atomic::Ordering::Release);
        self.session.clear();
        auraterm_services::encryption::clear_kdf_cache();
    }
    pub(super) fn session_password(&self) -> Option<Zeroizing<String>> {
        self.session.get().ok()
    }
    pub fn for_native_profile(_profile: &Path) -> Self {
        Self {
            locked: Default::default(),
            session: Default::default(),
            #[cfg(any(target_os = "macos", target_os = "windows"))]
            device: device::Device::new(&_profile.with_added_extension("native"), true),
        }
    }
    pub fn for_default_profile(_profile: &Path) -> Self {
        Self {
            locked: Default::default(),
            session: MasterPasswordState::default(),
            #[cfg(any(target_os = "macos", target_os = "windows"))]
            device: device::Device::new(_profile, false),
        }
    }

    /// None hides the option where no native credential manager is available.
    pub fn enabled(&self) -> Option<bool> {
        #[cfg(any(target_os = "macos", target_os = "windows"))]
        if let Some(device) = &self.device {
            return Some(device.enabled());
        }
        None
    }

    /// OS credential manager calls may require user interaction. Run off the UI thread.
    pub fn set_enabled(&self, _enabled: bool) -> Result<(), &'static str> {
        #[cfg(any(target_os = "macos", target_os = "windows"))]
        if let Some(device) = &self.device {
            return device.set_enabled(_enabled, &self.session);
        }
        Err("System credential storage unavailable")
    }

    pub(super) fn candidate(&self) -> Option<Zeroizing<String>> {
        if self.locked.load(std::sync::atomic::Ordering::Acquire) {
            return None;
        }
        if let Ok(password) = self.session.get() {
            return Some(password);
        }
        #[cfg(any(target_os = "macos", target_os = "windows"))]
        if let Some(device) = &self.device {
            return device.load();
        }
        None
    }

    /// Called only after authenticated decryption of credentials.enc succeeded.
    pub(super) fn verified(&self, password: &str, _entered: bool) -> Result<(), &'static str> {
        self.session.set(password.to_owned());
        self.locked
            .store(false, std::sync::atomic::Ordering::Release);
        #[cfg(any(target_os = "macos", target_os = "windows"))]
        if _entered && let Some(device) = &self.device {
            device.remember(password)?;
        }
        Ok(())
    }
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
mod device {
    use super::*;
    use keyring::Entry;
    use std::{
        fs,
        path::PathBuf,
        sync::{
            Arc, Mutex,
            atomic::{AtomicBool, Ordering},
        },
    };

    const WRITE_ERROR: &str = "Could not save master password in system credential storage";
    const PREF_ERROR: &str = "Could not save auto-unlock preference";

    pub(super) struct Device {
        entry: Arc<Entry>,
        preference: PathBuf,
        enabled: AtomicBool,
        // Serialize changes with unlocks from simultaneous SSH connections.
        access: Mutex<()>,
    }

    impl Device {
        pub(super) fn new(profile: &Path, native: bool) -> Option<Self> {
            // Never replace or delete 0.4.2's own keychain entry.
            let account = if crate::transport::MAC_SANDBOX {
                "store-legacy-master"
            } else {
                "desktop-legacy-master"
            };
            let entry = Entry::new(
                if native {
                    "AuraTerm Native Vault"
                } else {
                    "AuraTerm Native"
                },
                account,
            )
            .ok()?;
            Some(Self::with_entry(profile, Arc::new(entry)))
        }

        pub(super) fn with_entry(profile: &Path, entry: Arc<Entry>) -> Self {
            let preference = profile.with_added_extension("ssh").join("auto-unlock");
            let enabled = fs::read_to_string(&preference).is_ok_and(|v| v == "enabled");
            Self {
                entry,
                preference,
                enabled: AtomicBool::new(enabled),
                access: Mutex::new(()),
            }
        }

        pub(super) fn enabled(&self) -> bool {
            self.enabled.load(Ordering::Acquire)
        }

        pub(super) fn load(&self) -> Option<Zeroizing<String>> {
            let _guard = self.access.lock().ok()?;
            if !self.enabled() {
                return None;
            }
            self.entry.get_password().ok().map(Zeroizing::new)
        }

        pub(super) fn remember(&self, password: &str) -> Result<(), &'static str> {
            let _guard = self.access.lock().map_err(|_| WRITE_ERROR)?;
            if self.enabled() {
                self.entry.set_password(password).map_err(|_| WRITE_ERROR)?;
            }
            Ok(())
        }

        pub(super) fn set_enabled(
            &self,
            enabled: bool,
            session: &MasterPasswordState,
        ) -> Result<(), &'static str> {
            let _guard = self.access.lock().map_err(|_| PREF_ERROR)?;
            if enabled {
                fs::create_dir_all(self.preference.parent().ok_or(PREF_ERROR)?)
                    .map_err(|_| PREF_ERROR)?;
                auraterm_services::util::write_private_atomic(&self.preference, b"enabled")
                    .map_err(|_| PREF_ERROR)?;
                if let Ok(password) = session.get()
                    && self.entry.set_password(&password).is_err()
                {
                    let _ = fs::remove_file(&self.preference);
                    return Err(WRITE_ERROR);
                }
            } else {
                match self.entry.delete_credential() {
                    Ok(()) | Err(keyring::Error::NoEntry) => {}
                    Err(_) => {
                        return Err(
                            "Could not remove master password from system credential storage",
                        );
                    }
                }
                session.clear();
                auraterm_services::encryption::clear_kdf_cache();
                if let Err(e) = fs::remove_file(&self.preference)
                    && e.kind() != std::io::ErrorKind::NotFound
                {
                    return Err(PREF_ERROR);
                }
            }
            self.enabled.store(enabled, Ordering::Release);
            Ok(())
        }
    }
}

#[cfg(all(test, any(target_os = "macos", target_os = "windows")))]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn enable_after_unlock_persists_only_the_flag_and_disable_forgets_both_caches() {
        let tmp = tempfile::tempdir().unwrap();
        let profile = tmp.path().join("default.json");
        let entry = Arc::new(keyring::Entry::new_with_credential(Box::<
            keyring::mock::MockCredential,
        >::default()));
        let fresh = || MasterUnlock::simulated(&profile, entry.clone());
        let unlock = fresh();
        assert_eq!(unlock.enabled(), Some(false));
        unlock.verified(" sample ", true).unwrap();
        assert!(fresh().candidate().is_none());
        unlock.set_enabled(true).unwrap();
        assert_eq!(
            std::fs::read(profile.with_added_extension("ssh").join("auto-unlock")).unwrap(),
            b"enabled"
        );
        assert_eq!(fresh().candidate().unwrap().as_str(), " sample ");
        unlock.set_enabled(false).unwrap();
        assert!(unlock.candidate().is_none());
        assert!(matches!(entry.get_password(), Err(keyring::Error::NoEntry)));
        assert_eq!(fresh().enabled(), Some(false));
        assert_eq!(MasterUnlock::default().enabled(), None);
    }
}
