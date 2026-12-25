//! The EDGAR screens on the real service:
//! `cargo run -p rb-edgar-ui --example edgar -- AAPL`.
//!
//! `--page <key>`, `--light`, `--english`, `--change`, `--period 0|1|2`,
//! `--size 1280x860`, `--zoom 0.7` (to fit a long page); for `--page compare`, `--with MSFT,TSM`, `--figure key`,
//! `--indexed`, `--back n` (`--period 2` is trailing twelve months); and `--shot file.png` to save a picture once everything
//! asked has answered, then exit. The SEC contact is `EDGAR_IDENTITY`.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use rb_edgar::{Client, Settings};
use rb_edgar_ui::{EdgarUi, Page};
use rb_ui::kit::{palette_for, theme};

struct App {
    screens: EdgarUi,
    dark: bool,
    shot: Option<PathBuf>,
    started: Instant,
    quiet: u32,
    asked: bool,
    saved: Arc<AtomicBool>,
}

fn save(path: &PathBuf, image: &egui::ColorImage) -> Result<(), Box<dyn std::error::Error>> {
    let file = std::io::BufWriter::new(std::fs::File::create(path)?);
    let mut encoder = png::Encoder::new(file, image.resolution()[0] as u32, image.resolution()[1] as u32);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let bytes: Vec<u8> = image.pixels().iter().flat_map(|p| p.to_array()).collect();
    encoder.write_header()?.write_image_data(&bytes)?;
    Ok(())
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let k = palette_for(self.dark);
        theme::apply(&ctx, &k);
        for event in self.screens.show(ui, &k) {
            println!("{event:?}");
        }
        let Some(path) = &self.shot else { return };
        ctx.request_repaint_after(Duration::from_millis(50));
        if self.saved.load(Ordering::SeqCst) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }
        // Answers lead to further questions: wait for a lasting quiet.
        self.quiet = if self.screens.busy() { 0 } else { self.quiet + 1 };
        let late = self.started.elapsed() > Duration::from_secs(90);
        if !self.asked && (self.quiet > 20 || late) {
            self.asked = true;
            let (path, saved) = (path.clone(), self.saved.clone());
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::ScreenshotCallback::new(move |image| {
                if let Err(e) = save(&path, &image) {
                    eprintln!("{}: {e}", path.display());
                }
                saved.store(true, Ordering::SeqCst);
            })));
        }
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let (mut company, mut page, mut dark, mut shot) = (String::from("AAPL"), Page::Overview, true, None);
    let mut size = [1280.0, 860.0];
    let mut zoom = 1.0;
    let (mut change, mut period) = (false, 0);
    let (mut with, mut figure, mut indexed, mut back) = (String::new(), String::new(), false, 0);
    rb_lang::set("zh");
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--light" => dark = false,
            "--english" => rb_lang::set("en"),
            "--change" => change = true,
            "--zoom" => zoom = args.next().and_then(|v| v.parse().ok()).unwrap_or(1.0),
            "--with" => with = args.next().unwrap_or_default(),
            "--figure" => figure = args.next().unwrap_or_default(),
            "--indexed" => indexed = true,
            "--back" => back = args.next().and_then(|v| v.parse().ok()).unwrap_or(0),
            "--period" => period = args.next().and_then(|v| v.parse().ok()).unwrap_or(0),
            "--shot" => shot = args.next().map(PathBuf::from),
            "--page" => {
                let key = args.next().unwrap_or_default();
                page = Page::ALL.into_iter().find(|p| p.key() == key).ok_or("unknown page")?;
            }
            "--size" => {
                let value = args.next().unwrap_or_default();
                let (w, h) = value.split_once('x').ok_or("--size WxH")?;
                size = [w.parse()?, h.parse()?];
            }
            other => company = other.into(),
        }
    }
    let runtime = tokio::runtime::Runtime::new()?;
    let settings = Settings {
        identity: std::env::var("EDGAR_IDENTITY").unwrap_or_default(),
        cache_dir: std::env::var_os("RUSTBAR_EDGAR_DIR").map(PathBuf::from),
        rate_limit: Some(1),
    };
    let client = runtime.block_on(async { Client::new(settings) });
    let handle = runtime.handle().clone();
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_title("RustBar EDGAR").with_inner_size(size),
        ..Default::default()
    };
    eframe::run_native(
        "RustBar EDGAR",
        options,
        Box::new(move |cc| {
            theme::apply(&cc.egui_ctx, &palette_for(dark));
            cc.egui_ctx.set_zoom_factor(zoom);
            let ctx = cc.egui_ctx.clone();
            let mut screens = EdgarUi::new(client, handle, move || ctx.request_repaint());
            screens.open(&company);
            screens.go(page);
            screens.set_statement_view(period, change);
            screens.compare_with(&with.split(',').filter(|c| !c.is_empty()).collect::<Vec<_>>());
            screens.set_compare_view(period == 2, back, &figure, indexed);
            Ok(Box::new(App {
                screens,
                dark,
                shot,
                started: Instant::now(),
                quiet: 0,
                asked: false,
                saved: Arc::default(),
            }))
        }),
    )?;
    Ok(())
}
