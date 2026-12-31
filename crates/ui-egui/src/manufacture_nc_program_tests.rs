use serde_json::json;

use super::*;
use crate::manufacture_window::Form;
use crate::manufacture_window::tests::{add_face, two_faces, wait_for};
use crate::scenario::Harness;

/// Two toolpaths of OP50 on a Haas, made, in a design whose job is filed in a made-up part's
/// folder. With its setup.
pub(crate) fn in_a_jobs_folder() -> (Harness, String) {
    let mut h = two_faces();
    let folder = h.dir.join("TEST-1").join("G-Code");
    std::fs::create_dir_all(&folder).unwrap();
    let setup = h.app.session.doc.manufacture.setups[0].id.clone();
    h.app.run("cam.machine.add", json!({"machine": "haas-vf-2ss"})).unwrap();
    h.app.run("cam.setup.update", json!({"setup": setup, "op_number": 50, "machine": "haas-vf-2ss"})).unwrap();
    wait_for(&mut h, "the toolpaths", &|h| {
        let left = solidcraft_engine::cmd::manufacture_toolpath::operations_without_toolpath(&h.app.session);
        !crate::manufacture_making::busy(&h.app) && left.is_empty()
    });
    h.app.run("cam.job.set", json!({"part": "TEST-1", "sheet_folder": folder.to_string_lossy()})).unwrap();
    h.frames(2);
    (h, setup)
}

pub(crate) fn click(h: &mut Harness, at: &str) {
    crate::scenario::clear_handles();
    h.frames(2);
    h.step(&json!({"click": {"handle": at}})).unwrap();
    h.frames(2);
}

/// The open form posts into the part's folder, whatever it is posted as.
pub(crate) fn with_part(h: &mut Harness) {
    if let Some(Form::Program(f)) = h.app.manufacture.as_mut().and_then(|w| w.form.as_mut()) {
        f.to = [PostTo::Part.into(); 2];
    }
}

pub(crate) fn form(h: &Harness) -> Option<&ProgramForm> {
    match h.app.manufacture.as_ref()?.form.as_ref()? {
        Form::Program(f) => Some(f),
        _ => None,
    }
}

pub(crate) fn programs(h: &Harness) -> Vec<NcProgram> {
    h.app.session.doc.manufacture.nc_programs.clone()
}

/// Waits until the post of program `id` is kept with it, `n` red lines or not.
pub(crate) fn wait_for_post(h: &mut Harness, id: &str, before: Option<&str>) {
    let (id, before) = (id.to_string(), before.map(str::to_string));
    wait_for(h, "the post", &|h| {
        let at = find(&h.app, &id).and_then(|p| p.last_post.as_ref()).map(|l| l.at.clone());
        h.app.manufacture_actions.running.is_none() && at.is_some() && at != before
    });
}

/// The form opens the first time, after that
/// Post writes the program again with the same choices, and a double-click opens the form.
#[test]
fn post_opens_the_form_once_and_then_writes_the_program_again() {
    let (mut h, setup) = in_a_jobs_folder();
    click(&mut h, "cam:post");
    let f = form(&h).expect("it asks first");
    assert!(f.editing.is_none() && f.setup == setup && !f.name.is_empty() && f.number.starts_with('O'), "{f:?}");
    assert!(h.app.manufacture_actions.running.is_none() && programs(&h).is_empty());
    with_part(&mut h);
    click(&mut h, "cam:form-first");
    assert!(form(&h).is_none(), "{:?}", h.app.manufacture.as_ref().and_then(|w| w.error.clone()));
    let id = programs(&h)[0].id.clone();
    wait_for_post(&mut h, &id, None);
    let first = programs(&h)[0].last_post.clone().unwrap();
    assert!(std::path::Path::new(&first.files[0]).is_file(), "{first:?}");
    assert_eq!(h.app.manufacture_actions.posted.as_deref(), Some(id.as_str()));
    // The clock of a post is in whole seconds.
    std::thread::sleep(std::time::Duration::from_millis(1100));
    click(&mut h, "cam:post");
    assert!(form(&h).is_none(), "no form the second time");
    wait_for_post(&mut h, &id, Some(&first.at));
    assert_eq!(programs(&h).len(), 1);
    crate::scenario::clear_handles();
    h.frames(2);
    h.step(&json!({"click": {"handle": format!("cam:nc:{id}")}, "double": true})).unwrap();
    h.frames(2);
    assert_eq!(form(&h).and_then(|f| f.editing.clone()), Some(id));
}

