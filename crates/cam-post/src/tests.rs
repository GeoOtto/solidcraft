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
        profile_angle: None,
        manual_tool_change: false,
        neck_diameter: None,
        taper_angle: None,
        material: None,
        coolant: Coolant::Flood,
        holder: None,
        presets: vec![],
        extra: BTreeMap::new(),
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
        id: "s1".into(),
        name: "Top".into(),
        op_number: Some(10),
        machine: None,
        wcs: Wcs { origin: [0.0; 3], x_axis: [1.0, 0.0, 0.0], z_axis: UP, offset },
        stock: Stock::Box { min: [0.0; 3], max: [IN; 3], tenon: None },
        stock_rule: None,
        fixture_bodies: vec![],
        workholding: vec![],
        part_bodies: vec![],
        operations: vec![],
    }
}

/// A point in inches.
fn p(x: f64, y: f64, z: f64) -> [f64; 3] {
    [x * IN, y * IN, z * IN]
}
fn rapid(to: [f64; 3]) -> Move {
    Move { kind: MoveKind::Rapid, to, axis: UP, feed: 0.0 }
}
fn line(to: [f64; 3], ipm: f64) -> Move {
    Move { kind: MoveKind::Linear, to, axis: UP, feed: ipm * IN }
}
fn arc(to: [f64; 3], center: [f64; 3], normal: [f64; 3], ccw: bool, ipm: f64) -> Move {
    Move { kind: MoveKind::Arc { center, normal, ccw }, to, axis: UP, feed: ipm * IN }
}
/// A hole `depth_in` deep below `to`, its R plane at Z `r_in` (absolute, the toolpath's frame).
fn cycle(to: [f64; 3], cycle: DrillCycle, depth_in: f64, r_in: f64, ipm: f64) -> Move {
    Move { kind: MoveKind::Cycle { cycle, depth: depth_in * IN, retract: r_in * IN }, to, axis: UP, feed: ipm * IN }
}
fn section(name: &str, finishing: bool) -> Move {
    Move { kind: MoveKind::Section { name: name.into(), finishing }, to: [0.0; 3], axis: [0.0; 3], feed: 0.0 }
}
fn path(op: &str, tool: &str, rpm: f64, moves: Vec<Move>) -> Toolpath {
    Toolpath { operation: op.into(), tool: tool.into(), spindle_rpm: rpm, coolant: Coolant::Flood, work_plane: None, moves, findings: vec![] }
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
    post(&PostJob {
        program_number: 1001,
        comment: "Test (part)".into(),
        machine,
        tools: t,
        setups: vec![PostSetup { setup: s, toolpaths: paths }],
        kinematics: kin,
        options,
        program_names: Vec::new(),
    })
}

fn run(machine: &Machine, paths: &[Toolpath]) -> String {
    match run_with(machine, 54, paths, PostOptions::default(), Some(&TestTable)) {
        Ok(s) => s,
        Err(e) => panic!("post failed: {e}"),
    }
}

/// `expected` appears in `text` as consecutive lines.
#[track_caller]
fn assert_block(text: &str, expected: &[&str]) {
    let lines: Vec<&str> = text.lines().collect();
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
(T1 D=0.5 CR=0. - 1/2 FLAT EM)
G20
G00 G17 G40 G49 G80 G90 G94 G98
(OP10 - TOP)
G00 G53 Z0.
T1 M06
(1/2 FLAT EM)
(CONTOUR)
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
            "T2 M06",
            "(#7 DRILL)",
            "T3",
            "(DRILL)",
            "G00 G90 G54 X0. Y0. S2000 M03",
            "G43 H2 Z0.1 M08",
            "G98 G83 X0. Y0. Z-0.5 R0.1 Q0.1 F5.",
            "X1. Y0.",
            "G80",
            "M09",
            "G00 G53 Z0.",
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
        Move { kind: MoveKind::Rapid, to: p(0.0, 0.0, 1.0), axis: tilt_x, feed: 0.0 },
        Move { kind: MoveKind::Linear, to: p(0.5, 0.0, 1.0), axis: tilt_x, feed: 10.0 * IN },
        Move { kind: MoveKind::Linear, to: p(0.5, 0.0, 0.5), axis: tilt_y, feed: 10.0 * IN },
        Move { kind: MoveKind::Rapid, to: p(0.5, 0.0, 2.0), axis: tilt_y, feed: 0.0 },
    ];
    let text = run(&umc(), &[path("Swarf", "em", 8000.0, moves)]);
    assert_block(
        &text,
        &[
            "(SWARF)",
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
        smoothing: Some(ControlSmoothing { rough: 2, finish: 3, tolerance: None }),
        ..PostOptions::default()
    };
    let text = run_with(&vf2(), 1543, &[path("Face", "em", 5000.0, moves)], options, None).unwrap_or_default();
    assert_block(&text, &["N10 G20", "N20 G00 G17 G40 G49 G80 G90 G94 G98", "(OP10 - TOP)", "N30 G00 G53 Z0.", "N40 T1 M06"]);
    assert_block(&text, &["N50 G00 G90 G154 P3 X0. Y0. S5000 M03", "N60 G187 P2", "N70 G43 H1 Z0.1 M08"]);
    assert_block(&text, &["(FINISH)", "N90 G187 P3", "N100 X2."]);
}

