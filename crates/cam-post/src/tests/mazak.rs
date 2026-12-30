//! The Mazak post, tested like the Haas one: every expected word is worked out by hand from the
//! toolpath's own numbers (millimetres / 25.4; Eulerian angles from the plane's axes) and the
//! forms in Mazak's "Programming Data for Post Processors" (HA12PB0013E), never from another
//! product's output.

use super::*;
use crate::mazak::euler_angles;
use cad_values::Vec3;

/// A 3-axis mill on the Mazak post.
fn mill() -> Machine {
    let mut m = vf2();
    m.id = "mazak-3x".into();
    m.name = "Mazak VCN".into();
    m.post = "mazak-smooth".into();
    m
}

/// The shop's VC-Ez 16X as the post sees it: B and C on the table.
fn vcez() -> Machine {
    let mut m = umc();
    m.id = "vc-ez-16x".into();
    m.name = "Mazak VC-Ez 16X".into();
    m.post = "mazak-smooth".into();
    m.tcpc = false;
    m.dynamic_work_offset = false;
    m
}

/// The program and its warnings (George's go-through rule: the post never holds).
fn posted(machine: &Machine, paths: &[Toolpath], options: PostOptions, kin: Option<&dyn RotaryKinematics>) -> (String, Vec<crate::PostWarning>) {
    let s = setup(54);
    let t = tools();
    let job = PostJob {
        program_number: 1001,
        comment: "Test (part)".into(),
        machine,
        tools: &t,
        setups: vec![PostSetup { setup: &s, toolpaths: paths }],
        kinematics: kin,
        options,
        program_names: Vec::new(),
        part_file: None,
    };
    match crate::post_with_warnings(&job) {
        Ok(out) => out,
        Err(e) => panic!("post failed: {e}"),
    }
}

/// The reason a single toolpath was left out of the program: the comment stands in its place,
/// one left-out warning names it, and the program still opens and ends.
#[track_caller]
fn left_out(machine: &Machine, paths: &[Toolpath], options: PostOptions) -> String {
    let (text, warnings) = posted(machine, paths, options, Some(&TestTable));
    let gone: Vec<_> = warnings.iter().filter(|w| w.left_out).collect();
    assert_eq!(gone.len(), 1, "{text}\n{warnings:?}");
    let w = gone[0];
    // The comment is written whole, over as many comment lines as it takes.
    let op = comment_text(w.operation.as_deref().unwrap_or(""));
    let start = text.lines().position(|l| l.starts_with(&format!("({op} LEFT OUT:"))).unwrap_or(usize::MAX);
    let written: Vec<&str> = text.lines().skip(start).take_while(|l| l.starts_with('(')).map(|l| l.trim_matches(['(', ')'])).collect();
    let whole: Vec<String> = w.comment().split_whitespace().map(comment_text).collect();
    assert_eq!(written.join(" "), whole.join(" "), "{text}");
    assert!(written.iter().all(|l| l.chars().count() <= 60), "{text}");
    assert!(text.starts_with("O01001") && text.trim_end().ends_with("M30"), "{text}");
    w.text.clone()
}

/// The text of the one warning a program carries that is not a left-out one.
#[track_caller]
fn warned(machine: &Machine, paths: &[Toolpath], options: PostOptions, kin: Option<&dyn RotaryKinematics>) -> (String, String) {
    let (text, warnings) = posted(machine, paths, options, kin);
    assert!(warnings.iter().all(|w| !w.left_out), "{warnings:?}");
    assert_eq!(warnings.len(), 1, "{text}\n{warnings:?}");
    (text, warnings[0].text.clone())
}

fn contour() -> Toolpath {
    path(
        "Contour",
        "em",
        6000.0,
        vec![
            rapid(p(1.0, 2.0, 0.6)),
            rapid(p(1.0, 2.0, 0.1)),
            line(p(1.0, 2.0, -0.25), 10.0),
            line(p(3.0, 2.0, -0.25), 30.0),
            arc(p(4.0, 3.0, -0.25), p(3.0, 3.0, -0.25), UP, true, 30.0),
            rapid(p(4.0, 3.0, 0.6)),
        ],
    )
}

#[test]
fn a_contour_posts_a_whole_three_axis_mazak_program() {
    // Quarter arc from (3, 2) to (4, 3) about (3, 3), counter-clockwise: I = 3 - 3, J = 3 - 2.
    let text = run(&mill(), &[contour()]);
    let expected = "O01001 (TEST [PART])
(MAZAK VCN)
(T1 D=0.5 CR=0. - 1/2 FLAT EM)
G20
G00 G17 G40 G49 G64 G69 G80 G90 G94 G98
(OP10 - TOP)
G00 G53 Z0.

(CONTOUR)
T1 T0 M06
(1/2 FLAT EM)
G00 G90 G54 X1. Y2. S6000 M03
G43 H1 Z0.6 M08
Z0.1
G01 Z-0.25 F10.
X3. F30.
G03 X4. Y3. I0. J1.
G00 Z0.6

M09
M05
G00 G53 Z0.
M30
";
    assert_eq!(text, expected);
}

#[test]
fn the_tool_change_names_the_next_tool_to_make_ready() {
    // Mazak's form is T<tool> T<next> M06; T0 when nothing follows or staging is off.
    let drill = path("Drill", "drill", 3000.0, vec![cycle(p(1.0, 1.0, 0.0), DrillCycle::Drill { dwell_s: 0.0 }, 0.5, 0.1, 8.0)]);
    let text = run(&mill(), &[contour(), drill.clone()]);
    assert_block(&text, &["M09", "G00 G53 Z0.", "(DRILL)", "T2 T0 M06", "(#7 DRILL)"]);
    assert!(text.contains("\nT1 T2 M06\n"), "{text}");
    let options = PostOptions { prestage_next_tool: false, optional_stop: true, ..PostOptions::default() };
    let text = match run_with(&mill(), 54, &[contour(), drill], options, None) {
        Ok(t) => t,
        Err(e) => panic!("post failed: {e}"),
    };
    assert!(text.contains("\nT1 T0 M06\n"), "{text}");
    assert_block(&text, &["G00 G53 Z0.", "(DRILL)", "M01", "T2 T0 M06"]);
}

