//! Soft jaws cut to the part are a component of the design: cut again with the setup until a
//! person changes them there.

use serde_json::Value;
use solidcraft_derive::json;
use solidcraft_doc::manufacture::model::{FixtureConfig, JawCut, SetupFinding, SoftJawNote};

use super::super::manufacture_fixture_piece::piece_elsewhere;
use super::super::manufacture_fixture_solids::{FixtureSolids, fixture_solids, tests as solids_tests};
use super::super::manufacture_toolpath::fixture_stock_box;
use super::super::{manufacture_soft_jaws, manufacture_stock_joint};
use super::*;

/// A jaw of the test vise, 120 x 20 x 40, and what a 60 long part 5 into it and 10 deep takes out.
const JAW: f64 = 96_000.0;
const POCKET: f64 = 3000.0;

fn run(s: &mut Session, id: &str, params: Value) -> Value {
    s.execute(id, &params).unwrap_or_else(|e| panic!("{id} {params}: {e}"))
}

/// A 60 x 50 x 30 part and its setup, held 10 deep in the test vise's jaws cut 5 into each.
fn job() -> (tempfile::TempDir, Session, String) {
    let dir = solids_tests::folder();
    let hash = solids_tests::write_vise(dir.path());
    let mut s = Session { cam_fixture_folder: Some(dir.path().to_string_lossy().into_owned()), ..Session::default() };
    run(&mut s, "solid.box", json!({"length": 60, "width": 50, "height": 30, "corner": [0, 0, -30], "body_name": "Part"}));
    let setup = run(
        &mut s,
        "cam.setup.create",
        json!({"part_bodies": ["Part"], "wcs": {"origin": [0, 0, 0], "x_axis": [1, 0, 0], "z_axis": [0, 0, 1]}, "stock": {"kind": "box", "min": [0, 0, -30], "max": [60, 50, 0]}, "workholding": [vise(&hash, 5.0, None)]}),
    );
    (dir, s, setup["setup"].as_str().unwrap().to_string())
}

fn vise(hash: &str, into: f64, jaws: Option<DesignPiece>) -> FixtureUse {
    let config = FixtureConfig { grip: Some(10.0), cut: Some(JawCut { into, clearance: 0.0, to: None }), ..solids_tests::plain() };
    let def = solids_tests::vise(hash);
    FixtureUse { id: String::new(), def, config, at: None, offset: None, idle: false, group: None, joined: None, joint: None, piece: None, jaws }
}

fn the_use(s: &Session, setup: &str) -> FixtureUse {
    s.doc.manufacture.setup(setup).unwrap().workholding[0].clone()
}

fn jaws(s: &Session, setup: &str) -> DesignPiece {
    the_use(s, setup).jaws.unwrap()
}

fn save(s: &mut Session, setup: &str, u: &FixtureUse) {
    run(s, "cam.setup.update", json!({"setup": setup, "workholding": [u]}));
}

/// Saves the setup as it is: refused, and nothing in the design changes.
fn save_as_is(s: &mut Session, setup: &str) {
    let (features, u) = (s.doc.features.len(), the_use(s, setup));
    let said = s.execute("cam.setup.update", &json!({"setup": setup, "workholding": [u]})).unwrap_err().to_string();
    assert!(said.contains("nothing to change"), "{said}");
    assert_eq!((s.doc.features.len(), the_use(s, setup)), (features, u));
}

fn names(s: &Session, component: u64) -> Vec<String> {
    let st = s.model.state();
    let owners = s.doc.model_body_components(&st);
    st.bodies.iter().zip(owners).filter(|(_, o)| *o == component).map(|(b, _)| b.name.clone()).collect()
}

/// The metal of the component's bodies, mm3.
fn metal(s: &Session, component: u64) -> f64 {
    bodies_of(s, component).unwrap().iter().map(|b| b.volume_at(0.0).unwrap()).sum()
}

