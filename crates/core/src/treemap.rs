//! treemap.go: the squarified layout of the market map. Owner: chart math.

use rb_market::Stock;

use crate::geom::Rect;

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct MktTile {
    pub r: Rect,
    pub i: usize,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct MktGroup {
    pub name: String,
    pub r: Rect,
    /// The name's strip, 0 when it has no room or is the only one.
    pub head: f32,
}

/// A sector's name over it.
pub const MKT_HEAD: f32 = 17.0;
/// Between sectors.
pub const MKT_SECTOR_GAP: f32 = 4.0;

/// Cuts `r` into one rectangle per weight, each its weight's share of the area
/// and as near square as keeping the order lets it (Bruls, Huizing and van
/// Wijk's squarified treemap). `weights` are largest first, above 0.
pub fn squarify(weights: &[f64], mut r: Rect) -> Vec<Rect> {
    let mut out = vec![Rect::default(); weights.len()];
    let total: f64 = weights.iter().sum();
    if total <= 0.0 || r.w <= 0.0 || r.h <= 0.0 {
        return out;
    }
    let scale = f64::from(r.w) * f64::from(r.h) / total;
    // The most elongated of a row's rectangles, laid along `side`.
    let worst = |row: &[f64], side: f64| {
        let s: f64 = row.iter().sum::<f64>() * scale;
        let hi = row.iter().copied().fold(row[0], f64::max) * scale;
        let lo = row.iter().copied().fold(row[0], f64::min) * scale;
        let side = side * side;
        (side * hi / (s * s)).max(s * s / (side * lo))
    };
    let mut i = 0;
    while i < weights.len() {
        let side = f64::from(r.w.min(r.h));
        let mut j = i + 1;
        let mut best = worst(&weights[i..j], side);
        while j < weights.len() {
            let w = worst(&weights[i..=j], side);
            if w > best {
                break;
            }
            best = w;
            j += 1;
        }
        let area: f64 = weights[i..j].iter().map(|w| w * scale).sum();
        if r.w >= r.h {
            // a column down the left
            let cw = r.w.min((area / f64::from(r.h)) as f32);
            let mut y = r.y;
            for k in i..j {
                let h = if k == j - 1 { r.y + r.h - y } else { (weights[k] * scale / f64::from(cw)) as f32 };
                out[k] = Rect { x: r.x, y, w: cw, h };
                y += h;
            }
            (r.x, r.w) = (r.x + cw, r.w - cw);
        } else {
            // a row along the top
            let rh = r.h.min((area / f64::from(r.w)) as f32);
            let mut x = r.x;
            for k in i..j {
                let w = if k == j - 1 { r.x + r.w - x } else { (weights[k] * scale / f64::from(rh)) as f32 };
                out[k] = Rect { x, y: r.y, w, h: rh };
                x += w;
            }
            (r.y, r.h) = (r.y + rh, r.h - rh);
        }
        i = j;
    }
    out
}

/// Lays `rows` out in `r`: the sectors by their weight, then each sector's
/// stocks by theirs. Stocks weighing nothing are left off.
pub fn layout_market_map(rows: &[Stock], weight: impl Fn(&Stock) -> f64, r: Rect) -> (Vec<MktGroup>, Vec<MktTile>) {
    let mut groups: Vec<(&str, f64, Vec<usize>)> = Vec::new();
    for (i, s) in rows.iter().enumerate() {
        let w = weight(s);
        if !(w > 0.0) {
            continue;
        }
        let at = groups.iter().position(|g| g.0 == s.sector).unwrap_or_else(|| {
            groups.push((&s.sector, 0.0, Vec::new()));
            groups.len() - 1
        });
        groups[at].1 += w;
        groups[at].2.push(i);
    }
    groups.sort_by(|x, y| y.1.total_cmp(&x.1));
    for g in &mut groups {
        g.2.sort_by(|&x, &y| weight(&rows[y]).total_cmp(&weight(&rows[x])));
    }
    let weights: Vec<f64> = groups.iter().map(|g| g.1).collect();
    let (mut out_g, mut tiles) = (Vec::new(), Vec::new());
    let apart = groups.len() > 1;
    for (mut gr, g) in squarify(&weights, r).into_iter().zip(&groups) {
        if apart {
            // the sectors apart, as TradingView keeps them
            gr = Rect { x: gr.x + MKT_SECTOR_GAP / 2.0, y: gr.y + MKT_SECTOR_GAP / 2.0, w: (gr.w - MKT_SECTOR_GAP).max(0.0), h: (gr.h - MKT_SECTOR_GAP).max(0.0) };
        }
        let mut mg = MktGroup { name: g.0.to_string(), r: gr, head: 0.0 };
        let mut inner = gr;
        if apart && gr.h >= 3.0 * MKT_HEAD && gr.w >= 48.0 {
            mg.head = MKT_HEAD;
            (inner.y, inner.h) = (inner.y + MKT_HEAD, inner.h - MKT_HEAD);
        }
        out_g.push(mg);
        let ws: Vec<f64> = g.2.iter().map(|&i| weight(&rows[i])).collect();
        tiles.extend(squarify(&ws, inner).into_iter().zip(&g.2).map(|(r, &i)| MktTile { r, i }));
    }
    (out_g, tiles)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn squarify_fills_the_rect_by_weight() {
        let r = Rect { x: 0.0, y: 0.0, w: 600.0, h: 400.0 };
        let weights = [6.0, 6.0, 4.0, 3.0, 2.0, 2.0, 1.0];
        let out = squarify(&weights, r);
        for (w, o) in weights.iter().zip(&out) {
            let area = f64::from(o.w * o.h);
            assert!((area - w * 10_000.0).abs() < 10.0, "{o:?}");
            assert!(o.x >= 0.0 && o.y >= 0.0 && o.x + o.w <= 600.01 && o.y + o.h <= 400.01, "{o:?}");
        }
        assert_eq!(out[0], Rect { x: 0.0, y: 0.0, w: 300.0, h: 200.0 });
    }

    #[test]
    fn sectors_get_heads_and_weightless_stocks_are_left_off() {
        let s = |sector: &str, cap: f64| Stock { sector: sector.into(), cap, ..Default::default() };
        let rows = [s("a", 3.0), s("b", 1.0), s("a", 0.0)];
        let (groups, tiles) = layout_market_map(&rows, |s| s.cap, Rect { x: 0.0, y: 0.0, w: 400.0, h: 300.0 });
        assert_eq!((groups.len(), tiles.len()), (2, 2));
        assert_eq!(groups[0].name, "a");
        assert_eq!(groups[0].head, MKT_HEAD);
    }
}
