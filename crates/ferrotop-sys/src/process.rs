use std::sync::atomic::{AtomicUsize, Ordering};

use crate::buffer::{AlignedBuffer, query_system_information, read_pod, unicode_string_in};
use crate::ntapi::SystemProcessInformation as RawProcess;
use crate::{Error, Result};
use windows_sys::Wdk::System::SystemInformation::SystemProcessInformation;

/// One process as reported by `NtQuerySystemInformation(SystemProcessInformation)`.
///
/// Times are in 100 ns units; `create_time` counts from 1601-01-01 UTC.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProcessInfo {
    pub pid: u32,
    pub parent_pid: u32,
    pub name: String,
    pub create_time: i64,
    pub kernel_time: u64,
    pub user_time: u64,
    pub cycle_time: u64,
    pub threads: u32,
    pub handles: u32,
    pub session_id: u32,
    pub base_priority: i32,
    pub working_set: u64,
    pub private_working_set: u64,
    pub private_bytes: u64,
    pub paged_pool_bytes: u64,
    pub nonpaged_pool_bytes: u64,
    pub peak_working_set: u64,
    pub virtual_size: u64,
    pub page_faults: u32,
    pub hard_faults: u32,
    pub io_read_bytes: u64,
    pub io_write_bytes: u64,
    pub io_other_bytes: u64,
    pub io_read_ops: u64,
    pub io_write_ops: u64,
    pub io_other_ops: u64,
}

/// Remembers the last buffer size so steady-state refreshes need a single syscall.
static PROCESS_BUFFER_HINT: AtomicUsize = AtomicUsize::new(0x10_0000);

/// Lists every process on the system.
pub fn enumerate() -> Result<Vec<ProcessInfo>> {
    let mut buffer = AlignedBuffer::new(PROCESS_BUFFER_HINT.load(Ordering::Relaxed));
    let len = query_system_information(SystemProcessInformation, &mut buffer)?;
    PROCESS_BUFFER_HINT.store(buffer.capacity(), Ordering::Relaxed);
    parse_processes(buffer.bytes(len))
}

pub(crate) fn parse_processes(bytes: &[u8]) -> Result<Vec<ProcessInfo>> {
    let malformed = || Error::Malformed {
        call: "NtQuerySystemInformation(SystemProcessInformation)",
    };
    let mut processes = Vec::with_capacity(512);
    let mut offset = 0usize;
    loop {
        let raw: RawProcess = read_pod(bytes, offset).ok_or_else(malformed)?;
        let name = unicode_string_in(bytes, &raw.image_name).ok_or_else(malformed)?;
        let info = ProcessInfo::from_raw(&raw, name).ok_or_else(malformed)?;
        processes.push(info);
        match raw.next_entry_offset {
            0 => break,
            next => offset = offset.checked_add(next as usize).ok_or_else(malformed)?,
        }
    }
    Ok(processes)
}

impl ProcessInfo {
    fn from_raw(raw: &RawProcess, name: String) -> Option<Self> {
        Some(Self {
            pid: u32::try_from(raw.unique_process_id).ok()?,
            parent_pid: u32::try_from(raw.inherited_from_unique_process_id).ok()?,
            name,
            create_time: raw.create_time,
            kernel_time: non_negative(raw.kernel_time),
            user_time: non_negative(raw.user_time),
            cycle_time: raw.cycle_time,
            threads: raw.number_of_threads,
            handles: raw.handle_count,
            session_id: raw.session_id,
            base_priority: raw.base_priority,
            working_set: raw.working_set_size as u64,
            private_working_set: raw.working_set_private_size,
            private_bytes: raw.pagefile_usage as u64,
            paged_pool_bytes: raw.quota_paged_pool_usage as u64,
            nonpaged_pool_bytes: raw.quota_non_paged_pool_usage as u64,
            peak_working_set: raw.peak_working_set_size as u64,
            virtual_size: raw.virtual_size as u64,
            page_faults: raw.page_fault_count,
            hard_faults: raw.hard_fault_count,
            io_read_bytes: non_negative(raw.read_transfer_count),
            io_write_bytes: non_negative(raw.write_transfer_count),
            io_other_bytes: non_negative(raw.other_transfer_count),
            io_read_ops: non_negative(raw.read_operation_count),
            io_write_ops: non_negative(raw.write_operation_count),
            io_other_ops: non_negative(raw.other_operation_count),
        })
    }
}

pub(crate) fn non_negative(value: i64) -> u64 {
    u64::try_from(value).unwrap_or(0)
}