/// What the checks see: the fixtures with their jaws cut, and what is said of them.
fn checked(s: &Session, setup: &str) -> (FixtureSolids, Vec<SetupFinding>) {
    let folder = s.cam_fixture_folder.clone().unwrap();
    let now = manufacture_stock_joint::follow(s, s.doc.manufacture.setup(setup).unwrap()).into_owned();
    let mut solids = fixture_solids(&now, Some(Path::new(&folder)), fixture_stock_box(s, &now), &|| false).unwrap();
    let held = manufacture_soft_jaws::held(&now, &s.world_state().unwrap());
    let cut = cut_to_part(&mut solids, &now, &held, &|| false);
    (solids, cut.findings)
}

fn jaw_metal(solids: &FixtureSolids) -> f64 {
    solids.solids.iter().filter(|x| x.body != "Body").map(|x| x.solid.volume_at(0.0).unwrap()).sum()
}

fn says(findings: &[SetupFinding], what: &SoftJawNote) -> bool {
    findings.iter().any(|f| matches!(f, SetupFinding::SoftJaws { what: w, .. } if w == what))
}

/// Drills a 10 mm hole down through the first jaw in its component, away from the pocket.
fn change(s: &mut Session, component: u64) -> f64 {
    let was = metal(s, component);
    run(s, "component.activate", json!({"component": component}));
    let body = names(s, component).remove(0);
    // Commands take the design's axes.
    let at = s.world_state().unwrap().body(&body).unwrap().body.exact_bounds().unwrap().min;
    let base = json!([at.x + 10.0, at.y + 10.0, at.z - 5.0]);
    run(s, "solid.cylinder", json!({"radius": 5, "height": 60, "base": base, "operation": "cut", "targets": [body]}));
    run(s, "component.activate", json!({"component": 0}));
    was - metal(s, component)
}

#[test]
fn cut_jaws_are_a_hidden_component_and_one_undo_takes_them_back_with_the_setup() {
    let (_dir, mut s, setup) = job();
    let piece = jaws(&s, &setup);
    let c = s.doc.components.iter().find(|c| c.id == piece.component).unwrap();
    assert_eq!(c.name, "Setup 1, Part soft jaws");
    let bodies = names(&s, piece.component);
    assert_eq!(bodies.len(), 2);
    assert!(bodies.iter().all(|b| !s.body_visible(b)), "{bodies:?}: the setup draws them");
    assert!((metal(&s, piece.component) - 2.0 * (JAW - POCKET)).abs() < 1e-3);
    assert_eq!(piece_now(&s, &piece), PieceNow::AsInLibrary);
    // The part and its stock are not taken for them, nor the other way round.
    let pieces = super::super::manufacture_fixture_piece::fixture_piece_bodies(&s);
    assert!(bodies.iter().all(|b| pieces.contains(b)) && !pieces.contains("Part"), "{pieces:?}");
    // They stand in the design where the setup has the vise.
    let world = s.world_state().unwrap();
    let (solids, _) = checked(&s, &setup);
    let place = |b: &Body| b.exact_bounds().unwrap().min;
    let mut there: Vec<_> = bodies.iter().map(|n| place(&world.body(n).unwrap().body)).collect();
    let to_design = s.doc.manufacture.setup(&setup).unwrap().wcs.origin;
    let mut drawn: Vec<_> = solids.solids.iter().filter(|x| x.body != "Body").map(|x| place(&x.solid)).collect();
    there.sort_by(|a, b| a.y.total_cmp(&b.y));
    drawn.sort_by(|a, b| a.y.total_cmp(&b.y));
    for (a, b) in there.iter().zip(&drawn) {
        let off = [a.x - b.x - to_design[0], a.y - b.y - to_design[1], a.z - b.z - to_design[2]];
        assert!(off.iter().all(|d| d.abs() < 1e-6), "{a:?} against {b:?}");
    }
    run(&mut s, "edit.undo", json!({}));
    assert!(s.doc.manufacture.setups.is_empty() && !s.doc.components.iter().any(|c| c.id == piece.component));
    run(&mut s, "edit.redo", json!({}));
    assert_eq!(names(&s, piece.component).len(), 2);
}

