//! Moving the part so the print's zero is the model's origin (George, 2026-12-21: "When the
//! origin on the print is not the origin in the model move it to match the print"; his pick: a
//! button, never by itself). The print's zero along each model axis is the flat face its
//! ordinate dimensions are measured from: the face level the most rows put a hole a printed
//! distance from (two rows at least). `print.rows` lists it; `print.zero_move` moves the print's
//! bodies there as one move in the history, with the print's notes and places, one undo step.

use serde_json::{Value, json};
use solidcraft_doc::manufacture_print::{PrintCandidate, PrintRecord, PrintRow};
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
        "plane (the print's, from print.to_model) → moved_mm: [x,y,z], moved_in, bodies, left_in_place (bodies not moved), setups (carried), setups_left (on other parts), shared (bodies a carried and a staying setup both name, not moved). Moves the print's bodies (solid.move) so the print's \
         zero (the face its ordinate dimensions are measured from, on each axis two or more of them agree on) is the model's \
         origin; the print's notes go with it. Each setup on the moved part goes with it (its zero, \
         all its part bodies, picked stock and design fixture bodies; their toolpaths out of date); setups on other parts stay. Refused when no zero is found or \
         the part is already there. One undo step.",
    )];

/// The print's zero: on each model axis, the face level its ordinates are measured from (none
/// where fewer than [`MIN_ROWS`] rows agree), and how far the part moves to put it on the origin.
pub(super) fn zero_of(s: &Session, record: &PrintRecord) -> Option<PrintZeroListed> {
    let st = s.world_state().ok()?;
    // (axis, level mm, rows) for each face level a row measures a hole from.
    let mut levels: Vec<(usize, f64, u32)> = Vec::new();
    for cand in record.rows.iter().filter_map(voting) {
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

/// A row's hole-to-face measure, when it is the row's own (first) one and the row counts: matched
/// or outside its limits, and not left off.
fn voting(row: &PrintRow) -> Option<&PrintCandidate> {
    let size = row.size.as_ref()?;
    if row.left_off || !matches!(size.status.as_str(), "matched" | "outside") {
        return None;
    }
    size.candidates.first().filter(|c| c.what == "hole_to_face")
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
    // The bodies the zero was found on: those of the rows that measure from it (never a fixture,
    // stock or other body a later guess of some row happens to name).
    let mut bodies: Vec<String> = Vec::new();
    for c in record.rows.iter().filter_map(voting) {
        for f in &c.faces {
            if !bodies.contains(&f.body) {
                bodies.push(f.body.clone());
            }
        }
    }
    if bodies.is_empty() {
        return Err(bad(CMD, "the print names no body of the model"));
    }
    // Setups go with their part (George's rules: nothing in a setup is locked, nothing refuses).
    // A setup is carried when one of its part bodies moves: all its part bodies, its picked
    // stock body and its design fixture bodies move too, the rest of it is carried by
    // `Setup::carry_with_part`, and its toolpaths go out of date (the setup is in their key). A
    // setup on another part stays exactly as it is, and so does a body it shares with a carried
    // one (both are named). Vera on #593.
    let names: Vec<String> = s.world_state()?.bodies.iter().map(|b| b.name.clone()).collect();
    let named_by = |setup: &solidcraft_doc::manufacture::model::Setup| -> (Vec<String>, Vec<String>) {
        // Its part bodies (all but its fixtures when it names none), then its stock and fixtures.
        let part: Vec<String> = if setup.part_bodies.is_empty() {
            names.iter().filter(|n| !setup.fixture_bodies.contains(n)).cloned().collect()
        } else {
            setup.part_bodies.clone()
        };
        let stock = match &setup.stock {
            solidcraft_doc::manufacture::model::Stock::Body { body } => Some(body.clone()),
            _ => None,
        };
        (part, setup.fixture_bodies.iter().cloned().chain(stock).collect())
    };
    let voting = bodies.clone();
    let carried: Vec<bool> = s.doc.manufacture.setups.iter().map(|x| named_by(x).0.iter().any(|b| voting.contains(b))).collect();
    let mut staying_bodies: Vec<String> = Vec::new();
    for (setup, carry) in s.doc.manufacture.setups.iter().zip(&carried) {
        let (part, held) = named_by(setup);
        if *carry {
            for body in part.into_iter().chain(held) {
                if names.contains(&body) && !bodies.contains(&body) {
                    bodies.push(body);
                }
            }
        } else {
            staying_bodies.extend(part.into_iter().chain(held));
        }
    }
    // A body a staying setup also names stays (the print's own bodies always move).
    let shared: Vec<String> = bodies.iter().filter(|b| !voting.contains(b) && staying_bodies.contains(b)).cloned().collect();
    bodies.retain(|b| !shared.contains(b));
    let pick = |want: bool| -> Vec<String> {
        s.doc.manufacture.setups.iter().zip(&carried).filter(|(_, c)| **c == want).map(|(x, _)| x.name.clone()).collect()
    };
    let (setups, setups_left) = (pick(true), pick(false));
    // Every other body stays where it is, and the answer names it.
    let left: Vec<String> = names.into_iter().filter(|n| !bodies.contains(n)).collect();
    let t = zero.move_mm;
    let translate: Vec<String> = t.iter().map(|v| format!("{v} mm")).collect();
    s.execute("solid.move", &json!({"bodies": bodies, "translate": translate}))?;

    // The print's places, its waiting notes and its views laid over the part go with the part.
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
    super::print_views::carry(s, &moved.laid, t);
    let mfg = super::manufacture::manufacture(s);
    mfg.prints[index] = moved;
    for (setup, carry) in mfg.setups.iter_mut().zip(&carried) {
        if *carry {
            setup.carry_with_part(t);
        }
    }
    serde_json::to_value(PrintZeroMoved { moved_mm: t, moved_in: t.map(|v| v / 25.4), bodies, left_in_place: left, setups, setups_left, shared })
        .map_err(|e| EngineError::Other(e.to_string()))
}
