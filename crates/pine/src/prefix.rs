//! Whether the bars a machine ran on are still the ones given: bars can be
//! corrected in place. Their bits are compared, so signed zero and NaN
//! payload changes also invalidate a cached execution.
//!
//! Each machine keeps its own copy of its bars; Go's interning of immutable
//! chunks between machines on one chart is a memory saving only.

use crate::Bar;

pub(crate) fn bit_equal(a: f64, b: f64) -> bool {
    a.to_bits() == b.to_bits()
}

pub(crate) fn same_bars(a: &[Bar], b: &[Bar]) -> bool {
    a.len() == b.len()
        && a.iter().zip(b).all(|(a, b)| {
            a.t == b.t
                && bit_equal(a.o, b.o)
                && bit_equal(a.h, b.h)
                && bit_equal(a.l, b.l)
                && bit_equal(a.c, b.c)
                && bit_equal(a.v, b.v)
                && bit_equal(a.buy, b.buy)
        })
}
