//! The frameless window: the title bar is drawn by the app, with Windows'
//! caption buttons, its empty part drags the window and a double click
//! maximises it, and its edges resize it. On Windows the window keeps the
//! styles that snap it (dragging to an edge, Win+arrows), and its maximise
//! button shows Windows 11's snap layouts.

use egui::{
    Color32, CursorIcon, Rect, Response, Role, Sense, Stroke, Ui, UiBuilder, Vec2,
    ViewportBuilder, ViewportCommand, WidgetInfo, pos2, vec2, viewport::ResizeDirection,
};

use super::color::Color;
use super::svg::Icon;
use super::theme;
use super::widgets::focus_ring;

/// A caption button's width, as Windows'.
pub const CAPTION_W: f32 = 46.0;
/// The room the three caption buttons take at the title bar's right end.
pub const CAPTION_ROOM: f32 = 3.0 * CAPTION_W;
/// How far in from the window's edge a press resizes it.
const EDGE: f32 = 5.0;
/// And from a corner, along either edge.
const CORNER: f32 = 14.0;

/// Whether the app draws the window's buttons: elsewhere the system keeps its
/// own title bar.
pub const DRAWS_CAPTION: bool = cfg!(not(target_os = "macos"));

/// The window to open: no system title bar on Windows and Linux; on macOS the
/// traffic lights stay, over a title bar the app draws.
pub fn viewport(title: &str, size: [f32; 2]) -> ViewportBuilder {
    let builder = ViewportBuilder::default()
        .with_title(title)
        .with_app_id("rustbar")
        .with_inner_size(size)
        .with_min_inner_size([760.0, 480.0]);
    if cfg!(target_os = "macos") {
        builder
            .with_fullsize_content_view(true)
            .with_title_shown(false)
            .with_titlebar_shown(false)
    } else {
        builder.with_decorations(false).with_resizable(true)
    }
}

const MINIMIZE: Icon = Icon {
    body: "<path d='M0 5.5h10'/>",
    view: [10.0, 10.0],
    width: 1.0,
    degrees: 0,
};
const MAXIMIZE: Icon = Icon {
    body: "<rect x='.5' y='.5' width='9' height='9' rx='1.5'/>",
    view: [10.0, 10.0],
    width: 1.0,
    degrees: 0,
};
const RESTORE: Icon = Icon {
    body: "<path d='M2.5 2.5v-.5a1.5 1.5 0 0 1 1.5-1.5h4a1.5 1.5 0 0 1 1.5 1.5v4a1.5 1.5 0 0 1-1.5 1.5h-.5'/><rect x='.5' y='2.5' width='7' height='7' rx='1.2'/>",
    view: [10.0, 10.0],
    width: 1.0,
    degrees: 0,
};
const CLOSE: Icon = Icon {
    body: "<path d='M.5.5l9 9M9.5.5l-9 9'/>",
    view: [10.0, 10.0],
    width: 1.0,
    degrees: 0,
};

fn maximized(ctx: &egui::Context) -> bool {
    ctx.input(|i| i.viewport().maximized.unwrap_or(false))
}

/// One caption button. `hot` is Windows' hover over the maximise button,
/// which the system takes from egui to show the snap layouts.
fn caption(ui: &mut Ui, rect: Rect, icon: Icon, name: &str, close: bool, hot: bool) -> Response {
    let k = theme::palette(ui.ctx());
    let id = ui.make_persistent_id(("caption", name));
    let response = ui.interact(rect, id, Sense::click());
    let enabled = ui.is_enabled();
    response.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, name));
    let over = response.hovered() || hot;
    let down = response.is_pointer_button_down_on();
    let (fill, ink) = match (close, over, down) {
        (true, _, true) => (Color::hex(0xf1707a).to32(), Color32::WHITE),
        (true, true, _) => (Color::hex(0xe81123).to32(), Color32::WHITE),
        (false, _, true) => (k.hover.alpha(0.1).to32(), k.text.to32()),
        (false, true, _) => (k.hover.to32(), k.text.to32()),
        _ => (Color32::TRANSPARENT, k.text.to32()),
    };
    let painter = ui.painter();
    painter.rect_filled(rect, 0.0, fill);
    icon.paint(
        painter,
        Rect::from_center_size(rect.center(), Vec2::splat(10.0)),
        ink,
    );
    if response.has_focus() {
        focus_ring(painter, rect.shrink(2.0), 2.0, &k);
    }
    response
}

