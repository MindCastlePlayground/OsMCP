use super::tags;
use super::usage::{Part, Row, Source, Usage};
use super::{
    accent, bold, cr, label, line, local, rect, signed, size, title, value, violet, warning,
    widgets, with_alpha, Icon, Theme,
};
use eframe::egui::{self, pos2, vec2, Id, Rect, Sense, Ui};
use std::cmp::Ordering;
mod physical;
pub(super) use physical::PageScan;

pub(super) struct Panel {
    pub commit: bool,
    pub source: Source,
    parts_sort: Sort,
    apps_sort: Sort,
    grouped_by_tag: bool,
    pub(super) show_pages: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
enum Column {
    Share,
    #[default]
    Current,
    Change,
}

#[derive(Default)]
struct Sort {
    column: Column,
    ascending: bool,
}

impl Sort {
    fn by(&mut self, column: Column) {
        self.ascending = self.column == column && !self.ascending;
        self.column = column;
    }

    fn apply<K>(&self, rows: &mut [Row<K>]) {
        let key = |r: &Row<K>| {
            if self.column == Column::Change {
                r.delta
            } else {
                r.current
            }
        };
        rows.sort_by(|a, b| match (key(a), key(b)) {
            (Some(a), Some(b)) if self.ascending => a.cmp(&b),
            (Some(a), Some(b)) => b.cmp(&a),
            (None, None) => Ordering::Equal,
            (None, _) => Ordering::Greater,
            (_, None) => Ordering::Less,
        });
    }
}

fn amount(n: i64) -> String {
    if n < 0 {
        signed(n)
    } else {
        size(n as u64)
    }
}

fn percent(n: i64, total: i64) -> String {
    if total <= 0 {
        return "—".into();
    }
    let pct = n as f64 * 100. / total as f64;
    if pct > 0. && pct < 0.01 {
        "<0.01%".into()
    } else if pct.abs() < 1. && n != 0 {
        format!("{pct:.2}%")
    } else {
        format!("{pct:.1}%")
    }
}

impl Part {
    fn name(self) -> &'static str {
        match self {
            Self::ResidentPaged => local("分页池驻留", "Resident paged pool"),
            Self::Nonpaged => local("非分页池", "Nonpaged pool"),
            Self::Cache => local("系统缓存驻留", "Resident cache"),
            Self::Modified => local("已修改页", "Modified pages"),
            Self::Drivers => local("驱动驻留", "Resident drivers"),
            Self::Code => local("系统代码驻留", "Resident code"),
            Self::Paged => local("分页池", "Paged pool"),
            Self::Shared => local("共享提交", "Shared commit"),
            Self::Remaining => local("未归属", "Unattributed"),
        }
    }

    fn help(self) -> &'static str {
        match self {
            Self::ResidentPaged => local("分页池中目前在物理内存的部分。Windows 仅提供各进程的完整分页池用量，可在系统提交页查看。","Only pages currently in RAM. Per-process charges cover the full pool, shown under Commit."),
            Self::Nonpaged => local("必须留在物理内存的内核池。点击查看 Windows 记到各应用的用量。","Kernel pool that stays resident. Click to see charges by application."),
            Self::Cache => local("当前驻留的系统缓存。待机页已经算入可用内存，不在这里重复计算。","Resident system cache. Standby pages already count as available."),
            Self::Modified => local("已经修改、通常需要写回后才能重用的页面。","Modified pages that generally need writing back before reuse."),
            Self::Drivers => local("当前驻留的驱动程序代码。驱动申请的内存池在池项目中统计。","Resident driver code. Pool allocations are shown in the pool rows."),
            Self::Code => local("Windows 报告的当前驻留系统代码。","Resident system code reported by Windows."),
            Self::Paged => local("内核分页池总量，包含当前未驻留的部分。点击查看按进程记账的用量。","Entire paged pool, including nonresident pages. Click to see process charges."),
            Self::Shared => local("多个进程可能引用同一笔提交。逐进程相加会重复计算，无法据此分配应用占比。","Multiple processes can reference the same commitment. Adding individual readings would double-count it."),
            Self::Remaining => local("整机差值减去本页有读数的分项。可能包含共享驻留页、页表、未读取的项目和采样偏差。计数器可能重叠，余额可为负。","Gap minus the available counters. Includes unmeasured usage and sampling differences. Overlap can produce a negative balance."),
        }
    }

    fn source(self) -> Option<Source> {
        match self {
            Self::Nonpaged => Some(Source::Nonpaged),
            Self::Paged | Self::ResidentPaged => Some(Source::Paged),
            _ => None,
        }
    }
}

