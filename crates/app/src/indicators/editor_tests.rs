//! The script editor, imports and a strategy's inputs as CSV: the script
//! cases of custom_test.go, script_import_test.go and strategy_inputs_test.go.

use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard},
};

use egui::Key;
use rb_core::{
    Model,
    custom::{readme_text, write_readme},
    indicator::{Indicator, kind_of},
    script_editor::new_script,
    script_import::ScriptFetcher,
    spawn::Spawner,
};
use rb_lang::{t, tf};
use rb_net::{Response, Stub};

use crate::testing::Harness;

const CROSS: &str = r#"//@version=6
indicator("双均线交叉", overlay = true)
fastLen = input.int(9, "快线", minval = 1)
slowLen = input.int(21, "慢线", minval = 1)
plot(ta.ema(close, fastLen), "快线", color = color.orange)
plot(ta.ema(close, slowLen), "慢线", color = color.blue)
plotshape(ta.crossover(ta.ema(close, fastLen), ta.ema(close, slowLen)), "金叉", shape.triangleup, location.belowbar, color.green)
"#;

/// The scripts are the process's: one test at a time.
static SCRIPTS: Mutex<()> = Mutex::new(());

pub(super) struct Folder {
    pub(super) dir: PathBuf,
    _lock: MutexGuard<'static, ()>,
}

impl Drop for Folder {
    fn drop(&mut self) {
        // leave no script behind for the next test
        let mut m = Model::test();
        m.custom.dir = Some(self.dir.clone());
        m.scan_scripts();
        let _ = std::fs::remove_dir_all(&self.dir);
        m.take_scripts(Default::default(), true);
    }
}

/// A test model with a folder of scripts of its own.
pub(super) fn model(files: &[(&str, &str)]) -> (Model, Folder) {
    let lock = SCRIPTS.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tempfile::tempdir().unwrap().keep();
    for (name, src) in files {
        std::fs::write(dir.join(name), src).unwrap();
    }
    let mut m = Model::test();
    m.custom.dir = Some(dir.clone());
    m.scan_scripts_first();
    (m, Folder { dir, _lock: lock })
}

trait First {
    fn scan_scripts_first(&mut self);
}

impl First for Model {
    /// The folder as read when the program opens.
    fn scan_scripts_first(&mut self) {
        let dir = self.indicators_dir().unwrap();
        let (files, _) = rb_core::custom::read_scripts(&dir, &Default::default());
        self.take_scripts(files, true);
    }
}

fn write(dir: &Path, name: &str, src: &str) {
    std::fs::write(dir.join(name), src).unwrap();
}

pub(super) fn find(m: &Model, kind: &str) -> Option<Indicator> {
    m.active_cell().indicators.iter().find(|i| i.kind == kind).cloned()
}

fn m(h: &Harness) -> &Model {
    &h.app().m
}

fn type_script(h: &mut Harness, src: &str) {
    h.app_mut().m.strategy.editor.as_mut().expect("no editor").text = src.to_string();
    h.run();
}

fn open_mine(h: &mut Harness) {
    h.click(&t("指标"));
    h.click(&t("我的脚本"));
}

fn status(dir: &Path) -> serde_json::Value {
    serde_json::from_slice(&std::fs::read(dir.join("_status.json")).unwrap()).unwrap()
}

