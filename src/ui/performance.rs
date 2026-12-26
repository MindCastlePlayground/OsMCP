//! Real-time Windows performance view. Only the visible rows are painted.
mod charts;
#[cfg(all(test, feature = "visual-tests"))]
mod fixture;
mod worker;
use super::{
    app::{App, Screen},
    memory::{accent, local, size, violet, warning},
    theme::{with_alpha, Theme},
    widgets::{self, bold, cr, font, BtnStyle},
};
use eframe::egui::{self, pos2, vec2, Align2, Color32, Id, Key, Rect, Sense, Ui};
use osmcp_memory::{
    cpu::{CpuProcess, CpuSample},
    gpu::{Adapter, GpuProcess},
};
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};
use worker::Workers;

#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub(crate) enum Metric {
    #[default]
    Cpu,
    Gpu,
    Dedicated,
    Shared,
}
impl Metric {
    fn label(self) -> &'static str {
        match self {
            Self::Cpu => "CPU",
            Self::Gpu => "GPU",
            Self::Dedicated => local("专用显存", "VRAM"),
            Self::Shared => local("共享内存", "Shared"),
        }
    }
    fn color(self, t: &Theme) -> Color32 {
        match self {
            Self::Cpu => accent(t),
            Self::Gpu => violet(t),
            Self::Dedicated => warning(t),
            Self::Shared => t.text_dim,
        }
    }
    fn help(self) -> &'static str {
        match self {
            Self::Cpu => local(
                "CPU 时间占所有逻辑处理器的比例。进程按约 1 秒的时间窗统计。",
                "CPU time across all logical processors. Per-process usage spans about one second.",
            ),
            Self::Gpu => local(
                "当前显卡最忙的引擎。不同引擎可以同时工作，取最高值。",
                "The busiest engine on this GPU. Engines may work concurrently.",
            ),
            Self::Dedicated => local(
                "所选显卡使用的专用显存。共享资源可能记在多个进程名下，进程数值不能直接相加。",
                "Dedicated memory on this GPU. Shared resources may count in several processes.",
            ),
            Self::Shared => local(
                "所选显卡使用的系统内存。多个进程可能使用同一分配。",
                "System memory used by this GPU. Processes can share allocations.",
            ),
        }
    }
}

fn rect(x: f32, y: f32, w: f32, h: f32) -> Rect {
    Rect::from_min_size(pos2(x, y), vec2(w, h))
}
fn text(ui: &Ui, x: f32, y: f32, s: impl AsRef<str>, sz: f32, c: Color32) {
    ui.painter()
        .text(pos2(x, y), Align2::LEFT_CENTER, s.as_ref(), font(sz), c);
}
fn title(ui: &Ui, x: f32, y: f32, s: impl AsRef<str>, sz: f32, c: Color32) {
    ui.painter()
        .text(pos2(x, y), Align2::LEFT_CENTER, s.as_ref(), bold(sz), c);
}
fn right(ui: &Ui, x: f32, y: f32, s: impl AsRef<str>, sz: f32, c: Color32) {
    ui.painter()
        .text(pos2(x, y), Align2::RIGHT_CENTER, s.as_ref(), bold(sz), c);
}
fn pct(v: Option<f32>) -> String {
    v.map_or_else(|| "—".to_owned(), |v| format!("{v:.1}%"))
}
fn bytes(v: Option<u64>) -> String {
    v.map(size).unwrap_or_else(|| "—".into())
}

type Series = VecDeque<(Instant, f32)>;
fn push(s: &mut Series, at: Instant, value: Option<f32>) {
    if let Some(v) = value {
        s.push_back((at, v));
    }
    while s
        .front()
        .is_some_and(|(t, _)| at.saturating_duration_since(*t) > Duration::from_secs(60))
        || s.len() > 255
    {
        s.pop_front();
    }
}

