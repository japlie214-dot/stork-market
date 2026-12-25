//! What analysts expect of the company: Yahoo Finance's figures, the one page
//! here that is not the SEC's, and says so.

use std::sync::Arc;

use egui::{Align2, Rect, Sense, Stroke, Ui, pos2, vec2};
use rb_edgar::format::{self, FormatOptions};
use rb_edgar::{ColumnType, Dataset};
use rb_lang::{t, tf};
use rb_market::analyst::{Analysts, Failed, Slot, Votes};
use rb_ui::kit::{Button, Checkbox, Color, EmptyState, Palette, Segmented, icons, skeleton_rows, spinner, tabs, text};
use serde_json::{Value, json};

use crate::overview::stat;
use crate::{EdgarUi, Event, Page, chart, scroll};

/// What the app gives the page, and what is chosen on it.
#[derive(Default)]
pub(crate) struct AnalystPage {
    pub slot: Option<Slot>,
    /// The targets are drawn on the chart.
    pub lines: bool,
    /// The quarter whose forecast is followed, "" for the one under way.
    quarter: String,
}

fn number(v: Option<f64>, kind: ColumnType) -> String {
    v.map_or_else(|| format::MISSING.to_owned(), |v| format::number(v, kind, &FormatOptions::default()))
}

fn percent(v: f64) -> String {
    format!("{:+.1}%", v * 100.0)
}

fn consensus(key: &str) -> String {
    match key {
        "strong_buy" => t("强力买入"),
        "buy" => t("买入|评级"),
        "hold" => t("持有|评级"),
        "underperform" => t("跑输大盘"),
        "sell" | "strong_sell" => t("卖出|评级"),
        _ => format::MISSING.to_owned(),
    }
}

fn action(key: &str) -> String {
    match key {
        "init" => t("首次覆盖"),
        "up" => t("上调|评级"),
        "down" => t("下调|评级"),
        "main" => t("维持|评级"),
        "reit" => t("重申|评级"),
        other => other.to_owned(),
    }
}

fn period(key: &str) -> String {
    match key {
        "0q" => t("本季"),
        "+1q" => t("下季"),
        "0y" => t("本财年"),
        _ => t("下财年"),
    }
}

fn table(name: &str, title: String, currency: &str, columns: &[(&str, String, &str)], rows: Vec<Vec<Value>>) -> Dataset {
    let columns: Vec<Value> = columns.iter().map(|(key, label, kind)| json!({"key": key, "label": label, "type": kind})).collect();
    let rows: Vec<Value> = rows.into_iter().enumerate().map(|(i, values)| json!({"key": i.to_string(), "values": values})).collect();
    let currency = if currency.is_empty() { Value::Null } else { currency.into() };
    let d = json!({"dataset": name, "title": title, "currency": currency, "columns": columns, "rows": rows});
    serde_json::from_value(d).unwrap_or_default()
}

fn estimates(a: &Analysts) -> Dataset {
    let before = |e: &rb_market::analyst::Estimate| e.eps_before.iter().find(|b| b.0 == 30).map(|b| b.1);
    let columns = [
        ("forecast_for", t("期间"), "text"),
        ("period_end", t("截止日"), "date"),
        ("eps_expected", t("预期每股收益"), "per_share"),
        ("eps_30_days_ago", t("30 天前"), "per_share"),
        ("eps_low", t("每股收益最低"), "per_share"),
        ("eps_high", t("每股收益最高"), "per_share"),
        ("eps_year_ago", t("去年同期"), "per_share"),
        ("eps_change", t("每股收益同比"), "percent"),
        ("revenue_expected", t("预期营收"), "money"),
        ("revenue_low", t("营收最低"), "money"),
        ("revenue_high", t("营收最高"), "money"),
        ("revenue_change", t("营收同比"), "percent"),
        ("eps_analysts", t("分析师数"), "int"),
    ];
    let row = |e: &rb_market::analyst::Estimate| {
        vec![
            json!(period(&e.period)), json!(e.end), json!(e.eps), json!(before(e)), json!(e.eps_low), json!(e.eps_high),
            json!(e.eps_year_ago), json!(e.eps_growth), json!(e.revenue), json!(e.revenue_low), json!(e.revenue_high),
            json!(e.revenue_growth), json!(e.eps_analysts),
        ]
    };
    table("estimates", t("预期"), &a.currency, &columns, a.estimates.iter().map(row).collect())
}

