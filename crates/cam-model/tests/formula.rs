//! Formulas kept beside the numbers in an operation's length boxes (Verify Vera's conditions,
//! 2026-12-09): which boxes, the checks, stale formulas, the unit and hostile text.

use solidcraft_cam_model::{
    Compensation, Coolant, FORMULA_FIELDS, FORMULA_TEXT_MAX, FeedsSource, Formula, FormulaUnit, HeightFrom, HeightRef, HeightRefs, MAX_FORMULAS,
    ManualAction, ManualNc, Operation, OperationKind, Passes, Strategy, check_formulas, drop_stale_formulas, formula_fields, formula_value,
    set_formula_value,
};

fn passes() -> Passes {
    let json = r#"{"top":0,"bottom":-5,"stepdown":1,"stepover":2,"radial_stock_to_leave":0,"axial_stock_to_leave":0,"clearance_height":15,"retract_height":5,"ramp_angle":null,"lead_radius":0}"#;
    serde_json::from_str(json).unwrap()
}

fn op(kind: OperationKind) -> Operation {
    Operation {
        id: "o1".into(),
        name: "Pocket".into(),
        tool: "t1".into(),
        preset: None,
        spindle_rpm: 8000.0,
        cutting_feed: 1000.0,
        plunge_feed: 300.0,
        coolant: Coolant::Flood,
        compensation: Compensation::Computer,
        kind,
        suppressed: false,
        edits: Vec::new(),
        feeds_source: FeedsSource::Typed,
        imported: None,
        formulas: Vec::new(),
        fixture_avoid: None,
        fixtures_ignored: Vec::new(),
    }
}

fn pocket(p: Passes) -> OperationKind {
    serde_json::from_value(serde_json::json!({"kind": "three_axis", "strategy": "face", "passes": p})).unwrap()
}

fn f(field: &str, text: &str) -> Formula {
    Formula { field: field.into(), text: text.into(), unit: FormulaUnit::Inch }
}

#[test]
fn formulas_are_left_out_of_the_file_when_none_and_round_trip_when_kept() {
    let mut o = op(pocket(passes()));
    let plain = serde_json::to_value(&o).unwrap();
    assert!(plain.get("formulas").is_none());
    // An operation saved before formulas existed reads with none.
    assert_eq!(serde_json::from_value::<Operation>(plain).unwrap().formulas, Vec::new());
    o.formulas.push(f("passes.stepdown", "flute - 0.02"));
    let json = serde_json::to_value(&o).unwrap();
    assert_eq!(json["formulas"], serde_json::json!([{"field": "passes.stepdown", "text": "flute - 0.02", "unit": "inch"}]));
    assert_eq!(serde_json::from_value::<Operation>(json).unwrap(), o);
}

#[test]
fn only_the_passes_lengths_and_reference_height_offsets_hold_formulas() {
    let mut p = passes();
    let fields = formula_fields(&pocket(p.clone()));
    assert!(fields.contains(&"passes.stepdown") && fields.contains(&"passes.helix_diameter"));
    // No height refs: every height is the absolute number, which a carry or zero move shifts.
    assert!(!fields.iter().any(|f| f.contains("height_refs")));
    let r = |from: HeightFrom, offset: f64| HeightRef { from, offset };
    p.height_refs = Some(Box::new(HeightRefs {
        top: r(HeightFrom::StockTop, 0.0),
        bottom: r(HeightFrom::Top, -10.0),
        clearance: r(HeightFrom::Absolute, 50.0),
        retract: r(HeightFrom::Top, 5.0),
    }));
    let fields = formula_fields(&pocket(p));
    assert!(fields.contains(&"passes.height_refs.bottom.offset"));
    assert!(fields.contains(&"passes.height_refs.top.offset"));
    assert!(!fields.contains(&"passes.height_refs.clearance.offset"), "an absolute height never holds a formula");
    // A strategy with no passes holds none.
    let stop = OperationKind::ThreeAxis(Strategy::ManualNc(ManualNc { action: ManualAction::OptionalStop }));
    assert!(formula_fields(&stop).is_empty());
    // Every name offered is a known one.
    assert!(formula_fields(&pocket(passes())).iter().all(|f| FORMULA_FIELDS.contains(f)));
}

#[test]
fn the_check_refuses_unknown_names_by_name_and_boxes_the_operation_lacks() {
    let mut o = op(pocket(passes()));
    o.formulas = vec![f("passes.stepdown", "flute/2")];
    assert_eq!(check_formulas(&o), Ok(()));
    o.formulas = vec![f("tool.diameter", "1")];
    let e = check_formulas(&o).unwrap_err();
    assert!(e.contains("tool.diameter"), "{e}");
    o.formulas = vec![f("passes.height_refs.bottom.offset", "-flute")];
    assert!(check_formulas(&o).unwrap_err().contains("absolute height"));
    o.formulas = vec![f("passes.stepdown", "1"), f("passes.stepdown", "2")];
    assert!(check_formulas(&o).unwrap_err().contains("two formulas"));
    o.formulas = vec![f("passes.stepdown", "  ")];
    assert!(check_formulas(&o).is_err());
    o.formulas = vec![f("passes.stepdown", &"1+".repeat(FORMULA_TEXT_MAX))];
    assert!(check_formulas(&o).is_err());
    o.formulas = vec![f("passes.stepdown", "flute\n- 1")];
    assert!(check_formulas(&o).is_err());
    o.formulas = (0..=MAX_FORMULAS).map(|_| f("passes.stepdown", "1")).collect();
    assert!(check_formulas(&o).unwrap_err().contains("at most"));
}

