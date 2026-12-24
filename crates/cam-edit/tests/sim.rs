//! Edited toolpaths checked by the simulation, independently of the edit code: rapids never
//! touch the stock and the shank never cuts, whatever the edits do to the links and entries.

use solidcraft_cam_edit::{Context, apply, pass_refs};
use solidcraft_cam_model::{Boundary, BoundarySeg, Coolant, EditKind, Keep, Move, MoveKind, Stock, Tool, ToolKind, Toolpath, ToolpathEdit, Vec3};
use solidcraft_cam_sim::{DexelStock, EventKind, SimOptions, simulate};

const Z: Vec3 = [0.0, 0.0, 1.0];

fn mv(kind: MoveKind, to: Vec3, feed: f64) -> Move {
    Move { role: solidcraft_cam_model::MoveRole::Auto, kind, to, axis: Z, feed }
}

fn tool() -> Tool {
    Tool {
        id: "t".into(),
        number: 1,
        length_offset: 1,
        diameter_offset: 1,
        kind: ToolKind::FlatEndMill,
        description: String::new(),
        vendor: None,
        product_id: None,
        diameter: 6.0,
        corner_radius: 0.0,
        tip_angle: None,
        flute_length: 20.0,
        shoulder_length: 20.0,
        body_length: 30.0,
        overall_length: 50.0,
        shaft_diameter: 6.0,
        neck_diameter: None,
        shaft: Vec::new(),
        taper_angle: None,
        flutes: 3,
        thread_pitch: None,
        thread_teeth: None,
        centre_cutting: None,
        profile_angle: None,
        tip_diameter: None,
        material: None,
        coolant: Coolant::Flood,
        holder: None,
        manual_tool_change: false,
        presets: Vec::new(),
        extra: Default::default(),
        source: None,
    }
}

/// A slot 40 long, 1 mm a level down to -4, in a block whose top is 0: each level ramps down at
/// x = 0, cuts to x = 40, and lifts to the retract height.
fn slot() -> Toolpath {
    let mut m = vec![mv(MoveKind::Rapid, [0.0, 0.0, 10.0], 0.0)];
    for k in 1..=4 {
        let z = -f64::from(k);
        m.push(mv(MoveKind::Rapid, [0.0, 0.0, 2.0], 0.0));
        m.push(mv(MoveKind::Linear, [0.0, 0.0, z + 1.0], 300.0));
        m.push(mv(MoveKind::Linear, [0.0, 0.0, z], 300.0));
        m.push(mv(MoveKind::Linear, [40.0, 0.0, z], 1000.0));
        m.push(mv(MoveKind::Rapid, [40.0, 0.0, 2.0], 0.0));
        m.push(mv(MoveKind::Rapid, [0.0, 0.0, 2.0], 0.0));
    }
    m.push(mv(MoveKind::Rapid, [0.0, 0.0, 10.0], 0.0));
    Toolpath {
        operation: "op".into(),
        tool: "t".into(),
        spindle_rpm: 8000.0,
        coolant: Coolant::Flood,
        work_plane: None,
        moves: m,
        findings: vec![],
        control_profile: None,
    }
}

/// [`slot`] as the strategies write it since they rapid down over floor already cut: from the
/// second level on, down to 0.5 over the level before.
fn slot_rapided_down() -> Toolpath {
    let mut t = slot();
    let mut moves: Vec<Move> = Vec::new();
    for m in t.moves {
        if let (Some(last), MoveKind::Linear) = (moves.last().cloned(), &m.kind)
            && last.kind == MoveKind::Rapid
            && m.to[2] < 0.0
        {
            moves.push(mv(MoveKind::Rapid, [m.to[0], m.to[1], m.to[2] + 0.5], 0.0));
        }
        moves.push(m);
    }
    t.moves = moves;
    t
}

fn ctx() -> Context {
    Context {
        retract: 2.0,
        clearance: 10.0,
        top: 0.0,
        stepdown: 1.0,
        ramp_angle: Some(3f64.to_radians()),
        plunge_feed: 300.0,
        ramp_feed: 500.0,
        boundaries: vec![],
        skip: vec![],
    }
}

fn clean(t: &Toolpath) {
    let mut stock = DexelStock::from_stock(&Stock::Box { min: [-10.0, -10.0, -10.0], max: [50.0, 10.0, 0.0], tenon: None }, 0.5).unwrap();
    let r = simulate(t, &tool(), &mut stock, &SimOptions::default()).unwrap();
    let bad: Vec<_> = r.events.iter().filter(|e| matches!(e.kind, EventKind::RapidIntoStock { .. } | EventKind::StockCollision { .. })).collect();
    assert!(bad.is_empty(), "{bad:?}");
}