/// A new setup has no machine until one is picked. Post asks for it in the form, where it is
/// picked, and doesn't end in an error after the form has closed.
#[test]
fn post_asks_for_a_machine_when_none_is_picked() {
    let (mut h, setup) = in_a_jobs_folder();
    h.app.run("cam.setup.update", json!({"setup": setup, "machine": ""})).unwrap();
    let said = |h: &Harness| h.app.manufacture.as_ref().and_then(|w| w.error.clone());
    click(&mut h, "cam:post");
    assert_eq!((form(&h).is_some(), said(&h)), (true, None));
    with_part(&mut h);
    click(&mut h, "cam:form-first");
    assert_eq!((form(&h).is_some(), said(&h).as_deref()), (true, Some("Pick the machine in the setup first.")));
    assert!(programs(&h).is_empty() && h.app.manufacture_actions.running.is_none());
    // One saved without a machine opens its form again too, and posts once it has one.
    let made = h.app.run("cam.program.create", json!({ "setup": setup, "try_to": "part" })).unwrap();
    let id = made["program"].as_str().unwrap().to_string();
    h.app.manufacture.as_mut().unwrap().form = None;
    click(&mut h, "cam:post");
    assert_eq!(form(&h).and_then(|f| f.editing.clone()), Some(id.clone()));
    assert_eq!(said(&h).as_deref(), Some("Pick the machine in the setup first."));
    let Some(Form::Program(f)) = h.app.manufacture.as_mut().and_then(|w| w.form.as_mut()) else { panic!("the form") };
    f.machine = Some("haas-vf-2ss".into());
    with_part(&mut h);
    click(&mut h, "cam:form-first");
    assert!(form(&h).is_none(), "{:?}", said(&h));
    wait_for_post(&mut h, &id, None);
}

/// Another setup's program number is said in red while it is typed, not only once the file is
/// written (Bill's look at small-53, 2026-12-26). Post still goes through.
#[test]
fn the_form_says_a_program_number_is_taken_while_it_is_typed() {
    let (mut h, _) = in_a_jobs_folder();
    let second = json!({"name": "OP60", "part_bodies": ["Part"], "stock_around": {"side": 2.0, "top": 1.0}, "machine": "haas-vf-2ss"});
    let second = h.app.run("cam.setup.create", second).unwrap()["setup"].as_str().unwrap().to_string();
    add_face(&mut h, &second, 20.0);
    let taken = first_program(&h.app.session, &second).number;
    let setup = format!("cam:{}", h.app.session.doc.manufacture.setups[0].id);
    click(&mut h, &setup);
    click(&mut h, "cam:post");
    let own = first_program(&h.app.session, &h.app.session.doc.manufacture.setups[0].id).number;
    let said = |h: &mut Harness, number: String| {
        let Some(Form::Program(f)) = h.app.manufacture.as_mut().and_then(|w| w.form.as_mut()) else { panic!("the form") };
        f.number = number;
        form(h).unwrap().number_taken(&h.app)
    };
    assert_ne!(own, taken);
    let words = said(&mut h, format!("O{taken:05}")).expect("taken");
    assert!(words.contains(&format!("O{taken:05}")), "{words}");
    assert_eq!(said(&mut h, taken.to_string()), Some(words.clone()), "without its O");
    for free in ["O07777".to_string(), String::new(), "O".to_string(), format!("O{own:05}")] {
        assert_eq!(said(&mut h, free.clone()), None, "{free}");
    }
    said(&mut h, format!("O{taken:05}"));
    h.frames(2);
    let mut shown = false;
    for s in &h.shapes {
        crate::test_support::each_shape(&s.shape, &mut |s| shown |= matches!(s, egui::Shape::Text(t) if t.galley.text() == words));
    }
    assert!(shown, "in the form");
    with_part(&mut h);
    click(&mut h, "cam:form-first");
    assert_eq!((form(&h).is_none(), programs(&h)[0].number), (true, Some(taken)));
}

