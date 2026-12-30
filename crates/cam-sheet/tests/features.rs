//! The print's feature list file: written, read back, kept safe to read, and named.

use solidcraft_cam_model::{Setup, Stock, Wcs, WorkOffset};
use solidcraft_cam_sheet::JobContext;
use solidcraft_cam_sheet::features::{
    FEATURE_LIST_FORMAT, FEATURE_LIST_VERSION, Feature, FeatureKind, FeatureList, FeatureOp, FeaturePlace, FeatureSource, FeatureStatus, Gdt, PartId,
    PrintFile, PrintPlace, PrintUnits, checked, file_name, from_json, picture_name, to_json,
};

fn feature(number: u32) -> Feature {
    Feature {
        number,
        kind: FeatureKind::Diameter,
        count: 4,
        places_list: (1..=4)
            .map(|sub| FeaturePlace { sub, label: format!("{number}.{sub}"), at: [f64::from(sub), 0.5, 0.0], model_value: Some(0.2505) })
            .collect(),
        nominal_text: "4X Ø.250".into(),
        tolerance_text: Some("+.002/-.000".into()),
        tolerance_left: None,
        nominal: Some(0.25),
        places: Some(3),
        upper: Some(0.002),
        lower: Some(0.0),
        default_applied: false,
        default_upper: None,
        default_lower: None,
        angle: None,
        angle_upper: None,
        angle_lower: None,
        gdt: None,
        thread: None,
        drawing_spec: "4X Ø.250 +.002/-.000 THRU".into(),
        print: Some(PrintPlace { page: 1, zone: Some("C4".into()), area: Some([0.1, 0.2, 0.15, 0.22]) }),
        model_value: Some(0.2505),
        in_tolerance: Some(true),
        status: FeatureStatus::Confirmed,
        source: FeatureSource::Text,
        accepted_by_person: true,
        operation: Some(FeatureOp { setup_id: "s1".into(), op_number: Some(50) }),
        final_inspection: false,
        picture: Some("ACME-1234_REVB F1.png".into()),
    }
}

fn part() -> PartId {
    PartId { number: "ACME-1234".into(), revision: Some("B".into()), name: Some("Bracket".into()) }
}

fn list(features: Vec<Feature>) -> FeatureList {
    let mut l =
        FeatureList::new("SolidCraft test", PrintUnits::Inches, part(), PrintFile { file: "ACME-1234 B.pdf".into(), sha256: None, pages: Some(2) });
    l.created = Some("2026-12-06T15:30:00Z".into());
    l.job = Some(JobContext { work_order: Some("26-1177".into()), ..Default::default() });
    l.features = features;
    l
}

#[test]
fn a_list_reads_back_as_written() {
    let mut gdt = feature(2);
    gdt.kind = FeatureKind::Gdt;
    gdt.gdt =
        Some(Gdt { characteristic: "position".into(), tolerance: Some(0.005), modifier: Some("MMC".into()), datums: vec!["A".into(), "B".into()] });
    gdt.tolerance_left = Some("⟂ .003 A".into());
    let l = list(vec![feature(1), gdt]);
    let text = to_json(l.clone()).expect("written");
    assert_eq!(text.matches("tolerance_left").count(), 1, "left out of a row that has none");
    assert!(text.contains("\"format\": \"solidcraft-feature-list\""));
    assert!(text.contains("\"units\": \"in\""));
    assert!(text.contains("\"box\": ["), "the place on the print is written as box");
    assert!(text.contains("\"kind\": \"gdt\""));
    let back = from_json(&text).expect("read");
    assert_eq!(back, l);
    assert!(back.warnings.is_empty());
}

#[test]
fn unknown_kinds_and_newer_versions() {
    let text = to_json(list(vec![feature(1)])).expect("written");
    let newer_kind = text.replace("\"kind\": \"diameter\"", "\"kind\": \"profile\"").replace("\"status\": \"confirmed\"", "\"status\": \"rejected\"");
    let back = from_json(&newer_kind).expect("read");
    assert_eq!(back.features.len(), 1, "never drops a row");
    assert_eq!(back.features[0].kind, FeatureKind::Other);
    assert_eq!(back.features[0].status, FeatureStatus::Other);
    let v2 = text.replace("\"version\": 1", "\"version\": 2");
    assert!(from_json(&v2).expect_err("newer").contains("version 2"));
    assert!(from_json("{\"format\":\"solidcraft-setup-sheet\",\"version\":1}").is_err());
    assert!(from_json("not json").is_err());
    assert_eq!((FEATURE_LIST_FORMAT, FEATURE_LIST_VERSION), ("solidcraft-feature-list", 1));
}

