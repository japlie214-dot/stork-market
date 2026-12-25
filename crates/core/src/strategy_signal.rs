//! strategy_live.go's signal alerts: the webhook a strategy's signals are
//! posted to, its message and its test. It follows the strategy on the chart,
//! whether or not a run is armed, and places no order.

use chrono::{DateTime, Utc};
use rb_lang::{t, tf};
use rb_pine::StrategySignal;

use super::{DEFAULT_SIGNAL_MESSAGE, auto_order_signal_key, auto_pending_status, auto_signal_key, is_auto_pending_status, new_bar_signals};
use crate::{
    indicator::kind_of,
    model::Model,
    paper::valid_price,
    strategy_runs::{AutoHookLog, AutoOrderLog, auto_run_key, rfc3339},
    strategy_view::StrategyEntry,
};

/// A signal's time as TradingView writes it.
fn iso(ms: i64) -> String {
    DateTime::<Utc>::from_timestamp_millis(ms).map_or_else(String::new, |d| d.format("%Y-%m-%dT%H:%M:%SZ").to_string())
}

impl Model {
    /// The strategy `id` on the current chart, with what it worked out.
    fn chart_strategy(&mut self, id: i64) -> Option<StrategyEntry> {
        let ind = self.c()?.indicators.iter().find(|i| i.id == id)?.clone();
        let kind = kind_of(&ind.kind).filter(|k| k.script.is_some())?;
        self.update_series(&ind);
        let res = self.c()?.series.get(&ind.id)?.vm.as_ref()?.strategy.clone().map(std::sync::Arc::new);
        Some(StrategyEntry { ind_id: ind.id, kind, res })
    }

    /// The strategy the user picked for automatic trading, on the current
    /// chart.
    pub fn auto_strategy(&mut self) -> Option<StrategyEntry> {
        let id = self.set.auto_trade.ind_id;
        if id <= 0 { None } else { self.chart_strategy(id) }
    }

    /// The picked strategy if any, else the first one on the chart: the alert
    /// follows the chart, so it needs no armed run.
    pub fn webhook_strategy_entry(&mut self) -> Option<StrategyEntry> {
        if let Some(e) = self.auto_strategy() {
            return Some(e);
        }
        let id = self.c()?.indicators.iter().find(|i| kind_of(&i.kind).is_some_and(|k| k.script.as_ref().is_some_and(|s| s.is_strategy)))?.id;
        self.chart_strategy(id)
    }

    /// Whether the signal webhook of run `key` is on, its address and its
    /// message: the run's own frozen ones, else the settings'.
    pub fn signal_alert_settings(&self, key: &str, entry: &StrategyEntry, symbol: &str, interval: &str) -> (bool, String, String) {
        let own = |ix: usize| {
            let c = &self.run_at(ix).cfg;
            c.alert_custom.then(|| (c.signal_hook, c.signal_webhook.clone(), c.signal_message.clone()))
        };
        if let Some(v) = self.find_auto_run(key).and_then(own) {
            return v;
        }
        if entry.ind_id != 0
            && let Some(v) = self.find_auto_runs_for_chart(entry.ind_id, symbol, interval).into_iter().find_map(own)
        {
            return v;
        }
        let cfg = &self.set.auto_trade;
        (cfg.signal_hook, cfg.signal_webhook.clone(), cfg.signal_message.clone())
    }

    /// Whether a push goes out for run `key`, and why not.
    pub fn signal_hook_state(&self, key: &str) -> (bool, String) {
        let (enabled, hook, _) = self.signal_alert_settings(key, &StrategyEntry::default(), "", "");
        if !enabled {
            (false, t("Webhook 未启用"))
        } else if hook.trim().is_empty() {
            (false, t("Webhook 地址未配置"))
        } else {
            (true, String::new())
        }
    }

