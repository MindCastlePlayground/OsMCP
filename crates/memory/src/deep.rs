//! Bounded, read-only Windows memory inspection. No target memory is read.

use std::ffi::c_void;
use std::mem::{offset_of, size_of};
use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use schemars::JsonSchema;
use serde::Serialize;
use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_ACCESS_DENIED, ERROR_INSUFFICIENT_BUFFER, ERROR_INVALID_DATA,
    ERROR_INVALID_PARAMETER as WIN32_INVALID_PARAMETER, FILETIME, GetLastError, HANDLE,
};
use windows_sys::Win32::System::Diagnostics::Debug::MINIDUMP_SYSTEM_PERFORMANCE_INFORMATION;
use windows_sys::Win32::System::Memory::{
    MEM_COMMIT, MEM_IMAGE, MEM_MAPPED, MEM_PRIVATE, MEM_RESERVE, MEMORY_BASIC_INFORMATION,
    VirtualQueryEx,
};
use windows_sys::Win32::System::ProcessStatus::{
    K32GetProcessMemoryInfo, K32QueryWorkingSetEx, PROCESS_MEMORY_COUNTERS,
    PROCESS_MEMORY_COUNTERS_EX2, PSAPI_WORKING_SET_EX_INFORMATION,
};
use windows_sys::Win32::System::SystemInformation::{GetSystemInfo, SYSTEM_INFO};
use windows_sys::Win32::System::Threading::{
    GetExitCodeProcess, GetProcessTimes, OpenProcess, PROCESS_NAME_WIN32,
    PROCESS_QUERY_INFORMATION, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};

const MAX_REGIONS: usize = 4096;
const MAX_PAGES: u64 = 65_536;
const BATCH_PAGES: usize = 4096;
const MAX_MS: u128 = 500;
const TOP_REGIONS: usize = 12;
const ERROR_INVALID_PARAMETER: i32 = 87;
const STILL_ACTIVE: u32 = 259;

#[derive(Debug, Clone, Copy, Serialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RegionKind {
    Private,
    Mapped,
    Image,
    Other,
}

#[derive(Debug, Clone, Copy, Serialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RegionState {
    Committed,
    Reserved,
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct RegionSummary {
    pub size_bytes: u64,
    pub kind: RegionKind,
    pub state: RegionState,
    /// Windows PAGE_* flags. No virtual address or file name is exposed.
    pub protection: u32,
}

