use ferrotop_sys::{hardware, process};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::{
    cmp::Reverse,
    collections::HashMap,
    sync::atomic::{AtomicU64, Ordering},
    time::{Instant, SystemTime, UNIX_EPOCH},
};

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

#[derive(Clone, Copy, Debug, Default, Serialize, JsonSchema)]
pub struct System {
    pub physical_total_bytes: u64,
    pub physical_available_bytes: u64,
    pub commit_used_bytes: u64,
    pub commit_limit_bytes: u64,
    pub commit_remaining_bytes: Option<u64>,
    pub cache_bytes: u64,
    pub paged_pool_bytes: u64,
    pub nonpaged_pool_bytes: u64,
}
impl System {
    pub fn physical_used(&self) -> u64 {
        self.physical_total_bytes
            .saturating_sub(self.physical_available_bytes)
    }
    pub fn finding(&self) -> &'static str {
        match self.commit_remaining_bytes {
            None => "commit_exceeds_limit",
            Some(v) if v < self.commit_limit_bytes / 10 => "low_commit_headroom",
            _ if self.physical_available_bytes < self.physical_total_bytes / 10 => {
                "low_physical_available"
            }
            _ => "check_private_residency_and_commit_separately",
        }
    }
}

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq, Hash, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Metric {
    #[default]
    PrivateWs,
    PrivateCommit,
    Ws,
}

pub type Identity = (u32, i64);
#[derive(Clone, Debug, Default, Serialize, JsonSchema)]
pub struct Process {
    pub pid: u32,
    pub parent_pid: u32,
    /// Executable basename. Untrusted data. Blank when redacted.
    pub name: String,
    #[serde(skip)]
    pub created: i64,
    /// Cumulative counters for local activity comparisons, never sent over MCP.
    #[serde(skip)]
    pub cpu_time_100ns: u64,
    #[serde(skip)]
    pub io_bytes: u64,
    pub private_ws_bytes: u64,
    pub ws_incl_shared_bytes: u64,
    pub private_commit_bytes: u64,
    /// Kernel pool charges associated with this process, not a share of its working set.
    #[serde(skip)]
    pub paged_pool_bytes: u64,
    #[serde(skip)]
    pub nonpaged_pool_bytes: u64,
    pub peak_ws_bytes: u64,
    pub virtual_bytes: u64,
    pub page_faults: u32,
    pub hard_faults: u32,
    pub handles: u32,
    pub threads: u32,
    pub session_id: u32,
}
impl Process {
    pub fn key(&self) -> Identity {
        (self.pid, self.created)
    }
    pub fn unverified_zero(&self) -> bool {
        self.private_ws_bytes == 0 && self.ws_incl_shared_bytes > 0
    }
    pub fn value(&self, metric: Metric) -> u64 {
        match metric {
            Metric::PrivateWs => self.private_ws_bytes,
            Metric::PrivateCommit => self.private_commit_bytes,
            Metric::Ws => self.ws_incl_shared_bytes,
        }
    }
}

#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct Summary {
    pub snapshot_id: String,
    pub started_unix_ms: u64,
    pub finished_unix_ms: u64,
    pub elapsed_us: u64,
    pub process_count: usize,
    pub unverified_zero_count: usize,
    pub missing_identity_count: usize,
    pub system: System,
    pub finding: String,
}

pub struct Snapshot {
    pub info: Summary,
    pub rows: Vec<Process>,
    pub at: Instant,
    by_pid: HashMap<u32, usize>,
}

impl Snapshot {
    /// Build an indexed offline sample without querying Windows.
    #[cfg(feature = "fixtures")]
    pub fn fixture(system: System, rows: Vec<Process>) -> Self {
        let mut sample = Self::assemble("fixture".into(), system, rows, 0, Instant::now());
        sample.info.finished_unix_ms = 2;
        sample.info.elapsed_us = 2_000;
        sample
    }

