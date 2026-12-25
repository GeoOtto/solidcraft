//! Stock given as an amount added to the part goes with the part; typed stock stays and is said.

use serde_json::Value;
use solidcraft_derive::json;

use super::*;

fn run(s: &mut Session, id: &str, params: Value) -> Value {
    s.execute(id, &params).unwrap_or_else(|e| panic!("{id} {params}: {e}"))
}

/// A 12 x 4 x 1 in part in an inch design, and the box feature that makes it. The sizes in
/// `stock_around`, `stock_fixed` and a feature's `set` are in mm whatever the design's unit.
fn plate() -> (Session, Value) {
    let mut s = Session::default();
    run(&mut s, "document.units", json!({"units": "in"}));
    run(&mut s, "solid.box", json!({"length": 12, "width": 4, "height": 1, "body_name": "Part"}));
    let feature = json!(s.doc.features.last().unwrap().id);
    (s, feature)
}

/// The program, to change it behind the commands' backs.
fn program(s: &mut Session) -> &mut solidcraft_doc::manufacture::Manufacture {
    std::sync::Arc::make_mut(&mut s.doc_mut().manufacture)
}

/// The stock's size, in.
fn size(s: &Session, setup: usize) -> [f64; 3] {
    let (lo, hi) = match &s.doc.manufacture.setups[setup].stock {
        Stock::Box { min, max, .. } => (*min, *max),
        Stock::Cylinder { radius: r, z_min, z_max, .. } | Stock::Tube { outer_radius: r, z_min, z_max, .. } => ([-r, -r, *z_min], [*r, *r, *z_max]),
        other => panic!("{other:?}"),
    };
    std::array::from_fn(|k| (hi[k] - lo[k]) / 25.4)
}

fn close(a: [f64; 3], b: [f64; 3]) -> bool {
    a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-6)
}

#[test]
fn stock_added_to_the_part_grows_with_it_in_one_undo_step() {
    let (mut s, feature) = plate();
    run(&mut s, "cam.setup.create", json!({"part_bodies": ["Part"], "stock_around": {"side": 3.175, "top": 1.27, "bottom": 2.54}}));
    run(&mut s, "cam.setup.create", json!({"part_bodies": ["Part"], "stock_around": {"shape": "tube", "side": 3.175, "inner_diameter": 12.7}}));
    assert!(close(size(&s, 0), [12.25, 4.25, 1.15]), "{:?}", size(&s, 0));
    let steps = s.undo.len();
    run(&mut s, "timeline.edit", json!({"feature": feature, "set": {"length": 381.0}}));
    assert!(close(size(&s, 0), [15.25, 4.25, 1.15]), "the box follows: {:?}", size(&s, 0));
    let across = 2.0 * (7.5f64.hypot(2.0) + 0.125);
    assert!(close(size(&s, 1), [across, across, 1.0]), "so does the tube: {:?}", size(&s, 1));
    assert!(matches!(s.doc.manufacture.setups[1].stock, Stock::Tube { inner_radius, .. } if (inner_radius - 6.35).abs() < 1e-9), "with its bore");
    assert_eq!(s.undo.len(), steps + 1, "one step");
    let revision = s.doc_revision();
    run(&mut s, "edit.undo", json!({}));
    assert!(close(size(&s, 0), [12.25, 4.25, 1.15]), "one undo takes both back");
    assert!(s.doc_revision() > revision, "and what is kept by the design's revision is worked out again");
    run(&mut s, "edit.redo", json!({}));
    assert!(close(size(&s, 0), [15.25, 4.25, 1.15]), "and redo brings both");
    run(&mut s, "timeline.edit", json!({"feature": feature, "set": {"length": 254.0}}));
    assert!(close(size(&s, 0), [10.25, 4.25, 1.15]), "it shrinks too: {:?}", size(&s, 0));
}

/// A change inside the part leaves the stock, to the last digit, and with it every toolpath's key.
#[test]
fn a_hole_in_the_part_leaves_its_stock_as_it_was() {
    let (mut s, _) = plate();
    run(&mut s, "cam.setup.create", json!({"part_bodies": ["Part"], "stock_around": {"side": 3.175}}));
    let was = s.doc.manufacture.clone();
    run(&mut s, "solid.cylinder", json!({"diameter": 1, "height": 3, "base": [50.0, 50.0, -20.0], "operation": "cut", "body_name": "Part"}));
    assert_eq!(s.doc.manufacture, was);
}

