use super::*;
use solidcraft_cam_model::{Coolant, Holder, HolderSegment, Preset};

fn end_mill() -> Tool {
    Tool {
        id: "t1".into(),
        number: 1,
        length_offset: 1,
        diameter_offset: 1,
        kind: ToolKind::FlatEndMill,
        description: "10 mm end mill".into(),
        vendor: None,
        product_id: None,
        diameter: 10.0,
        corner_radius: 0.0,
        tip_angle: None,
        flute_length: 22.0,
        shoulder_length: 25.0,
        body_length: 30.0,
        overall_length: 72.0,
        shaft_diameter: 10.0,
        neck_diameter: None,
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
        holder: Some(Holder {
            description: "holder".into(),
            product_id: None,
            segments: vec![HolderSegment { height: 20.0, lower_diameter: 20.0, upper_diameter: 30.0 }],
        }),
        presets: vec![Preset {
            name: "Aluminium".into(),
            material: None,
            spindle_rpm: 8000.0,
            ramp_spindle_rpm: None,
            cutting_feed: 2000.0,
            entry_feed: 2000.0,
            exit_feed: 2000.0,
            ramp_feed: 1000.0,
            plunge_feed: 500.0,
            feed_per_tooth: Some(0.08),
            stepdown: None,
            stepover: None,
            coolant: Coolant::Flood,
        }],
        extra: Default::default(),
        source: None,
    }
}

/// The fields of the problems of one severity.
fn fields(tool: &Tool, severity: Severity) -> Vec<String> {
    check_tool(0, tool).into_iter().filter(|p| p.severity == severity).map(|p| p.field).collect()
}

#[test]
fn a_good_tool_has_no_problems() {
    assert_eq!(check_tool(0, &end_mill()), vec![]);
}

#[test]
fn numbers_that_are_not_finite_or_negative_are_errors() {
    let mut t = end_mill();
    t.diameter = f64::INFINITY;
    t.flute_length = -1.0;
    t.holder = Some(Holder {
        description: String::new(),
        product_id: None,
        segments: vec![HolderSegment { height: f64::NAN, lower_diameter: 1.0, upper_diameter: -1.0 }],
    });
    t.presets[0].plunge_feed = -5.0;
    t.presets[0].stepover = Some(f64::NAN);
    assert_eq!(
        fields(&t, Severity::Error),
        vec![
            "diameter",
            "flute_length",
            "holder.segments[0].height",
            "holder.segments[0].upper_diameter",
            "presets[0].plunge_feed",
            "presets[0].stepover",
        ]
    );
}

#[test]
fn a_zero_diameter_or_an_impossible_corner_is_an_error() {
    let mut t = end_mill();
    t.diameter = 0.0;
    assert_eq!(fields(&t, Severity::Error), vec!["diameter"]);
    let mut t = end_mill();
    t.kind = ToolKind::BullNoseEndMill;
    t.corner_radius = 5.5;
    assert_eq!(fields(&t, Severity::Error), vec!["corner_radius"]);
    // Exactly half the diameter is a ball.
    t.kind = ToolKind::BallEndMill;
    t.corner_radius = 5.0;
    assert_eq!(check_tool(0, &t), vec![]);
}

#[test]
fn a_tip_angle_must_be_between_0_and_a_half_turn() {
    let mut t = end_mill();
    t.kind = ToolKind::Drill;
    for bad in [0.0, -1.0, 3.2, f64::NAN] {
        t.tip_angle = Some(bad);
        assert_eq!(fields(&t, Severity::Error), vec!["tip_angle"], "{bad}");
    }
    t.tip_angle = Some(std::f64::consts::PI);
    assert_eq!(fields(&t, Severity::Error), Vec::<String>::new());
    t.tip_angle = None;
    assert_eq!(fields(&t, Severity::Warning), vec!["tip_angle"]);
}

#[test]
fn a_pointed_tools_angle_is_its_tip_angle_never_a_side_taper() {
    let mut t = end_mill();
    t.kind = ToolKind::ChamferMill;
    t.tip_angle = Some(std::f64::consts::FRAC_PI_2);
    t.taper_angle = Some(std::f64::consts::FRAC_PI_4);
    assert_eq!(fields(&t, Severity::Error), vec!["taper_angle"]);
    let message = check_tool(0, &t).into_iter().map(|p| p.message).collect::<Vec<_>>().join(" ");
    assert!(message.contains("45 degrees") && message.contains("tip_angle"), "{message}");
    for kind in [ToolKind::Drill, ToolKind::SpotDrill, ToolKind::CenterDrill, ToolKind::CounterSink] {
        t.kind = kind;
        assert_eq!(fields(&t, Severity::Error), vec!["taper_angle"], "{kind:?}");
    }
    // 0 is no taper, and tapered and dovetail mills keep theirs.
    t.taper_angle = Some(0.0);
    assert_eq!(fields(&t, Severity::Error), Vec::<String>::new());
    t.taper_angle = Some(std::f64::consts::FRAC_PI_4);
    for kind in [ToolKind::TaperedMill, ToolKind::DovetailMill] {
        t.kind = kind;
        assert_eq!(fields(&t, Severity::Error), Vec::<String>::new(), "{kind:?}");
    }
}