#[test]
fn a_saved_setup_cuts_them_again_in_the_same_component() {
    let (_dir, mut s, setup) = job();
    let piece = jaws(&s, &setup);
    let mut u = the_use(&s, &setup);
    // Saved as it is: nothing of them changes.
    let features = s.doc.features.len();
    save_as_is(&mut s, &setup);
    u.config.cut.as_mut().unwrap().into = 7.0;
    save(&mut s, &setup, &u);
    let now = jaws(&s, &setup);
    assert_eq!((now.component, s.doc.features.len()), (piece.component, features));
    assert_ne!(now.made, piece.made);
    // 60 long, 7 into the jaw, 10 deep.
    assert!((metal(&s, now.component) - 2.0 * (JAW - 4200.0)).abs() < 1e-3);
    assert_eq!(piece_now(&s, &now), PieceNow::AsInLibrary);
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(jaws(&s, &setup), piece);
    assert!((metal(&s, piece.component) - 2.0 * (JAW - POCKET)).abs() < 1e-3);
    // Not cut any more: out of the design.
    u = the_use(&s, &setup);
    u.config.cut = None;
    save(&mut s, &setup, &u);
    assert!(the_use(&s, &setup).jaws.is_none());
    assert!(!s.doc.components.iter().any(|c| c.id == piece.component));
}

#[test]
fn changed_jaws_are_checked_as_they_are_and_never_cut_again() {
    let (_dir, mut s, setup) = job();
    let piece = jaws(&s, &setup);
    let before = jaw_metal(&checked(&s, &setup).0);
    assert!((before - 2.0 * (JAW - POCKET)).abs() < 1e-3);
    let hole = change(&mut s, piece.component);
    assert!(hole > 100.0, "{hole}");
    let (solids, said) = checked(&s, &setup);
    assert!(solids.unchecked.is_empty(), "{:?}", solids.unchecked);
    assert!((before - jaw_metal(&solids) - hole).abs() < 1e-3);
    assert!(says(&said, &SoftJawNote::ChangedInDesign), "{said:?}");
    // Saved again, they stay as they are.
    save_as_is(&mut s, &setup);
    assert_eq!(jaws(&s, &setup), piece);
    assert!((before - jaw_metal(&checked(&s, &setup).0) - hole).abs() < 1e-3);
    // The part changed since: said, and a save doesn't take that back, for they are not cut to it.
    run(&mut s, "solid.box", json!({"length": 4, "width": 4, "height": 4, "corner": [28, 23, -4], "operation": "cut", "targets": ["Part"]}));
    assert!(says(&checked(&s, &setup).1, &SoftJawNote::PartChanged));
    save_as_is(&mut s, &setup);
    assert!(says(&checked(&s, &setup).1, &SoftJawNote::PartChanged));
    // Let go of, new ones are cut, and the changed ones stay in the design.
    let mut u = the_use(&s, &setup);
    u.jaws = None;
    save(&mut s, &setup, &u);
    let new = jaws(&s, &setup);
    assert_ne!(new.component, piece.component);
    assert_eq!(names(&s, piece.component).len(), 2);
    assert!((metal(&s, new.component) - 2.0 * (JAW - POCKET)).abs() < 1e-3);
}

