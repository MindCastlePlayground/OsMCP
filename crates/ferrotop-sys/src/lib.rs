//! Memory-only subset of Freeflite/Ferrotop 775e0b4 (MIT).
//! The process parser skips thread arrays. There are no process-control or driver APIs.
#![cfg(windows)]
mod buffer;
mod error;
pub mod hardware;
mod ntapi;
pub mod process;
pub use error::{Error, Result};
pub mod pool;
