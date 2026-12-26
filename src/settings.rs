use serde::{Deserialize, Serialize};
use std::path::PathBuf;

pub fn home_dir() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        std::env::var_os("USERPROFILE").map(PathBuf::from)
    }
    #[cfg(not(windows))]
    {
        std::env::var_os("HOME").map(PathBuf::from)
    }
}

/// A config folder chosen by the user instead of the system one:
/// `SQUIRRELDISK_CONFIG_DIR`, or a `portable` folder next to the executable
/// (next to the AppImage file, not inside its mount).
pub fn portable_dir() -> Option<PathBuf> {
    if let Some(d) = std::env::var_os("SQUIRRELDISK_CONFIG_DIR").filter(|d| !d.is_empty()) {
        return Some(PathBuf::from(d));
    }
    let exe = std::env::var_os("APPIMAGE").map(PathBuf::from).filter(|p| crate::scan::ensure_local(p).is_ok() && p.is_file()).or_else(|| std::env::current_exe().ok())?;
    exe.parent().map(|d| d.join("portable")).filter(|d| crate::scan::ensure_local(d).is_ok() && d.is_dir())
}

pub fn config_dir() -> Option<PathBuf> {
    if let Some(d) = portable_dir() {
        return Some(d);
    }
    #[cfg(target_os = "macos")]
    {
        home_dir().map(|h| h.join("Library/Application Support/SquirrelDisk Local"))
    }
    #[cfg(windows)]
    {
        std::env::var_os("LOCALAPPDATA").map(|a| PathBuf::from(a).join("SquirrelDiskLocal"))
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| home_dir().map(|h| h.join(".config")))
            .map(|c| c.join("squirreldisk-local"))
    }
}

/// A profile can live on a network share. Validate existing ancestors, even
/// for files the application has yet to create, before reading or writing.
pub fn local_config_path(name: &str) -> Option<PathBuf> {
    let path = config_dir()?.join(name);
    is_local_destination(&path).then_some(path)
}

pub fn is_local_destination(path: &std::path::Path) -> bool {
    let Ok(boundary) = crate::scan::offline::Boundary::new() else { return false };
    let Ok(path) = std::path::absolute(path) else { return false };
    if path.components().any(|c| c == std::path::Component::ParentDir) {
        return false;
    }
    // A missing component is safe only when its entire parent chain was
    // validated. Permission failures and inaccessible mounts are not "missing".
    boundary.resolve(&path).is_ok() || path.ancestors().any(|p| boundary.entry_missing(p))
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(default)]
pub struct Settings {
    pub theme: String,
    /// "auto" (follow the system) or a language code.
    pub language: String,
    pub sound: bool,
    pub volume: f32,
    pub shader_fx: bool,
    pub rings: usize,
    /// "sunburst" (default), "pie", "donut" or "treemap".
    pub chart_style: String,
    /// The memory cards share their own "trend", "pie" or "donut" mode.
    pub memory_chart: String,
    #[cfg(windows)]
    pub start_as_admin: bool,
    pub watch_fs: bool,
    pub ssh_history: Vec<String>,
    pub backup_folder: Option<String>,
    pub backup_remote: Option<String>,
    /// "Scan with SquirrelDisk" in the file manager's menu for folders.
    pub folder_menu: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            theme: "Hazelnut".into(),
            language: "auto".into(),
            sound: false,
            volume: 0.6,
            shader_fx: true,
            rings: 6,
            chart_style: "sunburst".into(),
            memory_chart: "trend".into(),
            #[cfg(windows)]
            start_as_admin: false,
            watch_fs: true,
            ssh_history: Vec::new(),
            backup_folder: None,
            backup_remote: None,
            folder_menu: false,
        }
    }
}

impl Settings {
    fn path() -> Option<PathBuf> {
        local_config_path("settings.json")
    }

    pub fn load() -> Settings {
        Self::path()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) {
        let _ = self.try_save();
    }

    pub fn try_save(&self) -> std::io::Result<()> {
        if crate::scan::demo::enabled() {
            return Ok(()); // demo recordings must not touch the user's settings
        }
        let p = Self::path().ok_or_else(|| std::io::Error::other("Settings path is unavailable"))?;
        if let Some(d) = p.parent() {
            std::fs::create_dir_all(d)?;
        }
        std::fs::write(p, serde_json::to_string_pretty(self)?)
    }
}
