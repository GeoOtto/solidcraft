use super::super::manufacture_output::tests::{face, refused, run, scratch, second_setup, session_with_setup, with_machine};
use super::*;

/// The design's job, filed in the G-code folder of a made-up part.
fn job_folder(s: &mut Session, name: &str) -> std::path::PathBuf {
    let gcode = scratch(name).join("700001").join("G-Code");
    std::fs::create_dir_all(&gcode).unwrap();
    run(s, "cam.job.set", json!({"op": 50, "sheet_folder": gcode.to_string_lossy()}));
    gcode
}

/// The state of the design's only, or first, saved program.
fn state(s: &Session) -> ProgramState {
    states(s)[0]
}

fn states(s: &Session) -> Vec<ProgramState> {
    program_rows(s).iter().map(|r| r.state).collect()
}

/// Posts saved program `program` of `setup` (none: all of the setup) and keeps what came of it.
fn post(s: &mut Session, setup: &str, program: Option<&str>) -> Value {
    let mut p = json!({ "setup": setup });
    if let Some(id) = program {
        p["program"] = json!(id);
    }
    let r = run(s, "cam.post", p.clone());
    p["posted"] = r["posted"].clone();
    run(s, "cam.program.posted", p);
    r
}

fn file_of(r: &Value) -> String {
    std::path::Path::new(r["program"].as_str().unwrap()).file_name().unwrap().to_string_lossy().into_owned()
}

#[test]
fn the_first_post_of_a_setup_keeps_its_program_and_a_change_after_it_is_told() {
    let (mut s, setup, op) = session_with_setup("OP50");
    with_machine(&mut s, &setup);
    let gcode = job_folder(&mut s, "nc-first");
    assert!(states(&s).is_empty());
    let r = post(&mut s, &setup, None);
    let saved = s.doc.manufacture.nc_programs.clone();
    assert_eq!((saved.len(), saved[0].setup.as_str(), saved[0].operations.clone()), (1, setup.as_str(), Some(vec![op.clone()])));
    let last = saved[0].last_post.clone().unwrap();
    assert_eq!((last.name.as_str(), last.number), ("700001_OP50", 5001));
    assert_eq!(last.files[0], r["program"].as_str().unwrap());
    assert!(last.files[1].ends_with(".sheet.json") && last.runs.is_some_and(|t| t > 0.0) && last.left_out.is_empty(), "{last:?}");
    assert!(!last.unchecked && last.alerts.iter().any(|a| a.contains("no part body")), "{last:?}");
    assert_eq!(state(&s), ProgramState::Posted);
    let shown = program_rows(&s)[0].clone();
    assert_eq!((shown.name.as_deref(), shown.number), (Some("700001_OP50"), 5001));
    assert_eq!(shown.folder.as_deref(), r["folder"].as_str());
    // Posted again it is the same one, and it is saved and read back with the design.
    let id = saved[0].id.clone();
    post(&mut s, &setup, Some(&id));
    assert_eq!((s.doc.manufacture.nc_programs.len(), state(&s)), (1, ProgramState::Posted));
    let json = serde_json::to_string(&*s.doc.manufacture).unwrap();
    assert_eq!(serde_json::from_str::<Manufacture>(&json).unwrap().nc_programs, s.doc.manufacture.nc_programs);
    // A feed is only in the program, not in the way the tool goes: it is a change all the same.
    run(&mut s, "cam.operation.update", json!({"operation": op, "cutting_feed": 1234.0}));
    assert_eq!(state(&s), ProgramState::Changed);
    post(&mut s, &setup, Some(&id));
    assert_eq!(state(&s), ProgramState::Posted);
    // A new name for the setup that gives the program the same name changes nothing in it.
    run(&mut s, "cam.setup.update", json!({"setup": setup, "name": "OP50-1"}));
    assert_eq!(state(&s), ProgramState::Posted);
    run(&mut s, "cam.setup.update", json!({"setup": setup, "name": "OP50-1B"}));
    assert_eq!(state(&s), ProgramState::Changed);
    // The setup deleted, its program goes with it.
    run(&mut s, "cam.setup.delete", json!({"setup": setup}));
    assert!(s.doc.manufacture.nc_programs.is_empty());
    let _ = std::fs::remove_dir_all(gcode.parent().unwrap().parent().unwrap());
}

