//! gex_view.go's panel: the gamma regime, and each strike's net GEX by expiry
//! group around the price.

use egui::{Align2, Color32, Rect, Sense, Ui, UiBuilder, pos2, vec2};
use rb_core::{
    chart::format_price,
    gex::{GEX_BUCKET_NAMES, GEX_NEAR},
    gex_view::{gex_age, gex_level_name, gex_money},
    style::Palette,
};
use rb_lang::{t, tf};
use rb_ui::kit::{icons, text};

use super::{
    common::{self, HEADER_H},
    gex_ink,
};
use crate::{
    app::App,
    chart::pct_text,
    util::{col, comma_price, commas},
};

pub fn show(app: &mut App, ui: &mut Ui) {
    let sym = app.m.active_cell().symbol.clone();
    let coin = app.m.gex_coin(&sym);
    if coin != app.m.gex.coin {
        app.m.sync_gex();
    }
    let k = crate::chart::palette(app);
    let (muted, ink) = (col(k.muted), col(k.text));
    let now = app.m.now();
    let full = ui.max_rect();
    let (head, rest) = full.split_top_bottom_at_y(full.min.y + HEADER_H);
    let mut sub = String::new();
    if !coin.is_empty() {
        sub = format!("{coin} · Deribit");
        if app.m.gex.report.currency == coin {
            sub = format!("{sub} · {}", gex_age(app.m.gex.report.at, now));
        }
    }
    let refresh_name = t("刷新期权数据");
    let h = common::header(ui, head, &k, &t("期权 Gamma（GEX）"), &sub, 11.0, (!coin.is_empty()).then_some(refresh_name.as_str()), &t("关闭期权 Gamma"));
    if h.close {
        app.m.toggle_gex();
        return;
    }
    let mut refresh = h.refresh;
    if coin.is_empty() {
        let words = t("GEX 只支持 BTC、ETH（数据来自 Deribit 期权）");
        common::message(ui, rest, Some((icons::GEX, muted.gamma_multiply(0.55))), &[(&words, 12.5, 400, muted)], None);
    } else if app.m.gex.report.currency != coin {
        if app.m.gex.err.is_empty() {
            let words = t("正在加载 Deribit 期权…");
            common::message(ui, rest, None, &[(&words, 12.5, 400, muted)], None);
        } else {
            let (title, err) = (t("期权数据加载失败"), app.m.gex.err.clone());
            refresh |= common::message(ui, rest, None, &[(&title, 13.5, 600, ink), (&err, 11.5, 400, muted)], Some(&t("重试")));
        }
    } else {
        // the note at the bottom, the stale line over it, the rows between
        let note = t("假设做市商买入看涨、卖出看跌：看涨记正，看跌记负。单位：百万美元 / 价格变动 1%。");
        let mut job = egui::text::LayoutJob::simple(note.clone(), text::font(10.0, 400), muted, rest.width() - 20.0);
        job.wrap.break_anywhere = false;
        let galley = ui.painter().layout_job(job);
        let (body, footer) = rest.split_top_bottom_at_y(rest.max.y - galley.size().y - 12.0);
        let stale_h = if app.m.gex.err.is_empty() { 0.0 } else { 28.0 };
        let (body, stale) = body.split_top_bottom_at_y(body.max.y - stale_h);
        common::line(ui, &k, footer.x_range(), footer.min.y + 0.5);
        ui.painter().galley(footer.min + vec2(10.0, 6.0), galley, muted);
        ui.interact(footer, ui.scope_id().with("gex-footer"), Sense::hover())
            .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, &note));
        ui.scope_builder(UiBuilder::new().max_rect(body), |ui| {
            ui.set_clip_rect(ui.clip_rect().intersect(body));
            ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
            regime(app, ui, &k, &sym);
            table(app, ui, &k, &sym);
        });
        if stale_h > 0.0 {
            ui.painter().rect_filled(stale, 0.0, col(k.field));
            common::line(ui, &k, stale.x_range(), stale.min.y + 0.5);
            let retry = t("重试");
            let w = text::width(ui.painter(), &retry, 11.0, 400) + 16.0;
            let button = Rect::from_min_size(pos2(stale.max.x - 10.0 - w, stale.center().y - 10.0), vec2(w, 20.0));
            let response = ui.interact(button, ui.scope_id().with("gex-stale-retry"), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
            response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &retry));
            if response.hovered() {
                ui.painter().rect_filled(button, 4.0, col(k.hover));
            }
            text::paint(ui.painter(), button.center(), Align2::CENTER_CENTER, retry.clone(), 11.0, 400, col(k.accent));
            let words = format!("{} · {}", gex_age(app.m.gex.report.at, now), app.m.gex.err);
            let room = Rect::from_min_max(pos2(stale.min.x + 10.0, stale.min.y), pos2(button.min.x - 6.0, stale.max.y));
            text::paint_in(ui.painter(), room, &words, 10.5, 400, col(k.down));
            ui.interact(room, ui.scope_id().with("gex-stale"), Sense::hover())
                .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, &words));
            refresh |= response.clicked();
        }
    }
    if refresh {
        app.m.refresh_gex();
    }
}

