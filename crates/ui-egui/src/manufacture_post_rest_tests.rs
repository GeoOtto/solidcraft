use super::*;
use crate::manufacture_nc_program::tests::{click, form, in_a_jobs_folder, programs, wait_for_post};
use crate::manufacture_window::tests::wait_for;
use crate::scenario::Harness;

fn ops(h: &Harness) -> Vec<String> {
    h.app.session.doc.manufacture.setups[0].operations.iter().map(|o| o.id.clone()).collect()
}

/// The names of the programs in the made-up part's op folder.
fn there(h: &Harness) -> Vec<String> {
    programs_in(&h.dir.join("TEST-1").join("G-Code").join("OP50"))
}

fn programs_in(folder: &std::path::Path) -> Vec<String> {
    let mut names: Vec<String> =
        std::fs::read_dir(folder).unwrap().map(|f| f.unwrap().file_name().to_string_lossy().into_owned()).filter(|f| f.ends_with(".nc")).collect();
    names.sort();
    names
}

fn let_go(h: &mut Harness, setup: &str) {
    if let Some(w) = h.app.manufacture.as_mut() {
        (w.pick, w.nc) = (Some(crate::manufacture_window::Pick::Setup(setup.into())), None);
    }
}

/// George, 2026-12-27: the rough is posted and run while the rest is programmed.
#[test]
fn the_rest_goes_out_as_a_try_and_then_the_whole_setup() {
    let (mut h, setup) = in_a_jobs_folder();
    // What a check finds after a post is kept with it: here the post is compared as it was written.
    h.app.manufacture_actions.check.off = true;
    let ops = ops(&h);
    let part = json!({"setup": setup, "operations": [ops[0]], "try_to": "part", "try_as": "R"});
    let rough = h.app.run("cam.program.create", part).unwrap()["program"].as_str().unwrap().to_string();
    assert_eq!(press(&h.app, &setup), Press::Again, "one not posted yet goes first");
    click(&mut h, "cam:post");
    wait_for_post(&mut h, &rough, None);
    let first = programs(&h)[0].last_post.clone();
    let_go(&mut h, &setup);
    assert_eq!((press(&h.app, &setup), new_toolpaths(&h.app, &setup)), (Press::Asks, vec![ops[1].clone()]));
    // The names beside the two are read off the folder, beside the window.
    let ctx = h.ctx.clone();
    wait_for(&mut h, "the names", &|h| h.app.manufacture_actions.running.is_none());
    click(&mut h, "cam:post");
    wait_for(&mut h, "the folder", &|h| h.app.manufacture_actions.names.read.get().is_some());
    let items: Vec<(String, String)> = menu(&mut h.app, &ctx, &setup, Some(&rough)).into_iter().map(|i| (i.id, i.shortcut)).collect();
    let item = |id: &str, name: &str| (id.to_string(), name.to_string());
    assert_eq!(items, [item("cam:post_rest", "OP50T1"), item("cam:post_whole", "OP50"), item("cam:post_again", "")]);
    click(&mut h, "menu:cam:post_rest");
    let rest = programs(&h)[1].clone();
    assert_eq!((rest.try_as, rest.operations.as_deref()), (Some('T'), Some([ops[1].clone()].as_slice())));
    wait_for_post(&mut h, &rest.id, None);
    assert_eq!((there(&h), programs(&h)[0].last_post.clone()), (vec!["TEST-1_OP50R1.nc".into(), "TEST-1_OP50T1.nc".into()], first));
    // All of it made and posted in tries: one press posts the whole setup beside them.
    let_go(&mut h, &setup);
    assert_eq!(press(&h.app, &setup), Press::Whole);
    click(&mut h, "cam:post");
    assert!(form(&h).is_none() && programs(&h).len() == 3);
    let whole = programs(&h)[2].id.clone();
    wait_for_post(&mut h, &whole, None);
    assert_eq!(there(&h), ["TEST-1_OP50.nc", "TEST-1_OP50R1.nc", "TEST-1_OP50T1.nc"]);
    assert_eq!((press(&h.app, &setup), crate::manufacture_nc_program::to_post(&h.app, &setup, None)), (Press::Again, Some(whole)));
    // The Mazak post can't say yet what runs before a part, so its item says to post the whole setup.
    assert!(only_item(&mut h.app, &ctx, &setup, &ops[..1]).enabled);
    h.app.run("cam.machine.add", json!({"machine": "mazak-vc-ez-16x"})).unwrap();
    h.app.run("cam.setup.update", json!({"setup": setup, "machine": "mazak-vc-ez-16x"})).unwrap();
    let only = only_item(&mut h.app, &ctx, &setup, &ops[..1]);
    assert!(!only.enabled && only.tip.is_some_and(|t| t.contains("Mazak")));
}