struct Table {
    area: Rect,
    id: Id,
    share: f32,
    current: f32,
    end: f32,
    pinned: bool,
    total: i64,
    color: egui::Color32,
}

impl Table {
    fn new(r: Rect, id: Id, pinned: bool, total: i64, color: egui::Color32) -> Self {
        let end = r.right() - 18.;
        let col = ((r.width() - 206.) / 2.).clamp(87., 117.);
        let current = end - if pinned { col } else { 0. };
        let share = current - col;
        let area = Rect::from_min_max(
            pos2(r.left() + 7., r.top() + 99.),
            pos2(r.right() - 7., r.bottom() - 8.),
        );
        Self {
            area,
            id,
            share,
            current,
            end,
            pinned,
            total,
            color,
        }
    }

    fn header(&self, ui: &mut Ui, sort: &mut Sort, first: &str, fraction: &str, t: &Theme) -> bool {
        if !self.pinned && sort.column == Column::Change {
            *sort = Sort::default();
        }
        let y = self.area.top() - 18.;
        label(ui, self.area.left() + 10., y, first, 12., t.text_dim);
        let mut changed = false;
        for (key, name, right) in [
            (Column::Share, fraction, self.share),
            (Column::Current, local("当前", "Current"), self.current),
            (Column::Change, local("变化", "Change"), self.end),
        ] {
            if key == Column::Change && !self.pinned {
                continue;
            }
            let hit = ui
                .interact(
                    rect(right - 73., y - 13., 76., 26.),
                    self.id.with(("heading", key)),
                    Sense::click(),
                )
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            if hit.clicked() {
                sort.by(key);
                changed = true;
                ui.ctx().request_repaint();
            }
            let on = sort.column == key;
            let suffix = if !on {
                ""
            } else if sort.ascending {
                " ↑"
            } else {
                " ↓"
            };
            value(
                ui,
                right,
                y,
                format!("{name}{suffix}"),
                12.,
                if on || hit.hovered() || hit.has_focus() {
                    self.color
                } else {
                    t.text_dim
                },
            );
        }
        line(
            ui,
            self.area.left() + 9.,
            self.end,
            self.area.top() - 2.,
            t.stroke,
        );
        changed
    }

    fn numbers<K>(&self, ui: &Ui, row: &Row<K>, y: f32, t: &Theme) {
        let c = self.color;
        if let Some(n) = row.current {
            let w = if self.total > 0 {
                (n as f32 / self.total as f32).clamp(0., 1.)
            } else {
                0.
            };
            let x = self.share - 57.;
            ui.painter()
                .rect_filled(rect(x, y - 10., 60., 20.), cr(4.), with_alpha(c, 0.065));
            if w > 0. {
                ui.painter().rect_filled(
                    rect(x, y - 10., (w * 60.).max(1.), 20.),
                    cr(4.),
                    with_alpha(c, 0.17),
                );
            }
            value(ui, self.share - 3., y, percent(n, self.total), 11.5, c);
            value(ui, self.current, y, amount(n), 12.5, t.text);
        } else {
            value(ui, self.share - 3., y, "—", 12., t.text_dim);
            value(ui, self.current, y, local("未读取", "N/A"), 12., t.text_dim);
        }
        if self.pinned {
            let color = match row.delta {
                Some(n) if n > 0 => warning(t),
                Some(n) if n < 0 => accent(t),
                _ => t.text_dim,
            };
            value(
                ui,
                self.end,
                y,
                row.delta.map(signed).unwrap_or_else(|| "—".into()),
                12.,
                color,
            );
        }
    }

