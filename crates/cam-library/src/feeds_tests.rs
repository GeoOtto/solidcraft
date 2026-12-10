use super::*;
use crate::materials::{ByDiameter, Cutting, Material, Materials, ToolMaterial};
use solidcraft_cam_model::{Coolant, Preset, Tool, ToolKind};

fn preset(name: &str, material: Option<&str>) -> Preset {
    Preset {
        name: name.into(),
        material: material.map(Into::into),
        spindle_rpm: 8000.0,
        ramp_spindle_rpm: None,
        cutting_feed: 2000.0,
        entry_feed: 2000.0,
        exit_feed: 2000.0,
        ramp_feed: 1000.0,
        plunge_feed: 500.0,
        feed_per_tooth: None,
        stepdown: None,
        stepover: None,
        coolant: Coolant::Flood,
    }
}

fn tool(kind: ToolKind, diameter: f64, flutes: u32, stick_out: f64) -> Tool {
    Tool {
        id: "t1".into(),
        number: 1,
        length_offset: 1,
        diameter_offset: 1,
        kind,
        description: "tool".into(),
        vendor: None,
        product_id: None,
        diameter,
        corner_radius: if kind == ToolKind::BallEndMill { diameter / 2.0 } else { 0.0 },
        tip_angle: None,
        flute_length: 20.0,
        shoulder_length: 20.0,
        body_length: stick_out,
        overall_length: 80.0,
        shaft_diameter: diameter,
        neck_diameter: None,
        shaft: Vec::new(),
        taper_angle: None,
        flutes,
        thread_pitch: None,
        thread_teeth: None,
        centre_cutting: None,
        profile_angle: None,
        tip_diameter: None,
        material: Some("Carbide".into()),
        coolant: Coolant::Flood,
        manual_tool_change: false,
        holder: None,
        presets: Vec::new(),
        extra: Default::default(),
        source: None,
    }
}

/// 6061: carbide 200-400 m/min; chip load 0.02-0.04 at 3 mm up to 0.06-0.10 at 12 mm;
/// drill feed 0.05-0.08 mm/rev at 3 mm up to 0.15-0.25 at 10 mm. HSS 10-20 m/min (taps).
fn aluminum() -> Material {
    Material {
        id: "al-6061".into(),
        name: "6061 Aluminum".into(),
        group: "Aluminum".into(),
        hardness: None,
        aliases: vec!["6061-T6".into()],
        source: "test".into(),
        note: None,
        cutting: vec![
            Cutting {
                tool_material: ToolMaterial::Carbide,
                speed: Band { low: 200.0, high: 400.0 },
                chip_load: vec![ByDiameter { diameter: 3.0, low: 0.02, high: 0.04 }, ByDiameter { diameter: 12.0, low: 0.06, high: 0.10 }],
                drill_feed: vec![ByDiameter { diameter: 3.0, low: 0.05, high: 0.08 }, ByDiameter { diameter: 10.0, low: 0.15, high: 0.25 }],
                slot_factor: None,
            },
            Cutting {
                tool_material: ToolMaterial::Hss,
                speed: Band { low: 10.0, high: 20.0 },
                chip_load: Vec::new(),
                drill_feed: Vec::new(),
                slot_factor: None,
            },
        ],
    }
}

fn close(a: f64, b: f64) {
    assert!((a - b).abs() < 1e-6 * b.abs().max(1.0), "{a} != {b}");
}

// By hand: rpm = 300 x 1000 / (pi x 10) = 9549.297. Chip load at 10 mm is 7/9 of the way from
// 3 to 12 mm: low 0.051111, high 0.086667, middle 0.068889. Feed = 9549.297 x 3 x 0.068889.
const RPM_10: f64 = 300_000.0 / (std::f64::consts::PI * 10.0);
const CHIP_10: f64 = (0.02 + 7.0 / 9.0 * 0.04 + 0.04 + 7.0 / 9.0 * 0.06) / 2.0;