/// The rough went out as the setup's own program: it is written over only when that is picked.
#[test]
fn a_rough_posted_as_the_setup_is_written_over_only_when_asked() {
    let (mut h, setup) = in_a_jobs_folder();
    // What a check finds after a post is kept with it: here the post is compared as it was written.
    h.app.manufacture_actions.check.off = true;
    let ops = ops(&h);
    let own = h.app.run("cam.program.create", json!({"setup": setup, "operations": [ops[0]], "try_to": "part"})).unwrap()["program"]
        .as_str()
        .unwrap()
        .to_string();
    click(&mut h, "cam:post");
    wait_for_post(&mut h, &own, None);
    let first = programs(&h)[0].last_post.clone().unwrap();
    assert!(post(&mut h.app, &setup, &Part::Rest).is_none());
    let rest = programs(&h)[1].id.clone();
    wait_for_post(&mut h, &rest, None);
    let_go(&mut h, &setup);
    assert_eq!(press(&h.app, &setup), Press::Asks, "every toolpath is in one, and none has them all");
    std::thread::sleep(std::time::Duration::from_millis(1100));
    click(&mut h, "cam:post");
    assert_eq!(programs(&h)[0].last_post.as_ref(), Some(&first));
    click(&mut h, "menu:cam:post_whole");
    wait_for_post(&mut h, &own, Some(&first.at));
    assert_eq!((programs(&h).len(), holds_all(&h.app, &programs(&h)[0])), (2, true));
    assert_eq!(there(&h), ["TEST-1_OP50.nc", "TEST-1_OP50T1.nc"]);
}

/// One toolpath by its right-click, and once more: the same try, one number on, beside the one that
/// may be running.
#[test]
fn one_toolpath_is_posted_by_itself() {
    let (mut h, _) = in_a_jobs_folder();
    let ops = ops(&h);
    let machine = h.dir.join("CNC");
    std::fs::create_dir_all(&machine).unwrap();
    h.app.preferences.cam_machine_folders.insert("haas-vf-2ss".into(), machine.to_string_lossy().into_owned());
    for n in 1..=2 {
        let was = programs(&h).first().and_then(|p| p.last_post.as_ref()).map(|l| l.at.clone());
        crate::scenario::clear_handles();
        h.frames(2);
        h.step(&json!({"click": {"handle": format!("cam:{}", ops[1])}, "button": "right"})).unwrap();
        h.frames(2);
        click(&mut h, "menu:cam:post_only");
        assert_eq!((programs(&h).len(), programs(&h)[0].operations.clone()), (1, Some(vec![ops[1].clone()])));
        let id = programs(&h)[0].id.clone();
        wait_for_post(&mut h, &id, was.as_deref());
        assert_eq!(programs_in(&machine), (1..=n).map(|n| format!("TEST-1_OP50T{n}.nc")).collect::<Vec<_>>());
        std::thread::sleep(std::time::Duration::from_millis(1100));
    }
    // The one above it was never posted: its row says so of nothing to run first.
    let row = solidcraft_engine::cmd::manufacture_nc_program::program_rows(&h.app.session)[0].clone();
    let (words, orange) = crate::manufacture_nc_program::state_words(&h.app, &row, &programs(&h)[0]);
    let name = &h.app.session.doc.manufacture.setups[0].operations[1].name;
    assert!(words.starts_with(name.as_str()) && !orange, "{words}");
    // An angle probe put above it, which it turns by, is asked for on its row.
    let setup = &mut std::sync::Arc::make_mut(&mut h.app.session.doc_mut().manufacture).setups[0];
    let mut probe = setup.operations[1].clone();
    (probe.id, probe.name) = ("square-up".into(), "Square Up".into());
    probe.kind =
        serde_json::from_value(json!({"kind": "three_axis", "strategy": "probe", "probe": "angle_x", "target": [], "angle": {"use": "rotate"}}))
            .unwrap();
    setup.operations.insert(1, probe);
    let (words, orange) = crate::manufacture_nc_program::state_words(&h.app, &row, &programs(&h)[0]);
    assert!(words.ends_with("tick Square Up in") && orange, "{words}");
}

