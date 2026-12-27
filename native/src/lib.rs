#[path = "../services/src/zmodem/detector.rs"]
mod detector;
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
#[path = "../services/src/connection_test.rs"]
pub mod connection_test;

#[rustfmt::skip]
#[allow(dead_code, clippy::collapsible_if)]
pub mod serial_link;

#[rustfmt::skip]
#[path = "../services/src/serial_params.rs"]
pub mod serial_params;

#[rustfmt::skip]
#[path = "../services/src/rfc2217.rs"]
#[allow(clippy::collapsible_if)]
pub mod rfc2217;

#[rustfmt::skip]
#[path = "../services/src/telnet_codec.rs"]
#[allow(clippy::collapsible_if)]
pub mod util;

#[cfg(feature = "workflows")]
pub mod workflows;
