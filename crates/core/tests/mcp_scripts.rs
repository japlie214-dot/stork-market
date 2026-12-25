mod common;

use std::{path::Path, sync::{Mutex, MutexGuard}};

use common::{Mcp, drive, post, serve};
use rb_core::{Model, alerts::PriceAlert, custom::read_scripts, mcp_scripts::MAX_MCP_SCRIPT, settings::load_settings};
use serde_json::{Value, json};
use tempfile::TempDir;

const BEFORE: &str = "//@version=6\nindicator(\"AI 线\", overlay = true)\nplot(close, \"旧\", color = color.orange)\n";
const AFTER: &str = "//@version=6\nindicator(\"AI 线\", overlay = true)\nplot(close * 1.01, \"新\", color = color.red, linewidth = 4)\n";
const STRATEGY: &str = "//@version=6\nstrategy(\"AI 策略\", overlay = true)\nif close > open\n    strategy.entry(\"L\", strategy.long)\n";

/// The scripts are the process's: one test at a time.
static SCRIPTS: Mutex<()> = Mutex::new(());

struct App {
    m: Model,
    dir: TempDir,
    _lock: MutexGuard<'static, ()>,
}

/// A model with a scripts folder holding `files`.
fn app(files: &[(&str, &str)]) -> App {
    let _lock = SCRIPTS.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tempfile::tempdir().unwrap();
    let mut m = Model::test();
    m.custom.dir = Some(dir.path().into());
    for (name, src) in files {
        std::fs::write(dir.path().join(name), src).unwrap();
    }
    let (read, _) = read_scripts(dir.path(), &Default::default());
    m.take_scripts(read, true);
    App { m, dir, _lock }
}

/// A client holding the key.
fn client(m: &mut Model) -> Mcp {
    m.ensure_local_api_key();
    Mcp { addr: serve(m), key: m.set.local_api_key.clone(), id: 0 }
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap()
}

fn has(m: &Model, key: &str) -> bool {
    m.all_cells().any(|c| c.indicators.iter().any(|i| i.kind == key))
}

async fn write(c: &mut Mcp, m: &mut Model, name: &str, source: &str) -> (Value, bool, String) {
    c.tool(m, "pine_write", json!({"name": name, "source": source})).await
}

#[tokio::test]
async fn an_assistant_changes_a_script_the_chart_shows() {
    let mut a = app(&[("AI 线.pine", BEFORE)]);
    let (m, dir) = (&mut a.m, a.dir.path());
    m.file = dir.join("settings.json");
    m.add_indicator("pine:AI 线").unwrap();
    let file = dir.join("AI 线.pine");
    let mut c = client(m);

    let mut nokey = Mcp { addr: c.addr.clone(), key: String::new(), id: 0 };
    let (_, bad, text) = nokey.tool(m, "pine_read", Value::Null).await;
    assert!(bad && !text.contains("AI 线"), "a client without the key read the scripts: {text}");
    nokey.key = "A".repeat(26);
    assert!(nokey.tool(m, "pine_read", Value::Null).await.1, "a wrong key");
    assert!(write(&mut nokey, m, "AI 线", AFTER).await.1);
    let (list, bad, text) = c.tool(m, "pine_read", Value::Null).await;
    assert!(!bad && list["scripts"].as_array().unwrap().len() == 1, "{text}");
    let (got, bad, text) = c.tool(m, "pine_read", json!({"name": "AI 线"})).await;
    assert!(!bad && got["source"] == BEFORE && got["onActiveChart"] == true, "{text}");

    let (_, bad, text) = write(&mut c, m, "AI 线", AFTER).await;
    assert!(bad && text.contains("允许 AI 修改脚本") && read(&file) == BEFORE, "saved while not allowed: {text}");
    let (res, bad, text) = c.tool(m, "pine_write", json!({"name": "x", "source": AFTER, "check_only": true})).await;
    assert!(!bad && res["saved"] == false && !dir.join("x.pine").exists(), "check only: {text}");
    // ticked in the settings, not yet confirmed
    (m.settings_dialog.editing, m.settings_dialog.ai_scripts_before, m.set.ai_scripts) = (true, false, true);
    assert!(write(&mut c, m, "AI 线", AFTER).await.1, "saved before the user pressed 确认");
    m.settings_dialog.editing = false;
    m.save();
    assert!(load_settings(&m.file, None).ai_scripts, "the switch was not kept");

    let (_, bad, text) = write(&mut c, m, "AI 线", "//@version=6\nindicator(\"AI 线\")\nplot(clsoe)\n").await;
    assert!(bad && text.contains("Line 3, column 6") && read(&file) == BEFORE, "a script that does not compile: {text}");

    m.custom.notices.clear();
    let (res, bad, text) = write(&mut c, m, "AI 线", AFTER).await;
    assert!(!bad && res["saved"] == true && res["onActiveChart"] == true && res["runtimeError"].is_null() && read(&file) == AFTER, "save: {text}");
    assert_eq!(read(&dir.join(res["backup"].as_str().unwrap())), BEFORE, "the version kept");
    assert!(m.custom.notices.iter().any(|n| n.text.contains("AI 改了「AI 线」")), "{:?}", m.custom.notices);

    let (res, bad, text) = write(&mut c, m, "AI 线", "//@version=6\nindicator(\"AI 线\", overlay = true)\na = array.new_float(0)\nplot(array.get(a, 5))\n").await;
    assert!(!bad && res["runtimeError"].as_str().is_some_and(|e| e.contains("bar_index")), "a script that stops as it runs: {text}");
}

