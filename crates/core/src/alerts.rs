//! alerts.go: price and indicator alerts. Owner: markets and alerts.
//!

use std::collections::HashMap;

use rb_lang::{t, tf};
use rb_market::{self as market, Bar};
use serde::{Deserialize, Serialize};

use crate::{
    app::exchange_tag,
    cell::CellId,
    chart::{decimals, format_price, format_volume, interval_of},
    indicator::{IndKind, Series, kind_of, tv_period},
    model::Model,
    style::{Choice, opt},
};

fn no(v: &bool) -> bool {
    !*v
}
fn zero(v: &i64) -> bool {
    *v == 0
}

/// Watches a market's price cross `price`, or an indicator's plot or
/// alertcondition fire on its chart. `once`, it stops watching when it fires;
/// otherwise it fires again on the next crossing a minute or more later (or on
/// the next bar for an indicator condition). `note` is its message,
/// TradingView's {{placeholders}} filled in as it fires; it tells on the chart
/// and the desktop unless `no_toast` or `no_desktop`, and POSTs the message to
/// `webhook` when set. It stops watching at `expires_at`, Unix ms, when set.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PriceAlert {
    pub id: i64,
    pub symbol: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub interval: String,
    pub price: f64,
    /// "cross", "up", "down", "cond", "call".
    pub cond: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub ind_kind: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub ind_params: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub ind_source: String,
    #[serde(skip_serializing_if = "zero")]
    pub ind_item: i64,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub ind_label: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub note: String,
    #[serde(skip_serializing_if = "no")]
    pub no_toast: bool,
    #[serde(skip_serializing_if = "no")]
    pub no_desktop: bool,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub webhook: String,
    /// Why the last POST failed.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub webhook_err: String,
    #[serde(skip_serializing_if = "zero")]
    pub expires_at: i64,
    pub once: bool,
    pub active: bool,
    /// Unix ms, the last time it fired.
    #[serde(skip_serializing_if = "zero")]
    pub triggered_at: i64,
    #[serde(rename = "lastBarT", skip_serializing_if = "zero")]
    pub last_bar_t: i64,
}

pub const ALERT_CONDS: [Choice; 4] = [opt("cross", "穿过"), opt("up", "上穿"), opt("down", "下穿"), opt("liq", "大额爆仓 ≥")];
/// Keeps an alert that fires every time from firing again while the price
/// hovers about its level.
pub const ALERT_COOLDOWN_MS: i64 = 60_000;
pub const ALERT_PLACEHOLDERS: &str = "{{ticker}} {{exchange}} {{close}} {{price}} {{interval}} {{time}} {{timenow}} {{condition}}";
pub const ALERT_EXPIRIES: [Choice; 4] = [opt("", "永不过期"), opt("1d", "24 小时后"), opt("7d", "7 天后"), opt("30d", "30 天后")];
pub const ALERT_EXPIRY_DAYS: [(&str, i64); 3] = [("1d", 1), ("7d", 7), ("30d", 30)];

impl PriceAlert {
    pub fn valid(&self) -> bool {
        if self.symbol.is_empty() {
            return false;
        }
        let known = ALERT_CONDS.iter().any(|o| o.key == self.cond);
        if !self.ind_kind.is_empty() {
            if self.cond == "cond" || self.cond == "call" {
                return true;
            }
            return self.price.is_finite() && known;
        }
        self.price > 0.0 && !self.price.is_infinite() && known
    }
}

pub fn max_alert_id(alerts: &[PriceAlert]) -> i64 {
    alerts.iter().map(|a| a.id).max().unwrap_or(0).max(0)
}

/// The alerts dialog's form for a new one, or for alert `edit_id`'s, as typed.
/// Its channels stay from one alert to the next.
#[derive(Debug, Clone, Default)]
pub struct AlertForm {
    pub symbol: String,
    pub target: String,
    pub cond: String,
    pub price: String,
    pub note: String,
    /// Fires every time, not once.
    pub repeat: bool,
    pub no_toast: bool,
    pub no_desktop: bool,
    pub hook: bool,
    pub webhook: String,
    /// A key of [`ALERT_EXPIRIES`], or "keep" the alert's own.
    pub expiry: String,
    pub edit_id: i64,
    pub err: String,
    pub focus: bool,
}

/// The ⊕ by the price axis: the chart it is on, where on it, at what price,
/// whether the pointer is on it and whether its menu is open.
#[derive(Debug, Clone, Default)]
pub struct PlusState {
    pub cell: Option<CellId>,
    pub y: f32,
    pub price: f64,
    pub hovered: bool,
    pub menu: bool,
}

