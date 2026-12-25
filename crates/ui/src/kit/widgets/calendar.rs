//! Choosing when: a month to click a day in, a box that opens one, and a
//! button for a stretch of time with the usual ones ready.

use chrono::{Datelike, Days, Local, Months, NaiveDate};
use egui::{
    Align2, CornerRadius, Id, Key, Popup, PopupCloseBehavior, Rect, Response, Role, Sense, Stroke, StrokeKind, Ui,
    WidgetInfo, pos2, vec2,
};
use rb_lang::{is_english, t, tf};

use super::button::{Button, IconButton};
use super::field::TextField;
use super::menu::MenuItem;
use super::{focus_ring, hand, keep_arrows, take_key};
use crate::kit::theme::{self, RADIUS, TEXT};
use crate::kit::{icons, text};

const DAY_W: f32 = 34.0;
const DAY_H: f32 = 30.0;
/// How wide a [`Calendar`] is.
pub const CALENDAR_W: f32 = 7.0 * DAY_W;

pub fn today() -> NaiveDate {
    Local::now().date_naive()
}

/// "5 Dec 2026", as the language shown writes it.
pub fn day_name(day: NaiveDate) -> String {
    if is_english() { day.format("%-d %b %Y").to_string() } else { day.format("%Y-%m-%d").to_string() }
}

/// A day as people type one: 2026-12-05, 2026/12/5, 20261205, 5 Dec 2026,
/// Dec 5 2026, 2026-12 or 2026, which mean their first day.
pub fn parse_day(words: &str) -> Option<NaiveDate> {
    let s = words.trim().replace(['/', '.', ',', ' ', '年', '月', '日'], "-");
    let parts: Vec<&str> = s.split('-').filter(|p| !p.is_empty()).collect();
    let month = |s: &str| {
        const NAMES: [&str; 12] = ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"];
        let s = s.to_lowercase();
        let name = NAMES.iter().position(|n| s.len() >= 3 && s.starts_with(n)).map(|i| i as u32 + 1);
        name.or_else(|| s.parse().ok().filter(|m| (1..=12).contains(m)))
    };
    let year = |s: &str| (s.len() == 4).then(|| s.parse::<i32>().ok()).flatten().filter(|y| (1900..2200).contains(y));
    let day = |s: &str| (s.len() <= 2).then(|| s.parse::<u32>().ok()).flatten();
    match parts[..] {
        [one] if one.len() == 8 => NaiveDate::parse_from_str(one, "%Y%m%d").ok().filter(|d| (1900..2200).contains(&d.year())),
        [y] => NaiveDate::from_ymd_opt(year(y)?, 1, 1),
        [y, m] if year(y).is_some() => NaiveDate::from_ymd_opt(year(y)?, month(m)?, 1),
        [m, y] => NaiveDate::from_ymd_opt(year(y)?, month(m)?, 1),
        [y, m, d] if year(y).is_some() => NaiveDate::from_ymd_opt(year(y)?, month(m)?, day(d)?),
        // Which of 5/12 is the month differs by country: only a named month will do.
        [a, b, y] if a.starts_with(|c: char| c.is_ascii_alphabetic()) => NaiveDate::from_ymd_opt(year(y)?, month(a)?, day(b)?),
        [a, b, y] if b.starts_with(|c: char| c.is_ascii_alphabetic()) => NaiveDate::from_ymd_opt(year(y)?, month(b)?, day(a)?),
        _ => None,
    }
}

fn month_name(m: u32) -> String {
    let first = NaiveDate::from_ymd_opt(2000, m, 1).unwrap_or_default();
    if is_english() { first.format("%b").to_string() } else { tf!("%d月", m) }
}

#[derive(Clone, Copy, PartialEq)]
enum View {
    Days,
    Months,
    Years,
}

#[derive(Clone, Copy)]
struct Shown {
    view: View,
    /// The first of the month shown.
    month: NaiveDate,
    /// The day the arrow keys are on.
    at: Option<NaiveDate>,
}

