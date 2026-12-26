//! Opening the window (main.go): the settings, the runtime, the host and the
//! frame loop.
//!
//! `--shot <file> <width> <height> <seconds>` saves the window's picture after
//! that long and leaves.

use std::{
    ffi::OsString,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use anyhow::Context as _;
use egui::{Ui, ViewportCommand};
use rb_core::{Model, folders, settings::load_settings, spawn::Spawner};
use rb_net::Http;
use rb_secret::Store;
use rb_ui::kit::{theme, window};

use crate::{
    app::App,
    host::SystemHost,
    settings_view::Reload,
    window_place::{self, Instance, Place},
};

/// Go's window as it first opens, and the least it shrinks to.
const SIZE: [f32; 2] = [1320.0, 820.0];
const MIN_SIZE: [f32; 2] = [960.0, 560.0];

#[derive(Debug, Clone, PartialEq)]
pub struct Shot {
    pub file: PathBuf,
    pub size: [f32; 2],
    pub after: Duration,
}

/// The command line's options.
pub fn options(mut args: impl Iterator<Item = OsString>) -> anyhow::Result<Option<Shot>> {
    let mut shot = None;
    while let Some(arg) = args.next() {
        if arg != "--shot" {
            anyhow::bail!("unknown argument {arg:?}");
        }
        let file = PathBuf::from(args.next().context("--shot <file> <w> <h> <seconds>")?);
        let mut number = || -> anyhow::Result<f32> {
            let v = args.next().context("--shot <file> <w> <h> <seconds>")?;
            let v: f32 = v.to_str().and_then(|v| v.parse().ok()).context("--shot: not a number")?;
            anyhow::ensure!(v.is_finite() && v > 0.0, "--shot: not a positive number");
            Ok(v)
        };
        let size = [number()?, number()?];
        let after = Duration::from_secs_f32(number()?);
        shot = Some(Shot { file, size, after });
    }
    Ok(shot)
}

/// The vault as the model holds it.
struct Vault(Arc<dyn Store>);

impl Store for Vault {
    fn get(&self, key: &str) -> anyhow::Result<String> {
        self.0.get(key)
    }
    fn set(&self, key: &str, value: &str) -> anyhow::Result<()> {
        self.0.set(key, value)
    }
    fn delete(&self, key: &str) -> anyhow::Result<()> {
        self.0.delete(key)
    }
    fn backend_name(&self) -> &'static str {
        self.0.backend_name()
    }
    fn is_os_protected(&self) -> bool {
        self.0.is_os_protected()
    }
}

/// The language picked in the settings, else the system's.
fn language(dir: Option<&Path>) -> String {
    dir.and_then(|d| std::fs::read_to_string(d.join("language")).ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(sys_locale::get_locale)
        .unwrap_or_default()
}

fn model(ctx: &egui::Context, runtime: tokio::runtime::Handle) -> Model {
    let dir = folders::config_dir();
    let file = folders::settings_path().unwrap_or_default();
    let vault = dir.as_deref().and_then(rb_secret::system);
    let set = load_settings(&file, vault.as_deref());
    rb_lang::set(&language(dir.as_deref()));
    let mut m = Model::new(set, file, Http::default(), Spawner::Tokio(runtime));
    m.vault = vault.map(|v| Box::new(Vault(v)) as Box<dyn Store>);
    m.host = Box::new(SystemHost::new(ctx.clone()));
    m.icons.dir = folders::cache_dir();
    m.east.minute_history = true;
    m.windowed = true;
    let waker = ctx.clone();
    m.post().set_waker(move || waker.request_repaint());
    m
}

struct Window {
    app: App,
    runtime: tokio::runtime::Handle,
    title: String,
    shot: Option<Shooting>,
    /// Where the window is, kept in the folder when it closes; none for a
    /// picture's.
    place: Option<(PathBuf, Place)>,
}

struct Shooting {
    shot: Shot,
    started: Instant,
    asked: bool,
    done: Arc<AtomicBool>,
    failed: Arc<parking_lot::Mutex<Option<String>>>,
    clicks: Vec<Click>,
    clicked: usize,
}

#[derive(Clone)]
enum Click {
    At(egui::PointerButton, usize, egui::Pos2),
    Text(String),
    Enter,
    /// The wheel turned at a point, by points down.
    Scroll(egui::Pos2, f32),
}

fn clicks(words: &str) -> Vec<Click> {
    words
        .split(';')
        .filter_map(|c| {
            let (button, times, at) = match c.split_once(':') {
                Some(("t", text)) => return Some(Click::Text(text.into())),
                Some(("k", "enter")) => return Some(Click::Enter),
                Some(("s", at)) => {
                    let mut n = at.split(',').filter_map(|v| v.trim().parse::<f32>().ok());
                    return Some(Click::Scroll(egui::pos2(n.next()?, n.next()?), n.next()?));
                }
                Some(("r", at)) => (egui::PointerButton::Secondary, 1, at),
                Some(("2", at)) => (egui::PointerButton::Primary, 2, at),
                _ => (egui::PointerButton::Primary, 1, c),
            };
            let (x, y) = at.split_once(',')?;
            Some(Click::At(button, times, egui::pos2(x.trim().parse().ok()?, y.trim().parse().ok()?)))
        })
        .collect()
}

fn save_png(path: &Path, image: &egui::ColorImage) -> anyhow::Result<()> {
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir)?;
    }
    let [w, h] = image.resolution();
    let mut encoder = png::Encoder::new(std::io::BufWriter::new(std::fs::File::create(path)?), w as u32, h as u32);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    let data: Vec<u8> = image.pixels().iter().flat_map(|p| [p.r(), p.g(), p.b()]).collect();
    encoder.write_header()?.write_image_data(&data)?;
    Ok(())
}

