//! udt_test.go.

use crate::tests::*;
use crate::*;

const TYPES: &str = r#"//@version=6
indicator("x")
type pivot
    float price
    int bar = bar_index
    bool crossed
    string tag = "p"

type zone
    pivot top
    array<float> touches

var pivot last = pivot.new(close)
var zone z = zone.new(pivot.new(high), array.new<float>())
if close > last.price
    last.price := close
    last.tag += "+"
z.touches.push(close)
z.top.price := math.max(z.top.price, high)
p = pivot.new(price = low)
plot(last.price, "last")
plot(last.bar, "bar")
plot(last.crossed ? 1 : 0, "crossed")
plot(str.length(last.tag), "tag")
plot(z.touches.size(), "touches")
plot(z.top.price, "top")
plot(p.bar, "p")
"#;

#[test]
fn types() {
    let (_, m) = run(TYPES, &closes(&[3.0, 1.0, 4.0, 5.0]));
    let want = [
        [3.0, 3.0, 4.0, 5.0],
        [0.0; 4],
        [0.0; 4],
        [1.0, 1.0, 2.0, 3.0],
        [1.0, 2.0, 3.0, 4.0],
        [4.0, 4.0, 5.0, 6.0],
        [0.0, 1.0, 2.0, 3.0],
    ];
    for (j, w) in want.iter().enumerate() {
        check_plot(&m, j, w);
    }
    assert_eq!(m.obj.udts.by_id.len(), 3); // last, z and z.top
}

#[test]
fn types_run_again() {
    let s = compiled(TYPES);
    let mut bars = closes(&[3.0, 1.0, 4.0, 5.0]);
    let mut m = s.run(None, &bars[..3], &[], 0, Env::default());
    for c in [6.0, 7.0, 2.0] {
        bars[3] = closes(&[0.0, 0.0, 0.0, c])[3];
        m = s.run(Some(m), &bars, &[], 3, Env::default());
    }
    let whole = s.run(None, &bars, &[], 0, Env::default());
    for (j, plot) in whole.plots.iter().enumerate() {
        check_plot(&m, j, plot);
    }
}

#[test]
fn methods() {
    let (_, m) = run(
        r#"//@version=6
indicator("x")
type level
    float price
    int hits = 0
    line ln

method touch(level this, float x) =>
    if math.abs(x - this.price) <= 1
        this.hits += 1
    this

method total(array<level> ls) =>
    int n = 0
    for l in ls
        n += l.hits
    n

var levels = array.new<level>()
if bar_index % 2 == 0
    levels.unshift(level.new(close, ln = line.new(bar_index, close, bar_index + 1, close)))
    if levels.size() > 2
        levels.pop().ln.delete()
for l in levels
    l.touch(close)
plot(levels.total(), "total")
plot(levels.size(), "size")
plot(levels.first().price, "first")
plot(levels.get(0).touch(close + 100).hits, "chained")
"#,
        &closes(&[10.0, 10.5, 11.0, 30.0, 31.0]),
    );
    check_plot(&m, 0, &[1.0, 2.0, 4.0, 4.0, 2.0]);
    check_plot(&m, 1, &[1.0, 1.0, 2.0, 2.0, 2.0]);
    check_plot(&m, 2, &[10.0, 10.0, 11.0, 11.0, 31.0]);
    check_plot(&m, 3, &[1.0, 2.0, 1.0, 1.0, 1.0]);
    assert_eq!(m.lines().len(), 2, "the popped level's line should be deleted");
    assert_eq!(m.obj.udts.by_id.len(), 2, "the popped level should be gone");
}