/// A month with its days to click; its title leads to the months and the years.
#[must_use = "show it"]
pub struct Calendar {
    id: Id,
    from: Option<NaiveDate>,
    to: Option<NaiveDate>,
    first: NaiveDate,
    last: NaiveDate,
}

impl Calendar {
    pub fn new(id: impl egui::AsIdSalt) -> Calendar {
        Calendar { id: Id::unique("calendar").with(id), from: None, to: None, first: NaiveDate::from_ymd_opt(1970, 1, 1).unwrap_or_default(), last: today() }
    }

    /// The days marked as chosen, from one to the other.
    pub fn chosen(mut self, from: Option<NaiveDate>, to: Option<NaiveDate>) -> Self {
        (self.from, self.to) = (from.or(to), to.or(from));
        self
    }

    /// Days outside these cannot be picked.
    pub fn limits(mut self, first: NaiveDate, last: NaiveDate) -> Self {
        (self.first, self.last) = (first, last.max(first));
        self
    }

    /// The day clicked.
    pub fn show(self, ui: &mut Ui) -> Option<NaiveDate> {
        let month_of = |d: NaiveDate| d.with_day(1).unwrap_or(d);
        let start = month_of(self.to.unwrap_or(self.last).clamp(self.first, self.last));
        let mut s = ui.data(|d| d.get_temp(self.id)).unwrap_or(Shown { view: View::Days, month: start, at: None });
        let mut picked = None;
        ui.vertical(|ui| {
            ui.set_width(CALENDAR_W);
            ui.spacing_mut().item_spacing.y = 4.0;
            self.head(ui, &mut s);
            match s.view {
                View::Days => picked = self.days(ui, &mut s),
                View::Months => self.months(ui, &mut s),
                View::Years => self.years(ui, &mut s),
            }
        });
        ui.data_mut(|d| d.insert_temp(self.id, s));
        picked
    }

    /// Shows the month of the day chosen again the next time.
    pub fn forget(ctx: &egui::Context, id: impl egui::AsIdSalt) {
        ctx.data_mut(|d| d.remove::<Shown>(Id::unique("calendar").with(id)));
    }

    fn head(&self, ui: &mut Ui, s: &mut Shown) {
        let step = |s: &Shown, by: i32| -> Option<NaiveDate> {
            let months = match s.view {
                View::Days => 1,
                View::Months => 12,
                View::Years => 144,
            };
            let to = if by < 0 { s.month.checked_sub_months(Months::new(months)) } else { s.month.checked_add_months(Months::new(months)) }?;
            let (first, last) = (self.first.with_day(1)?, self.last.with_day(1)?);
            // A step past the end stops at it rather than nowhere.
            let kept = to.clamp(first, last);
            (kept != s.month).then_some(kept)
        };
        let title = match s.view {
            View::Days if is_english() => s.month.format("%B %Y").to_string(),
            View::Days => tf!("%d年%d月", s.month.year(), s.month.month()),
            View::Months => s.month.year().to_string(),
            View::Years => format!("{} – {}", decade(s.month.year()), decade(s.month.year()) + 11),
        };
        ui.horizontal(|ui| {
            ui.set_width(CALENDAR_W);
            let (back, on) = match s.view {
                View::Days => (t("上个月"), t("下个月")),
                View::Months => (t("上一年"), t("下一年")),
                View::Years => (t("更早的年份"), t("更晚的年份")),
            };
            let to = step(s, -1);
            if ui.add_enabled(to.is_some(), IconButton::new(icons::SCROLL_LEFT, back).size(28.0)).clicked() {
                s.month = to.unwrap_or(s.month);
            }
            let wide = ui.available_width() - 28.0 - ui.spacing().item_spacing.x;
            let name = if s.view == View::Years { title.clone() } else { tf!("%s，点击选年月", title) };
            if ui.add(Button::new(title).ghost().weight(600).min_width(wide).height(28.0).name(name)).clicked() {
                s.view = if s.view == View::Days { View::Months } else { View::Years };
            }
            let to = step(s, 1);
            if ui.add_enabled(to.is_some(), IconButton::new(icons::SCROLL_RIGHT, on).size(28.0)).clicked() {
                s.month = to.unwrap_or(s.month);
            }
        });
    }