/// A line of the regime: its name at the left, its value at the right.
fn line(ui: &mut Ui, k: &Palette, name: &str, value: &str, color: Color32) {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 16.0), Sense::hover());
    let y = rect.center().y;
    text::paint(ui.painter(), pos2(rect.min.x + 10.0, y), Align2::LEFT_CENTER, name, 11.0, 400, col(k.muted));
    text::paint(ui.painter(), pos2(rect.max.x - 10.0, y), Align2::RIGHT_CENTER, value, 11.5, 600, color);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, format!("{name} {value}")));
    ui.add_space(5.0);
}

/// The dealers' gamma at the price, whether it damps or amplifies moves, and
/// where it flips.
fn regime(app: &App, ui: &mut Ui, k: &Palette, sym: &str) {
    let r = &app.m.gex.report;
    let price = |p: f64| comma_price(&app.m, sym, p);
    let pct = |p: f64| pct_text((p / r.spot - 1.0) * 100.0, 1);
    let (state, ink) = if r.at_price < 0.0 { (t("负 Gamma · 波动被放大"), k.down) } else { (t("正 Gamma · 波动被压制"), k.up) };
    ui.add_space(8.0);
    let (row, response) = ui.allocate_exact_size(vec2(ui.available_width(), 26.0), Sense::hover());
    let row = row.shrink2(vec2(10.0, 0.0));
    ui.painter().rect_filled(row, 4.0, col(ink.alpha(0.16)));
    text::paint(ui.painter(), pos2(row.min.x + 8.0, row.center().y), Align2::LEFT_CENTER, state.clone(), 12.0, 700, col(ink));
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, &state));
    ui.add_space(5.0);
    let flip = if r.flip > 0.0 { format!("{}  {}", price(r.flip), pct(r.flip)) } else { t("±30% 内没有") };
    line(ui, k, &t("指数价"), &price(r.spot), col(k.text));
    line(ui, k, &t("现价处 Gamma（百万美元 / 1%）"), &gex_money(r.at_price), col(ink));
    line(ui, k, &t("零 Gamma 价"), &flip, col(k.text));
    for l in &r.levels {
        line(ui, k, &gex_level_name(l), &format!("{}  {}", price(l.price), pct(l.price)), col(gex_ink(l.gex, k)));
    }
    ui.add_space(3.0);
    let y = ui.cursor().min.y;
    common::line(ui, k, ui.max_rect().x_range(), y - 0.5);
}

