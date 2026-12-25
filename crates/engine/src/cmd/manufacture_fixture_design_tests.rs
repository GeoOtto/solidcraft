//! A library fixture shown in the design is workholding: never exported, weighed, drawn or taken
//! for the part (plan "Library fixtures linked into Design", Vera's conditions).

use serde_json::Value;
use solidcraft_derive::json;
use solidcraft_doc::manufacture::model::FixtureLink;

use crate::Session;
use crate::cmd::manufacture_fixture_solids::tests::{folder, write_vise};

fn run(s: &mut Session, id: &str, params: Value) -> Value {
    s.execute(id, &params).unwrap_or_else(|e| panic!("{id} {params}: {e}"))
}

/// Links the STEP file `file` into the design as a new component (as a library fixture is), and
/// gives that component.
fn insert_linked(s: &mut Session, file: &std::path::Path) -> u64 {
    let before: Vec<u64> = s.doc.links.keys().copied().collect();
    run(s, "file.insert_step", json!({"path": file.to_string_lossy()}));
    let added: Vec<u64> = s.doc.links.keys().copied().filter(|c| !before.contains(c)).collect();
    assert_eq!(added.len(), 1, "one link added: {:?}", s.doc.links);
    added[0]
}

/// A design of one part box and the test vise linked in from its STEP file, with a setup that
/// shows the vise. Returns the session, the folder that holds the file, and the vise's component.
fn part_and_vise() -> (Session, tempfile::TempDir, u64) {
    let dir = folder();
    write_vise(dir.path());
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 40, "width": 30, "height": 20, "corner": [-20, 0, 300], "body_name": "Part"}));
    let vise = dir.path().join("vise.step");
    let comp = insert_linked(&mut s, &vise);
    run(&mut s, "cam.setup.create", json!({"name": "OP50", "part_bodies": ["Part"]}));
    std::sync::Arc::make_mut(&mut s.doc_mut().manufacture).setups[0].fixture_links =
        vec![FixtureLink { use_id: "vise".into(), component: comp, ..FixtureLink::default() }];
    (s, dir, comp)
}

#[test]
fn the_fixtures_bodies_are_known_by_the_setup_that_shows_them() {
    let (mut s, _dir, _) = part_and_vise();
    let mut names: Vec<String> = super::fixture_body_names(&s).into_iter().collect();
    names.sort();
    assert_eq!(names.len(), 3, "{names:?}");
    assert!(!names.iter().any(|n| n == "Part"), "{names:?}");
    // No setup shows a fixture: nothing is a fixture's.
    std::sync::Arc::make_mut(&mut s.doc_mut().manufacture).setups[0].fixture_links.clear();
    assert!(super::fixture_body_names(&s).is_empty());
}

#[test]
fn every_export_leaves_the_fixture_out_unless_it_is_named() {
    let (mut s, dir, _) = part_and_vise();
    for ext in ["step", "stl", "3mf", "obj"] {
        let all = dir.path().join(format!("all.{ext}"));
        let part = dir.path().join(format!("part.{ext}"));
        run(&mut s, "file.export", json!({"path": all.to_string_lossy()}));
        run(&mut s, "file.export", json!({"path": part.to_string_lossy(), "bodies": ["Part"]}));
        let (a, p) = (std::fs::read(&all).unwrap(), std::fs::read(&part).unwrap());
        if ext == "step" || ext == "obj" {
            let a = String::from_utf8_lossy(&a);
            assert!(!a.contains("Moving") && !a.contains("Fixed"), "{ext}: the vise's jaws were written");
            assert!(a.contains("Part"), "{ext}");
        } else {
            assert_eq!(a.len(), p.len(), "{ext}: the export holds more than the part");
        }
        // Only what the design shows: the same.
        let shown = dir.path().join(format!("shown.{ext}"));
        run(&mut s, "file.export", json!({"path": shown.to_string_lossy(), "visible_only": true}));
        if ext == "stl" {
            assert_eq!(std::fs::read(&shown).unwrap().len(), p.len(), "{ext} visible_only");
        }
    }
    // Named, it is written.
    let named = dir.path().join("named.obj");
    let fixture: Vec<String> = super::fixture_body_names(&s).into_iter().collect();
    run(&mut s, "file.export", json!({"path": named.to_string_lossy(), "bodies": fixture}));
    assert!(std::fs::metadata(&named).unwrap().len() > 0);
}