#[test]
fn drilling_cycles_post_once_and_repeat_with_xy_only() {
    let holes = |c: DrillCycle, ipm: f64| vec![cycle(p(1.0, 1.0, 0.0), c, 0.5, 0.1, ipm), cycle(p(2.0, 1.0, 0.0), c, 0.5, 0.1, ipm)];
    let text = run(&mill(), &[path("Drill", "drill", 3000.0, holes(DrillCycle::Drill { dwell_s: 0.0 }, 8.0))]);
    assert_block(&text, &["G00 G90 G54 X1. Y1. S3000 M03", "G43 H2 Z0.1 M08", "G98 G81 X1. Y1. Z-0.5 R0.1 F8.", "X2. Y1.", "G80", "M09"]);
    let text = run(&mill(), &[path("Peck", "drill", 3000.0, holes(DrillCycle::Peck { peck: 0.1 * IN }, 8.0))]);
    assert_block(&text, &["G98 G83 X1. Y1. Z-0.5 R0.1 Q0.1 F8.", "X2. Y1.", "G80"]);
    let text = run(&mill(), &[path("Break", "drill", 3000.0, holes(DrillCycle::ChipBreak { peck: 0.05 * IN }, 8.0))]);
    assert_block(&text, &["G98 G73 X1. Y1. Z-0.5 R0.1 Q0.05 F8.", "X2. Y1.", "G80"]);
    let text = run(&mill(), &[path("Ream", "drill", 3000.0, holes(DrillCycle::Bore { dwell_s: 0.0 }, 4.0))]);
    assert_block(&text, &["G98 G85 X1. Y1. Z-0.5 R0.1 F4.", "X2. Y1.", "G80"]);
    // A tap's F is its pitch on this machine: 1/4-20 is 1 / 20 = 0.05 in a turn, whatever the
    // spindle speed and whatever feed the move carries; rigid or floating, the block is the same.
    for rigid in [true, false] {
        let text = run(&mill(), &[path("Tap", "tap", 600.0, holes(DrillCycle::Tap { rigid }, 1.0))]);
        assert_block(&text, &["G43 H3 Z0.1 M08", "G98 G84 X1. Y1. Z-0.5 R0.1 F0.05", "X2. Y1.", "G80"]);
    }
    // A tap with no pitch of its own: the move's feed over the speed, 30 in/min / 600 rpm = 0.05.
    let mut t = tools();
    for tool in &mut t {
        tool.thread_pitch = None;
    }
    let tp = path("Tap", "tap", 600.0, holes(DrillCycle::Tap { rigid: true }, 30.0));
    let text = match run_setup(&mill(), &setup(54), &t, &[tp], PostOptions::default(), None) {
        Ok(t) => t,
        Err(e) => panic!("post failed: {e}"),
    };
    assert!(text.contains("\nG98 G84 X1. Y1. Z-0.5 R0.1 F0.05\n"), "{text}");
}

#[test]
fn eulerian_angles_come_from_the_planes_axes() {
    let euler = |x: [f64; 3], z: [f64; 3]| {
        let (x, z) = (Vec3::from(x), Vec3::from(z));
        let y = Vec3::new(z.y * x.z - z.z * x.y, z.z * x.x - z.x * x.z, z.x * x.y - z.y * x.x);
        match euler_angles(x, y, z) {
            Ok(a) => a.map(|v| (v * 1000.0).round() / 1000.0 + 0.0),
            Err(e) => panic!("{e}"),
        }
    };
    let h = 0.5f64.sqrt();
    // No turn at all.
    assert_eq!(euler([1.0, 0.0, 0.0], UP), [0.0, 0.0, 0.0]);
    // A turn about Z alone goes in the third angle: X toward +Y is K90.
    assert_eq!(euler([0.0, 1.0, 0.0], UP), [0.0, 0.0, 90.0]);
    // A turn about X alone: Z leans toward -Y. The second angle, nothing else.
    assert_eq!(euler([1.0, 0.0, 0.0], [0.0, -1.0, 0.0]), [0.0, 90.0, 0.0]);
    // The +X side face with the plane's X along +Y: 90 about Z brings X to +Y, then 90 about that X lays Z to +X.
    assert_eq!(euler([0.0, 1.0, 0.0], [1.0, 0.0, 0.0]), [90.0, 90.0, 0.0]);
    // The tool leaning 45 toward +X with the plane's X still in the XZ plane: 90 about Z, tilt 45
    // about the turned X (now +Y), then -90 about the tilted Z to bring X back.
    assert_eq!(euler([h, 0.0, -h], [h, 0.0, h]), [90.0, 45.0, -90.0]);
    // Upside down (Z straight down): tilt 180, the rest in the third angle. Rx(180) Rz(-90) sends X to +Y.
    assert_eq!(euler([1.0, 0.0, 0.0], [0.0, 0.0, -1.0]), [0.0, 180.0, 0.0]);
    assert_eq!(euler([0.0, 1.0, 0.0], [0.0, 0.0, -1.0]), [0.0, 180.0, -90.0]);
    // Axes that are not square to each other are refused, never rounded into a plane.
    assert!(euler_angles(Vec3::new(1.0, 0.0, 0.0), Vec3::new(0.0, 1.0, 0.0), Vec3::new(0.0, 0.6, 0.8)).is_err());
}

fn side_face() -> Toolpath {
    let mut side = path(
        "Side",
        "em",
        6000.0,
        vec![rapid(p(0.5, 0.25, 0.5)), line(p(0.5, 0.25, -0.1), 10.0), line(p(1.5, 0.25, -0.1), 20.0), rapid(p(1.5, 0.25, 0.5))],
    );
    // The +X face: origin (1, 0, 2) in, plane X along +Y, plane Z along +X.
    side.work_plane = Some((p(1.0, 0.0, 2.0), [0.0, 1.0, 0.0], [1.0, 0.0, 0.0]));
    side
}

#[test]
fn three_plus_two_names_the_plane_and_posts_the_toolpaths_own_coordinates() {
    let top = path("Top", "em", 6000.0, vec![rapid(p(0.0, 0.0, 1.0)), line(p(0.0, 0.0, 0.0), 10.0)]);
    let text = run(&vcez(), &[side_face(), top]);
    // G68.2 names the plane, G53.1 turns the table, and the points stay as the toolpath has them.
    // The next toolpath sends Z home, cancels the plane and squares the table.
    assert_block(
        &text,
        &[
            "(SIDE)",
            "T1 T0 M06",
            "(1/2 FLAT EM)",
            "G00 G90 G54",
            "G49",
            "G68.2 X1. Y0. Z2. I90. J90. K0.",
            "(EXPECT B-90. C0.)",
            "G53.1",
            "G00 X0.5 Y0.25 S6000 M03",
            "G43 H1 Z0.5 M08",
            "G01 Z-0.1 F10.",
            "X1.5 F20.",
            "G00 Z0.5",
            "(TOP)",
            "G00 G53 Z0.",
            "G69",
            "G00 G90 G54 B0. C0.",
            "G00 X0. Y0. S6000 M03",
            "G43 H1 Z1. M08",
            "G01 Z0. F10.",
            "M09",
            "M05",
            "G00 G53 Z0.",
            "G00 G90 B0. C0.",
            "M30",
        ],
    );
}

