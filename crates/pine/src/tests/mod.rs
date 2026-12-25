//! The Go tests of the pine package's files the front end covers, ported. The
//! helpers are pine_test.go's.

use std::sync::Arc;

use crate::*;

mod compat_doc;
mod compile;
mod format;
mod indicators;
mod live;
mod pine;
mod timeformat;
mod timenow;

pub(crate) fn test_env() -> Env {
    Env {
        interval_ms: 3_600_000,
        period: "60".into(),
        day_of: Some(Arc::new(|t: i64| t / 86_400_000)),
        ..Env::default()
    }
}

pub(crate) fn compiled(src: &str) -> Arc<Script> {
    match crate::compile(src) {
        Ok(s) => s,
        Err(e) => panic!("line {}: {e}\n{src}", line(src, e.start)),
    }
}

pub(crate) fn run(src: &str, bars: &[Bar]) -> (Arc<Script>, Machine) {
    let s = compiled(src);
    let m = s.run(None, bars, &[], 0, test_env());
    assert!(m.err.is_none(), "{:?}\n{src}", m.err);
    (s, m)
}

pub(crate) fn closes(cs: &[f64]) -> Vec<Bar> {
    cs.iter()
        .enumerate()
        .map(|(i, &c)| Bar {
            t: i as i64 * 3_600_000,
            o: c,
            h: c + 1.0,
            l: c - 1.0,
            c,
            v: 10.0 * (i as f64 + 1.0),
            ..Bar::default()
        })
        .collect()
}

/// Bars swinging about, as builtin_test.go makes them.
pub(crate) fn test_bars(n: usize) -> Vec<Bar> {
    let mut p = 100.0;
    (0..n)
        .map(|i| {
            let o: f64 = p;
            let c = o * (1.0 + (i as f64 * 0.7).sin() * 0.01 + (i as f64 * 0.31).cos() * 0.006);
            p = c;
            Bar {
                t: i as i64 * 3_600_000,
                o,
                c,
                h: o.max(c) * 1.004,
                l: o.min(c) * 0.995,
                v: 100.0 + (i % 7) as f64 * 30.0,
                ..Bar::default()
            }
        })
        .collect()
}

pub(crate) const NA: f64 = f64::NAN;

pub(crate) fn near(a: f64, b: f64) -> bool {
    a.is_nan() && b.is_nan() || (a - b).abs() <= 1e-9 * f64::max(1.0, b.abs())
}

#[track_caller]
pub(crate) fn check_plot(m: &Machine, j: usize, want: &[f64]) {
    let got = &m.plots[j];
    for (i, &w) in want.iter().enumerate() {
        assert!(near(got[i], w), "plot {j}: {:?}, want {want:?}", &got[..want.len()]);
    }
}

/// A shipped indicator's source.
pub(crate) fn shipped(name: &str) -> String {
    let path = format!("{}/../../assets/indicators/{name}.pine", env!("CARGO_MANIFEST_DIR"));
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"))
}

pub(crate) fn shipped_indicators() -> Vec<(String, String)> {
    let dir = format!("{}/../../assets/indicators", env!("CARGO_MANIFEST_DIR"));
    let mut names: Vec<String> = std::fs::read_dir(&dir)
        .expect("assets/indicators")
        .filter_map(|e| e.ok()?.file_name().into_string().ok()?.strip_suffix(".pine").map(str::to_owned))
        .collect();
    names.sort();
    names.into_iter().map(|n| (n.clone(), shipped(&n))).collect()
}

fn bits(rows: &[Vec<f64>]) -> Vec<Vec<u64>> {
    rows.iter().map(|r| r.iter().map(|v| v.to_bits()).collect()).collect()
}

fn column_bits(cols: &[Column]) -> Vec<Vec<u64>> {
    cols.iter().map(|r| r.iter().map(|v| v.to_bits()).collect()).collect()
}

fn flat(row: &[f64]) -> Vec<u64> {
    row.iter().map(|v| v.to_bits()).collect()
}

/// Every output of m and want alike, floats by their bits (live_parity_test's
/// compareMachines).
#[track_caller]
pub(crate) fn compare_machines(m: &Machine, want: &Machine) {
    assert!(m.err.is_none() && want.err.is_none(), "execution failed: {:?} / {:?}", m.err, want.err);
    let from = m.last_from;
    macro_rules! same {
        ($($field:ident: $of:expr),* $(,)?) => {
            $(assert!($of(&m.$field) == $of(&want.$field), "{} differs after replay from {from}", stringify!($field));)*
        };
    }
    same!(
        plots: |v: &Vec<Vec<f64>>| bits(v),
        plot_colors: |v: &Vec<Column>| column_bits(v),
        plot_offset: |v: &Vec<i64>| v.clone(),
        plot_width: |v: &Vec<f64>| flat(v),
        plot_candles: |v: &Vec<CandleSeries>| format!("{v:?}"),
        hline_price: |v: &Vec<f64>| flat(v),
        hline_color: |v: &Vec<f64>| flat(v),
        fill_colors: |v: &Vec<Column>| column_bits(v),
        fill_top_val: |v: &Vec<Column>| column_bits(v),
        fill_bot_val: |v: &Vec<Column>| column_bits(v),
        fill_top_col: |v: &Vec<Column>| column_bits(v),
        fill_bot_col: |v: &Vec<Column>| column_bits(v),
        bg_colors: |v: &Vec<Vec<f64>>| bits(v),
        bg_off: |v: &Vec<i64>| v.clone(),
        bar_colors: |v: &Vec<Vec<f64>>| bits(v),
        bar_color_off: |v: &Vec<i64>| v.clone(),
        shape_vals: |v: &Vec<Vec<f64>>| bits(v),
        shape_cols: |v: &Vec<Vec<f64>>| bits(v),
        shape_text_cols: |v: &Vec<Vec<f64>>| bits(v),
        shape_off: |v: &Vec<i64>| v.clone(),
        alert_vals: |v: &Vec<Vec<f64>>| bits(v),
    );
    assert_eq!(m.display, want.display, "display differs after replay from {from}");
    assert_eq!(m.show_last, want.show_last, "show_last differs after replay from {from}");
    assert_eq!(m.alert_calls, want.alert_calls, "alert_calls differ after replay from {from}");
    assert_eq!(m.logs, want.logs, "logs differ after replay from {from}");
    assert_eq!(format!("{:?}", m.strategy), format!("{:?}", want.strategy), "strategy differs after replay from {from}");
    let drawings = |m: &Machine| {
        format!(
            "{:?}\n{:?}\n{:?}\n{:?}",
            m.labels(),
            m.lines(),
            m.boxes(),
            m.tables()
        )
    };
    assert_eq!(drawings(m), drawings(want), "drawings differ after replay from {from}");
}