/// OP50 in a design with no job: its first program, of the first toolpath, posted into a folder
/// picked for it or, with none, where Save As was answered. With that folder.
fn posted_with_no_job(picked: bool) -> (Harness, String, std::path::PathBuf) {
    let (mut h, setup) = in_a_jobs_folder();
    h.app.manufacture_actions.check.off = true;
    h.app.run("cam.job.set", json!({})).unwrap();
    assert!(h.app.session.cam_job.sheet_folder.is_none());
    h.app.run("cam.setup.update", json!({"setup": setup, "name": "OP50"})).unwrap();
    let folder = h.dir.join("programs");
    std::fs::create_dir_all(&folder).unwrap();
    let mut first = json!({"setup": setup, "operations": [ops(&h)[0]], "try_to": "part"});
    if picked {
        first["folder"] = json!(folder.to_string_lossy());
    } else {
        answer_save_as(&mut h, folder.join("OP50.nc"));
    }
    let first = h.app.run("cam.program.create", first).unwrap()["program"].as_str().unwrap().to_string();
    crate::manufacture_actions::post_program(&mut h.app, &first, None);
    wait_for_post(&mut h, &first, None);
    assert_eq!(programs_in(&folder), ["OP50.nc"]);
    let_go(&mut h, &setup);
    (h, setup, folder)
}

/// Save As is answered with `path`. Given back is every name it was opened with.
fn answer_save_as(h: &mut Harness, path: std::path::PathBuf) -> std::rc::Rc<std::cell::RefCell<Vec<String>>> {
    let opened = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let names = opened.clone();
    h.app.services.pick_save = Some(Box::new(move |name, _| {
        names.borrow_mut().push(name.to_string());
        Box::pin(std::future::ready(Some(path.to_string_lossy().into_owned())))
    }));
    opened
}

/// With no job behind the design, the rest goes in the first program's folder under a name of its
/// own, and never asks where, whether that folder was picked in the form or in Save As: Save As was
/// offered the first program's name, one folder up.
#[test]
fn the_rest_with_no_job_goes_beside_the_first_program() {
    for picked in [true, false] {
        let (mut h, setup, folder) = posted_with_no_job(picked);
        h.app.services.pick_save = Some(Box::new(|name, _| panic!("asked where to save {name}")));
        let first = (programs(&h)[0].last_post.clone(), std::fs::read(folder.join("OP50.nc")).unwrap());
        assert_eq!(press(&h.app, &setup), Press::Asks);
        assert!(post(&mut h.app, &setup, &Part::Rest).is_none());
        let rest = programs(&h)[1].clone();
        assert_eq!(rest.folder.as_deref(), Some(&*folder.to_string_lossy()));
        wait_for_post(&mut h, &rest.id, None);
        assert_eq!(programs_in(&folder), ["OP50.nc", "OP50T1.nc"]);
        assert_eq!((programs(&h)[0].last_post.clone(), std::fs::read(folder.join("OP50.nc")).unwrap()), first);
        assert_eq!(programs(&h)[1].last_post.as_ref().map(|l| l.name.clone()).as_deref(), Some("OP50T1"));
        // One saved without the folder, by a build before this, goes there too.
        h.app.run("cam.program.delete", json!({"program": rest.id})).unwrap();
        let left = h.app.run("cam.program.create", json!({"setup": setup, "operations": [ops(&h)[1]], "try_as": "T", "try_to": "part"})).unwrap();
        let left = left["program"].as_str().unwrap().to_string();
        crate::manufacture_actions::post_program(&mut h.app, &left, None);
        wait_for_post(&mut h, &left, None);
        assert_eq!(programs_in(&folder), ["OP50.nc", "OP50T1.nc", "OP50T2.nc"]);
    }
}

