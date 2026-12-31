//! Scribing on exact faces: every expected height and point is worked out by hand from the shape
//! (flat faces, a step, a circle), never taken from another CAM product.
//!
//! The check that matters is one-sided: the tip is never lower than the scribe depth below the
//! surface it rests on, and at most the following tolerance above that.

use solidcraft_cam_model::{
    Compensation, Coolant, FindingKind, Move, MoveKind, Operation, OperationKind, Passes, Strategy, Tool, ToolKind, Toolpath,
};
use solidcraft_cam_scribe::{MAX_TOLERANCE, ScribeCurve, ScribeError, generate, scribe_stack};
use solidcraft_cam_surface::bezier::Patch;
use solidcraft_cam_surface::part::FacePatch;
use solidcraft_cam_surface::trim::TrimPiece;
use solidcraft_cam_surface::{Part3d, Stop};
use solidcraft_kernel::backend::Solidcore;
use solidcraft_kernel_api::record::brep::{Curve, Frame};

const K: Solidcore = Solidcore;
const DEPTH: f64 = 0.1;
const IDENTITY: [[f64; 4]; 4] = [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [0.0, 0.0, 0.0, 1.0]];

fn tool(kind: ToolKind, d: f64, tip_angle: Option<f64>) -> Tool {
    Tool {
        id: "t1".into(),
        number: 1,
        length_offset: 1,
        diameter_offset: 1,
        kind,
        description: String::new(),
        vendor: None,
        product_id: None,
        diameter: d,
        corner_radius: if kind == ToolKind::BallEndMill { d / 2.0 } else { 0.0 },
        tip_angle,
        tip_diameter: None,
        centre_cutting: None,
        flute_length: 20.0,
        shoulder_length: 25.0,
        body_length: 40.0,
        overall_length: 75.0,
        shaft_diameter: d,
        neck_diameter: None,
        shaft: Vec::new(),
        taper_angle: None,
        flutes: 2,
        thread_pitch: None,
        thread_teeth: None,
        profile_angle: None,
        material: None,
        coolant: Coolant::Flood,
        manual_tool_change: false,
        holder: None,
        presets: vec![],
        extra: Default::default(),
        source: None,
    }
}

/// A 90° spot drill, 6 across: a cone that rises 1 per 1 of radius, out to radius 3.
fn point() -> Tool {
    tool(ToolKind::SpotDrill, 6.0, Some(std::f64::consts::FRAC_PI_2))
}

fn passes() -> Passes {
    Passes {
        top: 0.0,
        bottom: 0.0,
        stepdown: 0.0,
        stepover: 0.0,
        radial_stock_to_leave: 0.0,
        axial_stock_to_leave: 0.0,
        clearance_height: 10.0,
        retract_height: 2.0,
        ramp_angle: None,
        lead_radius: 0.0,
        helix_diameter: None,
        feed_height: None,
        height_refs: None,
        leads: None,
        overlap: 0.0,
    }
}

fn op(kind: OperationKind) -> Operation {
    Operation {
        id: "op1".into(),
        name: "Scribe".into(),
        tool: "t1".into(),
        preset: None,
        spindle_rpm: 8000.0,
        cutting_feed: 1000.0,
        plunge_feed: 300.0,
        coolant: Coolant::Flood,
        compensation: Compensation::Computer,
        kind,
        suppressed: false,
        fixture_avoid: None,
        fixtures_ignored: Vec::new(),
        model: None,
        edits: Vec::new(),
        feeds_source: Default::default(),
        feeds_filled: Vec::new(),
        imported: None,
        copy_of: None,
        speed_up_light_cuts: true,
        pasted: None,
        both_ways: false,
        free_feed: None,
        note: String::new(),
        formulas: Vec::new(),
        auto: Vec::new(),
        same_size: None,
    }
}

fn scribe(depth: f64) -> Operation {
    op(OperationKind::ThreeAxis(Strategy::Scribe { curves: vec!["1::a".into()], depth, passes: passes() }))
}

