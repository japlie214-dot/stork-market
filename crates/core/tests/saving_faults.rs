//! What a damaged or older settings.json must not cost the user.

use rb_core::settings::{Settings, load_settings, parse_settings, save_settings};
use serde_json::{Value, json};

/// Go's decoder reports a value of the wrong type and reads on: one bad field
/// must not take its neighbours with it.
#[test]
fn one_value_of_the_wrong_type_costs_that_value_only() {
    let file = json!({
        "Watch": ["ETHUSDT", 7, "SOLUSDT"],
        "Drawings": {
            "BTCUSDT": [{"ID": 1, "Kind": "hline", "Pts": [{"T": 1, "P": 10.0}], "Width": "thick"}],
            "ETHUSDT": [{"ID": 2, "Kind": "hline", "Pts": [{"T": 1, "P": 20.0}]}],
        },
        "Alerts": [
            {"id": 1, "symbol": "BTCUSDT", "price": 10.0, "cond": "up", "active": true},
            {"id": 2, "symbol": "ETHUSDT", "price": "20", "cond": "up"},
            {"id": 3, "symbol": "SOLUSDT", "price": 30.0, "cond": "down", "once": "yes"},
        ],
        "Notes": {"BTCUSDT": [{"id": 1, "text": "keep me", "at": 5}], "ETHUSDT": 4},
        "Paper": {"Size": "big", "Acct": {"Initial": 5000.0, "Leverage": 1.0, "Cash": 4321.0,
            "Curve": [5000.0]}},
    });
    let s = parse_settings(&serde_json::to_vec(&file).unwrap());
    assert!(s.watch.iter().any(|w| w == "ETHUSDT") && s.watch.iter().any(|w| w == "SOLUSDT"), "watch {:?}", s.watch);
    assert_eq!(s.drawings.get("ETHUSDT").map(Vec::len), Some(1), "another market's drawings");
    assert_eq!(s.drawings.get("BTCUSDT").map(Vec::len), Some(1), "the drawing with the bad width");
    let alerts: Vec<i64> = s.alerts.iter().map(|a| a.id).collect();
    assert!(alerts.contains(&1) && alerts.contains(&3), "alerts {alerts:?}");
    assert_eq!(s.notes.get("BTCUSDT").map(Vec::len), Some(1), "notes");
    assert_eq!(s.paper.acct.cash, 4321.0, "the paper account");
}

/// What cannot be read is replaced by the next save: a copy is left first.
#[test]
fn a_damaged_file_is_kept_before_it_is_written_over() {
    for damaged in [&b"{\"Watch\":[\"ETHUSDT\"],\"Drawi"[..], br#"{"Watch":["ETHUSDT"],"Alerts":5}"#, b"\0\0\0\0"] {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.json");
        std::fs::write(&file, damaged).unwrap();
        let s = load_settings(&file, None);
        save_settings(&file, &s, None).unwrap();
        assert_eq!(std::fs::read(dir.path().join("settings.json.damaged")).ok().as_deref(), Some(damaged));
    }
}

#[test]
fn a_sound_file_leaves_no_copy() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("settings.json");
    save_settings(&file, &Settings::default(), None).unwrap();
    load_settings(&file, None);
    assert!(!dir.path().join("settings.json.damaged").exists());
    let v: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    assert!(v.is_object());
}

/// Scripts named alike are replaced by the other machine's: the backup taken
/// for that must hold the ones that were here.
#[test]
fn the_backup_of_a_taken_setup_has_the_scripts_it_replaced() {
    let machine = |source: &str| {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("indicators")).unwrap();
        std::fs::write(dir.path().join("indicators/mine.pine"), source).unwrap();
        let mut m = rb_core::Model::test();
        m.file = dir.path().join("settings.json");
        (m, dir)
    };
    let (other, _theirs) = machine("//@version=6\nindicator(\"theirs\")\nplot(open)\n");
    let (mut here, dir) = machine("//@version=6\nindicator(\"my own work\")\nplot(close)\n");
    here.take_bundle(&other.bundle().unwrap()).unwrap();
    let backup = std::fs::read_to_string(dir.path().join("OpenBar-backup.json")).unwrap();
    assert!(backup.contains("my own work"), "{backup}");
}
