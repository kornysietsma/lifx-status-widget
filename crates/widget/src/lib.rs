#![forbid(unsafe_code)]
#![warn(clippy::all)]
#![warn(rust_2018_idioms)]
#![warn(rust_2024_compatibility)]
#![warn(deprecated_safe)]

//! The widget's pure, testable logic. `main.rs` holds the macOS event loop
//! and tray plumbing; everything that makes a decision lives here.

pub mod icon;
pub mod menu;
pub mod timer;
pub mod worker;