#[test]
fn changed_jaws_in_a_vise_opened_differently_or_gone_from_the_design_are_not_checked() {
    let (_dir, mut s, setup) = job();
    let piece = jaws(&s, &setup);
    change(&mut s, piece.component);
    let mut u = the_use(&s, &setup);
    u.config.cut.as_mut().unwrap().into = 7.0;
    save(&mut s, &setup, &u);
    assert_eq!(jaws(&s, &setup), piece);
    let (solids, _) = checked(&s, &setup);
    assert!(solids.solids.is_empty() && solids.unchecked[0].reason.contains("open by another amount"), "{:?}", solids.unchecked);
    run(&mut s, "edit.undo", json!({}));
    assert!(checked(&s, &setup).0.unchecked.is_empty());
    run(&mut s, "component.delete", json!({"component": piece.component}));
    let (solids, _) = checked(&s, &setup);
    assert!(solids.solids.is_empty() && solids.unchecked[0].reason.contains("Cut the jaws again"), "{:?}", solids.unchecked);
}

#[test]
fn jaws_go_with_their_setup_unless_a_person_changed_them() {
    let (_dir, mut s, setup) = job();
    let piece = jaws(&s, &setup);
    run(&mut s, "cam.setup.delete", json!({"setup": setup}));
    assert!(!s.doc.components.iter().any(|c| c.id == piece.component));
    run(&mut s, "edit.undo", json!({}));
    change(&mut s, piece.component);
    run(&mut s, "cam.setup.delete", json!({"setup": setup}));
    assert_eq!(names(&s, piece.component).len(), 2);
}

#[test]
fn only_a_change_to_the_jaws_puts_a_toolpath_out_of_date_and_their_pocket_stays_open() {
    use super::super::manufacture_fixture_keepout::{SAME_FRAME, fixture_keepout_key};
    let (dir, mut s, setup) = job();
    let key = |s: &Session| {
        let now = manufacture_stock_joint::follow(s, s.doc.manufacture.setup(&setup).unwrap()).into_owned();
        fixture_keepout_key(&now, Some(dir.path()), None, &SAME_FRAME)
    };
    let pockets = |s: &Session| {
        let now = manufacture_stock_joint::follow(s, s.doc.manufacture.setup(&setup).unwrap()).into_owned();
        let solids = fixture_solids(&now, Some(dir.path()), None, &|| false).unwrap();
        manufacture_soft_jaws::pockets(&solids, &now, &manufacture_soft_jaws::held(&now, &s.world_state().unwrap()), &|| false).len()
    };
    let before = key(&s);
    // The same with no component, as an older design has it.
    let piece = jaws(&s, &setup);
    super::super::manufacture::manufacture(&mut s).setup_mut(&setup).unwrap().workholding[0].jaws = None;
    assert_eq!(key(&s), before);
    super::super::manufacture::manufacture(&mut s).setup_mut(&setup).unwrap().workholding[0].jaws = Some(piece.clone());
    assert_eq!((key(&s), pockets(&s)), (before.clone(), 2));
    change(&mut s, piece.component);
    assert_ne!(key(&s), before);
    assert_eq!(pockets(&s), 2);
}

#[test]
fn jaws_that_cant_be_made_dont_stop_the_setup_from_being_saved() {
    let (_dir, mut s, setup) = job();
    let piece = jaws(&s, &setup);
    // The library's folder away: the jaws can't be cut again, and those there stay.
    let folder = s.cam_fixture_folder.take();
    let mut u = the_use(&s, &setup);
    u.config.cut.as_mut().unwrap().into = 7.0;
    save(&mut s, &setup, &u);
    assert_eq!(the_use(&s, &setup).config.cut.unwrap().into, 7.0);
    assert_eq!(jaws(&s, &setup), piece);
    s.cam_fixture_folder = folder;
    save(&mut s, &setup, &u);
    assert!((metal(&s, piece.component) - 2.0 * (JAW - 4200.0)).abs() < 1e-3, "the next save makes them");
    // A try that fails half way leaves nothing of itself.
    let before = (s.doc.clone(), s.visibility.clone());
    let none: Option<()> = or_as_it_was(&mut s, |s| {
        run(s, "solid.box", json!({"length": 5, "width": 5, "height": 5, "operation": "new", "body_name": "Half made"}));
        run(s, "browser.visibility", json!({"items": ["Half made"], "visible": false}));
        None
    });
    assert!(none.is_none() && s.model.state().body("Half made").is_none());
    assert_eq!((s.doc.features.len(), &s.visibility.hidden_bodies), (before.0.features.len(), &before.1.hidden_bodies));
}