/// Flat faces, each `(z, x0, y0, x1, y1)`: a plane at height `z` trimmed to that rectangle.
fn flats(faces: &[(f64, f64, f64, f64, f64)]) -> Part3d {
    let mut part = Part3d::default();
    for (face, &(z, x0, y0, x1, y1)) in faces.iter().enumerate() {
        let c = |u: f64, v: f64| [u, v, z, 1.0];
        let patch = Patch { pts: vec![vec![c(-50.0, -50.0), c(-50.0, 50.0)], vec![c(50.0, -50.0), c(50.0, 50.0)]] };
        let bounds = patch.bounds().unwrap();
        let line = |a: [f64; 2], b: [f64; 2]| TrimPiece::new(vec![[a[0], a[1], 1.0, 0.0], [b[0], b[1], 1.0, 0.0]]).unwrap();
        part.patches.push(FacePatch { face, group: 0, patch, rect: [-50.0, -50.0, 50.0, 50.0], bounds });
        part.trims.push(Some(vec![line([x0, y0], [x1, y0]), line([x1, y0], [x1, y1]), line([x1, y1], [x0, y1]), line([x0, y1], [x0, y0])]));
    }
    part
}

/// The plate most tests scribe on: its top at 5 over [0, 20]².
fn plate() -> Part3d {
    flats(&[(5.0, 0.0, 0.0, 20.0, 20.0)])
}

fn line(chain: u64, a: [f64; 3], b: [f64; 3]) -> ScribeCurve {
    ScribeCurve {
        reference: format!("1::c{chain}"),
        chain,
        curve: Curve::Line { start: a, end: b },
        interval: [0.0, 1.0],
        forward: true,
        placement: IDENTITY,
        start: a,
    }
}

fn made(part: &Part3d, tool: &Tool, op: &Operation, curves: &[ScribeCurve]) -> Toolpath {
    generate(&K, part, tool, op, curves, 5.0, Stop::NEVER).unwrap()
}

fn feeds(tp: &Toolpath) -> Vec<&Move> {
    tp.moves.iter().filter(|m| matches!(m.kind, MoveKind::Linear)).collect()
}

/// Never below `want`, at most the tolerance above it.
fn assert_height(got: f64, want: f64, what: &str) {
    assert!(got >= want - 1e-9, "{what}: {got} is below {want}");
    assert!(got <= want + MAX_TOLERANCE + 1e-9, "{what}: {got} is more than the tolerance above {want}");
}

fn near(a: [f64; 3], b: [f64; 3], tol: f64) -> bool {
    (0..3).all(|k| (a[k] - b[k]).abs() <= tol)
}

/// On a flat face every tool's tip runs the depth below the face, whatever its shape: a point,
/// a ball and a flat end mill. The tool comes over the start at the clearance height, rapids to
/// the retract height above the face, plunges at the plunge feed, cuts at the cutting feed and
/// leaves straight up to the clearance height.
#[test]
fn on_a_flat_face_the_tip_runs_the_depth_below_it() {
    let part = plate();
    let curve = [line(1, [2.0, 10.0, 5.0], [18.0, 10.0, 5.0])];
    for t in [point(), tool(ToolKind::BallEndMill, 3.0, None), tool(ToolKind::FlatEndMill, 3.0, None)] {
        let tp = made(&part, &t, &scribe(DEPTH), &curve);
        assert!(tp.findings.is_empty(), "{:?}", tp.findings);
        assert_eq!((tp.operation.as_str(), tp.tool.as_str(), tp.work_plane), ("op1", "t1", None));
        let cut = feeds(&tp);
        assert!(cut.len() >= 2, "{:?}", tp.moves);
        for m in &cut {
            assert_height(m.to[2], 5.0 - DEPTH, "tip on the flat");
            assert!((m.to[1] - 10.0).abs() < 1e-9 && (2.0 - 1e-9..=18.0 + 1e-9).contains(&m.to[0]), "{:?}", m.to);
        }
        assert!((cut[0].feed, cut[1].feed) == (300.0, 1000.0), "{:?}", tp.moves);
        assert!((cut[0].to[0] - 2.0).abs() < 1e-9 && (cut[cut.len() - 1].to[0] - 18.0).abs() < 1e-9);
        let [first, down, .., last] = tp.moves.as_slice() else { panic!("{:?}", tp.moves) };
        assert!(matches!(first.kind, MoveKind::Rapid) && near(first.to, [2.0, 10.0, 15.0], 1e-9), "{first:?}");
        assert!(matches!(down.kind, MoveKind::Rapid) && near(down.to, [2.0, 10.0, 7.0], 1e-9), "{down:?}");
        assert!(matches!(last.kind, MoveKind::Rapid) && near(last.to, [18.0, 10.0, 15.0], 1e-9), "{last:?}");
        assert!(tp.moves.iter().all(|m| m.axis == [0.0, 0.0, 1.0]));
    }
}

