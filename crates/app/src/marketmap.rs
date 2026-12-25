//! The market heat map's window, drawn as TradingView's (marketmap.go).

use egui::{Align, Align2, Color32, Layout, Rect, ScrollArea, Sense, Stroke, StrokeKind, Ui, pos2, vec2};
use rb_core::{
    geom,
    marketmap::{MKT_BOARDS, MKT_COLS, MKT_FILTERS, MKT_LEGEND, format_money, mkt_value, signed_pct},
    treemap::layout_market_map,
};
use rb_lang::{t, tf};
use rb_market::Stock;
use rb_ui::kit::{Button, Column, Dialog, Segmented, Select, Sort, Table, table, text, theme};

use crate::app::App;

/// TradingView's heatmap colors, from down 3% and more to up 3% and more.
const RAMP: [u32; 7] = [0xf23645, 0xb22833, 0x801922, 0x303030, 0x1a3326, 0x056636, 0x089950];

fn hex(v: u32) -> Color32 {
    Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

/// A tile's color: the move rounded to a whole percent, the other way round
/// where the chart's up is red (红涨绿跌).
fn color(change: f64, red_up: bool) -> Color32 {
    let i = (change.clamp(-3.0, 3.0).round() + 3.0) as usize;
    hex(RAMP[if red_up { 6 - i } else { i }])
}

fn price(s: &Stock) -> String {
    let d = rb_core::chart::auto_decimals(s.last);
    crate::util::commas(&rb_core::chart::format_price(s.last, d))
}

fn ratio(v: f64) -> String {
    if v == 0.0 { "—".into() } else { format!("{v:.1}") }
}

fn controls(app: &mut App, ui: &mut Ui) {
    let p = app.m.set.market.clone();
    ui.horizontal(|ui| {
        let names: Vec<String> = MKT_BOARDS.iter().map(|b| t(b.1)).collect();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        let mut at = MKT_BOARDS.iter().position(|b| b.0 == p.board).unwrap_or(0);
        if Segmented::new(&mut at, &names, "mkt-board").show(ui).changed() {
            app.m.set_market_prefs(|p| p.board = MKT_BOARDS[at].0.into());
        }
        let sizes = [t("市值"), t("成交额")];
        let mut at = usize::from(p.size == "amount");
        if Segmented::new(&mut at, &[&sizes[0], &sizes[1]], "mkt-size").show(ui).changed() {
            app.m.set_market_prefs(|p| p.size = ["", "amount"][at].into());
        }
        let views = [t("热力图"), t("列表")];
        let mut at = usize::from(p.list);
        if Segmented::new(&mut at, &[&views[0], &views[1]], "mkt-view").show(ui).changed() {
            app.m.set_market_prefs(|p| p.list = at == 1);
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if ui.add_enabled(!app.m.mkt.loading, Button::new(t("刷新"))).clicked() {
                app.m.run_market_map(true);
            }
            let status = status(app);
            if !status.is_empty() {
                ui.label(text::rich(status, 12.0, 400, theme::palette(ui.ctx()).muted));
            }
        });
    });
    ui.horizontal(|ui| {
        for (i, f) in MKT_FILTERS.iter().enumerate() {
            if f.stocks && p.crypto() {
                continue;
            }
            ui.label(t(f.name));
            let names: Vec<String> = f.opts.iter().map(|o| t(o.1)).collect();
            let key = app.m.set.market.clone().filter_mut(i).clone();
            let mut at = f.opts.iter().position(|o| o.0 == key).unwrap_or(0);
            if ui.add(Select::new(&mut at, &names, t(f.name)).width(96.0)).changed() {
                app.m.set_market_prefs(|p| *p.filter_mut(i) = f.opts[at].0.into());
            }
        }
        if !app.m.mkt.sector.is_empty() {
            let name = app.m.sector_name(&app.m.mkt.sector);
            if ui.add(Button::new(tf!("← 全部板块（当前：%s）", name)).ghost()).clicked() {
                app.m.mkt.sector.clear();
            }
        }
    });
}

