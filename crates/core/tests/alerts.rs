//! alerts_test.go, without the dialog's widgets.

use std::{sync::Arc, time::Duration};

use parking_lot::Mutex;
use rb_core::{
    Model,
    alerts::{ALERT_PLACEHOLDERS, PriceAlert},
    host::FakeHost,
    indicator::kind_of,
    scripts::script_kind,
    settings::{load_settings, parse_settings},
    spawn::Spawner,
};
use rb_net::{NetError, Response, Stub};

/// A test app that keeps its settings, its desktop notices heard.
fn saved_app() -> (Model, FakeHost, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let mut m = Model::test();
    m.file = dir.path().join("settings.json");
    let host = FakeHost::default();
    m.host = Box::new(host.clone());
    (m, host, dir)
}

fn desktop(host: &FakeHost) -> Vec<String> {
    host.log.lock().notifications.iter().map(|n| n.1.clone()).collect()
}

fn noticed(m: &Model, s: &str) -> bool {
    m.custom.notices.iter().any(|n| n.text.contains(s))
}

fn price_alert(price: f64, cond: &str) -> PriceAlert {
    PriceAlert { symbol: "ETHUSDT".into(), price, cond: cond.into(), ..Default::default() }
}

#[test]
fn series_bar_confirmation() {
    let mut a = Model::test();
    let script = rb_pine::compile("indicator(\"confirmation\")\nplot(barstate.isconfirmed ? close : 0)").unwrap();
    let kind = script_kind("confirmation", script, "", "");
    let c = a.active_cell();
    let al = PriceAlert { id: 1, symbol: c.symbol.clone(), interval: c.interval.clone(), ..Default::default() };
    let bars = c.bars.clone();
    let last = bars.len() as i64 - 1;
    assert_eq!(a.eval_ind_alert_series(&al, &kind, &bars, false).at(0, last), 0.0, "open bar marked confirmed");
    assert_eq!(a.eval_ind_alert_series(&al, &kind, &bars, true).at(0, last), bars[last as usize].c, "confirmation did not update");
}

#[test]
fn delete_indicator_alert_releases_state() {
    assert!(kind_of("ma").is_some());
    let mut a = Model::test();
    let c = a.active_cell();
    let al = PriceAlert { symbol: c.symbol.clone(), interval: c.interval.clone(), cond: "up".into(), ind_kind: "ma".into(), ind_params: "20".into(), price: 100.0, ..Default::default() };
    a.add_alert(al);
    let id = a.alerts.id;
    assert!(a.alerts.ind_prev.contains_key(&id) && a.alerts.ind_seen[&id] && a.alerts.ind_series.contains_key(&id), "indicator was not seeded");
    a.delete_alert(id);
    assert!(a.set.alerts.is_empty() && !a.alerts.ind_prev.contains_key(&id) && !a.alerts.ind_seen.contains_key(&id) && !a.alerts.ind_series.contains_key(&id));
}

/// An indicator's plot crossing its level, a script's alertcondition and its
/// alert() call fire.
#[test]
fn indicator_and_script_alerts_fire() {
    let (mut a, host, _dir) = saved_app();
    let bars = a.active_cell().bars.to_vec();
    let close = bars.last().unwrap().c;
    let (sym, iv) = (a.active_cell().symbol.clone(), a.active_cell().interval.clone());
    let al = PriceAlert { symbol: sym.clone(), interval: iv.clone(), cond: "up".into(), once: true, ind_kind: "ma".into(), ind_params: "1".into(), ind_label: "MA1".into(), price: close + 10.0, ..Default::default() };
    a.add_alert(al);
    let mut next = bars.clone();
    next.last_mut().unwrap().c = close + 20.0;
    a.check_indicator_alerts(&sym, &iv, &next, false);
    assert!(!a.set.alerts[0].active && a.set.alerts[0].last_bar_t == next.last().unwrap().t, "{:?}", a.set.alerts[0]);
    assert_eq!(desktop(&host).len(), 1);
    a.check_indicator_alerts(&sym, &iv, &next, false);
    assert_eq!(desktop(&host).len(), 1, "fired twice");
}

