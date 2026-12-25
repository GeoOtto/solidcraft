//! Compare Revs: what a customer changed between two revisions of a part. The two bodies are lined
//! up and matched face by face on their exact surfaces ([`cad_geom::rev_match`]), and what differs
//! is told as holes, pockets, slots and faces. Only the shape is compared, never the print.

use cad_geom::rev_changes::{Also, Change, Kind, Part, What, changes};
use cad_geom::rev_match::{FaceMatch, Limits, Measured, State};
use cad_geom::rev_place::{Placing, placings};
use cad_geom::rigid::Rigid3;
use serde_json::Value;
use solidcraft_kernel::Body;
use std::sync::atomic::{AtomicBool, Ordering};

use super::CommandSpec;
use super::manufacture_casting_feature::FeatureMap;
use super::rev_solid::{FaceRead, RevSolid, face_reads};
use crate::params::bad;
use crate::schema::rev_compare::{CompareRevsParams, RevAlso, RevChange, RevComparison, RevCounts, RevKind, RevPart, RevPlacing, RevWhat};
use crate::schema::{TypedContract, output_schema_for};
use crate::{Result, Session};

const CONTRACT: TypedContract<CompareRevsParams> = TypedContract::new();

pub static COMMANDS: &[CommandSpec] =
    &[CommandSpec::new("inspect.compare_revs", "Compare Revs", crate::checked!("inspect.compare_revs", compare_revs))
        .icon("compare")
        .contract(&CONTRACT)
        .output(output_schema_for::<RevComparison>)
        .params(
            "old, new: body names (default: the two selected bodies, or the design's only two, the first as the old one); placing?: which of the \
             answer's `placings` to tell the rest for (default 0, the best) → lined_up, loose, placings (share, as_it_lies, turned_deg, axes, shift, \
             apart_mm), faces: [old, new] counts, changes: a row for each feature that changed (what: moved | resized | offset | through | reshaped | slight | \
             outline | new | gone | unsure, with its amounts in mm; also: size | depth | sides | through | shape changed on it besides, sides being the width or length its two kinds give; old and new: kind, faces, at), unexplained_volume_mm3. Same means within \
             .0001 in. Only the shape is compared: threads, tolerances and notes are on the print",
        )];

/// Same is within .0001 in, and nearly the same within .001 in.
pub const REV_LIMITS: Limits = Limits { same: 0.002_54, near: 0.025_4 };
/// Another way round is offered when it explains this nearly as much as the best.
const NEAR_FIT: f64 = 0.05;

/// Two revisions compared: every face's answer, and the rows.
#[derive(Clone, Debug)]
pub struct RevCompared {
    /// The ways the old one lies on the new, best first; never empty.
    pub placings: Vec<Placing>,
    /// The rows for each of them, none where the two are not lined up.
    pub changes: Vec<Vec<Change>>,
    /// The new volume less the old (mm³), when both enclose one and the difference is more than
    /// faces the same within the limit leave room for.
    pub volume: Option<f64>,
}

/// Compare two revisions. `None` when `stop` says so.
///
/// # Errors
/// For a body without exact faces: which of the two.
pub fn compare_rev_bodies(old: &Body, new: &Body, stop: &dyn Fn() -> bool) -> std::result::Result<Option<RevCompared>, RevSide> {
    if old.is_mesh() {
        return Err(RevSide::Old);
    }
    if new.is_mesh() {
        return Err(RevSide::New);
    }
    let read = if solidcraft_cam_par::threads() <= 1 { read_in_turn([old, new], stop) } else { read_together([old, new], stop) };
    let Some(([x, y], [f, g])) = read else { return Ok(None) };
    let a = RevSolid::of(old, x).ok_or(RevSide::Old)?;
    let b = RevSolid::of(new, y).ok_or(RevSide::New)?;
    let Some(placings) = placings(&a, &b, REV_LIMITS, NEAR_FIT, stop) else { return Ok(None) };
    let mut rows = Vec::new();
    for p in &placings {
        if stop() {
            return Ok(None);
        }
        rows.push(if p.lined_up() {
            changes(a.shape(), b.shape(), &p.matches, &p.motion, REV_LIMITS, &|i| f.feature(i), &|i| g.feature(i))
        } else {
            Vec::new()
        });
    }
    let sizes = solidcraft_kernel::measure::measure_many(&[old, new]);
    let volume = match sizes.as_slice() {
        [Ok(x), Ok(y)] => {
            let room = REV_LIMITS.same * x.area.max(y.area);
            Some(y.volume - x.volume).filter(|v| v.abs() > room)
        }
        _ => None,
    };
    Ok(Some(RevCompared { placings, changes: rows, volume }))
}

/// Both bodies' faces, and which of them go together. `None` when stopped.
type Read = ([Vec<FaceRead>; 2], [FeatureMap; 2]);

/// On one core: `stop` itself is asked before every face.
fn read_in_turn([old, new]: [&Body; 2], stop: &dyn Fn() -> bool) -> Option<Read> {
    let faces = [face_reads(old, stop)?, face_reads(new, stop)?];
    let map = |body: &Body| (!stop()).then(|| FeatureMap::of(body));
    Some((faces, [map(old)?, map(new)?]))
}

