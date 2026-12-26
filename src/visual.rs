//! Offscreen desktop scenarios. Run with scripts/visual-test.ps1.
use crate::{
    i18n,
    settings::Settings,
    ui::{
        app::{App, Modal, Screen},
        theme,
    },
};
use eframe::egui::{self, Id, Key};
use egui_kittest::{try_image_snapshot_options, Harness, SnapshotOptions, SnapshotResults};
use std::{cell::Cell, env, fs, path::PathBuf, time::Duration};

// Scope the demo data to this UI thread, even when other Rust tests run in parallel.
thread_local! { static RUNNING: Cell<bool> = const { Cell::new(false) }; }

pub(crate) fn running() -> bool {
    RUNNING.get()
}

type Desktop = Harness<'static, App>;

fn click(h: &mut Desktop, id: Id) {
    let response = h
        .ctx
        .read_response(id)
        .unwrap_or_else(|| panic!("missing widget {id:?}"));
    let target = response.interact_rect.intersect(h.ctx.content_rect());
    assert!(
        target.is_positive() && response.enabled(),
        "widget {id:?} is clipped or disabled"
    );
    let pos = target.center();
    h.hover_at(pos);
    h.drag_at(pos);
    h.drop_at(pos);
    h.step();
}

fn setting(key: &str, default: &str) -> String {
    env::var(format!("OSMCP_VISUAL_{key}")).unwrap_or_else(|_| default.into())
}

const SCENES: &[&str] = &[
    "home",
    "settings",
    "dupes",
    "sunburst",
    "treemap",
    #[cfg(windows)]
    "memory",
    #[cfg(windows)]
    "memory-detail",
    #[cfg(windows)]
    "memory-filter",
    #[cfg(windows)]
    "memory-empty",
    #[cfg(windows)]
    "memory-error",
    #[cfg(windows)]
    "admin-settings",
    #[cfg(windows)]
    "admin-cancel",
    #[cfg(windows)]
    "admin-elevated",
    #[cfg(windows)]
    "performance",
    #[cfg(windows)]
    "performance-adapter",
    #[cfg(windows)]
    "performance-loading",
    #[cfg(windows)]
    "performance-empty",
    #[cfg(windows)]
    "performance-error",
    #[cfg(windows)]
    "performance-frozen",
];

struct Screenshots {
    scenes: Vec<String>,
    output: PathBuf,
    baseline: Option<SnapshotOptions>,
    results: SnapshotResults,
    pixels: (u32, u32),
}

impl Screenshots {
    fn wants(&self, name: &str) -> bool {
        self.scenes.iter().any(|s| s == name)
    }

    fn save(&mut self, h: &mut Desktop, name: &str) {
        if !self.wants(name) {
            return;
        }
        let image = h.render().unwrap_or_else(|e| panic!("render {name}: {e}"));
        assert_eq!(image.dimensions(), self.pixels, "{name} dimensions");
        assert!(
            image.pixels().any(|p| p != image.get_pixel(0, 0)),
            "blank {name}"
        );
        let path = self.output.join(format!("{name}.png"));
        image
            .save(&path)
            .unwrap_or_else(|e| panic!("write {}: {e}", path.display()));
        println!("{}", path.display());
        if let Some(options) = &self.baseline {
            self.results
                .add(try_image_snapshot_options(&image, name, options));
        }
    }
}