/// Before anything is posted with no job no folder is known, and the item says so in its hover.
#[test]
fn a_toolpath_that_cannot_be_posted_by_itself_says_why() {
    let (mut h, setup) = in_a_jobs_folder();
    h.app.run("cam.job.set", json!({})).unwrap();
    let (ctx, ops) = (h.ctx.clone(), ops(&h));
    let only = only_item(&mut h.app, &ctx, &setup, &ops[1..]);
    assert!(!only.enabled && only.tip.is_some_and(|t| t.contains("folder")));
}

/// For a program with no folder picked, Save As starts where the first program went, never with its name,
/// and that file picked by hand is written over only when a person says so.
#[test]
fn save_as_never_offers_a_program_posted_before_and_asks_when_it_is_picked() {
    let (mut h, setup, folder) = posted_with_no_job(false);
    let ops = ops(&h);
    let first = std::fs::read(folder.join("OP50.nc")).unwrap();
    let more = h.app.run("cam.program.create", json!({"setup": setup, "operations": [ops[1]]})).unwrap()["program"].as_str().unwrap().to_string();
    let opened = answer_save_as(&mut h, folder.join("OP50.nc"));
    let asks = |h: &mut Harness| wait_for(h, "the question", &|h| h.app.manufacture_actions.blocked.is_some());
    crate::manufacture_actions::post_program(&mut h.app, &more, None);
    asks(&mut h);
    assert_eq!(*opened.borrow(), [folder.join("OP50T1.nc").to_string_lossy()]);
    assert_eq!((std::fs::read(folder.join("OP50.nc")).unwrap(), programs(&h)[1].last_post.is_none()), (first.clone(), true));
    // Somewhere else: it asks where once more, and goes there.
    let _ = answer_save_as(&mut h, folder.join("OP50T1.nc"));
    click(&mut h, "cam:nc-elsewhere");
    wait_for_post(&mut h, &more, None);
    assert_eq!(
        (programs_in(&folder), std::fs::read(folder.join("OP50.nc")).unwrap()),
        (vec!["OP50.nc".to_string(), "OP50T1.nc".into()], first.clone())
    );
    // Written over when asked to, with the one that was there kept in the archive.
    let whole = h.app.run("cam.program.create", json!({"setup": setup})).unwrap()["program"].as_str().unwrap().to_string();
    let _ = answer_save_as(&mut h, folder.join("OP50.nc"));
    crate::manufacture_actions::post_program(&mut h.app, &whole, None);
    asks(&mut h);
    click(&mut h, "cam:nc-replace");
    wait_for_post(&mut h, &whole, None);
    assert_ne!(std::fs::read(folder.join("OP50.nc")).unwrap(), first);
    let archive = std::fs::read_dir(folder.join("Archive G-code")).unwrap().map(|f| std::fs::read(f.unwrap().path()).unwrap_or_default());
    assert!(archive.into_iter().any(|f| f == first), "the one that was there is kept");
    assert!(h.app.manufacture_actions.blocked.is_none());
    let kept = programs(&h)[2].last_post.clone().unwrap();
    assert_eq!(kept.files[0], folder.join("OP50.nc").to_string_lossy());
}