#[test]
fn the_mass_of_the_design_leaves_the_fixture_out() {
    let (mut s, _dir, _) = part_and_vise();
    let with = run(&mut s, "assembly.mass_properties", json!({}));
    let mut alone = Session::default();
    run(&mut alone, "solid.box", json!({"length": 40, "width": 30, "height": 20, "corner": [-20, 0, 300], "body_name": "Part"}));
    let part = run(&mut alone, "assembly.mass_properties", json!({}));
    // Every occurrence weighed, and their sum: the fixture's are not among them.
    let kg = |v: &Value| -> (usize, f64) {
        let all = v["occurrences"].as_array().cloned().unwrap_or_default();
        (all.len(), all.iter().map(|o| o["mass"]["mass_kg"].as_f64().unwrap_or(0.0)).sum())
    };
    let (n, m) = kg(&part);
    assert!(n > 0 && m > 0.0, "{part}");
    let (nw, mw) = kg(&with);
    assert_eq!(nw, n, "{with}");
    assert!((mw - m).abs() < 1e-9, "{mw} vs {m}");
}

#[test]
fn no_drawing_view_draws_the_fixture() {
    let (s, _dir, _) = part_and_vise();
    let shown = crate::drawing_view::shown(&s).unwrap_or_else(|_| panic!("nothing shown"));
    let names: Vec<&str> = shown.bodies.iter().map(|b| shown.state.bodies[b.index].name.as_str()).collect();
    assert_eq!(names, vec!["Part"]);
}

#[test]
fn the_part_and_its_stock_never_take_the_fixture() {
    let (mut s, _dir, _) = part_and_vise();
    // Left out, the part is the visible bodies but the fixture's: the stock is round the part alone.
    let id = run(&mut s, "cam.setup.create", json!({"name": "OP60"}))["setup"].as_str().unwrap().to_string();
    let setup = s.doc.manufacture.setups.iter().find(|x| x.id == id).unwrap();
    assert_eq!(setup.part_bodies, vec!["Part".to_string()]);
    // Named as the part, a fixture's body is refused.
    let jaw = super::fixture_body_names(&s).into_iter().next().unwrap();
    let err = s.execute("cam.setup.create", &json!({"name": "OP70", "part_bodies": [jaw.clone()]})).unwrap_err().to_string();
    assert!(err.contains("is a fixture's body"), "{err}");
    let err = s.execute("cam.setup.update", &json!({"setup": id, "part_bodies": [jaw]})).unwrap_err().to_string();
    assert!(err.contains("is a fixture's body"), "{err}");
}

/// A design that links the test vise from `file` and holds it in a setup by the library model of
/// fingerprint `sha256`. Returns the session and the vise's component.
fn vise_linked_from(file: &std::path::Path, sha256: &str) -> (Session, u64) {
    use crate::cmd::manufacture_fixture_solids::tests::{plain, vise};
    use solidcraft_doc::manufacture::model::FixtureUse;
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 40, "width": 30, "height": 20, "corner": [-20, 0, 300], "body_name": "Part"}));
    let comp = insert_linked(&mut s, file);
    run(&mut s, "cam.setup.create", json!({"name": "OP50", "part_bodies": ["Part"]}));
    let setup = &mut std::sync::Arc::make_mut(&mut s.doc_mut().manufacture).setups[0];
    setup.workholding = vec![FixtureUse { id: String::new(), def: vise(sha256), config: plain(), at: None, offset: None }];
    setup.fixture_links = vec![FixtureLink { use_id: "vise".into(), component: comp, ..FixtureLink::default() }];
    (s, comp)
}