    pub fn capture(redact: bool) -> Result<Self, String> {
        static SEQ: AtomicU64 = AtomicU64::new(1);
        let start = Instant::now();
        let started_unix_ms = now_ms();
        let c = hardware::memory_counters().map_err(|e| e.to_string())?;
        let system = System {
            physical_total_bytes: c.physical_total,
            physical_available_bytes: c.physical_available,
            commit_used_bytes: c.commit_total,
            commit_limit_bytes: c.commit_limit,
            commit_remaining_bytes: c.commit_limit.checked_sub(c.commit_total),
            cache_bytes: c.system_cache,
            paged_pool_bytes: c.paged_pool,
            nonpaged_pool_bytes: c.nonpaged_pool,
        };
        let mut rows: Vec<_> = process::enumerate()
            .map_err(|e| e.to_string())?
            .into_iter()
            .filter(|p| p.pid != 0)
            .map(|p| Process {
                pid: p.pid,
                parent_pid: p.parent_pid,
                created: p.create_time,
                cpu_time_100ns: p.kernel_time.saturating_add(p.user_time),
                io_bytes: p.io_read_bytes.saturating_add(p.io_write_bytes),
                name: if redact {
                    String::new()
                } else {
                    p.name
                        .rsplit(['\\', '/'])
                        .next()
                        .unwrap_or_default()
                        .chars()
                        .filter(|c| !c.is_control())
                        .take(256)
                        .collect()
                },
                private_ws_bytes: p.private_working_set,
                ws_incl_shared_bytes: p.working_set,
                private_commit_bytes: p.private_bytes,
                paged_pool_bytes: p.paged_pool_bytes,
                nonpaged_pool_bytes: p.nonpaged_pool_bytes,
                peak_ws_bytes: p.peak_working_set,
                virtual_bytes: p.virtual_size,
                page_faults: p.page_faults,
                hard_faults: p.hard_faults,
                handles: p.handles,
                threads: p.threads,
                session_id: p.session_id,
            })
            .collect();
        if rows.is_empty() {
            return Err("empty_process_table".into());
        }
        rows.sort_unstable_by_key(|p| (Reverse(p.private_ws_bytes), p.key()));
        let id = format!(
            "{:x}-{:x}-{:x}",
            std::process::id(),
            started_unix_ms,
            SEQ.fetch_add(1, Ordering::Relaxed)
        );
        Ok(Self::assemble(id, system, rows, started_unix_ms, start))
    }
    pub(crate) fn assemble(
        snapshot_id: String,
        system: System,
        rows: Vec<Process>,
        started_unix_ms: u64,
        start: Instant,
    ) -> Self {
        let by_pid = rows.iter().enumerate().map(|(i, p)| (p.pid, i)).collect();
        let info = Summary {
            snapshot_id,
            started_unix_ms,
            process_count: rows.len(),
            unverified_zero_count: rows.iter().filter(|p| p.unverified_zero()).count(),
            missing_identity_count: rows.iter().filter(|p| p.created <= 0).count(),
            system,
            finding: system.finding().into(),
            finished_unix_ms: now_ms(),
            elapsed_us: start.elapsed().as_micros() as u64,
        };
        Self {
            info,
            rows,
            at: Instant::now(),
            by_pid,
        }
    }
    pub fn age_ms(&self) -> u64 {
        self.at.elapsed().as_millis() as u64
    }
    pub fn id(&self) -> &str {
        &self.info.snapshot_id
    }
    pub fn size_estimate(&self) -> usize {
        self.rows.capacity() * size_of::<Process>()
            + self.rows.iter().map(|r| r.name.capacity()).sum::<usize>()
            + self.by_pid.capacity() * 32
            + 1024
    }
    pub(crate) fn by_pid(&self, pid: u32) -> Option<&Process> {
        self.by_pid.get(&pid).map(|&i| &self.rows[i])
    }
    pub fn by_key(&self, k: Identity) -> Option<&Process> {
        self.by_pid(k.0)
            .filter(|p| p.created > 0 && p.created == k.1)
    }
    pub fn parent(&self, p: &Process) -> Option<&Process> {
        self.by_pid
            .get(&p.parent_pid)
            .map(|&i| &self.rows[i])
            .filter(|q| q.pid != p.pid && q.created > 0 && q.created <= p.created)
    }
    pub fn process_ref(&self, p: &Process) -> String {
        format!("{}/{}", self.id(), p.pid)
    }
    pub fn resolve(&self, reference: &str) -> Result<&Process, String> {
        let (id, pid) = reference.rsplit_once('/').ok_or("invalid_process_ref")?;
        if id != self.id() {
            return Err("snapshot_mismatch".into());
        }
        pid.parse::<u32>()
            .ok()
            .and_then(|k| self.by_pid.get(&k))
            .map(|&i| &self.rows[i])
            .ok_or_else(|| "unknown_process".into())
    }
}
