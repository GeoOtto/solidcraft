use serde_json::Value;
use solidcraft_derive::json;
use solidcraft_doc::manufacture::model::{DesignPiece, Setup, SetupFinding, Stock, StockAxis};

use crate::Session;
use crate::cmd::manufacture_fixture_piece::{PieceNow, piece_bodies, piece_now};

fn run(s: &mut Session, id: &str, params: Value) -> Value {
    s.execute(id, &params).unwrap_or_else(|e| panic!("{id}: {e}"))
}

/// A made-up part, 60 x 30 x 20, on its own.
fn job() -> Session {
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 60, "width": 30, "height": 20, "corner": [0, 0, 0], "body_name": "Part"}));
    s
}

fn boxed(top: f64) -> Value {
    json!({"kind": "box", "min": [-2, -2, -22], "max": [62, 32, top]})
}

fn create(s: &mut Session, name: &str, stock: Value) -> String {
    let p = json!({"name": name, "wcs": {"origin": [0, 0, 20]}, "stock": stock, "part_bodies": ["Part"]});
    run(s, "cam.setup.create", p)["setup"].as_str().unwrap().to_string()
}

fn piece(s: &Session, setup: &str) -> Option<DesignPiece> {
    s.doc.manufacture.setup(setup).unwrap().stock_piece.clone()
}

/// The only body of the stock's component, by its box in the design.
fn stands(s: &Session, setup: &str) -> [[f64; 3]; 2] {
    let names = piece_bodies(s, &piece(s, setup).unwrap());
    assert_eq!(names.len(), 1, "{names:?}");
    assert!(!s.body_visible(&names[0]), "the setup draws it");
    let st = s.world_state().unwrap();
    let b = st.body(&names[0]).unwrap().body.exact_bounds().unwrap();
    [[b.min.x, b.min.y, b.min.z], [b.max.x, b.max.y, b.max.z]].map(|p| p.map(|v| (v * 1e4).round() / 1e4))
}

fn called(s: &Session, component: u64) -> String {
    s.doc.components.iter().find(|c| c.id == component).unwrap().name.clone()
}

#[test]
fn a_typed_stock_is_a_component_as_soon_as_the_setup_is_saved() {
    let mut s = job();
    let before = (s.doc.components.len(), s.doc.features.len());
    let setup = create(&mut s, "First side", boxed(3.0));
    let p = piece(&s, &setup).unwrap();
    assert_eq!(called(&s, p.component), "Stock, First side");
    assert_eq!(stands(&s, &setup), [[-2.0, -2.0, -2.0], [62.0, 32.0, 23.0]]);
    assert_eq!(piece_now(&s, &p), PieceNow::AsInLibrary);
    // Its eye is off, and turning that on shows it.
    let body = piece_bodies(&s, &p).remove(0);
    let o = s.doc.occurrences.iter().find(|o| o.component == p.component).unwrap().id;
    for shown in [true, false] {
        run(&mut s, "browser.visibility", json!({"paths": [[o]], "visible": shown}));
        assert_eq!(s.body_visible(&body), shown);
    }
    // It is no part of what is made from the design.
    let (left, names) = crate::cmd::manufacture_fixture_left_out::without_fixtures(&s.doc);
    assert_eq!(names, ["Stock, First side"]);
    assert!(left.occurrences.iter().all(|o| o.component != p.component));
    // One press of undo takes the setup and its stock, after one for each time its eye was turned.
    for _ in 0..3 {
        run(&mut s, "edit.undo", json!({}));
    }
    assert_eq!((s.doc.components.len(), s.doc.features.len(), s.doc.manufacture.setups.len()), (before.0, before.1, 0));
}