/// Under an open sketch the part is rolled back to before it, and the stock stays as it is; the
/// finished sketch takes it along, also where the design is evaluated only later.
#[test]
fn a_finished_sketch_takes_the_stock_along() {
    for later in [false, true] {
        let mut s = Session::default();
        run(&mut s, "document.units", json!({"units": "in"}));
        run(&mut s, "sketch.create", json!({"plane": "XY", "name": "Outline"}));
        let points = json!([[0, 0], [304.8, 0], [304.8, 101.6], [0, 101.6]]);
        let line = run(&mut s, "sketch.line", json!({"points": points, "closed": true}));
        let first = line["created"]["curves"][0].as_str().unwrap().to_string();
        run(&mut s, "sketch.finish", json!({}));
        run(&mut s, "solid.extrude", json!({"distance": 1}));
        run(&mut s, "cam.setup.create", json!({"part_bodies": ["Body1"], "stock_around": {"side": 3.175}}));
        assert!(close(size(&s, 0), [12.25, 4.25, 1.0]), "{:?}", size(&s, 0));

        run(&mut s, "sketch.edit", json!({"sketch": "Outline"}));
        run(&mut s, "sketch.move_point", json!({"point": format!("{first}.end"), "to": [381, 0]}));
        assert!(close(size(&s, 0), [12.25, 4.25, 1.0]), "still sketching: {:?}", size(&s, 0));
        if later {
            s.leaves_evaluation = &["sketch.finish"];
        }
        run(&mut s, "sketch.finish", json!({}));
        s.leaves_evaluation = &[];
        let steps = s.undo.len();
        run(&mut s, "model.faces", json!({"body": "Body1"}));
        assert!(close(size(&s, 0), [15.25, 4.25, 1.0]), "evaluated later: {later}: {:?}", size(&s, 0));
        assert_eq!(s.undo.len(), steps, "no step of its own");
    }
}

#[test]
fn typed_stock_stays_and_is_said_when_the_part_outgrows_it() {
    let (mut s, feature) = plate();
    run(&mut s, "cam.setup.create", json!({"part_bodies": ["Part"], "stock_fixed": {"size": [317.5, 114.3, 31.75], "top": 1.27}}));
    let past = |s: &Session| part_past_stock(s, &s.doc.manufacture.setups[0]);
    assert_eq!(past(&s), None);
    run(&mut s, "timeline.edit", json!({"feature": feature, "set": {"length": 381.0}}));
    assert!(close(size(&s, 0), [12.5, 4.5, 1.25]), "as typed");
    // The part grows from one end: 15 in long in a 12.5 in blank centered on the 12 in one.
    assert!(matches!(past(&s), Some(SetupFinding::PartPastStock { by }) if (by / 25.4 - 2.75).abs() < 1e-6), "{:?}", past(&s));
    assert!(past(&s).unwrap().is_red());
}

/// The fixtures can't hold the stock the part now asks for: the part's change goes through, and
/// the stock stays with the part said to stick out.
#[test]
fn a_part_the_fixtures_cant_hold_is_still_changed() {
    let (mut s, feature) = plate();
    run(&mut s, "cam.setup.create", json!({"part_bodies": ["Part"], "stock_around": {"side": 3.175}}));
    program(&mut s).setups[0].part_bodies = vec!["Gone".into()];
    run(&mut s, "timeline.edit", json!({"feature": feature, "set": {"length": 381.0}}));
    assert!(close(size(&s, 0), [12.25, 4.25, 1.0]), "nothing to measure, so the stock stays");
    program(&mut s).setups[0].part_bodies = vec!["Part".into()];
    assert!(part_past_stock(&s, &s.doc.manufacture.setups[0]).is_some());
}

/// The heights of an operation of the first setup: top, bottom, clearance and retract, in.
fn heights(s: &Session, op: usize) -> [f64; 4] {
    let p = super::super::manufacture_heights::passes_of(&s.doc.manufacture.setups[0].operations[op].kind).unwrap();
    [p.top, p.bottom, p.clearance_height, p.retract_height].map(|z| z / 25.4)
}