fn reports(a: &Analysts) -> Dataset {
    let columns = [
        ("quarter_end", t("季度截止"), "date"),
        ("announced", t("公布日"), "date"),
        ("eps_expected", t("预期每股收益"), "per_share"),
        ("eps_actual", t("实际每股收益"), "per_share"),
        ("surprise", t("超出预期"), "percent"),
    ];
    let rows = a.history.reports.iter().rev();
    let rows = rows.map(|r| vec![json!(r.end), json!(r.day), json!(r.expected), json!(r.actual), json!(r.surprise())]);
    table("reports", t("业绩对比"), &a.currency, &columns, rows.collect())
}

fn ratings(a: &Analysts) -> Dataset {
    let columns = [
        ("date", t("日期"), "date"),
        ("firm", t("机构|评级"), "text"),
        ("rating_action", t("变动|评级"), "text"),
        ("rating_from", t("原评级"), "text"),
        ("rating_to", t("新评级"), "text"),
        ("target_before", t("原目标价"), "per_share"),
        ("target_now", t("新目标价"), "per_share"),
        ("target_change", t("目标价变动"), "percent"),
    ];
    let rows = a.ratings.iter().map(|r| {
        let moved = r.target.zip(r.target_before).map(|(now, was)| now / was - 1.0);
        let from = if r.from == r.to { "" } else { r.from.as_str() };
        vec![
            json!(r.day), json!(r.firm), json!(action(&r.action)), json!(from), json!(r.to), json!(r.target_before), json!(r.target),
            json!(moved),
        ]
    });
    table("ratings", t("评级记录"), "", &columns, rows.collect())
}

/// A card for a chart: its frame, title and latest figure. The plot is what is left.
fn card(ui: &mut Ui, k: &Palette, size: egui::Vec2, title: &str, latest: &str, said: &str) -> (egui::Painter, Rect, egui::Response) {
    let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
    let name = format!("{title} {latest} {said}").trim().to_owned();
    response.widget_info(|| egui::WidgetInfo::labeled(egui::accesskit::Role::Image, true, &name));
    let painter = ui.painter_at(rect);
    painter.rect_stroke(rect, 6.0, Stroke::new(1.0, k.line.to32()), egui::StrokeKind::Inside);
    let inner = rect.shrink(10.0);
    text::paint(&painter, inner.left_top(), Align2::LEFT_TOP, title, 12.0, 600, k.text.to32());
    text::paint(&painter, inner.right_top(), Align2::RIGHT_TOP, latest, 12.0, 600, k.text.to32());
    (painter, Rect::from_min_max(pos2(inner.left(), inner.top() + 24.0), inner.max), response)
}

fn nothing(painter: &egui::Painter, plot: Rect, k: &Palette, words: &str) {
    text::paint(painter, plot.center(), Align2::CENTER_CENTER, words, 12.0, 400, k.muted.to32());
}

/// The lowest to the highest target on one line, with the price among them.
fn target_range(ui: &mut Ui, k: &Palette, a: &Analysts, size: egui::Vec2) {
    let price = |v: f64| format::number(v, ColumnType::PerShare, &FormatOptions::default());
    let (painter, plot, _) = card(ui, k, size, &t("目标价区间"), "", &number(a.target.mean, ColumnType::PerShare));
    let (Some(low), Some(mean), Some(high)) = (a.target.low, a.target.mean, a.target.high) else {
        nothing(&painter, plot, k, format::MISSING);
        return;
    };
    let now = a.price.unwrap_or(mean);
    let (least, most) = (low.min(now), high.max(now));
    let span = (most - least).max(1e-9);
    let line = Rect::from_min_max(pos2(plot.left() + 24.0, plot.top()), pos2(plot.right() - 24.0, plot.bottom()));
    let x = |v: f64| line.left() + ((v - least) / span) as f32 * line.width();
    let y = plot.center().y;
    let bar = |from: f64, to: f64, color: Color| {
        painter.rect_filled(Rect::from_min_max(pos2(x(from), y - 3.0), pos2(x(to), y + 3.0)), 3.0, color.to32());
    };
    bar(least, most, k.line);
    bar(low, high, k.accent.alpha(0.35));
    // Two labels never stand on one another: the price is above, the targets below.
    let label = |v: f64, words: String, above: bool, color: Color| {
        let font = text::font(12.0, 500);
        let half = painter.layout_no_wrap(words.clone(), font, color.to32()).size().x / 2.0;
        let at = x(v).clamp(plot.left() + half, (plot.right() - half).max(plot.left() + half));
        let (y, side) = if above { (y - 12.0, Align2::CENTER_BOTTOM) } else { (y + 12.0, Align2::CENTER_TOP) };
        text::paint(&painter, pos2(at, y), side, words, 12.0, 500, color.to32());
        (at - half, at + half)
    };
    let middle = label(mean, tf!("平均 %s", price(mean)), false, k.accent);
    let half = |v: f64| painter.layout_no_wrap(price(v), text::font(12.0, 500), k.muted.to32()).size().x;
    if x(low) + half(low) / 2.0 + 6.0 < middle.0 {
        label(low, price(low), false, k.muted);
    }
    if x(high) - half(high) / 2.0 - 6.0 > middle.1 {
        label(high, price(high), false, k.muted);
    }
    painter.circle_filled(pos2(x(mean), y), 5.0, k.accent.to32());
    if let Some(now) = a.price {
        painter.vline(x(now), y - 9.0..=y + 9.0, Stroke::new(2.0, k.text.to32()));
        label(now, tf!("现价 %s", price(now)), true, k.text);
    }
}

