//! Moving the part so the print's zero is the model's origin (George, 2026-12-21: "When the
//! origin on the print is not the origin in the model move it to match the print"; his pick: a
//! button, never by itself). The print's zero along a model axis is the flat face or the hole's
//! center a row of its ordinate dimensions is counted from: a print with no 0, or a row that fits
//! two places on the part, gives none, and the part doesn't move that way. `print.rows` lists it;
//! `print.zero_move` moves the print's bodies there as one move in the history, with the print's
//! notes, planes and places, one undo step.

use std::collections::HashMap;

use cad_geom::callout_place::Zero;
use serde_json::{Value, json};
use solidcraft_doc::manufacture_print::{PrintCandidate, PrintOrdinates, PrintRecord, PrintRow};
use solidcraft_doc::{ModelState, PlaneRef};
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
/// How many of a row's ordinates must measure from one face level for it to be the print's zero on that axis.
const MIN_ROWS: u32 = 2;
/// The same from a hole's center: with holes and sides all about, two agree by chance.
const MIN_ROWS_HOLE: u32 = 3;
/// Most face levels counted for one row of ordinates.
const MAX_LEVELS: usize = 1_000;

pub static COMMANDS: &[CommandSpec] = &[CommandSpec::new(CMD, "Move Part to Print Zero", crate::checked!("print.zero_move", zero_move))
    .begins_edit()
    .icon("move")
    .contract(&CONTRACT)
    .output(output_schema_for::<PrintZeroMoved>)
    .params(
        "plane (the print's, from print.to_model) → moved_mm: [x,y,z], moved_in, bodies, left_in_place (bodies not moved), setups (carried), setups_left (on other parts), shared (bodies a carried and a staying setup both name, not moved). Moves the print's bodies (solid.move) so the print's \
         zero (the face or hole center a row of ordinate dimensions is counted from: a printed 0 with two or more of them that agree, three from a hole) is the model's \
         origin; an axis with none stays; the print's notes go with it. Each setup on the moved part goes with it (its zero, \
         all its part bodies, picked stock and design fixture bodies; their toolpaths out of date); setups on other parts stay. Refused when no zero is found or \
         the part is already there. One undo step.",
    )];

/// The print's zero and what it was told from.
struct Found {
    listed: PrintZeroListed,
    /// The bodies its ordinates are measured on.
    bodies: Vec<String>,
}

/// The print's zero for `print.rows`: on each model axis, the face level a row of ordinates is
/// measured from, and how far the part moves to put it on the origin.
pub(super) fn zero_of(s: &Session, record: &PrintRecord) -> Option<PrintZeroListed> {
    found(s, record).map(|f| f.listed)
}

/// The print's zero as each row counted from one has it: its own row of ordinates', on the side of
/// the 0 it stands at; else, where that row tells none, the print's.
pub(super) fn of_rows(s: &Session, record: &PrintRecord) -> HashMap<u32, Zero> {
    let Ok(st) = s.world_state() else { return HashMap::new() };
    let print = found(s, record).map_or([None; 3], |f| f.listed.zero_mm);
    let mut out: HashMap<u32, Zero> = HashMap::new();
    for line in &record.ordinates {
        let own = level_of(&st, record, line).map(|(level, _)| level);
        for (number, side) in line.after.iter().map(|n| (n, 1.0)).chain(line.before.iter().map(|n| (n, -1.0))) {
            let zero = out.entry(*number).or_insert(Zero { at: print, ..Zero::default() });
            if let Some(l) = own {
                (zero.at, zero.toward) = ([None; 3], [0.0; 3]);
                (zero.at[l.axis], zero.toward[l.axis]) = (Some(l.mm), l.toward * side);
            }
        }
    }
    out
}

/// Only a printed 0 with its row of ordinates gives a zero (George, 2026-12-23: "it moved random
/// since the print has no zero"). Each row gives one axis ([`level_of`]); two rows that disagree on
/// an axis give no zero there: never a guess.
fn found(s: &Session, record: &PrintRecord) -> Option<Found> {
    let st = s.world_state().ok()?;
    let mut zero_mm = [None; 3];
    let mut disagree = [false; 3];
    let mut bodies: Vec<String> = Vec::new();
    for (level, on) in record.ordinates.iter().filter_map(|line| level_of(&st, record, line)) {
        match zero_mm[level.axis] {
            Some(mm) if f64::abs(mm - level.mm) > SAME_MM => disagree[level.axis] = true,
            Some(_) => {}
            None => zero_mm[level.axis] = Some(level.mm),
        }
        for body in on {
            if !bodies.contains(&body) {
                bodies.push(body);
            }
        }
    }
    for axis in (0..3).filter(|k| disagree[*k]) {
        zero_mm[axis] = None;
    }
    if zero_mm.iter().all(Option::is_none) {
        return None;
    }
    if bodies.is_empty() {
        // Counted from hole to hole, which names no body: the ones the print's sizes are on.
        for body in record.rows.iter().flat_map(voting_any).flat_map(bodies_of) {
            if !bodies.contains(&body) {
                bodies.push(body);
            }
        }
    }
    let move_mm = zero_mm.map(|z| z.map_or(0.0, |z| -z));
    let listed = PrintZeroListed { zero_mm, at_origin: move_mm.iter().all(|m| m.abs() <= SAME_MM), move_mm };
    Some(Found { listed, bodies })
}