#[test]
fn an_end_mill_starts_at_the_middle_of_the_materials_ranges() {
    let m = aluminum();
    let e = expected(&tool(ToolKind::FlatEndMill, 10.0, 3, 30.0), Some(&m), &Materials::default(), Cut::default(), Limits::default()).unwrap();
    close(e.rpm, RPM_10);
    close(e.feed, RPM_10 * 3.0 * CHIP_10);
    close(e.plunge, RPM_10 * 3.0 * (0.02 + 7.0 / 9.0 * 0.04));
    close(e.ramp, e.feed);
    assert_eq!(e.source, Source::Calculated { material: "6061 Aluminum".into() });
    assert_eq!(e.findings, vec![Finding::NoShopPreset]);
    assert_eq!(e.surface_speed, Some(Band { low: 200.0, high: 400.0 }));
}

#[test]
fn a_narrow_side_cut_raises_the_chip_load_up_to_the_cap() {
    let m = aluminum();
    let t = tool(ToolKind::FlatEndMill, 10.0, 3, 30.0);
    // 1 mm of 10: 10 / (2 sqrt(10 - 1)) = 10 / 6.
    let e = expected(&t, Some(&m), &Materials::default(), Cut { width: Some(1.0), depth: None }, Limits::default()).unwrap();
    close(e.feed, RPM_10 * 3.0 * CHIP_10 * 10.0 / 6.0);
    assert!(e.steps.iter().any(|s| matches!(s, Step::Thinning { capped: false, .. })));
    // 0.1 mm would be 5.03x: held to 2.5x. The plunge and ramp are never thinned.
    let e = expected(&t, Some(&m), &Materials::default(), Cut { width: Some(0.1), depth: None }, Limits::default()).unwrap();
    close(e.feed, RPM_10 * 3.0 * CHIP_10 * 2.5);
    close(e.ramp, RPM_10 * 3.0 * CHIP_10);
    // Half the diameter or more: no thinning. Full width: the slot factor.
    let e = expected(&t, Some(&m), &Materials::default(), Cut { width: Some(5.0), depth: None }, Limits::default()).unwrap();
    close(e.feed, RPM_10 * 3.0 * CHIP_10);
    let e = expected(&t, Some(&m), &Materials::default(), Cut { width: Some(10.0), depth: None }, Limits::default()).unwrap();
    close(e.feed, RPM_10 * 3.0 * CHIP_10 * 0.7);
}

#[test]
fn thinning_is_one_at_half_the_diameter_and_never_below() {
    assert_eq!(thinning(10.0, 5.0, 2.5), (1.0, false));
    assert_eq!(thinning(10.0, 8.0, 2.5), (1.0, false));
    assert_eq!(thinning(10.0, 0.0, 2.5), (1.0, false));
    assert_eq!(thinning(10.0, f64::NAN, 2.5), (1.0, false));
    let (f, capped) = thinning(10.0, 4.0, 2.5);
    close(f, 10.0 / (2.0 * 24.0_f64.sqrt()));
    assert!(!capped);
}

#[test]
fn long_stick_out_takes_less_feed_and_is_reported_past_six_diameters() {
    let m = aluminum();
    let e = expected(&tool(ToolKind::FlatEndMill, 10.0, 3, 55.0), Some(&m), &Materials::default(), Cut::default(), Limits::default()).unwrap();
    close(e.feed, RPM_10 * 3.0 * CHIP_10 * 0.7);
    assert!(!e.findings.iter().any(|f| matches!(f, Finding::LongReach { .. })));
    let e = expected(&tool(ToolKind::FlatEndMill, 10.0, 3, 70.0), Some(&m), &Materials::default(), Cut::default(), Limits::default()).unwrap();
    close(e.feed, RPM_10 * 3.0 * CHIP_10 * 0.45);
    assert!(e.findings.contains(&Finding::LongReach { ratio: 7.0 }));
}

#[test]
fn the_machines_top_speed_holds_the_rpm_and_the_feed_follows() {
    let m = aluminum();
    let limits = Limits { max_rpm: Some(8100.0), max_feed: None }.with_rpm(Some(12_000.0));
    let e = expected(&tool(ToolKind::FlatEndMill, 10.0, 3, 30.0), Some(&m), &Materials::default(), Cut::default(), limits).unwrap();
    close(e.rpm, 8100.0);
    close(e.feed, 8100.0 * 3.0 * CHIP_10);
    let limits = Limits { max_rpm: None, max_feed: Some(1000.0) };
    let e = expected(&tool(ToolKind::FlatEndMill, 10.0, 3, 30.0), Some(&m), &Materials::default(), Cut::default(), limits).unwrap();
    close(e.feed, 1000.0);
    assert!(e.plunge <= 1000.0 && e.ramp <= 1000.0);
}

