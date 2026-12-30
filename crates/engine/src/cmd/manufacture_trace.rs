//! The sketch lines and texts a Trace follows, beside the part's edges: read as lines and arcs in
//! the operation's frame, and what a pick in the view is kept as.
//!
//! A sketch counts where it lies at right angles to the tool axis, at any height: a trace takes its
//! depths from its own heights, as it does for an edge. A free-form curve (most of a text's) runs on
//! arcs within [`FIT`] of it.

use cad_values::{Seg2, Vec2};
use solidcraft_doc::manufacture::model::{Boundary3d, Operation, SketchCurves, Strategy};
use solidcraft_doc::{ModelState, SolvedSketch};
use solidcraft_geom::Seg2ArcFit;
use solidcraft_math::ArcMap;
use solidcraft_math::prelude::*;
use solidcraft_sketch::{Curve, CurveKind, LinkSource, Sketch};

use super::manufacture_plane::{Plane, frame_of};
use super::manufacture_toolpath::Frame;
use crate::{Sel, Session};

/// How far a free-form curve's arcs may stand from it (mm; .0002 in).
const FIT: f64 = 0.005;

/// A sketch leaning less than this (the sine of the angle) lies at right angles to the tool axis.
const LEVEL: f64 = 1e-6;

/// The sketch picks of `op`: a trace's, or those its boundary is drawn by.
fn picks_of(op: &Operation) -> Option<&[SketchCurves]> {
    if let Some(Boundary3d::Sketch { sketch_curves, .. }) = super::manufacture_boundary::boundary_of(op) {
        return Some(sketch_curves);
    }
    match op.kind.strategy()? {
        Strategy::Trace { sketch_curves, .. } if !sketch_curves.is_empty() => Some(sketch_curves),
        _ => None,
    }
}

/// The curves the kept `id` names in `sketch`: one curve, or all of a text's.
fn curves_named(sketch: &Sketch, id: &str) -> Vec<usize> {
    match sketch.curve_index(id) {
        Some(i) => vec![i],
        None => sketch.link_curves(id),
    }
}

/// The curves of `sketch` to follow for `picked`, by pick; all but the construction lines for none.
fn curves_picked<'a>(sketch: &Sketch, picked: &'a [String]) -> Vec<(Option<&'a str>, Vec<usize>)> {
    if picked.is_empty() {
        // The part's edges laid into a sketch made on one of its faces are not drawn by anyone, and
        // a projected line cut in pieces is followed by its pieces.
        let laid = |c: &Curve| c.link.as_ref().is_some_and(|l| sketch.links.iter().any(|k| k.id == *l && k.auto_face));
        let cut = |c: &Curve| sketch.curves.iter().any(|o| o.cut_from.as_ref() == Some(&c.id));
        let guide = |c: &Curve| c.construction || c.centerline || c.infinite || c.spline_guide_owner().is_some();
        let drawn = sketch.curves.iter().enumerate().filter(|(_, c)| !guide(c) && !laid(c) && !cut(c));
        return vec![(None, drawn.map(|(i, _)| i).collect())];
    }
    let mut seen = std::collections::BTreeSet::new();
    // A curve picked by itself and with its text is followed once.
    picked
        .iter()
        .map(|id| (Some(id.as_str()), curves_named(sketch, id)))
        .map(|(id, c)| (id, c.into_iter().filter(|i| seen.insert(*i)).collect()))
        .collect()
}

/// What a sketch pick reads as in a line about it.
fn said(name: &str, id: Option<&str>) -> String {
    id.map_or_else(|| name.to_string(), |id| format!("{name}: {id}"))
}

/// `solved`'s curve `i` in `frame`, as lines and arcs end to end; `None` when it can't be read.
fn curve_in(frame: &Frame, solved: &SolvedSketch, i: usize) -> Option<Vec<Seg2>> {
    let plane = &solved.plane;
    let place = |p: Vec2| {
        let q = plane.origin + plane.x * p.x + plane.y * p.y;
        let q = frame.point_in([q.x, q.y, q.z]);
        Vec2::new(q[0], q[1])
    };
    // Looked at from its back a sketch is mirrored, and its arcs turn the other way.
    let turn = ArcMap::rigid(place);
    let mut out = Vec::new();
    for s in solved.sketch.exact_pieces(i) {
        out.extend(s.mapped(place, turn).fit_arcs(FIT)?);
    }
    (!out.is_empty()).then_some(out)
}

/// The paths `picks` give in `frame`, one a curve, and each pick left out with why.
pub(crate) fn sketch_paths(st: &ModelState, frame: &Frame, picks: &[SketchCurves]) -> (Vec<Vec<Seg2>>, Vec<(String, String)>) {
    let (mut paths, mut left) = (Vec::new(), Vec::new());
    for pick in picks {
        let Some(solved) = st.sketch(pick.sketch) else {
            left.push(("a sketch".to_string(), "the sketch is no longer in the design (or is suppressed)".to_string()));
            continue;
        };
        let across = [solved.plane.x, solved.plane.y].map(|d| frame.dir_in([d.x, d.y, d.z])[2].abs());
        if across.iter().any(|lean| !(*lean <= LEVEL)) {
            left.push((solved.name.clone(), "the sketch is not at right angles to the tool: only level sketches are followed".to_string()));
            continue;
        }
        for (id, curves) in curves_picked(&solved.sketch, &pick.curves) {
            if curves.is_empty() {
                // Nothing of its own left to follow: gone, or picked twice.
                if id.is_none_or(|id| curves_named(&solved.sketch, id).is_empty()) {
                    let why = if id.is_some() { "it is no longer in the sketch" } else { "the sketch has no lines to follow" };
                    left.push((said(&solved.name, id), why.to_string()));
                }
                continue;
            }
            let read: Vec<Option<Vec<Seg2>>> = curves.into_iter().map(|i| curve_in(frame, solved, i)).collect();
            if read.iter().any(Option::is_none) {
                left.push((said(&solved.name, id), "a curve of it could not be read as lines and arcs".to_string()));
            }
            paths.extend(read.into_iter().flatten());
        }
    }
    (paths, left)
}