#[test]
fn a_linked_fixture_finds_its_model_in_the_library_by_its_fingerprint() {
    let library = folder();
    let hash = write_vise(library.path());
    // The design was made on another PC: its link names a copy somewhere else.
    let elsewhere = folder();
    let old = elsewhere.path().join("old.step");
    std::fs::copy(library.path().join("vise.step"), &old).unwrap();
    let (mut s, comp) = vise_linked_from(&old, &hash);
    let path = |s: &Session| s.doc.links[&comp].path.clone();
    let lib = library.path().to_string_lossy().into_owned();
    // No library folder known: nothing moves.
    assert!(super::find_library_links(s.doc_mut(), None).is_empty());
    assert_eq!(path(&s), old.to_string_lossy());
    // The library's own path, while its file is the one the setup took.
    assert!(super::find_library_links(s.doc_mut(), Some(&lib)).is_empty());
    assert_eq!(path(&s), library.path().join("vise.step").to_string_lossy());
    // Moved and renamed in the library: found by fingerprint, by a search that never holds the
    // open up; until it ends the fixture is named as being looked for.
    let moved = library.path().join("models").join("vises");
    std::fs::create_dir_all(&moved).unwrap();
    std::fs::rename(library.path().join("vise.step"), moved.join("vise 2.step")).unwrap();
    let lost = super::find_library_links(s.doc_mut(), Some(&lib));
    assert!(lost.len() == 1 && lost[0].contains("looking for it"), "{lost:?}");
    super::wait_for_searches();
    assert!(super::find_library_links(s.doc_mut(), Some(&lib)).is_empty());
    assert_eq!(path(&s), moved.join("vise 2.step").to_string_lossy());
    // Another file put in its old place: the library's own path wins, in Design as in CAM (the
    // checks then name the model changed).
    std::fs::write(library.path().join("vise.step"), b"ISO-10303-21; another vise").unwrap();
    assert!(super::find_library_links(s.doc_mut(), Some(&lib)).is_empty());
    assert_eq!(path(&s), library.path().join("vise.step").to_string_lossy());
    std::fs::remove_file(library.path().join("vise.step")).unwrap();
    // Gone from the library: the link is left as it was and the fixture is named.
    std::fs::remove_file(moved.join("vise 2.step")).unwrap();
    super::find_library_links(s.doc_mut(), Some(&lib));
    super::wait_for_searches();
    let lost = super::find_library_links(s.doc_mut(), Some(&lib));
    assert_eq!(lost.len(), 1, "{lost:?}");
    assert!(lost[0].contains("\"vise\"") && lost[0].contains("not in the fixture library"), "{lost:?}");
    assert_eq!(path(&s), library.path().join("vise.step").to_string_lossy());
    // A model path out of the library is never followed there.
    let (mut out, comp) = vise_linked_from(&old, &hash);
    std::sync::Arc::make_mut(&mut out.doc_mut().manufacture).setups[0].workholding[0].def.model.path = "../old.step".into();
    let lib = elsewhere.path().join("lib").to_string_lossy().into_owned();
    super::find_library_links(out.doc_mut(), Some(&lib));
    super::wait_for_searches();
    let lost = super::find_library_links(out.doc_mut(), Some(&lib));
    assert_eq!(lost.len(), 1, "{lost:?}");
    assert_eq!(out.doc.links[&comp].path, old.to_string_lossy());
}