fn at_heights(s: &Session, op: usize, want: [f64; 4]) -> bool {
    heights(s, op).iter().zip(want).all(|(a, b)| (a - b).abs() < 1e-6)
}

/// Gives an operation the heights the form saves: a top on the stock's top at `top`, a clearance
/// and retract over it, theirs nobody's or typed.
fn set_heights(s: &mut Session, op: usize, top: f64, nobody_typed: bool) {
    use solidcraft_doc::manufacture::model::{HeightFrom, HeightRef, HeightRefs};
    let kind = &mut program(s).setups[0].operations[op].kind;
    let p = super::super::manufacture_heights::passes_mut(kind).unwrap();
    let at = |z: f64, follows| HeightRef { from: HeightFrom::Absolute, offset: z * 25.4, follows, lost_over_top: None };
    p.height_refs = Some(Box::new(HeightRefs {
        top: at(top, false),
        bottom: at(top - 0.05, false),
        clearance: at(top + 0.6, nobody_typed),
        retract: at(top + 0.2, nobody_typed),
    }));
    (p.top, p.bottom, p.clearance_height, p.retract_height) = (top * 25.4, (top - 0.05) * 25.4, (top + 0.6) * 25.4, (top + 0.2) * 25.4);
}

/// Verify Vera, 2026-12-23: the part grows 1 in up. A top on the stock's top and rapids nobody
/// typed go up with it, so Face starts on the new top, stops at the new part, and no rapid runs through the new stock; a
/// typed rapid stays where it was typed and the operation is named.
#[test]
fn heights_go_up_with_the_stocks_top_and_typed_ones_are_said() {
    let (mut s, feature) = plate();
    run(
        &mut s,
        "cam.tools.add",
        json!({"tools": [{"id": "fm", "number": 1, "length_offset": 1, "diameter_offset": 1, "kind": "face_mill", "description": "fm", "vendor": null,
            "product_id": null, "diameter": 76.2, "corner_radius": 0.0, "tip_angle": null, "flute_length": 38.1, "shoulder_length": 40.0,
            "body_length": 50.8, "overall_length": 101.6, "shaft_diameter": 76.2, "flutes": 5, "thread_pitch": null, "material": "carbide",
            "coolant": "flood", "holder": null, "presets": []}]}),
    );
    let setup = run(&mut s, "cam.setup.create", json!({"part_bodies": ["Part"], "stock_around": {"top": 1.27}}))["setup"].clone();
    for _ in 0..2 {
        let passes = json!({"top": 0.0, "bottom": -1.0, "stepdown": 1.0, "stepover": 40.0, "radial_stock_to_leave": 0.0, "axial_stock_to_leave": 0.0,
            "clearance_height": 15.0, "retract_height": 5.0, "ramp_angle": null, "lead_radius": 0.0});
        let kind = json!({"kind": "three_axis", "strategy": "face", "passes": passes});
        let p = json!({"setup": setup, "tool": "fm", "kind": kind, "spindle_rpm": 1000.0, "cutting_feed": 250.0, "plunge_feed": 100.0});
        run(&mut s, "cam.operation.create", p);
    }
    let top = match &s.doc.manufacture.setups[0].stock {
        Stock::Box { max, .. } => max[2] / 25.4,
        other => panic!("{other:?}"),
    };
    set_heights(&mut s, 0, top, true);
    set_heights(&mut s, 1, top, false);

    run(&mut s, "timeline.edit", json!({"feature": feature, "set": {"height": 50.8}}));
    assert!(close(size(&s, 0), [12.0, 4.0, 2.05]), "{:?}", size(&s, 0));
    assert!(at_heights(&s, 0, [top + 1.0, top + 0.95, top + 1.6, top + 1.2]), "all go along, the bottom with the part: {:?}", heights(&s, 0));
    assert!(at_heights(&s, 1, [top + 1.0, top + 0.95, top + 0.6, top + 0.2]), "the typed rapids stay: {:?}", heights(&s, 1));
    let setup = &s.doc.manufacture.setups[0];
    let second = setup.operations[1].id.clone();
    assert!(
        matches!(&setup.findings[..], [SetupFinding::OperationsNotFollowed { operations, .. }] if *operations == [second]),
        "only the typed one is named: {:?}",
        setup.findings
    );

    // Down again: the top goes back on the stock, and no rapid comes down by itself.
    run(&mut s, "timeline.edit", json!({"feature": feature, "set": {"height": 25.4}}));
    assert!(at_heights(&s, 0, [top, top - 0.05, top + 1.6, top + 1.2]), "{:?}", heights(&s, 0));
}