    fn list(
        &self,
        ui: &mut Ui,
        len: usize,
        height: f32,
        reset: bool,
        mut draw: impl FnMut(&mut Ui, usize, Rect),
    ) {
        ui.scope_builder(egui::UiBuilder::new().max_rect(self.area), |ui| {
            ui.spacing_mut().item_spacing.y = 0.;
            let mut scroll = egui::ScrollArea::vertical()
                .id_salt(self.id)
                .auto_shrink([false, false]);
            if reset {
                scroll = scroll.vertical_scroll_offset(0.);
            }
            scroll.show_rows(ui, height, len, |ui, range| {
                for i in range {
                    let (_, r) = ui.allocate_space(vec2(self.area.width() - 7., height));
                    draw(ui, i, r.shrink2(vec2(0., 1.)));
                }
            });
        });
    }
}

impl Panel {
    pub fn new(commit: bool, gap: bool) -> Self {
        let source = if !gap {
            Source::Private
        } else if commit {
            Source::Paged
        } else {
            Source::Nonpaged
        };
        Self {
            commit,
            source,
            parts_sort: Sort::default(),
            apps_sort: Sort::default(),
            grouped_by_tag: gap,
            show_pages: false,
        }
    }

    pub fn show(
        &mut self,
        ui: &mut Ui,
        r: Rect,
        t: &Theme,
        now: &Usage,
        base: Option<&Usage>,
        redacted: bool,
        scan: &mut PageScan,
    ) {
        let w = (r.width() - 14.) / 2.;
        let left = rect(r.left(), r.top(), w, r.height());
        if self.show_pages {
            if scan.needs_first_read() {
                scan.open(ui);
            }
            if scan.show(ui, left, t, &mut self.parts_sort, &mut self.source) {
                self.show_pages = false;
            }
        } else {
            self.components(ui, left, t, now, base);
            if !self.commit && super::button(ui,rect(left.left()+140.,left.top()+10.,110.,28.),"page-report",local("物理页复核 ›","Page usage ›"),false,t)
                .on_hover_text(local("按用途统计物理页，区分文件映射、页表、锁定页等。实时计数器和物理页是两种独立的分类。","Inspect physical pages by use, separately from live counters.")).clicked() {
                self.show_pages=true;
            }
            if self.show_pages {
                scan.open(ui);
            }
        }
        self.applications(
            ui,
            rect(r.right() - w, r.top(), w, r.height()),
            t,
            now,
            base,
            redacted,
        );
    }

