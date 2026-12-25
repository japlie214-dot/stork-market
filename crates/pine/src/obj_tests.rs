//! obj_test.go.

use crate::tests::*;
use crate::*;

fn red() -> f64 {
    f64::from(crate::decl::color("red"))
}

const LABELS: &str = r#"//@version=5
indicator("x", overlay = true, max_labels_count = 3)
var label last = na
lb = label.new(bar_index, high, str.tostring(close, format.mintick), style = label.style_label_up)
if close > 3
    label.delete(last)
last := lb
if close == 6
    lb.set_text("six")
    label.set_color(lb, color.red)
"#;

fn hourly() -> Env {
    Env { interval_ms: 3_600_000, ..Env::default() }
}

#[test]
fn labels() {
    let (_, m) = run(LABELS, &closes(&[1.0, 2.0, 3.0, 4.0, 5.0, 6.0]));
    let got = m.labels();
    assert_eq!(got.iter().map(|l| l.x).collect::<Vec<_>>(), [1, 5]);
    let l = &got[1];
    assert!(&*l.text == "six" && l.color == red() && l.y == 7.0 && l.style == SHAPE_LABEL_UP, "{l:?}");
    assert_eq!(l.text_color, f64::from(crate::decl::color("black")));
    assert_eq!(&*got[0].text, "2.00");
}

#[test]
fn labels_run_again() {
    let s = compiled(LABELS);
    let mut bars = closes(&[1.0, 2.0, 3.0, 4.0, 5.0, 2.0]);
    let mut m = s.run(None, &bars[..5], &[], 0, hourly());
    for c in [4.0, 5.0, 2.0] {
        bars[5] = closes(&[0.0, 0.0, 0.0, 0.0, 0.0, c])[5];
        m = s.run(Some(m), &bars, &[], 5, hourly());
    }
    let whole = s.run(None, &bars, &[], 0, hourly());
    assert_eq!(m.labels(), whole.labels());
}

#[test]
fn pivots_labels() {
    let s = compiled(&shipped("pivots"));
    let bars = closes(&[1.0, 2.0, 3.0, 2.0, 1.0, 2.0, 3.0, 4.0, 3.0, 2.0]);
    let m = s.run(None, &bars, &[2.0; 4], 0, Env { tick: 0.1, ..hourly() });
    assert!(m.err.is_none(), "{:?}", m.err);
    let got = m.labels();
    assert_eq!(got.len(), 3, "{got:?}");
    for l in &got {
        let (text, style) = match l.x {
            2 => ("4.0", SHAPE_LABEL_DOWN),
            4 => ("0.0", SHAPE_LABEL_UP),
            7 => ("5.0", SHAPE_LABEL_DOWN),
            _ => panic!("{l:?}"),
        };
        assert!(&*l.text == text && l.style == style, "{l:?}");
    }
}

const LINES: &str = r#"//@version=6
indicator("x", overlay = true, max_lines_count = 10)
var array<line> keep = array.new<line>()
l = line.new(bar_index - 1, low, bar_index, high, extend = extend.right, color = color.red, style = line.style_dashed, width = 2)
keep.push(l)
if keep.size() > 2
    old = keep.shift()
    old.delete()
plot(l.get_price(bar_index + 1), "next")
plot(array.size(line.all), "all")
"#;

#[test]
fn lines() {
    let (_, m) = run(LINES, &closes(&[1.0, 2.0, 3.0, 4.0, 5.0]));
    let got = m.lines();
    assert!(got.len() == 2 && got[0].x2 == 3 && got[1].x2 == 4, "{got:?}");
    let l = got[1];
    assert!(l.x1 == 3 && l.y1 == 4.0 && l.y2 == 6.0 && l.extend == EXTEND_RIGHT, "{l:?}");
    assert!(l.style == LINE_DASHED && l.width == 2.0 && l.color == red(), "{l:?}");
    check_plot(&m, 0, &[4.0, 5.0, 6.0, 7.0, 8.0]);
    check_plot(&m, 1, &[1.0, 2.0, 2.0, 2.0, 2.0]);
}