/// A design whose part changed before stock followed it says so until then, is sized again with
/// the next change to the part, and says from what to what.
#[test]
fn stock_an_older_design_left_behind_catches_up_and_says_so() {
    let (mut s, feature) = plate();
    run(&mut s, "cam.setup.create", json!({"part_bodies": ["Part"], "stock_around": {"side": 3.175}}));
    if let Stock::Box { max, .. } = &mut program(&mut s).setups[0].stock {
        max[0] -= 25.4;
    }
    let behind = |s: &Session| stock_finding(s, &s.doc.manufacture.setups[0]);
    assert!(matches!(behind(&s), Some(SetupFinding::StockBehind { why, .. }) if why.is_empty()), "{:?}", behind(&s));
    run(&mut s, "document.units", json!({"units": "mm"}));
    run(&mut s, "document.units", json!({"units": "in"}));
    assert!(close(size(&s, 0), [11.25, 4.25, 1.0]), "nothing of the part changed: {:?}", size(&s, 0));
    run(&mut s, "timeline.edit", json!({"feature": feature, "set": {"length": 381.0}}));
    assert!(close(size(&s, 0), [15.25, 4.25, 1.0]));
    assert_eq!(behind(&s), None);
    let said = s.doc.manufacture.setups[0].findings.clone();
    assert!(
        matches!(&said[..], [SetupFinding::StockCaughtUp { from, to }] if (from[0] / 25.4 - 11.25).abs() < 1e-6 && (to[0] / 25.4 - 15.25).abs() < 1e-6),
        "{said:?}"
    );
    run(&mut s, "timeline.edit", json!({"feature": feature, "set": {"length": 355.6}}));
    assert_eq!(s.doc.manufacture.setups[0].findings, said, "a stock that keeps up says nothing new");
}

/// A feature of the part that fails, and a history rolled back, leave the stock: the part then
/// lacks what they make.
#[test]
fn a_failed_feature_or_a_rolled_back_history_leaves_the_stock() {
    let (mut s, feature) = plate();
    run(&mut s, "solid.box", json!({"length": 3, "width": 4, "height": 1, "corner": [304.8, 0.0, 0.0], "operation": "join", "body_name": "Part"}));
    let end = json!(s.doc.features.last().unwrap().id);
    run(&mut s, "cam.setup.create", json!({"part_bodies": ["Part"], "stock_around": {"side": 3.175}}));
    let was = size(&s, 0);
    run(&mut s, "timeline.roll_to", json!({"feature": feature}));
    assert!(close(size(&s, 0), was), "rolled back: {:?}", size(&s, 0));
    assert_eq!(stock_finding(&s, &s.doc.manufacture.setups[0]), None, "nothing is said of half a part");
    run(&mut s, "timeline.rollback", json!({"position": "end"}));
    assert!(close(size(&s, 0), was), "and back at the end: {:?}", size(&s, 0));

    run(&mut s, "solid.fillet", json!({"edges": [[381.0, 50.0, 25.4]], "radius": 0.5, "name": "Rounded"}));
    // The round loses the end it is on.
    run(&mut s, "timeline.suppress", json!({"feature": end, "suppressed": true}));
    run(&mut s, "timeline.edit", json!({"feature": feature, "set": {"width": 152.4}, "allow_errors": true}));
    assert!(close(size(&s, 0), was), "a feature failed: {:?}", size(&s, 0));
    let said = stock_finding(&s, &s.doc.manufacture.setups[0]);
    assert!(matches!(&said, Some(SetupFinding::StockBehind { why, .. }) if why == "Rounded failed"), "{said:?}");
}