#[test]
fn its_component_goes_with_a_new_size_a_new_zero_and_a_new_name() {
    let mut s = job();
    let setup = create(&mut s, "First side", boxed(3.0));
    let p = piece(&s, &setup).unwrap();
    run(&mut s, "cam.setup.update", json!({"setup": setup, "stock": boxed(5.0), "name": "Top"}));
    assert_eq!((piece(&s, &setup).unwrap().component, called(&s, p.component)), (p.component, "Stock, Top".into()));
    assert_eq!(stands(&s, &setup), [[-2.0, -2.0, -2.0], [62.0, 32.0, 25.0]]);
    // The zero moved: the stock stays where it is on the part.
    run(&mut s, "cam.setup.update", json!({"setup": setup, "wcs": {"origin": [10, 0, 20]}}));
    let at = stands(&s, &setup);
    let stock = s.doc.manufacture.setup(&setup).unwrap().stock.clone();
    let solidcraft_doc::manufacture::model::Stock::Box { min, max, .. } = stock else { panic!("a box") };
    assert_eq!(at, [[min[0] + 10.0, min[1], min[2] + 20.0], [max[0] + 10.0, max[1], max[2] + 20.0]]);
    // A round and a tube are as they are too.
    run(
        &mut s,
        "cam.setup.update",
        json!({"setup": setup, "stock": {"kind": "tube", "center": [20, 15, 0], "outer_radius": 40, "inner_radius": 5, "z_min": -20, "z_max": 1}}),
    );
    assert_eq!(stands(&s, &setup), [[-10.0, -25.0, 0.0], [70.0, 55.0, 21.0]]);
    // A body of the design is there already: the setup's own goes.
    run(&mut s, "cam.setup.update", json!({"setup": setup, "stock": {"kind": "body", "body": "Part"}}));
    assert!(piece(&s, &setup).is_none() && s.doc.components.iter().all(|c| c.id != p.component));
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(stands(&s, &setup), [[-10.0, -25.0, 0.0], [70.0, 55.0, 21.0]]);
}

#[test]
fn one_a_person_changed_is_left_alone_and_outlives_its_setup() {
    let mut s = job();
    let setup = create(&mut s, "First side", boxed(3.0));
    let p = piece(&s, &setup).unwrap();
    let body = piece_bodies(&s, &p).remove(0);
    run(&mut s, "component.activate", json!({"component": p.component}));
    run(&mut s, "solid.box", json!({"length": 10, "width": 10, "height": 10, "corner": [-5, -5, -5], "operation": "cut", "targets": [body]}));
    run(&mut s, "component.activate", json!({"component": 0}));
    assert_eq!(piece_now(&s, &p), PieceNow::Edited);
    let shapes = s.doc.features.len();
    run(&mut s, "cam.setup.update", json!({"setup": setup, "name": "Top"}));
    assert_eq!((piece(&s, &setup), s.doc.features.len()), (Some(p.clone()), shapes));
    run(&mut s, "cam.setup.delete", json!({"setup": setup}));
    assert!(s.doc.components.iter().any(|c| c.id == p.component), "a person's work stays");
}

#[test]
fn a_setup_from_before_gets_none_until_its_stock_is_picked_again() {
    let mut s = job();
    let setup = create(&mut s, "First side", boxed(3.0));
    let p = piece(&s, &setup).unwrap();
    super::have(&mut s, &setup, None);
    super::take_out(&mut s, &p);
    let count = s.doc.components.len();
    run(&mut s, "cam.setup.update", json!({"setup": setup, "name": "Top"}));
    assert_eq!((piece(&s, &setup), s.doc.components.len()), (None, count));
    run(&mut s, "cam.setup.update", json!({"setup": setup, "stock": boxed(6.0)}));
    assert_eq!(stands(&s, &setup)[1], [62.0, 32.0, 26.0]);
    run(&mut s, "cam.setup.delete", json!({"setup": setup}));
    assert_eq!(s.doc.components.len(), count);
}

fn the<'a>(s: &'a Session, setup: &str) -> &'a Setup {
    s.doc.manufacture.setup(setup).unwrap()
}

/// Changes the stock of `setup` in its component with a box, in the design's axes.
fn change(s: &mut Session, setup: &str, how: &str, [length, width, height]: [f64; 3], corner: [f64; 3]) {
    let p = piece(s, setup).unwrap();
    let body = piece_bodies(s, &p).remove(0);
    run(s, "component.activate", json!({"component": p.component}));
    // Commands take the design's axes.
    run(s, "solid.box", json!({"length": length, "width": width, "height": height, "corner": corner, "operation": how, "targets": [body]}));
    run(s, "component.activate", json!({"component": 0}));
}

