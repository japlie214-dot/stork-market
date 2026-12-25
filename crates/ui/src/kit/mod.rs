//! The look of RustBar: OpenBar's palette and theme (`draw.go`), its fonts
//! and icons, the controls, and the frameless window.
//!
//! Start a window with [`theme::apply`] before the first frame (it installs
//! the fonts), then use the widgets; they read the palette from egui.

pub mod color;
pub mod fonts;
pub mod gallery;
pub mod icons;
pub mod palette;
pub mod svg;
pub mod text;
pub mod theme;
pub mod widgets;
pub mod window;

pub use color::{Color, luma, on_color, readable};
pub use palette::{ChartColors, Ink, Palette, chart_palette, palette_for};
pub use svg::{Icon, icon};
pub use widgets::badge::{Tone, badge, status};
pub use widgets::button::{Button, IconButton, Kind};
pub use widgets::calendar::{self, Calendar, Span};
pub use widgets::checkbox::Checkbox;
pub use widgets::color_picker::ColorPicker;
pub use widgets::dialog::{Dialog, DialogOutput, footer};
pub use widgets::field::{FieldOutput, NumberField, TextField};
pub use widgets::list::{List, ListOutput, RowState};
pub use widgets::menu::{self, MenuItem, context_menu};
pub use widgets::reorder::{self, Axis, reorder};
pub use widgets::segmented::Segmented;
pub use widgets::select::Select;
pub use widgets::slider::Slider;
pub use widgets::splitter::Splitter;
pub use widgets::states::{EmptyState, skeleton, skeleton_rows, spinner};
pub use widgets::table::{self, Column, Sort, Table, TableOutput};
pub use widgets::tabs::tabs;
pub use widgets::toast::{ToastKind, Toasts};
pub use widgets::tooltip::{popover, surface_frame, tooltip, tooltip_with_shortcut};