impl Window {
    /// Starts over on the settings as saved, or on another setup's.
    fn restart(&mut self, ctx: &egui::Context, reload: Reload) {
        self.app.m.shutdown(); // saves, before the file is replaced
        let synced = matches!(reload, Reload::Synced(_));
        let mut told = None;
        if let Reload::Settings(data) | Reload::Synced(data) = reload
            && let Some(file) = folders::settings_path()
        {
            told = Some(match rb_core::settings::write_atomic(&file, data.as_ref(), 0o600) {
                Ok(()) => rb_lang::tf!("已换成另一份配置，原来的备份在 %s", file.with_file_name("OpenBar-backup.json").display().to_string()),
                Err(e) => e.to_string(),
            });
        }
        let mut m = model(ctx, self.runtime.clone());
        m.sync.adopt = synced;
        m.start();
        m.sync_history();
        m.collect_history();
        m.save(); // a password read from the file goes to the vault
        self.app = App::new(m);
        self.app.runtime = Some(self.runtime.clone());
        if let Some(text) = told {
            self.app.toasts.info(text); // shown by the app started anew
        }
        ctx.request_repaint();
    }

    fn shoot(&mut self, ctx: &egui::Context) {
        let Some(s) = &mut self.shot else { return };
        if s.done.load(Ordering::SeqCst) {
            ctx.send_viewport_cmd(ViewportCommand::Close);
            return;
        }
        let waited = s.started.elapsed();
        if waited < s.shot.after {
            ctx.request_repaint_after(s.shot.after - waited);
        } else if !s.asked {
            s.asked = true;
            let (path, done, failed, waker) = (s.shot.file.clone(), s.done.clone(), s.failed.clone(), ctx.clone());
            ctx.send_viewport_cmd(ViewportCommand::Screenshot(egui::ScreenshotCallback::new(move |image| {
                if let Err(e) = save_png(&path, &image) {
                    *failed.lock() = Some(format!("{}: {e}", path.display()));
                }
                done.store(true, Ordering::SeqCst);
                waker.request_repaint();
            })));
            ctx.request_repaint();
        } else {
            ctx.request_repaint();
        }
    }
}

impl eframe::App for Window {
    /// For pictures of menus and dialogs: RUSTBAR_CLICK="x,y;r:x,y;2:x,y;t:text;k:enter;s:x,y,down", one
    /// a second from a third of the wait on (r right, 2 double).
    fn raw_input_hook(&mut self, ctx: &egui::Context, input: &mut egui::RawInput) {
        let Some(s) = &mut self.shot else { return };
        let due = s.shot.after / 3 + Duration::from_secs(s.clicked as u64);
        let Some(click) = s.clicks.get(s.clicked).cloned() else { return };
        if s.started.elapsed() < due {
            ctx.request_repaint_after(due - s.started.elapsed());
            return;
        }
        match click {
            Click::At(button, times, pos) => {
                let pressed = |pressed| egui::Event::PointerButton { pos, button, pressed, modifiers: Default::default() };
                input.events.push(egui::Event::PointerMoved(pos));
                for _ in 0..times {
                    input.events.extend([pressed(true), pressed(false)]);
                }
            }
            Click::Text(text) => input.events.push(egui::Event::Text(text)),
            Click::Scroll(pos, down) => input.events.extend([
                egui::Event::PointerMoved(pos),
                egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    delta: egui::vec2(0.0, -down),
                    phase: egui::TouchPhase::Move,
                    modifiers: Default::default(),
                    source: egui::MouseWheelSource::Unknown,
                },
            ]),
            Click::Enter => input.events.extend([true, false].map(|pressed| egui::Event::Key {
                key: egui::Key::Enter,
                physical_key: None,
                pressed,
                repeat: false,
                modifiers: Default::default(),
            })),
        }
        s.clicked += 1;
        ctx.request_repaint();
    }

    /// Also while the window is minimized and draws nothing: the local API
    /// still answers.
    fn logic(&mut self, _ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.app.m.drain();
    }

    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        self.app.frame(ui);
        let ctx = ui.ctx().clone();
        if let Some(reload) = self.app.settings_ui.reload.take() {
            self.restart(&ctx, reload);
        }
        let title = self.app.title();
        if title != self.title {
            self.title = title.clone();
            ctx.send_viewport_cmd(ViewportCommand::Title(title));
        }
        if let Some((_, place)) = &mut self.place {
            place.follow(&ctx);
        }
        self.shoot(&ctx);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.app.m.shutdown();
        if let Some((dir, place)) = &self.place
            && place.w > 0.0
        {
            place.save(dir);
        }
    }
}

