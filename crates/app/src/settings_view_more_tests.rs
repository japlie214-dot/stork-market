//! settings_color_test.go and the rest of settings_test.go. Go's pixel checks
//! (the chips' size, the watermark's pixels, the theme's ink) are here by
//! behaviour.

use egui::{Key, Modifiers, accesskit::Toggled};
use egui_kittest::kittest::{NodeT, Queryable};
use rb_core::{
    Model,
    bundle::{BUNDLE_FILE, BUNDLE_VERSION, ConfigBundle},
    settings::{load_settings, parse_settings},
    style::{HexColor, Style, theme_palette},
};
use rb_lang::{t, tf};

use super::{PAGES, Reload};
use crate::testing::Harness;

fn hx(s: &str) -> HexColor {
    HexColor::parse(s).unwrap()
}

/// The settings open on `page`, saving to a folder of its own.
fn on_page(page: &str) -> (Harness, tempfile::TempDir) {
    let mut h = Harness::new();
    let dir = tempfile::tempdir().unwrap();
    h.app_mut().m.file = dir.path().join("settings.json");
    open(&mut h, page);
    (h, dir)
}

fn open(h: &mut Harness, page: &str) {
    super::open(h.app_mut(), page);
    h.run();
    h.run();
}

fn saved(h: &Harness) -> rb_core::settings::Settings {
    load_settings(&h.app().m.file, None)
}

fn chart(h: &Harness) -> Style {
    h.app().m.set.chart.clone()
}

fn open_colors(h: &mut Harness, name: &str) {
    h.click(name);
    assert!(h.has("#F23645"), "{name} did not open the palette");
}

fn checked(h: &Harness, name: &str) -> bool {
    h.kit.query_all_by_label(name).any(|n| n.accesskit_node().toggled() == Some(Toggled::True))
}

fn type_field(h: &mut Harness, name: &str, text: &str) {
    h.click(name);
    h.key_with(Modifiers::COMMAND, Key::A);
    h.type_text(text);
}

fn opacity(h: &mut Harness, text: &str) {
    type_field(h, &t("不透明度百分比"), text);
}

/// Closes the palette, and only that.
fn escape(h: &mut Harness) {
    h.key(Key::Escape);
    assert!(!h.has("#F23645"), "Escape left the palette open");
    assert!(h.app().m.settings_dialog.dialog, "closing the palette closed the settings");
}

/// The custom mix's 取消, beside its 添加颜色, not the dialog's.
fn mix_cancel(h: &mut Harness) {
    let row = h.rect("添加颜色").center().y;
    let at = h.kit.query_all_by_label("取消").map(|n| n.rect().center()).find(|c| (c.y - row).abs() < 2.0).expect("the mix's 取消");
    h.click_at(at);
}

fn side(name: &str, side: &str) -> String {
    tf!("%s%s颜色", t(name), t(side))
}

#[test]
fn every_color_entry_previews_with_its_opacity_and_cancel_puts_it_back() {
    type Get = fn(&Style) -> HexColor;
    let pages: [(&str, &[(&str, &str, Get)]); 3] = [
        (
            "K线",
            &[
                ("实体", "上涨", |s| s.up),
                ("实体", "下跌", |s| s.down),
                ("边框", "上涨", |s| s.border_up),
                ("边框", "下跌", |s| s.border_down),
                ("影线", "上涨", |s| s.wick_up),
                ("影线", "下跌", |s| s.wick_down),
                ("折线", "", |s| s.line),
                ("文字", "上涨", |s| s.ink_up),
                ("文字", "下跌", |s| s.ink_down),
            ],
        ),
        (
            "图表",
            &[
                ("背景", "", |s| s.background),
                ("垂直网格线颜色", "", |s| s.vert_color),
                ("水平网格线颜色", "", |s| s.horz_color),
                ("分隔线颜色", "", |s| s.break_color),
                ("十字光标颜色", "", |s| s.cross),
                ("水印颜色", "", |s| s.watermark_color),
            ],
        ),
        ("坐标", &[("坐标文字颜色", "", |s| s.text_color)]),
    ];
    for (page, entries) in pages {
        let mut h = Harness::new();
        h.app_mut().m.set.chart.ink = "custom".into();
        open(&mut h, page);
        let before = chart(&h);
        for &(name, way, get) in entries {
            let label = if way.is_empty() { t(name) } else { side(name, way) };
            open_colors(&mut h, &label);
            for hex in rb_core::drawing_color::DRAWING_SWATCHES.iter().flatten() {
                let r = h.rect(hex);
                assert!(r.min.x >= 0.0 && r.min.y >= 0.0 && r.max.x <= 1320.0 && r.max.y <= 820.0, "{label} {hex} at {r:?}");
            }
            h.click("#2962FF");
            h.click("#F23645");
            opacity(&mut h, "37");
            assert!(get(&chart(&h)) == hx("#f236455e") && checked(&h, "#F23645"), "{label}: {:?}", get(&chart(&h)));
            escape(&mut h);
        }
        h.click("取消");
        assert_eq!(chart(&h), before, "{page}: cancel kept color previews");
    }
}

