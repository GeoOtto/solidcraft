//! Posts tested on toolpaths whose output is worked out by hand: every expected word below comes
//! from the toolpath's own numbers (millimetres / 25.4, degrees from the test kinematics' closed
//! form) and the rules in Haas's mill programming manual, never from another product's output.

use std::collections::BTreeMap;

use solidcraft_cam_model::{
    Axis, AxisKind, Compensation, Coolant, DrillCycle, EngraveContent, Machine, Move, MoveKind, Operation, OperationKind, Passes, RotaryLimits,
    Setup, Stock, Strategy, Tool, ToolKind, Toolpath, Wcs, WorkOffset,
};

use crate::format::{comment_text, num};
use crate::{
    ControlSmoothing, ParkAtEnd, Piece, PostError, PostJob, PostOptions, PostSetup, RotaryKinematics, Units, plan_programs, post, post_programs,
};

const IN: f64 = 25.4;
const UP: [f64; 3] = [0.0, 0.0, 1.0];

fn axis(address: char, kind: AxisKind, direction: [f64; 3]) -> Axis {
    Axis { address, kind, direction, pivot: [0.0; 3], limits: RotaryLimits { min: None, max: None }, model: None, near_limit: None }
}

fn vf2() -> Machine {
    Machine {
        id: "vf2ss".into(),
        name: "Haas VF-2SS".into(),
        post: "haas-ngc".into(),
        head_axes: vec![],
        table_axes: vec![
            axis('X', AxisKind::Linear, [1.0, 0.0, 0.0]),
            axis('Y', AxisKind::Linear, [0.0, 1.0, 0.0]),
            axis('Z', AxisKind::Linear, [0.0, 0.0, 1.0]),
        ],
        max_spindle_rpm: 12_000.0,
        max_feed: 1000.0 * IN,
        rapid_feed: 1400.0 * IN,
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
        tool_setter: Some(true),
        timing: Default::default(),
        table: None,
    }
}

fn umc() -> Machine {
    let mut m = vf2();
    m.id = "umc750".into();
    m.name = "Haas UMC-750".into();
    m.table_axes.push(axis('B', AxisKind::Rotary, [0.0, 1.0, 0.0]));
    m.table_axes.push(axis('C', AxisKind::Rotary, [0.0, 0.0, 1.0]));
    m.tcpc = true;
    m.dynamic_work_offset = true;
    m
}

/// A B/C table for the tests: C turns the part about Z, then B tilts it about Y. In closed form,
/// for a unit axis (ax, ay, az): C = -atan2(ay, ax), B = -atan2(hypot(ax, ay), az), and a point
/// turns by R_y(B) R_z(C).
struct TestTable;

impl RotaryKinematics for TestTable {
    fn solve(&self, a: [f64; 3], previous: Option<&[f64]>) -> Result<Vec<f64>, String> {
        let rho = a[0].hypot(a[1]);
        let c = if rho < 1.0e-12 { previous.and_then(|p| p.get(1).copied()).unwrap_or(0.0) } else { -a[1].atan2(a[0]) };
        let b = -rho.atan2(a[2]);
        if b < -120f64.to_radians() {
            return Err("B would pass -120 degrees".into());
        }
        Ok(vec![b, c])
    }
    fn table_rotate(&self, angles: &[f64], v: [f64; 3]) -> [f64; 3] {
        let b = angles.first().copied().unwrap_or(0.0);
        let c = angles.get(1).copied().unwrap_or(0.0);
        let (x, y, z) = (v[0] * c.cos() - v[1] * c.sin(), v[0] * c.sin() + v[1] * c.cos(), v[2]);
        [x * b.cos() + z * b.sin(), y, -x * b.sin() + z * b.cos()]
    }
}

fn tool(id: &str, number: u32, kind: ToolKind, diameter: f64, description: &str) -> Tool {
    Tool {
        id: id.into(),
        number,
        length_offset: number,
        diameter_offset: number,
        kind,
        description: description.into(),
        vendor: None,
        product_id: None,
        diameter,
        corner_radius: 0.0,
        tip_angle: None,
        flute_length: 25.4,
        shoulder_length: 25.4,
        body_length: 38.1,
        overall_length: 76.2,
        shaft_diameter: diameter,
        flutes: 3,
        thread_pitch: None,
        thread_teeth: None,
        centre_cutting: None,
        profile_angle: None,
        tip_diameter: None,
        manual_tool_change: false,
        neck_diameter: None,
        shaft: Vec::new(),
        taper_angle: None,
        material: None,
        coolant: Coolant::Flood,
        holder: None,
        presets: vec![],
        extra: BTreeMap::new(),
        source: None,
    }
}

fn tools() -> Vec<Tool> {
    let mut tap = tool("tap", 3, ToolKind::Tap, 6.35, "1/4-20 TAP");
    tap.thread_pitch = Some(IN / 20.0);
    vec![tool("em", 1, ToolKind::FlatEndMill, 0.5 * IN, "1/2 FLAT EM"), tool("drill", 2, ToolKind::Drill, 0.201 * IN, "#7 DRILL"), tap]
}

/// A test's work offset: 54 to 59 (and any other small number, to test a refusal) as G54-G59,
/// 1541 and up as extended P1 and up.
fn offset_of(n: u32) -> WorkOffset {
    if n > 1540 {
        WorkOffset::Extended { p: u8::try_from(n - 1540).unwrap_or(u8::MAX) }
    } else {
        WorkOffset::Standard { number: u8::try_from(n).unwrap_or(u8::MAX) }
    }
}

fn setup(offset: u32) -> Setup {
    let offset = offset_of(offset);
    Setup {
        fixture_avoid: None,
        id: "s1".into(),
        name: "Top".into(),
        op_number: Some(10),
        machine: None,
        wcs: Wcs { origin: [0.0; 3], x_axis: [1.0, 0.0, 0.0], z_axis: UP, offset },
        stock: Stock::Box { min: [0.0; 3], max: [IN; 3], tenon: None },
        stock_rule: None,
        fixture_bodies: vec![],
        zero_from: None,
        made_by: None,
        offset_place: None,
        run_on: Vec::new(),
        run_order: Default::default(),
        workholding: vec![],
        fixture_links: vec![],
        stock_piece: None,
        stock_typed: None,
        copy_of: None,
        findings: vec![],
        part_bodies: vec![],
        operations: vec![],
        material: None,
        material_text: None,
    }
}

/// A point in inches.
fn p(x: f64, y: f64, z: f64) -> [f64; 3] {
    [x * IN, y * IN, z * IN]
}
fn rapid(to: [f64; 3]) -> Move {
    Move { role: solidcraft_cam_model::MoveRole::Auto, kind: MoveKind::Rapid, to, axis: UP, feed: 0.0 }
}
fn line(to: [f64; 3], ipm: f64) -> Move {
    Move { role: solidcraft_cam_model::MoveRole::Auto, kind: MoveKind::Linear, to, axis: UP, feed: ipm * IN }
}
fn arc(to: [f64; 3], center: [f64; 3], normal: [f64; 3], ccw: bool, ipm: f64) -> Move {
    Move { role: solidcraft_cam_model::MoveRole::Auto, kind: MoveKind::Arc { center, normal, ccw }, to, axis: UP, feed: ipm * IN }
}
/// A hole `depth_in` deep below `to`, its R plane at Z `r_in` (absolute, the toolpath's frame).
fn cycle(to: [f64; 3], cycle: DrillCycle, depth_in: f64, r_in: f64, ipm: f64) -> Move {
    Move {
        role: solidcraft_cam_model::MoveRole::Auto,
        kind: MoveKind::Cycle { cycle, depth: depth_in * IN, retract: r_in * IN },
        to,
        axis: UP,
        feed: ipm * IN,
    }
}
fn section(name: &str, finishing: bool) -> Move {
    Move {
        role: solidcraft_cam_model::MoveRole::Auto,
        kind: MoveKind::Section { name: name.into(), finishing },
        to: [0.0; 3],
        axis: [0.0; 3],
        feed: 0.0,
    }
}
fn path(op: &str, tool: &str, rpm: f64, moves: Vec<Move>) -> Toolpath {
    Toolpath {
        operation: op.into(),
        tool: tool.into(),
        spindle_rpm: rpm,
        coolant: Coolant::Flood,
        work_plane: None,
        moves,
        findings: vec![],
        control_profile: None,
    }
}

fn run_with(
    machine: &Machine,
    offset: u32,
    paths: &[Toolpath],
    options: PostOptions,
    kin: Option<&dyn RotaryKinematics>,
) -> Result<String, PostError> {
    run_setup(machine, &setup(offset), &tools(), paths, options, kin)
}

fn run_setup(
    machine: &Machine,
    s: &Setup,
    t: &[Tool],
    paths: &[Toolpath],
    options: PostOptions,
    kin: Option<&dyn RotaryKinematics>,
) -> Result<String, PostError> {
    run_warned(machine, s, t, paths, options, kin).and_then(|(text, warnings)| match warnings.into_iter().find(|w| w.left_out) {
        // A left-out operation reads as that operation's refusal here; tests of the program
        // around it use run_warned.
        Some(w) => Err(PostError::Toolpath(w.operation.unwrap_or_default(), w.text)),
        None => Ok(text),
    })
}

fn run_warned(
    machine: &Machine,
    s: &Setup,
    t: &[Tool],
    paths: &[Toolpath],
    options: PostOptions,
    kin: Option<&dyn RotaryKinematics>,
) -> Result<(String, Vec<crate::PostWarning>), PostError> {
    crate::post_with_warnings(&PostJob {
        program_number: 1001,
        comment: "Test (part)".into(),
        machine,
        tools: t,
        setups: vec![PostSetup { setup: s, toolpaths: paths }],
        kinematics: kin,
        options,
        program_names: Vec::new(),
        part_file: None,
    })
}

fn run(machine: &Machine, paths: &[Toolpath]) -> String {
    match run_with(machine, 54, paths, PostOptions::default(), Some(&TestTable)) {
        Ok(s) => s,
        Err(e) => panic!("post failed: {e}"),
    }
}

/// `expected` stands in `text` as consecutive lines, but for the empty ones that only set it apart.
#[track_caller]
fn assert_block(text: &str, expected: &[&str]) {
    let lines: Vec<&str> = text.lines().filter(|l| !l.is_empty()).collect();
    let found = lines.windows(expected.len()).any(|w| w == expected);
    assert!(found, "expected these lines together:\n{}\n\nin:\n{text}", expected.join("\n"));
}

#[test]
fn numbers_always_carry_a_decimal_point_and_never_a_negative_zero() {
    assert_eq!(num(1.5, 4), "1.5");
    assert_eq!(num(2.0, 4), "2.");
    assert_eq!(num(0.0, 4), "0.");
    assert_eq!(num(-0.00001, 4), "0.");
    assert_eq!(num(-0.0625, 4), "-0.0625");
    assert_eq!(num(0.12345, 4), "0.1235");
    assert_eq!(num(-90.0, 3), "-90.");
    assert_eq!(comment_text("Pocket (rough)\n op"), "POCKET [ROUGH] OP");
}

#[test]
fn a_contour_posts_a_whole_three_axis_program() {
    let moves = vec![
        rapid(p(0.0, 0.0, 1.0)),
        rapid(p(0.0, 0.0, 0.1)),
        line(p(0.0, 0.0, -0.1), 10.0),
        line(p(1.0, 0.0, -0.1), 20.0),
        // A quarter turn counter-clockwise about (1, 1): from straight below the centre to its right.
        arc(p(2.0, 1.0, -0.1), p(1.0, 1.0, -0.1), UP, true, 20.0),
        rapid(p(2.0, 1.0, 1.0)),
    ];
    let text = run(&vf2(), &[path("Contour", "em", 5000.0, moves)]);
    let expected = "%
O01001 (TEST [PART])
(HAAS VF-2SS)
(T1 D=0.5 CR=0. - ZMIN=-0.1 - 1/2 FLAT EM)
G20
G00 G17 G40 G49 G80 G90 G94 G98
(OP10 - TOP)
G00 G53 Z0.

(CONTOUR)
T1 M06
(1/2 FLAT EM)
G00 G90 G54 X0. Y0. S5000 M03
G43 H1 Z1. M08
Z0.1
G01 Z-0.1 F10.
X1. F20.
G03 X2. Y1. I0. J1.
G00 Z1.

M09
M05
G00 G53 Z0.
M30

%
";
    assert_eq!(text, expected);
}

#[test]
fn a_tool_on_several_work_offsets_lists_its_lowest_z_in_each() {
    // Z in G54 says nothing of Z in G55: one ZMIN per offset (Vera, #428).
    let cut = |name: &str, z: f64| path(name, "em", 5000.0, vec![rapid(p(0.0, 0.0, 1.0)), line(p(0.0, 0.0, z), 10.0), line(p(1.0, 0.0, z), 20.0)]);
    let (a, b, c) = ([cut("Vise 1", -0.5)], [cut("Vise 2", -0.3)], [cut("Vise 2 finish", -0.35)]);
    let (m, one, mut two) = (vf2(), setup(54), setup(55));
    two.name = "Vise 2".into();
    let mut three = setup(55);
    three.name = "Vise 2 again".into();
    let t = tools();
    let job = |setups| PostJob {
        program_number: 1,
        comment: "ZMIN".into(),
        machine: &m,
        tools: &t,
        setups,
        kinematics: None,
        options: PostOptions::default(),
        program_names: Vec::new(),
        part_file: None,
    };
    let text = post(&job(vec![
        PostSetup { setup: &one, toolpaths: &a },
        PostSetup { setup: &two, toolpaths: &b },
        PostSetup { setup: &three, toolpaths: &c },
    ]))
    .unwrap_or_default();
    assert_block(&text, &["(T1 D=0.5 CR=0. - ZMIN=-0.5 G54, -0.35 G55 - 1/2 FLAT EM)"]);
    // One offset: as before.
    let text = post(&job(vec![PostSetup { setup: &two, toolpaths: &b }, PostSetup { setup: &three, toolpaths: &c }])).unwrap_or_default();
    assert_block(&text, &["(T1 D=0.5 CR=0. - ZMIN=-0.35 - 1/2 FLAT EM)"]);
}

#[test]
fn an_upright_arc_lists_the_lowest_z_it_cuts() {
    // Simone, 2026-12-23: a smoothed 3D pass, a shallow arc 100 in in radius, listed ZMIN=-100.
    let zmin = |from: [f64; 3], to: [f64; 3], center: [f64; 3], ccw: bool| {
        let moves = vec![rapid(p(from[0], from[1], 1.0)), line(from, 10.0), arc(to, center, [0.0, 1.0, 0.0], ccw, 20.0)];
        let text = run(&vf2(), &[path("Pass", "em", 5000.0, moves)]);
        text.lines().find(|l| l.starts_with("(T1 ")).and_then(|l| l.split("ZMIN=").nth(1)).and_then(|l| l.split(' ').next()).map(str::to_string)
    };
    // Center 100 in up, from the bottom of the circle to 1 in along it, either way: the bottom.
    let rise = 100.0 - (100.0_f64 * 100.0 - 1.0).sqrt();
    let c = p(0.0, 0.0, 99.5);
    for ccw in [true, false] {
        let x = if ccw { -1.0 } else { 1.0 };
        assert_eq!(zmin(p(0.0, 0.0, -0.5), p(x, 0.0, -0.5 + rise), c, ccw).as_deref(), Some("-0.5"), "ccw {ccw}");
        // Across the bottom: below both ends.
        assert_eq!(zmin(p(-x, 0.0, -0.5 + rise), p(x, 0.0, -0.5 + rise), c, ccw).as_deref(), Some("-0.5"), "across, ccw {ccw}");
    }
    // Over the top of a hump (center below): the lower end, not the bottom of the circle.
    assert_eq!(zmin(p(-1.0, 0.0, -0.5), p(1.0, 0.0, -0.5), p(0.0, 0.0, -0.5), true).as_deref(), Some("-0.5"));
}

#[test]
fn air_through_the_tool_turns_on_and_off_where_flood_does() {
    // George, 2026-12-06: through-tool air blast is M73 on, M74 off on the shop's Haas mills.
    let mut blast = path("Blast", "em", 5000.0, vec![rapid(p(0.0, 0.0, 1.0)), line(p(1.0, 0.0, 1.0), 10.0)]);
    blast.coolant = Coolant::AirThroughTool;
    let text = run(&vf2(), &[blast]);
    assert_block(&text, &["G00 G90 G54 X0. Y0. S5000 M03", "G43 H1 Z1. M73"]);
    assert_block(&text, &["M74", "M05"]);
    assert!(!text.contains("M08") && !text.contains("M09"), "{text}");
}

#[test]
fn arcs_pick_their_plane_and_direction_from_the_normal() {
    let moves = vec![
        rapid(p(0.0, 0.0, 0.0)),
        // Half turns in ZX about +Y (G18) and about -Y, then in YZ about +X (G19).
        arc(p(2.0, 0.0, 0.0), p(1.0, 0.0, 0.0), [0.0, 1.0, 0.0], true, 10.0),
        arc(p(0.0, 0.0, 0.0), p(1.0, 0.0, 0.0), [0.0, -1.0, 0.0], true, 10.0),
        arc(p(0.0, 2.0, 0.0), p(0.0, 1.0, 0.0), [1.0, 0.0, 0.0], false, 10.0),
        // One clockwise helical turn about the origin in XY, dropping 0.1.
        rapid(p(1.0, 0.0, 0.0)),
        arc(p(1.0, 0.0, -0.1), p(0.0, 0.0, 0.0), UP, false, 10.0),
    ];
    let text = run(&vf2(), &[path("Arcs", "em", 5000.0, moves)]);
    assert_block(&text, &["G18 G03 X2. I1. K0. F10.", "G02 X0. I-1. K0."]);
    assert_block(&text, &["G19 G02 Y2. J1. K0."]);
    assert_block(&text, &["G00 X1. Y0.", "G17 G02 Z-0.1 I-1. J0."]);
}

/// An operation that ends on an arc about Y, so with G18 in force.
fn upright(op: &str) -> Toolpath {
    path(op, "em", 5000.0, vec![rapid(p(0.0, 0.0, 0.0)), arc(p(2.0, 0.0, 0.0), p(1.0, 0.0, 0.0), [0.0, 1.0, 0.0], true, 10.0)])
}

/// Where the lines starting with each of `starts` are, one after the other.
#[track_caller]
fn assert_order(text: &str, starts: &[&str]) {
    let mut lines = text.lines();
    for s in starts {
        assert!(lines.any(|l| l.starts_with(s)), "no `{s}` where it should be in {starts:?}:\n{text}");
    }
}

fn g17s(text: &str) -> usize {
    text.lines().filter(|l| *l == "G17").count()
}

#[test]
fn g17_is_back_before_anything_that_follows_an_upright_arc() {
    use solidcraft_cam_model::{AngleUse, ManualAction};
    let hole = |c| cycle(p(1.0, 1.0, 0.0), c, 0.5, 0.1, 10.0);
    let paths = [
        upright("Round A"),
        angle_probe("Probe angle", 2.0, AngleUse::CheckOnly),
        upright("Round B"),
        path("Tap", "tap", 500.0, vec![hole(DrillCycle::Tap { rigid: true })]),
        upright("Round C"),
        face("Same tool"),
    ];
    let (text, warnings) = run_warned(&vf2(), &setup(54), &probe_tools(), &paths, PostOptions::default(), None).unwrap_or_default();
    assert!(warnings.iter().all(|w| !w.left_out), "{warnings:?}");
    // After the tool change, so a restart at the tool runs it too.
    assert_order(&text, &["(ROUND A)", "G18 G03", "T24 M06", "G17", "G43", "G65 P9832", "G65 P9843"]);
    assert_order(&text, &["(ROUND B)", "G18 G03", "(TAP)", "T3 M06", "G17", "G43", "G98 G84"]);
    assert_order(&text, &["(ROUND C)", "G18 G03", "(SAME TOOL)", "G17", "G43", "G01"]);
    assert_eq!(g17s(&text), 3, "{text}");
    let names: Vec<&str> = paths.iter().map(|t| t.operation.as_str()).collect();
    let read = crate::haas::read_back(&text, &vf2(), &names);
    assert!(!format!("{:?}", read.findings).contains("G17"), "{:?}", read.findings);
    // With G17 taken out, the reader says so of the probe's macros, the tap and no other line.
    let read = crate::haas::read_back(&text.replace("G17\n", "\n"), &vf2(), &names);
    let said = format!("{:?}", read.findings);
    assert!(said.contains("a macro call with G18") && said.contains("a canned cycle with G18"), "{said}");

    // G68 goes on in G17, and the plane may not change while it is on (Haas G68 page): the
    // upright arc after it is cut as short lines.
    let drill = path("Drill", "drill", 3000.0, vec![hole(DrillCycle::Drill { dwell_s: 0.0 })]);
    let paths = [upright("Round A"), angle_probe("Probe angle", 2.0, AngleUse::Rotate), drill, upright("Round B")];
    let (text, _) = run_warned(&vf2(), &setup(54), &probe_tools(), &paths, PostOptions::default(), None).unwrap_or_default();
    assert_order(&text, &["(ROUND A)", "G18 G03", "G17", "G65 P9843", "(DRILL)", "G68", "G98 G81", "(ROUND B)", "G01 X", "G69"]);
    assert_eq!((g17s(&text), text.matches("G18").count()), (1, 1), "{text}");
    let after = text.split("(ROUND B)").nth(1).unwrap_or_default();
    // Every line's end is on the arc: 1.000 radius about X1. Z0.
    let word = |l: &str, a: char| l.split(' ').find_map(|w| w.strip_prefix(a)).and_then(|w| w.parse::<f64>().ok());
    let ends: Vec<(f64, f64)> = after.lines().filter_map(|l| Some((word(l, 'X')?, word(l, 'Z')?))).collect();
    assert!(ends.len() > 20, "{after}");
    assert!(ends.iter().all(|(x, z)| (((x - 1.0).powi(2) + z * z).sqrt() - 1.0).abs() < 0.0002), "{after}");

    // Inside one operation: before a cycle, and before engraved text.
    let mut moves = upright("x").moves;
    moves.push(hole(DrillCycle::Drill { dwell_s: 0.0 }));
    let text = run(&vf2(), &[path("Mixed", "em", 5000.0, moves)]);
    assert_order(&text, &["G18 G03", "G17", "G98 G81"]);
    assert_eq!(g17s(&text), 1, "{text}");
    let mut moves = upright("x").moves;
    moves.push(engrave(self::text("A"), p(0.0, 0.0, 0.0), 0.125, 0.0, 0.004, 0.1, false));
    let text = run(&vf2(), &[path("Mixed", "em", 5000.0, moves)]);
    assert_order(&text, &["G18 G03", "G17", "G47"]);

    // Before typed lines; the arc after them writes its own plane again.
    let typed = manual_nc("Typed", ManualAction::PassThrough { lines: vec!["G04 P1.".into()] });
    let text = run(&vf2(), &[upright("Round A"), typed, upright("Round B")]);
    assert_order(&text, &["G18 G03", "G17", "(MANUAL NC", "G04 P1.", "G00 G17 G40", "G18 G03"]);
}

#[test]
fn a_program_that_ends_on_an_upright_arc_is_left_in_g17() {
    for post in ["haas-ngc", "mazak-smooth"] {
        let mut m = vf2();
        m.post = post.into();
        let text = run(&m, &[upright("Round A")]);
        assert_order(&text, &["G18 G03", "G17", "M30"]);
        assert!(text.contains("\nG17\nM30\n"), "{post}:\n{text}");
    }
}

#[test]
fn a_hand_loaded_tools_program_after_an_upright_arc_starts_in_g17() {
    let mut t = tools();
    let mut big = tool("big", 9, ToolKind::FaceMill, 4.0 * IN, "4IN FACE MILL");
    big.manual_tool_change = true;
    t.push(big);
    let paths =
        [upright("Round A"), path("Big face", "big", 1000.0, vec![rapid(p(0.0, 0.0, 1.0)), line(p(1.0, 0.0, 1.0), 10.0)]), upright("Round B")];
    for post in ["haas-ngc", "mazak-smooth"] {
        let (mut m, s) = (vf2(), setup(54));
        m.post = post.into();
        let job = PostJob {
            program_number: 1,
            comment: "SPLIT".into(),
            machine: &m,
            tools: &t,
            setups: vec![PostSetup { setup: &s, toolpaths: &paths }],
            kinematics: None,
            options: PostOptions::default(),
            program_names: Vec::new(),
            part_file: None,
        };
        let programs = post_programs(&job).unwrap_or_default();
        assert_eq!(programs.len(), 3, "{post}");
        for q in &programs {
            assert_order(&q.text, &["G00 G17 G40"]);
        }
        assert_order(&programs[2].text, &["G00 G17 G40", "G18 G03"]);
    }
}

#[test]
fn an_arc_split_by_sweep_posts_one_block_per_quarter() {
    let moves = vec![rapid(p(1.0, 0.0, 0.0)), arc(p(1.0, 0.0, 0.0), p(0.0, 0.0, 0.0), UP, true, 10.0)];
    let options = PostOptions { max_arc_sweep: Some(std::f64::consts::FRAC_PI_2), ..PostOptions::default() };
    let text = run_with(&vf2(), 54, &[path("Circle", "em", 5000.0, moves)], options, None).unwrap_or_default();
    assert_block(&text, &["G03 X0. Y1. I-1. J0. F10.", "G03 X-1. Y0. I0. J-1.", "G03 X0. Y-1. I1. J0.", "G03 X1. Y0. I0. J1."]);
}

#[test]
fn an_arc_off_the_main_planes_becomes_lines_within_the_tolerance() {
    // A half turn of radius 1" about a normal tilted 45 degrees between Y and Z.
    let s = std::f64::consts::FRAC_1_SQRT_2;
    let moves = vec![rapid(p(1.0, 0.0, 0.0)), arc(p(-1.0, 0.0, 0.0), [0.0; 3], [0.0, s, s], true, 10.0)];
    let options = PostOptions { units: Units::Millimetre, ..PostOptions::default() };
    let text = run_with(&vf2(), 54, &[path("Tilted", "em", 5000.0, moves)], options, None).unwrap_or_default();
    assert!(!text.contains("G02") && !text.contains("G03"), "{text}");
    // 25.4 mm radius, 0.002 mm chords: 2 acos(1 - 0.002 / 25.4) is the largest step.
    let step = 2.0 * (1.0 - 0.002 / IN).acos();
    let lines = text.lines().filter(|l| l.starts_with('X') || l.starts_with("G01")).count();
    assert_eq!(lines, (std::f64::consts::PI / step).ceil() as usize, "{text}");
}

#[test]
fn drilling_cycles_post_once_and_repeat_with_xy_only() {
    let peck = DrillCycle::Peck { peck: 0.1 * IN };
    let drill = vec![cycle(p(0.0, 0.0, 0.0), peck, 0.5, 0.1, 5.0), cycle(p(1.0, 0.0, 0.0), peck, 0.5, 0.1, 5.0)];
    let tap = vec![cycle(p(0.0, 0.0, 0.0), DrillCycle::Tap { rigid: true }, 0.4, 0.2, 1.0)];
    let text = run(&vf2(), &[path("Drill", "drill", 2000.0, drill), path("Tap", "tap", 500.0, tap)]);
    assert_block(
        &text,
        &[
            "(DRILL)",
            "T2 M06",
            "(#7 DRILL)",
            "G00 G90 G54 X0. Y0. S2000 M03",
            "G43 H2 Z0.1 M08",
            // The next tool is staged after the length offset, as the shop's programs do.
            "T3",
            "G98 G83 X0. Y0. Z-0.5 R0.1 Q0.1 F5.",
            "X1. Y0.",
            "G80",
            "M09",
            // The spindle stops before Z goes home, as the shop's programs write it.
            "M05",
            "G00 G53 Z0.",
            "(TAP)",
            "T3 M06",
        ],
    );
    // 20 threads per inch at 500 rpm: 0.05" x 500 = 25 inches a minute.
    assert_block(&text, &["G43 H3 Z0.2 M08", "G98 G84 X0. Y0. Z-0.4 R0.2 F25."]);
}

#[test]
fn three_plus_two_turns_the_table_then_invokes_dwo_and_posts_turned_coordinates() {
    // The part's +X side face: plane Z along WCS +X, plane X along WCS +Y, origin 1" out, 0.5"
    // down. A point (x, y, z) on the table at B-90 C0 sits at (-z, y, x), so the hole's top at
    // WCS (1, 0, -0.5) posts at X0.5 Y0. Z1., its bottom 0.25" in at Z0.75, R at plane Z 0.1 at Z1.1.
    let mut tp = path("Side hole", "drill", 3000.0, vec![cycle([0.0; 3], DrillCycle::Drill { dwell_s: 0.0 }, 0.25, 0.1, 5.0)]);
    tp.work_plane = Some((p(1.0, 0.0, -0.5), [0.0, 1.0, 0.0], [1.0, 0.0, 0.0]));
    let text = run(&umc(), &[tp]);
    assert_block(
        &text,
        &[
            "(SIDE HOLE)",
            "T2 M06",
            "(#7 DRILL)",
            "G00 G90 G54 B-90. C0.",
            "G254",
            "X0.5 Y0. S3000 M03",
            "G43 H2 Z1.1 M08",
            "G98 G81 X0.5 Y0. Z0.75 R1.1 F5.",
            "G80",
            "M09",
            "M05",
            "G255",
            "G00 G53 Z0.",
            "G00 G90 B0. C0.",
            "M30",
        ],
    );
}

#[test]
fn a_three_axis_toolpath_on_the_umc_sets_the_rotaries_to_zero_without_dwo() {
    let text = run(&umc(), &[path("Face", "em", 5000.0, vec![rapid(p(0.0, 0.0, 1.0)), line(p(1.0, 0.0, 1.0), 30.0)])]);
    assert_block(&text, &["G00 G90 G54 B0. C0.", "X0. Y0. S5000 M03", "G43 H1 Z1. M08", "G01 X1. F30."]);
    assert!(!text.contains("G254"), "{text}");
}

#[test]
fn five_axis_moves_post_tool_tip_positions_under_tcpc() {
    let s = std::f64::consts::FRAC_1_SQRT_2;
    let tilt_x = [s, 0.0, s]; // B-45 C0
    let tilt_y = [0.0, s, s]; // B-45 C-90
    let moves = vec![
        rapid(p(0.0, 0.0, 2.0)),
        Move { role: solidcraft_cam_model::MoveRole::Auto, kind: MoveKind::Rapid, to: p(0.0, 0.0, 1.0), axis: tilt_x, feed: 0.0 },
        Move { role: solidcraft_cam_model::MoveRole::Auto, kind: MoveKind::Linear, to: p(0.5, 0.0, 1.0), axis: tilt_x, feed: 10.0 * IN },
        Move { role: solidcraft_cam_model::MoveRole::Auto, kind: MoveKind::Linear, to: p(0.5, 0.0, 0.5), axis: tilt_y, feed: 10.0 * IN },
        Move { role: solidcraft_cam_model::MoveRole::Auto, kind: MoveKind::Rapid, to: p(0.5, 0.0, 2.0), axis: tilt_y, feed: 0.0 },
    ];
    let text = run(&umc(), &[path("Swarf", "em", 8000.0, moves)]);
    assert_block(
        &text,
        &[
            "(SWARF)",
            "T1 M06",
            "(1/2 FLAT EM)",
            "G00 G90 G54 B0. C0.",
            "X0. Y0. S8000 M03",
            "G234 H1",
            "G00 X0. Y0. Z2. M08",
            // A rapid that turns a rotary is a feed move at the machine's top feed (1000 ipm).
            "G01 Z1. B-45. F1000.",
            "X0.5 F10.",
            "Z0.5 C-90.",
            // Haas: no rapids under TCPC; a straight line at top feed instead.
            "Z2. F1000.",
            "G49",
            "G00 G53 Z0.",
            "M09",
            "M05",
            "G00 G90 B0. C0.",
            "M30",
        ],
    );
}

#[test]
fn smoothing_and_block_numbers_follow_the_options() {
    let moves =
        vec![section("Rough", false), rapid(p(0.0, 0.0, 0.1)), line(p(1.0, 0.0, 0.1), 20.0), section("Finish", true), line(p(2.0, 0.0, 0.1), 20.0)];
    let options = PostOptions {
        sequence_numbers: Some(10),
        smoothing: Some(ControlSmoothing { rough: 2, finish: 3, tolerance: None, face: None }),
        ..PostOptions::default()
    };
    let text = run_with(&vf2(), 1543, &[path("Face", "em", 5000.0, moves)], options, None).unwrap_or_default();
    assert_block(&text, &["N10 G20", "N20 G00 G17 G40 G49 G80 G90 G94 G98", "(OP10 - TOP)", "N30 G00 G53 Z0.", "(FACE)", "N40 T1 M06"]);
    assert_block(&text, &["N50 G00 G90 G154 P3 X0. Y0. S5000 M03", "N60 G187 P2", "N70 G43 H1 Z0.1 M08"]);
    assert_block(&text, &["(FINISH)", "N90 G187 P3", "N100 X2."]);
}

#[test]
fn inch_feeds_are_written_to_thousandths() {
    // As the shop's programs write them (F38.197, F13.333).
    let moves = vec![rapid(p(0.0, 0.0, 1.0)), line(p(0.0, 0.0, 0.5), 13.333), line(p(1.0, 0.0, 0.5), 38.197)];
    let text = run(&vf2(), &[path("Face", "em", 5000.0, moves)]);
    assert_block(&text, &["G01 Z0.5 F13.333", "X1. F38.197"]);
}

#[test]
fn metric_output_writes_millimetres() {
    let options = PostOptions { units: Units::Millimetre, ..PostOptions::default() };
    let moves = vec![
        rapid([0.0, 0.0, 10.0]),
        Move { role: solidcraft_cam_model::MoveRole::Auto, kind: MoveKind::Linear, to: [12.5, 0.0, 10.0], axis: UP, feed: 500.0 },
    ];
    let text = run_with(&vf2(), 55, &[path("Face", "em", 5000.0, moves)], options, None).unwrap_or_default();
    assert_block(&text, &["G21"]);
    assert_block(&text, &["G00 G90 G55 X0. Y0. S5000 M03", "G43 H1 Z10. M08", "G01 X12.5 F500."]);
}

#[test]
fn what_the_machine_cannot_do_is_refused_with_its_reason() {
    let ok = || vec![rapid(p(0.0, 0.0, 1.0)), line(p(1.0, 0.0, 1.0), 10.0)];
    let err = |m: &Machine, tp: Toolpath, kin: Option<&dyn RotaryKinematics>| {
        run_with(m, 54, &[tp], PostOptions::default(), kin).err().map(|e| e.to_string()).unwrap_or_default()
    };
    let mut mist = path("Mist", "em", 5000.0, ok());
    mist.coolant = Coolant::Mist;
    assert!(err(&vf2(), mist, None).contains("no mist"));
    // Over the machine's top speed posts as asked, with a warning (George, 2026-12-08).
    let (fast, warnings) =
        run_warned(&vf2(), &setup(54), &tools(), &[path("Fast", "em", 15000.0, ok())], PostOptions::default(), None).unwrap_or_default();
    assert!(fast.contains("S15000 M03"), "{fast}");
    assert!(matches!(&warnings[..], [w] if !w.left_out && w.text.contains("above the machine's 12000")), "{warnings:?}");
    assert!(err(&vf2(), path("Missing", "nope", 5000.0, ok()), None).contains("not in the job's tools"));
    assert!(err(&vf2(), path("Plunge", "em", 5000.0, vec![line(p(0.0, 0.0, 0.0), 10.0)]), None).contains("start with a rapid"));
    let tilted = vec![
        rapid(p(0.0, 0.0, 1.0)),
        Move { role: solidcraft_cam_model::MoveRole::Auto, kind: MoveKind::Linear, to: p(1.0, 0.0, 1.0), axis: [1.0, 0.0, 0.0], feed: 10.0 },
    ];
    assert!(err(&vf2(), path("Tilt", "em", 5000.0, tilted.clone()), None).contains("no tool center point control"));
    assert!(err(&umc(), path("Tilt", "em", 5000.0, tilted.clone()), None).contains("no rotary kinematics"));
    // The test table stops at B-120: a tool axis pointing down needs B-180.
    let under = vec![
        rapid(p(0.0, 0.0, 1.0)),
        Move { role: solidcraft_cam_model::MoveRole::Auto, kind: MoveKind::Linear, to: p(1.0, 0.0, 1.0), axis: [0.0, 0.0, -1.0], feed: 10.0 },
    ];
    assert!(err(&umc(), path("Under", "em", 5000.0, under), Some(&TestTable)).contains("cannot reach"));
    let mut side = path("Side", "em", 5000.0, ok());
    side.work_plane = Some(([0.0; 3], [0.0, 1.0, 0.0], [1.0, 0.0, 0.0]));
    let mut no_dwo = umc();
    no_dwo.dynamic_work_offset = false;
    assert!(err(&no_dwo, side, Some(&TestTable)).contains("dynamic work offset"));
    // A work offset the control doesn't have: that setup's operations are left out.
    let r = run_with(&vf2(), 60, &[path("A", "em", 5000.0, ok())], PostOptions::default(), None);
    assert!(matches!(&r, Err(PostError::Toolpath(op, why)) if op == "A" && why.contains("does not exist")), "{r:?}");
    let mut other = vf2();
    other.post = "fanuc".into();
    assert!(matches!(run_with(&other, 54, &[], PostOptions::default(), None), Err(PostError::UnknownPost(_))));
}

