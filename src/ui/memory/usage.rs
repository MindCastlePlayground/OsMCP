use super::{deep, PrivateTotals, Process, Snapshot, System};
use std::collections::BTreeMap;

pub(super) struct Sample {
    pub snapshot: Snapshot,
    pub usage: Usage,
}

impl Sample {
    pub fn capture(redact: bool) -> Result<Self, String> {
        let snapshot = Snapshot::capture(redact)?;
        let mut usage = Usage::new(snapshot.info.system, deep::system_parts(), &snapshot.rows);
        usage.tags = super::tags::Tags::capture();
        super::tags::dictionary();
        Ok(Self { snapshot, usage })
    }
}

#[derive(Default)]
pub(super) struct Usage {
    pub sys: System,
    pub totals: PrivateTotals,
    parts: deep::SystemParts,
    apps: BTreeMap<String, Application>,
    pub tags: super::tags::Tags,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Part {
    ResidentPaged,
    Nonpaged,
    Cache,
    Modified,
    Drivers,
    Code,
    Paged,
    Shared,
    Remaining,
}

const RAM: &[Part] = &[
    Part::ResidentPaged,
    Part::Nonpaged,
    Part::Cache,
    Part::Modified,
    Part::Drivers,
    Part::Code,
];
const COMMIT: &[Part] = &[Part::Paged, Part::Nonpaged, Part::Shared];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Source {
    Private,
    Paged,
    Nonpaged,
}

#[derive(Default)]
struct Application {
    name: String,
    count: usize,
    resident: u64,
    commit: u64,
    paged: u64,
    nonpaged: u64,
}

impl Application {
    fn bytes(&self, source: Source, commit: bool) -> u64 {
        match source {
            Source::Private if commit => self.commit,
            Source::Private => self.resident,
            Source::Paged => self.paged,
            Source::Nonpaged => self.nonpaged,
        }
    }
}

pub(super) struct Row<K> {
    pub item: K,
    pub current: Option<i64>,
    pub delta: Option<i64>,
}

pub(super) struct AppName<'a> {
    pub name: &'a str,
    pub count: usize,
    pub new: bool,
}

impl Usage {
    pub(super) fn new(sys: System, parts: deep::SystemParts, rows: &[Process]) -> Self {
        let mut apps = BTreeMap::<String, Application>::new();
        for p in rows.iter().filter(|p| !p.name.is_empty()) {
            let a = apps
                .entry(p.name.to_lowercase())
                .or_insert_with(|| Application {
                    name: p.name.clone(),
                    ..Default::default()
                });
            a.count += 1;
            a.resident += p.private_ws_bytes;
            a.commit += p.private_commit_bytes;
            a.paged += p.paged_pool_bytes;
            a.nonpaged += p.nonpaged_pool_bytes;
        }
        Self {
            sys,
            totals: PrivateTotals::from_rows(rows),
            parts,
            apps,
            tags: Default::default(),
        }
    }

    pub fn gap(&self, commit: bool) -> i64 {
        self.totals.comparison(self.sys, commit).1
    }

    fn part(&self, key: Part) -> Option<i64> {
        match key {
            Part::ResidentPaged => self.parts.resident_paged_pool_bytes,
            Part::Nonpaged => Some(self.sys.nonpaged_pool_bytes),
            Part::Cache => self.parts.resident_cache_bytes,
            Part::Modified => self.parts.modified_bytes,
            Part::Drivers => self.parts.resident_driver_bytes,
            Part::Code => self.parts.resident_code_bytes,
            Part::Paged => Some(self.sys.paged_pool_bytes),
            Part::Shared => self.parts.shared_commit_bytes,
            Part::Remaining => None,
        }
        .map(|n| n as i64)
    }

    pub fn breakdown(&self, commit: bool, base: Option<&Self>) -> Vec<Row<Part>> {
        let keys = if commit { COMMIT } else { RAM };
        let mut remaining = self.gap(commit);
        let mut delta = base.map(|b| remaining - b.gap(commit));
        let mut rows = Vec::with_capacity(keys.len() + 1);
        for &item in keys {
            let current = self.part(item);
            let before = base.and_then(|b| b.part(item));
            let change = current.zip(before).map(|(n, old)| n - old);
            remaining -= current.unwrap_or_default();
            // Changes in counter coverage cannot be interpreted as memory growth.
            if current.is_some() != before.is_some() {
                delta = None;
            } else if let Some(d) = change {
                delta = delta.map(|v| v - d);
            }
            rows.push(Row {
                item,
                current,
                delta: change,
            });
        }
        rows.push(Row {
            item: Part::Remaining,
            current: Some(remaining),
            delta,
        });
        rows
    }

