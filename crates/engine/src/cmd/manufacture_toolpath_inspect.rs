//! `cam.toolpath.inspect`: one picked move of an operation's toolpath, with its feed, its pass and
//! its distance to the part, measured on the part bodies' exact faces (never their meshes).
//! A click on a drawn toolpath in the view asks this; a whole pass or the whole toolpath is
//! picked from the ranges it gives.

use serde_json::Value;

use solidcraft_doc::manufacture::model::{MoveKind, Toolpath};
use solidcraft_kernel::api::Vec3;
use solidcraft_kernel::{Members, point_closest, segment_closest};

use super::CommandSpec;
use super::manufacture_toolpath::{Frame, current_toolpath, toolpath_frame};
use crate::params::bad;
use crate::schema::manufacture_toolpath_edit::{InspectParams, InspectResult, PartDistance};
use crate::schema::{TypedContract, output_schema_for};
use crate::{Result, Session};

const INSPECT: TypedContract<InspectParams> = TypedContract::new();

pub static COMMANDS: &[CommandSpec] = &[CommandSpec::new("cam.toolpath.inspect", "Inspect Toolpath Move", crate::checked!("cam.toolpath.inspect", inspect))
    .contract(&INSPECT)
    .output(output_schema_for::<InspectResult>)
    .noundo()
    .read_only()
    .params("operation: id; move: index; at?: [x,y,z] design → kind, feed, start, end, pass, pass_moves, moves, part: {distance, on_move, on_part, body} (exact faces)")];

fn v3(p: [f64; 3]) -> Vec3 {
    Vec3::new(p[0], p[1], p[2])
}

fn arr(v: Vec3) -> [f64; 3] {
    [v.x, v.y, v.z]
}

/// The move's own start and end in the toolpath's frame: where the tool was before it and where
/// it goes (a cycle: from its R plane down to the hole's bottom).
fn ends(t: &Toolpath, i: usize) -> Option<([f64; 3], [f64; 3])> {
    let m = t.moves.get(i)?;
    let before = t.moves[..i].iter().rev().find(|p| !matches!(p.kind, MoveKind::Section { .. })).map_or(m.to, |p| p.to);
    Some(match &m.kind {
        MoveKind::Cycle { depth, retract, .. } => {
            let a = m.axis;
            let n = (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt();
            let a = if n.is_finite() && n > 0.0 { [a[0] / n, a[1] / n, a[2] / n] } else { [0.0, 0.0, 1.0] };
            ([m.to[0], m.to[1], *retract], [m.to[0] - a[0] * depth, m.to[1] - a[1] * depth, m.to[2] - a[2] * depth])
        }
        _ => (before, m.to),
    })
}

/// The least distance from move `i` (design coordinates through `frame`) to the part bodies.
fn part_distance(
    st: &solidcraft_doc::ModelState,
    bodies: &[String],
    frame: &Frame,
    t: &Toolpath,
    i: usize,
    at: Option<[f64; 3]>,
) -> Option<PartDistance> {
    let m = t.moves.get(i)?;
    let (a, b) = ends(t, i)?;
    let (a, b) = (v3(frame.point_out(a)), v3(frame.point_out(b)));
    // An arc is measured from one exact point on it: the drawn vertex nearest the pick.
    let arc_point = if matches!(m.kind, MoveKind::Arc { .. }) {
        let drawn: Vec<[f64; 3]> = solidcraft_cam_toolpath::figures::polylines(t, usize::MAX)
            .into_iter()
            .flat_map(|p| p.points.into_iter().zip(p.moves).filter(|(_, k)| *k == i).map(|(q, _)| frame.point_out(q)).collect::<Vec<_>>())
            .collect();
        let pick = match at {
            Some(c) => drawn.iter().min_by(|p, q| d2(**p, c).total_cmp(&d2(**q, c))).copied(),
            None => drawn.get(drawn.len() / 2).copied(),
        };
        Some(v3(pick.unwrap_or(arr(b))))
    } else {
        None
    };
    let mut best: Option<PartDistance> = None;
    for name in bodies {
        let Some(body) = st.body(name) else { continue };
        let faces: Vec<usize> = (0..body.body.face_count()).collect();
        let d = match arc_point {
            Some(p) => point_closest(p, &body.body, Members::Faces(&faces)),
            None if d2(arr(a), arr(b)) <= 1e-24 => point_closest(a, &body.body, Members::Faces(&faces)),
            None => segment_closest(a, b, &body.body, Members::Faces(&faces)),
        };
        let Ok(Some(d)) = d else { continue };
        if best.as_ref().is_none_or(|x| d.distance < x.distance) {
            best = Some(PartDistance { distance: d.distance, on_move: arr(d.from), on_part: arr(d.to), body: name.clone() });
        }
    }
    best
}

fn d2(p: [f64; 3], q: [f64; 3]) -> f64 {
    (p[0] - q[0]).powi(2) + (p[1] - q[1]).powi(2) + (p[2] - q[2]).powi(2)
}

fn inspect(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "cam.toolpath.inspect";
    let r: InspectParams = crate::schema::read(CMD, p)?;
    let (si, oi) = s.doc.manufacture.find_operation(&r.operation).ok_or_else(|| bad(CMD, format!("no operation {:?}", r.operation)))?;
    let t = current_toolpath(s, &r.operation)
        .ok_or_else(|| bad(CMD, "this operation has no current toolpath: generate it first (cam.operation.generate)"))?;
    let m = t.moves.get(r.index).ok_or_else(|| bad(CMD, format!("`move`: the toolpath has {} moves", t.moves.len())))?;
    let setup = &s.doc.manufacture.setups[si];
    let op = &setup.operations[oi];
    let tool = s.doc.manufacture.tool(&op.tool);
    let (start, end) = ends(&t, r.index).unwrap_or((m.to, m.to));
    let kind = match m.kind {
        MoveKind::Rapid => "rapid",
        MoveKind::Linear => "feed",
        MoveKind::Arc { .. } => "arc",
        MoveKind::Cycle { .. } => "cycle",
        MoveKind::TextEngrave { .. } => "engrave",
        MoveKind::Section { .. } => "section",
    };
    let ranges = solidcraft_cam_edit::pass_moves(&t);
    let pass = ranges.iter().position(|g| g.contains(&r.index));
    let st = s.world_state()?;
    let wcs = Frame::of_wcs(&setup.wcs).map_err(|e| bad(CMD, e))?;
    let frame = toolpath_frame(&wcs, &t);
    let part = part_distance(&st, &setup.part_bodies, &frame, &t, r.index, r.at);
    let out = InspectResult {
        operation: r.operation.clone(),
        name: op.name.clone(),
        tool: op.tool.clone(),
        tool_number: tool.map_or(0, |t| t.number),
        tool_diameter: tool.map_or(0.0, |t| t.diameter),
        index: r.index,
        kind: kind.into(),
        feed: if matches!(m.kind, MoveKind::Rapid) { 0.0 } else { m.feed },
        start,
        end,
        pass,
        pass_moves: pass.and_then(|k| ranges.get(k)).map(|g| [g.start, g.end]),
        moves: t.moves.len(),
        part,
    };
    serde_json::to_value(out).map_err(|e| bad(CMD, e.to_string()))
}

#[cfg(test)]
#[path = "manufacture_toolpath_inspect_tests.rs"]
mod tests;
