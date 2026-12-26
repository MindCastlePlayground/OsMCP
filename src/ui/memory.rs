//! On-demand, read-only memory view. Sampling never blocks an egui frame.
mod breakdown;
mod catalog;
mod guide;
mod location;
mod tags;
mod usage;
#[cfg(all(test, feature = "visual-tests"))]
mod fixture;

use usage::{Sample, Source};

use super::{
    app::{App, Screen},
    theme::{lerp_color, with_alpha, Theme},
    widgets::{self, bold, cr, font, BtnStyle, Icon},
};
use eframe::egui::{self, pos2, vec2, Align2, Color32, Id, Key, Rect, Sense, Stroke, Ui};
use osmcp_memory::{deep, Identity, Metric, Process, ProcessChange, Snapshot, System};
use std::{
    cmp::Reverse,
    collections::VecDeque,
    sync::{
        mpsc::{self, Receiver, TryRecvError},
        Arc,
    },
    time::{Duration, Instant},
};

pub fn local(zh: &'static str, en: &'static str) -> &'static str {
    if crate::i18n::current() == "zh" {
        zh
    } else {
        en
    }
}
fn rect(x: f32, y: f32, w: f32, h: f32) -> Rect {
    Rect::from_min_size(pos2(x, y), vec2(w, h))
}
pub(super) fn size(n: u64) -> String {
    if n >= 1 << 30 {
        format!("{:.2} GiB", n as f64 / 1073741824.)
    } else if n >= 1 << 20 {
        format!("{:.1} MiB", n as f64 / 1048576.)
    } else if n >= 1024 {
        format!("{:.0} KiB", n as f64 / 1024.)
    } else {
        format!("{n} B")
    }
}
fn signed(n: i64) -> String {
    format!(
        "{}{}",
        if n > 0 {
            "+"
        } else if n < 0 {
            "−"
        } else {
            ""
        },
        size(n.unsigned_abs())
    )
}
#[derive(Default)]
struct PrivateTotals {
    resident: u64,
    commit: u64,
}
impl PrivateTotals {
    fn from_rows(rows: &[Process]) -> Self {
        Self {
            resident: rows.iter().map(|p| p.private_ws_bytes).sum(),
            commit: rows.iter().map(|p| p.private_commit_bytes).sum(),
        }
    }

    fn comparison(&self, sys: System, commit: bool) -> (u64, i64) {
        let (used, private) = if commit {
            (sys.commit_used_bytes, self.commit)
        } else {
            (sys.physical_used(), self.resident)
        };
        (private, used as i64 - private as i64)
    }
}

fn change_value(change: ProcessChange, p: &Process, metric: Metric) -> Option<i64> {
    match change {
        ProcessChange::Matched(d) => Some(match metric {
            Metric::PrivateWs => d.private_ws_bytes,
            Metric::PrivateCommit => d.private_commit_bytes,
            Metric::Ws => d.ws_incl_shared_bytes,
        }),
        ProcessChange::New => Some(p.value(metric) as i64),
        ProcessChange::Incomparable => None,
    }
}

fn change_color(t: &Theme, change: ProcessChange, n: i64) -> Color32 {
    match change {
        ProcessChange::New => violet(t),
        _ if n > 0 => warning(t),
        _ if n < 0 => accent(t),
        _ => t.text_dim,
    }
}

fn label(ui: &Ui, x: f32, y: f32, s: impl AsRef<str>, sz: f32, c: Color32) {
    ui.painter()
        .text(pos2(x, y), Align2::LEFT_CENTER, s.as_ref(), font(sz), c);
}
fn value(ui: &Ui, x: f32, y: f32, s: impl AsRef<str>, sz: f32, c: Color32) {
    ui.painter()
        .text(pos2(x, y), Align2::RIGHT_CENTER, s.as_ref(), bold(sz), c);
}
fn title(ui: &Ui, x: f32, y: f32, s: impl AsRef<str>, sz: f32, c: Color32) {
    ui.painter()
        .text(pos2(x, y), Align2::LEFT_CENTER, s.as_ref(), bold(sz), c);
}
fn line(ui: &Ui, x: f32, x1: f32, y: f32, c: Color32) {
    ui.painter()
        .line_segment([pos2(x, y), pos2(x1, y)], Stroke::new(1., c));
}
pub(super) fn accent(t: &Theme) -> Color32 {
    if t.dark {
        Color32::from_rgb(93, 222, 199)
    } else {
        Color32::from_rgb(0, 128, 117)
    }
}
pub(super) fn violet(t: &Theme) -> Color32 {
    if t.dark {
        super::theme::lighten(t.accent, 0.16)
    } else {
        t.accent
    }
}
pub(super) fn warning(t: &Theme) -> Color32 {
    if t.dark {
        t.warn
    } else {
        lerp_color(t.warn, t.text, 0.47)
    }
}
fn button(ui: &mut Ui, r: Rect, id: &str, text: &str, on: bool, t: &Theme) -> egui::Response {
    widgets::button(
        ui,
        r,
        Id::new(id),
        text,
        None,
        if on {
            BtnStyle::Primary
        } else {
            BtnStyle::Subtle
        },
        t,
    )
}
type Check = Result<(deep::Verified, deep::Inspection), String>;
type Pending<T> = Option<Receiver<Result<T, String>>>;
fn background<T: Send + 'static>(
    ui: &Ui,
    job: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Pending<T> {
    #[cfg(all(test, feature = "visual-tests"))]
    assert!(!crate::visual::running(), "missing fixture for memory operation");
    let (tx, rx) = mpsc::sync_channel(1);
    let ctx = ui.ctx().clone();
    std::thread::spawn(move || {
        let _ = tx.send(job());
        ctx.request_repaint();
    });
    Some(rx)
}
fn poll<T>(job: &mut Pending<T>) -> Option<Result<T, String>> {
    let result = match job.as_ref()?.try_recv() {
        Err(TryRecvError::Empty) => return None,
        Err(TryRecvError::Disconnected) => Err("Worker stopped".into()),
        Ok(result) => result,
    };
    *job = None;
    Some(result)
}

