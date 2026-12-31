//! Setup sheet tests. Every expected value is worked out by hand from the moves (lengths of
//! lines, arcs and helices, feed times as length / feed), never taken from another program.

use std::collections::BTreeMap;
use std::f64::consts::PI;

use solidcraft_cam_model::{
    Compensation, Coolant, DrillCycle, Engrave, EngraveContent, Finding, FindingKind, Machine, ManualAction, ManualNc, Move, MoveKind, Operation,
    OperationKind, Passes, SawCut, Setup, SetupFinding, Stock, Strategy, Tool, ToolKind, Toolpath, Wcs, WorkOffset,
};
use solidcraft_cam_sheet::{
    BoxWcs, DisplayUnits, FixtureGeometry, Flat, JobContext, PartGeometry, Program, Round, SHEET_FORMAT, SHEET_VERSION, SetupExtras, SheetInput,
    build, file_name, from_json, motion, op_number_in, setup_finding, take_job_args, to_json,
};

const UP: [f64; 3] = [0.0, 0.0, 1.0];

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-9 * (1.0 + b.abs())
}

fn mv(kind: MoveKind, to: [f64; 3], feed: f64) -> Move {
    Move { role: solidcraft_cam_model::MoveRole::Auto, kind, to, axis: UP, feed }
}

fn path(op: &str, tool: &str, moves: Vec<Move>) -> Toolpath {
    Toolpath {
        operation: op.into(),
        tool: tool.into(),
        spindle_rpm: 8000.0,
        coolant: Coolant::Flood,
        work_plane: None,
        moves,
        findings: vec![],
        control_profile: None,
    }
}

fn passes() -> Passes {
    Passes {
        top: 0.0,
        bottom: -5.0,
        stepdown: 1.0,
        stepover: 2.0,
        radial_stock_to_leave: 0.0,
        axial_stock_to_leave: 0.0,
        clearance_height: 25.0,
        retract_height: 5.0,
        ramp_angle: None,
        lead_radius: 1.0,
        helix_diameter: None,
        feed_height: None,
        height_refs: None,
        leads: None,
        overlap: 0.0,
    }
}