#[test]
fn a_design_opened_finds_its_fixtures_in_this_pcs_library_and_names_a_missing_one() {
    use crate::cmd::manufacture_fixture_solids::fixture_solids;
    let library = folder();
    let hash = write_vise(library.path());
    let elsewhere = folder();
    let old = elsewhere.path().join("old.step");
    std::fs::copy(library.path().join("vise.step"), &old).unwrap();
    let (mut s, comp) = vise_linked_from(&old, &hash);
    let design = elsewhere.path().join("job.sc");
    run(&mut s, "file.save_as", json!({"path": design.to_string_lossy()}));
    let mut opened = Session { cam_fixture_folder: Some(library.path().to_string_lossy().into_owned()), ..Session::default() };
    run(&mut opened, "doc.open", json!({"path": design.to_string_lossy()}));
    assert_eq!(opened.doc.links[&comp].path, library.path().join("vise.step").to_string_lossy());
    assert_eq!(opened.doc.manufacture.setups[0].fixture_links.len(), 1);
    // Pointing its links at this PC's library is no change to save (Verify Vera, #594).
    assert!(!opened.is_dirty());
    // Renamed in the library: Design finds it and so does CAM, with no fixture left not checked
    // (Verify Vera, #594), in the checks and in Generate's keep-out alike.
    let renamed = library.path().join("vises").join("vise renamed.step");
    std::fs::create_dir_all(renamed.parent().unwrap()).unwrap();
    std::fs::rename(library.path().join("vise.step"), &renamed).unwrap();
    let setup = &opened.doc.manufacture.setups[0];
    // The first check starts the search and never waits for it: the vise is missing till it ends.
    let solids = fixture_solids(setup, Some(library.path()), None, &|| false).unwrap();
    assert_eq!(solids.unchecked.len(), 1);
    super::wait_for_searches();
    let solids = fixture_solids(setup, Some(library.path()), None, &|| false).unwrap();
    assert!(solids.unchecked.is_empty(), "{:?}", solids.unchecked.iter().map(|u| &u.reason).collect::<Vec<_>>());
    assert!(!solids.solids.is_empty());
    let keepout = crate::cmd::manufacture_fixture_keepout::fixture_keepout(
        setup,
        &[],
        Some(library.path()),
        None,
        &crate::cmd::manufacture_fixture_keepout::SAME_FRAME,
        &|| false,
    );
    assert!(keepout.unchecked.is_empty(), "{:?}", keepout.unchecked);
    let mut again = Session { cam_fixture_folder: Some(library.path().to_string_lossy().into_owned()), ..Session::default() };
    run(&mut again, "doc.open", json!({"path": design.to_string_lossy()}));
    assert_eq!(again.doc.links[&comp].path, renamed.to_string_lossy());
    assert!(!again.is_dirty());
    std::fs::rename(&renamed, library.path().join("vise.step")).unwrap();
    // Its model gone from the library: CAM names that fixture as not checked, never drops it.
    std::fs::remove_file(library.path().join("vise.step")).unwrap();
    let solids = fixture_solids(&opened.doc.manufacture.setups[0], Some(library.path()), None, &|| false).unwrap();
    assert!(solids.solids.is_empty());
    assert_eq!(solids.unchecked.len(), 1);
    assert_eq!(solids.unchecked[0].fixture, "vise");
}

/// A design with a part box and a setup holding a stock box in the test vise of `library`.
fn held_in_vise(library: &std::path::Path, hash: &str, width: f64) -> Session {
    use crate::cmd::manufacture_fixture_solids::tests::{plain, vise};
    use solidcraft_doc::manufacture::model::{FixtureUse, Stock};
    let mut s = Session { cam_fixture_folder: Some(library.to_string_lossy().into_owned()), ..Session::default() };
    run(&mut s, "solid.box", json!({"length": 40, "width": 30, "height": 20, "corner": [-20, 0, 300], "body_name": "Part"}));
    run(&mut s, "cam.setup.create", json!({"name": "OP50", "part_bodies": ["Part"]}));
    let setup = &mut std::sync::Arc::make_mut(&mut s.doc_mut().manufacture).setups[0];
    setup.stock = Stock::Box { min: [0.0, 0.0, -30.0], max: [60.0, width, 0.0], tenon: None };
    setup.workholding = vec![FixtureUse { id: String::new(), def: vise(hash), config: plain(), at: None, offset: None }];
    s
}