/// Cuts 10 x 10 off the stock's right back corner, all the way up.
fn cut_a_corner(s: &mut Session, setup: &str) {
    change(s, setup, "cut", [20.0, 20.0, 60.0], [52.0, 22.0, -10.0]);
}

/// Zero of `setup` picked on `geometry` of its stock.
fn zero_on(s: &mut Session, setup: &str, picks: Value) {
    run(s, "cam.setup.update", json!({"setup": setup, "wcs": {"origin_at": {"at": "picks", "picks": picks}}}));
}

fn went_by(s: &Session, setup: &str) -> Option<[f64; 3]> {
    the(s, setup).findings.iter().find_map(|f| match f {
        SetupFinding::ZeroWentWithStock { by } => Some(by.map(|v| (v * 1e6).round() / 1e6)),
        _ => None,
    })
}

fn is_changed(s: &Session, setup: &str) -> bool {
    let x = the(s, setup);
    assert_eq!(x.stock_typed.is_some(), !x.stock.is_typed(), "both or neither: {:?}", x.stock);
    x.stock_typed.is_some()
}

#[test]
fn a_corner_cut_off_it_in_design_is_the_setups_stock_and_moves_nothing() {
    let mut s = job();
    let setup = create(&mut s, "First side", boxed(3.0));
    zero_on(&mut s, &setup, json!([{"on": "stock", "geometry": {"kind": "point", "name": "+x+y+z"}}]));
    let was = the(&s, &setup).clone();
    assert_eq!(was.wcs.origin.map(|v| v.round()), [62.0, 32.0, 23.0]);
    cut_a_corner(&mut s, &setup);
    assert!(is_changed(&s, &setup));
    let now = the(&s, &setup).clone();
    assert_eq!(now.stock.bodies(), piece_bodies(&s, &piece(&s, &setup).unwrap()));
    assert_eq!((now.typed_stock(), &now.wcs, &now.zero_from), (&was.stock, &was.wcs, &was.zero_from));
    assert_eq!((now.stock_typed.as_ref().unwrap().added, went_by(&s, &setup)), (false, None));
    // What asks for the stock's outline gets the box it had.
    let outline = crate::cmd::manufacture::outline_of_stock(&s, &now).into_owned();
    let (Stock::Box { min, max, .. }, Stock::Box { min: a, max: b, .. }) = (&outline, &was.stock) else { panic!("{outline:?}") };
    assert!((0..3).all(|k| (min[k] - a[k]).abs() < 1e-6 && (max[k] - b[k]).abs() < 1e-6), "{outline:?}");
    // One undo brings both back, one redo changes both.
    let changed = now;
    while is_changed(&s, &setup) {
        run(&mut s, "edit.undo", json!({}));
    }
    assert_eq!(the(&s, &setup), &was);
    while !is_changed(&s, &setup) {
        run(&mut s, "edit.redo", json!({}));
    }
    assert_eq!(the(&s, &setup), &changed);
}

#[test]
fn a_cut_off_its_top_takes_the_zero_along_and_says_so() {
    let mut s = job();
    let setup = create(&mut s, "First side", boxed(3.0));
    zero_on(&mut s, &setup, json!([{"on": "stock", "geometry": {"kind": "point", "name": "-x-y+z"}}]));
    change(&mut s, &setup, "cut", [100.0, 100.0, 20.0], [-20.0, -20.0, 19.0]);
    assert!(is_changed(&s, &setup));
    assert_eq!((went_by(&s, &setup), the(&s, &setup).wcs.origin.map(|v| (v * 1e6).round() / 1e6)), (Some([0.0, 0.0, -4.0]), [-2.0, -2.0, 19.0]));
    // The size it was typed with stands where it stood.
    let Stock::Box { min, max, .. } = the(&s, &setup).typed_stock() else { panic!("a box") };
    assert!((max[2] - 4.0).abs() < 1e-6 && (min[2] + 21.0).abs() < 1e-6, "{min:?} {max:?}");
    // A zero that was put where it is by hand stays.
    let mut s = job();
    let setup = create(&mut s, "First side", boxed(3.0));
    change(&mut s, &setup, "cut", [100.0, 100.0, 20.0], [-20.0, -20.0, 19.0]);
    assert_eq!((is_changed(&s, &setup), went_by(&s, &setup), the(&s, &setup).wcs.origin), (true, None, [0.0, 0.0, 20.0]));
}