    fn components(&mut self, ui: &mut Ui, r: Rect, t: &Theme, now: &Usage, base: Option<&Usage>) {
        let c = if self.commit { violet(t) } else { accent(t) };
        let x = r.left() + 17.;
        let end = r.right() - 18.;
        let y = r.top();
        ui.painter().rect_filled(r, cr(14.), t.surface);
        let gap = now.gap(self.commit);
        let mut rows = now.breakdown(self.commit, base);
        let missing = rows.iter().filter(|row| row.current.is_none()).count();
        let rest = rows.last().and_then(|row| row.current).unwrap();
        title(
            ui,
            x,
            y + 25.,
            if self.commit {
                local("系统提交差值", "Commit gap")
            } else {
                local("物理内存差值", "Physical memory gap")
            },
            16.,
            t.text,
        );
        value(ui, end, y + 25., amount(gap), 17., c);
        label(
            ui,
            x,
            y + 52.,
            format!(
                "{} {}    ·    {} {}",
                local("分项合计", "Measured"),
                amount(gap - rest),
                local("未归属", "Unattributed"),
                amount(rest)
            ),
            12.,
            t.text_dim,
        );
        if let Some(old) = base {
            let d = gap - old.gap(self.commit);
            value(
                ui,
                end,
                y + 52.,
                signed(d),
                12.,
                if d > 0 {
                    warning(t)
                } else if d < 0 {
                    accent(t)
                } else {
                    t.text_dim
                },
            );
        }
        let table = Table::new(
            r,
            Id::new(("gap-table", self.commit)),
            base.is_some(),
            gap,
            c,
        );
        let reset = table.header(
            ui,
            &mut self.parts_sort,
            local("分项", "Component"),
            local("占差值", "Share"),
            t,
        );
        self.parts_sort.apply(&mut rows);
        let h = (table.area.height() / rows.len() as f32).clamp(27., 51.);
        table.list(ui, rows.len(), h, reset, |ui, i, area| {
            let row = &rows[i];
            let part = row.item;
            let source = part.source();
            let inspect_pages = !self.commit && part == Part::Remaining;
            let selected = source == Some(self.source);
            let sense = if source.is_some() || inspect_pages {
                Sense::click()
            } else {
                Sense::hover()
            };
            let hit = ui.interact(area, table.id.with(part), sense);
            if inspect_pages {
                if hit.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                if hit.clicked() {
                    self.show_pages = true;
                }
            }
            if let Some(src) = source {
                if hit.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                if hit.clicked() {
                    self.source = src;
                    self.grouped_by_tag = true;
                }
            }
            let other = part == Part::Remaining;
            if selected || hit.hovered() || hit.has_focus() || other {
                ui.painter().rect_filled(
                    area,
                    cr(7.),
                    if selected {
                        with_alpha(c, 0.115)
                    } else if other {
                        with_alpha(t.text_dim, 0.08)
                    } else {
                        t.surface_hi
                    },
                );
            }
            let mid = area.center().y;
            if selected {
                ui.painter()
                    .rect_filled(rect(area.left(), mid - 9., 3., 18.), cr(2.), c);
            }
            let max = table.share - x - if source.is_some() { 82. } else { 68. };
            let name = widgets::truncate(ui.painter(), part.name(), &bold(12.5), max);
            title(
                ui,
                x,
                mid,
                name,
                12.5,
                if selected {
                    c
                } else if other && (rest < 0 || missing > 0) {
                    warning(t)
                } else {
                    t.text
                },
            );
            if source.is_some() || inspect_pages {
                widgets::draw_icon(
                    ui.painter(),
                    Icon::Forward,
                    Rect::from_center_size(pos2(table.share - 72., mid), vec2(12., 12.)),
                    c,
                );
            }
            table.numbers(ui, row, mid, t);
            hit.on_hover_ui(|ui| {
                ui.set_max_width(300.);
                ui.strong(part.name());
                ui.label(part.help());
                if inspect_pages {
                    ui.label(local(
                        "点击按物理页复核文件映射、页表和驱动锁定页等。",
                        "Click to inspect physical page use by category.",
                    ));
                }
                if other && missing > 0 {
                    ui.label(format!(
                        "{} {}",
                        local("未读取的分项数", "Unavailable counters"),
                        missing
                    ));
                }
                if base.is_some() && row.delta.is_none() {
                    ui.label(local(
                        "前后读数不完整，无法比较。",
                        "Readings are incomplete or coverage changed.",
                    ));
                }
            });
        });
    }