#[test]
fn scripts_from_the_folder() {
    let (mut model, f) = model(&[]);
    write(&f.dir, "双均线.pine", CROSS);
    model.scan_scripts();
    let ind = find(&model, "pine:双均线").expect("not on the chart");
    assert!(model.custom.notices.len() == 1 && model.custom.notices[0].text.contains("双均线交叉"));
    let k = kind_of(&ind.kind).unwrap();
    model.update_series(&ind);
    let s = &model.active_cell().series[&ind.id];
    assert!(!k.pane && k.params.len() == 2 && s.vm.as_ref().is_some_and(|v| v.err.is_none()) && s.at(0, 599).is_finite());
    let st = status(&f.dir);
    let file = &st["files"]["双均线.pine"];
    assert!(file["ok"] == true && file["on_chart"] == true && file["inputs"] == serde_json::json!(["快线", "慢线"]), "{st}");

    // An error, told of with its line.
    write(&f.dir, "坏的.pine", "//@version=6\nindicator(\"坏\")\nplot(ta.nosuch(close))\n");
    model.scan_scripts();
    assert!(find(&model, "pine:坏的").is_none(), "a script with an error went onto the chart");
    let last = model.custom.notices.last().unwrap();
    assert!(last.text.contains("第 3 行") && last.edit == "pine:坏的", "{last:?}");
    let st = status(&f.dir);
    let file = &st["files"]["坏的.pine"];
    assert!(file["ok"] == false && file["error"].as_str().unwrap().contains("ta.nosuch"), "{st}");

    // Set up, then changed on disk: the settings stay, the values follow.
    model.c_mut().unwrap().indicators[0].params[0] = 5.0;
    let changed = CROSS.replacen("ta.ema(close, fastLen), \"快线\"", "ta.sma(close, fastLen), \"快线\"", 1) + "\n";
    write(&f.dir, "双均线.pine", &changed);
    model.scan_scripts();
    let ind = find(&model, "pine:双均线").unwrap();
    assert_eq!((ind.params[0], model.active_cell().indicators.len()), (5.0, 1));
    model.update_series(&ind);
    let want = model.active_cell().bars[595..].iter().map(|b| b.c).sum::<f64>() / 5.0;
    let got = model.active_cell().series[&ind.id].at(0, 599);
    assert!((got - want).abs() < 1e-6, "worked out {got}, want the SMA {want}");

    // Gone, then back.
    std::fs::rename(f.dir.join("双均线.pine"), f.dir.join("双均线.txt")).unwrap();
    model.scan_scripts();
    assert!(find(&model, "pine:双均线").is_some_and(|i| i.params[0] == 5.0));
    assert!(!kind_of("pine:双均线").unwrap().broken.is_empty());
    let mut h = Harness::with(model);
    assert!(h.has("双均线 5 21"), "no legend row for the script that is gone");
    std::fs::rename(f.dir.join("双均线.txt"), f.dir.join("双均线.pine")).unwrap();
    h.app_mut().m.scan_scripts();
    assert!(find(m(&h), "pine:双均线").is_some_and(|i| i.params[0] == 5.0) && m(&h).active_cell().indicators.len() == 1);
}

#[test]
fn many_scripts_are_only_listed() {
    let (mut model, f) = model(&[]);
    for n in ["a", "b", "c", "d"] {
        write(&f.dir, &format!("{n}.pine"), &CROSS.replacen("双均线交叉", n, 1));
    }
    model.scan_scripts();
    assert!(model.active_cell().indicators.is_empty() && model.my_scripts().len() == 4);
    assert!(model.custom.notices[0].text.contains("4 个指标"), "{:?}", model.custom.notices);
}

#[test]
fn the_folder_at_the_start() {
    let (model, f) = model(&[("双均线.pine", CROSS)]);
    write_readme(&f.dir);
    assert!(model.active_cell().indicators.is_empty() && model.custom.notices.is_empty() && kind_of("pine:双均线").is_some());
    let readme = f.dir.join("README.md");
    let text = std::fs::read_to_string(&readme).unwrap();
    assert!(text.contains("_status.json") && text == readme_text());
    // An older README is replaced, its first line from another text.
    for old in ["<!-- rustbar-indicators-readme 7 -->\n", "<!-- rustbar-indicators-readme 000000000000 -->\n"] {
        std::fs::write(&readme, format!("{old}old")).unwrap();
        write_readme(&f.dir);
        assert_eq!(std::fs::read_to_string(&readme).unwrap(), readme_text(), "kept an old README");
    }
}

#[test]
fn import_from_the_clipboard() {
    let (model, f) = model(&[]);
    let mut h = Harness::with(model);
    h.host.log.lock().clipboard = CROSS.into();
    h.app_mut().m.import_clipboard();
    assert!(f.dir.join("双均线交叉.pine").exists() && find(m(&h), "pine:双均线交叉").is_some());
    h.app_mut().m.import_clipboard(); // again: a file of its own
    assert!(f.dir.join("双均线交叉 2.pine").exists());
    h.host.log.lock().clipboard = "indicator(\"x\")\nplot(request.security(1, \"D\", close))".into();
    open_mine(&mut h);
    h.click(&t("从剪贴板导入"));
    let ed = m(&h).strategy.editor.as_ref().expect("the editor did not open on the script that does not run");
    assert!(ed.key.is_empty() && ed.text.contains("request.security"));
    assert!(ed.err.contains("第 2 行") && ed.err.contains("品种要是文字"), "{}", ed.err);
}

