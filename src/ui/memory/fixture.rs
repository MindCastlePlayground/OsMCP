//! Offline snapshots for the same channel, sorting and charts as live samples.
use super::{
    mpsc, usage::Usage, Duration, Identity, MemoryView, Process, Sample, Snapshot, System,
};

const MIB: u64 = 1 << 20;
const IMAGES: &[(&str, u64)] = &[
    ("editor.exe", 2450),
    ("chrome.exe", 1780),
    ("explorer.exe", 690),
    ("chrome.exe", 620),
    ("MsMpEng.exe", 490),
    ("search.exe", 404),
    ("dwm.exe", 330),
    ("terminal.exe", 240),
    ("notes.exe", 195),
    ("spoolsv.exe", 85),
    ("services.exe", 72),
    ("System", 35),
];

pub(super) fn image_name(key: Identity) -> &'static str {
    IMAGES[(key.0 - 4000) as usize].0
}

impl MemoryView {
    pub(crate) fn fixture() -> Self {
        let system = System {
            physical_total_bytes: 16384 * MIB,
            physical_available_bytes: 6530 * MIB,
            commit_used_bytes: 14600 * MIB,
            commit_limit_bytes: 24576 * MIB,
            commit_remaining_bytes: Some(9976 * MIB),
            cache_bytes: 836 * MIB,
            paged_pool_bytes: 472 * MIB,
            nonpaged_pool_bytes: 316 * MIB,
        };
        let rows = IMAGES
            .iter()
            .enumerate()
            .map(|(i, &(name, size))| Process {
                name: name.into(),
                pid: 4000 + i as u32,
                created: 100 + i as i64,
                threads: 32 - i as u32,
                handles: 510 - i as u32 * 20,
                private_ws_bytes: size * MIB,
                private_commit_bytes: (size + 250) * MIB,
                ws_incl_shared_bytes: (size + 95) * MIB,
                peak_ws_bytes: (size + 160) * MIB,
                virtual_bytes: (size + 970) * MIB,
                ..Default::default()
            })
            .collect();
        let snapshot = Snapshot::fixture(system, rows);
        let usage = Usage::new(system, Default::default(), &snapshot.rows);
        let mut view = Self::default();
        for age in (1..=60).rev() {
            let mut tick = system;
            let delta = (age * 12 + (age * 73) % 200) * MIB;
            tick.physical_available_bytes += delta;
            tick.commit_used_bytes -= delta + (age * 11 % 300) * MIB;
            view.series
                .push_back((snapshot.at - Duration::from_secs(age), tick));
        }
        let (tx, rx) = mpsc::sync_channel(1);
        tx.send(Ok(Sample { snapshot, usage })).unwrap();
        view.pending = Some(rx);
        view
    }

    pub(crate) fn assert_filter(&self, query: &str, matches: usize) {
        assert_eq!(self.filter, query);
        assert_eq!(self.indices.len(), matches);
    }

    pub(crate) fn set_sample_error(&mut self, failed: bool) {
        self.error = failed.then(|| "Access denied (5)".to_owned());
    }
}
