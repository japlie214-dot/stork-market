//! twelve.go: the user's Twelve Data account. Owner: feeds and caches.
//!
//! Ported by the lead: `TwelveSettings`, `twelve_serves`, `feed_meta`,
//! `feed_groups`.

use rb_lang::{t, tf};
use rb_market as market;
use serde::{Deserialize, Serialize};

use crate::{app::err_text, model::Model};

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TwelveSettings {
    #[serde(rename = "Key", skip_serializing_if = "String::is_empty")]
    pub key: String,
    /// 优先用于外汇与延迟市场
    #[serde(rename = "First", skip_serializing_if = "std::ops::Not::not")]
    pub first: bool,
}

impl TwelveSettings {
    /// What Twelve Data is asked with: the user's key while they prefer it,
    /// else "", which leaves every market on its free source.
    pub fn key(&self) -> String {
        if !self.first {
            return String::new();
        }
        self.key.trim().to_string()
    }
}

/// The settings' 测试连接: asking, and what came back.
#[derive(Debug, Clone, Default)]
pub struct TwelveCheck {
    pub busy: bool,
    pub ok: bool,
    pub text: String,
}

impl Model {
    /// Whether `sym`'s bars and prices come from Twelve Data: a key in use,
    /// and a market it is asked for.
    pub fn twelve_serves(&self, sym: &str) -> bool {
        !self.twelve.key.is_empty() && market::twelve_serves(sym)
    }

    /// Where `sym`'s prices come from as the chart has them, and how late.
    pub fn feed_meta(&self, sym: &str) -> market::FeedMeta {
        if self.twelve_serves(sym) {
            return market::TWELVE_META;
        }
        if market::is_a_share(sym) {
            let source = match self.east.a_share_source {
                market::AShareSource::Auto => "自动（东方财富 / 腾讯 / 通达信）",
                s => s.label(),
            };
            return market::FeedMeta { source, delay: std::time::Duration::ZERO };
        }
        market::feed_meta_of(sym)
    }

    /// `names` by the feed each comes from, as `by_feed` parts them, those
    /// Twelve Data serves apart.
    pub fn feed_groups(&self, names: &[String]) -> Vec<Vec<String>> {
        let mut out = Vec::new();
        for g in crate::app::by_feed(names) {
            let (twelve, rest): (Vec<String>, Vec<String>) = g.into_iter().partition(|n| self.twelve_serves(n));
            out.extend([rest, twelve].into_iter().filter(|p| !p.is_empty()));
        }
        out
    }

    /// Asks Twelve Data whether the key typed is good, spending none of its
    /// credits, and says so beside the button.
    pub fn check_twelve(&mut self) {
        let mut td = self.twelve.clone();
        td.key = self.set.twelve_data.key.trim().to_string();
        if td.key.is_empty() {
            self.twelve_check = TwelveCheck { text: t("先填上 API Key"), ..Default::default() };
            return;
        }
        self.twelve_check = TwelveCheck { busy: true, ok: false, text: t("正在连接 Twelve Data…") };
        let post = self.post.clone();
        self.spawn(async move {
            let res = match tokio::time::timeout(std::time::Duration::from_secs(15), td.usage()).await {
                Ok(res) => res,
                Err(e) => Err(e.into()),
            };
            post.post(move |m| {
                if m.set.twelve_data.key.trim() != td.key {
                    return; // typed on meanwhile
                }
                m.twelve_check = match res {
                    Err(e) => TwelveCheck { text: err_text(&e), ..Default::default() },
                    Ok(u) => {
                        let mut text = tf!("已连接 · %s 套餐", u.plan);
                        if u.day_limit > 0 {
                            text += " · ";
                            text += &tf!("今天用了 %d / %d 次", u.used_today, u.day_limit);
                        }
                        TwelveCheck { busy: false, ok: true, text }
                    }
                };
                m.publish_ui();
            });
        })
        .detach();
    }

    /// view.go: where `sym`'s prices come from and, for a market late, why,
    /// and that the user's own Twelve Data key would have it as it trades.
    pub fn feed_tip(&self, sym: &str) -> String {
        let meta = self.feed_meta(sym);
        let (src, mins) = (t(meta.source), meta.delay.as_secs() / 60);
        if mins == 0 {
            if self.twelve_serves(sym) {
                return tf!("实时行情，来自 %s（你的 API Key）", src);
            }
            return tf!("实时行情，来自 %s", src);
        }
        let what = crate::app::late_what(sym);
        if market::twelve_serves(sym) {
            tf!("行情来自 %s，延迟 %d 分钟：%s的免费行情都晚到，价格是交易所的真实成交。在「设置 › 数据源」填上 Twelve Data API Key 可以换成实时行情", src, mins, what)
        } else {
            tf!("行情来自 %s，延迟 %d 分钟：%s的免费行情都晚到，价格是交易所的真实成交", src, mins, what)
        }
    }
}