/// Draws minimise, maximise and close at the right end of `bar`, and acts on
/// them. Nothing on macOS, which keeps its own.
pub fn caption_buttons(ui: &mut Ui, bar: Rect) {
    if !DRAWS_CAPTION {
        return;
    }
    let ctx = ui.ctx().clone();
    let at = |from_right: f32| {
        Rect::from_min_size(
            pos2(bar.right() - (from_right + 1.0) * CAPTION_W, bar.top()),
            vec2(CAPTION_W, bar.height()),
        )
    };
    let full = maximized(&ctx);
    let min = caption(ui, at(2.0), MINIMIZE, &rb_lang::t("最小化"), false, false);
    let (icon, name) = if full {
        (RESTORE, rb_lang::t("还原"))
    } else {
        (MAXIMIZE, rb_lang::t("最大化"))
    };
    let max_rect = at(1.0);
    // Under a dialog's scrim the button takes no part.
    let covered = ctx.memory(|m| m.top_modal_layer().is_some());
    let hot = snap::maximize_at(&ctx, (!covered).then_some(max_rect));
    let max = caption(ui, max_rect, icon, &name, false, hot);
    let close = caption(ui, at(0.0), CLOSE, &rb_lang::t("关闭"), true, false);
    if min.clicked() {
        ctx.send_viewport_cmd(ViewportCommand::Minimized(true));
    }
    if max.clicked() {
        ctx.send_viewport_cmd(ViewportCommand::Maximized(!full));
    }
    if close.clicked() {
        ctx.send_viewport_cmd(ViewportCommand::Close);
    }
}

/// Makes `rect`, a part of the title bar with nothing on it, drag the window,
/// and a double click on it maximise or restore. Draw the bar's own controls
/// after it, so that they are above.
pub fn drag_area(ui: &mut Ui, rect: Rect) -> Response {
    let id = ui.make_persistent_id(("drag-area", rect.min.x.to_bits(), rect.min.y.to_bits()));
    // Not a stop for Tab.
    let response = ui.interact(rect, id, Sense::CLICK | Sense::DRAG);
    let ctx = ui.ctx();
    if response.double_clicked() {
        ctx.send_viewport_cmd(ViewportCommand::Maximized(!maximized(ctx)));
    } else if response.drag_started_by(egui::PointerButton::Primary) {
        ctx.send_viewport_cmd(ViewportCommand::StartDrag);
    }
    response
}

