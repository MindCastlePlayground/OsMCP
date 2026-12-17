//! Session-only per-instance context, independent of the user's pinned snapshot.
use super::{
    accent,
    catalog::{self, Basis, Profile},
    cr, egui, font, label, line, local, pos2, rect, size, title, value, with_alpha, Color32,
    Duration, Id, Identity, Instant, Process, Rect, Sense, Snapshot, System, Theme, Ui,
};
use std::collections::HashMap;

const MIB: u64 = 1 << 20;
const RECENT: Duration = Duration::from_secs(15);

#[derive(Default)]
pub(super) struct Observations(HashMap<Identity, Note>);

#[derive(Clone, Copy, PartialEq, Debug)]
enum Load {
    Unknown,
    Routine,
    Busy,
}

#[derive(Clone, Copy)]
struct Reference {
    routine: u64,
    busy: u64,
    load: Load,
}

impl Reference {
    fn for_process(basis: Basis, load: Load, sys: System) -> Option<Self> {
        let (routine, load) = match basis {
            Basis::Kernel => return None,
            Basis::Compression => {
                if sys.physical_total_bytes == 0 {
                    return None;
                }
                let pressure = sys.physical_available_bytes < sys.physical_total_bytes / 10
                    || sys
                        .commit_remaining_bytes
                        .is_none_or(|v| v < sys.commit_limit_bytes / 10);
                (
                    sys.physical_total_bytes / 20,
                    if pressure { Load::Busy } else { Load::Routine },
                )
            }
            Basis::PrivateMiB(n) => (n * MIB, load),
        };
        Some(Self {
            routine,
            busy: routine * 2,
            load,
        })
    }

