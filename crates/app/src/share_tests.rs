//! share_test.go.

use std::io::{Read as _, Write as _};

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use flate2::{Compression, read::GzDecoder, write::GzEncoder};
use rb_core::{
    Model,
    drawing::{Drawing, Point},
    notes::ChartNote,
    settings::load_settings,
    share::{ChartSnapshot, MAX_SHARE_LINK, MAX_SNAPSHOT, SHARE_SCHEME, SNAPSHOT_VERSION, decode_share_link},
};
use rb_lang::t;

use crate::testing::Harness;

const SECRETS: [&str; 10] =
    ["a-secret", "a-user", "oanda-secret-token", "001-001-1234567-001", "notify-secret", "signal-secret", "api-key-secret", "api-secret-secret", "TqPass", "Oanda"];

/// A chart worth sharing: a script of the user's, a built-in indicator,
/// drawings and a note on BTCUSDT 4h, and the secrets the settings can hold.
/// The scripts' names are one list a process, and two tests here have a Mine:
/// at once, the later one would be named otherwise.
static MINE: parking_lot::Mutex<()> = parking_lot::Mutex::new(());

fn share_source(dir: &std::path::Path) -> Model {
    let mut m = Model::test();
    std::fs::write(dir.join("Mine.pine"), "//@version=5\nindicator(\"Mine\")\nplot(close)\n").unwrap();
    m.custom.dir = Some(dir.to_path_buf());
    m.scan_scripts();
    m.open_synced("BTCUSDT", "4h");
    m.set.chart.kind = "heikin".into();
    m.add_indicator("pine:Mine").unwrap();
    m.add_indicator(rb_core::indicator::built_in_kinds()[0].key.as_str()).unwrap();
    let line = |id, kind: &str, a: f64, b: f64| Drawing { id, kind: kind.into(), pts: vec![Point { t: 1, p: a }, Point { t: 2, p: b }], ..Default::default() };
    m.set.drawings.insert("BTCUSDT".into(), vec![line(7, "trend", 1.0, 2.0), line(8, "rect", 3.0, 4.0)]);
    m.set.notes.insert("BTCUSDT".into(), vec![ChartNote { id: 9, text: "突破后回踩".into(), created_at: 5, ..Default::default() }]);
    m.set.tq_user = "a-user".into();
    m.set.tq_pass = "a-secret".into();
    m.set.oanda.token = "oanda-secret-token".into();
    m.set.oanda.account = "001-001-1234567-001".into();
    m.set.trade_notify.webhook = "https://hooks.example/notify-secret".into();
    m.set.auto_trade.signal_webhook = "https://hooks.example/signal-secret".into();
    m.trading.profiles = vec![rb_trading::Config { id: "acct".into(), api_key: "api-key-secret".into(), secret: "api-secret-secret".into(), ..Default::default() }];
    m
}

/// Another machine: its own folder of scripts and its own settings file.
fn other(dir: &std::path::Path) -> Model {
    let mut m = Model::test();
    m.custom.dir = Some(dir.join("indicators"));
    m.file = dir.join("settings.json");
    m
}

fn has_ind(m: &Model, kind: &str) -> bool {
    m.active_cell().indicators.iter().any(|i| i.kind == kind)
}

#[test]
fn share_link_opens_the_chart_elsewhere() {
    let _alone = MINE.lock();
    let (from, to) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let mut a = Harness::with(share_source(from.path()));
    a.click(&t("工具"));
    a.click(&t("分享图表…"));
    assert!(a.app().m.share.open && a.app().modal_open(), "分享图表… did not open its dialog");
    a.click(&t("复制分享链接"));
    let link = a.host.log.lock().texts.last().cloned().expect("nothing copied");
    let packed = URL_SAFE_NO_PAD.decode(link.strip_prefix(SHARE_SCHEME).unwrap()).unwrap();
    let mut carried = String::new();
    GzDecoder::new(packed.as_slice()).read_to_string(&mut carried).unwrap();
    for s in SECRETS {
        assert!(!carried.contains(s), "the link carries {s:?}");
    }
    let sent: Vec<String> = a.app().m.active_cell().indicators.iter().map(|i| i.kind.clone()).collect();

    let mut b = Harness::with(other(to.path()));
    b.app_mut().m.open_share();
    b.app_mut().m.share.link = format!("  {link}\n"); // as pasted
    b.run();
    b.click(&t("打开链接"));
    let m = &b.app().m;
    assert!(!m.share.failed, "opening failed: {}", m.share.message);
    let c = m.active_cell();
    assert_eq!((c.symbol.as_str(), c.interval.as_str(), m.set.chart.kind.as_str()), ("BTCUSDT", "4h", "heikin"));
    assert_eq!(c.indicators.iter().map(|i| i.kind.clone()).collect::<Vec<_>>(), sent);
    assert!(has_ind(m, "pine:Mine"));
    assert!(rb_core::indicator::kind_of("pine:Mine").unwrap().broken.is_empty(), "the shared script does not run");
    let src = std::fs::read_to_string(to.path().join("indicators/Mine.pine")).unwrap();
    assert!(src.contains("indicator(\"Mine\")"));
    let ds = &m.set.drawings["BTCUSDT"];
    assert!(ds.len() == 2 && ds[0].kind == "trend", "{ds:?}");
    let ns = &m.set.notes["BTCUSDT"];
    assert!(ns.len() == 1 && ns[0].text == "突破后回踩", "{ns:?}");
    assert!(m.set.tq_pass.is_empty() && m.set.oanda.token.is_empty() && m.trading.profiles.is_empty(), "the link gave a credential");
    let saved = load_settings(&m.file, None);
    assert_eq!(saved.drawings["BTCUSDT"].len(), 2);
    assert_eq!(saved.charts[0].symbol, "BTCUSDT");
    // Opened again, nothing doubles.
    b.click(&t("打开链接"));
    assert_eq!((b.app().m.set.drawings["BTCUSDT"].len(), b.app().m.set.notes["BTCUSDT"].len()), (2, 1));
}