    /// The size the account would order, or holds, for `sig`; `None` where it
    /// cannot say, when the alert says 0 rather than the script's own size.
    pub fn signal_live_amount(&mut self, key: &str, sig: &StrategySignal, entry: &StrategyEntry, symbol: &str, interval: &str) -> Option<f64> {
        let run = self.find_auto_run(key).or_else(|| self.find_auto_runs_for_chart(entry.ind_id, symbol, interval).first().copied());
        let cfg = match run.map(|i| self.run_at(i).cfg.clone()).filter(|c| !c.account.id.is_empty()) {
            Some(c) => c,
            None => self.snapshot_auto_run_cfg(),
        };
        let broker = self.auto_broker();
        let native = broker.symbol(&cfg.account.id, symbol).ok()?;
        // An exit closes what is held, not an order of the configured size.
        if sig.kind != "entry" {
            let p = broker.positions(self, &cfg.account.id, &native).into_iter().find(|p| sig.side == 0 || p.side == sig.side)?;
            return (p.qty.abs() > 0.0).then_some(p.qty.abs());
        }
        let price = if valid_price(sig.price) { sig.price } else { 0.0 };
        broker.size(self, &cfg.account.id, &native, price, &cfg).ok().map(|v| v.0).filter(|&q| q > 0.0)
    }

    /// The message of run `key` for `sig`, its {{placeholders}} filled.
    /// `live` is the order path's own amount, which wins even when 0.
    #[allow(clippy::too_many_arguments)]
    pub fn signal_alert_message(&mut self, key: &str, sig: &StrategySignal, entry: &StrategyEntry, closed: i64, symbol: &str, interval: &str, live: Option<f64>) -> String {
        let (_, _, mut msg) = self.signal_alert_settings(key, entry, symbol, interval);
        if msg.trim().is_empty() {
            msg = DEFAULT_SIGNAL_MESSAGE.into();
        }
        if !msg.contains("{{") {
            return msg;
        }
        // an exit trades the other way
        let action = if (sig.side < 0) != (sig.kind != "entry") { "sell" } else { "buy" };
        let run = self.find_auto_run(key).or_else(|| self.find_auto_runs_for_chart(entry.ind_id, symbol, interval).first().copied());
        let mut exchange = run.map_or_else(String::new, |i| self.run_at(i).cfg.account.exchange.to_uppercase());
        if exchange.is_empty() {
            exchange = self.auto_broker().accounts(self).first().map_or_else(String::new, |a| a.exchange.to_uppercase());
        }
        let name = if entry.ind_id != 0 { t(&entry.kind.name) } else { String::new() };
        let qty = if sig.qty > 0.0 { sig.qty } else { 0.0 };
        let sl = if valid_price(sig.sl) { sig.sl } else { 0.0 };
        let tp = if valid_price(sig.tp) { sig.tp } else { 0.0 };
        let live = match live {
            Some(v) => v,
            None => self.signal_live_amount(key, sig, entry, symbol, interval).unwrap_or(0.0),
        };
        // The position after the signal, TradingView-style.
        let (mut size, mut now, mut prev, mut now_size, mut prev_size, mut live_size) = (0.0, "flat", "flat", 0.0, 0.0, 0.0);
        let side = match sig.side {
            s if s > 0 => "long",
            s if s < 0 => "short",
            _ => "flat",
        };
        if sig.kind == "entry" {
            size = sig.side as f64 * qty;
            now = side;
            now_size = size.abs();
            live_size = sig.side as f64 * live;
        } else {
            prev = side;
            prev_size = qty;
        }
        let num = |v: f64| rb_lang::go::format_float(v, 'f', -1);
        let values = [
            ("{{strategy.order.action}}", action.to_string()),
            ("{{action}}", action.to_string()),
            ("{{ticker}}", symbol.to_string()),
            ("{{exchange}}", exchange),
            ("{{interval}}", interval.to_string()),
            ("{{close}}", num(sig.price)),
            ("{{price}}", num(sig.price)),
            ("{{time}}", iso(closed)),
            ("{{timenow}}", rfc3339(self.now())),
            ("{{timestamp}}", closed.to_string()),
            ("{{strategy}}", name),
            ("{{signal}}", sig.kind.to_string()),
            ("{{id}}", sig.id.clone()),
            ("{{strategy.order.id}}", sig.id.clone()),
            ("{{live_amount}}", num(live)),
            ("{{live_position_size}}", num(live_size)),
            ("{{strategy.order.contracts}}", num(qty)),
            ("{{strategy.position_size}}", num(size)),
            ("{{strategy.market_position}}", now.to_string()),
            ("{{strategy.market_position_size}}", num(now_size)),
            ("{{strategy.prev_market_position}}", prev.to_string()),
            ("{{strategy.prev_market_position_size}}", num(prev_size)),
            ("{{sl}}", num(sl)),
            ("{{tp}}", num(tp)),
        ];
        for (from, to) in values {
            msg = msg.replace(from, &to);
        }
        msg
    }