/// Engraved text is refused, naming the operation, until the Haas G47 lines land (cam-model's
/// Engraving contract); it is never posted as something else.
/// Engraved text at `to`: letters `h_in` tall, baseline `deg` from +X, `depth_in` deep, R plane at
/// Z `r_in` (absolute), 15 in/min engraving and 10 in/min plunge.
fn engrave(content: EngraveContent, to: [f64; 3], h_in: f64, deg: f64, depth_in: f64, r_in: f64, sharp: bool) -> Move {
    Move {
        role: solidcraft_cam_model::MoveRole::Auto,
        kind: MoveKind::TextEngrave {
            content,
            height: h_in * IN,
            angle: deg.to_radians(),
            depth: depth_in * IN,
            retract: r_in * IN,
            plunge_feed: 10.0 * IN,
            sharp_corners: sharp,
            // The control cuts its own font: the strokes are never posted, so these are a stand-in.
            strokes: vec![rapid(p(0.0, 0.0, 0.1)), line(p(0.0, 0.0, -0.005), 10.0)],
        },
        to,
        axis: UP,
        feed: 15.0 * IN,
    }
}

fn text(t: &str) -> EngraveContent {
    EngraveContent::Text { text: t.into() }
}

#[test]
fn engraved_text_posts_one_g47_p0_line_in_the_controls_own_font() {
    // Haas G47: P0 and the text as a comment, X Y the start, I the baseline angle in degrees, J the
    // letter height, R the return plane and Z the depth (absolute, 0.005" below a face at Z0.),
    // F the engraving feed, E the plunge feed. The text keeps its case; no stroke is posted.
    let moves = vec![rapid(p(2.0, 2.0, 0.1)), engrave(text("MMT 2-18387 rev A"), p(2.0, 2.0, 0.0), 0.125, 45.0, 0.005, 0.1, false)];
    let text = run(&vf2(), &[path("Engrave part number", "em", 10_000.0, moves)]);
    assert_block(
        &text,
        &[
            "(ENGRAVE PART NUMBER)",
            "T1 M06",
            "(1/2 FLAT EM)",
            "G00 G90 G54 X2. Y2. S10000 M03",
            "G43 H1 Z0.1 M08",
            "G47 P0 (MMT 2-18387 rev A) X2. Y2. I45. J0.125 R0.1 Z-0.005 F15. E10.",
            "G80",
            "M09",
        ],
    );
    assert!(!text.contains("G01"), "the strokes must not be posted:\n{text}");
    assert!(!text.contains("G187"), "{text}");
}

#[test]
fn a_serial_number_posts_g47_p1_with_one_hash_per_digit_and_sharp_corners_wrap_it_in_g187() {
    // P1 engraves the number the control keeps in #599, one # per digit. Sharp corners ask for
    // G187 P3 E0.0005 around the cycle; with no smoothing set for the program, a bare G187 puts
    // the control's own setting back.
    let serial = EngraveContent::SerialNumber { digits: 4 };
    let moves = vec![rapid(p(-0.15, 0.98, 0.1)), engrave(serial.clone(), p(-0.15, 0.98, 0.0), 0.125, -35.78, 0.004, 0.1, true)];
    let text = run(&vf2(), &[path("Serial", "em", 10_000.0, moves.clone())]);
    assert_block(&text, &["G187 P3 E0.0005", "G47 P1 (####) X-0.15 Y0.98 I-35.78 J0.125 R0.1 Z-0.004 F15. E10.", "G80", "G187", "M09"]);

    // With smoothing on, the level the toolpath was at (rough, P2) comes back after the cycle.
    let options = PostOptions { smoothing: Some(ControlSmoothing { rough: 2, finish: 3, tolerance: None, face: None }), ..PostOptions::default() };
    let text = run_with(&vf2(), 54, &[path("Serial", "em", 10_000.0, moves)], options, None).unwrap_or_default();
    assert_block(&text, &["G187 P3 E0.0005", "G47 P1 (####) X-0.15 Y0.98 I-35.78 J0.125 R0.1 Z-0.004 F15. E10.", "G80", "G187 P2", "M09"]);
}

#[test]
fn engraving_on_a_3_plus_2_side_face_posts_turned_coordinates_and_a_turned_baseline() {
    // The part's +X side face, as in the side-hole test: plane Z along WCS +X, plane X along WCS
    // +Y, origin (1, 0, -0.5). At B-90 C0 a WCS point (x, y, z) posts at (-z, y, x), so the start
    // posts at X0.5 Y0. on the face Z1., 0.005" in at Z0.995, R 0.1 out at Z1.1. The baseline,
    // plane +X (WCS +Y), posts along +Y: I90.
    let moves = vec![rapid([0.0, 0.0, 0.1 * IN]), engrave(text("SIDE"), [0.0; 3], 0.125, 0.0, 0.005, 0.1, false)];
    let mut tp = path("Side text", "em", 10_000.0, moves);
    tp.work_plane = Some((p(1.0, 0.0, -0.5), [0.0, 1.0, 0.0], [1.0, 0.0, 0.0]));
    let text = run(&umc(), &[tp]);
    assert_block(&text, &["G254", "X0.5 Y0. S10000 M03", "G43 H1 Z1.1 M08", "G47 P0 (SIDE) X0.5 Y0. I90. J0.125 R1.1 Z0.995 F15. E10.", "G80"]);
}

#[test]
fn metric_engraving_writes_millimetres() {
    let options = PostOptions { units: Units::Millimetre, ..PostOptions::default() };
    let e = Move {
        role: solidcraft_cam_model::MoveRole::Auto,
        kind: MoveKind::TextEngrave {
            content: text("A1"),
            height: 3.0,
            angle: 0.0,
            depth: 0.1,
            retract: 2.5,
            plunge_feed: 250.0,
            sharp_corners: false,
            strokes: vec![],
        },
        to: [10.0, 5.0, 0.0],
        axis: UP,
        feed: 400.0,
    };
    let text = run_with(&vf2(), 54, &[path("Mark", "em", 10_000.0, vec![rapid([10.0, 5.0, 2.5]), e])], options, None).unwrap_or_default();
    assert_block(&text, &["G47 P0 (A1) X10. Y5. I0. J3. R2.5 Z-0.1 F400. E250.", "G80"]);
}

// ----- probing ----------------------------------------------------------------------------------
// Expected G65 lines follow the formats in Renishaw's Inspection Plus manual for Haas (H-2000-6222):
// P9832 / P9833 pp. 9-22 / 9-23, P9810 p. 5-2, P9811 p. 7-2, P9812 pp. 7-5 / 7-6, P9814
// pp. 7-9 / 7-10, S for the offset updated p. 3-2. Lengths are the moves' own numbers / 25.4.

/// The shop's probe tool: T24, a 6 mm stylus.
fn probe_tools() -> Vec<Tool> {
    let mut t = tools();
    t.push(tool("probe", 24, ToolKind::Probe, 6.0, "OMP40-2 6MM PROBE"));
    t
}

/// A protected move at the shop's 40 in/min.
fn guarded(to: [f64; 3]) -> Move {
    Move { role: solidcraft_cam_model::MoveRole::Auto, kind: MoveKind::ProbeMove, to, axis: UP, feed: 40.0 * IN }
}

/// A cycle starting at `to`, with the shop's 0.4 in overtravel and the manual's 0.2 in clearance.
fn probe_at(to: [f64; 3], cycle: solidcraft_cam_model::ProbeCycle) -> Move {
    probe_updating(to, cycle, solidcraft_cam_model::ProbeUpdate::WorkOffset)
}

/// The same cycle, updating what `update` says.
fn probe_updating(to: [f64; 3], cycle: solidcraft_cam_model::ProbeCycle, update: solidcraft_cam_model::ProbeUpdate) -> Move {
    Move {
        role: solidcraft_cam_model::MoveRole::Auto,
        kind: MoveKind::Probe { cycle, overtravel: 0.4 * IN, clearance: 0.2 * IN, stylus_radius: 3.0, update },
        to,
        axis: UP,
        feed: 40.0 * IN,
    }
}

fn probe_path(op: &str, moves: Vec<Move>) -> Toolpath {
    let mut tp = path(op, "probe", 0.0, moves);
    tp.coolant = Coolant::Off;
    tp
}

fn post_probe(offset: u32, tp: Toolpath, options: PostOptions) -> Result<String, PostError> {
    run_setup(&vf2(), &setup(offset), &probe_tools(), &[tp], options, None)
}

#[test]
fn a_probing_made_for_an_empty_fixture_says_so_in_the_program() {
    let moves = || {
        vec![
            rapid(p(0.0, 0.0, 1.0)),
            probe_at(p(0.0, 0.0, 0.25), solidcraft_cam_model::ProbeCycle::Surface { axis: solidcraft_cam_model::ProbeAxis::Z, target: 0.0 }),
            rapid(p(0.0, 0.0, 1.0)),
        ]
    };
    let mut tp = probe_path("Probe vise", moves());
    let plain = post_probe(54, tp.clone(), PostOptions::default()).unwrap();
    assert!(!plain.contains("MUST BE EMPTY"), "{plain}");
    tp.findings.push(solidcraft_cam_model::Finding { at: [0.0; 3], kind: solidcraft_cam_model::FindingKind::ProbeEmptyFixture });
    let text = post_probe(54, tp, PostOptions::default()).unwrap();
    let at = |what: &str| text.find(what).unwrap_or_else(|| panic!("{what} in {text}"));
    assert!(at("(FIXTURE MUST BE EMPTY - NO STOCK IN IT)") < at("G65 P9832"), "{text}");
}

#[test]
fn a_surface_z_probe_turns_the_probe_on_moves_protected_measures_into_the_setups_offset_and_turns_it_off() {
    use solidcraft_cam_model::{ProbeAxis, ProbeCycle};
    // The block's top at Z0: down to 0.4 in above it protected, then P9811 Z0. with Q0.4 (10.16 mm),
    // S2 because the setup cuts from G55 (p. 3-2).
    let moves = vec![
        rapid(p(1.0, 1.0, 1.0)),
        guarded(p(1.0, 1.0, 0.4)),
        probe_at(p(1.0, 1.0, 0.4), ProbeCycle::Surface { axis: ProbeAxis::Z, target: 0.0 }),
        rapid(p(1.0, 1.0, 1.0)),
    ];
    let text = post_probe(55, probe_path("Probe top", moves), PostOptions::default()).unwrap_or_else(|e| panic!("{e}"));
    assert_block(
        &text,
        &[
            "G00 G53 Z0.",
            "(PROBE TOP)",
            "T24 M06",
            "(OMP40-2 6MM PROBE)",
            "G00 G90 G55 X1. Y1.",
            "G43 H24 Z1.",
            "G55",
            "G65 P9832",
            "G65 P9810 X1. Y1. Z0.4 F40.",
            "G65 P9811 Z0. Q0.4 S2.",
            // Up again still protected: the probe is on until P9833.
            "G65 P9810 X1. Y1. Z1. F40.",
            "G65 P9833",
        ],
    );
    // Never the spindle, coolant or an M19 of the post's own (the macros orient the spindle).
    for word in ["M03", "M08", "M19", "S0"] {
        assert!(!text.split_whitespace().any(|w| w == word), "{word} in:\n{text}");
    }
}

#[test]
fn a_top_and_then_the_middle_of_a_rectangle_set_z_x_and_y_in_one_toolpath() {
    use solidcraft_cam_model::{ProbeAxis, ProbeCycle};
    // The top at Z0, then a 3 in by 2 in block measured 0.25 in down: each cycle writes into G54.
    let web = |axis, width: f64| probe_at(p(0.0, 0.0, 0.2), ProbeCycle::Web { axis, width: width * IN, z: -0.25 * IN });
    let moves = vec![
        rapid(p(0.0, 0.0, 1.0)),
        guarded(p(0.0, 0.0, 0.2)),
        probe_at(p(0.0, 0.0, 0.2), ProbeCycle::Surface { axis: ProbeAxis::Z, target: 0.0 }),
        guarded(p(0.0, 0.0, 1.0)),
        guarded(p(0.0, 0.0, 0.2)),
        web(ProbeAxis::X, 3.0),
        guarded(p(0.0, 0.0, 1.0)),
        guarded(p(0.0, 0.0, 0.2)),
        web(ProbeAxis::Y, 2.0),
        guarded(p(0.0, 0.0, 1.0)),
    ];
    let text = post_probe(54, probe_path("Probe top and center", moves), PostOptions::default()).unwrap_or_else(|e| panic!("{e}"));
    assert_block(
        &text,
        &[
            "G65 P9811 Z0. Q0.4 S1.",
            "G65 P9810 X0. Y0. Z1. F40.",
            "G65 P9810 X0. Y0. Z0.2 F40.",
            "G65 P9812 X3. Z-0.25 Q0.4 R0.2 S1.",
            "G65 P9810 X0. Y0. Z1. F40.",
            "G65 P9810 X0. Y0. Z0.2 F40.",
            "G65 P9812 Y2. Z-0.25 Q0.4 R0.2 S1.",
        ],
    );
}

#[test]
fn webs_pockets_bosses_and_bores_post_their_cycles_and_an_extended_offset_is_s154() {
    use solidcraft_cam_model::{ProbeAxis, ProbeCycle};
    // G154 P3 -> S154.03 (p. 3-2). A web 2 in wide measured 0.25 in down, a 1 in pocket, a 0.75 in
    // bore, a 1.5 in boss. R0.2 (5.08 mm) goes on the external ones only (p. 3-3). A cycle that
    // starts somewhere the probe is not gets a protected move there first.
    let moves = vec![
        rapid(p(0.0, 0.0, 1.0)),
        guarded(p(0.0, 0.0, 0.25)),
        probe_at(p(0.0, 0.0, 0.25), ProbeCycle::Web { axis: ProbeAxis::X, width: 2.0 * IN, z: -0.25 * IN }),
        probe_at(p(0.0, 0.0, -0.25), ProbeCycle::Pocket { axis: ProbeAxis::Y, width: IN }),
        probe_at(p(0.0, 0.0, -0.25), ProbeCycle::Bore { diameter: 0.75 * IN }),
        guarded(p(0.0, 0.0, 1.0)),
        probe_at(p(3.0, 0.0, 0.25), ProbeCycle::Boss { diameter: 1.5 * IN, z: -0.25 * IN }),
        rapid(p(3.0, 0.0, 1.0)),
    ];
    let text = post_probe(1543, probe_path("Probe features", moves), PostOptions::default()).unwrap_or_else(|e| panic!("{e}"));
    assert_block(&text, &["G00 G90 G154 P3 X0. Y0.", "G43 H24 Z1.", "G154 P3", "G65 P9832", "G65 P9810 X0. Y0. Z0.25 F40."]);
    assert_block(
        &text,
        &[
            "G65 P9812 X2. Z-0.25 Q0.4 R0.2 S154.03",
            "G65 P9810 X0. Y0. Z-0.25 F40.",
            "G65 P9812 Y1. Q0.4 S154.03",
            "G65 P9814 D0.75 Q0.4 S154.03",
            "G65 P9810 X0. Y0. Z1. F40.",
            "G65 P9810 X3. Y0. Z0.25 F40.",
            "G65 P9814 D1.5 Z-0.25 Q0.4 R0.2 S154.03",
            // The last rapid up, still with the probe on: protected at the probe feed before it.
            "G65 P9810 X3. Y0. Z1. F40.",
            "G65 P9833",
        ],
    );
}

#[test]
fn corners_post_p9816_and_p9815_with_the_corners_position() {
    use solidcraft_cam_model::ProbeCycle;
    // An outside corner at X0 Y0 from half an inch off both faces, a quarter inch down (P9816
    // X Y, manual p. 7-17), then an inside corner at X1 Y1 from X0.5 Y0.5 (P9815, p. 7-13). No I
    // or J: two touches each. Q is the 0.4 in overtravel; S1 because the setup cuts from G54.
    let moves = vec![
        rapid(p(-0.5, -0.5, 1.0)),
        guarded(p(-0.5, -0.5, -0.25)),
        probe_at(p(-0.5, -0.5, -0.25), ProbeCycle::Corner { internal: false, x: 0.0, y: 0.0 }),
        guarded(p(-0.5, -0.5, 1.0)),
        rapid(p(0.5, 0.5, 1.0)),
        guarded(p(0.5, 0.5, -0.25)),
        probe_at(p(0.5, 0.5, -0.25), ProbeCycle::Corner { internal: true, x: IN, y: IN }),
        guarded(p(0.5, 0.5, 1.0)),
    ];
    let text = post_probe(54, probe_path("Probe corners", moves), PostOptions::default()).unwrap_or_else(|e| panic!("{e}"));
    assert_block(
        &text,
        &[
            "G65 P9832",
            "G65 P9810 X-0.5 Y-0.5 Z-0.25 F40.",
            "G65 P9816 X0. Y0. Q0.4 S1.",
            "G65 P9810 X-0.5 Y-0.5 Z1. F40.",
            // Between spots: a protected move, not G00 (the shop's VF-2SS programs, ProShop #18).
            "G65 P9810 X0.5 Y0.5 Z1. F40.",
            "G65 P9810 X0.5 Y0.5 Z-0.25 F40.",
            "G65 P9815 X1. Y1. Q0.4 S1.",
            "G65 P9810 X0.5 Y0.5 Z1. F40.",
            "G65 P9833",
        ],
    );
    // A start not clear of the corner by more than the stylus radius is refused before a line is
    // written (0.1 in = 2.54 mm, under the 3 mm radius).
    let bad = vec![
        rapid(p(-0.1, -0.5, 1.0)),
        guarded(p(-0.1, -0.5, -0.25)),
        probe_at(p(-0.1, -0.5, -0.25), ProbeCycle::Corner { internal: false, x: 0.0, y: 0.0 }),
    ];
    let r = post_probe(54, probe_path("Probe corner", bad), PostOptions::default());
    assert!(matches!(&r, Err(PostError::Toolpath(op, why)) if op == "Probe corner" && why.contains("move 3")), "{r:?}");
}

/// Angle plan step 4: an angle is P9843 X|Y D A B Q (manual p. 9-38), with no S: the cycle sets
/// no offset. TurnC on a machine with no C table measures and checks only, with a warning.
#[test]
fn an_angle_probe_posts_p9843_with_its_tolerance_and_no_offset_word() {
    use solidcraft_cam_model::{AngleSettings, AngleUse, ProbeAxis, ProbeCycle};
    // A face along Y at X 2 in, probed from X 1.5 in, touches 2 in apart, +-0.5 degree.
    let angle = |apply| ProbeCycle::Angle {
        axis: ProbeAxis::X,
        target: 2.0 * IN,
        spacing: 2.0 * IN,
        nominal_deg: 90.0,
        angle: AngleSettings { apply, tolerance_deg: 0.5 },
    };
    let moves =
        |apply| vec![rapid(p(1.5, 0.0, 1.0)), guarded(p(1.5, 0.0, -0.25)), probe_at(p(1.5, 0.0, -0.25), angle(apply)), guarded(p(1.5, 0.0, 1.0))];
    let face = path("Face", "em", 5000.0, vec![rapid(p(0.0, 0.0, 1.0)), line(p(1.0, 0.0, 1.0), 10.0)]);
    let (text, warnings) = run_warned(
        &vf2(),
        &setup(54),
        &probe_tools(),
        &[probe_path("Probe angle", moves(AngleUse::CheckOnly)), face.clone()],
        PostOptions::default(),
        None,
    )
    .unwrap_or_default();
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_block(
        &text,
        &["G65 P9832", "G65 P9810 X1.5 Y0. Z-0.25 F40.", "G65 P9843 X2. D2. A90. B0.5 Q0.4", "G65 P9810 X1.5 Y0. Z1. F40.", "G65 P9833"],
    );
    assert!(!text.contains("G68") && text.contains("S5000 M03"), "{text}");
    // TurnC on a machine with no C table posts the same check, with a warning that C can't turn.
    {
        let apply = AngleUse::TurnC;
        let (text, warnings) =
            run_warned(&vf2(), &setup(54), &probe_tools(), &[probe_path("Probe angle", moves(apply)), face.clone()], PostOptions::default(), None)
                .unwrap_or_default();
        assert!(
            matches!(&warnings[..], [w] if !w.left_out && w.operation.as_deref() == Some("Probe angle") && w.text.contains("no C table")),
            "{warnings:?}"
        );
        assert!(text.contains("G65 P9843 X2. D2. A90. B0.5 Q0.4") && !text.contains("G68"), "{text}");
    }
}

/// An angle probe set to rotate: the angle error goes in #520 (#189 less the cycle's A, manual
/// p. 9-39), and the cutting operations after it run under `G68 X0. Y0. R#520` (Haas G68 page),
/// with `G69` before any later probe (manual p. 9-40), at the next setup and at the end.
fn angle_probe(op: &str, x_in: f64, apply: solidcraft_cam_model::AngleUse) -> Toolpath {
    use solidcraft_cam_model::{AngleSettings, ProbeAxis, ProbeCycle};
    let cycle = ProbeCycle::Angle {
        axis: ProbeAxis::X,
        target: x_in * IN,
        spacing: 2.0 * IN,
        nominal_deg: 90.0,
        angle: AngleSettings { apply, tolerance_deg: 0.5 },
    };
    let s = x_in - 0.5;
    probe_path(op, vec![rapid(p(s, 0.0, 1.0)), guarded(p(s, 0.0, -0.25)), probe_at(p(s, 0.0, -0.25), cycle), guarded(p(s, 0.0, 1.0))])
}

fn face(op: &str) -> Toolpath {
    path(op, "em", 5000.0, vec![rapid(p(0.0, 0.0, 1.0)), line(p(1.0, 0.0, 1.0), 10.0)])
}

#[test]
fn a_measured_angle_turns_the_cutting_operations_after_it_with_g68() {
    use solidcraft_cam_model::{AngleUse, ProbeCycle};
    let bore = probe_path(
        "Bore check",
        vec![
            rapid(p(2.0, 1.0, 1.0)),
            guarded(p(2.0, 1.0, -0.25)),
            probe_at(p(2.0, 1.0, -0.25), ProbeCycle::Bore { diameter: 0.75 * IN }),
            guarded(p(2.0, 1.0, 1.0)),
        ],
    );
    let paths = [angle_probe("Probe angle", 2.0, AngleUse::Rotate), face("Face A"), bore, face("Face B")];
    let (text, warnings) = run_warned(&vf2(), &setup(54), &probe_tools(), &paths, PostOptions::default(), None).unwrap_or_default();
    // The bore sets X and Y 2.236 in from the zero: a part turned by up to 0.5 deg moves its
    // centre by up to 2.236 x tan 0.5 deg = 0.0195 in, past half a thousandth.
    assert!(
        matches!(&warnings[..], [w, b] if !w.left_out && w.operation.as_deref() == Some("Probe angle") && w.text.contains("single-block")
            && !b.left_out && b.operation.as_deref() == Some("Bore check")
            && b.text == "touches 2.236 in from the zero: a part turned by up to 0.5° sets X and Y off by up to 0.020 in; touch near the zero"),
        "{warnings:?}"
    );
    assert_block(&text, &["G65 P9843 X2. D2. A90. B0.5 Q0.4", "#520=[#189-90.]"]);
    let lines: Vec<&str> = text.lines().collect();
    let at = |l: &str| lines.iter().position(|x| *x == l).unwrap_or(usize::MAX);
    let all = |l: &str| lines.iter().enumerate().filter(|(_, x)| **x == l).map(|(i, _)| i).collect::<Vec<_>>();
    // G68 after the probe, before each face's approach; G69 before the bore check's probe goes on
    // and before M30.
    let g68 = all("G68 X0. Y0. R#520");
    let g69 = all("G69");
    assert_eq!((g68.len(), g69.len()), (2, 2), "{text}");
    assert!(at("#520=[#189-90.]") < at("(FACE A)") && at("(FACE A)") < g68[0], "{text}");
    // Every G68 is guarded against an angle past the probe's tolerance; one program, so no check
    // for a vacant variable.
    assert_eq!(lines.get(g68[0] - 2..g68[0]), Some(&["G90 G54", "IF[ABS[#520]GT0.5]#3000=2(ANGLE OUT OF TOLERANCE)"][..]), "{text}");
    assert_eq!(lines.get(g68[1] - 1), Some(&"IF[ABS[#520]GT0.5]#3000=2(ANGLE OUT OF TOLERANCE)"), "{text}");
    assert!(!text.contains("PROBE THE ANGLE FIRST"), "{text}");
    assert!(g68[0] < g69[0] && g69[0] < at("(BORE CHECK)") && at("G65 P9814 D0.75 Q0.4 S1.") < g68[1], "{text}");
    // After the setup's last operation the angle is cleared, so no later program turns by it.
    assert!(g68[1] < g69[1] && g69[1] < at("#520=#0") && at("#520=#0") < at("M30"), "{text}");
    // A bore near the zero moves less than half a thousandth: no warning.
    let near = probe_path(
        "Bore check",
        vec![
            rapid(p(0.03, 0.02, 1.0)),
            guarded(p(0.03, 0.02, -0.25)),
            probe_at(p(0.03, 0.02, -0.25), ProbeCycle::Bore { diameter: 0.75 * IN }),
            guarded(p(0.03, 0.02, 1.0)),
        ],
    );
    let paths = [angle_probe("Probe angle", 2.0, AngleUse::Rotate), near, face("Face A")];
    let (_, warnings) = run_warned(&vf2(), &setup(54), &probe_tools(), &paths, PostOptions::default(), None).unwrap_or_default();
    assert!(matches!(&warnings[..], [w] if w.operation.as_deref() == Some("Probe angle")), "{warnings:?}");
    // Check only: no variable, no G68.
    let paths = [angle_probe("Probe angle", 2.0, AngleUse::CheckOnly), face("Face A")];
    let (text, warnings) = run_warned(&vf2(), &setup(54), &probe_tools(), &paths, PostOptions::default(), None).unwrap_or_default();
    assert!(warnings.is_empty() && !text.contains("#520") && !text.contains("G68") && !text.contains("G69"), "{warnings:?}\n{text}");
}

/// Angle plan step 6 (George 2026-12-19: tilted G254 programs cut square with the angle in the
/// work offset's C): on a UMC the angle error is added to the offset's C with `G10 L2 P<n> G91
/// C#521` (Haas G10 page: L2 P1-P6 for G54-G59, L20 for G154, G91 adds), guarded by the
/// tolerance first, and the next operation turns the table by stating its C. No G68. After the
/// setup's last operation it comes back off (`C-#521`, `#521=#0`), so the next part is measured
/// from the shop's C and the tolerance holds for that part (Verify Vera on #548); a run stopped
/// before then stops the next one at the probe.
#[test]
fn a_measured_angle_on_a_umc_is_added_to_the_work_offsets_c() {
    use solidcraft_cam_model::{AngleUse, ProbeCycle};
    let bore = |op: &str| {
        probe_path(
            op,
            vec![
                rapid(p(0.0, 0.0, 1.0)),
                guarded(p(0.0, 0.0, -0.25)),
                probe_at(p(0.0, 0.0, -0.25), ProbeCycle::Bore { diameter: 0.75 * IN }),
                guarded(p(0.0, 0.0, 1.0)),
            ],
        )
    };
    let paths = [angle_probe("Probe angle", 2.0, AngleUse::TurnC), bore("Probe bore"), face("Face A")];
    let (text, warnings) = run_warned(&umc(), &setup(54), &probe_tools(), &paths, PostOptions::default(), None).unwrap_or_default();
    assert!(
        matches!(&warnings[..], [w] if !w.left_out && w.operation.as_deref() == Some("Probe angle") && w.text.contains("G10") && w.text.contains("single-block")),
        "{warnings:?}"
    );
    assert_block(
        &text,
        &[
            "IF[#521NE#0]#3000=3(OFFSET C STILL TURNED BY LAST RUN)",
            "G65 P9843 X2. D2. A90. B0.5 Q0.4",
            "IF[ABS[#189-90.]GT0.5]#3000=2(ANGLE OUT OF TOLERANCE)",
            "#521=[#189-90.]",
            "G10 L2 P1 G91 C#521",
            "G90",
        ],
    );
    assert!(!text.contains("G68") && !text.contains("G69"), "{text}");
    // Back off after the setup's last operation, before the program ends.
    assert_block(&text, &["G10 L2 P1 G91 C-#521", "G90", "#521=#0"]);
    {
        let lines: Vec<&str> = text.lines().collect();
        let at = |l: &str| lines.iter().position(|x| *x == l).unwrap_or(usize::MAX);
        assert!(at("(FACE A)") < at("G10 L2 P1 G91 C-#521") && at("G10 L2 P1 G91 C-#521") < at("M30"), "{text}");
    }
    // The bore probe and the face after it state C again, so the table turns before either.
    let lines: Vec<&str> = text.lines().collect();
    let at = |l: &str| lines.iter().position(|x| *x == l).unwrap_or(usize::MAX);
    let g10 = at("G10 L2 P1 G91 C#521");
    let bore_at = at("(PROBE BORE)");
    let c_after = lines.iter().enumerate().skip(g10).find(|(_, l)| l.split(' ').any(|w| w == "C0.")).map(|(i, _)| i);
    assert!(c_after.is_some_and(|i| bore_at < i && i < at("G65 P9814 D0.75 Q0.4 S1.")), "{text}");
    // G154 P3 is written with L20.
    let mut extended = setup(54);
    extended.wcs.offset = solidcraft_cam_model::WorkOffset::Extended { p: 3 };
    let (text, _) = run_warned(
        &umc(),
        &extended,
        &probe_tools(),
        &[angle_probe("Probe angle", 2.0, AngleUse::TurnC), face("Face A")],
        PostOptions::default(),
        None,
    )
    .unwrap_or_default();
    assert!(text.lines().any(|l| l == "G10 L20 P3 G91 C#521") && text.lines().any(|l| l == "G10 L20 P3 G91 C-#521"), "{text}");
    // Nothing probes X and Y after the turn: the part's zero moves unless it sits on the C
    // centre, so a warning.
    let (_, warnings) = run_warned(
        &umc(),
        &setup(54),
        &probe_tools(),
        &[angle_probe("Probe angle", 2.0, AngleUse::TurnC), face("Face A")],
        PostOptions::default(),
        None,
    )
    .unwrap_or_default();
    assert!(
        matches!(&warnings[..], [_, w] if w.operation.as_deref() == Some("Probe angle") && w.text.contains("X and Y are not both probed after it")),
        "{warnings:?}"
    );
    // A probe that sets the offset in the same operation, after the angle, measures before the
    // table turns: a warning.
    let mut both = angle_probe("Probe angle", 2.0, AngleUse::TurnC);
    both.moves.extend(bore("x").moves);
    let (_, warnings) = run_warned(&umc(), &setup(54), &probe_tools(), &[both, face("Face A")], PostOptions::default(), None).unwrap_or_default();
    assert!(
        matches!(&warnings[..], [_, w, n] if w.operation.as_deref() == Some("Probe angle") && w.text.contains("before the table turns")
            && n.text.contains("not both probed")),
        "{warnings:?}"
    );
}

/// An angle measured where the probe's frame is not square to C is not a turn about C: measured
/// and checked only, with a warning. A probe on a tilted plane is left out (as before), so it
/// never writes a G10 either (Verify Vera on #548).
#[test]
fn an_angle_not_square_to_c_is_checked_only() {
    use solidcraft_cam_model::AngleUse;
    let mut leaning = umc();
    for a in &mut leaning.table_axes {
        if a.address == 'C' {
            a.direction = [1.0, 0.0, 0.0];
        }
    }
    let paths = [angle_probe("Probe angle", 2.0, AngleUse::TurnC), face("Face A")];
    let (text, warnings) = run_warned(&leaning, &setup(54), &probe_tools(), &paths, PostOptions::default(), None).unwrap_or_default();
    assert!(text.contains("G65 P9843") && !text.contains("G10") && !text.contains("#52"), "{text}");
    assert!(matches!(&warnings[..], [w] if w.text.contains("not square to the probe")), "{warnings:?}");
    // On a tilted plane the probe operation is left out whole.
    let mut tilted = angle_probe("Probe angle", 2.0, AngleUse::TurnC);
    tilted.work_plane = Some(([0.0; 3], [1.0, 0.0, 0.0], [1.0, 0.0, 1.0]));
    let (text, warnings) =
        run_warned(&umc(), &setup(54), &probe_tools(), &[tilted, face("Face A")], PostOptions::default(), None).unwrap_or_default();
    assert!(!text.contains("G10") && !text.contains("#52") && !text.contains("P9843"), "{text}");
    assert!(warnings.iter().any(|w| w.left_out && w.operation.as_deref() == Some("Probe angle")), "{warnings:?}");
}

/// A setup split by a hand-loaded tool: the first program turns C and keeps it (the setup goes
/// on); the second checks an angle was measured and takes it back off at the setup's end.
#[test]
fn a_hand_loaded_tools_program_takes_the_angle_back_off_c() {
    use solidcraft_cam_model::AngleUse;
    let mut t = probe_tools();
    let mut big = tool("big", 9, ToolKind::FaceMill, 4.0 * IN, "4IN FACE MILL");
    big.manual_tool_change = true;
    t.push(big);
    let paths = [
        angle_probe("Probe angle", 2.0, AngleUse::TurnC),
        path("Big face", "big", 1000.0, vec![rapid(p(0.0, 0.0, 1.0)), line(p(1.0, 0.0, 1.0), 10.0)]),
    ];
    let (m, s) = (umc(), setup(54));
    let job = PostJob {
        program_number: 1,
        comment: "ANGLE".into(),
        machine: &m,
        tools: &t,
        setups: vec![PostSetup { setup: &s, toolpaths: &paths }],
        kinematics: None,
        options: PostOptions::default(),
        program_names: Vec::new(),
        part_file: None,
    };
    let programs = post_programs(&job).unwrap_or_default();
    assert_eq!(programs.len(), 2);
    assert!(programs[0].text.contains("G10 L2 P1 G91 C#521") && !programs[0].text.contains("C-#521"), "{}", programs[0].text);
    assert!(!programs[0].text.contains("#521=#0"), "{}", programs[0].text);
    assert!(programs[1].text.contains("IF[#521EQ#0]#3000=1(PROBE THE ANGLE FIRST)"), "{}", programs[1].text);
    assert_block(&programs[1].text, &["G10 L2 P1 G91 C-#521", "G90", "#521=#0"]);
    assert!(!programs[1].text.contains("G10 L2 P1 G91 C#521"), "{}", programs[1].text);
}

/// One setup with an angle that turns C and one that turns the program (`G68`): each has its own
/// variable, so the offset's C always gets back exactly what was added, and the part is never
/// turned twice by one error.
#[test]
fn an_angle_on_c_and_one_that_rotates_keep_their_own_variables() {
    use solidcraft_cam_model::AngleUse;
    let post = |paths: &[Toolpath]| run_warned(&umc(), &setup(54), &probe_tools(), paths, PostOptions::default(), None).unwrap_or_default().0;
    let lines_at = |text: &str, l: &str| text.lines().enumerate().filter(|(_, x)| *x == l).map(|(i, _)| i).collect::<Vec<_>>();
    let turn = |op: &str| angle_probe(op, 2.0, AngleUse::TurnC);
    let rotate = |op: &str| angle_probe(op, 2.0, AngleUse::Rotate);

    // C first, then rotate by what is left once the table has turned.
    let text = post(&[turn("Turn"), rotate("Rotate"), face("Face A")]);
    assert_block(&text, &["G10 L2 P1 G91 C#521", "G90"]);
    assert_eq!(lines_at(&text, "#520=[#189-90.]").len(), 1, "{text}");
    assert_eq!(lines_at(&text, "G68 X0. Y0. R#520").len(), 1, "{text}");
    assert_block(&text, &["G10 L2 P1 G91 C-#521", "G90", "#521=#0"]);
    let off = lines_at(&text, "G10 L2 P1 G91 C-#521");
    assert!(lines_at(&text, "#521=#0").iter().all(|i| *i > off[0]) && off.len() == 1, "{text}");

    // Both in one operation: the table has not turned when the second is measured, so what C
    // will take out comes off it.
    let mut both = turn("Both");
    both.moves.extend(rotate("x").moves);
    let text = post(&[both, face("Face A")]);
    assert_eq!(lines_at(&text, "#520=[#189-90.-#521]").len(), 1, "{text}");
    assert_block(&text, &["G10 L2 P1 G91 C-#521", "G90", "#521=#0"]);

    // Rotate first, then C: the table takes the whole angle out, so no G68 after it, and the
    // check for a C left turned looks only at C's own variable.
    let text = post(&[rotate("Rotate"), face("Face A"), turn("Turn"), face("Face B")]);
    let (g68, c) = (lines_at(&text, "G68 X0. Y0. R#520"), lines_at(&text, "G10 L2 P1 G91 C#521"));
    assert!(g68.len() == 1 && c.len() == 1 && g68[0] < c[0], "{text}");
    assert_block(&text, &["G10 L2 P1 G91 C#521", "G90", "#520=#0"]);
    assert_block(&text, &["IF[#521NE#0]#3000=3(OFFSET C STILL TURNED BY LAST RUN)", "G65 P9843 X2. D2. A90. B0.5 Q0.4"]);
    assert_block(&text, &["G10 L2 P1 G91 C-#521", "G90", "#521=#0"]);
}