#[test]
fn a_custom_color_is_cancelled_or_added_apart_from_the_settings() {
    let (mut h, _dir) = on_page("K线");
    h.app_mut().m.save();
    let before = chart(&h);
    open_colors(&mut h, &t("折线"));
    h.click("#F23645");
    h.click("自定义颜色");
    type_field(&mut h, "Hex", "#123456");
    mix_cancel(&mut h);
    assert_eq!(chart(&h).line, hx("#f23645"));
    assert!(h.app().m.set.draw_colors.is_empty());
    h.click("自定义颜色");
    type_field(&mut h, "Hex", "#123456");
    h.click("添加颜色");
    assert_eq!(chart(&h).line, hx("#123456"));
    let kept = saved(&h);
    assert!(kept.chart == before && kept.draw_colors == vec![hx("#123456")], "{:?}", kept.draw_colors);
    escape(&mut h);
    h.click("取消");
    assert_eq!(chart(&h), before);
    open(&mut h, "K线");
    open_colors(&mut h, &t("折线"));
    h.click("#123456");
    opacity(&mut h, "37");
    escape(&mut h);
    h.click("确认");
    assert_eq!(saved(&h).chart.line, hx("#1234565e"));
    open(&mut h, "K线");
    open_colors(&mut h, &t("折线"));
    assert!(checked(&h, "#123456"));
}

#[test]
fn the_quick_schemes_refresh_the_color_entries() {
    let (mut h, _dir) = on_page("K线");
    let k = theme_palette(true);
    for (preset, want) in [("白涨黑跌", rb_core::style::Color::hex("#ffffff")), ("红涨绿跌", k.down), ("绿涨红跌", k.up)] {
        h.click(preset);
        assert_eq!(chart(&h).up.or(k.up), want, "{preset}");
        let shown = format!("#{:02X}{:02X}{:02X}", want.r, want.g, want.b);
        open_colors(&mut h, &side("实体", "上涨"));
        if preset == "白涨黑跌" {
            assert!(checked(&h, &shown), "{preset} did not refresh its entry");
        }
        escape(&mut h);
    }
}

// TestMonoColors
#[test]
fn white_up_black_down_edges_in_the_text_color_and_keeps_the_labels() {
    let (mut h, _dir) = on_page("K线");
    let k = theme_palette(true);
    h.click("白涨黑跌");
    let st = chart(&h);
    let edge: HexColor = k.text.into();
    assert_eq!((st.up, st.down), (hx("#ffffff"), hx("#000000")));
    assert_eq!([st.border_up, st.border_down, st.wick_up, st.wick_down], [edge; 4]);
    assert_eq!((st.ink.as_str(), st.ink_up, st.ink_down), ("custom", k.up.into(), k.down.into()));
    h.click("红涨绿跌");
    let st = chart(&h);
    assert!(st.ink.is_empty() && !st.ink_up.is_set() && !st.border_up.is_set() && st.up == k.down.into(), "{st:?}");
}