/// The file may be running while the rest is programmed: a toolpath made later never joins it by
/// itself, whichever way it comes into the setup.
#[test]
fn a_posted_program_keeps_the_toolpaths_it_was_posted_with() {
    let (mut s, setup, op) = session_with_setup("OP50");
    with_machine(&mut s, &setup);
    let gcode = job_folder(&mut s, "nc-keeps");
    let made = |s: &mut Session, setup: &str| {
        let p = json!({"setup": setup, "tool": "em10", "name": "Later", "kind": face(),
            "spindle_rpm": 8000.0, "cutting_feed": 1000.0, "plunge_feed": 300.0});
        run(s, "cam.operation.create", p)["operation"].as_str().unwrap().to_string()
    };
    let its = |s: &Session| s.doc.manufacture.nc_programs[0].operations.clone();
    // Until it is posted it takes all of them, also those made later.
    let id = run(&mut s, "cam.program.create", json!({"setup": setup}))["program"].as_str().unwrap().to_string();
    let second = made(&mut s, &setup);
    assert_eq!(its(&s), None);
    // One made while the program was being written is not in the file.
    let mut p = json!({"setup": setup, "program": id});
    let r = run(&mut s, "cam.post", p.clone());
    let third = made(&mut s, &setup);
    (p["posted"], p["toolpaths"]) = (r["posted"].clone(), r["toolpaths"].clone());
    run(&mut s, "cam.program.posted", p);
    let posted = Some(vec![op.clone(), second.clone()]);
    assert_eq!((its(&s), state(&s)), (posted.clone(), ProgramState::Posted));
    // One posted by an older version was saved as taking all of them.
    for add in ["create", "move"] {
        let now: Vec<String> = s.doc.manufacture.setup(&setup).unwrap().operations.iter().map(|o| o.id.clone()).collect();
        manufacture(&mut s).nc_programs[0].operations = None;
        match add {
            "create" => drop(made(&mut s, &setup)),
            _ => {
                let other = second_setup(&mut s, &setup, "OP60");
                let there = s.doc.manufacture.setup(&other).unwrap().operations.first().map(|o| o.id.clone());
                let there = there.unwrap_or_else(|| made(&mut s, &other));
                run(&mut s, "cam.operation.move", json!({"operation": there, "setup": setup}));
            }
        }
        assert_eq!(its(&s), Some(now.clone()), "{add}");
        assert_eq!(s.doc.manufacture.setup(&setup).unwrap().operations.len(), now.len() + 1, "{add}");
    }
    // Ticked, it goes in; moved about inside the setup, nothing changes.
    run(&mut s, "cam.program.update", json!({"program": id, "operations": [op, second, third]}));
    assert_eq!((its(&s), state(&s)), (Some(vec![op.clone(), second, third]), ProgramState::Changed));
    manufacture(&mut s).nc_programs[0].operations = None;
    run(&mut s, "cam.operation.move", json!({"operation": op}));
    assert_eq!(its(&s), None);
    let _ = std::fs::remove_dir_all(gcode.parent().unwrap().parent().unwrap());
}