#[test]
fn a_shallow_ball_cut_runs_faster_on_its_smaller_diameter() {
    let m = aluminum();
    // 1 mm deep on a 10 mm ball: 2 sqrt(10 x 1 - 1) = 6 mm.
    let e = expected(
        &tool(ToolKind::BallEndMill, 10.0, 2, 30.0),
        Some(&m),
        &Materials::default(),
        Cut { width: None, depth: Some(1.0) },
        Limits::default(),
    )
    .unwrap();
    close(e.rpm, 300_000.0 / (std::f64::consts::PI * 6.0));
}

#[test]
fn drills_feed_per_revolution_and_taps_feed_their_pitch() {
    let m = aluminum();
    let e = expected(&tool(ToolKind::Drill, 6.8, 2, 40.0), Some(&m), &Materials::default(), Cut::default(), Limits::default()).unwrap();
    let t = 3.8 / 7.0;
    let fpr = (0.05 + t * 0.10 + 0.08 + t * 0.17) / 2.0;
    let rpm = 300_000.0 / (std::f64::consts::PI * 6.8);
    close(e.rpm, rpm);
    close(e.feed, rpm * fpr);
    let mut tap = tool(ToolKind::Tap, 6.0, 3, 40.0);
    tap.material = Some("HSS".into());
    tap.thread_pitch = Some(1.0);
    let e = expected(&tap, Some(&m), &Materials::default(), Cut::default(), Limits::default()).unwrap();
    let rpm = 15_000.0 / (std::f64::consts::PI * 6.0);
    close(e.rpm, rpm);
    close(e.feed, rpm);
    // A tap with no pitch has no answer from the material.
    tap.thread_pitch = None;
    assert_eq!(expected(&tap, Some(&m), &Materials::default(), Cut::default(), Limits::default()), None);
}

#[test]
fn the_shops_preset_for_the_material_wins_and_scales_with_a_held_rpm() {
    let m = aluminum();
    let mut t = tool(ToolKind::FlatEndMill, 10.0, 3, 30.0);
    t.presets = vec![preset("Steel", Some("4140")), preset("Alu", Some("6061 aluminum"))];
    let e = expected(&t, Some(&m), &Materials::default(), Cut::default(), Limits { max_rpm: Some(4000.0), max_feed: None }).unwrap();
    assert_eq!(e.source, Source::Preset { name: "Alu".into() });
    close(e.rpm, 4000.0);
    close(e.feed, 1000.0);
    close(e.plunge, 250.0);
    close(e.ramp, 500.0);
    assert!(e.findings.is_empty());
}

#[test]
fn with_no_material_the_first_preset_is_used_and_with_nothing_there_is_no_answer() {
    let mut t = tool(ToolKind::FlatEndMill, 10.0, 3, 30.0);
    assert_eq!(expected(&t, None, &Materials::default(), Cut::default(), Limits::default()), None);
    t.presets = vec![preset("General", None)];
    let e = expected(&t, None, &Materials::default(), Cut::default(), Limits::default()).unwrap();
    assert_eq!(e.source, Source::General { name: "General".into() });
    close(e.feed, 2000.0);
    t.diameter = 0.0;
    assert_eq!(expected(&t, None, &Materials::default(), Cut::default(), Limits::default()), None);
}

#[test]
fn hostile_numbers_never_panic() {
    let m = aluminum();
    for d in [f64::NAN, f64::INFINITY, -1.0, 0.0, 1e-300, 1e300] {
        for w in [f64::NAN, -1.0, 0.0, 1e-300, 1e300] {
            let mut t = tool(ToolKind::BallEndMill, d, 0, f64::NAN);
            t.thread_pitch = Some(f64::NAN);
            let _ = expected(
                &t,
                Some(&m),
                &Materials::default(),
                Cut { width: Some(w), depth: Some(w) },
                Limits { max_rpm: Some(f64::NAN), max_feed: Some(-5.0) },
            );
        }
    }
}