#[test]
fn metric_output_writes_millimetres() {
    let options = PostOptions { units: Units::Millimetre, ..PostOptions::default() };
    let moves = vec![rapid([0.0, 0.0, 10.0]), Move { kind: MoveKind::Linear, to: [12.5, 0.0, 10.0], axis: UP, feed: 500.0 }];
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
    assert!(err(&vf2(), path("Fast", "em", 15000.0, ok()), None).contains("above the machine's 12000"));
    assert!(err(&vf2(), path("Missing", "nope", 5000.0, ok()), None).contains("not in the document's tools"));
    assert!(err(&vf2(), path("Plunge", "em", 5000.0, vec![line(p(0.0, 0.0, 0.0), 10.0)]), None).contains("start with a rapid"));
    let tilted = vec![rapid(p(0.0, 0.0, 1.0)), Move { kind: MoveKind::Linear, to: p(1.0, 0.0, 1.0), axis: [1.0, 0.0, 0.0], feed: 10.0 }];
    assert!(err(&vf2(), path("Tilt", "em", 5000.0, tilted.clone()), None).contains("no tool center point control"));
    assert!(err(&umc(), path("Tilt", "em", 5000.0, tilted.clone()), None).contains("no rotary kinematics"));
    // The test table stops at B-120: a tool axis pointing down needs B-180.
    let under = vec![rapid(p(0.0, 0.0, 1.0)), Move { kind: MoveKind::Linear, to: p(1.0, 0.0, 1.0), axis: [0.0, 0.0, -1.0], feed: 10.0 }];
    assert!(err(&umc(), path("Under", "em", 5000.0, under), Some(&TestTable)).contains("cannot reach"));
    let mut side = path("Side", "em", 5000.0, ok());
    side.work_plane = Some(([0.0; 3], [0.0, 1.0, 0.0], [1.0, 0.0, 0.0]));
    let mut no_dwo = umc();
    no_dwo.dynamic_work_offset = false;
    assert!(err(&no_dwo, side, Some(&TestTable)).contains("dynamic work offset"));
    assert_eq!(
        run_with(&vf2(), 60, &[path("A", "em", 5000.0, ok())], PostOptions::default(), None),
        Err(PostError::WorkOffset("Standard { number: 60 }".into()))
    );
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
    let options = PostOptions { smoothing: Some(ControlSmoothing { rough: 2, finish: 3, tolerance: None }), ..PostOptions::default() };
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
    // An R plane below the face: the cycle reaches R at rapid.
    assert!(refuse(engrave(text("A"), p(0.0, 0.0, 0.0), 0.125, 0.0, 0.005, -0.1, false)).contains("below the face"));
    assert!(refuse(engrave(text("A"), p(0.0, 0.0, 0.0), 0.0001, 0.0, 0.005, 0.1, false)).contains("0.001 in"));
    assert!(refuse(engrave(text("A"), p(0.0, 0.0, 0.0), 0.125, 400.0, 0.005, 0.1, false)).contains("-360 to 360"));
    assert!(refuse(engrave(text("A"), p(0.0, 0.0, 0.0), 0.125, 0.0, 0.0, 0.1, false)).contains("depth"));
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
                Move { kind: MoveKind::Rapid, to: [v, w, v], axis: [w, v, 1.0], feed: v },
                Move { kind: MoveKind::Arc { center: [w, v, 0.0], normal: [v, w, v], ccw: v > 0.0 }, to: [v, 0.0, w], axis: UP, feed: w },
                Move { kind: MoveKind::Cycle { cycle: c, depth: v, retract: w }, to: [w, w, w], axis: UP, feed: v },
                Move { kind: MoveKind::Linear, to: [1.0, 2.0, 3.0], axis: [v, 0.0, w], feed: w },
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
    // The cycle reaches R at rapid: an R between the top and the bottom, or at the bottom, would
    // rapid the drill into the part, so both are refused. An R exactly at the top is allowed.
    for r in [-0.5, -0.1] {
        let bad =
            run_with(&vf2(), 54, &[path("Bad", "drill", 2000.0, vec![cycle(p(0.0, 0.0, 0.0), drill, 0.5, r, 5.0)])], PostOptions::default(), None);
        assert!(bad.err().map(|e| e.to_string()).unwrap_or_default().contains("below the hole's top"), "R {r}");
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
        let text = run_with(&m, 54, &[tp], m.post_defaults.clone(), Some(&kin)).unwrap_or_else(|e| panic!("post failed: {e}"));
        assert_block(&text, &["M11", "M13", "G00 G90 G54 B90. C0.", "M10", "M12", "G254"]);
    }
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
    };
    Operation {
        id: id.into(),
        name: format!("{id} name"),
        tool: "em".into(),
        preset: None,
        spindle_rpm: 5000.0,
        cutting_feed: 500.0,
        plunge_feed: 250.0,
        coolant: Coolant::Flood,
        compensation,
        kind: OperationKind::ThreeAxis(Strategy::Face { passes }),
        suppressed: false,
        edits: Vec::new(),
    }
}