#[derive(Default)]
pub struct MemoryView {
    current: Option<Arc<Sample>>,
    baseline: Option<Arc<Sample>>,
    breakdown: Option<breakdown::Panel>,
    page_scan: breakdown::PageScan,
    redacted: bool,
    process_scripts: u32,
    location: location::Location,
    guides: guide::Observations,
    pending: Pending<Sample>,
    error: Option<String>,
    next: Option<Instant>,
    paused: bool,
    series: VecDeque<(Instant, System)>,
    filter: String,
    high_count: usize,
    only_high: bool,
    order: Metric,
    indices: Vec<usize>,
    selected: Option<Identity>,
    growth: Option<Metric>,
    change_peaks: [u64; 2],
    inspection: Pending<(deep::Verified, deep::Inspection)>,
    checked: Option<Identity>,
    details: Option<Check>,
}
impl App {
    pub fn memory_ui(&mut self, ui: &mut Ui, screen: Rect) {
        self.window_drag_area(ui, rect(screen.left(), screen.top(), screen.width(), 60.));
        let choices = [
            ("trend", local("趋势图", "Trend"), Icon::Trend),
            ("pie", local("饼图", "Pie chart"), Icon::Pie),
            ("donut", local("环形图", "Doughnut"), Icon::Donut),
        ];
        let pad = if screen.width() < 980. { 16. } else { 26. };
        let right = screen.right() - pad - 236.;
        let width = (screen.width() - 912.).clamp(120., 330.);
        let area = rect(right - width, screen.top() + 16., width, 32.);
        self.admin_button(ui, rect(area.left() - 132., area.top(), 122., 32.));
        let (track, changed) = widgets::chart_picker(
            ui,
            Id::new("memory-chart"),
            area,
            &choices,
            &mut self.settings.memory_chart,
            &self.theme,
        );
        if changed {
            self.settings.save();
        }
        if self.director.is_some() {
            let w = (track.width() - 4.) / choices.len() as f32;
            for (i, (name, _, _)) in choices.iter().enumerate() {
                self.mark(
                    *name,
                    rect(
                        track.left() + 2. + i as f32 * w,
                        track.top(),
                        w,
                        track.height(),
                    ),
                );
            }
        }
        let view = self.memory.get_or_insert_with(|| MemoryView {
            redacted: std::env::args_os().any(|s| s == "--redact"),
            ..Default::default()
        });
        if view.show(
            ui,
            screen,
            &self.theme,
            self.modal.is_none(),
            &self.settings.memory_chart,
        ) {
            self.screen = Screen::Home;
        }
        if self.director.is_some() {
            let selected = view.selected;
            for name in ["memory-filter", "memory-high", "pin", "pause"] {
                if let Some(response) = ui.ctx().read_response(Id::new(name)) {
                    self.mark(name, response.rect);
                }
            }
            if let Some(key) = selected {
                for name in ["inspect", "process-guide"] {
                    if let Some(response) = ui.ctx().read_response(Id::new((name, key))) {
                        self.mark(name, response.rect);
                    }
                }
            }
        }
    }
}
impl MemoryView {
    pub(super) fn route(&self) -> &'static str {
        match &self.breakdown {
            Some(p) if p.show_pages => "--memory-pages",
            Some(p) if p.commit => "--memory-commit",
            Some(_) => "--memory-physical",
            None => "--memory",
        }
    }

    pub(crate) fn resume(route: &str, redacted: bool) -> Self {
        let mut view = Self { redacted, ..Default::default() };
        if matches!(route, "--memory-pages" | "--memory-commit" | "--memory-physical") {
            let mut panel = breakdown::Panel::new(route == "--memory-commit", true);
            panel.show_pages = route == "--memory-pages";
            view.breakdown = Some(panel);
        }
        view
    }

    pub(super) fn name_scripts(&self) -> u32 {
        self.process_scripts | self.location.scripts()
    }

    pub(super) fn leave(&mut self) {
        // Drop unconsumed actions when the user leaves the memory page.
        self.location = location::Location::default();
        self.breakdown = None;
    }

    fn step(&mut self, ui: &Ui) {
        self.page_scan.poll();
        if let Some(r) = poll(&mut self.inspection) {
            self.details = Some(r)
        }
        if let Some(result) = poll(&mut self.pending) {
            match result {
                Ok(sample) if !self.paused || self.current.is_none() => {
                    let s = &sample.snapshot;
                    self.error = None;
                    self.series.push_back((s.at, s.info.system));
                    while self.series.len() > 600 {
                        self.series.pop_front();
                    }
                    if !self.redacted {
                        self.guides
                            .observe(self.current.as_ref().map(|v| &v.snapshot), s);
                        self.process_scripts = s
                            .rows
                            .iter()
                            .fold(0, |bits, p| bits | crate::i18n::scripts_of(&p.name));
                    }
                    self.current = Some(Arc::new(sample));
                    self.sort();
                }
                Ok(_) => {}
                Err(e) => self.error = Some(e),
            }
        }
        #[cfg(all(test, feature = "visual-tests"))]
        if crate::visual::running() {
            return;
        }
        if self.paused || ui.input(|i| i.viewport().minimized.unwrap_or(false)) {
            return;
        }
        let now = Instant::now();
        if self.pending.is_none() && self.next.is_none_or(|n| now >= n) {
            let hide = self.redacted;
            self.pending = background(ui, move || Sample::capture(hide));
            self.next = Some(now + Duration::from_secs(1));
        }
        ui.ctx().request_repaint_after(
            self.next
                .unwrap_or(now)
                .saturating_duration_since(now)
                .max(Duration::from_millis(100)),
        );
    }
    fn sort(&mut self) {
        let Some(s) = self.current.as_ref().map(|v| &v.snapshot) else {
            return;
        };
        let f = self.filter.trim().to_lowercase();
        let pid = f.parse::<u32>().ok();
        self.indices.clear();
        self.indices.extend(
            s.rows
                .iter()
                .enumerate()
                .filter(|(_, p)| match pid {
                    Some(pid) => p.pid == pid,
                    None => f.is_empty() || p.name.to_lowercase().contains(&f),
                })
                .map(|(i, _)| i),
        );
        self.high_count = 0;
        if !self.redacted {
            self.indices.retain(|&i| {
                let high = self.guides.get(&s.rows[i]).is_some_and(guide::Note::high);
                self.high_count += usize::from(high);
                !self.only_high || high
            });
        }
        let baseline = self.baseline.as_ref().map(|v| &v.snapshot);
        if let Some(base) = baseline {
            self.change_peaks = [0; 2];
            for &i in &self.indices {
                let p = &s.rows[i];
                let change = base.change_to(p);
                for (peak, metric) in self.change_peaks.iter_mut().zip(CHANGE_METRICS) {
                    if let Some(n) = change_value(change, p, metric) {
                        *peak = (*peak).max(n.unsigned_abs());
                    }
                }
            }
        }
        if let (Some(metric), Some(base)) = (self.growth, baseline) {
            self.indices.sort_by_cached_key(|&i| {
                let p = &s.rows[i];
                (Reverse(change_value(base.change_to(p), p, metric)), p.key())
            });
        } else if self.order != Metric::PrivateWs {
            self.indices.sort_unstable_by_key(|&i| {
                let p = &s.rows[i];
                (Reverse(p.value(self.order)), p.key())
            });
        }
        if self
            .selected
            .is_none_or(|key| !self.indices.iter().any(|&i| s.rows[i].key() == key))
        {
            self.selected = self.indices.first().map(|&i| s.rows[i].key());
        }
    }
    fn show(&mut self, ui: &mut Ui, r: Rect, t: &Theme, active: bool, chart: &str) -> bool {
        self.step(ui);
        let pad = if r.width() < 980. { 16. } else { 26. };
        let x = r.left() + pad;
        let end = r.right() - pad;
        let y = r.top() + 16.;
        let w = end - x;
        if button(
            ui,
            rect(x, y, 94., 32.),
            "disk",
            if self.breakdown.is_some() {
                local("‹  进程", "‹  Processes")
            } else {
                local("‹  磁盘", "‹  Disks")
            },
            false,
            t,
        )
        .clicked()
            || (active
                && self.breakdown.is_some()
                && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Escape)))
        {
            if self.breakdown.take().is_none() {
                return true;
            }
        }
        title(
            ui,
            x + 111.,
            y + 15.,
            local("内存分析", "Memory"),
            22.,
            t.text,
        );
        let status = if self.error.is_some() {
            (t.danger, local("采集失败", "Failed"))
        } else if self.paused {
            (t.warn, local("已冻结", "Frozen"))
        } else {
            (accent(t), local("实时", "Live"))
        };
        ui.painter()
            .circle_filled(pos2(x + 232., y + 16.), 3.5, status.0);
        label(ui, x + 243., y + 15., status.1, 13., status.0);
        if let Some(s) = &self.current {
            if w > 1040. {
                label(
                    ui,
                    x + 322.,
                    y + 15.,
                    format!(
                        "{} {}   /   {:.1} ms",
                        s.snapshot.rows.len(),
                        local("进程", "processes"),
                        s.snapshot.info.elapsed_us as f64 / 1000.
                    ),
                    12.,
                    t.text_dim,
                );
            }
            let pinned = self.baseline.is_some();
            if button(
                ui,
                rect(end - 220., y, 112., 32.),
                "pin",
                if pinned {
                    local("清除基线", "Clear baseline")
                } else {
                    local("设为基线", "Set baseline")
                },
                pinned,
                t,
            ).on_hover_text(if pinned {
                local(
                    "移除对照快照，隐藏进程、分项和应用变化。当前读数会保留。",
                    "Remove the comparison snapshot and hide memory changes. Keep the current readings.",
                )
            } else {
                local(
                    "记住当前快照，对比进程、差值分项和应用的用量变化。\n进程默认按提交变化排序，新增进程按当前全额计入。",
                    "Compare processes, system components and applications with this snapshot. New processes count at their full size.",
                )
            }).clicked() {
                self.baseline = if pinned { None } else { Some(s.clone()) };
                self.page_scan.pin(!pinned);
                self.growth = (!pinned).then_some(Metric::PrivateCommit);
                self.sort();
            }
            if button(
                ui,
                rect(end - 98., y, 98., 32.),
                "pause",
                if self.paused {
                    local("继续", "Resume")
                } else {
                    local("冻结", "Freeze")
                },
                self.paused,
                t,
            ).on_hover_text(if self.paused {
                local(
                    "恢复每秒刷新，保留已设的基线。也可按空格键。",
                    "Resume one-second updates and keep any baseline. Shortcut: Space.",
                )
            } else {
                local(
                    "暂停图表和列表的自动刷新，进程仍在运行。点「继续」或按空格键恢复。",
                    "Pause chart and list updates. Processes keep running. Click Resume or press Space to refresh again.",
                )
            }).clicked() || active
                && !ui.ctx().egui_wants_keyboard_input()
                && ui.input(|i| i.key_pressed(Key::Space))
            {
                self.paused = !self.paused;
                self.next = None;
                ui.ctx().request_repaint();
            }
        }
        let mut top = y + 48.;
        if let Some(e) = &self.error {
            label(
                ui,
                x,
                top + 8.,
                format!(
                    "{}  {e}",
                    local(
                        "刷新失败，保留上次结果",
                        "Refresh failed, last result retained"
                    )
                ),
                13.,
                t.danger,
            );
            top += 28.;
        }
        let Some(s) = self.current.clone() else {
            if self.error.is_none() {
                ui.put(
                    Rect::from_center_size(r.center(), vec2(30., 30.)),
                    egui::Spinner::new().color(t.accent),
                );
            }
            return false;
        };
        let ch = (r.height() * 0.209).clamp(142., 174.) + 27.;
        let gap = 14.;
        let cw = (w - gap) / 2.;
        for (i, commit) in [false, true].into_iter().enumerate() {
            self.chart(
                ui,
                rect(x + (cw + gap) * i as f32, top, cw, ch),
                t,
                commit,
                &s,
                chart,
            );
        }
        top += ch + gap;
        let side = (w * 0.285).clamp(255., 370.);
        let h = (r.bottom() - top - pad).max(140.);
        if let Some(panel) = &mut self.breakdown {
            panel.show(
                ui,
                rect(x, top, w, h),
                t,
                &s.usage,
                self.baseline.as_ref().map(|v| &v.usage),
                self.redacted,
                &mut self.page_scan,
            );
        } else {
            self.table(ui, rect(x, top, w - side - gap, h), t, &s.snapshot, active);
            self.sidebar(ui, rect(end - side, top, side, h), t, &s.snapshot);
        }
        false
    }
    fn chart(
        &mut self,
        ui: &mut Ui,
        r: Rect,
        t: &Theme,
        commit: bool,
        sample: &Sample,
        chart: &str,
    ) {
        let s = &sample.snapshot;
        let p = ui.painter();
        p.rect_filled(r, cr(14.), t.surface);
        let sys = s.info.system;
        let x = r.left() + 18.;
        let end = r.right() - 18.;
        let y = r.top() + 23.;
        let (name, used, total, remaining, c) = if commit {
            (
                local("系统提交", "Commit"),
                sys.commit_used_bytes,
                sys.commit_limit_bytes,
                sys.commit_remaining_bytes,
                violet(t),
            )
        } else {
            (
                local("物理内存", "Physical memory"),
                sys.physical_used(),
                sys.physical_total_bytes,
                Some(sys.physical_available_bytes),
                accent(t),
            )
        };
        let pct = used as f64 / total.max(1) as f64;
        let color = if pct > 0.9 { t.warn } else { c };
        p.circle_filled(pos2(x + 4., y), 4., color);
        title(ui, x + 16., y, name, 14., t.text);
        if chart != "donut" {
            value(ui, end, y, format!("{:.1}%", 100. * pct), 15., color);
        }
        let base = r.bottom() - 47.;
        let num = if r.width() < 460. { 22. } else { 27. };
        title(ui, x, y + 34., size(used), num, t.text);
        label(
            ui,
            x,
            y + 61.,
            format!("/ {}", size(total)),
            13.,
            t.text_dim,
        );
        label(
            ui,
            x,
            base,
            if commit {
                local("剩余可提交", "Headroom")
            } else {
                local("可用", "Available")
            },
            12.,
            t.text_dim,
        );
        value(
            ui,
            end,
            base,
            remaining
                .map(size)
                .unwrap_or_else(|| local("超出上限", "Over limit").into()),
            14.,
            color,
        );
        let (private, gap) = sample.usage.totals.comparison(sys, commit);
        let footer = r.bottom() - 19.;
        let caption = if commit {
            local("私有提交合计", "Private commit")
        } else {
            local("私有驻留合计", "Private WS")
        };
        let mid = x + (end - x) * 0.5;
        line(ui, x, end, footer - 14., t.stroke);
        for is_gap in [false, true] {
            let (left, right) = if is_gap {
                (mid + 9., end)
            } else {
                (x, mid - 9.)
            };
            let response = ui
                .interact(
                    rect(left - 6., footer - 12., right - left + 12., 24.),
                    Id::new(("memory-detail", commit, is_gap)),
                    Sense::click(),
                )
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            let selected = self
                .breakdown
                .as_ref()
                .is_some_and(|v| v.commit == commit && (v.source != Source::Private) == is_gap);
            if selected || response.hovered() || response.has_focus() {
                p.rect_filled(
                    response.rect,
                    cr(6.),
                    with_alpha(c, if selected { 0.16 } else { 0.09 }),
                );
            }
            label(
                ui,
                left,
                footer,
                if is_gap {
                    local("差值", "Gap")
                } else {
                    caption
                },
                12.,
                if selected { c } else { t.text_dim },
            );
            value(
                ui,
                right - 14.,
                footer,
                if is_gap { signed(gap) } else { size(private) },
                12.5,
                if is_gap { c } else { t.text },
            );
            widgets::draw_icon(
                p,
                Icon::Forward,
                Rect::from_center_size(pos2(right - 4., footer), vec2(11., 11.)),
                c,
            );
            if response.clicked() {
                self.breakdown = Some(breakdown::Panel::new(commit, is_gap));
            }
            if !is_gap {
                response.on_hover_text(local(
                    "按程序名称合并进程，查看各应用的私有用量和占比。",
                    "View private usage and share by executable name.",
                ));
                continue;
            }
            response.on_hover_ui(|ui| {
            ui.set_max_width(330.);
            ui.strong(if commit {
                local("系统提交量 − 全部进程私有提交", "System commit − all private commit")
            } else {
                local("已用物理内存 − 全部进程私有驻留", "Used RAM − all private working sets")
            });
            ui.label(format!("{} − {} ≈ {}", size(used), size(private), signed(gap)));
            ui.label(if commit {
                local(
                    "差值包括内核和共享提交等。提交量不等于实际驻留的物理内存。",
                    "The gap includes kernel and shared commitments. Committed memory need not be resident.",
                )
            } else {
                local(
                    "差值包括内核、共享驻留页和部分缓存等。待机页已计入可用内存。",
                    "The gap includes kernel memory, shared resident pages and some cache. Standby pages count as available.",
                )
            });
            ui.label(local(
                "差值按字节计算，显示时四舍五入。筛选不影响全机合计。",
                "Calculated in bytes before rounding, across all processes in this snapshot regardless of filters.",
            ));
            if !commit && s.info.unverified_zero_count > 0 {
                ui.label(format!(
                    "{} {}",
                    local("私有驻留为零、待核实的进程数", "Unverified private WS zeros"),
                    s.info.unverified_zero_count
                ));
            }
            ui.label(local("点击查看分项、未归属用量和变化。","Click to view components, the remainder and changes."));
            });
        }
        if matches!(chart, "pie" | "donut") {
            let donut = chart == "donut";
            let radius = (base - r.top() - 24.) * 0.5;
            let center = pos2(x + (end - x) * 0.68, r.top() + radius + 10.);
            let track = lerp_color(t.surface, t.text_dim, 0.26);
            let fraction = pct.clamp(0., 1.) as f32;
            let tau = std::f32::consts::TAU;
            let split = fraction * tau;
            let inner = if donut { radius * 0.69 } else { 0.0 };
            let mut mesh = egui::Mesh::default();
            for (arc, fill) in [(0.0..split, color), (split..tau, track)] {
                super::sunburst::mesh_sector(
                    &mut mesh,
                    center,
                    inner..radius,
                    arc,
                    fill,
                    p.pixels_per_point(),
                );
            }
            p.add(egui::Shape::mesh(mesh));
            if donut {
                p.text(
                    center,
                    Align2::CENTER_CENTER,
                    format!("{:.1}%", 100. * pct),
                    bold(15.),
                    t.text,
                );
            }
            return;
        }
        let track = rect(x, base - 16., end - x, 4.);
        p.rect_filled(track, cr(2.), t.stroke);
        p.rect_filled(
            rect(x, track.top(), track.width() * pct.clamp(0., 1.) as f32, 4.),
            cr(2.),
            color,
        );
        let plot = Rect::from_min_max(
            pos2(x + if r.width() < 460. { 153. } else { 185. }, y + 17.),
            pos2(end, base - 26.),
        );
        let measure = |s: &System| {
            if commit {
                s.commit_used_bytes
            } else {
                s.physical_used()
            }
        };
        let history: Vec<_> = self
            .series
            .iter()
            .rev()
            .take_while(|(at, _)| s.at.duration_since(*at).as_secs() <= 60)
            .map(|(at, v)| (*at, measure(v)))
            .collect();
        let min = history.iter().map(|e| e.1).min().unwrap_or(used);
        let max = history.iter().map(|e| e.1).max().unwrap_or(used);
        let span = (max - min).max(16 << 20) as f64;
        let dt = history
            .last()
            .map_or(1., |v| (s.at - v.0).as_secs_f32().max(1.));
        let mut prev = None;
        for &(at, v) in history.iter().rev() {
            let point = pos2(
                plot.right() - (s.at - at).as_secs_f32() / dt * plot.width(),
                plot.bottom() - plot.height() * (0.15 + 0.70 * ((v - min) as f64 / span) as f32),
            );
            if let Some((q, old)) = prev {
                if at.duration_since(old) < Duration::from_millis(1800) {
                    let mut mesh = egui::Mesh::default();
                    for a in [q, point] {
                        mesh.colored_vertex(a, with_alpha(c, 0.29));
                        mesh.colored_vertex(pos2(a.x, plot.bottom()), with_alpha(c, 0.01));
                    }
                    mesh.add_triangle(0, 1, 2);
                    mesh.add_triangle(1, 2, 3);
                    p.add(mesh);
                    p.line_segment([q, point], Stroke::new(1.8, c));
                }
            }
            prev = Some((point, at));
        }
        if let Some((pt, _)) = prev {
            p.circle_filled(pt, 3., c);
        }
        if let Some(pos) = ui
            .interact(plot, Id::new(("trend", commit)), Sense::hover())
            .hover_pos()
        {
            let age = dt * ((plot.right() - pos.x) / plot.width()).clamp(0., 1.);
            if let Some(&(at, v)) = history
                .iter()
                .min_by_key(|(at, _)| ((s.at - *at).as_secs_f32() - age).abs().to_bits())
            {
                let px = plot.right() - (s.at - at).as_secs_f32() / dt * plot.width();
                p.vline(px, plot.y_range(), Stroke::new(1., t.text_dim));
                value(
                    ui,
                    end - 4.,
                    plot.top(),
                    format!("−{:.0} s   {}", (s.at - at).as_secs_f32(), size(v)),
                    12.,
                    t.text,
                );
            }
        }
    }
}
const CHANGE_METRICS: [Metric; 2] = [Metric::PrivateWs, Metric::PrivateCommit];