/// Each placed body of the setup's fixtures: its placement's transform in the design is where the
/// setup puts it, it is shown there and nowhere else, and the shown body stands where the
/// setup's own (toolpath and check) solid stands.
fn assert_design_follows_setup(s: &Session, library: &std::path::Path) {
    use crate::cmd::manufacture_fixture_solids::{fixture_solids, frame_matrix};
    use crate::cmd::manufacture_fixture_view::wcs_to_design;
    let setup = &s.doc.manufacture.setups[0];
    let placed = solidcraft_cam_fixture::place(&setup.workholding, &setup.stock, None).unwrap();
    let solids = fixture_solids(setup, Some(library), None, &|| false).unwrap();
    let to_design = wcs_to_design(&setup.wcs);
    let frames = s.placed_document().body_frames_with_source(&s.model.state());
    let world = s.world_state().unwrap();
    let hidden = &s.doc.visibility.hidden_bodies;
    let links: Vec<u64> = setup.fixture_links.iter().flat_map(|l| l.occurrences.iter().copied()).collect();
    for b in &placed.bodies {
        let expected = solidcraft_doc::mat_mul(&to_design, &frame_matrix(&b.frame));
        let shown: Vec<_> = frames
            .iter()
            .filter(|(world, source, _, path, _)| *source == b.body && path.first().is_some_and(|o| links.contains(o)) && !hidden.contains(world))
            .collect();
        assert_eq!(shown.len(), 1, "{} shown once: {shown:?} hidden {hidden:?}", b.body);
        let (name, _, _, path, _) = shown[0];
        let occ = s.doc.occurrences.iter().find(|o| Some(&o.id) == path.first()).unwrap();
        for (x, y) in occ.transform.iter().flatten().zip(expected.iter().flatten()) {
            assert!((x - y).abs() < 1e-6, "{}: {:?} vs {:?}", b.body, occ.transform, expected);
        }
        // Where the toolpaths' solid is (the default WCS is the design's).
        let solid = solids.solids.iter().find(|x| x.body == b.body).unwrap().solid.exact_bounds().unwrap();
        let drawn = world.body(name).unwrap().body.exact_bounds().unwrap();
        for (p, q) in [(solid.min, drawn.min), (solid.max, drawn.max)] {
            assert!((p.x - q.x).abs() < 1e-6 && (p.y - q.y).abs() < 1e-6 && (p.z - q.z).abs() < 1e-6, "{}: {solid:?} vs {drawn:?}", b.body);
        }
    }
}