fn edit(id: &str, kind: EditKind) -> ToolpathEdit {
    ToolpathEdit { id: id.into(), on: true, kind }
}

#[test]
fn the_strategys_own_toolpath_is_clean() {
    clean(&slot());
    clean(&slot_rapided_down());
}

#[test]
fn a_rapid_down_over_floor_whose_pass_was_deleted_is_fed() {
    // Verify Vera, 2026-12-23: a slot in depths, each entered at rapid to just over the one
    // before. With the first depth deleted that rapid would run into stock.
    let t = slot_rapided_down();
    let low = |t: &Toolpath| {
        let down = t.moves.windows(2).filter(|w| w[1].kind == MoveKind::Rapid && w[1].to[2] < w[0].to[2] && w[1].to[2] < 0.0);
        down.map(|w| w[1].to[2]).collect::<Vec<_>>()
    };
    assert_eq!(low(&t).len(), 3);
    let refs = pass_refs(&t);
    let e = apply(&t, &[edit("e", EditKind::DeletePasses { passes: vec![refs[0].clone()] })], &ctx());
    assert_eq!(e.applied.len(), 1, "{:?}", e.toolpath.findings);
    assert_eq!(low(&e.toolpath), Vec::<f64>::new());
    clean(&e.toolpath);
    // An edit made before the strategies went down at rapid still finds its pass.
    let e = apply(&t, &[edit("e", EditKind::DeletePasses { passes: vec![pass_refs(&slot())[2].clone()] })], &ctx());
    assert_eq!(e.applied.len(), 1, "{:?}", e.toolpath.findings);
    clean(&e.toolpath);
    // The last depth deleted leaves the rapids over depths well above it.
    let e = apply(&t, &[edit("e", EditKind::DeletePasses { passes: vec![refs[3].clone()] })], &ctx());
    assert!(!low(&e.toolpath).is_empty());
    clean(&e.toolpath);
}

#[test]
fn trimmed_deleted_split_reversed_and_moved_toolpaths_stay_clean() {
    for t in [slot(), slot_rapided_down()] {
        stays_clean(&t);
    }
}

fn stays_clean(t: &Toolpath) {
    let refs = pass_refs(t);
    let window = Boundary::Drawn {
        loops: vec![vec![
            BoundarySeg::Line { a: [10.0, -5.0], b: [30.0, -5.0] },
            BoundarySeg::Line { a: [30.0, -5.0], b: [30.0, 5.0] },
            BoundarySeg::Line { a: [30.0, 5.0], b: [10.0, 5.0] },
            BoundarySeg::Line { a: [10.0, 5.0], b: [10.0, -5.0] },
        ]],
    };
    let cases: Vec<Vec<ToolpathEdit>> = vec![
        vec![edit("t", EditKind::Trim { boundary: window.clone(), keep: Keep::Outside, z_min: None, z_max: None })],
        vec![edit("t", EditKind::Trim { boundary: window.clone(), keep: Keep::Inside, z_min: None, z_max: None })],
        vec![edit("t", EditKind::Trim { boundary: window, keep: Keep::Inside, z_min: Some(-2.5), z_max: None })],
        vec![edit("d", EditKind::DeletePasses { passes: vec![refs[1].clone()] })],
        vec![edit("s", EditKind::Split { pass: refs[2].clone(), at: [20.0, 0.0, -3.0] })],
        vec![edit("r", EditKind::Reverse { pass: refs[3].clone() })],
        vec![
            edit("r", EditKind::Reverse { pass: refs[0].clone() }),
            edit("d", EditKind::DeleteSpan { pass: refs[1].clone(), from: [5.0, 0.0, -2.0], to: [15.0, 0.0, -2.0] }),
        ],
    ];
    for (i, edits) in cases.iter().enumerate() {
        let e = apply(t, edits, &ctx());
        assert_eq!(e.applied.len(), edits.len(), "case {i}: {:?}", e.toolpath.findings);
        clean(&e.toolpath);
    }
}

#[test]
fn the_check_catches_a_rapid_through_the_stock() {
    // The check is live: a link that rapids across at cutting depth is caught.
    let mut t = slot();
    for m in &mut t.moves {
        if matches!(m.kind, MoveKind::Rapid) && m.to[2] == 2.0 {
            m.to[2] = -0.5;
        }
    }
    let mut stock = DexelStock::from_stock(&Stock::Box { min: [-10.0, -10.0, -10.0], max: [50.0, 10.0, 0.0], tenon: None }, 0.5).unwrap();
    let r = simulate(&t, &tool(), &mut stock, &SimOptions::default()).unwrap();
    assert!(r.events.iter().any(|e| matches!(e.kind, EventKind::RapidIntoStock { .. })));
}