fn column_help(ui: &mut Ui, metric: Metric, is_diff: bool, t: &Theme) {
    let (title, description) = match (metric, is_diff) {
        (Metric::PrivateWs, true) => (
            local("驻留变化 · 独占的物理内存增减了多少？", "Change in private working set"),
            local(
                "当前私有驻留减去基线值。正数表示增加，负数表示减少。已提交的内存可能尚未驻留。",
                "Current private working set minus its baseline. Positive means growth, negative means a decrease. Committed memory may not be resident.",
            ),
        ),
        (_, true) => (
            local("提交变化 · 相比基线增减了多少？", "Change in private commit"),
            local(
                "同一进程当前的私有提交减去基线值。\n正数表示增加，负数表示减少。私有驻留可能不变。",
                "Current private commit minus the baseline for the same process. Positive means growth, negative means a decrease. Private RAM may stay the same.",
            ),
        ),
        (Metric::PrivateWs, false) => (
            local("私有驻留 · 进程独占了多少物理内存？", "Private working set · Exclusive RAM"),
            local(
                "当前工作集中，只有这个进程能用的物理内存。\n工作集已包含私有驻留，两列相加会重复计算。",
                "The part of the working set that only this process can use. Adding it to the working set would count it twice.",
            ),
        ),
        (Metric::PrivateCommit, false) => (
            local("私有提交 · 系统承诺了多少内存？", "Private commit · Guaranteed memory"),
            local(
                "Windows 承诺为这个进程提供的私有内存。\n还没使用或已换出的部分仍算提交。\n已驻留的部分也算在工作集里，三列不能相加。",
                "Private memory Windows has committed to this process. Some may be untouched or paged out, and some may already be in the working set. Adding all three columns would double-count memory.",
            ),
        ),
        (Metric::Ws, false) => (
            local("工作集 · 算上共享部分占了多少内存？", "Working set · Resident memory"),
            local(
                "包括私有驻留和当前驻留的可共享内存。\n跨进程相加，可能会重复计算同一块共享内存。",
                "Private and shareable memory currently in RAM. Adding working sets across processes can count the same shared pages more than once.",
            ),
        ),
    };
    ui.set_max_width(330.);
    ui.spacing_mut().item_spacing.y = 5.;
    ui.label(egui::RichText::new(title).font(bold(14.)).color(accent(t)));
    ui.label(description);
    if is_diff {
        ui.separator();
        ui.label(local(
            "新增进程从零起算，按当前全额排序。横条长度按本列变化的绝对值比较。无法确认进程身份时显示「—」。",
            "New processes start at zero and rank at their full size. Bars compare absolute changes in this column. A dash means identity is uncertain.",
        ));
    } else {
        ui.separator();
        ui.label(local(
            "例如，私有提交 200 MiB，私有驻留 80 MiB。\n加上可共享的 40 MiB，工作集是 120 MiB。",
            "For example, of 200 MiB committed privately, 80 MiB is in RAM. With 40 MiB of shareable RAM, the working set is 120 MiB.",
        ));
    }
}

