//! The labels on a price axis and how they make room for one another.

use eframe::egui::{Color32, FontId, Rect, pos2, vec2};

use super::Canvas;

/// A tag's height, and so how far apart their middles stay.
pub const TAG_HEIGHT: f32 = 20.0;

/// A value's label on a price axis, its middle at `y`, in its line's colour.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AxisTag {
    pub y: f32,
    pub text: String,
    pub color: Color32,
}

/// A label on the price axis that stays where its price is, the last price's
/// or the highest's or lowest's in sight: it covers `top..bottom`, its price at
/// `at`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FixedLabel {
    pub top: f32,
    pub bottom: f32,
    pub at: f32,
}

/// Moves labels apart that would cover one another, keeping their order and
/// them between `top` and `bottom`, the middles of the first and last places a
/// label can take.
pub fn spread_tags(mut tags: Vec<AxisTag>, top: f32, bottom: f32) -> Vec<AxisTag> {
    tags.sort_by(|a, b| a.y.total_cmp(&b.y));
    for i in 0..tags.len() {
        tags[i].y = tags[i].y.max(top);
        if i > 0 {
            tags[i].y = tags[i].y.max(tags[i - 1].y + TAG_HEIGHT);
        }
    }
    // Pushed past the bottom: back up.
    let mut limit = bottom;
    for tag in tags.iter_mut().rev() {
        tag.y = tag.y.min(limit);
        limit = tag.y - TAG_HEIGHT;
    }
    tags
}

/// Spreads labels as [`spread_tags`] does, around the fixed labels: each goes
/// into the room above or below them, on the side its value is, and moves
/// apart from the others there. A label's middle stays between `top` and
/// `bottom`.
pub fn place_tags(
    tags: Vec<AxisTag>,
    fixed: &[FixedLabel],
    top: f32,
    bottom: f32,
) -> Vec<AxisTag> {
    const HALF: f32 = TAG_HEIGHT / 2.0;
    let mut fixed = fixed.to_vec();
    fixed.sort_by(|a, b| a.top.total_cmp(&b.top));
    let mut rooms: Vec<(f32, f32, Vec<AxisTag>)> = Vec::new();
    let mut at = top;
    for f in &fixed {
        if f.top - HALF >= at {
            rooms.push((at, f.top - HALF, Vec::new()));
        }
        at = at.max(f.bottom + HALF);
    }
    if at <= bottom {
        rooms.push((at, bottom, Vec::new()));
    }
    if rooms.is_empty() {
        return spread_tags(tags, top, bottom);
    }
    for t in tags {
        // The nearest rooms.
        let (mut above, mut below, mut inside) = (None, None, None);
        for (i, &(from, to, _)) in rooms.iter().enumerate() {
            if t.y >= from && t.y <= to {
                inside = Some(i);
            } else if to < t.y {
                above = Some(i);
            } else if from > t.y && below.is_none() {
                below = Some(i);
            }
        }
        // On a fixed label: to the side its value is on, else the other.
        let room = inside.or_else(|| {
            let mut on: Option<FixedLabel> = None;
            for &f in &fixed {
                if t.y >= f.top - HALF
                    && t.y <= f.bottom + HALF
                    && on.is_none_or(|on| (t.y - f.at).abs() < (t.y - on.at).abs())
                {
                    on = Some(f);
                }
            }
            let value = on.unwrap_or_default().at;
            if t.y >= value && below.is_some() || above.is_none() {
                below
            } else {
                above
            }
        });
        // Only a height that is no number finds no room.
        rooms[room.unwrap_or(0)].2.push(t);
    }
    rooms
        .into_iter()
        .flat_map(|(from, to, tags)| spread_tags(tags, from, to))
        .collect()
}

/// The stretches of the axis the tags take.
pub fn tag_spans(tags: &[AxisTag]) -> impl Iterator<Item = (f32, f32)> + '_ {
    tags.iter()
        .map(|t| (t.y - TAG_HEIGHT / 2.0, t.y + TAG_HEIGHT / 2.0))
}

/// Whether a grid label at `y` would run into one of the `taken` stretches.
pub fn covered(y: f32, taken: &[(f32, f32)]) -> bool {
    taken.iter().any(|&(from, to)| y + 8.0 > from && y - 8.0 < to)
}

