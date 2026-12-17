//! Bounds-checked access to buffers filled in by the kernel.

use std::ffi::c_void;
use std::mem::size_of;

use windows_sys::Wdk::System::SystemInformation::{
    NtQuerySystemInformation, SYSTEM_INFORMATION_CLASS,
};
use windows_sys::Win32::Foundation::{
    STATUS_BUFFER_OVERFLOW, STATUS_BUFFER_TOO_SMALL, STATUS_INFO_LENGTH_MISMATCH,
};

use crate::ntapi::{SystemProcessInformation, UnicodeString};
use crate::{Error, Result};

/// Largest buffer we'll allocate for a single query, so a bogus size can't exhaust memory.
const MAX_BUFFER: usize = 256 * 1024 * 1024;

/// A zeroed, 8-byte-aligned buffer for NT query APIs.
pub(crate) struct AlignedBuffer {
    words: Vec<u64>,
}

impl AlignedBuffer {
    pub fn new(bytes: usize) -> Self {
        Self {
            words: vec![0; bytes.div_ceil(8).max(1)],
        }
    }

    pub fn capacity(&self) -> usize {
        self.words.len() * 8
    }

    /// The capacity to report to the kernel. Under-reporting is always safe.
    pub fn capacity_u32(&self) -> u32 {
        u32::try_from(self.capacity()).unwrap_or(u32::MAX)
    }

    pub fn as_mut_ptr(&mut self) -> *mut c_void {
        self.words.as_mut_ptr().cast()
    }

    /// The first `len` bytes (clamped to the capacity).
    pub fn bytes(&self, len: usize) -> &[u8] {
        let len = len.min(self.capacity());
        // SAFETY: the Vec owns `capacity()` initialized bytes (it is zero-filled and u64 has no
        // padding), `len` is clamped to that, and the slice borrows `self` so it can't dangle.
        unsafe { std::slice::from_raw_parts(self.words.as_ptr().cast::<u8>(), len) }
    }
}

/// True for the statuses NT uses to say "your buffer is too small".
pub(crate) fn is_size_status(status: i32) -> bool {
    matches!(
        status,
        STATUS_INFO_LENGTH_MISMATCH | STATUS_BUFFER_TOO_SMALL | STATUS_BUFFER_OVERFLOW
    )
}

/// Grows `buffer` until `class` fits, then returns how many bytes the kernel wrote.
pub(crate) fn query_system_information(
    class: SYSTEM_INFORMATION_CLASS,
    buffer: &mut AlignedBuffer,
) -> Result<usize> {
    const CALL: &str = "NtQuerySystemInformation";
    for _ in 0..8 {
        let capacity = buffer.capacity_u32();
        let mut needed = 0u32;
        // SAFETY: the pointer/length pair describes memory owned by `buffer` that is writable for
        // `capacity` bytes, and `needed` is a valid out-pointer.
        let status =
            unsafe { NtQuerySystemInformation(class, buffer.as_mut_ptr(), capacity, &mut needed) };
        if status >= 0 {
            return Ok(if needed == 0 {
                capacity
            } else {
                needed.min(capacity)
            } as usize);
        }
        if !is_size_status(status) {
            return Err(Error::Nt { call: CALL, status });
        }
        // Processes can start between calls, so leave some headroom.
        let wanted = (needed as usize)
            .max(buffer.capacity())
            .saturating_add(0x2_0000);
        if wanted > MAX_BUFFER {
            return Err(Error::Malformed { call: CALL });
        }
        *buffer = AlignedBuffer::new(wanted);
    }
    Err(Error::Nt {
        call: CALL,
        status: STATUS_INFO_LENGTH_MISMATCH,
    })
}

/// Marker for `repr(C)` types made only of integers and raw pointers.
///
/// # Safety
/// Every bit pattern must be a valid value of the type.
pub(crate) unsafe trait Pod: Copy {}

// SAFETY: integers and a raw pointer; every bit pattern is valid.
unsafe impl Pod for UnicodeString {}
// SAFETY: integers, raw pointers and a nested `UnicodeString`; every bit pattern is valid.
unsafe impl Pod for SystemProcessInformation {}

/// Reads a `T` at `offset`, or `None` if it would run past the end of `bytes`.
pub(crate) fn read_pod<T: Pod>(bytes: &[u8], offset: usize) -> Option<T> {
    let end = offset.checked_add(size_of::<T>())?;
    let src = bytes.get(offset..end)?;
    // SAFETY: `src` is exactly `size_of::<T>()` readable bytes, `read_unaligned` has no alignment
    // requirement, and `T: Pod` means any bit pattern is a valid `T`.
    Some(unsafe { src.as_ptr().cast::<T>().read_unaligned() })
}

/// Decodes a `UNICODE_STRING` whose characters live inside `bytes`.
///
/// The kernel points `buffer` back into the same allocation; anything pointing elsewhere is
/// rejected rather than dereferenced.
pub(crate) fn unicode_string_in(bytes: &[u8], string: &UnicodeString) -> Option<String> {
    if string.buffer.is_null() || string.length == 0 {
        return Some(String::new());
    }
    let start = string.buffer.addr().checked_sub(bytes.as_ptr().addr())?;
    let end = start.checked_add(usize::from(string.length))?;
    let units: Vec<u16> = bytes
        .get(start..end)?
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&pair| u16::from_le_bytes(pair))
        .collect();
    Some(String::from_utf16_lossy(&units))
}
