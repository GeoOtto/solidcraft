//! A person's own defaults: what is kept, what a new form opens with, and the right-click.

use serde_json::{Value, json};
use solidcraft_engine::Session;
use solidcraft_engine::doc::manufacture::model::probe::{ProbeKind, ProbeUpdate};

use super::*;
use crate::scenario::Harness;
use crate::{Services, SolveApp};

/// An inch job with a 1/2" and a 1/4" end mill and a 1/4" drill, all with 1" flutes.
fn job() -> (SolveApp, String) {
    let mut app = SolveApp::new(Session::default(), Services::default());
    let mut run = |id: &str, params: Value| app.run(id, params.clone()).unwrap_or_else(|e| panic!("{id} {params}: {e}"));
    run("document.units", json!({"units": "in"}));
    run("solid.box", json!({"length": "4 in", "width": "3 in", "height": "1 in", "body_name": "Part"}));
    let setup = run("cam.setup.create", json!({}))["setup"].as_str().expect("a setup").to_string();
    for (id, number, kind, d) in [("half", 1, "flat_end_mill", 12.7), ("quarter", 2, "flat_end_mill", 6.35), ("drill", 3, "drill", 6.35)] {
        let tool = json!({
            "id": id, "number": number, "length_offset": number, "diameter_offset": number,
            "kind": kind, "description": id, "vendor": null, "product_id": null,
            "diameter": d, "corner_radius": 0.0, "tip_angle": if kind == "drill" { Some(118f64.to_radians()) } else { None },
            "flute_length": 25.4, "shoulder_length": 25.4, "body_length": 50.8, "overall_length": 76.2,
            "shaft_diameter": d, "flutes": 3, "thread_pitch": null, "material": "carbide", "coolant": "flood",
            "holder": null, "presets": []
        });
        run("cam.tools.add", json!({"tools": [tool]}));
    }
    (app, setup)
}

fn new_form(app: &mut SolveApp, setup: &str, s: StrategyChoice, tool: &str) -> OperationForm {
    let program = app.run("cam.program", json!({})).expect("the program")["program"].clone();
    let doc = &app.session.doc;
    let mut form = OperationForm::new(doc, &program, setup, s).seeded(doc, &program, None);
    pick_tool(doc, &mut form, tool);
    form
}

fn pick_tool(doc: &Document, form: &mut OperationForm, tool: &str) {
    form.tool = tool.into();
    form.take_tool(doc, doc.manufacture.tool(tool).expect("the tool"));
}

fn mm(doc: &Document, text: &str) -> f64 {
    length_input::eval(doc, text, ValueKind::Length).unwrap_or_else(|e| panic!("{text}: {e}"))
}

fn near(a: f64, b: f64) {
    assert!((a - b).abs() < 0.006, "{a}, not {b}");
}

fn saved(rows: &[(Field, StrategyChoice, Amount)]) -> Saved {
    rows.iter().map(|(f, s, a)| (key(*f, *s), a.clone())).collect()
}

#[test]
fn every_box_is_kept_under_a_word_of_its_own_that_reads_back() {
    let words: BTreeSet<&str> = Field::ALL.iter().map(|f| f.word()).collect();
    assert_eq!(words.len(), Field::ALL.len());
    let types: BTreeSet<&str> = S::ALL.iter().map(|s| word(*s)).collect();
    assert_eq!(types.len(), S::ALL.len(), "{types:?}");
    let (mut app, setup) = job();
    for &field in Field::ALL {
        if field.on_setup() {
            assert_eq!(of_key(&key(field, S::Face)), Some((Group::Setup, field)));
            continue;
        }
        let mut used = false;
        for &s in S::ALL.iter().filter(|s| field.applies(**s)) {
            used = true;
            let group = if field.every() { Group::Every } else { Group::Type(s) };
            assert_eq!(of_key(&key(field, s)), Some((group, field)));
        }
        assert!(used, "{field:?} is on no form");
        // The box is there, and as one kind of value.
        let mut form = new_form(&mut app, &setup, S::Pocket, "half");
        let held = field.get(&mut form);
        match field.measure() {
            Measure::Tick => assert!(matches!(held, Held::On(_)), "{field:?}"),
            Measure::Choice(all) => {
                assert!(matches!(held, Held::At(_)), "{field:?}");
                assert_eq!(all.len(), field.choices().len(), "{field:?}");
            }
            _ => assert!(field.text_mut(&mut form).is_some(), "{field:?}"),
        }
    }
    // A box this version doesn't know, and a box on a type that has none, are passed over.
    assert_eq!(of_key("pocket2d.not_yet"), None);
    assert_eq!(of_key("setup.radial_stock"), None);
    assert_eq!(of_key(&format!("{}.peck", word(S::Face))), None);
}

#[test]
fn one_bad_row_never_loses_the_others() {
    #[derive(Deserialize)]
    struct Kept {
        #[serde(deserialize_with = "that_read")]
        rows: Saved,
    }
    let read = |v: Value| serde_json::from_value::<Kept>(json!({"rows": v})).expect("always reads").rows;
    let rows = read(json!({
        "pocket2d.stepover": {"of_diameter": 0.4},
        "pocket2d.stepdown": {"furlongs": 3},
        "pocket2d.radial_stock": "lots",
        "later.box": {"mm": 1.0},
    }));
    assert_eq!(rows.len(), 2, "{rows:?}");
    assert_eq!(rows.get("pocket2d.stepover"), Some(&Amount::OfDiameter(0.4)));
    assert!(rows.contains_key("later.box"), "kept for the version that knows it");
    assert!(read(json!([1, 2])).is_empty());
    assert!(read(json!(null)).is_empty());
    // What is written reads back.
    let all = Saved::from([
        ("a.b".into(), Amount::On(true)),
        ("a.c".into(), Amount::Choice("climb".into())),
        ("a.d".into(), Amount::Deg(2.0)),
        ("a.e".into(), Amount::Number(3.0)),
        ("a.f".into(), Amount::Mm(0.254)),
    ]);
    assert_eq!(read(serde_json::to_value(&all).expect("writes")), all);
}

