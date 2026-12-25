//! Pictures on the chart, and the heat map: a texture of one texel a cell,
//! updated in place and drawn a region at a time.

use eframe::egui::epaint::Mesh;
use eframe::egui::{
    Color32, ColorImage, Context, Pos2, Rect, Shape, TextureHandle, TextureId, TextureOptions, Vec2,
    pos2,
};

use super::Canvas;

/// The whole of a texture, as `uv`.
const ALL: Rect = Rect {
    min: Pos2::ZERO,
    max: Pos2::new(1.0, 1.0),
};

impl Canvas {
    /// Draws the region `uv` (fractions of the texture) of `texture` into `r`,
    /// multiplied by `tint`: white draws it as it is.
    pub fn image(&mut self, texture: TextureId, r: Rect, uv: Rect, tint: Color32) {
        if self.shows(r) && r.is_positive() {
            self.add(Shape::image(texture, r, uv, tint));
        }
    }

    /// Draws the whole of `texture` into `r`, turned by `angle` radians
    /// clockwise about its middle.
    pub fn image_rotated(&mut self, texture: TextureId, r: Rect, angle: f32, tint: Color32) {
        if r.is_positive() && angle.is_finite() {
            let mut mesh = Mesh::with_texture(texture);
            mesh.add_rect_with_uv(r, ALL, tint);
            mesh.rotate(eframe::egui::emath::Rot2::from_angle(angle), r.center());
            self.add(Shape::mesh(mesh));
        }
    }
}

/// A picture of values, one texel a cell, which the chart stretches over its
/// times and prices. Cells stay sharp however far they are stretched.
///
/// A texture has a largest side (2048 on old hardware): a long history is
/// kept in several of these, side by side.
#[derive(Default)]
pub struct HeatMap {
    texture: Option<TextureHandle>,
}

impl HeatMap {
    /// Replaces the whole picture.
    pub fn set(&mut self, ctx: &Context, image: ColorImage) {
        match &mut self.texture {
            Some(t) => t.set(image, TextureOptions::NEAREST),
            None => {
                self.texture = Some(ctx.load_texture("heatmap", image, TextureOptions::NEAREST));
            }
        }
    }

    /// Replaces the cells from `x`, `y` on, as new columns come in. What does
    /// not fit is refused.
    pub fn set_region(&mut self, [x, y]: [usize; 2], image: ColorImage) -> bool {
        let Some(t) = &mut self.texture else {
            return false;
        };
        let [w, h] = t.resolution();
        let [iw, ih] = image.resolution();
        if x + iw > w || y + ih > h {
            return false;
        }
        t.set_partial([x, y], image, TextureOptions::NEAREST);
        true
    }

    /// Cells across and down.
    pub fn size(&self) -> [usize; 2] {
        self.texture.as_ref().map_or([0, 0], |t| t.resolution())
    }

    /// Draws the cells in `cells` (a rectangle in cell units) over `dst`,
    /// `opacity` of one. Cells outside the picture are left out, and `dst`
    /// narrowed with them.
    pub fn paint(&self, cv: &mut Canvas, cells: Rect, dst: Rect, opacity: f32) {
        let Some(t) = &self.texture else {
            return;
        };
        let size = Vec2::new(t.resolution()[0] as f32, t.resolution()[1] as f32);
        let seen = cells.intersect(Rect::from_min_size(Pos2::ZERO, size));
        if !seen.is_positive() || !cells.is_positive() {
            return;
        }
        let at = |p: Pos2| {
            pos2(
                dst.min.x + (p.x - cells.min.x) / cells.width() * dst.width(),
                dst.min.y + (p.y - cells.min.y) / cells.height() * dst.height(),
            )
        };
        let uv = Rect::from_min_max(
            pos2(seen.min.x / size.x, seen.min.y / size.y),
            pos2(seen.max.x / size.x, seen.max.y / size.y),
        );
        let alpha = (opacity.clamp(0.0, 1.0) * 255.0).round() as u8;
        cv.image(
            t.id(),
            Rect::from_min_max(at(seen.min), at(seen.max)),
            uv,
            Color32::from_white_alpha(alpha),
        );
    }
}

#[cfg(test)]
mod tests {
    use eframe::egui::epaint::ClippedShape;

    use super::super::testing::*;
    use super::*;

    fn meshes(shapes: &[ClippedShape]) -> Vec<&Mesh> {
        shapes
            .iter()
            .filter_map(|s| match &s.shape {
                Shape::Mesh(m) => Some(&**m),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn the_heat_map_draws_the_cells_that_exist() {
        let ctx = Context::default();
        let mut map = HeatMap::default();
        let shapes = frame(&ctx, 1.0, &mut |cv| {
            let image = ColorImage::filled([4, 2], Color32::RED);
            map.set(&ctx, image.clone());
            assert_eq!(map.size(), [4, 2]);
            assert!(map.set_region([2, 0], ColorImage::filled([2, 2], Color32::BLUE)));
            assert!(!map.set_region([3, 0], ColorImage::filled([2, 2], Color32::BLUE)));
            // Cells -2..6 over 80 points: only 0..4 exist.
            let cells = Rect::from_min_max(pos2(-2.0, 0.0), pos2(6.0, 2.0));
            let dst = Rect::from_min_max(pos2(100.0, 100.0), pos2(180.0, 140.0));
            map.paint(cv, cells, dst, 0.5);
            // And nothing for cells wholly outside it.
            map.paint(cv, cells.translate(Vec2::new(100.0, 0.0)), dst, 0.5);
        });
        let m = meshes(&shapes);
        assert_eq!(m.len(), 1);
        assert_ne!(m[0].texture_id, TextureId::default());
        assert_eq!(
            m[0].calc_bounds(),
            Rect::from_min_max(pos2(120.0, 100.0), pos2(160.0, 140.0))
        );
        assert_eq!(bounds_of_uv(m[0]), ALL);
        assert_eq!(m[0].vertices[0].color.a(), 128);
    }

    fn bounds_of_uv(mesh: &Mesh) -> Rect {
        let mut r = Rect::NOTHING;
        mesh.vertices.iter().for_each(|v| r.extend_with(v.uv));
        r
    }

    #[test]
    fn an_image_turns_about_its_middle() {
        let r = Rect::from_min_max(pos2(10.0, 10.0), pos2(50.0, 30.0));
        let shapes = shapes_of(1.0, |cv| {
            cv.image_rotated(
                TextureId::User(1),
                r,
                std::f32::consts::FRAC_PI_2,
                Color32::WHITE,
            );
        });
        let b = meshes(&shapes)[0].calc_bounds();
        assert!(b.center().distance(r.center()) < 1e-3);
        assert!((b.width() - 20.0).abs() < 1e-3 && (b.height() - 40.0).abs() < 1e-3);
    }
}
