//! A plate made while setting up is a component of the design: the library's until a person
//! changes it there.

use serde_json::Value;
use solidcraft_derive::json;
use solidcraft_doc::manufacture::model::{FixtureConfig, Mount};

use super::super::manufacture_fixture_solids::{FixtureSolids, fixture_solids};
use super::super::manufacture_stock_joint;
use super::*;

const IN: f64 = 25.4;

fn run(s: &mut Session, id: &str, params: Value) -> Value {
    s.execute(id, &params).unwrap_or_else(|e| panic!("{id} {params}: {e}"))
}

/// A library folder with one new plate, 8 x 6 x 1.5 in, a design with a part and a setup, and the
/// plate as a use standing at `x` on the table.
fn job() -> (tempfile::TempDir, Session, FixtureDef) {
    let dir = tempfile::Builder::new().prefix("solidcraft-piece-").tempdir_in(solidcraft_io::vfs::temp_dir()).unwrap();
    let folder = dir.path().to_string_lossy().into_owned();
    let mut s = Session { cam_fixture_folder: Some(folder.clone()), ..Session::default() };
    run(&mut s, "solid.box", json!({"length": 40, "width": 30, "height": 20, "body_name": "Part"}));
    let made = run(
        &mut s,
        "cam.fixtures.new_plate",
        json!({"folder": folder, "name": "Ring plate", "length": 8.0 * IN, "width": 6.0 * IN, "thickness": 1.5 * IN}),
    );
    let def = serde_json::from_value(made["fixture"].clone()).unwrap();
    (dir, s, def)
}

fn at(x: f64) -> Frame {
    Frame { origin: [x, 0.0, -100.0], x_axis: [1.0, 0.0, 0.0], z_axis: [0.0, 0.0, 1.0] }
}

fn plate(id: &str, def: &FixtureDef, x: f64) -> FixtureUse {
    let config: FixtureConfig = serde_json::from_value(json!({"name": ""})).unwrap();
    FixtureUse {
        id: id.into(),
        def: def.clone(),
        config,
        at: Some(at(x)),
        offset: None,
        idle: false,
        group: None,
        joined: None,
        joint: None,
        piece: None,
        jaws: None,
    }
}

fn create(s: &mut Session, uses: &[FixtureUse]) -> String {
    run(s, "cam.setup.create", json!({"part_bodies": ["Part"], "workholding": uses}))["setup"].as_str().unwrap().to_string()
}

fn uses(s: &Session, setup: &str) -> Vec<FixtureUse> {
    s.doc.manufacture.setup(setup).unwrap().workholding.clone()
}

fn component(s: &Session, setup: &str) -> u64 {
    uses(s, setup)[0].piece.as_ref().unwrap().component
}

/// What the checks see of the setup's fixtures, and the setup as they read it.
fn checked(s: &Session, setup: &str, folder: Option<&Path>) -> (FixtureSolids, Setup) {
    let now = manufacture_stock_joint::follow(s, s.doc.manufacture.setup(setup).unwrap()).into_owned();
    (fixture_solids(&now, folder, None, &|| false).unwrap(), now)
}

/// `at`, in the axes of `component`, where commands take it: in the design's.
fn there(s: &Session, component: u64, at: [f64; 3]) -> Value {
    let to = only_place(s, component).unwrap().transform[3];
    json!([at[0] + to[0], at[1] + to[1], at[2] + to[2]])
}

/// Cuts 1 x 1 x 1 in out of a corner of the plate's top, in its component.
fn cut_a_corner(s: &mut Session, component: u64) {
    run(s, "component.activate", json!({"component": component}));
    let body = bodies_named(s, component).remove(0);
    let corner = there(s, component, [3.0 * IN, 2.0 * IN, 0.5 * IN]);
    run(s, "solid.box", json!({"length": IN, "width": IN, "height": IN, "corner": corner, "operation": "cut", "targets": [body]}));
    run(s, "component.activate", json!({"component": 0}));
}

/// Turns the eye of `component` on.
fn show(s: &mut Session, component: u64) {
    let o = s.doc.occurrences.iter().find(|o| o.component == component).unwrap().id;
    run(s, "browser.visibility", json!({"paths": [[o]], "visible": true}));
}

fn bodies_named(s: &Session, component: u64) -> Vec<String> {
    let st = s.model.state();
    let owners = s.doc.model_body_components(&st);
    st.bodies.iter().zip(owners).filter(|(_, o)| *o == component).map(|(b, _)| b.name.clone()).collect()
}

fn volume(solids: &FixtureSolids) -> f64 {
    solids.solids.iter().map(|x| x.solid.volume_at(0.0).unwrap()).sum()
}