/// A new toolpath opens with the person's own values; a share follows the tool; a box typed in
/// stays; another type has none of them.
#[test]
fn a_new_toolpath_opens_with_them_and_a_share_follows_the_tool() {
    let (mut app, setup) = job();
    let mine = saved(&[
        (F::WallStock, S::Pocket, Amount::Mm(0.254)),
        (F::Stepover, S::Pocket, Amount::OfDiameter(0.3)),
        (F::Ramp, S::Pocket, Amount::On(true)),
    ]);
    let mut form = new_form(&mut app, &setup, S::Pocket, "half");
    let doc = &app.session.doc;
    follow(doc, &mut form, &mine);
    near(mm(doc, &form.radial_stock), 0.254);
    near(mm(doc, &form.stepover), 3.81);
    assert!(form.ramp && form.mine.holds(F::Stepover) && !form.mine.holds(F::FloorStock));
    // Another tool: the share follows it, the length stays.
    pick_tool(doc, &mut form, "quarter");
    follow(doc, &mut form, &mine);
    near(mm(doc, &form.stepover), 1.905);
    near(mm(doc, &form.radial_stock), 0.254);
    // Typed: kept, whatever the tool.
    form.radial_stock = "0.02".into();
    form.mine.typed.insert(F::WallStock);
    form.mine.filled.remove(&F::WallStock);
    pick_tool(doc, &mut form, "half");
    follow(doc, &mut form, &mine);
    assert_eq!(form.radial_stock, "0.02");
    // Nothing that fills boxes by itself takes one over.
    form.drive_defaults(doc);
    form.take_shop(doc);
    near(mm(doc, &form.stepover), 3.81);
}

/// Roughing's own stock to leave goes by the tool; a person's default comes before it, and Back
/// lets it go by the tool again.
#[test]
fn a_setups_own_clearance_to_fixtures_stands_over_the_persons_default() {
    // .003" set for a job in low jaws was undone by a default kept from another job.
    let (mut app, setup) = job();
    let mine = saved(&[(F::FixtureClearance, S::Pocket, Amount::Mm(2.0))]);
    let opened = |app: &mut SolveApp| {
        let mut form = new_form(app, &setup, S::Pocket, "half");
        follow(&app.session.doc, &mut form, &mine);
        // One number saved before the floor had its own stands for both.
        let read = |text: &str| mm(&app.session.doc, text);
        near(read(&form.fixture_floor), read(&form.fixture_clearance));
        read(&form.fixture_clearance)
    };
    near(opened(&mut app), 2.0);
    let avoid = |set: Value| json!({"setup": setup.as_str(), "fixture_avoid": {"set": set}});
    app.run("cam.setup.update", avoid(json!({"radial": 0.0762, "axial": 0.0762}))).unwrap();
    assert!((opened(&mut app) - 0.0762).abs() < 1e-6);
    app.run("cam.setup.update", avoid(Value::Null)).unwrap();
    near(opened(&mut app), 2.0);
    let mine = saved(&[(F::FixtureClearance, S::Pocket, Amount::Mm(2.0)), (F::FixtureFloor, S::Pocket, Amount::Mm(3.0))]);
    let mut form = new_form(&mut app, &setup, S::Pocket, "half");
    follow(&app.session.doc, &mut form, &mine);
    near(mm(&app.session.doc, &form.fixture_floor), 3.0);
}

#[test]
fn it_comes_before_the_stock_roughing_leaves_by_itself() {
    let (mut app, setup) = job();
    let mut form = new_form(&mut app, &setup, S::Adaptive, "half");
    let doc = &app.session.doc;
    form.drive_defaults(doc);
    near(mm(doc, &form.radial_stock), 0.508);
    let mut mine = saved(&[(F::WallStock, S::Adaptive, Amount::OfDiameter(0.1))]);
    follow(doc, &mut form, &mine);
    form.drive_defaults(doc);
    near(mm(doc, &form.radial_stock), 1.27);
    near(mm(doc, &form.axial_stock), 0.508);
    form.mine.asked.push((F::WallStock, Ask::Back));
    act(doc, &mut form, &mut mine);
    near(mm(doc, &form.radial_stock), 0.508);
    pick_tool(doc, &mut form, "quarter");
    follow(doc, &mut form, &mine);
    form.drive_defaults(doc);
    near(mm(doc, &form.radial_stock), 0.254);
}

/// Changing the type of a new toolpath takes the last type's defaults out again.
#[test]
fn another_type_gets_its_own_defaults_or_the_shops() {
    let (mut app, setup) = job();
    let mine = saved(&[(F::WallStock, S::Pocket, Amount::Mm(1.27))]);
    let shops = new_form(&mut app, &setup, S::Slot, "half").radial_stock;
    let mut form = new_form(&mut app, &setup, S::Pocket, "half");
    let doc = &app.session.doc;
    follow(doc, &mut form, &mine);
    near(mm(doc, &form.radial_stock), 1.27);
    form.strategy = S::Slot;
    follow(doc, &mut form, &mine);
    assert_eq!(form.radial_stock, shops);
    assert!(!form.mine.holds(F::WallStock));
}

/// "Cut both ways" as a person's own default for a 2D Adaptive says nothing about a contour: a new
/// one starts unticked, also one the Adaptive's form was turned into.
#[test]
fn a_new_open_contour_never_takes_an_adaptives_cut_both_ways() {
    let (mut app, setup) = job();
    let mine = saved(&[(F::BothWays, S::Adaptive, Amount::On(true))]);
    let mut adaptive = new_form(&mut app, &setup, S::Adaptive, "half");
    let mut contour = new_form(&mut app, &setup, S::Contour, "half");
    contour.contour_open_chain = true;
    let doc = &app.session.doc;
    follow(doc, &mut adaptive, &mine);
    follow(doc, &mut contour, &mine);
    assert!(adaptive.both_ways && !contour.both_ways);
    let half = doc.manufacture.tool("half");
    adaptive.switch_strategy(doc, half, S::Contour);
    adaptive.contour_open_chain = true;
    follow(doc, &mut adaptive, &mine);
    assert!(!adaptive.both_ways, "turned into a contour");
    adaptive.switch_strategy(doc, half, S::Adaptive);
    follow(doc, &mut adaptive, &mine);
    assert!(adaptive.both_ways, "and back");
}

