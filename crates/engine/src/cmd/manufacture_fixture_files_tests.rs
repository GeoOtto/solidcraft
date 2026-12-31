//! The fixture files read once, shared, and never by what only draws.

use serde_json::json;
use solidcraft_doc::manufacture::model::{FixtureDef, FixtureUse};

use super::*;
use crate::cmd::manufacture_fixture_solids::tests::{plain, soft, vise, vise_with_soft_jaws};
use crate::cmd::manufacture_toolpath::{
    Has, KEYS_WORKED_OUT, current_toolpath, held_for_view, out_of_date_toolpaths, shown_toolpaths, statuses, statuses_to_post,
};

/// A design with a setup holding a vise from a folder whose model file holds "one".
fn held_in_a_vise(name: &str) -> (Session, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("solidcraft-fixture-files-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("vise.step"), b"one").unwrap();
    let mut s = Session::default();
    s.execute("solid.box", &json!({"length": 40, "width": 30, "height": 20, "body_name": "Part"})).unwrap();
    s.execute("cam.setup.create", &json!({})).unwrap();
    let held = FixtureUse { id: String::new(), def: vise("0"), config: plain(), at: None, offset: None, idle: false, group: None, joined: None, joint: None, piece: None, jaws: None };
    Arc::make_mut(&mut s.doc_mut().manufacture).setups[0].workholding = vec![held];
    s.cam_fixture_folder = Some(dir.to_string_lossy().into_owned());
    (s, dir)
}

/// A change to the design that leaves its toolpaths be.
fn edit(s: &mut Session, name: &str) {
    s.execute("solid.box", &json!({"length": 5, "width": 5, "height": 5, "body_name": name})).unwrap();
}

/// A tool, and `count` face toolpaths in the design's setup, not made yet.
fn faces(s: &mut Session, count: usize) -> Vec<String> {
    let tool = json!({
        "id": "T1", "number": 1, "length_offset": 1, "diameter_offset": 1, "kind": "flat_end_mill", "description": "10 mm",
        "vendor": null, "product_id": null, "diameter": 10.0, "corner_radius": 0.0, "tip_angle": null, "flute_length": 22.0,
        "shoulder_length": 25.0, "body_length": 40.0, "overall_length": 75.0, "shaft_diameter": 10.0, "flutes": 3,
        "thread_pitch": null, "material": "carbide", "coolant": "flood", "holder": null, "presets": []
    });
    s.execute("cam.tools.add", &json!({"tools": [tool]})).unwrap();
    let setup = s.doc.manufacture.setups[0].id.clone();
    let passes = json!({"top": 21.0, "bottom": 20.0, "stepdown": 1.0, "stepover": 7.0, "radial_stock_to_leave": 0.0,
        "axial_stock_to_leave": 0.0, "clearance_height": 35.0, "retract_height": 25.0, "ramp_angle": null, "lead_radius": 0.0});
    let face = json!({"setup": setup, "tool": "T1", "spindle_rpm": 8000.0, "cutting_feed": 1000.0, "plunge_feed": 300.0,
        "kind": {"kind": "three_axis", "strategy": "face", "passes": passes}});
    (0..count).map(|_| s.execute("cam.operation.create", &face).unwrap()["operation"].as_str().unwrap().to_string()).collect()
}

/// How often the files in `dir` were read, on any thread.
fn reads(dir: &Path) -> usize {
    READS.lock().unwrap().iter().filter(|f| *f == dir).count()
}

/// A read of the design's files as it is now, on another thread.
fn read_beside(s: &Session) -> FixtureReadDone {
    let read = begin_read(s).expect("due");
    std::thread::spawn(|| read.run()).join().unwrap()
}

#[test]
fn the_files_are_read_once_for_a_revision_and_again_for_the_next() {
    let (mut s, dir) = held_in_a_vise("once");
    let first = stamps_now(&s).unwrap();
    assert!(Arc::ptr_eq(&first, &stamps_now(&s).unwrap()));
    assert_eq!(reads(&dir), 1);
    // A change to the design reads them again; the same content keeps its stamps.
    edit(&mut s, "Other");
    assert!(Arc::ptr_eq(&first, &stamps_now(&s).unwrap()));
    assert_eq!(reads(&dir), 2);
    // Swapped at the same revision: a generate starting sees it.
    std::fs::write(dir.join("vise.step"), b"two").unwrap();
    assert_eq!(first, stamps_now(&s).unwrap());
    read_again(&s);
    assert_ne!(first, stamps_now(&s).unwrap());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn what_only_draws_never_reads_them_while_a_window_reads_them_beside() {
    let (mut s, dir) = held_in_a_vise("beside");
    s.cam_fixture_files_beside = true;
    assert!(!stamps_held(&s).1, "none held yet");
    assert_eq!(reads(&dir), 0, "and none read for it");
    take_read(&s, read_beside(&s));
    let (first, read) = stamps_held(&s);
    assert!(read && begin_read(&s).is_none());
    assert_eq!(first, stamps_now(&s), "what the window's thread uses is what was read beside it");
    // The model is swapped and the design changed: the old stamps are drawn from, and said not to
    // be read for this revision, until the read beside is in.
    std::fs::write(dir.join("vise.step"), b"two").unwrap();
    edit(&mut s, "Other");
    assert_eq!(stamps_held(&s), (first.clone(), false));
    let changed = fixture_files_changed();
    take_read(&s, read_beside(&s));
    assert!(stamps_held(&s).1 && stamps_held(&s).0 != first && fixture_files_changed() != changed);
    // A late answer, for a revision gone by or another folder, is dropped.
    edit(&mut s, "Third");
    let late = read_beside(&s);
    edit(&mut s, "Fourth");
    take_read(&s, late);
    assert!(!stamps_held(&s).1);
    let late = read_beside(&s);
    s.cam_fixture_folder = Some("elsewhere".into());
    take_read(&s, late);
    assert!(!stamps_held(&s).1);
    assert_eq!(reads(&dir), 4, "only the ones beside");
    // A copy of the session works off the window's thread: it reads them itself.
    assert!(!s.scratch().cam_fixture_files_beside);
    let _ = std::fs::remove_dir_all(dir);
}

/// A Bore form's count of passes looks at the drills before it from the window's thread: it never
/// waits for the drive the vise files are on (Gus, 2026-12-24).
#[test]
fn a_form_looking_at_an_earlier_toolpath_never_reads_the_files() {
    let (mut s, dir) = held_in_a_vise("form");
    let op = faces(&mut s, 1).remove(0);
    s.execute("cam.operation.generate", &json!({"operation": op})).unwrap();
    s.cam_fixture_files_beside = true;
    std::fs::write(dir.join("vise.step"), b"two").unwrap();
    edit(&mut s, "Other");
    let (st, before) = (s.world_state().unwrap(), reads(&dir));
    assert!(held_for_view(&s, &st, &op).is_some(), "by the files held until they are read again");
    assert_eq!(reads(&dir), before);
    take_read(&s, read_beside(&s));
    assert!(held_for_view(&s, &st, &op).is_none(), "made round the vise as it was");
    let _ = std::fs::remove_dir_all(dir);
}

/// The saved programs' rows are asked for in every frame.
#[test]
fn the_rows_of_the_nc_programs_never_read_the_files() {
    let (mut s, dir) = held_in_a_vise("rows");
    let op = faces(&mut s, 1).remove(0);
    s.execute("cam.operation.generate", &json!({"operation": op})).unwrap();
    let setup = s.doc.manufacture.setups[0].id.clone();
    s.execute("cam.program.posted", &json!({"setup": setup, "posted": {"at": "", "name": "A", "number": 1, "made_from": "0.0"}})).unwrap();
    s.cam_fixture_files_beside = true;
    std::fs::write(dir.join("vise.step"), b"two").unwrap();
    edit(&mut s, "Other");
    let before = reads(&dir);
    let rows = crate::cmd::manufacture_nc_program::program_rows(&s);
    assert!(rows.len() == 1 && Arc::ptr_eq(&rows, &crate::cmd::manufacture_nc_program::program_rows(&s)));
    assert_eq!(reads(&dir), before);
    let _ = std::fs::remove_dir_all(dir);
}

/// Post and Generate go by the files read for the design as it is, whatever is drawn meanwhile.
#[test]
fn a_toolpath_drawn_from_the_files_held_before_is_not_handed_out() {
    let (mut s, dir) = held_in_a_vise("post");
    let op = faces(&mut s, 1).remove(0);
    s.execute("cam.operation.generate", &json!({"operation": op})).unwrap();
    s.cam_fixture_files_beside = true;
    assert_eq!(shown_toolpaths(&s).len(), 1);
    std::fs::write(dir.join("vise.step"), b"two").unwrap();
    edit(&mut s, "Other");
    assert_eq!(shown_toolpaths(&s).len(), 1, "drawn from the files held until they are read again");
    assert!(current_toolpath(&s, &op).is_none(), "never handed out from them");
    // Handing out read them, so the view follows too.
    assert!(shown_toolpaths(&s).is_empty());
    assert_eq!(out_of_date_toolpaths(&s).len(), 1);
    // Swapped with no change to the design: what goes out is made round the vise as it is now.
    s.execute("cam.operation.generate", &json!({"operation": op})).unwrap();
    let before = current_toolpath(&s, &op).unwrap();
    std::fs::write(dir.join("vise.step"), b"three").unwrap();
    let setup = s.doc.manufacture.setups[0].clone();
    let (_, left_out) = crate::cmd::manufacture_output::made_toolpaths(&mut s, &setup).unwrap();
    assert!(left_out.is_empty(), "{left_out:?}");
    assert!(!Arc::ptr_eq(&current_toolpath(&s, &op).unwrap(), &before), "Post and Simulate read the files at each press");
    let _ = std::fs::remove_dir_all(dir);
}

/// A vise's file written again in the same second at the same size, with nothing changed in the
/// design: the reading for posting knows, while the view may still draw the old toolpath.
#[test]
fn the_reading_for_posting_knows_a_file_swapped_for_one_of_the_same_size() {
    let (mut s, dir) = held_in_a_vise("same-size");
    let op = faces(&mut s, 1).remove(0);
    s.execute("cam.operation.generate", &json!({"operation": op})).unwrap();
    s.cam_fixture_files_beside = true;
    let made = |to_post: bool| {
        if to_post { statuses_to_post(&s).statuses().of(&op).and_then(Has::made) } else { statuses(&s).of(&op).and_then(Has::made) }
    };
    assert!(made(false).is_some() && made(false) == made(true));
    std::fs::write(dir.join("vise.step"), b"two").unwrap();
    assert!(made(false).is_some(), "drawn from the files held");
    // As every Post, Generate and Simulate does when it starts.
    read_again(&s);
    assert_eq!(made(true), None, "made round the vise as it was");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_job_of_twenty_toolpaths_reads_the_files_once() {
    let (mut s, dir) = held_in_a_vise("twenty");
    faces(&mut s, 20);
    let setup = s.doc.manufacture.setups[0].id.clone();
    let before = reads(&dir);
    s.execute("cam.operation.generate", &json!({"setup": setup})).unwrap();
    assert_eq!(reads(&dir) - before, 1);
    for _ in 0..10 {
        assert_eq!(shown_toolpaths(&s).len(), 20);
        assert!(out_of_date_toolpaths(&s).is_empty());
    }
    assert_eq!(reads(&dir) - before, 1, "nor does drawing them");
    edit(&mut s, "Other");
    let _ = (shown_toolpaths(&s), shown_toolpaths(&s));
    assert_eq!(reads(&dir) - before, 2, "once for the next revision");
    let _ = std::fs::remove_dir_all(dir);
}

/// A soft jaw set's own file is read with the vise's: swapped, the view and Post both follow.
#[test]
fn a_jaw_sets_own_file_swapped_puts_the_toolpath_out_of_date() {
    let (mut s, dir) = held_in_a_vise("jaws");
    std::fs::write(dir.join("jaws.step"), b"jaws").unwrap();
    {
        let held = &mut Arc::make_mut(&mut s.doc_mut().manufacture).setups[0].workholding[0];
        held.def = vise_with_soft_jaws("0", "0", 50.0, &[]);
        held.config = soft();
    }
    let op = faces(&mut s, 1).remove(0);
    s.execute("cam.operation.generate", &json!({"operation": op})).unwrap();
    s.cam_fixture_files_beside = true;
    assert_eq!(shown_toolpaths(&s).len(), 1);
    std::fs::write(dir.join("jaws.step"), b"other jaws").unwrap();
    edit(&mut s, "Other");
    take_read(&s, read_beside(&s));
    assert!(shown_toolpaths(&s).is_empty());
    assert_eq!(out_of_date_toolpaths(&s).len(), 1);
    assert!(current_toolpath(&s, &op).is_none());
    let _ = std::fs::remove_dir_all(dir);
}

/// The shop's folder out of reach: the toolpaths are out of date and nothing is to be made by
/// itself; back with what it held, they are current again without being made.
#[test]
fn a_folder_out_of_reach_holds_live_updates_until_it_is_back() {
    let (mut s, dir) = held_in_a_vise("away");
    let op = faces(&mut s, 1).remove(0);
    s.execute("cam.operation.generate", &json!({"operation": op})).unwrap();
    let made = current_toolpath(&s, &op).unwrap();
    s.cam_fixture_files_beside = true;
    assert!(fixture_files_ready(&s) && !fixture_folder_away(&s));
    let gone = dir.with_extension("gone");
    std::fs::rename(&dir, &gone).unwrap();
    edit(&mut s, "Other");
    assert!(!fixture_files_ready(&s), "not before the files are read for the change");
    take_read(&s, read_beside(&s));
    assert!(fixture_folder_away(&s) && !fixture_files_ready(&s));
    assert_eq!(fixture_file_gone(&s), None, "the whole folder is");
    assert!(shown_toolpaths(&s).is_empty() && out_of_date_toolpaths(&s).len() == 1);
    std::fs::rename(&gone, &dir).unwrap();
    assert!(begin_read(&s).is_none(), "read for this revision already");
    take_read(&s, begin_read_again(&s).unwrap().run());
    assert!(fixture_files_ready(&s) && !fixture_folder_away(&s));
    assert!(Arc::ptr_eq(&current_toolpath(&s, &op).unwrap(), &made), "current again, not made again");
    // One file renamed in a folder within reach is named.
    std::fs::write(dir.join(solidcraft_cam_fixture::LIBRARY_FILE), b"{}").unwrap();
    std::fs::remove_file(dir.join("vise.step")).unwrap();
    take_read(&s, begin_read_again(&s).unwrap().run());
    assert!(fixture_folder_away(&s));
    assert_eq!(fixture_file_gone(&s).as_deref(), Some("vise.step"));
    let _ = std::fs::remove_dir_all(dir);
}

/// A vise the library has newer numbers for, or no longer has: the toolpath keeps off it as it is
/// drawn, in red, and a move into it is a hit (Verify Vera, 2026-12-24).
#[test]
fn a_vise_the_library_changed_is_kept_off_as_drawn_until_its_copy_is_updated() {
    use crate::cmd::manufacture_fixture_keepout::{SAME_FRAME, fixture_keepout};
    use solidcraft_doc::manufacture::model::{FindingKind, FixtureLibrary, LIBRARY_GONE, LIBRARY_NEWER, Move, MoveKind};
    let (mut s, dir) = held_in_a_vise("newer");
    let hash = crate::cmd::manufacture_fixture_solids::tests::write_vise(&dir);
    let changes = std::cell::Cell::new(0);
    let library = |s: &mut Session, def: Option<&FixtureDef>| {
        changes.set(changes.get() + 1);
        let kept = FixtureLibrary { name: "Shop".into(), fixtures: def.into_iter().cloned().collect(), default_fixture: None };
        std::fs::write(dir.join(solidcraft_cam_fixture::LIBRARY_FILE), solidcraft_cam_fixture::write(&kept).unwrap()).unwrap();
        edit(s, &format!("Change {}", changes.get()));
    };
    let hold = |s: &mut Session, def: &FixtureDef| Arc::make_mut(&mut s.doc_mut().manufacture).setups[0].workholding[0].def = def.clone();
    let as_added = vise(&hash);
    let mut newer = as_added.clone();
    if let Some(seat) = newer.seat.as_mut() {
        seat.jaw_height -= 10.0;
    }
    hold(&mut s, &as_added);
    library(&mut s, Some(&as_added));
    let op = faces(&mut s, 1).remove(0);
    let made = |s: &mut Session| {
        s.execute("cam.operation.generate", &json!({"operation": op})).unwrap();
        current_toolpath(s, &op).unwrap()
    };
    let unsure = |t: &solidcraft_doc::manufacture::model::Toolpath| -> Vec<String> {
        t.findings.iter().filter_map(|f| if let FindingKind::FixtureUnchecked { reason, .. } = &f.kind { Some(reason.clone()) } else { None }).collect()
    };
    let t = made(&mut s);
    assert!(unsure(&t).is_empty(), "{:?}", t.findings);
    assert!(super::newer_in_library(&s, &op).is_empty());
    for (now, says) in [(Some(&newer), LIBRARY_NEWER), (None, LIBRARY_GONE)] {
        library(&mut s, now);
        assert!(current_toolpath(&s, &op).is_none(), "out of date once the library changed");
        let why = if now.is_some() { vec![as_added.name.clone()] } else { vec![] };
        assert_eq!(super::newer_in_library(&s, &op), why);
        let t = made(&mut s);
        assert!(matches!(&unsure(&t)[..], [why] if why.starts_with(says)), "{:?}", t.findings);
        let setup = s.doc.manufacture.setups[0].clone();
        // Kept off is what the picture draws.
        let stock_box = crate::cmd::manufacture_toolpath::fixture_stock_box(&s, &setup);
        let kept = fixture_keepout(&setup, &[], Some(dir.as_path()), stock_box, &SAME_FRAME, &|| false);
        let drawn = crate::cmd::manufacture_fixture_view::shown_fixtures(&setup, Some(&dir), stock_box, &|| false).unwrap();
        assert!(drawn.unchecked.is_empty() && kept.unchecked.is_empty(), "{:?} {:?}", drawn.unchecked, kept.unchecked);
        assert_eq!(drawn.meshes.len(), 3);
        let points = || drawn.meshes.iter().flat_map(|(_, m)| m.positions.iter());
        let to_wcs = crate::cmd::manufacture_fixture_solids::design_to_wcs(&setup.wcs);
        let seen = |k: usize| points().map(move |p| to_wcs[0][k] * p.x + to_wcs[1][k] * p.y + to_wcs[2][k] * p.z + to_wcs[3][k]);
        for k in 0..3 {
            let low = kept.boxes.iter().map(|b| b.min[k]).fold(f64::INFINITY, f64::min);
            let high = kept.boxes.iter().map(|b| b.max[k]).fold(f64::NEG_INFINITY, f64::max);
            assert!((seen(k).fold(f64::INFINITY, f64::min) - low).abs() < 1e-3 && (seen(k).fold(f64::NEG_INFINITY, f64::max) - high).abs() < 1e-3, "axis {k}");
        }
        // A move into it is a hit, and the check says it isn't sure of the numbers.
        let jaw = kept.boxes.iter().max_by(|a, b| a.max[2].total_cmp(&b.max[2])).unwrap();
        let mid = [0.5 * (jaw.min[0] + jaw.max[0]), 0.5 * (jaw.min[1] + jaw.max[1]), jaw.max[2]];
        let mut into = (*t).clone();
        let Some(last) = into.moves.last().cloned() else { panic!("no moves") };
        into.moves.push(Move { kind: MoveKind::Rapid, to: [mid[0], mid[1], mid[2] + 50.0], ..last.clone() });
        into.moves.push(Move { kind: MoveKind::Rapid, to: [mid[0], mid[1], mid[2] - 5.0], ..last });
        let (o, tool) = (setup.operations.iter().find(|o| o.id == op).unwrap(), &s.doc.manufacture.tools[0]);
        let (hits, _, unread) =
            crate::cmd::manufacture_toolpath::library_fixture_hits(&s, &setup, o, None, tool, &into, &|_| true, &|| false).unwrap();
        assert!(!hits.is_empty(), "a move into the drawn vise is a hit");
        assert!(matches!(&unread[..], [(_, why)] if why.starts_with(says)), "{unread:?}");
    }
    // What an older toolpath was saved with says it was made without the vise.
    for old in ["it was changed in the fixture library since it was added: open the setup", "it was removed from the fixture library; pick a fixture again"] {
        assert!(!solidcraft_doc::manufacture::model::kept_off_as_drawn(old));
    }
    // "Use the library's copy" is the setup holding the library's entry: made again, no red.
    library(&mut s, Some(&newer));
    made(&mut s);
    hold(&mut s, &newer);
    edit(&mut s, "After");
    assert!(current_toolpath(&s, &op).is_none(), "out of date with the library's copy");
    let t = made(&mut s);
    assert!(unsure(&t).is_empty(), "{:?}", t.findings);
    let _ = std::fs::remove_dir_all(dir);
}

/// Before the first read is in (never, if the folder hangs) the keys are still worked out once.
#[test]
fn with_no_read_in_yet_the_keys_are_worked_out_once() {
    let (mut s, dir) = held_in_a_vise("none-yet");
    let op = faces(&mut s, 1).remove(0);
    s.execute("cam.operation.generate", &json!({"operation": op})).unwrap();
    s.cam_fixture_files_beside = true;
    held().retain(|h| h.session != s.uid);
    let worked_out = || KEYS_WORKED_OUT.with(std::cell::Cell::get);
    let before = worked_out();
    for _ in 0..10 {
        assert!(shown_toolpaths(&s).is_empty(), "not said to be current");
        assert_eq!(out_of_date_toolpaths(&s).len(), 1);
    }
    assert_eq!(worked_out() - before, 1);
    let _ = std::fs::remove_dir_all(dir);
}

/// A file there but not readable is neither missing nor what it last held.
#[test]
fn a_file_that_cannot_be_read_has_a_stamp_of_its_own() {
    let dir = std::env::temp_dir().join(format!("solidcraft-fixture-files-stamp-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("folder.step")).unwrap();
    std::fs::write(dir.join("vise.step"), b"one").unwrap();
    let read = Stamps::read(&dir, &["vise.step", "gone.step", "folder.step"].map(|m| ModelRef { path: m.into(), sha256: "0".into() }));
    assert_eq!(read.model("gone.step"), MISSING);
    assert_eq!(read.model("folder.step"), UNREADABLE, "a folder is there and can't be read as a file");
    assert!(![MISSING, UNREADABLE].contains(&read.model("vise.step")));
    let _ = std::fs::remove_dir_all(dir);
}

/// Naming a fixture leaves every toolpath held in it as it was; any other change to the library
/// still puts them out of date.
#[test]
fn a_nickname_leaves_the_library_stamp_as_it_was() {
    let dir = std::env::temp_dir().join(format!("solidcraft-fixture-files-nickname-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let of = |library: &str| {
        std::fs::write(dir.join(solidcraft_cam_fixture::LIBRARY_FILE), library).unwrap();
        Stamps::read(&dir, &[]).library
    };
    let plain = "{\n  \"id\": \"0\",\n  \"parts\": []\n}";
    let was = of(plain);
    assert_eq!(was, sha256_hex(plain.as_bytes()), "toolpaths made before there were nicknames stay current");
    assert_eq!(of("{\n  \"id\": \"0\",\n  \"nickname\": \"Big, blue\",\n  \"parts\": []\n}"), was);
    assert_eq!(of("{\n  \"id\": \"0\",\n  \"parts\": [],\n  \"nickname\": \"Big blue\"\n}"), was, "the last of its fixture");
    assert_ne!(of("{\n  \"id\": \"1\",\n  \"nickname\": \"Big blue\",\n  \"parts\": []\n}"), was);
    let mut library = solidcraft_doc::manufacture::model::FixtureLibrary { name: "test".into(), fixtures: vec![vise(&"0".repeat(64))], default_fixture: None };
    let before = of(&solidcraft_cam_fixture::write(&library).unwrap());
    library.fixtures[0].nickname = Some("Big blue".into());
    let named = solidcraft_cam_fixture::write(&library).unwrap();
    assert!(named.contains("Big blue"));
    assert_eq!(of(&named), before, "as the app writes it");
    let _ = std::fs::remove_dir_all(dir);
}