#[test]
fn a_setups_fixture_is_shown_in_the_design_where_the_setup_puts_it_and_follows_it() {
    let library = folder();
    let hash = write_vise(library.path());
    let mut s = held_in_vise(library.path(), &hash, 40.0);
    let id = s.doc.manufacture.setups[0].id.clone();
    let links_before = s.doc.links.len();
    let out = run(&mut s, "cam.setup.fixtures_in_design", json!({"setup": id}));
    assert_eq!(out["unshown"], json!([]), "{out}");
    let link = s.doc.manufacture.setups[0].fixture_links[0].clone();
    assert_eq!(s.doc.manufacture.setups[0].fixture_links.len(), 1);
    // The base with its fixed jaw, and the moving jaw: two placements of one linked model.
    assert_eq!(link.occurrences.len(), 2, "{out}");
    assert_eq!(s.doc.links.len(), links_before + 1);
    assert_eq!(s.doc.links[&link.component].path, library.path().join("vise.step").to_string_lossy());
    assert_design_follows_setup(&s, library.path());
    // The fixture is never the part.
    let mut names: Vec<String> = super::fixture_body_names(&s).into_iter().collect();
    names.sort();
    assert!(!names.iter().any(|n| n == "Part"), "{names:?}");

    // A wider stock opens the jaws: the moving jaw follows, nothing else is made.
    std::sync::Arc::make_mut(&mut s.doc_mut().manufacture).setups[0].stock =
        solidcraft_doc::manufacture::model::Stock::Box { min: [0.0, 0.0, -30.0], max: [60.0, 70.0, 0.0], tenon: None };
    let before_move: Vec<_> = s.doc.occurrences.iter().map(|o| (o.id, o.transform)).collect();
    run(&mut s, "cam.setup.fixtures_in_design", json!({"setup": id}));
    assert_eq!(s.doc.manufacture.setups[0].fixture_links, vec![link.clone()]);
    assert_eq!(s.doc.links.len(), links_before + 1);
    assert_design_follows_setup(&s, library.path());
    // One undo step puts the jaw back.
    run(&mut s, "edit.undo", json!({}));
    let after_undo: Vec<_> = s.doc.occurrences.iter().map(|o| (o.id, o.transform)).collect();
    assert_eq!(after_undo, before_move);

    // A second setup holding the same vise places the same model again: no second link.
    let second = run(&mut s, "cam.setup.create", json!({"name": "OP60", "part_bodies": ["Part"]}))["setup"].as_str().unwrap().to_string();
    let first = s.doc.manufacture.setups[0].clone();
    if let Some(x) = std::sync::Arc::make_mut(&mut s.doc_mut().manufacture).setup_mut(&second) {
        x.stock = first.stock.clone();
        x.workholding = first.workholding.clone();
    }
    run(&mut s, "cam.setup.fixtures_in_design", json!({"setup": second}));
    let other = s.doc.manufacture.setup(&second).unwrap().fixture_links.clone();
    assert_eq!(other.len(), 1);
    assert_eq!(other[0].component, link.component);
    assert!(other[0].occurrences.iter().all(|o| !link.occurrences.contains(o)));
    assert_eq!(s.doc.links.len(), links_before + 1);

    // The vise taken off the first setup: its placements go, the model stays for the second.
    std::sync::Arc::make_mut(&mut s.doc_mut().manufacture).setups[0].workholding.clear();
    run(&mut s, "cam.setup.fixtures_in_design", json!({"setup": id}));
    assert!(s.doc.manufacture.setups[0].fixture_links.is_empty());
    assert!(link.occurrences.iter().all(|o| !s.doc.occurrences.iter().any(|x| x.id == *o)));
    assert!(s.doc.links.contains_key(&link.component));
    // Off the second too: the model goes.
    std::sync::Arc::make_mut(&mut s.doc_mut().manufacture).setup_mut(&second).unwrap().workholding.clear();
    run(&mut s, "cam.setup.fixtures_in_design", json!({"setup": second}));
    assert!(!s.doc.links.contains_key(&link.component));
    assert_eq!(s.doc.links.len(), links_before);
}

#[test]
fn a_fixture_whose_model_is_not_in_the_library_is_named_never_dropped_silently() {
    let library = folder();
    let hash = write_vise(library.path());
    let mut s = held_in_vise(library.path(), &hash, 40.0);
    std::fs::remove_file(library.path().join("vise.step")).unwrap();
    let id = s.doc.manufacture.setups[0].id.clone();
    // The library is searched for it beside the command, which never waits for that.
    let out = run(&mut s, "cam.setup.fixtures_in_design", json!({"setup": id}));
    assert_eq!(out["unshown"][0]["fixture"], "vise", "{out}");
    assert!(out["unshown"][0]["reason"].as_str().unwrap().contains("looking for it"), "{out}");
    super::wait_for_searches();
    let out = run(&mut s, "cam.setup.fixtures_in_design", json!({"setup": id}));
    assert_eq!(out["unshown"][0]["fixture"], "vise", "{out}");
    assert!(out["unshown"][0]["reason"].as_str().unwrap().contains("not in the fixture library"), "{out}");
    assert!(s.doc.manufacture.setups[0].fixture_links.is_empty());
    // No library folder at all: refused, with the reason.
    let mut bare = held_in_vise(library.path(), &hash, 40.0);
    bare.cam_fixture_folder = None;
    let id = bare.doc.manufacture.setups[0].id.clone();
    let refused = bare.execute("cam.setup.fixtures_in_design", &json!({"setup": id})).unwrap_err().to_string();
    assert!(refused.contains("folder"), "{refused}");
}

