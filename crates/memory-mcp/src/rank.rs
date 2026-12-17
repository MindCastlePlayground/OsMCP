use osmcp_memory::{Metric, Process, Snapshot, Summary};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::{
    cmp::Reverse,
    collections::{HashMap, hash_map::DefaultHasher},
    hash::{Hash, Hasher},
};

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq, Default, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Group {
    #[default]
    Process,
    Name,
    Tree,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Top {
    pub snapshot_id: String,
    #[serde(default)]
    pub sort_by: Metric,
    #[serde(default)]
    pub group_by: Group,
    /// Filter individual basenames or PID before grouping.
    pub filter: Option<String>,
    /// 1..50, default 5.
    pub limit: Option<usize>,
    pub cursor: Option<String>,
}
pub fn checked(n: Option<usize>) -> Result<usize, String> {
    n.unwrap_or(5)
        .checked_sub(1)
        .filter(|v| *v < 50)
        .map(|v| v + 1)
        .ok_or_else(|| "limit_must_be_1_to_50".into())
}

#[derive(Serialize, JsonSchema, Debug)]
pub struct Row {
    /// Refers to one process or tree root. Not present for a group of names.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub process_ref: Option<String>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub name: String,
    pub count: usize,
    pub private_ws_bytes: u64,
    pub private_commit_bytes: u64,
    pub ws_incl_shared_bytes: u64,
    pub unverified_zeros: usize,
}
impl Row {
    fn from(s: &Snapshot, p: &Process) -> Self {
        Self {
            process_ref: Some(s.process_ref(p)),
            name: p.name.clone(),
            count: 1,
            private_ws_bytes: p.private_ws_bytes,
            private_commit_bytes: p.private_commit_bytes,
            ws_incl_shared_bytes: p.ws_incl_shared_bytes,
            unverified_zeros: p.unverified_zero() as usize,
        }
    }
    fn metric(&self, m: Metric) -> u64 {
        match m {
            Metric::PrivateCommit => self.private_commit_bytes,
            Metric::PrivateWs => self.private_ws_bytes,
            Metric::Ws => self.ws_incl_shared_bytes,
        }
    }
}

#[derive(Serialize, JsonSchema, Debug)]
pub struct Ranking {
    pub snapshot_id: String,
    pub age_ms: u64,
    pub sort_by: Metric,
    pub group_by: Group,
    pub matched_processes: usize,
    pub total_rows: usize,
    pub unverified_zero_count: usize,
    pub rows: Vec<Row>,
    pub next_cursor: Option<String>,
}
pub fn rank(s: &Snapshot, q: Top, redact: bool) -> Result<Ranking, String> {
    let n = checked(q.limit)?;
    if redact && q.group_by == Group::Name {
        return Err("names_redacted".into());
    }
    let filter = q.filter.unwrap_or_default().to_lowercase();
    let mut hasher = DefaultHasher::new();
    (s.id(), q.sort_by, q.group_by, &filter, n).hash(&mut hasher);
    let tag = format!("{:016x}.", hasher.finish());
    let off = match q.cursor {
        None => 0,
        Some(c) => c
            .strip_prefix(&tag)
            .and_then(|n| n.parse::<usize>().ok())
            .ok_or("invalid_cursor")?,
    };
    let mut matched = 0;
    let mut zeros = 0;
    let mut rows = Vec::new();
    let mut grouped: HashMap<String, Row> = HashMap::new();
    let fast = q.group_by == Group::Process && q.sort_by == Metric::PrivateWs;
    for p in &s.rows {
        if !filter.is_empty()
            && !p.name.to_lowercase().contains(&filter)
            && p.pid.to_string() != filter
        {
            continue;
        }
        matched += 1;
        zeros += p.unverified_zero() as usize;
        if q.group_by == Group::Process {
            if !fast || (matched > off && matched <= off.saturating_add(n)) {
                rows.push(Row::from(s, p))
            }
        } else {
            let mut root = p;
            if q.group_by == Group::Tree {
                for _ in 0..s.rows.len() {
                    match s.parent(root) {
                        None => break,
                        Some(parent) => root = parent,
                    }
                }
                if s.parent(root).is_some() {
                    return Err("cyclic_process_tree".into());
                }
            }
            let key = if q.group_by == Group::Name {
                p.name.to_lowercase()
            } else {
                root.pid.to_string()
            };
            grouped
                .entry(key)
                .and_modify(|r| {
                    r.count += 1;
                    r.private_ws_bytes += p.private_ws_bytes;
                    r.ws_incl_shared_bytes += p.ws_incl_shared_bytes;
                    r.private_commit_bytes += p.private_commit_bytes;
                    r.unverified_zeros += p.unverified_zero() as usize;
                })
                .or_insert_with(|| {
                    let mut r = Row::from(s, p);
                    r.name = root.name.clone();
                    r.process_ref = (q.group_by == Group::Tree).then(|| s.process_ref(root));
                    r
                });
        }
    }
    rows.extend(grouped.into_values());
    let total_rows = if fast { matched } else { rows.len() };
    if off > total_rows {
        return Err("invalid_cursor".into());
    }
    if !fast {
        rows.sort_unstable_by(|a, b| {
            (Reverse(a.metric(q.sort_by)), &a.process_ref, &a.name).cmp(&(
                Reverse(b.metric(q.sort_by)),
                &b.process_ref,
                &b.name,
            ))
        });
        rows = rows.into_iter().skip(off).take(n).collect();
    }
    Ok(Ranking {
        snapshot_id: s.id().into(),
        age_ms: s.age_ms(),
        sort_by: q.sort_by,
        group_by: q.group_by,
        matched_processes: matched,
        total_rows,
        unverified_zero_count: zeros,
        rows,
        next_cursor: (off + n < total_rows).then(|| format!("{tag}{}", off + n)),
    })
}
#[derive(Serialize, JsonSchema)]
pub struct Overview {
    #[serde(flatten)]
    pub summary: Summary,
    pub age_ms: u64,
    pub pinned: bool,
    pub top: Vec<Row>,
    pub unverified_by_ws: Vec<Row>,
    pub source: &'static str,
    pub interpretation: &'static str,
}
pub fn overview(s: &Snapshot, pinned: bool) -> Overview {
    let mut uncertain: Vec<_> = s.rows.iter().filter(|p| p.unverified_zero()).collect();
    uncertain.sort_unstable_by_key(|p| Reverse(p.ws_incl_shared_bytes));
    Overview {
        summary: s.info.clone(),
        age_ms: s.age_ms(),
        pinned,
        top: s.rows.iter().take(5).map(|p| Row::from(s, p)).collect(),
        unverified_by_ws: uncertain
            .into_iter()
            .take(3)
            .map(|p| Row::from(s, p))
            .collect(),
        source: "GetPerformanceInfo + NtQuerySystemInformation(SystemProcessInformation), excluding PID 0",
        interpretation: "Private WS is resident. Commit consumes backing capacity. Shared WS overlaps across processes. Low flags use 10% headroom. Use mem_diff for growth, mem_process to verify zeros.",
    }
}
