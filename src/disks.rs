//! Lists the mounted volumes worth scanning.

use std::path::Path;

#[derive(Clone, Debug, PartialEq)]
pub struct Volume {
    pub name: String,
    pub mount: String,
    pub total: u64,
    pub available: u64,
    pub removable: bool,
    pub fs: String,
    pub is_boot: bool,
}

impl Volume {
    pub fn used(&self) -> u64 {
        self.total.saturating_sub(self.available)
    }
    pub fn used_frac(&self) -> f32 {
        if self.total == 0 { 0.0 } else { self.used() as f32 / self.total as f32 }
    }
}

#[cfg(unix)]
const PSEUDO_FS: &[&str] = &[
    "tmpfs", "devtmpfs", "devfs", "proc", "sysfs", "overlay", "squashfs", "autofs", "cgroup", "cgroup2",
    "efivarfs", "fuse.portal", "nullfs", "ramfs", "securityfs", "tracefs", "debugfs", "binfmt_misc",
];

pub fn list() -> Vec<Volume> {
    if crate::scan::demo::enabled() {
        return crate::scan::demo::volumes()
            .into_iter()
            .map(|(name, mount, total, available, removable)| Volume {
                name: name.into(),
                mount: mount.into(),
                total,
                available,
                removable,
                fs: "apfs".into(),
                is_boot: mount == "/",
            })
            .collect();
    }
    let mut out = local_volumes();
    out.sort_by_key(|v| (!v.is_boot, v.removable, v.mount.clone()));
    out
}

#[cfg(unix)]
fn local_volumes() -> Vec<Volume> {
    use crate::scan::{offline, platform};
    let Ok(mounts) = offline::mounts() else { return Vec::new() };
    let mut out: Vec<Volume> = Vec::new();
    for disk in mounts {
        let mount = disk.path.to_string_lossy().into_owned();
        let is_boot = mount == "/";
        if !disk.local || (!is_boot && PSEUDO_FS.contains(&disk.fs.as_str())) {
            continue;
        }
        if cfg!(target_os = "macos") && mount.starts_with("/System/Volumes/") {
            continue; // parts of the startup disk (Data, VM, Preboot…)
        }
        if cfg!(target_os = "linux")
            && (mount.starts_with("/snap/") || mount.starts_with("/boot") || mount.starts_with("/run/") || mount.starts_with("/var/lib/docker"))
        {
            continue;
        }
        if out.iter().any(|v| v.mount == mount) {
            continue;
        }
        let Some((total, available)) = platform::volume_space(&disk.path) else { continue };
        if total == 0 {
            continue;
        }
        let mut name = disk.name;
        if name.is_empty() || name.starts_with("/dev/") {
            name = if is_boot {
                "System".to_string()
            } else {
                Path::new(&mount).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or(mount.clone())
            };
        }
        out.push(Volume { name, mount, total, available, removable: false, fs: disk.fs, is_boot });
    }
    out
}

#[cfg(windows)]
fn local_volumes() -> Vec<Volume> {
    use crate::scan::{ensure_local, platform};
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
    use windows_sys::Win32::Storage::FileSystem::{
        FindFirstVolumeW, FindNextVolumeW, FindVolumeClose, GetDriveTypeW,
        GetVolumeInformationW, GetVolumePathNamesForVolumeNameW,
    };

    // Mount Manager enumerates local volume IDs independently of the mapped
    // drive table, including volumes mounted in NTFS directories.
    let mut guid = [0u16; 261];
    let handle = unsafe { FindFirstVolumeW(guid.as_mut_ptr(), guid.len() as u32) };
    if handle == INVALID_HANDLE_VALUE {
        return Vec::new();
    }
    let length = |s: &[u16]| s.iter().position(|&c| c == 0).unwrap_or(s.len());
    let decode = |s: &[u16]| String::from_utf16_lossy(&s[..length(s)]);
    let mut out = Vec::new();
    loop {
        let mut paths = vec![0u16; 261];
        let mut needed = 0;
        let mut ok = unsafe { GetVolumePathNamesForVolumeNameW(guid.as_ptr(), paths.as_mut_ptr(), paths.len() as u32, &mut needed) };
        if ok == 0 && needed as usize > paths.len() {
            paths.resize(needed as usize, 0);
            ok = unsafe { GetVolumePathNamesForVolumeNameW(guid.as_ptr(), paths.as_mut_ptr(), paths.len() as u32, &mut needed) };
        }
        if ok != 0 && paths[0] != 0 {
            let device = std::ffi::OsString::from_wide(&guid[..length(&guid)]);
            if let Some((total, available)) = platform::volume_space(Path::new(&device)).filter(|(total, _)| *total != 0) {
                let mut label = [0u16; 261];
                let mut fs = [0u16; 32];
                let null = std::ptr::null_mut();
                unsafe {
                    GetVolumeInformationW(guid.as_ptr(), label.as_mut_ptr(), label.len() as u32,
                        null, null, null, fs.as_mut_ptr(), fs.len() as u32);
                }
                let label = decode(&label);
                let fs = decode(&fs);
                let removable = matches!(unsafe { GetDriveTypeW(guid.as_ptr()) }, 2 | 5);
                for mount in paths.split(|&c| c == 0).take_while(|part| !part.is_empty()) {
                    let path = std::ffi::OsString::from_wide(mount);
                    if ensure_local(Path::new(&path)).is_err() {
                        continue;
                    }
                    let mount = decode(mount);
                    let name = if label.is_empty() { mount.clone() } else { format!("{label} ({})", mount.trim_end_matches('\\')) };
                    let is_boot = mount.eq_ignore_ascii_case("C:\\");
                    out.push(Volume { name, mount, total, available, removable, fs: fs.clone(), is_boot });
                }
            }
        }
        if unsafe { FindNextVolumeW(handle, guid.as_mut_ptr(), guid.len() as u32) } == 0 {
            break;
        }
    }
    unsafe { FindVolumeClose(handle) };
    out
}
