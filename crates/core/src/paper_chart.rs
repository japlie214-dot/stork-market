//! paper_chart.go: the paper positions' tags on the chart, their numbers.
//! Owner: replay and paper.

use crate::{geom::Rect, model::Model};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum PaperPart {
    #[default]
    None,
    /// The position's ×.
    Close,
    /// Its SL handle or stop-loss tag, dragged.
    Sl,
    /// Its TP handle or take-profit tag, dragged.
    Tp,
    /// The × on its stop-loss tag.
    ClearSl,
    ClearTp,
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct PaperHit {
    pub r: Rect,
    pub id: i64,
    pub part: PaperPart,
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct PaperGrab {
    pub id: i64,
    pub part: PaperPart,
    pub price: f64,
}

pub const TAG_H: f32 = 22.0;
pub const TAG_PAD: f32 = 7.0;
pub const TAG_RIGHT: f32 = 32.0;

impl Model {}