#[test]
fn a_program_that_ends_on_a_tilted_plane_cancels_it_before_going_home() {
    let text = run(&vcez(), &[side_face()]);
    assert_block(&text, &["G00 Z0.5", "M09", "M05", "G00 G53 Z0.", "G69", "G00 G90 B0. C0.", "M30"]);
    // Only the operator's comment stands between G68.2 and G53.1; G49 is before and G43 after.
    let lines: Vec<&str> = text.lines().collect();
    let at = |w: &str| lines.iter().position(|l| l.starts_with(w)).unwrap_or(usize::MAX);
    assert_eq!(at("G68.2") + 2, at("G53.1"));
    assert_eq!(at("G49") + 1, at("G68.2"));
    assert!(at("G53.1") < at("G43"));
}

#[test]
fn arcs_and_cycles_on_a_tilted_plane_stay_arcs_and_cycles() {
    let mut tp = path(
        "Side",
        "em",
        6000.0,
        vec![
            rapid(p(1.0, 0.0, 0.1)),
            line(p(1.0, 0.0, -0.1), 10.0),
            arc(p(0.0, 1.0, -0.1), p(0.0, 0.0, -0.1), UP, true, 20.0),
            rapid(p(0.0, 1.0, 0.1)),
            cycle(p(0.5, 0.5, 0.0), DrillCycle::Drill { dwell_s: 0.0 }, 0.25, 0.1, 8.0),
        ],
    );
    tp.work_plane = Some((p(0.0, 0.0, 0.0), [0.0, 1.0, 0.0], [1.0, 0.0, 0.0]));
    let text = run(&vcez(), &[tp]);
    // From (1, 0) to (0, 1) about (0, 0), counter-clockwise in the plane: I = 0 - 1, J = 0 - 0.
    assert_block(&text, &["G01 Z-0.1 F10.", "G03 X0. Y1. I-1. J0. F20.", "G00 Z0.1", "G98 G81 X0.5 Y0.5 Z-0.25 R0.1 F8.", "G80", "M09"]);
}

#[test]
fn a_flat_work_plane_is_moved_by_the_post_without_g68_2() {
    let mut tp = path("Shifted", "em", 6000.0, vec![rapid(p(0.0, 0.0, 0.5)), line(p(1.0, 0.0, 0.5), 10.0)]);
    // Origin (2, 3, 0) in, the plane's X along +Y: (1, 0) in the plane is (2, 4) in the work offset.
    tp.work_plane = Some((p(2.0, 3.0, 0.0), [0.0, 1.0, 0.0], UP));
    let text = run(&vcez(), &[tp]);
    assert_block(&text, &["G00 G90 G54 B0. C0.", "G00 X2. Y3. S6000 M03", "G43 H1 Z0.5 M08", "G01 Y4. F10."]);
    assert!(!text.contains("G68.2") && !text.contains("G53.1"), "{text}");
}

#[test]
fn additional_work_offsets_post_g54_1_p() {
    let tp = contour();
    let text = match run_with(&mill(), 1542, std::slice::from_ref(&tp), PostOptions::default(), None) {
        Ok(t) => t,
        Err(e) => panic!("post failed: {e}"),
    };
    assert!(text.contains("\nG00 G90 G54.1 P2 X1. Y2. S6000 M03\n"), "{text}");
    // The control has P1 to P300 (EIA manual 14-10), so every additional offset a setup can name posts.
    let text = match run_with(&mill(), 1589, &[tp], PostOptions::default(), None) {
        Ok(t) => t,
        Err(e) => panic!("post failed: {e}"),
    };
    assert!(text.contains(" G54.1 P49 "), "{text}");
}

#[test]
fn block_numbers_and_metric_follow_the_options() {
    let options = PostOptions { sequence_numbers: Some(10), units: Units::Millimetre, ..PostOptions::default() };
    let text = match run_with(&mill(), 54, &[contour()], options, None) {
        Ok(t) => t,
        Err(e) => panic!("post failed: {e}"),
    };
    assert_block(&text, &["N10 G21", "N20 G00 G17 G40 G49 G64 G69 G80 G90 G94 G98"]);
    // 1 in and 2 in are 25.4 mm and 50.8 mm; 10 in/min is 254 mm/min.
    assert!(text.contains(" G00 G90 G54 X25.4 Y50.8 S6000 M03\n"), "{text}");
    assert!(text.contains(" G01 Z-6.35 F254.\n"), "{text}");
}

#[test]
fn engraved_text_posts_the_strokes_and_a_serial_number_is_refused() {
    let strokes = vec![rapid(p(0.2, 0.3, 0.1)), line(p(0.2, 0.3, -0.005), 10.0), line(p(0.4, 0.3, -0.005), 15.0), rapid(p(0.4, 0.3, 0.1))];
    let mut m = engrave(text("I"), p(0.2, 0.3, 0.0), 0.25, 0.0, 0.005, 0.1, false);
    if let MoveKind::TextEngrave { strokes: s, .. } = &mut m.kind {
        *s = strokes;
    }
    let tp = path("Mark", "em", 6000.0, vec![rapid(p(0.2, 0.3, 0.1)), m]);
    let out = run(&mill(), &[tp]);
    assert_block(&out, &["G43 H1 Z0.1 M08", "G01 Z-0.005 F10.", "X0.4 F15.", "G00 Z0.1", "M09"]);
    assert!(!out.contains("G47"), "{out}");
    let serial = engrave(EngraveContent::SerialNumber { digits: 4 }, p(0.0, 0.0, 0.0), 0.25, 0.0, 0.005, 0.1, false);
    let why = left_out(&mill(), &[path("Serial", "em", 6000.0, vec![rapid(p(0.0, 0.0, 0.1)), serial])], PostOptions::default());
    assert!(why.contains("serial number"), "{why}");
    assert!(!crate::supports_text_engraving("mazak-smooth"));
}

