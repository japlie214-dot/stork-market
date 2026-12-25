//! What leaves the window: notifications, the clipboard, file dialogs, links.
//! The app gives the real one; tests use [`FakeHost`].

use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
    sync::Arc,
};

use parking_lot::Mutex;

/// Which file is asked for or saved: the app picks the dialog's title and
/// filters by it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileKind {
    /// A chart's snapshot, PNG.
    Image,
    /// Exported data, CSV.
    Csv,
    /// A strategy's report, Excel.
    Xlsx,
    /// A strategy's inputs to load, CSV.
    StrategyInputs,
    /// A list of markets to add to the watchlist, text.
    Tickers,
    /// The setup exported or imported, JSON.
    Config,
    /// A chart snapshot exported or imported, JSON.
    Snapshot,
}

pub trait Host {
    /// A desktop notification.
    fn notify(&self, _title: &str, _body: &str) {}
    fn copy_text(&self, _text: &str) {}
    fn copy_image(&self, _png: &[u8]) -> anyhow::Result<()> {
        Err(anyhow::anyhow!("no clipboard"))
    }
    fn read_clipboard(&self) -> String {
        String::new()
    }
    /// Saves `data` where the user picks, `name` suggested; the path, or ""
    /// when canceled.
    fn save_file(&self, _kind: FileKind, _name: &str, _data: &[u8]) -> anyhow::Result<String> {
        Ok(String::new())
    }
    /// The file the user picks, `None` when canceled.
    fn open_file(&self, _kind: FileKind) -> anyhow::Result<Option<Vec<u8>>> {
        Ok(None)
    }
    /// A folder the user picks, "" when canceled.
    fn pick_dir(&self) -> anyhow::Result<String> {
        Ok(String::new())
    }
    /// Moves a file to the system's trash.
    fn trash_file(&self, _path: &Path) -> anyhow::Result<()> {
        Err(anyhow::anyhow!("no trash"))
    }
    fn open_path(&self, _path: &Path) {}
    fn show_in_folder(&self, _path: &Path) {}
    fn open_url(&self, _url: &str) {}
    /// Follows the theme setting: "", "light" or "dark".
    fn apply_theme(&self, _key: &str) {}
}

/// Does nothing, as Go's `newApplication` before `main` sets the real ones.
pub struct NullHost;
impl Host for NullHost {}

#[derive(Default)]
pub struct HostLog {
    pub notifications: Vec<(String, String)>,
    pub texts: Vec<String>,
    pub images: Vec<Vec<u8>>,
    pub saved: Vec<(FileKind, String, Vec<u8>)>,
    pub opened_urls: Vec<String>,
    pub opened_paths: Vec<PathBuf>,
    pub trashed: Vec<PathBuf>,
    pub themes: Vec<String>,
    /// What `read_clipboard` answers.
    pub clipboard: String,
    /// Answers for `open_file`, first in first out; empty is a cancel.
    pub files: VecDeque<Vec<u8>>,
    /// What `save_file` answers as the path.
    pub save_path: String,
    pub dir: String,
    /// `copy_image` fails with this.
    pub copy_image_error: Option<String>,
}

/// Records what left the window. Clone it before giving it to the model and
/// read `log` after.
#[derive(Clone, Default)]
pub struct FakeHost {
    pub log: Arc<Mutex<HostLog>>,
}

impl Host for FakeHost {
    fn notify(&self, title: &str, body: &str) {
        self.log.lock().notifications.push((title.into(), body.into()));
    }
    fn copy_text(&self, text: &str) {
        self.log.lock().texts.push(text.into());
    }
    fn copy_image(&self, png: &[u8]) -> anyhow::Result<()> {
        let mut log = self.log.lock();
        if let Some(e) = &log.copy_image_error {
            return Err(anyhow::anyhow!("{e}"));
        }
        log.images.push(png.into());
        Ok(())
    }
    fn read_clipboard(&self) -> String {
        self.log.lock().clipboard.clone()
    }
    fn save_file(&self, kind: FileKind, name: &str, data: &[u8]) -> anyhow::Result<String> {
        let mut log = self.log.lock();
        log.saved.push((kind, name.into(), data.into()));
        Ok(log.save_path.clone())
    }
    fn open_file(&self, _kind: FileKind) -> anyhow::Result<Option<Vec<u8>>> {
        Ok(self.log.lock().files.pop_front())
    }
    fn pick_dir(&self) -> anyhow::Result<String> {
        Ok(self.log.lock().dir.clone())
    }
    fn trash_file(&self, path: &Path) -> anyhow::Result<()> {
        std::fs::remove_file(path)?;
        self.log.lock().trashed.push(path.into());
        Ok(())
    }
    fn open_path(&self, path: &Path) {
        self.log.lock().opened_paths.push(path.into());
    }
    fn show_in_folder(&self, path: &Path) {
        self.log.lock().opened_paths.push(path.into());
    }
    fn open_url(&self, url: &str) {
        self.log.lock().opened_urls.push(url.into());
    }
    fn apply_theme(&self, key: &str) {
        self.log.lock().themes.push(key.into());
    }
}
