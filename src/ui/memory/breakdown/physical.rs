use super::{
    accent, amount, bold, label, local, rect, title, warning, Part, Row, Sort, Source, Table, Theme,
};
use crate::ui::memory::{background, button, poll, Pending};
use eframe::egui::{self, Id, Rect, Sense, Ui};
use osmcp_memory::pages::{self, Report};

#[derive(Default)]
pub(in crate::ui::memory) struct PageScan {
    report: Option<Report>,
    pinned: Option<Report>,
    pending: Pending<Report>,
    error: Option<String>,
}

fn load(newer_than: u64) -> Result<Report, String> {
    if let Some(path) = crate::settings::local_config_path("physical-pages.json") {
        if path.is_file() {
            let data = std::fs::read(path).map_err(|e| e.to_string())?;
            let saved: Report = serde_json::from_slice(&data).map_err(|e| e.to_string())?;
            if saved.measured_ms > newer_than {
                return Ok(saved);
            }
        }
    }
    pages::capture()
}

fn gap(report: &Report) -> i64 {
    report.used as i64 - report.private as i64
}

fn counts(report: &Report) -> [i64; 15] {
    let p = &report.pages;
    let mut n = [0i64; 15];
    for (v, &bytes) in n[1..12].iter_mut().zip(&p.active_bytes[1..12]) {
        *v = bytes as i64;
    }
    n[12] = p.modified_bytes as i64;
    n[13] = p.active_bytes[12..].iter().sum::<u64>() as i64;
    n[14] = (p.transition_bytes + p.bad_bytes) as i64;
    // The scan and the private working set snapshot have different timings
    // and accounting rules. Keep the signed reconciliation separate.
    n[0] = gap(report) - n[1..].iter().sum::<i64>();
    n
}

fn name(i: usize) -> &'static str {
    match i {
        0 => local("口径与采样差", "Reconciliation"),
        1 => local("文件映射", "Mapped files"),
        2 => local("页文件支持的映射", "Pagefile mappings"),
        3 => local("页表", "Page tables"),
        4 => Part::ResidentPaged.name(),
        5 => Part::Nonpaged.name(),
        6 => local("系统页表映射", "System PTEs"),
        7 => local("会话私有页", "Session private"),
        8 => local("文件系统元数据", "File metadata"),
        9 => local("AWE 锁定页", "AWE"),
        10 => local("驱动锁定页", "Driver locked"),
        11 => local("内核栈", "Kernel stacks"),
        12 => Part::Modified.name(),
        13 => local("未归属用途", "Unclassified"),
        _ => local("过渡及不可用页", "Other page states"),
    }
}

fn description(i: usize) -> &'static str {
    match i{
        0=>local("逐页统计与进程工作集使用不同的私有页定义，采集时间也有差异。此行用于对齐总量，不代表额外分配。","Page classification and private working sets differ in scope and time. This signed adjustment reconciles them."),
        1=>local("驻留的映射文件、程序映像及动态链接库。每个物理页只统计一次，多个进程可能共用。","Resident file mappings including executable images and DLLs. Shared physical pages count once."),
        2=>local("由页文件提供后备的映射，目前在物理内存中。多个进程可同时使用同一页。","Pagefile-backed mappings currently in RAM, potentially used by multiple processes."),
        3=>local("Windows 用于记录虚拟地址与物理页对应关系的内存。","Memory used for virtual-to-physical address translation."),
        4=>Part::ResidentPaged.help(),
        5=>Part::Nonpaged.help(),
        6=>local("系统地址空间中通过系统页表项映射的常驻内存，与页表结构本身分开统计。","RAM mapped through system page table entries, separate from page table storage."),
        7=>local("Windows 会话独占的常驻内存。","RAM private to Windows sessions."),
        8=>local("文件系统用于记录目录、文件属性、分配信息等的缓存。","Cached filesystem records for directories, attributes and allocation metadata."),
        9=>local("应用通过 Windows 地址窗口扩展使用的物理页。","Physical pages used by Address Windowing Extensions."),
        10=>local("由驱动锁定、无法换出的物理页。此计数没有提供具体驱动名称。","Pages locked in RAM by drivers. These counts do not identify an individual driver."),
        11=>local("系统为线程在内核中执行时保留的栈空间。","Stack space for threads executing in the kernel."),
        12=>Part::Modified.help(),
        13=>local("Windows 返回的其他用途代码，未按进程或驱动推测归属。","Other Windows page usage codes without a reliable owner."),
        _=>local("过渡状态或被 Windows 标记为不可用的页。","Pages in transition or marked unavailable by Windows."),
    }
}

impl PageScan {
    pub(super) fn needs_first_read(&self) -> bool {
        self.report.is_none() && self.pending.is_none() && self.error.is_none()
    }
    pub(in crate::ui::memory) fn pin(&mut self, enabled: bool) {
        self.pinned = if enabled { self.report.clone() } else { None };
    }

    pub(in crate::ui::memory) fn poll(&mut self) {
        if let Some(result) = poll(&mut self.pending) {
            match result {
                Ok(r) => {
                    self.report = Some(r);
                    self.error = None;
                }
                Err(e) => self.error = Some(e),
            }
        }
    }

    pub(super) fn open(&mut self, ui: &Ui) {
        if self.report.is_none() && self.pending.is_none() {
            self.refresh(ui);
        }
    }

    fn refresh(&mut self, ui: &Ui) {
        let last = self.report.as_ref().map_or(0, |r| r.measured_ms);
        self.error = None;
        self.pending = background(ui, move || load(last));
    }

