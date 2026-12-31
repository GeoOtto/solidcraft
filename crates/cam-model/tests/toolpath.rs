//! How a toolpath's findings are written and read.

use solidcraft_cam_model::{Coolant, Finding, FindingKind, Level, Toolpath};

fn path(findings: Vec<Finding>) -> Toolpath {
    Toolpath {
        operation: "op".into(),
        tool: "t".into(),
        spindle_rpm: 1000.0,
        coolant: Coolant::Flood,
        work_plane: None,
        moves: vec![],
        findings,
        control_profile: None,
    }
}

#[test]
fn a_toolpath_written_before_findings_reads_with_none() {
    let json = r#"{"operation":"op","tool":"t","spindle_rpm":1000.0,"coolant":"flood","work_plane":null,"moves":[]}"#;
    let t: Toolpath = serde_json::from_str(json).unwrap();
    assert_eq!(t, path(vec![]));
}

#[test]
fn findings_round_trip_with_their_kind_beside_the_point() {
    let t = path(vec![
        Finding { at: [1.0, 2.0, -3.0], kind: FindingKind::CornerEngagement { angle: 1.5, area: 2.0, bound_area: 2.5, limit: Some(1.0) } },
        Finding {
            at: [0.0, 0.0, -3.0],
            kind: FindingKind::EngagementOverLimit { angle: 1.2, limit: 0.6, length: 4.0, mean: None, load: None, spots: 1, longest: 0.0 },
        },
        Finding { at: [5.0, 5.0, -3.0], kind: FindingKind::Unreached },
        Finding { at: [5.0, 6.0, -3.0], kind: FindingKind::NoEntry { helix_diameter: 12.0 } },
        Finding { at: [5.0, 7.0, 0.0], kind: FindingKind::TooNarrow { needs: 0.4 } },
        Finding { at: [5.0, 8.0, -9.0], kind: FindingKind::HolderLimited { lift: 3.5 } },
    ]);
    let json = serde_json::to_string(&t).unwrap();
    assert!(json.contains(r#""at":[1.0,2.0,-3.0],"kind":"corner_engagement","angle":1.5"#), "{json}");
    assert!(json.contains(r#"{"at":[5.0,5.0,-3.0],"kind":"unreached"}"#), "{json}");
    assert!(json.contains(r#"{"at":[5.0,8.0,-9.0],"kind":"holder_limited","lift":3.5}"#), "{json}");
    assert_eq!(serde_json::from_str::<Toolpath>(&json).unwrap(), t);
}

#[test]
fn a_finding_of_a_kind_this_build_does_not_know_is_kept() {
    let json = r#"{"operation":"op","tool":"t","spindle_rpm":1000.0,"coolant":"flood","work_plane":null,"moves":[],
        "findings":[{"at":[4.0,5.0,6.0],"kind":"something_new","detail":7}]}"#;
    let t: Toolpath = serde_json::from_str(json).unwrap();
    assert_eq!(t.findings, vec![Finding { at: [4.0, 5.0, 6.0], kind: FindingKind::Other }]);
}

mod compensation {
    use solidcraft_cam_model::{CompSide, CompSpan, Move, MoveKind, Toolpath, check_control_profile, compensation_spans};

    fn mv(kind: MoveKind) -> Move {
        Move { kind, to: [0.0; 3], axis: [0.0, 0.0, 1.0], feed: 100.0, role: Default::default() }
    }
    fn on(side: CompSide) -> Move {
        mv(MoveKind::Compensation { side: Some(side) })
    }
    fn off() -> Move {
        mv(MoveKind::Compensation { side: None })
    }
    fn line() -> Move {
        mv(MoveKind::Linear)
    }
    fn rapid() -> Move {
        mv(MoveKind::Rapid)
    }
    fn arc() -> Move {
        mv(MoveKind::Arc { center: [0.0; 3], normal: [0.0, 0.0, 1.0], ccw: true })
    }

    #[test]
    fn a_well_placed_span_is_found_by_its_lead_in_and_lead_out() {
        let moves = vec![rapid(), on(CompSide::Left), line(), line(), arc(), off(), line(), rapid()];
        assert_eq!(compensation_spans(&moves), Ok(vec![CompSpan { side: CompSide::Left, lead_in: 2, lead_out: 6 }]));
        assert_eq!(compensation_spans(&[rapid(), line()]), Ok(vec![]));
    }

    #[test]
    fn markers_out_of_place_are_refused() {
        let refused = |moves: Vec<Move>| compensation_spans(&moves).is_err();
        assert!(refused(vec![on(CompSide::Left), arc(), off(), line()]), "comp must turn on on a line");
        assert!(refused(vec![on(CompSide::Left), line(), off(), arc()]), "comp must turn off on a line");
        assert!(refused(vec![on(CompSide::Left), line(), off()]), "a lead-out marker with nothing after it");
        assert!(refused(vec![on(CompSide::Left), line(), line()]), "ends with comp on");
        assert!(refused(vec![off(), line()]), "off where it was not on");
        assert!(refused(vec![on(CompSide::Left), line(), on(CompSide::Right), line()]), "on twice");
        assert!(refused(vec![on(CompSide::Left), line(), rapid(), off(), line()]), "a rapid inside");
        let cycle = mv(MoveKind::Cycle { cycle: solidcraft_cam_model::DrillCycle::Drill { dwell_s: 0.0 }, depth: 1.0, retract: 1.0 });
        assert!(refused(vec![on(CompSide::Left), line(), cycle, off(), line()]), "a cycle inside");
        // A probe move inside a span: that toolpath is refused (its operation left out at Post).
        assert!(refused(vec![on(CompSide::Left), line(), mv(MoveKind::ProbeMove), off(), line()]), "a protected probe move inside");
        assert!(compensation_spans(&[rapid(), mv(MoveKind::ProbeMove), rapid()]).is_ok(), "probe moves outside any span are not this check's");
    }

    #[test]
    fn a_control_profile_matches_its_moves_one_for_one() {
        let moves = vec![rapid(), on(CompSide::Left), line(), arc(), off(), line()];
        assert_eq!(check_control_profile(&moves, &moves), Ok(()));
        let mut right = moves.clone();
        right[1] = on(CompSide::Right);
        assert!(check_control_profile(&moves, &right).is_err(), "a different side");
        assert!(check_control_profile(&moves, &moves[..5]).is_err(), "a different count");
        let mut kind = moves.clone();
        kind[3] = line();
        assert!(check_control_profile(&moves, &kind).is_err(), "a different kind");
    }

    #[test]
    fn markers_and_control_profile_round_trip_and_older_files_read() {
        let t = Toolpath {
            operation: "op".into(),
            tool: "t".into(),
            spindle_rpm: 1000.0,
            coolant: solidcraft_cam_model::Coolant::Flood,
            work_plane: None,
            moves: vec![on(CompSide::Left), line(), off(), line()],
            findings: vec![],
            control_profile: Some(vec![on(CompSide::Left), line(), off(), line()]),
        };
        let json = serde_json::to_string(&t).unwrap();
        assert!(json.contains(r#""kind":"compensation","side":"left""#), "{json}");
        assert!(json.contains(r#""kind":"compensation","side":null"#), "{json}");
        assert_eq!(serde_json::from_str::<Toolpath>(&json).unwrap(), t);
        assert!(MoveKind::Compensation { side: None }.is_marker() && !MoveKind::Linear.is_marker());
    }
}

#[test]
fn air_through_the_tool_is_saved_as_air_through_tool() {
    assert_eq!(serde_json::to_string(&Coolant::AirThroughTool).unwrap(), r#""air_through_tool""#);
    assert_eq!(serde_json::from_str::<Coolant>(r#""air_through_tool""#).unwrap(), Coolant::AirThroughTool);
    // The older choices keep their names.
    assert_eq!(serde_json::from_str::<Coolant>(r#""air""#).unwrap(), Coolant::Air);
}

#[test]
fn a_note_finding_carries_its_sentence_and_lengths_and_round_trips() {
    use solidcraft_cam_model::note_text;
    let f = Finding { at: [1.0, 2.0, 3.0], kind: FindingKind::note("Goes {} deeper than the hole is modeled", &[3.81]) };
    let json = serde_json::to_string(&f).unwrap();
    assert_eq!(json, r#"{"at":[1.0,2.0,3.0],"kind":"note","text":"Goes {} deeper than the hole is modeled","lengths":[3.81]}"#);
    assert_eq!(serde_json::from_str::<Finding>(&json).unwrap(), f);
    let inch = |mm: f64| format!("{:.4}\"", mm / 25.4);
    let FindingKind::Note { text, lengths } = &f.kind else { unreachable!() };
    assert_eq!(note_text(text, lengths, inch), "Goes 0.1500\" deeper than the hole is modeled");
    // A note with no lengths reads as before, and a missing or extra length is never dropped.
    let plain: Finding = serde_json::from_str(r#"{"at":[0.0,0.0,0.0],"kind":"note","text":"Nothing to face"}"#).unwrap();
    assert_eq!(plain.kind, FindingKind::note("Nothing to face", &[]));
    assert_eq!(note_text("{} and {}", &[25.4], inch), "1.0000\" and ?");
    assert_eq!(note_text("Left", &[25.4], inch), "Left (1.0000\")");
}

#[test]
fn fixture_findings_name_the_fixture_and_round_trip() {
    let blocked = Finding { at: [1.0, 2.0, -3.0], kind: FindingKind::FixtureBlocked { fixture: "vise".into(), length: 12.5 } };
    let json = serde_json::to_string(&blocked).unwrap();
    assert_eq!(json, r#"{"at":[1.0,2.0,-3.0],"kind":"fixture_blocked","fixture":"vise","length":12.5}"#);
    assert_eq!(serde_json::from_str::<Finding>(&json).unwrap(), blocked);
    let unchecked = Finding { at: [0.0; 3], kind: FindingKind::FixtureUnchecked { fixture: "clamp".into(), reason: "its model is missing".into() } };
    let json = serde_json::to_string(&unchecked).unwrap();
    assert_eq!(json, r#"{"at":[0.0,0.0,0.0],"kind":"fixture_unchecked","fixture":"clamp","reason":"its model is missing"}"#);
    assert_eq!(serde_json::from_str::<Finding>(&json).unwrap(), unchecked);
}

#[test]
fn only_kinds_that_leave_something_unchecked_or_undone_hold_the_post() {
    use solidcraft_cam_model::SkipReason;
    let holds = [
        FindingKind::FixtureUnchecked { fixture: "clamp".into(), reason: "its model is missing".into() },
        FindingKind::EditSkipped { edit: "e1".into(), why: SkipReason::PassNotFound },
        FindingKind::HeightUnresolved { height: "top".into(), why: "the picked face is gone".into() },
        // A changed engraved mark is a wrong part (George's card, 2026-12-07: "Hold at Post").
        FindingKind::EngraveCharsLeftOut { cut: "A-123".into(), left_out: vec![solidcraft_cam_model::LeftOutChar { place: 5, character: '\\' }] },
        FindingKind::ZeroPicksMoved { by: 0.5, why: String::new() },
        FindingKind::ZeroPicksMoved { by: 0.0, why: "fixture vise-1 is no longer in the setup".into() },
        FindingKind::StockChangeBroken { setup: "OP50".into(), change: "Filled 0.800 in hole".into() },
        FindingKind::LockedNotChecked,
        FindingKind::LockedModelChanged { import: "import1".into() },
        FindingKind::LockedMovesMissing,
        // The whole operation cut nothing (Verify Vera on #324).
        FindingKind::NotMade { why: "Nothing to cut: nothing is picked".into(), lengths: Vec::new() },
        // A pick left out: the hole, face or edge named was not cut (Verify Vera on #283).
        FindingKind::PickLeftOut { pick: "Part::Edge4".into(), why: "it is not round".into() },
        FindingKind::LockedHolderUnproved { reason: "no holder given".into() },
        // The operation cuts nothing at all, with no lengths in its words.
        FindingKind::NotMade { why: "its tool \"T9\" is not in the program".into(), lengths: Vec::new() },
        // Rebuilt from an imported job: nothing yet says it cuts what the source cut.
        FindingKind::ImportGap { text: "2 of 5 picked edges are not on this model".into() },
        FindingKind::ImportNotCompared,
        FindingKind::ImportOriginalActive { original: "EM .5 Pocket (SurfCAM original)".into() },
        FindingKind::ImportCutsDeeper { by: 0.2, cell: 0.05, at_least: false },
        FindingKind::ImportLeavesMore { by: 0.2, cell: 0.05, at_least: true },
        // On a grid over .020 in; a finer one is a plain warning.
        FindingKind::ImportCompareCoarse { cell: 0.51 },
        // Raw stock over the part cut with the first pass.
        FindingKind::DeepFirstCut { over: 12.7, depth: 19.05 },
        // Later operations trust the offset this cycle would have checked.
        FindingKind::ProbeCycleLeftOut {
            cycle: solidcraft_cam_model::ProbeKind::SurfaceZ,
            feature: "Body1::Face3".into(),
            why: solidcraft_cam_model::ProbeLeftOut::Collision,
        },
        // The line is not marked on the part.
        FindingKind::ScribeLineLeftOut { line: "3::NOT-THERE".into(), why: "it is no longer in the design".into() },
        // A core cut round in solid can come loose (Verify Vera, 2026-12-23).
        FindingKind::CoreLeft { diameter: 1.4757, loose: true },
        // Another part body stood in the way: red (Iggy, 2026-12-22).
        FindingKind::PartBlocked { body: "corner".into(), length: 12.0 },
        FindingKind::DrillsIntoFixture { fixture: "parallel".into(), depth: 1.4 },
        FindingKind::DrillsIntoPart { body: "rib".into(), depth: 1.4 },
        FindingKind::WiderThanHole { tool: 50.0, hole: 8.0, drill: false, cut: true },
        // Ops before it measure or cut the part unturned (Verify Vera on #330).
        FindingKind::AngleProbeNotFirst { before: "Probe Z".into() },
        FindingKind::Other,
    ];
    for k in &holds {
        assert!(k.holds_post() && k.level() == Level::Red, "{k:?} holds");
    }
    let warns = [
        FindingKind::CornerEngagement { angle: 1.5, area: 2.0, bound_area: 2.5, limit: Some(1.0) },
        FindingKind::EngagementOverLimit { angle: 1.2, limit: 0.6, length: 4.0, mean: None, load: None, spots: 1, longest: 0.0 },
        FindingKind::NoEntry { helix_diameter: 12.0 },
        FindingKind::Unreached,
        FindingKind::TooNarrow { needs: 0.4 },
        FindingKind::EditLeftUncut { edit: "e1".into(), length: 3.0 },
        FindingKind::note("Goes {} deeper than the hole is modeled", &[3.81]),
        FindingKind::FixtureBlocked { fixture: "clamp".into(), length: 0.0 },
        FindingKind::ManualPassThrough { lines: 1, moves: false },
        // Typed lines never hold, even ones that can move the machine (George's card 2026-12-08).
        FindingKind::ManualPassThrough { lines: 2, moves: true },
    ];
    for k in &warns {
        assert!(!k.holds_post() && k.level() != Level::Red, "{k:?} posts with a warning");
    }
    // A finding read from a newer file holds: nothing says it is safe.
    let json = r#"{"operation":"op","tool":"t","spindle_rpm":1000.0,"coolant":"flood","work_plane":null,"moves":[],
        "findings":[{"at":[0.0,0.0,0.0],"kind":"something_new"}]}"#;
    let t: Toolpath = serde_json::from_str(json).unwrap();
    assert!(t.findings[0].kind.holds_post());
}

#[test]
fn an_engraving_left_out_finding_saves_as_plain_json() {
    use solidcraft_cam_model::{LeftOutChar, engrave_left_out_text};
    let f = Finding {
        at: [1.0, 2.0, 3.0],
        kind: FindingKind::EngraveCharsLeftOut { cut: "A-123".into(), left_out: vec![LeftOutChar { place: 5, character: '\\' }] },
    };
    let json = serde_json::to_string(&f).unwrap();
    assert_eq!(json, r#"{"at":[1.0,2.0,3.0],"kind":"engrave_chars_left_out","cut":"A-123","left_out":[{"place":5,"character":"\\"}]}"#);
    assert_eq!(serde_json::from_str::<Finding>(&json).unwrap(), f);
    let FindingKind::EngraveCharsLeftOut { cut, left_out } = &f.kind else { unreachable!() };
    assert_eq!(engrave_left_out_text(cut, left_out), "Engraving \"A-123\" (left out: \\ (character 5); the engraving cycle can't cut it).");
}

#[test]
fn a_finding_saved_as_not_generated_reads_as_not_made() {
    // One kind for an operation that cuts nothing (Verify Vera on #329/#324): files saved before
    // the fold still read.
    let f: Finding =
        serde_json::from_value(serde_json::json!({"at": [0.0, 0.0, 0.0], "kind": "not_generated", "why": "its tool \"T9\" is not in the program"}))
            .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(f.kind, FindingKind::NotMade { why: "its tool \"T9\" is not in the program".into(), lengths: Vec::new() });
    assert_eq!(serde_json::to_value(&f).unwrap_or_default()["kind"], "not_made");
}

#[test]
fn a_move_without_a_role_loads_as_auto_and_is_saved_without_one() {
    // A file from before the role field.
    let old = r#"{"kind":{"kind":"linear"},"to":[1.0,2.0,3.0],"axis":[0.0,0.0,1.0],"feed":500.0}"#;
    let m: solidcraft_cam_model::Move = serde_json::from_str(old).unwrap();
    assert_eq!(m.role, solidcraft_cam_model::MoveRole::Auto);
    let back = serde_json::to_string(&m).unwrap();
    assert!(!back.contains("role"), "{back}");
    // A tagged move keeps its role, written in snake case.
    let tagged = m.clone().with_role(solidcraft_cam_model::MoveRole::LeadIn);
    let text = serde_json::to_string(&tagged).unwrap();
    assert!(text.contains(r#""role":"lead_in""#), "{text}");
    let again: solidcraft_cam_model::Move = serde_json::from_str(&text).unwrap();
    assert_eq!(again, tagged);
}

#[test]
fn an_untagged_move_is_shown_by_what_it_does_and_a_tag_wins() {
    use solidcraft_cam_model::{Move, MoveRole, ShownMove};
    let from = [0.0, 0.0, 5.0];
    assert_eq!(Move::rapid([10.0, 0.0, 5.0]).shown_role(from), ShownMove::Rapid);
    // A rapid stays a rapid whatever its tag.
    assert_eq!(Move::rapid([10.0, 0.0, 5.0]).with_role(MoveRole::Cut).shown_role(from), ShownMove::Rapid);
    assert_eq!(Move::linear([0.0, 0.0, -2.0], 300.0, MoveRole::Auto).shown_role(from), ShownMove::Plunge);
    assert_eq!(Move::linear([0.0, 0.0, 9.0], 300.0, MoveRole::Auto).shown_role(from), ShownMove::Retract);
    assert_eq!(Move::linear([4.0, 0.0, 5.0], 300.0, MoveRole::Auto).shown_role(from), ShownMove::Cut);
    // A slope untagged is a cut (3D finishing moves slope too); the strategy tags its ramps.
    assert_eq!(Move::linear([4.0, 0.0, 4.0], 300.0, MoveRole::Auto).shown_role(from), ShownMove::Cut);
    assert_eq!(Move::linear([4.0, 0.0, 4.0], 300.0, MoveRole::Ramp).shown_role(from), ShownMove::Ramp);
    assert_eq!(Move::linear([4.0, 0.0, 5.0], 300.0, MoveRole::Link).shown_role(from), ShownMove::Link);
    let arc = Move::arc([0.0, 4.0, 5.0], [0.0, 2.0, 5.0], [0.0, 0.0, 1.0], true, 300.0, MoveRole::LeadOut);
    assert_eq!(arc.shown_role([0.0, 0.0, 5.0]), ShownMove::LeadOut);
    // Hostile values never panic.
    for x in [f64::NAN, f64::INFINITY] {
        let _ = Move::linear([x, x, x], x, MoveRole::Auto).shown_role([x, 0.0, x]);
    }
    // A move that goes nowhere is a cut (nothing to tell it by).
    assert_eq!(Move::linear(from, 300.0, MoveRole::Auto).shown_role(from), ShownMove::Cut);
}

#[test]
fn an_overload_finding_from_an_older_file_is_one_stretch() {
    let f: Finding = serde_json::from_str(r#"{"at":[0.0,0.0,-3.0],"kind":"engagement_over_limit","angle":1.2,"limit":0.6,"length":4.0}"#).unwrap();
    assert_eq!(f.kind, FindingKind::EngagementOverLimit { angle: 1.2, limit: 0.6, length: 4.0, mean: None, load: None, spots: 1, longest: 0.0 });
    let text = serde_json::to_string(&f).unwrap();
    assert!(!text.contains("spots") && !text.contains("longest"), "{text}");
    let many = FindingKind::EngagementOverLimit { angle: 1.2, limit: 0.6, length: 9.0, mean: Some(0.9), load: Some(1.0), spots: 4, longest: 3.0 };
    let back: FindingKind = serde_json::from_value(serde_json::to_value(&many).unwrap()).unwrap();
    assert_eq!(back, many);
}
