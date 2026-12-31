//! Manual NC entries (plan "Manual NC", Verify Vera's rulings): the saved form, the checks, the
//! word reader and the toolpath.

use solidcraft_cam_model::manual::{Word, moves, words};
use solidcraft_cam_model::{Compensation, Coolant, FeedsSource, FindingKind, ManualAction, ManualNc, MoveKind, Operation, OperationKind, Strategy};

fn op(action: ManualAction) -> Operation {
    Operation {
        fixture_avoid: None,
        fixtures_ignored: Vec::new(),
        model: None,
        id: "m1".into(),
        name: "Stop".into(),
        tool: String::new(),
        preset: None,
        spindle_rpm: 0.0,
        cutting_feed: 0.0,
        plunge_feed: 0.0,
        coolant: Coolant::Off,
        compensation: Compensation::Computer,
        kind: OperationKind::ThreeAxis(Strategy::ManualNc(ManualNc { action })),
        suppressed: false,
        edits: Vec::new(),
        feeds_source: FeedsSource::Typed,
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

fn lines(ls: &[&str]) -> ManualNc {
    ManualNc { action: ManualAction::PassThrough { lines: ls.iter().map(|l| (*l).to_string()).collect() } }
}

#[test]
fn a_manual_entry_saves_flat_under_its_own_tags() {
    let s = Strategy::ManualNc(ManualNc { action: ManualAction::Stop { text: "flip part".into() } });
    let json = serde_json::to_value(&s).unwrap();
    assert_eq!(json, serde_json::json!({"strategy": "manual_nc", "action": "stop", "text": "flip part"}));
    assert_eq!(serde_json::from_value::<Strategy>(json).unwrap(), s);
    // A stop saved without a note reads with an empty one.
    let bare: Strategy = serde_json::from_str(r#"{"strategy":"manual_nc","action":"stop"}"#).unwrap();
    assert_eq!(bare, Strategy::ManualNc(ManualNc { action: ManualAction::Stop { text: String::new() } }));
    for a in [
        ManualAction::Comment { text: "check jaws".into() },
        ManualAction::OptionalStop,
        ManualAction::Dwell { seconds: 2.0 },
        ManualAction::PassThrough { lines: vec!["M50".into()] },
    ] {
        let s = Strategy::ManualNc(ManualNc { action: a });
        assert_eq!(serde_json::from_str::<Strategy>(&serde_json::to_string(&s).unwrap()).unwrap(), s);
    }
}

#[test]
fn comments_and_stop_notes_take_only_what_a_control_comment_holds() {
    let check = |a: ManualAction| ManualNc { action: a }.check();
    assert!(check(ManualAction::Comment { text: "Flip part, T-slot up: #2".into() }).is_ok());
    assert!(check(ManualAction::Comment { text: "  ".into() }).is_err());
    assert!(check(ManualAction::Comment { text: "a (b)".into() }).is_err());
    assert!(check(ManualAction::Comment { text: "50%".into() }).is_err());
    assert!(check(ManualAction::Comment { text: "x".repeat(61) }).is_err());
    assert!(check(ManualAction::Comment { text: "x".repeat(60) }).is_ok());
    assert!(check(ManualAction::Stop { text: String::new() }).is_ok());
    assert!(check(ManualAction::Stop { text: "é".into() }).is_err());
    assert!(check(ManualAction::OptionalStop).is_ok());
}

/// Haas workbook p. 48: P.001 to P1000.0 seconds.
#[test]
fn a_dwell_is_from_a_thousandth_of_a_second_to_a_thousand_seconds() {
    let dwell = |seconds: f64| ManualNc { action: ManualAction::Dwell { seconds } }.check();
    for ok in [0.001, 0.5, 2.0, 1000.0] {
        assert!(dwell(ok).is_ok(), "{ok}");
    }
    for bad in [0.0, 0.0009, -1.0, 1000.001, f64::NAN, f64::INFINITY] {
        assert!(dwell(bad).is_err(), "{bad}");
    }
}

#[test]
fn words_are_read_not_searched_for() {
    let w = |l: &str| words(l).unwrap();
    assert_eq!(w("M 30"), vec![Word { letter: 'M', number: Some(30.0) }]);
    assert_eq!(w("m030"), vec![Word { letter: 'M', number: Some(30.0) }]);
    assert_eq!(w("M300"), vec![Word { letter: 'M', number: Some(300.0) }]);
    // A comment and an expression are not words.
    assert_eq!(w("(M30 X1.) M50"), vec![Word { letter: 'M', number: Some(50.0) }]);
    assert_eq!(w("#101=[ABS[#100]+1.]"), vec![]);
    assert_eq!(w("X#101"), vec![Word { letter: 'X', number: None }]);
    assert_eq!(
        w("G01 X-1.5 F10."),
        vec![Word { letter: 'G', number: Some(1.0) }, Word { letter: 'X', number: Some(-1.5) }, Word { letter: 'F', number: Some(10.0) }]
    );
    for bad in ["(open", "close)", "( a ( b )", "[1+2", "1]", "[ (x) ]"] {
        assert!(words(bad).is_err(), "{bad}");
    }
}

#[test]
fn typed_lines_are_refused_only_for_what_ends_or_breaks_the_program() {
    assert!(lines(&["M50", "G04 P1.", "(BLOW CHIPS)", "#100=1"]).check().is_ok());
    assert!(lines(&["G53 Y0.", "M00"]).check().is_ok());
    for bad in [
        &["%"][..],
        &["O1234"],
        &["o 01234 (x)"],
        &["M30"],
        &["M 30"],
        &["m030"],
        &["M02"],
        &["G00 M99"],
        &["M50 (unclosed"],
        &[""],
        &["   "],
        &["G00 X1.\u{7}"],
    ] {
        let l = lines(bad);
        assert!(l.check().is_err(), "{bad:?}");
    }
    // M300, and an O that is not first on the line, are not refused.
    assert!(lines(&["M300"]).check().is_ok());
    assert!(lines(&["M98 P1000 L1"]).check().is_ok());
    assert!(lines(&[&"X".repeat(121)]).check().is_err());
    assert!(ManualNc { action: ManualAction::PassThrough { lines: Vec::new() } }.check().is_err());
    assert!(ManualNc { action: ManualAction::PassThrough { lines: vec!["M50".into(); 51] } }.check().is_err());
}

/// Verify Vera: lines that can move the machine, change the tool, or change where zero is or how
/// numbers read are found (the warning then says to run them single block first).
#[test]
fn lines_that_can_move_the_machine_or_change_the_tool_are_found() {
    let m = |ls: &[&str]| moves(&ls.iter().map(|l| (*l).to_string()).collect::<Vec<_>>());
    for still in [&["M50"][..], &["M83", "G04 P2."], &["(X1. Y2.)"], &["#100=[ABS[#101]]"], &["M300"], &["G280"]] {
        assert!(!m(still), "{still:?}");
    }
    for moving in [
        &["G53 Y0."][..],
        &["G28 G91 Z0."],
        &["G 30"],
        &["T5"],
        &["M06"],
        &["M6"],
        &["G65 P9853 T5"],
        &["G92"],
        &["G10 L2 P1"],
        &["G52"],
        &["G21"],
        &["G20"],
        &["G68 R30."],
        &["G51 P2."],
        &["G93"],
        &["M97 P100"],
        &["M98 P1000"],
        &["x1."],
        &["B90."],
        &["G04 P1.", "W1."],
    ] {
        assert!(m(moving), "{moving:?}");
    }
}

#[test]
fn a_manual_toolpath_is_one_manual_move_with_no_tool() {
    let tp = ManualNc::toolpath(&op(ManualAction::Dwell { seconds: 2.0 })).unwrap();
    assert!(tp.tool.is_empty() && tp.spindle_rpm == 0.0 && tp.coolant == Coolant::Off && tp.work_plane.is_none());
    assert_eq!(tp.moves.len(), 1);
    assert_eq!(tp.moves[0].kind, MoveKind::Manual { action: ManualAction::Dwell { seconds: 2.0 } });
    assert!(tp.findings.is_empty());

    let typed = ManualNc::toolpath(&op(ManualAction::PassThrough { lines: vec!["M50".into(), "G04 P1.".into()] })).unwrap();
    assert_eq!(typed.findings.len(), 1);
    assert_eq!(typed.findings[0].kind, FindingKind::ManualPassThrough { lines: 2, moves: false });
    assert!(!typed.findings[0].kind.holds_post());
    let moving = ManualNc::toolpath(&op(ManualAction::PassThrough { lines: vec!["G53 Y0.".into(), "M00".into()] })).unwrap();
    assert_eq!(moving.findings[0].kind, FindingKind::ManualPassThrough { lines: 2, moves: true });
    // Never held, even when the lines can move the machine (George's card 2026-12-08).
    assert!(!moving.findings[0].kind.holds_post());

    // A bad entry and a tilted one are refused.
    assert!(ManualNc::toolpath(&op(ManualAction::Dwell { seconds: 0.0 })).is_err());
    let mut tilted = op(ManualAction::OptionalStop);
    tilted.kind = OperationKind::Positional {
        origin: [0.0; 3],
        x_axis: [1.0, 0.0, 0.0],
        z_axis: [0.0, 0.0, 1.0],
        strategy: Strategy::ManualNc(ManualNc { action: ManualAction::OptionalStop }),
    };
    assert!(ManualNc::toolpath(&tilted).is_err());
}

#[test]
fn a_manual_finding_reads_back_and_an_old_reader_keeps_it() {
    let f = FindingKind::ManualPassThrough { lines: 3, moves: true };
    let json = serde_json::to_value(&f).unwrap();
    assert_eq!(json, serde_json::json!({"kind": "manual_pass_through", "lines": 3, "moves": true}));
    assert_eq!(serde_json::from_value::<FindingKind>(json).unwrap(), f);
}

/// Plan "Manual NC finish": a tool break check saves tagged, its tool may be left out, and its
/// tolerance must be above 0 and at most `BREAK_TOLERANCE_MAX` mm.
#[test]
fn a_tool_break_check_saves_and_checks_its_tolerance() {
    use solidcraft_cam_model::BREAK_TOLERANCE_MAX;
    let s = Strategy::ManualNc(ManualNc { action: ManualAction::BreakCheck { tool: None, tolerance: 0.254 } });
    let json = serde_json::to_value(&s).unwrap();
    assert_eq!(json, serde_json::json!({"strategy": "manual_nc", "action": "break_check", "tool": null, "tolerance": 0.254}));
    let bare: Strategy = serde_json::from_str(r#"{"strategy":"manual_nc","action":"break_check","tolerance":0.1}"#).unwrap();
    assert_eq!(bare, Strategy::ManualNc(ManualNc { action: ManualAction::BreakCheck { tool: None, tolerance: 0.1 } }));
    let check =
        |tool: Option<&str>, tolerance: f64| ManualNc { action: ManualAction::BreakCheck { tool: tool.map(str::to_string), tolerance } }.check();
    assert!(check(None, 0.254).is_ok());
    assert!(check(Some("em"), BREAK_TOLERANCE_MAX).is_ok());
    for bad in [0.0, -0.1, f64::NAN, f64::INFINITY, BREAK_TOLERANCE_MAX + 0.001] {
        assert!(check(None, bad).is_err(), "{bad}");
    }
    assert!(check(Some(" "), 0.254).is_err());
}

/// Plan "Manual NC finish": a break check with no tool takes the tool before it; with none
/// before it the toolpath says why, red, and an entry that names its tool keeps it.
#[test]
fn a_tool_break_check_takes_the_tool_before_it() {
    let check = |tool: Option<&str>| op(ManualAction::BreakCheck { tool: tool.map(str::to_string), tolerance: 0.254 });
    let tool_of = |tp: &solidcraft_cam_model::Toolpath| match &tp.moves[0].kind {
        MoveKind::Manual { action: ManualAction::BreakCheck { tool, .. } } => tool.clone(),
        k => panic!("{k:?}"),
    };
    let mut tp = ManualNc::toolpath(&check(None)).unwrap();
    assert_eq!(tool_of(&tp), None);
    ManualNc::with_tool_before(&mut tp, Some("drill"));
    assert_eq!(tool_of(&tp).as_deref(), Some("drill"));
    assert!(tp.findings.is_empty());

    let mut first = ManualNc::toolpath(&check(None)).unwrap();
    ManualNc::with_tool_before(&mut first, None);
    assert!(matches!(&first.findings[..], [f] if matches!(f.kind, FindingKind::NotMade { .. }) && f.kind.holds_post()), "{:?}", first.findings);

    let mut named = ManualNc::toolpath(&check(Some("em"))).unwrap();
    ManualNc::with_tool_before(&mut named, Some("drill"));
    assert_eq!(tool_of(&named).as_deref(), Some("em"));
}

/// The tools typed lines put in the spindle: `T` with `M06`, never a macro's own `T` or a comment.
#[test]
fn typed_lines_say_which_tools_they_call() {
    assert_eq!(lines(&["T24 M06", "G65 P9832", "G65 P9814 D.5 T4. S3.", "(T9 M06)", "M05"]).tools_called(), [24]);
    assert_eq!(lines(&["t3", "G53 Z0.", "m6 T0", "M06 T12", "T7 T8 M6"]).tools_called(), [12, 7]);
    // Made ready but never changed to, no tool typed, a variable, not a whole number.
    assert_eq!(lines(&["T5", "G04 P1."]).tools_called(), [0u32; 0]);
    assert_eq!(lines(&["M06", "T#1 M06", "T2.5 M06"]).tools_called(), [0u32; 0]);
    assert_eq!(ManualNc { action: ManualAction::OptionalStop }.tools_called(), [0u32; 0]);
}