#[test]
#[ignore = "offscreen snapshots, run scripts/visual-test.ps1"]
fn screens() {
    let language = setting("LANGUAGE", "zh");
    let theme = setting("THEME", "Hazelnut");
    assert_eq!(i18n::lang(&language).code, language, "unknown language");
    assert_eq!(theme::by_name(&theme).name, theme, "unknown theme");
    let size = setting("SIZE", "1180x760");
    let (width, height) = size.split_once('x').expect("expected WIDTHxHEIGHT");
    let (width, height) = (
        width.parse::<u32>().unwrap(),
        height.parse::<u32>().unwrap(),
    );
    let scale = setting("SCALE", "1").parse::<f32>().expect("invalid scale");
    let logical = egui::vec2(width as f32, height as f32);
    let physical = logical * scale;
    assert!(
        logical.x >= 860. && logical.y >= 560.,
        "minimum desktop size is 860x560"
    );
    assert!(
        scale > 0. && physical.max_elem() <= 8192.,
        "invalid scale or image too large"
    );
    let requested = setting("SCENE", "all");
    let scenes: Vec<String> = if requested == "all" {
        SCENES.iter().map(|s| s.to_string()).collect()
    } else {
        requested
            .split(',')
            .map(|s| {
                let s = s.trim();
                assert!(
                    SCENES.contains(&s)
                        || (cfg!(windows) && matches!(s, "performance-live" | "admin-native")),
                    "unknown scene {s:?}, expected one of {SCENES:?}"
                );
                s.to_owned()
            })
            .collect()
    };
    let variant = format!(
        "{}-{language}-{theme}-{width}x{height}@{scale}x",
        env::consts::OS
    );
    assert!(
        !scenes
            .iter()
            .any(|s| matches!(s.as_str(), "performance-live" | "admin-native"))
            || setting("MODE", "capture") == "capture",
        "Live machine readings cannot be used as image baselines"
    );
    let root = PathBuf::from("target/visual-tests");
    let output = root.join("current").join(&variant);
    let options = SnapshotOptions::new().output_path(root.join("baseline").join(&variant));
    let baseline = match setting("MODE", "capture").as_str() {
        "capture" => None,
        "check" => {
            assert_eq!(env::var("UPDATE_SNAPSHOTS").as_deref().unwrap_or("0"), "0");
            Some(options)
        }
        "update" => {
            assert_eq!(env::var("UPDATE_SNAPSHOTS").as_deref(), Ok("force"));
            Some(options)
        }
        mode => panic!("unknown visual mode {mode}"),
    };
    fs::create_dir_all(&output).unwrap();
    let mut shots = Screenshots {
        scenes,
        output,
        baseline,
        results: SnapshotResults::new(),
        pixels: (physical.x.round() as u32, physical.y.round() as u32),
    };

    RUNNING.set(true);
    let mut h = Harness::builder()
        .with_size(logical)
        .with_pixels_per_point(scale)
        .with_os(egui::os::OperatingSystem::from_target_os())
        .with_step_dt(0.1)
        .build_eframe(|cc| {
            assert!(cc.winit_window().is_none() && cc.gl.is_none());
            let settings = Settings {
                language: language.clone(),
                theme,
                watch_fs: false,
                ..Default::default()
            };
            App::with_settings(cc, settings, &language)
        });
    assert_eq!(h.state().screen, Screen::Home);
    shots.save(&mut h, "home");
    #[cfg(windows)]
    if shots.wants("admin-native") {
        let elevated = crate::ui::admin::elevated().expect("Read process token");
        h.state_mut().admin.elevated = elevated;
        h.run_steps(3);
        let visible = h.ctx.read_response(Id::new("admin-elevate")).is_some();
        assert_ne!(visible, elevated);
        println!("Native elevation={elevated}, button visible={visible}");
        shots.save(&mut h, "admin-native");
        h.state_mut().admin.elevated = false;
        h.run_steps(2);
    }

    if shots.wants("settings") || shots.wants("admin-settings") {
        click(&mut h, Id::new("settings"));
        assert!(matches!(h.state().modal, Some(Modal::Settings)));
        // The native modal transition uses Instant rather than egui's input clock.
        h.state_mut().modal_opened -= Duration::from_secs(1);
        h.run_steps(4);
        shots.save(&mut h, "settings");
        #[cfg(windows)]
        if shots.wants("admin-settings") {
            assert!(!h.state().settings.start_as_admin);
            click(&mut h, Id::new("set-admin"));
            h.run_steps(4);
            assert!(h.state().settings.start_as_admin);
            let data = serde_json::to_vec(&h.state().settings).unwrap();
            assert!(
                serde_json::from_slice::<Settings>(&data)
                    .unwrap()
                    .start_as_admin
            );
            shots.save(&mut h, "admin-settings");
            click(&mut h, Id::new("set-admin"));
            assert!(!h.state().settings.start_as_admin);
        }
        h.key_press(Key::Escape);
        h.step();
        assert!(h.state().modal.is_none());
    }

    if shots.wants("dupes") {
        h.state_mut().open_dupes();
        h.state_mut().dupes.as_mut().unwrap().debug_pick();
        h.run_steps(6);
        assert_eq!(h.state().screen, Screen::Dupes);
        shots.save(&mut h, "dupes");
        h.key_press(Key::Escape);
        h.step();
        assert_eq!(h.state().screen, Screen::Home);
    }

    if shots.wants("sunburst") || shots.wants("treemap") {
        click(&mut h, Id::new(("vol", "/")).with("scan"));
        assert_eq!(h.state().screen, Screen::Session(0));
        h.run_steps(12);
        let session = &h.state().sessions[0];
        assert!(session.anim.settled && !session.anim.order.is_empty());
        shots.save(&mut h, "sunburst");
        if shots.wants("treemap") {
            click(&mut h, Id::new("view-switch").with("treemap"));
            h.run_steps(12);
            assert_eq!(h.state().settings.chart_style, "treemap");
            assert!(h.state().sessions[0].treemap.settled);
            shots.save(&mut h, "treemap");
        }
        h.key_press(Key::Escape);
        h.step();
        assert_eq!(h.state().screen, Screen::Home);
    }

    #[cfg(windows)]
    if shots.scenes.iter().any(|s| s.starts_with("memory")) {
        memory(&mut h, &mut shots);
        h.key_press(Key::Escape);
        h.run_steps(3);
        assert_eq!(h.state().screen, Screen::Home);
    }
    #[cfg(windows)]
    if shots.scenes.iter().any(|s| {
        s.starts_with("performance") || matches!(s.as_str(), "admin-cancel" | "admin-elevated")
    }) {
        performance(&mut h, &mut shots);
    }
    RUNNING.set(false);
    shots.results.unwrap();
}