#[test]
fn unset_borders_and_wicks_follow_the_bodies() {
    let (mut h, _dir) = on_page("K线");
    open_colors(&mut h, &side("实体", "上涨"));
    h.click("#F23645");
    escape(&mut h);
    for name in ["边框", "影线"] {
        open_colors(&mut h, &side(name, "上涨"));
        assert!(checked(&h, "#F23645"), "{name} kept the old inherited color");
        opacity(&mut h, "37");
        escape(&mut h);
    }
    assert_eq!((chart(&h).border_up, chart(&h).wick_up), (hx("#f236455e"), hx("#f236455e")));
    open_colors(&mut h, &side("实体", "上涨"));
    h.click("#000000");
    escape(&mut h);
    open_colors(&mut h, &side("边框", "上涨"));
    assert!(checked(&h, "#F23645"), "an explicit border color kept following the body");
}

#[test]
fn cancelling_a_custom_mix_keeps_the_color_inherited() {
    let (mut h, _dir) = on_page("K线");
    open_colors(&mut h, &side("实体", "上涨"));
    h.click("#F23645");
    escape(&mut h);
    open_colors(&mut h, &side("边框", "上涨"));
    h.click("自定义颜色");
    type_field(&mut h, "Hex", "#123456");
    mix_cancel(&mut h);
    assert!(!chart(&h).border_up.is_set() && checked(&h, "#F23645"));
    escape(&mut h);
    open_colors(&mut h, &side("实体", "上涨"));
    h.click("#000000");
    escape(&mut h);
    open_colors(&mut h, &side("边框", "上涨"));
    assert!(checked(&h, "#000000"), "the border stopped following the body");
}

#[test]
fn reset_refreshes_the_color_entries() {
    let (mut h, _dir) = on_page("K线");
    open_colors(&mut h, &t("折线"));
    h.click("#F23645");
    opacity(&mut h, "37");
    escape(&mut h);
    h.click("恢复默认");
    open_colors(&mut h, &t("折线"));
    assert!(checked(&h, "#2962FF") && !chart(&h).line.is_set());
    opacity(&mut h, "37");
    assert_eq!(chart(&h).line, hx("#2962ff5e"));
}

#[test]
fn an_inherited_background_follows_the_theme_in_the_open_dialog() {
    let (mut h, _dir) = on_page("图表");
    for theme in ["dark", "light", "dark"] {
        h.app_mut().m.set.chart.theme = theme.into();
        h.run();
        h.run();
        open_colors(&mut h, &t("背景"));
        h.click("自定义颜色");
        mix_cancel(&mut h);
        assert!(!chart(&h).background.is_set(), "cancel replaced the inherited background");
        opacity(&mut h, "37");
        let want: HexColor = theme_palette(theme == "dark").bg.alpha(0.37).into();
        assert_eq!(chart(&h).background, want, "{theme}");
        escape(&mut h);
        h.click("恢复默认");
    }
}

// TestSettingsPagesGroupTheirSettings
#[test]
fn what_goes_together_is_on_one_page() {
    let mut h = Harness::new();
    for (page, want) in [
        ("外观", vec!["主题", "语言", "界面缩放", "自选列表"]),
        ("坐标", vec!["时区", "一天的起点", "日期格式", "时间格式", "坐标文字"]),
        ("图表", vec!["背景", "十字光标", "商品名称和周期", "开高低收"]),
    ] {
        open(&mut h, page);
        for label in want {
            let shown = h.has_text(&t(label)) || h.painted().contains(&t(label));
            assert!(shown, "{page} has no {label}");
        }
        h.click("取消");
    }
}

// TestSettingsConfirmsFollowTheirSwitch: what of it RustBar has, 恢复默认 on
// the style's pages and the keys only.
#[test]
fn reset_is_only_on_the_pages_that_have_something_to_put_back() {
    let mut h = Harness::new();
    for page in PAGES {
        open(&mut h, page);
        let want = ["外观", "K线", "图表", "坐标", "快捷键"].contains(&page);
        assert_eq!(h.has("恢复默认"), want, "{page}");
    }
}

#[test]
fn cancel_puts_the_signal_webhook_back() {
    let mut h = Harness::new();
    let a = &mut h.app_mut().m.set.auto_trade;
    let message = rb_core::strategy_live::DEFAULT_SIGNAL_MESSAGE.to_string();
    (a.signal_message, a.signal_hook, a.signal_webhook) = (message.clone(), true, "https://hook.invalid/original".into());
    open(&mut h, "外观");
    let a = &mut h.app_mut().m.set.auto_trade;
    (a.signal_message, a.signal_hook, a.signal_webhook) = ("{}".into(), false, "https://hook.invalid/changed".into());
    h.click("取消");
    let a = &h.app().m.set.auto_trade;
    assert!(a.signal_message == message && a.signal_hook && a.signal_webhook == "https://hook.invalid/original");
}

