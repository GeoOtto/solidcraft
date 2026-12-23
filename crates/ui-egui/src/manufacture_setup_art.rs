//! The setup form's own small pictures: the stock's shapes, the fixture's pieces and the kinds of
//! jaws. Drawn from the theme's colors for [`crate::manufacture_page::Art::Drawn`] picture buttons, in one box 54
//! across and 38 down. Our own drawings (George, 2026-12-23: "Yes, build it like this").

use egui::{Color32, Painter, Pos2, Rect, Shape, Stroke, vec2};
use solidcraft_theme::Tokens;

/// The box the pictures are drawn in.
const WIDE: f32 = 54.0;
const TALL: f32 = 38.0;

struct Pen<'a> {
    p: &'a Painter,
    t: Tokens,
    origin: Pos2,
    scale: f32,
    /// What the solid faces are tinted with: metal, or the stock's own color.
    solid: Color32,
}

impl<'a> Pen<'a> {
    fn new(p: &'a Painter, at: Rect) -> Self {
        // A picture button's square is narrower than these: they run a little past its sides.
        let scale = (at.width() * 1.3 / WIDE).min(at.height() / TALL);
        let origin = at.center() - vec2(WIDE, TALL) * scale / 2.0;
        let t = Tokens::get();
        let solid = t.form_dim;
        Self { p, t, origin, scale, solid }
    }

    /// For a picture of the stock itself: in the color the view draws it in.
    fn of_stock(p: &'a Painter, at: Rect) -> Self {
        Self { solid: crate::manufacture_setup_figure::stock_color(p.ctx()), ..Self::new(p, at) }
    }

    fn at(&self, x: f32, y: f32) -> Pos2 {
        self.origin + vec2(x, y) * self.scale
    }

    fn edge(&self) -> Stroke {
        Stroke::new(1.0, self.t.form_ink)
    }

    /// Metal: 0 the light top, 1 the front, 2 the shaded side.
    fn metal(&self, shade: usize) -> Color32 {
        self.solid.gamma_multiply(match shade {
            0 => 0.75,
            1 => 0.5,
            _ => 0.3,
        })
    }

    /// The stock where the picture is of something else.
    fn stock(&self) -> Color32 {
        crate::manufacture_setup_figure::stock_color(self.p.ctx()).gamma_multiply(0.8)
    }

    /// A filled outline, which must not turn inwards anywhere.
    fn face(&self, points: &[(f32, f32)], fill: Color32) {
        let points = points.iter().map(|(x, y)| self.at(*x, *y)).collect();
        self.p.add(Shape::convex_polygon(points, fill, self.edge()));
    }

    /// An upright block between two corners.
    fn slab(&self, x: (f32, f32), y: (f32, f32), fill: Color32) {
        self.face(&[(x.0, y.0), (x.1, y.0), (x.1, y.1), (x.0, y.1)], fill);
    }

    /// A block seen from a corner: its near bottom corner at `(27, low)`, `half` to each side.
    fn plate(&self, low: f32, half: f32, tall: f32) {
        let (mid, q, top) = (27.0, half / 2.0, low - tall);
        self.face(&[(mid, top), (mid - half, top - q), (mid, top - 2.0 * q), (mid + half, top - q)], self.metal(0));
        self.face(&[(mid, low), (mid, top), (mid - half, top - q), (mid - half, low - q)], self.metal(1));
        self.face(&[(mid, low), (mid, top), (mid + half, top - q), (mid + half, low - q)], self.metal(2));
    }

    fn oval(&self, x: f32, y: f32, rx: f32, ry: f32, fill: Color32) {
        self.p.add(egui::epaint::EllipseShape { center: self.at(x, y), radius: vec2(rx, ry) * self.scale, fill, stroke: self.edge(), angle: 0.0 });
    }

    /// A round bar standing up.
    fn bar(&self) {
        let (left, right, top, low) = (11.0, 43.0, 10.0, 28.0);
        let mut side = vec![(left, top), (left, low)];
        for k in 1..12 {
            let at = egui::Vec2::angled(std::f32::consts::PI * k as f32 / 12.0);
            side.push((27.0 - 16.0 * at.x, low + 7.0 * at.y));
        }
        side.extend([(right, low), (right, top)]);
        self.face(&side, self.metal(1));
        self.oval(27.0, top, 16.0, 7.0, self.metal(0));
    }
}

pub(crate) fn block(p: &Painter, at: Rect) {
    let pen = Pen::of_stock(p, at);
    pen.plate(36.0, 20.0, 14.0);
}

pub(crate) fn round(p: &Painter, at: Rect) {
    Pen::of_stock(p, at).bar();
}

pub(crate) fn tube(p: &Painter, at: Rect) {
    let pen = Pen::of_stock(p, at);
    pen.bar();
    pen.oval(27.0, 10.0, 8.0, 3.4, pen.t.panel);
}

/// A blank on its dovetail tenon.
pub(crate) fn dovetail(p: &Painter, at: Rect) {
    let pen = Pen::of_stock(p, at);
    pen.slab((7.0, 47.0), (5.0, 23.0), pen.metal(1));
    pen.face(&[(20.0, 23.0), (34.0, 23.0), (39.0, 34.0), (15.0, 34.0)], pen.stock());
}

