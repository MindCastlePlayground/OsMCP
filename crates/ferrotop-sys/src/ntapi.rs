//! Raw NT definitions that `windows-sys` doesn't cover, ported from phnt.

/// `UNICODE_STRING`. `length` is in bytes, not characters.
#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct UnicodeString {
    pub length: u16,
    pub maximum_length: u16,
    pub buffer: *const u16,
}

/// `SYSTEM_PROCESS_INFORMATION` (phnt `ntexapi.h`), without the trailing thread array.
#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct SystemProcessInformation {
    pub next_entry_offset: u32,
    pub number_of_threads: u32,
    pub working_set_private_size: u64,
    pub hard_fault_count: u32,
    pub number_of_threads_high_watermark: u32,
    pub cycle_time: u64,
    pub create_time: i64,
    pub user_time: i64,
    pub kernel_time: i64,
    pub image_name: UnicodeString,
    pub base_priority: i32,
    pub unique_process_id: usize,
    pub inherited_from_unique_process_id: usize,
    pub handle_count: u32,
    pub session_id: u32,
    pub unique_process_key: usize,
    pub peak_virtual_size: usize,
    pub virtual_size: usize,
    pub page_fault_count: u32,
    pub peak_working_set_size: usize,
    pub working_set_size: usize,
    pub quota_peak_paged_pool_usage: usize,
    pub quota_paged_pool_usage: usize,
    pub quota_peak_non_paged_pool_usage: usize,
    pub quota_non_paged_pool_usage: usize,
    pub pagefile_usage: usize,
    pub peak_pagefile_usage: usize,
    pub private_page_count: usize,
    pub read_operation_count: i64,
    pub write_operation_count: i64,
    pub other_operation_count: i64,
    pub read_transfer_count: i64,
    pub write_transfer_count: i64,
    pub other_transfer_count: i64,
}

// Pin the layouts to the offsets the kernel uses so a typo can't silently misread memory.
#[cfg(target_pointer_width = "64")]
const _: () = {
    use std::mem::{offset_of, size_of};
    assert!(size_of::<UnicodeString>() == 16);
    assert!(size_of::<SystemProcessInformation>() == 0x100);
    assert!(offset_of!(SystemProcessInformation, cycle_time) == 0x18);
    assert!(offset_of!(SystemProcessInformation, image_name) == 0x38);
    assert!(offset_of!(SystemProcessInformation, unique_process_id) == 0x50);
    assert!(offset_of!(SystemProcessInformation, handle_count) == 0x60);
    assert!(offset_of!(SystemProcessInformation, page_fault_count) == 0x80);
    assert!(offset_of!(SystemProcessInformation, pagefile_usage) == 0xB8);
    assert!(offset_of!(SystemProcessInformation, other_transfer_count) == 0xF8);
};
