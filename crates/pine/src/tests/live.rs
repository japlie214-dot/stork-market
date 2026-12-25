//! live_parity_test.go, builtin_test.go's shipped indicators, registry_test.go
//! and confirmed_chan_test.go: running the newest bar again gives what running
//! every bar does.

use super::*;

/// Every indicator OpenBar ships compiles and gives values.
#[test]
fn shipped_indicators_run() {
    let files = shipped_indicators();
    assert!(files.len() >= 21, "found {} indicators", files.len());
    let bars = test_bars(300);
    let mut bad = Vec::new();
    for (name, src) in files {
        let s = match crate::compile(&src) {
            Ok(s) => s,
            Err(e) => {
                bad.push(format!("{name}:{}: {e}", line(&src, e.start)));
                continue;
            }
        };
        let env = Env { interval_ms: 3_600_000, period: "60".into(), ..Env::default() };
        let m = s.run(None, &bars, &[], 0, env);
        if let Some(e) = &m.err {
            bad.push(format!("{name}: {e}"));
            continue;
        }
        // A trend's stop is drawn by its uptrend's plot or its downtrend's,
        // one of them on any bar.
        let one_side = name == "supertrend" || name == "vstop";
        let mut shown = 0;
        for (j, p) in s.plots.iter().enumerate() {
            if p.hidden {
                continue;
            }
            if !m.plots[j][bars.len() - 1].is_nan() {
                shown += 1;
            } else if !one_side && !(name == "vwap" && j > 0) {
                bad.push(format!("{name}: {} has no value on the last bar", p.title));
            }
        }
        if one_side && shown != 1 {
            bad.push(format!("{name}: {shown} of its trends drawn on the last bar"));
        }
        if let Some(w) = s.warnings.first() {
            bad.push(format!("{name}: warnings {w}"));
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// Running the newest bar again as it changes, and each new one as it comes,
/// gives what running every bar from the start does.
fn check_incremental(name: &str, src: &str) {
    let all = test_bars(260);
    let env = test_env();
    let s = compiled(src);
    let mut m: Option<Machine> = None;
    for n in 200..=all.len() {
        // The newest bar first arrives half formed, then complete.
        let mut partial = all[..n].to_vec();
        let last = &mut partial[n - 1];
        last.c = (last.o + last.c) / 2.0;
        (last.h, last.l) = (last.o.max(last.c) * 1.001, last.o.min(last.c) * 0.999);
        // the bar before was half formed: it is run again
        let from = if m.is_some() { n - 2 } else { 0 };
        let got = s.run(m.take(), &partial, &[], from, env.clone());
        assert!(from == 0 || got.last_from == from, "{name}: n={n} partial fell back to lastFrom={}, want {from}", got.last_from);
        let got = s.run(Some(got), &all[..n], &[], n - 1, env.clone());
        assert_eq!(got.last_from, n - 1, "{name}: n={n} close fell back");
        m = Some(got);
    }
    let m = m.expect("ran");
    let full = s.run(None, &all, &[], 0, env);
    assert!(m.err.is_none() && full.err.is_none(), "{name}: {:?}, {:?}", m.err, full.err);
    for (j, p) in s.plots.iter().enumerate() {
        for i in 0..all.len() {
            let (a, b) = (m.plots[j][i], full.plots[j][i]);
            assert!(a == b || a.is_nan() && b.is_nan(), "{name}: {} bar {i}: {a} run bar by bar, {b} at once", p.title);
        }
    }
    if s.is_strategy {
        assert_eq!(format!("{:?}", m.strategy), format!("{:?}", full.strategy), "{name}");
    }
}

#[test]
fn incremental_runs_match_full_ones() {
    for (name, src) in shipped_indicators() {
        check_incremental(&name, &src);
    }
}

/// The same, with what the front end alone gives: var, history, windows of
/// slots, strings, logs and alerts.
#[test]
fn incremental_runs_of_slots_match_full_ones() {
    check_incremental(
        "slots",
        "//@version=6
indicator(\"slots\")
var float a = na
a := nz(a[1]) + close
plot(a)
plot(a[6])
plot(a[bar_index % 17])
var string s = \"\"
if bar_index % 50 == 0
    s += \"x\"
var k = 0
while k < bar_index
    k += 7
f(x) => x[3] + x[1]
g = if close > open
    f(close)
else
    f(open)
plot(g)
plot(k)
if close > open
    alert(s)
    log.info(\"{0} {1}\", s, close)
alertcondition(close > open)
p1 = plot(high, color = close > open ? color.red : color.blue)
p2 = plot(low)
fill(p1, p2)
bgcolor(close > open ? color.green : na)
plotshape(close > open)
",
    );
}

#[test]
fn live_close_parity() {
    let mut scripts: Vec<(String, Arc<Script>)> =
        ["chan", "smc", "linreg", "rsi_div", "supertrend", "strat_ma_cross", "strat_supertrend", "strat_trend"]
            .map(|n| (n.to_owned(), compiled(&shipped(n))))
            .into();
    for (name, body) in [
        ("confirmed", "plot(barstate.isconfirmed ? close : open)"),
        ("last-history", "plot(barstate.islastconfirmedhistory ? close : na)\nplot(last_bar_index)"),
        (
            "security",
            "[c,h] = request.security(syminfo.tickerid, \"4H\", [close, ta.ema(high, 3)])\nplot(c)\nplot(h)\nplot(request.security(syminfo.tickerid, \"60\", barstate.isconfirmed ? close : open))",
        ),
        ("lookahead", "plot(request.security(ticker.heikinashi(syminfo.tickerid), \"4H\", close, lookahead=barmerge.lookahead_on))"),
        (
            "locals",
            "var float a = na
a := nz(a[1]) + close
plot(a[6])
plot(a[bar_index % 17])
var p = array.from(1, 2, 3)
if barstate.islast
    x = p.pop()
    p.push(close)
    p.set(0, x)
    p.reverse()
plot(p.first())",
        ),
        (
            "objects",
            "var t = table.new(position.top_right, 1, 1)
var a = array.new<chart.point>()
if barstate.islast
    a.push(chart.point.from_index(bar_index - 1, high))
    a.push(chart.point.from_index(bar_index, close))
    polyline.new(a)
    table.cell(t, 0, 0, str.tostring(close))
    label.new(bar_index, close, str.tostring(a.size()))",
        ),
    ] {
        scripts.push((name.to_owned(), compiled(&format!("//@version=6\nindicator(\"test\")\n{body}"))));
    }
    for (name, s) in scripts {
        let mut bars = test_bars(264);
        let mut env = Env { interval_ms: 3_600_000, period: "60".into(), ..Env::default() };
        let mut m: Option<Machine> = None;
        for n in 258..=bars.len() {
            for closed in [false, true] {
                env.last_closed = closed;
                bars[n - 1].c += 0.125;
                let got = s.run(m.take(), &bars[..n], &[], 0, env.clone());
                let want = s.run(None, &bars[..n], &[], 0, env.clone());
                compare_machines(&got, &want);
                if closed || n > 258 {
                    assert!(!((name == "chan" || name == "smc") && got.last_from == 0), "{name}: unexpected full replay");
                    if name == "security" || name == "lookahead" {
                        for request in got.secs.values() {
                            let from = request.sub.as_ref().map(|s| s.last_from);
                            assert_ne!(from, Some(0), "{name}: security expression rebuilt its closed history");
                        }
                    }
                }
                m = Some(got);
            }
        }
    }
}

#[test]
fn live_calendar_invalidation() {
    let s = compiled("//@version=6\nindicator(\"dates\")\nplot(time(\"D\"))");
    let bars = test_bars(200);
    let day = 86_400_000i64;
    let calendar = |offset: i64| -> DayOf { Arc::new(move |ts: i64| (ts + offset) / day * day - offset) };
    let mut env = Env { period: "60".into(), interval_ms: 3_600_000, day_of: Some(calendar(0)), ..Env::default() };
    let m = s.run(None, &bars, &[], 0, env.clone());
    env.day_of = Some(calendar(0));
    env.last_closed = true;
    let m = s.run(Some(m), &bars, &[], 0, env.clone());
    assert_eq!(m.last_from, bars.len() - 1, "equivalent calendar replayed history");
    env.day_of = Some(calendar(3_600_000));
    env.last_closed = false;
    let m = s.run(Some(m), &bars, &[], 0, env.clone());
    compare_machines(&m, &s.run(None, &bars, &[], 0, env));
    assert_eq!(m.last_from, 0, "calendar change missed");
}

/// A calendar change is found without ta functions too: session.isfirstbar.
#[test]
fn session_calendar_invalidation() {
    let s = compiled("//@version=6\nindicator(\"dates\")\nplot(session.isfirstbar ? 1 : 0)");
    let bars = test_bars(100);
    let day = 86_400_000i64;
    let calendar = |offset: i64| -> DayOf { Arc::new(move |ts: i64| (ts + offset) / day) };
    let mut env = Env { period: "60".into(), interval_ms: 3_600_000, day_of: Some(calendar(0)), ..Env::default() };
    let m = s.run(None, &bars, &[], 0, env.clone());
    env.day_of = Some(calendar(0));
    let m = s.run(Some(m), &bars, &[], 0, env.clone());
    assert_eq!(m.last_from, bars.len() - 1);
    env.day_of = Some(calendar(3_600_000));
    let m = s.run(Some(m), &bars, &[], 0, env.clone());
    assert_eq!(m.last_from, 0, "calendar change missed");
    compare_machines(&m, &s.run(None, &bars, &[], 0, env));
}

#[test]
fn live_close_invalidation() {
    let s = compiled("//@version=6\nindicator(\"test\")\np=input.float(2)\nplot(ta.cum(close*p))");
    let mut bars = test_bars(200);
    let mut env = Env::default();
    let m = s.run(None, &bars, &[3.0], 0, env.clone());
    bars[42].c += 1.0;
    env.last_closed = true;
    let m = s.run(Some(m), &bars, &[3.0], 0, env.clone());
    compare_machines(&m, &s.run(None, &bars, &[3.0], 0, env.clone()));
    env.last_closed = false;
    let m = s.run(Some(m), &bars, &[4.0], 0, env.clone());
    compare_machines(&m, &s.run(None, &bars, &[4.0], 0, env));
}

#[test]
fn lazy_script_declarations_and_concurrent_run() {
    for (name, src) in shipped_indicators() {
        let eager = compiled(&src);
        let lazy = compile_lazy(&src).unwrap_or_else(|e| panic!("{name}: {e}"));
        let declared = |s: &Script| {
            format!(
                "{:?}",
                (
                    (&s.title, &s.short, s.overlay, s.precision, &s.format, s.version, &s.inputs, &s.plots),
                    (&s.hlines, &s.fills, &s.bgs, &s.barcolors, &s.shapes, &s.alerts, s.has_alert_call, s.force_overlay),
                    (s.has_lines, s.has_boxes, s.has_labels, s.has_polylines, s.has_line_fills, s.has_tables),
                    (s.max_labels, s.max_lines, s.max_boxes, s.max_polylines, s.is_strategy, &s.strategy, &s.warnings),
                )
            )
        };
        assert_eq!(declared(&eager), declared(&lazy), "{name}: lazy metadata differs");
        let bars = test_bars(100);
        let env = Env { period: "60".into(), interval_ms: 3_600_000, ..Env::default() };
        let want = eager.run(None, &bars, &[], 0, env.clone());
        std::thread::scope(|scope| {
            let runs = [(); 2].map(|()| scope.spawn(|| lazy.run(None, &bars, &[], 0, env.clone())));
            for m in runs {
                compare_machines(&m.join().expect("run"), &want);
            }
        });
    }
}

#[test]
fn confirmed_chan() {
    let src = shipped("chan").replacen("showFx = input.bool(false", "showFx = input.bool(true", 1)
        + "\nplot(request.security(syminfo.tickerid, '240', ta.ema(close, 20)[1], lookahead=barmerge.lookahead_on))\n";
    let s = compiled(&src);
    let mut bars = test_bars(3000);
    let env = Env { period: "60".into(), interval_ms: 3_600_000, ..Env::default() };
    let mut m = s.run(None, &bars, &[], 0, env.clone());
    assert!(m.err.is_none(), "{:?}", m.err);
    for _ in 0..4 {
        bars[2999].c += 0.05;
        m = s.run(Some(m), &bars, &[], 2999, env.clone());
        compare_machines(&m, &s.run(None, &bars, &[], 0, env.clone()));
    }
}

/// security_live_test.go: what a request fixes to closed bars is not run
/// again as the newest bar changes.
#[test]
fn confirmed_security_live() {
    for expression in ["ta.ema(close, 20)[1]", "[ta.ema(close, 20)[1], close[2]]", "close[1.9]"] {
        let (s, env) = requesting(expression);
        let mut bars = five_minutes(265);
        let mut m: Option<Machine> = None;
        for n in 258..=bars.len() {
            for closed in [false, true] {
                let want = m.as_ref().map_or(0, |m| m.n - 1);
                let env = Env { last_closed: closed, ..env.clone() };
                bars[n - 1].c += 0.125;
                let got = s.run(m.take(), &bars[..n], &[], 0, env.clone());
                compare_machines(&got, &s.run(None, &bars[..n], &[], 0, env));
                assert_eq!(got.last_from, want, "{expression}: replayed history on {n} bars");
                m = Some(got);
            }
        }
    }
}

#[test]
fn developing_security_still_repaints() {
    for expression in ["close", "close[0]", "close[0.9]", "[close[1], close]", "request.security(syminfo.tickerid, '240', close, lookahead=barmerge.lookahead_on)[1]"] {
        let (s, env) = requesting(expression);
        let mut bars = five_minutes(263);
        let m = s.run(None, &bars, &[], 0, env.clone());
        bars.last_mut().unwrap().c += 100.0;
        let got = s.run(Some(m), &bars, &[], bars.len() - 1, env.clone());
        compare_machines(&got, &s.run(None, &bars, &[], 0, env.clone()));
        assert_eq!(got.last_from, 0, "{expression}: a developing request did not repaint history");
    }
}

/// A script plotting `expression` of the hour, on a five minute chart.
fn requesting(expression: &str) -> (Arc<Script>, Env) {
    let (decl, plot) = if expression.starts_with('[') { ("[value, second]", "plot(value)\nplot(second)") } else { ("value", "plot(value)") };
    let src = format!("//@version=6\nindicator('confirmed')\n{decl} = request.security(syminfo.tickerid, '60', {expression}, lookahead=barmerge.lookahead_on)\n{plot}");
    (compiled(&src), Env { period: "5".into(), interval_ms: 300_000, ..Env::default() })
}

fn five_minutes(n: usize) -> Vec<Bar> {
    let mut bars = test_bars(n);
    for (i, b) in bars.iter_mut().enumerate() {
        b.t = i as i64 * 300_000;
    }
    bars
}
