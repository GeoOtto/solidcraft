//! The 4th-axis indexed operation: one 2.5D strategy cut at several C positions with B held.
//!
//! The caller runs it in three steps, so the flat paths come from the strategy crates exactly as a
//! 3+2 operation's do (same strategies, same linking):
//! 1. [`positions`]: the plane for each C position, from [`TableTable::index_plane`].
//! 2. [`position_operation`]: each position as an ordinary 3+2 (`Positional`) operation, which
//!    the caller generates the usual way.
//! 3. [`join_indexed`]: the positions' toolpaths made one toolpath in the WCS: each move's `axis`
//!    its position's plane Z, `work_plane` None, B held by `rotary_lock`, a `Section` named
//!    `C=<degrees>` before each position, and travel checked per move.
//!
//! Between positions the toolpath has no move of its own: the change of tool axis at a section
//! boundary is an index of C alone, and the post and the simulation take it as one (the post
//! posts each position as 3+2 under DWO and retracts in full before it turns the table, the
//! 5-axis plan's repositioning rule).

use std::collections::BTreeMap;
use std::fmt;

use solidcraft_cam_kinematics::frame::{add, cross, dot, scale, sub, unit};
use solidcraft_cam_kinematics::{KinematicsError, TableTable, TiltedPlane};
use solidcraft_cam_model::{Finding, FindingKind, Move, MoveKind, Operation, OperationKind, RotaryLock, Toolpath, Vec3};

/// How close a position's toolpath frame must be to the position's own (unit vectors, mm).
const FRAME_TOL: f64 = 1e-6;

/// Why an indexed operation could not be planned or joined. Every variant says what to fix.
#[derive(Clone, Debug, PartialEq)]
pub enum IndexedError {
    /// The operation is not a `RotaryIndexed` one.
    NotIndexed,
    /// The operation has no C position.
    NoPositions,
    /// A position the machine cannot take (an angle outside travel, a `plane_x` along the plane's
    /// Z, a value that is not finite). `c` is the position's C, radians.
    Position { c: f64, error: KinematicsError },
    /// A position's toolpath does not belong to it (another operation or tool, another plane).
    Mismatch(String),
    /// Something the indexed operation does not carry yet.
    Unsupported(String),
}

impl fmt::Display for IndexedError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            IndexedError::NotIndexed => write!(f, "not a 4th-axis indexed operation"),
            IndexedError::NoPositions => write!(f, "a 4th-axis indexed operation needs at least one C position"),
            IndexedError::Position { c, error } => write!(f, "C position {}°: {error}", degrees(*c)),
            IndexedError::Mismatch(why) => write!(f, "{why}"),
            IndexedError::Unsupported(why) => write!(f, "{why}"),
        }
    }
}

impl std::error::Error for IndexedError {}

/// One C position of an indexed operation.
#[derive(Clone, Debug, PartialEq)]
pub struct Position {
    /// C, radians, as the operation gives it.
    pub c: f64,
    /// The 3+2 answer at (B, C): rotary angles, the plane after the turn, the DWO origin.
    pub plane: TiltedPlane,
    /// The position's work plane in the WCS at all-zero rotaries: origin, X and Z (unit, square).
    pub origin: Vec3,
    pub x_axis: Vec3,
    pub z_axis: Vec3,
}

/// The positions of `op` (a `RotaryIndexed` operation) on the machine `kinematics` describes, in
/// the operation's order. The work plane's origin is the WCS origin, so the strategy's heights
/// are measured from the C axis when the WCS sits on it.
///
/// # Errors
/// [`IndexedError::NotIndexed`], [`IndexedError::NoPositions`], or [`IndexedError::Position`]
/// for the first position the machine cannot take.
pub fn positions(op: &Operation, kinematics: &TableTable) -> Result<Vec<Position>, IndexedError> {
    let OperationKind::RotaryIndexed { b, c_positions, plane_x, .. } = &op.kind else {
        return Err(IndexedError::NotIndexed);
    };
    if c_positions.is_empty() {
        return Err(IndexedError::NoPositions);
    }
    let origin = [0.0; 3];
    c_positions
        .iter()
        .map(|&c| {
            let at = |error| IndexedError::Position { c, error };
            let plane = kinematics.index_plane(&[*b, c], origin, *plane_x).map_err(at)?;
            let z_axis = kinematics.tool_axis_at(&[*b, c]).map_err(at)?;
            // index_plane has already refused an X with no part square to Z.
            let x_axis = unit(sub(*plane_x, scale(z_axis, dot(z_axis, *plane_x))), 1e-12)
                .ok_or_else(|| at(KinematicsError::InvalidInput(format!("plane X {plane_x:?} is along the plane's Z"))))?;
            Ok(Position { c, plane, origin, x_axis, z_axis })
        })
        .collect()
}