#[test]
fn boxes() {
    let (_, m) = run(
        r#"//@version=6
indicator("x", overlay = true)
var box b = na
if bar_index == 1
    b := box.new(bar_index, high, bar_index + 2, low, bgcolor = color.new(color.green, 80), text = "zone", text_halign = text.align_left)
if bar_index == 3
    b.set_right(bar_index)
    box.set_text(b, "done")
plot(box.get_right(b))
"#,
        &closes(&[1.0, 2.0, 3.0, 4.0, 5.0]),
    );
    let got = m.boxes();
    assert_eq!(got.len(), 1);
    let b = &got[0];
    assert!(b.left == 1 && b.right == 3 && b.top == 3.0 && b.bottom == 1.0 && &*b.text == "done", "{b:?}");
    assert!(b.h_align == ALIGN_LEFT && b.v_align == ALIGN_CENTER && b.border_width == 1.0, "{b:?}");
    assert_eq!(b.border, f64::from(crate::decl::color("blue")));
    check_plot(&m, 0, &[NA, 3.0, 3.0, 3.0, 3.0]);
}

#[test]
fn chart_points() {
    let (_, m) = run(
        r#"//@version=6
indicator("x", overlay = true, max_lines_count = 1, max_labels_count = 1)
var chart.point start = na
if bar_index == 0
    start := chart.point.now(low)
p = chart.point.from_index(bar_index, high)
line.new(start, p, color = color.green)
label.new(chart.point.now(close), str.tostring(start.price), style = label.style_label_left)
plot(start.index)
"#,
        &closes(&[1.0, 2.0, 3.0, 4.0]),
    );
    let (ln, lb) = (m.lines(), m.labels());
    assert!(ln.len() == 1 && ln[0].x1 == 0 && ln[0].y1 == 0.0 && ln[0].x2 == 3 && ln[0].y2 == 5.0, "{ln:?}");
    assert!(lb.len() == 1 && lb[0].x == 3 && lb[0].y == 4.0 && &*lb[0].text == "0", "{lb:?}");
    assert_eq!(lb[0].style, LABEL_LEFT);
    check_plot(&m, 0, &[0.0; 4]);
    assert_eq!(m.obj.points.by_id.len(), 1);
}

#[test]
fn objects_run_again() {
    let src = format!(
        "{LINES}\nvar box bx = na\nif na(bx)\n    bx := box.new(bar_index, high, bar_index, low)\nbx.set_right(bar_index)\nbx.set_top(math.max(bx.get_top(), high))\n"
    );
    let s = compiled(&src);
    let mut bars = closes(&[1.0, 2.0, 3.0, 4.0, 5.0, 2.0]);
    let mut m = s.run(None, &bars[..5], &[], 0, hourly());
    for c in [4.0, 9.0, 2.0] {
        bars[5] = closes(&[0.0, 0.0, 0.0, 0.0, 0.0, c])[5];
        m = s.run(Some(m), &bars, &[], 5, hourly());
    }
    let whole = s.run(None, &bars, &[], 0, hourly());
    assert_eq!(m.lines(), whole.lines());
    assert_eq!(m.boxes(), whole.boxes());
    let b = whole.boxes();
    assert!(b.len() == 1 && b[0].top == 6.0 && b[0].right == 5, "{b:?}");
}

#[test]
fn object_casts() {
    let (s, m) = run(
        r#"//@version=6
indicator("x", overlay = true)
var line l = line(na)
var label lb = label(na)
var box b = box(na)
var linefill lf = linefill(na)
var polyline pl = polyline(na)
var chart.point p = chart.point(na)
if barstate.islast
    l := line.new(0, 1, 1, 2)
    l.set_y2(5)
plot(close)
"#,
        &closes(&[1.0, 2.0, 3.0]),
    );
    assert!(s.warnings.is_empty(), "{:?}", s.warnings);
    let ls = m.lines();
    assert!(ls.len() == 1 && ls[0].y2 == 5.0, "{ls:?}");
}