#[test]
fn a_fixtures_component_is_called_after_its_op_until_a_person_names_it() {
    let (_dir, mut s, def) = job();
    let called = |s: &Session, id: u64| {
        let c = s.doc.components.iter().find(|c| c.id == id).unwrap();
        (c.name.clone(), only_place(s, id).unwrap().name.clone())
    };
    let named = |name: &str| (name.to_string(), format!("{name}:1"));
    let ids = |s: &Session, setup: &str| uses(s, setup).iter().map(|u| u.piece.as_ref().unwrap().component).collect::<Vec<_>>();
    let made = run(
        &mut s,
        "cam.setup.create",
        json!({"name": "OP50", "part_bodies": ["Part"], "workholding": [plate("p", &def, 0.0), plate("q", &def, 300.0)]}),
    );
    let setup = made["setup"].as_str().unwrap().to_string();
    let [p, q] = ids(&s, &setup)[..] else { panic!("two plates") };
    assert_eq!(called(&s, p), named("OP50, Ring plate"));
    assert_eq!(called(&s, q), named("OP50, Ring plate 2"), "two in one op are told apart");
    run(&mut s, "cam.setup.update", json!({"setup": setup, "name": "OP60"}));
    assert_eq!((called(&s, p), called(&s, q)), (named("OP60, Ring plate"), named("OP60, Ring plate 2")), "they follow the op");
    // A name a person gave stays.
    run(&mut s, "component.rename", json!({"component": q, "name": "Left plate"}));
    run(&mut s, "cam.setup.update", json!({"setup": setup, "name": "OP70"}));
    assert_eq!((called(&s, p).0, called(&s, q).0), ("OP70, Ring plate".into(), "Left plate".into()));
    // One an earlier version made has the fixture's name alone: the next change of a setup says its op.
    let c = s.doc_mut().components.iter_mut().find(|c| c.id == p).unwrap();
    c.name = "Ring plate".into();
    run(&mut s, "cam.setup.update", json!({"setup": setup, "op_number": 80}));
    assert_eq!(called(&s, p).0, "OP70, Ring plate");
    // The next part in the op renames the first, and its fixtures with it.
    let next = run(&mut s, "cam.setup.next_part", json!({"setup": setup}));
    let first = s.doc.manufacture.setup(&setup).unwrap().name.clone();
    assert_eq!(called(&s, p).0, format!("{first}, Ring plate"));
    let (id, name) = (next["setup"].as_str().unwrap().to_string(), next["name"].as_str().unwrap().to_string());
    assert_eq!(called(&s, ids(&s, &id)[0]).0, format!("{name}, Ring plate"));
}

#[test]
fn a_new_plate_in_a_setup_is_a_hidden_component_and_one_undo_takes_both_back() {
    let (dir, mut s, def) = job();
    let before = s.doc.clone();
    let setup = create(&mut s, &[plate("p", &def, 300.0)]);
    let id = component(&s, &setup);
    let c = s.doc.components.iter().find(|c| c.id == id).unwrap();
    assert_eq!(c.name, "Setup 1, Ring plate");
    let names = bodies_named(&s, id);
    assert!(names.len() == 1 && !s.body_visible(&names[0]), "{names:?}: the setup draws it");
    assert_eq!(s.active_component, 0, "what is made next goes where it did");
    // It stands in the design where the setup has it.
    let wcs = &s.doc.manufacture.setup(&setup).unwrap().wcs;
    let want = [wcs.origin[0] + 300.0, wcs.origin[1], wcs.origin[2] - 100.0];
    let there = only_place(&s, id).unwrap().transform[3];
    assert!((0..3).all(|k| (there[k] - want[k]).abs() < 1e-9), "{there:?} against {want:?}");
    // Checked as the library's, read from the design: with the folder away too.
    let (solids, now) = checked(&s, &setup, Some(dir.path()));
    assert!(solids.unchecked.is_empty() && solids.solids.len() == 1, "{:?}", solids.unchecked);
    assert!(!now.findings.iter().any(|f| matches!(f, SetupFinding::PieceEdited { .. })));
    let full = volume(&solids);
    let (away, _) = checked(&s, &setup, None);
    assert!(away.unchecked.is_empty() && (volume(&away) - full).abs() < 1e-6, "{:?}", away.unchecked);
    // One that was not read is not checked, whatever the library has.
    let raw = fixture_solids(s.doc.manufacture.setup(&setup).unwrap(), Some(dir.path()), None, &|| false).unwrap();
    assert!(raw.solids.is_empty() && raw.unchecked.len() == 1);
    run(&mut s, "edit.undo", json!({}));
    assert_eq!((s.doc.components.len(), s.doc.manufacture.setups.len()), (before.components.len(), before.manufacture.setups.len()));
    run(&mut s, "edit.redo", json!({}));
    assert_eq!(component(&s, &setup), id);
    assert!(checked(&s, &setup, Some(dir.path())).0.unchecked.is_empty());
}

#[test]
fn a_plate_changed_in_design_is_used_as_it_is_there() {
    let (dir, mut s, def) = job();
    let setup = create(&mut s, &[plate("p", &def, 300.0)]);
    let id = component(&s, &setup);
    let full = volume(&checked(&s, &setup, Some(dir.path())).0);
    cut_a_corner(&mut s, id);
    let (solids, now) = checked(&s, &setup, Some(dir.path()));
    assert!(solids.unchecked.is_empty(), "{:?}", solids.unchecked);
    assert!((full - volume(&solids) - IN * IN * IN).abs() < 1e-3, "the corner is gone from what is checked");
    assert!(now.findings.contains(&SetupFinding::PieceEdited { fixture: "p".into() }), "{:?}", now.findings);
    assert!(!now.findings.iter().any(|f| matches!(f, SetupFinding::PieceFaceGone { .. })), "its bottom is still there: {:?}", now.findings);
    // Nothing of what was read is saved.
    assert!(!is_in_design(&s.doc.manufacture.setup(&setup).unwrap().workholding[0].def.model));
    // A clamp added in its component is fixture metal too.
    run(&mut s, "component.activate", json!({"component": id}));
    let clamp =
        json!({"length": 10, "width": 10, "height": 10, "corner": there(&s, id, [0.0, 0.0, 1.5 * IN]), "operation": "new", "body_name": "Clamp"});
    run(&mut s, "solid.box", clamp);
    run(&mut s, "component.activate", json!({"component": 0}));
    let (with, _) = checked(&s, &setup, Some(dir.path()));
    assert_eq!(with.solids.len(), 2);
    assert!((volume(&with) - volume(&solids) - 1000.0).abs() < 1e-6);
    // Never the part or the stock of a setup by itself.
    let pieces = fixture_piece_bodies(&s);
    assert!(pieces.contains("Clamp") && pieces.contains("Stock") && !pieces.contains("Part") && pieces.len() == 3, "{pieces:?}");
    // The setup dropped: a person's own work stays in the design.
    run(&mut s, "cam.setup.delete", json!({"setup": setup}));
    assert!(s.doc.components.iter().any(|c| c.id == id));
}