#[test]
fn bad_numbers_and_pictures_are_left_out_with_warnings() {
    let mut f = feature(7);
    f.nominal = Some(f64::NAN);
    f.upper = Some(f64::INFINITY);
    f.model_value = Some(f64::NEG_INFINITY);
    f.print = Some(PrintPlace { page: 1, zone: None, area: Some([0.0, f64::NAN, 1.0, 1.0]) });
    f.gdt = Some(Gdt { characteristic: "flatness".into(), tolerance: Some(f64::NAN), modifier: None, datums: Vec::new() });
    f.picture = Some("..\\..\\evil.png".into());
    let l = checked(list(vec![f, feature(7)]));
    let g = &l.features[0];
    assert_eq!((g.nominal, g.upper, g.model_value), (None, None, None));
    assert_eq!(g.lower, Some(0.0));
    assert_eq!(g.print.as_ref().and_then(|p| p.area), None);
    assert_eq!(g.gdt.as_ref().and_then(|x| x.tolerance), None);
    assert_eq!(g.picture, None);
    assert_eq!(l.features.len(), 2, "a repeated number is kept");
    let w = l.warnings.join("\n");
    for words in [
        "F7: the nominal",
        "F7: the upper",
        "F7: the model value",
        "GD&T tolerance",
        "place on the print",
        "not a plain file name",
        "used more than once",
    ] {
        assert!(w.contains(words), "{words} in {w}");
    }
    // The file is valid JSON with no NaN in it.
    let text = to_json(l).expect("written");
    assert!(from_json(&text).is_ok());
}

/// Vera's rule: a number read from a scan is not confirmed until a person accepts it.
#[test]
fn a_scan_read_row_waits_for_a_person() {
    let mut f = feature(3);
    f.source = FeatureSource::Scan;
    f.accepted_by_person = false;
    let l = checked(list(vec![f.clone()]));
    assert_eq!(l.features[0].status, FeatureStatus::NeedsReview);
    assert!(l.warnings[0].contains("F3") && l.warnings[0].contains("scan"));
    assert_eq!(l.features[0].in_tolerance, None, "not judged until accepted");
    assert!(l.warnings.iter().any(|w| w.contains("tolerance")));
    f.accepted_by_person = true;
    let l = checked(list(vec![f]));
    assert_eq!(l.features[0].status, FeatureStatus::Confirmed);
    assert_eq!(l.features[0].in_tolerance, Some(true));
    assert!(l.warnings.is_empty());
}

/// A file written anywhere else gets the same checks when read (Vera, #115).
#[test]
fn reading_checks_a_file_from_elsewhere() {
    let text = r#"{"format":"solidcraft-feature-list","version":1,"generator":"elsewhere","units":"in",
        "part":{"number":"P"},"print":{"file":"p.pdf"},
        "features":[{"number":1,"kind":"linear","nominal_text":"1.000","status":"confirmed","source":"scan",
            "accepted_by_person":false,"in_tolerance":true,"picture":"..\\..\\x.png"}]}"#;
    let l = from_json(text).expect("read");
    let f = &l.features[0];
    assert_eq!(f.picture, None);
    assert_eq!(f.status, FeatureStatus::NeedsReview);
    assert_eq!(f.in_tolerance, None);
    assert_eq!(l.warnings.len(), 3, "{:?}", l.warnings);
}