/// A second angle that turns C: the first comes off before the probe goes to the part, so the
/// table is back at the shop's C when it measures, and the offset ends as it began.
#[test]
fn a_second_angle_on_c_measures_with_the_table_turned_back() {
    use solidcraft_cam_model::AngleUse;
    let paths = [angle_probe("One", 2.0, AngleUse::TurnC), face("Face A"), angle_probe("Two", 2.0, AngleUse::TurnC), face("Face B")];
    let (text, _) = run_warned(&umc(), &setup(54), &probe_tools(), &paths, PostOptions::default(), None).unwrap_or_default();
    let lines: Vec<&str> = text.lines().collect();
    let all = |l: &str| lines.iter().enumerate().filter(|(_, x)| **x == l).map(|(i, _)| i).collect::<Vec<_>>();
    let (on, off, probe) = (all("G10 L2 P1 G91 C#521"), all("G10 L2 P1 G91 C-#521"), all("G65 P9843 X2. D2. A90. B0.5 Q0.4"));
    assert!(on.len() == 2 && off.len() == 2 && probe.len() == 2, "{text}");
    assert!(on[0] < off[0] && off[0] < probe[1] && probe[1] < on[1] && on[1] < off[1], "{text}");
    // The table states C0. between the angle coming off and the second measurement.
    assert!(lines[off[0]..probe[1]].iter().any(|l| l.split(' ').any(|w| w == "C0.")), "{text}");
}

/// Split by a hand-loaded tool after a rotate and then a turn of C: the next program takes C back
/// off and does not ask for, or turn by, the angle that no longer counts.
#[test]
fn a_later_program_does_not_rotate_by_an_angle_c_took_over() {
    use solidcraft_cam_model::AngleUse;
    let mut t = probe_tools();
    let mut big = tool("big", 9, ToolKind::FaceMill, 4.0 * IN, "4IN FACE MILL");
    big.manual_tool_change = true;
    t.push(big);
    let paths = [
        angle_probe("Rotate", 2.0, AngleUse::Rotate),
        angle_probe("Turn", 2.0, AngleUse::TurnC),
        path("Big face", "big", 1000.0, vec![rapid(p(0.0, 0.0, 1.0)), line(p(1.0, 0.0, 1.0), 10.0)]),
    ];
    let (m, s) = (umc(), setup(54));
    let job = PostJob {
        program_number: 1,
        comment: "ANGLE".into(),
        machine: &m,
        tools: &t,
        setups: vec![PostSetup { setup: &s, toolpaths: &paths }],
        kinematics: None,
        options: PostOptions::default(),
        program_names: Vec::new(),
        part_file: None,
    };
    let programs = post_programs(&job).unwrap_or_default();
    assert_eq!(programs.len(), 2);
    assert!(!programs[1].text.contains("#520") && !programs[1].text.contains("G68"), "{}", programs[1].text);
    assert_block(&programs[1].text, &["G10 L2 P1 G91 C-#521", "G90", "#521=#0"]);
}

#[test]
fn rotation_stops_at_the_next_setup_and_leaves_out_engraving_and_warns_when_the_angle_is_not_first() {
    use solidcraft_cam_model::{AngleUse, ProbeAxis, ProbeCycle};
    // The angle after a Z probe: a warning. The face at X0: a warning (alarm 91 maybe).
    let z = probe_path(
        "Probe Z",
        vec![
            rapid(p(1.0, 1.0, 1.0)),
            guarded(p(1.0, 1.0, 0.2)),
            probe_at(p(1.0, 1.0, 0.2), ProbeCycle::Surface { axis: ProbeAxis::Z, target: 0.0 }),
            guarded(p(1.0, 1.0, 1.0)),
        ],
    );
    let e = Move {
        role: solidcraft_cam_model::MoveRole::Auto,
        kind: MoveKind::TextEngrave {
            content: text("A1"),
            height: 3.0,
            angle: 0.0,
            depth: 0.1,
            retract: 2.5,
            plunge_feed: 250.0,
            sharp_corners: false,
            strokes: vec![],
        },
        to: [10.0, 5.0, 0.0],
        axis: UP,
        feed: 400.0,
    };
    let mark = path("Mark", "em", 10_000.0, vec![rapid([10.0, 5.0, 2.5]), e]);
    let top = [z, angle_probe("Probe angle", 0.0, AngleUse::Rotate), mark, face("Face A")];
    let mut side = setup(55);
    side.name = "Side".into();
    let other = [face("Face side")];
    let (m, top_setup) = (vf2(), setup(54));
    let job = PostJob {
        program_number: 1,
        comment: "ANGLE".into(),
        machine: &m,
        tools: &probe_tools(),
        setups: vec![PostSetup { setup: &top_setup, toolpaths: &top }, PostSetup { setup: &side, toolpaths: &other }],
        kinematics: None,
        options: PostOptions::default(),
        program_names: Vec::new(),
        part_file: None,
    };
    let (text, warnings) = crate::post_with_warnings(&job).unwrap_or_default();
    let has =
        |op: &str, bit: &str, out: bool| warnings.iter().any(|w| w.operation.as_deref() == Some(op) && w.text.contains(bit) && w.left_out == out);
    assert!(has("Probe angle", "probe the angle first", false), "{warnings:?}");
    assert!(has("Probe angle", "alarm 91", false), "{warnings:?}");
    assert!(has("Mark", "G47", true), "{warnings:?}");
    assert!(!text.contains("G47 P"), "{text}");
    // Face A turns; the next setup's face does not (G69 before its offset).
    let lines: Vec<&str> = text.lines().collect();
    let at = |l: &str| lines.iter().position(|x| *x == l).unwrap_or(usize::MAX);
    assert!(at("(FACE A)") < at("G68 X0. Y0. R#520") && at("G68 X0. Y0. R#520") < at("G69") && at("G69") < at("(OP10 - SIDE)"), "{text}");
    assert_eq!(text.matches("G68 X0. Y0. R#520").count(), 1, "{text}");
}

#[test]
fn a_hand_loaded_tools_program_still_turns_by_the_angle_measured_before_it() {
    use solidcraft_cam_model::AngleUse;
    let mut t = probe_tools();
    let mut big = tool("big", 9, ToolKind::FaceMill, 4.0 * IN, "4IN FACE MILL");
    big.manual_tool_change = true;
    t.push(big);
    let paths = [
        angle_probe("Probe angle", 2.0, AngleUse::Rotate),
        path("Big face", "big", 1000.0, vec![rapid(p(0.0, 0.0, 1.0)), line(p(1.0, 0.0, 1.0), 10.0)]),
    ];
    let (m, s) = (vf2(), setup(54));
    let job = PostJob {
        program_number: 1,
        comment: "ANGLE".into(),
        machine: &m,
        tools: &t,
        setups: vec![PostSetup { setup: &s, toolpaths: &paths }],
        kinematics: None,
        options: PostOptions::default(),
        program_names: Vec::new(),
        part_file: None,
    };
    let programs = post_programs(&job).unwrap_or_default();
    assert_eq!(programs.len(), 2);
    // The setup goes on in the second program: the first keeps the angle.
    assert!(programs[0].text.contains("#520=[#189-90.]") && !programs[0].text.contains("G68"), "{}", programs[0].text);
    assert!(!programs[0].text.contains("#520=#0"), "{}", programs[0].text);
    // The second program states the offset, stops if no angle was measured or it is past the
    // tolerance, then turns, before the face mill's approach; it clears the angle at the end.
    assert_block(
        &programs[1].text,
        &["G90 G54", "IF[#520EQ#0]#3000=1(PROBE THE ANGLE FIRST)", "IF[ABS[#520]GT0.5]#3000=2(ANGLE OUT OF TOLERANCE)", "G68 X0. Y0. R#520"],
    );
    assert_block(&programs[1].text, &["G69", "#520=#0"]);
}

#[test]
fn a_bore_check_that_updates_a_tool_writes_t_v_and_u_in_place_of_s_and_stops_past_the_limit() {
    use solidcraft_cam_model::{ProbeAxis, ProbeCycle, ProbeUpdate};
    // A 3/4 in bore cut by the 1/2 in end mill (T1, diameter offset 1) is measured and T1's offset
    // corrected: T1. (manual p. 3-3, written as on p. 7-10) and the null band V, here half a
    // thousandth (0.0127 mm). No S: the work offset is not touched.
    let bore = |update: ProbeUpdate| {
        vec![
            rapid(p(2.0, 1.0, 1.0)),
            guarded(p(2.0, 1.0, -0.25)),
            probe_updating(p(2.0, 1.0, -0.25), ProbeCycle::Bore { diameter: 0.75 * IN }, update),
            guarded(p(2.0, 1.0, 1.0)),
        ]
    };
    let tool = |id: &str, null_band: f64| ProbeUpdate::ToolOffset { tool: id.into(), null_band, limit: 0.127 };
    let text = post_probe(54, probe_path("Check bore", bore(tool("em", 0.0127))), PostOptions::default()).unwrap_or_else(|e| panic!("{e}"));
    assert_block(
        &text,
        &[
            "G65 P9810 X2. Y1. Z-0.25 F40.",
            "G65 P9814 D0.75 Q0.4 T1. V0.0005 U0.005",
            "IF[ABS[#188-0.75]GT0.005]#3000=4(TOOL CORRECTION OVER LIMIT)",
            "G65 P9810 X2. Y1. Z1. F40.",
        ],
    );
    assert!(!text.contains("P9814 D0.75 Q0.4 S"), "{text}");
    // The manual's default null band, 0: every error corrects the tool.
    let text = post_probe(54, probe_path("Check bore", bore(tool("em", 0.0))), PostOptions::default()).unwrap_or_else(|e| panic!("{e}"));
    assert_block(&text, &["G65 P9814 D0.75 Q0.4 T1. V0. U0.005"]);
    // Refused before a line is written: a tool that is not in the job, the probe's own offset, a
    // null band below 0, and a tool offset from anything but a bore or a boss.
    for (update, word) in [(tool("nope", 0.0), "not in the job"), (tool("probe", 0.0), "its own offset"), (tool("em", -0.1), "null band")] {
        let r = post_probe(54, probe_path("Check bore", bore(update)), PostOptions::default());
        assert!(
            matches!(&r, Err(PostError::Toolpath(op, why)) if op == "Check bore" && why.contains("move 3") && why.contains(word)),
            "{word}: {r:?}"
        );
    }
    let surface = vec![
        rapid(p(1.0, 1.0, 1.0)),
        guarded(p(1.0, 1.0, 0.4)),
        probe_updating(p(1.0, 1.0, 0.4), ProbeCycle::Surface { axis: ProbeAxis::Z, target: 0.0 }, tool("em", 0.0)),
    ];
    let r = post_probe(54, probe_path("Check top", surface), PostOptions::default());
    assert!(matches!(&r, Err(PostError::Toolpath(_, why)) if why.contains("only from a bore")), "{r:?}");
}

#[test]
fn a_size_check_writes_h_and_no_offset_and_stops_the_operator_past_it() {
    use solidcraft_cam_model::{ProbeAxis, ProbeCycle, ProbeUpdate};
    // A 2 in web across X, 0.001 in either way: H0.001 (manual p. 3-2), no S and no T, then the
    // program's own message stop on the size measured (#188, p. 4-2).
    let at = p(1.0, 1.0, 0.2);
    let check = |tolerance: f64| {
        vec![
            rapid(p(1.0, 1.0, 1.0)),
            guarded(at),
            probe_updating(at, ProbeCycle::Web { axis: ProbeAxis::X, width: 2.0 * IN, z: -0.25 * IN }, ProbeUpdate::CheckSize { tolerance }),
            guarded(p(1.0, 1.0, 1.0)),
        ]
    };
    let text = post_probe(54, probe_path("Check web", check(0.0254)), PostOptions::default()).unwrap_or_else(|e| panic!("{e}"));
    assert_block(
        &text,
        &["G65 P9812 X2. Z-0.25 Q0.4 R0.2 H0.001", "IF[ABS[#188-2.]GT0.001]#3006=1(SIZE OUT OF TOLERANCE)", "G65 P9810 X1. Y1. Z1. F40."],
    );
    // A tolerance that rounds to nothing would stop every part.
    for bad in [0.0, 1.0e-7, f64::NAN] {
        let r = post_probe(54, probe_path("Check web", check(bad)), PostOptions::default());
        assert!(matches!(&r, Err(PostError::Toolpath(_, why)) if why.contains("size tolerance")), "{bad}: {r:?}");
    }
}

