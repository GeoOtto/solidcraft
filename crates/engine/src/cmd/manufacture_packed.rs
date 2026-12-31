//! A toolpath as bytes a design file keeps: the whole of it, to the last digit. Its moves go column
//! by column, each number as the change from the one before it, so a long toolpath packs small.

use solidcraft_doc::manufacture::model::{Move, MoveKind, MoveRole, Toolpath};

/// The first bytes of a packed toolpath. Another way of packing gets another number.
const MARK: &[u8; 8] = b"mmtoolp1";
/// How many numbers each move and each arc has.
const PER_MOVE: usize = 7;
const PER_ARC: usize = 6;
/// The most moves read back: far past any toolpath, short of what would fill the memory.
const MOST_MOVES: usize = 50_000_000;

const ROLES: [MoveRole; 8] =
    [MoveRole::Auto, MoveRole::Cut, MoveRole::Link, MoveRole::LeadIn, MoveRole::LeadOut, MoveRole::Ramp, MoveRole::Plunge, MoveRole::Retract];

/// `toolpath` as bytes; `None` where they would not read back as the very same toolpath.
pub(super) fn pack(toolpath: &Toolpath) -> Option<Vec<u8>> {
    let mut out = MARK.to_vec();
    // The rest of it is short: findings, plane, speeds. Written without its moves.
    let head = without_moves(toolpath);
    block(&mut out, &serde_json::to_vec(&head).ok()?)?;
    moves(&mut out, &toolpath.moves)?;
    if let Some(profile) = &toolpath.control_profile {
        moves(&mut out, profile)?;
    }
    (unpack(&out)? == *toolpath).then_some(out)
}

fn without_moves(t: &Toolpath) -> Toolpath {
    Toolpath {
        operation: t.operation.clone(),
        tool: t.tool.clone(),
        spindle_rpm: t.spindle_rpm,
        coolant: t.coolant,
        work_plane: t.work_plane,
        moves: Vec::new(),
        findings: t.findings.clone(),
        control_profile: t.control_profile.as_ref().map(|_| Vec::new()),
    }
}

/// The toolpath [`pack`] was given; `None` for bytes that are not one.
pub(super) fn unpack(bytes: &[u8]) -> Option<Toolpath> {
    let mut rest = bytes.strip_prefix(MARK.as_slice())?;
    let mut toolpath: Toolpath = serde_json::from_slice(take_block(&mut rest)?).ok()?;
    toolpath.moves = read_moves(&mut rest)?;
    if toolpath.control_profile.is_some() {
        toolpath.control_profile = Some(read_moves(&mut rest)?);
    }
    rest.is_empty().then_some(toolpath)
}

fn block(out: &mut Vec<u8>, bytes: &[u8]) -> Option<()> {
    out.extend(u32::try_from(bytes.len()).ok()?.to_le_bytes());
    out.extend(bytes);
    Some(())
}

fn take_block<'a>(rest: &mut &'a [u8]) -> Option<&'a [u8]> {
    let (len, after) = rest.split_first_chunk::<4>()?;
    let (block, after) = after.split_at_checked(usize::try_from(u32::from_le_bytes(*len)).ok()?)?;
    *rest = after;
    Some(block)
}