#[test]
fn the_op_is_the_setup_as_the_sheet_takes_it() {
    let mut s = Setup {
        fixture_avoid: None,
        id: "s9".into(),
        name: "OP 60 second side".into(),
        op_number: None,
        machine: None,
        wcs: Wcs { origin: [0.0; 3], x_axis: [1.0, 0.0, 0.0], z_axis: [0.0, 0.0, 1.0], offset: WorkOffset::G54 },
        zero_from: None,
        made_by: None,
        offset_place: None,
        run_on: Vec::new(),
        run_order: Default::default(),
        stock: Stock::Box { min: [0.0; 3], max: [1.0; 3], tenon: None },
        stock_rule: None,
        fixture_bodies: Vec::new(),
        workholding: Vec::new(),
        fixture_links: Vec::new(),
        stock_piece: None,
        stock_typed: None,
        copy_of: None,
        part_bodies: Vec::new(),
        operations: Vec::new(),
        material: None,
        material_text: None,
        findings: Vec::new(),
    };
    assert_eq!(FeatureOp::of(&s), FeatureOp { setup_id: "s9".into(), op_number: Some(60) });
    s.op_number = Some(70);
    assert_eq!(FeatureOp::of(&s).op_number, Some(70), "the setup's own number wins, as on the sheet");
    s.op_number = None;
    s.name = "Setup1".into();
    assert_eq!(FeatureOp::of(&s).op_number, None);
}

#[test]
fn file_and_picture_names() {
    assert_eq!(file_name(&part()), "ACME-1234_REVB.features.json");
    assert_eq!(file_name(&PartId { number: "ACME-1234".into(), revision: Some("  ".into()), name: None }), "ACME-1234.features.json");
    assert_eq!(file_name(&PartId { number: "A/B:C".into(), revision: None, name: None }), "A-B-C.features.json");
    assert_eq!(file_name(&PartId { number: "CON".into(), revision: None, name: None }), "part CON.features.json");
    assert_eq!(file_name(&PartId::default()), "part.features.json");
    assert_eq!(picture_name(&part(), 12), Some("ACME-1234_REVB F12.png".into()));
}

#[test]
fn old_rows_read_with_defaults() {
    let text = r#"{"format":"solidcraft-feature-list","version":1,"generator":"x","units":"mm",
        "part":{"number":"P"},"print":{"file":"p.pdf"},
        "features":[{"number":1,"kind":"note","nominal_text":"BREAK EDGES","status":"unmatched","source":"typed"}]}"#;
    let l = from_json(text).expect("read");
    let f = &l.features[0];
    assert_eq!((f.count, f.accepted_by_person, f.operation.is_none(), f.nominal), (1, false, true, None));
    assert_eq!(l.units, PrintUnits::Millimetres);
}

/// The title block's default limits ride on a default row, and only there, low below high.
#[test]
fn default_limits_ride_on_a_default_row() {
    let mut d = feature(1);
    (d.upper, d.lower, d.default_applied, d.default_upper, d.default_lower) = (None, None, true, Some(0.005), Some(-0.005));
    let mut wrong_way = feature(2);
    (wrong_way.upper, wrong_way.lower, wrong_way.default_applied) = (None, None, true);
    (wrong_way.default_upper, wrong_way.default_lower) = (Some(-0.005), Some(0.005));
    let mut not_default = feature(3);
    (not_default.default_upper, not_default.default_lower) = (Some(0.005), Some(-0.005));
    let mut nan = feature(4);
    (nan.upper, nan.lower, nan.default_applied, nan.default_upper, nan.default_lower) = (None, None, true, Some(f64::NAN), Some(-0.005));
    let text = to_json(list(vec![d, wrong_way, not_default, nan])).expect("written");
    let l = from_json(&text).expect("read");
    let f = &l.features;
    assert_eq!((f[0].upper, f[0].lower, f[0].default_upper, f[0].default_lower), (None, None, Some(0.005), Some(-0.005)));
    assert_eq!((f[1].default_upper, f[1].default_lower), (None, None));
    assert_eq!((f[2].default_upper, f[2].default_lower), (None, None));
    assert_eq!((f[2].upper, f[2].lower), (Some(0.002), Some(0.0)), "its own limits are kept");
    assert_eq!((f[3].default_upper, f[3].default_lower), (None, None), "a lone side is left out");
    let w = l.warnings.join("\n");
    for words in
        ["F2: the default lower limit is above", "F3: default limits on a row", "F4: the default upper is not a number", "F4: only one default limit"]
    {
        assert!(w.contains(words), "{words} in {w}");
    }
    // A file without them reads as before, and a row without them writes no keys.
    assert!(!text.contains("\"default_upper\": null"));
}