    /// Posts one signal when the webhook is on, once per signal key, and logs
    /// it. The push's id, "" when none goes out.
    #[allow(clippy::too_many_arguments)]
    pub fn post_signal_alert(&mut self, key: &str, symbol: &str, interval: &str, entry: &StrategyEntry, sig: &StrategySignal, closed: i64, live: Option<f64>) -> String {
        let (_, url, _) = self.signal_alert_settings(key, entry, symbol, interval);
        let hook = url.trim().to_owned();
        if !self.signal_hook_state(key).0 {
            return String::new();
        }
        let id = auto_order_signal_key(key, sig);
        if self.strategy.auto.hook_seen.contains(&id) {
            return id;
        }
        let payload = self.signal_alert_message(key, sig, entry, closed, symbol, interval, live);
        let mut name = if entry.ind_id != 0 { t(&entry.kind.name) } else { String::new() };
        let logged = self.append_auto_hook(AutoHookLog {
            id: id.clone(),
            key: key.into(),
            kind: "signal".into(),
            event: format!("{} {}", sig.id, sig.kind),
            strategy: name.clone(),
            symbol: symbol.into(),
            interval: interval.into(),
            payload: payload.clone(),
            url: hook.clone(),
            ..Default::default()
        });
        if !logged {
            let ix = self.find_auto_run(key).unwrap_or(0);
            self.run_at_mut(ix).signal_msg = self.strategy.auto.hooks_err.clone();
            return String::new();
        }
        self.strategy.auto.hook_seen.insert(id.clone());
        // The alert may be the only trace of a signal no order is sent for:
        // keep a pending row in the journal the order's outcome updates.
        let run = self.find_auto_run(key);
        if name.is_empty()
            && let Some(i) = run
        {
            name = self.run_at(i).strategy.clone();
        }
        if self.auto_order_for_signal(&id).is_none_or(|o| is_auto_pending_status(&o.status)) {
            let (account, params) = run.map_or_else(Default::default, |i| {
                let c = &self.run_at(i).cfg;
                (c.account.name.clone(), crate::strategy_runs::auto_params_text(c))
            });
            self.append_auto_order(AutoOrderLog {
                key: key.into(),
                sig: id.clone(),
                strategy: name,
                signal: sig.id.clone(),
                action: super::signal_action(sig),
                symbol: symbol.into(),
                interval: interval.into(),
                account,
                params,
                status: auto_pending_status(&t("信号 Webhook 已推送，未确认自动订单")),
                hook_on: true,
                hook_id: id.clone(),
                ..Default::default()
            });
        }
        let (http, post, done) = (self.http.clone(), self.post(), id.clone());
        self.spawn(async move {
            let sent = crate::alerts::post_webhook(&http, &hook, payload).await;
            post.post(move |m| m.finish_auto_hook(&done, sent.err().map(|e| e.to_string())));
        })
        .detach();
        id
    }

