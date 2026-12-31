//! Engraving: the font, the layout and the toolpath, with expected values worked out by hand from
//! the font's own grid (capitals 6 units tall, 1.5 units between letters).

use solidcraft_cam_engrave::{self as engrave, EngraveError, font};
use solidcraft_cam_model::{
    Compensation, Coolant, Engrave, EngraveContent, FindingKind, LeftOutChar, MoveKind, Operation, OperationKind, Passes, Strategy,
};

const EPS: f64 = 1e-9;

fn text(t: &str) -> EngraveContent {
    EngraveContent::Text { text: t.to_string() }
}

fn job(content: EngraveContent) -> Engrave {
    Engrave {
        content,
        start: [10.0, 20.0],
        top: 5.0,
        face: Some("face-7".to_string()),
        height: 6.0,
        depth: 0.5,
        angle: 0.0,
        clearance: 2.0,
        sharp_corners: true,
    }
}

fn close(a: [f64; 3], b: [f64; 3]) -> bool {
    (0..3).all(|i| (a[i] - b[i]).abs() < 1e-9)
}

#[test]
fn font_and_cycle_take_the_same_characters() {
    for c in font::characters() {
        assert!(engrave::allowed(c), "the font draws {c:?}, which the cycle refuses");
    }
    for c in (' '..='~').filter(|c| engrave::allowed(*c)) {
        assert!(font::glyph(c).is_some(), "the cycle takes {c:?}, which the font can't draw");
    }
    for c in [',', ';', '%', '\\', '(', ')', '"', '\''] {
        assert!(!engrave::allowed(c), "{c:?} ends, splits or escapes a program line");
    }
}

#[test]
fn every_glyph_stays_in_its_cell() {
    for c in font::characters() {
        let Some(g) = font::glyph(c) else { panic!("no glyph for {c:?}") };
        assert!(c == ' ' || !g.strokes.is_empty(), "{c:?} draws nothing");
        for p in g.strokes.iter().flatten() {
            assert!(p[0] >= -EPS && p[0] <= g.width + 0.01, "{c:?} reaches x {}", p[0]);
            assert!(p[1] >= -0.51 && p[1] <= 6.51, "{c:?} reaches y {}", p[1]);
        }
    }
}

#[test]
fn round_letters_are_round() {
    // O is two half circles of radius 2 about (2, 4) and (2, 2) joined by straight sides.
    let Some(o) = font::glyph('O') else { panic!("no O") };
    for p in o.strokes.iter().flatten() {
        let r_top = ((p[0] - 2.0).powi(2) + (p[1] - 4.0).powi(2)).sqrt();
        let r_bot = ((p[0] - 2.0).powi(2) + (p[1] - 2.0).powi(2)).sqrt();
        let on_side = (p[0].abs() < EPS || (p[0] - 4.0).abs() < EPS) && (2.0 - EPS..=4.0 + EPS).contains(&p[1]);
        assert!(((r_top - 2.0).abs() < 1e-9 && p[1] >= 4.0 - EPS) || ((r_bot - 2.0).abs() < 1e-9 && p[1] <= 2.0 + EPS) || on_side, "{p:?}");
    }
    // Closed: it ends where it starts.
    let s = &o.strokes[0];
    let (a, b) = (s[0], s[s.len() - 1]);
    assert!((a[0] - b[0]).abs() < EPS && (a[1] - b[1]).abs() < EPS);
}

#[test]
fn lowercase_is_small_capitals() {
    let (Some(a), Some(cap)) = (font::glyph('a'), font::glyph('A')) else { panic!("no A") };
    assert!((a.width - cap.width * font::SMALL_CAPS).abs() < EPS);
    let top = a.strokes.iter().flatten().map(|p| p[1]).fold(f64::MIN, f64::max);
    assert!((top - 6.0 * font::SMALL_CAPS).abs() < EPS);
}

#[test]
fn letters_are_laid_out_along_the_baseline() {
    // I is 2 units wide; at height 6 a unit is 1 mm. "II": the second I starts at 2 + 1.5.
    let strokes = engrave::layout("II", 6.0);
    assert_eq!(strokes.len(), 6);
    assert_eq!(strokes[0], vec![[1.0, 0.0], [1.0, 6.0]]);
    assert_eq!(strokes[3], vec![[4.5, 0.0], [4.5, 6.0]]);
    assert!((engrave::text_length("II", 6.0) - 5.5).abs() < EPS);
    // Half the height, half of everything.
    assert!((engrave::text_length("II", 3.0) - 2.75).abs() < EPS);
    assert_eq!(engrave::text_length("", 3.0), 0.0);
}