#[test]
fn a_face_something_stands_on_that_was_cut_away_is_said() {
    let (_dir, mut s, mut def) = job();
    def.stations = vec![Frame { origin: [0.0, 0.0, 1.5 * IN], x_axis: [1.0, 0.0, 0.0], z_axis: [0.0, 0.0, 1.0] }];
    let mut on = plate("q", &def, 0.0);
    (on.at, on.config.on) =
        (None, Some(Mount { fixture: "p".into(), station: 1, ..serde_json::from_value(json!({"fixture": "p", "station": 1})).unwrap() }));
    let setup = create(&mut s, &[plate("p", &def, 300.0), on]);
    let id = component(&s, &setup);
    let gone = |s: &Session| {
        let now = manufacture_stock_joint::follow(s, s.doc.manufacture.setup(&setup).unwrap()).into_owned();
        now.findings.into_iter().filter(|f| matches!(f, SetupFinding::PieceFaceGone { .. })).collect::<Vec<_>>()
    };
    cut_a_corner(&mut s, id);
    assert!(gone(&s).is_empty(), "most of its top is there");
    run(&mut s, "component.activate", json!({"component": id}));
    let body = bodies_named(&s, id).remove(0);
    let slab = json!({"length": 10.0 * IN, "width": 10.0 * IN, "height": IN, "corner": there(&s, id, [-5.0 * IN, -5.0 * IN, 1.25 * IN]), "operation": "cut", "targets": [body]});
    run(&mut s, "solid.box", slab);
    run(&mut s, "component.activate", json!({"component": 0}));
    let said = gone(&s);
    assert_eq!(said, [SetupFinding::PieceFaceGone { fixture: "p".into(), point: Some(1) }]);
    assert!(said[0].is_red());
}

#[test]
fn a_plate_whose_component_is_gone_is_not_checked() {
    let (dir, mut s, def) = job();
    let setup = create(&mut s, &[plate("p", &def, 300.0)]);
    let id = component(&s, &setup);
    run(&mut s, "component.delete", json!({"component": id}));
    let (solids, _) = checked(&s, &setup, Some(dir.path()));
    assert!(solids.solids.is_empty());
    assert!(solids.unchecked[0].reason.contains("no longer in the design"), "{:?}", solids.unchecked);
}

#[test]
fn the_component_goes_where_the_setup_has_it_and_goes_out_with_it() {
    let (dir, mut s, def) = job();
    let setup = create(&mut s, &[plate("p", &def, 300.0)]);
    let id = component(&s, &setup);
    let digest = |s: &Session| checked(s, &setup, Some(dir.path())).1.workholding[0].def.model.sha256.clone();
    let (first, x) = (digest(&s), only_place(&s, id).unwrap().transform[3][0]);
    let mut moved = uses(&s, &setup);
    moved[0].at = Some(at(200.0));
    run(&mut s, "cam.setup.update", json!({"setup": setup, "workholding": moved}));
    assert_eq!(component(&s, &setup), id, "the same component");
    assert!((only_place(&s, id).unwrap().transform[3][0] - (x - 100.0)).abs() < 1e-9);
    assert_eq!(digest(&s), first, "moving it is no change of its shape");
    // Moved by hand in the design: the setup's place is still the one used, and that is said.
    let i = s.doc.occurrences.iter().position(|o| o.component == id).unwrap();
    s.doc_mut().occurrences[i].transform[3][1] += 5.0;
    let now = with_elsewhere(&s, manufacture_stock_joint::follow(&s, s.doc.manufacture.setup(&setup).unwrap()).into_owned());
    assert!(now.findings.contains(&SetupFinding::PieceElsewhere { fixture: "p".into() }), "{:?}", now.findings);
    // Saved again as it is, it is back there; once more has nothing to change.
    let same = json!({"setup": setup, "workholding": uses(&s, &setup)});
    run(&mut s, "cam.setup.update", same.clone());
    let now = with_elsewhere(&s, manufacture_stock_joint::follow(&s, s.doc.manufacture.setup(&setup).unwrap()).into_owned());
    assert!(!now.findings.contains(&SetupFinding::PieceElsewhere { fixture: "p".into() }), "{:?}", now.findings);
    assert!(s.execute("cam.setup.update", &same).unwrap_err().to_string().contains("nothing to change"));
    // A second setup with the same use gets a component of its own.
    let copied = uses(&s, &setup);
    let other = create(&mut s, &copied);
    assert_ne!(component(&s, &other), id);
    // Taken out of its setup, one nobody changed goes; the other setup's stays.
    run(&mut s, "cam.setup.update", json!({"setup": setup, "workholding": []}));
    let has = |s: &Session, id: u64| s.doc.components.iter().any(|c| c.id == id);
    let second = component(&s, &other);
    assert!(!has(&s, id) && has(&s, second));
    run(&mut s, "cam.setup.delete", json!({"setup": other}));
    assert!(!has(&s, second));
}