    /// Whether the current cell's feed still shows the cache, not the market.
    fn cached_preview(&self) -> bool {
        self.c().and_then(|c| c.share).and_then(|f| self.feeds.get(&f)).is_some_and(|f| f.preview)
    }

    /// The open time of the current chart's newest closed bar and of the one
    /// before; `None` in a replay, or while the chart shows its cached bars.
    pub fn closed_bar_times(&mut self) -> Option<(i64, i64)> {
        if self.c()?.replay.active || self.cached_preview() {
            return None;
        }
        let bars = self.display_bars().0;
        crate::strategy_runs::closed_times(&bars, self.interval_ms(), self.now())
    }

    /// Posts one alert per newly closed bar's newest signal (Go's
    /// strategySignalHook). The cursor starts at the newest closed bar when
    /// enabled, so history is never replayed.
    pub fn strategy_signal_hook(&mut self) {
        // Cached bars raise no alert, and the live ones start a new baseline.
        if self.cached_preview() {
            self.strategy.auto.trade.signal_t = 0;
            return;
        }
        if self.c().is_none_or(|c| c.replay.active || c.replay.picking || c.indicators.is_empty()) {
            return;
        }
        // Nothing to work out while no webhook could take it.
        let global = &self.set.auto_trade;
        if !(global.signal_hook && !global.signal_webhook.trim().is_empty()) && !self.all_auto_runs().into_iter().any(|i| self.run_at(i).cfg.signal_hook) {
            self.strategy.auto.trade.signal_t = 0;
            return;
        }
        let Some(entry) = self.webhook_strategy_entry() else { return };
        let Some(res) = entry.res.clone().filter(|r| !r.signals.is_empty()) else { return };
        let Some((symbol, interval)) = self.c().map(|c| (c.symbol.clone(), c.interval.clone())) else { return };
        let run_key = auto_run_key(entry.ind_id, &symbol, &interval);
        let runs = self.find_auto_runs_for_chart(entry.ind_id, &symbol, &interval);
        // Armed runs post from the order path with the submitted amount;
        // stopped ones post here with their own template.
        let mut targets: Vec<String> = runs.iter().filter(|&&i| !self.run_at(i).on).map(|&i| self.run_at(i).key.clone()).collect();
        if runs.is_empty() {
            targets.push(run_key.clone());
        }
        let on = targets.is_empty()
            || targets.iter().any(|key| {
                let (enabled, hook, _) = self.signal_alert_settings(key, &entry, &symbol, &interval);
                enabled && !hook.trim().is_empty()
            });
        if !on {
            self.strategy.auto.trade.signal_t = 0;
            return;
        }
        let Some((closed, prev)) = self.closed_bar_times() else { return };
        let at = &mut self.strategy.auto.trade;
        // The cursor follows the chart binding, never one account's run key.
        if !at.signal_key.is_empty() && at.signal_key != run_key {
            at.signal_t = 0;
            at.signal_seen.clear();
        }
        at.signal_key = run_key;
        if at.signal_t == 0 {
            at.signal_t = closed;
            return;
        }
        if closed <= at.signal_t {
            return;
        }
        let mut fresh = new_bar_signals(&res.signals, at.signal_t, closed, prev);
        at.signal_t = closed;
        let Some(sig) = fresh.pop() else { return };
        if !at.signal_seen.insert(auto_signal_key(&sig)) {
            return;
        }
        for key in targets {
            self.post_signal_alert(&key, &symbol, &interval, &entry, &sig, closed, None);
        }
    }

    /// The signal half of the chart's history being asked again (app.go).
    pub fn resync_signal_time(&mut self) {
        let bars = self.c().map(|c| c.live().clone());
        let Some(bars) = bars else { return };
        let bars = self.display_bars_of(bars).0;
        if let Some((closed, _)) = crate::strategy_runs::closed_times(&bars, self.interval_ms(), self.now()) {
            let at = &mut self.strategy.auto.trade;
            at.signal_t = at.signal_t.max(closed);
        }
    }

