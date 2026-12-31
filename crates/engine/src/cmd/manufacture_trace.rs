//! The sketch lines a boundary is drawn by, read as lines and arcs in the operation's frame.
//!
//! A sketch counts where it lies at right angles to the tool axis, at any height: what follows it
//! takes its depths from its own heights. A free-form curve (most of a text's) runs on arcs within
//! [`FIT`] of it.

use cad_values::{Seg2, Vec2};
use solidcraft_doc::manufacture::model::{Boundary3d, Operation, SketchCurves};
use solidcraft_doc::{ModelState, SolvedSketch};
use solidcraft_geom::Seg2ArcFit;
use solidcraft_math::ArcMap;
use solidcraft_math::prelude::*;
use solidcraft_sketch::{Curve, Sketch};

use super::manufacture_toolpath::Frame;
use crate::Session;

/// How far a free-form curve's arcs may stand from it (mm; .0002 in).
const FIT: f64 = 0.005;

/// A sketch leaning less than this (the sine of the angle) lies at right angles to the tool axis.
const LEVEL: f64 = 1e-6;

/// The sketch lines the boundary of `op` is drawn by.
fn picks_of(op: &Operation) -> Option<&[SketchCurves]> {
    match super::manufacture_boundary::boundary_of(op) {
        Some(Boundary3d::Sketch { sketch_curves, .. }) => Some(sketch_curves),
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