#[test]
fn compensation_at_the_control_is_refused_and_computer_is_posted() {
    let moves = || vec![rapid(p(0.0, 0.0, 1.0)), line(p(1.0, 0.0, 1.0), 10.0)];
    for comp in [Compensation::Control, Compensation::Wear, Compensation::InverseWear] {
        let mut s = setup(54);
        s.operations = vec![operation("Contour", comp)];
        let r = run_setup(&vf2(), &s, &tools(), &[path("Contour", "em", 5000.0, moves())], PostOptions::default(), None);
        assert!(matches!(&r, Err(PostError::Compensation(name, _)) if name == "Contour name"), "{comp:?}: {r:?}");
    }
    let mut s = setup(54);
    s.operations = vec![operation("Contour", Compensation::Computer)];
    let text = run_setup(&vf2(), &s, &tools(), &[path("Contour", "em", 5000.0, moves())], PostOptions::default(), None).unwrap_or_default();
    assert!(text.contains("G01 X1. F10.") && !text.contains("G41") && !text.contains("G42"), "{text}");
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
    }) {
        Ok(p) => p,
        Err(e) => panic!("post failed: {e}"),
    };
    let summary: Vec<(u32, &str, Option<u32>)> = programs.iter().map(|p| (p.number, p.name.as_str(), p.hand_loaded_tool)).collect();
    assert_eq!(summary, [(1001, "Plate", None), (1002, "Plate - T9 BY HAND", Some(9)), (1003, "Plate", None)]);
    let [first, hand, last] = [&programs[0].text, &programs[1].text, &programs[2].text];
    // The changer program never stages the hand-loaded tool.
    assert_block(first, &["T1 M06", "(1/2 FLAT EM)", "T2", "(ROUGH)"]);
    assert_block(first, &["T2 M06", "(#7 DRILL)", "(SPOT)"]);
    assert!(!first.contains("T9") && !first.contains("T3"), "{first}");
    let expected = "%
O01002 (PLATE - T9 BY HAND)
(HAAS VF-2SS)
(T9 D=4. CR=0. - 4IN FACE MILL)
G20
G00 G17 G40 G49 G80 G90 G94 G98
(OP10 - TOP)
G00 G53 Z0.
(PUT T2 AWAY, LOAD T9 BY HAND)
(T9 IN THE SPINDLE - 4IN FACE MILL)
(FACE)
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
            "(T3 D=0.25 CR=0. - 1/4-20 TAP)",
            "G20",
            "G00 G17 G40 G49 G80 G90 G94 G98",
            "(OP10 - TOP)",
            "G00 G53 Z0.",
            "T3 M06",
            "(1/4-20 TAP)",
            "(TAP)",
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
    };
    assert_eq!(post_programs(&job), Err(PostError::ProgramNumber(100_000)));
}