/// A message's placeholders are filled in as TradingView fills them.
#[test]
fn message_placeholders() {
    let a = Model::test();
    let at = |h, m| chrono::NaiveDate::from_ymd_opt(2026, 12, 6).unwrap().and_hms_opt(h, m, 0).unwrap().and_utc().timestamp_millis();
    let (now, bar) = (at(12, 30), at(12, 0));
    let al = PriceAlert { symbol: "BTCUSDT".into(), price: 85000.0, cond: "up".into(), interval: "4h".into(), ..Default::default() };
    let got = a.alert_message(&al, "{{ticker}} {{exchange}} {{close}} {{price}} {{interval}} {{time}} {{timenow}} | {{condition}}", 85012.5, bar, now);
    assert_eq!(got, "BTCUSDT Binance 85012.50 85000.00 240 2026-12-06T12:00:00Z 2026-12-06T12:30:00Z | BTCUSDT 上穿 85,000.00");
    let cond = PriceAlert { symbol: "BTCUSDT".into(), cond: "cond".into(), ind_kind: "pine:X".into(), ind_label: "X · Breakout".into(), ..Default::default() };
    assert_eq!(a.alert_message(&cond, "{{price}} at {{time}}", 101.25, 0, now), "101.25 at 2026-12-06T12:30:00Z");
    assert!(ALERT_PLACEHOLDERS.contains("{{ticker}}"));
}

type Calls = Arc<Mutex<Vec<(String, String, String)>>>;

/// A webhook answering `status`, and the POSTs it heard.
fn hook(a: &mut Model, status: u16) -> Calls {
    let calls = Calls::default();
    let heard = calls.clone();
    a.http = Stub::http(move |req| {
        let body = String::from_utf8_lossy(&req.body).into_owned();
        heard.lock().push((req.url.clone(), req.get_header("Content-Type").unwrap_or_default().into(), body));
        if status == 0 {
            return Err(NetError::Timeout);
        }
        Ok(Response::status(status, ""))
    });
    a.spawner = Spawner::Tokio(tokio::runtime::Handle::current());
    calls
}