fn vote_colors(k: &Palette) -> [Color; 5] {
    [k.up, k.up.alpha(0.55), k.muted.alpha(0.45), k.down.alpha(0.55), k.down]
}

/// How many say what, a bar a month, the latest last.
fn votes(ui: &mut Ui, k: &Palette, all: &[Votes], size: egui::Vec2) {
    let latest = all.iter().find(|v| v.ago == 0).map_or([0; 5], |v| v.counts);
    let said = tf!("%d 买入 · %d 持有 · %d 卖出", latest[0] + latest[1], latest[2], latest[3] + latest[4]);
    let (painter, plot, response) = card(ui, k, size, &t("评级分布"), if all.is_empty() { "" } else { &said }, "");
    let mut months: Vec<&Votes> = all.iter().collect();
    months.sort_by_key(|v| std::cmp::Reverse(v.ago));
    let Some(most) = months.iter().map(|v| v.counts.iter().sum::<u32>()).max() else {
        nothing(&painter, plot, k, format::MISSING);
        return;
    };
    let area = plot.with_max_y(plot.bottom() - 16.0);
    let slot = area.width() / months.len() as f32;
    let width = (slot * 0.5).min(48.0);
    let mut hovered = None;
    for (i, v) in months.iter().enumerate() {
        let x = area.left() + slot * (i as f32 + 0.5);
        let mut y = area.bottom();
        for (n, color) in v.counts.iter().zip(vote_colors(k)).rev() {
            let h = *n as f32 / most as f32 * area.height();
            if h > 0.0 {
                let r = Rect::from_min_max(pos2(x - width / 2.0, y - h), pos2(x + width / 2.0, y - 1.0));
                painter.rect_filled(r, 0.0, color.to32());
            }
            y -= h;
        }
        let when = if v.ago == 0 { t("本月|评级") } else { tf!("%d 个月前", v.ago) };
        text::paint(&painter, pos2(x, plot.bottom()), Align2::CENTER_BOTTOM, when, 11.0, 400, k.muted.to32());
        if response.hover_pos().is_some_and(|p| (p.x - x).abs() < slot / 2.0) {
            hovered = Some(*v);
        }
    }
    if let Some(v) = hovered {
        let names = [t("强力买入"), t("买入|评级"), t("持有|评级"), t("卖出|评级"), t("强力卖出")];
        response.on_hover_ui_at_pointer(|ui| {
            for ((name, n), color) in names.iter().zip(v.counts).zip(vote_colors(k)) {
                ui.horizontal(|ui| {
                    let (r, _) = ui.allocate_exact_size(vec2(10.0, 10.0), Sense::hover());
                    ui.painter().rect_filled(r, 2.0, color.to32());
                    ui.label(text::rich(format!("{name}  {n}"), 12.0, 400, k.text));
                });
            }
        });
    }
}

