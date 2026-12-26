use super::*;
use egui::{Mesh, Shape, Stroke};

impl Performance {
    pub(super) fn card(&mut self, ui: &mut Ui, r: Rect, t: &Theme, i: usize, m: Metric) {
        let (x, y, end) = (r.left() + 17., r.top(), r.right() - 17.);
        let c = m.color(t);
        let small = r.height() < 180.;
        ui.painter().rect_filled(r, cr(14.), t.surface);
        let at = if self.devices.len() > 1 && m == Metric::Gpu {
            end - 83.
        } else {
            end
        };
        let header = ui
            .interact(
                rect(x - 5., y + 6., at - x + 5., 67.),
                Id::new(("perf-card", i)),
                Sense::click(),
            )
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(m.help());
        if header.clicked() {
            self.choose(m, false);
        }
        ui.painter().circle_filled(pos2(x + 4., y + 22.), 4., c);
        title(ui, x + 17., y + 22., m.label(), 14., t.text);
        if m == Metric::Gpu && self.devices.len() > 1 {
            let label = format!("GPU {}  ›", self.selected);
            let choose = widgets::button(
                ui,
                rect(end - 80., y + 9., 82., 27.),
                Id::new("perf-adapter"),
                &label,
                None,
                BtnStyle::Ghost,
                t,
            )
            .on_hover_text(local(
                "切换显卡，联动曲线、显存、引擎和进程",
                "Switch GPU for charts, memory, engines and processes",
            ));
            if choose.clicked() {
                self.selected = (self.selected + 1) % self.devices.len();
                self.dirty = true;
                self.reset_scroll = true;
            }
        }
        let gpu = self.current();
        let capacity = gpu.and_then(|d| d.capacity).filter(|v| *v > 0);
        let used = gpu.and_then(|d| d.dedicated);
        let failure = self.error[usize::from(i > 0)].is_some();
        let (value, subtitle) = match m {
            Metric::Cpu => (pct(self.cpu.busy), self.cpu.name.clone()),
            Metric::Gpu => (
                pct(gpu.and_then(|d| d.busy)),
                gpu.map(|d| d.name.clone()).unwrap_or_default(),
            ),
            _ => (
                bytes(used),
                match (capacity, used) {
                    (Some(total), Some(n)) => format!(
                        "{}  {}     ·     {:.1}%",
                        local("总量", "Total"),
                        size(total),
                        n as f64 * 100. / total as f64
                    ),
                    _ => local("专用显存容量未知", "Capacity unavailable").to_owned(),
                },
            ),
        };
        let desc = if failure {
            local("暂无数据", "Unavailable")
        } else if subtitle.is_empty() {
            local("正在采集…", "Sampling…")
        } else {
            &subtitle
        };
        let sz = if small { 26. } else { 30. };
        title(ui, x, y + if small { 51. } else { 55. }, &value, sz, t.text);
        let name = widgets::truncate(ui.painter(), desc, &font(12.), end - x);
        text(
            ui,
            x,
            y + if small { 75. } else { 83. },
            name,
            12.,
            t.text_dim,
        );
        ui.interact(
            rect(x, y + if small { 66. } else { 74. }, end - x, 18.),
            Id::new(("perf-label", i)),
            Sense::hover(),
        )
        .on_hover_text(desc);
        let top = y + if small { 92. } else { 106. };
        let plot = rect(x, top, end - x, r.bottom() - top - 28.);
        let bottom = r.bottom() - 14.;
        if failure {
            return;
        }
        let empty = Series::default();
        let series = if i == 0 {
            &self.cpu_history
        } else {
            gpu.and_then(|g| self.gpu_history.get(&g.id))
                .map_or(&empty, |h| &h[i - 1])
        };
        let scale = if m == Metric::Dedicated {
            capacity
                .map(|n| n as f32)
                .unwrap_or_else(|| series.iter().map(|(_, v)| *v).fold(1., f32::max))
        } else {
            100.
        };
        let from = sparkline(ui, plot, series, scale, c, t, i);
        text(ui, x, bottom, format!("{from:.0} s"), 11., t.text_dim);
        if m == Metric::Dedicated {
            right(
                ui,
                end,
                bottom,
                format!(
                    "{}  {}",
                    local("共享", "Shared"),
                    bytes(gpu.and_then(|d| d.shared))
                ),
                11.5,
                c,
            );
        } else {
            right(
                ui,
                end,
                bottom,
                if i == 0 { "250 ms" } else { "500 ms" },
                11.5,
                c,
            );
        }
    }

