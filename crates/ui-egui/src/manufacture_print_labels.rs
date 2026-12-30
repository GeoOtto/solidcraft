//! Which of a print's dimensions show on the part, and the words of those that do.
//!
//! - All at once they are too many to read, so [`Show::Picked`] starts: those of the face or edge
//!   pointed at or selected, and of the line pointed at or open in the list. [`Show::Side`] has the
//!   sizes of the side looked at, [`Show::All`] all of them, with the print's other words.
//! - The words face the reader, upright from wherever the part is seen, on a dark plate with the
//!   callout's tag. The lines and arrows stay on the face. A distance has its words in its own
//!   dimension line; any other callout has them beside the part with a leader, none over another
//!   ([`solidcraft_feature_print_dims::labels`]).

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::sync::Arc;

use cad_geom::flat_text;
use egui::{Color32, FontId, Galley, Pos2, Rect, Stroke, Vec2, pos2, vec2};
use solidcraft_engine::Sel;
use solidcraft_feature_print_dims::labels::{self, Label, Room};
use solidcraft_theme::Tokens;

use crate::viewport::Hit;
use crate::{SolveApp, print_look};

/// Which dimensions show.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Show {
    #[default]
    Picked,
    Side,
    All,
}

/// A face of the model: its body's name and its index there.
pub(crate) type Face = (String, usize);

/// Where a callout's words wrap, points.
const WRAP: f32 = 220.0;
/// Room in the plate round the words and the tag, points.
const PAD: Vec2 = vec2(6.0, 4.0);
/// The tag's radius, points.
const TAG: f32 = 9.0;
/// How long an arrow is, points.
const ARROW: f32 = 10.0;
/// Room between two labels, and between the part and a label beside it, points.
const ROOM: Room = Room { apart: 5.0, off: 26.0 };
/// Room kept from the edge of the view, points.
const EDGE: f32 = 8.0;

/// The faces pointed at last, and the design as it was then.
type Pointed = (String, u64, Vec<Face>);

thread_local! {
    static SHOW: Cell<Show> = const { Cell::new(Show::Picked) };
    /// Kept while the pointer is over none, so a label beside the part can be reached and clicked.
    static POINTED: RefCell<Pointed> = const { RefCell::new((String::new(), 0, Vec::new())) };
}

pub(crate) fn show() -> Show {
    SHOW.with(Cell::get)
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn set_show(show: Show) {
    SHOW.with(|s| s.set(show));
}

/// The panel's choice of which dimensions show.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn choice(ui: &mut egui::Ui) {
    use crate::ui_kit::{self, BackingTooltipExt as _};
    ui.horizontal_wrapped(|ui| {
        for (way, key, name, tip) in [
            (Show::Picked, "print_on_part:show_picked", tr!("ui.print_on_part.show_picked"), tr!("ui.print_on_part.show_picked_tip")),
            (Show::Side, "print_on_part:show_side", tr!("ui.print_on_part.show_side"), tr!("ui.print_on_part.show_side_tip")),
            (Show::All, "print_on_part:show_all", tr!("ui.print_on_part.show_all"), tr!("ui.print_on_part.show_all_tip")),
        ] {
            if ui_kit::choice_chip(ui, key, name, show() == way).backing_on_hover_text(tip).clicked() {
                set_show(way);
                ui.ctx().request_repaint();
            }
        }
    });
}

/// The faces pointed at, or last pointed at, and those selected; an edge stands for its two faces.
pub(crate) fn faces_meant(app: &SolveApp) -> HashSet<Face> {
    let mut meant = faces_pointed(app);
    for sel in &app.session.selection {
        match sel {
            Sel::Face { body, index, .. } => meant.extend([(body.clone(), *index)]),
            Sel::Edge { body, index, .. } => meant.extend(faces_at_edge(app, body, *index)),
            _ => {}
        }
    }
    meant
}

/// The two faces an edge is between.
fn faces_at_edge(app: &SolveApp, body: &str, index: usize) -> Vec<Face> {
    let faces = app.session.model.state().body(body).and_then(|b| b.mesh().edge_faces.get(index).cloned()).unwrap_or_default();
    faces.into_iter().map(|f| (body.to_owned(), f as usize)).collect()
}

/// The faces under the pointer, or last under it: they stay meant on the way to the words.
pub(crate) fn faces_pointed(app: &SolveApp) -> HashSet<Face> {
    let now = match &app.viewport.hover {
        Some(Hit::Face { body, index, .. }) => Some(vec![(body.clone(), *index)]),
        Some(Hit::Edge { body, index, .. }) => Some(faces_at_edge(app, body, *index)),
        _ => None,
    };
    POINTED.with(|p| {
        let mut p = p.borrow_mut();
        let same = p.0 == app.session.document_id && p.1 == app.session.revision;
        if now.is_some() || !same {
            *p = (app.session.document_id.clone(), app.session.revision, now.unwrap_or_default());
        }
        p.2.iter().cloned().collect()
    })
}

