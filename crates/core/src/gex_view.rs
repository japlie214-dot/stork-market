//! gex_view.go: the options gamma panel's state and polling. Owner: order
//! flow.

use std::{sync::Arc, time::Duration};

use futures_util::future::BoxFuture;
use rb_lang::{t, tf};
use rb_market as market;

use crate::{
    app::{err_text, shorten},
    gex::{GexLevel, GexLevelKind, GexReport, build_gex},
    model::Model,
    spawn::Task,
};

pub const GEX_WIDTH: f32 = 380.0;
pub const GEX_POLL_INTERVAL_MS: i64 = 60_000;

/// The tests' options source in place of Deribit.
pub type GexFetch = Arc<dyn Fn(String) -> BoxFuture<'static, anyhow::Result<Vec<market::deribit::DeribitOption>>> + Send + Sync>;

/// The panel's Deribit snapshot and its polling. `coin` is the coin followed
/// ("BTC", "ETH", "" for a market without options); `report` is the last good
/// one, kept through failures.
#[derive(Default)]
pub struct GexState {
    pub coin: String,
    pub report: GexReport,
    pub err: String,
    pub loading: bool,
    pub generation: u64,
    pub stop: Option<Task>,
    pub fetch: Option<GexFetch>,
    /// 0 uses GEX_POLL_INTERVAL_MS; <0 fetches once (for synchronous tests).
    pub poll_every_ms: i64,
}

/// Dollars as millions: "12.3", "-0.42", "" for none, "0" for less than $5,000.
pub fn gex_money(v: f64) -> String {
    let m = v / 1e6;
    let a = m.abs();
    if v == 0.0 {
        String::new()
    } else if a < 0.005 {
        "0".into()
    } else if a >= 100.0 {
        format!("{m:.0}")
    } else if a >= 1.0 {
        format!("{m:.1}")
    } else {
        format!("{m:.2}")
    }
}

/// How old the data is.
pub fn gex_age(at: i64, now: i64) -> String {
    let m = (now - at) / 60_000;
    if m >= 1 { tf!("数据 %d 分钟前", m) } else { t("刚刚更新") }
}

pub fn gex_level_name(l: &GexLevel) -> String {
    match l.kind {
        GexLevelKind::CallRes => t("看涨阻力"),
        GexLevelKind::PutSup => t("看跌支撑"),
        GexLevelKind::Magnet => t("磁吸"),
        GexLevelKind::Rank => format!("GEX {}", l.rank),
    }
}

impl Model {
    /// The coin of `sym` whose Deribit options the GEX shows: BTC or ETH priced
    /// in dollars on any exchange, spot or perpetual; "" otherwise.
    pub fn gex_coin(&self, sym: &str) -> String {
        let (base, quote) = self.names(sym);
        if base != "BTC" && base != "ETH" {
            return String::new();
        }
        match quote.as_str() {
            "USDT" | "USDC" | "FDUSD" | "TUSD" | "USD1" | "DAI" | "USD" => base,
            _ => String::new(),
        }
    }

    /// The report to draw on the chart being drawn: the panel's, where the
    /// chart shows its coin.
    pub fn gex_on_chart(&self) -> Option<&GexReport> {
        let r = &self.gex.report;
        let c = self.c()?;
        (self.set.gex && !r.currency.is_empty() && r.spot > 0.0 && r.currency == self.gex_coin(&c.symbol)).then_some(r)
    }

    pub fn toggle_gex(&mut self) {
        self.set.gex = !self.set.gex;
        self.save();
        self.sync_gex();
    }

    pub fn refresh_gex(&mut self) {
        self.stop_gex();
        self.gex.coin.clear();
        self.sync_gex();
    }

    pub fn stop_gex(&mut self) {
        self.gex.generation = self.gex.generation.wrapping_add(1);
        self.gex.stop = None;
        self.gex.loading = false;
    }

    /// Follows the active chart's coin while the panel is open, and stops
    /// following otherwise.
    pub fn sync_gex(&mut self) {
        let coin = if self.set.gex { self.gex_coin(&self.active_cell().symbol) } else { String::new() };
        if coin == self.gex.coin && (self.gex.stop.is_some() || coin.is_empty()) {
            return;
        }
        self.stop_gex();
        self.gex.coin.clone_from(&coin);
        self.gex.err.clear();
        if coin.is_empty() {
            return;
        }
        if self.gex.report.currency != coin {
            self.gex.report = GexReport::default();
        }
        self.gex.loading = true;
        let generation = self.gex.generation;
        let fetch = self.gex.fetch.clone();
        let every = match self.gex.poll_every_ms {
            0 => GEX_POLL_INTERVAL_MS,
            n => n,
        };
        let (http, post, clock) = (self.http.clone(), self.post(), self.clock.clone());
        self.gex.stop = Some(self.spawn(async move {
            loop {
                let got = match &fetch {
                    Some(fetch) => fetch(coin.clone()).await,
                    None => match tokio::time::timeout(Duration::from_secs(20), market::deribit::deribit_options(&http, &coin)).await {
                        Ok(got) => got,
                        Err(e) => Err(e.into()),
                    },
                };
                let got = got.and_then(|opts| {
                    anyhow::ensure!(!opts.is_empty(), "Deribit: no {coin} options");
                    Ok(build_gex(&coin, &opts, clock.now_ms()))
                });
                let got = got.map_err(|e| shorten(&err_text(&e), 120));
                let asked = coin.clone();
                post.post(move |m| {
                    if m.gex.generation != generation || m.gex.coin != asked {
                        return;
                    }
                    m.gex.loading = false;
                    match got {
                        Ok(report) => {
                            m.gex.report = report;
                            m.gex.err.clear();
                        }
                        Err(e) => m.gex.err = e,
                    }
                });
                if every < 0 {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(every as u64)).await;
            }
        }));
    }
}
