//! derivs_test.go and liqs_test.go, without the screen: what the panes hold,
//! what is asked for, and when the feeds stop.

use std::{any::Any, sync::Arc, time::Duration};

use async_trait::async_trait;
use parking_lot::Mutex;
use rb_core::{
    Model,
    alerts::PriceAlert,
    host::FakeHost,
    indicator::{Series, kind_of},
    liqmap::LIQ_MAP_BINS,
    model::fake_bars,
    spawn::Spawner,
};
use rb_deriv::Regime;
use rb_market::{self as market, Bar, Feed, ForceOrder, OnBar, OnForceOrder, OnTicker, feed::LiqSource};

const H: i64 = 3_600_000;

fn hist_oi(t: i64, period: i64) -> f64 {
    100_000.0 + ((t / period) % 7) as f64 * 100.0
}

fn query(url: &str, key: &str) -> String {
    let q = url.split_once('?').map_or("", |p| p.1);
    q.split('&').filter_map(|p| p.split_once('=')).find(|p| p.0 == key).map_or(String::new(), |p| p.1.to_string())
}

fn period_of(name: &str) -> i64 {
    match name {
        "1m" => 60_000,
        "5m" => 300_000,
        "15m" => 900_000,
        _ => H,
    }
}

/// Binance's perpetuals API as the derivatives data reads it: open interest now
/// and in its history, a period apart, OI(T) at T, the last half hour's
/// 5-minute samples rising 0.2% each, and minute bars under price, rising too.
fn fake_derivs(price: f64, oi_now: f64, asked: Arc<Mutex<Vec<String>>>) -> rb_net::Http {
    rb_net::Stub::http(move |r| {
        let url = url::Url::parse(&r.url).unwrap();
        let path = url.path().to_string();
        asked.lock().push(format!("{path}?{}", url.query().unwrap_or_default()));
        let now = chrono::Utc::now().timestamp_millis();
        let body = match path.as_str() {
            "/fapi/v1/openInterest" => format!(r#"{{"symbol":"BTCUSDT","openInterest":"{oi_now}","time":{now}}}"#),
            "/futures/data/openInterestHist" => {
                let period = period_of(&query(&r.url, "period"));
                let limit: i64 = query(&r.url, "limit").parse().unwrap();
                let given: i64 = query(&r.url, "endTime").parse().unwrap_or(0);
                let mut end = if given == 0 { now } else { given } / period * period;
                if given == 0 {
                    end -= period; // as Binance's, a period behind
                }
                let rows: Vec<String> = (0..limit)
                    .rev()
                    .map(|i| {
                        let t = end - i * period;
                        // the half hour seeding the regimes
                        let oi = if limit == 7 { 100_000.0 + (6 - i) as f64 * 200.0 } else { hist_oi(t, period) };
                        format!(r#"{{"symbol":"BTCUSDT","sumOpenInterest":"{oi}","sumOpenInterestValue":"{}","timestamp":{t}}}"#, oi * 80_000.0)
                    })
                    .collect();
                format!("[{}]", rows.join(","))
            }
            "/fapi/v1/klines" => {
                let iv = period_of(&query(&r.url, "interval"));
                let limit: i64 = query(&r.url, "limit").parse().unwrap();
                let end = now / iv * iv;
                let rows: Vec<String> = (0..limit)
                    .rev()
                    .map(|i| {
                        let c = price * (1.0 - i as f64 * 0.0002);
                        format!(r#"[{},"{c}","{c}","{c}","{c}","10",0,"0",1,"5","0","0"]"#, end - i * iv)
                    })
                    .collect();
                format!("[{}]", rows.join(","))
            }
            _ => return Ok(rb_net::Response::status(404, "")),
        };
        Ok(rb_net::Response::ok(body))
    })
}

/// The chart on BTCUSDT.P's hour bars ending now, its derivatives data from the
/// fake, the work it spawns run.
fn deriv_model(asked: Arc<Mutex<Vec<String>>>) -> Model {
    let mut m = Model::test();
    m.open("BTCUSDT.P", "1h");
    let mut bars = fake_bars(600, H);
    let end = chrono::Utc::now().timestamp_millis() / H * H;
    for (i, b) in bars.iter_mut().enumerate() {
        b.t = end - (599 - i as i64) * H;
    }
    let price = bars[599].c * 0.999;
    let http = fake_derivs(price, 101_500.0, asked);
    m.feed_override = Some(Arc::new(move |_| Arc::new(market::perp::Perp::new(http.clone())) as Arc<dyn Feed>));
    m.spawner = Spawner::Tokio(tokio::runtime::Handle::current());
    let c = m.c_mut().unwrap();
    c.loading = false;
    c.bars = Arc::new(bars);
    m
}

fn series(m: &mut Model, id: i64, s: &mut Series) {
    let ind = m.c().unwrap().indicators.iter().find(|i| i.id == id).unwrap().clone();
    let bars = m.c().unwrap().bars.clone();
    s.update(&kind_of(&ind.kind).unwrap(), &ind.params, "", &bars, 0, Default::default(), "", Some(m));
}

async fn until(m: &mut Model, mut done: impl FnMut(&mut Model) -> bool) {
    for _ in 0..500 {
        m.drain();
        if done(m) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("timed out");
}

/// 订单流 › 持仓量: it polls the open interest and reads its history back to the
/// first bar, drawing it as each bar closed.
#[tokio::test]
async fn open_interest_pane() {
    let asked = Arc::new(Mutex::new(Vec::new()));
    let mut m = deriv_model(asked.clone());
    let id = m.add_indicator("oi").unwrap();
    let mut s = Series::default();
    series(&mut m, id, &mut s);
    let first = m.c().unwrap().bars[0].t;
    until(&mut m, |m| {
        series(m, id, &mut s);
        m.c().unwrap().deriv.as_ref().is_some_and(|f| {
            f.live.len() == 8 && f.live[0].oi == 100_000.0 && f.live[7].oi == 101_500.0 && f.hist_from != 0 && f.hist_from <= first && !f.hist_busy
        })
    })
    .await;
    series(&mut m, id, &mut s);
    let bars = m.c().unwrap().bars.clone();
    for i in [0, 100, 597] {
        assert_eq!(s.at(0, i), hist_oi(bars[i as usize].t + H, H), "bar {i}");
    }
    assert_eq!(s.at(0, 599), 101_500.0, "the newest bar: the poll's");
    // Binance's history a period behind, the bar closed before the polls began
    // has none, till its sample comes (but in the hour's first 40 minutes a
    // seed of the regimes falls in it).
    let f = m.c().unwrap().deriv.as_ref().unwrap();
    assert!(!(!s.at(0, 598).is_nan() && f.live[0].t > bars[599].t || !s.at(1, 597).is_nan()));
    let f = m.c_mut().unwrap().deriv.as_mut().unwrap();
    f.add_tail(&[market::OpenInterest { t: bars[599].t, oi: 100_250.0, ..Default::default() }]);
    f.rev += 1;
    series(&mut m, id, &mut s);
    assert_eq!(s.at(0, 598), 100_250.0, "the history's newest");
    // The history a period behind and the polls just begun: 15 minutes reads
    // across the history, 1 and 5 not yet.
    let f = m.c().unwrap().deriv.as_ref().unwrap();
    assert_eq!(f.regime(900_000).map(|c| c.regime), Some(Regime::NewLongs));
    assert!(f.regime(60_000).is_none() && f.regime(300_000).is_none());

    // Its change from bar to bar, in USDT.
    m.c_mut().unwrap().indicators.last_mut().unwrap().params = vec![1.0, 1.0];
    series(&mut m, id, &mut s);
    let want = (hist_oi(bars[51].t + H, H) - hist_oi(bars[50].t + H, H)) * 80_000.0;
    assert!((s.at(1, 51) - want).abs() <= 1e-3 && s.at(0, 51).is_nan(), "change in USDT: {}, want {want}", s.at(1, 51));

    // Off the chart, the polls stop.
    m.remove_indicator(id);
    m.sync_chart();
    assert!(m.c().unwrap().deriv.is_none(), "the feed outlived the indicator");
    let pages = asked.lock().iter().filter(|q| q.contains("limit=500&period=1h")).count();
    assert_eq!(pages, 2, "pages of history: {:?}", asked.lock());

    // A spot pair: greyed out.
    m.open("BTCUSDT", "1h");
    let (hint, ok) = kind_of("oi").unwrap().live.unwrap().status(&m);
    assert_eq!((hint.as_str(), ok), (rb_lang::t("仅币安 U 本位永续可用").as_str(), false));
}

/// 订单流 › 爆仓价位热力图（估算）: it reads the window's own bars and open
/// interest, at the window's period, and runs the model. Another window reads
/// again.
#[tokio::test]
async fn liquidation_map() {
    let asked = Arc::new(Mutex::new(Vec::new()));
    let mut m = deriv_model(asked.clone());
    let id = m.add_indicator("liqmap").unwrap();
    let mut s = Series::default();
    series(&mut m, id, &mut s);
    until(&mut m, |m| m.c().unwrap().lmap.as_ref().is_some_and(|l| l.rev > 0)).await;
    let l = m.c().unwrap().lmap.as_ref().unwrap();
    assert!(l.err.is_empty() && l.m.times.len() == 289 && l.m.scale > 0.0 && l.m.bins == LIQ_MAP_BINS, "{} columns, {:?}", l.m.times.len(), l.err);
    let palette = rb_core::style::palette_for(true);
    let legend: String = kind_of("liqmap").unwrap().live.unwrap().legend(&m, &palette).into_iter().map(|w| w.0).collect();
    for want in ["估算模型", "上方空头", "下方多头"] {
        assert!(legend.contains(&rb_lang::t(want)), "no {want} in {legend}");
    }
    m.c_mut().unwrap().indicators.last_mut().unwrap().params = vec![3.0]; // 7d
    series(&mut m, id, &mut s);
    m.sync_chart();
    series(&mut m, id, &mut s);
    until(&mut m, |m| m.c().unwrap().lmap.as_ref().is_some_and(|l| l.win == 3 && l.rev > 0)).await;
    assert_eq!(m.c().unwrap().lmap.as_ref().unwrap().m.times.len(), 169, "7d columns");
    let asked = asked.lock();
    for want in [
        "/fapi/v1/klines?interval=5m&limit=289&symbol=BTCUSDT",
        "/futures/data/openInterestHist?limit=289&period=5m&symbol=BTCUSDT",
        "/fapi/v1/klines?interval=1h&limit=169&symbol=BTCUSDT",
    ] {
        assert!(asked.iter().any(|a| a == want), "not asked {want}: {asked:?}");
    }
}

/// A perpetual's liquidation stream: what the test sends on it.
#[derive(Clone)]
struct Liqs(Arc<tokio::sync::Mutex<tokio::sync::mpsc::UnboundedReceiver<ForceOrder>>>);

#[async_trait]
impl LiqSource for Liqs {
    async fn stream_force_orders(&self, _: &str, f: OnForceOrder<'_>) -> anyhow::Result<()> {
        let mut rx = self.0.lock().await;
        while let Some(o) = rx.recv().await {
            f(o);
        }
        std::future::pending().await
    }
}

#[async_trait]
impl Feed for Liqs {
    async fn klines(&self, _: &str, _: &str, _: i64, _: usize) -> anyhow::Result<Vec<Bar>> {
        anyhow::bail!("offline")
    }
    async fn stream(&self, _: &str, _: &str, _: OnBar<'_>) -> anyhow::Result<()> {
        anyhow::bail!("offline")
    }
    async fn symbols(&self, _: &[String]) -> anyhow::Result<Vec<market::Symbol>> {
        anyhow::bail!("offline")
    }
    async fn watch(&self, _: &[String], _: OnTicker<'_>) -> anyhow::Result<()> {
        anyhow::bail!("offline")
    }
    fn as_any(&self) -> &dyn Any {
        self
    }
    fn liq_source(&self) -> Option<&dyn LiqSource> {
        Some(self)
    }
}

/// 订单流 › 爆仓: it follows the liquidations, keeping those come in time once
/// each; the pane has each bar's, longs' below zero, from the bar the stream
/// began in. A 大额爆仓 alert fires on one as large as its threshold, and
/// follows its market with no pane.
#[tokio::test]
async fn liquidation_pane() {
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    let feed = Liqs(Arc::new(tokio::sync::Mutex::new(rx)));
    let mut m = Model::test();
    let host = FakeHost::default();
    m.host = Box::new(host.clone());
    m.feed_override = Some(Arc::new(move |_| Arc::new(feed.clone()) as Arc<dyn Feed>));
    m.spawner = Spawner::Tokio(tokio::runtime::Handle::current());
    m.open("BTCUSDT.P", "1m");
    let mut bars = fake_bars(600, 60_000);
    let now = chrono::Utc::now().timestamp_millis();
    for (i, b) in bars.iter_mut().enumerate() {
        b.t = now / 60_000 * 60_000 - (599 - i as i64) * 60_000;
    }
    let price = bars[599].c;
    let newest = bars[599].t;
    let c = m.c_mut().unwrap();
    c.loading = false;
    c.bars = Arc::new(bars);
    let id = m.add_indicator("liq").unwrap();
    m.sync_liqs();
    assert!(m.liqs.feeds.contains_key("BTCUSDT.P"), "no stream followed");

    let recent = |ago: i64| (now - ago).max(newest);
    let order = |t: i64, sell: bool, usdt: f64| ForceOrder { symbol: "BTCUSDT.P".into(), t, sell, price, qty: usdt / price };
    let long = order(recent(2000), true, 300_000.0);
    let send = |o: ForceOrder| tx.send(o).unwrap();
    send(long.clone());
    send(long); // again: one
    send(order(now - 120_000, false, price)); // too late
    send(order(recent(1000), false, 20_000.0)); // a short's
    until(&mut m, |m| m.liqs.feeds["BTCUSDT.P"].list.len() == 2).await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    m.drain();
    let f = &m.liqs.feeds["BTCUSDT.P"];
    assert!(f.list.len() == 2 && f.rev == 2, "kept {:?}", f.list);
    let mut s = Series::default();
    series(&mut m, id, &mut s);
    assert!((s.at(0, 599) - 20_000.0).abs() <= 1e-6 && (s.at(1, 599) + 300_000.0).abs() <= 1e-6, "shorts {}, longs {}", s.at(0, 599), s.at(1, 599));
    assert!(s.at(0, 590).is_nan(), "a bar before the stream began: {}", s.at(0, 590));

    m.set.alerts.push(PriceAlert { id: 1, symbol: "BTCUSDT.P".into(), price: 250_000.0, cond: "liq".into(), active: true, once: true, ..Default::default() });
    send(order(now - 500, false, 100_000.0));
    until(&mut m, |m| m.liqs.feeds["BTCUSDT.P"].list.len() == 3).await;
    assert!(host.log.lock().notifications.is_empty(), "fired under the threshold");
    send(order(now - 400, true, 260_000.0));
    until(&mut m, |m| m.liqs.feeds["BTCUSDT.P"].list.len() == 4).await;
    let notes = host.log.lock().notifications.clone();
    let want = format!("{} $260.00K", rb_lang::t("多头爆仓"));
    assert!(notes.len() == 1 && notes[0].1.contains(&want), "fired: {notes:?}");
    assert!(!m.set.alerts[0].active);
    // With the pane gone and the alert fired, the stream stops; an alert
    // watching keeps it going with no pane.
    m.remove_indicator(id);
    m.sync_liqs();
    assert!(!m.liqs.feeds.contains_key("BTCUSDT.P"), "followed with nothing reading it");
    m.set.alerts[0].active = true;
    m.sync_liqs();
    assert!(m.liqs.feeds.contains_key("BTCUSDT.P"), "an alert watching, not followed");
}