#[test]
fn a_copy_posts_its_own_toolpaths_under_the_next_stage_and_number() {
    let (mut s, setup, op) = session_with_setup("OP50");
    with_machine(&mut s, &setup);
    let gcode = job_folder(&mut s, "nc-copy");
    let second = run(
        &mut s,
        "cam.operation.create",
        json!({"setup": setup, "tool": "em10", "name": "Finish", "kind": face(),
        "spindle_rpm": 8000.0, "cutting_feed": 1000.0, "plunge_feed": 300.0}),
    )["operation"]
        .as_str()
        .unwrap()
        .to_string();
    let first = run(&mut s, "cam.program.create", json!({"setup": setup}))["program"].as_str().unwrap().to_string();
    let copy = run(&mut s, "cam.program.copy", json!({"program": first}))["program"].as_str().unwrap().to_string();
    assert_eq!(states(&s).as_slice(), [ProgramState::NotPosted; 2]);
    run(&mut s, "cam.program.update", json!({"program": first, "operations": [op]}));
    run(&mut s, "cam.program.update", json!({"program": copy, "operations": [second]}));
    let (a, b) = (post(&mut s, &setup, Some(&first)), post(&mut s, &setup, Some(&copy)));
    assert_eq!((file_of(&a).as_str(), file_of(&b).as_str()), ("700001_OP50.nc", "700001_OP50-2.nc"));
    let numbers: Vec<u32> = s.doc.manufacture.nc_programs.iter().map(|p| p.last_post.as_ref().unwrap().number).collect();
    assert_eq!(numbers, [5001, 5002]);
    let text = |r: &Value| std::fs::read_to_string(r["program"].as_str().unwrap()).unwrap();
    assert!(text(&a).contains("O05001") && !text(&a).contains("FINISH") && text(&b).contains("O05002"), "{}", text(&b));
    assert!(a["alerts"].as_array().unwrap().iter().all(|x| !x.as_str().unwrap().contains("same program name")), "{a}");
    // Another setup of the op never takes the copy's number, and one more copy takes neither's.
    let other = second_setup(&mut s, &setup, "OP50-3");
    let third = run(&mut s, "cam.program.copy", json!({"program": copy}))["program"].as_str().unwrap().to_string();
    assert_eq!(s.doc.manufacture.nc_programs.iter().find(|p| p.id == third).unwrap().stage, Some(4));
    let of = |s: &Session, id: &str, p: Option<&str>| {
        let x = s.doc.manufacture.setup(id).unwrap().clone();
        super::super::manufacture_program_names::program_names(s, &x, p, None).unwrap().numbers
    };
    assert_eq!((of(&s, &other, None), of(&s, &setup, Some(&third)), of(&s, &setup, Some(&copy))), (vec![5003], vec![5004], vec![5002]));
    // All ticked again it has them by name, since it was posted; the other program is as it was posted.
    run(&mut s, "cam.program.update", json!({"program": first, "operations": [op, second]}));
    assert_eq!(s.doc.manufacture.nc_programs[0].operations, Some(vec![op.clone(), second.clone()]));
    assert_eq!(states(&s)[..2], [ProgramState::Changed, ProgramState::Posted]);
    let _ = std::fs::remove_dir_all(gcode.parent().unwrap().parent().unwrap());
}

/// An op's folder can be named with the part first, and the one there already is used: a try there
/// is seen, and the op's programs aren't split over two folders.
#[test]
fn a_program_goes_into_the_op_folder_that_is_there_whichever_name_it_has() {
    let (mut s, setup, _) = session_with_setup("OP50");
    with_machine(&mut s, &setup);
    let gcode = job_folder(&mut s, "nc-op-folder");
    let own = gcode.join("700001_OP50");
    std::fs::create_dir(&own).unwrap();
    std::fs::write(own.join("700001_OP50-1AR1.nc"), "%\nO05001 (700001_OP50-1AR1)\n%\n").unwrap();
    let shown = |p: ProgramRow| p.folder;
    let folder = Some(own.to_string_lossy().into_owned());
    assert_eq!(shown(first_program(&s, &setup)), folder);
    let r = post(&mut s, &setup, None);
    assert_eq!(r["folder"].as_str(), folder.as_deref(), "{r}");
    assert!(own.join("700001_OP50.nc").is_file() && !gcode.join("OP50").exists());
    assert_eq!(shown(program_rows(&s)[0].clone()), folder);
    // One with that folder typed goes to the same place, so the same name there is said.
    let first = json!(program_rows(&s)[0].id);
    let typed = run(&mut s, "cam.program.copy", json!({"program": first}))["program"].clone();
    run(&mut s, "cam.program.update", json!({"program": typed, "name": "rough", "folder": folder}));
    run(&mut s, "cam.program.update", json!({"program": first, "name": "Rough"}));
    let r = run(&mut s, "cam.post", json!({"setup": setup, "program": first, "skip_checks": true, "found": []}));
    assert!(r["alerts"].to_string().contains("another NC program is named Rough too"), "{r}");
    run(&mut s, "cam.program.update", json!({"program": first, "name": ""}));
    // With both there, the one a new folder is made as.
    std::fs::create_dir(gcode.join("OP50")).unwrap();
    let r = run(&mut s, "cam.post", json!({"setup": setup, "post_as": "try_rough"}));
    let new = gcode.join(&solidcraft_cam_sheet::naming::op_folder_names(&s.cam_job, 50, "OP50")[0]);
    assert_eq!(r["folder"].as_str(), new.to_str(), "{r}");
    let _ = std::fs::remove_dir_all(gcode.parent().unwrap().parent().unwrap());
}