impl MemoryView {
    fn table(&mut self, ui: &mut Ui, r: Rect, t: &Theme, s: &Snapshot, active: bool) {
        ui.painter().rect_filled(r, cr(14.), t.surface);
        let x = r.left() + 16.;
        let end = r.right() - 16.;
        let y = r.top();
        let wide = r.width() > 680.;
        title(ui, x, y + 28., local("进程", "Processes"), 17., t.text);
        label(
            ui,
            x + if crate::i18n::current() == "zh" {
                48.
            } else {
                102.
            },
            y + 28.,
            format!("{} / {}", self.indices.len(), s.rows.len()),
            12.,
            t.text_dim,
        );
        let search = rect(
            end - if wide { 218. } else { 165. },
            y + 12.,
            if wide { 218. } else { 165. },
            30.,
        );
        ui.painter().rect_filled(search, cr(7.), t.bg_top);
        let input = ui.put(
            search.shrink2(vec2(9., 5.)),
            egui::TextEdit::singleline(&mut self.filter)
                .id(Id::new("memory-filter"))
                .font(font(13.))
                .text_color(t.text)
                .frame(egui::Frame::NONE)
                .hint_text(local("搜索名称或 PID", "Name or PID")),
        );
        if active && ui.input(|i| i.modifiers.command && i.key_pressed(Key::F)) {
            input.request_focus();
        }
        let mut reset = input.changed();
        if self.high_count > 0 || self.only_high {
            let text = format!("{}  {}", local("高于参考", "Above ref."), self.high_count);
            if widgets::button(
                ui,
                rect(search.left() - 146., search.top(), 136., search.height()),
                Id::new("memory-high"),
                &text,
                Some(Icon::Warning),
                if self.only_high { BtnStyle::Primary } else { BtnStyle::Subtle },
                t,
            )
            .on_hover_text(if self.only_high {
                local("取消筛选，显示所有匹配的进程", "Show all matching processes.")
            } else {
                local("只看私有驻留高于当前参考值的进程。选中一项可查看原因和建议。", "Show only matching processes above their private working set reference. Select one for possible causes and advice.")
            })
            .clicked() {
                self.only_high = !self.only_high;
                reset = true;
            }
        }
        let pinned = self.baseline.is_some();
        let current_cols = [
            (Metric::PrivateWs, local("私有驻留", "Private WS")),
            (Metric::PrivateCommit, local("私有提交", "Commit")),
            (Metric::Ws, local("工作集", "WS")),
        ];
        let current_count = if pinned && !wide { 2 } else { 3 };
        let change_count = if pinned { CHANGE_METRICS.len() } else { 0 };
        let num = current_count + change_count;
        let col = ((end - x - 146.) / num as f32).clamp(88., if wide { 116. } else { 96. });
        let name_end = end - col * num as f32;
        let top = y + 68.;
        label(
            ui,
            x,
            top,
            local("名称  /  PID", "Name  /  PID"),
            12.,
            t.text_dim,
        );
        for i in 0..num {
            let is_diff = i >= current_count;
            let (metric, heading) = if is_diff {
                let metric = CHANGE_METRICS[i - current_count];
                let heading = if metric == Metric::PrivateWs {
                    local("驻留变化", "Δ Private WS")
                } else {
                    local("提交变化", "Δ Commit")
                };
                (metric, heading)
            } else {
                current_cols[i]
            };
            let right = name_end + (i + 1) as f32 * col;
            let on =
                self.growth.is_some() == is_diff && self.growth.unwrap_or(self.order) == metric;
            let response = ui
                .interact(
                    rect(right - col + 2., top - 13., col - 2., 26.),
                    Id::new(("order", metric, is_diff)),
                    Sense::click(),
                )
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_ui(|ui| column_help(ui, metric, is_diff, t));
            if response.clicked() {
                self.growth = is_diff.then_some(metric);
                if !is_diff {
                    self.order = metric;
                }
                reset = true;
            }
            let text = if on {
                format!("{heading} ↓")
            } else {
                heading.into()
            };
            value(
                ui,
                right,
                top,
                text,
                12.,
                if on || response.hovered() {
                    accent(t)
                } else {
                    t.text_dim
                },
            );
        }
        line(ui, x, end, y + 87., t.stroke);
        if reset {
            self.sort()
        }
        if self.indices.is_empty() {
            ui.painter().text(
                r.center(),
                Align2::CENTER_CENTER,
                if self.only_high {
                    local(
                        "当前结果中没有高于参考的进程",
                        "No matching processes above reference",
                    )
                } else {
                    local("没有匹配的进程", "No matching processes")
                },
                font(15.),
                t.text_dim,
            );
            if button(
                ui,
                Rect::from_center_size(r.center() + vec2(0., 38.), vec2(116., 32.)),
                "clear-filter",
                local("清除筛选", "Clear filter"),
                false,
                t,
            )
            .clicked()
            {
                self.filter.clear();
                self.only_high = false;
                self.sort()
            }
            return;
        }
        let list = Rect::from_min_max(
            pos2(r.left() + 6., y + 90.),
            pos2(r.right() - 6., r.bottom() - 8.),
        );
        let height = if r.height() > 380. { 43. } else { 37. };
        let mut scroll = egui::ScrollArea::vertical()
            .id_salt("mem-table")
            .auto_shrink([false, false]);
        if reset {
            scroll = scroll.vertical_scroll_offset(0.)
        }
        let down = active && !input.has_focus() && ui.input(|i| i.key_pressed(Key::ArrowDown));
        let up = active && !input.has_focus() && ui.input(|i| i.key_pressed(Key::ArrowUp));
        if up || down {
            let index = self
                .indices
                .iter()
                .position(|&i| self.selected == Some(s.rows[i].key()))
                .unwrap_or_default();
            let target = if up {
                index.saturating_sub(1)
            } else {
                (index + 1).min(self.indices.len() - 1)
            };
            self.selected = Some(s.rows[self.indices[target]].key());
            scroll = scroll
                .vertical_scroll_offset((target as f32 * height - list.height() / 2.).max(0.));
        }
        let max = s.rows.first().map_or(1, |p| p.private_ws_bytes.max(1));
        ui.scope_builder(egui::UiBuilder::new().max_rect(list), |ui| {
            ui.spacing_mut().item_spacing.y = 0.;
            scroll.show_rows(ui, height, self.indices.len(), |ui, range| {
                for k in range {
                    let q = &s.rows[self.indices[k]];
                    let (_, row) = ui.allocate_space(vec2(list.width() - 10., height));
                    let resp = ui
                        .interact(row, Id::new(("mem-row", q.key())), Sense::click())
                        .on_hover_cursor(egui::CursorIcon::PointingHand);
                    if resp.clicked() {
                        self.selected = Some(q.key())
                    }
                    let selected = self.selected == Some(q.key());
                    let mid = row.center().y;
                    if selected || resp.hovered() || resp.has_focus() {
                        ui.painter().rect_filled(
                            row.shrink2(vec2(0., 1.)),
                            cr(7.),
                            if selected {
                                with_alpha(t.accent, 0.22)
                            } else {
                                t.surface_hi
                            },
                        );
                    }
                    if selected {
                        ui.painter().rect_filled(
                            rect(row.left(), mid - 10., 3., 20.),
                            cr(2.),
                            accent(t),
                        );
                    }
                    let name = if q.name.is_empty() {
                        local("进程", "Process")
                    } else {
                        &q.name
                    };
                    let guide = self.guides.get(q);
                    let high = guide.is_some_and(guide::Note::high);
                    let change = self
                        .baseline
                        .as_ref()
                        .map(|base| base.snapshot.change_to(q));
                    let new = matches!(change, Some(ProcessChange::New));
                    let name_right = name_end - if high { 22. } else { 5. };
                    if high {
                        widgets::draw_icon(
                            ui.painter(),
                            Icon::Warning,
                            Rect::from_center_size(pos2(name_end - 11., mid), vec2(15., 15.)),
                            warning(t),
                        );
                    }
                    let clipped = ui.painter().with_clip_rect(ui.clip_rect().intersect(rect(
                        x,
                        mid - height * 0.5,
                        (name_right - x).max(1.),
                        height,
                    )));
                    clipped.text(
                        pos2(x, mid - 7.),
                        Align2::LEFT_CENTER,
                        widgets::truncate(&clipped, name, &bold(13.), name_right - x),
                        bold(13.),
                        t.text,
                    );
                    let mut pid_x = x;
                    if new {
                        let badge = rect(x, mid + 1.5, 34., 15.);
                        clipped.rect_filled(badge, cr(4.), with_alpha(violet(t), 0.15));
                        clipped.text(
                            badge.center(),
                            Align2::CENTER_CENTER,
                            local("新增", "New"),
                            bold(10.5),
                            violet(t),
                        );
                        pid_x += 40.;
                    }
                    clipped.text(
                        pos2(pid_x, mid + 9.),
                        Align2::LEFT_CENTER,
                        format!("PID  {}", q.pid),
                        font(10.8),
                        t.text_dim,
                    );
                    resp.on_hover_ui(|ui| {
                        ui.set_max_width(320.);
                        ui.strong(format!("{}   ·   PID {}", name, q.pid));
                        if new {
                            ui.label(local(
                                "基线后新增，驻留和提交变化均按当前全额计算。",
                                "New since baseline. Both changes count the full current values.",
                            ));
                        }
                        if let Some(guide) = guide {
                            if guide.high() {
                                ui.label(local(
                                    "私有驻留高于参考值",
                                    "Private working set above reference",
                                ));
                            }
                            ui.label(guide.row_hint());
                        }
                    });
                    for i in 0..num {
                        let right = name_end + (i + 1) as f32 * col;
                        if i >= current_count {
                            let j = i - current_count;
                            let change = change.unwrap();
                            if let Some(n) = change_value(change, q, CHANGE_METRICS[j]) {
                                let c = change_color(t, change, n);
                                value(ui, right, mid - 3., signed(n), 12., c);
                                if n != 0 {
                                    let ratio = n.unsigned_abs() as f32
                                        / self.change_peaks[j].max(1) as f32;
                                    let width = ((col - 24.) * ratio).max(1.);
                                    ui.painter().rect_filled(
                                        rect(right - width, mid + 9., width, 3.),
                                        cr(2.),
                                        c,
                                    );
                                }
                            } else {
                                value(ui, right, mid, "—", 12., t.text_dim);
                            }
                        } else {
                            let metric = current_cols[i].0;
                            let bar = metric == Metric::PrivateWs;
                            let txt = if bar && q.unverified_zero() {
                                local("0 待核实", "0 ?").into()
                            } else {
                                size(q.value(metric))
                            };
                            value(
                                ui,
                                right,
                                mid - if bar { 3. } else { 0. },
                                txt,
                                12.5,
                                if bar { t.text } else { t.text_dim },
                            );
                            if bar {
                                let width = col - 24.;
                                ui.painter().rect_filled(
                                    rect(right - width, mid + 9., width, 3.),
                                    cr(2.),
                                    t.stroke,
                                );
                                ui.painter().rect_filled(
                                    rect(
                                        right - width,
                                        mid + 9.,
                                        width * q.private_ws_bytes as f32 / max as f32,
                                        3.,
                                    ),
                                    cr(2.),
                                    accent(t),
                                );
                            }
                        }
                    }
                }
            });
        });
    }

