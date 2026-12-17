use osmcp_memory::{Identity, Snapshot};
use schemars::JsonSchema;
use serde::Serialize;
use std::{
    collections::{HashMap, VecDeque},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::sync::Semaphore;

type Frame = Arc<Snapshot>;
const MAX_BYTES: usize = 32 * 1024 * 1024;
#[derive(Default)]
struct Cache {
    recent: VecDeque<Frame>,
    pinned: VecDeque<Frame>,
    history: VecDeque<Point>,
    watches: HashMap<String, (Identity, VecDeque<Point>)>,
    observation_error: Option<String>,
}
impl Cache {
    fn expire(&mut self) {
        self.recent.retain(|s| s.age_ms() < 30_000);
        self.pinned.retain(|s| s.age_ms() < 1_800_000);
    }
    fn find(&self, id: &str) -> Result<Frame, String> {
        self.recent
            .iter()
            .chain(self.pinned.iter())
            .find(|f| f.id() == id)
            .cloned()
            .ok_or_else(|| "snapshot_expired".into())
    }
    fn retain_frame(&mut self, f: Frame, pin: bool) -> Result<bool, String> {
        let pinned = self.pinned.iter().any(|p| p.id() == f.id());
        if pin && !pinned && self.pinned.len() >= 2 {
            return Err(format!(
                "pin_limit: release {} with mem_forget",
                self.pinned[0].id()
            ));
        }
        let fresh = self.recent.back().is_none_or(|s| s.id() != f.id());
        let mut bytes = self
            .recent
            .iter()
            .chain(self.pinned.iter())
            .map(|s| s.size_estimate())
            .sum::<usize>();
        if fresh {
            bytes += f.size_estimate()
        }
        if pin && !pinned {
            bytes += f.size_estimate()
        }
        if bytes > MAX_BYTES {
            return Err("snapshot_memory_limit".into());
        }
        if fresh {
            if self.recent.len() == 2 {
                self.recent.pop_front();
            }
            self.recent.push_back(f.clone());
        }
        if pin && !pinned {
            self.pinned.push_back(f)
        }
        Ok(pin || pinned)
    }
    fn record(&mut self, s: &Snapshot) {
        self.observation_error = None;
        let at = s.info.finished_unix_ms;
        let sys = s.info.system;
        append(
            &mut self.history,
            Point {
                at_unix_ms: at,
                resident_bytes: Some(sys.physical_used()),
                commit_bytes: Some(sys.commit_used_bytes),
                at: s.at,
            },
        );
        for (key, queue) in self.watches.values_mut() {
            let p = s.by_key(*key);
            append(
                queue,
                Point {
                    at_unix_ms: at,
                    resident_bytes: p.map(|r| r.private_ws_bytes),
                    commit_bytes: p.map(|r| r.private_commit_bytes),
                    at: s.at,
                },
            );
        }
    }
}

#[derive(Debug, Copy, Clone, Serialize, JsonSchema)]
pub struct Point {
    pub at_unix_ms: u64,
    pub resident_bytes: Option<u64>,
    pub commit_bytes: Option<u64>,
    #[serde(skip)]
    at: Instant,
}
fn append(q: &mut VecDeque<Point>, point: Point) {
    if q.len() == 600 {
        q.pop_front();
    }
    q.push_back(point);
}
#[derive(Serialize, JsonSchema)]
pub struct History {
    pub status: &'static str,
    pub observer_enabled: bool,
    pub observation_error: Option<String>,
    pub available_points: usize,
    pub first_recorded_unix_ms: Option<u64>,
    pub points: Vec<Point>,
    pub commit_min_bytes: Option<u64>,
    pub commit_max_bytes: Option<u64>,
    pub commit_change_per_second: Option<f64>,
    pub gaps: usize,
}

#[derive(Clone)]
pub struct Store {
    data: Arc<Mutex<Cache>>,
    gate: Arc<Semaphore>,
    pub redact: bool,
    pub observe: bool,
}
impl Store {
    pub fn new(redact: bool, observe: bool) -> Self {
        Self {
            data: Default::default(),
            gate: Arc::new(Semaphore::new(1)),
            redact,
            observe,
        }
    }
    pub fn get(&self, id: &str) -> Result<Frame, String> {
        let mut c = self.data.lock().unwrap();
        c.expire();
        c.find(id)
    }
    pub async fn sample(
        &self,
        age: u64,
        pin: bool,
        observe: bool,
    ) -> Result<(Frame, bool), String> {
        let requested = Instant::now();
        let permit = self
            .gate
            .clone()
            .acquire_owned()
            .await
            .map_err(|e| e.to_string())?;
        let store = self.clone();
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            let last = {
                let mut c = store.data.lock().unwrap();
                c.expire();
                c.recent
                    .back()
                    .filter(|s| s.at >= requested || (age > 0 && s.age_ms() <= age))
                    .cloned()
            };
            let f = match last {
                Some(f) => f,
                None => Arc::new(Snapshot::capture(store.redact)?),
            };
            let mut c = store.data.lock().unwrap();
            let pinned = c.retain_frame(f.clone(), pin)?;
            if observe {
                c.record(&f)
            }
            Ok((f, pinned))
        })
        .await
        .map_err(|e| e.to_string())?
    }
    pub async fn observe_loop(self) {
        let mut timer = tokio::time::interval(Duration::from_secs(1));
        timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            timer.tick().await;
            if let Err(e) = self.sample(0, false, true).await {
                self.data.lock().unwrap().observation_error = Some(e)
            }
        }
    }
    pub fn history(
        &self,
        reference: Option<String>,
        watch: bool,
        n: usize,
    ) -> Result<History, String> {
        if !(1..=600).contains(&n) {
            return Err("points_must_be_1_to_600".into());
        }
        let mut c = self.data.lock().unwrap();
        c.expire();
        if watch {
            if !self.observe {
                return Err("restart_with_--observe".into());
            }
            let r = reference.as_ref().ok_or("process_ref_required")?;
            if !c.watches.contains_key(r) {
                if c.watches.len() >= 16 {
                    return Err("watch_limit".into());
                }
                let f = c.find(r.split('/').next().unwrap())?;
                let key = f.resolve(r)?.key();
                if key.1 <= 0 {
                    return Err("missing_identity".into());
                }
                c.watches.insert(r.clone(), (key, VecDeque::new()));
            }
        }
        let empty = VecDeque::new();
        let q = match reference {
            None => &c.history,
            Some(r) => c.watches.get(&r).map(|(_, q)| q).unwrap_or(&empty),
        };
        let points: Vec<_> = q.iter().skip(q.len().saturating_sub(n)).copied().collect();
        let commits = points.iter().filter_map(|p| p.commit_bytes);
        let gaps = points
            .windows(2)
            .filter(|w| {
                (w[1].at - w[0].at) > Duration::from_millis(1500) || w[1].commit_bytes.is_none()
            })
            .count();
        let rate = || {
            let a = points.first()?;
            let b = points.last()?;
            let dt = (b.at - a.at).as_secs_f64();
            if dt == 0.0 || gaps > 0 {
                return None;
            }
            Some((b.commit_bytes? as f64 - a.commit_bytes? as f64) / dt)
        };
        Ok(History {
            status: if points.is_empty() {
                "not_recorded"
            } else {
                "recorded"
            },
            observer_enabled: self.observe,
            observation_error: c.observation_error.clone(),
            available_points: q.len(),
            first_recorded_unix_ms: q.front().map(|p| p.at_unix_ms),
            commit_min_bytes: commits.clone().min(),
            commit_max_bytes: commits.max(),
            commit_change_per_second: rate(),
            gaps,
            points,
        })
    }
    pub fn forget(&self, id: Option<String>, history: bool) -> Result<(), String> {
        let mut c = self.data.lock().unwrap();
        c.expire();
        if let Some(id) = id {
            c.find(&id)?;
            c.pinned.retain(|f| f.id() != id);
            c.recent.retain(|f| f.id() != id);
        } else if !history {
            return Err("snapshot_id_or_history_required".into());
        }
        if history {
            c.history.clear();
            c.watches.clear();
            c.observation_error = None
        }
        Ok(())
    }
}
