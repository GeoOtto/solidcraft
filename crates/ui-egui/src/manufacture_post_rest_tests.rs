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
