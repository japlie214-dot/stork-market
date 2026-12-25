//! timenow_test.go.

use super::*;
use crate::run::now_ms;

/// A negative sentinel distinguishes replay from two executions in the same
/// millisecond without sleeping or replacing the process clock.
#[track_caller]
fn check_timenow_execution(m: &Machine, from: usize, before: i64, after: i64) {
    assert!(m.err.is_none(), "{:?}", m.err);
    for (i, &got) in m.plots[0].iter().enumerate() {
        if i < from {
            assert_eq!(got, -1.0, "historical bar {i} replayed: timenow={got}, want sentinel -1");
        } else {
            assert!(
                got >= before as f64 && got <= after as f64,
                "bar {i}: timenow={got}, want current execution in [{before}, {after}]"
            );
        }
    }
    assert_eq!(m.last_from, from, "replayed from");
}

#[test]
fn realtime_keeps_history() {
    let src = "//@version=6
indicator(\"timenow alerts\")
now = timenow
plot(now)
plot(close)
if barstate.islast
    alert(str.tostring(now, \"#\"), alert.freq_all)
";
    for from in [0, 3] {
        let s = compiled(src);
        let mut bars = closes(&[1.0, 2.0, 3.0, 4.0]);
        let mut m = s.run(None, &bars, &[], 0, Env::default());
        assert!(m.err.is_none(), "{:?}", m.err);
        for close in [9.0, 11.0] {
            m.plots[0].fill(-1.0);
            bars[3].c = close;
            let before = now_ms();
            m = s.run(Some(m), &bars, &[], from, Env::default());
            check_timenow_execution(&m, 3, before, now_ms());
            check_plot(&m, 1, &[1.0, 2.0, 3.0, close]);
            assert!(m.alert_calls.len() == 1 && m.alert_calls[0].bar == 3, "alerts after tick: {:?}", m.alert_calls);
            let stamp: f64 = m.alert_calls[0].message.parse().expect("alert timestamp");
            assert_eq!(stamp, m.plots[0][3]);
        }
    }
}

#[test]
fn recursive_state_on_close_and_append() {
    let s = compiled(
        "//@version=6
indicator(\"timenow state\")
plot(timenow)
var float total = na
total := nz(total[1]) + close
var values = array.new_float()
values.push(close)
plot(total)
plot(values.sum())
plot(values.size())
plot(barstate.isconfirmed ? total : -total)
",
    );
    let mut m: Option<Machine> = None;
    for (name, cs, totals, from, closed) in [
        ("initial", vec![1.0, 2.0, 3.0], vec![1.0, 3.0, 6.0], 0, false),
        ("tick", vec![1.0, 2.0, 4.0], vec![1.0, 3.0, 7.0], 2, false),
        ("close", vec![1.0, 2.0, 5.0], vec![1.0, 3.0, 8.0], 2, true),
        ("append", vec![1.0, 2.0, 5.0, 7.0], vec![1.0, 3.0, 8.0, 15.0], 2, false),
        ("new-bar-tick", vec![1.0, 2.0, 5.0, 9.0], vec![1.0, 3.0, 8.0, 17.0], 3, false),
        ("new-bar-close", vec![1.0, 2.0, 5.0, 9.0], vec![1.0, 3.0, 8.0, 17.0], 3, true),
        ("second-append", vec![1.0, 2.0, 5.0, 9.0, 11.0], vec![1.0, 3.0, 8.0, 17.0, 28.0], 3, false),
    ] {
        if let Some(m) = &mut m {
            m.plots[0].fill(-1.0);
        }
        let before = now_ms();
        let env = Env { last_closed: closed, ..Env::default() };
        let got = s.run(m.take(), &closes(&cs), &[], from, env);
        check_timenow_execution(&got, from, before, now_ms());
        check_plot(&got, 1, &totals);
        check_plot(&got, 2, &totals);
        for (i, &total) in totals.iter().enumerate() {
            assert_eq!(got.plots[3][i], (i + 1) as f64, "{name}: bar {i}: array size");
            let total = if i == totals.len() - 1 && !closed { -total } else { total };
            assert_eq!(got.plots[4][i], total, "{name}: bar {i}: confirmed total");
        }
        m = Some(got);
    }
}

#[test]
fn full_rebuild() {
    let src = "//@version=6
indicator(\"timenow invalidation\")
scale = input.float(2)
plot(timenow)
var float total = 0
total += close * scale
plot(total)
";
    for (name, cs, scale, from, fresh, totals) in [
        ("input-change", vec![1.0, 2.0, 3.0, 4.0], 3.0, 0, false, vec![3.0, 9.0, 18.0, 30.0]),
        ("history-change", vec![1.0, 20.0, 3.0, 4.0], 2.0, 0, false, vec![2.0, 42.0, 48.0, 56.0]),
        ("out-of-order", vec![1.0, 2.0, 3.0, 4.0], 2.0, 1, false, vec![2.0, 6.0, 12.0, 20.0]),
        ("shorter-history", vec![1.0, 2.0, 3.0], 2.0, 0, false, vec![2.0, 6.0, 12.0]),
        ("fresh-machine", vec![1.0, 2.0, 3.0, 4.0], 2.0, 0, true, vec![2.0, 6.0, 12.0, 20.0]),
    ] {
        let s = compiled(src);
        let mut m = s.run(None, &closes(&[1.0, 2.0, 3.0, 4.0]), &[2.0], 0, Env::default());
        assert!(m.err.is_none(), "{:?}", m.err);
        for row in &mut m.plots {
            row.fill(-1.0);
        }
        let before = now_ms();
        let m = s.run((!fresh).then_some(m), &closes(&cs), &[scale], from, Env::default());
        check_timenow_execution(&m, 0, before, now_ms());
        assert_eq!(m.plots[1].len(), totals.len(), "{name}");
        check_plot(&m, 1, &totals);
    }
}