#[test]
fn what_is_typed_for_a_program_is_what_it_posts_with() {
    let (mut s, setup, _) = session_with_setup("OP50");
    with_machine(&mut s, &setup);
    let gcode = job_folder(&mut s, "nc-typed");
    // The form that makes the first one shows what it would post under.
    let first = first_program(&s, &setup);
    assert_eq!((first.name.as_deref(), first.number), (Some("700001_OP50"), 5001));
    assert_eq!(first.folder, Some(gcode.join("OP50").to_string_lossy().into_owned()));
    let id = run(&mut s, "cam.program.create", json!({"setup": setup, "name": "", "number": 1233}))["program"].as_str().unwrap().to_string();
    assert_eq!((s.doc.manufacture.nc_programs[0].name.clone(), s.doc.manufacture.nc_programs[0].number), (None, Some(1233)));
    let other = gcode.parent().unwrap().join("Elsewhere");
    std::fs::create_dir_all(&other).unwrap();
    run(&mut s, "cam.program.update", json!({"program": id, "name": "first article", "number": 1234, "folder": other.to_string_lossy()}));
    let r = post(&mut s, &setup, Some(&id));
    assert_eq!(r["program"], json!(other.join("first article.nc").to_string_lossy()), "{r}");
    let text = std::fs::read_to_string(other.join("first article.nc")).unwrap();
    assert!(text.contains("O01234") && text.to_ascii_lowercase().contains("first article"), "{text}");
    // A name of the standard still takes a try's mark.
    run(&mut s, "cam.program.update", json!({"program": id, "name": "700001_OP50-7C"}));
    let r = run(&mut s, "cam.post", json!({"setup": setup, "program": id, "post_as": "try_rough"}));
    assert_eq!(file_of(&r), "700001_OP50-7CR1.nc");
    // Cleared, they follow the setup again.
    run(&mut s, "cam.program.update", json!({"program": id, "name": "", "number": 0, "folder": ""}));
    let r = post(&mut s, &setup, Some(&id));
    assert_eq!(r["program"], json!(gcode.join("OP50").join("700001_OP50.nc").to_string_lossy()));
    for (what, p) in [
        ("macros", json!({"program": id, "number": 9001})),
        ("no machine", json!({"program": id, "machine": "lathe"})),
        ("name", json!({"program": id, "name": "a/b"})),
        ("at least one", json!({"program": id, "operations": []})),
        ("no toolpath", json!({"program": id, "operations": ["nope"]})),
        ("no NC program", json!({"program": "nope"})),
    ] {
        let why = refused(&mut s, "cam.program.update", p);
        assert!(why.contains(what), "{what}: {why}");
    }
    let why = refused(&mut s, "cam.program.create", json!({"setup": setup, "number": 9001}));
    assert!(why.contains("macros") && s.doc.manufacture.nc_programs.len() == 1, "{why}");
    let why = refused(&mut s, "cam.post", json!({"setup": setup, "program": "nope"}));
    assert!(why.contains("no NC program"), "{why}");
    run(&mut s, "cam.program.delete", json!({"program": id}));
    assert!(s.doc.manufacture.nc_programs.is_empty());
    let _ = std::fs::remove_dir_all(gcode.parent().unwrap().parent().unwrap());
}