#[test]
fn a_tip_flat_must_be_smaller_than_the_tool() {
    let mut t = end_mill();
    t.kind = ToolKind::ChamferMill;
    t.tip_angle = Some(std::f64::consts::FRAC_PI_2);
    for good in [0.0, 0.5, 9.9] {
        t.tip_diameter = Some(good);
        assert_eq!(fields(&t, Severity::Error), Vec::<String>::new(), "{good}");
    }
    for bad in [-0.1, 10.0, 12.0, f64::NAN] {
        t.tip_diameter = Some(bad);
        assert_eq!(fields(&t, Severity::Error), vec!["tip_diameter"], "{bad}");
    }
}

#[test]
fn a_neck_and_a_taper_must_be_possible() {
    let mut t = end_mill();
    t.neck_diameter = Some(0.0);
    t.taper_angle = Some(std::f64::consts::FRAC_PI_2);
    assert_eq!(fields(&t, Severity::Error), vec!["neck_diameter", "taper_angle"]);
    t.neck_diameter = Some(6.0);
    t.taper_angle = Some(3f64.to_radians());
    assert_eq!(check_tool(0, &t), vec![]);
    t.neck_diameter = Some(12.0);
    assert_eq!(fields(&t, Severity::Warning), vec!["neck_diameter"]);
    t.neck_diameter = None;
    t.kind = ToolKind::TaperedMill;
    t.taper_angle = None;
    assert_eq!(fields(&t, Severity::Warning), vec!["taper_angle"]);
}

#[test]
fn shapes_that_look_wrong_are_warnings() {
    let mut t = end_mill();
    t.corner_radius = 1.0;
    t.flute_length = 40.0;
    t.body_length = 80.0;
    t.flutes = 0;
    t.number = 0;
    t.presets[0].spindle_rpm = 0.0;
    assert_eq!(fields(&t, Severity::Warning), vec!["number", "corner_radius", "body_length", "flutes", "presets[0].spindle_rpm"]);
    let mut ball = end_mill();
    ball.kind = ToolKind::BallEndMill;
    ball.corner_radius = 2.0;
    assert_eq!(fields(&ball, Severity::Warning), vec!["corner_radius"]);
    let mut tap = end_mill();
    tap.kind = ToolKind::Tap;
    assert_eq!(fields(&tap, Severity::Warning), vec!["thread_pitch"]);
    tap.thread_pitch = Some(0.0);
    assert_eq!(fields(&tap, Severity::Error), vec!["thread_pitch"]);
}

#[test]
fn a_probe_needs_no_flutes_or_speed() {
    let mut t = end_mill();
    t.kind = ToolKind::Probe;
    t.flutes = 0;
    t.presets[0].spindle_rpm = 0.0;
    assert_eq!(check_tool(0, &t), vec![]);
}

#[test]
fn long_text_and_long_lists_are_errors() {
    let mut t = end_mill();
    t.description = "x".repeat(MAX_TEXT + 1);
    t.id = " ".into();
    t.extra.insert("k".into(), "v".repeat(MAX_TEXT + 1));
    assert_eq!(fields(&t, Severity::Error), vec!["id", "description", "extra"]);
    let mut t = end_mill();
    t.presets = vec![t.presets[0].clone(); MAX_PRESETS + 1];
    assert_eq!(fields(&t, Severity::Error), vec!["presets"]);
}

#[test]
fn ids_and_numbers_used_twice_are_found_across_the_library() {
    let mut second = end_mill();
    second.number = 2;
    let mut third = end_mill();
    third.id = "t3".into();
    let lib = ToolLibrary { name: "x".into(), source: None, tools: vec![end_mill(), second, third] };
    let problems = check(&lib);
    assert_eq!(problems.len(), 2);
    assert_eq!(problems[0].severity, Severity::Error);
    assert_eq!(problems[0].to_string(), "T2 (t1): id is also the id of T1 (t1); ids must be unique so a re-import can match them");
    assert_eq!(problems[1].severity, Severity::Warning);
    assert_eq!(problems[1].to_string(), "T1 (t3): number is also the number of T1 (t1)");
}

#[test]
fn keeping_the_valid_tools_cuts_a_long_name_on_a_character() {
    let lib = ToolLibrary { name: "é".repeat(MAX_TEXT), source: None, tools: vec![] };
    let (kept, problems) = keep_valid(lib);
    assert!(kept.name.len() <= MAX_TEXT && kept.name.chars().all(|c| c == 'é'));
    assert_eq!(problems.len(), 1);
}