fn moves(out: &mut Vec<u8>, moves: &[Move]) -> Option<()> {
    let mut kinds = Vec::with_capacity(moves.len());
    let mut roles = Vec::with_capacity(moves.len());
    let mut numbers: [Vec<f64>; PER_MOVE] = std::array::from_fn(|_| Vec::with_capacity(moves.len()));
    let mut arcs: [Vec<f64>; PER_ARC] = std::array::from_fn(|_| Vec::new());
    let mut others = Vec::new();
    for m in moves {
        kinds.push(match &m.kind {
            MoveKind::Rapid => 0u8,
            MoveKind::Linear => 1,
            MoveKind::Arc { center, normal, ccw } => {
                arcs.iter_mut().zip(center.iter().chain(normal)).for_each(|(column, v)| column.push(*v));
                2 + u8::from(*ccw)
            }
            other => {
                others.push(other);
                4
            }
        });
        roles.push(u8::try_from(ROLES.iter().position(|r| *r == m.role)?).ok()?);
        let own = m.to.iter().chain(&m.axis).chain(std::iter::once(&m.feed));
        numbers.iter_mut().zip(own).for_each(|(column, v)| column.push(*v));
    }
    block(out, &kinds)?;
    block(out, &roles)?;
    block(out, &serde_json::to_vec(&others).ok()?)?;
    numbers.iter().chain(&arcs).try_for_each(|c| block(out, &column(c)))
}

fn read_moves(rest: &mut &[u8]) -> Option<Vec<Move>> {
    let kinds = take_block(rest)?;
    let roles = take_block(rest)?;
    if kinds.len() != roles.len() || kinds.len() > MOST_MOVES {
        return None;
    }
    let mut others = serde_json::from_slice::<Vec<MoveKind>>(take_block(rest)?).ok()?.into_iter();
    let arc_count = kinds.iter().filter(|k| matches!(k, 2 | 3)).count();
    let numbers = read_columns::<PER_MOVE>(rest, kinds.len())?;
    let arcs = read_columns::<PER_ARC>(rest, arc_count)?;
    let mut arc = 0;
    let mut out = Vec::with_capacity(kinds.len());
    for (i, (kind, role)) in kinds.iter().zip(roles).enumerate() {
        let kind = match kind {
            0 => MoveKind::Rapid,
            1 => MoveKind::Linear,
            2 | 3 => {
                let [x, y, z, i, j, k] = at(&arcs, arc)?;
                arc += 1;
                MoveKind::Arc { center: [x, y, z], normal: [i, j, k], ccw: *kind == 3 }
            }
            4 => others.next()?,
            _ => return None,
        };
        let [x, y, z, i, j, k, feed] = at(&numbers, i)?;
        out.push(Move { kind, to: [x, y, z], axis: [i, j, k], feed, role: *ROLES.get(usize::from(*role))? });
    }
    others.next().is_none().then_some(out)
}

fn at<const N: usize>(columns: &[Vec<f64>; N], i: usize) -> Option<[f64; N]> {
    let mut out = [0.0; N];
    for (o, column) in out.iter_mut().zip(columns) {
        *o = *column.get(i)?;
    }
    Some(out)
}

/// `values` as the change of each one's bits from the one before, the eight bytes of the changes
/// apart: numbers that hardly change leave long runs of zeros.
fn column(values: &[f64]) -> Vec<u8> {
    let mut before = 0u64;
    let changes: Vec<[u8; 8]> = values
        .iter()
        .map(|v| {
            let bits = v.to_bits();
            let change = bits ^ before;
            before = bits;
            change.to_le_bytes()
        })
        .collect();
    (0..8).flat_map(|byte| changes.iter().filter_map(move |c| c.get(byte).copied())).collect()
}

fn read_columns<const N: usize>(rest: &mut &[u8], count: usize) -> Option<[Vec<f64>; N]> {
    let mut out: [Vec<f64>; N] = std::array::from_fn(|_| Vec::new());
    for column in &mut out {
        let bytes = take_block(rest)?;
        if bytes.len() != count.checked_mul(8)? {
            return None;
        }
        let mut before = 0u64;
        column.reserve_exact(count);
        for i in 0..count {
            let mut change = [0u8; 8];
            for (byte, c) in change.iter_mut().enumerate() {
                *c = *bytes.get(byte * count + i)?;
            }
            before ^= u64::from_le_bytes(change);
            column.push(f64::from_bits(before));
        }
    }
    Some(out)
}

#[cfg(test)]
#[path = "manufacture_packed_tests.rs"]
mod tests;