#[test]
fn the_box_turns_with_the_angle() {
    let b = engrave::text_box(&text("II"), [1.0, 1.0], 6.0, std::f64::consts::FRAC_PI_2);
    // Length 5.5 along +Y, height 6 along -X.
    let want = [[1.0, 1.0], [1.0, 6.5], [-5.0, 6.5], [-5.0, 1.0]];
    for (p, w) in b.iter().zip(want) {
        assert!((p[0] - w[0]).abs() < 1e-12 && (p[1] - w[1]).abs() < 1e-12, "{p:?} vs {w:?}");
    }
}

#[test]
fn an_i_cuts_three_strokes() {
    let moves = match engrave::engrave(&job(text("I")), 400.0, 250.0) {
        Ok(m) => m,
        Err(e) => panic!("{e}"),
    };
    assert_eq!(moves.len(), 2);
    assert!(matches!(moves[0].kind, MoveKind::Rapid));
    assert!(close(moves[0].to, [10.0, 20.0, 7.0]));
    let MoveKind::TextEngrave { content, height, angle, depth, retract, plunge_feed, sharp_corners, strokes } = &moves[1].kind else {
        panic!("not a text engraving: {:?}", moves[1].kind)
    };
    assert_eq!(content, &text("I"));
    assert_eq!((*height, *angle, *depth, *retract, *plunge_feed, *sharp_corners), (6.0, 0.0, 0.5, 7.0, 250.0, true));
    assert!(close(moves[1].to, [10.0, 20.0, 5.0]));
    assert_eq!(moves[1].feed, 400.0);
    // The I's stem from (1, 0) to (1, 6), placed at (10, 20): over, down to Z 4.5, along, up.
    assert_eq!(strokes.len(), 12);
    assert!(matches!(strokes[0].kind, MoveKind::Rapid) && close(strokes[0].to, [11.0, 20.0, 7.0]));
    assert!(matches!(strokes[1].kind, MoveKind::Linear) && close(strokes[1].to, [11.0, 20.0, 4.5]) && strokes[1].feed == 250.0);
    assert!(matches!(strokes[2].kind, MoveKind::Linear) && close(strokes[2].to, [11.0, 26.0, 4.5]) && strokes[2].feed == 400.0);
    assert!(matches!(strokes[3].kind, MoveKind::Rapid) && close(strokes[3].to, [11.0, 26.0, 7.0]));
    // The top bar.
    assert!(close(strokes[4].to, [10.0, 26.0, 7.0]) && close(strokes[6].to, [12.0, 26.0, 4.5]));
}

#[test]
fn every_cut_is_at_depth_inside_the_box() {
    let mut e = job(text("Part 4800-0004 Rev B @ #7 {OK} [x] <1|2> ~!?$^&*_=+:./`"));
    e.angle = 30f64.to_radians();
    e.height = 3.175;
    let moves = match engrave::engrave(&e, 380.0, 250.0) {
        Ok(m) => m,
        Err(err) => panic!("{err}"),
    };
    let MoveKind::TextEngrave { strokes, .. } = &moves[1].kind else { panic!("no engraving") };
    let len = engrave::text_length(&engrave::shown_text(&e.content), e.height);
    let (s, c) = e.angle.sin_cos();
    let margin = e.height / 12.0 + 1e-9; // brackets and bars reach half a unit past the cap line
    for m in strokes {
        let dx = m.to[0] - e.start[0];
        let dy = m.to[1] - e.start[1];
        let along = dx * c + dy * s;
        let up = -dx * s + dy * c;
        assert!(along >= -1e-9 && along <= len + 1e-9, "{:?} is {along} along a {len} line", m.to);
        assert!(up >= -margin && up <= e.height + margin, "{:?} is {up} up", m.to);
        match m.kind {
            MoveKind::Rapid => assert!((m.to[2] - 7.0).abs() < EPS),
            MoveKind::Linear => assert!((m.to[2] - 4.5).abs() < EPS),
            ref k => panic!("unexpected {k:?}"),
        }
    }
}

