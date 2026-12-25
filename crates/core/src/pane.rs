//! pane.go: the indicators' panes and the price axis's layout, what of it is
//! numbers. Owner: chart math.

use crate::{
    chart::{Axis, Prices},
    model::Model,
};

/// What the candles' pane keeps at least.
pub const MIN_MAIN_H: f32 = 120.0;
pub const MIN_PANE_H: f32 = 40.0;
/// Points either side of a line between panes that take the pointer.
pub const SEP_GRIP: f32 = 4.0;

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct PaneBox {
    pub idx: usize,
    pub y: f32,
    pub h: f32,
}

/// An indicator's pane's prices.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct PaneView {
    pub scale: Prices,
    pub shown: Prices,
    pub ax: Axis,
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct FixedLabel {
    pub top: f32,
    pub bottom: f32,
    pub at: f32,
}

impl Model {}
