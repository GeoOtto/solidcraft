use serde_json::json;

use super::*;
use crate::manufacture_nc_program::tests::{click, form, in_a_jobs_folder, programs, wait_for_post};
use crate::manufacture_window::tests::wait_for;
use crate::scenario::Harness;

/// The files in the made-up machine's folder.
fn at_machine(h: &Harness) -> Vec<String> {
    let mut names: Vec<String> =
        std::fs::read_dir(folder(h)).into_iter().flatten().filter_map(|f| Some(f.ok()?.file_name().to_string_lossy().into_owned())).collect();
    names.sort();
    names
}

fn folder(h: &Harness) -> std::path::PathBuf {
    h.dir.join("CNC").join("MILL")
}

fn said(h: &Harness) -> Option<String> {
    h.app.manufacture.as_ref().and_then(|w| w.error.clone())
}

/// Whether the button with `handle` is drawn now.
fn drawn(h: &mut Harness, handle: &str) -> bool {
    crate::scenario::clear_handles();
    h.frames(2);
    crate::scenario::handle_at(handle).is_some()
}

fn wait_blocked(h: &mut Harness) -> Why {
    wait_for(h, "the answer", &|h| h.app.manufacture_actions.running.is_none() && h.app.manufacture_actions.blocked.is_some());
    h.app.manufacture_actions.blocked.clone().unwrap().1
}

