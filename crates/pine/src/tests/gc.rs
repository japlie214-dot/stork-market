//! gc_test.go. TestReachArrayMarksOncePerEpoch looks into Go's recursive
//! marker, which sweep's worklist here has no counterpart of.

use super::*;
use crate::compile::Ref;
use crate::obj::Point;
use crate::tests::{check_plot, closes, run, test_bars};
use crate::udt::{Inst, Udt, UdtField};

fn machine(arr_slots: Vec<usize>, obj_slots: Vec<usize>, n: usize) -> Machine {
    let mut s = Script::new("");
    s.arr_slots = arr_slots;
    s.obj_slots = obj_slots;
    let mut m = Machine::new(Arc::new(s));
    m.n = n;
    m.regs = vec![0.0];
    m
}

fn add_point(m: &mut Machine, price: f64) -> f64 {
    let id = m.new_id();
    m.obj.points.add(id, Point { index: 0.0, time: 0.0, price }, 0);
    id as f64
}

fn push(m: &mut Machine, id: f64, v: f64) {
    m.arrs.by_id.get_mut(&(id as i64)).expect("array").push(v);
}

/// A type of an array field and a point field.
fn node_type() -> Arc<Udt> {
    let field = |name: &str, r: Ref, at: usize| UdtField { name: name.into(), r, str: false, at, def: Default::default() };
    let mut t = Udt::new("node".into());
    t.fields = vec![field("a", Ref::array(""), 0), field("p", Ref { obj: "chart.point".into(), ..Ref::default() }, 1)];
    Arc::new(t)
}

fn counts(m: &Machine) -> (usize, usize, usize) {
    (m.arrs.by_id.len(), m.obj.points.by_id.len(), m.obj.udts.by_id.len())
}

fn size(m: &Machine) -> usize {
    let (a, p, u) = counts(m);
    a + p + u
}

#[test]
fn sweep_amortizes_history() {
    for n in [256usize, 2048, 8192] {
        let mut m = machine(vec![0], vec![], n);
        let root = m.new_array(Vec::new(), true);
        m.regs[0] = root;
        let t = node_type();
        let (mut collections, mut scanned) = (0, 0);
        for i in 0..n {
            m.i = i;
            let a = m.new_array(vec![i as f64], false);
            let p = add_point(&mut m, i as f64);
            let o = m.add_inst(Inst { t: t.clone(), nums: vec![a, p], strs: Vec::new() });
            push(&mut m, root, o);
            let (before, epoch) = (size(&m), m.marks.epoch);
            m.sweep();
            if m.marks.epoch != epoch {
                collections += 1;
                scanned += before;
            }
        }
        let objects = 3 * n + 1;
        let bits = usize::BITS - objects.leading_zeros();
        assert!(collections <= 2 * bits + 4, "{collections} full collections for {n} bars");
        assert!(scanned <= 8 * objects, "scanned {scanned} objects, want at most {}", 8 * objects);
        assert_eq!(counts(&m), (n + 1, n, n), "reachable graph lost");
    }
}

#[test]
fn sweep_unchanged_history_and_final_root_change() {
    const N: usize = 4096;
    let mut m = machine(vec![0], vec![], N);
    m.regs[0] = m.new_array(vec![1.0], false);
    m.sweep();
    let epoch = m.marks.epoch;
    for i in 1..N - 1 {
        m.i = i;
        m.sweep();
    }
    assert_eq!(m.marks.epoch, epoch, "unchanged historical graph was collected again");
    m.i = N - 1;
    m.regs[0] = f64::NAN;
    m.sweep();
    assert!(
        m.marks.epoch == epoch + 1 && m.arrs.by_id.is_empty() && m.marks.arrs.is_empty(),
        "last bar did not collect the removed root without new allocations"
    );
}