/// A scribe line drawn "in the air" over the part lands on the part along the tool axis: the
/// toolpath is the one the same line on the face gives.
#[test]
fn a_line_in_the_air_lands_on_the_part_along_the_tool_axis() {
    let part = plate();
    let on = made(&part, &point(), &scribe(DEPTH), &[line(1, [2.0, 10.0, 5.0], [18.0, 10.0, 5.0])]);
    let above = made(&part, &point(), &scribe(DEPTH), &[line(1, [2.0, 10.0, 30.0], [18.0, 10.0, 41.0])]);
    assert_eq!(on.moves, above.moves);
}

/// A line that runs off the part is cut to the part's edge and no further (beside the part the
/// point would otherwise slide down its own flank, toward whatever holds the part), and the
/// stretch left out is named once, where the cut stops.
#[test]
fn a_line_off_the_part_is_cut_to_the_edge_and_named() {
    let part = plate();
    let tp = made(&part, &point(), &scribe(DEPTH), &[line(1, [10.0, 10.0, 5.0], [30.0, 10.0, 5.0])]);
    let cut = feeds(&tp);
    for m in &cut {
        assert!(m.to[2] >= 5.0 - DEPTH - 1e-9, "tip below the depth at {:?}", m.to);
        assert!(m.to[0] <= 20.0 + 1e-3, "cut past the edge at {:?}", m.to);
    }
    let end = cut[cut.len() - 1].to;
    assert!((20.0 - 0.01..=20.0 + 1e-3).contains(&end[0]), "the cut stops at the edge: {end:?}");
    let [finding] = tp.findings.as_slice() else { panic!("{:?}", tp.findings) };
    assert!(finding.kind == FindingKind::Unreached && (finding.at[0] - 20.0).abs() < 0.02, "{finding:?}");
    // The other way round the cut starts at the edge, and is named once there too.
    let back = made(&part, &point(), &scribe(DEPTH), &[line(1, [30.0, 10.0, 5.0], [10.0, 10.0, 5.0])]);
    let cut = feeds(&back);
    assert!((20.0 - 0.01..=20.0 + 1e-3).contains(&cut[0].to[0]), "{:?}", cut[0].to);
    assert_eq!(back.findings.len(), 1, "{:?}", back.findings);
}

/// Beside a step the point is held off by its own flank and never cuts deeper than asked. A
/// 90° point 0.5 from the edge of a face 3 higher touches that edge 0.5 up its flank, so its
/// raised tip rests at 8 - 0.5 and the real tip the depth below that. Further from the step
/// than its radius of 3 it is down on the lower face.
#[test]
fn beside_a_step_the_flank_holds_the_point_off() {
    let part = flats(&[(5.0, 0.0, 0.0, 10.0, 20.0), (8.0, 10.0, 0.0, 20.0, 20.0)]);
    let by_step = made(&part, &point(), &scribe(DEPTH), &[line(1, [9.5, 2.0, 5.0], [9.5, 18.0, 5.0])]);
    for m in feeds(&by_step) {
        assert_height(m.to[2], 8.0 - 0.5 - DEPTH, "point beside the step");
    }
    let clear = made(&part, &point(), &scribe(DEPTH), &[line(1, [5.0, 2.0, 5.0], [5.0, 18.0, 5.0])]);
    for m in feeds(&clear) {
        assert_height(m.to[2], 5.0 - DEPTH, "point clear of the step");
    }
}