#[test]
fn snapshot_file_exports_and_imports() {
    let _alone = MINE.lock();
    let (from, to) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let mut a = Harness::with(share_source(from.path()));
    a.host.log.lock().save_path = "/exports/x.json".into();
    a.app_mut().m.open_share();
    a.run();
    a.click(&t("导出快照文件…"));
    let (_, name, data) = a.host.log.lock().saved.last().cloned().expect("exported nothing");
    assert!(!a.app().m.share.failed && name.ends_with(".json"), "{name}: {}", a.app().m.share.message);
    let text = String::from_utf8(data.clone()).unwrap();
    for s in SECRETS {
        assert!(!text.contains(s), "the file carries {s:?}");
    }
    let sn: ChartSnapshot = serde_json::from_slice(&data).unwrap();
    assert!(sn.version == SNAPSHOT_VERSION && sn.scripts.len() == 1, "exported {text}");

    let mut b = Harness::with(other(to.path()));
    b.host.log.lock().files.push_back(data);
    b.app_mut().m.open_share();
    b.run();
    b.click(&t("导入快照文件…"));
    let m = &b.app().m;
    let c = m.active_cell();
    assert!(!m.share.failed && c.symbol == "BTCUSDT" && c.interval == "4h", "{}", m.share.message);
    assert!(m.set.drawings["BTCUSDT"].len() == 2 && has_ind(m, "pine:Mine"));
    assert!(b.has_text(&m.share.message.clone()), "the dialog does not say the snapshot opened");
}

#[test]
fn bad_share_links_are_refused() {
    let pack = |raw: &[u8]| {
        let mut zw = GzEncoder::new(Vec::new(), Compression::default());
        zw.write_all(raw).unwrap();
        format!("{SHARE_SCHEME}{}", URL_SAFE_NO_PAD.encode(zw.finish().unwrap()))
    };
    for (name, link) in [
        ("another scheme", "https://example.com/chart".to_string()),
        ("not base64", format!("{SHARE_SCHEME}!!!")),
        ("not gzip", format!("{SHARE_SCHEME}{}", URL_SAFE_NO_PAD.encode("plain"))),
        ("too long", format!("{SHARE_SCHEME}{}", "A".repeat(MAX_SHARE_LINK + 1))),
        ("zip bomb", pack(&vec![b' '; MAX_SNAPSHOT + 10])),
        ("not a snapshot", pack(br#"{"app":"Other","kind":"chart","version":1}"#)),
        ("newer version", pack(br#"{"app":"OpenBar","kind":"chart","version":99,"symbol":"BTCUSDT","interval":"1h"}"#)),
        ("bad interval", pack(br#"{"app":"OpenBar","kind":"chart","version":1,"symbol":"BTCUSDT","interval":"7x"}"#)),
        ("bad script", pack(br#"{"app":"OpenBar","kind":"chart","version":1,"symbol":"BTCUSDT","interval":"1h","scripts":{"../evil.pine":""}}"#)),
    ] {
        assert!(decode_share_link(&link).is_err(), "{name}: accepted");
    }
    let mut a = Harness::new();
    a.app_mut().m.open_share();
    a.app_mut().m.share.link = format!("{SHARE_SCHEME}!!!");
    a.run();
    a.click(&t("打开链接"));
    let m = &a.app().m;
    assert!(m.share.failed && m.active_cell().symbol == "BTCUSDT", "a damaged link: {}", m.share.message);
    assert!(a.has_text(&t("分享链接已损坏")));
}
