//! stack.go: the drawings' and the candles' order. Owner: chart math.

use crate::model::Model;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StackMove {
    ToFront,
    Forward,
    Backward,
    ToBack,
}

pub const STACK_MOVES: [(StackMove, &str); 4] =
    [(StackMove::ToFront, "置于顶层"), (StackMove::Forward, "上移一层"), (StackMove::Backward, "下移一层"), (StackMove::ToBack, "置于底层")];
pub const CANDLES_ID: i64 = 0;

impl Model {}
