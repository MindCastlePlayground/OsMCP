pub mod app;
pub mod cloud;
pub mod fx;
pub mod home;
#[cfg(windows)]
pub mod memory;
#[cfg(windows)]
pub mod admin;
#[cfg(windows)]
pub mod performance;
pub mod integration;
pub mod modals;
pub mod placement;
pub mod shader;
pub mod sunburst;
pub mod theme;
pub mod view;
pub mod widgets;
pub mod debug;
pub mod dupes;
#[cfg(target_os = "macos")]
pub mod macos;
pub mod director;
pub mod treemap;

pub const DESKTOP_VERSION: &str = match option_env!("OSMCP_VERSION") {
    Some(version) => version,
    None => env!("CARGO_PKG_VERSION"),
};