    fn sidebar(&mut self, ui: &mut Ui, r: Rect, t: &Theme, s: &Snapshot) {
        ui.painter().rect_filled(r, cr(14.), t.surface);
        let x = r.left() + 16.;
        let end = r.right() - 16.;
        let selected = self
            .selected
            .and_then(|key| s.rows.iter().find(|p| p.key() == key));
        let note = selected.and_then(|q| self.guides.get(q));
        let kernel_entry = selected.is_some_and(|q| q.name.eq_ignore_ascii_case("Registry"))
            || note.is_some_and(guide::Note::system_entry);
        let lookup = selected
            .filter(|_| !self.redacted && !kernel_entry)
            .map(Process::key);
        self.location.select(ui, lookup);
        let body = r.shrink2(vec2(4., 10.));
        ui.scope_builder(egui::UiBuilder::new().max_rect(body), |ui| {
            egui::ScrollArea::vertical()
                .id_salt(("mem-side", self.selected))
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    let start = ui.cursor().min.y;
                    let mut y = start + 17.;
                    if let Some(q) = selected {
                        let name = if q.name.is_empty() {
                            local("进程详情", "Process details")
                        } else {
                            &q.name
                        };
                        ui.painter()
                            .with_clip_rect(ui.clip_rect().intersect(rect(
                                x,
                                y - 14.,
                                end - x,
                                29.,
                            )))
                            .text(
                                pos2(x, y),
                                Align2::LEFT_CENTER,
                                widgets::truncate(ui.painter(), name, &bold(16.), end - x),
                                bold(16.),
                                t.text,
                            );
                        ui.interact(
                            rect(x, y - 12., end - x, 24.),
                            Id::new("mem-title"),
                            Sense::hover(),
                        )
                        .on_hover_text(name);
                        y += 23.;
                        label(
                            ui,
                            x,
                            y,
                            format!(
                                "PID {}    /    {} {}",
                                q.pid,
                                q.threads,
                                local("线程", "threads")
                            ),
                            12.,
                            t.text_dim,
                        );
                        y += 16.;
                        if kernel_entry {
                            label(
                                ui,
                                x,
                                y + 7.,
                                local(
                                    "系统内存条目，无独立程序文件",
                                    "System entry · no separate executable",
                                ),
                                11.5,
                                t.text_dim,
                            );
                            y += 24.;
                        } else if !self.redacted {
                            y = self.location.show(ui, rect(x, y, end - x, 0.), t);
                        }
                        if let Some(note) = note {
                            y = note.show(ui, rect(x, y, end - x, 0.), t, q, s);
                        } else {
                            y += 10.;
                        }
                        let row = |y: &mut f32, k: &str, v: String, c: Color32| {
                            label(ui, x, *y, k, 12.5, t.text_dim);
                            value(ui, end, *y, v, 12.5, c);
                            *y += 24.;
                        };
                        if note.is_none() || q.name.eq_ignore_ascii_case("System") {
                            row(
                                &mut y,
                                local("私有驻留", "Private WS"),
                                size(q.private_ws_bytes),
                                accent(t),
                            );
                        }
                        row(
                            &mut y,
                            local("私有提交", "Private commit"),
                            size(q.private_commit_bytes),
                            violet(t),
                        );
                        row(
                            &mut y,
                            local("含共享工作集", "WS incl. shared"),
                            size(q.ws_incl_shared_bytes),
                            t.text,
                        );
                        row(
                            &mut y,
                            local("峰值工作集", "Peak WS"),
                            size(q.peak_ws_bytes),
                            t.text,
                        );
                        row(
                            &mut y,
                            local("虚拟空间", "Virtual size"),
                            size(q.virtual_bytes),
                            t.text,
                        );
                        row(
                            &mut y,
                            local("硬缺页累计", "Hard faults"),
                            q.hard_faults.to_string(),
                            t.text,
                        );
                        let change = self
                            .baseline
                            .as_ref()
                            .map(|base| base.snapshot.change_to(q));
                        if let Some(change) = change {
                            for (metric, caption) in [
                                (Metric::PrivateWs, local("驻留变化", "Private WS Δ")),
                                (Metric::PrivateCommit, local("提交变化", "Commit change")),
                            ] {
                                if let Some(n) = change_value(change, q, metric) {
                                    row(&mut y, caption, signed(n), change_color(t, change, n));
                                } else {
                                    row(&mut y, caption, "—".into(), t.text_dim);
                                }
                            }
                        }
                        let tip = match change {
                            _ if q.unverified_zero() => {
                                local("系统报告零值，建议复核", "Zero reported. Verify live.")
                            }
                            Some(ProcessChange::New) => local(
                                "基线后新增，变化按当前全额计算",
                                "New since baseline · full size",
                            ),
                            Some(ProcessChange::Incomparable) => local(
                                "进程身份不明，无法与基线比较",
                                "Unknown identity · no comparison",
                            ),
                            Some(ProcessChange::Matched(d))
                                if d.finding == "commit_growth_without_similar_residency" =>
                            {
                                local(
                                    "提交增长，私有驻留未同步增长",
                                    "Commit grew faster than RAM.",
                                )
                            }
                            Some(ProcessChange::Matched(d))
                                if d.finding == "check_shared_mappings" =>
                            {
                                local("工作集增长，建议查看共享页", "Check shared mappings.")
                            }
                            _ => local(
                                "工作集含共享页，跨进程相加会重复",
                                "Shared pages can count twice.",
                            ),
                        };
                        label(
                            ui,
                            x,
                            y,
                            tip,
                            12.,
                            if q.unverified_zero() {
                                t.warn
                            } else {
                                t.text_dim
                            },
                        );
                        y += 19.;
                        let busy = self.inspection.is_some();
                        if widgets::button_ex(
                            ui,
                            rect(x, y, end - x, 32.),
                            Id::new(("inspect", q.key())),
                            if busy {
                                local("正在检查…", "Inspecting…")
                            } else {
                                local("复核并查看内存区域", "Verify & inspect pages")
                            },
                            None,
                            BtnStyle::Subtle,
                            t,
                            !busy,
                        )
                        .clicked()
                        {
                            self.checked = Some(q.key());
                            self.details = None;
                            let (pid, created) = q.key();
                            self.inspection = background(ui, move || {
                                Ok((
                                    deep::verify(pid, created)?,
                                    deep::inspect(pid, created, true)?,
                                ))
                            });
                        }
                        y += 51.;
                        if self.checked == Some(q.key()) {
                            match &self.details {
                                Some(Ok((v, d))) => {
                                    title(
                                        ui,
                                        x,
                                        y,
                                        if d.partial {
                                            local("实时复核 · 部分覆盖", "Live check · partial")
                                        } else {
                                            local("实时复核", "Live check")
                                        },
                                        13.,
                                        t.text,
                                    );
                                    y += 24.;
                                    for (k, n) in [
                                        ("EX2  WS", v.working_set_bytes),
                                        (local("区域提交", "Committed"), d.committed_bytes),
                                        (local("已保留", "Reserved"), d.reserved_bytes),
                                        (local("私有区域", "Private"), d.private_bytes),
                                        (local("映射", "Mapped"), d.mapped_bytes),
                                        (local("映像", "Images"), d.image_bytes),
                                    ] {
                                        label(ui, x, y, k, 12., t.text_dim);
                                        value(ui, end, y, size(n), 12., t.text);
                                        y += 22.;
                                    }
                                    label(
                                        ui,
                                        x,
                                        y,
                                        format!(
                                            "{} {} · {} / {} {}",
                                            d.regions,
                                            local("区域", "regions"),
                                            d.pages.examined_pages,
                                            d.pages.eligible_pages,
                                            local("页", "pages")
                                        ),
                                        12.,
                                        t.text_dim,
                                    );
                                    y += 24.;
                                    label(
                                        ui,
                                        x,
                                        y,
                                        format!(
                                            "{} {}   /   {} {}",
                                            d.pages.private_pages,
                                            local("私有", "private"),
                                            d.pages.shared_pages,
                                            local("共享", "shared")
                                        ),
                                        12.,
                                        t.text_dim,
                                    );
                                    y += 24.;
                                }
                                Some(Err(e)) => {
                                    let resp = ui.interact(
                                        rect(x, y - 10., end - x, 20.),
                                        Id::new("inspect-err"),
                                        Sense::hover(),
                                    );
                                    label(
                                        ui,
                                        x,
                                        y,
                                        local(
                                            "无法复核，悬停查看原因",
                                            "Unavailable · hover for reason",
                                        ),
                                        12.,
                                        t.warn,
                                    );
                                    resp.on_hover_text(e);
                                    y += 24.;
                                }
                                None => {}
                            }
                        }
                    }
                    line(ui, x, end, y - 3., t.stroke);
                    y += 18.;
                    title(ui, x, y, local("系统分项", "System counters"), 14., t.text);
                    y += 27.;
                    let sys = s.info.system;
                    for (k, v) in [
                        (
                            local("系统缓存（含待机）", "Cache incl. standby"),
                            size(sys.cache_bytes),
                        ),
                        (local("分页池", "Paged pool"), size(sys.paged_pool_bytes)),
                        (
                            local("非分页池", "Nonpaged pool"),
                            size(sys.nonpaged_pool_bytes),
                        ),
                        (
                            local("待核实零值", "Unverified zeros"),
                            s.info.unverified_zero_count.to_string(),
                        ),
                    ] {
                        label(ui, x, y, k, 12.5, t.text_dim);
                        value(ui, end, y, v, 12.5, t.text);
                        y += 24.;
                    }
                    ui.allocate_space(vec2(body.width() - 10., y - start));
                });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gaps_use_private_totals_and_preserve_negative_values() {
        let rows = [
            Process {
                private_ws_bytes: 80,
                private_commit_bytes: 200,
                ws_incl_shared_bytes: 120,
                ..Default::default()
            },
            Process {
                private_ws_bytes: 30,
                private_commit_bytes: 40,
                ws_incl_shared_bytes: 70,
                ..Default::default()
            },
        ];
        let sys = System {
            physical_total_bytes: 200,
            physical_available_bytes: 60,
            commit_used_bytes: 230,
            ..Default::default()
        };
        let totals = PrivateTotals::from_rows(&rows);
        assert_eq!(totals.comparison(sys, false), (110, 30));
        assert_eq!(totals.comparison(sys, true), (240, -10));
    }

    #[test]
    fn changes_rank_new_processes_at_full_size_and_unknowns_last() {
        let current = Process {
            pid: 1,
            created: 1,
            private_ws_bytes: 80,
            private_commit_bytes: 200,
            ..Default::default()
        };
        let old = Process {
            private_ws_bytes: 100,
            private_commit_bytes: 150,
            ..current.clone()
        };
        let matched = ProcessChange::Matched(osmcp_memory::Delta::between(&old, &current).unwrap());
        for (metric, expected) in [
            (Metric::PrivateWs, [Some(80), Some(-20), None]),
            (Metric::PrivateCommit, [Some(200), Some(50), None]),
        ] {
            let mut values = [matched, ProcessChange::Incomparable, ProcessChange::New]
                .map(|change| change_value(change, &current, metric));
            values.sort_by_key(|&value| Reverse(value));
            assert_eq!(values, expected);
        }
    }
}