#[test]
fn drawing_idioms_compile_clean() {
    for (name, body) in [
        ("points na", "var ln = line.new(na, na, xloc.bar_time, extend.right, color.blue)\nvar lb = label.new(na, \"hi\")"),
        ("points tuple", "pts() =>\n    [chart.point.now(high), chart.point.now(low)]\n[p1, p2] = pts()\nline.new(p1, p2, xloc.bar_index)"),
        ("underscore", "_ = ta.sma(close, 10)\n_ = ta.ema(close, 20)"),
        ("shadowed", "for line in line.all\n    line.delete(line)\nfor box in box.all\n    box.set_bgcolor(box, color.red)\n    box.set_border_width(2)"),
    ] {
        let s = compiled(&format!("//@version=6\nindicator(\"x\", overlay = true)\n{body}\nplot(close)"));
        assert!(s.warnings.is_empty(), "{name} warned: {:?}", s.warnings);
    }
    let src = "//@version=6\nindicator(\"x\", overlay = true)\nmethod stretch(line this, int bars) =>\n    this.set_x2(bar_index + bars)\nvar ln = line.new(0, 1, 1, 1)\nln.stretch(5, 6)\nplot(close)";
    let Err(e) = compile(src) else { panic!("compiled") };
    assert!(e.msg.contains("方法 stretch 的参数"), "{e}");
}

#[test]
fn line_fill() {
    let s = compiled(
        r#"//@version=6
indicator("Channel", overlay = true)
var line upper = line.new(0, 5, 1, 5, extend = extend.right)
var line lower = line.new(0, 1, 1, 1, extend = extend.right)
var linefill original = linefill.new(upper, lower, color.red)
var linefill channel = linefill.new(lower, upper, color.blue)
original.set_color(color.yellow)
channel.set_color(color.green)
upper.set_y2(close)
if close == 8
    upper.delete()
if close == 9
    channel.delete()
plot(channel.get_line2().get_y2())
"#,
    );
    assert!(s.warnings.is_empty(), "{:?}", s.warnings);
    let mut bars = closes(&[6.0, 8.0]);
    let m = s.run(None, &bars, &[], 0, Env::default());
    check_plot(&m, 0, &[6.0, NA]);
    assert!(m.line_fills().is_empty());
    bars[1].c = 9.0;
    let m = s.run(Some(m), &bars, &[], 1, Env::default());
    check_plot(&m, 0, &[6.0, NA]);
    assert!(m.line_fills().is_empty());
    bars[1].c = 7.0;
    let m = s.run(Some(m), &bars, &[], 1, Env::default());
    check_plot(&m, 0, &[6.0, 7.0]);
    let fills = m.line_fills();
    assert!(
        fills.len() == 1 && fills[0].second.y2 == 7.0 && fills[0].color == f64::from(crate::decl::color("green")),
        "{fills:?}"
    );
}

#[test]
fn drawing_collections() {
    let (s, m) = run(
        r#"//@version=6
indicator("Drawings")
p1 = chart.point.from_index(0, 5)
p2 = chart.point.from_index(1, 6)
var line a = line.new(second_point = p2, first_point = p1)
var line b = line.new(na, p2)
b.set_first_point(chart.point.from_index(0, 2))
var box bx = box.new(bottom_right = p2, top_left = p1)
var label lb = label.new(p1)
line.set_tooltip(a, "line")
bx.set_tooltip("box")
var linefill f = linefill.new(line.all.get(0), b, color.red)
var linefill copy = linefill.copy(f)
f.delete()
plot(linefill.all.size())
plot(box.all.size() + label.all.size())
if barstate.islast
    line.all.first().delete()
plot(line.all.size())
plot(linefill.all.size())
"#,
        &closes(&[5.0, 6.0]),
    );
    assert!(s.warnings.is_empty(), "{:?}", s.warnings);
    for (j, w) in [[1.0, 1.0], [2.0, 2.0], [2.0, 1.0], [1.0, 0.0]].iter().enumerate() {
        check_plot(&m, j, w);
    }
    let lines = m.lines();
    assert!(lines.len() == 1 && lines[0].y1 == 2.0 && lines[0].y2 == 6.0, "{lines:?}");
}

#[test]
fn polyline_collection() {
    for decl in ["indicator", "strategy"] {
        let (s, m) = run(
            &format!(
                "//@version=6\n{decl}(\"Curve\", max_polylines_count = 2)\npoints = array.from(chart.point.from_index(0, 1), chart.point.from_index(1, close))\npolyline pl = polyline.new(points, curved = true)\nif close == 4\n    polyline.all.first().delete()\nplot(polyline.all.size())\n"
            ),
            &closes(&[2.0, 3.0, 5.0, 4.0]),
        );
        assert!(s.warnings.is_empty(), "{:?}", s.warnings);
        check_plot(&m, 0, &[1.0, 2.0, 2.0, 1.0]);
        let m = s.run(Some(m), &closes(&[2.0, 3.0, 5.0, 6.0]), &[], 3, Env::default());
        check_plot(&m, 0, &[1.0, 2.0, 2.0, 2.0]);
    }
}

