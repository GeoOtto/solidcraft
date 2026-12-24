//! The operation form's picture of the cut: a side view of the tool in the part, with the depths
//! and passes the boxes beside it ask for. The line or arrow of the box under the pointer or with
//! the keyboard lights up, so it is plain what a box moves (George, 2026-12-23: the one-page
//! form). A sketch, not to scale. Our own drawing, in the style of the tool form's picture.

use egui::{Align2, FontId, Painter, Pos2, Rect, Shape, Stroke, pos2, vec2};
use solidcraft_theme::Tokens;

use crate::manufacture_figure_words::Words;
use crate::manufacture_tool_figure::dimension;

/// A box beside the picture, as drawn on it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CutDim {
    Top,
    Bottom,
    Stepdown,
    Stepover,
    WallStock,
    FloorStock,
    /// A drill's R plane, above the hole.
    FeedHeight,
    /// A drill's peck.
    Peck,
    /// How far a drill goes past the bottom.
    Through,
}

/// Where the tool is in the part.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Scene {
    /// Over the top of the stock (Face).
    Face,
    /// Along an outside wall.
    Wall,
    /// Between the walls of a pocket, slot or bore.
    Pocket,
    /// A ball end over a curved face.
    Surface,
    /// A drill down a hole.
    Hole,
}

/// What the picture shows besides its scene, as the boxes hold it now.
pub(crate) struct Cut<'a> {
    pub scene: Scene,
    /// The tool ends round (a ball end mill).
    pub ball: bool,
    /// The passes down to the bottom, for the level lines.
    pub levels: usize,
    /// The words on each line: a box's text as typed.
    pub text: &'a dyn Fn(CutDim) -> String,
    /// The words for the part's top and bottom lines.
    pub top_word: &'a str,
    pub bottom_word: &'a str,
}

/// Most level lines drawn: more would run together.
const MOST_LEVELS: usize = 8;

struct Pen<'a> {
    p: &'a Painter,
    t: Tokens,
    hot: Option<CutDim>,
}

impl Pen<'_> {
    fn stroke(&self, d: CutDim) -> Stroke {
        if self.hot == Some(d) { Stroke::new(2.0, self.t.form_primary) } else { Stroke::new(1.0, self.t.form_dim) }
    }

    /// An arrow for a box, only while it is the lit one, with its value beside it.
    fn arrow(&self, words: &mut Words<'_>, cut: &Cut<'_>, d: CutDim, a: Pos2, b: Pos2) {
        if self.hot != Some(d) {
            return;
        }
        let stroke = self.stroke(d);
        let middle = dimension(self.p, a, b, stroke);
        let line = Rect::from_two_pos(a, b);
        let upright = line.width() < 1.0;
        // A short arrow's heads stand outside its ends.
        let heads = if a.distance(b) < 14.0 { 8.0 } else { 0.0 };
        words.keep_off(line.expand2(if upright { vec2(3.0, heads) } else { vec2(heads, 3.0) }));
        let value = (cut.text)(d);
        let side = 6.0 + if upright { 0.0 } else { heads };
        let right = (pos2(line.right() + side, middle.y), Align2::LEFT_CENTER, value.clone());
        let left = (pos2(line.left() - side, middle.y), Align2::RIGHT_CENTER, value.clone());
        let over = (pos2(middle.x, line.top() - 5.0), Align2::CENTER_BOTTOM, value.clone());
        let under = (pos2(middle.x, line.bottom() + 5.0), Align2::CENTER_TOP, value);
        let places = if upright { [right, left, over, under] } else { [over, right, left, under] };
        words.must(&places, stroke.color);
    }

    fn block(&self, r: Rect) {
        self.p.rect_filled(r, 0.0, self.t.form_dim.gamma_multiply(0.32));
    }

    /// The tool from the top of the picture down to `tip`, `r` to each side of `x`.
    fn tool(&self, scene: Scene, ball: bool, x: f32, r: f32, top: f32, tip: f32) {
        let edge = Stroke::new(1.4, self.t.form_ink);
        let point = match scene {
            _ if ball => r,
            Scene::Hole => r * 0.6,
            _ => 0.0,
        };
        let mut outline = vec![pos2(x - r, top), pos2(x - r, tip - point)];
        if ball {
            for k in 1..12 {
                let a = std::f32::consts::PI * k as f32 / 12.0;
                let v = egui::Vec2::angled(a) * r;
                outline.push(pos2(x - v.x, tip - r + v.y));
            }
        } else if point > 0.0 {
            outline.push(pos2(x, tip));
        }
        outline.extend([pos2(x + r, tip - point), pos2(x + r, top)]);
        self.p.add(Shape::convex_polygon(outline, self.t.form_primary.gamma_multiply(0.28), edge));
        // Flutes over the lower half.
        let mut y = tip - point - r * 0.4;
        while y - r > top + (tip - top) * 0.35 {
            self.p.line_segment([pos2(x - r, y), pos2(x + r, y - r)], Stroke::new(1.0, self.t.form_ink));
            y -= r * 1.1;
        }
    }
}