/// A try picked in the form is what the next posts are too; a toolpath ticked off in it
/// stays out of the next post, and is no red line: that one was chosen.
#[test]
fn the_form_picks_the_try_and_leaves_a_toolpath_out() {
    let (mut h, setup) = in_a_jobs_folder();
    let op = h.app.session.doc.manufacture.setups[0].operations[1].id.clone();
    click(&mut h, "cam:post");
    let Some(Form::Program(f)) = h.app.manufacture.as_mut().and_then(|w| w.form.as_mut()) else { panic!("the form") };
    f.post_as = 1;
    f.left.push(op.clone());
    with_part(&mut h);
    click(&mut h, "cam:form-first");
    let saved = programs(&h)[0].clone();
    assert!(saved.setup == setup && !saved.takes(&op), "{saved:?}");
    // The name and number were left as they stood: they follow the standard.
    assert_eq!((saved.name.clone(), saved.number, saved.folder.clone()), (None, None, None));
    wait_for_post(&mut h, &saved.id, None);
    // What it is a try of stays with it, also when the design is opened again.
    assert_eq!((saved.try_as, post_as::choice(&h.app.manufacture_actions.post_as, &saved.id)), (Some('R'), "program"));
    let last = programs(&h)[0].last_post.clone().unwrap();
    assert_eq!((last.left_out.len(), last.files.len(), last.name.as_str()), (0, 2, "TEST-1_OP50R1"), "{last:?}");
    let again = ProgramForm::edit(&h.app, &saved.id).unwrap();
    assert_eq!((again.left, again.post_as), (vec![op], 1));
}

/// A click picks a program and lights its row alone; a click on its setup lets it go, and so does
/// its deletion.
#[test]
fn a_program_is_picked_in_place_of_its_setup() {
    let (mut h, setup) = in_a_jobs_folder();
    let made = h.app.run("cam.program.create", json!({ "setup": setup, "try_to": "part" })).unwrap();
    let id = made["program"].as_str().unwrap().to_string();
    let picked = |h: &Harness| h.app.manufacture.as_ref().and_then(|w| w.nc.clone());
    click(&mut h, &format!("cam:nc:{id}"));
    assert_eq!(picked(&h), Some(id.clone()));
    click(&mut h, &format!("cam:{setup}"));
    assert_eq!(picked(&h), None);
    click(&mut h, &format!("cam:nc:{id}"));
    h.app.run("cam.program.delete", json!({ "program": id })).unwrap();
    h.frames(2);
    assert_eq!(picked(&h), None);
}

/// A copy opens its form, to tick which toolpaths it takes.
#[test]
fn a_copy_of_a_program_opens_its_form() {
    let (mut h, setup) = in_a_jobs_folder();
    let made = h.app.run("cam.program.create", json!({ "setup": setup, "try_to": "part" })).unwrap();
    let id = made["program"].as_str().unwrap().to_string();
    crate::scenario::clear_handles();
    h.frames(2);
    h.step(&json!({"click": {"handle": format!("cam:nc:{id}")}, "button": "right"})).unwrap();
    h.frames(2);
    click(&mut h, "menu:nc_copy");
    assert_eq!(programs(&h).len(), 2);
    let copy = programs(&h)[1].id.clone();
    assert_eq!(form(&h).and_then(|f| f.editing.clone()), Some(copy));
}