#[test]
fn what_the_control_has_no_code_for_is_left_out_and_the_rest_is_posted() {
    // George's go-through rule: the post never holds the program. A toolpath with something the
    // control has no correct code for is left out with a comment in its place; the next one posts.
    let lean =
        Move { role: solidcraft_cam_model::MoveRole::Auto, kind: MoveKind::Linear, to: p(1.0, 0.0, 0.0), axis: [0.6, 0.0, 0.8], feed: 10.0 * IN };
    let swarf = path("Swarf", "em", 6000.0, vec![rapid(p(0.0, 0.0, 1.0)), lean]);
    let (text, warnings) = posted(&vcez(), &[swarf.clone(), contour()], PostOptions::default(), Some(&TestTable));
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].left_out && warnings[0].operation.as_deref() == Some("Swarf") && warnings[0].text.contains("G43.4"), "{warnings:?}");
    // The comment stands where the toolpath would have been; nothing of it (no tool change, no
    // approach) is left behind, and the contour after it posts whole.
    assert_block(
        &text,
        &[
            "G00 G17 G40 G49 G64 G69 G80 G90 G94 G98",
            "(OP10 - TOP)",
            "(SWARF LEFT OUT: THE TOOL AXIS CHANGES WITHIN THE TOOLPATH.)",
            "(THAT NEEDS TOOL TIP POINT CONTROL [G43.4], WHICH IS NOT)",
            "(CONFIRMED ON MACHINE `VC-EZ-16X`; THIS POST WRITES 3-AXIS)",
            "(AND 3+2 WORK ONLY)",
            "G00 G53 Z0.",
        ],
    );
    assert_block(&text, &["(CONTOUR)", "T1 T0 M06", "(1/2 FLAT EM)"]);
    assert_eq!(text.matches("M06").count(), 1, "{text}");
    // Boring with a dwell (G89 is not confirmed).
    let bore = cycle(p(1.0, 1.0, 0.0), DrillCycle::Bore { dwell_s: 0.5 }, 0.1, 0.1, 8.0);
    let why = left_out(&mill(), &[path("Bore", "drill", 3000.0, vec![bore])], PostOptions::default());
    assert!(why.contains("dwell") && why.contains("G89"), "{why}");
    // A tilted plane on a machine with no rotary axes.
    let why = left_out(&mill(), &[side_face()], PostOptions::default());
    assert!(why.contains("rotary"), "{why}");
}

#[test]
fn what_used_to_hold_the_program_is_now_a_warning_and_posts() {
    // Options this control has no code for are not used, and the program says nothing else.
    let smooth =
        PostOptions { smoothing: Some(ControlSmoothing { rough: 2, finish: 3, tolerance: Some(0.01), face: None }), ..PostOptions::default() };
    let (text, why) = warned(&mill(), &[contour()], smooth, Some(&TestTable));
    assert!(why.contains("G187") && text.contains("G01 Z-0.25"), "{why}");
    let park = PostOptions { park_at_end: ParkAtEnd::TableForward, ..PostOptions::default() };
    let (text, why) = warned(&mill(), &[contour()], park, Some(&TestTable));
    assert!(why.contains("parking the table") && !text.contains("G53 Y"), "{why}");
    let clamps = PostOptions { rotary_clamps: true, ..PostOptions::default() };
    let (text, why) = warned(&mill(), &[contour()], clamps, Some(&TestTable));
    assert!(why.contains("M10 to M13") && !text.contains("M10") && !text.contains("M11"), "{why}");
    let fast = PostOptions { fast_tool_change: true, ..PostOptions::default() };
    let (_, why) = warned(&mill(), &[contour()], fast, Some(&TestTable));
    assert!(why.contains("fast tool change"), "{why}");
    // An R plane below the hole's top: posted as programmed (R-0.1 under a top at 0), with a warning.
    let low = cycle(p(1.0, 1.0, 0.0), DrillCycle::Drill { dwell_s: 0.0 }, 0.5, -0.1, 8.0);
    let (text, why) = warned(
        &mill(),
        &[path("Drill", "drill", 3000.0, vec![low, cycle(p(2.0, 1.0, 0.0), DrillCycle::Drill { dwell_s: 0.0 }, 0.5, -0.1, 8.0)])],
        PostOptions::default(),
        None,
    );
    assert!(why.contains("R plane") && why.contains("-0.1") && text.contains(" R-0.1 "), "{why}\n{text}");
    // Over the spindle's top speed: S as programmed.
    let (text, why) = warned(&mill(), &[path("Fast", "em", 20_000.0, vec![rapid(p(0.0, 0.0, 1.0))])], PostOptions::default(), None);
    assert!(why.contains("rpm") && text.contains(" S20000 M03"), "{why}\n{text}");
    // A plane the table cannot turn to (the test table stops B at -120 degrees): posted, the
    // control alarms at G53.1 if it truly can't; no EXPECT comment.
    let mut under = side_face();
    under.work_plane = Some((p(0.0, 0.0, 0.0), [1.0, 0.0, 0.0], [0.0, 0.0, -1.0]));
    let (text, why) = warned(&vcez(), &[under], PostOptions::default(), Some(&TestTable));
    assert!(why.contains("reach") && text.contains("G53.1") && !text.contains("EXPECT"), "{why}\n{text}");
}

#[test]
fn a_toolpath_under_control_or_wear_comp_is_left_out_and_the_rest_posts() {
    // The toolpath of a Control/Wear/InverseWear op is the part's nominal path. This post writes
    // no G41/G42, so posting it would cut one tool radius into the part: it is left out.
    for comp in [Compensation::Control, Compensation::Wear, Compensation::InverseWear] {
        let mut s = setup(54);
        s.operations = vec![operation("Contour", comp), operation("Spot", Compensation::Computer)];
        let t = tools();
        let m = mill();
        let spot = path("Spot", "em", 3000.0, vec![rapid(p(2.0, 2.0, 1.0)), line(p(2.0, 2.0, -0.05), 10.0)]);
        let tp = [contour(), spot];
        let job = PostJob {
            program_number: 1001,
            comment: "Test".into(),
            machine: &m,
            tools: &t,
            setups: vec![PostSetup { setup: &s, toolpaths: &tp }],
            kinematics: None,
            options: PostOptions::default(),
            program_names: Vec::new(),
            part_file: None,
        };
        let (text, warnings) = crate::post_with_warnings(&job).unwrap_or_default();
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        let w = &warnings[0];
        assert!(w.left_out && w.operation.as_deref() == Some("Contour") && w.text.contains(&format!("{comp:?}")) && w.text.contains("G41"), "{w:?}");
        // The comment names the operation by its name ("Contour name"), the warning by its id.
        assert!(text.contains("(CONTOUR NAME LEFT OUT: "), "{text}");
        let code: Vec<&str> = text.lines().filter(|l| !l.starts_with('(')).collect();
        assert!(!text.contains("G01 Z-0.25") && !code.iter().any(|l| l.contains("G41") || l.contains("G42")), "{text}");
        assert!(text.contains("(SPOT NAME)") && text.contains("G01 Z-0.05") && text.contains("M30"), "{text}");
    }
}

