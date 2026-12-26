use crate::{Process, Snapshot};
use schemars::JsonSchema;
use serde::Serialize;
use std::cmp::Reverse;

#[derive(Clone, Copy, Debug, Serialize, JsonSchema)]
pub struct Delta {
    pub private_commit_bytes: i64,
    pub private_ws_bytes: i64,
    pub ws_incl_shared_bytes: i64,
    pub hard_faults: Option<u32>,
    pub page_faults: Option<u32>,
    pub finding: &'static str,
}
impl Delta {
    pub fn between(a: &Process, b: &Process) -> Option<Self> {
        if a.key() != b.key() || a.created <= 0 {
            return None;
        }
        let private_commit_bytes = change(a.private_commit_bytes, b.private_commit_bytes);
        let private_ws_bytes = change(a.private_ws_bytes, b.private_ws_bytes);
        let ws_incl_shared_bytes = change(a.ws_incl_shared_bytes, b.ws_incl_shared_bytes);
        let finding = if a.unverified_zero() || b.unverified_zero() {
            "verify_reported_zero"
        } else if private_commit_bytes > 0 && private_ws_bytes < private_commit_bytes / 4 {
            "commit_growth_without_similar_residency"
        } else if ws_incl_shared_bytes > 0 && private_ws_bytes < ws_incl_shared_bytes / 4 {
            "check_shared_mappings"
        } else if private_ws_bytes > 0 {
            "private_residency_increased"
        } else {
            "no_private_residency_increase"
        };
        Some(Self {
            private_commit_bytes,
            private_ws_bytes,
            ws_incl_shared_bytes,
            hard_faults: b.hard_faults.checked_sub(a.hard_faults),
            page_faults: b.page_faults.checked_sub(a.page_faults),
            finding,
        })
    }
}
fn change(a: u64, b: u64) -> i64 {
    b as i64 - a as i64
}

#[derive(Clone, Copy, Debug)]
pub enum ProcessChange {
    Matched(Delta),
    New,
    Incomparable,
}