#[derive(Default)]
pub struct Performance {
    workers: Option<Workers>,
    pub(crate) paused: bool,
    pub(crate) metric: Metric,
    pub(crate) ascending: bool,
    pub(crate) filter: String,
    pub(crate) indices: Vec<usize>,
    pub(crate) selected: usize,
    pub(crate) devices: Vec<Adapter>,
    cpu: CpuSample,
    cpu_history: Series,
    gpu_history: std::collections::HashMap<String, [Series; 2]>,
    error: [Option<String>; 2],
    dirty: bool,
    reset_scroll: bool,
    pub(super) scripts: u32,
    #[cfg(all(test, feature = "visual-tests"))]
    fixture: bool,
    #[cfg(all(test, feature = "visual-tests"))]
    pub(crate) measures: [Vec<(Instant, u64, Duration)>; 2],
}

impl App {
    pub fn performance_ui(&mut self, ui: &mut Ui, screen: Rect) {
        self.window_drag_area(ui, rect(screen.left(), screen.top(), screen.width(), 60.));
        let pad = if screen.width() < 980. { 16. } else { 26. };
        let area = screen.shrink2(vec2(pad, 16.));
        self.admin_button(ui, rect(area.right() - 243., area.top(), 125., 32.));
        let view = self.performance.get_or_insert_with(|| {
            #[cfg(all(test, feature = "visual-tests"))]
            if crate::visual::running() {
                return Performance::fixture();
            }
            Performance::default()
        });
        if view.show(ui, area, &self.theme, self.modal.is_none()) {
            self.screen = Screen::Home;
        }
    }
}

impl Performance {
    fn set_cpu(&mut self, at: Instant, result: Result<CpuSample, String>) {
        match result {
            Ok(mut sample) => {
                self.error[0] = None;
                push(&mut self.cpu_history, at, sample.busy);
                if sample.processes.is_empty() {
                    sample.processes = std::mem::take(&mut self.cpu.processes);
                } else {
                    if std::env::args_os().any(|v| v == "--redact")
                        || crate::scan::demo::enabled() && !self.is_fixture()
                    {
                        for p in &mut sample.processes {
                            p.name = local("进程", "Process").into();
                        }
                    }
                    self.scripts = sample
                        .processes
                        .iter()
                        .fold(0, |s, p| s | crate::i18n::scripts_of(&p.name));
                    self.dirty = true;
                }
                self.cpu = sample;
            }
            Err(e) => {
                self.error[0] = Some(e);
                self.cpu = CpuSample::default();
                self.dirty = true;
            }
        }
    }
    fn is_fixture(&self) -> bool {
        #[cfg(all(test, feature = "visual-tests"))]
        {
            return self.fixture;
        }
        #[cfg(not(all(test, feature = "visual-tests")))]
        false
    }
    fn set_gpu(&mut self, at: Instant, result: Result<Vec<Adapter>, String>) {
        let previous = self.current().map(|g| g.id.clone());
        match result {
            Ok(devices) if !devices.is_empty() => {
                self.error[1] = None;
                self.devices = devices;
                self.selected = self
                    .devices
                    .iter()
                    .position(|d| Some(&d.id) == previous.as_ref())
                    .unwrap_or(0);
                self.gpu_history
                    .retain(|id, _| self.devices.iter().any(|d| &d.id == id));
                for gpu in &self.devices {
                    let history = self.gpu_history.entry(gpu.id.clone()).or_default();
                    push(&mut history[0], at, gpu.busy);
                    push(&mut history[1], at, gpu.dedicated.map(|v| v as f32));
                }
            }
            other => {
                self.error[1] = Some(other.err().unwrap_or_else(|| {
                    local("未检测到可用的显卡计数器", "No GPU counters available").into()
                }));
                self.devices.clear();
                self.selected = 0;
            }
        }
        self.dirty = true;
    }
    fn current(&self) -> Option<&Adapter> {
        self.devices.get(self.selected)
    }
    fn poll(&mut self, ui: &Ui) {
        #[cfg(all(test, feature = "visual-tests"))]
        if self.fixture {
            return;
        }
        if self.paused || ui.input(|i| i.viewport().minimized.unwrap_or(false)) {
            self.workers = None;
            return;
        }
        let w = self.workers.get_or_insert_with(|| Workers::start(ui.ctx()));
        let cpu = w.cpu.readings.try_recv().ok();
        let gpu = w.gpu.readings.try_recv().ok();
        if let Some(read) = cpu {
            #[cfg(all(test, feature = "visual-tests"))]
            self.measures[0].push((read.at, read.cpu_us, read.wall));
            self.set_cpu(read.at, read.result);
        }
        if let Some(read) = gpu {
            #[cfg(all(test, feature = "visual-tests"))]
            self.measures[1].push((read.at, read.cpu_us, read.wall));
            self.set_gpu(read.at, read.result);
        }
    }