async fn until(a: &mut Model, done: impl Fn(&Model) -> bool) {
    for _ in 0..1000 {
        a.drain();
        if done(a) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!("never happened");
}

const URL: &str = "https://hooks.example.invalid/token";

#[tokio::test]
async fn webhook_and_channels() {
    let (mut a, host, _dir) = saved_app();
    let calls = hook(&mut a, 200);
    a.add_alert(PriceAlert { once: true, webhook: URL.into(), note: r#"{"ticker":"{{ticker}}","close":{{close}}}"#.into(), ..price_alert(100.0, "up") });
    a.add_alert(PriceAlert { once: true, webhook: URL.into(), note: "buy {{ticker}}".into(), ..price_alert(110.0, "up") });
    a.add_alert(PriceAlert { once: true, webhook: URL.into(), no_toast: true, no_desktop: true, ..price_alert(120.0, "up") });
    a.custom.notices.clear();
    a.check_alerts("ETHUSDT", 90.0);
    a.check_alerts("ETHUSDT", 125.0);
    assert_eq!((desktop(&host).len(), a.custom.notices.len()), (2, 2), "the third told the chart or desktop");
    assert!(desktop(&host)[1].ends_with("\nbuy ETHUSDT"));
    until(&mut a, |_| calls.lock().len() == 3).await;
    let mut got: Vec<(String, String)> = calls.lock().iter().map(|c| (c.1.clone(), c.2.clone())).collect();
    got.sort_by_key(|c| (c.0.clone(), c.1.clone()));
    let text = "text/plain; charset=utf-8".to_string();
    assert_eq!(got, [
        ("application/json; charset=utf-8".to_string(), r#"{"ticker":"ETHUSDT","close":125.0000}"#.to_string()),
        (text.clone(), "buy ETHUSDT".to_string()),
        (text, "警报触发：ETHUSDT 上穿 120.0000".to_string()),
    ]);
    assert!(a.set.alerts.iter().all(|al| al.webhook_err.is_empty()));
}

#[tokio::test]
async fn webhook_failures() {
    let (mut a, _, _dir) = saved_app();
    hook(&mut a, 500);
    a.add_alert(PriceAlert { webhook: URL.into(), ..price_alert(100.0, "cross") });
    a.check_alerts("ETHUSDT", 90.0);
    a.check_alerts("ETHUSDT", 101.0);
    until(&mut a, |m| !m.set.alerts[0].webhook_err.is_empty()).await;
    assert_eq!(a.set.alerts[0].webhook_err, "HTTP 500 Internal Server Error");
    assert!(noticed(&a, "警报的 Webhook 没发出去"));
    assert!(!load_settings(&a.file, None).alerts[0].webhook_err.is_empty(), "the error was not saved");

    hook(&mut a, 0);
    a.set.alerts[0].triggered_at = 0;
    a.check_alerts("ETHUSDT", 99.0);
    until(&mut a, |m| m.set.alerts[0].webhook_err.contains("Timeout")).await;
    assert!(!a.set.alerts[0].webhook_err.contains(URL));

    hook(&mut a, 204);
    a.set.alerts[0].triggered_at = 0;
    a.check_alerts("ETHUSDT", 101.0);
    until(&mut a, |m| m.set.alerts[0].webhook_err.is_empty()).await;
}

/// Alerts saved before messages, channels and expiry fire as they did.
#[test]
fn legacy_settings() {
    let s = parse_settings(br#"{"Alerts":[{"id":4,"symbol":"ETHUSDT","price":100,"cond":"up","note":"old note","once":true,"active":true}]}"#);
    let (mut a, host, _dir) = saved_app();
    (a.set.alerts, a.alerts.id) = (s.alerts, 4);
    a.check_alerts("ETHUSDT", 90.0);
    a.check_alerts("ETHUSDT", 101.0);
    let desk = desktop(&host);
    assert!(desk.len() == 1 && desk[0].ends_with("\nold note") && noticed(&a, "old note") && !a.set.alerts[0].active, "{desk:?}");
}

/// An alert past its time stops watching without firing.
#[test]
fn expires() {
    let (mut a, host, _dir) = saved_app();
    let now = a.now();
    a.add_alert(PriceAlert { expires_at: now - 60_000, ..price_alert(100.0, "up") });
    a.add_alert(PriceAlert { expires_at: now + 3_600_000, ..price_alert(100.0, "up") });
    a.check_alerts("ETHUSDT", 90.0);
    a.check_alerts("ETHUSDT", 101.0);
    let al = &a.set.alerts;
    assert!(desktop(&host).len() == 1 && !al[0].active && al[0].triggered_at == 0 && al[1].active);
    assert!(!load_settings(&a.file, None).alerts[0].active, "the expired alert was saved watching");
}

#[test]
fn the_form_makes_and_edits_an_alert() {
    let (mut a, _, _dir) = saved_app();
    a.open_alerts(0.0);
    let f = &mut a.alerts.form;
    (f.price, f.note, f.webhook) = ("90000".into(), "{{ticker}} up".into(), "ftp://example.com/hook".into());
    (f.no_toast, f.hook) = (true, true);
    a.submit_alert();
    assert!(a.set.alerts.is_empty() && !a.alerts.form.err.is_empty(), "an ftp webhook was taken");
    a.alerts.form.webhook = " https://example.com/hook ".into();
    a.alerts.form.expiry = "7d".into();
    a.submit_alert();
    assert_eq!(a.set.alerts.len(), 1);
    let al = a.set.alerts[0].clone();
    let week = a.now() + 7 * 86_400_000;
    assert!(al.note == "{{ticker}} up" && al.webhook == "https://example.com/hook" && al.no_toast && !al.no_desktop);
    assert!(al.expires_at >= week - 60_000 && al.expires_at <= week);
    assert!(a.alerts.form.no_toast && a.alerts.form.hook, "the next alert's form forgot the channels");

    a.edit_alert(al.id);
    assert!(a.alerts.form.edit_id == al.id && a.alerts.form.note == al.note && a.alerts.form.expiry == "keep");
    (a.alerts.form.hook, a.alerts.form.price, a.alerts.form.note) = (false, "91000".into(), "changed".into());
    a.submit_alert();
    let got = a.set.alerts[0].clone();
    assert!(a.set.alerts.len() == 1 && got.price == 91000.0 && got.note == "changed" && got.webhook.is_empty() && got.expires_at == al.expires_at && a.alerts.form.edit_id == 0);
    assert_eq!(load_settings(&a.file, None).alerts, [got]);

    a.set.alerts[0].expires_at = a.now() - 3_600_000;
    a.set.alerts[0].active = false;
    a.edit_alert(al.id);
    a.submit_alert();
    assert!(a.set.alerts[0].active && a.set.alerts[0].expires_at == 0, "resumed expired alert");
}

/// The dialog's targets: an indicator's plot is offered, picked, and kept.
#[test]
fn an_indicator_target_is_offered_and_kept() {
    let (mut a, _, _dir) = saved_app();
    let id = a.add_indicator("ma").unwrap();
    let sym = a.active_cell().symbol.clone();
    a.open_indicator_alert(id);
    assert!(a.alerts.form.target.starts_with(&format!("plot:{id}:")), "{}", a.alerts.form.target);
    assert!(a.alert_targets(&sym).len() > 1 && !a.alerts.form.price.is_empty());
    a.submit_alert();
    let al = &a.set.alerts[0];
    assert!(al.ind_kind == "ma" && !al.ind_label.is_empty() && al.interval == "1h", "{al:?} {}", a.alerts.form.err);
    assert!(a.alerts.ind_seen[&al.id]);
}

/// custom_test.go: a script's alertcondition and its plot's crossing fire,
/// each posting its webhook.
#[tokio::test]
async fn a_scripts_condition_and_plot_alerts() {
    let (mut a, host, _dir) = saved_app();
    let calls = hook(&mut a, 200);
    let dir = tempfile::tempdir().unwrap();
    let level = a.active_cell().bars.last().unwrap().c + 500.0;
    let src = format!("//@version=6\nindicator(\"Signal Bot\", overlay = true)\nalertcondition(close >= {level}, \"Breakout\", \"Broke above resistance\")\nplot(close, \"SignalLine\")\n");
    a.custom.dir = Some(dir.path().into());
    std::fs::write(dir.path().join("Signal Bot.pine"), src).unwrap();
    let (files, _) = rb_core::custom::read_scripts(dir.path(), &Default::default());
    a.take_scripts(files, true);
    let id = a.add_indicator("pine:Signal Bot").unwrap();
    a.open_indicator_alert(id);
    assert!(a.alerts.form.target.starts_with("cond:"), "{}", a.alerts.form.target);
    (a.alerts.form.hook, a.alerts.form.webhook) = (true, URL.into());
    a.submit_alert();
    assert!(a.set.alerts.len() == 1 && a.set.alerts[0].cond == "cond", "{}", a.alerts.form.err);
    a.pick_alert_target(&format!("plot:{id}:0"));
    (a.alerts.form.cond, a.alerts.form.price) = ("up".into(), format!("{level:.2}"));
    a.submit_alert();
    assert!(a.set.alerts.len() == 2 && a.set.alerts[1].cond == "up", "{}", a.alerts.form.err);
    let (sym, iv) = (a.active_cell().symbol.clone(), a.active_cell().interval.clone());
    let mut bars = a.active_cell().bars.to_vec();
    let mut next = *bars.last().unwrap();
    (next.t, next.c) = (next.t + 3_600_000, level + 10.0);
    next.h = next.h.max(next.c);
    bars.push(next);
    a.check_indicator_alerts(&sym, &iv, &bars, true);
    assert_eq!(desktop(&host).len(), 2, "both fire");
    until(&mut a, |_| calls.lock().len() == 2).await;
    assert!(calls.lock().iter().any(|c| c.2 == "Broke above resistance"));
    assert!(a.set.alerts.iter().all(|al| !al.active));
}