/// A program without the setup's angle probe never cuts unturned without a word: it stops for the angle,
/// whether the probe's toolpath is made, was changed since, or can't be made, ticked or not. One that
/// only checks the angle says nothing.
#[test]
fn a_program_without_the_setups_angle_probe_stops_for_the_angle_made_or_not() {
    use super::super::manufacture_toolpath::tests::{face_named, probe_tool};
    let (mut s, setup, below) = session_with_setup("OP50");
    with_machine(&mut s, &setup);
    let gcode = job_folder(&mut s, "nc-angle");
    run(&mut s, "cam.tools.add", json!({"tools": [probe_tool("P")]}));
    let side = face_named(&s, |f| matches!(f, solidcraft_kernel::FaceSurface::Plane { normal, .. } if normal.x > 0.99));
    let end = face_named(&s, |f| matches!(f, solidcraft_kernel::FaceSurface::Plane { normal, .. } if normal.y > 0.99));
    let kind =
        |target: &str, what: &str| json!({"kind": "three_axis", "strategy": "probe", "probe": "angle_x", "target": [target], "angle": {"use": what}});
    let p = json!({"setup": setup, "tool": "P", "name": "Square Up", "kind": kind(&side, "rotate"),
        "spindle_rpm": 0.0, "cutting_feed": 1000.0, "plunge_feed": 300.0});
    let probe = run(&mut s, "cam.operation.create", p)["operation"].as_str().unwrap().to_string();
    run(&mut s, "cam.operation.move", json!({"operation": probe, "setup": setup, "before": below}));
    let id = run(&mut s, "cam.program.create", json!({"setup": setup, "operations": [below]}))["program"].as_str().unwrap().to_string();
    let is_made = |s: &Session| super::super::manufacture_toolpath::statuses(s).made().iter().any(|(of, _)| *of == probe);
    // Whether the program stops where no angle was measured, and the red lines that name the probe.
    let posted = |s: &mut Session, program: Option<&str>| {
        let r = post(s, &setup, program);
        let text = std::fs::read_to_string(r["program"].as_str().unwrap()).unwrap();
        let red = r["alerts"].as_array().unwrap().iter().filter(|a| a.as_str().unwrap().starts_with("Square Up: measures the part's angle")).count();
        (text.contains("#3000=1(PROBE THE ANGLE FIRST)"), red)
    };
    run(&mut s, "cam.operation.generate", json!({"operation": probe}));
    assert!(is_made(&s));
    assert_eq!(posted(&mut s, Some(&id)), (true, 1), "made");
    run(&mut s, "cam.operation.update", json!({"operation": probe, "cutting_feed": 900.0}));
    assert!(!is_made(&s));
    assert_eq!(posted(&mut s, Some(&id)), (true, 1), "out of date");
    // The wall of the other axis: this probe can't measure it.
    run(&mut s, "cam.operation.update", json!({"operation": probe, "kind": kind(&end, "rotate")}));
    assert_eq!(posted(&mut s, Some(&id)), (true, 1), "can't be made");
    run(&mut s, "cam.program.update", json!({"program": id, "operations": [probe, below]}));
    assert_eq!(posted(&mut s, Some(&id)), (true, 1), "ticked, and can't be made");
    run(&mut s, "cam.program.update", json!({"program": id, "operations": [below]}));
    for target in [&side, &end] {
        run(&mut s, "cam.operation.update", json!({"operation": probe, "kind": kind(target, "check_only")}));
        assert_eq!(posted(&mut s, Some(&id)), (false, 0), "only checks the angle");
    }
    // Where no program can say it stops, a red line names the probe.
    run(&mut s, "cam.operation.update", json!({"operation": probe, "kind": kind(&side, "rotate")}));
    let whole = s.doc.manufacture.setup(&setup).unwrap();
    let statuses = super::super::manufacture_toolpath::statuses(&s);
    let cut: Vec<Toolpath> = statuses.made().iter().filter(|(of, _)| *of == below).map(|(_, t)| Toolpath::clone(t)).collect();
    let gone = left_out_above(&s, &setup, None, &cut);
    let red = turns_missing(whole, &gone.unwrap(), &[]);
    assert!(red.len() == 1 && red[0].starts_with("Square Up measures the part's angle"), "{red:?}");
    let _ = std::fs::remove_dir_all(gcode.parent().unwrap().parent().unwrap());
}

