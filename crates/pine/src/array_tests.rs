//! array_test.go, array_version_test.go, array_percentile_test.go and
//! array_bounds_test.go.

use rb_lang::tf;

use crate::tests::*;
use crate::*;

/// Running the newest bar again as it changes, and each new one as it comes,
/// gives what running every bar from the start does.
pub(crate) fn check_incremental(name: &str, src: &str) {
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
        let from = if m.is_some() { n - 2 } else { 0 };
        let got = s.run(m.take(), &partial, &[], from, env.clone());
        m = Some(s.run(Some(got), &all[..n], &[], n - 1, env.clone()));
    }
    let m = m.expect("ran");
    let full = s.run(None, &all, &[], 0, env);
    compare_machines(&m, &full);
    assert!(m.err.is_none(), "{name}: {:?}", m.err);
}

fn run_bare(src: &str, bars: &[Bar]) -> Machine {
    compiled(src).run(None, bars, &[], 0, Env::default())
}

const ARRAYS: &str = r#"//@version=6
indicator("x")
var array<float> last3 = array.new<float>()
last3.push(close)
if last3.size() > 3
    last3.shift()
float total = 0
for v in last3
    total += v
float w = 0
for [i, v] in last3
    w += i * v
int[] tmp = array.from(3, 1, 2)
array.sort(tmp, order.descending)
fresh = array.new_float(2, close)
plot(total, "sum3")
plot(array.indexof(last3, close), "pos")
plot(tmp.get(0) * 10 + tmp.last(), "sorted")
plot(fresh.sum(), "fresh")
plot(w, "weighted")
"#;

#[test]
fn arrays() {
    let (_, m) = run(ARRAYS, &closes(&[1.0, 2.0, 3.0, 4.0, 5.0]));
    check_plot(&m, 0, &[1.0, 3.0, 6.0, 9.0, 12.0]);
    check_plot(&m, 1, &[0.0, 1.0, 2.0, 2.0, 2.0]);
    check_plot(&m, 2, &[31.0; 5]);
    check_plot(&m, 3, &[2.0, 4.0, 6.0, 8.0, 10.0]);
    check_plot(&m, 4, &[0.0, 2.0, 8.0, 11.0, 14.0]);
    assert_eq!(m.arrs.by_id.len(), 1); // last3: the others were dropped
}

#[test]
fn arrays_run_again() {
    check_incremental("arrays", ARRAYS);
}

/// A call that gives nothing, last in an if, a switch or a function, runs.
#[test]
fn void_call_ending_a_block() {
    let src = "//@version=6\nindicator(\"x\")\nvar a = array.new_float()\nadd(v) =>\n    a.push(v)\nif close > 2\n    a.push(close)\nswitch\n    close > 3 => a.push(close)\nadd(0)\nplot(a.size())\n";
    let (_, m) = run(src, &closes(&[1.0, 2.0, 3.0, 4.0]));
    check_plot(&m, 0, &[1.0, 2.0, 4.0, 7.0]);
}

#[test]
fn index_out_of_range() {
    let m = run_bare("indicator(\"x\")\na = array.new_float(2)\nplot(a.get(5))", &closes(&[1.0]));
    assert!(m.err.as_ref().is_some_and(|e| e.msg.contains("超出范围")), "{:?}", m.err);
}

#[test]
fn binary_search() {
    let src = "//@version=5\nindicator(\"x\")\na = array.from(1, 3, 3, 5)\nplot(a.binary_search(3))\nplot(a.binary_search(4))\nplot(a.binary_search_leftmost(4))\nplot(a.binary_search_rightmost(4))\nplot(a.binary_search_leftmost(3))\nplot(a.binary_search_rightmost(3))\n";
    let (_, m) = run(src, &closes(&[1.0]));
    for (j, w) in [1.0, -1.0, 2.0, 3.0, 1.0, 2.0].into_iter().enumerate() {
        check_plot(&m, j, &[w]);
    }
}