#[derive(Debug, Clone, Default, Serialize, JsonSchema)]
pub struct PageCoverage {
    pub requested: bool,
    pub eligible_pages: u64,
    pub examined_pages: u64,
    pub valid_pages: u64,
    pub invalid_pages: u64,
    /// Valid pages with Shared clear.
    pub private_pages: u64,
    /// Valid pages with Shared set, whether or not currently shared.
    pub shareable_pages: u64,
    /// Valid pages with ShareCount greater than one.
    pub shared_pages: u64,
    /// Valid pages whose three-bit ShareCount reached seven.
    pub saturated_pages: u64,
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct Inspection {
    pub committed_bytes: u64,
    pub reserved_bytes: u64,
    /// Number of occupied regions returned by VirtualQueryEx.
    pub regions: usize,
    /// All VirtualQueryEx results, including free ranges.
    pub queried_regions: usize,
    /// Committed bytes by Windows region type. A copy-on-write page can retain its mapped type.
    pub private_bytes: u64,
    pub mapped_bytes: u64,
    pub image_bytes: u64,
    pub other_committed_bytes: u64,
    pub page_size_bytes: u64,
    pub pages: PageCoverage,
    pub largest_regions: Vec<RegionSummary>,
    pub started_unix_ms: u64,
    pub finished_unix_ms: u64,
    pub elapsed_ms: u64,
    pub partial: bool,
    pub reasons: Vec<String>,
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct Verified {
    pub private_working_set_bytes: u64,
    pub working_set_bytes: u64,
    pub private_commit_bytes: u64,
    pub shared_commit_bytes: u64,
    pub observed_unix_ms: u64,
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct MemoryLists {
    pub zero_bytes: u64,
    pub free_bytes: u64,
    pub modified_bytes: u64,
    pub modified_no_write_bytes: u64,
    pub bad_bytes: u64,
    /// Index is the Windows standby priority, from 0 through 7.
    pub standby_bytes_by_priority: [u64; 8],
    pub standby_bytes: u64,
    pub modified_pagefile_bytes: u64,
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct SystemDetail {
    pub observed_unix_ms: u64,
    pub page_size_bytes: u64,
    pub lists: Option<MemoryLists>,
    pub lists_reason: Option<String>,
    /// No stable, documented compressed-store count is available here.
    pub compressed_bytes: Option<u64>,
    pub compression_reason: Option<String>,
}

/// System-wide memory counters, in bytes. An unavailable counter is `None`.
#[derive(Clone, Copy, Debug, Default)]
pub struct SystemParts {
    pub resident_paged_pool_bytes: Option<u64>,
    pub resident_cache_bytes: Option<u64>,
    pub resident_driver_bytes: Option<u64>,
    pub resident_code_bytes: Option<u64>,
    pub modified_bytes: Option<u64>,
    pub shared_commit_bytes: Option<u64>,
}

struct ProcessHandle(HANDLE);

impl Drop for ProcessHandle {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.0);
        }
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .min(u64::MAX as u128) as u64
}

fn system_info() -> SYSTEM_INFO {
    let mut info = SYSTEM_INFO::default();
    unsafe {
        GetSystemInfo(&mut info);
    }
    info
}

fn filetime_ticks(time: FILETIME) -> i64 {
    (((time.dwHighDateTime as u64) << 32) | time.dwLowDateTime as u64) as i64
}

fn process_times_native(handle: HANDLE) -> Result<(i64, i64), u32> {
    let (mut creation, mut exit, mut kernel, mut user) = (
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
    );
    if unsafe { GetProcessTimes(handle, &mut creation, &mut exit, &mut kernel, &mut user) } == 0 {
        return Err(unsafe { GetLastError() });
    }
    Ok((filetime_ticks(creation), filetime_ticks(exit)))
}

fn process_times(handle: HANDLE) -> Result<(i64, i64), String> {
    process_times_native(handle).map_err(|code| {
        format!(
            "GetProcessTimes failed: {}",
            std::io::Error::from_raw_os_error(code as i32)
        )
    })
}

#[derive(Debug, PartialEq, Eq)]
pub enum ImagePathError {
    AccessDenied,
    Exited,
    Changed,
    MissingIdentity,
    System(u32),
}

fn image_path_error(code: u32) -> ImagePathError {
    match code {
        ERROR_ACCESS_DENIED => ImagePathError::AccessDenied,
        _ => ImagePathError::System(code),
    }
}

fn check_image_identity(handle: HANDLE, created: i64) -> Result<(), ImagePathError> {
    let (actual, exit) = process_times_native(handle).map_err(image_path_error)?;
    if exit != 0 {
        return Err(ImagePathError::Exited);
    }
    if actual != created {
        return Err(ImagePathError::Changed);
    }
    let mut code = 0;
    if unsafe { GetExitCodeProcess(handle, &mut code) } == 0 {
        return Err(image_path_error(unsafe { GetLastError() }));
    }
    if code != STILL_ACTIVE {
        return Err(ImagePathError::Exited);
    }
    Ok(())
}

/// Query the Win32 image path for the specified process identity.
pub fn image_path(pid: u32, created: i64) -> Result<PathBuf, ImagePathError> {
    if created <= 0 {
        return Err(ImagePathError::MissingIdentity);
    }
    let raw = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if raw.is_null() {
        let code = unsafe { GetLastError() };
        return Err(if code == WIN32_INVALID_PARAMETER {
            ImagePathError::Exited
        } else {
            image_path_error(code)
        });
    }
    let handle = ProcessHandle(raw);
    check_image_identity(handle.0, created)?;
    // Windows paths can exceed MAX_PATH. Preserve the original UTF-16 units.
    let mut capacity = 260usize;
    loop {
        let mut buffer = vec![0u16; capacity];
        let mut length = capacity as u32;
        let ok = unsafe {
            QueryFullProcessImageNameW(
                handle.0,
                PROCESS_NAME_WIN32,
                buffer.as_mut_ptr(),
                &mut length,
            )
        };
        if ok != 0 {
            check_image_identity(handle.0, created)?;
            if length == 0 || length as usize >= buffer.len() {
                return Err(ImagePathError::System(ERROR_INVALID_DATA));
            }
            return Ok(std::ffi::OsString::from_wide(&buffer[..length as usize]).into());
        }
        let code = unsafe { GetLastError() };
        // A target may exit while the image is being queried.
        check_image_identity(handle.0, created)?;
        if code != ERROR_INSUFFICIENT_BUFFER || capacity >= 65_536 {
            return Err(image_path_error(code));
        }
        capacity = (capacity * 2).min(65_536);
    }
}

fn open_checked(pid: u32, created: i64) -> Result<ProcessHandle, String> {
    if created <= 0 {
        return Err("A valid process creation time is required".into());
    }
    let raw = unsafe { OpenProcess(PROCESS_QUERY_INFORMATION, 0, pid) };
    if raw.is_null() {
        return Err(format!(
            "OpenProcess failed: {}",
            std::io::Error::last_os_error()
        ));
    }
    let handle = ProcessHandle(raw);
    let (actual, exit) = process_times(handle.0)?;
    if actual != created {
        return Err("Process identity mismatch".into());
    }
    if exit != 0 {
        return Err("Process has exited".into());
    }
    Ok(handle)
}

fn mark_partial(result: &mut Inspection, reason: &str) {
    result.partial = true;
    if !result.reasons.iter().any(|r| r == reason) {
        result.reasons.push(reason.to_owned());
    }
}

fn region_kind(value: u32) -> RegionKind {
    match value {
        MEM_PRIVATE => RegionKind::Private,
        MEM_MAPPED => RegionKind::Mapped,
        MEM_IMAGE => RegionKind::Image,
        _ => RegionKind::Other,
    }
}

fn add_region(result: &mut Inspection, info: &MEMORY_BASIC_INFORMATION) {
    let size = info.RegionSize as u64;
    let state = if info.State == MEM_COMMIT {
        result.committed_bytes = result.committed_bytes.saturating_add(size);
        match region_kind(info.Type) {
            RegionKind::Private => result.private_bytes = result.private_bytes.saturating_add(size),
            RegionKind::Mapped => result.mapped_bytes = result.mapped_bytes.saturating_add(size),
            RegionKind::Image => result.image_bytes = result.image_bytes.saturating_add(size),
            RegionKind::Other => {
                result.other_committed_bytes = result.other_committed_bytes.saturating_add(size)
            }
        }
        RegionState::Committed
    } else if info.State == MEM_RESERVE {
        result.reserved_bytes = result.reserved_bytes.saturating_add(size);
        RegionState::Reserved
    } else {
        return;
    };
    result.regions += 1;
    result.largest_regions.push(RegionSummary {
        size_bytes: size,
        kind: region_kind(info.Type),
        state,
        protection: info.Protect,
    });
    result
        .largest_regions
        .sort_unstable_by(|a, b| b.size_bytes.cmp(&a.size_bytes));
    result.largest_regions.truncate(TOP_REGIONS);
}

fn count_page(flags: usize, pages: &mut PageCoverage) {
    pages.examined_pages += 1;
    if flags & 1 == 0 {
        pages.invalid_pages += 1;
        return;
    }
    pages.valid_pages += 1;
    let share_count = (flags >> 1) & 7;
    if flags & (1 << 15) != 0 {
        pages.shareable_pages += 1;
    } else {
        pages.private_pages += 1;
    }
    if share_count > 1 {
        pages.shared_pages += 1;
    }
    if share_count == 7 {
        pages.saturated_pages += 1;
    }
}

/// Inspect one identity using one query-only handle. Time is checked between
/// native calls; an individual Windows call cannot be interrupted here.
pub fn inspect(pid: u32, created: i64, pages: bool) -> Result<Inspection, String> {
    let start = Instant::now();
    let started_unix_ms = now_ms();
    let handle = open_checked(pid, created)?;
    let info = system_info();
    let page_size = info.dwPageSize as usize;
    if page_size == 0 {
        return Err("Windows returned a zero page size".into());
    }
    let maximum = info.lpMaximumApplicationAddress as usize;
    let mut result = Inspection {
        committed_bytes: 0,
        reserved_bytes: 0,
        regions: 0,
        queried_regions: 0,
        private_bytes: 0,
        mapped_bytes: 0,
        image_bytes: 0,
        other_committed_bytes: 0,
        page_size_bytes: page_size as u64,
        pages: PageCoverage {
            requested: pages,
            ..PageCoverage::default()
        },
        largest_regions: Vec::new(),
        started_unix_ms,
        finished_unix_ms: 0,
        elapsed_ms: 0,
        partial: false,
        reasons: Vec::new(),
    };
    let mut cursor = 0usize;
    let mut page_queries_ok = true;
    let mut batch: Vec<PSAPI_WORKING_SET_EX_INFORMATION> = Vec::new();
    if pages {
        batch.reserve(BATCH_PAGES);
    }
    while cursor <= maximum {
        if start.elapsed().as_millis() >= MAX_MS {
            mark_partial(&mut result, "time_budget");
            break;
        }
        if result.queried_regions >= MAX_REGIONS {
            mark_partial(&mut result, "region_budget");
            break;
        }
        let mut region = MEMORY_BASIC_INFORMATION::default();
        let read = unsafe {
            VirtualQueryEx(
                handle.0,
                cursor as *const c_void,
                &mut region,
                size_of::<MEMORY_BASIC_INFORMATION>(),
            )
        };
        if read == 0 {
            let error = std::io::Error::last_os_error();
            let mut exit_code = 0;
            let active = unsafe { GetExitCodeProcess(handle.0, &mut exit_code) } != 0
                && exit_code == STILL_ACTIVE;
            // The target can have a smaller address space than the caller.
            if active && cursor != 0 && error.raw_os_error() == Some(ERROR_INVALID_PARAMETER) {
                break;
            }
            mark_partial(
                &mut result,
                if !active {
                    "process_exited_or_unavailable"
                } else {
                    "virtual_query_failed"
                },
            );
            result.reasons.push(format!("VirtualQueryEx: {error}"));
            break;
        }
        result.queried_regions += 1;
        let base = region.BaseAddress as usize;
        let next = base.checked_add(region.RegionSize);
        if base > cursor || next.is_none_or(|n| n <= cursor) {
            mark_partial(&mut result, "invalid_region_extent");
            break;
        }
        add_region(&mut result, &region);
        if pages && region.State == MEM_COMMIT {
            let count = (region.RegionSize / page_size) as u64;
            result.pages.eligible_pages = result.pages.eligible_pages.saturating_add(count);
            let mut offset = 0u64;
            while offset < count && page_queries_ok {
                if start.elapsed().as_millis() >= MAX_MS {
                    mark_partial(&mut result, "time_budget");
                    page_queries_ok = false;
                    break;
                }
                let remaining = MAX_PAGES.saturating_sub(result.pages.examined_pages);
                if remaining == 0 {
                    mark_partial(&mut result, "page_budget");
                    page_queries_ok = false;
                    break;
                }
                let n = (count - offset).min(remaining).min(BATCH_PAGES as u64) as usize;
                batch.clear();
                for i in 0..n {
                    let address = base + ((offset as usize + i) * page_size);
                    batch.push(PSAPI_WORKING_SET_EX_INFORMATION {
                        VirtualAddress: address as *mut c_void,
                        ..Default::default()
                    });
                }
                let ok = unsafe {
                    K32QueryWorkingSetEx(
                        handle.0,
                        batch.as_mut_ptr().cast(),
                        (batch.len() * size_of::<PSAPI_WORKING_SET_EX_INFORMATION>()) as u32,
                    )
                };
                if ok == 0 {
                    let error = std::io::Error::last_os_error();
                    mark_partial(&mut result, "working_set_query_failed");
                    result
                        .reasons
                        .push(format!("K32QueryWorkingSetEx: {error}"));
                    page_queries_ok = false;
                    break;
                }
                for item in &batch {
                    count_page(unsafe { item.VirtualAttributes.Flags }, &mut result.pages);
                }
                offset += n as u64;
            }
            if offset < count && result.pages.examined_pages >= MAX_PAGES {
                mark_partial(&mut result, "page_budget");
                page_queries_ok = false;
            }
        }
        cursor = next.unwrap();
    }
    result.finished_unix_ms = now_ms();
    result.elapsed_ms = start.elapsed().as_millis().min(u64::MAX as u128) as u64;
    Ok(result)
}

/// Recheck the identity on the same handle used for the EX2 counter query.
pub fn verify(pid: u32, created: i64) -> Result<Verified, String> {
    let handle = open_checked(pid, created)?;
    let mut counters = PROCESS_MEMORY_COUNTERS_EX2 {
        cb: size_of::<PROCESS_MEMORY_COUNTERS_EX2>() as u32,
        ..Default::default()
    };
    let ok = unsafe {
        K32GetProcessMemoryInfo(
            handle.0,
            (&mut counters as *mut PROCESS_MEMORY_COUNTERS_EX2).cast::<PROCESS_MEMORY_COUNTERS>(),
            size_of::<PROCESS_MEMORY_COUNTERS_EX2>() as u32,
        )
    };
    if ok == 0 {
        return Err(format!(
            "EX2 memory counters unavailable: {}",
            std::io::Error::last_os_error()
        ));
    }
    if counters.cb != size_of::<PROCESS_MEMORY_COUNTERS_EX2>() as u32 {
        return Err("EX2 memory counters unavailable on this Windows version".into());
    }
    Ok(Verified {
        private_working_set_bytes: counters.PrivateWorkingSetSize as u64,
        working_set_bytes: counters.WorkingSetSize as u64,
        private_commit_bytes: counters.PrivateUsage as u64,
        shared_commit_bytes: counters.SharedCommitUsage,
        observed_unix_ms: now_ms(),
    })
}

// SystemMemoryListInformation (80), from the Windows native API. This is a
// version-sensitive read-only query. No NtSetSystemInformation is used.
#[repr(C)]
#[derive(Default)]
struct NativeMemoryLists {
    zero: usize,
    free: usize,
    modified: usize,
    modified_no_write: usize,
    bad: usize,
    standby: [usize; 8],
    repurposed: [usize; 8],
    modified_pagefile: usize,
}

#[link(name = "ntdll")]
unsafe extern "system" {
    fn NtQuerySystemInformation(
        class: u32,
        buffer: *mut c_void,
        length: u32,
        returned: *mut u32,
    ) -> i32;
}

// SystemPerformanceInformation (2) shares its prefix with the minidump
// performance structure. The native structure can grow across Windows versions.
fn decode_system_performance(bytes: &[u8], page_size: u64) -> Option<SystemParts> {
    use MINIDUMP_SYSTEM_PERFORMANCE_INFORMATION as Performance;

    if page_size == 0
        || bytes.len() < offset_of!(Performance, SharedCommittedPages) + size_of::<u64>()
    {
        return None;
    }
    let pages32 = |offset: usize| {
        let data: [u8; 4] = bytes.get(offset..offset + 4)?.try_into().ok()?;
        u64::from(u32::from_ne_bytes(data)).checked_mul(page_size)
    };
    let pages64 = |offset: usize| {
        let data: [u8; 8] = bytes.get(offset..offset + 8)?.try_into().ok()?;
        u64::from_ne_bytes(data).checked_mul(page_size)
    };
    Some(SystemParts {
        resident_paged_pool_bytes: pages32(offset_of!(Performance, ResidentPagedPoolPage)),
        resident_cache_bytes: pages32(offset_of!(Performance, ResidentSystemCachePage)),
        resident_driver_bytes: pages32(offset_of!(Performance, ResidentSystemDriverPage)),
        resident_code_bytes: pages32(offset_of!(Performance, ResidentSystemCodePage)),
        shared_commit_bytes: pages64(offset_of!(Performance, SharedCommittedPages)),
        modified_bytes: None,
    })
}

fn system_performance_parts(page_size: u64) -> Option<SystemParts> {
    const STATUS_INFO_LENGTH_MISMATCH: u32 = 0xC0000004;
    const STATUS_BUFFER_TOO_SMALL: u32 = 0xC0000023;
    const MAX_BYTES: usize = 65_536;
    // u64 storage provides native alignment for the kernel output.
    let mut words = vec![0u64; 512];
    for _ in 0..3 {
        let capacity = words.len() * size_of::<u64>();
        let mut returned = 0;
        let status = unsafe {
            NtQuerySystemInformation(2, words.as_mut_ptr().cast(), capacity as u32, &mut returned)
        };
        if status >= 0 {
            let length = returned as usize;
            if length == 0 || length > capacity {
                return None;
            }
            // Only the returned bytes may be decoded.
            let bytes = unsafe { std::slice::from_raw_parts(words.as_ptr().cast::<u8>(), length) };
            return decode_system_performance(bytes, page_size);
        }
        if !matches!(
            status as u32,
            STATUS_INFO_LENGTH_MISMATCH | STATUS_BUFFER_TOO_SMALL
        ) || returned as usize <= capacity
            || returned as usize > MAX_BYTES
        {
            return None;
        }
        words.resize((returned as usize).div_ceil(size_of::<u64>()), 0);
    }
    None
}

/// Read system-wide resident and commit counters and the modified page list.
pub fn system_parts() -> SystemParts {
    let detail = system_detail();
    let mut parts = system_performance_parts(detail.page_size_bytes).unwrap_or_default();
    parts.modified_bytes = detail.lists.map(|lists| lists.modified_bytes);
    parts
}

/// Read system page lists. Failure and unsupported compression remain explicit.
pub fn system_detail() -> SystemDetail {
    let page_size = system_info().dwPageSize as u64;
    let mut raw = NativeMemoryLists::default();
    let mut returned = 0;
    let status = unsafe {
        NtQuerySystemInformation(
            80,
            (&mut raw as *mut NativeMemoryLists).cast(),
            size_of::<NativeMemoryLists>() as u32,
            &mut returned,
        )
    };
    let (lists, reason) = if status < 0 {
        (
            None,
            Some(format!(
                "NtQuerySystemInformation status 0x{:08X}",
                status as u32
            )),
        )
    } else if page_size == 0 || (returned != 0 && returned < size_of::<NativeMemoryLists>() as u32)
    {
        (
            None,
            Some("Unexpected memory list layout or page size".into()),
        )
    } else {
        let bytes = |n: usize| (n as u64).saturating_mul(page_size);
        let standby_bytes_by_priority = raw.standby.map(bytes);
        let standby_bytes = standby_bytes_by_priority
            .iter()
            .fold(0u64, |a, b| a.saturating_add(*b));
        (
            Some(MemoryLists {
                zero_bytes: bytes(raw.zero),
                free_bytes: bytes(raw.free),
                modified_bytes: bytes(raw.modified),
                modified_no_write_bytes: bytes(raw.modified_no_write),
                bad_bytes: bytes(raw.bad),
                standby_bytes_by_priority,
                standby_bytes,
                modified_pagefile_bytes: bytes(raw.modified_pagefile),
            }),
            None,
        )
    };
    SystemDetail {
        observed_unix_ms: now_ms(),
        page_size_bytes: page_size,
        lists,
        lists_reason: reason,
        compressed_bytes: None,
        compression_reason: Some("Compressed store count is not supported by this query".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn system_performance_decodes_only_complete_native_prefix() {
        use MINIDUMP_SYSTEM_PERFORMANCE_INFORMATION as Performance;

        let mut bytes = vec![0u8; size_of::<Performance>() + 32];
        for (offset, pages) in [
            (offset_of!(Performance, ResidentPagedPoolPage), 123u32),
            (offset_of!(Performance, ResidentSystemCachePage), 456),
            (offset_of!(Performance, ResidentSystemDriverPage), 7),
            (offset_of!(Performance, ResidentSystemCodePage), 0),
        ] {
            bytes[offset..offset + 4].copy_from_slice(&pages.to_ne_bytes());
        }
        let shared = offset_of!(Performance, SharedCommittedPages);
        bytes[shared..shared + 8].copy_from_slice(&789u64.to_ne_bytes());
        assert!(decode_system_performance(&bytes[..shared + 7], 4096).is_none());
        assert!(decode_system_performance(&bytes, 0).is_none());
        let parts = decode_system_performance(&bytes, 4096).unwrap();
        assert_eq!(parts.resident_paged_pool_bytes, Some(123 * 4096));
        assert_eq!(parts.resident_cache_bytes, Some(456 * 4096));
        assert_eq!(parts.resident_driver_bytes, Some(7 * 4096));
        assert_eq!(parts.resident_code_bytes, Some(0));
        assert_eq!(parts.shared_commit_bytes, Some(789 * 4096));
        assert!(parts.modified_bytes.is_none());
    }

    fn self_created() -> i64 {
        let raw = unsafe { OpenProcess(PROCESS_QUERY_INFORMATION, 0, std::process::id()) };
        assert!(!raw.is_null());
        let handle = ProcessHandle(raw);
        process_times(handle.0).unwrap().0
    }

    #[test]
    fn image_path_own_process_and_identity() {
        let created = self_created();
        assert_eq!(
            image_path(std::process::id(), created).unwrap(),
            std::env::current_exe().unwrap()
        );
        assert_eq!(
            image_path(std::process::id(), created - 1),
            Err(ImagePathError::Changed)
        );
        assert_eq!(
            image_path(std::process::id(), 0),
            Err(ImagePathError::MissingIdentity)
        );
        assert_eq!(
            image_path_error(ERROR_ACCESS_DENIED),
            ImagePathError::AccessDenied
        );
        assert_eq!(image_path_error(12345), ImagePathError::System(12345));
    }

    #[test]
    fn image_path_exited_process() {
        use std::os::windows::io::AsRawHandle;
        use std::process::{Command, Stdio};

        let mut child = Command::new(std::env::current_exe().unwrap())
            .arg("--list")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let pid = child.id();
        let handle = child.as_raw_handle() as HANDLE;
        let created = process_times_native(handle).unwrap().0;
        assert!(child.wait().unwrap().success());
        assert_eq!(
            check_image_identity(handle, created),
            Err(ImagePathError::Exited)
        );
        assert_eq!(image_path(pid, created), Err(ImagePathError::Exited));
    }

    #[test]
    fn own_process_can_be_inspected() {
        let created = self_created();
        let result = inspect(std::process::id(), created, false).unwrap();
        assert!(result.committed_bytes > 0);
        assert_eq!(
            result.committed_bytes,
            result.private_bytes
                + result.mapped_bytes
                + result.image_bytes
                + result.other_committed_bytes
        );
        assert!(result.largest_regions.len() <= TOP_REGIONS);
        assert!(!result.pages.requested);
    }

    #[test]
    fn wrong_identity_is_rejected() {
        let created = self_created();
        assert!(inspect(std::process::id(), created - 1, true).is_err());
        assert!(verify(std::process::id(), created - 1).is_err());
        assert!(inspect(std::process::id(), 0, false).is_err());
    }

    #[test]
    fn working_set_flags_are_counted_only_for_valid_pages() {
        let mut pages = PageCoverage::default();
        count_page(0, &mut pages);
        count_page(1, &mut pages);
        count_page(1 | (7 << 1) | (1 << 15), &mut pages);
        assert_eq!(
            (
                pages.examined_pages,
                pages.invalid_pages,
                pages.private_pages
            ),
            (3, 1, 1)
        );
        assert_eq!(
            (
                pages.shareable_pages,
                pages.shared_pages,
                pages.saturated_pages
            ),
            (1, 1, 1)
        );
    }
}