/// Two boxes on one row: Tab goes from the first to the second.
#[test]
fn tab_goes_from_the_first_box_of_a_pair_to_the_second() {
    let mut h = Harness::new();
    let (app, setup) = job();
    *h.app = app;
    let form = new_form(&mut h.app, &setup, S::Pocket, "half");
    open(&mut h, form);
    let row = reveal(&mut h, tr!("ui.cam_op_stepdown"));
    let boxed = |label: &str| solidcraft_ui_registry::rect_of(&format!("dialog:control:{label}")).unwrap_or_else(|| panic!("{label}'s box"));
    let (first, second) = (boxed(tr!("ui.cam_op_stepdown")), boxed(tr!("ui.cam_op_stepover")));
    assert!((first.center().y - second.center().y).abs() < 1.0 && first.right() <= second.left(), "{first:?} {second:?}, the row at {row:?}");
    click(&mut h, first.center(), egui::PointerButton::Primary);
    let all = egui::Event::Key { key: egui::Key::A, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::COMMAND };
    let tab = egui::Event::Key { key: egui::Key::Tab, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE };
    h.frame_with(vec![all.clone()]);
    h.frame_with(vec![egui::Event::Text("0.11".into())]);
    h.frame_with(vec![tab]);
    h.frames(2);
    h.frame_with(vec![all]);
    h.frame_with(vec![egui::Event::Text("0.22".into())]);
    h.frames(2);
    let form = shown(&mut h);
    assert_eq!((form.stepdown.as_str(), form.stepover.as_str()), ("0.11", "0.22"));
}

/// Stepover and optimal load are two boxes: a pocket's own stepover is gone again on a Face come
/// to by way of a 2D Adaptive, and one typed in never keeps an own optimal load out.
#[test]
fn stepover_and_optimal_load_never_stand_in_for_each_other() {
    let (mut app, setup) = job();
    let shops = |app: &mut SolveApp, s| new_form(app, &setup, s, "half");
    let (face, adaptive) = (shops(&mut app, S::Face).stepover, shops(&mut app, S::Adaptive).optimal_load);
    let mut form = shops(&mut app, S::Pocket);
    let doc = &app.session.doc;
    let to = |form: &mut OperationForm, s, mine: &Saved| {
        form.switch_strategy(doc, doc.manufacture.tool("half"), s);
        follow(doc, form, mine);
    };
    let mine = saved(&[(F::Stepover, S::Pocket, Amount::OfDiameter(0.3))]);
    follow(doc, &mut form, &mine);
    near(mm(doc, &form.stepover), 3.81);
    to(&mut form, S::Adaptive, &mine);
    assert_eq!(form.optimal_load, adaptive);
    assert!(!form.mine.holds(F::OptimalLoad));
    to(&mut form, S::Face, &mine);
    assert_eq!(form.stepover, face);
    assert!(!form.mine.holds(F::Stepover));
    // Typed in a pocket, then a 2D Adaptive with an own load, and back.
    let mine = saved(&[(F::OptimalLoad, S::Adaptive, Amount::OfDiameter(0.15))]);
    let mut form = OperationForm::new(doc, &Value::Null, &setup, S::Pocket);
    pick_tool(doc, &mut form, "half");
    follow(doc, &mut form, &mine);
    form.stepover = "0.111 in".into();
    form.mine.typed.insert(F::Stepover);
    to(&mut form, S::Adaptive, &mine);
    near(mm(doc, &form.optimal_load), 1.905);
    assert!(form.mine.holds(F::OptimalLoad));
    to(&mut form, S::Pocket, &mine);
    assert_eq!(form.stepover, "0.111 in");
}

/// Another type starts at its own tolerance again, so one typed for the last type doesn't keep
/// the person's out.
#[test]
fn a_tolerance_typed_for_one_type_leaves_room_for_the_next_types_own() {
    let (mut app, setup) = job();
    let mine = saved(&[(F::Tolerance, S::Parallel, Amount::Mm(0.05))]);
    let mut form = new_form(&mut app, &setup, S::Adaptive3d, "half");
    let doc = &app.session.doc;
    follow(doc, &mut form, &mine);
    form.tolerance = "0.007 in".into();
    form.mine.typed.insert(F::Tolerance);
    form.switch_strategy(doc, doc.manufacture.tool("half"), S::Parallel);
    follow(doc, &mut form, &mine);
    assert!(form.mine.holds(F::Tolerance), "{}", form.tolerance);
    assert!((mm(doc, &form.tolerance) - 0.05).abs() < 1e-3, "{}", form.tolerance);
}

/// Reset all in Preferences with a new toolpath's form open: its boxes go back to the shop's and
/// lose their marks, and one typed in stays.
#[test]
fn reset_all_with_a_form_open_takes_the_marks_off() {
    let (mut app, setup) = job();
    let shops = new_form(&mut app, &setup, S::Pocket, "half");
    let mut form = new_form(&mut app, &setup, S::Pocket, "half");
    let doc = &app.session.doc;
    let mine = saved(&[
        (F::WallStock, S::Pocket, Amount::Mm(1.27)),
        (F::Stepover, S::Pocket, Amount::OfDiameter(0.3)),
        (F::Clearance, S::Pocket, Amount::Mm(50.8)),
    ]);
    follow(doc, &mut form, &mine);
    assert_ne!((&form.radial_stock, &form.clearance), (&shops.radial_stock, &shops.clearance));
    form.axial_stock = "0.033 in".into();
    form.mine.typed.insert(F::FloorStock);
    follow(doc, &mut form, &Saved::new());
    assert_eq!((&form.radial_stock, &form.stepover, &form.clearance), (&shops.radial_stock, &shops.stepover, &shops.clearance));
    assert!(form.mine.filled.is_empty() && form.mine.above == [None, None]);
    assert_eq!(form.axial_stock, "0.033 in");
}

