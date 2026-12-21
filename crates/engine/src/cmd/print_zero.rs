//! Moving the part so the print's zero is the model's origin (George, 2026-12-21: "When the
//! origin on the print is not the origin in the model move it to match the print"; his pick: a
//! button, never by itself). The print's zero along each model axis is the flat face its
//! ordinate dimensions are measured from: the face level the most rows put a hole a printed
//! distance from (two rows at least). `print.rows` lists it; `print.zero_move` moves the print's
//! bodies there as one move in the history, with the print's notes and places, one undo step.

use serde_json::{Value, json};
use solidcraft_doc::manufacture_print::{PrintCandidate, PrintRecord};
use solidcraft_kernel::FaceSurface;

use super::CommandSpec;
use crate::params::bad;
use crate::schema::print_features::{PrintZeroListed, PrintZeroMoved, PrintZeroParams};
use crate::schema::{TypedContract, output_schema_for};
use crate::{EngineError, Result, Session};

const CMD: &str = "print.zero_move";
const CONTRACT: TypedContract<PrintZeroParams> = TypedContract::new();

/// How near two places count as the same, mm.
const SAME_MM: f64 = 1e-3;
/// How many rows must measure from one face level for it to be the print's zero on that axis.
const MIN_ROWS: u32 = 2;
/// Most face levels counted per axis.
const MAX_LEVELS: usize = 1_000;

pub static COMMANDS: &[CommandSpec] = &[CommandSpec::new(CMD, "Move Part to Print Zero", crate::checked!("print.zero_move", zero_move))
    .begins_edit()
    .icon("move")
    .contract(&CONTRACT)
    .output(output_schema_for::<PrintZeroMoved>)
    .params(
        "plane (the print's, from print.to_model) → moved_mm: [x,y,z], bodies. Moves the print's bodies (solid.move) so the print's \
         zero (the face its ordinate dimensions are measured from, on each axis two or more of them agree on) is the model's \
         origin; the print's notes go with it. Refused when no zero is found or the part is already there. One undo step.",
    )];

/// The print's zero: on each model axis, the face level its ordinates are measured from (none
/// where fewer than [`MIN_ROWS`] rows agree), and how far the part moves to put it on the origin.
pub(super) fn zero_of(s: &Session, record: &PrintRecord) -> Option<PrintZeroListed> {
    let st = s.world_state().ok()?;
    // (axis, level mm, rows) for each face level a row measures a hole from.
    let mut levels: Vec<(usize, f64, u32)> = Vec::new();
    for row in &record.rows {
        let Some(size) = &row.size else { continue };
        if row.left_off || !matches!(size.status.as_str(), "matched" | "outside") {
            continue;
        }
        let Some(cand) = size.candidates.first().filter(|c| c.what == "hole_to_face") else { continue };
        let mut seen: Vec<(usize, f64)> = Vec::new();
        for (axis, level) in measured_from(&st, cand) {
            if seen.iter().any(|(a, l)| *a == axis && (l - level).abs() <= SAME_MM) {
                continue;
            }
            seen.push((axis, level));
            if let Some(found) = levels.iter_mut().find(|(a, l, _)| *a == axis && (l - level).abs() <= SAME_MM) {
                found.2 += 1;
            } else if levels.len() < MAX_LEVELS {
                levels.push((axis, level, 1));
            }
        }
    }
    let mut zero_mm = [None; 3];
    for (axis, slot) in zero_mm.iter_mut().enumerate() {
        // The most rows; on a tie, the lower level (a print's zero is most often its lower left).
        let best = levels.iter().filter(|(a, _, n)| *a == axis && *n >= MIN_ROWS).fold(None::<(f64, u32)>, |best, (_, l, n)| match best {
            Some((bl, bn)) if bn > *n || (bn == *n && bl <= *l) => Some((bl, bn)),
            _ => Some((*l, *n)),
        });
        *slot = best.map(|(l, _)| l);
    }
    if zero_mm.iter().all(Option::is_none) {
        return None;
    }
    let move_mm = [-zero_mm[0].unwrap_or(0.0), -zero_mm[1].unwrap_or(0.0), -zero_mm[2].unwrap_or(0.0)];
    Some(PrintZeroListed { zero_mm, at_origin: move_mm.iter().all(|m| m.abs() <= SAME_MM), move_mm })
}

/// The (axis, level) of each flat face square to a model axis that a hole of `cand` sits its
/// printed distance from.
fn measured_from(st: &solidcraft_doc::ModelState, cand: &PrintCandidate) -> Vec<(usize, f64)> {
    let mut out = Vec::new();
    for f in &cand.faces {
        let Some(b) = st.body(&f.body) else { continue };
        let Some(FaceSurface::Plane { normal, point }) = solidcraft_kernel::face_surface(&b.body, f.index) else { continue };
        let n = [normal.x, normal.y, normal.z];
        let Some(axis) = (0..3).find(|k| n[*k].abs() >= 1.0 - 1e-9) else { continue };
        let level = [point.x, point.y, point.z][axis];
        if cand.at.iter().any(|a| ((a[axis] - level).abs() - cand.size).abs() <= SAME_MM) {
            out.push((axis, level));
        }
    }
    out
}

fn zero_move(s: &mut Session, p: &Value) -> Result<Value> {
    let request: PrintZeroParams = crate::schema::read(CMD, p)?;
    let index = s
        .doc
        .manufacture
        .prints
        .iter()
        .position(|r| r.plane == request.plane)
        .ok_or_else(|| bad(CMD, format!("no print on annotation plane {}", request.plane)))?;
    let record = s.doc.manufacture.prints[index].clone();
    let zero = zero_of(s, &record)
        .ok_or_else(|| bad(CMD, "no zero found on the print: fewer than two of its ordinate dimensions are measured from one face"))?;
    if zero.at_origin {
        return Err(bad(CMD, "the part is already at the print's zero"));
    }
    // The bodies the print's rows were measured on (never a fixture or stock body beside it).
    let mut bodies: Vec<String> = Vec::new();
    for row in &record.rows {
        for c in row.size.iter().flat_map(|z| z.candidates.iter()) {
            for f in &c.faces {
                if !bodies.contains(&f.body) {
                    bodies.push(f.body.clone());
                }
            }
        }
    }
    if bodies.is_empty() {
        return Err(bad(CMD, "the print names no body of the model"));
    }
    let t = zero.move_mm;
    let translate: Vec<String> = t.iter().map(|v| format!("{v} mm")).collect();
    s.execute("solid.move", &json!({"bodies": bodies, "translate": translate}))?;

    // The print's places and its waiting notes go with the part.
    let shift = |a: &mut [f64; 3]| {
        for k in 0..3 {
            a[k] += t[k];
        }
    };
    let mut moved = record;
    for row in &mut moved.rows {
        if let Some(size) = &mut row.size {
            for c in &mut size.candidates {
                c.at.iter_mut().for_each(shift);
            }
        }
        if let Some(id) = row.note
            && let Some(note) = s.doc_mut().notes.iter_mut().find(|n| n.id == id)
        {
            note.anchor.x += t[0];
            note.anchor.y += t[1];
            note.anchor.z += t[2];
        }
    }
    super::manufacture::manufacture(s).prints[index] = moved;
    serde_json::to_value(PrintZeroMoved { moved_mm: t, bodies }).map_err(|e| EngineError::Other(e.to_string()))
}