#[test]
fn a_saved_design_still_knows_nobody_changed_the_plate() {
    let (dir, mut s, def) = job();
    let setup = create(&mut s, &[plate("p", &def, 300.0)]);
    let path = dir.path().join("job.sc");
    run(&mut s, "file.save_as", json!({"path": path}));
    let mut again = Session { cam_fixture_folder: Some(dir.path().to_string_lossy().into_owned()), ..Session::default() };
    run(&mut again, "doc.open", json!({"path": path}));
    let piece = uses(&again, &setup).remove(0).piece.unwrap();
    // Read afresh, not from what this program kept.
    PIECES.lock().unwrap().clear();
    assert_eq!(piece_now(&again, &piece), PieceNow::AsInLibrary);
    assert!(checked(&again, &setup, Some(dir.path())).0.unchecked.is_empty());
}

#[test]
fn a_fixture_from_the_library_stays_drawn_from_it() {
    let (_dir, mut s, mut def) = job();
    def.source = "Fusion".into();
    let setup = create(&mut s, &[plate("p", &def, 300.0)]);
    // It is in the design to be changed there, and the setup's record says it is as in the library.
    let piece = uses(&s, &setup)[0].piece.clone().unwrap();
    assert_eq!(piece_now(&s, &piece), PieceNow::AsInLibrary);
}

#[test]
fn each_setup_has_its_own_plate_and_a_change_to_one_is_not_the_others() {
    let (dir, mut s, def) = job();
    let first = create(&mut s, &[plate("p", &def, 300.0)]);
    let second = create(&mut s, &[plate("p", &def, 300.0)]);
    let full = volume(&checked(&s, &first, Some(dir.path())).0);
    let id = component(&s, &first);
    assert_ne!(component(&s, &second), id);
    cut_a_corner(&mut s, id);
    assert!((full - volume(&checked(&s, &first, Some(dir.path())).0) - IN * IN * IN).abs() < 1e-3);
    let (other, now) = checked(&s, &second, Some(dir.path()));
    assert!((volume(&other) - full).abs() < 1e-6);
    assert!(!now.findings.iter().any(|f| matches!(f, SetupFinding::PieceEdited { .. })), "{:?}", now.findings);
}

#[test]
fn a_plate_in_a_rolled_back_timeline_is_not_checked_until_it_is_rolled_on() {
    let (dir, mut s, def) = job();
    let setup = create(&mut s, &[plate("p", &def, 300.0)]);
    s.doc_mut().marker = Some(1);
    s.refresh();
    let (solids, _) = checked(&s, &setup, Some(dir.path()));
    assert!(solids.solids.is_empty() && solids.unchecked[0].reason.contains("rolled back"), "{:?}", solids.unchecked);
    s.doc_mut().marker = None;
    s.refresh();
    assert!(checked(&s, &setup, Some(dir.path())).0.unchecked.is_empty());
}

/// What toolpaths keep clear of is the plate as it is in the design, not the library's: metal
/// added is kept clear of, and metal taken off is not.
#[test]
fn toolpaths_keep_clear_of_the_plate_as_it_was_changed() {
    use super::super::manufacture_fixture_keepout::{SAME_FRAME, fixture_keepout};
    let (dir, mut s, def) = job();
    let setup = create(&mut s, &[plate("p", &def, 300.0)]);
    let id = component(&s, &setup);
    let ends = |s: &Session| {
        let now = manufacture_stock_joint::follow(s, s.doc.manufacture.setup(&setup).unwrap()).into_owned();
        let out = fixture_keepout(&now, &[], Some(dir.path()), None, &SAME_FRAME, &|| false);
        assert!(out.unchecked.is_empty(), "{:?}", out.unchecked);
        let most = |k: usize| out.boxes.iter().map(|b| b.max[k]).fold(f64::MIN, f64::max);
        [most(0), most(2)]
    };
    let near = |a: [f64; 2], b: [f64; 2]| a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-6);
    let library = ends(&s);
    run(&mut s, "component.activate", json!({"component": id}));
    let body = bodies_named(&s, id).remove(0);
    let end = json!({"length": 2.0 * IN, "width": 8.0 * IN, "height": 4.0 * IN, "corner": there(&s, id, [3.0 * IN, -4.0 * IN, -IN]), "operation": "cut", "targets": [body]});
    run(&mut s, "solid.box", end);
    assert!(near(ends(&s), [library[0] - IN, library[1]]), "{:?} against {library:?}", ends(&s));
    let clamp =
        json!({"length": 10, "width": 10, "height": 20, "corner": there(&s, id, [0.0, 0.0, 1.5 * IN]), "operation": "new", "body_name": "Clamp"});
    run(&mut s, "solid.box", clamp);
    assert!(near(ends(&s), [library[0] - IN, library[1] + 20.0]), "{:?} against {library:?}", ends(&s));
}