/// A contour's stepdown left alone is saved as 0, for Generate to work out; the person's own is a
/// number they chose, and is saved as that.
#[test]
fn an_own_stepdown_is_saved_as_its_number() {
    let (mut app, setup) = job();
    let mine = saved(&[(F::Stepdown, S::Contour, Amount::Mm(5.08))]);
    let mut form = new_form(&mut app, &setup, S::Contour, "half");
    form.geometry = vec!["Part::F1:+z|F1:-x".into()];
    (form.spindle_rpm, form.cutting_feed, form.plunge_feed) = ("6000".into(), "50".into(), "20".into());
    let doc = &app.session.doc;
    let stepdown = |form: &OperationForm| form.command(doc).expect("reads").1["kind"]["passes"]["stepdown"].as_f64();
    follow(doc, &mut form, &Saved::new());
    form.drive_defaults(doc);
    assert_eq!(stepdown(&form), Some(0.0), "{}", form.stepdown);
    follow(doc, &mut form, &mine);
    form.drive_defaults(doc);
    near(stepdown(&form).expect("a number"), 5.08);
}

/// A toolpath opened as it was saved shows its own numbers, whatever the person's defaults are
/// (the coordinator's rule, and what every PC must agree on).
#[test]
fn a_saved_toolpath_is_never_changed() {
    let (mut app, setup) = job();
    let mut form = new_form(&mut app, &setup, S::Pocket, "half");
    form.editing = Some("op1".into());
    form.radial_stock = "0.001".into();
    form.stepover = "0.111".into();
    let before = format!("{:?}", (&form.radial_stock, &form.stepover, &form.stepdown, &form.clearance, &form.retract, form.ramp));
    let mine = saved(&[
        (F::WallStock, S::Pocket, Amount::Mm(0.254)),
        (F::Stepover, S::Pocket, Amount::OfDiameter(0.3)),
        (F::Ramp, S::Pocket, Amount::On(true)),
        (F::Clearance, S::Pocket, Amount::Mm(50.8)),
    ]);
    let doc = &app.session.doc;
    follow(doc, &mut form, &mine);
    follow(doc, &mut form, &mine);
    let after = format!("{:?}", (&form.radial_stock, &form.stepover, &form.stepdown, &form.clearance, &form.retract, form.ramp));
    assert_eq!(before, after);
    // Another tool for it: only what a new tool fills anyway.
    pick_tool(doc, &mut form, "quarter");
    follow(doc, &mut form, &mine);
    near(mm(doc, &form.stepover), 1.905);
    assert_eq!(form.radial_stock, "0.001");
}

/// A default can't ask for more than the tool has.
#[test]
fn a_default_is_held_to_what_the_tool_can_do() {
    let (mut app, setup) = job();
    let mine = saved(&[(F::Stepdown, S::Pocket, Amount::Mm(100.0)), (F::Stepover, S::Pocket, Amount::Mm(100.0))]);
    let mut form = new_form(&mut app, &setup, S::Pocket, "quarter");
    let doc = &app.session.doc;
    follow(doc, &mut form, &mine);
    near(mm(doc, &form.stepdown), 25.4);
    near(mm(doc, &form.stepover), 6.35);
    // Values out of range in the preferences are not used at all.
    let bad = saved(&[
        (F::WallStock, S::Pocket, Amount::Mm(-1.0)),
        (F::Stepover, S::Pocket, Amount::OfDiameter(f64::NAN)),
        (F::RampAngle, S::Pocket, Amount::Mm(2.0)),
    ]);
    let shops = new_form(&mut app, &setup, S::Pocket, "quarter");
    let mut form = new_form(&mut app, &setup, S::Pocket, "quarter");
    follow(&app.session.doc, &mut form, &bad);
    assert_eq!((&form.radial_stock, &form.stepover, &form.ramp_angle), (&shops.radial_stock, &shops.stepover, &shops.ramp_angle));
}

/// Clearance and retract are kept as heights over the top, for every type, and go on following
/// the top.
#[test]
fn the_heights_are_kept_over_the_top() {
    let (mut app, setup) = job();
    let mine = saved(&[(F::Clearance, S::Pocket, Amount::Mm(50.8)), (F::Retract, S::Pocket, Amount::Mm(25.4))]);
    assert_eq!(mine.keys().collect::<Vec<_>>(), ["all.clearance", "all.retract"]);
    for s in [S::Pocket, S::Face, S::Drill] {
        let mut form = new_form(&mut app, &setup, s, if s == S::Drill { "drill" } else { "half" });
        let doc = &app.session.doc;
        follow(doc, &mut form, &mine);
        let top = mm(doc, &form.top);
        near(mm(doc, &form.clearance) - top, 50.8);
        near(mm(doc, &form.retract) - top, 25.4);
    }
    // A clearance alone that would be under the retract gives way to it.
    let low = saved(&[(F::Clearance, S::Pocket, Amount::Mm(0.5))]);
    let mut form = new_form(&mut app, &setup, S::Pocket, "half");
    let doc = &app.session.doc;
    follow(doc, &mut form, &low);
    assert!(mm(doc, &form.clearance) >= mm(doc, &form.retract) - 1e-9);

    // Over a fixture that stands higher than the top, they are heights over the fixture: the
    // boxes, the menu's value and the shop's all count from there.
    let over = |top: f64| {
        use solidcraft_engine::schema::manufacture_toolpath::{Highest, StandsHighest};
        Some(Highest { top, by: StandsHighest::Fixture, fixture: None, fixture_name: None, at_least: None })
    };
    let mut form = new_form(&mut app, &setup, S::Pocket, "half");
    let doc = &app.session.doc;
    form.clear.set_answer(solidcraft_engine::schema::manufacture_toolpath::ClearHeights {
        clearance: over(127.0),
        retract: over(76.2),
        stock: solidcraft_engine::schema::manufacture_toolpath::StockRead::RawForNow,
        part_top: None,
        stock_top: None,
        ignored: None,
        picked_top: None,
        unread: vec![],
        guessed: vec![],
    });
    follow(doc, &mut form, &mine);
    assert!(form.take_clear(doc, false));
    near(mm(doc, &form.clearance), 127.0 + 50.8);
    near(mm(doc, &form.retract), 76.2 + 25.4);
    let Some(Amount::Mm(kept)) = as_it_stands(doc, &mut form, F::Clearance) else { panic!("a length") };
    near(kept, 50.8);
    let shops = new_form(&mut app, &setup, S::Pocket, "half");
    let doc = &app.session.doc;
    let Held::Text(shop) = shop_held(doc, &form, F::Retract) else { panic!("a text box") };
    near(mm(doc, &shop) - 76.2, mm(doc, &shops.retract) - mm(doc, &shops.top));
}

