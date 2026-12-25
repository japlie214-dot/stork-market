//! percentile_test.go. The rest of builtins.go's tests are in pine.rs.

use crate::tests::{NA, check_plot, closes, run, test_bars};

#[test]
fn percentile_nearest_rank() {
    let (_, m) = run(
        "//@version=6
indicator(\"Percentiles\")
plot(ta.percentile_nearest_rank(close, 4, 0))
plot(ta.percentile_nearest_rank(close, 4, 25))
plot(ta.percentile_nearest_rank(close, 4, 50))
plot(ta.percentile_nearest_rank(close, 4, 75))
plot(ta.percentile_nearest_rank(close, 4, 97))
plot(ta.percentile_nearest_rank(close, 4, 100))
plot(ta.percentile_nearest_rank(percentage=50, length=4, source=close))
plot(ta.percentile_nearest_rank(close, 1, 97))
",
        &closes(&[8.0, 2.0, 6.0, 4.0, 10.0]),
    );
    // Sorted windows: 2 4 6 8 at bar 3, 2 4 6 10 at bar 4.
    let want: [[f64; 5]; 8] = [
        [NA, NA, NA, 2.0, 2.0],
        [NA, NA, NA, 2.0, 2.0],
        [NA, NA, NA, 4.0, 4.0],
        [NA, NA, NA, 6.0, 6.0],
        [NA, NA, NA, 8.0, 10.0],
        [NA, NA, NA, 8.0, 10.0],
        [NA, NA, NA, 4.0, 4.0],
        [8.0, 2.0, 6.0, 4.0, 10.0],
    ];
    for (j, w) in want.iter().enumerate() {
        check_plot(&m, j, w);
    }
}

#[test]
fn percentile_nearest_rank_missing_values() {
    let (_, m) = run(
        "//@version=6
indicator(\"Missing values\")
plot(ta.percentile_nearest_rank(close, 3, 50))
plot(ta.percentile_nearest_rank(close, 3, 100))
",
        &closes(&[NA, NA, NA, 8.0, NA, 2.0, 6.0, 4.0]),
    );
    check_plot(&m, 0, &[NA, NA, NA, 8.0, 8.0, 2.0, 2.0, 4.0]);
    check_plot(&m, 1, &[NA, NA, NA, 8.0, 8.0, 8.0, 6.0, 6.0]);
}

#[test]
fn percentile_nearest_rank_integer_boundary() {
    let (_, m) = run(
        "//@version=6
indicator(\"Integer rank\")
plot(ta.percentile_nearest_rank(bar_index, 100, 100 - 93))
",
        &test_bars(100),
    );
    assert_eq!(m.plots[0][99], 6.0, "seventh percentile of 0..99");
}

#[test]
fn percentile_nearest_rank_conditional_and_dynamic() {
    let (_, m) = run(
        "//@version=6
indicator(\"Dynamic percentiles\")
float conditional = na
if bar_index == 4
    conditional := ta.percentile_nearest_rank(close, 3, 50)
plot(conditional)
plot(ta.percentile_nearest_rank(close, bar_index % 2 + 2, bar_index % 2 == 0 ? 25 : 100))
",
        &closes(&[8.0, 2.0, 6.0, 4.0, 10.0]),
    );
    check_plot(&m, 0, &[NA, NA, NA, NA, 6.0]);
    check_plot(&m, 1, &[NA, NA, 2.0, 6.0, 4.0]);
}

#[test]
fn percentile_nearest_rank_arguments() {
    for call in [
        "ta.percentile_nearest_rank(close, 5)",
        "ta.percentile_nearest_rank(\"close\", 5, 50)",
        "ta.percentile_nearest_rank(close, \"5\", 50)",
        "ta.percentile_nearest_rank(close, 5, \"50\")",
    ] {
        assert!(crate::compile(&format!("indicator(\"x\")\nplot({call})\n")).is_err(), "compiled {call}");
    }
}

#[test]
fn percentile_nearest_rank_incremental() {
    let s = crate::tests::compiled(
        "//@version=6
indicator(\"Percentile replay\")
f(source, length, percentage) => ta.percentile_nearest_rank(source, length, percentage)
plot(f(close, 7, 97))
plot(f(high, 5, 3))
plot(ta.percentile_nearest_rank(close, bar_index % 5 + 2, bar_index % 101))
",
    );
    let all = test_bars(120);
    let env = crate::tests::test_env();
    let mut m = s.run(None, &all[..50], &[], 0, env.clone());
    for n in 51..=all.len() {
        m = s.run(Some(m), &all[..n], &[], n - 2, env.clone());
        m = s.run(Some(m), &all[..n], &[], n - 1, env.clone());
        assert_eq!(m.last_from, n - 1, "n={n}");
    }
    crate::tests::compare_machines(&m, &s.run(None, &all, &[], 0, env));
}