#[test]
fn a_switched_strategy_drops_its_stale_formulas_and_names_them() {
    let mut o = op(pocket(passes()));
    o.formulas = vec![f("passes.stepdown", "flute"), f("passes.height_refs.bottom.offset", "-flute"), f("no.such.box", "1")];
    let dropped = drop_stale_formulas(&mut o);
    assert_eq!(dropped, vec!["passes.height_refs.bottom.offset".to_string(), "no.such.box".to_string()]);
    assert_eq!(o.formulas, vec![f("passes.stepdown", "flute")]);
    assert_eq!(check_formulas(&o), Ok(()));
    // Nothing stale: nothing dropped.
    assert!(drop_stale_formulas(&mut o).is_empty());
}

#[test]
fn a_worked_out_number_goes_into_its_box_in_mm_whatever_unit_it_was_typed_in() {
    let mut kind = pocket(passes());
    // 0.5 typed in an inch design and 12.7 typed in an mm design are the same box value.
    let inch = 0.5 * FormulaUnit::Inch.mm();
    let mm = 12.7 * FormulaUnit::Mm.mm();
    assert!((inch - mm).abs() < 1e-12);
    set_formula_value(&mut kind, "passes.stepdown", inch).unwrap();
    assert_eq!(formula_value(&kind, "passes.stepdown"), Some(12.7));
    set_formula_value(&mut kind, "passes.feed_height", 2.54).unwrap();
    assert_eq!(formula_value(&kind, "passes.feed_height"), Some(2.54));
    assert!(set_formula_value(&mut kind, "passes.stepdown", f64::NAN).is_err());
    assert!(set_formula_value(&mut kind, "passes.height_refs.bottom.offset", -3.0).is_err(), "no height refs: no offset box");
    assert!(set_formula_value(&mut kind, "passes.top", 3.0).is_err());
    assert_eq!(formula_value(&kind, "passes.top"), None);
}

#[test]
fn hostile_names_and_text_never_panic_and_never_pass_unknown_names() {
    // A fixed pseudo-random run (no dependency), the same every time.
    struct Rng(u64);
    impl Rng {
        fn next(&mut self, below: usize) -> usize {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            usize::try_from(self.0 % below.max(1) as u64).unwrap_or(0)
        }
        fn word(&mut self, pool: &[char], longest: usize) -> String {
            let n = self.next(longest);
            (0..n).map(|_| pool[self.next(pool.len())]).collect()
        }
    }
    let mut rng = Rng(0x2545_f491_4f6c_dd1d);
    let pool: Vec<char> = "passes.stepdownheight_refs.offset\u{0}\u{7f}\n\t()*/+-^\u{e9}\u{1f4a5}0123456789 ".chars().collect();
    let mut o = op(pocket(passes()));
    for _ in 0..2000 {
        let field = if rng.next(3) == 0 { FORMULA_FIELDS[rng.next(FORMULA_FIELDS.len())].to_string() } else { rng.word(&pool, 40) };
        let text = rng.word(&pool, 260);
        o.formulas = vec![Formula { field: field.clone(), text, unit: FormulaUnit::Mm }];
        let checked = check_formulas(&o);
        if !FORMULA_FIELDS.contains(&field.as_str()) {
            assert!(checked.is_err(), "unknown name {field:?} passed");
        }
        let json = serde_json::to_value(&o).unwrap();
        assert_eq!(serde_json::from_value::<Operation>(json).unwrap(), o);
        let mut stale = o.clone();
        let _ = drop_stale_formulas(&mut stale);
        let mut kind = o.kind.clone();
        let wild = [f64::NAN, f64::INFINITY, -1e308, 0.0, 3.5][rng.next(5)];
        let _ = set_formula_value(&mut kind, &field, wild);
        let _ = formula_value(&kind, &field);
    }
}

#[test]
fn a_formula_not_used_is_a_setup_warning_that_goes_with_its_operation() {
    use solidcraft_cam_model::{SetupFinding, field_words};
    let f = SetupFinding::FormulaNotUsed { operation: "o1".into(), field: "passes.stepdown".into(), why: "no tool word \"flutes\"".into() };
    let json = serde_json::to_value(&f).unwrap();
    assert_eq!(json["kind"], "formula_not_used");
    assert_eq!(serde_json::from_value::<SetupFinding>(json).unwrap(), f);
    assert_eq!(field_words("passes.height_refs.bottom.offset"), "bottom height");
    assert_eq!(field_words("\u{0}hostile"), "a box");
    assert!(FORMULA_FIELDS.iter().all(|f| field_words(f) != "a box"), "every box has words");
}