/// A figure by day: it holds until the day that changed it.
fn steps(ui: &mut Ui, k: &Palette, title: &str, points: &[(String, f64)], size: egui::Vec2) {
    let price = |v: f64| format::number(v, ColumnType::PerShare, &FormatOptions::default());
    let latest = points.last().map(|p| price(p.1)).unwrap_or_default();
    let (painter, plot, response) = card(ui, k, size, title, &latest, "");
    if points.len() < 2 {
        nothing(&painter, plot, k, &t("从今天起记录"));
        return;
    }
    let day = |d: &str| chrono::NaiveDate::parse_from_str(d, "%Y-%m-%d").map_or(0, |d| chrono::Datelike::num_days_from_ce(&d));
    let (first, last) = (day(&points[0].0), day(&points[points.len() - 1].0));
    let (low, high) = points.iter().fold((f64::MAX, f64::MIN), |(l, h), p| (l.min(p.1), h.max(p.1)));
    let room = ((high - low) * 0.12).max(high.abs() * 0.002).max(1e-6);
    let (low, high) = (low - room, high + room);
    let area = plot.with_max_y(plot.bottom() - 18.0);
    let x = |d: &str| area.left() + (day(d) - first) as f32 / (last - first).max(1) as f32 * area.width();
    let y = |v: f64| area.bottom() - ((v - low) / (high - low)) as f32 * area.height();
    let mut line = Vec::new();
    for (i, (d, v)) in points.iter().enumerate() {
        if i > 0 {
            line.push(pos2(x(d), y(points[i - 1].1)));
        }
        line.push(pos2(x(d), y(*v)));
    }
    painter.line(line, Stroke::new(1.8, k.accent.to32()));
    text::paint(&painter, plot.left_bottom(), Align2::LEFT_BOTTOM, &points[0].0, 11.0, 400, k.muted.to32());
    text::paint(&painter, plot.right_bottom(), Align2::RIGHT_BOTTOM, &points[points.len() - 1].0, 11.0, 400, k.muted.to32());
    if let Some(p) = response.hover_pos().filter(|p| area.expand(8.0).contains(*p)) {
        let at = points.iter().rposition(|(d, _)| x(d) <= p.x + 2.0).unwrap_or(0);
        painter.circle_filled(pos2(x(&points[at].0), y(points[at].1)), 4.0, k.accent.to32());
        let words = format!("{}  {}", points[at].0, price(points[at].1));
        response.on_hover_ui_at_pointer(|ui| {
            ui.label(text::rich(words, 12.0, 500, k.text));
        });
    }
}

/// Each quarter's expected earnings as a ring and the real ones as a dot.
fn surprises(ui: &mut Ui, k: &Palette, a: &Analysts, size: egui::Vec2) {
    let price = |v: f64| format::number(v, ColumnType::PerShare, &FormatOptions::default());
    let known: Vec<_> = a.history.reports.iter().filter(|r| r.actual.is_some()).collect();
    let known = &known[known.len().saturating_sub(12)..];
    let beaten = known.iter().filter(|r| r.surprise().is_some_and(|s| s > 0.0)).count();
    let said = if known.is_empty() { String::new() } else { tf!("%d 季中 %d 季超出预期", known.len(), beaten) };
    let (painter, plot, response) = card(ui, k, size, &t("每股收益：预期与实际"), &said, "");
    let mut quarters: Vec<(String, Option<f64>, Option<f64>)> = known.iter().map(|r| (r.end.clone(), r.expected, r.actual)).collect();
    if let Some(e) = a.this_quarter().filter(|e| e.eps.is_some()) {
        quarters.push((e.end.clone(), e.eps, None));
    }
    let values: Vec<f64> = quarters.iter().flat_map(|q| [q.1, q.2]).flatten().collect();
    if values.is_empty() {
        nothing(&painter, plot, k, format::MISSING);
        return;
    }
    let (low, high) = values.iter().fold((f64::MAX, f64::MIN), |(l, h), v| (l.min(*v), h.max(*v)));
    let span = (high - low).max(1e-6);
    let area = Rect::from_min_max(pos2(plot.left(), plot.top() + 6.0), pos2(plot.right(), plot.bottom() - 24.0));
    let slot = area.width() / quarters.len() as f32;
    let x = |i: usize| area.left() + slot * (i as f32 + 0.5);
    let y = |v: f64| area.bottom() - ((v - low) / span) as f32 * area.height();
    for (i, (_, expected, actual)) in quarters.iter().enumerate() {
        if let Some(v) = expected {
            painter.circle_stroke(pos2(x(i), y(*v)), 5.0, Stroke::new(1.5, k.muted.to32()));
        }
        if let Some(v) = actual {
            painter.circle_filled(pos2(x(i), y(*v)), 4.0, k.move_color(v - expected.unwrap_or(*v)).to32());
        }
    }
    let name = |i: usize| quarters[i].0.get(..7).unwrap_or_default().to_owned();
    text::paint(&painter, plot.left_bottom(), Align2::LEFT_BOTTOM, name(0), 11.0, 400, k.muted.to32());
    if quarters.len() > 1 {
        text::paint(&painter, plot.right_bottom(), Align2::RIGHT_BOTTOM, name(quarters.len() - 1), 11.0, 400, k.muted.to32());
    }
    if let Some(p) = response.hover_pos().filter(|p| plot.contains(*p)) {
        let i = (((p.x - area.left()) / slot).max(0.0) as usize).min(quarters.len() - 1);
        let (_, expected, actual) = quarters[i].clone();
        response.on_hover_ui_at_pointer(|ui| {
            ui.label(text::rich(name(i), 12.0, 600, k.text));
            if let Some(v) = expected {
                ui.label(text::rich(tf!("预期 %s", price(v)), 12.0, 400, k.muted));
            }
            if let Some(v) = actual {
                ui.label(text::rich(tf!("实际 %s", price(v)), 12.0, 500, k.text));
            }
        });
    }
}