/// Outside a job's folder a program goes over its last file, until it is given another name or a
/// machine with another kind of file.
#[test]
fn a_program_renamed_since_its_post_never_goes_over_its_old_file() {
    use crate::manufacture_actions::same_file;
    let last = solidcraft_engine::doc::manufacture_program::LastPost {
        name: "OP50".into(),
        files: vec![r"C:\nc\ROUGH.nc".into(), r"C:\nc\ROUGH.sheet.json".into()],
        ..Default::default()
    };
    let named = |name: Option<&str>| NcProgram { name: name.map(Into::into), last_post: Some(last.clone()), ..NcProgram::default() };
    let file = Some(last.files[0].clone());
    for name in [None, Some("OP50"), Some("ROUGH")] {
        assert_eq!(same_file(&named(name), "nc", None), file, "{name:?}");
    }
    assert_eq!(same_file(&named(Some("FINISH")), "nc", None), None);
    assert_eq!(same_file(&named(None), "eia", None), None);
    assert_eq!(same_file(&NcProgram::default(), "nc", None), None);
    // A try or a proven program stays as it is, and so does the program of the part this design
    // was saved on from.
    let of = |keep: bool, design: Option<&str>| NcProgram {
        last_post: Some(solidcraft_engine::doc::manufacture_program::LastPost { keep, design: design.map(Into::into), ..last.clone() }),
        ..NcProgram::default()
    };
    let (one, two) = (Some("one.sc"), Some("two.sc"));
    assert_eq!(same_file(&of(false, Some("one.sc")), "nc", one), file);
    assert_eq!(same_file(&of(false, Some("one.sc")), "nc", two), None);
    assert_eq!(same_file(&of(true, Some("one.sc")), "nc", one), None);
}

/// Opened by itself a design has no job's folder: Post goes to the last file, and the program that
/// was there is kept in the archive.
#[test]
fn a_program_posted_again_with_no_job_keeps_the_earlier_one() {
    let (mut h, _) = in_a_jobs_folder();
    click(&mut h, "cam:post");
    with_part(&mut h);
    click(&mut h, "cam:form-first");
    let id = programs(&h)[0].id.clone();
    wait_for_post(&mut h, &id, None);
    let first = programs(&h)[0].last_post.clone().unwrap();
    let was = std::fs::read(&first.files[0]).unwrap();
    h.app.run("cam.job.set", json!({})).unwrap();
    let op = h.app.session.doc.manufacture.setups[0].operations[0].id.clone();
    h.app.run("cam.operation.update", json!({"operation": op, "cutting_feed": 321.0})).unwrap();
    wait_for(&mut h, "the toolpaths", &|h| {
        let left = solidcraft_engine::cmd::manufacture_toolpath::operations_without_toolpath(&h.app.session);
        !crate::manufacture_making::busy(&h.app) && left.is_empty()
    });
    std::thread::sleep(std::time::Duration::from_millis(1100));
    click(&mut h, "cam:post");
    wait_for_post(&mut h, &id, Some(&first.at));
    assert_eq!(programs(&h)[0].last_post.clone().unwrap().files[0], first.files[0]);
    assert_ne!(std::fs::read(&first.files[0]).unwrap(), was);
    let archive = h.dir.join("TEST-1").join("G-Code").join("Archive G-code");
    let kept = std::fs::read_dir(archive).unwrap().filter_map(|f| std::fs::read(f.unwrap().path()).ok()).any(|old| old == was);
    assert!(kept, "the earlier program is in the archive");
}

/// A toolpath made after the programs were split is said to be in none of them.
#[test]
fn a_toolpath_in_no_program_is_named() {
    let (mut h, setup) = in_a_jobs_folder();
    assert_eq!(in_no_program(&h.app, &setup).len(), 2);
    let ops: Vec<(String, String)> = h.app.session.doc.manufacture.setups[0].operations.iter().map(|o| (o.id.clone(), o.name.clone())).collect();
    let made = h.app.run("cam.program.create", json!({"setup": setup, "try_to": "part", "operations": [ops[0].0]})).unwrap();
    assert_eq!(in_no_program(&h.app, &setup), [ops[1].1.clone()]);
    h.frames(2);
    h.app.run("cam.program.update", json!({"program": made["program"], "operations": [ops[0].0, ops[1].0]})).unwrap();
    assert!(in_no_program(&h.app, &setup).is_empty());
}