#[test]
fn the_editor_makes_a_script() {
    let (model, f) = model(&[]);
    let mut h = Harness::with(model);
    open_mine(&mut h);
    h.click(&t("新建指标"));
    assert_eq!(m(&h).strategy.editor.as_ref().unwrap().text, new_script());
    type_script(&mut h, "//@version=6\nindicator(\"我的 RSI\")\nplot(ta.rsi(close, 14)\n");
    assert!(h.has_text("第 3 行：少了 )"), "{}", m(&h).strategy.editor.as_ref().unwrap().err);
    assert!(!h.has(&t("保存并加到图上")), "offered to put a script with an error on the chart");
    type_script(&mut h, "//@version=6\nindicator(\"我的 RSI\")\nplot(ta.rsi(close, 14), \"RSI\")\nhline(70)\n");
    h.click(&t("保存并加到图上"));
    assert!(m(&h).strategy.editor.is_none() && f.dir.join("我的 RSI.pine").exists());
    assert!(find(m(&h), "pine:我的 RSI").is_some() && kind_of("pine:我的 RSI").unwrap().pane);
}

#[test]
fn the_editor_from_the_list_warns_with_the_line_and_goes_back() {
    let script = "//@version=6\nindicator(\"转换\", overlay = true)\nvar line l = line(na)\nlabel.set_x2(label(na), 1)\nplot(close)\n";
    let (mut model, _f) = model(&[("转换.pine", script)]);
    model.add_indicator("pine:转换").unwrap();
    let mut h = Harness::with(model);
    for button in ["取消", "保存并关闭"] {
        open_mine(&mut h);
        h.click(&tf!("编辑 %s", "转换"));
        assert!(m(&h).strategy.editor.is_some() && !m(&h).ind.list, "the editor did not open from the list");
        assert!(h.has_text("第 4 行：OpenBar 还不支持 label.set_x2"), "no warning with its line");
        assert!(!h.has_text("line."), "line(na) warned");
        h.click(&t(button));
        assert!(m(&h).strategy.editor.is_none() && m(&h).ind.list, "{button}: not back on the list");
        h.key(Key::Escape);
    }
}

#[test]
fn the_editor_asks_before_losing_work() {
    let (mut model, f) = model(&[("双均线.pine", CROSS)]);
    model.add_indicator("pine:双均线").unwrap();
    let mut h = Harness::with(model);
    h.app_mut().m.open_editor("pine:双均线", "");
    h.run();
    type_script(&mut h, &format!("{CROSS}// 改了\n"));
    h.click(&t("取消"));
    assert!(m(&h).strategy.editor.is_some(), "closed with the change unsaved");
    h.click(&t("放弃修改"));
    assert!(m(&h).strategy.editor.is_none(), "did not close the second time");
    assert_eq!(std::fs::read_to_string(f.dir.join("双均线.pine")).unwrap(), CROSS);
    h.app_mut().m.open_editor("pine:双均线", "");
    h.run();
    h.click(&t("删除指标"));
    assert!(h.host.log.lock().trashed.is_empty(), "deleted at the first click");
    h.click(&t("删除指标"));
    assert_eq!(h.host.log.lock().trashed, [f.dir.join("双均线.pine")]);
    assert!(m(&h).strategy.editor.is_none() && m(&h).active_cell().indicators.is_empty() && m(&h).my_scripts().is_empty());
}

#[test]
fn a_dialog_edits_the_code_of_a_script() {
    let (mut model, _f) = model(&[("双均线.pine", CROSS)]);
    let id = model.add_indicator("pine:双均线").unwrap();
    let mut h = Harness::with(model);
    super::dialogs::open_settings(h.app_mut(), id);
    h.run();
    h.click(&t("编辑代码"));
    assert!(!m(&h).ind.dialog && m(&h).strategy.editor.as_ref().is_some_and(|e| e.key == "pine:双均线" && e.text == CROSS));
}

const GIST_SCRIPT: &str = "//@version=6\nindicator(\"RSI 交叉\")\nplot(ta.rsi(close, 14), \"RSI\")";

/// Every host is out on the internet.
fn public() -> ScriptFetcher {
    ScriptFetcher { lookup: Some(Arc::new(|_| vec!["140.82.112.3".parse().unwrap()])), ..Default::default() }
}