    pub(super) fn hardware(&self, ui: &mut Ui, r: Rect, t: &Theme) {
        ui.painter().rect_filled(r, cr(13.), t.surface);
        let x = r.left() + 16.;
        let end = r.right() - 16.;
        let y = r.top();
        let count = self.cpu.cores.len();
        let width = end - x;
        let color = accent(t);
        title(
            ui,
            x,
            y + 25.,
            local("逻辑处理器", "Logical processors"),
            15.,
            t.text,
        );
        right(
            ui,
            end,
            y + 25.,
            if count == 0 {
                "—".into()
            } else {
                count.to_string()
            },
            14.,
            color,
        );
        let cols = if count <= 16 { 4 } else { 8 };
        let lines = count.div_ceil(cols).max(1);
        let ch = ((r.height() * 0.38) / lines as f32).clamp(20., 40.);
        let bh = (ch * lines as f32).min((r.height() * 0.46).max(72.));
        let core_rect = rect(x, y + 46., width, bh);
        if count > 0 {
            ui.scope_builder(egui::UiBuilder::new().max_rect(core_rect), |ui| {
                ui.spacing_mut().item_spacing.y = 0.;
                egui::ScrollArea::vertical()
                    .id_salt("perf-cores")
                    .show_rows(ui, ch, lines, |ui, range| {
                        let cw = (width + 5.) / cols as f32;
                        for row in range {
                            let (_, area) = ui.allocate_space(vec2(width - 4., ch));
                            for col in 0..cols {
                                let index = row * cols + col;
                                let Some(&v) = self.cpu.cores.get(index) else {
                                    break;
                                };
                                let cell = rect(x + col as f32 * cw, area.top(), cw - 5., ch - 4.);
                                ui.painter().rect_filled(
                                    cell,
                                    cr(4.),
                                    with_alpha(color, 0.07 + 0.28 * v / 100.),
                                );
                                ui.painter().rect_filled(
                                    rect(
                                        cell.left(),
                                        cell.bottom() - 2.,
                                        cell.width() * v / 100.,
                                        2.,
                                    ),
                                    cr(1.),
                                    color,
                                );
                                let label = if cols == 4 {
                                    format!("{v:.0}%")
                                } else {
                                    format!("{v:.0}")
                                };
                                ui.painter().text(
                                    cell.center(),
                                    Align2::CENTER_CENTER,
                                    label,
                                    bold(if ch >= 27. { 12.5 } else { 11. }),
                                    t.text,
                                );
                                ui.interact(cell, Id::new(("perf-core", index)), Sense::hover())
                                    .on_hover_text(format!("CPU {index}   {v:.1}%"));
                            }
                        }
                    });
            });
        } else {
            text(
                ui,
                x,
                core_rect.center().y,
                local("暂无读数", "No readings yet"),
                12.,
                t.text_dim,
            );
        }
        let sep = core_rect.bottom() + 12.;
        ui.painter().hline(x..=end, sep, Stroke::new(1., t.stroke));
        title(
            ui,
            x,
            sep + 24.,
            local("GPU 引擎", "GPU engines"),
            15.,
            t.text,
        );
        let c = violet(t);
        let Some(gpu) = self.current() else {
            text(
                ui,
                x,
                sep + 58.,
                if self.error[1].is_some() {
                    local("无法读取显卡", "GPU unavailable")
                } else {
                    local("正在检测显卡…", "Detecting GPUs…")
                },
                13.,
                t.text_dim,
            );
            return;
        };
        right(ui, end, sep + 24., format!("GPU {}", self.selected), 12., c);
        let area = rect(x, sep + 44., width, r.bottom() - sep - 54.);
        if gpu.engines.is_empty() {
            text(
                ui,
                x,
                sep + 60.,
                local("暂无引擎读数", "No engine readings"),
                12.,
                t.text_dim,
            );
            return;
        }
        ui.scope_builder(egui::UiBuilder::new().max_rect(area), |ui| {
            ui.spacing_mut().item_spacing.y = 0.;
            egui::ScrollArea::vertical()
                .id_salt(("perf-engines", self.selected))
                .show_rows(ui, 33., gpu.engines.len(), |ui, range| {
                    for index in range {
                        let (name, val) = &gpu.engines[index];
                        let (_, row) = ui.allocate_space(vec2(width - 6., 33.));
                        let yy = row.top() + 9.;
                        let name = widgets::truncate(ui.painter(), name, &font(12.5), width - 70.);
                        text(ui, x, yy, name, 12.5, t.text);
                        right(
                            ui,
                            end - 5.,
                            yy,
                            pct(Some(*val)),
                            12.,
                            if *val > 0. { c } else { t.text_dim },
                        );
                        ui.painter().rect_filled(
                            rect(x, yy + 12., width - 6., 4.),
                            cr(2.),
                            t.bg_top,
                        );
                        if *val > 0. {
                            ui.painter().rect_filled(
                                rect(x, yy + 12., ((width - 6.) * val / 100.).max(2.), 4.),
                                cr(2.),
                                c,
                            );
                        }
                    }
                });
        });
    }
}

