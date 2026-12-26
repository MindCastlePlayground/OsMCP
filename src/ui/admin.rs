//! Windows can only issue an elevated token to a new process. Reopen the
//! current view in the same window bounds, and only close on successful launch.
use super::{
    app::{App, Screen},
    memory::local,
    widgets::{self, BtnStyle, Icon},
};
use eframe::egui::{self, Id, Rect, Ui};
use std::{io, os::windows::ffi::OsStrExt, path::Path};
use windows_sys::Win32::{
    Foundation::{CloseHandle, ERROR_CANCELLED},
    Security::{GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY},
    System::Threading::{GetCurrentProcess, OpenProcessToken},
    UI::{
        Shell::{ShellExecuteExW, SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW},
        WindowsAndMessaging::SW_SHOWNORMAL,
    },
};

pub struct Admin {
    pub elevated: bool,
    #[cfg(all(test, feature = "visual-tests"))]
    pub simulated: Option<TestLaunch>,
}
#[cfg(all(test, feature = "visual-tests"))]
#[derive(Debug, Default)]
pub struct TestLaunch {
    pub requests: Vec<String>,
    pub cancel: bool,
}

pub(crate) fn elevated() -> io::Result<bool> {
    let mut token = std::ptr::null_mut();
    let mut result = TOKEN_ELEVATION::default();
    let mut len = 0;
    // SAFETY: our own process token, with a correctly sized output buffer.
    unsafe {
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return Err(io::Error::last_os_error());
        }
        let ok = GetTokenInformation(
            token,
            TokenElevation,
            (&mut result as *mut TOKEN_ELEVATION).cast(),
            std::mem::size_of_val(&result) as u32,
            &mut len,
        );
        let err = io::Error::last_os_error();
        CloseHandle(token);
        if ok == 0 {
            return Err(err);
        }
    }
    Ok(result.TokenIsElevated != 0)
}

const ROUTES: [&str; 5] = [
    "--memory",
    "--memory-pages",
    "--memory-physical",
    "--memory-commit",
    "--performance",
];

pub fn route(args: &[String]) -> &'static str {
    ROUTES
        .into_iter()
        .find(|flag| args.iter().any(|v| v == flag))
        .unwrap_or("")
}

fn parameters(view: &str, redacted: bool, bounds: Option<String>, folder: Option<&Path>) -> String {
    let mut args = String::from("--admin-relaunch");
    if ROUTES.contains(&view) {
        args.push(' ');
        args.push_str(view);
    }
    if redacted {
        args.push_str(" --redact");
    }
    if let Some(bounds) = bounds {
        args.push_str(&bounds);
    }
    if let Some(folder) = folder {
        // The caller has already resolved and validated a local directory.
        let name = folder.as_os_str().to_string_lossy();
        args.push_str(" \"");
        args.push_str(&name);
        for _ in name.chars().rev().take_while(|c| *c == '\\') {
            args.push('\\');
        }
        args.push('"');
    }
    args
}

fn launch(args: &str) -> io::Result<()> {
    use windows_sys::Win32::System::Com::{
        CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE,
    };
    let exe: Vec<_> = std::env::current_exe()?
        .as_os_str()
        .encode_wide()
        .chain([0])
        .collect();
    let params: Vec<_> = args.encode_utf16().chain([0]).collect();
    let mut request = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_FLAG_NO_UI | SEE_MASK_NOASYNC,
        lpVerb: windows_sys::core::w!("runas"),
        lpFile: exe.as_ptr(),
        lpParameters: params.as_ptr(),
        nShow: SW_SHOWNORMAL,
        ..Default::default()
    };
    // SAFETY: shell gets only our own absolute executable and the generated
    // argument list. All UTF-16 buffers live until the synchronous call returns.
    unsafe {
        let initialized = CoInitializeEx(
            std::ptr::null(),
            (COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) as u32,
        );
        let result = if ShellExecuteExW(&mut request) == 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        };
        if initialized >= 0 {
            CoUninitialize();
        }
        result
    }
}

fn should_request(enabled: bool, already_admin: bool, retry: bool) -> bool {
    enabled && !already_admin && !retry
}

pub fn startup(args: &[String], folder: Option<&Path>) -> io::Result<bool> {
    let enabled = crate::settings::Settings::load().start_as_admin;
    if !enabled || crate::scan::demo::enabled() {
        return Ok(false);
    }
    if should_request(
        enabled,
        elevated()?,
        args.iter().any(|a| a == "--admin-relaunch"),
    ) {
        launch(&parameters(
            route(args),
            args.iter().any(|v| v == "--redact"),
            None,
            folder,
        ))?;
        return Ok(true);
    }
    Ok(false)
}

