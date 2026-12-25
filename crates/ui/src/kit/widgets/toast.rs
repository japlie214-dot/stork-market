//! Short messages that come up in the corner and go away by themselves.

use egui::{Align2, Area, Id, Order, Role, Sense, Ui, vec2};

use super::button::IconButton;
use super::tooltip::surface_frame;
use crate::kit::theme::{self, SMALL, TEXT};
use crate::kit::{icons, text};

/// How long a toast stays, seconds.
pub const STAY: f64 = 5.0;
/// No more than this many at once; the oldest goes first.
const MOST: usize = 4;
const WIDTH: f32 = 320.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ToastKind {
    #[default]
    Info,
    Success,
    Warning,
    Error,
}

#[derive(Clone, Debug)]
struct Toast {
    id: u64,
    kind: ToastKind,
    title: String,
    text: String,
    /// When it goes, by egui's clock; unset until first shown.
    until: Option<f64>,
}

/// The app's toasts: push from anywhere it is at hand, show once a frame.
#[derive(Default)]
pub struct Toasts {
    items: Vec<Toast>,
    next: u64,
}

impl Toasts {
    pub fn push(&mut self, kind: ToastKind, title: impl Into<String>, text: impl Into<String>) {
        self.next += 1;
        self.items.push(Toast {
            id: self.next,
            kind,
            title: title.into(),
            text: text.into(),
            until: None,
        });
        if self.items.len() > MOST {
            self.items.remove(0);
        }
    }

    pub fn info(&mut self, message: impl Into<String>) {
        self.push(ToastKind::Info, "", message);
    }

    pub fn error(&mut self, message: impl Into<String>) {
        self.push(ToastKind::Error, "", message);
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// Draws them, the newest lowest, and drops those whose time is up. The
    /// pointer over one holds it.
    pub fn show(&mut self, ctx: &egui::Context) {
        let now = ctx.input(|i| i.time);
        self.items
            .retain(|t| t.until.is_none_or(|until| until > now));
        if self.items.is_empty() {
            return;
        }
        let k = theme::palette(ctx);
        let mut gone = Vec::new();
        Area::new(Id::unique("rustbar.toasts"))
            .order(Order::Tooltip)
            .anchor(Align2::RIGHT_BOTTOM, vec2(-16.0, -16.0))
            .show(ctx, |ui| {
                ui.spacing_mut().item_spacing.y = 8.0;
                for toast in &mut self.items {
                    let held = card(ui, &k, toast, &mut gone);
                    if held || toast.until.is_none() {
                        toast.until = Some(now + STAY);
                    }
                }
            });
        self.items.retain(|t| !gone.contains(&t.id));
        if let Some(next) = self.items.iter().filter_map(|t| t.until).reduce(f64::min) {
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(
                (next - now).clamp(0.0, STAY),
            ));
        }
    }
}

/// Draws one; returns whether the pointer is on it.
fn card(
    ui: &mut Ui,
    k: &crate::kit::palette::Palette,
    toast: &Toast,
    gone: &mut Vec<u64>,
) -> bool {
    let color = match toast.kind {
        ToastKind::Info => k.accent,
        ToastKind::Success => k.up,
        ToastKind::Warning => k.amber,
        ToastKind::Error => k.down,
    };
    let response = surface_frame(ui.ctx(), 12)
        .show(ui, |ui| {
            ui.set_width(WIDTH - 24.0);
            ui.horizontal_top(|ui| {
                let (dot, _) = ui.allocate_exact_size(vec2(8.0, 18.0), Sense::hover());
                ui.painter().circle_filled(dot.center(), 4.0, color.to32());
                ui.vertical(|ui| {
                    ui.set_width(WIDTH - 24.0 - 16.0 - 32.0);
                    ui.spacing_mut().item_spacing.y = 2.0;
                    if !toast.title.is_empty() {
                        ui.add(
                            egui::Label::new(text::rich(toast.title.clone(), TEXT, 600, k.text))
                                .wrap(),
                        );
                    }
                    let (size, ink) = if toast.title.is_empty() {
                        (TEXT, k.text)
                    } else {
                        (SMALL, k.muted)
                    };
                    ui.add(egui::Label::new(text::rich(toast.text.clone(), size, 400, ink)).wrap());
                });
                let close = IconButton::new(icons::CLOSE, rb_lang::t("关闭"))
                    .size(20.0)
                    .icon_size(12.0)
                    .muted()
                    .tooltip("");
                if ui.add(close).clicked() {
                    gone.push(toast.id);
                }
            });
        })
        .response;
    let label = if toast.title.is_empty() {
        toast.text.clone()
    } else {
        format!("{} {}", toast.title, toast.text)
    };
    ui.ctx().accesskit_node_builder(response.id, |node| {
        node.set_role(Role::Status);
        node.set_label(label.clone());
    });
    response.contains_pointer()
}