/// The one level enough of a row's dimensions are measured from ([`MIN_ROWS`]), all on the side the
/// row counts to (`toward` 0 when that could be either), and the bodies they are on. None when two
/// are as good as each other.
fn level_of(st: &ModelState, record: &PrintRecord, line: &PrintOrdinates) -> Option<(Level, Vec<String>)> {
    let row = |n: &u32| record.rows.iter().find(|r| r.number == *n);
    let counted = line.after.iter().filter_map(row).map(|r| (r, 1.0)).chain(line.before.iter().filter_map(row).map(|r| (r, -1.0)));
    // Each row's places, with the size each is one of.
    let places: Vec<Vec<(Level, &PrintCandidate)>> = counted
        .map(|(r, side)| {
            let from = |c| measured_from(st, c).into_iter().map(move |l| (Level { toward: l.toward * side, ..l }, c));
            voting(r).flat_map(from).collect()
        })
        .collect();
    let mut levels: Vec<Level> = Vec::new();
    for row in &places {
        let mut seen: Vec<Level> = Vec::new();
        for (from, _) in row {
            if seen.iter().any(|l| l.same(from)) {
                continue;
            }
            if let Some(l) = levels.iter_mut().find(|l| l.same(from)) {
                l.rows += 1;
                l.flat |= from.flat;
            } else if levels.len() < MAX_LEVELS {
                levels.push(*from);
            }
            seen.push(*from);
        }
    }
    levels.retain(|l| l.rows >= if l.flat { MIN_ROWS } else { MIN_ROWS_HOLE });
    let most = levels.iter().map(|l| l.rows).max().unwrap_or(0);
    let best: Vec<Level> = levels.into_iter().filter(|l| l.rows == most).collect();
    let mut level = *best.first()?;
    if best.iter().any(|l| l.axis != level.axis || (l.mm - level.mm).abs() > SAME_MM) {
        return None;
    }
    let on = places.iter().flatten().filter(|(l, _)| l.same(&level)).flat_map(|(_, c)| bodies_of(c)).collect();
    // Counted either way as well, holes alike on both sides of it: the way isn't told.
    if best.len() > 1 {
        level.toward = 0.0;
    }
    Some((level, on))
}

/// A flat face square to a model axis, or a hole's center, the way along the axis the print counts
/// from it (1 or -1), and how many of a row's dimensions are measured from it.
#[derive(Clone, Copy)]
struct Level {
    axis: usize,
    mm: f64,
    /// On a flat face, not only at a hole's center.
    flat: bool,
    toward: f64,
    rows: u32,
}

impl Level {
    fn same(&self, other: &Level) -> bool {
        self.axis == other.axis && self.toward == other.toward && (self.mm - other.mm).abs() <= SAME_MM
    }
}

/// What a row could measure as an ordinate: a hole from a face, one face from another, or a hole
/// from a hole or a round part's axis. Its place in a row of ordinates says it is one, so a size
/// that is also something else still counts; only its best match may be outside the limits. None for
/// a row left off or matched to nothing.
fn voting(row: &PrintRow) -> impl Iterator<Item = &PrintCandidate> {
    voting_any(row).filter(|c| matches!(c.what.as_str(), "hole_to_face" | "distance" | "hole_spacing" | "hole_from_axis"))
}

/// Every size of the part a row could be.
fn voting_any(row: &PrintRow) -> impl Iterator<Item = &PrintCandidate> {
    let size = row.size.as_ref().filter(|s| !row.left_off && matches!(s.status.as_str(), "matched" | "several" | "outside"));
    size.into_iter().flat_map(|size| {
        let fits = move |(k, c): &(usize, &PrintCandidate)| *k == 0 || super::print_accept::limits_hold(c, size) != Some(false);
        size.candidates.iter().enumerate().filter(fits).map(|(_, c)| c)
    })
}

fn bodies_of(cand: &PrintCandidate) -> impl Iterator<Item = String> {
    cand.faces.iter().map(|f| f.body.clone())
}