/// Jaws a person drilled and then moved are still drilled wherever they are read, and moving them
/// is said.
#[test]
fn drilled_jaws_moved_by_hand_keep_their_hole() {
    let (_dir, mut s, setup) = job();
    let piece = jaws(&s, &setup);
    let hole = change(&mut s, piece.component);
    let before = jaw_metal(&checked(&s, &setup).0);
    assert!(!piece_elsewhere(&s, &piece));
    let i = s.doc.occurrences.iter().position(|o| o.component == piece.component).unwrap();
    s.doc_mut().occurrences[i].transform[3][0] += 40.0;
    s.refresh();
    assert!(piece_elsewhere(&s, &piece));
    assert!(hole > 1.0 && piece_now(&s, &piece) == PieceNow::Edited);
    assert!((jaw_metal(&checked(&s, &setup).0) - before).abs() < 1e-3);
}

/// Moves the jaws' component as a person does and says how much metal the hole takes out after.
fn hole_after(moves: &[(&str, bool)]) -> (f64, f64) {
    let (_dir, mut s, setup) = job();
    let piece = jaws(&s, &setup);
    let whole = metal(&s, piece.component);
    let hole = change(&mut s, piece.component);
    let occurrence = s.doc.occurrences.iter().find(|o| o.component == piece.component).unwrap().id;
    for (id, capture) in moves {
        let params = if *id == "occurrence.move" {
            json!({"occurrence": occurrence, "space": "world", "translate": [50, 0, 0], "capture": capture, "move_grounded": true})
        } else {
            json!({})
        };
        run(&mut s, id, params);
    }
    let left = whole - metal(&s, piece.component);
    // Whatever the move did to the hole, the jaws with a person's own step stay in the design.
    run(&mut s, "cam.setup.delete", json!({"setup": setup}));
    assert!(s.doc.components.iter().any(|c| c.id == piece.component), "{moves:?}");
    (hole, left)
}

#[test]
fn a_person_s_hole_stays_in_the_design_however_the_jaws_are_moved() {
    // On screen the move and its History step are two commands; a script does both in one.
    for moves in [&[("occurrence.move", false), ("component.capture_position", false)][..], &[("occurrence.move", true)]] {
        let (hole, left) = hole_after(moves);
        assert!((hole - left).abs() < 1e-3, "{moves:?}: {hole} became {left}");
    }
}

#[test]
fn the_next_part_of_an_op_says_its_soft_jaws_came_without_a_hand_change() {
    let (_dir, mut s, first) = job();
    let changed = jaws(&s, &first).component;
    let hole = change(&mut s, changed);
    let made = run(&mut s, "cam.setup.next_part", json!({"setup": first}));
    let second = made["setup"].as_str().unwrap().to_string();
    let own = jaws(&s, &second).component;
    assert_ne!(own, changed);
    assert!(hole > 0.0 && (metal(&s, own) - metal(&s, changed) - hole).abs() < 1e-3, "cut to the part again, without the hole");
    let stored = |s: &Session| s.doc.manufacture.setup(&second).unwrap().findings.clone();
    assert!(matches!(&stored(&s)[..], [SetupFinding::PieceNotCopied { jaws: true, component: Some(c), .. }] if *c == own), "{:?}", stored(&s));
    let still = |s: &Session| {
        let x = s.doc.manufacture.setup(&second).unwrap();
        x.findings.iter().any(|f| crate::cmd::manufacture_fixture_piece::still_not_copied(s, &x.workholding, f))
    };
    assert!(still(&s));
    change(&mut s, own);
    assert!(!still(&s));
}