    fn tag_table(&mut self, ui: &mut Ui, r: Rect, t: &Theme, now: &Usage, base: Option<&Usage>) {
        if let Some(error) = &now.tags.error {
            let response = ui.interact(
                r.shrink2(vec2(20., 65.)),
                Id::new("tag-error"),
                Sense::hover(),
            );
            ui.painter().text(
                r.center(),
                egui::Align2::CENTER_CENTER,
                local(
                    "内核池标签不可用，悬停查看原因",
                    "Pool tags unavailable · hover for details",
                ),
                bold(13.),
                warning(t),
            );
            response.on_hover_text(error);
            return;
        }
        let paged = self.source == Source::Paged;
        let total = now.total(self.source, self.commit);
        let mut rows = now.tags.rows(paged, base.map(|b| &b.tags));
        let measured = rows.iter().filter_map(|r| r.current).sum::<i64>();
        let text = format!(
            "{} {}   ·   {} {}   ·   {} {}",
            local("全池", "Pool"),
            amount(total),
            local("标签合计", "Tagged"),
            amount(measured),
            local("未归属", "Other"),
            amount(total - measured)
        );
        label(ui, r.left() + 17., r.top() + 52., text, 12., t.text_dim);
        ui.interact(rect(r.left()+14.,r.top()+40.,r.width()-28.,22.),Id::new("pool-overview"),Sense::hover())
            .on_hover_text(local("每个标签代表一类内核分配，可由多个组件使用。标签与进程记账会重叠。分页池按总量统计，不能逐标签推算驻留量。","Tags describe allocations, not exclusive owners. Process charges overlap these totals. Paged pool figures include nonresident memory."));
        let c = if self.commit { violet(t) } else { accent(t) };
        let table = Table::new(
            r,
            Id::new(("pool-tags-table", paged)),
            base.is_some(),
            total,
            c,
        );
        let reset = table.header(
            ui,
            &mut self.apps_sort,
            local("标签 / 用途", "Tag / purpose"),
            local("占全池", "Of pool"),
            t,
        );
        self.apps_sort.apply(&mut rows);
        let h = if r.height() < 380. { 36. } else { 44. };
        table.list(ui, rows.len(), h, reset, |ui, i, area| {
            let row = &rows[i];
            let mid = area.center().y;
            let hover = ui.interact(area, table.id.with(row.item), Sense::hover());
            if hover.hovered() {
                ui.painter().rect_filled(area, cr(6.), t.surface_hi);
            }
            let x = area.left() + 10.;
            let caption = tags::caption(&row.item);
            let code = tags::code(row.item);
            title(
                ui,
                x,
                mid - 7.,
                widgets::truncate(ui.painter(), caption, &bold(12.5), table.share - x - 68.),
                12.5,
                t.text,
            );
            label(ui, x, mid + 9., &code, 11., t.text_dim);
            table.numbers(ui, row, mid, t);
            hover.on_hover_ui(|ui| {
                ui.set_max_width(330.);
                ui.strong(format!("{code}   ·   {caption}"));
                if let Some(s) = tags::dictionary().get(&row.item) {
                    ui.label(s);
                }
                ui.label(local(
                    "标签反映分配用途，可能由多个程序或驱动共用。",
                    "An allocation tag may be shared by several drivers or applications.",
                ));
            });
        });
    }