/// On several. `stop` answers on this thread alone: it is asked here all the while and handed on.
fn read_together([old, new]: [&Body; 2], stop: &dyn Fn() -> bool) -> Option<Read> {
    let stopped = AtomicBool::new(stop());
    let heard = || stopped.load(Ordering::Relaxed);
    let read = |i: usize| {
        let body = if i.is_multiple_of(2) { old } else { new };
        let read = if i < 2 { (face_reads(body, &heard), None) } else { (None, (!heard()).then(|| FeatureMap::of(body))) };
        Ok::<_, std::convert::Infallible>(read)
    };
    let Ok(read) = solidcraft_cam_par::try_map_polled(4, read, &mut || {
        stopped.fetch_or(stop(), Ordering::Relaxed);
    });
    let mut read = read.into_iter();
    let mut next = || read.next().unwrap_or_default();
    let ((x, _), (y, _), (_, f), (_, g)) = (next(), next(), next(), next());
    Some(([x?, y?], [f?, g?]))
}

/// The rows of what changed, with the two lined up as fit `placing`.
#[must_use]
pub fn rows_of(found: &RevCompared, placing: usize) -> Vec<RevChange> {
    found.changes.get(placing).into_iter().flatten().map(row).collect()
}

/// One of the two revisions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RevSide {
    Old,
    New,
}

fn counts(m: &[FaceMatch]) -> RevCounts {
    let mut n = RevCounts::default();
    for m in m {
        *match m.state {
            State::Same => &mut n.same,
            State::AtPoints => &mut n.same_at_points,
            State::Slight => &mut n.slight,
            State::Outline => &mut n.outline,
            State::Changed => &mut n.changed,
            State::Unsure => &mut n.unsure,
        } += 1;
    }
    n
}

fn part(p: &Part) -> RevPart {
    let kind = match p.kind {
        Kind::Hole(diameter) => RevKind::Hole { diameter },
        Kind::Boss(diameter) => RevKind::Boss { diameter },
        Kind::Slot(width, length) => RevKind::Slot { width, length },
        Kind::Pocket(width, length) => RevKind::Pocket { width, length },
        Kind::Pad(width, length) => RevKind::Pad { width, length },
        Kind::Round(radius) => RevKind::Round { radius },
        Kind::Cone => RevKind::Cone,
        Kind::Flat => RevKind::Flat,
        Kind::Surface => RevKind::Surface,
    };
    RevPart { kind, faces: p.faces.clone(), at: p.at.into() }
}

fn row(c: &Change) -> RevChange {
    let what = match c.what {
        What::Moved(by) => RevWhat::Moved { by: by.into() },
        What::Resized(from_mm, to_mm) => RevWhat::Resized { from_mm, to_mm },
        What::Offset { out: out_mm, by } => RevWhat::Offset { out_mm, by: by.into() },
        What::Through(through) => RevWhat::Through { through },
        What::Reshaped => RevWhat::Reshaped,
        What::Slight { by, points } => RevWhat::Slight { by_mm: by, at_points: points },
        What::Outline => RevWhat::Outline,
        What::New => RevWhat::New,
        What::Gone => RevWhat::Gone,
        What::Unsure => RevWhat::Unsure,
    };
    let also = |a: &Also| match *a {
        Also::Size(from_mm, to_mm) => RevAlso::Size { from_mm, to_mm },
        Also::Depth(deeper_mm) => RevAlso::Depth { deeper_mm },
        Also::Sides => RevAlso::Sides,
        Also::Through(through) => RevAlso::Through { through },
        Also::Shape => RevAlso::Shape,
    };
    RevChange { what, also: c.also.iter().map(also).collect(), old: c.old.as_ref().map(part), new: c.new.as_ref().map(part) }
}

fn placed(p: &Placing) -> RevPlacing {
    let m = &p.motion;
    RevPlacing {
        share: p.share,
        as_it_lies: *m == Rigid3::IDENTITY,
        turned_deg: m.angle_to(&Rigid3::IDENTITY).to_degrees(),
        axes: [m.x.into(), m.y.into(), m.z.into()],
        shift: m.shift.into(),
        apart_mm: p.fit.apart,
    }
}

fn compare_revs(s: &mut Session, p: &Value) -> Result<Value> {
    let cmd = "inspect.compare_revs";
    let st = s.world_state()?;
    let (old, new) = super::compare::two_bodies(s, &st, p, cmd, ["old", "new"])?;
    let (Some(a), Some(b)) = (st.body(&old), st.body(&new)) else { return Err(bad(cmd, "no such body")) };
    let found = compare_rev_bodies(&a.body, &b.body, &super::compare::caller_cancelled).map_err(|side| {
        let name = if side == RevSide::Old { &old } else { &new };
        bad(cmd, format!("`{name}` is a mesh: it has no exact faces to compare"))
    })?;
    let Some(found) = found else { return Err(bad(cmd, "stopped")) };
    let placing = p.get("placing").and_then(Value::as_u64).map_or(0, |n| usize::try_from(n).unwrap_or(usize::MAX));
    let Some(best) = found.placings.get(placing) else {
        return Err(bad(cmd, format!("`placing` must be less than {}", found.placings.len())));
    };
    let rows = rows_of(&found, placing);
    Ok(serde_json::to_value(RevComparison {
        lined_up: best.lined_up(),
        loose: best.fit.loose(),
        placings: found.placings.iter().map(placed).collect(),
        placing,
        faces: [counts(&best.matches.old), counts(&best.matches.new)],
        unexplained_volume_mm3: found.volume.filter(|_| rows.is_empty() && best.lined_up()),
        changes: rows,
        old,
        new,
    })?)
}