/// A plate that is not in the library: a component of the design like any other, checked with no
/// library folder at all, and saved to the library as a person left it.
#[test]
fn a_plate_only_in_the_design_is_checked_and_goes_to_the_library_as_it_is_there() {
    let (dir, mut s, _) = job();
    let folder = dir.path().to_string_lossy().into_owned();
    let p = json!({"folder": folder, "name": "Trial", "length": 8.0 * IN, "width": 6.0 * IN, "thickness": 1.5 * IN, "in_design": true});
    let def: FixtureDef = serde_json::from_value(run(&mut s, "cam.fixtures.new_plate", p)["fixture"].clone()).unwrap();
    // Before it is a component, it is made from its sizes.
    let bare = create(&mut s, &[]);
    let preview = Setup { workholding: vec![plate("t", &def, 300.0)], ..s.doc.manufacture.setup(&bare).unwrap().clone() };
    let drawn = fixture_solids(&preview, None, None, &|| false).unwrap();
    assert!(drawn.unchecked.is_empty() && drawn.solids.len() == 1, "{:?}", drawn.unchecked);
    let setup = create(&mut s, &[plate("t", &def, 300.0)]);
    let id = component(&s, &setup);
    assert_eq!(s.doc.components.iter().find(|c| c.id == id).unwrap().name, "Setup 2, Trial");
    let names = bodies_named(&s, id);
    assert!(names.len() == 1 && !s.body_visible(&names[0]), "{names:?}: the setup draws it");
    for folder in [Some(dir.path()), None] {
        let (solids, now) = checked(&s, &setup, folder);
        assert!(solids.unchecked.is_empty() && solids.solids.len() == 1, "{:?}", solids.unchecked);
        assert!(!now.findings.iter().any(|f| matches!(f, SetupFinding::PieceEdited { .. })));
    }
    let full = volume(&checked(&s, &setup, None).0);
    // Without its component, as when that couldn't be made, no file of it is looked for either.
    let mut bare = Session { cam_fixture_folder: s.cam_fixture_folder.clone(), ..Session::default() };
    bare.set_doc((*s.doc).clone());
    super::super::manufacture::manufacture(&mut bare).setup_mut(&setup).unwrap().workholding[0].piece = None;
    let placed = run(&mut bare, "cam.setup.placement", json!({"setup": setup, "folder": folder}));
    assert_eq!(placed["findings"], json!([]), "{placed}");
    cut_a_corner(&mut s, id);
    let kept = run(&mut s, "cam.fixtures.plate_to_library", json!({"folder": folder, "fixture": def, "component": id}));
    let new: FixtureDef = serde_json::from_value(kept["fixture"].clone()).unwrap();
    // The setup takes the library's: nothing about it is changed or gone, with the corner cut.
    let mut uses = uses(&s, &setup);
    uses[0].def = new;
    uses[0].piece.as_mut().unwrap().made = kept["made"].as_str().unwrap().into();
    run(&mut s, "cam.setup.update", json!({"setup": setup, "workholding": uses}));
    assert_eq!(component(&s, &setup), id);
    let (solids, now) = checked(&s, &setup, Some(dir.path()));
    assert!(solids.unchecked.is_empty(), "{:?}", solids.unchecked);
    assert!((full - volume(&solids) - IN * IN * IN).abs() < 1e-3);
    assert!(!now.findings.iter().any(|f| matches!(f, SetupFinding::PieceEdited { .. } | SetupFinding::LibraryDiffers { .. })), "{:?}", now.findings);
    // And another design gets it from the library with the corner cut.
    let other = Setup { workholding: vec![FixtureUse { piece: None, ..uses[0].clone() }], ..now.clone() };
    let from_library = fixture_solids(&other, Some(dir.path()), None, &|| false).unwrap();
    assert!(from_library.unchecked.is_empty() && (volume(&from_library) - volume(&solids)).abs() < 1e-3, "{:?}", from_library.unchecked);
}

/// The second part of an op gets its own plate without what was changed on the first one's by
/// hand, and says so by name until that is changed too (Verify Vera, 2026-12-26).
#[test]
fn the_next_part_of_an_op_says_a_plate_came_without_its_hand_change() {
    let (dir, mut s, def) = job();
    let first = create(&mut s, &[plate("p", &def, 300.0), plate("q", &def, 700.0)]);
    run(&mut s, "cam.setup.update", json!({"setup": first, "name": "OP50"}));
    let id = component(&s, &first);
    cut_a_corner(&mut s, id);
    let made = run(&mut s, "cam.setup.next_part", json!({"setup": first}));
    assert_eq!(made["without_hand_changes"], json!(["p"]));
    let second = made["setup"].as_str().unwrap().to_string();
    let copy = component(&s, &second);
    let not_copied = |s: &Session| -> Vec<SetupFinding> {
        checked(s, &second, Some(dir.path())).1.findings.into_iter().filter(|f| matches!(f, SetupFinding::PieceNotCopied { .. })).collect()
    };
    let line = SetupFinding::PieceNotCopied { fixture: "p".into(), jaws: false, from: "OP50".into(), component: Some(copy) };
    assert_eq!(not_copied(&s), std::slice::from_ref(&line));
    assert!(line.is_red());
    let words =
        solidcraft_cam_sheet::setup_finding(&solidcraft_cam_sheet::by_name(&line, &uses(&s, &second)), solidcraft_cam_sheet::DisplayUnits::Inches);
    assert!(words.text.contains("Ring plate") && words.text.contains("in OP50 "), "{}", words.text);
    // Saved for something else it is still so.
    run(&mut s, "cam.setup.update", json!({"setup": second, "material_text": "17-4"}));
    assert_eq!(not_copied(&s), [line]);
    // The first part called something else, it is said by its new name.
    run(&mut s, "cam.setup.update", json!({"setup": first, "name": "OP50-1 rough"}));
    assert!(matches!(&not_copied(&s)[..], [SetupFinding::PieceNotCopied { from, .. }] if from == "OP50-1 rough"), "{:?}", not_copied(&s));
    // Changed here too, it is done; undone, it is back.
    cut_a_corner(&mut s, copy);
    assert!(not_copied(&s).is_empty());
    // Without that plate there is nothing to say either.
    let left = vec![uses(&s, &second)[1].clone()];
    run(&mut s, "cam.setup.update", json!({"setup": second, "workholding": left}));
    assert!(s.doc.manufacture.setup(&second).unwrap().findings.is_empty());
}