fn op(id: &str, name: &str, tool: &str, strategy: Strategy) -> Operation {
    Operation {
        fixture_avoid: None,
        fixtures_ignored: Vec::new(),
        model: None,
        id: id.into(),
        name: name.into(),
        tool: tool.into(),
        preset: None,
        spindle_rpm: 8000.0,
        cutting_feed: 600.0,
        plunge_feed: 200.0,
        coolant: Coolant::Flood,
        compensation: Compensation::Computer,
        kind: OperationKind::ThreeAxis(strategy),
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

fn tool(id: &str, number: u32, diameter: f64) -> Tool {
    Tool {
        id: id.into(),
        number,
        length_offset: number,
        diameter_offset: number,
        kind: ToolKind::FlatEndMill,
        description: format!("{diameter} mm flat"),
        vendor: None,
        product_id: None,
        diameter,
        corner_radius: 0.0,
        tip_angle: None,
        flute_length: 20.0,
        shoulder_length: 25.0,
        body_length: 30.0,
        overall_length: 60.0,
        shaft_diameter: diameter,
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
        manual_tool_change: false,
        holder: None,
        presets: Vec::new(),
        extra: BTreeMap::new(),
        source: None,
    }
}

/// A 10 mm square at Z = -2 and feed 600 mm/min: 40 mm cut in 4 s; the rapid down from Z 25
/// to Z 5 is 20 mm; the plunge to -2 is 7 mm more cut at the same feed.
#[test]
fn lines_add_up_exactly() {
    let p = path(
        "o1",
        "t1",
        vec![
            mv(MoveKind::Rapid, [0.0, 0.0, 25.0], 0.0),
            mv(MoveKind::Rapid, [0.0, 0.0, 5.0], 0.0),
            mv(MoveKind::Linear, [0.0, 0.0, -2.0], 600.0),
            mv(MoveKind::Linear, [10.0, 0.0, -2.0], 600.0),
            mv(MoveKind::Linear, [10.0, 10.0, -2.0], 600.0),
            mv(MoveKind::Linear, [0.0, 10.0, -2.0], 600.0),
            mv(MoveKind::Linear, [0.0, 0.0, -2.0], 600.0),
            mv(MoveKind::Section { name: "done".into(), finishing: true }, [99.0, 99.0, -99.0], 0.0),
        ],
    );
    let m = motion::of_toolpath(&p);
    assert!(close(m.cutting_distance, 47.0));
    assert!(close(m.rapid_distance, 20.0));
    assert!(close(m.feed_time, 47.0 / 600.0 * 60.0));
    assert_eq!(m.z_range, Some((-2.0, 25.0)), "a section marker is not a move");
    // 20 mm at 10,000 mm/min is 0.12 s.
    assert!(m.rapid_time(Some(10_000.0)).is_some_and(|t| close(t, 0.12)));
    assert_eq!(m.rapid_time(None), None);
    assert_eq!(m.rapid_time(Some(0.0)), None);
}

/// A full circle (start equals end) of radius 5 is 10 pi long.
#[test]
fn full_circle_is_two_pi_r() {
    let p = path(
        "o",
        "t",
        vec![mv(MoveKind::Rapid, [5.0, 0.0, 0.0], 0.0), mv(MoveKind::Arc { center: [0.0; 3], normal: UP, ccw: true }, [5.0, 0.0, 0.0], 300.0)],
    );
    let m = motion::of_toolpath(&p);
    assert!(close(m.cutting_distance, 10.0 * PI));
    assert!(close(m.feed_time, 10.0 * PI / 300.0 * 60.0));
    assert_eq!(m.z_range, Some((0.0, 0.0)));
}

/// A quarter turn clockwise in XY: from +X to -Y about the origin, 2.5 pi; counter-clockwise the
/// same two points are three quarters, 7.5 pi.
#[test]
fn arc_direction_sets_the_sweep() {
    let quarter = |ccw| {
        let p = path(
            "o",
            "t",
            vec![mv(MoveKind::Rapid, [5.0, 0.0, 0.0], 0.0), mv(MoveKind::Arc { center: [0.0; 3], normal: UP, ccw }, [0.0, -5.0, 0.0], 300.0)],
        );
        motion::of_toolpath(&p).cutting_distance
    };
    assert!(close(quarter(false), 2.5 * PI));
    assert!(close(quarter(true), 7.5 * PI));
}

/// A half circle in the XZ plane from +X to -X: about +Y counter-clockwise it turns +X towards
/// -Z, so the tip dips to Z = -5 between two ends at Z = 0; the other way it rises to +5.
#[test]
fn arc_in_a_vertical_plane_reaches_its_lowest_point() {
    let half = |ccw| {
        let p = path(
            "o",
            "t",
            vec![
                mv(MoveKind::Rapid, [5.0, 0.0, 0.0], 0.0),
                mv(MoveKind::Arc { center: [0.0; 3], normal: [0.0, 1.0, 0.0], ccw }, [-5.0, 0.0, 0.0], 300.0),
            ],
        );
        motion::of_toolpath(&p)
    };
    let down = half(true);
    let (lo, hi) = down.z_range.unwrap_or((f64::NAN, f64::NAN));
    assert!(close(lo, -5.0) && close(hi, 0.0), "{lo} {hi}");
    assert!(close(down.cutting_distance, 5.0 * PI));
    let (lo, hi) = half(false).z_range.unwrap_or((f64::NAN, f64::NAN));
    assert!(close(lo, 0.0) && close(hi, 5.0), "{lo} {hi}");
}

/// How far the tool goes in X and Y counts what an arc reaches past its ends: a half circle from
/// (5, 0) to (-5, 0) goes 10 in X and 5 in Y.
#[test]
fn an_arc_counts_in_x_and_y_past_its_ends() {
    let arc = MoveKind::Arc { center: [0.0; 3], normal: [0.0, 0.0, 1.0], ccw: true };
    let p = path("o", "t", vec![mv(MoveKind::Rapid, [5.0, 0.0, 0.0], 0.0), mv(arc, [-5.0, 0.0, 0.0], 300.0)]);
    let [x, y] = motion::of_toolpath(&p).xy_range.map(|r| r.unwrap_or((f64::NAN, f64::NAN)));
    assert!(close(x.0, -5.0) && close(x.1, 5.0), "{x:?}");
    assert!(close(y.0, 0.0) && close(y.1, 5.0), "{y:?}");
}

/// One helical turn of radius 5 dropping 2 mm: length hypot(10 pi, 2), Z from 0 to -2.
#[test]
fn helix_counts_its_rise() {
    let p = path(
        "o",
        "t",
        vec![mv(MoveKind::Rapid, [5.0, 0.0, 0.0], 0.0), mv(MoveKind::Arc { center: [0.0; 3], normal: UP, ccw: true }, [5.0, 0.0, -2.0], 300.0)],
    );
    let m = motion::of_toolpath(&p);
    assert!(close(m.cutting_distance, (10.0 * PI).hypot(2.0)));
    let (lo, hi) = m.z_range.unwrap_or((f64::NAN, f64::NAN));
    assert!(close(lo, -2.0) && close(hi, 0.0));
}

/// A tilted helix (axis along X, one turn of radius 5 rising 2 along X) still finds its lowest
/// and highest Z: the circle's own extremes, -5 and +5.
#[test]
fn tilted_helix_extremes() {
    let p = path(
        "o",
        "t",
        vec![
            mv(MoveKind::Rapid, [0.0, 0.0, 5.0], 0.0),
            mv(MoveKind::Arc { center: [0.0; 3], normal: [1.0, 0.0, 0.0], ccw: true }, [2.0, 0.0, 5.0], 300.0),
        ],
    );
    let (lo, hi) = motion::of_toolpath(&p).z_range.unwrap_or((f64::NAN, f64::NAN));
    assert!(close(lo, -5.0) && close(hi, 5.0), "{lo} {hi}");
}

/// A peck cycle at a hole whose top is at Z 50, R plane at absolute Z 52.5, 10 deep with 4 mm
/// pecks (three pecks), from the clearance plane at Z 60. Rapid down to R: 7.5. Feed from R to
/// the bottom: 12.5. Between pecks out to R and back: 2 (4 + 2.5) + 2 (8 + 2.5) = 34. Out of the
/// hole to R: 12.5.
#[test]
fn peck_cycle_returns_to_the_r_plane() {
    let p = path(
        "o",
        "t",
        vec![
            mv(MoveKind::Rapid, [0.0, 0.0, 60.0], 0.0),
            mv(MoveKind::Cycle { cycle: DrillCycle::Peck { peck: 4.0 }, depth: 10.0, retract: 52.5 }, [0.0, 0.0, 50.0], 120.0),
        ],
    );
    let m = motion::of_toolpath(&p);
    assert!(close(m.cutting_distance, 12.5));
    assert!(close(m.feed_time, 12.5 / 120.0 * 60.0));
    assert!(close(m.rapid_distance, 7.5 + 34.0 + 12.5), "{}", m.rapid_distance);
    assert_eq!(m.z_range, Some((40.0, 60.0)));
}

/// A hole whose top is below the WCS zero (top Z -5, R at Z -2.5, 6 deep): a drill with a 0.5 s
/// dwell feeds 8.5 in and rapids 8.5 out; a tap feeds both ways. The next move starts from R.
#[test]
fn cycles_below_zero_and_the_move_after() {
    let one = |cycle| {
        motion::of_toolpath(&path(
            "o",
            "t",
            vec![mv(MoveKind::Cycle { cycle, depth: 6.0, retract: -2.5 }, [0.0, 0.0, -5.0], 60.0), mv(MoveKind::Rapid, [10.0, 0.0, -2.5], 0.0)],
        ))
    };
    let drill = one(DrillCycle::Drill { dwell_s: 0.5 });
    assert!(close(drill.cutting_distance, 8.5) && close(drill.feed_time, 8.5 + 0.5));
    assert!(close(drill.rapid_distance, 8.5 + 10.0), "{}", drill.rapid_distance);
    assert_eq!(drill.z_range, Some((-11.0, -2.5)));
    let tap = one(DrillCycle::Tap { rigid: true });
    assert!(close(tap.cutting_distance, 17.0) && close(tap.rapid_distance, 10.0));
}

/// Engraved text is counted from its strokes: from Z 10 rapid over the stroke (1, 0) at R 2
/// (sqrt(1 + 64)), feed down 2.5 at 100, along 6 at 400, rapid up 2.5; an arc in the strokes,
/// which the contract leaves out, is skipped; the next move starts where the strokes ended.
#[test]
fn engraved_text_counts_its_strokes() {
    let strokes = vec![
        mv(MoveKind::Rapid, [1.0, 0.0, 2.0], 0.0),
        mv(MoveKind::Linear, [1.0, 0.0, -0.5], 100.0),
        mv(MoveKind::Linear, [1.0, 6.0, -0.5], 400.0),
        mv(MoveKind::Arc { center: [0.0, 0.0, 0.0], normal: UP, ccw: true }, [9.0, 9.0, -9.0], 400.0),
        mv(MoveKind::Rapid, [1.0, 6.0, 2.0], 0.0),
    ];
    let text = MoveKind::TextEngrave {
        content: EngraveContent::Text { text: "I".into() },
        height: 6.0,
        angle: 0.0,
        depth: 0.5,
        retract: 2.0,
        plunge_feed: 100.0,
        sharp_corners: true,
        strokes,
    };
    let p =
        path("o", "t", vec![mv(MoveKind::Rapid, [0.0, 0.0, 10.0], 0.0), mv(text, [0.0, 0.0, 0.0], 400.0), mv(MoveKind::Rapid, [5.0, 6.0, 2.0], 0.0)]);
    let m = motion::of_toolpath(&p);
    assert!(close(m.cutting_distance, 8.5), "{}", m.cutting_distance);
    assert!(close(m.feed_time, 2.5 / 100.0 * 60.0 + 6.0 / 400.0 * 60.0), "{}", m.feed_time);
    assert!(close(m.rapid_distance, 65f64.sqrt() + 2.5 + 4.0), "{}", m.rapid_distance);
    assert_eq!(m.z_range, Some((-0.5, 10.0)));
}

/// A 3+2 toolpath's heights are reported in the setup's WCS: the plane at Z 10 whose own Z
/// points along -Y has its Y along +Z, so the plane point (0, 3, -4) is at WCS Z 13.
#[test]
fn work_plane_heights_are_in_the_wcs() {
    let mut p = path("o", "t", vec![mv(MoveKind::Rapid, [0.0, 3.0, -4.0], 0.0)]);
    p.work_plane = Some(([0.0, 0.0, 10.0], [1.0, 0.0, 0.0], [0.0, -1.0, 0.0]));
    assert_eq!(motion::of_toolpath(&p).z_range, Some((13.0, 13.0)));
}

/// Hostile numbers never panic and never reach the sheet as NaN.
#[test]
fn hostile_moves_never_panic() {
    let bad = [f64::NAN, f64::INFINITY, -f64::INFINITY, 0.0, -1.0, 1e308];
    let mut moves = Vec::new();
    for &x in &bad {
        moves.push(mv(MoveKind::Linear, [x, 0.0, x], x));
        moves.push(mv(MoveKind::Arc { center: [x, x, 0.0], normal: [x, 0.0, x], ccw: true }, [1.0, x, 0.0], x));
        moves.push(mv(MoveKind::Cycle { cycle: DrillCycle::Peck { peck: x }, depth: x, retract: x }, [0.0, 0.0, 1.0], x));
        moves.push(Move {
            role: solidcraft_cam_model::MoveRole::Auto,
            kind: MoveKind::Cycle { cycle: DrillCycle::ChipBreak { peck: x }, depth: 5.0, retract: 1.0 },
            to: [0.0; 3],
            axis: [x, x, x],
            feed: 10.0,
        });
    }
    let m = motion::of_toolpath(&path("o", "t", moves));
    assert!(!m.cutting_distance.is_nan() && !m.feed_time.is_nan() && !m.rapid_distance.is_nan());
    if let Some((lo, hi)) = m.z_range {
        assert!(lo.is_finite() && hi.is_finite());
    }
}

fn setup(name: &str, ops: Vec<Operation>) -> Setup {
    Setup {
        fixture_avoid: None,
        id: "s1".into(),
        name: name.into(),
        op_number: None,
        machine: Some("umc".into()),
        wcs: Wcs { origin: [0.0; 3], x_axis: [1.0, 0.0, 0.0], z_axis: UP, offset: WorkOffset::G54 },
        stock: Stock::Box { min: [-1.0, -1.0, -10.0], max: [101.0, 51.0, 1.0], tenon: None },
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
        operations: ops,
        material: None,
        material_text: None,
    }
}

fn machine() -> Machine {
    Machine {
        id: "umc".into(),
        name: "Haas UMC-750".into(),
        post: "haas-ngc".into(),
        head_axes: Vec::new(),
        table_axes: Vec::new(),
        max_spindle_rpm: 8100.0,
        max_feed: 12_700.0,
        rapid_feed: 6000.0,
        tool_change_position: None,
        tcpc: true,
        dynamic_work_offset: true,
        models: Vec::new(),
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

/// A setup with a face (T1), a pocket (T2), a contour (T2 again) and an op not generated yet.
fn sample() -> (Vec<Setup>, Vec<Tool>, Vec<Toolpath>, Vec<Machine>) {
    let ops = vec![
        op(
            "face",
            "Face top",
            "t1",
            Strategy::Face { passes: passes(), ends: None, finish_depth: 0.0, direction: Default::default(), outline: Vec::new(), boundary: None },
        ),
        op("pocket", "Pocket", "t2", Strategy::Pocket2d { faces: vec!["f1".into()], passes: passes(), rest: false }),
        op(
            "contour",
            "Profile",
            "t2",
            Strategy::Contour2d {
                edges: vec!["e1".into()],
                passes: passes(),
                side: solidcraft_cam_model::Side::Outside,
                stepovers: 1,
                finish_passes: 0,
                finish_stepover: 0.0,
                tabs: None,
                entry: None,
                open_chain: false,
                sides: vec![],
                spring_pass: false,
                full_passes: false,
                silhouette: None,
            },
        ),
        op(
            "drill",
            "Drill holes",
            "t9",
            Strategy::Drill {
                holes: vec!["h1".into()],
                cycle: DrillCycle::Peck { peck: 2.0 },
                chamfer: None,
                tip_through: false,
                break_through: 0.0,
                through_only: false,
                to_stock_bottom: false,
                bottom_face: None,
                feed_height: None,
                top: None,
            },
        ),
    ];
    let line = |z: f64| {
        vec![mv(MoveKind::Rapid, [0.0, 0.0, 10.0], 0.0), mv(MoveKind::Linear, [0.0, 0.0, z], 600.0), mv(MoveKind::Linear, [60.0, 0.0, z], 600.0)]
    };
    let paths = vec![path("face", "t1", line(0.0)), path("pocket", "t2", line(-6.0)), path("contour", "t2", line(-9.0))];
    (vec![setup("OP50 first side", ops)], vec![tool("t1", 1, 50.0), tool("t2", 2, 10.0)], paths, vec![machine()])
}

#[test]
fn a_setup_sheet_from_a_document() {
    let (mut setups, mut tools, paths, machines) = sample();
    setups[0].operations[2].compensation = Compensation::Wear;
    setups[0].operations[1].note = "Check the bore here ".into();
    tools[1].manual_tool_change = true;
    let job = JobContext {
        work_order: Some("26-1177".into()),
        part_number: Some("ACME-1234".into()),
        revision: Some("B".into()),
        op_number: None,
        sheet_folder: None,
        ..JobContext::default()
    };
    let program =
        Program { number: Some(1001), file: Some("O1001.nc".into()), post: Some("haas-ngc".into()), comment: Some("ACME-1234 OP50".into()), try_mark: None };
    let extras = BTreeMap::from([(
        "s1".to_string(),
        SetupExtras { picture: Some("OP50.png".into()), plan_picture: Some("OP50 plan.png".into()), ..SetupExtras::default() },
    )]);
    let tool_pictures = BTreeMap::from([("t2".to_string(), "T2.png".to_string())]);
    let order = ["s0".to_string(), "s1".to_string()];
    let sheet = build(&SheetInput {
        generator: "SolidCraft test",
        display_units: DisplayUnits::Inches,
        dual_units: false,
        job: &job,
        design: Some("part.sc"),
        program: Some(&program),
        setups: &setups,
        tools: &tools,
        toolpaths: &paths,
        machines: &machines,
        created: Some("2026-12-05T16:00:00Z"),
        setup_order: &order,
        extras: &extras,
        tool_pictures: &tool_pictures,
    });

    assert_eq!(sheet.format, SHEET_FORMAT);
    assert_eq!(sheet.version, SHEET_VERSION);
    let s = &sheet.setups[0];
    assert_eq!(s.op_number, Some(50), "read from the setup's name");
    assert_eq!(s.machine.as_deref(), Some("Haas UMC-750"));
    assert_eq!(s.work_offset_code.as_deref(), Some("G54"));
    assert_eq!(s.stock_size, Some([102.0, 52.0, 11.0]));
    assert_eq!(s.picture.as_deref(), Some("OP50.png"));
    assert_eq!(s.plan_picture.as_deref(), Some("OP50 plan.png"));
    assert_eq!((s.index, s.first), (1, false), "second in the design's order");
    assert_eq!(s.stock_box, Some(BoxWcs { min: [-1.0, -1.0, -10.0], max: [101.0, 51.0, 1.0] }));
    assert_eq!(sheet.created.as_deref(), Some("2026-12-05T16:00:00Z"));
    assert_eq!(s.tools[1].picture.as_deref(), Some("T2.png"));
    assert_eq!(s.tools[0].picture, None);
    assert_eq!((s.min_z, s.max_z), (Some(-9.0), Some(10.0)));
    // Cuts: face 10 + 60, pocket 16 + 60, contour 19 + 60 = 225 mm at 600 mm/min = 22.5 s.
    assert!(close(s.cutting_distance, 225.0) && close(s.feed_time, 22.5));
    // Each toolpath's first move only places the tool, so no rapid is counted: 0 s.
    assert_eq!(s.rapid_time, Some(0.0));
    assert_eq!(s.cycle_time, Some(22.5));
    // Worked out from the toolpaths alone, so the sheet says what that leaves out.
    assert!(s.program_time.is_none());
    assert!(s.cycle_time_leaves_out.iter().any(|w| w == "speeding up and slowing down"));
    assert!(s.cycle_time_leaves_out.iter().any(|w| w.contains("tool changes")));
    assert_eq!(s.tool_changes, 1, "T1 then T2, the contour stays on T2");
    let numbers: Vec<u32> = s.tools.iter().map(|t| t.number).collect();
    assert_eq!(numbers, [1, 2]);
    assert_eq!(s.tools[1].operations, ["Pocket", "Profile"]);
    assert_eq!(s.tools[1].min_z, Some(-9.0));
    assert_eq!(s.tools[1].stick_out, Some(30.0));
    assert!(s.tools[1].manual_tool_change && !s.tools[0].manual_tool_change);
    assert_eq!(s.operations[2].compensation, Compensation::Wear);
    assert_eq!(s.operations[1].compensation, Compensation::Computer);
    assert_eq!(s.operations.len(), 4);
    assert_eq!(s.operations[1].note, "Check the bore here");
    assert_eq!(s.operations[3].strategy, "Drill (peck)");
    assert!(!s.operations[3].generated && s.operations[3].tool_number.is_none());
    assert_eq!(sheet.warnings.len(), 2, "{:?}", sheet.warnings);

    let text = to_json(&sheet).unwrap_or_default();
    assert_eq!(from_json(&text), Ok(sheet.clone()));
    assert!(text.contains("\"display_units\": \"in\""));
    assert_eq!(text.matches("\"note\"").count(), 1, "only where one was typed");
    assert_eq!(file_name(&sheet), "OP50 ACME-1234 26-1177.sheet.json");
}

#[test]
fn an_engraving_is_named_on_the_sheet() {
    let (mut setups, tools, paths, _) = sample();
    setups[0].operations.push(op(
        "engrave",
        "Part number",
        "t9",
        Strategy::Engrave(Engrave {
            content: EngraveContent::SerialNumber { digits: 4 },
            start: [5.0, 5.0],
            top: 0.0,
            face: None,
            height: 3.175,
            depth: 0.127,
            angle: 0.0,
            clearance: 2.54,
            sharp_corners: true,
        }),
    ));
    let job = JobContext::default();
    let sheet = build(&SheetInput {
        generator: "t",
        display_units: DisplayUnits::Millimetres,
        dual_units: false,
        job: &job,
        design: None,
        program: None,
        setups: &setups,
        tools: &tools,
        toolpaths: &paths,
        machines: &[],
        created: None,
        setup_order: &[],
        extras: &BTreeMap::new(),
        tool_pictures: &BTreeMap::new(),
    });
    assert_eq!(sheet.setups[0].operations.last().map(|o| o.strategy.as_str()), Some("Engrave"));
}

/// A Manual NC entry has no tool: the sheet doesn't warn that its tool is missing, and the tool
/// that cuts on both sides of it is not changed.
#[test]
fn a_manual_nc_entry_is_no_missing_tool_and_no_tool_change() {
    let (mut setups, tools, mut paths, _) = sample();
    let sheet = |setups: &[Setup], paths: &[Toolpath]| {
        build(&SheetInput {
            generator: "t",
            display_units: DisplayUnits::Millimetres,
            dual_units: false,
            job: &JobContext::default(),
            design: None,
            program: None,
            setups,
            tools: &tools,
            toolpaths: paths,
            machines: &[],
            created: None,
            setup_order: &[],
            extras: &BTreeMap::new(),
            tool_pictures: &BTreeMap::new(),
        })
    };
    let before = sheet(&setups, &paths);
    let stop = ManualNc { action: ManualAction::Stop { text: "flip part".into() } };
    setups[0].operations.insert(2, op("stop", "Flip", "", Strategy::ManualNc(stop)));
    paths.push(path("stop", "", Vec::new()));
    let with = sheet(&setups, &paths);
    assert_eq!(with.warnings, before.warnings);
    assert_eq!((with.setups[0].tool_changes, before.setups[0].tool_changes), (1, 1));
    assert_eq!(with.setups[0].tools, before.setups[0].tools);
    assert_eq!(with.setups[0].operations[2].tool_number, None);
}

#[test]
fn suppressed_operations_and_unknown_machines() {
    let (mut setups, tools, paths, _) = sample();
    setups[0].operations[1].suppressed = true;
    setups[0].op_number = Some(60);
    setups[0].wcs.offset = WorkOffset::Extended { p: 1 };
    let job = JobContext::default();
    let sheet = build(&SheetInput {
        generator: "t",
        display_units: DisplayUnits::Millimetres,
        dual_units: false,
        job: &job,
        design: None,
        program: None,
        setups: &setups,
        tools: &tools,
        toolpaths: &paths,
        machines: &[],
        created: None,
        setup_order: &[],
        extras: &BTreeMap::new(),
        tool_pictures: &BTreeMap::new(),
    });
    let s = &sheet.setups[0];
    assert_eq!(s.op_number, Some(60), "the setup's own number wins over its name");
    assert_eq!(s.work_offset_code.as_deref(), Some("G154 P1"));
    assert_eq!(s.operations.len(), 3);
    assert_eq!(s.rapid_time, None);
    assert_eq!(s.cycle_time, None);
    assert!(sheet.warnings.iter().any(|w| w.contains("not in the document")));
    assert_eq!(file_name(&sheet), "OP60.sheet.json");
}

/// A setup's stored findings reach the sheet in shop words, in the sheet's units, and a sheet
/// with none writes no `findings` key for the setup.
#[test]
fn setup_findings_reach_the_sheet() {
    let (mut setups, tools, paths, machines) = sample();
    let job = JobContext::default();
    let extras = BTreeMap::new();
    let pictures = BTreeMap::new();
    let sheet_of = |setups: &[Setup]| {
        build(&SheetInput {
            generator: "t",
            display_units: DisplayUnits::Inches,
            dual_units: false,
            job: &job,
            design: None,
            program: None,
            setups,
            tools: &tools,
            toolpaths: &paths,
            machines: &machines,
            created: None,
            setup_order: &[],
            extras: &extras,
            tool_pictures: &pictures,
        })
    };
    let plain = sheet_of(&setups);
    assert!(plain.setups[0].findings.is_empty());
    let json = to_json(&plain).unwrap();
    assert!(!json.contains("fixture_missing"), "{json}");
    setups[0].findings = vec![SetupFinding::FixtureMissing { fixture: "kurt-6".into() }, SetupFinding::Other];
    let sheet = sheet_of(&setups);
    let f = &sheet.setups[0].findings;
    assert_eq!(f.len(), 2);
    assert_eq!(f[0].kind, "fixture_missing");
    assert_eq!(f[0].at, None);
    assert!(f[0].text.contains("kurt-6") && f[0].text.contains("not in the fixture library"), "{}", f[0].text);
    assert_eq!(f[1].kind, "other", "an unknown kind is shown, never dropped");
    assert_eq!(from_json(&to_json(&sheet).unwrap()).unwrap(), sheet);
    let grip = setup_finding(&SetupFinding::GripTooShallow { fixture: "v".into(), grip: 2.54, min: 5.08 }, DisplayUnits::Inches);
    assert!(grip.text.contains("0.1000\"") && grip.text.contains("0.2000\""), "{}", grip.text);
    // Under what holds anything at all, that is the number to reach.
    let grip = setup_finding(&SetupFinding::GripTooShallow { fixture: "v".into(), grip: 0.762, min: 3.0 }, DisplayUnits::Inches);
    assert!(grip.text.contains("0.0300\"") && grip.text.contains("0.0394\" at the very least"), "{}", grip.text);
    // A zero that followed another setup's, in the design's units (George, 2026-12-21).
    let followed = setup_finding(&SetupFinding::ZeroFollowed { from: "OP 50".into(), by: 0.254 }, DisplayUnits::Inches);
    assert_eq!(followed.kind, "zero_followed");
    assert!(followed.text.contains("Zero followed OP 50's") && followed.text.contains("0.0100\""), "{}", followed.text);
}

/// A cylinder's box is worked out (its coordinates are WCS); a body stock takes the caller's box;
/// with no order given the first setup is first.
#[test]
fn stock_boxes_for_every_kind() {
    let (mut setups, tools, paths, machines) = sample();
    setups[0].stock = Stock::Cylinder { center: [10.0, 20.0, 0.0], radius: 15.0, z_min: -40.0, z_max: 2.0 };
    let none = BTreeMap::new();
    let input = |setups: &[Setup], extras: &BTreeMap<String, SetupExtras>| {
        build(&SheetInput {
            generator: "t",
            display_units: DisplayUnits::Millimetres,
            dual_units: false,
            job: &JobContext::default(),
            design: None,
            program: None,
            setups,
            tools: &tools,
            toolpaths: &paths,
            machines: &machines,
            created: None,
            setup_order: &[],
            extras,
            tool_pictures: &BTreeMap::new(),
        })
    };
    let s = input(&setups, &none).setups.remove(0);
    assert_eq!(s.stock_box, Some(BoxWcs { min: [-5.0, 5.0, -40.0], max: [25.0, 35.0, 2.0] }));
    assert_eq!(s.stock_size, Some([30.0, 30.0, 42.0]));
    assert!(s.first && s.index == 0);

    setups[0].stock = Stock::Body { body: "casting".into(), also: Vec::new(), tenon: None };
    assert_eq!(input(&setups, &none).setups[0].stock_box, None);
    let given = BoxWcs { min: [0.0; 3], max: [80.0, 40.0, 25.0] };
    let extras = BTreeMap::from([("s1".to_string(), SetupExtras { stock_box: Some(given), ..SetupExtras::default() })]);
    let s = input(&setups, &extras).setups.remove(0);
    assert_eq!((s.stock_box, s.stock_size), (Some(given), Some([80.0, 40.0, 25.0])));
}

/// The caller's geometry with a NaN anywhere, and pictures that are not plain file names, are
/// left out with a warning; the sheet still reads back.
#[test]
fn caller_extras_are_checked() {
    let (setups, tools, paths, machines) = sample();
    let nan = f64::NAN;
    let good = BoxWcs { min: [0.0; 3], max: [1.0; 3] };
    let bad = BoxWcs { min: [nan, 0.0, 0.0], max: [1.0; 3] };
    let extras = BTreeMap::from([(
        "s1".to_string(),
        SetupExtras {
            picture: Some("../../evil.png".into()),
            plan_picture: Some("plan.png".into()),
            stock_box: Some(bad),
            part: Some(PartGeometry {
                bounds: Some(bad),
                flats: vec![Flat { point: [0.0; 3], normal: [0.0, 0.0, 1.0] }, Flat { point: [nan; 3], normal: [0.0, 0.0, 1.0] }],
                rounds: vec![Round { center: [0.0; 3], axis: [0.0, 0.0, 1.0], diameter: nan, internal: true }],
            }),
            fixtures: vec![
                FixtureGeometry { name: "vise".into(), bounds: good, top_faces: vec![1.0, f64::INFINITY] },
                FixtureGeometry { name: "riser".into(), bounds: bad, top_faces: vec![] },
            ],
            ..SetupExtras::default()
        },
    )]);
    let tool_pictures = BTreeMap::from([("t1".to_string(), r"C:\x.png".to_string()), ("t2".to_string(), "T2.png".to_string())]);
    let mut stock_body = setups.clone();
    stock_body[0].stock = Stock::Body { body: "casting".into(), also: Vec::new(), tenon: None };
    let sheet = build(&SheetInput {
        generator: "t",
        display_units: DisplayUnits::Millimetres,
        dual_units: false,
        job: &JobContext::default(),
        design: None,
        program: None,
        setups: &stock_body,
        tools: &tools,
        toolpaths: &paths,
        machines: &machines,
        created: None,
        setup_order: &[],
        extras: &extras,
        tool_pictures: &tool_pictures,
    });
    let s = &sheet.setups[0];
    assert_eq!(s.picture, None);
    assert_eq!(s.plan_picture.as_deref(), Some("plan.png"));
    assert_eq!(s.stock_box, None);
    let part = s.part.clone().unwrap_or_default();
    assert_eq!((part.bounds, part.flats.len(), part.rounds.len()), (None, 1, 0));
    assert_eq!(s.fixtures.len(), 1);
    assert_eq!(s.fixtures[0].top_faces, [1.0]);
    assert_eq!(s.tools[0].picture, None);
    assert_eq!(s.tools[1].picture.as_deref(), Some("T2.png"));
    assert!(sheet.warnings.len() >= 8, "{:?}", sheet.warnings);
    let text = to_json(&sheet).unwrap_or_default();
    assert_eq!(from_json(&text), Ok(sheet.clone()));
}

/// A tool with NaN sizes reaches the sheet as "unknown", and the JSON still reads back.
#[test]
fn non_finite_tool_sizes_are_left_out() {
    let (setups, mut tools, paths, machines) = sample();
    tools[0].diameter = f64::NAN;
    tools[0].tip_angle = Some(f64::INFINITY);
    let job = JobContext::default();
    let sheet = build(&SheetInput {
        generator: "t",
        display_units: DisplayUnits::Millimetres,
        dual_units: false,
        job: &job,
        design: None,
        program: None,
        setups: &setups,
        tools: &tools,
        toolpaths: &paths,
        machines: &machines,
        created: None,
        setup_order: &[],
        extras: &BTreeMap::new(),
        tool_pictures: &BTreeMap::new(),
    });
    assert_eq!(sheet.setups[0].tools[0].diameter, None);
    assert_eq!(sheet.setups[0].tools[0].tip_angle, None);
    let text = to_json(&sheet).unwrap_or_default();
    assert!(from_json(&text).is_ok());
}

#[test]
fn reader_refuses_other_files_and_newer_versions() {
    assert!(from_json("{}").is_err());
    assert!(from_json("not json").is_err());
    assert!(from_json(r#"{"format":"something-else","version":1}"#).is_err());
    let newer = format!(r#"{{"format":"{SHEET_FORMAT}","version":{}}}"#, SHEET_VERSION + 1);
    assert!(from_json(&newer).is_err_and(|e| e.contains("version")));
}

#[test]
fn op_numbers_in_setup_names() {
    for (name, want) in [
        ("OP50 first side", Some(50)),
        ("Op50", Some(50)),
        ("op-30", Some(30)),
        ("OP 30", Some(30)),
        ("OP_70", Some(70)),
        ("OP010", Some(10)),
        ("OP70-b1_024", Some(70)),
        (" op50 P-3533", Some(50)),
        ("Top 10 chamfer", None),
        ("Stop 2", None),
        ("K4743OP50", None),
        ("S0 Fixture cut", None),
        ("OP", None),
        ("", None),
        ("OP99999999999", None),
    ] {
        assert_eq!(op_number_in(name), want, "{name:?}");
    }
}

#[test]
fn file_names_are_safe_on_windows() {
    let (setups, tools, paths, machines) = sample();
    let job = JobContext { part_number: Some("A<B>:C|D?E*F\"".into()), ..JobContext::default() };
    let sheet = build(&SheetInput {
        generator: "t",
        display_units: DisplayUnits::Millimetres,
        dual_units: false,
        job: &job,
        design: None,
        program: None,
        setups: &setups,
        tools: &tools,
        toolpaths: &paths,
        machines: &machines,
        created: None,
        setup_order: &[],
        extras: &BTreeMap::new(),
        tool_pictures: &BTreeMap::new(),
    });
    assert_eq!(file_name(&sheet), "OP50 A-B--C-D-E-F-.sheet.json");

    // Only a setup name known, and it is a name Windows keeps for a device.
    let mut setups = setups;
    setups[0].name = "con".into();
    let sheet = build(&SheetInput {
        generator: "t",
        display_units: DisplayUnits::Millimetres,
        dual_units: false,
        job: &JobContext::default(),
        design: None,
        program: None,
        setups: &setups,
        tools: &tools,
        toolpaths: &paths,
        machines: &machines,
        created: None,
        setup_order: &[],
        extras: &BTreeMap::new(),
        tool_pictures: &BTreeMap::new(),
    });
    assert_eq!(file_name(&sheet), "setup con.sheet.json");
}

fn args(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| s.to_string()).collect()
}

#[test]
fn job_options_are_taken_from_the_command_line() {
    let (job, rest) = take_job_args(args(&[
        "--sample",
        "--work-order",
        "26-1177",
        "--part=ACME 1234",
        "--rev",
        "B",
        "--op",
        "OP50",
        "--sheet-folder",
        r"K:\Jobs\ACME\OP50",
        "part.step",
    ]))
    .unwrap_or_default();
    assert_eq!(rest, ["--sample", "part.step"]);
    assert_eq!(job.work_order.as_deref(), Some("26-1177"));
    assert_eq!(job.part_number.as_deref(), Some("ACME 1234"));
    assert_eq!(job.op_number, Some(50));
    assert_eq!(job.sheet_folder.as_deref(), Some(r"K:\Jobs\ACME\OP50"));
    assert_eq!(job.title().as_deref(), Some("WO 26-1177 · ACME 1234 rev B · OP50"));

    let (slashed, _) = take_job_args(args(&["--part", "1234/5678-A", "--op", "Op50"])).unwrap_or_default();
    assert_eq!(slashed.part_number.as_deref(), Some("1234/5678-A"), "customer part numbers may hold a slash");
    assert_eq!(slashed.op_number, Some(50));

    assert_eq!(solidcraft_cam_sheet::op_folder("/jobs/ACME-1234/G-Code", 50), std::path::Path::new("/jobs/ACME-1234/G-Code/OP50"));

    let (planned, rest) = take_job_args(args(&["--machine", "OP50=VF-2SS", "--machine=60=UMC-750", "--machine", "VM-3", "--op", "60", "part.step"]))
        .unwrap_or_default();
    assert_eq!(rest, ["part.step"]);
    assert_eq!(planned.planned_machine(Some(50)), Some("VF-2SS"));
    assert_eq!(planned.planned_machine(Some(60)), Some("UMC-750"));
    assert_eq!(planned.planned_machine(Some(70)), Some("VM-3"), "the machine for every op");
    assert_eq!(planned.planned_machine(None), Some("VM-3"));
    assert_eq!(planned.title().as_deref(), Some("OP60 · UMC-750"));
    let (only_one, _) = take_job_args(args(&["--machine", "OP50=VF-2SS"])).unwrap_or_default();
    assert_eq!((only_one.planned_machine(Some(60)), only_one.planned_machine(None)), (None, None));

    let (none, rest) = take_job_args(args(&["design.sc"])).unwrap_or_default();
    assert!(none.is_empty() && none.title().is_none());
    assert_eq!(rest, ["design.sc"]);
}

#[test]
fn bad_job_options_are_refused() {
    for bad in [
        &["--work-order"][..],
        &["--work-order", ""],
        &["--work-order", "1", "--work-order", "2"],
        &["--part", "line\nbreak"],
        &["--op", "fifty"],
        &["--op", "-5"],
        &["--sheet-folder", "x\u{7}y"],
        &["--machine", "OP50=VF-2SS", "--machine", "50=VM-3"],
        &["--machine", "VF-2SS", "--machine", "VM-3"],
        &["--machine", "fifty=VF-2SS"],
        &["--machine", "OP50="],
        &["--rev", "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"],
    ] {
        assert!(take_job_args(args(bad)).is_err(), "{bad:?}");
    }
}

/// Every finding reaches the sheet under its operation, in shop words with its place in the WCS:
/// none is dropped, an unknown kind is a plain warning, and a point that is not finite is said to
/// be unknown. Angles in degrees, lengths in the display units.
#[test]
fn findings_are_listed_in_shop_words() {
    let (setups, tools, mut paths, machines) = sample();
    let deg = |d: f64| d.to_radians();
    paths[1].findings = vec![
        Finding { at: [12.7, 3.175, -6.35], kind: FindingKind::CornerEngagement { angle: deg(94.0), area: 2.0, bound_area: 2.5, limit: None } },
        Finding {
            at: [0.0, 0.0, -3.0],
            kind: FindingKind::EngagementOverLimit { angle: 1.2, limit: 0.6, length: 4.0, mean: None, load: None, spots: 1, longest: 0.0 },
        },
        Finding { at: [5.0, 6.0, -3.0], kind: FindingKind::NoEntry { helix_diameter: 12.0 } },
        Finding { at: [5.0, 7.0, 0.0], kind: FindingKind::TooNarrow { needs: 0.4 } },
        Finding { at: [f64::NAN, 0.0, 0.0], kind: FindingKind::Unreached },
        Finding { at: [5.0, 7.0, 0.0], kind: FindingKind::CoreLeft { diameter: 1.4757, loose: true } },
        Finding { at: [5.0, 7.0, 0.0], kind: FindingKind::CoreLeft { diameter: 25.4, loose: false } },
        // Only for the person at the screen: neither listed nor counted.
        Finding { at: [0.0; 3], kind: FindingKind::note(format!("{}no such key", solidcraft_cam_model::LOCKED_WHY), &[]) },
        // What is normal for a toolpath stays off the paper.
        Finding { at: [0.0; 3], kind: FindingKind::note("Retract raised to {}, over the stock left", &[30.0]) },
    ];
    // A kind from a newer build, on a 3+2 toolpath whose plane at Z 10 has its Z along -Y (so
    // its Y is +Z): the plane point (0, 3, -4) is WCS (0, 4, 13).
    paths[2].work_plane = Some(([0.0, 0.0, 10.0], [1.0, 0.0, 0.0], [0.0, -1.0, 0.0]));
    paths[2].findings = serde_json::from_str(r#"[{"at":[0.0,3.0,-4.0],"kind":"something_new","x":1}]"#).unwrap_or_default();
    let build_in = |units| {
        build(&SheetInput {
            generator: "t",
            display_units: units,
            dual_units: false,
            job: &JobContext::default(),
            design: None,
            program: None,
            setups: &setups,
            tools: &tools,
            toolpaths: &paths,
            machines: &machines,
            created: None,
            setup_order: &[],
            extras: &BTreeMap::new(),
            tool_pictures: &BTreeMap::new(),
        })
    };
    let sheet = build_in(DisplayUnits::Millimetres);
    let ops = &sheet.setups[0].operations;
    assert_eq!((ops[0].finding_count, ops[1].finding_count, ops[2].finding_count, ops[3].finding_count), (0, 7, 1, 0));
    let texts: Vec<&str> = ops[1].findings.iter().map(|f| f.text.as_str()).collect();
    assert_eq!(
        texts,
        [
            "Heavier bite in corner at X12.700 Y3.175 Z-6.350 (94°)",
            "Heavier bite for 4.000 mm at X0.000 Y0.000 Z-3.000 (69°, limit 34°)",
            "Not cut: no room to helix in at X5.000 Y6.000 Z-3.000 (needs a 12.000 mm hole)",
            "Not cut: too narrow for the tool at X5.000 Y7.000 Z0.000 (needs 0.400 mm)",
            "Not cut: the tool could not reach this floor (place not known)",
            "A core 1.476 mm [0.0581\"] across is left standing in the middle of the bore at X5.000 Y7.000 Z0.000: it can come loose",
            "A core 25.400 mm [1.0000\"] across is left standing in the middle of the bore at X5.000 Y7.000 Z0.000",
        ]
    );
    assert_eq!(ops[1].findings[4].at, None);
    assert_eq!(ops[1].findings[0].kind, "corner_engagement");
    assert_eq!(ops[2].findings[0].kind, "other");
    assert_eq!(ops[2].findings[0].at, Some([0.0, 4.0, 13.0]));
    assert_eq!(ops[2].findings[0].text, "Warning at X0.000 Y4.000 Z13.000");

    // A work plane whose X is not square to its Z is no frame: the place is unknown, never a
    // point in the wrong frame.
    let mut skewed = paths.clone();
    skewed[2].work_plane = Some(([0.0, 0.0, 10.0], [1.0, 0.0, 0.5], [0.0, 0.0, 1.0]));
    let sheet_skewed = build(&SheetInput {
        generator: "t",
        display_units: DisplayUnits::Millimetres,
        dual_units: false,
        job: &JobContext::default(),
        design: None,
        program: None,
        setups: &setups,
        tools: &tools,
        toolpaths: &skewed,
        machines: &machines,
        created: None,
        setup_order: &[],
        extras: &BTreeMap::new(),
        tool_pictures: &BTreeMap::new(),
    });
    assert_eq!(sheet_skewed.setups[0].operations[2].findings[0].text, "Warning (place not known)");

    let inch = build_in(DisplayUnits::Inches);
    assert_eq!(inch.setups[0].operations[1].findings[0].text, "Heavier bite in corner at X0.5000 Y0.1250 Z-0.2500 (94°)");
    assert_eq!(inch.setups[0].operations[1].findings[2].text, "Not cut: no room to helix in at X0.1969 Y0.2362 Z-0.1181 (needs a 0.4724\" hole)");

    let text = to_json(&sheet).unwrap_or_default();
    assert_eq!(from_json(&text), Ok(sheet.clone()));
}

#[test]
fn a_probe_cycle_left_out_gets_its_own_line() {
    use solidcraft_cam_model::{ProbeKind, ProbeLeftOut};
    let (setups, tools, mut paths, machines) = sample();
    paths[1].findings = vec![Finding {
        at: [0.0, 0.0, -4.0],
        kind: FindingKind::ProbeCycleLeftOut { cycle: ProbeKind::RectBoss, feature: "part::top_boss".into(), why: ProbeLeftOut::Collision },
    }];
    let sheet = build(&SheetInput {
        generator: "t",
        display_units: DisplayUnits::Millimetres,
        dual_units: false,
        job: &JobContext::default(),
        design: None,
        program: None,
        setups: &setups,
        tools: &tools,
        toolpaths: &paths,
        machines: &machines,
        created: None,
        setup_order: &[],
        extras: &BTreeMap::new(),
        tool_pictures: &BTreeMap::new(),
    });
    let f = &sheet.setups[0].operations[1].findings[0];
    assert_eq!(f.kind, "probe_cycle_left_out");
    assert_eq!(
        f.text,
        "Probe cycle not posted: rectangular boss at part::top_boss at X0.000 Y0.000 Z-4.000 (the probe would hit something on the way). The work offset is not checked there."
    );
}

/// Saw cuts made by hand between two setups print on the later setup's sheet as steps before
/// loading, in the earlier setup's WCS and the sheet's units, with the programmer's note.
#[test]
fn saw_cuts_print_as_steps_before_loading() {
    let (setups, tools, paths, machines) = sample();
    let mut first = setups[0].clone();
    first.id = "op10".into();
    first.op_number = Some(10);
    // OP10's G54 sits at design (10, 0, 0).
    first.wcs.origin = [10.0, 0.0, 0.0];
    let mut second = setup("OP20", Vec::new());
    second.id = "op20".into();
    second.stock = Stock::FromSetup {
        setup: "op10".into(),
        cuts: vec![
            // Square to X at design x 80.85 = OP10 X 70.85 mm = 2.7894"; the +X side goes.
            SawCut { point: [80.85, 3.0, 4.0], normal: [1.0, 0.0, 0.0], note: "band saw, leave 0.050".into() },
            // Slanted: read as a plane.
            SawCut { point: [10.0, 0.0, 0.0], normal: [1.0, 0.0, 1.0], note: String::new() },
        ],
        tenon: None,
    };
    let job = JobContext::default();
    let (extras, pictures) = (BTreeMap::new(), BTreeMap::new());
    let all = [first, second];
    let sheet = build(&SheetInput {
        generator: "t",
        display_units: DisplayUnits::Inches,
        dual_units: false,
        job: &job,
        design: None,
        program: None,
        setups: &all,
        tools: &tools,
        toolpaths: &paths,
        machines: &machines,
        created: None,
        setup_order: &[],
        extras: &extras,
        tool_pictures: &pictures,
    });
    assert!(sheet.setups[0].before_loading.is_empty());
    let steps = &sheet.setups[1].before_loading;
    assert_eq!(steps[0], "Saw off at X 2.7894\" (OP10 G54); keep the −X side. band saw, leave 0.050");
    assert!(steps[1].starts_with("Saw off along the plane through X 0.0000\" Y 0.0000\" Z 0.0000\" (OP10 G54)"), "{}", steps[1]);
    assert!(steps[1].contains("(0.707, 0.000, 0.707)"), "{}", steps[1]);
    assert_eq!(from_json(&to_json(&sheet).unwrap()).unwrap(), sheet);
    // Without the earlier setup on the sheet, the step is in design coordinates.
    let alone = build(&SheetInput {
        generator: "t",
        display_units: DisplayUnits::Inches,
        dual_units: false,
        job: &job,
        design: None,
        program: None,
        setups: &all[1..],
        tools: &tools,
        toolpaths: &paths,
        machines: &machines,
        created: None,
        setup_order: &[],
        extras: &extras,
        tool_pictures: &pictures,
    });
    assert!(alone.setups[0].before_loading[0].contains("(design coordinates)"), "{:?}", alone.setups[0].before_loading);
}

#[test]
fn the_sheet_names_each_fixtures_jaws_and_the_jaws_picked_for_the_stock() {
    use solidcraft_cam_sheet::SheetFixture;
    let (mut setups, tools, paths, machines) = sample();
    let build_with = |setups: &[Setup], extras: &BTreeMap<String, SetupExtras>| {
        build(&SheetInput {
            generator: "t",
            display_units: DisplayUnits::Millimetres,
            dual_units: false,
            job: &JobContext::default(),
            design: None,
            program: None,
            setups,
            tools: &tools,
            toolpaths: &paths,
            machines: &machines,
            created: None,
            setup_order: &[],
            extras,
            tool_pictures: &BTreeMap::new(),
        })
    };
    setups[0].findings = vec![SetupFinding::FixtureMissing { fixture: "riser".into() }];
    let extras = BTreeMap::from([(
        "s1".to_string(),
        SetupExtras {
            workholding: vec![
                SheetFixture {
                    id: "kurt".into(),
                    name: "6 in Kurt".into(),
                    jaws: Some("gripper".into()),
                    offset: Some("G55".into()),
                    proshop: Some("https://erp.example.com/procnc/fixtures/42".into()),
                },
                SheetFixture { id: "kurt-2".into(), name: "6 in Kurt".into(), jaws: None, offset: None, proshop: None },
            ],
            placement_findings: vec![
                SetupFinding::JawSetPicked { fixture: "kurt".into(), set: "gripper".into() },
                SetupFinding::FixtureMissing { fixture: "riser".into() },
            ],
            ..SetupExtras::default()
        },
    )]);
    let sheet = build_with(&setups, &extras);
    let s = &sheet.setups[0];
    assert_eq!(s.workholding.len(), 2);
    assert_eq!(s.workholding[0].jaws.as_deref(), Some("gripper"));
    // The setup's own finding, then the jaws picked; one said twice is shown once.
    let kinds: Vec<_> = s.findings.iter().map(|f| f.kind.as_str()).collect();
    assert_eq!(kinds, ["fixture_missing", "jaw_set_picked"]);
    assert!(s.findings[1].text.contains("gripper"), "{:?}", s.findings[1]);
    let json = solidcraft_cam_sheet::to_json(&sheet).unwrap();
    let v: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(
        v["setups"][0]["workholding"],
        serde_json::json!([{"id": "kurt", "name": "6 in Kurt", "jaws": "gripper", "offset": "G55", "proshop": "https://erp.example.com/procnc/fixtures/42"}, {"id": "kurt-2", "name": "6 in Kurt"}])
    );
    // No workholding: the field is left out.
    let bare = solidcraft_cam_sheet::to_json(&build_with(&setups, &BTreeMap::new())).unwrap();
    assert!(!bare.contains("workholding"), "{bare}");
}

#[test]
fn the_other_units_lengths_are_left_out_of_a_line_and_other_brackets_stay() {
    use solidcraft_cam_sheet::{DisplayUnits, SheetUnits};
    let units = |first, dual| SheetUnits { first, dual };
    let line = "Vise [6 in] A: moved 0.4724\" [12.000 mm] of 1.0000 in [25.400 mm], see [note 2 mm] and [open";
    let inches = "Vise [6 in] A: moved 0.4724\" of 1.0000 in, see [note 2 mm] and [open";
    assert_eq!(units(DisplayUnits::Inches, true).first_alone(line), inches);
    assert_eq!(units(DisplayUnits::Inches, false).first_alone(line), line);
    assert_eq!(
        units(DisplayUnits::Millimetres, true).first_alone("12.000 mm [0.4724\"] and 1.000 mm [0.0394 in] deep"),
        "12.000 mm and 1.000 mm deep"
    );
}

/// Dual dimensions (George: always on the setup sheet): the design's unit first, the other in
/// brackets; positions stay as the control shows them. A file from before the field prints both.
#[test]
fn dimensions_are_said_in_both_units_and_positions_in_one() {
    let (mut setups, tools, mut paths, machines) = sample();
    paths[1].findings = vec![Finding { at: [12.7, 3.175, -6.35], kind: FindingKind::NoEntry { helix_diameter: 12.7 } }];
    setups[0].findings = vec![SetupFinding::GripTooShallow { fixture: "Kurt".into(), grip: 2.54, min: 5.08 }];
    let sheet_in = |display_units, dual_units| {
        build(&SheetInput {
            generator: "t",
            display_units,
            dual_units,
            job: &JobContext::default(),
            design: None,
            program: None,
            setups: &setups,
            tools: &tools,
            toolpaths: &paths,
            machines: &machines,
            created: None,
            setup_order: &[],
            extras: &BTreeMap::new(),
            tool_pictures: &BTreeMap::new(),
        })
    };
    let texts = |s: &solidcraft_cam_sheet::SetupSheet| (s.setups[0].operations[1].findings[0].text.clone(), s.setups[0].findings[0].text.clone());
    let inch = sheet_in(DisplayUnits::Inches, true);
    assert_eq!(
        texts(&inch),
        (
            "Not cut: no room to helix in at X0.5000 Y0.1250 Z-0.2500 (needs a 0.5000\" [12.700 mm] hole)".to_string(),
            "Kurt: grip 0.1000\" [2.540 mm], the library's guide is 0.2000\" [5.080 mm] or more".to_string()
        )
    );
    assert_eq!(
        texts(&sheet_in(DisplayUnits::Millimetres, true)).1,
        "Kurt: grip 2.540 mm [0.1000\"], the library's guide is 5.080 mm [0.2000\"] or more"
    );
    let one = sheet_in(DisplayUnits::Inches, false);
    assert_eq!(texts(&one).1, "Kurt: grip 0.1000\", the library's guide is 0.2000\" or more");
    assert_eq!(from_json(&to_json(&one).unwrap_or_default()).map(|s| s.dual_units), Ok(false));
    let older = to_json(&inch).unwrap_or_default().replace("\"dual_units\": true,", "");
    assert!(!older.contains("dual_units"));
    assert_eq!(from_json(&older).map(|s| s.dual_units), Ok(true));
}

#[test]
fn a_posted_programs_time_is_the_cycle_time_and_says_what_it_leaves_out() {
    use solidcraft_cam_model::{NcTime, NcTimeParts, NcTimeSection, NotTimed, NotTimedKind};
    let parts = NcTimeParts { feed_s: 60.0, rapid_s: 5.0, rotary_s: 0.0, tool_change_s: 2.8, dwell_s: 1.0 };
    let program_time = NcTime {
        total: parts,
        sections: vec![NcTimeSection { name: Some("FACE".into()), operation: Some("face-1".into()), parts }],
        tool_changes: 1,
        not_timed: vec![NotTimed { kind: NotTimedKind::Acceleration, count: 0 }, NotTimed { kind: NotTimedKind::SpindleStart, count: 2 }],
    };
    let setups = [setup("OP50", vec![])];
    let extras = BTreeMap::from([("s1".to_string(), SetupExtras { program_time: Some(program_time.clone()), ..SetupExtras::default() })]);
    let sheet = build(&SheetInput {
        generator: "SolidCraft test",
        display_units: DisplayUnits::Inches,
        dual_units: false,
        job: &JobContext::default(),
        design: None,
        program: None,
        setups: &setups,
        tools: &[],
        toolpaths: &[],
        machines: &[],
        created: None,
        setup_order: &[],
        extras: &extras,
        tool_pictures: &BTreeMap::new(),
    });
    let s = &sheet.setups[0];
    assert!((s.cycle_time.unwrap() - 68.8).abs() < 1e-9);
    assert_eq!(s.cycle_time_leaves_out, ["speeding up and slowing down", "2 spindle starts"]);
    let back: solidcraft_cam_sheet::SetupSheet = serde_json::from_str(&to_json(&sheet).unwrap()).unwrap();
    assert_eq!(back.setups[0].program_time.as_ref(), Some(&program_time));
}

/// Typed lines that call a tool: it is in the setup's tool list with their name, counts as a tool
/// change, and one the design doesn't have is said.
#[test]
fn a_tool_typed_lines_call_is_on_the_sheet() {
    let (mut setups, mut tools, mut paths, _) = sample();
    tools.push(tool("probe", 24, 6.0));
    let typed = |t: u32| Strategy::ManualNc(ManualNc { action: ManualAction::PassThrough { lines: vec![format!("T{t} M06"), "G65 P9832".into()] } });
    setups[0].operations.insert(0, op("typed", "Probe bore", "", typed(24)));
    paths.push(path("typed", "", Vec::new()));
    let sheet = |setups: &[Setup]| {
        build(&SheetInput {
            generator: "t",
            display_units: DisplayUnits::Inches,
            dual_units: false,
            job: &JobContext::default(),
            design: None,
            program: None,
            setups,
            tools: &tools,
            toolpaths: &paths,
            machines: &[],
            created: None,
            setup_order: &[],
            extras: &BTreeMap::new(),
            tool_pictures: &BTreeMap::new(),
        })
    };
    let s = sheet(&setups);
    let row = s.setups[0].tools.iter().find(|t| t.number == 24).expect("T24 is on the sheet");
    assert_eq!((row.operations.as_slice(), row.min_z), (&["Probe bore".to_string()][..], None));
    assert_eq!((s.setups[0].tool_changes, s.setups[0].operations[0].tool_number), (2, Some(24)));
    setups[0].operations[0].kind = OperationKind::ThreeAxis(typed(25));
    let s = sheet(&setups);
    assert!(s.warnings.iter().any(|w| w.ends_with("Probe bore calls T25, which is not in the tool list")), "{:?}", s.warnings);
}

#[test]
fn a_contours_tabs_are_named_on_the_sheet_in_its_units() {
    use solidcraft_cam_model::{TabPlacement, Tabs};
    let (mut setups, tools, paths, _) = sample();
    let tabs = Tabs { placement: TabPlacement::Even { count: 4 }, width: 6.35, height: 1.016, ramp: true };
    if let OperationKind::ThreeAxis(Strategy::Contour2d { tabs: t, .. }) = &mut setups[0].operations[2].kind {
        *t = Some(tabs.clone());
    }
    let job = JobContext::default();
    let sheet = |setups: &[Setup], units| {
        build(&SheetInput {
            generator: "t",
            display_units: units,
            dual_units: false,
            job: &job,
            design: None,
            program: None,
            setups,
            tools: &tools,
            toolpaths: &paths,
            machines: &[],
            created: None,
            setup_order: &[],
            extras: &BTreeMap::new(),
            tool_pictures: &BTreeMap::new(),
        })
    };
    let inch = sheet(&setups, DisplayUnits::Inches);
    let ops = &inch.setups[0].operations;
    assert_eq!(ops[2].tabs.as_deref(), Some("4 tabs on each loop, 0.2500\" wide, 0.0400\" tall, ramped over at 45°"));
    assert_eq!(ops[1].tabs, None, "a pocket has no tabs");
    let text = to_json(&inch).unwrap_or_default();
    assert_eq!(text.matches("\"tabs\"").count(), 1, "left out where there are none");
    assert_eq!(from_json(&text), Ok(inch.clone()));
    if let OperationKind::ThreeAxis(Strategy::Contour2d { tabs: t, .. }) = &mut setups[0].operations[2].kind {
        *t = Some(Tabs { placement: TabPlacement::At { points: vec![[1.0, 2.0, 0.0], [3.0, 4.0, 0.0]] }, ramp: false, ..tabs });
    }
    let mm = sheet(&setups, DisplayUnits::Millimetres);
    assert_eq!(
        mm.setups[0].operations[2].tabs.as_deref(),
        Some("2 tabs at picked spots, 6.350 mm wide, 1.016 mm tall, square (straight up and down)")
    );
}

/// A setup that runs in several vises: before a program is posted its cycle time is every vise's,
/// as the toolpath's row and the playback have it, and it says the moves between aren't in it.
#[test]
fn the_time_of_a_setup_in_several_vises_counts_each_that_runs() {
    let (mut setups, tools, paths, machines) = sample();
    setups[0].machine = Some(machines[0].id.clone());
    let sheet = |setups: &[Setup]| {
        build(&SheetInput {
            generator: "t",
            display_units: DisplayUnits::Inches,
            dual_units: false,
            job: &JobContext::default(),
            design: None,
            program: None,
            setups,
            tools: &tools,
            toolpaths: &paths,
            machines: &machines,
            created: None,
            setup_order: &[],
            extras: &BTreeMap::new(),
            tool_pictures: &BTreeMap::new(),
        })
        .setups
        .remove(0)
    };
    let one = sheet(&setups);
    let between = |s: &solidcraft_cam_sheet::SheetSetup| s.cycle_time_leaves_out.iter().any(|w| w == "moves between vises");
    let vise = |id: &str, number: u8, x: f64| {
        let v = serde_json::json!({
            "id": id,
            "def": {
                "id": "kurt", "name": "6 in Kurt", "kind": "vise", "source": "test",
                "model": {"path": "vise.step", "sha256": ""},
                "parts": [{"name": "base", "bodies": ["Body"], "role": "base"}],
                "seat": {"frame": {"origin": [0, 0, 50], "x_axis": [1, 0, 0], "z_axis": [0, 0, 1]}, "jaw_height": 40},
                "mounts": [{"origin": [0, 0, 0], "x_axis": [1, 0, 0], "z_axis": [0, 0, 1]}]
            },
            "config": {"name": ""},
            "at": {"origin": [x, 0, -100], "x_axis": [1, 0, 0], "z_axis": [0, 0, 1]},
        });
        let mut u: solidcraft_cam_model::FixtureUse = serde_json::from_value(v).unwrap();
        u.offset = Some(WorkOffset::Standard { number });
        u
    };
    setups[0].wcs.offset = WorkOffset::Standard { number: 54 };
    setups[0].workholding = vec![vise("kurt", 54, 0.0), vise("kurt-2", 55, 250.0), vise("kurt-3", 56, 500.0)];
    setups[0].workholding[0].at = None;
    // One the setup does not have is left out.
    setups[0].run_on = ["kurt-2", "kurt-3", "gone"].map(|id| solidcraft_cam_model::RunOn { use_id: id.into(), offset_place: None }).to_vec();
    assert_eq!(setups[0].runs().len(), 3, "{:?}", setups[0].run_findings());
    let three = sheet(&setups);
    assert!((three.cycle_time.unwrap() - 3.0 * one.cycle_time.unwrap()).abs() < 1e-9);
    assert!(between(&three) && !between(&one));
}