#[test]
fn a_hand_loaded_tool_gets_its_own_mazak_program_without_a_tool_change() {
    let mut t = tools();
    let mut big = tool("big", 9, ToolKind::FaceMill, 4.0 * IN, "4IN FACE MILL");
    big.manual_tool_change = true;
    t.push(big);
    let face = |op: &str, id: &str| path(op, id, 1000.0, vec![rapid(p(0.0, 0.0, 1.0)), line(p(1.0, 0.0, 1.0), 10.0)]);
    let paths = [face("Rough", "em"), face("Face", "big")];
    let (m0, s0) = (mill(), setup(54));
    let job = PostJob {
        program_number: 1001,
        comment: "Plate".into(),
        machine: &m0,
        tools: &t,
        setups: vec![PostSetup { setup: &s0, toolpaths: &paths }],
        kinematics: None,
        options: PostOptions::default(),
        program_names: Vec::new(),
        part_file: None,
    };
    assert_eq!(plan_programs(&job).map(|p| p.len()), Ok(2));
    assert!(matches!(post(&job), Err(PostError::SeveralPrograms(2))));
    let programs = match post_programs(&job) {
        Ok(p) => p,
        Err(e) => panic!("post failed: {e}"),
    };
    let by_hand = programs.get(1).map(|p| p.text.as_str()).unwrap_or_default();
    assert_block(by_hand, &["G00 G53 Z0.", "(FACE)", "(PUT T1 AWAY, LOAD T9 BY HAND)", "(T9 IN THE SPINDLE - 4IN FACE MILL)"]);
    assert_block(by_hand, &["G00 G53 Z0.", "(REMOVE T9 FROM THE SPINDLE)", "(PUT T1 BACK BEFORE THE NEXT PROGRAM)", "M30"]);
    assert!(by_hand.starts_with("O01002 (PLATE - T9 BY HAND)\n") && !by_hand.contains("M06"), "{by_hand}");
}

#[test]
fn hostile_toolpaths_never_panic_on_the_mazak_post() {
    let junk = [f64::NAN, f64::INFINITY, -f64::INFINITY, 0.0, -1.0, 1.0e300, -1.0e-300, 1.0];
    for (i, &v) in junk.iter().enumerate() {
        let w = junk.get((i + 3) % junk.len()).copied().unwrap_or(0.0);
        for c in [DrillCycle::Drill { dwell_s: v }, DrillCycle::Peck { peck: v }, DrillCycle::ChipBreak { peck: w }, DrillCycle::Tap { rigid: false }]
        {
            let mut text_move = engrave(text("A"), [v, w, 0.0], v, w, v, w, v > 0.0);
            if let MoveKind::TextEngrave { strokes, .. } = &mut text_move.kind {
                strokes.push(Move { role: solidcraft_cam_model::MoveRole::Auto, kind: MoveKind::Linear, to: [w, v, w], axis: UP, feed: v });
            }
            let moves = vec![
                section("x", v > 0.0),
                Move { role: solidcraft_cam_model::MoveRole::Auto, kind: MoveKind::Rapid, to: [v, w, v], axis: [0.0, 0.0, 1.0], feed: v },
                Move {
                    role: solidcraft_cam_model::MoveRole::Auto,
                    kind: MoveKind::Arc { center: [w, v, 0.0], normal: [v, w, v], ccw: v > 0.0 },
                    to: [v, 0.0, w],
                    axis: UP,
                    feed: w,
                },
                Move {
                    role: solidcraft_cam_model::MoveRole::Auto,
                    kind: MoveKind::Cycle { cycle: c, depth: v, retract: w },
                    to: [w, w, w],
                    axis: UP,
                    feed: v,
                },
                text_move,
                Move { role: solidcraft_cam_model::MoveRole::Auto, kind: MoveKind::Linear, to: [1.0, 2.0, 3.0], axis: [v, 0.0, w], feed: w },
            ];
            for plane in [None, Some(([v, 0.0, 0.0], [w, 1.0, 0.0], [v, w, 1.0])), Some(([0.0; 3], [w, 1.0, v], [1.0, v, w]))] {
                let mut tp = path("Junk", "tap", if i % 2 == 0 { v } else { 500.0 }, moves.clone());
                tp.work_plane = plane;
                let options = PostOptions { max_arc_sweep: Some(v), chord_tolerance: w, ..PostOptions::default() };
                for m in [mill(), vcez()] {
                    let _ = run_with(&m, 54, std::slice::from_ref(&tp), options.clone(), Some(&TestTable));
                    let _ = run_with(&m, 54, std::slice::from_ref(&tp), PostOptions::default(), None);
                }
            }
        }
    }
}

#[test]
fn every_tilted_plane_cancels_tool_length_first_and_calls_it_again_after() {
    // Two side faces with one tool: no tool change between, so the first's G43 H1 is still on
    // when the second plane is named. Mazak's sample has G49 before G68.2 and G43 after G53.1.
    let mut second = side_face();
    second.operation = "Other side".into();
    // The -X face: plane X along -Y, plane Z along -X. -90 about Z brings X to -Y, then 90 about that X lays Z to -X.
    second.work_plane = Some((p(-1.0, 0.0, 2.0), [0.0, -1.0, 0.0], [-1.0, 0.0, 0.0]));
    let text = run(&vcez(), &[side_face(), second]);
    assert_block(
        &text,
        &[
            "G00 Z0.5",
            "(OTHER SIDE)",
            "G00 G53 Z0.",
            "G69",
            "G00 G90 G54",
            "G49",
            "G68.2 X-1. Y0. Z2. I-90. J90. K0.",
            // The test table: C = -atan2(0, -1) = -180, B = -atan2(1, 0) = -90.
            "(EXPECT B-90. C-180.)",
            "G53.1",
            "G00 X0.5 Y0.25 S6000 M03",
            "G43 H1 Z0.5 M08",
        ],
    );
    assert_eq!(text.matches("\nG49\n").count(), 2, "{text}");
    assert_eq!(text.matches("\nG43 H1 ").count(), 2, "{text}");
}