#[test]
fn a_side_cut_moves_a_zero_in_the_middle_of_it() {
    let mut s = job();
    let setup = create(&mut s, "First side", boxed(3.0));
    let picks = json!([
        {"on": "stock", "geometry": {"kind": "mid_faces", "a": "-x", "b": "+x"}},
        {"on": "stock", "geometry": {"kind": "mid_faces", "a": "-y", "b": "+y"}},
        {"on": "stock", "geometry": {"kind": "face", "name": "+z"}}
    ]);
    zero_on(&mut s, &setup, picks);
    assert_eq!(the(&s, &setup).wcs.origin.map(f64::round), [30.0, 15.0, 23.0]);
    change(&mut s, &setup, "cut", [20.0, 100.0, 100.0], [52.0, -20.0, -20.0]);
    assert_eq!(went_by(&s, &setup), Some([-5.0, 0.0, 0.0]));
    // Cut again, it goes along again.
    change(&mut s, &setup, "cut", [20.0, 100.0, 100.0], [42.0, -20.0, -20.0]);
    assert_eq!((went_by(&s, &setup), the(&s, &setup).wcs.origin.map(f64::round)), (Some([-5.0, 0.0, 0.0]), [20.0, 15.0, 23.0]));
}

#[test]
fn a_second_cut_is_followed_on_both_machines_versions() {
    let mut s = job();
    let mut machines = solidcraft_cam_kinematics::haas_verticals();
    machines.truncate(2);
    for (m, id) in machines.iter_mut().zip(["one", "two"]) {
        m.id = id.into();
    }
    crate::cmd::manufacture::manufacture(&mut s).machines = machines;
    let first = create(&mut s, "First side", boxed(3.0));
    zero_on(&mut s, &first, json!([{"on": "stock", "geometry": {"kind": "point", "name": "-x-y+z"}}]));
    change(&mut s, &first, "cut", [100.0, 100.0, 20.0], [-20.0, -20.0, 19.0]);
    let second = run(&mut s, "cam.setup.copy_for_machine", json!({"setup": first, "machine": "two"}))["setup"].as_str().unwrap().to_string();
    let top = |s: &Session, id: &str| (the(s, id).wcs.origin[2] * 1e6).round() / 1e6;
    assert_eq!((top(&s, &first), top(&s, &second)), (19.0, 19.0));
    change(&mut s, &first, "cut", [100.0, 100.0, 20.0], [-20.0, -20.0, 18.0]);
    assert_eq!((top(&s, &first), top(&s, &second)), (18.0, 18.0));
}

#[test]
fn put_back_deleted_or_only_away_for_now() {
    let mut s = job();
    let setup = create(&mut s, "First side", boxed(3.0));
    let typed = the(&s, &setup).stock.clone();
    cut_a_corner(&mut s, &setup);
    let cut = s.doc.features.last().unwrap().id;
    let gone = |s: &Session| the(s, &setup).findings.contains(&SetupFinding::ChangedStockGone);
    // Suppressed whole, or the history rolled back: the setup keeps naming the body.
    let import = s.doc.features.len() - 2;
    let made = s.doc.features[import].id;
    run(&mut s, "timeline.suppress", json!({"features": [made, cut], "suppressed": true}));
    assert!(is_changed(&s, &setup) && !gone(&s), "away for now");
    run(&mut s, "edit.undo", json!({}));
    run(&mut s, "timeline.roll_to", json!({"position": 1}));
    assert!(is_changed(&s, &setup) && !gone(&s), "rolled back");
    run(&mut s, "timeline.roll_to_end", json!({}));
    assert!(is_changed(&s, &setup));
    // The cut deleted, the stock is as typed, with nothing to say.
    run(&mut s, "timeline.delete", json!({"feature": cut}));
    assert!(!is_changed(&s, &setup) && !gone(&s));
    assert_eq!(the(&s, &setup).stock, typed);
    run(&mut s, "edit.undo", json!({}));
    assert!(is_changed(&s, &setup));
    // Deleted whole, it is as typed and said in red, and there again at the next save.
    let component = piece(&s, &setup).unwrap().component;
    run(&mut s, "component.delete", json!({"component": component}));
    assert!(!is_changed(&s, &setup) && gone(&s));
    assert_eq!(the(&s, &setup).stock, typed);
    run(&mut s, "cam.setup.update", json!({"setup": setup, "name": "Top"}));
    assert!(!gone(&s));
    assert_eq!(stands(&s, &setup), [[-2.0, -2.0, -2.0], [62.0, 32.0, 23.0]]);
}

