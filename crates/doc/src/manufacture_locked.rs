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
/// How far a stored tool axis may be from unit length, or from +Z on a 3-axis or 3+2 operation.
const AXIS_TOLERANCE: f64 = 1e-9;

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
/// finite values, that every cutting move has a feed above zero, that the tool axis stays +Z
/// unless the operation is simultaneous multi-axis (`multi_axis`), and the bounds.
pub fn check(l: &LockedToolpath, bytes: &[u8], multi_axis: bool) -> Result<Vec<Move>, Refusal> {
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
        if !matches!(m.kind, MoveKind::Rapid) && !(m.feed > 0.0 && m.feed <= crate::manufacture::MAX_RATE) {
            return Err(format!("stored move {n} cuts with no feed"));
        }
        let length = m.axis.iter().map(|c| c * c).sum::<f64>().sqrt();
        if (length - 1.0).abs() > AXIS_TOLERANCE {
            return Err(format!("stored move {n}'s tool axis is not a unit direction"));
        }
        if !multi_axis && (m.axis[2] - 1.0).abs() > AXIS_TOLERANCE {
            return Err(format!("stored move {n} tilts the tool, but the toolpath is not simultaneous multi-axis"));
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
pub fn read(data: &BTreeMap<String, Blob>, l: &LockedToolpath, multi_axis: bool) -> Result<Vec<Move>, Refusal> {
    let blob = key(&l.moves).and_then(|k| data.get(&k)).ok_or_else(|| Refusal::from("its stored moves are missing from this design"))?;
    check(l, blob.as_bytes(), multi_axis)
}

/// Keeps `bytes` as the stored moves of `l`, once they check against it ([`check`]) and the
/// design has room: every imported toolpath's items together stay within
/// [`MAX_LOCKED_TOTAL_BYTES`], and the design's plugin files within their count.
pub fn put(data: &mut BTreeMap<String, Blob>, l: &LockedToolpath, bytes: Vec<u8>, multi_axis: bool) -> Result<(), Refusal> {
    let key = key(&l.moves).ok_or_else(|| Refusal::from("`moves` must be a plain file name"))?;
    check(l, &bytes, multi_axis)?;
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

/// The key a part check of `l` passes under, as the design is now: the hashes of its moves, the
/// imported model's stored file (`model_hash`, empty when it has none), the tool as used, the
/// setup's WCS and work offset, its stock and saw cuts, and its fixtures. A stored
/// `LockedToolpath::checked` that differs from this means the check must run again. Only the
/// engine's part check writes `checked`; a key read from a file never skips Post's own check.
pub fn check_key(
    l: &LockedToolpath,
    setup: &solidcraft_cam_model::Setup,
    tool: &solidcraft_cam_model::Tool,
    model_hash: &str,
) -> solidcraft_cam_model::LockedCheckKey {
    let hash = |v: serde_json::Result<String>| sha256_hex(v.unwrap_or_default().as_bytes());
    solidcraft_cam_model::LockedCheckKey {
        moves: l.moves_hash.clone(),
        model: model_hash.to_string(),
        tool: hash(serde_json::to_string(tool)),
        wcs: hash(serde_json::to_string(&setup.wcs)),
        stock: hash(serde_json::to_string(&(&setup.stock, &setup.stock_rule))),
        fixtures: hash(serde_json::to_string(&(&setup.fixture_bodies, &setup.workholding))),
    }
}

/// The toolpath of an imported operation `op` of `setup`, from the design's stored moves `data`:
/// never made, only read. Its findings are warnings that post with it: moves missing or damaged (then it
/// has none), no holder to prove clear, the imported model changed, and not checked as the design
/// is now. `model_hash` is the imported model's stored file hash, when the design still has it.
pub fn toolpath(
    data: &BTreeMap<String, Blob>,
    setup: &solidcraft_cam_model::Setup,
    op: &solidcraft_cam_model::Operation,
    tool: &solidcraft_cam_model::Tool,
    model_hash: Option<&str>,
) -> Option<solidcraft_cam_model::Toolpath> {
    use solidcraft_cam_model::{Finding, FindingKind};
    let l = locked_of(&op.kind)?;
    let work_plane = match &op.kind {
        OperationKind::Positional { origin, x_axis, z_axis, .. } => Some((*origin, *x_axis, *z_axis)),
        _ => None,
    };
    let multi_axis = matches!(op.kind, OperationKind::MultiAxis(_));
    let (moves, mut findings) = match read(data, l, multi_axis) {
        Ok(moves) => (moves, Vec::new()),
        Err(_) => (Vec::new(), vec![Finding { at: [0.0; 3], kind: FindingKind::LockedMovesMissing }]),
    };
    let at = moves.first().map(|m| m.to).unwrap_or([0.0; 3]);
    if tool.holder.is_none() {
        findings.push(Finding { at, kind: FindingKind::LockedHolderUnproved { reason: "the tool has no holder".into() } });
    }
    let model_now = match (&l.model, model_hash) {
        (Some(m), Some(now)) if m.hash != now => {
            findings.push(Finding { at, kind: FindingKind::LockedModelChanged { import: m.import.clone() } });
            now.to_string()
        }
        (_, Some(now)) => now.to_string(),
        (Some(m), None) => {
            findings.push(Finding { at, kind: FindingKind::LockedModelChanged { import: m.import.clone() } });
            String::new()
        }
        (None, None) => String::new(),
    };
    if l.checked.as_ref() != Some(&check_key(l, setup, tool, &model_now)) {
        findings.push(Finding { at, kind: FindingKind::LockedNotChecked });
    }
    if !l.why.is_empty() {
        // A brace would be read as the place of a length.
        let why = l.why.replace(['{', '}'], "");
        findings.push(Finding { at, kind: FindingKind::note(format!("Can't be edited here, it came in as moves only: {why}"), &[]) });
    }
    Some(solidcraft_cam_model::Toolpath {
        operation: op.id.clone(),
        tool: op.tool.clone(),
        spindle_rpm: op.spindle_rpm,
        coolant: op.coolant,
        work_plane,
        moves,
        findings,
        // A locked toolpath's moves are kept as imported (never made again), so it has no part
        // edge for Control compensation: the post leaves such an op out rather than post it plain.
        control_profile: None,
    })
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
            Move { role: solidcraft_cam_model::MoveRole::Auto, kind: MoveKind::Rapid, to: [0.0, 0.0, 25.0], axis: [0.0, 0.0, 1.0], feed: 0.0 },
            Move { role: solidcraft_cam_model::MoveRole::Auto, kind: MoveKind::Linear, to: [0.0, 0.0, -1.5], axis: [0.0, 0.0, 1.0], feed: 300.0 },
            Move { role: solidcraft_cam_model::MoveRole::Auto, kind: MoveKind::Linear, to: [40.0, 12.7, -1.5], axis: [0.0, 0.0, 1.0], feed: 900.0 },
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
            why: String::new(),
        };
        (l, bytes)
    }

    #[test]
    fn stored_moves_read_back_only_when_they_are_the_ones_the_operation_names() {
        let (l, bytes) = sample();
        let mut data = BTreeMap::new();
        assert!(read(&data, &l, false).unwrap_err().contains("missing"));
        put(&mut data, &l, bytes.clone(), false).unwrap();
        assert_eq!(data.keys().collect::<Vec<_>>(), ["cam-locked/blobs/op1.json"]);
        assert_eq!(read(&data, &l, false).unwrap().len(), 3);

        // One changed byte, a different count and different bounds are each refused.
        let mut edited = bytes.clone();
        let at = edited.iter().position(|b| *b == b'9').unwrap();
        edited[at] = b'8';
        assert!(check(&l, &edited, false).unwrap_err().contains("checksum"));
        assert!(check(&LockedToolpath { move_count: 4, ..l.clone() }, &bytes, false).unwrap_err().contains("3 moves"));
        let shifted = LockedToolpath { bounds: [[0.0, 0.0, -1.5], [41.0, 12.7, 25.0]], ..l.clone() };
        assert!(check(&shifted, &bytes, false).unwrap_err().contains("size"));
        // A tilted axis on a 3-axis operation, and a cut with no feed.
        let tilted = br#"[{"kind":{"kind":"linear"},"to":[0,0,0],"axis":[0,0.6,0.8],"feed":100}]"#;
        let still = br#"[{"kind":{"kind":"linear"},"to":[0,0,0],"axis":[0,0,1],"feed":0}]"#;
        let one = |b: &[u8]| LockedToolpath { moves_hash: sha256_hex(b), move_count: 1, bounds: [[0.0; 3], [0.0; 3]], ..l.clone() };
        assert!(check(&one(tilted), tilted, false).unwrap_err().contains("tilts"));
        assert!(check(&one(tilted), tilted, true).is_ok(), "a simultaneous operation may tilt");
        assert!(check(&one(still), still, true).unwrap_err().contains("no feed"));
        // A hand-made item whose hash is right but whose moves are not ours to run.
        for bad in [
            r#"[{"kind":{"kind":"section","name":"x"},"to":[0,0,0],"axis":[0,0,1],"feed":0}]"#,
            r#"[{"kind":{"kind":"rapid"},"to":[0,0,1e300],"axis":[0,0,1],"feed":0}]"#,
            "not json",
        ] {
            let forged = LockedToolpath { moves_hash: sha256_hex(bad.as_bytes()), move_count: 1, ..l.clone() };
            assert!(check(&forged, bad.as_bytes(), false).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_name_that_is_not_a_plain_file_name_has_no_key() {
        for bad in ["", "../x", "a/b", ".hidden", "sp ace"] {
            assert_eq!(key(bad), None, "{bad}");
        }
        let (l, bytes) = sample();
        let mut data = BTreeMap::new();
        assert!(put(&mut data, &LockedToolpath { moves: "../x".into(), ..l }, bytes, false).is_err());
        assert!(data.is_empty());
    }

    #[test]
    fn an_imported_toolpath_is_read_never_made_and_warns_until_checked_as_it_is_now() {
        use solidcraft_cam_model::{FindingKind, Operation};
        let (l, bytes) = sample();
        let mut data = BTreeMap::new();
        put(&mut data, &l, bytes, false).unwrap();
        let setup: solidcraft_cam_model::Setup = serde_json::from_value(serde_json::json!({
            "id": "s", "name": "OP10", "wcs": {"origin": [0,0,0], "x_axis": [1,0,0], "z_axis": [0,0,1], "offset": {"kind": "standard", "number": 54}},
            "stock": {"kind": "box", "min": [0,0,-5], "max": [50,20,0]}, "fixture_bodies": [], "part_bodies": [], "operations": []
        }))
        .unwrap();
        let tool: solidcraft_cam_model::Tool = serde_json::from_value(serde_json::json!({
            "id": "t", "number": 1, "length_offset": 1, "diameter_offset": 1, "kind": "flat_end_mill", "description": "t",
            "vendor": null, "product_id": null, "diameter": 6.0, "corner_radius": 0.0, "tip_angle": null, "flute_length": 20.0,
            "shoulder_length": 20.0, "body_length": 30.0, "overall_length": 60.0, "shaft_diameter": 6.0, "flutes": 3,
            "thread_pitch": null, "material": null, "coolant": "flood", "holder": null
        }))
        .unwrap();
        let mut op: Operation = serde_json::from_value(serde_json::json!({
            "id": "o", "name": "o", "tool": "t", "preset": null, "spindle_rpm": 8000.0, "cutting_feed": 900.0,
            "plunge_feed": 300.0, "coolant": "flood", "kind": OperationKind::ThreeAxis(Strategy::Locked(l.clone())), "suppressed": false
        }))
        .unwrap_or_else(|e| panic!("{e}"));
        op.kind = OperationKind::ThreeAxis(Strategy::Locked(l.clone()));
        let kinds = |t: &solidcraft_cam_model::Toolpath| t.findings.iter().map(|f| f.kind.clone()).collect::<Vec<_>>();

        let t = toolpath(&data, &setup, &op, &tool, None).unwrap();
        assert_eq!(t.moves.len(), 3);
        assert!(kinds(&t).contains(&FindingKind::LockedNotChecked));
        assert!(kinds(&t).iter().any(|k| matches!(k, FindingKind::LockedHolderUnproved { .. })));

        // Checked as it is now: that finding goes; any change to the setup brings it back.
        let key = check_key(&l, &setup, &tool, "");
        op.kind = OperationKind::ThreeAxis(Strategy::Locked(LockedToolpath { checked: Some(key), ..l.clone() }));
        assert!(!kinds(&toolpath(&data, &setup, &op, &tool, None).unwrap()).contains(&FindingKind::LockedNotChecked));
        let mut moved = setup.clone();
        moved.wcs.origin = [1.0, 0.0, 0.0];
        assert!(kinds(&toolpath(&data, &moved, &op, &tool, None).unwrap()).contains(&FindingKind::LockedNotChecked));

        // Moves gone: no moves, and a warning that says so. Every warning posts (George, 2026-12-08).
        let t = toolpath(&BTreeMap::new(), &setup, &op, &tool, None).unwrap();
        assert!(t.moves.is_empty() && kinds(&t).contains(&FindingKind::LockedMovesMissing));
        // Each is shown red (holds_post); under George's rule it still posts.
        assert!(t.findings.iter().all(|f| f.kind.holds_post()));
    }

    #[test]
    fn prune_drops_only_our_items_no_operation_names() {
        let (l, bytes) = sample();
        let mut data = BTreeMap::new();
        put(&mut data, &l, bytes, false).unwrap();
        data.insert("gear-maker/data.json".into(), Blob::from(b"{}".as_slice()));
        assert_eq!(prune(&mut data, &Manufacture::default()), 1);
        assert_eq!(data.keys().collect::<Vec<_>>(), ["gear-maker/data.json"]);
    }
}