#[test]
fn the_watermarks_color_and_size_are_saved_and_drawn() {
    let mut h = Harness::new();
    let dir = tempfile::tempdir().unwrap();
    h.app_mut().m.file = dir.path().join("settings.json");
    (h.app_mut().m.set.chart.watermark, h.app_mut().m.set.chart.watermark_color) = (true, hx("#ff00ff"));
    open(&mut h, "图表");
    h.click("水印大小");
    h.click_last("128");
    h.click("确认");
    let got = saved(&h).chart;
    assert_eq!((got.watermark_size, got.watermark_color), (128.0, hx("#ff00ff")));
}

// TestZoom
#[test]
fn the_keys_zoom_the_window_at_once_and_the_setting_on_confirm() {
    let mut h = Harness::new();
    let dir = tempfile::tempdir().unwrap();
    h.app_mut().m.file = dir.path().join("settings.json");
    let zoomed = |h: &Harness, want: f64| {
        let z = h.app().m.set.chart.zoom;
        assert_eq!(if z == 0.0 { 1.0 } else { z }, want);
        assert!((f64::from(h.kit.ctx.zoom_factor()) - want).abs() < 0.001, "shown at {}", h.kit.ctx.zoom_factor());
    };
    let kept = |h: &Harness, want: f64| {
        let z = saved(h).chart.zoom;
        assert_eq!(if z == 0.0 { 1.0 } else { z }, want, "saved");
    };
    for (key, want) in [(Key::Equals, 1.1), (Key::Equals, 1.15), (Key::Minus, 1.1), (Key::Num0, 1.0)] {
        h.key_with(Modifiers::COMMAND, key);
        h.run();
        zoomed(&h, want);
        kept(&h, want);
    }
    for (pick, end, want) in [("125%", "取消", 1.0), ("150%", "确认", 1.5)] {
        open(&mut h, "外观");
        h.click("界面缩放");
        h.click_last(pick);
        h.run();
        h.click(end);
        h.run();
        zoomed(&h, want);
        kept(&h, want);
    }
}

/// A setup as a user's: a list, a drawing, a note of a script of its own.
fn setup() -> (Harness, tempfile::TempDir) {
    let mut h = Harness::new();
    let dir = tempfile::tempdir().unwrap();
    let scripts = dir.path().join("indicators");
    std::fs::create_dir_all(&scripts).unwrap();
    std::fs::write(scripts.join("Mine.pine"), "//@version=6\nindicator(\"Mine\")\nplot(close)\n").unwrap();
    let m = &mut h.app_mut().m;
    m.file = dir.path().join("settings.json");
    m.custom.dir = Some(scripts);
    m.set.watch = vec!["BTCUSDT".into(), "ETHUSDT".into()];
    m.set.tq_user = "a-user".into();
    m.set.tq_pass = "a-secret".into();
    m.set.local_api = false;
    m.set.oanda.token = "a-oanda-token".into();
    m.set.oanda.account = "001-001-1234567-001".into();
    (h, dir)
}

#[test]
fn an_exported_setup_is_the_other_machines_once_imported() {
    let (mut a, _da) = setup();
    open(&mut a, "同步");
    a.click("导出配置…");
    let data = a.host.log.lock().saved.last().expect("导出配置… saved nothing").2.clone();
    let text = String::from_utf8_lossy(&data).into_owned();
    for secret in ["a-secret", "a-user", "a-oanda-token", "001-001-1234567-001"] {
        assert!(!text.contains(secret), "the bundle carries {secret}");
    }

    let (mut b, db) = setup();
    std::fs::remove_file(db.path().join("indicators/Mine.pine")).unwrap();
    let m = &mut b.app_mut().m;
    m.set.watch = vec!["DOGEUSDT".into()];
    (m.set.tq_user, m.set.tq_pass, m.set.oanda.token) = ("b-user".into(), "b-secret".into(), "b-token".into());
    b.host.log.lock().files.push_back(data);
    open(&mut b, "同步");
    b.click("导入配置…");
    assert!(!b.app().m.settings_dialog.dialog, "the settings stayed open over the replaced setup");
    let Some(Reload::Settings(got)) = b.app_mut().settings_ui.reload.take() else { panic!("nothing to start over on") };
    let s = parse_settings(&got);
    assert_eq!(s.watch, a.app().m.set.watch);
    assert_eq!((s.tq_user.as_str(), s.tq_pass.as_str(), s.oanda.token.as_str()), ("b-user", "b-secret", "b-token"));
    assert!(db.path().join("indicators/Mine.pine").exists(), "the script did not come along");
    assert!(db.path().join("OpenBar-backup.json").exists(), "no backup of the setup replaced");
}