pub fn placement(args: &[String]) -> Option<(egui::Pos2, egui::Vec2, bool)> {
    let encoded = args.iter().find_map(|a| a.strip_prefix("--window="))?;
    let values = encoded
        .split(',')
        .map(str::parse::<i32>)
        .collect::<Result<Vec<_>, _>>()
        .ok()?;
    let [x, y, w, h, max] = *values.as_slice() else {
        return None;
    };
    if !(860..=32768).contains(&w) || !(560..=32768).contains(&h) {
        return None;
    }
    Some((
        egui::pos2(x as f32, y as f32),
        egui::vec2(w as f32, h as f32),
        max == 1,
    ))
}

impl Admin {
    pub fn new() -> Self {
        #[cfg(all(test, feature = "visual-tests"))]
        if crate::visual::running() {
            return Self {
                elevated: false,
                simulated: Some(TestLaunch::default()),
            };
        }
        Self {
            elevated: elevated().unwrap_or(false),
            #[cfg(all(test, feature = "visual-tests"))]
            simulated: None,
        }
    }
}

impl App {
    pub fn elevation_error(&mut self, e: io::Error) {
        let msg = if e.raw_os_error() == Some(ERROR_CANCELLED as i32) {
            local(
                "已取消提权，继续使用普通权限",
                "Elevation cancelled. Continuing with standard access.",
            )
            .to_owned()
        } else {
            format!(
                "{} · {e}",
                local("无法以管理员身份启动", "Could not start as administrator")
            )
        };
        self.toasts.push(msg, self.theme.warn);
    }

    pub(super) fn admin_button(&mut self, ui: &mut Ui, rect: Rect) {
        if self.admin.elevated {
            return;
        }
        let response = widgets::button(
            ui,
            rect,
            Id::new("admin-elevate"),
            local("管理员模式", "Elevate"),
            Some(Icon::Shield),
            BtnStyle::Subtle,
            &self.theme,
        );
        if !response
            .on_hover_text(local(
                "请求 Windows 授权，在当前页面重新启动。未保存的基线和历史曲线会清空。",
                "Reopen this page as administrator. Temporary baselines and charts will reset.",
            ))
            .clicked()
        {
            return;
        }
        if self.sessions.iter().any(|s| s.delete.is_some()) {
            self.toasts.push(
                local(
                    "文件操作完成后再切换权限",
                    "Wait for file operations to finish.",
                )
                .into(),
                self.theme.warn,
            );
            return;
        }
        let view = match self.screen {
            Screen::Memory => self.memory.as_ref().map_or("--memory", |v| v.route()),
            Screen::Performance => "--performance",
            _ => "",
        };
        let bounds = ui.input(|i| {
            let v = i.viewport();
            let pos = v.outer_rect?.min;
            let size = v.inner_rect?.size();
            Some(format!(
                " --window={:.0},{:.0},{:.0},{:.0},{}",
                pos.x,
                pos.y,
                size.x,
                size.y,
                u8::from(v.maximized.unwrap_or(false))
            ))
        });
        let args = parameters(
            view,
            std::env::args_os().any(|v| v == "--redact"),
            bounds,
            None,
        );
        #[cfg(all(test, feature = "visual-tests"))]
        if let Some(test) = self.admin.simulated.as_mut() {
            test.requests.push(args);
            if test.cancel {
                self.elevation_error(io::Error::from_raw_os_error(ERROR_CANCELLED as i32));
            } else {
                self.admin.elevated = true;
            }
            return;
        }
        match launch(&args) {
            Ok(()) => ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close),
            Err(e) => self.elevation_error(e),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_ask_once_and_only_when_enabled() {
        for enabled in [false, true] {
            for elevated in [false, true] {
                for retry in [false, true] {
                    assert_eq!(
                        should_request(enabled, elevated, retry),
                        (enabled, elevated, retry) == (true, false, false)
                    );
                }
            }
        }
        let mut settings: crate::settings::Settings = serde_json::from_str("{}").unwrap();
        assert!(!settings.start_as_admin);
        settings.start_as_admin = true;
        assert!(
            serde_json::from_str::<crate::settings::Settings>(
                &serde_json::to_string(&settings).unwrap()
            )
            .unwrap()
            .start_as_admin
        );
    }
    #[test]
    fn preserves_view_and_safe_folder_arguments() {
        let args = parameters("--memory-pages", true, None, Some(Path::new("D:\\")));
        assert_eq!(args, "--admin-relaunch --memory-pages --redact \"D:\\\\\"");
        assert_eq!(parameters("--agent", false, None, None), "--admin-relaunch");
        assert_eq!(
            route(&["--admin-relaunch".into(), "--performance".into()]),
            "--performance"
        );
        assert_eq!(
            placement(&["--window=-300,21,900,650,1".into()]),
            Some((egui::pos2(-300., 21.), egui::vec2(900., 650.), true))
        );
    }
}
