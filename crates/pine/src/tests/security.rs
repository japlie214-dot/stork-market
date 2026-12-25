//! security_test.go.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use crate::tests::{NA, closes, compiled, near, run, test_bars};
use crate::{Bar, Env, Machine, SecurityError};

const HOUR_MS: i64 = 3_600_000;
const DAY_MS: i64 = 86_400_000;

type Feeds = Vec<(&'static str, Vec<Bar>)>;
type Asked = Arc<Mutex<HashMap<String, usize>>>;

/// An hourly BTCUSDT chart whose request.security reads from bars by market
/// and Pine bar size, counting what it is asked.
fn ext_env(feeds: Feeds, asked: Option<Asked>) -> Env {
    let feeds: HashMap<String, Arc<Vec<Bar>>> = feeds.into_iter().map(|(k, v)| (k.to_owned(), Arc::new(v))).collect();
    Env {
        ticker: "BTCUSDT".into(),
        interval_ms: HOUR_MS,
        period: "60".into(),
        last_closed: true,
        day_of: Some(Arc::new(|t| t / DAY_MS)),
        security: Some(Arc::new(move |sym, tf| {
            let key = format!("{sym} {tf}");
            if let Some(asked) = &asked {
                *asked.lock().unwrap().entry(key.clone()).or_default() += 1;
            }
            feeds.get(&key).cloned().ok_or_else(|| SecurityError::Failed("no such market".into()))
        })),
        ..Env::default()
    }
}

fn run_env(src: &str, bars: &[Bar], env: Env) -> Machine {
    let m = compiled(src).run(None, bars, &[], 0, env);
    assert!(m.err.is_none(), "{:?}", m.err);
    m
}

fn ramp(n: usize, ms: i64, base: f64) -> Vec<Bar> {
    (0..n)
        .map(|i| {
            let c = base + i as f64;
            Bar { t: i as i64 * ms, o: c - 0.5, h: c + 2.0, l: c - 3.0, c, v: 1.0, ..Bar::default() }
        })
        .collect()
}

#[track_caller]
fn want_plot(m: &Machine, j: usize, want: &[(usize, f64)]) {
    for &(i, w) in want {
        assert!(near(m.plots[j][i], w), "plot {j}, bar {i}: {}, want {w}", m.plots[j][i]);
    }
}

/// request.security on the chart's market at a longer bar size gives each bar
/// the values of the day it is in, as TradingView does on bars past: with
/// lookahead the day's last, without it the day before's until the day's last
/// bar.
#[test]
fn security_longer_bars() {
    let cs: Vec<f64> = (0..48).map(f64::from).collect(); // two days of hours, closing 0 to 47
    let (_, m) = run(
        "//@version=5
indicator(\"x\")
len = input.int(2)
[o, c] = request.security(syminfo.tickerid, \"D\", [open, close], lookahead = barmerge.lookahead_on)
plot(o)
plot(c)
plot(request.security(syminfo.tickerid, \"D\", close[1], lookahead = barmerge.lookahead_on))
plot(request.security(syminfo.tickerid, \"D\", close))
plot(request.security(syminfo.tickerid, \"D\", ta.sma(close, len), lookahead = barmerge.lookahead_on))
daily(string tf) => request.security(syminfo.tickerid, tf, high, lookahead = barmerge.lookahead_on)
plot(daily(\"D\"))
",
        &closes(&cs),
    );
    for (bar, want) in [
        (0, [0.0, 23.0, NA, NA, NA, 24.0]),
        (22, [0.0, 23.0, NA, NA, NA, 24.0]),
        (23, [0.0, 23.0, NA, 23.0, NA, 24.0]),
        (24, [24.0, 47.0, 23.0, 23.0, 35.0, 48.0]),
        (47, [24.0, 47.0, 23.0, 47.0, 35.0, 48.0]),
    ] {
        for (j, w) in want.into_iter().enumerate() {
            want_plot(&m, j, &[(bar, w)]);
        }
    }
}

/// Another market's daily bars on an hourly chart: each hour sees the day
/// closed by its close; with lookahead the day it is in; with gaps the new
/// day's value only on the hour it came.
#[test]
fn security_other_market_daily() {
    let asked = Asked::default();
    let env = ext_env(vec![("ETHUSDT D", ramp(2, DAY_MS, 100.0))], Some(asked.clone()));
    let m = run_env(
        "//@version=6
indicator(\"x\")
[c, s] = request.security(\"BINANCE:ETHUSDT\", \"D\", [close, ta.sma(close, 2)])
plot(c)
plot(s)
plot(request.security(\"ETHUSDT\", \"D\", close, lookahead = barmerge.lookahead_on))
plot(request.security(\"ETHUSDT\", \"D\", close, gaps = barmerge.gaps_on))
",
        &ramp(48, HOUR_MS, 1.0),
        env,
    );
    want_plot(&m, 0, &[(0, NA), (22, NA), (23, 100.0), (46, 100.0), (47, 101.0)]);
    want_plot(&m, 1, &[(23, NA), (47, 100.5)]);
    want_plot(&m, 2, &[(0, 100.0), (23, 100.0), (24, 101.0), (47, 101.0)]);
    want_plot(&m, 3, &[(22, NA), (23, 100.0), (24, NA), (46, NA), (47, 101.0)]);
    let asked = asked.lock().unwrap();
    assert!(asked.len() == 1 && asked.get("ETHUSDT D").is_some_and(|&n| n > 0), "asked {asked:?}, want ETHUSDT D only");
}

/// The chart's market at a shorter bar size: each hour takes its last closed
/// quarter, or with lookahead its first; ta.* run on the quarters.
#[test]
fn security_shorter_bars() {
    let mut quarters = test_bars(96);
    for (i, b) in quarters.iter_mut().enumerate() {
        b.t = i as i64 * 900_000;
    }
    let env = ext_env(vec![("BTCUSDT 15", quarters.clone())], None);
    let m = run_env(
        "//@version=6
indicator(\"x\")
plot(request.security(syminfo.tickerid, \"15\", close))
plot(request.security(syminfo.tickerid, \"15\", close, lookahead = barmerge.lookahead_on))
plot(request.security(syminfo.tickerid, \"15\", ta.rsi(close, 14)))
",
        &ramp(24, HOUR_MS, 1.0),
        env,
    );
    let rsi = run_env(
        "//@version=6\nindicator(\"x\")\nplot(ta.rsi(close, 14))",
        &quarters,
        Env { interval_ms: 900_000, period: "15".into(), ..Env::default() },
    );
    for i in 0..24 {
        want_plot(&m, 0, &[(i, quarters[i * 4 + 3].c)]);
        want_plot(&m, 1, &[(i, quarters[i * 4].c)]);
        want_plot(&m, 2, &[(i, rsi.plots[0][i * 4 + 3])]);
    }
}

/// Without lookahead no chart bar sees a bar that closes after it: changing
/// every later bar of the other market leaves its value as it was, and a chart
/// still forming its newest bar never takes the other market's forming one.
#[test]
fn security_no_future_leak() {
    let src = "//@version=6
indicator(\"x\")
plot(request.security(\"ETHUSDT\", \"240\", ta.sma(close, 3)))
plot(request.security(\"ETHUSDT\", \"240\", close))
";
    let (chart, four) = (ramp(48, HOUR_MS, 1.0), ramp(12, 4 * HOUR_MS, 500.0));
    let base = run_env(src, &chart, ext_env(vec![("ETHUSDT 240", four.clone())], None));
    for i in 0..chart.len() {
        let closes = chart[i].t + HOUR_MS;
        let mut mutated = four.clone();
        for b in &mut mutated {
            if b.t + 4 * HOUR_MS > closes {
                b.c *= 10.0;
            }
        }
        let m = run_env(src, &chart, ext_env(vec![("ETHUSDT 240", mutated)], None));
        for j in 0..2 {
            assert!(near(m.plots[j][i], base.plots[j][i]), "bar {i} plot {j} changed with the later bars");
        }
    }
    // Live: the chart grows bar by bar, the other market's newest bar forms.
    for n in 1..=chart.len() {
        let now = chart[n - 1].t + HOUR_MS / 2;
        let mut live: Vec<Bar> = four.iter().copied().filter(|b| b.t <= now).collect();
        live.last_mut().unwrap().c = -1.0; // forming: never to be seen
        let mut env = ext_env(vec![("ETHUSDT 240", live)], None);
        env.last_closed = false;
        let m = run_env(src, &chart[..n], env);
        for i in 0..n {
            assert!(m.plots[1][i] != -1.0, "{n} bars: bar {i} took the forming bar");
            assert!(i >= n - 1 || near(m.plots[1][i], base.plots[1][i]), "{n} bars: bar {i} repainted");
        }
    }
}

#[test]
fn security_heikin_ashi_other_market() {
    let days = ramp(2, DAY_MS, 100.0);
    let m = run_env(
        "//@version=6
indicator(\"x\")
plot(request.security(ticker.heikinashi(\"ETHUSDT\"), \"D\", close, lookahead = barmerge.lookahead_on))
",
        &ramp(48, HOUR_MS, 1.0),
        ext_env(vec![("ETHUSDT D", days.clone())], None),
    );
    let ha = |b: Bar| (b.o + b.h + b.l + b.c) / 4.0;
    want_plot(&m, 0, &[(0, ha(days[0])), (47, ha(days[1]))]);
}

/// Where there is nothing to take the bars from, or they do not come, the
/// script stops with why; while they load it shows na, and their coming works
/// it out again.
#[test]
fn security_missing_data() {
    let s = compiled("//@version=6\nindicator(\"x\")\nplot(request.security(\"ETHUSDT\", \"D\", close))");
    let chart = ramp(48, HOUR_MS, 1.0);
    let offline = Env { ticker: "BTCUSDT".into(), interval_ms: HOUR_MS, period: "60".into(), ..Env::default() };
    let err = s.run(None, &chart, &[], 0, offline.clone()).err.expect("offline ran");
    assert!(err.msg.contains("ETHUSDT") && err.msg.contains("pinecheck"), "offline: {err}");
    let lower = compiled("//@version=6\nindicator(\"x\")\nplot(request.security(syminfo.tickerid, \"15\", close))");
    assert!(lower.run(None, &chart, &[], 0, offline).err.is_some(), "a shorter bar size ran on the chart's own bars");
    let err = s.run(None, &chart, &[], 0, ext_env(Vec::new(), None)).err.expect("failed feed ran");
    assert!(err.msg.contains("no such market"), "failed feed: {err}");

    let feed: Arc<Mutex<Option<Arc<Vec<Bar>>>>> = Arc::default();
    let mut env = ext_env(Vec::new(), None);
    let from = feed.clone();
    env.security = Some(Arc::new(move |_, _| from.lock().unwrap().clone().ok_or(SecurityError::Pending)));
    let m = s.run(None, &chart, &[], 0, env.clone());
    assert!(m.err.is_none() && m.plots[0][47].is_nan(), "loading: {:?} {}", m.err, m.plots[0][47]);
    *feed.lock().unwrap() = Some(Arc::new(ramp(2, DAY_MS, 100.0)));
    let m = s.run(Some(m), &chart, &[], 0, env);
    want_plot(&m, 0, &[(23, 100.0), (47, 101.0)]);
}
