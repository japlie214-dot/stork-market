//! table_test.go.

use crate::tests::*;
use crate::*;

#[test]
fn tables() {
    let (s, m) = run(
        r#"//@version=6
indicator("t", overlay = true)
var table tb = table.new(position.bottom_left, 3, 2, bgcolor = color.navy, frame_color = color.white, frame_width = 2, border_color = color.gray, border_width = 1)
var table gone = table.new(position.top_left, 1, 1)
table none = table(na)
if barstate.islast
    tb.cell(0, 0, "Close", text_color = color.white, text_halign = text.align_left, text_size = size.small)
    table.cell(table_id = tb, column = 1, row = 0, text = str.tostring(close), bgcolor = color.green)
    tb.cell(2, 0, "x")
    tb.cell(9, 9, "outside")
    tb.merge_cells(0, 1, 2, 1)
    table.cell_set_text(tb, 0, 1, "merged")
    tb.cell_set_bgcolor(0, 1, color.red)
    tb.cell_set_tooltip(0, 1, "ignored")
    tb.clear(2, 0)
    tb.set_position(position.middle_right)
    table.set_border_width(tb, 3)
    gone.delete()
    gone.cell(0, 0, "after delete")
    none.cell(0, 0, "on na")
plot(array.size(table.all))
"#,
        &closes(&[1.0, 2.0, 3.0]),
    );
    assert!(s.warnings.is_empty() && s.has_tables, "{:?}", s.warnings);
    check_plot(&m, 0, &[2.0, 2.0, 1.0]);
    let tables = m.tables();
    assert_eq!(tables.len(), 1);
    let tb = &tables[0];
    assert!(tb.position == POS_MIDDLE_RIGHT && tb.cols == 3 && tb.rows == 2, "{tb:?}");
    assert!(tb.border_width == 3.0 && tb.frame_width == 2.0, "{tb:?}");
    let cell = |c, r| tb.cell(c, r).expect("cell");
    let (c00, c10, c20, c01) = (cell(0, 0), cell(1, 0), cell(2, 0), cell(0, 1));
    assert!(&*c00.text == "Close" && c00.h_align == ALIGN_LEFT && c00.text_size == 2, "{c00:?}");
    assert!(&*c10.text == "3" && !c20.set, "{c10:?} {c20:?}");
    assert!(&*c01.text == "merged" && c01.bg == f64::from(crate::decl::color("red")), "{c01:?}");
    assert_eq!(tb.merges, [TableMerge { col0: 0, row0: 1, col1: 2, row1: 1 }]);
}

#[test]
fn table_reruns_newest_bar() {
    let s = compiled(
        "//@version=6\nindicator(\"t\", overlay = true)\nvar table tb = table.new(position.top_right, 1, 1)\nif close > 100\n    tb.cell(0, 0, \"big\")\nplot(close)\n",
    );
    let mut bars = closes(&[1.0, 2.0, 200.0]);
    let m = s.run(None, &bars, &[], 0, test_env());
    assert_eq!(&*m.tables()[0].cell(0, 0).expect("cell").text, "big");
    bars[2].c = 50.0;
    let m = s.run(Some(m), &bars, &[], 2, test_env());
    assert!(!m.tables()[0].cell(0, 0).expect("cell").set);
}

#[test]
fn table_size_limit() {
    for dims in ["0, 2", "200, 100", "na, 1"] {
        let src = format!("//@version=6\nindicator(\"t\")\nvar t = table.new(position.top_right, {dims})\nplot(close)\n");
        let m = compiled(&src).run(None, &closes(&[1.0, 2.0]), &[], 0, test_env());
        assert!(m.err.as_ref().is_some_and(|e| e.msg.contains("table.new") && e.bar == 0), "{dims}: {:?}", m.err);
    }
}

