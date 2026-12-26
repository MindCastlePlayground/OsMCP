//! Resolve only the selected process. Never attach image paths to stored snapshots.
use super::{
    background, deep, egui, font, label, local, poll, pos2, rect, widgets, BtnStyle, Icon, Id,
    Identity, Instant, Pending, Sense, Theme, Ui,
};
use std::{
    os::windows::ffi::OsStrExt,
    path::{Path, PathBuf},
    ptr::{null, null_mut},
    time::Duration,
};
use windows_sys::Win32::{
    System::Com::{CoInitializeEx, CoTaskMemFree, CoUninitialize, COINIT_APARTMENTTHREADED},
    UI::Shell::{SHOpenFolderAndSelectItems, SHParseDisplayName},
};

#[derive(Clone, Copy)]
enum Action {
    Read,
    Copy,
    Reveal,
}

#[derive(Default)]
pub(super) struct Location {
    key: Option<Identity>,
    pending: Pending<(PathBuf, Action)>,
    result: Option<Result<PathBuf, String>>,
    opening: Pending<()>,
    open_error: Option<String>,
    copied_until: Option<Instant>,
}

fn message(err: deep::ImagePathError) -> String {
    use deep::ImagePathError::*;
    match err {
        AccessDenied => local("无权读取程序位置", "Access to the image path was denied."),
        Exited => local("进程已退出", "Process exited."),
        Changed => local("PID 已分配给其他进程", "This PID has been reused."),
        MissingIdentity => local("缺少进程创建时间", "Creation time unavailable."),
        System(code) => {
            return format!(
                "{} (Windows {code})",
                local("路径不可用", "Path unavailable")
            )
        }
    }
    .into()
}

// A single fully qualified item with cidl=0 selects the file in its parent.
// No shell command line is constructed and the target is never executed.
fn reveal(path: &Path) -> Result<(), String> {
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let failed = |hr: i32| {
        format!(
            "{} (0x{hr:08X})",
            local("无法打开文件位置", "Cannot show file in Explorer")
        )
    };
    // SAFETY: the worker owns this COM initialization and the terminated UTF-16
    // buffer. The Shell PIDL is freed after selection, before releasing COM.
    unsafe {
        let hr = CoInitializeEx(null(), COINIT_APARTMENTTHREADED as u32);
        if hr < 0 {
            return Err(failed(hr));
        }
        let mut item = null_mut();
        let mut hr = SHParseDisplayName(wide.as_ptr(), null_mut(), &mut item, 0, null_mut());
        if hr >= 0 && !item.is_null() {
            hr = SHOpenFolderAndSelectItems(item, 0, null(), 0);
        }
        if !item.is_null() {
            CoTaskMemFree(item.cast());
        }
        CoUninitialize();
        if hr < 0 || item.is_null() {
            return Err(failed(hr));
        }
    }
    Ok(())
}

impl Location {
    pub(super) fn scripts(&self) -> u32 {
        self.result
            .as_ref()
            .and_then(|r| r.as_ref().ok())
            .map_or(0, |p| crate::i18n::scripts_of(&p.to_string_lossy()))
    }

    fn request(&mut self, ui: &Ui, key: Identity, action: Action) {
        #[cfg(all(test, feature = "visual-tests"))]
        if crate::visual::running() {
            assert!(matches!(action, Action::Read), "no shell actions in visual tests");
            self.result = Some(Ok(PathBuf::from(r"C:\Demo").join(super::fixture::image_name(key))));
            return;
        }
        self.open_error = None;
        self.copied_until = None;
        self.pending = background(ui, move || {
            deep::image_path(key.0, key.1)
                .map(|path| (path, action))
                .map_err(message)
        });
    }