#[test]
fn negative_indices_by_version() {
    // Version 0 is a script without //@version, which TradingView runs as v1.
    for version in [0, 5, 6] {
        let header = if version > 0 { format!("//@version={version}\n") } else { String::new() };
        for (name, body, want) in [
            ("get", "plot(a.get(-1))", 20.0),
            ("set", "a.set(-1, 30)\nplot(a.get(1))", 30.0),
            ("insert", "a.insert(-1, 30)\nplot(a.get(1))", 30.0),
            ("remove", "plot(a.remove(-1))", 20.0),
        ] {
            let src = format!("{header}indicator(\"Array boundary\")\na = array.from(10, 20)\n{body}");
            let m = run_bare(&src, &closes(&[1.0]));
            if version < 6 {
                let want = tf!("数组下标 %v 超出范围（数组有 %d 个元素）", -1.0, 2);
                assert_eq!(m.err.as_ref().map(|e| e.msg.as_str()), Some(want.as_str()), "v{version}/{name}");
                continue;
            }
            assert!(m.err.is_none(), "v{version}/{name}: {:?}", m.err);
            check_plot(&m, 0, &[want]);
        }
    }
    for version in [5, 6] {
        let src = format!("//@version={version}\nindicator(\"Array boundary\")\na=array.from(10,20)\nplot(a.get(-3))");
        let m = run_bare(&src, &closes(&[1.0]));
        let want = tf!("数组下标 %v 超出范围（数组有 %d 个元素）", -3.0, 2);
        assert_eq!(m.err.as_ref().map(|e| e.msg.as_str()), Some(want.as_str()));
    }
}

#[test]
fn last_and_pop_in_version_5() {
    let src = "//@version=5\nindicator(\"Array tail\")\na = array.from(10, 20)\nplot(a.last())\nplot(a.pop())\nplot(a.last())\n";
    let (_, m) = run(src, &closes(&[1.0]));
    check_plot(&m, 0, &[20.0]);
    check_plot(&m, 1, &[20.0]);
    check_plot(&m, 2, &[10.0]);
}

#[test]
fn percentile_linear_interpolation() {
    // TradingView's 1-based rank n*p/100 + 0.5, as PyneCore measured it.
    for (values, p, want) in [
        ("30.0, 10.0, 20.0", "0", 10.0),
        ("30.0, 10.0, 20.0", "100", 30.0),
        ("30.0, 10.0, 20.0", "50", 20.0),
        ("30.0, 10.0, 20.0", "25", 12.5),
        ("30.0, 10.0, 20.0", "75", 27.5),
        ("10.0, 20.0", "12.5", 10.0),
        ("10.0, 20.0, 30.0, 40.0", "50", 25.0),
        ("-10.0, -30.0", "50", -20.0),
        ("30, 10, 20", "25", 12.5),
        ("7.0", "25", 7.0),
        ("30.0, float(na), 10.0", "25", NA),
        ("30.0, float(na), 10.0", "50", 30.0),
        ("30.0, float(na), 10.0", "100", NA),
        ("float(na)", "50", NA),
        ("10.0, 20.0", "na", NA),
    ] {
        let src = format!("//@version=6\nindicator(\"percentile\")\na = array.from({values})\nplot(array.percentile_linear_interpolation(a, {p}))\nplot(a.percentile_linear_interpolation(percentage = {p}))\nplot(array.get(a, 0))\n");
        let (_, m) = run(&src, &closes(&[1.0]));
        check_plot(&m, 0, &[want]);
        check_plot(&m, 1, &[want]);
    }
}

