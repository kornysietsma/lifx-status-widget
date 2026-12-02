#![forbid(unsafe_code)]
#![warn(clippy::all)]
#![warn(rust_2018_idioms)]
#![warn(rust_2024_compatibility)]
#![warn(deprecated_safe)]

//! Shared library: config, status model and the LIFX LAN client.

pub mod client;
pub mod color;
pub mod config;
pub mod config_write;
pub mod mac;
pub mod protocol;
pub mod status;

pub use client::{Bulb, BulbState, Client, ClientOptions, Device, Target};
pub use color::Hsbk;
pub use config::Config;
pub use mac::Mac;
pub use status::{Matched, StatusRef, match_state};

/// Errors callers need to branch on (e.g. the CLI's exit code).
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("config error: {0}")]
    Config(String),
    /// The bulb didn't answer, even after searching for it by MAC.
    #[error("bulb unreachable: {0}")]
    Unreachable(String),
    #[error("network error: {0}")]
    Io(String),
    /// Failed to encode a packet (should not happen in practice).
    #[error("protocol error: {0}")]
    Protocol(String),
}