/// A 12 x 4 x 1 in part drawn and extruded, with a second feature after its sketch, and a setup of
/// stock 1/8 in round it. Gives the outline's first line.
fn drawn_plate() -> (Session, String) {
    let mut s = Session::default();
    run(&mut s, "document.units", json!({"units": "in"}));
    run(&mut s, "sketch.create", json!({"plane": "XY", "name": "Outline"}));
    let points = json!([[0, 0], [304.8, 0], [304.8, 101.6], [0, 101.6]]);
    let line = run(&mut s, "sketch.line", json!({"points": points, "closed": true}));
    let first = line["created"]["curves"][0].as_str().unwrap().to_string();
    run(&mut s, "sketch.finish", json!({}));
    run(&mut s, "solid.extrude", json!({"distance": 1}));
    run(&mut s, "cam.setup.create", json!({"part_bodies": ["Body1"], "stock_around": {"side": 3.175}}));
    assert!(close(size(&s, 0), [12.25, 4.25, 1.0]), "{:?}", size(&s, 0));
    (s, first)
}

/// Verify Vera, 2026-12-24: a canceled sketch puts the design back, and what is kept by its
/// revision (the setup's mark, the checked toolpaths) is worked out again without another edit.
#[test]
fn a_canceled_sketch_leaves_the_stock_and_nothing_kept_from_it() {
    let (mut s, first) = drawn_plate();
    run(&mut s, "sketch.edit", json!({"sketch": "Outline"}));
    run(&mut s, "sketch.move_point", json!({"point": format!("{first}.end"), "to": [381, 0]}));
    let changed = s.doc_revision();
    run(&mut s, "sketch.cancel", json!({}));
    assert!(s.doc_revision() > changed, "the design is not the one that was changed");
    assert!(close(size(&s, 0), [12.25, 4.25, 1.0]), "{:?}", size(&s, 0));
    assert_eq!(standing(&s, &s.doc.manufacture.setups[0]).unwrap().0, None);
}

/// Finish with nothing changed is no change: stock an older design left behind stays, and still
/// says so, instead of moving inside the undo step before. A sketch that did change the part takes
/// it along and says from what to what.
#[test]
fn only_a_sketch_that_changed_the_part_moves_its_stock() {
    let (mut s, first) = drawn_plate();
    if let Stock::Box { max, .. } = &mut program(&mut s).setups[0].stock {
        max[0] -= 25.4;
    }
    run(&mut s, "sketch.edit", json!({"sketch": "Outline"}));
    run(&mut s, "sketch.finish", json!({}));
    run(&mut s, "model.faces", json!({"body": "Body1"}));
    assert!(close(size(&s, 0), [11.25, 4.25, 1.0]), "nothing was drawn: {:?}", size(&s, 0));
    assert!(matches!(stock_finding(&s, &s.doc.manufacture.setups[0]), Some(SetupFinding::StockBehind { .. })));

    run(&mut s, "sketch.edit", json!({"sketch": "Outline"}));
    run(&mut s, "sketch.move_point", json!({"point": format!("{first}.end"), "to": [381, 0]}));
    run(&mut s, "sketch.finish", json!({}));
    run(&mut s, "model.faces", json!({"body": "Body1"}));
    assert!(close(size(&s, 0), [15.25, 4.25, 1.0]), "{:?}", size(&s, 0));
    let said = &s.doc.manufacture.setups[0].findings;
    assert!(matches!(&said[..], [SetupFinding::StockCaughtUp { from, .. }] if (from[0] / 25.4 - 11.25).abs() < 1e-6), "{said:?}");
}