/// Each place `cand` could be counted from along a model axis: a flat face square to it, or a hole's
/// center, that another face or hole of it sits its size from.
fn measured_from(st: &ModelState, cand: &PrintCandidate) -> Vec<Level> {
    let mut out = Vec::new();
    // Either of two places its size apart along an axis can be the one counted from.
    let mut pair = |axis: usize, (a, a_flat): (f64, bool), (b, b_flat): (f64, bool)| {
        if ((b - a).abs() - cand.size).abs() <= SAME_MM {
            out.push(Level { axis, mm: a, flat: a_flat, toward: (b - a).signum(), rows: 1 });
            out.push(Level { axis, mm: b, flat: b_flat, toward: (a - b).signum(), rows: 1 });
        }
    };
    if cand.what == "hole_spacing" {
        for (i, a) in cand.at.iter().enumerate() {
            for b in &cand.at[i + 1..] {
                (0..3).for_each(|k| pair(k, (a[k], false), (b[k], false)));
            }
        }
        return out;
    }
    let mut flats: Vec<(usize, f64)> = Vec::new();
    for f in &cand.faces {
        match st.body(&f.body).and_then(|b| solidcraft_kernel::face_surface(&b.body, f.index)) {
            Some(FaceSurface::Plane { normal, point }) => {
                let n = [normal.x, normal.y, normal.z];
                if let Some(axis) = (0..3).find(|k| n[*k].abs() >= 1.0 - 1e-9) {
                    flats.push((axis, [point.x, point.y, point.z][axis]));
                }
            }
            _ if cand.what == "hole_from_axis" => {
                let Some((origin, axis)) = super::print_faces::axis_of(st, &f.body, f.index) else { continue };
                let (o, along) = (<[f64; 3]>::from(origin), <[f64; 3]>::from(axis));
                for k in (0..3).filter(|k| along[*k].abs() <= 1e-6) {
                    cand.at.iter().for_each(|at| pair(k, (o[k], false), (at[k], false)));
                }
            }
            _ => {}
        }
    }
    for (i, (axis, mm)) in flats.iter().enumerate() {
        cand.at.iter().for_each(|at| pair(*axis, (*mm, true), (at[*axis], false)));
        if cand.what == "distance" {
            flats[i + 1..].iter().filter(|(other, _)| other == axis).for_each(|(_, l)| pair(*axis, (*mm, true), (*l, true)));
        }
    }
    out
}

/// The print's planes and the places its annotations were picked at go with the moved bodies, so
/// each dimension is found again on the edges it was put on. An edge with no name of its own is
/// found by that place alone: left behind, it gives whichever edge now stands there.
fn carry_annotations(doc: &mut solidcraft_doc::Document, planes: &[u64], bodies: &[String], t: [f64; 3]) {
    use solidcraft_doc::annotations::PlaneSource;
    use solidcraft_sketch::LinkSource;
    for plane in &mut doc.annotations.planes {
        if planes.contains(&plane.id)
            && let PlaneSource::Plane { plane: PlaneRef::Custom { plane } } = &mut plane.on
        {
            plane.origin.x += t[0];
            plane.origin.y += t[1];
            plane.origin.z += t[2];
        }
        for link in plane.sketch.links.iter_mut().filter(|l| l.placement.is_none()) {
            if let LinkSource::Edge { body, at } | LinkSource::Face { body, at } | LinkSource::Vertex { body, at } = &mut link.source
                && bodies.contains(body)
            {
                at.x += t[0];
                at.y += t[1];
                at.z += t[2];
            }
        }
    }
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
    let Found { listed: zero, mut bodies } = found(s, &record).ok_or_else(|| {
        bad(CMD, "no zero found on the print: it needs a printed 0 with two or more dimensions counted from it that fit one place on the part")
    })?;
    if zero.at_origin {
        return Err(bad(CMD, "the part is already at the print's zero"));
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
    let fixtures = super::manufacture_fixture_piece::fixture_piece_bodies(s);
    let names: Vec<String> = s.world_state()?.bodies.iter().map(|b| b.name.clone()).filter(|n| !fixtures.contains(n)).collect();
    let named_by = |setup: &solidcraft_doc::manufacture::model::Setup| -> (Vec<String>, Vec<String>) {
        // Its part bodies (all but its fixtures when it names none), then its stock and fixtures.
        let part: Vec<String> = if setup.part_bodies.is_empty() {
            names.iter().filter(|n| !setup.fixture_bodies.contains(n)).cloned().collect()
        } else {
            setup.part_bodies.clone()
        };
        (part, setup.fixture_bodies.iter().cloned().chain(setup.stock.bodies()).collect())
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

    let planes: Vec<u64> = std::iter::once(record.plane).chain(record.views.iter().map(|v| v.plane)).collect();
    carry_annotations(s.doc_mut(), &planes, &bodies, t);
    // The print's places, its waiting notes and its views laid over the part go with the part.
    let shift = |a: &mut [f64; 3]| {
        for k in 0..3 {
            a[k] += t[k];
        }
    };
    let mut moved = record;
    for row in &mut moved.rows {
        row.places.iter_mut().for_each(|p| shift(&mut p.at));
        if let Some(size) = &mut row.size {
            for c in &mut size.candidates {
                c.at.iter_mut().for_each(shift);
                c.places.iter_mut().for_each(|p| shift(&mut p.at));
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
