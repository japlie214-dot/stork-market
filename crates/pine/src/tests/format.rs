//! format_test.go.

use super::*;

/// text as a Pine string literal.
fn quoted(text: &str) -> String {
    rb_lang::go::quote(text)
}

#[test]
fn format_labels() {
    for (name, format, args, want) in [
        ("sample", "Value={0,number,#.#}; count={1,number,integer}", "12.34, 1234.6", "Value=12.3; count=1,235"),
        ("integer rounding", "{0,number,integer} {1,number,integer}", "1.34, 1.52", "1 2"),
        ("default", "{0} {0,number}", "12345.6789", "12,345.679 12,345.679"),
        ("non-number formats", "{0,date,yyyy} {0,time,HH:mm} {0,choice,0#zero|1#one}", "1234.5", "1234.5 1234.5 1234.5"),
        ("non-number string", "{0,date,yyyy}", "\"date text\"", "date text"),
        ("nested choice fallback", "{0,choice,0#zero|1#{1}}", "1, \"one\"", "1}"),
        ("date quote fallback", "{0,date,yyyy 'o'clock'}", "1234.5", "1234.5"),
        ("literal opening brace", "{0", "1", "{0"),
        ("literal closing brace", "0}", "1", "0}"),
        ("negative placeholder", "{-1}", "1", "{-1}"),
        ("currency", "{0,number,currency} {1,number,currency}", "1340000, -1234.56", "$1,340,000.00 -$1,234.56"),
        ("percent", "{0,number,percent} {1,number,#,###.###%}", "0.1, 12.34567", "10% 1,234.567%"),
        ("digits", "{0,number,00000.00##} {1,number,#.##} {2,number,#.000}", "12.3, 0.5, 1", "00012.30 0.5 1.000"),
        ("grouping", "{0,number,#,##0.00} {1,number,0000,000.##}", "1234567.89, 12.5", "1,234,567.89 0,000,012.5"),
        ("round carry", "{0,number,#,##0.0} {1,number,#.##}", "999.96, 1.999", "1,000.0 2"),
        ("zero", "{0,number,#.#} {0,number,0.00}", "0", "0 0.00"),
        ("negative", "{0,number,#.##} {1,number,#.0}", "-12.345, -0.01", "-12.35 0.0"),
        ("unknown placeholder", "{x}", "1", "{x}"),
        ("per mille", "{0,number,0.0‰}", "0.123", "123.0‰"),
        ("quoted currency", "{0,number,'$',###.0000}", "1234.5", "$1,234.5000"),
        ("quoted numeric tokens", "{0,number,'#'0.0'%'}", "2", "#2.0%"),
        ("reordered repeated", "{1} {0,number,#.#} {1} {0,number,integer}", "12.34, \"Value\"", "Value 12.3 Value 12"),
        ("injection", "{0} {1}", "\"{1}\", \"safe\"", "{1} safe"),
        ("quotes", "'{0}' ''{0}'' '{'x'}'", "7", "{0} '7' {x}"),
        ("argument quote", "{1}{0}{1}", "\"Value\", \"'\"", "'Value'"),
        ("missing argument", "{2} {2,number,#.#} {0}", "7", "{2} {2,number,#.#} 7"),
        ("whitespace", "{0, number, integer}", "1234.6", "1,235"),
        ("nan", "{0} {0,number,currency}", "float(na)", "NaN NaN"),
        ("negative subpattern", "{0,number,0.0;(0.0)} {1,number,0.0;(0.0)} {1,number,+#.#;-#.#} {0,number,+#.#;-#.#}", "1.26, -1.26", "1.3 (1.3) -1.3 +1.3"),
        ("quoted semicolon", "{0,number,0';'}", "-2", "-2;"),
        ("pattern built by str.format", "OHLC4: '{'0,number,{0}'}'", "\"0.00##\"", "OHLC4: {0,number,0.00##}"),
    ] {
        println!("{name}");
        let src = format!(
            "//@version=6\nindicator(\"format\")\ntext = str.format({}, {args})\nlabel.new(bar_index, high, text)\nlog.info(text)\n",
            quoted(format)
        );
        let (_, m) = run(&src, &closes(&[1.0]));
        let labels = m.labels();
        assert!(labels.len() == 1 && &*labels[0].text == want, "{name}: labels = {labels:?}, want text {want:?}");
        assert!(m.logs.len() == 1 && &*m.logs[0].msg == want, "{name}: logs = {:?}, want message {want:?}", m.logs);
    }
}

