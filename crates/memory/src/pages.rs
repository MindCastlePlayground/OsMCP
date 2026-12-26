//! On-demand physical page accounting. Keep only use and list counters.
use std::mem::size_of;
use std::ptr::{null, null_mut};
use windows_sys::Wdk::System::SystemInformation::NtQuerySystemInformation;
use windows_sys::Win32::Foundation::{CloseHandle, GetLastError};
use windows_sys::Win32::Security::{
    AdjustTokenPrivileges, ImpersonateSelf, LookupPrivilegeValueW, RevertToSelf,
    SE_PRIVILEGE_ENABLED, SE_PROF_SINGLE_PROCESS_NAME, SecurityImpersonation,
    TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES,
};
use windows_sys::Win32::System::Threading::{GetCurrentThread, OpenThreadToken};

#[derive(Default, Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct PhysicalPages {
    pub active_bytes: [u64; 16],
    pub modified_bytes: u64,
    pub transition_bytes: u64,
    pub available_bytes: u64,
    pub bad_bytes: u64,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Report {
    pub measured_ms: u64,
    pub elapsed_ms: u64,
    pub used: u64,
    pub private: u64,
    pub pages: PhysicalPages,
}

pub fn capture() -> Result<Report, String> {
    let start = std::time::Instant::now();
    let pages = classify()?;
    let snap = crate::Snapshot::capture(true)?;
    let sys = snap.info.system;
    let total = pages.active_bytes.iter().sum::<u64>()
        + pages.available_bytes
        + pages.modified_bytes
        + pages.transition_bytes
        + pages.bad_bytes;
    if total != sys.physical_total_bytes {
        return Err("Physical page count differs from Windows total".into());
    }
    Ok(Report {
        measured_ms: snap.info.finished_unix_ms,
        elapsed_ms: start.elapsed().as_millis() as u64,
        used: sys.physical_used(),
        private: snap.rows.iter().map(|p| p.private_ws_bytes).sum(),
        pages,
    })
}

impl PhysicalPages {
    fn count(&mut self, state: u8) {
        let kind = (state & 15) as usize;
        let bucket = match (state >> 4) & 7 {
            0..=2 => &mut self.available_bytes,
            3 | 4 => &mut self.modified_bytes,
            5 => &mut self.bad_bytes,
            6 => &mut self.active_bytes[kind],
            _ => &mut self.transition_bytes,
        };
        *bucket += 4096;
    }
}

// The worker borrows only the profiling privilege of its own token. Never
// enable it for other threads or request elevation from the application.
struct ProfileScope;
impl Drop for ProfileScope {
    fn drop(&mut self) {
        unsafe {
            RevertToSelf();
        }
    }
}

fn profile_scope() -> Result<ProfileScope, String> {
    let mut state = TOKEN_PRIVILEGES::default();
    state.PrivilegeCount = 1;
    state.Privileges[0].Attributes = SE_PRIVILEGE_ENABLED;
    unsafe {
        if LookupPrivilegeValueW(
            null(),
            SE_PROF_SINGLE_PROCESS_NAME,
            &mut state.Privileges[0].Luid,
        ) == 0
            || ImpersonateSelf(SecurityImpersonation) == 0
        {
            return Err(std::io::Error::last_os_error().to_string());
        }
        let scope = ProfileScope;
        let mut token = null_mut();
        if OpenThreadToken(GetCurrentThread(), TOKEN_ADJUST_PRIVILEGES, 1, &mut token) == 0 {
            return Err(std::io::Error::last_os_error().to_string());
        }
        let ok = AdjustTokenPrivileges(token, 0, &state, 0, null_mut(), null_mut());
        let error = GetLastError();
        CloseHandle(token);
        if ok == 0 || error != 0 {
            return Err(format!("SeProfileSingleProcessPrivilege ({error})"));
        }
        Ok(scope)
    }
}

// Native x64 memory range and page usage queries (phnt ntpfapi.h).
#[repr(C)]
struct Request {
    version: u32,
    magic: u32,
    query: u32,
    data: *mut u64,
    len: u32,
}

fn read(query: u32, buf: &mut [u64]) -> Result<(), String> {
    let mut request = Request {
        version: 45,
        magic: 0x6b756843,
        query,
        data: buf.as_mut_ptr(),
        len: std::mem::size_of_val(buf) as u32,
    };
    let status = unsafe {
        NtQuerySystemInformation(
            79,
            (&mut request as *mut Request).cast(),
            size_of::<Request>() as u32,
            null_mut(),
        )
    };
    if status < 0 {
        return Err(format!(
            "Windows memory query {query}: 0x{:08X}",
            status as u32
        ));
    }
    Ok(())
}

/// Run on a short-lived background thread. The OS returns usage metadata in
/// batches. Nothing from individual page records is retained or displayed.
fn classify() -> Result<PhysicalPages, String> {
    if size_of::<usize>() != 8 {
        return Err("Windows x64 required".into());
    }
    let _scope = profile_scope()?;
    let mut ranges = vec![0u64; 4096];
    ranges[0] = 2;
    read(17, &mut ranges)?;
    let count = ranges[1] as u32 as usize;
    if count == 0 || count > (ranges.len() - 2) / 2 {
        return Err("Invalid physical range count".into());
    }
    const CHUNK: usize = 32768;
    const HEADER: usize = 0xc0 / 8;
    let mut records = vec![0u64; HEADER + 3 * CHUNK];
    let mut pages = PhysicalPages::default();
    for range in ranges[2..2 + 2 * count].chunks_exact(2) {
        let mut start = range[0];
        let end = start
            .checked_add(range[1])
            .ok_or("Invalid physical range")?;
        while start < end {
            let n = (end - start).min(CHUNK as u64) as usize;
            let buf = &mut records[..HEADER + 3 * n];
            buf.fill(0);
            buf[0] = 1;
            buf[1] = n as u64;
            for (i, record) in buf[HEADER..].chunks_exact_mut(3).enumerate() {
                record[1] = start + i as u64;
            }
            read(6, buf)?;
            if buf[1] != n as u64 {
                return Err("Incomplete physical page sample".into());
            }
            for record in buf[HEADER..].chunks_exact(3) {
                pages.count(record[0] as u8);
            }
            start += n as u64;
        }
    }
    Ok(pages)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_active_pages_count_toward_use_classes() {
        let mut p = PhysicalPages::default();
        for state in [0x63, 0xe3, 0x23, 0x42, 0x39, 0x70] {
            p.count(state);
        }
        assert_eq!(p.active_bytes[3], 8192);
        assert_eq!(p.active_bytes.iter().sum::<u64>(), 8192);
        assert_eq!(
            (p.available_bytes, p.modified_bytes, p.transition_bytes),
            (4096, 8192, 4096)
        );
    }
}