/// Make keeps the value and marks the box; Back drops it and puts the shop's in the box.
#[test]
fn make_keeps_it_and_back_goes_to_the_shops() {
    let (mut app, setup) = job();
    let shops = new_form(&mut app, &setup, S::Pocket, "half").stepover;
    let mut form = new_form(&mut app, &setup, S::Pocket, "half");
    let doc = &app.session.doc;
    let mut mine = Saved::new();
    follow(doc, &mut form, &mine);
    form.stepover = "0.2".into();
    form.mine.typed.insert(F::Stepover);
    let now = as_it_stands(doc, &mut form, F::Stepover).expect("reads");
    let share = as_a_share(doc, &form, F::Stepover, &now).expect("a share");
    assert_eq!(share, Amount::OfDiameter(0.4));
    form.mine.asked.push((F::Stepover, Ask::Make(share)));
    act(doc, &mut form, &mut mine);
    assert_eq!(mine, saved(&[(F::Stepover, S::Pocket, Amount::OfDiameter(0.4))]));
    assert!(form.mine.holds(F::Stepover));
    assert_eq!(form.stepover, "0.2");
    form.mine.asked.push((F::Stepover, Ask::Back));
    act(doc, &mut form, &mut mine);
    assert!(mine.is_empty() && !form.mine.holds(F::Stepover));
    assert_eq!(form.stepover, shops);
    // Less than nothing left on the walls is never a default.
    form.mine.asked.push((F::WallStock, Ask::Make(Amount::Mm(-0.1))));
    act(doc, &mut form, &mut mine);
    assert!(mine.is_empty());
}

/// Probe Geometry's two limits: how far a size may be off, and the most the control corrects.
#[test]
fn probe_geometry_starts_with_the_persons_own_limits() {
    let (mut app, setup) = job();
    let own = saved(&[(F::SizeTolerance, S::ProbeGeometry, Amount::Mm(0.0508)), (F::CorrectionLimit, S::ProbeGeometry, Amount::Mm(0.127))]);
    let mut form = new_form(&mut app, &setup, S::ProbeGeometry, "half");
    let doc = &app.session.doc;
    follow(doc, &mut form, &own);
    near(mm(doc, &form.probe_size_tolerance), 0.0508);
    near(mm(doc, &form.probe_limit), 0.127);
    assert!(form.mine.holds(F::SizeTolerance) && form.mine.holds(F::CorrectionLimit));
    // The most that is taken is one the toolpath takes too.
    let most = ProbeUpdate::ToolOffset { tool: "half".into(), null_band: 0.0, limit: MAX_SIZE_ERROR };
    assert_eq!(most.check(ProbeKind::Bore), Ok(()));
    for field in [F::SizeTolerance, F::CorrectionLimit] {
        assert!(typed(doc, field, "0.099").is_ok(), "{field:?}");
        assert!(typed(doc, field, "0.1").is_err() && typed(doc, field, "0").is_err(), "{field:?}");
    }
    // A probe that sets a work offset has neither.
    assert!(!F::SizeTolerance.applies(S::Probe) && !F::CorrectionLimit.applies(S::Probe));
}

#[test]
fn the_list_reads_what_is_typed() {
    let (app, _) = job();
    let doc = &app.session.doc;
    assert_eq!(typed(doc, F::Stepover, "45%"), Ok(Amount::OfDiameter(0.45)));
    assert_eq!(typed(doc, F::Stepover, "45% of tool diameter"), Ok(Amount::OfDiameter(0.45)));
    match typed(doc, F::Clearance, &words(doc, F::Clearance, &Amount::Mm(25.4))) {
        Ok(Amount::Mm(v)) => near(v, 25.4),
        other => panic!("{other:?}"),
    }
    match typed(doc, F::WallStock, "0.01") {
        Ok(Amount::Mm(v)) => near(v, 0.254),
        other => panic!("{other:?}"),
    }
    assert_eq!(typed(doc, F::RoughPasses, "3"), Ok(Amount::Number(3.0)));
    for (field, text) in [
        (F::Stepover, "140%"),
        (F::Stepover, "0"),
        (F::Stepover, "NaN%"),
        (F::WallStock, "-0.01"),
        (F::Clearance, "50%"),
        (F::RoughPasses, "2.5"),
        (F::RoughPasses, ""),
        (F::RampAngle, "200"),
        (F::Tolerance, "1"),
    ] {
        assert!(typed(doc, field, text).is_err(), "{field:?} {text}");
    }
}