#[test]
fn a_serial_number_carries_stand_in_strokes() {
    assert_eq!(engrave::shown_text(&EngraveContent::SerialNumber { digits: 4 }), "0001");
    assert_eq!(engrave::shown_text(&EngraveContent::SerialNumber { digits: 1 }), "1");
    {
        let content = EngraveContent::SerialNumber { digits: 4 };
        let moves = engrave::engrave(&job(content.clone()), 400.0, 250.0).unwrap_or_default();
        let Some(MoveKind::TextEngrave { content: c, strokes, .. }) = moves.get(1).map(|m| &m.kind) else { panic!("no engraving") };
        assert_eq!(c, &content);
        assert!(!strokes.is_empty());
    }
}

#[test]
fn what_the_cycle_cannot_take_is_refused() {
    let refused = |e: Engrave| engrave::engrave(&e, 400.0, 250.0).err();
    assert_eq!(refused(job(text("  "))), Some(EngraveError::EmptyText));
    assert_eq!(refused(job(text(&"A".repeat(61)))), Some(EngraveError::TooLong(61)));
    assert!(refused(job(text(&"A".repeat(60)))).is_none());
    assert_eq!(refused(job(text("A(B),C"))), Some(EngraveError::Characters("( ) ,".to_string())));
    assert_eq!(refused(job(text("90°"))), Some(EngraveError::Characters("°".to_string())));
    assert_eq!(refused(job(text("A\tB"))), Some(EngraveError::Characters("'\\t'".to_string())));
    assert_eq!(refused(job(EngraveContent::SerialNumber { digits: 0 })), Some(EngraveError::SerialDigits(0)));
    assert_eq!(refused(job(EngraveContent::SerialNumber { digits: 10 })), Some(EngraveError::SerialDigits(10)));
    assert!(refused(job(EngraveContent::SerialNumber { digits: 9 })).is_none());
    let mut e = job(text("A"));
    e.height = 0.02;
    assert!(matches!(refused(e), Some(EngraveError::Parameter { name: "the letter height", .. })));
    let mut e = job(text("A"));
    e.height = engrave::MIN_HEIGHT;
    assert!(refused(e).is_none());
    let mut e = job(text("A"));
    e.depth = 0.0;
    assert!(matches!(refused(e), Some(EngraveError::Parameter { name: "the depth", .. })));
    let mut e = job(text("A"));
    e.angle = 7.0;
    assert!(matches!(refused(e), Some(EngraveError::Parameter { name: "the angle", .. })));
    let mut e = job(text("A"));
    e.angle = -std::f64::consts::TAU;
    assert!(refused(e).is_none());
    assert!(matches!(engrave::engrave(&job(text("A")), 0.0, 250.0), Err(EngraveError::Parameter { name: "the feed", .. })));
    assert!(matches!(engrave::engrave(&job(text("A")), 400.0, -1.0), Err(EngraveError::Parameter { name: "the plunge feed", .. })));
}

#[test]
fn hostile_params_never_panic() {
    let odd = [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, -0.0, 0.0, 1e-300, -1e300, 1e300, f64::MIN_POSITIVE];
    for &v in &odd {
        for field in 0..8 {
            let mut e = job(text("Ab1 ~"));
            match field {
                0 => e.start[0] = v,
                1 => e.start[1] = v,
                2 => e.top = v,
                3 => e.height = v,
                4 => e.depth = v,
                5 => e.angle = v,
                6 => e.clearance = v,
                _ => {}
            }
            let _ = engrave::engrave(&e, v, v);
            let _ = engrave::text_box(&e.content, e.start, v, v);
            let _ = engrave::layout("Ab1 ~", v);
            let _ = engrave::text_length("Ab1 ~", v);
        }
    }
    for digits in [0u8, 1, 9, 10, 255] {
        let _ = engrave::shown_text(&EngraveContent::SerialNumber { digits });
        let _ = engrave::engrave(&job(EngraveContent::SerialNumber { digits }), 1.0, 1.0);
    }
    for t in ["", "\u{0}", "é", "日本", "(((", "\n", &"#".repeat(10_000)] {
        let _ = engrave::engrave(&job(text(t)), 1.0, 1.0);
        let _ = engrave::layout(t, 1.0);
    }
}