/// How many show and as of when, or that the board shown is an old one.
fn status(app: &App) -> String {
    let m = &app.m.mkt;
    let when = |f: &str| app.m.set.chart.loc().at(m.at).format(f).to_string();
    if m.loading && m.rows.is_empty() {
        String::new()
    } else if !m.err.is_empty() && !m.rows.is_empty() {
        tf!("没刷新上，显示的是 %s 的数据，稍后自动再试", when("%m-%d %H:%M"))
    } else if m.at != 0 {
        tf!("%d 只 · %s 更新", app.m.mkt_shown().len(), when("%H:%M:%S"))
    } else {
        String::new()
    }
}

/// The map; the market clicked.
fn map(app: &mut App, ui: &mut Ui, shown: &[Stock]) -> Option<String> {
    let k = theme::palette(ui.ctx());
    let (area, resp) = ui.allocate_exact_size(vec2(ui.available_width(), ui.available_height()), Sense::click());
    let (w, h) = (area.width(), area.height() - MKT_LEGEND);
    let prefs = app.m.set.market.clone();
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Image, true, t("热力图区域")));
    let (groups, tiles) = layout_market_map(shown, |s| prefs.weight(s), geom::Rect { x: 0.0, y: 0.0, w, h });
    (app.m.mkt.groups, app.m.mkt.tiles) = (groups.clone(), tiles.clone());
    let st = &app.m.set.chart;
    let red_up = st.up.is_set() && st.up.r > st.up.g || !st.up.is_set() && k.up.to32().r() > k.up.to32().g();
    let p = ui.painter().with_clip_rect(area.intersect(ui.clip_rect()));
    let (page, head) = if app.dark { (Color32::BLACK, Color32::WHITE) } else { (Color32::WHITE, k.text.to32()) };
    p.rect_filled(area, 0.0, page);
    let at = |r: geom::Rect| Rect::from_min_size(area.min + vec2(r.x, r.y), vec2(r.w, r.h));
    let pointer = resp.hover_pos();
    let mut hover = None;
    for g in groups.iter().filter(|g| g.head > 0.0) {
        let r = at(g.r);
        let clip = Rect::from_min_size(r.min, vec2(r.width(), g.head));
        text::paint(&p.with_clip_rect(clip), r.min + vec2(2.0, g.head / 2.0), Align2::LEFT_CENTER, format!("{} ›", app.m.sector_name(&g.name)), 11.5, 600, head);
    }
    for tile in &tiles {
        let s = &shown[tile.i];
        let r = at(tile.r).shrink(0.5);
        if r.width() <= 0.0 || r.height() <= 0.0 {
            continue;
        }
        p.rect_filled(r, 0.0, color(s.change, red_up));
        if pointer.is_some_and(|x| at(tile.r).contains(x)) {
            hover = Some(tile.i);
            p.rect_stroke(r, 0.0, Stroke::new(1.5, Color32::WHITE), StrokeKind::Inside);
        }
        // As large as the tile lets them be; nothing where they do not fit.
        let size = (r.width().min(r.height()) * 0.13 + 3.0).clamp(9.0, 18.0).round();
        let name = if prefs.board == "cn" { &s.name } else { &s.code };
        let p = p.with_clip_rect(r.intersect(p.clip_rect()));
        if r.height() >= 2.6 * size && r.width() >= text::width(&p, name, size, 600) + 4.0 {
            text::paint(&p, r.center() - vec2(0.0, size * 0.6), Align2::CENTER_CENTER, name, size, 600, Color32::WHITE);
            text::paint(&p, r.center() + vec2(0.0, size * 0.6), Align2::CENTER_CENTER, signed_pct(s.change), size, 500, Color32::WHITE);
        } else if r.height() >= size + 2.0 && r.width() >= text::width(&p, name, size, 600) + 4.0 {
            text::paint(&p, r.center(), Align2::CENTER_CENTER, name, size, 600, Color32::WHITE);
        }
    }
    // The key of the colors.
    for i in 0..RAMP.len() {
        let pct = if red_up { 3 - i as i32 } else { i as i32 - 3 };
        let x = area.min.x + 2.0 + i as f32 * 44.0;
        text::paint(&p, pos2(x + 22.0, area.max.y - 15.0), Align2::CENTER_CENTER, format!("{pct}%"), 10.0, 500, k.muted);
        p.rect_filled(Rect::from_min_size(pos2(x, area.max.y - 6.0), vec2(42.0, 4.0)), 0.0, hex(RAMP[i]));
    }
    if let Some(i) = hover {
        let s = &shown[i];
        resp.clone().on_hover_ui_at_pointer(|ui| {
            ui.label(text::rich(format!("{}  {}", s.name, s.code), 12.5, 600, k.text));
            let mut add = |label: &str, v: String| ui.label(format!("{}  {v}", t(label)));
            if !s.sector.is_empty() {
                add("板块", app.m.sector_name(&s.sector));
            }
            add("涨跌", signed_pct(s.change));
            add("最新价", price(s));
            if s.cap > 0.0 {
                add("市值", format_money(s.cap));
            }
            add("成交额", format_money(s.amount));
            if s.pe != 0.0 {
                add("市盈率", ratio(s.pe));
            }
        });
    }
    let x = resp.clicked().then(|| resp.interact_pointer_pos()).flatten()?;
    // A sector's name shows it alone.
    if let Some(g) = groups.iter().find(|g| g.head > 0.0 && Rect::from_min_size(at(g.r).min, vec2(g.r.w, g.head)).contains(x)) {
        app.m.mkt.sector = g.name.clone();
        return None;
    }
    tiles.iter().find(|t| at(t.r).contains(x)).map(|t| shown[t.i].id.clone())
}

