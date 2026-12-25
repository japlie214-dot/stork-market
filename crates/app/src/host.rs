//! What leaves the window, for real: notifications, the clipboard, file
//! dialogs, the trash and links.

use std::{
    borrow::Cow,
    path::{Path, PathBuf},
};

use rb_core::host::{FileKind, Host};
use rb_lang::t;

pub struct SystemHost {
    ctx: egui::Context,
}

impl SystemHost {
    pub fn new(ctx: egui::Context) -> Self {
        SystemHost { ctx }
    }
}

/// The dialog's title and filter for a kind of file.
fn dialog(kind: FileKind, save: bool) -> rfd::FileDialog {
    let (title, name, ext) = match kind {
        FileKind::Image => ("保存图表图片", "PNG", "png"),
        FileKind::Csv => ("导出 CSV 数据", "CSV", "csv"),
        FileKind::Xlsx => ("导出 Excel 文件", "Excel", "xlsx"),
        FileKind::StrategyInputs => ("导入策略参数", "CSV", "csv"),
        FileKind::Tickers => (if save { "导出品种到文件" } else { "从文件导入品种" }, "TXT", "txt"),
        FileKind::Config => (if save { "导出配置" } else { "导入配置" }, "JSON", "json"),
        FileKind::Snapshot => (if save { "导出快照文件" } else { "导入快照文件" }, "JSON", "json"),
    };
    rfd::FileDialog::new().set_title(t(title)).add_filter(name, &[ext])
}

impl Host for SystemHost {
    fn notify(&self, title: &str, body: &str) {
        let (title, body) = (title.to_owned(), body.to_owned());
        // The system may take seconds to answer: not on the window's thread.
        std::thread::spawn(move || {
            let _ = notify_rust::Notification::new().appname("Stork Market").summary(&title).body(&body).show();
        });
    }

    fn copy_text(&self, text: &str) {
        self.ctx.copy_text(text.to_owned());
    }

    fn copy_image(&self, png: &[u8]) -> anyhow::Result<()> {
        let mut reader = png::Decoder::new(std::io::Cursor::new(png)).read_info()?;
        let size = reader.output_buffer_size().ok_or_else(|| anyhow::anyhow!("image too large"))?;
        let mut data = vec![0; size];
        let info = reader.next_frame(&mut data)?;
        data.truncate(info.buffer_size());
        let rgba = match info.color_type {
            png::ColorType::Rgba => data,
            png::ColorType::Rgb => data.as_chunks::<3>().0.iter().flat_map(|&[r, g, b]| [r, g, b, 255]).collect(),
            other => anyhow::bail!("image color type {other:?}"),
        };
        arboard::Clipboard::new()?.set_image(arboard::ImageData {
            width: info.width as usize,
            height: info.height as usize,
            bytes: Cow::Owned(rgba),
        })?;
        Ok(())
    }

    fn read_clipboard(&self) -> String {
        arboard::Clipboard::new().and_then(|mut c| c.get_text()).unwrap_or_default()
    }

    fn save_file(&self, kind: FileKind, name: &str, data: &[u8]) -> anyhow::Result<String> {
        let Some(path) = dialog(kind, true).set_file_name(name).save_file() else {
            return Ok(String::new());
        };
        std::fs::write(&path, data)?;
        Ok(path.display().to_string())
    }

    fn open_file(&self, kind: FileKind) -> anyhow::Result<Option<Vec<u8>>> {
        match dialog(kind, false).pick_file() {
            Some(path) => Ok(Some(std::fs::read(path)?)),
            None => Ok(None),
        }
    }

    fn pick_dir(&self) -> anyhow::Result<String> {
        Ok(rfd::FileDialog::new().pick_folder().map_or_else(String::new, |p: PathBuf| p.display().to_string()))
    }

    fn trash_file(&self, path: &Path) -> anyhow::Result<()> {
        trash::delete(path)?;
        Ok(())
    }

    fn open_path(&self, path: &Path) {
        let _ = open::that_detached(path);
    }

    fn show_in_folder(&self, path: &Path) {
        if cfg!(windows) {
            let mut arg = std::ffi::OsString::from("/select,");
            arg.push(path);
            let _ = std::process::Command::new("explorer").arg(arg).spawn();
        } else if let Some(dir) = path.parent() {
            let _ = open::that_detached(dir);
        }
    }

    fn open_url(&self, url: &str) {
        // Links come from feeds and scripts: only the web's are followed.
        if url.starts_with("https://") || url.starts_with("http://") {
            let _ = open::that_detached(url);
        }
    }

    fn apply_theme(&self, key: &str) {
        let preference = match key {
            "light" => egui::ThemePreference::Light,
            "dark" => egui::ThemePreference::Dark,
            _ => egui::ThemePreference::System,
        };
        self.ctx.set_theme(preference);
        self.ctx.request_repaint();
    }
}