#[cfg(windows)]
fn performance(h: &mut Desktop, shots: &mut Screenshots) {
    use crate::ui::performance::{Metric, Performance};
    let view = |h: &Desktop| h.state().performance.as_ref().unwrap().metric;
    click(h, Id::new("performance"));
    h.run_steps(4);
    assert_eq!(h.state().screen, Screen::Performance);
    assert_eq!(view(h), Metric::Cpu);
    h.state().performance.as_ref().unwrap().assert_top(2400);
    shots.save(h, "performance");
    click(h, Id::new(("perf-sort", 1usize)));
    assert_eq!(view(h), Metric::Gpu);
    h.state().performance.as_ref().unwrap().assert_top(2402);
    click(h, Id::new(("perf-sort", 1usize)));
    assert!(h.state().performance.as_ref().unwrap().ascending);
    h.state().performance.as_ref().unwrap().assert_top(2406);
    click(h, Id::new(("perf-card", 2usize)));
    assert_eq!(view(h), Metric::Dedicated);
    h.state().performance.as_ref().unwrap().assert_top(2400);
    click(h, Id::new("perf-adapter"));
    assert_eq!(h.state().performance.as_ref().unwrap().selected, 1);
    assert_eq!(
        h.state().performance.as_ref().unwrap().devices[1].dedicated,
        Some(462 << 20)
    );
    shots.save(h, "performance-adapter");
    click(h, Id::new("perf-freeze"));
    assert!(h.state().performance.as_ref().unwrap().paused);
    shots.save(h, "performance-frozen");
    h.key_press(Key::Space);
    h.run_steps(2);
    assert!(!h.state().performance.as_ref().unwrap().paused);
    h.key_press_modifiers(egui::Modifiers::COMMAND, Key::F);
    h.step();
    assert!(h.ctx.memory(|m| m.has_focus(Id::new("perf-filter"))));
    for (query, count) in [("chrome", 2), ("-missing", 0)] {
        h.event(egui::Event::Text(query.into()));
        h.run_steps(3);
        assert_eq!(h.state().performance.as_ref().unwrap().indices.len(), count);
    }
    shots.save(h, "performance-empty");
    if shots.wants("performance-loading") {
        h.state_mut().performance = Some(Performance::loading());
        h.run_steps(2);
        shots.save(h, "performance-loading");
    }
    if shots.wants("performance-error") {
        h.state_mut().performance = Some(Performance::fixture());
        h.state_mut().performance.as_mut().unwrap().fail_gpu();
        h.run_steps(3);
        assert!(h.state().performance.as_ref().unwrap().devices.is_empty());
        assert_eq!(h.state().performance.as_ref().unwrap().indices.len(), 12);
        shots.save(h, "performance-error");
        click(h, Id::new("perf-retry"));
        h.run_steps(2);
        assert!(h.ctx.read_response(Id::new("perf-retry")).is_none());
    }
    h.key_press(Key::Escape);
    h.run_steps(3);
    assert_eq!(h.state().screen, Screen::Home);
    assert!(h.state().performance.is_none());
    h.key_press_modifiers(egui::Modifiers::COMMAND, Key::P);
    h.run_steps(4);
    assert_eq!(h.state().screen, Screen::Performance);
    if shots.wants("admin-cancel") || shots.wants("admin-elevated") {
        h.state_mut().admin.simulated.as_mut().unwrap().cancel = true;
        click(h, Id::new("admin-elevate"));
        assert!(!h.state().toasts.is_empty());
        h.state_mut().toasts.settle_for_capture();
        h.run_steps(4);
        assert!(!h.state().admin.elevated);
        assert_eq!(h.state().screen, Screen::Performance);
        let mock = h.state_mut().admin.simulated.as_mut().unwrap();
        assert_eq!(mock.requests.len(), 1);
        assert!(mock.requests[0].contains("--performance"));
        mock.cancel = false;
        shots.save(h, "admin-cancel");
        h.state_mut().toasts = Default::default();
        click(h, Id::new("admin-elevate"));
        h.run_steps(3);
        assert!(h.state().admin.elevated);
        assert!(h.ctx.read_response(Id::new("admin-elevate")).is_none());
        shots.save(h, "admin-elevated");
        h.state_mut().admin.elevated = false;
    }
    if shots.wants("performance-live") {
        // Explicit opt-in only. The real workers supply the offscreen UI.
        h.state_mut().performance = Some(Performance::default());
        let start = std::time::Instant::now();
        while start.elapsed() < Duration::from_secs(9) {
            h.step();
            std::thread::sleep(Duration::from_millis(40));
        }
        let live = h.state().performance.as_ref().unwrap();
        assert!(live.running());
        live.check_live();
        shots.save(h, "performance-live");
        click(h, Id::new("perf-freeze"));
        assert!(!h.state().performance.as_ref().unwrap().running());
        h.key_press(Key::Escape);
        h.run_steps(2);
        assert!(h.state().performance.is_none());
    }
}