/// What `cmd` writes of the whole design with `params`, each file by its name, with the clock's
/// reading in a STEP or 3MF header left out; and its reply.
fn written(s: &mut Session, dir: &Path, cmd: &str, params: Value) -> (Vec<(String, Vec<u8>)>, Value) {
    let out = tempfile::Builder::new().prefix("out-").tempdir_in(dir).unwrap();
    let name = params["path"].as_str().unwrap().to_string();
    let mut params = params;
    params["path"] = json!(out.path().join(name).to_string_lossy());
    let reply = run(s, cmd, params);
    let mut files = Vec::new();
    let mut folders = vec![out.path().to_path_buf()];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                folders.push(path);
                continue;
            }
            let mut bytes = std::fs::read(&path).unwrap();
            if path.extension().is_some_and(|e| e == "step") {
                let text = String::from_utf8(bytes).unwrap();
                bytes = text.lines().filter(|l| !l.starts_with("FILE_NAME")).collect::<Vec<_>>().join("\n").into_bytes();
            }
            files.push((path.strip_prefix(out.path()).unwrap().to_string_lossy().into_owned(), bytes));
        }
    }
    files.sort();
    (files, reply)
}

/// Every way to write the whole design, and the name of its file.
const WHOLE: [(&str, &str); 16] = [
    ("file.export", "a.step"),
    ("file.export", "a.stl"),
    ("file.export", "a.3mf"),
    ("file.export", "a.obj"),
    ("file.export", "a.glb"),
    ("file.export", "a.usda"),
    ("file.export", "a.urdf"),
    ("file.export_step", "a.step"),
    ("file.export_stl", "a.stl"),
    ("file.export_3mf", "a.3mf"),
    ("file.export_obj", "a.obj"),
    ("file.save_mesh", "a.stl"),
    ("file.export_urdf", "a.urdf"),
    ("file.export_urdf_options", "a.urdf"),
    ("file.export_mjcf", "a.xml"),
    ("file.export_sdf", "a"),
];

/// A customer's file is of the part: with a plate in a setup it is the file it was without one.
#[test]
fn an_export_of_the_whole_design_leaves_the_setups_fixtures_out() {
    for assembly in [false, true] {
        let (dir, mut s, def) = job();
        if assembly {
            let lid = run(&mut s, "component.create", json!({"name": "Lid"}))["component"].as_u64().unwrap();
            run(&mut s, "solid.box", json!({"length": 40, "width": 30, "height": 5, "corner": [0, 0, 30], "body_name": "Cover"}));
            run(&mut s, "component.activate", json!({"component": 0}));
            assert_ne!(lid, 0);
        }
        let before: Vec<_> = WHOLE.iter().map(|(cmd, name)| written(&mut s, dir.path(), cmd, json!({"path": name}))).collect();
        let weight = |s: &Session| serde_json::to_value(s.mass_properties_listing(true).unwrap()).unwrap();
        let own = weight(&s);
        let setup = create(&mut s, &[plate("p", &def, 300.0)]);
        let id = component(&s, &setup);
        // What a person put inside the plate's component is workholding too.
        run(&mut s, "component.activate", json!({"component": id}));
        run(&mut s, "component.create", json!({"name": "Clamp"}));
        run(&mut s, "solid.box", json!({"length": 10, "width": 10, "height": 10, "corner": [300, 0, 50], "body_name": "Strap"}));
        run(&mut s, "component.activate", json!({"component": 0}));
        let design = s.doc.clone();
        for ((cmd, name), (files, _)) in WHOLE.iter().zip(&before) {
            let (now, reply) = written(&mut s, dir.path(), cmd, json!({"path": name}));
            assert_eq!(reply["fixtures_left_out"], json!(["Setup 1, Ring plate", "Stock, Setup 1"]), "{cmd} {name}: {reply}");
            let names = |files: &[(String, Vec<u8>)]| files.iter().map(|(n, b)| (n.clone(), b.len())).collect::<Vec<_>>();
            assert_eq!(names(&now), names(files), "{cmd} {name}, assembly {assembly}");
            assert!(now == *files, "{cmd} {name}, assembly {assembly}: the file isn't the one without the plate");
        }
        assert!(std::sync::Arc::ptr_eq(&s.doc, &design), "writing a file changes nothing in the design");
        // Its weight, and what a drawing shows, are the part's.
        assert_eq!(weight(&s), own);
        let whole = crate::drawing_view::shown(&s).unwrap().keep(&crate::drawing_view::Filter::default());
        let drawn: Vec<String> = whole.bodies.into_iter().map(|b| b.body).collect();
        assert_eq!(drawn, if assembly { vec!["Part", "Cover"] } else { vec!["Part"] });
    }
}

