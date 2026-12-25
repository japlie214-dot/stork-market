//! RustBar's folders (Go's appfiles and `os.UserConfigDir`). `RUSTBAR_HOME`
//! moves them all, for tests and trials. OpenBar's folder is only read.

use std::path::PathBuf;

const APP: &str = "RustBar";

fn env_dir(name: &str) -> Option<PathBuf> {
    std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from)
}

/// Go's `os.UserConfigDir`.
pub fn user_config_dir() -> Option<PathBuf> {
    if cfg!(windows) {
        env_dir("APPDATA")
    } else if cfg!(target_os = "macos") {
        env_dir("HOME").map(|h| h.join("Library/Application Support"))
    } else {
        env_dir("XDG_CONFIG_HOME").or_else(|| env_dir("HOME").map(|h| h.join(".config")))
    }
}

/// Go's `os.UserCacheDir`.
pub fn user_cache_dir() -> Option<PathBuf> {
    if cfg!(windows) {
        env_dir("LOCALAPPDATA")
    } else if cfg!(target_os = "macos") {
        env_dir("HOME").map(|h| h.join("Library/Caches"))
    } else {
        env_dir("XDG_CACHE_HOME").or_else(|| env_dir("HOME").map(|h| h.join(".cache")))
    }
}

/// The folder the settings are kept in.
pub fn config_dir() -> Option<PathBuf> {
    env_dir("RUSTBAR_HOME").or_else(|| user_config_dir().map(|d| d.join(APP)))
}

/// The cache folder for the icons, the bars and the lists (Go's `iconDir`).
pub fn cache_dir() -> Option<PathBuf> {
    env_dir("RUSTBAR_HOME").map(|d| d.join("cache")).or_else(|| user_cache_dir().map(|d| d.join(APP)))
}

pub fn settings_path() -> Option<PathBuf> {
    config_dir().map(|d| d.join("settings.json"))
}

/// OpenBar's settings folder, which RustBar offers to copy from and never
/// writes to; Candle is what it was called up to 0.6.1.
pub fn openbar_config_dir() -> Option<PathBuf> {
    let base = user_config_dir()?;
    let dir = base.join("OpenBar");
    if dir.exists() {
        return Some(dir);
    }
    let old = base.join("Candle");
    old.exists().then_some(old)
}