    fn days(&self, ui: &mut Ui, s: &mut Shown) -> Option<NaiveDate> {
        let k = theme::palette(ui.ctx());
        let names = [t("一|星期"), t("二|星期"), t("三|星期"), t("四|星期"), t("五|星期"), t("六|星期"), t("日|星期")];
        let (rect, grid) = ui.allocate_exact_size(vec2(CALENDAR_W, 20.0 + 6.0 * DAY_H), Sense::click());
        for (i, name) in names.iter().enumerate() {
            let at = pos2(rect.left() + (i as f32 + 0.5) * DAY_W, rect.top() + 9.0);
            let laid = text::layout(ui.painter(), name, 11.0, 500, k.muted.to32());
            text::galley(ui.painter(), at, Align2::CENTER_CENTER, laid, k.muted.to32());
        }
        // The arrows walk over the days, the page keys over the months.
        keep_arrows(ui, &grid, true, true);
        let mut picked = None;
        if grid.has_focus() {
            let at = s.at.or(self.to).unwrap_or(self.last).clamp(self.first, self.last);
            let days = |n: i64| if n < 0 { at.checked_sub_days(Days::new(-n as u64)) } else { at.checked_add_days(Days::new(n as u64)) };
            let moves = [
                (Key::ArrowLeft, days(-1)), (Key::ArrowRight, days(1)), (Key::ArrowUp, days(-7)), (Key::ArrowDown, days(7)),
                (Key::PageUp, at.checked_sub_months(Months::new(1))), (Key::PageDown, at.checked_add_months(Months::new(1))),
            ];
            let mut to = at;
            for (key, there) in moves {
                if take_key(ui, key) {
                    to = there.unwrap_or(at).clamp(self.first, self.last);
                    s.month = to.with_day(1).unwrap_or(to);
                }
            }
            s.at = Some(to);
            if take_key(ui, Key::Enter) || take_key(ui, Key::Space) {
                picked = Some(to);
            }
        } else {
            s.at = None;
        }
        let lead = s.month.weekday().num_days_from_monday() as i64;
        let now = today();
        for cell in 0..42i64 {
            let offset = cell - lead;
            let day = if offset < 0 { s.month.checked_sub_days(Days::new(-offset as u64)) } else { s.month.checked_add_days(Days::new(offset as u64)) };
            let Some(day) = day.filter(|d| d.month() == s.month.month()) else { continue };
            let corner = pos2(rect.left() + (cell % 7) as f32 * DAY_W, rect.top() + 20.0 + (cell / 7) as f32 * DAY_H);
            let place = Rect::from_min_size(corner, vec2(DAY_W, DAY_H));
            let open = (self.first..=self.last).contains(&day);
            let response = ui.interact(place, self.id.with(day), if open { Sense::click() } else { Sense::hover() });
            let ends = self.from == Some(day) || self.to == Some(day);
            let within = self.from.zip(self.to).is_some_and(|(a, b)| (a..=b).contains(&day));
            response.widget_info(|| WidgetInfo::selected(Role::Button, open, ends, day_name(day)));
            let round = CornerRadius::same(RADIUS as u8);
            let spot = Rect::from_center_size(place.center(), vec2(DAY_W - 4.0, DAY_H - 3.0));
            if within {
                let band = Rect::from_center_size(place.center(), vec2(DAY_W, DAY_H - 3.0));
                ui.painter().rect_filled(band, 0.0, k.chosen.to32());
            }
            if ends {
                ui.painter().rect_filled(spot, round, k.accent.to32());
            } else if open && response.hovered() {
                ui.painter().rect_filled(spot, round, k.hover.to32());
            }
            if day == now && !ends {
                ui.painter().rect_stroke(spot, round, Stroke::new(1.0, k.muted.to32()), StrokeKind::Inside);
            }
            if s.at == Some(day) {
                focus_ring(ui.painter(), spot, RADIUS, &k);
            }
            let ink = if ends {
                egui::Color32::WHITE
            } else if !open {
                k.muted.to32().gamma_multiply(0.45)
            } else if cell % 7 >= 5 {
                k.muted.to32()
            } else {
                k.text.to32()
            };
            let laid = text::layout(ui.painter(), day.day().to_string(), TEXT, if ends { 600 } else { 400 }, ink);
            text::galley(ui.painter(), place.center(), Align2::CENTER_CENTER, laid, ink);
            if hand(response).clicked() {
                picked = Some(day);
            }
        }
        picked
    }

