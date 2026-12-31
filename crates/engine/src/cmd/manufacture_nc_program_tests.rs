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
    // So is a note to the operator: the toolpath stays as it is, and the program has to go out again.
    run(&mut s, "cam.operation.update", json!({"operation": op, "note": " Check the bore here "}));
    assert_eq!(s.doc.manufacture.setups[0].operations[0].note, "Check the bore here");
    assert!(crate::cmd::manufacture_toolpath::out_of_date_toolpaths(&s).is_empty());
    assert_eq!(state(&s), ProgramState::Changed);
    let r = post(&mut s, &setup, Some(&id));
    let read = |k: &str| std::fs::read_to_string(r[k].as_str().unwrap()).unwrap();
    assert!(read("program").contains("(NOTE: CHECK THE BORE HERE)"), "{}", read("program"));
    assert!(std::fs::read_to_string(&s.doc.manufacture.nc_programs[0].last_post.as_ref().unwrap().files[1]).unwrap().contains("Check the bore here"));
    assert!(s.execute("cam.operation.update", &json!({"operation": op, "note": "x".repeat(301)})).is_err());
    run(&mut s, "cam.operation.update", json!({"operation": op, "note": ""}));
    assert_eq!(state(&s), ProgramState::Changed);
    post(&mut s, &setup, Some(&id));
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
    for add in ["create", "duplicate", "move"] {
        let now: Vec<String> = s.doc.manufacture.setup(&setup).unwrap().operations.iter().map(|o| o.id.clone()).collect();
        manufacture(&mut s).nc_programs[0].operations = None;
        match add {
            "create" => drop(made(&mut s, &setup)),
            "duplicate" => drop(run(&mut s, "cam.operation.duplicate", json!({"operation": third}))),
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

/// George, 2026-12-27: "get one toolpath made, like a large rough, or maybe 2 toolpaths made, post
/// them, set up the part in the machine, run that, and then start programming the rest of it".
#[test]
fn the_rest_of_a_setup_is_posted_as_a_try_that_says_what_runs_first() {
    let (mut s, setup, op) = session_with_setup("OP50");
    with_machine(&mut s, &setup);
    let gcode = job_folder(&mut s, "nc-rest");
    let made = |s: &mut Session, name: &str| {
        let p = json!({"setup": setup, "tool": "em10", "name": name, "kind": face(),
            "spindle_rpm": 8000.0, "cutting_feed": 1000.0, "plunge_feed": 300.0});
        run(s, "cam.operation.create", p)["operation"].as_str().unwrap().to_string()
    };
    let part = |s: &mut Session, letter: &str, ids: &[&String]| {
        let p = json!({"setup": setup, "operations": ids, "try_as": letter});
        run(s, "cam.program.create", p)["program"].as_str().unwrap().to_string()
    };
    let there = |of: &std::path::Path| {
        let mut names: Vec<String> = std::fs::read_dir(of)
            .unwrap()
            .map(|f| f.unwrap())
            .filter(|f| f.path().extension().is_some_and(|e| e == "nc"))
            .map(|f| f.file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    };
    let red = |r: &Value, words: &str| r["alerts"].as_array().unwrap().iter().filter(|a| a.as_str().unwrap().contains(words)).count();
    let rough = part(&mut s, "R", &[&op]);
    assert_eq!(file_of(&post(&mut s, &setup, Some(&rough))), "700001_OP50R1.nc");
    let (second, third) = (made(&mut s, "Finish"), made(&mut s, "Deburr"));
    assert_eq!(states(&s), [ProgramState::Posted], "what is made later is not in it");
    // Posted once more the same rough is the next try, and only that one is run before the rest.
    let again = post(&mut s, &setup, Some(&rough));
    let folder = std::path::PathBuf::from(again["folder"].as_str().unwrap());
    assert_eq!(there(&folder), ["700001_OP50R2.nc"]);
    let rest = part(&mut s, "T", &[&second, &third]);
    let first = |s: &Session, id: &str| program_rows(s).iter().find(|r| r.id == *id).unwrap().run_first.clone();
    assert_eq!((first(&s, &rough).len(), first(&s, &rest)), (0, vec!["OP50R2".to_string()]));
    let r = post(&mut s, &setup, Some(&rest));
    assert_eq!(
        (there(&folder).as_slice(), r["posted"]["number"].as_u64()),
        (["700001_OP50R2.nc".to_string(), "700001_OP50T1.nc".to_string()].as_slice(), Some(5001))
    );
    // The tries of a setup share its O number, which any Haas has from more than one file then.
    let same = |r: &Value| r["warnings"].as_array().unwrap().iter().any(|w| w == "the same O number as OP50R2");
    assert!(same(&r) && !same(&again), "{r}");
    // The operator reads it too, at the top; the rough itself says nothing of the kind.
    let text = |name: &str| std::fs::read_to_string(folder.join(name)).unwrap();
    assert!(text("700001_OP50T1.nc").contains("RUN 700001_OP50R2 FIRST"), "{}", text("700001_OP50T1.nc"));
    assert!(!text("700001_OP50R2.nc").contains("FIRST"));
    assert_eq!((red(&r, "same program name"), red(&r, "another setup's"), red(&r, "OP50R2"), red(&r, "not cut yet")), (0, 0, 0, 0), "{r}");
    // Just the last one, posted before: after the program that has the one above it.
    let one = part(&mut s, "D", &[&third]);
    assert_eq!(first(&s, &one), ["OP50R2", "OP50T1"]);
    // The rough changed since it was posted: what runs after it counts on the new one.
    run(&mut s, "cam.operation.update", json!({"operation": op, "cutting_feed": 1234.0}));
    let r = post(&mut s, &setup, Some(&one));
    assert_eq!((file_of(&r).as_str(), red(&r, "OP50R2 was changed after it was posted"), red(&r, "OP50T1 was")), ("700001_OP50D1.nc", 1, 0), "{r}");
    // One posted by a version that didn't keep what it was made from: said, and not in red.
    let told = |r: &Value| {
        r["warnings"].as_array().unwrap().iter().filter(|w| w.as_str().unwrap().contains("couldn't tell whether OP50T1 is still")).count()
    };
    assert_eq!(told(&r), 0, "{r}");
    let was = manufacture(&mut s)
        .nc_programs
        .iter_mut()
        .find(|p| p.id == rest)
        .and_then(|p| p.last_post.as_mut())
        .map(|l| std::mem::take(&mut l.from))
        .unwrap();
    assert!(!was.is_empty());
    let r = post(&mut s, &setup, Some(&one));
    assert_eq!((told(&r), red(&r, "OP50T1")), (1, 0), "{r}");
    // One above it that no program has is not cut yet, but one that is suppressed is no part of it.
    let fourth = made(&mut s, "Chamfer");
    run(&mut s, "cam.operation.move", json!({"operation": fourth, "setup": setup, "before": third}));
    let r = post(&mut s, &setup, Some(&one));
    assert_eq!(red(&r, "Chamfer stands above this program's toolpaths and is in no posted program: not cut yet"), 1, "{r}");
    run(&mut s, "cam.operation.update", json!({"operation": fourth, "suppressed": true}));
    assert_eq!(red(&post(&mut s, &setup, Some(&one)), "not cut yet"), 0);
    // The whole setup goes beside its parts, which stay until it is proven.
    let whole = run(&mut s, "cam.program.create", json!({"setup": setup}))["program"].as_str().unwrap().to_string();
    let r = post(&mut s, &setup, Some(&whole));
    assert_eq!((file_of(&r).as_str(), red(&r, "still in the folder"), first(&s, &whole).len()), ("700001_OP50.nc", 0, 0), "{r}");
    assert_eq!(there(&folder).len(), 4);
    let refusal = refused(&mut s, "cam.post", json!({"setup": setup, "program": rest, "post_as": "proven"}));
    assert!(refusal.contains("a try of a part"), "{refusal}");
    let mut p = json!({"setup": setup, "program": whole});
    let r = run(&mut s, "cam.post", json!({"setup": setup, "program": whole, "post_as": "proven"}));
    assert_eq!((there(&folder), r["archived"].as_array().map(Vec::len)), (vec!["700001_OP50.nc".to_string()], Some(3)));
    // One that went to another folder too is still there to be run: its row stays.
    let m = manufacture(&mut s);
    let kept = m.nc_programs.iter_mut().find(|p| p.id == one).and_then(|p| p.last_post.as_mut()).unwrap();
    let file = std::path::Path::new(&kept.files[0]).file_name().unwrap();
    kept.files[0] = gcode.join("machine").join(file).to_string_lossy().into_owned();
    (p["posted"], p["archived"]) = (r["posted"].clone(), r["archived"].clone());
    run(&mut s, "cam.program.posted", p);
    let left: Vec<&str> = s.doc.manufacture.nc_programs.iter().map(|p| p.id.as_str()).collect();
    assert_eq!(left, [one.as_str(), whole.as_str()]);
    let _ = std::fs::remove_dir_all(gcode.parent().unwrap().parent().unwrap());
}

/// Every file under `folder`, with when it was written.
fn walk(folder: &std::path::Path) -> Vec<(std::path::PathBuf, std::time::SystemTime)> {
    let mut out = Vec::new();
    for f in std::fs::read_dir(folder).unwrap().map(|f| f.unwrap().path()) {
        if f.is_dir() { out.extend(walk(&f)) } else { out.push((f.clone(), f.metadata().unwrap().modified().unwrap())) }
    }
    out.sort();
    out
}

/// A posted setup of three toolpaths, stopped at the second one: its folder and the toolpaths.
fn stopped_at_the_second(name: &str) -> (Session, String, [String; 3], std::path::PathBuf) {
    let (mut s, setup, first) = session_with_setup("OP50");
    with_machine(&mut s, &setup);
    let gcode = job_folder(&mut s, name);
    let [second, third] = ["Finish", "Deburr"].map(|n| more(&mut s, &setup, n));
    post(&mut s, &setup, None);
    (s, setup, [first, second, third], gcode)
}

fn more(s: &mut Session, setup: &str, name: &str) -> String {
    let p =
        json!({"setup": setup, "tool": "em10", "name": name, "kind": face(), "spindle_rpm": 8000.0, "cutting_feed": 1000.0, "plunge_feed": 300.0});
    run(s, "cam.operation.create", p)["operation"].as_str().unwrap().to_string()
}

fn on_from(s: &mut Session, setup: &str, operations: &[String]) -> String {
    let p = json!({"setup": setup, "operations": operations, "try_as": "T", "restart": true});
    run(s, "cam.program.create", p)["program"].as_str().unwrap().to_string()
}

/// A run stopped partway goes on from a toolpath on: the file says where it starts and what is done,
/// and asks for no program first, not even the one that was stopped.
#[test]
fn a_restart_says_what_is_done_and_runs_nothing_first() {
    let (mut s, setup, ops, gcode) = stopped_at_the_second("nc-restart");
    let id = on_from(&mut s, &setup, &ops[1..]);
    let text = |r: &Value| std::fs::read_to_string(r["program"].as_str().unwrap()).unwrap();
    let t = text(&post(&mut s, &setup, Some(&id)));
    assert!(t.contains("(STARTS AT: FINISH)") && t.lines().any(|l| l == "M00"), "{t}");
    assert!(t.contains("(ALREADY DONE: FACE 1)") && !t.contains(" FIRST)") && !t.contains("NOT IN HERE"), "{t}");
    let rows = program_rows(&s);
    let row = rows.iter().find(|r| r.id == id).unwrap();
    assert!(row.run_first.is_empty() && row.number == 5001, "{row:?}");
    // One put in above the start since is in no program: not cut, made or not.
    let new = more(&mut s, &setup, "Slot");
    run(&mut s, "cam.operation.move", json!({"operation": new, "setup": setup, "before": ops[1]}));
    let r = post(&mut s, &setup, Some(&id));
    let t = text(&r);
    assert!(t.contains("(ALREADY DONE: FACE 1)") && t.contains("(NOT IN HERE: SLOT)"), "{t}");
    let (done, not_here) = super::super::manufacture_try_files::done_and_not(
        &s.doc.manufacture,
        s.doc.manufacture.nc_programs.iter().find(|p| p.id == id).unwrap(),
        |_| false,
    );
    assert_eq!((done.join(","), not_here.join(",")), ("Face 1".into(), "Slot,Finish,Deburr".into()), "named without being made");
    // One that stood after the stop is not cut because it was moved up.
    run(&mut s, "cam.operation.update", json!({"operation": new, "suppressed": true}));
    run(&mut s, "cam.operation.move", json!({"operation": ops[2], "setup": setup, "before": ops[1]}));
    let id = on_from(&mut s, &setup, &ops[1..2]);
    let t = text(&post(&mut s, &setup, Some(&id)));
    assert!(t.contains("(ALREADY DONE: FACE 1)") && t.contains("(NOT IN HERE: DEBURR)"), "{t}");
    let _ = std::fs::remove_dir_all(gcode.parent().unwrap().parent().unwrap());
}

/// What the run was stopped for is put right and posted from there on: that is no change of what is
/// on the machine already. A change of what had cut it is.
#[test]
fn a_restart_is_red_only_when_what_is_cut_already_was_changed() {
    type Edit<'a> = &'a dyn Fn(&mut Session, &str, &[String; 3]);
    let said_from = |start: usize, name: &str, edit: Edit<'_>, words: &str| {
        let (mut s, setup, ops, gcode) = stopped_at_the_second(name);
        edit(&mut s, &setup, &ops);
        let id = on_from(&mut s, &setup, &ops[start..]);
        let r = post(&mut s, &setup, Some(&id));
        let _ = std::fs::remove_dir_all(gcode.parent().unwrap().parent().unwrap());
        r["alerts"].as_array().unwrap().iter().filter(|a| a.as_str().unwrap().contains(words)).count()
    };
    let said = |name: &str, edit: Edit<'_>, words: &str| said_from(1, name, edit, words);
    let old = "was cut by the old one";
    let feed = |i: usize| {
        move |s: &mut Session, _: &str, ops: &[String; 3]| drop(run(s, "cam.operation.update", json!({"operation": ops[i], "cutting_feed": 1234.0})))
    };
    assert_eq!(said("nc-restart-none", &|_, _, _| (), old), 0);
    assert_eq!(said("nc-restart-start", &feed(1), old), 0, "the toolpath it starts at");
    assert_eq!(said("nc-restart-below", &feed(2), old), 0, "one below it");
    assert_eq!(said("nc-restart-above", &feed(0), old), 1, "one that has cut");
    // Another tool on the one it starts at, and that tool changed; then the tool both cut with.
    let other_tool = |s: &mut Session, _: &str, ops: &[String; 3]| {
        let m = std::sync::Arc::make_mut(&mut s.doc_mut().manufacture);
        let mut t = m.tools[0].clone();
        (t.id, t.number) = ("em10-b".into(), 7);
        m.tools.push(t);
        run(s, "cam.operation.update", json!({"operation": ops[1], "tool": "em10-b"}));
    };
    assert_eq!(said("nc-restart-tool", &other_tool, old), 0);
    let shorter = |s: &mut Session, _: &str, _: &[String; 3]| std::sync::Arc::make_mut(&mut s.doc_mut().manufacture).tools[0].number = 9;
    assert_eq!(said("nc-restart-its-tool", &shorter, old), 1);
    // One taken out or put in below; one that had cut taken out; one moved up over the start.
    assert_eq!(said("nc-restart-less", &|s, _, ops| drop(run(s, "cam.operation.update", json!({"operation": ops[2], "suppressed": true}))), old), 0);
    assert_eq!(said("nc-restart-more", &|s, setup, _| drop(more(s, setup, "Slot")), old), 0);
    assert_eq!(
        said_from(2, "nc-restart-out", &|s, _, ops| drop(run(s, "cam.operation.update", json!({"operation": ops[0], "suppressed": true}))), old),
        1
    );
    // The zero and the stock are what all of it was cut by.
    let zero = |s: &mut Session, _: &str, _: &[String; 3]| std::sync::Arc::make_mut(&mut s.doc_mut().manufacture).setups[0].wcs.origin[0] += 1.0;
    assert_eq!(said("nc-restart-zero", &zero, old), 1);
    // Posted by a version that kept one number for all of it: nobody can tell which it was.
    let older = |s: &mut Session, setup: &str, ops: &[String; 3]| {
        std::sync::Arc::make_mut(&mut s.doc_mut().manufacture).nc_programs[0].last_post.as_mut().unwrap().from.clear();
        feed(1)(s, setup, ops);
    };
    assert_eq!((said("nc-restart-older", &older, "couldn't tell whether what OP50 left"), said("nc-restart-older", &older, old)), (1, 0));
}

/// A file that can't go on with the part as it stands is refused, when it is made and when it is
/// posted: the setup can be changed in between.
#[test]
fn a_restart_that_would_not_go_on_with_the_part_is_refused() {
    use crate::cmd::manufacture_fixture_solids::tests::{plain, vise};
    use solidcraft_doc::manufacture::model::{FixtureUse, Frame, RunOn, RunOrder, WorkOffset};
    let (mut s, setup, ops, gcode) = stopped_at_the_second("nc-restart-refused");
    let on = |ops: &[String], try_as: &str| json!({"setup": setup, "operations": ops, "try_as": try_as, "restart": true});
    assert!(refused(&mut s, "cam.program.create", on(&ops[1..], "")).contains("give `try_as`"));
    assert!(refused(&mut s, "cam.program.create", on(&ops, "T")).contains("every toolpath of the setup"));
    let id = on_from(&mut s, &setup, &ops[1..]);
    let holder = FixtureUse {
        id: String::new(),
        def: vise("0"),
        config: plain(),
        at: None,
        offset: Some(WorkOffset::G54),
        idle: false,
        group: None,
        joined: None,
        joint: None,
        piece: None,
        jaws: None,
    };
    let mut second = holder.clone();
    (second.id, second.offset) = ("vise-2".into(), Some(WorkOffset::Standard { number: 55 }));
    second.at = Some(Frame { origin: [203.2, 0.0, 0.0], ..Frame::IDENTITY });
    {
        let su = &mut std::sync::Arc::make_mut(&mut s.doc_mut().manufacture).setups[0];
        su.workholding = vec![holder, second];
        su.run_on = vec![RunOn { use_id: "vise-2".into(), offset_place: None }];
        su.run_order = RunOrder::ByPart;
        assert_eq!(su.runs().len(), 2, "{:?}", su.run_findings());
    }
    let raw = "the vises after the stop are still raw";
    assert!(refused(&mut s, "cam.program.create", on(&ops[1..], "T")).contains(raw));
    let posted = json!({"setup": setup, "program": id});
    assert!(refused(&mut s, "cam.post", posted.clone()).contains(raw));
    // Tool by tool each vise is as far as the others, but for the one toolpath it starts at.
    std::sync::Arc::make_mut(&mut s.doc_mut().manufacture).setups[0].run_order = RunOrder::ByTool;
    run(&mut s, "cam.post", posted.clone());
    // The Mazak named only for this post is refused as well, and nothing is written.
    let mut mazak = s.doc.manufacture.machines[0].clone();
    (mazak.id, mazak.post) = ("mazak".into(), "mazak-smooth".into());
    std::sync::Arc::make_mut(&mut s.doc_mut().manufacture).machines.push(mazak);
    let there = || walk(&gcode);
    let was = there();
    assert!(refused(&mut s, "cam.post", json!({"setup": setup, "program": id, "machine": "mazak"})).contains("Only on the Haas machines"));
    assert!(!was.is_empty() && there() == was);
    std::sync::Arc::make_mut(&mut s.doc_mut().manufacture).machines[0].post = "mazak-smooth".into();
    assert!(refused(&mut s, "cam.program.create", on(&ops[1..], "T")).contains("Only on the Haas machines"));
    assert!(refused(&mut s, "cam.post", posted).contains("Only on the Haas machines"));
    let _ = std::fs::remove_dir_all(gcode.parent().unwrap().parent().unwrap());
}

/// The post judges a left-out angle probe by where it stands in the whole setup: a try with a cut from
/// above it and one from below can't turn both, so it stops; with only the one below it asks for the angle.
#[test]
fn a_try_without_the_setups_angle_probe_stops_where_the_angle_is_missing() {
    use super::super::manufacture_toolpath::tests::{face_named, probe_tool};
    let (mut s, setup, above) = session_with_setup("OP50");
    with_machine(&mut s, &setup);
    let gcode = job_folder(&mut s, "nc-angle");
    run(&mut s, "cam.tools.add", json!({"tools": [probe_tool("P")]}));
    let side = face_named(&s, |f| matches!(f, solidcraft_kernel::FaceSurface::Plane { normal, .. } if normal.x > 0.99));
    let mut made = |tool: &str, name: &str, kind: Value| {
        let p = json!({"setup": setup, "tool": tool, "name": name, "kind": kind,
            "spindle_rpm": 8000.0, "cutting_feed": 1000.0, "plunge_feed": 300.0});
        run(&mut s, "cam.operation.create", p)["operation"].as_str().unwrap().to_string()
    };
    let probe = json!({"kind": "three_axis", "strategy": "probe", "probe": "angle_x", "target": [side], "angle": {"use": "rotate"}});
    made("P", "Square Up", probe);
    let below = made("em10", "Finish", face());
    let mut text = |ids: &[&String]| {
        let id = run(&mut s, "cam.program.create", json!({"setup": setup, "operations": ids, "try_as": "T"}));
        let r = post(&mut s, &setup, id["program"].as_str());
        std::fs::read_to_string(r["program"].as_str().unwrap()).unwrap()
    };
    // Whether it stops whatever the control holds, and whether it stops only without an angle.
    let stops = |t: &str, asks: bool| t.lines().any(|l| l.contains("#3000=1(PROBE THE ANGLE FIRST)") && l.contains("IF[") == asks);
    let has = |t: &str| (stops(t, false), stops(t, true));
    let (both, one, none) = (text(&[&above, &below]), text(&[&below]), text(&[&above]));
    assert_eq!((has(&both).0, has(&one), has(&none)), (true, (false, true), (false, false)), "{both}\n{one}\n{none}");
    // The setup's own program, with the probe not ticked, asks just the same and says so.
    let id = run(&mut s, "cam.program.create", json!({"setup": setup, "operations": [below]}));
    let r = post(&mut s, &setup, id["program"].as_str());
    let own = std::fs::read_to_string(r["program"].as_str().unwrap()).unwrap();
    assert_eq!(has(&own), (false, true), "{own}");
    let said = |words: &str| r["alerts"].as_array().unwrap().iter().any(|a| a.as_str().unwrap().contains(words));
    assert!(said("Square Up"), "{r}");
    let _ = std::fs::remove_dir_all(gcode.parent().unwrap().parent().unwrap());
}

/// The name is found when it is posted, not when its form opened, and undo leaves the file alone.
#[test]
fn a_file_that_turned_up_since_is_never_written_over_and_undo_never_reuses_a_name() {
    let (mut s, setup, op) = session_with_setup("OP50");
    with_machine(&mut s, &setup);
    let gcode = job_folder(&mut s, "nc-rest-race");
    let p = json!({"setup": setup, "operations": [op], "try_as": "R"});
    let rough = run(&mut s, "cam.program.create", p)["program"].as_str().unwrap().to_string();
    let folder = gcode.join("OP50");
    std::fs::create_dir_all(&folder).unwrap();
    let theirs = folder.join("700001_OP50R1.nc");
    std::fs::write(&theirs, "%\nO05001 (theirs)\n%\n").unwrap();
    assert_eq!(file_of(&post(&mut s, &setup, Some(&rough))), "700001_OP50R2.nc");
    assert!(std::fs::read_to_string(&theirs).unwrap().contains("theirs"), "nobody's file was touched");
    // The post isn't in the design any more, its file still is in the folder.
    run(&mut s, "edit.undo", json!({}));
    assert!(s.doc.manufacture.nc_programs.iter().all(|p| p.last_post.is_none()));
    let p = json!({"setup": setup, "operations": [op], "try_as": "R"});
    let rough = run(&mut s, "cam.program.create", p)["program"].as_str().unwrap().to_string();
    let r = post(&mut s, &setup, Some(&rough));
    assert_eq!(file_of(&r), "700001_OP50R3.nc", "{r}");
    assert!(folder.join("700001_OP50R2.nc").exists(), "{r}");
    let _ = std::fs::remove_dir_all(gcode.parent().unwrap().parent().unwrap());
}

/// The rough went out as the setup's own program: the rest is a try for the same revision, never over it.
#[test]
fn the_rest_after_a_rough_posted_as_the_setup_keeps_its_file_and_its_revision() {
    let (mut s, setup, op) = session_with_setup("OP50");
    with_machine(&mut s, &setup);
    let gcode = job_folder(&mut s, "nc-rest-of-program");
    post(&mut s, &setup, None);
    let first = s.doc.manufacture.nc_programs[0].id.clone();
    let copy = run(&mut s, "cam.program.copy", json!({"program": first}))["program"].as_str().unwrap().to_string();
    let made = s.doc.manufacture.nc_programs[1].clone();
    assert_eq!((made.try_as, made.stage, made.operations), (Some('T'), None, Some(vec![op.clone()])), "only faced");
    assert_eq!(file_of(&post(&mut s, &setup, Some(&copy))), "700001_OP50T1.nc");
    // One moved ahead of what is cut already is told: the checks go by the list.
    let ahead = run(&mut s, "cam.operation.duplicate", json!({"operation": op}))["operation"].as_str().unwrap().to_string();
    run(&mut s, "cam.operation.move", json!({"operation": ahead, "before": op}));
    run(&mut s, "cam.program.delete", json!({"program": copy}));
    let rest =
        run(&mut s, "cam.program.create", json!({"setup": setup, "operations": [ahead], "try_as": "F"}))["program"].as_str().unwrap().to_string();
    let r = post(&mut s, &setup, Some(&rest));
    assert!(r["alerts"].as_array().unwrap().iter().any(|a| a.as_str().unwrap().contains("is in OP50 already")), "{r}");
    // Made the setup's program it is one more of them, and a letter that is no try's is refused.
    run(&mut s, "cam.program.update", json!({"program": rest, "try_as": ""}));
    let made = &s.doc.manufacture.nc_programs[1];
    assert_eq!((made.try_as, made.stage), (None, Some(2)));
    for letter in ["A", "RR"] {
        refused(&mut s, "cam.program.update", json!({"program": rest, "try_as": letter}));
    }
    let _ = std::fs::remove_dir_all(gcode.parent().unwrap().parent().unwrap());
}

#[test]
fn a_second_program_posts_its_own_toolpaths_under_the_next_stage_and_number() {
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
    let copy = run(&mut s, "cam.program.create", json!({"setup": setup}))["program"].as_str().unwrap().to_string();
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
    let third = run(&mut s, "cam.program.create", json!({"setup": setup}))["program"].as_str().unwrap().to_string();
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
    assert_eq!(posted(&mut s, None), (true, 1), "the whole setup, and it can't be made");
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

/// A probe doesn't correct a tool for a cut that is unticked above it, also when none of what is
/// unticked is made: the size it measures is from another program.
#[test]
fn a_probe_corrects_no_tool_for_an_unticked_cut_that_isnt_made() {
    use super::super::manufacture_toolpath::tests::{face_named, probe_tool};
    let (mut s, setup, cut) = session_with_setup("OP50");
    with_machine(&mut s, &setup);
    let gcode = job_folder(&mut s, "nc-correct");
    run(&mut s, "cam.tools.add", json!({"tools": [probe_tool("P")]}));
    let side = |s: &Session, x: f64| face_named(s, |f| matches!(f, solidcraft_kernel::FaceSurface::Plane { normal, .. } if normal.x * x > 0.99));
    let walls = [side(&s, -1.0), side(&s, 1.0)];
    let p = json!({"setup": setup, "tool": "P", "spindle_rpm": 0.0, "cutting_feed": 1000.0, "plunge_feed": 300.0,
        "kind": {"kind": "three_axis", "strategy": "probe", "probe": "web_x", "target": walls, "update": {"set": "tool_offset", "tool": "em10"}}});
    let probe = run(&mut s, "cam.operation.create", p)["operation"].as_str().unwrap().to_string();
    let again = run(
        &mut s,
        "cam.operation.create",
        json!({"setup": setup, "tool": "em10", "kind": face(),
        "spindle_rpm": 9000.0, "cutting_feed": 600.0, "plunge_feed": 300.0}),
    )["operation"]
        .as_str()
        .unwrap()
        .to_string();
    let id = run(&mut s, "cam.program.create", json!({"setup": setup, "operations": [probe, again]}))["program"].as_str().unwrap().to_string();
    // Whether the program corrects the tool, and whether its note says why not.
    let posted = |s: &mut Session| {
        let r = post(s, &setup, Some(&id));
        let text = std::fs::read_to_string(r["program"].as_str().unwrap()).unwrap();
        let line = text.lines().find(|l| l.contains("P9812")).unwrap_or_else(|| panic!("the width is measured: {r}"));
        (line.contains(" T"), r.to_string().contains("the cut it measures isn't in this program"))
    };
    // It can't be made: its face isn't there.
    let mut lost = face();
    (lost["strategy"], lost["faces"]) = (json!("pocket2d"), json!(["Part::nope"]));
    run(&mut s, "cam.operation.update", json!({"operation": cut, "kind": lost}));
    assert_eq!(posted(&mut s), (false, true), "unticked");
    assert!(!super::super::manufacture_toolpath::statuses(&s).made().iter().any(|(of, t)| *of == cut && !t.moves.is_empty()), "nor made for it");
    // An earlier cut of the tool is in the program; the one that made the size isn't.
    let p = json!({"setup": setup, "tool": "em10", "kind": face(), "spindle_rpm": 9000.0, "cutting_feed": 600.0, "plunge_feed": 300.0});
    let first = run(&mut s, "cam.operation.create", p)["operation"].clone();
    run(&mut s, "cam.operation.move", json!({"operation": first, "setup": setup, "before": cut}));
    run(&mut s, "cam.program.update", json!({"program": id, "operations": [first, probe, again]}));
    assert_eq!(posted(&mut s), (false, true), "an earlier cut is in");
    // With that one made and in too, this is not why it goes uncorrected.
    run(&mut s, "cam.operation.update", json!({"operation": cut, "kind": face()}));
    run(&mut s, "cam.program.update", json!({"program": id, "operations": [first, cut, probe, again]}));
    assert!(!posted(&mut s).1, "the cut it measures is in");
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
    // With nowhere to put it the program there stays, and nothing half done lies beside it.
    let again = json!({"setup": setup, "path": path, "keep_earlier": true});
    let archive = gcode.join("Archive G-code");
    std::fs::write(&archive, "a file where the folder goes").unwrap();
    let names = || std::fs::read_dir(&gcode).unwrap().map(|f| f.unwrap().file_name()).collect::<std::collections::BTreeSet<_>>();
    let before = names();
    refused(&mut s, "cam.post", again.clone());
    assert_eq!((std::fs::read_to_string(&path).unwrap(), names()), (was.clone(), before));
    std::fs::remove_file(&archive).unwrap();
    let r = run(&mut s, "cam.post", again);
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

/// Posts `program` into the machine's folder `into`, with `more` parameters, and keeps what came of it.
fn post_at(s: &mut Session, setup: &str, program: &str, into: &std::path::Path, more: Value) -> Value {
    let mut p = json!({"setup": setup, "program": program, "machine_folder": into.to_string_lossy()});
    p.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
    let r = run(s, "cam.post", p);
    if r["held"] != json!(true) {
        run(s, "cam.program.posted", json!({"setup": setup, "program": program, "posted": r["posted"], "archived": r["archived"]}));
    }
    r
}

fn names_in(folder: &std::path::Path) -> Vec<String> {
    let mut all: Vec<String> = std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .filter_map(|e| Some(e.ok().filter(|e| e.path().is_file())?.file_name().to_string_lossy().into_owned()))
        .collect();
    all.sort();
    all
}

/// A try goes straight to the machine's folder; its sheet stays with the part. What is there may be
/// running: nothing of it is written over, moved or deleted by itself.
#[test]
fn a_try_goes_to_the_machines_folder_and_never_over_a_file_there() {
    let (mut s, setup, op) = session_with_setup("OP50");
    with_machine(&mut s, &setup);
    let gcode = job_folder(&mut s, "nc-machine-folder");
    let part = gcode.parent().unwrap().parent().unwrap().to_path_buf();
    let machine = part.join("CNC").join("MILL");
    std::fs::create_dir_all(&machine).unwrap();
    let p = json!({"setup": setup, "operations": [op], "try_as": "R"});
    let rough = run(&mut s, "cam.program.create", p)["program"].as_str().unwrap().to_string();

    let r = post_at(&mut s, &setup, &rough, &machine, json!({}));
    assert_eq!((file_of(&r).as_str(), names_in(&machine)), ("700001_OP50R1.nc", vec!["700001_OP50R1.nc".to_string()]), "{r}");
    let op50 = gcode.join("OP50");
    assert!(names_in(&op50).is_empty(), "the program is not with the part");
    assert!(std::path::Path::new(r["sheet"].as_str().unwrap()).starts_with(&op50), "its sheet is: {r}");
    let last = s.doc.manufacture.nc_programs[0].last_post.clone().unwrap();
    assert_eq!(last.at_machine, last.files[..1], "{last:?}");
    assert_eq!(state(&s), ProgramState::Posted);
    assert!(!program_rows(&s)[0].folder.as_deref().unwrap().contains("CNC"), "its own folder is the part's");

    // The next one goes on from the number at the machine, with none in the part's folder.
    let r = post_at(&mut s, &setup, &rough, &machine, json!({}));
    assert_eq!((file_of(&r).as_str(), names_in(&machine).len()), ("700001_OP50R2.nc", 2), "R1 stays: {r}");

    // Somebody's file has the next name.
    let theirs = machine.join("700001_op50r3.NC");
    std::fs::write(&theirs, "%\nO05001 (theirs)\n%\n").unwrap();
    let before = s.doc.manufacture.nc_programs.clone();
    let r = post_at(&mut s, &setup, &rough, &machine, json!({}));
    assert_eq!((&r["held"], &r["program"]), (&json!(true), &Value::Null), "{r}");
    assert_eq!(r["in_the_way"], json!({"name": "700001_op50r3", "next": "700001_OP50R4", "next_number": 4}), "{r}");
    assert!(std::fs::read_to_string(&theirs).unwrap().contains("theirs"));
    assert_eq!(s.doc.manufacture.nc_programs, before, "nothing was posted");

    // The next number is one press; so is writing over it, and the part's archive keeps the old one.
    let r = post_at(&mut s, &setup, &rough, &machine, json!({"try_number": 4}));
    assert_eq!(file_of(&r), "700001_OP50R4.nc", "{r}");
    let r = post_at(&mut s, &setup, &rough, &machine, json!({"try_number": 3, "replace": true}));
    assert!(file_of(&r).eq_ignore_ascii_case("700001_OP50R3.nc"), "{r}");
    let kept = names_in(&gcode.join("Archive G-code"));
    assert!(kept.iter().any(|f| f.to_lowercase().contains("op50r3")), "{kept:?} {r}");
    assert_eq!(names_in(&machine).iter().filter(|f| f.to_lowercase().contains("r3")).count(), 1);
    let _ = std::fs::remove_dir_all(part);
}

/// The proven program is the part's, and the machine's too when asked; the tries at the machine stay
/// where they are. A folder that doesn't answer is told, and nothing looks posted.
#[test]
fn proven_goes_with_the_part_and_a_machine_out_of_reach_posts_nothing() {
    let (mut s, setup, _) = session_with_setup("OP50");
    with_machine(&mut s, &setup);
    let gcode = job_folder(&mut s, "nc-machine-proven");
    let part = gcode.parent().unwrap().parent().unwrap().to_path_buf();
    let machine = part.join("CNC").join("MILL");
    let id =
        run(&mut s, "cam.program.create", json!({"setup": setup, "try_to": "machine", "proven_to": "both"}))["program"].as_str().unwrap().to_string();

    let why = refused(&mut s, "cam.post", json!({"setup": setup, "program": id, "machine_folder": machine.to_string_lossy(), "part_too": true}));
    assert!(why.contains("not posted") && why.contains(crate::cmd::manufacture_machine_folder::NOT_REACHED), "{why}");
    assert!(!machine.exists() && names_in(&gcode.join("OP50")).is_empty(), "nothing was written, nor a folder made");
    assert_eq!(state(&s), ProgramState::NotPosted);

    std::fs::create_dir_all(&machine).unwrap();
    post_at(&mut s, &setup, &id, &machine, json!({"post_as": "try_finish"}));
    assert_eq!(names_in(&machine), ["700001_OP50F1.nc"]);
    let r = post_at(&mut s, &setup, &id, &machine, json!({"post_as": "proven", "part_too": true}));
    assert_eq!(names_in(&machine), ["700001_OP50.nc", "700001_OP50F1.nc"], "the try stays: {r}");
    assert_eq!(names_in(&gcode.join("OP50")), ["700001_OP50.nc"], "{r}");
    let last = s.doc.manufacture.nc_programs[0].last_post.clone().unwrap();
    assert_eq!((last.files.len(), last.at_machine.len()), (3, 1), "{last:?}");
    assert!(last.at_machine[0].contains("CNC") && !last.files[0].contains("CNC"), "{last:?}");

    // The whole program has no next number: only writing over it is offered.
    let r = post_at(&mut s, &setup, &id, &machine, json!({"post_as": "proven", "part_too": true}));
    assert_eq!(r["in_the_way"], json!({"name": "700001_OP50", "next": null, "next_number": null}), "{r}");
    // Nor does the part's folder alone need the machine.
    let r = post(&mut s, &setup, Some(&id));
    assert!(r["program"].as_str().unwrap().contains("G-Code"), "{r}");
    refused(&mut s, "cam.program.update", json!({"program": id, "try_to": "shelf"}));
    let _ = std::fs::remove_dir_all(part);
}

/// A design from before the machine's folder goes on into the part's.
#[test]
fn a_program_posted_before_the_machines_folder_goes_on_with_the_part() {
    let (mut s, setup, _) = session_with_setup("OP50");
    with_machine(&mut s, &setup);
    let gcode = job_folder(&mut s, "nc-machine-older");
    let new = NcProgram::default();
    assert!(new.goes_to(false).machine() && !new.goes_to(false).part() && !new.goes_to(true).machine());
    post(&mut s, &setup, None);
    let old = s.doc.manufacture.nc_programs[0].clone();
    assert!(old.try_to.is_none() && !old.goes_to(false).machine(), "{old:?}");
    let json = serde_json::to_string(&*s.doc.manufacture).unwrap();
    assert!(!["at_machine", "try_to", "proven_to"].iter().any(|key| json.contains(key)), "{json}");
    let _ = std::fs::remove_dir_all(gcode.parent().unwrap().parent().unwrap());
}
