//! measure.go: the ruler across the chart, its numbers. Owner: chart math.

use crate::{drawing::Point, model::Model};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum RulerState {
    #[default]
    Off,
    /// Its end follows the pointer.
    Follows,
    /// It stays, till the next click.
    Pinned,
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Ruler {
    pub state: RulerState,
    pub from: Point,
    pub to: Point,
}

impl Model {}