/// An arc is followed on the curve itself: every tip point is within the following tolerance
/// inside the circle and never outside it, from the arc's start to its end.
#[test]
fn an_arc_is_followed_on_the_curve_itself() {
    let part = plate();
    let circle = Curve::Circle { frame: Frame { origin: [10.0, 10.0, 9.0], x_axis: [1.0, 0.0, 0.0], y_axis: [0.0, 1.0, 0.0] }, radius: 5.0 };
    let quarter = ScribeCurve {
        reference: "1::arc".into(),
        chain: 1,
        curve: circle,
        interval: [0.0, std::f64::consts::FRAC_PI_2],
        forward: true,
        placement: IDENTITY,
        start: [15.0, 10.0, 9.0],
    };
    let tp = made(&part, &point(), &scribe(DEPTH), std::slice::from_ref(&quarter));
    let cut = feeds(&tp);
    assert!(cut.len() > 8, "an arc of radius 5 needs more than a few chords at 0.01: {}", cut.len());
    for m in &cut {
        let r = (m.to[0] - 10.0).hypot(m.to[1] - 10.0);
        assert!((5.0 - MAX_TOLERANCE - 1e-9..=5.0 + 1e-9).contains(&r), "radius {r} at {:?}", m.to);
        assert_height(m.to[2], 5.0 - DEPTH, "tip on the arc");
    }
    assert!(near(cut[0].to, [15.0, 10.0, cut[0].to[2]], 1e-9) && near(cut[cut.len() - 1].to, [10.0, 15.0, cut[0].to[2]], 1e-6));
    // Run the other way by the file, it starts where it ended.
    let back = made(&part, &point(), &scribe(DEPTH), &[ScribeCurve { forward: false, ..quarter }]);
    assert!(near(feeds(&back)[0].to, [10.0, 15.0, cut[0].to[2]], 1e-6));
}

/// Pieces of one chain that meet are cut without lifting; separate curves are cut nearest end
/// first, from that end, with a rapid at the retract height between them.
#[test]
fn chains_are_cut_whole_and_curves_nearest_end_first() {
    let part = plate();
    let plunges = |tp: &Toolpath| tp.moves.iter().filter(|m| matches!(m.kind, MoveKind::Linear) && m.feed == 300.0).count();
    let chain = [line(7, [2.0, 2.0, 5.0], [8.0, 2.0, 5.0]), line(7, [8.0, 2.0, 5.0], [8.0, 9.0, 5.0])];
    let one = made(&part, &point(), &scribe(DEPTH), &chain);
    assert_eq!(plunges(&one), 1, "{:?}", one.moves);
    // The same two pieces as two chains: two cuts.
    let apart = [line(7, [2.0, 2.0, 5.0], [8.0, 2.0, 5.0]), line(8, [8.0, 2.0, 5.0], [8.0, 9.0, 5.0])];
    assert_eq!(plunges(&made(&part, &point(), &scribe(DEPTH), &apart)), 2);

    // From (8, 2) the second line's far end (12, 18) is nearer than its start (18, 18): it is
    // cut from (12, 18) to (18, 18).
    let two = [line(1, [2.0, 2.0, 5.0], [8.0, 2.0, 5.0]), line(2, [18.0, 18.0, 5.0], [12.0, 18.0, 5.0])];
    let tp = made(&part, &point(), &scribe(DEPTH), &two);
    assert_eq!(plunges(&tp), 2);
    let rapids: Vec<[f64; 3]> = tp.moves.iter().filter(|m| matches!(m.kind, MoveKind::Rapid)).map(|m| m.to).collect();
    let want = [[2.0, 2.0, 15.0], [2.0, 2.0, 7.0], [8.0, 2.0, 7.0], [12.0, 18.0, 7.0], [12.0, 18.0, 7.0], [18.0, 18.0, 15.0]];
    assert!(rapids.len() == want.len() && rapids.iter().zip(want).all(|(a, b)| near(*a, b, 1e-9)), "{rapids:?}");
}