#[test]
fn a_fixture_is_exported_when_it_is_named_or_the_design_itself_is_written() {
    let (dir, mut s, def) = job();
    let setup = create(&mut s, &[plate("p", &def, 300.0)]);
    let name = bodies_named(&s, component(&s, &setup)).remove(0);
    let text = |files: &[(String, Vec<u8>)]| String::from_utf8_lossy(&files[0].1).into_owned();
    let (files, reply) = written(&mut s, dir.path(), "file.export", json!({"path": "a.step", "bodies": [name]}));
    assert!(reply.get("fixtures_left_out").is_none() && text(&files).contains(&name), "{reply}");
    // Showing it doesn't make it part of the customer's file.
    let c = component(&s, &setup);
    show(&mut s, c);
    assert!(s.body_visible(&name));
    let (files, reply) = written(&mut s, dir.path(), "file.export", json!({"path": "a.step", "visible_only": true}));
    assert_eq!(reply["fixtures_left_out"], json!(["Setup 1, Ring plate", "Stock, Setup 1"]));
    assert!(text(&files).contains("Part") && !text(&files).contains(&name));
    // Nor does writing its threads modelled, or a stamp, which is the design's own.
    let (_, reply) = written(&mut s, dir.path(), "file.export", json!({"path": "a.step", "stamp": true}));
    let stamp = reply["stamp"].clone();
    let (files, reply) = written(&mut s, dir.path(), "file.export", json!({"path": "a.step", "stamp": true, "model_threads": "all"}));
    assert_eq!((&reply["fixtures_left_out"], &reply["stamp"]), (&json!(["Setup 1, Ring plate", "Stock, Setup 1"]), &stamp), "{reply}");
    assert!(stamp.is_object() && !text(&files).contains(&name));
    let (files, reply) = written(&mut s, dir.path(), "file.export", json!({"path": "a.json"}));
    assert!(reply.get("fixtures_left_out").is_none() && text(&files).contains("Ring plate"));
    // With nothing else in the design there is no file to write, and it says why.
    run(&mut s, "solid.remove", json!({"bodies": ["Part"]}));
    let path = dir.path().join("none.step");
    let why = s.execute("file.export", &json!({"path": path.to_string_lossy()})).unwrap_err().to_string();
    assert!(why.contains("only fixtures") && !path.exists(), "{why}");
}

/// The main version shows a library fixture in the design as a linked component. This one reads the
/// library's, and says so in red once that component was changed; either way it is workholding.
#[test]
fn a_linked_fixture_changed_in_the_design_is_said_not_used() {
    let (dir, mut s, def) = job();
    let file = dir.path().join("vise.sc").to_string_lossy().into_owned();
    let mut vise = Session::default();
    run(&mut vise, "solid.box", json!({"length": 60, "width": 40, "height": 30, "body_name": "Vise body"}));
    run(&mut vise, "file.save", json!({"path": file}));
    let linked = run(&mut s, "component.insert_design", json!({"path": file}))["component"].as_u64().unwrap();
    let setup = create(&mut s, &[plate("p", &def, 300.0)]);
    let link = solidcraft_doc::manufacture::model::FixtureLink { use_id: "p".into(), component: linked, ..Default::default() };
    crate::cmd::manufacture::manufacture(&mut s).setup_mut(&setup).unwrap().fixture_links.push(link.clone());
    let said = |s: &Session| -> Vec<SetupFinding> {
        checked(s, &setup, Some(dir.path())).1.findings.into_iter().filter(|f| matches!(f, SetupFinding::LinkedChangeNotUsed { .. })).collect()
    };
    let (_, reply) = written(&mut s, dir.path(), "file.export", json!({"path": "a.step"}));
    assert_eq!(reply["fixtures_left_out"].as_array().map(Vec::len), Some(3), "{reply}");
    assert!(fixture_piece_bodies(&s).contains("Vise body"));
    assert!(said(&s).is_empty());
    run(&mut s, "component.break_link", json!({"component": linked}));
    let line = SetupFinding::LinkedChangeNotUsed { fixture: "p".into() };
    assert_eq!(said(&s), std::slice::from_ref(&line));
    assert!(line.is_red());
    // A rename, and a save and opening it again, keep the link with its setup.
    run(&mut s, "cam.setup.update", json!({"setup": setup, "name": "OP60"}));
    let job = dir.path().join("job.sc").to_string_lossy().into_owned();
    run(&mut s, "file.save", json!({"path": job}));
    run(&mut s, "doc.open", json!({"path": job}));
    assert_eq!(s.doc.manufacture.setup(&setup).unwrap().fixture_links, [link]);
    assert_eq!(said(&s), [line]);
}

