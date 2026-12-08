//! Where an imported (locked) toolpath's moves are kept: one stored item per operation, the JSON
//! of its `Vec<Move>` (tool tip, millimetres, mm/min, the operation's frame), held as bytes in the
//! design's plugin data under the reserved id [`STORE`], at `cam-locked/blobs/<moves>`. A
//! container keeps that data beside the design, signs it with the design and saves it back byte
//! for byte, in this build and in one that has never heard of it; a plain JSON design can't hold
//! it. The operation holds only the item's name, SHA-256, move count and bounds
//! (`solidcraft_cam_model::LockedToolpath`).
//!
//! Nothing here trusts a stored item: [`read`] checks its size before parsing it, then its hash,
//! count, kinds of move and bounds against the operation, and answers why when any differs. A
//! caller turns that into the holding finding `LockedMovesMissing`, never a guess at the moves.
use std::collections::BTreeMap;

use sha2::{Digest, Sha256};
use solidcraft_cam_model::{LockedToolpath, Move, MoveKind, MultiAxisStrategy, OperationKind, Strategy};

use crate::blob::Blob;
use crate::manufacture::{MAX_LENGTH, MAX_LOCKED_ITEM_BYTES, MAX_LOCKED_MOVES, MAX_LOCKED_TOTAL_BYTES, Manufacture, Refusal};

/// The reserved plugin-data id imported toolpaths' moves are kept under. No plugin may use it.
pub const STORE: &str = "cam-locked";
/// How far a stored list's bounds may differ from the operation's, mm (number text read back).
const BOUNDS_TOLERANCE: f64 = 1e-6;

/// The plugin-data key of the stored item an operation names `moves`; `None` when `moves` is not
/// a plain file name (letters, digits, `.`, `_`, `-`).
pub fn key(moves: &str) -> Option<String> {
    let key = format!("{STORE}/{}{moves}", crate::plugin_data::BLOBS);
    (!moves.contains('/') && crate::plugin_data::valid_key(&key)).then_some(key)
}

/// SHA-256 of `bytes`, as 64 lower-case hex digits.
pub fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

/// The locked toolpath of an operation kind, when it is one.
pub fn locked_of(kind: &OperationKind) -> Option<&LockedToolpath> {
    match kind {
        OperationKind::ThreeAxis(Strategy::Locked(l))
        | OperationKind::Positional { strategy: Strategy::Locked(l), .. }
        | OperationKind::MultiAxis(MultiAxisStrategy::Locked(l)) => Some(l),
        _ => None,
    }
}

/// The locked toolpath of an operation kind, to change it.
pub fn locked_of_mut(kind: &mut OperationKind) -> Option<&mut LockedToolpath> {
    match kind {
        OperationKind::ThreeAxis(Strategy::Locked(l))
        | OperationKind::Positional { strategy: Strategy::Locked(l), .. }
        | OperationKind::MultiAxis(MultiAxisStrategy::Locked(l)) => Some(l),
        _ => None,
    }
}

/// Checks `bytes` as the stored moves of `l` and answers them: the size before anything is
/// parsed, then the hash, the count, that every move is a rapid, line, arc or drilling cycle with
/// finite values, and the bounds.
pub fn check(l: &LockedToolpath, bytes: &[u8]) -> Result<Vec<Move>, Refusal> {
    if bytes.len() as u64 > MAX_LOCKED_ITEM_BYTES {
        return Err(format!("its stored moves are over {} MB", MAX_LOCKED_ITEM_BYTES / (1024 * 1024)));
    }
    if sha256_hex(bytes) != l.moves_hash {
        return Err("its stored moves are not the ones it was imported with (their checksum differs)".into());
    }
    let moves: Vec<Move> = serde_json::from_slice(bytes).map_err(|e| format!("its stored moves can't be read ({e})"))?;
    if moves.len() != l.move_count as usize || moves.is_empty() || moves.len() > MAX_LOCKED_MOVES as usize {
        return Err(format!("its stored moves hold {} moves, not the {} it names", moves.len(), l.move_count));
    }
    let mut lo = [f64::INFINITY; 3];
    let mut hi = [f64::NEG_INFINITY; 3];
    for (i, m) in moves.iter().enumerate() {
        let n = i + 1;
        let fine = |v: &[f64; 3]| v.iter().all(|c| c.is_finite() && c.abs() <= MAX_LENGTH);
        let kind_ok = match &m.kind {
            MoveKind::Rapid | MoveKind::Linear => true,
            MoveKind::Arc { center, normal, .. } => fine(center) && fine(normal),
            MoveKind::Cycle { depth, retract, .. } => depth.is_finite() && retract.is_finite(),
            _ => return Err(format!("stored move {n} is not a rapid, line, arc or drilling cycle")),
        };
        if !(kind_ok && fine(&m.to) && fine(&m.axis) && m.feed.is_finite()) {
            return Err(format!("stored move {n} holds a value that is not a usable number"));
        }
        for a in 0..3 {
            lo[a] = lo[a].min(m.to[a]);
            hi[a] = hi[a].max(m.to[a]);
        }
    }
    if (0..3).any(|a| (lo[a] - l.bounds[0][a]).abs() > BOUNDS_TOLERANCE || (hi[a] - l.bounds[1][a]).abs() > BOUNDS_TOLERANCE) {
        return Err("its stored moves do not fit the size it names".into());
    }
    Ok(moves)
}

/// The moves of the locked toolpath `l`, from the design's plugin data `data`, checked
/// ([`check`]); why not, when the item is missing or differs from what the operation names.
pub fn read(data: &BTreeMap<String, Blob>, l: &LockedToolpath) -> Result<Vec<Move>, Refusal> {
    let blob = key(&l.moves).and_then(|k| data.get(&k)).ok_or_else(|| Refusal::from("its stored moves are missing from this design"))?;
    check(l, blob.as_bytes())
}