/// A chamfer row: its leg in `nominal`, its angle beside it, a bad angle left out.
#[test]
fn a_chamfer_carries_its_angle() {
    let mut c = feature(1);
    (c.kind, c.count, c.nominal, c.angle) = (FeatureKind::Chamfer, 4, Some(0.125), Some(45.0));
    let mut flat = feature(2);
    (flat.kind, flat.angle, flat.angle_upper) = (FeatureKind::Chamfer, Some(120.0), Some(1.0));
    let mut nan = feature(3);
    (nan.kind, nan.angle) = (FeatureKind::Chamfer, Some(f64::NAN));
    let text = to_json(list(vec![c, flat, nan])).expect("written");
    assert!(text.contains("\"kind\": \"chamfer\""), "{text}");
    let l = from_json(&text).expect("read");
    assert_eq!((l.features[0].kind, l.features[0].angle, l.features[0].count), (FeatureKind::Chamfer, Some(45.0), 4));
    assert_eq!((l.features[1].angle, l.features[1].angle_upper), (None, None));
    assert_eq!(l.features[2].angle, None);
    let w = l.warnings.join("\n");
    assert!(w.contains("F2: the chamfer angle 120"), "{w}");
    assert!(w.contains("F3: the angle is not a number"), "{w}");
    // A row with no angle writes no angle keys.
    assert!(!text.contains("\"angle\": null"));
}

/// An angle's tolerance is two-sided, low below high, and only on a chamfer with an angle.
#[test]
fn an_angle_tolerance_is_both_sides_on_a_chamfer() {
    let chamfer = |n: u32, angle: Option<f64>, up: Option<f64>, low: Option<f64>| {
        let mut f = feature(n);
        (f.kind, f.angle, f.angle_upper, f.angle_lower) = (FeatureKind::Chamfer, angle, up, low);
        f
    };
    let mut not_chamfer = feature(5);
    (not_chamfer.angle, not_chamfer.angle_upper, not_chamfer.angle_lower) = (Some(45.0), Some(1.0), Some(-1.0));
    let rows = vec![
        chamfer(1, Some(45.0), Some(1.0), Some(-1.0)),
        chamfer(2, Some(45.0), Some(1.0), None),
        chamfer(3, Some(45.0), Some(-1.0), Some(1.0)),
        chamfer(4, None, Some(1.0), Some(-1.0)),
        not_chamfer,
    ];
    let l = from_json(&to_json(list(rows)).expect("written")).expect("read");
    let f = &l.features;
    assert_eq!((f[0].angle, f[0].angle_upper, f[0].angle_lower), (Some(45.0), Some(1.0), Some(-1.0)));
    for g in &f[1..4] {
        assert_eq!((g.angle_upper, g.angle_lower), (None, None), "F{}", g.number);
    }
    assert_eq!((f[1].angle, f[2].angle), (Some(45.0), Some(45.0)), "the angle itself stays");
    assert_eq!((f[4].angle, f[4].angle_upper, f[4].angle_lower), (None, None, None));
    let w = l.warnings.join("\n");
    for words in [
        "F2: only one side",
        "F3: the angle tolerance's lower side",
        "F4: an angle tolerance with no angle",
        "F5: an angle on a row that is not a chamfer",
    ] {
        assert!(w.contains(words), "{words} in {w}");
    }
}

#[test]
fn final_inspection_is_a_row_with_no_op() {
    let mut f = feature(3);
    f.operation = None;
    f.final_inspection = true;
    let text = to_json(list(vec![feature(1), f])).expect("written");
    assert_eq!(text.matches("\"final_inspection\": true").count(), 1, "written only when true");
    assert!(!text.contains("\"final_inspection\": false"));
    let back = from_json(&text).expect("read");
    assert!(!back.features[0].final_inspection && back.features[1].final_inspection);
    assert!(back.features[1].operation.is_none());
    // A file from before the field reads as no final inspection.
    let older = to_json(list(vec![feature(1)])).expect("written");
    assert!(!from_json(&older).expect("read").features[0].final_inspection);
    // Both an op and final inspection: the op stays, final inspection is left out with a warning.
    let mut both = feature(4);
    both.final_inspection = true;
    let l = checked(list(vec![both]));
    assert!(!l.features[0].final_inspection);
    assert_eq!(l.features[0].operation.as_ref().map(|o| o.op_number), Some(Some(50)));
    assert!(l.warnings.iter().any(|w| w.starts_with("F4: both a machining op and final inspection")), "{:?}", l.warnings);
}