/// `op` as the ordinary 3+2 operation for one of its positions: same id, tool, feeds and
/// strategy, on the position's work plane. The caller generates it like any `Positional`
/// operation and hands the toolpath to [`join_indexed`].
#[must_use]
pub fn position_operation(op: &Operation, position: &Position) -> Operation {
    let strategy = match &op.kind {
        OperationKind::RotaryIndexed { strategy, .. } => strategy.clone(),
        // Not an indexed operation: nothing to turn into a position; keep it as it is.
        _ => return op.clone(),
    };
    Operation {
        kind: OperationKind::Positional { origin: position.origin, x_axis: position.x_axis, z_axis: position.z_axis, strategy },
        ..op.clone()
    }
}

/// The positions' toolpaths (each made from [`position_operation`], in its work plane) joined
/// into the indexed operation's one toolpath in the WCS.
///
/// Each move is placed in the WCS by its position's frame, a rigid motion, so lines stay lines
/// and arcs arcs; a cycle's R plane, a height along the tool axis, moves with the plane's origin.
/// Findings are placed the same way. Every move is checked against the machine's travel with B
/// and C at the position's angles (never re-solved); each axis past its travel in a position
/// gives one `OutOfTravel` finding at its worst move, `nominal` while the pivot is.
///
/// # Errors
/// [`IndexedError::NotIndexed`], [`IndexedError::NoPositions`],
/// [`IndexedError::Mismatch`] for a toolpath of another operation or tool, or with no work plane
/// or another plane than its position's, and [`IndexedError::Unsupported`] for engraved text.
pub fn join_indexed(op: &Operation, kinematics: &TableTable, parts: &[(Position, Toolpath)]) -> Result<Toolpath, IndexedError> {
    let OperationKind::RotaryIndexed { b, .. } = &op.kind else {
        return Err(IndexedError::NotIndexed);
    };
    let Some((_, first)) = parts.first() else {
        return Err(IndexedError::NoPositions);
    };
    let addresses = kinematics.addresses();
    let lock_address = addresses.get(addresses.len().saturating_sub(2)).copied().unwrap_or('B');
    let nominal = kinematics.pivot_is_nominal();
    let mut out = Toolpath {
        operation: op.id.clone(),
        tool: first.tool.clone(),
        spindle_rpm: first.spindle_rpm,
        coolant: first.coolant,
        work_plane: None,
        moves: Vec::new(),
        findings: Vec::new(),
        rotary_lock: Some(RotaryLock { address: lock_address, angle: *b }),
    };
    for (position, tp) in parts {
        check_part(op, first, position, tp)?;
        let frame = Frame::of(position);
        let angles = &position.plane.angles;
        let mut first_at = None;
        let mut moves = Vec::with_capacity(tp.moves.len() + 1);
        // The worst violation of each axis in this position: (how far past, finding).
        let mut worst: BTreeMap<char, (f64, Finding)> = BTreeMap::new();
        for m in &tp.moves {
            let placed = frame.place_move(m)?;
            if !matches!(placed.kind, MoveKind::Section { .. }) {
                first_at.get_or_insert(placed.to);
                for tip in tips(&placed) {
                    let joints = kinematics.joints_at(tip, angles).map_err(|error| IndexedError::Position { c: position.c, error })?;
                    for v in kinematics.limit_violations(&joints) {
                        let past = v.min.map_or(0.0, |lo| lo - v.value).max(v.max.map_or(0.0, |hi| v.value - hi));
                        if worst.get(&v.address).is_none_or(|(w, _)| past > *w) {
                            let kind = FindingKind::OutOfTravel { address: v.address, value: v.value, min: v.min, max: v.max, nominal };
                            worst.insert(v.address, (past, Finding { at: tip, kind }));
                        }
                    }
                }
            }
            moves.push(placed);
        }
        out.moves.push(Move {
            kind: MoveKind::Section { name: format!("C={}", degrees(position.c)), finishing: false },
            to: first_at.unwrap_or(position.origin),
            axis: position.z_axis,
            feed: 0.0,
        });
        out.moves.extend(moves);
        out.findings.extend(tp.findings.iter().map(|f| Finding { at: frame.point(f.at), kind: f.kind.clone() }));
        out.findings.extend(worst.into_values().map(|(_, f)| f));
    }
    Ok(out)
}