/// A sketch finished by the next edit leaves one undo step a change, and the stock is in the last
/// one: undo to a change in between has the part without its stock, which is said; undo of them all
/// has both as they were.
#[test]
fn undo_through_a_sketchs_changes_says_the_stock_is_behind_only_in_between() {
    let (mut s, first) = drawn_plate();
    run(&mut s, "sketch.edit", json!({"sketch": "Outline"}));
    let steps = s.undo.len();
    for to in [330.2, 381.0] {
        run(&mut s, "sketch.move_point", json!({"point": format!("{first}.end"), "to": [to, 0]}));
    }
    run(&mut s, "solid.box", json!({"length": 1, "width": 1, "height": 1, "corner": [0.0, 300.0, 0.0], "body_name": "Other"}));
    assert_eq!((s.active_sketch, s.doc.marker), (None, None));
    assert!(close(size(&s, 0), [15.25, 4.25, 1.0]), "{:?}", size(&s, 0));
    let mut said = Vec::new();
    while s.undo.len() > steps {
        run(&mut s, "edit.undo", json!({}));
        run(&mut s, "model.faces", json!({"body": "Body1"}));
        said.push((size(&s, 0)[0], standing(&s, &s.doc.manufacture.setups[0]).unwrap().0.is_some()));
    }
    // The box alone, then a change of the sketch at a time.
    let want = [(15.25, false), (12.25, true), (12.25, false)];
    assert!(said.len() == want.len() && said.iter().zip(want).all(|(a, b)| (a.0 - b.0).abs() < 1e-6 && a.1 == b.1), "{said:?}");
}

/// A 4 in face mill's facing with typed heights (in), its rapids nobody's or typed.
fn face_op(s: &mut Session, setup: &Value, [top, bottom, clearance, retract]: [f64; 4], nobody_typed: bool) -> String {
    use solidcraft_doc::manufacture::model::{HeightFrom, HeightRef, HeightRefs};
    if s.doc.manufacture.tools.is_empty() {
        run(
            s,
            "cam.tools.add",
            json!({"tools": [{"id": "em", "number": 1, "length_offset": 1, "diameter_offset": 1, "kind": "flat_end_mill", "description": "em", "vendor": null,
                "product_id": null, "diameter": 12.7, "corner_radius": 0.0, "tip_angle": null, "flute_length": 76.2, "shoulder_length": 80.0,
                "body_length": 90.0, "overall_length": 120.0, "shaft_diameter": 12.7, "flutes": 5, "thread_pitch": null, "material": "carbide",
                "coolant": "flood", "holder": null, "presets": []}]}),
        );
    }
    let passes = json!({"top": top * 25.4, "bottom": bottom * 25.4, "stepdown": 1.0, "stepover": 5.0, "radial_stock_to_leave": 0.0,
        "axial_stock_to_leave": 0.0, "clearance_height": clearance * 25.4, "retract_height": retract * 25.4, "ramp_angle": null, "lead_radius": 0.0});
    let kind = json!({"kind": "three_axis", "strategy": "face", "passes": passes});
    let p = json!({"setup": setup, "tool": "em", "kind": kind, "spindle_rpm": 1000.0, "cutting_feed": 250.0, "plunge_feed": 100.0});
    let id = run(s, "cam.operation.create", p)["operation"].as_str().unwrap().to_string();
    let op = program(s).setups.iter_mut().flat_map(|x| &mut x.operations).find(|o| o.id == id).unwrap();
    let at = |z: f64, follows| HeightRef { from: HeightFrom::Absolute, offset: z * 25.4, follows, lost_over_top: None };
    super::super::manufacture_heights::passes_mut(&mut op.kind).unwrap().height_refs = Some(Box::new(HeightRefs {
        top: at(top, false),
        bottom: at(bottom, false),
        clearance: at(clearance, nobody_typed),
        retract: at(retract, nobody_typed),
    }));
    id
}

/// The toolpaths `setup` says kept their old numbers.
fn not_followed(s: &Session, setup: usize) -> Vec<String> {
    let of = |f: &SetupFinding| if let SetupFinding::OperationsNotFollowed { operations, .. } = f { operations.clone() } else { Vec::new() };
    s.doc.manufacture.setups[setup].findings.iter().flat_map(of).collect()
}

