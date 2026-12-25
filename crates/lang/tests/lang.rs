use rb_lang::go::{format_float, max, min};
use rb_lang::{is_english, scoped, set, sprintf, t, tf};

// The only test here that touches the process-wide language.
#[test]
fn set_picks_the_language() {
    for (tag, want) in [
        ("zh-Hans", false),
        ("zh-Hant", false),
        ("en", true),
        ("", false),
    ] {
        set(tag);
        assert_eq!(is_english(), want, "set({tag:?})");
    }
    set("en");
    assert_eq!(t("取消"), "Cancel");
    assert_eq!(t("比特币之外的名字"), "比特币之外的名字");
    set("");
}

#[test]
fn scoped_overrides_nest_and_stay_on_their_thread() {
    let _en = scoped("en");
    assert_eq!(t("取消"), "Cancel");
    {
        let _zh = scoped("zh-Hans");
        assert_eq!(t("取消"), "取消");
        assert_eq!(t("坐标|画线"), "坐标");
        std::thread::spawn(|| {
            let _en = scoped("en");
            assert!(is_english());
        })
        .join()
        .unwrap();
        assert!(!is_english());
    }
    assert!(is_english());
}

#[test]
fn tf_translates_the_format_and_takes_any_argument() {
    struct Name;
    impl std::fmt::Display for Name {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("BTC")
        }
    }
    let _en = scoped("en");
    assert_eq!(tf!("账户类型：%s", Name), "Account type: BTC");
    assert_eq!(tf!("账户类型：%s", String::from("a")), "Account type: a");
    assert_eq!(tf!("账户类型：%s", format!("{}", 1)), "Account type: 1");

    let (n, price, text): (usize, &f64, &&str) = (3, &1.5, &"x");
    assert_eq!(
        sprintf!("%d %.2f %s %v %d", n, price, text, true, 7),
        "3 1.50 x true 7"
    );
    assert_eq!(
        sprintf!("%v %v %v", [1, 2], vec!["a", "b"], 'A'),
        "[1 2] [a b] 65"
    );
    assert_eq!(sprintf!("%.1f", 2.5f32), "2.5");
    assert_eq!(sprintf!("%v", 0.1f32), "0.1");

    let error = std::io::Error::other("boom");
    fn shows<T: std::fmt::Display>(x: T) -> String {
        sprintf!("%v", x)
    }
    assert_eq!(sprintf!("%v / %s", error, shows(5)), "boom / 5");
}

#[test]
fn integers() {
    assert_eq!(
        sprintf!("%+05d|%-6d|%6d|%06d", 42, 7, -7, -7),
        "+0042|7     |    -7|-00007"
    );
    assert_eq!(
        sprintf!("%x %X %#x %o %b %c %q", 255, 255u8, -255, 8, 5, 0x4e2d, 'x'),
        "ff FF -0xff 10 101 中 'x'"
    );
    assert_eq!(sprintf!("%.4d|%6.3d|% d", 7, -7, 7), "0007|  -007| 7");
    assert_eq!(
        sprintf!("%*d|%-*d|%.*f", 4, 1, 4, 2, 2, 1.005),
        "   1|2   |1.00"
    );
    assert_eq!(sprintf!("%d", u64::MAX), "18446744073709551615");
}