    fn exceeded(&self, n: u64) -> bool {
        // Until a second consecutive sample is available, only flag the upper point.
        n > if self.load == Load::Routine {
            self.routine
        } else {
            self.busy
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct Note {
    profile: Profile,
    reference: Option<Reference>,
    last_busy: Option<Instant>,
    samples: [Range; 2],
    high_since: Option<Instant>,
}

#[derive(Clone, Copy, Default)]
struct Range {
    count: u64,
    min: u64,
    max: u64,
}

impl Range {
    fn record(&mut self, n: u64) {
        self.min = if self.count == 0 { n } else { self.min.min(n) };
        self.max = self.max.max(n);
        self.count += 1;
    }

    fn text(&self) -> String {
        let samples = local("次", "samples");
        if self.count == 0 {
            local("暂无样本", "No samples yet").into()
        } else if size(self.min) == size(self.max) {
            format!("{}  ·  {} {samples}", size(self.max), self.count)
        } else {
            format!(
                "{} – {}  ·  {} {samples}",
                size(self.min),
                size(self.max),
                self.count
            )
        }
    }
}

fn activity(prev: &Process, q: &Process, elapsed: Duration) -> Option<bool> {
    if q.created <= 0
        || prev.key() != q.key()
        || !(Duration::from_millis(250)..=Duration::from_secs(4)).contains(&elapsed)
    {
        return None;
    }
    let cpu = q.cpu_time_100ns.checked_sub(prev.cpu_time_100ns)?;
    let io = q.io_bytes.checked_sub(prev.io_bytes)?;
    // 5% of a single CPU core or 1 MiB/s of process reads and writes.
    let seconds = elapsed.as_secs_f64();
    Some(cpu as f64 >= 500_000. * seconds || io as f64 >= MIB as f64 * seconds)
}

impl Note {
    fn sample(
        profile: Profile,
        q: &Process,
        previous: Option<&Self>,
        active: Option<bool>,
        now: Instant,
        sys: System,
    ) -> Self {
        let last_busy = match active {
            Some(true) => Some(now),
            Some(false) => previous
                .and_then(|p| p.last_busy)
                .filter(|at| now.duration_since(*at) < RECENT),
            None => None,
        };
        let load = if last_busy.is_some() {
            Load::Busy
        } else if active.is_some() {
            Load::Routine
        } else {
            Load::Unknown
        };
        let reference = Reference::for_process(profile.basis, load, sys);
        let high_since = reference
            .filter(|r| r.exceeded(q.private_ws_bytes))
            .map(|_| {
                previous
                    .filter(|_| active.is_some())
                    .and_then(|p| p.high_since)
                    .unwrap_or(now)
            });
        // Keep measured ranges separate from review points. Repeated growth must
        // never silently raise the threshold for the process being investigated.
        let mut samples = previous.map_or_else(Default::default, |p| p.samples);
        if let Some(r) = reference.filter(|r| r.load != Load::Unknown && !q.unverified_zero()) {
            samples[usize::from(r.load == Load::Busy)].record(q.private_ws_bytes);
        }
        Self {
            profile,
            reference,
            last_busy,
            samples,
            high_since,
        }
    }

    pub fn system_entry(&self) -> bool {
        matches!(self.profile.basis, Basis::Kernel | Basis::Compression)
    }

    pub fn high(&self) -> bool {
        self.high_since.is_some()
    }

    pub fn row_hint(&self) -> String {
        if self.high() {
            format!("{}\n{}", self.profile.description(), self.profile.advice())
        } else {
            self.profile.description().into()
        }
    }
}

impl Observations {
    pub fn observe(&mut self, previous: Option<&Snapshot>, current: &Snapshot) {
        self.0.retain(|&key, _| current.by_key(key).is_some());
        for q in &current.rows {
            let Some(profile) = catalog::lookup(&q.name) else {
                continue;
            };
            let key = q.key();
            let recent =
                previous.and_then(|s| activity(s.by_key(key)?, q, current.at.duration_since(s.at)));
            let note = Note::sample(
                profile,
                q,
                self.0.get(&key),
                recent,
                current.at,
                current.info.system,
            );
            self.0.insert(key, note);
        }
    }

    pub fn get(&self, p: &Process) -> Option<&Note> {
        self.0.get(&p.key())
    }
}

fn point(n: u64) -> String {
    if n.is_multiple_of(MIB) && n < 1024 * MIB {
        format!("{} MiB", n / MIB)
    } else {
        size(n)
    }
}

fn paragraph(ui: &Ui, x: f32, y: f32, width: f32, text: &str, color: Color32) -> f32 {
    let g = ui.painter().layout(text.into(), font(12.5), color, width);
    let height = g.size().y;
    ui.painter().galley(pos2(x, y), g, color);
    y + height
}

impl Note {
    /// Returns the next available y coordinate. The card uses the frozen sample's
    /// timestamp too, so the displayed peak and duration never advance on pause.
    pub fn show(&self, ui: &mut Ui, area: Rect, t: &Theme, q: &Process, s: &Snapshot) -> f32 {
        let painter = ui.painter().clone();
        let bg = painter.add(egui::Shape::Noop);
        let x = area.left() + 11.;
        let end = area.right() - 11.;
        let w = end - x;
        let mut y = area.top() + 10.;
        let n = q.private_ws_bytes;
        let c = if self.high() {
            super::warning(t)
        } else {
            accent(t)
        };
        let compression = self.profile.basis == Basis::Compression;
        let caption = match self.reference {
            None => local("内核", "Kernel"),
            Some(_) if q.unverified_zero() => local("零值待核实", "Verify zero"),
            Some(r) if n > r.busy => local("高于两档参考", "Above both"),
            Some(r) if self.high() && r.load == Load::Routine => {
                local("高于常态参考", "Above routine")
            }
            Some(r) => match r.load {
                Load::Unknown => local("判断负载中", "Sampling"),
                Load::Routine => local("常态", "Routine"),
                Load::Busy if compression => local("内存压力较高", "High pressure"),
                Load::Busy => local("近期繁忙", "Busy"),
            },
        };
        title(
            ui,
            x,
            y + 7.,
            if self.reference.is_some() {
                local("进程说明与参考", "Process guide")
            } else {
                local("进程说明", "Process guide")
            },
            13.,
            t.text,
        );
        value(ui, end, y + 7., caption, 11.5, c);
        y += 22.;
        y = paragraph(ui, x, y, w, self.profile.description(), t.text_dim) + 8.;
        if let Some(r) = self.reference {
            label(
                ui,
                x,
                y + 7.,
                local("私有驻留", "Private WS"),
                12.,
                t.text_dim,
            );
            value(
                ui,
                end,
                y + 7.,
                if q.unverified_zero() {
                    "—".to_string()
                } else {
                    size(n)
                },
                13.,
                c,
            );
            y += 21.;
            let scale = r.busy.max(n).max(1) as f32;
            painter.rect_filled(rect(x, y, w, 5.), cr(3.), t.stroke);
            if n > 0 {
                painter.rect_filled(rect(x, y, (n as f32 / scale * w).max(2.), 5.), cr(3.), c);
            }
            for limit in [r.routine, r.busy] {
                let mark = x + w * (limit as f32 / scale);
                if mark < end - 1. {
                    painter.rect_filled(rect(mark - 0.75, y - 1.5, 1.5, 8.), cr(1.), t.text);
                }
            }
            y += 18.;
            label(
                ui,
                x,
                y,
                format!("{} {}", local("常态", "Routine"), point(r.routine)),
                11.5,
                if r.load == Load::Routine {
                    t.text
                } else {
                    t.text_dim
                },
            );
            let busy = if compression {
                local("高压力", "Pressure")
            } else {
                local("繁忙", "Busy")
            };
            value(
                ui,
                end,
                y,
                format!("{busy} {}", point(r.busy)),
                11.5,
                if r.load == Load::Busy {
                    t.text
                } else {
                    t.text_dim
                },
            );
            y += 14.;
        }
        // Also explain an excursion above the routine point during a busy interval.
        if self.reference.is_none_or(|r| n > r.routine) {
            line(ui, x, end, y + 1., t.stroke);
            y += 9.;
            y = paragraph(ui, x, y, w, self.profile.advice(), t.text) + 3.;
        }
        let card = rect(area.left(), area.top(), area.width(), y + 7. - area.top());
        let fill = if self.high() {
            with_alpha(t.warn, 0.09)
        } else {
            t.bg_top
        };
        painter.set(bg, egui::Shape::rect_filled(card, cr(9.), fill));
        ui.interact(card, Id::new(("process-guide", q.key())), Sense::hover()).on_hover_ui(|ui| {
            ui.set_max_width(330.);
            let count = s.rows.iter().filter(|p| p.name.eq_ignore_ascii_case(&q.name)).count();
            ui.strong(format!("PID {}  ·  {} {}", q.pid, local("同名进程", "Same name"), count));
            if self.reference.is_some() {
                ui.label(local("本次实测的私有驻留范围", "Private working set observed this session"));
                let upper = if compression { local("高压力", "Pressure") } else { local("繁忙", "Busy") };
                ui.label(format!("{}    {}\n{upper}    {}", local("常态", "Routine"), self.samples[0].text(), self.samples[1].text()));
            }
            if let Some(since) = self.high_since {
                ui.label(format!("{} {} s", local("连续高于参考", "Above reference for"), s.at.duration_since(since).as_secs()));
            }
            if self.reference.is_some() {
                ui.separator();
                ui.label(if compression {
                    local(
                        "参考线取本机物理内存的 5% 和 10%。可用物理内存或提交余量低于各自上限的 10% 时采用高压力档。此处测量的是进程私有驻留。",
                        "Review points are 5% and 10% of installed usable RAM. Use the higher one below 10% free RAM or commit headroom. The measured value is private working set.",
                    )
                } else {
                    local(
                        "近 15 秒内，读写达到 1 MiB/s 或占用一个逻辑核心的 5% 即用繁忙档。第一份样本只标记超过两档的读数。",
                        "Busy for 15 s after 1 MiB/s of I/O or 5% of one logical CPU. The first sample flags only values above both points.",
                    )
                });
                ui.label(local(
                    "两档参考值为内置估算，并非 Windows 限额。单次超出不足以判断泄漏。",
                    "These estimates are review points, not Windows limits. One spike cannot establish a leak.",
                ));
            }
            ui.label(local("按进程名匹配说明，文件来源需另行核实。", "Notes match the name only. Verify the file origin separately."));
        });
        card.bottom() + 16.
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn process() -> Process {
        Process {
            name: "SvChOsT.ExE".into(),
            pid: 33,
            created: 10,
            private_ws_bytes: 150 * MIB,
            ..Default::default()
        }
    }

    #[test]
    fn profiles_match_only_complete_names() {
        assert!(catalog::lookup(&process().name).is_some());
        for name in [
            "",
            "my-svchost.exe",
            "svchost.exe.tmp",
            "svchost",
            "system.exe",
        ] {
            assert!(catalog::lookup(name).is_none());
        }
    }

    #[test]
    fn activity_uses_one_instance_and_normalizes_elapsed_time() {
        let a = process();
        let mut b = a.clone();
        b.cpu_time_100ns = 500_000;
        assert_eq!(activity(&a, &b, Duration::from_secs(1)), Some(true));
        assert_eq!(activity(&a, &b, Duration::from_secs(2)), Some(false));
        b.io_bytes = 2 * MIB;
        assert_eq!(activity(&a, &b, Duration::from_secs(2)), Some(true));
        assert_eq!(activity(&a, &b, Duration::from_secs(20)), None);
        assert_eq!(activity(&b, &a, Duration::from_secs(1)), None);
        b.created += 1;
        assert_eq!(activity(&a, &b, Duration::from_secs(1)), None);
    }

    #[test]
    fn different_loads_use_distinct_review_points_and_observations() {
        let q = process();
        let profile = catalog::lookup(&q.name).unwrap();
        let now = Instant::now();
        let sample = |prev: Option<&Note>, activity, secs| {
            Note::sample(
                profile,
                &q,
                prev,
                activity,
                now + Duration::from_secs(secs),
                System::default(),
            )
        };
        let first = sample(None, None, 0);
        assert!(!first.high());
        let quiet = sample(Some(&first), Some(false), 1);
        assert!(quiet.high());
        let busy = sample(Some(&quiet), Some(true), 2);
        assert!(!busy.high());
        let recent = sample(Some(&busy), Some(false), 16);
        assert!(!recent.high());
        let cool = sample(Some(&recent), Some(false), 17);
        assert!(cool.high());
        assert_eq!(cool.high_since, Some(now + Duration::from_secs(17)));
        assert_eq!(cool.samples[0].count, 2);
        assert_eq!(cool.samples[1].count, 2);
        let mut spike = q.clone();
        spike.private_ws_bytes = 256 * MIB + 1;
        assert!(Note::sample(profile, &spike, None, None, now, System::default()).high());
        let r = busy.reference.unwrap();
        assert!(!r.exceeded(r.busy));
        assert!(r.exceeded(r.busy + 1));
        let zero = Process {
            private_ws_bytes: 0,
            ws_incl_shared_bytes: 10 * MIB,
            ..q
        };
        let zero = Note::sample(
            profile,
            &zero,
            Some(&cool),
            Some(false),
            now + Duration::from_secs(18),
            System::default(),
        );
        assert!(!zero.high());
        assert_eq!(zero.samples[0].min, 150 * MIB);
        assert_eq!(zero.samples[0].count, 2);
    }

    #[test]
    fn compression_uses_host_headroom_and_kernel_has_no_per_pid_limit() {
        let mut sys = System {
            physical_total_bytes: 60 * 1024 * MIB,
            physical_available_bytes: 20 * 1024 * MIB,
            commit_limit_bytes: 80 * 1024 * MIB,
            commit_remaining_bytes: Some(15 * 1024 * MIB),
            ..Default::default()
        };
        let compression =
            |sys| Reference::for_process(Basis::Compression, Load::Unknown, sys).unwrap();
        let n = 5 * 1024 * MIB;
        assert_eq!(compression(sys).routine, 3 * 1024 * MIB);
        assert!(compression(sys).exceeded(n));
        sys.commit_remaining_bytes = Some(4 * 1024 * MIB);
        assert!(!compression(sys).exceeded(n));
        sys.commit_remaining_bytes = Some(20 * 1024 * MIB);
        sys.physical_available_bytes = 2 * 1024 * MIB;
        assert!(!compression(sys).exceeded(n));
        assert!(Reference::for_process(Basis::Kernel, Load::Routine, sys).is_none());
    }
}