#[test]
fn chained_methods() {
    let src = LINES.replace("    old = keep.shift()\n    old.delete()\n", "    keep.shift().delete()\n");
    let (_, m) = run(&src, &closes(&[1.0, 2.0, 3.0, 4.0, 5.0]));
    let got = m.lines();
    assert!(got.len() == 2 && got[0].x2 == 3, "{got:?}");
    let (_, m) = run(
        "//@version=6\nindicator(\"x\")\np = chart.point.now(high).copy()\nplot(p.index)\nplot(p.price)\n",
        &closes(&[1.0, 2.0]),
    );
    check_plot(&m, 0, &[0.0, 1.0]);
    check_plot(&m, 1, &[2.0, 3.0]);
}

#[test]
fn drawings_placed_later() {
    let (_, m) = run(
        r#"//@version=5
indicator("x", overlay = true)
var b = box.new(na, na, na, na, xloc = xloc.bar_time, extend = extend.right)
var l = label.new(na, na, "later")
var never = line.new(na, na, na, na)
if barstate.islast
    b.set_top_left_point(chart.point.new(time[2], na, high))
    b.set_bottom_right_point(chart.point.new(time, na, low))
    l.set_xy(bar_index, close)
"#,
        &closes(&[1.0, 2.0, 3.0, 4.0, 5.0]),
    );
    let got = m.boxes();
    assert!(got.len() == 1 && got[0].left == 2 && got[0].right == 4 && got[0].extend == EXTEND_RIGHT, "{got:?}");
    let got = m.labels();
    assert!(got.len() == 1 && got[0].x == 4 && &*got[0].text == "later", "{got:?}");
    assert!(m.lines().is_empty());
}

#[test]
fn styles_are_text() {
    let (s, m) = run(
        r##"//@version=5
indicator("x", overlay = true)
TINY = size.tiny
SMALL = size.small
DASHED = line.style_dashed
sz = input.string(SMALL, "Size", options = [TINY, SMALL])
GREEN = #089981
up = input(GREEN, "Up")
show = input(true, "Show")
type mark
    string style = line.style_dotted
isDashed(string style) => style == DASHED ? 1 : 0
if barstate.islast
    label.new(bar_index, close, "x", size = sz)
    line.new(bar_index - 1, close, bar_index, close, style = mark.new().style)
plot(isDashed(DASHED))
plot(isDashed(line.style_solid))
"##,
        &closes(&[1.0, 2.0, 3.0]),
    );
    let input = &s.inputs[0];
    assert!(input.options == ["tiny", "small"] && input.def == 1.0, "{input:?}");
    assert!(s.inputs[1].kind == "color" && s.inputs[2].kind == "bool");
    let got = m.labels();
    assert!(got.len() == 1 && got[0].size == 2, "{got:?}");
    let got = m.lines();
    assert!(got.len() == 1 && got[0].style == LINE_DOTTED, "{got:?}");
    check_plot(&m, 0, &[1.0; 3]);
    check_plot(&m, 1, &[0.0; 3]);
}

#[test]
fn pane_text_price() {
    let (_, m) = run(
        "//@version=6\nindicator(\"Letters\", overlay = false)\nif barstate.islast\n    label.new(bar_index, 85, \"H\", style = label.style_none)\n",
        &closes(&[40.0, 60.0]),
    );
    let labels = m.labels();
    assert_eq!(labels.len(), 1);
    let l = &labels[0];
    assert!(!l.overlay && l.style == LABEL_NONE && l.yloc == LOC_ABSOLUTE, "{l:?}");
    assert!(l.x == 1 && l.y == 85.0 && &*l.text == "H", "{l:?}");
}

#[test]
fn input_of_made_color_is_color() {
    let (s, _) = run(
        "//@version=6\nindicator(\"c\")\nc1 = input(color.new(#ff5b00, 80), \"c1\")\nc2 = input(color.rgb(255, 91, 0), \"c2\")\nplot(close)\n",
        &closes(&[1.0, 2.0, 3.0]),
    );
    for input in &s.inputs {
        assert_eq!(input.kind, "color", "{}", input.title);
    }
}