#[tokio::test]
async fn a_new_indicator_goes_on_the_chart_and_a_strategy_does_not() {
    let mut a = app(&[]);
    let (m, dir) = (&mut a.m, a.dir.path());
    m.set.ai_scripts = true;
    let mut c = client(m);
    let (_, bad, text) = write(&mut c, m, "新线", AFTER).await;
    assert!(!bad && read(&dir.join("新线.pine")) == AFTER, "a new indicator: {text}");
    let (_, bad, text) = write(&mut c, m, "新策略", STRATEGY).await;
    assert!(!bad && read(&dir.join("新策略.pine")) == STRATEGY, "a new strategy: {text}");
    assert!(has(m, "pine:新线") && !has(m, "pine:新策略"));
}

#[tokio::test]
async fn a_bom_is_not_part_of_a_script() {
    let marked = format!("\u{feff}{BEFORE}");
    let mut a = app(&[("S.pine", &marked)]);
    let (m, dir) = (&mut a.m, a.dir.path());
    m.set.ai_scripts = true;
    let mut c = client(m);
    let (got, _, text) = c.tool(m, "pine_read", json!({"name": "S"})).await;
    assert_eq!(got["source"], BEFORE, "{text}");
    let (_, bad, text) = write(&mut c, m, "S", &format!("\u{feff}{AFTER}")).await;
    assert!(!bad && read(&dir.join("S.pine")) == AFTER, "save: {text}");
}

#[tokio::test]
async fn only_a_plain_new_file_can_be_made() {
    let outside = tempfile::tempdir().unwrap();
    let target = outside.path().join("outside.pine");
    std::fs::write(&target, BEFORE).unwrap();
    let mut a = app(&[]);
    let (m, dir) = (&mut a.m, a.dir.path());
    // Windows lets few make links: the rest of the test runs without one
    #[cfg(unix)]
    let linked = std::os::unix::fs::symlink(&target, dir.join("link.pine")).is_ok();
    #[cfg(windows)]
    let linked = std::os::windows::fs::symlink_file(&target, dir.join("link.pine")).is_ok();
    if linked {
        let (files, _) = read_scripts(dir, &Default::default());
        m.take_scripts(files, true);
    } else {
        eprintln!("no symbolic links here");
    }
    m.set.ai_scripts = true;
    let mut c = client(m);
    let long = "长".repeat(61);
    let mut names = vec!["", ".", "..", "../x", "a/b", r"a\b", r"C:\x", "/tmp/x", "CON", "nul", "com1.v2", "LPT9 ", "x.", ".x", "a:b", &long];
    if linked {
        names.push("link");
    }
    for name in names {
        let (_, bad, text) = write(&mut c, m, name, AFTER).await;
        assert!(bad, "{name:?} was saved: {text}");
    }
    let big = format!("{AFTER}{}", "// x\n".repeat(MAX_MCP_SCRIPT / 5));
    assert!(write(&mut c, m, "big", &big).await.1, "a script over the limit was saved");
    let res = drive(m, post(&c.addr, "/mcp", &" ".repeat((1 << 20) + 1))).await;
    assert_eq!(res.status, 413, "a body over the limit");
    for e in std::fs::read_dir(dir).unwrap() {
        let name = e.unwrap().file_name();
        assert!(name == "link.pine" || name == "_status.json", "made {name:?}");
    }
    assert_eq!(read(&target), BEFORE, "wrote through a link");
}

#[tokio::test]
async fn a_script_outgoing_signals_depend_on_stays() {
    // Go's armed runs have no case here: the model keeps no runs yet.
    for webhook in ["strategy", "alert"] {
        let mut a = app(&[("S.pine", STRATEGY)]);
        let (m, dir) = (&mut a.m, a.dir.path());
        m.set.ai_scripts = true;
        m.add_indicator("pine:S").unwrap();
        if webhook == "strategy" {
            (m.set.auto_trade.signal_hook, m.set.auto_trade.signal_webhook) = (true, "https://example.com/hook".into());
        } else {
            m.set.alerts = vec![PriceAlert { id: 1, active: true, ind_kind: "pine:S".into(), symbol: "BTCUSDT".into(), cond: "call".into(), webhook: "https://example.com/hook".into(), ..Default::default() }];
        }
        let mut c = client(m);
        let change = format!("{STRATEGY}// v2\n");
        let (_, bad, text) = write(&mut c, m, "S", &change).await;
        assert!(bad && read(&dir.join("S.pine")) == STRATEGY, "changed while live ({webhook}): {text}");
        let (got, _, text) = c.tool(m, "pine_read", json!({"name": "S"})).await;
        assert!(!got["locked"].is_null(), "not said to be locked: {text}");
        m.set.auto_trade.signal_hook = false;
        m.set.alerts.clear();
        let (_, bad, text) = write(&mut c, m, "S", &change).await;
        assert!(!bad && read(&dir.join("S.pine")) != STRATEGY, "not changed once stopped: {text}");
    }
}

#[tokio::test]
async fn no_indicator_turns_into_a_signaller() {
    let mut a = app(&[]);
    let m = &mut a.m;
    m.set.ai_scripts = true;
    (m.set.auto_trade.signal_hook, m.set.auto_trade.signal_webhook) = (true, "https://example.com/hook".into());
    let mut c = client(m);
    for src in [BEFORE, AFTER] {
        let (_, bad, text) = write(&mut c, m, "线", src).await;
        assert!(!bad, "an indicator: {text}");
    }
    let (_, bad, text) = write(&mut c, m, "线", STRATEGY).await;
    assert!(bad && text.contains("webhook"), "became a strategy: {text}");
}

#[test]
fn the_switch_and_the_key_are_this_machines_own() {
    let from = json!({"LocalAPIKey": "theirs", "AIScripts": true});
    let got = rb_core::bundle::machine_own(from, &json!({"LocalAPIKey": "ours"}));
    assert_eq!((got["LocalAPIKey"].as_str(), got.get("AIScripts")), (Some("ours"), None));
}
