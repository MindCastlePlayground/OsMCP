use super::local;
use super::usage::Row;
use std::{
    collections::{BTreeMap, HashMap},
    path::PathBuf,
    sync::OnceLock,
};

type Key = [u8; 4];

#[derive(Default)]
pub(super) struct Tags {
    entries: BTreeMap<Key, [i64; 2]>,
    pub error: Option<String>,
}

impl Tags {
    pub fn capture() -> Self {
        let mut result = Self::default();
        match osmcp_memory::pool_tags() {
            Ok(list) => {
                for item in list {
                    let n = result.entries.entry(item.tag).or_default();
                    n[0] += item.paged_bytes as i64;
                    n[1] += item.nonpaged_bytes as i64;
                }
            }
            Err(e) => result.error = Some(e),
        }
        result
    }

    pub fn rows(&self, paged: bool, baseline: Option<&Self>) -> Vec<Row<Key>> {
        let k = usize::from(!paged);
        let mut rows = Vec::with_capacity(self.entries.len());
        let base = baseline.filter(|b| b.error.is_none());
        for (&tag, bytes) in &self.entries {
            let n = bytes[k];
            let delta = base.map(|b| n - b.entries.get(&tag).map_or(0, |a| a[k]));
            if n > 0 || delta.is_some_and(|d| d != 0) {
                rows.push(Row {
                    item: tag,
                    current: Some(n),
                    delta,
                });
            }
        }
        if let Some(b) = base {
            for (&tag, bytes) in &b.entries {
                if bytes[k] > 0 && !self.entries.contains_key(&tag) {
                    rows.push(Row {
                        item: tag,
                        current: Some(0),
                        delta: Some(-bytes[k]),
                    });
                }
            }
        }
        rows
    }
}

pub(super) fn code(tag: Key) -> String {
    if tag.iter().all(|b| b.is_ascii_graphic() || *b == b' ') {
        String::from_utf8_lossy(&tag).into_owned()
    } else {
        format!("{:08X}", u32::from_be_bytes(tag))
    }
}

// Use the installed Debugging Tools dictionary, matching case-sensitive tags only.
fn installed_dictionary() -> Option<PathBuf> {
    use windows_sys::Win32::System::Registry::{RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ};
    let mut buf = [0u16; 1024];
    let mut size = std::mem::size_of_val(&buf) as u32;
    let result = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            windows_sys::core::w!("SOFTWARE\\Microsoft\\Windows Kits\\Installed Roots"),
            windows_sys::core::w!("KitsRoot10"),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            buf.as_mut_ptr().cast(),
            &mut size,
        )
    };
    if result != 0 {
        return None;
    }
    let path = PathBuf::from(String::from_utf16_lossy(
        &buf[..buf.iter().position(|&v| v == 0)?],
    ))
    .join(r"Debuggers\x64\triage\pooltag.txt");
    crate::scan::ensure_local(&path).is_ok().then_some(path)
}

pub(super) fn dictionary() -> &'static HashMap<Key, String> {
    static DICT: OnceLock<HashMap<Key, String>> = OnceLock::new();
    DICT.get_or_init(|| {
        let mut items = HashMap::new();
        if let Some(data) = installed_dictionary().and_then(|path| std::fs::read(path).ok()) {
            for line in String::from_utf8_lossy(&data).lines() {
                let Some((key, description)) = line.split_once(" - ") else {
                    continue;
                };
                if let Ok(tag) = <[u8; 4]>::try_from(key.as_bytes()) {
                    let text = description.split_whitespace().collect::<Vec<_>>().join(" ");
                    items.entry(tag).or_insert(text);
                }
            }
        }
        items
    })
}

pub(super) fn caption(key: &Key) -> &str {
    match key {
        b"MmSt" => local("映射区原型页表项", "Section prototype PTEs"),
        b"FMfn" => local("文件过滤器 · 名称缓存", "Filter name cache"),
        b"FMsc" => local("文件过滤器 · 区段上下文", "Filter section context"),
        b"FMsl" => local("文件过滤器 · 流列表", "Filter stream list"),
        b"Ntff" => local("NTFS 文件控制块", "NTFS file control blocks"),
        b"NtfF" => local("NTFS 索引控制块", "NTFS index control blocks"),
        b"NtFU" => local("NTFS 更改日志", "NTFS change journal"),
        b"NtxF" => local("NTFS 非分页控制块", "NTFS nonpaged blocks"),
        b"MmCa" => local("映射文件控制区", "File control areas"),
        b"IoNm" => local("I/O 名称解析", "I/O names"),
        b"File" => local("文件对象", "File objects"),
        b"Cont" => local("驱动连续物理内存", "Contiguous driver RAM"),
        b"EtwB" => local("事件跟踪缓冲区", "Trace buffers"),
        b"Thre" => local("线程对象", "Thread objects"),
        _ => dictionary()
            .get(key)
            .map(|s| s.split(" - ").next().unwrap_or(s))
            .filter(|s| *s != "<unknown>")
            .unwrap_or_else(|| local("组件未识别", "Unknown component")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tags_compare_the_same_pool_and_keep_releases() {
        let mut before = Tags::default();
        before.entries.insert(*b"File", [10, 32]);
        let mut after = Tags::default();
        after.entries.insert(*b"MmSt", [45, 6]);
        let rows = after.rows(true, Some(&before));
        assert_eq!(rows[0].delta, Some(45));
        assert_eq!(rows[1].delta, Some(-10));
        assert_eq!(after.rows(false, None)[0].current, Some(6));
        before.error = Some("unavailable".into());
        assert!(after.rows(true, Some(&before))[0].delta.is_none());
    }
}
