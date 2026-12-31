//! The pictures in the Manufacture hovers: what a setting does, drawn (George, 2026-12-30:
//! "More pictures, more better in my mind"). Two side by side where a small and a big value
//! differ, or off and on. Our own drawings, not to scale.
//!
//! Colors mean the same in every one: yellow is stock, blue-gray the part, blue the tool, purple
//! a vise or clamp, orange what the setting changes, white the tool's path.

use egui::{Align2, Color32, CornerRadius, FontId, Painter, Pos2, Rect, Shape, Stroke, StrokeKind, pos2, vec2};
use solidcraft_theme::Tokens;

/// One side of a two-sided picture, in points; the pictures are drawn on a square this size.
pub(crate) const HALF: f32 = 138.0;
/// Between the two sides.
const GAP: f32 = 4.0;
/// A picture's width: two sides and the gap.
pub(crate) const WIDTH: f32 = 2.0 * HALF + GAP;

type Draw = fn(&Pen<'_>);

/// A picture: one wide drawing, or two sides with a label under each.
#[derive(Clone, Copy)]
pub(crate) enum Picture {
    One(Draw),
    Two([(&'static str, Draw); 2]),
    Three([(&'static str, Draw); 3]),
}

/// What the colors stand for, from the theme.
pub(crate) struct Ink {
    pub(crate) ground: Color32,
    pub(crate) part: Color32,
    pub(crate) part_edge: Color32,
    pub(crate) part_deep: Color32,
    pub(crate) stock: Color32,
    pub(crate) stock_edge: Color32,
    pub(crate) tool: Color32,
    pub(crate) tool_light: Color32,
    pub(crate) tool_dark: Color32,
    pub(crate) shank: Color32,
    pub(crate) shank_dark: Color32,
    pub(crate) holder: Color32,
    pub(crate) vise: Color32,
    pub(crate) vise_edge: Color32,
    pub(crate) mark: Color32,
    pub(crate) bad: Color32,
    pub(crate) good: Color32,
    pub(crate) path: Color32,
    pub(crate) on_light: Color32,
}

impl Ink {
    fn of(t: &Tokens) -> Self {
        let (white, black) = (t.figure_white, t.figure_black);
        let [ground, part, tool, shank, holder, vise, mark, good] = t.hover_picture;
        Self {
            ground,
            part,
            part_edge: part.lerp_to_gamma(white, 0.45),
            part_deep: part.lerp_to_gamma(black, 0.42),
            stock: t.cam_stock,
            stock_edge: t.cam_stock.lerp_to_gamma(black, 0.35),
            tool,
            tool_light: tool.lerp_to_gamma(white, 0.5),
            tool_dark: tool.lerp_to_gamma(black, 0.55),
            shank,
            shank_dark: shank.lerp_to_gamma(black, 0.35),
            holder,
            vise,
            vise_edge: vise.lerp_to_gamma(white, 0.55),
            mark,
            bad: t.error,
            good,
            path: white,
            on_light: part.lerp_to_gamma(black, 0.8),
        }
    }
}

/// Draws on one side of a picture, in its own points from its top left corner.
pub(crate) struct Pen<'a> {
    p: Painter,
    at: Pos2,
    scale: f32,
    pub(crate) c: &'a Ink,
}

/// A flat end mill, a ball end, or a drill.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum End {
    Flat,
    Ball,
    Drill,
    /// A pointed chamfer mill.
    Point,
}

impl Pen<'_> {
    pub(crate) fn pt(&self, x: f32, y: f32) -> Pos2 {
        self.at + vec2(x, y) * self.scale
    }

    pub(crate) fn stroke(&self, w: f32, c: Color32) -> Stroke {
        Stroke::new(w * self.scale, c)
    }

    pub(crate) fn rect(&self, x: f32, y: f32, w: f32, h: f32, fill: Color32) {
        self.p.rect_filled(Rect::from_two_pos(self.pt(x, y), self.pt(x + w, y + h)), 0.0, fill);
    }

    pub(crate) fn block(&self, x: f32, y: f32, w: f32, h: f32, fill: Color32, edge: Color32) {
        let r = Rect::from_two_pos(self.pt(x, y), self.pt(x + w, y + h));
        self.p.rect(r, 0.0, fill, self.stroke(1.3, edge), StrokeKind::Middle);
    }

    /// A filled shape with no corner turning in: egui fills others wrong.
    pub(crate) fn convex(&self, pts: &[(f32, f32)], fill: Color32, edge: Option<Color32>) {
        let stroke = edge.map_or(Stroke::NONE, |e| self.stroke(1.3, e));
        self.p.add(Shape::convex_polygon(pts.iter().map(|&(x, y)| self.pt(x, y)).collect(), fill, stroke));
    }

    /// The band between two lines of the same count of points.
    pub(crate) fn band(&self, a: &[(f32, f32)], b: &[(f32, f32)], fill: Color32) {
        let mut mesh = egui::Mesh::default();
        for (k, (&(ax, ay), &(bx, by))) in a.iter().zip(b).enumerate() {
            mesh.colored_vertex(self.pt(ax, ay), fill);
            mesh.colored_vertex(self.pt(bx, by), fill);
            if k > 0 {
                let i = k as u32 * 2;
                mesh.add_triangle(i - 2, i - 1, i);
                mesh.add_triangle(i - 1, i, i + 1);
            }
        }
        self.p.add(Shape::mesh(mesh));
    }

    /// The same drawing made to fit one of three sides.
    pub(crate) fn narrow(&self) -> Self {
        Self { p: self.p.clone(), at: self.pt(0.0, 24.0), scale: self.scale * 0.655, c: self.c }
    }

    /// The same drawing, in the middle of a wide picture.
    pub(crate) fn middle(&self) -> Self {
        Self { p: self.p.clone(), at: self.pt((WIDTH - HALF) / 2.0, 0.0), scale: self.scale, c: self.c }
    }

    pub(crate) fn line(&self, pts: &[(f32, f32)], w: f32, c: Color32) {
        self.p.add(Shape::line(pts.iter().map(|&(x, y)| self.pt(x, y)).collect(), self.stroke(w, c)));
    }

    pub(crate) fn dashed(&self, a: (f32, f32), b: (f32, f32), c: Color32) {
        let pts = [self.pt(a.0, a.1), self.pt(b.0, b.1)];
        self.p.extend(Shape::dashed_line(&pts, self.stroke(1.5, c), 5.0 * self.scale, 3.5 * self.scale));
    }

    pub(crate) fn disc(&self, x: f32, y: f32, r: f32, fill: Color32, edge: Option<(f32, Color32)>) {
        let stroke = edge.map_or(Stroke::NONE, |(w, c)| self.stroke(w, c));
        self.p.circle(self.pt(x, y), r * self.scale, fill, stroke);
    }

    pub(crate) fn word(&self, x: f32, y: f32, text: &str, c: Color32) {
        self.p.text(self.pt(x, y), Align2::CENTER_CENTER, text, FontId::proportional(12.0 * self.scale), c);
    }

    /// The points of a round arc, from angle `a` to `b` in degrees, clockwise from +X as drawn.
    pub(crate) fn arc(x: f32, y: f32, r: f32, a: f32, b: f32) -> Vec<(f32, f32)> {
        let n = (((b - a).abs() / 6.0) as usize).max(8);
        (0..=n)
            .map(|k| {
                let t = (a + (b - a) * k as f32 / n as f32).to_radians();
                (x + r * t.cos(), y + r * t.sin())
            })
            .collect()
    }

    pub(crate) fn head(&self, tip: (f32, f32), from: (f32, f32), c: Color32) {
        let d = vec2(tip.0 - from.0, tip.1 - from.1).normalized();
        let n = d.rot90();
        let at = |k: f32, s: f32| (tip.0 - d.x * k + n.x * s, tip.1 - d.y * k + n.y * s);
        self.convex(&[tip, at(7.0, 3.6), at(7.0, -3.6)], c, None);
    }

    /// An arrow from `a` to `b`, with a head at `b`.
    pub(crate) fn arrow(&self, a: (f32, f32), b: (f32, f32), c: Color32) {
        let d = vec2(b.0 - a.0, b.1 - a.1);
        let end = b.0 - d.normalized().x * 6.0;
        let low = b.1 - d.normalized().y * 6.0;
        self.line(&[a, (end, low)], 2.3, c);
        self.head(b, a, c);
    }

    /// The size between `a` and `b`: heads inside it, or pointing in from outside where it is
    /// too small for them.
    pub(crate) fn size(&self, a: (f32, f32), b: (f32, f32)) {
        let c = self.c.mark;
        let d = vec2(b.0 - a.0, b.1 - a.1);
        let u = d.normalized();
        if d.length() < 18.0 {
            self.arrow((a.0 - u.x * 15.0, a.1 - u.y * 15.0), a, c);
            self.arrow((b.0 + u.x * 15.0, b.1 + u.y * 15.0), b, c);
        } else {
            let mid = ((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0);
            self.arrow(mid, a, c);
            self.arrow(mid, b, c);
        }
    }

    pub(crate) fn curve_arrow(&self, pts: &[(f32, f32)], w: f32, c: Color32) {
        if let [a, b] = pts {
            self.arrow(*a, *b, c);
        } else if let [.., before, last] = pts {
            self.line(&pts[..pts.len() - 1], w, c);
            self.head(*last, *before, c);
        }
    }

    /// A tool from the side: its tip at (`x`, `tip`), `r` to each side, `flutes` long, its shank
    /// running up out of the picture.
    pub(crate) fn tool(&self, end: End, x: f32, tip: f32, r: f32, flutes: f32) {
        let c = self.c;
        let top = tip - flutes;
        self.rect(x - r, -4.0, 2.0 * r, top + 5.0, c.shank_dark);
        self.rect(x - r * 0.72, -4.0, r * 1.1, top + 5.0, c.shank);
        let point = match end {
            End::Flat => 0.0,
            End::Ball | End::Point => r,
            End::Drill => r * 0.55,
        };
        let mut body = vec![(x - r, top), (x - r, tip - point)];
        if end == End::Ball {
            body.extend(Self::arc(x, tip - r, r, 180.0, 0.0));
        } else if point > 0.0 {
            body.push((x, tip));
        }
        body.extend([(x + r, tip - point), (x + r, top)]);
        self.convex(&body, c.tool, None);
        self.rect(x - r * 0.62, top, r * 0.5, flutes - point, c.tool_light.gamma_multiply(0.75));
        // The flutes, cut off at the tool's sides.
        let mut y = tip - point * 0.6 - r * 0.2;
        while y - 1.7 * r > top {
            self.line(&[(x - r, y), (x + r, y - 1.7 * r)], (r * 0.2).max(1.5), c.tool_dark);
            y -= r * 1.3;
        }
        let edge: Vec<Pos2> = body.iter().map(|&(x, y)| self.pt(x, y)).collect();
        self.p.add(Shape::closed_line(edge, self.stroke(1.2, c.tool_dark)));
    }

    /// The holder over a tool whose stick-out ends at `y`.
    pub(crate) fn holder(&self, x: f32, y: f32, r: f32) {
        let c = self.c;
        self.convex(
            &[(x - r * 0.75, y), (x + r * 0.75, y), (x + r, y - 8.0), (x + r, -4.0), (x - r, -4.0), (x - r, y - 8.0)],
            c.holder,
            Some(c.shank_dark),
        );
    }

    /// A tool seen from above, the way it turns told by its flutes.
    pub(crate) fn mill(&self, x: f32, y: f32, r: f32) {
        let c = self.c;
        self.disc(x, y, r, c.tool, Some((1.5, c.tool_light)));
        for k in 0..3 {
            let a = (k as f32 * 120.0 + 20.0).to_radians();
            let pts: Vec<_> = (0..=8)
                .map(|i| {
                    let t = i as f32 / 8.0;
                    let b = a + t * 0.95;
                    (x + r * 0.96 * t * b.cos(), y + r * 0.96 * t * b.sin())
                })
                .collect();
            self.line(&pts, r * 0.22, c.tool_dark);
        }
    }

    pub(crate) fn vise(&self, x: f32, y: f32, w: f32, h: f32) {
        self.block(x, y, w, h, self.c.vise, self.c.vise_edge);
    }

    pub(crate) fn part(&self, x: f32, y: f32, w: f32, h: f32) {
        self.block(x, y, w, h, self.c.part, self.c.part_edge);
    }

    pub(crate) fn stock(&self, x: f32, y: f32, w: f32, h: f32) {
        self.block(x, y, w, h, self.c.stock, self.c.stock_edge);
    }

    pub(crate) fn part_word(&self, x: f32, y: f32) {
        self.word(x, y, tr!("ui.cam_pic.part"), self.c.on_light);
    }

    pub(crate) fn pointer(&self, x: f32, y: f32) {
        let q = |a: f32, b: f32| (x + a * 1.35, y + b * 1.35);
        self.convex(&[q(0.0, 0.0), q(0.0, 15.0), q(3.8, 11.6), q(10.6, 10.8)], self.c.path, None);
        self.line(&[q(4.0, 10.0), q(7.2, 16.4)], 3.6, self.c.path);
    }

    /// A big word, its middle at (`x`, `y`).
    pub(crate) fn big_word(&self, x: f32, y: f32, text: &str, c: Color32) {
        self.p.text(self.pt(x, y), Align2::CENTER_CENTER, text, FontId::proportional(26.0 * self.scale), c);
    }

    pub(crate) fn tick(&self, x: f32, y: f32) {
        self.line(&[(x - 7.0, y), (x - 2.0, y + 6.0), (x + 8.0, y - 7.0)], 3.0, self.c.good);
    }

    pub(crate) fn cross(&self, x: f32, y: f32) {
        self.line(&[(x - 6.0, y - 6.0), (x + 6.0, y + 6.0)], 3.0, self.c.bad);
        self.line(&[(x + 6.0, y - 6.0), (x - 6.0, y + 6.0)], 3.0, self.c.bad);
    }
}

// ---- Passes, seen from above ----

fn stepover(p: &Pen<'_>, step: f32) {
    let (r, now) = (22.0, 56.0);
    let before = now + step;
    p.rect(0.0, 0.0, HALF, HALF, p.c.stock);
    p.rect(0.0, before - r, HALF, HALF, p.c.part);
    p.rect(0.0, now - r, 80.0, step + 1.0, p.c.part);
    p.disc(80.0, now, r, p.c.part, None);
    for k in 1..3 {
        let y = now + k as f32 * step;
        p.line(&[(0.0, y), (HALF, y)], 1.6, p.c.path);
    }
    p.line(&[(0.0, now), (80.0, now)], 1.6, p.c.path);
    p.mill(80.0, now, r);
    p.size((26.0, now), (26.0, before));
}

/// How wide a bite the side of the tool takes.
fn bite(p: &Pen<'_>, load: f32) {
    let r = 30.0;
    let wall = 44.0;
    p.rect(0.0, 0.0, HALF, wall + load, p.c.stock);
    p.rect(0.0, wall, 62.0, HALF, p.c.ground);
    let y = wall + r;
    p.disc(62.0, y, r, p.c.ground, None);
    p.mill(62.0, y, r);
    p.dashed((0.0, wall), (HALF, wall), p.c.stock_edge);
    p.arrow((98.0, y + 14.0), (126.0, y + 14.0), p.c.path);
    p.size((112.0, wall), (112.0, wall + load));
}

/// Passes side by side toward a wall: `n` of them.
fn passes(p: &Pen<'_>, n: usize) {
    let (r, wall) = (17.0, 40.0);
    let step = 22.0;
    p.rect(0.0, 0.0, HALF, wall, p.c.part);
    p.line(&[(0.0, wall), (HALF, wall)], 1.4, p.c.part_edge);
    for k in 0..n {
        let y = wall + r + k as f32 * step;
        p.line(&[(0.0, y), (HALF, y)], if k == 0 { 1.8 } else { 2.4 }, if k == 0 { p.c.path } else { p.c.mark });
    }
    if n == 1 {
        p.line(&[(0.0, wall + r), (HALF, wall + r)], 2.4, p.c.mark);
    }
    p.mill(92.0, wall + r, r);
}

/// A boss in its stock from above, with `n` passes round it, and what they leave of the floor.
pub(crate) fn round_boss(p: &Pen<'_>, n: usize) {
    let (mid, half, boss, r, step) = (69.0f32, 58.0f32, 17.0f32, 8.0f32, 12.0f32);
    p.rect(mid - half, mid - half, half * 2.0, half * 2.0, p.c.stock);
    let last = boss + r + step * n.saturating_sub(1) as f32;
    if last + r < half {
        p.disc(mid, mid, last + r, p.c.ground, None);
    } else {
        p.rect(mid - half, mid - half, half * 2.0, half * 2.0, p.c.ground);
    }
    let (low, high) = (mid - half, mid + half);
    for (a, b) in [((low, low), (high, low)), ((high, low), (high, high)), ((high, high), (low, high)), ((low, high), (low, low))] {
        p.dashed(a, b, p.c.stock_edge);
    }
    p.disc(mid, mid, boss, p.c.part, Some((1.4, p.c.part_edge)));
    for k in 0..n {
        let round = boss + r + step * k as f32;
        let (width, color) = if k == 0 { (2.2, p.c.path) } else { (1.8, p.c.mark) };
        if round <= half {
            p.line(&Pen::arc(mid, mid, round, 0.0, 360.0), width, color);
        } else {
            // Past the sides only the corners are left.
            let from = cad_geom::det::DetMath::det_acos(half / round).to_degrees();
            for corner in 0..4 {
                let at = corner as f32 * 90.0;
                p.line(&Pen::arc(mid, mid, round, at + from, at + 90.0 - from), width, color);
            }
        }
    }
}

/// Which side of the line the tool runs.
fn side(p: &Pen<'_>, which: i8) {
    let (x, y, w, h, r) = (22.0, 36.0, 38.0, 66.0, 10.0);
    p.part(x, y, w, h);
    let o = f32::from(which) * r;
    p.line(&[(x - o, y - o), (x + w + o, y - o), (x + w + o, y + h + o), (x - o, y + h + o), (x - o, y - o)], 1.8, p.c.mark);
    p.mill(x + w + o, y + h * 0.55, r);
}

fn way(p: &Pen<'_>, climb: bool) {
    let (x, y, r, top) = (69.0, 54.0, 24.0, 62.0);
    // It turns clockwise seen from above, so climbing it keeps the stock on its right.
    let to = if climb { 1.0 } else { -1.0 };
    p.rect(0.0, top, HALF, HALF, p.c.stock);
    let cut = if climb { 0.0 } else { x };
    p.rect(cut, top - 1.0, HALF - x, y + r - top + 1.0, p.c.ground);
    p.disc(x, y, r, p.c.ground, None);
    p.mill(x, y, r);
    p.curve_arrow(&Pen::arc(x, y, r + 8.0, 205.0, 320.0), 2.4, p.c.path);
    // The way it goes, out of the cutter itself: in the stock it would read as the stock moving.
    p.line(&[(x + (r - 4.0) * to, y - 4.0), (x + 54.0 * to, y - 4.0)], 4.5, p.c.mark);
    p.head((x + 62.0 * to, y - 4.0), (x, y - 4.0), p.c.mark);
}

fn both_ways(p: &Pen<'_>, back: bool) {
    p.rect(0.0, 0.0, HALF, 30.0, p.c.part);
    p.line(&[(0.0, 30.0), (HALF, 30.0)], 1.4, p.c.part_edge);
    for k in 0..4 {
        let y = 44.0 + k as f32 * 22.0;
        let flip = back && k % 2 == 1;
        let (a, b) = if flip { (116.0, 22.0) } else { (22.0, 116.0) };
        p.arrow((a, y), (b, y), p.c.path);
        if k < 3 {
            if back {
                p.line(&[(b, y), (b, y + 22.0)], 2.0, p.c.mark);
            } else {
                p.dashed((116.0, y), (22.0, y + 22.0), p.c.bad);
            }
        }
    }
}

fn lead(p: &Pen<'_>, r: f32) {
    let wall = 96.0;
    p.rect(0.0, wall, HALF, HALF, p.c.part);
    p.line(&[(0.0, wall), (HALF, wall)], 1.4, p.c.part_edge);
    let (m, y) = (15.0, wall - 15.0);
    if r > 0.0 {
        let mut pts = vec![(54.0 - r, y - r - 16.0)];
        pts.extend(Pen::arc(54.0, y - r, r, 180.0, 90.0));
        pts.push((HALF, y));
        p.line(&pts, 1.8, p.c.path);
        p.line(&Pen::arc(54.0, y - r, r, 180.0, 90.0), 3.2, p.c.mark);
        p.mill(108.0, y, m);
        p.tick(54.0, wall + 20.0);
    } else {
        p.line(&[(54.0, 20.0), (54.0, y), (HALF, y)], 1.8, p.c.path);
        p.convex(&[(46.0, wall), (62.0, wall), (58.0, wall + 5.0), (50.0, wall + 5.0)], p.c.ground, None);
        p.mill(108.0, y, m);
        p.word(54.0, wall + 20.0, tr!("ui.cam_pic.mark"), p.c.on_light);
    }
}

/// A pass round a boss from above, coming off `over` degrees past where it came on.
fn past_start(p: &Pen<'_>, over: f32) {
    let (x, y, wall, m, r) = (69.0, 76.0, 27.0, 13.0, 12.0);
    p.convex(&Pen::arc(x, y, wall, 0.0, 354.0), p.c.part, Some(p.c.part_edge));
    let round = wall + m;
    p.line(&Pen::arc(x, y, round, -90.0, 270.0), 1.8, p.c.path);
    p.line(&Pen::arc(x, y - round - r, r, 180.0, 90.0), 1.8, p.c.path);
    let (sin, cos) = (over - 90.0).to_radians().sin_cos();
    p.line(&Pen::arc(x + (round + r) * cos, y + (round + r) * sin, r, 90.0 + over, over), 1.8, p.c.path);
    if over > 0.0 {
        p.line(&Pen::arc(x, y, round, -90.0, over - 90.0), 4.0, p.c.mark);
        p.tick(x, y);
    } else {
        p.convex(&[(x - 5.0, y - wall - 1.0), (x + 5.0, y - wall - 1.0), (x, y - wall + 5.0)], p.c.ground, None);
        p.word(x, y + 4.0, tr!("ui.cam_pic.mark"), p.c.on_light);
    }
}

fn tabs_above(p: &Pen<'_>, n: usize) {
    let (x, y, s) = (29.0, 29.0, 80.0);
    p.rect(0.0, 0.0, HALF, HALF, p.c.stock);
    p.rect(x - 13.0, y - 13.0, s + 26.0, s + 26.0, p.c.ground);
    let mid = 69.0;
    let spots =
        [(mid - 9.0, y - 13.0, 18.0, 13.0), (mid - 9.0, y + s, 18.0, 13.0), (x - 13.0, mid - 9.0, 13.0, 18.0), (x + s, mid - 9.0, 13.0, 18.0)];
    for &(a, b, w, h) in spots.iter().take(n) {
        p.rect(a, b, w, h, p.c.mark);
    }
    p.part(x, y, s, s);
    p.part_word(mid, mid);
}

/// A tab at the bottom of the cut: its width, its height, and how the tool goes over it.
#[derive(Clone, Copy, PartialEq)]
enum Tab {
    Width,
    Height,
    Both,
    Jump,
    Ramp,
}

fn tab(p: &Pen<'_>, what: Tab) {
    let floor = 104.0;
    p.rect(-80.0, 36.0, WIDTH + 20.0, floor - 36.0, p.c.part);
    p.line(&[(-80.0, 36.0), (WIDTH, 36.0)], 1.3, p.c.part_edge);
    p.rect(-80.0, floor, WIDTH + 20.0, HALF, p.c.stock);
    let (l, r, top) = (48.0, 92.0, 76.0);
    if what == Tab::Ramp {
        p.convex(&[(l - 16.0, floor), (l, top), (r, top), (r + 16.0, floor)], p.c.stock, Some(p.c.stock_edge));
        p.line(&[(4.0, floor - 3.0), (l - 18.0, floor - 3.0), (l - 1.0, top - 4.0), (r + 1.0, top - 4.0), (r + 18.0, floor - 3.0)], 2.4, p.c.mark);
        p.arrow((r + 18.0, floor - 3.0), (HALF - 4.0, floor - 3.0), p.c.mark);
    } else {
        p.stock(l, top, r - l, floor - top);
    }
    match what {
        Tab::Jump => {
            p.line(&[(4.0, floor - 3.0), (l - 4.0, floor - 3.0), (l - 4.0, top - 4.0), (r + 4.0, top - 4.0), (r + 4.0, floor - 3.0)], 2.4, p.c.mark);
            p.arrow((r + 4.0, floor - 3.0), (HALF - 4.0, floor - 3.0), p.c.mark);
        }
        Tab::Width | Tab::Both => p.size((l, top - 9.0), (r, top - 9.0)),
        _ => {}
    }
    if matches!(what, Tab::Height | Tab::Both) {
        p.size((r + 12.0, top), (r + 12.0, floor));
    }
}

fn tabs_front(p: &Pen<'_>, on: bool) {
    p.stock(0.0, 112.0, HALF, 26.0);
    if on {
        p.part(30.0, 40.0, 78.0, 58.0);
        for x in [38.0, 86.0] {
            p.rect(x, 98.0, 14.0, 14.0, p.c.mark);
        }
        p.tick(69.0, 68.0);
    } else {
        p.convex(&[(24.0, 54.0), (100.0, 36.0), (113.0, 92.0), (37.0, 110.0)], p.c.part, Some(p.c.part_edge));
        p.cross(69.0, 73.0);
    }
}

fn comp(p: &Pen<'_>, wear: bool) {
    let wall = 88.0;
    p.rect(0.0, wall, HALF, HALF, p.c.part);
    p.line(&[(0.0, wall), (HALF, wall)], 1.4, p.c.part_edge);
    p.line(&[(6.0, 66.0), (HALF, 66.0)], 1.8, p.c.path);
    if wear {
        p.dashed((6.0, 57.0), (HALF, 57.0), p.c.mark);
        p.size((26.0, 57.0), (26.0, 66.0));
    }
    p.mill(88.0, 66.0, 22.0);
    p.word(69.0, wall + 26.0, if wear { "G41 D" } else { "G01" }, p.c.on_light);
}

// ---- Depths, from the side ----

pub(crate) fn leave(p: &Pen<'_>, wall: f32, floor: f32) {
    let (x, y) = (52.0, 104.0);
    p.rect(0.0, 30.0, x, HALF, p.c.part);
    p.rect(0.0, y, HALF, HALF, p.c.part);
    p.line(&[(0.0, 30.0), (x, 30.0), (x, y), (HALF, y)], 1.4, p.c.part_edge);
    if wall > 0.0 {
        p.rect(x, 30.0, wall, y - 30.0, p.c.stock);
    }
    if floor > 0.0 {
        p.rect(x, y - floor, HALF, floor, p.c.stock);
    }
    p.tool(End::Flat, x + wall + 20.0, y - floor, 20.0, 52.0);
    if wall > 0.0 {
        p.size((x, 44.0), (x + wall, 44.0));
    }
    if floor > 0.0 {
        p.size((120.0, y - floor), (120.0, y));
    }
}

fn stepdown(p: &Pen<'_>, step: f32) {
    let (top, bottom) = (36.0, 114.0);
    p.rect(0.0, top, HALF, HALF, p.c.stock);
    p.rect(0.0, top - 1.0, 88.0, step + 1.0, p.c.ground);
    let mut y = top + step;
    while y <= bottom + 0.5 {
        p.dashed((0.0, y), (HALF, y), p.c.on_light);
        y += step;
    }
    p.rect(0.0, bottom, HALF, HALF, p.c.part);
    p.tool(End::Flat, 70.0, top + step, 18.0, 58.0);
    p.size((22.0, top), (22.0, top + step));
}

fn finish_depth(p: &Pen<'_>, last: bool) {
    let (top, bottom) = (40.0, 108.0);
    p.rect(0.0, top, HALF, HALF, p.c.stock);
    p.rect(0.0, bottom, HALF, HALF, p.c.part);
    if last {
        p.rect(0.0, top - 1.0, HALF, bottom - 11.0 - top + 1.0, p.c.ground);
        p.rect(0.0, bottom - 11.5, 70.0, 11.5, p.c.ground);
        p.tool(End::Flat, 66.0, bottom, 20.0, 52.0);
        p.size((116.0, bottom - 11.0), (116.0, bottom));
    } else {
        p.rect(0.0, top - 1.0, 88.0, bottom - top + 1.0, p.c.ground);
        p.tool(End::Flat, 68.0, bottom, 20.0, 52.0);
    }
}

fn ramp(p: &Pen<'_>, deg: f32) {
    let (top, r, start) = (50.0, 13.0, 14.0);
    let x = if deg < 20.0 { 112.0 } else { 78.0 };
    let depth = (x - r - start) * deg.to_radians().tan();
    p.rect(0.0, top, HALF, HALF, p.c.stock);
    p.convex(&[(start, top - 1.0), (x - r + 0.5, top - 1.0), (x - r + 0.5, top + depth)], p.c.ground, None);
    p.rect(x - r, top - 1.0, 2.0 * r, depth + 1.0, p.c.ground);
    p.tool(End::Flat, x, top + depth, r, 36.0);
    p.dashed((start, top), (x - r - 2.0, top), p.c.mark);
    p.line(&[(start, top), (x - r, top + depth)], 2.8, p.c.mark);
    let far = if deg < 20.0 { 48.0 } else { 36.0 };
    p.line(&Pen::arc(start, top, far, 0.0, deg), 2.4, p.c.mark);
}

fn plunge(p: &Pen<'_>) {
    let top = 50.0;
    p.rect(0.0, top, HALF, HALF, p.c.stock);
    p.rect(56.0, top - 1.0, 26.0, 31.0, p.c.ground);
    p.tool(End::Flat, 69.0, top + 30.0, 13.0, 36.0);
    p.arrow((100.0, 34.0), (100.0, 82.0), p.c.mark);
}

fn ramp_walls(p: &Pen<'_>, on: bool) {
    p.rect(14.0, 20.0, 110.0, 100.0, p.c.part);
    p.line(&[(14.0, 20.0), (124.0, 20.0)], 1.4, p.c.part_edge);
    if on {
        p.line(&[(14.0, 34.0), (124.0, 34.0)], 2.2, p.c.path);
        for k in 0..3 {
            let y = 34.0 + k as f32 * 24.0;
            let (a, b) = if k % 2 == 0 { (124.0, 14.0) } else { (14.0, 124.0) };
            p.line(&[(a, y), (b, y + 24.0)], 2.4, p.c.mark);
        }
        p.line(&[(14.0, 106.0), (124.0, 106.0)], 2.2, p.c.path);
    } else {
        for k in 0..4 {
            let y = 34.0 + k as f32 * 24.0;
            p.line(&[(14.0, y), (124.0, y)], 2.2, p.c.path);
            if k < 3 {
                p.line(&[(114.0, y), (114.0, y + 24.0)], 2.8, p.c.mark);
            }
        }
    }
}

/// The heights a toolpath has, the asked one lit.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Height {
    Clearance,
    Retract,
    Feed,
    Top,
    Bottom,
}

pub(crate) fn heights(p: &Pen<'_>, lit: Height, end: End) {
    let (top, bottom) = (84.0, 122.0);
    p.rect(0.0, top, WIDTH, HALF, p.c.part);
    p.rect(112.0, top - 1.0, 52.0, bottom - top + 1.0, p.c.ground);
    p.line(&[(0.0, top), (112.0, top), (112.0, bottom), (164.0, bottom), (164.0, top), (WIDTH, top)], 1.4, p.c.part_edge);
    let rows = [(Height::Clearance, 24.0), (Height::Retract, 48.0), (Height::Feed, 68.0), (Height::Top, top), (Height::Bottom, bottom)];
    let y = rows.iter().find(|(h, _)| *h == lit).map_or(top, |r| r.1);
    // The tool stands at the height asked about.
    p.tool(end, 138.0, y, 15.0, 34.0);
    for (h, at) in rows {
        if h != lit && h != Height::Feed {
            p.dashed((0.0, at), (WIDTH, at), p.c.shank_dark);
        }
    }
    p.line(&[(0.0, y), (122.0, y)], 2.6, p.c.mark);
    p.line(&[(154.0, y), (WIDTH, y)], 2.6, p.c.mark);
    if matches!(lit, Height::Clearance | Height::Retract | Height::Feed) {
        p.size((226.0, y), (226.0, top));
    } else if lit == Height::Bottom {
        p.size((190.0, top), (190.0, bottom));
    }
}

fn past_part(p: &Pen<'_>, past: f32) {
    let base = 88.0;
    p.rect(0.0, 100.0, HALF, 60.0, p.c.stock);
    p.rect(0.0, base, 62.0, 60.0, p.c.stock);
    p.rect(62.0, base + past, 76.0, 60.0, p.c.stock);
    if past > 12.0 {
        p.rect(62.0, base, 76.0, past, p.c.ground);
    }
    let mut dome = vec![(0.0, base), (0.0, 30.0), (34.0, 30.0)];
    dome.extend(Pen::arc(34.0, 58.0, 28.0, -90.0, 0.0));
    dome.push((62.0, base));
    p.convex(&dome, p.c.part, Some(p.c.part_edge));
    p.tool(End::Flat, 81.0, base + past, 19.0, 60.0);
    p.dashed((0.0, base), (HALF, base), p.c.path);
    if past > 0.0 {
        p.line(&[(100.0, base + past), (HALF, base + past)], 1.6, p.c.mark);
        p.size((118.0, base), (118.0, base + past));
    }
    p.part_word(28.0, 62.0);
}

// ---- Fixtures and the holder ----

fn beside_vise(p: &Pen<'_>, gap: f32) {
    p.rect(0.0, 124.0, HALF, 14.0, p.c.holder);
    p.vise(84.0, 56.0, 60.0, 68.0);
    p.word(112.0, 96.0, tr!("ui.cam_pic.vise"), p.c.path);
    p.part(-3.0, 88.0, 87.0, 36.0);
    p.tool(End::Flat, 84.0 - gap - 18.0, 88.0, 18.0, 46.0);
    p.size((84.0 - gap, 74.0), (84.0, 74.0));
}

fn over_vise(p: &Pen<'_>, gap: f32) {
    let top = 84.0;
    p.rect(0.0, 124.0, HALF, 14.0, p.c.holder);
    p.vise(66.0, top, 80.0, 40.0);
    p.word(102.0, top + 21.0, tr!("ui.cam_pic.vise"), p.c.path);
    p.part(-3.0, 40.0, 69.0, 84.0);
    p.tool(End::Flat, 86.0, top - gap, 19.0, 42.0);
    p.dashed((106.0, top - gap), (HALF, top - gap), p.c.mark);
    p.size((120.0, top - gap), (120.0, top));
}

fn stick_out(p: &Pen<'_>, short: bool) {
    let tip = 116.0;
    p.rect(0.0, 66.0, 44.0, HALF, p.c.part);
    p.rect(0.0, tip, HALF, HALF, p.c.part);
    p.line(&[(0.0, 66.0), (44.0, 66.0), (44.0, tip), (HALF, tip)], 1.4, p.c.part_edge);
    p.tool(End::Flat, 60.0, tip, 14.0, 34.0);
    let nose = if short { 58.0 } else { 26.0 };
    p.holder(60.0, nose, 27.0);
    p.size((104.0, nose), (104.0, tip));
    p.dashed((84.0, nose), (120.0, nose), p.c.mark);
}

fn keep_off(p: &Pen<'_>, ride: bool) {
    p.part(-3.0, 92.0, 144.0, 60.0);
    p.block(64.0, 74.0, 44.0, 18.0, p.c.mark, p.c.part_edge);
    if ride {
        p.tool(End::Ball, 86.0, 70.0, 15.0, 40.0);
        p.line(&[(4.0, 88.0), (56.0, 88.0), (62.0, 70.0), (110.0, 70.0), (116.0, 88.0), (134.0, 88.0)], 1.8, p.c.path);
    } else {
        p.tool(End::Flat, 26.0, 92.0, 15.0, 40.0);
        p.size((41.0, 82.0), (64.0, 82.0));
    }
}

// ---- Holes ----

/// A plate on the slant; `lit` says which of its holes are picked.
pub(crate) fn plate(p: &Pen<'_>, lit: [bool; 5], pointer: Option<usize>) {
    let at = |u: f32, v: f32| (69.0 + (u - v) * 64.0, 20.0 + (u + v) * 38.0);
    let down = |(x, y): (f32, f32)| (x, y + 16.0);
    let (a, b, c, d) = (at(0.0, 0.0), at(1.0, 0.0), at(1.0, 1.0), at(0.0, 1.0));
    p.convex(&[d, c, down(c), down(d)], p.c.part_deep, Some(p.c.part_edge));
    p.convex(&[c, b, down(b), down(c)], p.c.part_deep.gamma_multiply(0.8), Some(p.c.part_edge));
    p.convex(&[a, b, c, d], p.c.part, Some(p.c.part_edge));
    let holes = [(0.2, 0.2, 11.0), (0.8, 0.2, 11.0), (0.2, 0.8, 11.0), (0.8, 0.8, 11.0), (0.5, 0.5, 19.0)];
    for (i, &(u, v, r)) in holes.iter().enumerate() {
        let (x, y) = at(u, v);
        let on = lit.get(i).copied().unwrap_or(false);
        let edge = if on { p.stroke(3.2, p.c.mark) } else { p.stroke(1.3, p.c.part_deep) };
        p.p.add(Shape::Ellipse(egui::epaint::EllipseShape {
            center: p.pt(x, y),
            radius: vec2(r, r * 0.6) * p.scale,
            fill: p.c.ground,
            stroke: edge,
            angle: 0.0,
        }));
    }
    if let Some(&(u, v, _)) = pointer.and_then(|i| holes.get(i)) {
        let (x, y) = at(u, v);
        p.pointer(x, y);
    }
}

fn drill(p: &Pen<'_>, tip: f32, under: bool) {
    let (top, bottom) = (44.0, 104.0);
    p.rect(-80.0, top, WIDTH + 20.0, bottom - top, p.c.part);
    if under {
        p.rect(-80.0, bottom, WIDTH + 20.0, HALF, p.c.stock);
    }
    let r = 17.0;
    p.rect(69.0 - r, top - 1.0, 2.0 * r, (tip - r * 0.55 - top + 1.0).max(0.0), p.c.ground);
    p.convex(&[(69.0 - r, tip - r * 0.55 - 0.5), (69.0, tip), (69.0 + r, tip - r * 0.55 - 0.5)], p.c.ground, None);
    p.line(&[(-80.0, top), (69.0 - r, top)], 1.4, p.c.part_edge);
    p.line(&[(69.0 + r, top), (WIDTH, top)], 1.4, p.c.part_edge);
    p.tool(End::Drill, 69.0, tip, r, 74.0);
}

pub(crate) fn tip_through(p: &Pen<'_>, through: bool) {
    let (bottom, r) = (104.0, 17.0);
    let tip = if through { bottom + r * 0.55 + 6.0 } else { bottom };
    drill(p, tip, false);
    p.dashed((0.0, bottom), (HALF, bottom), p.c.mark);
    if through {
        p.size((106.0, bottom), (106.0, tip));
    } else {
        // What the point leaves in the corners.
        p.convex(&[(69.0 - r, bottom - r * 0.55), (69.0 - r, bottom), (69.0, bottom)], p.c.mark, None);
        p.convex(&[(69.0 + r, bottom - r * 0.55), (69.0 + r, bottom), (69.0, bottom)], p.c.mark, None);
    }
}

fn drill_past(p: &Pen<'_>, stock: bool) {
    drill(p, if stock { 128.0 } else { 104.0 }, true);
    p.dashed((0.0, 104.0), (HALF, 104.0), p.c.path);
}

fn peck(p: &Pen<'_>, step: f32) {
    drill(p, 44.0 + step * if step < 20.0 { 2.0 } else { 1.0 } + 9.0, false);
    let mut y = 44.0;
    while y + step <= 104.0 {
        p.size((112.0, y), (112.0, y + step));
        p.dashed((92.0, y + step), (128.0, y + step), p.c.mark);
        if step < 20.0 {
            break;
        }
        y += step;
    }
    for k in 0..(60.0 / step) as usize {
        p.dashed((92.0, 44.0 + step * (k as f32 + 1.0)), (128.0, 44.0 + step * (k as f32 + 1.0)), p.c.mark);
    }
}

pub(crate) fn dwell(p: &Pen<'_>) {
    drill(p, 92.0, false);
    p.disc(112.0, 74.0, 14.0, p.c.path, Some((2.4, p.c.mark)));
    p.line(&[(112.0, 65.0), (112.0, 74.0), (118.0, 78.0)], 2.2, p.c.on_light);
}

fn hole_edge(p: &Pen<'_>, wide: f32, across: bool) {
    let (top, l, r) = (70.0, 48.0, 90.0);
    p.rect(0.0, top, HALF, HALF, p.c.part);
    p.rect(l, top - 1.0, r - l, HALF, p.c.ground);
    if wide > 0.0 {
        p.convex(&[(l - wide, top - 1.0), (l + 0.5, top - 1.0), (l + 0.5, top + wide)], p.c.ground, None);
        p.convex(&[(r + wide, top - 1.0), (r - 0.5, top - 1.0), (r - 0.5, top + wide)], p.c.ground, None);
        p.line(&[(l - wide, top), (l, top + wide)], 2.6, p.c.mark);
        p.line(&[(r + wide, top), (r, top + wide)], 2.6, p.c.mark);
        if across {
            p.size((l - wide, top - 14.0), (r + wide, top - 14.0));
        } else {
            p.size((l - wide, top - 14.0), (l, top - 14.0));
            p.dashed((l, top - 24.0), (l, top + wide), p.c.path);
        }
    } else {
        p.line(&[(0.0, top), (l, top), (l, HALF)], 1.4, p.c.part_edge);
        p.line(&[(HALF, top), (r, top), (r, HALF)], 1.4, p.c.part_edge);
    }
}

// ---- Threads and bores ----

pub(crate) fn thread(p: &Pen<'_>, pitch: f32, deep: f32, what: u8) {
    let (l, r, top) = (42.0, 96.0, 26.0);
    p.rect(0.0, top, HALF, HALF, p.c.part);
    p.rect(l, top - 1.0, r - l, HALF, p.c.ground);
    let mut y = top + pitch * 0.5;
    while y < HALF {
        for (x, out) in [(l, -deep), (r, deep)] {
            p.convex(&[(x, y - pitch * 0.45), (x + out, y), (x, y + pitch * 0.45)], p.c.ground, None);
            p.line(&[(x, y - pitch * 0.45), (x + out, y), (x, y + pitch * 0.45)], 1.4, p.c.part_edge);
        }
        y += pitch;
    }
    match what {
        0 => {
            let y = top + pitch * 1.5;
            p.dashed((96.0, y), (124.0, y), p.c.mark);
            p.dashed((96.0, y + pitch), (124.0, y + pitch), p.c.mark);
            p.size((118.0, y), (118.0, y + pitch));
        }
        1 => {
            p.dashed((l - deep, 12.0), (l - deep, HALF), p.c.mark);
            p.dashed((r + deep, 12.0), (r + deep, HALF), p.c.mark);
            p.size((l - deep, 17.0), (r + deep, 17.0));
        }
        2 => {
            p.dashed((r, 12.0), (r, HALF), p.c.mark);
            p.dashed((r + deep, 12.0), (r + deep, HALF), p.c.mark);
            p.size((r, 17.0), (r + deep, 17.0));
        }
        _ => {}
    }
}

fn screw(p: &Pen<'_>, right: bool, starts: usize) {
    let (l, r) = (46.0, 92.0);
    p.part(l, 8.0, r - l, 140.0);
    let slope = if right { 1.0 } else { -1.0 };
    for k in 0..13 {
        let y = 4.0 + k as f32 * 13.0;
        let c = match k % starts.max(1) {
            0 => p.c.mark,
            _ => p.c.path,
        };
        let rise = 7.0 * starts as f32;
        p.line(&[(l, y + slope * rise / 2.0 + 6.0), (r, y - slope * rise / 2.0 + 6.0)], 3.4, c);
    }
    let y = 24.0;
    // The way it turns to go in.
    let ring = if right { Pen::arc(69.0, y, 40.0, 30.0, 150.0) } else { Pen::arc(69.0, y, 40.0, 150.0, 30.0) };
    let flat: Vec<_> = ring.iter().map(|&(x, b)| (x, y + (b - y) * 0.35)).collect();
    p.curve_arrow(&flat, 2.6, p.c.path);
}

fn helix(p: &Pen<'_>, pitch: f32, boss: bool) {
    let (l, r, top) = (28.0, 110.0, 30.0);
    if boss {
        p.part(l + 24.0, top, r - l - 48.0, 120.0);
    } else {
        p.rect(0.0, top, HALF, HALF, p.c.part);
        p.rect(l, top - 1.0, r - l, HALF, p.c.ground);
        p.line(&[(0.0, top), (l, top), (l, HALF)], 1.4, p.c.part_edge);
        p.line(&[(HALF, top), (r, top), (r, HALF)], 1.4, p.c.part_edge);
    }
    let reach = if boss { 28.0 } else { 29.0 };
    let turns = ((HALF - 30.0 - top) / pitch).floor().max(1.0);
    let steps = (turns * 28.0) as usize;
    let at = |k: usize| {
        let t = k as f32 / 28.0;
        let a = t * std::f32::consts::TAU;
        (69.0 + reach * a.cos(), top + 4.0 + t * pitch + 9.0 * a.sin())
    };
    let behind = |k: usize| (k as f32 / 28.0).fract() > 0.5;
    let mut run: Vec<(f32, f32)> = Vec::new();
    for k in 0..=steps {
        if boss && behind(k) {
            if run.len() > 1 {
                p.line(&run, 2.2, p.c.path);
            }
            run.clear();
        } else {
            run.push(at(k));
        }
    }
    if run.len() > 1 {
        p.line(&run, 2.2, p.c.path);
    }
    if !boss {
        let (x, y) = at(steps);
        p.tool(End::Flat, x - 4.0, y + 8.0, 9.0, 30.0);
    }
    let y = top + 4.0 + pitch;
    p.size((124.0, y), (124.0, y + pitch));
}

fn turns_at_bottom(p: &Pen<'_>, on: bool) {
    p.rect(0.0, 0.0, HALF, HALF, p.c.part);
    p.disc(69.0, 69.0, 54.0, p.c.ground, Some((1.4, p.c.part_edge)));
    let r = 38.0;
    if on {
        p.curve_arrow(&Pen::arc(69.0, 69.0, r, -80.0, 260.0), 3.0, p.c.mark);
        p.tick(69.0, 69.0);
    } else {
        p.line(&Pen::arc(69.0, 69.0, r, -90.0, 60.0), 2.0, p.c.path);
    }
    let a = if on { 270.0_f32 } else { 60.0 }.to_radians();
    p.mill(69.0 + r * a.cos(), 69.0 + r * a.sin(), 16.0);
}

fn passes_in_bore(p: &Pen<'_>, n: usize) {
    p.rect(0.0, 0.0, HALF, HALF, p.c.part);
    p.disc(69.0, 69.0, 56.0, p.c.ground, Some((1.4, p.c.part_edge)));
    let step = 14.0;
    let left = 56.0 - 12.0 - step * (n as f32 - 1.0) - 12.0;
    if left > 6.0 {
        p.disc(69.0, 69.0, left, p.c.stock, Some((1.3, p.c.stock_edge)));
    }
    for k in 0..n {
        let r = 44.0 - k as f32 * step;
        p.line(&Pen::arc(69.0, 69.0, r, 0.0, 360.0), 2.2, if k == 0 { p.c.path } else { p.c.mark });
    }
    p.mill(113.0, 69.0, 12.0);
}

// ---- Chamfers and letters ----

fn chamfer(p: &Pen<'_>, wide: f32) {
    let (x, y) = (72.0, 56.0);
    p.convex(&[(0.0, y), (x - wide, y), (x, y + wide), (x, 142.0), (0.0, 142.0)], p.c.part, Some(p.c.part_edge));
    p.line(&[(x - wide, y), (x, y + wide)], 3.0, p.c.mark);
    let r = 24.0;
    let tip = y + wide + 14.0;
    p.tool(End::Point, x + 14.0, tip, r, 40.0);
    p.dashed((x, 26.0), (x, y + wide), p.c.path);
    p.size((x - wide, y - 13.0), (x, y - 13.0));
}

fn tip_offset(p: &Pen<'_>, past: f32) {
    let (x, y, w) = (70.0, 62.0, 16.0);
    p.convex(&[(0.0, y), (x - w, y), (x, y + w), (x, 142.0), (0.0, 142.0)], p.c.part, Some(p.c.part_edge));
    let tip = y + w + past;
    p.tool(End::Point, x + past, tip, 26.0, 46.0);
    p.dashed((x - 20.0, y + w), (HALF, y + w), p.c.path);
    if past > 0.0 {
        p.size((116.0, y + w), (116.0, tip));
    } else {
        p.disc(x, y + w, 5.0, Color32::TRANSPARENT, Some((2.4, p.c.bad)));
    }
}

fn letters(p: &Pen<'_>, high: f32) {
    p.part(8.0, 16.0, 122.0, 106.0);
    let at = p.pt(69.0, 70.0);
    p.p.text(at, Align2::CENTER_CENTER, "A1", FontId::proportional(high * p.scale), p.c.on_light);
    let cap = high * 0.35;
    p.size((114.0, 70.0 - cap), (114.0, 70.0 + cap));
}

fn letter_angle(p: &Pen<'_>, deg: f32) {
    p.part(8.0, 16.0, 122.0, 106.0);
    let a = -deg.to_radians();
    let galley = p.p.layout_no_wrap("OP50".to_owned(), FontId::proportional(24.0 * p.scale), p.c.on_light);
    let size = galley.size();
    let origin = p.pt(30.0, 98.0);
    let up = egui::Vec2::angled(a - std::f32::consts::FRAC_PI_2) * size.y;
    p.p.add(egui::epaint::TextShape::new(origin + up, galley, p.c.on_light).with_angle(a));
    p.dashed((30.0, 98.0), (118.0, 98.0), p.c.mark);
    if deg > 0.0 {
        p.line(&Pen::arc(30.0, 98.0, 74.0, 0.0, -deg), 2.6, p.c.mark);
    }
}

fn letter_depth(p: &Pen<'_>, deep: f32) {
    let y = 74.0;
    p.rect(0.0, y, HALF, HALF, p.c.part);
    p.line(&[(0.0, y), (HALF, y)], 1.4, p.c.part_edge);
    p.convex(&[(60.0 - deep, y - 1.0), (60.0 + deep, y - 1.0), (60.0, y + deep)], p.c.ground, None);
    p.tool(End::Point, 60.0, y + deep, 26.0, 40.0);
    p.dashed((66.0, y + deep), (120.0, y + deep), p.c.mark);
    p.size((106.0, y), (106.0, y + deep));
}

// ---- 3D ----

fn cusps(p: &Pen<'_>, step: f32) {
    let (r, y) = (26.0, 98.0);
    p.rect(0.0, y, HALF, HALF, p.c.part);
    let rise = r - (r * r - step * step / 4.0).max(0.0).sqrt();
    let mut x = -step;
    while x < HALF + step {
        for k in 0..12 {
            let (a, b) = (k as f32 / 12.0 - 0.5, (k as f32 + 1.0) / 12.0 - 0.5);
            let h = |t: f32| r - (r * r - (t * step).powi(2)).max(0.0).sqrt();
            p.band(&[(x + a * step, y + 0.5), (x + b * step, y + 0.5)], &[(x + a * step, y - h(a)), (x + b * step, y - h(b))], p.c.stock);
        }
        x += step;
    }
    let near = 69.0 - (69.0 / step).fract() * step;
    p.tool(End::Ball, near, y, r, 56.0);
    let peak = near + step * 1.5;
    let peak = if peak > 126.0 { near + step * 0.5 + if step > 30.0 { 0.0 } else { step } } else { peak };
    p.size((peak.min(128.0), y - rise), (peak.min(128.0), y));
}

fn cusps_on_wall(p: &Pen<'_>, step: f32) {
    let (r, x) = (20.0, 48.0);
    p.rect(0.0, 0.0, x, HALF, p.c.part);
    let mut y = 0.0;
    while y < HALF + step {
        for k in 0..12 {
            let (a, b) = (k as f32 / 12.0 - 0.5, (k as f32 + 1.0) / 12.0 - 0.5);
            let h = |t: f32| r - (r * r - (t * step).powi(2)).max(0.0).sqrt();
            p.band(&[(x - 0.5, y + a * step), (x - 0.5, y + b * step)], &[(x + h(a), y + a * step), (x + h(b), y + b * step)], p.c.stock);
        }
        y += step;
    }
    let row = (76.0 / step).round() * step;
    p.tool(End::Ball, x + r, row + r, r, 48.0);
    p.dashed((x, row + 0.0), (x + 60.0, row), p.c.mark);
    p.dashed((x, row - step), (x + 60.0, row - step), p.c.mark);
    p.size((x + 56.0, row - step), (x + 56.0, row));
}

/// A hill cut through: flat, sloped and steep.
fn hill() -> Vec<(f32, f32)> {
    let mut pts = vec![(0.0, 112.0), (24.0, 112.0)];
    pts.extend((0..=20).map(|k| {
        let t = k as f32 / 20.0;
        (24.0 + 66.0 * t, 112.0 - 76.0 * (0.5 - 0.5 * (t * std::f32::consts::PI).cos()))
    }));
    pts.push((HALF, 36.0));
    pts
}

fn slope(p: &Pen<'_>, from: f32, to: f32) {
    let pts = hill();
    let under = |pts: &[(f32, f32)]| pts.iter().map(|&(x, _)| (x, 142.0)).collect::<Vec<_>>();
    p.band(&pts, &under(&pts), p.c.part);
    for w in pts.windows(2) {
        if let [a, b] = w {
            let angle = ((a.1 - b.1).abs() / (b.0 - a.0).max(0.01)).atan().to_degrees();
            // The hill is drawn steeper than its angles say, so all three kinds show.
            let on = angle * 1.35 >= from && angle * 1.35 <= to;
            p.line(&[*a, *b], if on { 5.0 } else { 1.6 }, if on { p.c.mark } else { p.c.part_edge });
        }
    }
}

/// A part cut through with flats, a 60 degree slope and an upright wall: which of them, in that
/// order, are cut.
fn slopes(p: &Pen<'_>, on: [bool; 3]) {
    let pts = [(0.0, 118.0), (34.0, 118.0), (34.0, 76.0), (60.0, 76.0), (84.0, 34.0), (HALF, 34.0)];
    // A band needs its points left to right, so the wall leans by a hair.
    let top = [(0.0, 118.0), (33.9, 118.0), (34.1, 76.0), (60.0, 76.0), (84.0, 34.0), (HALF, 34.0)];
    p.band(&top, &top.map(|(x, _)| (x, 142.0)), p.c.part);
    let [flat, slope, wall] = on;
    for (w, on) in pts.windows(2).zip([flat, wall, flat, slope, flat]) {
        p.line(w, if on { 5.0 } else { 1.6 }, if on { p.c.mark } else { p.c.part_edge });
    }
}

/// A round island from above: the passes on its steep wall and its flat ground.
fn shallow(p: &Pen<'_>, along_edge: bool) {
    p.rect(0.0, 0.0, HALF, HALF, p.c.part);
    if along_edge {
        for k in 0..6 {
            let i = 8.0 + k as f32 * 10.0;
            let r = Rect::from_two_pos(p.pt(i, i), p.pt(HALF - i, HALF - i));
            p.p.rect_stroke(r, CornerRadius::same((10.0 * p.scale) as u8), p.stroke(1.9, p.c.path), StrokeKind::Middle);
        }
    } else {
        for k in 0..12 {
            let y = 10.0 + k as f32 * 11.0;
            p.line(&[(8.0, y), (HALF - 8.0, y)], 1.9, p.c.path);
        }
    }
}

fn blend_band(p: &Pen<'_>, wide: usize) {
    p.rect(0.0, 0.0, HALF, HALF, p.c.part);
    for k in 0..wide {
        let i = 8.0 + k as f32 * 8.0;
        let r = Rect::from_two_pos(p.pt(i, i), p.pt(HALF - i, HALF - i));
        p.p.rect_stroke(r, CornerRadius::same((8.0 * p.scale) as u8), p.stroke(2.3, p.c.mark), StrokeKind::Middle);
    }
    let edge = 8.0 + wide as f32 * 8.0;
    let mut y = edge + 2.0;
    while y < HALF - edge {
        p.line(&[(edge, y), (HALF - edge, y)], 1.8, p.c.path);
        y += 8.0;
    }
}

fn spiral(p: &Pen<'_>, on: bool) {
    let (l, r, top) = (34.0, 104.0, 22.0);
    p.part(l, top, r - l, 130.0);
    for k in 0..5 {
        let y = top + 12.0 + k as f32 * 22.0;
        let drop = if on { 22.0 } else { 0.0 };
        let front: Vec<_> = (0..=16)
            .map(|i| {
                let t = i as f32 / 16.0;
                (l + (r - l) * t, y + drop * t + 7.0 * (t * std::f32::consts::PI).sin())
            })
            .collect();
        p.line(&front, 2.2, if on { p.c.mark } else { p.c.path });
        if !on && k < 4 {
            p.line(&[(r - 12.0, y + 4.0), (r - 12.0, y + 26.0)], 3.0, p.c.mark);
        }
    }
}

fn rows_at(p: &Pen<'_>, deg: f32) {
    p.rect(0.0, 0.0, HALF, HALF, p.c.part);
    let a = -deg.to_radians();
    let (d, n) = (egui::Vec2::angled(a), egui::Vec2::angled(a).rot90());
    for k in -7..=7 {
        let o = n * (k as f32 * 12.0);
        let c = if k == 0 { p.c.mark } else { p.c.path };
        let at = |t: f32| (69.0 + o.x + d.x * t, 69.0 + o.y + d.y * t);
        if k == 0 {
            p.arrow(at(-54.0), at(54.0), c);
        } else {
            p.line(&[at(-110.0), at(110.0)], 1.7, c);
        }
    }
    p.arrow((12.0, 126.0), (40.0, 126.0), p.c.bad);
    p.word(48.0, 126.0, "X", p.c.on_light);
}

fn over_hole(p: &Pen<'_>, ride: bool) {
    let y = 84.0;
    p.rect(0.0, y, HALF, HALF, p.c.part);
    p.rect(48.0, y - 1.0, 42.0, HALF, p.c.ground);
    let line = if ride {
        p.rect(48.0, y, 42.0, 5.0, p.c.mark);
        vec![(4.0, y - 3.0), (134.0, y - 3.0)]
    } else {
        vec![(4.0, y - 3.0), (46.0, y - 3.0), (52.0, y + 26.0), (69.0, y + 34.0), (86.0, y + 26.0), (92.0, y - 3.0), (134.0, y - 3.0)]
    };
    p.line(&line, 2.4, p.c.path);
    if ride {
        p.tool(End::Ball, 69.0, y - 3.0, 14.0, 42.0);
    } else {
        p.tool(End::Ball, 69.0, y + 30.0, 14.0, 42.0);
    }
}

fn limit_by(p: &Pen<'_>, contact: bool) {
    let r = 22.0;
    p.rect(0.0, 0.0, HALF, HALF, p.c.part);
    p.line(&[(88.0, 0.0), (88.0, HALF)], 2.8, p.c.mark);
    let x = if contact { 88.0 + r * 0.55 } else { 88.0 };
    p.line(&[(0.0, 69.0), (x, 69.0)], 1.8, p.c.path);
    p.mill(x, 69.0, r);
    p.disc(if contact { 88.0 } else { x }, 69.0, 4.0, p.c.path, Some((1.6, p.c.on_light)));
}

fn part_top(p: &Pen<'_>) {
    p.part(40.0, 46.0, 58.0, 46.0);
}

fn limit_box(p: &Pen<'_>, out: f32, only: bool) {
    part_top(p);
    let (l, t, r, b) = (40.0 - if only { 6.0 } else { out }, 46.0 - if only { 6.0 } else { out }, 98.0 + out, 92.0 + if only { 6.0 } else { out });
    p.line(&[(l, t), (r, t), (r, b), (l, b), (l, t)], 1.8, if only { p.c.path } else { p.c.mark });
    if only {
        p.line(&[(r, t), (r, b)], 3.4, p.c.mark);
    }
    p.size((98.0, 69.0), (r, 69.0));
}

fn limit_circle(p: &Pen<'_>, out: f32) {
    part_top(p);
    let r = 37.0 + out;
    p.line(&Pen::arc(69.0, 69.0, r, 0.0, 360.0), 2.0, p.c.mark);
    p.size((69.0, 69.0), (69.0 + r, 69.0));
}

fn limit_loop(p: &Pen<'_>, out: f32) {
    p.rect(0.0, 0.0, HALF, HALF, p.c.part);
    let shape = |o: f32| {
        [(34.0 - o, 40.0 - o), (84.0 + o * 0.5, 30.0 - o), (106.0 + o, 74.0), (74.0, 106.0 + o), (32.0 - o, 90.0 + o * 0.6), (34.0 - o, 40.0 - o)]
    };
    p.line(&shape(0.0), 2.2, if out > 0.0 { p.c.path } else { p.c.mark });
    if out > 0.0 {
        p.line(&shape(out), 2.2, p.c.mark);
        p.size((33.0 - out, 66.0), (33.0, 66.0));
    }
}

fn limit_pick(p: &Pen<'_>, whole: bool) {
    p.rect(0.0, 0.0, HALF, HALF, p.c.part);
    let shape = [(34.0, 40.0), (84.0, 30.0), (106.0, 74.0), (74.0, 106.0), (32.0, 90.0), (34.0, 40.0)];
    p.line(&shape, 1.8, p.c.part_deep);
    p.line(if whole { &shape } else { &shape[1..3] }, 3.4, p.c.mark);
    if !whole {
        p.pointer(95.0, 52.0);
    }
}

fn tolerance(p: &Pen<'_>, n: usize) {
    let arc = Pen::arc(69.0, 150.0, 104.0, -145.0, -35.0);
    p.band(&arc, &arc.iter().map(|&(x, _)| (x, 150.0)).collect::<Vec<_>>(), p.c.part);
    let r = 104.0 / (55.0_f32 / n as f32).to_radians().cos();
    let path: Vec<_> = (0..=n)
        .map(|k| {
            let t = (-145.0 + 110.0 * k as f32 / n as f32).to_radians();
            (69.0 + r * t.cos(), 150.0 + r * t.sin())
        })
        .collect();
    p.line(&path, 2.4, p.c.mark);
    for &(x, y) in &path {
        p.disc(x, y, 3.0, p.c.path, None);
    }
}

fn flats(p: &Pen<'_>, on: bool) {
    let flat = 80.0;
    p.rect(0.0, 116.0, HALF, HALF, p.c.part);
    p.rect(0.0, flat, 84.0, HALF, p.c.part);
    p.rect(0.0, 34.0, 34.0, HALF, p.c.part);
    if on {
        p.line(&[(36.0, flat - 3.0), (HALF, flat - 3.0)], 2.8, p.c.mark);
    } else {
        p.rect(34.0, 62.0, 50.0, flat - 62.0, p.c.stock);
        p.cross(59.0, 71.0);
    }
    for y in [34.0, 62.0, 90.0, 116.0] {
        let x = if y < flat { 36.0 } else { 86.0 };
        p.dashed((x, y), (HALF, y), p.c.path);
    }
}

fn step_up(p: &Pen<'_>, on: bool) {
    let wall = |y: f32| 26.0 + (y - 20.0) * 0.55;
    p.convex(&[(0.0, 20.0), (26.0, 20.0), (wall(126.0), 126.0), (0.0, 126.0)], p.c.part, None);
    p.rect(0.0, 124.0, HALF, HALF, p.c.part);
    let levels = [55.0, 90.0, 125.0];
    let tall: f32 = if on { 35.0 / 3.0 } else { 35.0 };
    for bottom in levels {
        let n = if on { 3 } else { 1 };
        for k in 0..n {
            let low = bottom - k as f32 * tall;
            p.convex(&[(wall(low - tall), low - tall), (wall(low), low - tall), (wall(low), low)], p.c.stock, Some(p.c.stock_edge));
            if on && k > 0 {
                p.dashed((wall(low) + 3.0, low), (HALF, low), p.c.mark);
            }
        }
        p.line(&[(wall(bottom) + 3.0, bottom), (HALF, bottom)], 1.9, p.c.path);
    }
    if on {
        p.arrow((122.0, 88.0), (122.0, 58.0), p.c.mark);
    }
}

fn flow(p: &Pen<'_>, along: bool) {
    // A bent face, its lines running along it or across it.
    let at = |u: f32, v: f32| {
        let a = (-160.0 + 140.0 * u).to_radians();
        let r = 44.0 + 44.0 * v;
        (69.0 + r * a.cos() * 0.75, 118.0 + r * a.sin())
    };
    let edge = |v: f32| (0..=24).map(|k| at(k as f32 / 24.0, v)).collect::<Vec<_>>();
    p.band(&edge(0.0), &edge(1.0), p.c.part);
    if along {
        for k in 0..6 {
            let v = 0.08 + k as f32 * 0.168;
            p.line(&(0..=24).map(|i| at(i as f32 / 24.0, v)).collect::<Vec<_>>(), 2.0, p.c.mark);
        }
    } else {
        for k in 0..13 {
            let u = 0.02 + k as f32 * 0.08;
            p.line(&[at(u, 0.04), at(u, 0.96)], 2.0, p.c.mark);
        }
    }
}

fn blend(p: &Pen<'_>, l: f32, r: f32, reach: f32, ways: u8) {
    let t = |x: f32| (x - l) / (r - l);
    let low = |x: f32| 100.0 + 9.0 * (t(x) * 2.6).sin();
    let high = |x: f32| 36.0 - 8.0 * (t(x) * 3.2).cos();
    let xs: Vec<f32> = (0..=24).map(|k| l + (r - l) * k as f32 / 24.0).collect();
    p.band(&xs.iter().map(|&x| (x, high(x))).collect::<Vec<_>>(), &xs.iter().map(|&x| (x, low(x))).collect::<Vec<_>>(), p.c.part);
    if ways == 1 {
        for k in 0..=6 {
            let x = l + (r - l) * k as f32 / 6.0;
            let edge = k == 0 || k == 6;
            p.line(&[(x, high(x)), (x, low(x))], if edge { 3.0 } else { 1.9 }, if edge { p.c.mark } else { p.c.path });
        }
        return;
    }
    for k in 0..=5 {
        let part = k as f32 / 5.0;
        let edge = k == 0 || k == 5;
        let line: Vec<_> = (0..=24)
            .map(|i| {
                let x = l - reach + (r - l + 2.0 * reach) * i as f32 / 24.0;
                let at = x.clamp(l, r);
                (x, high(at) + (low(at) - high(at)) * part)
            })
            .collect();
        p.line(&line, if edge { 3.0 } else { 1.9 }, if edge { p.c.mark } else { p.c.path });
    }
    if reach > 0.0 {
        p.size((r, 69.0), (r + reach, 69.0));
    }
    let x = (l + r) / 2.0;
    match ways {
        2 => p.arrow((x, 46.0), (x, 88.0), p.c.bad),
        3 => p.arrow((x, 88.0), (x, 46.0), p.c.bad),
        _ => {}
    }
}

// ---- Face ----

pub(crate) fn face_ends(p: &Pen<'_>, out: f32) {
    p.rect(30.0, 30.0, 78.0, 78.0, p.c.stock);
    p.rect(30.0, 30.0, 78.0, 38.0, p.c.part);
    let x = 108.0 + out - 14.0;
    p.line(&[(8.0, 52.0), (x, 52.0)], 2.0, p.c.path);
    p.mill(x, 52.0, 18.0);
    p.dashed((108.0, 14.0), (108.0, 124.0), p.c.mark);
    if out > 0.0 {
        p.size((108.0, 92.0), (x + 18.0, 92.0));
    }
}

fn face_way(p: &Pen<'_>, along: bool) {
    p.rect(14.0, 40.0, 110.0, 58.0, p.c.stock);
    if along {
        for k in 0..3 {
            let y = 50.0 + k as f32 * 19.0;
            p.arrow(if k % 2 == 0 { (20.0, y) } else { (118.0, y) }, if k % 2 == 0 { (118.0, y) } else { (20.0, y) }, p.c.on_light);
        }
    } else {
        for k in 0..6 {
            let x = 23.0 + k as f32 * 18.4;
            p.arrow(if k % 2 == 0 { (x, 45.0) } else { (x, 93.0) }, if k % 2 == 0 { (x, 93.0) } else { (x, 45.0) }, p.c.on_light);
        }
    }
}

fn face_outline(p: &Pen<'_>, whole: bool) {
    p.rect(10.0, 18.0, 118.0, 102.0, p.c.stock);
    let (l, t, r, b) = if whole { (4.0, 12.0, 134.0, 126.0) } else { (30.0, 40.0, 100.0, 94.0) };
    p.part(34.0, 44.0, 62.0, 46.0);
    let mut y = t + 8.0;
    while y < b {
        p.line(&[(l, y), (r, y)], 1.8, p.c.on_light);
        y += 13.0;
    }
    p.line(&[(l, t), (r, t), (r, b), (l, b), (l, t)], 2.4, p.c.mark);
}

// ---- Speeds and feeds ----

pub(crate) fn spin(p: &Pen<'_>, edge: bool) {
    let (x, y, r) = (69.0, 69.0, 36.0);
    p.mill(x, y, r);
    let ring = Pen::arc(x, y, r + 12.0, -70.0, 220.0);
    if edge {
        p.line(&Pen::arc(x, y, r, 0.0, 360.0), 3.4, p.c.mark);
        p.arrow((x + r, y + 4.0), (x + r, y + 54.0), p.c.mark);
    } else {
        p.curve_arrow(&ring, 3.0, p.c.mark);
    }
}

fn chip(p: &Pen<'_>, thick: f32) {
    let (x, y, r) = (52.0, 60.0, 34.0);
    p.rect(x, y, HALF, HALF, p.c.stock);
    p.rect(x, 0.0, r, y, p.c.ground);
    p.disc(x, y, r, p.c.ground, None);
    // One tooth's bite, between where the last one passed and where this one does.
    p.band(&Pen::arc(x, y, r, 90.0, 0.0), &Pen::arc(x + thick, y, r, 90.0, 0.0), p.c.mark);
    p.mill(x, y, r);
    p.arrow((20.0, 122.0), (50.0, 122.0), p.c.path);
}

fn feed_to(p: &Pen<'_>, down: bool) {
    p.rect(0.0, 78.0, HALF, HALF, p.c.stock);
    if down {
        p.rect(52.0, 77.0, 34.0, 17.0, p.c.ground);
        p.tool(End::Flat, 69.0, 94.0, 17.0, 40.0);
        p.arrow((104.0, 44.0), (104.0, 92.0), p.c.mark);
    } else {
        p.rect(0.0, 77.0, 66.0, 25.0, p.c.ground);
        p.tool(End::Flat, 52.0, 102.0, 17.0, 46.0);
        p.arrow((76.0, 64.0), (124.0, 64.0), p.c.mark);
    }
}

pub(crate) fn between(p: &Pen<'_>, stay: bool) {
    p.rect(0.0, 84.0, HALF, HALF, p.c.stock);
    p.rect(12.0, 83.0, 34.0, 27.0, p.c.ground);
    p.rect(92.0, 83.0, 34.0, 27.0, p.c.ground);
    if stay {
        p.rect(40.0, 83.0, 60.0, 27.0, p.c.ground);
        p.line(&[(29.0, 106.0), (100.0, 106.0)], 2.6, p.c.mark);
        p.tool(End::Flat, 29.0, 109.0, 13.0, 34.0);
        p.head((112.0, 106.0), (90.0, 106.0), p.c.mark);
    } else {
        p.line(&[(29.0, 40.0), (109.0, 40.0), (109.0, 98.0)], 2.6, p.c.mark);
        p.head((109.0, 106.0), (109.0, 80.0), p.c.mark);
        p.tool(End::Flat, 29.0, 109.0, 13.0, 34.0);
    }
}

fn coolant(p: &Pen<'_>, through: bool) {
    p.rect(0.0, 104.0, HALF, HALF, p.c.stock);
    p.tool(End::Flat, 69.0, 104.0, 17.0, 46.0);
    let blue = p.c.tool_light;
    if through {
        for x in [-26.0, -12.0, 12.0, 26.0] {
            p.line(&[(69.0 + x * 0.3, 100.0), (69.0 + x * 1.8, 96.0 - x.abs() * 0.1), (69.0 + x * 2.3, 104.0)], 2.6, blue);
        }
        p.line(&[(69.0, 0.0), (69.0, 102.0)], 4.0, blue);
    } else {
        for s in [-1.0, 1.0] {
            for k in 0..3 {
                let k = k as f32 * 6.0;
                p.line(&[(69.0 + s * 62.0, 30.0 + k * 1.4), (69.0 + s * 22.0, 88.0 + k)], 2.6, blue);
            }
            p.convex(&[(69.0 + s * 70.0, 18.0), (69.0 + s * 56.0, 26.0), (69.0 + s * 62.0, 44.0), (69.0 + s * 76.0, 38.0)], p.c.shank_dark, None);
        }
    }
}

// ---- Probing ----

pub(crate) fn stylus(p: &Pen<'_>, x: f32, tip: f32) {
    let c = p.c;
    p.convex(
        &[(x - 13.0, -4.0), (x + 13.0, -4.0), (x + 13.0, tip - 58.0), (x + 5.0, tip - 48.0), (x - 5.0, tip - 48.0), (x - 13.0, tip - 58.0)],
        c.holder,
        Some(c.shank_dark),
    );
    p.line(&[(x, tip - 48.0), (x, tip - 8.0)], 3.0, c.shank);
    p.disc(x, tip - 6.0, 6.0, c.bad, Some((1.2, c.shank)));
}

fn probe_clear(p: &Pen<'_>, far: bool) {
    let out = if far { 40.0 } else { 14.0 };
    p.part(-3.0, 64.0, 57.0, 80.0);
    stylus(p, 54.0 + out + 6.0, 92.0);
    p.size((54.0, 106.0), (54.0 + out, 106.0));
}

fn probe_deep(p: &Pen<'_>, deep: f32) {
    p.part(-3.0, 60.0, 67.0, 80.0);
    stylus(p, 71.0, 60.0 + deep);
    p.dashed((64.0, 60.0), (126.0, 60.0), p.c.path);
    p.dashed((78.0, 60.0 + deep), (126.0, 60.0 + deep), p.c.mark);
    p.size((110.0, 60.0), (110.0, 60.0 + deep));
}

pub(crate) fn probe_past(p: &Pen<'_>) {
    p.part(66.0, 60.0, 80.0, 90.0);
    p.dashed((66.0, 20.0), (66.0, 134.0), p.c.path);
    stylus(p, 30.0, 96.0);
    p.arrow((40.0, 90.0), (64.0, 90.0), p.c.mark);
    p.dashed((90.0, 40.0), (90.0, 134.0), p.c.mark);
    p.size((66.0, 118.0), (90.0, 118.0));
}

pub(crate) fn tolerance_zone(p: &Pen<'_>, ok: bool) {
    p.rect(0.0, 48.0, HALF, 42.0, p.c.good.gamma_multiply(0.35));
    p.dashed((0.0, 48.0), (HALF, 48.0), p.c.mark);
    p.dashed((0.0, 90.0), (HALF, 90.0), p.c.mark);
    p.line(&[(0.0, 69.0), (HALF, 69.0)], 1.5, p.c.path);
    p.size((22.0, 48.0), (22.0, 69.0));
    let y = if ok { 60.0 } else { 108.0 };
    p.disc(84.0, y, 7.0, if ok { p.c.good } else { p.c.bad }, Some((1.4, p.c.path)));
    if ok { p.tick(110.0, y) } else { p.cross(110.0, y) }
}

fn work_zero(p: &Pen<'_>) {
    p.part(40.0, 40.0, 80.0, 74.0);
    stylus_top(p, 28.0, 72.0);
    stylus_top(p, 78.0, 126.0);
    p.arrow((40.0, 114.0), (92.0, 114.0), p.c.bad);
    p.arrow((40.0, 114.0), (40.0, 62.0), p.c.good);
    p.disc(40.0, 114.0, 5.0, p.c.mark, Some((1.4, p.c.path)));
}

fn stylus_top(p: &Pen<'_>, x: f32, y: f32) {
    p.disc(x, y, 8.0, p.c.bad, Some((1.4, p.c.shank)));
}

pub(crate) fn probe_kinds(p: &Pen<'_>, hole: bool) {
    if hole {
        p.part(14.0, 14.0, 110.0, 110.0);
        p.disc(69.0, 69.0, 38.0, p.c.ground, Some((1.4, p.c.part_edge)));
    } else {
        p.disc(69.0, 69.0, 32.0, p.c.part, Some((1.4, p.c.part_edge)));
    }
    for (x, y) in [(1.0, 0.0), (-1.0, 0.0), (0.0, 1.0), (0.0, -1.0)] {
        let (a, b) = if hole { (4.0, 21.0) } else { (66.0, 49.0) };
        p.arrow((69.0 + x * a, 69.0 + y * a), (69.0 + x * b, 69.0 + y * b), p.c.mark);
        stylus_top(p, 69.0 + x * if hole { 30.0 } else { 40.0 }, 69.0 + y * if hole { 30.0 } else { 40.0 });
    }
}

pub(crate) fn drill_down(p: &Pen<'_>) {
    drill(p, 86.0, false);
    p.arrow((100.0, 18.0), (100.0, 80.0), p.c.mark);
}

fn bore_past(p: &Pen<'_>, past: f32) {
    let (top, bottom, l, r) = (34.0, 100.0, 40.0, 98.0);
    p.rect(0.0, top, HALF, bottom - top, p.c.part);
    p.rect(l, top - 1.0, r - l, HALF, p.c.ground);
    p.tool(End::Flat, r - 15.0, bottom + past, 15.0, 52.0);
    p.dashed((0.0, bottom), (HALF, bottom), p.c.mark);
    if past > 0.0 {
        p.size((114.0, bottom), (114.0, bottom + past));
    }
}

/// What a boundary holds the tool to: the part, the stock or a picked loop.
fn boundary(p: &Pen<'_>, what: u8) {
    p.rect(10.0, 26.0, 70.0, 86.0, p.c.stock);
    p.part(24.0, 44.0, 42.0, 50.0);
    let (l, t, r, b) = match what {
        0 => (18.0, 38.0, 72.0, 100.0),
        1 => (8.0, 24.0, 82.0, 114.0),
        _ => (32.0, 52.0, 58.0, 78.0),
    };
    p.line(&[(l, t), (r, t), (r, b), (l, b), (l, t)], 2.8, p.c.mark);
}

fn box_around(p: &Pen<'_>, whole: bool) {
    p.part(20.0, 30.0, 98.0, 78.0);
    p.rect(66.0, 44.0, 36.0, 30.0, if whole { p.c.part_deep } else { p.c.part_edge });
    let (l, t, r, b) = if whole { (14.0, 24.0, 124.0, 114.0) } else { (60.0, 38.0, 108.0, 80.0) };
    p.line(&[(l, t), (r, t), (r, b), (l, b), (l, t)], 2.6, p.c.mark);
}

fn finish_again(p: &Pen<'_>, twice: bool) {
    let (r, wall) = (17.0, 50.0);
    p.rect(0.0, 0.0, HALF, wall, p.c.part);
    p.line(&[(0.0, wall), (HALF, wall)], 1.4, p.c.part_edge);
    p.arrow((12.0, wall + r), (128.0, wall + r), p.c.path);
    if twice {
        p.arrow((12.0, wall + r + 9.0), (128.0, wall + r + 9.0), p.c.mark);
    }
    p.mill(74.0, wall + r, r);
    p.word(74.0, 112.0, if twice { "2x" } else { "1x" }, p.c.path);
}

fn thread_place(p: &Pen<'_>, outside: bool) {
    if outside {
        p.part(38.0, 30.0, 40.0, 130.0);
        for k in 0..12 {
            let y = 32.0 + k as f32 * 9.0;
            p.line(&[(38.0, y + 4.0), (78.0, y)], 2.2, p.c.mark);
        }
    } else {
        thread(p, 14.0, 9.0, 9);
    }
    let x = if outside { 92.0 } else { 80.0 };
    p.tool(End::Flat, x, 90.0, 13.0, 40.0);
}

fn thread_reach(p: &Pen<'_>, top: bool, bottom: bool) {
    let (l, r, y, end) = (112.0, 168.0, 30.0, 112.0);
    p.rect(0.0, y, WIDTH, HALF, p.c.part);
    p.rect(l, y - 1.0, r - l, HALF, p.c.ground);
    for k in 0..6 {
        let at = y + 8.0 + k as f32 * 13.0;
        for (x, out) in [(l, -9.0), (r, 9.0)] {
            p.convex(&[(x, at - 6.0), (x + out, at), (x, at + 6.0)], p.c.ground, None);
            p.line(&[(x, at - 6.0), (x + out, at), (x, at + 6.0)], 1.4, p.c.part_edge);
        }
    }
    for (on, at) in [(top, y), (bottom, end)] {
        let c = if on { p.c.mark } else { p.c.shank_dark };
        p.line(&[(60.0, at), (220.0, at)], if on { 2.8 } else { 1.4 }, c);
    }
    p.size((206.0, y), (206.0, end));
}

fn picked_side(p: &Pen<'_>, which: i8) {
    let (wall, r) = (44.0, 14.0);
    p.rect(0.0, 0.0, wall, HALF, p.c.part);
    p.line(&[(wall, 0.0), (wall, HALF)], 2.8, p.c.mark);
    let x = wall + f32::from(which) * r;
    p.line(&[(x, 0.0), (x, HALF)], 1.7, p.c.path);
    p.mill(x, 72.0, r);
}

fn corner(p: &Pen<'_>, even: bool) {
    p.rect(0.0, 0.0, HALF, HALF, p.c.part);
    p.rect(20.0, 20.0, HALF, HALF, p.c.ground);
    p.line(&[(20.0, HALF), (20.0, 20.0), (HALF, 20.0)], 1.4, p.c.part_edge);
    for k in 0..4 {
        let o = 36.0 + k as f32 * 13.0;
        let r = if even { 40.0 - k as f32 * 4.0 } else { 8.0 };
        let mut pts = vec![(o, HALF)];
        pts.extend(Pen::arc(o + r, o + r, r, 180.0, 270.0));
        pts.push((HALF, o));
        p.line(&pts, 1.9, if k == 0 { p.c.mark } else { p.c.path });
    }
    p.mill(47.0, 47.0, 17.0);
}

fn faster(p: &Pen<'_>, on: bool) {
    let wall = 60.0;
    p.rect(0.0, 0.0, HALF, wall, p.c.stock);
    p.rect(0.0, wall - 1.0, HALF, 5.0, p.c.stock);
    p.rect(0.0, wall - 1.0, 52.0, 6.0, p.c.ground);
    p.mill(52.0, wall + 22.0, 23.0);
    let n = if on { 3 } else { 1 };
    for k in 0..n {
        let x = 84.0 + k as f32 * 14.0;
        p.line(&[(x, wall + 12.0), (x + 9.0, wall + 22.0), (x, wall + 32.0)], 4.0, p.c.mark);
    }
}

fn tilt(p: &Pen<'_>, on: bool) {
    p.convex(&[(10.0, 122.0), (10.0, 104.0), (76.0, 60.0), (128.0, 60.0), (128.0, 122.0)], p.c.part, Some(p.c.part_edge));
    let (x, y) = if on { (43.0, 82.0) } else { (102.0, 60.0) };
    let (dx, dy) = if on { (-0.555, -0.832) } else { (0.0, -1.0) };
    let at = |along: f32, side: f32| (x + dx * along - dy * side, y + dy * along + dx * side);
    p.convex(&[at(30.0, -11.0), at(80.0, -11.0), at(80.0, 11.0), at(30.0, 11.0)], p.c.shank, Some(p.c.shank_dark));
    p.convex(&[at(0.0, -11.0), at(32.0, -11.0), at(32.0, 11.0), at(0.0, 11.0)], p.c.tool, Some(p.c.tool_light));
    if on {
        p.line(&[(10.0, 104.0), (76.0, 60.0)], 3.4, p.c.mark);
    } else {
        p.line(&[(76.0, 60.0), (128.0, 60.0)], 3.4, p.c.mark);
    }
}

pub(crate) fn cycle(p: &Pen<'_>, what: u8) {
    p.rect(0.0, 46.0, HALF, 70.0, p.c.part);
    p.rect(29.0, 45.0, 32.0, 56.0, p.c.ground);
    let path = |pts: &[(f32, f32)], c| p.curve_arrow(pts, 2.4, c);
    match what {
        0 => {
            path(&[(39.0, 14.0), (39.0, 98.0)], p.c.mark);
            path(&[(51.0, 98.0), (51.0, 14.0)], p.c.path);
        }
        1 => {
            for (x, y) in [(35.0, 64.0), (44.0, 81.0), (53.0, 98.0)] {
                path(&[(x, 32.0), (x, y)], p.c.mark);
            }
            path(&[(66.0, 60.0), (66.0, 18.0)], p.c.path);
        }
        _ => {
            for k in 0..5 {
                let y = 50.0 + k as f32 * 10.0;
                for (x, o) in [(29.0, -6.0), (61.0, 6.0)] {
                    p.line(&[(x, y), (x + o, y + 5.0), (x, y + 10.0)], 1.8, p.c.mark);
                }
            }
            path(&[(39.0, 14.0), (39.0, 98.0)], p.c.mark);
            path(&[(51.0, 98.0), (51.0, 14.0)], p.c.mark);
        }
    }
}

fn follow_line(p: &Pen<'_>, outline: bool) {
    p.convex(&[(28.0, 28.0), (110.0, 28.0), (110.0, 84.0), (84.0, 110.0), (28.0, 110.0)], p.c.part, Some(p.c.part_edge));
    let whole = [(28.0, 28.0), (110.0, 28.0), (110.0, 84.0), (84.0, 110.0), (28.0, 110.0), (28.0, 28.0)];
    let edges: &[(f32, f32)] = if outline { &whole } else { &whole[1..4] };
    p.line(edges, 4.0, p.c.mark);
}

fn from_outside(p: &Pen<'_>, outside: bool) {
    p.rect(8.0, 8.0, 122.0, 122.0, p.c.stock);
    let rings: &[f32] = if outside { &[0.0, 12.0, 24.0] } else { &[46.0, 56.0] };
    if outside {
        p.part(40.0, 40.0, 58.0, 58.0);
    } else {
        p.part(8.0, 8.0, 122.0, 122.0);
        p.block(38.0, 38.0, 62.0, 62.0, p.c.stock, p.c.stock_edge);
    }
    for &i in rings {
        let r = Rect::from_two_pos(p.pt(i + 2.0, i + 2.0), p.pt(HALF - i - 2.0, HALF - i - 2.0));
        p.p.rect_stroke(r, CornerRadius::same((8.0 * p.scale) as u8), p.stroke(2.0, p.c.on_light), StrokeKind::Middle);
    }
    if outside {
        p.arrow((2.0, 128.0), (28.0, 104.0), p.c.mark);
    } else {
        p.disc(69.0, 69.0, 5.0, p.c.mark, None);
    }
}

fn trim(p: &Pen<'_>, on: bool) {
    p.rect(0.0, 0.0, HALF, 34.0, p.c.part);
    p.rect(60.0, 34.0, HALF, 78.0, p.c.stock);
    p.line(&[(4.0, 44.0), (134.0, 44.0)], 2.2, p.c.on_light);
    p.line(&[(4.0, 44.0), (60.0, 44.0)], 2.2, p.c.path);
    for y in [64.0, 84.0, 104.0] {
        p.line(&[(62.0, y), (134.0, y)], 2.2, p.c.on_light);
        if !on {
            p.line(&[(4.0, y), (60.0, y)], 2.2, p.c.bad);
        } else {
            p.line(&[(50.0, y), (62.0, y)], 2.2, p.c.mark);
        }
    }
}

fn corners(p: &Pen<'_>, sharp: bool) {
    p.part(8.0, 16.0, 122.0, 106.0);
    let mut pts = vec![(44.0, 100.0)];
    if sharp {
        pts.push((44.0, 40.0));
    } else {
        pts.extend(Pen::arc(66.0, 62.0, 22.0, 180.0, 270.0));
    }
    pts.push((98.0, 40.0));
    p.line(&pts, 9.0, p.c.on_light);
    p.disc(if sharp { 44.0 } else { 51.0 }, if sharp { 40.0 } else { 46.0 }, 16.0, Color32::TRANSPARENT, Some((2.6, p.c.mark)));
}

fn text_box(p: &Pen<'_>) {
    p.part(8.0, 16.0, 264.0, 106.0);
    p.word(140.0, 69.0, "OP50", p.c.on_light);
    p.line(&[(112.0, 56.0), (168.0, 56.0), (168.0, 82.0), (112.0, 82.0), (112.0, 56.0)], 2.2, p.c.mark);
    p.dashed((8.0, 69.0), (108.0, 69.0), p.c.path);
    p.dashed((140.0, 16.0), (140.0, 54.0), p.c.path);
    p.disc(112.0, 82.0, 4.5, p.c.mark, None);
}

fn tab_spots(p: &Pen<'_>, picked: bool) {
    tabs_above(p, 0);
    let spots: &[(f32, f32, f32, f32)] = if picked {
        &[(34.0, 16.0, 16.0, 13.0), (54.0, 16.0, 16.0, 13.0), (109.0, 88.0, 13.0, 16.0)]
    } else {
        &[(60.0, 16.0, 18.0, 13.0), (60.0, 109.0, 18.0, 13.0), (16.0, 60.0, 13.0, 18.0), (109.0, 60.0, 13.0, 18.0)]
    };
    for &(x, y, w, h) in spots {
        p.rect(x, y, w, h, p.c.mark);
    }
}

pub(crate) fn below_edge(p: &Pen<'_>, down: f32) {
    p.rect(0.0, 62.0, 66.0, HALF, p.c.part);
    p.disc(66.0, 62.0, 4.5, p.c.path, None);
    p.tool(End::Flat, 84.0, 62.0 + down, 18.0, 46.0);
    p.dashed((66.0, 62.0), (HALF, 62.0), p.c.path);
    if down > 0.0 {
        p.size((118.0, 62.0), (118.0, 62.0 + down));
    }
}

fn touch(p: &Pen<'_>, what: u8) {
    match what {
        0 => p.part(8.0, 60.0, 46.0, 56.0),
        1 => p.stock(8.0, 60.0, 46.0, 56.0),
        _ => p.vise(8.0, 60.0, 46.0, 56.0),
    }
    stylus(p, 70.0, 92.0);
    p.arrow((86.0, 86.0), (76.0, 86.0), p.c.mark);
}

pub(crate) const SMALL: &str = "ui.cam_pic.small";
pub(crate) const BIG: &str = "ui.cam_pic.big";
pub(crate) const OFF: &str = "ui.cam_pic.off";
pub(crate) const ON: &str = "ui.cam_pic.on";

const LEAVE: Picture = Picture::Two([("ui.cam_pic.to_size", |p| leave(p, 0.0, 0.0)), ("ui.cam_pic.stock_left", |p| leave(p, 11.0, 11.0))]);
const HEIGHT_TOP: Picture = Picture::One(|p| heights(p, Height::Top, End::Flat));
const HEIGHT_BOTTOM: Picture = Picture::One(|p| heights(p, Height::Bottom, End::Flat));
pub(crate) const SAME_SIZE: Picture = Picture::Two([
    ("ui.cam_pic.click_one", |p| plate(p, [false, false, true, false, false], Some(2))),
    ("ui.cam_pic.all_that_size", |p| plate(p, [true, true, true, true, false], None)),
]);
pub(crate) const FIXTURES: Picture =
    Picture::Two([("ui.cam_pic.beside_it", |p| beside_vise(p, 22.0)), ("ui.cam_pic.over_it", |p| over_vise(p, 22.0))]);
const CLIMB: Picture = Picture::Two([("ui.cam_pic.climb", |p| way(p, true)), ("ui.cam_pic.conventional", |p| way(p, false))]);
const BLEND: Picture =
    Picture::Two([("ui.cam_pic.to_the_edge", |p| blend(p, 30.0, 108.0, 0.0, 0)), ("ui.cam_pic.past_the_edge", |p| blend(p, 30.0, 108.0, 20.0, 0))]);
const LIMIT_BOX: Picture = Picture::Two([(SMALL, |p| limit_box(p, 8.0, false)), (BIG, |p| limit_box(p, 26.0, false))]);
const LIMIT_LOOP: Picture = Picture::Two([("ui.cam_pic.on_the_line", |p| limit_loop(p, 0.0)), ("ui.cam_pic.moved_out", |p| limit_loop(p, 16.0))]);
const SLOPE_TO: Picture = Picture::Two([("60", |p| slopes(p, [false, true, false])), ("90", |p| slopes(p, [false, true, true]))]);
const SLOPES: Picture = Picture::Two([("0 - 30", |p| slopes(p, [true, false, false])), ("85 - 90", |p| slopes(p, [false, false, true]))]);
const SLOPE: Picture = Picture::Two([("ui.cam_pic.steep", |p| slope(p, 52.0, 200.0)), ("ui.cam_pic.shallow", |p| slope(p, 0.0, 52.0))]);
const BLEND_TWO: Picture = Picture::One(|p| blend(p, 46.0, 234.0, 0.0, 0));
const FLOW: Picture = Picture::Two([("ui.cam_pic.along", |p| flow(p, true)), ("ui.cam_pic.across", |p| flow(p, false))]);
const LIMIT_LINE: Picture = Picture::Two([("ui.cam_pic.click_edge", |p| limit_pick(p, false)), ("ui.cam_pic.whole_loop", |p| limit_pick(p, true))]);
const TILT: Picture = Picture::Two([("ui.cam_pic.straight_down", |p| tilt(p, false)), ("ui.cam_pic.square_to_face", |p| tilt(p, true))]);
const TIP_OFFSET: Picture = Picture::Two([("ui.cam_pic.tip_cuts", |p| tip_offset(p, 0.0)), ("ui.cam_pic.side_cuts", |p| tip_offset(p, 14.0))]);

/// The picture each hover text shows, by the text's message key (sorted).
pub(crate) const PICTURES: &[(&str, Picture)] = &[
    ("ui.cam_op_tip_angle", Picture::Two([("0°", |p| letter_angle(p, 0.0)), ("30°", |p| letter_angle(p, 30.0))])),
    (
        "ui.cam_op_tip_axial_offset",
        Picture::Two([("ui.cam_pic.on_the_line", |p| below_edge(p, 0.0)), ("ui.cam_pic.below_it", |p| below_edge(p, 30.0))]),
    ),
    ("ui.cam_op_tip_axial_stock", Picture::Two([("ui.cam_pic.to_size", |p| leave(p, 0.0, 0.0)), ("ui.cam_pic.stock_left", |p| leave(p, 0.0, 12.0))])),
    ("ui.cam_op_tip_axis", TILT),
    ("ui.cam_op_tip_axis_angles", TILT),
    ("ui.cam_op_tip_between_passes", Picture::Two([("ui.cam_pic.stay_down", |p| between(p, true)), ("ui.cam_pic.lift", |p| between(p, false))])),
    ("ui.cam_op_tip_blend_band", Picture::Two([(SMALL, |p| blend_band(p, 1)), (BIG, |p| blend_band(p, 4))])),
    ("ui.cam_op_tip_blend_curve", BLEND_TWO),
    ("ui.cam_op_tip_blend_extension", BLEND),
    ("ui.cam_op_tip_blend_from", BLEND_TWO),
    ("ui.cam_op_tip_blend_order_curves", Picture::Two([("1 - 2", |p| blend(p, 30.0, 108.0, 0.0, 2)), ("2 - 1", |p| blend(p, 30.0, 108.0, 0.0, 3))])),
    ("ui.cam_op_tip_blend_turned", Picture::Two([(OFF, |p| blend(p, 30.0, 108.0, 0.0, 0)), (ON, |p| blend(p, 30.0, 108.0, 0.0, 1))])),
    ("ui.cam_op_tip_bore_bottom", HEIGHT_BOTTOM),
    ("ui.cam_op_tip_bore_direction", CLIMB),
    (
        "ui.cam_op_tip_bore_finish",
        Picture::Two([("ui.cam_pic.none", |p| turns_at_bottom(p, false)), ("ui.cam_pic.one_turn", |p| turns_at_bottom(p, true))]),
    ),
    ("ui.cam_op_tip_bore_on", Picture::Two([("ui.cam_pic.hole", |p| helix(p, 24.0, false)), ("ui.cam_pic.boss", |p| helix(p, 24.0, true))])),
    ("ui.cam_op_tip_bore_passes", Picture::Two([("1", |p| passes_in_bore(p, 1)), ("3", |p| passes_in_bore(p, 3))])),
    ("ui.cam_op_tip_bore_pitch", Picture::Two([(SMALL, |p| helix(p, 12.0, false)), (BIG, |p| helix(p, 32.0, false))])),
    ("ui.cam_op_tip_bore_through", Picture::Two([("ui.cam_pic.at_bottom", |p| bore_past(p, 0.0)), ("ui.cam_pic.past_it", |p| bore_past(p, 20.0))])),
    ("ui.cam_op_tip_both_ways", Picture::Two([("ui.cam_pic.one_way", |p| both_ways(p, false)), ("ui.cam_pic.both_ways", |p| both_ways(p, true))])),
    (
        "ui.cam_op_tip_both_ways_open",
        Picture::Two([("ui.cam_pic.one_way", |p| both_ways(p, false)), ("ui.cam_pic.both_ways", |p| both_ways(p, true))]),
    ),
    ("ui.cam_op_tip_bottom", HEIGHT_BOTTOM),
    (
        "ui.cam_op_tip_boundary",
        Picture::Three([
            ("ui.cam_pic.the_part", |p| boundary(p, 0)),
            ("ui.cam_pic.the_stock", |p| boundary(p, 1)),
            ("ui.cam_pic.picked", |p| boundary(p, 2)),
        ]),
    ),
    ("ui.cam_op_tip_box_around", Picture::Two([("ui.cam_pic.the_part", |p| box_around(p, true)), ("ui.cam_pic.the_face", |p| box_around(p, false))])),
    (
        "ui.cam_op_tip_break_through",
        Picture::Two([("ui.cam_pic.at_bottom", |p| tip_through(p, false)), ("ui.cam_pic.past_it", |p| tip_through(p, true))]),
    ),
    ("ui.cam_op_tip_cap_holes", Picture::Two([(OFF, |p| over_hole(p, false)), (ON, |p| over_hole(p, true))])),
    ("ui.cam_op_tip_chamfer_lead_radius", Picture::Two([("ui.cam_pic.straight_in", |p| lead(p, 0.0)), ("ui.cam_pic.rolls_on", |p| lead(p, 34.0))])),
    ("ui.cam_op_tip_chamfer_width", Picture::Two([(SMALL, |p| chamfer(p, 10.0)), (BIG, |p| chamfer(p, 28.0))])),
    ("ui.cam_op_tip_chip_rev", Picture::Two([(SMALL, |p| chip(p, 5.0)), (BIG, |p| chip(p, 14.0))])),
    ("ui.cam_op_tip_chip_tooth", Picture::Two([(SMALL, |p| chip(p, 5.0)), (BIG, |p| chip(p, 14.0))])),
    ("ui.cam_op_tip_circle_around", Picture::Two([(SMALL, |p| limit_circle(p, 3.0)), (BIG, |p| limit_circle(p, 24.0))])),
    ("ui.cam_op_tip_clearance", Picture::One(|p| heights(p, Height::Clearance, End::Flat))),
    ("ui.cam_op_tip_compensation", Picture::Two([("ui.cam_pic.computer", |p| comp(p, false)), ("ui.cam_pic.wear", |p| comp(p, true))])),
    ("ui.cam_op_tip_coolant", Picture::Two([("ui.cam_pic.flood", |p| coolant(p, false)), ("ui.cam_pic.through_tool", |p| coolant(p, true))])),
    ("ui.cam_op_tip_cover_undrilled", Picture::Two([(OFF, |p| over_hole(p, false)), (ON, |p| over_hole(p, true))])),
    ("ui.cam_op_tip_cusp", Picture::Two([(SMALL, |p| cusps(p, 16.0)), (BIG, |p| cusps(p, 42.0))])),
    ("ui.cam_op_tip_cusp_walls", Picture::Two([(SMALL, |p| cusps_on_wall(p, 13.0)), (BIG, |p| cusps_on_wall(p, 32.0))])),
    ("ui.cam_op_tip_cut_direction", CLIMB),
    ("ui.cam_op_tip_cut_to_size", LEAVE),
    ("ui.cam_op_tip_cutting_feed", Picture::Two([("ui.cam_pic.cutting", |p| feed_to(p, false)), ("ui.cam_pic.down", |p| feed_to(p, true))])),
    (
        "ui.cam_op_tip_cycle",
        Picture::Three([("ui.cam_pic.drill", |p| cycle(p, 0)), ("ui.cam_pic.peck", |p| cycle(p, 1)), ("ui.cam_pic.tap", |p| cycle(p, 2))]),
    ),
    ("ui.cam_op_tip_depth", Picture::Two([(SMALL, |p| letter_depth(p, 9.0)), (BIG, |p| letter_depth(p, 24.0))])),
    ("ui.cam_op_tip_direction", CLIMB),
    ("ui.cam_op_tip_drill_feed", Picture::One(|p| drill_down(&p.middle()))),
    ("ui.cam_op_tip_drill_feed_height", Picture::One(|p| heights(p, Height::Feed, End::Drill))),
    ("ui.cam_op_tip_drill_to", Picture::Two([("ui.cam_pic.the_part", |p| drill_past(p, false)), ("ui.cam_pic.the_stock", |p| drill_past(p, true))])),
    ("ui.cam_op_tip_dwell", Picture::One(|p| dwell(&p.middle()))),
    ("ui.cam_op_tip_engrave_clearance", Picture::One(|p| heights(p, Height::Retract, End::Point))),
    ("ui.cam_op_tip_face_direction", Picture::Two([("ui.cam_pic.along", |p| face_way(p, true)), ("ui.cam_pic.across", |p| face_way(p, false))])),
    ("ui.cam_op_tip_face_ends", Picture::Two([(SMALL, |p| face_ends(p, 4.0)), (BIG, |p| face_ends(p, 24.0))])),
    ("ui.cam_op_tip_face_offset", LIMIT_BOX),
    (
        "ui.cam_op_tip_face_outline",
        Picture::Two([("ui.cam_pic.the_stock", |p| face_outline(p, true)), ("ui.cam_pic.the_face", |p| face_outline(p, false))]),
    ),
    (
        "ui.cam_op_tip_finish_depth",
        Picture::Two([("ui.cam_pic.none", |p| finish_depth(p, false)), ("ui.cam_pic.last_cut", |p| finish_depth(p, true))]),
    ),
    ("ui.cam_op_tip_finish_passes", Picture::Two([("1", |p| passes(p, 1)), ("3", |p| passes(p, 3))])),
    ("ui.cam_op_tip_finish_stepover", Picture::Two([(SMALL, |p| stepover(p, 9.0)), (BIG, |p| stepover(p, 34.0))])),
    ("ui.cam_op_tip_fixture_floor", Picture::Two([(SMALL, |p| over_vise(p, 7.0)), (BIG, |p| over_vise(p, 34.0))])),
    ("ui.cam_op_tip_fixture_wall", Picture::Two([(SMALL, |p| beside_vise(p, 7.0)), (BIG, |p| beside_vise(p, 34.0))])),
    ("ui.cam_op_tip_fixture_wall_floor", FIXTURES),
    ("ui.cam_op_tip_flats", Picture::Two([(OFF, |p| flats(p, false)), (ON, |p| flats(p, true))])),
    ("ui.cam_op_tip_flow_along", FLOW),
    ("ui.cam_op_tip_flow_stepover", Picture::Two([(SMALL, |p| stepover(p, 9.0)), (BIG, |p| stepover(p, 34.0))])),
    ("ui.cam_op_tip_follow", Picture::Two([("ui.cam_pic.edges", |p| follow_line(p, false)), ("ui.cam_pic.outline", |p| follow_line(p, true))])),
    ("ui.cam_op_tip_from_outside", Picture::Two([(OFF, |p| from_outside(p, false)), (ON, |p| from_outside(p, true))])),
    (
        "ui.cam_op_tip_group_clearance",
        Picture::Two([("ui.cam_pic.keep_off", |p| keep_off(p, false)), ("ui.cam_pic.ride_over", |p| keep_off(p, true))]),
    ),
    ("ui.cam_op_tip_group_offset", Picture::One(|p| keep_off(&p.middle(), true))),
    ("ui.cam_op_tip_group_role", Picture::Two([("ui.cam_pic.keep_off", |p| keep_off(p, false)), ("ui.cam_pic.ride_over", |p| keep_off(p, true))])),
    ("ui.cam_op_tip_group_stock", LEAVE),
    ("ui.cam_op_tip_hand", Picture::Two([("ui.cam_pic.right_hand", |p| screw(p, true, 1)), ("ui.cam_pic.left_hand", |p| screw(p, false, 1))])),
    ("ui.cam_op_tip_heavy_bite", Picture::Two([("ui.cam_pic.slow_feed", |p| corner(p, false)), ("ui.cam_pic.even_bite", |p| corner(p, true))])),
    ("ui.cam_op_tip_hole_chamfer", Picture::Two([(OFF, |p| hole_edge(p, 0.0, false)), (ON, |p| hole_edge(p, 15.0, false))])),
    (
        "ui.cam_op_tip_hole_chamfer_by",
        Picture::Two([("ui.cam_pic.width", |p| hole_edge(p, 20.0, false)), ("ui.cam_pic.across", |p| hole_edge(p, 20.0, true))]),
    ),
    (
        "ui.cam_op_tip_hole_chamfer_size",
        Picture::Two([("ui.cam_pic.width", |p| hole_edge(p, 20.0, false)), ("ui.cam_pic.across", |p| hole_edge(p, 20.0, true))]),
    ),
    (
        "ui.cam_op_tip_hole_range",
        Picture::Two([
            ("ui.cam_pic.one_size", |p| plate(p, [true, true, true, true, false], None)),
            ("ui.cam_pic.both_sizes", |p| plate(p, [true; 5], None)),
        ]),
    ),
    ("ui.cam_op_tip_lead_radius", Picture::Two([("ui.cam_pic.straight_in", |p| lead(p, 0.0)), ("ui.cam_pic.rolls_on", |p| lead(p, 34.0))])),
    ("ui.cam_op_tip_letter_height", Picture::Two([(SMALL, |p| letters(p, 26.0)), (BIG, |p| letters(p, 60.0))])),
    ("ui.cam_op_tip_light_cuts", Picture::Two([(OFF, |p| faster(p, false)), (ON, |p| faster(p, true))])),
    ("ui.cam_op_tip_limit_by", Picture::Two([("ui.cam_pic.contact", |p| limit_by(p, true)), ("ui.cam_pic.center", |p| limit_by(p, false))])),
    ("ui.cam_op_tip_limit_chain", LIMIT_LINE),
    ("ui.cam_op_tip_limit_offset", LIMIT_BOX),
    ("ui.cam_op_tip_limit_offset_circle", Picture::Two([(SMALL, |p| limit_circle(p, 3.0)), (BIG, |p| limit_circle(p, 24.0))])),
    ("ui.cam_op_tip_limit_offset_loop", LIMIT_LOOP),
    ("ui.cam_op_tip_limit_side", Picture::Two([(SMALL, |p| limit_box(p, 8.0, true)), (BIG, |p| limit_box(p, 30.0, true))])),
    ("ui.cam_op_tip_limit_sketch", LIMIT_LINE),
    ("ui.cam_op_tip_major", Picture::Two([(SMALL, |p| thread(p, 18.0, 7.0, 1)), (BIG, |p| thread(p, 18.0, 17.0, 1))])),
    ("ui.cam_op_tip_offset", TIP_OFFSET),
    ("ui.cam_op_tip_optimal_load", Picture::Two([(SMALL, |p| bite(p, 8.0)), (BIG, |p| bite(p, 34.0))])),
    ("ui.cam_op_tip_overlap", Picture::Two([(OFF, |p| past_start(p, 0.0)), (ON, |p| past_start(p, 32.0))])),
    ("ui.cam_op_tip_overtravel", Picture::One(|p| probe_past(&p.middle()))),
    ("ui.cam_op_tip_parallel_angle", Picture::Two([("0°", |p| rows_at(p, 0.0)), ("45°", |p| rows_at(p, 45.0))])),
    ("ui.cam_op_tip_peck", Picture::Two([(SMALL, |p| peck(p, 15.0)), (BIG, |p| peck(p, 30.0))])),
    ("ui.cam_op_tip_pitch", Picture::Two([(SMALL, |p| thread(p, 13.0, 10.0, 0)), (BIG, |p| thread(p, 25.0, 16.0, 0))])),
    ("ui.cam_op_tip_plunge_feed", Picture::Two([("ui.cam_pic.cutting", |p| feed_to(p, false)), ("ui.cam_pic.down", |p| feed_to(p, true))])),
    ("ui.cam_op_tip_probe_clearance", Picture::Two([(SMALL, |p| probe_clear(p, false)), (BIG, |p| probe_clear(p, true))])),
    ("ui.cam_op_tip_probe_depth", Picture::Two([(SMALL, |p| probe_deep(p, 20.0)), (BIG, |p| probe_deep(p, 52.0))])),
    ("ui.cam_op_tip_probe_depth_value", Picture::Two([(SMALL, |p| probe_deep(p, 20.0)), (BIG, |p| probe_deep(p, 52.0))])),
    ("ui.cam_op_tip_probe_offset", Picture::One(|p| work_zero(&p.middle()))),
    (
        "ui.cam_op_tip_probe_on",
        Picture::Three([("ui.cam_pic.the_part", |p| touch(p, 0)), ("ui.cam_pic.the_stock", |p| touch(p, 1)), ("ui.cam_pic.vise", |p| touch(p, 2))]),
    ),
    ("ui.cam_op_tip_probe_size_kind", Picture::Two([("ui.cam_pic.hole", |p| probe_kinds(p, true)), ("ui.cam_pic.boss", |p| probe_kinds(p, false))])),
    (
        "ui.cam_op_tip_probe_size_tolerance",
        Picture::Two([("ui.cam_pic.goes_on", |p| tolerance_zone(p, true)), ("ui.cam_pic.stops", |p| tolerance_zone(p, false))]),
    ),
    ("ui.cam_op_tip_radial_passes", Picture::Two([("1", |p| passes(p, 1)), ("3", |p| passes(p, 3))])),
    (
        "ui.cam_op_tip_radial_stock",
        Picture::Two([("ui.cam_pic.to_size", |p| leave(p, 0.0, 0.0)), ("ui.cam_pic.stock_left", |p| leave(p, 12.0, 0.0))]),
    ),
    ("ui.cam_op_tip_ramp", Picture::Two([(OFF, plunge), (ON, |p| ramp(p, 8.0))])),
    ("ui.cam_op_tip_ramp_angle", Picture::Two([("ui.cam_pic.small_long", |p| ramp(p, 8.0)), ("ui.cam_pic.big_hard", |p| ramp(p, 36.0))])),
    ("ui.cam_op_tip_ramp_walls", Picture::Two([("ui.cam_pic.steps", |p| ramp_walls(p, false)), ("ui.cam_pic.one_ramp", |p| ramp_walls(p, true))])),
    ("ui.cam_op_tip_repeat_finish", Picture::Two([(OFF, |p| finish_again(p, false)), (ON, |p| finish_again(p, true))])),
    ("ui.cam_op_tip_retract", Picture::One(|p| heights(p, Height::Retract, End::Flat))),
    ("ui.cam_op_tip_rough_passes", Picture::Two([("1", |p| round_boss(p, 1)), ("5", |p| round_boss(p, 5))])),
    ("ui.cam_op_tip_same_diameter", SAME_SIZE),
    ("ui.cam_op_tip_shallow_passes", Picture::Two([("ui.cam_pic.straight", |p| shallow(p, false)), ("ui.cam_pic.along_edge", |p| shallow(p, true))])),
    ("ui.cam_op_tip_sharp_corners", Picture::Two([(OFF, |p| corners(p, false)), (ON, |p| corners(p, true))])),
    (
        "ui.cam_op_tip_side",
        Picture::Three([("ui.cam_pic.out", |p| side(p, 1)), ("ui.cam_pic.in", |p| side(p, -1)), ("ui.cam_pic.on_line", |p| side(p, 0))]),
    ),
    (
        "ui.cam_op_tip_side_open",
        Picture::Three([
            ("ui.cam_pic.air_side", |p| picked_side(p, 1)),
            ("ui.cam_pic.metal_side", |p| picked_side(p, -1)),
            ("ui.cam_pic.on_line", |p| picked_side(p, 0)),
        ]),
    ),
    ("ui.cam_op_tip_slope", SLOPE),
    ("ui.cam_op_tip_slope_to", SLOPE_TO),
    ("ui.cam_op_tip_slopes", SLOPES),
    ("ui.cam_op_tip_spindle", Picture::One(|p| spin(&p.middle(), false))),
    ("ui.cam_op_tip_spiral", Picture::Two([("ui.cam_pic.steps", |p| spiral(p, false)), ("ui.cam_pic.spiral", |p| spiral(p, true))])),
    ("ui.cam_op_tip_spot_edge", Picture::Two([(OFF, |p| hole_edge(p, 0.0, false)), (ON, |p| hole_edge(p, 15.0, false))])),
    ("ui.cam_op_tip_spring_pass", Picture::Two([(OFF, |p| finish_again(p, false)), (ON, |p| finish_again(p, true))])),
    ("ui.cam_op_tip_start", Picture::One(text_box)),
    ("ui.cam_op_tip_starts", Picture::Two([("ui.cam_pic.one_start", |p| screw(p, true, 1)), ("ui.cam_pic.two_starts", |p| screw(p, true, 2))])),
    ("ui.cam_op_tip_step_up", Picture::Two([(OFF, |p| step_up(p, false)), (ON, |p| step_up(p, true))])),
    ("ui.cam_op_tip_stepdown", Picture::Two([(SMALL, |p| stepdown(p, 13.0)), (BIG, |p| stepdown(p, 39.0))])),
    ("ui.cam_op_tip_stepdown_contour", Picture::Two([(SMALL, |p| stepdown(p, 13.0)), (BIG, |p| stepdown(p, 39.0))])),
    ("ui.cam_op_tip_stepover", Picture::Two([(SMALL, |p| stepover(p, 9.0)), (BIG, |p| stepover(p, 34.0))])),
    ("ui.cam_op_tip_stick_out", Picture::Two([("ui.cam_pic.short", |p| stick_out(p, true)), ("ui.cam_pic.long", |p| stick_out(p, false))])),
    ("ui.cam_op_tip_strategy_blend", BLEND_TWO),
    ("ui.cam_op_tip_strategy_flow", FLOW),
    ("ui.cam_op_tip_strategy_parallel", Picture::Two([("0°", |p| rows_at(p, 0.0)), ("45°", |p| rows_at(p, 45.0))])),
    ("ui.cam_op_tip_surface", Picture::One(|p| spin(&p.middle(), true))),
    ("ui.cam_op_tip_tab_count", Picture::Two([("2", |p| tabs_above(p, 2)), ("4", |p| tabs_above(p, 4))])),
    ("ui.cam_op_tip_tab_height", Picture::One(|p| tab(&p.middle(), Tab::Height))),
    ("ui.cam_op_tip_tab_ramp", Picture::Two([(OFF, |p| tab(p, Tab::Jump)), (ON, |p| tab(p, Tab::Ramp))])),
    ("ui.cam_op_tip_tab_size", Picture::One(|p| tab(&p.middle(), Tab::Both))),
    ("ui.cam_op_tip_tab_width", Picture::One(|p| tab(&p.middle(), Tab::Width))),
    ("ui.cam_op_tip_tabs", Picture::Two([(OFF, |p| tabs_front(p, false)), (ON, |p| tabs_front(p, true))])),
    ("ui.cam_op_tip_tabs_even", Picture::One(|p| tab_spots(&p.middle(), false))),
    ("ui.cam_op_tip_tabs_pick", Picture::One(|p| tab_spots(&p.middle(), true))),
    ("ui.cam_op_tip_tabs_picked", Picture::One(|p| tab_spots(&p.middle(), true))),
    ("ui.cam_op_tip_thread_bottom", Picture::One(|p| thread_reach(p, false, true))),
    ("ui.cam_op_tip_thread_depth", Picture::Two([(SMALL, |p| thread(p, 22.0, 7.0, 2)), (BIG, |p| thread(p, 22.0, 20.0, 2))])),
    ("ui.cam_op_tip_thread_on", Picture::Two([("ui.cam_pic.hole", |p| thread_place(p, false)), ("ui.cam_pic.boss", |p| thread_place(p, true))])),
    ("ui.cam_op_tip_thread_top", Picture::One(|p| thread_reach(p, true, false))),
    ("ui.cam_op_tip_thread_z", Picture::One(|p| thread_reach(p, true, true))),
    ("ui.cam_op_tip_through", Picture::Two([(OFF, |p| tip_through(p, false)), (ON, |p| tip_through(p, true))])),
    ("ui.cam_op_tip_tip_offset", TIP_OFFSET),
    ("ui.cam_op_tip_tip_through", Picture::Two([(OFF, |p| tip_through(p, false)), (ON, |p| tip_through(p, true))])),
    ("ui.cam_op_tip_tolerance", Picture::Two([(SMALL, |p| tolerance(p, 12)), (BIG, |p| tolerance(p, 3))])),
    ("ui.cam_op_tip_top", HEIGHT_TOP),
    ("ui.cam_op_tip_trace_chamfer", Picture::One(|p| chamfer(&p.middle(), 22.0))),
    ("ui.cam_op_tip_trim_to_stock", Picture::Two([(OFF, |p| trim(p, false)), (ON, |p| trim(p, true))])),
];

/// Not in the table yet: the row lands with Sully's piece.
#[allow(dead_code)]
const PAST_PART: Picture = Picture::Two([("0", |p| past_part(p, 0.0)), (BIG, |p| past_part(p, 28.0))]);

/// How tall a picture is: its drawing, and the labels under one with sides.
pub(crate) fn height(picture: Picture) -> f32 {
    match picture {
        Picture::One(_) => HALF,
        Picture::Two(_) | Picture::Three(_) => HALF + 18.0,
    }
}

/// Draw `picture` with its top left corner at `at`.
pub(crate) fn paint(painter: &Painter, at: Pos2, picture: Picture) {
    let t = Tokens::get();
    let ink = Ink::of(&t);
    let side = |x: f32, w: f32, label: Option<&str>, draw: Draw| {
        let r = Rect::from_min_size(at + vec2(x, 0.0), vec2(w, HALF));
        painter.rect_filled(r, 5.0, ink.ground);
        draw(&Pen { p: painter.with_clip_rect(painter.clip_rect().intersect(r)), at: r.min, scale: 1.0, c: &ink });
        if let Some(key) = label {
            let text = if key.starts_with("ui.") { solidcraft_ui_text::tr_by_id(key) } else { key };
            // A longer word in another language gets smaller letters, never a cut-off end.
            let mut size = 12.5;
            let mut line = painter.layout_no_wrap(text.to_owned(), FontId::proportional(size), t.text);
            while line.size().x > w && size > 7.0 {
                size -= 0.5;
                line = painter.layout_no_wrap(text.to_owned(), FontId::proportional(size), t.text);
            }
            painter.galley(pos2(r.center().x, r.bottom() + 10.0) - line.size() / 2.0, line, t.text);
        }
    };
    match picture {
        Picture::One(draw) => side(0.0, WIDTH, None, draw),
        Picture::Two(sides) => {
            for (k, (label, draw)) in sides.into_iter().enumerate() {
                side(k as f32 * (HALF + GAP), HALF, Some(label), draw);
            }
        }
        Picture::Three(sides) => {
            let w = (WIDTH - 2.0 * GAP) / 3.0;
            for (k, (label, draw)) in sides.into_iter().enumerate() {
                side(k as f32 * (w + GAP), w, Some(label), draw);
            }
        }
    }
}

/// How many sentences of a hover's words stand under its picture where one doesn't say it all: the
/// next one says what the picture can't, such as what an empty box does. (Sorted.)
const MORE_WORDS: &[(&str, usize)] = &[
    ("help.cam.playback_lines", 3),
    ("help.cam.playback_plays", 2),
    ("manufacture.post_as.tip", 3),
    ("ui.cam.fix_above_bed_tip", 2),
    ("ui.cam.fix_join_across_tip", 2),
    ("ui.cam.fix_join_along_tip", 2),
    ("ui.cam.fix_pj_away_tip", 2),
    ("ui.cam.fix_pj_tip", 2),
    ("ui.cam.fix_run_order_tip", 2),
    ("ui.cam.fix_same_part_tip", 2),
    ("ui.cam.machine_tip", 3),
    ("ui.cam.manual.break_check_tip", 2),
    ("ui.cam.pick_zero_tip", 2),
    ("ui.cam.zero_away_tip", 2),
    ("ui.cam_op_tip_axis", 3),
    ("ui.cam_op_tip_between_passes", 2),
    ("ui.cam_op_tip_blend_from", 2),
    ("ui.cam_op_tip_bore_bottom", 2),
    ("ui.cam_op_tip_bore_on", 2),
    ("ui.cam_op_tip_bore_passes", 3),
    ("ui.cam_op_tip_bore_pitch", 2),
    ("ui.cam_op_tip_boundary", 2),
    ("ui.cam_op_tip_compensation", 4),
    ("ui.cam_op_tip_contour_edges", 3),
    ("ui.cam_op_tip_corner_to_leave", 3),
    ("ui.cam_op_tip_direction", 2),
    ("ui.cam_op_tip_finish_depth", 2),
    ("ui.cam_op_tip_finish_passes", 2),
    ("ui.cam_op_tip_follow", 2),
    ("ui.cam_op_tip_from_outside", 2),
    ("ui.cam_op_tip_group_role", 3),
    ("ui.cam_op_tip_heavy_bite", 2),
    ("ui.cam_op_tip_hole_chamfer_size", 2),
    ("ui.cam_op_tip_light_cuts", 2),
    ("ui.cam_op_tip_limit_by", 2),
    ("ui.cam_op_tip_limit_chain", 2),
    ("ui.cam_op_tip_limit_offset", 2),
    ("ui.cam_op_tip_limit_offset_circle", 3),
    ("ui.cam_op_tip_limit_offset_loop", 2),
    ("ui.cam_op_tip_limit_sketch", 2),
    ("ui.cam_op_tip_major", 2),
    ("ui.cam_op_tip_parallel_angle", 2),
    ("ui.cam_op_tip_past_part", 2),
    ("ui.cam_op_tip_probe_depth", 2),
    ("ui.cam_op_tip_probe_depth_value", 2),
    ("ui.cam_op_tip_probe_limit", 2),
    ("ui.cam_op_tip_probe_offset", 2),
    ("ui.cam_op_tip_probe_size_tolerance", 2),
    ("ui.cam_op_tip_ramp_angle", 2),
    ("ui.cam_op_tip_rough_passes", 3),
    ("ui.cam_op_tip_shallow_passes", 2),
    ("ui.cam_op_tip_slopes", 2),
    ("ui.cam_op_tip_start", 3),
    ("ui.cam_op_tip_stepdown_contour", 2),
    ("ui.cam_op_tip_tab_height", 2),
    ("ui.cam_op_tip_thread_bottom", 2),
    ("ui.cam_op_tip_thread_depth", 2),
    ("ui.cam_op_tip_thread_top", 2),
    ("ui.cam_op_tip_tolerance", 2),
    ("ui.cam_tool_help_corner_radius", 2),
    ("ui.cam_tool_help_shank_diameter", 2),
    ("ui.cam_tools_pick_folder_help", 2),
];

/// Where the first `n` sentences of `text` end.
fn sentences(text: &str, n: usize) -> usize {
    let mut left = n;
    let mut chars = text.char_indices().peekable();
    while let Some((at, c)) = chars.next() {
        let next = chars.peek().map(|&(_, c)| c);
        let wide = matches!(c, '。' | '！' | '？');
        if wide || (matches!(c, '.' | '!' | '?' | '؟' | '।') && next.is_none_or(char::is_whitespace)) {
            left -= 1;
            if left == 0 {
                return at + c.len_utf8();
            }
        }
    }
    text.len()
}

/// The forms' pictures and the other panels'.
fn all() -> impl Iterator<Item = &'static (&'static str, Picture)> {
    PICTURES
        .iter()
        .chain(crate::manufacture_hover_pictures_setup::PICTURES)
        .chain(crate::manufacture_hover_pictures_picks::PICTURES)
        .chain(crate::manufacture_hover_pictures_more::PICTURES)
        .chain(crate::manufacture_hover_pictures_rest::PICTURES)
}

/// Where `text` says `words`, whose `{name}` places are filled in with anything. Words that start
/// with such a place can't tell where it starts, so theirs is taken from the start of `text`.
fn place_of(text: &str, words: &str) -> Option<(usize, usize)> {
    let mut pieces = words.split('{').enumerate().map(|(i, piece)| if i == 0 { piece } else { piece.split_once('}').map_or("", |p| p.1) });
    let first = pieces.next()?;
    if first.is_empty() && !words.contains(['.', '。']) {
        return None;
    }
    let from = text.find(first)?;
    let mut to = from + first.len();
    for piece in pieces {
        to += text.get(to..)?.find(piece)? + piece.len();
    }
    // What fills a place at the very end goes on to the end of its line.
    if words.ends_with('}') {
        to += text.get(to..)?.find('\n').unwrap_or(text.len() - to);
    }
    Some((from, to))
}

/// The picture for a hover that says `text`, and the words that stand under it: the start of the
/// setting's own words, and whatever the form put after them for this toolpath.
fn picture_for(text: &str) -> Option<(Picture, String)> {
    let mut best: Option<(usize, Picture, String)> = None;
    for &(key, picture) in all() {
        let words = solidcraft_ui_text::tr_by_id(key);
        let Some((from, to)) = place_of(text, words) else { continue };
        if best.as_ref().is_some_and(|(len, ..)| *len >= to - from) {
            continue;
        }
        let n = MORE_WORDS.iter().find(|(k, _)| *k == key).map_or(1, |(_, n)| *n);
        let (before, said, after) = (text.get(..from)?, text.get(from..to)?, text.get(to..)?);
        let short = said.get(..sentences(said, n))?;
        best = Some((to - from, picture, format!("{before}{short}{after}")));
    }
    best.map(|(_, picture, words)| (picture, words))
}

/// The hover pictures as the ui kit asks for them.
pub(crate) const TIPS: crate::ui_kit::TipPictures = crate::ui_kit::TipPictures { has: |text| picture_for(text).is_some(), show };

/// A Manufacture hover drawn as a picture over a few words, in place of the words alone. False
/// where the words have no picture, and nothing is drawn. The whole text still goes to a screen reader.
fn show(ui: &mut egui::Ui, text: &str) -> bool {
    let Some((picture, words)) = picture_for(text) else { return false };
    let t = Tokens::get();
    ui.set_max_width(WIDTH);
    let (rect, _) = ui.allocate_exact_size(vec2(WIDTH, height(picture)), egui::Sense::hover());
    paint(ui.painter(), rect.min, picture);
    ui.add_space(t.space_4);
    ui.add(egui::Label::new(words).wrap());
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_picture_belongs_to_one_hover_text_and_is_found_by_its_words() {
        crate::i18n::install();
        for table in [
            PICTURES.iter().map(|p| p.0).collect::<Vec<_>>(),
            crate::manufacture_hover_pictures_setup::PICTURES.iter().map(|p| p.0).collect(),
            crate::manufacture_hover_pictures_picks::PICTURES.iter().map(|p| p.0).collect(),
            crate::manufacture_hover_pictures_more::PICTURES.iter().map(|p| p.0).collect(),
            crate::manufacture_hover_pictures_rest::PICTURES.iter().map(|p| p.0).collect(),
            MORE_WORDS.iter().map(|p| p.0).collect(),
        ] {
            assert!(table.windows(2).all(|w| w[0] < w[1]), "the rows are sorted, each key once");
        }
        for (key, n) in MORE_WORDS {
            assert!(all().any(|(k, _)| k == key), "{key} has more words and no picture");
            assert!(*n > 1, "{key}");
        }
        for language in ["en", "de", "ja", "zh"] {
            let _in = solidcraft_ui_text::scope(language);
            for (key, _) in all() {
                let words = solidcraft_ui_text::tr_by_id(key);
                assert_ne!(words, *key, "{key} is no message");
                let (_, short) = picture_for(words).unwrap_or_else(|| panic!("{key} in {language}: no picture for {words:?}"));
                assert!(!short.is_empty() && words.starts_with(&short), "{key} in {language}: {short:?}");
            }
        }
    }

    #[test]
    fn every_word_in_a_picture_is_a_message() {
        crate::i18n::install();
        for (key, picture) in all() {
            let labels: Vec<&str> = match picture {
                Picture::One(_) => vec![],
                Picture::Two(sides) => sides.iter().map(|s| s.0).collect(),
                Picture::Three(sides) => sides.iter().map(|s| s.0).collect(),
            };
            for label in labels.into_iter().filter(|l| l.starts_with("ui.")) {
                assert_ne!(solidcraft_ui_text::tr_by_id(label), label, "{key}: {label}");
            }
        }
    }

    #[test]
    fn the_words_under_a_picture_are_the_start_of_the_setting_s_own() {
        crate::i18n::install();
        let said = |text: &str| picture_for(text).map(|(_, words)| words);
        assert_eq!(said(tr!("ui.cam_op_tip_radial_stock")).as_deref(), Some("Material left on the walls for a finish pass."));
        assert_eq!(said(tr!("ui.cam_op_tip_bore_pitch")).as_deref(), Some(tr!("ui.cam_op_tip_bore_pitch")), "what an empty box does stays");
        // What a form puts before or after the setting's words, for this toolpath, stays too.
        let filled = format!("Now: 3\n{}\n\nTwo passes of .25.", tr!("ui.cam_op_tip_radial_stock"));
        assert_eq!(said(&filled).as_deref(), Some("Now: 3\nMaterial left on the walls for a finish pass.\n\nTwo passes of .25."));
        let angles = tr!("ui.cam_op_tip_axis_angles", first = "B", second = "C");
        assert_eq!(said(&angles).as_deref(), Some("The machine's B and C angles, in degrees."));
        assert_eq!(said("Not a Manufacture hover."), None);
        assert_eq!(said(""), None);
        assert_eq!(sentences("Takes .25 in. a pass. Then 0.5.", 1), "Takes .25 in.".len(), "a decimal point ends nothing");
    }

    /// The rows under the pointer stay in sight: the picture stands beside the panel, on its left
    /// for one at the right edge and on its right for one at the left edge.
    #[test]
    fn a_picture_opens_beside_the_panel_and_covers_none_of_its_rows() {
        use crate::ui_kit::BackingTooltipExt as _;
        crate::i18n::install();
        // A panel of its own, or one of the docked ones, which share one layer.
        for (left, docked) in [(4.0, false), (746.0, false), (4.0, true), (746.0, true)] {
            let ctx = egui::Context::default();
            ctx.global_style_mut(|style| {
                style.interaction.tooltip_delay = 0.0;
                style.interaction.show_tooltips_only_when_still = false;
            });
            let (mut row, mut panel) = (Rect::NOTHING, Rect::NOTHING);
            for frame in 0..6 {
                let input = egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1000.0, 800.0))),
                    time: Some(f64::from(frame)),
                    events: vec![egui::Event::PointerMoved(pos2(left + 60.0, 215.0))],
                    ..Default::default()
                };
                let mut out = ctx.run_ui(input, |ui| {
                    let mut rows = |ui: &mut egui::Ui| {
                        ui.allocate_exact_size(vec2(250.0, 100.0), egui::Sense::hover());
                        row = ui.allocate_exact_size(vec2(250.0, 30.0), egui::Sense::hover()).0;
                        let over = ui.interact(row, egui::Id::unique("a_row"), egui::Sense::hover());
                        over.backing_on_hover_text(tr!("ui.cam_op_tip_radial_stock"));
                    };
                    let form = egui::Id::unique("a_form");
                    panel = Rect::from_min_size(pos2(left, 100.0), vec2(250.0, 540.0));
                    if docked {
                        let fill = Tokens::get().panel;
                        crate::ui_kit::panel_host_surface_reaching(ui, form, panel, false, 0.0, fill, None, |ui, _| rows(ui));
                    } else {
                        egui::Area::new(form).fixed_pos(panel.min).show(ui.ctx(), |ui| {
                            rows(ui);
                            ui.allocate_exact_size(vec2(250.0, 400.0), egui::Sense::hover());
                        });
                    }
                });
                out.textures_delta.clear();
            }
            let shown = ctx.memory(|m| m.layer_ids().filter(|l| l.order == egui::Order::Tooltip).find_map(|l| m.area_rect(l.id))).unwrap();
            assert!(shown.width() > WIDTH && !shown.intersects(panel), "{shown:?} over the panel {panel:?}");
            assert!(shown.y_range().contains(row.center().y), "{shown:?} is not at the row {row:?}");
        }
    }

    #[test]
    fn every_picture_draws_inside_its_own_place() {
        crate::i18n::install();
        let ctx = egui::Context::default();
        for (key, picture) in all() {
            let mut place = Rect::NOTHING;
            let out = ctx.run_ui(egui::RawInput::default(), |ui| {
                place = Rect::from_min_size(pos2(20.0, 20.0), vec2(WIDTH, height(*picture)));
                paint(ui.painter(), place.min, *picture);
            });
            assert!(out.shapes.len() >= 3, "{key} draws nothing");
            for shape in &out.shapes {
                let drawn = shape.shape.visual_bounding_rect().intersect(shape.clip_rect);
                if drawn.is_positive() && drawn.is_finite() {
                    assert!(place.expand(3.0).contains_rect(drawn), "{key}: {drawn:?} is outside {place:?}");
                }
            }
            let mut out = out;
            out.textures_delta.clear();
        }
    }
}