#[derive(Default)]
pub struct AlertsState {
    /// The dialog is open.
    pub open: bool,
    pub form: AlertForm,
    pub plus: PlusState,
    /// Each market's last price heard, for telling a crossing.
    pub prev: HashMap<String, f64>,
    pub ind_prev: HashMap<i64, f64>,
    pub ind_seen: HashMap<i64, bool>,
    pub evaluated: Vec<PriceAlert>,
    pub ind_series: HashMap<i64, Series>,
    /// The last alert's ID.
    pub id: i64,
}

/// A number's whole part with a comma between each three digits.
pub(crate) fn commas(s: &str) -> String {
    let (sign, s) = s.strip_prefix('-').map_or(("", s), |r| ("-", r));
    let end = s.find('.').unwrap_or(s.len());
    let mut out = String::from(sign);
    for (i, c) in s[..end].chars().enumerate() {
        if i > 0 && (end - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out + &s[end..]
}

/// An indicator alert's parameters as kept: "20,2".
pub fn decode_ind_params(s: &str) -> Vec<f64> {
    s.split(',').filter_map(|p| p.parse().ok()).collect()
}

fn parse_amount(s: &str) -> Option<f64> {
    s.trim().replace(',', "").parse::<f64>().ok().filter(|v| v.is_finite())
}

impl PriceAlert {
    pub fn expired(&self, now_ms: i64) -> bool {
        self.expires_at > 0 && now_ms >= self.expires_at
    }

    /// Whether the price moving from `prev` to `cur` goes through the level
    /// the way the alert watches for.
    pub fn crossed(&self, prev: f64, cur: f64) -> bool {
        let up = prev < self.price && cur >= self.price;
        let down = prev > self.price && cur <= self.price;
        match self.cond.as_str() {
            "up" => up,
            "down" => down,
            _ => up || down,
        }
    }
}

impl AlertForm {
    /// Puts what the form says of every alert into `al`, or says what is wrong.
    pub fn fill(&mut self, al: &mut PriceAlert, now_ms: i64) -> bool {
        al.note = self.note.trim().to_owned();
        al.once = !self.repeat;
        al.no_toast = self.no_toast;
        al.no_desktop = self.no_desktop;
        let mut hook = String::new();
        if self.hook {
            hook = self.webhook.trim().to_owned();
            let lower = hook.to_ascii_lowercase();
            let rest = lower.strip_prefix("http://").or_else(|| lower.strip_prefix("https://"));
            if rest.is_none_or(|r| r.is_empty() || r.starts_with('/') || r.contains(char::is_whitespace)) {
                self.err = t("Webhook 地址要是 http:// 或 https:// 开头的网址");
                return false;
            }
        }
        if hook != al.webhook {
            al.webhook = hook;
            al.webhook_err.clear();
        }
        if self.expiry != "keep" {
            let days = ALERT_EXPIRY_DAYS.iter().find(|d| d.0 == self.expiry).map_or(0, |d| d.1);
            al.expires_at = if days > 0 { now_ms + days * 86_400_000 } else { 0 };
        }
        true
    }
}

impl Model {
    /// The markets of the alerts still watching, once each.
    pub fn active_alert_symbols(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for al in &self.set.alerts {
            if al.active && !out.contains(&al.symbol) {
                out.push(al.symbol.clone());
            }
        }
        out
    }

    /// Go's `a.notify`: a word in the window for a moment.
    pub fn say(&mut self, text: &str) {
        let at = self.now();
        self.custom.notices.push(crate::custom::Notice { text: text.into(), edit: String::new(), at });
        let n = self.custom.notices.len();
        self.custom.notices.drain(..n.saturating_sub(3));
        self.publish_ui();
    }

    pub fn active_alert_count(&self) -> usize {
        self.set.alerts.iter().filter(|a| a.active).count()
    }

    /// Forgets the values of indicator alerts that changed or went: edits and
    /// imported settings replace them.
    pub fn sync_indicator_alerts(&mut self) {
        if self.alerts.evaluated == self.set.alerts {
            return;
        }
        let old = std::mem::replace(&mut self.alerts.evaluated, self.set.alerts.clone());
        for al in old {
            let kept = self.set.alerts.iter().any(|a| a.active && !a.ind_kind.is_empty() && *a == al);
            if !kept {
                self.drop_indicator_alert(al.id);
            }
        }
    }

    fn drop_indicator_alert(&mut self, id: i64) {
        self.alerts.ind_series.remove(&id);
        self.alerts.ind_prev.remove(&id);
        self.alerts.ind_seen.remove(&id);
    }

    /// Brings the values alert `al` watches up to `bars`. A script's
    /// request.security starts and reads the same feeds as on the chart.
    /// PORT-GAP: its chart colors are the theme's default, as on the chart.
    pub fn eval_ind_alert_series(&mut self, al: &PriceAlert, kind: &IndKind, bars: &[Bar], closed: bool) -> &Series {
        self.sync_indicator_alerts();
        let mut env = rb_pine::Env::default();
        let mut key = String::new();
        let mut asks = None;
        if kind.script.is_some() {
            let interval = if al.interval.is_empty() { self.c().map_or("", |c| c.interval.as_str()) } else { al.interval.as_str() };
            let ms = interval_of(interval).map_or(0, |iv| iv.ms);
            let tick = self.tick(&al.symbol);
            env.tick = tick;
            env.ticker = al.symbol.as_str().into();
            env.interval_ms = ms;
            env.period = tv_period(ms).into();
            env.day_of = Some(std::sync::Arc::new(|t: i64| t - t.rem_euclid(86_400_000)));
            env.last_closed = closed;
            if let Some(inst) = market::instrument_of(&al.symbol) {
                env.loc = rb_pine::Zone::Tz(inst.loc.unwrap_or(if inst.future { chrono_tz::America::Chicago } else { chrono_tz::America::New_York }));
                env.day_of = Some(std::sync::Arc::new(move |t| inst.session_start(t)));
            }
            let (security, asked) = self.security_source(None);
            (env.security, asks) = (Some(security), Some(asked));
            key = format!("{} {ms} {tick} {closed} {}", al.symbol, self.sec.rev);
        }
        let s = self.alerts.ind_series.entry(al.id).or_insert_with(|| Series { params: decode_ind_params(&al.ind_params), ..Default::default() });
        let params = s.params.clone();
        s.update(kind, &params, &al.ind_source, bars, 1, env, &key, None);
        if let Some(asks) = asks {
            self.security_take(&asks);
        }
        &self.alerts.ind_series[&al.id]
    }

    fn seed_one_indicator_alert(&mut self, al: &PriceAlert, bars: &[Bar]) {
        if bars.is_empty() {
            return;
        }
        let Some(kind) = kind_of(&al.ind_kind).filter(|k| k.broken.is_empty()) else { return };
        let v = self.eval_ind_alert_series(al, &kind, bars, false).at(al.ind_item as usize, bars.len() as i64 - 1);
        self.alerts.ind_seen.insert(al.id, true);
        if al.cond != "cond" && al.cond != "call" {
            self.alerts.ind_prev.insert(al.id, v);
        }
    }

    fn watches(al: &PriceAlert, sym: &str, interval: &str) -> bool {
        al.active && !al.ind_kind.is_empty() && al.symbol == sym && (al.interval.is_empty() || al.interval == interval)
    }

    pub fn seed_indicator_alerts(&mut self, sym: &str, interval: &str, bars: &[Bar]) {
        let watching: Vec<PriceAlert> = self.set.alerts.iter().filter(|al| Self::watches(al, sym, interval)).cloned().collect();
        for al in watching {
            self.seed_one_indicator_alert(&al, bars);
        }
    }

    pub fn check_indicator_alerts(&mut self, sym: &str, interval: &str, bars: &[Bar], closed: bool) {
        let Some(&bar) = bars.last() else { return };
        let (last, bar_t) = (bars.len() - 1, bar.t);
        let now = self.now();
        let mut changed = self.expire_alerts(now);
        let watching: Vec<PriceAlert> = self.set.alerts.iter().filter(|al| Self::watches(al, sym, interval)).cloned().collect();
        for al in watching {
            let Some(kind) = kind_of(&al.ind_kind).filter(|k| k.broken.is_empty()) else { continue };
            let item = al.ind_item as usize;
            let seen = self.alerts.ind_seen.insert(al.id, true).unwrap_or(false);
            let (mut triggered, mut extra) = (false, String::new());
            let prev = self.alerts.ind_prev.get(&al.id).copied();
            let s = self.eval_ind_alert_series(&al, &kind, bars, closed);
            let cur = s.at(item, last as i64);
            if !seen {
                if al.cond != "cond" && al.cond != "call" {
                    self.alerts.ind_prev.insert(al.id, cur);
                }
                continue;
            }
            match al.cond.as_str() {
                "cond" => {
                    let holds = s.vm.as_ref().and_then(|vm| vm.alert_vals.get(item)).and_then(|v| v.get(last)).is_some_and(|&v| v != 0.0 && !v.is_nan());
                    if holds && al.last_bar_t != bar_t {
                        triggered = true;
                        if let Some(c) = kind.script.as_ref().and_then(|sc| sc.alerts.get(item)) {
                            extra = c.message.clone();
                        }
                    }
                }
                "call" => {
                    if let Some(call) = s.vm.as_ref().and_then(|vm| vm.alert_calls.last())
                        && call.bar == last
                        && (!call.close_only || closed)
                        && al.last_bar_t != bar_t
                    {
                        (triggered, extra) = (true, call.message.to_string());
                    }
                }
                _ => {
                    self.alerts.ind_prev.insert(al.id, cur);
                    triggered = prev.is_some_and(|p| !p.is_nan() && !cur.is_nan() && p != cur && al.crossed(p, cur))
                        && (al.once || al.triggered_at == 0 || now - al.triggered_at >= ALERT_COOLDOWN_MS);
                }
            }
            if !triggered {
                continue;
            }
            let Some(a) = self.set.alerts.iter_mut().find(|a| a.id == al.id) else { continue };
            (a.triggered_at, a.last_bar_t) = (now, bar_t);
            if a.once {
                a.active = false;
            }
            let a = a.clone();
            if a.once {
                self.drop_indicator_alert(a.id);
            }
            changed = true;
            self.fire_alert(&a, bar.c, bar_t, &extra, now);
        }
        if changed {
            self.publish_ui();
            self.save();
        }
    }

    /// Hears `sym`'s newest price and fires the alerts it crossed since the one
    /// before. The first price heard of a market only sets where it is.
    pub fn check_alerts(&mut self, sym: &str, price: f64) {
        if price <= 0.0 {
            return;
        }
        let Some(prev) = self.alerts.prev.insert(sym.to_owned(), price) else { return };
        if prev == price {
            return;
        }
        let now = self.now();
        let mut changed = self.expire_alerts(now);
        let mut fired = Vec::new();
        for al in &mut self.set.alerts {
            if !al.active || !al.ind_kind.is_empty() || al.cond == "liq" || al.symbol != sym || !al.crossed(prev, price) {
                continue;
            }
            if !al.once && al.triggered_at > 0 && now - al.triggered_at < ALERT_COOLDOWN_MS {
                continue;
            }
            al.triggered_at = now;
            if al.once {
                al.active = false;
            }
            fired.push(al.clone());
        }
        changed |= !fired.is_empty();
        for al in fired {
            self.fire_alert(&al, price, 0, "", now);
        }
        if changed {
            self.publish_ui();
            self.save();
        }
    }

    /// Stops the alerts whose time is up; whether any.
    pub fn expire_alerts(&mut self, now_ms: i64) -> bool {
        let mut changed = false;
        for al in &mut self.set.alerts {
            if al.active && al.expired(now_ms) {
                al.active = false;
                changed = true;
            }
        }
        changed
    }

    /// Tells that `al` fired: on the chart, on the desktop and to its webhook,
    /// as it says.
    pub fn fire_alert(&mut self, al: &PriceAlert, close: f64, bar_t: i64, script_msg: &str, now_ms: i64) {
        let text = tf!("警报触发：%s", self.alert_text(al));
        let note = if al.note.is_empty() { script_msg } else { &al.note };
        let msg = self.alert_message(al, note, close, bar_t, now_ms);
        if !al.no_toast {
            let mut toast = text.clone();
            if !msg.is_empty() {
                toast += " · ";
                toast += &msg.split_whitespace().collect::<Vec<_>>().join(" ");
            }
            self.say(&toast);
        }
        if !al.no_desktop {
            let body = if msg.is_empty() { text.clone() } else { format!("{text}\n{msg}") };
            self.host.notify(&t("OpenBar 价格警报"), &body);
        }
        if !al.webhook.is_empty() {
            let (id, hook) = (al.id, al.webhook.clone());
            let body = if msg.is_empty() { text } else { msg };
            let (http, post) = (self.http.clone(), self.post());
            self.spawn(async move {
                let res = post_webhook(&http, &hook, body).await;
                post.post(move |m| m.webhook_sent(id, res.err()));
            })
            .detach();
        }
    }

    /// `msg` with TradingView's placeholders filled in.
    pub fn alert_message(&self, al: &PriceAlert, msg: &str, close: f64, bar_t: i64, now_ms: i64) -> String {
        if !msg.contains("{{") {
            return msg.to_owned();
        }
        let mut interval = if al.interval.is_empty() { self.c().map_or(String::new(), |c| c.interval.clone()) } else { al.interval.clone() };
        if let Some(iv) = interval_of(&interval) {
            interval = tv_period_of(iv.ms);
        }
        let rfc = |ms: i64| chrono::DateTime::from_timestamp_millis(ms).unwrap_or_default().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
        let price = if al.cond == "cond" || al.cond == "call" {
            self.alert_price(&al.symbol, close)
        } else if al.ind_kind.is_empty() {
            self.alert_price(&al.symbol, al.price)
        } else {
            rb_lang::go::format_float(al.price, 'f', -1)
        };
        [
            ("{{ticker}}", self.ticker_name(&al.symbol)),
            ("{{exchange}}", exchange_name(&al.symbol)),
            ("{{close}}", self.alert_price(&al.symbol, close)),
            ("{{price}}", price),
            ("{{interval}}", interval),
            ("{{time}}", rfc(if bar_t > 0 { bar_t } else { now_ms })),
            ("{{timenow}}", rfc(now_ms)),
            ("{{condition}}", self.alert_text(al)),
        ]
        .into_iter()
        .fold(msg.to_owned(), |s, (k, v)| s.replace(k, &v))
    }

    pub(crate) fn alert_price(&self, sym: &str, p: f64) -> String {
        let tick = self.tick(sym);
        if tick > 0.0 { format_price(p, decimals(tick)) } else { rb_lang::go::format_float(p, 'f', -1) }
    }

    /// Keeps how alert `id`'s POST went, and says when it failed.
    pub fn webhook_sent(&mut self, id: i64, err: Option<anyhow::Error>) {
        if !self.set.alerts.iter().any(|a| a.id == id) {
            return;
        }
        let why = err.map_or(String::new(), |e| e.to_string());
        if !why.is_empty() {
            self.say(&tf!("警报的 Webhook 没发出去：%s", why));
        }
        if let Some(al) = self.set.alerts.iter_mut().find(|a| a.id == id)
            && al.webhook_err != why
        {
            al.webhook_err = why;
            self.save();
        }
    }

    /// What an alert watches for: BTCUSDT 上穿 85,000.00.
    pub fn alert_text(&self, al: &PriceAlert) -> String {
        let cond = ALERT_CONDS.iter().find(|o| o.key == al.cond).map_or(String::new(), |o| t(o.label));
        let name = self.alert_name(&al.symbol);
        if !al.ind_kind.is_empty() {
            if al.cond == "cond" || al.cond == "call" {
                return format!("{name} · {}", al.ind_label);
            }
            return format!("{name} · {} {cond} {}", al.ind_label, rb_lang::go::format_float(al.price, 'f', -1));
        }
        format!("{name} {cond} {}", self.alert_level(al))
    }

    /// The level a price alert watches: a price, or a liquidation's notional.
    pub fn alert_level(&self, al: &PriceAlert) -> String {
        if al.cond == "liq" {
            return format!("${}", format_volume(al.price));
        }
        commas(&self.alert_price(&al.symbol, al.price))
    }

    /// A market as TradingView's {{ticker}} names it.
    pub fn ticker_name(&self, sym: &str) -> String {
        let (base, quote) = self.names(sym);
        let perp = if market::is_perp(sym) { ".P" } else { "" };
        format!("{base}{quote}{perp}")
    }

    /// A market's ticker, and the exchange but for Binance.
    pub fn alert_name(&self, sym: &str) -> String {
        let mut name = self.ticker_name(sym);
        let tag = exchange_tag(sym);
        if !tag.is_empty() {
            name += " ";
            name += tag;
        }
        name
    }

    /// What an alert on `sym` can watch, (key, label): its price, and on the
    /// chart's market the plots and alert conditions of its indicators.
    pub fn alert_targets(&self, sym: &str) -> Vec<(String, String)> {
        let mut out = vec![("price".to_string(), t("最新价"))];
        if crate::derivs::binance_perp(sym) {
            out.push(("liq".to_string(), t("大额爆仓")));
        }
        let Some(c) = self.c().filter(|c| c.symbol == sym) else { return out };
        for ind in &c.indicators {
            let Some(kind) = kind_of(&ind.kind).filter(|k| k.broken.is_empty() && k.key != "vpvr") else { continue };
            if let Some(script) = &kind.script {
                for (j, ac) in script.alerts.iter().enumerate() {
                    out.push((format!("cond:{}:{j}", ind.id), format!("{} · {}", kind.short, t(&ac.title))));
                }
                if script.has_alert_call {
                    out.push((format!("call:{}", ind.id), format!("{} · {}", kind.short, t("脚本警报"))));
                }
            }
            for (j, plot) in kind.plots.iter().enumerate().filter(|p| !p.1.hidden) {
                out.push((format!("plot:{}:{j}", ind.id), format!("{} · {}", kind.short, t(&plot.name))));
            }
        }
        out
    }

    /// Takes a target of `alert_targets` into the form, with what it is at.
    pub fn pick_alert_target(&mut self, target: &str) {
        self.publish_ui();
        self.alerts.form.target = target.into();
        self.alerts.form.err.clear();
        if target == "liq" {
            self.alerts.form.price = (rb_deriv::LARGE_LIQUIDATION as i64).to_string();
            return;
        }
        if target == "price" || target.is_empty() {
            self.alerts.form.target = "price".into();
            if let Some(p) = self.c().and_then(|c| c.bars.last()).map(|b| b.c) {
                let sym = self.alerts.form.symbol.clone();
                self.alerts.form.price = self.form_price(&sym, p);
            }
            return;
        }
        let mut parts = target.splitn(3, ':');
        let tag = parts.next().unwrap_or_default();
        let id: i64 = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
        let item: usize = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
        let found = self.c().and_then(|c| c.indicators.iter().find(|i| i.id == id)).cloned();
        let Some((ind, kind)) = found.and_then(|i| kind_of(&i.kind).map(|k| (i, k))) else {
            self.alerts.form.target = "price".into();
            return;
        };
        match tag {
            "cond" => {
                if let Some(c) = kind.script.as_ref().and_then(|s| s.alerts.get(item))
                    && self.alerts.form.note.is_empty()
                {
                    self.alerts.form.note = c.message.clone();
                }
            }
            "plot" => {
                self.update_series(&ind);
                let n = self.display_bars().0.len() as i64;
                let v = self.c().and_then(|c| c.series.get(&ind.id)).map_or(f64::NAN, |s| s.at(item, n - 1));
                if v.is_finite() {
                    self.alerts.form.price = self.alert_value_text(&kind, v);
                }
            }
            _ => {}
        }
    }

    /// A plot's value as its indicator writes it.
    pub fn alert_value_text(&self, kind: &IndKind, v: f64) -> String {
        match kind.decimals {
            -2 => format_volume(v),
            -1 => format_price(v, self.chart_decimals(v)),
            -3 => format_price(v, crate::chart::auto_decimals(v).min(8)),
            d => format_price(v, d),
        }
    }

    /// Opens the alerts for indicator `id` of the current chart.
    pub fn open_indicator_alert(&mut self, id: i64) {
        self.open_alerts(0.0);
        let (cond, call, plot) = (format!("cond:{id}:"), format!("call:{id}"), format!("plot:{id}:"));
        let sym = self.c().map_or_else(String::new, |c| c.symbol.clone());
        let target = self.alert_targets(&sym).into_iter().map(|o| o.0).find(|k| k.starts_with(&cond) || *k == call || k.starts_with(&plot));
        if let Some(target) = target {
            self.pick_alert_target(&target);
        }
        self.publish_ui();
    }

    /// Changes the alerts and saves them, following the prices of the markets
    /// they watch now.
    pub fn change_alerts(&mut self, f: impl FnOnce(&mut Vec<PriceAlert>)) {
        let before = self.quoted_symbols();
        f(&mut self.set.alerts);
        self.save();
        if before != self.quoted_symbols() {
            self.watch_quotes();
        }
        self.publish_ui();
    }

    pub fn add_alert(&mut self, mut al: PriceAlert) {
        self.alerts.id = self.alerts.id.max(max_alert_id(&self.set.alerts)) + 1;
        al.id = self.alerts.id;
        al.active = true;
        al.triggered_at = 0;
        let current = self.c().filter(|c| !al.ind_kind.is_empty() && c.symbol == al.symbol && (al.interval.is_empty() || c.interval == al.interval)).map(|c| c.bars.clone());
        if let Some(bars) = current {
            self.seed_one_indicator_alert(&al, &bars);
        }
        let said = tf!("已添加警报：%s", self.alert_text(&al));
        self.change_alerts(|all| all.push(al));
        self.say(&said);
    }

    /// The last price of the market, its step's decimals.
    fn form_price(&self, sym: &str, p: f64) -> String {
        let tick = self.tick(sym);
        let p = if tick > 0.0 { (p / tick).round() * tick } else { p };
        self.alert_price(sym, p)
    }

    /// Opens the alerts, the form for one on the chart's market at `price`, or
    /// at its last price for 0.
    pub fn open_alerts(&mut self, mut price: f64) {
        let (sym, last) = self.c().map_or((String::new(), 0.0), |c| (c.symbol.clone(), c.bars.last().map_or(0.0, |b| b.c)));
        if price <= 0.0 {
            price = last;
        }
        let text = if price > 0.0 { self.form_price(&sym, price) } else { String::new() };
        let f = std::mem::take(&mut self.alerts.form);
        self.alerts.form = AlertForm {
            symbol: sym,
            target: "price".into(),
            cond: if f.cond.is_empty() { "cross".into() } else { f.cond },
            repeat: f.repeat,
            price: text,
            focus: true,
            no_toast: f.no_toast,
            no_desktop: f.no_desktop,
            hook: f.hook,
            webhook: f.webhook,
            ..Default::default()
        };
        self.alerts.open = true;
        self.publish_ui();
    }

    /// Opens the alerts with alert `id` in the form, to change.
    pub fn edit_alert(&mut self, id: i64) {
        let Some(al) = self.set.alerts.iter().find(|a| a.id == id).cloned() else { return };
        let webhook = if al.webhook.is_empty() { self.alerts.form.webhook.clone() } else { al.webhook.clone() };
        let price = if al.cond == "liq" || !al.ind_kind.is_empty() {
            rb_lang::go::format_float(al.price, 'f', -1)
        } else {
            self.alert_price(&al.symbol, al.price)
        };
        self.alerts.form = AlertForm {
            symbol: al.symbol.clone(),
            target: if al.cond == "liq" { "liq".into() } else { "price".into() },
            cond: if al.cond.is_empty() { "cross".into() } else { al.cond.clone() },
            price,
            repeat: !al.once,
            note: al.note.clone(),
            no_toast: al.no_toast,
            no_desktop: al.no_desktop,
            hook: !al.webhook.is_empty(),
            webhook,
            expiry: if al.expires_at > 0 { "keep".into() } else { String::new() },
            edit_id: al.id,
            focus: true,
            err: String::new(),
        };
        self.alerts.open = true;
        self.publish_ui();
    }

    /// Makes `al` watch the indicator the form's target names, if one.
    fn indicator_target(&self, f: &AlertForm, al: &mut PriceAlert) {
        let mut parts = f.target.splitn(3, ':');
        let tag = parts.next().unwrap_or_default();
        let id: i64 = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
        let item: usize = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
        let Some(c) = self.c() else { return };
        let Some(ind) = c.indicators.iter().find(|i| i.id == id) else { return };
        let Some(kind) = kind_of(&ind.kind) else { return };
        let what = match tag {
            "cond" => {
                al.cond = "cond".into();
                kind.script.as_ref().and_then(|s| s.alerts.get(item)).map(|a| t(&a.title))
            }
            "call" => {
                al.cond = "call".into();
                Some(t("脚本警报"))
            }
            "plot" => kind.plots.get(item).map(|p| t(&p.name)),
            _ => return,
        };
        al.ind_kind = ind.kind.clone();
        al.ind_params = ind.params.iter().map(|&v| rb_lang::go::format_float(v, 'g', -1)).collect::<Vec<_>>().join(",");
        al.ind_source = ind.source.clone();
        al.ind_item = item as i64;
        al.interval = c.interval.clone();
        al.ind_label = format!("{} · {}", kind.short, what.unwrap_or_default());
    }

    /// Keeps the alert the form says, or says what is wrong with it.
    pub fn submit_alert(&mut self) {
        let mut f = std::mem::take(&mut self.alerts.form);
        let now = self.now();
        let edited = self.set.alerts.iter().find(|a| f.edit_id != 0 && a.id == f.edit_id).cloned();
        let new = edited.is_none();
        let mut al = edited.unwrap_or_else(|| PriceAlert {
            symbol: f.symbol.clone(),
            cond: if f.target == "liq" { "liq".into() } else { f.cond.clone() },
            ..Default::default()
        });
        if new {
            self.indicator_target(&f, &mut al);
            if al.ind_kind.is_empty() && !matches!(f.target.as_str(), "" | "price" | "liq") {
                f.err = t("指标已不在图表上");
                self.alerts.form = f;
                return;
            }
        }
        self.publish_ui();
        if al.cond != "cond" && al.cond != "call" {
            let price = parse_amount(&f.price);
            let ok = price.filter(|&p| !al.ind_kind.is_empty() || p > 0.0);
            let Some(p) = ok else {
                f.err = t(if al.cond == "liq" {
                    "金额要是大于 0 的数字"
                } else if al.ind_kind.is_empty() {
                    "价格要是大于 0 的数字"
                } else {
                    "请输入有效的数值"
                });
                self.alerts.form = f;
                return;
            };
            al.price = p;
            if al.cond != "liq" {
                al.cond = f.cond.clone();
            }
        }
        if !f.fill(&mut al, now) {
            self.alerts.form = f;
            return;
        }
        f.err.clear();
        if new {
            self.alerts.form = AlertForm { note: String::new(), edit_id: 0, ..f };
            self.add_alert(al);
            return;
        }
        if al.expired(now) {
            al.expires_at = 0; // saved past its time: open-ended, as resuming does
        }
        al.active = true;
        let said = tf!("已更新警报：%s", self.alert_text(&al));
        self.change_alerts(|all| {
            if let Some(a) = all.iter_mut().find(|a| a.id == al.id) {
                *a = al;
            }
        });
        self.say(&said);
        self.alerts.form = f;
        self.open_alerts(0.0);
    }

    /// Pauses alert `id`, or resumes it.
    pub fn toggle_alert(&mut self, id: i64) {
        let now = self.now();
        self.change_alerts(|all| {
            if let Some(a) = all.iter_mut().find(|a| a.id == id) {
                a.active = !a.active;
                if a.active && a.expired(now) {
                    a.expires_at = 0; // resumed past its time: open-ended
                }
            }
        });
    }

    pub fn delete_alert(&mut self, id: i64) {
        self.change_alerts(|all| all.retain(|a| a.id != id));
    }
}

/// Where `sym` trades: Binance, Bybit, Cboe.
fn exchange_name(sym: &str) -> String {
    let tag = exchange_tag(sym);
    if !tag.is_empty() {
        return tag.into();
    }
    if let Some(ex) = market::exchange_of(sym) {
        return ex.name.into();
    }
    market::instrument_of(sym).map_or(String::new(), |i| i.venue.to_string())
}

/// A bar size as TradingView's {{interval}} writes it: 60, 1D, 1W.
fn tv_period_of(ms: i64) -> String {
    const DAY: i64 = 86_400_000;
    if ms >= 28 * DAY {
        format!("{}M", ms / (28 * DAY))
    } else if ms >= 7 * DAY {
        format!("{}W", ms / (7 * DAY))
    } else if ms >= DAY {
        format!("{}D", ms / DAY)
    } else if ms >= 60_000 {
        format!("{}", ms / 60_000)
    } else {
        format!("{}S", ms / 1000)
    }
}

/// POSTs `msg` as JSON when it is a JSON object or array, as TradingView does,
/// else as plain text. Errors never carry the URL, which may hold a token.
pub async fn post_webhook(http: &rb_net::Http, hook: &str, msg: String) -> anyhow::Result<()> {
    let text = msg.trim();
    let json = (text.starts_with('{') || text.starts_with('[')) && serde_json::from_str::<serde_json::Value>(text).is_ok();
    let kind = if json { "application/json; charset=utf-8" } else { "text/plain; charset=utf-8" };
    let req = rb_net::Request::post(hook, msg.into_bytes()).header("Content-Type", kind).timeout(std::time::Duration::from_secs(15));
    let resp = http.send(req).await.map_err(|e| match e {
        // Go's words for it.
        rb_net::NetError::Timeout => anyhow::anyhow!("Client.Timeout exceeded while awaiting headers"),
        e => anyhow::anyhow!(e.to_string().replace(hook, "webhook")),
    })?;
    let status = resp.status;
    let reason = hyper::StatusCode::from_u16(status).ok().and_then(|s| s.canonical_reason()).unwrap_or_default();
    anyhow::ensure!((200..300).contains(&status), "HTTP {status} {reason}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::FakeHost;

    fn model() -> (Model, FakeHost) {
        let mut m = Model::test();
        let host = FakeHost::default();
        m.host = Box::new(host.clone());
        (m, host)
    }

    #[test]
    fn a_price_alert_fires_on_the_crossing() {
        let (mut m, host) = model();
        m.open_alerts(100.0);
        m.alerts.form.note = "{{ticker}} {{price}}".into();
        m.submit_alert();
        assert_eq!(m.set.alerts.len(), 1);
        m.check_alerts("BTCUSDT", 99.0);
        assert!(m.set.alerts[0].active);
        m.check_alerts("BTCUSDT", 101.0);
        assert!(!m.set.alerts[0].active && m.set.alerts[0].triggered_at > 0);
        let log = host.log.lock();
        assert!(log.notifications.iter().any(|n| n.1.contains("BTCUSDT 100")), "{:?}", log.notifications);
        assert!(m.custom.notices.iter().any(|n| n.text.contains("BTC")));
    }

    #[test]
    fn the_form_says_what_is_wrong() {
        let (mut m, _) = model();
        m.open_alerts(100.0);
        m.alerts.form.price = "-1".into();
        m.submit_alert();
        assert!(m.set.alerts.is_empty() && !m.alerts.form.err.is_empty());
        m.alerts.form.price = "1,000".into();
        m.alerts.form.hook = true;
        m.alerts.form.webhook = "ftp://x".into();
        m.submit_alert();
        assert!(m.set.alerts.is_empty());
        m.alerts.form.hook = false;
        m.submit_alert();
        assert_eq!(m.set.alerts[0].price, 1000.0);
    }
}
