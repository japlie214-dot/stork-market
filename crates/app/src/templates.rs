//! workspace.go's indicator templates, on the top bar beside 指标: those kept,
//! a click puts one on the chart, 存为模板 names the chart's to keep.

use egui::{Align, Layout, Ui, pos2, vec2};
use rb_core::indicator::kind_of;
use rb_lang::{t, tf};
use rb_ui::kit::{Button, IconButton, icons, popover, text, theme};

use crate::{app::App, bars};

#[derive(Debug, Default)]
pub struct TemplateUi {
    /// The name being typed to keep the chart's indicators by, and whether its
    /// field takes the keyboard.
    name: Option<String>,
    focus: bool,
}

/// The top bar's button and the panel under it.
pub fn button(app: &mut App, ui: &mut Ui) {
    let button = ui.add(IconButton::new(icons::IND_TEMPLATES, t("指标模板")).muted().tooltip(t("指标模板")));
    popover(&button, &t("指标模板"), 420.0, |ui| section(app, ui));
}

pub fn section(app: &mut App, ui: &mut Ui) {
    let k = theme::palette(ui.ctx());
    let has = !app.m.active_cell().indicators.is_empty();
    ui.spacing_mut().item_spacing.y = 4.0;
    ui.horizontal(|ui| {
        ui.label(text::rich(t("指标模板"), 13.0, 600, k.text));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if app.templates.name.is_none() && has && ui.add(Button::new(t("存为模板")).name(t("把图上的指标存为模板"))).clicked() {
                app.templates.name = Some(app.m.default_template_name());
                app.templates.focus = true;
            }
        });
    });
    if let Some(mut name) = app.templates.name.take() {
        let taken = app.m.set.templates.iter().any(|o| o.name == name.trim());
        match bars::name_row(ui, &mut name, std::mem::take(&mut app.templates.focus), "模板名称", taken) {
            Some(true) => app.m.save_template(&name),
            Some(false) => {}
            None => app.templates.name = Some(name),
        }
    }
    if app.m.set.templates.is_empty() && app.templates.name.is_none() {
        ui.label(text::rich(t("把图上的一组指标存下来，换个图表一点就全套加上。"), 12.0, 400, k.muted));
    }
    let list = app.m.set.templates.clone();
    egui::ScrollArea::vertical().id_salt("templates").max_height(360.0).show(ui, |ui| {
        for tp in &list {
            let (rect, resp) = bars::row(ui, 40.0, &tf!("套用模板 %s", tp.name), false);
            let p = ui.painter().with_clip_rect(rect.with_max_x(rect.max.x - 68.0));
            let end = text::paint(&p, pos2(rect.min.x + 12.0, rect.center().y), egui::Align2::LEFT_CENTER, &tp.name, 13.0, 600, k.text).max.x;
            let parts: Vec<String> = tp.indicators.iter().filter_map(|i| kind_of(&i.kind).map(|k| k.short.clone())).collect();
            text::paint(&p, pos2(end + 12.0, rect.center().y), egui::Align2::LEFT_CENTER, parts.join(" · "), 12.0, 400, k.muted);
            let at = |x: f32| egui::Rect::from_center_size(pos2(rect.max.x - x, rect.center().y), vec2(24.0, 24.0));
            let add = ui.put(at(50.0), IconButton::new(icons::PLUS, tf!("追加模板 %s", tp.name)).muted().size(24.0).icon_size(12.0));
            let del = ui.put(at(18.0), IconButton::new(icons::TRASH, tf!("删除模板 %s", tp.name)).muted().size(24.0).icon_size(13.0));
            if add.clicked() {
                app.m.apply_template(tp, true);
            } else if del.clicked() {
                app.m.delete_template(&tp.name);
            } else if resp.clicked() {
                app.m.apply_template(tp, false);
            }
        }
    });
}
