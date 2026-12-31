//! Simulation tests. Every expected value is derived by hand from the geometry in the test (the
//! derivation is in the comment beside it); none comes from another CAM product.

use std::f64::consts::PI;

use solidcraft_cam_model::{
    Axis, AxisKind, Coolant, DrillCycle, EngraveContent, Holder, HolderSegment, Machine, Move, MoveKind, RotaryLimits, Tool, ToolKind, Toolpath,
};
use solidcraft_math::{Loop2, Region2, Rigid3, Seg2, Vec2, Vec3, Vec3Geom};

use crate::*;

pub(crate) fn tool(kind: ToolKind, diameter: f64, corner: f64, flute: f64, stick: f64, shaft: f64) -> Tool {
    Tool {
        id: "t".into(),
        number: 1,
        length_offset: 1,
        diameter_offset: 1,
        kind,
        description: String::new(),
        vendor: None,
        product_id: None,
        diameter,
        corner_radius: corner,
        tip_angle: None,
        flute_length: flute,
        shoulder_length: flute,
        body_length: stick,
        overall_length: stick + 20.0,
        shaft_diameter: shaft,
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

fn flat(d: f64) -> Tool {
    tool(ToolKind::FlatEndMill, d, 0.0, 20.0, 30.0, d)
}

const Z: [f64; 3] = [0.0, 0.0, 1.0];

fn mv(kind: MoveKind, to: [f64; 3], feed: f64) -> Move {
    Move { role: solidcraft_cam_model::MoveRole::Auto, kind, to, axis: Z, feed }
}
fn rapid(to: [f64; 3]) -> Move {
    mv(MoveKind::Rapid, to, 0.0)
}
fn line(to: [f64; 3]) -> Move {
    mv(MoveKind::Linear, to, 1000.0)
}
fn path(moves: Vec<Move>) -> Toolpath {
    Toolpath {
        operation: "op".into(),
        tool: "t".into(),
        spindle_rpm: 10000.0,
        coolant: Coolant::Flood,
        work_plane: None,
        moves,
        findings: vec![],
        control_profile: None,
    }
}

fn near(a: f64, b: f64, tol: f64) -> bool {
    (a - b).abs() <= tol
}

fn iv(c: &Cutter, tip: [f64; 3], axis: [f64; 3], x: f64, y: f64, part: ToolPart) -> Vec<(f64, f64)> {
    let mut out = Vec::new();
    c.line_intervals(Vec3::new(tip[0], tip[1], tip[2]), Vec3::new(axis[0], axis[1], axis[2]), Vec3::new(x, y, 0.0), Vec3::Z, |k| k == part, &mut out);
    out
}

// ---- The tool solid ----

#[test]
fn a_flat_end_mill_is_a_cylinder_of_flutes_under_its_shank() {
    let c = Cutter::from_tool(&flat(10.0)).unwrap();
    // Inside the radius: flutes from the tip to 20, shank from 20 to the stick-out of 30.
    assert_eq!(iv(&c, [0.0, 0.0, 0.0], Z, 3.0, 0.0, ToolPart::Flutes), vec![(0.0, 20.0)]);
    assert_eq!(iv(&c, [0.0, 0.0, 0.0], Z, 3.0, 0.0, ToolPart::Shank), vec![(20.0, 30.0)]);
    assert!(iv(&c, [0.0, 0.0, 0.0], Z, 6.0, 0.0, ToolPart::Flutes).is_empty());
}

#[test]
fn tip_shapes_reach_down_to_their_profiles() {
    // Ball of radius 5: at 3 from the axis the surface is 5 − √(25 − 9) = 1 above the tip.
    let ball = Cutter::from_tool(&tool(ToolKind::BallEndMill, 10.0, 5.0, 20.0, 30.0, 10.0)).unwrap();
    let got = iv(&ball, [0.0; 3], Z, 3.0, 0.0, ToolPart::Flutes);
    assert!(near(got[0].0, 1.0, 1e-12), "{got:?}");
    assert!(near(ball.flute_bottom(3.0).unwrap(), 1.0, 1e-12));
    // 90° chamfer mill: at 2 from the axis the cone is 2 / tan 45° = 2 up.
    let chamfer = Cutter::from_tool(&tool(ToolKind::ChamferMill, 10.0, 0.0, 20.0, 30.0, 10.0)).unwrap();
    assert!(near(iv(&chamfer, [0.0; 3], Z, 2.0, 0.0, ToolPart::Flutes)[0].0, 2.0, 1e-12));
    // 118° drill (the default): 2 / tan 59°.
    let drill = Cutter::from_tool(&tool(ToolKind::Drill, 10.0, 0.0, 40.0, 50.0, 10.0)).unwrap();
    assert!(near(iv(&drill, [0.0; 3], Z, 2.0, 0.0, ToolPart::Flutes)[0].0, 2.0 / 59f64.to_radians().tan(), 1e-12));
    // Bull nose 10 × r2: corner centre 3 from the axis, 2 up; at 4 from the axis the torus is
    // 2 − √(4 − 1) up, kept within the corner sag.
    let bull = Cutter::from_tool(&tool(ToolKind::BullNoseEndMill, 10.0, 2.0, 20.0, 30.0, 10.0)).unwrap();
    let got = iv(&bull, [0.0; 3], Z, 4.0, 0.0, ToolPart::Flutes);
    let low = got.iter().map(|g| g.0).fold(f64::INFINITY, f64::min);
    assert!(near(low, 2.0 - 3f64.sqrt(), 2.0 * cutter::CORNER_SAG), "{low}");
    assert!(bull.flutes_widen() && ball.flutes_widen() && drill.flutes_widen());
}

#[test]
fn a_tilted_tool_is_cut_by_a_vertical_line_through_its_side() {
    // Axis along +X, radius 5: the line x = 10, y = 3 meets the cylinder at z = ±√(25 − 9) = ±4.
    let c = Cutter::from_tool(&flat(10.0)).unwrap();
    let got = iv(&c, [0.0, 0.0, 0.0], [1.0, 0.0, 0.0], 10.0, 3.0, ToolPart::Flutes);
    assert_eq!(got.len(), 1);
    assert!(near(got[0].0, -4.0, 1e-12) && near(got[0].1, 4.0, 1e-12), "{got:?}");
    // A ball tilted 45°: its sphere's centre is 5 along the axis; the line through that centre
    // meets the sphere 5 below it.
    let ball = Cutter::from_tool(&tool(ToolKind::BallEndMill, 10.0, 5.0, 20.0, 30.0, 10.0)).unwrap();
    let a = [0.5f64.sqrt(), 0.0, 0.5f64.sqrt()];
    let cx = 5.0 * a[0];
    let got = iv(&ball, [0.0; 3], a, cx, 0.0, ToolPart::Flutes);
    let low = got.iter().map(|g| g.0).fold(f64::INFINITY, f64::min);
    assert!(near(low, 5.0 * a[2] - 5.0, 1e-9), "{got:?}");
}

#[test]
fn a_holder_stacks_up_from_the_stick_out() {
    let mut t = flat(10.0);
    t.holder = Some(Holder {
        description: "h".into(),
        product_id: None,
        segments: vec![HolderSegment { height: 10.0, lower_diameter: 30.0, upper_diameter: 40.0 }],
    });
    let c = Cutter::from_tool(&t).unwrap();
    // At 12 from the axis the holder's cone (radius 15 → 20 over 30 → 40) is inside, the shank not.
    assert_eq!(iv(&c, [0.0; 3], Z, 12.0, 0.0, ToolPart::Holder), vec![(30.0, 40.0)]);
    assert!(near(c.length(), 40.0, 0.0));
    // At 17.5 from the axis the cone starts halfway up.
    assert!(near(iv(&c, [0.0; 3], Z, 17.5, 0.0, ToolPart::Holder)[0].0, 35.0, 1e-12));
}

/// A holder's end is a solid flat, though the view drew it open round the shank: a pin that stands
/// up beside the shank, all of it inside the nose's edge, is hit by the flat, in the stock, the part
/// and a fixture (George, 2026-12-31).
#[test]
fn a_pin_that_stands_up_inside_the_holders_nose_is_hit_by_its_flat() {
    let mut t = flat(10.0);
    let segments = vec![HolderSegment { height: 40.0, lower_diameter: 50.0, upper_diameter: 50.0 }];
    t.holder = Some(Holder { description: "h".into(), product_id: None, segments });
    // The holder starts 30 up the tool: 2 into a pin 32 tall, at 9 to 13 from the axis, with the
    // shank's side at 5 and the nose's edge at 25. A pin 29 tall is clear of it by 1.
    let down = path(vec![rapid([0.0, 0.0, 60.0]), line([0.0, 0.0, 0.0])]);
    for (tall, hit) in [(32.0, true), (29.0, false)] {
        let pin = CylinderSolid { center: Vec2::new(11.0, 0.0), radius: 2.0, z_min: -5.0, z_max: tall };
        let mut stock = DexelStock::cylinder([11.0, 0.0, 0.0], 2.0, -5.0, tall, 0.25).unwrap();
        let met = simulate(&down, &t, &mut stock, &SimOptions::default()).unwrap();
        let holder = |k: &EventKind| *k == EventKind::StockCollision { part: ToolPart::Holder };
        assert_eq!(met.first(holder).map(|e| near(e.depth, 2.0, 1e-6)), hit.then_some(true), "stock, {tall} tall: {:?}", met.events);
        let options = PartCheckOptions::default();
        let part = check_part(&down, &t, Some(&pin), None, &options).unwrap();
        assert_eq!(part.events.iter().any(|e| near(e.depth, 2.0, 0.05)), hit, "part, {tall} tall: {:?}", part.events);
        let held = check_part(&down, &t, None, Some(&pin), &options).unwrap();
        assert_eq!(held.events.iter().any(|e| near(e.depth, 2.0, 0.05)), hit, "fixture, {tall} tall: {:?}", held.events);
        assert!(part.left_out.is_empty() && held.left_out.is_empty());
    }
}

#[test]
fn tools_that_cannot_be_simulated_are_refused() {
    assert!(Cutter::from_tool(&tool(ToolKind::Probe, 6.0, 0.0, 10.0, 20.0, 6.0)).is_err());
    assert!(Cutter::from_tool(&flat(f64::NAN)).is_err());
    assert!(Cutter::from_tool(&flat(-1.0)).is_err());
    assert!(Cutter::from_tool(&tool(ToolKind::FlatEndMill, 10.0, 0.0, 0.0, 30.0, 10.0)).is_err());
    let mut tapered = flat(10.0);
    tapered.taper_angle = Some(0.05);
    assert!(Cutter::from_tool(&tapered).is_err());
    tapered.taper_angle = Some(f64::NAN);
    assert!(Cutter::from_tool(&tapered).is_err());
    tapered.taper_angle = Some(0.0);
    assert!(Cutter::from_tool(&tapered).is_ok());
    let mut t = flat(10.0);
    t.holder = Some(Holder {
        description: "h".into(),
        product_id: None,
        segments: vec![HolderSegment { height: f64::INFINITY, lower_diameter: 30.0, upper_diameter: 40.0 }],
    });
    assert!(Cutter::from_tool(&t).is_err());
}

// ---- Motion ----

#[test]
fn arcs_follow_their_direction_and_cycles_go_down_and_back() {
    let quarter = |ccw| path(vec![rapid([10.0, 0.0, 0.0]), mv(MoveKind::Arc { center: [0.0; 3], normal: Z, ccw }, [0.0, 10.0, 0.0], 500.0)]);
    let ccw = motion::spans(&quarter(true), None, 0.001).unwrap();
    assert!(ccw.iter().all(|s| s.to.x >= -1e-9 && s.to.y >= -1e-9 && near((s.to.x * s.to.x + s.to.y * s.to.y).sqrt(), 10.0, 1e-9)));
    // Clockwise from +X to +Y goes the long way, through −Y and −X.
    let cw = motion::spans(&quarter(false), None, 0.001).unwrap();
    assert!(cw.iter().any(|s| s.to.x < -9.0) && cw.iter().any(|s| s.to.y < -9.0));
    let drill = path(vec![
        rapid([0.0, 0.0, 50.0]),
        mv(MoveKind::Cycle { cycle: DrillCycle::Drill { dwell_s: 0.0 }, depth: 10.0, retract: 2.0 }, [5.0, 0.0, 0.0], 100.0),
    ]);
    let s = motion::spans(&drill, None, 0.01).unwrap();
    // Across at Z50, down to the R plane at Z2, feed to −10, back to Z2, then (G98, as the posts
    // write it) straight up to Z50 where it came in.
    let ends: Vec<[f64; 3]> = s.iter().map(|s| [s.to.x, s.to.y, s.to.z]).collect();
    assert_eq!(ends, vec![[5.0, 0.0, 50.0], [5.0, 0.0, 2.0], [5.0, 0.0, -10.0], [5.0, 0.0, 2.0], [5.0, 0.0, 50.0]]);
    assert_eq!(s.iter().map(|s| s.rapid).collect::<Vec<_>>(), vec![true, true, false, true, true]);
}

/// A toolpath that begins with cycles starts at the first one's R plane, as the posts write it
/// (`G43 Z<R>`): G98 then returns there, so the tool crosses from hole A to hole B at R, never
/// at where the last operation ended, and the time counts no rise (Vera, #208). With no start,
/// hole A is still drilled, from its R plane.
#[test]
fn a_toolpath_that_starts_with_cycles_crosses_between_holes_at_the_r_plane() {
    let cycle = || MoveKind::Cycle { cycle: DrillCycle::Drill { dwell_s: 0.0 }, depth: 10.0, retract: 2.0 };
    let drill = path(vec![mv(cycle(), [0.0, 0.0, 0.0], 100.0), mv(cycle(), [20.0, 0.0, 0.0], 100.0)]);
    let s = motion::spans(&drill, Some([0.0, 0.0, 50.0]), 0.01).unwrap();
    let ends: Vec<[f64; 3]> = s.iter().map(|s| [s.to.x, s.to.y, s.to.z]).collect();
    // From Z50 down to R at Z2, feed to -10, back to Z2; across to B at Z2; down and back.
    assert_eq!(ends, vec![[0.0, 0.0, 2.0], [0.0, 0.0, -10.0], [0.0, 0.0, 2.0], [20.0, 0.0, 2.0], [20.0, 0.0, -10.0], [20.0, 0.0, 2.0]]);
    let t = cycle_time(&drill, 6000.0, Some([0.0, 0.0, 50.0])).unwrap();
    // Rapids: 48 down, 12 up, 20 across, 12 up (no rise back to 50); feeds 12 + 12 at 100.
    assert!(near(t.rapid_length, 48.0 + 12.0 + 20.0 + 12.0, 1e-12), "{t:?}");
    assert!(near(t.feed_length, 24.0, 1e-12), "{t:?}");

    let s = motion::spans(&drill, None, 0.01).unwrap();
    assert!(s.iter().any(|s| !s.rapid && near(s.from.x, 0.0, 1e-12) && near(s.to.z, -10.0, 1e-12)), "hole A is drilled: {s:?}");
    let t = cycle_time(&drill, 6000.0, None).unwrap();
    assert!(near(t.feed_length, 24.0, 1e-12), "{t:?}");
}

/// Engraved text runs as its strokes: from Z 10 over (1, 0) at R 2, down 2.5 at 100, along 6 at
/// 400, up, then on to (5, 6, 2). At a 6000 mm/min rapid rate the rapids take their longest axis:
/// 8 + 2.5 + 4 = 14.5 mm, 0.145 s; the feeds 2.5 / 100 + 6 / 400 minutes, 2.4 s.
#[test]
fn engraved_text_runs_as_its_strokes() {
    let text = |strokes: Vec<Move>| {
        mv(
            MoveKind::TextEngrave {
                content: EngraveContent::Text { text: "I".into() },
                height: 6.0,
                angle: 0.0,
                depth: 0.5,
                retract: 2.0,
                plunge_feed: 100.0,
                sharp_corners: true,
                strokes,
            },
            [0.0, 0.0, 0.0],
            400.0,
        )
    };
    let strokes = vec![
        rapid([1.0, 0.0, 2.0]),
        mv(MoveKind::Linear, [1.0, 0.0, -0.5], 100.0),
        mv(MoveKind::Linear, [1.0, 6.0, -0.5], 400.0),
        rapid([1.0, 6.0, 2.0]),
    ];
    let p = path(vec![rapid([0.0, 0.0, 10.0]), text(strokes), rapid([5.0, 6.0, 2.0])]);
    let s = motion::spans(&p, None, 0.01).unwrap();
    let ends: Vec<[f64; 3]> = s.iter().map(|s| [s.to.x, s.to.y, s.to.z]).collect();
    assert_eq!(ends, vec![[1.0, 0.0, 2.0], [1.0, 0.0, -0.5], [1.0, 6.0, -0.5], [1.0, 6.0, 2.0], [5.0, 6.0, 2.0]]);
    assert_eq!(s.iter().map(|s| s.rapid).collect::<Vec<_>>(), vec![true, false, false, true, true]);
    assert_eq!((s[1].feed, s[2].feed), (100.0, 400.0));
    let t = cycle_time(&p, 6000.0, None).unwrap();
    assert!(near(t.feed_length, 8.5, 1e-12) && near(t.feed_s, 2.4, 1e-12), "{t:?}");
    assert!(near(t.rapid_s, 0.145, 1e-12), "{t:?}");
    // Strokes hold only rapids and lines.
    let arc = mv(MoveKind::Arc { center: [0.0; 3], normal: Z, ccw: true }, [0.0, 1.0, 0.0], 100.0);
    let bad = path(vec![rapid([1.0, 0.0, 0.0]), text(vec![rapid([1.0, 0.0, 0.0]), arc])]);
    assert!(motion::spans(&bad, None, 0.01).is_err());
    assert!(cycle_time(&bad, 6000.0, None).is_err());
}

#[test]
fn a_probe_cycle_runs_as_its_whole_expanded_path() {
    use solidcraft_cam_model::{ProbeAxis, ProbeCycle};
    // A 6 mm stylus, Q 10.16, R 5.08; protected move to X-8.08 (r + R off a face at X0), then a
    // single-surface X touch: to X7.16 (r short of the face plus Q) and back (cam-model's
    // probe tests derive these).
    let probe = |cycle: ProbeCycle, to: [f64; 3]| {
        mv(MoveKind::Probe { cycle, overtravel: 10.16, clearance: 5.08, stylus_radius: 3.0, update: Default::default() }, to, 1016.0)
    };
    let p = path(vec![
        rapid([-8.08, 0.0, 20.0]),
        mv(MoveKind::ProbeMove, [-8.08, 0.0, -4.0], 1016.0),
        probe(ProbeCycle::Surface { axis: ProbeAxis::X, target: 0.0 }, [-8.08, 0.0, -4.0]),
        mv(MoveKind::ProbeMove, [-8.08, 0.0, 20.0], 1016.0),
    ]);
    let s = motion::spans(&p, None, 0.01).unwrap();
    let ends: Vec<[f64; 3]> = s.iter().map(|s| [s.to.x, s.to.y, s.to.z]).collect();
    assert_eq!(ends, vec![[-8.08, 0.0, -4.0], [7.16, 0.0, -4.0], [-8.08, 0.0, -4.0], [-8.08, 0.0, 20.0]]);
    assert!(s.iter().all(|s| !s.rapid && s.feed == 1016.0));
    // 24 down, 15.24 out and back, 24 up = 78.48 mm at 1016 mm/min.
    let t = cycle_time(&p, 6000.0, None).unwrap();
    assert!(near(t.feed_length, 78.48, 1e-9) && near(t.feed_s, 78.48 / 1016.0 * 60.0, 1e-9), "{t:?}");
    // A cycle that cannot be expanded (a bore too small for the stylus) is refused, not skipped.
    let bad = path(vec![rapid([0.0, 0.0, -4.0]), probe(ProbeCycle::Bore { diameter: 6.0 }, [0.0, 0.0, -4.0])]);
    assert!(motion::spans(&bad, None, 0.01).is_err());
    assert!(cycle_time(&bad, 6000.0, None).is_err());
}

/// Plan "Manual NC" (Verify Vera): a Manual NC entry moves nothing, the tool's place after it is
/// not known (the post sent Z to machine home), and a dwell adds its seconds.
#[test]
fn a_manual_entry_moves_nothing_and_a_dwell_adds_its_seconds() {
    use solidcraft_cam_model::ManualAction;
    let p = path(vec![
        rapid([0.0, 0.0, 5.0]),
        line([10.0, 0.0, 5.0]),
        mv(MoveKind::Manual { action: ManualAction::Dwell { seconds: 2.0 } }, [0.0; 3], 0.0),
        rapid([50.0, 0.0, 5.0]),
        line([60.0, 0.0, 5.0]),
    ]);
    let s = motion::spans(&p, None, 0.01).unwrap();
    let ends: Vec<([f64; 3], bool)> = s.iter().map(|s| ([s.to.x, s.to.y, s.to.z], s.rapid)).collect();
    // No rapid from where the first line ended to the second's start: that move was the post's.
    assert_eq!(ends, vec![([10.0, 0.0, 5.0], false), ([60.0, 0.0, 5.0], false)]);
    let t = cycle_time(&p, 6000.0, None).unwrap();
    assert!(near(t.dwell_s, 2.0, 1e-12) && near(t.feed_length, 20.0, 1e-9) && t.rapid_length == 0.0, "{t:?}");
}

#[test]
fn bad_moves_are_refused() {
    let nan = path(vec![rapid([0.0; 3]), line([f64::NAN, 0.0, 0.0])]);
    assert!(motion::spans(&nan, None, 0.01).is_err());
    let mut zero_axis = path(vec![rapid([0.0; 3]), line([1.0, 0.0, 0.0])]);
    zero_axis.moves[1].axis = [0.0; 3];
    assert!(motion::spans(&zero_axis, None, 0.01).is_err());
    let off_circle = path(vec![rapid([10.0, 0.0, 0.0]), mv(MoveKind::Arc { center: [0.0; 3], normal: Z, ccw: true }, [0.0, 20.0, 0.0], 500.0)]);
    assert!(motion::spans(&off_circle, None, 0.01).is_err());
    assert!(motion::spans(&off_circle, None, 0.0).is_err());
    // A cycle's R plane is an absolute Z: below the hole top, or on an axis that never rises to
    // it, is refused.
    let cycle = |retract: f64, axis: [f64; 3]| {
        let mut m = mv(MoveKind::Cycle { cycle: DrillCycle::Drill { dwell_s: 0.0 }, depth: 5.0, retract }, [0.0, 0.0, 10.0], 100.0);
        m.axis = axis;
        path(vec![rapid([0.0, 0.0, 50.0]), m])
    };
    assert!(motion::spans(&cycle(5.0, Z), None, 0.01).is_err());
    assert!(motion::spans(&cycle(12.0, [1.0, 0.0, 0.0]), None, 0.01).is_err());
    // Tilted 3-4-5: the R plane 4 above the hole top is 5 along the axis, at (3, 0, 14).
    let s = motion::spans(&cycle(14.0, [0.6, 0.0, 0.8]), None, 0.01).unwrap();
    let r = s[1].to;
    assert!(near(r.x, 3.0, 1e-12) && near(r.y, 0.0, 1e-12) && near(r.z, 14.0, 1e-12), "{r:?}");
}

// ---- Stock removal ----

fn block() -> DexelStock {
    // 100 × 40 × 20 at 0.5: 200 × 80 columns, centres from 0.25.
    DexelStock::boxed([0.0, 0.0, 0.0], [100.0, 40.0, 20.0], 0.5).unwrap()
}

/// Columns the flutes cannot reach are passed over and cuts that miss a column leave it as it
/// is: the stock is the one cutting every column in full gives, column for column, and so is
/// every overlap read from it afterwards (the holder's included). A finishing raster over a
/// block already roughed lower in places, a second raster half a millimetre above the first (every
/// column out of reach), then a pose with the holder down in the material.
#[test]
fn passing_over_columns_out_of_reach_leaves_the_same_stock() {
    use crate::motion::Span;
    let mut ball = tool(ToolKind::BallEndMill, 6.0, 3.0, 12.0, 30.0, 6.0);
    ball.holder = Some(Holder {
        description: "h".into(),
        product_id: None,
        segments: vec![HolderSegment { height: 40.0, lower_diameter: 30.0, upper_diameter: 30.0 }],
    });
    let cutter = Cutter::from_tool(&ball).unwrap();
    let mut quick = block();
    // Roughed: a 30 wide pocket 8 deep in the middle, so columns there are out of reach of the
    // first raster's high passes.
    for y in [12.5, 17.5, 22.5, 27.5] {
        let span = Span {
            move_index: 0,
            from: Vec3::new(30.0, y, 12.0),
            to: Vec3::new(70.0, y, 12.0),
            axis_from: Vec3::Z,
            axis_to: Vec3::Z,
            rapid: false,
            feed: 1000.0,
        };
        quick.cut_span(&cutter, &span);
    }
    let mut plain = quick.clone();
    let mut spans = Vec::new();
    for pass in 0..2 {
        for k in 0..16 {
            let y = 2.0 + 2.4 * k as f64;
            let z = |x: f64| 14.0 + 3.0 * (0.11 * x + 0.3 * k as f64).sin() + 0.5 * pass as f64;
            for i in 0..20 {
                let (x0, x1) = (5.0 * i as f64, 5.0 * (i + 1) as f64);
                spans.push(Span {
                    move_index: spans.len(),
                    from: Vec3::new(x0, y, z(x0)),
                    to: Vec3::new(x1, y + 0.3, z(x1)),
                    axis_from: Vec3::Z,
                    axis_to: Vec3::Z,
                    rapid: false,
                    feed: 1000.0,
                });
            }
        }
    }
    let mut untouched = 0;
    for span in &spans {
        let a = quick.cut_span(&cutter, span);
        let b = plain.cut_span_plain(&cutter, span);
        assert_eq!(a.to_bits(), b.to_bits(), "{span:?}");
        untouched += usize::from(a == 0.0);
    }
    assert_eq!(quick, plain);
    assert!(untouched >= 320, "the second raster, above the first, takes nothing: {untouched} spans removed nothing");
    // The holder (above 30 mm stick-out) held down into the block: the same overlap from both.
    let holder = |k: ToolPart| k == ToolPart::Holder;
    for (x, y, z) in [(50.0, 20.0, -25.0), (10.0, 5.0, -25.0), (90.0, 35.0, -22.0)] {
        let (q, p) = (quick.overlap(&cutter, Vec3::new(x, y, z), Vec3::Z, holder), plain.overlap(&cutter, Vec3::new(x, y, z), Vec3::Z, holder));
        assert!(q.is_some(), "the holder is in the material at {x} {y} {z}");
        assert_eq!(q, p);
    }
}

#[test]
fn a_flat_slot_removes_its_box() {
    let mut s = block();
    let before = s.volume();
    assert!(near(before, 100.0 * 40.0 * 20.0, 1e-6));
    // A 10 mm slot 5 deep across the whole block: the columns with |y − 20| ≤ 5 are 20 rows
    // (y = 15.25 … 24.75), so the grid's slot is exactly 10 wide: 100 × 10 × 5.
    let r = simulate(&path(vec![rapid([-10.0, 20.0, 15.0]), line([110.0, 20.0, 15.0])]), &flat(10.0), &mut s, &SimOptions::default()).unwrap();
    assert!(near(r.removed_volume, 5000.0, 1e-6), "{}", r.removed_volume);
    assert!(near(before - s.volume(), 5000.0, 1e-6));
    assert!(r.events.is_empty(), "{:?}", r.events);
    // The floor is at 15 under the slot, the top untouched beside it.
    assert_eq!(s.column(100, 40), &[(0.0, 15.0)]);
    assert_eq!(s.column(100, 5), &[(0.0, 20.0)]);
}

#[test]
fn a_ball_slot_removes_a_half_cylinder() {
    let mut s = block();
    // A ball of radius 5 with its tip at 15 cuts a half cylinder of radius 5: π·25/2 × 100. Per
    // column the depth is exact; the grid's 0.5 rows sample the half disc, to well under 1%.
    let r = simulate(
        &path(vec![rapid([-10.0, 20.0, 15.0]), line([110.0, 20.0, 15.0])]),
        &tool(ToolKind::BallEndMill, 10.0, 5.0, 20.0, 30.0, 10.0),
        &mut s,
        &SimOptions::default(),
    )
    .unwrap();
    let exact = PI * 25.0 / 2.0 * 100.0;
    assert!((r.removed_volume - exact).abs() / exact < 0.01, "{} vs {exact}", r.removed_volume);
    // Under the path's centre line the floor is the tip.
    assert!(near(s.column(100, 39)[0].1, 15.0 + 5.0 - (25.0f64 - 0.0625).sqrt(), 1e-9));
}

#[test]
fn a_ramp_is_swept_exactly() {
    let mut s = block();
    // A flat 10 mm ramps from Z20 at x = −10 to Z10 at x = 110. The column at (50.25, 20.25) is
    // 0.25 off the path, so it is last under the tool when the centre is at
    // x = 50.25 + √(25 − 0.0625), where z = 20 − 10 · (x + 10) / 120.
    simulate(&path(vec![rapid([-10.0, 20.0, 20.0]), line([110.0, 20.0, 10.0])]), &flat(10.0), &mut s, &SimOptions::default()).unwrap();
    let floor = s.column(100, 40)[0].1;
    let x = 50.25 + (25.0f64 - 0.0625).sqrt();
    assert!(near(floor, 20.0 - 10.0 * (x + 10.0) / 120.0, 1e-9), "{floor}");
}

#[test]
fn a_horizontal_tool_cuts_its_cylinder_out_of_the_side() {
    let mut s = block();
    // A flat 10 mm lying along +X with its tip at x = 0, axis at y = 20, z = 15: it holds a
    // cylinder of radius 5 from x = 0 to 20, all inside the block: π·25·20.
    let removed = s.cut_pose(&Cutter::from_tool(&flat(10.0)).unwrap(), Vec3::new(0.0, 20.0, 15.0), Vec3::X);
    let exact = PI * 25.0 * 20.0;
    assert!((removed - exact).abs() / exact < 0.01, "{removed} vs {exact}");
}

#[test]
fn a_leaning_tool_cuts_and_meets_every_column_it_stands_in() {
    // Cuts and overlaps look only at the band under the leaning tool: the answer is still each
    // column's own line through the tool, whichever way it leans.
    let flutes = |k: ToolPart| k == ToolPart::Flutes;
    for t in [flat(10.0), tool(ToolKind::BallEndMill, 6.0, 3.0, 20.0, 30.0, 6.0)] {
        let c = Cutter::from_tool(&t).unwrap();
        for k in 0..48 {
            let turn = f64::from(k) * std::f64::consts::TAU / 24.0;
            let lean: f64 = if k % 2 == 0 { 0.9553 } else { 0.3 };
            let axis = Vec3::new(lean.sin() * turn.cos(), lean.sin() * turn.sin(), lean.cos());
            let tip = Vec3::new(50.0 + 0.37 * f64::from(k), 20.0 - 0.21 * f64::from(k), 14.0);
            let mut s = block();
            // Uneven material: an earlier upright cut.
            s.cut_pose(&c, Vec3::new(55.0, 18.0, 16.0), Vec3::Z);
            let (nx, ny) = s.dims();
            let before = s.clone();
            let deepest = s.overlap(&c, tip, axis, flutes);
            let removed = s.cut_pose(&c, tip, axis);
            let (mut most, mut taken) = (0.0f64, 0.0);
            for (i, j) in (0..ny).flat_map(|j| (0..nx).map(move |i| (i, j))) {
                let (x, y) = before.center(i, j);
                let mut cut = Vec::new();
                c.line_intervals(tip, axis, Vec3::new(x, y, 0.0), Vec3::Z, flutes, &mut cut);
                let held: f64 = before.column(i, j).iter().map(|(a, b)| b - a).sum();
                let left: f64 = s.column(i, j).iter().map(|(a, b)| b - a).sum();
                // Halfway up each piece left, no cut may reach.
                for &(a, b) in s.column(i, j) {
                    let mid = (a + b) / 2.0;
                    assert!(!cut.iter().any(|&(p, q)| p < mid && mid < q), "{k}: column {i}, {j} keeps {a}..{b} inside {cut:?}");
                }
                // The tool's pieces that meet (the ball and the side above it) are one length of
                // tool on the line.
                cut.sort_by(|a, b| a.0.total_cmp(&b.0));
                let mut whole: Vec<(f64, f64)> = Vec::new();
                for &(p, q) in &cut {
                    match whole.last_mut() {
                        Some(w) if p <= w.1 + 1e-6 => w.1 = w.1.max(q),
                        _ => whole.push((p, q)),
                    }
                }
                for &(p, q) in &whole {
                    for &(a, b) in before.column(i, j) {
                        most = most.max(q.min(b) - p.max(a));
                    }
                }
                taken += held - left;
            }
            assert!(near(deepest.unwrap_or(0.0), most, 1e-9), "{k}: {deepest:?} for {most}");
            // Each column stands for a 0.5 × 0.5 mm square.
            assert!(taken > 1.0 && near(removed, taken * 0.25, 1e-6 * taken), "{k}: {taken} {removed}");
        }
    }
}

#[test]
fn a_drill_cycle_removes_a_hole_with_a_cone_bottom() {
    let mut s = DexelStock::boxed([0.0, 0.0, 0.0], [40.0, 40.0, 20.0], 0.1).unwrap();
    // A 118° drill of radius 5 to 10 deep: a cylinder down to where the cone starts,
    // 10 − 5 / tan 59°, plus the cone, π·25·(10 − h) + π·25·h / 3.
    let drill = tool(ToolKind::Drill, 10.0, 0.0, 40.0, 50.0, 10.0);
    let p = path(vec![
        rapid([20.0, 20.0, 40.0]),
        mv(MoveKind::Cycle { cycle: DrillCycle::Peck { peck: 3.0 }, depth: 10.0, retract: 22.0 }, [20.0, 20.0, 20.0], 200.0),
    ]);
    let r = simulate(&p, &drill, &mut s, &SimOptions::default()).unwrap();
    let h = 5.0 / 59f64.to_radians().tan();
    let exact = PI * 25.0 * (10.0 - h) + PI * 25.0 * h / 3.0;
    assert!((r.removed_volume - exact).abs() / exact < 0.01, "{} vs {exact}", r.removed_volume);
    assert!(r.events.is_empty(), "{:?}", r.events);
}

#[test]
fn stock_that_cannot_be_modelled_is_refused() {
    assert!(DexelStock::boxed([0.0; 3], [1.0e6, 1.0e6, 1.0], 0.01).is_err());
    assert!(DexelStock::boxed([0.0; 3], [10.0, 10.0, 0.0], 0.5).is_err());
    assert!(DexelStock::boxed([0.0; 3], [10.0, 10.0, 10.0], f64::NAN).is_err());
    assert!(DexelStock::from_stock(&solidcraft_cam_model::Stock::Body { body: "b".into(), also: Vec::new(), tenon: None }, 0.5).is_err());
    // A cylinder of radius 10 at 0.1: the columns inside the circle make up π·100 within 1%.
    let c = DexelStock::cylinder([0.0, 0.0, 0.0], 10.0, 0.0, 1.0, 0.1).unwrap();
    assert!((c.volume() - PI * 100.0).abs() / (PI * 100.0) < 0.01, "{}", c.volume());
}

#[test]
fn a_tube_is_material_between_its_radii() {
    use solidcraft_cam_model::Stock;
    // Outer 10, inner 6, 2 mm long at 0.1: π·(100 - 36)·2 within 1%, nothing at the centre.
    let t = DexelStock::from_stock(&Stock::Tube { center: [5.0, -3.0, 0.0], outer_radius: 10.0, inner_radius: 6.0, z_min: -2.0, z_max: 0.0 }, 0.1)
        .unwrap();
    let want = PI * 64.0 * 2.0;
    assert!((t.volume() - want).abs() / want < 0.01, "{}", t.volume());
    let (nx, ny) = t.dims();
    let mid = (0..nx).flat_map(|i| (0..ny).map(move |j| (i, j))).min_by(|a, b| {
        let d = |(i, j): (usize, usize)| {
            let (x, y) = t.center(i, j);
            (x - 5.0).hypot(y + 3.0)
        };
        d(*a).total_cmp(&d(*b))
    });
    let (i, j) = mid.unwrap();
    assert!(t.column(i, j).is_empty());
    assert_eq!(t.top(), 0.0);
    // A cylinder keeps its centre column.
    let c = DexelStock::cylinder([0.0; 3], 1.0, 0.0, 1.0, 0.5).unwrap();
    assert!(c.volume() > 0.0);
    for (outer, inner) in [(10.0, 0.0), (10.0, 10.0), (6.0, 10.0), (10.0, f64::NAN)] {
        assert!(DexelStock::tube([0.0; 3], outer, inner, 0.0, 1.0, 0.5).is_err(), "{outer} {inner}");
    }
}

// ---- Collisions with the stock ----

#[test]
fn a_rapid_into_material_is_reported_at_its_move() {
    let mut s = block();
    let r = simulate(&path(vec![rapid([50.0, 20.0, 30.0]), rapid([50.0, 20.0, 10.0])]), &flat(10.0), &mut s, &SimOptions::default()).unwrap();
    let e = r.first(|k| matches!(k, EventKind::RapidIntoStock { part: ToolPart::Flutes })).unwrap();
    assert_eq!(e.move_index, 1);
    // The tip ends 10 into the 20-high block.
    assert!(near(e.depth, 10.0, 1e-9), "{}", e.depth);
    // A rapid stops nothing being cut.
    assert!(near(r.removed_volume, 0.0, 0.0));
}

#[test]
fn a_shank_wider_than_the_flutes_or_a_holder_in_material_collides() {
    // 6 mm flutes 10 long on a 10 mm shank, plunged 15 deep: the shank is 5 into the material.
    let mut s = block();
    let necked = tool(ToolKind::FlatEndMill, 6.0, 0.0, 10.0, 30.0, 10.0);
    let r = simulate(&path(vec![rapid([50.0, 20.0, 30.0]), line([50.0, 20.0, 5.0])]), &necked, &mut s, &SimOptions::default()).unwrap();
    let e = r.first(|k| matches!(k, EventKind::StockCollision { part: ToolPart::Shank })).unwrap();
    assert_eq!(e.move_index, 1);
    assert!(near(e.depth, 5.0, 1e-9), "{}", e.depth);
    // A holder 25 above the tip, plunged to −10 in a block 20 high: 5 of holder in material.
    let mut s = block();
    let mut held = tool(ToolKind::FlatEndMill, 10.0, 0.0, 25.0, 25.0, 10.0);
    held.holder = Some(Holder {
        description: "h".into(),
        product_id: None,
        segments: vec![HolderSegment { height: 40.0, lower_diameter: 30.0, upper_diameter: 30.0 }],
    });
    let r = simulate(&path(vec![rapid([50.0, 20.0, 40.0]), line([50.0, 20.0, -10.0])]), &held, &mut s, &SimOptions::default()).unwrap();
    let e = r.first(|k| matches!(k, EventKind::StockCollision { part: ToolPart::Holder })).unwrap();
    assert!(near(e.depth, 5.0, 1e-9), "{}", e.depth);
    assert!(r.first(|k| matches!(k, EventKind::StockCollision { part: ToolPart::Shank })).is_none());
}

/// George, 2026-12-24: with a machine picked its spindle went right into the stock, and nothing said
/// so. The spindle here is 80 mm round over a tool 30 long with a 40 mm holder on it: its face is 70
/// over the tip.
#[test]
fn the_machines_spindle_in_the_stock_collides_on_feeds_and_rapids_wherever_it_reaches() {
    let mut held = tool(ToolKind::FlatEndMill, 10.0, 0.0, 20.0, 30.0, 10.0);
    held.holder = Some(Holder {
        description: "h".into(),
        product_id: None,
        segments: vec![HolderSegment { height: 40.0, lower_diameter: 20.0, upper_diameter: 20.0 }],
    });
    let rings = [SpindleRing { from: 0.0, to: 50.0, radius: 40.0 }, SpindleRing { from: 50.0, to: 100.0, radius: 60.0 }];
    let shape = SpindleShape { rings: rings.to_vec(), boxes: Vec::new() };
    let straight = path(vec![]);
    let spindle = crate::head::Head::over(&held, &shape, &straight, &Toolpath { work_plane: Some(([0.0; 3], [1.0, 0.0, 0.0], Z)), ..path(vec![]) });
    let spindle = spindle.unwrap();
    assert!(near(spindle.round.length(), 170.0, 1e-12));
    let run = |moves: Vec<Move>, spindle: Option<&crate::head::Head>| {
        let options = SimOptions::default();
        let r =
            crate::sim::simulate_asked(&path(moves), &held, &mut block(), &options, crate::sim::Erosion::default(), None, None, spindle, &|| false);
        r.unwrap()
    };
    let hits = |r: &SimReport| {
        use {EventKind as K, ToolPart::Spindle};
        let of = |e: &&SimEvent| matches!(e.kind, K::RapidIntoStock { part: Spindle } | K::StockCollision { part: Spindle });
        r.events.iter().filter(of).copied().collect::<Vec<_>>()
    };
    // Beside the 100 x 40 x 20 block, 30 off its end, where neither tool nor holder reaches it:
    // the tip at -60 puts the spindle's face at 10, half way down the block, and 40 out it is over it.
    let beside = || vec![rapid([130.0, 20.0, 60.0]), line([130.0, 20.0, -60.0]), rapid([130.0, 20.0, 60.0]), rapid([130.0, 20.0, -55.0])];
    let r = run(beside(), Some(&spindle));
    let found = hits(&r);
    let feed = found.iter().find(|e| e.move_index == 1).unwrap();
    assert!(matches!(feed.kind, EventKind::StockCollision { .. }) && near(feed.depth, 10.0, 1e-9) && near(feed.at[2], -60.0, 1e-9), "{feed:?}");
    let fast = found.iter().find(|e| e.move_index == 3).unwrap();
    assert!(matches!(fast.kind, EventKind::RapidIntoStock { .. }) && near(fast.depth, 5.0, 1e-9), "{fast:?}");
    assert_eq!(r.events.len(), found.len(), "nothing else touches: {:?}", r.events);
    // Not asked for, nothing is said; and the stock is cut the same either way.
    let without = run(beside(), None);
    assert!(without.events.is_empty() && near(without.removed_volume, r.removed_volume, 0.0));
    // Past the block with its ends clear of it: found on the way.
    let past = vec![rapid([50.0, -200.0, -55.0]), rapid([50.0, 200.0, -55.0])];
    assert!(hits(&run(past, Some(&spindle))).iter().any(|e| e.move_index == 1 && near(e.depth, 5.0, 1e-9)));
    // On a tool with no holder where the spindle starts is a guess: said once, at its deepest,
    // however many moves meet it, so the list keeps its room for what is known.
    let bare = Tool { holder: None, ..held.clone() };
    let mut moves = beside();
    moves.extend((0..50).map(|k| rapid([130.0, 20.0, -56.0 - f64::from(k % 2)])));
    let list = |t: &Tool| {
        let options = SimOptions { max_events: 5, ..SimOptions::default() };
        crate::sim::simulate_asked(
            &path(moves.clone()),
            t,
            &mut block(),
            &options,
            crate::sim::Erosion::default(),
            None,
            None,
            Some(&spindle),
            &|| false,
        )
        .unwrap()
    };
    let (guessed, known) = (list(&bare), list(&held));
    assert!(matches!(hits(&guessed)[..], [e] if e.move_index == 1 && near(e.depth, 10.0, 1e-9)) && !guessed.truncated, "{:?}", guessed.events);
    assert!(hits(&known).len() == 5 && known.unlisted.all > 40, "{:?}", known.unlisted);
    // Its face just over the top, and beside the block further off than it is wide: clear.
    let over = vec![rapid([130.0, 20.0, 60.0]), line([130.0, 20.0, -49.9])];
    assert!(hits(&run(over, Some(&spindle))).is_empty());
    let away = vec![rapid([141.0, 20.0, 60.0]), line([141.0, 20.0, -65.0])];
    assert!(hits(&run(away, Some(&spindle))).is_empty());
    // A size that is no length is refused, never read as clear.
    assert!(Cutter::spindle_over(&held, &[SpindleRing { from: 0.0, to: f64::NAN, radius: 40.0 }]).is_err());
}

/// A machine's head is a box, with more behind the spindle than in front of it (sizes made up): it is
/// checked as it stands over the part, in a setup turned a quarter round or turned over too, and on
/// a tilted plane only as the round that fits inside.
#[test]
fn a_square_head_is_checked_as_it_stands_over_the_part() {
    let mut held = tool(ToolKind::FlatEndMill, 10.0, 0.0, 20.0, 30.0, 10.0);
    held.holder =
        Some(Holder { description: "h".into(), product_id: None, segments: vec![HolderSegment { height: 10.0, lower_diameter: 20.0, upper_diameter: 20.0 }] });
    // From 10 over the spindle's face: 25 to the front, 30 to the left, 35 to the right, 90 to the back.
    let head = SpindleBox { from: 10.0, to: 200.0, min: [-30.0, -25.0], max: [35.0, 90.0] };
    let shape = SpindleShape { rings: vec![SpindleRing { from: 0.0, to: 10.0, radius: 12.0 }], boxes: vec![head] };
    assert_eq!(shape.round()[1], SpindleRing { from: 10.0, to: 200.0, radius: 25.0 });
    assert!(near(shape.around()[1].radius, (35.0_f64 * 35.0 + 90.0 * 90.0).sqrt(), 1e-9));
    // The block is 100 x 40 x 20; the head's underside is 50 over the tip.
    let stock = || SetupStockKind::Box { min: [0.0; 3], max: [100.0, 40.0, 20.0], tenon: None };
    let depth = |su: &Setup, at: [f64; 2], tip: f64, plane: Option<([f64; 3], [f64; 3], [f64; 3])>| {
        let t = Toolpath { work_plane: plane, ..path(vec![rapid([at[0], at[1], 300.0]), line([at[0], at[1], tip])]) };
        let first = setup("op1", [0.0; 3], [1.0, 0.0, 0.0], Z, stock());
        let mut runs = vec![SetupRun { setup: su, operations: vec![OperationRun { toolpath: &t, tool: &held }] }];
        if su.id == "op2" {
            runs.insert(0, SetupRun { setup: &first, operations: Vec::new() });
        }
        let options = ProcessOptions { cell: Some(0.5), spindles: [(su.id.clone(), shape.clone())].into(), ..ProcessOptions::default() };
        let done = process::run(&runs, &[], &options, &|| false).unwrap();
        let report = done.setups.last().unwrap().operations[0].report.clone().unwrap();
        let mut depths = report.events.iter().filter(|e| matches!(e.kind, EventKind::StockCollision { part: ToolPart::Spindle })).map(|e| e.depth);
        let deepest = depths.next();
        assert!(depths.next().is_none(), "one line for the move");
        deepest
    };
    let su = setup("op1", [0.0; 3], [1.0, 0.0, 0.0], Z, stock());
    let met = |d: Option<f64>| d.is_some_and(|d| near(d, 5.0, 1e-9));
    // The tip at -35 puts its underside at Z 15. In front of the block it hangs over it with its back.
    assert!(met(depth(&su, [50.0, -88.0], -35.0, None)) && depth(&su, [50.0, -92.0], -35.0, None).is_none());
    assert!(met(depth(&su, [50.0, 63.0], -35.0, None)) && depth(&su, [50.0, 67.0], -35.0, None).is_none());
    assert!(met(depth(&su, [-33.0, 20.0], -35.0, None)) && depth(&su, [-37.0, 20.0], -35.0, None).is_none());
    assert!(met(depth(&su, [128.0, 20.0], -35.0, None)) && depth(&su, [132.0, 20.0], -35.0, None).is_none());
    // Its corner reaches past the round that fits inside.
    assert!(met(depth(&su, [-33.0, 63.0], -35.0, None)));
    assert!(depth(&su, [50.0, -88.0], -29.9, None).is_none(), "its underside just over the top");
    // The part a quarter round on the table: the machine's X along the block's Y, its back towards -X.
    let after = |x: [f64; 3], z: [f64; 3]| setup("op2", [0.0; 3], x, z, SetupStockKind::FromSetup { setup: "op1".into(), cuts: vec![], tenon: None });
    let turned = after([0.0, 1.0, 0.0], Z);
    let (over, clear) = (depth(&turned, [20.0, -188.0], -35.0, None), depth(&turned, [20.0, -192.0], -35.0, None));
    assert!(met(over) && clear.is_none(), "{over:?} {clear:?}");
    assert!(met(depth(&turned, [68.0, -50.0], -35.0, None)) && depth(&turned, [72.0, -50.0], -35.0, None).is_none());
    // Turned over: the block's underside is its top now, at Z 0, and it stands from Y -40 to 0.
    let over_it = after([1.0, 0.0, 0.0], [0.0, 0.0, -1.0]);
    assert!(met(depth(&over_it, [50.0, -128.0], -55.0, None)) && depth(&over_it, [50.0, -132.0], -55.0, None).is_none());
    assert!(met(depth(&over_it, [50.0, 23.0], -55.0, None)) && depth(&over_it, [50.0, 27.0], -55.0, None).is_none());
    // On a tilted plane only the round inside is certain.
    let tilted = Some(([0.0; 3], [0.0, 1.0, 0.0], Z));
    assert!(depth(&su, [20.0, -188.0], -35.0, tilted).is_none());
}

/// What the spindle runs into stays in the stock every later check reads: gone, the first hit would
/// hide all after it (Verify Vera, 2026-12-24).
#[test]
fn a_spindle_hit_changes_no_stock_an_operation_or_a_setup_hands_on() {
    let block = setup("op1", [0.0; 3], [1.0, 0.0, 0.0], Z, SetupStockKind::Box { min: [0.0; 3], max: [100.0, 40.0, 20.0], tenon: None });
    let next = setup("op2", [0.0; 3], [1.0, 0.0, 0.0], Z, SetupStockKind::FromSetup { setup: "op1".into(), cuts: vec![], tenon: None });
    let cutting = tool(ToolKind::FlatEndMill, 10.0, 0.0, 30.0, 30.0, 10.0);
    let along = |y: f64| path(vec![rapid([-60.0, y, 60.0]), rapid([-60.0, y, -20.0]), line([160.0, y, -20.0]), rapid([160.0, y, 60.0])]);
    let (a, b, c) = (along(0.0), along(40.0), along(0.0));
    let one = |toolpath| OperationRun { toolpath, tool: &cutting };
    let runs = [SetupRun { setup: &block, operations: vec![one(&a), one(&b)] }, SetupRun { setup: &next, operations: vec![one(&c)] }];
    let done = |spindle: bool| {
        let shape = SpindleShape { rings: vec![SpindleRing { from: 0.0, to: 100.0, radius: 20.0 }], boxes: Vec::new() };
        let spindles = if spindle { [("op1".to_string(), shape.clone()), ("op2".to_string(), shape)].into() } else { Default::default() };
        process::run(&runs, &[], &ProcessOptions { cell: Some(0.5), spindles, ..ProcessOptions::default() }, &|| false).unwrap()
    };
    let (clear, hit) = (done(false), done(true));
    for (was, is) in clear.setups.iter().zip(&hit.setups) {
        assert_eq!(was.start.dexels, is.start.dexels);
        for (was, is) in was.operations.iter().zip(&is.operations) {
            assert_eq!(was.after.dexels, is.after.dexels);
            let of_spindle = |e: &SimEvent| matches!(e.kind, EventKind::StockCollision { part: ToolPart::Spindle });
            assert!(is.report.as_ref().unwrap().events.iter().any(of_spindle), "every pass over the block is said, not the first alone");
            assert!(!was.report.as_ref().unwrap().events.iter().any(of_spindle));
        }
    }
    assert_eq!(hit.setups.len(), 2);
    // Where the spindle's face stays over the top there is nothing to ask of it.
    let low = |z: f64| {
        let t = path(vec![rapid([-60.0, 0.0, 60.0]), rapid([-60.0, 0.0, z])]);
        let low = {
            let start = &hit.setups[0].start;
            spindle_comes_below((&start.frame, start.dexels.bounds()), &block.wcs, &t, &cutting, &SimOptions::default()).unwrap()
        };
        assert!(low.square);
        low.below
    };
    assert!(low(-20.0) && !low(-9.9));
}

#[test]
fn a_spindle_beside_a_tool_in_from_the_side_is_only_low_where_it_comes_past_the_stock_s_side() {
    // The tool lies along X, 40 long with its 10 high holder, into a block that ends at x = 0: the
    // spindle's face is 40 out from the tip. Its rim is far below the block's top all the while.
    let mut cutting = tool(ToolKind::FlatEndMill, 6.0, 0.0, 20.0, 30.0, 6.0);
    let segments = vec![HolderSegment { height: 10.0, lower_diameter: 20.0, upper_diameter: 20.0 }];
    cutting.holder = Some(Holder { description: "h".into(), product_id: None, segments });
    let length = Cutter::from_tool(&cutting).unwrap().length();
    let block = (Vec3::new(-50.0, -20.0, -20.0), Vec3::new(0.0, 20.0, 0.0));
    let shape = SpindleShape { rings: vec![SpindleRing { from: 0.0, to: 50.0, radius: 30.0 }], boxes: Vec::new() };
    let into = |deep: f64| {
        let m = |x: f64| Move {
            role: solidcraft_cam_model::MoveRole::Auto,
            kind: MoveKind::Linear,
            to: [x, 0.0, -10.0],
            axis: [1.0, 0.0, 0.0],
            feed: 500.0,
        };
        let t = path(vec![m(60.0), m(-deep)]);
        let head = crate::head::Head::over(&cutting, &shape, &t, &t).unwrap();
        let (spans, _) = crate::motion::spans_through(&t, None, 0.01).unwrap();
        let low = spans.iter().any(|s| head.reaches(s, block));
        // And the check itself agrees: nothing is found where it says nothing can be.
        let mut stock = DexelStock::boxed([block.0.x, block.0.y, block.0.z], [block.1.x, block.1.y, block.1.z], 0.5).unwrap();
        let r = crate::sim::simulate_asked(
            &t,
            &cutting,
            &mut stock,
            &SimOptions::default(),
            crate::sim::Erosion::default(),
            None,
            None,
            Some(&head),
            &|| false,
        );
        let hit = r.unwrap().events.iter().any(|e| matches!(e.kind, EventKind::StockCollision { part: ToolPart::Spindle }));
        assert!(low || !hit);
        // Against a fixture there: a hair out of it is still asked, 2 mm out is not.
        let to = |b| crate::spindle_comes_down_to(b, &t, &cutting, &shape.rings, &PartCheckOptions::default()).unwrap();
        assert!(to(block) || !hit);
        assert_eq!(to((block.0, block.1 - Vec3::X * 2.0)), low);
        // One with no end across the tool (a half space), or toward it, is asked wherever it is.
        let end = f64::INFINITY;
        assert!(to((Vec3::new(-50.0, -end, -20.0), Vec3::new(-50.0, end, 0.0))));
        assert!(to((block.0, Vec3::new(end, 20.0, 0.0))));
        (low, hit)
    };
    assert_eq!((into(length - 1.0), into(length + 2.0)), ((false, false), (true, true)));
}

// ---- The part and fixtures ----

fn rect(x0: f64, y0: f64, x1: f64, y1: f64) -> Loop2 {
    let p = [Vec2::new(x0, y0), Vec2::new(x1, y0), Vec2::new(x1, y1), Vec2::new(x0, y1)];
    Loop2 { segs: (0..4).map(|i| Seg2::Line { a: p[i], b: p[(i + 1) % 4] }).collect() }
}

fn part_block() -> Prism {
    Prism::new(&Region2 { outer: rect(0.0, 0.0, 50.0, 30.0), holes: vec![] }, 0.0, 20.0).unwrap()
}

#[test]
fn a_prism_measures_lines_arcs_and_holes_exactly() {
    let boss = Prism::new(&Region2 { outer: Loop2::circle(Vec2::new(0.0, 0.0), 10.0), holes: vec![] }, 0.0, 5.0).unwrap();
    assert!(near(boss.signed_distance(Vec3::new(0.0, 0.0, 2.5)).unwrap(), -2.5, 1e-12));
    assert!(near(boss.signed_distance(Vec3::new(15.0, 0.0, 2.5)).unwrap(), 5.0, 1e-12));
    assert!(near(boss.signed_distance(Vec3::new(0.0, 9.0, 4.0)).unwrap(), -1.0, 1e-12));
    // A plate with a round hole of radius 5: the hole's centre is 5 outside the material.
    let plate =
        Prism::new(&Region2 { outer: rect(-20.0, -20.0, 20.0, 20.0), holes: vec![Loop2::circle(Vec2::new(0.0, 0.0), 5.0)] }, 0.0, 10.0).unwrap();
    assert!(near(plate.signed_distance(Vec3::new(0.0, 0.0, 5.0)).unwrap(), 5.0, 1e-12));
    assert!(near(plate.signed_distance(Vec3::new(8.0, 0.0, 5.0)).unwrap(), -3.0, 1e-12));
    // Above a corner: √(3² + 4²) off the box's edge.
    assert!(near(plate.signed_distance(Vec3::new(23.0, 0.0, 14.0)).unwrap(), 5.0, 1e-12));
    let cubic = Region2 {
        outer: Loop2 {
            segs: vec![Seg2::Cubic { p0: Vec2::new(0.0, 0.0), p1: Vec2::new(1.0, 1.0), p2: Vec2::new(2.0, 1.0), p3: Vec2::new(0.0, 0.0) }],
        },
        holes: vec![],
    };
    assert!(Prism::new(&cubic, 0.0, 1.0).is_err());
}

fn wall_pass(y: f64) -> Toolpath {
    // A flat 10 mm along the block's y = 0 wall at Z10, from x = −10 to 60.
    path(vec![rapid([-10.0, y, 30.0]), rapid([-10.0, y, 10.0]), line([60.0, y, 10.0]), rapid([60.0, y, 30.0])])
}

#[test]
fn a_finish_pass_on_the_wall_is_clear_and_reaches_it() {
    let opts = PartCheckOptions::default();
    // The tool's centre 5 from the wall: the flutes touch it.
    let r = check_part(&wall_pass(-5.0), &flat(10.0), Some(&part_block()), None, &opts).unwrap();
    assert!(r.events.is_empty(), "{:?}", r.events);
    let c = r.min_clearance[2].unwrap();
    assert!((0.0..=opts.resolution).contains(&c), "{c}");
    // 0.3 away from the wall.
    let r = check_part(&wall_pass(-5.3), &flat(10.0), Some(&part_block()), None, &opts).unwrap();
    let c = r.min_clearance[2].unwrap();
    assert!((0.3 - 1e-9..=0.3 + opts.resolution).contains(&c), "{c}");
}

/// Asked only how near it comes, a face mill along the top of a long block is not searched all over
/// at every pose, and the answer is the same to the resolution: on the top, over it, beside a wall
/// and into the part.
#[test]
fn how_near_one_long_move_comes_is_found_without_searching_every_pose() {
    // As the facets answer: never how near a flat of the tool is.
    struct Plain(SaysMisses);
    impl Obstacle for Plain {
        fn signed_distance(&self, p: Vec3) -> Result<f64, ObstacleError> {
            self.0.signed_distance(p)
        }
        fn bounds(&self) -> (Vec3, Vec3) {
            self.0.bounds()
        }
        fn box_bounds(&self, min: Vec3, max: Vec3) -> Option<Result<(f64, f64), ObstacleError>> {
            self.0.box_bounds(min, max)
        }
        fn misses_cylinder(&self, base: Vec3, axis: Vec3, h0: f64, h1: f64, radius: f64) -> Option<Result<bool, ObstacleError>> {
            self.0.misses_cylinder(base, axis, h0, h1, radius)
        }
    }
    let block = Plain(SaysMisses(BoxSolid { min: Vec3::ZERO, max: Vec3::new(300.0, 90.0, 40.0) }));
    let mill = tool(ToolKind::FaceMill, 76.0, 0.8, 12.0, 60.0, 25.0);
    let whole = PartCheckOptions { clearance_limit: 5.0, ..PartCheckOptions::default() };
    let least = PartCheckOptions { least_alone: true, ..whole.clone() };
    for (y, z, near, quicker) in [(45.0, 40.0, 0.0, 400), (45.0, 41.0, 1.0, 400), (-39.0, 30.0, 1.0, 20), (45.0, 39.5, -0.5, 40), (45.0, 47.0, 5.0, 1)] {
        let t = path(vec![rapid([-50.0, y, z]), line([350.0, y, z])]);
        let run = |options: &PartCheckOptions| check_part(&t, &mill, Some(&block), None, options).unwrap();
        let (all, quick) = (run(&whole), run(&least));
        let (a, q) = (all.min_clearance[1].unwrap(), quick.min_clearance[1].unwrap());
        println!("{y} {z}: {a} {q}, cells {} {}", all.cells_searched, quick.cells_searched);
        assert!((q - near).abs() <= whole.resolution && (a - near).abs() <= whole.resolution, "{y} {z}: {a} {q}");
        assert_eq!(all.events.len(), quick.events.len(), "{y} {z}");
        assert!(quick.cells_searched * quicker <= all.cells_searched, "{y} {z}: {} {}", quick.cells_searched, all.cells_searched);
    }
}

#[test]
fn a_cancelled_part_check_stops_and_says_it_was_not_finished() {
    let opts = PartCheckOptions::default();
    let tp = wall_pass(-4.9);
    let full = check_part(&tp, &flat(10.0), Some(&part_block()), None, &opts).unwrap();
    assert!(!full.cancelled && full.first_gouge().is_some());
    // A cancel that never fires changes nothing.
    let same = check_part_cancellable(&tp, &flat(10.0), Some(&part_block()), None, &opts, &|| false).unwrap();
    assert_eq!(same, full);
    // Stopped before the first pose: nothing checked, and it says so rather than reading clear.
    let none = check_part_cancellable(&tp, &flat(10.0), Some(&part_block()), None, &opts, &|| true).unwrap();
    assert!(none.cancelled && none.events.is_empty() && none.cells_searched == 0);
    assert!(none.min_clearance.iter().all(Option::is_none));
    // Stopped on its second ask: within the operation, after CANCEL_EVERY_POSES poses.
    let asked = std::cell::Cell::new(0);
    let part_way = check_part_cancellable(&tp, &flat(10.0), Some(&part_block()), None, &opts, &|| {
        asked.set(asked.get() + 1);
        asked.get() >= 2
    })
    .unwrap();
    assert_eq!(asked.get(), 2);
    assert!(part_way.cancelled && part_way.cells_searched < full.cells_searched, "{} vs {}", part_way.cells_searched, full.cells_searched);
}

#[test]
fn a_part_check_hears_a_stop_inside_one_pose() {
    // A fine resolution along a wall makes each pose's search open thousands of cells; the stop
    // asked for during the first pose ends the check within a few batches of it.
    let opts = PartCheckOptions { resolution: 0.002, ..PartCheckOptions::default() };
    let tp = wall_pass(-5.0);
    let full = check_part(&tp, &flat(10.0), Some(&part_block()), None, &opts).unwrap();
    let asked = std::cell::Cell::new(0);
    let stopped = check_part_cancellable(&tp, &flat(10.0), Some(&part_block()), None, &opts, &|| {
        asked.set(asked.get() + 1);
        asked.get() >= 2
    })
    .unwrap();
    assert_eq!(asked.get(), 2, "the second ask is inside the first pose's search");
    assert!(stopped.cancelled && stopped.events.is_empty());
    // At most the batches before the ask, each a batch of cells with up to two probes apiece.
    assert!(stopped.cells_searched <= 8 * 32 * 3 + 8, "{} cells", stopped.cells_searched);
    assert!(full.cells_searched > 20 * stopped.cells_searched, "{} vs {}", full.cells_searched, stopped.cells_searched);
}

#[test]
fn a_stop_reaches_every_core_while_their_pieces_run() {
    // Every piece is out on a worker when the stop is asked (the calling thread only keeps
    // watch), and each piece is one long pose search: the stop still ends them all at once.
    use solidcraft_cam_par::with_threads;
    let opts = PartCheckOptions { resolution: 0.002, ..PartCheckOptions::default() };
    // Ten passes along the wall, so the whole check is far more work than any delay between
    // the stop and the pieces seeing it (one pass alone failed now and then under load, Vera
    // 2026-12-10: 9 486 cells searched after the stop against 84 194 for the whole check).
    let mut moves = vec![rapid([-10.0, -5.0, 30.0]), rapid([-10.0, -5.0, 10.0])];
    for _ in 0..5 {
        moves.push(line([60.0, -5.0, 10.0]));
        moves.push(line([-10.0, -5.0, 10.0]));
    }
    moves.push(rapid([-10.0, -5.0, 30.0]));
    let tp = path(moves);
    let full = check_part(&tp, &flat(10.0), Some(&part_block()), None, &opts).unwrap();
    let asked = std::sync::atomic::AtomicUsize::new(0);
    let stopped = with_threads(4, || {
        crate::sim::check_part_in_pieces(
            &tp,
            &flat(10.0),
            crate::sim::PartSeen { part: Some(&part_block()), to_flutes: None },
            None,
            &opts,
            &|| asked.fetch_add(1, std::sync::atomic::Ordering::Relaxed) >= 1,
            1,
        )
    })
    .unwrap();
    assert!(stopped.cancelled, "{stopped:?}");
    assert!(full.cells_searched > 10 * stopped.cells_searched, "{} vs {}", full.cells_searched, stopped.cells_searched);
}

/// The part check's pieces hold every pose of every move once, in path order, ends included,
/// cut inside long moves, and none longer than asked: a long trace and many short moves.
#[test]
fn the_part_checks_pieces_hold_every_pose_once_in_order() {
    let mut moves = vec![rapid([-10.0, -5.0, 30.0]), rapid([-10.0, -5.0, 10.0]), line([300.0, -5.0, 10.0])];
    moves.extend((0..300).map(|i| line([300.0 - 0.7 * i as f64, -5.0 + (i % 2) as f64, 10.0])));
    moves.push(rapid([0.0, 0.0, 30.0]));
    let tp = path(moves);
    let plan = crate::sim::PartPlan::new(&tp, &flat(10.0), &PartCheckOptions::default()).unwrap();
    let all: Vec<(usize, usize)> = plan.spans.iter().enumerate().flat_map(|(k, (_, n))| (0..=*n).map(move |i| (k, i))).collect();
    assert!(plan.spans.iter().any(|(_, n)| *n > 100), "a long move to cut inside");
    for per_piece in [1, 3, 7, 40, 256, 100_000] {
        let pieces = plan.pieces(per_piece);
        assert!(pieces.len() >= 64.min(all.len() / 16), "{per_piece}: {} pieces", pieces.len());
        let mut walked = Vec::new();
        for piece in &pieces {
            let poses: usize = piece.iter().map(|&(_, a, b)| b + 1 - a).sum();
            assert!(poses <= per_piece.max(1), "{per_piece}: a piece of {poses}");
            walked.extend(piece.iter().flat_map(|&(k, a, b)| (a..=b).map(move |i| (k, i))));
        }
        assert_eq!(walked, all, "{per_piece}");
    }
}

#[test]
fn a_pass_into_the_wall_gouges_by_how_far_it_goes_in() {
    let opts = PartCheckOptions::default();
    let r = check_part(&wall_pass(-4.9), &flat(10.0), Some(&part_block()), None, &opts).unwrap();
    let e = r.first_gouge().unwrap();
    assert_eq!(e.move_index, 2);
    assert!((0.1 - opts.resolution..=0.1).contains(&e.depth), "{}", e.depth);
    // With 0.2 to leave, a pass 5 from the wall is 0.2 too close, and one 5.2 away is right.
    let leave = PartCheckOptions { radial_stock_to_leave: 0.2, ..PartCheckOptions::default() };
    let r = check_part(&wall_pass(-5.0), &flat(10.0), Some(&part_block()), None, &leave).unwrap();
    assert!((0.2 - leave.resolution..=0.2 + 1e-9).contains(&r.first_gouge().unwrap().depth));
    let r = check_part(&wall_pass(-5.2), &flat(10.0), Some(&part_block()), None, &leave).unwrap();
    assert!(r.events.is_empty(), "{:?}", r.events);
    assert!((0.0..=leave.resolution).contains(&r.min_clearance[2].unwrap()));
}

/// A solid that counts how it is asked: one call per batch when `batched`, else one per point.
struct Counting<'a> {
    inner: &'a dyn Obstacle,
    batched: bool,
    calls: std::cell::Cell<usize>,
    points: std::cell::Cell<usize>,
}

impl Obstacle for Counting<'_> {
    fn signed_distance(&self, p: Vec3) -> Result<f64, ObstacleError> {
        self.calls.set(self.calls.get() + 1);
        self.points.set(self.points.get() + 1);
        self.inner.signed_distance(p)
    }
    fn signed_distances(&self, points: &[Vec3]) -> Result<Vec<f64>, ObstacleError> {
        if !self.batched {
            return points.iter().map(|&p| self.signed_distance(p)).collect();
        }
        self.calls.set(self.calls.get() + 1);
        self.points.set(self.points.get() + points.len());
        self.inner.signed_distances(points)
    }
    fn bounds(&self) -> (Vec3, Vec3) {
        self.inner.bounds()
    }
}

/// The search asks a solid for many points at once (a kernel-backed part classifies a batch
/// with one copy of the body), and finds exactly what it finds asking one point at a time.
#[test]
fn the_gouge_search_asks_the_solid_in_batches_and_finds_the_same() {
    let block = part_block();
    let run = |batched: bool| {
        let solid = Counting { inner: &block, batched, calls: 0.into(), points: 0.into() };
        let r = check_part(&wall_pass(-4.9), &flat(10.0), Some(&solid), None, &PartCheckOptions::default()).unwrap();
        (r.events, r.min_clearance, solid.calls.get(), solid.points.get())
    };
    let (one_events, one_clear, one_calls, _) = run(false);
    let (events, clear, calls, points) = run(true);
    assert_eq!(events, one_events);
    assert_eq!(clear, one_clear);
    assert!(calls * 4 < points, "{calls} calls for {points} points");
    assert!(calls * 4 < one_calls, "{calls} batched calls against {one_calls} one at a time");
}

/// The shop finishes with negative stock to leave. The flat bottom of the tool, at mid-depth beside
/// the wall it finishes, must shrink with the side: a pass 4.5 from the wall with −0.5 to leave is
/// exactly on size (no hit), and one 4.4 away is 0.1 in.
#[test]
fn negative_stock_to_leave_shrinks_the_flat_bottom_with_the_side() {
    let leave = PartCheckOptions { radial_stock_to_leave: -0.5, ..PartCheckOptions::default() };
    let r = check_part(&wall_pass(-4.5), &flat(10.0), Some(&part_block()), None, &leave).unwrap();
    assert!(r.events.is_empty(), "{:?}", r.events);
    let r = check_part(&wall_pass(-4.4), &flat(10.0), Some(&part_block()), None, &leave).unwrap();
    let depth = r.first_gouge().unwrap().depth;
    assert!((0.1 - leave.resolution..=0.1).contains(&depth), "{depth}");
}

/// Built to trip a grown tool with an open corner: with 0.5 to leave both ways, the flat bottom
/// moves down 0.5 and out to 5.5, the side out to 5.5 from the tip up. A thin ledge at y 0.3..5,
/// z 9.55..9.9 (the tip at z 10, its edge at y 0) sits only in the band that closes that corner, so
/// only that band finds it: its point at y 0.5, z 9.725 is 0.2 past the ledge's face and 0.175
/// inside its top and bottom.
#[test]
fn the_corner_of_a_grown_flat_end_mill_is_closed() {
    let ledge = Prism::new(&Region2 { outer: rect(-20.0, 0.3, 80.0, 5.0), holes: vec![] }, 9.55, 9.9).unwrap();
    let r = check_part(&wall_pass(-5.0), &flat(10.0), Some(&ledge), None, &PartCheckOptions::default()).unwrap();
    assert!(r.first_gouge().is_none(), "{:?}", r.events);
    let leave = PartCheckOptions { radial_stock_to_leave: 0.5, axial_stock_to_leave: 0.5, ..PartCheckOptions::default() };
    let r = check_part(&wall_pass(-5.0), &flat(10.0), Some(&ledge), None, &leave).unwrap();
    let depth = r.first_gouge().map(|e| e.depth).unwrap_or(0.0);
    assert!((0.175 - leave.resolution..=0.175 + 1e-9).contains(&depth), "{depth} {:?}", r.events);
}

#[test]
fn a_rapid_through_the_part_and_a_tool_in_a_fixture_collide() {
    // Rapid across the block at Z10.
    let p = path(vec![rapid([-10.0, 15.0, 10.0]), rapid([60.0, 15.0, 10.0])]);
    let r = check_part(&p, &flat(10.0), Some(&part_block()), None, &PartCheckOptions::default()).unwrap();
    assert!(r.events.iter().any(|e| e.kind == EventKind::PartCollision { part: ToolPart::Flutes }));
    assert!(r.first_gouge().is_none());
    // A vise jaw beside the wall at y < −12, x 0..50, z 0..40; the shank of a 10 mm at y = −5
    // is 2 short of it, a 20 mm tool's 3 into it.
    let jaw = BoxSolid { min: Vec3::new(0.0, -40.0, 0.0), max: Vec3::new(50.0, -12.0, 40.0) };
    let r = check_part(&wall_pass(-5.0), &flat(10.0), None, Some(&jaw), &PartCheckOptions::default()).unwrap();
    assert!(r.events.is_empty(), "{:?}", r.events);
    let fat = tool(ToolKind::FlatEndMill, 10.0, 0.0, 20.0, 30.0, 20.0);
    let r = check_part(&wall_pass(-5.0), &fat, None, Some(&jaw), &PartCheckOptions::default()).unwrap();
    let e = r.events.iter().find(|e| e.kind == EventKind::FixtureCollision { part: ToolPart::Shank }).unwrap();
    assert!((3.0 - 0.05..=3.0).contains(&e.depth), "{}", e.depth);
}

/// Only the deepest place of a move is searched for, after a look at the whole tool there and at the
/// other poses: wherever along the move that is, and also where the tool is in past its middle.
#[test]
fn a_tool_running_deeper_into_a_jaw_is_told_as_deep_as_it_gets() {
    let jaw = BoxSolid { min: Vec3::new(0.0, -40.0, 0.0), max: Vec3::new(50.0, -12.0, 40.0) };
    let opts = PartCheckOptions::default();
    for (kind, corner) in [(ToolKind::FlatEndMill, 0.0), (ToolKind::BullNoseEndMill, 1.0), (ToolKind::BallEndMill, 5.0)] {
        let mill = tool(kind, 10.0, corner, 50.0, 60.0, 10.0);
        for [from, to] in [[0.1, 0.4], [0.4, 0.1], [-1.0, 2.0], [2.0, -1.0], [3.0, 7.0], [7.0, 3.0], [6.0, 6.0]] {
            let y = |deep: f64| -12.0 + 5.0 - deep;
            let p = path(vec![rapid([-20.0, y(-2.0), 15.0]), line([10.0, y(from), 15.0]), line([40.0, y(to), 15.0])]);
            let r = check_part(&p, &mill, None, Some(&jaw), &opts).unwrap();
            let last = r.events.iter().find(|e| e.move_index == 2).unwrap_or_else(|| panic!("{kind:?} {from} to {to}: {:?}", r.events));
            let truly = from.max(to);
            assert!((truly - 0.05..=truly + 1e-9).contains(&last.depth), "{kind:?} {from} to {to}: {last:?}");
            assert!(r.left_out.is_empty(), "{:?}", r.left_out);
        }
    }
}

#[test]
fn a_ball_on_a_tilted_axis_measures_its_clearance() {
    // A ball of radius 5 whose centre sits 7 above a table at z = 0: tilted or not, 2 clear.
    let ball = tool(ToolKind::BallEndMill, 10.0, 5.0, 20.0, 30.0, 10.0);
    let a = [0.6, 0.0, 0.8];
    let tip = [0.0 - 5.0 * a[0], 0.0, 7.0 - 5.0 * a[2]];
    let mut m = line([tip[0] + 10.0, tip[1], tip[2]]);
    m.axis = a;
    let mut start = rapid(tip);
    start.axis = a;
    let table = HalfSpace { origin: Vec3::ZERO, normal: Vec3::Z, extent: (Vec3::new(-100.0, -100.0, -10.0), Vec3::new(100.0, 100.0, 0.0)) };
    let r = check_part(&path(vec![start, m]), &ball, Some(&table), None, &PartCheckOptions::default()).unwrap();
    let c = r.min_clearance[1].unwrap();
    assert!((2.0..=2.05).contains(&c), "{c}");
}

// ---- Travel ----

fn three_axis_machine() -> Machine {
    let lin = |address, direction: [f64; 3], min, max| Axis {
        address,
        kind: AxisKind::Linear,
        direction,
        pivot: [0.0; 3],
        limits: RotaryLimits { min: Some(min), max: Some(max) },
        model: None,
        near_limit: None,
    };
    Machine {
        id: "m".into(),
        name: "test mill".into(),
        post: "haas-ngc".into(),
        head_axes: vec![lin('X', [1.0, 0.0, 0.0], -760.0, 0.0), lin('Y', [0.0, 1.0, 0.0], -400.0, 0.0), lin('Z', [0.0, 0.0, 1.0], -500.0, 0.0)],
        table_axes: vec![],
        max_spindle_rpm: 12000.0,
        max_feed: 16000.0,
        rapid_feed: 25000.0,
        tool_change_position: None,
        tcpc: false,
        dynamic_work_offset: false,
        models: vec![],
        rapid: Default::default(),
        spindle_gauge: [0.0; 3],
        pivot_measured: false,
        post_defaults: solidcraft_cam_model::PostOptions::default(),
        home_centre: None,
        proshop_resources: Vec::new(),
        tool_library: None,
        tool_setter: None,
        timing: Default::default(),
        table: None,
    }
}

#[test]
fn a_pose_past_an_axis_end_is_out_of_travel() {
    let k = ThreeAxis { work_offset: [-400.0, -200.0, -450.0], tool_length: 100.0 };
    let p = path(vec![rapid([0.0, 0.0, 100.0]), line([500.0, 0.0, 100.0])]);
    let poses = motion::poses(&p, None, 1.0, 0.01, 0.0).unwrap();
    let report = check_travel(&three_axis_machine(), &k, &poses).unwrap();
    // Three linear axes have no pivots, so the check is not nominal.
    assert!(!report.nominal);
    let ev = report.events;
    // Machine X = −400 + 500 = 100, 100 past the X end at 0; machine Z = −450 + 100 + 100 = −250
    // is inside.
    assert_eq!(ev.len(), 1, "{ev:?}");
    assert_eq!(ev[0].kind, EventKind::OutOfTravel { axis: 'X', value: 100.0 });
    assert!(near(ev[0].depth, 100.0, 1e-9));
    // A tilted axis is beyond a three-axis machine.
    let mut tilted = p.clone();
    tilted.moves[1].axis = [0.6, 0.0, 0.8];
    let ev = check_travel(&three_axis_machine(), &k, &motion::poses(&tilted, None, 1.0, 0.01, 0.0).unwrap()).unwrap().events;
    assert!(ev.iter().any(|e| e.kind == EventKind::Unreachable));
}

// ---- Cycle time ----

#[test]
fn cycle_time_adds_feeds_rapids_arcs_and_cycles() {
    // Rapid (0,0,0) → (100,50,0) at 10 000: X is slowest, 100 / 10 000 min = 0.6 s.
    let t = cycle_time(&path(vec![rapid([0.0; 3]), rapid([100.0, 50.0, 0.0])]), 10000.0, None).unwrap();
    assert!(near(t.rapid_s, 0.6, 1e-12));
    // 100 at 1000 mm/min = 6 s; a quarter circle of radius 10 at 1000: 5π mm, 0.3π s.
    let t = cycle_time(
        &path(vec![
            rapid([0.0; 3]),
            line([100.0, 0.0, 0.0]),
            mv(MoveKind::Arc { center: [100.0, 10.0, 0.0], normal: Z, ccw: true }, [110.0, 10.0, 0.0], 1000.0),
        ]),
        10000.0,
        None,
    )
    .unwrap();
    assert!(near(t.feed_s, 6.0 + 0.3 * PI, 1e-9), "{}", t.feed_s);
    // A full helical turn of radius 10 climbing 2: √((20π)² + 4) long.
    let t = cycle_time(
        &path(vec![rapid([10.0, 0.0, 0.0]), mv(MoveKind::Arc { center: [0.0; 3], normal: Z, ccw: true }, [10.0, 0.0, 2.0], 600.0)]),
        10000.0,
        None,
    )
    .unwrap();
    assert!(near(t.feed_length, ((20.0 * PI).powi(2) + 4.0).sqrt(), 1e-9));
    // G83 to 10 deep in pecks of 3 from R 2: 12 at feed 100 (7.2 s); out and back after pecks 1-3,
    // 2·(2+3) + 2·(2+6) + 2·(2+9) = 48, and 12 out at the end: 60 at 6000 = 0.6 s; 1 s dwell for
    // none.
    let peck =
        path(vec![rapid([0.0, 0.0, 2.0]), mv(MoveKind::Cycle { cycle: DrillCycle::Peck { peck: 3.0 }, depth: 10.0, retract: 2.0 }, [0.0; 3], 100.0)]);
    let t = cycle_time(&peck, 6000.0, None).unwrap();
    assert!(near(t.feed_s, 7.2, 1e-9) && near(t.rapid_s, 0.6, 1e-9) && near(t.dwell_s, 0.0, 0.0), "{t:?}");
    assert!(near(t.total_s(), 7.8, 1e-9));
}

#[test]
fn cycle_time_refuses_what_it_cannot_time() {
    assert!(cycle_time(&path(vec![rapid([0.0; 3]), mv(MoveKind::Linear, [1.0, 0.0, 0.0], 0.0)]), 1000.0, None).is_err());
    assert!(cycle_time(&path(vec![rapid([0.0; 3])]), 0.0, None).is_err());
    assert!(cycle_time(&path(vec![rapid([0.0; 3]), line([f64::INFINITY, 0.0, 0.0])]), 1000.0, None).is_err());
}

#[test]
fn reports_round_trip_as_json() {
    let mut s = block();
    let r = simulate(&path(vec![rapid([50.0, 20.0, 30.0]), rapid([50.0, 20.0, 10.0])]), &flat(10.0), &mut s, &SimOptions::default()).unwrap();
    let back: SimReport = serde_json::from_str(&serde_json::to_string(&r).unwrap()).unwrap();
    assert_eq!(back, r);
}

#[test]
fn a_flat_bottom_on_a_floor_is_searched_all_over_and_found() {
    // A flat 10 mm faces the block's top (z = 20) with its tip on it, then 0.03 into it.
    let face = |z: f64| path(vec![rapid([-10.0, 15.0, 30.0]), rapid([-10.0, 15.0, z]), line([60.0, 15.0, z]), rapid([60.0, 15.0, 30.0])]);
    let opts = PartCheckOptions::default();
    let r = check_part(&face(20.0), &flat(10.0), Some(&part_block()), None, &opts).unwrap();
    assert!(r.events.is_empty(), "{:?}", r.events);
    assert!((0.0..=opts.resolution).contains(&r.min_clearance[2].unwrap()));
    let r = check_part(&face(19.97), &flat(10.0), Some(&part_block()), None, &opts).unwrap();
    let depth = r.first_gouge().unwrap().depth;
    assert!((0.03 - opts.resolution..=0.03 + 1e-9).contains(&depth) && depth > opts.tolerance, "{depth}");
    // The flat bottom on the face is measured whole, so the work is the rim's line of contact
    // (measured 6 018 cells; 125 750 before the rim's cells were split across the line), not a
    // search of the bottom's area at the resolution.
    assert!(r.cells_searched < 25_000, "{} cells", r.cells_searched);
}

#[test]
fn hostile_options_are_refused() {
    let p = wall_pass(-5.0);
    for bad in [
        PartCheckOptions { tolerance: f64::NAN, ..PartCheckOptions::default() },
        PartCheckOptions { resolution: 0.0, ..PartCheckOptions::default() },
        PartCheckOptions { pose_step: -1.0, ..PartCheckOptions::default() },
        PartCheckOptions { radial_stock_to_leave: -50.0, ..PartCheckOptions::default() },
    ] {
        assert!(check_part(&p, &flat(10.0), Some(&part_block()), None, &bad).is_err());
    }
    let mut s = block();
    assert!(simulate(&p, &flat(10.0), &mut s, &SimOptions { collision_step: f64::INFINITY, ..SimOptions::default() }).is_err());
    // A step so fine the work would be unbounded is not run: every move is left out and listed,
    // nothing is cut, and the report says so rather than reading clear.
    let before = s.clone();
    let r = simulate(&p, &flat(10.0), &mut s, &SimOptions { collision_step: 1e-12, ..SimOptions::default() }).unwrap();
    assert_eq!(r.left_out.iter().map(|l| l.move_index).collect::<Vec<_>>(), [1, 2, 3]);
    assert!(r.left_out.iter().all(|l| l.why.contains("poses")), "{:?}", r.left_out);
    assert!(s == before && r.removed_volume == 0.0);
}

#[test]
fn solids_answer_a_flat_disc_exactly_or_not_at_all() {
    let b = BoxSolid { min: Vec3::ZERO, max: Vec3::new(10.0, 10.0, 10.0) };
    let up = Vec3::Z;
    let at = |o: &dyn Obstacle, c: [f64; 3], n: Vec3, r: f64| o.min_over_disc(Vec3::new(c[0], c[1], c[2]), n, r).map(|v| v.unwrap());
    // 2 above the top, over it: 2. Beside it, 5 out and 2 up, radius 3: √(2² + 2²).
    assert_eq!(at(&b, [5.0, 5.0, 12.0], up, 3.0), Some(2.0));
    assert!(near(at(&b, [15.0, 5.0, 12.0], up, 3.0).unwrap(), 8f64.sqrt(), 1e-12));
    // 2 into the top with the centre 5 in from every side: −2. With the centre 1 outside the
    // side, the rim reaches 2 in, as deep as the plane: −2 again. Grazing the side by 1 from
    // outside, no point is 2 deep, and the answer is not exact, so none.
    assert_eq!(at(&b, [5.0, 5.0, 8.0], up, 3.0), Some(-2.0));
    assert_eq!(at(&b, [-1.0, 5.0, 8.0], up, 3.0), Some(-2.0));
    assert_eq!(at(&b, [-2.0, 5.0, 8.0], up, 3.0), None);
    // A tilted disc is not answered by a box.
    assert_eq!(at(&b, [5.0, 5.0, 12.0], Vec3::new(0.6, 0.0, 0.8), 3.0), None);
    // A half-space answers any tilt over its extent: the rim dips r·sin(tilt) = 5 · 0.6 below a
    // centre 5 up, at (4, 0, 2), over the table. Clipped to a 1 mm box, that point is off the
    // table (√(4² + 2²) from the box, not 2), and the answer is not exact, so none.
    let table = HalfSpace { origin: Vec3::ZERO, normal: Vec3::Z, extent: (Vec3::new(-100.0, -100.0, -10.0), Vec3::new(100.0, 100.0, 0.0)) };
    assert!(near(at(&table, [0.0, 0.0, 5.0], Vec3::new(0.6, 0.0, 0.8), 5.0).unwrap(), 2.0, 1e-12));
    let corner = HalfSpace { extent: (Vec3::new(-1.0, -1.0, -1.0), Vec3::ZERO), ..table };
    assert_eq!(at(&corner, [0.0, 0.0, 5.0], Vec3::new(0.6, 0.0, 0.8), 5.0), None);
    // A cylinder of radius 10, a disc of radius 3 centred 15 out at its top's height: 2.
    let c = CylinderSolid { center: Vec2::new(0.0, 0.0), radius: 10.0, z_min: 0.0, z_max: 10.0 };
    assert!(near(at(&c, [15.0, 0.0, 10.0], up, 3.0).unwrap(), 2.0, 1e-12));
    // A union answers when every member does; a difference never does.
    let u = Union(vec![Box::new(b), Box::new(c)]);
    assert!(near(at(&u, [5.0, 5.0, 12.0], up, 3.0).unwrap(), 2.0, 1e-12));
    let d = Difference(Box::new(b), Box::new(c));
    assert_eq!(at(&d, [5.0, 5.0, 12.0], up, 3.0), None);
    // Every exact answer agrees with the least of a dense sampling of the disc.
    for (o, centre) in [
        (&b as &dyn Obstacle, [15.0, 5.0, 12.0]),
        (&b, [5.0, 5.0, 8.0]),
        (&b, [-1.0, 5.0, 8.0]),
        (&c, [15.0, 0.0, 10.0]),
        (&part_block(), [25.0, 15.0, 20.0]),
    ] {
        let exact = at(o, centre, up, 3.0).unwrap();
        let mut least = f64::INFINITY;
        for i in 0..=60 {
            for j in 0..=60 {
                let (x, y) = (-3.0 + 0.1 * i as f64, -3.0 + 0.1 * j as f64);
                if x * x + y * y <= 9.0 + 1e-12 {
                    least = least.min(o.signed_distance(Vec3::new(centre[0] + x, centre[1] + y, centre[2])).unwrap());
                }
            }
        }
        assert!(exact <= least + 1e-12 && least - exact < 0.01, "{exact} vs sampled {least}");
    }
}

#[test]
fn a_face_mill_across_a_face_is_checked_with_bounded_work() {
    // A 63 mm face mill across the top (z = 20) of a 200 × 100 block, then 0.03 into it.
    let block = Prism::new(&Region2 { outer: rect(0.0, 0.0, 200.0, 100.0), holes: vec![] }, 0.0, 20.0).unwrap();
    let mill = tool(ToolKind::FaceMill, 63.0, 0.0, 8.0, 40.0, 40.0);
    let face = |z: f64| path(vec![rapid([-40.0, 50.0, 40.0]), rapid([-40.0, 50.0, z]), line([240.0, 50.0, z]), rapid([240.0, 50.0, 40.0])]);
    let opts = PartCheckOptions::default();
    let r = check_part(&face(20.0), &mill, Some(&block), None, &opts).unwrap();
    assert!(r.events.is_empty(), "{:?}", r.events);
    assert!((0.0..=opts.resolution).contains(&r.min_clearance[2].unwrap()));
    // About 1 160 poses; the flat bottom is one measurement each, and what is left is the rim's
    // line of contact, split across it (measured 43 162 and 44 694 cells for the two passes;
    // 3 274 282 and 3 276 258 when cells were split along their longer side). A search of the
    // bottom's area at the resolution would be some 600 000 cells a pose, over the 400 000 a pose
    // may open.
    assert!(r.cells_searched < 200_000, "{} cells", r.cells_searched);
    let r = check_part(&face(19.97), &mill, Some(&block), None, &opts).unwrap();
    let depth = r.first_gouge().unwrap().depth;
    assert!(near(depth, 0.03, 1e-9), "{depth}");
    assert!(r.cells_searched < 200_000, "{} cells", r.cells_searched);
}

#[test]
fn travel_on_a_machine_with_unmeasured_pivots_is_nominal() {
    // A continuous C (no limits) added to the mill: its pivot is nominal until measured.
    let mut m = three_axis_machine();
    m.table_axes.push(Axis {
        address: 'C',
        kind: AxisKind::Rotary,
        direction: [0.0, 0.0, 1.0],
        pivot: [0.0; 3],
        limits: RotaryLimits { min: None, max: None },
        model: None,
        near_limit: None,
    });
    struct WithC(ThreeAxis);
    impl MachineKinematics for WithC {
        fn joints(&self, tip: [f64; 3], axis: [f64; 3], previous: Option<&[f64]>) -> Result<Vec<f64>, KinematicsError> {
            let mut j = self.0.joints(tip, axis, previous)?;
            j.push(0.0);
            Ok(j)
        }
        fn body_transforms(&self, joints: &[f64]) -> Result<Vec<RigidPose>, KinematicsError> {
            self.0.body_transforms(joints.get(..3).unwrap_or(&[]))
        }
    }
    let k = WithC(ThreeAxis { work_offset: [-400.0, -200.0, -450.0], tool_length: 100.0 });
    let poses = motion::poses(&path(vec![rapid([0.0, 0.0, 100.0]), line([10.0, 0.0, 100.0])]), None, 1.0, 0.01, 0.0).unwrap();
    let report = check_travel(&m, &k, &poses).unwrap();
    assert!(report.nominal && report.events.is_empty(), "{report:?}");
    m.pivot_measured = true;
    assert!(!check_travel(&m, &k, &poses).unwrap().nominal);
}

// ---- 3+2 and the speed of the part check ----

/// A work plane on the block's x = 50 face: its Z is +X, its X is +Y, so its Y is +Z, and a plane
/// point (u, v, w) is (50 + w, 15 + u, 10 + v) in the WCS.
fn side_plane() -> Option<([f64; 3], [f64; 3], [f64; 3])> {
    Some(([50.0, 15.0, 10.0], [0.0, 1.0, 0.0], [1.0, 0.0, 0.0]))
}

#[test]
fn a_drill_cycle_in_a_tilted_work_plane_runs_along_its_axis() {
    // In the plane: from 20 above the hole top, R plane 5 above it, 10 deep.
    let mut p = path(vec![
        rapid([0.0, 0.0, 20.0]),
        mv(MoveKind::Cycle { cycle: DrillCycle::Drill { dwell_s: 0.0 }, depth: 10.0, retract: 5.0 }, [0.0, 0.0, 0.0], 100.0),
    ]);
    p.work_plane = side_plane();
    let s = motion::spans(&p, None, 0.01).unwrap();
    let ends: Vec<[f64; 3]> = s.iter().map(|s| [s.to.x, s.to.y, s.to.z]).collect();
    // From plane Z 20 (WCS x 70) down to 5, −10, back to 5 and (G98) up to 20: WCS x 55, 40, 55,
    // 70, at y 15, z 10.
    let want = [[55.0, 15.0, 10.0], [40.0, 15.0, 10.0], [55.0, 15.0, 10.0], [70.0, 15.0, 10.0]];
    assert_eq!(ends.len(), 4, "{ends:?}");
    for (got, want) in ends.iter().zip(want) {
        assert!(got.iter().zip(want).all(|(a, b)| near(*a, b, 1e-12)), "{ends:?}");
    }
    assert!(near(s[0].from.x, 70.0, 1e-12), "{:?}", s[0].from);
    assert_eq!(s.iter().map(|s| s.rapid).collect::<Vec<_>>(), vec![true, false, true, true]);
    assert!(s.iter().all(|s| near(s.axis_to.x, 1.0, 1e-12) && near(s.axis_from.x, 1.0, 1e-12)));
    // Timed in the plane: fed 15 from the R plane to the bottom at 100 mm/min, 9 s; rapids 15
    // down to the R plane, 15 back up to it and 15 on up to where it came in (G98).
    let t = cycle_time(&p, 6000.0, None).unwrap();
    assert!(near(t.feed_s, 9.0, 1e-12) && near(t.rapid_length, 45.0, 1e-12), "{t:?}");
    // A flat 6 mm drilled 10 into the face: its tip's centre, 10 in from the face and 10 from the
    // top and bottom, is the deepest point.
    let opts = PartCheckOptions::default();
    let r = check_part(&p, &flat(6.0), Some(&part_block()), None, &opts).unwrap();
    let e = r.first_gouge().unwrap();
    assert_eq!(e.move_index, 1);
    assert!((10.0 - opts.resolution..=10.0 + 1e-9).contains(&e.depth), "{}", e.depth);
    // A plane that is not square is refused.
    p.work_plane = Some(([0.0; 3], [1.0, 0.0, 0.0], [0.6, 0.0, 0.8]));
    assert!(motion::spans(&p, None, 0.01).is_err());
}

/// A 60 × 40 × 20 block less a 40 × 20 pocket 10 deep (open at the top).
fn pocketed() -> Difference {
    let block = Prism::new(&Region2 { outer: rect(0.0, 0.0, 60.0, 40.0), holes: vec![] }, 0.0, 20.0).unwrap();
    let pocket = Prism::new(&Region2 { outer: rect(10.0, 10.0, 50.0, 30.0), holes: vec![] }, 10.0, 21.0).unwrap();
    Difference(Box::new(block), Box::new(Union(vec![Box::new(pocket)])))
}

#[test]
fn every_solid_bounds_a_box_around_all_its_values() {
    let solids: Vec<(&str, Box<dyn Obstacle>)> = vec![
        ("box", Box::new(BoxSolid { min: Vec3::ZERO, max: Vec3::new(10.0, 10.0, 10.0) })),
        ("cylinder", Box::new(CylinderSolid { center: Vec2::new(0.0, 0.0), radius: 10.0, z_min: 0.0, z_max: 10.0 })),
        (
            "half-space",
            Box::new(HalfSpace { origin: Vec3::ZERO, normal: Vec3::new(0.6, 0.0, 0.8), extent: (Vec3::new(-50.0, -50.0, -50.0), Vec3::ZERO) }),
        ),
        ("prism", Box::new(part_block())),
        ("pocketed", Box::new(pocketed())),
    ];
    // Boxes inside, outside, across faces and edges, thin and flat ones included.
    let boxes = [
        ([-3.0, -3.0, -3.0], [3.0, 3.0, 3.0]),
        ([2.0, 2.0, 2.0], [4.0, 9.0, 5.0]),
        ([8.0, 12.0, 14.0], [12.0, 13.0, 30.0]),
        ([9.0, 9.0, 9.5], [12.0, 12.0, 9.5]),
        ([14.0, 9.0, 8.0], [15.0, 9.2, 16.0]),
        ([30.0, 20.0, 9.0], [55.0, 22.0, 11.0]),
        ([-20.0, -20.0, -20.0], [70.0, 50.0, 30.0]),
    ];
    for (name, o) in &solids {
        for (lo, hi) in boxes {
            let (min, max) = (Vec3::new(lo[0], lo[1], lo[2]), Vec3::new(hi[0], hi[1], hi[2]));
            let Some(b) = o.box_bounds(min, max) else { continue };
            let (bl, bh) = b.unwrap();
            for i in 0..=12 {
                for j in 0..=12 {
                    for k in 0..=12 {
                        let f = |a: f64, b: f64, n: i32| a + (b - a) * f64::from(n) / 12.0;
                        let p = Vec3::new(f(lo[0], hi[0], i), f(lo[1], hi[1], j), f(lo[2], hi[2], k));
                        let d = o.signed_distance(p).unwrap();
                        assert!(bl <= d + 1e-12 && d <= bh + 1e-12, "{name} {lo:?}..{hi:?}: {d} at {p:?} outside {bl}..{bh}");
                    }
                }
            }
        }
    }
}

#[test]
fn a_finish_pass_along_a_pocket_wall_on_its_floor_is_checked_with_bounded_work() {
    // A flat 10 mm along the pocket's y = 10 wall, its centre 5 off it, its bottom on the floor
    // (z = 10), from x = 15 to 45: the side lies along the wall and the bottom on the floor.
    let pass = |y: f64, z: f64| path(vec![rapid([15.0, y, 30.0]), rapid([15.0, y, z]), line([45.0, y, z]), rapid([45.0, y, 30.0])]);
    let opts = PartCheckOptions::default();
    let part = pocketed();
    let r = check_part(&pass(15.0, 10.0), &flat(10.0), Some(&part), None, &opts).unwrap();
    assert!(r.events.is_empty(), "{:?}", r.events);
    assert!((0.0..=opts.resolution).contains(&r.min_clearance[2].unwrap()));
    // Each search cell is split the way its halves' boxes clear the most: across the wall and
    // along the axis at the floor, so the lines of contact are not refined along their length
    // (measured 44 828 and 39 760 cells for the two passes below; splitting the longer side
    // instead took 12 210 762 and 12 097 952).
    assert!(r.cells_searched < 200_000, "{} cells", r.cells_searched);
    // 0.2 into the wall and 0.05 into the floor: each is found.
    let r = check_part(&pass(14.8, 10.0), &flat(10.0), Some(&part), None, &opts).unwrap();
    assert!((0.2 - opts.resolution..=0.2 + 1e-9).contains(&r.first_gouge().unwrap().depth));
    let r = check_part(&pass(15.0, 9.95), &flat(10.0), Some(&part), None, &opts).unwrap();
    assert!((0.05 - opts.resolution..=0.05 + 1e-9).contains(&r.first_gouge().unwrap().depth));
    assert!(r.cells_searched < 200_000, "{} cells", r.cells_searched);
}

#[test]
fn a_table_ends_at_its_edge_alone_or_with_a_jaw() {
    // A table top at z = 0 over −50..50 in X and Y, and a jaw on it.
    let table = HalfSpace { origin: Vec3::ZERO, normal: Vec3::Z, extent: (Vec3::new(-50.0, -50.0, -10.0), Vec3::new(50.0, 50.0, 0.0)) };
    let jaw = BoxSolid { min: Vec3::ZERO, max: Vec3::new(10.0, 10.0, 20.0) };
    let both = Union(vec![Box::new(jaw), Box::new(table)]);
    // 5 below the plane but 30 past the table's edge: 30 from the table, alone or not.
    let past = Vec3::new(80.0, 0.0, -5.0);
    assert!(near(table.signed_distance(past).unwrap(), 30.0, 1e-12));
    assert!(near(both.signed_distance(past).unwrap(), 30.0, 1e-12));
    // 5 inside the table, under its top: −5 both ways.
    let inside = Vec3::new(0.0, 20.0, -5.0);
    assert!(near(table.signed_distance(inside).unwrap(), -5.0, 1e-12));
    assert!(near(both.signed_distance(inside).unwrap(), -5.0, 1e-12));
    // A tool past the edge, below the top, collides with neither.
    let p = path(vec![rapid([80.0, 0.0, -5.0]), rapid([90.0, 0.0, -5.0])]);
    let r = check_part(&p, &flat(10.0), None, Some(&both), &PartCheckOptions::default()).unwrap();
    assert!(r.events.is_empty(), "{:?}", r.events);
    let r = check_part(&p, &flat(10.0), None, Some(&table), &PartCheckOptions::default()).unwrap();
    assert!(r.events.is_empty(), "{:?}", r.events);
}

// ---- In-process stock ----

use solidcraft_cam_model::{Setup, Stock as SetupStockKind, Wcs, WorkOffset};

fn setup(id: &str, origin: [f64; 3], x: [f64; 3], z: [f64; 3], stock: SetupStockKind) -> Setup {
    Setup {
        fixture_avoid: None,
        id: id.into(),
        name: id.into(),
        op_number: None,
        machine: None,
        wcs: Wcs { origin, x_axis: x, z_axis: z, offset: WorkOffset::G54 },
        stock,
        stock_rule: None,
        fixture_bodies: Vec::new(),
        zero_from: None,
        made_by: None,
        offset_place: None,
        run_on: Vec::new(),
        run_order: Default::default(),
        workholding: Vec::new(),
        fixture_links: Vec::new(),
        stock_piece: None,
        stock_typed: None,
        copy_of: None,
        findings: Vec::new(),
        part_bodies: Vec::new(),
        operations: Vec::new(),
        material: None,
        material_text: None,
    }
}

/// A flat 10 slot along X at y = `y`, its tip at `z`, in its toolpath's frame.
fn slot(op: &str, y: f64, z: f64) -> Toolpath {
    let mut p = path(vec![rapid([-10.0, y, 30.0]), rapid([-10.0, y, z]), line([110.0, y, z]), rapid([110.0, y, 30.0])]);
    p.operation = op.into();
    p
}

/// The volume a mesh closes, by the divergence theorem.
fn mesh_volume(m: &StockMesh) -> f64 {
    let v = |k: u32| m.positions.get(k as usize).map_or(Vec3::ZERO, |p| Vec3::new(p[0], p[1], p[2]));
    m.triangles.iter().map(|t| v(t[0]).dot(v(t[1]).cross(v(t[2])))).sum::<f64>() / 6.0
}

fn in_regions(rs: &[Region2], x: f64, y: f64) -> bool {
    let crosses = |l: &Loop2| {
        let mut c = false;
        for s in &l.segs {
            if let Seg2::Line { a, b } = s
                && (a.y > y) != (b.y > y)
                && x < a.x + (y - a.y) / (b.y - a.y) * (b.x - a.x)
            {
                c = !c;
            }
        }
        c
    };
    rs.iter().any(|r| crosses(&r.outer) && !r.holes.iter().any(crosses))
}

#[test]
fn a_stock_mesh_closes_the_stocks_volume_and_a_line_finds_its_material() {
    let mut s = block();
    simulate(&slot("op", 20.0, 15.0), &flat(10.0), &mut s, &SimOptions::default()).unwrap();
    let m = s.mesh();
    assert!(near(mesh_volume(&m), s.volume(), 1e-6 * s.volume()), "{} vs {}", mesh_volume(&m), s.volume());
    // Along Y at x = 50, z = 17.5: material from y 0 to 15 and from 25 to 40 (the slot is 10
    // wide, columns at 0.25 + 0.5 k decide to half a cell).
    let iv = s.line(Vec3::new(50.0, -5.0, 17.5), Vec3::new(0.0, 1.0, 0.0));
    assert_eq!(iv.len(), 2, "{iv:?}");
    assert!(near(iv[0].0, 5.0, 1e-9) && near(iv[0].1, 20.0, 0.5) && near(iv[1].0, 30.0, 0.5) && near(iv[1].1, 45.0, 1e-9), "{iv:?}");
    // Down through the slot's middle: the 15 left under it, then nothing; a tilted line enters
    // the block's side at x = 0 and leaves its top at z = 20.
    let iv = s.line(Vec3::new(50.0, 20.0, 30.0), Vec3::new(0.0, 0.0, -1.0));
    assert!(iv.len() == 1 && near(iv[0].0, 15.0, 1e-9) && near(iv[0].1, 30.0, 1e-9), "{iv:?}");
    let iv = s.line(Vec3::new(-10.0, 5.0, 0.0), Vec3::new(1.0, 0.0, 1.0));
    assert!(iv.len() == 1 && near(iv[0].0, 10.0, 1e-9) && near(iv[0].1, 20.0, 1e-9), "{iv:?}");
    assert!(s.contains(Vec3::new(50.0, 5.0, 17.5)) && !s.contains(Vec3::new(50.0, 20.0, 17.5)));
}

#[test]
fn a_flipped_setup_cuts_what_the_first_left_from_below() {
    let opts = ProcessOptions { cell: Some(0.5), ..ProcessOptions::default() };
    let top = setup("op1", [0.0; 3], [1.0, 0.0, 0.0], Z, SetupStockKind::Box { min: [0.0; 3], max: [100.0, 40.0, 20.0], tenon: None });
    // Flipped about X: WCS x = x, y = 40 − y, z = −z (its origin at design (0, 40, 0)).
    let flip = setup(
        "op2",
        [0.0, 40.0, 0.0],
        [1.0, 0.0, 0.0],
        [0.0, 0.0, -1.0],
        SetupStockKind::FromSetup { setup: "op1".into(), cuts: Vec::new(), tenon: None },
    );
    let tool = flat(10.0);
    let (a, b) = (slot("slot-top", 20.0, 15.0), slot("slot-bottom", 20.0, -5.0));
    let runs = [
        SetupRun { setup: &top, operations: vec![OperationRun { toolpath: &a, tool: &tool }] },
        SetupRun { setup: &flip, operations: vec![OperationRun { toolpath: &b, tool: &tool }] },
    ];
    let p = process::run(&runs, &[], &opts, &|| false).unwrap();
    assert!(p.complete);
    // 100 × 40 × 20, less two 100 × 10 × 5 slots (to the grid: a 10 wide slot takes 20 columns).
    let start = p.start("op1").unwrap().volume();
    assert!(near(start, 80_000.0, 1e-6));
    let after_top = p.after("op1", "slot-top").unwrap().volume();
    let end = p.after_setup("op2").unwrap().volume();
    assert!(near(start - after_top, 5_000.0, 100.0), "{}", start - after_top);
    assert!(near(after_top - end, 5_000.0, 100.0), "{}", after_top - end);
    assert_eq!(p.before("op2", "slot-bottom").unwrap(), p.after_setup("op1").unwrap());
    assert!(p.operation("op2", "slot-bottom").unwrap().report.is_ok());
    // Read in the design: the top slot, solid middle, the bottom slot.
    let design = p.after_setup("op2").unwrap().view(&Rigid3::IDENTITY);
    assert!(!design.contains(Vec3::new(50.0, 20.0, 17.5)) && design.contains(Vec3::new(50.0, 20.0, 10.0)));
    assert!(!design.contains(Vec3::new(50.0, 20.0, 2.5)) && design.contains(Vec3::new(50.0, 5.0, 2.5)));
    // The display mesh is in the design too and closes the same volume.
    let m = p.after_setup("op2").unwrap().mesh();
    assert!(near(mesh_volume(&m), end, 1e-6 * end));
    assert!(m.positions.iter().all(|q| (-1e-9..=100.0 + 1e-9).contains(&q[0]) && (-1e-9..=20.0 + 1e-9).contains(&q[2])));
    // Read in the flipped WCS, where the bottom slot is at the top: its section at z = −2.5 has
    // a gap at y_wcs = 20; at −10 it is whole.
    let flipped = process::wcs_frame(&flip.wcs).unwrap();
    let v = p.after_setup("op2").unwrap().view(&flipped);
    assert!(!v.contains(Vec3::new(50.0, 20.0, -2.5)) && v.contains(Vec3::new(50.0, 20.0, -10.0)));
    assert!(near(v.top().unwrap(), 0.0, 1.5) && v.top().unwrap() >= 0.0);
}

#[test]
fn a_tube_stock_is_cut_and_its_bore_stays_empty() {
    let opts = ProcessOptions { cell: Some(0.5), ..ProcessOptions::default() };
    // A tube 40 across with a 16 bore about (50, 20), its top at z 0, 20 long.
    let tube = SetupStockKind::Tube { center: [50.0, 20.0, 0.0], outer_radius: 20.0, inner_radius: 8.0, z_min: -20.0, z_max: 0.0 };
    let s = setup("op1", [0.0; 3], [1.0, 0.0, 0.0], Z, tube);
    let tool = flat(10.0);
    // A slot 10 wide along X through the middle, 2 deep.
    let cut = slot("face", 20.0, -2.0);
    let p = process::run(&[SetupRun { setup: &s, operations: vec![OperationRun { toolpath: &cut, tool: &tool }] }], &[], &opts, &|| false).unwrap();
    let start = p.start("op1").unwrap().volume();
    assert!(near(start, PI * (400.0 - 64.0) * 20.0, 0.01 * start), "{start}");
    let end = p.after_setup("op1").unwrap().view(&Rigid3::IDENTITY);
    // The wall under the slot is cut, the wall beside it is not, and the bore is empty.
    assert!(!end.contains(Vec3::new(64.0, 20.0, -1.0)) && end.contains(Vec3::new(64.0, 20.0, -3.0)));
    assert!(end.contains(Vec3::new(50.0, 34.0, -1.0)));
    assert!(!end.contains(Vec3::new(50.0, 20.0, -10.0)) && !end.contains(Vec3::new(53.0, 20.0, -10.0)));
    // The annulus within 5 of the slot's line, 2 deep: 2 × 246.93 mm² (to the grid).
    let removed = start - p.after_setup("op1").unwrap().volume();
    assert!(near(removed, 493.85, 25.0), "{removed}");
}

#[test]
fn a_3_2_toolpath_cuts_along_its_work_plane() {
    let opts = ProcessOptions { cell: Some(0.25), ..ProcessOptions::default() };
    let s = setup("op1", [0.0; 3], [1.0, 0.0, 0.0], Z, SetupStockKind::Box { min: [0.0; 3], max: [100.0, 40.0, 20.0], tenon: None });
    // On the x = 100 face, as in the drill test: plane (u, v, w) is design (100 + w, 20 + u, 10 + v).
    let mut plunge = path(vec![rapid([0.0, 0.0, 10.0]), line([0.0, 0.0, -5.0]), rapid([0.0, 0.0, 10.0])]);
    plunge.operation = "side".into();
    plunge.work_plane = Some(([100.0, 20.0, 10.0], [0.0, 1.0, 0.0], [1.0, 0.0, 0.0]));
    let tool = flat(10.0);
    let p =
        process::run(&[SetupRun { setup: &s, operations: vec![OperationRun { toolpath: &plunge, tool: &tool }] }], &[], &opts, &|| false).unwrap();
    // A round hole 10 across and 5 deep: π · 5² · 5.
    let removed = 80_000.0 - p.after_setup("op1").unwrap().volume();
    assert!(near(removed, PI * 25.0 * 5.0, 0.05 * PI * 125.0), "{removed}");
    let d = p.after_setup("op1").unwrap().view(&Rigid3::IDENTITY);
    assert!(!d.contains(Vec3::new(97.5, 20.0, 10.0)) && d.contains(Vec3::new(94.0, 20.0, 10.0)));
    // Read in the work plane: material starts 5 down the plane's Z along its axis, and the hole's
    // section at w = −2.5 is a hole 10 across in the face.
    let plane = process::toolpath_frame(&s.wcs, &plunge).unwrap();
    let v = p.after_setup("op1").unwrap().view(&plane);
    let iv = v.line(Vec3::new(0.0, 0.0, 10.0), Vec3::new(0.0, 0.0, -1.0));
    assert!(near(iv.first().unwrap().0, 15.0, 0.3), "{iv:?}");
    let sec = v.section_at(-2.5, 0.5).unwrap();
    assert!(!in_regions(&sec, 0.0, 0.0) && in_regions(&sec, 8.0, 0.0) && in_regions(&sec, 0.0, -8.0));
    assert!(sec.iter().any(|r| !r.holes.is_empty()), "the face around the hole is one region with a hole");
}

#[test]
fn a_section_holds_all_the_models_material_and_little_else() {
    let mut s = block();
    simulate(&slot("op", 20.0, 15.0), &flat(10.0), &mut s, &SimOptions::default()).unwrap();
    let stock = InProcessStock { dexels: s, frame: Rigid3::IDENTITY };
    // In the design, and in a frame turned 30° about Z and flipped.
    let (c, sn) = ((PI / 6.0).cos(), (PI / 6.0).sin());
    let turned = Rigid3::frame(Vec3::new(50.0, 20.0, 10.0), Vec3::new(c, sn, 0.0), Vec3::new(sn, -c, 0.0)).unwrap();
    for frame in [Rigid3::IDENTITY, turned] {
        let v = stock.view(&frame);
        let up = frame.inverse();
        for zs in [17.5, 10.0] {
            // The section plane at design height zs, in the view.
            let z = up.point(Vec3::new(0.0, 0.0, zs)).z;
            let tol = 0.5;
            let sec = v.section_at(z, tol).unwrap();
            // Superset: every material point the model holds on the plane is inside.
            for i in 0..=200 {
                for j in 0..=80 {
                    let p = Vec3::new(i as f64 * 0.5, j as f64 * 0.5, zs);
                    if stock.dexels.contains(p) {
                        let q = up.point(p);
                        assert!(in_regions(&sec, q.x, q.y), "material at {p:?} outside the section");
                    }
                }
            }
            // And little else: the middle of the slot at 17.5 (5 from its sides, more than the
            // grown cell and a square) is out; a point 3 mm off the block is out.
            let gap = up.point(Vec3::new(50.0, 20.0, zs));
            assert_eq!(in_regions(&sec, gap.x, gap.y), zs < 15.0, "slot middle at {zs}");
            let off = up.point(Vec3::new(50.0, -3.0, zs));
            assert!(!in_regions(&sec, off.x, off.y));
        }
        // Above everything nothing; the top is over the block's and within the growth.
        let t = v.top().unwrap();
        assert!(v.section_at(t + 0.1, 0.5).unwrap().is_empty());
    }
    let v = stock.view(&Rigid3::IDENTITY);
    assert!(v.top().unwrap() >= 20.0 && v.top().unwrap() <= 20.0 + 0.5 + 1e-9);
    assert!(matches!(v.section_at(10.0, 1e-4), Err(SimError::TooMuchWork(_))));
    assert!(v.section_at(10.0, f64::NAN).is_err());
}

/// Seen straight down the stock's Z the section works out once which columns have material in
/// the band; any other view asks each column's intervals for every square. The two ways give the
/// same regions, on one core and on many, in views square to the stock, turned about Z, shifted
/// and turned over.
#[test]
fn a_section_straight_down_is_the_same_worked_out_the_quick_way_and_the_plain_way() {
    use solidcraft_cam_par::with_threads;
    let mut s = block();
    simulate(&slot("op", 20.0, 15.0), &flat(10.0), &mut s, &SimOptions::default()).unwrap();
    let stock = InProcessStock { dexels: s, frame: Rigid3::IDENTITY };
    let (c, sn) = ((PI / 6.0).cos(), (PI / 6.0).sin());
    let about_z = Rigid3::frame(Vec3::new(7.0, -3.0, 2.5), Vec3::new(c, sn, 0.0), Vec3::new(-sn, c, 0.0)).unwrap();
    let quarter = Rigid3::frame(Vec3::new(50.0, 20.0, 10.0), Vec3::new(0.0, 1.0, 0.0), Vec3::new(-1.0, 0.0, 0.0)).unwrap();
    let over = Rigid3::frame(Vec3::new(50.0, 20.0, 10.0), Vec3::new(c, sn, 0.0), Vec3::new(sn, -c, 0.0)).unwrap();
    for (name, frame) in [("square", Rigid3::IDENTITY), ("about z", about_z), ("quarter turn", quarter), ("turned over", over)] {
        let v = stock.view(&frame);
        let up = frame.inverse();
        for (lo, hi) in [(12.0, 17.5), (16.0, 19.0), (15.0, 15.0), (0.5, 0.5), (19.99, 30.0)] {
            let (a, b) = (up.point(Vec3::new(0.0, 0.0, lo)).z, up.point(Vec3::new(0.0, 0.0, hi)).z);
            for tol in [0.5, 0.13] {
                let plain = v.section_between_with(a.min(b), a.max(b), tol, false).unwrap();
                for cores in [1, 4] {
                    let quick = with_threads(cores, || v.section_between_with(a.min(b), a.max(b), tol, true)).unwrap();
                    assert!(quick == plain, "{name}, band {lo}..{hi}, squares of {tol}, {cores} cores: the quick section is not the plain one");
                }
                assert_eq!(v.section_between(a.min(b), a.max(b), tol).unwrap(), plain);
            }
        }
    }
}

/// A section by the stock's own columns holds just the material: in a view square on the stock,
/// turned a quarter or turned over, a point is in it when its column has material in the band.
/// Turned any other way there is none.
#[test]
fn a_section_of_columns_is_the_columns_themselves() {
    use solidcraft_cam_par::with_threads;
    let stock = run_box(&slot("op", 12.0, 15.0), &flat(10.0), 0.4, StockModel::Conservative);
    let at = Vec3::new(20.0, 15.0, 10.0);
    let v = Vec3::new;
    let mut views = vec![Rigid3::IDENTITY];
    // Each quarter turn, right side up and flipped.
    let quarters = [v(1.0, 0.0, 0.0), v(0.0, 1.0, 0.0), v(-1.0, 0.0, 0.0), v(0.0, -1.0, 0.0)];
    for (k, x) in quarters.iter().enumerate() {
        for turn in [1, 3] {
            views.push(Rigid3::frame(at, *x, quarters[(k + turn) % 4]).unwrap());
        }
    }
    // A quarter turn worked out from an angle.
    views.push(Rigid3::frame(at, v((PI / 2.0).cos(), 1.0, 0.0), v(-1.0, (PI / 2.0).cos(), 0.0)).unwrap());
    // What the slot, 10 wide with its floor at 15, really leaves of the block.
    let left = |p: Vec3, z: [f64; 2]| {
        (0.0..=40.0).contains(&p.x) && (0.0..=30.0).contains(&p.y) && ((p.y - 12.0).abs() >= 5.0 || z[0] <= 15.0) && z[0] <= 20.0
    };
    for (k, frame) in views.iter().enumerate() {
        let view = stock.view(frame);
        assert!(view.square_on(), "{k}");
        let up = frame.inverse();
        for (lo, hi) in [(16.0, 19.0), (12.0, 14.0), (17.0, 17.0)] {
            let (a, b) = (up.point(v(0.0, 0.0, lo)).z, up.point(v(0.0, 0.0, hi)).z);
            let section = || view.section_of_columns(a.min(b), a.max(b)).unwrap().unwrap();
            let one = with_threads(1, section);
            assert!(one == with_threads(4, section), "{k}: another answer on 4 cores");
            let sampled = view.section_between(a.min(b), a.max(b), 0.13).unwrap();
            for i in 0..47 {
                for j in 0..43 {
                    let p = v(-3.1 + 0.977 * f64::from(i), -2.03 + 0.813 * f64::from(j), lo);
                    let q = up.point(p);
                    let is = in_regions(&one, q.x, q.y);
                    assert_eq!(is, stock.dexels.contains(p), "view {k}, band {lo}..{hi}, {p:?}");
                    assert!(is || !left(p, [lo, hi]), "view {k}, band {lo}..{hi}: real stock left out at {p:?}");
                    assert!(!is || in_regions(&sampled, q.x, q.y), "view {k}: more than the sampled section, {p:?}");
                }
            }
        }
        assert!(view.section_of_columns(5.0, 4.0).is_err() && view.section_of_columns(f64::NAN, 4.0).is_err());
    }
    // Any other view is sampled: turned or tilted, by a tenth of a degree too, and a tool along
    // the stock's own X or Y.
    let (sin, cos) = (PI / 1800.0).sin_cos();
    for (x, y) in [
        (v(0.8, 0.6, 0.0), v(-0.6, 0.8, 0.0)),
        (v(cos, sin, 0.0), v(-sin, cos, 0.0)),
        (v(1.0, 0.0, 0.0), v(0.0, cos, sin)),
        (v(1.0, 0.0, 0.0), v(0.0, 0.0, 1.0)),
        (v(0.0, 1.0, 0.0), v(0.0, 0.0, 1.0)),
    ] {
        let view = Rigid3::frame(at, x, y).unwrap();
        assert!(!stock.view(&view).square_on());
        assert_eq!(stock.view(&view).section_of_columns(1.0, 2.0), Ok(None));
    }
}

/// A flipped setup looks straight up the stock's Z: its columns stand along the view all the
/// same, so a Conservative stock reads as tight as straight down (half a cell across, nothing
/// along), not grown as for a tilted view (a cell and a half across, a cell along). With the
/// tilted growth a flipped rest roughing saw every wall the first side cut as uncut and went
/// round them all again (a shop part, 2026-12-22).
#[test]
fn a_flipped_view_reads_the_stock_as_tight_as_straight_down() {
    let mut s = block();
    simulate(&slot("op", 20.0, 15.0), &flat(10.0), &mut s, &SimOptions::default()).unwrap();
    let stock = InProcessStock { dexels: s, frame: Rigid3::IDENTITY };
    // Flipped about X through (50, 20, 10): view (x, y, z) is design (50 + x, 20 − y, 10 − z).
    let over = Rigid3::frame(Vec3::new(50.0, 20.0, 10.0), Vec3::new(1.0, 0.0, 0.0), Vec3::new(0.0, -1.0, 0.0)).unwrap();
    for (name, frame) in [("straight down", Rigid3::IDENTITY), ("flipped", over)] {
        let v = stock.view(&frame);
        let up = frame.inverse();
        let z = up.point(Vec3::new(0.0, 0.0, 17.5)).z;
        let sec = v.section_at(z, 0.1).unwrap();
        // The slot's wall is at y = 15 (to the grid: the last column cut is centred at 15.25):
        // material at 14.5 is in, a point 0.6 into the slot is out (half a cell and a square of
        // 0.1 reach under 0.4; a cell and a half reached 0.75).
        let wall = up.point(Vec3::new(50.0, 14.5, 17.5));
        let gap = up.point(Vec3::new(50.0, 15.6, 17.5));
        assert!(in_regions(&sec, wall.x, wall.y), "{name}: the wall's material is in");
        assert!(!in_regions(&sec, gap.x, gap.y), "{name}: 0.6 into the slot is out");
        // The far side of the stock along the view's Z is exact: the block's top straight down,
        // its bottom (design z 0, view z 10) flipped.
        let t = v.top().unwrap();
        assert!(near(t, 10.0, 1e-6) || name == "straight down", "{name}: top {t}");
        assert!(near(t, 20.0, 1e-6) || name == "flipped", "{name}: top {t}");
    }
}

/// A flipped view a hair (under 1e-12) off straight up the stock's Z is not read the quick way
/// but gets the same tight growth: its section still holds every column with material in the
/// band, out to the corners of its square. (Beside the material the two ways may differ by a
/// sample square, where a square and a column share an edge and rounding decides.)
#[test]
fn a_view_a_hair_off_flipped_still_holds_all_the_material() {
    let mut s = block();
    simulate(&slot("op", 20.0, 15.0), &flat(10.0), &mut s, &SimOptions::default()).unwrap();
    let stock = InProcessStock { dexels: s, frame: Rigid3::IDENTITY };
    let at = Vec3::new(50.0, 20.0, 10.0);
    let mut held = 0;
    for off in [5e-13, -5e-13, 9e-13] {
        let hair = Rigid3::frame(at, Vec3::X, Vec3::new(0.0, -1.0, off)).unwrap();
        assert!(hair.z != Vec3::new(0.0, 0.0, -1.0) && (hair.z + Vec3::Z).len() < 1e-12, "{:?}", hair.z);
        let (v, up) = (stock.view(&hair), hair.inverse());
        // Design heights: through the slot, over its floor (15), under it, up to the top.
        for (lo, hi) in [(16.0_f64, 17.5_f64), (12.0, 17.5), (15.0, 15.0), (19.99, 20.0), (0.0, 0.5)] {
            for tol in [0.5, 0.13] {
                let sec = v.section_between(10.0 - hi, 10.0 - lo, tol).unwrap();
                let (nx, ny) = stock.dexels.dims();
                for j in 0..ny {
                    for i in 0..nx {
                        let (cx, cy) = stock.dexels.center(i, j);
                        let solid = stock.dexels.column(i, j).iter().any(|&(a, b)| a < hi.max(lo + 1e-6) && b > lo);
                        if !solid {
                            continue;
                        }
                        for (dx, dy) in [(0.0, 0.0), (-0.249, -0.249), (0.249, -0.249), (-0.249, 0.249), (0.249, 0.249)] {
                            let q = up.point(Vec3::new(cx + dx, cy + dy, lo));
                            assert!(in_regions(&sec, q.x, q.y), "off {off}, band {lo}..{hi}, squares of {tol}: material at ({cx}, {cy}) is out");
                            held += 1;
                        }
                    }
                }
            }
        }
    }
    assert!(held > 100_000, "{held}");
}

#[test]
fn a_band_section_holds_the_material_at_every_height_in_it() {
    // The block with a slot cut down to 15 (its middle at x 50, y 20): from 12 to 17.5 the slot's
    // middle has material under it (12..15); from 16 to 19 it is air.
    let mut s = block();
    simulate(&slot("op", 20.0, 15.0), &flat(10.0), &mut s, &SimOptions::default()).unwrap();
    let stock = InProcessStock { dexels: s, frame: Rigid3::IDENTITY };
    let (c, sn) = ((PI / 6.0).cos(), (PI / 6.0).sin());
    let turned = Rigid3::frame(Vec3::new(50.0, 20.0, 10.0), Vec3::new(c, sn, 0.0), Vec3::new(sn, -c, 0.0)).unwrap();
    for frame in [Rigid3::IDENTITY, turned] {
        let v = stock.view(&frame);
        let up = frame.inverse();
        for (lo, hi, slot_full) in [(12.0, 17.5, true), (16.0, 19.0, false)] {
            // The band in the view (flipped frames turn it over).
            let (a, b) = (up.point(Vec3::new(0.0, 0.0, lo)).z, up.point(Vec3::new(0.0, 0.0, hi)).z);
            let sec = v.section_between(a.min(b), a.max(b), 0.5).unwrap();
            for k in 0..=11 {
                let zs = lo + (hi - lo) * k as f64 / 11.0;
                for i in 0..=100 {
                    for j in 0..=40 {
                        let p = Vec3::new(i as f64, j as f64, zs);
                        if stock.dexels.contains(p) {
                            let q = up.point(p);
                            assert!(in_regions(&sec, q.x, q.y), "material at {p:?} outside the band {lo}..{hi}");
                        }
                    }
                }
            }
            let gap = up.point(Vec3::new(50.0, 20.0, lo));
            assert_eq!(in_regions(&sec, gap.x, gap.y), slot_full, "slot middle in the band {lo}..{hi}");
        }
        // One height is the band from it to itself.
        assert_eq!(v.section_between(5.0, 5.0, 0.5).unwrap(), v.section_at(5.0, 0.5).unwrap());
        assert!(v.section_between(6.0, 5.0, 0.5).is_err());
        assert!(v.section_between(f64::NAN, 5.0, 0.5).is_err());
    }
}

/// A wall a tilted tool cut shows no thicker than the skin the stock says it may, however tall the
/// band it is read over: the band leans in the stock's frame, and taken whole it showed the wall
/// thicker by that lean, so rest roughing went round every finished wall again.
#[test]
fn a_tall_band_in_a_tilted_view_shows_a_cut_wall_no_thicker_than_its_skin() {
    // Read from three cells up, so the slot's floor is under it.
    let (cell, tol, low) = (0.2, 0.05, 0.6);
    for degrees in [10.0_f64, 35.0] {
        let (sin, cos) = degrees.to_radians().sin_cos();
        // The view's Z is the tool's, its origin the block's middle.
        let frame = Rigid3::frame(Vec3::new(20.0, 15.0, 14.0), Vec3::X, Vec3::new(0.0, cos, -sin)).unwrap();
        // A slot 10 wide along the view's X, its floor at the view's 0.
        let mut slot = path(
            [[-30.0, 0.0, 30.0], [-30.0, 0.0, 0.0], [30.0, 0.0, 0.0], [30.0, 0.0, 30.0]]
                .map(|[x, y, z]| {
                    let p = frame.point(Vec3::new(x, y, z));
                    Move { axis: [0.0, sin, cos], ..line([p.x, p.y, p.z]) }
                })
                .to_vec(),
        );
        slot.moves[0].kind = MoveKind::Rapid;
        let stock = run_box(&slot, &flat(10.0), cell, StockModel::Conservative);
        let bound = conservative_skin(cell, false).across + 2.0 * tol;
        for tall in [0.5, 2.0, 3.5] {
            let section = stock.view(&frame).section_between(low, low + tall, tol).unwrap();
            for x in [-8.0, 0.3, 7.1] {
                for k in 0..200 {
                    let y = -7.0 + 0.07 * f64::from(k);
                    let real = (0..=20).any(|n| {
                        let p = frame.point(Vec3::new(x, y, low + tall * f64::from(n) / 20.0));
                        y.abs() >= 5.0 && (0.0..=30.0).contains(&p.y) && (0.0..=20.0).contains(&p.z)
                    });
                    let shown = in_regions(&section, x, y);
                    assert!(shown || !real, "{degrees} over, {tall} tall: real stock at y {y} left out");
                    assert!(!shown || y.abs() > 5.0 - bound, "{degrees} over, {tall} tall: shown at y {y}, over {bound} from the wall");
                }
            }
        }
    }
}

#[test]
fn a_body_becomes_stock_and_runs_stop_when_cancelled() {
    // A cylinder body of radius 20, 30 tall, as the stock of a setup whose WCS is the design's.
    let bar = CylinderSolid { center: Vec2::new(0.0, 0.0), radius: 20.0, z_min: 0.0, z_max: 30.0 };
    let s = setup("op1", [0.0; 3], [1.0, 0.0, 0.0], Z, SetupStockKind::Body { body: "bar".into(), also: Vec::new(), tenon: None });
    let tool = flat(10.0);
    let (a, b) = (slot("a", 0.0, 25.0), slot("b", 0.0, 20.0));
    let runs = [SetupRun { setup: &s, operations: vec![OperationRun { toolpath: &a, tool: &tool }, OperationRun { toolpath: &b, tool: &tool }] }];
    let opts = ProcessOptions { cell: Some(0.5), ..ProcessOptions::default() };
    let p = process::run(&runs, &[("bar", &bar)], &opts, &|| false).unwrap();
    let v = p.start("op1").unwrap().volume();
    assert!(near(v, PI * 400.0 * 30.0, 0.01 * PI * 400.0 * 30.0), "{v}");
    // Cancelled after one operation: the first is there, the second is not, and it says so. (On a
    // box: reading a body asks for the stop too, as often as it takes.)
    let mut boxed = s.clone();
    boxed.stock = SetupStockKind::Box { min: [-20.0, -20.0, 0.0], max: [20.0, 20.0, 30.0], tenon: None };
    let whole = process::run(&[SetupRun { setup: &boxed, operations: runs[0].operations.clone() }], &[], &opts, &|| false).unwrap();
    // The stop is asked for by the clock inside a toolpath, so how often it is differs from run to
    // run: the second one is far longer than the first, never done before the stop comes in it.
    let mut moves = vec![rapid([-30.0, 0.0, 40.0])];
    for lap in 0..4000 {
        for row in 0..20 {
            let (y, z) = (2.0 * f64::from(row) - 20.0, 30.0 - 0.005 * f64::from(lap));
            let x = if row % 2 == 0 { 30.0 } else { -30.0 };
            moves.extend([line([-x, y, z]), line([x, y, z])]);
        }
    }
    let long = Toolpath { operation: "b".into(), ..path(moves) };
    let runs_boxed = [SetupRun { setup: &boxed, operations: vec![runs[0].operations[0], OperationRun { toolpath: &long, tool: &tool }] }];
    let mut one_done = 0;
    for n in 0.. {
        let calls = std::cell::Cell::new(0);
        let stop = || {
            calls.set(calls.get() + 1);
            calls.get() > n
        };
        let p = process::run(&runs_boxed, &[], &opts, &stop).unwrap();
        // Stopped inside a toolpath or between two, no stock cut part way is ever given.
        assert!(!p.complete && p.after("op1", "b").is_none(), "stopped at {n}");
        if let Some(a) = p.after("op1", "a") {
            assert!(a == whole.after("op1", "a").unwrap(), "stopped at {n}");
            one_done += 1;
        }
        if one_done == 3 {
            break;
        }
    }
    // A stock of several bodies is found by all their names, never by the first alone.
    let mut several = s.clone();
    several.stock = SetupStockKind::Body { body: "bar".into(), also: vec!["tab".into()], tenon: None };
    let runs_several = [SetupRun { setup: &several, operations: vec![] }];
    let p = process::run(&runs_several, &[("bar", &bar)], &opts, &|| false).unwrap();
    assert!(p.start("op1").is_none(), "{:?}", p.not_run);
    let p = process::run(&runs_several, &[("bar\ntab", &bar)], &opts, &|| false).unwrap();
    assert!(p.start("op1").is_some());
    // A body with no solid, and stock from a setup that has not run, do not stop the run: each
    // setup is listed as not run, by name, and the run goes to the end (George's rule).
    let later = setup("op0", [0.0; 3], [1.0, 0.0, 0.0], Z, SetupStockKind::FromSetup { setup: "op1".into(), cuts: Vec::new(), tenon: None });
    let both = [runs[0].clone(), SetupRun { setup: &later, operations: vec![] }];
    let p = process::run(&both, &[], &opts, &|| false).unwrap();
    assert!(p.complete && p.setups.is_empty(), "{:?}", p.not_run);
    assert_eq!(p.not_run.iter().map(|n| n.setup.as_str()).collect::<Vec<_>>(), ["op1", "op0"]);
    assert!(p.not_run[0].why.contains("op1") && p.not_run[0].why.contains("bar"), "{}", p.not_run[0].why);
    assert!(p.not_run[1].why.contains("op1, which could not be simulated"), "{}", p.not_run[1].why);
    let p = process::run(&[SetupRun { setup: &later, operations: vec![] }], &[], &opts, &|| false).unwrap();
    assert!(p.complete && p.not_run.len() == 1 && p.not_run[0].why.contains("does not run before it"), "{:?}", p.not_run);
    // A setup after one that could not run still runs.
    let p = process::run(&[SetupRun { setup: &later, operations: vec![] }, runs[0].clone()], &[("bar", &bar)], &opts, &|| false).unwrap();
    assert!(p.not_run.len() == 1 && p.after("op1", "b").is_some(), "{:?}", p.not_run);
}

#[test]
fn the_height_at_a_point_is_over_the_material_and_close_to_it() {
    let mut s = block();
    simulate(&slot("op", 20.0, 15.0), &flat(10.0), &mut s, &SimOptions::default()).unwrap();
    let stock = InProcessStock { dexels: s, frame: Rigid3::IDENTITY };
    let v = stock.view(&Rigid3::IDENTITY);
    // Beside the slot: the block's top 20, grown by a cell; in its middle (5 from its sides):
    // its floor 15; off the block, beyond the growth: nothing.
    let t = v.top_at(50.0, 5.0).unwrap().unwrap();
    assert!((20.0..=20.5 + 1e-9).contains(&t), "{t}");
    let t = v.top_at(50.0, 20.0).unwrap().unwrap();
    assert!((15.0..=15.5 + 1e-9).contains(&t), "{t}");
    assert_eq!(v.top_at(50.0, -3.0).unwrap(), None);
    // Over a tool's disc: a small one in the slot's middle still sees its floor, one reaching
    // past the slot's sides sees the block's top; a bad radius is refused.
    let t = v.top_near(50.0, 20.0, 1.0).unwrap().unwrap();
    assert!((15.0..=15.5 + 1e-9).contains(&t), "{t}");
    let t = v.top_near(50.0, 20.0, 6.0).unwrap().unwrap();
    assert!((20.0..=20.5 + 1e-9).contains(&t), "{t}");
    assert!(v.top_near(50.0, -3.0, 4.0).unwrap().is_some());
    // The read is the tool's disc, not its bounding square: the block's corner (0, 0) is 4.24
    // from (−3, −3), so a 4 radius misses it and a 4.3 one sees it.
    assert_eq!(v.top_near(-3.0, -3.0, 4.0).unwrap(), None);
    assert!(v.top_near(-3.0, -3.0, 4.3).unwrap().is_some());
    assert!(v.top_near(50.0, 20.0, f64::NAN).is_err() && v.top_near(50.0, 20.0, -1.0).is_err());
    // Flipped (seen from below, z = −z): the block's bottom at 0 is the top, at 0.
    let flip = Rigid3::frame(Vec3::ZERO, Vec3::new(1.0, 0.0, 0.0), Vec3::new(0.0, -1.0, 0.0)).unwrap();
    let t = stock.view(&flip).top_at(50.0, -5.0).unwrap().unwrap();
    assert!((0.0..=0.5 + 1e-9).contains(&t), "{t}");
    // Every column's top is under the answer at its centre.
    for i in (0..200).step_by(7) {
        for j in 0..80 {
            let (x, y) = stock.dexels.center(i, j);
            if let Some(&(_, b)) = stock.dexels.column(i, j).last() {
                assert!(v.top_at(x, y).unwrap().unwrap() >= b);
            }
        }
    }
}

#[test]
fn a_tilted_view_reads_the_highest_material_near_its_line() {
    let mut s = block();
    simulate(&slot("op", 20.0, 15.0), &flat(10.0), &mut s, &SimOptions::default()).unwrap();
    let stock = InProcessStock { dexels: s, frame: Rigid3::IDENTITY };
    let cell = stock.dexels.cell();
    // Tilted 22° and 37° about X (a 3+2 setup), its origin over the block; then 90°, onto the
    // front and the back (a tilted part's side cuts, 2026-12-23: not read at all, so every plunge fed from
    // the raw stock's top), a hair off 90°, and 90° onto a corner.
    let turned = [(0.375f64, 0.927f64, 0.0f64), (0.6, 0.8, 0.0), (1.0, 0.0, 0.0), (-1.0, 0.0, 0.0), (1.0, 1e-7, 0.0), (1.0, 0.0, 0.6)];
    for (sin, cos, round) in turned {
        let n = (sin * sin + cos * cos).sqrt();
        let (sin, cos) = (sin / n, cos / n);
        let along = Vec3::new((1.0 - round * round).sqrt(), round, 0.0);
        let frame = Rigid3::frame(Vec3::new(50.0, 20.0, 30.0), along, Vec3::new(-round * cos, along.x * cos, sin)).unwrap();
        let v = stock.view(&frame);
        let zs = frame.vector(Vec3::Z);
        let (xs, ys) = (frame.vector(Vec3::X), frame.vector(Vec3::Y));
        for (x, y, r) in [(0.0, 0.0, 0.0), (0.0, 0.0, 3.0), (10.0, -5.0, 5.0), (-30.0, 8.0, 2.0), (0.0, 40.0, 3.0), (200.0, 0.0, 3.0), (5.0, -12.0, 3.0), (-20.0, -17.0, 2.0), (12.0, 13.0, 4.0)] {
            let got = v.top_near(x, y, r).unwrap();
            // The highest material point found by sampling within `rr` of the line.
            let o = frame.point(Vec3::new(x, y, 0.0));
            let sampled = |rr: f64| {
                let mut seen: Option<f64> = None;
                for k in 0..=2400 {
                    let t = -60.0 + 0.05 * k as f64;
                    for a in 0..48 {
                        let ang = a as f64 * std::f64::consts::PI / 24.0;
                        for f in [0.0, 0.25, 0.5, 0.75, 0.9, 1.0] {
                            let q = o + zs * t + xs * (f * rr * ang.cos()) + ys * (f * rr * ang.sin());
                            if stock.dexels.contains(q) {
                                seen = Some(seen.map_or(t, |b: f64| b.max(t)));
                            }
                        }
                    }
                }
                seen
            };
            // Under no material within r; over none further than r and a cell (sampling misses a
            // corner the disc only grazes), and its square's corner.
            let (seen, wider) = (sampled(r), sampled(r + 2.0 * cell));
            match (got, seen) {
                (None, None) => {}
                (Some(g), Some(t)) => {
                    assert!(g >= t - 0.05, "{sin}: {x},{y},{r}: read {g} under material at {t}");
                    let w = wider.unwrap_or(t);
                    assert!(g <= w + cell + 0.05, "{sin}: {x},{y},{r}: read {g}, material within a cell more only to {w}");
                }
                (Some(g), None) => assert!(wider.is_some(), "{sin}: {x},{y},{r}: read {g}, no material near"),
                (None, Some(t)) => panic!("{sin}: {x},{y},{r}: nothing read, material at {t}"),
            }
        }
    }
}

#[test]
fn eroded_flutes_are_the_tools_exact_inward_offset() {
    let d = 1.0;
    // A flat end mill 10 across: radius 4 from 1 up the axis to 1 below the flute top (20).
    let c = Cutter::eroded_flutes(&flat(10.0), d).unwrap().unwrap();
    assert!(c.pieces().iter().all(|(k, _)| *k == ToolPart::Flutes));
    assert!(near(c.flute_radius_at(1.0), 4.0, 1e-12) && near(c.flute_radius_at(19.0), 4.0, 1e-12));
    assert!(near(c.flute_bottom(0.0).unwrap(), 1.0, 1e-12) && near(c.flute_length(), 19.0, 1e-12));
    // A ball 10 across: radius 4 about the same centre (5 up), so its tip is 1 up.
    let ball = tool(ToolKind::BallEndMill, 10.0, 5.0, 20.0, 30.0, 10.0);
    let c = Cutter::eroded_flutes(&ball, d).unwrap().unwrap();
    assert!(near(c.flute_bottom(0.0).unwrap(), 1.0, 1e-12) && near(c.flute_radius_at(5.0), 4.0, 1e-12));
    assert!(near(c.flute_radius_at(3.0), (16.0_f64 - 4.0).sqrt(), 1e-9));
    // A bull nose 10 across with a 2 corner: radius 4, corner 1 (centre circle unchanged at
    // radius 3, height 2), tip 1 up; its flat is radius 3.
    let bull = tool(ToolKind::BullNoseEndMill, 10.0, 2.0, 20.0, 30.0, 10.0);
    let c = Cutter::eroded_flutes(&bull, d).unwrap().unwrap();
    assert!(near(c.flute_bottom(0.0).unwrap(), 1.0, 1e-12) && near(c.flute_bottom(3.0).unwrap(), 1.0, 1e-9));
    assert!(near(c.flute_radius_at(2.0), 4.0, 2e-3) && near(c.flute_radius_at(5.0), 4.0, 1e-12));
    // A corner smaller than the erosion leaves a sharp flat end.
    let small = tool(ToolKind::BullNoseEndMill, 10.0, 0.5, 20.0, 30.0, 10.0);
    let c = Cutter::eroded_flutes(&small, d).unwrap().unwrap();
    assert!(near(c.flute_bottom(3.999).unwrap(), 1.0, 1e-12));
    // A 90° spot drill 10 across: the cone moves up by 1 / sin 45° and keeps its angle.
    let mut spot = tool(ToolKind::SpotDrill, 10.0, 0.0, 20.0, 30.0, 10.0);
    spot.tip_angle = Some(PI / 2.0);
    let c = Cutter::eroded_flutes(&spot, d).unwrap().unwrap();
    let s = 2.0_f64.sqrt();
    assert!(near(c.flute_bottom(0.0).unwrap(), s, 1e-12) && near(c.flute_radius_at(s + 2.0), 2.0, 1e-12));
    assert!(near(c.flute_radius_at(15.0), 4.0, 1e-12));
    // The same with a flat 4 across at its tip: 1 up, narrower by tan 22.5°, the side in by 1.
    let mut blunt = spot.clone();
    blunt.tip_diameter = Some(4.0);
    let c = Cutter::eroded_flutes(&blunt, d).unwrap().unwrap();
    let left = 2.0 - (s - 1.0);
    assert!(near(c.flute_bottom(left - 1e-9).unwrap(), 1.0, 1e-12) && near(c.flute_radius_at(2.0), left + 1.0, 1e-12));
    // One the erosion takes whole comes to a point, where its two sides meet.
    let mut nick = spot.clone();
    nick.tip_diameter = Some(0.4);
    let c = Cutter::eroded_flutes(&nick, d).unwrap().unwrap();
    assert!(near(c.flute_bottom(0.0).unwrap(), s - 0.2, 1e-12) && near(c.flute_radius_at(s + 1.8), 2.0, 1e-12));
    // Every point of an eroded tool is at least δ inside the tool: its surface at a radius ρ and
    // height h, pushed out by δ, is still within the whole flutes.
    for t in [&bull, &spot, &blunt, &nick] {
        let full = Cutter::from_tool(t).unwrap();
        let e = Cutter::eroded_flutes(t, d).unwrap().unwrap();
        let bottom = e.flute_bottom(0.0).unwrap();
        for k in 0..=200 {
            let h = bottom + (19.0 - bottom) * k as f64 / 200.0;
            let rho = e.flute_radius_at(h);
            for m in 0..=16 {
                let a = PI * m as f64 / 16.0;
                let (ph, pr) = (h + d * a.cos(), rho + d * a.sin());
                assert!(pr <= full.flute_radius_at(ph) + 2e-3, "h {h} angle {a}: {pr} vs {}", full.flute_radius_at(ph));
            }
        }
    }
    // Nothing left.
    assert!(Cutter::eroded_flutes(&flat(1.5), d).unwrap().is_none());
    assert!(Cutter::eroded_flutes(&flat(10.0), f64::NAN).is_err());
}

#[test]
fn a_flat_at_a_chamfer_mills_tip_is_drawn_and_none_or_zero_is_a_sharp_point() {
    let sharp = chamfer_mill();
    let mut t = sharp.clone();
    t.tip_diameter = Some(0.0);
    assert_eq!(Cutter::from_tool(&t).unwrap().pieces(), Cutter::from_tool(&sharp).unwrap().pieces());
    assert_eq!(Cutter::eroded_flutes(&t, 0.5).unwrap().unwrap().pieces(), Cutter::eroded_flutes(&sharp, 0.5).unwrap().unwrap().pieces());
    // 0.020 in: 0.254 wide at the tip, and as much wider than the sharp one up to the full diameter.
    t.tip_diameter = Some(0.508);
    let c = Cutter::from_tool(&t).unwrap();
    assert!(near(c.flute_radius_at(0.0), 0.254, 1e-12) && near(c.flute_radius_at(1.0), 1.254, 1e-12));
    assert!(near(c.flute_radius_at(3.0), 3.175, 1e-12));
    // Past the flutes' own diameter (no saved tool has it) it is a cylinder, never wider.
    t.tip_diameter = Some(50.0);
    let c = Cutter::from_tool(&t).unwrap();
    assert!(near(c.flute_radius_at(0.0), 3.175, 1e-12) && near(c.flute_radius_at(5.0), 3.175, 1e-12));
    // A center drill's is its pilot, which goes ahead of the cone: no flat, or more stock would go
    // than the tool cuts.
    t.kind = ToolKind::CenterDrill;
    t.tip_diameter = Some(0.508);
    let sharp = Tool { tip_diameter: None, ..t.clone() };
    assert_eq!(Cutter::from_tool(&t).unwrap().pieces(), Cutter::from_tool(&sharp).unwrap().pieces());
    assert_eq!(Cutter::eroded_flutes(&t, 0.5).unwrap().unwrap().pieces(), Cutter::eroded_flutes(&sharp, 0.5).unwrap().unwrap().pieces());
}

/// Two 10 mm slots 10 deep along X leave a fin 0.4 thick (y 20.55 to 20.95) between them, which
/// no column centre of a 1 mm grid falls in.
fn fin_runs(model: StockModel) -> ProcessStock {
    let opts = ProcessOptions { cell: Some(1.0), model, ..ProcessOptions::default() };
    let s = setup("op1", [0.0; 3], [1.0, 0.0, 0.0], Z, SetupStockKind::Box { min: [0.0; 3], max: [100.0, 40.0, 20.0], tenon: None });
    let (a, b) = (slot("a", 15.55, 10.0), slot("b", 25.95, 10.0));
    let tool = flat(10.0);
    let ops = vec![OperationRun { toolpath: &a, tool: &tool }, OperationRun { toolpath: &b, tool: &tool }];
    process::run(&[SetupRun { setup: &s, operations: ops }], &[], &opts, &|| false).unwrap()
}

#[test]
fn a_fin_thinner_than_a_cell_is_kept_by_the_conservative_stock() {
    let real = |y: f64, z: f64| z < 10.0 || !((10.55..=20.55).contains(&y) || (20.95..=30.95).contains(&y));
    // The centre copy loses the fin: no column centre is in it, and the columns either side
    // are cut, so even the grown section misses it.
    let centre = fin_runs(StockModel::Centre);
    let v = centre.after_setup("op1").unwrap().view(&Rigid3::IDENTITY);
    assert!(!in_regions(&v.section_at(15.0, 0.5).unwrap(), 50.0, 20.75));
    // The conservative copy keeps it, keeps every point of the real material, and still shows
    // the slots open.
    let cons = fin_runs(StockModel::Conservative);
    let end = cons.after_setup("op1").unwrap();
    let v = end.view(&Rigid3::IDENTITY);
    let sec = v.section_at(15.0, 0.5).unwrap();
    assert!(in_regions(&sec, 50.0, 20.75), "the fin is in the conservative section");
    assert!(!in_regions(&sec, 50.0, 15.55) && !in_regions(&sec, 50.0, 25.95), "the slots stay open");
    let mut checked = 0;
    for i in 0..=330 {
        let x = 0.05 + 0.3 * i as f64;
        for j in 0..=130 {
            let y = 0.05 + 0.307 * j as f64;
            for k in 0..=27 {
                let z = 0.05 + 0.7 * k as f64;
                let off = |a: f64, b: f64| (a - b).abs() < 1e-6;
                if off(y, 10.55) || off(y, 20.55) || off(y, 20.95) || off(y, 30.95) || off(z, 10.0) || !real(y, z) {
                    continue;
                }
                checked += 1;
                assert!(v.contains(Vec3::new(x, y, z)), "real material at ({x}, {y}, {z}) is missing");
            }
        }
    }
    assert!(checked > 500_000, "{checked}");
    // It keeps more than the real 60 000 mm³ (80 000 less two 100 × 10 × 10 slots), and not
    // much more: about a cell on each of the four walls and δ on the two floors.
    let vol = end.volume();
    let centre_vol = centre.after_setup("op1").unwrap().volume();
    assert!(vol >= 60_000.0 && vol >= centre_vol, "{vol} {centre_vol}");
    assert!(vol < 60_000.0 + 4.0 * 1000.0 + 2.0 * 1000.0, "{vol}");
    // The findings are still made, with the whole tool.
    assert!(cons.operation("op1", "b").unwrap().report.is_ok());
}

#[test]
fn compensation_markers_are_skipped_but_must_be_well_placed() {
    use solidcraft_cam_model::CompSide;
    let mk = |side| Move { kind: MoveKind::Compensation { side }, to: [99.0; 3], axis: [0.0; 3], feed: 0.0, role: Default::default() };
    let lin = |x: f64| Move { kind: MoveKind::Linear, to: [x, 0.0, 0.0], axis: [0.0, 0.0, 1.0], feed: 100.0, role: Default::default() };
    // The markers' own points mean nothing: the spans are the lines alone.
    let good = path(vec![lin(0.0), mk(Some(CompSide::Left)), lin(5.0), lin(10.0), mk(None), lin(15.0)]);
    let s = motion::spans(&good, None, 0.01).unwrap();
    assert_eq!(s.len(), 3, "{s:?}");
    assert!(s.iter().all(|s| s.from.y == 0.0 && s.to.y == 0.0), "{s:?}");
    let lone = path(vec![lin(0.0), mk(None), lin(5.0)]);
    assert!(motion::spans(&lone, None, 0.01).is_err());
}

/// The widest radius any piece of `c` has at height `h` (0 outside the tool).
fn radius_of(c: &Cutter, h: f64) -> f64 {
    c.pieces().iter().filter(|(_, p)| p.h_range().0 <= h && h <= p.h_range().1).map(|(_, p)| p.radius_at(h)).fold(0.0, f64::max)
}

#[test]
fn a_shrunk_tool_moves_each_side_in_and_keeps_the_holder_full_size() {
    let d = 1.0;
    let mut t = flat(10.0);
    t.holder = Some(Holder {
        description: "h".into(),
        product_id: None,
        segments: vec![HolderSegment { height: 10.0, lower_diameter: 30.0, upper_diameter: 40.0 }],
    });
    let full = Cutter::from_tool(&t).unwrap();
    let c = full.shrunk(d, |k| k != ToolPart::Holder).unwrap();
    // Flutes 0..20 and shank 20..30, radius 5, become radius 4 from 1 up the axis; the holder
    // (30..40, radius 15 to 20) is the same piece.
    assert!(near(c.flute_bottom(0.0).unwrap(), 1.0, 1e-12) && near(c.flute_radius_at(10.0), 4.0, 1e-12));
    assert!(c.pieces().iter().any(|(k, p)| *k == ToolPart::Shank && near(p.radius_at(25.0), 4.0, 1e-12) && near(p.h_range().1, 30.0, 1e-12)));
    let holder = |c: &Cutter| c.pieces().iter().filter(|(k, _)| *k == ToolPart::Holder).map(|(_, p)| *p).collect::<Vec<_>>();
    assert_eq!(holder(&c), holder(&full));
    // With no holder the shank is the top, which comes down by δ (30 → 29).
    let c = Cutter::from_tool(&flat(10.0)).unwrap().shrunk(d, |_| true).unwrap();
    assert!(near(c.length(), 29.0, 1e-12));
    // A ball: radius 4 about the same centre (5 up). A 90° spot drill: the side moves in by
    // 1 / cos 45° = √2 at each height, so the point is √2 up and the angle is kept.
    let ball = tool(ToolKind::BallEndMill, 10.0, 5.0, 20.0, 30.0, 10.0);
    let c = Cutter::from_tool(&ball).unwrap().shrunk(d, |_| true).unwrap();
    assert!(near(c.flute_bottom(0.0).unwrap(), 1.0, 1e-12) && near(c.flute_radius_at(5.0), 4.0, 1e-12));
    let mut spot = tool(ToolKind::SpotDrill, 10.0, 0.0, 20.0, 30.0, 10.0);
    spot.tip_angle = Some(PI / 2.0);
    let c = Cutter::from_tool(&spot).unwrap().shrunk(d, |_| true).unwrap();
    let s = 2.0_f64.sqrt();
    assert!(near(c.flute_bottom(0.0).unwrap(), s, 1e-12) && near(c.flute_radius_at(s + 2.0), 2.0, 1e-12));
    assert!(Cutter::from_tool(&spot).unwrap().shrunk(-1.0, |_| true).is_err());
}

#[test]
fn every_point_a_shrink_deep_inside_the_tool_is_in_the_shrunk_tool() {
    let d = 0.75;
    let mut bull = tool(ToolKind::BullNoseEndMill, 10.0, 2.0, 20.0, 30.0, 8.0);
    bull.holder = Some(Holder {
        description: "h".into(),
        product_id: None,
        segments: vec![HolderSegment { height: 10.0, lower_diameter: 24.0, upper_diameter: 30.0 }],
    });
    let mut spot = tool(ToolKind::SpotDrill, 10.0, 0.0, 20.0, 30.0, 10.0);
    spot.tip_angle = Some(PI / 2.0);
    for t in [bull, spot, tool(ToolKind::BallEndMill, 10.0, 5.0, 20.0, 30.0, 6.0)] {
        let full = Cutter::from_tool(&t).unwrap();
        let c = full.shrunk(d, |_| true).unwrap();
        let top = full.length();
        let mut deep = 0;
        for i in 0..=400 {
            let h = top * i as f64 / 400.0;
            for j in 0..=60 {
                let rho = 16.0 * j as f64 / 60.0;
                // At least δ inside: every point of a circle a little wider than δ round it, in
                // the meridian plane (mirrored across the axis), is inside the tool.
                let inside = (0..48).all(|m| {
                    let a = 2.0 * PI * m as f64 / 48.0;
                    let (ph, pr) = (h + 1.01 * d * a.cos(), (rho + 1.01 * d * a.sin()).abs());
                    (0.0..=top).contains(&ph) && pr <= radius_of(&full, ph)
                });
                if inside {
                    deep += 1;
                    assert!(rho <= radius_of(&c, h) + 1e-9, "{:?} h {h} ρ {rho}: {}", t.kind, radius_of(&c, h));
                }
            }
        }
        assert!(deep > 1000, "{deep}");
        // And the shrunk sides lie δ inside the tool's sides, away from where pieces meet.
        for (_, p) in c.pieces() {
            let (h0, h1) = p.h_range();
            for k in 1..20 {
                let h = h0 + (h1 - h0) * k as f64 / 20.0;
                assert!(p.radius_at(h) + d <= radius_of(&full, h) + 1e-9);
            }
        }
    }
}

#[test]
fn an_overlap_is_within_the_erosion_exactly_up_to_its_depth() {
    let e = 0.5;
    for (depth, within) in [(0.4, true), (0.6, false)] {
        let mut stock = DexelStock::from_stock(&SetupStockKind::Box { min: [0.0; 3], max: [100.0, 40.0, 20.0], tenon: None }, 0.25).unwrap();
        let tp = path(vec![rapid([50.0, 20.0, 30.0]), rapid([50.0, 20.0, 20.0 - depth])]);
        let r = crate::sim::simulate_eroded(&tp, &flat(10.0), &mut stock, &SimOptions::default(), crate::sim::Erosion::round(e)).unwrap();
        let ev = r.first(|k| matches!(k, EventKind::RapidIntoStock { part: ToolPart::Flutes })).unwrap();
        assert!(near(ev.depth, depth, 1e-9) && ev.within_erosion == within, "{depth}: {ev:?}");
    }
}

/// A cut along y 20 at Z10 from outside the block (x −10) to x 50, with the flutes eroded by
/// 0.6 (a skin is left in the columns beside the cut, as Conservative stock keeps it), then
/// `after`; the stock is `height` tall.
fn cut_then(after: Vec<Move>, height: f64) -> SimReport {
    let mut stock = DexelStock::from_stock(&SetupStockKind::Box { min: [0.0; 3], max: [100.0, 40.0, height], tenon: None }, 0.5).unwrap();
    let mut moves = vec![rapid([-10.0, 20.0, height + 40.0]), rapid([-10.0, 20.0, 10.0]), line([50.0, 20.0, 10.0])];
    moves.extend(after);
    let tp = path(moves);
    crate::sim::simulate_eroded(&tp, &flat(10.0), &mut stock, &SimOptions::default(), crate::sim::Erosion::round(0.6)).unwrap()
}

fn rapids_into_stock(r: &SimReport) -> Vec<usize> {
    r.events.iter().filter(|e| matches!(e.kind, EventKind::RapidIntoStock { .. })).map(|e| e.move_index).collect()
}

#[test]
fn a_retract_straight_up_out_of_its_own_cut_checks_only_the_column_above_the_tool() {
    // Verify Vera's rule (2026-12-10): the big plate's floor retracts read as rapids into stock against
    // the skin Conservative stock keeps beside a cut. The climb below the tool's top at the start
    // is that pose's own envelope, which the cut checked.
    // 1. A cut, then straight up: nothing.
    let r = cut_then(vec![rapid([50.0, 20.0, 60.0])], 20.0);
    assert!(rapids_into_stock(&r).is_empty(), "{:?}", r.events);
    // 2. Material above the tool's top (it is 30 long, its top at 40 at the start; the stock is
    // 60 tall): the column 40..60 is in it, 20 deep. The tool has no holder, so it is its shank.
    let r = cut_then(vec![rapid([50.0, 20.0, 80.0])], 60.0);
    let e = r.first(|k| matches!(k, EventKind::RapidIntoStock { .. })).unwrap();
    assert_eq!((e.move_index, e.kind, e.within_erosion), (3, EventKind::RapidIntoStock { part: ToolPart::Shank }, false));
    assert!(near(e.depth, 20.0, 1e-9), "{}", e.depth);
    // 3. The same way up in two rapids, or three, is no more than in one: what is over the tool's
    // top is still met, by the rapid that gets there.
    let up = |z: f64| rapid([50.0, 20.0, z]);
    let r = cut_then(vec![up(15.0), up(17.0), up(60.0)], 20.0);
    assert!(rapids_into_stock(&r).is_empty(), "{:?}", r.events);
    let r = cut_then(vec![up(15.0), up(80.0)], 60.0);
    assert_eq!(rapids_into_stock(&r), vec![3, 4], "{:?}", r.events);
    let e = r.events.iter().find(|e| e.move_index == 4).unwrap();
    assert!(!e.within_erosion && e.kind == EventKind::RapidIntoStock { part: ToolPart::Shank }, "{e:?}");
    // One after a rapid that was not such a climb is checked whole.
    let r = cut_then(vec![rapid([50.01, 20.0, 15.0]), rapid([50.01, 20.0, 60.0])], 20.0);
    assert!(rapids_into_stock(&r).contains(&4), "{:?}", r.events);
    // 4. Moved 0.01 across while climbing: not straight up, checked whole.
    let r = cut_then(vec![rapid([50.01, 20.0, 60.0])], 20.0);
    assert_eq!(rapids_into_stock(&r), vec![3], "{:?}", r.events);
    // 5. A section name between the cut and the climb (2D Contour names its next depth before
    // it lifts): the tool does not move, so it is still a retract out of its own cut.
    let named = mv(MoveKind::Section { name: "depth 2".into(), finishing: false }, [50.0, 20.0, 10.0], 0.0);
    let r = cut_then(vec![named.clone(), rapid([50.0, 20.0, 60.0])], 20.0);
    assert!(rapids_into_stock(&r).is_empty(), "{:?}", r.events);
    // Also between two climbs.
    let r = cut_then(vec![up(15.0), named, up(60.0)], 20.0);
    assert!(rapids_into_stock(&r).is_empty(), "{:?}", r.events);
}

#[test]
fn a_climb_past_only_the_skin_of_its_own_wall_is_not_a_hit_on_material() {
    // Bill's 3.5 in tall block (2026-12-24): the stock stood .1 in above the top of a tool with
    // no holder, a level above had opened the column it climbs, and the check still said "RAPID
    // through stock: the holder", on the skin it keeps on that wall itself.
    let run_to = |open_above: bool, holder: Option<f64>, up: f64| {
        let mut stock = DexelStock::from_stock(&SetupStockKind::Box { min: [0.0; 3], max: [100.0, 40.0, 42.0], tenon: None }, 0.5).unwrap();
        let mut t = flat(10.0);
        if let Some(wide) = holder {
            // As long in all, its top 5 the holder.
            t.body_length = 25.0;
            let segments = vec![HolderSegment { height: 5.0, lower_diameter: wide, upper_diameter: wide }];
            t.holder = Some(Holder { description: "h".into(), product_id: None, segments });
        }
        let above = [rapid([-10.0, 20.0, 80.0]), rapid([-10.0, 20.0, 25.0]), line([50.0, 20.0, 25.0]), rapid([50.0, 20.0, 80.0])];
        let mut moves = if open_above { above.to_vec() } else { Vec::new() };
        // The tool is 30 long: its top is at 40, 2 under the top of the stock.
        moves.extend([rapid([-10.0, 20.0, 80.0]), rapid([-10.0, 20.0, 10.0]), line([50.0, 20.0, 10.0]), rapid([50.0, 20.0, up])]);
        let last = moves.len() - 1;
        let r = crate::sim::simulate_eroded(&path(moves), &t, &mut stock, &SimOptions::default(), crate::sim::Erosion::round(0.6)).unwrap();
        r.events.into_iter().filter(|e| e.move_index == last).collect::<Vec<_>>()
    };
    let run = |open_above: bool, holder: Option<f64>| run_to(open_above, holder, 80.0);
    let skin = run(true, None);
    assert!(skin.iter().all(|e| e.within_erosion && e.kind == EventKind::RapidIntoStock { part: ToolPart::Shank }), "{skin:?}");
    assert!(!skin.is_empty(), "the skin is met: the case is the one Bill saw");
    let solid = run(false, None);
    assert!(solid.iter().any(|e| !e.within_erosion && near(e.depth, 2.0, 1e-9)), "real material above the tool stays a hit: {solid:?}");
    let held = run(true, Some(10.0));
    assert!(held.iter().any(|e| !e.within_erosion && e.kind == EventKind::RapidIntoStock { part: ToolPart::Holder }), "a holder is asked whole: {held:?}");
    // A holder thinner than the flutes is clear of the wall they cut: what passes there above it is
    // the flutes and the shank, on the skin (Bill's 4.5 in deep pocket said "the holder, 1.0000 in
    // deep"). So too for a climb that brings them only just past the holder's top.
    for up in [80.0, 15.5] {
        let thin = run_to(true, Some(6.0), up);
        assert!(thin.iter().all(|e| e.within_erosion && e.kind == EventKind::RapidIntoStock { part: ToolPart::Shank }), "{up}: {thin:?}");
        assert!(!thin.is_empty(), "{up}");
        // Real material over the tool keeps its line, the holder's too.
        let solid = run_to(false, Some(6.0), up);
        let hit = |part| solid.iter().any(|e| !e.within_erosion && e.kind == EventKind::RapidIntoStock { part });
        assert!(hit(ToolPart::Holder) && hit(ToolPart::Shank), "{up}: {solid:?}");
    }
}

/// The last move's events of `moves` with `t`, in a block 100 x 40 x `height` on Conservative stock
/// (eroded `skin`, cell 0.5).
fn last_of(t: &Tool, moves: Vec<Move>, height: f64, skin: f64) -> Vec<SimEvent> {
    let mut stock = DexelStock::from_stock(&SetupStockKind::Box { min: [0.0; 3], max: [100.0, 40.0, height], tenon: None }, 0.5).unwrap();
    let last = moves.len() - 1;
    let r = crate::sim::simulate_eroded(&path(moves), t, &mut stock, &SimOptions::default(), crate::sim::Erosion::round(skin)).unwrap();
    r.events.into_iter().filter(|e| e.move_index == last).collect()
}

#[test]
fn a_cutter_wider_than_its_shank_pulled_up_into_the_lip_over_it_is_a_hit() {
    // Vera, 2026-12-25: only what passed above the tool's top was asked, so a T-slot, lollipop or
    // dovetail cutter pulled straight up out of its undercut said nothing.
    let mut slot = tool(ToolKind::SlotMill, 20.0, 0.0, 5.0, 40.0, 8.0);
    let mut ball = tool(ToolKind::LollipopMill, 20.0, 0.0, 20.0, 40.0, 8.0);
    let mut tail = tool(ToolKind::DovetailMill, 20.0, 0.0, 8.0, 40.0, 8.0);
    tail.taper_angle = Some(0.5);
    // Held as they are in the shop, in a holder wider than the cutter, which stays over the block.
    for t in [&mut slot, &mut ball, &mut tail] {
        t.shoulder_length = 40.0;
        let segments = vec![HolderSegment { height: 30.0, lower_diameter: 30.0, upper_diameter: 30.0 }];
        t.holder = Some(Holder { description: "h".into(), product_id: None, segments });
    }
    // In along Y 20 at Z 5 in a block 25 tall, in a slot a 10 end mill opened first for the shank.
    let in_and = |t: &Tool, skin: f64, after: Vec<Move>| {
        let mut stock = DexelStock::from_stock(&SetupStockKind::Box { min: [0.0; 3], max: [100.0, 40.0, 25.0], tenon: None }, 0.5).unwrap();
        let open = path(vec![rapid([-20.0, 20.0, 60.0]), rapid([-20.0, 20.0, 5.0]), line([50.0, 20.0, 5.0]), line([-20.0, 20.0, 5.0])]);
        let opening = tool(ToolKind::FlatEndMill, 10.0, 0.0, 30.0, 40.0, 10.0);
        crate::sim::simulate_eroded(&open, &opening, &mut stock, &SimOptions::default(), crate::sim::Erosion::round(skin)).unwrap();
        let mut moves = vec![rapid([-20.0, 20.0, 60.0]), rapid([-20.0, 20.0, 5.0]), line([50.0, 20.0, 5.0])];
        moves.extend(after);
        let last = moves.len() - 1;
        let r = crate::sim::simulate_eroded(&path(moves), t, &mut stock, &SimOptions::default(), crate::sim::Erosion::round(skin)).unwrap();
        r.events.into_iter().filter(|e| e.move_index == last).collect::<Vec<_>>()
    };
    for (t, lip) in [(&slot, Some(15.0)), (&ball, None), (&tail, None)] {
        for skin in [0.0, 0.6] {
            let hit = in_and(t, skin, vec![rapid([50.0, 20.0, 60.0])]);
            assert!(
                matches!(hit[..], [e] if !e.within_erosion && e.kind == EventKind::RapidIntoStock { part: ToolPart::Flutes }),
                "{:?} {skin}: {hit:?}",
                t.kind
            );
            if let Some(lip) = lip {
                // The lip is from the flutes' top, 10, up to 25, and the layer kept under it.
                assert!(hit.iter().all(|e| near(e.depth, lip, skin + 0.51)), "{skin}: {hit:?}");
                // And 5 in from the side: a slot 10 wide over flutes 20 across.
                assert!(hit.iter().all(|e| e.aside.is_some_and(|a| near(a.by, 5.0, skin + 0.51))), "{skin}: {hit:?}");
            }
            // Fed out of the open end first, it is clear of the block.
            let out = in_and(t, skin, vec![line([-20.0, 20.0, 5.0]), rapid([-20.0, 20.0, 60.0])]);
            assert!(out.is_empty(), "{:?} {skin}: {out:?}", t.kind);
        }
    }
}

#[test]
fn a_necked_end_mill_up_out_of_its_own_deep_pocket_meets_only_the_skin() {
    // Its flutes pass the wall of every level over them, all the way up.
    let mut thin = tool(ToolKind::FlatEndMill, 10.0, 0.0, 6.0, 60.0, 8.0);
    thin.shoulder_length = 60.0;
    // A neck under a shank as wide as the flutes.
    let mut necked = tool(ToolKind::FlatEndMill, 10.0, 0.0, 6.0, 60.0, 10.0);
    necked.shoulder_length = 45.0;
    necked.neck_diameter = Some(8.0);
    for (necked, skin) in [(&thin, 0.0), (&thin, 0.6), (&necked, 0.0), (&necked, 0.6)] {
        let mut moves = Vec::new();
        for z in [35.0, 30.0, 25.0, 20.0, 15.0, 10.0] {
            moves.extend([rapid([30.0, 20.0, 80.0]), line([30.0, 20.0, z]), line([60.0, 20.0, z]), line([60.0, 28.0, z]), line([30.0, 20.0, z])]);
            moves.push(rapid([30.0, 20.0, 80.0]));
        }
        let up = last_of(necked, moves, 40.0, skin);
        assert!(up.iter().all(|e| e.within_erosion && e.kind == EventKind::RapidIntoStock { part: ToolPart::Flutes }), "{skin}: {up:?}");
        assert_eq!(up.is_empty(), skin == 0.0, "{skin}: {up:?}");
    }
    // A pocket as deep as the flutes are long, in a top just faced: the layer kept on that top lies
    // over the flutes, and is no more than that (the 2D Adaptive pocket of the timing plate).
    let mut moves = vec![rapid([-20.0, 6.0, 90.0]), rapid([-20.0, 6.0, 34.0])];
    for y in [6.0, 14.0, 22.0, 30.0] {
        moves.extend([line([-20.0, y, 34.0]), line([110.0, y, 34.0]), line([-20.0, y, 34.0])]);
    }
    moves.extend([
        rapid([-20.0, 20.0, 90.0]),
        rapid([30.0, 20.0, 90.0]),
        line([30.0, 20.0, 28.0]),
        line([60.0, 20.0, 28.0]),
        rapid([60.0, 20.0, 90.0]),
    ]);
    let up = last_of(&necked, moves, 40.0, 0.6);
    assert!(!up.is_empty() && up.iter().all(|e| e.within_erosion), "{up:?}");
    // Levels as deep as the flutes are long: a layer at the top of one meets one at the bottom of
    // the next, across the whole pocket.
    let mut moves = Vec::new();
    for z in [34.0, 28.0, 22.0, 16.0] {
        moves.extend([rapid([30.0, 20.0, 80.0]), line([30.0, 20.0, z]), line([60.0, 20.0, z])]);
    }
    moves.push(rapid([60.0, 20.0, 80.0]));
    let up = last_of(&necked, moves, 40.0, 0.6);
    assert!(!up.is_empty() && up.iter().all(|e| e.within_erosion), "{up:?}");
    // Pulled up where the pass left stock standing beside the neck: a hit, as far as the neck goes.
    let up =
        last_of(&necked, vec![rapid([-20.0, 20.0, 90.0]), rapid([-20.0, 20.0, 5.0]), line([50.0, 20.0, 5.0]), rapid([50.0, 20.0, 90.0])], 40.0, 0.6);
    let flutes: Vec<_> = up.iter().filter(|e| e.kind == EventKind::RapidIntoStock { part: ToolPart::Flutes }).collect();
    assert!(matches!(flutes[..], [e] if !e.within_erosion && near(e.depth, 29.0, 1.2)), "{up:?}");
}

#[test]
fn a_shank_pulled_up_into_stock_standing_beside_a_thin_holder_is_a_hit() {
    // The shank (10 across, its top at 25 on the tool) under a holder 4 across and 30 long: the
    // stock beside that holder is in the shank's way, below the tool's top.
    let mut t = flat(10.0);
    t.body_length = 25.0;
    let segments = vec![HolderSegment { height: 30.0, lower_diameter: 4.0, upper_diameter: 4.0 }];
    t.holder = Some(Holder { description: "h".into(), product_id: None, segments });
    // Fed in from the end at Z 10: the shank's top is at 35, the block's at 50.
    let up =
        last_of(&t, vec![rapid([-20.0, 20.0, 90.0]), rapid([-20.0, 20.0, 10.0]), line([50.0, 20.0, 10.0]), rapid([50.0, 20.0, 90.0])], 50.0, 0.6);
    let shank: Vec<_> = up.iter().filter(|e| e.kind == EventKind::RapidIntoStock { part: ToolPart::Shank }).collect();
    assert!(matches!(shank[..], [e] if !e.within_erosion && near(e.depth, 15.0, 1.2)), "{up:?}");
}

#[test]
fn a_climb_shorter_than_the_skin_into_solid_stock_is_a_hit() {
    // Vera, 2026-12-24: the skin comes off both ends of the column, so of a climb of 1 at a skin
    // of .6 nothing is left, and solid stock above the tool would read as only the skin.
    let r = cut_then(vec![rapid([50.0, 20.0, 11.0])], 60.0);
    let hits: Vec<_> = r.events.iter().filter(|e| e.move_index == 3).collect();
    assert!(matches!(hits[..], [e] if !e.within_erosion && near(e.depth, 1.0, 1e-9)), "{hits:?}");
}

#[test]
fn an_engravings_stroke_rapids_up_out_of_its_own_line() {
    // Paul's look-alike of a shop part (2026-12-19): the G47 part mark read "a rapid move takes the
    // flutes through material" at its depth. Each stroke rapids straight up out of the line it
    // just cut, within the one engraving move: the retract rule takes it as any other.
    let engraving = |strokes: Vec<Move>| {
        mv(
            MoveKind::TextEngrave {
                content: EngraveContent::Text { text: "I".into() },
                height: 6.0,
                angle: 0.0,
                depth: 0.5,
                retract: 22.0,
                plunge_feed: 100.0,
                sharp_corners: true,
                strokes,
            },
            [50.0, 20.0, 20.0],
            400.0,
        )
    };
    let stroke = |x: f64| {
        vec![
            rapid([x, 20.0, 22.0]),
            mv(MoveKind::Linear, [x, 20.0, 19.5], 100.0),
            mv(MoveKind::Linear, [x, 26.0, 19.5], 400.0),
            rapid([x, 26.0, 22.0]),
        ]
    };
    let run = |strokes: Vec<Move>| {
        let mut stock = DexelStock::from_stock(&SetupStockKind::Box { min: [0.0; 3], max: [100.0, 40.0, 20.0], tenon: None }, 0.5).unwrap();
        let tp = path(vec![rapid([50.0, 20.0, 40.0]), engraving(strokes)]);
        crate::sim::simulate_eroded(&tp, &flat(3.0), &mut stock, &SimOptions::default(), crate::sim::Erosion::round(0.6)).unwrap()
    };
    let r = run([stroke(50.0), stroke(60.0)].concat());
    assert!(rapids_into_stock(&r).is_empty(), "{:?}", r.events);
    // A stroke whose rapid crosses into the next one at depth is still a rapid through material.
    let mut bad = stroke(50.0);
    bad.push(rapid([60.0, 26.0, 19.5]));
    assert_eq!(rapids_into_stock(&run(bad)), vec![1]);
}

/// Two passes along y 20 with a flat 10 of 4 mm flutes and a shank `shaft` across, on
/// Conservative stock (eroded 0.6, cell 0.5): at Z16, then at Z13, where the shank rides up the
/// slot the first pass cut (the stock is 18 tall: the first pass's flutes reach past its top).
/// `before`: the first pass is a run of its own, before this one.
fn step_down(shaft: f64, before: bool) -> SimReport {
    let mut stock = DexelStock::from_stock(&SetupStockKind::Box { min: [0.0; 3], max: [100.0, 40.0, 18.0], tenon: None }, 0.5).unwrap();
    let t = tool(ToolKind::FlatEndMill, 10.0, 0.0, 4.0, 30.0, shaft);
    let first = vec![rapid([-10.0, 20.0, 60.0]), rapid([-10.0, 20.0, 16.0]), line([50.0, 20.0, 16.0]), rapid([50.0, 20.0, 60.0])];
    let second = vec![rapid([-10.0, 20.0, 60.0]), rapid([-10.0, 20.0, 13.0]), line([50.0, 20.0, 13.0]), rapid([50.0, 20.0, 60.0])];
    let erode = crate::sim::Erosion::round(0.6);
    let run = |stock: &mut DexelStock, moves: Vec<Move>| crate::sim::simulate_eroded(&path(moves), &t, stock, &SimOptions::default(), erode).unwrap();
    if before {
        run(&mut stock, first);
        run(&mut stock, second)
    } else {
        run(&mut stock, [first, second].concat())
    }
}

#[test]
fn a_shank_no_wider_than_the_cut_brushing_its_own_skin_is_counted_not_red() {
    // Verify Vera's rule (2026-12-10, Bill's thousand 0.0009 in "the shank rubs material" lines on
    // the big plate): a feed move whose shank is no wider than the cut, within the erosion, in the skin
    // this run's own cut left, is a brush: counted, not an event.
    let shank_hits = |r: &SimReport| -> Vec<usize> {
        r.events.iter().filter(|e| matches!(e.kind, EventKind::StockCollision { part: ToolPart::Shank })).map(|e| e.move_index).collect()
    };
    let r = step_down(10.0, false);
    assert!(shank_hits(&r).is_empty(), "{:?}", r.events);
    assert!(
        r.skin_brushes.iter().any(|b| b.move_index == 6 && matches!(b.kind, EventKind::StockCollision { part: ToolPart::Shank })),
        "{:?}",
        r.skin_brushes
    );
    assert!(r.skin_brushes.iter().all(|b| b.within_erosion && b.depth <= 1.2 + 1e-9));
    // A shank 0.1 wider than the cut reaches past what its own flutes took: red.
    let r = step_down(10.1, false);
    assert!(shank_hits(&r).contains(&6), "{:?}", r.events);
    assert!(r.skin_brushes.is_empty(), "{:?}", r.skin_brushes);
    // The skin an earlier run left (another operation's cut): red, as before.
    let r = step_down(10.0, true);
    assert!(shank_hits(&r).contains(&2), "{:?}", r.events);
    assert!(r.skin_brushes.is_empty(), "{:?}", r.skin_brushes);
    // A brush is written only when there is one.
    assert!(!serde_json::to_string(&step_down(10.1, false)).unwrap().contains("skin_brushes"));
}

/// A slot 10 deep along X at y 20, then a rapid back along it at `z`.
fn back_along(model: StockModel, z: f64) -> SimReport {
    let opts = ProcessOptions { cell: Some(0.25), model, ..ProcessOptions::default() };
    let s = setup("op1", [0.0; 3], [1.0, 0.0, 0.0], Z, SetupStockKind::Box { min: [0.0; 3], max: [100.0, 40.0, 20.0], tenon: None });
    let mut p = slot("a", 20.0, 10.0);
    p.moves.insert(3, rapid([110.0, 20.0, z]));
    p.moves.insert(4, rapid([-10.0, 20.0, z]));
    let tool = flat(10.0);
    let run = process::run(&[SetupRun { setup: &s, operations: vec![OperationRun { toolpath: &p, tool: &tool }] }], &[], &opts, &|| false).unwrap();
    run.operation("op1", "a").unwrap().report.clone().unwrap()
}

#[test]
fn a_rapid_back_through_its_own_cut_touches_only_the_conservative_skin() {
    // The conservative copy keeps a floor up to √3·0.25/2 ≈ 0.22 thick and the slot's side
    // columns: the full tool back along the slot meets them, the shrunk tool does not.
    let r = back_along(StockModel::Conservative, 10.0);
    let back: Vec<_> = r.events.iter().filter(|e| e.move_index == 4).collect();
    assert!(!back.is_empty() && back.iter().all(|e| e.within_erosion), "{back:?}");
    // 1 mm below the floor is real material: not within the erosion.
    let r = back_along(StockModel::Conservative, 9.0);
    assert!(r.events.iter().any(|e| e.move_index == 4 && !e.within_erosion), "{:?}", r.events);
    // A centre run never sets it, and writes no such field.
    let r = back_along(StockModel::Centre, 9.0);
    assert!(!r.events.is_empty() && r.events.iter().all(|e| !e.within_erosion));
    assert!(!serde_json::to_string(&r).unwrap().contains("within_erosion"));
}

#[test]
fn a_saw_cut_takes_the_offcut_and_never_material_that_is_still_there() {
    // Straight across X at 60 on a 100 × 50 × 20 box at a 1 mm grid: columns whose cells lie
    // wholly past x = 60 go, 40 × 50 columns of 20 = 40 000 mm³, exactly.
    let mut s = DexelStock::boxed([0.0; 3], [100.0, 50.0, 20.0], 1.0).unwrap();
    let removed = s.saw_cut(Vec3::new(60.0, 0.0, 0.0), Vec3::new(2.0, 0.0, 0.0)).unwrap();
    assert!(near(removed, 40_000.0, 1e-6) && near(s.volume(), 60_000.0, 1e-6), "{removed}");
    assert!(s.contains(Vec3::new(59.6, 10.0, 10.0)) && !s.contains(Vec3::new(60.6, 10.0, 10.0)));
    // A slanted cut, x + z > 60: the true offcut is ∫₀²⁰ (40 + z) dz × 50 = 50 000 mm³. A column
    // keeps what any point of its cell keeps, so less goes, by at most a cell's slope band.
    let mut s = DexelStock::boxed([0.0; 3], [100.0, 50.0, 20.0], 1.0).unwrap();
    let removed = s.saw_cut(Vec3::new(60.0, 0.0, 0.0), Vec3::new(1.0, 0.0, 1.0)).unwrap();
    assert!((50_000.0 - 50.0 * 20.0..=50_000.0 + 1e-6).contains(&removed), "{removed}");
    // Every point really kept is still stock.
    for (x, z) in [(59.9, 0.05), (50.0, 9.9), (40.5, 19.4), (10.0, 10.0)] {
        assert!(s.contains(Vec3::new(x, 25.0, z)), "({x}, {z})");
    }
    assert!(!s.contains(Vec3::new(90.0, 25.0, 10.0)));
    // A cut from below and one that misses: the flat bottom, z < 5, goes; nothing above z 30.
    let mut s = DexelStock::boxed([0.0; 3], [100.0, 50.0, 20.0], 1.0).unwrap();
    assert!(near(s.saw_cut(Vec3::new(0.0, 0.0, 5.0), Vec3::new(0.0, 0.0, -1.0)).unwrap(), 25_000.0, 1e-6));
    assert_eq!(s.saw_cut(Vec3::new(0.0, 0.0, 30.0), Vec3::new(0.0, 0.0, 1.0)).unwrap(), 0.0);
    assert!(s.saw_cut(Vec3::new(0.0, 0.0, 0.0), Vec3::new(0.0, 0.0, 0.0)).is_err());
    assert!(s.saw_cut(Vec3::new(f64::NAN, 0.0, 0.0), Vec3::new(0.0, 0.0, 1.0)).is_err());
}

#[test]
fn the_next_setup_gets_the_stock_less_the_saw_cuts_made_between() {
    let opts = ProcessOptions { cell: Some(0.5), ..ProcessOptions::default() };
    let top = setup("op1", [0.0; 3], [1.0, 0.0, 0.0], Z, SetupStockKind::Box { min: [0.0; 3], max: [100.0, 40.0, 20.0], tenon: None });
    // Sawn off at design x = 70 (the +X side is the offcut), then flipped as above. The cut is
    // given in the design, not in either setup's WCS.
    let cut = solidcraft_cam_model::SawCut { point: [70.0, 0.0, 0.0], normal: [1.0, 0.0, 0.0], note: "band saw".into() };
    let flip = setup(
        "op2",
        [0.0, 40.0, 0.0],
        [1.0, 0.0, 0.0],
        [0.0, 0.0, -1.0],
        SetupStockKind::FromSetup { setup: "op1".into(), cuts: vec![cut], tenon: None },
    );
    let tool = flat(10.0);
    let a = slot("slot-top", 20.0, 15.0);
    let runs =
        [SetupRun { setup: &top, operations: vec![OperationRun { toolpath: &a, tool: &tool }] }, SetupRun { setup: &flip, operations: vec![] }];
    let p = process::run(&runs, &[], &opts, &|| false).unwrap();
    let after_top = p.after_setup("op1").unwrap().volume();
    let start = p.start("op2").unwrap().volume();
    // The slot runs the length; the offcut is 30 of the 100 long: 30% of what OP10 left.
    assert!(near(start, after_top * 0.7, 0.01 * after_top), "{start} vs {after_top}");
    let design = p.start("op2").unwrap().view(&Rigid3::IDENTITY);
    assert!(design.contains(Vec3::new(69.0, 5.0, 10.0)) && !design.contains(Vec3::new(71.0, 5.0, 10.0)));
}

#[test]
fn a_simulation_is_the_same_on_one_core_and_on_many() {
    use solidcraft_cam_par::with_threads;
    // Wavy passes with a ball over a block of 120 rows (so thirty strips), a pass leaning 20° that
    // is cut pose by pose, a rapid through the stock and a pass deep enough to bury the shank.
    let mut moves = vec![rapid([0.0, 0.0, 40.0])];
    for k in 0..=12 {
        let y = 2.5 * k as f64;
        let xs: Vec<f64> = (0..=20).map(|i| if k % 2 == 0 { 3.0 * i as f64 } else { 60.0 - 3.0 * i as f64 }).collect();
        moves.push(rapid([xs[0], y, 40.0]));
        moves.extend(xs.iter().map(|&x| line([x, y, 20.0 + 3.0 * (0.2 * x).sin() * (0.3 * y).cos()])));
        moves.push(rapid([xs[20], y, 40.0]));
    }
    let lean = [0.0, 20f64.to_radians().sin(), 20f64.to_radians().cos()];
    moves.push(Move { role: solidcraft_cam_model::MoveRole::Auto, kind: MoveKind::Rapid, to: [5.0, 10.0, 40.0], axis: lean, feed: 0.0 });
    moves.push(Move { role: solidcraft_cam_model::MoveRole::Auto, kind: MoveKind::Linear, to: [5.0, 10.0, 22.0], axis: lean, feed: 500.0 });
    moves.push(Move { role: solidcraft_cam_model::MoveRole::Auto, kind: MoveKind::Linear, to: [55.0, 14.0, 22.0], axis: lean, feed: 500.0 });
    moves.push(rapid([55.0, 14.0, 40.0]));
    moves.push(rapid([30.0, 15.0, 10.0]));
    moves.push(line([45.0, 15.0, -8.0]));
    let t = path(moves);
    let ball = tool(ToolKind::BallEndMill, 6.0, 3.0, 12.0, 30.0, 6.0);
    for (erode, max_events) in [(0.0, 1000), (0.2, 1000), (0.2, 2)] {
        let run = |cores: usize| {
            let mut s = DexelStock::boxed([0.0, 0.0, 0.0], [60.0, 30.0, 30.0], 0.25).unwrap();
            let options = SimOptions { max_events, ..SimOptions::default() };
            let r = with_threads(cores, || crate::sim::simulate_eroded(&t, &ball, &mut s, &options, crate::sim::Erosion::round(erode))).unwrap();
            (s, r)
        };
        let (stock, report) = run(1);
        assert!(report.removed_volume > 1000.0 && !report.events.is_empty(), "{report:?}");
        assert_eq!(report.truncated, max_events == 2);
        for cores in [2, 3, 7] {
            let (s, r) = run(cores);
            assert!(s == stock, "{cores} cores, erosion {erode}: another stock");
            assert_eq!(r, report, "{cores} cores, erosion {erode}");
        }
    }
}

#[test]
fn a_move_that_cannot_be_sampled_is_left_out_and_the_moves_after_it_are_cut() {
    // At a step of 4e-6 mm the 1 mm moves are 250 000 poses each and are cut; the 90 mm move
    // between them would be 22.5 million, past MAX_POSES: it is left out, listed, and the run
    // goes on from its end (George's rule, 2026-12-08: run to the end, mark every problem).
    let t = path(vec![rapid([4.0, 20.0, 15.0]), line([5.0, 20.0, 15.0]), line([95.0, 20.0, 15.0]), line([95.0, 21.0, 15.0])]);
    let options = SimOptions { collision_step: 4.0e-6, ..SimOptions::default() };
    let mut s = block();
    let r = simulate(&t, &flat(10.0), &mut s, &options).unwrap();
    assert_eq!(r.left_out.len(), 1, "{:?}", r.left_out);
    assert_eq!(r.left_out[0].move_index, 2);
    assert!(r.left_out[0].why.contains("poses"), "{}", r.left_out[0].why);
    // Under the first and last moves the floor is at 15; where only the long one went, untouched.
    assert_eq!(s.column(9, 40), &[(0.0, 15.0)]);
    assert_eq!(s.column(189, 41), &[(0.0, 15.0)]);
    assert_eq!(s.column(100, 40), &[(0.0, 20.0)]);
}

#[test]
fn a_move_that_cannot_be_followed_is_left_out_and_the_run_goes_on() {
    // Move 2 is an arc whose ends are not the same distance from its centre; move 3 has no place;
    // move 4 only says where the tool is again (so it is left out too: where it starts from is not
    // known); move 5 cuts. Each left-out move is listed with why, and the moves around them run.
    let bad_arc = mv(MoveKind::Arc { center: [30.0, 20.0, 15.0], normal: Z, ccw: true }, [30.0, 30.0, 15.0], 500.0);
    let t = path(vec![
        rapid([10.0, 20.0, 25.0]),
        line([10.0, 20.0, 15.0]),
        bad_arc,
        line([f64::NAN, 20.0, 15.0]),
        line([60.0, 20.0, 15.0]),
        line([80.0, 20.0, 15.0]),
    ]);
    let (spans, left) = motion::spans_through(&t, None, 0.005).unwrap();
    assert_eq!(left.iter().map(|l| l.move_index).collect::<Vec<_>>(), [2, 3, 4]);
    assert!(left[0].why.contains("arc") && left[1].why.contains("finite") && left[2].why.contains("not known"), "{left:?}");
    assert!(spans.iter().all(|s| ![2, 3, 4].contains(&s.move_index)) && spans.iter().any(|s| s.move_index == 5));
    // The strict reading still refuses at the first.
    assert!(matches!(motion::spans(&t, None, 0.005), Err(SimError::Move { index: 2, .. })));
    // Simulated: the plunge and the last line are cut, the left-out moves are not.
    let mut s = block();
    let r = simulate(&t, &flat(10.0), &mut s, &SimOptions::default()).unwrap();
    assert_eq!(r.left_out, left);
    assert_eq!(s.column(19, 40), &[(0.0, 15.0)]);
    assert_eq!(s.column(139, 40), &[(0.0, 15.0)]);
    assert_eq!(s.column(80, 40), &[(0.0, 20.0)]);
    // Checked against the part: the same moves are listed as not checked, the rest are checked.
    let r = check_part(&t, &flat(10.0), Some(&part_block()), None, &PartCheckOptions::default()).unwrap();
    assert_eq!(r.left_out, left);
    assert!(r.min_clearance[5].is_some() && r.min_clearance[2].is_none());
    // An arc after a left-out move: the tool goes on from that move's end, so a good arc there runs.
    let good_arc = mv(MoveKind::Arc { center: [30.0, 20.0, 15.0], normal: Z, ccw: true }, [20.0, 15.0, 15.0], 500.0);
    let t = path(vec![
        rapid([10.0, 20.0, 25.0]),
        line([10.0, 20.0, 15.0]),
        mv(MoveKind::Arc { center: [30.0, 20.0, 15.0], normal: Z, ccw: true }, [40.0, 25.0, 15.0], 500.0),
        good_arc,
    ]);
    let (_, left) = motion::spans_through(&t, None, 0.005).unwrap();
    assert_eq!(left.iter().map(|l| l.move_index).collect::<Vec<_>>(), [2]);
}

/// A part that cannot be measured to the right of `x`: as a kernel that fails on some faces.
struct Unanswered {
    inner: Prism,
    x: f64,
}

impl Obstacle for Unanswered {
    fn signed_distance(&self, p: Vec3) -> Result<f64, ObstacleError> {
        if p.x > self.x { Err(ObstacleError::Failed("the kernel did not answer".into())) } else { self.inner.signed_distance(p) }
    }
    fn bounds(&self) -> (Vec3, Vec3) {
        self.inner.bounds()
    }
    fn min_over_disc(&self, center: Vec3, normal: Vec3, radius: f64) -> Option<Result<f64, ObstacleError>> {
        if center.x + radius > self.x {
            Some(Err(ObstacleError::Failed("the kernel did not answer".into())))
        } else {
            self.inner.min_over_disc(center, normal, radius)
        }
    }
}

#[test]
fn a_move_where_the_part_cannot_answer_is_listed_as_not_checked_and_the_check_goes_on() {
    // The wall pass (move 2) and the rapid up at x = 60 (move 3) reach past x = 30, where the part
    // fails to answer: both are listed as not checked, and the check still ends with a report.
    let part = Unanswered { inner: part_block(), x: 30.0 };
    let r = check_part(&wall_pass(-5.0), &flat(10.0), Some(&part), None, &PartCheckOptions::default()).unwrap();
    assert_eq!(r.left_out.iter().map(|l| l.move_index).collect::<Vec<_>>(), [2, 3], "{:?}", r.left_out);
    assert!(r.left_out.iter().all(|l| l.why.contains("part could not be measured")), "{:?}", r.left_out);
    assert!(!r.cancelled);
    // Through a gouge it is the same: the gouge before x = 30 is still found.
    let r = check_part(&wall_pass(-4.9), &flat(10.0), Some(&part), None, &PartCheckOptions::default()).unwrap();
    assert!(r.first_gouge().is_some_and(|g| g.move_index == 2 && g.at[0] < 30.0), "{:?}", r.events);
    assert!(r.left_out.iter().any(|l| l.move_index == 2));
}

// ---- The stock as a closed mesh (stock to solid body) ----

/// Every edge is used once each way (or, where the solid touches itself, as often one way as
/// the other), and no triangle is degenerate.
fn assert_closed(m: &ClosedMesh) {
    let mut directed: std::collections::HashMap<(u32, u32), i64> = std::collections::HashMap::new();
    for t in &m.triangles {
        assert!(t[0] != t[1] && t[1] != t[2] && t[2] != t[0], "{t:?}");
        for (a, b) in [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])] {
            *directed.entry((a, b)).or_default() += 1;
        }
    }
    for (&(a, b), &n) in &directed {
        assert_eq!(directed.get(&(b, a)).copied().unwrap_or(0), n, "edge {a}-{b} is open");
        if !m.self_touching {
            assert_eq!(n, 1, "edge {a}-{b} used {n} times");
        }
    }
}

fn mesh_bounds(m: &ClosedMesh) -> ([f64; 3], [f64; 3]) {
    let mut lo = [f64::INFINITY; 3];
    let mut hi = [f64::NEG_INFINITY; 3];
    for p in &m.positions {
        for k in 0..3 {
            lo[k] = lo[k].min(p[k]);
            hi[k] = hi[k].max(p[k]);
        }
    }
    (lo, hi)
}

#[test]
fn a_stock_becomes_a_closed_mesh_of_exactly_its_material() {
    let mut s = block();
    simulate(&slot("op", 20.0, 15.0), &flat(10.0), &mut s, &SimOptions::default()).unwrap();
    let m = s.solid_mesh(1_000_000).unwrap();
    assert_closed(&m);
    assert!(!m.self_touching);
    assert!(near(m.volume(), s.volume(), 1e-9 * s.volume()), "{} vs {}", m.volume(), s.volume());
    let (lo, hi) = mesh_bounds(&m);
    assert!(lo.iter().zip([0.0, 0.0, 0.0]).chain(hi.iter().zip([100.0, 40.0, 20.0])).all(|(a, b)| near(*a, b, 1e-9)), "{lo:?} {hi:?}");
    // Flats are merged: the block with one slot through it is a few rectangles, not 16000 columns'.
    assert!(m.triangles.len() < 400, "{}", m.triangles.len());
    // Refused, before it is built, past the triangle cap.
    let n = m.triangles.len();
    let e = s.solid_mesh(10).unwrap_err().to_string();
    assert!(e.contains(&format!("{n} triangles, more than 10")), "{e}");
    let suggested = crate::solid::coarser_cell(s.cell(), n, 10);
    assert!(e.contains(&format!("a cell of {suggested:.2} mm")), "{e}");
    assert!(suggested >= s.cell() * n as f64 / 10.0 && suggested < s.cell() * n as f64 / 10.0 + 0.01, "{suggested}");
    assert_eq!(crate::solid::coarser_cell(0.05, 50, 100), 0.05, "a mesh under the cap keeps its cell");
    // The material's box: the block, which the slot does not reach the ends of.
    let (lo, hi) = s.bounds().unwrap();
    assert!(near(lo.x, 0.0, 1e-9) && near(lo.y, 0.0, 1e-9) && near(lo.z, 0.0, 1e-9), "{lo:?}");
    assert!(near(hi.x, 100.0, 1e-9) && near(hi.y, 40.0, 1e-9) && near(hi.z, 20.0, 1e-9), "{hi:?}");
}

#[test]
fn a_stock_touching_itself_along_an_edge_stays_closed_and_says_so() {
    // Four 1 mm columns; the two on one diagonal plunged out: what is left meets along the
    // vertical edge at (1, 1).
    let mut s = DexelStock::boxed([0.0; 3], [2.0, 2.0, 1.0], 1.0).unwrap();
    let pin = tool(ToolKind::FlatEndMill, 0.5, 0.0, 20.0, 30.0, 0.5);
    s.cut_pose(&Cutter::from_tool(&pin).unwrap(), Vec3::new(0.5, 1.5, -1.0), Vec3::Z);
    s.cut_pose(&Cutter::from_tool(&pin).unwrap(), Vec3::new(1.5, 0.5, -1.0), Vec3::Z);
    let m = s.solid_mesh(1000).unwrap();
    assert!(m.self_touching);
    assert_closed(&m);
    assert!(near(m.volume(), 2.0, 1e-12));
}

/// A lumpy surface with rounded edges, as a casting's, from both sides and rough cut: columns
/// that meet only at a corner all over it.
fn lumpy(cell: f64) -> DexelStock {
    let mut s = DexelStock::boxed([0.0; 3], [40.0, 30.0, 16.0], cell).unwrap();
    let ball = Cutter::from_tool(&tool(ToolKind::BallEndMill, 6.0, 3.0, 20.0, 40.0, 6.0)).unwrap();
    for k in 0..60 {
        let (x, y) = (f64::from(k * 17 % 41), f64::from(k * 23 % 31));
        s.cut_pose(&ball, Vec3::new(x, y, 9.0 + f64::from(k * 7 % 11) * 0.5), Vec3::Z);
        s.cut_pose(&ball, Vec3::new(y, x, 4.0 - f64::from(k * 5 % 7) * 0.5), Vec3::new(0.0, 0.0, -1.0));
        s.cut_pose(&ball, Vec3::new(x, -2.0, f64::from(k % 16)), Vec3::new(0.0, -1.0, 0.0));
    }
    s
}

#[test]
fn a_stock_is_joined_where_it_only_touched_itself() {
    // The four columns above, one diagonal left: one of the two gone is filled in.
    let mut s = DexelStock::boxed([0.0; 3], [2.0, 2.0, 1.0], 1.0).unwrap();
    let pin = tool(ToolKind::FlatEndMill, 0.5, 0.0, 20.0, 30.0, 0.5);
    s.cut_pose(&Cutter::from_tool(&pin).unwrap(), Vec3::new(0.5, 1.5, -1.0), Vec3::Z);
    s.cut_pose(&Cutter::from_tool(&pin).unwrap(), Vec3::new(1.5, 0.5, -1.0), Vec3::Z);
    let m = s.joined_where_it_touches().solid_mesh(1000).unwrap();
    assert!(!m.self_touching);
    assert_closed(&m);
    assert!(near(m.volume(), 3.0, 1e-12), "{}", m.volume());

    for cell in [0.5, 0.8, 1.27] {
        let s = lumpy(cell);
        assert!(s.solid_mesh(1_000_000).unwrap().self_touching, "cell {cell}: the test's stock touches itself");
        let joined = s.joined_where_it_touches();
        let m = joined.solid_mesh(1_000_000).unwrap();
        assert!(!m.self_touching, "cell {cell}");
        assert_closed(&m);
        // Nothing is taken away, and little is added.
        let (nx, ny) = s.dims();
        for (i, j) in (0..ny).flat_map(|j| (0..nx).map(move |i| (i, j))) {
            for &(a, b) in s.column(i, j) {
                assert!(joined.column(i, j).iter().any(|&(lo, hi)| lo <= a + 1e-6 * cell && hi >= b - 1e-6 * cell), "cell {cell}: column {i}, {j}");
            }
        }
        // Rounding the heights adds at most a quarter of a cell at each end of a column's piece; the
        // joins are few beside that.
        let pieces: usize = (0..ny).flat_map(|j| (0..nx).map(move |i| (i, j))).map(|(i, j)| s.column(i, j).len()).sum();
        let added = joined.volume() - s.volume();
        assert!(added > 0.0 && added < pieces as f64 * cell * cell * cell / 2.0, "cell {cell}: {added}");
        let ((lo, hi), (was_lo, was_hi)) = (joined.bounds().unwrap(), s.bounds().unwrap());
        assert!((lo.x, lo.y, hi.x, hi.y) == (was_lo.x, was_lo.y, was_hi.x, was_hi.y), "cell {cell}: {lo:?} {hi:?}");
        assert!(lo.z >= was_lo.z - cell / 4.0 && hi.z <= was_hi.z + cell / 4.0, "cell {cell}: {lo:?} {hi:?}");
        assert_eq!(joined.joined_where_it_touches(), joined, "nothing left to join");
    }
    // A real corner of a casting (tops under two lumps, 0.8 mm cell): joining it closed a hollow
    // two columns wide under the filled ones, and a solid can't be made of two skins.
    let tops = [
        [10.13, 10.13, 10.49, 11.08, 11.51],
        [11.0, 10.27, 10.51, 11.09, 11.52],
        [11.92, 11.32, 10.51, 11.0, 11.43],
        [12.62, 12.09, 11.39, 10.79, 11.24],
        [13.17, 12.68, 12.05, 11.22, 10.94],
    ];
    let mut s = DexelStock::boxed([0.0; 3], [4.0, 4.0, 1.0], 0.8).unwrap();
    for (j, row) in tops.iter().enumerate() {
        for (i, &top) in row.iter().enumerate() {
            s.fill(i, j, (0.0, top));
        }
    }
    let joined = s.joined_where_it_touches();
    assert!((0..5).all(|j| (0..5).all(|i| joined.column(i, j).len() == 1)), "{joined:?}");
    // A stock that doesn't touch itself is left as it is.
    let plain = block();
    assert_eq!(plain.joined_where_it_touches(), plain);
}

#[test]
fn a_grown_stock_holds_the_real_material_with_room_for_the_fit() {
    // A 60 × 40 × 20 block with a flat 10 slot along X at Y20, floor at Z15: the real air is
    // |y − 20| < 5 above Z15. Grown for a 0.25 fit at a 0.5 cell, the dexel solid holds every
    // point within 0.25 of the real material; the plain copy loses some of them.
    let cell = 0.5;
    let fit = 0.25;
    let block = setup("op1", [0.0; 3], [1.0, 0.0, 0.0], Z, SetupStockKind::Box { min: [0.0; 3], max: [60.0, 40.0, 20.0], tenon: None });
    let tool = flat(10.0);
    let cut = slot("slot", 20.0, 15.0);
    let runs = [SetupRun { setup: &block, operations: vec![OperationRun { toolpath: &cut, tool: &tool }] }];
    let near_real = [
        // Off each slot wall, off the floor, off the top, off the block's ends and sides.
        [30.0, 15.0 + fit - 1e-4, 17.0],
        [30.0, 25.0 - fit + 1e-4, 17.0],
        [30.0, 20.0, 15.0 + fit - 1e-4],
        [30.0, 5.0, 20.0 + fit - 1e-4],
        [-fit + 1e-4, 5.0, 10.0],
        [60.0 + fit - 1e-4, 5.0, 10.0],
        [30.0, -fit + 1e-4, 10.0],
        [30.0, 5.0, -fit + 1e-4],
    ];
    let held = |grow: f64| {
        let opts = ProcessOptions { cell: Some(cell), grow, ..ProcessOptions::default() };
        let done = process::run(&runs, &[], &opts, &|| false).unwrap();
        let end = done.after_setup("op1").unwrap();
        near_real.iter().filter(|p| end.dexels.contains(Vec3::new(p[0], p[1], p[2]))).count()
    };
    assert_eq!(held(snapshot_growth(cell, fit)), near_real.len());
    assert!(held(0.0) < near_real.len());
}

/// Two levels one flute length apart: the flutes shrunk all round leave a flat skin at the top of
/// each level, in the open, far from any stock. It goes, and nothing near the real stock does.
#[test]
fn a_grown_stock_keeps_no_skin_between_levels_a_flute_apart() {
    let (cell, fit) = (0.25, 0.1);
    let block = setup("op1", [0.0; 3], [1.0, 0.0, 0.0], Z, SetupStockKind::Box { min: [0.0; 3], max: [60.0, 40.0, 20.0], tenon: None });
    let tool = tool(ToolKind::FlatEndMill, 10.0, 0.0, 5.0, 30.0, 10.0);
    let cuts = [slot("top", 20.0, 15.0), slot("low", 20.0, 10.0)];
    let runs = [SetupRun { setup: &block, operations: cuts.iter().map(|toolpath| OperationRun { toolpath, tool: &tool }).collect() }];
    let made = |grow: f64, model: StockModel| {
        let opts = ProcessOptions { cell: Some(cell), grow, model, ..ProcessOptions::default() };
        process::run(&runs, &[], &opts, &|| false).unwrap().after_setup("op1").unwrap().clone()
    };
    let grow = snapshot_growth(cell, fit);
    let grown = made(grow, StockModel::Centre);
    let clean = grown.clone().without_skins(&made(0.0, StockModel::Conservative), grow);
    let has = |s: &InProcessStock, z: f64| s.dexels.contains(Vec3::new(30.0, 20.0, z));
    assert!(has(&grown, 15.0) && has(&grown, 20.0) && !has(&clean, 15.0) && !has(&clean, 20.0));
    // The real stock grown by the fit is all still there: under the floor, beside both walls.
    let real = |y: f64, z: f64| (0.0..=40.0).contains(&y) && (0.0..=20.0).contains(&z) && ((y - 20.0).abs() >= 5.0 || z <= 10.0);
    let near = |y: f64, z: f64| (0..16).map(|k| (f64::from(k) * std::f64::consts::PI / 8.0).sin_cos()).any(|(a, b)| real(y + a * fit, z + b * fit));
    for y in (0..=420).map(|k| f64::from(k) * 0.1 - 1.0) {
        for z in (0..=220).map(|k| f64::from(k) * 0.1 - 1.0) {
            let p = Vec3::new(30.0, y, z);
            assert!(!near(y, z) || clean.dexels.contains(p), "gone at {p:?}");
        }
    }
    // Nothing is left further off than the reach and what the growth adds to it.
    let far = (0..=200).map(|k| f64::from(k) * 0.05 + 10.0 + 2.0 * (grow + cell));
    assert!(far.into_iter().all(|z| !has(&clean, z)));
}

#[test]
fn a_stock_mesh_lands_in_design_coordinates_through_tilted_setups_and_saw_cuts() {
    // A setup whose WCS has X along design Y and Z along design X (so its Y is design Z), its
    // origin at design (10, 0, 0): a 10 × 6 × 4 box in it is design X 10..14, Y 0..10, Z 0..6.
    let opts = ProcessOptions { cell: Some(1.0), ..ProcessOptions::default() };
    let tilted =
        setup("op1", [10.0, 0.0, 0.0], [0.0, 1.0, 0.0], [1.0, 0.0, 0.0], SetupStockKind::Box { min: [0.0; 3], max: [10.0, 6.0, 4.0], tenon: None });
    // The next setup takes that stock less a saw cut at design Y5, the offcut at Y > 5.
    let sawn = setup(
        "op2",
        [0.0; 3],
        [1.0, 0.0, 0.0],
        Z,
        SetupStockKind::FromSetup {
            setup: "op1".into(),
            cuts: vec![solidcraft_cam_model::SawCut { point: [0.0, 5.0, 0.0], normal: [0.0, 1.0, 0.0], note: String::new() }],
            tenon: None,
        },
    );
    let runs = [SetupRun { setup: &tilted, operations: vec![] }, SetupRun { setup: &sawn, operations: vec![] }];
    let done = process::run(&runs, &[], &opts, &|| false).unwrap();
    let close3 = |a: [f64; 3], b: [f64; 3]| (0..3).all(|k| near(a[k], b[k], 1e-9));
    let m = done.after_setup("op1").unwrap().solid_mesh(10_000).unwrap();
    let (lo, hi) = mesh_bounds(&m);
    assert!(close3(lo, [10.0, 0.0, 0.0]) && close3(hi, [14.0, 10.0, 6.0]), "{lo:?} {hi:?}");
    // The stock's own box, moved into the design, is the same box here (the turn is square).
    let (blo, bhi) = done.after_setup("op1").unwrap().bounds().unwrap();
    assert!(close3([blo.x, blo.y, blo.z], lo) && close3([bhi.x, bhi.y, bhi.z], hi), "{blo:?} {bhi:?}");
    let m = done.after_setup("op2").unwrap().solid_mesh(10_000).unwrap();
    let (lo, hi) = mesh_bounds(&m);
    assert!(close3(lo, [10.0, 0.0, 0.0]) && close3(hi, [14.0, 5.0, 6.0]), "{lo:?} {hi:?}");
    assert!(near(m.volume(), 4.0 * 5.0 * 6.0, 1e-9));
}

// ---- Playback ----

/// The 100 × 40 × 20 plate at a 0.5 grid with two slots: at y = 10 down to z = 15, then at
/// y = 30 down to z = 12. Rapids at 6000 mm/min, so on the display clock each slot is:
/// rapid down from 30 (15 or 18 mm: 0.15 or 0.18 s), a 120 mm feed at 1000 (7.2 s), rapid up.
fn two_slots(keyframe_bytes: usize) -> (Playback, f64) {
    let plate = setup("op1", [0.0; 3], [1.0, 0.0, 0.0], Z, SetupStockKind::Box { min: [0.0; 3], max: [100.0, 40.0, 20.0], tenon: None });
    let tool = flat(10.0);
    let (a, b) = (slot("a", 10.0, 15.0), slot("b", 30.0, 12.0));
    let runs = [SetupRun { setup: &plate, operations: vec![OperationRun { toolpath: &a, tool: &tool }, OperationRun { toolpath: &b, tool: &tool }] }];
    let process = ProcessOptions { cell: Some(0.5), ..ProcessOptions::default() };
    let end = process::run(&runs, &[], &process, &|| false).unwrap().after_setup("op1").unwrap().volume();
    let options = PlaybackOptions { process, rapid_rate: 6000.0, keyframe_bytes, ..PlaybackOptions::default() };
    (Playback::build(&runs, &[], &options, &|| false).unwrap().unwrap(), end)
}

#[test]
fn a_playback_ends_with_the_stock_the_process_leaves_and_keeps_the_display_clock() {
    let plate = setup("op1", [0.0; 3], [1.0, 0.0, 0.0], Z, SetupStockKind::Box { min: [0.0; 3], max: [100.0, 40.0, 20.0], tenon: None });
    let tool = flat(10.0);
    let (a, b) = (slot("a", 10.0, 15.0), slot("b", 30.0, 12.0));
    let runs = [SetupRun { setup: &plate, operations: vec![OperationRun { toolpath: &a, tool: &tool }, OperationRun { toolpath: &b, tool: &tool }] }];
    let process = ProcessOptions { cell: Some(0.5), ..ProcessOptions::default() };
    let done = process::run(&runs, &[], &process, &|| false).unwrap();
    let p = Playback::build(
        &runs,
        &[],
        &PlaybackOptions { process, rapid_rate: 6000.0, keyframe_bytes: 64 << 20, ..PlaybackOptions::default() },
        &|| false,
    )
    .unwrap()
    .unwrap();
    assert!(p.notes().is_empty(), "{:?}", p.notes());
    // Slot a: 0.15 + 7.2 + 0.15 = 7.5 s. The move to slot b's start is b's first move, which only
    // places the tool (no time). Slot b: 0.18 + 7.2 + 0.18 = 7.56 s.
    let ops = p.operations();
    assert_eq!(ops.iter().map(|o| o.operation.as_str()).collect::<Vec<_>>(), ["a", "b"]);
    assert!(near(ops[0].start, 0.0, 1e-12) && near(ops[0].end, 7.5, 1e-9), "{ops:?}");
    assert!(near(ops[1].start, 7.5, 1e-9) && near(ops[1].end, 15.06, 1e-9), "{:?}", (ops[1].start, ops[1].end));
    assert!(near(p.duration(), 15.06, 1e-9));
    // Column for column the stock the process leaves, at the end and at the operation's end.
    // `process::run` cuts each operation's spans in batches across cores; the playback cuts from
    // its kept copies in batches of its own, so this is also batch against batch. That the stock
    // never grows over time is checked in `a_playback_finds_the_tool_and_cuts_only_as_far_as_it_has_come`.
    let none = || false;
    assert_eq!(p.stock_at(p.duration(), &none).unwrap().dexels, done.after_setup("op1").unwrap().dexels);
    assert_eq!(p.stock_at(7.5, &none).unwrap().dexels, done.after("op1", "a").unwrap().dexels);
    assert_eq!(p.stock_at(0.0, &none).unwrap().dexels, done.start("op1").unwrap().dexels);
    // A stop is honoured wherever it is asked, a kept copy with nothing left to cut included
    // (the start, and the end with a budget that keeps it).
    let stop = || true;
    for t in [0.0, 7.5, p.duration()] {
        assert!(p.stock_at(t, &stop).is_none(), "{t}");
    }
}

/// George, 2026-12-24: the spindle "straight up collides", and the simulation "doesn't even remove the
/// stock where it's colliding". A slot along the side of a block, the machine's spindle over it 10 mm
/// down in the block and 40 mm out.
#[test]
fn a_playback_takes_away_what_a_spindle_runs_into_and_tells_which_faces_it_left() {
    let block = setup("op1", [0.0; 3], [1.0, 0.0, 0.0], Z, SetupStockKind::Box { min: [0.0; 3], max: [100.0, 40.0, 20.0], tenon: None });
    // 25 mm long on a thread of holder 5 high: its spindle's face is at Z 10 with the tip at -20.
    let bare = tool(ToolKind::FlatEndMill, 10.0, 0.0, 25.0, 25.0, 10.0);
    let segments = vec![HolderSegment { height: 5.0, lower_diameter: 0.2, upper_diameter: 0.2 }];
    let cutting = Tool { holder: Some(Holder { description: "h".into(), product_id: None, segments }), ..bare.clone() };
    let side = path(vec![rapid([-60.0, 0.0, 60.0]), rapid([-60.0, 0.0, -20.0]), line([160.0, 0.0, -20.0]), rapid([160.0, 0.0, 60.0])]);
    let runs = [SetupRun { setup: &block, operations: vec![OperationRun { toolpath: &side, tool: &cutting }] }];
    let bare_runs = [SetupRun { setup: &block, operations: vec![OperationRun { toolpath: &side, tool: &bare }] }];
    let play_of = |runs: &[SetupRun<'_>], spindle: bool, keyframe_bytes: usize| {
        let mut process = ProcessOptions { cell: Some(0.5), ..ProcessOptions::default() };
        if spindle {
            let rings = vec![SpindleRing { from: 0.0, to: 100.0, radius: 20.0 }];
            process.spindles.insert("op1".into(), SpindleShape { rings, boxes: Vec::new() });
        }
        Playback::build(runs, &[], &PlaybackOptions { process, keyframe_bytes, ..PlaybackOptions::default() }, &|| false).unwrap().unwrap()
    };
    let play = |spindle: bool, keyframe_bytes: usize| play_of(&runs, spindle, keyframe_bytes);
    let never = || false;
    let (clear, hit) = (play(false, 1 << 20), play(true, 1 << 20));
    let end = clear.duration();
    let clean = clear.played_stock(end, &never).unwrap();
    assert!(clean.untouched.is_none(), "nothing but the flutes was in the stock");
    let struck = hit.played_stock(end, &never).unwrap();
    assert_eq!(struck.untouched.as_ref(), Some(&clean.stock.dexels), "what the flutes alone leave is kept beside it");
    // The top 10 mm gone 20 mm in from the side; the flutes reach only up to there.
    let gone = clean.stock.volume() - struck.stock.volume();
    assert!((gone - 100.0 * 20.0 * 10.0).abs() < 100.0 * 10.0, "{gone}");
    assert_eq!(play(true, 1).played_stock(end, &never).unwrap().stock.dexels, struck.stock.dexels, "the same whatever copies are kept");
    // Halfway, asked after the end (a jump back) and from other kept copies, it is the same picture.
    let half = hit.played_stock(end * 0.5, &never).unwrap();
    assert!(half.untouched.is_some() && half.stock.volume() > struck.stock.volume());
    let fresh = play(true, 1).played_stock(end * 0.5, &never).unwrap();
    assert!(fresh.stock.dexels == half.stock.dexels && fresh.untouched == half.untouched);
    let again = hit.played_stock(end, &never).unwrap();
    assert!(again.stock.dexels == struck.stock.dexels && again.untouched == struck.untouched);
    // With no holder nobody knows how low the spindle comes, so it is not shown to cut.
    let unknown = play_of(&bare_runs, true, 1 << 20).played_stock(end, &never).unwrap();
    assert!(unknown.untouched.is_none());
    // Before the tool comes down there is nothing gone.
    assert!(hit.played_stock(0.0, &never).unwrap().untouched.is_none());
    // The faces it left, and no others: the floor at Z 10 and the wall 20 mm in.
    let picture = struck.stock.dexels.picture(200_000).unwrap();
    let red = picture.facing(&struck.stock.dexels, struck.untouched.as_ref().unwrap());
    assert!(red.len() == picture.triangles.len() && red.iter().any(|r| *r), "{red:?}");
    for (t, red) in picture.triangles.iter().zip(&red) {
        let p = t.map(|k| picture.positions[k as usize]);
        let floor = p.iter().all(|p| near(p[2], 10.0, 1e-6));
        let wall = p.iter().all(|p| near(p[1], 20.0, 0.6) && p[2] >= 10.0 - 1e-6);
        assert_eq!(*red, floor || wall, "{p:?}");
    }
}

/// George (2026-12-31): a holder through the stock leaves "a little red divot"; a shank that rubs
/// shows too, "but I don't think it should be red". A slot 24 deep with a tool cutting 8 of it: its
/// shank, as wide as it cuts, is wider than a step cut above, and its holder goes in 4 further up.
#[test]
fn a_bite_out_of_the_stock_tells_a_rubbing_shank_from_a_holder() {
    let block = setup("op1", [0.0; 3], [1.0, 0.0, 0.0], Z, SetupStockKind::Box { min: [0.0; 3], max: [60.0, 60.0, 30.0], tenon: None });
    // 10 wide where it cuts, a 14 shank from 8 up to 20, then a 30 holder.
    let bare = tool(ToolKind::FlatEndMill, 10.0, 0.0, 8.0, 20.0, 14.0);
    let segments = vec![HolderSegment { height: 30.0, lower_diameter: 30.0, upper_diameter: 30.0 }];
    let held = Tool { holder: Some(Holder { description: "h".into(), product_id: None, segments }), ..bare };
    // The first slot has the shank in 6 deep, the second the holder too, 4 deep.
    let slot = |y: f64, z: f64| vec![rapid([-30.0, y, 60.0]), rapid([-30.0, y, z]), line([90.0, y, z]), rapid([90.0, y, 60.0])];
    let both = path([slot(15.0, 16.0), slot(42.0, 6.0)].concat());
    let runs = [SetupRun { setup: &block, operations: vec![OperationRun { toolpath: &both, tool: &held }] }];
    let options = ProcessOptions { cell: Some(0.5), ..ProcessOptions::default() };
    let never = || false;
    let done = run_ends(&runs, &[], &options, &never).unwrap();
    let stock = done.after_setup("op1").unwrap();
    let bite_of = |moves: &[usize], driven: &[usize]| {
        bitten(stock, &[Bite { toolpath: &both, tool: &held, setup: &block, spindle: None, moves, driven }], &options, &never)
    };
    let bite = |moves: &[usize]| bite_of(moves, &[]);
    // Moves that met nothing, or none, leave no bite.
    assert!(bite(&[]).is_none() && bite(&[0, 3]).is_none());
    // The shank alone: as wide as itself over the flutes, orange and nothing red.
    let rub = bite(&[2]).unwrap();
    let gone = |p: &PlayedStock| stock.dexels.volume() - p.stock.dexels.volume();
    assert!(rub.rubbed.is_none() && near(gone(&rub), 60.0 * 14.0 * 6.0, 60.0 * 6.0), "{}", gone(&rub));
    let kinds = |p: &PlayedStock| {
        let picture = p.stock.dexels.picture(400_000).unwrap();
        let of = picture.struck(&p.stock.dexels, p.untouched.as_ref().unwrap(), p.rubbed.as_ref());
        let middle = |t: &[u32; 3]| -> [f64; 3] { std::array::from_fn(|k| t.iter().map(|c| picture.positions[*c as usize][k]).sum::<f64>() / 3.0) };
        picture.triangles.iter().map(middle).zip(of).collect::<Vec<_>>()
    };
    let of = kinds(&rub);
    assert!(of.iter().any(|(_, s)| *s == Struck::Rubbed) && of.iter().all(|(p, s)| *s == Struck::No || (*s == Struck::Rubbed && p[1] < 28.0)));
    // Driven in, not only rubbing, it takes the same away and is red.
    let deep = bite_of(&[2], &[2]).unwrap();
    assert!(deep.stock.dexels == rub.stock.dexels && deep.untouched == rub.untouched);
    let of = kinds(&deep);
    assert!(of.iter().any(|(_, s)| *s == Struck::Hit) && of.iter().all(|(_, s)| *s != Struck::Rubbed));
    // Both: the holder's floor at 26 is red, the shank's step at 14 in its slot orange.
    let all = bite(&[2, 6]).unwrap();
    let of = kinds(&all);
    let at = |z: f64| of.iter().filter(move |(p, _)| p[1] > 30.0 && near(p[2], z, 1e-6)).map(|(_, s)| *s).collect::<Vec<_>>();
    assert!(!at(26.0).is_empty() && at(26.0).iter().all(|s| *s == Struck::Hit), "{:?}", at(26.0));
    assert!(!at(14.0).is_empty() && at(14.0).iter().all(|s| *s == Struck::Rubbed), "{:?}", at(14.0));
    assert!(of.iter().all(|(p, s)| near(p[2], 30.0, 1e-6) <= (*s == Struck::No)), "the top is as it was");
    // As the playback of the same toolpath leaves it.
    let played = Playback::build(&runs, &[], &PlaybackOptions { process: options.clone(), ..PlaybackOptions::default() }, &never).unwrap().unwrap();
    let end = played.played_stock(played.duration(), &never).unwrap();
    assert!(end.stock.dexels == all.stock.dexels && end.untouched == all.untouched && end.rubbed == all.rubbed);
}

/// A slot in passes, its tool's shank, holder and the spindle all in the block: what is kept for the
/// flutes alone is what they leave by themselves, wherever it is cut from, and takes little room.
#[test]
fn the_stock_as_the_flutes_leave_it_comes_back_from_the_few_columns_kept_of_it() {
    let block = setup("op1", [0.0; 3], [1.0, 0.0, 0.0], Z, SetupStockKind::Box { min: [0.0; 3], max: [100.0, 80.0, 40.0], tenon: None });
    let bare = tool(ToolKind::FlatEndMill, 10.0, 0.0, 8.0, 20.0, 12.0);
    let segments = vec![HolderSegment { height: 5.0, lower_diameter: 16.0, upper_diameter: 16.0 }];
    let held = Tool { holder: Some(Holder { description: "h".into(), product_id: None, segments }), ..bare.clone() };
    let mut moves = vec![rapid([-10.0, 40.0, 60.0])];
    for z in [34.0, 28.0, 22.0, 16.0, 10.0] {
        moves.extend([rapid([-10.0, 40.0, z]), line([110.0, 40.0, z]), rapid([110.0, 40.0, 60.0]), rapid([-10.0, 40.0, 60.0])]);
    }
    let slot = path(moves);
    let play = |cutting: &Tool, hits: bool, keyframe_bytes: usize| {
        let mut process = ProcessOptions { cell: Some(0.5), ..ProcessOptions::default() };
        if hits {
            let rings = vec![SpindleRing { from: 0.0, to: 100.0, radius: 20.0 }];
            process.spindles.insert("op1".into(), SpindleShape { rings, boxes: Vec::new() });
        }
        let runs = [SetupRun { setup: &block, operations: vec![OperationRun { toolpath: &slot, tool: cutting }] }];
        let p = Playback::build(&runs, &[], &PlaybackOptions { process, keyframe_bytes, ..PlaybackOptions::default() }, &|| false);
        p.unwrap().unwrap()
    };
    let never = || false;
    // The shank and holder left out: only the flutes cut.
    let thin = Tool { holder: None, shaft_diameter: 1.0, ..bare.clone() };
    let (alone, few, many) = (play(&thin, false, 64 << 20), play(&held, true, 1), play(&held, true, 64 << 20));
    assert!(few.keyframes() == 1 && many.keyframes() > 5, "{} {}", few.keyframes(), many.keyframes());
    let mut struck = 0;
    for k in 0..=24 {
        let t = alone.duration() * f64::from(k) / 24.0;
        let clean = alone.played_stock(t, &never).unwrap();
        assert!(clean.untouched.is_none(), "at {t}");
        for p in [&few, &many] {
            let got = p.played_stock(t, &never).unwrap();
            assert!(got.untouched.as_ref().unwrap_or(&got.stock.dexels) == &clean.stock.dexels, "at {t}");
            struck += usize::from(got.untouched.is_some());
        }
        assert!(few.stock_at(t, &never).unwrap().dexels == many.stock_at(t, &never).unwrap().dexels, "at {t}");
    }
    assert!(struck > 10, "{struck}");
    // Only what is cut is kept of a copy: two whole stocks would be 200 by 160 columns twice.
    let kept = many.kept_bytes() / (many.keyframes() - 1);
    assert!(kept < 200 * 160 * 40 / 3, "{kept} bytes a copy");
}

#[test]
fn a_stock_is_meshed_the_same_every_time_and_from_any_kept_copy() {
    // A budget of one byte keeps only the start, so every stock is cut from it; a large one keeps
    // many copies. Each moment's stock is the same, and so is its mesh, triangle for triangle.
    let (few, _) = two_slots(1);
    let (many, _) = two_slots(64 << 20);
    assert!(few.keyframes() < many.keyframes(), "{} {}", few.keyframes(), many.keyframes());
    let none = || false;
    for k in 0..=12 {
        let t = few.duration() * f64::from(k) / 12.0;
        let (a, b) = (few.stock_at(t, &none).unwrap(), many.stock_at(t, &none).unwrap());
        assert_eq!(a.dexels, b.dexels, "at {t}");
        let (ma, mb) = (a.solid_mesh(100_000).unwrap(), b.solid_mesh(100_000).unwrap());
        assert_eq!(ma, mb, "at {t}");
        assert_eq!(ma, a.solid_mesh(100_000).unwrap(), "at {t}");
    }
}

#[test]
fn a_planned_playback_plays_at_once_and_its_copies_come_behind_with_the_same_stock() {
    let (built, _) = two_slots(64 << 20);
    let plate = setup("op1", [0.0; 3], [1.0, 0.0, 0.0], Z, SetupStockKind::Box { min: [0.0; 3], max: [100.0, 40.0, 20.0], tenon: None });
    let tool = flat(10.0);
    let (a, b) = (slot("a", 10.0, 15.0), slot("b", 30.0, 12.0));
    let runs = [SetupRun { setup: &plate, operations: vec![OperationRun { toolpath: &a, tool: &tool }, OperationRun { toolpath: &b, tool: &tool }] }];
    let process = ProcessOptions { cell: Some(0.5), ..ProcessOptions::default() };
    let options = PlaybackOptions { process, rapid_rate: 6000.0, keyframe_bytes: 64 << 20, ..PlaybackOptions::default() };
    let planned = Playback::plan(&runs, &[], &options, &|| false).unwrap().unwrap();
    // Before any copy: only the uncut stock is kept, and every moment is cut from it.
    assert!(!planned.prepared() && planned.keyframes() == 1 && planned.kept_bytes() == 0);
    assert_eq!(planned.duration(), built.duration());
    let none = || false;
    let times: Vec<f64> = (0..=10).map(|k| built.duration() * f64::from(k) / 10.0).collect();
    for &t in &times {
        assert_eq!(planned.stock_at(t, &none).unwrap().dexels, built.stock_at(t, &none).unwrap().dexels, "at {t}");
    }
    // A stop part way keeps what is made; asked again it carries on to the same copies.
    let asked = std::cell::Cell::new(0usize);
    let stop_soon = || {
        asked.set(asked.get() + 1);
        asked.get() > 3
    };
    assert!(planned.prepare(&stop_soon).is_none());
    assert!(!planned.prepared());
    let end = planned.prepare(&none).unwrap();
    assert!(planned.prepared());
    assert_eq!(end.dexels, built.stock_at(built.duration(), &none).unwrap().dexels);
    assert_eq!((planned.keyframes(), planned.kept_bytes()), (built.keyframes(), built.kept_bytes()));
    for &t in &times {
        assert_eq!(planned.stock_at(t, &none).unwrap().dexels, built.stock_at(t, &none).unwrap().dexels, "at {t}");
    }
    // Once done, it only gives the end again.
    assert_eq!(planned.prepare(&none).unwrap().dexels, end.dexels);
    assert_eq!(planned.keyframes(), built.keyframes());
}

#[test]
fn a_playback_finds_the_tool_and_cuts_only_as_far_as_it_has_come() {
    let (p, end) = two_slots(64 << 20);
    let none = || false;
    // Half way along slot a's feed: 0.15 + 3.6 s. The tip is at x = −10 + 60 = 50, y 10, z 15.
    let at = p.pose_at(3.75).unwrap();
    assert_eq!(at.operation, 0);
    assert!(!at.pose.rapid && near(at.feed, 1000.0, 1e-12));
    assert!(near(at.pose.tip.x, 50.0, 1e-9) && near(at.pose.tip.y, 10.0, 1e-9) && near(at.pose.tip.z, 15.0, 1e-9), "{:?}", at.pose.tip);
    assert!(near(at.pose.axis.z, 1.0, 1e-12));
    // The slot is cut behind the tool (x = 20) and not yet ahead of it (x = 80): its far side is
    // at x = 55, the tool's radius ahead of the tip.
    let s = p.stock_at(3.75, &none).unwrap();
    assert!(!s.dexels.contains(Vec3::new(20.0, 10.0, 17.5)) && s.dexels.contains(Vec3::new(80.0, 10.0, 17.5)));
    assert!(!s.dexels.contains(Vec3::new(54.0, 10.0, 17.5)) && s.dexels.contains(Vec3::new(56.0, 10.0, 17.5)));
    // Half the slot inside the plate (x 0..55 of 100) is gone: 55 × 10 × 5 less the corners the
    // round tool leaves at its front (10 × 5 × (10 − 25π/4 ÷ ... ) is under 6 mm² × 5 deep).
    let cut = 80_000.0 - s.volume();
    assert!(cut > 55.0 * 10.0 * 5.0 - 60.0 - 30.0 && cut < 55.0 * 10.0 * 5.0 + 30.0, "{cut}");
    // On the rapid down into slot b (7.5 + 0.09 s: 9 of 18 mm), the tool is a rapid in b.
    let at = p.pose_at(7.59).unwrap();
    assert!(at.operation == 1 && at.pose.rapid && near(at.pose.tip.z, 21.0, 1e-9) && at.feed == 0.0, "{at:?}");
    assert!(p.tool_at(7.59).is_some());
    // The stock never grows as time goes on, and ends at the process's.
    let mut last = f64::INFINITY;
    for k in 0..=40 {
        let v = p.stock_at(p.duration() * f64::from(k) / 40.0, &none).unwrap().volume();
        assert!(v <= last + 1e-9, "at step {k}: {v} after {last}");
        last = v;
    }
    assert!(near(last, end, 1e-9));
}

#[test]
fn the_tail_is_the_stretch_just_behind_the_tool() {
    let (p, _) = two_slots(64 << 20);
    let length = |tail: &[crate::motion::Span]| tail.iter().map(crate::motion::Span::length).sum::<f64>();
    let joined = |t: f64, tail: &[crate::motion::Span]| {
        assert!(tail.windows(2).all(|w| (w[0].to - w[1].from).len() < 1e-9), "{tail:?}");
        assert!((tail.last().unwrap().to - p.pose_at(t).unwrap().pose.tip).len() < 1e-9, "it ends at the tool");
    };
    // Half way along slot a's feed, 60 mm in at 1000 mm/min: a second is 16.67 mm.
    let second = p.tail_at(3.75, 1.0, 0.0, 1e3);
    joined(3.75, &second);
    assert!(second.len() == 1 && near(length(&second), 1000.0 / 60.0, 1e-9) && near(second[0].to.x, 50.0, 1e-9), "{second:?}");
    // At least so long, and at most.
    assert!(near(length(&p.tail_at(3.75, 1.0, 30.0, 1e3)), 30.0, 1e-9));
    assert!(near(length(&p.tail_at(3.75, 1.0, 0.0, 5.0)), 5.0, 1e-9));
    // Longer than the cut so far: back over the rapid before it too, to the toolpath's start.
    let whole = p.tail_at(3.75, 1e6, 0.0, 1e6);
    joined(3.75, &whole);
    assert!(whole.len() > 1 && whole[0].rapid && !whole[whole.len() - 1].rapid, "{whole:?}");
    // In the second slot nothing of the first one is left.
    let b = p.operations()[1].start;
    assert!(near(length(&p.tail_at(b, 1.0, 10.0, 1e3)), 0.0, 1e-9), "just changed tools");
    let first = p.tail_at(p.duration(), 1e6, 0.0, 1e6);
    joined(p.duration(), &first);
    assert!((first[0].from - p.pose_at(b).unwrap().pose.tip).len() < 1e-9, "{first:?}");
    // Any time and any length is taken.
    for t in [f64::NAN, -3.0, 0.0, 1e99] {
        for want in [f64::NAN, -1.0, 0.0, f64::INFINITY] {
            assert!(p.tail_at(t, want, want, want).iter().all(|s| s.from.x.is_finite() && s.to.x.is_finite()), "{t} {want}");
        }
    }
}

#[test]
fn a_playback_gives_the_same_stock_whatever_copies_it_keeps() {
    // With no room for copies only the uncut stock is kept, and every answer is cut from the
    // start; with room, from the nearest copy. Both must agree at any time.
    let ((few, _), (many, _)) = (two_slots(1), two_slots(usize::MAX));
    assert_eq!(few.keyframes(), 1);
    assert!(many.keyframes() >= 3, "{}", many.keyframes());
    let none = || false;
    // Times from a fixed sequence (a multiplicative step modulo 1), ends and boundaries included.
    let mut times = vec![0.0, 0.15, 7.35, 7.5, 7.68, 15.06];
    let mut x = 0.137_f64;
    for _ in 0..12 {
        x = (x * 7.31 + 0.211).fract();
        times.push(x * few.duration());
    }
    for t in times {
        assert_eq!(few.stock_at(t, &none).unwrap().dexels, many.stock_at(t, &none).unwrap().dexels, "at {t}");
    }
}

#[test]
fn a_playback_cuts_the_same_on_one_core_and_on_many() {
    // Between copies the spans are cut in strips across the cores; each column still sees the
    // same spans in the same order, so the copies and every answer are the same.
    use solidcraft_cam_par::with_threads;
    let (one, _) = with_threads(1, || two_slots(usize::MAX));
    let (many, _) = with_threads(4, || two_slots(usize::MAX));
    assert_eq!(one.keyframes(), many.keyframes());
    let none = || false;
    let mut x = 0.291_f64;
    let mut times = vec![0.0, 7.5, one.duration()];
    for _ in 0..10 {
        x = (x * 5.77 + 0.173).fract();
        times.push(x * one.duration());
    }
    for t in times {
        let (a, b) = (one.stock_at(t, &none).unwrap(), with_threads(4, || many.stock_at(t, &none)).unwrap());
        assert_eq!(a.dexels, b.dexels, "at {t}");
    }
}

#[test]
fn a_playback_takes_any_time_and_stops_when_asked() {
    let (p, end) = two_slots(1);
    let none = || false;
    // Times that are no number, before the start or past the end are brought into the playback.
    let start = p.pose_at(0.0).unwrap();
    for t in [f64::NAN, -5.0, f64::NEG_INFINITY] {
        assert_eq!(p.pose_at(t), Some(start), "{t}");
        assert!(near(p.stock_at(t, &none).unwrap().volume(), 80_000.0, 1e-6), "{t}");
    }
    let last = p.pose_at(p.duration()).unwrap();
    for t in [1e99, f64::INFINITY] {
        assert_eq!(p.pose_at(t), Some(last), "{t}");
        assert!(near(p.stock_at(t, &none).unwrap().volume(), end, 1e-9), "{t}");
    }
    // Asked to stop: no stock (there are spans to cut from the one copy), and no playback.
    assert!(p.stock_at(p.duration(), &|| true).is_none());
    let plate = setup("op1", [0.0; 3], [1.0, 0.0, 0.0], Z, SetupStockKind::Box { min: [0.0; 3], max: [100.0, 40.0, 20.0], tenon: None });
    let tool = flat(10.0);
    let a = slot("a", 10.0, 15.0);
    let runs = [SetupRun { setup: &plate, operations: vec![OperationRun { toolpath: &a, tool: &tool }] }];
    assert!(Playback::build(&runs, &[], &PlaybackOptions::default(), &|| true).unwrap().is_none());
    // Refused in words: no setup, a rapid rate of nothing.
    assert!(matches!(Playback::build(&[], &[], &PlaybackOptions::default(), &none), Err(SimError::Stock(_))));
    let zero = PlaybackOptions { rapid_rate: 0.0, ..PlaybackOptions::default() };
    assert!(matches!(Playback::build(&runs, &[], &zero, &none), Err(SimError::Option { name: "rapid_rate", .. })));
    // A setup with no operation plays nothing: no pose, the uncut stock.
    let empty = [SetupRun { setup: &plate, operations: vec![] }];
    let half = PlaybackOptions { process: ProcessOptions { cell: Some(0.5), ..ProcessOptions::default() }, ..PlaybackOptions::default() };
    let p = Playback::build(&empty, &[], &half, &none).unwrap().unwrap();
    assert!(p.duration() == 0.0 && p.pose_at(0.0).is_none() && p.tool_at(0.0).is_none());
    assert!(near(p.stock_at(3.0, &none).unwrap().volume(), 80_000.0, 1e-6));
}

#[test]
fn a_playback_names_what_it_leaves_out_and_plays_the_rest() {
    let plate = setup("op1", [0.0; 3], [1.0, 0.0, 0.0], Z, SetupStockKind::Box { min: [0.0; 3], max: [100.0, 40.0, 20.0], tenon: None });
    let tool = flat(10.0);
    // A tool with no diameter cannot be simulated; a feed move with no feed has no speed.
    let broken = flat(0.0);
    let a = slot("a", 10.0, 15.0);
    let mut unfed = path(vec![rapid([-10.0, 30.0, 30.0]), rapid([-10.0, 30.0, 12.0]), mv(MoveKind::Linear, [110.0, 30.0, 12.0], 0.0)]);
    unfed.operation = "unfed".into();
    let mut bad = slot("bad", 20.0, 15.0);
    bad.operation = "bad".into();
    let runs = [SetupRun {
        setup: &plate,
        operations: vec![
            OperationRun { toolpath: &a, tool: &tool },
            OperationRun { toolpath: &bad, tool: &broken },
            OperationRun { toolpath: &unfed, tool: &tool },
        ],
    }];
    let options = PlaybackOptions {
        process: ProcessOptions { cell: Some(0.5), ..ProcessOptions::default() },
        rapid_rate: 6000.0,
        keyframe_bytes: 1 << 20,
        ..PlaybackOptions::default()
    };
    let p = Playback::build(&runs, &[], &options, &|| false).unwrap().unwrap();
    assert_eq!(p.operations().iter().map(|o| o.operation.as_str()).collect::<Vec<_>>(), ["a", "unfed"]);
    assert_eq!(p.notes().len(), 2, "{:?}", p.notes());
    assert!(p.notes()[0].starts_with("bad: left out of the playback"), "{:?}", p.notes());
    assert!(p.notes()[1].starts_with("unfed: 1 feed moves have no usable feed"), "{:?}", p.notes());
    // The unfed 120 mm is played at the rapid rate: 0.18 + 1.2 s after slot a's 7.5.
    assert!(near(p.duration(), 7.5 + 0.18 + 1.2, 1e-9), "{}", p.duration());
    // Both played slots are cut; the left-out one is not.
    let s = p.stock_at(p.duration(), &|| false).unwrap();
    assert!(!s.dexels.contains(Vec3::new(50.0, 10.0, 17.5)) && !s.dexels.contains(Vec3::new(50.0, 30.0, 14.0)));
    assert!(s.dexels.contains(Vec3::new(50.0, 20.0, 17.5)));
}

#[test]
fn a_playback_of_a_flipped_setup_starts_from_the_stock_the_first_left() {
    let opts = ProcessOptions { cell: Some(0.5), ..ProcessOptions::default() };
    let top = setup("op1", [0.0; 3], [1.0, 0.0, 0.0], Z, SetupStockKind::Box { min: [0.0; 3], max: [100.0, 40.0, 20.0], tenon: None });
    let flip = setup(
        "op2",
        [0.0, 40.0, 0.0],
        [1.0, 0.0, 0.0],
        [0.0, 0.0, -1.0],
        SetupStockKind::FromSetup { setup: "op1".into(), cuts: Vec::new(), tenon: None },
    );
    let tool = flat(10.0);
    let (a, b) = (slot("slot-top", 20.0, 15.0), slot("slot-bottom", 20.0, -5.0));
    let runs = [
        SetupRun { setup: &top, operations: vec![OperationRun { toolpath: &a, tool: &tool }] },
        SetupRun { setup: &flip, operations: vec![OperationRun { toolpath: &b, tool: &tool }] },
    ];
    let done = process::run(&runs, &[], &opts, &|| false).unwrap();
    let p = Playback::build(
        &runs,
        &[],
        &PlaybackOptions { process: opts, rapid_rate: 6000.0, keyframe_bytes: 1 << 20, ..PlaybackOptions::default() },
        &|| false,
    )
    .unwrap()
    .unwrap();
    // Only the flipped setup is played, from the stock with the top slot already in it.
    assert_eq!(p.operations().len(), 1);
    let none = || false;
    assert_eq!(p.stock_at(0.0, &none).unwrap().dexels, done.after_setup("op1").unwrap().dexels);
    assert_eq!(p.stock_at(p.duration(), &none).unwrap().dexels, done.after_setup("op2").unwrap().dexels);
    // The tool is shown where it is in the design: under the plate, pointing down. Half way
    // along the feed its tip is at WCS (50, 20, −5), which is design (50, 40 − 20, 5).
    let feed_mid = p.operations()[0].start + (p.duration() - p.operations()[0].start) / 2.0;
    let at = p.pose_at(feed_mid).unwrap();
    assert!(near(at.pose.tip.x, 50.0, 1e-9) && near(at.pose.tip.y, 20.0, 1e-9) && near(at.pose.tip.z, 5.0, 1e-9), "{:?}", at.pose.tip);
    assert!(near(at.pose.axis.z, -1.0, 1e-12), "{:?}", at.pose.axis);
}

#[test]
fn a_playback_gives_a_tilt_in_place_its_time_and_cuts_it_at_the_end() {
    // The tool plunges to z = 15, then leans 20° over without its tip moving. That last span has
    // no length: it takes its time from the rotary rate (20° at 3000°/min = 0.4 s), and the stock
    // at the end must still be the process's, cut by the lean as well.
    let plate = setup("op1", [0.0; 3], [1.0, 0.0, 0.0], Z, SetupStockKind::Box { min: [0.0; 3], max: [100.0, 40.0, 20.0], tenon: None });
    let tool = flat(10.0);
    let lean = [0.0, 20f64.to_radians().sin(), 20f64.to_radians().cos()];
    let mut t = path(vec![
        rapid([50.0, 20.0, 30.0]),
        line([50.0, 20.0, 15.0]),
        Move { role: solidcraft_cam_model::MoveRole::Auto, kind: MoveKind::Linear, to: [50.0, 20.0, 15.0], axis: lean, feed: 1000.0 },
    ]);
    t.operation = "lean".into();
    let runs = [SetupRun { setup: &plate, operations: vec![OperationRun { toolpath: &t, tool: &tool }] }];
    let process = ProcessOptions { cell: Some(0.5), ..ProcessOptions::default() };
    let done = process::run(&runs, &[], &process, &|| false).unwrap();
    let p = Playback::build(&runs, &[], &PlaybackOptions { process, rapid_rate: 6000.0, ..PlaybackOptions::default() }, &|| false).unwrap().unwrap();
    assert!(p.notes().is_empty(), "{:?}", p.notes());
    // The plunge is 15 mm at 1000 (0.9 s), the lean 0.4 s.
    assert!(near(p.duration(), 1.3, 1e-9), "{}", p.duration());
    let none = || false;
    let (plunged, end) = (p.stock_at(0.9, &none).unwrap(), p.stock_at(p.duration(), &none).unwrap());
    assert_eq!(end.dexels, done.after_setup("op1").unwrap().dexels);
    // The lean itself cuts (the flat tip's edge swings down), so the end is not the plunge's stock.
    assert!(end.volume() < plunged.volume() - 1.0, "{} after {}", end.volume(), plunged.volume());
    // Half way through the lean the tool leans 10° and the stock is between the two.
    let at = p.pose_at(1.1).unwrap();
    assert!(near(at.pose.axis.z, 10f64.to_radians().cos(), 1e-9) && near(at.pose.tip.z, 15.0, 1e-9), "{at:?}");
    let mid = p.stock_at(1.1, &none).unwrap().volume();
    assert!(mid <= plunged.volume() + 1e-9 && mid >= end.volume() - 1e-9, "{mid}");
    // Times past the end are the end, tilt and all.
    assert_eq!(p.stock_at(1e9, &none).unwrap().dexels, end.dexels);
    // A rotary rate that is no speed is refused.
    let bad = PlaybackOptions { rotary_rate: 0.0, ..PlaybackOptions::default() };
    assert!(matches!(Playback::build(&runs, &[], &bad, &none), Err(SimError::Option { name: "rotary_rate", .. })));
}

#[test]
fn a_playback_keeps_a_finite_clock_whatever_feed_a_move_carries() {
    // A feed so small that the move would take longer than a day (here 1e-300 mm/min: more
    // seconds than a number holds) is played at the rapid rate and noted, like a feed of 0.
    let plate = setup("op1", [0.0; 3], [1.0, 0.0, 0.0], Z, SetupStockKind::Box { min: [0.0; 3], max: [100.0, 40.0, 20.0], tenon: None });
    let tool = flat(10.0);
    for feed in [1e-300, 1e-3, f64::INFINITY, f64::NAN, -5.0] {
        let mut t = path(vec![rapid([-10.0, 30.0, 30.0]), rapid([-10.0, 30.0, 12.0]), mv(MoveKind::Linear, [110.0, 30.0, 12.0], feed)]);
        t.operation = "crawl".into();
        let runs = [SetupRun { setup: &plate, operations: vec![OperationRun { toolpath: &t, tool: &tool }] }];
        let options = PlaybackOptions {
            process: ProcessOptions { cell: Some(0.5), ..ProcessOptions::default() },
            rapid_rate: 6000.0,
            ..PlaybackOptions::default()
        };
        let p = Playback::build(&runs, &[], &options, &|| false).unwrap().unwrap();
        // 0.18 s down, then 120 mm at the rapid rate: 1.2 s.
        assert!(near(p.duration(), 1.38, 1e-9), "feed {feed}: {}", p.duration());
        assert_eq!(p.notes(), ["crawl: 1 feed moves have no usable feed and are played at the rapid rate"], "feed {feed}");
        // Every time in it still finds the tool and a stock.
        let at = p.pose_at(0.78).unwrap();
        assert!(near(at.pose.tip.x, 50.0, 1e-9), "feed {feed}: {at:?}");
        assert!(p.stock_at(0.78, &|| false).is_some());
    }
}

#[test]
fn a_playback_never_keeps_more_copies_than_its_memory_allows() {
    // Whatever the budget, the copies kept after the start add up to no more than it, and the
    // answers do not change.
    let (all, _) = two_slots(usize::MAX);
    assert!(all.kept_bytes() > 0);
    let none = || false;
    for budget in [1, all.kept_bytes() / all.keyframes(), all.kept_bytes() / 2, all.kept_bytes() - 1] {
        let (p, end) = two_slots(budget);
        assert!(p.kept_bytes() <= budget, "{} kept of {budget}", p.kept_bytes());
        assert!(p.keyframes() < all.keyframes(), "{budget}");
        for t in [0.0, 3.75, 7.5, 11.0, 15.06] {
            assert_eq!(p.stock_at(t, &none).unwrap().dexels, all.stock_at(t, &none).unwrap().dexels, "budget {budget} at {t}");
        }
        assert!(near(p.stock_at(p.duration(), &none).unwrap().volume(), end, 1e-9));
    }
    // A budget under one stock keeps the start alone.
    let (one, _) = two_slots(1);
    assert!(one.keyframes() == 1 && one.kept_bytes() == 0);
}

#[test]
fn a_playback_shows_a_tilted_operations_tool_on_the_surface_it_has_just_cut() {
    // A 3+2 slot in a plane tilted 30° about X through (0, 20, 20), 3 mm deep along the plane's
    // normal. Half way along it the tip is at plane (50, 0, −3): in the design
    // (50, 20 + 3·sin 30°, 20 − 3·cos 30°) = (50, 21.5, 17.40), the tool leaning with the plane.
    let plate = setup("op1", [0.0; 3], [1.0, 0.0, 0.0], Z, SetupStockKind::Box { min: [0.0; 3], max: [100.0, 40.0, 20.0], tenon: None });
    let tool = flat(10.0);
    let (s30, c30) = (0.5, 30f64.to_radians().cos());
    let mut t = path(vec![rapid([-10.0, 0.0, 10.0]), rapid([-10.0, 0.0, -3.0]), line([110.0, 0.0, -3.0]), rapid([110.0, 0.0, 10.0])]);
    t.operation = "tilted".into();
    t.work_plane = Some(([0.0, 20.0, 20.0], [1.0, 0.0, 0.0], [0.0, -s30, c30]));
    let runs = [SetupRun { setup: &plate, operations: vec![OperationRun { toolpath: &t, tool: &tool }] }];
    let process = ProcessOptions { cell: Some(0.5), ..ProcessOptions::default() };
    let done = process::run(&runs, &[], &process, &|| false).unwrap();
    let p = Playback::build(&runs, &[], &PlaybackOptions { process, rapid_rate: 6000.0, ..PlaybackOptions::default() }, &|| false).unwrap().unwrap();
    assert!(p.notes().is_empty(), "{:?}", p.notes());
    let none = || false;
    // 13 mm down at 6000 (0.13 s), then half of the 120 mm feed at 1000 (3.6 s).
    let at = p.pose_at(3.73).unwrap();
    let (tip, axis) = (at.pose.tip, at.pose.axis);
    assert!(near(tip.x, 50.0, 1e-9) && near(tip.y, 21.5, 1e-9) && near(tip.z, 20.0 - 3.0 * c30, 1e-9), "{tip:?}");
    assert!(near(axis.x, 0.0, 1e-12) && near(axis.y, -s30, 1e-12) && near(axis.z, c30, 1e-12), "{axis:?}");
    // The drawn tip sits on the cut floor to within a cell (0.5): a cell and a half under it
    // along the tool there is material, a cell and a half up the tool there is none.
    let s = p.stock_at(3.73, &none).unwrap();
    let along = |d: f64| Vec3::new(tip.x + d * axis.x, tip.y + d * axis.y, tip.z + d * axis.z);
    assert!(s.dexels.contains(along(-0.75)), "no material under the tip");
    assert!(!s.dexels.contains(along(0.75)), "material inside the tool");
    // Ahead of the tool (x = 80) the same spot above the floor is still stock.
    assert!(s.dexels.contains(Vec3::new(80.0, tip.y + 0.75 * axis.y, tip.z + 0.75 * axis.z)));
    assert_eq!(p.stock_at(p.duration(), &none).unwrap().dexels, done.after_setup("op1").unwrap().dexels);
}

#[test]
fn a_stock_drawn_with_its_dovetail_shows_the_undercut_and_leaves_the_stock_alone() {
    use solidcraft_cam_model::{StockAxis, Tenon};
    // A 100 × 40 × 20 block at a 0.5 grid whose bottom 5 mm is a tenon along X, 20 wide at its
    // top, flanks at 45°: at the bottom it is 30 wide. Each wedge is a 100 long prism whose
    // section is the 10 × 5 strip beside the tenon's top less the flank's 5 × 5 / 2 triangle.
    let s = DexelStock::boxed([0.0; 3], [100.0, 40.0, 20.0], 0.5).unwrap();
    let tenon = Tenon { width: 20.0, height: 5.0, angle: 45f64.to_radians(), along: StockAxis::X };
    let drawn = s.drawn_with_tenon([0.0; 3], [100.0, 40.0, 20.0], &tenon);
    assert!(near(s.volume(), 80_000.0, 1e-6), "the stock itself changed");
    let wedge = 100.0 * (10.0 * 5.0 - 12.5);
    // Stepped by the grid: within one cell's strip along each flank (100 × 0.5 × 5 at most).
    assert!((s.volume() - drawn.volume() - 2.0 * wedge).abs() < 2.0 * 250.0, "{}", s.volume() - drawn.volume());
    // Inside the tenon and the block above: material. Beside the tenon's top: air, on both sides.
    for (y, z, material) in [(20.0, 2.0, true), (12.0, 4.0, true), (28.0, 4.0, true), (8.0, 4.0, false), (32.0, 4.0, false), (3.0, 1.0, false)] {
        assert_eq!(drawn.contains(Vec3::new(50.0, y, z)), material, "y {y} z {z}");
    }
    // Under the flank (y = 7 is 3 beside the tenon's top: the flank is at z = 2) there is tenon.
    assert!(drawn.contains(Vec3::new(50.0, 7.0, 1.0)) && !drawn.contains(Vec3::new(50.0, 7.0, 3.0)));
    // The block above the tenon is whole to its edges.
    assert!(drawn.contains(Vec3::new(50.0, 1.0, 6.0)) && drawn.contains(Vec3::new(50.0, 39.0, 19.0)));
    // Along Y the wedges are beside it in X; straight flanks take the whole strip.
    let square = Tenon { width: 20.0, height: 5.0, angle: 0.0, along: StockAxis::Y };
    let d = s.drawn_with_tenon([0.0; 3], [100.0, 40.0, 20.0], &square);
    assert!(near(s.volume() - d.volume(), 80.0 * 40.0 * 5.0, 1e-6));
    assert!(d.contains(Vec3::new(50.0, 3.0, 2.0)) && !d.contains(Vec3::new(20.0, 20.0, 2.0)));
    // Sizes that are no tenon draw the stock as it is.
    for bad in [Tenon { width: f64::NAN, ..tenon }, Tenon { height: -1.0, ..tenon }, Tenon { angle: 2.0, ..tenon }, Tenon { width: 0.0, ..tenon }] {
        assert_eq!(s.drawn_with_tenon([0.0; 3], [100.0, 40.0, 20.0], &bad), s, "{bad:?}");
    }
    assert_eq!(s.drawn_with_tenon([f64::NAN; 3], [100.0, 40.0, 20.0], &tenon), s);
}

#[test]
fn a_playback_steps_one_move_at_a_time_both_ways() {
    // Two slots: each is place (no time), rapid down, feed, rapid up. The moves start at
    // 0, 0.15, 7.35 | 7.5, 7.68, 14.88, and the playback ends at 15.06. The placing moves take no
    // time, so they share a stop with the rapid after them.
    let (p, _) = two_slots(1);
    let stops = [0.0, 0.15, 7.35, 7.5, 7.68, 14.88, 15.06];
    let mut t = 0.0;
    for want in &stops[1..] {
        t = p.step(t, true);
        assert!(near(t, *want, 1e-9), "{t} for {want}");
    }
    assert!(near(p.step(t, true), 15.06, 1e-9));
    for want in stops[..6].iter().rev() {
        t = p.step(t, false);
        assert!(near(t, *want, 1e-9), "{t} for {want}");
    }
    assert_eq!(p.step(t, false), 0.0);
    // From the middle of a move: forward to the next move's start, back to this one's.
    assert!(near(p.step(3.0, true), 7.35, 1e-9) && near(p.step(3.0, false), 0.15, 1e-9));
    // A time a hair off a stop (a slider, a frame clock) counts as on it.
    assert!(near(p.step(7.35 + 1e-12, false), 0.15, 1e-9) && near(p.step(7.35 - 1e-12, true), 7.5, 1e-9));
    // Any time is taken and the answer stays in the playback.
    for t in [f64::NAN, -3.0, f64::NEG_INFINITY] {
        assert!(near(p.step(t, true), 0.15, 1e-9) && p.step(t, false) == 0.0, "{t}");
    }
    for t in [1e99, f64::INFINITY] {
        assert!(near(p.step(t, true), 15.06, 1e-9) && near(p.step(t, false), 14.88, 1e-9), "{t}");
    }
    // Stepping forward always moves on until the end, and the stock there is the stop's stock.
    let none = || false;
    let at = p.step(7.5, true);
    assert_eq!(p.stock_at(at, &none).unwrap().dexels, p.stock_at(7.68, &none).unwrap().dexels);
}

#[test]
fn a_move_of_an_operation_has_its_time_on_the_playback_clock() {
    // The same two slots: in each, move 0 places the tool (no time), 1 is the rapid down, 2 the
    // feed and 3 the rapid up.
    let (p, _) = two_slots(1);
    let at = |op: &str, m: usize| p.time_of(op, m).unwrap();
    for (m, want) in [(0, 0.0), (1, 0.0), (2, 0.15), (3, 7.35)] {
        assert!(near(at("a", m), want, 1e-9), "a {m}: {}", at("a", m));
    }
    // The second slot starts where the first ends; its placing move takes no time, so it is
    // marked where the next move starts.
    for (m, want) in [(0, 7.5), (1, 7.5), (2, 7.68), (3, 14.88)] {
        assert!(near(at("b", m), want, 1e-9), "b {m}: {}", at("b", m));
    }
    // Past its last move: the operation's end. An operation not played has no time.
    assert!(near(at("a", 99), 7.5, 1e-9) && near(at("b", 99), 15.06, 1e-9));
    assert_eq!(p.time_of("c", 0), None);
}

/// A solid that answers only its distance and its box, like a part read from the model: no flat
/// disc measured whole, no boxes bounded.
struct DistanceOnly<S>(S);

impl<S: Obstacle> Obstacle for DistanceOnly<S> {
    fn signed_distance(&self, p: Vec3) -> Result<f64, ObstacleError> {
        self.0.signed_distance(p)
    }
    fn bounds(&self) -> (Vec3, Vec3) {
        self.0.bounds()
    }
}

#[test]
fn a_flat_tool_on_a_floor_and_along_a_wall_of_a_distance_only_solid_takes_bounded_work() {
    // A 100 × 60 block, top at z = 20, that answers distance alone. A 12 mm flat end mill comes
    // down onto the top and runs 40 mm with its bottom lying on it: the flat is the same
    // distance from the top all over (113 mm² of it), coming down and along. By the distance at
    // the cells' centres alone that took 6 023 332 cells (cells as small as the resolution all
    // over the flat at every pose within reach); measured from inside the tool, 342 205.
    let block = DistanceOnly(BoxSolid { min: Vec3::new(0.0, 0.0, 0.0), max: Vec3::new(100.0, 60.0, 20.0) });
    let floor = |z: f64| path(vec![rapid([30.0, 30.0, 40.0]), rapid([30.0, 30.0, z]), line([70.0, 30.0, z]), rapid([70.0, 30.0, 40.0])]);
    let opts = PartCheckOptions::default();
    let r = check_part(&floor(20.0), &flat(12.0), Some(&block), None, &opts).unwrap();
    assert!(r.events.is_empty(), "{:?}", r.events);
    assert!((0.0..=opts.resolution).contains(&r.min_clearance[2].unwrap()), "{:?}", r.min_clearance[2]);
    assert!(r.cells_searched < 400_000, "{} cells", r.cells_searched);
    // 0.03 into the top is still found, to the resolution and never deeper than it is.
    let r = check_part(&floor(19.97), &flat(12.0), Some(&block), None, &opts).unwrap();
    let depth = r.first_gouge().unwrap().depth;
    assert!((0.03 - opts.resolution..=0.03 + 1e-9).contains(&depth) && depth > opts.tolerance, "{depth}");
    // Just inside what is allowed (0.009 deep, tolerance 0.01): no gouge.
    let r = check_part(&floor(19.991), &flat(12.0), Some(&block), None, &opts).unwrap();
    assert!(r.events.is_empty(), "{:?}", r.events);
    // Its side along the y = 0 wall, 10 mm of flute on it: clear, touching; 0.03 in: found.
    let wall = |y: f64| path(vec![rapid([30.0, y, 40.0]), rapid([30.0, y, 10.0]), line([70.0, y, 10.0]), rapid([70.0, y, 40.0])]);
    let r = check_part(&wall(-6.0), &flat(12.0), Some(&block), None, &opts).unwrap();
    assert!(r.events.is_empty(), "{:?}", r.events);
    assert!(r.cells_searched < 400_000, "{} cells", r.cells_searched);
    let r = check_part(&wall(-5.97), &flat(12.0), Some(&block), None, &opts).unwrap();
    let depth = r.first_gouge().unwrap().depth;
    assert!((0.03 - opts.resolution..=0.03 + 1e-9).contains(&depth), "{depth}");
}

#[test]
fn a_start_stock_past_the_column_cap_is_still_an_error_so_a_coarser_cell_can_be_tried() {
    let s = setup("op1", [0.0; 3], [1.0, 0.0, 0.0], Z, SetupStockKind::Box { min: [0.0; 3], max: [1000.0, 1000.0, 10.0], tenon: None });
    let opts = ProcessOptions { cell: Some(0.01), ..ProcessOptions::default() };
    let r = process::run(&[SetupRun { setup: &s, operations: vec![] }], &[], &opts, &|| false);
    assert!(matches!(r, Err(SimError::TooMuchWork(_))), "{r:?}");
}

#[test]
fn a_part_check_that_needs_no_clearance_finds_the_same_events_for_far_less_work() {
    // Passes down the block's side and over its top at gaps from a little inside to several mm
    // off. Measuring every move's clearance to the resolution (clearance_limit 5) and only
    // asking whether anything goes deeper than the tolerance (clearance_limit = tolerance) find
    // the same gouges, the second with a fraction of the work.
    let mut moves = vec![rapid([60.0, -10.0, 40.0])];
    for gap in [-0.2, 0.0, 0.3, 1.0, 2.5, 4.0] {
        let x = 53.0 + gap;
        moves.push(rapid([x, -10.0, 40.0]));
        for z in [15.0, 10.0, 5.0] {
            moves.push(line([x, -5.0, z]));
            moves.push(line([x, 35.0, z]));
            moves.push(line([x, -5.0, z]));
        }
        moves.push(rapid([x, -5.0, 40.0]));
        let y = 5.0 + 3.0 * gap;
        moves.push(rapid([-5.0, y, 40.0]));
        moves.push(line([-5.0, y, 20.0 + gap]));
        moves.push(line([45.0, y, 20.0 + gap]));
        moves.push(rapid([45.0, y, 40.0]));
    }
    let t = path(moves);
    let mill = tool(ToolKind::FlatEndMill, 6.0, 0.0, 12.0, 30.0, 6.0);
    let ball = tool(ToolKind::BallEndMill, 6.0, 3.0, 12.0, 30.0, 6.0);
    let part = part_block();
    for (cutter, leave) in [(&mill, 0.0), (&mill, 0.5), (&ball, 0.0)] {
        let measured = PartCheckOptions { radial_stock_to_leave: leave, axial_stock_to_leave: leave, ..PartCheckOptions::default() };
        let gouges_only = PartCheckOptions { clearance_limit: measured.tolerance, ..measured.clone() };
        let full = check_part(&t, cutter, Some(&part), None, &measured).unwrap();
        let quick = check_part(&t, cutter, Some(&part), None, &gouges_only).unwrap();
        assert!(!full.events.is_empty(), "the passes inside the block gouge ({leave})");
        assert_eq!(quick.events, full.events, "stock to leave {leave}");
        eprintln!("{} vs {} cells ({leave})", quick.cells_searched, full.cells_searched);
        // (The shank and holder are searched only to the tolerance either way, so the saving is
        // the flutes' alone.)
        assert!(quick.cells_searched * 3 < full.cells_searched * 2, "{} vs {} cells ({leave})", quick.cells_searched, full.cells_searched);
    }
}

/// Two checks of one toolpath cut in pieces of other sizes find the same hits at the same places. A
/// piece that starts inside a move does not know how deep the piece before found it, and once a hit
/// is known a pose is not measured when it goes no more than a quarter of the tolerance past it: so
/// the depth of a move that gouges, and its clearance with it, may differ by that much and the
/// search's resolution, and how many cells were searched by any number. Nothing else may.
fn same_findings(a: &PartReport, b: &PartReport, options: &PartCheckOptions, what: &str) {
    let within = |x: f64, y: f64| (x - y).abs() <= options.tolerance / 4.0 + options.resolution;
    assert_eq!(a.events.len(), b.events.len(), "{what}");
    for (x, y) in a.events.iter().zip(&b.events) {
        assert!(within(x.depth, y.depth), "{what}: {x:?} against {y:?}");
        assert_eq!(SimEvent { depth: 0.0, ..*x }, SimEvent { depth: 0.0, ..*y }, "{what}");
    }
    assert_eq!(a.min_clearance.len(), b.min_clearance.len(), "{what}");
    for (m, (x, y)) in a.min_clearance.iter().zip(&b.min_clearance).enumerate() {
        let gouges = b.events.iter().any(|e| e.move_index == m && e.kind == EventKind::Gouge);
        let same = if let (true, Some(x), Some(y)) = (gouges, x, y) { within(*x, *y) } else { x == y };
        assert!(same, "{what}: move {m}, {x:?} against {y:?}");
    }
    assert_eq!((a.truncated, a.cancelled, &a.left_out), (b.truncated, b.cancelled, &b.left_out), "{what}");
}

#[test]
fn a_part_check_in_pieces_on_many_cores_is_the_check_one_core_gives() {
    use solidcraft_cam_par::with_threads;
    // Wavy feed passes over the block, some dipping into it (gouges), a rapid through it and a
    // plunge deep enough to bury the shank (collisions), so events of several kinds on many moves.
    let mut moves = vec![rapid([-10.0, -10.0, 40.0])];
    for k in 0..=8 {
        let y = 3.5 * k as f64;
        moves.push(rapid([-5.0, y, 40.0]));
        moves.extend((0..=12).map(|i| {
            let x = -5.0 + 5.0 * i as f64;
            line([x, y, 20.5 + 1.5 * (0.4 * x + k as f64).sin()])
        }));
        moves.push(rapid([55.0, y, 40.0]));
    }
    moves.push(rapid([25.0, 15.0, 10.0]));
    moves.push(line([25.0, 15.0, -8.0]));
    moves.push(rapid([25.0, 15.0, 40.0]));
    let t = path(moves);
    let ball = tool(ToolKind::BallEndMill, 6.0, 3.0, 12.0, 30.0, 6.0);
    let part = part_block();
    let jaw = Prism::new(&Region2 { outer: rect(50.0, 0.0, 60.0, 30.0), holes: vec![] }, 0.0, 22.0).unwrap();
    let seen = crate::sim::PartSeen { part: Some(&part), to_flutes: None };
    for max_events in [1000, 5] {
        let opts = PartCheckOptions { max_events, ..PartCheckOptions::default() };
        let one = check_part(&t, &ball, Some(&part), Some(&jaw), &opts).unwrap();
        assert!(one.events.len() >= 5 && !one.cancelled, "{one:?}");
        assert_eq!(one.truncated, max_events == 5);
        for cores in [1, 2, 3, 4, 7] {
            let r = with_threads(cores, || check_part_on_cores(&t, &ball, Some(&part), Some(&jaw), &opts, &|| false)).unwrap();
            assert_eq!(r, one, "{cores} cores, at most {max_events} events");
        }
        for (cores, per_piece) in [(2, 1), (2, 3), (3, 7), (7, 40), (4, 100_000)] {
            let run = |cores: usize| {
                with_threads(cores, || crate::sim::check_part_in_pieces(&t, &ball, seen, Some(&jaw), &opts, &|| false, per_piece)).unwrap()
            };
            let r = run(cores);
            assert_eq!(r, run(1), "pieces of {per_piece} poses on {cores} cores and one");
            // (Past the cap which are listed goes by depth, so by a hair of it.)
            if max_events == 1000 {
                same_findings(&r, &one, &opts, &format!("pieces of {per_piece} poses"));
            }
        }
    }
    // Stopped before it starts: nothing is checked and it says so.
    let r = check_part_on_cores(&t, &ball, Some(&part), None, &PartCheckOptions::default(), &|| true).unwrap();
    assert!(r.cancelled && r.events.is_empty());
}

/// A block that takes as much work to answer for one point as some dozens of cells.
struct Slow<S>(S);

impl<S: Obstacle> Obstacle for Slow<S> {
    fn signed_distance(&self, p: Vec3) -> Result<f64, crate::ObstacleError> {
        crate::work::add(5);
        self.0.signed_distance(p)
    }

    fn bounds(&self) -> (Vec3, Vec3) {
        self.0.bounds()
    }
}

/// A toolpath that would be checked for hours is given up on: what was found by then is said, and
/// every move not looked at to its end is said not to be checked, the same ones on any computer.
#[test]
fn a_check_past_its_work_says_the_moves_it_left_the_same_on_every_core_count() {
    use solidcraft_cam_par::with_threads;
    let slow = Slow(part_block());
    // Into the block's top at once, then to and fro on it.
    let mut moves = vec![rapid([-20.0, 15.0, 40.0]), line([-20.0, 15.0, 19.0]), line([5.0, 15.0, 19.0]), rapid([5.0, 15.0, 40.0])];
    moves.extend((0..400).map(|k| line([if k % 2 == 0 { 45.0 } else { 5.0 }, 15.0, 20.0])));
    let (t, mill) = (path(moves), tool(ToolKind::FlatEndMill, 6.0, 0.0, 12.0, 30.0, 6.0));
    let run = |most_work: u64, cores: usize| {
        let opts = PartCheckOptions { most_work, clearance_limit: PartCheckOptions::default().tolerance, ..PartCheckOptions::default() };
        with_threads(cores, || check_part_on_cores(&t, &mill, Some(&slow), None, &opts, &|| false)).unwrap()
    };
    let whole = run(u64::MAX, 4);
    assert!(whole.left_out.is_empty() && whole.first_gouge().is_some_and(|e| e.move_index == 2), "{whole:?}");
    let some = run(30_000_000, 4);
    let left: Vec<usize> = some.left_out.iter().map(|l| l.move_index).collect();
    assert!(some.left_out.iter().all(|l| l.why == "checking it would take too long"), "{:?}", some.left_out);
    assert!(left.len() > 100 && left.len() < t.moves.len() && left.contains(&(t.moves.len() - 1)), "{left:?}");
    assert!(some.first_gouge().is_some_and(|e| e.move_index == 2), "{:?}", some.events);
    // Whatever is not said to be left out reads as in the whole check.
    for e in &whole.events {
        assert!(left.contains(&e.move_index) || some.events.iter().any(|s| s.move_index == e.move_index), "{e:?}");
    }
    for cores in [1, 2, 3, 7] {
        assert_eq!(run(30_000_000, cores), some, "{cores} cores");
    }
    // None at all: nothing reads as checked.
    let none = run(1, 2);
    assert!(none.events.is_empty() && none.left_out.len() + 2 >= t.moves.len(), "{:?}", none.left_out.len());
}

// ---- Dovetail mills ----

/// A dovetail mill 20 across at the tip, its side 45° from the axis over a 5 tall cone (so 10
/// across at the top), a 6 neck up to 12 from the tip, then a 8 shank to the 30 stick-out.
fn dovetail() -> Tool {
    let mut t = tool(ToolKind::DovetailMill, 20.0, 0.0, 5.0, 30.0, 8.0);
    t.taper_angle = Some(PI / 4.0);
    t.neck_diameter = Some(6.0);
    t.shoulder_length = 12.0;
    t
}

#[test]
fn a_dovetail_mill_is_a_cone_widest_at_its_tip_under_its_neck_and_shank() {
    let c = Cutter::from_tool(&dovetail()).unwrap();
    // The side r(h) = 10 − h·tan 45° from the tip's 10 to the top's 5.
    for (h, r) in [(0.0, 10.0), (2.0, 8.0), (5.0, 5.0)] {
        assert!(near(c.flute_radius_at(h), r, 1e-12), "{h}: {}", c.flute_radius_at(h));
    }
    assert!(near(c.flute_length(), 5.0, 0.0) && near(c.max_radius(|k| k == ToolPart::Flutes), 10.0, 1e-12));
    assert!(!c.flutes_widen());
    // A line 7 from the axis is in the flutes from the tip up to where the side is 7 across: 3.
    let got = iv(&c, [0.0; 3], Z, 7.0, 0.0, ToolPart::Flutes);
    assert!(got.len() == 1 && near(got[0].0, 0.0, 1e-12) && near(got[0].1, 3.0, 1e-12), "{got:?}");
    // The neck (radius 3) from 5 to 12, then the shank (radius 4) up to 30; neither cuts.
    assert_eq!(iv(&c, [0.0; 3], Z, 2.5, 0.0, ToolPart::Shank), vec![(5.0, 12.0), (12.0, 30.0)]);
    assert_eq!(iv(&c, [0.0; 3], Z, 3.5, 0.0, ToolPart::Shank), vec![(12.0, 30.0)]);
    // With no neck given the shank's diameter goes on from the top of the cone.
    let mut plain = dovetail();
    plain.neck_diameter = None;
    let c = Cutter::from_tool(&plain).unwrap();
    assert_eq!(iv(&c, [0.0; 3], Z, 3.5, 0.0, ToolPart::Shank), vec![(5.0, 30.0)]);
}

#[test]
fn a_dovetail_mills_tip_corner_is_tangent_to_its_flat_and_its_side() {
    // A corner of 1 on the 45° side: its centre is 1 up and 10 − 1 − √2 out; the flat ends
    // there, and the side starts 1 + sin 45° up, on the same line r = 10 − h as the sharp tool.
    let mut t = dovetail();
    t.corner_radius = 1.0;
    let c = Cutter::from_tool(&t).unwrap();
    let rc = 9.0 - 2f64.sqrt();
    assert!(near(c.flute_radius_at(0.0), rc, 1e-12), "{}", c.flute_radius_at(0.0));
    let top = 1.0 + (PI / 4.0).sin();
    for h in [top, 3.0, 5.0] {
        assert!(near(c.flute_radius_at(h), 10.0 - h, 1e-9), "{h}: {}", c.flute_radius_at(h));
    }
    // The arc's widest point, 1 up (straight out from the centre), within the corner sag.
    assert!(near(c.flute_radius_at(1.0), rc + 1.0, cutter::CORNER_SAG), "{}", c.flute_radius_at(1.0));
}

#[test]
fn a_dovetail_mill_that_cannot_be_drawn_is_refused() {
    let mut t = dovetail();
    for a in [None, Some(0.0), Some(-0.1), Some(PI / 2.0), Some(f64::NAN)] {
        t.taper_angle = a;
        let e = Cutter::from_tool(&t).unwrap_err();
        assert!(e.to_string().contains("dovetail"), "{a:?}: {e}");
    }
    // A 45° side closes to a point 10 up: with no neck to end it, a 12 flute length can't be
    // drawn. With the 6 neck the cone ends at it (7 up) and the neck cuts on to 12.
    let mut t = dovetail();
    t.flute_length = 12.0;
    let c = Cutter::from_tool(&t).unwrap();
    assert!(near(c.flute_radius_at(7.0), 3.0, 1e-9) && near(c.flute_radius_at(11.0), 3.0, 1e-12) && near(c.flute_length(), 12.0, 0.0));
    t.neck_diameter = None;
    assert!(Cutter::from_tool(&t).unwrap_err().to_string().contains("closes"));
    // Every other kind's taper stays refused.
    let mut end = flat(10.0);
    end.taper_angle = Some(PI / 4.0);
    assert!(Cutter::from_tool(&end).is_err());
}

#[test]
fn a_dovetail_cuts_under_its_own_overhang_and_its_neck_cuts_nothing() {
    // The tip at Z10 along y = 20 through the 20 high block. A column 7.25 from the path (y =
    // 27.25) is in the cone from 10 up to 10 + (10 − 7.25): material is left over the cut. The
    // column on the path loses the cone's 5 and keeps what the neck passes through.
    let mut s = block();
    let r = simulate(&path(vec![rapid([-15.0, 20.0, 10.0]), line([115.0, 20.0, 10.0])]), &dovetail(), &mut s, &SimOptions::default()).unwrap();
    let (i, j) = (100, 54);
    assert_eq!(s.column(i, j).len(), 2, "{:?}", s.column(i, j));
    assert!(near(s.column(i, j)[0].1, 10.0, 1e-9) && near(s.column(i, j)[1].0, 12.75, 1e-9), "{:?}", s.column(i, j));
    let on = s.column(100, 40);
    assert!(on.len() == 2 && near(on[0].1, 10.0, 1e-9) && near(on[1].0, 15.0, 1e-9), "{on:?}");
    // The neck and shank run through material above the cone: a collision, never a cut.
    assert!(r.first(|k| matches!(k, EventKind::StockCollision { part: ToolPart::Shank })).is_some());
}

/// A tenon on a floor at Z2: its flank leans out 45° from its root on y = 0 (material where
/// y + z − 2 ≥ 0), `height` tall, 50 along X.
fn tenon(height: f64) -> Union {
    let floor = Prism::new(&Region2 { outer: rect(-40.0, -30.0, 90.0, 30.0), holes: vec![] }, 0.0, 2.0).unwrap();
    let n = 0.5f64.sqrt();
    let flank = HalfSpace {
        origin: Vec3::new(0.0, 0.0, 2.0),
        normal: Vec3::new(0.0, -n, -n),
        extent: (Vec3::new(0.0, -30.0, 2.0), Vec3::new(50.0, 30.0, 2.0 + height)),
    };
    Union(vec![Box::new(floor), Box::new(flank)])
}

fn flank_pass() -> Toolpath {
    // The tip on the floor, its centre 10 off the root: the 45° cone lies on the flank.
    path(vec![rapid([-15.0, -10.0, 30.0]), rapid([-15.0, -10.0, 2.0]), line([65.0, -10.0, 2.0]), rapid([65.0, -10.0, 30.0])])
}

#[test]
fn flutes_left_out_on_feeds_still_check_the_shank_the_rapids_and_the_fixtures() {
    // A toolpath made against the part (George, 2026-12-10: "We don't have to gouge check if we
    // never gouge"): its flutes on feed moves are not asked again, everything else is.
    let trusted = PartCheckOptions { flutes_on_feeds: false, ..PartCheckOptions::default() };
    let r = check_part(&wall_pass(-4.0), &flat(10.0), Some(&part_block()), None, &trusted).unwrap();
    assert!(r.events.is_empty(), "{:?}", r.events);
    // The same pass with every edge checked gouges 1 deep.
    let r = check_part(&wall_pass(-4.0), &flat(10.0), Some(&part_block()), None, &PartCheckOptions::default()).unwrap();
    assert!(r.first_gouge().is_some(), "{:?}", r.events);
    // A rapid through the part still collides.
    let p = path(vec![rapid([-10.0, 15.0, 10.0]), rapid([60.0, 15.0, 10.0])]);
    let r = check_part(&p, &flat(10.0), Some(&part_block()), None, &trusted).unwrap();
    assert!(r.events.iter().any(|e| e.kind == EventKind::PartCollision { part: ToolPart::Flutes }), "{:?}", r.events);
    // A shank wider than the flutes, down past their length beside the wall, still collides ...
    let fat = tool(ToolKind::FlatEndMill, 10.0, 0.0, 5.0, 30.0, 20.0);
    let low = path(vec![rapid([-10.0, -5.0, 30.0]), rapid([-10.0, -5.0, 10.0]), line([60.0, -5.0, 10.0]), rapid([60.0, -5.0, 30.0])]);
    let shank_hit = |r: &PartReport| r.events.iter().any(|e| e.kind == EventKind::PartCollision { part: ToolPart::Shank });
    assert!(shank_hit(&check_part(&low, &fat, Some(&part_block()), None, &trusted).unwrap()));
    // ... unless the caller says the strategy proved the whole tool: then a plain tool's cut is
    // not asked again,
    let proved = PartCheckOptions { whole_tool_on_cuts: true, ..trusted.clone() };
    let r = check_part(&low, &fat, Some(&part_block()), None, &proved).unwrap();
    assert!(!shank_hit(&r), "{:?}", r.events);
    // but it is with every edge asked for,
    let every = PartCheckOptions { whole_tool_on_cuts: true, ..PartCheckOptions::default() };
    assert!(shank_hit(&check_part(&low, &fat, Some(&part_block()), None, &every).unwrap()));
    // and for a tool with shaft sections, which that proof does not draw,
    let mut sections = fat.clone();
    sections.shaft = vec![HolderSegment { height: 2.0, lower_diameter: 20.0, upper_diameter: 20.0 }];
    assert!(shank_hit(&check_part(&low, &sections, Some(&part_block()), None, &proved).unwrap()));
    // and for the same pass tagged as a link.
    let mut linked_low = low.clone();
    for m in &mut linked_low.moves {
        if matches!(m.kind, MoveKind::Linear) {
            m.role = solidcraft_cam_model::MoveRole::Link;
        }
    }
    assert!(shank_hit(&check_part(&linked_low, &fat, Some(&part_block()), None, &proved).unwrap()));
    // A link (or lead, ramp, plunge, retract) between cuts is routed, not cut against the
    // part: its flutes are checked (Iggy on the big plate, 2026-12-17: 3D Adaptive's stay-down links
    // left the check with 0 cells searched).
    let mut linked = wall_pass(-4.0);
    for m in &mut linked.moves {
        if matches!(m.kind, MoveKind::Linear) {
            m.role = solidcraft_cam_model::MoveRole::Link;
        }
    }
    let r = check_part(&linked, &flat(10.0), Some(&part_block()), None, &trusted).unwrap();
    assert!(r.first_gouge().is_some(), "{:?}", r.events);
    // And the fixtures: flutes in a jaw on a feed move.
    let jaw = BoxSolid { min: Vec3::new(0.0, -40.0, 0.0), max: Vec3::new(50.0, -8.0, 40.0) };
    let r = check_part(&wall_pass(-5.0), &flat(10.0), None, Some(&jaw), &trusted).unwrap();
    assert!(r.events.iter().any(|e| e.kind == EventKind::FixtureCollision { part: ToolPart::Flutes }), "{:?}", r.events);
}

#[test]
fn a_dovetail_on_its_flank_is_clear_and_its_neck_is_checked() {
    let opts = PartCheckOptions::default();
    // A tenon as tall as the cone: the cone lies on the flank (a cylinder 20 across would be
    // 5·cos 45° into it at the top), the neck and shank stand clear of the tenon's top edge.
    let r = check_part(&flank_pass(), &dovetail(), Some(&tenon(5.0)), None, &opts).unwrap();
    assert!(r.events.is_empty(), "{:?}", r.events);
    assert!(r.min_clearance[2].unwrap().abs() <= opts.resolution, "{:?}", r.min_clearance);
    // The same pass with a cylinder 20 across (what a dovetail was drawn as before) gouges.
    let cylinder = tool(ToolKind::FlatEndMill, 20.0, 0.0, 5.0, 30.0, 8.0);
    assert!(check_part(&flank_pass(), &cylinder, Some(&tenon(5.0)), None, &opts).unwrap().first_gouge().is_some());
    // A tenon 10 tall: the neck (3 from the axis, so y = −7) meets the flank at Z9 and is in the
    // tenon above that up to its top at Z12, deepest where 12 − z = (z − 9)·cos 45°.
    let r = check_part(&flank_pass(), &dovetail(), Some(&tenon(10.0)), None, &opts).unwrap();
    let e = r.events.iter().find(|e| e.kind == EventKind::PartCollision { part: ToolPart::Shank }).unwrap();
    let z = (12.0 * 2f64.sqrt() + 9.0) / (2f64.sqrt() + 1.0);
    assert!(near(e.depth, 12.0 - z, opts.tolerance + opts.resolution), "{}", e.depth);
    assert!(r.first_gouge().is_none(), "{:?}", r.events);
}

#[test]
fn an_eroded_dovetail_is_its_exact_inward_offset() {
    let d = 0.5;
    let t = dovetail();
    let full = Cutter::from_tool(&t).unwrap();
    let e = Cutter::eroded_flutes(&t, d).unwrap().unwrap();
    assert!(e.pieces().iter().all(|(k, _)| *k == ToolPart::Flutes));
    // The flat up by δ, the side in by δ / cos 45°, the top down by δ.
    assert!(near(e.flute_bottom(0.0).unwrap(), d, 1e-12) && near(e.flute_length(), 5.0 - d, 1e-12));
    for h in [d, 2.0, 4.5] {
        assert!(near(e.flute_radius_at(h), 10.0 - h - d * 2f64.sqrt(), 1e-9), "{h}: {}", e.flute_radius_at(h));
    }
    // Every point of it pushed out by δ is still in the whole flutes, with a rounded corner too.
    let mut round = t.clone();
    round.corner_radius = 1.0;
    for (tool, full) in [(&t, full), (&round, Cutter::from_tool(&round).unwrap())] {
        let e = Cutter::eroded_flutes(tool, d).unwrap().unwrap();
        for k in 0..=200 {
            let h = d + (e.flute_length() - d) * k as f64 / 200.0;
            let rho = e.flute_radius_at(h);
            for m in 0..=16 {
                let a = PI * m as f64 / 16.0;
                let (ph, pr) = (h + d * a.cos(), rho + d * a.sin());
                if ph <= full.flute_length() {
                    assert!(pr <= full.flute_radius_at(ph) + 2e-3, "h {h} angle {a}: {pr} vs {}", full.flute_radius_at(ph));
                }
            }
        }
    }
}

#[test]
fn a_tools_shaft_sections_stack_from_its_shoulder_under_its_shank() {
    // The dovetail's 6 neck up to 12, then a flare from 6 to 12 across over 2 (wider than the 8
    // shank), then a 9 step 3 tall, then the shank up to the 30 stick-out.
    let mut t = dovetail();
    t.shaft = vec![
        HolderSegment { height: 2.0, lower_diameter: 6.0, upper_diameter: 12.0 },
        HolderSegment { height: 3.0, lower_diameter: 9.0, upper_diameter: 9.0 },
    ];
    let c = Cutter::from_tool(&t).unwrap();
    // 5 from the axis: the flare reaches it two thirds of the way up (radius 3 → 6 over 12 → 14).
    let got = iv(&c, [0.0; 3], Z, 5.0, 0.0, ToolPart::Shank);
    assert!(got.len() == 1 && near(got[0].0, 12.0 + 4.0 / 3.0, 1e-12) && near(got[0].1, 14.0, 1e-12), "{got:?}");
    // 4.25: the flare's top part and the step, not the shank.
    let got = iv(&c, [0.0; 3], Z, 4.25, 0.0, ToolPart::Shank);
    assert!(got.len() == 2 && near(got[0].0, 12.0 + 2.0 * 1.25 / 3.0, 1e-12) && near(got[1].1, 17.0, 1e-12), "{got:?}");
    assert_eq!(iv(&c, [0.0; 3], Z, 3.5, 0.0, ToolPart::Shank).last(), Some(&(17.0, 30.0)));
    assert!(near(c.max_radius(|k| k == ToolPart::Shank), 6.0, 0.0));
    // A flat end mill reads them too, from its shoulder; past the stick-out a section is cut off.
    let mut end = tool(ToolKind::FlatEndMill, 10.0, 0.0, 10.0, 21.0, 10.0);
    end.shoulder_length = 15.0;
    end.shaft = vec![HolderSegment { height: 10.0, lower_diameter: 12.0, upper_diameter: 22.0 }];
    let c = Cutter::from_tool(&end).unwrap();
    // The 10 shank from the flutes to the shoulder, then the flare (radius 6 → 11 over 10) cut
    // off at the 21 stick-out, where it is 6 + 5·0.6 = 9.
    assert_eq!(iv(&c, [0.0; 3], Z, 4.5, 0.0, ToolPart::Shank), vec![(10.0, 15.0), (15.0, 21.0)]);
    assert_eq!(iv(&c, [0.0; 3], Z, 5.5, 0.0, ToolPart::Shank), vec![(15.0, 21.0)]);
    assert!(near(c.max_radius(|k| k == ToolPart::Shank), 9.0, 1e-12) && near(c.length(), 21.0, 0.0));
    // A section that is not a length is refused (the operation reads as not checked).
    end.shaft[0].height = f64::NAN;
    assert!(Cutter::from_tool(&end).is_err());
}

#[test]
fn a_flare_wider_than_the_shank_collides_where_the_shank_would_not() {
    // A flat 10 on an 8 shank, flutes 10, plunged to Z7 in the 20 high block: the shank runs 3
    // into the 10 wide hole the flutes cut and touches nothing. A 12 across section from the
    // shoulder (10) up stands 1 past the hole's wall, so it hits the stock beside it.
    let mut t = tool(ToolKind::FlatEndMill, 10.0, 0.0, 10.0, 30.0, 8.0);
    let plunge = path(vec![rapid([50.0, 20.0, 30.0]), line([50.0, 20.0, 7.0])]);
    let mut s = block();
    let r = simulate(&plunge, &t, &mut s, &SimOptions::default()).unwrap();
    assert!(r.first(|k| matches!(k, EventKind::StockCollision { part: ToolPart::Shank })).is_none(), "{:?}", r.events);
    t.shaft = vec![HolderSegment { height: 5.0, lower_diameter: 12.0, upper_diameter: 12.0 }];
    let mut s = block();
    let r = simulate(&plunge, &t, &mut s, &SimOptions::default()).unwrap();
    assert!(r.first(|k| matches!(k, EventKind::StockCollision { part: ToolPart::Shank })).is_some(), "{:?}", r.events);
}

/// The 1/4" dovetail cutter (03-1095): 0.25 across at the tip, 45° side over its rated 0.063
/// depth (so 0.124 across at the cone's top, the neck), a flare from 0.154 to the 0.25 shank over
/// 0.063 from a 0.188 shoulder, 1.0 stick-out; `flute` the flute length, in inches.
fn dt_03_1095(flute: f64) -> Tool {
    let mm = 25.4;
    let mut t = tool(ToolKind::DovetailMill, 0.25 * mm, 0.0, flute * mm, 1.0 * mm, 0.25 * mm);
    t.taper_angle = Some(PI / 4.0);
    t.neck_diameter = Some(0.124 * mm);
    t.shoulder_length = 0.188 * mm;
    t.shaft = vec![HolderSegment { height: 0.063 * mm, lower_diameter: 0.154 * mm, upper_diameter: 0.25 * mm }];
    t
}

/// Runs the cutter along X with its axis at y = −2.2, 5.575 under the top of a 10 high block
/// (0.05 cells from y = 0): the flare (4.775 to 6.375 up the tool) is level with the block's top
/// edge, which it reaches.
fn along_the_tenon_edge(t: &Tool) -> (DexelStock, SimReport) {
    let mut s = DexelStock::boxed([0.0; 3], [20.0, 10.0, 10.0], 0.05).unwrap();
    let z = 10.0 - 5.575;
    let r = simulate(&path(vec![rapid([-10.0, -2.2, z]), line([30.0, -2.2, z])]), t, &mut s, &SimOptions::default()).unwrap();
    (s, r)
}

#[test]
fn a_flare_under_the_flute_length_cuts_and_above_it_collides() {
    let c = Cutter::from_tool(&dt_03_1095(0.251)).unwrap();
    // The cone still ends where it meets the neck: 0.063 up, 0.124 across.
    assert!(near(c.flute_radius_at(0.063 * 25.4), 0.062 * 25.4, 1e-9));
    assert!(near(c.flute_length(), 0.251 * 25.4, 1e-12));
    // Flute length at the top of the flare: the flare breaks the block's top edge. The column
    // 2.325 from the axis (y = 0.125) is in the flare from 4.775 + (2.325 − 1.9558)/1.2192 ·
    // 1.6002 up the tool, so its top comes down to 4.425 plus that; the cone takes 0.85 of it
    // above 4.425 lower down. No shank touches.
    let (s, r) = along_the_tenon_edge(&dt_03_1095(0.251));
    let col = s.column(200, 2);
    let flare_bottom = 4.425 + 0.188 * 25.4 + (2.325 - 0.077 * 25.4) / (0.048 * 25.4) * (0.063 * 25.4);
    assert!(col.len() == 2 && near(col[0].1, 4.425, 1e-9) && near(col[1].0, 4.425 + 0.85, 1e-9), "{col:?}");
    assert!(near(col[1].1, flare_bottom, 1e-9), "{col:?} vs {flare_bottom}");
    assert!(r.first(|k| matches!(k, EventKind::StockCollision { part: ToolPart::Shank })).is_none(), "{:?}", r.events);
    // Flute length at the rated 0.063: the flare is shank, so its touch is a collision and the
    // edge is left.
    let (s, r) = along_the_tenon_edge(&dt_03_1095(0.063));
    assert!(near(s.column(200, 2).last().unwrap().1, 10.0, 0.0), "{:?}", s.column(200, 2));
    assert!(r.first(|k| matches!(k, EventKind::StockCollision { part: ToolPart::Shank })).is_some(), "{:?}", r.events);
}

#[test]
fn a_pose_along_a_wall_at_the_stock_to_leave_is_cleared_whole_and_one_into_it_still_gouges() {
    // A 6 mm flat at 0.5 stock to leave down the block's x = 50 wall, gouges only (Simulate's):
    // touching at the stock to leave, each pose is cleared from points on the tool's axis
    // instead of a search of its side; 0.02 into the stock to leave (past the 0.01 tolerance) it
    // still gouges, as the full search finds it.
    let mill = tool(ToolKind::FlatEndMill, 6.0, 0.0, 12.0, 30.0, 6.0);
    let part = part_block();
    let along = |x: f64| path(vec![rapid([x, -10.0, 40.0]), rapid([x, -5.0, 5.0]), line([x, 35.0, 5.0]), rapid([x, 35.0, 40.0])]);
    let measured = PartCheckOptions { radial_stock_to_leave: 0.5, axial_stock_to_leave: 0.5, ..PartCheckOptions::default() };
    let gouges_only = PartCheckOptions { clearance_limit: measured.tolerance, ..measured.clone() };
    let touching = check_part(&along(53.5), &mill, Some(&part), None, &gouges_only).unwrap();
    assert!(touching.events.is_empty(), "{:?}", touching.events);
    let full = check_part(&along(53.5), &mill, Some(&part), None, &measured).unwrap();
    assert!(full.events.is_empty(), "{:?}", full.events);
    eprintln!("along the wall: {} cells gouges only, {} measuring clearance", touching.cells_searched, full.cells_searched);
    // (The shank is searched only to the tolerance either way: the saving is the flutes'.)
    assert!(touching.cells_searched * 2 < full.cells_searched, "{} vs {}", touching.cells_searched, full.cells_searched);
    let into = check_part(&along(53.48), &mill, Some(&part), None, &gouges_only).unwrap();
    let into_full = check_part(&along(53.48), &mill, Some(&part), None, &measured).unwrap();
    assert!(!into.events.is_empty(), "0.02 into the stock to leave gouges");
    assert_eq!(into.events, into_full.events);
}

/// Upright boxes that say whether an upright cylinder misses them, or keep that to themselves.
struct Posts {
    solid: Union,
    boxes: Vec<(Vec3, Vec3)>,
    says: bool,
}

impl Obstacle for Posts {
    fn signed_distance(&self, p: Vec3) -> Result<f64, ObstacleError> {
        self.solid.signed_distance(p)
    }
    fn bounds(&self) -> (Vec3, Vec3) {
        self.solid.bounds()
    }
    fn misses_cylinder(&self, base: Vec3, axis: Vec3, h0: f64, h1: f64, radius: f64) -> Option<Result<bool, ObstacleError>> {
        if !self.says || axis != Vec3::Z {
            return None;
        }
        Some(Ok(self.boxes.iter().all(|&(lo, hi)| {
            let (x, y) = (base.x - base.x.clamp(lo.x, hi.x), base.y - base.y.clamp(lo.y, hi.y));
            base.z + h1 < lo.z || base.z + h0 > hi.z || x.hypot(y) > radius
        })))
    }
}

#[test]
fn a_stretch_cleared_by_one_look_hides_no_touch_of_the_part() {
    // A corner radius mill with a holder wider than it, between posts of several heights: long
    // moves level, down and sloping, cutting, linking and at rapid. A part that can say what a
    // cylinder misses is passed in stretches; one that cannot is searched at every pose. Both
    // find the same, touch for touch.
    let mut mill = tool(ToolKind::BullNoseEndMill, 8.0, 1.0, 6.0, 14.0, 7.0);
    let round = |height: f64, d: f64| HolderSegment { height, lower_diameter: d, upper_diameter: d };
    mill.holder = Some(Holder { description: "h".into(), product_id: None, segments: vec![round(4.0, 12.0), round(6.0, 16.0)] });
    let boxes = [
        ([0.0, 0.0, 0.0], [90.0, 60.0, 5.0]),
        ([10.0, 10.0, 5.0], [30.0, 25.0, 22.0]),
        ([50.0, 5.0, 5.0], [58.0, 50.0, 14.0]),
        ([20.0, 40.0, 5.0], [80.0, 46.0, 9.0]),
    ]
    .map(|(a, b): ([f64; 3], [f64; 3])| (Vec3::new(a[0], a[1], a[2]), Vec3::new(b[0], b[1], b[2])));
    let posts =
        |says| Posts { solid: Union(boxes.iter().map(|&(min, max)| Box::new(BoxSolid { min, max }) as _).collect()), boxes: boxes.to_vec(), says };
    let mut seed = 77_u64;
    let mut next = |a: f64, b: f64| {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        a + (b - a) * ((seed >> 11) as f64 / (1_u64 << 53) as f64)
    };
    let roles = [solidcraft_cam_model::MoveRole::Cut, solidcraft_cam_model::MoveRole::Link];
    let mut moves = vec![rapid([-10.0, -10.0, 30.0])];
    for k in 0..90 {
        let z = if k % 3 == 0 { next(4.0, 26.0) } else { moves.last().unwrap().to[2] };
        let to = if k % 6 == 3 { moves.last().map(|m| [m.to[0], m.to[1], z]).unwrap() } else { [next(-10.0, 100.0), next(-10.0, 70.0), z] };
        moves.push(if k % 5 == 4 { rapid(to) } else { Move { role: roles[k % 2], ..line(to) } });
    }
    for flutes_on_feeds in [true, false] {
        let base = PartCheckOptions {
            radial_stock_to_leave: 0.3,
            axial_stock_to_leave: 0.2,
            resolution: 0.4,
            max_events: 100_000,
            flutes_on_feeds,
            ..PartCheckOptions::default()
        };
        let options = PartCheckOptions { clearance_limit: base.tolerance, ..base };
        let quick = check_part(&path(moves.clone()), &mill, Some(&posts(true)), None, &options).unwrap();
        let each = check_part(&path(moves.clone()), &mill, Some(&posts(false)), None, &options).unwrap();
        assert!(each.events.len() > 15, "{} events", each.events.len());
        // The same hits, as deep to the resolution: a look at the whole tool ends the search of a
        // pose sooner.
        // A rapid straight up with the flutes where the cut under it left them is that cut's hit,
        // said once, where the part can say that the column over them is clear.
        let of_the_cut = |e: &SimEvent| {
            let (m, at) = (&moves[e.move_index], &moves[e.move_index - 1]);
            e.kind == EventKind::PartCollision { part: ToolPart::Flutes }
                && m.to[..2] == at.to[..2]
                && m.to[2] > at.to[2]
                && each.events.iter().any(|c| c.move_index + 1 == e.move_index && c.kind == EventKind::Gouge && c.depth >= e.depth - options.resolution)
        };
        let twice = each.events.iter().filter(|e| of_the_cut(e)).count();
        assert_eq!(twice, usize::from(flutes_on_feeds));
        let once: Vec<_> = each.events.iter().filter(|e| !of_the_cut(e)).collect();
        assert_eq!(quick.events.len(), once.len());
        for (q, e) in quick.events.iter().zip(once) {
            assert!((q.move_index, q.kind) == (e.move_index, e.kind) && (q.depth - e.depth).abs() <= options.resolution, "{q:?} against {e:?}");
        }
        assert!(20 * quick.cells_searched < 19 * each.cells_searched, "{} against {}", quick.cells_searched, each.cells_searched);
    }
    // The same posts as fixtures, whose deepest pose of a move is looked at first.
    let options = PartCheckOptions { resolution: 0.05, max_events: 100_000, ..PartCheckOptions::default() };
    let [quick, each] = [true, false].map(|says| check_part(&path(moves.clone()), &mill, None, Some(&posts(says)), &options).unwrap());
    assert!(each.events.len() > 15 && each.left_out.is_empty(), "{} events, {:?}", each.events.len(), each.left_out);
    assert_eq!(quick.events.len(), each.events.len());
    for (q, e) in quick.events.iter().zip(&each.events) {
        assert!((q.move_index, q.kind) == (e.move_index, e.kind) && (q.depth - e.depth).abs() <= options.resolution, "{q:?} against {e:?}");
    }
}

#[test]
fn a_holder_s_step_passing_just_over_the_part_is_cleared_without_a_search() {
    // The holder is 12 across for 40 and 30 across above that, on a 30 stick-out: with the tip at
    // Z0.5 the step is at Z70.5, 0.5 over a 70 tall wall whose side is 7 from the axis: past the
    // narrow length (6), under the step (15). Bands halved four times from the holder's whole
    // length are over 4 long, so the one that holds the step took the narrow length for wide.
    let mut mill = tool(ToolKind::FlatEndMill, 12.0, 0.0, 20.0, 30.0, 12.0);
    let round = |height: f64, d: f64| HolderSegment { height, lower_diameter: d, upper_diameter: d };
    mill.holder = Some(Holder { description: "h".into(), product_id: None, segments: vec![round(40.0, 12.0), round(30.0, 30.0)] });
    let wall = (Vec3::new(0.0, 0.0, 0.0), Vec3::new(300.0, 20.0, 70.0));
    let part = Posts { solid: Union(vec![Box::new(BoxSolid { min: wall.0, max: wall.1 })]), boxes: vec![wall], says: true };
    let options = PartCheckOptions { clearance_limit: 0.01, ..PartCheckOptions::default() };
    let at = |z: f64| {
        check_part(&path(vec![rapid([10.0, -7.0, 90.0]), line([10.0, -7.0, z]), line([290.0, -7.0, z])]), &mill, Some(&part), None, &options).unwrap()
    };
    let over = at(0.5);
    assert!(over.events.is_empty(), "{:?}", over.events);
    // (Searched at each of 1,100 poses it took 1.28 million.)
    assert!(over.cells_searched < 10_000, "{} cells", over.cells_searched);
    // Half a millimetre lower than the wall's top it is found.
    assert!(at(-0.5).events.iter().any(|e| matches!(e.kind, EventKind::PartCollision { part: ToolPart::Holder })));
}

#[test]
fn a_holder_s_nose_passing_just_over_an_edge_is_cleared_without_a_search() {
    // The holder's nose is a 45 degree cone, 12 across at the 30 stick-out and 24 across 6 above it.
    // The wall's side is 8 from the axis and its top 0.3 under the cone there: taken as wide as the
    // cone's top all through (12), every pose was searched (George's 3D Adaptive, 8 minutes).
    let mut mill = tool(ToolKind::FlatEndMill, 12.0, 0.0, 20.0, 30.0, 12.0);
    let segment = |height: f64, lower: f64, upper: f64| HolderSegment { height, lower_diameter: lower, upper_diameter: upper };
    mill.holder = Some(Holder { description: "h".into(), product_id: None, segments: vec![segment(6.0, 12.0, 24.0), segment(40.0, 24.0, 24.0)] });
    let wall = (Vec3::new(0.0, 0.0, 0.0), Vec3::new(300.0, 20.0, 70.0));
    let part = Posts { solid: Union(vec![Box::new(BoxSolid { min: wall.0, max: wall.1 })]), boxes: vec![wall], says: true };
    let options = PartCheckOptions { clearance_limit: 0.01, ..PartCheckOptions::default() };
    let at = |gap: f64| {
        let z = 70.0 + gap - 32.0;
        check_part(&path(vec![rapid([10.0, -8.0, 90.0]), line([10.0, -8.0, z]), line([290.0, -8.0, z])]), &mill, Some(&part), None, &options).unwrap()
    };
    let over = at(0.3);
    assert!(over.events.is_empty(), "{:?}", over.events);
    assert!(over.cells_searched < 60_000, "{} cells", over.cells_searched);
    // A few hundredths into it, it is still found.
    let struck = at(-0.05);
    assert!(struck.events.iter().any(|e| matches!(e.kind, EventKind::PartCollision { part: ToolPart::Holder })), "{:?}", struck.events);
}

#[test]
fn a_tilted_tool_along_a_wall_and_a_v_bit_in_a_corner_are_cleared_or_gouge_as_the_full_search_finds() {
    // Vera on #397. A 6 mm flat tilted 20° in Y-Z (3+2) down the block's x = 50 wall at the stock
    // to leave, then 0.02 into it; and a 30° V-bit dragged along the corner of a floor and a
    // wall (its widest, 6 mm, just clear of the wall), then 0.1 into the floor (past the
    // tolerance and the resolution, so the full search finds it too). Gouges only must find
    // what the full search finds.
    let (s, c) = 20f64.to_radians().sin_cos();
    let tilted = |x: f64| {
        let m = |kind, to: [f64; 3], feed| Move { role: solidcraft_cam_model::MoveRole::Auto, kind, to, axis: [0.0, s, c], feed };
        path(vec![
            m(MoveKind::Rapid, [x, -10.0, 40.0], 0.0),
            m(MoveKind::Rapid, [x, -5.0, 5.0], 0.0),
            m(MoveKind::Linear, [x, 35.0, 5.0], 1000.0),
            m(MoveKind::Rapid, [x, 35.0, 40.0], 0.0),
        ])
    };
    let mill = tool(ToolKind::FlatEndMill, 6.0, 0.0, 12.0, 30.0, 6.0);
    let measured = PartCheckOptions { radial_stock_to_leave: 0.5, axial_stock_to_leave: 0.5, ..PartCheckOptions::default() };
    let gouges_only = PartCheckOptions { clearance_limit: measured.tolerance, ..measured.clone() };
    let part = part_block();
    for (x, gouges) in [(53.5, false), (53.48, true)] {
        let quick = check_part(&tilted(x), &mill, Some(&part), None, &gouges_only).unwrap();
        let full = check_part(&tilted(x), &mill, Some(&part), None, &measured).unwrap();
        // As deep on the same moves; every pose along the wall is as deep, so not by the place.
        let told = |r: &crate::PartReport| r.events.iter().map(|e| (e.move_index, e.kind, (e.depth * 1e6).round())).collect::<Vec<_>>();
        assert_eq!(told(&quick), told(&full), "tilted at x {x}");
        assert_eq!(!quick.events.is_empty(), gouges, "tilted at x {x}");
    }
    // Floor z 0..10 and a wall at x 40..50 rising to 30.
    let corner = Union(vec![
        Box::new(BoxSolid { min: Vec3::new(0.0, 0.0, 0.0), max: Vec3::new(50.0, 30.0, 10.0) }),
        Box::new(BoxSolid { min: Vec3::new(40.0, 0.0, 0.0), max: Vec3::new(50.0, 30.0, 30.0) }),
    ]);
    let v_bit = Tool { tip_angle: Some(30f64.to_radians()), ..tool(ToolKind::SpotDrill, 6.0, 0.0, 12.0, 30.0, 6.0) };
    let flush = PartCheckOptions::default();
    let flush_only = PartCheckOptions { clearance_limit: flush.tolerance, ..flush.clone() };
    let drag = |z: f64| path(vec![rapid([36.9, -10.0, 40.0]), rapid([36.9, -5.0, z]), line([36.9, 35.0, z]), rapid([36.9, 35.0, 40.0])]);
    for (z, gouges) in [(10.0, false), (9.9, true)] {
        let quick = check_part(&drag(z), &v_bit, Some(&corner), None, &flush_only).unwrap();
        let full = check_part(&drag(z), &v_bit, Some(&corner), None, &flush).unwrap();
        assert_eq!(quick.events, full.events, "V-bit tip at z {z}");
        assert_eq!(!quick.events.is_empty(), gouges, "V-bit tip at z {z}");
    }
}

/// How deep `p` is inside the flutes of a flat, bull or ball end mill of radius `r`, corner `c`
/// and flutes `l` long, tip at `tip` and axis `u` (a unit vector): above 0 inside. The flutes are
/// a disk of radius r − c from c to l up the axis, rounded by c (its signed distance less c), cut
/// off at l; a convex shape, so this is concave in `p` and along a straight move.
fn depth_in(p: Vec3, tip: Vec3, u: Vec3, (r, c, l): (f64, f64, f64)) -> f64 {
    let q = p - tip;
    let h = q.dot(u);
    let rho = (q - u * h).len();
    let (dx, dy) = (rho - (r - c), (c - h).max(h - l));
    let sd = (dx.max(0.0).hypot(dy.max(0.0))) + dx.max(dy).min(0.0);
    -(sd - c).max(h - l)
}

/// The deepest `p` is inside the flutes anywhere along the straight moves of `tp` (one axis for
/// every move): the exact sweep, found by a ternary search of the concave depth along each move.
fn sweep_depth(tp: &Toolpath, u: Vec3, shape: (f64, f64, f64), p: Vec3) -> f64 {
    let mut best = f64::NEG_INFINITY;
    for w in tp.moves.windows(2) {
        let (a, b) = (Vec3::new(w[0].to[0], w[0].to[1], w[0].to[2]), Vec3::new(w[1].to[0], w[1].to[1], w[1].to[2]));
        let at = |t: f64| depth_in(p, a + (b - a) * t, u, shape);
        let (mut lo, mut hi) = (0.0, 1.0);
        for _ in 0..60 {
            let (m1, m2) = (lo + (hi - lo) / 3.0, hi - (hi - lo) / 3.0);
            if at(m1) < at(m2) {
                lo = m1;
            } else {
                hi = m2;
            }
        }
        best = best.max(at(0.0)).max(at(1.0)).max(at((lo + hi) / 2.0));
    }
    best
}

/// A small random number source, the same on every machine.
struct Lcg(u64);
impl Lcg {
    fn next(&mut self) -> f64 {
        self.0 = self.0.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 11) as f64 / (1u64 << 53) as f64
    }
    fn range(&mut self, a: f64, b: f64) -> f64 {
        a + (b - a) * self.next()
    }
}

/// Random feed passes over the 40 × 30 × 20 box, the tool along `axis`: from above it, down into
/// the top 7 mm, across to random points there and back up.
fn random_passes(rng: &mut Lcg, axis: [f64; 3]) -> Toolpath {
    let mut moves = Vec::new();
    for _ in 0..3 {
        let (x, y) = (rng.range(-2.0, 42.0), rng.range(-2.0, 32.0));
        moves.push(Move { role: solidcraft_cam_model::MoveRole::Auto, kind: MoveKind::Rapid, to: [x, y, 26.0], axis, feed: 0.0 });
        for _ in 0..6 {
            let to = [rng.range(-2.0, 42.0), rng.range(-2.0, 32.0), rng.range(13.0, 19.5)];
            moves.push(Move { role: solidcraft_cam_model::MoveRole::Auto, kind: MoveKind::Linear, to, axis, feed: 1000.0 });
        }
        let last = moves.last().map_or([0.0; 3], |m| m.to);
        moves.push(Move { role: solidcraft_cam_model::MoveRole::Auto, kind: MoveKind::Linear, to: [last[0], last[1], 26.0], axis, feed: 1000.0 });
    }
    path(moves)
}

/// The box after `tp` with `t` at `cell`, as a process run, on one core and on four: the same.
fn run_box(tp: &Toolpath, t: &Tool, cell: f64, model: StockModel) -> InProcessStock {
    use solidcraft_cam_par::with_threads;
    let s = setup("op1", [0.0; 3], [1.0, 0.0, 0.0], Z, SetupStockKind::Box { min: [0.0; 3], max: [40.0, 30.0, 20.0], tenon: None });
    let opts = ProcessOptions { cell: Some(cell), model, ..ProcessOptions::default() };
    let go = || {
        let runs = [SetupRun { setup: &s, operations: vec![OperationRun { toolpath: tp, tool: t }] }];
        process::run(&runs, &[], &opts, &|| false).unwrap().after_setup("op1").unwrap().clone()
    };
    let one = with_threads(1, go);
    let four = with_threads(4, go);
    assert!(one == four, "{model:?}: another stock on four cores");
    one
}

/// Checks a Conservative stock against the exact sweep: every real point of the box (not in the
/// sweep) is in it, and every point it keeps that the sweep took is within the skin. Returns how
/// many real points a Centre run of the same path misses (so the check can trip).
fn check_against_sweep(tp: &Toolpath, t: &Tool, axis: Vec3, cell: f64, rng: &mut Lcg) -> usize {
    let shape = (t.diameter / 2.0, t.corner_radius, t.flute_length);
    let cons = run_box(tp, t, cell, StockModel::Conservative);
    let centre = run_box(tp, t, cell, StockModel::Centre);
    let v = cons.view(&Rigid3::IDENTITY);
    let skin = conservative_skin(cell, true);
    let (mut real, mut missed) = (0, 0);
    for _ in 0..40_000 {
        let p = Vec3::new(rng.range(0.0, 40.0), rng.range(0.0, 30.0), rng.range(10.0, 20.0));
        let d = sweep_depth(tp, axis, shape, p);
        if d < -1e-9 {
            real += 1;
            assert!(v.contains(p), "{:?}: real material at {p:?} is missing", t.kind);
            // Up the view nothing is higher than the stock's top there.
            assert!(v.top_at(p.x, p.y).unwrap().is_some_and(|top| top >= p.z), "{:?}: top at {p:?}", t.kind);
            if !centre.view(&Rigid3::IDENTITY).contains(p) {
                missed += 1;
            }
        } else if v.contains(p) {
            // Kept though the tool went through: only the skin (a column's cell at most √2 · cell
            // across from where the shrunk tool missed its centre).
            assert!(d <= skin.across + 1e-6, "{:?}: {p:?} kept {d} deep in the cut, skin {skin:?}", t.kind);
        }
    }
    assert!(real > 5_000, "{real}");
    // Two sections across the top: every real point at that height is inside.
    for z in [16.3, 18.7] {
        let sec = v.section_at(z, 0.1).unwrap();
        for _ in 0..3_000 {
            let p = Vec3::new(rng.range(0.0, 40.0), rng.range(0.0, 30.0), z);
            if sweep_depth(tp, axis, shape, p) < -1e-9 {
                assert!(in_regions(&sec, p.x, p.y), "{:?}: real material at {p:?} is not in the section", t.kind);
            }
        }
    }
    missed
}

#[test]
fn the_conservative_stock_holds_every_real_point_of_random_upright_passes() {
    // Vera's conditions (2026-12-10): a flat or bull end mill standing along Z is shrunk across
    // only, a ball all round by cell/√2, and a view straight down grows each column by its own
    // square only. Every real point must still be in the stock, on one core and on four.
    let cell = 0.5;
    let kinds = [
        tool(ToolKind::BallEndMill, 6.0, 3.0, 20.0, 30.0, 6.0),
        tool(ToolKind::FlatEndMill, 6.0, 0.0, 20.0, 30.0, 6.0),
        tool(ToolKind::BullNoseEndMill, 8.0, 1.5, 20.0, 30.0, 8.0),
    ];
    let mut rng = Lcg(7);
    let mut missed = 0;
    for t in &kinds {
        for _ in 0..2 {
            let tp = random_passes(&mut rng, Z);
            missed += check_against_sweep(&tp, t, Vec3::Z, cell, &mut rng);
        }
    }
    // The check trips: the centre copy loses real points between column centres.
    assert!(missed > 0, "the centre copy kept every real point: the check could not trip");
}

#[test]
fn the_conservative_stock_holds_every_real_point_of_random_tilted_passes() {
    // A 3+2 cut, the tool leaning 30° towards +Y in the stock: shrunk all round, cut pose by
    // pose. Read straight down and in the tilted plane's own view (which keeps a cell and a half
    // across and a cell along).
    let cell = 0.5;
    let (s, c) = (30f64.to_radians().sin(), 30f64.to_radians().cos());
    let u = Vec3::new(0.0, s, c);
    let mut rng = Lcg(11);
    let mut missed = 0;
    for t in [tool(ToolKind::BallEndMill, 6.0, 3.0, 20.0, 30.0, 6.0), tool(ToolKind::BullNoseEndMill, 8.0, 1.5, 20.0, 30.0, 8.0)] {
        let tp = random_passes(&mut rng, [0.0, s, c]);
        missed += check_against_sweep(&tp, &t, u, cell, &mut rng);
        // The tilted view: its Z is the tool's.
        let shape = (t.diameter / 2.0, t.corner_radius, t.flute_length);
        let frame = Rigid3::frame(Vec3::ZERO, Vec3::X, Vec3::new(0.0, c, -s)).unwrap();
        let cons = run_box(&tp, &t, cell, StockModel::Conservative);
        let v = cons.view(&frame);
        for z in [12.0, 15.5] {
            let sec = v.section_at(z, 0.1).unwrap();
            let mut real = 0;
            for _ in 0..4_000 {
                let q = Vec3::new(rng.range(0.0, 40.0), rng.range(-10.0, 30.0), z);
                let p = frame.point(q);
                let in_box = (0.0..=40.0).contains(&p.x) && (0.0..=30.0).contains(&p.y) && (0.0..=20.0).contains(&p.z);
                if in_box && sweep_depth(&tp, u, shape, p) < -1e-9 {
                    real += 1;
                    assert!(in_regions(&sec, q.x, q.y), "{:?}: real material at {q:?} of the tilted view is not in its section", t.kind);
                }
            }
            assert!(real > 200, "{real}");
        }
    }
    assert!(missed > 0, "the centre copy kept every real point: the check could not trip");
}

#[test]
fn a_flat_end_mill_leaves_its_floors_exact_in_the_conservative_stock() {
    // A flat 10 mm down a ramp along X at y 15, from z 19 at x 5 to z 14 at x 35, and level at
    // z 16 along y 24. Shrunk across only (by δ = cell/√2), the tool's bottom stays where it
    // was: under a column at (x, y), dy from the path, the shrunk tool reaches w' = √((5 − δ)²
    // − dy²) along X, so the lowest tip over it is the ramp's z at x + w' (to x 35 at most), and
    // that is the column's top exactly. A ball-shaped shrink would leave the level floor δ higher.
    let cell = 0.5;
    let t = flat(10.0);
    let tp = path(vec![
        rapid([5.0, 15.0, 26.0]),
        line([5.0, 15.0, 19.0]),
        line([35.0, 15.0, 14.0]),
        line([35.0, 15.0, 26.0]),
        rapid([5.0, 24.0, 26.0]),
        line([5.0, 24.0, 16.0]),
        line([35.0, 24.0, 16.0]),
        line([35.0, 24.0, 26.0]),
    ]);
    let cons = run_box(&tp, &t, cell, StockModel::Conservative);
    let s = &cons.dexels;
    let d = conservative_erosion(cell);
    let ramp = |x: f64| 19.0 - 5.0 * (x.clamp(5.0, 35.0) - 5.0) / 30.0;
    let (nx, ny) = s.dims();
    let (mut on_ramp, mut on_level) = (0, 0);
    for j in 0..ny {
        for i in 0..nx {
            let (x, y) = s.center(i, j);
            let top = s.column(i, j).last().map_or(0.0, |iv| iv.1);
            let dy = (y - 15.0).abs();
            if dy < 5.0 - d - 0.3 && (10.0..=30.0).contains(&x) && (y - 24.0).abs() > 5.0 + cell {
                let w = ((5.0 - d).powi(2) - dy * dy).sqrt();
                assert!(near(top, ramp(x + w), 1e-9), "ramp column ({x}, {y}): top {top}, floor {}", ramp(x + w));
                // And never below the real floor (w for the whole tool).
                let real = ramp(x + (25.0 - dy * dy).sqrt());
                assert!(top >= real - 1e-9, "({x}, {y}) {top} {real}");
                on_ramp += 1;
            }
            if (y - 24.0).abs() < 5.0 - d && (8.0..=32.0).contains(&x) {
                assert!(near(top, 16.0, 1e-12), "level column ({x}, {y}): top {top}");
                on_level += 1;
            }
        }
    }
    assert!(on_ramp > 300 && on_level > 500, "{on_ramp} {on_level}");
    // A face mill of the same shape leaves the same: the facing that opens a bore from the other
    // side left δ over it, and the bore read as covered (Bill on small-47, 2026-12-25).
    let mill = flat(10.0);
    let face = run_box(&tp, &Tool { kind: ToolKind::FaceMill, ..mill }, cell, StockModel::Conservative);
    for (i, j) in (0..nx).flat_map(|i| (0..ny).map(move |j| (i, j))) {
        assert_eq!(face.dexels.column(i, j), s.column(i, j), "column ({i}, {j})");
    }
    // The same passes with a ball end mill: shrunk all round, its floor sits δ up.
    let ball = tool(ToolKind::BallEndMill, 10.0, 5.0, 20.0, 30.0, 10.0);
    let cons = run_box(&tp, &ball, cell, StockModel::Conservative);
    let (i, j) = (40, 48);
    let (x, y) = cons.dexels.center(i, j);
    assert!(near(x, 20.25, 1e-9) && near(y, 24.25, 1e-9), "({x}, {y})");
    let top = cons.dexels.column(i, j).last().map_or(0.0, |iv| iv.1);
    let real = 16.0 + 5.0 - (25.0f64 - 0.25 * 0.25).sqrt();
    let shrunk = 16.0 + 5.0 - ((5.0f64 - d).powi(2) - 0.25 * 0.25).sqrt();
    assert!(near(top, shrunk, 1e-9) && top > real + 0.3, "{top} {shrunk} {real}");
}

#[test]
fn a_round_or_body_start_stock_holds_every_real_point_of_its_cells() {
    // A round bar, a tube and a body are sampled at column centres; a Conservative copy pads them
    // by the cell's half diagonal so every column whose cell touches the real stock keeps it.
    let cell = 0.7;
    let opts = ProcessOptions { cell: Some(cell), model: StockModel::Conservative, ..ProcessOptions::default() };
    let bar = SetupStockKind::Cylinder { center: [0.0, 0.0, 0.0], radius: 10.0, z_min: 0.0, z_max: 15.0 };
    let tube = SetupStockKind::Tube { center: [0.0, 0.0, 0.0], outer_radius: 10.0, inner_radius: 6.0, z_min: 0.0, z_max: 15.0 };
    let body = SetupStockKind::Body { body: "b".into(), also: Vec::new(), tenon: None };
    let solid = CylinderSolid { center: Vec2::new(0.0, 0.0), radius: 10.0, z_min: 0.0, z_max: 15.0 };
    let mut rng = Lcg(3);
    for (stock, hole) in [(bar, 0.0), (tube, 6.0), (body, 0.0)] {
        let s = setup("op1", [0.0; 3], [1.0, 0.0, 0.0], Z, stock.clone());
        let bodies: [(&str, &(dyn Obstacle + Sync)); 1] = [("b", &solid)];
        let p = process::run(&[SetupRun { setup: &s, operations: vec![] }], &bodies, &opts, &|| false).unwrap();
        let v = p.start("op1").unwrap().view(&Rigid3::IDENTITY);
        let mut real = 0;
        for _ in 0..40_000 {
            let q = Vec3::new(rng.range(-10.0, 10.0), rng.range(-10.0, 10.0), rng.range(0.01, 14.99));
            let r = q.x.hypot(q.y);
            if r < 10.0 - 1e-9 && r > hole + 1e-9 {
                real += 1;
                assert!(v.contains(q), "{stock:?}: real material at {q:?} is missing");
            }
        }
        assert!(real > 15_000, "{real}");
        // The centre copy would miss some (so the check can trip).
        let centre = ProcessOptions { model: StockModel::Centre, ..opts.clone() };
        let c = process::run(&[SetupRun { setup: &s, operations: vec![] }], &bodies, &centre, &|| false).unwrap();
        let cv = c.start("op1").unwrap().view(&Rigid3::IDENTITY);
        let lost = (0..20_000).any(|k| {
            let a = 2.0 * PI * k as f64 / 20_000.0;
            let q = Vec3::new(9.99 * a.cos(), 9.99 * a.sin(), 7.0);
            !cv.contains(q)
        });
        assert!(lost, "{stock:?}: the centre copy holds the whole rim");
    }
}

#[test]
fn a_body_stock_reads_the_same_on_any_cores_and_stops_when_asked() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    /// A solid that counts how often it is asked.
    struct Counted(CylinderSolid, AtomicUsize);
    impl Obstacle for Counted {
        fn signed_distance(&self, p: Vec3) -> Result<f64, crate::ObstacleError> {
            self.1.fetch_add(1, Ordering::Relaxed);
            self.0.signed_distance(p)
        }
        fn bounds(&self) -> (Vec3, Vec3) {
            self.0.bounds()
        }
    }
    let solid = Counted(CylinderSolid { center: Vec2::new(0.0, 0.0), radius: 10.0, z_min: 0.0, z_max: 15.0 }, AtomicUsize::new(0));
    let s = setup("op1", [0.0; 3], [1.0, 0.0, 0.0], Z, SetupStockKind::Body { body: "b".into(), also: Vec::new(), tenon: None });
    let bodies: [(&str, &(dyn Obstacle + Sync)); 1] = [("b", &solid)];
    let opts = ProcessOptions { cell: Some(0.2), ..ProcessOptions::default() };
    let ran = |threads: usize, cancel: &dyn Fn() -> bool| {
        solidcraft_cam_par::with_threads(threads, || process::run(&[SetupRun { setup: &s, operations: vec![] }], &bodies, &opts, cancel).unwrap())
    };
    let one = ran(1, &|| false);
    let all = solid.1.swap(0, Ordering::Relaxed);
    assert!(one.complete);
    assert_eq!(one.start("op1"), ran(4, &|| false).start("op1"));
    // Stopped once the stock has been begun (the first question is before the setup): it ends
    // there, not at the next operation, and the setup is not reported as one that failed.
    for threads in [1, 4] {
        solid.1.store(0, Ordering::Relaxed);
        let asked = std::cell::Cell::new(0);
        let stopped = ran(threads, &|| {
            asked.set(asked.get() + 1);
            asked.get() > 1
        });
        assert!(!stopped.complete && stopped.not_run.is_empty() && stopped.start("op1").is_none(), "{threads}");
        assert!(solid.1.load(Ordering::Relaxed) < all / 2, "{threads}: {} of {all}", solid.1.load(Ordering::Relaxed));
    }
}

#[test]
fn the_conservative_skin_is_tighter_straight_down_than_tilted() {
    let c = 0.25;
    let s = conservative_skin(c, true);
    assert!(near(s.across, 2f64.sqrt() * c, 1e-12) && near(s.along, c / 2f64.sqrt(), 1e-12), "{s:?}");
    let t = conservative_skin(c, false);
    assert!(near(t.across, c / 2f64.sqrt() + 1.5 * 2f64.sqrt() * c, 1e-12) && near(t.along, c / 2f64.sqrt() + c, 1e-12), "{t:?}");
}

/// A three-setup job: OP10 cuts two slots, a setup with no solid given for its body stock cannot
/// run, then OP20 (flipped, sawn at x 70) cuts two slots of its own.
fn three_setups() -> (Vec<Setup>, Vec<Toolpath>) {
    let top = setup("op1", [0.0; 3], [1.0, 0.0, 0.0], Z, SetupStockKind::Box { min: [0.0; 3], max: [100.0, 40.0, 20.0], tenon: None });
    let lost = setup("lost", [0.0; 3], [1.0, 0.0, 0.0], Z, SetupStockKind::Body { body: "nothing".into(), also: Vec::new(), tenon: None });
    let cut = solidcraft_cam_model::SawCut { point: [70.0, 0.0, 0.0], normal: [1.0, 0.0, 0.0], note: "band saw".into() };
    let flip = setup(
        "op2",
        [0.0, 40.0, 0.0],
        [1.0, 0.0, 0.0],
        [0.0, 0.0, -1.0],
        SetupStockKind::FromSetup { setup: "op1".into(), cuts: vec![cut], tenon: None },
    );
    let paths = vec![slot("a", 12.0, 15.0), slot("b", 26.0, 12.0), slot("c", 8.0, 16.0), slot("d", 30.0, 17.0)];
    (vec![top, lost, flip], paths)
}

fn runs_of<'a>(setups: &'a [Setup], paths: &'a [Toolpath], tool: &'a Tool, ops: [usize; 3]) -> Vec<SetupRun<'a>> {
    let mut k = 0;
    setups
        .iter()
        .zip(ops)
        .map(|(s, n)| {
            let operations = paths[k..k + n].iter().map(|p| OperationRun { toolpath: p, tool }).collect();
            k += n;
            SetupRun { setup: s, operations }
        })
        .collect()
}

#[test]
fn a_run_of_the_ends_only_keeps_the_same_ends_and_reports_as_the_whole_run() {
    let (setups, paths) = three_setups();
    let tool = flat(10.0);
    for model in [StockModel::Centre, StockModel::Conservative] {
        let opts = ProcessOptions { cell: Some(0.5), model, ..ProcessOptions::default() };
        let runs = runs_of(&setups, &paths, &tool, [2, 0, 2]);
        let whole = process::run(&runs, &[], &opts, &|| false).unwrap();
        let ends = run_ends(&runs, &[], &opts, &|| false).unwrap();
        assert!(ends.complete && whole.complete);
        assert_eq!(ends.not_run, whole.not_run);
        assert_eq!(ends.not_run.len(), 1, "{:?}", ends.not_run);
        assert_eq!(ends.setups.len(), whole.setups.len());
        for (e, w) in ends.setups.iter().zip(&whole.setups) {
            assert_eq!(e.setup, w.setup);
            assert!(&e.end == w.end(), "{model:?} {}: another end stock", e.setup);
            let reports: Vec<_> = w.operations.iter().map(|o| (o.operation.clone(), o.report.clone())).collect();
            let got: Vec<_> = e.operations.iter().map(|o| (o.operation.clone(), o.report.clone())).collect();
            assert_eq!(got, reports, "{model:?} {}", e.setup);
        }
        assert!(ends.operation("op2", "d").unwrap().report.is_ok());
        assert!(ends.after_setup("op2").unwrap() == whole.after_setup("op2").unwrap());
    }
}

#[test]
fn another_feed_or_speed_is_the_same_cut_and_anything_a_run_reads_is_not() {
    use solidcraft_cam_model::{EngraveContent, MoveRole};
    let engrave = |plunge_feed: f64, stroke_feed: f64, depth: f64| MoveKind::TextEngrave {
        content: EngraveContent::Text { text: "A1".into() },
        height: 3.0,
        angle: 0.0,
        depth,
        retract: 21.0,
        plunge_feed,
        sharp_corners: false,
        strokes: vec![mv(MoveKind::Linear, [12.0, 5.0, 19.8], stroke_feed)],
    };
    let (setups, mut paths) = three_setups();
    paths[1].moves.push(mv(engrave(100.0, 200.0, 0.2), [10.0, 5.0, 20.0], 200.0));
    let mut other = paths[1].clone();
    other.spindle_rpm += 500.0;
    other.coolant = solidcraft_cam_model::Coolant::Mist;
    other.findings.push(solidcraft_cam_model::Finding { at: [0.0; 3], kind: solidcraft_cam_model::FindingKind::Note { text: "a note".into(), lengths: Vec::new() } });
    other.moves.iter_mut().for_each(|m| m.feed *= 3.0);
    other.moves.last_mut().unwrap().kind = engrave(50.0, 90.0, 0.2);
    assert!(other != paths[1] && same_cut(&paths[1], &other));
    let tool = flat(10.0);
    let opts = ProcessOptions { cell: Some(0.5), model: StockModel::Conservative, ..ProcessOptions::default() };
    let ends = |p: &[Toolpath]| run_ends(&runs_of(&setups, p, &tool, [2, 0, 2]), &[], &opts, &|| false).unwrap();
    let was = ends(&paths);
    let mut changed = paths.clone();
    changed[1] = other;
    assert!(ends(&changed) == was, "the same stock and the same reports");

    let edits: [(&str, fn(&mut Toolpath)); 10] = [
        ("operation", |t| t.operation.push('x')),
        ("a control profile", |t| t.control_profile = Some(t.moves.clone())),
        ("tool", |t| t.tool.push('x')),
        ("work plane", |t| t.work_plane = Some(([0.0; 3], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]))),
        ("a move less", |t| drop(t.moves.remove(1))),
        ("a place", |t| t.moves[1].to[0] += 1e-9),
        ("an axis", |t| t.moves[1].axis = [0.0, 1e-9, 1.0]),
        ("a rapid", |t| t.moves.iter_mut().find(|m| m.kind == MoveKind::Linear).unwrap().kind = MoveKind::Rapid),
        ("a role", |t| t.moves[1].role = if t.moves[1].role == MoveRole::Link { MoveRole::Cut } else { MoveRole::Link }),
        ("a mark", |t| t.moves.insert(1, mv(MoveKind::Section { name: "Depth 2".into(), finishing: false }, [0.0; 3], 0.0))),
    ];
    for (what, edit) in edits {
        let mut t = paths[1].clone();
        edit(&mut t);
        assert!(!same_cut(&paths[1], &t), "{what}");
    }
    let mut deeper = paths[1].clone();
    deeper.moves.last_mut().unwrap().kind = engrave(100.0, 200.0, 0.3);
    assert!(!same_cut(&paths[1], &deeper), "a deeper engraving");
}

#[test]
fn a_stop_is_heard_inside_a_long_toolpath() {
    use std::time::{Duration, Instant};
    // One toolpath that goes over a plate again and again, a little lower each time: seconds of work.
    let s = setup("op1", [0.0; 3], [1.0, 0.0, 0.0], Z, SetupStockKind::Box { min: [0.0; 3], max: [100.0, 100.0, 20.0], tenon: None });
    let mut moves = vec![rapid([-10.0, 0.0, 30.0]), line([-10.0, 0.0, 20.0])];
    for lap in 0..400 {
        for row in 0..50 {
            let (y, z) = (2.0 * f64::from(row), 20.0 - 0.04 * f64::from(lap + 1));
            let (from, to) = if row % 2 == 0 { (-10.0, 110.0) } else { (110.0, -10.0) };
            moves.extend([line([from, y, z]), line([to, y, z])]);
        }
    }
    let long = path(moves);
    let tool = flat(10.0);
    let runs = [SetupRun { setup: &s, operations: vec![OperationRun { toolpath: &long, tool: &tool }] }];
    let opts = ProcessOptions { cell: Some(0.25), model: StockModel::Conservative, ..ProcessOptions::default() };
    for cores in [1, 4] {
        let begun = Instant::now();
        let after = Duration::from_millis(300);
        let p = solidcraft_cam_par::with_threads(cores, || run_ends(&runs, &[], &opts, &|| begun.elapsed() > after)).unwrap();
        let took = begun.elapsed();
        assert!(!p.complete && p.stopped_inside, "{cores} cores: it was done in {took:?}");
        // Nothing it cut part way is given as the setup's stock.
        assert!(p.setups[0].operations.is_empty());
        assert!((p.after_setup("op1").unwrap().volume() - 200_000.0).abs() < 2_000.0);
        assert!(took < after + Duration::from_secs(1), "{cores} cores: {took:?}");
    }
}

#[test]
fn a_run_going_on_from_any_start_of_the_job_ends_as_the_whole_run() {
    use solidcraft_cam_par::with_threads;
    let (setups, paths) = three_setups();
    let tool = flat(10.0);
    let opts = ProcessOptions { cell: Some(0.5), model: StockModel::Conservative, ..ProcessOptions::default() };
    let runs = runs_of(&setups, &paths, &tool, [2, 0, 2]);
    let whole = run_ends(&runs, &[], &opts, &|| false).unwrap();
    // A start made by stopping the run after its n-th look at the stop: every place it can stop
    // (before a setup, between two operations, before the first), then going on from there. One
    // stopped inside a toolpath is refused: its stock is cut part way.
    // While a toolpath is cut the stop is looked at by the clock, so the n-th look isn't at the
    // same place each time: gone through again until every place was met.
    let (mut places, mut inside) = (std::collections::BTreeSet::new(), 0);
    for _ in 0..50 {
        for n in 0.. {
            let asked = std::sync::atomic::AtomicUsize::new(0);
            let stop = || asked.fetch_add(1, std::sync::atomic::Ordering::Relaxed) >= n;
            let prior = run_ends(&runs, &[], &opts, &stop).unwrap();
            if prior.complete {
                break;
            }
            if prior.stopped_inside {
                inside += 1;
                assert!(run_from(&prior, &runs, &[], &opts, &|| false).is_err(), "stopped at {n}");
                continue;
            }
            if !places.insert((prior.setups.len(), prior.setups.last().map_or(0, |s| s.operations.len()))) {
                continue;
            }
            for cores in [1, 4] {
                let rest = with_threads(cores, || run_from(&prior, &runs, &[], &opts, &|| false)).unwrap();
                assert!(rest == whole, "stopped at {n}, {cores} cores: another answer");
            }
        }
        if places.len() >= 6 {
            break;
        }
    }
    // Before any setup, before and between OP10's two, after it, and the same in the third.
    assert!(places.len() >= 6 && inside >= 4, "{places:?}, {inside}");
    // A start made from fewer operations: OP10 whole, then OP20's first slot only.
    let short = runs_of(&setups, &paths, &tool, [2, 0, 1]);
    let prior = run_ends(&short, &[], &opts, &|| false).unwrap();
    assert!(run_from(&prior, &runs, &[], &opts, &|| false).unwrap() == whole);
    // The whole job again: nothing to do, the same answer.
    assert!(run_from(&whole, &runs, &[], &opts, &|| false).unwrap() == whole);
    // Going on from it can be stopped too, and goes on again from there.
    let stopped = run_from(&prior, &runs, &[], &opts, &|| true).unwrap();
    assert!(!stopped.complete);
    assert!(run_from(&stopped, &runs, &[], &opts, &|| false).unwrap() == whole);
}

#[test]
fn a_run_refuses_to_go_on_from_a_run_of_another_job() {
    let (setups, paths) = three_setups();
    let tool = flat(10.0);
    let opts = ProcessOptions { cell: Some(0.5), ..ProcessOptions::default() };
    let runs = runs_of(&setups, &paths, &tool, [2, 0, 2]);
    let refused = |prior: &ProcessEnds| matches!(run_from(prior, &runs, &[], &opts, &|| false), Err(SimError::Option { name: "prior", .. }));
    // Its operations in another order, an operation this job does not have, more operations.
    let swapped_paths = [paths[1].clone(), paths[0].clone(), paths[2].clone(), paths[3].clone()];
    let swapped = runs_of(&setups, &swapped_paths, &tool, [2, 0, 2]);
    assert!(refused(&run_ends(&swapped, &[], &opts, &|| false).unwrap()));
    let other = [slot("z", 12.0, 15.0)];
    let one = [SetupRun { setup: &setups[0], operations: vec![OperationRun { toolpath: &other[0], tool: &tool }] }];
    assert!(refused(&run_ends(&one, &[], &opts, &|| false).unwrap()));
    let more = runs_of(&setups, &paths, &tool, [3, 0, 1]);
    assert!(refused(&run_ends(&more, &[], &opts, &|| false).unwrap()));
    // A setup this job does not have, or setups in another order.
    let alone = setup("op9", [0.0; 3], [1.0, 0.0, 0.0], Z, SetupStockKind::Box { min: [0.0; 3], max: [10.0; 3], tenon: None });
    assert!(refused(&run_ends(&[SetupRun { setup: &alone, operations: vec![] }], &[], &opts, &|| false).unwrap()));
    let back = [SetupRun { setup: &setups[1], operations: vec![] }, SetupRun { setup: &setups[0], operations: vec![] }];
    assert!(refused(&run_ends(&back, &[], &opts, &|| false).unwrap()));
    // A setup cut short with a later one after it.
    let mut cut_short = run_ends(&runs, &[], &opts, &|| false).unwrap();
    cut_short.setups[0].operations.pop();
    assert!(refused(&cut_short));
}

#[test]
#[ignore = "timing"]
fn time_a_plate_section_the_quick_way_and_the_plain_way() {
    let s = DexelStock::boxed([0.0, 0.0, 0.0], [152.4, 101.6, 19.05], 0.2489).unwrap();
    let stock = InProcessStock { dexels: s, frame: Rigid3::IDENTITY };
    let v = stock.view(&Rigid3::IDENTITY);
    for quick in [false, true] {
        let t = std::time::Instant::now();
        let sec = v.section_between_with(5.0, 9.0, 0.1, quick).unwrap();
        eprintln!("quick {quick}: {:.3} s, {} regions", t.elapsed().as_secs_f64(), sec.len());
    }
    let t = std::time::Instant::now();
    let top = v.top();
    eprintln!("top {top:?}: {:.3} s", t.elapsed().as_secs_f64());
}

#[test]
fn a_drill_cycles_way_back_out_of_its_own_hole_is_not_a_rapid_into_stock() {
    // Finn's UMC-750 3+2 run (2026-12-19): on Conservative stock each drill's retract from the
    // hole bottom read "a rapid move takes the flutes through material, 17.597 mm deep", upright
    // and in the side work planes alike. The way back out runs up the drill's own axis.
    let drill = || tool(ToolKind::Drill, 6.0, 0.0, 30.0, 40.0, 6.0);
    let run = |p: &Toolpath| {
        let mut stock = DexelStock::from_stock(&SetupStockKind::Box { min: [0.0; 3], max: [50.0, 40.0, 20.0], tenon: None }, 0.5).unwrap();
        crate::sim::simulate_eroded(p, &drill(), &mut stock, &SimOptions::default(), crate::sim::Erosion::round(0.6)).unwrap()
    };
    // `retract` is the R plane's Z in the toolpath's frame, 2 above the hole's top.
    let cycle = |retract: f64| MoveKind::Cycle { cycle: DrillCycle::Drill { dwell_s: 0.0 }, depth: 12.0, retract };
    // Upright, into the top.
    let upright = path(vec![rapid([20.0, 20.0, 40.0]), mv(cycle(22.0), [20.0, 20.0, 20.0], 100.0)]);
    let r = run(&upright);
    assert!(r.removed_volume > 0.0);
    assert!(rapids_into_stock(&r).is_empty(), "{:?}", r.events);
    // Into the +X face, in the side plane (its Z is WCS +X).
    let mut side = path(vec![rapid([0.0, 0.0, 20.0]), mv(cycle(2.0), [0.0, 0.0, 0.0], 100.0)]);
    side.work_plane = side_plane();
    let r = run(&side);
    assert!(r.removed_volume > 0.0);
    assert!(rapids_into_stock(&r).is_empty(), "{:?}", r.events);
    // A rapid across at the hole's depth afterwards is still red.
    side.moves.push(rapid([0.0, 0.0, -8.0]));
    side.moves.push(rapid([8.0, 0.0, -8.0]));
    let r = run(&side);
    assert!(rapids_into_stock(&r).contains(&3), "{:?}", r.events);
}

#[test]
fn a_hit_within_the_erosion_is_a_cuts_skin_only_where_a_cut_has_been() {
    // Verify Vera (2026-12-19): within the erosion says only that the shrunk tool clears the
    // Conservative stock; a rapid less than the erosion into stock no cut has touched is within
    // it too and must stay a problem. Only where every column it meets lies in the skin a cut
    // left is it the stock check's own extra material.
    let first = DexelStock::from_stock(&SetupStockKind::Box { min: [0.0; 3], max: [100.0, 40.0, 20.0], tenon: None }, 0.5).unwrap();
    let erode = crate::sim::Erosion::round(0.6);
    let run = |moves: Vec<Move>, origin: Option<&DexelStock>| {
        let mut stock = first.clone();
        crate::sim::simulate_eroded_from(
            &path(moves),
            &flat(10.0),
            &mut stock,
            &SimOptions::default(),
            erode,
            origin.map(|stock| crate::stock::First { stock, padded: 0.0, certain: None, shaped: false }),
            &|| false,
        )
        .unwrap()
    };
    let rapid_hits = |r: &SimReport| -> Vec<(usize, bool, bool)> {
        r.events
            .iter()
            .filter(|e| matches!(e.kind, EventKind::RapidIntoStock { .. }))
            .map(|e| (e.move_index, e.within_erosion, e.in_cut_skin))
            .collect()
    };
    // A rapid 0.1 mm into the top no cut has touched: within the erosion, not a cut's skin.
    let uncut = vec![rapid([50.0, 20.0, 30.0]), rapid([50.0, 20.0, 19.9])];
    assert_eq!(rapid_hits(&run(uncut.clone(), Some(&first))), vec![(1, true, false)]);
    // A slot cut 5 deep, then a rapid back along it at the slot's floor: only the skin the cut
    // left (its floor and walls).
    let slot = vec![rapid([-10.0, 20.0, 30.0]), rapid([-10.0, 20.0, 15.0]), line([60.0, 20.0, 15.0]), rapid([-10.0, 20.0, 15.0])];
    assert_eq!(rapid_hits(&run(slot.clone(), Some(&first))), vec![(3, true, true)]);
    // The same rapid pushed 0.1 mm across into the wall's uncut side still meets only the
    // skin band beside the cut.
    let mut beside = slot.clone();
    beside[3] = rapid([-10.0, 20.1, 15.0]);
    assert!(rapid_hits(&run(beside, Some(&first))).iter().all(|&(_, w, s)| !w || s));
    // Running on past the slot's end into stock no cut has touched: not a cut's skin.
    let mut past = slot.clone();
    past.push(rapid([80.0, 20.0, 15.0]));
    let hits = rapid_hits(&run(past, Some(&first)));
    assert!(hits.iter().any(|&(m, _, s)| m == 4 && !s), "{hits:?}");
    // Without the setup's first stock nothing is said to be a cut's skin.
    assert!(rapid_hits(&run(slot, None)).iter().all(|&(_, _, s)| !s));
}

/// A box that also says, exactly, whether a cylinder standing along Z misses it (as the facets
/// do), and nothing for any other axis.
struct SaysMisses(BoxSolid);

impl Obstacle for SaysMisses {
    fn signed_distance(&self, p: Vec3) -> Result<f64, ObstacleError> {
        self.0.signed_distance(p)
    }
    fn bounds(&self) -> (Vec3, Vec3) {
        self.0.bounds()
    }
    fn min_over_disc(&self, center: Vec3, normal: Vec3, radius: f64) -> Option<Result<f64, ObstacleError>> {
        self.0.min_over_disc(center, normal, radius)
    }
    fn box_bounds(&self, min: Vec3, max: Vec3) -> Option<Result<(f64, f64), ObstacleError>> {
        self.0.box_bounds(min, max)
    }
    fn misses_cylinder(&self, base: Vec3, axis: Vec3, h0: f64, h1: f64, radius: f64) -> Option<Result<bool, ObstacleError>> {
        if (axis - Vec3::Z).len() > 1e-12 {
            return None;
        }
        let (lo, hi) = (self.0.min, self.0.max);
        let apart_z = base.z + h1 < lo.z || base.z + h0 > hi.z;
        let dx = (lo.x - base.x).max(base.x - hi.x).max(0.0);
        let dy = (lo.y - base.y).max(base.y - hi.y).max(0.0);
        Some(Ok(apart_z || dx.hypot(dy) > radius))
    }
}

#[test]
fn a_retract_out_of_its_own_cut_asks_the_part_only_for_the_column_above_the_tool() {
    // A flat 10 along the block's y = 0 wall at Z10, touching it, then straight up 20: the climb
    // below the tool's top at the start (Z40) is inside the pose the cut ended in.
    let p = path(vec![rapid([-10.0, -5.0, 30.0]), rapid([-10.0, -5.0, 10.0]), line([40.0, -5.0, 10.0]), rapid([40.0, -5.0, 30.0])]);
    let opts = PartCheckOptions::default();
    let block = || BoxSolid { min: Vec3::new(0.0, 0.0, 0.0), max: Vec3::new(50.0, 30.0, 20.0) };
    let plain = check_part(&p, &flat(10.0), Some(&block()), None, &opts).unwrap();
    let said = check_part(&p, &flat(10.0), Some(&SaysMisses(block())), None, &opts).unwrap();
    assert!(plain.events.is_empty() && said.events.is_empty(), "{:?} {:?}", plain.events, said.events);
    assert!(said.cells_searched < plain.cells_searched, "{} vs {}", said.cells_searched, plain.cells_searched);
    assert!(plain.min_clearance[3].is_some() && said.min_clearance[3].is_none());
    assert_eq!(said.min_clearance[2], plain.min_clearance[2]);
    // A shelf over the wall from Z45: the column the tool's top sweeps (Z40 to 60) meets it, so the
    // climb is checked whole and the collision is found as before.
    let shelf = || BoxSolid { min: Vec3::new(35.0, -12.0, 45.0), max: Vec3::new(45.0, 2.0, 50.0) };
    let plain = check_part(&p, &flat(10.0), Some(&shelf()), None, &opts).unwrap();
    let said = check_part(&p, &flat(10.0), Some(&SaysMisses(shelf())), None, &opts).unwrap();
    assert!(plain.events.iter().any(|e| e.move_index == 3 && matches!(e.kind, EventKind::PartCollision { .. })), "{:?}", plain.events);
    assert_eq!(said.events, plain.events);
    // A tool necked above its flutes (a 6 shank on a 10 cutter) climbing straight up passes its
    // flutes through where its shank stood: never left out.
    let necked = tool(ToolKind::FlatEndMill, 10.0, 0.0, 20.0, 30.0, 6.0);
    let plain = check_part(&p, &necked, Some(&block()), None, &opts).unwrap();
    let said = check_part(&p, &necked, Some(&SaysMisses(block())), None, &opts).unwrap();
    assert_eq!((said.cells_searched, &said.events, &said.min_clearance), (plain.cells_searched, &plain.events, &plain.min_clearance));
    // The same way up in two rapids reads as in one: clear beside the wall, and into the shelf a
    // hit by the second, which is the one that gets there.
    let two = path(vec![
        rapid([-10.0, -5.0, 30.0]),
        rapid([-10.0, -5.0, 10.0]),
        line([40.0, -5.0, 10.0]),
        rapid([40.0, -5.0, 14.0]),
        rapid([40.0, -5.0, 30.0]),
    ]);
    let said = check_part(&two, &flat(10.0), Some(&SaysMisses(block())), None, &opts).unwrap();
    assert!(said.events.is_empty() && said.min_clearance[3].is_none() && said.min_clearance[4].is_none(), "{said:?}");
    let said = check_part(&two, &flat(10.0), Some(&SaysMisses(shelf())), None, &opts).unwrap();
    let hits: Vec<usize> = said.events.iter().filter(|e| matches!(e.kind, EventKind::PartCollision { .. })).map(|e| e.move_index).collect();
    assert!(!hits.is_empty() && hits.iter().all(|m| *m == 4), "{:?}", said.events);
    // After a rapid (not out of a cut) the climb is checked whole too.
    let q = path(vec![rapid([-10.0, -5.0, 30.0]), rapid([40.0, -5.0, 10.0]), rapid([40.0, -5.0, 30.0])]);
    let plain = check_part(&q, &flat(10.0), Some(&block()), None, &opts).unwrap();
    let said = check_part(&q, &flat(10.0), Some(&SaysMisses(block())), None, &opts).unwrap();
    assert_eq!(said.min_clearance, plain.min_clearance);
}

/// A part whose first few distances can't be measured.
struct AnswersLate {
    part: SaysMisses,
    refusals: std::sync::atomic::AtomicUsize,
}

impl AnswersLate {
    fn refuses(&self) -> bool {
        use std::sync::atomic::Ordering::Relaxed;
        let left = self.refusals.load(Relaxed);
        self.refusals.store(left.saturating_sub(1), Relaxed);
        left > 0
    }
}

impl Obstacle for AnswersLate {
    fn signed_distance(&self, p: Vec3) -> Result<f64, ObstacleError> {
        if self.refuses() { Err(ObstacleError::Failed("the kernel did not answer".into())) } else { self.part.signed_distance(p) }
    }
    fn bounds(&self) -> (Vec3, Vec3) {
        self.part.bounds()
    }
    fn misses_cylinder(&self, base: Vec3, axis: Vec3, h0: f64, h1: f64, radius: f64) -> Option<Result<bool, ObstacleError>> {
        self.part.misses_cylinder(base, axis, h0, h1, radius)
    }
}

#[test]
fn a_lift_out_of_a_cut_too_deep_is_said_once_whatever_is_over_the_flutes() {
    // A drill under a holder with a groove in it, so the whole tool does not widen all the way up.
    let segment = |height: f64, d: f64| HolderSegment { height, lower_diameter: d, upper_diameter: d };
    let holder = Holder { description: "h".into(), product_id: None, segments: vec![segment(20.0, 30.0), segment(5.0, 24.0), segment(20.0, 30.0)] };
    let bare = tool(ToolKind::Drill, 6.0, 0.0, 30.0, 40.0, 6.0);
    let held = Tool { holder: Some(holder.clone()), ..bare.clone() };
    let block = || BoxSolid { min: Vec3::new(0.0, 0.0, 0.0), max: Vec3::new(50.0, 30.0, 20.0) };
    let opts = PartCheckOptions::default();
    let hits = |moves: Vec<Move>, t: &Tool, part: &(dyn Obstacle + Sync)| -> Vec<(usize, bool, f64)> {
        let r = check_part(&path(moves), t, Some(part), None, &opts).unwrap();
        r.events.iter().map(|e| (e.move_index, e.kind == EventKind::Gouge, e.depth)).collect()
    };
    let at = |z: f64| [25.0, 15.0, z];
    // 0.5 into the block by a feed, and straight up: the cut's hit alone, in one lift or two.
    let ups = [vec![rapid(at(40.0))], vec![rapid(at(21.0)), rapid(at(40.0))]];
    for (t, up) in [&bare, &held].into_iter().flat_map(|t| ups.iter().map(move |up| (t, up))) {
        let mut moves = vec![rapid(at(40.0)), line(at(19.5))];
        moves.extend(up.clone());
        let found = hits(moves, t, &SaysMisses(block()));
        assert!(matches!(found[..], [(1, true, d)] if near(d, 0.5, 0.05)), "{found:?}");
    }
    // A rapid down that starts the cut under the top still shows, and so does one the lift follows.
    let found = hits(vec![rapid(at(40.0)), rapid(at(19.7)), line(at(19.5)), rapid(at(40.0))], &held, &SaysMisses(block()));
    assert!(matches!(found[..], [(1, false, _), (2, true, _)]), "{found:?}");
    let found = hits(vec![rapid(at(40.0)), rapid(at(19.5)), rapid(at(40.0))], &held, &SaysMisses(block()));
    assert!(found.iter().any(|h| h.0 == 1 && !h.1) && found.iter().any(|h| h.0 == 2 && !h.1), "{found:?}");
    // Up through metal over its flutes: a cutter wider than its shank, under a shelf.
    let necked = Tool { holder: Some(holder), ..tool(ToolKind::FlatEndMill, 10.0, 0.0, 5.0, 40.0, 4.0) };
    let shelf = BoxSolid { min: Vec3::new(29.0, 0.0, 30.0), max: Vec3::new(50.0, 30.0, 35.0) };
    let found = hits(vec![rapid([10.0, 15.0, 20.0]), line([25.0, 15.0, 20.0]), rapid(at(60.0))], &necked, &SaysMisses(shelf));
    assert!(found.iter().any(|h| h.0 == 2 && !h.1), "{found:?}");
    // Where the part has no answer for any of the cut's deep poses, the hit is told on the way up.
    let mut told_by_the_lift = 0;
    for refusals in 1..200 {
        let part = AnswersLate { part: SaysMisses(block()), refusals: std::sync::atomic::AtomicUsize::new(refusals) };
        let moves = vec![rapid(at(40.0)), line(at(19.5)), rapid(at(40.0))];
        let r = solidcraft_cam_par::with_threads(1, || check_part(&path(moves), &held, Some(&part), None, &opts)).unwrap();
        let hit = |m: usize| r.events.iter().any(|e| e.move_index == m);
        if r.left_out.iter().any(|l| l.move_index == 2) {
            break;
        }
        assert!(hit(1) || hit(2), "{refusals}: {:?}", r.events);
        told_by_the_lift += usize::from(!hit(1));
    }
    assert!(told_by_the_lift > 0);
}

#[test]
fn an_engraving_into_the_part_at_its_depth_is_no_gouge_and_its_strokes_lift_out_clear() {
    // A shop part (2026-12-22): a small ball engraving a few thousandths into the part's top
    // read "the tool cuts into the part" and "the flutes hits the part" (each stroke rapids
    // straight up out of the line it cut, inside the one engraving move). The engine takes the
    // flutes in by the engraving's depth; the stroke's lift is a retract out of its own cut.
    let depth = 0.127;
    let engraving = |bottom: f64| {
        let strokes = vec![
            rapid([10.0, 10.0, 22.5]),
            mv(MoveKind::Linear, [10.0, 10.0, bottom], 100.0),
            mv(MoveKind::Linear, [16.0, 10.0, bottom], 400.0),
            rapid([16.0, 10.0, 22.5]),
        ];
        let text = mv(
            MoveKind::TextEngrave {
                content: EngraveContent::Text { text: "-".into() },
                height: 3.0,
                angle: 0.0,
                depth: 20.0 - bottom,
                retract: 22.5,
                plunge_feed: 100.0,
                sharp_corners: true,
                strokes,
            },
            [10.0, 10.0, 20.0],
            400.0,
        );
        path(vec![rapid([10.0, 10.0, 30.0]), rapid([10.0, 10.0, 22.5]), text])
    };
    let ball = tool(ToolKind::BallEndMill, 1.5875, 0.79375, 3.0, 30.0, 3.175);
    let block = || SaysMisses(BoxSolid { min: Vec3::new(0.0, 0.0, 0.0), max: Vec3::new(50.0, 30.0, 20.0) });
    let marking = PartCheckOptions { radial_stock_to_leave: -depth, axial_stock_to_leave: -depth, ..PartCheckOptions::default() };
    let r = check_part(&engraving(20.0 - depth), &ball, Some(&block()), None, &marking).unwrap();
    assert!(r.events.is_empty(), "{:?}", r.events);
    // Deeper than it was asked to mark: a gouge.
    let r = check_part(&engraving(20.0 - 3.0 * depth), &ball, Some(&block()), None, &marking).unwrap();
    assert!(r.events.iter().any(|e| matches!(e.kind, EventKind::Gouge)), "{:?}", r.events);
    // The same under a holder with a groove, narrower over its flange: no one look clears such a
    // tool, and the lifts read "RAPID into the part" (a shop part, 2026-12-25).
    let mut grooved = ball.clone();
    let ring = |height: f64, d: f64| HolderSegment { height, lower_diameter: d, upper_diameter: d };
    grooved.holder = Some(Holder { description: String::new(), product_id: None, segments: vec![ring(20.0, 40.0), ring(4.0, 30.0), ring(10.0, 40.0)] });
    let r = check_part(&engraving(20.0 - depth), &grooved, Some(&block()), None, &marking).unwrap();
    assert!(r.events.is_empty(), "{:?}", r.events);
    let r = check_part(&engraving(20.0 - 3.0 * depth), &grooved, Some(&block()), None, &marking).unwrap();
    assert!(r.events.iter().any(|e| matches!(e.kind, EventKind::Gouge)), "{:?}", r.events);
}

/// The minimum of a convex function on `lo..=hi` by golden-section search.
fn golden_min_reference(f: impl Fn(f64) -> f64, lo: f64, hi: f64) -> f64 {
    const G: f64 = 0.618_033_988_749_894_8;
    let (mut a, mut b) = (lo, hi);
    let mut c = b - G * (b - a);
    let mut d = a + G * (b - a);
    let (mut fc, mut fd) = (f(c), f(d));
    for _ in 0..60 {
        if (b - a).abs() < 1e-12 {
            break;
        }
        if fc < fd {
            b = d;
            d = c;
            fd = fc;
            c = b - G * (b - a);
            fc = f(c);
        } else {
            a = c;
            c = d;
            fc = fd;
            d = a + G * (b - a);
            fd = f(d);
        }
    }
    (a + b) / 2.0
}

/// The bottom of a vertical tool's sweep along a sloped line (cut_vertical) is the lowest of a
/// few candidate points, never above the golden-section search it replaced or any of 4,000
/// samples along the line, for every tool shape that widens (Sam's 3D speed measure
/// 2026-12-21). Every candidate is a real height of the sweep, so it is never below either.
#[test]
fn a_vertical_sweeps_bottom_is_the_lowest_candidate_point() {
    let tools = [
        tool(ToolKind::BallEndMill, 6.35, 3.175, 19.0, 30.0, 6.35),
        tool(ToolKind::BullNoseEndMill, 12.7, 0.762, 25.0, 40.0, 12.7),
        tool(ToolKind::FlatEndMill, 12.7, 0.0, 25.0, 40.0, 12.7),
        tool(ToolKind::ChamferMill, 6.35, 0.0, 3.2, 20.0, 6.35),
        tool(ToolKind::Drill, 4.5, 0.0, 30.0, 40.0, 4.5),
    ];
    let mut rng = Lcg(7);
    let mut candidates = Vec::new();
    for t in &tools {
        let Ok(c) = Cutter::from_tool(t) else { continue };
        if !c.flutes_widen() {
            continue;
        }
        let radius = c.max_radius(|k| k == ToolPart::Flutes);
        let flute = c.flute_length();
        let profile = c.bottom_profile();
        // The profile answers the cutter's own bottom, to the last bit, at every distance.
        for k in 0..=20_000 {
            let d = radius * 1.01 * k as f64 / 20_000.0;
            assert_eq!(crate::cutter::bottom_in(&profile, d), c.flute_bottom(d), "{:?} at {d}", t.kind);
        }
        for st in &profile {
            for d in [st.from, st.to, st.to + 1e-13, st.to - 1e-13] {
                assert_eq!(crate::cutter::bottom_in(&profile, d), c.flute_bottom(d), "{:?} at {d}", t.kind);
            }
        }
        for _ in 0..400 {
            // A line `p` from the axis, the column's reach ±√(R² - p²) along it, a slope.
            let p = rng.range(0.0, radius * 0.999);
            let reach = (radius * radius - p * p).sqrt();
            let (u0, u1) = (rng.range(-reach, reach), rng.range(-reach, reach));
            let (u0, u1) = (u0.min(u1), u0.max(u1));
            let s = [0.0, rng.range(-0.2, 0.2), rng.range(-3.0, 3.0), rng.range(-40.0, 40.0)][(rng.next() * 4.0) as usize % 4];
            let f = |u: f64| s * u + c.flute_bottom(p.hypot(u).min(radius)).unwrap_or(flute);
            candidates.clear();
            crate::cutter::sweep_low_candidates(&profile, p, s, &mut candidates);
            // A few points, however many pieces the corner is made of.
            assert!(candidates.len() <= 3, "{:?}: {} candidates", t.kind, candidates.len());
            let mut low = f(u0).min(f(u1));
            for &u in &candidates {
                if u > u0 && u < u1 {
                    low = low.min(f(u));
                }
            }
            let golden = f(golden_min_reference(f, u0, u1));
            let sampled = (0..=4000).map(|k| f(u0 + (u1 - u0) * k as f64 / 4000.0)).fold(f64::INFINITY, f64::min);
            assert!(
                low <= golden + 1e-9 && low <= sampled + 1e-9,
                "{:?}: p {p} s {s} u {u0}..{u1}: {low} vs golden {golden}, sampled {sampled}",
                t.kind
            );
        }
    }
}

/// Passing quickly over the columns a straight-down move takes nothing from (`Glide`) changes no
/// column: random moves of every tool shape that widens, short and long, level, sloped, steep
/// and straight down, into stock with columns of several pieces, leave what cutting every column
/// in full leaves, to the last bit, volumes included, on one core and on four. The height a
/// column is passed over by is never above the lowest of the sweep there.
#[test]
fn a_quick_pass_over_columns_takes_what_cutting_every_column_in_full_takes() {
    use crate::motion::Span;
    let span = |from: Vec3, to: Vec3, axis: Vec3| Span { move_index: 0, from, to, axis_from: axis, axis_to: axis, rapid: false, feed: 1000.0 };
    let tools = [
        tool(ToolKind::BallEndMill, 6.35, 3.175, 12.0, 30.0, 6.35),
        tool(ToolKind::BallEndMill, 25.4, 12.7, 14.0, 40.0, 25.4),
        tool(ToolKind::BullNoseEndMill, 12.7, 0.762, 9.0, 40.0, 12.7),
        tool(ToolKind::BullNoseEndMill, 50.8, 1.524, 9.0, 40.0, 12.7),
        tool(ToolKind::FlatEndMill, 12.7, 0.0, 9.0, 40.0, 12.7),
        tool(ToolKind::ChamferMill, 6.35, 0.0, 3.2, 20.0, 6.35),
        tool(ToolKind::Drill, 4.5, 0.0, 30.0, 40.0, 4.5),
    ];
    let mut rng = Lcg(1223);
    for t in &tools {
        let cutter = Cutter::from_tool(t).unwrap();
        assert!(cutter.flutes_widen(), "{:?}", t.kind);
        let mut start = block();
        // Slots right through from the side: columns of two and three pieces.
        let side = Cutter::from_tool(&tool(ToolKind::FlatEndMill, 4.0, 0.0, 60.0, 80.0, 4.0)).unwrap();
        for (x, z) in [(30.0, 6.0), (34.0, 14.0), (70.0, 10.0)] {
            start.cut_span(&side, &span(Vec3::new(x, -5.0, z), Vec3::new(x + 12.0, -5.0, z), Vec3::Y));
        }
        assert!((0..200).any(|i| start.column(i, 20).len() > 1));
        let mut at = Vec3::new(50.0, 20.0, 12.0);
        let mut spans = Vec::new();
        for k in 0..400 {
            let to = match k % 8 {
                0 => Vec3::new(rng.range(-9.0, 109.0), rng.range(-9.0, 49.0), at.z),
                1 => Vec3::new(rng.range(-9.0, 109.0), rng.range(-9.0, 49.0), rng.range(-2.0, 19.0)),
                2 => Vec3::new(at.x, at.y, rng.range(2.0, 19.0)),
                3 => Vec3::new(at.x + rng.range(-1e-3, 1e-3), at.y, rng.range(2.0, 19.0)),
                4 => Vec3::new(at.x + 5.0, at.y, at.z),
                _ => at + Vec3::new(rng.range(-0.8, 0.8), rng.range(-0.8, 0.8), rng.range(-0.3, 0.3)),
            };
            spans.push(span(at, to, Vec3::Z));
            at = if k % 40 == 39 { Vec3::new(rng.range(0.0, 100.0), rng.range(0.0, 40.0), rng.range(8.0, 19.5)) } else { to };
        }
        let (mut quick, mut plain) = (start.clone(), start.clone());
        for s in &spans {
            let (a, b) = (quick.cut_span(&cutter, s), plain.cut_span_plain(&cutter, s));
            assert_eq!(a.to_bits(), b.to_bits(), "{:?}: {s:?}", t.kind);
        }
        assert!(quick == plain, "{:?}", t.kind);
        for cores in [1, 4] {
            let mut together = start.clone();
            solidcraft_cam_par::with_threads(cores, || together.cut_spans(&cutter, &spans, &|| false));
            assert!(together == plain, "{:?} on {cores} cores", t.kind);
        }
        // The height itself, against the bottom at 200 places along the move.
        for s in &spans {
            let Some(glide) = crate::cutter::Glide::new(cutter.bottom(), s.from, s.to) else { continue };
            let radius = cutter.max_radius(|k| k == ToolPart::Flutes);
            for _ in 0..4 {
                let on = s.from + (s.to - s.from) * rng.next();
                let (turn, out) = (rng.range(0.0, std::f64::consts::TAU), radius * rng.range(0.0, 1.0).sqrt());
                let (x, y) = (on.x + out * turn.cos(), on.y + out * turn.sin());
                let floor = glide.floor((x - s.from.x, y - s.from.y));
                for k in 0..=200 {
                    let p = s.from + (s.to - s.from) * (f64::from(k) / 200.0);
                    let Some(h) = cutter.flute_bottom((p.x - x).hypot(p.y - y)) else { continue };
                    assert!(floor <= p.z + h, "{:?} at {x} {y}: {floor} over {} of {s:?}", t.kind, p.z + h);
                }
            }
        }
    }
}

/// A setup turned over cuts the stock with the tool pointing up from below: the same sweep as
/// straight down, upside down, to the last bit, and what a tool stepped finely along the same
/// lines takes (SurfCAM row 215, 2026-12-23: the stock of a flipped bar took 113 s stepped).
#[test]
fn a_cut_from_below_is_the_cut_from_above_upside_down() {
    let tools = [
        tool(ToolKind::BallEndMill, 6.35, 3.175, 19.0, 30.0, 6.35),
        tool(ToolKind::BullNoseEndMill, 12.7, 0.762, 25.0, 40.0, 12.7),
        tool(ToolKind::FlatEndMill, 12.7, 0.0, 6.0, 40.0, 12.7),
        tool(ToolKind::Drill, 4.5, 0.0, 30.0, 40.0, 4.5),
    ];
    let up = Vec3::Z;
    let down = Vec3::new(0.0, 0.0, -1.0);
    let turned = |v: Vec3| Vec3::new(v.x, v.y, -v.z);
    let line = |from: Vec3, to: Vec3, axis: Vec3| crate::motion::Span {
        move_index: 0,
        from,
        to,
        axis_from: axis,
        axis_to: axis,
        rapid: false,
        feed: 1000.0,
    };
    let mut rng = Lcg(11);
    for t in &tools {
        let c = Cutter::from_tool(t).unwrap();
        assert!(c.flutes_widen(), "{:?}", t.kind);
        let block = DexelStock::boxed([0.0, 0.0, -20.0], [40.0, 30.0, 0.0], 0.5).unwrap();
        let mut above = block.clone();
        let mut below = DexelStock::boxed([0.0, 0.0, 0.0], [40.0, 30.0, 20.0], 0.5).unwrap();
        let mut at = Vec3::new(5.0, 5.0, -3.0);
        for k in 0..60 {
            let to = Vec3::new(rng.range(-5.0, 45.0), rng.range(-5.0, 35.0), rng.range(-14.0, 2.0));
            // Level, sloped, straight down and standing still.
            let to = match k % 4 {
                0 => Vec3::new(to.x, to.y, at.z),
                1 => Vec3::new(at.x, at.y, to.z),
                2 if k % 8 == 2 => at,
                _ => to,
            };
            let part = |_: ToolPart| true;
            assert_eq!(above.overlap(&c, to, up, part), below.overlap(&c, turned(to), down, part), "{:?} pose {k}", t.kind);
            let (span, flipped) = (line(at, to, up), line(turned(at), turned(to), down));
            let (took, took_below) = (above.cut_span(&c, &span), below.cut_span(&c, &flipped));
            assert!(near(took, took_below, 1e-6), "{:?} cut {k}: {took} vs {took_below}", t.kind);
            // Stepped finely from below, one cut on its own: never more than the sweep takes,
            // and all of it but the slivers between the steps.
            if k % 10 < 4 {
                let fresh = DexelStock::boxed([0.0, 0.0, 0.0], [40.0, 30.0, 20.0], 0.5).unwrap();
                let (mut swept, mut stepped) = (fresh.clone(), fresh);
                swept.cut_span(&c, &flipped);
                let n = 1500;
                for i in 0..=n {
                    stepped.cut_pose(&c, flipped.at(i as f64 / n as f64).tip, down);
                }
                let (nx, ny) = swept.dims();
                for (i, j) in (0..ny).flat_map(|j| (0..nx).map(move |i| (i, j))) {
                    let long = |s: &DexelStock| s.column(i, j).iter().map(|(a, b)| b - a).sum::<f64>();
                    let more = long(&stepped) - long(&swept);
                    assert!((-1e-6..0.6).contains(&more), "{:?} cut {k} column {i},{j}: {more} mm", t.kind);
                }
                // On a slope a step stands up to one step's drop off the lowest place, anywhere
                // over the block's 40 x 30 mm.
                let drop = (span.to.z - span.from.z).abs() / n as f64 * 40.0 * 30.0;
                let more = stepped.volume() - swept.volume();
                assert!(more < 0.5 + drop, "{:?} cut {k}: {more} cubic mm against {drop}", t.kind);
            }
            at = to;
        }
        assert!(above.volume() < block.volume() * 0.95, "{:?} cut next to nothing", t.kind);
        let (nx, ny) = above.dims();
        for (i, j) in (0..ny).flat_map(|j| (0..nx).map(move |i| (i, j))) {
            let over: Vec<(f64, f64)> = below.column(i, j).iter().rev().map(|&(a, b)| (-b, -a)).collect();
            assert_eq!(above.column(i, j), &over[..], "{:?} column {i},{j}", t.kind);
        }
    }
}

/// How far the point `q` is outside the nearest flute piece of `c`, at its best place on the move
/// from `a` to `b` along `axis` (0 or less: the tool passes through it). For each piece the
/// distance is convex along the move, so halving finds its least.
fn outside_on_the_way(c: &Cutter, a: Vec3, b: Vec3, axis: Vec3, q: Vec3) -> f64 {
    use crate::cutter::Piece;
    let mut least = f64::INFINITY;
    for (_, piece) in c.pieces().iter().filter(|(k, _)| *k == ToolPart::Flutes) {
        let off = |s: f64| {
            let w = q - a.lerp(b, s);
            let h = w.dot(axis);
            let across = (w.dot(w) - h * h).max(0.0).sqrt();
            let (h0, h1) = piece.h_range();
            let side = match *piece {
                Piece::Frustum { h0, h1, r0, r1 } => across - (r0 + (r1 - r0) * (h - h0) / (h1 - h0)),
                Piece::Sphere { hc, radius, .. } => (across * across + (h - hc) * (h - hc)).sqrt() - radius,
            };
            side.max(h0 - h).max(h - h1)
        };
        let (mut lo, mut hi) = (0.0, 1.0);
        for _ in 0..90 {
            let (s, t) = (lo + (hi - lo) / 3.0, hi - (hi - lo) / 3.0);
            if off(s) <= off(t) { hi = t } else { lo = s }
        }
        least = least.min(off(0.5 * (lo + hi))).min(off(0.0)).min(off(1.0));
    }
    least
}

/// What a tool standing along `axis` takes on the move from `a` to `b`, looked at in `lines`
/// random lines: each end is on the tool somewhere on the move, a hair past it is not, and the
/// tool stood anywhere on the move reaches nothing more. The number of ends looked at.
fn whole_move_is_exact(c: &Cutter, a: Vec3, b: Vec3, axis: Vec3, lines: usize, rng: &mut Lcg, what: &str) -> usize {
    let flutes = |p: ToolPart| p == ToolPart::Flutes;
    let sweep = crate::cutter::Sweep::new(c, a, b, axis, flutes);
    let (lo, hi) = (c.bounds(a, axis, flutes).unwrap(), c.bounds(b, axis, flutes).unwrap());
    let (lo, hi) = (lo.0.min(hi.0), lo.1.max(hi.1));
    let (mut cut, mut ends) = (Vec::new(), 0);
    for _ in 0..lines {
        let (x, y) = (rng.range(lo.x - 1.0, hi.x + 1.0), rng.range(lo.y - 1.0, hi.y + 1.0));
        sweep.column(x, y, &mut cut);
        let off = |z: f64| outside_on_the_way(c, a, b, axis, Vec3::new(x, y, z));
        for &(z0, z1) in &cut {
            ends += 2;
            assert!(off(z0) < 1e-6 && off(z1) < 1e-6, "{what}: {z0}..{z1} is off the tool by {} and {}", off(z0), off(z1));
            assert!(off(z0 - 1e-3) > 0.0 && off(z1 + 1e-3) > 0.0, "{what}: {z0}..{z1} stops short");
        }
        let mut stood = Vec::new();
        for i in 0..=40 {
            c.line_intervals(a.lerp(b, i as f64 / 40.0), axis, Vec3::new(x, y, 0.0), Vec3::Z, flutes, &mut stood);
            for &(z0, z1) in &stood {
                // A line only grazing the tool may be missed: never more than a hair.
                let held = cut.iter().any(|&(c0, c1)| c0 <= z0 + 1e-6 && z1 <= c1 + 1e-6);
                assert!(held || z1 - z0 < 1e-3, "{what}: standing at {i} takes {z0}..{z1}, not in {cut:?}");
            }
        }
    }
    ends
}

/// A tool at any tilt cuts a whole straight move at once, exactly (3+2 stock was cut half a cell
/// at a time: Iggy, 2026-12-23). Level tools, flat moves, plunges along the axis and standing
/// still among them.
#[test]
fn a_tilted_tools_whole_move_is_cut_exactly() {
    let mut undercut = tool(ToolKind::DovetailMill, 12.7, 0.3, 6.0, 40.0, 6.35);
    undercut.taper_angle = Some(0.4);
    undercut.neck_diameter = Some(6.0);
    let tools = [
        tool(ToolKind::BallEndMill, 6.35, 3.175, 19.0, 30.0, 6.35),
        tool(ToolKind::BullNoseEndMill, 12.7, 0.762, 25.0, 40.0, 12.7),
        tool(ToolKind::FlatEndMill, 50.8, 0.0, 12.0, 40.0, 25.4),
        tool(ToolKind::Drill, 8.0, 0.0, 30.0, 40.0, 8.0),
        undercut,
    ];
    let mut rng = Lcg(23);
    let mut ends = 0;
    for t in &tools {
        let c = Cutter::from_tool(t).unwrap();
        for k in 0..160 {
            let axis = match k % 8 {
                0 => Vec3::X,
                1 => Vec3::new(0.0, -1.0, 0.0),
                2 => Vec3::new(0.0, 0.0, -1.0),
                3 => Vec3::Z,
                4 => Vec3::new(1.0, 0.0, 1.0).normalized().unwrap(),
                _ => Vec3::new(rng.range(-1.0, 1.0), rng.range(-1.0, 1.0), rng.range(-1.0, 1.0)).normalized().unwrap(),
            };
            let a = Vec3::new(rng.range(-10.0, 10.0), rng.range(-10.0, 10.0), rng.range(-10.0, 10.0));
            let any = Vec3::new(rng.range(-30.0, 30.0), rng.range(-30.0, 30.0), rng.range(-30.0, 30.0));
            let b = match k % 5 {
                0 => a,
                1 => a + axis * rng.range(-20.0, 20.0),
                2 => a + (any - axis * any.dot(axis)),
                3 => Vec3::new(any.x, any.y, a.z),
                _ => any,
            };
            ends += whole_move_is_exact(&c, a, b, axis, 60, &mut rng, &format!("{:?} {k}", t.kind));
        }
    }
    assert!(ends > 10_000, "{ends} ends looked at");
}

/// A side setup taken from an imported face stands the tool a hair off level: the cut still never
/// leaves the tool. With the end faces worked out by height alone it left by 0.7 mm at 1e-7 off
/// and by 43 mm at 1e-8, taking stock that is still there (Verify Vera, 2026-12-23).
#[test]
fn a_tool_a_hair_off_level_or_off_vertical_cuts_only_what_it_reaches() {
    let c = Cutter::from_tool(&tool(ToolKind::FlatEndMill, 12.7, 0.0, 25.0, 40.0, 12.7)).unwrap();
    let ball = Cutter::from_tool(&tool(ToolKind::BallEndMill, 12.7, 6.35, 25.0, 40.0, 12.7)).unwrap();
    let mut rng = Lcg(711);
    let mut ends = 0;
    let stands = [(Vec3::X, Vec3::Z), (Vec3::new(0.0, -1.0, 0.0), Vec3::Z), (Vec3::new(0.6, 0.8, 0.0), Vec3::Z), (Vec3::Z, Vec3::X)];
    for (stand, lean) in stands {
        let mut hair = 3.2e-5;
        while hair > 1e-13 {
            hair *= 0.316;
            for side in [1.0, -1.0] {
                let tip = side * hair;
                let axis = (stand + lean * tip).normalized().unwrap();
                let a = Vec3::new(rng.range(-10.0, 10.0), rng.range(-10.0, 10.0), rng.range(-10.0, 10.0));
                let any = Vec3::new(rng.range(-30.0, 30.0), rng.range(-30.0, 30.0), rng.range(-30.0, 30.0));
                let across = any - axis * any.dot(axis);
                let along = axis * rng.range(-25.0, 25.0);
                for (way, b) in
                    [("along", a + along), ("across", a + across), ("between", a + any), ("a hair along", a + across + axis * (3.0 * tip))]
                {
                    for c in [&c, &ball] {
                        ends += whole_move_is_exact(c, a, b, axis, 40, &mut rng, &format!("{tip:e} off {stand:?}, {way}"));
                    }
                }
            }
        }
    }
    assert!(ends > 10_000, "{ends} ends looked at");
}

/// A 90° spot or chamfer mill at 45° stands one side of its cone straight up. Moving across the
/// tilt it left stock behind: 275 of 838 ends stopped short (Verify Vera, 2026-12-23).
#[test]
fn a_45_degree_cone_tilted_45_degrees_leaves_nothing_behind() {
    let mut spot = tool(ToolKind::ChamferMill, 12.7, 0.0, 6.35, 40.0, 12.7);
    spot.tip_angle = Some(PI / 2.0);
    let mut dove = tool(ToolKind::DovetailMill, 12.7, 0.0, 3.0, 40.0, 6.35);
    dove.taper_angle = Some(PI / 4.0);
    dove.neck_diameter = Some(6.0);
    let mut rng = Lcg(45);
    let mut ends = 0;
    for t in [&spot, &dove] {
        let c = Cutter::from_tool(t).unwrap();
        for (axis, square) in [
            (Vec3::new(1.0, 0.0, 1.0), Vec3::new(0.0, 1.0, 0.0)),
            (Vec3::new(0.0, -1.0, 1.0), Vec3::X),
            (Vec3::new(-1.0, 0.0, -1.0), Vec3::new(0.0, 1.0, 0.0)),
            (Vec3::new(0.6, 0.8, 1.0), Vec3::new(0.8, -0.6, 0.0)),
            (Vec3::new(1.0, 0.0, 1.0 + 1e-9), Vec3::new(0.0, 1.0, 0.0)),
            (Vec3::new(1.0, 1e-7, 1.0 - 1e-7), Vec3::new(0.0, 1.0, 0.0)),
        ] {
            let axis = axis.normalized().unwrap();
            for _ in 0..12 {
                let a = Vec3::new(rng.range(-10.0, 10.0), rng.range(-10.0, 10.0), rng.range(-10.0, 10.0));
                let b = a + square * rng.range(-30.0, 30.0);
                ends += whole_move_is_exact(&c, a, b, axis, 60, &mut rng, &format!("{:?} at 45°", t.kind));
            }
        }
    }
    assert!(ends > 1_000, "{ends} ends looked at");
}

// ---- A 2D chamfer checked against the part less the chamfer asked for ----

/// A 1/4 in 90° chamfer mill.
fn chamfer_mill() -> Tool {
    let mut t = tool(ToolKind::ChamferMill, 6.35, 0.0, 10.0, 30.0, 6.35);
    t.tip_angle = Some(std::f64::consts::FRAC_PI_2);
    t
}

/// A small chamfer, made-up sizes: 0.24 mm wide, the tip 1 mm below the
/// wall leg, so the tip runs 1.24 mm under the top and the axis 1 mm off the edge.
const CHAMFER_W: f64 = 0.24;
const CHAMFER_TIP: f64 = 1.0;

/// The chamfer mill along the block's y = 0 wall (top Z20), `extra` deeper than asked.
fn chamfer_pass(extra: f64) -> Toolpath {
    let (y, z) = (-CHAMFER_TIP, 20.0 - CHAMFER_W - CHAMFER_TIP - extra);
    path(vec![rapid([-10.0, y, 30.0]), rapid([-10.0, y, z]), line([60.0, y, z]), rapid([60.0, y, 30.0])])
}

fn gouges(r: &PartReport) -> Vec<f64> {
    r.events.iter().filter(|e| e.kind == EventKind::Gouge).map(|e| e.depth).collect()
}

#[test]
fn a_chamfer_on_a_sharp_edge_is_a_gouge_only_past_the_chamfer_asked_for() {
    let opts = PartCheckOptions::default();
    let block = part_block();
    let outline = Region2 { outer: rect(0.0, 0.0, 50.0, 30.0), holes: vec![] };
    // Against the part as modelled (no chamfer on it): the cone is half the leg into both faces.
    let r = check_part(&chamfer_pass(0.0), &chamfer_mill(), Some(&block), None, &opts).unwrap();
    let g = gouges(&r);
    let leg = CHAMFER_W / 2.0; // found to within the search's resolution
    assert!(g.iter().any(|d| (leg - opts.resolution..=leg + 1e-9).contains(d)), "{g:?}");
    // Against the part less the chamfer asked for: clear.
    let asked = EdgeChamfer::new(std::slice::from_ref(&outline), &[], 20.0, CHAMFER_W, CHAMFER_W).unwrap();
    let less = Less { solid: &block, cut: &asked };
    let r = check_part(&chamfer_pass(0.0), &chamfer_mill(), Some(&less), None, &opts).unwrap();
    assert!(gouges(&r).is_empty(), "{:?}", r.events);
    // 0.1 mm deeper than asked: a gouge, about 0.1 / √2 square to the chamfer.
    let r = check_part(&chamfer_pass(0.1), &chamfer_mill(), Some(&less), None, &opts).unwrap();
    let g = gouges(&r);
    assert!(g.iter().any(|d| near(*d, 0.1 / std::f64::consts::SQRT_2, 0.01)), "{g:?}");
    // Asked for on a hole's edge only: the outside edge is still a gouge.
    let hole = Region2 { outer: Loop2::circle(Vec2::new(25.0, 15.0), 5.0), holes: vec![] };
    let elsewhere = EdgeChamfer::new(&[], std::slice::from_ref(&hole), 20.0, CHAMFER_W, CHAMFER_W).unwrap();
    let less = Less { solid: &block, cut: &elsewhere };
    let r = check_part(&chamfer_pass(0.0), &chamfer_mill(), Some(&less), None, &opts).unwrap();
    assert!(!gouges(&r).is_empty());
}

/// Verify Vera, 2026-12-23: a chamfer on one picked edge asks for that edge alone, not its whole
/// loop.
#[test]
fn a_chamfer_along_one_edge_exempts_only_that_edge() {
    let opts = PartCheckOptions::default();
    let block = part_block();
    let outline = Region2 { outer: rect(0.0, 0.0, 50.0, 30.0), holes: vec![] };
    let front = |x0: f64, x1: f64| Seg2::Line { a: Vec2::new(x0, 0.0), b: Vec2::new(x1, 0.0) };
    let along = |run: &[Seg2]| EdgeChamfer::along(&outline, run, true, 20.0, CHAMFER_W, CHAMFER_W, false, None).unwrap();
    let asked = along(&[front(0.0, 50.0)]);
    let less = Less { solid: &block, cut: &asked };
    let r = check_part(&chamfer_pass(0.0), &chamfer_mill(), Some(&less), None, &opts).unwrap();
    assert!(gouges(&r).is_empty(), "{:?}", r.events);
    let r = check_part(&chamfer_pass(0.1), &chamfer_mill(), Some(&less), None, &opts).unwrap();
    assert!(gouges(&r).iter().any(|d| near(*d, 0.1 / std::f64::consts::SQRT_2, 0.01)), "{:?}", r.events);
    // The other edges are not asked for: the back one's corner is part still, and so is the front
    // edge past a run that stops half way.
    let (w, q) = (CHAMFER_W, CHAMFER_W / 4.0);
    let at = |c: &EdgeChamfer, x: f64, y: f64| c.signed_distance(Vec3::new(x, y, 20.0 - q)).unwrap();
    assert!(near(at(&asked, 25.0, q), -q, 1e-9) && at(&asked, 25.0, 30.0 - q) > 0.0);
    let half = along(&[front(0.0, 25.0)]);
    assert!(at(&half, 24.0, q) < 0.0 && near(at(&half, 25.0 + w, q), w, 1e-9));
    let less = Less { solid: &block, cut: &half };
    let r = check_part(&chamfer_pass(0.0), &chamfer_mill(), Some(&less), None, &opts).unwrap();
    assert!(!gouges(&r).is_empty(), "the unpicked half");
    // A tool that stops there leaves its own round past the end, which is let through; the rest of
    // the edge is not.
    let half_angle = Some(std::f64::consts::FRAC_PI_4);
    let passes = vec![(CHAMFER_TIP, CHAMFER_W + CHAMFER_TIP)];
    let mill = RunTool { radius: chamfer_mill().diameter / 2.0, corner: 0.0, half_angle, flat: 0.0, passes };
    let half = EdgeChamfer::along(&outline, &[front(0.0, 25.0)], true, 20.0, w, w, false, Some(&mill)).unwrap();
    let less = Less { solid: &block, cut: &half };
    let (y, z) = (-CHAMFER_TIP, 20.0 - CHAMFER_W - CHAMFER_TIP);
    let stops = |x: f64| path(vec![rapid([-10.0, y, 30.0]), rapid([-10.0, y, z]), line([x, y, z]), rapid([x, y, 30.0])]);
    let r = check_part(&stops(25.0), &chamfer_mill(), Some(&less), None, &opts).unwrap();
    assert!(gouges(&r).is_empty(), "{:?}", r.events);
    let r = check_part(&stops(26.0), &chamfer_mill(), Some(&less), None, &opts).unwrap();
    assert!(!gouges(&r).is_empty(), "a tool that runs on past its end");
    // So is one with a flat at its tip, its axis half the flat farther off the edge: the round is let
    // through, and a tool that runs on past the end, or along the edge half the flat nearer, is not.
    let (flat, mut blunt) = (0.254, chamfer_mill());
    blunt.tip_diameter = Some(2.0 * flat);
    let passes = vec![(CHAMFER_TIP + flat, CHAMFER_W + CHAMFER_TIP)];
    let mill = RunTool { radius: blunt.diameter / 2.0, corner: 0.0, half_angle, flat, passes };
    let half = EdgeChamfer::along(&outline, &[front(0.0, 25.0)], true, 20.0, w, w, false, Some(&mill)).unwrap();
    let less = Less { solid: &block, cut: &half };
    for (off, x, red) in [(flat, 25.0, false), (flat, 26.0, true), (0.0, 25.0, true)] {
        let mut t = stops(x);
        for m in &mut t.moves {
            m.to[1] -= off;
        }
        let r = check_part(&t, &blunt, Some(&less), None, &opts).unwrap();
        assert_eq!(!gouges(&r).is_empty(), red, "{off} farther off, to X {x}: {:?}", r.events);
    }
    // Past an open corner the face runs on until it leaves the part: a side leaning 45 degrees out.
    let pts = [(0.0, 0.0), (50.0, 0.0), (70.0, 20.0), (0.0, 20.0)].map(|(x, y)| Vec2::new(x, y));
    let leaning = Region2 { outer: Loop2 { segs: (0..4).map(|i| Seg2::Line { a: pts[i], b: pts[(i + 1) % 4] }).collect() }, holes: vec![] };
    let c = EdgeChamfer::along(&leaning, &[front(0.0, 50.0)], true, 20.0, w, w, false, None).unwrap();
    assert!(at(&c, 50.0 + 1.5 * q, 2.0 * q) < 0.0 && at(&c, 50.0 + 1.1 * w, w * 1.05) > 0.0);
}

#[test]
fn a_chamfer_tip_on_a_floor_beside_the_wall_is_still_a_gouge() {
    let opts = PartCheckOptions::default();
    // A step 1.1 mm under the top, 10 mm out from the y = 0 wall: the tip (1.24 under the top)
    // goes 0.14 into its floor (found to within the search's resolution).
    let wall = Region2 { outer: rect(0.0, 0.0, 50.0, 30.0), holes: vec![] };
    let step = Region2 { outer: rect(-20.0, -10.0, 70.0, 0.0), holes: vec![] };
    let part = Union(vec![Box::new(Prism::new(&wall, 0.0, 20.0).unwrap()), Box::new(Prism::new(&step, 0.0, 18.9).unwrap())]);
    let asked = EdgeChamfer::new(std::slice::from_ref(&wall), &[], 20.0, CHAMFER_W, CHAMFER_W).unwrap();
    let less = Less { solid: &part, cut: &asked };
    let r = check_part(&chamfer_pass(0.0), &chamfer_mill(), Some(&less), None, &opts).unwrap();
    let g = gouges(&r);
    assert!(g.iter().any(|d| (0.14 - opts.resolution..=0.14 + 1e-9).contains(d)), "{g:?}");
}

#[test]
fn a_hole_edge_chamfered_from_inside_is_clear_and_the_chamfer_is_measured_exactly() {
    let opts = PartCheckOptions::default();
    let hole = Loop2::circle(Vec2::new(25.0, 15.0), 5.0);
    let plate = Prism::new(&Region2 { outer: rect(0.0, 0.0, 50.0, 30.0), holes: vec![hole.clone()] }, 0.0, 20.0).unwrap();
    let opening = Region2 { outer: hole, holes: vec![] };
    let asked = EdgeChamfer::new(&[], std::slice::from_ref(&opening), 20.0, CHAMFER_W, CHAMFER_W).unwrap();
    // Exact: on the chamfer's line 0, a point a quarter of the leg in from both faces a quarter
    // of the leg inside it, the wall below it and the top beyond it outside.
    let r = 5.0;
    let at = |into: f64, below: f64| asked.signed_distance(Vec3::new(25.0 + r + into, 15.0, 20.0 - below)).unwrap();
    assert!(near(at(CHAMFER_W / 2.0, CHAMFER_W / 2.0), 0.0, 1e-12));
    assert!(near(at(CHAMFER_W / 4.0, CHAMFER_W / 4.0), -CHAMFER_W / 4.0, 1e-12));
    assert!(at(0.0, CHAMFER_W + 0.1) > 0.0);
    assert!(at(CHAMFER_W + 0.1, 0.0) > 0.0);
    assert!(at(-1.0, 0.0) > 0.0, "the hole itself is not chamfer");
    // A round of the same size takes off less: the corner, not the chamfer's middle.
    let round = EdgeChamfer::rounded(&[], std::slice::from_ref(&opening), 20.0, CHAMFER_W).unwrap();
    let on = |into: f64, below: f64| round.signed_distance(Vec3::new(25.0 + r + into, 15.0, 20.0 - below)).unwrap();
    let k = CHAMFER_W * (1.0 - std::f64::consts::FRAC_1_SQRT_2);
    assert!(near(on(k, k), 0.0, 1e-12), "on the round's middle");
    assert!(on(k * 0.5, k * 0.5) < 0.0 && on(CHAMFER_W / 2.0, CHAMFER_W / 2.0) > 0.0);
    assert!(on(3.0 * CHAMFER_W, 3.0 * CHAMFER_W) > 0.0, "deep in the material is not the round");
    // The tool round the hole, centre CHAMFER_TIP inside the edge: clear against the plate less it.
    let (rc, z) = (r - CHAMFER_TIP, 20.0 - CHAMFER_W - CHAMFER_TIP);
    let mut moves = vec![rapid([25.0 + rc, 15.0, 30.0]), rapid([25.0 + rc, 15.0, z])];
    for k in 1..=360 {
        let a = (k as f64).to_radians();
        moves.push(line([25.0 + rc * a.cos(), 15.0 + rc * a.sin(), z]));
    }
    moves.push(rapid([25.0 + rc, 15.0, 30.0]));
    let less = Less { solid: &plate, cut: &asked };
    let report = check_part(&path(moves.clone()), &chamfer_mill(), Some(&less), None, &opts).unwrap();
    assert!(gouges(&report).is_empty(), "{:?}", report.events);
    let report = check_part(&path(moves), &chamfer_mill(), Some(&plate), None, &opts).unwrap();
    assert!(!gouges(&report).is_empty());
}

/// The sure hits ([`crate::sure_hits`]) of `ops` (each a toolpath and its tool) in a 100 × 40 × 10
/// box with its top at z 0, every move asked about, at a coarse cell.
fn sure_in_a_plate(stock: SetupStockKind, cell: f64, ops: &[(Toolpath, Tool)]) -> Vec<(String, Vec<SimEvent>)> {
    let s = setup("op1", [0.0; 3], [1.0, 0.0, 0.0], Z, stock);
    let run = SetupRun { setup: &s, operations: ops.iter().map(|(toolpath, tool)| OperationRun { toolpath, tool }).collect() };
    let asked = ops.iter().map(|(t, _)| (t.operation.clone(), (0..t.moves.len()).collect())).collect();
    crate::sure_hits(&mut Earlier::new(&[]), &run, &[], cell, 0.025, &asked, &|| false).unwrap().unwrap()
}

fn plate() -> SetupStockKind {
    SetupStockKind::Box { min: [0.0, 0.0, -10.0], max: [100.0, 40.0, 0.0], tenon: None }
}

fn named(op: &str, moves: Vec<Move>) -> Toolpath {
    Toolpath { operation: op.into(), ..path(moves) }
}

#[test]
fn a_rapid_into_a_plates_edge_less_than_the_skin_deep_is_a_sure_hit() {
    // The home PC, 2026-12-22 (SurfCAM rows 236 and 188): a cutter .03 in into the edge of an
    // uncut plate over its whole height read only "may touch", because the tool less the skin
    // cleared it. Here 1.0 mm in, at a cell of 1.5 (a skin of 1.06).
    let down = named("side", vec![rapid([-4.0, 20.0, 5.0]), rapid([-4.0, 20.0, -10.0])]);
    let s = setup("op1", [0.0; 3], [1.0, 0.0, 0.0], Z, plate());
    let tool = flat(10.0);
    let run = SetupRun { setup: &s, operations: vec![OperationRun { toolpath: &down, tool: &tool }] };
    let options = ProcessOptions { cell: Some(1.5), model: StockModel::Conservative, ..ProcessOptions::default() };
    let p = process::run(&[run], &[], &options, &|| false).unwrap();
    let seen = &p.operation("op1", "side").unwrap().report.as_ref().unwrap().events;
    assert!(seen.iter().any(|e| e.move_index == 1 && e.within_erosion), "{seen:?}");
    let sure = sure_in_a_plate(plate(), 1.5, &[(down, tool)]);
    assert_eq!(sure.len(), 1, "{sure:?}");
    let e = &sure[0].1[0];
    // Through the plate's whole height, less what the tool is drawn in by at its tip.
    assert!(e.move_index == 1 && matches!(e.kind, EventKind::RapidIntoStock { part: ToolPart::Flutes }) && near(e.depth, 9.975, 1e-6), "{e:?}");
}

#[test]
fn a_lift_up_past_stock_beside_the_neck_says_how_far_in_it_is_not_only_how_tall() {
    // A slot 8 wide right through the plate, then a 10 cutter on a 7 neck along its bottom: over
    // the 3 long flutes the slot's walls still stand, 1 in from their side and 5 tall.
    let mut necked = tool(ToolKind::FlatEndMill, 10.0, 0.0, 3.0, 40.0, 7.0);
    necked.shoulder_length = 40.0;
    necked.neck_diameter = Some(7.0);
    let open = named("open", vec![rapid([-20.0, 20.0, 5.0]), rapid([-20.0, 20.0, -10.0]), line([120.0, 20.0, -10.0]), rapid([120.0, 20.0, 5.0])]);
    let lift =
        |depth: f64| named("lift", vec![rapid([-20.0, 20.0, 5.0]), rapid([-20.0, 20.0, depth]), line([50.0, 20.0, depth]), rapid([50.0, 20.0, 5.0])]);
    let up = |ops: &[(Toolpath, Tool)]| {
        let s = setup("op1", [0.0; 3], [1.0, 0.0, 0.0], Z, plate());
        let run = SetupRun { setup: &s, operations: ops.iter().map(|(toolpath, tool)| OperationRun { toolpath, tool }).collect() };
        let options = ProcessOptions { cell: Some(0.2), model: StockModel::Centre, ..ProcessOptions::default() };
        let p = process::run(&[run], &[], &options, &|| false).unwrap();
        let events = p.operation("op1", "lift").unwrap().report.as_ref().unwrap().events.clone();
        let sure = sure_in_a_plate(plate(), 0.2, ops).into_iter().filter(|(op, _)| op == "lift").flat_map(|(_, e)| e).collect::<Vec<_>>();
        [events, sure].map(|e| e.into_iter().filter(|e| e.kind == EventKind::RapidIntoStock { part: ToolPart::Flutes }).collect::<Vec<_>>())
    };
    let [seen, sure] = up(&[(open, tool(ToolKind::FlatEndMill, 8.0, 0.0, 30.0, 40.0, 8.0)), (lift(-8.0), necked.clone())]);
    let ([seen], [sure]) = (&seen[..], &sure[..]) else { panic!("{seen:?} {sure:?}") };
    assert!(seen.move_index == 3 && near(seen.depth, 5.0, 0.1) && near(sure.depth, 5.0, 0.1), "{seen:?} {sure:?}");
    assert!(seen.aside.is_some_and(|a| near(a.by, 1.0, 0.2) && !a.at_least), "{seen:?}");
    // What is sure is never more than there is.
    assert!(sure.aside.is_some_and(|a| a.by > 0.8 && a.by <= 1.0 + 1e-9 && a.at_least), "{sure:?}");
    // Up into solid stock there is no side to be in from.
    let [seen, sure] = up(&[(lift(-8.0), necked)]);
    let ([seen], [sure]) = (&seen[..], &sure[..]) else { panic!("{seen:?} {sure:?}") };
    assert!(seen.aside.is_none() && sure.aside.is_none() && near(seen.depth, 5.0, 0.1), "{seen:?} {sure:?}");
}

#[test]
fn a_shank_rubbing_a_wall_on_a_feed_move_says_how_far_in_it_is_not_only_how_tall() {
    // A 10 shank over 8 flutes 5 long, along the plate's side with its flutes 3 off the wall's
    // face at the start and 0.4 into it at the end: the shank is 1.4 into it, 5 tall.
    let mut wide = tool(ToolKind::FlatEndMill, 8.0, 0.0, 5.0, 40.0, 10.0);
    wide.shoulder_length = 5.0;
    let along =
        |to: f64| named("along", vec![rapid([50.0, -20.0, 5.0]), rapid([50.0, -20.0, -10.0]), line([10.0, -7.0, -10.0]), line([90.0, to, -10.0])]);
    let up = |to: f64| {
        let ops = [(along(to), wide.clone())];
        let s = setup("op1", [0.0; 3], [1.0, 0.0, 0.0], Z, plate());
        let run = SetupRun { setup: &s, operations: ops.iter().map(|(toolpath, tool)| OperationRun { toolpath, tool }).collect() };
        let options = ProcessOptions { cell: Some(0.2), model: StockModel::Centre, ..ProcessOptions::default() };
        let p = process::run(&[run], &[], &options, &|| false).unwrap();
        let events = p.operation("op1", "along").unwrap().report.as_ref().unwrap().events.clone();
        let sure = sure_in_a_plate(plate(), 0.2, &ops).into_iter().flat_map(|(_, e)| e).collect::<Vec<_>>();
        [events, sure].map(|e| e.into_iter().filter(|e| e.kind == EventKind::StockCollision { part: ToolPart::Shank }).collect::<Vec<_>>())
    };
    let [seen, sure] = up(-3.6);
    let ([seen], [sure]) = (&seen[..], &sure[..]) else { panic!("{seen:?} {sure:?}") };
    assert!(near(seen.depth, 5.0, 0.1) && near(sure.depth, 5.0, 0.1), "{seen:?} {sure:?}");
    assert!(seen.aside.is_some_and(|a| near(a.by, 1.4, 0.2) && !a.at_least), "{seen:?}");
    assert!(sure.aside.is_some_and(|a| a.by > 1.15 && a.by <= 1.4 + 1e-9 && a.at_least), "{sure:?}");
    // Its center in the plate: there is no side to be in from.
    let [seen, sure] = up(3.0);
    let ([seen], [sure]) = (&seen[..], &sure[..]) else { panic!("{seen:?} {sure:?}") };
    assert!(seen.aside.is_none() && sure.aside.is_none() && near(seen.depth, 5.0, 0.1), "{seen:?} {sure:?}");
}

#[test]
fn flutes_on_a_rapid_along_a_wall_say_how_far_in_they_are_not_only_how_tall_it_is() {
    // A rapid along the plate's side, 10 down it and 0.6 into it, with a flat, a bull nose and a ball.
    let kinds = [(ToolKind::FlatEndMill, 0.0), (ToolKind::BullNoseEndMill, 1.0), (ToolKind::BallEndMill, 5.0)];
    for (kind, corner) in kinds {
        let mill = tool(kind, 10.0, corner, 30.0, 40.0, 10.0);
        let along = |y: f64, z: f64| {
            let ops = [(named("along", vec![rapid([-20.0, y, 20.0]), rapid([-20.0, y, z]), rapid([120.0, y, z])]), mill.clone())];
            let s = setup("op1", [0.0; 3], [1.0, 0.0, 0.0], Z, plate());
            let run = SetupRun { setup: &s, operations: ops.iter().map(|(toolpath, tool)| OperationRun { toolpath, tool }).collect() };
            let options = ProcessOptions { cell: Some(0.2), model: StockModel::Centre, ..ProcessOptions::default() };
            let p = process::run(&[run], &[], &options, &|| false).unwrap();
            let seen = p.operation("op1", "along").unwrap().report.as_ref().unwrap().events.clone();
            let sure = sure_in_a_plate(plate(), 0.2, &ops).into_iter().flat_map(|(_, e)| e).collect::<Vec<_>>();
            [seen, sure].map(|e| e.into_iter().filter(|e| e.kind == EventKind::RapidIntoStock { part: ToolPart::Flutes }).collect::<Vec<_>>())
        };
        let [seen, sure] = along(-4.4, -10.0);
        let ([seen], [sure]) = (&seen[..], &sure[..]) else { panic!("{kind:?}: {seen:?} {sure:?}") };
        assert!(seen.depth > 5.0 && sure.depth > 5.0, "{kind:?}: {seen:?} {sure:?}");
        assert!(seen.aside.is_some_and(|a| near(a.by, 0.6, 0.2) && !a.at_least), "{kind:?}: {seen:?}");
        assert!(sure.aside.is_some_and(|a| a.by > 0.3 && a.by <= 0.6 + 1e-9 && a.at_least), "{kind:?}: {sure:?}");
        // Across the top of it, 0.5 in: that deep, and in from no side.
        let [seen, sure] = along(20.0, -0.5);
        let ([seen], [sure]) = (&seen[..], &sure[..]) else { panic!("{kind:?}: {seen:?} {sure:?}") };
        assert!(seen.aside.is_none() && sure.aside.is_none() && near(seen.depth, 0.5, 0.02), "{kind:?}: {seen:?} {sure:?}");
    }
}

#[test]
fn a_point_that_rapids_into_the_top_of_stock_is_in_by_its_depth_and_from_no_side() {
    // An engraver, a spot drill or a chamfer mill has its own middle in the stock there, however
    // narrow it is so near its point: "in from the side" was a quarter of how deep it stood.
    // Straight up, and leaning 20 degrees along the plate.
    let (sin, cos) = 20.0_f64.to_radians().sin_cos();
    for lean in [Z, [sin, 0.0, cos]] {
        let flutes = |point: f64, at: [f64; 3], moves: Vec<Move>| {
            let mut t = tool(ToolKind::SpotDrill, 10.0, 0.0, 30.0, 40.0, 10.0);
            t.tip_angle = Some(point.to_radians());
            let plane = Some((at, [lean[2], 0.0, -lean[0]], lean));
            let ops = [(Toolpath { work_plane: plane, ..named("a", moves) }, t)];
            let s = setup("op1", [0.0; 3], [1.0, 0.0, 0.0], Z, plate());
            let run = SetupRun { setup: &s, operations: ops.iter().map(|(toolpath, tool)| OperationRun { toolpath, tool }).collect() };
            let options = ProcessOptions { cell: Some(0.2), model: StockModel::Centre, ..ProcessOptions::default() };
            let p = process::run(&[run], &[], &options, &|| false).unwrap();
            let seen = p.operation("op1", "a").unwrap().report.as_ref().unwrap().events.clone();
            let sure = sure_in_a_plate(plate(), 0.2, &ops).into_iter().flat_map(|(_, e)| e).collect::<Vec<_>>();
            [seen, sure].map(|e| e.into_iter().filter(|e| e.kind == EventKind::RapidIntoStock { part: ToolPart::Flutes }).collect::<Vec<_>>())
        };
        // `d` along the plate and `z` over its top, as the leaning plane has it.
        let x = |d: f64, z: f64| [d * lean[2] - z * lean[0], 0.0, d * lean[0] + z * lean[2]];
        for (point, deep) in [(30.0, 2.0), (30.0, 7.0), (60.0, 2.0), (60.0, 7.0), (90.0, 2.0)] {
            let down = vec![rapid([0.0, 0.0, 20.0]), rapid(x(0.0, -deep))];
            let across = vec![rapid(x(-60.0, 20.0)), rapid(x(-60.0, -deep)), rapid(x(20.0, -deep))];
            for (what, moves) in [("down", down), ("across", across)] {
                let [seen, sure] = flutes(point, [40.03, 20.03, 0.0], moves);
                for hits in [&seen, &sure] {
                    assert!(!hits.is_empty(), "{point} {what} {lean:?}");
                    let right = |e: &SimEvent| e.aside.is_none() && e.depth > 0.6 * deep && e.depth < deep + 0.6;
                    assert!(hits.iter().all(right), "{point} {what} {lean:?}: {hits:?}");
                }
            }
        }
        // Along the plate's side its middle stays out of the stock: .6 in from there.
        let along = vec![rapid(x(-70.0, 30.0)), rapid(x(-70.0, -8.0)), rapid(x(0.0, -8.0))];
        let [seen, sure] = flutes(90.0, [40.0, -4.4, 0.0], along);
        assert!(!seen.is_empty() && seen.iter().all(|e| e.aside.is_some_and(|a| near(a.by, 0.6, 0.2))), "{lean:?}: {seen:?}");
        assert!(!sure.is_empty() && sure.iter().all(|e| e.aside.is_some_and(|a| a.by > 0.2 && a.by <= 0.6 + 1e-9)), "{lean:?}: {sure:?}");
    }
}

#[test]
fn a_holder_set_down_on_a_wide_wall_is_in_by_the_height_and_says_no_side() {
    // A holder 40 across over a 10 tool 30 long, beside the plate: its rim reaches 12 over the
    // plate's top and is set down 0.3 into it.
    let mut t = flat(10.0);
    t.holder = Some(Holder {
        description: "h".into(),
        product_id: None,
        segments: vec![HolderSegment { height: 30.0, lower_diameter: 40.0, upper_diameter: 40.0 }],
    });
    let ops = [(named("down", vec![rapid([50.0, -8.0, 20.0]), line([50.0, -8.0, -30.3])]), t)];
    let s = setup("op1", [0.0; 3], [1.0, 0.0, 0.0], Z, plate());
    let run = SetupRun { setup: &s, operations: ops.iter().map(|(toolpath, tool)| OperationRun { toolpath, tool }).collect() };
    let options = ProcessOptions { cell: Some(0.2), model: StockModel::Centre, ..ProcessOptions::default() };
    let p = process::run(&[run], &[], &options, &|| false).unwrap();
    let seen = p.operation("op1", "down").unwrap().report.as_ref().unwrap().events.clone();
    let sure = sure_in_a_plate(plate(), 0.2, &ops).into_iter().flat_map(|(_, e)| e).collect::<Vec<_>>();
    for events in [seen, sure] {
        let holder: Vec<_> = events.iter().filter(|e| e.kind == EventKind::StockCollision { part: ToolPart::Holder }).collect();
        assert!(matches!(holder[..], [e] if e.aside.is_none() && near(e.depth, 0.3, 0.03)), "{events:?}");
    }
}

#[test]
fn a_tool_back_in_its_own_cut_or_just_touching_is_no_sure_hit() {
    let tool = flat(10.0);
    for cell in [0.3, 0.7, 1.5] {
        // Along the plate's side exactly on its face, down to its top exactly, a slot 5 deep and
        // a rapid back along its floor and walls, and 0.02 mm past them (within the drawings'
        // own tolerances).
        let clear = named(
            "slot",
            vec![
                rapid([-5.0, 20.0, 5.0]),
                rapid([-5.0, 20.0, -10.0]),
                rapid([-5.0, 20.0, 5.0]),
                rapid([50.0, 20.0, 0.0]),
                rapid([-10.0, 20.0, 0.0]),
                rapid([-10.0, 20.0, -5.0]),
                line([60.0, 20.0, -5.0]),
                rapid([-10.0, 20.0, -5.0]),
                rapid([60.0, 20.0, -5.0]),
                rapid([60.0, 20.02, -5.0]),
                rapid([60.0, 20.0, -5.02]),
            ],
        );
        let sure = sure_in_a_plate(plate(), cell, &[(clear, tool.clone())]);
        assert!(sure.is_empty(), "cell {cell}: {sure:?}");
    }
}

#[test]
fn a_hit_in_a_faced_plate_is_sure_and_one_in_stock_an_operation_took_is_not() {
    let tool = flat(10.0);
    // The whole top faced 1 deep: every column has now been cut.
    let mut moves = vec![rapid([-10.0, 0.0, 5.0]), rapid([-10.0, 0.0, -1.0])];
    for k in 0..=8 {
        let y = 5.0 * f64::from(k);
        moves.push(line([if k % 2 == 0 { 110.0 } else { -10.0 }, y, -1.0]));
        moves.push(line([if k % 2 == 0 { 110.0 } else { -10.0 }, (y + 5.0).min(40.0), -1.0]));
    }
    moves.push(rapid([50.0, 20.0, 5.0]));
    let face = named("face", moves);
    // 0.8 deeper than the face, and back on the face.
    let dip = named("dip", vec![rapid([50.0, 20.0, 5.0]), rapid([50.0, 20.0, -1.8]), rapid([50.0, 20.0, 5.0]), rapid([30.0, 20.0, -1.0])]);
    let sure = sure_in_a_plate(plate(), 1.5, &[(face, tool.clone()), (dip, tool)]);
    assert!(sure.len() == 1 && sure[0].0 == "dip", "{sure:?}");
    // The dip and the way back up out of it, never the pass on the faced top.
    let moves: Vec<usize> = sure[0].1.iter().map(|e| e.move_index).collect();
    assert_eq!(moves, vec![1, 2], "{sure:?}");
    assert!(near(sure[0].1[0].depth, 0.775, 1e-6), "{sure:?}");
}

/// A slot along Y in the plate at X `x` with a 10 flat, then back along it `rub` into its wall.
fn slot_and_back(x: f64, rub: f64) -> Toolpath {
    named(
        "slot",
        vec![
            rapid([x, -10.0, 5.0]),
            rapid([x, -10.0, -5.0]),
            line([x, 50.0, -5.0]),
            rapid([x, 50.0, 5.0]),
            rapid([x + rub, 50.0, 5.0]),
            rapid([x + rub, 50.0, -5.0]),
            rapid([x + rub, -10.0, -5.0]),
        ],
    )
}

/// As [`sure_in_a_plate`], with [`crate::sure_hits_closer`].
fn closer_in(stock: SetupStockKind, cell: f64, ops: &[(Toolpath, Tool)]) -> Vec<(String, Vec<SimEvent>)> {
    let s = setup("op1", [0.0; 3], [1.0, 0.0, 0.0], Z, stock);
    let run = SetupRun { setup: &s, operations: ops.iter().map(|(toolpath, tool)| OperationRun { toolpath, tool }).collect() };
    let asked = ops.iter().map(|(t, _)| (t.operation.clone(), (0..t.moves.len()).collect())).collect();
    crate::sure_hits_closer(&mut Earlier::new(&[]), &run, &[], cell, 0.025, &asked, &|| false).unwrap().unwrap()
}

#[test]
fn a_rub_between_two_rows_of_cells_is_sure_looked_at_closer() {
    // Verify Vera (2026-12-24): a real .030 in rub must be red whatever the check's cells are.
    let tool = flat(10.0);
    let round = || SetupStockKind::Cylinder { center: [50.0, 20.0, 0.0], radius: 45.0, z_min: -10.0, z_max: 0.0 };
    let (mut missed, tries) = (0, 12);
    for k in 0..tries {
        let x = 40.0 + 0.17 * f64::from(k);
        for stock in [plate(), round()] {
            let ops = [(slot_and_back(x, 0.762), tool.clone())];
            missed += usize::from(sure_in_a_plate(stock.clone(), 2.0, &ops).is_empty());
            let seen = closer_in(stock.clone(), 2.0, &ops);
            let e = seen.first().and_then(|(_, events)| events.iter().find(|e| e.move_index == 6)).unwrap_or_else(|| panic!("slot at {x}: {seen:?}"));
            assert!(matches!(e.kind, EventKind::RapidIntoStock { part: ToolPart::Flutes }) && near(e.depth, 4.975, 1e-6), "{e:?}");
            // Without the rub, or .02 mm of one, nothing is.
            for rub in [0.0, 0.02] {
                let clear = closer_in(stock.clone(), 2.0, &[(slot_and_back(x, rub), tool.clone())]);
                // The way down at the start is in the round stock.
                assert!(clear.iter().all(|(_, events)| events.iter().all(|e| e.move_index == 1)), "slot at {x}, {rub}: {clear:?}");
            }
        }
    }
    assert!(missed > 0, "the wide cells never missed it: this shows nothing");
}

#[test]
fn a_closer_look_keeps_to_where_the_moves_pass() {
    // A plate 40 in square with small moves at two far corners: still the finest cells, and what
    // the first operation took in one of them is known to the second.
    let big = SetupStockKind::Box { min: [0.0, 0.0, -10.0], max: [1016.0, 1016.0, 0.0], tenon: None };
    let tool = flat(10.0);
    let into = |x: f64, y: f64, z: f64, kind: fn([f64; 3]) -> Move| vec![rapid([x, y, 5.0]), kind([x, y, z]), rapid([x, y, 5.0])];
    let cut = named("cut", into(20.0, 20.0, -5.0, line));
    let mut moves = into(20.0, 20.0, -5.0, rapid);
    moves.extend(into(1000.0, 1000.0, -5.0, rapid));
    let again = named("again", moves);
    let found = closer_in(big.clone(), 2.0, &[(cut, tool.clone()), (again, tool.clone())]);
    assert!(found.len() == 1 && found[0].0 == "again", "{found:?}");
    let hit: Vec<usize> = found[0].1.iter().map(|e| e.move_index).collect();
    assert_eq!(hit, vec![4, 5], "{found:?}");
    // Every corner of the plate at once is too much for the finest cells, and still looked at.
    let around = named("around", vec![rapid([5.0, 5.0, -1.0]), rapid([1011.0, 1011.0, -1.0]), rapid([5.0, 1011.0, -1.0])]);
    assert!(!closer_in(big, 2.0, &[(around, tool)]).is_empty());
    // A cell already as small is not looked at again.
    assert!(closer_in(plate(), 0.18, &[(slot_and_back(40.0, 0.762), flat(10.0))]).is_empty());
}

#[test]
fn nothing_is_sure_past_an_operation_that_turns_or_on_another_setups_stock() {
    let tool = flat(10.0);
    let into = || named("into", vec![rapid([50.0, 20.0, 5.0]), rapid([50.0, 20.0, -4.0])]);
    assert_eq!(sure_in_a_plate(plate(), 1.0, &[(into(), tool.clone())]).len(), 1);
    // The tool turns while it cuts first: what that leaves is sampled.
    let mut turn = named("turn", vec![rapid([0.0, 0.0, 20.0]), line([0.0, 0.0, -2.0])]);
    turn.moves[1].axis = [0.0, 0.6, 0.8];
    assert!(sure_in_a_plate(plate(), 1.0, &[(turn, tool.clone()), (into(), tool.clone())]).is_empty());
    let from = SetupStockKind::FromSetup { setup: "op0".into(), cuts: Vec::new(), tenon: None };
    assert!(sure_in_a_plate(from, 1.0, &[(into(), tool)]).is_empty());
}

/// The sure hits of a setup on the plate turned over, `after`, whose stock is what `before` left
/// of the plate less `cuts`: by the closer look too.
fn sure_turned_over(before: &[(Toolpath, Tool)], cuts: Vec<solidcraft_cam_model::SawCut>, after: &(Toolpath, Tool)) -> usize {
    let second =
        setup("op2", [0.0, 40.0, -10.0], [1.0, 0.0, 0.0], [0.0, 0.0, -1.0], SetupStockKind::FromSetup { setup: "op1".into(), cuts, tenon: None });
    sure_after(before, &second, after, None).0
}

/// How many operations of `second` (made from the plate as `before` left it) have a sure hit, by
/// the first look and by the closer one, and the work each took; with `work` to spend.
fn sure_after(before: &[(Toolpath, Tool)], second: &Setup, after: &(Toolpath, Tool), work: Option<f64>) -> (usize, usize, [f64; 2]) {
    let first = setup("op1", [0.0; 3], [1.0, 0.0, 0.0], Z, plate());
    let before = [SetupRun { setup: &first, operations: before.iter().map(|(toolpath, tool)| OperationRun { toolpath, tool }).collect() }];
    let run = SetupRun { setup: second, operations: vec![OperationRun { toolpath: &after.0, tool: &after.1 }] };
    let asked = std::iter::once((after.0.operation.clone(), (0..after.0.moves.len()).collect())).collect();
    let all = work.unwrap_or(1e9);
    let mut earlier = Earlier::within(&before, all);
    let seen = crate::sure_hits(&mut earlier, &run, &[], 2.0, 0.025, &asked, &|| false).unwrap().unwrap();
    let one = all - earlier.left();
    let closer = crate::sure_hits_closer(&mut earlier, &run, &[], 2.0, 0.025, &asked, &|| false).unwrap().unwrap();
    let two = all - one - earlier.left();
    if work.is_none() {
        assert_eq!(seen.len(), closer.len(), "{seen:?} {closer:?}");
        // Without the setup it comes from nothing is known.
        assert!(crate::sure_hits(&mut Earlier::new(&[]), &run, &[], 2.0, 0.025, &asked, &|| false).unwrap().unwrap().is_empty());
    }
    (seen.len(), closer.len(), [one, two])
}

#[test]
fn what_a_flat_setup_left_is_known_to_one_that_holds_it_tilted() {
    // Verify Vera (2026-12-24). The second setup's tool leans 30 degrees toward -Y.
    let (s, c) = (0.5, 0.75_f64.sqrt());
    let second =
        setup("op2", [0.0; 3], [1.0, 0.0, 0.0], [0.0, -s, c], SetupStockKind::FromSetup { setup: "op1".into(), cuts: Vec::new(), tenon: None });
    // A point of the plate as that setup reads it, `up` along its tool.
    let at = |x: f64, y: f64, z: f64, up: f64| rapid([x, c * y + s * z, c * z - s * y + up]);
    let into = |x: f64| (named("into", vec![at(x, 20.0, -6.0, 60.0), at(x, 20.0, -6.0, 0.0)]), flat(6.0));
    let through =
        named("through", vec![rapid([50.0, -40.0, 50.0]), rapid([50.0, -40.0, -12.0]), line([50.0, 80.0, -12.0]), rapid([50.0, 80.0, 50.0])]);
    let slot = [(through, flat(10.0))];
    let sure = |x: f64| sure_after(&slot, &second, &into(x), None).0;
    assert_eq!([sure(20.0), sure(50.0), sure(54.2)], [1, 0, 1], "never cut, down the slot, 2.2 mm into its side");
}

#[test]
fn the_work_of_the_setups_before_is_counted_over_the_whole_second_look() {
    // Verify Vera (2026-12-24): it was counted afresh for every window.
    let second = setup(
        "op2",
        [0.0, 40.0, -10.0],
        [1.0, 0.0, 0.0],
        [0.0, 0.0, -1.0],
        SetupStockKind::FromSetup { setup: "op1".into(), cuts: Vec::new(), tenon: None },
    );
    let through =
        named("through", vec![rapid([50.0, -40.0, 50.0]), rapid([50.0, -40.0, -12.0]), line([50.0, 80.0, -12.0]), rapid([50.0, 80.0, 50.0])]);
    let slot = [(through, flat(10.0))];
    // Beside the slot, so the closer look's window meets it.
    let after = (named("into", vec![rapid([57.5, 20.0, 5.0]), rapid([57.5, 20.0, -8.0])]), flat(6.0));
    let look = |work: f64| sure_after(&slot, &second, &after, Some(work));
    let (seen, closer, [one, two]) = look(1e9);
    assert!(seen == 1 && closer == 1 && one > 0.0 && two > 0.0, "{seen} {closer} {one} {two}");
    let found = |work: f64| {
        let (seen, closer, _) = look(work);
        (seen, closer)
    };
    assert_eq!(found(one + two), (1, 1));
    assert_eq!(found(one + two - 1.0), (1, 0), "the first look's work counts for the closer one");
    assert_eq!(found(one - 1.0), (0, 0), "nothing more once it is spent");
}

#[test]
fn what_the_setup_before_left_for_certain_is_sure_and_all_it_may_have_taken_is_not() {
    // Verify Vera (2026-12-24): stock from the setup before had no second look.
    let thin = flat(6.0);
    // From below, 8 mm in, at `x` along the middle.
    let into = |x: f64| (named("into", vec![rapid([x, 20.0, 5.0]), rapid([x, 20.0, -8.0])]), thin.clone());
    let through = |x: f64, z: f64| named("through", vec![rapid([x, -40.0, 50.0]), rapid([x, -40.0, z]), line([x, 80.0, z]), rapid([x, 80.0, 50.0])]);
    let slot = [(through(50.0, -12.0), flat(10.0))];
    assert_eq!(sure_turned_over(&slot, vec![], &into(20.0)), 1, "into what was never cut");
    assert_eq!(sure_turned_over(&slot, vec![], &into(50.0)), 0, "down the slot");
    assert_eq!(sure_turned_over(&slot, vec![], &into(57.5)), 1, "half a mm into its side");
    // A rapid of that setup through the stock may have taken it.
    let mut fast = through(20.0, -12.0);
    for m in &mut fast.moves {
        m.kind = MoveKind::Rapid;
    }
    assert_eq!(sure_turned_over(&[(fast, flat(10.0))], vec![], &into(20.0)), 0, "where a rapid passed");
    // So may the holder: 30 mm across, 20 above the tip, low enough to pass the whole plate.
    let mut held = flat(10.0);
    let low = held.overall_length + 12.0;
    held.holder = Some(solidcraft_cam_model::Holder {
        description: "h".into(),
        product_id: None,
        segments: vec![solidcraft_cam_model::HolderSegment { height: 40.0, lower_diameter: 30.0, upper_diameter: 30.0 }],
    });
    assert_eq!(sure_turned_over(&[(through(50.0, -low), held)], vec![], &into(60.0)), 0, "where the holder passed");
    assert_eq!(sure_turned_over(&[(through(50.0, -low), flat(10.0))], vec![], &into(60.0)), 1, "and not without it");
    // Sawn off at x 70, blade and all.
    let saw = || vec![solidcraft_cam_model::SawCut { point: [70.0, 0.0, 0.0], normal: [1.0, 0.0, 0.0], note: String::new() }];
    assert_eq!(sure_turned_over(&slot, saw(), &into(80.0)), 0, "the offcut");
    assert_eq!(sure_turned_over(&slot, saw(), &into(71.0)), 0, "the blade's own side");
    assert_eq!(sure_turned_over(&slot, saw(), &into(20.0)), 1);
    // A toolpath that turns the tool, or with a move that can't be followed, ends it.
    let mut turn = through(50.0, -12.0);
    turn.moves[2].axis = [0.0, 0.6, 0.8];
    assert_eq!(sure_turned_over(&[(turn, flat(10.0))], vec![], &into(20.0)), 0);
}

/// Tilted work planes on the plate, each with a slot along X its tool can cut: leaning 30° each
/// way, in at the front side, and from below.
fn tilted_planes() -> [(&'static str, ([f64; 3], [f64; 3], [f64; 3])); 4] {
    let (s, c) = (PI / 6.0).sin_cos();
    [
        ("30 forward", ([50.0, 20.0, 0.0], [1.0, 0.0, 0.0], [0.0, -s, c])),
        ("30 back", ([50.0, 20.0, 0.0], [1.0, 0.0, 0.0], [0.0, s, c])),
        ("side", ([50.0, 0.0, -5.0], [1.0, 0.0, 0.0], [0.0, -1.0, 0.0])),
        ("below", ([50.0, 20.0, -10.0], [1.0, 0.0, 0.0], [0.0, 0.0, -1.0])),
    ]
}

#[test]
fn a_tilted_toolpaths_rub_is_sure_and_its_own_cut_is_not() {
    // Verify Vera (2026-12-24): the closer look stopped at the first tilted toolpath.
    let tool = flat(6.0);
    for (what, plane) in tilted_planes() {
        let back = |rub: f64| {
            let mut t = named(
                "slot",
                vec![
                    rapid([-70.0, 0.0, 30.0]),
                    rapid([-70.0, 0.0, -4.0]),
                    line([70.0, 0.0, -4.0]),
                    rapid([70.0, 0.0, 30.0]),
                    rapid([70.0, rub, 30.0]),
                    rapid([70.0, rub, -4.0]),
                    rapid([-70.0, rub, -4.0]),
                ],
            );
            t.work_plane = Some(plane);
            t
        };
        for cell in [1.0, 2.0] {
            let seen = closer_in(plate(), cell, &[(back(0.762), tool.clone())]);
            assert!(seen.iter().any(|(_, events)| events.iter().any(|e| e.move_index == 6)), "{what}: {seen:?}");
            for rub in [0.0, 0.02] {
                for look in [closer_in, sure_in_a_plate] {
                    let clear = look(plate(), cell, &[(back(rub), tool.clone())]);
                    assert!(clear.is_empty(), "{what}, {rub}: {clear:?}");
                }
            }
        }
    }
}

#[test]
fn what_a_tilted_toolpath_cut_is_known_to_the_one_after_it() {
    let (tool, thin) = (flat(6.0), flat(3.0));
    for (what, plane) in tilted_planes() {
        let mut slot = named("slot", vec![rapid([-70.0, 0.0, 30.0]), rapid([-70.0, 0.0, -4.0]), line([70.0, 0.0, -4.0])]);
        slot.work_plane = Some(plane);
        // A thinner tool back down the middle of the slot, and one beside it.
        let after = |y: f64| {
            let mut t = named("after", vec![rapid([-70.0, y, 30.0]), rapid([-70.0, y, -3.9]), rapid([70.0, y, -3.9])]);
            t.work_plane = Some(plane);
            t
        };
        let ops = |y: f64| [(slot.clone(), tool.clone()), (after(y), thin.clone())];
        for look in [closer_in, sure_in_a_plate] {
            assert!(look(plate(), 1.0, &ops(0.0)).is_empty(), "{what}");
            let hit = look(plate(), 1.0, &ops(3.0));
            assert!(hit.len() == 1 && hit[0].0 == "after", "{what}: {hit:?}");
        }
    }
}

#[test]
fn a_drills_point_counts_in_how_deep_it_goes() {
    // The home PC, 2026-12-22 (SurfCAM row 196): a drill rapid .2559 below the plate's top read
    // .1495 deep, short by the length of its point: the point and the body were measured apart
    // and only the longer one was said.
    let drill = tool(ToolKind::Drill, 6.75, 0.0, 40.0, 60.0, 6.75);
    let d = named("drill", vec![rapid([50.4, 20.4, 5.0]), rapid([50.4, 20.4, -6.5])]);
    let s = setup("op1", [0.0; 3], [1.0, 0.0, 0.0], Z, plate());
    let run = SetupRun { setup: &s, operations: vec![OperationRun { toolpath: &d, tool: &drill }] };
    let options = ProcessOptions { cell: Some(1.0), model: StockModel::Conservative, ..ProcessOptions::default() };
    let p = process::run(&[run], &[], &options, &|| false).unwrap();
    let deep = p.operation("op1", "drill").unwrap().report.as_ref().unwrap().events[0].depth;
    // Within what the point rises over half a cell's diagonal (118 degrees: 0.6 per mm).
    assert!(deep <= 6.5 + 1e-9 && deep > 6.5 - 0.71 * 0.61, "{deep}");
}

#[test]
fn a_faced_top_is_no_cut_skin_ten_millimetres_down() {
    // Verify Vera (2026-12-23): facing lowers every column, so a rapid down into stock below it
    // read as brushing a cut's skin and was only a plain note.
    let first = DexelStock::from_stock(&SetupStockKind::Box { min: [0.0; 3], max: [100.0, 40.0, 20.0], tenon: None }, 1.0).unwrap();
    let erode = crate::sim::Erosion { across: 0.7072, all_round: 0.0 };
    let mut moves = vec![rapid([-10.0, 0.0, 25.0]), rapid([-10.0, 0.0, 19.0])];
    for k in 0..=5 {
        let (y, far) = (8.0 * f64::from(k), if k % 2 == 0 { 110.0 } else { -10.0 });
        moves.push(line([-far + 100.0, y, 19.0]));
        moves.push(line([far, y, 19.0]));
    }
    moves.push(rapid([-4.4, 20.0, 25.0]));
    // 0.6 mm into the plate's side, 10 mm down from the faced top: within the erosion.
    let down = moves.len();
    moves.push(rapid([-4.4, 20.0, 9.0]));
    moves.push(rapid([-4.4, 20.0, 25.0]));
    // Back down onto the faced top is no hit but the skin at most.
    moves.push(rapid([50.0, 20.0, 19.0]));
    let mut stock = first.clone();
    let r = crate::sim::simulate_eroded_from(
        &path(moves),
        &flat(10.0),
        &mut stock,
        &SimOptions::default(),
        erode,
        Some(crate::stock::First { stock: &first, padded: 0.0, certain: None, shaped: false }),
        &|| false,
    )
    .unwrap();
    let hit = r.events.iter().find(|e| e.move_index == down).unwrap_or_else(|| panic!("{:?}", r.events));
    assert!(hit.within_erosion && !hit.in_cut_skin, "{hit:?}");
    assert!(r.events.iter().filter(|e| e.move_index == down + 2).all(|e| e.in_cut_skin), "{:?}", r.events);
}

#[test]
fn a_thousand_brushes_of_the_skin_never_crowd_out_a_rapid_into_solid_stock() {
    use solidcraft_cam_par::with_threads;
    // A slot, 1200 rapids back and forth along its floor (each in the skin the cut left), then a
    // rapid 6 mm into solid stock beside it.
    let first = DexelStock::from_stock(&SetupStockKind::Box { min: [0.0; 3], max: [100.0, 40.0, 20.0], tenon: None }, 1.0).unwrap();
    let mut moves = vec![rapid([-10.0, 10.0, 30.0]), rapid([-10.0, 10.0, 15.0]), line([60.0, 10.0, 15.0])];
    moves.extend((0..1200).map(|k| rapid([if k % 2 == 0 { 58.0 } else { 60.0 }, 10.0, 15.0])));
    moves.push(rapid([60.0, 10.0, 30.0]));
    moves.push(rapid([50.0, 30.0, 30.0]));
    let last = moves.len();
    moves.push(rapid([50.0, 30.0, 14.0]));
    let t = path(moves);
    let run = |cores: usize| {
        let mut stock = first.clone();
        let erode = crate::sim::Erosion::round(0.7072);
        with_threads(cores, || {
            crate::sim::simulate_eroded_from(
                &t,
                &flat(10.0),
                &mut stock,
                &SimOptions::default(),
                erode,
                Some(crate::stock::First { stock: &first, padded: 0.0, certain: None, shaped: false }),
                &|| false,
            )
        })
        .unwrap()
    };
    let one = run(1);
    assert!(one.truncated && one.events.len() == 1000, "{} events", one.events.len());
    let plain: Vec<&SimEvent> = one.events.iter().filter(|e| !e.within_erosion).collect();
    assert!(plain.len() == 1 && plain[0].move_index == last && near(plain[0].depth, 6.0, 1e-6), "{plain:?}");
    // What is left out is all skin of its own cut, and is said to be.
    assert!(one.unlisted.all > 100 && one.unlisted.in_cut_skin == one.unlisted.all, "{:?}", one.unlisted);
    for cores in [4, 8] {
        assert_eq!(run(cores), one, "{cores} cores");
    }
}

#[test]
fn a_shallow_rapid_is_listed_however_many_deeper_rubs_there_are() {
    // The shank rubs a slot's wall 1200 times at feed, then a rapid clips a corner by .5.
    let mut moves = vec![rapid([-20.0, 10.0, 30.0]), rapid([-20.0, 10.0, 2.0])];
    moves.extend((0..1200).map(|k| line([if k % 2 == 0 { 40.0 } else { 41.0 }, 10.0, 2.0])));
    moves.push(rapid([-20.0, 10.0, 2.0]));
    moves.push(rapid([-20.0, 30.0, 30.0]));
    moves.push(rapid([50.0, 30.0, 30.0]));
    let last = moves.len();
    moves.push(rapid([50.0, 30.0, 19.5]));
    let t = path(moves);
    // Flutes 3 long under a shank as wide: 18 deep, the shank is in the stock on every move.
    let short = tool(ToolKind::FlatEndMill, 10.0, 0.0, 3.0, 30.0, 14.0);
    let mut stock = DexelStock::boxed([0.0; 3], [100.0, 40.0, 20.0], 1.0).unwrap();
    let options = SimOptions { max_events: 3, ..SimOptions::default() };
    let r = simulate(&t, &short, &mut stock, &options).unwrap();
    assert!(r.truncated && r.events.len() == 3, "{:?}", r.events);
    assert!(r.unlisted.all > 1000 && r.unlisted.in_any_cut_skin == 0, "{:?}", r.unlisted);
    let clip = r.events.iter().find(|e| e.move_index == last);
    assert!(clip.is_some_and(|e| matches!(e.kind, EventKind::RapidIntoStock { .. }) && e.depth < 1.0), "{:?}", r.events);
}

#[test]
fn the_deepest_gouge_is_listed_however_many_came_before_it() {
    // Twenty cuts 0.5 into the part's top, then one 6 deep, with room for five.
    let mut moves = vec![rapid([5.0, 15.0, 30.0]), line([5.0, 15.0, 19.5])];
    moves.extend((1..=20).map(|k| line([5.0 + f64::from(k), 15.0, 19.5])));
    let last = moves.len();
    moves.push(line([26.0, 15.0, 14.0]));
    let opts = PartCheckOptions { max_events: 5, ..PartCheckOptions::default() };
    let r = check_part(&path(moves), &flat(10.0), Some(&part_block()), None, &opts).unwrap();
    assert!(r.truncated && r.events.len() == 5, "{:?}", r.events);
    assert!(r.events.iter().any(|e| e.move_index == last && near(e.depth, 6.0, 0.3)), "{:?}", r.events);
}

/// A 50 × 30 × 20 block with an M5's tap drill hole (4.234 across) at (25, 15), 12 deep, that
/// can say which upright cylinders miss it, as the app's part can.
struct TapDrilled(Difference);

fn tap_drilled() -> TapDrilled {
    let hole = Region2 { outer: Loop2::circle(Vec2::new(25.0, 15.0), 2.117), holes: vec![] };
    TapDrilled(Difference(Box::new(part_block()), Box::new(Prism::new(&hole, 8.0, 21.0).unwrap())))
}

impl Obstacle for TapDrilled {
    fn signed_distance(&self, p: Vec3) -> Result<f64, ObstacleError> {
        self.0.signed_distance(p)
    }
    fn box_bounds(&self, min: Vec3, max: Vec3) -> Option<Result<(f64, f64), ObstacleError>> {
        self.0.box_bounds(min, max)
    }
    fn misses_cylinder(&self, base: Vec3, axis: Vec3, h0: f64, h1: f64, radius: f64) -> Option<Result<bool, ObstacleError>> {
        assert_eq!(axis, Vec3::Z);
        let off = (base.x - 25.0).hypot(base.y - 15.0);
        let above = base.z + h0 >= 20.0 || base.z + h1 <= 0.0;
        let in_hole = base.z + h0 >= 8.0 && off + radius <= 2.117;
        Some(Ok(above || in_hole))
    }
    fn bounds(&self) -> (Vec3, Vec3) {
        self.0.bounds()
    }
}

fn tap_cycle(x: f64, depth: f64) -> Toolpath {
    path(vec![
        rapid([x, 15.0, 30.0]),
        mv(MoveKind::Cycle { cycle: DrillCycle::Tap { rigid: true }, depth, retract: 22.0 }, [x, 15.0, 20.0], 800.0),
        rapid([x, 15.0, 30.0]),
    ])
}

/// The M5 thread asked for in [`tap_drilled`]'s hole, down to its floor.
fn m5_thread() -> HoleCuts {
    let mut cuts = HoleCuts::default();
    cuts.thread(Vec2::new(25.0, 15.0), 2.5, 8.0, 20.7).unwrap();
    cuts
}

#[test]
fn a_tap_is_a_gouge_only_past_its_own_threads_diameter_and_floor() {
    // Gouges only, as the app asks.
    let opts = PartCheckOptions { clearance_limit: PartCheckOptions::default().tolerance, ..PartCheckOptions::default() };
    let part = tap_drilled();
    let tap = tool(ToolKind::Tap, 5.0, 0.0, 14.0, 30.0, 4.0);
    // As modelled the thread itself is a gouge: (5 − 4.234) / 2 = 0.383 into the wall.
    let r = check_part(&tap_cycle(25.0, 10.0), &tap, Some(&part), None, &opts).unwrap();
    assert!(gouges(&r).iter().any(|d| near(*d, 0.383, 0.02)), "{:?}", r.events);
    let cuts = m5_thread();
    let less = Less { solid: &part, cut: &cuts };
    let r = check_part(&tap_cycle(25.0, 10.0), &tap, Some(&less), None, &opts).unwrap();
    assert!(r.events.is_empty(), "{:?}", r.events);
    assert!(r.cells_searched < 20_000, "each pose is cleared whole, not searched: {}", r.cells_searched);
    // 0.5 past the hole's floor.
    let r = check_part(&tap_cycle(25.0, 12.5), &tap, Some(&less), None, &opts).unwrap();
    assert!(gouges(&r).iter().any(|d| near(*d, 0.5, opts.resolution + 0.01)), "{:?}", r.events);
    // The next size up, an M6: 0.5 past the M5's major diameter.
    let m6 = tool(ToolKind::Tap, 6.0, 0.0, 14.0, 30.0, 4.0);
    let r = check_part(&tap_cycle(25.0, 2.0), &m6, Some(&less), None, &opts).unwrap();
    assert!(gouges(&r).iter().any(|d| near(*d, 0.5, opts.resolution + 0.01)), "{:?}", r.events);
    // Where no hole was picked.
    let r = check_part(&tap_cycle(10.0, 10.0), &tap, Some(&less), None, &opts).unwrap();
    assert!(!gouges(&r).is_empty());
    // A shank wider than the thread, brought down onto the top face.
    let wide = tool(ToolKind::Tap, 5.0, 0.0, 8.0, 30.0, 8.0);
    let r = check_part(&tap_cycle(25.0, 10.0), &wide, Some(&less), None, &opts).unwrap();
    assert!(r.events.iter().any(|e| matches!(e.kind, EventKind::PartCollision { part: ToolPart::Shank })), "{:?}", r.events);
    // The holder too.
    let mut held = tool(ToolKind::Tap, 5.0, 0.0, 9.0, 9.0, 5.0);
    held.holder = Some(Holder {
        description: "h".into(),
        product_id: None,
        segments: vec![HolderSegment { height: 20.0, lower_diameter: 20.0, upper_diameter: 20.0 }],
    });
    let r = check_part(&tap_cycle(25.0, 10.0), &held, Some(&less), None, &opts).unwrap();
    assert!(r.events.iter().any(|e| matches!(e.kind, EventKind::PartCollision { part: ToolPart::Holder })), "{:?}", r.events);
}

#[test]
fn a_taps_shank_is_not_excused_by_its_thread() {
    // Verify Vera, 2026-12-23: a tap 7 across on a 6.8 shank with 5 of flutes, in a 6 hole
    // tapped 10 deep: the shank comes down between the drilled size and the major diameter.
    let opts = PartCheckOptions { clearance_limit: PartCheckOptions::default().tolerance, ..PartCheckOptions::default() };
    let hole = Loop2::circle(Vec2::new(25.0, 15.0), 3.0);
    let part = Prism::new(&Region2 { outer: rect(0.0, 0.0, 50.0, 30.0), holes: vec![hole] }, 0.0, 20.0).unwrap();
    let mut cuts = HoleCuts::default();
    cuts.thread(Vec2::new(25.0, 15.0), 3.5, 10.0, 21.0).unwrap();
    let run = |tap: &Tool, depth: f64| check_part_with_cuts(&tap_cycle(25.0, depth), tap, &part, &cuts, None, &opts, &|| false).unwrap();
    let shank =
        |r: &PartReport| r.events.iter().any(|e| matches!(e.kind, EventKind::PartCollision { part: ToolPart::Shank }) && near(e.depth, 0.4, 0.05));
    let tap = tool(ToolKind::Tap, 7.0, 0.0, 5.0, 30.0, 6.8);
    let deep = run(&tap, 9.5);
    assert!(shank(&deep) && gouges(&deep).is_empty(), "{:?}", deep.events);
    // No deeper than its flutes, or on a shank that fits the drilled hole: clear.
    assert!(run(&tap, 4.9).events.is_empty());
    assert!(run(&tool(ToolKind::Tap, 7.0, 0.0, 5.0, 30.0, 5.9), 9.5).events.is_empty());
}

#[test]
fn a_hole_chamfer_and_a_boss_thread_are_measured_on_their_own_faces() {
    let at = Vec2::new(0.0, 0.0);
    let mut cuts = HoleCuts::default();
    // A 90° countersink 6 across at Z10: its side passes through (2, Z9).
    cuts.countersink(at, 3.0, 1.0, 7.5, 10.0).unwrap();
    let d = |r: f64, z: f64| cuts.signed_distance(Vec3::new(r, 0.0, z)).unwrap();
    assert!(near(d(2.0, 9.0), 0.0, 1e-12));
    assert!(near(d(2.0 - 0.1, 9.0), -0.1 / 2f64.sqrt(), 1e-12) && near(d(2.0 + 0.1, 9.0), 0.1 / 2f64.sqrt(), 1e-12));
    assert!(d(0.0, 7.4) > 0.0 && d(0.0, 10.1) > 0.0, "below the point and above the top face");
    // A thread on a 10 boss cut in to 4.2: only the ring between.
    let mut ring = HoleCuts::default();
    ring.boss_thread(at, 4.2, 5.0, 0.0, 10.0).unwrap();
    let d = |r: f64, z: f64| ring.signed_distance(Vec3::new(0.0, r, z)).unwrap();
    assert!(d(4.6, 5.0) < 0.0 && d(4.1, 5.0) > 0.0 && d(5.1, 5.0) > 0.0 && d(4.6, -0.1) > 0.0);
    // Sizes that are no thread are refused, never measured as nothing.
    assert!(ring.boss_thread(at, 5.0, 5.0, 0.0, 10.0).is_err());
    assert!(ring.thread(at, f64::NAN, 0.0, 10.0).is_err());
    assert!(ring.thread(at, 2.0, 10.0, 10.0).is_err());
    assert!(ring.countersink(at, 2.0, 0.0, 0.0, 10.0).is_err());
}

/// The DJD part's thread mill (Iggy, 2026-12-22): a 1.185 neck up to an 8.89 shoulder, a 4 shank.
/// Its tip 7.27 down a 2.4 hole, the shank starts 1.62 above the part, so nothing is hit; the
/// check used to draw the 4 shank right from the teeth.
#[test]
fn a_reduced_neck_is_checked_as_narrow_as_it_is_and_the_shank_above_it_in_full() {
    // Gouges only, as the app asks.
    let opts = PartCheckOptions { clearance_limit: PartCheckOptions::default().tolerance, ..PartCheckOptions::default() };
    let hole = Region2 { outer: Loop2::circle(Vec2::new(25.0, 15.0), 1.2), holes: vec![] };
    let part = Difference(Box::new(part_block()), Box::new(Prism::new(&hole, 5.0, 21.0).unwrap()));
    let mut mill = tool(ToolKind::ThreadMill, 1.7, 0.0, 0.8, 30.0, 4.0);
    mill.shoulder_length = 8.89;
    mill.neck_diameter = Some(1.185);
    let down = |z: f64| path(vec![rapid([25.0, 15.0, 30.0]), line([25.0, 15.0, z]), rapid([25.0, 15.0, 30.0])]);
    let shank = |r: &PartReport| r.events.iter().any(|e| matches!(e.kind, EventKind::PartCollision { part: ToolPart::Shank }));
    let r = check_part(&down(20.0 - 7.27), &mill, Some(&part), None, &opts).unwrap();
    assert!(r.events.is_empty(), "{:?}", r.events);
    // The shoulder 0.61 under the top: the real shank is in the part.
    let r = check_part(&down(20.0 - 9.5), &mill, Some(&part), None, &opts).unwrap();
    assert!(shank(&r), "{:?}", r.events);
    // The neck itself against a wall it is too wide for.
    let mut fat = mill.clone();
    fat.neck_diameter = Some(3.0);
    let r = check_part(&down(20.0 - 7.27), &fat, Some(&part), None, &opts).unwrap();
    assert!(shank(&r), "{:?}", r.events);
    // With no shoulder given, or no neck, the shank goes on from the teeth: found, not missed.
    for t in [Tool { shoulder_length: 0.0, ..mill.clone() }, Tool { neck_diameter: None, ..mill.clone() }] {
        let r = check_part(&down(20.0 - 7.27), &t, Some(&part), None, &opts).unwrap();
        assert!(shank(&r), "{:?}", r.events);
    }
}

#[test]
fn a_hit_beside_a_dovetail_tenon_is_not_sure_and_one_in_the_block_above_it_is() {
    // A 100 x 40 block, its bottom 4 a tenon 20 wide along X: beside it is air.
    let tenon = solidcraft_cam_model::Tenon { width: 20.0, height: 4.0, angle: 0.26, along: solidcraft_cam_model::StockAxis::X };
    let stock = || SetupStockKind::Box { min: [0.0, 0.0, -10.0], max: [100.0, 40.0, 0.0], tenon: Some(tenon) };
    // Into the side face at the tenon's heights from outside, never above its top.
    let wedge = named("wedge", vec![rapid([50.0, -20.0, -30.0]), rapid([50.0, -20.0, -26.5]), rapid([50.0, -4.0, -26.5])]);
    // The flutes are 20 long: their top at Z -6.5, under the block at Z -6.
    let short = tool(ToolKind::FlatEndMill, 10.0, 0.0, 20.0, 20.0, 10.0);
    assert!(sure_in_a_plate(stock(), 1.0, &[(wedge.clone(), short.clone())]).is_empty());
    assert_eq!(sure_in_a_plate(plate(), 1.0, &[(wedge, short)]).len(), 1, "with no tenon it is metal");
    let above = named("above", vec![rapid([50.0, -4.0, 5.0]), rapid([50.0, -4.0, -5.0])]);
    assert_eq!(sure_in_a_plate(stock(), 1.0, &[(above, flat(10.0))]).len(), 1);
}

#[test]
fn nothing_is_sure_after_a_move_that_could_not_be_followed() {
    let lost = [f64::NAN, 20.0, -5.0];
    let slot = |first: Vec<Move>| {
        let mut moves = first;
        moves.extend([rapid([-10.0, 20.0, 5.0]), rapid([-10.0, 20.0, -5.0]), line(lost), line([60.0, 20.0, 5.0]), rapid([50.0, 20.0, 5.0])]);
        moves.push(rapid([50.0, 20.0, -5.0]));
        named("slot", moves)
    };
    let sure = sure_in_a_plate(plate(), 1.0, &[(slot(Vec::new()), flat(10.0))]);
    assert!(sure.is_empty(), "{sure:?}");
    // One before it still counts, and a later operation is not looked at.
    let into = vec![rapid([80.0, 20.0, 5.0]), rapid([80.0, 20.0, -3.0]), line([80.0, 20.0, 5.0])];
    let next = named("next", vec![rapid([20.0, 20.0, 5.0]), rapid([20.0, 20.0, -4.0])]);
    let sure = sure_in_a_plate(plate(), 1.0, &[(slot(into), flat(10.0)), (next, flat(10.0))]);
    assert!(sure.len() == 1 && sure[0].1.iter().map(|e| e.move_index).eq([1]), "{sure:?}");
}

/// A boss on a plate shares a face with it, and the walk up a column lands on that face, where
/// the distance is 0: the column is one run through both, not two a step apart (Verify Vera on
/// #684). A real gap still splits it.
#[test]
fn a_column_through_a_boss_and_the_plate_under_it_is_one_run() {
    struct Stacked([BoxSolid; 2]);
    impl Obstacle for Stacked {
        fn signed_distance(&self, p: Vec3) -> Result<f64, ObstacleError> {
            Ok(self.0[0].signed_distance(p)?.min(self.0[1].signed_distance(p)?))
        }
        fn bounds(&self) -> (Vec3, Vec3) {
            (self.0[0].min, self.0[1].max)
        }
    }
    let wide = |z0: f64, z1: f64| BoxSolid { min: Vec3::new(0.0, 0.0, z0), max: Vec3::new(200.0, 200.0, z1) };
    let frame = Rigid3::frame(Vec3::new(0.0, 0.0, 0.0), Vec3::X, Vec3::new(0.0, 1.0, 0.0)).unwrap();
    for (gap, runs) in [(0.0, 1), (0.5, 2)] {
        let solid = Stacked([wide(0.0, 24.0), wide(24.0 + gap, 36.0)]);
        let s = DexelStock::from_solid(&solid, &frame, [80.0, 80.0, -1.0], [90.0, 90.0, 40.0], 1.0, &|| false).unwrap().unwrap();
        let (nx, ny) = s.dims();
        for (i, j) in (0..nx).flat_map(|i| (0..ny).map(move |j| (i, j))) {
            let col = s.column(i, j);
            assert_eq!(col.len(), runs, "gap {gap}: {col:?}");
            assert!(col[0].0.abs() < 0.05 && (col[runs - 1].1 - 36.0).abs() < 0.05, "{col:?}");
        }
    }
}

/// George, 2026-12-24: reading a casting as the stock was 7 s of a 12 s Flow finish. A column is
/// read from its middle out: where the ball and the block really are, in a few looks each.
#[test]
fn a_solid_s_columns_are_read_right_in_a_few_looks() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    struct Dome(BoxSolid, AtomicUsize);
    impl Obstacle for Dome {
        fn signed_distance(&self, p: Vec3) -> Result<f64, ObstacleError> {
            self.1.fetch_add(1, Ordering::Relaxed);
            // The block with a ball of radius 300 on it for its top.
            Ok(self.0.signed_distance(p)?.max((p - Vec3::new(75.0, 50.0, -250.0)).len() - 300.0))
        }
        fn bounds(&self) -> (Vec3, Vec3) {
            (self.0.min, self.0.max)
        }
    }
    let solid = Dome(BoxSolid { min: Vec3::new(0.0, 0.0, 0.0), max: Vec3::new(150.0, 100.0, 60.0) }, AtomicUsize::new(0));
    let frame = Rigid3::frame(Vec3::new(0.0, 0.0, 0.0), Vec3::X, Vec3::new(0.0, 1.0, 0.0)).unwrap();
    let s = DexelStock::from_solid(&solid, &frame, [-1.0, -1.0, -1.0], [151.0, 101.0, 61.0], 1.0, &|| false).unwrap().unwrap();
    let (nx, ny) = s.dims();
    for (i, j) in (0..nx).flat_map(|i| (0..ny).map(move |j| (i, j))) {
        let ((x, y), col) = (s.center(i, j), s.column(i, j));
        if !(x > 0.0 && x < 150.0 && y > 0.0 && y < 100.0) {
            assert!(col.is_empty(), "({x}, {y}): {col:?}");
            continue;
        }
        let top = (300.0_f64 * 300.0 - (x - 75.0) * (x - 75.0) - (y - 50.0) * (y - 50.0)).sqrt() - 250.0;
        assert!(col.len() == 1 && col[0].0.abs() <= 0.02 && (col[0].1 - top).abs() <= 0.02, "({x}, {y}): {col:?}, not 0 to {top}");
    }
    let looks = solid.1.load(Ordering::Relaxed) as f64 / (nx * ny) as f64;
    assert!(looks < 15.0, "{looks} looks a column");
}

/// Facets that do not close leave a column they can't tell the inside of to the signed distance;
/// a stop is heard before the first row.
#[test]
fn a_column_the_facets_do_not_close_over_is_left_to_the_distance() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    /// A box on its own twelve facets, less the last `open`.
    struct Faceted(BoxSolid, Vec<Vec3>, Vec<[u32; 3]>, usize, AtomicUsize);
    impl Obstacle for Faceted {
        fn signed_distance(&self, p: Vec3) -> Result<f64, ObstacleError> {
            self.4.fetch_add(1, Ordering::Relaxed);
            self.0.signed_distance(p)
        }
        fn bounds(&self) -> (Vec3, Vec3) {
            (self.0.min, self.0.max)
        }
        fn closed_facets(&self) -> Option<Vec<crate::ClosedFacets<'_>>> {
            Some(vec![crate::ClosedFacets { nodes: &self.1, facets: &self.2[..12 - self.3], proud: vec![1e-6; 12 - self.3] }])
        }
    }
    let faceted = |open: usize| {
        let nodes = (0..8).map(|k| Vec3::new(f64::from(k & 1) * 30.0, f64::from(k >> 1 & 1) * 20.0, f64::from(k >> 2) * 10.0)).collect();
        // Sides, floor, then top last: each turned left seen from outside.
        let facets = vec![
            [0, 1, 5], [0, 5, 4], [1, 3, 7], [1, 7, 5], [3, 2, 6], [3, 6, 7], [2, 0, 4], [2, 4, 6], [0, 2, 3], [0, 3, 1], [4, 5, 7], [4, 7, 6],
        ];
        Faceted(BoxSolid { min: Vec3::ZERO, max: Vec3::new(30.0, 20.0, 10.0) }, nodes, facets, open, AtomicUsize::new(0))
    };
    let frame = Rigid3::frame(Vec3::ZERO, Vec3::X, Vec3::new(0.0, 1.0, 0.0)).unwrap();
    let read = |s: &Faceted, stop: bool| DexelStock::from_solid(s, &frame, [-1.0, -1.0, -1.0], [31.0, 21.0, 11.0], 1.0, &|| stop).unwrap();
    for open in 0..=2 {
        let solid = faceted(open);
        let s = read(&solid, false).unwrap();
        let (nx, ny) = s.dims();
        for (i, j) in (0..nx).flat_map(|i| (0..ny).map(move |j| (i, j))) {
            let ((x, y), col) = (s.center(i, j), s.column(i, j));
            if x < 0.0 || x > 30.0 || y < 0.0 || y > 20.0 {
                assert!(col.is_empty(), "({x}, {y}): {col:?}");
            } else {
                assert!(col.len() == 1 && col[0].0.abs() <= 0.02 && (col[0].1 - 10.0).abs() <= 0.02, "{open} open, ({x}, {y}): {col:?}");
            }
        }
        assert_eq!(solid.4.load(Ordering::Relaxed) > 0, open > 0, "{open} open");
    }
    let solid = faceted(2);
    assert!(read(&solid, true).is_none());
    assert_eq!(solid.4.load(Ordering::Relaxed), 0);
}

/// The length of `picture`'s lines, and of the ones that stand upright.
fn drawn_length(picture: &StockPicture) -> (f64, f64) {
    let len = |l: &[[f64; 3]; 2]| (0..3).map(|k| (l[1][k] - l[0][k]) * (l[1][k] - l[0][k])).sum::<f64>().sqrt();
    let upright = |l: &&[[f64; 3]; 2]| near(l[0][0], l[1][0], 1e-9) && near(l[0][1], l[1][1], 1e-9);
    (picture.lines.iter().map(len).sum(), picture.lines.iter().filter(upright).map(len).sum())
}

/// George, 2026-12-23: "when lines for the in process stock boxes get too small, they all draw
/// and make it hard to see what is underneath". Only the material's own edges are lines.
#[test]
fn a_stock_is_outlined_at_its_real_edges_and_never_at_its_columns() {
    let mut s = block();
    let whole = s.picture(1_000_000).unwrap();
    assert_eq!(whole.lines.len(), 12, "a block has twelve edges");
    assert_eq!(drawn_length(&whole), (4.0 * 160.0, 4.0 * 20.0));
    // A round pocket 20 across, 8 deep: two round rims, and no line down its stepped wall.
    s.cut_pose(&Cutter::from_tool(&flat(20.0)).unwrap(), Vec3::new(30.0, 20.0, 12.0), Vec3::Z);
    let p = s.picture(1_000_000).unwrap();
    let (all, upright) = drawn_length(&p);
    let rims = 2.0 * std::f64::consts::PI * 20.0;
    assert!(near(all - 640.0, rims, 0.08 * rims), "{} of rim, not {rims}", all - 640.0);
    assert!(near(upright, 80.0, 1e-9), "{upright}");
    let mut wall = 0;
    for (t, normals) in p.triangles.iter().zip(&p.normals) {
        for (&k, n) in t.iter().zip(normals) {
            let q = p.positions[k as usize];
            let (x, y) = (q[0] - 30.0, q[1] - 20.0);
            let r = (x * x + y * y).sqrt();
            if n[2].abs() < 0.5 && r < 12.0 {
                // The wall is shaded as the round wall it is, facing the middle.
                let into = -(f64::from(n[0]) * x + f64::from(n[1]) * y) / r;
                assert!(near(r, 10.0, s.cell()) && into > 0.9, "at {q:?} shaded by {n:?}");
                wall += 1;
            }
        }
    }
    assert!(wall > 100, "{wall}");
}

#[test]
fn a_sloping_stock_is_shaded_as_its_slope_without_lines_on_it() {
    // One end cut off on a 45° slope from the middle of the top down to Z0, the way a saw does,
    // and the other with a shallow one, 1 in 4.
    let mut s = block();
    s.saw_cut(Vec3::new(80.0, 0.0, 20.0), Vec3::new(1.0, 0.0, 1.0)).unwrap();
    s.saw_cut(Vec3::new(40.0, 0.0, 20.0), Vec3::new(-1.0, 0.0, 4.0)).unwrap();
    let p = s.picture(1_000_000).unwrap();
    for (t, normals) in p.triangles.iter().zip(&p.normals) {
        for (&k, n) in t.iter().zip(normals) {
            let q = p.positions[k as usize];
            let inside = q[1] > 3.0 && q[1] < 37.0 && q[2] > 3.0 && n[1].abs() < 0.5 && n[2] > -0.5;
            if inside && q[0] > 83.0 {
                assert!(n[0] > 0.6 && n[2] > 0.6, "the 45 degree slope at {q:?} is shaded by {n:?}");
                assert!(near(q[0] + q[2], 100.0, s.cell()), "{q:?} is off the slope");
            }
            if inside && q[0] > 5.0 && q[0] < 35.0 && q[2] < 19.0 {
                assert!(n[2] > 0.93 && n[0] < -0.1, "the shallow slope at {q:?} is shaded by {n:?}");
            }
        }
    }
    for l in &p.lines {
        let on_a_slope = |q: &[f64; 3]| q[1] > 1.0 && q[1] < 39.0 && q[2] > 1.0 && q[2] < 19.0 && (q[0] > 1.0);
        let mid = [0, 1, 2].map(|k| (l[0][k] + l[1][k]) / 2.0);
        assert!(!on_a_slope(&mid), "a line on a slope: {l:?}");
    }
    assert!(p.lines.len() < 60, "{}", p.lines.len());
    // The steep slope starts at a real edge, so that one is a line across the whole top.
    assert!(p.lines.iter().any(|l| near((l[1][1] - l[0][1]).abs(), 40.0, 1e-6) && near(l[0][0], 80.0, 1.0) && near(l[0][2], 20.0, 1.0)), "{:?}", p.lines);
}

/// Vera, 2026-12-23: the material George looks for in this view is often .010 high.
#[test]
fn small_steps_and_engraving_in_a_flat_are_drawn_as_lines() {
    let ten_thou = 0.254;
    let between = |p: &StockPicture, x0: f64, x1: f64| p.lines.iter().filter(|l| l.iter().all(|q| q[0] > x0 && q[0] < x1)).count();
    // Half the top faced .010 lower than the other half: one line across, where they meet.
    let mut s = block();
    let mill = flat(30.0);
    simulate(&path(vec![rapid([80.0, -20.0, 20.0 - ten_thou]), line([80.0, 60.0, 20.0 - ten_thou])]), &mill, &mut s, &SimOptions::default()).unwrap();
    let p = s.picture(1_000_000).unwrap();
    assert_eq!((between(&p, 64.0, 66.0), between(&p, 1.0, 64.0)), (1, 0), "{:?}", p.lines);
    // A V groove .010 deep, a column wide, along Y: a line all round it.
    let mut s = block();
    let point = tool(ToolKind::ChamferMill, 6.0, 0.0, 10.0, 30.0, 6.0);
    s.cut_span(&Cutter::from_tool(&point).unwrap(), &motion::spans(&path(vec![rapid([30.25, 10.1, 20.0 - ten_thou]), line([30.25, 30.1, 20.0 - ten_thou])]), None, 0.01).unwrap()[0]);
    let p = s.picture(1_000_000).unwrap();
    let (all, _) = drawn_length(&p);
    assert!(near(all - 640.0, 41.0, 2.0) && between(&p, 29.0, 32.0) >= 4, "down both sides and across both ends: {:?}", p.lines);
    // A floor cut by a ball in passes 1 mm apart has no flat, so no line on it.
    let mut s = block();
    let ball = tool(ToolKind::BallEndMill, 10.0, 5.0, 20.0, 30.0, 10.0);
    let mut moves = Vec::new();
    for k in 0..=44 {
        let (y, x) = (f64::from(k) - 2.0, [40.0, 110.0]);
        moves.extend([rapid([x[0], y, 25.0]), line([x[0], y, 19.0]), line([x[1], y, 19.0]), rapid([x[1], y, 25.0])]);
    }
    simulate(&path(moves), &ball, &mut s, &SimOptions::default()).unwrap();
    let p = s.picture(1_000_000).unwrap();
    let on_the_floor = |l: &&[[f64; 3]; 2]| l.iter().all(|q| q[0] > 41.0 && q[0] < 99.0 && q[1] > 1.0 && q[1] < 39.0);
    assert_eq!(p.lines.iter().filter(on_the_floor).count(), 0, "{:?}", p.lines);
}

#[test]
fn a_stock_s_picture_is_the_same_on_any_core_count_and_moves_with_its_frame() {
    use solidcraft_cam_par::with_threads;
    let ball = Cutter::from_tool(&tool(ToolKind::BallEndMill, 10.0, 5.0, 20.0, 30.0, 10.0)).unwrap();
    let mut s = block();
    s.cut_pose(&ball, Vec3::new(20.0, 20.0, 14.0), Vec3::Z);
    s.cut_pose(&Cutter::from_tool(&flat(6.0)).unwrap(), Vec3::new(60.0, 0.0, 5.0), Vec3::Z);
    let one = with_threads(1, || s.picture(1_000_000).unwrap());
    assert_eq!(one, with_threads(4, || s.picture(1_000_000).unwrap()));
    let mesh = s.solid_mesh(1_000_000).unwrap();
    assert_eq!((one.triangles.len(), one.normals.len()), (mesh.triangles.len(), mesh.triangles.len()));
    assert!(one.positions.iter().zip(&mesh.positions).all(|(a, b)| a.iter().zip(b).all(|(a, b)| near(*a, *b, s.cell() + 1e-9))));
    assert!(one.normals.iter().flatten().all(|n| near(f64::from(n[0] * n[0] + n[1] * n[1] + n[2] * n[2]), 1.0, 1e-5)));
    // Nothing is drawn outside the material's own box, not even beside a shallow scratch along the
    // edge of the top (Priya, 2026-12-23: a blank read .003 in taller than it is).
    let scratch = Cutter::from_tool(&tool(ToolKind::BallEndMill, 3.0, 1.5, 20.0, 30.0, 3.0)).unwrap();
    for k in 0..40 {
        s.cut_pose(&scratch, Vec3::new(f64::from(k) * 0.7, f64::from(k) * 0.3, 19.6), Vec3::Z);
        s.cut_pose(&scratch, Vec3::new(100.6, f64::from(k), 8.0), Vec3::Z);
    }
    let (lo, hi) = s.bounds().unwrap();
    let p = s.picture(1_000_000).unwrap();
    let (lo, hi) = ([lo.x, lo.y, lo.z], [hi.x, hi.y, hi.z]);
    for q in p.positions.iter().chain(p.lines.iter().flatten()) {
        assert!((0..3).all(|k| q[k] >= lo[k] - 1e-9 && q[k] <= hi[k] + 1e-9), "{q:?} is outside {lo:?} {hi:?}");
    }
    // Stood on its side, corners, lines and shading go with it.
    let side = Rigid3::frame(Vec3::new(5.0, 0.0, 0.0), Vec3::X, Vec3::new(0.0, 0.0, 1.0)).unwrap();
    let moved = one.clone().moved(&side);
    let to = side.point(Vec3::new(one.lines[0][0][0], one.lines[0][0][1], one.lines[0][0][2]));
    assert!(near(moved.lines[0][0][0], to.x, 1e-9) && near(moved.lines[0][0][1], to.y, 1e-9) && near(moved.lines[0][0][2], to.z, 1e-9));
    let up = one.normals.iter().position(|n| n[0] == [0.0, 0.0, 1.0]).unwrap();
    let z = side.vector(Vec3::Z);
    assert!(moved.normals[up][0].iter().zip([z.x, z.y, z.z]).all(|(a, b)| near(f64::from(*a), b, 1e-6)));
}

#[test]
fn a_stock_too_small_or_too_fine_for_a_picture_is_no_crash() {
    // Fewer columns than a flat is wide, and a rib one column thick.
    let small = DexelStock::boxed([0.0; 3], [2.0, 1.0, 1.0], 1.0).unwrap();
    assert_eq!(small.picture(1000).unwrap().triangles.len(), small.solid_mesh(1000).unwrap().triangles.len());
    let rib = DexelStock::boxed([0.0; 3], [30.0, 1.0, 10.0], 1.0).unwrap().picture(1000).unwrap();
    assert!(rib.normals.iter().flatten().flatten().all(|v| v.is_finite()));
    assert!(matches!(block().picture(4), Err(SimError::TooMuchWork(_))));
    let mut gone = DexelStock::boxed([0.0; 3], [2.0, 2.0, 1.0], 1.0).unwrap();
    gone.cut_pose(&Cutter::from_tool(&flat(20.0)).unwrap(), Vec3::new(1.0, 1.0, -1.0), Vec3::Z);
    assert!(gone.picture(1000).is_err());
}

#[test]
fn a_stock_too_much_to_draw_is_refused_at_once_and_only_then() {
    // A bumpy floor, a hole through it and the block's own flats.
    let ball = Cutter::from_tool(&tool(ToolKind::BallEndMill, 10.0, 5.0, 20.0, 30.0, 10.0)).unwrap();
    let mut s = block();
    for k in 0..300 {
        let at = f64::from(k);
        s.cut_pose(&ball, Vec3::new(5.0 + at * 0.3, 20.0 + 14.0 * (at * 0.7).sin(), 15.0 + 2.0 * (at * 0.4).cos()), Vec3::Z);
    }
    s.cut_pose(&Cutter::from_tool(&flat(6.0)).unwrap(), Vec3::new(60.0, 20.0, -1.0), Vec3::Z);
    let most = s.solid_mesh(1_000_000).unwrap().triangles.len();
    for max in [1, most / 10, most / 3, most / 2, most * 2 / 3, most * 9 / 10, most - 1, most, most + 1] {
        let (whole, shown, drawn) = (s.solid_mesh(max), s.mesh_to_show(max), s.picture(max));
        assert_eq!(whole.is_ok(), max >= most, "{max} of {most}");
        match (whole, shown, drawn) {
            (Ok(whole), Ok(shown), Ok(drawn)) => assert_eq!((&whole, whole.triangles.len()), (&shown, drawn.triangles.len())),
            (Err(_), Err(SimError::TooMuchWork(_)), Err(SimError::TooMuchWork(_))) => {}
            other => panic!("{max} of {most}: {:?}", (other.0.is_ok(), other.1.is_ok(), other.2.is_ok())),
        }
    }
}

/// Bill on small-52: a finely cut stock stopped following the tool in Simulate, being too much to
/// draw. Drawn coarser it is the same stock, within one of the coarse columns.
#[test]
fn a_stock_too_fine_to_draw_is_drawn_coarser_in_the_same_place() {
    let mut s = DexelStock::boxed([0.0; 3], [31.0, 20.0, 10.0], 0.1).unwrap();
    let ball = Cutter::from_tool(&flat(3.0)).unwrap();
    for k in 0..15 {
        s.cut_pose(&ball, Vec3::new(2.0 * f64::from(k), 5.0, 5.0 + 0.2 * f64::from(k)), Vec3::Z);
    }
    let fine = s.picture(1_000_000).unwrap().triangles.len();
    assert!(matches!(s.picture(fine / 2), Err(SimError::TooMuchWork(_))));
    let thin = s.thinned(3);
    assert!(thin.picture(fine / 2).is_ok() && (thin.cell() - 0.3).abs() < 1e-12);
    let (a, b) = (s.bounds().unwrap(), thin.bounds().unwrap());
    assert!([a.0.x - b.0.x, b.1.x - a.1.x, a.0.y - b.0.y, b.1.y - a.1.y].iter().all(|d| (-1e-9..0.15).contains(d)), "{a:?} {b:?}");
    // Each coarse column is the one at its middle, or the nearest there is.
    let (nx, ny) = thin.dims();
    for (i, j) in (0..nx).flat_map(|i| (0..ny).map(move |j| (i, j))) {
        let ((x, y), (x0, y0), (mx, my)) = (thin.center(i, j), s.center(0, 0), s.dims());
        let near = |v: f64, o: f64, n: usize| (((v - o) / s.cell()).round().max(0.0) as usize).min(n - 1);
        assert_eq!(thin.column(i, j), s.column(near(x, x0, mx), near(y, y0, my)));
    }
    assert_eq!(s.thinned(1), s);
    assert!(s.thinned(usize::MAX).dims() == (1, 1));
}

/// A box less a box, as a finished solid.
struct Dented(BoxSolid, BoxSolid);

impl Obstacle for Dented {
    fn signed_distance(&self, p: Vec3) -> Result<f64, ObstacleError> {
        Ok(self.0.signed_distance(p)?.max(-self.1.signed_distance(p)?))
    }
    fn bounds(&self) -> (Vec3, Vec3) {
        self.0.bounds()
    }
}

#[test]
fn a_solid_is_measured_against_the_whole_stock_it_was_made_of() {
    let v = Vec3::new;
    let stock = DexelStock::boxed([0.0; 3], [40.0, 30.0, 10.0], 0.5).unwrap();
    let id = Rigid3::frame(v(0.0, 0.0, 0.0), v(1.0, 0.0, 0.0), v(0.0, 1.0, 0.0)).unwrap();
    let big = || BoxSolid { min: v(-1.0, -1.0, -1.0), max: v(41.0, 31.0, 11.0) };
    let seen = |solid: &(dyn Obstacle + Sync), stock: &DexelStock| stock.against(solid, &id, &|| false).unwrap().unwrap();
    // 1 mm bigger all round holds it all, and stands 1.73 off at its corners: less what lies
    // between the last columns and the faces.
    let whole = seen(&big(), &stock);
    assert!(whole.short == 0.0 && whole.off > 1.5 && whole.off < 1.8, "{whole:?}");
    // A dent .2 into the stock in the middle of its wide top, one in the middle of a side wall
    // half way up, and one in the bottom: each is told, however far from every corner.
    let dents = [
        (v(19.7, 14.7, 9.8), v(20.3, 15.3, 12.0), 0.2),
        (v(-2.0, 14.0, 4.0), v(0.3, 16.0, 6.0), 2.0),
        (v(10.0, 10.0, -2.0), v(10.6, 10.6, 0.05), 0.05),
    ];
    for (min, max, short) in dents {
        let told = seen(&Dented(big(), BoxSolid { min, max }), &stock);
        assert!(near(told.short, short, 0.02), "{min:?}: {told:?}");
    }
    // The same dents kept in the room round the stock lose none of it.
    let kept = seen(&Dented(big(), BoxSolid { min: v(10.0, 10.0, 10.2), max: v(30.0, 20.0, 12.0) }), &stock);
    assert!(kept.short == 0.0, "{kept:?}");
    // Two blocks joined by a wall one column thick: a solid without the wall is told.
    let mut thin = DexelStock::boxed([0.0; 3], [40.0, 30.0, 10.0], 0.5).unwrap();
    let cut = |stock: &mut DexelStock, y: f64| {
        let t = path(vec![rapid([20.0, y, 20.0]), line([20.0, y, -1.0])]);
        simulate(&t, &flat(10.0), stock, &SimOptions::default()).unwrap();
    };
    cut(&mut thin, 9.75);
    cut(&mut thin, 20.25);
    let wall = BoxSolid { min: v(19.0, 14.6, -2.0), max: v(21.0, 15.4, 12.0) };
    assert!(seen(&big(), &thin).short == 0.0);
    assert!(near(seen(&Dented(big(), wall), &thin).short, 10.0, 0.02));
    // Stopped, it says nothing.
    assert!(stock.against(&big(), &id, &|| true).unwrap().is_none());
}

/// A plate 60 × 40 × 28 as a body, and a 10 mm end mill with 20 mm flutes and a shank as wide.
fn plate_body() -> (Setup, BoxSolid, Tool) {
    let solid = BoxSolid { min: Vec3::new(0.0, 0.0, 0.0), max: Vec3::new(60.0, 40.0, 28.0) };
    (setup("op1", [0.0; 3], [1.0, 0.0, 0.0], Z, SetupStockKind::Body { body: "b".into(), also: Vec::new(), tenon: None }), solid, flat(10.0))
}

/// Along the plate's far side to the wall `y`, at each `(z, y)` in turn, back outside between.
fn along_the_side(name: &str, levels: &[(f64, f64)]) -> Toolpath {
    let mut moves = Vec::new();
    for &(z, y) in levels {
        moves.extend([rapid([-10.0, 50.0, 40.0]), rapid([-10.0, 50.0, z]), line([-10.0, y + 5.0, z]), line([70.0, y + 5.0, z])]);
        moves.push(line([70.0, 50.0, z]));
        moves.push(rapid([70.0, 50.0, 40.0]));
    }
    named(name, moves)
}

fn shank_hits(r: &SimReport) -> Vec<&SimEvent> {
    r.events.iter().filter(|e| matches!(e.kind, EventKind::StockCollision { part: ToolPart::Shank })).collect()
}

#[test]
fn a_shank_beside_the_wall_its_own_cut_left_is_that_cuts_skin_wherever_the_wall_stands() {
    // Verify Vera (2026-12-24, from Bill's plate): two levels down the same wall, the shank beside
    // the top of it on the second. Where the wall ran along the last row of a strip of the stock,
    // the cut beside it was the next strip's, and it read as stock no cut has reached.
    let (s, solid, tool) = plate_body();
    let options = ProcessOptions { cell: Some(0.25), model: StockModel::Conservative, ..ProcessOptions::default() };
    let mut met = 0;
    // Every row of two strips and more, and between the rows.
    for k in 0..40 {
        let y = 37.0 - 0.11 * f64::from(k);
        let cut = along_the_side("two", &[(10.0, y), (0.0, y)]);
        let run = SetupRun { setup: &s, operations: vec![OperationRun { toolpath: &cut, tool: &tool }] };
        let p = process::run(&[run], &[("b", &solid)], &options, &|| false).unwrap();
        let r = p.operation("op1", "two").unwrap().report.as_ref().unwrap();
        for e in shank_hits(r) {
            met += 1;
            assert!(e.within_erosion && e.in_cut_skin, "wall at {y}: {e:?}");
        }
    }
    assert!(met > 0, "no shank ever met the layer: this shows nothing");
}

#[test]
fn the_cap_a_padded_stock_body_keeps_over_the_first_cut_is_its_own_skin() {
    // Verify Vera (2026-12-24): the first level's flutes end exactly at the stock's top, 28, so
    // the padding above it stays there, and the shank passing it on the next level read as a plain
    // hit, millimetres deep.
    let (s, solid, tool) = plate_body();
    let bodies: [(&str, &(dyn Obstacle + Sync)); 1] = [("b", &solid)];
    for cell in [0.15, 0.4, 1.0] {
        let options = ProcessOptions { cell: Some(cell), model: StockModel::Conservative, ..ProcessOptions::default() };
        let hits = |levels: &[(f64, f64)]| {
            let cut = along_the_side("cap", levels);
            let run = SetupRun { setup: &s, operations: vec![OperationRun { toolpath: &cut, tool: &tool }] };
            let p = process::run(&[run], &bodies, &options, &|| false).unwrap();
            shank_hits(p.operation("op1", "cap").unwrap().report.as_ref().unwrap()).into_iter().cloned().collect::<Vec<_>>()
        };
        // The tip 20 mm (the flutes) below the top, then 8 deeper.
        let capped = hits(&[(8.0, 33.0), (0.0, 33.0)]);
        assert!(!capped.is_empty() && capped.iter().all(|e| e.within_erosion && e.in_cut_skin), "cell {cell}: {capped:?}");
        // The first level deeper than the flutes, by less than the padding: the shank really rubs.
        for by in [0.4 * cell, 0.72 * cell + 0.05] {
            let deep = hits(&[(8.0 - by, 33.0)]);
            assert!(deep.iter().any(|e| !e.within_erosion), "cell {cell}, {by}: {deep:?}");
        }
        // The next level 3 mm further in than the first: stock really stands beside its shank.
        let proud = hits(&[(8.0, 33.0), (0.0, 30.0)]);
        assert!(proud.iter().any(|e| e.move_index >= 7 && !e.within_erosion), "cell {cell}: {proud:?}");
    }
}

#[test]
fn a_shank_pushed_into_a_wall_the_level_above_left_proud_is_no_cut_skin() {
    // The level above leaves the wall .2 mm (.008 in) further out, so the shank below runs into it.
    let (s, solid, tool) = plate_body();
    let bodies: [(&str, &(dyn Obstacle + Sync)); 1] = [("b", &solid)];
    for k in 0..12 {
        let y = 37.0 - 0.09 * f64::from(k);
        let cut = along_the_side("proud", &[(10.0, y + 0.2), (0.0, y)]);
        let run = || SetupRun { setup: &s, operations: vec![OperationRun { toolpath: &cut, tool: &tool }] };
        // With fine cells the shank less the erosion still meets it.
        let options = ProcessOptions { cell: Some(0.15), model: StockModel::Conservative, ..ProcessOptions::default() };
        let p = process::run(&[run()], &bodies, &options, &|| false).unwrap();
        let r = p.operation("op1", "proud").unwrap().report.as_ref().unwrap();
        assert!(shank_hits(r).iter().any(|e| e.move_index == 9 && !e.within_erosion), "wall at {y}: {:?}", r.events);
        // With wide ones the closer look is certain of it.
        let asked = std::collections::BTreeMap::from([("proud".to_string(), std::collections::BTreeSet::from([9]))]);
        let seen = crate::sure_hits_closer(&mut Earlier::new(&[]), &run(), &bodies, 1.0, 0.025, &asked, &|| false).unwrap().unwrap();
        assert!(seen.iter().any(|(_, events)| events.iter().any(|e| e.move_index == 9)), "wall at {y}: {seen:?}");
    }
}

#[test]
fn a_shank_beside_the_stocks_own_uncut_side_is_no_cut_skin() {
    // The flutes pass below the plate and the shank .05 mm into its side: nothing was cut there.
    let (s, solid, tool) = plate_body();
    let options = ProcessOptions { cell: Some(0.25), model: StockModel::Conservative, ..ProcessOptions::default() };
    let below =
        named("below", vec![rapid([-10.0, 50.0, 40.0]), rapid([-10.0, 50.0, -21.0]), line([-10.0, 44.95, -21.0]), line([70.0, 44.95, -21.0])]);
    let run = SetupRun { setup: &s, operations: vec![OperationRun { toolpath: &below, tool: &tool }] };
    let p = process::run(&[run], &[("b", &solid)], &options, &|| false).unwrap();
    let hits = shank_hits(p.operation("op1", "below").unwrap().report.as_ref().unwrap());
    assert!(hits.iter().any(|e| e.move_index == 3 && e.within_erosion && !e.in_cut_skin), "{hits:?}");
}

#[test]
fn a_run_gone_on_with_tells_a_cut_wall_from_uncut_stock_as_a_whole_run_does() {
    // Verify Vera (2026-12-24): Simulate goes on from the stock Generate kept, and there nothing
    // was said to be a cut's skin, so the shank beside its own wall was red.
    let (s, solid, tool) = plate_body();
    let bodies: [(&str, &(dyn Obstacle + Sync)); 1] = [("b", &solid)];
    let options = ProcessOptions { cell: Some(0.25), model: StockModel::Conservative, ..ProcessOptions::default() };
    let (first, then) = (along_the_side("first", &[(10.0, 37.0)]), along_the_side("then", &[(0.0, 37.0)]));
    let job = |n: usize| SetupRun {
        setup: &s,
        operations: [&first, &then].into_iter().take(n).map(|toolpath| OperationRun { toolpath, tool: &tool }).collect(),
    };
    let whole = process::run_ends(&[job(2)], &bodies, &options, &|| false).unwrap();
    let hits = shank_hits(whole.operation("op1", "then").unwrap().report.as_ref().unwrap());
    assert!(!hits.is_empty() && hits.iter().all(|e| e.in_cut_skin), "{hits:?}");
    for n in 0..2 {
        let prior = process::run_ends(&[job(n)], &bodies, &options, &|| false).unwrap();
        assert_eq!(process::run_from(&prior, &[job(2)], &bodies, &options, &|| false).unwrap(), whole, "gone on after {n}");
    }
}

/// How `second` (its stock the one `first` leaves) meets the stock on its move 1, `[within the
/// erosion, in its own cut's skin, in the skin of any cut since the first stock]`.
fn met_after(
    first: &Setup,
    before: &[(Toolpath, Tool)],
    second: &Setup,
    after: &(Toolpath, Tool),
    bodies: &[(&str, &(dyn Obstacle + Sync))],
    cell: f64,
) -> [bool; 3] {
    let options = ProcessOptions { cell: Some(cell), model: StockModel::Conservative, ..ProcessOptions::default() };
    let job = |all: bool| {
        let mut runs = vec![SetupRun { setup: first, operations: before.iter().map(|(toolpath, tool)| OperationRun { toolpath, tool }).collect() }];
        runs.extend(all.then(|| SetupRun { setup: second, operations: vec![OperationRun { toolpath: &after.0, tool: &after.1 }] }));
        runs
    };
    let whole = process::run_ends(&job(true), bodies, &options, &|| false).unwrap();
    // The same on one core, and gone on with after the first setup.
    let one = solidcraft_cam_par::with_threads(1, || process::run_ends(&job(true), bodies, &options, &|| false)).unwrap();
    let prior = process::run_ends(&job(false), bodies, &options, &|| false).unwrap();
    assert_eq!(process::run_from(&prior, &job(true), bodies, &options, &|| false).unwrap(), whole);
    assert_eq!(one, whole);
    let r = whole.operation(&second.id, &after.0.operation).unwrap().report.as_ref().unwrap();
    let hits: Vec<_> = r.events.iter().filter(|e| e.move_index == 1).collect();
    assert!(!hits.is_empty(), "nothing met: this shows nothing");
    [hits.iter().all(|e| e.within_erosion), hits.iter().all(|e| e.in_cut_skin), hits.iter().all(|e| e.in_earlier_cut_skin)]
}

/// The plate turned over, made from what `op1` leaves.
fn turned_over(cuts: Vec<solidcraft_cam_model::SawCut>) -> Setup {
    setup("op2", [0.0, 40.0, -10.0], [1.0, 0.0, 0.0], [0.0, 0.0, -1.0], SetupStockKind::FromSetup { setup: "op1".into(), cuts, tenon: None })
}

#[test]
fn a_wall_the_setup_before_cut_is_no_stock_that_no_cut_has_reached() {
    // Verify Vera (2026-12-24): "cut" was measured from the start of the setup, so the tool back
    // in a slot the setup before cut read as beside uncut stock, 477 moves on a 30 in block.
    let first = setup("op1", [0.0; 3], [1.0, 0.0, 0.0], Z, plate());
    let through = |tool: f64| {
        let slot =
            named("through", vec![rapid([50.0, -40.0, 50.0]), rapid([50.0, -40.0, -12.0]), line([50.0, 80.0, -12.0]), rapid([50.0, 80.0, 50.0])]);
        (slot, flat(tool))
    };
    // From below, 8 mm in, at `x` along the middle.
    let into = |x: f64| (named("into", vec![rapid([x, 20.0, 5.0]), rapid([x, 20.0, -8.0])]), flat(10.0));
    for cell in [0.3, 0.5, 1.0] {
        let met = |slot: &(Toolpath, Tool), second: &Setup, after: &(Toolpath, Tool)| {
            met_after(&first, std::slice::from_ref(slot), second, after, &[], cell)
        };
        assert_eq!(met(&through(10.0), &turned_over(Vec::new()), &into(50.0)), [true, false, true], "back in the slot, cell {cell}");
        // The slot .1 mm narrower a side: within the erosion, so said in the gray note, and the
        // second look is certain of it.
        let narrow = through(9.8);
        assert_eq!(met(&narrow, &turned_over(Vec::new()), &into(50.0)), [true, false, true], "a proud wall, cell {cell}");
        assert_eq!(sure_after(std::slice::from_ref(&narrow), &turned_over(Vec::new()), &into(50.0), Some(1e9)).1, 1);
        // A little into the end of the plate, which nothing cut.
        assert_eq!(met(&through(10.0), &turned_over(Vec::new()), &into(0.6 * cell - 5.0)), [true, false, false], "the uncut end, cell {cell}");
        // And into the side a saw left between the setups, as before.
        let sawn = vec![solidcraft_cam_model::SawCut { point: [70.0, 0.0, 0.0], normal: [1.0, 0.0, 0.0], note: String::new() }];
        assert_eq!(met(&through(10.0), &turned_over(sawn), &into(75.0 - 0.6 * cell)), [true, false, false], "the sawn side, cell {cell}");
        // Held 30 degrees over, along the slot.
        let (s, c) = (0.5, 0.75_f64.sqrt());
        let tilted =
            setup("op2", [0.0; 3], [1.0, 0.0, 0.0], [0.0, -s, c], SetupStockKind::FromSetup { setup: "op1".into(), cuts: Vec::new(), tenon: None });
        let at = |x: f64, up: f64| rapid([x, c * 20.0 - s * 6.0, -c * 6.0 - s * 20.0 + up]);
        let leaning = |x: f64| (named("into", vec![at(x, 60.0), at(x, 0.0)]), flat(10.0));
        assert_eq!(met(&through(10.0), &tilted, &leaning(50.0)), [true, false, true], "tilted, cell {cell}");
        assert_eq!(met(&through(10.0), &tilted, &leaning(0.6 * cell - 5.0)), [true, false, false], "tilted, the uncut end, cell {cell}");
    }
}

#[test]
fn a_castings_own_pocket_is_uncut_stock_though_the_setup_before_faced_it() {
    // A plate cast with a 10 mm wide pocket from below, 5 deep; the first setup faces the top off.
    let block = Prism::new(&Region2 { outer: rect(0.0, 0.0, 100.0, 40.0), holes: vec![] }, -10.0, 0.0).unwrap();
    let pocket = Prism::new(&Region2 { outer: rect(45.0, 5.0, 55.0, 35.0), holes: vec![] }, -20.0, -5.0).unwrap();
    let solid = Less { solid: &block, cut: &pocket };
    let bodies: [(&str, &(dyn Obstacle + Sync)); 1] = [("b", &solid)];
    let first = setup("op1", [0.0; 3], [1.0, 0.0, 0.0], Z, SetupStockKind::Body { body: "b".into(), also: Vec::new(), tenon: None });
    let mut moves = vec![rapid([-20.0, 0.0, 20.0])];
    for k in 0..6 {
        let y = 8.0 * f64::from(k);
        moves.extend([rapid([-20.0, y, -1.0]), line([120.0, y, -1.0]), rapid([120.0, y, 20.0]), rapid([-20.0, y, 20.0])]);
    }
    let faced = (named("faced", moves), flat(12.0));
    let into = (named("into", vec![rapid([50.0, 20.0, 5.0]), rapid([50.0, 20.0, -4.0])]), flat(9.9));
    let solid_plate = Prism::new(&Region2 { outer: rect(0.0, 0.0, 100.0, 40.0), holes: vec![] }, -10.0, 0.0).unwrap();
    for cell in [0.3, 0.5, 1.0] {
        let met = |before: &[(Toolpath, Tool)]| met_after(&first, before, &turned_over(Vec::new()), &into, &bodies, cell);
        assert_eq!(met(std::slice::from_ref(&faced)), [true, false, false], "cell {cell}");
        // The same place in solid metal that the first setup cut through.
        let through = (
            named("through", vec![rapid([50.0, -40.0, 50.0]), rapid([50.0, -40.0, -12.0]), line([50.0, 80.0, -12.0]), rapid([50.0, 80.0, 50.0])]),
            flat(10.0),
        );
        let cut = met_after(&first, &[through], &turned_over(Vec::new()), &into, &[("b", &solid_plate)], cell);
        assert_eq!(cut, [true, false, true], "cut, cell {cell}");
    }
}

#[test]
fn a_castings_own_pocket_is_uncut_stock_though_the_same_setup_faced_it() {
    // Verify Vera (2026-12-24): a plate cast with a core 10 mm wide inside it. The setup faces the plate, opens the
    // skin above the core and goes down into it: its walls no cut has reached.
    let block = Prism::new(&Region2 { outer: rect(0.0, 0.0, 100.0, 40.0), holes: vec![] }, -10.0, 0.0).unwrap();
    let pocket = Prism::new(&Region2 { outer: rect(45.0, 5.0, 55.0, 35.0), holes: vec![] }, -8.0, -2.0).unwrap();
    let cast = Less { solid: &block, cut: &pocket };
    let s = setup("op1", [0.0; 3], [1.0, 0.0, 0.0], Z, SetupStockKind::Body { body: "b".into(), also: Vec::new(), tenon: None });
    let mut moves = vec![rapid([-20.0, 0.0, 20.0])];
    for k in 0..6 {
        let y = 8.0 * f64::from(k);
        moves.extend([rapid([-20.0, y, -1.0]), line([120.0, y, -1.0]), rapid([120.0, y, 20.0]), rapid([-20.0, y, 20.0])]);
    }
    let faced = (named("faced", moves), flat(12.0));
    // A smaller tool opens the skin above the core; the rapid then passes down into it, its side
    // along the cast walls.
    let around = |x: f64| [line([x, 11.0, -3.0]), line([x, 29.0, -3.0])];
    let mut open = vec![rapid([47.0, 11.0, 20.0])];
    open.extend(around(48.0).into_iter().chain(around(50.0)).chain(around(52.0)));
    open.push(rapid([50.0, 20.0, 20.0]));
    let open = (named("open", open), flat(6.0));
    let into = |tool: f64| (named("into", vec![rapid([50.0, 20.0, 5.0]), rapid([50.0, 20.0, -7.0])]), flat(tool));
    // The same three in solid metal, opened right down.
    let mut deep = open.0.clone();
    for m in &mut deep.moves {
        if m.to[2] < 0.0 {
            m.to[2] = -9.0;
        }
    }
    let deep = (named("open", deep.moves), flat(6.0));
    // Cells with a column in the layer kept along the walls.
    for cell in [0.3, 0.5] {
        let options = ProcessOptions { cell: Some(cell), model: StockModel::Conservative, ..ProcessOptions::default() };
        let met = |solid: &(dyn Obstacle + Sync), open: &(Toolpath, Tool), into: (Toolpath, Tool)| {
            let operations = [&faced, open, &into].map(|(toolpath, tool)| OperationRun { toolpath, tool }).to_vec();
            let done = process::run_ends(&[SetupRun { setup: &s, operations }], &[("b", solid)], &options, &|| false).unwrap();
            let r = done.operation("op1", "into").unwrap().report.as_ref().unwrap();
            assert!(!r.events.is_empty(), "nothing met: this shows nothing");
            r.events.iter().map(|e| (e.within_erosion, e.in_cut_skin)).collect::<Vec<_>>()
        };
        assert!(met(&cast, &open, into(9.9)).iter().all(|e| *e == (true, false)), "cell {cell}: {:?}", met(&cast, &open, into(9.9)));
        assert!(met(&block, &deep, into(10.0)).iter().all(|e| *e == (true, true)), "cell {cell}: {:?}", met(&block, &deep, into(10.0)));
    }
}

/// A part whose side it cannot surely tell in the middle of its length near `z`: there its two ways to it disagree, and
/// `in_solid` says whether one of them has a place that is clear of it in the solid.
struct InDoubt {
    inner: Prism,
    z: (f64, f64),
    in_solid: bool,
    /// The furthest off its surface it tells such a place to be, on whichever side, mm.
    most: f64,
}

impl Obstacle for InDoubt {
    fn signed_distance(&self, p: Vec3) -> Result<f64, ObstacleError> {
        let d = self.inner.signed_distance(p)?;
        let unsure = p.z > self.z.0 && p.z < self.z.1 && p.x > 30.0 && p.x < 31.0;
        Ok(if unsure { crate::doubt::read(crate::doubt::Doubt { off: d.abs().min(self.most), in_solid: self.in_solid || d < 0.0 }) } else { d })
    }
    // A little wide, so that the box alone does not clear a tool beside the wall.
    fn bounds(&self) -> (Vec3, Vec3) {
        let ((low, high), one) = (self.inner.bounds(), Vec3::new(1.0, 1.0, 1.0));
        (low - one, high + one)
    }
}

#[test]
fn a_place_the_part_cannot_tell_the_side_of_is_neither_clear_nor_a_gouge() {
    let options = PartCheckOptions::default();
    let gouges_only = PartCheckOptions { clearance_limit: options.tolerance, ..options.clone() };
    // The flutes of a 10 mm end mill run beside the block's y = 0 wall, by `y`.
    let check = |y: f64, z: (f64, f64), in_solid: bool| {
        // None of the tool's places is told further off than its side is from the wall, its middle
        // too: a middle that is surely clear by more than the tool's radius clears all of it.
        let part = InDoubt { inner: part_block(), z, in_solid, most: (y.abs() - 5.0).abs() };
        [&options, &gouges_only].map(|o| {
            let r = check_part(&wall_pass(y), &flat(10.0), Some(&part), None, o).unwrap();
            assert_eq!(check_part_on_cores(&wall_pass(y), &flat(10.0), Some(&part), None, o, &|| false).unwrap(), r);
            r
        })
    };
    // Tall enough that no sure place under or over it clears the tool there too.
    let (low, none) = ((11.0, 15.0), (0.0, 0.0));
    for in_solid in [true, false] {
        for r in check(-5.05, low, in_solid) {
            // .05 clear by one way and .05 in by the other: no red, and not clear either.
            assert_eq!(r.first_gouge(), None, "{:?}", r.events);
            let unsure = r.unsure.expect("a place in doubt is said");
            assert!((unsure.deepest.depth - 0.05).abs() < 0.012 && unsure.deepest.move_index == 2, "{unsure:?}");
            assert_eq!(unsure.places, 1);
        }
    }
    // Nothing in doubt, and a doubt of less than the tolerance, is clear.
    for r in check(-5.05, none, true).into_iter().chain(check(-5.004, low, true)) {
        assert_eq!((r.first_gouge(), &r.unsure), (None, &None), "{:?}", r.events);
    }
    // A real .127 (.005 in) all along the wall stays red with a part of it in doubt, and says all.
    for r in check(-4.873, low, true) {
        assert!(r.first_gouge().is_some_and(|g| (g.depth - 0.127).abs() < 0.012), "{:?}", r.events);
        assert_eq!(r.unsure, None);
    }
    // Further in than .004 in past the tolerance by either way it is a gouge; with none saying it
    // is in, it is only not known, however far.
    for r in check(-5.2, low, true) {
        assert!(r.first_gouge().is_some_and(|g| g.depth > 0.18), "{:?}", r.events);
    }
    for r in check(-5.2, low, false) {
        assert_eq!(r.first_gouge(), None);
        assert!(r.unsure.is_some_and(|u| (u.deepest.depth - 0.2).abs() < 0.012));
    }
}

/// How far `tool` feeds straight down into a 20 mm block, or into what `before` left of it, on the
/// way to Z `to` at (50, 20), leaning by `lean` in X: each plunge's move and depth.
fn plunges_to(tool: &Tool, before: &[Move], lean: f64, to: f64, erode: crate::sim::Erosion) -> Vec<(usize, f64)> {
    let mut stock = DexelStock::from_stock(&SetupStockKind::Box { min: [0.0; 3], max: [100.0, 40.0, 20.0], tenon: None }, 0.5).unwrap();
    let mut moves = vec![rapid([50.0, 20.0, 30.0])];
    moves.extend(before.iter().cloned());
    moves.extend([rapid([50.0, 20.0, 30.0]), line([50.0 + lean, 20.0, to]), line([70.0, 20.0, to])]);
    let path = path(moves);
    let r = crate::sim::simulate_eroded(&path, tool, &mut stock, &SimOptions::default(), erode).unwrap();
    let said: Vec<(usize, f64)> = r.plunges.iter().map(|p| (p.move_index, p.depth)).collect();
    // The quick look at the moves alone says the same.
    let top = |x: f64, y: f64| ((0.0..=100.0).contains(&x) && (0.0..=40.0).contains(&y)).then_some(20.0);
    let glance = crate::at_a_glance(&path, tool, &top);
    assert!(
        glance.len() == said.len() && glance.iter().zip(&said).all(|(g, s)| g.move_index == s.0 && near(g.depth, s.1, 1e-6)),
        "{glance:?} {said:?}"
    );
    said
}

#[test]
fn a_tool_with_no_edge_at_its_middle_is_named_where_it_feeds_straight_down_into_stock() {
    // Bill's look at small-49 (2026-12-26): Face going round in rings came down on what it left
    // standing in the middle with a face mill, and nothing was said.
    let none = crate::sim::Erosion::round(0.0);
    let face = Tool { kind: ToolKind::FaceMill, ..flat(10.0) };
    let end = |edge| Tool { centre_cutting: edge, ..flat(10.0) };
    let deep = |got: &[(usize, f64)], at: usize, by: f64| got.len() == 1 && got[0].0 == at && near(got[0].1, by, 1e-9);
    for tool in [&face, &end(Some(false))] {
        assert!(deep(&plunges_to(tool, &[], 0.0, 15.0, none), 2, 5.0));
        // Half a degree off is still straight down; a ramp is not.
        assert!(deep(&plunges_to(tool, &[], 0.1, 15.0, none), 2, 5.0));
        assert!(plunges_to(tool, &[], 5.0, 15.0, none).is_empty());
        // Beside the stock's top, or down to it, there is nothing to push on.
        assert!(plunges_to(tool, &[], 0.0, 20.0, none).is_empty());
        // Where an earlier cut has been, only what is under its floor, whatever skin the run keeps.
        let slot = [rapid([-10.0, 20.0, 30.0]), rapid([-10.0, 20.0, 15.0]), line([80.0, 20.0, 15.0]), rapid([80.0, 20.0, 30.0])];
        for skin in [none, crate::sim::Erosion::round(0.6)] {
            assert!(plunges_to(tool, &slot, 0.0, 15.0, skin).is_empty());
            assert!(deep(&plunges_to(tool, &slot, 0.0, 13.0, skin), 6, 2.0), "{:?}", plunges_to(tool, &slot, 0.0, 13.0, skin));
        }
    }
    // One that cuts at its middle, one nobody has said it of, and one made to go down a hole.
    let drill = Tool { kind: ToolKind::Drill, ..end(Some(false)) };
    for tool in [Tool { centre_cutting: Some(true), ..face.clone() }, end(None), end(Some(true)), drill] {
        assert!(plunges_to(&tool, &[], 0.0, 15.0, none).is_empty(), "{:?} {:?}", tool.kind, tool.centre_cutting);
    }
}

/// A drill's point level with the bottom leaves its cone beside the middle and nothing at it: a
/// tool with no edge there goes down it. A flat floor .012 in thick is no cone, on a fine grid or a
/// coarse one, and is said as thick as it is.
#[test]
fn a_drills_cone_under_the_middle_is_no_floor() {
    let end = Tool { centre_cutting: Some(false), ..flat(12.7) };
    let drill = Tool { kind: ToolKind::Drill, tip_angle: Some(118.0), ..flat(9.525) };
    let run = |tool: &Tool, to: f64, floor: f64, cell: f64| {
        let block = SetupStockKind::Box { min: [0.0; 3], max: [60.0, 40.0, 20.0], tenon: None };
        let mut stock = DexelStock::from_stock(&block, cell).unwrap();
        let down = |z: f64| path(vec![rapid([30.0, 20.0, 30.0]), line([30.0, 20.0, z]), rapid([30.0, 20.0, 30.0])]);
        let mut cut = |tool: &Tool, z: f64| crate::sim::simulate(&down(z), tool, &mut stock, &SimOptions::default()).unwrap().plunges;
        cut(tool, to);
        cut(&end, floor)
    };
    assert!(run(&drill, 0.0, 0.0, 0.25).is_empty());
    for cell in [0.25, 0.5, 1.0] {
        let floor = run(&flat(9.525), 5.0, 5.0 - 0.3048, cell);
        assert!(floor.len() == 1 && near(floor[0].depth, 0.3048, 1e-9), "{cell}: {floor:?}");
    }
}

/// The quick look measures to the move itself, not to spots along it: at nearly the tool's radius
/// beside an earlier pass, halfway between two spots, there is nothing left to push on.
#[test]
fn the_quick_look_names_no_plunge_close_beside_an_earlier_pass() {
    let tool = Tool { kind: ToolKind::FaceMill, ..flat(10.0) };
    let top = |_: f64, _: f64| Some(20.0);
    for step in 0..10 {
        let at = |beside: f64| {
            let (x, y) = (50.0 + 0.25 * f64::from(step), 20.0 + beside);
            let slot = [rapid([-10.0, 20.0, 30.0]), rapid([-10.0, 20.0, 15.0]), line([80.0, 20.0, 15.0]), rapid([80.0, 20.0, 30.0])];
            let down = [rapid([x, y, 30.0]), line([x, y, 15.0])];
            crate::at_a_glance(&path(slot.into_iter().chain(down).collect()), &tool, &top)
        };
        assert!(at(4.95).is_empty(), "{step}: {:?}", at(4.95));
        assert!(at(5.5).len() == 1 && near(at(5.5)[0].depth, 5.0, 1e-9), "{step}: {:?}", at(5.5));
    }
}

/// Down a small pilot hole is how such a tool is meant to go down, also on a big part's coarse
/// grid: the 3/16 in hole is 2.38 mm to its wall and kept 1.4 cells smaller, and the grid's
/// columns stand anywhere about its middle.
#[test]
fn a_tool_with_no_edge_at_its_middle_goes_down_a_small_pilot_hole() {
    let cell = 1.0;
    let skin = crate::sim::Erosion::round(1.4 * cell);
    let end = Tool { centre_cutting: Some(false), ..flat(12.7) };
    for (dx, dy) in [(0.0, 0.0), (0.5, 0.0), (0.5, 0.5), (0.25, 0.4)] {
        let (x, y) = (50.0 + dx, 20.0 + dy);
        let mut stock = DexelStock::from_stock(&SetupStockKind::Box { min: [0.0; 3], max: [100.0, 40.0, 20.0], tenon: None }, cell).unwrap();
        let mut run = |tool: &Tool, x: f64| {
            let down = path(vec![rapid([x, y, 30.0]), line([x, y, 8.0]), rapid([x, y, 30.0])]);
            crate::sim::simulate_eroded(&down, tool, &mut stock, &SimOptions::default(), skin).unwrap().plunges
        };
        run(&flat(4.7625), x);
        assert!(run(&end, x).is_empty(), "down the pilot hole at {x}, {y}");
        assert!(!run(&end, x + 20.0).is_empty(), "beside it");
    }
}

// ---- The shortest stick-out ----

/// `t` with a straight holder `d` across on it, sticking out `stick`.
fn held(t: &Tool, d: f64, stick: f64) -> Tool {
    let segments = vec![HolderSegment { height: 40.0, lower_diameter: d, upper_diameter: d }];
    Tool { body_length: stick, holder: Some(Holder { description: "h".into(), product_id: None, segments }), ..t.clone() }
}

#[test]
fn the_shortest_stick_out_is_the_deepest_the_holder_would_go_plus_the_clearance() {
    let short = tool(ToolKind::FlatEndMill, 10.0, 0.0, 8.0, 30.0, 10.0);
    let ask = |t: &Tool, clearance: f64, moves: Vec<Move>| {
        let options = SimOptions { shortest: Some(clearance), ..SimOptions::default() };
        simulate(&path(moves), t, &mut block(), &options).unwrap()
    };
    let slot = || vec![rapid([50.0, 20.0, 40.0]), line([50.0, 20.0, 5.0]), line([80.0, 20.0, 5.0])];
    // The tip is 15 under the top at 20: the holder's face has to stand 15 up, and .508 more with
    // the clearance. In steps of .254 that is 60 (15.24) and 62 (15.748).
    assert!(near(ask(&held(&short, 30.0, 30.0), 0.0, slot()).stick_out.unwrap(), 60.0 * 0.254, 1e-9));
    assert!(near(ask(&held(&short, 30.0, 30.0), 0.508, slot()).stick_out.unwrap(), 62.0 * 0.254, 1e-9));
    // Whatever it sticks out now, the answer is the same.
    assert!(near(ask(&held(&short, 30.0, 12.0), 0.508, slot()).stick_out.unwrap(), 62.0 * 0.254, 1e-9));
    // Over the block all the way: the flutes' own length, 8, is the shortest there is (32 steps).
    let over = vec![rapid([50.0, 20.0, 40.0]), line([80.0, 20.0, 20.0])];
    assert!(near(ask(&held(&short, 30.0, 30.0), 0.508, over).stick_out.unwrap(), 32.0 * 0.254, 1e-9));
    // Beside the block, .1 clear of it with the holder 15 out: too near with .508 asked for, fine with
    // .05 (the last column's middle is less than the .4 between inside the block's end).
    let beside = || vec![rapid([115.1, 20.0, 40.0]), rapid([115.1, 20.0, 5.0])];
    assert!(near(ask(&held(&short, 30.0, 30.0), 0.508, beside()).stick_out.unwrap(), 62.0 * 0.254, 1e-9));
    assert!(near(ask(&held(&short, 30.0, 30.0), 0.05, beside()).stick_out.unwrap(), 32.0 * 0.254, 1e-9));
    // No holder, or not asked: nothing said.
    assert!(ask(&short, 0.508, slot()).stick_out.is_none());
    assert!(simulate(&path(slot()), &held(&short, 30.0, 30.0), &mut block(), &SimOptions::default()).unwrap().stick_out.is_none());
}

/// A holder that widens upward beside a wall: only its wide end, further up, would meet the wall,
/// which is asked band by band before its exact sweep.
#[test]
fn a_tapering_holders_shortest_stick_out_goes_by_how_wide_it_is_at_the_walls_height() {
    let short = tool(ToolKind::FlatEndMill, 10.0, 0.0, 8.0, 30.0, 10.0);
    let segments = vec![HolderSegment { height: 40.0, lower_diameter: 20.0, upper_diameter: 60.0 }];
    let t = Tool { holder: Some(Holder { description: "h".into(), product_id: None, segments }), ..short };
    // 12 off the block's end, 15 down from its top: the holder is that wide 4 over its face, so the
    // face stands about 11 up.
    let down = path(vec![rapid([112.0, 20.0, 40.0]), line([112.0, 20.0, 5.0]), line([112.0, 25.0, 5.0])]);
    let run = |stick: f64, shortest: Option<f64>| {
        let options = SimOptions { shortest, collision_step: 0.02, ..SimOptions::default() };
        simulate(&down, &Tool { body_length: stick, ..t.clone() }, &mut block(), &options).unwrap()
    };
    let hit = |r: &SimReport| r.first(|k| matches!(k, EventKind::StockCollision { part: ToolPart::Holder })).is_some();
    let shortest = run(30.0, Some(0.0)).stick_out.unwrap();
    assert!((10.2..=11.3).contains(&shortest), "{shortest}");
    assert!(!hit(&run(shortest, None)) && hit(&run(shortest - 0.254, None)), "{shortest}");
}

/// Short level feeds cut as one leave every column as they do one after the other, to the last bit,
/// whatever the end of the tool and however the run turns.
#[test]
fn a_run_of_short_level_feeds_cut_as_one_leaves_the_same_stock_to_the_last_bit() {
    let tools = [
        tool(ToolKind::FlatEndMill, 12.0, 0.0, 30.0, 40.0, 12.0),
        tool(ToolKind::BullNoseEndMill, 12.0, 1.5, 30.0, 40.0, 12.0),
        tool(ToolKind::BallEndMill, 12.0, 6.0, 30.0, 40.0, 12.0),
        tool(ToolKind::ChamferMill, 12.0, 0.0, 6.0, 40.0, 12.0),
    ];
    let mut moves = vec![rapid([-10.0, 10.0, 40.0]), line([-10.0, 10.0, 12.3])];
    let mut at = Vec2::new(-10.0, 10.0);
    for k in 0..400 {
        // Curls both ways, a way straight back, one along a row and one across.
        let turn = 0.07 * k as f64 * if (k / 60) % 2 == 0 { 1.0 } else { -1.3 };
        let step = 0.3 + 0.9 * f64::from(k % 5);
        let way = match k % 50 {
            17 => Vec2::new(-1.0, 0.0),
            31 => Vec2::new(0.0, 1.0),
            _ => Vec2::new(turn.cos().abs() * 0.4 + 0.1, turn.sin()),
        };
        at += way * step;
        moves.push(line([at.x, at.y, if k < 200 { 12.3 } else { 9.1 }]));
    }
    for t in &tools {
        let cutter = Cutter::from_tool(t).unwrap();
        let spans = crate::motion::spans(&path(moves.clone()), None, 0.005).unwrap();
        let (mut one, mut run) = (block(), block());
        let each: f64 = spans.iter().filter(|s| !s.rapid).map(|s| one.cut_spans(&cutter, std::slice::from_ref(s), &|| false)).sum();
        let all = run.cut_spans(&cutter, &spans, &|| false);
        assert!(one == run, "{:?}", t.kind);
        assert!(all > 1000.0 && near(each, all, 1e-6), "{:?}: {each} {all}", t.kind);
        assert!(spans.len() > 300 && crate::stock::Strip::level_run(&cutter, &spans[2..]) > 1, "{:?}: runs are made", t.kind);
    }
}

/// The picture of the stock is cut without looking for hits: the same stock, the same volume and
/// the same moves left out as a run that looks, and Stop still stops it.
#[test]
fn a_run_that_only_cuts_leaves_the_same_stock_and_stops_when_asked() {
    let t = held(&tool(ToolKind::BullNoseEndMill, 10.0, 1.0, 8.0, 12.0, 14.0), 30.0, 12.0);
    let bad = line([f64::NAN, 20.0, 5.0]);
    let moves = vec![rapid([-10.0, 20.0, 40.0]), line([-10.0, 20.0, 4.0]), line([60.0, 22.0, 4.0]), bad, line([60.0, 30.0, 9.0]), line([90.0, 8.0, 2.0])];
    let run = |only_cut: bool, stop: bool| {
        let mut stock = block();
        let options = SimOptions { only_cut, ..SimOptions::default() };
        (crate::sim::simulate_eroded_from(&path(moves.clone()), &t, &mut stock, &options, Default::default(), None, &|| stop), stock)
    };
    let ((looked, a), (cut, b)) = (run(false, false), run(true, false));
    let (looked, cut) = (looked.unwrap(), cut.unwrap());
    assert!(a == b, "the same stock");
    assert!(!looked.events.is_empty() && cut.events.is_empty());
    assert_eq!(looked.left_out, cut.left_out);
    assert!(near(looked.removed_volume, cut.removed_volume, 1e-6), "{} {}", looked.removed_volume, cut.removed_volume);
    assert_eq!(cut.left_out.len(), 2, "the bad move and the one after it");
    assert!(matches!(run(true, true).0, Err(SimError::Stopped)));
}

#[test]
fn a_run_at_the_shortest_stick_out_is_clean_and_a_step_shorter_is_not_upright_or_leaning() {
    let short = tool(ToolKind::BallEndMill, 6.0, 3.0, 8.0, 40.0, 6.0);
    let lean = [0.6, 0.0, 0.8];
    let to = |m: Move, axis: [f64; 3]| Move { axis, ..m };
    let paths = [
        // Upright: down a slot, up a slope, over the end.
        vec![rapid([20.0, 20.0, 60.0]), line([20.0, 20.0, 9.0]), line([60.0, 12.0, 4.0]), line([95.0, 30.0, 14.0]), rapid([95.0, 30.0, 60.0])],
        // Leaning all the way.
        vec![to(rapid([60.0, 20.0, 60.0]), lean), to(line([60.0, 20.0, 9.0]), lean), to(line([30.0, 20.0, 9.0]), lean)],
        // Turning on the way.
        vec![rapid([60.0, 20.0, 60.0]), line([60.0, 20.0, 12.0]), to(line([40.0, 20.0, 9.0]), lean)],
    ];
    for (i, moves) in paths.into_iter().enumerate() {
        let run = |stick: f64, shortest: Option<f64>| {
            // The check looks at poses, close ones here, where the stick-out goes by the whole sweep.
            let options = SimOptions { shortest, collision_step: 0.02, ..SimOptions::default() };
            simulate(&path(moves.clone()), &held(&short, 24.0, stick), &mut block(), &options).unwrap()
        };
        let hit = |r: &SimReport| {
            r.first(|k| matches!(k, EventKind::StockCollision { part: ToolPart::Holder } | EventKind::RapidIntoStock { part: ToolPart::Holder })).is_some()
        };
        let asked = run(60.0, Some(0.0));
        let shortest = asked.stick_out.unwrap();
        assert!(shortest > 8.128, "{i}: the holder is what decides: {shortest}");
        assert!(!hit(&run(shortest, None)), "{i}: {shortest}");
        assert!(hit(&run(shortest - 0.254, None)), "{i}: {shortest}");
        // Asking changes nothing about the cut.
        assert!(near(asked.removed_volume, run(60.0, None).removed_volume, 0.0));
    }
}

/// A slim holder clears at a stick-out where the machine's spindle over it doesn't: the spindle counts.
#[test]
fn the_shortest_stick_out_keeps_the_spindle_clear_too() {
    let t = held(&tool(ToolKind::FlatEndMill, 10.0, 0.0, 8.0, 30.0, 10.0), 12.0, 30.0);
    let shape = SpindleShape { rings: vec![SpindleRing { from: 0.0, to: 50.0, radius: 40.0 }], boxes: Vec::new() };
    let straight = path(vec![]);
    let plane = Toolpath { work_plane: Some(([0.0; 3], [1.0, 0.0, 0.0], Z)), ..path(vec![]) };
    let spindle = crate::head::Head::over(&t, &shape, &straight, &plane).unwrap();
    // 30 off the block's end, tip at -40: the holder, 12 across, is clear however short the tool is.
    // The spindle's face is 40 over the holder's, so it needs 60 - 40 = 20 of stick-out: 79 steps (20.066).
    let moves = vec![rapid([130.0, 20.0, 60.0]), rapid([130.0, 20.0, -40.0])];
    let options = SimOptions { shortest: Some(0.0), ..SimOptions::default() };
    let ask = |head| {
        let no = crate::sim::Erosion::default();
        crate::sim::simulate_asked(&path(moves.clone()), &t, &mut block(), &options, no, None, None, head, &|| false).unwrap().stick_out.unwrap()
    };
    assert!(near(ask(None), 32.0 * 0.254, 1e-9));
    assert!(near(ask(Some(&spindle)), 79.0 * 0.254, 1e-9), "{}", ask(Some(&spindle)));
}

/// A ball, `.1` about `.0`, that says what a cylinder misses, whichever way it leans.
struct Ball(Vec3, f64);

impl Obstacle for Ball {
    fn signed_distance(&self, p: Vec3) -> Result<f64, ObstacleError> {
        Ok(p.dist(self.0) - self.1)
    }
    fn bounds(&self) -> (Vec3, Vec3) {
        let r = Vec3::new(self.1, self.1, self.1);
        (self.0 - r, self.0 + r)
    }
    fn misses_cylinder(&self, base: Vec3, axis: Vec3, h0: f64, h1: f64, radius: f64) -> Option<Result<bool, ObstacleError>> {
        let h = (self.0 - base).dot(axis);
        let out = (self.0 - base - axis * h).len();
        Some(Ok((h0 - h).max(h - h1).max(0.0).hypot((out - radius).max(0.0)) > self.1))
    }
}

/// Asked for a yes or no, the holder meets what a look at every pose finds it in, and nothing that is
/// half a millimeter off it, on straight, sloping, leaning and turning moves and up a tapering holder.
#[test]
fn whether_a_holder_meets_a_solid_is_what_every_pose_says() {
    let mut t = held(&tool(ToolKind::FlatEndMill, 10.0, 0.0, 8.0, 30.0, 10.0), 24.0, 20.0);
    t.holder.as_mut().unwrap().segments[0].upper_diameter = 44.0;
    let to = |m: Move, axis: [f64; 3]| Move { axis, ..m };
    let p = path(vec![
        rapid([0.0, 0.0, 60.0]),
        line([0.0, 0.0, 5.0]),
        line([70.0, 20.0, -5.0]),
        to(line([90.0, 20.0, 0.0]), [0.6, 0.0, 0.8]),
        to(line([90.0, 70.0, 0.0]), [0.6, 0.0, 0.8]),
    ]);
    let options = PartCheckOptions::default();
    let asked = |solid: &dyn Obstacle| crate::reach::holder_meets(&p, &t, solid, &options, &|| false).unwrap();
    let cutter = Cutter::from_tool(&t).unwrap();
    let (spans, _) = crate::spans_through(&p, None, options.chord_tol).unwrap();
    let mut places: Vec<(Vec3, Vec3, f64)> = Vec::new();
    for (_, piece) in cutter.pieces().iter().filter(|(k, _)| *k == ToolPart::Holder) {
        let (h0, h1) = piece.h_range();
        for (s, i, k) in spans.iter().flat_map(|s| (0..=100).flat_map(move |i| (0..=40).map(move |k| (s, i, k)))) {
            let pose = s.at(f64::from(i) / 100.0);
            let h = h0 + (h1 - h0) * f64::from(k) / 40.0;
            places.push((pose.tip + pose.axis * h, pose.axis, piece.radius_at(h)));
        }
    }
    let mut met = [0, 0];
    for (x, y, z) in (0..8).flat_map(|x| (0..8).flat_map(move |y| (0..6).map(move |z| (x, y, z)))) {
        let ball = Ball(Vec3::new(f64::from(x) * 23.0 - 30.0, f64::from(y) * 17.0 - 40.0, f64::from(z) * 14.0 - 20.0), 4.0);
        let off = |(foot, axis, radius): &(Vec3, Vec3, f64)| {
            let h = (ball.0 - *foot).dot(*axis);
            h.hypot(((ball.0 - *foot - *axis * h).len() - radius).max(0.0)) - ball.1
        };
        let gap = places.iter().map(off).fold(f64::INFINITY, f64::min);
        let says = asked(&ball).unwrap();
        assert!(says || gap > 0.0, "{:?}: {gap} and not met", ball.0);
        assert!(!says || gap < 0.5, "{:?}: {gap} off and met", ball.0);
        met[usize::from(says)] += 1;
    }
    assert!(met[0] > 50 && met[1] > 50, "{met:?}");
    // A solid that can't say what a cylinder misses is left to the full check.
    assert_eq!(asked(&BoxSolid { min: Vec3::new(0.0, 0.0, 0.0), max: Vec3::new(1.0, 1.0, 1.0) }), None);
}

/// Holes on a grid far too coarse to show them round: 8.5 mm across on 2 mm squares.
#[test]
fn a_hole_is_drawn_round_on_a_grid_of_big_squares() {
    let drill = tool(ToolKind::Drill, 8.5, 0.0, 60.0, 70.0, 8.5);
    let (at, block) = ([20.3, 14.9], DexelStock::boxed([0.0; 3], [40.0, 30.0, 20.0], 2.0).unwrap());
    let mut s = block;
    let t = path(vec![rapid([at[0], at[1], 30.0]), line([at[0], at[1], -5.0]), rapid([at[0], at[1], 30.0])]);
    let cutter = Cutter::from_tool(&drill).unwrap();
    let (spans, _) = spans_through(&t, None, 0.01).unwrap();
    s.cut_spans(&cutter, &spans, &|| false);
    let mut walls = crate::round::RoundWalls::default();
    walls.add_spans(&cutter, &spans);
    let walls = walls.walls();
    assert_eq!(walls.iter().filter(|w| w.sweep > 6.0).map(|w| (w.center, w.radius)).collect::<Vec<_>>(), [(at, 4.25)]);
    let p = s.round_picture(100_000, &walls).unwrap();
    // How far from the drill's own circle every corner and line near the hole is drawn.
    let off = |x: f64, y: f64| ((x - at[0]).hypot(y - at[1]) - 4.25).abs();
    let near = |x: f64, y: f64| (x - at[0]).hypot(y - at[1]) < 7.0;
    let ring: Vec<_> = p.lines.iter().flatten().filter(|q| near(q[0], q[1])).collect();
    assert!(ring.len() >= 16 && ring.iter().all(|q| off(q[0], q[1]) < 1e-9), "{ring:?}");
    let plain = s.picture(100_000).unwrap();
    let steps = plain.lines.iter().flatten().filter(|q| near(q[0], q[1])).map(|q| off(q[0], q[1])).fold(0.0, f64::max);
    assert!(steps > 0.3, "drawn from the squares alone it is not round: {steps}");
    // And no corner of the walls or the faces stands in the hole, past the flat of one step.
    let inside = p.positions.iter().map(|q| 4.25 - (q[0] - at[0]).hypot(q[1] - at[1])).fold(0.0, f64::max);
    assert!(inside < 0.35, "{inside}");
    assert_eq!(s.round_picture(100_000, &[]).unwrap(), plain);
    // A circle nothing is left of changes nothing: the hole opened up to a pocket.
    let mill = Cutter::from_tool(&flat(20.0)).unwrap();
    let wide = path(vec![rapid([20.0, 15.0, 30.0]), line([20.0, 15.0, -5.0])]);
    s.cut_spans(&mill, &spans_through(&wide, None, 0.01).unwrap().0, &|| false);
    let (with, without) = (s.round_picture(100_000, &walls).unwrap(), s.picture(100_000).unwrap());
    assert_eq!(with.lines, without.lines);
}

/// A hole drilled from the other side, in a stock turned over since, is drawn as round.
#[test]
fn a_hole_drilled_from_below_is_drawn_round_too() {
    let cutter = Cutter::from_tool(&tool(ToolKind::Drill, 8.5, 0.0, 60.0, 70.0, 8.5)).unwrap();
    let at = [20.3, 14.9];
    let t = path(vec![rapid([at[0], at[1], 30.0]), line([at[0], at[1], 5.0]), rapid([at[0], at[1], 30.0])]);
    let (mut spans, _) = spans_through(&t, None, 0.01).unwrap();
    // The stock is 20 high: turned over about X, what was 5 up is 15 up.
    let over = |p: Vec3| Vec3::new(p.x, 30.0 - p.y, 20.0 - p.z);
    for s in &mut spans {
        (s.from, s.to) = (over(s.from), over(s.to));
        (s.axis_from, s.axis_to) = (-Vec3::Z, -Vec3::Z);
    }
    let mut s = DexelStock::boxed([0.0; 3], [40.0, 30.0, 20.0], 2.0).unwrap();
    s.cut_spans(&cutter, &spans, &|| false);
    let mut walls = crate::round::RoundWalls::default();
    walls.add_spans(&cutter, &spans);
    let walls = walls.walls();
    let (y, wall) = (30.0 - at[1], walls.iter().find(|w| w.sweep > 6.0).expect("its wall"));
    // It leaves the cone of its point out, and stands open at the bottom.
    assert!(wall.z.0 < 0.0 && wall.z.1 < 15.0 && wall.z.1 > 11.0, "{wall:?}");
    let p = s.round_picture(100_000, &walls).unwrap();
    let mouth: Vec<_> = p.lines.iter().flatten().filter(|q| q[2].abs() < 1e-9 && (q[0] - at[0]).hypot(q[1] - y) < 7.0).collect();
    assert!(mouth.len() >= 16, "{mouth:?}");
    assert!(mouth.iter().all(|q| ((q[0] - at[0]).hypot(q[1] - y) - 4.25).abs() < 1e-9), "{mouth:?}");
}

/// A slot's round ends, a boss and a bored hole, each from the moves that leave it.
#[test]
fn a_slot_s_ends_a_boss_and_a_bored_hole_are_round_walls() {
    let found = |moves: Vec<Move>| {
        let mut walls = crate::round::RoundWalls::default();
        walls.add_spans(&Cutter::from_tool(&flat(10.0)).unwrap(), &spans_through(&path(moves), None, 0.01).unwrap().0);
        walls.walls()
    };
    // Along X from 0 to 50: half a circle at each end, away from the slot.
    let slot = found(vec![rapid([0.0, 0.0, 20.0]), rapid([0.0, 0.0, 0.0]), line([50.0, 0.0, 0.0]), rapid([50.0, 0.0, 20.0])]);
    assert_eq!(slot.len(), 2);
    let end = slot.iter().find(|w| w.center == [50.0, 0.0]).unwrap();
    assert!(end.runs_past(1.0, 0.1) && end.runs_past(0.1, 1.0) && !end.runs_past(-1.0, 0.1) && end.radius == 5.0);
    let start = slot.iter().find(|w| w.center == [0.0, 0.0]).unwrap();
    assert!(start.runs_past(-1.0, 0.1) && !start.runs_past(1.0, 0.1));
    // Once round (10, 0) at 20: a hole of 25 outside, a boss of 15 inside.
    let round = MoveKind::Arc { center: [10.0, 0.0, 0.0], normal: Z, ccw: true };
    let bore = found(vec![rapid([30.0, 0.0, 20.0]), rapid([30.0, 0.0, 0.0]), mv(round, [30.0, 0.0, 0.0], 500.0)]);
    let whole: Vec<_> = bore.iter().filter(|w| w.sweep > 6.2).map(|w| (w.hole, (w.radius * 1e3).round())).collect();
    assert_eq!(whole, [(true, 25_000.0), (false, 15_000.0)], "{bore:?}");
}

#[test]
fn a_lift_beside_a_wall_a_hair_out_of_line_reads_no_further_in_than_the_skin_and_that_hair() {
    // Up out of the end of a slot with 3 long flutes on a thinner shank: the levels over it end
    // `short` before it. Read to a quarter of a cell, .01 short was .11 over the skin.
    let mut thin = tool(ToolKind::FlatEndMill, 10.0, 0.0, 3.0, 40.0, 8.0);
    thin.shoulder_length = 40.0;
    let cell = 0.65;
    let skin = cell * std::f64::consts::FRAC_1_SQRT_2;
    for (short, real) in [(0.0, false), (0.01, false), (0.02, false), (0.15, true)] {
        let (mut over, mut sure) = (0, 0);
        for k in 0..20 {
            let (sn, cs) = (0.63 * f64::from(k)).sin_cos();
            let p = |y: f64, z: f64| [50.0 + 0.411 * f64::from(k) - y * sn, 20.0 + 0.0713 * f64::from(k % 5) + y * cs, z];
            let mut moves = vec![rapid(p(-90.0, 5.0))];
            for z in [-2.5, -5.0, -7.5] {
                moves.extend([rapid(p(-90.0, z)), line(p(-short, z)), line(p(-90.0, z))]);
            }
            moves.push(rapid(p(-90.0, 5.0)));
            let lift = named("lift", vec![rapid(p(-90.0, 5.0)), rapid(p(-90.0, -10.0)), line(p(0.0, -10.0)), rapid(p(0.0, 5.0))]);
            let ops = [(named("open", moves), thin.clone()), (lift, thin.clone())];
            let s = setup("op1", [0.0; 3], [1.0, 0.0, 0.0], Z, plate());
            let run = SetupRun { setup: &s, operations: ops.iter().map(|(toolpath, tool)| OperationRun { toolpath, tool }).collect() };
            let options = ProcessOptions { cell: Some(cell), model: StockModel::Conservative, ..ProcessOptions::default() };
            let p = process::run(&[run], &[], &options, &|| false).unwrap();
            let events = &p.operation("op1", "lift").unwrap().report.as_ref().unwrap().events;
            for by in events.iter().filter(|e| e.move_index == 3).filter_map(|e| e.aside).map(|a| a.by) {
                assert!(by <= skin + short + 0.006, "{k}, {short}: {by} over {skin}");
                over += usize::from(by > skin + 0.025);
            }
            sure += usize::from(closer_in(plate(), cell, &ops).iter().any(|(op, e)| op == "lift" && e.iter().any(|e| e.move_index == 3)));
        }
        assert_eq!((over > 0, sure), (real, if real { 20 } else { 0 }), "{short}: {over} over the skin");
    }
}

/// A lift out of the bottom of a slot with 3 long flutes on a thinner shank, where every level over
/// it went in twice, `apart` either side, the two cuts meeting `short` before the lift's edge.
fn lift_at_a_cusp(apart: f64, short: f64, k: u32) -> [Toolpath; 2] {
    let (sn, cs) = (0.21 * f64::from(k)).sin_cos();
    let p = |x: f64, y: f64, z: f64| [50.0 + 0.137 * f64::from(k) + x * cs - y * sn, 20.0 + 0.0713 * f64::from(k % 9) + x * sn + y * cs, z];
    let end = 5.0 - short - (25.0 - apart * apart).sqrt();
    let mut moves = vec![rapid(p(-apart, -90.0, 5.0))];
    for z in [-2.5, -5.0, -7.5] {
        let to = [(-apart, end), (-apart, -4.0), (apart, -4.0), (apart, end), (apart, -90.0)];
        moves.push(rapid(p(-apart, -90.0, z)));
        moves.extend(to.map(|(x, y)| line(p(x, y, z))));
    }
    moves.push(rapid(p(apart, -90.0, 5.0)));
    let lift = vec![rapid(p(0.0, -90.0, 5.0)), rapid(p(0.0, -90.0, -10.0)), line(p(0.0, 0.0, -10.0)), rapid(p(0.0, 0.0, 5.0))];
    [named("open", moves), named("lift", lift)]
}

#[test]
fn where_two_cuts_meet_at_a_lifts_edge_the_closer_look_says_whether_anything_is_there() {
    let mut thin = tool(ToolKind::FlatEndMill, 10.0, 0.0, 3.0, 40.0, 8.0);
    thin.shoulder_length = 40.0;
    let cell = 0.65;
    let skin = cell * std::f64::consts::FRAC_1_SQRT_2;
    let look = |setup: &Setup, earlier: &[SetupRun<'_>], ops: &[Toolpath; 2]| {
        let run = SetupRun { setup, operations: ops.iter().map(|toolpath| OperationRun { toolpath, tool: &thin }).collect() };
        let asked = std::iter::once(("lift".to_string(), std::collections::BTreeSet::from([3]))).collect();
        crate::sure_hits_at_rapids(&mut Earlier::new(earlier), &run, &[], cell, 0.025, &asked, &|| false).unwrap().unwrap()
    };
    let on = |stock| setup("op1", [0.0; 3], [1.0, 0.0, 0.0], Z, stock);
    let mut over = 0;
    for k in 0..60 {
        for short in [0.0, 0.2] {
            let ops = lift_at_a_cusp(4.0, short, k);
            let s = on(plate());
            let run = SetupRun { setup: &s, operations: ops.iter().map(|toolpath| OperationRun { toolpath, tool: &thin }).collect() };
            let options = ProcessOptions { cell: Some(cell), model: StockModel::Conservative, ..ProcessOptions::default() };
            let p = process::run(&[run], &[], &options, &|| false).unwrap();
            let events = &p.operation("op1", "lift").unwrap().report.as_ref().unwrap().events;
            let by = events.iter().filter(|e| e.move_index == 3).filter_map(|e| e.aside).map(|a| a.by).fold(0.0, f64::max);
            assert!(by <= 2.0 * skin || short > 0.0, "{k}: {by}");
            over += usize::from(short == 0.0 && by > skin + 0.025);
            let seen = look(&s, &[], &ops);
            assert!(seen.through.contains("lift") && seen.cell < 0.06, "{k}, {short}: {seen:?}");
            let hit = seen.hits.iter().any(|(op, e)| op == "lift" && e.iter().any(|e| e.move_index == 3));
            assert_eq!(hit, short > 0.0, "{k}, {short}: {seen:?}");
        }
    }
    assert!(over > 0, "the skin was never deeper at a cusp: this shows nothing");
    // A rib .010 in thick left between two slots, the lift's edge right through it.
    for k in 0..30 {
        let (sn, cs) = (0.21 * f64::from(k)).sin_cos();
        let p = |x: f64, y: f64, z: f64| [50.0 + 0.137 * f64::from(k) + x * cs - y * sn, 20.0 + 0.0713 * f64::from(k % 9) + x * sn + y * cs, z];
        let mut moves = vec![rapid(p(-90.0, 0.0, 5.0))];
        for y in [0.0, 10.254] {
            for z in [-2.5, -5.0, -7.5] {
                moves.extend([rapid(p(-90.0, y, z)), line(p(90.0, y, z)), rapid(p(90.0, y, 5.0)), rapid(p(-90.0, y, 5.0))]);
            }
        }
        let y = 0.254;
        let lift = vec![rapid(p(-90.0, y, 5.0)), rapid(p(-90.0, y, -10.0)), line(p(0.0, y, -10.0)), rapid(p(0.0, y, 5.0))];
        let seen = look(&on(plate()), &[], &[named("open", moves), named("lift", lift)]);
        let hit = seen.hits.iter().any(|(op, e)| op == "lift" && e.iter().any(|e| e.move_index == 3));
        assert!(hit && seen.cell < 0.06, "{k}: {seen:?}");
    }
    // Under a holder 4 in wide it still looks with the small cells: only the cutter's round is asked about.
    let mut held = thin.clone();
    held.holder = Some(Holder {
        description: "wide".into(),
        product_id: None,
        segments: vec![HolderSegment { height: 40.0, lower_diameter: 101.6, upper_diameter: 101.6 }],
    });
    for (short, real) in [(0.0, false), (0.2, true)] {
        let ops = lift_at_a_cusp(4.0, short, 0);
        let s = on(plate());
        let run = SetupRun { setup: &s, operations: ops.iter().map(|toolpath| OperationRun { toolpath, tool: &held }).collect() };
        let asked = std::iter::once(("lift".to_string(), std::collections::BTreeSet::from([3]))).collect();
        let seen = crate::sure_hits_at_rapids(&mut Earlier::new(&[]), &run, &[], cell, 0.025, &asked, &|| false).unwrap().unwrap();
        let hit = seen.hits.iter().any(|(op, e)| op == "lift" && e.iter().any(|e| e.move_index == 3));
        assert!(hit == real && seen.cell < 0.06 && seen.through.contains("lift"), "{short}: {seen:?}");
    }
    // Two lifts of a 50 mm cutter side by side, one look each: in one window the cells would be too wide.
    let wide = flat(50.0);
    let lifts = vec![
        rapid([20.0, 20.0, 5.0]),
        line([20.0, 20.0, -5.0]),
        rapid([20.0, 20.0, 5.0]),
        rapid([65.0, 20.0, 5.0]),
        line([65.0, 20.0, -5.0]),
        rapid([65.0, 20.0, 5.0]),
    ];
    let ops = [named("lift", lifts)];
    let s = on(SetupStockKind::Box { min: [-100.0, -100.0, -20.0], max: [200.0, 200.0, 0.0], tenon: None });
    let run = SetupRun { setup: &s, operations: ops.iter().map(|toolpath| OperationRun { toolpath, tool: &wide }).collect() };
    let asked = std::iter::once(("lift".to_string(), std::collections::BTreeSet::from([2, 5]))).collect();
    let seen = crate::sure_hits_at_rapids(&mut Earlier::new(&[]), &run, &[], cell, 0.025, &asked, &|| false).unwrap().unwrap();
    assert!(seen.hits.is_empty() && seen.through.contains("lift") && seen.cell < 0.06, "{seen:?}");
    // Where what may be gone counts as gone, or no cells are finer, nothing found says nothing.
    let ops = lift_at_a_cusp(4.0, 0.0, 0);
    let tenon = solidcraft_cam_model::Tenon { width: 20.0, height: 1.0, angle: 0.26, along: solidcraft_cam_model::StockAxis::X };
    let SetupStockKind::Box { min, max, .. } = plate() else { panic!() };
    assert!(look(&on(SetupStockKind::Box { min, max, tenon: Some(tenon) }), &[], &ops).through.is_empty());
    let first = on(plate());
    let before = [SetupRun { setup: &first, operations: Vec::new() }];
    let next = setup("op2", [0.0; 3], [1.0, 0.0, 0.0], Z, SetupStockKind::FromSetup { setup: "op1".into(), cuts: Vec::new(), tenon: None });
    assert!(look(&next, &before, &ops).through.is_empty());
}
