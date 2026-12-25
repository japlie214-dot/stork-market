//! The marks of EDGAR's events above the time axis: E for earnings, F for
//! other periodic filings, S for splits.

use std::collections::BTreeMap;

use egui::{Align2, FontId, Rect, Sense, Ui, WidgetInfo, accesskit::Role, pos2, vec2};
use rb_core::edgar::{ChartEvent, Events};

use crate::app::App;
use crate::util::col;
use crate::chart::Frame;
use rb_core::chart::TIME_H;

const SIDE: f32 = 14.0;
const DAY_MS: i64 = 86_400_000;

fn letter(kind: &str) -> Option<&'static str> {
    match kind {
        "earnings" => Some("E"),
        "report" => Some("F"),
        "split" => Some("S"),
        _ => None,
    }
}

/// The bar whose day (UTC) is the event's, or the last one before it.
fn bar_of(f: &Frame, date: &str) -> Option<usize> {
    let day = chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d").ok()?;
    let next = day.and_hms_opt(0, 0, 0)?.and_utc().timestamp_millis() + DAY_MS;
    let i = f.bars.partition_point(|b| b.t < next).checked_sub(1)?;
    // past the newest bar's own span there is no bar to mark yet
    (next - DAY_MS < f.bars[i].t + f.iv_ms).then_some(i)
}

pub fn show(app: &mut App, ui: &mut Ui, frame: Option<&Frame>) {
    let Some(f) = frame else { return };
    let symbol = app.m.c().map(|c| c.symbol.clone()).unwrap_or_default();
    if app.m.set.edgar_marks_off || f.iv_ms < DAY_MS || !symbol.starts_with("US:") {
        return;
    }
    if app.m.edgar.events(&symbol).is_none() {
        let settings = crate::company::settings(app);
        app.m.want_chart_events(&symbol, settings);
    }
    let Some(Events::Ready(events)) = app.m.edgar.events(&symbol) else { return };
    // one mark a bar and letter
    let mut marks: BTreeMap<(usize, &str), Vec<&ChartEvent>> = BTreeMap::new();
    for e in events {
        if let (Some(l), Some(i)) = (letter(&e.kind), bar_of(f, &e.date))
            && (f.from..=f.to).contains(&i)
        {
            marks.entry((i, l)).or_default().push(e);
        }
    }
    let k = f.palette;
    let mut open = None;
    let (mut bar, mut stack) = (usize::MAX, 0.0);
    for ((i, l), events) in marks {
        (bar, stack) = if i == bar { (bar, stack + 1.0) } else { (i, 0.0) };
        let x = f.x(i as i64);
        let y = f.rect.max.y - TIME_H - SIDE / 2.0 - 2.0 - stack * (SIDE + 1.0);
        if x < f.plot.min.x + SIDE / 2.0 || x > f.plot.max.x - SIDE / 2.0 {
            continue;
        }
        let rect = Rect::from_center_size(pos2(x, y), vec2(SIDE, SIDE));
        let words: Vec<String> = events
            .iter()
            .map(|e| [e.form.as_str(), e.date.as_str(), e.title.as_str()].into_iter().filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" · "))
            .collect();
        let words = words.join("\n");
        let response = ui.interact(rect, ui.scope_id().with(("edgar-mark", i, l)), Sense::click());
        response.widget_info(|| WidgetInfo::labeled(Role::Button, true, format!("{l} {words}")));
        let ink = match l {
            "E" => k.accent,
            "S" => k.amber,
            _ => k.label,
        };
        let fill = col(ink);
        ui.painter().rect_filled(rect, 3.0, fill);
        ui.painter().text(rect.center(), Align2::CENTER_CENTER, l, FontId::proportional(10.0), egui::Color32::WHITE);
        if response.clicked() {
            open = events.iter().find(|e| !e.url.is_empty()).map(|e| e.url.clone());
        }
        response.on_hover_text(words);
    }
    if let Some(url) = open {
        app.m.host.open_url(&url);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use parking_lot::Mutex;
    use rb_core::spawn::Spawner;
    use rb_edgar::{Client, Settings, fake};

    use crate::testing::Harness;

    #[test]
    fn a_us_daily_chart_marks_its_filings_once_and_opens_them() {
        let service = fake::Fake::new(|_, _| {
            fake::Reply::Result(serde_json::json!({
                "dataset": "chart_events",
                "columns": [{"key": "date"}, {"key": "kind"}, {"key": "label"}, {"key": "url"}],
                "rows": [{"key": "a", "values": ["2024-02-20", "earnings", "Results announced", "https://example.com/a"], "src": [0]}],
                "sources": [{"form": "8-K"}]
            }))
        });
        let log = service.log.clone();
        let held = Arc::new(Mutex::new(Vec::new()));
        let mut h = Harness::new();
        let m = &mut h.app_mut().m;
        m.edgar.set_client(Client::with(Settings::default(), service));
        m.spawner = Spawner::Hold(held.clone());
        let c = m.c_mut().unwrap();
        (c.symbol, c.interval) = ("US:AAPL".into(), "1d".into());
        let start = 1_704_067_200_000; // 2024-01-01
        c.bars = Arc::new((0..60).map(|i| rb_market::Bar { t: start + i * super::DAY_MS, o: 10.0, h: 11.0, l: 9.0, c: 10.0, v: 1.0, ..Default::default() }).collect());
        h.run();
        let work: Vec<_> = std::mem::take(&mut *held.lock());
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        for w in work {
            rt.block_on(w);
        }
        h.app_mut().m.drain();
        h.run();
        let asked = log.lock().calls.iter().filter(|c| c.0 == "chart_events").count();
        assert_eq!(asked, 1);
        h.click("E 8-K · 2024-02-20 · Results announced");
        assert_eq!(h.host.log.lock().opened_urls, ["https://example.com/a"]);
        h.app_mut().m.set.edgar_marks_off = true;
        h.run();
        assert!(!h.has_text("Results announced"));
    }
}