/// The Preferences list says the shop's value beside each: a share where it goes by the tool.
#[test]
fn the_shops_value_is_said_as_the_shop_has_it() {
    let (app, _) = job();
    let doc = &app.session.doc;
    let shop = |s, f| shop_words(doc, Group::Type(s), f, None);
    assert_eq!(shop(S::Pocket, F::Stepover), "40% of tool diameter");
    assert_eq!(shop(S::Face, F::Stepover), "70% of tool diameter");
    assert_eq!(shop(S::Adaptive3d, F::WallStock), "4% of tool diameter");
    assert_eq!(shop(S::Pocket, F::Ramp), "off");
    for &s in S::ALL {
        for field in Field::ALL.iter().copied().filter(|f| f.applies(s)) {
            let said = shop(s, field);
            assert!(!said.contains("NaN"), "{s:?} {field:?}: {said}");
        }
    }
    assert!(shop_words(doc, Group::Every, F::Clearance, None).ends_with("above the highest point"));
}

/// The person's setup values go over the shop's; the rest of the shop's stay.
#[test]
fn a_setup_starts_with_them_over_the_shops() {
    let (app, _) = job();
    let doc = &app.session.doc;
    let shop = ShopDefaults { tenon_height: 5.0, stock_round_to: 1.0, clearance_above: 33.0, ..ShopDefaults::default() };
    assert_eq!(over_shop(doc, Some(shop.clone()), &Saved::new()), Some(shop.clone()));
    let mut mine = Saved::new();
    setup_act(doc, &mut mine, F::TenonHeight, Ask::Make(Amount::Mm(6.35)));
    setup_act(doc, &mut mine, F::StockRoundTo, Ask::Make(Amount::Mm(-3.0)));
    assert_eq!(mine.len(), 1);
    let got = over_shop(doc, Some(shop.clone()), &mine).expect("defaults");
    assert_eq!((got.tenon_height, got.stock_round_to, got.clearance_above), (6.35, 1.0, 33.0));
    setup_act(doc, &mut mine, F::TenonHeight, Ask::Back);
    assert!(mine.is_empty());
}

// ---- on screen ----

fn open(h: &mut Harness, form: OperationForm) {
    h.app.home.open = false;
    crate::manufacture_window::open(&mut h.app);
    h.app.manufacture.as_mut().expect("window open").form = Some(crate::manufacture_window::Form::Operation(Box::new(form)));
    h.frames(4);
}

fn shown(h: &mut Harness) -> &mut OperationForm {
    match h.app.manufacture.as_mut().and_then(|w| w.form.as_mut()) {
        Some(crate::manufacture_window::Form::Operation(f)) => f,
        _ => panic!("the form is open"),
    }
}

fn click(h: &mut Harness, pos: egui::Pos2, button: egui::PointerButton) {
    h.frame_with(vec![egui::Event::PointerMoved(pos)]);
    for pressed in [true, false] {
        h.frame_with(vec![egui::Event::PointerButton { pos, button, pressed, modifiers: egui::Modifiers::NONE }]);
    }
    h.frames(3);
}

fn pos([x, y]: [f64; 2]) -> egui::Pos2 {
    egui::pos2(x as f32, y as f32)
}

fn at(h: &Harness, text: &str) -> egui::Pos2 {
    let shown = || -> Vec<String> {
        let tree = h.output.accesskit_update.as_ref();
        tree.into_iter().flat_map(|t| &t.nodes).filter_map(|(_, n)| n.label().or(n.value()).map(str::to_string)).collect()
    };
    pos(h.widget(text).unwrap_or_else(|| panic!("`{text}` is on screen: {:?}", shown())))
}

/// Turn the wheel over the form until the row `text` is well inside it, and say where it is.
fn reveal(h: &mut Harness, text: &str) -> egui::Pos2 {
    for _ in 0..40 {
        let row = at(h, text);
        if (420.0..820.0).contains(&row.y) {
            return row;
        }
        h.call("ui.scroll", json!({"x": 1400.0, "y": 600.0, "delta": if row.y < 420.0 { 80 } else { -80 }}));
        h.frames(20);
    }
    panic!("`{text}` could not be scrolled into the form: at {:?}", at(h, text));
}

/// George's picture, by the mouse: right-click the box, pick the share, and the next new pocket
/// opens with it, marked, for whatever tool; Back takes it out.
#[test]
fn a_right_click_on_the_box_makes_it_the_default_and_takes_it_back() {
    let (mut app, setup) = job();
    let mut form = new_form(&mut app, &setup, S::Pocket, "half");
    // The shop programs in inches.
    app.preferences.default_units = "in".into();
    form.radial_stock = "0.0123".into();
    let mut h = Harness::new();
    *h.app = app;
    open(&mut h, form);
    let label = tr!("ui.cam_op_radial_stock");
    // On the label: the whole row answers, and nothing is a default yet.
    let row = reveal(&mut h, label);
    click(&mut h, row, egui::PointerButton::Secondary);
    let make = tr!("ui.cam_my_make", value = &length_input::shown(&h.app.session.doc, 0.0123 * 25.4)).to_string();
    let item = at(&h, &make);
    click(&mut h, item, egui::PointerButton::Primary);
    let kept = h.app.preferences.cam_my_defaults.clone();
    match kept.get(&key(F::WallStock, S::Pocket)) {
        Some(Amount::Mm(v)) => near(*v, 0.0123 * 25.4),
        other => panic!("{other:?} in {kept:?}"),
    }
    assert_eq!(kept.len(), 1);
    assert_eq!(shown(&mut h).radial_stock, "0.0123");
    // The next new one opens with it, marked, and saves with it.
    let again = {
        let program = h.app.run("cam.program", json!({})).expect("the program")["program"].clone();
        let doc = &h.app.session.doc;
        let mut form = OperationForm::new(doc, &program, &setup, S::Pocket).seeded(doc, &program, None);
        pick_tool(doc, &mut form, "quarter");
        form
    };
    open(&mut h, again);
    let doc = h.app.session.doc.clone();
    near(mm(&doc, &shown(&mut h).radial_stock.clone()), 0.0123 * 25.4);
    reveal(&mut h, label);
    let mark = crate::scenario::handle_at("cam:my-default:radial_stock").expect("the mark");
    // Right-click in the box itself, where the text menu lives too: both are there.
    click(&mut h, mark - egui::vec2(20.0, 0.0), egui::PointerButton::Secondary);
    assert!(h.widget("Paste").is_some(), "the box's own menu is kept");
    let shops = new_words(&doc, S::Pocket, F::WallStock);
    let item = at(&h, tr!("ui.cam_my_back", value = &shops).as_ref());
    click(&mut h, item, egui::PointerButton::Primary);
    assert!(h.app.preferences.cam_my_defaults.is_empty());
    assert_eq!(shown(&mut h).radial_stock, shops);
    h.frames(2);
}