#[test]
fn a_compound_plane_posts_both_angles_and_the_turn_the_kinematics_expects() {
    // I30 then J30: R = Rz(30) Rx(30).
    // Plane X = Rz(30) (1, 0, 0) = (cos 30, sin 30, 0).
    // Plane Z = Rz(30) (0, -sin 30, cos 30) = (sin 30 sin 30, -cos 30 sin 30, cos 30) = (0.25, -0.43301, 0.86603).
    // The test table then gives C = -atan2(-0.43301, 0.25) = 60 and B = -acos(0.86603) = -30 degrees.
    // Read the other way round (the J turn first, about the fixed X), the tool would lean along -Y
    // and C would read 90: the comment tells the two apart.
    let r3 = 3f64.sqrt();
    let mut tp = path("Compound", "em", 6000.0, vec![rapid(p(0.0, 0.0, 0.5)), line(p(0.0, 0.0, -0.1), 10.0)]);
    tp.work_plane = Some(([0.0; 3], [r3 / 2.0, 0.5, 0.0], [0.25, -r3 / 4.0, r3 / 2.0]));
    let text = run(&vcez(), &[tp]);
    assert_block(&text, &["G49", "G68.2 X0. Y0. Z0. I30. J30. K0.", "(EXPECT B-30. C60.)", "G53.1", "G00 X0. Y0. S6000 M03"]);
}

#[test]
fn a_tilted_plane_without_the_machines_kinematics_posts_without_the_expect_comment() {
    // The control solves B and C itself; without kinematics the post cannot say which to expect
    // or check the reach, so it says so in a warning and posts the plane.
    let (text, why) = warned(&vcez(), &[side_face()], PostOptions::default(), None);
    assert!(why.contains("kinematics") && why.contains("vc-ez-16x"), "{why}");
    assert_block(&text, &["G49", "G68.2 X1. Y0. Z2. I90. J90. K0.", "G53.1"]);
    assert!(!text.contains("EXPECT"), "{text}");
    // 3-axis and flat-plane work needs none, and carries no warning.
    let (_, warnings) = posted(&vcez(), &[contour()], PostOptions::default(), None);
    assert!(warnings.is_empty(), "{warnings:?}");
}

#[test]
fn through_spindle_coolant_is_m51_and_the_table_is_square_before_a_tool_change() {
    let mut through = path("Drill", "drill", 3000.0, vec![cycle(p(1.0, 1.0, 0.0), DrillCycle::Drill { dwell_s: 0.0 }, 0.5, 0.1, 8.0)]);
    through.coolant = Coolant::ThroughTool;
    // After a side face with T1, the change to T2: coolant off, Z home, plane off, table to zero, then the change.
    let text = run(&vcez(), &[side_face(), through]);
    assert_block(&text, &["G00 Z0.5", "M09", "G00 G53 Z0.", "G69", "G00 G90 B0. C0.", "(DRILL)", "T2 T0 M06"]);
    assert_block(&text, &["G43 H2 Z0.1 M51", "G98 G81 X1. Y1. Z-0.5 R0.1 F8.", "G80", "M09", "M05"]);
    // No % line anywhere: the O line opens the program and M30 ends it.
    assert!(text.starts_with("O01001 (TEST [PART])\n") && text.ends_with("\nM30\n") && !text.contains('%'), "{text}");
}

/// The shop's VC-Ez: its programs send X to machine X-27. for clearance.
fn vcez_with_park() -> Machine {
    let mut m = vcez();
    m.tool_change_position = Some([-27.0 * IN, 0.0, 0.0]);
    m
}

#[test]
fn the_clearance_move_comes_before_a_tool_change_and_before_the_table_turns() {
    // Top with T1, the side face with T1, then a drill (T2) on top. X goes to machine X-27.
    // (-685.8 mm / 25.4) once Z is home: before the first tool change, before the table tilts,
    // and before the second tool change, where the table also turns back square. The flat
    // toolpath that starts square gets no move of its own.
    let top = path("Top", "em", 6000.0, vec![rapid(p(0.0, 0.0, 1.0)), line(p(0.0, 0.0, 0.0), 10.0)]);
    let drill = path("Drill", "drill", 3000.0, vec![cycle(p(1.0, 1.0, 0.0), DrillCycle::Drill { dwell_s: 0.0 }, 0.5, 0.1, 8.0)]);
    let paths = [top.clone(), side_face(), drill];
    let text = run(&vcez_with_park(), &paths);
    assert_block(&text, &["G00 G53 Z0.", "G00 G53 X-27.", "G00 G90 B0. C0.", "(TOP)", "T1 T2 M06"]);
    assert_block(&text, &["(TOP)", "T1 T2 M06", "(1/2 FLAT EM)", "G00 G90 G54 B0. C0.", "G00 X0. Y0. S6000 M03"]);
    assert_block(&text, &["(SIDE)", "G00 G53 Z0.", "G00 G53 X-27.", "G00 G90 G54", "G49", "G68.2 X1. Y0. Z2. I90. J90. K0."]);
    assert_block(&text, &["G00 G53 Z0.", "G69", "G00 G53 X-27.", "G00 G90 B0. C0.", "(DRILL)", "T2 T0 M06"]);
    assert_eq!(text.matches("G53 X").count(), 3, "{text}");

    // Coming back from a tilted plane with the same tool, the table turns: the move comes first.
    let text = run(&vcez_with_park(), &[side_face(), top.clone()]);
    assert_block(&text, &["(TOP)", "G00 G53 Z0.", "G69", "G00 G53 X-27.", "G00 G90 G54 B0. C0."]);
    // A program that ends tilted turns the table back at the end.
    let text = run(&vcez_with_park(), &[side_face()]);
    assert_block(&text, &["M05", "G00 G53 Z0.", "G69", "G00 G53 X-27.", "G00 G90 B0. C0.", "M30"]);
    // Metric programs carry the same place in millimetres.
    let options = PostOptions { units: Units::Millimetre, ..PostOptions::default() };
    let text = match run_with(&vcez_with_park(), 54, &[top], options, Some(&TestTable)) {
        Ok(t) => t,
        Err(e) => panic!("post failed: {e}"),
    };
    assert_block(&text, &["G00 G53 Z0.", "G00 G53 X-685.8", "G00 G90 B0. C0."]);
}

#[test]
fn the_clearance_move_can_be_turned_off_and_needs_a_position() {
    let top = path("Top", "em", 6000.0, vec![rapid(p(0.0, 0.0, 1.0)), line(p(0.0, 0.0, 0.0), 10.0)]);
    let paths = [top, side_face()];
    let on = run(&vcez_with_park(), &paths);
    assert!(on.contains("G53 X"), "{on}");
    // Off: the same program without those blocks, and nothing else changes.
    let options = PostOptions { clearance_park: false, ..PostOptions::default() };
    let off = match run_with(&vcez_with_park(), 54, &paths, options, Some(&TestTable)) {
        Ok(t) => t,
        Err(e) => panic!("post failed: {e}"),
    };
    assert!(!off.contains("G53 X"), "{off}");
    assert_eq!(on.replace("G00 G53 X-27.\n", ""), off);
    // A machine that names no position gets no move, on or off.
    assert_eq!(run(&vcez(), &paths), off);
    // On is the default, and a file saved before the option existed reads as on.
    assert!(PostOptions::default().clearance_park);
}