/// A callout to write: whose it is, where its words belong, and its lines and arrows on the screen.
pub(crate) struct Callout {
    pub dim: usize,
    pub number: u64,
    pub text: String,
    pub at: At,
    pub lines: Vec<Vec<Pos2>>,
    /// Each arrow's tip and where it comes from.
    pub arrows: Vec<[Pos2; 2]>,
}

/// Where a callout's words belong.
pub(crate) enum At {
    /// In its own dimension line, about here.
    Line(Pos2),
    /// Beside the part, a leader to the nearest of these points.
    Beside(Vec<Pos2>),
    /// At a place of the print with nothing on the part to point at.
    Here(Pos2),
}

impl At {
    fn point(&self) -> Option<Pos2> {
        match self {
            Self::Line(p) | Self::Here(p) => Some(*p),
            Self::Beside(points) => points.first().copied(),
        }
    }
}

/// A callout as written: whose it is, its plate's corners as a box reads, and its tag.
pub(crate) type Written = (usize, [Pos2; 4], (Pos2, f32));

/// Writes the callouts over the part, which is at `part` on the screen, with their words inside `view`:
/// the part of the painter's area nothing lies over. One with no room there is left out.
pub(crate) fn write(painter: &egui::Painter, view: Rect, part: Rect, callouts: Vec<Callout>, ink: Color32) -> Vec<Written> {
    let font = FontId::proportional(Tokens::get().font_body);
    let sized: Vec<(Callout, Arc<Galley>, Vec2)> = callouts
        .into_iter()
        .map(|c| {
            let galley = painter.layout(c.text.clone(), font.clone(), ink, WRAP);
            let size = vec2(TAG * 2.0 + PAD.x * 3.0 + galley.size().x, galley.size().y.max(TAG * 2.0) + PAD.y * 2.0);
            (c, galley, size)
        })
        .collect();
    let view = view.shrink(EDGE);
    let plates = placed(&sized.iter().map(|(c, _, size)| (&c.at, *size)).collect::<Vec<_>>(), part, view, painter.clip_rect());
    for ((c, ..), plate) in sized.iter().zip(&plates) {
        let Some(plate) = plate else { continue };
        for piece in c.lines.iter().flat_map(|l| l.windows(2)) {
            let [a, b] = [piece[0], piece[1]].map(wide);
            for [a, b] in flat_text::outside_box([a, b], corners(*plate).map(wide)) {
                print_look::line(painter, vec![narrow(a), narrow(b)], 1.2, ink, 1.0);
            }
        }
        for [tip, from] in &c.arrows {
            arrow(painter, *tip, *from, ink);
        }
        if let Some(tip) = leader_tip(&c.at, *plate) {
            let from = plate.clamp(tip);
            print_look::line(painter, vec![from, tip], 1.2, ink, 1.0);
            arrow(painter, tip, from, ink);
        }
    }
    // The plates last: no line runs over another callout's words.
    let mut written = Vec::new();
    for ((c, galley, _), plate) in sized.iter().zip(plates) {
        let Some(plate) = plate else { continue };
        painter.rect(plate, f32::from(Tokens::get().control_radius), print_look::plate(ink), Stroke::NONE, egui::StrokeKind::Middle);
        let tag = pos2(plate.left() + PAD.x + TAG, plate.center().y);
        painter.galley(pos2(tag.x + TAG + PAD.x, plate.center().y - galley.size().y * 0.5), galley.clone(), ink);
        crate::scenario::publish_target(&format!("print_label:{}", c.number), plate);
        written.push((c.dim, corners(plate), (tag, TAG)));
    }
    written
}