/// A position's toolpath must be this operation's, with the first's tool, on the position's plane.
fn check_part(op: &Operation, first: &Toolpath, position: &Position, tp: &Toolpath) -> Result<(), IndexedError> {
    let at = degrees(position.c);
    if tp.operation != op.id {
        return Err(IndexedError::Mismatch(format!("the toolpath at C{at}° is operation {:?}'s, not {:?}'s", tp.operation, op.id)));
    }
    if tp.tool != first.tool {
        return Err(IndexedError::Mismatch(format!("the toolpath at C{at}° uses tool {:?}, not {:?}", tp.tool, first.tool)));
    }
    if tp.rotary_lock.is_some() {
        return Err(IndexedError::Mismatch(format!("the toolpath at C{at}° already holds a rotary")));
    }
    let Some((o, x, z)) = tp.work_plane else {
        return Err(IndexedError::Mismatch(format!("the toolpath at C{at}° has no work plane")));
    };
    let close = |a: Vec3, b: Vec3| (0..3).all(|i| (a[i] - b[i]).abs() <= FRAME_TOL);
    if !(close(o, position.origin) && close(x, position.x_axis) && close(z, position.z_axis)) {
        return Err(IndexedError::Mismatch(format!("the toolpath at C{at}° is on another work plane than its position's")));
    }
    Ok(())
}

/// The tool tips a move puts the tool at that travel is checked for: its end, and a cycle's
/// bottom.
fn tips(m: &Move) -> Vec<Vec3> {
    match &m.kind {
        MoveKind::Cycle { depth, .. } => vec![m.to, sub(m.to, scale(m.axis, *depth))],
        _ => vec![m.to],
    }
}

/// A position's work plane as a rigid frame: a plane point `p` is `o + x p0 + y p1 + z p2`.
struct Frame {
    o: Vec3,
    x: Vec3,
    y: Vec3,
    z: Vec3,
}

impl Frame {
    fn of(p: &Position) -> Self {
        Frame { o: p.origin, x: p.x_axis, y: cross(p.z_axis, p.x_axis), z: p.z_axis }
    }

    fn vector(&self, v: Vec3) -> Vec3 {
        add(add(scale(self.x, v[0]), scale(self.y, v[1])), scale(self.z, v[2]))
    }

    fn point(&self, p: Vec3) -> Vec3 {
        add(self.o, self.vector(p))
    }

    /// A height along the plane's Z (an R plane) as a height along the same direction in the WCS.
    fn height(&self, h: f64) -> f64 {
        h + dot(self.o, self.z)
    }

    fn place_move(&self, m: &Move) -> Result<Move, IndexedError> {
        let kind = match &m.kind {
            MoveKind::Rapid | MoveKind::Linear | MoveKind::Section { .. } => m.kind.clone(),
            MoveKind::Arc { center, normal, ccw } => MoveKind::Arc { center: self.point(*center), normal: self.vector(*normal), ccw: *ccw },
            MoveKind::Cycle { cycle, depth, retract } => MoveKind::Cycle { cycle: *cycle, depth: *depth, retract: self.height(*retract) },
            MoveKind::TextEngrave { .. } => {
                return Err(IndexedError::Unsupported(
                    "engraved text on a 4th-axis indexed operation is not made yet: engrave each face as a 3+2 operation".into(),
                ));
            }
        };
        Ok(Move { kind, to: self.point(m.to), axis: self.vector(m.axis), feed: m.feed })
    }
}

/// Radians as degrees for names and messages: up to three places, no trailing zeros.
fn degrees(radians: f64) -> String {
    let d = format!("{:.3}", radians.to_degrees());
    let d = d.trim_end_matches('0').trim_end_matches('.');
    if d == "-0" { "0".to_string() } else { d.to_string() }
}
