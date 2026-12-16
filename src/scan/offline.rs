//! Check the local filesystem boundary before asking it for metadata or data.

use std::fs::Metadata;
use std::path::{Component, Path, PathBuf};

fn blocked(path: &Path) -> String {
    format!("Location can require network access: {}", path.display())
}

pub fn ensure_local(path: &Path) -> Result<(), String> {
    Boundary::new()?.resolve(path).map(|_| ())
}

pub(crate) struct Boundary {
    #[cfg(unix)]
    mounts: Vec<Mount>,
}

impl Boundary {
    pub(crate) fn new() -> Result<Self, String> {
        Ok(Self {
            #[cfg(unix)]
            mounts: mounts()?,
        })
    }

    pub(crate) fn resolve(&self, path: &Path) -> Result<PathBuf, String> {
        if path.as_os_str().is_empty() {
            return Err("Empty local path".into());
        }
        self.resolve_links(path, 0)
    }

    fn resolve_links(&self, path: &Path, links: u8) -> Result<PathBuf, String> {
        if links >= 40 {
            return Err(format!("Too many filesystem links: {}", path.display()));
        }
        #[cfg(windows)]
        let absolute = std::path::absolute(path).map_err(|e| format!("{}: {e}", path.display()))?;
        #[cfg(unix)]
        let absolute = if path.is_absolute() {
            path.to_path_buf()
        } else {
            std::env::current_dir().map_err(|e| e.to_string())?.join(path)
        };
        let mut components = absolute.components();
        let mut prefix = PathBuf::new();
        #[cfg(windows)]
        {
            let Some(Component::Prefix(drive)) = components.next() else { return Err(blocked(path)) };
            use std::path::Prefix;
            let device = match drive.kind() {
                Prefix::Disk(letter) | Prefix::VerbatimDisk(letter) => format!("{}:", letter as char),
                Prefix::Verbatim(name) if name.to_string_lossy().starts_with("Volume{") => name.to_string_lossy().into_owned(),
                _ => return Err(blocked(path)),
            };
            if components.next() != Some(Component::RootDir) {
                return Err(blocked(path));
            }
            // Win32 normalizes normal DOS paths in absolute(). Verbatim paths
            // keep '..', whose interpretation can change across an alias.
            if components.clone().any(|part| part == Component::ParentDir) {
                return Err(blocked(path));
            }
            prefix.push(drive.as_os_str());
            prefix.push(r"\");
            match windows::drive_alias(&device, &prefix)? {
                Some(target) => return self.resolve_links(&target.join(components.as_path()), links + 1),
                None => {}
            }
        }
        while let Some(component) = components.next() {
            match component {
                Component::RootDir if cfg!(unix) => prefix.push(component.as_os_str()),
                Component::CurDir => continue,
                Component::ParentDir if cfg!(unix) => {
                    prefix.pop();
                    continue;
                }
                Component::Normal(name) => {
                    #[cfg(windows)]
                    if !windows::plain_component(name) {
                        return Err(blocked(path));
                    }
                    prefix.push(name);
                }
                _ => return Err(blocked(path)),
            }
            if !self.permits(&prefix) {
                return Err(blocked(&prefix));
            }
            if let Some(target) = link_target(&prefix)? {
                let target = prefix.parent().unwrap_or(&prefix).join(target);
                return self.resolve_links(&target.join(components.as_path()), links + 1);
            }
        }
        Ok(prefix)
    }

    /// Reject mounts before lstat or an open can enter them. Descendants of
    /// an automounter remain excluded even when a mount inside it is local.
    pub(crate) fn permits(&self, path: &Path) -> bool {
        #[cfg(target_os = "macos")]
        if cloud_storage(path) {
            return false;
        }
        #[cfg(unix)]
        {
            !self.mounts.iter().any(|m| !m.local && under_mount(path, &m.path))
        }
        #[cfg(not(unix))]
        {
            let _ = path;
            true
        }
    }

    /// The scanner only queues real directories; reject links and placeholders
    /// again before listing a directory that may have changed in the queue.
    pub(crate) fn scan_dir(&self, path: &Path) -> bool {
        self.permits(path) && link_target(path).is_ok_and(|target| target.is_none())
    }

    pub(crate) fn entry_missing(&self, path: &Path) -> bool {
        let Some(name) = path.file_name() else { return false };
        let Some(parent) = path.parent() else { return false };
        let Ok(parent) = self.resolve(parent) else { return false };
        #[cfg(windows)]
        if !windows::plain_component(name) {
            return false;
        }
        let path = parent.join(name);
        if !self.permits(&path) {
            return false;
        }
        #[cfg(windows)]
        let error = windows::find_entry(&path).err();
        #[cfg(not(windows))]
        let error = path.symlink_metadata().err();
        error.is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound)
    }
}