#[test]
fn cutter_compensation_is_left_out_on_the_mazak_until_it_is_written() {
    // A compensation span (marker before a straight lead-in, cancel after the lead-out).
    let mk =
        |side| Move { role: solidcraft_cam_model::MoveRole::Auto, kind: MoveKind::Compensation { side }, to: [0.0; 3], axis: [0.0; 3], feed: 0.0 };
    let moves = vec![
        rapid(p(-0.5, 0.0, 0.1)),
        line(p(-0.5, 0.0, -0.1), 10.0),
        mk(Some(solidcraft_cam_model::CompSide::Left)),
        line(p(0.0, 0.0, -0.1), 10.0),
        line(p(1.0, 0.0, -0.1), 10.0),
        mk(None),
        line(p(1.0, -0.5, -0.1), 10.0),
    ];
    let why = left_out(&mill(), &[path("Finish", "em", 6000.0, moves)], PostOptions::default());
    assert!(why.contains("G41/G42"), "{why}");
    // A Control profile beside the centre path, with no markers: refused the same way.
    let mut profiled = contour();
    profiled.control_profile = Some(profiled.moves.clone());
    let why = left_out(&mill(), &[profiled], PostOptions::default());
    assert!(why.contains("G41/G42"), "{why}");
}

#[test]
fn coolants_post_the_codes_in_mazaks_m_code_list() {
    // Operating manual M-code list (proshop-project #25): M132 through-spindle air, M50 air
    // blast, M07 mist, each on the G43 block; one M09 turns it off. No note in the program: M132
    // is in the manual.
    for (coolant, code) in [(Coolant::AirThroughTool, "M132"), (Coolant::Air, "M50"), (Coolant::Mist, "M07")] {
        let mut a = contour();
        a.coolant = coolant;
        let text = run(&mill(), &[a]);
        assert_block(&text, &[&format!("G43 H1 Z0.6 {code}"), "Z0.1"]);
        assert_block(&text, &["G00 Z0.6", "M09", "M05"]);
        assert!(!text.contains("M08") && !text.contains("PROVED") && !text.contains("SINGLE BLOCK"), "{text}");
    }
}

#[test]
fn a_drilling_dwell_posts_g82_with_p_in_whole_milliseconds() {
    // EIA manual 8-1 and 13-2-13: P is thousandths of a second with no decimal point.
    // 0.5 s = P500; 0.0304 s rounds to P30; 0.25 s = P250.
    let spot = |s: f64| {
        path(
            "Spot",
            "drill",
            3000.0,
            vec![
                cycle(p(1.0, 1.0, 0.0), DrillCycle::Drill { dwell_s: s }, 0.1, 0.1, 8.0),
                cycle(p(2.0, 1.0, 0.0), DrillCycle::Drill { dwell_s: s }, 0.1, 0.1, 8.0),
            ],
        )
    };
    let text = run(&mill(), &[spot(0.5)]);
    assert_block(&text, &["G98 G82 X1. Y1. Z-0.1 R0.1 P500 F8.", "X2. Y1.", "G80"]);
    assert!(run(&mill(), &[spot(0.0304)]).contains(" P30 F8."));
    assert!(run(&mill(), &[spot(0.25)]).contains(" P250 F8."));
    // Under half a thousandth there is nothing to dwell: a plain G81, never P0.
    let text = run(&mill(), &[spot(0.0004)]);
    assert!(text.contains("G98 G81 X1. Y1. Z-0.1 R0.1 F8.") && !text.contains(" P"), "{text}");
    // Longer than the P word holds (99999999 ms) is left out, not cut short.
    let why = left_out(&mill(), &[spot(1.0e6)], PostOptions::default());
    assert!(why.contains("dwell"), "{why}");
}

#[test]
fn smoothing_wraps_finishing_sections_in_g61_1_and_g64() {
    // proshop-project #25: the shop's programs turn geometry compensation on with G61.1 and back
    // to cutting mode with G64, in pairs. A rough section, then a finish section, in one toolpath;
    // then a second toolpath whose finish section is named before its first move.
    let mut a = contour();
    a.moves.insert(0, section("Rough", false));
    a.moves.insert(4, section("Finish", true));
    let mut b = contour();
    b.operation = "Contour 2".into();
    b.moves.insert(0, section("Finish 2", true));
    let options = PostOptions { smoothing: Some(ControlSmoothing { rough: 2, finish: 3, tolerance: None, face: None }), ..PostOptions::default() };
    let text = match run_with(&mill(), 54, &[a.clone(), b.clone()], options, None) {
        Ok(t) => t,
        Err(e) => panic!("post failed: {e}"),
    };
    // First toolpath: nothing before the rough moves; G61.1 at the finish section; G64 at its end.
    assert_block(&text, &["G43 H1 Z0.6 M08", "Z0.1", "G01 Z-0.25 F10.", "(FINISH)", "G61.1", "X3. F30.", "G03 X4. Y3. I0. J1.", "G00 Z0.6", "G64"]);
    // Second: on straight after the approach, off at the end, before the program's M09.
    assert_block(&text, &["G43 H1 Z0.6 M08", "G61.1", "Z0.1"]);
    assert_block(&text, &["G00 Z0.6", "G64", "M09", "M05"]);
    assert_eq!(text.matches("G61.1\n").count(), 2, "{text}");
    assert_eq!(text.matches("G64\n").count(), 2, "{text}");
    // Without the option nothing is written, whatever the sections say.
    let text = run(&mill(), &[a, b]);
    assert!(!text.contains("G61.1") && !text.contains("\nG64\n"), "{text}");
}

#[test]
fn probing_is_refused_on_the_mazak_until_its_cycles_are_cited() {
    use solidcraft_cam_model::{ProbeAxis, ProbeCycle};
    let moves = vec![
        rapid(p(1.0, 1.0, 1.0)),
        guarded(p(1.0, 1.0, 0.4)),
        probe_at(p(1.0, 1.0, 0.4), ProbeCycle::Surface { axis: ProbeAxis::Z, target: 0.0 }),
        rapid(p(1.0, 1.0, 1.0)),
    ];
    let r = run_setup(&mill(), &setup(54), &probe_tools(), &[probe_path("Probe top", moves)], PostOptions::default(), Some(&TestTable));
    assert!(matches!(&r, Err(PostError::Toolpath(op, why)) if op == "Probe top" && why.contains("move 2 is a probe move")), "{r:?}");
}

