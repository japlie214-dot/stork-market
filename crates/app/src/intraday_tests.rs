//! intraday_test.go: the minutes of a day, opened from a chart of days.

use std::{sync::Arc, time::Duration};

use egui::{Key, Pos2, pos2};
use rb_core::{Model, chart::default_view, intraday::MAX_INTRA_DAYS};
use rb_lang::{t, tf};
use rb_market::Bar;

use crate::testing::Harness;

/// BTC's days.
fn daily() -> Harness {
    let mut m = Model::test();
    m.open("BTCUSDT", "1d");
    let c = m.c_mut().unwrap();
    c.loading = false;
    c.bars = Arc::new(rb_core::model::fake_bars(300, 86_400_000));
    c.at_start = true;
    Harness::with(m)
}

/// Where bar `i`'s column is in the window, halfway up, clear of the legend and the bar of favorites.
fn at(h: &Harness, i: usize) -> Pos2 {
    let app = h.app();
    let f = app.charts.frame(app.m.active_id()).unwrap();
    let n = f.bars.len();
    pos2(f.plot.min.x + f.view.x(i as i64, f.plot.width(), n), f.plot.center().y)
}

fn n(h: &Harness) -> usize {
    h.app().m.active_cell().bars.len()
}

fn fake_minutes(day: Bar, count: usize) -> Vec<Bar> {
    (0..count)
        .map(|i| {
            let c = day.o + (day.c - day.o) * i as f64 / (count - 1) as f64;
            Bar { t: day.t + i as i64 * 60_000, o: c, h: c, l: c, c, v: 20.0 + (i % 60) as f64, ..Default::default() }
        })
        .collect()
}

/// Brings the minutes asked for, as the feed would; none for the days in
/// `missing`.
fn fill(h: &mut Harness, missing: &[i64]) {
    let d = h.app().tools.intra.as_ref().unwrap();
    for (&t, m) in &d.got {
        let mut m = m.lock();
        if m.in_ {
            continue;
        }
        m.in_ = true;
        if missing.contains(&t) {
            continue;
        }
        let day = *d.days.iter().find(|b| b.t == t).unwrap();
        (m.iv, m.bars) = ("1m".into(), fake_minutes(day, 1440));
    }
    h.run();
}

fn open(h: &Harness) -> bool {
    h.app().tools.intra.is_some()
}

/// TestIntradayFromTheColumn
#[test]
fn a_double_click_up_a_days_column_opens_its_minutes() {
    let mut h = daily();
    let i = n(&h) - 10;
    h.double_click_at(at(&h, i));
    let d = h.app().tools.intra.as_ref().expect("the minutes");
    assert_eq!((d.last, d.span, d.got.contains_key(&d.days[i].t)), (i, 1, true));
    assert!(h.has_text(&t("正在加载分时…")));
    h.key(Key::Escape);
    assert!(!open(&h));
    // right of the newest it goes back to the newest
    let id = h.app().m.active_id();
    h.app_mut().m.cell_mut(id).unwrap().view.spacing /= 2.0;
    h.app_mut().m.set.chart.right_bars = 20.0;
    h.app_mut().m.cell_mut(id).unwrap().view.offset = 20.0;
    h.run();
    std::thread::sleep(Duration::from_millis(400));
    let last = at(&h, n(&h) - 1);
    let spacing = h.app().m.active_cell().view.spacing;
    h.double_click_at(last + egui::vec2(3.0 * spacing, 0.0));
    assert!(!open(&h));
    assert_eq!(h.app().m.active_cell().view.spacing, default_view().spacing);
    // on hours it does neither
    h.app_mut().m.open("BTCUSDT", "1h");
    let c = h.app_mut().m.c_mut().unwrap();
    c.loading = false;
    c.bars = Arc::new(rb_core::model::fake_bars(300, 3_600_000));
    h.run();
    std::thread::sleep(Duration::from_millis(400));
    h.double_click_at(at(&h, n(&h) - 10));
    assert!(!open(&h));
}

/// TestIntradayOnAClick
#[test]
fn with_the_setting_on_a_click_opens_them_too() {
    let mut h = daily();
    let i = n(&h) - 10;
    h.click_at(at(&h, i));
    assert!(!open(&h), "a click opened the minutes with the setting off");
    h.app_mut().m.set.chart.click_intraday = true;
    std::thread::sleep(Duration::from_millis(400));
    let p = at(&h, i);
    h.drag(p, p + egui::vec2(30.0, 0.0));
    assert!(!open(&h), "a drag opened the minutes");
    std::thread::sleep(Duration::from_millis(400));
    // left of the dialog, so that the second click is on its backdrop
    let p = pos2(150.0, at(&h, i).y);
    h.click_at(p);
    assert!(open(&h));
    h.click_at(p);
    assert!(open(&h), "the double click's second click closed it");
    std::thread::sleep(Duration::from_millis(600));
    h.click_at(p);
    assert!(!open(&h), "a click beside it later did not close it");
}

/// TestIntradayDays
#[test]
fn keys_go_a_day_and_the_wheel_shows_more_days() {
    let mut h = daily();
    let count = n(&h);
    h.double_click_at(at(&h, count - 3));
    fill(&mut h, &[]);
    let shows = |h: &Harness, i: usize| {
        let ms = h.app().m.active_cell().bars[i].t;
        let date = h.app().m.set.chart.loc().at(ms).format("%Y-%m-%d").to_string();
        assert!(h.has_text(&date), "the title does not say {date}");
    };
    let d = |h: &Harness| {
        let d = h.app().tools.intra.as_ref().unwrap();
        (d.first(), d.last, d.span)
    };
    h.key(Key::PageUp);
    assert_eq!(d(&h).1, count - 4);
    shows(&h, count - 4);
    for _ in 0..5 {
        h.key(Key::PageDown);
    }
    h.key(Key::ArrowRight);
    assert_eq!(d(&h).1, count - 1, "past the newest");
    shows(&h, count - 1);
    fill(&mut h, &[]);
    let chart = h.rect(&t("分时图")).center();
    for _ in 0..5 {
        h.wheel_at(chart, 1.0);
    }
    assert_eq!(d(&h), (count - 6, count - 1, 6));
    shows(&h, count - 6);
    let gone = h.app().m.active_cell().bars[count - 6].t;
    fill(&mut h, &[gone]); // a day the feed has none of
    assert!(h.has_text(&tf!("%d 天的分时数据源已经不给了，没有画", 1)));
    h.hover_at(chart);
    h.key(Key::PageUp);
    assert_eq!(d(&h), (count - 7, count - 2, 6));
    for _ in 0..20 {
        h.wheel_at(chart, 1.0);
    }
    assert_eq!(d(&h).2, MAX_INTRA_DAYS);
    for _ in 0..20 {
        h.wheel_at(chart, -1.0);
    }
    assert_eq!(d(&h).2, 1);
    h.key(Key::Escape);
    assert!(!open(&h));
}