impl Snapshot {
    /// A reused PID with known creation times represents a new process.
    pub fn change_to(&self, p: &Process) -> ProcessChange {
        if p.created <= 0 {
            return ProcessChange::Incomparable;
        }
        match self.by_pid(p.pid) {
            Some(old) if old.created <= 0 => ProcessChange::Incomparable,
            Some(old) if old.created == p.created => {
                ProcessChange::Matched(Delta::between(old, p).unwrap())
            }
            _ => ProcessChange::New,
        }
    }
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct Change {
    pub process_ref: String,
    pub name: String,
    pub delta: Delta,
}
#[derive(Debug, Serialize, JsonSchema)]
pub struct Diff {
    pub before_id: String,
    pub after_id: String,
    pub interval_ms: u64,
    pub physical_available_delta_bytes: i64,
    pub commit_delta_bytes: i64,
    pub commit_limit_delta_bytes: i64,
    pub paged_pool_delta_bytes: i64,
    pub nonpaged_pool_delta_bytes: i64,
    pub matched: usize,
    pub new_count: usize,
    pub exited_count: usize,
    pub incomparable_count: usize,
    pub largest_changes: Vec<Change>,
    /// Most negative private commit changes first, including releases hidden by a growth ranking.
    pub largest_decreases: Vec<Change>,
    pub new_refs: Vec<String>,
    pub exited_refs: Vec<String>,
    pub incomparable_refs: Vec<String>,
}
pub fn compare(a: &Snapshot, b: &Snapshot, limit: usize) -> Result<Diff, String> {
    if a.at >= b.at {
        return Err("expected_distinct_snapshots_in_time_order".into());
    }
    let (x, y) = (a.info.system, b.info.system);
    let mut changes = Vec::new();
    let mut new_refs = Vec::new();
    let mut exited_refs = Vec::new();
    let mut incomparable_refs = Vec::new();
    for p in &b.rows {
        match a.change_to(p) {
            ProcessChange::Matched(d) => changes.push((p, d)),
            ProcessChange::Incomparable => incomparable_refs.push(b.process_ref(p)),
            ProcessChange::New => new_refs.push(b.process_ref(p)),
        }
    }
    for p in &a.rows {
        if p.created <= 0 {
            incomparable_refs.push(a.process_ref(p))
        } else if b.by_key(p.key()).is_none() {
            if b.by_pid(p.pid).is_some_and(|q| q.created <= 0) {
                incomparable_refs.push(a.process_ref(p))
            } else {
                exited_refs.push(a.process_ref(p))
            }
        }
    }
    let matched = changes.len();
    changes.sort_unstable_by_key(|(p, d)| {
        (
            Reverse(d.private_commit_bytes),
            Reverse(d.private_ws_bytes),
            p.key(),
        )
    });
    let largest_decreases = changes
        .iter()
        .rev()
        .take_while(|(_, delta)| delta.private_commit_bytes < 0)
        .take(limit)
        .map(|(p, delta)| Change {
            process_ref: b.process_ref(p),
            name: p.name.clone(),
            delta: *delta,
        })
        .collect();
    let largest_changes = changes
        .into_iter()
        .take(limit)
        .map(|(p, delta)| Change {
            process_ref: b.process_ref(p),
            name: p.name.clone(),
            delta,
        })
        .collect();
    let (new_count, exited_count, incomparable_count) =
        (new_refs.len(), exited_refs.len(), incomparable_refs.len());
    new_refs.truncate(limit);
    exited_refs.truncate(limit);
    incomparable_refs.truncate(limit);
    Ok(Diff {
        before_id: a.id().into(),
        after_id: b.id().into(),
        interval_ms: (b.at - a.at).as_millis() as u64,
        physical_available_delta_bytes: change(
            x.physical_available_bytes,
            y.physical_available_bytes,
        ),
        commit_delta_bytes: change(x.commit_used_bytes, y.commit_used_bytes),
        commit_limit_delta_bytes: change(x.commit_limit_bytes, y.commit_limit_bytes),
        paged_pool_delta_bytes: change(x.paged_pool_bytes, y.paged_pool_bytes),
        nonpaged_pool_delta_bytes: change(x.nonpaged_pool_bytes, y.nonpaged_pool_bytes),
        matched,
        new_count,
        exited_count,
        incomparable_count,
        largest_changes,
        largest_decreases,
        new_refs,
        exited_refs,
        incomparable_refs,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn p(pid: u32, created: i64, n: u64) -> Process {
        Process {
            pid,
            created,
            private_commit_bytes: n,
            ..Default::default()
        }
    }
    fn frame(id: &str, rows: Vec<Process>) -> Snapshot {
        Snapshot::assemble(
            id.into(),
            Default::default(),
            rows,
            0,
            std::time::Instant::now(),
        )
    }
    #[test]
    fn classifies_process_identity() {
        let a = frame("a", vec![p(1, 10, 20), p(2, 0, 30)]);
        match a.change_to(&p(1, 10, 25)) {
            ProcessChange::Matched(d) => assert_eq!(d.private_commit_bytes, 5),
            other => panic!("expected matched, got {other:?}"),
        }
        assert!(matches!(a.change_to(&p(1, 11, 25)), ProcessChange::New));
        assert!(matches!(a.change_to(&p(3, 12, 25)), ProcessChange::New));
        assert!(matches!(
            a.change_to(&p(1, 0, 25)),
            ProcessChange::Incomparable
        ));
        assert!(matches!(
            a.change_to(&p(2, 12, 25)),
            ProcessChange::Incomparable
        ));
    }
    #[test]
    fn missing_identity_on_either_side_keeps_both_refs_incomparable() {
        let a = frame("a", vec![p(1, 10, 20), p(2, 0, 30)]);
        let b = frame("b", vec![p(1, 0, 25), p(2, 12, 35)]);
        let d = compare(&a, &b, 10).unwrap();
        assert_eq!(
            (d.matched, d.new_count, d.exited_count, d.incomparable_count),
            (0, 0, 0, 4)
        );
        assert_eq!(d.incomparable_refs, ["b/1", "b/2", "a/1", "a/2"]);
    }
    #[test]
    fn a_release_stays_visible_when_growth_fills_the_page() {
        let a = frame("a", vec![p(7, 1, 100), p(8, 3, 5)]);
        let b = frame("b", vec![p(7, 1, 1), p(8, 3, 15)]);
        let d = compare(&a, &b, 1).unwrap();
        assert_eq!(d.largest_changes[0].delta.private_commit_bytes, 10);
        assert_eq!(d.largest_decreases[0].delta.private_commit_bytes, -99);
    }
    #[test]
    fn reuse_and_missing_identity_are_never_subtracted() {
        let a = frame("a", vec![p(7, 1, 100), p(6, 0, 100), p(8, 3, 5)]);
        let b = frame("b", vec![p(7, 2, 90), p(6, 0, 100), p(8, 3, 15)]);
        let d = compare(&a, &b, 5).unwrap();
        assert_eq!(
            (d.matched, d.new_count, d.exited_count, d.incomparable_count),
            (1, 1, 1, 2)
        );
        assert_eq!(d.largest_changes[0].delta.private_commit_bytes, 10);
        assert!(compare(&b, &a, 5).is_err());
        assert!(b.resolve("a/7").is_err());
    }
    #[test]
    fn separate_commit_and_shared_growth() {
        let a = p(1, 2, 0);
        let mut b = p(1, 2, 65536);
        assert_eq!(
            Delta::between(&a, &b).unwrap().finding,
            "commit_growth_without_similar_residency"
        );
        b.private_commit_bytes = 0;
        b.ws_incl_shared_bytes = 65536;
        b.private_ws_bytes = 4096;
        assert_eq!(
            Delta::between(&a, &b).unwrap().finding,
            "check_shared_mappings"
        );
    }
}