/// The arrow puts back what the box had by itself and lets it follow again; the person's own
/// default comes before the shop's and is kept. A 0 is the person's.
#[test]
fn a_box_put_back_follows_again_and_a_zero_stays() {
    let (mut app, setup) = job();
    let mut form = new_form(&mut app, &setup, S::Adaptive, "half");
    let doc = &app.session.doc;
    form.drive_defaults(doc);
    let mut mine = Saved::new();
    follow(doc, &mut form, &mine);
    let by_itself = form.radial_stock.clone();
    let ask = |form: &mut OperationForm, field: Field, ask: Ask, mine: &mut Saved| {
        form.mine.asked.push((field, ask));
        act(doc, form, mine);
        form.drive_defaults(doc);
    };
    ask(&mut form, F::WallStock, Ask::Zero, &mut mine);
    assert_eq!(mm(doc, &form.radial_stock), 0.0);
    assert!(form.mine.typed.contains(&F::WallStock));
    ask(&mut form, F::WallStock, Ask::Reset, &mut mine);
    assert_eq!((&form.radial_stock, &form.filled.radial_stock), (&by_itself, &Some(by_itself.clone())), "it goes by the tool again");
    assert!(!form.mine.typed.contains(&F::WallStock));

    let mut mine = saved(&[(F::WallStock, S::Adaptive, Amount::OfDiameter(0.1))]);
    form.mine.saved.clone_from(&mine);
    form.radial_stock = "0.3".into();
    form.mine.typed.insert(F::WallStock);
    ask(&mut form, F::WallStock, Ask::Reset, &mut mine);
    near(mm(doc, &form.radial_stock), 1.27);
    assert!(form.mine.holds(F::WallStock) && mine.len() == 1, "the default is kept");

    // Clearance goes back over what stands highest, at the person's own height.
    let high = form.clearance.clone();
    form.clearance = "9".into();
    ask(&mut form, F::Clearance, Ask::Reset, &mut mine);
    assert_eq!((&form.clearance, &form.filled.clearance), (&high, &Some(high.clone())));
    assert!(reset::zero(doc, &form, F::Stepdown).is_none(), "a step of 0 is no step");
    assert!(reset::zero(doc, &form, F::FixtureClearance).is_none(), "0 there lets the tool touch the vise");
}

/// By the mouse: nothing beside a box at its default but the 0, the arrow once it was changed, and
/// neither when the pointer is elsewhere.
#[test]
fn pointing_at_a_changed_box_offers_its_default_and_zero() {
    let (mut app, setup) = job();
    let mut form = new_form(&mut app, &setup, S::Pocket, "half");
    app.preferences.default_units = "in".into();
    let first = form.radial_stock.clone();
    form.radial_stock = "0.0123".into();
    let mut h = Harness::new();
    *h.app = app;
    open(&mut h, form);
    let row = reveal(&mut h, tr!("ui.cam_op_radial_stock"));
    let (back, zero) = ("cam:box-back:radial_stock", "cam:box-zero:radial_stock");
    assert!(crate::scenario::handle_at(back).is_none() && crate::scenario::handle_at(zero).is_none());
    // Along the row from its name into its box.
    let into = (1..60).map(|k| row + egui::vec2(k as f32 * 6.0, 0.0)).find(|p| {
        h.frame_with(vec![egui::Event::PointerMoved(*p)]);
        h.frames(1);
        crate::scenario::handle_at(back).is_some()
    });
    let into = into.expect("the arrow shows in the box");
    let arrow = crate::scenario::handle_at(back).expect("the arrow");
    click(&mut h, arrow, egui::PointerButton::Primary);
    let doc = h.app.session.doc.clone();
    near(mm(&doc, &shown(&mut h).radial_stock.clone()), mm(&doc, &first));
    h.frame_with(vec![egui::Event::PointerMoved(into)]);
    shown(&mut h).radial_stock = "0.0123".into();
    h.frames(2);
    let nought = crate::scenario::handle_at(zero);
    if let Some(nought) = nought {
        click(&mut h, nought, egui::PointerButton::Primary);
        assert_eq!(mm(&doc, &shown(&mut h).radial_stock.clone()), 0.0);
    } else {
        assert_eq!(mm(&doc, &first), 0.0, "only a default of 0 needs no 0 of its own");
    }
}

/// What the box of a new toolpath holds with no default of the person's.
fn new_words(doc: &Document, s: StrategyChoice, field: Field) -> String {
    match field.get(&mut plain(doc, s, None)) {
        Held::Text(text) => text,
        other => panic!("{other:?}"),
    }
}

/// Every row of every type draws with the menu asked for on any of them, and one frame after
/// another changes nothing by itself.
#[test]
fn an_open_form_changes_nothing_by_itself() {
    let (mut app, setup) = job();
    let mine = saved(&[
        (F::WallStock, S::Pocket, Amount::Mm(0.254)),
        (F::Stepover, S::Pocket, Amount::OfDiameter(0.3)),
        (F::Stepdown, S::Adaptive3d, Amount::OfDiameter(1.0)),
        (F::Peck, S::Drill, Amount::OfDiameter(0.5)),
        (F::Clearance, S::Pocket, Amount::Mm(40.0)),
    ]);
    app.preferences.cam_my_defaults = mine.clone();
    for &s in S::ALL {
        let form = new_form(&mut app, &setup, s, if s == S::Drill { "drill" } else { "half" });
        let mut h = Harness::new();
        std::mem::swap(&mut *h.app, &mut app);
        open(&mut h, form);
        let first: Vec<Held> = Field::ALL.iter().map(|f| f.get(shown(&mut h))).collect();
        h.frames(4);
        let then: Vec<Held> = Field::ALL.iter().map(|f| f.get(shown(&mut h))).collect();
        assert_eq!(first, then, "{s:?}");
        assert_eq!(h.app.preferences.cam_my_defaults, mine);
        std::mem::swap(&mut *h.app, &mut app);
    }
}

