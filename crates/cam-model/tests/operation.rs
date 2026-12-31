//! How operations are written and read, and how ones saved before a field existed read.

use solidcraft_cam_model::{
    Boundary3d, CutDirection, DrillCycle, FlowLines, OperationKind, Passes, Strategy, ThreadDirection, ThreadFeed, ThreadHand,
};

#[test]
fn passes_saved_before_feed_height_read_with_none() {
    let json = r#"{"top":0,"bottom":-5,"stepdown":1,"stepover":1,"radial_stock_to_leave":0,"axial_stock_to_leave":0,"clearance_height":15,"retract_height":5,"ramp_angle":null,"lead_radius":0}"#;
    let p: solidcraft_cam_model::Passes = serde_json::from_str(json).unwrap();
    assert_eq!(p.feed_height, None);
    let set = solidcraft_cam_model::Passes { feed_height: Some(2.54), ..p };
    assert_eq!(serde_json::from_value::<solidcraft_cam_model::Passes>(serde_json::to_value(&set).unwrap()).unwrap(), set);
}

#[test]
fn passes_saved_before_leads_read_with_none_and_tool_defaults_round_trip() {
    let json = r#"{"top":0,"bottom":-5,"stepdown":1,"stepover":1,"radial_stock_to_leave":0,"axial_stock_to_leave":0,"clearance_height":15,"retract_height":5,"ramp_angle":null,"lead_radius":1}"#;
    let p: solidcraft_cam_model::Passes = serde_json::from_str(json).unwrap();
    assert_eq!(p.leads, None);
    assert!(!serde_json::to_string(&p).unwrap().contains("leads"), "None is not written");
    let l = solidcraft_cam_model::Leads::for_tool(10.0);
    assert_eq!((l.radius, l.straight, l.lead_out), (2.5, 1.0, true));
    assert!((l.sweep - std::f64::consts::FRAC_PI_2).abs() < 1e-12);
    let none = solidcraft_cam_model::Leads::for_tool(f64::NAN);
    assert_eq!((none.radius, none.straight), (0.0, 0.0));
    let chamfer: Strategy = serde_json::from_str(r#"{"strategy":"chamfer2d","edges":["e1"],"width":0.5,"tip_offset":0.2}"#).unwrap();
    assert!(matches!(chamfer, Strategy::Chamfer2d { leads: None, .. }), "{chamfer:?}");
    let set = solidcraft_cam_model::Passes { leads: Some(l), ..p };
    assert_eq!(serde_json::from_value::<solidcraft_cam_model::Passes>(serde_json::to_value(&set).unwrap()).unwrap(), set);
}

#[test]
fn a_chamfer_saved_before_profile_and_cusp_reads_as_a_chamfer_and_a_radius_round_trips() {
    use solidcraft_cam_model::{DEFAULT_CHAMFER_CUSP, EdgeProfile};
    let old: Strategy = serde_json::from_str(r#"{"strategy":"chamfer2d","edges":["e1"],"width":0.5,"tip_offset":0.2}"#).unwrap();
    assert!(matches!(old, Strategy::Chamfer2d { profile: EdgeProfile::Chamfer, cusp, .. } if cusp == DEFAULT_CHAMFER_CUSP), "{old:?}");
    // Saved before Width meant the extra past a modelled chamfer (2026-12-22): read as before.
    assert!(matches!(old, Strategy::Chamfer2d { past_model: false, .. }), "{old:?}");
    let text = serde_json::to_string(&old).unwrap();
    assert!(!text.contains("profile") && text.contains("\"cusp\":0.0254"), "{text}");
    let round = Strategy::Chamfer2d {
        past_model: true,
        edges: vec!["e1".into()],
        width: 1.524,
        tip_offset: 0.0,
        leads: None,
        profile: EdgeProfile::Radius,
        cusp: 0.01,
        open_chain: false,
    };
    let text = serde_json::to_string(&round).unwrap();
    assert!(text.contains("\"profile\":\"radius\"") && text.contains("\"past_model\":true"), "{text}");
    assert_eq!(serde_json::from_str::<Strategy>(&text).unwrap(), round);
}

#[test]
fn a_thread_mill_saved_before_its_thread_fields_reads_with_their_defaults() {
    let json = r#"{"strategy":"thread_mill","holes":["h1"],"internal":true,"pitch":1.5}"#;
    let s: Strategy = serde_json::from_str(json).unwrap();
    assert_eq!(
        s,
        Strategy::ThreadMill {
            holes: vec!["h1".into()],
            internal: true,
            pitch: 1.5,
            thread: None,
            hand: ThreadHand::Right,
            starts: 1,
            major_diameter: None,
            thread_depth: None,
            top: None,
            bottom: None,
            teeth_per_step: None,
            radial_passes: 1,
            spring_pass: false,
            direction: ThreadDirection::Climb,
            feed_at: ThreadFeed::CuttingEdge,
        }
    );
}

#[test]
fn thread_mill_fields_round_trip() {
    let mut s = Strategy::ThreadMill {
        holes: vec!["h1".into()],
        internal: false,
        pitch: 1.0,
        thread: Some("M16xPh3P1.5-LH".into()),
        hand: ThreadHand::Left,
        starts: 2,
        major_diameter: Some(16.0),
        thread_depth: Some(0.92),
        top: Some(0.0),
        bottom: Some(-20.0),
        teeth_per_step: Some(3),
        radial_passes: 2,
        spring_pass: true,
        direction: ThreadDirection::Conventional,
        feed_at: ThreadFeed::ToolCenter,
    };
    let json = serde_json::to_string(&s).unwrap();
    assert!(json.contains(r#""hand":"left""#) && json.contains(r#""direction":"conventional""#), "{json}");
    assert!(json.contains(r#""feed_at":"tool_center""#), "{json}");
    assert_eq!(serde_json::from_str::<Strategy>(&json).unwrap(), s);
    // The cutting edge is what a file with no `feed_at` means, and is left out when written.
    let Strategy::ThreadMill { feed_at, .. } = &mut s else { unreachable!() };
    *feed_at = ThreadFeed::CuttingEdge;
    let json = serde_json::to_string(&s).unwrap();
    assert!(!json.contains("feed_at"), "{json}");
    assert_eq!(serde_json::from_str::<Strategy>(&json).unwrap(), s);
}

#[test]
fn a_tools_centre_cutting_reads_as_unknown_when_left_out_and_survives_a_round_trip() {
    let mut v = serde_json::json!({
        "id": "t1", "number": 1, "length_offset": 1, "diameter_offset": 1, "kind": "flat_end_mill",
        "description": "1/2 EM", "vendor": null, "product_id": null, "diameter": 12.7,
        "corner_radius": 0.0, "tip_angle": null, "flute_length": 25.0, "shoulder_length": 25.0,
        "body_length": 40.0, "overall_length": 75.0, "shaft_diameter": 12.7, "flutes": 3,
        "thread_pitch": null, "material": null, "coolant": "flood", "holder": null
    });
    let t: solidcraft_cam_model::Tool = serde_json::from_value(v.clone()).unwrap();
    assert_eq!(t.centre_cutting, None);
    v["centre_cutting"] = serde_json::json!(false);
    let t: solidcraft_cam_model::Tool = serde_json::from_value(v).unwrap();
    assert_eq!(t.centre_cutting, Some(false));
    let back: solidcraft_cam_model::Tool = serde_json::from_value(serde_json::to_value(&t).unwrap()).unwrap();
    assert_eq!(back.centre_cutting, Some(false));
}

#[test]
fn pocket_and_adaptive_rest_read_off_from_older_files_and_round_trip() {
    const PASSES: &str = r#""passes":{"top":0,"bottom":-5,"stepdown":2,"stepover":4,"radial_stock_to_leave":0,"axial_stock_to_leave":0,"clearance_height":15,"retract_height":5,"ramp_angle":null,"lead_radius":0}"#;
    let p: Strategy = serde_json::from_str(&format!(r#"{{"strategy":"pocket2d","faces":["f1"],{PASSES}}}"#)).unwrap();
    assert!(matches!(p, Strategy::Pocket2d { rest: false, .. }), "{p:?}");
    let a: Strategy =
        serde_json::from_str(&format!(r#"{{"strategy":"adaptive2d","faces":["f1"],{PASSES},"optimal_load":1.0,"rest":true}}"#)).unwrap();
    assert!(matches!(a, Strategy::Adaptive2d { rest: true, .. }), "{a:?}");
    assert_eq!(serde_json::from_str::<Strategy>(&serde_json::to_string(&a).unwrap()).unwrap(), a);
}

#[test]
fn contour_pass_counts_read_one_and_none_from_older_files_and_round_trip() {
    let old = r#"{"strategy":"contour2d","edges":["e1"],"side":"outside","passes":{"top":0.0,"bottom":-5.0,"stepdown":5.0,"stepover":1.0,"radial_stock_to_leave":0.0,"axial_stock_to_leave":0.0,"clearance_height":15.0,"retract_height":5.0,"ramp_angle":null,"lead_radius":0.0}}"#;
    let s: Strategy = serde_json::from_str(old).unwrap();
    assert!(matches!(s, Strategy::Contour2d { stepovers: 1, finish_passes: 0, finish_stepover, .. } if finish_stepover == 0.0), "{s:?}");
    let Strategy::Contour2d { edges, passes, side, .. } = s else { unreachable!() };
    let s = Strategy::Contour2d {
        edges,
        passes,
        side,
        stepovers: 3,
        finish_passes: 2,
        finish_stepover: 0.1,
        tabs: None,
        entry: None,
        open_chain: false,
        sides: vec![],
    };
    let back: Strategy = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
    assert_eq!(back, s);
}

#[test]
fn drill_tip_through_and_break_through_read_off_from_older_files_and_round_trip() {
    let old = r#"{"strategy":"drill","holes":["h1"],"cycle":{"cycle":"peck","peck":2.0}}"#;
    let s: Strategy = serde_json::from_str(old).unwrap();
    assert!(matches!(s, Strategy::Drill { tip_through: false, break_through, .. } if break_through == 0.0), "{s:?}");
    assert!(matches!(s, Strategy::Drill { to_stock_bottom: false, bottom_face: None, feed_height: None, .. }), "{s:?}");
    let text = serde_json::to_string(&s).unwrap();
    assert!(["feed_height", "to_stock_bottom", "bottom_face"].iter().all(|k| !text.contains(k)), "an older drill is written as it was: {text}");
    let s = Strategy::Drill {
        holes: vec!["h1".into()],
        cycle: DrillCycle::Drill { dwell_s: 0.0 },
        chamfer: None,
        tip_through: true,
        break_through: 0.5,
        to_stock_bottom: true,
        bottom_face: Some("Part::f7".into()),
        feed_height: Some(7.62),
    };
    let back: Strategy = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
    assert_eq!(back, s);
}

#[test]
fn contour_tabs_read_none_from_older_files_and_round_trip() {
    use solidcraft_cam_model::{TabPlacement, Tabs};
    let json = r#"{"strategy":"contour2d","edges":["e1"],"passes":{"top":0,"bottom":-5,"stepdown":1,"stepover":1,"radial_stock_to_leave":0,"axial_stock_to_leave":0,"clearance_height":15,"retract_height":5,"ramp_angle":null,"lead_radius":0},"side":"outside"}"#;
    let s: Strategy = serde_json::from_str(json).unwrap();
    assert!(matches!(s, Strategy::Contour2d { tabs: None, .. }), "{s:?}");
    // A tab with only its size reads 4 evenly spaced, ramped.
    let t: Tabs = serde_json::from_str(r#"{"width":6.35,"height":1.0}"#).unwrap();
    assert_eq!(t, Tabs { placement: TabPlacement::Even { count: 4 }, width: 6.35, height: 1.0, ramp: true });
    let picked = Tabs { placement: TabPlacement::At { points: vec![[1.0, 2.0, 0.0]] }, width: 3.0, height: 0.5, ramp: false };
    let back: Tabs = serde_json::from_value(serde_json::to_value(&picked).unwrap()).unwrap();
    assert_eq!(back, picked);
}

#[test]
fn a_contours_first_tabs_go_by_the_plate_and_its_outline() {
    use solidcraft_cam_model::{MAX_TABS, TabPlacement, Tabs};
    const IN: f64 = 25.4;
    let of = |plate: f64, outline: f64| {
        let t = Tabs::starting(plate * IN, outline * IN);
        let TabPlacement::Even { count } = t.placement else { panic!("{t:?}") };
        assert!(t.ramp && (t.width / IN - 0.25).abs() < 1e-12, "{t:?}");
        (count, (t.height / IN * 1e6).round() / 1e6)
    };
    assert_eq!(of(1.0, 48.0), (8, 0.1));
    // Never under the shop's 4 of .040.
    assert_eq!(of(0.25, 10.0), (4, 0.04));
    assert_eq!(of(0.0, 0.0), (4, 0.04));
    assert_eq!(of(f64::NAN, f64::INFINITY), (4, 0.04));
    // Never over .125, however thick the block: they are cleaned off by hand.
    assert_eq!(of(1.25, 48.0), (8, 0.125));
    assert_eq!(of(4.0, 48.0), (8, 0.125));
    assert_eq!(of(2.0, 1e6), (MAX_TABS, 0.125));
}

#[test]
fn passes_saved_before_height_refs_read_none_and_none_is_left_out_of_the_file() {
    use solidcraft_cam_model::Passes;
    let json = r#"{"top":0.0,"bottom":-3.0,"stepdown":1.0,"stepover":2.0,"radial_stock_to_leave":0.0,"axial_stock_to_leave":0.0,
                   "clearance_height":10.0,"retract_height":5.0,"ramp_angle":null,"lead_radius":0.0}"#;
    let p: Passes = serde_json::from_str(json).unwrap();
    assert_eq!(p.height_refs, None);
    assert!(!serde_json::to_string(&p).unwrap().contains("height_refs"));
}

#[test]
fn height_refs_round_trip_and_resolve_from_their_levels_top_first() {
    use solidcraft_cam_model::{HeightFrom as F, HeightLevels, HeightRef, HeightRefs, ResolvedHeights, UnresolvedHeight};
    let r = |from: F, offset: f64| HeightRef { from, offset, follows: false, lost_over_top: None };
    let refs = HeightRefs {
        top: r(F::StockTop, -0.5),
        bottom: r(F::Top, -6.0),
        clearance: r(F::Absolute, 50.0),
        retract: r(F::Face { face: "Part::f3".into() }, 2.0),
    };
    let json = serde_json::to_value(&refs).unwrap();
    assert_eq!(json["top"], serde_json::json!({"from": {"kind": "stock_top"}, "offset": -0.5}));
    assert_eq!(json["retract"]["from"], serde_json::json!({"kind": "face", "face": "Part::f3"}));
    assert_eq!(serde_json::from_value::<HeightRefs>(json).unwrap(), refs);

    let face = |f: &str| (f == "Part::f3").then_some(12.0);
    let jaw = || F::FixtureFace { fixture: "vise-2".into(), body: "Fixed jaw".into(), face: "f5".into() };
    let fixture = |from: &F| if *from == jaw() { Some(25.0) } else { Some(30.0) };
    let levels = HeightLevels {
        model_top: Some(20.0),
        model_bottom: Some(0.0),
        stock_top: Some(21.0),
        stock_bottom: Some(-1.0),
        fixture: &fixture,
        face: &face,
    };
    let last = ResolvedHeights { top: 9.0, bottom: 1.0, clearance: 8.0, retract: 7.0 };
    let found = ResolvedHeights { top: 20.5, bottom: 14.5, clearance: 50.0, retract: 14.0 };
    assert_eq!(refs.resolve(&levels, last), (found, vec![]));

    // A face that is gone, or a level that isn't known, names the height that keeps its last number;
    // the others go on, from that number where they are measured from it.
    let gone = |_: &str| None;
    let no_face = HeightLevels { face: &gone, ..levels };
    let lost = |height: &'static str, from: F| vec![UnresolvedHeight { height, from }];
    assert_eq!(refs.resolve(&no_face, last), (ResolvedHeights { retract: 7.0, ..found }, lost("retract", F::Face { face: "Part::f3".into() })));
    let no_stock = HeightLevels { stock_top: None, face: &face, ..no_face };
    assert_eq!(refs.resolve(&no_stock, last), (ResolvedHeights { top: 9.0, bottom: 3.0, ..found }, lost("top", F::StockTop)));

    let over_vise =
        HeightRefs { top: r(F::Absolute, 0.0), bottom: r(F::FixtureTop, 1.5), clearance: r(F::Absolute, 50.0), retract: r(F::Absolute, 40.0) };
    assert_eq!(serde_json::to_value(&over_vise).unwrap()["bottom"]["from"], serde_json::json!({"kind": "fixture_top"}));
    assert_eq!(over_vise.resolve(&no_stock, last).0.bottom, 31.5);
    let on_jaw = HeightRefs { bottom: r(jaw(), 0.5), ..over_vise.clone() };
    let json = serde_json::to_value(&on_jaw).unwrap();
    let named = serde_json::json!({"kind": "fixture_face", "fixture": "vise-2", "body": "Fixed jaw", "face": "f5"});
    assert_eq!(json["bottom"]["from"], named);
    assert_eq!(serde_json::from_value::<HeightRefs>(json).unwrap(), on_jaw);
    assert_eq!(on_jaw.resolve(&no_stock, last).0.bottom, 25.5);
    let none = |_: &F| None;
    let no_vise = HeightLevels { fixture: &none, ..no_stock };
    let (heights, gone) = over_vise.resolve(&no_vise, last);
    assert_eq!((heights.bottom, heights.retract, gone), (1.0, 40.0, lost("bottom", F::FixtureTop)));
}

#[test]
fn a_bore_and_a_trace_read_their_defaults_and_round_trip() {
    use solidcraft_cam_model::{CutDirection, TraceChamfer};
    const PASSES: &str = r#""passes":{"top":0.0,"bottom":-20.0,"stepdown":1.0,"stepover":0.5,"radial_stock_to_leave":0.2,
    "axial_stock_to_leave":0.2,"clearance_height":25.0,"retract_height":5.0,"ramp_angle":null,"lead_radius":1.0}"#;
    let b: Strategy = serde_json::from_str(&format!(r#"{{"strategy":"bore","holes":["part::f3"],{PASSES}}}"#)).unwrap();
    let Strategy::Bore { internal, pitch, radial_passes, finishing_passes, spring_pass, direction, .. } = &b else { panic!("{b:?}") };
    assert_eq!((*internal, *pitch, *radial_passes, *finishing_passes, *spring_pass, *direction), (true, None, None, 1, false, CutDirection::Climb));
    let json = serde_json::to_string(&b).unwrap();
    assert!(!json.contains("radial_passes"), "left out of the file when not set: {json}");
    assert_eq!(serde_json::from_str::<Strategy>(&json).unwrap(), b);
    let two: Strategy = serde_json::from_str(&json.replace(r#""pitch":null"#, r#""pitch":null,"radial_passes":2"#)).unwrap();
    assert!(matches!(two, Strategy::Bore { radial_passes: Some(2), .. }), "{two:?}");
    assert_eq!(serde_json::from_str::<Strategy>(&serde_json::to_string(&two).unwrap()).unwrap(), two);
    let t: Strategy =
        serde_json::from_str(&format!(r#"{{"strategy":"trace","curves":["sketch1::line2"],{PASSES},"chamfer":{{"width":0.5,"tip_offset":0.2}}}}"#))
            .unwrap();
    let Strategy::Trace { axial_offset, chamfer, .. } = &t else { panic!("{t:?}") };
    assert_eq!((*axial_offset, *chamfer), (0.0, Some(TraceChamfer { width: 0.5, tip_offset: 0.2 })));
    assert_eq!(serde_json::from_str::<Strategy>(&serde_json::to_string(&t).unwrap()).unwrap(), t);
}

#[test]
fn a_contour_entry_reads_none_from_older_files_and_is_left_out_when_none() {
    const PASSES: &str = r#""passes":{"top":0,"bottom":-5,"stepdown":5,"stepover":1,"radial_stock_to_leave":0,"axial_stock_to_leave":0,"clearance_height":15,"retract_height":5,"ramp_angle":null,"lead_radius":0}"#;
    let s: Strategy = serde_json::from_str(&format!(r#"{{"strategy":"contour2d","edges":["e1"],"side":"outside",{PASSES}}}"#)).unwrap();
    assert!(matches!(s, Strategy::Contour2d { entry: None, .. }), "{s:?}");
    assert!(!serde_json::to_string(&s).unwrap().contains("entry"));
    let Strategy::Contour2d { edges, passes, side, .. } = s else { unreachable!() };
    let picked = Strategy::Contour2d {
        edges,
        passes,
        side,
        stepovers: 1,
        finish_passes: 0,
        finish_stepover: 0.0,
        tabs: None,
        entry: Some([12.5, -3.0, 4.0]),
        open_chain: false,
        sides: vec![],
    };
    assert_eq!(serde_json::from_str::<Strategy>(&serde_json::to_string(&picked).unwrap()).unwrap(), picked);
}

#[test]
fn a_drill_saved_before_hole_chamfers_reads_with_none_and_a_chamfer_round_trips() {
    let old: Strategy = serde_json::from_str(r#"{"strategy":"drill","holes":["h1"],"cycle":{"cycle":"drill","dwell_s":0.0}}"#).unwrap();
    assert!(matches!(old, Strategy::Drill { chamfer: None, .. }));
    assert!(!serde_json::to_string(&old).unwrap().contains("chamfer"));
    for c in [solidcraft_cam_model::HoleChamfer::Width { width: 0.5 }, solidcraft_cam_model::HoleChamfer::TopDiameter { diameter: 7.0 }] {
        let s = Strategy::Drill {
            holes: vec!["h1".into()],
            cycle: solidcraft_cam_model::DrillCycle::Drill { dwell_s: 0.2 },
            chamfer: Some(c),
            tip_through: false,
            break_through: 0.0,
            to_stock_bottom: false,
            bottom_face: None,
            feed_height: None,
        };
        assert_eq!(serde_json::from_value::<Strategy>(serde_json::to_value(&s).unwrap()).unwrap(), s);
    }
    let w: Strategy =
        serde_json::from_str(r#"{"strategy":"drill","holes":["h1"],"cycle":{"cycle":"drill","dwell_s":0.0},"chamfer":{"by":"width","width":0.5}}"#)
            .unwrap();
    assert!(matches!(w, Strategy::Drill { chamfer: Some(solidcraft_cam_model::HoleChamfer::Width { .. }), .. }));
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
    }
}

/// A scribe operation names its curves by imported-curve references and is tagged `scribe`,
/// three-axis and in a tilted work plane alike.
#[test]
fn a_scribe_strategy_round_trips_under_its_own_tag() {
    let scribe = Strategy::Scribe { curves: vec!["3::SCRIBE-1".into(), "3::#910".into()], depth: 0.127, passes: passes() };
    let flat = OperationKind::ThreeAxis(scribe.clone());
    let json = serde_json::to_value(&flat).unwrap();
    assert_eq!((json["kind"].as_str(), json["strategy"].as_str()), (Some("three_axis"), Some("scribe")), "{json}");
    assert_eq!(json["curves"], serde_json::json!(["3::SCRIBE-1", "3::#910"]));
    assert_eq!(json["depth"], serde_json::json!(0.127));
    assert_eq!(serde_json::from_value::<OperationKind>(json).unwrap(), flat);
    let tilted = OperationKind::Positional { origin: [1.0, 2.0, 3.0], x_axis: [1.0, 0.0, 0.0], z_axis: [0.0, 0.6, 0.8], strategy: scribe };
    let json = serde_json::to_string(&tilted).unwrap();
    assert_eq!(serde_json::from_str::<OperationKind>(&json).unwrap(), tilted);
}

fn locked() -> solidcraft_cam_model::LockedToolpath {
    let h = "a".repeat(64);
    solidcraft_cam_model::LockedToolpath {
        moves: "locked/op1".into(),
        moves_hash: h.clone(),
        move_count: 12,
        bounds: [[-10.0, -5.0, -3.0], [10.0, 5.0, 25.0]],
        model: Some(solidcraft_cam_model::LockedModel { import: "import1".into(), hash: h.clone() }),
        comp_side: None,
        spindle_ccw: false,
        checked: None,
        source: "OP50 Z rough".into(),
        why: "its picked area isn't carried over".into(),
    }
}

#[test]
fn a_locked_toolpath_round_trips_under_every_operation_kind() {
    use solidcraft_cam_model::{MultiAxisStrategy, OperationKind};
    for kind in [
        OperationKind::ThreeAxis(Strategy::Locked(locked())),
        OperationKind::Positional { origin: [0.0; 3], x_axis: [1.0, 0.0, 0.0], z_axis: [0.0, 0.0, 1.0], strategy: Strategy::Locked(locked()) },
        OperationKind::MultiAxis(MultiAxisStrategy::Locked(locked())),
    ] {
        let v = serde_json::to_value(&kind).unwrap();
        assert_eq!(serde_json::from_value::<OperationKind>(v).unwrap(), kind);
    }
    let v = serde_json::to_value(Strategy::Locked(locked())).unwrap();
    assert_eq!(v["strategy"], "locked");
    assert_eq!(v["moves"], "locked/op1");
}

#[test]
fn a_locked_toolpath_without_its_optional_fields_reads_unchecked() {
    let json = format!(r#"{{"strategy":"locked","moves":"k","moves_hash":"{}","move_count":1,"bounds":[[0,0,0],[1,1,1]]}}"#, "b".repeat(64));
    let Strategy::Locked(l) = serde_json::from_str::<Strategy>(&json).unwrap() else { panic!("not locked") };
    assert_eq!((l.model, l.comp_side, l.spindle_ccw, l.checked, l.source.as_str()), (None, None, false, None, ""));
}

const PASSES: &str = r#""passes":{"top":0.0,"bottom":-20.0,"stepdown":1.0,"stepover":0.5,"radial_stock_to_leave":0.2,
    "axial_stock_to_leave":0.2,"clearance_height":25.0,"retract_height":5.0,"ramp_angle":null,"lead_radius":1.0}"#;

#[test]
fn a_3d_strategy_without_tolerance_boundary_or_direction_reads_the_defaults() {
    let rough: Strategy = serde_json::from_str(&format!(r#"{{"strategy":"adaptive3d","faces":[],{PASSES},"optimal_load":1.0}}"#)).unwrap();
    let Strategy::Adaptive3d { tolerance, boundary, rest, .. } = rough else { panic!("{rough:?}") };
    assert_eq!((tolerance, boundary), (0.1016, Boundary3d::Stock), "0.004 in to rough (George, 2026-12-05)");
    let part: Strategy =
        serde_json::from_str(&format!(r#"{{"strategy":"adaptive3d","faces":[],{PASSES},"optimal_load":1.0,"boundary":{{"boundary":"part"}}}}"#))
            .unwrap();
    assert!(matches!(part, Strategy::Adaptive3d { boundary: Boundary3d::Part, .. }), "{part:?}");
    assert_eq!(serde_json::from_str::<Strategy>(&serde_json::to_string(&part).unwrap()).unwrap(), part);
    assert!(!rest, "a saved operation without the switch clears everything, as it did when saved");
    let rest: Strategy = serde_json::from_str(&format!(r#"{{"strategy":"adaptive3d","faces":[],{PASSES},"optimal_load":1.0,"rest":true}}"#)).unwrap();
    assert!(matches!(rest, Strategy::Adaptive3d { rest: true, .. }));
    assert_eq!(serde_json::from_str::<Strategy>(&serde_json::to_string(&rest).unwrap()).unwrap(), rest);
    let finish: Strategy = serde_json::from_str(&format!(r#"{{"strategy":"parallel3d","faces":["f1"],{PASSES},"angle":0.5}}"#)).unwrap();
    let Strategy::Parallel3d { tolerance, direction, .. } = finish else { panic!("{finish:?}") };
    assert_eq!((tolerance, direction), (0.01016, CutDirection::Climb), "0.0004 in to finish (George, 2026-12-05)");
}

#[test]
fn a_3d_strategy_saved_before_riding_over_holes_goes_down_as_it_did_and_writes_no_new_key() {
    for kind in [r#""adaptive3d","optimal_load":1.0"#, r#""parallel3d","angle":0.5"#, r#""steep_shallow3d","slope":0.7"#] {
        let read = |more: &str| serde_json::from_str::<Strategy>(&format!(r#"{{"strategy":{kind},"faces":[],{PASSES}{more}}}"#)).unwrap();
        let over = |s: &Strategy| match s {
            Strategy::Adaptive3d { cap_openings, cover_undrilled, .. }
            | Strategy::Parallel3d { cap_openings, cover_undrilled, .. }
            | Strategy::SteepShallow3d { cap_openings, cover_undrilled, .. } => (*cap_openings, *cover_undrilled),
            other => panic!("{other:?}"),
        };
        let old = read("");
        assert_eq!(over(&old), (None, false), "{kind}");
        let written = serde_json::to_string(&old).unwrap();
        assert!(!written.contains("cap_openings") && !written.contains("cover_undrilled"), "{written}");
        let new = read(r#","cap_openings":25.4,"cover_undrilled":true"#);
        assert_eq!(over(&new), (Some(25.4), true), "{kind}");
        assert_eq!(serde_json::from_str::<Strategy>(&serde_json::to_string(&new).unwrap()).unwrap(), new);
    }
}

#[test]
fn passes_and_the_steep_slope_have_no_default() {
    assert!(serde_json::from_str::<Strategy>(r#"{"strategy":"pencil3d","faces":[]}"#).is_err());
    assert!(serde_json::from_str::<Strategy>(&format!(r#"{{"strategy":"steep_shallow3d","faces":[],{PASSES}}}"#)).is_err());
    let Strategy::SteepShallow3d { edge_band, .. } =
        serde_json::from_str(&format!(r#"{{"strategy":"steep_shallow3d","faces":[],{PASSES},"slope":0.5}}"#)).unwrap()
    else {
        unreachable!()
    };
    assert_eq!(edge_band, 0.0, "saved before it existed: parallel only, as before");
}

#[test]
fn steep_and_shallow_cusp_overlap_and_angle_round_trip() {
    let s: Strategy = serde_json::from_str(&format!(
        r#"{{"strategy":"steep_shallow3d","faces":[],{PASSES},"slope":0.7,"cusp":0.005,"overlap":0.25,"shallow_angle":0.785,"edge_band":0.3}}"#
    ))
    .unwrap();
    let Strategy::SteepShallow3d { cusp, overlap, shallow_angle, .. } = &s else { panic!("{s:?}") };
    assert_eq!((*cusp, *overlap, *shallow_angle), (Some(0.005), Some(0.25), Some(0.785)));
    assert!(matches!(s, Strategy::SteepShallow3d { edge_band, .. } if edge_band == 0.3));
    assert_eq!(serde_json::from_str::<Strategy>(&serde_json::to_string(&s).unwrap()).unwrap(), s);
    let old: Strategy = serde_json::from_str(&format!(r#"{{"strategy":"steep_shallow3d","faces":[],{PASSES},"slope":0.7}}"#)).unwrap();
    assert!(matches!(old, Strategy::SteepShallow3d { cusp: None, overlap: None, shallow_angle: None, .. }), "saved before they existed");
}

#[test]
fn a_region_boundary_and_direction_round_trip() {
    let s: Strategy = serde_json::from_str(&format!(
        r#"{{"strategy":"steep_shallow3d","faces":[],{PASSES},"slope":0.7,"direction":"both",
            "boundary":{{"boundary":"region","loops":[[[0.0,0.0],[10.0,0.0],[10.0,10.0]]]}}}}"#
    ))
    .unwrap();
    let Strategy::SteepShallow3d { boundary, direction, slope, .. } = &s else { panic!("{s:?}") };
    assert_eq!(boundary, &Boundary3d::Region { loops: vec![vec![[0.0, 0.0], [10.0, 0.0], [10.0, 10.0]]] });
    assert_eq!((*direction, *slope), (CutDirection::Both, 0.7));
    let json = serde_json::to_string(&s).unwrap();
    assert_eq!(serde_json::from_str::<Strategy>(&json).unwrap(), s);
}

#[test]
fn surface_groups_read_with_their_role_and_default_to_none() {
    use solidcraft_cam_model::{SurfaceGroup, SurfaceRole};
    let s: Strategy = serde_json::from_str(&format!(
        r#"{{"strategy":"pencil3d","faces":[],{PASSES},"surfaces":[
            {{"faces":["part::f7"],"role":{{"role":"avoid","clearance":0.5}}}},
            {{"faces":["cap::f1"],"role":{{"role":"ride","offset":0.0}}}},
            {{"faces":["part::f2"],"role":{{"role":"cut","radial_stock_to_leave":0.1,"axial_stock_to_leave":0.05}}}}]}}"#
    ))
    .unwrap();
    let Strategy::Pencil3d { surfaces, .. } = &s else { panic!("{s:?}") };
    assert_eq!(surfaces[0], SurfaceGroup { faces: vec!["part::f7".into()], role: SurfaceRole::Avoid { clearance: 0.5 } });
    assert_eq!(surfaces[1].role, SurfaceRole::Ride { offset: 0.0 });
    assert_eq!(serde_json::from_str::<Strategy>(&serde_json::to_string(&s).unwrap()).unwrap(), s);
    let plain: Strategy = serde_json::from_str(&format!(r#"{{"strategy":"pencil3d","faces":[],{PASSES}}}"#)).unwrap();
    assert!(matches!(plain, Strategy::Pencil3d { ref surfaces, .. } if surfaces.is_empty()));
}

fn library_tool() -> solidcraft_cam_model::Tool {
    serde_json::from_value(serde_json::json!({
        "id": "lib-em-500", "number": 7, "length_offset": 7, "diameter_offset": 7, "kind": "flat_end_mill",
        "description": "EM .5", "vendor": null, "product_id": null, "diameter": 12.7,
        "corner_radius": 0.0, "tip_angle": null, "flute_length": 25.0, "shoulder_length": 25.0,
        "body_length": 40.0, "overall_length": 75.0, "shaft_diameter": 12.7, "flutes": 3,
        "thread_pitch": null, "material": null, "coolant": "flood", "holder": null
    }))
    .unwrap()
}

#[test]
fn a_tool_saved_before_links_reads_unlinked_and_an_unlinked_tool_writes_no_source() {
    let t = library_tool();
    assert_eq!(t.source, None);
    let v = serde_json::to_value(&t).unwrap();
    assert!(v.get("source").is_none(), "{v}");
    assert!(t.drift(Some(&t)).is_empty(), "an unlinked tool has nothing to compare");
}

/// George (2026-12-09): job tools stay linked to the library tool they came from; a change on
/// either side is shown, never carried over by itself.
#[test]
fn a_linked_tool_tells_a_job_change_from_a_master_change() {
    use solidcraft_cam_model::Tool;
    let master = library_tool();
    let mut job = Tool::linked_copy(&master, "Shop end mills");
    let src = job.source.clone().unwrap();
    assert_eq!((src.library.as_str(), src.tool.as_str(), src.synced.source.clone()), ("Shop end mills", "lib-em-500", None));
    let back: Tool = serde_json::from_value(serde_json::to_value(&job).unwrap()).unwrap();
    assert_eq!(back, job, "the link survives a round trip");

    // Where it sits in the job is the job's own: a new T number is no difference.
    job.number = 12;
    job.length_offset = 12;
    assert!(job.drift(Some(&master)).is_empty());

    // A stick-out change in the job, a diameter change in the master.
    job.body_length = 30.0;
    let mut newer = master.clone();
    newer.diameter = 12.0;
    let d = job.drift(Some(&newer));
    assert_eq!((d.job.clone(), d.master.clone(), d.master_gone), (vec!["body_length".to_string()], vec!["diameter".to_string()], false));
    assert!(d.both().is_empty());

    // Both changed the stick-out: sending the job's would overwrite the master's.
    newer.body_length = 35.0;
    assert_eq!(job.drift(Some(&newer)).both(), vec!["body_length".to_string()]);

    // A shaft section added in the library (a flare above the neck) is a master change.
    let mut flared = master.clone();
    flared.shaft = vec![solidcraft_cam_model::HolderSegment { height: 1.6, lower_diameter: 3.9, upper_diameter: 6.35 }];
    let mut plain = Tool::linked_copy(&master, "Shop end mills");
    plain.number = 12;
    assert_eq!(plain.drift(Some(&flared)).master, vec!["shaft".to_string()]);

    // The master tool is gone from its library.
    let gone = job.drift(None);
    assert!(gone.master_gone && gone.job == vec!["body_length".to_string()]);
}

/// A dovetail flanks operation carries its own tenon and place, round trips under its own tag,
/// and reads its optional settings' defaults when they are left out.
#[test]
fn a_dovetail_flanks_strategy_round_trips_and_reads_its_defaults() {
    use solidcraft_cam_model::{CutDirection, StockAxis, Tenon};
    let tenon = Tenon { width: 25.4, height: 2.032, angle: std::f64::consts::FRAC_PI_4, along: StockAxis::X };
    let flanks = Strategy::DovetailFlanks {
        tenon,
        at: [0.0, 0.0, -2.032],
        radial_stock: 0.1,
        axial_stock: 0.0,
        radial_passes: 2,
        stepover: 0.5,
        direction: CutDirection::Conventional,
        passes: passes(),
    };
    let flat = OperationKind::ThreeAxis(flanks.clone());
    let json = serde_json::to_value(&flat).unwrap();
    assert_eq!(json["strategy"].as_str(), Some("dovetail_flanks"), "{json}");
    assert_eq!(json["tenon"]["along"], "x");
    assert_eq!(serde_json::from_value::<OperationKind>(json.clone()).unwrap(), flat);
    let mut bare = json;
    for k in ["radial_stock", "axial_stock", "radial_passes", "stepover", "direction"] {
        bare.as_object_mut().unwrap().remove(k);
    }
    let OperationKind::ThreeAxis(Strategy::DovetailFlanks { radial_stock, axial_stock, radial_passes, stepover, direction, .. }) =
        serde_json::from_value::<OperationKind>(bare).unwrap()
    else {
        panic!("not a dovetail flanks operation");
    };
    assert_eq!((radial_stock, axial_stock, radial_passes, stepover, direction), (0.0, 0.0, 1, 0.0, CutDirection::Climb));
}

#[test]
fn a_flow_reads_its_defaults_and_round_trips() {
    let s: Strategy = serde_json::from_str(&format!(r#"{{"strategy":"flow3d","faces":["part::f3"],{PASSES}}}"#)).unwrap();
    let Strategy::Flow3d { along, cusp, tolerance, direction, surfaces, .. } = &s else { panic!("{s:?}") };
    assert_eq!((*along, *cusp, *tolerance, *direction), (FlowLines::Longer, None, 0.01016, CutDirection::Climb));
    assert!(surfaces.is_empty());
    let s: Strategy =
        serde_json::from_str(&format!(r#"{{"strategy":"flow3d","faces":["part::f3"],{PASSES},"along":"v","cusp":0.005,"direction":"both"}}"#))
            .unwrap();
    assert!(matches!(s, Strategy::Flow3d { along: FlowLines::V, cusp: Some(0.005), direction: CutDirection::Both, .. }), "{s:?}");
    assert_eq!(serde_json::from_str::<Strategy>(&serde_json::to_string(&s).unwrap()).unwrap(), s);
}

#[test]
fn a_contour_saves_open_chain_only_when_set() {
    let json = r#"{"kind":"three_axis","strategy":"contour2d","edges":["Part::E1"],"passes":{"top":10.0,"bottom":0.0,"stepdown":2.0,"stepover":1.0,"radial_stock_to_leave":0.0,"axial_stock_to_leave":0.0,"clearance_height":25.0,"retract_height":15.0,"ramp_angle":null,"lead_radius":0.0},"side":"outside"}"#;
    let old: OperationKind = serde_json::from_str(json).unwrap();
    let OperationKind::ThreeAxis(Strategy::Contour2d { open_chain, .. }) = &old else { panic!("{old:?}") };
    assert!(!open_chain, "an older file cuts the whole loop");
    assert!(!serde_json::to_string(&old).unwrap().contains("open_chain"));
    let mut open = old.clone();
    if let OperationKind::ThreeAxis(Strategy::Contour2d { open_chain, .. }) = &mut open {
        *open_chain = true;
    }
    let text = serde_json::to_string(&open).unwrap();
    assert!(text.contains("\"open_chain\":true"), "{text}");
    assert_eq!(serde_json::from_str::<OperationKind>(&text).unwrap(), open);
}

/// The one rule for how a post takes a toolpath (Verify Vera on #631): Simulate's check and
/// playback ask it as the post does.
#[test]
fn a_toolpath_cuts_is_typed_or_is_left_out_by_one_rule() {
    use solidcraft_cam_model::{Coolant, ManualAction, Move, MoveKind, MoveRole, PostLeftOut, Toolpath, post_slot};
    let tools = [library_tool()];
    let at = |kind: MoveKind| Move { kind, to: [0.0; 3], axis: [0.0, 0.0, 1.0], feed: 100.0, role: MoveRole::Cut };
    let path = |tool: &str, moves: Vec<Move>| Toolpath {
        operation: "op".into(),
        tool: tool.into(),
        spindle_rpm: 1000.0,
        coolant: Coolant::Flood,
        work_plane: None,
        moves,
        findings: Vec::new(),
        control_profile: None,
    };
    let section = || at(MoveKind::Section { name: "finish".into(), finishing: true });
    let cut = path("lib-em-500", vec![section(), at(MoveKind::Linear)]);
    assert_eq!(post_slot(&cut, &tools).map(|t| t.map(|t| t.id.as_str())), Ok(Some("lib-em-500")));
    assert_eq!(post_slot(&path("gone", vec![at(MoveKind::Linear)]), &tools).err(), Some(PostLeftOut::ToolMissing));
    assert_eq!(post_slot(&path("lib-em-500", vec![section()]), &tools).err(), Some(PostLeftOut::NoMoves));
    // A Manual NC entry has no tool: typed where it stands.
    let stop = path("", vec![at(MoveKind::Manual { action: ManualAction::OptionalStop })]);
    assert_eq!(post_slot(&stop, &tools), Ok(None));
}

/// The cutter's diameter sets both ends of a facing pass (George, 2026-12-23): a 2 in face mill's
/// edge runs .2 in past the stock on a .2 in arc.
#[test]
fn a_faces_ends_are_shares_of_the_cutter() {
    use solidcraft_cam_model::FaceEnds;
    const IN: f64 = 25.4;
    for (d, extension, arc) in [(2.0, 1.2, 0.2), (0.75, 0.45, 0.075)] {
        let ends = FaceEnds::for_tool(d * IN);
        assert!((ends.extension - extension * IN).abs() < 1e-9 && (ends.arc_radius - arc * IN).abs() < 1e-9, "{ends:?}");
    }
    for bad in [0.0, -1.0, f64::NAN, f64::INFINITY] {
        assert_eq!(FaceEnds::for_tool(bad), FaceEnds { extension: 0.0, arc_radius: 0.0 });
    }
}

/// Another tool on a facing with ends of its own keeps their shares of the diameter (Verify Vera).
#[test]
fn a_faces_own_ends_follow_the_diameter_when_the_tool_changes() {
    use solidcraft_cam_model::FaceEnds;
    const IN: f64 = 25.4;
    let saved = FaceEnds { extension: 2.1 * IN, arc_radius: 0.6 * IN };
    let bigger = saved.for_another_tool(3.0 * IN, 4.0 * IN);
    assert!((bigger.extension - 2.8 * IN).abs() < 1e-9 && (bigger.arc_radius - 0.8 * IN).abs() < 1e-9, "{bigger:?}");
    let back = bigger.for_another_tool(4.0 * IN, 3.0 * IN);
    assert!((back.extension - saved.extension).abs() < 1e-9 && (back.arc_radius - saved.arc_radius).abs() < 1e-9, "{back:?}");
    let (three, four) = (FaceEnds::for_tool(3.0 * IN).for_another_tool(3.0 * IN, 4.0 * IN), FaceEnds::for_tool(4.0 * IN));
    assert!((three.extension - four.extension).abs() < 1e-9 && (three.arc_radius - four.arc_radius).abs() < 1e-9);
    for (old, new) in [(0.0, 10.0), (10.0, f64::NAN), (f64::INFINITY, 10.0), (10.0, 10.0)] {
        assert_eq!(saved.for_another_tool(old, new), saved, "{old} {new}");
    }
}