fn operation(kind: OperationKind) -> Operation {
    Operation {
        id: "op-engrave".to_string(),
        name: "Engrave".to_string(),
        tool: "t-engraver".to_string(),
        preset: None,
        spindle_rpm: 10_000.0,
        cutting_feed: 380.0,
        plunge_feed: 250.0,
        coolant: Coolant::Flood,
        compensation: Compensation::Computer,
        kind,
        suppressed: false,
        fixture_avoid: None,
        fixtures_ignored: Vec::new(),
        model: None,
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

#[test]
fn an_operation_becomes_a_toolpath() {
    let tp = match engrave::toolpath(&operation(OperationKind::ThreeAxis(Strategy::Engrave(job(text("MMT")))))) {
        Ok(tp) => tp,
        Err(e) => panic!("{e}"),
    };
    assert_eq!((tp.operation.as_str(), tp.tool.as_str(), tp.spindle_rpm, tp.coolant), ("op-engrave", "t-engraver", 10_000.0, Coolant::Flood));
    assert_eq!(tp.work_plane, None);
    assert!(matches!(tp.moves[1].kind, MoveKind::TextEngrave { .. }) && tp.moves[1].feed == 380.0);

    let plane = ([1.0, 2.0, 3.0], [0.0, 1.0, 0.0], [1.0, 0.0, 0.0]);
    let kind = OperationKind::Positional { origin: plane.0, x_axis: plane.1, z_axis: plane.2, strategy: Strategy::Engrave(job(text("MMT"))) };
    assert_eq!(engrave::toolpath(&operation(kind)).ok().and_then(|tp| tp.work_plane), Some(plane));

    let face = Strategy::Face {
        passes: Passes {
            top: 0.0,
            bottom: -1.0,
            stepdown: 1.0,
            stepover: 5.0,
            radial_stock_to_leave: 0.0,
            axial_stock_to_leave: 0.0,
            clearance_height: 10.0,
            retract_height: 5.0,
            ramp_angle: None,
            lead_radius: 0.0,
            helix_diameter: None,
            feed_height: None,
            height_refs: None,
            leads: None,
            overlap: 0.0,
        },
        ends: None,
        finish_depth: 0.0,
        direction: Default::default(),
        outline: Vec::new(),
        boundary: None,
    };
    assert_eq!(engrave::toolpath(&operation(OperationKind::ThreeAxis(face))), Err(EngraveError::NotEngraving("op-engrave".to_string())));
}

/// The words of an engraving's left-out finding, as the sheet and the view read them.
fn left_out_words(kind: &FindingKind) -> String {
    let FindingKind::EngraveCharsLeftOut { cut, left_out } = kind else { panic!("{kind:?}") };
    solidcraft_cam_model::engrave_left_out_text(cut, left_out)
}

#[test]
fn a_character_the_cycle_cannot_cut_is_left_out_the_rest_is_cut_and_post_holds() {
    // George pasted a backslash: the toolpath cuts "AB" and says what it left out, and where.
    let tp = match engrave::toolpath(&operation(OperationKind::ThreeAxis(Strategy::Engrave(job(text("A\\B")))))) {
        Ok(tp) => tp,
        Err(e) => panic!("{e}"),
    };
    let MoveKind::TextEngrave { content, strokes, .. } = &tp.moves[1].kind else { panic!("{:?}", tp.moves[1].kind) };
    assert_eq!(content, &text("AB"));
    let clean = engrave::engrave(&job(text("AB")), 380.0, 250.0).unwrap_or_default();
    let MoveKind::TextEngrave { strokes: clean_strokes, .. } = &clean[1].kind else { panic!("{clean:?}") };
    assert_eq!(strokes, clean_strokes);
    assert_eq!(tp.findings.len(), 1, "{:?}", tp.findings);
    assert_eq!(tp.findings[0].kind, FindingKind::EngraveCharsLeftOut { cut: "AB".into(), left_out: vec![LeftOutChar { place: 2, character: '\\' }] });
    assert_eq!(left_out_words(&tp.findings[0].kind), "Engraving \"AB\" (left out: \\ (character 2); the engraving cycle can't cut it).");
    // At the face, where the backslash would have started: after "A" along the baseline.
    let after_a = engrave::text_length("A", 6.0);
    assert!(close(tp.findings[0].at, [10.0 + after_a, 20.0, 5.0]), "{:?}", tp.findings[0].at);
    // A changed mark is a wrong part: Post holds it (George's card, 2026-12-07).
    assert!(tp.findings[0].kind.holds_post());

    // Several, a tab among them, each named with its place; a turned baseline turns the point.
    let mut e = job(text("(A\tB),"));
    e.angle = std::f64::consts::FRAC_PI_2;
    let tp = engrave::toolpath(&operation(OperationKind::ThreeAxis(Strategy::Engrave(e)))).unwrap_or_else(|e| panic!("{e}"));
    assert!(matches!(&tp.moves[1].kind, MoveKind::TextEngrave { content, .. } if *content == text("AB")));
    assert_eq!(
        left_out_words(&tp.findings[0].kind),
        "Engraving \"AB\" (left out: ( (character 1), '\\t' (character 3), ) (character 5), , (character 6); the engraving cycle can't cut them)."
    );
    assert!(close(tp.findings[0].at, [10.0, 20.0, 5.0]));

    // A long run is counted past ten.
    let tp = engrave::toolpath(&operation(OperationKind::ThreeAxis(Strategy::Engrave(job(text(&format!("A{}", "°".repeat(12))))))))
        .unwrap_or_else(|e| panic!("{e}"));
    let words = left_out_words(&tp.findings[0].kind);
    assert!(words.contains("° (character 11), and 2 more;"), "{words}");

    // A serial-style mark: the words say exactly what the part will read, braces and all.
    let tp = engrave::toolpath(&operation(OperationKind::ThreeAxis(Strategy::Engrave(job(text("A-12\\3")))))).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(left_out_words(&tp.findings[0].kind), "Engraving \"A-123\" (left out: \\ (character 5); the engraving cycle can't cut it).");
    let tp = engrave::toolpath(&operation(OperationKind::ThreeAxis(Strategy::Engrave(job(text("{}\\")))))).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(left_out_words(&tp.findings[0].kind), "Engraving \"{}\" (left out: \\ (character 3); the engraving cycle can't cut it).");

    // Clean text has no finding.
    let tp = engrave::toolpath(&operation(OperationKind::ThreeAxis(Strategy::Engrave(job(text("MMT")))))).unwrap_or_else(|e| panic!("{e}"));
    assert!(tp.findings.is_empty());
}

#[test]
fn an_engraving_with_nothing_cuttable_left_is_refused_by_name() {
    let refused = |t: &str| engrave::toolpath(&operation(OperationKind::ThreeAxis(Strategy::Engrave(job(text(t)))))).err();
    assert_eq!(refused("\\"), Some(EngraveError::Characters("\\".to_string())));
    assert_eq!(refused(" (,) "), Some(EngraveError::Characters("( ) ,".to_string())));
    assert_eq!(refused("   "), Some(EngraveError::EmptyText));
    // The shop's 60-character rule counts what is cut.
    assert!(refused(&format!("{}\\", "A".repeat(60))).is_none());
    assert_eq!(refused(&"A".repeat(61)), Some(EngraveError::TooLong(61)));
}

#[test]
fn engraving_saves_as_plain_json() {
    let op = operation(OperationKind::ThreeAxis(Strategy::Engrave(job(EngraveContent::SerialNumber { digits: 5 }))));
    let json = match serde_json::to_value(&op) {
        Ok(j) => j,
        Err(e) => panic!("{e}"),
    };
    assert_eq!(json["kind"]["kind"], "three_axis");
    assert_eq!(json["kind"]["strategy"], "engrave");
    assert_eq!(json["kind"]["content"]["content"], "serial_number");
    assert_eq!(json["kind"]["content"]["digits"], 5);
    let back: Operation = match serde_json::from_value(json) {
        Ok(o) => o,
        Err(e) => panic!("{e}"),
    };
    assert_eq!(back, op);

    let tp = engrave::toolpath(&op).ok();
    let json = serde_json::to_string(&tp).unwrap_or_default();
    let back: Option<solidcraft_cam_model::Toolpath> = serde_json::from_str(&json).ok().flatten();
    assert_eq!(back, tp);
}

#[test]
fn every_dash_becomes_the_one_the_machine_has() {
    use solidcraft_cam_engrave::{layout, plain_dashes, text_length};
    for dash in ['-', '\u{2010}', '\u{2011}', '\u{2013}', '\u{2014}', '\u{2212}', '\u{ff0d}'] {
        assert_eq!(plain_dashes(&format!("7312{dash}07")), "7312-07");
    }
    // The dash is a letter of its own: it is drawn and it makes the text longer.
    assert!(text_length("7312-07", 6.0) > text_length("731207", 6.0));
    assert_eq!(layout("7312-07", 6.0).len(), layout("731207", 6.0).len() + 1);
}