    pub fn total(&self, source: Source, commit: bool) -> i64 {
        match source {
            Source::Private => self.totals.comparison(self.sys, commit).0 as i64,
            Source::Paged => self.sys.paged_pool_bytes as i64,
            Source::Nonpaged => self.sys.nonpaged_pool_bytes as i64,
        }
    }

    pub fn applications<'a>(
        &'a self,
        source: Source,
        commit: bool,
        base: Option<&'a Self>,
    ) -> Vec<Row<AppName<'a>>> {
        let mut rows = Vec::with_capacity(self.apps.len());
        for (key, a) in &self.apps {
            let current = a.bytes(source, commit) as i64;
            let old = base.and_then(|b| b.apps.get(key));
            let delta = base.map(|_| current - old.map_or(0, |b| b.bytes(source, commit) as i64));
            if current == 0 && delta.unwrap_or(0) == 0 {
                continue;
            }
            rows.push(Row {
                item: AppName {
                    name: &a.name,
                    count: a.count,
                    new: base.is_some() && old.is_none(),
                },
                current: Some(current),
                delta,
            });
        }
        if let Some(b) = base {
            for (key, a) in &b.apps {
                let n = a.bytes(source, commit) as i64;
                if n != 0 && !self.apps.contains_key(key) {
                    rows.push(Row {
                        item: AppName {
                            name: &a.name,
                            count: 0,
                            new: false,
                        },
                        current: Some(0),
                        delta: Some(-n),
                    });
                }
            }
        }
        rows
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn residual_reconciles_and_does_not_mix_resident_with_total_pool() {
        let mut u = Usage::default();
        u.sys.physical_total_bytes = 200;
        u.sys.physical_available_bytes = 50;
        u.totals.resident = 100;
        u.sys.commit_used_bytes = 190;
        u.totals.commit = 120;
        u.sys.paged_pool_bytes = 32;
        u.sys.nonpaged_pool_bytes = 10;
        u.parts.resident_paged_pool_bytes = Some(15);
        u.parts.shared_commit_bytes = Some(20);
        u.parts.modified_bytes = Some(5);
        u.sys.cache_bytes = 200;
        assert_eq!(u.breakdown(false, None).last().unwrap().current, Some(20));
        assert_eq!(u.breakdown(true, None).last().unwrap().current, Some(8));
        let base = u;
        let mut next = Usage {
            sys: base.sys,
            parts: base.parts,
            ..Default::default()
        };
        next.totals.resident = 128;
        next.parts.resident_paged_pool_bytes = Some(18);
        let diff = next.breakdown(false, Some(&base));
        assert_eq!(diff.last().unwrap().current, Some(-11));
        assert_eq!(diff.last().unwrap().delta, Some(-31));
        assert_eq!(diff.iter().filter_map(|r| r.delta).sum::<i64>(), -28);
        next.parts.modified_bytes = None;
        let partial = next.breakdown(false, Some(&base));
        assert_eq!(partial.last().unwrap().delta, None);
        assert_eq!(
            partial
                .iter()
                .find(|r| r.item == Part::Modified)
                .unwrap()
                .current,
            None
        );
    }

    #[test]
    fn groups_charge_applications_and_preserves_exits() {
        let p = |name: &str, n| Process {
            name: name.into(),
            private_ws_bytes: n,
            private_commit_bytes: n * 3,
            paged_pool_bytes: n * 2,
            nonpaged_pool_bytes: n / 2,
            ..Default::default()
        };
        let sys = System {
            paged_pool_bytes: 100,
            ..Default::default()
        };
        let base = Usage::new(sys, Default::default(), &[p("a", 4), p("old", 1)]);
        let now = Usage::new(sys, Default::default(), &[p("A", 8), p("a", 2), p("B", 6)]);
        let rows = now.applications(Source::Paged, true, Some(&base));
        assert_eq!(
            (rows[0].item.count, rows[0].current, rows[0].delta),
            (2, Some(20), Some(12))
        );
        assert_eq!(now.total(Source::Paged, true), 100);
        assert!(rows[1].item.new);
        assert_eq!(rows[1].delta, Some(12));
        assert_eq!(rows[2].delta, Some(-2));
        assert_eq!(
            now.applications(Source::Nonpaged, false, None)[0].current,
            Some(5)
        );
        assert_eq!(
            now.applications(Source::Private, true, None)[0].current,
            Some(30)
        );
        assert_eq!(
            now.applications(Source::Private, false, None)[0].current,
            Some(10)
        );
    }
}
