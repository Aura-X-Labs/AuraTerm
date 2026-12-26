#[path = "../../src-tauri/src/zmodem/detector.rs"]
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
#[path = "../../src-tauri/src/connection_test.rs"]
pub mod connection_test;

#[rustfmt::skip]
#[path = "../../src-tauri/src/serial_link.rs"]
// Shared with the edition 2021 client, which cannot use let chains.
#[allow(dead_code, clippy::collapsible_if)]
pub mod serial_link;

#[rustfmt::skip]
#[path = "../../src-tauri/src/serial_params.rs"]
pub mod serial_params;

#[rustfmt::skip]
#[path = "../../src-tauri/src/rfc2217.rs"]
#[allow(clippy::collapsible_if)]
pub mod rfc2217;

#[rustfmt::skip]
#[path = "../../src-tauri/src/telnet_codec.rs"]
#[allow(clippy::collapsible_if)]
pub mod util;

#[cfg(feature = "workflows")]
pub mod workflows;