    fn months(&self, ui: &mut Ui, s: &mut Shown) {
        let year = s.month.year();
        if let Some(m) = twelve(ui, |i| {
            let first = NaiveDate::from_ymd_opt(year, i as u32 + 1, 1)?;
            let after = first.checked_add_months(Months::new(1))?;
            let on = first == s.month;
            Some((month_name(i as u32 + 1), after > self.first && first <= self.last, on))
        }) {
            s.month = NaiveDate::from_ymd_opt(year, m as u32 + 1, 1).unwrap_or(s.month);
            s.view = View::Days;
        }
    }

    fn years(&self, ui: &mut Ui, s: &mut Shown) {
        let start = decade(s.month.year());
        if let Some(i) = twelve(ui, |i| {
            let y = start + i as i32;
            Some((y.to_string(), (self.first.year()..=self.last.year()).contains(&y), y == s.month.year()))
        }) {
            let to = s.month.with_year(start + i as i32).unwrap_or(s.month);
            s.month = to.clamp(self.first.with_day(1).unwrap_or(self.first), self.last.with_day(1).unwrap_or(self.last));
            s.view = View::Months;
        }
    }
}

/// The first of the twelve years a year is shown among.
fn decade(year: i32) -> i32 {
    year.div_euclid(12) * 12
}

/// Twelve buttons, three in a row: `(label, can be pressed, on)` of each.
fn twelve(ui: &mut Ui, of: impl Fn(usize) -> Option<(String, bool, bool)>) -> Option<usize> {
    let mut picked = None;
    let gap = 6.0;
    let wide = (CALENDAR_W - 2.0 * gap) / 3.0;
    for row in 0..4 {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            for i in row * 3..row * 3 + 3 {
                let Some((label, open, on)) = of(i) else { continue };
                if ui.add_enabled(open, Button::new(label).ghost().selected(on).min_width(wide).height(44.0)).clicked() {
                    picked = Some(i);
                }
            }
        });
    }
    picked
}

/// A stretch of time, open at either end.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Span {
    pub from: Option<NaiveDate>,
    pub to: Option<NaiveDate>,
}

impl Span {
    pub fn label(&self) -> String {
        match (self.from, self.to) {
            (None, None) => t("不限时间"),
            (Some(a), None) => tf!("%s 起", day_name(a)),
            (None, Some(b)) => tf!("截至 %s", day_name(b)),
            (Some(a), Some(b)) if a == b => day_name(a),
            (Some(a), Some(b)) => format!("{} – {}", day_name(a), day_name(b)),
        }
    }
}

/// The stretches people ask for most, by name, counted back from `now`.
pub fn usual_spans(now: NaiveDate) -> Vec<(String, Span)> {
    let since = |from: Option<NaiveDate>| Span { from, to: None };
    let year = |y: i32| Span { from: NaiveDate::from_ymd_opt(y, 1, 1), to: NaiveDate::from_ymd_opt(y, 12, 31) };
    let mut out = vec![
        (t("不限时间"), Span::default()),
        (t("最近 30 天"), since(now.checked_sub_days(Days::new(30)))),
        (t("最近 3 个月"), since(now.checked_sub_months(Months::new(3)))),
        (t("最近 12 个月"), since(now.checked_sub_months(Months::new(12)))),
        (t("最近 5 年"), since(now.checked_sub_months(Months::new(60)))),
    ];
    out.extend((0..4).map(|n| ((now.year() - n).to_string(), year(now.year() - n))));
    out
}