/// Each callout's plate, inside `view`: in its line where nothing is there yet, else beside the part.
/// None for what is out of `sight`.
fn placed(callouts: &[(&At, Vec2)], part: Rect, view: Rect, sight: Rect) -> Vec<Option<Rect>> {
    let mut out: Vec<Option<Rect>> = vec![None; callouts.len()];
    let mut taken: Vec<Rect> = Vec::new();
    let mut rest: Vec<(usize, Label)> = Vec::new();
    for (i, (at, size)) in callouts.iter().enumerate() {
        let Some(point) = at.point().filter(|p| p.x.is_finite() && p.y.is_finite()) else { continue };
        let own = Rect::from_center_size(point, *size);
        let in_line = matches!(at, At::Line(_) | At::Here(_)) && view.contains_rect(own);
        if in_line && !taken.iter().any(|t| t.expand(ROOM.apart as f32).intersects(own)) {
            taken.push(own);
            if let Some(o) = out.get_mut(i) {
                *o = Some(own);
            }
        } else if sight.contains(point) {
            rest.push((i, Label { tip: plain(point), size: [f64::from(size.x), f64::from(size.y)] }));
        }
    }
    // Beside the part and what is already written round it, as far as the view has room for that.
    let widest = rest.iter().map(|(_, l)| l.size[0] as f32).fold(0.0, f32::max) + ROOM.off as f32;
    let all = taken.iter().fold(part, |all, t| all.union(*t));
    let middle = part.center().x.clamp(view.left(), view.right());
    let left = all.left().max(view.left() + widest).min(middle.max(view.left() + widest));
    let right = all.right().min(view.right() - widest).max(middle.min(view.right() - widest));
    let round = [[f64::from(left), f64::from(all.top())], [f64::from(right), f64::from(all.bottom())]];
    let within = [plain(view.min), plain(view.max)];
    let labels: Vec<Label> = rest.iter().map(|(_, l)| *l).collect();
    for ((i, l), at) in rest.iter().zip(labels::beside(&labels, round, within, ROOM)) {
        if let (Some(at), Some(o)) = (at, out.get_mut(*i)) {
            let rect = Rect::from_center_size(pos2(at[0] as f32, at[1] as f32), vec2(l.size[0] as f32, l.size[1] as f32));
            *o = Some(rect).filter(|r| !taken.iter().any(|t| t.intersects(*r)));
        }
    }
    for (i, (at, _)) in callouts.iter().enumerate() {
        let At::Beside(points) = at else { continue };
        let Some(plate) = out.get(i).copied().flatten() else { continue };
        let others: Vec<Rect> = out.iter().enumerate().filter(|(k, _)| *k != i).filter_map(|(_, r)| *r).collect();
        if let (Some(moved), Some(o)) = (off_its_own(plate, points, view, &others), out.get_mut(i)) {
            *o = Some(moved);
        }
    }
    out
}

/// With no room beside the part a plate can lie on what it is for: then where it goes, the nearest
/// place right beside that, in `view` and clear of the `others`. None where it stays.
fn off_its_own(plate: Rect, points: &[Pos2], view: Rect, others: &[Rect]) -> Option<Rect> {
    let own = Rect::from_points(points);
    if !plate.intersects(own) {
        return None;
    }
    let off = (own.size() + plate.size()) * 0.5 + egui::Vec2::splat(ROOM.off as f32);
    let ways = [vec2(-off.x, 0.0), vec2(off.x, 0.0), vec2(0.0, -off.y), vec2(0.0, off.y)];
    let beside = ways.map(|w| Rect::from_center_size(own.center() + w, plate.size()));
    let free = |r: &Rect| view.contains_rect(*r) && !others.iter().any(|o| o.expand(ROOM.apart as f32).intersects(*r));
    let far = |r: &Rect| r.center().distance_sq(plate.center());
    beside.into_iter().filter(free).min_by(|a, b| far(a).total_cmp(&far(b)))
}

/// Where a leader from the plate ends: none for words in their own line.
fn leader_tip(at: &At, plate: Rect) -> Option<Pos2> {
    match at {
        At::Line(p) | At::Here(p) => (!plate.contains(*p)).then_some(*p),
        At::Beside(points) => points.iter().copied().min_by(|a, b| plate.distance_sq_to_pos(*a).total_cmp(&plate.distance_sq_to_pos(*b))),
    }
}

/// An arrowhead at `tip`, coming from `from`.
fn arrow(painter: &egui::Painter, tip: Pos2, from: Pos2, ink: Color32) {
    let back = from - tip;
    let length = ARROW.min(back.length() * 0.8);
    if length < 1.0 {
        return;
    }
    let back = back.normalized() * length;
    let side = vec2(-back.y, back.x) * 0.18;
    painter.add(egui::Shape::convex_polygon(vec![tip, tip + back + side, tip + back - side], ink, Stroke::NONE));
}

/// A plate's corners as a box reads: bottom left, bottom right, top right, top left.
fn corners(r: Rect) -> [Pos2; 4] {
    [r.left_bottom(), r.right_bottom(), r.right_top(), r.left_top()]
}

fn plain(p: Pos2) -> [f64; 2] {
    [f64::from(p.x), f64::from(p.y)]
}

fn wide(p: Pos2) -> cad_values::Vec2 {
    cad_values::Vec2::new(f64::from(p.x), f64::from(p.y))
}

fn narrow(p: cad_values::Vec2) -> Pos2 {
    pos2(p.x as f32, p.y as f32)
}

#[cfg(test)]
#[path = "manufacture_print_labels_tests.rs"]
mod tests;