#[test]
fn strings() {
    assert_eq!(
        sprintf!("%-6s|%6s|%.2s|%-4s|", "ab", "中文", "中文字", "abcdef"),
        "ab    |    中文|中文|abcdef|"
    );
    assert_eq!(
        sprintf!("%q", "a\"b\\\n\u{1}\u{3000}é"),
        r#""a\"b\\\n\x01\u3000é""#
    );
    assert_eq!(sprintf!("%+q %#q", "é", "a b"), r#""\u00e9" `a b`"#);
    assert_eq!(sprintf!("%x %X % x", "hi", "hi", "hi"), "6869 6869 68 69");
    assert_eq!(sprintf!("100%% %s", "done"), "100% done");
}

#[test]
fn floats() {
    assert_eq!(
        sprintf!("%f %.0f %.0f %.0f %.2f", 1.5, 0.5, 1.5, 2.5, 0.125),
        "1.500000 0 2 2 0.12"
    );
    assert_eq!(
        sprintf!("%+.2f%%|%8.2f|%-8.2f|%08.2f", 1.234, -1.5, 1.5, -1.5),
        "+1.23%|   -1.50|1.50    |-0001.50"
    );
    assert_eq!(sprintf!("%.2f %.1f", -0.001, -0.0), "-0.00 -0.0");
    assert_eq!(
        sprintf!("%e %.2E", 1234.5678, 0.000012),
        "1.234568e+03 1.20E-05"
    );
    assert_eq!(
        sprintf!(
            "%g %g %g %g %g %g",
            100.0,
            1e6,
            123456.0,
            1234567.0,
            0.0001,
            0.00001
        ),
        "100 1e+06 123456 1.234567e+06 0.0001 1e-05"
    );
    assert_eq!(
        sprintf!("%.3g %.3g %.10g %g %v", 1234.0, 3.0, 100.0, 0.0, 1e21),
        "1.23e+03 3 100 0 1e+21"
    );
    assert_eq!(
        sprintf!("%#g %#.3g %#.0f", 1.0, 2.0, 3.0),
        "1.00000 2.00 3."
    );
    assert_eq!(
        sprintf!(
            "%v %.2f %+v %06.2f",
            f64::NAN,
            f64::INFINITY,
            f64::INFINITY,
            f64::NEG_INFINITY
        ),
        "NaN +Inf +Inf   -Inf"
    );
    assert_eq!(
        sprintf!("%x %.1x %X", 1.0, 3.5, -0.5),
        "0x1p+00 0x1.cp+01 -0X1P-01"
    );
}

#[test]
fn complaints_are_gos() {
    assert_eq!(sprintf!("%d"), "%!d(MISSING)");
    assert_eq!(sprintf!("%d", "a"), "%!d(string=a)");
    assert_eq!(sprintf!("%s", 1), "%!s(int=1)");
    assert_eq!(sprintf!("a", 1, "b"), "a%!(EXTRA int=1, string=b)");
    assert_eq!(sprintf!("%"), "%!(NOVERB)");
    assert_eq!(sprintf!("%[2]s %[1]s", "a", "b"), "b a");
    assert_eq!(sprintf!("%[3]s", "a"), "%!s(BADINDEX)");
}

#[test]
fn format_float_is_strconvs() {
    assert_eq!(format_float(64250.5, 'f', -1), "64250.5");
    assert_eq!(format_float(1e21, 'f', -1), "1000000000000000000000");
    assert_eq!(format_float(1e-7, 'f', -1), "0.0000001");
    assert_eq!(format_float(0.1 + 0.2, 'f', -1), "0.30000000000000004");
    assert_eq!(format_float(2.0, 'f', 3), "2.000");
    assert_eq!(format_float(1234567.0, 'g', -1), "1.234567e+06");
    assert_eq!(format_float(1234567.0, 'e', -1), "1.234567e+06");
    assert_eq!(format_float(0.0, 'e', -1), "0e+00");
    assert_eq!(format_float(1e100, 'g', 3), "1e+100");
    assert_eq!(format_float(9.996, 'g', 3), "10");
    assert_eq!(format_float(f64::NAN, 'f', 2), "NaN");
    assert_eq!(format_float(f64::NEG_INFINITY, 'f', -1), "-Inf");
}

#[test]
fn max_and_min_keep_nan_and_signed_zero() {
    assert!(max(f64::NAN, 1.0).is_nan() && max(1.0, f64::NAN).is_nan());
    assert!(min(f64::NAN, 1.0).is_nan() && min(1.0, f64::NAN).is_nan());
    assert_eq!((max(1.0, 2.0), min(1.0, 2.0)), (2.0, 1.0));
    assert!(max(-0.0, 0.0).is_sign_positive() && max(0.0, -0.0).is_sign_positive());
    assert!(min(-0.0, 0.0).is_sign_negative() && min(0.0, -0.0).is_sign_negative());
}