    fn applications(
        &mut self,
        ui: &mut Ui,
        r: Rect,
        t: &Theme,
        now: &Usage,
        base: Option<&Usage>,
        redacted: bool,
    ) {
        let x = r.left() + 17.;
        let y = r.top();
        let end = r.right() - 18.;
        let c = if self.commit { violet(t) } else { accent(t) };
        ui.painter().rect_filled(r, cr(14.), t.surface);
        for (i, tag) in [true, false].into_iter().enumerate() {
            let a = rect(x + i as f32 * 67., y + 10., 65., 29.);
            if super::button(
                ui,
                a,
                if tag { "pool-tags" } else { "pool-apps" },
                if tag {
                    local("池标签", "Tags")
                } else {
                    local("按应用", "Apps")
                },
                self.grouped_by_tag == tag,
                t,
            )
            .clicked()
            {
                self.grouped_by_tag = tag;
                if tag && self.source == Source::Private {
                    self.source = if self.commit {
                        Source::Paged
                    } else {
                        Source::Nonpaged
                    };
                }
            }
        }
        let tabs: &[Source] = &[Source::Private, Source::Paged, Source::Nonpaged];
        let width = ((end - x - 141.) / tabs.len() as f32).min(102.);
        for (i, &source) in tabs.iter().enumerate() {
            let text = match source {
                Source::Private if self.commit => local("私有提交", "Private"),
                Source::Private => local("私有驻留", "Private WS"),
                Source::Paged => local("分页池总量", "Paged"),
                Source::Nonpaged => local("非分页池", "Nonpaged"),
            };
            let a = rect(
                end - (tabs.len() - i) as f32 * width,
                y + 11.,
                width - 2.,
                28.,
            );
            let hit = ui
                .interact(a, Id::new(("pool-tab", source)), Sense::click())
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            if hit.clicked() {
                self.source = source;
                if source == Source::Private {
                    self.grouped_by_tag = false;
                }
            }
            let on = self.source == source;
            if on || hit.hovered() || hit.has_focus() {
                ui.painter().rect_filled(
                    a,
                    cr(7.),
                    if on {
                        with_alpha(c, 0.14)
                    } else {
                        t.surface_hi
                    },
                );
            }
            ui.painter().text(
                a.center(),
                egui::Align2::CENTER_CENTER,
                text,
                bold(12.),
                if on { c } else { t.text_dim },
            );
        }
        if self.grouped_by_tag {
            self.tag_table(ui, r, t, now, base);
            return;
        }
        if redacted {
            ui.painter().text(
                r.center(),
                egui::Align2::CENTER_CENTER,
                local(
                    "已隐藏进程名，无法按应用分组",
                    "App grouping requires process names",
                ),
                bold(13.),
                t.text_dim,
            );
            return;
        }
        let total = now.total(self.source, self.commit);
        let mut rows = now.applications(self.source, self.commit, base);
        let assigned = rows.iter().filter_map(|r| r.current).sum::<i64>();
        let system = if self.commit {
            now.sys.commit_used_bytes
        } else {
            now.sys.physical_used()
        } as i64;
        let private = self.source == Source::Private;
        let summary = if private {
            format!(
                "{} {}    ·    {} {}",
                local("私有合计", "Private"),
                amount(total),
                local("占整机已用", "Of system usage"),
                percent(total, system)
            )
        } else {
            format!(
                "{} {}    ·    {} {}",
                local("已归属", "Charged"),
                amount(assigned),
                local("未归属", "Unattributed"),
                amount(total - assigned)
            )
        };
        label(ui, x, y + 52., summary, 12., t.text_dim);
        ui.interact(rect(x,y+41.,end-x,22.),Id::new("app-totals"),Sense::hover()).on_hover_text(
            if private { local("同名进程合并，占比以本项全部进程的私有用量为分母。","Grouped by executable name. Shares use all private usage as the denominator.") }
            else { local("同名进程合并，占比以整个池为分母。Windows 没有记到进程的部分保留为未归属。","Grouped by executable name. Shares use the entire pool, including allocations not charged to a process.") });
        let table = Table::new(
            r,
            Id::new(("apps", self.commit, self.source)),
            base.is_some(),
            total,
            c,
        );
        let reset = table.header(
            ui,
            &mut self.apps_sort,
            local("程序名 / 进程数", "App / count"),
            if private {
                local("占私有", "Share")
            } else {
                local("占全池", "Of pool")
            },
            t,
        );
        if rows.is_empty() {
            ui.painter().text(
                r.center(),
                egui::Align2::CENTER_CENTER,
                local("没有可归属的应用用量", "No application charges"),
                bold(13.),
                t.text_dim,
            );
            return;
        }
        self.apps_sort.apply(&mut rows);
        let h = if r.height() < 380. { 32. } else { 39. };
        table.list(ui, rows.len(), h, reset, |ui, i, area| {
            let row = &rows[i];
            let app = &row.item;
            let mid = area.center().y;
            let hover = ui.interact(area, table.id.with(app.name), Sense::hover());
            if hover.hovered() {
                ui.painter().rect_filled(area, cr(7.), t.surface_hi);
            }
            let note = if app.new {
                local("新增", "New").to_string()
            } else if app.count == 0 {
                local("退出", "Gone").to_string()
            } else {
                format!("×{}", app.count)
            };
            let label_end = table.share - 69.;
            let name = widgets::truncate(ui.painter(), app.name, &bold(12.5), label_end - x - 42.);
            title(ui, x, mid, name, 12.5, t.text);
            value(
                ui,
                label_end,
                mid,
                note,
                11.,
                if app.new { violet(t) } else { t.text_dim },
            );
            table.numbers(ui, row, mid, t);
            hover.on_hover_ui(|ui| {
                ui.strong(app.name);
                ui.label(format!(
                    "{} {}",
                    app.count,
                    local("个同名进程", "processes with this name")
                ));
                if let Some(n) = row.current {
                    ui.label(format!(
                        "{} / {}   ·   {}",
                        amount(n),
                        amount(total),
                        percent(n, total)
                    ));
                    if private {
                        ui.label(format!(
                            "{} {}",
                            local("占整机已用", "Of system usage"),
                            percent(n, system)
                        ));
                    }
                }
            });
        });
    }
}