/// Keeps `bytes` as the stored moves of `l`, once they check against it ([`check`]) and the
/// design has room: every imported toolpath's items together stay within
/// [`MAX_LOCKED_TOTAL_BYTES`], and the design's plugin files within their count.
pub fn put(data: &mut BTreeMap<String, Blob>, l: &LockedToolpath, bytes: Vec<u8>) -> Result<(), Refusal> {
    let key = key(&l.moves).ok_or_else(|| Refusal::from("`moves` must be a plain file name"))?;
    check(l, &bytes)?;
    let prefix = format!("{STORE}/");
    let held: u64 = data.iter().filter(|(k, _)| k.starts_with(&prefix) && **k != key).map(|(_, b)| b.len() as u64).sum();
    if held + bytes.len() as u64 > MAX_LOCKED_TOTAL_BYTES {
        return Err(format!("this design's imported toolpaths would be over {} MB together", MAX_LOCKED_TOTAL_BYTES / (1024 * 1024)));
    }
    if !data.contains_key(&key) && data.len() >= crate::plugin_data::MAX_FILES {
        return Err("this design already holds as many stored files as it can".into());
    }
    data.insert(key, Blob::from(bytes));
    Ok(())
}

/// Drops the stored items no operation of `m` names (after an operation or setup is deleted).
/// Answers how many it dropped.
pub fn prune(data: &mut BTreeMap<String, Blob>, m: &Manufacture) -> usize {
    let named: std::collections::BTreeSet<String> =
        m.setups.iter().flat_map(|s| s.operations.iter()).filter_map(|o| locked_of(&o.kind)).filter_map(|l| key(&l.moves)).collect();
    let prefix = format!("{STORE}/");
    let before = data.len();
    data.retain(|k, _| !k.starts_with(&prefix) || named.contains(k));
    before - data.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> (LockedToolpath, Vec<u8>) {
        let moves = vec![
            Move { kind: MoveKind::Rapid, to: [0.0, 0.0, 25.0], axis: [0.0, 0.0, 1.0], feed: 0.0 },
            Move { kind: MoveKind::Linear, to: [0.0, 0.0, -1.5], axis: [0.0, 0.0, 1.0], feed: 300.0 },
            Move { kind: MoveKind::Linear, to: [40.0, 12.7, -1.5], axis: [0.0, 0.0, 1.0], feed: 900.0 },
        ];
        let bytes = serde_json::to_vec(&moves).unwrap();
        let l = LockedToolpath {
            moves: "op1.json".into(),
            moves_hash: sha256_hex(&bytes),
            move_count: 3,
            bounds: [[0.0, 0.0, -1.5], [40.0, 12.7, 25.0]],
            model: None,
            comp_side: None,
            spindle_ccw: false,
            checked: None,
            source: String::new(),
        };
        (l, bytes)
    }

    #[test]
    fn stored_moves_read_back_only_when_they_are_the_ones_the_operation_names() {
        let (l, bytes) = sample();
        let mut data = BTreeMap::new();
        assert!(read(&data, &l).unwrap_err().contains("missing"));
        put(&mut data, &l, bytes.clone()).unwrap();
        assert_eq!(data.keys().collect::<Vec<_>>(), ["cam-locked/blobs/op1.json"]);
        assert_eq!(read(&data, &l).unwrap().len(), 3);

        // One changed byte, a different count and different bounds are each refused.
        let mut edited = bytes.clone();
        let at = edited.iter().position(|b| *b == b'9').unwrap();
        edited[at] = b'8';
        assert!(check(&l, &edited).unwrap_err().contains("checksum"));
        assert!(check(&LockedToolpath { move_count: 4, ..l.clone() }, &bytes).unwrap_err().contains("3 moves"));
        let shifted = LockedToolpath { bounds: [[0.0, 0.0, -1.5], [41.0, 12.7, 25.0]], ..l.clone() };
        assert!(check(&shifted, &bytes).unwrap_err().contains("size"));
        // A hand-made item whose hash is right but whose moves are not ours to run.
        for bad in [
            r#"[{"kind":{"kind":"section","name":"x"},"to":[0,0,0],"axis":[0,0,1],"feed":0}]"#,
            r#"[{"kind":{"kind":"rapid"},"to":[0,0,1e300],"axis":[0,0,1],"feed":0}]"#,
            "not json",
        ] {
            let forged = LockedToolpath { moves_hash: sha256_hex(bad.as_bytes()), move_count: 1, ..l.clone() };
            assert!(check(&forged, bad.as_bytes()).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_name_that_is_not_a_plain_file_name_has_no_key() {
        for bad in ["", "../x", "a/b", ".hidden", "sp ace"] {
            assert_eq!(key(bad), None, "{bad}");
        }
        let (l, bytes) = sample();
        let mut data = BTreeMap::new();
        assert!(put(&mut data, &LockedToolpath { moves: "../x".into(), ..l }, bytes).is_err());
        assert!(data.is_empty());
    }

    #[test]
    fn prune_drops_only_our_items_no_operation_names() {
        let (l, bytes) = sample();
        let mut data = BTreeMap::new();
        put(&mut data, &l, bytes).unwrap();
        data.insert("gear-maker/data.json".into(), Blob::from(b"{}".as_slice()));
        assert_eq!(prune(&mut data, &Manufacture::default()), 1);
        assert_eq!(data.keys().collect::<Vec<_>>(), ["gear-maker/data.json"]);
    }
}
