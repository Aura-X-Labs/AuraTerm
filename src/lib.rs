pub use auraterm_protocols::{connection_test, rfc2217, serial_params, telnet_codec as util};

pub const APP_ID: &str = if transport::MAC_SANDBOX {
    "com.auraxlabs.auraterm"
} else {
    "com.auraxlab.auraterm"
};

pub mod layout;
#[cfg(feature = "workflows")]
pub mod migration;
pub mod profile;
pub mod session;
#[cfg(feature = "ssh")]
pub mod ssh;
pub mod transport;
pub mod workspace;

#[rustfmt::skip]
#[allow(dead_code, clippy::collapsible_if)]
pub mod serial_link;

#[cfg(feature = "workflows")]
pub mod workflows;

/// Recover a poisoned in-memory lock during unwinding. Authorization and
/// credential stores which need to fail closed handle lock errors separately.
pub trait MutexExt<T> {
    fn lock_recover(&self) -> std::sync::MutexGuard<'_, T>;
}
impl<T> MutexExt<T> for std::sync::Mutex<T> {
    fn lock_recover(&self) -> std::sync::MutexGuard<'_, T> {
        self.lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}