#[test]
fn runtime_error_and_logs() {
    let s = compiled(
        "//@version=6\nindicator(\"t\")\nlog.info(\"bar {0} close {1}\", bar_index, close)\nif close < 0\n    runtime.error(\"never\")\nif bar_index == 2\n    log.warning(\"two\")\n    log.error(\"plain\")\nplot(close)\n",
    );
    let bars = closes(&[1.0, 2.0, 3.0]);
    let m = s.run(None, &bars, &[], 0, test_env());
    assert!(m.err.is_none(), "{:?}", m.err);
    let m = s.run(Some(m), &bars, &[], 2, test_env());
    let got: Vec<(usize, &str, &str)> = m.logs.iter().map(|l| (l.bar, l.level, &*l.msg)).collect();
    assert_eq!(
        got,
        [
            (0, "info", "bar 0 close 1"),
            (1, "info", "bar 1 close 2"),
            (2, "info", "bar 2 close 3"),
            (2, "warning", "two"),
            (2, "error", "plain")
        ]
    );

    let s = compiled(
        "//@version=6\nindicator(\"t\")\nif bar_index == 1\n    runtime.error(\"stopped at \" + str.tostring(close))\nplot(close)\n",
    );
    let m = s.run(None, &bars, &[], 0, test_env());
    assert!(m.err.as_ref().is_some_and(|e| e.bar == 1 && e.msg == "stopped at 2"), "{:?}", m.err);
}

#[test]
fn logs_keep_the_newest() {
    let (_, m) = run(
        "//@version=6\nindicator(\"t\")\nfor i = 0 to 299\n    log.info(\"{0,number,#}\", bar_index * 1000 + i)\nplot(close)\n",
        &closes(&[1.0, 2.0, 3.0]),
    );
    assert_eq!(m.logs.len(), MAX_LOGS);
    assert!(&*m.logs[0].msg == "1100" && &*m.logs[MAX_LOGS - 1].msg == "2299", "{:?}", m.logs[0]);
}

#[test]
fn runtime_and_log_compile_errors() {
    for (src, want) in [
        ("runtime.error(1)", "runtime.error"),
        ("runtime.foo(\"x\")", "runtime.foo"),
        ("log.debug(\"x\")", "log.debug"),
        ("log.info(close)", "log.info"),
    ] {
        let Err(e) = compile(&format!("//@version=6\nindicator(\"t\")\n{src}\nplot(close)\n")) else {
            panic!("{src} compiled")
        };
        assert!(e.msg.contains(want), "{src}: {e}");
    }
}

#[test]
fn number_patterns() {
    let cases = [
        (r##"str.format("{0,number,#.#}%", 12.345)"##, "12.3%"),
        (r##"str.format("{0,number,#}b", 7.6)"##, "8b"),
        (r##"str.format("{0,number,#.#}K", 1234.56 / 1000)"##, "1.2K"),
        (r##"str.format("RSI: {0, number, #.##}", 0.427)"##, "RSI: 0.43"),
        (r##"str.format("{0,number,#,###.00%}", 174.9389)"##, "17,493.89%"),
        (r##"str.format("{0,number,$#,##0.00}", 1234.5)"##, "$1,234.50"),
        (r##"str.format("{0,number,000.00}", -68.97)"##, "-068.97"),
        (r##"str.format("{0,number,#.##}", -0.001)"##, "0"),
        (r##"str.format("{0,number,integer} {0,number,percent} {0,number}", 1234.5678)"##, "1,235 123,457% 1,234.568"),
        (r##"str.format("{0} {1} {2} {x}", "AAPL", 1.5, 2)"##, "AAPL 1.5 2 {x}"),
        (r##"str.tostring(85.68, format.percent) + " " + str.tostring(0.99609, format.percent)"##, "85.68% 1.00%"),
        (
            r##"str.tostring(85679, format.volume) + " " + str.tostring(-14002.323, format.volume) + " " + str.tostring(512, format.volume)"##,
            "85.679K -14.002K 512",
        ),
        (
            r##"str.tostring(1712.585, "0.0") + " " + str.tostring(1.98, "#") + " " + str.tostring(1391428.6, "#,###")"##,
            "1712.6 2 1,391,429",
        ),
        (
            r##"str.tostring(1.5, "+#.##;-#.##") + " " + str.tostring(-1.5, "+#.##;-#.##") + " " + str.tostring(-2, "0.0;(0.0)")"##,
            "+1.5 -1.5 (2.0)",
        ),
    ];
    let mut src = format!(
        "//@version=6\nindicator(\"n\")\nvar table tb = table.new(position.top_left, 1, {})\nif barstate.islast\n",
        cases.len()
    );
    for (i, (expr, _)) in cases.iter().enumerate() {
        src += &format!("    tb.cell(0, {i}, {expr})\n");
    }
    let (_, m) = run(&(src + "plot(close)\n"), &closes(&[1.0, 2.0, 3.0]));
    let tb = &m.tables()[0];
    for (i, (expr, want)) in cases.iter().enumerate() {
        assert_eq!(&*tb.cell(0, i as i64).expect("cell").text, *want, "{expr}");
    }
}