#[cfg(unix)]
fn under_mount(path: &Path, mount: &Path) -> bool {
    if path.starts_with(mount) {
        return true;
    }
    #[cfg(target_os = "macos")]
    {
        // The system and Data volumes expose some paths through APFS firmlinks.
        let data = Path::new("/System/Volumes/Data");
        let within = |path: &Path, mount: &Path| {
            let mut parts = path.components();
            mount.components().all(|m| parts.next().is_some_and(|p| macos_name_eq(p.as_os_str(), m.as_os_str())))
        };
        let mut path_parts = path.components();
        let mut mount_parts = mount.components();
        path_parts.nth(3);
        mount_parts.nth(3);
        let path_tail = path_parts.as_path();
        let mount_tail = mount_parts.as_path();
        within(path, mount)
            || (within(path, data) && !path_tail.as_os_str().is_empty() && within(Path::new("/").join(path_tail).as_path(), mount))
            || (within(mount, data) && !mount_tail.as_os_str().is_empty() && within(path, Path::new("/").join(mount_tail).as_path()))
    }
    #[cfg(not(target_os = "macos"))]
    false
}

#[cfg(target_os = "macos")]
fn cloud_storage(path: &Path) -> bool {
    let mut parent_is_library = false;
    for part in path.components() {
        let name = part.as_os_str();
        if parent_is_library && ["CloudStorage", "Mobile Documents"].iter().any(|dir| macos_name_eq(name, std::ffi::OsStr::new(dir))) {
            return true;
        }
        parent_is_library = macos_name_eq(name, std::ffi::OsStr::new("Library"));
    }
    false
}

#[cfg(target_os = "macos")]
fn macos_name_eq(a: &std::ffi::OsStr, b: &std::ffi::OsStr) -> bool {
    let a = a.as_encoded_bytes();
    let b = b.as_encoded_bytes();
    if a.is_ascii() && b.is_ascii() {
        return a.eq_ignore_ascii_case(b);
    }

    use std::ffi::c_void;
    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFStringCreateWithBytes(allocator: *const c_void, bytes: *const u8, len: isize, encoding: u32, external: u8) -> *const c_void;
        fn CFStringCompare(a: *const c_void, b: *const c_void, options: usize) -> isize;
        fn CFRelease(value: *const c_void);
    }
    const UTF8: u32 = 0x0800_0100;
    const CASE_INSENSITIVE: usize = 1;
    const NONLITERAL: usize = 16;
    unsafe {
        let a = CFStringCreateWithBytes(std::ptr::null(), a.as_ptr(), a.len() as isize, UTF8, 0);
        let b = CFStringCreateWithBytes(std::ptr::null(), b.as_ptr(), b.len() as isize, UTF8, 0);
        let equal = !a.is_null() && !b.is_null() && CFStringCompare(a, b, CASE_INSENSITIVE | NONLITERAL) == 0;
        if !a.is_null() {
            CFRelease(a);
        }
        if !b.is_null() {
            CFRelease(b);
        }
        equal
    }
}