    fn choose(&mut self, m: Metric, toggle: bool) {
        self.ascending = toggle && self.metric == m && !self.ascending;
        self.metric = m;
        self.dirty = true;
        self.reset_scroll = true;
    }

    fn sorted(&mut self) {
        if !self.dirty {
            return;
        }
        self.dirty = false;
        let filter = self.filter.trim().to_lowercase();
        let pid = filter.parse::<u32>().ok();
        let gpu = self.devices.get(self.selected);
        let rows = &self.cpu.processes;
        self.indices.clear();
        self.indices
            .extend(rows.iter().enumerate().filter_map(|(i, p)| {
                (filter.is_empty() || Some(p.pid) == pid || p.name.to_lowercase().contains(&filter))
                    .then_some(i)
            }));
        self.indices.sort_by_cached_key(|&i| {
            let p = &rows[i];
            let v = reading(self.metric, p, gpu.and_then(|g| g.processes.get(&p.pid)));
            let value = v.unwrap_or(0.);
            (
                v.is_none(),
                if self.ascending {
                    value.to_bits()
                } else {
                    !value.to_bits()
                },
                p.pid,
            )
        });
    }

    fn show(&mut self, ui: &mut Ui, r: Rect, t: &Theme, active: bool) -> bool {
        self.poll(ui);
        let (x, y, end) = (r.left(), r.top(), r.right());
        if widgets::button(
            ui,
            rect(x, y, 90., 32.),
            Id::new("perf-back"),
            local("‹  首页", "‹  Home"),
            None,
            BtnStyle::Subtle,
            t,
        )
        .clicked()
        {
            return true;
        }
        title(
            ui,
            x + 108.,
            y + 15.,
            local("实时性能", "Performance"),
            22.,
            t.text,
        );
        let (status, color) = if self.paused {
            (local("已冻结", "Frozen"), warning(t))
        } else if self.error.iter().any(Option::is_some) {
            (local("采集异常", "Unavailable"), t.danger)
        } else if self.cpu.busy.is_none() || self.devices.is_empty() {
            (local("采集中", "Sampling"), t.text_dim)
        } else {
            (local("实时", "Live"), accent(t))
        };
        let sx = x + if crate::i18n::current() == "zh" {
            222.
        } else {
            277.
        };
        ui.painter().circle_filled(pos2(sx, y + 16.), 3.5, color);
        text(ui, sx + 11., y + 15., status, 13., color);
        if widgets::button(
            ui,
            rect(end - 106., y, 106., 32.),
            Id::new("perf-freeze"),
            if self.paused {
                local("继续", "Resume")
            } else {
                local("冻结", "Freeze")
            },
            None,
            if self.paused {
                BtnStyle::Primary
            } else {
                BtnStyle::Subtle
            },
            t,
        )
        .on_hover_text(local(
            "暂停采集与刷新 · 空格",
            "Pause sampling and updates · Space",
        ))
        .clicked()
            || (active
                && !ui.ctx().egui_wants_keyboard_input()
                && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Space)))
        {
            self.paused = !self.paused;
            self.workers = None;
            if !self.paused {
                ui.ctx().request_repaint();
            }
        }
        let mut top = y + 48.;
        if let Some(error) = self.error.iter().flatten().next() {
            let message = widgets::truncate(ui.painter(), error, &font(13.), r.width() - 110.);
            text(ui, x, top + 10., message, 13., t.danger);
            if widgets::button(
                ui,
                rect(end - 90., top - 3., 90., 26.),
                Id::new("perf-retry"),
                local("重试", "Retry"),
                None,
                BtnStyle::Subtle,
                t,
            )
            .clicked()
            {
                self.error = [None, None];
                self.workers = None;
                self.paused = false;
                ui.ctx().request_repaint();
            }
            top += 34.;
        }
        let gap = 14.;
        let height = (r.height() * 0.27).clamp(150., 216.);
        let width = (r.width() - 2. * gap) / 3.;
        for (i, m) in [Metric::Cpu, Metric::Gpu, Metric::Dedicated]
            .into_iter()
            .enumerate()
        {
            self.card(
                ui,
                rect(x + (width + gap) * i as f32, top, width, height),
                t,
                i,
                m,
            );
        }
        top += height + gap;
        let side = (r.width() * 0.318).clamp(270., 420.);
        self.table(
            ui,
            rect(x, top, r.width() - side - gap, r.bottom() - top),
            t,
            active,
        );
        self.hardware(ui, rect(end - side, top, side, r.bottom() - top), t);
        false
    }

    fn table(&mut self, ui: &mut Ui, r: Rect, t: &Theme, active: bool) {
        let x = r.left() + 16.;
        let end = r.right() - 18.;
        let y = r.top();
        ui.painter().rect_filled(r, cr(13.), t.surface);
        let search = rect(
            end - (r.width() * 0.34).clamp(160., 242.),
            y + 11.,
            (r.width() * 0.34).clamp(160., 242.),
            30.,
        );
        ui.painter().rect_filled(search, cr(7.), t.bg_top);
        let input = ui.put(
            search.shrink2(vec2(8., 5.)),
            egui::TextEdit::singleline(&mut self.filter)
                .id(Id::new("perf-filter"))
                .font(font(13.))
                .frame(egui::Frame::NONE)
                .text_color(t.text)
                .hint_text(local("搜索名称或 PID", "Name or PID")),
        );
        if active && ui.input(|i| i.modifiers.command && i.key_pressed(Key::F)) {
            input.request_focus();
        }
        if input.changed() {
            self.dirty = true;
            self.reset_scroll = true;
        }
        let col = ((end - x) * 0.16).clamp(78., 132.);
        let metrics = [Metric::Cpu, Metric::Gpu, Metric::Dedicated, Metric::Shared];
        text(
            ui,
            x,
            y + 62.,
            local("名称 / PID", "Name / PID"),
            12.,
            t.text_dim,
        );
        for (i, m) in metrics.into_iter().enumerate() {
            let edge = end - (3 - i) as f32 * col;
            let resp = ui
                .interact(
                    rect(edge - col + 3., y + 47., col, 31.),
                    Id::new(("perf-sort", i)),
                    Sense::click(),
                )
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text(m.help());
            if resp.clicked() {
                self.choose(m, true);
            }
            let marker = if self.metric != m {
                ""
            } else if self.ascending {
                " ↑"
            } else {
                " ↓"
            };
            right(
                ui,
                edge,
                y + 62.,
                format!("{}{marker}", m.label()),
                12.,
                if self.metric == m || resp.hovered() {
                    m.color(t)
                } else {
                    t.text_dim
                },
            );
        }
        self.sorted();
        title(ui, x, y + 25., local("进程", "Processes"), 17., t.text);
        text(
            ui,
            x + if crate::i18n::current() == "zh" {
                49.
            } else {
                98.
            },
            y + 26.,
            format!("{} / {}", self.indices.len(), self.cpu.processes.len()),
            12.,
            t.text_dim,
        );
        let list = rect(x - 7., y + 81., r.width() - 16., r.height() - 90.);
        ui.painter()
            .hline(x..=end, list.top() - 3., egui::Stroke::new(1., t.stroke));
        if self.indices.is_empty() {
            let msg = if self.error[0].is_some() {
                local("无法读取进程", "Processes unavailable")
            } else if self.cpu.processes.is_empty() {
                local("正在读取进程…", "Reading processes…")
            } else {
                local("未找到匹配的进程", "No matching processes")
            };
            ui.painter().text(
                list.center(),
                Align2::CENTER_CENTER,
                msg,
                font(14.),
                t.text_dim,
            );
            return;
        }
        let mut scroll = egui::ScrollArea::vertical()
            .id_salt("perf-processes")
            .auto_shrink([false, false]);
        if std::mem::take(&mut self.reset_scroll) {
            scroll = scroll.vertical_scroll_offset(0.);
        }
        let row_h = if r.width() < 620. { 42. } else { 46. };
        let gpu = self.current();
        ui.scope_builder(egui::UiBuilder::new().max_rect(list), |ui| {
            ui.spacing_mut().item_spacing.y = 0.;
            scroll.show_rows(ui, row_h, self.indices.len(), |ui, range| {
                for k in range {
                    let p = &self.cpu.processes[self.indices[k]];
                    let g = gpu.and_then(|d| d.processes.get(&p.pid));
                    let (_, row) = ui.allocate_space(vec2(list.width() - 10., row_h));
                    let hover = ui
                        .interact(row, Id::new(("perf-row", p.pid)), Sense::hover())
                        .on_hover_text(&p.name);
                    if hover.hovered() {
                        ui.painter().rect_filled(row, cr(6.), t.surface_hi);
                    }
                    let cy = row.center().y;
                    let label = widgets::truncate(
                        ui.painter(),
                        &p.name,
                        &bold(13.),
                        end - col * 4. - x - 8.,
                    );
                    title(ui, x, cy - 7., label, 13., t.text);
                    text(ui, x, cy + 9., format!("PID {}", p.pid), 11., t.text_dim);
                    for (i, m) in metrics.into_iter().enumerate() {
                        let edge = end - (3 - i) as f32 * col;
                        let val = reading(m, p, g);
                        let content = match m {
                            Metric::Cpu => pct(p.busy),
                            Metric::Gpu => pct(g.and_then(|g| g.busy)),
                            Metric::Dedicated => bytes(g.and_then(|g| g.dedicated)),
                            Metric::Shared => bytes(g.and_then(|g| g.shared)),
                        };
                        let color = if val.is_none() {
                            t.text_faint
                        } else if m == self.metric {
                            m.color(t)
                        } else {
                            t.text
                        };
                        if let Some(v) = val.filter(|v| *v > 0.) {
                            let max = match m {
                                Metric::Cpu | Metric::Gpu => 100.,
                                Metric::Dedicated => {
                                    gpu.and_then(|g| g.capacity).unwrap_or(0) as f64
                                }
                                Metric::Shared => gpu.and_then(|g| g.shared).unwrap_or(0) as f64,
                            };
                            if max > 0. {
                                let w = (((v / max).min(1.) as f32) * (col - 7.)).max(2.);
                                ui.painter().rect_filled(
                                    rect(edge - w, cy + 11., w, 2.5),
                                    cr(1.),
                                    with_alpha(m.color(t), 0.8),
                                );
                            }
                        }
                        right(ui, edge, cy, content, 12.5, color);
                    }
                }
            });
        });
    }
}

fn reading(m: Metric, p: &CpuProcess, g: Option<&GpuProcess>) -> Option<f64> {
    match m {
        Metric::Cpu => p.busy.map(f64::from),
        Metric::Gpu => g?.busy.map(f64::from),
        Metric::Dedicated => g?.dedicated.map(|n| n as f64),
        Metric::Shared => g?.shared.map(|n| n as f64),
    }
}