    /// Renders the message a signal would post, for the dialog's test. It
    /// places no order.
    pub fn build_sim_signal_preview(&mut self) {
        if self.strategy.auto.trade.sim_kind != "exit" {
            self.strategy.auto.trade.sim_kind = "entry".into();
        }
        let Some(entry) = self.webhook_strategy_entry() else {
            let at = &mut self.strategy.auto.trade;
            at.sim_preview.clear();
            at.sim_status = t("未找到策略：请先添加一个 strategy() 策略");
            return;
        };
        let kind = if self.strategy.auto.trade.sim_kind == "exit" { "exit" } else { "entry" };
        let sig = self.sim_signal(kind, &entry);
        let (symbol, interval) = self.c().map_or_else(Default::default, |c| (c.symbol.clone(), c.interval.clone()));
        let now = self.now();
        let preview = self.signal_alert_message("", &sig, &entry, now, &symbol, &interval, None);
        let label = t(if kind == "exit" { "平仓" } else { "开仓" });
        let status = tf!("已生成%s测试消息：%s · %s · 数量 %s；接收端可能执行真实交易。", label, t(&entry.kind.name), symbol, rb_lang::go::format_float(sig.qty, 'f', -1));
        let at = &mut self.strategy.auto.trade;
        (at.sim_preview, at.sim_status) = (preview, status);
    }

    /// The test's stand-in for a signal: the strategy's newest one's id and
    /// side, at the price now and sized by the settings.
    fn sim_signal(&mut self, kind: &'static str, entry: &StrategyEntry) -> StrategySignal {
        let symbol = self.c().map_or_else(String::new, |c| c.symbol.clone());
        let price = self.quotes.get(&symbol).map(|q| q.last).filter(|&p| valid_price(p)).or_else(|| self.live_price()).unwrap_or(0.0);
        let cfg = self.snapshot_auto_run_cfg();
        let qty = self.auto_broker().size(self, &cfg.account.id, &symbol, price, &cfg).map_or(0.0, |v| v.0);
        let mut sig = StrategySignal {
            bar: 0,
            time: self.now(),
            kind,
            id: "Long".into(),
            side: 1,
            price,
            qty,
            sl: f64::NAN,
            tp: f64::NAN,
            comment: String::new(),
        };
        if let Some(s) = entry.res.as_ref().and_then(|r| r.signals.iter().rev().find(|s| (s.kind == "entry") == (kind == "entry"))) {
            (sig.id, sig.sl, sig.tp) = (s.id.clone(), s.sl, s.tp);
            if s.side != 0 {
                sig.side = s.side;
            }
        }
        sig
    }

    /// Posts the previewed message, edited or not, whether or not the alert is
    /// switched on.
    pub fn send_sim_signal(&mut self) {
        if self.strategy.auto.trade.sim_preview.trim().is_empty() {
            self.build_sim_signal_preview();
        }
        let payload = self.strategy.auto.trade.sim_preview.clone();
        if payload.trim().is_empty() {
            return;
        }
        let hook = self.set.auto_trade.signal_webhook.trim().to_owned();
        if hook.is_empty() {
            self.strategy.auto.trade.sim_status = t("请先填写信号地址");
            return;
        }
        self.strategy.auto.trade.sim_status = t("正在发送模拟信号…");
        let (http, post) = (self.http.clone(), self.post());
        self.spawn(async move {
            let sent = crate::alerts::post_webhook(&http, &hook, payload).await;
            post.post(move |m| {
                match sent {
                    Err(e) => {
                        m.strategy.auto.trade.sim_status = tf!("模拟发送失败：%s", e);
                        m.say(&tf!("模拟信号发送失败：%s", e));
                    }
                    Ok(()) => {
                        m.strategy.auto.trade.sim_status = t("模拟信号已发送到信号地址，请到接收端核对");
                        m.say(&t("模拟信号已发送"));
                    }
                }
                m.publish_ui();
            });
        })
        .detach();
    }
}
