//! Protocol types and codecs shared by the terminal and the in-process services.

pub mod connection_test;
pub mod openssh;
pub mod rfc2217;
pub mod serial_params;
#[cfg(feature = "ssh")]
pub mod ssh_agent;
#[cfg(feature = "ssh")]
pub mod ssh_auth;
pub mod telnet_codec;
pub mod zmodem;