#[test]
fn percentile_keeps_source_order() {
    let src = "//@version=6\nindicator(\"percentile order\")\na = array.from(30.0, 10.0, 20.0)\nplot(array.percentile_linear_interpolation(percentage=25, id=a))\nplot(a.get(0))\nplot(a.get(1))\nplot(a.get(2))\nempty = array.new<float>()\nplot(empty.percentile_linear_interpolation(50))\n";
    let (_, m) = run(src, &closes(&[1.0]));
    for (j, w) in [12.5, 30.0, 10.0, 20.0, NA].into_iter().enumerate() {
        check_plot(&m, j, &[w]);
    }
}

#[test]
fn percentile_requires_percentage() {
    for call in ["array.percentile_linear_interpolation(a)", "a.percentile_linear_interpolation()"] {
        let src = format!("//@version=6\nindicator(\"percentile\")\na = array.from(10.0, 20.0)\nplot({call})\n");
        let Err(e) = compile(&src) else { panic!("{call} compiled") };
        assert!(e.msg.contains("percentage"), "{call}: {e}");
    }
}

#[test]
fn percentile_live_parity() {
    check_incremental(
        "array percentile",
        "//@version=6\nindicator(\"live percentile\")\nvar a = array.new<float>()\na.push(close)\nif a.size() > 5\n    a.shift()\nplot(a.percentile_linear_interpolation(25))\nplot(a.percentile_linear_interpolation(75))\n",
    );
}

#[test]
fn percentile_out_of_range() {
    for p in ["-1", "100.5"] {
        let src = format!("//@version=6\nindicator(\"percentile\")\na = array.from(10.0, 20.0)\nplot(a.percentile_linear_interpolation({p}))\n");
        let m = compiled(&src).run(None, &closes(&[1.0, 2.0]), &[], 0, test_env());
        assert!(m.err.as_ref().is_some_and(|e| e.bar == 0), "percentage {p}: {:?}", m.err);
    }
}

#[test]
fn index_out_of_bounds_classification() {
    for (name, body, index, size, bounds, version) in [
        ("get", "a = array.new_float(2)\nplot(a.get(2))", 2.0, 2, true, 6),
        ("set", "a = array.new_float(2)\na.set(2, 7)", 2.0, 2, true, 6),
        ("negative get", "a = array.new_float(2)\nplot(a.get(-3))", -3.0, 2, true, 6),
        ("negative set", "a = array.new_float(2)\na.set(-3, 7)", -3.0, 2, true, 6),
        ("empty", "a = array.new_float()\nplot(a.get(0))", 0.0, 0, true, 6),
        ("na index", "a = array.new_float(2)\nplot(a.get(na))", NA, 2, false, 6),
        ("empty pop", "a = array.new_float()\nplot(a.pop())", -1.0, 0, true, 6),
        ("v5 negative get", "a = array.new_float(2)\nplot(a.get(-1))", -1.0, 2, false, 5),
        ("v5 empty pop", "a = array.new_float()\nplot(a.pop())", -1.0, 0, true, 5),
        ("v5 get past end", "a = array.new_float(2)\nplot(a.get(2))", 2.0, 2, true, 5),
        ("invalid size", "a = array.new_float(-1)\nplot(a.size())", 0.0, 0, false, 6),
        ("na array", "a = array.new_float(2)\na := na\nplot(a.get(0))", 0.0, 0, false, 6),
        ("array limit", "a = array.new_float(100001)\nplot(a.size())", 0.0, 0, false, 6),
        ("runtime error", "runtime.error(\"数组下标 2 超出范围（数组有 2 个元素）\")", 0.0, 0, false, 6),
    ] {
        let m = run_bare(&format!("//@version={version}\nindicator(\"x\")\n{body}"), &closes(&[1.0]));
        let e = m.err.as_ref().unwrap_or_else(|| panic!("{name}: no error"));
        assert!(e.array_index_out_of_bounds == bounds && e.bar == 0, "{name}: {e:?}");
        if index != 0.0 || size != 0 || bounds {
            assert_eq!(e.msg, tf!("数组下标 %v 超出范围（数组有 %d 个元素）", index, size), "{name}");
        }
    }
}