/// The table in place of the map; the market clicked.
fn list(app: &mut App, ui: &mut Ui, shown: &[Stock]) -> Option<String> {
    let k = theme::palette(ui.ctx());
    let prefs = app.m.set.market.clone();
    let cols: Vec<(&str, &str, bool)> = MKT_COLS.iter().copied().filter(|c| !(c.2 && prefs.crypto())).collect();
    let mut columns = vec![Column::new(t("名称"), 140.0).grow(1.0)];
    columns.extend(cols.iter().map(|c| Column::new(t(c.1), 84.0).right().sortable()));
    let was = cols.iter().position(|c| c.0 == prefs.sort_col).map(|i| Sort { column: i + 1, descending: !prefs.sort_asc });
    let mut sort = was;
    let out = Table::new("mkt-table", t("市场热力图"), &columns).sort(&mut sort).show(
        ui,
        shown.len(),
        |i| shown[i].name.clone(),
        |ui, i, col, _| {
            let s = &shown[i];
            let (v, color) = if col == 0 {
                (format!("{}  {}", s.code, s.name), k.text)
            } else {
                let key = cols[col - 1].0;
                let v = mkt_value(key, s);
                match key {
                    "last" => (price(s), k.text),
                    "change" | "ytd" => (signed_pct(v), k.move_color(v)),
                    "" | "amount" => (format_money(v), k.text),
                    "turn" => (format!("{v:.2}%"), k.text),
                    _ => (ratio(v), k.text),
                }
            };
            table::cell(ui, &v, 400, color.to32());
        },
    );
    if sort != was
        && let Some(col) = sort.or(was).map(|s| cols[s.column - 1].0)
    {
        app.m.set_market_prefs(|p| {
            p.sort_asc = p.sort_col == col && !p.sort_asc;
            p.sort_col = col.into();
        });
    }
    out.list.clicked.map(|i| shown[i].id.clone())
}

