use serde_json::json;

use super::*;
use crate::manufacture_window::Form;
use crate::scenario::Harness;

/// An empty folder of this test's own.
fn temp(tag: &str) -> std::path::PathBuf {
    let dir = solidcraft_engine::io::vfs::temp_dir().join(format!("sc-machines-list-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn harness(dir: &std::path::Path) -> Harness {
    let mut h = Harness::new();
    h.app.home.open = false;
    h.app.preferences.cam_machine_library = dir.to_string_lossy().into_owned();
    h.app.start("cam.program");
    h.frames(2);
    h
}

/// Frames until the folder was looked at.
fn read(h: &mut Harness) {
    for _ in 0..500 {
        h.frames(1);
        if h.app.session.cam_machines.is_some() && !shelf::shelf(&h.ctx).reading() {
            h.frames(2);
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    panic!("the machine folder was not read");
}

fn form(h: &mut Harness) -> Option<&mut MachinesForm> {
    match h.app.manufacture.as_mut()?.form.as_mut()? {
        Form::Machines(f) => Some(f),
        _ => None,
    }
}

fn edit(h: &mut Harness) -> &mut Edit {
    form(h).and_then(|f| f.edit.as_deref_mut()).expect("a machine is open")
}

fn listed(h: &Harness, name: &str) -> Option<Listed> {
    list(&h.app).machines.iter().find(|l| l.machine.name == name).cloned()
}

fn press(h: &mut Harness, label: &str) {
    h.step(&json!({"widget": label})).unwrap_or_else(|e| panic!("{label}: {e}"));
    h.frames(2);
}

#[test]
fn a_machine_is_added_in_the_library_then_proved_removed_and_put_back() {
    let dir = temp("add");
    let mut h = harness(&dir);
    h.app.start("cam.machines.library");
    read(&mut h);
    assert!(listed(&h, "Second mill").is_none());
    press(&mut h, tr!("ui.cam.machine_add"));
    edit(&mut h).name = "Second mill".into();
    edit(&mut h).travel.as_mut().expect("the one it starts from has travels")[0].text = "50 in".into();
    press(&mut h, tr!("ui.cam.fixlib_save"));
    let l = listed(&h, "Second mill").expect("it is in the list");
    assert!(l.added() && unproved(&l));
    assert!((l.machine.travel('X').unwrap() - 1270.0).abs() < 1e-9);
    // What nobody typed over is the first machine's, to the last digit.
    let first = list(&h.app).machines[0].machine.clone();
    assert_eq!((l.machine.travel('Y'), l.machine.max_feed, l.machine.rapid_feed), (first.travel('Y'), first.max_feed, first.rapid_feed));
    assert!(dir.join("machines.json").is_file());
    assert!(form(&mut h).is_some_and(|f| f.edit.is_none() && f.made.is_none()), "the list is back");

    let (ctx, folder) = (h.ctx.clone(), dir.to_string_lossy().into_owned());
    let mut f = form(&mut h).expect("open").clone();
    picked(&mut h.app, &ctx, &mut f, &folder, (0, &l), "proved");
    let l = listed(&h, "Second mill").unwrap();
    assert!(!unproved(&l), "{:?}", f.note);
    remove(&mut h.app, &ctx, &mut f, &folder, &l);
    assert!(listed(&h, "Second mill").is_none(), "{:?}", f.note);
    let (id, name, entry) = f.undo.clone().expect("it can be put back");
    assert_eq!(name, "Second mill");
    restore(&mut h.app, &ctx, &mut f, &folder, &id, entry);
    assert!(listed(&h, "Second mill").is_some_and(|l| !unproved(&l)), "{:?}", f.note);
}

#[test]
fn a_copied_machine_starts_with_no_tool_library_and_keeps_the_one_picked() {
    let doc = Document::default();
    let machines = shop_machines().into_iter().take(2);
    let [first, second]: [Listed; 2] = machines
        .map(|mut machine| {
            machine.tool_library = Some("Its own tools".into());
            Listed { based_on: machine.id.clone(), machine, entry: None }
        })
        .collect::<Vec<_>>()
        .try_into()
        .unwrap();
    assert_eq!(Edit::of(&doc, &first, false, 0).library.as_deref(), Some("Its own tools"));
    let mut e = Edit { name: "New mill".into(), ..Edit::of(&doc, &first, true, 0) };
    assert_eq!((&e.library, e.machine(&doc).unwrap().tool_library), (&None, None));
    e.start_from(&doc, &second, 1);
    assert_eq!((e.library.as_deref(), e.name.as_str(), e.from), (None, "New mill", 1));
    e.library = Some("New mill tools".into());
    e.start_from(&doc, &first, 0);
    assert_eq!(e.machine(&doc).unwrap().tool_library.as_deref(), Some("New mill tools"));
}

#[test]
fn a_missing_name_is_said_until_there_is_one() {
    let dir = temp("name");
    let mut h = harness(&dir);
    h.app.start("cam.machines.library");
    read(&mut h);
    press(&mut h, tr!("ui.cam.machine_add"));
    press(&mut h, tr!("ui.cam.fixlib_save"));
    let said = |h: &Harness| h.widget(tr!("ui.cam.machlib_need_name")).is_some();
    assert!(edit(&mut h).unread && said(&h));
    edit(&mut h).name = "S".into();
    h.frames(2);
    assert!(!edit(&mut h).unread && !said(&h));
    assert!(!dir.join("machines.json").exists(), "typing a name saves nothing");
}

#[test]
fn add_a_machine_from_a_setup_gives_the_waiting_setup_the_new_machine() {
    let dir = temp("setup");
    let mut h = harness(&dir);
    h.app.session.execute("solid.box", &json!({"length": 40, "width": 30, "height": 20})).unwrap();
    read(&mut h);
    h.app.start("cam.setup.create");
    h.frames(2);
    let setup = |h: &mut Harness| match h.app.manufacture.as_mut().unwrap().form.as_mut() {
        Some(Form::Setup(f)) => Some((**f).clone()),
        _ => None,
    };
    let form_of = setup(&mut h).expect("New Setup is open");
    assert_eq!(form_of.machine.as_deref(), Some(""));
    if let Some(Form::Setup(f)) = h.app.manufacture.as_mut().unwrap().form.as_mut() {
        f.op_number = "70".into();
        f.list.add = true;
    }
    h.frames(3);
    assert!(edit(&mut h).is_new());
    edit(&mut h).name = "Second mill".into();
    press(&mut h, tr!("ui.cam.fixlib_save"));
    let back = setup(&mut h).expect("the setup is back");
    assert_eq!((back.op_number.as_str(), back.machine.as_deref()), ("70", Some("second-mill")));
    assert!(back.machines.iter().any(|(id, name)| id == "second-mill" && name == "Second mill"));

    // Cancel gives the setup back as it was, and nothing opens again by itself.
    if let Some(Form::Setup(f)) = h.app.manufacture.as_mut().unwrap().form.as_mut() {
        f.list.add = true;
    }
    h.frames(3);
    press(&mut h, tr!("ui.cam.fixlib_cancel"));
    h.frames(3);
    assert_eq!(setup(&mut h).expect("the setup is back").machine.as_deref(), Some("second-mill"));
}

#[test]
fn a_tool_library_is_made_from_the_machine_form() {
    let (dir, tools) = (temp("tools-of"), temp("tools"));
    let mut h = harness(&dir);
    h.app.preferences.cam_tool_library = tools.to_string_lossy().into_owned();
    h.app.start("cam.machines.library");
    read(&mut h);
    let l = list(&h.app).machines[0].clone();
    let e = Edit { new_library: Some("New mill tools".into()), ..Edit::of(&h.app.session.doc, &l, false, 0) };
    form(&mut h).unwrap().edit = Some(Box::new(e));
    h.frames(2);
    press(&mut h, tr!("ui.cam.machlib_make_library"));
    assert!(tools.join("New mill tools.json").is_file());
    assert_eq!(edit(&mut h).library.as_deref(), Some("New mill tools"));
    press(&mut h, tr!("ui.cam.fixlib_save"));
    assert_eq!(listed(&h, &l.machine.name).unwrap().machine.tool_library.as_deref(), Some("New mill tools"));
}

#[test]
fn a_row_that_does_not_read_is_named_and_nothing_is_saved() {
    let _words = Harness::new();
    let doc = Document::default();
    let list = ShopList::built_in();
    let mut e = Edit::of(&doc, &list.machines[0], true, 0);
    assert_eq!(e.machine(&doc).unwrap_err(), tr!("ui.cam.machlib_need_name"));
    e.name = "Second mill".into();
    assert!(e.machine(&doc).is_ok());
    e.rpm.text = "fast".into();
    assert!(e.machine(&doc).unwrap_err().contains(tr!("ui.cam.machlib_top_rpm")));
    e.rpm.text = "0".into();
    assert!(e.machine(&doc).is_err());
}

#[test]
fn a_machines_line_says_its_travels_and_what_turns() {
    let _words = Harness::new();
    let doc = Document { units: "in".into(), ..Document::default() };
    let of = |id: &str| detail(&doc, &shop_machines().into_iter().find(|m| m.id == id).unwrap());
    assert!(of("haas-umc-750").ends_with("in, B and C"), "{}", of("haas-umc-750"));
    assert_eq!(of("mazak-vc-ez-16x"), "27.8 × 16.1 × 16.1 in, B and C");
    assert!(of("haas-vf-2ss").ends_with("12,000 rpm"), "{}", of("haas-vf-2ss"));
    assert_eq!((grouped(950.0), grouped(8100.0), grouped(1_234_567.0)), ("950".into(), "8,100".into(), "1,234,567".into()));
}