/// The height (mm) of the lowest sketch of `picks` along `plane`'s tool axis in `setup` (`None`: its
/// WCS); `None` with none left in the design.
pub fn trace_sketch_level(s: &Session, st: &ModelState, setup: &str, plane: Option<&Plane>, picks: &[SketchCurves]) -> Option<f64> {
    let frame = frame_of(s.doc.manufacture.setup(setup)?, plane)?;
    let height = |pick: &SketchCurves| st.sketch(pick.sketch).map(|k| frame.point_in([k.plane.origin.x, k.plane.origin.y, k.plane.origin.z])[2]);
    picks.iter().filter_map(height).reduce(f64::min)
}

/// What a toolpath that follows sketch curves depends on in the design's sketches: where each picked one lies and
/// the curves followed in it. `None` for an operation that follows none.
pub(crate) fn sketch_key(s: &Session, op: &Operation) -> Option<u64> {
    use std::hash::{Hash, Hasher};
    let picks = picks_of(op)?;
    let mut h = std::collections::hash_map::DefaultHasher::new();
    let st = s.world_state().ok()?;
    for pick in picks {
        let Some(solved) = st.sketch(pick.sketch) else {
            pick.sketch.hash(&mut h);
            continue;
        };
        for v in [solved.plane.origin, solved.plane.x, solved.plane.y] {
            [v.x, v.y, v.z].map(f64::to_bits).hash(&mut h);
        }
        for (id, curves) in curves_picked(&solved.sketch, &pick.curves) {
            id.hash(&mut h);
            for piece in curves.into_iter().flat_map(|i| solved.sketch.exact_pieces(i)) {
                format!("{piece:?}").hash(&mut h);
            }
        }
    }
    Some(h.finish())
}

/// [`sketch_key`] as a number that is the same from one run of the app to the next; `None` for an
/// operation that follows no sketch, `Some(None)` for a sketch that can't be read.
pub(super) fn sketch_print(s: &Session, op: &Operation) -> Option<Option<String>> {
    let picks = picks_of(op)?;
    let Ok(st) = s.world_state() else { return Some(None) };
    let mut text = String::new();
    for pick in picks {
        let Some(solved) = st.sketch(pick.sketch) else {
            text.push_str(&format!("gone {};", pick.sketch));
            continue;
        };
        let p = &solved.plane;
        text.push_str(&format!("{:?};", [p.origin, p.x, p.y].map(|v| [v.x, v.y, v.z])));
        for (id, curves) in curves_picked(&solved.sketch, &pick.curves) {
            text.push_str(&format!("{id:?}:"));
            curves.into_iter().flat_map(|i| solved.sketch.exact_pieces(i)).for_each(|piece| text.push_str(&format!("{piece:?};")));
        }
    }
    Some(Some(super::manufacture_shape_print::written_print(&text)))
}

/// What a trace keeps of the picked `sel`: the sketch and the id of the curve in it, or of the text
/// it is part of. `None` for anything that is no sketch curve.
pub fn trace_sketch_pick(s: &Session, sel: &Sel) -> Option<(u64, String)> {
    let (sketch, id) = match sel {
        Sel::ExternalSketchCurve { sketch, id } | Sel::SketchCurve { id, sketch: Some(sketch) } => (*sketch, id),
        _ => return None,
    };
    let st = s.world_state().ok()?;
    let solved = &st.sketch(sketch)?.sketch;
    let curve = solved.curves.get(solved.curve_index(id)?)?;
    let text = curve.link.as_ref().filter(|l| solved.links.iter().any(|k| k.id == **l && matches!(k.source, LinkSource::Text { .. })));
    Some((sketch, text.unwrap_or(id).clone()))
}

/// What a kept sketch pick is, for its row in the form: the sketch's name, and the text's words or
/// the kind of line; the whole sketch for no `id`. `None` when it is gone.
pub fn trace_sketch_words(s: &Session, sketch: u64, id: Option<&str>) -> Option<(String, Option<String>)> {
    let st = s.world_state().ok()?;
    let solved = st.sketch(sketch)?;
    let Some(id) = id else { return Some((solved.name.clone(), None)) };
    let words = match solved.sketch.links.iter().find(|l| l.id == id).map(|l| &l.source) {
        Some(LinkSource::Text { text, .. }) => text.clone(),
        _ => match solved.sketch.curves.get(solved.sketch.curve_index(id)?)?.kind {
            CurveKind::Line { .. } => "line".to_string(),
            CurveKind::Arc { .. } => "arc".to_string(),
            CurveKind::Circle { .. } => "circle".to_string(),
            _ => "curve".to_string(),
        },
    };
    Some((solved.name.clone(), Some(words)))
}