#[test]
fn two_tools_with_one_number_in_a_program_are_refused() {
    // Told apart by T number, two tools sharing one would get no M06 between them.
    let mut t = tools();
    t.push(tool("em2", 1, ToolKind::BallEndMill, 0.25 * IN, "1/4 BALL"));
    let face = |op: &str, id: &str| path(op, id, 1000.0, vec![rapid(p(0.0, 0.0, 1.0)), line(p(1.0, 0.0, 1.0), 10.0)]);
    let r = run_setup(&vf2(), &setup(54), &t, &[face("A", "em"), face("B", "em2")], PostOptions::default(), None);
    let msg = r.err().map(|e| e.to_string()).unwrap_or_default();
    assert!(msg.contains("T1") && msg.contains("`em`") && msg.contains("`em2`"), "{msg}");
}

#[test]
fn an_extended_work_offset_posts_g154_p() {
    let text =
        run_with(&vf2(), 1540 + 42, &[path("Face", "em", 5000.0, vec![rapid(p(0.0, 0.0, 1.0))])], PostOptions::default(), None).unwrap_or_default();
    assert_block(&text, &["G00 G90 G154 P42 X0. Y0. S5000 M03"]);
    assert!(matches!(run_with(&vf2(), 1540 + 100, &[], PostOptions::default(), None), Err(PostError::WorkOffset(_))));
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
    assert_block(&on, &["(OP10 - TOP)", "G00 G53 Z0.", "T1 M06"]);
    assert_block(&on, &["M09", "G00 G53 Z0.", "M01", "T2 M06"]);
    assert_block(&on, &["M01", "T3 M06"]);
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
        r#"{"sequence_numbers":1000,"smoothing":{"rough":1,"finish":3,"tolerance":0.0127},"max_arc_sweep":6.283185307179586,"chord_tolerance":1.0}"#,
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
    assert_block(&text, &["N10G20", "N15G00G17G40G49G80G90G94G98", "(OP10 - TOP)", "N20G00G53Z0.", "N25T1M06"]);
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
        Move { kind: MoveKind::Rapid, to: p(0.0, 0.0, 1.0), axis: tilt, feed: 0.0 },
        Move { kind: MoveKind::Linear, to: p(0.5, 0.0, 1.0), axis: tilt, feed: 10.0 * IN },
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
    assert_block(&text, &["(OP10 - TOP)", "T1 M06"]);
    assert_block(&text, &["M09", "T2 M06"]);
    // The end still sends Z home: M06 is not there to do it.
    assert_block(&text, &["M05", "G00 G53 Z0.", "M30"]);
    let slow = run_with(&vf2(), 54, &paths, PostOptions::default(), None).unwrap_or_default();
    assert_block(&slow, &["M09", "G00 G53 Z0.", "T2 M06"]);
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
            Move { kind: MoveKind::Rapid, to: p(0.0, 0.0, 1.0), axis: tilt, feed: 0.0 },
            Move { kind: MoveKind::Linear, to: p(0.5, 0.0, 1.0), axis: tilt, feed: 10.0 * IN },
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
    assert_block(&text, &["G00 G90 G54 B-90. C0."]);
    assert_block(&text, &["G00 G90 G54 B-90. C-180."]);
    assert!(text.contains("G234 H1"), "{text}");

    let lines: Vec<&str> = text.lines().collect();
    for (i, l) in lines.iter().enumerate().filter(|(_, l)| l.ends_with("M06")) {
        // No G53 Z0. just before M06 (M06 takes Z up itself).
        assert_ne!(lines.get(i.wrapping_sub(1)).copied(), Some("G00 G53 Z0."), "{text}");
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
    })
    .unwrap_or_else(|e| panic!("{e}"));
    let hand = programs.iter().find(|p| p.hand_loaded_tool == Some(9)).map(|p| p.text.as_str()).unwrap_or_default();
    assert_block(hand, &["G00 G53 Z0.", "(PUT T1 AWAY, LOAD T9 BY HAND)"]);
}

mod mazak;