    pub(super) fn show(
        &mut self,
        ui: &mut Ui,
        r: Rect,
        t: &Theme,
        sort: &mut Sort,
        source: &mut Source,
    ) -> bool {
        let x = r.left() + 15.;
        let y = r.top();
        let end = r.right() - 16.;
        let c = accent(t);
        ui.painter().rect_filled(r, super::cr(14.), t.surface);
        let back = button(
            ui,
            rect(x - 5., y + 10., 80., 28.),
            "parts-back",
            local("‹ 分项", "‹ Live"),
            false,
            t,
        )
        .clicked();
        title(
            ui,
            x + 84.,
            y + 24.,
            format!(
                "{}  {}",
                local("物理页", "Pages"),
                self.report
                    .as_ref()
                    .map(|r| amount(gap(r)))
                    .unwrap_or_default()
            ),
            15.,
            t.text,
        );
        if self.pending.is_some() {
            super::value(ui, end, y + 24., local("核对中…", "Scanning…"), 12., c);
        } else if button(
            ui,
            rect(end - 85., y + 10., 85., 28.),
            "scan-pages",
            local("重新核对", "Rescan"),
            false,
            t,
        )
        .on_hover_text(local(
            "载入更新的本机快照，或使用 Windows 性能分析权限按物理页重新统计。",
            "Load a newer local report or rescan with Windows profiling rights.",
        ))
        .clicked()
        {
            self.refresh(ui);
        }
        if let Some(error) = &self.error {
            let message = if error.contains("SeProfileSingleProcessPrivilege")
                || error.contains("C0000061")
            {
                local(
                    "需以管理员权限运行才能重新核对",
                    "Rescanning requires Windows profiling rights",
                )
            } else {
                local("读取失败，悬停查看原因", "Read failed · hover for details")
            };
            label(ui, x, y + 52., message, 12., warning(t));
            ui.interact(
                rect(x, y + 40., end - x, 25.),
                Id::new("page-failed"),
                Sense::hover(),
            )
            .on_hover_text(error);
        }
        let Some(report) = self.report.as_ref() else {
            let msg = if self.pending.is_some() {
                local("正在按用途汇总物理页…", "Classifying physical pages…")
            } else {
                local("尚无物理页快照", "No physical page report")
            };
            ui.painter().text(
                r.center(),
                egui::Align2::CENTER_CENTER,
                msg,
                bold(14.),
                t.text_dim,
            );
            return back;
        };
        let age = osmcp_memory::now_ms().saturating_sub(report.measured_ms) / 1000;
        let time = if age < 60 {
            format!("{} {}", age, local("秒前", "s ago"))
        } else if age < 3600 {
            format!("{} {}", age / 60, local("分钟前", "min ago"))
        } else {
            format!("{} {}", age / 3600, local("小时前", "h ago"))
        };
        if self.error.is_none() {
            label(
                ui,
                x,
                y + 52.,
                format!(
                    "{}  ·  {} {} − {} {}",
                    time,
                    local("已用", "Used"),
                    super::size(report.used),
                    local("私有驻留", "Private"),
                    super::size(report.private)
                ),
                12.,
                t.text_dim,
            );
        } else {
            super::value(ui, end, y + 52., time, 11., t.text_dim);
        }
        let current = counts(report);
        let before = self.pinned.as_ref().map(counts);
        let mut rows: Vec<_> = (0..15)
            .map(|i| Row {
                item: i,
                current: Some(current[i]),
                delta: before.as_ref().map(|b| current[i] - b[i]),
            })
            .collect();
        let table = Table::new(
            r,
            Id::new("physical-page-counts"),
            before.is_some(),
            gap(report),
            c,
        );
        let reset = table.header(
            ui,
            sort,
            local("用途 / 快照", "Page use"),
            local("占差值", "Share"),
            t,
        );
        sort.apply(&mut rows);
        table.list(
            ui,
            rows.len(),
            (table.area.height() / rows.len() as f32).clamp(27., 38.),
            reset,
            |ui, i, area| {
                let row = &rows[i];
                let key = row.item;
                let pool = match key {
                    4 => Some(Source::Paged),
                    5 => Some(Source::Nonpaged),
                    _ => None,
                };
                let hit = ui.interact(
                    area,
                    table.id.with(("page-use", key)),
                    if pool.is_some() {
                        Sense::click()
                    } else {
                        Sense::hover()
                    },
                );
                if let Some(pool) = pool {
                    if hit.hovered() {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    }
                    if hit.clicked() {
                        *source = pool;
                    }
                }
                if hit.hovered() || pool == Some(*source) {
                    ui.painter()
                        .rect_filled(area, super::cr(5.), super::with_alpha(c, 0.11));
                }
                let mid = area.center().y;
                let text = super::widgets::truncate(
                    ui.painter(),
                    name(key),
                    &bold(12.5),
                    table.share - x - 68.,
                );
                title(
                    ui,
                    x,
                    mid,
                    text,
                    12.5,
                    if key == 13 {
                        warning(t)
                    } else if pool.is_some() {
                        c
                    } else {
                        t.text
                    },
                );
                table.numbers(ui, row, mid, t);
                hit.on_hover_ui(|ui| {
                    ui.set_max_width(300.);
                    ui.strong(name(key));
                    ui.label(description(key));
                });
            },
        );
        back
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn page_classes_reconcile_without_adding_private_or_standby_again() {
        let mut report = Report {
            measured_ms: 0,
            elapsed_ms: 0,
            used: 1000,
            private: 300,
            pages: Default::default(),
        };
        report.pages.available_bytes = 500;
        report.pages.active_bytes[0] = 320;
        report.pages.active_bytes[1] = 410;
        report.pages.active_bytes[12] = 230;
        report.pages.modified_bytes = 80;
        let rows = counts(&report);
        assert_eq!(rows[0], -20);
        assert_eq!(rows[13], 230);
        assert_eq!(rows.iter().sum::<i64>(), 700);
    }
}