/// What an earlier setup left: a block with its top corners cut away.
pub(crate) fn left_over(p: &Painter, at: Rect) {
    let pen = Pen::of_stock(p, at);
    let points: Vec<Pos2> = [(7.0, 33.0), (7.0, 16.0), (16.0, 16.0), (16.0, 6.0), (38.0, 6.0), (38.0, 16.0), (47.0, 16.0), (47.0, 33.0)]
        .map(|(x, y)| pen.at(x, y))
        .to_vec();
    let fill = pen.metal(1);
    pen.p.rect_filled(Rect::from_two_pos(pen.at(7.0, 16.0), pen.at(47.0, 33.0)), 0.0, fill);
    pen.p.rect_filled(Rect::from_two_pos(pen.at(16.0, 6.0), pen.at(38.0, 16.0)), 0.0, fill);
    pen.p.add(Shape::closed_line(points, pen.edge()));
    let gone = Stroke::new(1.0, pen.t.form_dim);
    for corner in [[(7.0, 16.0), (7.0, 6.0), (16.0, 6.0)], [(38.0, 6.0), (47.0, 6.0), (47.0, 16.0)]] {
        pen.p.extend(Shape::dashed_line(&corner.map(|(x, y)| pen.at(x, y)), gone, 2.5, 2.0));
    }
}

/// Anything else: three dots.
pub(crate) fn other(p: &Painter, at: Rect) {
    let pen = Pen::of_stock(p, at);
    for x in [16.0, 27.0, 38.0] {
        pen.p.circle_filled(pen.at(x, 19.0), 3.0 * pen.scale, pen.t.form_dim);
    }
}

pub(crate) fn vise(p: &Painter, at: Rect) {
    let pen = Pen::new(p, at);
    pen.slab((4.0, 50.0), (27.0, 35.0), pen.metal(2));
    pen.slab((7.0, 16.0), (11.0, 27.0), pen.metal(1));
    pen.slab((37.0, 46.0), (11.0, 27.0), pen.metal(1));
    pen.slab((16.0, 37.0), (7.0, 19.0), pen.stock());
}

/// A plate with the holes things stand on.
pub(crate) fn riser(p: &Painter, at: Rect) {
    let pen = Pen::new(p, at);
    pen.plate(37.0, 24.0, 9.0);
    for (x, y) in [(17.0, 16.0), (27.0, 11.0), (27.0, 21.0), (37.0, 16.0)] {
        pen.oval(x, y, 3.0, 1.5, pen.t.panel);
    }
}

pub(crate) fn clamp(p: &Painter, at: Rect) {
    let pen = Pen::new(p, at);
    pen.slab((3.0, 51.0), (31.0, 36.0), pen.metal(2));
    pen.slab((29.0, 47.0), (19.0, 31.0), pen.stock());
    pen.face(&[(7.0, 12.0), (36.0, 12.0), (40.0, 19.0), (7.0, 19.0)], pen.metal(1));
    pen.slab((7.0, 13.0), (19.0, 31.0), pen.metal(1));
    pen.slab((20.0, 25.0), (4.0, 31.0), pen.metal(0));
}

pub(crate) fn new_plate(p: &Painter, at: Rect) {
    let pen = Pen::new(p, at);
    pen.plate(35.0, 24.0, 5.0);
    let plus = Stroke::new(2.0, pen.t.form_success);
    pen.p.line_segment([pen.at(46.0, 1.0), pen.at(46.0, 13.0)], plus);
    pen.p.line_segment([pen.at(40.0, 7.0), pen.at(52.0, 7.0)], plus);
}

/// Two vises on one plate, kept as one fixture.
pub(crate) fn saved(p: &Painter, at: Rect) {
    let pen = Pen::new(p, at);
    pen.slab((4.0, 50.0), (29.0, 36.0), pen.metal(2));
    for x in [7.0, 30.0] {
        pen.slab((x, x + 5.0), (15.0, 29.0), pen.metal(1));
        pen.slab((x + 12.0, x + 17.0), (15.0, 29.0), pen.metal(1));
        pen.slab((x + 5.0, x + 12.0), (11.0, 21.0), pen.stock());
    }
}

pub(crate) fn jaws_plain(p: &Painter, at: Rect) {
    let pen = Pen::new(p, at);
    pen.slab((5.0, 16.0), (6.0, 34.0), pen.metal(1));
    pen.slab((38.0, 49.0), (6.0, 34.0), pen.metal(1));
    pen.slab((16.0, 38.0), (8.0, 26.0), pen.stock());
}

/// Teeth biting low on square stock.
pub(crate) fn jaws_gripper(p: &Painter, at: Rect) {
    let pen = Pen::new(p, at);
    pen.slab((5.0, 16.0), (12.0, 34.0), pen.metal(1));
    pen.slab((38.0, 49.0), (12.0, 34.0), pen.metal(1));
    pen.slab((16.0, 38.0), (4.0, 18.0), pen.stock());
    pen.face(&[(16.0, 12.0), (20.0, 14.5), (16.0, 17.0)], pen.metal(0));
    pen.face(&[(38.0, 12.0), (34.0, 14.5), (38.0, 17.0)], pen.metal(0));
}

pub(crate) fn jaws_dovetail(p: &Painter, at: Rect) {
    let pen = Pen::new(p, at);
    pen.slab((12.0, 42.0), (3.0, 15.0), pen.stock());
    pen.face(&[(21.0, 15.0), (33.0, 15.0), (37.0, 25.0), (17.0, 25.0)], pen.stock());
    pen.face(&[(5.0, 15.0), (21.0, 15.0), (17.0, 25.0), (5.0, 25.0)], pen.metal(1));
    pen.face(&[(49.0, 15.0), (33.0, 15.0), (37.0, 25.0), (49.0, 25.0)], pen.metal(1));
    pen.slab((5.0, 17.0), (25.0, 34.0), pen.metal(1));
    pen.slab((37.0, 49.0), (25.0, 34.0), pen.metal(1));
}