impl EdgarUi {
    /// The US stock whose analysts the page shown is about.
    pub fn analysts_wanted(&mut self) -> Option<String> {
        if self.page != Page::Analysts || self.company.is_empty() {
            return None;
        }
        let listed = self.profile().and_then(|d| Some(d.value(&d.rows.first()?.key, "tickers").as_str()?.to_owned()));
        let listed = listed.unwrap_or_default();
        let listed: Vec<&str> = listed.split([',', ' ']).filter(|s| !s.is_empty()).collect();
        let asked = self.company.to_uppercase();
        let same = |t: &&str| t.eq_ignore_ascii_case(&asked);
        let plain = asked.len() <= 6 && asked.starts_with(|c: char| c.is_ascii_alphabetic()) && !asked.contains(' ');
        match listed.first() {
            Some(first) => Some(listed.iter().find(|t| same(t)).unwrap_or(first).to_string()),
            None => plain.then_some(asked),
        }
        .map(|ticker| format!("US:{ticker}"))
    }

    /// What is known of the company [`Self::analysts_wanted`] named, and
    /// whether its targets are drawn on the chart.
    pub fn set_analysts(&mut self, slot: Option<Slot>, lines: bool) {
        (self.analysts.slot, self.analysts.lines) = (slot, lines);
    }