#[test]
fn a_model_sought_in_the_library_is_sought_once_a_session_until_the_library_is_saved() {
    use crate::cmd::manufacture_fixture_solids::tests::vise;
    let library = folder();
    let hash = write_vise(library.path());
    let model = vise(&hash).model;
    let bytes = std::fs::read(library.path().join("vise.step")).unwrap();
    std::fs::remove_file(library.path().join("vise.step")).unwrap();
    assert_eq!(super::library_model_file(library.path(), &model), None);
    assert!(super::seeking(library.path(), &model));
    super::wait_for_searches();
    assert_eq!(super::library_model_file(library.path(), &model), None);
    // Put back under another name: the "nowhere" answer stands for the session, so a missing
    // model never searches the library on every open...
    let back = library.path().join("vise again.step");
    std::fs::write(&back, &bytes).unwrap();
    assert_eq!(super::library_model_file(library.path(), &model), None);
    assert!(!super::seeking(library.path(), &model));
    // ...until the library is saved (named with or without a separator at its end).
    super::forget_library_finds(&std::path::PathBuf::from(format!("{}{}", library.path().display(), std::path::MAIN_SEPARATOR)));
    assert_eq!(super::library_model_file(library.path(), &model), None);
    super::wait_for_searches();
    assert_eq!(super::library_model_file(library.path(), &model), Some(back.clone()));
    // A found file is taken again while it keeps its size and time.
    assert_eq!(super::library_model_file(library.path(), &model), Some(back));
}

#[test]
fn one_fixture_that_cannot_be_shown_never_stops_the_others() {
    use crate::cmd::manufacture_fixture_solids::tests::{plain, vise};
    use solidcraft_doc::manufacture::model::{FixtureUse, Frame};
    let library = folder();
    let hash = write_vise(library.path());
    // A second vise stands on the table; its model file is damaged.
    std::fs::write(library.path().join("damaged.step"), b"ISO-10303-21; this is not a model").unwrap();
    let mut s = held_in_vise(library.path(), &hash, 40.0);
    let mut bad = vise(&hash);
    bad.model.path = "damaged.step".into();
    let at = Frame { origin: [240.0, 0.0, -100.0], x_axis: [1.0, 0.0, 0.0], z_axis: [0.0, 0.0, 1.0] };
    std::sync::Arc::make_mut(&mut s.doc_mut().manufacture).setups[0].workholding.push(FixtureUse {
        id: "vise-2".into(),
        def: bad,
        config: plain(),
        at: Some(at),
        offset: None,
    });
    let id = s.doc.manufacture.setups[0].id.clone();
    let links_before = s.doc.links.len();
    let out = run(&mut s, "cam.setup.fixtures_in_design", json!({"setup": id}));
    // The good vise is shown where the setup holds it...
    let links = &s.doc.manufacture.setups[0].fixture_links;
    assert_eq!(links.len(), 1, "{out}");
    assert_eq!(links[0].use_id, "vise");
    assert_eq!(links[0].occurrences.len(), 2);
    // ...and the damaged one is named, with nothing of it left in the design.
    assert_eq!(out["unshown"].as_array().map(Vec::len), Some(1), "{out}");
    assert_eq!(out["unshown"][0]["fixture"], "vise-2", "{out}");
    assert!(out["unshown"][0]["reason"].as_str().unwrap().contains("could not be read"), "{out}");
    assert_eq!(s.doc.links.len(), links_before + 1);
    let shown: std::collections::BTreeSet<u64> = s.doc.occurrences.iter().map(|o| o.component).collect();
    assert!(shown.contains(&links[0].component));
}