/// Types `link` in the dialog, fetches it and shows what came.
fn fetch(h: &mut Harness, held: &Arc<parking_lot::Mutex<Vec<rb_core::spawn::Work>>>, rt: &tokio::runtime::Runtime, link: &str) {
    h.click(&t("从 URL / Gist 导入…"));
    assert!(m(h).custom.import.open && !m(h).ind.list, "the import dialog did not open");
    h.click(&t("脚本链接"));
    h.type_text(link);
    h.click(&t("获取脚本"));
    let job = held.lock().pop().expect("nothing was fetched");
    rt.block_on(job);
    h.run();
    h.run();
}

#[test]
fn a_script_is_imported_from_a_gist() {
    let (mut model, _f) = model(&[]);
    model.http = Stub::http(|r| {
        Ok(Response::ok(if r.url.contains("/gists/0a1b2c") {
            serde_json::to_vec(&serde_json::json!({"files": {
                "README.md": {"filename": "README.md", "content": "# notes"},
                "rsi cross.pine": {"filename": "rsi cross.pine", "truncated": true, "raw_url": "https://gist.example/raw/rsi.pine"},
            }}))
            .unwrap()
        } else {
            assert_eq!(r.url, "https://gist.example/raw/rsi.pine");
            GIST_SCRIPT.as_bytes().to_vec()
        }))
    });
    model.custom.fetcher = public();
    let held = Arc::new(parking_lot::Mutex::new(Vec::new()));
    model.spawner = Spawner::Hold(held.clone());
    let mut h = Harness::with(model);
    open_mine(&mut h);
    let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
    fetch(&mut h, &held, &rt, "https://gist.github.com/someone/0a1b2c");
    let ed = m(&h).strategy.editor.as_ref().expect("no editor");
    assert!(ed.text.contains("indicator(\"RSI 交叉\")") && ed.message.contains("RSI 交叉") && ed.err.is_empty(), "{} {}", ed.message, ed.err);
    h.click(&t("复制脚本代码"));
    assert!(h.host.log.lock().texts.last().is_some_and(|s| s.contains("ta.rsi(close, 14)")));
    h.click(&t("保存并加到图上"));
    assert!(m(&h).strategy.editor.is_none() && find(m(&h), "pine:RSI 交叉").is_some());

    // Taken again it is saved beside it, the title it shares under its name.
    h.app_mut().m.http = Stub::http(|_| Ok(Response::ok(GIST_SCRIPT)));
    fetch(&mut h, &held, &rt, "https://example.com/rsi.pine");
    h.click(&t("保存并加到图上"));
    assert!(m(&h).ind.list, "not back on the list");
    assert!(h.has(&tf!("添加 %s", "RSI 交叉")) && h.has(&tf!("添加 %s", "RSI 交叉 2")));
    assert!(h.has("RSI 交叉") && h.has(&t("从 URL / Gist 导入…")));
}

#[test]
fn script_links_are_refused() {
    let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
    let web = Stub::http(|_| {
        let mut r = Response::ok("<!DOCTYPE html><html></html>");
        r.headers.push(("Content-Type".into(), "text/html; charset=utf-8".into()));
        Ok(r)
    });
    let f = ScriptFetcher::default();
    for (link, why) in [
        ("file:///etc/passwd", "http"),
        ("ftp://example.com/x.pine", "http"),
        ("http://127.0.0.1:5000/x.pine", "局域网"),
        ("http://10.0.0.8/x.pine", "局域网"),
    ] {
        let err = rt.block_on(f.fetch(&web, link)).unwrap_err().to_string();
        assert!(err.contains(why), "{link}: {err}");
    }
    let err = rt.block_on(public().fetch(&web, "http://127.0.0.1:5000/x.pine")).unwrap_err().to_string();
    assert!(err.contains("网页"), "web page: {err}");
    // a redirect into the network is refused too
    let moved = Stub::http(|_| {
        let mut r = Response::status(302, "");
        r.headers.push(("Location".into(), "http://10.0.0.8/x.pine".into()));
        Ok(r)
    });
    let f = ScriptFetcher { lookup: Some(Arc::new(|h| vec![if h == "example.com" { "140.82.112.3" } else { h }.parse().unwrap()])), ..Default::default() };
    let err = rt.block_on(f.fetch(&moved, "https://example.com/x.pine")).unwrap_err().to_string();
    assert!(err.contains("局域网"), "{err}");
}