#[test]
fn a_bundle_that_is_not_taken_leaves_the_setup_as_it_was() {
    let (a, _da) = setup();
    let good: ConfigBundle = serde_json::from_slice(&a.app().m.bundle().unwrap()).unwrap();
    let remade = |change: &dyn Fn(&mut ConfigBundle)| {
        let mut b = good.clone();
        change(&mut b);
        serde_json::to_vec(&b).unwrap()
    };
    let cases = [
        ("not JSON", b"{oops".to_vec()),
        ("another app", remade(&|b| b.app = "Other".into())),
        ("newer", remade(&|b| b.version = BUNDLE_VERSION + 1)),
        ("no settings", remade(&|b| b.settings = serde_json::Value::Null)),
        ("escaping", remade(&|b| b.scripts = [("../evil.pine".to_string(), "x".to_string())].into())),
        ("not pine", remade(&|b| b.scripts = [("run.sh".to_string(), "x".to_string())].into())),
    ];
    for (name, data) in cases {
        let (mut c, dir) = setup();
        c.app_mut().m.set.watch = vec!["DOGEUSDT".into()];
        c.host.log.lock().files.push_back(data);
        open(&mut c, "同步");
        c.click("导入配置…");
        assert_eq!(c.app().m.set.watch, ["DOGEUSDT"], "{name}");
        assert!(c.app().settings_ui.reload.is_none(), "{name}");
        let why = t("配置没导入：%s").replace("%s", "");
        assert!(c.has_text(&why) || c.painted().iter().any(|s| s.starts_with(&why)), "{name}: no word of why");
        assert!(!dir.path().join("evil.pine").exists() && !dir.path().join("indicators/run.sh").exists(), "{name} wrote files");
    }
}

/// Runs what the model started, and what it posted back.
fn settle(h: &mut Harness) {
    let rb_core::spawn::Spawner::Hold(held) = h.app().m.spawner.clone() else { panic!("no held work") };
    loop {
        let work: Vec<_> = held.lock().drain(..).collect();
        if work.is_empty() {
            break;
        }
        for mut w in work {
            // a delayed push sleeps: run its effect by hand instead
            let waker = std::task::Waker::noop();
            let _ = w.as_mut().poll(&mut std::task::Context::from_waker(waker));
        }
        h.run();
    }
}

fn hold(h: &mut Harness) {
    h.app_mut().m.spawner = rb_core::spawn::Spawner::Hold(Default::default());
}