/// Posted again to a file, as after opening a design by itself, the program there goes to the
/// archive; what was posted as a try says so, with the design it came from.
#[test]
fn a_program_posted_over_its_last_file_keeps_the_earlier_one() {
    let (mut s, setup, op) = session_with_setup("OP50");
    with_machine(&mut s, &setup);
    let gcode = job_folder(&mut s, "nc-again");
    let first = post(&mut s, &setup, None);
    let path = first["program"].as_str().unwrap().to_string();
    let was = std::fs::read_to_string(&path).unwrap();
    assert_eq!((first["posted"]["keep"].clone(), first["posted"]["design"].clone()), (Value::Null, Value::Null));
    s.path = Some("part.sc".into());
    let tried = run(&mut s, "cam.post", json!({"setup": setup, "post_as": "try_rough"}));
    assert_eq!((tried["posted"]["keep"].clone(), tried["posted"]["design"].clone()), (json!(true), json!("part.sc")));
    run(&mut s, "cam.job.set", json!({}));
    run(&mut s, "cam.operation.update", json!({"operation": op, "cutting_feed": 1234.0}));
    let archived = || {
        let files =
            std::fs::read_dir(gcode.join("Archive G-code")).map(|d| d.filter_map(|f| std::fs::read_to_string(f.unwrap().path()).ok()).collect());
        files.unwrap_or_else(|_| Vec::<String>::new()).contains(&was)
    };
    assert!(!archived());
    let r = run(&mut s, "cam.post", json!({"setup": setup, "path": path, "keep_earlier": true}));
    assert!(archived() && std::fs::read_to_string(&path).unwrap() != was, "{r}");
    let _ = std::fs::remove_dir_all(gcode.parent().unwrap().parent().unwrap());
}

/// The check beside the window is made with the setup's machine, and a number typed for a program
/// may be another setup's: both are said wherever the program goes.
#[test]
fn a_program_for_another_machine_or_with_a_taken_number_says_so() {
    let (mut s, setup, _) = session_with_setup("OP50-1");
    with_machine(&mut s, &setup);
    second_setup(&mut s, &setup, "OP50-2");
    let mut other = s.doc.manufacture.machines[0].clone();
    (other.id, other.name) = ("other".into(), "Other Mill".into());
    std::sync::Arc::make_mut(&mut s.doc_mut().manufacture).machines.push(other);
    let folder = scratch("nc-other-machine");
    let id = run(&mut s, "cam.program.create", json!({"setup": setup}))["program"].as_str().unwrap().to_string();
    let path = folder.join("a.nc").to_string_lossy().into_owned();
    let alerts = |s: &mut Session| {
        run(s, "cam.post", json!({"setup": setup, "program": id, "path": path, "skip_checks": true, "found": []}))["alerts"].to_string()
    };
    let own = alerts(&mut s);
    assert!(!own.contains("spindle and head") && !own.contains("another setup's program number"), "{own}");
    run(&mut s, "cam.program.update", json!({"program": id, "machine": "other", "number": 5002}));
    let now = alerts(&mut s);
    assert!(now.contains("the spindle and head of Other Mill were not checked") && now.contains("another setup's program number"), "{now}");
    // Not once the other setup's program is given another one.
    let theirs = run(&mut s, "cam.program.create", json!({"setup": "second", "number": 5007}))["program"].clone();
    assert!(!alerts(&mut s).contains("another setup's program number"));
    run(&mut s, "cam.program.update", json!({"program": theirs, "number": 0}));
    // So is a name typed twice.
    let copy = run(&mut s, "cam.program.copy", json!({"program": id}))["program"].clone();
    run(&mut s, "cam.program.update", json!({"program": id, "name": "rough"}));
    assert!(!alerts(&mut s).contains("give one of them another name"));
    run(&mut s, "cam.program.update", json!({"program": copy, "name": "Rough"}));
    assert!(alerts(&mut s).contains("another NC program is named rough too"));
    // The same name in another op goes to that op's folder, unless both are given one folder.
    std::sync::Arc::make_mut(&mut s.doc_mut().manufacture).setups[1].name = "OP60".into();
    run(&mut s, "cam.program.update", json!({"program": copy, "name": ""}));
    let far = run(&mut s, "cam.program.create", json!({"setup": "second"}))["program"].clone();
    run(&mut s, "cam.program.update", json!({"program": far, "name": "ROUGH"}));
    assert!(!alerts(&mut s).contains("give one of them another name"));
    for p in [json!(id), far] {
        run(&mut s, "cam.program.update", json!({"program": p, "folder": folder.to_string_lossy()}));
    }
    assert!(alerts(&mut s).contains("another NC program is named rough too"));
    let _ = std::fs::remove_dir_all(folder);
}
