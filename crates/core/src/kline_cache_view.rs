//! kline_cache_view.go: the settings' list of the cache, what of it is logic.
//! Owner: feeds and caches.

use std::sync::Arc;

use parking_lot::Mutex;
use rb_lang::t;

use crate::{
    kline_cache::{DEFAULT_KLINE_CACHE_MB, MAX_KLINE_CACHE_MB},
    kline_cache_policy::{KlineCacheIdentity, KlineCacheRow},
    model::Model,
};

#[derive(Debug, Clone, Default)]
pub struct KlineCacheView {
    pub rows: Vec<KlineCacheRow>,
    pub loading: bool,
    pub err: String,
    pub confirm: Option<KlineCacheIdentity>,
    pub revision: u64,
}

pub type SharedKlineView = Arc<Mutex<KlineCacheView>>;

/// The per-file limit as typed, blank for the default; `None` if it is none.
pub fn validate_kline_cache_input(input: &str) -> Option<i64> {
    let input = input.trim();
    if input.is_empty() {
        return Some(DEFAULT_KLINE_CACHE_MB);
    }
    input.parse().ok().filter(|mb| (1..=MAX_KLINE_CACHE_MB).contains(mb))
}

/// A period's folder ("15-second") as the chart names the bar size.
pub fn kline_period_name(part: &str) -> String {
    let name = part.split_once('-').and_then(|(n, unit)| {
        let suffix = match unit {
            "second" => "s",
            "minute" => "m",
            "hour" => "h",
            "day" => "d",
            "week" => "w",
            "month" => "M",
            _ => return None,
        };
        crate::chart::interval_of(&format!("{n}{suffix}")).map(|iv| iv.name())
    });
    name.unwrap_or_else(|| part.to_string())
}

pub fn kline_bytes(n: u64) -> String {
    match n {
        0..1024 => format!("{n} B"),
        _ if n < 1024 * 1024 => format!("{:.1} KiB", n as f64 / 1024.0),
        _ => format!("{:.1} MiB", n as f64 / (1024.0 * 1024.0)),
    }
}

impl Model {
    /// Lists what the cache holds, off the screen's thread.
    pub fn refresh_kline_cache(&mut self, view: &SharedKlineView) {
        if view.lock().loading {
            return;
        }
        self.sync_kline_policy();
        {
            let mut v = view.lock();
            (v.loading, v.confirm) = (true, None);
            v.revision += 1;
        }
        let (cache, post, view) = (self.klines.clone(), self.post(), view.clone());
        self.spawn(async move {
            let (rows, err) = cache.scan();
            post.post(move |_| {
                let mut v = view.lock();
                (v.rows, v.loading, v.err) = (rows, false, err.map_or(String::new(), |e| e.to_string()));
                v.revision += 1;
            });
        })
        .detach();
    }

    /// Deletes one market's bars: only ever below the cache's own folder.
    pub fn clear_kline_cache(&mut self, view: &SharedKlineView, id: KlineCacheIdentity) {
        {
            let mut v = view.lock();
            if v.loading {
                return;
            }
            (v.loading, v.confirm) = (true, None);
            v.revision += 1;
        }
        self.publish_ui();
        let (cache, post, view) = (self.klines.clone(), self.post(), view.clone());
        self.spawn(async move {
            let done = cache.clear(&id);
            post.post(move |m| {
                view.lock().loading = false;
                if let Err(e) = done {
                    let mut v = view.lock();
                    v.err = e.to_string();
                    v.revision += 1;
                    return;
                }
                m.say(&t("缓存已清理，立即生效"));
                m.refresh_kline_cache(&view);
            });
        })
        .detach();
    }
}