/// The Mazak post leaves the probe out, so nothing warns about a correction it doesn't make.
#[test]
fn a_probe_that_corrects_a_tool_is_only_left_out_on_the_mazak() {
    use solidcraft_cam_model::{ProbeCycle, ProbeUpdate};
    let update = ProbeUpdate::ToolOffset { tool: "em".into(), null_band: 0.0, limit: 0.254 };
    let moves =
        vec![rapid(p(2.0, 1.0, 1.0)), probe_updating(p(2.0, 1.0, -0.25), ProbeCycle::Bore { diameter: 19.05 }, update), rapid(p(2.0, 1.0, 1.0))];
    let mill = mill();
    let setup = setup(54);
    let tools = probe_tools();
    let paths = [contour(), probe_path("Check bore", moves)];
    let job = PostJob {
        program_number: 1001,
        comment: "Plate".into(),
        machine: &mill,
        tools: &tools,
        setups: vec![PostSetup { setup: &setup, toolpaths: &paths }],
        kinematics: None,
        options: PostOptions::default(),
        program_names: Vec::new(),
        part_file: None,
    };
    let programs = post_programs(&job).unwrap_or_else(|e| panic!("{e}"));
    let warnings: Vec<&str> = programs.iter().flat_map(|p| &p.warnings).map(|w| w.text.as_str()).collect();
    assert!(warnings.iter().any(|w| w.contains("probe")), "{warnings:?}");
    assert!(!warnings.iter().any(|w| w.contains("corrects T")), "{warnings:?}");
}

/// As on the Haas ([`super::a_tool_renumbered_without_its_offsets_is_posted_with_a_red_line`]),
/// for the length offset alone: this post writes no D.
#[test]
fn a_tool_renumbered_without_its_length_offset_is_posted_with_a_red_line() {
    let mut t = tools();
    t[0].number = 9;
    t[0].length_offset = 5;
    t[0].diameter_offset = 5;
    let cut = path("Contour", "em", 5000.0, vec![rapid(p(0.0, 0.0, 1.0)), line(p(0.0, 0.0, -0.1), 20.0), rapid(p(0.0, 0.0, 1.0))]);
    let run =
        |t: &[Tool]| run_warned(&mill(), &setup(54), t, std::slice::from_ref(&cut), PostOptions::default(), None).unwrap_or_else(|e| panic!("{e}"));
    let (text, warnings) = run(&t);
    assert_eq!(words_of(&text, 'H', "G43"), [5.0], "{text}");
    assert_eq!(warnings.iter().map(|w| w.text.as_str()).collect::<Vec<_>>(), ["T9 (1/2 FLAT EM) runs with H5: H5 is not T9's own offset"]);
    assert!(text.contains("(WARNING: T9 [1/2 FLAT EM] RUNS WITH H5: H5 IS NOT T9'S OWN)\n(OFFSET)"), "{text}");
    // D alone differs, and this post writes none: nothing is said.
    t[0].length_offset = 9;
    assert!(run(&t).1.is_empty() && run(&tools()).1.is_empty());
}

#[test]
fn g17_is_back_before_anything_that_follows_an_upright_arc_on_the_mazak() {
    use solidcraft_cam_model::ManualAction;
    let hole = |c| cycle(p(1.0, 1.0, 0.0), c, 0.5, 0.1, 10.0);
    let paths = [
        upright("Round A"),
        path("Drill", "drill", 3000.0, vec![hole(DrillCycle::Drill { dwell_s: 0.0 })]),
        upright("Round B"),
        path("Tap", "tap", 500.0, vec![hole(DrillCycle::Tap { rigid: true })]),
    ];
    let (text, warnings) = posted(&mill(), &paths, PostOptions::default(), None);
    assert!(warnings.iter().all(|w| !w.left_out), "{warnings:?}");
    assert_order(&text, &["(ROUND A)", "G18 G03", "(DRILL)", "T2 ", "G17", "G43", "G98 G81"]);
    assert_order(&text, &["(ROUND B)", "G18 G03", "(TAP)", "T3 ", "G17", "G43", "G98 G84"]);
    assert_eq!(g17s(&text), 2, "{text}");
    // Inside one operation.
    let mut moves = upright("x").moves;
    moves.push(hole(DrillCycle::Drill { dwell_s: 0.0 }));
    let (text, _) = posted(&mill(), &[path("Mixed", "em", 5000.0, moves)], PostOptions::default(), None);
    assert_order(&text, &["G18 G03", "G17", "G98 G81"]);
    // Typed lines run in G17, and the arc after the safe-start line writes its plane again.
    let typed = manual_nc("Typed", ManualAction::PassThrough { lines: vec!["G00 X1.".into()] });
    let (text, _) = posted(&mill(), &[upright("Round A"), typed, upright("Round B")], PostOptions::default(), None);
    assert_order(&text, &["G18 G03", "G17", "(MANUAL NC", "G00 X1.", "G00 G17 G40", "G18 G03"]);
}

/// As on the Haas: a tool typed lines call is in the list, and the change after them stops.
#[test]
fn a_tool_typed_lines_call_is_listed_and_the_next_tool_change_stops() {
    use solidcraft_cam_model::ManualAction;
    let typed = manual_nc("Probe", ManualAction::PassThrough { lines: vec!["T3 T0 M06".into()] });
    let (text, _) = posted(
        &mill(),
        &[typed, path("Face", "em", 5000.0, upright("x").moves)],
        PostOptions { optional_stop: true, ..PostOptions::default() },
        None,
    );
    assert_order(&text, &["(T1 ", "(T3 ", "(MANUAL NC", "T3 T0 M06", "M01", "T1 T0 M06"]);
}

/// As on the Haas: a program started at a tool never cuts at the feed that ran last.
#[test]
fn the_first_cut_of_every_toolpath_has_its_feed_on_the_mazak() {
    let moves = || vec![rapid(p(0.0, 0.0, 1.0)), line(p(1.0, 0.0, 1.0), 10.0)];
    let drill = path("Drill", "drill", 3000.0, vec![cycle(p(1.0, 1.0, 0.0), DrillCycle::Drill { dwell_s: 0.0 }, 0.5, 0.1, 10.0)]);
    let paths = [path("Face", "em", 5000.0, moves()), path("Contour", "em", 5000.0, moves()), drill, path("Finish", "em", 5000.0, moves())];
    let text = run(&mill(), &paths);
    assert_eq!(starts_with_their_feed(&text), 4, "{text}");
}