/// The window's and the taskbar's icon.
pub fn icon() -> Option<egui::IconData> {
    eframe::icon_data::from_png_bytes(include_bytes!("../../../assets/icon.png")).ok()
}

/// Opens the app's window and runs it until it closes.
pub fn run(args: impl Iterator<Item = OsString>) -> anyhow::Result<()> {
    let shot = options(args)?;
    // A picture is taken beside whatever runs, and moves no window.
    let dir = if shot.is_none() { folders::config_dir() } else { None };
    let mut holder = match dir.as_deref().map(window_place::claim) {
        Some(Instance::Second) => return Ok(()),
        Some(Instance::First(h)) => Some(h),
        None => None,
    };
    let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build()?;
    let _guard = runtime.enter();
    let handle = runtime.handle().clone();
    let size = shot.as_ref().map_or(SIZE, |s| s.size);
    let mut viewport = window::viewport("Stork Market", size).with_min_inner_size(MIN_SIZE);
    if let Some(icon) = icon() {
        viewport = viewport.with_icon(icon);
    }
    let kept = dir.as_deref().and_then(Place::load);
    let mut centered = true;
    if let Some(place) = &kept {
        let placed;
        (viewport, placed) = place.apply(viewport, MIN_SIZE);
        centered = !placed;
    }
    if shot.is_some() {
        // out of sight, and the keys stay with whoever is at work
        viewport = viewport.with_active(false).with_taskbar(false);
        // Linux draws no window that is off the screen: the picture would never come.
        if cfg!(windows) {
            viewport = viewport.with_position([-8000.0, 100.0]);
            centered = false;
        }
    }
    let native = eframe::NativeOptions { viewport, centered, ..Default::default() };
    let place = dir.map(|d| (d, kept.unwrap_or_default()));
    let shooting = shot.map(|shot| Shooting { shot, started: Instant::now(), asked: false, done: Arc::default(), failed: Arc::default(), clicks: clicks(&std::env::var("RUSTBAR_CLICK").unwrap_or_default()), clicked: 0 });
    let failed = shooting.as_ref().map(|s| s.failed.clone());
    let holding = holder.as_mut(); // the lock is held till this returns
    eframe::run_native(
        "Stork Market",
        native,
        Box::new(move |cc| {
            let offer = folders::settings_path()
                .and_then(|own| rb_core::import_openbar::offer(&own, folders::openbar_config_dir()));
            let mut m = model(&cc.egui_ctx, handle.clone());
            theme::apply(&cc.egui_ctx, &rb_ui::kit::palette_for(true));
            window::install_snap_layouts(cc, &cc.egui_ctx);
            if let Some(h) = holding {
                let ctx = cc.egui_ctx.clone();
                h.listen(move || window_place::show_window(&ctx));
            }
            m.start();
            m.sync_history();
            if shooting.is_none() {
                m.collect_history();
            }
            let mut app = App::new(m);
            app.runtime = Some(handle.clone());
            app.settings_ui.offer = offer;
            // For pictures of it: RUSTBAR_OPEN=company.
            if shooting.is_some() && std::env::var_os("RUSTBAR_OPEN").is_some_and(|v| v == "company") {
                crate::company::toggle(&mut app, &cc.egui_ctx);
            }
            if shooting.is_some() && std::env::var_os("RUSTBAR_OPEN").is_some_and(|v| v == "strategy") {
                app.strategy.open = true;
            }
            if shooting.is_some() && std::env::var_os("RUSTBAR_OPEN").is_some_and(|v| v == "api") {
                crate::settings_view::open(&mut app, "本地接口");
            }
            if shooting.is_some() && std::env::var_os("RUSTBAR_OPEN").is_some_and(|v| v == "tree") {
                app.m.draw.tree_open = true;
            }
            if shooting.is_some() && std::env::var_os("RUSTBAR_OPEN").is_some_and(|v| v == "tabs") {
                app.bars.tab_menu = true;
            }
            Ok(Box::new(Window { app, runtime: handle, title: String::new(), shot: shooting, place }))
        }),
    )
    .map_err(|e| anyhow::anyhow!("{e}"))?;
    // Feeds still waiting on the network are not waited for.
    runtime.shutdown_timeout(Duration::from_millis(500));
    if let Some(e) = failed.and_then(|f| f.lock().take()) {
        anyhow::bail!(e);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_shot_option_reads_a_file_a_size_and_a_wait() {
        let args = ["--shot", "a.png", "1200", "700", "1.5"].map(OsString::from);
        let shot = options(args.into_iter()).unwrap().unwrap();
        assert_eq!((shot.file, shot.size, shot.after), (PathBuf::from("a.png"), [1200.0, 700.0], Duration::from_millis(1500)));
        assert!(options(["--shot", "a.png", "1200"].map(OsString::from).into_iter()).is_err());
        assert!(options(std::iter::empty()).unwrap().is_none());
    }
}