/// `presets` at the left and a month at the right to pick the first and the
/// last day in. `true` once a stretch is complete.
pub fn span_panel(ui: &mut Ui, id: &str, span: &mut Span, presets: &[(String, Span)], first: NaiveDate) -> bool {
    let k = theme::palette(ui.ctx());
    let half = Id::unique("span-from").with(id);
    let begun: Option<NaiveDate> = ui.data(|d| d.get_temp(half));
    let mut done = false;
    ui.horizontal_top(|ui| {
        if !presets.is_empty() {
            ui.vertical(|ui| {
                ui.set_width(130.0);
                ui.spacing_mut().item_spacing.y = 1.0;
                for (name, preset) in presets {
                    if ui.add(MenuItem::new(name.clone()).checked(begun.is_none() && span == preset).keep_open()).clicked() {
                        *span = *preset;
                        done = true;
                    }
                }
            });
            ui.add_space(6.0);
        }
        ui.vertical(|ui| {
            let words = match begun {
                Some(from) => tf!("从 %s 到…点击最后一天", day_name(from)),
                None => t("点击第一天，再点击最后一天"),
            };
            ui.label(text::rich(words, 12.0, 400, k.muted));
            let (from, to) = begun.map_or((span.from, span.to.or(span.from.map(|_| today()))), |b| (Some(b), Some(b)));
            if let Some(day) = Calendar::new(id).chosen(from, to).limits(first, today()).show(ui) {
                match begun {
                    Some(from) => {
                        *span = Span { from: Some(from.min(day)), to: Some(from.max(day)) };
                        done = true;
                    }
                    None => {
                        ui.data_mut(|d| d.insert_temp(half, day));
                    }
                }
            }
        });
    });
    if done {
        ui.data_mut(|d| d.remove::<NaiveDate>(half));
        Calendar::forget(ui.ctx(), id);
    }
    done
}

/// A button that says the stretch of time chosen and opens [`span_panel`].
/// Marked changed when another is.
pub fn span_button(ui: &mut Ui, id: &str, span: &mut Span, name: &str, first: NaiveDate) -> Response {
    let mut response = ui.add(Button::new(span.label()).icon(icons::CALENDAR).chevron().name(format!("{name}: {}", span.label())));
    let popup = Popup::default_response_id(&response);
    if response.clicked() && !Popup::is_id_open(ui.ctx(), popup) {
        Calendar::forget(ui.ctx(), id);
        ui.data_mut(|d| d.remove::<NaiveDate>(Id::unique("span-from").with(id)));
    }
    let mut done = false;
    Popup::menu(&response).id(popup).close_behavior(PopupCloseBehavior::CloseOnClickOutside).gap(4.0).show(|ui| {
        done = span_panel(ui, id, span, &usual_spans(today()), first);
    });
    if done {
        Popup::close_id(ui.ctx(), popup);
        response.mark_changed();
        ui.ctx().request_repaint();
    }
    response
}

/// A day to type or to pick: the box takes any usual way of writing it.
/// The day once typed whole and confirmed, or clicked.
pub fn day_panel(ui: &mut Ui, id: &str, typed: &mut String, chosen: Option<NaiveDate>, first: NaiveDate) -> (Option<NaiveDate>, bool) {
    let field = TextField::new(typed, t("日期")).hint("2026-01-31").width(CALENDAR_W.min(ui.available_width())).autofocus().show(ui);
    ui.add_space(4.0);
    let marked = parse_day(typed).or(chosen);
    if field.response.changed() && parse_day(typed).is_some() {
        Calendar::forget(ui.ctx(), id);
    }
    let clicked = Calendar::new(id).chosen(marked, marked).limits(first, today()).show(ui);
    (clicked, field.submitted)
}