#[test]
fn format_errors() {
    for (format, args) in [
        ("{0,number,0.0E0}", "1"),
        ("{0,number,0;-0;-0}", "1"),
        ("{0,number,#.##.##}", "1"),
        ("{0,number,#.0#0}", "1"),
        ("{0,number,0#}", "1"),
        ("{0,number,foo}", "1"),
        ("{0,number,}", "1"),
        ("{0,number,#,}", "1"),
        ("{0,number,0.0}", "\"12\""),
    ] {
        let s = compiled(&format!(
            "//@version=6\nindicator(\"format\")\nlabel.new(bar_index, high, str.format({}, {args}))\n",
            quoted(format)
        ));
        let m = s.run(None, &closes(&[1.0]), &[], 0, test_env());
        assert!(
            m.err.as_ref().is_some_and(|e| e.bar == 0 && e.msg.contains("format")),
            "{format} {args}: error = {:?}, want format RunError on bar 0",
            m.err
        );
    }
}

#[test]
fn format_logs() {
    let (_, m) = run(
        "//@version=6
indicator(\"format logs\")
log.info(\"{1}: {0,number,#.#}\", 12.34, \"Value\")
log.warning(\"{0,number,integer}\", 1234.6)
log.error(\"{0} {1}\", \"{1}\", \"safe\")
log.info(\"It's {plain text}\")
log.info(\"{0}\", 12345.6789)
",
        &closes(&[1.0]),
    );
    let want = ["Value: 12.3", "1,235", "{1} safe", "It's {plain text}", "12,345.679"];
    let got: Vec<&str> = m.logs.iter().map(|l| &*l.msg).collect();
    assert_eq!(got, want);
    assert_eq!(m.logs.iter().map(|l| l.level).collect::<Vec<_>>(), ["info", "warning", "error", "info", "info"]);
}

#[test]
fn format_evaluates_arguments_once() {
    let (_, m) = run(
        "//@version=6
indicator(\"format arguments\")
a = array.from(1.0, 2.0, 3.0)
text = str.format(\"{1} {0} {1}\", array.shift(a), array.shift(a))
label.new(bar_index, high, text)
plot(array.size(a))
log.info(str.format(\"'{0}' ''\"))
",
        &closes(&[1.0]),
    );
    let labels = m.labels();
    assert!(labels.len() == 1 && &*labels[0].text == "2 1 2", "labels = {labels:?}");
    check_plot(&m, 0, &[1.0]);
    assert!(m.logs.len() == 1 && &*m.logs[0].msg == "{0} '", "logs = {:?}", m.logs);
}

#[test]
fn logs_keep_the_newest() {
    let (_, m) = run(
        "//@version=6\nindicator(\"x\")\nfor i = 0 to 299\n    log.info(\"a\")\n",
        &closes(&[1.0, 2.0]),
    );
    assert_eq!(m.logs.len(), MAX_LOGS);
    assert_eq!((m.logs[0].bar, m.logs[499].bar), (0, 1));
}

#[test]
fn runtime_error_and_log_compile_errors() {
    for src in ["runtime.error(1)", "runtime.error()", "log.info(1)", "log.info()"] {
        assert!(crate::compile(&format!("//@version=6\nindicator(\"x\")\n{src}\n")).is_err(), "{src} compiled");
    }
    let s = compiled("//@version=6\nindicator(\"x\")\nif bar_index == 1\n    runtime.error(\"too \" + \"few\")\n");
    let m = s.run(None, &closes(&[1.0, 2.0, 3.0]), &[], 0, Env::default());
    assert!(m.err.as_ref().is_some_and(|e| e.bar == 1 && e.msg == "too few"), "{:?}", m.err);
}
