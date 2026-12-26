#![cfg(windows)]
pub mod cpu;
pub mod gpu;
pub mod deep;
pub mod pages;
mod diff;
mod snapshot;
pub use diff::*;
pub use snapshot::*;

/// Raw kernel pool tags and their current byte counts.
pub use ferrotop_sys::pool::PoolTag;

pub fn pool_tags() -> Result<Vec<PoolTag>, String> {
    ferrotop_sys::pool::pool_tags().map_err(|error| error.to_string())
}