#[test]
fn sweep_shrinks_after_dropping_roots() {
    let mut m = machine(vec![0], vec![], 1024);
    let root = m.new_array(Vec::new(), true);
    m.regs[0] = root;
    for i in 0..256 {
        let p = add_point(&mut m, i as f64);
        push(&mut m, root, p);
    }
    m.sweep();
    m.arrs.by_id.get_mut(&(root as i64)).expect("root").clear();
    let mut collections = 0;
    for i in 1..m.n {
        m.i = i;
        add_point(&mut m, i as f64);
        let size = size(&m);
        assert!(
            !(collections == 0 && size > 257 + 128 || collections > 0 && size > 1 + 64),
            "garbage exceeded the previous live set's budget: {size}"
        );
        let epoch = m.marks.epoch;
        m.sweep();
        if m.marks.epoch != epoch {
            collections += 1;
            assert!(m.obj.points.by_id.is_empty() && m.marks.objs.is_empty(), "removed points or their marks survived");
        }
    }
    assert!(collections >= 2, "collection threshold did not shrink after dropping roots");
}

#[test]
fn sweep_temporary_objects_bounded() {
    const N: usize = 10000;
    let mut m = machine(vec![], vec![0], N);
    let t = node_type();
    for i in 0..N {
        m.i = i;
        let a = m.new_array(vec![0.0; 128], false);
        let p = add_point(&mut m, i as f64);
        m.regs[0] = m.add_inst(Inst { t: t.clone(), nums: vec![a, p], strs: Vec::new() });
        m.sweep();
        let retained = size(&m);
        let values: usize = m.arrs.by_id.values().map(Vec::capacity).sum();
        assert!(retained <= 3 + 64 && values <= 23 * 128, "temporary objects grew at bar {i}: {retained} {values}");
    }
    assert_eq!(counts(&m), (1, 1, 1), "last bar did not collect every unreachable object");
}

#[test]
fn sweep_cycles_and_removed_references() {
    let (_, m) = run(
        r#"//@version=6
indicator("gc")
type node
    array<node> links
    chart.point p

var nodes = array.new<node>()
if bar_index == 0
    shared = array.new<node>()
    a = node.new(shared, chart.point.now(close))
    b = node.new(shared, chart.point.now(close + 1))
    shared.push(a)
    shared.push(b)
    nodes.push(a)
    nodes.push(b)
if bar_index == 1
    nodes.remove(0)
plot(nodes.size())
plot(nodes.size() > 0 ? nodes.first().links.size() : 0)
if barstate.islast
    nodes.clear()
"#,
        &closes(&[1.0, 2.0, 3.0, 4.0]),
    );
    check_plot(&m, 0, &[2.0, 1.0, 1.0, 1.0]);
    check_plot(&m, 1, &[2.0, 2.0, 2.0, 2.0]);
    assert_eq!(counts(&m), (1, 0, 0), "unreachable cycle retained");
}

#[test]
fn sweep_last_bar_rollback() {
    let s = crate::tests::compiled(
        r#"//@version=6
indicator("gc rollback")
type node
    array<float> values
    chart.point p

var nodes = array.new<node>()
nodes.push(node.new(array.from(close), chart.point.now(close)))
if close < 0
    nodes.clear()
float total = 0
for item in nodes
    total += item.values.first() + item.p.price
plot(total)
plot(nodes.size())
"#,
    );
    let mut bars = test_bars(150);
    let mut m = s.run(None, &bars, &[], 0, Env::default());
    for close in [-1.0, 7.0, -2.0, 9.0] {
        let last = bars.len() - 1;
        bars[last].c = close;
        m = s.run(Some(m), &bars, &[], last, Env::default());
        assert!(m.err.is_none(), "{:?}", m.err);
        assert_eq!(m.last_from, last, "test missed rollback");
        let whole = s.run(None, &bars, &[], 0, Env::default());
        assert!(whole.err.is_none(), "{:?}", whole.err);
        for (j, want) in whole.plots.iter().enumerate() {
            check_plot(&m, j, want);
        }
        assert_eq!(counts(&m), counts(&whole), "rollback retained different objects from a full run");
    }
    // Reprocess the previous last bar as history after restoring its checkpoint.
    bars.push(test_bars(151)[150]);
    m = s.run(Some(m), &bars, &[], 149, Env::default());
    let whole = s.run(None, &bars, &[], 0, Env::default());
    assert!(m.err.is_none() && whole.err.is_none(), "append: {:?} {:?}", m.err, whole.err);
    for (j, want) in whole.plots.iter().enumerate() {
        check_plot(&m, j, want);
    }
}