// TestSyncFolder
#[test]
fn two_machines_share_their_setup_through_a_folder() {
    let folder = tempfile::tempdir().unwrap();
    let bundle = folder.path().join(BUNDLE_FILE);
    let dir = folder.path().to_string_lossy().into_owned();
    let (mut a, _da) = setup();
    a.host.log.lock().dir = dir.clone();
    open(&mut a, "同步");
    a.click("选择同步文件夹");
    assert!(bundle.exists() && a.app().m.set.sync_dir == dir, "no bundle written");
    assert!(a.painted().contains(&t("上次同步")));
    a.click("确认");

    let (mut b, _db) = setup();
    b.app_mut().m.set.watch = vec!["DOGEUSDT".into()];
    b.host.log.lock().dir = dir.clone();
    open(&mut b, "同步");
    b.click("选择同步文件夹");
    assert!(b.app().m.set.sync_dir.is_empty() && b.has("用文件夹里的"), "no question whose to keep");
    b.click("用文件夹里的");
    let Some(Reload::Synced(got)) = b.app_mut().settings_ui.reload.take() else { panic!("nothing to start over on") };
    let s = parse_settings(&got);
    assert!(s.watch == a.app().m.set.watch && s.sync_dir == dir && s.sync_at.is_some());
    // the start over
    let (file, scripts) = (b.app().m.file.clone(), b.app().m.custom.dir.clone());
    std::fs::write(&file, &got).unwrap();
    let mut model = Model::test_from(load_settings(&file, None));
    (model.file, model.custom.dir) = (file, scripts);
    model.sync.adopt = true;
    model.watch_sync();
    let mut b = Harness::with(model);
    hold(&mut a);
    hold(&mut b);

    let held = std::fs::read(&bundle).unwrap();
    b.app_mut().m.push_sync();
    assert!(std::fs::read(&bundle).unwrap() == held, "written again for the setup it has");

    a.app_mut().m.set.watch.push("SOLUSDT".into());
    a.app_mut().m.push_away();
    assert!(std::fs::read(&bundle).unwrap() == held, "written in the window's thread");
    settle(&mut a);
    assert!(std::fs::read(&bundle).unwrap() != held && !a.app().m.sync.writing, "not written");
    // a dialog open: the change waits
    open(&mut b, "外观");
    b.app_mut().m.pull_sync();
    settle(&mut b);
    assert!(b.app().settings_ui.reload.is_none(), "taken under an open dialog");
    b.click("取消");
    b.run();
    let Some(Reload::Synced(got)) = b.app_mut().settings_ui.reload.take() else { panic!("the change did not come") };
    assert!(parse_settings(&got).watch.contains(&"SOLUSDT".to_string()));

    std::fs::remove_file(&bundle).unwrap();
    b.app_mut().m.pull_sync();
    settle(&mut b);
    assert!(bundle.exists(), "a bundle gone from the folder was not written again");
    b.app_mut().m.stop_sync();
    assert!(b.app().m.set.sync_dir.is_empty() && saved(&b).sync_dir.is_empty());
}

#[test]
fn a_sync_folder_that_cannot_be_used_says_so() {
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("a-file");
    std::fs::write(&file, "x").unwrap();
    for dir in [tmp.path().join("missing"), file] {
        let mut h = Harness::new();
        h.host.log.lock().dir = dir.to_string_lossy().into_owned();
        open(&mut h, "同步");
        h.click("选择同步文件夹");
        assert!(h.app().m.set.sync_dir.is_empty());
        assert!(h.app().m.sync.err.starts_with(&t("找不到文件夹 %s").replace("%s", "")), "{}", h.app().m.sync.err);
    }
}

// keys_test.go. The menus and tips of the top bar name no keys here yet.

fn record(h: &mut Harness, name: &str, mods: Modifiers, key: Key) {
    h.click(&tf!("%s的快捷键", t(name)));
    h.key_with(mods, key);
}

fn keys(h: &Harness) -> Vec<(String, String)> {
    h.app().m.set.keys.clone().into_iter().collect()
}

#[test]
fn the_keys_page_lists_every_shortcut() {
    let (h, _dir) = on_page("快捷键");
    let painted = h.painted();
    let shown = |s: String| painted.contains(&s) || h.has_text(&s);
    for c in rb_core::keys::COMMANDS {
        assert!(shown(t(c.name)) && shown(rb_core::keys::key_text(c.def)), "no row for {} with {}", c.name, c.def);
    }
    for (_, group) in rb_core::keys::FIXED_KEYS {
        for f in group {
            assert!(shown(t(f.name)) && shown(f.text()), "no row for {} with {}", f.name, f.text());
        }
    }
}

#[test]
fn a_rebound_key_runs_the_command_and_binds_the_next_start() {
    let (mut h, _dir) = on_page("快捷键");
    record(&mut h, "技术扫描器", Modifiers::ALT, Key::J);
    h.click("确认");
    h.key_with(Modifiers::ALT, Key::S);
    assert!(!h.app().m.screener.open, "the old key still opens the screener");
    h.key_with(Modifiers::ALT, Key::J);
    assert!(h.app().m.screener.open);
    let set = saved(&h);
    assert_eq!(set.keys.into_iter().collect::<Vec<_>>(), [("screener".to_string(), "Alt+J".to_string())]);
    let mut back = Harness::with(Model::test_from(saved(&h)));
    back.key_with(Modifiers::ALT, Key::J);
    assert!(back.app().m.screener.open);
}