    pub(super) fn select(&mut self, ui: &Ui, key: Option<Identity>) {
        if self.key != key {
            // Dropping the receiver prevents late results from acting on another selection.
            *self = Self {
                key,
                ..Self::default()
            };
            if let Some(key) = key {
                self.request(ui, key, Action::Read);
            }
        }
        if let Some(result) = poll(&mut self.pending) {
            self.result = Some(result.map(|(path, action)| {
                match action {
                    Action::Read => {}
                    Action::Copy => {
                        if let Some(text) = path.to_str() {
                            ui.ctx().copy_text(text.to_owned());
                            let feedback = Duration::from_millis(1600);
                            self.copied_until = Some(Instant::now() + feedback);
                            ui.ctx().request_repaint_after(feedback);
                        } else {
                            self.open_error = Some(
                                local(
                                    "路径含无效字符，无法完整复制",
                                    "The path cannot be copied losslessly.",
                                )
                                .into(),
                            );
                        }
                    }
                    Action::Reveal => {
                        let target = path.clone();
                        self.opening = background(ui, move || reveal(&target));
                    }
                }
                path
            }));
        }
        if let Some(result) = poll(&mut self.opening) {
            self.open_error = result.err();
        }
    }

    pub(super) fn show(&mut self, ui: &mut Ui, area: egui::Rect, t: &Theme) -> f32 {
        let Some(key) = self.key else {
            return area.top();
        };
        let x = area.left();
        let end = area.right();
        let mut y = area.top();
        let id = Id::new(("mem-location", key));
        let enabled = self.pending.is_none() && self.opening.is_none();
        let mut action = None;
        match &self.result {
            Some(Ok(path)) => {
                let copied = self
                    .copied_until
                    .is_some_and(|until| Instant::now() < until);
                let full = path.to_string_lossy();
                let mut job = egui::text::LayoutJob::simple(
                    full.to_string(),
                    font(12.5),
                    t.text,
                    area.width(),
                );
                job.wrap.max_rows = 3;
                job.wrap.break_anywhere = true;
                let text = ui.painter().layout_job(job);
                let h = text.size().y;
                ui.painter().galley(pos2(x, y), text, t.text);
                ui.interact(rect(x, y, area.width(), h), id.with("path"), Sense::hover())
                    .on_hover_ui(|ui| {
                        ui.set_max_width(480.);
                        ui.strong(local("可执行文件路径", "Executable path"));
                        ui.add(egui::Label::new(full.as_ref()).wrap());
                    });
                y += h + 7.;
                let w = (area.width() - 8.) * 0.5;
                if widgets::button_ex(
                    ui,
                    rect(x, y, w, 27.),
                    id.with("open"),
                    local("打开位置", "Show file"),
                    Some(Icon::Folder),
                    BtnStyle::Subtle,
                    t,
                    enabled,
                )
                .on_hover_text(local(
                    "在文件资源管理器中选中此程序",
                    "Select the executable in File Explorer.",
                ))
                .clicked()
                {
                    action = Some(Action::Reveal);
                }
                if widgets::button_ex(
                    ui,
                    rect(end - w, y, w, 27.),
                    id.with("copy"),
                    if copied {
                        local("已复制", "Copied")
                    } else {
                        local("复制路径", "Copy path")
                    },
                    Some(if copied { Icon::Check } else { Icon::Copies }),
                    BtnStyle::Subtle,
                    t,
                    enabled,
                )
                .on_hover_text(local(
                    "复制此进程的完整可执行文件路径",
                    "Copy the full executable path.",
                ))
                .clicked()
                {
                    action = Some(Action::Copy);
                }
                y += 27.;
                if let Some(error) = &self.open_error {
                    let msg = ui
                        .painter()
                        .layout(error.clone(), font(12.), t.warn, area.width());
                    y += 5.;
                    let h = msg.size().y;
                    ui.painter().galley(pos2(x, y), msg, t.warn);
                    y += h;
                }
            }
            Some(Err(error)) => {
                let msg =
                    ui.painter()
                        .layout(error.clone(), font(12.), t.text_dim, area.width() - 32.);
                let height = msg.size().y.max(24.);
                ui.painter()
                    .galley(pos2(x, y + (height - msg.size().y) / 2.), msg, t.text_dim);
                if widgets::icon_button(
                    ui,
                    rect(end - 24., y, 24., 24.),
                    id.with("retry"),
                    Icon::Refresh,
                    t,
                    enabled,
                )
                .on_hover_text(local("重新查询程序位置", "Retry executable path lookup."))
                .clicked()
                {
                    self.result = None;
                    action = Some(Action::Read);
                }
                y += height;
            }
            None => {
                label(
                    ui,
                    x,
                    y + 10.,
                    local("正在查询程序位置…", "Looking up executable…"),
                    12.,
                    t.text_dim,
                );
                y += 20.;
            }
        }
        if let Some(action) = action {
            // A frozen snapshot can outlive the process. Recheck before copying or opening.
            self.request(ui, key, action);
        }
        y + 11.
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Event, OutputCommand, PointerButton, RawInput};