/// An input of each kind, titles that repeat, and inputs not to be set.
const EVERY_INPUT: &str = r#"//@version=6
strategy("Every Input", overlay = true, initial_capital = 5000, commission_type = strategy.commission.percent, commission_value = 0.04)
len = input.int(9, "Length", minval = 2, maxval = 200, group = "Fast")
len2 = input.int(21, "Length", minval = 2, maxval = 200, group = "Slow")
shift = input.float(-0.5, "+Shift", minval = -5, maxval = 5)
short = input.bool(true, "Allow Short")
mode = input.string("=EMA", "Mode", options = ["=EMA", "-SMA", "'Raw"])
src = input.source(hl2, "Source")
from = input.time(timestamp(2020, 1, 2, 3, 4), "Start")
tf = input.timeframe("240", "Higher TF")
col = input.color(#2962ff80, "Line Color")
mult = input.int(10, "Multiplier", options = [10, 20])
session = input.session("0930-1600", "Session")
a = mode == "-SMA" ? ta.sma(src, len) : ta.ema(src, len)
b = ta.ema(close, len2)
if ta.crossover(a, b + shift) and time > from
    strategy.entry("L", strategy.long)
if ta.crossunder(a, b + shift)
    if short
        strategy.entry("S", strategy.short)
    else
        strategy.close("L")
plot(a, "A", color = col)
"#;

/// The strategy `src` on the chart with its settings open.
fn inputs(src: &str) -> (Harness, i64, Folder) {
    let (mut model, f) = model(&[("S.pine", src)]);
    let id = model.add_indicator("pine:S").unwrap();
    let mut h = Harness::with(model);
    super::dialogs::open_settings(h.app_mut(), id);
    h.run();
    (h, id, f)
}

fn params(h: &Harness, id: i64) -> Vec<f64> {
    m(h).active_cell().indicators.iter().find(|i| i.id == id).unwrap().params.clone()
}

fn import(h: &mut Harness, file: &[u8]) {
    h.host.log.lock().files.push_back(file.to_vec());
    h.click(&t("导入 CSV"));
}

fn exported(h: &mut Harness) -> (String, String) {
    h.click(&t("导出 CSV"));
    let log = h.host.log.lock();
    let (_, name, data) = log.saved.last().expect("nothing was saved");
    (name.clone(), String::from_utf8(data.clone()).unwrap())
}

#[test]
fn a_strategy_s_inputs_go_out_and_come_back() {
    let (mut h, id, _f) = inputs(EVERY_INPUT);
    let defaults = params(&h, id);
    let mut set = vec![12.0, 21.0, -1.25, 0.0, 1.0, 0.0, 0.0, f64::from(0xff000080u32), 20.0];
    let k = kind_of("pine:S").unwrap();
    set[6] = k.params[6].opts.iter().position(|o| o.1 == "1D").map_or(0.0, |i| i as f64);
    let put = |h: &mut Harness, p: &[f64]| h.app_mut().m.c_mut().unwrap().indicators.iter_mut().find(|i| i.id == id).unwrap().params = p.to_vec();
    put(&mut h, &set);
    h.host.log.lock().save_path = "/tmp/Every Input_inputs.csv".into();
    let (name, file) = exported(&mut h);
    assert_eq!(name, "Every Input_inputs.csv");
    assert!(h.has_text("已导出 CSV：/tmp/Every Input_inputs.csv"), "the dialog does not say where it went");
    put(&mut h, &defaults);
    import(&mut h, file.as_bytes());
    assert_eq!(params(&h, id), set, "{file}");
    assert!(h.has(&tf!("已加载 %d 个参数", 9)), "the dialog does not say what it loaded");
    h.click(&t("样式"));
    assert!(!h.has(&tf!("已加载 %d 个参数", 9)), "the style page says what the inputs loaded");
    h.click(&t("输入"));
    // A text that is an escape itself comes back too.
    let mut raw = set.clone();
    raw[4] = 2.0;
    put(&mut h, &raw);
    let (_, file) = exported(&mut h);
    assert!(file.contains("Mode,''Raw\n"), "{file}");
    raw[4] = 0.0;
    put(&mut h, &raw);
    import(&mut h, file.as_bytes());
    assert_eq!(params(&h, id)[4], 2.0);
}

#[test]
fn a_file_that_fits_in_part() {
    let (mut h, id, _f) = inputs(EVERY_INPUT);
    let mut want = params(&h, id);
    (want[1], want[3]) = (34.0, 0.0);
    // As Excel saves it: a BOM, CRLF and booleans in capitals.
    let file = "\u{feff}parameter,value\nOld Name,3\nLength,50\nLength (Fast),9.5\nLength (Slow),34\nLength (Slow),35\n'+Shift,99\nAllow Short,FALSE\nMode,'=RSI\nLine Color,red\nMultiplier,15\nSession,0800-1200\nStart,2020-01-02 03:04 UTC\n";
    import(&mut h, file.replace('\n', "\r\n").as_bytes());
    assert_eq!(params(&h, id), want);
    for s in [
        "已加载 2 个参数，跳过 9 个：", "Old Name — 没有这个参数", "Length — 没有这个参数", "Length (Fast) — 要是整数", "Length (Slow) — 重复，用了前面那个",
        "+Shift — 超出范围 -5 ~ 5", "Mode — 不在选项里", "Line Color — 不是颜色", "Multiplier — 不在选项里", "Session — OpenBar 里不能改",
    ] {
        assert!(h.has_text(s), "the dialog does not say {s:?}");
    }
    import(&mut h, b"\xb2\xce\xca\xfd,1\n");
    assert!(h.has_text("文件不是 UTF-8 编码") && params(&h, id) == want);
}

#[test]
fn inputs_of_one_title_and_a_report_s_header() {
    let (mut h, id, _f) = inputs("//@version=6\nstrategy(\"Twins\", overlay = true)\na = input.int(1, \"Length\")\nb = input.int(2, \"Length\")\nplot(ta.sma(close, a) + ta.sma(close, b))\n");
    // what is above the header is not taken for inputs
    import(&mut h, b"Length #1,77\nparameter,value\nLength #2,20\nLength,30\n");
    assert_eq!(params(&h, id), [1.0, 20.0]);
    assert_eq!(exported(&mut h).1, "parameter,value\nLength #1,1\nLength #2,20\n");
}

#[test]
fn loaded_inputs_are_a_preview() {
    for keep in [false, true] {
        let (mut h, id, _f) = inputs(EVERY_INPUT);
        let was = params(&h, id);
        import(&mut h, b"parameter,value\nLength (Slow),34\n");
        assert_ne!(params(&h, id), was, "nothing was loaded");
        h.click(&t(if keep { "确认" } else { "取消" }));
        assert_eq!(params(&h, id) != was, keep);
    }
}

/// Go's TestStrategySettingsShowLiveFigures: the backtest's figures follow the
/// inputs, set by hand or loaded; an indicator that is no strategy has none.
#[test]
fn a_strategy_s_settings_show_live_figures() {
    let (mut h, id, _f) = inputs(EVERY_INPUT);
    // bars that go up and down, so the strategy trades
    let c = h.app_mut().m.c_mut().unwrap();
    let mut bars = c.bars.as_ref().clone();
    for (i, b) in bars.iter_mut().enumerate() {
        let p = 100.0 + (i as f64 / 9.0).sin() * 10.0 + (i as f64 / 37.0).sin() * 4.0;
        (b.o, b.h, b.l, b.c) = (p, p + 1.0, p - 1.0, p);
        b.t = 1_700_000_000_000 + i as i64 * 3_600_000; // after the script's start time
    }
    c.bars = std::sync::Arc::new(bars);
    let mut last = String::new();
    let mut follows = |h: &mut Harness, when: &str| {
        h.run();
        let res = m(h).active_cell().series[&id].vm.as_ref().unwrap().strategy.clone().unwrap();
        let profit = rb_core::replay_trade::format_signed_usd(res.net_profit);
        assert!(profit != last && res.total_trades > 0, "{when}: the inputs changed nothing: {profit}, {} trades", res.total_trades);
        last = profit.clone();
        for want in [
            t("净利润"), profit, t("最大回撤"), format!("-{:.2}%", res.max_drawdown_pct), t("胜率"), format!("{:.1}%", res.win_rate),
            t("盈亏比"), if res.profit_factor.is_finite() { format!("{:.2}", res.profit_factor) } else { "∞".into() }, t("交易次数"), res.total_trades.to_string(),
        ] {
            assert!(h.has(&want), "{when}: no {want:?}");
        }
    };
    follows(&mut h, "at first");
    h.click("Every Input Allow Short");
    follows(&mut h, "a box unchecked");
    import(&mut h, b"parameter,value\nLength (Fast),30\n");
    follows(&mut h, "a file loaded");

    let mut model = Model::test();
    let id = model.add_indicator("ma").unwrap();
    let mut h = Harness::with(model);
    super::dialogs::open_settings(h.app_mut(), id);
    h.run();
    assert!(!h.has(&t("导入 CSV")) && !h.has(&t("导出 CSV")) && !h.has(&t("净利润")), "a moving average has no figures");
}