#[test]
fn a_button_puts_the_typed_size_back() {
    let mut s = job();
    let setup = create(&mut s, "First side", boxed(3.0));
    assert!(s.execute("cam.setup.stock_as_typed", &json!({"setup": setup})).unwrap_err().to_string().contains("isn't changed in Design"));
    zero_on(&mut s, &setup, json!([{"on": "stock", "geometry": {"kind": "point", "name": "-x-y+z"}}]));
    let was = the(&s, &setup).clone();
    change(&mut s, &setup, "cut", [100.0, 100.0, 20.0], [-20.0, -20.0, 19.0]);
    let changed = the(&s, &setup).clone();
    let count = s.doc.components.len();
    run(&mut s, "cam.setup.stock_as_typed", json!({"setup": setup}));
    assert!(!is_changed(&s, &setup) && !the(&s, &setup).findings.contains(&SetupFinding::ChangedStockGone));
    assert_eq!((stands(&s, &setup), s.doc.components.len()), ([[-2.0, -2.0, -2.0], [62.0, 32.0, 23.0]], count));
    // The zero goes back up with it.
    assert!((0..3).all(|k| (the(&s, &setup).wcs.origin[k] - was.wcs.origin[k]).abs() < 1e-6), "{:?}", the(&s, &setup).wcs);
    assert_eq!(went_by(&s, &setup), Some([0.0, 0.0, 4.0]));
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(the(&s, &setup), &changed);
}

#[test]
fn sizes_typed_while_it_is_changed_go_under_it() {
    let mut s = job();
    let setup = create(&mut s, "First side", boxed(3.0));
    cut_a_corner(&mut s, &setup);
    let stock = the(&s, &setup).stock.clone();
    run(&mut s, "cam.setup.update", json!({"setup": setup, "stock": boxed(6.0)}));
    let x = the(&s, &setup);
    assert_eq!(x.stock, stock);
    assert!(matches!(x.typed_stock(), Stock::Box { max, .. } if max[2] == 6.0), "{:?}", x.typed_stock());
    // Another body takes the place of both, and the changed one is still not the part.
    let component = piece(&s, &setup).unwrap().component;
    run(&mut s, "cam.setup.update", json!({"setup": setup, "stock": {"kind": "body", "body": "Part"}}));
    assert_eq!(s.doc.manufacture.unused_pieces.iter().copied().collect::<Vec<_>>(), [component]);
    let x = the(&s, &setup);
    assert_eq!((x.stock.bodies(), x.stock_typed.is_some()), (vec!["Part".to_string()], false));
}

#[test]
fn nobody_changed_it_and_the_setup_keeps_its_typed_stock() {
    let mut s = job();
    let setup = create(&mut s, "First side", boxed(3.0));
    let was = the(&s, &setup).clone();
    let component = piece(&s, &setup).unwrap().component;
    // Something else in the design, and a new name.
    run(&mut s, "solid.box", json!({"length": 5, "width": 5, "height": 5, "corner": [200, 0, 0], "body_name": "Other"}));
    run(&mut s, "component.rename", json!({"component": component, "name": "Mine"}));
    run(&mut s, "solid.box", json!({"length": 5, "width": 5, "height": 5, "corner": [300, 0, 0], "body_name": "Another"}));
    assert_eq!(the(&s, &setup), &was);
    // Saved and opened again, everything built from nothing.
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("job.sc");
    run(&mut s, "file.save_as", json!({"path": path, "cache": false}));
    let mut again = Session::default();
    run(&mut again, "doc.open", json!({"path": path}));
    run(&mut again, "solid.box", json!({"length": 5, "width": 5, "height": 5, "corner": [400, 0, 0], "body_name": "Third"}));
    assert_eq!(the(&again, &setup), &was);
}

