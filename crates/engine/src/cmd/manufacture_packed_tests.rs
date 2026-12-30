use super::*;
use solidcraft_doc::manufacture::model::{Coolant, Finding, FindingKind};

fn step(kind: MoveKind, to: [f64; 3], role: MoveRole) -> Move {
    Move { kind, to, axis: [0.0, 0.6, 0.8], feed: 1016.0 / 3.0, role }
}

fn toolpath() -> Toolpath {
    let arc = MoveKind::Arc { center: [0.1, 0.2, -0.0], normal: [0.0, 0.0, 1.0], ccw: true };
    Toolpath {
        operation: "op1".into(),
        tool: "t1".into(),
        spindle_rpm: 7_639.437_268_410_976,
        coolant: Coolant::Flood,
        work_plane: Some(([1.0, 2.0, 3.0], [1.0, 0.0, 0.0], [0.0, 0.6, 0.8])),
        moves: vec![
            step(MoveKind::Rapid, [0.1, 0.2, 25.4], MoveRole::Auto),
            step(MoveKind::Section { name: "Finish".into(), finishing: true }, [0.0; 3], MoveRole::Auto),
            step(MoveKind::Linear, [0.1 + 0.2, 1.0 / 3.0, -f64::MIN_POSITIVE], MoveRole::Plunge),
            step(arc.clone(), [1e300, -1e-300, 0.0], MoveRole::LeadIn),
            step(MoveKind::Linear, [5.0, 6.0, 7.0], MoveRole::Cut),
        ],
        findings: vec![Finding { at: [1.0 / 7.0; 3], kind: FindingKind::HeightUnresolved { height: "top".into(), why: "gone".into() } }],
        control_profile: Some(vec![step(arc, [0.7, 0.8, 0.9], MoveRole::Cut)]),
    }
}

#[test]
fn a_packed_toolpath_reads_back_whole_to_the_last_digit() {
    let made = toolpath();
    let bytes = pack(&made).unwrap();
    assert_eq!(unpack(&bytes), Some(made.clone()), "red lines, plane, roles, sections and the control's moves too");
    let none = Toolpath { moves: Vec::new(), control_profile: None, ..made.clone() };
    assert_eq!(unpack(&pack(&none).unwrap()), Some(none));
    // One that could not be read back is not packed at all.
    let mut broken = made;
    broken.moves[0].to[0] = f64::NAN;
    assert_eq!(pack(&broken), None);
}

#[test]
fn bytes_that_are_no_toolpath_are_refused_and_never_panic() {
    let bytes = pack(&toolpath()).unwrap();
    for end in 0..bytes.len() {
        assert_eq!(unpack(&bytes[..end]), None, "cut off at {end}");
    }
    let mut longer = bytes.clone();
    longer.push(0);
    assert_eq!(unpack(&longer), None);
    for i in 0..bytes.len() {
        let mut bad = bytes.clone();
        bad[i] ^= 0xff;
        // It may read as another toolpath (its name's own hash tells); it must only not panic.
        let _ = unpack(&bad);
    }
}