/// The part gets 1 in thicker away from the tool: a cut that went .02 past its bottom no longer
/// goes through and is named; one that ends on the bottom goes along, and a pocket's floor stays.
#[test]
fn a_cut_that_no_longer_goes_through_the_part_is_said() {
    let (mut s, feature) = plate();
    let down = json!({"origin": [0.0, 0.0, 0.0], "x_axis": [1.0, 0.0, 0.0], "z_axis": [0.0, 0.0, -1.0]});
    let setup = run(&mut s, "cam.setup.create", json!({"part_bodies": ["Part"], "wcs": down, "stock_around": {"bottom": 2.54}}))["setup"].clone();
    let through = face_op(&mut s, &setup, [0.0, -1.02, 0.6, 0.2], true);
    face_op(&mut s, &setup, [0.0, -1.0, 0.6, 0.2], true);
    face_op(&mut s, &setup, [0.0, -0.5, 0.6, 0.2], true);
    run(&mut s, "timeline.edit", json!({"feature": feature, "set": {"height": 50.8}}));
    assert!(close(size(&s, 0), [12.0, 4.0, 2.1]), "{:?}", size(&s, 0));
    let bottoms = [0, 1, 2].map(|i| heights(&s, i)[1]);
    assert!(bottoms.iter().zip([-1.02, -2.0, -0.5]).all(|(a, b)| (a - b).abs() < 1e-6), "{bottoms:?}");
    assert_eq!(not_followed(&s, 0), [through]);
}

/// Rapids measured from a vise face go up with the stock, in case the face is gone. The toolpath is
/// named all the same: the face may still be there, and then they are under the new stock.
#[test]
fn rapids_from_a_vise_face_go_up_with_the_stock_and_are_said() {
    use solidcraft_doc::manufacture::model::HeightFrom;
    let (mut s, feature) = plate();
    let setup = run(&mut s, "cam.setup.create", json!({"part_bodies": ["Part"], "stock_around": {"top": 1.27}}))["setup"].clone();
    let id = face_op(&mut s, &setup, [1.05, 1.0, 1.65, 1.25], true);
    let refs =
        super::super::manufacture_heights::passes_mut(&mut program(&mut s).setups[0].operations[0].kind).unwrap().height_refs.as_mut().unwrap();
    for r in [&mut refs.clearance, &mut refs.retract] {
        r.from = HeightFrom::FixtureFace { fixture: "vise-1".into(), body: "Jaw".into(), face: "f1".into() };
    }
    let was = heights(&s, 0);
    run(&mut s, "timeline.edit", json!({"feature": feature, "set": {"height": 50.8}}));
    assert!(at_heights(&s, 0, was.map(|z| z + 1.0)), "{:?}", heights(&s, 0));
    assert_eq!(not_followed(&s, 0), [id]);
}

/// The second setup cuts what the first left. Its stock grew up to 1 in, so its rapids nobody typed
/// go over it and its typed ones, now in the stock, are named.
#[test]
fn a_later_setups_rapids_go_over_the_stock_the_first_one_grew() {
    let (mut s, feature) = plate();
    let first = run(&mut s, "cam.setup.create", json!({"part_bodies": ["Part"], "stock_around": {"top": 1.27}}))["setup"].clone();
    let wcs = json!({"origin": [0.0, 0.0, 0.0], "x_axis": [1.0, 0.0, 0.0], "z_axis": [0.0, 0.0, 1.0]});
    let second =
        run(&mut s, "cam.setup.create", json!({"part_bodies": ["Part"], "wcs": wcs, "stock": {"kind": "from_setup", "setup": first}}))["setup"]
            .clone();
    face_op(&mut s, &second, [0.9, 0.8, 1.65, 1.25], true);
    let typed = face_op(&mut s, &second, [0.9, 0.8, 1.65, 1.25], false);
    face_op(&mut s, &second, [0.9, 0.8, 9.0, 8.0], false);
    run(&mut s, "timeline.edit", json!({"feature": feature, "set": {"height": 50.8}}));
    let op = |i: usize| super::super::manufacture_heights::passes_of(&s.doc.manufacture.setups[1].operations[i].kind).unwrap();
    let rapids = [0, 1, 2].map(|i| [op(i).clearance_height, op(i).retract_height].map(|z| z / 25.4));
    let want = [[2.65, 2.25], [1.65, 1.25], [9.0, 8.0]];
    assert!(rapids.iter().flatten().zip(want.iter().flatten()).all(|(a, b)| (a - b).abs() < 1e-6), "{rapids:?}");
    assert_eq!(not_followed(&s, 1), [typed]);
}