/// A typed blank changed in Design is no other kind of stock: its jaws are cut to the part as before.
#[test]
fn a_stock_changed_in_design_leaves_the_pocket_the_part_s_own() {
    for (how, corner) in [("cut", [55.0, 45.0, -10.0]), ("join", [20.0, 20.0, -5.0])] {
        let (_dir, mut s, setup) = job();
        let stock = json!({"kind": "box", "min": [-1, -1, -30], "max": [61, 51, 1]});
        run(&mut s, "cam.setup.update", json!({"setup": setup, "stock": stock}));
        let was = jaw_metal(&checked(&s, &setup).0);
        let piece = s.doc.manufacture.setup(&setup).unwrap().stock_piece.clone().unwrap();
        let body = names(&s, piece.component).remove(0);
        run(&mut s, "component.activate", json!({"component": piece.component}));
        run(&mut s, "solid.box", json!({"length": 15, "width": 15, "height": 20, "corner": corner, "operation": how, "targets": [body]}));
        run(&mut s, "component.activate", json!({"component": 0}));
        assert!(s.doc.manufacture.setup(&setup).unwrap().stock_typed.is_some());
        let now = jaw_metal(&checked(&s, &setup).0);
        assert!((now - was).abs() < 1e-3 * was, "{how}: {now} against {was}");
    }
}

/// A vise ticked for the same part has the holding vise's cut jaws in the design, as the checks have
/// them, and loses them with its tick.
#[test]
fn a_vise_ticked_for_the_same_part_has_the_cut_jaws_too() {
    use solidcraft_doc::manufacture::model::{Frame, WorkOffset};
    let (_dir, mut s, setup) = job();
    let u = the_use(&s, &setup);
    let stands = {
        let su = s.doc.manufacture.setup(&setup).unwrap();
        solidcraft_cam_fixture::place(&su.workholding, &su.stock, None).unwrap().fixtures[0].frame
    };
    let first = FixtureUse { offset: Some(WorkOffset::G54), ..u.clone() };
    let at = Frame { origin: [stands.origin[0] + 300.0, stands.origin[1], stands.origin[2]], ..stands };
    let second = FixtureUse { id: "vise-2".into(), at: Some(at), offset: Some(WorkOffset::Standard { number: 55 }), piece: None, jaws: None, ..u };
    run(&mut s, "cam.setup.update", json!({"setup": setup, "workholding": [first, second], "run_on": ["vise-2"]}));
    let jaws_of = |s: &Session, k: usize| s.doc.manufacture.setup(&setup).unwrap().workholding[k].jaws.clone();
    let [Some(one), Some(two)] = [jaws_of(&s, 0), jaws_of(&s, 1)] else { panic!("{:?}", s.doc.manufacture.setup(&setup).unwrap().workholding) };
    assert_ne!(one.component, two.component);
    assert!((metal(&s, one.component) - metal(&s, two.component)).abs() < 1e-3);
    assert!((metal(&s, two.component) - 2.0 * (JAW - POCKET)).abs() < 1e-3, "{}", metal(&s, two.component));
    let (solids, _) = checked(&s, &setup);
    assert!((jaw_metal(&solids) - 4.0 * (JAW - POCKET)).abs() < 1e-3, "{}", jaw_metal(&solids));
    assert!(!piece_elsewhere(&s, &two), "it stands where the setup has it");
    let said = manufacture_soft_jaws::with_findings(s.doc.manufacture.setup(&setup).unwrap().clone(), &s).findings;
    assert!(!says(&said, &SoftJawNote::HoldsNothing), "{said:?}");
    run(&mut s, "cam.setup.update", json!({"setup": setup, "run_on": []}));
    assert!(jaws_of(&s, 0).is_some() && jaws_of(&s, 1).is_none());
}
