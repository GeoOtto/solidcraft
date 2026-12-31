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

/// What a fixture's drawing is made of (George, 2026-12-26, on the drawing: "I like the new fixture
/// pics too").
#[derive(Clone, Copy)]
enum Of {
    Steel,
    Dark,
    Blue,
    Hole,
}

/// A block between two corners, x to the lower right, y to the lower left, z up, and its color.
type Block = ([f32; 3], [f32; 3], Of);

/// Draws blocks seen from a corner, each over the ones before it, as large as fits `at`.
fn blocks(p: &Painter, at: Rect, list: &[Block]) {
    let t = Tokens::get();
    let flat = |[x, y, z]: [f32; 3]| vec2((x - y) * 0.866, (x + y) * 0.5 - z);
    let mut around = Rect::NOTHING;
    for (a, b, _) in list {
        for corner in [*a, *b, [a[0], b[1], a[2]], [b[0], a[1], a[2]], [a[0], a[1], b[2]], [b[0], b[1], a[2]]] {
            around.extend_with(flat(corner).to_pos2());
        }
    }
    // A picture button's square is narrower than these: they run a little past its sides.
    let scale = (at.width() * 1.25 / around.width()).min(at.height() / around.height());
    let edge = Stroke::new(0.7, t.figure_black.gamma_multiply(0.75));
    for (a, b, of) in list {
        let own = match of {
            Of::Steel => t.figure_white.lerp_to_gamma(t.figure_black, 0.28),
            Of::Dark => t.figure_white.lerp_to_gamma(t.figure_black, 0.55),
            Of::Blue => t.form_primary,
            Of::Hole => t.figure_white.lerp_to_gamma(t.figure_black, 0.8),
        }
        .to_opaque();
        let shades = [own.lerp_to_gamma(t.figure_white, 0.3), own.lerp_to_gamma(t.figure_black, 0.15), own.lerp_to_gamma(t.figure_black, 0.38)];
        let ([x0, y0, z0], [x1, y1, z1]) = (*a, *b);
        let top = [[x0, y0, z1], [x1, y0, z1], [x1, y1, z1], [x0, y1, z1]];
        let left = [[x0, y1, z0], [x1, y1, z0], [x1, y1, z1], [x0, y1, z1]];
        let right = [[x1, y0, z0], [x1, y1, z0], [x1, y1, z1], [x1, y0, z1]];
        let face = |points: [[f32; 3]; 4], fill: Color32, line: Stroke| {
            let points = points.map(|q| at.center() + (flat(q) - around.center().to_vec2()) * scale).to_vec();
            p.add(Shape::convex_polygon(points, fill, line));
        };
        if matches!(of, Of::Hole) {
            face(top, own, Stroke::NONE);
            continue;
        }
        for (points, fill) in [top, left, right].into_iter().zip(shades) {
            face(points, fill, edge);
        }
    }
}

/// A two-jaw vise with its bed's corner at `at`.
fn vise_blocks([x, y, z]: [f32; 3], long: f32, wide: f32, high: f32) -> [Block; 5] {
    let up = z + high;
    let jaw = |from: f32, to: f32, tall: f32, of| ([x + long * from, y, up], [x + long * to, y + wide, up + tall], of);
    [
        ([x, y, z], [x + long, y + wide, up], Of::Blue),
        jaw(0.12, 0.34, 2.4, Of::Steel),
        jaw(0.34, 0.39, 2.8, Of::Dark),
        jaw(0.61, 0.66, 2.8, Of::Dark),
        jaw(0.66, 0.88, 2.4, Of::Steel),
    ]
}

/// Holes in the top of a plate `high` up, `half` to each side of their middles.
fn hole_blocks<'a>(along: &'a [f32], across: &'a [f32], high: f32, half: f32) -> impl Iterator<Item = Block> + 'a {
    along.iter().flat_map(move |x| across.iter().map(move |y| ([x - half, y - half, high], [x + half, y + half, high], Of::Hole)))
}

pub(crate) fn vise(p: &Painter, at: Rect) {
    blocks(p, at, &vise_blocks([0.0; 3], 15.0, 6.0, 3.0));
}

/// A riser with the holes things stand on.
pub(crate) fn riser(p: &Painter, at: Rect) {
    let mut list = vec![([0.0; 3], [18.0, 9.0, 5.0], Of::Steel)];
    list.extend(hole_blocks(&[3.0, 7.0, 11.0, 15.0], &[2.5, 6.5], 5.0, 0.5));
    blocks(p, at, &list);
}

/// A strap over a post on its foot.
pub(crate) fn clamp(p: &Painter, at: Rect) {
    let list =
        [([0.0, 0.0, 0.0], [6.0, 3.0, 1.0], Of::Dark), ([1.0, 0.6, 1.0], [2.4, 2.4, 3.4], Of::Steel), ([0.0, 0.4, 3.4], [6.0, 2.6, 4.4], Of::Blue)];
    blocks(p, at, &list);
}