#[test]
fn a_changed_one_opens_again_as_it_was_saved() {
    let mut s = job();
    let setup = create(&mut s, "First side", boxed(3.0));
    cut_a_corner(&mut s, &setup);
    let was = the(&s, &setup).clone();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("job.sc");
    run(&mut s, "file.save_as", json!({"path": path, "cache": false}));
    let mut again = Session::default();
    run(&mut again, "doc.open", json!({"path": path}));
    run(&mut again, "solid.box", json!({"length": 5, "width": 5, "height": 5, "corner": [400, 0, 0], "body_name": "Third"}));
    assert_eq!(the(&again, &setup), &was);
}

#[test]
fn the_next_part_starts_from_the_changed_one_and_a_template_takes_the_typed() {
    let mut s = job();
    let setup = create(&mut s, "First side", boxed(3.0));
    run(&mut s, "cam.setup.update", json!({"setup": setup, "op_number": 50}));
    let typed = the(&s, &setup).stock.clone();
    cut_a_corner(&mut s, &setup);
    let left = crate::cmd::manufacture_templates::left_out(the(&s, &setup));
    assert!(left.contains(&crate::schema::manufacture_templates::TemplateLeaves::StockChanges), "{left:?}");
    assert!(!left.contains(&crate::schema::manufacture_templates::TemplateLeaves::Stock));
    let kept = crate::cmd::manufacture_templates::template_of(the(&s, &setup), String::new(), String::new()).stock;
    assert_eq!(kept.as_ref(), Some(&typed));
    let next = run(&mut s, "cam.setup.next_part", json!({"setup": setup}))["setup"].as_str().unwrap().to_string();
    let x = the(&s, &next);
    assert!(matches!(&x.stock, Stock::FromSetup { setup: from, .. } if *from == setup) && x.stock_typed.is_none(), "{:?}", x.stock);
}

/// A dovetail blank: a tenon 12 wide along X under the middle of its box.
fn dovetailed(s: &mut Session) -> String {
    let stock = json!({"kind": "box", "min": [-2, -2, -22], "max": [62, 32, 3],
        "tenon": {"width": 12.0, "height": 2.0, "angle": 45f64.to_radians(), "along": "x"}});
    create(s, "First side", stock)
}

#[test]
fn a_dovetail_stays_one_until_the_tenon_itself_is_cut() {
    let off = |s: &Session, setup: &str| the(s, setup).with_pre_op_findings(&[]).findings.contains(&SetupFinding::ChangedTenon);
    let mut s = job();
    let setup = dovetailed(&mut s);
    let tenon = the(&s, &setup).stock.tenon().copied().unwrap();
    assert_eq!(tenon.along, StockAxis::X);
    // A pocket in its top.
    change(&mut s, &setup, "cut", [10.0, 10.0, 10.0], [20.0, 10.0, 15.0]);
    assert!(is_changed(&s, &setup));
    assert_eq!((the(&s, &setup).stock.tenon(), off(&s, &setup)), (Some(&tenon), false));
    // The end of the tenon.
    change(&mut s, &setup, "cut", [10.0, 100.0, 5.0], [-5.0, -20.0, -5.0]);
    assert_eq!((the(&s, &setup).stock.tenon(), off(&s, &setup)), (None, true));
    // The typed one still has it.
    assert_eq!(the(&s, &setup).typed_stock().tenon(), Some(&tenon));
}

#[test]
fn a_bar_is_round_while_nothing_was_added_to_it() {
    let round = json!({"kind": "cylinder", "center": [30, 15, 0], "radius": 40, "z_min": -22, "z_max": 3});
    for (how, corner, added) in [("cut", [55.0, 40.0, -20.0], false), ("join", [60.0, 5.0, 0.0], true)] {
        let mut s = job();
        let setup = create(&mut s, "First side", round.clone());
        change(&mut s, &setup, how, [20.0, 20.0, 60.0], corner);
        assert!(is_changed(&s, &setup));
        let x = the(&s, &setup);
        assert_eq!(x.stock_typed.as_ref().unwrap().added, added);
        let outline = crate::cmd::manufacture::outline_of_stock(&s, x).into_owned();
        assert_eq!(matches!(outline, Stock::Cylinder { radius, .. } if (radius - 40.0).abs() < 1e-6), !added, "{outline:?}");
    }
}