/// Real pictures for the PR, at twice the size: `SOLIDCRAFT_MY_DEFAULTS_EVIDENCE=<folder>`.
#[test]
fn pictures_of_the_menu_the_mark_and_the_list() {
    let Some(dir) = std::env::var_os("SOLIDCRAFT_MY_DEFAULTS_EVIDENCE") else { return };
    let dir = std::path::PathBuf::from(dir);
    std::fs::create_dir_all(&dir).expect("the folder");
    let (mut app, setup) = job();
    app.preferences.default_units = "in".into();
    let mut form = new_form(&mut app, &setup, S::Pocket, "half");
    form.stepover = "0.225".into();
    let mut h = Harness::new();
    *h.app = app;
    open(&mut h, form);
    let row = reveal(&mut h, tr!("ui.cam_op_stepover"));
    click(&mut h, row, egui::PointerButton::Secondary);
    picture(&mut h, &dir.join("1-right-click.png"));
    let share = tr!("ui.cam_my_make", value = &words(&h.app.session.doc, F::Stepover, &Amount::OfDiameter(0.45))).to_string();
    let item = at(&h, &share);
    click(&mut h, item, egui::PointerButton::Primary);
    picture(&mut h, &dir.join("2-mark.png"));
    h.app.preferences.cam_my_defaults.extend(saved(&[
        (F::WallStock, S::Pocket, Amount::Mm(0.254)),
        (F::Peck, S::Drill, Amount::OfDiameter(0.5)),
        (F::Clearance, S::Pocket, Amount::Mm(50.8)),
        (F::TenonHeight, S::Face, Amount::Mm(6.35)),
    ]));
    h.app.manufacture = None;
    crate::prefs::open_at(&mut h.app, crate::prefs::PAGE_MANUFACTURE);
    h.frames(4);
    for _ in 0..60 {
        let page = crate::scenario::rect_of("prefs:page_body").expect("the page");
        if crate::scenario::rect_of("prefs:cam_mine_reset_all").is_some_and(|b| page.top() + 20.0 <= b.top() && b.bottom() + 20.0 <= page.bottom()) {
            break;
        }
        h.call("ui.scroll", json!({"x": page.center().x, "y": page.center().y, "delta": -80}));
        h.frames(20);
    }
    picture(&mut h, &dir.join("3-list.png"));
}

/// The whole window as it stands, drawn over at twice the size.
fn picture(h: &mut Harness, to: &std::path::Path) {
    // Past a menu's fade.
    h.frames(30);
    crate::icons::clear_texture_cache(&h.ctx);
    let mut textures = std::collections::HashMap::new();
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 1000.0));
    for last in [false, false, true] {
        let mut input = egui::RawInput { screen_rect: Some(screen), focused: true, ..Default::default() };
        input.viewports.entry(egui::ViewportId::ROOT).or_default().native_pixels_per_point = Some(2.0);
        let mut output = h.ctx.run_ui(input, |ui| {
            h.app.logic(ui.ctx());
            h.app.ui(ui);
        });
        textures.insert(egui::TextureId::default(), h.ctx.fonts(|fonts| fonts.image()));
        ui_kit::update_test_textures(&mut textures, &output.textures_delta);
        output.textures_delta.clear();
        if last {
            ui_kit::test_raster(&h.ctx, output.shapes, output.pixels_per_point, screen, &textures).save(to).expect("the picture");
        }
    }
    h.frames(2);
}

/// A spot drill's edge break is a default of its own: it fills the hole chamfer's width only while a
/// spot is the tool, and a chamfer mill after it gets the usual chamfer back.
#[test]
fn a_spots_edge_break_is_a_default_of_its_own() {
    let (mut app, setup) = job();
    let mut tool = serde_json::to_value(app.session.doc.manufacture.tool("drill").expect("the drill")).expect("a tool");
    for (id, number, kind) in [("spot", 4, "spot_drill"), ("mill", 5, "chamfer_mill")] {
        (tool["id"], tool["number"], tool["kind"]) = (json!(id), json!(number), json!(kind));
        app.run("cam.tools.add", json!({"tools": [tool.clone()]})).expect("the tool goes in");
    }
    let mut form = new_form(&mut app, &setup, S::Drill, "spot");
    let doc = &app.session.doc;
    let mine = saved(&[(F::SpotEdge, S::Drill, Amount::Mm(0.381))]);
    assert_eq!(shop_held(doc, &form, F::SpotEdge), Held::Text(length_input::shown(doc, 0.254)));
    follow(doc, &mut form, &mine);
    near(mm(doc, &form.hole_chamfer_size), 0.381);
    pick_tool(doc, &mut form, "mill");
    follow(doc, &mut form, &mine);
    near(mm(doc, &form.hole_chamfer_size), 0.508);
    assert!(!form.breaks_edge());
    pick_tool(doc, &mut form, "spot");
    follow(doc, &mut form, &mine);
    near(mm(doc, &form.hole_chamfer_size), 0.381);
    assert!(form.breaks_edge());
    follow(doc, &mut form, &Saved::new());
    near(mm(doc, &form.hole_chamfer_size), 0.254);
    // A width typed while the chamfer mill was the tool stays under the spot drill.
    pick_tool(doc, &mut form, "mill");
    form.hole_chamfer_size = length_input::shown(doc, 1.016);
    pick_tool(doc, &mut form, "spot");
    follow(doc, &mut form, &mine);
    assert!(form.breaks_edge());
    near(mm(doc, &form.hole_chamfer_size), 1.016);
}
