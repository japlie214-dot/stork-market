//! timeformat_test.go.

use chrono::{NaiveDate, TimeZone};

use super::*;

/// UTC milliseconds.
fn at(y: i32, mo: u32, d: u32, h: u32, mi: u32, s: u32) -> i64 {
    NaiveDate::from_ymd_opt(y, mo, d).unwrap().and_hms_opt(h, mi, s).unwrap().and_utc().timestamp_millis()
}

#[track_caller]
fn check_output(m: &Machine, want: &[&str]) {
    assert!(m.err.is_none(), "{:?}", m.err);
    let labels = m.labels();
    assert!(labels.len() == want.len() && m.logs.len() == want.len(), "labels = {labels:?}, logs = {:?}, want {want:?}", m.logs);
    for (i, &text) in want.iter().enumerate() {
        assert!(
            &*labels[i].text == text && &*m.logs[i].msg == text && m.logs[i].bar == i,
            "bar {i}: label = {:?}, log = {:?}, want {text:?}",
            labels[i].text,
            m.logs[i]
        );
    }
}

fn bar_at(t: i64) -> [Bar; 1] {
    [Bar { t, h: 1.0, ..Bar::default() }]
}

#[test]
fn date_text() {
    for (period, want, date_format) in [
        ("60", " • 29.02.2024 20:05", 1.0),
        ("60", " • 02/29/2024 20:05", 0.0),
        ("D", " • 29.02.2024", 1.0),
        ("D", " • 02/29/2024", 0.0),
    ] {
        let s = compiled(
            "//@version=6
indicator(\"format time\")
dateFormat = input.bool(true)
f_dateText(int t) =>
    dFmt = dateFormat ? \"dd.MM.yyyy\" : \"MM/dd/yyyy\"
    tFmt = timeframe.isintraday ? \" HH:mm\" : \"\"
    \" • \" + str.format_time(t, dFmt + tFmt, syminfo.timezone)
text = f_dateText(time)
label.new(bar_index, high, text)
log.info(text)
",
        );
        let mut env = Env {
            loc: Zone::fixed("UTC+8", 8 * 3600),
            period: period.into(),
            interval_ms: 3_600_000,
            ..Env::default()
        };
        if period == "D" {
            env.interval_ms = 86_400_000;
        }
        // UTC+8 is no IANA name: syminfo.timezone gives it, and format_time
        // reads it as Java does.
        let m = s.run(None, &bar_at(at(2024, 2, 29, 12, 5, 6)), &[date_format], 0, env);
        check_output(&m, &[want]);
    }
}

#[test]
fn labels() {
    for (name, args, want) in [
        ("default", "0", "1970-01-01T00:00:00+0000"),
        ("default named", "time = 0", "1970-01-01T00:00:00+0000"),
        ("default format named zone", "timezone = \"UTC+8\", time = 0", "1970-01-01T08:00:00+0800"),
        ("named reordered", "timezone = \"UTC+8\", format = \"dd.MM.yyyy HH:mm\", time = 0", "01.01.1970 08:00"),
        ("format only", "0, \"MM/dd/yyyy\"", "01/01/1970"),
        ("zero GMT", "0, \"yyyy-MM-dd HH:mm Z z\", \"GMT\"", "1970-01-01 00:00 +0000 GMT"),
        ("UTC positive hour", "0, \"HH:mm Z z\", \"UTC+8\"", "08:00 +0800 GMT+08:00"),
        ("UTC is Java's GMT", "0, \"z\", \"UTC\"", "GMT"),
        ("IANA offset name", "0, \"z\", \"Asia/Kathmandu\"", "GMT+05:30"),
        ("empty zone is the exchange's", "0, \"HH:mm z\", \"\"", "00:00 UTC"),
        ("GMT negative minutes", "0, \"yyyy-MM-dd HH:mm Z\", \"GMT-03:30\"", "1969-12-31 20:30 -0330"),
        ("UTC compact minutes", "0, \"HH:mm Z\", \"UTC+0530\"", "05:30 +0530"),
        ("UTC negative compact", "0, \"yyyy-MM-dd HH:mm Z\", \"UTC-0330\"", "1969-12-31 20:30 -0330"),
        ("UTC one digit minutes", "0, \"HH:mm Z\", \"UTC+5:45\"", "05:45 +0545"),
        ("UTC negative zero", "0, \"HH:mm Z\", \"UTC-0\"", "00:00 +0000"),
        ("GMT padded hours", "0, \"HH:mm Z\", \"GMT+08\"", "08:00 +0800"),
        ("IANA GMT alias", "0, \"HH:mm Z\", \"GMT0\"", "00:00 +0000"),
        ("IANA Etc offset sign", "0, \"yyyy-MM-dd HH:mm Z\", \"Etc/GMT+5\"", "1969-12-31 19:00 -0500"),
        ("IANA Kathmandu", "0, \"HH:mm Z\", \"Asia/Kathmandu\"", "05:30 +0530"),
        ("negative timestamp", "-1, \"yyyy-MM-dd HH:mm:ss.SSS\", \"UTC\"", "1969-12-31 23:59:59.999"),
        ("millisecond padding", "7, \"s S SS SSS SSSS\", \"UTC\"", "0 7 07 007 0007"),
        ("millisecond no truncation", "777, \"S SS SSS\", \"UTC\"", "777 777 777"),
        ("numeric timestamp", "7.9, \"ss.SSS\", \"UTC\"", "00.007"),
        ("midnight twelve hour", "0, \"h hh a H HH\", \"UTC\"", "12 12 AM 0 00"),
        ("noon twelve hour", "43200000, \"h hh a H HH\", \"UTC\"", "12 12 PM 12 12"),
        ("afternoon twelve hour", "46800000, \"h hh a H HH\", \"UTC\"", "1 01 PM 13 13"),
        ("na default", "na", "1970-01-01T00:00:00+0000"),
        ("na numeric", "float(na), \"yyyy-MM-dd HH:mm:ss Z\", \"America/New_York\"", "1969-12-31 19:00:00 -0500"),
        (
            "quoted literal",
            "0, \"'Date and time:' yyyy-MM-dd'T'HH:mm:ss 'o''clock' ''\", \"UTC\"",
            "Date and time: 1970-01-01T00:00:00 o'clock '",
        ),
        ("all quoted", "0, \"'yyyy 中午 z'\", \"UTC\"", "yyyy 中午 z"),
        ("punctuation", "0, \"(yyyy)/MM/dd • HH:mm [ss]\", \"UTC\"", "(1970)/01/01 • 00:00 [00]"),
        ("empty format", "0, \"\", \"UTC\"", ""),
    ] {
        println!("{name}");
        let src = format!("//@version=6\nindicator(\"format time\")\ntext = str.format_time({args})\nlabel.new(bar_index, high, text)\nlog.info(text)\n");
        let (_, m) = run(&src, &closes(&[1.0]));
        check_output(&m, &[want]);
    }
}

#[test]
fn calendar_tokens() {
    for (name, format, want, t) in [
        (
            "leap day",
            "y yy yyy yyyy yyyyy | M MM MMM MMMM | d dd D DD DDD | E EE EEE EEEE | w ww W WW",
            "2024 24 2024 2024 02024 | 2 02 Feb February | 29 29 60 60 060 | Thu Thu Thu Thursday | 9 09 5 05",
            at(2024, 2, 29, 0, 0, 0),
        ),
        ("year end", "yyyy-MM-dd DDD EEEE", "2024-12-31 366 Tuesday", at(2024, 12, 31, 0, 0, 0)),
        ("single digits", "d dd D DD DDD m mm s ss", "1 01 1 01 001 5 05 6 06", at(2024, 1, 1, 0, 5, 6)),
        // Java's US weeks start on Sunday: TradingView's w is not the ISO week.
        ("first Sunday", "EEE w W", "Sun 2 2", at(2024, 1, 7, 0, 0, 0)),
        ("week of 1 January in December", "w", "1", at(2024, 12, 29, 0, 0, 0)),
        ("Sunday 1 January", "w W", "1 1", at(2023, 1, 1, 0, 0, 0)),
        ("sixth week of a month", "W", "6", at(2024, 3, 31, 0, 0, 0)),
    ] {
        println!("{name}");
        let src = format!(
            "//@version=6\nindicator(\"calendar\")\ntext = str.format_time({t}, \"{format}\", \"UTC\")\nlabel.new(bar_index, high, text)\nlog.info(text)\n"
        );
        let (_, m) = run(&src, &closes(&[1.0]));
        check_output(&m, &[want]);
    }
}

#[test]
fn default_location_and_dst() {
    let loc = Zone::from(chrono_tz::America::New_York);
    let s = compiled(
        "//@version=6
indicator(\"DST\")
text = str.format_time(time) + \" | \" + str.format_time(time, \"yyyy-MM-dd HH:mm Z z\", \"America/New_York\")
label.new(bar_index, high, text)
log.info(text)
",
    );
    for (t, want) in [
        (at(2024, 1, 15, 12, 0, 0), "2024-01-15T07:00:00-0500 | 2024-01-15 07:00 -0500 EST"),
        (at(2024, 7, 15, 12, 0, 0), "2024-07-15T08:00:00-0400 | 2024-07-15 08:00 -0400 EDT"),
        (at(2024, 3, 10, 6, 59, 0), "2024-03-10T01:59:00-0500 | 2024-03-10 01:59 -0500 EST"),
        (at(2024, 3, 10, 7, 0, 0), "2024-03-10T03:00:00-0400 | 2024-03-10 03:00 -0400 EDT"),
        (at(2024, 11, 3, 5, 30, 0), "2024-11-03T01:30:00-0400 | 2024-11-03 01:30 -0400 EDT"),
        (at(2024, 11, 3, 6, 30, 0), "2024-11-03T01:30:00-0500 | 2024-11-03 01:30 -0500 EST"),
    ] {
        let m = s.run(None, &bar_at(t), &[], 0, Env { loc: loc.clone(), ..Env::default() });
        check_output(&m, &[want]);
    }
}

/// The calendar arithmetic is Go's time.Date: fields carry over, and a time a
/// DST change skips or repeats takes Go's offset.
#[test]
fn zone_date() {
    let utc = Zone::default();
    assert_eq!(utc.date(2024, 13, 1, 0, 0, 0), at(2025, 1, 1, 0, 0, 0));
    assert_eq!(utc.date(2024, 3, 0, 25, 0, 0), at(2024, 3, 1, 1, 0, 0));
    assert_eq!(utc.date(2024, 0, 1, 0, 0, -1), at(2023, 11, 30, 23, 59, 59));
    let ny = Zone::from(chrono_tz::America::New_York);
    let tz = chrono_tz::America::New_York;
    for (mo, d, h) in [(1, 15, 9), (7, 15, 9), (3, 10, 1), (3, 10, 4), (11, 3, 3)] {
        let want = tz.with_ymd_and_hms(2024, mo, d, h, 0, 0).unwrap().timestamp_millis();
        assert_eq!(ny.date(2024, i64::from(mo), i64::from(d), i64::from(h), 0, 0), want, "{mo}-{d} {h}h");
    }
    // Skipped: Go reads 02:30 at the offset after the change (01:30 EST).
    // Repeated: 01:30 takes the first, summer, one.
    assert_eq!(ny.date(2024, 3, 10, 2, 30, 0), at(2024, 3, 10, 6, 30, 0));
    assert_eq!(ny.date(2024, 11, 3, 1, 30, 0), at(2024, 11, 3, 5, 30, 0));
}

#[test]
fn dynamic_arguments() {
    let (_, m) = run(
        "//@version=6
indicator(\"dynamic time\")
fmt = bar_index % 2 == 0 ? \"yyyy-MM-dd HH:mm\" : \"HH:mm z\"
zone = bar_index == 1 ? \"UTC+8\" : \"GMT-03:30\"
text = str.format_time(time, fmt, zone)
label.new(bar_index, high, text)
log.info(text)
",
        &closes(&[1.0, 2.0, 3.0]),
    );
    check_output(&m, &["1969-12-31 20:30", "09:00 GMT+08:00", "1969-12-31 22:30"]);
}

#[test]
fn input_rerun() {
    let s = compiled(
        "//@version=6
indicator(\"time inputs\")
offset = input.int(0)
fmt = input.string(\"yyyy-MM-dd HH:mm\", options = [\"yyyy-MM-dd HH:mm\", \"HH:mm z\"])
zone = input.string(\"UTC\", options = [\"UTC\", \"GMT-03:30\"])
text = str.format_time(time + offset, fmt, zone)
label.new(bar_index, high, text)
log.info(text)
",
    );
    let mut m = None;
    for (inputs, want) in [
        ([0.0, 0.0, 0.0], "1970-01-01 00:00"),
        ([3_600_000.0, 1.0, 1.0], "21:30 GMT-03:30"),
        ([0.0, 0.0, 0.0], "1970-01-01 00:00"),
    ] {
        let got = s.run(m.take(), &closes(&[1.0]), &inputs, 0, Env::default());
        check_output(&got, &[want]);
        m = Some(got);
    }
}

#[test]
fn compile_errors() {
    for (args, message) in [
        ("", "少了参数 time"),
        ("format = \"yyyy\"", "少了参数 time"),
        ("\"0\"", "参数 time 要是数值"),
        ("0, 1", "参数 format 要是文字"),
        ("0, \"yyyy\", 1", "参数 timezone 要是文字"),
        ("0, format = na", "参数 format 要是文字"),
        ("0, timezone = na", "参数 timezone 要是文字"),
        ("0, zone = \"UTC\"", "没有叫 zone 的参数"),
        ("0, \"yyyy\", \"UTC\", 1", "最多 3 个参数"),
    ] {
        let src = format!("//@version=6\nindicator(\"time error\")\nlabel.new(bar_index, high, str.format_time({args}))\n");
        let e = crate::compile(&src).err().unwrap_or_else(|| panic!("{args} compiled"));
        assert!(e.msg.contains(message), "{args}: error = {e}, want {message:?}");
    }
}

#[track_caller]
fn check_run_error(args: &str, message: &str) {
    let src = format!("//@version=6\nindicator(\"time error\")\nif bar_index == 2\n    label.new(bar_index, high, str.format_time({args}))\n");
    let s = compiled(&src);
    let m = s.run(None, &closes(&[1.0, 2.0, 3.0]), &[], 0, Env::default());
    assert!(
        m.err.as_ref().is_some_and(|e| e.bar == 2 && e.msg.contains("str.format_time") && e.msg.contains(message)),
        "{args}: error = {:?}, want RunError on bar 2 containing {message:?}",
        m.err
    );
}

#[test]
fn run_errors() {
    for (args, message) in [
        ("0, \"yyyy-MM-dd'T\", \"UTC\"", "\"yyyy-MM-dd'T\""),
        ("0, \"yyyy Q\", \"UTC\"", "\"Q\""),
        ("0, \"yyyy X\", \"UTC\"", "\"X\""),
        ("0, \"zzzz\", \"UTC\"", "\"zzzz\""),
        ("math.pow(10, 30), \"yyyy\", \"UTC\"", "1e+30"),
        ("-math.pow(10, 30), \"yyyy\", \"UTC\"", "-1e+30"),
        ("math.exp(1000), \"yyyy\", \"UTC\"", "+Inf"),
    ] {
        check_run_error(args, message);
    }
    for zone in [
        "Local", "Mars/Olympus", "UTC+", "UTC++8", "GMT+24", "GMT-03:60", "UTC+053", "UTC+5:3", "UTC+01:00:00",
        "UTC+aa", "UTC+ 8", "UTC+2360",
    ] {
        check_run_error(&format!("0, \"yyyy\", \"{zone}\""), &format!("\"{zone}\""));
    }
}

#[test]
fn concurrent_runs() {
    let s = compiled(
        "//@version=6
indicator(\"concurrent time\")
zone = input.string(\"UTC\", options = [\"UTC\", \"America/New_York\", \"UTC+8\", \"GMT-03:30\"])
text = str.format_time(time, \"yyyy-MM-dd HH:mm Z\", zone)
label.new(bar_index, high, text)
log.info(text)
",
    );
    let want = ["1970-01-01 00:00 +0000", "1969-12-31 19:00 -0500", "1970-01-01 08:00 +0800", "1969-12-31 20:30 -0330"];
    std::thread::scope(|scope| {
        for i in 0..16 {
            let (s, want) = (&s, &want);
            scope.spawn(move || {
                for _ in 0..8 {
                    let m = s.run(None, &closes(&[1.0]), &[(i % want.len()) as f64], 0, Env::default());
                    check_output(&m, &[want[i % want.len()]]);
                }
            });
        }
    });
}