/// A title bar across the top of `ui`: the strip's color, draggable, with the
/// caption buttons, and `content` laid out left to right in the rest.
pub fn title_bar<R>(ui: &mut Ui, height: f32, content: impl FnOnce(&mut Ui) -> R) -> R {
    let k = theme::palette(ui.ctx());
    let (bar, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    ui.painter().rect_filled(bar, 0.0, k.strip.to32());
    drag_area(ui, bar);
    let mut inner = bar;
    if DRAWS_CAPTION {
        inner.max.x -= CAPTION_ROOM;
        inner.min.x += 10.0;
    } else {
        // Past macOS's traffic lights.
        inner.min.x += 78.0;
    }
    let mut child = ui.new_child(
        UiBuilder::new()
            .max_rect(inner)
            .id_salt("title-bar")
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    child.set_clip_rect(inner);
    let out = content(&mut child);
    caption_buttons(ui, bar);
    out
}

/// The edge or corner `pos` is on, if any.
fn edge(screen: Rect, pos: egui::Pos2) -> Option<ResizeDirection> {
    if !screen.contains(pos) {
        return None;
    }
    let near = |d: f32, within: f32| d < within;
    let (left, right) = (pos.x - screen.left(), screen.right() - pos.x);
    let (top, bottom) = (pos.y - screen.top(), screen.bottom() - pos.y);
    let on_side = near(left, EDGE) || near(right, EDGE);
    let on_end = near(top, EDGE) || near(bottom, EDGE);
    if !on_side && !on_end {
        return None;
    }
    let west = near(left, if on_end { CORNER } else { EDGE });
    let east = near(right, if on_end { CORNER } else { EDGE });
    let north = near(top, if on_side { CORNER } else { EDGE });
    let south = near(bottom, if on_side { CORNER } else { EDGE });
    Some(match (north, south, west, east) {
        (true, _, true, _) => ResizeDirection::NorthWest,
        (true, _, _, true) => ResizeDirection::NorthEast,
        (_, true, true, _) => ResizeDirection::SouthWest,
        (_, true, _, true) => ResizeDirection::SouthEast,
        (true, ..) => ResizeDirection::North,
        (_, true, ..) => ResizeDirection::South,
        (_, _, true, _) => ResizeDirection::West,
        _ => ResizeDirection::East,
    })
}

/// Lets the frameless window be resized by its edges. Call it last, so its
/// cursor wins over the widgets'.
pub fn resize_borders(ctx: &egui::Context) {
    let still = ctx.input(|i| {
        let v = i.viewport();
        v.maximized.unwrap_or(false) || v.fullscreen.unwrap_or(false)
    });
    if !DRAWS_CAPTION || still {
        return;
    }
    let screen = ctx.viewport_rect();
    let (hover, pressed) = ctx.input(|i| (i.pointer.hover_pos(), i.pointer.primary_pressed()));
    let Some(direction) = hover.and_then(|pos| edge(screen, pos)) else {
        return;
    };
    ctx.set_cursor_icon(match direction {
        ResizeDirection::North => CursorIcon::ResizeNorth,
        ResizeDirection::South => CursorIcon::ResizeSouth,
        ResizeDirection::East => CursorIcon::ResizeEast,
        ResizeDirection::West => CursorIcon::ResizeWest,
        ResizeDirection::NorthEast => CursorIcon::ResizeNorthEast,
        ResizeDirection::NorthWest => CursorIcon::ResizeNorthWest,
        ResizeDirection::SouthEast => CursorIcon::ResizeSouthEast,
        ResizeDirection::SouthWest => CursorIcon::ResizeSouthWest,
    });
    if pressed {
        ctx.send_viewport_cmd(ViewportCommand::BeginResize(direction));
    }
}

/// The thin line round the window, where the system draws none.
pub fn border(ctx: &egui::Context) {
    if !DRAWS_CAPTION || maximized(ctx) || cfg!(windows) {
        return;
    }
    let k = theme::palette(ctx);
    let painter = ctx.layer_painter(egui::LayerId::new(
        egui::Order::Foreground,
        egui::Id::unique("window-border"),
    ));
    painter.rect_stroke(
        ctx.viewport_rect(),
        0.0,
        Stroke::new(1.0, k.line.to32()),
        egui::StrokeKind::Inside,
    );
}

/// Lets Windows know where the maximise button is, so that pointing at it
/// shows the snap layouts. Call once with the window's handle.
pub fn install_snap_layouts(window: &impl raw_window_handle::HasWindowHandle, ctx: &egui::Context) {
    #[cfg(windows)]
    if let Ok(handle) = window.window_handle()
        && let raw_window_handle::RawWindowHandle::Win32(win32) = handle.as_raw()
    {
        snap::install(win32.hwnd.get(), ctx.clone());
    }
    #[cfg(not(windows))]
    let _ = (window, ctx);
}

#[cfg(windows)]
mod snap {
    //! Windows 11 offers its snap layouts over what the window says is its
    //! maximise button (`HTMAXBUTTON`). Saying so makes that spot part of the
    //! frame: the pointer there no longer reaches egui, so the hover and the
    //! click are passed on from here.

    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicBool, AtomicI32, AtomicIsize, Ordering};

    use egui::Rect;
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
    use windows_sys::Win32::Graphics::Gdi::ScreenToClient;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        TME_LEAVE, TME_NONCLIENT, TRACKMOUSEEVENT, TrackMouseEvent,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CallWindowProcW, DefWindowProcW, GWLP_WNDPROC, HTMAXBUTTON, IsZoomed, SW_MAXIMIZE,
        SW_RESTORE, SetWindowLongPtrW, ShowWindow, WM_MOUSEMOVE, WM_NCHITTEST, WM_NCLBUTTONDBLCLK,
        WM_NCLBUTTONDOWN, WM_NCLBUTTONUP, WM_NCMOUSELEAVE, WM_NCMOUSEMOVE, WNDPROC,
    };

    /// The button in the window's own pixels: left, top, right, bottom.
    static BUTTON: [AtomicI32; 4] = [const { AtomicI32::new(0) }; 4];
    static HOT: AtomicBool = AtomicBool::new(false);
    static PRESSED: AtomicBool = AtomicBool::new(false);
    static PREVIOUS: AtomicIsize = AtomicIsize::new(0);
    static CONTEXT: OnceLock<egui::Context> = OnceLock::new();

    /// Tells where the button is now and returns whether it is pointed at.
    pub fn maximize_at(ctx: &egui::Context, rect: Option<Rect>) -> bool {
        let scale = ctx.pixels_per_point();
        let r = rect.map_or([0.0; 4], |r| [r.left(), r.top(), r.right(), r.bottom()]);
        for (slot, v) in BUTTON.iter().zip(r) {
            slot.store((v * scale).round() as i32, Ordering::Relaxed);
        }
        rect.is_some() && HOT.load(Ordering::Relaxed)
    }

    fn set_hot(hot: bool) {
        if HOT.swap(hot, Ordering::Relaxed) != hot
            && let Some(ctx) = CONTEXT.get()
        {
            ctx.request_repaint();
        }
    }

    unsafe extern "system" fn procedure(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
        let on_button = w == HTMAXBUTTON as usize;
        match msg {
            WM_NCHITTEST => {
                let mut at = POINT {
                    x: i32::from(l as u32 as u16 as i16),
                    y: i32::from((l as u32 >> 16) as u16 as i16),
                };
                // SAFETY: the window is the one this procedure was set on, and
                // `at` lives across the call.
                let ok = unsafe { ScreenToClient(hwnd, &mut at) } != 0;
                let [left, top, right, bottom] =
                    [0, 1, 2, 3].map(|i| BUTTON[i].load(Ordering::Relaxed));
                if ok && at.x >= left && at.x < right && at.y >= top && at.y < bottom {
                    return HTMAXBUTTON as LRESULT;
                }
            }
            WM_NCMOUSEMOVE => {
                set_hot(on_button);
                if on_button {
                    let mut track = TRACKMOUSEEVENT {
                        cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE | TME_NONCLIENT,
                        hwndTrack: hwnd,
                        dwHoverTime: 0,
                    };
                    // SAFETY: a filled structure for this window.
                    unsafe { TrackMouseEvent(&mut track) };
                }
            }
            WM_NCMOUSELEAVE | WM_MOUSEMOVE => {
                set_hot(false);
                PRESSED.store(false, Ordering::Relaxed);
            }
            // The system's own press and release would draw its old button.
            WM_NCLBUTTONDOWN | WM_NCLBUTTONDBLCLK if on_button => {
                PRESSED.store(true, Ordering::Relaxed);
                return 0;
            }
            WM_NCLBUTTONUP if on_button => {
                if PRESSED.swap(false, Ordering::Relaxed) {
                    set_hot(false);
                    // SAFETY: the window is alive while it gets messages.
                    unsafe {
                        let show = if IsZoomed(hwnd) != 0 {
                            SW_RESTORE
                        } else {
                            SW_MAXIMIZE
                        };
                        ShowWindow(hwnd, show);
                    }
                }
                return 0;
            }
            _ => {}
        }
        let previous = PREVIOUS.load(Ordering::Relaxed);
        // SAFETY: `previous` is the procedure the window had, as Windows
        // returned it when this one took its place.
        unsafe {
            if previous == 0 {
                DefWindowProcW(hwnd, msg, w, l)
            } else {
                let previous: WNDPROC = std::mem::transmute::<isize, WNDPROC>(previous);
                CallWindowProcW(previous, hwnd, msg, w, l)
            }
        }
    }

    pub fn install(hwnd: isize, ctx: egui::Context) {
        if CONTEXT.set(ctx).is_err() {
            return;
        }
        let procedure = procedure as *const () as isize;
        // SAFETY: `hwnd` is the live window of this thread, and the procedure
        // passes everything it does not handle to the one it replaces.
        let previous = unsafe { SetWindowLongPtrW(hwnd as HWND, GWLP_WNDPROC, procedure) };
        PREVIOUS.store(previous, Ordering::Relaxed);
    }
}

#[cfg(not(windows))]
mod snap {
    pub fn maximize_at(_: &egui::Context, _: Option<egui::Rect>) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_edges_and_corners_resize_and_the_rest_does_not() {
        let screen = Rect::from_min_size(egui::Pos2::ZERO, vec2(800.0, 600.0));
        let at = |x, y| edge(screen, pos2(x, y));
        assert_eq!(at(400.0, 300.0), None);
        assert_eq!(at(400.0, 2.0), Some(ResizeDirection::North));
        assert_eq!(at(400.0, 598.0), Some(ResizeDirection::South));
        assert_eq!(at(1.0, 300.0), Some(ResizeDirection::West));
        assert_eq!(at(799.0, 300.0), Some(ResizeDirection::East));
        assert_eq!(at(2.0, 10.0), Some(ResizeDirection::NorthWest));
        assert_eq!(at(790.0, 1.0), Some(ResizeDirection::NorthEast));
        assert_eq!(at(10.0, 599.0), Some(ResizeDirection::SouthWest));
        assert_eq!(at(798.0, 590.0), Some(ResizeDirection::SouthEast));
        assert_eq!(at(400.0, 6.0), None);
        assert_eq!(at(900.0, 1.0), None);
    }
}