impl Canvas {
    /// Draws the tags on an axis `width` wide whose left edge is `x`.
    pub fn draw_tags(&mut self, x: f32, width: f32, tags: &[AxisTag], font: &FontId) {
        for t in tags {
            let r = Rect::from_min_size(
                pos2(x, t.y - TAG_HEIGHT / 2.0),
                vec2(width, TAG_HEIGHT),
            );
            self.tag(r, t.y, &t.text, font, t.color);
        }
    }
}

#[cfg(test)]
mod tests {
    use eframe::egui::Shape;

    use super::super::testing::*;
    use super::*;

    fn tags(ys: &[f32]) -> Vec<AxisTag> {
        ys.iter()
            .map(|&y| AxisTag {
                y,
                ..Default::default()
            })
            .collect()
    }

    fn ys(tags: Vec<AxisTag>) -> Vec<f32> {
        tags.iter().map(|t| t.y).collect()
    }

    /// Go's TestSpreadTags.
    #[test]
    fn labels_that_would_cover_one_another_move_apart() {
        let got = spread_tags(tags(&[105.0, 100.0, 300.0, 108.0]), 10.0, 400.0);
        assert_eq!(ys(got), [100.0, 120.0, 140.0, 300.0]);
        let got = spread_tags(tags(&[395.0, 398.0, 400.0]), 10.0, 400.0);
        assert_eq!(ys(got), [360.0, 380.0, 400.0]);
        assert!(spread_tags(Vec::new(), 10.0, 400.0).is_empty());
    }

    /// Go's TestPlaceTags: the indicators' labels make way for the labels that
    /// stay put.
    #[test]
    fn labels_make_way_for_the_fixed_ones() {
        // With the countdown under the price.
        let last = FixedLabel {
            top: 190.0,
            bottom: 224.0,
            at: 200.0,
        };
        let fixed = |top, bottom, at| FixedLabel { top, bottom, at };
        let cases: [(&str, &[f32], Vec<FixedLabel>, &[f32]); 9] = [
            ("clear of it", &[100.0, 300.0], vec![last], &[100.0, 300.0]),
            ("under the price", &[210.0], vec![last], &[234.0]),
            ("over the price", &[195.0], vec![last], &[180.0]),
            ("two under", &[205.0, 201.0], vec![last], &[234.0, 254.0]),
            ("one each side", &[198.0, 202.0], vec![last], &[180.0, 234.0]),
            ("touching from above", &[175.0], vec![last], &[175.0]),
            (
                "at the bottom",
                &[365.0, 395.0],
                vec![fixed(380.0, 400.0, 390.0)],
                &[350.0, 370.0],
            ),
            (
                "squeezed",
                &[232.0],
                vec![last, fixed(236.0, 256.0, 246.0)],
                &[180.0],
            ),
            ("none fixed", &[105.0, 100.0], vec![], &[100.0, 120.0]),
        ];
        for (name, at, fixed, want) in cases {
            let got = ys(place_tags(tags(at), &fixed, 10.0, 390.0));
            assert_eq!(got, want, "{name}");
        }
    }

    #[test]
    fn grid_labels_give_way() {
        let taken: Vec<_> = tag_spans(&tags(&[100.0])).collect();
        assert_eq!(taken, [(90.0, 110.0)]);
        assert!(covered(83.0, &taken) && covered(117.0, &taken));
        assert!(!covered(82.0, &taken) && !covered(118.0, &taken));
    }

    #[test]
    fn a_tag_is_a_rounded_box_and_its_text() {
        let amber = Color32::from_rgb(0xf0, 0xb9, 0x0b);
        let shapes = shapes_of(1.0, |cv| {
            let tag = AxisTag {
                y: 100.0,
                text: "80855.36".into(),
                color: amber,
            };
            cv.draw_tags(900.0, 60.0, &[tag], &FontId::proportional(12.5));
        });
        let [Shape::Rect(r), Shape::Text(t)] = [&shapes[0].shape, &shapes[1].shape] else {
            panic!("{shapes:?}");
        };
        assert_eq!(r.rect, Rect::from_min_size(pos2(900.0, 90.0), vec2(60.0, 20.0)));
        assert_eq!(r.fill, amber);
        assert_eq!(t.pos.x, 908.0);
        assert_eq!(t.fallback_color, super::super::on_color(amber));
    }
}