    // Exercise the real widgets without writing to the system clipboard.
    fn click(button: &str, stale: bool) -> (Location, Vec<String>) {
        let snapshot = osmcp_memory::Snapshot::capture(false).unwrap();
        let mut key = snapshot
            .rows
            .iter()
            .find(|p| p.pid == std::process::id())
            .unwrap()
            .key();
        let path = std::env::current_exe().unwrap();
        let mut loc = Location::default();
        if stale {
            key.1 -= 1;
            loc.key = Some(key);
            loc.result = Some(Ok(path.clone()));
        }
        let ctx = egui::Context::default();
        crate::ui::app::install_fonts(&ctx, "en", false);
        let theme = crate::ui::theme::by_name("Hazelnut");
        let mut copied = Vec::new();
        let mut frame = |loc: &mut Location, events| {
            let out = ctx.run_ui(
                RawInput {
                    events,
                    ..Default::default()
                },
                |ui| {
                    loc.select(ui, Some(key));
                    loc.show(ui, rect(20., 20., 270., 0.), &theme);
                },
            );
            for cmd in out.platform_output.commands {
                if let OutputCommand::CopyText(text) = cmd {
                    copied.push(text);
                }
            }
        };
        let start = Instant::now();
        let wait = || {
            assert!(
                start.elapsed() < Duration::from_secs(10),
                "location request timed out"
            );
            std::thread::sleep(Duration::from_millis(5));
        };
        frame(&mut loc, vec![]);
        while loc.pending.is_some() {
            wait();
            frame(&mut loc, vec![]);
        }
        assert_eq!(loc.result, Some(Ok(path)));
        let id = Id::new(("mem-location", key)).with(button);
        let pos = ctx.read_response(id).unwrap().rect.center();
        frame(&mut loc, vec![Event::PointerMoved(pos)]);
        for pressed in [true, false] {
            frame(
                &mut loc,
                vec![Event::PointerButton {
                    pos,
                    pressed,
                    button: PointerButton::Primary,
                    modifiers: Default::default(),
                }],
            );
        }
        assert!(
            loc.pending.is_some(),
            "click must trigger a new identity check"
        );
        while loc.pending.is_some() || loc.opening.is_some() {
            wait();
            frame(&mut loc, vec![]);
        }
        (loc, copied)
    }

    #[test]
    fn copy_checks_process_and_preserves_full_path() {
        let (loc, copied) = click("copy", false);
        assert!(loc.copied_until.is_some());
        assert_eq!(copied, [std::env::current_exe().unwrap().to_str().unwrap()]);
        let (loc, copied) = click("copy", true);
        assert!(copied.is_empty());
        assert_eq!(
            loc.result,
            Some(Err(message(deep::ImagePathError::Changed)))
        );
    }

    #[test]
    fn selection_change_discards_a_pending_copy() {
        let (tx, rx) = std::sync::mpsc::channel();
        let mut loc = Location {
            key: Some((12, 1)),
            pending: Some(rx),
            ..Default::default()
        };
        tx.send(Ok(("old.exe".into(), Action::Copy))).unwrap();
        let out = egui::Context::default().run_ui(RawInput::default(), |ui| loc.select(ui, None));
        assert!(loc.result.is_none() && loc.pending.is_none());
        assert!(!out
            .platform_output
            .commands
            .iter()
            .any(|c| matches!(c, OutputCommand::CopyText(_))));
    }

    #[test]
    #[ignore = "opens File Explorer and selects the running test executable"]
    fn reveal_selected_executable() {
        let (loc, copied) = click("open", false);
        assert!(copied.is_empty());
        assert_eq!(loc.result, Some(Ok(std::env::current_exe().unwrap())));
        assert_eq!(loc.open_error, None);
    }
}