#[test]
fn a_tool_correction_warns_where_it_would_be_wrong_or_do_nothing() {
    use solidcraft_cam_model::{Compensation, Operation, ProbeCycle, ProbeUpdate, Strategy};
    // Contours with T1 round a bore probe that expects .005 in left on the wall. An operation is
    // its name, tool, comp, whether its toolpath got G41/G42, and the stock it leaves (in).
    type Op<'a> = (&'a str, &'a str, Compensation, bool, f64);
    let post = |ops: &[Op<'_>]| -> (Vec<String>, String) {
        let mut s = setup(54);
        let mut paths = Vec::new();
        for (id, tool, comp, placed, left) in ops {
            let probes = *tool == "probe";
            let kind = if probes {
                serde_json::json!({"kind": "three_axis", "strategy": "probe", "probe": "bore", "target": ["part::hole"], "stock_left": left * IN})
            } else {
                serde_json::json!({"kind": "three_axis", "strategy": "contour2d", "edges": ["part::hole|top"], "side": "inside", "passes": {
                    "top": 0.0, "bottom": -2.0, "stepdown": 2.0, "stepover": 2.0, "radial_stock_to_leave": left * IN, "axial_stock_to_leave": 0.0,
                    "ramp_angle": null, "lead_radius": 0.0, "clearance_height": 25.4, "retract_height": 5.0
                }})
            };
            let mut op: Operation = serde_json::from_value(serde_json::json!({
                "id": id, "name": id, "tool": tool, "preset": null, "spindle_rpm": 0.0, "cutting_feed": 1016.0, "plunge_feed": 1016.0,
                "coolant": "off", "suppressed": false, "kind": kind
            }))
            .unwrap();
            assert_eq!(matches!(op.kind.strategy(), Some(Strategy::Probe(_))), probes);
            op.compensation = *comp;
            s.operations.push(op);
            paths.push(if probes {
                let at = p(2.0, 1.0, -0.25);
                let update = ProbeUpdate::ToolOffset { tool: "em".into(), null_band: 0.0, limit: 0.127 };
                probe_path(id, vec![rapid(p(2.0, 1.0, 1.0)), guarded(at), probe_updating(at, ProbeCycle::Bore { diameter: 0.75 * IN }, update)])
            } else {
                let mut moves = square(0.25);
                if !placed {
                    moves.retain(|m| !m.kind.is_marker());
                }
                let mut cut = path(id, tool, 5000.0, moves);
                if id.starts_with("MIXED") {
                    // One loop has its markers, another found no room for them.
                    let kind = solidcraft_cam_model::FindingKind::note(solidcraft_cam_model::comp_notes::NO_ROOM, &[]);
                    cut.findings.push(solidcraft_cam_model::Finding { at: [0.0; 3], kind });
                }
                cut
            });
        }
        let (machine, tools) = (vf2(), probe_tools());
        let job = PostJob {
            program_number: 1,
            comment: "T".into(),
            program_names: Vec::new(),
            machine: &machine,
            tools: &tools,
            setups: vec![PostSetup { setup: &s, toolpaths: &paths }],
            kinematics: None,
            options: PostOptions::default(),
            part_file: None,
        };
        let programs = crate::haas::post_programs(&job).unwrap();
        assert!(programs.iter().flat_map(|p| p.warnings.iter()).all(|w| !w.left_out), "nothing left out");
        let warnings = programs
            .iter()
            .flat_map(|p| p.warnings.iter())
            .filter(|w| ops.iter().any(|o| (o.1 == "probe" || o.0.starts_with("MIXED")) && w.operation.as_deref() == Some(o.0)))
            .map(|w| w.text.clone())
            .collect();
        (warnings, programs.iter().map(|p| p.text.as_str()).collect())
    };
    let texts = |ops: &[Op<'_>]| post(ops).0;
    let (computer, wear, inverse) = (Compensation::Computer, Compensation::Wear, Compensation::InverseWear);
    let probe = ("CHECK", "probe", computer, false, 0.005);
    // Both cuts in wear comp: only the first-run note, and G41 with T1's own D in both cuts.
    let (t, program) = post(&[("SFN", "em", wear, true, 0.005), probe, ("FN", "em", wear, true, 0.0)]);
    assert!(t.len() == 1 && t[0].contains("single-block"), "{t:?}");
    let at = program.find("P9814").unwrap();
    assert!(program[..at].contains("G41 D1 ") && program[at..].contains("G41 D1 "), "{program}");
    assert!(program[at..].lines().next().unwrap().contains("T1. "), "{program}");
    // Neither in comp: the finish wouldn't see the correction, so none is written; the size is
    // checked to the same limit.
    let (t, program) = post(&[("SFN", "em", computer, false, 0.005), probe, ("FN", "em", computer, false, 0.0)]);
    assert!(t.len() == 1 && t[0].contains("doesn't correct T1") && t[0].contains("`FN`") && t[0].contains("to Wear"), "{t:?}");
    let checked = |program: &str| {
        let line = program.lines().find(|l| l.contains("P9814")).unwrap_or_default().to_string();
        assert!(line.contains("H0.005") && !line.contains(" T1.") && !line.contains(" U0"), "{line}");
        assert!(!program.contains("TOOL CORRECTION"), "{program}");
    };
    checked(&program);
    // Asked for on the finish, but no cut got it (no room for the leads): as bad as Computer,
    // with no advice to set what is already set.
    let (t, program) = post(&[("SFN", "em", wear, true, 0.005), probe, ("FN", "em", wear, false, 0.0)]);
    assert!(t.len() == 1 && t[0].contains("got no G41/G42") && !t[0].contains("to Wear"), "{t:?}");
    checked(&program);
    // One of the two finishes follows D: corrected, and the other is named. The semi-finish cut
    // without comp is named too.
    let fn2 = ("FN2", "em", wear, false, 0.0);
    let (t, program) = post(&[("SFN", "em", computer, false, 0.005), probe, ("FN", "em", wear, true, 0.0), fn2]);
    assert!(t.len() == 3 && t[1].contains("`SFN`") && t[1].contains("twice") && t[2].contains("not for `FN2`:"), "{t:?}");
    assert!(program.contains("T1. V0. U0.005"), "{program}");
    // G41 on one loop of a cut and no room on another: said on the probe and on the cut itself,
    // whether the cut made the size or takes the correction.
    let (t, program) = post(&[("MIXED SFN", "em", wear, true, 0.005), probe, ("MIXED FN", "em", wear, true, 0.0)]);
    let has = |words: &[&str]| t.iter().filter(|w| words.iter().all(|x| w.contains(x))).count();
    assert_eq!((has(&["corrects T1", "some loops of `MIXED SFN`"]), has(&["corrects T1", "some loops of `MIXED FN`"])), (1, 1), "{t:?}");
    assert_eq!(has(&["the one at", "is cut without G41"]), 2, "{t:?}");
    assert!(program.contains("T1. V0. U0.005"), "{program}");
    // Inverse wear corrects the wrong way, before the probe and after it.
    let t = texts(&[("SFN", "em", inverse, true, 0.005), probe, ("FN", "em", inverse, true, 0.0)]);
    assert!(t.len() == 3 && t[1].contains("`SFN`") && t[2].contains("`FN`") && t[1..].iter().all(|w| w.contains("wrong way")), "{t:?}");
    // The semi-finish leaves .010 now, the probe still expects .005.
    let t = texts(&[("SFN", "em", wear, true, 0.01), probe, ("FN", "em", wear, true, 0.0)]);
    assert!(t.len() == 2 && t[1].contains(".005 in left on each wall") && t[1].contains("`SFN` leaves ") && t[1].contains(".01 in"), "{t:?}");
    // Nothing cut before or after.
    let t = texts(&[probe]);
    assert!(t.len() == 3 && t[1].contains("cuts nothing before") && t[2].contains("cuts nothing after"), "{t:?}");
    // Two corrections in a row off one cut.
    let t = texts(&[("SFN", "em", wear, true, 0.005), probe, ("AGAIN", "probe", computer, false, 0.005), ("FN", "em", wear, true, 0.0)]);
    assert!(t.iter().filter(|w| w.contains("a second time")).count() == 1, "{t:?}");
}

/// The shop's bore checks that correct a tool print the result too: `G65 P9814 D0.6016 Q0.4 T4.
/// V0. W2.` (Bill's read-only search of the shop's programs, 2026-12-20). The operation's print
/// setting is the manual's W (p. 3-3): W1. next feature, W2. next component; off writes none.
#[test]
fn a_probe_that_prints_its_result_ends_each_cycle_with_w() {
    use solidcraft_cam_model::{Probe, ProbeCycle, ProbeKind, ProbePrint, ProbeUpdate};
    let moves = vec![
        rapid(p(2.0, 1.0, 1.0)),
        guarded(p(2.0, 1.0, -0.25)),
        probe_updating(
            p(2.0, 1.0, -0.25),
            ProbeCycle::Bore { diameter: 0.75 * IN },
            ProbeUpdate::ToolOffset { tool: "em".into(), null_band: 0.0, limit: 0.01 * IN },
        ),
        guarded(p(2.0, 1.0, 1.0)),
    ];
    let posted = |print: ProbePrint| {
        let mut s = setup(54);
        let mut op = operation("Check bore", Compensation::Computer);
        op.name = "Check bore".into();
        op.kind = OperationKind::ThreeAxis(Strategy::Probe(Probe {
            probe: ProbeKind::Bore,
            target: vec!["part::bore".into()],
            overtravel: 10.16,
            feed: 1016.0,
            clearance: 5.08,
            from_stock: false,
            picks: Vec::new(),
            stock_left: 0.0,
            update: ProbeUpdate::ToolOffset { tool: "em".into(), null_band: 0.0, limit: 0.01 * IN },
            angle: Default::default(),
            print,
            depth: None,
        }));
        s.operations.push(op);
        run_setup(&vf2(), &s, &probe_tools(), &[probe_path("Check bore", moves.clone())], PostOptions::default(), None)
            .unwrap_or_else(|e| panic!("{e}"))
    };
    assert_block(&posted(ProbePrint::NextComponent), &["G65 P9814 D0.75 Q0.4 T1. V0. U0.01 W2."]);
    assert_block(&posted(ProbePrint::NextFeature), &["G65 P9814 D0.75 Q0.4 T1. V0. U0.01 W1."]);
    let off = posted(ProbePrint::Off);
    assert_block(&off, &["G65 P9814 D0.75 Q0.4 T1. V0. U0.01"]);
    assert!(!off.contains(" W"), "{off}");
}

#[test]
fn metric_probing_writes_millimetres_and_a_shifted_plane_shifts_the_target() {
    use solidcraft_cam_model::{ProbeAxis, ProbeCycle};
    // The plane sits 1 in along +X from the setup's origin, square to it: the face at plane X0.5 in
    // is at setup X 1.5 in = 38.1 mm; the start at plane (-0.5, 0, -0.25) in is setup (12.7, 0, -6.35) mm.
    let mut tp = probe_path(
        "Probe side",
        vec![
            rapid(p(-0.5, 0.0, 0.5)),
            guarded(p(-0.5, 0.0, -0.25)),
            probe_at(p(-0.5, 0.0, -0.25), ProbeCycle::Surface { axis: ProbeAxis::X, target: 0.5 * IN }),
            guarded(p(-0.5, 0.0, 0.5)),
        ],
    );
    tp.work_plane = Some((p(1.0, 0.0, 0.0), [1.0, 0.0, 0.0], UP));
    let options = PostOptions { units: Units::Millimetre, ..PostOptions::default() };
    let text = post_probe(54, tp, options).unwrap_or_else(|e| panic!("{e}"));
    assert_block(&text, &["G21"]);
    assert_block(
        &text,
        &["G00 G90 G54 X12.7 Y0.", "G43 H24 Z12.7", "G54", "G65 P9832", "G65 P9810 X12.7 Y0. Z-6.35 F1016.", "G65 P9811 X38.1 Q10.16 S1."],
    );
    assert_block(&text, &["G65 P9810 X12.7 Y0. Z12.7 F1016.", "G65 P9833"]);
}

#[test]
fn probing_that_cannot_run_safely_is_refused_with_its_reason() {
    use solidcraft_cam_model::{ProbeAxis, ProbeCycle};
    let ok = || {
        vec![rapid(p(0.0, 0.0, 1.0)), guarded(p(0.0, 0.0, 0.4)), probe_at(p(0.0, 0.0, 0.4), ProbeCycle::Surface { axis: ProbeAxis::Z, target: 0.0 })]
    };
    let why = |tp: Toolpath| match post_probe(54, tp, PostOptions::default()) {
        Err(PostError::Toolpath(_, why)) => why,
        other => panic!("expected a refusal, got {other:?}"),
    };
    assert!(post_probe(54, probe_path("Probe", ok()), PostOptions::default()).is_ok());
    let mut spin = probe_path("Probe", ok());
    spin.spindle_rpm = 1000.0;
    assert!(why(spin).contains("spindle"));
    let mut wet = probe_path("Probe", ok());
    wet.coolant = Coolant::Flood;
    assert!(why(wet).contains("coolant"));
    let mut em = probe_path("Probe", ok());
    em.tool = "em".into();
    assert!(why(em).contains("probe tool"));
    let mut cut = ok();
    cut.push(line(p(1.0, 0.0, 0.4), 10.0));
    assert!(why(probe_path("Probe", cut)).contains("only those"));
    let mut turned = probe_path("Probe", ok());
    turned.work_plane = Some(([0.0; 3], [0.0, 1.0, 0.0], [1.0, 0.0, 0.0]));
    assert!(why(turned).contains("turned"));
    // A bore narrower than the stylus cannot be run at all.
    let narrow = vec![rapid(p(0.0, 0.0, 1.0)), probe_at(p(0.0, 0.0, -0.25), ProbeCycle::Bore { diameter: 5.0 })];
    assert!(why(probe_path("Probe", narrow)).contains("cannot run"));
    // After P9832 a rapid may not go below the height the probe was turned on at (1 in here):
    // move 3 drops to 0.5 in as a G00 and is refused by number.
    let low = vec![rapid(p(0.0, 0.0, 1.0)), rapid(p(2.0, 0.0, 1.0)), rapid(p(2.0, 0.0, 0.5))];
    let w = why(probe_path("Probe", low));
    assert!(w.contains("move 3 is a rapid below"), "{w}");
    // At or above it, rapids stay rapids.
    let high = vec![rapid(p(0.0, 0.0, 1.0)), rapid(p(2.0, 0.0, 1.5)), rapid(p(2.0, 0.0, 1.0))];
    assert!(post_probe(54, probe_path("Probe", high), PostOptions::default()).is_ok());
    // A tilted tool axis would need TCPC, which probing never uses.
    let mut tilted = ok();
    tilted.push(Move { axis: [0.0, 1.0, 0.0], ..rapid(p(0.0, 0.0, 1.0)) });
    assert!(why(probe_path("Probe", tilted)).contains("tilt"));
}

#[test]
fn engraving_the_control_cannot_cut_is_refused_with_its_reason() {
    let refuse = |m: Move| {
        let e = run_with(&vf2(), 54, &[path("Mark", "em", 10_000.0, vec![rapid(p(0.0, 0.0, 0.1)), m])], PostOptions::default(), None);
        match e {
            Err(PostError::Toolpath(op, why)) => {
                assert_eq!(op, "Mark");
                why
            }
            other => panic!("expected a refusal, got {other:?}"),
        }
    };
    // A parenthesis would end the G47 comment early.
    assert!(refuse(engrave(text("A (B)"), p(0.0, 0.0, 0.0), 0.125, 0.0, 0.005, 0.1, false)).contains("can't cut ( )"));
    assert!(refuse(engrave(text("  "), p(0.0, 0.0, 0.0), 0.125, 0.0, 0.005, 0.1, false)).contains("type the text"));
    assert!(refuse(engrave(EngraveContent::SerialNumber { digits: 0 }, p(0.0, 0.0, 0.0), 0.125, 0.0, 0.005, 0.1, false)).contains("1 to 9 digits"));
    // An R plane below the face: the cycle reaches R at rapid. Posted as asked, with a warning
    // (George's go-through rule, 2026-12-08).
    let low = path("Mark", "em", 10_000.0, vec![rapid(p(0.0, 0.0, 0.1)), engrave(text("A"), p(0.0, 0.0, 0.0), 0.125, 0.0, 0.005, -0.1, false)]);
    let (text_low, warnings) = run_warned(&vf2(), &setup(54), &tools(), &[low], PostOptions::default(), None).unwrap_or_default();
    assert!(text_low.contains("G47"), "{text_low}");
    assert!(matches!(&warnings[..], [w] if !w.left_out && w.text.contains("below the face")), "{warnings:?}");
    assert!(refuse(engrave(text("A"), p(0.0, 0.0, 0.0), 0.0001, 0.0, 0.005, 0.1, false)).contains("0.001 in"));
    assert!(refuse(engrave(text("A"), p(0.0, 0.0, 0.0), 0.125, 400.0, 0.005, 0.1, false)).contains("-360 to 360"));
    assert!(refuse(engrave(text("A"), p(0.0, 0.0, 0.0), 0.125, 0.0, 0.0, 0.1, false)).contains("depth"));
}

#[test]
fn the_shops_habits_tool_list_zmin_name_before_the_stop_and_the_next_tool_staged_while_probing() {
    use solidcraft_cam_model::{ProbeAxis, ProbeCycle};
    // The shop's posted programs (the trial part, VF-2SS): the tool list gives each tool's
    // lowest tip Z, a drill's tip angle, and the operation's name comes before M01 and M06; the
    // probe calls up the next tool after its G43, like every other tool.
    let mut t = probe_tools();
    t[1].tip_angle = Some(135f64.to_radians());
    let probe = probe_path(
        "Probe web",
        vec![
            rapid(p(0.0, -0.5, 2.0)),
            guarded(p(0.0, -0.5, 1.8)),
            probe_at(p(0.0, -0.5, 1.8), ProbeCycle::Web { axis: ProbeAxis::X, width: 2.25 * IN, z: 1.4 * IN }),
            rapid(p(0.0, -0.5, 2.0)),
        ],
    );
    // A hole 0.25 deep from Z1.4 bottoms at Z1.15; a half-circle lead of radius 0.1 in the XZ
    // plane about Z1.6 dips to Z1.5 although both its ends are at Z1.6.
    let drill = path(
        "Drill",
        "drill",
        4000.0,
        vec![rapid(p(0.75, -0.5, 2.0)), cycle(p(0.75, -0.5, 1.4), DrillCycle::Drill { dwell_s: 0.0 }, 0.25, 1.8, 14.0)],
    );
    let lead = path(
        "Face",
        "em",
        3000.0,
        vec![
            rapid(p(1.1, 0.0, 2.0)),
            line(p(1.1, 0.0, 1.6), 20.0),
            arc(p(0.9, 0.0, 1.6), p(1.0, 0.0, 1.6), [0.0, 1.0, 0.0], true, 20.0),
            line(p(0.0, 0.0, 1.6), 20.0),
        ],
    );
    let options = PostOptions { optional_stop: true, ..PostOptions::default() };
    let (text, _) = run_warned(&vf2(), &setup(56), &t, &[probe, lead.clone(), drill.clone()], options, None).unwrap_or_default();
    assert_block(
        &text,
        &[
            // By tool number, as the shop's programs list them.
            "(T1 D=0.5 CR=0. - ZMIN=1.5 - 1/2 FLAT EM)",
            "(T2 D=0.201 CR=0. TIP=135DEG - ZMIN=1.15 - #7 DRILL)",
            "(T24 D=0.2362 CR=0. - ZMIN=1.4 - OMP40-2 6MM PROBE)",
        ],
    );
    assert_block(&text, &["G43 H24 Z2.", "T1", "G56", "G65 P9832"]);
    assert_block(&text, &["G65 P9812 X2.25 Z1.4 Q0.4 R0.2 S3."]);
    assert_block(&text, &["G00 G53 Z0.", "(FACE)", "M01", "T1 M06"]);
    assert_block(&text, &["G00 G53 Z0.", "(DRILL)", "M01", "T2 M06"]);
    // The program starts with the probe, so its last tool stages the probe for the next run
    // (George, 2026-12-21: always, as the shop's programs do).
    let last = text.split("T2 M06").nth(1).unwrap_or_default();
    assert!(last.lines().any(|l| l.trim() == "T24"), "{last}");
    // It reads back clean through the Haas reader: the staged T24 changes no tool (no M06), so
    // the drill's moves stay the drill's, and nothing is unread (only the probe cycles are not
    // followed, as always).
    let r = crate::haas::read_back(&text, &vf2(), &["Probe web", "Face", "Drill"]);
    assert!(!r.findings.iter().any(|f| matches!(f, solidcraft_cam_model::NcFinding::Unread { .. })), "{:?}", r.findings);
    let drilled: Vec<Option<u32>> = r.motions.iter().filter(|m| m.section.as_deref() == Some("DRILL")).map(|m| m.tool).collect();
    // (The first is the tool change itself, still under the old tool.)
    assert!(drilled.len() > 2 && drilled.iter().skip(1).all(|t| *t == Some(2)), "{drilled:?}");
    assert_eq!(r.motions.last().and_then(|m| m.tool), Some(2), "the staged probe is not loaded");
    // A program that doesn't start with a probe stages nothing after its last tool.
    let (plain, _) = run_warned(&vf2(), &setup(56), &t, &[lead, drill], PostOptions::default(), None).unwrap_or_default();
    let last = plain.split("T2 M06").nth(1).unwrap_or_default();
    assert!(!last.lines().any(|l| l.trim().starts_with('T')), "{last}");
}

#[test]
fn hostile_toolpaths_never_panic() {
    let junk = [f64::NAN, f64::INFINITY, -f64::INFINITY, 0.0, -1.0, 1.0e300, -1.0e-300, 1.0];
    for (i, &v) in junk.iter().enumerate() {
        let w = junk.get((i + 3) % junk.len()).copied().unwrap_or(0.0);
        let cycles = [
            DrillCycle::Drill { dwell_s: v },
            DrillCycle::Peck { peck: v },
            DrillCycle::ChipBreak { peck: w },
            DrillCycle::Tap { rigid: false },
            DrillCycle::Bore { dwell_s: w },
        ];
        for c in cycles {
            let moves = vec![
                section("x", v > 0.0),
                Move { role: solidcraft_cam_model::MoveRole::Auto, kind: MoveKind::Rapid, to: [v, w, v], axis: [w, v, 1.0], feed: v },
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
                Move { role: solidcraft_cam_model::MoveRole::Auto, kind: MoveKind::Linear, to: [1.0, 2.0, 3.0], axis: [v, 0.0, w], feed: w },
            ];
            let mut tp = path("Junk", "tap", v, moves);
            tp.work_plane = Some(([v, 0.0, 0.0], [w, 1.0, 0.0], [v, w, 1.0]));
            let options = PostOptions { max_arc_sweep: Some(v), chord_tolerance: w, ..PostOptions::default() };
            for m in [vf2(), umc()] {
                let _ = run_with(&m, 54, std::slice::from_ref(&tp), options.clone(), Some(&TestTable));
            }
        }
    }
}

#[test]
fn a_cycle_r_plane_is_an_absolute_height_at_or_above_the_hole_top() {
    // A hole whose top is 0.25" down: 0.5" deep puts the bottom at Z-0.75; the R plane stays at
    // Z0.1.
    let drill = DrillCycle::Drill { dwell_s: 0.0 };
    let text = run(&vf2(), &[path("Step hole", "drill", 2000.0, vec![rapid(p(0.0, 0.0, 1.0)), cycle(p(0.0, 0.0, -0.25), drill, 0.5, 0.1, 5.0)])]);
    assert_block(&text, &["G43 H2 Z1. M08", "G98 G81 X0. Y0. Z-0.75 R0.1 F5."]);
    // The cycle reaches R at rapid: an R between the top and the bottom, or at the bottom,
    // rapids the drill into the part. Posted as asked, with a warning (George's go-through rule,
    // 2026-12-08). An R exactly at the top gets none.
    for r in [-0.5, -0.1] {
        let bad = [path("Bad", "drill", 2000.0, vec![cycle(p(0.0, 0.0, 0.0), drill, 0.5, r, 5.0)])];
        let (text, warnings) = run_warned(&vf2(), &setup(54), &tools(), &bad, PostOptions::default(), None).unwrap_or_default();
        assert!(text.contains("G81"), "R {r}: {text}");
        assert!(matches!(&warnings[..], [w] if !w.left_out && w.text.contains("below the hole's top")), "R {r}: {warnings:?}");
    }
    let flush =
        run_with(&vf2(), 54, &[path("Flush", "drill", 2000.0, vec![cycle(p(0.0, 0.0, 0.0), drill, 0.5, 0.0, 5.0)])], PostOptions::default(), None);
    assert!(flush.is_ok(), "{flush:?}");
}

#[test]
fn a_rapid_that_moves_z_and_xy_rises_first_and_descends_last() {
    // Out of one pocket at Z-0.1 to clearance over the next: Z up first, then across. Then down
    // over a new spot: across first, then Z down.
    let moves = vec![
        rapid(p(0.0, 0.0, 0.1)),
        line(p(0.0, 0.0, -0.1), 10.0),
        rapid(p(2.0, 1.0, 0.5)),
        rapid(p(3.0, 1.0, 0.1)),
        // Only Z, then only XY: one block each, as given.
        rapid(p(3.0, 1.0, 0.5)),
        rapid(p(4.0, 1.0, 0.5)),
    ];
    let text = run(&vf2(), &[path("Pockets", "em", 5000.0, moves)]);
    assert_block(&text, &["G01 Z-0.1 F10.", "G00 Z0.5", "X2. Y1.", "X3.", "Z0.1", "Z0.5", "X4."]);
}

#[test]
fn drilling_after_a_cycle_continues_from_the_initial_level() {
    // G98 brings the drill back to the level it started the cycle from (Z1.), so the next rapid
    // over a higher spot rises first and a lower one moves across first.
    let drill = DrillCycle::Drill { dwell_s: 0.0 };
    let moves = vec![rapid(p(0.0, 0.0, 1.0)), cycle(p(0.0, 0.0, 0.0), drill, 0.25, 0.1, 5.0), rapid(p(1.0, 1.0, 0.2))];
    let text = run(&vf2(), &[path("Holes", "drill", 2000.0, moves)]);
    assert_block(&text, &["G98 G81 X0. Y0. Z-0.25 R0.1 F5.", "G80", "G00 X1. Y1.", "Z0.2"]);
}

#[test]
fn a_feed_over_the_machine_maximum_is_cut_to_it_and_said_once() {
    let moves = vec![rapid(p(0.0, 0.0, 0.1)), line(p(1.0, 0.0, 0.1), 2000.0), line(p(2.0, 0.0, 0.1), 3000.0)];
    let text = run(&vf2(), &[path("Fast", "em", 5000.0, moves)]);
    assert_block(&text, &["(FEED LIMITED TO MACHINE MAXIMUM F1000.)", "G01 X1. F1000.", "X2."]);
    assert_eq!(text.matches("FEED LIMITED").count(), 1, "{text}");
}

#[test]
fn the_real_umc_750_kinematics_turn_a_side_face_to_b90() {
    // Stream D's UMC-750: B+90 turns the platter to face -X, so a tool axis along +X is B90 C0,
    // and a point (x, y, z) on the table turns to (-z, y, x): the same numbers as the test table's
    // B-90 above.
    let machine = solidcraft_cam_kinematics::umc_750();
    let kin = match solidcraft_cam_kinematics::TableTable::new(&machine, solidcraft_cam_kinematics::WorkOffset::default()) {
        Ok(k) => k,
        Err(e) => panic!("UMC-750 kinematics: {e}"),
    };
    let mut tp = path("Side hole", "drill", 3000.0, vec![cycle([0.0; 3], DrillCycle::Drill { dwell_s: 0.0 }, 0.25, 0.1, 5.0)]);
    tp.work_plane = Some((p(1.0, 0.0, -0.5), [0.0, 1.0, 0.0], [1.0, 0.0, 0.0]));
    let mut m = machine.clone();
    m.post = "haas-ngc".into();
    let text = match run_with(&m, 54, &[tp], PostOptions::default(), Some(&kin)) {
        Ok(t) => t,
        Err(e) => panic!("post failed: {e}"),
    };
    assert_block(&text, &["G00 G90 G54 B90. C0.", "G254", "X0.5 Y0. S3000 M03", "G43 H2 Z1.1 M08", "G98 G81 X0.5 Y0. Z0.75 R1.1 F5."]);
}

#[test]
fn the_real_umcs_post_brake_codes_by_default() {
    // The shop's UMC programs all post clamp codes, and George confirmed (2026-12-06) B is the
    // 4th axis (M10/M11) and C the 5th (M12/M13): both UMCs' post defaults turn the brakes on.
    for machine in [solidcraft_cam_kinematics::umc_750(), solidcraft_cam_kinematics::umc_500()] {
        assert!(machine.post_defaults.rotary_clamps, "{}", machine.name);
        let kin = match solidcraft_cam_kinematics::TableTable::new(&machine, solidcraft_cam_kinematics::WorkOffset::default()) {
            Ok(k) => k,
            Err(e) => panic!("{} kinematics: {e}", machine.name),
        };
        let mut tp = path("Side hole", "drill", 3000.0, vec![cycle([0.0; 3], DrillCycle::Drill { dwell_s: 0.0 }, 0.25, 0.1, 5.0)]);
        tp.work_plane = Some((p(1.0, 0.0, -0.5), [0.0, 1.0, 0.0], [1.0, 0.0, 0.0]));
        let mut m = machine.clone();
        m.post = "haas-ngc".into();
        let options = PostOptions { sequence_numbers: None, ..m.post_defaults.clone() };
        let text = run_with(&m, 54, &[tp], options, Some(&kin)).unwrap_or_else(|e| panic!("post failed: {e}"));
        assert_block(&text, &["M11", "M13", "G00 G90 G54 B90. C0.", "M10", "M12", "G254"]);
    }
}

#[test]
fn every_haas_starts_from_the_shops_own_program_habits() {
    // The shop's Haas programs (Fusion survey, 99 programs; the trial part on the VF-2SS):
    // block numbers from N10 by 5, an optional stop before every tool change but the first, the
    // next tool called up after G43, and the table brought forward at the end.
    let machines: Vec<Machine> = solidcraft_cam_kinematics::haas_verticals()
        .into_iter()
        .chain([solidcraft_cam_kinematics::umc_750(), solidcraft_cam_kinematics::umc_500()])
        .collect();
    for m in &machines {
        let d = &m.post_defaults;
        assert!(
            d.sequence_numbers == Some(5)
                && d.sequence_start == Some(10)
                && d.optional_stop
                && d.prestage_next_tool
                && d.park_at_end == ParkAtEnd::TableForward
                && d.smoothing == Some(ControlSmoothing { rough: 2, finish: 3, tolerance: None, face: Some(1) }),
            "{}: {d:?}",
            m.name
        );
        d.check_for(m).unwrap_or_else(|e| panic!("{}: {e}", m.name));
    }
    let m = solidcraft_cam_kinematics::vf_2ss();
    let cut = |op: &str, tool: &str| path(op, tool, 3000.0, vec![rapid(p(0.0, 0.0, 1.0)), line(p(1.0, 0.0, 1.0), 20.0)]);
    let paths = [cut("Face", "em"), cut("Spot", "drill")];
    let text = run_with(&m, 54, &paths, m.post_defaults.clone(), None).unwrap_or_else(|e| panic!("{e}"));
    assert!(text.lines().find(|l| l.starts_with('N')) == Some("N10 G20"), "{text}");
    assert_block(&text, &["N60 M05", "N65 G00 G53 Z0.", "(SPOT)", "N70 M01", "N75 T2 M06"]);
    assert_block(&text, &["N30 G00 G90 G54 X0. Y0. S3000 M03", "N35 G187 P2"]);
    // An operation that only drills puts the control's own smoothing back first.
    let holes = path("Drill", "drill", 3000.0, vec![cycle(p(0.0, 0.0, 0.0), DrillCycle::Drill { dwell_s: 0.0 }, 0.25, 0.1, 5.0)]);
    let text = run_with(&m, 54, &[cut("Face", "em"), holes], m.post_defaults.clone(), None).unwrap_or_else(|e| panic!("{e}"));
    let after = text.split("T2 M06").nth(1).unwrap_or_default();
    assert!(after.contains(" G187\n") && !after.contains("G187 P"), "{text}");
    assert!(text.contains("G53 Y0.\nN") && text.trim_end().ends_with("M30\n\n%"), "{text}");
}

fn operation(id: &str, compensation: Compensation) -> Operation {
    let passes = Passes {
        top: 0.0,
        bottom: -2.54,
        stepdown: 1.0,
        stepover: 5.0,
        radial_stock_to_leave: 0.0,
        axial_stock_to_leave: 0.0,
        clearance_height: 25.4,
        retract_height: 2.54,
        ramp_angle: None,
        lead_radius: 0.0,
        helix_diameter: None,
        feed_height: None,
        height_refs: None,
        leads: None,
        overlap: 0.0,
    };
    Operation {
        fixture_avoid: None,
        fixtures_ignored: Vec::new(),
        model: None,
        id: id.into(),
        name: format!("{id} name"),
        tool: "em".into(),
        preset: None,
        spindle_rpm: 5000.0,
        cutting_feed: 500.0,
        plunge_feed: 250.0,
        coolant: Coolant::Flood,
        compensation,
        kind: OperationKind::ThreeAxis(Strategy::Face { passes, ends: None, finish_depth: 0.0, direction: Default::default(), outline: Vec::new(), boundary: None }),
        suppressed: false,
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

/// The end-to-end trial: a toolpath names its operation by id (`op-8`), and the program
/// must call it by the operation's name, as the shop's programs do (`(Face1)`), and so must the
/// left-out comment, while the warning keeps the id for the caller to name.
#[test]
fn the_program_calls_each_operation_by_its_name() {
    let moves = || vec![rapid(p(0.0, 0.0, 1.0)), line(p(1.0, 0.0, 1.0), 10.0)];
    let mut s = setup(54);
    let mut face = operation("op-8", Compensation::Computer);
    face.name = "Face1".into();
    let mut empty = operation("op-12", Compensation::Computer);
    empty.name = "Bore1".into();
    s.operations = vec![face, empty];
    let paths = [path("op-8", "em", 5000.0, moves()), path("op-8", "em", 5000.0, moves()), path("op-12", "em", 5000.0, vec![])];
    let (text, warnings) = run_warned(&vf2(), &s, &tools(), &paths, PostOptions::default(), None).unwrap_or_default();
    assert!(text.contains("(FACE1)") && text.contains("(BORE1 LEFT OUT: BORE1 HAS NO MOVES)"), "{text}");
    assert!(!text.to_lowercase().contains("op-"), "{text}");
    assert!(warnings.iter().any(|w| w.left_out && w.operation.as_deref() == Some("op-12")), "{warnings:?}");
}

/// Iggy, after a comparison with the shop's program: the shop's programs face at G187 P1. A facing operation
/// is smoothed at `face` throughout, its finishing passes included; other operations keep P2/P3.
#[test]
fn a_facing_operation_is_smoothed_at_the_face_level() {
    let moves = |finish: bool| vec![section("Pass", finish), rapid(p(0.0, 0.0, 1.0)), line(p(1.0, 0.0, 1.0), 10.0)];
    let mut face = path("Face", "em", 5000.0, moves(false));
    face.moves.extend([section("Last", true), line(p(2.0, 0.0, 1.0), 10.0)]);
    let contour = path("Contour", "em", 5000.0, moves(false));
    let mut s = setup(54);
    s.operations = vec![operation("Face", Compensation::Computer)];
    let shop = solidcraft_cam_kinematics::haas_shop_post_defaults();
    let text = run_setup(&vf2(), &s, &tools(), &[face.clone(), contour.clone()], shop.clone(), None).unwrap_or_default();
    let blocks: Vec<&str> = text.lines().filter(|l| l.contains("G187")).map(|l| l.split_once(' ').map_or(l, |(_, b)| b)).collect();
    assert_eq!(blocks, ["G187 P1", "G187 P2"], "{text}");
    // On a 3+2 plane it is still facing.
    if let Some(op) = s.operations.first_mut()
        && let OperationKind::ThreeAxis(strategy) = op.kind.clone()
    {
        op.kind = OperationKind::Positional { origin: [0.0; 3], x_axis: [1.0, 0.0, 0.0], z_axis: [0.0, 0.0, 1.0], strategy };
    }
    let text = run_setup(&vf2(), &s, &tools(), &[face.clone()], shop.clone(), None).unwrap_or_default();
    assert!(text.contains("G187 P1") && !text.contains("G187 P3"), "{text}");
    // With no face level, facing is smoothed like any other operation.
    let mut plain = shop;
    plain.smoothing = plain.smoothing.map(|c| ControlSmoothing { face: None, ..c });
    let text = run_setup(&vf2(), &s, &tools(), &[face], plain, None).unwrap_or_default();
    assert!(!text.contains("G187 P1") && text.contains("G187 P2") && text.contains("G187 P3"), "{text}");
}

#[test]
fn a_split_job_stages_the_probe_only_at_the_end_of_its_last_program() {
    use solidcraft_cam_model::{ProbeAxis, ProbeCycle};
    // Probe, then T1 on the changer, a hand-loaded T9, then T2: three programs. Only the last
    // program's last tool stages the probe the first program starts with (Verify Vera, #614).
    let mut t = probe_tools();
    let mut big = tool("big", 9, ToolKind::FaceMill, 4.0 * IN, "4IN FACE MILL");
    big.manual_tool_change = true;
    t.push(big);
    let face = |op: &str, id: &str| path(op, id, 1000.0, vec![rapid(p(0.0, 0.0, 1.0)), line(p(1.0, 0.0, 1.0), 10.0)]);
    let probe = probe_path(
        "Probe top",
        vec![
            rapid(p(1.0, 1.0, 1.0)),
            guarded(p(1.0, 1.0, 0.4)),
            probe_at(p(1.0, 1.0, 0.4), ProbeCycle::Surface { axis: ProbeAxis::Z, target: 0.0 }),
            rapid(p(1.0, 1.0, 1.0)),
        ],
    );
    let paths = [probe, face("Rough", "em"), face("Face", "big"), face("Spot", "drill")];
    let (m0, s0) = (vf2(), setup(54));
    let programs = post_programs(&PostJob {
        program_number: 1001,
        comment: "Plate".into(),
        machine: &m0,
        tools: &t,
        setups: vec![PostSetup { setup: &s0, toolpaths: &paths }],
        kinematics: None,
        options: PostOptions::default(),
        program_names: Vec::new(),
        part_file: None,
    })
    .unwrap_or_else(|e| panic!("post failed: {e}"));
    assert_eq!(programs.len(), 3);
    let after = |text: &str, change: &str| text.split(change).nth(1).unwrap_or_default().lines().any(|l| l.trim() == "T24");
    // Program 1 ends on T1 without staging the probe; the hand-loaded program stages nothing.
    assert!(!after(&programs[0].text, "T1 M06"), "{}", programs[0].text);
    assert!(!programs[1].text.lines().any(|l| l.trim() == "T24"), "{}", programs[1].text);
    // The last program's last tool stages it.
    assert!(after(&programs[2].text, "T2 M06"), "{}", programs[2].text);
}

#[test]
fn a_hand_loaded_tool_gets_a_program_of_its_own_in_machining_order() {
    // T1, T2 on the changer, then a hand-loaded T9, then T3: three programs, O01001 to O01003.
    let mut t = tools();
    let mut big = tool("big", 9, ToolKind::FaceMill, 4.0 * IN, "4IN FACE MILL");
    big.manual_tool_change = true;
    t.push(big);
    let face = |op: &str, id: &str| path(op, id, 1000.0, vec![rapid(p(0.0, 0.0, 1.0)), line(p(1.0, 0.0, 1.0), 10.0)]);
    let paths = [face("Rough", "em"), face("Spot", "drill"), face("Face", "big"), face("Tap", "tap")];
    let (m0, s0) = (vf2(), setup(54));
    let programs = match post_programs(&PostJob {
        program_number: 1001,
        comment: "Plate".into(),
        machine: &m0,
        tools: &t,
        setups: vec![PostSetup { setup: &s0, toolpaths: &paths }],
        kinematics: None,
        options: PostOptions::default(),
        program_names: Vec::new(),
        part_file: None,
    }) {
        Ok(p) => p,
        Err(e) => panic!("post failed: {e}"),
    };
    let summary: Vec<(u32, &str, Option<u32>)> = programs.iter().map(|p| (p.number, p.name.as_str(), p.hand_loaded_tool)).collect();
    assert_eq!(summary, [(1001, "Plate", None), (1002, "Plate - T9 BY HAND", Some(9)), (1003, "Plate", None)]);
    let [first, hand, last] = [&programs[0].text, &programs[1].text, &programs[2].text];
    // The changer program never stages the hand-loaded tool.
    assert_block(first, &["(ROUGH)", "T1 M06", "(1/2 FLAT EM)"]);
    assert_block(first, &["G43 H1 Z1. M08", "T2"]);
    assert_block(first, &["(SPOT)", "T2 M06", "(#7 DRILL)"]);
    assert!(!first.contains("T9") && !first.contains("T3"), "{first}");
    let expected = "%
O01002 (PLATE - T9 BY HAND)
(HAAS VF-2SS)
(T9 D=4. CR=0. - ZMIN=1. - 4IN FACE MILL)
G20
G00 G17 G40 G49 G80 G90 G94 G98
(OP10 - TOP)
G00 G53 Z0.

(FACE)
(PUT T2 AWAY, LOAD T9 BY HAND)
(T9 IN THE SPINDLE - 4IN FACE MILL)
G00 G90 G54 X0. Y0. S1000 M03
G43 H9 Z1. M08
G01 X1. F10.

M09
M05
G00 G53 Z0.
(REMOVE T9 FROM THE SPINDLE)
(PUT T2 BACK BEFORE THE NEXT PROGRAM)
M30

%
";
    assert_eq!(hand, expected);
    // The changer program after it starts afresh, lists only its own tool, and changes to it.
    assert_block(
        last,
        &[
            "O01003 (PLATE)",
            "(HAAS VF-2SS)",
            "(T3 D=0.25 CR=0. - ZMIN=1. - 1/4-20 TAP)",
            "G20",
            "G00 G17 G40 G49 G80 G90 G94 G98",
            "(OP10 - TOP)",
            "G00 G53 Z0.",
            "(TAP)",
            "T3 M06",
            "(1/4-20 TAP)",
        ],
    );
    // One program is not enough for this job.
    let single = run_setup(&vf2(), &setup(54), &t, &paths, PostOptions::default(), None);
    assert_eq!(single, Err(PostError::SeveralPrograms(3)));
    // The numbers run out past O99999.
    let (m, s) = (vf2(), setup(54));
    let job = PostJob {
        program_number: 99_999,
        comment: "Plate".into(),
        machine: &m,
        tools: &t,
        setups: vec![PostSetup { setup: &s, toolpaths: &paths }],
        kinematics: None,
        options: PostOptions::default(),
        program_names: Vec::new(),
        part_file: None,
    };
    assert_eq!(post_programs(&job), Err(PostError::ProgramNumber(100_000)));
}

#[test]
fn an_extended_work_offset_posts_g154_p() {
    let text =
        run_with(&vf2(), 1540 + 42, &[path("Face", "em", 5000.0, vec![rapid(p(0.0, 0.0, 1.0))])], PostOptions::default(), None).unwrap_or_default();
    assert_block(&text, &["G00 G90 G154 P42 X0. Y0. S5000 M03"]);
    // P100 is past the control's P99: that setup's operations are left out, nothing else fails.
    let r = run_with(&vf2(), 1540 + 100, &[path("Face", "em", 5000.0, vec![rapid(p(0.0, 0.0, 1.0))])], PostOptions::default(), None);
    assert!(matches!(&r, Err(PostError::Toolpath(op, why)) if op == "Face" && why.contains("does not exist")), "{r:?}");
}

/// Verify Vera on #314: a work offset the control doesn't have leaves out only that setup, and a
/// setup made for another machine posts with a warning.
#[test]
fn a_setup_the_control_cannot_run_is_left_out_and_another_machines_setup_warns() {
    let ok = || vec![rapid(p(0.0, 0.0, 1.0)), line(p(1.0, 0.0, 1.0), 10.0)];
    let (m, t) = (vf2(), tools());
    let (good, mut bad) = (setup(54), setup(60));
    bad.name = "Side".into();
    let (a, b) = ([path("Face", "em", 5000.0, ok())], [path("Side face", "em", 5000.0, ok())]);
    let job = PostJob {
        program_number: 1,
        comment: "TWO SETUPS".into(),
        machine: &m,
        tools: &t,
        setups: vec![PostSetup { setup: &bad, toolpaths: &b }, PostSetup { setup: &good, toolpaths: &a }],
        kinematics: None,
        options: PostOptions::default(),
        program_names: Vec::new(),
        part_file: None,
    };
    let (text, warnings) = crate::post_with_warnings(&job).unwrap_or_default();
    assert!(
        matches!(&warnings[..], [w] if w.left_out && w.operation.as_deref() == Some("Side face") && w.text.contains("does not exist")),
        "{warnings:?}"
    );
    assert!(text.contains("(SIDE FACE LEFT OUT") && text.contains("G54 X0. Y0. S5000 M03"), "{text}");

    let mut other = setup(54);
    other.machine = Some("umc-750".into());
    let job = PostJob { setups: vec![PostSetup { setup: &other, toolpaths: &a }], ..job };
    let (text, warnings) = crate::post_with_warnings(&job).unwrap_or_default();
    assert!(text.contains("S5000 M03"), "{text}");
    assert!(matches!(&warnings[..], [w] if !w.left_out && w.operation.is_none() && w.text.contains("`umc-750`")), "{warnings:?}");
}

// ----- cutter compensation (cam-plan "Plan - Cutter compensation") ---------------------------
// A 1 in square part, corners (0, 0) and (1, 1), cut on its outside at Z-0.1 with T1 (1/2 in end
// mill, D1, radius 0.25 in), climbing: clockwise round the part, the tool on the left of the
// motion (G41). The lead-in comes straight up to the bottom wall's middle from Y-1, the lead-out
// goes back down. Every expected word is the moves' own numbers in inches.

fn mark(side: Option<solidcraft_cam_model::CompSide>) -> Move {
    Move { role: solidcraft_cam_model::MoveRole::Auto, kind: MoveKind::Compensation { side }, to: [0.0; 3], axis: UP, feed: 0.0 }
}

/// The square's moves with the given lead-in end and the wall at offset `o` (in) outside the
/// part: `o` = 0.25 is the tool centre, 0 the part edge (a Control profile).
fn square(o: f64) -> Vec<Move> {
    use solidcraft_cam_model::CompSide;
    let z = -0.1;
    vec![
        rapid(p(0.5, -1.0, 1.0)),
        rapid(p(0.5, -1.0, z)),
        mark(Some(CompSide::Left)),
        line(p(0.5, -o, z), 10.0),
        line(p(-o, -o, z), 10.0),
        line(p(-o, 1.0 + o, z), 10.0),
        line(p(1.0 + o, 1.0 + o, z), 10.0),
        line(p(1.0 + o, -o, z), 10.0),
        line(p(0.5, -o, z), 10.0),
        mark(None),
        line(p(0.5, -1.0, z), 10.0),
        rapid(p(0.5, -1.0, 1.0)),
    ]
}

fn post_comp(comp: Compensation, tp: Toolpath, machine: &Machine, options: PostOptions) -> Result<String, PostError> {
    let mut s = setup(54);
    s.operations = vec![operation("Contour", comp)];
    run_setup(machine, &s, &tools(), &[tp], options, Some(&TestTable))
}

#[test]
fn wear_comp_posts_g41_d_on_the_lead_in_and_g40_on_the_lead_out_and_inverse_wear_g42() {
    let text =
        post_comp(Compensation::Wear, path("Contour", "em", 5000.0, square(0.25)), &vf2(), PostOptions::default()).unwrap_or_else(|e| panic!("{e}"));
    assert_block(&text, &["G01 G41 D1 X0.5 Y-0.25 F10.", "X-0.25", "Y1.25", "X1.25", "Y-0.25", "X0.5", "G01 G40 X0.5 Y-1.", "G00 Z1."]);
    let text = post_comp(Compensation::InverseWear, path("Contour", "em", 5000.0, square(0.25)), &vf2(), PostOptions::default()).unwrap_or_default();
    assert_block(&text, &["G01 G42 D1 X0.5 Y-0.25 F10."]);
    assert!(!text.contains("G41"), "{text}");
    // Metric: the same in mm.
    let options = PostOptions { units: Units::Millimetre, ..PostOptions::default() };
    let text = post_comp(Compensation::Wear, path("Contour", "em", 5000.0, square(0.25)), &vf2(), options).unwrap_or_default();
    assert_block(&text, &["G01 G41 D1 X12.7 Y-6.35 F254.", "X-6.35"]);
    // Computer, the default: the same centre path without markers posts no G41/G42/G40 words.
    let plain: Vec<Move> = square(0.25).into_iter().filter(|m| !m.kind.is_marker()).collect();
    let text = post_comp(Compensation::Computer, path("Contour", "em", 5000.0, plain), &vf2(), PostOptions::default()).unwrap_or_default();
    assert_block(&text, &["G01 Y-0.25 F10.", "X-0.25"]);
    assert!(!text.contains("G41") && !text.contains("G42") && !text.lines().any(|l| l.contains("G01 G40")), "{text}");
}

/// The unit square climb-cut outside (clockwise, tool on the left) with a 0.25 in tool: the
/// centre path, with a corner arc of the tool radius round each corner, and the Control profile,
/// the sharp square with an arc of no radius at each corner (one for one with the centre path).
fn rounded_square() -> (Vec<Move>, Vec<Move>) {
    use solidcraft_cam_model::CompSide;
    let z = -0.1;
    let r = 0.25;
    let ends = |m: Vec<Move>| {
        let mut v = vec![rapid(p(0.5, -1.0, 1.0)), rapid(p(0.5, -1.0, z)), mark(Some(CompSide::Left))];
        v.extend(m);
        v.extend([mark(None), line(p(0.5, -1.0, z), 10.0), rapid(p(0.5, -1.0, 1.0))]);
        v
    };
    let corner = |to: [f64; 3], c: [f64; 3]| arc(to, c, UP, false, 10.0);
    let centre = ends(vec![
        line(p(0.5, -r, z), 10.0),
        line(p(0.0, -r, z), 10.0),
        corner(p(-r, 0.0, z), p(0.0, 0.0, z)),
        line(p(-r, 1.0, z), 10.0),
        corner(p(0.0, 1.0 + r, z), p(0.0, 1.0, z)),
        line(p(1.0, 1.0 + r, z), 10.0),
        corner(p(1.0 + r, 1.0, z), p(1.0, 1.0, z)),
        line(p(1.0 + r, 0.0, z), 10.0),
        corner(p(1.0, -r, z), p(1.0, 0.0, z)),
        line(p(0.5, -r, z), 10.0),
    ]);
    let edge = ends(vec![
        line(p(0.5, 0.0, z), 10.0),
        line(p(0.0, 0.0, z), 10.0),
        corner(p(0.0, 0.0, z), p(0.0, 0.0, z)),
        line(p(0.0, 1.0, z), 10.0),
        corner(p(0.0, 1.0, z), p(0.0, 1.0, z)),
        line(p(1.0, 1.0, z), 10.0),
        corner(p(1.0, 1.0, z), p(1.0, 1.0, z)),
        line(p(1.0, 0.0, z), 10.0),
        corner(p(1.0, 0.0, z), p(1.0, 0.0, z)),
        line(p(0.5, 0.0, z), 10.0),
    ]);
    (centre, edge)
}

fn control_refusal(centre: Vec<Move>, edge: Vec<Move>) -> String {
    let mut tp = path("Contour", "em", 5000.0, centre);
    tp.control_profile = Some(edge);
    match post_comp(Compensation::Control, tp, &vf2(), PostOptions::default()) {
        Err(PostError::Toolpath(op, why)) if op == "Contour" => why,
        other => panic!("expected a refusal, got {other:?}"),
    }
}

#[test]
fn control_comp_checks_the_centre_path_and_posts_the_part_edge() {
    // Sharp profile corners, rounded centre corners: the corner arcs are not posted (the control
    // goes round an outside corner by itself), so the program is the part's sharp square.
    let (centre, edge) = rounded_square();
    let mut tp = path("Contour", "em", 5000.0, centre.clone());
    tp.control_profile = Some(edge.clone());
    let text = post_comp(Compensation::Control, tp, &vf2(), PostOptions::default()).unwrap_or_else(|e| panic!("{e}"));
    assert_block(&text, &["G01 G41 D1 X0.5 Y0. F10.", "X0.", "Y1.", "X1.", "Y0.", "X0.5", "G01 G40 X0.5 Y-1."]);
    assert!(!text.lines().any(|l| l.starts_with("G02") || l.starts_with("G03")), "{text}");
    // Wear on the same centre path posts the corner arcs: G02 round (0, 0) from (0, -0.25).
    let text = post_comp(Compensation::Wear, path("Contour", "em", 5000.0, centre.clone()), &vf2(), PostOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    assert_block(&text, &["X0.", "G02 X-0.25 Y0. I0. J0.25"]);

    // A profile point 0.01 in off where the tool radius puts it (move 7, the left wall's end).
    let mut off = edge.clone();
    off[6].to = p(-0.01, 1.0, -0.1);
    let why = control_refusal(centre.clone(), off);
    assert!(why.contains("move 7") && why.contains("tool radius"), "{why}");

    // The last profile point slid 0.02 in (0.508 mm) along its own line, toward the lead-out:
    // still on the line, so only tying the point to its own centre point finds it.
    let mut slid = edge.clone();
    slid[12].to = p(0.48, 0.0, -0.1);
    let why = control_refusal(centre.clone(), slid);
    assert!(why.contains("move 13") && why.contains("0.5080 mm from where the tool radius"), "{why}");

    // Sharp corners on both: the centre path has no corner arc, so the control's would not be
    // the path the checks read.
    let sharp = |o: f64| square(o);
    let why = control_refusal(sharp(0.25), sharp(0.0));
    assert!(why.contains("move 5") && why.contains("sharp outside corner"), "{why}");
}

#[test]
fn a_wear_comp_program_reads_back_to_its_moves_and_a_control_one_is_named() {
    use crate::haas::{read_back, read_back_posted};
    use solidcraft_cam_model::{NcFinding, NcMotionKind};
    let (centre, edge) = rounded_square();
    let ends = |moves: &[Move]| -> Vec<[f64; 3]> { moves.iter().filter(|m| !m.kind.is_marker()).map(|m| m.to).collect() };
    let near = |a: [f64; 3], b: [f64; 3]| (0..3).all(|k| (a[k] - b[k]).abs() < 0.0001 * IN);
    for comp in [Compensation::Wear, Compensation::InverseWear] {
        let text = post_comp(comp, path("Contour", "em", 5000.0, centre.clone()), &vf2(), PostOptions::default()).unwrap_or_else(|e| panic!("{e}"));
        let r = read_back_posted(&text, &vf2(), &[("Contour name", comp)]);
        assert!(r.findings.is_empty(), "{:?}\n{text}", r.findings);
        // Every move's end is read, in order, the arcs with their centres.
        let mut read = r.motions.iter().filter_map(|m| m.target.xyz());
        for end in ends(&centre) {
            assert!(read.any(|at| near(at, end)), "{end:?} is not read\n{text}");
        }
        assert!(r.motions.iter().any(|m| matches!(m.kind, NcMotionKind::Arc { .. })), "{text}");
        // Not told which operations write the centre, or two of one name that differ (in a vise, G55,
        // one is written as the other): not followed.
        for r in [
            read_back(&text, &vf2(), &["Contour name"]),
            read_back_posted(&text, &vf2(), &[("Contour name", comp), ("Contour name", Compensation::Control)]),
            read_back_posted(&text, &vf2(), &[("Contour name", comp), ("Contour name", Compensation::Computer)]),
            read_back_posted(&text, &vf2(), &[("Contour name", comp), ("Contour name - G55", Compensation::Control)]),
        ] {
            assert_eq!(r.findings.len(), 1, "{:?}", r.findings);
        }
    }
    // The part edge: the lead-in to the last move before G40 have no X or Y, and one line says so.
    let mut tp = path("Contour", "em", 5000.0, centre);
    tp.control_profile = Some(edge);
    let text = post_comp(Compensation::Control, tp, &vf2(), PostOptions::default()).unwrap_or_else(|e| panic!("{e}"));
    let r = read_back_posted(&text, &vf2(), &[("Contour name", Compensation::Control)]);
    let line = |word: &str| text.lines().position(|l| l.contains(word)).map(|i| i + 1).unwrap_or_default();
    assert!(
        matches!(&r.findings[..], [NcFinding::NotFollowed { line: at, what }] if *at == line("G41") && what.starts_with("G41")),
        "{:?}",
        r.findings
    );
    for m in r.motions.iter().filter(|m| m.section.is_some() && matches!(m.kind, NcMotionKind::Linear)) {
        let under = (line("G41")..line("G40 X")).contains(&m.line);
        assert_eq!(m.target.x.is_none() && m.target.y.is_none(), under, "line {}\n{text}", m.line);
    }
}

/// A Manual NC entry is saved as Computer, and its lines are posted as typed: a `G41` in one is
/// named as not followed, never read as the tool's centre (Vera, 2026-12-23).
#[test]
fn a_typed_g41_is_named_as_not_followed() {
    use solidcraft_cam_model::{ManualAction, NcFinding};
    for lines in [vec!["G41 D1"], vec!["G41 D1", "G01 X1. Y1. F10.", "G40"]] {
        let lines = lines.into_iter().map(String::from).collect();
        let text = run(&vf2(), &[cut("Face", "em"), manual_nc("Typed", ManualAction::PassThrough { lines }), cut("Contour", "em")]);
        // Whether the cut before it writes the tool's centre or not: the typed lines aren't that cut's.
        for before in [Compensation::Computer, Compensation::Wear] {
            let ops = [("Face name", before), ("Typed name", Compensation::Computer), ("Contour name", Compensation::Computer)];
            let r = crate::haas::read_back_posted(&text, &vf2(), &ops);
            let named = |f: &&NcFinding| matches!(f, NcFinding::NotFollowed { what, .. } if what.starts_with("G41"));
            assert_eq!(r.findings.iter().filter(named).count(), 1, "{:?}\n{text}", r.findings);
        }
    }
}

#[test]
fn control_comp_ties_each_arc_point_to_its_own_radial() {
    use solidcraft_cam_model::CompSide;
    // A 0.1 in profile round on the corner at (0, 0), split in two at 45 degrees; the centre path
    // goes round it at 0.35 in. Tool on the left, turning right: the tool is outside the arcs.
    let z = -0.1;
    let (rp, rc) = (0.1, 0.35);
    let c = (0.1, 0.1);
    let on = |r: f64, deg: f64| {
        let a = deg.to_radians();
        p(c.0 + r * a.cos(), c.1 + r * a.sin(), z)
    };
    let build = |r: f64, lead_in_end: [f64; 3], mid_deg: f64, wall: f64| {
        vec![
            rapid(p(0.5, -1.0, 1.0)),
            rapid(p(0.5, -1.0, z)),
            mark(Some(CompSide::Left)),
            line(lead_in_end, 10.0),
            line(on(r, 270.0), 10.0),
            arc(on(r, mid_deg), p(c.0, c.1, z), UP, false, 10.0),
            arc(on(r, 180.0), p(c.0, c.1, z), UP, false, 10.0),
            line(p(wall, 1.0, z), 10.0),
            mark(None),
            line(p(-1.0, 1.0, z), 10.0),
            rapid(p(-1.0, 1.0, 1.0)),
        ]
    };
    let centre = build(rc, p(0.5, -0.25, z), 225.0, -0.25);
    let edge = build(rp, p(0.5, 0.0, z), 225.0, 0.0);
    let mut tp = path("Contour", "em", 5000.0, centre.clone());
    tp.control_profile = Some(edge);
    let text = post_comp(Compensation::Control, tp, &vf2(), PostOptions::default()).unwrap_or_else(|e| panic!("{e}"));
    assert_block(&text, &["G01 G41 D1 X0.5 Y0. F10.", "X0.1", "G02 X0.0293 Y0.0293 I0. J0.1", "G02 X0. Y0.1 I0.0707 J0.0707", "G01 Y1."]);
    // The profile's middle point turned 2 degrees about the centre: both arcs keep their radius,
    // so only the point's own radial finds it (0.35 in x 2 degrees = 0.3103 mm off).
    let why = control_refusal(centre, build(rp, p(0.5, 0.0, z), 227.0, 0.0));
    assert!(why.contains("move 6") && why.contains("0.3103 mm from where the tool radius"), "{why}");
}

#[test]
fn compensation_the_control_cannot_run_is_refused_with_its_reason() {
    let why = |comp: Compensation, tp: Toolpath, m: &Machine| match post_comp(comp, tp, m, PostOptions::default()) {
        Err(PostError::Toolpath(_, why)) => why,
        other => panic!("expected a refusal, got {other:?}"),
    };
    let tp = |moves: Vec<Move>| path("Contour", "em", 5000.0, moves);
    // Markers on a Computer operation; a profile on Wear; Control with markers but no profile.
    assert!(why(Compensation::Computer, tp(square(0.25)), &vf2()).contains("Computer"));
    let mut with_profile = tp(square(0.25));
    with_profile.control_profile = Some(square(0.0));
    assert!(why(Compensation::Wear, with_profile, &vf2()).contains("only for Control"));
    assert!(why(Compensation::Control, tp(square(0.25)), &vf2()).contains("part edge the control offsets"));
    // Control with no profile and no markers: a locked (imported) toolpath, its moves kept as
    // they came. Posted plain they would run the tool's centre on the part edge: left out.
    let plain: Vec<Move> = square(0.25).into_iter().filter(|m| !m.kind.is_marker()).collect();
    let mut s = setup(54);
    s.operations = vec![operation("Contour", Compensation::Control)];
    let (text, warnings) = run_warned(&vf2(), &s, &tools(), &[tp(plain)], PostOptions::default(), Some(&TestTable)).unwrap_or_else(|e| panic!("{e}"));
    assert!(
        warnings.iter().any(|w| w.left_out
            && w.operation.as_deref() == Some("Contour")
            && w.text.contains("part edge the control offsets")
            && w.text.contains("Computer or Wear")),
        "{warnings:?}"
    );
    assert!(!text.contains("X-0.25") && !text.contains("G41"), "{text}");
    // The same path with the strategy's own word that comp could not be placed is the tool
    // centre's: posted without G41, and said in red, under Control and Wear alike.
    for comp in [Compensation::Control, Compensation::Wear] {
        let mut noted = tp(square(0.25).into_iter().filter(|m| !m.kind.is_marker()).collect());
        let kind = solidcraft_cam_model::FindingKind::note(solidcraft_cam_model::comp_notes::NO_ROOM, &[]);
        noted.findings.push(solidcraft_cam_model::Finding { at: [0.0; 3], kind });
        s.operations = vec![operation("Contour", comp)];
        let (text, warnings) = run_warned(&vf2(), &s, &tools(), &[noted], PostOptions::default(), Some(&TestTable)).unwrap_or_else(|e| panic!("{e}"));
        assert!(text.contains("X-0.25") && !text.contains("G41") && !text.contains(" D1"), "{text}");
        assert!(
            warnings.iter().any(|w| !w.left_out && w.operation.as_deref() == Some("Contour") && w.text.contains("cut without G41")),
            "{warnings:?}"
        );
    }
    // One loop with comp and one without: G41 is posted where it was placed, and the other
    // is named by its place in red. With every loop placed there is nothing to say.
    for left_off in [true, false] {
        let mut some = tp(square(0.25));
        if left_off {
            some.moves.extend(square(0.25).into_iter().filter(|m| !m.kind.is_marker()));
            let kind = solidcraft_cam_model::FindingKind::note(solidcraft_cam_model::comp_notes::NO_ROOM, &[]);
            some.findings.push(solidcraft_cam_model::Finding { at: [0.0; 3], kind });
        }
        s.operations = vec![operation("Contour", Compensation::Wear)];
        let (text, warnings) = run_warned(&vf2(), &s, &tools(), &[some], PostOptions::default(), Some(&TestTable)).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!((text.matches("G41").count(), text.matches("G40 X").count()), (1, 1), "{text}");
        let named = "the one at X0. Y0. is cut without G41";
        let said = warnings.iter().filter(|w| !w.left_out && w.operation.as_deref() == Some("Contour") && w.text.contains(named)).count();
        assert_eq!(said, usize::from(left_off), "{warnings:?}");
    }
    // Many without G41 are one line with their count, each place once and the first six named.
    let many = |places: &[f64]| {
        let mut some = tp(square(0.25));
        for x in places {
            let kind = solidcraft_cam_model::FindingKind::note(solidcraft_cam_model::comp_notes::NO_ROOM, &[]);
            some.findings.push(solidcraft_cam_model::Finding { at: [x * 25.4, 0.0, 0.0], kind });
        }
        let mut s = setup(54);
        s.operations = vec![operation("Contour", Compensation::Wear)];
        let (_, warnings) = run_warned(&vf2(), &s, &tools(), &[some], PostOptions::default(), Some(&TestTable)).unwrap_or_else(|e| panic!("{e}"));
        let said: Vec<String> = warnings.into_iter().map(|w| w.text).filter(|t| t.contains("cut without G41")).collect();
        assert_eq!(said.len(), 1, "{said:?}");
        said.concat()
    };
    let two = many(&[0.0, 2.0, 0.0]);
    assert!(two.starts_with("the 2 at X0. Y0., X2. Y0. are cut without G41"), "{two}");
    let nine = many(&[0.0, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0]);
    assert!(nine.starts_with("9 holes or loops, at X0. Y0.,") && !nine.contains("X6."), "{nine}");
    assert!(nine.contains("X5. Y0. and 3 more places, are cut"), "{nine}");
    let turned: Vec<String> = ["X0. Y0.", "X1. Y0."].map(String::from).to_vec();
    assert!(crate::haas::without_g41(&turned, true).starts_with("2 of its holes or loops are cut without G41"));
    // A lead-in of 0.05 in (1.27 mm), under the 2.54 mm minimum.
    let mut short = square(0.25);
    short[1] = rapid(p(0.5, -0.3, -0.1));
    assert!(why(Compensation::Wear, tp(short), &vf2()).contains("lead-in is 1.270 mm"));
    // Control needs the radius more: its posted lead-in is 0.3 in (7.62 mm), under 6.35 + 2.54 mm.
    let mut short_control = tp(square(0.25));
    let mut prof = square(0.0);
    short_control.moves[1] = rapid(p(0.5, -0.3, -0.1));
    prof[1] = rapid(p(0.5, -0.3, -0.1));
    short_control.moves[10] = line(p(0.5, -0.3, -0.1), 10.0);
    prof[10] = line(p(0.5, -0.3, -0.1), 10.0);
    short_control.moves[11] = rapid(p(0.5, -0.3, 1.0));
    prof[11] = rapid(p(0.5, -0.3, 1.0));
    short_control.control_profile = Some(prof);
    assert!(why(Compensation::Control, short_control, &vf2()).contains("lead-in is 7.620 mm"));
    // Z changes inside the span.
    let mut dive = square(0.25);
    dive[5].to = p(-0.25, 1.25, -0.2);
    assert!(why(Compensation::Wear, tp(dive), &vf2()).contains("Z changes"));
    // An arc not in XY.
    let mut tilted_arc = square(0.25);
    tilted_arc[5] = arc(p(-0.25, 1.25, -0.1), p(-0.25, 0.5, -0.1), [1.0, 0.0, 0.0], true, 10.0);
    assert!(why(Compensation::Wear, tp(tilted_arc), &vf2()).contains("not in the XY plane"));
    // Control: an arc the tool runs inside of, radius 0.2 in, under the 0.25 in tool radius.
    // Left side, counter-clockwise seen from above: it turns toward the tool.
    let mut tight = tp(square(0.25));
    let mut prof = square(0.0);
    prof[5] = arc(p(0.0, 1.0, -0.1), p(0.0, 0.8, -0.1), UP, true, 10.0);
    prof[4].to = p(0.0, 0.6, -0.1);
    tight.moves[5] = arc(p(-0.25, 1.25, -0.1), p(-0.25, 0.8, -0.1), UP, true, 10.0);
    tight.control_profile = Some(prof);
    assert!(why(Compensation::Control, tight, &vf2()).contains("no larger than the tool"));
    // D outside D1-D200.
    let mut s = setup(54);
    s.operations = vec![operation("Contour", Compensation::Wear)];
    let mut t = tools();
    if let Some(em) = t.iter_mut().find(|t| t.id == "em") {
        em.diameter_offset = 0;
    }
    let r = run_setup(&vf2(), &s, &t, &[tp(square(0.25))], PostOptions::default(), None);
    assert!(matches!(&r, Err(PostError::Toolpath(_, w)) if w.contains("D0")), "{r:?}");
    // A tilted tool axis inside the span (TCPC on the UMC).
    let s2 = std::f64::consts::FRAC_1_SQRT_2;
    let mut tcpc = square(0.25);
    tcpc[5].axis = [s2, 0.0, s2];
    assert!(why(Compensation::Wear, tp(tcpc), &umc()).contains("TCPC"));
    // Markers out of place are refused before anything else (compensation_spans).
    let lone = vec![rapid(p(0.0, 0.0, 0.1)), mark(None), line(p(1.0, 0.0, 0.1), 10.0)];
    assert!(why(Compensation::Wear, tp(lone), &vf2()).contains("not on"));
}

/// A hole (or a boss) at X1 Y1 whose wall ring runs at 0.5 in, compensated: on along a level
/// straight at Z0, two half turns down to Z-0.1, once round flat, off along a level straight at the
/// bottom. Square leads inside, from the centre.
fn comped_bore(inside: bool, climb: bool) -> Vec<Move> {
    use solidcraft_cam_model::CompSide;
    let far = if inside { 1.0 } else { 2.0 };
    let ccw = inside == climb;
    let round = |x: f64, z: f64, c: f64| arc(p(x, 1.0, z), p(1.0, 1.0, c), UP, ccw, 10.0);
    vec![
        rapid(p(far, 1.0, 1.0)),
        rapid(p(far, 1.0, 0.1)),
        line(p(far, 1.0, 0.0), 10.0),
        mark(Some(if climb { CompSide::Left } else { CompSide::Right })),
        line(p(1.5, 1.0, 0.0), 10.0),
        round(0.5, -0.05, 0.0),
        round(1.5, -0.1, -0.05),
        round(0.5, -0.1, -0.1),
        round(1.5, -0.1, -0.1),
        mark(None),
        line(p(far, 1.0, -0.1), 10.0),
        rapid(p(far, 1.0, 1.0)),
    ]
}

#[test]
fn wear_comp_stays_on_down_a_bore_s_helix_and_goes_off_level_at_the_bottom() {
    let post = |comp, inside, climb| {
        post_comp(comp, path("Contour", "em", 5000.0, comped_bore(inside, climb)), &vf2(), PostOptions::default()).unwrap_or_else(|e| panic!("{e}"))
    };
    // Climb inside is counter-clockwise with the tool left of its way round: G41 and G03.
    let text = post(Compensation::Wear, true, true);
    assert_block(
        &text,
        &[
            "G01 G41 D1 X1.5 Y1.",
            "G03 X0.5 Z-0.05 I-0.5 J0.",
            "G03 X1.5 Z-0.1 I0.5 J0.",
            "G03 X0.5 I-0.5 J0.",
            "G03 X1.5 I0.5 J0.",
            "G01 G40 X1. Y1.",
        ],
    );
    assert_eq!(text.matches("(CUTTER COMP ON A HELIX - SINGLE BLOCK THE FIRST RUN)").count(), 1, "{text}");
    // Round a boss climb is clockwise, still on the left; conventional is the other side; Inverse
    // wear writes the opposite code on the same path.
    for (comp, inside, climb, code, way) in [
        (Compensation::Wear, false, true, "G41", "G02"),
        (Compensation::Wear, true, false, "G42", "G02"),
        (Compensation::Wear, false, false, "G42", "G03"),
        (Compensation::InverseWear, true, true, "G42", "G03"),
        (Compensation::InverseWear, false, true, "G42", "G02"),
    ] {
        let text = post(comp, inside, climb);
        assert_block(&text, &[&format!("G01 {code} D1 X1.5 Y1."), &format!("{way} X0.5 Z-0.05 I-0.5 J0.")]);
        assert_eq!((text.matches("G41").count() + text.matches("G42").count(), text.matches("G01 G40").count()), (1, 1), "{text}");
    }
    // A level contour under comp says nothing about a helix.
    let level = post_comp(Compensation::Wear, path("Contour", "em", 5000.0, square(0.25)), &vf2(), PostOptions::default()).unwrap_or_default();
    assert!(!level.contains("HELIX"), "{level}");
}

#[test]
fn a_thread_mill_s_wear_comp_may_come_on_over_a_straight_of_020() {
    // A thread mill has no room for .100 in a drilled hole; an end mill still needs it.
    let post = |kind, straight: f64| {
        let mut moves = comped_bore(true, true);
        for m in &mut moves {
            if (m.to[0] - 25.4).abs() < 1.0e-9 {
                m.to[0] = (1.5 - straight) * 25.4;
            }
        }
        let mut tools = tools();
        let em = tools.iter_mut().find(|t| t.id == "em").unwrap_or_else(|| panic!("no em"));
        em.kind = kind;
        let mut s = setup(54);
        s.operations = vec![operation("Contour", Compensation::Wear)];
        run_setup(&vf2(), &s, &tools, &[path("Contour", "em", 5000.0, moves)], PostOptions::default(), Some(&TestTable))
    };
    let text = post(ToolKind::ThreadMill, 0.02).unwrap_or_else(|e| panic!("{e}"));
    assert_block(&text, &["G01 G41 D1 X1.5 Y1."]);
    assert!(matches!(post(ToolKind::ThreadMill, 0.019), Err(PostError::Toolpath(_, why)) if why.contains("lead-in")));
    assert!(matches!(post(ToolKind::FlatEndMill, 0.02), Err(PostError::Toolpath(_, why)) if why.contains("lead-in")));
}

/// One compensated orbit of `r` (in) up a hole at (1, 1) as a thread mill makes it, climb for a
/// right-hand thread: on over a straight of `r`, a lead arc of half of it, once round rising .05,
/// and the same off, back to the hole's center and up.
fn comped_thread(r: f64) -> Vec<Move> {
    use solidcraft_cam_model::CompSide;
    let (half, z0, z1) = (r / 2.0, -0.5, -0.45);
    let round = |x: f64, y: f64, z: f64, c: f64| arc(p(1.0 + x, 1.0 + y, z), p(1.0 + c, 1.0, z0), UP, true, 10.0);
    vec![
        rapid(p(1.0, 1.0, 1.0)),
        rapid(p(1.0, 1.0, 0.1)),
        line(p(1.0, 1.0, z0), 10.0),
        line(p(1.0 - half, 1.0 - half, z0), 10.0),
        mark(Some(CompSide::Left)),
        line(p(1.0 + half, 1.0 - half, z0), 10.0),
        round(r, 0.0, z0, half),
        round(-r, 0.0, (z0 + z1) / 2.0, 0.0),
        round(r, 0.0, z1, 0.0),
        round(half, half, z1, half),
        mark(None),
        line(p(1.0 - half, 1.0 + half, z1), 10.0),
        line(p(1.0, 1.0, z1), 10.0),
        rapid(p(1.0, 1.0, 1.0)),
    ]
}

fn thread_mill_tools() -> Vec<Tool> {
    let mut tools = probe_tools();
    let em = tools.iter_mut().find(|t| t.id == "em").unwrap_or_else(|| panic!("no em"));
    em.kind = ToolKind::ThreadMill;
    tools
}

#[test]
fn a_probe_corrects_a_thread_mill_no_more_than_its_tightest_lead_arc() {
    use solidcraft_cam_model::{ProbeCycle, ProbeUpdate};
    let post = |orbits: &[f64], limit: f64, null_band: f64| {
        let mut s = setup(54);
        s.operations = vec![operation("Check", Compensation::Computer)];
        let at = p(2.0, 1.0, -0.25);
        let update = ProbeUpdate::ToolOffset { tool: "em".into(), null_band: null_band * IN, limit: limit * IN };
        let check = vec![rapid(p(2.0, 1.0, 1.0)), guarded(at), probe_updating(at, ProbeCycle::Bore { diameter: 0.75 * IN }, update)];
        let mut paths = vec![probe_path("Check", check)];
        for (i, r) in orbits.iter().enumerate() {
            let id = format!("Thread {i}");
            s.operations.push(operation(&id, Compensation::Wear));
            paths.push(path(&id, "em", 5000.0, comped_thread(*r)));
        }
        run_warned(&vf2(), &s, &thread_mill_tools(), &paths, PostOptions::default(), None).unwrap_or_else(|e| panic!("{e}"))
    };
    let held = |warnings: &[crate::PostWarning]| warnings.iter().filter(|w| w.text.contains("tightest thread")).count();
    // The smaller of two threads decides: an orbit of .040 has lead arcs of .020.
    let (text, warnings) = post(&[0.07, 0.04], 0.05, 0.0);
    assert_block(&text, &["G65 P9814 D0.75 Q0.4 T1. V0. U0.02"]);
    assert!(text.contains("GT0.02]#3000=4(TOOL CORRECTION OVER LIMIT)"), "{text}");
    assert_eq!(held(&warnings), 1, "{warnings:?}");
    // The form's own .010 fits down to the smallest orbit that gets G41.
    let (text, warnings) = post(&[0.07, 0.02], 0.01, 0.0);
    assert_block(&text, &["G65 P9814 D0.75 Q0.4 T1. V0. U0.01"]);
    assert_eq!(held(&warnings), 0, "{warnings:?}");
    // No room past the null band: the size is only checked.
    let (text, warnings) = post(&[0.04], 0.05, 0.02);
    assert!(!text.contains(" T1. V"), "{text}");
    assert_eq!(held(&warnings), 1, "{warnings:?}");
}

#[test]
fn compensation_goes_down_only_on_an_arc_and_never_under_control_or_on_a_lead() {
    let why = |comp, moves: Vec<Move>, profile: Option<Vec<Move>>| {
        let mut tp = path("Contour", "em", 5000.0, moves);
        tp.control_profile = profile;
        match post_comp(comp, tp, &vf2(), PostOptions::default()) {
            Err(PostError::Toolpath(_, why)) => why,
            other => panic!("expected a refusal, got {other:?}"),
        }
    };
    // The lead-in slopes, the lead-out slopes, a straight between them slopes.
    let mut on = comped_bore(true, true);
    on[4].to = p(1.5, 1.0, -0.01);
    assert!(why(Compensation::Wear, on, None).contains("move 5: Z changes on a straight"));
    let mut off = comped_bore(true, true);
    off[10].to = p(1.0, 1.0, 0.0);
    assert!(why(Compensation::Wear, off, None).contains("move 11: Z changes on a straight"));
    let mut between = square(0.25);
    between[5].to = p(-0.25, 1.25, -0.2);
    assert!(why(Compensation::InverseWear, between, None).contains("move 6: Z changes on a straight"));
    // Control's part edge is proven level by level.
    let helix = comped_bore(true, true);
    assert!(why(Compensation::Control, helix.clone(), Some(helix)).contains("Control compensation"));
}

#[test]
fn an_operation_cut_with_g41_in_some_holes_only_names_the_others() {
    let mut tp = path("Contour", "em", 5000.0, comped_bore(true, true));
    let kind = solidcraft_cam_model::FindingKind::note(solidcraft_cam_model::comp_notes::NO_ROOM, &[]);
    tp.findings.push(solidcraft_cam_model::Finding { at: p(3.0, 1.0, 0.0), kind });
    let mut s = setup(54);
    s.operations = vec![operation("Contour", Compensation::Wear)];
    let said = |machine: &Machine, tp: &Toolpath| -> Vec<String> {
        let paths = std::slice::from_ref(tp);
        let (text, warnings) = run_warned(machine, &s, &tools(), paths, PostOptions::default(), Some(&TestTable)).unwrap_or_else(|e| panic!("{e}"));
        assert!(text.contains("G41"));
        warnings.into_iter().filter(|w| !w.left_out && w.text.contains("G41")).map(|w| w.text).collect()
    };
    assert_eq!(said(&vf2(), &tp), ["the one at X3. Y1. is cut without G41: changing the wear offset won't change its size"]);
    // On a tilted plane the program's X and Y are not the finding's: no place is given.
    tp.work_plane = Some((p(1.0, 0.0, -0.5), [0.0, 1.0, 0.0], [1.0, 0.0, 0.0]));
    assert_eq!(said(&umc(), &tp), ["one of its holes or loops is cut without G41: changing the wear offset won't change its size"]);
}

#[test]
fn wear_comp_on_a_3_plus_2_side_face_posts_g41_in_the_turned_frame() {
    // Under G254 the posted XY is machine-aligned with the tool axis on Z, so G41/G42 applies.
    let mut tp = path("Contour", "em", 5000.0, square(0.25));
    tp.work_plane = Some((p(1.0, 0.0, -0.5), [0.0, 1.0, 0.0], [1.0, 0.0, 0.0]));
    let text = post_comp(Compensation::Wear, tp, &umc(), PostOptions::default()).unwrap_or_else(|e| panic!("{e}"));
    assert!(text.contains("G254") && text.lines().any(|l| l.starts_with("G01 G41 D1 ")), "{text}");
    assert!(text.lines().any(|l| l.starts_with("G01 G40 ")), "{text}");
}

#[test]
fn compensation_markers_are_refused_on_a_computer_operation_and_out_of_place() {
    let mk = |side| Move { kind: MoveKind::Compensation { side }, to: [0.0; 3], axis: [0.0; 3], feed: 0.0, role: Default::default() };
    let moves = vec![
        rapid(p(-0.5, 0.0, 0.1)),
        line(p(-0.5, 0.0, -0.1), 10.0),
        mk(Some(solidcraft_cam_model::CompSide::Left)),
        line(p(0.0, 0.0, -0.1), 10.0),
        line(p(1.0, 0.0, -0.1), 10.0),
        mk(None),
        line(p(1.0, -0.5, -0.1), 10.0),
    ];
    let e = run_with(&vf2(), 54, &[path("Finish", "em", 5000.0, moves)], PostOptions::default(), None);
    assert!(matches!(&e, Err(PostError::Toolpath(op, why)) if op == "Finish" && why.contains("is set to Computer")), "{e:?}");
    // A marker out of place is refused for that, before anything is written.
    let lone = vec![rapid(p(0.0, 0.0, 0.1)), mk(None), line(p(1.0, 0.0, 0.1), 10.0)];
    let e = run_with(&vf2(), 54, &[path("Finish", "em", 5000.0, lone)], PostOptions::default(), None);
    assert!(matches!(&e, Err(PostError::Toolpath(_, why)) if why.contains("not on")), "{e:?}");
}

#[test]
fn a_caller_can_number_and_name_each_program_of_a_split_job() {
    // The shop's rule numbers programs O + op x 100 + stage; the NC Program side counts the pieces
    // with plan_programs and gives each its own number and name.
    let mut t = tools();
    let mut big = tool("big", 9, ToolKind::FaceMill, 4.0 * IN, "4IN FACE MILL");
    big.manual_tool_change = true;
    t.push(big);
    let face = |op: &str, id: &str| path(op, id, 1000.0, vec![rapid(p(0.0, 0.0, 1.0)), line(p(1.0, 0.0, 1.0), 10.0)]);
    let paths = [face("Rough", "em"), face("Spot", "drill"), face("Face", "big"), face("Tap", "tap")];
    let (m0, s0) = (vf2(), setup(54));
    let job = |names: Vec<(u32, String)>| PostJob {
        program_number: 5001,
        comment: "00STD-4800-0004_OP50-1A".into(),
        machine: &m0,
        tools: &t,
        setups: vec![PostSetup { setup: &s0, toolpaths: &paths }],
        kinematics: None,
        options: PostOptions::default(),
        program_names: names,
        part_file: None,
    };
    let pieces = plan_programs(&job(Vec::new())).unwrap_or_default();
    assert_eq!(
        pieces,
        [
            Piece { hand_loaded_tool: None, tools: vec![1, 2] },
            Piece { hand_loaded_tool: Some(9), tools: vec![9] },
            Piece { hand_loaded_tool: None, tools: vec![3] },
        ]
    );
    let names =
        vec![(5001, "00STD-4800-0004_OP50-1A".to_string()), (5002, "00STD-4800-0004_OP50-2A".into()), (5003, "00STD-4800-0004_OP50-3A".into())];
    let programs = post_programs(&job(names)).unwrap_or_default();
    let summary: Vec<(u32, &str)> = programs.iter().map(|p| (p.number, p.name.as_str())).collect();
    assert_eq!(summary, [(5001, "00STD-4800-0004_OP50-1A"), (5002, "00STD-4800-0004_OP50-2A"), (5003, "00STD-4800-0004_OP50-3A")]);
    assert!(programs[0].text.starts_with("%\nO05001 (00STD-4800-0004_OP50-1A)\n"), "{}", programs[0].text);
    assert!(programs[1].text.starts_with("%\nO05002 (00STD-4800-0004_OP50-2A)\n"), "{}", programs[1].text);

    // One entry per program, and no number twice.
    assert_eq!(post_programs(&job(vec![(5001, "A".into())])), Err(PostError::ProgramNames { given: 1, pieces: 3 }));
    let twice = vec![(5001, "A".to_string()), (5002, "B".into()), (5001, "C".into())];
    assert_eq!(post_programs(&job(twice)), Err(PostError::ProgramNumberTwice(5001)));
    let big_op = vec![(5001, "A".to_string()), (5002, "B".into()), (100_001, "OP1000-1".into())];
    assert_eq!(post_programs(&job(big_op)), Err(PostError::ProgramNumber(100_001)));
}

#[test]
fn optional_stop_comes_before_every_tool_change_but_the_first() {
    let face = |op: &str, id: &str| path(op, id, 1000.0, vec![rapid(p(0.0, 0.0, 1.0)), line(p(1.0, 0.0, 1.0), 10.0)]);
    let paths = [face("Rough", "em"), face("Spot", "drill"), face("Tap", "tap")];
    let off = run_with(&vf2(), 54, &paths, PostOptions::default(), None).unwrap_or_default();
    assert!(!off.contains("M01"), "{off}");
    let options = PostOptions { optional_stop: true, ..PostOptions::default() };
    let on = run_with(&vf2(), 54, &paths, options, None).unwrap_or_default();
    assert_eq!(on.matches("M01").count(), 2, "{on}");
    // The operation's name comes before the stop, so the operator reads what is next.
    assert_block(&on, &["(OP10 - TOP)", "G00 G53 Z0.", "(ROUGH)", "T1 M06"]);
    assert_block(&on, &["M09", "M05", "G00 G53 Z0.", "(SPOT)", "M01", "T2 M06"]);
    assert_block(&on, &["(TAP)", "M01", "T3 M06"]);
    // With it off, nothing else changes.
    assert_eq!(on.replace("M01\n", ""), off);
}

#[test]
fn post_options_and_machine_defaults_read_from_older_files() {
    // A file written before a field existed takes that field's default, so it posts as before.
    let o: PostOptions = serde_json::from_str(r#"{"units":"millimetre","sequence_numbers":5}"#).unwrap_or_default();
    assert_eq!(o, PostOptions { units: Units::Millimetre, sequence_numbers: Some(5), ..PostOptions::default() });
    let mut m = vf2();
    m.post_defaults.optional_stop = true;
    let mut v = serde_json::to_value(&m).unwrap_or_default();
    if let Some(obj) = v.as_object_mut() {
        obj.remove("post_defaults");
    }
    let back: Machine = serde_json::from_value(v).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(back.post_defaults, PostOptions::default());
}

#[test]
fn bad_post_options_from_a_machine_file_are_refused_by_name() {
    // A machine file can carry any values; each bad one is refused, never replaced or dropped.
    let cases = [
        (r#"{"sequence_numbers":0}"#, "sequence_numbers"),
        (r#"{"sequence_numbers":1001}"#, "sequence_numbers"),
        (r#"{"sequence_start":0}"#, "sequence_start"),
        (r#"{"sequence_start":100000}"#, "sequence_start"),
        (r#"{"smoothing":{"rough":0,"finish":3}}"#, "smoothing.rough"),
        (r#"{"smoothing":{"rough":1,"finish":4}}"#, "smoothing.finish"),
        (r#"{"smoothing":{"rough":1,"finish":3,"face":0}}"#, "smoothing.face"),
        (r#"{"smoothing":{"rough":1,"finish":3,"face":4}}"#, "smoothing.face"),
        (r#"{"smoothing":{"rough":1,"finish":3,"tolerance":-0.01}}"#, "smoothing.tolerance"),
        (r#"{"smoothing":{"rough":1,"finish":3,"tolerance":0.0}}"#, "smoothing.tolerance"),
        (r#"{"max_arc_sweep":0.0}"#, "max_arc_sweep"),
        (r#"{"max_arc_sweep":7.0}"#, "max_arc_sweep"),
        (r#"{"chord_tolerance":0.0}"#, "chord_tolerance"),
        (r#"{"chord_tolerance":-1.0}"#, "chord_tolerance"),
        (r#"{"chord_tolerance":2.0}"#, "chord_tolerance"),
    ];
    let moves = vec![rapid(p(0.0, 0.0, 1.0)), line(p(1.0, 0.0, 1.0), 10.0)];
    for (options, field) in cases {
        let mut v = serde_json::to_value(vf2()).unwrap_or_default();
        if let Some(obj) = v.as_object_mut() {
            obj.insert("post_defaults".into(), serde_json::from_str(options).unwrap_or_else(|e| panic!("{options}: {e}")));
        }
        let m: Machine = serde_json::from_value(v).unwrap_or_else(|e| panic!("{options}: {e}"));
        let why = m.post_defaults.check().err().unwrap_or_default();
        assert!(why.contains(&format!("`{field}`")), "{options}: {why}");
        let r = run_with(&m, 54, &[path("Face", "em", 5000.0, moves.clone())], m.post_defaults.clone(), None);
        assert!(matches!(&r, Err(PostError::Options(w)) if w == &why), "{options}: {r:?}");
    }
    // The edges are taken: step 1 and 1000, levels 1 and 3, a full turn, 1 mm.
    let ok: PostOptions = serde_json::from_str(
        r#"{"sequence_numbers":1000,"smoothing":{"rough":1,"finish":3,"tolerance":0.0127,"face":1},"max_arc_sweep":6.283185307179586,"chord_tolerance":1.0}"#,
    )
    .unwrap_or_default();
    assert_eq!(ok.check(), Ok(()));
    assert_eq!(PostOptions::default().check(), Ok(()));
}

#[test]
fn the_shops_block_numbers_start_at_10_by_5_and_words_can_run_together() {
    let moves = vec![rapid(p(0.0, 0.0, 0.1)), line(p(1.0, 0.0, 0.1), 20.0)];
    let options = PostOptions {
        sequence_numbers: Some(5),
        sequence_start: Some(10),
        spaces_between_words: false,
        write_machine_name: false,
        ..PostOptions::default()
    };
    let text = run_with(&vf2(), 54, &[path("Face", "em", 5000.0, moves.clone())], options, None).unwrap_or_default();
    // Comments keep their spaces; the machine's name is left out.
    assert_block(&text, &["N10G20", "N15G00G17G40G49G80G90G94G98", "(OP10 - TOP)", "N20G00G53Z0.", "(FACE)", "N25T1M06"]);
    assert!(!text.contains(&format!("({})", comment_text(&vf2().name))), "{text}");
    // The defaults post as before: spaces, the machine's name, numbers from the step.
    let options = PostOptions { sequence_numbers: Some(5), ..PostOptions::default() };
    let text = run_with(&vf2(), 54, &[path("Face", "em", 5000.0, moves)], options, None).unwrap_or_default();
    assert_block(&text, &["N5 G20", "N10 G00 G17 G40 G49 G80 G90 G94 G98"]);
    assert!(text.contains(&format!("({})", comment_text(&vf2().name))), "{text}");
}

#[test]
fn xy_goes_home_before_the_table_turns_and_the_table_parks_where_asked() {
    // Same side hole as the 3+2 test: the table turns to B-90 from an unknown angle, so X and Y
    // go home after Z first; at the end it turns back to zero, so they go home again.
    let side = || {
        let mut tp = path("Side hole", "drill", 3000.0, vec![cycle([0.0; 3], DrillCycle::Drill { dwell_s: 0.0 }, 0.25, 0.1, 5.0)]);
        tp.work_plane = Some((p(1.0, 0.0, -0.5), [0.0, 1.0, 0.0], [1.0, 0.0, 0.0]));
        tp
    };
    let mut m = umc();
    // Table centre at machine X-10" Y-5" (mm in the file).
    m.home_centre = Some([-254.0, -127.0, 0.0]);
    let options = PostOptions { home_xy_before_index: true, park_at_end: ParkAtEnd::TableCentre, ..PostOptions::default() };
    let text = run_with(&m, 54, &[side()], options, Some(&TestTable)).unwrap_or_default();
    assert_block(&text, &["G00 G53 X0. Y0.", "G00 G90 G54 B-90. C0.", "G254"]);
    assert_block(&text, &["G255", "G00 G53 Z0.", "G00 G53 X0. Y0.", "G00 G90 B0. C0.", "G00 G53 X-10. Y-5.", "M30"]);
    let z = text.find("T2 M06").unwrap_or(usize::MAX);
    let xy = text.find("G00 G53 X0. Y0.").unwrap_or(0);
    assert!(z < xy, "Z goes home (with the tool change) before X and Y:\n{text}");

    // A 3-axis toolpath: one homing for the first turn to zero, none at the end (already zero).
    let face = path("Face", "em", 5000.0, vec![rapid(p(0.0, 0.0, 1.0)), line(p(1.0, 0.0, 1.0), 30.0)]);
    let options = PostOptions { home_xy_before_index: true, park_at_end: ParkAtEnd::TableForward, ..PostOptions::default() };
    let text = run_with(&m, 54, std::slice::from_ref(&face), options, Some(&TestTable)).unwrap_or_default();
    assert_eq!(text.matches("G53 X0. Y0.").count(), 1, "{text}");
    assert_block(&text, &["G00 G90 B0. C0.", "G53 Y0.", "M30"]);

    // Off (the default): no homing and no parking.
    let text = run_with(&m, 54, &[face], PostOptions::default(), Some(&TestTable)).unwrap_or_default();
    assert!(!text.contains("G53 X") && !text.contains("G53 Y"), "{text}");
}

#[test]
fn parking_at_the_table_centre_is_refused_for_a_machine_with_no_centre() {
    let options = PostOptions { park_at_end: ParkAtEnd::TableCentre, ..PostOptions::default() };
    let face = path("Face", "em", 5000.0, vec![rapid(p(0.0, 0.0, 1.0)), line(p(1.0, 0.0, 1.0), 30.0)]);
    let r = run_with(&umc(), 54, &[face], options.clone(), Some(&TestTable));
    assert!(matches!(&r, Err(PostError::Options(w)) if w.contains("`park_at_end`") && w.contains("home_centre")), "{r:?}");
    // The options alone are fine; only the machine lacks the centre.
    assert_eq!(options.check(), Ok(()));
    let mut m = umc();
    m.home_centre = Some([0.0, 0.0, 0.0]);
    assert_eq!(options.check_for(&m), Ok(()));
}

#[test]
fn an_older_file_that_parks_the_table_forward_still_parks_it_forward() {
    // `park_table_forward` was a bool before `park_at_end`; a file holding it reads the same way.
    let read = |json: &str| serde_json::from_str::<PostOptions>(json).unwrap_or_else(|e| panic!("{json}: {e}")).park_at_end;
    assert_eq!(read(r#"{"park_table_forward":true}"#), ParkAtEnd::TableForward);
    assert_eq!(read(r#"{"park_table_forward":false}"#), ParkAtEnd::Stay);
    assert_eq!(read("{}"), ParkAtEnd::Stay);
    // A file that names `park_at_end` is taken at its word.
    assert_eq!(read(r#"{"park_table_forward":true,"park_at_end":"table_centre"}"#), ParkAtEnd::TableCentre);
    // Every option reads through the same wire: Mazak's clearance park is on unless a file
    // turns it off.
    let clearance = |json: &str| serde_json::from_str::<PostOptions>(json).map(|o| o.clearance_park).unwrap_or_else(|e| panic!("{json}: {e}"));
    assert!(clearance("{}") && clearance(r#"{"park_table_forward":true}"#));
    assert!(!clearance(r#"{"clearance_park":false}"#));
    // So is a machine file's post_defaults, and a program from it parks forward.
    let mut v = serde_json::to_value(vf2()).unwrap_or_default();
    if let Some(obj) = v.as_object_mut() {
        obj.insert("post_defaults".into(), serde_json::json!({ "park_table_forward": true }));
    }
    let m: Machine = serde_json::from_value(v).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(m.post_defaults.park_at_end, ParkAtEnd::TableForward);
    let face = path("Face", "em", 5000.0, vec![rapid(p(0.0, 0.0, 1.0)), line(p(1.0, 0.0, 1.0), 30.0)]);
    let text = run_with(&m, 54, &[face], m.post_defaults.clone(), None).unwrap_or_default();
    assert_block(&text, &["G53 Y0.", "M30"]);
    // What is written back names only the new field.
    let out = serde_json::to_string(&m.post_defaults).unwrap_or_default();
    assert!(out.contains(r#""park_at_end":"table_forward""#) && !out.contains("park_table_forward"), "{out}");
}

#[test]
fn rotary_brakes_are_released_to_turn_and_engaged_to_cut_and_stay_released_under_tcpc() {
    // Haas M11/M10 release/engage the 4th axis brake and M13/M12 the 5th (mill M-code reference,
    // M10 and M12); the brakes are normally engaged. On the UMC the first rotary (B) is the 4th.
    let clamps = PostOptions { rotary_clamps: true, ..PostOptions::default() };
    let mut side = path("Side hole", "drill", 3000.0, vec![cycle([0.0; 3], DrillCycle::Drill { dwell_s: 0.0 }, 0.25, 0.1, 5.0)]);
    side.work_plane = Some((p(1.0, 0.0, -0.5), [0.0, 1.0, 0.0], [1.0, 0.0, 0.0]));
    let text = run_with(&umc(), 54, &[side], clamps.clone(), Some(&TestTable)).unwrap_or_default();
    assert_block(&text, &["M11", "M13", "G00 G90 G54 B-90. C0.", "M10", "M12", "G254"]);
    assert_block(&text, &["G00 G53 Z0.", "M11", "M13", "G00 G90 B0. C0.", "M10", "M12", "M30"]);

    // Simultaneous: released for the whole toolpath, engaged once G49 has cancelled TCPC.
    let s = std::f64::consts::FRAC_1_SQRT_2;
    let tilt = [s, 0.0, s];
    let moves = vec![
        rapid(p(0.0, 0.0, 2.0)),
        Move { role: solidcraft_cam_model::MoveRole::Auto, kind: MoveKind::Rapid, to: p(0.0, 0.0, 1.0), axis: tilt, feed: 0.0 },
        Move { role: solidcraft_cam_model::MoveRole::Auto, kind: MoveKind::Linear, to: p(0.5, 0.0, 1.0), axis: tilt, feed: 10.0 * IN },
    ];
    let text = run_with(&umc(), 54, &[path("Swarf", "em", 8000.0, moves)], clamps, Some(&TestTable)).unwrap_or_default();
    assert_block(&text, &["M11", "M13", "G00 G90 G54 B0. C0.", "X0. Y0. S8000 M03", "G234 H1"]);
    assert_block(&text, &["G49", "G00 G53 Z0.", "M10", "M12"]);
    let between = text.split("G234 H1").nth(1).and_then(|t| t.split("G49").next()).unwrap_or_default();
    assert!(!between.contains("M10") && !between.contains("M12"), "{between}");

    // Off (the default), and on a machine with no rotaries: no brake codes.
    let face = || path("Face", "em", 5000.0, vec![rapid(p(0.0, 0.0, 1.0)), line(p(1.0, 0.0, 1.0), 30.0)]);
    let off = run_with(&umc(), 54, &[face()], PostOptions::default(), Some(&TestTable)).unwrap_or_default();
    let on_vf2 = run_with(&vf2(), 54, &[face()], PostOptions { rotary_clamps: true, ..PostOptions::default() }, None).unwrap_or_default();
    for text in [off, on_vf2] {
        assert!(!["M10", "M11", "M12", "M13"].iter().any(|m| text.lines().any(|l| l == *m)), "{text}");
    }
}

#[test]
fn a_fast_tool_change_leaves_z_to_m06_but_a_hand_loaded_tool_still_retracts() {
    // Haas M06 moves Z to the tool change position and orients the spindle by itself (mill M-code
    // reference, M06), so the G53 Z0. before it can go.
    let face = |op: &str, id: &str| path(op, id, 1000.0, vec![rapid(p(0.0, 0.0, 1.0)), line(p(1.0, 0.0, 1.0), 10.0)]);
    let paths = [face("Rough", "em"), face("Spot", "drill")];
    let fast = PostOptions { fast_tool_change: true, ..PostOptions::default() };
    let text = run_with(&vf2(), 54, &paths, fast.clone(), None).unwrap_or_default();
    assert_block(&text, &["(OP10 - TOP)", "(ROUGH)", "T1 M06"]);
    assert_block(&text, &["M09", "M05", "(SPOT)", "T2 M06"]);
    // The end still sends Z home: M06 is not there to do it.
    assert_block(&text, &["M05", "G00 G53 Z0.", "M30"]);
    let slow = run_with(&vf2(), 54, &paths, PostOptions::default(), None).unwrap_or_default();
    assert_block(&slow, &["M09", "M05", "G00 G53 Z0.", "(SPOT)", "T2 M06"]);
    // With it off, only those two retracts differ.
    assert_eq!(slow.matches("G00 G53 Z0.").count(), text.matches("G00 G53 Z0.").count() + 2, "{slow}\n---\n{text}");
}

#[test]
fn brake_codes_on_a_machine_with_three_rotaries_are_refused() {
    let mut m = umc();
    let extra = m.table_axes.iter().chain(m.head_axes.iter()).find(|a| a.kind == AxisKind::Rotary).cloned();
    if let Some(mut a) = extra {
        a.address = 'A';
        m.table_axes.push(a);
    }
    let face = path("Face", "em", 5000.0, vec![rapid(p(0.0, 0.0, 1.0)), line(p(1.0, 0.0, 1.0), 30.0)]);
    let r = run_with(&m, 54, &[face], PostOptions { rotary_clamps: true, ..PostOptions::default() }, Some(&TestTable));
    assert!(matches!(&r, Err(PostError::Options(w)) if w.contains("`rotary_clamps`")), "{r:?}");
}

/// Walks a posted program and fails on any B or C change while that axis's brake is engaged
/// (M10/M11 for the first rotary, M12/M13 for the second; engaged at the start, Haas: normally
/// engaged). Returns how many times each brake was released.
#[track_caller]
fn assert_no_turn_while_braked(text: &str) -> [usize; 2] {
    let mut released = [false; 2];
    let mut releases = [0usize; 2];
    let mut last: [Option<String>; 2] = [None, None];
    for line in text.lines().filter(|l| !l.starts_with('(') && !l.starts_with('%') && !l.starts_with('O')) {
        for word in line.split_whitespace() {
            match word {
                "M11" => {
                    released[0] = true;
                    releases[0] += 1;
                }
                "M10" => released[0] = false,
                "M13" => {
                    released[1] = true;
                    releases[1] += 1;
                }
                "M12" => released[1] = false,
                _ => {
                    for (i, letter) in ['B', 'C'].into_iter().enumerate() {
                        if let Some(v) = word.strip_prefix(letter) {
                            let changed = last[i].as_deref() != Some(v);
                            assert!(!changed || released[i], "{letter} moves to {v} with its brake engaged in `{line}`:\n{text}");
                            last[i] = Some(v.to_string());
                        }
                    }
                }
            }
        }
    }
    assert!(!released[0] && !released[1], "the program ends with a brake released:\n{text}");
    releases
}

#[test]
fn the_unwind_turns_the_table_with_its_brakes_released() {
    // G91 G28 C0. turns C like any other move: M13 before it, on the approach and at the end.
    let face = path("Face", "em", 5000.0, vec![rapid(p(0.0, 0.0, 1.0)), line(p(1.0, 0.0, 1.0), 30.0)]);
    let options = PostOptions { rotary_clamps: true, ..PostOptions::default() };
    for paths in [vec![path("Wrap", "em", 8000.0, spiral(4)), face], vec![path("Wrap", "em", 8000.0, spiral(5))]] {
        let text = run_with(&umc_b_limited(), 54, &paths, options.clone(), Some(&WindingTable)).unwrap_or_else(|e| panic!("{e}"));
        assert!(text.contains("G91 G28 C0."), "{text}");
        assert_no_turn_while_braked(&text);
    }
}

#[test]
fn walking_a_whole_program_the_table_never_turns_braked_and_a_fast_tool_change_never_drops_z_first() {
    // Two 3+2 ops with a tool change between (the +X face at B-90 C0, the -X face at B-90 C-180), a
    // TCPC op, then home at the end.
    let side = |op: &str, id: &str, x_side: f64| {
        let mut tp = path(op, id, 3000.0, vec![cycle([0.0; 3], DrillCycle::Drill { dwell_s: 0.0 }, 0.25, 0.1, 5.0)]);
        tp.work_plane = Some((p(x_side, 0.0, -0.5), [0.0, 1.0, 0.0], [x_side, 0.0, 0.0]));
        tp
    };
    let s = std::f64::consts::FRAC_1_SQRT_2;
    let tilt = [s, 0.0, s];
    let swarf = path(
        "Swarf",
        "em",
        8000.0,
        vec![
            rapid(p(0.0, 0.0, 2.0)),
            Move { role: solidcraft_cam_model::MoveRole::Auto, kind: MoveKind::Rapid, to: p(0.0, 0.0, 1.0), axis: tilt, feed: 0.0 },
            Move { role: solidcraft_cam_model::MoveRole::Auto, kind: MoveKind::Linear, to: p(0.5, 0.0, 1.0), axis: tilt, feed: 10.0 * IN },
        ],
    );
    let paths = [side("Side A", "drill", 1.0), side("Side B", "tap", -1.0), swarf];
    let options = PostOptions { rotary_clamps: true, fast_tool_change: true, ..PostOptions::default() };
    let text = run_with(&umc(), 54, &paths, options, Some(&TestTable)).unwrap_or_else(|e| panic!("{e}"));
    // The walk itself catches a turn with the brakes on: the same program without brake codes fails it.
    let unbraked = run_with(&umc(), 54, &paths, PostOptions::default(), Some(&TestTable)).unwrap_or_default();
    assert!(std::panic::catch_unwind(|| assert_no_turn_while_braked(&unbraked)).is_err());
    let releases = assert_no_turn_while_braked(&text);
    // Released for each op's turn (3) and the return home (1).
    assert_eq!(releases, [4, 4], "{text}");
    assert_eq!(starts_with_their_feed(&text), 3, "{text}");
    assert_block(&text, &["G00 G90 G54 B-90. C0."]);
    assert_block(&text, &["G00 G90 G54 B-90. C-180."]);
    assert!(text.contains("G234 H1"), "{text}");

    let lines: Vec<&str> = text.lines().collect();
    for (i, l) in lines.iter().enumerate().filter(|(_, l)| l.ends_with("M06")) {
        // No G53 Z0. just before M06 (M06 takes Z up itself).
        let before = lines[..i].iter().rev().find(|l| !l.starts_with('('));
        assert_ne!(before.copied(), Some("G00 G53 Z0."), "{text}");
        // After M06, X and Y are positioned before Z comes down with G43.
        let rest = &lines[i + 1..];
        let xy = rest.iter().position(|l| !l.starts_with('(') && l.split_whitespace().any(|w| w.starts_with('X')));
        let z = rest.iter().position(|l| l.starts_with("G43") || l.starts_with("G234"));
        assert!(matches!((xy, z), (Some(a), Some(b)) if a < b), "after `{l}`, XY must come before Z:\n{text}");
    }

    // A hand-loaded tool has no M06 to lift Z, so its program still sends Z home first.
    let mut t = tools();
    let mut big = tool("big", 9, ToolKind::FaceMill, 4.0 * IN, "4IN FACE MILL");
    big.manual_tool_change = true;
    t.push(big);
    let face = |op: &str, id: &str| path(op, id, 1000.0, vec![rapid(p(0.0, 0.0, 1.0)), line(p(1.0, 0.0, 1.0), 10.0)]);
    let paths = [face("Rough", "em"), face("Face", "big")];
    let (m0, s0) = (vf2(), setup(54));
    let programs = post_programs(&PostJob {
        program_number: 1001,
        comment: "Plate".into(),
        machine: &m0,
        tools: &t,
        setups: vec![PostSetup { setup: &s0, toolpaths: &paths }],
        kinematics: None,
        options: PostOptions { fast_tool_change: true, ..PostOptions::default() },
        program_names: Vec::new(),
        part_file: None,
    })
    .unwrap_or_else(|e| panic!("{e}"));
    let hand = programs.iter().find(|p| p.hand_loaded_tool == Some(9)).map(|p| p.text.as_str()).unwrap_or_default();
    assert_block(hand, &["G00 G53 Z0.", "(FACE)", "(PUT T1 AWAY, LOAD T9 BY HAND)"]);
}

mod haas_read;
mod mazak;
mod program_cut;

/// [`TestTable`] with C kept on the turn nearest the previous angle, as the shop's kinematics
/// keep a continuous rotary through a wrapped cut, so C winds past 360 degrees.
struct WindingTable;

impl RotaryKinematics for WindingTable {
    fn solve(&self, a: [f64; 3], previous: Option<&[f64]>) -> Result<Vec<f64>, String> {
        let mut angles = TestTable.solve(a, previous)?;
        if let (Some(c), Some(prev)) = (angles.get_mut(1), previous.and_then(|p| p.get(1).copied())) {
            *c += std::f64::consts::TAU * ((prev - *c) / std::f64::consts::TAU).round();
        }
        Ok(angles)
    }
    fn table_rotate(&self, angles: &[f64], v: [f64; 3]) -> [f64; 3] {
        TestTable.table_rotate(angles, v)
    }
}

/// The UMC as the shop runs it: B limited, C continuous.
fn umc_b_limited() -> Machine {
    let mut m = umc();
    for a in &mut m.table_axes {
        if a.address == 'B' {
            a.limits = RotaryLimits { min: Some(-35f64.to_radians()), max: Some(120f64.to_radians()) };
        }
    }
    m
}

/// A cut that turns the tool axis (tilted 45 degrees) about Z by `quarters` quarter turns, one a
/// move: under the test table, C = -90 degrees per quarter.
fn spiral(quarters: u32) -> Vec<Move> {
    let s = std::f64::consts::FRAC_1_SQRT_2;
    let mut moves = vec![
        rapid(p(0.0, 0.0, 2.0)),
        Move { role: solidcraft_cam_model::MoveRole::Auto, kind: MoveKind::Rapid, to: p(0.0, 0.0, 1.0), axis: [s, 0.0, s], feed: 0.0 },
    ];
    for q in 1..=quarters {
        let t = f64::from(q) * std::f64::consts::FRAC_PI_2;
        moves.push(Move {
            role: solidcraft_cam_model::MoveRole::Auto,
            kind: MoveKind::Linear,
            to: p(0.0, 0.0, 1.0),
            axis: [s * t.cos(), s * t.sin(), s],
            feed: 10.0 * IN,
        });
    }
    moves.push(Move {
        role: solidcraft_cam_model::MoveRole::Auto,
        kind: MoveKind::Rapid,
        to: p(0.0, 0.0, 2.0),
        axis: moves.last().map_or([0.0, 0.0, 1.0], |m| m.axis),
        feed: 0.0,
    });
    moves
}

fn run_winding(paths: &[Toolpath]) -> String {
    match run_with(&umc_b_limited(), 54, paths, PostOptions::default(), Some(&WindingTable)) {
        Ok(s) => s,
        Err(e) => panic!("post failed: {e}"),
    }
}

#[test]
fn c_winds_past_360_through_the_cut_and_g28_rewinds_it_the_short_way_at_the_end() {
    // Five quarter turns: C -90, -180, -270, -360, -450, never wrapped back.
    let text = run_winding(&[path("Wrap", "em", 8000.0, spiral(5))]);
    assert_block(
        &text,
        &[
            "G01 Z1. B-45. F1000.",
            "C-90. F10.",
            "C-180.",
            "C-270.",
            "C-360.",
            "C-450.",
            "Z2. F1000.",
            "G49",
            "G00 G53 Z0.",
            "M09",
            "M05",
            // Haas Setting 108 (Quick Rotary G28): from C-450 (-90 on the dial) back +90 to zero,
            // not five quarter turns back; B is limited and never wound, so not named.
            "(UNWIND - SETTING 108 QUICK ROTARY G28 MUST BE ON)",
            "G91 G28 C0.",
            "G00 G90 B0. C0.",
            "M30",
        ],
    );
    no_absolute_g28(&text);
}

/// Every G28 the post writes is incremental (`G91 G28`): under G90 its axis word is an
/// intermediate point in work coordinates, an ordinary long wind-back move before the return.
#[track_caller]
fn no_absolute_g28(text: &str) {
    for l in text.lines().filter(|l| l.contains("G28") && !l.starts_with('(')) {
        assert!(l.starts_with("G91 G28 ") && !l.contains("G90"), "{l}\n{text}");
    }
}

#[test]
fn a_wound_c_is_rewound_before_the_next_toolpath_turns_the_table() {
    let face = path("Face", "em", 5000.0, vec![rapid(p(0.0, 0.0, 1.0)), line(p(1.0, 0.0, 1.0), 30.0)]);
    let text = run_winding(&[path("Wrap", "em", 8000.0, spiral(4)), face]);
    assert_block(&text, &["(FACE)", "(UNWIND - SETTING 108 QUICK ROTARY G28 MUST BE ON)", "G91 G28 C0.", "G00 G90 G54 B0. C0."]);
    // Once only: the end of the program finds C at zero.
    assert_eq!(text.lines().filter(|l| l.contains("G28") && !l.starts_with('(')).count(), 1, "{text}");
    no_absolute_g28(&text);
}

#[test]
fn x_and_y_go_home_before_the_unwind_turns_the_table() {
    // home_xy_before_index clears the part before every table turn, the unwind's included.
    let face = path("Face", "em", 5000.0, vec![rapid(p(0.0, 0.0, 1.0)), line(p(1.0, 0.0, 1.0), 30.0)]);
    let options = PostOptions { home_xy_before_index: true, ..PostOptions::default() };
    let paths = [path("Wrap", "em", 8000.0, spiral(4)), face];
    let text = run_with(&umc_b_limited(), 54, &paths, options.clone(), Some(&WindingTable)).unwrap_or_else(|e| panic!("{e}"));
    assert_block(&text, &["G00 G53 X0. Y0.", "(UNWIND - SETTING 108 QUICK ROTARY G28 MUST BE ON)", "G91 G28 C0.", "G00 G90 G54 B0. C0."]);
    // At the end of the program too.
    let text = run_with(&umc_b_limited(), 54, &paths[..1], options, Some(&WindingTable)).unwrap_or_else(|e| panic!("{e}"));
    assert_block(&text, &["G00 G53 X0. Y0.", "(UNWIND - SETTING 108 QUICK ROTARY G28 MUST BE ON)", "G91 G28 C0.", "G00 G90 B0. C0."]);
    let lines: Vec<&str> = text.lines().collect();
    for i in (0..lines.len()).filter(|&i| lines[i].starts_with("G91 G28")) {
        assert_eq!(lines[..i].iter().rev().find(|l| !l.starts_with('(')).copied(), Some("G00 G53 X0. Y0."), "{text}");
    }
}

#[test]
fn c_within_half_a_turn_of_zero_goes_back_without_g28() {
    // One quarter turn (C-90) and two (C-180, exactly half): a plain C0. is already the short way.
    for quarters in [1, 2] {
        let text = run_winding(&[path("Wrap", "em", 8000.0, spiral(quarters))]);
        assert!(!text.contains("G28"), "{quarters}: {text}");
        assert!(!text.contains("UNWIND"), "{quarters}: {text}");
        assert_block(&text, &["M05", "G00 G90 B0. C0.", "M30"]);
    }
}

// ----- Manual NC entries (plan "Manual NC"; Haas Mill Programming Workbook: M00/M01 p. 19, G04
// p. 48, comments p. 23) ---------------------------------------------------------------------

fn manual_nc(op: &str, action: solidcraft_cam_model::ManualAction) -> Toolpath {
    Toolpath {
        operation: op.into(),
        tool: String::new(),
        spindle_rpm: 0.0,
        coolant: Coolant::Off,
        work_plane: None,
        moves: vec![Move { role: solidcraft_cam_model::MoveRole::Auto, kind: MoveKind::Manual { action }, to: [0.0; 3], axis: UP, feed: 0.0 }],
        findings: vec![],
        control_profile: None,
    }
}

fn cut(op: &str, tool: &str) -> Toolpath {
    path(op, tool, 5000.0, vec![rapid(p(0.0, 0.0, 1.0)), line(p(1.0, 0.0, 1.0), 10.0)])
}

#[test]
fn a_stop_between_two_operations_of_one_tool_ends_the_first_and_starts_the_second_afresh() {
    use solidcraft_cam_model::ManualAction;
    let text = run(&vf2(), &[cut("Face", "em"), manual_nc("Flip", ManualAction::Stop { text: "flip part".into() }), cut("Contour", "em")]);
    // Before the stop: coolant off, spindle stopped, Z home. After it the same tool writes no
    // tool change, but Z home, the work offset, S M03, G43 H and coolant are all written again.
    assert_block(
        &text,
        &[
            "G01 X1. F10.",
            "M09",
            "M05",
            "G00 G53 Z0.",
            "(FLIP PART)",
            "M00",
            "(CONTOUR)",
            "G00 G53 Z0.",
            "G00 G90 G54 X0. Y0. S5000 M03",
            "G43 H1 Z1. M08",
            "G01 X1. F10.",
        ],
    );
    assert_eq!(text.matches("M06").count(), 1, "{text}");
}

/// Verify Vera on #484: after a stop, the next operation on the same tool starts the spindle
/// again, so the tool change after it still stops the spindle before Z goes home.
#[test]
fn after_a_stop_and_a_cut_on_the_same_tool_the_next_tool_change_stops_the_spindle() {
    use solidcraft_cam_model::ManualAction;
    let paths = [cut("Face", "em"), manual_nc("Flip", ManualAction::Stop { text: "flip part".into() }), cut("Contour", "em"), cut("Spot", "drill")];
    let text = run(&vf2(), &paths);
    let after_stop: Vec<&str> = text.lines().skip_while(|l| *l != "M00").collect();
    let joined = after_stop.join("\n");
    assert_block(&joined, &["G01 X1. F10.", "M09", "M05", "G00 G53 Z0.", "(SPOT)", "T2 M06"]);
}

/// Verify Vera on #484: typed lines may start the spindle, so the tool change after them writes M05.
#[test]
fn after_typed_lines_the_tool_change_stops_the_spindle() {
    use solidcraft_cam_model::ManualAction;
    let lines = ManualAction::PassThrough { lines: vec!["S500 M03".into()] };
    let text = run(&vf2(), &[cut("Face", "em"), manual_nc("Typed", lines), cut("Spot", "drill")]);
    let after: Vec<&str> = text.lines().skip_while(|l| *l != "S500 M03").collect();
    let joined = after.join("\n");
    assert_block(&joined, &["M05", "G00 G53 Z0.", "(SPOT)", "T2 M06"]);
}

#[test]
fn a_comment_between_two_operations_changes_nothing() {
    use solidcraft_cam_model::ManualAction;
    let text = run(&vf2(), &[cut("Face", "em"), manual_nc("Note", ManualAction::Comment { text: "check jaws".into() }), cut("Contour", "em")]);
    assert_block(&text, &["G01 X1. F10.", "(CHECK JAWS)", "(CONTOUR)"]);
    // Only the program's end stops the spindle.
    assert_eq!(text.matches("M05").count(), 1, "{text}");
}

#[test]
fn a_dwell_is_always_written_in_seconds_with_a_decimal_point() {
    use solidcraft_cam_model::ManualAction;
    let text = run(
        &vf2(),
        &[
            cut("Face", "em"),
            manual_nc("Wait", ManualAction::Dwell { seconds: 2.0 }),
            manual_nc("Wait more", ManualAction::Dwell { seconds: 0.5 }),
            cut("Contour", "em"),
        ],
    );
    assert_block(&text, &["M09", "M05", "G00 G53 Z0.", "G04 P2.", "M05", "G04 P0.5"]);
}

#[test]
fn typed_lines_are_posted_as_typed_and_the_tool_is_called_again_after_them() {
    use solidcraft_cam_model::ManualAction;
    let lines = ManualAction::PassThrough { lines: vec![" M50 ".into(), "G04 P1.".into()] };
    let text = run(&vf2(), &[cut("Face", "em"), manual_nc("Typed", lines), cut("Contour", "em")]);
    assert_block(&text, &["G00 G53 Z0.", "(MANUAL NC - 2 LINES AS TYPED)", "M50", "G04 P1.", "G20", "G00 G17 G40 G49 G80 G90 G94 G98"]);
    assert_eq!(text.matches("T1 M06").count(), 2, "{text}");
}

/// Verify Vera on #313: typed lines may leave the control in another mode (metric, incremental,
/// inverse-time feed); the program's safe-start block goes again before the next operation, so it
/// still reads inch, absolute, feed per minute.
#[test]
fn after_typed_lines_the_safe_start_block_is_written_again() {
    use solidcraft_cam_model::ManualAction;
    let lines = ManualAction::PassThrough { lines: vec!["G21 G91 G93".into()] };
    let text = run(&vf2(), &[cut("Face", "em"), manual_nc("Typed", lines), cut("Contour", "em")]);
    let typed_at = text.lines().position(|l| l == "G21 G91 G93").unwrap_or(usize::MAX);
    let after: Vec<&str> = text.lines().skip(typed_at.saturating_add(1)).collect();
    assert_eq!(after.first().copied(), Some("G20"), "{text}");
    assert_eq!(after.get(1).copied(), Some("G00 G17 G40 G49 G80 G90 G94 G98"), "{text}");
    // The contour after it is cut in inch, absolute, per minute, with its tool called again.
    assert_block(&text, &["T1 M06"]);
    assert!(after.contains(&"G01 X1. F10."), "{text}");
    assert!(!after.iter().skip(2).any(|l| l.contains("G21") || l.contains("G91") || l.contains("G93")), "{text}");
}

#[test]
fn a_typed_line_that_has_its_own_block_number_gets_no_second_one() {
    use solidcraft_cam_model::ManualAction;
    let lines = ManualAction::PassThrough { lines: vec!["N900 M50".into(), "M51".into()] };
    let options = PostOptions { sequence_numbers: Some(10), ..PostOptions::default() };
    let text = run_with(&vf2(), 54, &[cut("Face", "em"), manual_nc("Typed", lines)], options, None).unwrap_or_default();
    assert!(text.lines().any(|l| l == "N900 M50"), "{text}");
    assert!(text.lines().any(|l| l.starts_with('N') && l.ends_with(" M51") && !l.contains("N900")), "{text}");
}

#[test]
fn an_optional_stop_before_a_tool_change_is_written_once() {
    use solidcraft_cam_model::ManualAction;
    let options = PostOptions { optional_stop: true, ..PostOptions::default() };
    let paths = [cut("Face", "em"), manual_nc("Check", ManualAction::OptionalStop), cut("Spot", "drill"), cut("Tap", "tap")];
    let text = run_with(&vf2(), 54, &paths, options, None).unwrap_or_default();
    // The operator may have jogged during the stop: Z home again before the tool change.
    assert_block(&text, &["M05", "G00 G53 Z0.", "M01", "G00 G53 Z0.", "(SPOT)", "T2 M06"]);
    // One M01 for the entry before T2, and the option's own before T3.
    assert_eq!(text.matches("M01").count(), 2, "{text}");
}

#[test]
fn a_stop_first_in_the_program_comes_before_the_first_tool() {
    use solidcraft_cam_model::ManualAction;
    let text = run(&vf2(), &[manual_nc("Load", ManualAction::Stop { text: "load part".into() }), cut("Face", "em")]);
    assert_block(&text, &["(OP10 - TOP)", "M05", "G00 G53 Z0.", "(LOAD PART)", "M00", "G00 G53 Z0.", "(FACE)", "T1 M06"]);
}

#[test]
fn after_a_stop_a_tilted_operation_turns_the_table_and_invokes_dwo_again() {
    use solidcraft_cam_model::ManualAction;
    let side = || {
        let mut tp = path("Side hole", "drill", 3000.0, vec![cycle([0.0; 3], DrillCycle::Drill { dwell_s: 0.0 }, 0.25, 0.1, 5.0)]);
        tp.work_plane = Some((p(1.0, 0.0, -0.5), [0.0, 1.0, 0.0], [1.0, 0.0, 0.0]));
        tp
    };
    let text = run(&umc(), &[side(), manual_nc("Chips", ManualAction::Stop { text: "blow chips".into() }), side()]);
    assert_block(&text, &["G80", "M09", "M05", "G255", "G00 G53 Z0.", "(BLOW CHIPS)", "M00"]);
    assert_eq!(text.matches("G00 G90 G54 B-90. C0.").count(), 2, "{text}");
    assert_eq!(text.matches("G254").count(), 2, "{text}");
}

#[test]
fn a_manual_entry_goes_in_the_program_of_the_operation_before_it() {
    use solidcraft_cam_model::ManualAction;
    let mut t = tools();
    let mut big = tool("big", 9, ToolKind::FaceMill, 4.0 * IN, "4IN FACE MILL");
    big.manual_tool_change = true;
    t.push(big);
    let paths = [cut("Rough", "em"), manual_nc("Flip", ManualAction::Stop { text: "flip".into() }), cut("Face", "big"), cut("Spot", "drill")];
    let (m0, s0) = (vf2(), setup(54));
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
    let pieces = plan_programs(&job).unwrap_or_default();
    assert_eq!(pieces.iter().map(|p| p.tools.clone()).collect::<Vec<_>>(), [vec![1], vec![9], vec![2]]);
    let programs = post_programs(&job).unwrap_or_default();
    assert_eq!(programs.len(), 3);
    assert!(programs[0].text.contains("(FLIP)\nM00"), "{}", programs[0].text);
    assert!(!programs[1].text.contains("M00"), "{}", programs[1].text);
    // The hand-loaded program still knows T1 is the changer tool in the spindle.
    assert!(programs[1].text.contains("(PUT T1 AWAY, LOAD T9 BY HAND)"), "{}", programs[1].text);
}

#[test]
fn a_manual_entry_with_a_cut_in_it_or_a_bad_dwell_is_refused() {
    use solidcraft_cam_model::ManualAction;
    let mut mixed = manual_nc("Odd", ManualAction::OptionalStop);
    mixed.moves.push(line(p(1.0, 0.0, 0.0), 10.0));
    assert!(run_with(&vf2(), 54, &[cut("Face", "em"), mixed], PostOptions::default(), None).is_err());
    let short = manual_nc("Short", ManualAction::Dwell { seconds: 0.0001 });
    assert!(run_with(&vf2(), 54, &[cut("Face", "em"), short], PostOptions::default(), None).is_err());
}

/// Go-through: a broken Manual NC stop on the Haas is left out with a warning that says the
/// program does NOT stop there, and the operations around it still post.
#[test]
fn a_broken_manual_stop_is_left_out_and_says_the_program_does_not_stop() {
    use solidcraft_cam_model::ManualAction;
    let mut odd = manual_nc("Flip", ManualAction::Stop { text: "flip".into() });
    odd.moves.push(line(p(1.0, 0.0, 0.0), 10.0));
    let (m, s0) = (vf2(), setup(54));
    let paths = [cut("Face", "em"), odd, cut("Contour", "em")];
    let job = PostJob {
        program_number: 1001,
        comment: "Plate".into(),
        machine: &m,
        tools: &tools(),
        setups: vec![PostSetup { setup: &s0, toolpaths: &paths }],
        kinematics: None,
        options: PostOptions::default(),
        program_names: Vec::new(),
        part_file: None,
    };
    let (nc, warnings) = crate::haas::post_with_warnings(&job).unwrap();
    let left: Vec<_> = warnings.iter().filter(|w| w.left_out).collect();
    assert_eq!(left.len(), 1, "{warnings:?}");
    assert_eq!(left[0].operation.as_deref(), Some("Flip"));
    assert!(left[0].text.contains("does NOT stop"), "{}", left[0].text);
    assert!(nc.contains("FLIP LEFT OUT"), "{nc}");
    assert!(!nc.contains("M00"), "{nc}");
    assert!(nc.contains("(CONTOUR)") || nc.to_uppercase().contains("CONTOUR"), "{nc}");
}

fn mazak_job_text(paths: &[Toolpath]) -> (String, Vec<crate::PostWarning>) {
    let mut m = vf2();
    m.post = "mazak-smooth".into();
    let s0 = setup(54);
    let tools = tools();
    let job = PostJob {
        program_number: 1001,
        comment: "Plate".into(),
        machine: &m,
        tools: &tools,
        setups: vec![PostSetup { setup: &s0, toolpaths: paths }],
        kinematics: None,
        options: PostOptions::default(),
        program_names: Vec::new(),
        part_file: None,
    };
    crate::mazak::post_with_warnings(&job).unwrap()
}

/// Plan "Manual NC finish": the Mazak writes each entry after finishing the operation before it
/// (HA12PB0013E 3-2 M00/M01; HT14PB0100E 8-1 G04 in whole thousandths), and the next operation
/// states its whole start again.
#[test]
fn the_mazak_post_writes_stops_dwells_comments_and_typed_lines() {
    use solidcraft_cam_model::ManualAction;
    let paths = [
        cut("Face", "em"),
        manual_nc("Flip", ManualAction::Stop { text: "flip part".into() }),
        manual_nc("Look", ManualAction::OptionalStop),
        manual_nc("Wait", ManualAction::Dwell { seconds: 1.5 }),
        manual_nc("Note", ManualAction::Comment { text: "check jaws".into() }),
        manual_nc("Typed", ManualAction::PassThrough { lines: vec![" M50 ".into()] }),
        cut("Contour", "em"),
    ];
    let (nc, warnings) = mazak_job_text(&paths);
    assert!(warnings.iter().all(|w| !w.left_out), "{warnings:?}");
    assert_block(
        &nc,
        &[
            "G01 X1. F10.",
            "M09",
            "M05",
            "G00 G53 Z0.",
            "(FLIP PART)",
            "M00",
            "M05",
            "G00 G53 Z0.",
            "M01",
            "M05",
            "G00 G53 Z0.",
            "G04 P1500",
            "(CHECK JAWS)",
            "M05",
            "(MANUAL NC - 1 LINES AS TYPED)",
            "M50",
        ],
    );
    // After typed lines: the safe line again, Z home, and the tool called again.
    let after: Vec<&str> = nc.lines().skip_while(|l| *l != "M50").collect();
    assert_block(&after.join("\n"), &["G00 G17 G40 G49 G64 G69 G80 G90 G94 G98", "G00 G53 Z0.", "(CONTOUR)", "T1 T0 M06", "(1/2 FLAT EM)"]);
    assert!(after.iter().any(|l| l.contains("S5000 M03")), "{nc}");
    assert!(after.iter().any(|l| l.starts_with("G43 H1")), "{nc}");
}

/// Plan "Manual NC finish": the Mazak's tool break check is not cited yet, so it is left out by
/// name and the rest posts.
#[test]
fn the_mazak_post_leaves_out_a_tool_break_check_by_name() {
    use solidcraft_cam_model::ManualAction;
    let paths = [cut("Face", "em"), manual_nc("Check", ManualAction::BreakCheck { tool: Some("em".into()), tolerance: 0.254 }), cut("Contour", "em")];
    let (nc, warnings) = mazak_job_text(&paths);
    let left: Vec<_> = warnings.iter().filter(|w| w.left_out).collect();
    assert_eq!(left.len(), 1, "{warnings:?}");
    assert_eq!(left[0].operation.as_deref(), Some("Check"));
    assert!(left[0].text.contains("tool break check"), "{}", left[0].text);
    assert!(!nc.contains("P9853"), "{nc}");
    assert!(nc.contains("(CONTOUR)") && nc.contains("M30"), "{nc}");
}

/// Plan "Manual NC finish": Renishaw H-2000-6223 (Haas copy) p. 6-2, `G65 P9853 B1. T H` with no
/// `M` (alarm 1099 on a broken tool). The cycle cancels the length offset (p. 3-7), so the next
/// operation calls its tool and `G43 H` again even on the same tool.
#[test]
fn a_tool_break_check_on_the_haas_measures_the_tool_and_the_next_operation_starts_afresh() {
    use solidcraft_cam_model::ManualAction;
    let paths =
        [cut("Spot", "drill"), manual_nc("Check", ManualAction::BreakCheck { tool: Some("drill".into()), tolerance: 0.254 }), cut("Spot 2", "drill")];
    let text = run(&vf2(), &paths);
    assert_block(&text, &["M09", "M05", "G00 G53 Z0.", "(BREAK CHECK T2)", "G65 P9853 B1. T2. H0.01"]);
    let after: Vec<&str> = text.lines().skip_while(|l| !l.starts_with("G65 P9853")).collect();
    assert_block(&after.join("\n"), &["G00 G53 Z0.", "(SPOT 2)", "T2 M06"]);
    assert!(after.iter().any(|l| l.starts_with("G43 H2")), "{text}");
}

/// Plan "Manual NC finish": a break check with no tool before it (or a tool the job doesn't have)
/// is left out with why; the rest posts.
#[test]
fn a_tool_break_check_with_no_tool_is_left_out_and_the_rest_posts() {
    use solidcraft_cam_model::ManualAction;
    for (tool, says) in [(None, "no tool before it"), (Some("gone".to_string()), "not in the job's tools")] {
        let paths = [manual_nc("Check", ManualAction::BreakCheck { tool, tolerance: 0.254 }), cut("Face", "em")];
        let (m, ts, s0) = (vf2(), tools(), setup(54));
        let job = PostJob {
            program_number: 1001,
            comment: "Plate".into(),
            machine: &m,
            tools: &ts,
            setups: vec![PostSetup { setup: &s0, toolpaths: &paths }],
            kinematics: None,
            options: PostOptions::default(),
            program_names: Vec::new(),
            part_file: None,
        };
        let (nc, warnings) = crate::haas::post_with_warnings(&job).unwrap();
        let left: Vec<_> = warnings.iter().filter(|w| w.left_out).collect();
        assert_eq!(left.len(), 1, "{warnings:?}");
        assert!(left[0].text.contains(says), "{}", left[0].text);
        assert!(!nc.contains("P9853") && nc.contains("(FACE)"), "{nc}");
    }
}

/// George, 2026-12-22: only some machines have a tool setter on the table. On one without, the
/// break check is left out by name and the rest posts; where nobody has said, it posts with a
/// warning; on one with a setter nothing is said.
#[test]
fn a_tool_break_check_needs_a_tool_setter_on_the_machine() {
    use solidcraft_cam_model::ManualAction;
    let paths =
        [cut("Spot", "drill"), manual_nc("Check", ManualAction::BreakCheck { tool: Some("drill".into()), tolerance: 0.254 }), cut("Spot 2", "drill")];
    for (setter, posted, says) in [(Some(true), true, None), (None, true, Some("has a tool setter")), (Some(false), false, Some("has none"))] {
        let mut m = vf2();
        m.tool_setter = setter;
        let (nc, warnings) = run_warned(&m, &setup(54), &tools(), &paths, PostOptions::default(), None).unwrap();
        assert_eq!(nc.contains("P9853"), posted, "{setter:?}\n{nc}");
        assert!(nc.contains("(SPOT 2)"), "{nc}");
        let said: Vec<_> = warnings.iter().filter(|w| w.operation.as_deref() == Some("Check") && w.text.contains("tool setter")).collect();
        assert_eq!(said.len(), usize::from(says.is_some()), "{warnings:?}");
        if let (Some(w), Some(says)) = (said.first(), says) {
            assert!(w.text.contains(says) && w.left_out != posted, "{w:?}");
        }
    }
}

/// A job saved before machines said so carries a copy of the VF-9 with nothing in the field: the
/// shop's own VF-9 answers for it (Verify Vera on #693).
#[test]
fn an_older_copy_of_a_shop_machine_with_no_tool_setter_leaves_the_break_check_out() {
    use solidcraft_cam_model::ManualAction;
    let paths = [cut("Spot", "drill"), manual_nc("Check", ManualAction::BreakCheck { tool: Some("drill".into()), tolerance: 0.254 })];
    for (mut m, posted) in [(solidcraft_cam_kinematics::vf_9(), false), (solidcraft_cam_kinematics::vm_6(), true)] {
        m.tool_setter = None;
        let (nc, warnings) = run_warned(&m, &setup(54), &tools(), &paths, PostOptions::default(), None).unwrap();
        assert_eq!(nc.contains("P9853"), posted, "{}\n{nc}", m.id);
        assert_eq!(warnings.iter().any(|w| w.text.contains("tool setter")), !posted, "{warnings:?}");
    }
}

/// Vera on #604: a probe is never sent to the tool setter, and a hand-loaded tool can't be checked
/// (the cycle's O9850 takes the tool from the changer): each is left out with why; the rest posts.
#[test]
fn a_tool_break_check_of_a_probe_or_a_hand_loaded_tool_is_left_out() {
    use solidcraft_cam_model::ManualAction;
    let mut ts = probe_tools();
    if let Some(em) = ts.iter_mut().find(|t| t.id == "em") {
        em.manual_tool_change = true;
    }
    for (tool, says) in [("probe", "can't check a probe (T24)"), ("em", "can't check a hand-loaded tool (T1)")] {
        let paths = [
            cut("Spot", "drill"),
            manual_nc("Check", ManualAction::BreakCheck { tool: Some(tool.into()), tolerance: 0.254 }),
            cut("Spot 2", "drill"),
        ];
        let (nc, warnings) = run_warned(&vf2(), &setup(54), &ts, &paths, PostOptions::default(), None).unwrap_or_default();
        let left: Vec<_> = warnings.iter().filter(|w| w.left_out).collect();
        assert_eq!(left.len(), 1, "{warnings:?}");
        assert!(left[0].operation.as_deref() == Some("Check") && left[0].text.contains(says), "{}", left[0].text);
        assert!(!nc.contains("P9853") && nc.contains("(SPOT 2)"), "{nc}");
    }
}

/// Vera on #604: "Probe cycles cannot be used while co-ordinate rotation is in force": a break
/// check in a setup turned by an angle probe writes `G69` before `G65 P9853`, and the next
/// operation turns again from #520.
#[test]
fn a_tool_break_check_in_a_turned_setup_turns_back_first() {
    use solidcraft_cam_model::{AngleUse, ManualAction};
    let paths = [
        angle_probe("Probe angle", 2.0, AngleUse::Rotate),
        cut("Spot", "drill"),
        manual_nc("Check", ManualAction::BreakCheck { tool: Some("drill".into()), tolerance: 0.254 }),
        face("Face B"),
    ];
    let (text, _) = run_warned(&vf2(), &setup(54), &probe_tools(), &paths, PostOptions::default(), None).unwrap_or_default();
    let lines: Vec<&str> = text.lines().collect();
    let all = |l: &str| lines.iter().enumerate().filter(|(_, x)| x.starts_with(l)).map(|(i, _)| i).collect::<Vec<_>>();
    let (g68, g69, check) = (all("G68 X0. Y0. R#520"), all("G69"), all("G65 P9853"));
    assert_eq!(check.len(), 1, "{text}");
    // Turned for the spot, turned back before the check, turned again for the face.
    assert!(g68.len() == 2 && g68[0] < check[0] && g68[1] > check[0], "{text}");
    assert!(g69.iter().any(|&i| g68[0] < i && i < check[0]), "{text}");
}

/// Vera on #604: O9850 homes only Z and Y, so on a UMC the table stays tilted from a 3+2
/// operation: the break check says so (the post never moves B on its own).
#[test]
fn a_tool_break_check_after_a_tilted_operation_warns_that_the_table_is_tilted() {
    use solidcraft_cam_model::ManualAction;
    let check = || manual_nc("Check", ManualAction::BreakCheck { tool: Some("em".into()), tolerance: 0.254 });
    let mut side = cut("Side", "em");
    side.work_plane = Some((p(1.0, 0.0, -0.5), [0.0, 1.0, 0.0], [1.0, 0.0, 0.0]));
    let tilted = |w: &crate::PostWarning| w.operation.as_deref() == Some("Check") && w.text.contains("the table is tilted");
    let (text, warnings) = run_warned(&umc(), &setup(54), &tools(), &[side, check()], PostOptions::default(), Some(&TestTable)).unwrap_or_default();
    assert!(text.contains("G65 P9853") && warnings.iter().any(tilted), "{warnings:?}\n{text}");
    // Level, nothing said.
    let (_, warnings) =
        run_warned(&umc(), &setup(54), &tools(), &[cut("Top", "em"), check()], PostOptions::default(), Some(&TestTable)).unwrap_or_default();
    assert!(!warnings.iter().any(tilted), "{warnings:?}");
}

/// George's go-through rule (2026-12-08): a post lists what the programmer must know beside the
/// program, and the comment for a left-out operation says which one and why.
#[test]
fn post_warnings_read_as_comments_and_a_clean_program_has_none() {
    let left = crate::PostWarning::left_out("Probe 1", "no probing cycle on this control");
    assert!(left.left_out);
    assert_eq!(left.comment(), "PROBE 1 LEFT OUT: NO PROBING CYCLE ON THIS CONTROL");
    let warn = crate::PostWarning::about("Face", "feed cut to the machine's maximum");
    assert!(!warn.left_out);
    assert_eq!(warn.comment(), "WARNING FACE: FEED CUT TO THE MACHINE'S MAXIMUM");
    let whole = crate::PostWarning { operation: None, text: "part check was not run".into(), left_out: false };
    assert_eq!(whole.comment(), "WARNING PROGRAM: PART CHECK WAS NOT RUN");

    // A clean program posts with an empty list, on both posts.
    let t = tools();
    let paths = [path("Face", "em", 1000.0, vec![rapid(p(0.0, 0.0, 1.0)), line(p(1.0, 0.0, 1.0), 10.0)])];
    let (m0, s0) = (vf2(), setup(54));
    let job = PostJob {
        program_number: 1,
        comment: "CLEAN".into(),
        machine: &m0,
        tools: &t,
        setups: vec![PostSetup { setup: &s0, toolpaths: &paths }],
        kinematics: None,
        options: PostOptions::default(),
        program_names: Vec::new(),
        part_file: None,
    };
    let (text, warnings) = crate::post_with_warnings(&job).unwrap_or_default();
    assert!(text.contains("G01") && warnings.is_empty(), "{text}\n{warnings:?}");
    assert!(crate::post_programs(&job).unwrap_or_default().iter().all(|p| p.warnings.is_empty()));
}

/// George's go-through rule (2026-12-08): an operation the control has no correct code for is
/// left out whole, with a comment where it would have been and a warning, and the rest posts as if
/// it were never there.
#[test]
fn an_operation_the_control_cannot_run_is_left_out_and_the_rest_posts() {
    let ok = || vec![rapid(p(0.0, 0.0, 1.0)), line(p(1.0, 0.0, 1.0), 10.0)];
    let mut mist = path("Mist", "drill", 4000.0, ok());
    mist.coolant = Coolant::Mist;
    let paths = [path("Face", "em", 5000.0, ok()), mist, path("Tap", "tap", 500.0, ok())];
    let (text, warnings) = run_warned(&vf2(), &setup(54), &tools(), &paths, PostOptions::default(), None).unwrap_or_default();
    assert!(matches!(&warnings[..], [w] if w.left_out && w.operation.as_deref() == Some("Mist") && w.text.contains("no mist")), "{warnings:?}");
    assert!(text.contains("(MIST LEFT OUT: HAAS MILLS HAVE NO MIST COOLANT CODE"), "{text}");
    // Nothing of the left-out operation: no T2, and the tap's tool change follows the face's.
    assert!(!text.contains("T2 M06") && !text.contains("(Mist)") && !text.contains("S4000"), "{text}");
    assert_block(&text, &["T3 M06"]);
    let face_at = text.find("T1 M06").unwrap_or(usize::MAX);
    let left_at = text.find("(MIST LEFT OUT").unwrap_or(0);
    let tap_at = text.find("T3 M06").unwrap_or(0);
    assert!(face_at < left_at && left_at < tap_at, "{text}");
    // The same job without the left-out operation posts the same blocks around it.
    let (clean, none) =
        run_warned(&vf2(), &setup(54), &tools(), &[paths[0].clone(), paths[2].clone()], PostOptions::default(), None).unwrap_or_default();
    assert!(none.is_empty());
    // The reason is written whole, over as many comment lines as it takes.
    let reason: Vec<&str> = text.lines().skip_while(|l| !l.starts_with("(MIST LEFT OUT")).take_while(|l| l.starts_with('(')).collect();
    assert!(reason.len() > 1 && reason.iter().all(|l| l.len() <= 62), "{text}");
    let strip = |t: &str| {
        let mut in_reason = false;
        t.lines()
            .filter(|l| {
                in_reason = l.starts_with("(MIST LEFT OUT") || (in_reason && l.starts_with('(') && !l.starts_with("(FACE") && !l.starts_with("(TAP"));
                !in_reason && !l.is_empty() && !l.contains("#7 DRILL")
            })
            .collect::<Vec<_>>()
            .join("\n")
    };
    assert_eq!(strip(&text), strip(&clean));

    // Two tools with one number: posted, with a warning that names both.
    let mut t = tools();
    t.push(tool("em2", 1, ToolKind::FlatEndMill, 0.25 * IN, "1/4 FLAT EM"));
    let (text, warnings) =
        run_warned(&vf2(), &setup(54), &t, &[path("A", "em", 5000.0, ok()), path("B", "em2", 6000.0, ok())], PostOptions::default(), None)
            .unwrap_or_default();
    assert!(text.contains("S6000"), "{text}");
    assert!(
        matches!(&warnings[..], [w] if !w.left_out && w.operation.as_deref() == Some("B") && w.text.contains("`em` and `em2` both have number T1")),
        "{warnings:?}"
    );
}

/// Go-through (Verify Vera, 2026-12-08): Generate hands out a toolpath with no moves when it
/// could make nothing. Both posts leave that operation out by name, with no tool change, spindle
/// or tool-list line for it, and post the rest.
#[test]
fn an_operation_with_no_moves_is_left_out_on_both_posts() {
    let ok = || vec![rapid(p(0.0, 0.0, 1.0)), line(p(1.0, 0.0, 1.0), 10.0)];
    let mut mazak = vf2();
    mazak.post = "mazak-smooth".into();
    for machine in [vf2(), mazak] {
        // Only section marks count as no moves too.
        let empty = path("Spot", "drill", 4000.0, vec![]);
        let marks = path("Chamfer", "drill", 3000.0, vec![section("Pass 1", false)]);
        let paths = [path("Face", "em", 5000.0, ok()), empty, marks, path("Tap", "tap", 500.0, ok())];
        let (text, warnings) = run_warned(&machine, &setup(54), &tools(), &paths, PostOptions::default(), None).unwrap();
        let left: Vec<_> = warnings.iter().filter(|w| w.left_out).collect();
        assert_eq!(left.len(), 2, "{}: {warnings:?}", machine.post);
        assert_eq!(left[0].operation.as_deref(), Some("Spot"));
        assert_eq!(left[0].text, "Spot has no moves");
        assert_eq!(left[1].text, "Chamfer has no moves");
        assert!(text.contains("SPOT LEFT OUT: SPOT HAS NO MOVES"), "{text}");
        // Nothing of the drill: no tool change, no staging, no tool-list line, no spindle.
        assert!(!text.contains("T2") && !text.contains("S4000") && !text.contains("S3000"), "{}: {text}", machine.post);
        assert!(text.contains("T1") && text.contains("T3"), "{text}");
    }
}

/// Verify Vera on #327: a toolpath with no moves before a hand-loaded tool goes at the top of that
/// tool's program (left out there by name), never in a near-empty program of its own.
#[test]
fn an_operation_with_no_moves_makes_no_program_of_its_own() {
    let ok = || vec![rapid(p(0.0, 0.0, 1.0)), line(p(1.0, 0.0, 1.0), 10.0)];
    let mut t = tools();
    t.push({
        let mut big = tool("big", 9, ToolKind::FlatEndMill, 2.0 * IN, "2 FLAT EM");
        big.manual_tool_change = true;
        big
    });
    let paths = [path("Spot", "drill", 4000.0, vec![]), path("Face", "big", 1000.0, ok()), path("Contour", "em", 5000.0, ok())];
    let (m0, s0) = (vf2(), setup(54));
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
    let programs = crate::post_programs(&job).unwrap();
    assert_eq!(programs.len(), 2, "{programs:?}");
    assert!(programs[0].text.contains("SPOT LEFT OUT: SPOT HAS NO MOVES"), "{}", programs[0].text);
    assert!(programs[0].text.contains("LOAD T9 BY HAND"), "{}", programs[0].text);
    assert!(programs[0].warnings.iter().any(|w| w.left_out && w.text == "Spot has no moves"));
}

/// The same for a toolpath whose tool is not in the job's tools (Verify Vera on #327).
#[test]
fn an_operation_with_a_missing_tool_makes_no_program_of_its_own() {
    let ok = || vec![rapid(p(0.0, 0.0, 1.0)), line(p(1.0, 0.0, 1.0), 10.0)];
    let mut t = tools();
    t.push({
        let mut big = tool("big", 9, ToolKind::FlatEndMill, 2.0 * IN, "2 FLAT EM");
        big.manual_tool_change = true;
        big
    });
    let paths = [path("Spot", "gone", 4000.0, ok()), path("Face", "big", 1000.0, ok()), path("Contour", "em", 5000.0, ok())];
    let (m0, s0) = (vf2(), setup(54));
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
    let programs = crate::post_programs(&job).unwrap();
    assert_eq!(programs.len(), 2, "{programs:?}");
    assert!(programs[0].text.contains("SPOT LEFT OUT"), "{}", programs[0].text);
    assert!(programs[0].text.contains("LOAD T9 BY HAND"), "{}", programs[0].text);
}

/// Three vises on a VF-2SS table, G54 to G56 (George, 2026-12-07): the setup runs in the offset
/// of the vise holding the stock (G55), the program cuts in G55 and its probing writes G55 (S2),
/// never another vise's register.
#[test]
fn a_setup_held_in_the_g55_vise_posts_and_probes_in_g55() {
    use solidcraft_cam_model::{FixtureUse, Frame, ProbeAxis, ProbeCycle};
    let def: solidcraft_cam_model::FixtureDef = serde_json::from_value(serde_json::json!({
        "id": "kurt", "name": "6 in Kurt", "kind": "vise", "source": "test",
        "model": {"path": "vise.step", "sha256": ""},
        "parts": [{"name": "base", "bodies": ["Body"], "role": "base"}],
        "seat": {"frame": {"origin": [0, 0, 50], "x_axis": [1, 0, 0], "z_axis": [0, 0, 1]}, "jaw_height": 40},
        "mounts": [{"origin": [0, 0, 0], "x_axis": [1, 0, 0], "z_axis": [0, 0, 1]}]
    }))
    .unwrap_or_else(|e| panic!("{e}"));
    let config: solidcraft_cam_model::FixtureConfig = serde_json::from_value(serde_json::json!({"name": ""})).unwrap_or_else(|e| panic!("{e}"));
    let vise = |id: &str, number: u8, x: Option<f64>| FixtureUse {
        id: id.into(),
        def: def.clone(),
        config: config.clone(),
        at: x.map(|x| Frame { origin: [x, 0.0, -100.0], x_axis: [1.0, 0.0, 0.0], z_axis: UP }),
        offset: Some(WorkOffset::Standard { number }),
        idle: false,
        group: None,
        joined: None, joint: None,
        piece: None,
        jaws: None,
    };
    let mut s = setup(54);
    s.workholding = vec![vise("kurt", 54, Some(-250.0)), vise("kurt-2", 55, None), vise("kurt-3", 56, Some(250.0))];
    assert_eq!(s.follow_holding_offset(), Some(WorkOffset::Standard { number: 54 }));
    let moves = vec![
        rapid(p(1.0, 1.0, 1.0)),
        guarded(p(1.0, 1.0, 0.4)),
        probe_at(p(1.0, 1.0, 0.4), ProbeCycle::Surface { axis: ProbeAxis::Z, target: 0.0 }),
        rapid(p(1.0, 1.0, 1.0)),
    ];
    let text =
        run_setup(&vf2(), &s, &probe_tools(), &[probe_path("Probe top", moves)], PostOptions::default(), None).unwrap_or_else(|e| panic!("{e}"));
    assert_block(&text, &["G00 G90 G55 X1. Y1.", "G43 H24 Z1.", "G55", "G65 P9832", "G65 P9810 X1. Y1. Z0.4 F40.", "G65 P9811 Z0. Q0.4 S2."]);
    for other in ["G54", "G56", "S1.", "S3."] {
        assert!(!text.split_whitespace().any(|w| w == other), "{other} in:\n{text}");
    }
}

/// The number after `letter` on every line of `text` with the word `on`, comments left out.
fn words_of(text: &str, letter: char, on: &str) -> Vec<f64> {
    text.lines()
        .filter(|l| !l.starts_with('(') && l.split(' ').any(|w| w == on))
        .filter_map(|l| l.split(' ').find_map(|w| w.strip_prefix(letter)?.parse().ok()))
        .collect()
}

/// Integrator Iggy, 2026-12-23: a library T5 that became another number kept H5 and D5, so the
/// machine would cut it with T5's length. The program is written as it stands, and says so in its
/// header and in a warning; a tool on its own offsets says nothing.
#[test]
fn a_tool_renumbered_without_its_offsets_is_posted_with_a_red_line() {
    use solidcraft_cam_model::{ProbeCycle, ProbeUpdate};
    let mut t = probe_tools();
    t[0].number = 9;
    t[0].length_offset = 5;
    t[0].diameter_offset = 5;
    let cut = |tool: &str| {
        let moves = vec![rapid(p(0.0, 0.0, 1.0)), line(p(0.0, 0.0, -0.1), 20.0), line(p(1.0, 0.0, -0.1), 20.0), rapid(p(1.0, 0.0, 1.0))];
        path("Contour", tool, 5000.0, moves)
    };
    let check = probe_path(
        "Check bore",
        vec![
            rapid(p(2.0, 1.0, 1.0)),
            guarded(p(2.0, 1.0, -0.25)),
            probe_updating(
                p(2.0, 1.0, -0.25),
                ProbeCycle::Bore { diameter: 0.75 * IN },
                ProbeUpdate::ToolOffset { tool: "em".into(), null_band: 0.0, limit: 0.254 },
            ),
            guarded(p(2.0, 1.0, 1.0)),
        ],
    );
    // The program's own warnings: the probe's about the correction itself are another test's.
    let run = |t: &[Tool], paths: &[Toolpath]| {
        let (text, warnings) = run_warned(&vf2(), &setup(54), t, paths, PostOptions::default(), None).unwrap_or_else(|e| panic!("{e}"));
        (text, warnings.into_iter().filter(|w| w.operation.is_none()).collect::<Vec<_>>())
    };
    let (text, warnings) = run(&t, &[cut("em"), check.clone(), cut("drill")]);
    assert_eq!(words_of(&text, 'H', "G43"), [5.0, 24.0, 2.0], "{text}");
    assert_eq!(words_of(&text, 'T', "P9814"), [5.0], "{text}");
    let line = "T9 (1/2 FLAT EM) runs with H5 and D5: H5 and D5 are not T9's own offsets";
    assert_eq!(warnings, [crate::PostWarning { operation: None, text: line.into(), left_out: false }]);
    // In the header, before any motion, whole.
    let head: String = text.lines().take_while(|l| !l.starts_with("G20")).map(|l| l.trim_matches(['(', ')'])).collect::<Vec<_>>().join(" ");
    assert!(head.contains("WARNING: T9 [1/2 FLAT EM] RUNS WITH H5 AND D5: H5 AND D5 ARE NOT T9'S OWN OFFSETS"), "{head}");
    // Only the diameter offset the probe corrects is another tool's, and that tool cuts nothing here.
    t[0].length_offset = 9;
    let (_, warnings) = run(&t, &[check.clone()]);
    assert_eq!(warnings.iter().map(|w| w.text.as_str()).collect::<Vec<_>>(), ["T9 (1/2 FLAT EM) runs with H9 and D5: D5 is not T9's own offset"]);
    // Every tool on its own numbers: nothing is said.
    let (text, warnings) = run(&probe_tools(), &[cut("em"), check, cut("drill")]);
    assert!(warnings.is_empty() && !text.contains("OWN OFFSET"), "{warnings:?}");
}

/// The shop sets G187 once per operation, P2 on the adaptive and
/// P3 on the contours, the bore and the chamfer, and never changes it inside an operation; a
/// contour that leaves stock roughs. The strategies' own "last depth is finishing" mark is
/// overruled for those operations, and a facing operation keeps its face level.
#[test]
fn smoothing_is_set_once_per_operation_by_what_the_operation_does() {
    let kind = |v: serde_json::Value| -> OperationKind {
        let mut v = v;
        if let Some(m) = v.as_object_mut() {
            let face = operation("x", Compensation::Computer);
            if let OperationKind::ThreeAxis(Strategy::Face { passes, .. }) = face.kind {
                m.insert("passes".into(), serde_json::to_value(passes).unwrap_or_default());
            }
        }
        OperationKind::ThreeAxis(serde_json::from_value(v).unwrap_or_else(|e| panic!("{e}")))
    };
    let moves = || {
        vec![section("depth 1", false), rapid(p(0.0, 0.0, 1.0)), line(p(1.0, 0.0, 1.0), 10.0), section("depth 2", true), line(p(2.0, 0.0, 1.0), 10.0)]
    };
    let shop = solidcraft_cam_kinematics::haas_shop_post_defaults();
    let levels = |k: OperationKind| -> Vec<String> {
        let mut s = setup(54);
        let mut op = operation("op", Compensation::Computer);
        op.kind = k;
        s.operations = vec![op];
        let text = run_setup(&vf2(), &s, &tools(), &[path("op", "em", 5000.0, moves())], shop.clone(), None).unwrap_or_default();
        text.lines().filter(|l| l.contains("G187")).map(|l| l.split_once(' ').map_or(l, |(_, b)| b).to_string()).collect()
    };
    assert_eq!(levels(kind(serde_json::json!({"strategy": "adaptive2d", "faces": [], "optimal_load": 1.0}))), ["G187 P2"]);
    assert_eq!(levels(kind(serde_json::json!({"strategy": "contour2d", "edges": [], "side": "outside"}))), ["G187 P3"]);
    assert_eq!(levels(kind(serde_json::json!({"strategy": "chamfer2d", "edges": [], "width": 0.5, "tip_offset": 0.5}))), ["G187 P3"]);
    // A contour leaving stock for a later pass roughs.
    let mut rough = kind(serde_json::json!({"strategy": "contour2d", "edges": [], "side": "outside"}));
    if let OperationKind::ThreeAxis(Strategy::Contour2d { passes, .. }) = &mut rough {
        passes.radial_stock_to_leave = 0.25;
    }
    assert_eq!(levels(rough), ["G187 P2"]);
    // Facing keeps its level; an operation the rule doesn't name follows its sections as before.
    assert_eq!(levels(operation("op", Compensation::Computer).kind), ["G187 P1"]);
}

/// The shop drills a row of holes in one cycle, the next hole by
/// its `X` alone (`G98 G81 X-0.75 ...`, `X0.75`, `G80`). A rapid between two holes of the same
/// cycle at the level the cycle returns to (G98) is that `X Y` block; any other rapid still
/// cancels the cycle first.
#[test]
fn a_rapid_between_holes_of_one_cycle_is_the_cycles_next_xy() {
    let drill = DrillCycle::Drill { dwell_s: 0.0 };
    let moves = vec![
        rapid(p(0.0, 0.0, 1.0)),
        cycle(p(0.0, 0.0, 0.0), drill, 0.25, 0.1, 5.0),
        rapid(p(1.0, 0.0, 1.0)),
        cycle(p(1.0, 0.0, 0.0), drill, 0.25, 0.1, 5.0),
        // Up and over: not at the return level, so the cycle ends first.
        rapid(p(1.0, 0.0, 2.0)),
        rapid(p(3.0, 0.0, 2.0)),
        cycle(p(3.0, 0.0, 0.0), drill, 0.25, 0.1, 5.0),
        // At the return level but not over the next hole: never an X Y block inside the cycle.
        rapid(p(4.0, 1.0, 2.0)),
        cycle(p(5.0, 0.0, 0.0), drill, 0.25, 0.1, 5.0),
    ];
    let text = run(&vf2(), &[path("Holes", "drill", 2000.0, moves)]);
    assert_block(
        &text,
        &[
            "G98 G81 X0. Y0. Z-0.25 R0.1 F5.",
            "X1. Y0.",
            "G80",
            "G00 Z2.",
            "X3.",
            "G98 G81 X3. Y0. Z-0.25 R0.1 F5.",
            "G80",
            "G00 X4. Y1.",
            "G98 G81 X5. Y0. Z-0.25 R0.1 F5.",
            "G80",
        ],
    );
}

/// Between the two webs the toolpath rose to the same clearance twice, and the
/// post wrote the same `G65 P9810` twice. A protected move to where the probe already is moves
/// nothing and is not written.
#[test]
fn a_protected_move_to_where_the_probe_is_is_not_written() {
    use solidcraft_cam_model::{ProbeAxis, ProbeCycle};
    let moves = vec![
        rapid(p(1.0, 1.0, 1.0)),
        guarded(p(1.0, 1.0, 0.4)),
        probe_at(p(1.0, 1.0, 0.4), ProbeCycle::Surface { axis: ProbeAxis::Z, target: 0.0 }),
        rapid(p(1.0, 1.0, 1.0)),
        rapid(p(1.0, 1.0, 1.0)),
        guarded(p(1.0, 1.0, 0.4)),
        probe_at(p(1.0, 1.0, 0.4), ProbeCycle::Surface { axis: ProbeAxis::Z, target: 0.0 }),
        rapid(p(1.0, 1.0, 1.0)),
    ];
    let text = post_probe(55, probe_path("Probe top", moves), PostOptions::default()).unwrap_or_else(|e| panic!("{e}"));
    assert_block(
        &text,
        &[
            "G65 P9811 Z0. Q0.4 S2.",
            "G65 P9810 X1. Y1. Z1. F40.",
            "G65 P9810 X1. Y1. Z0.4 F40.",
            "G65 P9811 Z0. Q0.4 S2.",
            "G65 P9810 X1. Y1. Z1. F40.",
            "G65 P9833",
        ],
    );
}

/// Vera on #498: an operation whose name is blank is called by its id, so it still gets a
/// comment of its own.
#[test]
fn an_operation_with_a_blank_name_is_called_by_its_id() {
    let mut s = setup(54);
    let mut op = operation("op-8", Compensation::Computer);
    op.name = "  ".into();
    s.operations = vec![op];
    let moves = vec![rapid(p(0.0, 0.0, 1.0)), line(p(1.0, 0.0, 1.0), 10.0)];
    let text = run_setup(&vf2(), &s, &tools(), &[path("op-8", "em", 5000.0, moves)], PostOptions::default(), None).unwrap_or_default();
    assert!(text.contains("(OP-8)"), "{text}");
}

/// Vera on #498: two posted operations with the same name get the same comment, so the program
/// can't tell them apart: the later one is named in a warning.
#[test]
fn two_operations_with_one_name_are_said() {
    let mut s = setup(54);
    let mut a = operation("op-1", Compensation::Computer);
    a.name = "Face1".into();
    let mut b = operation("op-2", Compensation::Computer);
    b.name = "face1 ".into();
    s.operations = vec![a, b];
    let moves = || vec![rapid(p(0.0, 0.0, 1.0)), line(p(1.0, 0.0, 1.0), 10.0)];
    let paths = [path("op-1", "em", 5000.0, moves()), path("op-2", "em", 5000.0, moves())];
    let (_, warnings) = run_warned(&vf2(), &s, &tools(), &paths, PostOptions::default(), None).unwrap_or_default();
    let said: Vec<_> = warnings.iter().filter(|w| w.text.contains("also called")).collect();
    assert_eq!(said.len(), 1, "{warnings:?}");
    assert_eq!(said[0].operation.as_deref(), Some("op-2"));
}

/// A second side probed by typed lines: their tool is in the list the operator loads from, with no
/// lowest Z made up for it, and the tool change after them has its optional stop.
#[test]
fn a_tool_typed_lines_call_is_listed_and_the_next_tool_change_stops() {
    use solidcraft_cam_model::ManualAction;
    let stops = PostOptions { optional_stop: true, ..PostOptions::default() };
    let run = |m: &Machine, paths: &[Toolpath]| run_with(m, 54, paths, stops.clone(), Some(&TestTable)).unwrap();
    let typed = |t: &str| manual_nc("Probe bore", ManualAction::PassThrough { lines: vec![format!("{t} M06"), "G65 P9832".into()] });
    let text = run(&vf2(), &[typed("T3"), cut("Face", "em")]);
    let list: Vec<&str> = text.lines().filter(|l| l.starts_with("(T")).collect();
    assert!(list.len() == 2 && list[0].starts_with("(T1 ") && list[1].starts_with("(T3 ") && list[1].contains("1/4-20 TAP"), "{text}");
    assert!(list[0].contains("ZMIN") && !list[1].contains("ZMIN"), "{text}");
    assert_block(&text, &["(FACE)", "M01", "T1 M06"]);
    // One nobody knows is named all the same.
    let text = run(&vf2(), &[typed("T24"), cut("Face", "em")]);
    assert!(text.contains("(T24 - CALLED BY TYPED LINES, NOT IN THE TOOL LIST)"), "{text}");
    // Typed lines that call no tool: nothing listed, and no stop before the program's first tool.
    let text = run(&vf2(), &[manual_nc("Air", ManualAction::PassThrough { lines: vec!["M50".into()] }), cut("Face", "em")]);
    assert!(!text.contains("M01") && text.lines().filter(|l| l.starts_with("(T")).count() == 1, "{text}");
}

/// A toolpath out of date in the other program came in with no moves,
/// Millmold made it, and nothing in the program said so.
#[test]
fn an_operation_made_here_for_one_that_was_out_of_date_says_so_over_its_moves() {
    use solidcraft_cam_model::{Finding, FindingKind, ImportedFrom};
    let with_gap = |op: &str, text: &str| {
        let mut tp = cut(op, "em");
        tp.findings.push(Finding { at: p(0.0, 0.0, 0.0), kind: FindingKind::ImportGap { text: text.into() } });
        tp
    };
    let paths = [cut("Face", "em"), with_gap("Contour", ImportedFrom::OUT_OF_DATE), with_gap("Pocket", "2 of 5 picked edges are not on this model")];
    // The rest of the program is what it is without the line.
    let plain = [cut("Face", "em"), cut("Contour", "em"), cut("Pocket", "em")];
    let haas = |paths: &[Toolpath]| run_warned(&vf2(), &setup(54), &tools(), paths, PostOptions::default(), None).unwrap().0;
    let mazak = |paths: &[Toolpath]| mazak_job_text(paths).0;
    for (nc, without) in [(haas(&paths), haas(&plain)), (mazak(&paths), mazak(&plain))] {
        let lines: Vec<&str> = nc.lines().map(str::trim).collect();
        let comment = |i: usize| lines[i].strip_prefix('(').and_then(|l| l.strip_suffix(')'));
        let first = lines.iter().position(|l| l.starts_with("(WARNING CONTOUR:")).unwrap();
        let said: Vec<&str> = (first..lines.len()).map_while(comment).collect();
        let whole = "WARNING CONTOUR: ITS TOOLPATH WAS OUT OF DATE, THIS ONE WAS MADE NEW. CHECK IT BEFORE IT CUTS";
        assert!(said.join(" ").starts_with(whole), "{said:?}");
        assert_eq!(comment(first - 1), Some("CONTOUR"), "{nc}");
        assert_eq!(nc.matches("WARNING").count(), 1, "{nc}");
        let kept: Vec<&str> = lines.iter().enumerate().filter(|(i, _)| !(first..first + 2).contains(i)).map(|(_, l)| *l).collect();
        let bare = |l: &str| l.split_once(' ').filter(|(n, _)| n.starts_with('N')).map_or(l, |x| x.1).to_string();
        let same = |a: Vec<&str>| a.into_iter().map(bare).collect::<Vec<_>>();
        assert_eq!(same(kept), same(without.lines().map(str::trim).collect()), "{nc}");
    }
}

/// A note typed on a toolpath stands over its moves in both controls' programs, whole and in lines
/// the control takes, and nothing else in the program changes. A note that reads as a tool loaded
/// by hand or as another toolpath's name is still only a note to what reads the program back.
#[test]
fn a_note_to_the_operator_is_over_its_toolpath_and_changes_nothing_else() {
    let paths = [cut("Face", "em"), cut("Contour", "em")];
    let with = |note: &str| {
        let mut s = setup(54);
        let named = |id: &str| Operation { name: id.into(), ..operation(id, Compensation::Computer) };
        s.operations = vec![named("Face"), Operation { note: note.into(), ..named("Contour") }];
        s
    };
    let mut lathe = vf2();
    lathe.post = "mazak-smooth".into();
    let post = |m: &Machine, note: &str| run_warned(m, &with(note), &tools(), &paths, PostOptions::default(), None).unwrap().0;
    let note = "Check the bore here (.500 +/-.001), 50% rapid; then move the clamp on the left side before you go on\nLOAD T9 BY HAND\n\nFace";
    let said = [
        "(CONTOUR)",
        "(NOTE: CHECK THE BORE HERE [.500 +/-.001], 50 PCT RAPID, THEN)",
        "(NOTE: MOVE THE CLAMP ON THE LEFT SIDE BEFORE YOU GO ON)",
        "(NOTE: LOAD T9 BY HAND)",
        "(NOTE: FACE)",
    ];
    for m in [vf2(), lathe] {
        let nc = post(&m, note);
        assert_block(&nc, &said);
        let bare = |l: &str| l.split_once(' ').filter(|(n, _)| n.starts_with('N')).map_or(l, |x| x.1).to_string();
        let rest = |nc: &str| nc.lines().map(str::trim).filter(|l| !l.contains("NOTE: ")).map(bare).collect::<Vec<_>>();
        assert_eq!(rest(&nc), rest(&post(&m, "")), "{nc}");
        assert!(!post(&m, " \n ").contains("NOTE"));
        // A word longer than a line is broken, never cut off.
        let long = "X".repeat(130);
        let kept: usize = post(&m, &long).lines().filter(|l| l.contains("NOTE: ")).map(|l| l.matches('X').count()).sum();
        assert_eq!(kept, 130);
    }
    let read = |note: &str| crate::haas_read::read_back(&post(&vf2(), note), &vf2(), &["Face", "Contour"]);
    let (a, b) = (read(note), read(""));
    let names = |r: &solidcraft_cam_model::NcReadBack| r.sections.iter().map(|s| s.name.clone()).collect::<Vec<_>>();
    assert_eq!(names(&a), names(&b));
    assert_eq!(a.motions.len(), b.motions.len());
}

/// What the control acts on: the program without its comments, block numbers, spaces and empty lines.
fn code_only(text: &str) -> Vec<String> {
    let bare = |l: &str| {
        let l = if l.starts_with('(') { "" } else { l };
        l.split(' ').enumerate().filter(|(i, w)| *i > 0 || !w.starts_with('N')).map(|(_, w)| w).collect::<String>()
    };
    text.lines().map(bare).filter(|l| !l.is_empty()).collect()
}

/// The shop reads a program by its headers: an empty line, then the toolpath's name and its note,
/// then the stop and the tool. None of it changes a code, on either control.
#[test]
fn each_toolpath_stands_apart_under_its_own_header_and_no_code_changes() {
    let mut s = setup(54);
    s.operations = vec![Operation { name: "Contour".into(), note: "Check the clamp".into(), ..operation("Contour", Compensation::Computer) }];
    let drill = path("Drill", "drill", 3000.0, vec![cycle(p(0.0, 0.0, 0.0), DrillCycle::Drill { dwell_s: 0.0 }, 0.25, 0.1, 5.0)]);
    let paths = [cut("Face", "em"), cut("Contour", "em"), drill];
    let mut mazak = vf2();
    mazak.post = "mazak-smooth".into();
    for m in [vf2(), mazak] {
        let post = |options: PostOptions| run_warned(&m, &s, &tools(), &paths, options, None).unwrap().0;
        let shop = PostOptions { sequence_numbers: Some(5), sequence_start: Some(10), optional_stop: true, ..PostOptions::default() };
        let text = post(shop.clone());
        // One toolpath after another on the same tool, and one that changes it.
        assert!(text.contains("\n\n(CONTOUR)\n(NOTE: CHECK THE CLAMP)\nN"), "{text}");
        assert!(text.lines().skip_while(|l| *l != "(DRILL)").nth(1).is_some_and(|l| l.ends_with(" M01")), "{text}");
        assert!(text.contains("\n\n(FACE)\n") && text.contains("\n\n(DRILL)\n"), "{text}");
        assert!(!text.contains("\n\n\n") && !text.starts_with('\n'), "{text}");
        // The numbers and spaces are looks too.
        let code = code_only(&text);
        assert_eq!(code, code_only(&post(PostOptions { sequence_numbers: None, sequence_start: None, ..shop })));
        // As it is, with Windows line ends, and with no empty line at all: one and the same program.
        if m.post != "mazak-smooth" {
            let motions = |t: &str| crate::haas_read::read_back(t, &m, &["Face", "Contour", "Drill"]);
            let tight = text.lines().filter(|l| !l.is_empty()).collect::<Vec<_>>().join("\n");
            let (read, windows, tight) = (motions(&text), motions(&text.replace('\n', "\r\n")), motions(&tight));
            assert!(!read.motions.is_empty());
            assert_eq!(read, windows);
            let moves =
                |r: &solidcraft_cam_model::NcReadBack| r.motions.iter().map(|m| (m.section.clone(), format!("{:?}", m.kind))).collect::<Vec<_>>();
            assert_eq!(moves(&read), moves(&tight));
            assert_eq!(read.sections.iter().map(|s| &s.name).collect::<Vec<_>>(), tight.sections.iter().map(|s| &s.name).collect::<Vec<_>>());
        }
    }
}

/// Posts `paths`, some of a setup's toolpaths, on `machine`: `left_out` are the setup's others.
fn part_file(machine: &Machine, t: &[Tool], paths: &[Toolpath], run_first: &[&str], left_out: &[Toolpath]) -> Vec<crate::Program> {
    part_of(&setup(54), machine, t, paths, run_first, left_out)
}

/// As [`part_file`], of a setup that lists its toolpaths in `order`.
fn part_in_order(machine: &Machine, order: &[&str], paths: &[Toolpath], left_out: &[Toolpath]) -> Vec<crate::Program> {
    let mut s = setup(54);
    s.operations = order.iter().map(|id| operation(id, Compensation::Wear)).collect();
    part_of(&s, machine, &probe_tools(), paths, &[], left_out)
}

fn part_of(s: &Setup, machine: &Machine, t: &[Tool], paths: &[Toolpath], run_first: &[&str], left_out: &[Toolpath]) -> Vec<crate::Program> {
    let run_first: Vec<String> = run_first.iter().map(|n| n.to_string()).collect();
    let job = PostJob {
        program_number: 5001,
        comment: "SAMPLE_OP50T1".into(),
        machine,
        tools: t,
        setups: vec![PostSetup { setup: s, toolpaths: paths }],
        kinematics: None,
        options: PostOptions::default(),
        program_names: Vec::new(),
        part_file: Some(crate::PartFile { run_first: &run_first, left_out, restart: None }),
    };
    post_programs(&job).unwrap_or_default()
}

/// A program with some of a setup's toolpaths is a whole program: the same text as one of only
/// those, with what has to run before it at the top.
#[test]
fn a_part_file_names_what_runs_first_and_changes_no_code() {
    let typed = manual_nc("Blow off", solidcraft_cam_model::ManualAction::PassThrough { lines: vec!["M08".into()] });
    let paths = [face("Face B")];
    let part = part_file(&vf2(), &probe_tools(), &paths, &["sample_OP50R1", "Slot"], &[face("Face A"), typed]);
    let whole = part_file(&vf2(), &probe_tools(), &paths, &[], &[]);
    assert_eq!((part.len(), whole.len()), (1, 1));
    let said = ["(RUN SAMPLE_OP50R1 FIRST)", "(RUN SLOT FIRST)", "(TYPED LINES NOT IN HERE: BLOW OFF)"];
    let at = |l: &str| part[0].text.lines().position(|x| x == l).unwrap_or(usize::MAX);
    assert!(at(said[0]) < at(said[1]) && at(said[1]) < at(said[2]) && at(said[2]) < 8, "{}", part[0].text);
    let without: Vec<&str> = part[0].text.lines().filter(|l| !said.contains(l)).collect();
    assert_eq!(without, whole[0].text.lines().collect::<Vec<_>>());
    assert!(part[0].warnings.is_empty(), "{:?}", part[0].warnings);
    // And with nothing to say of the rest, the same as a program that is no part file.
    let s = setup(54);
    let job = PostJob {
        program_number: 5001,
        comment: "SAMPLE_OP50T1".into(),
        machine: &vf2(),
        tools: &probe_tools(),
        setups: vec![PostSetup { setup: &s, toolpaths: &paths }],
        kinematics: None,
        options: PostOptions::default(),
        program_names: Vec::new(),
        part_file: None,
    };
    assert_eq!(post(&job).unwrap(), whole[0].text);
}

/// Going on with a part a stopped program left on the machine: the file says where it starts and
/// what is done, stops before its first tool change, and cuts what a program of only those does.
#[test]
fn a_restart_stops_before_its_first_tool_and_says_what_is_done() {
    use solidcraft_cam_model::AngleUse;
    let t = probe_tools();
    let with = |operations: Vec<Operation>, paths: &[Toolpath], left: &[Toolpath], restart: bool| {
        let mut s = setup(54);
        s.operations = operations;
        let first = ["SAMPLE_OP50".to_string()];
        let (done, not_here) = (["Face A name".to_string()], ["Face C name".to_string()]);
        let restart = restart.then_some(crate::Restart { done: &done, not_here: &not_here });
        let job = PostJob {
            program_number: 5001,
            comment: "SAMPLE_OP50T1".into(),
            machine: &vf2(),
            tools: &t,
            setups: vec![PostSetup { setup: &s, toolpaths: paths }],
            kinematics: None,
            options: PostOptions { optional_stop: true, ..PostOptions::default() },
            program_names: Vec::new(),
            part_file: Some(crate::PartFile { run_first: &first, left_out: left, restart }),
        };
        post_programs(&job).unwrap().remove(0).text
    };
    let operations = |order: &[&str]| -> Vec<Operation> { order.iter().map(|id| operation(id, Compensation::Wear)).collect() };
    let post = |order: &[&str], paths: &[Toolpath], left: &[Toolpath], restart: bool| with(operations(order), paths, left, restart);
    let order = ["Face A", "Face B", "Face C", "Face D"];
    let (paths, left) = ([face("Face B"), face("Face D")], [face("Face A"), face("Face C")]);
    let text = post(&order, &paths, &left, true);
    let at = |text: &str, l: &str| text.lines().position(|x| x == l).unwrap_or_else(|| panic!("no {l}: {text}"));
    for says in [
        "(STARTS AT: FACE B NAME)",
        "(ALREADY DONE: FACE A NAME)",
        "(NOT IN HERE: FACE C NAME)",
        "(SAME PART, NOT MOVED SINCE)",
        "(TOOL CLEAR OF THE PART BEFORE START)",
    ] {
        assert!(at(&text, says) < at(&text, "M00"), "{text}");
    }
    // What was stopped isn't run again, and nothing turns this setup.
    assert!(
        !text.contains("RUN SAMPLE_OP50 FIRST") && !text.contains("PRESS RESET") && !text.contains("G69") && text.matches("M00").count() == 1,
        "{text}"
    );
    // Up to Z home before the stop and again after it, then everything a tool needs, once more.
    let lines: Vec<&str> = text.lines().collect();
    let stop = at(&text, "M00");
    assert_eq!(lines[stop - 1], "G00 G53 Z0.", "{text}");
    let after = |has: &str| stop + lines[stop..].iter().position(|l| l.contains(has)).unwrap_or_else(|| panic!("no {has}: {text}"));
    let moves = stop + lines[stop..].iter().position(|l| !l.starts_with('(') && !l.contains("G53") && l.contains('X')).unwrap();
    assert!(after("G53 Z0.") < after("M06") && after("M06") < after("G54") && after("G54") <= moves && moves <= after("G43"), "{text}");
    // Otherwise it is the program with only those toolpaths, letter for letter.
    let plain = post(&order, &paths, &left, false);
    let from_first_tool = |t: &str| t[t.find("(FACE B NAME)").unwrap()..].to_string();
    assert_eq!(from_first_tool(&text), from_first_tool(&plain));
    // A setup with a tilted toolpath, not generated now: the operator takes the tilt off.
    let mut its = operations(&order);
    let strategy = its[0].kind.strategy().unwrap().clone();
    its[0].kind = OperationKind::Positional { origin: [0.0; 3], x_axis: [1.0, 0.0, 0.0], z_axis: [0.0, -1.0, 0.0], strategy };
    let text = with(its, &paths, &left[1..], true);
    assert!(at(&text, "(PRESS RESET FIRST, THE TILT MAY STILL BE ON)") < at(&text, "(TOOL CLEAR OF THE PART BEFORE START)"), "{text}");
    // A setup turned by its measured angle: the turn a stopped program left on goes off before
    // anything moves, and the angle it left is asked for.
    let mut its = operations(&["Probe angle", "Face A", "Face B"]);
    let probe = r#"{"probe": "angle_x", "target": [], "angle": {"use": "rotate"}}"#;
    its[0].kind = OperationKind::ThreeAxis(solidcraft_cam_model::Strategy::Probe(serde_json::from_str(probe).unwrap()));
    let probed = angle_probe("Probe angle", 2.0, AngleUse::Rotate);
    let text = with(its.clone(), &[face("Face B")], &[probed, face("Face A")], true);
    let off = at(&text, "G69");
    assert!(off < at(&text, "M00") && text.lines().take(off).all(|l| !l.contains("G53")), "{text}");
    assert!(at(&text, "M00") < at(&text, "IF[#520EQ#0]#3000=1(PROBE THE ANGLE FIRST)"), "{text}");
    // Not generated now, it may have turned the stopped program all the same.
    let text = with(its, &[face("Face B")], &[], true);
    assert!(at(&text, "G69") < at(&text, "M00") && !text.contains("PRESS RESET"), "{text}");
}

/// Cuts that turn by the part's measured angle never run in a part file without one: it stops
/// before the first of them, and takes the angle off at its end like the whole program.
#[test]
fn a_part_file_without_the_angle_probe_stops_until_the_angle_is_there() {
    use solidcraft_cam_model::AngleUse;
    let t = probe_tools();
    let post = |m: &Machine, probe: AngleUse| {
        let p = part_file(m, &t, &[face("Face B")], &["SAMPLE_OP50R1"], &[angle_probe("Probe angle", 2.0, probe), face("Face A")]);
        p.into_iter().next().unwrap()
    };
    let turned = post(&vf2(), AngleUse::Rotate);
    let at = |text: &str, l: &str| text.lines().position(|x| x == l).unwrap_or_else(|| panic!("no {l}: {text}"));
    let stop = at(&turned.text, "IF[#520EQ#0]#3000=1(PROBE THE ANGLE FIRST)");
    assert!(stop < at(&turned.text, "G68 X0. Y0. R#520") && at(&turned.text, "G69") < at(&turned.text, "#520=#0"), "{}", turned.text);
    let first_cut = turned.text.lines().position(|l| l.contains("G43")).unwrap();
    assert!(stop < first_cut, "{}", turned.text);
    assert!(turned.warnings.iter().any(|w| w.operation.as_deref() == Some("Probe angle") && w.text.contains("tick it")), "{:?}", turned.warnings);
    let on_c = post(&umc(), AngleUse::TurnC);
    let stop = at(&on_c.text, "IF[#521EQ#0]#3000=1(PROBE THE ANGLE FIRST)");
    assert!(stop < on_c.text.lines().position(|l| l.contains("G43")).unwrap(), "{}", on_c.text);
    assert_block(&on_c.text, &["G10 L2 P1 G91 C-#521", "G90", "#521=#0"]);
    // One that measures the angle itself needs none left by another program.
    let own = part_file(
        &vf2(),
        &t,
        &[angle_probe("Again", 2.0, AngleUse::Rotate), face("Face B")],
        &[],
        &[angle_probe("Probe angle", 2.0, AngleUse::Rotate)],
    );
    assert!(!own[0].text.contains("PROBE THE ANGLE FIRST") && own[0].text.contains("G68 X0. Y0. R#520"), "{}", own[0].text);
    assert!(!own[0].warnings.iter().any(|w| w.text.contains("tick it")), "{:?}", own[0].warnings);
}

/// What stands where in the whole setup decides which angle turns a cut: one above the file's own
/// angle probe still turns by the one left out above it, one above every angle probe by none.
#[test]
fn a_part_file_turns_each_cut_by_the_angle_the_whole_setup_does() {
    use solidcraft_cam_model::AngleUse;
    for (m, apply, var) in [(vf2(), AngleUse::Rotate, 520), (umc(), AngleUse::TurnC, 521)] {
        let angle = |name: &str| angle_probe(name, 2.0, apply);
        let post = |order: &[&str], paths: &[Toolpath], left: &[Toolpath]| part_in_order(&m, order, paths, left).remove(0);
        let stop = format!("IF[#{var}EQ#0]#3000=1(PROBE THE ANGLE FIRST)");
        let first_cut = |text: &str| text.lines().position(|l| l.contains("G43")).unwrap();
        let has = |p: &crate::Program, says: &str| p.warnings.iter().any(|w| w.text.contains(says));
        // Its own angle probe comes after a cut that turned by the first.
        let whole = ["Probe angle", "Face B", "Again", "Face C"];
        let p = post(&whole, &[face("Face B"), angle("Again"), face("Face C")], &[angle("Probe angle")]);
        let at = p.text.lines().position(|l| l == stop).unwrap_or_else(|| panic!("no stop: {}", p.text));
        assert!(at < first_cut(&p.text) && has(&p, "tick it"), "{}", p.text);
        // Its own comes first: nothing to wait for.
        let p = post(&whole, &[angle("Again"), face("Face C")], &[angle("Probe angle"), face("Face B")]);
        assert!(!p.text.contains("PROBE THE ANGLE FIRST") && !has(&p, "tick it"), "{}", p.text);
        // A cut above the only angle probe was never turned.
        let whole = ["Face B", "Probe angle", "Face C"];
        let p = post(&whole, &[face("Face B")], &[angle("Probe angle"), face("Face C")]);
        assert!(!p.text.contains(&format!("#{var}")) && !p.text.contains("G68") && !has(&p, "angle"), "{}", p.text);
        // One cut above it and one below: no angle is right for both, so it stops whatever is there.
        let p = post(&whole, &[face("Face B"), face("Face C")], &[angle("Probe angle")]);
        let at = p.text.lines().position(|l| l == "#3000=1(PROBE THE ANGLE FIRST)").unwrap_or_else(|| panic!("no stop: {}", p.text));
        assert!(at < first_cut(&p.text) && has(&p, "tick it"), "{}", p.text);
        // Two left out, and cuts that turn by each: the control keeps one angle, so it stops too.
        let whole = ["Probe angle", "Face B", "Again", "Face C"];
        let both = [angle("Probe angle"), angle("Again")];
        let p = post(&whole, &[face("Face B"), face("Face C")], &both);
        let at = p.text.lines().position(|l| l == "#3000=1(PROBE THE ANGLE FIRST)").unwrap_or_else(|| panic!("no stop: {}", p.text));
        assert!(at < first_cut(&p.text) && has(&p, "tick it"), "{}", p.text);
        // Cuts that all turn by the second wait for an angle, whatever the first was.
        let left = [angle("Probe angle"), face("Face B"), angle("Again")];
        let p = post(&whole, &[face("Face C")], &left);
        assert!(p.text.lines().any(|l| l == stop) && !p.text.lines().any(|l| l.starts_with("#3000=1")), "{}", p.text);
        // One left out after its own: said, since the cut turns by the angle before it.
        let whole = ["Probe angle", "Face B", "Again", "Face C"];
        let p = post(&whole, &[angle("Probe angle"), face("Face B"), face("Face C")], &[angle("Again")]);
        assert!(!p.text.contains("PROBE THE ANGLE FIRST") && has(&p, "measures the part's angle again"), "{:?}", p.warnings);
        let p = post(&whole, &[angle("Probe angle"), face("Face B")], &[angle("Again")]);
        assert!(!has(&p, "angle again"), "{:?}", p.warnings);
    }
}

/// A tool loaded by hand cuts a part file in two like any other: what runs first is said at the
/// top of the first, and both know of the angle.
#[test]
fn a_part_file_with_a_hand_loaded_tool_is_two_programs() {
    let mut t = probe_tools();
    let mut big = tool("big", 9, ToolKind::FaceMill, 4.0 * IN, "4IN FACE MILL");
    big.manual_tool_change = true;
    t.push(big);
    let by_hand = path("Big face", "big", 1000.0, vec![rapid(p(0.0, 0.0, 1.0)), line(p(1.0, 0.0, 1.0), 10.0)]);
    let left = [angle_probe("Probe angle", 2.0, solidcraft_cam_model::AngleUse::Rotate)];
    for (paths, hand) in [([by_hand.clone(), face("Face B")], [Some(9), None]), ([face("Face B"), by_hand], [None, Some(9)])] {
        let p = part_file(&vf2(), &t, &paths, &["SAMPLE_OP50R1"], &left);
        assert_eq!(p.iter().map(|p| p.hand_loaded_tool).collect::<Vec<_>>(), hand);
        assert_eq!(p.iter().map(|p| p.text.matches("(RUN SAMPLE_OP50R1 FIRST)").count()).collect::<Vec<_>>(), [1, 0]);
        assert!(p.iter().all(|p| p.text.contains("(PROBE THE ANGLE FIRST)")), "{p:?}");
        assert!(!p[0].text.contains("#520=#0") && p[1].text.contains("#520=#0"), "{p:?}");
    }
}

/// The program that stops is the one that says why, also when it is not the first.
#[test]
fn a_part_files_second_program_says_why_it_stops() {
    let mut t = probe_tools();
    let mut big = tool("big", 9, ToolKind::FaceMill, 4.0 * IN, "4IN FACE MILL");
    big.manual_tool_change = true;
    t.push(big);
    let mut s = setup(54);
    s.operations = ["Big face", "Probe angle", "Face B"].map(|id| operation(id, Compensation::Wear)).into();
    let by_hand = path("Big face", "big", 1000.0, vec![rapid(p(0.0, 0.0, 1.0)), line(p(1.0, 0.0, 1.0), 10.0)]);
    let left = [angle_probe("Probe angle", 2.0, solidcraft_cam_model::AngleUse::Rotate)];
    let p = part_of(&s, &vf2(), &t, &[by_hand, face("Face B")], &[], &left);
    let tells = |p: &crate::Program| (p.text.contains("PROBE THE ANGLE FIRST"), p.warnings.iter().any(|w| w.text.contains("tick it")));
    assert_eq!(p.iter().map(tells).collect::<Vec<_>>(), [(false, false), (true, true)], "{p:?}");
}

/// A tool loaded by hand puts two cuts in two programs: they can't turn by two angles that were
/// both left out, since the control keeps one.
#[test]
fn a_part_files_two_programs_never_turn_by_two_left_out_angles() {
    let mut t = probe_tools();
    let mut big = tool("big", 9, ToolKind::FaceMill, 4.0 * IN, "4IN FACE MILL");
    big.manual_tool_change = true;
    t.push(big);
    let mut s = setup(54);
    s.operations = ["Probe angle", "Big face", "Again", "Face B"].map(|id| operation(id, Compensation::Wear)).into();
    let by_hand = path("Big face", "big", 1000.0, vec![rapid(p(0.0, 0.0, 1.0)), line(p(1.0, 0.0, 1.0), 10.0)]);
    let angle = |name: &str| angle_probe(name, 2.0, solidcraft_cam_model::AngleUse::Rotate);
    let always = |left: &[Toolpath]| {
        let p = part_of(&s, &vf2(), &t, &[by_hand.clone(), face("Face B")], &[], left);
        p.iter().map(|p| p.text.lines().any(|l| l == "#3000=1(PROBE THE ANGLE FIRST)")).collect::<Vec<_>>()
    };
    assert_eq!(always(&[angle("Probe angle"), angle("Again")]), [true, true]);
    assert_eq!(always(&[angle("Probe angle")]), [false, false]);
    // The first runs straight, and the second by the only angle there is.
    assert_eq!(always(&[angle("Again")]), [false, false]);
}

/// The size a probe measures off a cut in another program may be corrected already.
#[test]
fn a_part_file_that_starts_at_a_tool_correction_only_checks_the_size() {
    use solidcraft_cam_model::{ProbeCycle, ProbeUpdate};
    let at = p(2.0, 1.0, -0.25);
    let update = ProbeUpdate::ToolOffset { tool: "em".into(), null_band: 0.0, limit: 0.127 };
    let check = probe_path("Check", vec![rapid(p(2.0, 1.0, 1.0)), guarded(at), probe_updating(at, ProbeCycle::Bore { diameter: 0.75 * IN }, update)]);
    let cycle = |paths: &[Toolpath], left: &[Toolpath]| {
        let p = part_file(&vf2(), &probe_tools(), paths, &[], left).remove(0);
        let line = p.text.lines().find(|l| l.contains("P9814")).unwrap().to_string();
        (line, p.warnings.iter().any(|w| w.text.contains("only checked")), p.text.contains("#3006=1(SIZE OUT OF TOLERANCE)"))
    };
    let (line, said, stops) = cycle(&[check.clone(), face("Finish")], &[face("Rough")]);
    assert!(!line.contains(" T1.") && line.contains(" H0.005") && said && stops, "{line}");
    // The tool cuts in this file too, but the wall it measures was cut by the one left out.
    let on = |order: &[&str], paths: &[Toolpath], left: &[Toolpath]| {
        let p = part_in_order(&vf2(), order, paths, left).remove(0);
        p.warnings.iter().any(|w| w.text.contains("isn't in this program"))
    };
    let whole = ["Pocket", "Wall", "Check", "Finish"];
    assert!(on(&whole, &[face("Pocket"), check.clone(), face("Finish")], &[face("Wall")]));
    assert!(!on(&whole, &[face("Wall"), check.clone(), face("Finish")], &[face("Pocket")]));
    let after = ["Pocket", "Check", "Wall", "Finish"];
    assert!(!on(&after, &[face("Pocket"), check, face("Finish")], &[face("Wall")]), "cut after the probe");
}

/// One setup run in three vises (plan "Several parts per run", the shop's several-vise
/// programs): by tool, each operation cuts every vise before the next, in snake order from the
/// holding vise; the probe goes first in every vise, each probing writes its own vise's offset,
/// each pass retracts to G53 Z0. and calls G43 again, and the comment names the offset.
#[test]
fn a_setup_run_in_three_vises_cuts_by_tool_in_snake_order_and_probes_every_vise_first() {
    use solidcraft_cam_model::{FixtureUse, Frame, ProbeAxis, ProbeCycle, RunOn, RunOrder};
    let def: solidcraft_cam_model::FixtureDef = serde_json::from_value(serde_json::json!({
        "id": "kurt", "name": "6 in Kurt", "kind": "vise", "source": "test",
        "model": {"path": "vise.step", "sha256": ""},
        "parts": [{"name": "base", "bodies": ["Body"], "role": "base"}],
        "seat": {"frame": {"origin": [0, 0, 50], "x_axis": [1, 0, 0], "z_axis": [0, 0, 1]}, "jaw_height": 40},
        "mounts": [{"origin": [0, 0, 0], "x_axis": [1, 0, 0], "z_axis": [0, 0, 1]}]
    }))
    .unwrap_or_else(|e| panic!("{e}"));
    let config: solidcraft_cam_model::FixtureConfig = serde_json::from_value(serde_json::json!({"name": ""})).unwrap_or_else(|e| panic!("{e}"));
    let vise = |id: &str, number: u8, x: Option<f64>| FixtureUse {
        id: id.into(),
        def: def.clone(),
        config: config.clone(),
        at: x.map(|x| Frame { origin: [x, 0.0, -100.0], x_axis: [1.0, 0.0, 0.0], z_axis: UP }),
        offset: Some(WorkOffset::Standard { number }),
        idle: false,
        group: None,
        joined: None, joint: None,
        piece: None,
        jaws: None,
    };
    let mut s = setup(54);
    s.workholding = vec![vise("kurt", 54, None), vise("kurt-2", 55, Some(250.0)), vise("kurt-3", 56, Some(500.0))];
    s.run_on = ["kurt-2", "kurt-3"].iter().map(|id| RunOn { use_id: (*id).into(), offset_place: None }).collect();
    let probe = probe_path(
        "Probe top",
        vec![
            rapid(p(1.0, 1.0, 1.0)),
            guarded(p(1.0, 1.0, 0.4)),
            probe_at(p(1.0, 1.0, 0.4), ProbeCycle::Surface { axis: ProbeAxis::Z, target: 0.0 }),
            rapid(p(1.0, 1.0, 1.0)),
        ],
    );
    let face = |op: &str, id: &str| path(op, id, 1000.0, vec![rapid(p(0.0, 0.0, 1.0)), line(p(1.0, 0.0, 0.5), 10.0)]);
    let paths = [probe, face("Face", "em"), face("Spot", "drill")];
    let text = run_setup(&vf2(), &s, &probe_tools(), &paths, PostOptions::default(), None).unwrap_or_else(|e| panic!("{e}"));
    // The order the passes come in: (comment, offset) as written.
    let passes: Vec<&str> = text.lines().filter(|l| l.contains(" - G5")).map(str::trim).collect();
    let want = [
        "(PROBE TOP - G54)",
        "(PROBE TOP - G55)",
        "(PROBE TOP - G56)",
        "(FACE - G56)",
        "(FACE - G55)",
        "(FACE - G54)",
        "(SPOT - G54)",
        "(SPOT - G55)",
        "(SPOT - G56)",
    ];
    let shown: Vec<&str> = passes.iter().map(|l| l.trim_start_matches(|c: char| c == 'N' || c.is_ascii_digit() || c == ' ')).collect();
    assert_eq!(shown, want, "{text}");
    // Every vise probed in its own register, each wrapped in P9832 / P9833.
    for sw in ["S1.", "S2.", "S3."] {
        assert!(text.lines().any(|l| l.contains("P9811") && l.contains(sw)), "{sw}:\n{text}");
    }
    assert_eq!(text.matches("G65 P9832").count(), 3, "{text}");
    // One tool change per tool; between vises the tool goes up to G53 Z0. and G43 is called again.
    assert_eq!(text.matches("T1 M06").count(), 1, "{text}");
    assert_eq!(text.matches("G43 H1 ").count(), 3, "{text}");
    assert_block(&text, &["(FACE - G55)", "G00 G53 Z0.", "G00 G90 G55 X0. Y0. S1000 M03", "G43 H1 Z1. M08"]);
    assert_eq!(starts_with_their_feed(&text), 9, "{text}");
    // The tool list names each tool's lowest Z in every offset.
    assert!(text.contains("ZMIN=0.5 G54, 0.5 G55, 0.5 G56"), "{text}");

    // By part: every operation in the holding vise, then in each of the others.
    s.run_order = RunOrder::ByPart;
    let text = run_setup(&vf2(), &s, &probe_tools(), &paths, PostOptions::default(), None).unwrap_or_else(|e| panic!("{e}"));
    let shown: Vec<String> = text
        .lines()
        .filter(|l| l.contains(" - G5"))
        .map(|l| l.trim_start_matches(|c: char| c == 'N' || c.is_ascii_digit() || c == ' ').to_string())
        .collect();
    assert_eq!(shown[..3], ["(PROBE TOP - G54)", "(FACE - G54)", "(SPOT - G54)"], "{text}");
    assert_eq!(shown[3..6], ["(PROBE TOP - G55)", "(FACE - G55)", "(SPOT - G55)"], "{text}");
    assert_eq!(text.matches("T1 M06").count(), 3, "{text}");
    // Both tools cut at one feed: each still says it after its tool change, in every vise.
    assert_eq!(starts_with_their_feed(&text), 9, "{text}");

    // A vise that can't run (set up another way than the holding one) is not cut at all.
    s.run_order = RunOrder::ByTool;
    s.workholding[2].config.grip = Some(10.0);
    let text = run_setup(&vf2(), &s, &probe_tools(), &paths, PostOptions::default(), None).unwrap_or_else(|e| panic!("{e}"));
    assert!(!text.split_whitespace().any(|w| w == "G56" || w == "S3."), "{text}");
    assert!(text.contains("(FACE - G55)"), "{text}");
    // Two runs and an angle probe set to turn the program: each vise's angle is checked against
    // its tolerance, but nothing turns (one variable serves the program), and both that and the
    // unchecked travel in the other vise's offset are said (Verify Vera, #624).
    s.run_on.truncate(1);
    let turn = [angle_probe("Probe angle", 2.0, solidcraft_cam_model::AngleUse::Rotate), face("Face", "em")];
    let (text, warnings) = run_warned(&vf2(), &s, &probe_tools(), &turn, PostOptions::default(), None).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(text.matches("G65 P9843").count(), 2, "{text}");
    assert!(!text.contains("#520") && !text.contains("G68"), "{text}");
    assert!(warnings.iter().any(|w| w.text.contains("turning by the measured angle is left out")), "{warnings:?}");
    assert!(warnings.iter().any(|w| w.text.contains("travel is not checked") && w.text.contains("G55")), "{warnings:?}");
    // With every vise's place on the table known, the machine check replays them all: not said.
    let place = |x: f64| Some(solidcraft_cam_model::OffsetPlace { at: [x, 0.0, -300.0], from: solidcraft_cam_model::OffsetFrom::Typed });
    s.run_on[0].offset_place = place(250.0);
    let (_, warnings) = run_warned(&vf2(), &s, &probe_tools(), &turn, PostOptions::default(), None).unwrap_or_else(|e| panic!("{e}"));
    assert!(warnings.iter().any(|w| w.text.contains("travel is not checked")), "the setup's own place is not known: {warnings:?}");
    s.offset_place = place(0.0);
    let (_, warnings) = run_warned(&vf2(), &s, &probe_tools(), &turn, PostOptions::default(), None).unwrap_or_else(|e| panic!("{e}"));
    assert!(!warnings.iter().any(|w| w.text.contains("travel is not checked")), "{warnings:?}");
    s.offset_place = None;
    // Turning C is left out the same way: no offset's C is written, and the program says why.
    let turn_c = [angle_probe("Probe angle", 2.0, solidcraft_cam_model::AngleUse::TurnC), face("Face", "em")];
    let (text, warnings) = run_warned(&umc(), &s, &probe_tools(), &turn_c, PostOptions::default(), None).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(text.matches("G65 P9843").count(), 2, "{text}");
    assert!(!text.contains("#520") && !text.contains("G10"), "{text}");
    assert!(warnings.iter().any(|w| w.text.contains("turning by the measured angle is left out")), "{warnings:?}");
    // A probe that corrects a tool: with every vise cut before the first is measured, each would
    // add the same error to the one offset, so by tool the size is only checked; by part it corrects.
    let bore = ProbeCycle::Bore { diameter: 1.0 * IN };
    let update = solidcraft_cam_model::ProbeUpdate::ToolOffset { tool: "em".into(), null_band: 0.0, limit: 0.254 };
    let sized = probe_path(
        "Probe size",
        vec![rapid(p(1.0, 1.0, 1.0)), guarded(p(1.0, 1.0, 0.4)), probe_updating(p(1.0, 1.0, 0.4), bore, update), guarded(p(1.0, 1.0, 1.0))],
    );
    let sized = [face("Face", "em"), sized];
    let post = |s: &Setup| run_warned(&vf2(), s, &probe_tools(), &sized, PostOptions::default(), None).unwrap_or_else(|e| panic!("{e}"));
    let corrects = |text: &str| text.lines().filter(|l| l.contains("P9814") && l.split_whitespace().any(|w| w.starts_with('T'))).count();
    let (text, warnings) = post(&s);
    assert_eq!((text.matches("G65 P9814").count(), corrects(&text)), (2, 0), "{text}");
    assert_eq!(text.matches("SIZE OUT OF TOLERANCE").count(), 2, "{text}");
    assert_eq!(warnings.iter().filter(|w| w.text.contains("the same tool offset again")).count(), 1, "{warnings:?}");
    s.run_order = RunOrder::ByPart;
    let (text, warnings) = post(&s);
    assert_eq!((text.matches("G65 P9814").count(), corrects(&text)), (2, 2), "{text}");
    assert!(!warnings.iter().any(|w| w.text.contains("the same tool offset again")), "{warnings:?}");
    s.run_order = RunOrder::ByTool;
    // The setup alone posts as before: no offset after the names.
    s.run_on.clear();
    let text = run_setup(&vf2(), &s, &probe_tools(), &paths, PostOptions::default(), None).unwrap_or_else(|e| panic!("{e}"));
    assert!(!text.contains(" - G5"), "{text}");
}

/// How many toolpaths of a program go to their height (`G43` or `G234`), each with its feed on the
/// first line that feeds after it.
fn starts_with_their_feed(text: &str) -> usize {
    let word = |l: &str, any: &[&str]| !l.starts_with('(') && l.split_whitespace().any(|w| any.contains(&w));
    let lines: Vec<&str> = text.lines().collect();
    let starts: Vec<usize> = (0..lines.len()).filter(|i| word(lines[*i], &["G43", "G234"])).collect();
    for (n, from) in starts.iter().enumerate() {
        let to = starts.get(n + 1).copied().unwrap_or(lines.len());
        // Every line that calls a probing macro has its own.
        if lines[from + 1..to].iter().any(|l| word(l, &["G65"])) {
            continue;
        }
        let feeds = |l: &&&str| word(l, &["G01", "G02", "G03", "G73", "G81", "G82", "G83", "G84"]);
        let first = lines[from + 1..to].iter().find(feeds).unwrap_or_else(|| panic!("nothing feeds after line {from}:\n{text}"));
        assert!(first.split_whitespace().any(|w| w.starts_with('F')), "`{first}` has no feed:\n{text}");
    }
    starts.len()
}

/// A program started at a tool cuts at whatever feed the control ran last, unless the line says it:
/// every toolpath's first cut does, also at the feed the toolpath before it ended on.
#[test]
fn the_first_cut_of_every_toolpath_has_its_feed() {
    let drill = |op: &str| path(op, "drill", 5000.0, vec![cycle(p(1.0, 1.0, 0.0), DrillCycle::Drill { dwell_s: 0.0 }, 0.5, 0.1, 10.0)]);
    // Another tool, the same tool again, and a cut after a drill at its feed.
    let paths = [cut("Face", "em"), cut("Contour", "em"), drill("Drill"), cut("Finish", "em")];
    for fast_tool_change in [false, true] {
        let options = PostOptions { fast_tool_change, ..PostOptions::default() };
        let text = run_with(&vf2(), 54, &paths, options, None).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(starts_with_their_feed(&text), 4, "{text}");
        assert_block(&text, &["G43 H1 Z1. M08", "G01 X1. F10.", "M09"]);
    }
    // The lines of one toolpath still name a feed only where it changes.
    let long = path("Long", "em", 5000.0, vec![rapid(p(0.0, 0.0, 1.0)), line(p(1.0, 0.0, 1.0), 10.0), line(p(2.0, 0.0, 1.0), 10.0)]);
    assert_block(&run(&vf2(), &[cut("Face", "em"), long]), &["G01 X1. F10.", "X2."]);
}

/// An upright arc leaves G18 on; cutter comp works in G17, so it goes back on before G41.
#[test]
fn comp_comes_on_in_the_flat_plane_after_an_upright_arc() {
    let mut moves = square(0.25);
    let [x, y, z] = moves[1].to.map(|v| v / IN);
    let over = arc(p(x, y, z), p(x + 0.1, y, z), [0.0, 1.0, 0.0], true, 10.0);
    moves.splice(2..2, [line(p(x + 0.2, y, z), 10.0), over]);
    let text = post_comp(Compensation::Wear, path("Contour", "em", 5000.0, moves), &vf2(), PostOptions::default()).unwrap_or_else(|e| panic!("{e}"));
    let lines: Vec<&str> = text.lines().collect();
    let g18 = lines.iter().position(|l| l.contains("G18")).unwrap_or_else(|| panic!("no upright arc\n{text}"));
    let g41 = lines.iter().position(|l| l.contains("G41")).unwrap_or_else(|| panic!("no G41\n{text}"));
    assert!(g18 < g41 && lines.get(g41 - 1) == Some(&"G17"), "{text}");
}