pub(crate) fn permits_metadata(md: &Metadata) -> bool {
    if md.file_type().is_symlink() {
        return false;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        !windows::unsafe_attributes(md.file_attributes())
    }
    #[cfg(target_os = "macos")]
    {
        !super::platform::is_dataless(md)
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    true
}

fn link_target(path: &Path) -> Result<Option<PathBuf>, String> {
    #[cfg(windows)]
    {
        windows::link_target(path)
    }
    #[cfg(not(windows))]
    {
        let md = path.symlink_metadata().map_err(|e| format!("{}: {e}", path.display()))?;
        if md.file_type().is_symlink() {
            std::fs::read_link(path).map(Some).map_err(|e| format!("{}: {e}", path.display()))
        } else if permits_metadata(&md) {
            Ok(None)
        } else {
            Err(blocked(path))
        }
    }
}

#[cfg(unix)]
pub(crate) struct Mount {
    pub(crate) path: PathBuf,
    #[cfg(feature = "gui")]
    pub(crate) name: String,
    #[cfg(feature = "gui")]
    pub(crate) fs: String,
    pub(crate) local: bool,
}

#[cfg(target_os = "linux")]
pub(crate) fn mounts() -> Result<Vec<Mount>, String> {
    // The kernel mount table establishes the filesystem type before a path
    // operation could enter NFS, SMB, autofs, or a userspace filesystem.
    let table = std::fs::read("/proc/self/mountinfo").map_err(|e| e.to_string())?;
    let entries = table.split(|&b| b == b'\n').filter(|line| !line.is_empty());
    let result: Option<Vec<_>> = entries.map(linux_mount).collect();
    result.filter(|m| m.iter().any(|entry| entry.path == Path::new("/"))).ok_or_else(|| "Could not read the local mount table".into())
}

#[cfg(target_os = "linux")]
fn linux_mount(line: &[u8]) -> Option<Mount> {
    use std::os::unix::ffi::OsStringExt;
    let mut fields = line.split(|&b| b == b' ');
    let path = fields.nth(4)?;
    fields.find(|&field| field == b"-")?;
    let fs = std::str::from_utf8(fields.next()?).ok()?;
    #[cfg(feature = "gui")]
    let source = fields.next()?;
    let decode = |field: &[u8]| {
        let mut out = Vec::with_capacity(field.len());
        let mut bytes = field.iter().copied();
        while let Some(b) = bytes.next() {
            if b == b'\\' {
                let a = bytes.next()?.checked_sub(b'0').filter(|&b| b <= 3)?;
                let b = bytes.next()?.checked_sub(b'0').filter(|&b| b <= 7)?;
                let c = bytes.next()?.checked_sub(b'0').filter(|&b| b <= 7)?;
                out.push((a << 6) | (b << 3) | c);
            } else {
                out.push(b);
            }
        }
        Some(std::ffi::OsString::from_vec(out))
    };
    Some(Mount {
        path: PathBuf::from(decode(path)?),
        #[cfg(feature = "gui")]
        name: decode(source)?.to_string_lossy().into_owned(),
        #[cfg(feature = "gui")]
        fs: fs.into(),
        local: matches!(fs,
            "adfs" | "affs" | "bcachefs" | "befs" | "bfs" | "btrfs" | "cramfs" | "devtmpfs" |
            "efivarfs" | "erofs" | "exfat" | "ext2" | "ext3" | "ext4" | "f2fs" |
            "hfs" | "hfsplus" | "iso9660" | "jfs" | "minix" | "msdos" | "nilfs2" | "ntfs" |
            "ntfs3" | "overlay" | "ramfs" | "reiserfs" | "romfs" | "squashfs" | "tmpfs" |
            "ubifs" | "udf" | "ufs" | "vfat" | "xfs" | "zfs"
        ),
    })
}

#[cfg(target_os = "macos")]
pub(crate) fn mounts() -> Result<Vec<Mount>, String> {
    use std::ffi::CStr;
    use std::os::unix::ffi::OsStrExt;
    // MNT_NOWAIT reads cached mount data, including for disconnected servers.
    let count = unsafe { libc::getfsstat(std::ptr::null_mut(), 0, libc::MNT_NOWAIT) };
    if count <= 0 {
        return Err("Could not read the local mount table".into());
    }
    let mut capacity = count as usize + 16;
    loop {
        let mut data = Vec::<libc::statfs>::with_capacity(capacity);
        let count = unsafe { libc::getfsstat(data.as_mut_ptr(), (capacity * std::mem::size_of::<libc::statfs>()) as _, libc::MNT_NOWAIT) };
        if count <= 0 {
            return Err("Could not read the local mount table".into());
        }
        if count as usize >= capacity {
            capacity *= 2;
            continue;
        }
        unsafe { data.set_len(count as usize) };
        let mut out = Vec::with_capacity(data.len());
        for m in data {
            let path = unsafe { CStr::from_ptr(m.f_mntonname.as_ptr()) };
            let fs = unsafe { CStr::from_ptr(m.f_fstypename.as_ptr()) }.to_string_lossy();
            let local = m.f_flags & libc::MNT_LOCAL as u32 != 0
                && matches!(fs.as_ref(), "apfs" | "hfs" | "exfat" | "msdos" | "ntfs" | "udf" | "cd9660" | "devfs");
            out.push(Mount {
                path: PathBuf::from(std::ffi::OsStr::from_bytes(path.to_bytes())),
                #[cfg(feature = "gui")]
                name: unsafe { CStr::from_ptr(m.f_mntfromname.as_ptr()) }.to_string_lossy().into_owned(),
                #[cfg(feature = "gui")]
                fs: fs.into_owned(),
                local,
            });
        }
        return Ok(out);
    }
}

#[cfg(all(unix, not(any(target_os = "linux", target_os = "macos"))))]
pub(crate) fn mounts() -> Result<Vec<Mount>, String> {
    Err("Local mount classification is unavailable on this platform".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allows_the_system_temp_directory() {
        ensure_local(&std::env::temp_dir()).unwrap();
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn decodes_mount_paths_and_blocks_remote_and_automatic_mounts() {
        let local = linux_mount(br"22 21 8:1 / /mnt/local rw - ext4 /dev/sda1 rw").unwrap();
        let nfs = linux_mount(br"24 21 0:2 / /mnt/shared\040files rw - nfs4 host:/share rw").unwrap();
        let auto = linux_mount(br"30 21 0:4 / /net rw - autofs systemd-1 rw").unwrap();
        let cloud = linux_mount(br"31 21 0:5 / /mnt/cloud rw - fuse.rclone remote: rw").unwrap();
        assert_eq!(nfs.path, Path::new("/mnt/shared files"));
        let boundary = Boundary { mounts: vec![local, nfs, auto, cloud] };
        assert!(boundary.permits(Path::new("/mnt/local/file")));
        assert!(boundary.permits(Path::new("/mnt/shared files-backup")));
        assert!(!boundary.permits(Path::new("/mnt/shared files/a")));
        assert!(!boundary.permits(Path::new("/net/on-demand")));
        assert!(!boundary.permits(Path::new("/mnt/cloud/a")));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn blocks_file_provider_locations_and_mount_aliases() {
        assert!(cloud_storage(Path::new("/Users/local/Library/CloudStorage/provider")));
        assert!(cloud_storage(Path::new("/Users/local/Library/Mobile Documents")));
        assert!(under_mount(Path::new("/System/Volumes/Data/Users/local/Share/a"), Path::new("/users/local/share")));
        assert!(under_mount(Path::new("/Volumes/Cafe\u{301}/a"), Path::new("/volumes/Caf\u{e9}")));
    }

    #[cfg(windows)]
    #[test]
    fn blocks_network_namespaces_and_recall_attributes() {
        for path in [r"\\server\share", r"\\?\UNC\server\share", r"\\.\GLOBALROOT\Device\Mup"] {
            assert!(ensure_local(Path::new(path)).is_err());
        }
        for attrs in [0x400, 0x1000, 0x40000, 0x400000] {
            assert!(windows::unsafe_attributes(attrs));
        }
        let path = std::env::temp_dir().join("..").join(std::env::temp_dir().file_name().unwrap());
        ensure_local(&path).unwrap();
    }
}

#[cfg(windows)]
pub(crate) mod windows {
    use super::*;
    use std::ffi::OsStr;
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
    use windows_sys::Win32::Storage::FileSystem::*;

    pub(crate) fn wide(s: &OsStr) -> Vec<u16> {
        s.encode_wide().chain(std::iter::once(0)).collect()
    }

    pub(crate) fn plain_component(name: &OsStr) -> bool {
        let name = name.to_string_lossy();
        !name.ends_with(['.', ' ']) && !name.contains([':', '*', '?', '\0'])
    }

    pub(crate) fn unsafe_attributes(attrs: u32) -> bool {
        attrs & (FILE_ATTRIBUTE_REPARSE_POINT
            | FILE_ATTRIBUTE_OFFLINE
            | FILE_ATTRIBUTE_RECALL_ON_OPEN
            | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS) != 0
    }

    pub(crate) fn drive_alias(device: &str, root: &Path) -> Result<Option<PathBuf>, String> {
        let mut names = [0u16; 32768];
        let n = unsafe { QueryDosDeviceW(wide(OsStr::new(device)).as_ptr(), names.as_mut_ptr(), names.len() as u32) };
        if n == 0 {
            return Err(blocked(root));
        }
        let end = names.iter().position(|&c| c == 0).unwrap_or(names.len());
        let native = std::ffi::OsString::from_wide(&names[..end]);
        let name = native.to_string_lossy();
        if let Some(alias) = name.strip_prefix(r"\??\") {
            let path = PathBuf::from(alias);
            if path.is_absolute() {
                return Ok(Some(path));
            }
            return Err(blocked(root));
        }
        if ![r"\Device\HarddiskVolume", r"\Device\CdRom", r"\Device\Floppy", r"\Device\Ramdisk"]
            .iter().any(|prefix| name.starts_with(prefix))
        {
            return Err(blocked(root));
        }
        match unsafe { GetDriveTypeW(wide(root.as_os_str()).as_ptr()) } {
            // DRIVE_REMOVABLE, DRIVE_FIXED, DRIVE_CDROM, DRIVE_RAMDISK
            2 | 3 | 5 | 6 => Ok(None),
            _ => Err(blocked(root)),
        }
    }

    pub(super) fn link_target(path: &Path) -> Result<Option<PathBuf>, String> {
        // Enumeration returns the entry's attributes and tag without opening
        // the link target or requesting placeholder data.
        if path.parent().is_none() {
            return Ok(None);
        }
        let data = find_entry(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let attrs = data.dwFileAttributes;
        if !unsafe_attributes(attrs) {
            return Ok(None);
        }
        if matches!(data.dwReserved0, 0xA000_0003 | 0xA000_000C)
            && !unsafe_attributes(attrs & !FILE_ATTRIBUTE_REPARSE_POINT)
        {
            return std::fs::read_link(path).map(Some).map_err(|e| format!("{}: {e}", path.display()));
        }
        Err(blocked(path))
    }

    pub(super) fn find_entry(path: &Path) -> std::io::Result<WIN32_FIND_DATAW> {
        let path_w = wide(path.as_os_str());
        let mut data = WIN32_FIND_DATAW::default();
        let h = unsafe { FindFirstFileW(path_w.as_ptr(), &mut data) };
        if h == INVALID_HANDLE_VALUE {
            return Err(std::io::Error::last_os_error());
        }
        unsafe { FindClose(h) };
        Ok(data)
    }
}