pub fn dialog(app: &mut App, ctx: &egui::Context) {
    if !app.m.mkt.open {
        return;
    }
    let size = ctx.content_rect().size();
    let out = Dialog::new("market-map", t("市场热力图")).width(size.x - 80.0).show(ctx, |ui| {
        controls(app, ui);
        ui.add_space(6.0);
        let shown = app.m.mkt_shown();
        let mut picked = None;
        ui.allocate_ui(vec2(ui.available_width(), (size.y - 230.0).max(200.0)), |ui| {
            ui.set_min_size(ui.max_rect().size());
            if shown.is_empty() {
                let m = &app.m.mkt;
                let why = if m.rows.is_empty() && m.loading {
                    t("正在加载…")
                } else if m.rows.is_empty() && !m.err.is_empty() {
                    tf!("没加载上：%s", m.err)
                } else {
                    t("当前筛选条件下没有匹配的品种")
                };
                ScrollArea::vertical().show(ui, |ui| ui.label(why));
            } else if app.m.set.market.list {
                picked = list(app, ui, &shown);
            } else {
                picked = map(app, ui, &shown);
            }
        });
        picked
    });
    if let Some(id) = out.inner {
        app.m.close_market_map();
        let iv = app.m.active_cell().interval.clone();
        app.m.open_synced(&id, &iv);
        app.m.watch_quotes();
    } else if out.close {
        app.m.close_market_map();
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };

    use parking_lot::Mutex;
    use rb_core::{Model, marketmap::MktSnap, spawn::Spawner};
    use rb_net::{Request, Response, Stub};

    use super::*;
    use crate::testing::Harness;

    fn stock(code: &str, name: &str, sector: &str, last: f64, change: f64, cap: f64, amount: f64, turnover: f64, pe: f64) -> Stock {
        Stock { id: format!("US:{code}"), code: code.into(), name: name.into(), sector: sector.into(), last, change, cap, amount, turnover, pe, pb: 1.0, ytd: 5.0, ..Default::default() }
    }

    fn us() -> Vec<Stock> {
        let tech = "Electronic Technology";
        vec![
            stock("AAPL", "Apple Inc.", tech, 250.0, -1.18, 3.7e12, 5e10, 0.8, 33.0),
            stock("NVDA", "NVIDIA Corporation", tech, 180.0, 2.4, 4.4e12, 3e10, 1.2, 45.0),
            stock("MSFT", "Microsoft Corporation", tech, 420.0, 0.6, 3.1e12, 2e10, 0.5, 31.0),
            stock("JPM", "JPMorgan Chase & Co.", "Finance", 300.0, -0.44, 8e11, 5e9, 0.6, 13.0),
            stock("XOM", "Exxon Mobil Corporation", "Energy Minerals", 110.0, 3.6, 4.8e11, 4e9, 0.9, 14.0),
            stock("LCID", "Lucid", "", 2.5, -4.2, 7e9, 9e8, 12.0, -2.0),
        ]
    }

    type Held = Arc<Mutex<Vec<rb_core::spawn::Work>>>;

    /// The US board already in, fetches held until [`answer`].
    fn app(dir: &std::path::Path, east: Arc<AtomicBool>) -> (Harness, Held, Arc<Mutex<Vec<Request>>>) {
        let stub = Stub::new(move |r| {
            if east.load(Ordering::SeqCst) && r.url.contains("east.test") {
                Ok(Response::ok(r#"{"data":{"total":1,"diff":[{"f3":1,"f12":"AAPL","f13":105,"f14":"苹果","f20":3e12,"f100":"信息技术"}]}}"#))
            } else {
                Err(rb_net::NetError::Io("no network in tests".into()))
            }
        });
        let seen = stub.seen();
        let http = rb_net::Http::new(stub);
        let held = Held::default();
        let mut m = Model::test();
        m.file = dir.join("settings.json");
        m.tv = rb_market::TVScan { http: http.clone(), ..Default::default() };
        m.east = rb_market::Eastmoney { http, push: "https://east.test".into(), ..Default::default() };
        m.spawner = Spawner::Hold(held.clone());
        let at = m.now();
        m.mkt.snaps.insert(String::new(), MktSnap { at, rows: us() });
        (Harness::with(m), held, seen)
    }

    /// Runs the fetches started (the minute's timer is left waiting).
    fn answer(h: &mut Harness, held: &Held) {
        let jobs = std::mem::take(&mut *held.lock());
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        for job in jobs {
            let _ = rt.block_on(async { tokio::time::timeout(std::time::Duration::from_millis(300), job).await });
        }
        h.app_mut().m.drain();
        h.run();
    }

    fn open(h: &mut Harness) {
        h.click(&t("工具"));
        h.click(&t("市场热力图"));
        h.run();
    }

    fn ids(h: &Harness) -> Vec<String> {
        h.app().m.mkt_shown().into_iter().map(|s| s.id).collect()
    }

    /// The middle of a stock's tile, or of a sector's name.
    fn point(h: &Harness, id: &str, sector: &str) -> egui::Pos2 {
        let area = h.rect(&t("热力图区域"));
        let m = &h.app().m;
        let r = if sector.is_empty() {
            let shown = m.mkt_shown();
            let r = m.mkt.tiles.iter().find(|t| shown[t.i].id == id).expect("no tile").r;
            geom::Rect { x: r.x, y: r.y, w: r.w, h: r.h }
        } else {
            let g = m.mkt.groups.iter().find(|g| g.name == sector && g.head > 0.0).expect("no sector");
            geom::Rect { x: g.r.x, y: g.r.y, w: g.r.w, h: g.head }
        };
        area.min + vec2(r.x + r.w / 2.0, r.y + r.h / 2.0)
    }

    /// TestMarketMapColors: the move rounded to a whole percent, red and
    /// green the other way round where up is red.
    #[test]
    fn tiles_take_seven_colors_by_the_move() {
        for (change, want) in [(-5.0, 0xf23645), (-1.86, 0xb22833), (-1.18, 0x801922), (-0.44, 0x303030), (0.49, 0x303030), (1.06, 0x1a3326), (2.84, 0x089950), (5.0, 0x089950)] {
            assert_eq!(color(change, false), hex(want), "{change}%");
        }
        assert_eq!(color(3.0, true), hex(0xf23645));
    }

    /// TestMarketMap
    #[test]
    fn the_map_filters_sorts_and_opens_a_market() {
        let dir = tempfile::tempdir().unwrap();
        let (mut h, held, seen) = app(dir.path(), Arc::default());
        open(&mut h);
        assert!(h.app().m.mkt.open && h.app().modal_open() && h.app().m.mkt.rows.len() == 6);
        for want in ["美股", "A股", "港股", "加密货币", "市值", "成交额", "热力图", "列表"] {
            assert!(h.has(&t(want)), "no {want}");
        }
        assert!(h.has_text("6 只"), "no status");
        // a sector's name shows it alone, until 全部板块
        let p = point(&h, "", "Electronic Technology");
        h.click_at(p);
        assert_eq!((h.app().m.mkt.sector.as_str(), ids(&h).len()), ("Electronic Technology", 3));
        let back = tf!("← 全部板块（当前：%s）", h.app().m.sector_name("Electronic Technology"));
        h.click(&back);
        assert_eq!(h.app().m.mkt.sector, "");
        // the filters narrow the map, and are kept
        h.app_mut().m.set_market_prefs(|p| p.mv = "up".into());
        assert!(h.app().m.mkt_shown().iter().all(|s| s.change > 0.0));
        h.app_mut().m.set_market_prefs(|p| p.mv = String::new());
        h.click_last(&t("市盈率")); // the list's button, after its name
        h.click(&t("亏损"));
        assert_eq!(ids(&h), ["US:LCID"]);
        assert_eq!(rb_core::settings::load_settings(&dir.path().join("settings.json"), None).market.pe, "loss");
        h.app_mut().m.set_market_prefs(|p| p.pe = String::new());
        // the table sorts by a column, and a row opens its stock
        h.click(&t("列表"));
        assert!(h.app().m.set.market.list && h.has_text("NVDA"));
        h.app_mut().m.set_market_prefs(|p| p.sort_col = "change".into());
        h.run();
        assert_eq!((ids(&h)[0].as_str(), ids(&h)[5].as_str()), ("US:XOM", "US:LCID"));
        h.app_mut().m.set_market_prefs(|p| p.sort_asc = true);
        h.run();
        assert_eq!(ids(&h)[0], "US:LCID");
        h.click("XOM  Exxon Mobil Corporation");
        assert!(!h.app().m.mkt.open && h.app().m.active_cell().symbol == "US:XOM");
        // on the map, a stock's tile opens it
        open(&mut h);
        h.click(&t("热力图"));
        let p = point(&h, "US:NVDA", "");
        h.click_at(p);
        assert!(!h.app().m.mkt.open && h.app().m.active_cell().symbol == "US:NVDA");
        // coins have no ratios; TradingView not answering, they are Binance's
        // by turnover
        open(&mut h);
        held.lock().clear();
        h.click_last(&t("加密货币")); // the board, after the list's heading
        answer(&mut h, &held);
        assert!(!seen.lock().is_empty());
        h.app_mut().m.set_market_prefs(|p| (p.sort_col, p.sort_asc) = ("pe".into(), false));
        h.run();
        assert_eq!(ids(&h), ["BTCUSDT", "PEPEUSDT"]);
        assert!(!h.has(&t("市盈率")) && !h.has(&t("换手率")), "coins still offer ratios");
    }

    /// TestMarketMapEnglish
    #[test]
    fn the_map_shows_no_chinese_in_english() {
        let _lang = rb_lang::scoped("en");
        let dir = tempfile::tempdir().unwrap();
        let (mut h, _held, _) = app(dir.path(), Arc::default());
        h.app_mut().m.open_market_map();
        h.run();
        let check = |h: &Harness, view: &str| {
            for s in h.painted() {
                assert!(!s.chars().any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c)), "{view}: {s:?}");
            }
        };
        check(&h, "map");
        h.app_mut().m.set_market_prefs(|p| p.list = true);
        h.run();
        check(&h, "list");
    }

    /// TestMarketMapKeepsLastData and TestMarketMapFallsBackToEastmoney: a
    /// board not answered shows as it last came; Eastmoney answers for
    /// TradingView.
    #[test]
    fn a_board_not_answered_shows_as_it_last_came() {
        let dir = tempfile::tempdir().unwrap();
        let east = Arc::new(AtomicBool::new(false));
        let (mut h, held, seen) = app(dir.path(), east.clone());
        open(&mut h);
        held.lock().clear();
        assert!(seen.lock().is_empty(), "a board just in was asked for again");
        h.click(&t("刷新"));
        answer(&mut h, &held);
        assert!(h.app().m.mkt.rows.len() == 6 && h.has_text(&tf!("没刷新上，显示的是 %s 的数据，稍后自动再试", "").chars().take(3).collect::<String>()), "{:?}", h.app().m.mkt.err);
        east.store(true, Ordering::SeqCst);
        // another host: the one that did not answer is left to rest
        h.app_mut().m.east.push = "https://again.east.test".into();
        h.click(&t("刷新"));
        answer(&mut h, &held);
        assert!(h.app().m.mkt.err.is_empty() && ids(&h) == ["US:AAPL"] && h.has_text("1 只"), "{:?}", h.app().m.mkt.err);
    }

    /// The map's board is read from disk when the session has none.
    #[test]
    fn a_board_kept_on_disk_shows_at_once() {
        let dir = tempfile::tempdir().unwrap();
        let mut m = Model::test();
        m.icons.dir = Some(dir.path().into());
        let snap = MktSnap { at: m.now(), rows: us() };
        std::fs::write(dir.path().join("market-map-us.json"), serde_json::to_vec(&snap).unwrap()).unwrap();
        m.open_market_map();
        assert_eq!((m.mkt.rows.len(), m.mkt.loading), (6, false));
    }
}