#[test]
fn a_key_already_taken_is_refused() {
    let (mut h, _dir) = on_page("快捷键");
    for (mods, key, by) in [(Modifiers::ALT, Key::B, "策略回测"), (Modifiers::COMMAND, Key::Z, "撤销画线")] {
        record(&mut h, "价格警报", mods, key);
        let msg = tf!("已被「%s」占用", t(by));
        assert!(h.has_text(&msg) || h.painted().contains(&msg), "no {msg}");
        h.key(Key::Escape);
        assert!(h.app().m.settings_dialog.dialog, "Escape closed the dialog");
    }
    h.click("确认");
    assert!(keys(&h).is_empty(), "{:?}", keys(&h));
    h.key_with(Modifiers::ALT, Key::A);
    assert!(h.app().m.alerts.open, "the alerts' own key no longer opens them");
}

#[test]
fn a_shortcut_resets_alone_or_with_all_and_cancel_drops_it() {
    let (mut h, _dir) = on_page("快捷键");
    record(&mut h, "价格警报", Modifiers::ALT, Key::J);
    assert_eq!(keys(&h), [("alerts".to_string(), "Alt+J".to_string())]);
    h.click(&tf!("恢复「%s」的默认快捷键", t("价格警报")));
    assert!(keys(&h).is_empty());
    record(&mut h, "价格警报", Modifiers::ALT, Key::J);
    record(&mut h, "交易笔记", Modifiers::ALT, Key::M);
    assert_eq!(keys(&h).len(), 2);
    h.click("恢复默认");
    assert!(keys(&h).is_empty());
    record(&mut h, "价格警报", Modifiers::NONE, Key::Delete);
    assert_eq!(keys(&h), [("alerts".to_string(), String::new())]);
    h.click("取消");
    assert!(keys(&h).is_empty(), "取消 kept {:?}", keys(&h));
}

// TestInkShowsOnTheBackground: the colors the labels take.
#[test]
fn white_bodies_on_white_read_in_their_border_or_the_texts_color() {
    let black = rb_core::style::Color::hex("#000000");
    let white = rb_core::style::Color::hex("#ffffff");
    let mut st = rb_core::style::default_style();
    (st.up, st.down, st.border_up, st.background) = (white.into(), black.into(), black.into(), white.into());
    let mut k = theme_palette(false);
    (k.body_up, k.body_down) = (white, black);
    let ink = k.with_ink(&st, white);
    assert_eq!((ink.up, ink.down), (black, black));
    st.border_up = HexColor::default();
    assert_eq!(k.with_ink(&st, white).up, k.text);
}

/// TestSettingsConfirmsFollowTheirSwitch, TestTradeSettingsOrderConfirm
#[test]
fn the_order_confirmations_follow_their_switch_and_confirm_keeps_them() {
    use rb_lang::t;
    let mut h = crate::testing::Harness::new();
    let open = |h: &mut crate::testing::Harness| {
        crate::settings_view::open(h.app_mut(), "交易");
        h.run();
    };
    open(&mut h);
    for want in ["下单确认", "启用下单确认", "买入确认", "卖出确认", "平仓确认", "止盈止损确认", "撤单确认", "策略信号通知", "启用策略信号 Webhook"] {
        assert!(h.has(&t(want)), "the trading page misses {want}");
    }
    assert!(!h.has(&t("恢复默认")));
    // off, the actions' own take no clicks
    h.click(&t("启用下单确认"));
    h.click(&t("买入确认"));
    let c = h.app().m.set.order_confirm;
    assert!(c.skip_all && !c.skip_buy, "{c:?}");
    h.click(&t("启用下单确认"));
    h.click(&t("买入确认"));
    h.click(&t("取消"));
    assert_eq!(h.app().m.set.order_confirm, Default::default(), "取消 kept them");
    open(&mut h);
    h.click(&t("买入确认"));
    h.click(&t("确认"));
    let c = h.app().m.set.order_confirm;
    assert!(c.skip_buy && !c.skip_all, "{c:?}");
}
