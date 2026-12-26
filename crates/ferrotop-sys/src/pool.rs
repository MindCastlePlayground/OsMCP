use std::mem::{offset_of, size_of};

use windows_sys::Wdk::System::SystemInformation::SYSTEM_INFORMATION_CLASS;

use crate::buffer::{AlignedBuffer, Pod, query_system_information, read_pod};
use crate::{Error, Result};

/// Kernel pool usage associated with a raw four-byte allocation tag.
#[derive(Copy, Clone, Debug)]
pub struct PoolTag {
    pub tag: [u8; 4],
    pub paged_bytes: u64,
    pub nonpaged_bytes: u64,
}

// SYSTEM_POOLTAG from phnt ntexapi.h. The SIZE_T fields follow native alignment.
#[repr(C)]
#[derive(Copy, Clone)]
struct RawPoolTag {
    tag: [u8; 4],
    paged_allocs: u32,
    paged_frees: u32,
    paged_used: usize,
    nonpaged_allocs: u32,
    nonpaged_frees: u32,
    nonpaged_used: usize,
}

// SAFETY: all fields are integers or arrays of integers, and every bit pattern is valid.
unsafe impl Pod for RawPoolTag {}

#[repr(C)]
struct RawPoolTagInformation {
    count: u32,
    entries: [RawPoolTag; 0],
}

#[cfg(target_pointer_width = "64")]
const _: () = {
    assert!(offset_of!(RawPoolTagInformation, entries) == 8);
    assert!(size_of::<RawPoolTag>() == 40);
    assert!(offset_of!(RawPoolTag, paged_used) == 16);
    assert!(offset_of!(RawPoolTag, nonpaged_used) == 32);
};

/// Query system-wide pool usage by tag. Failures and malformed responses are surfaced.
pub fn pool_tags() -> Result<Vec<PoolTag>> {
    // SystemPoolTagInformation (SYSTEM_INFORMATION_CLASS).
    const SYSTEM_POOL_TAG_INFORMATION: SYSTEM_INFORMATION_CLASS = 22;
    let mut buffer = AlignedBuffer::new(0x2_0000);
    let len = query_system_information(SYSTEM_POOL_TAG_INFORMATION, &mut buffer)?;
    parse_pool_tags(buffer.bytes(len))
}

fn parse_pool_tags(bytes: &[u8]) -> Result<Vec<PoolTag>> {
    let malformed = || Error::Malformed {
        call: "NtQuerySystemInformation(SystemPoolTagInformation)",
    };
    let count = u32::from_ne_bytes(
        bytes
            .get(..4)
            .ok_or_else(malformed)?
            .try_into()
            .map_err(|_| malformed())?,
    );
    let start = offset_of!(RawPoolTagInformation, entries);
    let length = (count as usize)
        .checked_mul(size_of::<RawPoolTag>())
        .and_then(|size| start.checked_add(size))
        .ok_or_else(malformed)?;
    if length > bytes.len() {
        return Err(malformed());
    }
    let mut tags = Vec::with_capacity(count as usize);
    for index in 0..count as usize {
        let raw: RawPoolTag =
            read_pod(bytes, start + index * size_of::<RawPoolTag>()).ok_or_else(malformed)?;
        if raw.paged_used != 0 || raw.nonpaged_used != 0 {
            tags.push(PoolTag {
                tag: raw.tag,
                paged_bytes: raw.paged_used as u64,
                nonpaged_bytes: raw.nonpaged_used as u64,
            });
        }
    }
    Ok(tags)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> Vec<u8> {
        let start = offset_of!(RawPoolTagInformation, entries);
        let stride = size_of::<RawPoolTag>();
        let mut bytes = vec![0; start + 2 * stride];
        bytes[..4].copy_from_slice(&2u32.to_ne_bytes());
        bytes[start..start + 4].copy_from_slice(&[b'A', 0, 0xff, b' ']);
        let paged = start + offset_of!(RawPoolTag, paged_used);
        let nonpaged = start + offset_of!(RawPoolTag, nonpaged_used);
        bytes[paged..paged + size_of::<usize>()].copy_from_slice(&123usize.to_ne_bytes());
        bytes[nonpaged..nonpaged + size_of::<usize>()].copy_from_slice(&456usize.to_ne_bytes());
        bytes
    }

    #[test]
    fn pool_tags_preserve_raw_tags_and_skip_empty_entries() {
        let tags = parse_pool_tags(&fixture()).unwrap();
        assert_eq!(tags.len(), 1);
        assert_eq!(tags[0].tag, [b'A', 0, 0xff, b' ']);
        assert_eq!(tags[0].paged_bytes, 123);
        assert_eq!(tags[0].nonpaged_bytes, 456);
    }

    #[test]
    fn pool_tags_reject_truncated_or_excessive_count() {
        let mut bytes = fixture();
        bytes.pop();
        assert!(parse_pool_tags(&bytes).is_err());
        bytes[..4].copy_from_slice(&u32::MAX.to_ne_bytes());
        assert!(parse_pool_tags(&bytes).is_err());
        assert!(parse_pool_tags(&[]).is_err());
    }
}