#[cfg(windows)]
fn memory(h: &mut Desktop, shots: &mut Screenshots) {
    use crate::ui::memory::MemoryView;
    h.state_mut().memory = Some(MemoryView::fixture());
    click(h, Id::new("memory"));
    h.run_steps(3);
    assert_eq!(h.state().screen, Screen::Memory);
    h.state().memory.as_ref().unwrap().assert_filter("", 12);
    shots.save(h, "memory");

    if shots.wants("memory-detail") {
        click(h, Id::new(("memory-detail", false, false)));
        h.run_steps(3);
        assert!(h.ctx.read_response(Id::new("page-report")).is_some());
        shots.save(h, "memory-detail");
        h.key_press(Key::Escape);
        h.step();
        assert_eq!(h.state().screen, Screen::Memory);
    }
    if shots.wants("memory-error") {
        h.state_mut()
            .memory
            .as_mut()
            .unwrap()
            .set_sample_error(true);
        h.run_steps(2);
        shots.save(h, "memory-error");
        h.state_mut()
            .memory
            .as_mut()
            .unwrap()
            .set_sample_error(false);
        h.run_steps(2);
    }
    if shots.wants("memory-filter") || shots.wants("memory-empty") {
        h.key_press_modifiers(egui::Modifiers::COMMAND, Key::F);
        h.step();
        assert!(h.ctx.memory(|m| m.has_focus(Id::new("memory-filter"))));
        for (text, query, count, scene) in [
            ("chrome", "chrome", 2, "memory-filter"),
            ("-missing", "chrome-missing", 0, "memory-empty"),
        ] {
            h.event(egui::Event::Text(text.into()));
            h.run_steps(3);
            h.state()
                .memory
                .as_ref()
                .unwrap()
                .assert_filter(query, count);
            shots.save(h, scene);
        }
    }
}