/// The strikes within ±15% of the price, highest first, with their net GEX by
/// expiry group and in all; the strike nearest the price is framed.
fn table(app: &App, ui: &mut Ui, k: &Palette, sym: &str) {
    const STRIKE_W: f32 = 62.0;
    const CELL_W: f32 = 41.0;
    const TOTAL_W: f32 = 48.0;
    let r = &app.m.gex.report;
    let rows: Vec<_> = r.strikes.iter().rev().filter(|st| (st.strike / r.spot - 1.0).abs() <= GEX_NEAR && (st.call != 0.0 || st.put != 0.0)).collect();
    let (mut near, mut max_cell, mut max_net) = (None, 0.0_f64, 0.0_f64);
    for (i, st) in rows.iter().enumerate() {
        if near.is_none_or(|n: usize| (st.strike - r.spot).abs() < (rows[n].strike - r.spot).abs()) {
            near = Some(i);
        }
        for v in st.by {
            max_cell = max_cell.max(v.abs());
        }
        max_net = max_net.max(st.net.abs());
    }
    // a column's words in the row, right-aligned but the strike's
    let cell = |ui: &Ui, row: Rect, col_at: usize, words: &str, size: f32, color: Color32| {
        let p = ui.painter();
        let x = row.min.x + 8.0;
        if col_at == 0 {
            text::paint(p, pos2(x, row.center().y), Align2::LEFT_CENTER, words, size, 400, color);
            return;
        }
        let right = x + STRIKE_W + col_at as f32 * (CELL_W + 1.0) + if col_at > GEX_BUCKET_NAMES.len() { TOTAL_W - CELL_W } else { 0.0 };
        text::paint(p, pos2(right - 3.0, row.center().y), Align2::RIGHT_CENTER, words, size, 400, color);
    };
    let shade = |ui: &Ui, row: Rect, col_at: usize, v: f64, top: f64| {
        if v == 0.0 || top <= 0.0 {
            return;
        }
        let w = if col_at > GEX_BUCKET_NAMES.len() { TOTAL_W } else { CELL_W };
        let right = row.min.x + 8.0 + STRIKE_W + col_at as f32 * (CELL_W + 1.0) + (w - CELL_W);
        let at = Rect::from_min_max(pos2(right - w, row.min.y), pos2(right, row.max.y));
        ui.painter().rect_filled(at, 0.0, col(gex_ink(v, k).alpha((0.05 + 0.4 * v.abs() / top) as f32)));
    };
    let muted = col(k.muted);
    let (head, _) = ui.allocate_exact_size(vec2(ui.available_width(), 22.0), Sense::hover());
    let names = std::iter::once(t("行权价")).chain(GEX_BUCKET_NAMES.iter().map(|n| (*n).to_owned())).chain([t("合计")]);
    for (i, name) in names.enumerate() {
        cell(ui, head, i, &name, 10.0, muted);
        ui.interact(head, ui.scope_id().with(("gex-col", i)), Sense::hover())
            .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, &name));
    }
    common::line(ui, k, head.x_range(), head.max.y - 0.5);
    egui::ScrollArea::vertical().id_salt("gex-rows").auto_shrink([false, false]).show(ui, |ui| {
        ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
        ui.add_space(2.0);
        for (i, st) in rows.iter().enumerate() {
            let (row, response) = ui.allocate_exact_size(vec2(ui.available_width(), 20.0), Sense::hover());
            cell(ui, row, 0, &commas(&format_price(st.strike, 0)), 10.5, col(k.text));
            for (j, v) in st.by.into_iter().enumerate() {
                shade(ui, row, j + 1, v, max_cell);
                cell(ui, row, j + 1, &gex_money(v), 10.5, col(gex_ink(v, k)));
            }
            shade(ui, row, st.by.len() + 1, st.net, max_net);
            cell(ui, row, st.by.len() + 1, &gex_money(st.net), 10.5, col(gex_ink(st.net, k)));
            if near == Some(i) {
                ui.painter().rect_stroke(row, 3.0, egui::Stroke::new(1.0, col(k.accent)), egui::StrokeKind::Inside);
            }
            let name = tf!("行权价 %s", comma_price(&app.m, sym, st.strike));
            response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, &name));
        }
        ui.add_space(2.0);
    });
}