/// A scribe in a tilted work plane carries the plane; the moves are in it.
#[test]
fn a_tilted_scribe_carries_its_work_plane() {
    let plane = ([1.0, 2.0, 3.0], [1.0, 0.0, 0.0], [0.0, 0.6, 0.8]);
    let kind = OperationKind::Positional {
        origin: plane.0,
        x_axis: plane.1,
        z_axis: plane.2,
        strategy: Strategy::Scribe { curves: vec!["1::a".into()], depth: DEPTH, passes: passes() },
    };
    let tp = made(&plate(), &point(), &op(kind), &[line(1, [2.0, 10.0, 5.0], [18.0, 10.0, 5.0])]);
    assert_eq!(tp.work_plane, Some(plane));
}

/// What cannot be scribed is refused by name: an operation that is no scribe, a tool with no
/// point to model, heights that give no room, and curves with no part under any of them.
#[test]
fn what_cannot_be_scribed_is_refused_by_name() {
    let part = plate();
    let curve = [line(1, [2.0, 10.0, 5.0], [18.0, 10.0, 5.0])];
    let run = |tool: &Tool, op: &Operation, curves: &[ScribeCurve]| generate(&K, &part, tool, op, curves, 5.0, Stop::NEVER).unwrap_err();
    assert_eq!(
        run(
            &point(),
            &op(OperationKind::ThreeAxis(Strategy::Face {
                passes: passes(),
                ends: None,
                finish_depth: 0.0,
                direction: Default::default(),
                outline: Vec::new(),
                boundary: None,
            })),
            &curve
        ),
        ScribeError::NotScribe("op1".into())
    );
    assert!(matches!(run(&tool(ToolKind::SpotDrill, 6.0, None), &scribe(DEPTH), &curve), ScribeError::Tool { .. }));
    assert!(matches!(run(&tool(ToolKind::Tap, 6.0, None), &scribe(DEPTH), &curve), ScribeError::Tool { .. }));
    // A tip flat or pilot the record does not give: refused, never taken as a sharp point.
    for kind in [ToolKind::ChamferMill, ToolKind::CounterSink, ToolKind::CenterDrill] {
        let refused = run(&tool(kind, 6.0, Some(std::f64::consts::FRAC_PI_2)), &scribe(DEPTH), &curve);
        assert!(matches!(&refused, ScribeError::Tool { why, .. } if why.contains("tip flat")), "{kind:?}: {refused}");
    }
    assert!(generate(&K, &part, &tool(ToolKind::Drill, 6.0, Some(2.0)), &scribe(DEPTH), &curve, 5.0, Stop::NEVER).is_ok());
    let tapered = Tool { taper_angle: Some(0.1), ..tool(ToolKind::FlatEndMill, 3.0, None) };
    assert!(matches!(run(&tapered, &scribe(DEPTH), &curve), ScribeError::Tool { .. }));
    assert!(matches!(run(&point(), &scribe(-0.1), &curve), ScribeError::Parameter { name: "scribe depth", .. }));
    assert!(matches!(run(&point(), &scribe(f64::NAN), &curve), ScribeError::Parameter { name: "scribe depth", .. }));
    let no_room = op(OperationKind::ThreeAxis(Strategy::Scribe { curves: vec![], depth: DEPTH, passes: Passes { retract_height: 0.0, ..passes() } }));
    assert!(matches!(run(&point(), &no_room, &curve), ScribeError::Parameter { name: "retract height", .. }));
    // Nothing under the curve, and no curves at all.
    let off = [line(1, [30.0, 30.0, 5.0], [40.0, 30.0, 5.0])];
    assert!(matches!(run(&point(), &scribe(DEPTH), &off), ScribeError::NothingToCut { .. }));
    assert!(matches!(run(&point(), &scribe(DEPTH), &[]), ScribeError::NothingToCut { .. }));
    // A depth of zero is a scribe that only touches: allowed.
    assert!(generate(&K, &part, &point(), &scribe(0.0), &curve, 5.0, Stop::NEVER).is_ok());
    assert!(scribe_stack(&point(), 0.0).is_ok());
    // A curve off the part beside one on it is a finding, not a refusal.
    let both = [curve[0].clone(), ScribeCurve { chain: 2, ..off[0].clone() }];
    let tp = generate(&K, &part, &point(), &scribe(DEPTH), &both, 5.0, Stop::NEVER).unwrap();
    assert_eq!(tp.findings.len(), 1, "{:?}", tp.findings);
}
