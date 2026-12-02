#![forbid(unsafe_code)]
#![warn(clippy::all)]
#![warn(rust_2018_idioms)]
#![warn(rust_2024_compatibility)]
#![warn(deprecated_safe)]

//! Shared library: config, status model and the LIFX LAN client.

pub mod config;
pub mod mac;
pub mod status;

pub use config::Config;
pub use mac::Mac;
pub use status::StatusRef;

/// Errors callers need to branch on (e.g. the CLI's exit code).
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("config error: {0}")]
    Config(String),
}
