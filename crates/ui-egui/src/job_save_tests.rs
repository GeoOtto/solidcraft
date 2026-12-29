//! A design opened from ProShop saves into its part's CAM_Data folder.

use super::*;

/// A harness with a box and a ProShop job whose part folder is in the scratch folder.
fn opened_from_proshop() -> (crate::scenario::Harness, PathBuf) {
    let mut h = crate::scenario::Harness::new();
    let gcode = h.dir.join("Acme").join("123456-5007-0010").join("G-Code");
    std::fs::create_dir_all(&gcode).unwrap();
    h.app.run("solid.box", json!({"length": 2, "width": 3, "height": 4})).unwrap();
    h.app.run("cam.job.set", json!({"part": "ACM1-123456-5007-0010", "sheet_folder": gcode.to_string_lossy()})).unwrap();
    let cam_data = gcode.parent().unwrap().join("CAM_Data");
    (h, cam_data)
}

#[test]
fn save_writes_a_design_opened_from_proshop_into_the_parts_cam_data_folder_with_no_dialog() {
    let (mut h, cam_data) = opened_from_proshop();
    h.app.services.pick_save = Some(Box::new(|_, _| panic!("no Save As dialog for a design opened from ProShop")));
    crate::toolbar::save(&mut h.app);
    h.frames(3);
    h.settle();
    let file = cam_data.join("123456-5007-0010.sc");
    assert!(file.is_file(), "saved as the part's name in CAM_Data");
    assert_eq!(h.app.session.path.as_deref().map(Path::new), Some(file.as_path()));
}

#[test]
fn a_design_already_there_is_never_written_over_and_save_as_opens_in_cam_data() {
    let (mut h, cam_data) = opened_from_proshop();
    std::fs::create_dir_all(&cam_data).unwrap();
    let there = cam_data.join("123456-5007-0010.sc");
    std::fs::write(&there, b"someone else's design").unwrap();
    let offered = std::rc::Rc::new(std::cell::RefCell::new(Vec::<String>::new()));
    let seen = offered.clone();
    h.app.services.pick_save = Some(Box::new(move |name, _| {
        seen.borrow_mut().push(name.to_string());
        Box::pin(std::future::ready(None))
    }));
    crate::toolbar::save(&mut h.app);
    h.frames(3);
    h.settle();
    assert_eq!(std::fs::read(&there).unwrap(), b"someone else's design");
    let asked = offered.borrow().first().cloned().unwrap_or_default();
    assert!(Path::new(&asked).parent() == Some(cam_data.as_path()), "Save As opens in CAM_Data: {asked}");
}

#[test]
fn a_design_opened_by_hand_saves_as_before() {
    let mut h = crate::scenario::Harness::new();
    h.app.run("solid.box", json!({"length": 2, "width": 3, "height": 4})).unwrap();
    assert!(!save_into_part_folder(&mut h.app));
    assert_eq!(save_as_offer(&h.app, "Bracket.sc"), "Bracket.sc");
}

#[test]
fn a_part_opened_after_the_proshop_one_was_closed_asks_where_to_save() {
    let (mut h, cam_data) = opened_from_proshop();
    h.app.session.replace_design(solidcraft_engine::Session::default());
    h.app.run("solid.box", json!({"length": 5, "width": 5, "height": 5})).unwrap();
    let asked = std::rc::Rc::new(std::cell::Cell::new(false));
    let seen = asked.clone();
    h.app.services.pick_save = Some(Box::new(move |name, _| {
        assert!(!name.contains("123456"), "the closed part's folder is not offered: {name}");
        seen.set(true);
        Box::pin(std::future::ready(None))
    }));
    crate::toolbar::save(&mut h.app);
    h.frames(3);
    h.settle();
    assert!(asked.get(), "Save asks");
    assert!(!cam_data.exists(), "nothing is written in the closed part's folder");
}

/// What Save As offered, by its file's name; nothing is picked in it.
fn offered(h: &mut crate::scenario::Harness) -> std::rc::Rc<std::cell::RefCell<Vec<String>>> {
    let offered = std::rc::Rc::new(std::cell::RefCell::new(Vec::<String>::new()));
    let seen = offered.clone();
    h.app.services.pick_save = Some(Box::new(move |name, _| {
        seen.borrow_mut().push(Path::new(name).file_name().unwrap().to_string_lossy().into_owned());
        Box::pin(std::future::ready(None))
    }));
    offered
}

fn at_rev(h: &mut crate::scenario::Harness, cam_data: &Path, rev: &str) {
    let gcode = cam_data.parent().unwrap().join("G-Code");
    h.app.run("cam.job.set", json!({"part": "ACM1-123456-5007-0010", "rev": rev, "sheet_folder": gcode.to_string_lossy()})).unwrap();
}

fn save(h: &mut crate::scenario::Harness) {
    crate::toolbar::save(&mut h.app);
    h.frames(3);
    h.settle();
}

#[test]
fn the_parts_revision_is_in_the_name_and_a_new_revision_leaves_the_old_file_alone() {
    let (mut h, cam_data) = opened_from_proshop();
    let offered = offered(&mut h);
    // One saved before revisions were in the name stays as it is.
    std::fs::create_dir_all(&cam_data).unwrap();
    std::fs::write(cam_data.join("123456-5007-0010.sc"), b"saved before").unwrap();
    at_rev(&mut h, &cam_data, "B");
    save(&mut h);
    let b = cam_data.join("123456-5007-0010_Rev_B.sc");
    assert_eq!(h.app.session.path.as_deref().map(Path::new), Some(b.as_path()));
    assert_eq!(std::fs::read(cam_data.join("123456-5007-0010.sc")).unwrap(), b"saved before");
    // Saved again at the same revision: straight into its own file.
    h.app.run("solid.box", json!({"length": 1, "width": 1, "height": 9})).unwrap();
    save(&mut h);
    assert!(offered.borrow().is_empty() && !h.app.session.is_dirty());
    // The part is at C now: Save asks, with C's name, and B's file isn't touched.
    let was = std::fs::read(&b).unwrap();
    at_rev(&mut h, &cam_data, "C");
    h.app.run("solid.box", json!({"length": 1, "width": 1, "height": 12})).unwrap();
    save(&mut h);
    assert_eq!(*offered.borrow(), ["123456-5007-0010_Rev_C.sc"]);
    // Save All asks nothing: it leaves the tab out, and says why.
    crate::save_job::start_all(&mut h.app);
    crate::save_job::tick(&mut h.app, true);
    h.settle();
    assert!(h.app.session.is_dirty() && offered.borrow().len() == 1);
    let said = h.app.status.as_ref().map(|(words, ..)| words.clone()).unwrap_or_default();
    assert!(said.contains(tr!("ui.save_all_reason_another_rev")), "{said}");
    assert_eq!(std::fs::read(&b).unwrap(), was);
}

#[test]
fn a_second_design_of_a_revision_is_offered_a_name_of_its_own() {
    let (mut h, cam_data) = opened_from_proshop();
    let offered = offered(&mut h);
    std::fs::create_dir_all(&cam_data).unwrap();
    std::fs::write(cam_data.join("123456-5007-0010_Rev_B.sc"), b"someone else's design").unwrap();
    at_rev(&mut h, &cam_data, "B");
    save(&mut h);
    assert_eq!(*offered.borrow(), ["123456-5007-0010_Rev_B (2).sc"]);
    assert_eq!(std::fs::read(cam_data.join("123456-5007-0010_Rev_B.sc")).unwrap(), b"someone else's design");
}