    pub(crate) fn analysts_page(&mut self, ui: &mut Ui, k: &Palette) {
        let Some(symbol) = self.analysts_wanted() else {
            // the company's name is still being looked up, or it is not listed
            if self.busy() {
                skeleton_rows(ui, 8, 28.0);
            } else {
                EmptyState::new(t("没有分析师覆盖")).hint(t("它没有在美国上市的股票。")).icon(icons::SEARCH).show(ui);
            }
            return;
        };
        let a = match self.analysts.slot.clone() {
            Some(Slot::Ready(a)) => a,
            Some(Slot::Failed(e)) => {
                let (title, hint) = match &e {
                    Failed::NoCoverage => (t("没有分析师覆盖"), t("Yahoo 没有它的目标价、评级或预期。基金和小公司通常没有。")),
                    Failed::Limited => (t("Yahoo 请求过于频繁"), t("请稍后重试。")),
                    Failed::Other(said) => (t("无法从 Yahoo 读取"), said.clone()),
                };
                EmptyState::new(title).hint(hint).icon(icons::REFRESH).show(ui);
                if e != Failed::NoCoverage {
                    ui.vertical_centered(|ui| {
                        if ui.add(Button::new(t("重试"))).clicked() {
                            self.events.push(Event::RefreshAnalysts(symbol));
                        }
                    });
                }
                return;
            }
            _ => {
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    spinner(ui, 16.0);
                    ui.label(text::rich(t("正在读取分析师数据…"), 13.0, 500, k.text));
                });
                ui.add_space(8.0);
                skeleton_rows(ui, 8, 28.0);
                return;
            }
        };
        let mut at = self.tab.get(&Page::Analysts).copied().unwrap_or(0).min(3);
        let labels = [t("概况|分析师"), t("预期"), t("业绩对比"), t("评级记录")];
        tabs(ui, &mut at, &labels.each_ref().map(String::as_str));
        self.tab.insert(Page::Analysts, at);
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            let currency = if matches!(a.currency.as_str(), "" | "USD") { String::new() } else { format!(" · {}", a.currency) };
            ui.label(text::rich(tf!("来自 Yahoo Finance，不是 SEC 数据 · %s", a.day) + &currency, 12.0, 400, k.muted));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let mut lines = self.analysts.lines;
                if ui.add(Checkbox::new(&mut lines, t("在图表上显示目标价"))).changed() {
                    self.analysts.lines = lines;
                    self.events.push(Event::AnalystLines(lines));
                }
            });
        });
        ui.add_space(4.0);
        match at {
            0 => scroll(ui, "analysts", |ui| self.analysts_summary(ui, k, &a)),
            1 => drop(self.grid(ui, k, "analysts-estimates", &estimates(&a))),
            2 => drop(self.grid(ui, k, "analysts-reports", &reports(&a))),
            _ => drop(self.grid(ui, k, "analysts-ratings", &ratings(&a))),
        }
    }

    fn analysts_summary(&mut self, ui: &mut Ui, k: &Palette, a: &Arc<Analysts>) {
        ui.horizontal_wrapped(|ui| {
            stat(ui, k, &t("评级共识"), &consensus(&a.consensus));
            stat(ui, k, &t("平均目标价"), &number(a.target.mean, ColumnType::PerShare));
            stat(ui, k, &t("较现价"), &a.upside().map_or_else(|| format::MISSING.into(), percent));
            stat(ui, k, &t("分析师数"), &a.analysts.map_or_else(|| format::MISSING.into(), |n| n.to_string()));
            let next = if a.next_report_guessed { t("下次业绩（估计）") } else { t("下次业绩") };
            stat(ui, k, &next, a.next_report.as_deref().unwrap_or(format::MISSING));
            stat(ui, k, &t("本季预期每股收益"), &number(a.this_quarter().and_then(|e| e.eps), ColumnType::PerShare));
        });
        ui.add_space(10.0);
        let size = chart::card(ui, 2);
        ui.horizontal_wrapped(|ui| {
            target_range(ui, k, a, size);
            votes(ui, k, &a.votes, size);
        });
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            surprises(ui, k, a, size);
            let line: Vec<(String, f64)> = a.history.targets.iter().filter_map(|t| Some((t.day.clone(), t.mean?))).collect();
            let line = held(line, &a.day);
            steps(ui, k, &t("平均目标价的变化"), &line, size);
        });

        // How the forecast of a quarter moved, this one's or an earlier one's.
        let now = a.this_quarter().map(|e| e.end.clone()).unwrap_or_default();
        let mut ends = a.history.quarters();
        if !now.is_empty() && !ends.iter().any(|e| e.get(..7) == now.get(..7)) {
            ends.push(now.clone());
        }
        ends.sort();
        let ends = &ends[ends.len().saturating_sub(6)..];
        if ends.is_empty() {
            return;
        }
        ui.add_space(10.0);
        let mut at = ends.iter().position(|e| *e == self.analysts.quarter).unwrap_or(ends.len() - 1);
        ui.horizontal(|ui| {
            ui.label(text::rich(t("每股收益预期的变化"), 14.0, 600, k.text));
            if ends.len() > 1 {
                let names: Vec<&str> = ends.iter().map(|e| e.get(..7).unwrap_or(e)).collect();
                Segmented::new(&mut at, &names, &t("季度")).show(ui);
            }
        });
        self.analysts.quarter = ends[at].clone();
        ui.add_space(4.0);
        let line = a.forecast_line(&ends[at]);
        let wide = vec2(chart::card_width(ui, 1), 170.0);
        steps(ui, k, &tf!("截至 %s 的季度", ends[at]), &line, wide);
    }
}

/// The line drawn on to `today`, which changed nothing.
fn held(mut line: Vec<(String, f64)>, today: &str) -> Vec<(String, f64)> {
    if let Some((day, v)) = line.last().cloned()
        && day.as_str() < today
    {
        line.push((today.to_owned(), v));
    }
    line
}