pub(crate) fn new_plate(p: &Painter, at: Rect) {
    let mut list = vec![([0.0; 3], [18.0, 10.0, 1.2], Of::Steel)];
    list.extend(hole_blocks(&[2.0, 5.5, 9.0, 12.5, 16.0], &[2.0, 5.0, 8.0], 1.2, 0.45));
    blocks(p, at, &list);
    let pen = Pen::new(p, at);
    let plus = Stroke::new(2.0, pen.t.form_success);
    pen.p.line_segment([pen.at(48.0, 0.0), pen.at(48.0, 12.0)], plus);
    pen.p.line_segment([pen.at(42.0, 6.0), pen.at(54.0, 6.0)], plus);
}

/// A mill on its base: the table, and the head hanging from the column behind it.
fn mill_blocks(on_table: &[Block]) -> Vec<Block> {
    let mut list = vec![
        ([0.0, 0.0, 0.0], [16.0, 9.0, 2.2], Of::Dark),
        ([1.2, 2.0, 2.2], [14.8, 8.0, 3.2], Of::Steel),
        ([5.1, 0.0, 2.2], [10.9, 2.2, 12.0], Of::Steel),
    ];
    list.extend_from_slice(on_table);
    list.extend([([5.4, 2.2, 7.6], [10.6, 5.4, 11.6], Of::Steel), ([7.0, 3.2, 5.8], [9.0, 4.8, 7.6], Of::Dark)]);
    list
}

pub(crate) fn mill(p: &Painter, at: Rect) {
    blocks(p, at, &mill_blocks(&[]));
}

/// The same with a table that turns, between its two bearings.
pub(crate) fn mill_that_turns(p: &Painter, at: Rect) {
    let turns =
        [([1.0, 3.0, 2.2], [2.6, 7.5, 5.2], Of::Dark), ([2.6, 3.6, 3.4], [13.4, 7.0, 4.4], Of::Blue), ([13.4, 3.0, 2.2], [15.0, 7.5, 5.2], Of::Dark)];
    blocks(p, at, &mill_blocks(&turns));
}

/// Two vises on one riser, kept as one fixture.
pub(crate) fn saved(p: &Painter, at: Rect) {
    let mut list = vec![([0.0; 3], [20.0, 8.0, 4.0], Of::Steel)];
    for x in [1.0, 11.0] {
        list.extend(vise_blocks([x, 1.0, 4.0], 8.0, 6.0, 2.2));
    }
    blocks(p, at, &list);
}

pub(crate) fn jaws_plain(p: &Painter, at: Rect) {
    let pen = Pen::new(p, at);
    pen.slab((5.0, 16.0), (6.0, 34.0), pen.metal(1));
    pen.slab((38.0, 49.0), (6.0, 34.0), pen.metal(1));
    pen.slab((16.0, 38.0), (8.0, 26.0), pen.stock());
}

/// The stock picks: a spark on what the jaws hold.
pub(crate) fn jaws_auto(p: &Painter, at: Rect) {
    jaws_plain(p, at);
    let pen = Pen::new(p, at);
    let (x, y) = (27.0, 17.0);
    for (wide, tall) in [(7.5, 2.0), (2.0, 7.5)] {
        pen.face(&[(x - wide, y), (x, y - tall), (x + wide, y), (x, y + tall)], pen.t.form_primary);
    }
}

/// Square stock down in a step whose edge leans over it.
pub(crate) fn jaws_gripper(p: &Painter, at: Rect) {
    let pen = Pen::new(p, at);
    pen.slab((5.0, 20.0), (14.0, 34.0), pen.metal(1));
    pen.slab((34.0, 49.0), (14.0, 34.0), pen.metal(1));
    pen.face(&[(5.0, 8.0), (15.0, 8.0), (11.0, 14.0), (5.0, 14.0)], pen.metal(1));
    pen.face(&[(49.0, 8.0), (39.0, 8.0), (43.0, 14.0), (49.0, 14.0)], pen.metal(1));
    pen.slab((15.0, 39.0), (2.0, 14.0), pen.stock());
}

/// The part in a pocket of its own shape.
pub(crate) fn jaws_soft(p: &Painter, at: Rect) {
    let pen = Pen::new(p, at);
    for (out, inner, step) in [(5.0, 22.0, 14.0), (49.0, 32.0, 40.0)] {
        let (a, b) = if out < inner { (out, inner) } else { (inner, out) };
        pen.slab((a, b), (17.0, 34.0), pen.metal(0));
        let (a, b) = if out < step { (out, step) } else { (step, out) };
        pen.slab((a, b), (6.0, 17.0), pen.metal(0));
    }
    pen.slab((14.0, 40.0), (3.0, 17.0), pen.t.form_primary);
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