fn sparkline(
    ui: &Ui,
    r: Rect,
    series: &Series,
    max: f32,
    color: Color32,
    t: &Theme,
    i: usize,
) -> f32 {
    for f in [0., 0.5, 1.] {
        ui.painter().hline(
            r.x_range(),
            r.top() + r.height() * f,
            Stroke::new(1., with_alpha(t.stroke, 0.72)),
        );
    }
    let Some(&(latest, _)) = series.back() else {
        return 0.;
    };
    let span = latest
        .saturating_duration_since(series.front().unwrap().0)
        .as_secs_f32();
    let duration = span.clamp(5., 60.);
    let coords = |&(at, value): &(Instant, f32)| {
        let age = latest.saturating_duration_since(at).as_secs_f32();
        pos2(
            r.right() - r.width() * age / duration,
            r.bottom() - r.height() * (value / max).clamp(0., 1.),
        )
    };
    let points: Vec<_> = series.iter().map(coords).collect();
    let mut mesh = Mesh::default();
    let mut start = 0;
    for (j, &p) in points.iter().enumerate() {
        mesh.colored_vertex(p, with_alpha(color, 0.30));
        mesh.colored_vertex(pos2(p.x, r.bottom()), with_alpha(color, 0.025));
        if j == 0 {
            continue;
        }
        if series[j].0.saturating_duration_since(series[j - 1].0) > Duration::from_millis(1400) {
            ui.painter().add(Shape::line(
                points[start..j].to_owned(),
                Stroke::new(1.8, color),
            ));
            start = j;
            continue;
        }
        let k = 2 * j as u32;
        mesh.add_triangle(k - 2, k - 1, k);
        mesh.add_triangle(k, k - 1, k + 1);
    }
    ui.painter().add(Shape::mesh(mesh));
    ui.painter().add(Shape::line(
        points[start..].to_owned(),
        Stroke::new(1.8, color),
    ));
    ui.painter()
        .circle_filled(*points.last().unwrap(), 3., color);
    let hover = ui.interact(r, Id::new(("perf-plot", i)), Sense::hover());
    if let Some(pos) = hover.hover_pos() {
        let index = points
            .iter()
            .enumerate()
            .min_by(|(_, a), (_, b)| (a.x - pos.x).abs().total_cmp(&(b.x - pos.x).abs()))
            .unwrap()
            .0;
        let p = points[index];
        let (at, value) = series[index];
        ui.painter().vline(p.x, r.y_range(), Stroke::new(1., color));
        ui.painter().circle_filled(p, 3.5, color);
        let s = if i == 2 {
            size(value as u64)
        } else {
            pct(Some(value))
        };
        hover.on_hover_text(format!(
            "−{:.1} s   ·   {s}",
            latest.saturating_duration_since(at).as_secs_f32()
        ));
    }
    duration
}