/// George, 2026-12-27: a try goes to the machine's folder. It is picked once, at the first post.
#[test]
fn the_machines_folder_is_picked_once_and_its_files_are_never_written_over_by_themselves() {
    let (mut h, setup) = in_a_jobs_folder();
    std::fs::create_dir_all(folder(&h)).unwrap();
    let answer = folder(&h).to_string_lossy().into_owned();
    h.app.services.pick_folder = Some(Box::new(move |_: &str| Box::pin(std::future::ready(Some(answer.clone())))));
    click(&mut h, "cam:post");
    click(&mut h, "cam:form-first");
    assert_eq!((form(&h).is_some(), said(&h).as_deref()), (true, Some("Pick the Haas VF-2SS folder")), "it has to know where");
    click(&mut h, "cam:nc-first-folder");
    wait_for(&mut h, "the folder", &|h| h.app.preferences.cam_machine_folders.contains_key("haas-vf-2ss"));
    assert!(!drawn(&mut h, "cam:nc-first-folder"), "it is known now");
    click(&mut h, "cam:form-first");
    assert!(form(&h).is_none(), "{:?}", said(&h));
    let id = programs(&h)[0].id.clone();
    wait_for_post(&mut h, &id, None);
    let first = programs(&h)[0].clone();
    assert_eq!((at_machine(&h), first.try_to, first.proven_to), (vec!["TEST-1_OP50.nc".into()], Some(PostTo::Machine), Some(PostTo::Part)));
    let last = first.last_post.clone().unwrap();
    assert_eq!(last.at_machine.len(), 1, "{last:?}");
    assert!(last.files.last().is_some_and(|f| f.contains("G-Code")), "the sheet stays with the part: {last:?}");

    // Posted again it may be running: nothing is written until a person says so.
    let before = std::fs::read(folder(&h).join("TEST-1_OP50.nc")).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(1100));
    click(&mut h, "cam:post");
    let why = wait_blocked(&mut h);
    assert_eq!(why, Why::There { name: "TEST-1_OP50".into(), next: None });
    // (The check of the first post may end meanwhile, and what it says is kept with that post.)
    let still = programs(&h)[0].last_post.clone().unwrap();
    assert_eq!((still.at, still.files, h.app.manufacture_actions.last.is_none()), (last.at.clone(), last.files.clone(), true));
    assert_eq!(std::fs::read(folder(&h).join("TEST-1_OP50.nc")).unwrap(), before);
    assert!(!drawn(&mut h, "cam:nc-next"));
    // The line over it that says the stock is worked out goes away by itself: the button stays put.
    let mut before = None;
    for _ in 0..600 {
        crate::scenario::clear_handles();
        h.frames(1);
        let now = (crate::manufacture_stock_view::status(&h.ctx).is_some(), crate::scenario::handle_at("cam:nc-replace"));
        if let Some((true, at)) = before
            && !now.0
        {
            assert_eq!(now.1, at, "a line over it went away");
        }
        before = Some(now);
        if !now.0 {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    click(&mut h, "cam:nc-replace");
    wait_for_post(&mut h, &id, Some(&last.at));
    assert!(h.app.manufacture_actions.blocked.is_none());

    // A try whose name is taken there: the next number is one press.
    std::fs::write(folder(&h).join("TEST-1_OP50R1.nc"), "%\nO05001 (theirs)\n%\n").unwrap();
    let at = programs(&h)[0].last_post.clone().unwrap().at;
    std::thread::sleep(std::time::Duration::from_millis(1100));
    crate::manufacture_actions::post_program(&mut h.app, &id, Some("try_rough"));
    let why = wait_blocked(&mut h);
    assert_eq!(why, Why::There { name: "TEST-1_OP50R1".into(), next: Some(("TEST-1_OP50R2".into(), 2)) });
    click(&mut h, "cam:nc-next");
    wait_for_post(&mut h, &id, Some(&at));
    assert_eq!(at_machine(&h), ["TEST-1_OP50.nc", "TEST-1_OP50R1.nc", "TEST-1_OP50R2.nc"]);
    assert!(std::fs::read_to_string(folder(&h).join("TEST-1_OP50R1.nc")).unwrap().contains("theirs"));
    let _ = setup;
}

/// The machine or the network is off: it is said, nothing looks posted, and it is pressed again or
/// saved somewhere else this once.
#[test]
fn a_machines_folder_out_of_reach_is_said_and_nothing_looks_posted() {
    let (mut h, setup) = in_a_jobs_folder();
    let there = folder(&h).to_string_lossy().into_owned();
    h.app.preferences.cam_machine_folders.insert("haas-vf-2ss".into(), there.clone());
    let op = h.app.session.doc.manufacture.setups[0].operations[0].id.clone();
    let made = h.app.run("cam.program.create", json!({"setup": setup, "operations": [op], "try_as": "R"})).unwrap();
    let id = made["program"].as_str().unwrap().to_string();
    click(&mut h, "cam:post");
    assert_eq!(wait_blocked(&mut h), Why::NotReached);
    assert!(programs(&h)[0].last_post.is_none());
    let stick = h.dir.join("STICK");
    std::fs::create_dir_all(&stick).unwrap();
    let answer = stick.to_string_lossy().into_owned();
    h.app.services.pick_folder = Some(Box::new(move |_: &str| Box::pin(std::future::ready(Some(answer.clone())))));
    click(&mut h, "cam:nc-elsewhere");
    wait_for_post(&mut h, &id, None);
    assert!(stick.join("TEST-1_OP50R1.nc").is_file());
    assert_eq!(folder_of(&h.app, "haas-vf-2ss"), Some(there), "only this once");

    // The other way out, with the machine on again.
    let at = programs(&h)[0].last_post.clone().unwrap().at;
    std::thread::sleep(std::time::Duration::from_millis(1100));
    crate::manufacture_actions::post_program(&mut h.app, &id, None);
    assert_eq!(wait_blocked(&mut h), Why::NotReached);
    std::fs::create_dir_all(folder(&h)).unwrap();
    click(&mut h, "cam:nc-again");
    wait_for_post(&mut h, &id, Some(&at));
    assert_eq!(at_machine(&h), ["TEST-1_OP50R2.nc"]);
}

/// The machine is the setup's, and is changed there. A program saved for another says so.
#[test]
fn the_machine_is_plain_text_and_is_picked_in_the_setup() {
    let (mut h, setup) = in_a_jobs_folder();
    h.app.run("cam.machine.add", json!({"machine": "haas-vf-9"})).unwrap();
    let made = h.app.run("cam.program.create", json!({"setup": setup, "machine": "haas-vf-9", "try_to": "part"})).unwrap();
    let id = made["program"].as_str().unwrap().to_string();
    crate::scenario::clear_handles();
    h.frames(2);
    h.step(&json!({"click": {"handle": format!("cam:nc:{id}")}, "double": true})).unwrap();
    h.frames(2);
    let words = |h: &Harness, words: &str| {
        let mut shown = false;
        for s in &h.shapes {
            crate::test_support::each_shape(&s.shape, &mut |s| shown |= matches!(s, egui::Shape::Text(t) if t.galley.text().contains(words)));
        }
        shown
    };
    assert_eq!(form(&h).and_then(|f| f.machine.clone()).as_deref(), Some("haas-vf-9"), "never switched quietly");
    assert!(words(&h, "saved for another machine"));
    h.app.manufacture.as_mut().unwrap().form = None;
    // With none in the setup the form goes there.
    h.app.run("cam.program.update", json!({"program": id, "machine": ""})).unwrap();
    h.app.run("cam.setup.update", json!({"setup": setup, "machine": ""})).unwrap();
    click(&mut h, "cam:post");
    assert!(form(&h).is_some() && words(&h, "No machine"));
    click(&mut h, "dialog:action:cam_nc_to_setup");
    assert!(matches!(h.app.manufacture.as_ref().and_then(|w| w.form.as_ref()), Some(crate::manufacture_window::Form::Setup(_))));
}

#[test]
fn a_folder_is_shown_by_its_end() {
    assert_eq!(short_path(r"K:\CNC\VF-2SS\"), "CNC › VF-2SS");
    assert_eq!(short_path("/part/G-Code/OP50"), "G-Code › OP50");
    assert_eq!((short_path("CNC").as_str(), short_path("").as_str()), ("CNC", ""));
}

/// A button that moves a line up between the press and the release is still pressed; one dragged off
/// is not, nor one that comes under a press begun beside it. A press left open when the button went
/// away never ends on it later.
#[test]
fn a_button_that_moves_under_the_press_is_still_pressed() {
    use egui::Event::PointerMoved;
    let button = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
    // Each frame: where the button's top is, if it is drawn, and what comes in.
    let run = |frames: &[(Option<f32>, Vec<egui::Event>)]| {
        let ctx = egui::Context::default();
        let mut pressed = 0;
        for (top, events) in frames {
            let mut out = ctx.run_ui(egui::RawInput { events: events.clone(), ..Default::default() }, |ui| {
                let Some(top) = *top else { return };
                if top < 100.0 {
                    ui.label("a line over it");
                }
                let button = ui.put(egui::Rect::from_min_size(egui::pos2(20.0, top), egui::vec2(70.0, 18.0)), egui::Button::new("Replace"));
                pressed += usize::from(pressed_on(ui, &button, "replace"));
            });
            out.textures_delta.clear();
        }
        pressed
    };
    let (on, beside, away) = (egui::pos2(50.0, 109.0), egui::pos2(50.0, 83.0), egui::pos2(300.0, 300.0));
    let (here, up) = (Some(100.0), Some(74.0));
    let ends = |press, release, top| {
        run(&[
            (here, vec![PointerMoved(press)]),
            (here, vec![]),
            (here, vec![button(press, true)]),
            (top, vec![PointerMoved(release)]),
            (top, vec![button(release, false)]),
            (top, vec![]),
        ])
    };
    assert_eq!(ends(on, on, here), 1, "a click, counted once");
    assert_eq!(ends(on, on, up), 1, "it moved, the pointer did not");
    assert_eq!(ends(on, away, up), 0, "dragged off");
    assert_eq!(ends(beside, beside, up), 0, "it came under a press begun beside it");
    let left_open = [(here, vec![PointerMoved(on)]), (here, vec![]), (here, vec![button(on, true)]), (None, vec![])];
    let then = |more: &[(Option<f32>, Vec<egui::Event>)]| run(&[&left_open[..], more].concat());
    let elsewhere = [PointerMoved(away), button(away, true), button(away, false)].map(|e| vec![e]);
    let [moved, press, release] = elsewhere;
    let gone = (None, vec![button(on, false)]);
    let click = |at_press| [gone.clone(), (at_press, moved.clone()), (at_press, press.clone()), (here, release.clone()), (here, vec![])];
    assert_eq!(then(&click(here)), 0, "let go while it was gone, then a click elsewhere");
    assert_eq!(then(&click(None)), 0, "the same, and gone at that press too");
    assert_eq!(then(&[(here, vec![]), (here, vec![button(on, false)]), (here, vec![])]), 0, "back again under a press still held");
    let release_only = [(None, vec![button(on, false)]), (None, press.clone()), (here, vec![]), (here, release.clone()), (here, vec![])];
    assert_eq!(then(&release_only), 0, "drawn again while the next press is held");
}