/// The rough is posted and may be running, then the rest is made: Post never writes the rough's
/// file again as if that were all, and a program not posted yet comes first.
#[test]
fn post_with_new_toolpaths_asks_and_never_writes_the_posted_file_again() {
    let (mut h, setup) = in_a_jobs_folder();
    let made = h.app.run("cam.program.create", json!({ "setup": setup, "try_to": "part" })).unwrap();
    let first = made["program"].as_str().unwrap().to_string();
    click(&mut h, "cam:post");
    wait_for_post(&mut h, &first, None);
    let last = programs(&h)[0].last_post.clone().unwrap();
    let ops: Vec<(String, String)> = h.app.session.doc.manufacture.setups[0].operations.iter().map(|o| (o.id.clone(), o.name.clone())).collect();
    assert_eq!(programs(&h)[0].operations.as_ref().map(Vec::len), Some(2));
    let new = h.app.run("cam.operation.duplicate", json!({"operation": ops[0].0})).unwrap()["operation"].as_str().unwrap().to_string();
    wait_for(&mut h, "the new toolpath", &|h| {
        !crate::manufacture_making::busy(&h.app)
            && solidcraft_engine::cmd::manufacture_toolpath::operations_without_toolpath(&h.app.session).is_empty()
    });
    if let Some(w) = h.app.manufacture.as_mut() {
        (w.pick, w.nc) = (Some(crate::manufacture_window::Pick::Setup(setup.clone())), None);
    }
    let left = in_no_program(&h.app, &setup);
    assert_eq!(left.len(), 1);
    assert_eq!(program_rows(&h.app.session)[0].state, ProgramState::Posted);
    // A press opens the menu, and nothing is written until something is picked in it.
    click(&mut h, "cam:post");
    assert!(form(&h).is_none() && solidcraft_ui_registry::handle_at("menu:cam:post_rest").is_some());
    let (f, said) = first_asked(&h.app, &setup, Some(&first), None, None).expect("outside a folder its form asks");
    assert_eq!((f.editing.as_deref(), f.left.as_slice()), (Some(first.as_str()), [new.clone()].as_slice()));
    assert!(said.is_some_and(|said| said.contains(&left[0])));
    assert!(h.app.manufacture_actions.running.is_none() && programs(&h)[0].last_post.as_ref().map(|p| &p.at) == Some(&last.at));
    // Picked by itself, or from its menu, it is posted as asked.
    assert!(first_asked(&h.app, &setup, Some(&first), Some(&first), None).is_none());
    // With the rest in a program of its own, that is what Post writes, then the changed one.
    let rest = h.app.run("cam.program.create", json!({"setup": setup, "try_to": "part", "operations": [new]})).unwrap()["program"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(to_post(&h.app, &setup, None), Some(rest.clone()));
    assert!(first_asked(&h.app, &setup, Some(&rest), None, None).is_none());
    assert_eq!(to_post(&h.app, &setup, Some(&first)), Some(first.clone()));
    // None of its toolpaths left, it asks too.
    h.app.run("cam.program.delete", json!({"program": rest})).unwrap();
    for (id, _) in &ops {
        h.app.run("cam.operation.delete", json!({"operation": id})).unwrap();
    }
    assert!(first_asked(&h.app, &setup, Some(&first), None, None).is_some_and(|(_, why)| why.is_some()));
}

/// When a program was posted, on this computer's clock.
#[test]
fn the_time_of_a_post_is_said_as_the_shop_writes_it() {
    use crate::revision_dialog::local_time_words as words;
    let old = words("2020-03-05T17:07:09Z").unwrap();
    assert!(old.starts_with("3/5/2020 ") || old.starts_with("3/6/2020 "), "{old}");
    assert!(old.ends_with(" AM") || old.ends_with(" PM"), "{old}");
    for bad in ["", "yesterday", "2020-13-05T17:07:09Z", "2020-03-05T27:07:09Z"] {
        assert_eq!(words(bad), None, "{bad}");
    }
}

/// A setup with no op number has no standard name: the form still says one, the setup's.
#[test]
fn a_setup_without_an_op_number_is_named_by_its_own_name() {
    let mut h = Harness::new();
    h.app.run("solid.box", json!({"length": 5, "width": 5, "height": 5, "body_name": "Part"})).unwrap();
    let setup = h.app.run("cam.setup.create", json!({"name": "Side 1"})).unwrap()["setup"].as_str().unwrap().to_string();
    assert_eq!(ProgramForm::first(&h.app, &setup).name, "Side 1");
    let made = h.app.run("cam.program.create", json!({ "setup": setup, "try_to": "part" })).unwrap();
    assert_eq!(ProgramForm::edit(&h.app, made["program"].as_str().unwrap()).unwrap().name, "Side 1");
    // Saved as it stands it goes on following the setup.
    let form = ProgramForm::first(&h.app, &setup);
    assert_eq!(form.save(&h.app).unwrap().1["name"], json!(""));
}

/// A rough alone starts as a rough try and a part of the setup as a try of what it does, until a
/// person picks; the whole setup is its program.
#[test]
fn the_form_starts_on_the_try_its_toolpaths_make() {
    let (mut h, setup) = in_a_jobs_folder();
    let ops: Vec<String> = h.app.session.doc.manufacture.setups[0].operations.iter().map(|o| o.id.clone()).collect();
    let mut f = ProgramForm::first(&h.app, &setup);
    assert_eq!(f.post_as, 0);
    f.left.push(ops[1].clone());
    f.by_toolpaths(&h.app);
    assert_eq!(post_as::letter(f.post_as), Some('T'), "a part of it, only faced");
    let m = std::sync::Arc::make_mut(&mut h.app.session.doc_mut().manufacture);
    let passes = serde_json::to_value(&m.setups[0].operations[0].kind).unwrap()["passes"].clone();
    let rough = json!({"kind": "three_axis", "strategy": "adaptive2d", "faces": [], "passes": passes, "optimal_load": 2.0});
    m.setups[0].operations[1].kind = serde_json::from_value(rough).unwrap();
    let mut f = ProgramForm::first(&h.app, &setup);
    assert_eq!(f.post_as, 1);
    (f.post_as, f.by_hand) = (0, true);
    f.left.push(ops[0].clone());
    f.by_toolpaths(&h.app);
    assert_eq!(f.post_as, 0, "picked by a person");
    h.app.run("cam.job.set", json!({})).unwrap();
    assert_eq!(ProgramForm::first(&h.app, &setup).post_as, 0, "with no folder there are no tries");
}

/// A posted program that isn't what the job makes any more is seen on its setup's row, folded or
/// not, and on Post, until it is posted again; also in the job opened again. The toolpaths come with
/// the job, live updates off.
#[test]
fn a_posted_program_out_of_date_is_marked_and_an_opened_job_has_its_toolpaths() {
    let (mut h, setup) = in_a_jobs_folder();
    click(&mut h, "cam:post");
    with_part(&mut h);
    click(&mut h, "cam:form-first");
    let id = programs(&h)[0].id.clone();
    wait_for_post(&mut h, &id, None);
    let marks = |h: &mut Harness| {
        crate::scenario::clear_handles();
        h.frames(2);
        [format!("cam:{setup}:out-of-date"), "cam:post:out-of-date".to_string()].map(|at| crate::scenario::handle_at(&at).is_some())
    };
    let state = |h: &Harness| solidcraft_engine::cmd::manufacture_nc_program::program_rows(&h.app.session)[0].state;
    wait_for(&mut h, "the look at it", &|h| state(h) == ProgramState::Posted);
    assert_eq!(marks(&mut h), [false, false]);
    let file = h.dir.join("job.sc");
    h.app.run("file.save", json!({"path": file})).unwrap();

    h.app.manufacture.as_mut().unwrap().live_on = false;
    h.app.run("doc.open", json!({"path": file})).unwrap();
    crate::manufacture_window::open(&mut h.app);
    h.app.manufacture.as_mut().unwrap().live_on = false;
    wait_for(&mut h, "the job's own toolpaths", &|h| {
        solidcraft_engine::cmd::manufacture_toolpath::operations_without_toolpath(&h.app.session).is_empty()
    });
    wait_for(&mut h, "the look at it", &|h| state(h) == ProgramState::Posted);
    assert_eq!(marks(&mut h), [false, false], "nothing was changed");
    h.app.run("cam.setup.update", json!({"setup": setup, "stock_around": {"side": 3.0, "top": 1.0, "bottom": 0.0}})).unwrap();
    wait_for(&mut h, "the change", &|h| state(h) == ProgramState::Changed);
    assert_eq!(marks(&mut h), [true, true]);
}

/// A program posted before the check had ended gets the check's red lines on its row once it ends,
/// kept with it in the design.
#[test]
fn what_a_check_finds_after_a_post_is_counted_on_the_programs_row() {
    let (mut h, _) = in_a_jobs_folder();
    h.app.manufacture_actions.check.off = true;
    click(&mut h, "cam:post");
    with_part(&mut h);
    click(&mut h, "cam:form-first");
    let id = programs(&h)[0].id.clone();
    wait_for_post(&mut h, &id, None);
    let last = |h: &Harness| programs(h)[0].last_post.clone().unwrap();
    let before = last(&h);
    assert!(before.unchecked, "{before:?}");
    // The job has no hit of its own: the check's answers are put in place of real ones.
    let setup = programs(&h)[0].setup.clone();
    let check = |h: &mut Harness, answer: Result<serde_json::Value, String>| {
        crate::manufacture_actions::tests::check_says(h, &setup, answer);
        h.frames(3);
    };
    let not_checked = solidcraft_engine::cmd::manufacture_output::NOT_CHECKED_AT_POST;
    // One that failed says nothing, and one that left something out is no check of it.
    check(&mut h, Err("it broke".into()));
    assert_eq!(last(&h), before);
    let (left, found) = ("the vise is not checked", "Face cuts into the part");
    // While a change can be redone it waits: kept then, it would take Redo away with nothing pressed.
    h.app.run("cam.setup.update", json!({"setup": setup, "name": "Side 1"})).unwrap();
    h.app.run("edit.undo", json!({})).unwrap();
    check(&mut h, Ok(json!({"issues": [], "checked": true, "unchecked": [left], "alerts": [found, left]})));
    h.frames(3);
    assert_eq!((h.app.session.redo.len(), last(&h)), (1, before.clone()));
    h.app.session.redo.clear();
    wait_for(&mut h, "what a check short of something found", &|h| last(h).alerts.iter().any(|a| a == found));
    assert!(last(&h).unchecked && last(&h).alerts.iter().any(|a| a == not_checked), "{:?}", last(&h));
    check(&mut h, Ok(json!({"issues": [], "checked": true, "unchecked_whole": false, "alerts": [found]})));
    wait_for(&mut h, "the check's red line", &|h| !last(h).unchecked);
    let after = last(&h);
    assert_eq!(after.alerts[0], found, "{after:?}");
    assert!(!after.alerts.iter().any(|a| a == not_checked), "{after:?}");
    assert_eq!((&after.files, &after.at, &after.made_from), (&before.files, &before.at, &before.made_from));
    crate::scenario::clear_handles();
    h.frames(2);
    assert!(crate::scenario::handle_at(&format!("cam:nc-alerts:{id}")).is_some(), "the count on its row");
    // Undo takes it back, and it stays taken back.
    h.app.run("edit.undo", json!({})).unwrap();
    h.frames(3);
    assert!(last(&h).unchecked);
}