/// A drawing of the part leaves the plate out; one of the plate itself still draws it, whether its
/// view names the plate or only hides the part.
#[test]
fn a_drawing_of_the_plate_itself_draws_it() {
    let (_dir, mut s, def) = job();
    let setup = create(&mut s, &[plate("p", &def, 300.0)]);
    let id = component(&s, &setup);
    let place = s.doc.occurrences.iter().find(|o| o.component == id).unwrap().id;
    let own: Vec<Vec<u64>> = crate::drawing_view::shown(&s).unwrap().bodies.into_iter().filter(|b| b.fixture.is_none()).map(|b| b.path).collect();
    let part = json!([{"path": own[0], "body": "Part"}]);
    // The design hides the plate, so a view that draws it is asked for whatever the design hides.
    let of = |s: &mut Session, mut p: Value| {
        p["shows"] = json!("all");
        s.execute("drawing.view.snapshot", &p).map(|r| r["source"]["bodies"].as_u64().unwrap())
    };
    assert_eq!(of(&mut s, json!({})).unwrap(), 1);
    assert_eq!(of(&mut s, json!({"source": {"occurrences": [[place]]}})).unwrap(), 1);
    assert_eq!(of(&mut s, json!({"source": {"occurrences": [[], [place]]}})).unwrap(), 2);
    // The stock is one more the design hides, drawn here with the plate.
    assert_eq!(of(&mut s, json!({"hide_bodies": part})).unwrap(), 2);
    run(&mut s, "drawing.create", json!({}));
    let mut listed = |mut p: Value| {
        (p["sheet"], p["shows"]) = (json!("Sheet 1"), json!("all"));
        let view = run(&mut s, "drawing.view.base", p)["view"].clone();
        let read = run(&mut s, "drawing.view.inspect", json!({"view": view}));
        read["bodies"].as_array().unwrap().iter().map(|b| (b["path"] == json!([place]), b["drawn"].as_bool().unwrap())).collect::<Vec<_>>()
    };
    assert_eq!(listed(json!({})), [(false, true)]);
    assert_eq!(listed(json!({"source": {"occurrences": [[place]]}})), [(false, false), (true, true)]);
    assert_eq!(listed(json!({"hide_bodies": part})), [(false, false), (true, true), (false, true)]);
}

/// A pocket cut in Design through the parts of an assembly, with no body named, takes no metal from
/// a plate under them: its eye is off, so nobody would see it cut.
#[test]
fn a_cut_that_names_no_body_leaves_the_fixtures_alone() {
    let (_dir, mut s, def) = job();
    run(&mut s, "component.create", json!({"name": "Block"}));
    run(&mut s, "component.activate", json!({"component": 0}));
    run(&mut s, "component.move_bodies", json!({"bodies": ["Part"], "component": "Block"}));
    let setup = create(&mut s, &[plate("p", &def, 0.0)]);
    let id = component(&s, &setup);
    // What a person put inside the plate's component is workholding too.
    run(&mut s, "component.activate", json!({"component": id}));
    run(&mut s, "component.create", json!({"name": "Clamp"}));
    run(&mut s, "solid.box", json!({"length": 40, "width": 30, "height": 5, "corner": [0, 0, 30], "body_name": "Strap"}));
    run(&mut s, "component.activate", json!({"component": 0}));
    let fixtures = fixture_piece_bodies(&s);
    assert!(fixtures.contains("Strap") && fixtures.contains("Stock") && fixtures.len() == 3 && !fixtures.contains("Part"), "{fixtures:?}");
    let volumes = |s: &Session| -> std::collections::BTreeMap<String, f64> {
        let st = s.model.state();
        st.bodies.iter().map(|b| (b.name.clone(), crate::kernel::measure(&b.body).unwrap().volume)).collect()
    };
    let before = volumes(&s);
    let moved = |s: &Session| -> Vec<String> {
        volumes(s).into_iter().filter(|(n, v)| before.get(n).is_none_or(|was| (was - v).abs() > 1e-6)).map(|(n, _)| n).collect()
    };
    run(&mut s, "sketch.create", json!({"plane": "XY", "name": "Pocket"}));
    run(&mut s, "sketch.circle.center", json!({"center": [20, 15], "radius": 5}));
    run(&mut s, "sketch.finish", json!({}));
    let cut = json!({"sketch": "Pocket", "operation": "cut", "distance": 200, "direction": "symmetric"});
    let steps = s.undo.len();
    for all in [false, true] {
        let mut p = cut.clone();
        p["all_bodies_touched"] = json!(all);
        run(&mut s, "solid.extrude", p);
        assert_eq!(moved(&s), ["Part"], "all bodies {all}");
        run(&mut s, "edit.undo", json!({}));
        assert_eq!(s.undo.len(), steps);
    }
    // With its eye on it is still a fixture.
    let plate_body = fixtures.iter().find(|n| *n != "Strap" && *n != "Stock").unwrap().clone();
    let st = s.model.state();
    let of = st.bodies.iter().zip(s.doc.model_body_components(&st)).find(|(b, _)| b.name == plate_body).unwrap().1;
    show(&mut s, of);
    assert!(s.body_visible(&plate_body));
    run(&mut s, "solid.extrude", cut.clone());
    assert_eq!(moved(&s), ["Part"]);
    run(&mut s, "edit.undo", json!({}));
    // Named, it is cut.
    let mut p = cut;
    p["participants"] = json!([plate_body]);
    run(&mut s, "solid.extrude", p);
    assert_eq!(moved(&s), [plate_body]);
}
