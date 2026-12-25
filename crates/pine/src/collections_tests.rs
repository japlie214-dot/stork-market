//! collections_test.go.

use crate::array::array_tests::check_incremental;
use crate::tests::*;
use crate::*;

const TEXT_ARRAYS: &str = r#"//@version=6
indicator("x")
var array<string> seen = array.new<string>()
seen.push(close > 2 ? "up" : "down")
string[] parts = str.split("b,a,c", ",")
parts.sort()
names = array.from("x", "y")
string joined = parts.join("-")
string first = seen.first()
n = 0
for s in names
    n += str.length(s)
plot(joined == "a-b-c" ? 1 : 0, "join")
plot(seen.indexof("up"), "indexof")
plot(first == "down" ? 1 : 0, "first")
plot(n, "loop")
plot(seen.size(), "size")
"#;

#[test]
fn text_arrays() {
    let (_, m) = run(TEXT_ARRAYS, &closes(&[1.0, 2.0, 3.0, 4.0]));
    check_plot(&m, 0, &[1.0; 4]);
    check_plot(&m, 1, &[-1.0, -1.0, 2.0, 2.0]);
    check_plot(&m, 2, &[1.0; 4]);
    check_plot(&m, 3, &[2.0; 4]);
    check_plot(&m, 4, &[1.0, 2.0, 3.0, 4.0]);
}

#[test]
fn text_arrays_run_again() {
    check_incremental("text arrays", TEXT_ARRAYS);
}

const MAPS: &str = r#"//@version=6
indicator("x")
var map<string, float> last = map.new<string, float>()
var counts = map.new<int, int>()
dir = close > close[1] ? "up" : "down"
prev = last.put(dir, close)
counts.put(dayofweek, nz(counts.get(dayofweek)) + 1)
copied = last.copy()
copied.remove("down")
total = 0.0
string ks = ""
for [k, v] in last
    total += v
    ks += k
plot(last.get("up"), "up")
plot(nz(prev, -1), "prev")
plot(last.size(), "size")
plot(copied.contains("down") ? 1 : 0, "copy")
plot(total, "loop")
plot(str.length(ks), "keys")
plot(array.sum(counts.values()), "counts")
"#;

#[test]
fn maps() {
    let (_, m) = run(MAPS, &closes(&[5.0, 6.0, 4.0, 7.0]));
    check_plot(&m, 0, &[NA, 6.0, 6.0, 7.0]);
    check_plot(&m, 1, &[-1.0, -1.0, 5.0, 6.0]);
    check_plot(&m, 2, &[1.0, 2.0, 2.0, 2.0]);
    check_plot(&m, 3, &[0.0; 4]);
    check_plot(&m, 4, &[5.0, 11.0, 10.0, 11.0]);
    check_plot(&m, 5, &[4.0, 6.0, 6.0, 6.0]);
    check_plot(&m, 6, &[1.0, 2.0, 3.0, 4.0]);
}

#[test]
fn maps_run_again() {
    check_incremental("maps", MAPS);
}

const MATRICES: &str = r#"//@version=6
indicator("x")
var matrix<float> hist = matrix.new<float>(0, 2)
hist.add_row(hist.rows(), array.from(close, volume))
m = matrix.new<float>(2, 2, 0)
m.set(0, 0, 1), m.set(0, 1, 2), m.set(1, 0, 3), m.set(1, 1, 4)
inv = m.inv()
sq = matrix.mult(m, m)
t = m.transpose()
s = matrix.sum(m, 10)
m.add_col(2, array.from(5, 6))
gone = m.remove_row(0)
names = matrix.new<string>(1, 2, "a")
names.set(0, 1, "b")
plot(m.rows(), "rows after")
plot(matrix.det(t), "det")
plot(inv.get(1, 0), "inv")
plot(sq.get(1, 1), "mult")
plot(t.get(0, 1), "transpose")
plot(s.avg(), "sum")
plot(m.columns() * 10 + gone.sum(), "shape")
plot(hist.rows(), "rows")
plot(hist.col(0).sum(), "col")
plot(names.get(0, 1) == "b" ? str.length(names.row(0).join("")) : -1, "text")
"#;

#[test]
fn matrices() {
    let (_, m) = run(MATRICES, &closes(&[1.0, 2.0, 3.0]));
    for (j, w) in [1.0, -2.0, 1.5, 22.0, 3.0, 12.5, 38.0].into_iter().enumerate() {
        check_plot(&m, j, &[w; 3]);
    }
    check_plot(&m, 7, &[1.0, 2.0, 3.0]);
    check_plot(&m, 8, &[1.0, 3.0, 6.0]);
    check_plot(&m, 9, &[2.0; 3]);
}

#[test]
fn matrices_run_again() {
    check_incremental("matrices", MATRICES);
}

const ENUMS: &str = r#"//@version=6
indicator("我的指标", overlay = true)
enum tz
    utc  = "UTC"
    exch = ""
    ny
enum Side
    long
    short
tz zone = input.enum(tz.exch, "Zone")
side = close > open ? Side.long : Side.short
var hits = map.new<Side, int>()
hits.put(side, nz(hits.get(side)) + 1)
code = switch zone
    tz.utc  => 1
    tz.exch => 2
    => 3
plot(code, "zone")
plot(str.length(str.tostring(zone)), "title")
plot(str.tostring(tz.ny) == "ny" ? 1 : 0, "name")
plot(side == Side.long ? 1 : 0, "side")
plot(nz(hits.get(Side.long)), "long")
"#;

#[test]
fn enums() {
    let mut bars = closes(&[1.0, 2.0, 3.0]);
    (bars[0].o, bars[2].o) = (0.0, 2.0); // up bars: long
    let (s, m) = run(ENUMS, &bars);
    let input = &s.inputs[0];
    assert!(input.kind == "string" && input.def == 1.0 && input.options.join("|") == "UTC|exch|ny", "{input:?}");
    for (j, w) in [[2.0, 2.0, 2.0], [0.0, 0.0, 0.0], [1.0, 1.0, 1.0], [1.0, 0.0, 1.0], [1.0, 1.0, 2.0]].iter().enumerate()
    {
        check_plot(&m, j, w);
    }
    let m = s.run(Some(m), &bars, &[0.0], 0, test_env());
    check_plot(&m, 0, &[1.0; 3]);
    check_plot(&m, 1, &[3.0; 3]);
}

#[test]
fn enum_input_options_are_fields() {
    let src = "//@version=6\nindicator(\"x\")\nenum E\n    a\n    b\nv = input.enum(E.a, \"E\", options = [E.a, 7])\nplot(0)";
    let Err(e) = compile(src) else { panic!("compiled") };
    assert!(e.msg.contains("options"), "{e}");
}
