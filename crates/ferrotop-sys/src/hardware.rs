use crate::{Error, Result};
use windows_sys::Win32::System::ProcessStatus::{GetPerformanceInfo, PERFORMANCE_INFORMATION};
/// The kernel's memory counters, in bytes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MemoryCounters {
    pub physical_total: u64,
    pub physical_available: u64,
    pub commit_total: u64,
    pub commit_limit: u64,
    pub system_cache: u64,
    pub paged_pool: u64,
    pub nonpaged_pool: u64,
}

pub fn memory_counters() -> Result<MemoryCounters> {
    let mut info = PERFORMANCE_INFORMATION {
        cb: size_of::<PERFORMANCE_INFORMATION>() as u32,
        CommitTotal: 0,
        CommitLimit: 0,
        CommitPeak: 0,
        PhysicalTotal: 0,
        PhysicalAvailable: 0,
        SystemCache: 0,
        KernelTotal: 0,
        KernelPaged: 0,
        KernelNonpaged: 0,
        PageSize: 0,
        HandleCount: 0,
        ProcessCount: 0,
        ThreadCount: 0,
    };
    // SAFETY: `info` is a writable PERFORMANCE_INFORMATION of the size passed.
    if unsafe { GetPerformanceInfo(&mut info, info.cb) } == 0 {
        return Err(Error::last_win32("GetPerformanceInfo"));
    }
    let pages = |count: usize| count as u64 * info.PageSize as u64;
    Ok(MemoryCounters {
        physical_total: pages(info.PhysicalTotal),
        physical_available: pages(info.PhysicalAvailable),
        commit_total: pages(info.CommitTotal),
        commit_limit: pages(info.CommitLimit),
        system_cache: pages(info.SystemCache),
        paged_pool: pages(info.KernelPaged),
        nonpaged_pool: pages(info.KernelNonpaged),
    })
}