/// A run stopped partway: the setup goes on from the toolpath picked, in a file that says so.
#[test]
fn a_stopped_part_goes_on_from_the_toolpath_picked() {
    let (mut h, setup) = in_a_jobs_folder();
    let ops = ops(&h);
    let ctx = h.ctx.clone();
    let machine = h.dir.join("CNC");
    std::fs::create_dir_all(&machine).unwrap();
    h.app.preferences.cam_machine_folders.insert("haas-vf-2ss".into(), machine.to_string_lossy().into_owned());
    // From the first one it is the whole setup, which has its own way; a line typed by hand above
    // it cuts nothing.
    assert!(from_item(&mut h.app, &ctx, &setup, &ops[0]).is_none());
    assert!(from_item(&mut h.app, &ctx, &setup, &ops[1]).unwrap().enabled);
    let kept = h.app.session.doc.manufacture.setups[0].operations[0].kind.clone();
    let first = |h: &mut Harness, kind| std::sync::Arc::make_mut(&mut h.app.session.doc_mut().manufacture).setups[0].operations[0].kind = kind;
    first(&mut h, serde_json::from_value(json!({"kind": "three_axis", "strategy": "manual_nc", "action": "stop", "text": "check"})).unwrap());
    assert!(from_item(&mut h.app, &ctx, &setup, &ops[1]).is_none());
    first(&mut h, kept);
    assert!(post(&mut h.app, &setup, &Part::From(ops[1].clone())).is_none());
    let made = programs(&h)[0].clone();
    assert!(made.restart && made.operations.as_deref() == Some(&ops[1..]) && made.try_as.is_some(), "{made:?}");
    wait_for_post(&mut h, &made.id, None);
    let row = solidcraft_engine::cmd::manufacture_nc_program::program_rows(&h.app.session)[0].clone();
    assert!(row.run_first.is_empty(), "{row:?}");
    // Picked once more it is the same one, and the same toolpaths posted by themselves are another.
    assert_eq!(save(&mut h.app, &setup, &Part::From(ops[1].clone())).unwrap(), made.id);
    let alone = save(&mut h.app, &setup, &Part::Only(ops[1..].to_vec())).unwrap();
    assert!(alone != made.id && !programs(&h).iter().find(|p| p.id == alone).unwrap().restart);
}

/// A setup that finishes one vise before the next can't be gone on with: the menu says why.
#[test]
fn a_setup_cut_vise_by_vise_says_why_it_cant_go_on_partway() {
    use solidcraft_engine::doc::manufacture::model::{Frame, RunOn, RunOrder, WorkOffset};
    let (mut h, setup) = in_a_jobs_folder();
    let from = ops(&h)[1].clone();
    let ctx = h.ctx.clone();
    let root = h.dir.join("vises");
    std::fs::create_dir_all(&root).unwrap();
    crate::manufacture_workholding::tests::library_with_a_vise(&root);
    h.app.preferences.cam_fixture_library = root.to_string_lossy().into_owned();
    let mut f = crate::manufacture_workholding::WorkholdingFields::default();
    crate::manufacture_workholding::refresh(&mut h.app, &mut f);
    f.uses.push(crate::manufacture_workholding::fresh_use(&h.app.session.doc, &f.library[0].clone(), &f));
    let held = crate::manufacture_workholding::workholding_param(&h.app.session.doc, &f).unwrap().unwrap();
    h.app.run("cam.setup.update", serde_json::json!({"setup": setup, "workholding": held})).unwrap();
    let mut first = h.app.session.doc.manufacture.setups[0].workholding[0].clone();
    first.offset = Some(WorkOffset::G54);
    let mut second = first.clone();
    (second.id, second.offset) = ("vise-2".into(), Some(WorkOffset::Standard { number: 55 }));
    second.at = Some(Frame { origin: [200.0, 0.0, -80.0], ..Frame::IDENTITY });
    let order = |h: &mut Harness, order: RunOrder| {
        let su = &mut std::sync::Arc::make_mut(&mut h.app.session.doc_mut().manufacture).setups[0];
        su.workholding = vec![first.clone(), second.clone()];
        su.run_on = vec![RunOn { use_id: "vise-2".into(), offset_place: None }];
        su.run_order = order;
        assert_eq!(su.runs().len(), 2, "{:?}", su.run_findings());
    };
    order(&mut h, RunOrder::ByPart);
    let item = from_item(&mut h.app, &ctx, &setup, &from).unwrap();
    assert!(!item.enabled && item.tip.as_deref() == Some(&*tr!("ui.cam.nc.post_from_by_part")), "{:?}", item.tip);
    order(&mut h, RunOrder::ByTool);
    assert!(from_item(&mut h.app, &ctx, &setup, &from).unwrap().enabled);
}