#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::{Harness, kittest::Queryable};

    fn day(y: i32, m: u32, d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, d).unwrap()
    }

    #[test]
    fn days_are_read_as_people_write_them() {
        for words in ["2026-12-05", "2026/12/5", "20261205", "5 Dec 2026", "December 5, 2026", " 2026.12.05 ", "2026年12月5日"] {
            assert_eq!(parse_day(words), Some(day(2026, 12, 5)), "{words}");
        }
        assert_eq!(parse_day("2024"), Some(day(2024, 1, 1)));
        assert_eq!(parse_day("Mar 2024"), Some(day(2024, 3, 1)));
        // 5 December here, May 12 there: not guessed.
        for words in ["", "5/12/2026", "2026-13-01", "2026-02-30", "soon", "26", "1026"] {
            assert_eq!(parse_day(words), None, "{words}");
        }
    }

    type Picked = (Option<NaiveDate>, Span, bool);

    fn calendar(first: NaiveDate, last: NaiveDate, chosen: NaiveDate) -> Harness<'static, Picked> {
        let mut h = Harness::builder().with_size(vec2(500.0, 420.0)).build_ui_state(
            move |ui, state: &mut Picked| {
                theme::apply(ui.ctx(), &crate::kit::palette_for(true));
                if let Some(d) = Calendar::new("test").chosen(Some(chosen), None).limits(first, last).show(ui) {
                    state.0 = Some(d);
                }
            },
            Picked::default(),
        );
        let _english = rb_lang::scoped("en");
        h.run();
        h
    }

    fn click(h: &mut Harness<'static, Picked>, label: &str) {
        let _english = rb_lang::scoped("en");
        h.get_by_label(label).click();
        h.run();
    }

    #[test]
    fn a_day_years_back_is_five_clicks_away() {
        let mut h = calendar(day(2009, 6, 1), day(2026, 12, 25), day(2026, 12, 20));
        for label in ["December 2026, click to choose month and year", "2026, click to choose month and year", "2016", "Mar", "14 Mar 2016"] {
            click(&mut h, label);
        }
        assert_eq!(h.state().0, Some(day(2016, 3, 14)));
    }

    #[test]
    fn no_day_outside_the_limits_can_be_picked() {
        let mut h = calendar(day(2026, 12, 10), day(2026, 12, 25), day(2026, 12, 20));
        click(&mut h, "28 Dec 2026");
        click(&mut h, "3 Dec 2026");
        assert_eq!(h.state().0, None);
        click(&mut h, "10 Dec 2026");
        assert_eq!(h.state().0, Some(day(2026, 12, 10)));
    }

    #[test]
    fn a_stretch_is_two_clicks_in_either_order_or_one_preset() {
        let mut h = Harness::builder().with_size(vec2(600.0, 420.0)).build_ui_state(
            |ui, state: &mut Picked| {
                theme::apply(ui.ctx(), &crate::kit::palette_for(true));
                let presets = vec![("2024".to_owned(), Span { from: NaiveDate::from_ymd_opt(2024, 1, 1), to: NaiveDate::from_ymd_opt(2024, 12, 31) })];
                state.2 |= span_panel(ui, "stretch", &mut state.1, &presets, NaiveDate::from_ymd_opt(2000, 1, 1).unwrap());
            },
            (None, Span { from: Some(day(2020, 5, 1)), to: Some(day(2020, 5, 2)) }, false),
        );
        let _english = rb_lang::scoped("en");
        h.run();
        click(&mut h, "20 May 2020");
        assert!(!h.state().2, "half a stretch is none");
        click(&mut h, "11 May 2020");
        assert_eq!((h.state().1, h.state().2), (Span { from: Some(day(2020, 5, 11)), to: Some(day(2020, 5, 20)) }, true));
        click(&mut h, "2024");
        assert_eq!(h.state().1.from, Some(day(2024, 1, 1)));
    }
}
