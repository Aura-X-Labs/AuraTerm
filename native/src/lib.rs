#[path = "../../src-tauri/src/zmodem/detector.rs"]
mod detector;
pub mod session;
#[cfg(feature = "ssh")]
pub mod ssh;
pub mod workspace;