/// Draw the cut into `pic`; `hot` is the box under the pointer or with the keyboard.
pub(crate) fn paint(p: &Painter, pic: Rect, cut: &Cut<'_>, hot: Option<CutDim>) {
    let t = Tokens::get();
    let font = FontId::proportional(t.font_small);
    let pen = Pen { p: &p.with_clip_rect(p.clip_rect().intersect(pic)), t, hot };
    let mut words = Words::new(pen.p, pic, font);
    let t = &pen.t;
    let line = t.font_small + 4.0;
    let high = pic.top() + pic.height() * 0.30;
    let low = (pic.bottom() - pic.height() * 0.20).min(pic.bottom() - line);
    let (left, right) = (pic.left(), pic.right());
    let w = pic.width();
    let r = (w * 0.11).min(pic.height() * 0.13).max(5.0);
    let head = pic.top() + 2.0;
    let leave = if hot == Some(CutDim::WallStock) { 12.0 } else { 0.0 };
    let lift = if hot == Some(CutDim::FloorStock) { 14.0_f32.min((low - high) * 0.4) } else { 0.0 };
    let floor = Rect::from_min_max(pos2(left, low), pic.max);
    // The tool's middle, and the open side of the wall it cuts.
    let (x, tip) = match cut.scene {
        Scene::Wall => (left + w * 0.24, low - lift),
        Scene::Pocket => (left + w * 0.22 + leave + r, low - lift),
        Scene::Face => (left + w * 0.36, low - lift),
        Scene::Surface => (left + w * 0.40, high + (low - high) * 0.42 - lift),
        Scene::Hole => (left + w * 0.34, low + if hot == Some(CutDim::Through) { r * 1.2 } else { r * 0.6 }),
    };

    match cut.scene {
        Scene::Wall => {
            pen.block(Rect::from_min_max(pos2(x + r + leave, high), pos2(right, low)));
            pen.block(floor);
        }
        Scene::Pocket => {
            pen.block(Rect::from_min_max(pos2(left, high), pos2(left + w * 0.22, low)));
            pen.block(Rect::from_min_max(pos2(left + w * 0.80, high), pos2(right, low)));
            pen.block(floor);
        }
        Scene::Face => {
            // What the pass takes off, still standing ahead of the tool.
            p.rect_filled(Rect::from_min_max(pos2(x + r, high), pos2(right, low)), 0.0, t.form_dim.gamma_multiply(0.14));
            pen.block(floor);
        }
        Scene::Surface => {
            // A rounded part: a hump from side to side, as upright strips.
            let hump = |x: f32| {
                let u = ((x - left) / w - 0.5) * 2.0;
                high + (low - high) * (0.35 + 0.65 * u * u)
            };
            let steps = 24;
            let at = |k: usize| left + w * k as f32 / steps as f32;
            for k in 0..steps {
                let (a, b) = (at(k), at(k + 1));
                let strip = vec![pos2(a, hump(a)), pos2(b, hump(b)), pos2(b, pic.bottom()), pos2(a, pic.bottom())];
                p.add(Shape::convex_polygon(strip, t.form_dim.gamma_multiply(0.32), Stroke::NONE));
            }
        }
        Scene::Hole => {
            pen.block(Rect::from_min_max(pos2(left, high), pos2(x - r - 1.0, low)));
            pen.block(Rect::from_min_max(pos2(x + r + 1.0, high), pos2(right, low)));
        }
    }

    // Each pass down, between the top and the bottom.
    let levels = cut.levels.clamp(1, MOST_LEVELS);
    let gap = (low - high) / levels as f32;
    if cut.scene != Scene::Hole {
        let (from, to) = match cut.scene {
            Scene::Wall => (left, x + r),
            Scene::Pocket => (left + w * 0.22, left + w * 0.80),
            _ => (left, right),
        };
        for k in 1..levels {
            let y = high + gap * k as f32;
            p.extend(Shape::dashed_line(&[pos2(from, y), pos2(to, y)], Stroke::new(0.8, t.form_dim), 3.0, 3.0));
        }
    }
    if hot == Some(CutDim::Stepover) {
        // Where the next pass runs.
        let next = Rect::from_min_max(pos2(x + r * 0.2, head), pos2(x + r * 2.2, tip));
        p.rect_stroke(next, 0.0, Stroke::new(1.0, t.form_primary.gamma_multiply(0.6)), egui::StrokeKind::Inside);
    }
    pen.tool(cut.scene, cut.ball, x, r, head, tip);
    words.keep_off(Rect::from_min_max(pos2(x - r, head), pos2(x + r, tip)));

    // The top and bottom lines, always there.
    for (d, y) in [(CutDim::Top, high), (CutDim::Bottom, low)] {
        let stroke = pen.stroke(d);
        if hot == Some(d) {
            p.line_segment([pos2(left, y), pos2(right, y)], stroke);
        } else {
            p.extend(Shape::dashed_line(&[pos2(left, y), pos2(right, y)], stroke, 5.0, 3.0));
        }
    }

    // The lit box's arrow. Room for its words is right of the tool.
    let beside = x + r + 10.0;
    pen.arrow(&mut words, cut, CutDim::Stepdown, pos2(beside, high), pos2(beside, high + gap));
    pen.arrow(&mut words, cut, CutDim::Peck, pos2(beside, high), pos2(beside, high + (low - high) * 0.3));
    let across = high - line - 6.0;
    pen.arrow(&mut words, cut, CutDim::Stepover, pos2(x + r, across), pos2(x + r * 2.2, across));
    let mid = (high + low) / 2.0;
    let wall = if cut.scene == Scene::Pocket { (x - r - leave, x - r) } else { (x + r, x + r + leave) };
    pen.arrow(&mut words, cut, CutDim::WallStock, pos2(wall.0, mid), pos2(wall.1, mid));
    pen.arrow(&mut words, cut, CutDim::FloorStock, pos2(beside, low - lift), pos2(beside, low));
    if hot == Some(CutDim::FeedHeight) {
        let y = high - (high - pic.top()) * 0.55;
        p.line_segment([pos2(left, y), pos2(right, y)], pen.stroke(CutDim::FeedHeight));
        pen.arrow(&mut words, cut, CutDim::FeedHeight, pos2(beside, y), pos2(beside, high));
    }
    pen.arrow(&mut words, cut, CutDim::Through, pos2(beside, low), pos2(beside, tip));

    // The lines' words at the right end, after the lit box's value so they give way to it: on
    // their own side of the line, else the other, and without the value where that is too long.
    let mut level = |d: CutDim, y: f32, word: &str, above: bool| {
        let lit = hot == Some(d);
        let value = (cut.text)(d);
        let both = if value.is_empty() { word.to_string() } else { format!("{word} {value}") };
        let over = (pos2(right - 2.0, y - 2.0), Align2::RIGHT_BOTTOM);
        let under = (pos2(right - 2.0, y + 2.0), Align2::RIGHT_TOP);
        let sides = if above { [over, under] } else { [under, over] };
        let short = if lit && !value.is_empty() { value } else { word.to_string() };
        let mut places = Vec::new();
        for text in [both, short] {
            places.extend(sides.map(|(at, align)| (at, align, text.clone())));
        }
        if lit {
            words.must(&places, pen.stroke(d).color);
        } else {
            words.put(&places, t.form_ink);
        }
    };
    // The lit line's words first.
    let mut lines = [(CutDim::Top, high, cut.top_word, true), (CutDim::Bottom, low, cut.bottom_word, false)];
    if hot == Some(CutDim::Bottom) {
        lines.reverse();
    }
    for (d, y, word, above) in lines {
        level(d, y, word, above);
    }
}

#[cfg(test)]
#[path = "manufacture_cut_figure_tests.rs"]
mod tests;