#[test]
fn a_taps_feed_is_always_rpm_times_pitch_even_when_the_feed_limit_holds_it() {
    let m = aluminum();
    let mut tap = tool(ToolKind::Tap, 6.0, 3, 40.0);
    tap.material = Some("HSS".into());
    tap.thread_pitch = Some(1.0);
    // Calculated: 795.8 rpm x 1 mm would be 795.8 mm/min; a 500 mm/min limit holds the rpm to 500.
    let limits = Limits { max_rpm: None, max_feed: Some(500.0) };
    let e = expected(&tap, Some(&m), &Materials::default(), Cut::default(), limits).unwrap();
    close(e.rpm, 500.0);
    close(e.feed, e.rpm * 1.0);
    assert!(!e.steps.iter().any(|s| matches!(s, Step::FeedCapped { .. })));
    // The shop's preset: 1000 rpm, held to 400 by a 400 mm/min limit; feed exactly 400 x 1.
    let mut p = preset("Alu tap", Some("al-6061"));
    p.spindle_rpm = 1000.0;
    p.cutting_feed = 1000.0;
    tap.presets = vec![p];
    let e = expected(&tap, Some(&m), &Materials::default(), Cut::default(), Limits { max_rpm: Some(3000.0), max_feed: Some(400.0) }).unwrap();
    close(e.rpm, 400.0);
    close(e.feed, 400.0);
    close(e.plunge, 400.0);
    // Held by the spindle limit instead: rpm and feed still match the pitch.
    let e = expected(&tap, Some(&m), &Materials::default(), Cut::default(), Limits { max_rpm: Some(600.0), max_feed: None }).unwrap();
    close(e.rpm, 600.0);
    close(e.feed, 600.0);
    // A tap preset with no pitch on the tool: rpm and feed are held together.
    tap.thread_pitch = None;
    let e = expected(&tap, Some(&m), &Materials::default(), Cut::default(), Limits { max_rpm: Some(3000.0), max_feed: Some(250.0) }).unwrap();
    close(e.rpm, 250.0);
    close(e.feed, 250.0);
}

#[test]
fn a_tool_smaller_than_the_table_gets_a_scaled_down_chip_and_a_finding() {
    let m = aluminum();
    // 0.5 mm is a sixth of the table's 3 mm: chip load 0.02-0.04 becomes 0.00333-0.00667.
    let e = expected(&tool(ToolKind::FlatEndMill, 0.5, 2, 1.5), Some(&m), &Materials::default(), Cut::default(), Limits::default()).unwrap();
    assert_eq!(
        e.chip_load.map(|b| (b.low * 6.0, b.high * 6.0)).map(|(l, h)| ((l * 1e9).round(), (h * 1e9).round())),
        Some(((0.02e9_f64).round(), (0.04e9_f64).round()))
    );
    let rpm = 300_000.0 / (std::f64::consts::PI * 0.5);
    close(e.feed, rpm * 2.0 * 0.03 / 6.0);
    assert!(e.findings.contains(&Finding::BelowTable { diameter: 0.5, smallest: 3.0 }));
    // Drill feed per rev scales the same way: 1.5 mm is half the table's 3 mm.
    let e = expected(&tool(ToolKind::Drill, 1.5, 2, 20.0), Some(&m), &Materials::default(), Cut::default(), Limits::default()).unwrap();
    let rpm = 300_000.0 / (std::f64::consts::PI * 1.5);
    close(e.feed, rpm * 0.065 / 2.0);
    assert!(e.findings.contains(&Finding::BelowTable { diameter: 1.5, smallest: 3.0 }));
    // At or above the smallest diameter there is no finding.
    let e = expected(&tool(ToolKind::FlatEndMill, 3.0, 2, 9.0), Some(&m), &Materials::default(), Cut::default(), Limits::default()).unwrap();
    assert!(!e.findings.iter().any(|f| matches!(f, Finding::BelowTable { .. })));
}