#[test]
fn a_changed_stocks_own_faces_are_never_called_like_a_side() {
    use solidcraft_doc::manufacture::model::ZeroGeometry;
    let mut s = job();
    let setup = create(&mut s, "First side", boxed(3.0));
    cut_a_corner(&mut s, &setup);
    let typed = the(&s, &setup).typed_stock().clone();
    let by_name = |name: &str| crate::cmd::manufacture_zero::by_typed_name(&ZeroGeometry::Face { name: name.into() }, &typed);
    // A pick by a side's name is on the box, one by the body's own name is on its face.
    assert!(["+x", "-y", "+z"].iter().all(|n| by_name(n)));
    let st = s.world_state().unwrap();
    let own = solidcraft_doc::naming::face_names(st.body(&the(&s, &setup).stock.bodies()[0]).unwrap());
    assert!(own.len() > 6 && own.iter().all(|n| !by_name(n)), "{own:?}");
}

#[test]
fn a_plunge_beside_a_step_cut_in_design_meets_the_metal_under_the_whole_tool() {
    use crate::cmd::manufacture_stock_check::{highest_under, stock_in_wcs};
    let mut s = job();
    let setup = create(&mut s, "First side", boxed(3.0));
    // A step 10 mm under the zero, over x 52 to 62 and y 22 to 32.
    change(&mut s, &setup, "cut", [20.0, 20.0, 60.0], [52.0, 22.0, 10.0]);
    let st = s.world_state().unwrap();
    let stock = stock_in_wcs(&st, the(&s, &setup)).unwrap();
    let [(body, bounds)] = stock.as_slice() else { panic!("one body") };
    let top = |x: f64, y: f64| highest_under(body, bounds, [x, y], 3.0).map(|z| (z * 1e6).round() / 1e6);
    assert_eq!((top(20.0, 10.0), top(57.0, 27.0), top(80.0, 80.0)), (Some(3.0), Some(-10.0), None));
    // Its middle over the step, its edge still over the full height.
    assert_eq!(top(54.0, 27.0), Some(3.0));
}

/// The component shows the stock: made again, the metal is what it was, and so are the toolpaths.
#[test]
fn a_stock_nobody_changed_leaves_every_toolpath_current() {
    use crate::cmd::manufacture_toolpath::{
        setup_toolpaths_key,
        tests::{add_op, plate},
    };
    let (mut s, setup) = plate();
    let passes = json!({"top": 21.0, "bottom": 20.0, "stepdown": 1.0, "stepover": 4.0, "radial_stock_to_leave": 0.0, "axial_stock_to_leave": 0.0,
                        "clearance_height": 35.0, "retract_height": 25.0, "ramp_angle": null, "lead_radius": 0.0});
    let op = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "face", "passes": passes}));
    run(&mut s, "cam.operation.generate", json!({"operation": op}));
    let made = setup_toolpaths_key(&s, &setup);
    assert!(made.is_some());
    let first = piece(&s, &setup).unwrap();
    run(&mut s, "component.delete", json!({"component": first.component}));
    assert_eq!(setup_toolpaths_key(&s, &setup), made, "deleted");
    run(&mut s, "cam.setup.update", json!({"setup": setup, "name": "Top"}));
    assert_ne!(piece(&s, &setup).unwrap().component, first.component);
    assert_eq!(setup_toolpaths_key(&s, &setup), made, "made again");
}

#[test]
fn a_part_that_no_longer_fits_in_the_changed_stock_is_said_with_how_far() {
    let mut s = job();
    let setup = create(&mut s, "First side", boxed(3.0));
    let said = |s: &Session| super::super::manufacture_stock_follow::standing(s, the(s, &setup)).unwrap().0;
    assert_eq!(said(&s), None);
    // Its top cut down to 5 under the part's.
    change(&mut s, &setup, "cut", [100.0, 100.0, 20.0], [-20.0, -20.0, 15.0]);
    let past = said(&s).unwrap();
    assert!(matches!(past, SetupFinding::PartPastStock { by } if (by - 5.0).abs() < 1e-6) && past.is_red(), "{past:?}");
}
