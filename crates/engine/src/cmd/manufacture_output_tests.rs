//! Simulate, post and the job: what they report, where they file, and hostile input.

use std::path::PathBuf;
use std::sync::Arc;

use serde_json::Value;
use solidcraft_derive::json;
use solidcraft_doc::manufacture::model::{Coolant, Move, MoveKind, Stock, Toolpath};

use super::*;
use crate::Session;

pub(crate) fn run(s: &mut Session, id: &str, params: Value) -> Value {
    s.execute(id, &params).unwrap_or_else(|e| panic!("{id} {params}: {e}"))
}

pub(crate) fn refused(s: &mut Session, id: &str, params: Value) -> String {
    match s.execute(id, &params) {
        Ok(v) => panic!("{id} {params} should be refused, gave {v}"),
        Err(e) => e.to_string(),
    }
}

fn end_mill() -> Value {
    json!({
        "id": "em10", "number": 1, "length_offset": 1, "diameter_offset": 1,
        "kind": "flat_end_mill", "description": "10 mm 3 flute", "vendor": null, "product_id": null,
        "diameter": 10.0, "corner_radius": 0.0, "tip_angle": null, "flute_length": 22.0,
        "shoulder_length": 25.0, "body_length": 40.0, "overall_length": 75.0, "shaft_diameter": 10.0,
        "flutes": 3, "thread_pitch": null, "material": "carbide", "coolant": "flood", "holder": null,
        "presets": []
    })
}

pub(crate) fn face() -> Value {
    json!({"kind": "three_axis", "strategy": "face", "passes": {"top": 0.0, "bottom": -1.0, "stepdown": 1.0, "stepover": 7.0,
        "radial_stock_to_leave": 0.0, "axial_stock_to_leave": 0.0, "clearance_height": 15.0, "retract_height": 5.0,
        "ramp_angle": null, "lead_radius": 1.0}})
}

/// A 40 x 30 x 20 mm part, one setup named `name` with one face operation; returns the
/// setup's and the operation's ids. The setup checks against no part body: the exact part check
/// takes minutes in a test build, and these tests are about the rest (the plate tests below
/// check the part).
pub(crate) fn session_with_setup(name: &str) -> (Session, String, String) {
    let (mut s, setup, op) = session_with_part(name);
    let m = std::sync::Arc::make_mut(&mut s.doc_mut().manufacture);
    if let Some(su) = m.setups.iter_mut().find(|x| x.id == setup) {
        su.part_bodies.clear();
    }
    (s, setup, op)
}

/// [`session_with_setup`] with the part checked.
fn session_with_part(name: &str) -> (Session, String, String) {
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 40, "width": 30, "height": 20, "body_name": "Part"}));
    run(&mut s, "cam.tools.add", json!({"tools": [end_mill()]}));
    let setup = run(&mut s, "cam.setup.create", json!({"name": name}))["setup"].as_str().unwrap().to_string();
    let op = run(
        &mut s,
        "cam.operation.create",
        json!({"setup": setup, "tool": "em10", "kind": face(), "spindle_rpm": 9000.0, "cutting_feed": 600.0, "plunge_feed": 300.0}),
    )["operation"]
        .as_str()
        .unwrap()
        .to_string();
    (s, setup, op)
}

/// Puts the VF-2SS in the design and on `setup`, so it can be posted and timed.
pub(crate) fn with_machine(s: &mut Session, setup: &str) {
    std::sync::Arc::make_mut(&mut s.doc_mut().manufacture).machines.push(vf2());
    run(s, "cam.setup.update", json!({"setup": setup, "machine": "vf2ss"}));
}

fn mv(kind: MoveKind, to: [f64; 3], feed: f64) -> Move {
    Move { role: solidcraft_doc::manufacture::model::MoveRole::Auto, kind, to, axis: [0.0, 0.0, 1.0], feed }
}

/// Rapid to (0,0,10), feed down 10 mm to (0,0,0), then 30 mm along X, both at 600 mm/min.
fn hand_path(op: &str) -> Toolpath {
    Toolpath {
        operation: op.into(),
        tool: "em10".into(),
        spindle_rpm: 9000.0,
        coolant: Coolant::Flood,
        work_plane: None,
        findings: Vec::new(),
        moves: vec![
            mv(MoveKind::Rapid, [0.0, 0.0, 10.0], 0.0),
            mv(MoveKind::Linear, [0.0, 0.0, 0.0], 600.0),
            mv(MoveKind::Linear, [30.0, 0.0, 0.0], 600.0),
        ],
        control_profile: None,
    }
}

/// A folder of its own under the system's temp folder, empty.
pub(crate) fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("solidcraft-cam-post-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn the_job_is_set_read_and_checked_like_the_command_line() {
    let (mut s, _, _) = session_with_setup("OP20");
    assert_eq!(run(&mut s, "cam.job", json!({}))["title"], Value::Null);
    let set =
        run(&mut s, "cam.job.set", json!({"work_order": "26-1177", "part": "ACME-1234", "rev": "B", "op": 20, "sheet_folder": "K:/parts/G-Code"}));
    assert_eq!(set["title"], json!("WO 26-1177 · ACME-1234 rev B · OP20"));
    assert_eq!(run(&mut s, "cam.job", json!({}))["job"]["sheet_folder"], json!("K:/parts/G-Code"));
    // A control character or an over-long value is refused and the job is kept.
    let e = refused(&mut s, "cam.job.set", json!({"work_order": "26-1177\u{7}"}));
    assert!(e.contains("work-order"), "{e}");
    refused(&mut s, "cam.job.set", json!({"part": "x".repeat(200)}));
    assert_eq!(run(&mut s, "cam.job", json!({}))["job"]["work_order"], json!("26-1177"));
    // Fields left out are cleared.
    assert_eq!(run(&mut s, "cam.job.set", json!({}))["title"], Value::Null);
}

#[test]
fn the_job_goes_with_its_design_when_a_new_one_is_started() {
    let (mut s, _, _) = session_with_setup("OP20");
    run(&mut s, "cam.job.set", json!({"work_order": "26-1177"}));
    run(&mut s, "file.new", json!({}));
    assert_eq!(run(&mut s, "cam.job", json!({}))["job"]["work_order"], Value::Null);
}

#[test]
fn simulating_reports_each_operation_and_says_what_was_not_checked() {
    let (mut s, setup, op) = session_with_setup("OP20");
    // The face is generated on the way (Generate's own toolpath), so it is reported as cut.
    let r = run(&mut s, "cam.simulate", json!({"setup": setup}));
    assert_eq!(r["operations"].as_array().unwrap().len(), 1);
    assert_eq!(r["operations"][0]["operation"], json!(op));
    assert_eq!(r["operations"][0]["generated"], json!(true), "{r}");
    // No machine: no cycle time, and the report says so.
    assert_eq!(r["cycle_time"], Value::Null);
    let warnings = r["warnings"].as_array().unwrap();
    assert!(warnings.iter().any(|w| w.as_str().unwrap().contains("no machine")), "{r}");
    let e = refused(&mut s, "cam.simulate", json!({"setup": "nope"}));
    assert!(e.contains("no setup"), "{e}");
    refused(&mut s, "cam.simulate", json!({}));
}

#[test]
fn a_report_adds_up_a_toolpath_exactly() {
    let (s, setup, op) = session_with_setup("OP20");
    assert_eq!(s.doc.manufacture.setup(&setup).unwrap().machine, None);
    let setup = s.doc.manufacture.setup(&setup).unwrap().clone();
    let paths = vec![hand_path(&op)];
    let sheet = build_sheet(&s, &setup, &paths, None, DisplayUnits::Millimetres.into());
    let r = report(&setup, &sheet, &paths, crate::cmd::manufacture_stock_check::StockCheck::default());
    let o = &r.operations[0];
    assert!(o.generated);
    // The first rapid only places the tool; then 10 mm down and 30 mm across at 600 mm/min = 4 s.
    assert!((o.cutting_distance - 40.0).abs() < 1e-9, "{o:?}");
    assert!(o.rapid_distance.abs() < 1e-9, "{o:?}");
    assert!((o.feed_time - 4.0).abs() < 1e-9, "{o:?}");
    assert_eq!((o.min_z, o.max_z), (Some(0.0), Some(10.0)));
    assert!((r.feed_time - 4.0).abs() < 1e-9);
    assert!(r.issues.iter().all(|i| i.kind != "not_generated"));
    // No machine on the setup: no rapid or cycle time, and the report says so.
    assert_eq!(r.cycle_time, None);
    assert!(r.warnings.iter().any(|w| w.contains("no machine")), "{:?}", r.warnings);
}

#[test]
fn posting_files_the_program_by_the_shop_standard_in_the_ops_folder_and_the_sheet_inside_it() {
    let (mut s, setup, _) = session_with_setup("OP20 rough");
    with_machine(&mut s, &setup);
    // The part's G-Code folder, as ProShop's Open in SolidCraft passes it: the part slot of the
    // program's name is the K: part folder's name, not ProShop's part number.
    let root = scratch("op-folder");
    let gcode = root.join("123456-5007-0010").join("G-Code");
    std::fs::create_dir_all(&gcode).unwrap();
    run(&mut s, "cam.job.set", json!({"work_order": "26-1177", "part": "ACM1-123456-5007-0010", "sheet_folder": gcode.to_string_lossy()}));
    let folder = gcode.join("OP20");
    // The setup has no part body to check against: said in red at the top, and posted all the
    // same (George, 2026-12-08: the programmer takes responsibility).
    let r = run(&mut s, "cam.post", json!({"setup": setup}));
    assert_eq!(r["held"], json!(false), "{r}");
    assert!(r["unchecked"][0].as_str().unwrap().contains("no part body"), "{r}");
    assert!(r["alerts"].as_array().unwrap().iter().any(|a| a.as_str().unwrap().contains("no part body")), "{r}");
    assert!(folder.is_dir(), "the OP folder is made");
    // The program alone in the op's folder, named <part>_OP<op>-<stage><rev> (proshop-project #14)
    // with that name in its first comment line; the sheet in the Setup sheet folder inside it.
    let program = folder.join("123456-5007-0010_OP20.nc");
    assert_eq!(r["program"], json!(program.to_string_lossy()));
    let text = std::fs::read_to_string(&program).unwrap();
    assert!(text.contains("O02001") && text.contains("123456-5007-0010_OP20"), "O = op x 100 + stage: {text}");
    let sheet = folder.join("Setup sheet").join("123456-5007-0010_OP20.sheet.json");
    assert_eq!(r["sheet"], json!(sheet.to_string_lossy()));
    assert_eq!(r["folder"], json!(folder.to_string_lossy()));
    let only: Vec<String> =
        std::fs::read_dir(&folder).unwrap().filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    assert!(only.iter().all(|n| n == "123456-5007-0010_OP20.nc" || n == "Setup sheet"), "{only:?}");
    let read = solidcraft_cam_sheet::from_json(&std::fs::read_to_string(&sheet).unwrap()).unwrap();
    assert_eq!(read.job.work_order.as_deref(), Some("26-1177"));
    assert_eq!(read.program.as_ref().and_then(|p| p.number), Some(2001), "op x 100 + stage by default");
    assert_eq!(read.program.and_then(|p| p.file).as_deref(), Some("123456-5007-0010_OP20.nc"));
    assert_eq!(read.setups.len(), 1);
    assert!(read.warnings.first().is_some_and(|w| w.starts_with("WARNING: ") && w.contains("no part body")), "{:?}", read.warnings);
    // Dimensions in both units unless the caller says one (the Preferences switch).
    assert!(read.dual_units);
    run(&mut s, "cam.post", json!({"setup": setup, "dual_units": false}));
    let one = solidcraft_cam_sheet::from_json(&std::fs::read_to_string(&sheet).unwrap()).unwrap();
    assert!(!one.dual_units);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_setups_named_ending_is_kept() {
    let (mut s, setup, _) = session_with_setup("OP50-2B finish");
    with_machine(&mut s, &setup);
    let gcode = scratch("ending").join("1234-501.a").join("G-Code");
    std::fs::create_dir_all(&gcode).unwrap();
    run(&mut s, "cam.job.set", json!({"sheet_folder": gcode.to_string_lossy()}));
    let r = run(&mut s, "cam.post", json!({"setup": setup}));
    let program = gcode.join("OP50").join("1234-501.a_OP50-2B.nc");
    assert_eq!(r["program"], json!(program.to_string_lossy()), "{r}");
    assert!(std::fs::read_to_string(&program).unwrap().contains("O05002"));
    let _ = std::fs::remove_dir_all(gcode.parent().unwrap().parent().unwrap());
}

/// The scratch `G-Code` folder of part 123456, set as the job's.
fn job_folder(s: &mut Session, name: &str) -> PathBuf {
    let gcode = scratch(name).join("123456").join("G-Code");
    std::fs::create_dir_all(&gcode).unwrap();
    run(s, "cam.job.set", json!({"op": 50, "sheet_folder": gcode.to_string_lossy()}));
    gcode
}

/// A second setup like the first, called `name`.
pub(crate) fn second_setup(s: &mut Session, setup: &str, name: &str) -> String {
    let m = std::sync::Arc::make_mut(&mut s.doc_mut().manufacture);
    let mut second = m.setups.iter().find(|x| x.id == setup).unwrap().clone();
    second.id = "second".into();
    second.name = name.into();
    for (i, op) in second.operations.iter_mut().enumerate() {
        op.id = format!("second-{i}");
    }
    m.setups.push(second);
    "second".into()
}

#[test]
fn two_setups_of_one_op_are_said_in_red_and_never_share_a_number() {
    let (mut s, setup, _) = session_with_setup("Setup 1");
    with_machine(&mut s, &setup);
    let second = second_setup(&mut s, &setup, "Setup 2");
    let gcode = job_folder(&mut s, "same-op");
    let red = |r: &Value, other: &str| {
        r["alerts"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(Value::as_str)
            .any(|a| a.contains(other) && a.contains("123456_OP50") && a.contains("OP50-2"))
    };
    let r = run(&mut s, "cam.post", json!({"setup": setup}));
    assert!(red(&r, "Setup 2"), "{r}");
    assert!(std::fs::read_to_string(r["program"].as_str().unwrap()).unwrap().contains("O05001"));
    let r = run(&mut s, "cam.post", json!({"setup": second}));
    assert!(red(&r, "Setup 1"), "{r}");
    assert!(std::fs::read_to_string(r["program"].as_str().unwrap()).unwrap().contains("O05002"), "the next free number");
    assert!(r["warnings"].as_array().unwrap().iter().any(|w| w.as_str().unwrap().contains("O05001 is already another setup's")), "{r}");
    // Named apart, nothing is said.
    let m = std::sync::Arc::make_mut(&mut s.doc_mut().manufacture);
    for (x, name) in m.setups.iter_mut().zip(["OP50-1", "OP50-2"]) {
        x.name = name.into();
    }
    let r = run(&mut s, "cam.post", json!({"setup": second}));
    assert!(!r["alerts"].to_string().contains("same program name"), "{r}");
    assert!(r["program"].as_str().unwrap().ends_with("123456_OP50-2.nc"), "{r}");
    let _ = std::fs::remove_dir_all(gcode.parent().unwrap().parent().unwrap());
}

/// One op on two machines keeps its name and number for both: the first's program stays in the op's
/// folder, the second's goes in a folder of its machine there (George, 2026-12-27).
#[test]
fn a_copy_of_an_op_for_another_machine_posts_in_a_folder_of_its_machine() {
    let (mut s, setup, _) = session_with_setup("OP50");
    with_machine(&mut s, &setup);
    let second = second_setup(&mut s, &setup, "OP50");
    second_setup(&mut s, &setup, "OP60");
    let gcode = job_folder(&mut s, "two-machines");
    let m = std::sync::Arc::make_mut(&mut s.doc_mut().manufacture);
    m.machines.push(solidcraft_doc::manufacture::model::Machine { id: "vm".into(), name: "Haas VM-3".into(), ..vf2() });
    let [_, two, last] = m.setups.as_mut_slice() else { panic!("three setups") };
    (two.copy_of, two.machine, two.op_number) = (Some(setup.clone()), Some("vm".into()), Some(50));
    // Both are made under one id.
    (last.id, last.op_number) = ("last".into(), Some(60));
    for op in &mut last.operations {
        op.id = format!("last-{}", op.id);
    }
    let quiet = |r: &Value| !says(r, "alerts", "same program name") && !says(r, "alerts", "another setup's") && !says(r, "warnings", "another setup's");

    // The second machine's first, with no folder of the op there yet.
    let own = gcode.join("OP50").join("VM-3");
    let r = run(&mut s, "cam.post", json!({"setup": second, "post_as": "proven"}));
    assert_eq!(r["program"], json!(own.join("123456_OP50.nc").to_string_lossy()), "{r}");
    assert!(quiet(&r) && own.join("Setup sheet/123456_OP50.sheet.json").is_file(), "{r}");
    let theirs = std::fs::read(own.join("123456_OP50.nc")).unwrap();
    let r = run(&mut s, "cam.post", json!({"setup": setup, "post_as": "proven"}));
    assert_eq!(r["program"], json!(gcode.join("OP50").join("123456_OP50.nc").to_string_lossy()), "{r}");
    assert!(quiet(&r), "{r}");
    assert_eq!(std::fs::read(own.join("123456_OP50.nc")).unwrap(), theirs, "the other machine's is as it was");
    // The other way round: the first machine's is there already, and neither its program nor its sheet
    // is moved or written again by the second's.
    let first = [gcode.join("OP50/123456_OP50.nc"), gcode.join("OP50/Setup sheet/123456_OP50.sheet.json")];
    let before = first.each_ref().map(|f| std::fs::read(f).unwrap());
    std::fs::remove_dir_all(&own).unwrap();
    let r = run(&mut s, "cam.post", json!({"setup": second, "post_as": "proven"}));
    assert!(quiet(&r) && own.join("123456_OP50.nc").is_file() && own.join("Setup sheet/123456_OP50.sheet.json").is_file(), "{r}");
    assert_eq!(first.each_ref().map(|f| std::fs::read(f).unwrap()), before, "the first machine's program and sheet are as they were");
    assert!(!gcode.join("Archive G-code").exists() && !gcode.join("OP50/Archive G-code").exists(), "nothing was archived");
    for id in [&setup, &second] {
        let r = run(&mut s, "cam.post", json!({"setup": id}));
        assert!(std::fs::read_to_string(r["program"].as_str().unwrap()).unwrap().contains("O05001"), "{r}");
    }
    let r = run(&mut s, "cam.post", json!({"setup": "last"}));
    assert!(quiet(&r) && std::fs::read_to_string(r["program"].as_str().unwrap()).unwrap().contains("O06001"), "{r}");

    // A number typed for the second machine's is one more of the job's: the op that would have it gets
    // another and says so, and the first machine's keeps its own.
    run(&mut s, "cam.program.create", json!({"setup": second, "name": "", "number": 6001}));
    let r = run(&mut s, "cam.post", json!({"setup": "last"}));
    assert!(says(&r, "warnings", "O06001 is already another setup's"), "{r}");
    assert!(!std::fs::read_to_string(r["program"].as_str().unwrap()).unwrap().contains("O06001"), "{r}");
    for (id, number) in [(&setup, "O05001"), (&second, "O06001")] {
        let r = run(&mut s, "cam.post", json!({"setup": id}));
        assert!(quiet(&r) && std::fs::read_to_string(r["program"].as_str().unwrap()).unwrap().contains(number), "{r}");
    }

    // A copy with no machine has no folder of its own: it would post over the first, and that is said.
    std::sync::Arc::make_mut(&mut s.doc_mut().manufacture).setups[1].machine = None;
    let r = run(&mut s, "cam.post", json!({"setup": setup}));
    assert!(says(&r, "alerts", "same program name"), "{r}");
    let _ = std::fs::remove_dir_all(gcode.parent().unwrap().parent().unwrap());
}

/// OP50.a is another piece of the part: the letter on the part, its own folder spelled as the shop
/// has it, and the same O number as OP50 (George, 2026-12-24, proshop-project #27).
#[test]
fn an_op_with_a_letter_posts_as_its_own_piece() {
    use solidcraft_cam_sheet::job_file::JobOp;
    let (mut s, setup, _) = session_with_setup("123456_OP50-1A");
    with_machine(&mut s, &setup);
    let second = second_setup(&mut s, &setup, "123456.a_OP50-1A");
    let gcode = job_folder(&mut s, "lettered-op");
    s.cam_job.ops = [None, Some("A")].map(|l| JobOp { op: 50, letter: l.map(String::from), ..JobOp::default() }).to_vec();
    for (setup, folder, name) in [(&setup, "OP50", "123456_OP50"), (&second, "OP50.A", "123456.a_OP50")] {
        let r = run(&mut s, "cam.post", json!({"setup": setup}));
        let program = gcode.join(folder).join(format!("{name}.nc"));
        assert_eq!(r["program"], json!(program.to_string_lossy()), "{r}");
        let text = std::fs::read_to_string(&program).unwrap();
        // The control reads capitals only, so the first line is in them.
        assert!(text.contains("O05001") && text.contains(&name.to_ascii_uppercase()), "{text}");
        assert!(!r["warnings"].to_string().contains("O05001") && !r["alerts"].to_string().contains("same program name"), "{r}");
    }
    // With only OP50.A on the Work Order, a setup that doesn't say so is filed as OP50, and that is said.
    s.cam_job.ops.remove(0);
    let r = run(&mut s, "cam.post", json!({"setup": setup}));
    assert!(r["warnings"].to_string().contains("has OP50.A but no plain OP50"), "{r}");
    let _ = std::fs::remove_dir_all(gcode.parent().unwrap().parent().unwrap());
}

#[test]
fn a_hand_loaded_tools_program_never_takes_another_setups_number() {
    let (mut s, setup, op) = session_with_setup("OP50-1");
    with_machine(&mut s, &setup);
    second_setup(&mut s, &setup, "OP50-2");
    // A second operation in the first setup, with a tool loaded by hand.
    let m = std::sync::Arc::make_mut(&mut s.doc_mut().manufacture);
    let mut big = m.tools.iter().find(|t| t.id == "em10").unwrap().clone();
    big.id = "big".into();
    big.number = 40;
    big.manual_tool_change = true;
    m.tools.push(big);
    let first = m.setups.iter_mut().find(|x| x.id == setup).unwrap();
    let mut by_hand = first.operations.iter().find(|o| o.id == op).unwrap().clone();
    by_hand.id = "by-hand".into();
    by_hand.tool = "big".into();
    first.operations.push(by_hand);
    let su = s.doc.manufacture.setup(&setup).unwrap().clone();
    let names = crate::cmd::manufacture_program_names::program_names(&s, &su, None, None).unwrap();
    assert_eq!(names.numbers, vec![5001, 5003], "OP50-2 keeps O05002");
    assert!(names.others.contains(&5002) && names.alerts.is_empty(), "{names:?}");
    let mut hand = hand_path("by-hand");
    hand.tool = "big".into();
    let programs = post_program(&s.doc.manufacture, &su, &names.numbers, &names.others, "OP50", &[hand_path(&op), hand], None).unwrap();
    assert_eq!(programs.iter().map(|p| p.number).collect::<Vec<_>>(), vec![5001, 5003]);
    assert!(programs[1].text.contains("O05003"), "{}", programs[1].text);
    // A number typed for this post that is another setup's is said in red; the 9000s are refused.
    let typed = crate::cmd::manufacture_program_names::program_names(&s, &su, None, Some(5002)).unwrap();
    assert!(typed.alerts.iter().any(|a| a.contains("O05002")), "{typed:?}");
    assert!(crate::cmd::manufacture_program_names::program_names(&s, &su, None, Some(9810)).is_err());
}

#[test]
fn the_job_goes_with_its_design_not_with_the_next_one() {
    let mut s = Session::default();
    let job = json!({"part": "A", "sheet_folder": "/k/Customer/A/G-Code"});
    run(&mut s, "cam.job.set", job);
    // The design the window was opened for comes into the empty window: it has the job.
    let mut a = Session::default();
    run(&mut a, "solid.box", json!({"length": 40, "width": 30, "height": 20}));
    s.replace_design(a);
    assert_eq!(s.cam_job.part_number.as_deref(), Some("A"));
    // Closed, and another opened by hand: no job.
    s.replace_design(Session::default());
    assert!(s.cam_job.is_empty(), "{:?}", s.cam_job);
}

#[test]
fn an_operation_with_no_toolpath_is_left_out_in_red_and_the_rest_is_posted() {
    let (mut s, setup, op) = session_with_setup("OP20");
    with_machine(&mut s, &setup);
    // A second operation whose tool is not in the program: its toolpath can't be made.
    let m = std::sync::Arc::make_mut(&mut s.doc_mut().manufacture);
    let su = m.setups.iter_mut().find(|x| x.id == setup).unwrap();
    let mut ghost = su.operations.iter().find(|o| o.id == op).unwrap().clone();
    ghost.id = "ghost".into();
    ghost.name = "Ghost face".into();
    ghost.tool = "not-here".into();
    su.operations.push(ghost);
    let dir = scratch("left-out");
    let path = dir.join("a.nc");
    let r = run(&mut s, "cam.post", json!({"setup": setup, "path": path.to_string_lossy()}));
    assert_eq!(r["held"], json!(false), "{r}");
    assert!(r["alerts"].as_array().unwrap().iter().any(|a| a.as_str().unwrap().starts_with("Ghost face has no toolpath, so it is left out")), "{r}");
    assert!(std::fs::read_to_string(&path).unwrap().contains("O02001"), "the rest is posted");
    // Simulate says the same and checks the rest.
    let sim = run(&mut s, "cam.simulate", json!({"setup": setup}));
    assert!(sim["alerts"].as_array().unwrap().iter().any(|a| a.as_str().unwrap().contains("Ghost face has no toolpath")), "{sim}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_setup_whose_stock_cannot_be_made_is_said_in_red_and_posted() {
    let (mut s, setup, _) = session_with_setup("OP20");
    with_machine(&mut s, &setup);
    // A box stock with no height: the simulation can't make it, so nothing is cut.
    let m = std::sync::Arc::make_mut(&mut s.doc_mut().manufacture);
    let su = m.setups.iter_mut().find(|x| x.id == setup).unwrap();
    match &mut su.stock {
        Stock::Box { min, max, .. } => max[2] = min[2],
        other => *other = Stock::Box { min: [0.0; 3], max: [10.0, 10.0, 0.0], tenon: None },
    }
    let said =
        |v: &Value| v["alerts"].as_array().unwrap().iter().any(|a| a.as_str().unwrap().starts_with("OP20 could not be simulated against the stock"));
    let sim = run(&mut s, "cam.simulate", json!({"setup": setup}));
    assert!(said(&sim), "{sim}");
    let dir = scratch("stock-not-run");
    let path = dir.join("a.nc");
    let r = run(&mut s, "cam.post", json!({"setup": setup, "path": path.to_string_lossy()}));
    assert!(said(&r), "{r}");
    assert!(path.is_file(), "written all the same");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A hole filled on the casting stock's copy, then taken off the part: the copy no longer has a
/// hole to fill, and nobody can say the stock is the casting any more (Verify Vera, 2026-12-23).
#[test]
fn a_casting_change_that_no_longer_works_is_red_on_every_operation_that_starts_from_it() {
    const IN: f64 = 25.4;
    let mut s = Session::default();
    run(&mut s, "document.units", json!({"units": "in"}));
    run(&mut s, "solid.box", json!({"length": "3 in", "width": "2 in", "height": "0.75 in", "corner": [0, 0, 0], "body_name": "Part"}));
    run(&mut s, "solid.hole", json!({"position": [1.5 * IN, IN, 0.75 * IN], "diameter": "0.8 in"}));
    let hole = s.doc.features.last().unwrap().id;
    let copy = run(&mut s, "cam.stock.copy_part", json!({"bodies": ["Part"]}))["bodies"][0].clone();
    let wall = {
        let st = s.model.state();
        let b = st.body(copy.as_str().unwrap()).unwrap();
        let i = (0..b.body.face_count())
            .find(|i| matches!(solidcraft_kernel::face_surface(&b.body, *i), Some(solidcraft_kernel::FaceSurface::Cylinder { .. })))
            .unwrap();
        format!("{}::{}", copy.as_str().unwrap(), solidcraft_doc::naming::face_names(b)[i])
    };
    run(&mut s, "cam.stock.fill_holes", json!({"faces": [wall]}));
    run(&mut s, "cam.tools.add", json!({"tools": [end_mill()]}));
    let first = run(&mut s, "cam.setup.create", json!({"name": "OP50", "stock": {"kind": "body", "body": copy}}))["setup"].clone();
    let second = run(&mut s, "cam.setup.create", json!({"name": "OP60", "stock": {"kind": "from_setup", "setup": first}}))["setup"].clone();
    let mut ops = Vec::new();
    for setup in [&first, &second] {
        let made = json!({"setup": setup, "tool": "em10", "kind": face(), "spindle_rpm": 9000.0, "cutting_feed": 600.0, "plunge_feed": 300.0});
        ops.push(run(&mut s, "cam.operation.create", made)["operation"].clone());
    }
    for su in &mut std::sync::Arc::make_mut(&mut s.doc_mut().manufacture).setups {
        su.part_bodies.clear();
    }
    with_machine(&mut s, first.as_str().unwrap());
    run(&mut s, "cam.setup.update", json!({"setup": second, "machine": "vf2ss"}));
    let said = "OP50's stock: \"Filled 0.800 in hole\" no longer works";
    let red = |s: &mut Session, op: &Value| {
        run(s, "cam.operation.generate", json!({"operation": op}));
        let t = run(s, "cam.toolpath", json!({"operation": op, "moves": false}));
        t["toolpath"]["findings"].to_string().contains("stock_change_broken")
    };
    for op in &ops {
        assert!(!red(&mut s, op), "the fill works");
    }
    run(&mut s, "timeline.delete", json!({"features": [hole]}));
    let dir = scratch("casting-broken");
    for (op, setup) in ops.iter().zip([&first, &second]) {
        assert!(red(&mut s, op), "{op}");
        let path = dir.join(format!("{}.nc", setup.as_str().unwrap()));
        let posted = run(&mut s, "cam.post", json!({"setup": setup, "path": path.to_string_lossy()}));
        let simulated = run(&mut s, "cam.simulate", json!({"setup": setup}));
        for v in [&posted, &simulated] {
            let lines = v["alerts"].as_array().unwrap().iter().filter(|a| a.as_str().unwrap().starts_with(said)).count();
            assert_eq!(lines, 1, "{v}");
        }
        assert!(path.is_file(), "it still posts");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_operation_the_post_leaves_out_is_said_first_in_red_and_the_rest_is_posted() {
    let (mut s, setup, op) = session_with_setup("OP20");
    with_machine(&mut s, &setup);
    // A second face with no spindle speed: no correct code, so it is left out with a comment
    // where it would have been (#314), and the first face is posted.
    let m = std::sync::Arc::make_mut(&mut s.doc_mut().manufacture);
    let su = m.setups.iter_mut().find(|x| x.id == setup).unwrap();
    let mut stopped = su.operations.iter().find(|o| o.id == op).unwrap().clone();
    stopped.id = "stopped".into();
    stopped.name = "No speed face".into();
    stopped.spindle_rpm = 0.0;
    su.operations.push(stopped);
    let dir = scratch("post-left-out");
    let path = dir.join("a.nc");
    let r = run(&mut s, "cam.post", json!({"setup": setup, "path": path.to_string_lossy()}));
    let alerts: Vec<&str> = r["alerts"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
    assert!(alerts.first().is_some_and(|a| a.starts_with("No speed face is left out of the program: ")), "{r}");
    let program = std::fs::read_to_string(&path).unwrap();
    assert!(program.contains("O02001") && program.contains("LEFT OUT"), "{program}");
    let sheet = std::fs::read_to_string(dir.join("Setup sheet").join("a.sheet.json")).unwrap();
    assert!(sheet.contains("WARNING: No speed face is left out of the program"), "the sheet says it: {sheet}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_setup_finding_is_said_in_red_on_post_and_simulate() {
    use solidcraft_doc::manufacture::model::SetupFinding;
    let (mut s, setup, _) = session_with_setup("OP20");
    with_machine(&mut s, &setup);
    let m = std::sync::Arc::make_mut(&mut s.doc_mut().manufacture);
    let su = m.setups.iter_mut().find(|x| x.id == setup).unwrap();
    su.findings.push(SetupFinding::FixtureMissing { fixture: "vise-1".into() });
    // A jaw set picked for the stock is a plain sheet line, never red.
    su.findings.push(SetupFinding::JawSetPicked { fixture: "vise-1".into(), set: "gripper".into() });
    let lines = super::setup_lines(su, None, solidcraft_cam_sheet::DisplayUnits::Inches);
    assert_eq!(lines.len(), 1, "{lines:?}");
    let picked = |v: &Value| v["alerts"].as_array().unwrap().iter().any(|a| a.as_str().unwrap().contains("gripper jaws"));
    let said =
        |v: &Value| v["alerts"].as_array().unwrap().iter().any(|a| a.as_str().unwrap().starts_with("Fixture vise-1 is not in the fixture library"));
    let sim = run(&mut s, "cam.simulate", json!({"setup": setup}));
    assert!(said(&sim) && !picked(&sim), "{sim}");
    let dir = scratch("setup-finding");
    let path = dir.join("a.nc");
    let r = run(&mut s, "cam.post", json!({"setup": setup, "path": path.to_string_lossy()}));
    assert!(said(&r) && !picked(&r), "{r}");
    assert!(path.is_file());
    // The sheet still says to fit them.
    let sheet = std::fs::read_to_string(dir.join("Setup sheet").join("a.sheet.json")).unwrap();
    assert!(sheet.contains("gripper jaws, picked for this stock"), "{sheet}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn posting_to_a_path_writes_beside_it() {
    let (mut s, setup, _) = session_with_setup("Setup 1");
    with_machine(&mut s, &setup);
    let dir = scratch("path");
    let file = dir.join("first try.nc");
    let r = run(&mut s, "cam.post", json!({"setup": setup, "path": file.to_string_lossy(), "program_number": 1234}));
    assert_eq!(r["sheet"], json!(dir.join("Setup sheet").join("first try.sheet.json").to_string_lossy()));
    assert!(dir.join("Setup sheet").join("first try.sheet.json").is_file());
    assert!(std::fs::read_to_string(dir.join("first try.nc")).unwrap().contains("O01234"));
    // A folder named in `path` is never made.
    let e = refused(&mut s, "cam.post", json!({"setup": setup, "path": dir.join("new").join("a.nc").to_string_lossy(), "program_number": 1}));
    assert!(e.contains("does not exist"), "{e}");
    assert!(!dir.join("new").exists());
    let _ = std::fs::remove_dir_all(&dir);
}

/// George, 2026-12-08: Post goes through and says what is wrong. No op number is no reason to
/// refuse: the program gets a number no other setup has and a folder of its own, said in red.
#[test]
fn a_setup_with_no_op_number_still_posts() {
    let (mut s, setup, _) = session_with_setup("Setup 1");
    with_machine(&mut s, &setup);
    let gcode = scratch("no-op");
    run(&mut s, "cam.job.set", json!({"sheet_folder": gcode.to_string_lossy()}));
    let said = |r: &Value| r["alerts"].as_array().unwrap().iter().any(|a| a.as_str().unwrap().contains("no op number on Setup 1: posted as O00001"));
    let r = run(&mut s, "cam.post", json!({"setup": setup}));
    assert!(said(&r), "{r}");
    let file = std::path::PathBuf::from(r["program"].as_str().unwrap());
    assert_eq!(file.parent().unwrap(), gcode.join("No op number"));
    assert!(std::fs::read_to_string(&file).unwrap().contains("O00001"));
    // With a path but no number, the same number and the same line.
    let r = run(&mut s, "cam.post", json!({"setup": setup, "path": gcode.join("mine.nc").to_string_lossy()}));
    assert!(said(&r), "{r}");
    assert!(std::fs::read_to_string(gcode.join("mine.nc")).unwrap().contains("O00001"));
    // A second setup with no op number never takes the first one's.
    let mut other = s.doc.manufacture.setups[0].clone();
    other.id = "second".into();
    other.name = "Setup 2".into();
    let names = |s: &Session, x: &solidcraft_doc::manufacture::model::Setup| {
        super::super::manufacture_program_names::program_names(s, x, None, None).unwrap().numbers
    };
    std::sync::Arc::make_mut(&mut s.doc_mut().manufacture).setups.push(other.clone());
    let first = s.doc.manufacture.setups[0].clone();
    assert_eq!((names(&s, &first), names(&s, &other)), (vec![1], vec![2]));
    let _ = std::fs::remove_dir_all(&gcode);
}

#[test]
fn posting_refuses_what_it_cannot_file() {
    let (mut s, setup, _) = session_with_setup("Setup 1");
    // No machine on the setup: refused, saying how to fix it.
    let dir = scratch("no-machine");
    let e = refused(&mut s, "cam.post", json!({"setup": setup, "path": dir.join("a.nc").to_string_lossy(), "program_number": 1}));
    assert!(e.contains("no machine"), "{e}");
    assert!(std::fs::read_dir(&dir).unwrap().next().is_none(), "nothing written");
    let _ = std::fs::remove_dir_all(&dir);
    with_machine(&mut s, &setup);
    // No sheet folder and no path.
    let e = refused(&mut s, "cam.post", json!({"setup": setup, "program_number": 1}));
    assert!(e.contains("sheet folder"), "{e}");
    let gcode = scratch("missing-folder");
    // A sheet folder that does not exist is never made.
    let missing = gcode.join("not here");
    run(&mut s, "cam.job.set", json!({"sheet_folder": missing.to_string_lossy(), "op": 30}));
    let e = refused(&mut s, "cam.post", json!({"setup": setup}));
    assert!(e.contains("does not exist"), "{e}");
    assert!(!missing.exists());
    // Hostile numbers and paths.
    for n in [0u32, 100_000] {
        let e = refused(&mut s, "cam.post", json!({"setup": setup, "program_number": n}));
        assert!(e.contains("program_number"), "{e}");
    }
    refused(&mut s, "cam.post", json!({"setup": setup, "path": "a\u{0}b.nc"}));
    refused(&mut s, "cam.post", json!({"setup": setup, "path": ""}));
    refused(&mut s, "cam.post", json!({"setup": setup, "path": gcode.join("x.sheet.json").to_string_lossy()}));
    refused(&mut s, "cam.post", json!({"setup": setup, "machine": "nope", "path": gcode.join("x.nc").to_string_lossy()}));
    refused(&mut s, "cam.post", json!({"setup": "nope"}));
    let _ = std::fs::remove_dir_all(&gcode);
}

#[test]
fn a_setup_with_nothing_to_cut_is_not_posted() {
    let (mut s, setup, op) = session_with_setup("OP10");
    run(&mut s, "cam.operation.update", json!({"operation": op, "suppressed": true}));
    let dir = scratch("suppressed");
    let e = refused(&mut s, "cam.post", json!({"setup": setup, "path": dir.join("a.nc").to_string_lossy()}));
    assert!(e.contains("no toolpaths"), "{e}");
    assert!(std::fs::read_dir(&dir).unwrap().next().is_none(), "nothing written");
    let _ = std::fs::remove_dir_all(&dir);
}

/// George, 2026-12-24: the main machining op always starts at 50, sometimes a pre-op at 40.
#[test]
fn a_new_setup_starts_at_op_50_and_goes_on_from_the_last_one() {
    let mut s = Session::default();
    s.execute("solid.box", &json!({"length": 40, "width": 30, "height": 20})).unwrap();
    let add = |s: &mut Session, params: Value| s.execute("cam.setup.create", &params).unwrap();
    assert_eq!(next_op_number(&s, 50), 50);
    assert_eq!(next_op_number(&s, 10), 10, "a shop that starts at 10");
    add(&mut s, json!({"op_number": 40}));
    assert_eq!(next_op_number(&s, 50), 50, "after a pre-op comes the main op");
    add(&mut s, json!({"op_number": 50}));
    assert_eq!(next_op_number(&s, 50), 60);
    // A number typed in between goes on at the next ten, and one in the name counts too.
    add(&mut s, json!({"name": "OP65 back"}));
    assert_eq!(next_op_number(&s, 50), 70);
    // A pre-op made last does not give the main op's number twice.
    add(&mut s, json!({"op_number": 45}));
    assert_eq!(next_op_number(&s, 50), 60);
}

/// With a Work Order loaded its own op numbers come first.
#[test]
fn a_new_setup_takes_the_work_orders_op_numbers() {
    let mut s = Session::default();
    s.execute("solid.box", &json!({"length": 40, "width": 30, "height": 20})).unwrap();
    let plan = |op: u32| solidcraft_cam_sheet::PlannedMachine { op: Some(op), resource: "VF-2SS".into() };
    s.cam_job.machines = vec![plan(75), plan(40), plan(50)];
    assert_eq!(next_op_number(&s, 50), 40);
    s.cam_job.op_number = Some(50);
    assert_eq!(next_op_number(&s, 50), 50, "the op the Work Order was opened on");
    s.execute("cam.setup.create", &json!({"op_number": 50})).unwrap();
    assert_eq!(next_op_number(&s, 50), 75);
    s.execute("cam.setup.create", &json!({"op_number": 75})).unwrap();
    assert_eq!(next_op_number(&s, 50), 80);
}

#[test]
fn the_op_number_comes_from_the_setup_then_its_name_then_the_job() {
    let (s, setup, _) = session_with_setup("Op50 finish");
    let mut setup = s.doc.manufacture.setup(&setup).unwrap().clone();
    let job = JobContext { op_number: Some(70), ..JobContext::default() };
    assert_eq!(op_number(&setup, &job), Some(50));
    setup.op_number = Some(40);
    assert_eq!(op_number(&setup, &job), Some(40));
    setup.op_number = None;
    setup.name = "Rough".into();
    assert_eq!(op_number(&setup, &job), Some(70));
    assert_eq!(op_number(&setup, &JobContext::default()), None);
}

#[test]
fn toolpaths_come_back_whole_from_their_shared_copies() {
    let p = hand_path("op-1");
    assert_eq!(owned(vec![("op-1".into(), Arc::new(p.clone()))]), vec![p]);
}

#[test]
fn the_sheet_is_stamped_in_utc() {
    assert_eq!(iso_utc(0), "1970-01-01T00:00:00Z");
    // 2000-02-29 12:34:56 UTC, a leap day in a century leap year.
    assert_eq!(iso_utc(951_827_696), "2000-02-29T12:34:56Z");
    assert_eq!(iso_utc(1_796_428_800), "2026-12-05T00:00:00Z");
}

/// A Haas VF-2SS as the post's own tests describe it (three linear axes, `haas-ngc`).
pub(crate) fn vf2() -> solidcraft_doc::manufacture::model::Machine {
    use solidcraft_doc::manufacture::model::{Axis, AxisKind, Machine, RotaryLimits};
    let axis = |address, direction| Axis {
        address,
        kind: AxisKind::Linear,
        direction,
        pivot: [0.0; 3],
        limits: RotaryLimits { min: None, max: None },
        model: None,
        near_limit: None,
    };
    Machine {
        id: "vf2ss".into(),
        name: "Haas VF-2SS".into(),
        post: "haas-ngc".into(),
        head_axes: vec![],
        table_axes: vec![axis('X', [1.0, 0.0, 0.0]), axis('Y', [0.0, 1.0, 0.0]), axis('Z', [0.0, 0.0, 1.0])],
        max_spindle_rpm: 12_000.0,
        max_feed: 25_400.0,
        rapid_feed: 35_560.0,
        tool_change_position: None,
        tcpc: false,
        dynamic_work_offset: false,
        models: vec![],
        rapid: Default::default(),
        spindle_gauge: [0.0; 3],
        pivot_measured: false,
        post_defaults: Default::default(),
        home_centre: None,
        proshop_resources: vec![],
        tool_library: None,
        tool_setter: None,
        timing: Default::default(),
        table: None,
    }
}

#[test]
fn simulating_finds_a_rapid_through_the_stock() {
    let (mut s, setup, op) = session_with_setup("OP20");
    let mut setup = s.doc.manufacture.setup(&setup).unwrap().clone();
    // A 40 x 30 x 20 box of stock from the origin up; the hand path rapids to Z 10 and then feeds.
    setup.stock = Stock::Box { min: [-5.0, -5.0, 0.0], max: [45.0, 35.0, 20.0], tenon: None };
    let fine = vec![hand_path(&op)];
    let mut through = hand_path(&op);
    // A rapid straight across the stock 5 mm below its top.
    through.moves.push(mv(MoveKind::Rapid, [30.0, 20.0, 15.0], 0.0));
    put_setup(&mut s, &setup);
    let found = stock_of(&s, &setup, vec![through]);
    assert!(found.issues.iter().any(|i| i.kind == "rapid_into_stock" && i.operation == op), "{found:?}");
    assert!(found.unchecked.is_empty() && found.notes.is_empty(), "{found:?}");
    // The feed moves alone cut what they meet and report nothing about rapids.
    let found = stock_of(&s, &setup, fine.clone());
    assert!(found.issues.iter().all(|i| i.kind != "rapid_into_stock"), "{found:?}");
    // A stock body that is not in the design: nothing is claimed checked.
    setup.stock = Stock::Body { body: "Gone".into(), also: Vec::new(), tenon: None };
    put_setup(&mut s, &setup);
    let found = stock_of(&s, &setup, fine);
    assert!(found.unchecked.iter().any(|w| w.contains("Gone")), "{found:?}");
}

#[test]
fn a_tool_that_is_not_center_cutting_feeding_straight_down_into_stock_is_one_red_line() {
    let (mut s, setup, op) = session_with_setup("OP20");
    let mut setup = s.doc.manufacture.setup(&setup).unwrap().clone();
    setup.stock = Stock::Box { min: [-5.0, -5.0, 0.0], max: [45.0, 35.0, 20.0], tenon: None };
    put_setup(&mut s, &setup);
    let feed = |x: f64, y: f64, z: f64| mv(MoveKind::Linear, [x, y, z], 300.0);
    let mut path = hand_path(&op);
    // Down 2 mm beside each other twice, and once more where the first slot already is.
    path.moves = vec![
        mv(MoveKind::Rapid, [10.0, 10.0, 25.0], 0.0),
        feed(10.0, 10.0, 18.0),
        feed(30.0, 10.0, 18.0),
        mv(MoveKind::Rapid, [30.0, 10.0, 25.0], 0.0),
        mv(MoveKind::Rapid, [10.0, 25.0, 25.0], 0.0),
        feed(10.0, 25.0, 17.0),
        feed(30.0, 25.0, 17.0),
        mv(MoveKind::Rapid, [30.0, 25.0, 25.0], 0.0),
        mv(MoveKind::Rapid, [20.0, 10.0, 25.0], 0.0),
        feed(20.0, 10.0, 18.0),
    ];
    let said = |s: &Session, path: &Toolpath| -> Vec<SimulationIssue> {
        stock_of(s, &setup, vec![path.clone()]).issues.into_iter().filter(|i| i.kind == PLUNGES).collect()
    };
    // Nothing says this end mill can't: a plunge is what it's for.
    assert!(said(&s, &path).is_empty());
    let center = |s: &mut Session, cuts: bool| {
        std::sync::Arc::make_mut(&mut s.doc_mut().manufacture).tools[0].centre_cutting = Some(cuts);
    };
    center(&mut s, false);
    let found = said(&s, &path);
    assert_eq!(found.len(), 1, "{found:?}");
    let (words, deep) = (found[0].message.as_str(), found[0].depth.unwrap_or(0.0));
    assert!(words.contains(", 2 moves from move 2 on: feeds straight down into stock with a tool that isn't center cutting, "), "{found:?}");
    assert!((deep - 3.0).abs() < 0.1 && words.ends_with(" mm deep"), "{found:?}");
    assert_eq!((found[0].move_index, found[0].also_at.as_slice()), (Some(1), [5].as_slice()), "{found:?}");
    assert!(crate::cmd::manufacture_stock_check::holds(&found[0].kind) && !found[0].may_touch);
    // Post, before any stock check, says the same of the setup's first toolpath from its moves alone.
    let glance = |s: &Session, setup: &solidcraft_doc::manufacture::model::Setup, path: &Toolpath| {
        let own = [(op.clone(), std::sync::Arc::new(path.clone()))];
        super::super::manufacture_stock_check::plunges_at_a_glance((&s.doc.manufacture, s.world_state().ok().as_deref()), setup, &own, DisplayUnits::Millimetres.into())
    };
    let quick = glance(&s, &setup, &path).unwrap();
    assert_eq!((&quick.message, quick.move_index, &quick.also_at), (&found[0].message, found[0].move_index, &found[0].also_at));
    let mut second = setup.clone();
    second.operations.insert(0, solidcraft_doc::manufacture::model::Operation { id: "before".into(), ..second.operations[0].clone() });
    assert!(glance(&s, &second, &path).is_none(), "what the one before it left isn't known");
    // Where making the toolpath already said so, it isn't said twice.
    let mut told = path.clone();
    told.findings.push(solidcraft_doc::manufacture::model::Finding {
        at: [10.0, 10.0, 18.0],
        kind: solidcraft_doc::manufacture::model::FindingKind::StraightIntoStock { depth: 2.0, no_ramp: false },
    });
    assert!(said(&s, &told).is_empty() && glance(&s, &setup, &told).is_none());
    center(&mut s, true);
    assert!(said(&s, &path).is_empty() && glance(&s, &setup, &path).is_none());
}

/// Writes `setup` (changed in a test) back into the design.
fn put_setup(s: &mut Session, setup: &solidcraft_doc::manufacture::model::Setup) {
    let m = std::sync::Arc::make_mut(&mut s.doc_mut().manufacture);
    if let Some(x) = m.setups.iter_mut().find(|x| x.id == setup.id) {
        *x = setup.clone();
    }
}

/// The stock check of `setup` (as it is in the design) with `paths` as its toolpaths.
fn stock_of(s: &Session, setup: &solidcraft_doc::manufacture::model::Setup, paths: Vec<Toolpath>) -> crate::cmd::manufacture_stock_check::StockCheck {
    let own: Vec<(String, Arc<Toolpath>)> = paths.into_iter().map(|t| (t.operation.clone(), Arc::new(t))).collect();
    crate::cmd::manufacture_stock_check::stock_check(s, &[(setup.id.clone(), own)], &|| false, DisplayUnits::Millimetres.into())
}

#[test]
fn posting_writes_a_haas_program_for_the_setups_machine() {
    let (mut s, setup, op) = session_with_setup("OP20");
    std::sync::Arc::make_mut(&mut s.doc_mut().manufacture).machines.push(vf2());
    let mut setup = s.doc.manufacture.setup(&setup).unwrap().clone();
    let paths = vec![hand_path(&op)];
    // No machine on the setup: refused, saying how to fix it.
    let e = post_program(&s.doc.manufacture, &setup, &[20], &Default::default(), "OP20", &paths, None).unwrap_err();
    assert!(e.contains("no machine"), "{e}");
    setup.machine = Some("vf2ss".into());
    let programs = post_program(&s.doc.manufacture, &setup, &[20], &Default::default(), "OP20 ACME-1234", &paths, None).unwrap();
    assert_eq!(programs.len(), 1);
    let text = &programs[0].text;
    assert!(text.contains("O00020"), "{text}");
    assert!(text.contains("T1") && text.contains("M06"), "{text}");
    assert!(text.contains("G54"), "{text}");
    // A post the program doesn't have is refused by name.
    let mut other = vf2();
    other.id = "x".into();
    other.post = "nope".into();
    std::sync::Arc::make_mut(&mut s.doc_mut().manufacture).machines.push(other);
    setup.machine = Some("x".into());
    assert!(post_program(&s.doc.manufacture, &setup, &[20], &Default::default(), "OP20", &paths, None).unwrap_err().contains("nope"));
}

#[test]
fn an_operation_that_cannot_be_generated_is_left_out_named_and_the_rest_posts() {
    let (mut s, setup, _) = session_with_setup("OP20");
    with_machine(&mut s, &setup);
    let bad = run(
        &mut s,
        "cam.operation.create",
        json!({"setup": setup, "tool": "em10", "name": "Pocket 9", "spindle_rpm": 9000.0, "cutting_feed": 600.0, "plunge_feed": 300.0,
               "kind": {"kind": "three_axis", "strategy": "pocket2d", "faces": ["Part::F999:nowhere"], "passes": face()["passes"].clone()}}),
    )["operation"]
        .as_str()
        .unwrap()
        .to_string();
    let dir = scratch("cannot-generate");
    // Posted all the same (George, 2026-12-08), the one left out named in red.
    let left_out =
        |v: &Value| v["alerts"].as_array().unwrap().iter().any(|a| a.as_str().unwrap().starts_with("Pocket 9 has no toolpath, so it is left out"));
    let r = run(&mut s, "cam.post", json!({"setup": setup, "path": dir.join("a.nc").to_string_lossy()}));
    assert!(left_out(&r), "{r}");
    assert!(dir.join("a.nc").is_file(), "the rest is written");
    // Simulate says the same.
    let sim = run(&mut s, "cam.simulate", json!({"setup": setup}));
    assert!(left_out(&sim), "{sim}");
    // Suppressed, it is not said any more.
    run(&mut s, "cam.operation.update", json!({"operation": bad, "suppressed": true}));
    let r = run(&mut s, "cam.post", json!({"setup": setup, "path": dir.join("a.nc").to_string_lossy()}));
    assert_eq!(r["programs"].as_array().unwrap().len(), 1, "{r}");
    assert!(!left_out(&r), "{r}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// The hand path turned onto the stock's +X face: plane X along WCS +Y, plane Z along WCS +X,
/// origin on that face (X 45) halfway up the stock; it rapids 5 mm off the face and feeds 1 mm in.
fn side_path(op: &str) -> Toolpath {
    let mut t = hand_path(op);
    // Within the UMC's 8,100 rpm (the post refuses more).
    t.spindle_rpm = 6000.0;
    t.work_plane = Some(([45.0, 0.0, 10.0], [0.0, 1.0, 0.0], [1.0, 0.0, 0.0]));
    t.moves = vec![
        mv(MoveKind::Rapid, [15.0, 0.0, 5.0], 0.0),
        mv(MoveKind::Linear, [15.0, 0.0, -1.0], 300.0),
        mv(MoveKind::Linear, [25.0, 0.0, -1.0], 300.0),
    ];
    t
}

#[test]
fn a_tilted_setup_posts_through_dwo_on_the_umc_and_simulates_in_its_plane() {
    let (mut s, setup, op) = session_with_setup("OP20");
    std::sync::Arc::make_mut(&mut s.doc_mut().manufacture).machines.push(solidcraft_cam_kinematics::umc_750());
    let mut setup = s.doc.manufacture.setup(&setup).unwrap().clone();
    setup.machine = Some("haas-umc-750".into());
    setup.stock = Stock::Box { min: [-5.0, -5.0, 0.0], max: [45.0, 35.0, 20.0], tenon: None };
    let paths = vec![side_path(&op)];
    let programs = post_program(&s.doc.manufacture, &setup, &[20], &Default::default(), "OP20", &paths, None).unwrap();
    let text = &programs[0].text;
    // The table turns B a quarter turn (its sign is the machine's B direction), then G254 runs the
    // plane's program in machine-aligned axes, and G255 cancels it before the rotaries go home.
    assert!(text.contains("G254") && text.contains("G255"), "{text}");
    assert!(text.contains("B90.") || text.contains("B-90."), "{text}");
    // Simulated in its plane: the 1 mm cut into the face is a cut, not a rapid into the stock.
    put_setup(&mut s, &setup);
    let found = stock_of(&s, &setup, paths);
    assert!(found.issues.iter().all(|i| i.kind != "rapid_into_stock"), "{found:?}");
}

/// Simulate says of a toolpath whose tool turns as it cuts that the machine's travel is Post's to
/// check, and nothing of one that keeps its axis, tilted or not.
#[test]
fn a_tool_that_turns_as_it_cuts_says_where_the_travel_is_checked() {
    let (s, setup, op) = session_with_setup("OP20");
    let setup = s.doc.manufacture.setup(&setup).unwrap();
    let mut turning = hand_path(&op);
    turning.moves.last_mut().unwrap().axis = [0.0, 0.6, 0.8];
    let note = |t: Toolpath| turns_while_cutting(setup, &[(op.clone(), Arc::new(t))]);
    assert_eq!(note(turning).unwrap(), "Face 1: the machine's travel is not checked here, only when the program is posted");
    assert!(note(hand_path(&op)).is_none() && note(side_path(&op)).is_none());
}

#[test]
fn a_tilted_setup_on_a_vertical_is_refused_in_plain_words() {
    let (mut s, setup, op) = session_with_setup("OP20");
    std::sync::Arc::make_mut(&mut s.doc_mut().manufacture).machines.push(vf2());
    let mut setup = s.doc.manufacture.setup(&setup).unwrap().clone();
    setup.machine = Some("vf2ss".into());
    let e = post_program(&s.doc.manufacture, &setup, &[20], &Default::default(), "OP20", &[side_path(&op)], None).unwrap_err();
    assert_eq!(e, "Haas VF-2SS has no rotary axes, so it cannot tilt the tool for Face 1 (3+2 or 5-axis): post this setup for a 5-axis machine");
}

#[test]
fn after_generate_simulate_times_the_real_toolpath_and_post_writes_its_program() {
    let (mut s, setup, op) = session_with_setup("OP20");
    with_machine(&mut s, &setup);
    let g = run(&mut s, "cam.operation.generate", json!({"setup": setup}));
    let cut = g["generated"][0]["stats"]["cutting_length"].as_f64().unwrap();
    assert!(cut > 0.0, "{g}");
    // Simulate reads the same toolpath Generate made: its cutting length, a time, and no
    // "has no toolpath yet".
    let r = run(&mut s, "cam.simulate", json!({"setup": setup}));
    assert_eq!(r["operations"][0]["operation"], json!(op));
    assert_eq!(r["operations"][0]["generated"], json!(true), "{r}");
    assert!((r["cutting_distance"].as_f64().unwrap() - cut).abs() < 1e-6, "{r}");
    assert!(r["cycle_time"].as_f64().unwrap() > 0.0, "{r}");
    assert!(r["cycle_time_leaves_out"].as_array().unwrap().iter().any(|w| w == "speeding up and slowing down"), "{r}");
    assert!(r["issues"].as_array().unwrap().iter().all(|i| i["kind"] != json!("not_generated")), "{r}");
    // Post writes the program beside its sheet, and the sheet names it.
    let dir = scratch("generated");
    let path = dir.join("OP20.nc");
    let p = run(&mut s, "cam.post", json!({"setup": setup, "path": path.to_string_lossy()}));
    assert_eq!(p["programs"].as_array().unwrap().len(), 1, "{p}");
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains("O02001") && text.contains("G54") && text.contains("S9000"), "{text}");
    let sheet = std::fs::read_to_string(dir.join("Setup sheet").join("OP20.sheet.json")).unwrap();
    assert!(sheet.contains("OP20.nc"), "{sheet}");
    // The posted time is the program's own, the same on the sheet, split by operation. This
    // machine's tool change time is not known, so it is named and not counted.
    let sheet: Value = serde_json::from_str(&sheet).unwrap();
    let time = &sheet["setups"][0]["program_time"];
    let parts = |v: &Value| ["feed_s", "rapid_s", "rotary_s", "tool_change_s", "dwell_s"].iter().map(|k| v[*k].as_f64().unwrap()).sum::<f64>();
    let posted = p["cycle_time"].as_f64().unwrap();
    assert!(posted > 0.0 && (parts(&time["total"]) - posted).abs() < 1e-6, "{p}");
    assert_eq!(sheet["setups"][0]["cycle_time"], p["cycle_time"]);
    assert!(time["sections"].as_array().unwrap().iter().any(|x| x["operation"] == json!(op)), "{time}");
    assert_eq!(p["operation_times"][0]["operation"], json!(op), "{p}");
    assert!(p["operation_times"][0]["feed"].as_f64().unwrap() > 0.0, "{p}");
    // The cutting is the toolpath's own, to the program's rounding.
    let (feed, made) = (time["total"]["feed_s"].as_f64().unwrap(), r["feed_time"].as_f64().unwrap());
    assert!((feed - made).abs() < 0.02 * made, "{feed} against {made}");
    assert_eq!(time["total"]["tool_change_s"], json!(0.0));
    let left_out = p["cycle_time_leaves_out"].as_array().unwrap();
    assert!(left_out.iter().any(|w| w.as_str().unwrap().starts_with("1 tool change (time not known")), "{left_out:?}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// The plate (`manufacture_toolpath` tests) with a 2D pocket on its floor (Z 15) set 1 mm below that
/// floor: the toolpath goes into the part under it.
fn too_deep_pocket() -> (Session, String) {
    use crate::cmd::manufacture_toolpath::tests::{add_op, floor_face, passes, plate};
    let (mut s, setup) = plate();
    let floor = floor_face(&s);
    let mut deep = passes(20.0, 14.0);
    let at = |z: f64| json!({"from": {"kind": "absolute"}, "offset": z});
    let bottom = json!({"from": {"kind": "face", "face": floor}, "offset": -1.0});
    deep["height_refs"] = json!({"top": at(20.0), "bottom": bottom, "clearance": at(35.0), "retract": at(25.0)});
    add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "pocket2d", "faces": [floor], "passes": deep}));
    with_machine(&mut s, &setup);
    (s, setup)
}

/// The plate (`manufacture_toolpath` tests) with a 2D contour along the foot of its pocket's walls
/// (Z 15), its bottom typed 1 mm below the floor: the toolpath goes into the part under it.
fn too_deep_contour() -> (Session, String) {
    use crate::cmd::manufacture_toolpath::tests::{add_op, part_edge, passes, plate};
    let (mut s, setup) = plate();
    let foot = |at: usize, v: f64| part_edge(&s, |p| ([p.x, p.y][at] - v).abs() < 1e-9 && (p.z - 15.0).abs() < 1e-9);
    let edges = [foot(0, 10.0), foot(1, 30.0), foot(0, 30.0), foot(1, 10.0)];
    add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "contour2d", "edges": edges, "passes": passes(20.0, 14.0), "side": "inside"}));
    with_machine(&mut s, &setup);
    (s, setup)
}

#[test]
fn a_gouge_into_the_part_is_listed_first_with_where_it_is() {
    for made in [too_deep_pocket, too_deep_contour] {
        lists_its_gouge_first(made());
    }
}

fn lists_its_gouge_first((mut s, setup): (Session, String)) {
    let r = run(&mut s, "cam.simulate", json!({"setup": setup}));
    let first = &r["issues"][0];
    assert_eq!(first["kind"], json!("gouge"), "{r}");
    let depth = |i: &Value| i["depth"].as_f64().unwrap_or(0.0);
    assert!(depth(first) > 0.5, "{first}");
    let gouges: Vec<&Value> = r["issues"].as_array().unwrap().iter().filter(|i| i["kind"] == "gouge").collect();
    assert!(gouges.iter().all(|g| depth(g) <= depth(first)), "the deepest first: {r}");
    // Where it is, in the design: inside the plate. The floor passes below the pocket's floor are
    // among them (the deepest can tie with a wall pass, which is listed first by move order).
    let z = |i: &Value| i["design_at"][2].as_f64().unwrap_or(f64::NAN);
    assert!(z(first) < 20.0 && z(first) > 0.0, "{first}");
    assert!(gouges.iter().any(|g| z(g) < 15.0 - 0.5), "{r}");
    assert!(first["message"].as_str().unwrap().contains("cuts into the part"), "{first}");
}

#[test]
fn a_gouge_is_said_in_red_and_the_program_is_written() {
    for made in [too_deep_pocket, too_deep_contour] {
        says_its_gouge_in_red(made());
    }
}

fn says_its_gouge_in_red((mut s, setup): (Session, String)) {
    let dir = scratch("gouge");
    let path = dir.join("OP10.nc");
    let posted = run(&mut s, "cam.post", json!({"setup": setup, "path": path.to_string_lossy()}));
    assert_eq!(posted["held"], json!(false), "{posted}");
    assert_eq!(posted["part_hits"][0]["kind"], json!("gouge"), "{posted}");
    assert!(path.is_file() && dir.join("Setup sheet").join("OP10.sheet.json").is_file());
    assert!(posted["alerts"].as_array().unwrap().iter().any(|a| a.as_str().unwrap().contains("the tool cuts into the part")), "{posted}");
    let sheet = std::fs::read_to_string(dir.join("Setup sheet").join("OP10.sheet.json")).unwrap();
    assert!(sheet.contains("the tool cuts into the part"), "the sheet says it: {sheet}");
    // On the screen in the design's unit alone; the sheet's same line has the other one too.
    let line = |of: &Value, what: &str| {
        let all = of.as_array().unwrap().iter().filter_map(Value::as_str);
        all.filter(|w| w.contains(what)).map(str::to_string).next().unwrap_or_default()
    };
    let what = "the tool cuts into the part";
    let read: Value = serde_json::from_str(&sheet).unwrap();
    let (shown, printed) = (line(&posted["alerts"], what), line(&read["warnings"], what));
    assert!(shown.contains(" mm deep") && !shown.contains('['), "{shown}");
    assert!(printed.contains(" mm [") && printed.contains(" in] deep"), "{printed}");
    assert!(!posted["part_hits"][0]["message"].as_str().unwrap().contains('['), "{posted}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn rapids_down_over_cut_floor_are_said_clear_by_simulate_and_post() {
    // SurfCAM row 18 (2026-12-23): a contour in several depths is entered at rapid down to just
    // over the depth before, which the stock check must find empty. Two passes a depth: with
    // one, the tool goes round and down between depths and never lifts.
    use crate::cmd::manufacture_toolpath::tests::{add_op, part_edge, passes, plate};
    let (mut s, setup) = plate();
    let edge = part_edge(&s, |p| p.y.abs() < 1e-9 && (p.z - 20.0).abs() < 1e-9);
    let mut p = passes(20.0, 15.0);
    (p["stepdown"], p["stepover"], p["lead_radius"]) = (json!(1.0), json!(1.0), json!(2.0));
    let kind = json!({"kind": "three_axis", "strategy": "contour2d", "edges": [edge], "passes": p, "side": "outside", "stepovers": 2});
    let op = add_op(&mut s, &setup, kind);
    with_machine(&mut s, &setup);
    run(&mut s, "cam.operation.generate", json!({"setup": setup}));
    let t = run(&mut s, "cam.toolpath", json!({"operation": op}));
    let moves: Vec<Move> = serde_json::from_value(t["toolpath"]["moves"].clone()).unwrap();
    let low = moves.windows(2).filter(|w| w[1].kind == MoveKind::Rapid && w[1].to[2] < w[0].to[2] && w[1].to[2] < 20.0).count();
    assert!(low >= 3, "{low} rapids down below the top of the stock");
    let r = run(&mut s, "cam.simulate", json!({"setup": setup}));
    let issues = r["issues"].as_array().unwrap();
    assert!(!issues.iter().any(|i| i["kind"] == "rapid_into_stock" || i["message"].as_str().is_some_and(|m| m.contains("may touch"))), "{r}");
    let dir = scratch("rapids_down");
    let posted = run(&mut s, "cam.post", json!({"setup": setup, "path": dir.join("OP10.nc").to_string_lossy()}));
    let said = posted["alerts"].to_string();
    assert!(!said.contains("may touch") && !said.contains("rapid"), "{said}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_mazak_program_is_filed_as_eia_and_a_haas_one_as_nc() {
    let (mut s, setup, _) = session_with_setup("OP20");
    let s_setup = |s: &Session| s.doc.manufacture.setup(&setup).unwrap().clone();
    assert_eq!(program_ext(&s.doc.manufacture, &s_setup(&s)), "nc", "no machine yet");
    with_machine(&mut s, &setup);
    assert_eq!(program_ext(&s.doc.manufacture, &s_setup(&s)), "nc");
    std::sync::Arc::make_mut(&mut s.doc_mut().manufacture).machines[0].post = "mazak-smooth".into();
    assert_eq!(program_ext(&s.doc.manufacture, &s_setup(&s)), "eia");
}

fn files_in(folder: &Path) -> Vec<String> {
    let mut names: Vec<String> =
        std::fs::read_dir(folder).unwrap().filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    names.sort();
    names
}

fn says(r: &Value, list: &str, words: &str) -> bool {
    r[list].as_array().is_some_and(|l| l.iter().any(|a| a.as_str().is_some_and(|a| a.contains(words))))
}

/// Posts the setup's own program as `post_as` and keeps what was posted with it, as the Post form does.
fn post_again(s: &mut Session, setup: &str, post_as: &str) -> Value {
    let own = s.doc.manufacture.nc_programs.iter().find(|p| p.setup == setup).map(|p| p.id.clone());
    let own = own.unwrap_or_else(|| run(s, "cam.program.create", json!({"setup": setup}))["program"].as_str().unwrap().to_string());
    let r = run(s, "cam.post", json!({"setup": setup, "program": own, "post_as": post_as}));
    run(s, "cam.program.posted", json!({"setup": setup, "program": own, "posted": r["posted"], "toolpaths": r["toolpaths"]}));
    r
}

/// George, 2026-12-23: "do we have a way to do try posts when proving a program?" and "try setup
/// sheets".
#[test]
fn a_try_counts_up_with_its_own_sheet_and_proven_archives_them() {
    let (mut s, setup, _) = session_with_setup("OP50");
    with_machine(&mut s, &setup);
    let gcode = job_folder(&mut s, "tries");
    let (op, archive) = (gcode.join("OP50"), gcode.join("Archive G-code"));
    let first = post_again(&mut s, &setup, "try_rough");
    assert_eq!(first["program"], json!(op.join("123456_OP50R1.nc").to_string_lossy()), "{first}");
    assert!(first["warnings"][0].as_str().unwrap().starts_with("TRY R1"), "{first}");
    let text = std::fs::read_to_string(op.join("123456_OP50R1.nc")).unwrap();
    assert!(text.contains("O05001") && text.contains("123456_OP50R1"), "the number stays the op's: {text}");
    let read = solidcraft_cam_sheet::from_json(&std::fs::read_to_string(op.join("Setup sheet/123456_OP50R1.sheet.json")).unwrap()).unwrap();
    assert_eq!(read.program.and_then(|p| p.try_mark).as_deref(), Some("R1"));
    assert!(read.warnings[0].starts_with("TRY R1"), "the machinist reads it first: {:?}", read.warnings);

    // The second try takes the next number; the first one and its sheet go to the archive.
    post_again(&mut s, &setup, "try_rough");
    assert_eq!(files_in(&op), ["123456_OP50R2.nc", "Setup sheet"]);
    assert!(files_in(&op.join("Setup sheet")).iter().all(|f| f.starts_with("123456_OP50R2")), "{:?}", files_in(&op.join("Setup sheet")));
    let gone = files_in(&archive);
    assert_eq!(gone.len(), 2, "{gone:?}");
    let sheet = gone.iter().find(|f| f.ends_with("setup sheet")).unwrap();
    assert!(files_in(&archive.join(sheet)).contains(&"123456_OP50R1.sheet.json".to_string()));

    // A try of other toolpaths may be running: the next one leaves it where it is.
    let op_id = s.doc.manufacture.setup(&setup).unwrap().operations[0].id.clone();
    run(&mut s, "cam.operation.duplicate", json!({"operation": op_id}));
    let all: Vec<String> = s.doc.manufacture.setup(&setup).unwrap().operations.iter().map(|o| o.id.clone()).collect();
    let program = s.doc.manufacture.nc_programs[0].id.clone();
    run(&mut s, "cam.program.update", json!({"program": program, "operations": all}));
    post_again(&mut s, &setup, "try_rough");
    assert_eq!(files_in(&op), ["123456_OP50R2.nc", "123456_OP50R3.nc", "Setup sheet"]);
    run(&mut s, "cam.operation.delete", json!({"operation": all[1]}));
    post_again(&mut s, &setup, "try_rough");

    // Proven as it was tried: no red line, and only the program is left.
    let proven = run(&mut s, "cam.post", json!({"setup": setup, "post_as": "proven"}));
    assert_eq!(files_in(&op), ["123456_OP50.nc", "Setup sheet"], "{proven}");
    assert!(!says(&proven, "alerts", "not the same as the last try"), "{proven}");
    let sheet = std::fs::read_to_string(op.join("Setup sheet/123456_OP50.sheet.json")).unwrap();
    assert!(!sheet.contains("try_mark") && !sheet.contains("TRY"), "{sheet}");

    // The next try is for B; edited at the machine since, proving it says so in red.
    run(&mut s, "cam.post", json!({"setup": setup, "post_as": "try_finish", "try_number": 5}));
    let tried = op.join("123456_OP50BF5.nc");
    let edited = std::fs::read_to_string(&tried).unwrap() + "(EDITED)\n";
    std::fs::write(&tried, edited).unwrap();
    let proven = run(&mut s, "cam.post", json!({"setup": setup, "post_as": "proven"}));
    assert_eq!(files_in(&op), ["123456_OP50B.nc", "Setup sheet"], "A goes too: {proven}");
    assert!(says(&proven, "alerts", "not the same as the last try"), "{proven}");
    let next = run(&mut s, "cam.post", json!({"setup": setup, "post_as": "next_revision"}));
    assert!(next["program"].as_str().unwrap().ends_with("123456_OP50C.nc"), "{next}");

    // A try needs the job's folder: with a path the name is the person's own.
    let elsewhere = gcode.join("mine.nc");
    refused(&mut s, "cam.post", json!({"setup": setup, "path": elsewhere.to_string_lossy(), "post_as": "proven"}));
    // With no op number the refusal says what to do.
    run(&mut s, "cam.setup.update", json!({"setup": setup, "name": "Side one"}));
    let folder = gcode.to_string_lossy().into_owned();
    run(&mut s, "cam.job.set", json!({"sheet_folder": folder}));
    let why = refused(&mut s, "cam.post", json!({"setup": setup, "post_as": "try_rough"}));
    assert!(why.contains("put OP and its number in the setup's name"), "{why}");
    let _ = std::fs::remove_dir_all(gcode.parent().unwrap().parent().unwrap());
}

/// Puts a second operation in `setup`, cut like `op` with a tool loaded by hand.
fn add_by_hand(s: &mut Session, setup: &str, op: &str) {
    let m = std::sync::Arc::make_mut(&mut s.doc_mut().manufacture);
    let mut big = m.tools.iter().find(|t| t.id == "em10").unwrap().clone();
    big.id = "big".into();
    big.number = 40;
    big.manual_tool_change = true;
    m.tools.push(big);
    let first = m.setups.iter_mut().find(|x| x.id == setup).unwrap();
    let mut by_hand = first.operations.iter().find(|o| o.id == op).unwrap().clone();
    by_hand.id = "by-hand".into();
    by_hand.tool = "big".into();
    first.operations.push(by_hand);
}

/// Verify Vera on #719: each program is compared with its own try, on the Mazak too, where a
/// further program's name is cut shorter.
#[test]
fn a_hand_loaded_tools_program_is_tried_and_proven_with_the_first() {
    for post in ["haas-ngc", "mazak-smooth"] {
        let (mut s, setup, op) = session_with_setup("OP50-1A");
        with_machine(&mut s, &setup);
        std::sync::Arc::make_mut(&mut s.doc_mut().manufacture).machines[0].post = post.into();
        add_by_hand(&mut s, &setup, &op);
        let root = scratch(&format!("by-hand-{post}"));
        let gcode = root.join("123456-5007-0010").join("G-Code");
        std::fs::create_dir_all(&gcode).unwrap();
        run(&mut s, "cam.job.set", json!({"sheet_folder": gcode.to_string_lossy()}));
        let programs = |r: &Value| -> Vec<PathBuf> { r["programs"].as_array().unwrap().iter().map(|p| p.as_str().unwrap().into()).collect() };
        let kept = |r: &Value| {
            let mut names: Vec<String> = programs(r).iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect();
            names.push("Setup sheet".into());
            names.sort();
            names
        };
        post_again(&mut s, &setup, "try_rough");
        let second = post_again(&mut s, &setup, "try_rough");
        assert_eq!(programs(&second).len(), 2, "{second}");
        assert_eq!(files_in(&gcode.join("OP50")), kept(&second), "both programs of the first try are gone");
        let proven = run(&mut s, "cam.post", json!({"setup": setup, "post_as": "proven"}));
        assert_eq!(files_in(&gcode.join("OP50")), kept(&proven));
        assert!(!says(&proven, "alerts", "last try"), "{proven}");

        // Only the hand-loaded tool's program edited since the try: said in red.
        let tried = run(&mut s, "cam.post", json!({"setup": setup, "post_as": "try_finish"}));
        let by_hand = &programs(&tried)[1];
        std::fs::write(by_hand, std::fs::read_to_string(by_hand).unwrap() + "(EDITED)\n").unwrap();
        let proven = run(&mut s, "cam.post", json!({"setup": setup, "post_as": "proven"}));
        let red = proven["alerts"].as_array().unwrap().iter().filter(|a| a.as_str().unwrap().contains("not the same as the last try")).count();
        assert_eq!(red, 1, "{proven}");

        // One program fewer than was tried: said too.
        run(&mut s, "cam.post", json!({"setup": setup, "post_as": "try_finish"}));
        std::sync::Arc::make_mut(&mut s.doc_mut().manufacture).setups[0].operations.pop();
        let proven = run(&mut s, "cam.post", json!({"setup": setup, "post_as": "proven"}));
        assert!(says(&proven, "alerts", "this post makes 1 program(s)"), "{proven}");
        assert_eq!(files_in(&gcode.join("OP50")), kept(&proven));
        let _ = std::fs::remove_dir_all(&root);
    }
}

/// Verify Vera on #719: with every operation left out nothing takes the place of what is there, so nothing is moved.
#[test]
fn a_post_that_cuts_nothing_archives_nothing() {
    let (mut s, setup, _) = session_with_setup("OP50-1A");
    with_machine(&mut s, &setup);
    let gcode = job_folder(&mut s, "nothing-posted");
    let op = gcode.join("OP50");
    run(&mut s, "cam.post", json!({"setup": setup}));
    run(&mut s, "cam.post", json!({"setup": setup, "post_as": "try_rough"}));
    // Posted as Program while B is being tried: said in red.
    let r = run(&mut s, "cam.post", json!({"setup": setup}));
    assert!(says(&r, "alerts", "tries for revision B are still in the folder"), "{r}");
    // A length offset the control doesn't have leaves the operation out of the program.
    let length_offset = |s: &mut Session, to| {
        for t in &mut std::sync::Arc::make_mut(&mut s.doc_mut().manufacture).tools {
            t.length_offset = to;
        }
    };
    length_offset(&mut s, 999);
    let r = run(&mut s, "cam.post", json!({"setup": setup, "post_as": "proven"}));
    // A program of nothing but LEFT OUT comments is not filed as the proven one.
    assert_eq!(r["programs"], json!([]), "{r}");
    assert!(says(&r, "alerts", "no toolpath was posted, so no program was written"), "{r}");
    let there = files_in(&op);
    assert_eq!(there, ["123456_OP50.nc", "123456_OP50BR1.nc", "Setup sheet"]);
    // The same with an operation whose toolpath can't be made.
    length_offset(&mut s, 1);
    std::sync::Arc::make_mut(&mut s.doc_mut().manufacture).setups[0].operations[0].tool = "gone".into();
    let r = run(&mut s, "cam.post", json!({"setup": setup, "post_as": "proven"}));
    assert_eq!(r["programs"], json!([]), "{r}");
    assert!(says(&r, "alerts", "no toolpath was posted, so no program was written"), "{r}");
    assert_eq!(files_in(&op), there);
    let _ = std::fs::remove_dir_all(gcode.parent().unwrap().parent().unwrap());
}

#[test]
fn operations_the_post_refused_count_with_those_a_program_left_out() {
    let toolpath = |id: &str| Toolpath {
        operation: id.into(),
        tool: "t".into(),
        spindle_rpm: 0.0,
        coolant: Coolant::Off,
        work_plane: None,
        moves: Vec::new(),
        findings: Vec::new(),
        control_profile: None,
    };
    let both = [toolpath("a"), toolpath("b")];
    let program = cam_post::Program {
        number: 5001,
        name: "a".into(),
        text: String::new(),
        hand_loaded_tool: None,
        warnings: vec![cam_post::PostWarning { operation: Some("a".into()), text: "why".into(), left_out: true }],
    };
    let by_post = [("b".to_string(), "b is left out".to_string())];
    assert!(nothing_posted(&both, std::slice::from_ref(&program), &by_post));
    assert!(!nothing_posted(&both, std::slice::from_ref(&program), &[]));
    assert!(!nothing_posted(&both, &[], &by_post));
}

#[test]
fn a_replaced_programs_sheet_goes_to_the_archive_with_it() {
    let (mut s, setup, _) = session_with_setup("OP50-1A");
    with_machine(&mut s, &setup);
    let gcode = job_folder(&mut s, "sheet-archive");
    run(&mut s, "cam.post", json!({"setup": setup}));
    std::fs::write(gcode.join("OP50/123456_OP50.nc"), "%\nO05001\n%\n").unwrap();
    run(&mut s, "cam.post", json!({"setup": setup}));
    let gone = files_in(&gcode.join("Archive G-code"));
    assert!(gone.len() == 2 && gone.iter().any(|f| f.ends_with(".nc setup sheet")), "{gone:?}");
    let _ = std::fs::remove_dir_all(gcode.parent().unwrap().parent().unwrap());
}

/// George, 2026-12-23: "it takes into account when we are on a machine that can't have a long name
/// like the mazak", and "I type a short part name per job".
#[test]
fn a_mazak_program_gets_a_name_its_control_takes() {
    let (mut s, setup, _) = session_with_setup("OP50-1A");
    with_machine(&mut s, &setup);
    std::sync::Arc::make_mut(&mut s.doc_mut().manufacture).machines[0].post = "mazak-smooth".into();
    let root = scratch("mazak-name");
    let gcode = root.join("123456-5007-0010").join("G-Code");
    std::fs::create_dir_all(&gcode).unwrap();
    run(&mut s, "cam.job.set", json!({"sheet_folder": gcode.to_string_lossy()}));
    let op = gcode.join("OP50");
    let r = run(&mut s, "cam.post", json!({"setup": setup, "post_as": "try_rough"}));
    assert_eq!(r["program"], json!(op.join("5007-0010_OP50R1.eia").to_string_lossy()), "{r}");
    let text = std::fs::read_to_string(op.join("5007-0010_OP50R1.eia")).unwrap();
    assert!(text.lines().take(2).any(|l| l.contains("123456-5007-0010_OP50R1")), "the whole name is in the first line: {text}");

    assert_eq!(run(&mut s, "cam.short_part.set", json!({"name": " 11D6 "})), json!({"name": "11D6"}));
    let r = run(&mut s, "cam.post", json!({"setup": setup, "post_as": "try_rough"}));
    assert_eq!(r["program"], json!(op.join("11D6_OP50R2.eia").to_string_lossy()), "the first try still counts: {r}");
    for wrong in ["0123", "a b", "123456789", "é"] {
        refused(&mut s, "cam.short_part.set", json!({"name": wrong}));
    }
    assert_eq!(run(&mut s, "cam.short_part.set", json!({})), json!({"name": null}));
    let _ = std::fs::remove_dir_all(&root);
}

/// A vise from a fixture library that is not given, on `setup`'s table: nothing can read its shape.
fn with_library_vise(s: &mut Session, setup: &str) {
    use solidcraft_doc::manufacture::model::{
        FixtureConfig, FixtureDef, FixtureKind, FixturePart, FixtureUse, Frame, ModelRef, Opening, PartRole, QuarterTurn,
    };
    let def = FixtureDef {
        id: "vise".into(),
        name: "vise".into(),
        kind: FixtureKind::Vise,
        source: "test".into(),
        model: ModelRef { path: "vise.step".into(), sha256: "00".repeat(32) },
        parts: vec![FixturePart { name: "body".into(), bodies: vec!["Body".into()], role: PartRole::Base }],
        slide: None,
        proshop: None,
        jaw_sets: vec![],
        seat: None,
        mounts: vec![Frame::IDENTITY],
        stations: vec![],
        min_grip: None,
        dovetail: None,
        configs: vec![],
        datums: vec![],
        nickname: None,
    };
    let config = FixtureConfig {
        name: "as is".into(),
        jaw_set: None,
        opening: Opening::ToStock,
        grip: None,
        turn: QuarterTurn::R0,
        on: None,
        parallels: None,
        gripper: false,
        plain_jaws: false,
        cut: None,
        reversed: None,
    };
    let m = std::sync::Arc::make_mut(&mut s.doc_mut().manufacture);
    m.setups.iter_mut().find(|x| x.id == setup).unwrap().workholding.push(FixtureUse { id: String::new(), def, config, at: Some(Frame::IDENTITY), offset: None, idle: false, group: None, joined: None, joint: None, piece: None, jaws: None });
}

/// A setup with a library fixture: its operations were checked against the part, so Simulate
/// says "not fully checked" and never "not checked against the part" (Sully on 123456, Vera on
/// #439); with no part body at all it still says "not checked against the part".
#[test]
fn library_fixtures_read_as_not_fully_checked_and_no_part_as_not_checked() {
    let (mut s, setup, _) = session_with_part("OP20");
    with_machine(&mut s, &setup);
    with_library_vise(&mut s, &setup);
    // Placed on the table (it has no seat): what stops the check is the missing library folder.
    let r = run(&mut s, "cam.simulate", json!({"setup": setup}));
    let lines: Vec<&str> = r["unchecked"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
    // The library fixture whose file cannot be read: its operation is said as not fully checked,
    // naming the fixture and why, never softened (the part itself was checked; the gouges this
    // finds are the test's Face pass at Z-1 across the part's top).
    assert!(lines.iter().any(|w| w.contains("is not fully checked: fixture vise could not be read") && w.contains("no fixture library folder")), "{r}");
    assert!(!lines.iter().any(|w| w.contains("not checked against the part")), "{r}");
    // A folder chosen since, with no edit to the design: toolpaths made without the fixture are
    // out of date at once.
    let stale = crate::cmd::manufacture_toolpath::tests::out_of_date;
    assert!(stale(&s).is_empty());
    s.cam_fixture_folder = Some("a-folder-that-is-not-there".into());
    assert!(!stale(&s).is_empty());
    s.cam_fixture_folder = None;
    assert!(stale(&s).is_empty(), "the folder they were made with");
    let m = std::sync::Arc::make_mut(&mut s.doc_mut().manufacture);
    m.setups.iter_mut().find(|x| x.id == setup).unwrap().part_bodies = vec!["Gone".into()];
    let r = run(&mut s, "cam.simulate", json!({"setup": setup}));
    let lines: Vec<&str> = r["unchecked"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
    assert!(lines.iter().any(|w| w.contains("is not checked against the part: no part body")), "{r}");
}

/// Simulate and Post say in plain words what a probe's moves were and weren't checked against; a
/// library vise they could not be checked against stays in red (Verify Vera on #716).
#[test]
fn a_library_vise_a_probe_was_not_checked_against_stays_in_red_in_simulate_and_post() {
    use solidcraft_kernel::FaceSurface;

    use crate::cmd::manufacture_toolpath::tests::{face_named, plate, probe_tool};
    let (mut s, setup) = plate();
    with_machine(&mut s, &setup);
    run(&mut s, "cam.tools.add", json!({"tools": [probe_tool("P")]}));
    let east = face_named(&s, |f| matches!(f, FaceSurface::Plane { normal, point } if normal.x > 0.99 && (point.x - 60.0).abs() < 1e-9));
    let probe = json!({"setup": setup, "tool": "P", "name": "Probe side", "kind": {"kind": "three_axis", "strategy": "probe", "probe": "surface_x", "target": [east]},
        "spindle_rpm": 0.0, "cutting_feed": 1016.0, "plunge_feed": 1016.0, "coolant": "off"});
    run(&mut s, "cam.operation.create", probe);
    let dir = scratch("probe-vise");
    let path = dir.join("a.nc").to_string_lossy().to_string();
    let words = |r: &Value, key: &str| -> Vec<String> { r[key].as_array().unwrap().iter().filter_map(Value::as_str).map(str::to_string).collect() };
    for vise in [false, true] {
        if vise {
            with_library_vise(&mut s, &setup);
        }
        for r in [run(&mut s, "cam.simulate", json!({"setup": setup})), run(&mut s, "cam.post", json!({"setup": setup, "path": path}))] {
            let red = words(&r, "alerts").iter().any(|w| w.contains("Probe side") && w.contains("vise"));
            assert_eq!(red, vise, "{r}");
            let said = words(&r, "warnings");
            assert_eq!(said.iter().filter(|w| w.contains("Probing (Probe side)") && w.contains("not against the stock left")).count(), 1, "{r}");
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// What Simulate and Post check goes over the probe's own toolpaths too: a clamp drawn where the ball
/// comes down, put in after the toolpath was made, is met, in the probe's words (Verify Vera, 2026-12-26).
#[test]
fn a_probes_toolpath_is_checked_against_the_fixtures_as_they_are_now() {
    use solidcraft_kernel::FaceSurface;

    use crate::cmd::manufacture_toolpath::tests::{face_named, plate, probe_tool};
    let (mut s, setup) = plate();
    run(&mut s, "cam.tools.add", json!({"tools": [probe_tool("P")]}));
    let east = face_named(&s, |f| matches!(f, FaceSurface::Plane { normal, point } if normal.x > 0.99 && (point.x - 60.0).abs() < 1e-9));
    let probe = json!({"setup": setup, "tool": "P", "name": "Probe side", "kind": {"kind": "three_axis", "strategy": "probe", "probe": "surface_x", "target": [east]},
        "spindle_rpm": 0.0, "cutting_feed": 1016.0, "plunge_feed": 1016.0, "coolant": "off"});
    let op = run(&mut s, "cam.operation.create", probe)["operation"].as_str().unwrap().to_string();
    run(&mut s, "cam.operation.generate", json!({"operation": op}));
    let made: Toolpath = serde_json::from_value(run(&mut s, "cam.toolpath", json!({"operation": op}))["toolpath"].clone()).unwrap();
    let toolpaths = [(op, Arc::new(made))];
    let hits = |s: &Session| {
        let watch = Watch { cancel: &|| false, progress: &|_| {} };
        part_issues(s, &s.doc.manufacture.setups[0], &toolpaths, &watch, false, SheetUnits::from(DisplayUnits::Inches), None).hits
    };
    assert!(hits(&s).is_empty());
    run(&mut s, "solid.box", json!({"length": 10, "width": 40, "height": 19, "corner": [61, 0, 0], "operation": "new_body", "body_name": "Clamp"}));
    Arc::make_mut(&mut s.doc_mut().manufacture).setups[0].fixture_bodies = vec!["Clamp".into()];
    let met = hits(&s);
    assert!(met.iter().any(|h| h.kind == "fixture" && h.message.contains("the probe's ball")), "{met:?}");
    assert!(met.iter().all(|h| !h.message.contains("flutes")), "{met:?}");
}

#[test]
fn a_part_check_that_cannot_run_is_said_and_the_program_is_written() {
    let (mut s, setup, _) = session_with_setup("OP20");
    with_machine(&mut s, &setup);
    // The setup names a part body the design no longer has.
    let m = std::sync::Arc::make_mut(&mut s.doc_mut().manufacture);
    m.setups.iter_mut().find(|x| x.id == setup).unwrap().part_bodies = vec!["Gone".into()];
    let dir = scratch("cannot-check");
    let path = dir.join("a.nc");
    let posted = run(&mut s, "cam.post", json!({"setup": setup, "path": path.to_string_lossy()}));
    assert_eq!(posted["held"], json!(false), "{posted}");
    assert!(posted["part_hits"].as_array().unwrap().is_empty(), "{posted}");
    assert!(posted["alerts"].as_array().unwrap().iter().any(|w| w.as_str().unwrap().contains("is not checked against the part: ")), "{posted}");
    assert!(path.is_file(), "written all the same");
    // Simulate lists the same, in its own `unchecked`.
    let r = run(&mut s, "cam.simulate", json!({"setup": setup}));
    assert!(r["unchecked"].as_array().unwrap().iter().any(|w| w.as_str().unwrap().contains("is not checked against the part: ")), "{r}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// `setup` with a 50 x 40 x 20 box of stock from Z 0 up (X -5 to 45, Y -5 to 35), written into
/// the design.
fn boxed(s: &mut Session, setup: &str) -> solidcraft_doc::manufacture::model::Setup {
    let mut su = s.doc.manufacture.setup(setup).unwrap().clone();
    su.stock = Stock::Box { min: [-5.0, -5.0, 0.0], max: [45.0, 35.0, 20.0], tenon: None };
    put_setup(s, &su);
    su
}

/// A toolpath of `moves` with tool `tool`.
fn path_of(op: &str, tool: &str, moves: Vec<Move>) -> Toolpath {
    Toolpath { tool: tool.into(), moves, ..hand_path(op) }
}

fn holding(found: &crate::cmd::manufacture_stock_check::StockCheck) -> Vec<&SimulationIssue> {
    found.holding().collect()
}

#[test]
fn a_rapid_through_a_stock_corner_holds_and_the_same_rapid_above_the_top_does_not() {
    let (mut s, setup, op) = session_with_setup("OP20");
    let su = boxed(&mut s, &setup);
    // Across the stock's -X -Y corner, 10 mm down.
    let corner = |z: f64| path_of(&op, "em10", vec![mv(MoveKind::Rapid, [-20.0, 10.0, z], 0.0), mv(MoveKind::Rapid, [10.0, -20.0, z], 0.0)]);
    let found = stock_of(&s, &su, vec![corner(10.0)]);
    let held = holding(&found);
    assert!(held.iter().any(|i| i.kind == "rapid_into_stock" && i.depth.is_some_and(|d| d > 1.0)), "{found:?}");
    assert!(held[0].message.contains("move 2"), "names the move: {}", held[0].message);
    assert!(found.unchecked.is_empty(), "{found:?}");
    let found = stock_of(&s, &su, vec![corner(25.0)]);
    assert!(holding(&found).is_empty() && found.unchecked.is_empty(), "{found:?}");
}

#[test]
fn a_rapid_a_little_into_an_uncut_plates_side_is_a_hit_not_a_may_touch() {
    // The home PC, 2026-12-22 (SurfCAM rows 236 and 188): a cutter .03 in into a plate's edge
    // over its whole height was only "may touch", no deeper than the stock check's thin layer.
    let (mut s, setup, op) = session_with_setup("OP20");
    let mut su = boxed(&mut s, &setup);
    // A 24 x 20 in plate: the check's cells are 1 mm or more.
    su.stock = Stock::Box { min: [0.0, 0.0, -10.0], max: [609.6, 508.0, 0.0], tenon: None };
    put_setup(&mut s, &su);
    let beside = |bite: f64| {
        path_of(&op, "em10", vec![mv(MoveKind::Rapid, [-5.0 + bite, 254.0, 5.0], 0.0), mv(MoveKind::Rapid, [-5.0 + bite, 254.0, -10.0], 0.0)])
    };
    let found = stock_of(&s, &su, vec![beside(0.762)]);
    let held = holding(&found);
    assert_eq!(held.len(), 1, "{found:?}");
    assert!(!held[0].may_touch && !held[0].message.contains("may touch"), "{found:?}");
    // How far in from the side, never more than it is, and how tall the plate's side is.
    assert!(held[0].move_index == Some(1) && held[0].depth.is_some_and(|d| d > 0.3 && d <= 0.762), "{found:?}");
    assert!(held[0].message.contains("the side of stock 9.9"), "{found:?}");
    // Just on the plate's side: nothing is called a hit.
    assert!(holding(&stock_of(&s, &su, vec![beside(0.0)])).iter().all(|i| i.may_touch));
}

#[test]
fn a_rub_in_a_slots_wall_on_a_big_plate_is_red_wherever_the_wall_stands() {
    // Verify Vera (2026-12-24): on a big plate the check's cells are wider than a .030 in rub, so
    // one in a wall already cut could stand between two rows of them, and was only in the note.
    let (mut s, setup, op) = session_with_setup("OP20");
    let mut su = boxed(&mut s, &setup);
    // 42 x 36 in: cells of about 2 mm.
    su.stock = Stock::Box { min: [0.0, 0.0, -10.0], max: [1066.8, 914.4, 0.0], tenon: None };
    put_setup(&mut s, &su);
    let slot = |x: f64, rub: f64| {
        let at = |kind: MoveKind, x: f64, y: f64, z: f64| {
            let feed = if kind == MoveKind::Rapid { 0.0 } else { 500.0 };
            mv(kind, [x, y, z], feed)
        };
        path_of(
            &op,
            "em10",
            vec![
                at(MoveKind::Rapid, x, 400.0, 5.0),
                at(MoveKind::Linear, x, 400.0, -8.0),
                at(MoveKind::Linear, x, 480.0, -8.0),
                at(MoveKind::Rapid, x, 480.0, 5.0),
                at(MoveKind::Rapid, x + rub, 470.0, 5.0),
                at(MoveKind::Rapid, x + rub, 470.0, -8.0),
                at(MoveKind::Rapid, x + rub, 410.0, -8.0),
            ],
        )
    };
    for k in 0..6 {
        let x = 500.0 + 0.35 * f64::from(k);
        let found = stock_of(&s, &su, vec![slot(x, 0.762)]);
        let held = holding(&found);
        assert!(held.iter().any(|i| i.kind == "rapid_into_stock" && !i.may_touch && i.move_index == Some(6)), "slot at {x}: {found:?}");
        // Back along the slot without the rub: nothing red.
        let found = stock_of(&s, &su, vec![slot(x, 0.0)]);
        assert!(holding(&found).iter().all(|i| i.may_touch), "slot at {x}: {found:?}");
    }
}

/// A wall deeper than the flutes, cut level by level down the side of a long block (cells of about
/// .7 mm), each level leaning in by `lean`: what the shank does at the wall above.
#[test]
fn a_shank_beside_a_wall_that_leans_in_by_a_hair_is_not_said_to_rub_by_a_cell() {
    let (mut s, setup, op) = session_with_setup("OP20");
    let mut short = end_mill();
    short["id"] = json!("short");
    short["number"] = json!(2);
    short["flute_length"] = json!(10.0);
    short["shoulder_length"] = json!(10.0);
    run(&mut s, "cam.tools.add", json!({"tools": [short]}));
    let mut su = boxed(&mut s, &setup);
    su.stock = Stock::Box { min: [0.0, 0.0, -40.0], max: [900.0, 140.0, 0.0], tenon: None };
    put_setup(&mut s, &su);
    // Walls at many places between the cells, slanted across them.
    let walls = |lean: f64| {
        let mut moves = Vec::new();
        for wall in 0..12 {
            for level in 1..16 {
                let (x, z) = (60.0 + 60.0471 * f64::from(wall) + lean * f64::from(level), -2.0 * f64::from(level));
                moves.extend([
                    mv(MoveKind::Rapid, [x, -10.0, 5.0], 0.0),
                    mv(MoveKind::Rapid, [x, -10.0, z], 0.0),
                    mv(MoveKind::Linear, [x + 6.0, 10.0, z], 500.0),
                    mv(MoveKind::Rapid, [x + 6.0, 10.0, 5.0], 0.0),
                ]);
            }
        }
        path_of(&op, "short", moves)
    };
    // How many moves are said to run beside a wall, in the one "may touch" line and in the note.
    let beside = |found: &crate::cmd::manufacture_stock_check::StockCheck| {
        let held = holding(found);
        let rubs = held.iter().all(|i| i.may_touch && i.kind == "shank_rubs_stock");
        assert!(held.len() <= 1 && rubs, "{:?}", held.iter().map(|i| (&i.kind, &i.message)).collect::<Vec<_>>());
        let notes: Vec<&String> = found.details.iter().filter(|n| n.contains("runs along a wall or floor already cut")).collect();
        let in_note = notes.iter().filter_map(|n| n.split(": on ").nth(1)?.split(' ').next()?.parse::<usize>().ok()).sum::<usize>();
        (held.iter().map(|i| 1 + i.also_at.len()).sum::<usize>(), in_note)
    };
    let (none, straight) = beside(&stock_of(&s, &su, vec![walls(0.0)]));
    assert!(none == 0 && straight > 50, "{none} {straight}");
    for lean in [0.0005, 0.002] {
        let (may, note) = beside(&stock_of(&s, &su, vec![walls(lean)]));
        assert!(may > 0 && may + note == straight, "leaning in by {lean}: {may} and {note} of {straight}");
    }
    // Leaning in by .010 in a level, the wall five levels up is .050 in into the shank: driven in.
    let found = stock_of(&s, &su, vec![walls(0.254)]);
    let sure: Vec<_> = holding(&found).into_iter().filter(|i| !i.may_touch).collect();
    assert!(sure.len() > 100 && sure.iter().all(|i| i.kind == "shank_hits_stock"), "{} {:?}", sure.len(), sure.first());
}

/// Levels cut twice, 4 either side of the way of a last cut deeper than the flutes, so that the two
/// meet just at the edge of the lift out of it: the check keeps more than its skin there.
#[test]
fn a_lift_where_two_cuts_meet_is_red_only_where_stock_is_left() {
    let (mut s, setup, op) = session_with_setup("OP20");
    let mut short = end_mill();
    short["id"] = json!("short");
    short["number"] = json!(2);
    short["flute_length"] = json!(3.0);
    short["shoulder_length"] = json!(40.0);
    short["shaft_diameter"] = json!(8.0);
    run(&mut s, "cam.tools.add", json!({"tools": [short]}));
    let mut su = boxed(&mut s, &setup);
    su.stock = Stock::Box { min: [0.0, 0.0, -10.0], max: [900.0, 140.0, 0.0], tenon: None };
    put_setup(&mut s, &su);
    let lifts = |left: f64| {
        let mut moves = Vec::new();
        let mut ups = Vec::new();
        for k in 0..30 {
            let (sn, cs) = (0.21 * f64::from(k)).sin_cos();
            let to = |kind: MoveKind, x: f64, y: f64, z: f64| {
                let feed = if kind == MoveKind::Rapid { 0.0 } else { 500.0 };
                mv(kind, [30.0 + 28.137 * f64::from(k) + x * cs - y * sn, 70.0 + x * sn + y * cs, z], feed)
            };
            for z in [-2.5, -5.0, -7.5] {
                moves.push(to(MoveKind::Rapid, -4.0, -4.0, 5.0));
                moves.push(to(MoveKind::Linear, -4.0, -4.0, z));
                for (x, y) in [(-4.0, 2.0 - left), (-4.0, -4.0), (4.0, -4.0), (4.0, 2.0 - left)] {
                    moves.push(to(MoveKind::Linear, x, y, z));
                }
                moves.push(to(MoveKind::Rapid, 4.0, 2.0 - left, 5.0));
            }
            moves.push(to(MoveKind::Rapid, 0.0, -4.0, 5.0));
            moves.push(to(MoveKind::Linear, 0.0, -4.0, -10.0));
            moves.push(to(MoveKind::Linear, 0.0, 0.0, -10.0));
            ups.push(moves.len());
            moves.push(to(MoveKind::Rapid, 0.0, 0.0, 5.0));
        }
        (path_of(&op, "short", moves), ups)
    };
    let red = |left: f64| {
        let (path, ups) = lifts(left);
        let found = stock_of(&s, &su, vec![path]);
        holding(&found)
            .into_iter()
            .filter(|i| !i.may_touch && i.move_index.is_some_and(|m| ups.contains(&m)))
            .map(|i| i.message.clone())
            .collect::<Vec<_>>()
    };
    let none = red(0.0);
    assert!(none.is_empty(), "{none:?}");
    // A point .008 in tall left at each: every one that reads over the skin stays red. (One that
    // reads within it may only touch, unless the closer look's wider cells find it.)
    let some = red(0.2);
    // Each says what it is surely in by, not the check's own reading with its skin.
    assert!(some.iter().all(|m| m.contains("at least")) && some.len() > 15, "{some:?}");
    // .020 in: all of them.
    let all = red(0.5);
    assert!(all.len() == 30 && all.iter().all(|m| m.contains("through the side of stock")), "{all:?}");
}

/// The holder is in no skin of the cut: .010 in into the uncut side of a long block it is red.
#[test]
fn a_holder_a_little_into_the_uncut_side_of_a_long_block_is_red() {
    let (mut s, setup, op) = session_with_setup("OP20");
    let mut held = end_mill();
    held["id"] = json!("held");
    held["number"] = json!(2);
    held["holder"] = json!({"description": "holder", "product_id": null, "segments": [{"height": 60.0, "lower_diameter": 40.0, "upper_diameter": 40.0}]});
    run(&mut s, "cam.tools.add", json!({"tools": [held]}));
    let mut su = boxed(&mut s, &setup);
    su.stock = Stock::Box { min: [0.0, 0.0, -90.0], max: [900.0, 140.0, 0.0], tenon: None };
    put_setup(&mut s, &su);
    // Down past the block's long side, the holder (20 mm to its side) .254 mm into it, the tool well
    // clear.
    let y = 140.0 + 20.0 - 0.254;
    for kind in [MoveKind::Linear, MoveKind::Rapid] {
        let feed = if kind == MoveKind::Rapid { 0.0 } else { 500.0 };
        let down = path_of(&op, "held", vec![mv(MoveKind::Rapid, [400.0, y, 20.0], 0.0), mv(kind.clone(), [400.0, y, -80.0], feed)]);
        let found = stock_of(&s, &su, vec![down]);
        let red: Vec<_> = holding(&found).into_iter().filter(|i| !i.may_touch && i.message.contains("the holder")).collect();
        assert!(red.len() == 1 && red[0].move_index == Some(1) && red[0].message.contains("the side of stock"), "{kind:?}: {found:?}");
    }
}

#[test]
fn a_shank_that_only_rubs_stock_is_yellow_and_one_driven_in_is_red() {
    let (mut s, setup, op) = session_with_setup("OP20");
    let mut thin = end_mill();
    thin["id"] = json!("em6");
    thin["number"] = json!(2);
    thin["diameter"] = json!(6.0);
    thin["flute_length"] = json!(12.0);
    thin["shoulder_length"] = json!(14.0);
    let mut straight = thin.clone();
    straight["id"] = json!("em6s");
    straight["number"] = json!(3);
    straight["shaft_diameter"] = json!(6.0);
    run(&mut s, "cam.tools.add", json!({"tools": [thin, straight]}));
    let mut su = boxed(&mut s, &setup);
    su.stock = Stock::Box { min: [0.0, 0.0, 0.0], max: [40.0, 30.0, 20.0], tenon: None };
    put_setup(&mut s, &su);
    // Along the block's side at the bottom, the shank `deep` into it above the flutes.
    let beside = |tool: &str, half: f64, deep: f64| {
        let x = 40.0 + half - deep;
        let moves = vec![
            mv(MoveKind::Rapid, [60.0, -10.0, 25.0], 0.0),
            mv(MoveKind::Linear, [60.0, -10.0, 1.0], 300.0),
            mv(MoveKind::Linear, [x, -10.0, 1.0], 300.0),
            mv(MoveKind::Linear, [x, 40.0, 1.0], 300.0),
        ];
        path_of(&op, tool, moves)
    };
    let kinds = |path: Toolpath| -> Vec<String> { holding(&stock_of(&s, &su, vec![path])).iter().map(|i| i.kind.clone()).collect() };
    // .015 in into it rubs, .025 in is a hit, with a shank wider than the flutes and with one that isn't.
    for (tool, half) in [("em6", 5.0), ("em6s", 3.0)] {
        assert_eq!(kinds(beside(tool, half, 0.381)), ["shank_rubs_stock"], "{tool}");
        assert_eq!(kinds(beside(tool, half, 0.635)), ["shank_hits_stock"], "{tool}");
    }
    // The window is told of a rub at once, in yellow, before the part is checked, and never as the
    // whole check.
    let found = stock_of(&s, &su, vec![beside("em6", 5.0, 0.381)]);
    let hits = worst_first(holding(&found).into_iter().cloned().collect());
    let said = stock_found("cam.simulate", (&s.doc.manufacture, &su), &found, &hits, &[], DisplayUnits::Millimetres.into()).unwrap();
    assert_eq!(
        (&said["issues"][0]["kind"], &said["unchecked_whole"], &said["checked"]),
        (&json!("shank_rubs_stock"), &json!(true), &json!(false)),
        "{said}"
    );
    assert!(said["rubs"][0].as_str().unwrap().contains("mm deep") && said["alerts"] == json!([]), "{said}");
    // A 6 mm hole plunged 18 mm deep: past the flutes the 10 mm shank comes down onto the stock. Red,
    // as it is at a rapid; the 6 mm shank follows its flutes down.
    let plunge = |tool: &str, kind: MoveKind, z: f64| {
        let feed = if kind == MoveKind::Rapid { 0.0 } else { 300.0 };
        path_of(&op, tool, vec![mv(MoveKind::Rapid, [20.0, 15.0, 25.0], 0.0), mv(kind, [20.0, 15.0, z], feed)])
    };
    assert_eq!(kinds(plunge("em6", MoveKind::Linear, 2.0)), ["shank_hits_stock"]);
    assert!(kinds(plunge("em6s", MoveKind::Linear, 2.0)).is_empty());
    for kind in [MoveKind::Linear, MoveKind::Rapid] {
        let found = stock_of(&s, &su, vec![plunge("em6", kind, 2.0)]);
        let hits: Vec<_> = holding(&found).into_iter().cloned().collect();
        assert!(super::rubs_of(&hits).is_empty() && !super::alerts_of(&[], &hits, &[], &[], &[]).is_empty(), "{found:?}");
    }
    // Only 8 mm deep, within the flutes: nothing holds.
    assert!(kinds(plunge("em6", MoveKind::Linear, 12.0)).is_empty());
}

/// A stock so big that its cells can't tell .040 in: a closer look tells a shank that far in from one
/// that only rubs.
#[test]
fn a_shank_driven_into_a_big_stock_is_told_from_one_that_rubs() {
    let (mut s, setup, op) = session_with_setup("OP20");
    let mut su = boxed(&mut s, &setup);
    su.stock = Stock::Box { min: [0.0, 0.0, -40.0], max: [900.0, 140.0, 0.0], tenon: None };
    put_setup(&mut s, &su);
    let mut thin = end_mill();
    for (key, value) in [("id", json!("em6")), ("number", json!(2)), ("diameter", json!(6.0)), ("shaft_diameter", json!(6.0)), ("flute_length", json!(12.0))] {
        thin[key] = value;
    }
    thin["shoulder_length"] = json!(14.0);
    run(&mut s, "cam.tools.add", json!({"tools": [thin]}));
    // Along the stock's end 30 down, the shank `deep` into it above the flutes.
    let held = |deep: f64| -> Vec<(String, bool)> {
        let x = 903.0 - deep;
        let moves = vec![
            mv(MoveKind::Rapid, [930.0, -10.0, 5.0], 0.0),
            mv(MoveKind::Linear, [930.0, -10.0, -30.0], 300.0),
            mv(MoveKind::Linear, [x, -10.0, -30.0], 300.0),
            mv(MoveKind::Linear, [x, 150.0, -30.0], 300.0),
        ];
        holding(&stock_of(&s, &su, vec![path_of(&op, "em6", moves)])).iter().map(|i| (i.kind.clone(), i.may_touch)).collect()
    };
    let rubs = held(0.381);
    assert!(!rubs.is_empty() && rubs.iter().all(|(kind, _)| kind == "shank_rubs_stock"), "{rubs:?}");
    for deep in [0.9, 2.0] {
        let hits = held(deep);
        assert!(hits.contains(&("shank_hits_stock".to_string(), false)), "{deep}: {hits:?}");
    }
}

/// George asked for the shortest safe stick-out of each tool. A tool 18 mm down in a box stock: its
/// holder has to stand 18 up, and .508 more.
#[test]
fn the_shortest_stick_out_over_the_stock_is_told_and_too_short_is_said() {
    use solidcraft_doc::manufacture::model::{Holder, HolderSegment};
    let (mut s, setup, op) = session_with_setup("OP20");
    let su = boxed(&mut s, &setup);
    let segments = vec![HolderSegment { height: 40.0, lower_diameter: 30.0, upper_diameter: 30.0 }];
    let set = |s: &mut Session, stick: f64, held: bool| {
        let tool = &mut std::sync::Arc::make_mut(&mut s.doc_mut().manufacture).tools[0];
        (tool.flute_length, tool.shoulder_length, tool.body_length) = (12.0, 12.0, stick);
        tool.holder = held.then(|| Holder { description: "h".into(), product_id: None, segments: segments.clone() });
    };
    let down = path_of(&op, "em10", vec![mv(MoveKind::Rapid, [20.0, 15.0, 45.0], 0.0), mv(MoveKind::Linear, [20.0, 15.0, 2.0], 300.0)]);
    let told = |s: &Session| {
        let found = stock_of(s, &su, vec![down.clone()]);
        shortest_stick_outs(s, &su, &found.stick_outs, &[])
    };
    set(&mut s, 40.0, true);
    let long = told(&s);
    let [one] = &long[..] else { panic!("{long:?}") };
    assert_eq!((one.operation.as_str(), one.tool.as_str(), one.now, one.too_short), (op.as_str(), "em10", 40.0, false));
    // 18.508 in steps of .254: 73 of them.
    assert!((one.shortest.unwrap() - 73.0 * 0.254).abs() < 0.26, "{one:?}");
    // Sticking out less than it needs: the same length, and said to be too short.
    set(&mut s, 15.0, true);
    let short = told(&s);
    assert!(short[0].too_short && short[0].shortest == one.shortest && short[0].now == 15.0, "{short:?}");
    // Clear, but by less than the clearance: never longer than what was just seen to clear.
    set(&mut s, 18.2, true);
    let near = told(&s);
    assert!(!near[0].too_short && near[0].shortest == Some(18.2), "{near:?}");
    // No holder: nothing to say.
    set(&mut s, 40.0, false);
    assert!(told(&s).is_empty());
}

/// George, 2026-12-24: with a machine picked, its spindle ran into the stock and nothing said so. A
/// tool 40 mm out of its holder cuts beside a box stock 60 mm deep.
#[test]
fn the_machines_spindle_in_the_stock_is_red_and_no_machine_says_it_is_not_checked() {
    use solidcraft_doc::manufacture::model::{Holder, HolderSegment};
    let (mut s, setup, op) = session_with_setup("OP20");
    std::sync::Arc::make_mut(&mut s.doc_mut().manufacture).machines.push(solidcraft_cam_kinematics::vf_2ss());
    let mut su = boxed(&mut s, &setup);
    su.stock = Stock::Box { min: [-5.0, -5.0, -40.0], max: [45.0, 35.0, 20.0], tenon: None };
    put_setup(&mut s, &su);
    // 20 mm off the stock's side, down to 25 mm under the spindle's reach.
    let down = path_of(&op, "em10", vec![mv(MoveKind::Rapid, [70.0, 15.0, 60.0], 0.0), mv(MoveKind::Linear, [70.0, 15.0, -45.0], 300.0)]);
    // With no holder on the tool how low a spindle would come isn't known, so nothing is said of it.
    let found = stock_of(&s, &su, vec![down.clone()]);
    assert!(holding(&found).is_empty() && !found.notes.iter().chain(&found.unchecked).any(|n| n.contains("spindle")), "{found:?}");
    let segments = vec![HolderSegment { height: 10.0, lower_diameter: 20.0, upper_diameter: 20.0 }];
    let holder = Holder { description: "h".into(), product_id: None, segments };
    let hold = |s: &mut Session, h: Option<Holder>| std::sync::Arc::make_mut(&mut s.doc_mut().manufacture).tools[0].holder = h;
    hold(&mut s, Some(holder.clone()));
    let found = stock_of(&s, &su, vec![down.clone()]);
    assert!(holding(&found).is_empty() && found.unchecked.is_empty(), "{found:?}");
    assert!(found.notes.iter().any(|n| n.contains("no machine is picked") && n.contains("spindle")), "{found:?}");
    // Where the spindle stays over the stock there is nothing to say.
    let above = stock_of(&s, &su, vec![hand_path(&op)]);
    assert!(!above.notes.iter().chain(&above.unchecked).any(|n| n.contains("spindle")), "{above:?}");
    su.machine = Some(s.doc.manufacture.machines[0].id.clone());
    put_setup(&mut s, &su);
    // With a machine, a tool with no holder may be in the stock: said, not measured.
    hold(&mut s, None);
    let found = stock_of(&s, &su, vec![down.clone()]);
    assert!(holding(&found).is_empty() && found.unchecked.iter().any(|w| w.contains("no holder") && w.contains("spindle")), "{found:?}");
    // However many moves that guess is made on, it is that one line: no "places not listed" of
    // which no list says anything (three finishing passes read "more than 1000 places" so).
    let mut long = down.clone();
    long.moves.extend((0..1200).map(|k| mv(MoveKind::Linear, [if k % 2 == 0 { 71.0 } else { 70.0 }, 15.0, -45.0], 300.0)));
    let many = stock_of(&s, &su, vec![long]);
    assert!(holding(&many).is_empty() && many.unchecked == found.unchecked, "{:?}", many.unchecked);
    // On a holder 10 mm high it comes 15 mm into the stock.
    hold(&mut s, Some(holder));
    let found = stock_of(&s, &su, vec![down.clone()]);
    let hits = holding(&found);
    assert_eq!(hits.len(), 1, "{found:?}");
    assert_eq!((hits[0].kind.as_str(), hits[0].move_index, hits[0].may_touch), ("spindle_hits_stock", Some(1), false));
    assert!(hits[0].message.contains("the machine's spindle hits the stock"), "{found:?}");
    assert!(hits[0].depth.is_some_and(|d| (d - 15.0).abs() < 0.01), "{found:?}");
    assert!(!found.details.iter().any(|n| n.contains("is a guess")) && found.unchecked.is_empty(), "{found:?}");
    // One whose head nobody has measured says its size is a guess.
    std::sync::Arc::make_mut(&mut s.doc_mut().manufacture).machines[0] = solidcraft_cam_kinematics::vm_6();
    su.machine = Some("haas-vm-6".into());
    put_setup(&mut s, &su);
    let found = stock_of(&s, &su, vec![down.clone()]);
    assert!(found.details.iter().any(|n| n.contains("is a guess")) && holding(&found)[0].message.contains("is a guess"), "{found:?}");
    // A machine whose spindle has no shape: a plain note where it matters, and nothing where it doesn't.
    std::sync::Arc::make_mut(&mut s.doc_mut().manufacture).machines[0].models.clear();
    let found = stock_of(&s, &su, vec![down]);
    assert!(holding(&found).is_empty() && found.unchecked.is_empty(), "{found:?}");
    assert!(found.notes.iter().any(|w| w.contains("has no spindle shape")), "{found:?}");
    let above = stock_of(&s, &su, vec![hand_path(&op)]);
    assert!(!above.notes.iter().chain(&above.unchecked).any(|n| n.contains("spindle")), "{above:?}");
}

/// Verify Vera (2026-12-24): a hit stays red, move for move, when Simulate goes on from kept stock.
#[test]
fn a_spindle_and_a_holder_in_the_stock_read_the_same_from_kept_stock_as_from_the_start() {
    use solidcraft_doc::manufacture::model::{Holder, HolderSegment};
    let made = || {
        let (mut s, setup, op) = session_with_setup("OP20");
        let vf2 = solidcraft_cam_kinematics::vf_2ss();
        let mut su = boxed(&mut s, &setup);
        su.stock = Stock::Box { min: [-5.0, -5.0, -40.0], max: [45.0, 35.0, 20.0], tenon: None };
        su.machine = Some(vf2.id.clone());
        let mut more = su.operations[0].clone();
        more.id = "more".into();
        su.operations.push(more);
        put_setup(&mut s, &su);
        let m = std::sync::Arc::make_mut(&mut s.doc_mut().manufacture);
        m.machines.push(vf2);
        let segments = vec![HolderSegment { height: 10.0, lower_diameter: 20.0, upper_diameter: 20.0 }];
        m.tools[0].holder = Some(Holder { description: "h".into(), product_id: None, segments });
        (s, su, op)
    };
    let cut = |op: &str| {
        let to = |kind: MoveKind, x: f64, z: f64| {
            let feed = if kind == MoveKind::Rapid { 0.0 } else { 500.0 };
            mv(kind, [x, 15.0, z], feed)
        };
        path_of(op, "em10", vec![to(MoveKind::Rapid, -20.0, 40.0), to(MoveKind::Linear, -20.0, 12.0), to(MoveKind::Linear, 60.0, 12.0)])
    };
    // Down in the middle, holder and all, then beside the stock where only the spindle reaches it.
    let down = path_of(
        "more",
        "em10",
        [(20.0, 60.0), (20.0, -25.0), (20.0, 60.0), (70.0, 60.0), (70.0, -45.0)].map(|(x, z)| mv(MoveKind::Linear, [x, 15.0, z], 300.0)).to_vec(),
    );
    let (s, su, op) = made();
    let whole = stock_of(&s, &su, vec![cut(&op), down.clone()]);
    let kinds: Vec<&str> = holding(&whole).iter().map(|i| i.kind.as_str()).collect();
    assert!(kinds.contains(&"spindle_hits_stock") && kinds.contains(&"holder_hits_stock"), "{whole:?}");
    let (s, su, op) = made();
    assert!(holding(&stock_of(&s, &su, vec![cut(&op)])).is_empty());
    assert_eq!(format!("{:?}", stock_of(&s, &su, vec![cut(&op), down])), format!("{whole:?}"));
}

#[test]
fn a_stopped_stock_check_holds() {
    let (mut s, setup, op) = session_with_setup("OP20");
    let su = boxed(&mut s, &setup);
    let own = vec![(op.clone(), Arc::new(hand_path(&op)))];
    let found = crate::cmd::manufacture_stock_check::stock_check(&s, &[(su.id.clone(), own)], &|| true, DisplayUnits::Millimetres.into());
    assert!(found.unchecked.iter().any(|w| w.contains("stopped")), "{found:?}");
}

#[test]
fn a_stock_check_asked_again_reads_the_kept_stock_and_says_the_same() {
    let (mut s, setup, op) = session_with_setup("OP20");
    // The 6 mm tool the paths below use, in the program (a tool not in it is said as not
    // checked, and nothing would hold).
    let mut thin = end_mill();
    thin["id"] = json!("em6");
    thin["number"] = json!(2);
    thin["diameter"] = json!(6.0);
    run(&mut s, "cam.tools.add", json!({"tools": [thin.clone()]}));
    let su = boxed(&mut s, &setup);
    // A rapid down into the stock: it holds.
    let into = path_of(&op, "em6", vec![mv(MoveKind::Rapid, [20.0, 15.0, 25.0], 0.0), mv(MoveKind::Rapid, [20.0, 15.0, 2.0], 0.0)]);
    let first = stock_of(&s, &su, vec![into.clone()]);
    assert!(!holding(&first).is_empty(), "{first:?}");
    // Asked again, from the kept stock: the same, line for line.
    assert_eq!(format!("{:?}", stock_of(&s, &su, vec![into.clone()])), format!("{first:?}"));
    // A changed toolpath is simulated again: the same answer as a session that never kept one.
    let shallow = path_of(&op, "em6", vec![mv(MoveKind::Rapid, [20.0, 15.0, 25.0], 0.0), mv(MoveKind::Linear, [20.0, 15.0, 12.0], 300.0)]);
    let changed = stock_of(&s, &su, vec![shallow.clone()]);
    assert!(holding(&changed).is_empty(), "{changed:?}");
    let (mut fresh, setup2, _) = session_with_setup("OP20");
    run(&mut fresh, "cam.tools.add", json!({"tools": [thin]}));
    let su2 = boxed(&mut fresh, &setup2);
    assert_eq!(format!("{:?}", stock_of(&fresh, &su2, vec![shallow])), format!("{changed:?}"));
    // And the first again: what was found the first time.
    assert_eq!(format!("{:?}", stock_of(&s, &su, vec![into])), format!("{first:?}"));
}

#[test]
fn the_stock_follows_the_setup_it_comes_from() {
    let (mut s, first, op) = session_with_setup("OP20");
    let first = boxed(&mut s, &first).id;
    let second = run(&mut s, "cam.setup.create", json!({"name": "OP30"}))["setup"].as_str().unwrap().to_string();
    let mut su = s.doc.manufacture.setup(&second).unwrap().clone();
    su.stock = Stock::FromSetup { setup: first.clone(), cuts: Vec::new(), tenon: None };
    put_setup(&mut s, &su);
    // The first setup cuts a 16 mm slot 10 mm deep along X (two passes 6 mm apart).
    let slot = path_of(
        &op,
        "em10",
        vec![
            mv(MoveKind::Rapid, [-20.0, 12.0, 25.0], 0.0),
            mv(MoveKind::Linear, [-20.0, 12.0, 10.0], 600.0),
            mv(MoveKind::Linear, [60.0, 12.0, 10.0], 600.0),
            mv(MoveKind::Linear, [60.0, 18.0, 10.0], 600.0),
            mv(MoveKind::Linear, [-20.0, 18.0, 10.0], 600.0),
        ],
    );
    // The second rapids along the middle of that slot, 5 mm above its floor.
    let along = path_of(&op, "em10", vec![mv(MoveKind::Rapid, [-20.0, 15.0, 15.0], 0.0), mv(MoveKind::Rapid, [60.0, 15.0, 15.0], 0.0)]);
    let one = |paths: Vec<Toolpath>| -> Vec<(String, Arc<Toolpath>)> { paths.into_iter().map(|t| (t.operation.clone(), Arc::new(t))).collect() };
    let check = |chain: &[(String, Vec<(String, Arc<Toolpath>)>)]| crate::cmd::manufacture_stock_check::stock_check(&s, chain, &|| false, DisplayUnits::Millimetres.into());
    let carried = check(&[(first.clone(), one(vec![slot])), (second.clone(), one(vec![along.clone()]))]);
    assert!(holding(&carried).is_empty() && carried.unchecked.is_empty(), "through the slot the first setup cut: {carried:?}");
    // Its stock is the first setup's whole box when the first cut nothing: the rapid hits it.
    let uncut = check(&[(first.clone(), Vec::new()), (second.clone(), one(vec![along]))]);
    assert!(!holding(&uncut).is_empty(), "{uncut:?}");
    // A stock taken from a setup that does not run before is refused by name.
    let m = &s.doc.manufacture;
    let si = m.setups.iter().position(|x| x.id == second).unwrap();
    assert!(crate::cmd::manufacture_stock_check::stock_chain(m, si).unwrap().len() == 2);
    let mut back = m.setup(&first).unwrap().clone();
    back.stock = Stock::FromSetup { setup: second.clone(), cuts: Vec::new(), tenon: None };
    put_setup(&mut s, &back);
    let fi = s.doc.manufacture.setups.iter().position(|x| x.id == first).unwrap();
    assert!(crate::cmd::manufacture_stock_check::stock_chain(&s.doc.manufacture, fi).unwrap_err().contains("does not run before"));
}

#[test]
fn a_rub_in_a_wall_the_setup_before_cut_is_red_only_when_all_that_setup_did_is_known() {
    // Verify Vera (2026-12-24): stock from the setup before had no closer look, so a .030 in rub
    // along a wall it had cut stayed in the note.
    let (mut s, first, op) = session_with_setup("OP20");
    let mut su = boxed(&mut s, &first);
    // 42 x 36 in: cells of about 2 mm.
    su.stock = Stock::Box { min: [0.0, 0.0, -10.0], max: [1066.8, 914.4, 0.0], tenon: None };
    put_setup(&mut s, &su);
    let second = run(&mut s, "cam.setup.create", json!({"name": "OP30"}))["setup"].as_str().unwrap().to_string();
    let mut next = s.doc.manufacture.setup(&second).unwrap().clone();
    next.stock = Stock::FromSetup { setup: first.clone(), cuts: Vec::new(), tenon: None };
    next.wcs = su.wcs.clone();
    put_setup(&mut s, &next);
    let slot = |x: f64| {
        let cut = |y: f64, z: f64| mv(MoveKind::Linear, [x, y, z], 500.0);
        path_of(&op, "em10", vec![mv(MoveKind::Rapid, [x, 400.0, 5.0], 0.0), cut(400.0, -8.0), cut(480.0, -8.0), mv(MoveKind::Rapid, [x, 480.0, 5.0], 0.0)])
    };
    let along = |x: f64| path_of(&op, "em10", [(470.0, 5.0), (470.0, -8.0), (410.0, -8.0)].map(|(y, z)| mv(MoveKind::Rapid, [x, y, z], 0.0)).to_vec());
    let check = |s: &Session, x: f64, rub: f64| {
        let one = |t: Toolpath| vec![(t.operation.clone(), Arc::new(t))];
        let chain = [(first.clone(), one(slot(x))), (second.clone(), one(along(x + rub)))];
        crate::cmd::manufacture_stock_check::stock_check(s, &chain, &|| false, DisplayUnits::Millimetres.into())
    };
    let red = |found: &crate::cmd::manufacture_stock_check::StockCheck| holding(found).iter().any(|i| i.kind == "rapid_into_stock" && !i.may_touch);
    let places = || (0..6).map(|k| 500.0 + 0.35 * f64::from(k));
    for x in places() {
        assert!(red(&check(&s, x, 0.762)), "slot at {x}");
        // Back along the wall it cut: in the note on walls already cut, no line of its own.
        let along = check(&s, x, 0.0);
        assert!(along.issues.is_empty() && along.unchecked.is_empty(), "slot at {x}, no rub: {along:?}");
        assert!(along.details.iter().any(|n| n.contains("wall or floor already cut")), "slot at {x}, no rub: {along:?}");
    }
    // Another toolpath of the first setup that was not simulated: what it cut is not known.
    let m = std::sync::Arc::make_mut(&mut s.doc_mut().manufacture);
    let ops = &mut m.setups.iter_mut().find(|x| x.id == first).unwrap().operations;
    let mut more = ops[0].clone();
    more.id = "more".into();
    ops.push(more);
    let sure = places().filter(|&x| red(&check(&s, x, 0.762))).count();
    assert!(sure < 6, "the check's own cells find some of them, never all");
    // Nor is a wall it did cut told from uncut stock then.
    let along = check(&s, 500.0, 0.0);
    assert!(along.issues.iter().any(|i| i.may_touch), "{along:?}");
}

#[test]
fn a_full_list_is_red_with_its_worst_place_and_only_a_note_when_all_of_it_is_the_checks_own_skin() {
    let (mut s, setup, op) = session_with_setup("OP20");
    let setup = boxed(&mut s, &setup).id;
    let check = |z: f64, moves: Vec<Move>| {
        let mut all = vec![mv(MoveKind::Rapid, [-20.0, 15.0, 25.0], 0.0), mv(MoveKind::Rapid, [-20.0, 15.0, z], 0.0)];
        all.extend(moves);
        let one = vec![(op.clone(), Arc::new(path_of(&op, "em10", all)))];
        crate::cmd::manufacture_stock_check::stock_check(&s, &[(setup.clone(), one)], &|| false, DisplayUnits::Millimetres.into())
    };
    let back_and_forth = |z: f64| (0..1200).map(move |k| mv(MoveKind::Rapid, [if k % 2 == 0 { 20.0 } else { 22.0 }, 15.0, z], 0.0));
    // Back and forth 1200 times in the slot it has just cut: no more than the thin layer kept there.
    let mut moves = vec![mv(MoveKind::Linear, [60.0, 15.0, 10.0], 500.0)];
    moves.extend(back_and_forth(10.0));
    let skin = check(10.0, moves);
    assert!(skin.issues.is_empty() && skin.unchecked.is_empty(), "{:?} {:?}", skin.issues.first(), skin.unchecked);
    assert!(skin.details.iter().any(|n| n.contains("on at least 1000 moves") && n.contains("wall or floor already cut")), "{:?}", skin.details);
    // As often through stock no cut has reached, 5 deep, and 8 deep once in the middle of it.
    let mut moves: Vec<Move> = back_and_forth(15.0).collect();
    moves[700].to[2] = 12.0;
    let hits = check(15.0, moves);
    let red: Vec<_> = hits.unchecked.iter().filter(|l| l.contains("not listed")).collect();
    assert!(matches!(red[..], [l] if l.contains(" of them not listed; the deepest is 8.") && l.ends_with(" deep, at move 703")), "{red:?}");
}

#[test]
fn a_saw_cut_between_setups_takes_away_the_stock_a_rapid_would_have_hit() {
    use solidcraft_doc::manufacture::model::SawCut;
    let (mut s, first, op) = session_with_setup("OP20");
    let first = boxed(&mut s, &first);
    let second = run(&mut s, "cam.setup.create", json!({"name": "OP30"}))["setup"].as_str().unwrap().to_string();
    let mut su = s.doc.manufacture.setup(&second).unwrap().clone();
    su.wcs = first.wcs.clone();
    // Sawn flat 12 mm up the first setup's stock, the top 8 mm taken away. The cut is in design
    // coordinates, so it is put through the first setup's WCS.
    let w = &first.wcs;
    let at = |k: usize| w.origin[k] + 12.0 * w.z_axis[k];
    let cut = SawCut { point: [at(0), at(1), at(2)], normal: w.z_axis, note: String::new() };
    su.stock = Stock::FromSetup { setup: first.id.clone(), cuts: vec![cut], tenon: None };
    put_setup(&mut s, &su);
    let along = |z: f64| path_of(&op, "em10", vec![mv(MoveKind::Rapid, [-20.0, 15.0, z], 0.0), mv(MoveKind::Rapid, [60.0, 15.0, z], 0.0)]);
    let one = |t: Toolpath| vec![(t.operation.clone(), Arc::new(t))];
    let check =
        |t: Toolpath| crate::cmd::manufacture_stock_check::stock_check(&s, &[(first.id.clone(), Vec::new()), (second.clone(), one(t))], &|| false, DisplayUnits::Millimetres.into());
    // 15 mm up, through what the saw took away: nothing holds.
    let sawn = check(along(15.0));
    assert!(holding(&sawn).is_empty() && sawn.unchecked.is_empty(), "{sawn:?}");
    // 8 mm up, through what the saw left: it still holds.
    let left = check(along(8.0));
    assert!(holding(&left).iter().any(|i| i.kind == "rapid_into_stock"), "{left:?}");
}

#[test]
fn a_stop_writes_nothing_and_each_step_is_said() {
    use std::cell::RefCell;
    let (mut s, setup, _) = session_with_part("OP20");
    with_machine(&mut s, &setup);
    let gcode = scratch("stopped");
    run(&mut s, "cam.job.set", json!({"work_order": "26-1177", "part": "ACME-1234", "sheet_folder": gcode.to_string_lossy()}));
    let steps = RefCell::new(Vec::new());
    let progress = |step: OutputStep| steps.borrow_mut().push(step);
    // Stopped as the part check starts its first operation.
    let cancel = || steps.borrow().iter().any(|x| matches!(x, OutputStep::Part { .. }));
    let w = Watch { cancel: &cancel, progress: &progress };
    let r = post_with(&mut s, &json!({"setup": setup}), &w).unwrap();
    assert_eq!(r["held"], json!(true), "{r}");
    assert!(r["unchecked"].as_array().unwrap().iter().any(|u| u.as_str().unwrap().contains("stopped before the program was written")), "{r}");
    assert!(!gcode.join("OP20").exists(), "nothing written");
    let steps = steps.into_inner();
    assert_eq!(steps.first(), Some(&OutputStep::Toolpaths), "{steps:?}");
    let op_name = s.doc.manufacture.setup(&setup).unwrap().operations[0].name.clone();
    assert!(steps.contains(&OutputStep::Part { done: 0, of: 1, operation: op_name }), "{steps:?}");
    assert!(steps.contains(&OutputStep::Stock), "{steps:?}");
    // The window lets a stopped post go when it hasn't heard it is writing: so a stop asked for by
    // the time that is said still writes nothing, and one that writes has said so.
    let writing = std::cell::Cell::new(0u32);
    let said = |step: OutputStep| writing.set(writing.get() + u32::from(step == OutputStep::Writing));
    let r = post_with(&mut s, &json!({"setup": setup}), &Watch { cancel: &|| writing.get() > 0, progress: &said }).unwrap();
    assert_eq!((writing.get(), &r["held"]), (1, &json!(true)), "{r}");
    assert!(!gcode.join("OP20").exists(), "nothing written");
    writing.set(0);
    let r = post_with(&mut s, &json!({"setup": setup}), &Watch { cancel: &|| false, progress: &said }).unwrap();
    assert_eq!((writing.get(), &r["held"]), (1, &json!(false)), "{r}");
    assert!(gcode.join("OP20").exists(), "written");
    let _ = std::fs::remove_dir_all(&gcode);
}

/// Sent as a command by a client that then cancels it (comparison part 9, 2026-12-22: such a post
/// could not be stopped), the post stops where the window's own Stop would, writing nothing.
#[test]
fn a_cancelled_client_command_stops_the_post_and_writes_nothing() {
    let (mut s, setup, _) = session_with_part("OP20");
    with_machine(&mut s, &setup);
    let dir = scratch("cancelled-command");
    let path = dir.join("a.nc");
    let params = json!({"setup": setup, "path": path.to_string_lossy()});
    let progress = std::sync::Arc::new(solidcraft_doc::progress::Progress::default());
    progress.cancel();
    let r = solidcraft_doc::progress::watch(progress, || refused(&mut s, "cam.post", params.clone()));
    assert!(r.contains("cancelled"), "{r}");
    assert!(!path.exists(), "nothing written");
    // Watched and not cancelled, it is written.
    let r = solidcraft_doc::progress::watch(Default::default(), || run(&mut s, "cam.post", params));
    assert_eq!(r["held"], json!(false), "{r}");
    assert!(path.is_file(), "written");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_stop_inside_one_operations_part_check_leaves_it_unchecked_and_holds_the_post() {
    use std::cell::Cell;
    let (mut s, setup, op) = session_with_part("OP20");
    with_machine(&mut s, &setup);
    let gcode = scratch("stopped-inside");
    run(&mut s, "cam.job.set", json!({"work_order": "26-1177", "part": "ACME-1234", "sheet_folder": gcode.to_string_lossy()}));
    // The first asks (before the operation, and while the bodies are read) say go on; every one
    // inside the operation's check says stop.
    let asks = Cell::new(0u32);
    let reading = || crate::cmd::manufacture_part_check::READING.get();
    let cancel = || {
        if !reading() {
            asks.set(asks.get() + 1);
        }
        !reading() && asks.get() > 2
    };
    let paths = crate::cmd::manufacture_toolpath::setup_toolpaths(&mut s, &setup).unwrap();
    let check = crate::cmd::manufacture_part_check::part_gouges(&s, &setup, &paths, &cancel).unwrap();
    assert!(check.cancelled, "{check:?}");
    assert!(check.partly.iter().any(|(o, why)| *o == op && why.contains("stopped partway")), "{check:?}");
    // Post: stopped, nothing written. The post asks before the part check too (the machine check
    // of #436), so its asks count only once the part check has started its operation.
    let started = Cell::new(false);
    asks.set(0);
    let cancel_in_check = || {
        if started.get() && !reading() {
            asks.set(asks.get() + 1);
        }
        !reading() && asks.get() > 2
    };
    let progress = |step: OutputStep| {
        if matches!(step, OutputStep::Part { .. }) {
            started.set(true);
        }
    };
    let w = Watch { cancel: &cancel_in_check, progress: &progress };
    let r = post_with(&mut s, &json!({"setup": setup}), &w).unwrap();
    assert_eq!(r["held"], json!(true), "{r}");
    assert!(r["unchecked"].as_array().unwrap().iter().any(|u| u.as_str().unwrap().contains("stopped partway")), "{r}");
    assert!(!gcode.join("OP20").exists(), "nothing written");
    let _ = std::fs::remove_dir_all(&gcode);
}

/// A drill into the fixture under its hole is a hit in Simulate, with its place and depth, and not
/// a check left undone; Post and Simulate say it in the same words (George's first part,
/// 2026-12-25: "Not wholly checked: the tool goes into the vise").
#[test]
fn a_drill_into_a_fixture_is_a_hit_and_not_left_unchecked() {
    use solidcraft_doc::manufacture::model::{Finding, FindingKind};
    let (mut s, setup, op) = session_with_setup("OP20");
    let su = s.doc.manufacture.setup(&setup).unwrap().clone();
    let drills = Finding { at: [10.0, 5.0, -21.0], kind: FindingKind::DrillsIntoFixture { fixture: "Vise".into(), depth: 2.54 } };
    let undone = Finding { at: [0.0; 3], kind: FindingKind::PickLeftOut { pick: "Part::f1".into(), why: "it is gone".into() } };
    let mut t = hand_path(&op);
    t.findings = vec![drills.clone(), undone];
    let paths = [(op.clone(), Arc::new(t))];
    let units = SheetUnits::from(DisplayUnits::Inches);
    let hits = made_hits(&su, &paths, &[], units);
    let [hit] = hits.as_slice() else { panic!("{hits:?}") };
    assert_eq!((hit.operation.as_str(), hit.kind.as_str(), hit.depth), (op.as_str(), DRILLS_INTO, Some(2.54)));
    assert!(hit.at.is_some_and(|a| a.iter().zip([10.0, 5.0, -21.0]).all(|(a, b)| (a - b).abs() < 1e-9)), "{hit:?}");
    assert!(hit.message.contains("the tool goes 0.1000\" into Vise"), "{hit:?}");
    // Left undone is only what was: the pick. Post has both lines, the hit's word for word.
    let left = finding_holds_of(&su, &paths, units, |k| !is_hit(k));
    assert!(left.len() == 1 && left[0].1.contains("a pick was left out"), "{left:?}");
    let post = finding_holds(&su, &paths, units);
    assert!(post.len() == 2 && post.contains(&hit.message), "{post:?}");
    // The check has the same hit at that hole: it is said once. One at another hole hides nothing.
    let check = |x: f64| {
        let mut h = hit.clone();
        h.kind = "fixture".into();
        h.design_at = h.design_at.map(|d| [d[0] + x, d[1], d[2] + 0.3]);
        made_hits(&su, &paths, &[h], units).len()
    };
    assert_eq!((check(0.0), check(20.0)), (0, 1));

    // The whole way: a pin stands in a through hole and the drill goes down on it.
    run(
        &mut s,
        "solid.cylinder",
        json!({"radius": 2, "height": 20, "base": [20, 15, 0], "axis": [0, 0, 1], "operation": "cut", "targets": ["Part"]}),
    );
    run(
        &mut s,
        "solid.cylinder",
        json!({"radius": 1, "height": 15, "base": [20, 15, -10], "axis": [0, 0, 1], "operation": "new", "body_name": "Pin"}),
    );
    let wall = crate::cmd::manufacture_toolpath::tests::face_named(
        &s,
        |f| matches!(f, solidcraft_kernel::FaceSurface::Cylinder { radius, .. } if (radius - 2.0).abs() < 1e-9),
    );
    run(&mut s, "cam.setup.update", json!({"setup": setup, "fixture_bodies": ["Pin"]}));
    run(&mut s, "cam.operation.delete", json!({"operation": op}));
    let mut drill = end_mill();
    for (key, value) in
        [("id", json!("d4")), ("number", json!(2)), ("kind", json!("drill")), ("diameter", json!(4.0)), ("shaft_diameter", json!(4.0))]
    {
        drill[key] = value;
    }
    run(&mut s, "cam.tools.add", json!({"tools": [drill]}));
    let op = run(
        &mut s,
        "cam.operation.create",
        json!({"setup": setup, "tool": "d4", "spindle_rpm": 3000.0, "cutting_feed": 200.0, "plunge_feed": 100.0,
            "kind": {"kind": "three_axis", "strategy": "drill", "holes": [wall], "cycle": {"cycle": "drill", "dwell_s": 0.0}}}),
    )["operation"]
        .as_str()
        .unwrap()
        .to_string();
    let r = run(&mut s, "cam.simulate", json!({"setup": setup}));
    let issues = r["issues"].as_array().unwrap();
    let on_pin: Vec<&Value> =
        issues.iter().filter(|i| i["operation"] == json!(op) && (i["kind"] == json!("fixture") || i["kind"] == json!(DRILLS_INTO))).collect();
    assert!(!on_pin.is_empty(), "{r}");
    assert!(!on_pin.iter().any(|i| i["design_at"].is_null()), "{on_pin:?}");
    let into = |list: &Value| list.as_array().into_iter().flatten().any(|l| l.to_string().contains("stop it higher or move the fixture"));
    assert!(!into(&r["unchecked"]) && !into(&r["unchecked_operations"]), "{r}");
}

/// A vise's file can give a knob or a cover as a bare surface, with no metal behind it: Simulate
/// finds a drill that goes down on it all the same.
#[test]
fn a_drill_into_a_fixture_that_is_only_a_surface_is_a_hit() {
    let (mut s, setup, op) = session_with_part("OP20");
    let through = json!({"radius": 2, "height": 20, "base": [20, 15, 0], "axis": [0, 0, 1], "operation": "cut", "targets": ["Part"]});
    run(&mut s, "solid.cylinder", through);
    let wall = crate::cmd::manufacture_toolpath::tests::face_named(
        &s,
        |f| matches!(f, solidcraft_kernel::FaceSurface::Cylinder { radius, .. } if (radius - 2.0).abs() < 1e-9),
    );
    // A tube's skin, from 10 under the part to 5 up in the hole, whose wall runs under the drill.
    run(&mut s, "sketch.create", json!({"plane": "XY", "name": "S"}));
    run(&mut s, "sketch.circle.center", json!({"sketch": "S", "center": [20, 15], "radius": 1}));
    run(&mut s, "surface.extrude", json!({"sketch": "S", "distance": 5, "body_name": "Knob"}));
    assert!(s.model.state().bodies.iter().any(|b| b.name == "Knob" && b.body.is_surface()));
    run(&mut s, "cam.setup.update", json!({"setup": setup, "fixture_bodies": ["Knob"]}));
    run(&mut s, "cam.operation.delete", json!({"operation": op}));
    let mut drill = end_mill();
    for (key, value) in
        [("id", json!("d4")), ("number", json!(2)), ("kind", json!("drill")), ("diameter", json!(4.0)), ("shaft_diameter", json!(4.0))]
    {
        drill[key] = value;
    }
    run(&mut s, "cam.tools.add", json!({"tools": [drill]}));
    let kind = json!({"kind": "three_axis", "strategy": "drill", "holes": [wall], "cycle": {"cycle": "drill", "dwell_s": 0.0}});
    let made = json!({"setup": setup, "tool": "d4", "spindle_rpm": 3000.0, "cutting_feed": 200.0, "plunge_feed": 100.0, "kind": kind});
    let op = run(&mut s, "cam.operation.create", made)["operation"].as_str().unwrap().to_string();
    let r = run(&mut s, "cam.simulate", json!({"setup": setup}));
    let hit = |i: &Value| i["operation"] == json!(op) && i["kind"] == json!("fixture") && i["depth"].as_f64().is_some_and(|d| d > 4.9);
    assert!(r["issues"].as_array().unwrap().iter().any(hit) && r["unchecked"] == json!([]), "{r}");
}

#[test]
fn the_setup_sheet_has_where_to_probe_and_not_what_only_the_programmer_looks_up() {
    let lines = [
        "G54 X must be probed between 1.0 and 2.0",
        "Pocket 1 was made against the part, so its cuts are not checked against it again",
        "Checked on the machine with G54 at X 1.0, Y 2.0, Z 3.0 (typed in the setup): the check holds only if the offset is set there",
        "the Mill's coolant nozzles, and anything else hung beside its spindle, are not checked",
        "G54 X must be probed between 1.0 and 2.0",
        "the size of the Mill's spindle and head is a guess, not measured",
    ]
    .map(String::from);
    assert_eq!(for_the_paper(&lines), [lines[0].clone(), lines[2].clone(), lines[3].clone()]);
}

#[test]
fn a_toolpath_made_without_an_unchecked_fixture_is_said_in_red() {
    use solidcraft_doc::manufacture::model::{Finding, FindingKind};
    let (s, setup, op) = session_with_setup("OP20");
    let su = s.doc.manufacture.setup(&setup).unwrap().clone();
    let mut t = hand_path(&op);
    let missing = Finding { at: [0.0; 3], kind: FindingKind::FixtureUnchecked { fixture: "clamp-1".into(), reason: "its model is missing".into() } };
    // Two findings for the same fixture read as one line.
    t.findings = vec![missing.clone(), missing];
    let found = finding_holds(&su, &[(op.clone(), Arc::new(t))], DisplayUnits::Millimetres);
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(found[0].contains("clamp-1") && found[0].contains("its model is missing"), "{found:?}");
    // Several toolpaths made without it are one line that names them.
    let mut two = su.clone();
    let mut second = two.operations[0].clone();
    (second.id, second.name) = ("second".into(), "Second".into());
    two.operations.push(second);
    let both = [op.as_str(), "second"].map(|id| {
        let findings = vec![Finding { at: [0.0; 3], kind: FindingKind::FixtureUnchecked { fixture: "clamp-1".into(), reason: "its model is missing".into() } }];
        (id.to_string(), Arc::new(Toolpath { findings, ..hand_path(id) }))
    });
    let found = finding_holds(&two, &both, DisplayUnits::Millimetres);
    assert!(found.len() == 1 && found[0].contains(&format!("{}, Second were made without fixture clamp-1", two.operations[0].name)), "{found:?}");
    // One kept off all the same, whose place only is in doubt, is not one the toolpath was made without.
    let mut doubted = hand_path(&op);
    let reason = format!("{}Jaw 1, so where it is drawn is wrong", model::STOCK_STANDS_IN);
    doubted.findings = vec![Finding { at: [0.0; 3], kind: FindingKind::FixtureUnchecked { fixture: "vise".into(), reason } }];
    let found = finding_holds(&su, &[(op.clone(), Arc::new(doubted))], DisplayUnits::Millimetres);
    assert!(found.len() == 1 && found[0].contains("keeps off vise where it is drawn") && !found[0].contains("made without"), "{found:?}");
    // A height given as a reference that could not be worked out is said too.
    let mut lost = hand_path(&op);
    lost.findings = vec![Finding {
        at: [0.0; 3],
        kind: FindingKind::HeightUnresolved { height: "top".into(), why: "the picked face is no longer on the part".into() },
    }];
    let found = finding_holds(&su, &[(op.clone(), Arc::new(lost))], DisplayUnits::Millimetres);
    assert!(found.len() == 1 && found[0].contains("top") && found[0].contains("no longer on the part"), "{found:?}");
    // Other findings are not red lines.
    let mut fine = hand_path(&op);
    fine.findings = vec![Finding { at: [0.0; 3], kind: FindingKind::TooNarrow { needs: 3.0 } }];
    assert!(finding_holds(&su, &[(op.clone(), Arc::new(fine))], DisplayUnits::Millimetres).is_empty());
    // Zero picks that moved are the setup's: one line however many toolpaths carry it, in the
    // design's units, and the same line Post's own fresh check gives.
    let moved = Finding { at: [0.0; 3], kind: FindingKind::ZeroPicksMoved { by: 2.54, why: String::new() } };
    let mut a = hand_path(&op);
    a.findings = vec![moved.clone()];
    let b = a.clone();
    let found = finding_holds(&su, &[(op.clone(), Arc::new(a)), ("other".into(), Arc::new(b))], DisplayUnits::Inches);
    assert_eq!(found, vec![zero_line(&moved.kind, DisplayUnits::Inches).unwrap()]);
    assert!(found[0].contains("0.1000\"") && found[0].contains("set the zero again"), "{found:?}");
    let unread = FindingKind::ZeroPicksMoved { by: 0.0, why: "fixture vise-1 is no longer in the setup".into() };
    assert!(zero_line(&unread, DisplayUnits::Millimetres).unwrap().contains("vise-1 is no longer in the setup"));
    assert_eq!(zero_line(&FindingKind::Unreached, DisplayUnits::Millimetres), None);
    // An imported toolpath that was not checked holds, named by its operation.
    let mut locked = hand_path(&op);
    locked.findings = vec![Finding { at: [0.0; 3], kind: FindingKind::LockedHolderUnproved { reason: "no holder given".into() } }];
    let found = finding_holds(&su, &[(op.clone(), Arc::new(locked))], DisplayUnits::Millimetres);
    assert!(found.len() == 1 && found[0].contains("no holder given") && found[0].contains("imported"), "{found:?}");
    // A probe cycle left out is said in the setup sheet's words, never as a finding this
    // version does not know (Paul's look-alike, 2026-12-19).
    use solidcraft_doc::manufacture::model::{ProbeKind, ProbeLeftOut};
    let mut probe = hand_path(&op);
    probe.findings = vec![Finding {
        at: [0.0; 3],
        kind: FindingKind::ProbeCycleLeftOut { cycle: ProbeKind::WebX, feature: "part::slot".into(), why: ProbeLeftOut::TooNarrow },
    }];
    let found = finding_holds(&su, &[(op.clone(), Arc::new(probe))], DisplayUnits::Millimetres);
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(found[0].contains("probe cycle not posted") && found[0].contains("part::slot") && found[0].contains("too narrow for the stylus"), "{found:?}");
    assert!(!found[0].contains("does not know"), "{found:?}");
    // Only a kind read from a newer file is "not known".
    let mut newer = hand_path(&op);
    newer.findings = vec![Finding { at: [0.0; 3], kind: FindingKind::Other }];
    assert!(finding_holds(&su, &[(op, Arc::new(newer))], DisplayUnits::Millimetres)[0].contains("does not know"));
}

#[test]
fn zero_picks_that_moved_are_said_once_in_red_and_setting_the_zero_again_clears_it() {
    use crate::cmd::manufacture_toolpath::tests::{add_op, passes, plate};
    let (mut s, setup) = plate();
    // Zero picked on the stock's top corner, then the stock grows: the zero stays where it was
    // stored, and the corner it was picked on is now elsewhere.
    let corner = json!([{"on": "stock", "geometry": {"kind": "point", "name": "-x-y+z"}}]);
    run(&mut s, "cam.setup.update", json!({"setup": setup, "wcs": {"origin_at": {"at": "picks", "picks": corner}}}));
    add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "face", "passes": passes(0.0, -0.5)}));
    with_machine(&mut s, &setup);
    run(&mut s, "cam.setup.update", json!({"setup": setup, "stock_around": {"side": 5.0, "top": 1.0, "bottom": 0.0}}));
    // Only the zero is looked at: the part check is left out (it is slow on the plate in a debug
    // build until the kernel answers many points at once). The stock box stays as stored.
    let m = std::sync::Arc::make_mut(&mut s.doc_mut().manufacture);
    if let Some(su) = m.setups.iter_mut().find(|x| x.id == setup) {
        su.part_bodies.clear();
    }
    let zero_lines = |v: &Value| v["alerts"].as_array().unwrap().iter().filter(|u| u.as_str().unwrap().contains("the zero is not confirmed")).count();
    let dir = scratch("zero-moved");
    let path = dir.join("OP10.nc");
    // Said once: the toolpath's finding and Post's own fresh check give the same line. Written.
    let posted = run(&mut s, "cam.post", json!({"setup": setup, "path": path.to_string_lossy()}));
    assert_eq!(posted["held"], json!(false), "{posted}");
    assert_eq!(zero_lines(&posted), 1, "{posted}");
    assert!(path.is_file(), "the program is written");
    // Zero set again from the same picks: nothing about the zero is said any more.
    run(&mut s, "cam.setup.update", json!({"setup": setup, "wcs": {"origin_at": {"at": "picks", "picks": corner}}}));
    let again = run(&mut s, "cam.post", json!({"setup": setup, "path": path.to_string_lossy()}));
    assert_eq!(zero_lines(&again), 0, "{again}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_height_that_could_not_be_worked_out_is_said_and_posted_end_to_end() {
    use crate::cmd::manufacture_toolpath::tests::{add_op, passes, plate};
    let (mut s, setup) = plate();
    // A face from the top of a face that is not in the design: the toolpath is made from its typed
    // heights and carries a HeightUnresolved finding.
    let from = |kind: &str, offset: f64| json!({"from": {"kind": kind}, "offset": offset});
    let refs = json!({"top": {"from": {"kind": "face", "face": "Gone::Top"}, "offset": 0.0}, "bottom": from("top", -1.0), "clearance": from("top", 10.0), "retract": from("top", 3.0)});
    let mut p = passes(21.0, 20.0);
    p["height_refs"] = refs;
    add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "face", "passes": p}));
    // Only the held finding is looked at: the part check is left out (it is slow on the plate).
    let m = std::sync::Arc::make_mut(&mut s.doc_mut().manufacture);
    if let Some(su) = m.setups.iter_mut().find(|x| x.id == setup) {
        su.part_bodies.clear();
    }
    with_machine(&mut s, &setup);
    let gcode = scratch("height-unresolved");
    run(&mut s, "cam.job.set", json!({"work_order": "26-1177", "part": "ACME-1234", "sheet_folder": gcode.to_string_lossy()}));
    let posted = run(&mut s, "cam.post", json!({"setup": setup}));
    assert_eq!(posted["held"], json!(false), "{posted}");
    let says = |v: &Value| v["alerts"].as_array().unwrap().iter().any(|u| u.as_str().unwrap().contains("height could not be worked out"));
    assert!(says(&posted), "{posted}");
    assert!(posted["program"].as_str().is_some_and(|p| std::path::Path::new(p).is_file()), "written: {posted}");
    let sim = run(&mut s, "cam.simulate", json!({"setup": setup}));
    assert!(says(&sim), "{sim}");
    let _ = std::fs::remove_dir_all(&gcode);
}

#[test]
fn an_issue_at_a_move_carries_the_move_for_the_playback() {
    let e = cam_sim::SimEvent { move_index: 6, kind: cam_sim::EventKind::Gouge, depth: 0.2, at: [1.0, 2.0, 3.0], within_erosion: false, in_cut_skin: false, in_earlier_cut_skin: false, went_in: false, aside: None };
    let issue = issue_of("op1", "Face", &e, DisplayUnits::Millimetres);
    assert_eq!((issue.move_index, issue.kind.as_str()), (Some(6), "gouge"));
    assert!(issue.message.contains("move 7"), "{}", issue.message);
    let v = serde_json::to_value(&issue).unwrap();
    assert_eq!(v["move_index"], 6);
}

#[test]
fn the_sheet_names_only_the_pictures_written_beside_it() {
    let (mut s, setup, _) = session_with_setup("OP20");
    with_machine(&mut s, &setup);
    let dir = scratch("pictures");
    let path = dir.join("a.nc");
    let r = run(&mut s, "cam.post", json!({"setup": setup, "path": path.to_string_lossy()}));
    let sheet: Value = serde_json::from_str(&std::fs::read_to_string(dir.join("Setup sheet").join("a.sheet.json")).unwrap()).unwrap();
    let su = &sheet["setups"][0];
    let mut named: Vec<&str> = [&su["picture"], &su["plan_picture"]].into_iter().filter_map(Value::as_str).collect();
    named.extend(su["tools"].as_array().into_iter().flatten().filter_map(|t| t["picture"].as_str()));
    for name in &named {
        let bytes = std::fs::read(dir.join("Setup sheet").join(name)).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert!(bytes.starts_with(b"\x89PNG"), "{name} is a PNG");
    }
    // Whatever renderer this test process has: drawn pictures are named with the sheet's stem, and
    // none drawn is said.
    if named.is_empty() {
        assert!(r["warnings"].as_array().unwrap().iter().any(|w| w.as_str().unwrap().starts_with("No ")), "{r}");
    } else {
        assert!(named.iter().all(|n| n.starts_with("a ")), "{named:?}");
    }
    assert!(path.is_file());
    let _ = std::fs::remove_dir_all(&dir);
}

/// Speed, not a check (run by hand, in a release build): how long a post takes without the
/// pictures, and how long the pictures then add, on a small and a big plate built here. Prints
/// one line per plate. The pictures are timed with the CPU rasterizer, the slowest renderer
/// (the app draws them on the graphics card); the post alone is timed with no renderer
/// installed, so it draws none. Meshing the part is in the pictures' time (a fresh session has
/// no display mesh yet; in the app the view has usually made it already).
///
/// `cargo test --release -p solidcraft-engine --lib time_a_post_with_and_without_pictures -- --ignored --nocapture`
#[test]
#[ignore = "timing, run by hand in a release build"]
fn time_a_post_with_and_without_pictures() {
    for (plate, size) in [("4 x 3 x 1 in", [101.6, 76.2, 25.4]), ("24 x 12 x 2 in", [609.6, 304.8, 50.8])] {
        let mut s = Session::default();
        run(&mut s, "solid.box", json!({"length": size[0], "width": size[1], "height": size[2], "body_name": "Part"}));
        run(&mut s, "cam.tools.add", json!({"tools": [end_mill()]}));
        let setup = run(&mut s, "cam.setup.create", json!({"name": "OP10"}))["setup"].as_str().unwrap().to_string();
        run(
            &mut s,
            "cam.operation.create",
            json!({"setup": setup, "tool": "em10", "kind": face(), "spindle_rpm": 9000.0, "cutting_feed": 600.0, "plunge_feed": 300.0}),
        );
        with_machine(&mut s, &setup);
        {
            let m = std::sync::Arc::make_mut(&mut s.doc_mut().manufacture);
            let su = m.setups.iter_mut().find(|x| x.id == setup).unwrap();
            su.wcs.origin = [-10.0, -10.0, size[2] + 2.0];
            su.wcs.x_axis = [1.0, 0.0, 0.0];
            su.wcs.z_axis = [0.0, 0.0, 1.0];
            su.stock = Stock::Box { min: [0.0, 0.0, -size[2] - 4.0], max: [size[0] + 20.0, size[1] + 20.0, 0.0], tenon: None };
        }
        // The post alone: the part check off (its own time is not the pictures'), no renderer.
        let part = {
            let m = std::sync::Arc::make_mut(&mut s.doc_mut().manufacture);
            let su = m.setups.iter_mut().find(|x| x.id == setup).unwrap();
            std::mem::take(&mut su.part_bodies)
        };
        assert!(crate::capture::installed().is_none(), "run this test alone: another test installed a renderer");
        let dir = scratch("timing");
        let path = dir.join("t.nc");
        run(&mut s, "cam.post", json!({"setup": setup, "path": path.to_string_lossy()}));
        let started = std::time::Instant::now();
        run(&mut s, "cam.post", json!({"setup": setup, "path": path.to_string_lossy()}));
        let post = started.elapsed();
        // The pictures, part drawn. Nothing has meshed the part yet (the post above had no part
        // to check and drew nothing), so the first call meshes it, as a first post would.
        let su = {
            let m = std::sync::Arc::make_mut(&mut s.doc_mut().manufacture);
            let su = m.setups.iter_mut().find(|x| x.id == setup).unwrap();
            su.part_bodies = part;
            su.clone()
        };
        let started = std::time::Instant::now();
        let first = crate::cmd::manufacture_pictures::make_with(&s, &su, "t", &|| false, None);
        let pictures_first = started.elapsed();
        let started = std::time::Instant::now();
        let again = crate::cmd::manufacture_pictures::make_with(&s, &su, "t", &|| false, None);
        let pictures_again = started.elapsed();
        assert!(first.setup.is_some() && again.setup.is_some(), "{:?}", first.warnings);
        let bytes: usize = again.files.iter().map(|(_, b)| b.len()).sum();
        println!(
            "{plate}: post without pictures {:.3} s; pictures (CPU) add {:.3} s on a first post, {:.3} s once the part is meshed; {} PNGs, {} KB",
            post.as_secs_f64(),
            pictures_first.as_secs_f64(),
            pictures_again.as_secs_f64(),
            again.files.len(),
            bytes / 1024
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[test]
fn simulate_problems_read_in_the_designs_units_and_a_rotary_in_degrees() {
    use cam_sim::{EventKind, SimEvent, ToolPart};
    let ev = |kind, depth| SimEvent { move_index: 4, kind, depth, at: [0.0; 3], within_erosion: false, in_cut_skin: false, in_earlier_cut_skin: false, went_in: false, aside: None };
    let gouge = issue_of("op", "EM .25 Contour", &ev(EventKind::Gouge, 0.254), DisplayUnits::Inches);
    assert_eq!(gouge.message, "EM .25 Contour, move 5: the tool cuts into the part, at least 0.0100 in deep");
    assert!(gouge.at_least);
    // How far it went in along a move down is known, and said as it is.
    let down = SimEvent { went_in: true, ..ev(EventKind::Gouge, 19.05) };
    let down = issue_of("op", "EM .25 Contour", &down, DisplayUnits::Inches);
    assert_eq!((down.message.as_str(), down.at_least), ("EM .25 Contour, move 5: the tool cuts into the part, 0.7500 in deep", false));
    let both = solidcraft_cam_sheet::SheetUnits { first: DisplayUnits::Inches, dual: true };
    let gouge = issue_of("op", "EM .25 Contour", &ev(EventKind::Gouge, 0.254), both);
    assert_eq!(gouge.message, "EM .25 Contour, move 5: the tool cuts into the part, at least 0.0100 in [0.254 mm] deep");
    let rapid = issue_of("op", "F", &ev(EventKind::RapidIntoStock { part: ToolPart::Flutes }, 3.0), DisplayUnits::Millimetres);
    assert!(rapid.message.ends_with(", 3.000 mm deep"), "{}", rapid.message);
    // Up past stock beside the neck: in by a step of .009, however tall the stock stands.
    let beside =
        |by, at_least| SimEvent { aside: Some(cam_sim::Aside { by, at_least }), ..ev(EventKind::RapidIntoStock { part: ToolPart::Flutes }, 7.62) };
    let rapid = issue_of("op", "F", &beside(0.2286, false), DisplayUnits::Inches);
    assert_eq!(rapid.message, "RAPID through stock: F, move 5, the flutes through the side of stock 0.3000 in tall, 0.0090 in deep");
    assert!(rapid.depth == Some(0.2286) && !rapid.at_least && rapid.rapid, "{rapid:?}");
    let sure = issue_of("op", "F", &beside(0.2286, true), DisplayUnits::Inches);
    assert!(sure.message.ends_with("0.3000 in tall, at least 0.0090 in deep") && sure.at_least, "{}", sure.message);
    let rub = SimEvent { kind: EventKind::StockCollision { part: ToolPart::Shank }, ..beside(0.2286, false) };
    let rub = issue_of("op", "F", &rub, DisplayUnits::Inches);
    assert_eq!(rub.message, "F, move 5: the shank rubs the side of stock 0.3000 in tall on a feed move, 0.0090 in deep");
    let b = issue_of("op", "F", &ev(EventKind::OutOfTravel { axis: 'B', value: 2.1 }, 0.0349), DisplayUnits::Inches);
    assert!(b.message.contains("(120.321°)") && b.message.ends_with(", 2.000° over"), "{}", b.message);
    let x = issue_of("op", "F", &ev(EventKind::OutOfTravel { axis: 'X', value: 508.0 }, 2.54), DisplayUnits::Inches);
    assert!(x.message.contains("(20.0000 in)") && x.message.ends_with(", 0.1000 in over"), "{}", x.message);
}

/// SurfCAM row 18: "the tool cuts into the part" five times over, and the model's .020 corner
/// radius under a sharp end mill was why.
#[test]
fn a_corner_radius_bigger_than_the_tools_is_said_in_those_words() {
    assert_eq!(
        corner_words((0.508, 0.0), DisplayUnits::Inches),
        "the part's corner radius here (0.0200 in) is bigger than the tool's (which is sharp), so the tool cuts into it"
    );
    assert!(corner_words((0.508, 0.254), DisplayUnits::Inches).contains("the tool's (0.0100 in), so"));
}

/// SurfCAM row 196, 2026-12-22: ten drill rapids into solid plate stood behind "15 places (the
/// first: ... may touch)", and a careful reader missed them.
#[test]
fn the_red_lines_name_each_operations_worst_hit_and_a_may_touch_comes_last() {
    use crate::schema::manufacture_output::SimulationIssue;
    use cam_sim::{EventKind, SimEvent, ToolPart};
    let hit = |op: &str, move_index, depth, may_touch| {
        let e = SimEvent { move_index, kind: EventKind::RapidIntoStock { part: ToolPart::Flutes }, depth, at: [0.0; 3], within_erosion: false, in_cut_skin: false, in_earlier_cut_skin: false, went_in: false, aside: None };
        SimulationIssue { may_touch, ..issue_of(op, op, &e, DisplayUnits::Inches) }
    };
    // The edge pass first in the program and its "may touch" the deeper figure; then the drill.
    let mut stock = vec![hit("Edge", 3, 25.4, true)];
    stock.extend((0..10).map(|k| hit("Drill", 1 + 4 * k, if k == 6 { 6.5024 } else { 3.0 }, false)));
    stock.push(hit("Drill", 60, 9.0, true));
    stock.push(hit("Bore", 2, 1.27, false));
    let sorted = super::worst_first(stock.clone());
    assert_eq!((sorted[0].operation.as_str(), sorted[0].move_index), ("Drill", Some(25)));
    assert!(sorted[..11].iter().all(|h| !h.may_touch) && sorted[11..].iter().all(|h| h.may_touch));
    // One whose depth is not known is never put behind a known one.
    let unknown = SimulationIssue { depth: None, ..hit("Tap", 9, 1.0, false) };
    assert_eq!(super::worst_first([stock.clone(), vec![unknown]].concat())[0].operation, "Tap");

    let gouge = SimEvent { move_index: 0, kind: EventKind::Gouge, depth: 0.01, at: [0.0; 3], within_erosion: false, in_cut_skin: false, in_earlier_cut_skin: false, went_in: false, aside: None };
    let part = vec![issue_of("Drill", "Drill", &gouge, DisplayUnits::Inches)];
    let lines = super::alerts_of(&part, &stock, &["not checked".into()], &["left out".into()], &["travel".into()]);
    assert_eq!(
        lines,
        [
            "RAPID through stock: Drill, move 26, the flutes, 0.2560 in deep (the deepest of 10 rapids like it in this toolpath); other moves of it may touch",
            "RAPID through stock: Bore, move 3, the flutes, 0.0500 in deep",
            "Drill, move 1: the tool cuts into the part, at least 0.0004 in deep",
            "left out",
            "travel",
            "not checked",
            "RAPID through stock: Edge, move 4, the flutes, 1.0000 in deep",
        ]
    );
}

/// Fusion part 5 op 50, 2026-12-23: "the shank rubs material on a feed move, 0.2223 in deep (the
/// worst of at least 104 hits)" hid two rapids through stock in the same operation.
#[test]
fn a_rapid_is_said_first_and_never_behind_a_deeper_rub_a_gouge_or_a_fixture() {
    use crate::schema::manufacture_output::SimulationIssue;
    use cam_sim::{EventKind, SimEvent, ToolPart};
    let hit = |op: &str, move_index, kind, depth| {
        let e = SimEvent { move_index, kind, depth, at: [0.0; 3], within_erosion: false, in_cut_skin: false, in_earlier_cut_skin: false, went_in: false, aside: None };
        issue_of(op, op, &e, DisplayUnits::Inches)
    };
    let rub = |op: &str, m| hit(op, m, EventKind::StockCollision { part: ToolPart::Holder }, 5.64642);
    let shank = |op: &str, m| hit(op, m, EventKind::StockCollision { part: ToolPart::Shank }, 5.64642);
    let rapid = |op: &str, m, d| hit(op, m, EventKind::RapidIntoStock { part: ToolPart::Flutes }, d);
    let mut stock: Vec<_> = (110..214).map(|m| rub("Thread1", m)).collect();
    stock.extend((100..102).map(|m| shank("Thread1", m)));
    stock.extend([rapid("Thread1", 80, 2.37998), rapid("Thread1", 90, 1.0)]);
    let part = [hit("Thread1", 7, EventKind::FixtureCollision { part: ToolPart::Holder }, 1.27), hit("Thread1", 8, EventKind::Gouge, 0.254)];
    let lines = super::alerts_of(&part, &stock, &[], &[], &[]);
    assert_eq!(
        lines,
        [
            "RAPID through stock: Thread1, move 81, the flutes, 0.0937 in deep (the deepest of at least 2 rapids like it in this toolpath)",
            "Thread1, move 111: the holder rubs material on a feed move, 0.2223 in deep (the worst of at least 104 rubs in this toolpath)",
            "Thread1, move 8: the holder hits a fixture, at least 0.0500 in deep",
            "Thread1, move 9: the tool cuts into the part, at least 0.0100 in deep",
        ]
    );
    // The shank rubbing at feed stands apart, in yellow.
    let yellow = super::rubs_of(&stock);
    assert_eq!(yellow, ["Thread1, move 101: the shank rubs material on a feed move, 0.2223 in deep (the worst of at least 2 rubs in this toolpath)"]);
    // Sixty operations that rub and the rapid in the last: still the first line, and all said.
    let mut stock: Vec<_> = (0..60).map(|k| rub(&format!("Op {k}"), 3)).collect();
    stock.push(rapid("Op 59", 1, 0.0254));
    let lines = super::alerts_of(&[], &stock, &[], &[], &[]);
    assert!(lines.len() == 61 && lines[0].starts_with("RAPID through stock: Op 59, move 2,"), "{lines:?}");
    assert!(super::worst_first(stock)[0].rapid, "and the first of the list");
    // One that only may touch has its own line beside firm hits of another kind.
    let may = SimulationIssue { may_touch: true, ..rapid("Slot", 4, 9.0) };
    let lines = super::alerts_of(&[], &[rub("Slot", 3), may], &["not checked".into()], &[], &[]);
    assert!(lines.len() == 3 && lines[0].contains("rubs") && lines[2].starts_with("RAPID through stock: Slot, move 5"), "{lines:?}");
    // A holder or fixture hit on a rapid says so.
    let e = SimEvent {
        move_index: 1,
        kind: EventKind::FixtureCollision { part: ToolPart::Holder },
        depth: 2.54,
        at: [0.0; 3],
        within_erosion: false,
        in_cut_skin: false,
        in_earlier_cut_skin: false,
        went_in: false,
        aside: None,
    };
    let on = super::issue_on("op", "Slot", &e, true, DisplayUnits::Inches);
    assert_eq!((on.message.as_str(), on.rapid), ("RAPID into a fixture: Slot, move 2, the holder, at least 0.1000 in deep", true));
    // Down to the vise's seat and no further.
    let on = super::issue_on("op", "Slot", &SimEvent { depth: 1e-5, ..e }, true, DisplayUnits::Inches);
    assert_eq!((on.message.as_str(), on.kind.as_str()), ("RAPID into a fixture: Slot, move 2, the holder, touching, maybe deeper", "fixture"));
}

#[test]
fn a_checks_red_lines_handed_to_post_keep_the_rapids_when_the_list_is_cut() {
    let mut found: Vec<String> = (0..250).map(|k| format!("Op {k}, move 1: the shank rubs")).collect();
    assert_eq!(super::found_kept(found[..200].to_vec(), "red lines"), found[..200], "nothing cut, nothing moved");
    found.push("RAPID through stock: Op 250, move 2".into());
    let kept = super::found_kept(found, "red lines");
    assert_eq!((kept.len(), kept[0].as_str()), (201, "RAPID through stock: Op 250, move 2"));
    assert!(kept[200].starts_with("51 more red lines"), "{}", kept[200]);
    // The yellow ones are held to the same.
    let rubs = super::found_kept(vec!["x".repeat(5000); 201], "lines of a shank that rubs");
    assert!(rubs.len() == 201 && rubs[0].len() == 1000 && rubs[200].starts_with("1 more lines of a shank that rubs"), "{}", rubs[200]);
}

#[test]
fn rapids_that_may_touch_fold_into_a_line_that_says_rapid() {
    use cam_sim::{EventKind, SimEvent, ToolPart};
    let e = |m| SimEvent {
        move_index: m,
        kind: EventKind::RapidIntoStock { part: ToolPart::Flutes },
        depth: 0.1,
        at: [0.0; 3],
        within_erosion: false,
        in_cut_skin: false,
        in_earlier_cut_skin: false,
        went_in: false,
        aside: None,
    };
    let lines = (3..6).map(|m| (issue_of("op", "Slot", &e(m), DisplayUnits::Inches), false)).collect();
    let one = crate::cmd::manufacture_stock_check::fold_may_touch("Slot", lines, false, 0.21, DisplayUnits::Inches).unwrap();
    assert!(one.rapid && one.message.starts_with("RAPID Slot: the tool may touch the stock on 3 rapid moves, from move 4"), "{}", one.message);
}

#[test]
fn twelve_hundred_may_touch_lines_fold_into_one_that_marks_every_move() {
    // Verify Vera, 2026-12-10: one run of Bill's listed a thousand "may touch" lines on one
    // operation, which hid the real ones. One line per operation, every move still marked.
    use cam_sim::{EventKind, SimEvent, ToolPart};
    let lines: Vec<_> = (0..1200)
        .map(|k| {
            let e = SimEvent { move_index: 10 + k, kind: EventKind::StockCollision { part: ToolPart::Shank }, depth: 0.01 + k as f64 * 1e-5, at: [0.0; 3], within_erosion: true, in_cut_skin: false, in_earlier_cut_skin: false, went_in: false, aside: None };
            (issue_of("op", "BM 3.175 S&S", &e, DisplayUnits::Inches), true)
        })
        .collect();
    let one = crate::cmd::manufacture_stock_check::fold_may_touch("BM 3.175 S&S", lines, false, 0.21, DisplayUnits::Inches).unwrap();
    assert_eq!(one.move_index, Some(10));
    assert_eq!(one.also_at.len(), 1199);
    assert_eq!(one.also_at.last(), Some(&1209));
    // In stock no cut has reached: never called the check's own material, and the length is
    // said as how far along the move, not how deep (Iggy, 2026-12-20).
    assert!(one.message.contains("may touch stock the check can't tell from uncut on 1200 moves, from move 11"), "{}", one.message);
    assert!(one.message.contains("along up to") && !one.message.contains("own extra material"), "{}", one.message);
    // Its figure is a length along the move, in the words: no depth for a panel to call deep.
    assert_eq!(one.depth, None);
    assert!(one.message.contains(&super::length_words(0.01 + 1199.0 * 1e-5, DisplayUnits::Inches)), "{}", one.message);
    assert_eq!(one.kind, "shank_rubs_stock");
    // A lone one stays as it was.
    let e = SimEvent { move_index: 3, kind: EventKind::StockCollision { part: ToolPart::Shank }, depth: 0.02, at: [0.0; 3], within_erosion: true, in_cut_skin: false, in_earlier_cut_skin: false, went_in: false, aside: None };
    let lone = issue_of("op", "F", &e, DisplayUnits::Inches);
    let folded = crate::cmd::manufacture_stock_check::fold_may_touch("F", vec![(lone.clone(), true)], false, 0.21, DisplayUnits::Inches);
    assert_eq!(folded, Some(crate::schema::manufacture_output::SimulationIssue { depth: None, may_touch: true, ..lone }));
    assert!(crate::cmd::manufacture_stock_check::fold_may_touch("F", Vec::new(), false, 0.21, DisplayUnits::Inches).is_none());
    // Every move is written to be marked.
    assert_eq!(serde_json::to_value(&one).unwrap()["also_at"].as_array().map(Vec::len), Some(1199));
    // Within the cells' margin only: said as the margin, with a real depth.
    let margin: Vec<_> = (0..3)
        .map(|k| {
            let e = SimEvent { move_index: k, kind: EventKind::StockCollision { part: ToolPart::Shank }, depth: 0.1, at: [0.0; 3], within_erosion: false, in_cut_skin: false, in_earlier_cut_skin: false, went_in: false, aside: None };
            (issue_of("op", "F", &e, DisplayUnits::Millimetres), false)
        })
        .collect();
    let m = crate::cmd::manufacture_stock_check::fold_may_touch("F", margin.clone(), false, 0.21, DisplayUnits::Millimetres).unwrap();
    let full = crate::cmd::manufacture_stock_check::fold_may_touch("F", margin, true, 0.21, DisplayUnits::Millimetres).unwrap();
    assert_eq!(full.message, m.message.replace(" on ", " on at least "), "with the check's list full there may be more");
    assert!(m.message.contains("may touch the stock on 3 moves, from move 1, within the stock check's") && m.message.contains("0.100 mm deep"), "{}", m.message);
    assert_eq!(m.depth, Some(0.1));
}

#[test]
fn a_shank_beside_the_wall_a_level_above_cut_is_a_note_after_generate() {
    // Verify Vera (2026-12-24, Bill's plate): 3D Adaptive in two levels round a plate in a stock
    // body, the shank beside the top of the wall on the second. Generate keeps the stock, and the
    // check that went on from it called the toolpath's own wall stock no cut had reached.
    let i = 25.4;
    let mut s = Session::default();
    let mut block = |name: &str, size: [f64; 3], corner: [f64; 3]| {
        let of = |k: usize| size[k] * i;
        run(
            &mut s,
            "solid.box",
            json!({"length": of(0), "width": of(1), "height": of(2), "corner": corner.map(|c| c * i), "operation": "new", "body_name": name}),
        );
    };
    block("Part", [3.0, 2.0, 1.0], [0.0, 0.0, -1.0]);
    block("Blank", [3.25, 2.25, 1.125], [-0.125, -0.125, -1.0]);
    let tool = json!({"id": "T1", "number": 1, "length_offset": 1, "diameter_offset": 1, "kind": "flat_end_mill", "description": "", "vendor": null,
        "product_id": null, "diameter": 0.375 * i, "corner_radius": 0.0, "tip_angle": null, "flute_length": i, "shoulder_length": i,
        "body_length": 1.5 * i, "overall_length": 3.0 * i, "shaft_diameter": 0.375 * i, "flutes": 3, "thread_pitch": null, "material": "carbide",
        "coolant": "flood", "holder": null, "presets": []});
    run(&mut s, "cam.tools.add", json!({"tools": [tool]}));
    let setup =
        run(&mut s, "cam.setup.create", json!({"op_number": 50, "part_bodies": ["Part"], "stock": {"kind": "body", "body": "Blank"}}))["setup"]
            .clone();
    let kind = json!({"kind": "three_axis", "strategy": "adaptive3d", "faces": [], "optimal_load": 0.09 * i, "tolerance": 0.1,
        "passes": {"top": 0.125 * i, "bottom": -0.98125 * i, "stepdown": 0.6 * i, "stepover": 0.09 * i, "radial_stock_to_leave": 0.01 * i,
            "axial_stock_to_leave": 0.0, "clearance_height": i, "retract_height": 0.5 * i, "ramp_angle": null, "lead_radius": 0.0}});
    let op = run(
        &mut s,
        "cam.operation.create",
        json!({"setup": setup, "tool": "T1", "kind": kind, "spindle_rpm": 8000.0, "cutting_feed": 1000.0, "plunge_feed": 300.0}),
    )["operation"]
        .clone();
    run(&mut s, "cam.operation.generate", json!({"operation": op}));
    let sim = run(&mut s, "cam.simulate", json!({"setup": setup}));
    assert_eq!(sim["issues"], json!([]), "{sim:#}");
    let notes = sim["warnings"].to_string();
    assert!(notes.contains("the tool runs along a wall or floor already cut"), "{notes}");
}

#[test]
fn a_posted_program_is_checked_on_its_machine_with_the_ranges_to_probe_each_offset_in() {
    use crate::cmd::manufacture_machine_check::check_programs;
    let (mut s, setup, op) = session_with_setup("OP20");
    // The shop's VF-2SS as the machine list holds it: 30 x 16 x 20 in of travel.
    let mut machine = cam_kinematics::vf_2ss();
    machine.id = "vf2ss".into();
    std::sync::Arc::make_mut(&mut s.doc_mut().manufacture).machines.push(machine);
    let mut setup = s.doc.manufacture.setup(&setup).unwrap().clone();
    setup.machine = Some("vf2ss".into());
    let programs = post_program(&s.doc.manufacture, &setup, &[20], &Default::default(), "OP20", &[hand_path(&op)], None).unwrap();
    let found = check_programs(&s.doc.manufacture, &setup, &programs, DisplayUnits::Inches, &|| false);
    assert!(found.alerts.is_empty(), "{found:?}");
    for axis in ['X', 'Y', 'Z'] {
        let want = format!("G54 {axis} must be probed between ");
        assert!(found.details.iter().any(|n| n.starts_with(&want) && n.ends_with(" in")), "{axis}: {found:?}");
    }
    assert!(found.details.iter().any(|n| n.contains("Tool lengths are taken from the tool list")), "{found:?}");
    // With the offset's place on the machine typed (#433) the program is checked there in full:
    // mid-travel fits with no range left to probe, and a place past X's travel is said in red.
    let machine = s.doc.manufacture.machines.iter().find(|m| m.id == "vf2ss").unwrap().clone();
    let mid = |a: char| {
        let axis = machine.head_axes.iter().chain(&machine.table_axes).find(|x| x.address == a).unwrap();
        (axis.limits.min.unwrap() + axis.limits.max.unwrap()) / 2.0
    };
    let at = [mid('X'), mid('Y'), mid('Z')];
    setup.offset_place = Some(solidcraft_doc::manufacture::model::OffsetPlace { at, from: solidcraft_doc::manufacture::model::OffsetFrom::Typed });
    let found = check_programs(&s.doc.manufacture, &setup, &programs, DisplayUnits::Inches, &|| false);
    assert!(found.alerts.is_empty(), "{found:?}");
    assert!(!found.notes.iter().chain(&found.details).any(|n| n.contains("must be probed")), "{found:?}");
    assert!(found.details.iter().any(|n| n.starts_with("Checked on the machine with G54 at X ") && n.contains(" in, Y ")), "{found:?}");
    setup.offset_place = Some(solidcraft_doc::manufacture::model::OffsetPlace {
        at: [at[0] + 2000.0, at[1], at[2]],
        from: solidcraft_doc::manufacture::model::OffsetFrom::Typed,
    });
    let found = check_programs(&s.doc.manufacture, &setup, &programs, DisplayUnits::Inches, &|| false);
    assert!(found.alerts.iter().any(|a| a.starts_with("X goes past its travel")), "{found:?}");
    // Worked out from a table nobody measured: checked there and the ranges given too, and said in
    // red, so it is never taken as clean (Verify Vera).
    setup.offset_place = Some(solidcraft_doc::manufacture::model::OffsetPlace {
        at,
        from: solidcraft_doc::manufacture::model::OffsetFrom::Fixture { use_id: "vise".into(), mount: at },
    });
    let found = check_programs(&s.doc.manufacture, &setup, &programs, DisplayUnits::Inches, &|| false);
    assert!(found.alerts.is_empty(), "{found:?}");
    assert!(found.unchecked.iter().any(|u| u.contains("the maker's numbers") && u.contains("probe G54 inside")), "{found:?}");
    assert_eq!(found.notes.iter().filter(|n| n.contains("must be probed between")).count(), 3, "{found:?}");
    assert!(found.details.iter().any(|n| n.starts_with("Checked on the machine with G54 at X ")), "{found:?}");
    // Measured on the machine, it is as good as a typed place.
    let vf2ss = |s: &mut Session, measured: bool| {
        let m = std::sync::Arc::make_mut(&mut s.doc_mut().manufacture);
        m.machines.iter_mut().find(|m| m.id == "vf2ss").unwrap().table.as_mut().unwrap().measured = measured;
    };
    vf2ss(&mut s, true);
    let found = check_programs(&s.doc.manufacture, &setup, &programs, DisplayUnits::Inches, &|| false);
    assert!(found.unchecked.is_empty() && !found.notes.iter().chain(&found.details).any(|n| n.contains("must be probed")), "{found:?}");
    vf2ss(&mut s, false);
    setup.offset_place = None;
    // A post that can't be read back is said not checked, never silent.
    let mut mazak = cam_kinematics::mazak_vc_ez_16x();
    mazak.id = "mz".into();
    std::sync::Arc::make_mut(&mut s.doc_mut().manufacture).machines.push(mazak);
    setup.machine = Some("mz".into());
    let found = check_programs(&s.doc.manufacture, &setup, &programs, DisplayUnits::Inches, &|| false);
    assert!(found.unchecked.iter().any(|u| u.contains("not checked on the Mazak VC-Ez 16X")), "{found:?}");
}

/// Vera's rule 4 for the shop defaults (plan "Lean forms and shop defaults"): no command that
/// makes or posts a toolpath reads `shop-defaults.json`, so changing every default leaves a saved
/// job's toolpaths and G-code byte for byte the same.
#[test]
fn changing_every_shop_default_leaves_a_saved_jobs_toolpaths_and_program_the_same() {
    let dir = scratch("shop-defaults");
    let folder = dir.to_string_lossy().into_owned();
    // A fresh session each time, so the second job is generated again, not taken from a cache.
    let job = |name: &str| {
        let (mut s, setup, _) = session_with_setup("OP20");
        with_machine(&mut s, &setup);
        let mut generated = run(&mut s, "cam.operation.generate", json!({"setup": setup}))["generated"].clone();
        // How long generating took is the clock's, not the job's: left out of the comparison.
        for g in generated.as_array_mut().into_iter().flatten() {
            if let Some(stats) = g.get_mut("stats").and_then(Value::as_object_mut) {
                stats.remove("generate_time_s");
            }
        }
        let moves: Vec<_> = generated
            .as_array()
            .into_iter()
            .flatten()
            .map(|g| {
                let mut t = run(&mut s, "cam.toolpath", json!({"operation": g["operation"], "moves": true}));
                // The toolpath's own stats carry the clock too.
                if let Some(stats) = t.get_mut("stats").and_then(Value::as_object_mut) {
                    stats.remove("generate_time_s");
                }
                t
            })
            .collect();
        let path = dir.join(name);
        run(&mut s, "cam.post", json!({"setup": setup, "path": path.to_string_lossy(), "program_number": 1}));
        (generated, moves, std::fs::read_to_string(&path).unwrap())
    };
    let before = job("before.nc");
    assert!(!before.1.is_empty(), "the job makes a toolpath");
    let changed = json!({
        "clearance_above": 30.0, "retract_above": 20.0, "lead_radius": 3.0, "ramp_angle": 10.0, "finish_stepover": 1.0,
        "chamfer_tip_offset": 1.0, "chamfer_cusp": 0.05, "drill_feed_above": 9.0, "drill_dwell": 2.0, "rigid_tap": false, "heavy_bite": 1, "bore_finish_turns": 3,
        "spring_pass": true, "steep_angle": 45.0, "probe_clearance": 9.0, "engrave_height": 6.0, "engrave_depth": 0.5,
        "engrave_clearance": 5.0, "engrave_feed": 900.0, "engrave_plunge": 500.0, "stock_round_to": 3.0,
        "tenon_height": 4.0, "parallels_height": 25.0, "first_op": 10, "free_feed": 3000.0, "lead_radius_of_diameter": 0.4, "rough_tolerance": 0.2,
        "finish_tolerance": 0.02, "thread_radial_passes": 2
    });
    let (mut s, _, _) = session_with_setup("OP20");
    run(&mut s, "cam.shop_defaults.save", json!({"folder": folder, "defaults": changed, "base": null}));
    assert_eq!(run(&mut s, "cam.shop_defaults", json!({"folder": folder}))["defaults"], changed);
    let after = job("after.nc");
    assert_eq!(before.0, after.0, "generated");
    assert_eq!(before.1, after.1, "toolpath moves");
    assert_eq!(before.2, after.2, "G-code");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn stretches_not_checked_on_the_machine_fold_into_one_line_for_each_operation() {
    // Finn's UMC-750 3+2 run (2026-12-19): about 100 red "Lines a-b not checked on the machine:
    // head positions under G254 ..." lines, one for each stretch. One line per operation and
    // reason now, naming the first stretch and how many more.
    use crate::cmd::manufacture_machine_check::not_checked_lines;
    use solidcraft_cam_sim::machine::NotChecked;
    use solidcraft_doc::manufacture::model::{NcAxes, NcMode, NcMotion, NcMotionKind, WorkOffset};
    let at = |line: usize, section: &str| NcMotion {
        line,
        section: Some(section.to_string()),
        kind: NcMotionKind::Rapid,
        target: NcAxes::default(),
        mode: NcMode::Work { offset: WorkOffset::Standard { number: 54 } },
        h: None,
        feed: 0.0,
        spindle: 0.0,
        spindle_on: false,
        tool: None,
        unknown: Vec::new(),
    };
    let motions: Vec<NcMotion> = (10..=40).map(|l| at(l, if l < 30 { "Drill 4" } else { "Chamfer 5" })).collect();
    let why = "head positions under G254 or G234 (they need where the work offset sits on the machine)";
    let gap = |from: usize, to: usize, why: &str| NotChecked { from, to, why: why.to_string() };
    let stretches = vec![gap(12, 14, why), gap(16, 16, why), gap(20, 25, why), gap(31, 33, why), gap(18, 18, "an arc")];
    let mut out = Vec::new();
    not_checked_lines("", &stretches, &motions, &mut out);
    assert_eq!(
        out,
        vec![
            format!("Drill 4: lines 12-14 and 2 more stretches to line 25 (10 lines in all) not checked on the machine: {why}"),
            format!("Lines 31-33 not checked on the machine: {why}"),
            "Line 18 not checked on the machine: an arc".to_string(),
        ]
    );
    // Nothing to say, nothing said; a line past every motion still lands somewhere.
    let mut out = Vec::new();
    not_checked_lines("O1: ", &[], &motions, &mut out);
    assert!(out.is_empty());
    not_checked_lines("O1: ", &[gap(900, 901, why), gap(950, 950, why)], &[], &mut out);
    assert_eq!(out.len(), 1, "{out:?}");
    assert!(out[0].starts_with("O1: Before the first toolpath: lines 900-901 and 1 more"), "{out:?}");
}

#[test]
fn a_list_of_stock_hits_cut_short_says_how_many_how_deep_the_worst_is_and_where() {
    use crate::cmd::manufacture_stock_check::unlisted_line;
    let line = |hits: &[(usize, Option<f64>)], rest| unlisted_line("F", hits, rest, 0.254, DisplayUnits::Inches);
    assert_eq!(line(&[(4, Some(0.508))], 0), None);
    assert_eq!(
        line(&[(4, None), (9, Some(0.508)), (20, Some(2.54)), (31, Some(1.27))], 300).unwrap(),
        "F: 304 places where the tool may meet the stock, 300 of them not listed; the deepest is 0.1000 in deep, at move 21"
    );
    assert_eq!(
        line(&[(4, None), (9, None)], 1).unwrap(),
        "F: 3 places where the tool may meet the stock, 1 of them not listed; none is further in than the stock check can measure (about 0.0100 in), the first is at move 5"
    );
    // Never nothing said of what is left out.
    assert!(line(&[], 7).unwrap().contains("7 places where the tool may meet the stock are not listed"));
}

#[test]
fn moves_reaching_only_the_stock_checks_thin_layer_are_one_plain_note() {
    // Iggy (2026-12-19): 123456's Steep and Shallow still warned "may touch" on 1000 moves at
    // about 0.333 mm, all in the thin layer the stock check keeps along cuts already made. That
    // layer is the check's own extra material: one plain note per operation, not a warning.
    use crate::cmd::manufacture_stock_check::thin_layer_note;
    let moves: Vec<(usize, bool)> = (14..1014).map(|m| (m, false)).collect();
    let note = thin_layer_note("BM 3.175 S&S", &moves, false, 0.333, DisplayUnits::Millimetres).unwrap();
    assert!(note.starts_with("BM 3.175 S&S: on 1000 moves, from move 15, the tool runs along a wall or floor already cut"), "{note}");
    // How close it can tell, and never a wall's height as a depth (Bill, 2026-12-24: "at most
    // 1.0000 in deep, not counted" read as a real hit passed over).
    assert!(note.contains("(about 0.333 mm)") && note.ends_with("a rub there could be no deeper than that"), "{note}");
    let one = thin_layer_note("F", &[(2, false)], false, 0.333, DisplayUnits::Millimetres).unwrap();
    assert!(one.contains("on 1 move, from move 3, the tool"), "{one}");
    assert!(thin_layer_note("F", &[], false, 0.333, DisplayUnits::Millimetres).is_none());
    // A rapid is named (Verify Vera, 2026-12-24), and with the check's list full it leaves these out
    // first: 55 rapids read as part of "3 moves".
    let mixed = [(2, false), (5, true), (8, true)];
    let said = |more| thin_layer_note("F", &mixed, more, 0.333, DisplayUnits::Millimetres).unwrap();
    assert!(said(false).contains("on 3 moves, from move 3 (2 of them rapid, from move 6), the tool"), "{}", said(false));
    assert!(said(true).contains("on at least 3 moves, from move 3 (at least 2 of them rapid, from move 6), the tool"), "{}", said(true));
}

/// Plan "Manual NC finish": Simulate passes over a Manual NC entry and says so in plain words;
/// a comment changes nothing and says nothing.
#[test]
fn simulate_says_plainly_what_a_manual_nc_entry_does_instead_of_simulating_it() {
    use solidcraft_doc::manufacture::model::ManualAction;
    let entry = |action: ManualAction| Toolpath {
        operation: "m".into(),
        tool: String::new(),
        spindle_rpm: 0.0,
        coolant: Coolant::Off,
        work_plane: None,
        moves: vec![Move {
            role: solidcraft_doc::manufacture::model::MoveRole::Auto,
            kind: MoveKind::Manual { action },
            to: [0.0; 3],
            axis: [0.0, 0.0, 1.0],
            feed: 0.0,
        }],
        findings: Vec::new(),
        control_profile: Default::default(),
    };
    assert_eq!(manual_note(&entry(ManualAction::Comment { text: "x".into() })), None);
    assert!(manual_note(&entry(ManualAction::OptionalStop)).is_some_and(|n| n.contains("stops")));
    assert!(manual_note(&entry(ManualAction::Dwell { seconds: 1.0 })).is_some_and(|n| n.contains("waits")));
    assert!(manual_note(&entry(ManualAction::PassThrough { lines: vec!["M50".into()] })).is_some_and(|n| n.contains("typed lines")));
    assert!(manual_note(&entry(ManualAction::BreakCheck { tool: Some("em".into()), tolerance: 0.254 })).is_some_and(|n| n.contains("tool setter")));
}

/// Post asked to leave the part and stock checks out (the Manufacture panel's Post, George
/// 2026-12-22: "why cant i post without checking the stock"): it writes at once, puts what a check
/// already found first in red and on the sheet, each line once, and with nothing found by any
/// check says in red that nothing was checked.
#[test]
fn a_post_that_leaves_the_checks_out_writes_at_once_and_carries_what_was_found() {
    let (mut s, setup, _) = session_with_part("OP20");
    with_machine(&mut s, &setup);
    let dir = scratch("skip-checks");
    let path = dir.join("a.nc");
    let found = "a tool meets the part or a fixture in 1 place (the first: Face, move 3: the tool cuts into the part)";
    let r = run(
        &mut s,
        "cam.post",
        json!({"setup": setup, "path": path.to_string_lossy(), "skip_checks": true, "found": [found, found]}),
    );
    assert_eq!(r["held"], json!(false), "{r}");
    assert!(path.is_file(), "written");
    let alerts: Vec<&str> = r["alerts"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
    assert_eq!(alerts.iter().filter(|a| **a == found).count(), 1, "said once: {alerts:?}");
    assert!(r["part_hits"].as_array().unwrap().is_empty() && r["stock_hits"].as_array().unwrap().is_empty(), "{r}");
    let sheet = std::fs::read_to_string(dir.join("Setup sheet").join("a.sheet.json")).unwrap();
    assert!(sheet.contains(&format!("WARNING: {found}")), "{sheet}");
    // Nothing found by any check: said in red, and written all the same.
    let r = run(&mut s, "cam.post", json!({"setup": setup, "path": path.to_string_lossy(), "skip_checks": true}));
    let alerts: Vec<&str> = r["alerts"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
    assert!(alerts.contains(&super::NOT_CHECKED_AT_POST), "{alerts:?}");
    let down = |r: &Value| r["alerts"].as_array().unwrap().iter().filter(|a| a.as_str().is_some_and(|a| a.contains("isn't center cutting"))).count();
    assert_eq!(down(&r), 0, "{r}");
    // A check that found nothing: no red line of its own.
    let r = run(&mut s, "cam.post", json!({"setup": setup, "path": path.to_string_lossy(), "skip_checks": true, "found": []}));
    assert!(!r["alerts"].as_array().unwrap().iter().any(|a| a.as_str() == Some(super::NOT_CHECKED_AT_POST)), "{r}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Integrator Iggy, 2026-12-23: a job saved with T5 renumbered to T9 and still on H5 and D5 posts as
/// it stands, in red in the answer, on the setup sheet and at the top of the program.
#[test]
fn a_tool_on_another_tools_offsets_is_red_in_post_on_the_sheet_and_in_the_program() {
    let (mut s, setup, _) = session_with_setup("OP20");
    with_machine(&mut s, &setup);
    let dir = scratch("offsets");
    let path = dir.join("a.nc");
    let mut post = |h: u32| {
        let t = &mut std::sync::Arc::make_mut(&mut s.doc_mut().manufacture).tools[0];
        (t.number, t.length_offset, t.diameter_offset) = (9, h, h);
        let r = run(&mut s, "cam.post", json!({"setup": setup, "path": path.to_string_lossy()}));
        let red = |lines: Vec<String>| lines.iter().filter(|a| a.contains("H5 and D5 are not T9's own offsets")).count();
        let alerts = r["alerts"].as_array().unwrap().iter().filter_map(Value::as_str).map(str::to_string).collect();
        let sheet = solidcraft_cam_sheet::from_json(&std::fs::read_to_string(dir.join("Setup sheet").join("a.sheet.json")).unwrap()).unwrap();
        (red(alerts), red(sheet.warnings), std::fs::read_to_string(&path).unwrap())
    };
    let (alerts, sheet, text) = post(5);
    assert_eq!((alerts, sheet), (1, 1));
    assert!(text.contains("T9 M06") && text.contains("G43 H5 ") && text.contains("(WARNING: T9 "), "{text}");
    let (alerts, sheet, text) = post(9);
    assert_eq!((alerts, sheet), (0, 0));
    assert!(text.contains("G43 H9 ") && !text.contains("OWN OFFSET"), "{text}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A second side (George's trial, 2026-12-25): its sheet had no stock size and said the typed lines before
/// it used a tool "" that is not in the program. The size is what the first side left, once that is
/// simulated; before, it is the bar's, and the sheet says so.
#[test]
fn a_second_sides_sheet_gives_what_is_left_of_the_stock_and_typed_lines_are_no_missing_tool() {
    let (mut s, first, op) = session_with_setup("OP50");
    with_machine(&mut s, &first);
    // The bar stands on zero, 20 high: 1 off its top.
    let mut kind = face();
    for (at, z) in [("top", 20.0), ("bottom", 19.0), ("clearance_height", 35.0), ("retract_height", 25.0)] {
        kind["passes"][at] = json!(z);
    }
    run(&mut s, "cam.operation.update", json!({"operation": op, "kind": kind}));
    let bar = crate::cmd::manufacture::stock_box("t", &s, &s.doc.manufacture.setups[0].wcs, &s.doc.manufacture.setups[0].stock, 0).unwrap();
    let second = run(&mut s, "cam.setup.create", json!({"name": "OP60", "machine": "vf2ss", "stock": {"kind": "from_setup", "setup": first}}))["setup"].clone();
    let second = second.as_str().unwrap().to_string();
    let lines = json!({"kind": "three_axis", "strategy": "manual_nc", "action": "pass_through", "lines": ["T24 M06", "G65 P9832"]});
    run(&mut s, "cam.operation.create", json!({"setup": second, "kind": lines}));
    let size = |s: &Session| {
        let setup = s.doc.manufacture.setup(&second).unwrap().clone();
        let sheet = build_sheet(s, &setup, &[], None, DisplayUnits::Inches.into());
        let told = sheet.warnings.iter().any(|w| w.contains("from before the last setup cut it"));
        (sheet.setups[0].stock_size.expect("a stock size"), told)
    };
    let (whole, told) = size(&s);
    assert!(told && (0..3).all(|i| (whole[i] - (bar.1[i] - bar.0[i])).abs() < 1e-6), "{whole:?} of {bar:?}");
    run(&mut s, "cam.simulate", json!({"setup": first}));
    let simulated = run(&mut s, "cam.simulate", json!({"setup": second}));
    assert!(!simulated.to_string().contains("not in the program"), "{simulated}");
    // The first side's face took the top off, and nothing across.
    let (left, told) = size(&s);
    assert!(!told && left[2] < whole[2] - 0.1 && (left[0] - whole[0]).abs() < 1e-6 && (left[1] - whole[1]).abs() < 1e-6, "{left:?} of {whole:?}");
}

/// A first side that faces .020 in off and leaves .030 in on the walls for the second: the second
/// side's sheet gives neither the bar's size nor the finished one, and says how close it is (Vera,
/// 2026-12-25).
#[test]
fn a_second_sides_stock_size_shows_a_thin_face_and_what_is_left_on_the_walls() {
    use crate::cmd::manufacture_toolpath::tests::{add_op, front_bottom_edge, passes, plate};
    // The part is 60 x 40 x 20 mm; its bar 2 mm bigger on every side and 1 mm over the top.
    let (mut s, first) = plate();
    let (thin, on_wall) = (0.020 * 25.4, 0.030 * 25.4);
    let mut skim = passes(21.0, 21.0 - thin);
    skim["stepover"] = json!(7.0);
    add_op(&mut s, &first, json!({"kind": "three_axis", "strategy": "face", "passes": skim}));
    let mut rough = passes(21.0, 0.0);
    rough["radial_stock_to_leave"] = json!(on_wall);
    let front = front_bottom_edge(&s);
    add_op(&mut s, &first, json!({"kind": "three_axis", "strategy": "contour2d", "edges": [front], "passes": rough, "side": "outside"}));
    with_machine(&mut s, &first);
    let second = run(&mut s, "cam.setup.create", json!({"name": "OP60", "machine": "vf2ss", "stock": {"kind": "from_setup", "setup": first}}))["setup"].clone();
    let second = second.as_str().unwrap().to_string();
    run(&mut s, "cam.simulate", json!({"setup": first}));
    let setup = s.doc.manufacture.setup(&second).unwrap().clone();
    let left = crate::cmd::manufacture_toolpath::stock_left(&s, &setup).unwrap();
    let within = left.within.unwrap();
    assert!(left.cut && within > 0.0 && within < 1.0, "{left:?}");
    let sheet = build_sheet(&s, &setup, &[], None, DisplayUnits::Inches.into());
    let size = sheet.setups[0].stock_size.unwrap();
    // The walls: .030 over the part all round, not the part's 60 x 40, nor the bar's 64 x 44.
    for (i, part) in [60.0, 40.0].into_iter().enumerate() {
        let real = part + 2.0 * on_wall;
        assert!(size[i] >= real - 1e-6 && size[i] <= real + within && size[i] < part + 3.5, "{size:?}, {within}");
    }
    // The face, exact along the tool: .020 under the bar's 21, not the part's 20.
    assert!((size[2] - (21.0 - thin)).abs() < 1e-3, "{size:?}");
    let line = format!("the stock size is from the simulation and can be up to {} too big: measure it", length_words(within, DisplayUnits::Inches));
    assert!(sheet.warnings.iter().any(|w| w.contains(&line)), "{:?}", sheet.warnings);
}

/// The first casting programmed, 2026-12-26: an M6 tap posted as `G98 G81` with nothing said, so it would
/// come straight out of the thread. Any cycle but tapping, another tool tapping, a feed that is not
/// the pitch, and a tool that can't go down a hole that way are red in Simulate and in Post, checks
/// left out or not; the program is written.
#[test]
fn a_tool_wrong_for_its_drilling_cycle_is_red_in_simulate_and_post() {
    use crate::cmd::manufacture_toolpath::tests::{hole_face, plate};
    let (mut s, setup) = plate();
    with_machine(&mut s, &setup);
    let tool = |id: &str, number: u32, kind: &str, pitch: Option<f64>| {
        let mut t = end_mill();
        for (key, v) in [("id", json!(id)), ("number", json!(number)), ("length_offset", json!(number)), ("diameter_offset", json!(number))] {
            t[key] = v;
        }
        (t["kind"], t["diameter"], t["shaft_diameter"], t["thread_pitch"]) = (json!(kind), json!(6.0), json!(6.0), json!(pitch));
        t
    };
    let mut tools = vec![tool("tap", 5, "tap", Some(1.0)), tool("bare", 6, "tap", None), tool("drill", 7, "drill", None)];
    tools.extend([tool("mill", 8, "thread_mill", Some(1.0)), tool("ream", 9, "reamer", None), tool("spot", 10, "spot_drill", None)]);
    tools[5]["tip_angle"] = json!(std::f64::consts::FRAC_PI_2);
    run(&mut s, "cam.tools.add", json!({"tools": tools}));
    let hole = hole_face(&s);
    let dir = scratch("tap-cycle");
    let path = dir.join("a.nc");
    // What is said about the tool in red, or as a plain note, the same from Simulate and Post, and
    // the program's cycle line.
    let mut said = |tool: &str, cycle: Value, feed: f64| -> (Vec<String>, Vec<String>, String) {
        let kind = json!({"kind": "three_axis", "strategy": "drill", "holes": [hole], "cycle": cycle});
        let p = json!({"setup": setup, "tool": tool, "name": "M6", "kind": kind, "spindle_rpm": 162.0, "cutting_feed": feed, "plunge_feed": feed});
        let op = run(&mut s, "cam.operation.create", p)["operation"].as_str().unwrap().to_string();
        let about = |r: &Value, list: &str| -> Vec<String> {
            let lines = r[list].as_array().unwrap().iter().filter_map(Value::as_str);
            let ours = |a: &&str| {
                let words =
                    ["is a tap", "tapping cycle", "no pitch, so the program", "taps at the pitch", "thread mill in", "reamer in", "spot drill and"];
                words.iter().any(|w| a.contains(w))
            };
            lines.filter(ours).map(str::to_string).collect()
        };
        let simulated = run(&mut s, "cam.simulate", json!({"setup": setup}));
        let marked = simulated["unchecked_operations"].to_string();
        let quick = run(&mut s, "cam.post", json!({"setup": setup, "path": path.to_string_lossy(), "skip_checks": true, "found": []}));
        let checked = run(&mut s, "cam.post", json!({"setup": setup, "path": path.to_string_lossy()}));
        assert!(quick["held"] == json!(false) && checked["held"] == json!(false), "{checked}");
        let (lines, notes) = (about(&simulated, "alerts"), about(&simulated, "warnings"));
        for posted in [&quick, &checked] {
            assert!(lines == about(posted, "alerts") && notes == about(posted, "warnings"), "{lines:?} {notes:?} {posted}");
        }
        assert!(lines.iter().all(|l| marked.contains(l.as_str())), "its row is marked: {marked}");
        assert!(!notes.iter().any(|l| marked.contains(l.as_str())), "a note leaves the green check: {marked}");
        let program = std::fs::read_to_string(&path).unwrap();
        let cycle = program.lines().find(|l| ["G81", "G83", "G73", "G85", "G84"].iter().any(|g| l.contains(g))).unwrap_or_default().to_string();
        run(&mut s, "cam.operation.delete", json!({"operation": op}));
        (lines, notes, cycle)
    };
    let tap = json!({"cycle": "tap", "rigid": true});
    // As the casting had it, at the tapping feed already.
    for (cycle, code, words) in [
        (json!({"cycle": "drill", "dwell_s": 0.0}), "G81", "plain drilling"),
        (json!({"cycle": "peck", "peck": 2.0}), "G83", "peck drilling"),
        (json!({"cycle": "chip_break", "peck": 2.0}), "G73", "chip breaking"),
        (json!({"cycle": "bore", "dwell_s": 0.0}), "G85", "boring"),
    ] {
        let (lines, _, line) = said("tap", cycle, 162.0);
        assert!(line.contains(code), "{line}");
        assert!(lines.len() == 1 && lines[0].contains("T5 is a tap") && lines[0].contains(words), "{code}: {lines:?}");
    }
    // Tapped at its pitch: nothing, also with the feed rounded; the program feeds pitch times rpm.
    for feed in [162.0, 161.0] {
        let (lines, notes, line) = said("tap", tap.clone(), feed);
        assert!(lines.is_empty() && notes.is_empty() && line.contains("G84"), "{feed}: {lines:?} {line}");
        assert!(line.contains("F162.") || line.contains("F6.3779") || line.contains("F6.378"), "{line}");
    }
    // Off the pitch: the program taps at the pitch all the same, so a note.
    let (lines, notes, _) = said("tap", tap.clone(), 200.0);
    assert!(lines.is_empty() && notes.len() == 1 && notes[0].contains("T5's pitch"), "{lines:?} {notes:?}");
    let (lines, ..) = said("bare", tap.clone(), 162.0);
    assert!(lines.len() == 1 && lines[0].contains("T6 has no pitch"), "{lines:?}");
    let (lines, _, line) = said("drill", tap, 162.0);
    assert!(lines.len() == 1 && lines[0].contains("T7") && line.contains("G84"), "{lines:?} {line}");
    let drill = json!({"cycle": "drill", "dwell_s": 0.0});
    for (tool, words) in [("mill", Some("T8 is a thread mill")), ("spot", Some("T10 is a spot drill")), ("ream", None), ("drill", None)] {
        let (lines, ..) = said(tool, drill.clone(), 162.0);
        assert!(lines.len() == usize::from(words.is_some()) && lines.iter().all(|l| words.is_some_and(|w| l.contains(w))), "{tool}: {lines:?}");
    }
    let (lines, ..) = said("ream", json!({"cycle": "peck", "peck": 2.0}), 162.0);
    assert!(lines.len() == 1 && lines[0].contains("T9 is a reamer"), "{lines:?}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A tap taken as deep as the tip of the drill before it runs onto the cone the drill's point left
/// (the same casting). Red with how far; not with the drill's point let through, nor in a hole
/// nothing here drilled. A tap before its drill is red too.
#[test]
fn a_tap_down_onto_the_drills_cone_is_red() {
    use crate::cmd::manufacture_toolpath::tests::{hole_face, plate};
    // Typed a hair past the bottom, so it goes as deep as typed: a tap at "Hole depth" stops short
    // of the cone by itself.
    const PAST: f64 = 0.04;
    let (mut s, setup) = plate();
    let mut tap = end_mill();
    (tap["id"], tap["number"], tap["kind"], tap["diameter"], tap["thread_pitch"]) = (json!("tap"), json!(5), json!("tap"), json!(6.0), json!(1.0));
    let mut drill = end_mill();
    (drill["id"], drill["number"], drill["kind"], drill["diameter"]) = (json!("drill"), json!(7), json!("drill"), json!(5.0));
    drill["tip_angle"] = json!(118f64.to_radians());
    run(&mut s, "cam.tools.add", json!({"tools": [tap, drill]}));
    let hole = hole_face(&s);
    let add = |s: &mut Session, tool: &str, cycle: Value, through: bool, past: f64| {
        let kind = json!({"kind": "three_axis", "strategy": "drill", "holes": [hole], "cycle": cycle, "tip_through": through, "break_through": past});
        let p = json!({"setup": setup, "tool": tool, "kind": kind, "spindle_rpm": 162.0, "cutting_feed": 162.0, "plunge_feed": 162.0});
        run(s, "cam.operation.create", p)["operation"].as_str().unwrap().to_string()
    };
    let red = |s: &mut Session| -> Vec<String> {
        let r = run(s, "cam.simulate", json!({"setup": setup}));
        r["alerts"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(Value::as_str)
            .filter(|a| a.contains("drills full size") || a.contains("goes in before"))
            .map(str::to_string)
            .collect()
    };
    let plain = json!({"cycle": "drill", "dwell_s": 0.0});
    let tapping = json!({"cycle": "tap", "rigid": true});
    let tapped = add(&mut s, "tap", tapping.clone(), false, PAST);
    assert!(red(&mut s).is_empty(), "nothing here drilled it");
    // Drilled after it is tapped.
    let drilled = add(&mut s, "drill", plain.clone(), true, 0.0);
    let lines = red(&mut s);
    assert!(lines.len() == 1 && lines[0].contains("T5 goes in before T7 drills the hole"), "{lines:?}");
    run(&mut s, "cam.operation.delete", json!({"operation": tapped}));
    run(&mut s, "cam.operation.delete", json!({"operation": drilled}));
    // 2.5 / tan 59 = 1.502 mm of point and the .04 typed, given or taken; none left with the point let through.
    for (angle, through, count) in [(Some(118f64.to_radians()), false, 1), (Some(118f64.to_radians()), true, 0), (None, false, 1)] {
        for t in &mut std::sync::Arc::make_mut(&mut s.doc_mut().manufacture).tools {
            if t.number == 7 {
                t.tip_angle = angle;
            }
        }
        let drilled = add(&mut s, "drill", plain.clone(), through, 0.0);
        let tapped = add(&mut s, "tap", tapping.clone(), false, PAST);
        let lines = red(&mut s);
        let past = |l: &String| l.contains("T5 goes") && l.contains("where T7 drills") && (l.contains("1.542 mm") || l.contains("0.0607"));
        assert!(lines.len() == count && lines.iter().all(past), "{lines:?}");
        assert!(lines.iter().all(|l| l.contains("taken as 118 degrees") == angle.is_none()), "{lines:?}");
        run(&mut s, "cam.operation.delete", json!({"operation": tapped}));
        run(&mut s, "cam.operation.delete", json!({"operation": drilled}));
    }
}

/// A through hole drilled .020 in past the part and tapped .100 past it: under it is only air, so
/// nothing is said. With .250 of bar left under the part the drill's cone is real, so red, only as
/// far as the bar goes. A stock that can't be measured: a note. The same tilted.
#[test]
fn a_tap_past_the_bottom_of_a_through_hole_meets_only_air() {
    use crate::cmd::manufacture_drill_tools::said;
    use solidcraft_doc::manufacture::model::{DrillCycle, Stock, ToolKind};
    let (mut s, setup, _) = session_with_setup("OP20");
    let m = std::sync::Arc::make_mut(&mut s.doc_mut().manufacture);
    // A part 12.7 (1/2 in) thick with its top at 0; the drill's full size .508 through it.
    let point = 2.5 / 59f64.to_radians().tan();
    let deep = [
        (40, ToolKind::Drill, 5.0, 12.7 + 0.508 + point),
        (41, ToolKind::Tap, 6.0, 12.7 + 2.54),
        (42, ToolKind::Drill, 5.0, 8.0),
        (43, ToolKind::FlatEndMill, 5.0, 12.7),
    ];
    let mut paths: Vec<(String, Arc<Toolpath>)> = Vec::new();
    for (number, kind, diameter, depth) in deep {
        let id = format!("T{number}");
        let mut tool = m.tools[0].clone();
        (tool.id, tool.number, tool.kind, tool.diameter) = (id.clone(), number, kind, diameter);
        tool.thread_pitch = (kind == ToolKind::Tap).then_some(1.0);
        tool.tip_angle = (kind == ToolKind::Drill).then_some(118f64.to_radians());
        m.tools.push(tool);
        let su = m.setups.iter_mut().find(|x| x.id == setup).unwrap();
        let mut op = su.operations[0].clone();
        (op.id, op.tool, op.name) = (id.clone(), id.clone(), id.clone());
        su.operations.push(op);
        let cycle = if kind == ToolKind::Tap { DrillCycle::Tap { rigid: true } } else { DrillCycle::Drill { dwell_s: 0.0 } };
        let cut = if kind == ToolKind::FlatEndMill { MoveKind::Linear } else { MoveKind::Cycle { cycle, depth, retract: 2.0 } };
        let to = [0.0, 0.0, if kind == ToolKind::FlatEndMill { -depth } else { 0.0 }];
        let moves = vec![mv(MoveKind::Rapid, [0.0, 0.0, 5.0], 0.0), mv(cut, to, 100.0)];
        paths.push((id.clone(), Arc::new(Toolpath { tool: id.clone(), spindle_rpm: 100.0, moves, ..hand_path(&id) })));
    }
    let units: SheetUnits = DisplayUnits::Millimetres.into();
    let mut told = |stock: Stock, paths: &[(String, Arc<Toolpath>)]| {
        let m = std::sync::Arc::make_mut(&mut s.doc_mut().manufacture);
        m.setups.iter_mut().find(|x| x.id == setup).unwrap().stock = stock;
        let found = said(m, m.setup(&setup).unwrap(), None, paths, units);
        (found.red.into_iter().map(|(_, l)| l).collect::<Vec<_>>(), found.notes)
    };
    // Drilled short, then opened right through by an end mill and tapped past it into the air.
    let [through, tapped, short, mill] = <[_; 4]>::try_from(paths).unwrap();
    let paths = [through, tapped.clone()];
    let block = |under: f64| Stock::Box { min: [-20.0, -20.0, -12.7 - under], max: [20.0, 20.0, 1.0], tenon: None };
    let (red, notes) = told(block(0.0), &paths);
    assert!(red.is_empty() && notes.is_empty(), "{red:?} {notes:?}");
    assert_eq!(told(block(0.0), &[short.clone(), tapped.clone()]).0.len(), 1);
    let (red, notes) = told(block(0.0), &[short, mill, tapped]);
    assert!(red.is_empty() && notes.is_empty(), "{red:?} {notes:?}");
    // 2.54 - .508 = 2.032 onto the cone, or down to the bar's own end when that comes first.
    for (under, past) in [(6.35, "2.032 mm"), (1.508, "1.000 mm")] {
        let (red, notes) = told(block(under), &paths);
        assert!(red.len() == 1 && red[0].contains(&format!("goes {past} past")) && notes.is_empty(), "{under}: {red:?} {notes:?}");
    }
    let (red, notes) = told(Stock::Body { body: "Gone".into(), also: Vec::new(), tenon: None }, &paths);
    assert!(red.is_empty() && notes.len() == 1 && notes[0].contains("drills full size"), "{red:?} {notes:?}");
    // Looking along +X of the setup, the bar's end is at X = 12.7: the same hole from the side.
    let tilted: Vec<_> = paths
        .iter()
        .map(|(id, t)| (id.clone(), Arc::new(Toolpath { work_plane: Some(([0.0; 3], [0.0, 1.0, 0.0], [-1.0, 0.0, 0.0])), ..(**t).clone() })))
        .collect();
    let side = |x: f64| Stock::Box { min: [-1.0, -20.0, -20.0], max: [x, 20.0, 20.0], tenon: None };
    assert!(told(side(12.7), &tilted).0.is_empty());
    assert_eq!(told(side(12.7 + 6.35), &tilted).0.len(), 1);
}

/// A spot drill a little past its point is a note, far past it red; and 60 holes tapped after a
/// long toolpath that reached each of them add next to nothing to a check.
#[test]
fn a_spot_drill_past_its_point_and_sixty_tapped_holes() {
    use crate::cmd::manufacture_drill_tools::said;
    use solidcraft_doc::manufacture::model::{DrillCycle, Stock, ToolKind};
    let (mut s, setup, _) = session_with_setup("OP20");
    let m = std::sync::Arc::make_mut(&mut s.doc_mut().manufacture);
    let made = |m: &mut Manufacture, number: u32, kind: ToolKind, moves: Vec<Move>| -> (String, Arc<Toolpath>) {
        let id = format!("T{number}");
        let mut tool = m.tools[0].clone();
        (tool.id, tool.number, tool.kind, tool.diameter, tool.tip_angle) = (id.clone(), number, kind, 6.0, None);
        (tool.thread_pitch, tool.tip_angle) = match kind {
            ToolKind::Tap => (Some(1.0), None),
            ToolKind::Drill => (None, Some(118f64.to_radians())),
            ToolKind::SpotDrill => (None, Some(std::f64::consts::FRAC_PI_2)),
            _ => (None, None),
        };
        m.tools.push(tool);
        let su = m.setups.iter_mut().find(|x| x.id == setup).unwrap();
        let mut op = su.operations[0].clone();
        (op.id, op.tool, op.name) = (id.clone(), id.clone(), id.clone());
        su.operations.push(op);
        (id.clone(), Arc::new(Toolpath { tool: id.clone(), spindle_rpm: 100.0, moves, ..hand_path(&id) }))
    };
    let holes = |cycle: DrillCycle, depth: f64| -> Vec<Move> {
        (0..60).map(|k| mv(MoveKind::Cycle { cycle, depth, retract: 2.0 }, [10.0 * f64::from(k), 0.0, 0.0], 100.0)).collect()
    };
    let plain = DrillCycle::Drill { dwell_s: 0.0 };
    // A 90 degree point, 6 across, is 3 long: half the diameter past it is 6.
    let spots: Vec<_> = [(20, 2.9), (21, 4.0), (22, 7.0)].map(|(n, depth)| made(m, n, ToolKind::SpotDrill, holes(plain, depth))).to_vec();
    let mill = (0..200_000).map(|k| mv(MoveKind::Linear, [f64::from(k % 600), f64::from(k % 7), -12.0], 100.0)).collect();
    let path = [
        made(m, 30, ToolKind::FlatEndMill, mill),
        made(m, 31, ToolKind::Drill, holes(plain, 10.0)),
        made(m, 32, ToolKind::Tap, holes(DrillCycle::Tap { rigid: true }, 10.0)),
    ];
    // Bar enough under the holes for the drill's cones.
    m.setups.iter_mut().find(|x| x.id == setup).unwrap().stock = Stock::Box { min: [-10.0, -10.0, -30.0], max: [600.0, 10.0, 0.0], tenon: None };
    let m = &s.doc.manufacture;
    let su = m.setup(&setup).unwrap();
    let units: SheetUnits = DisplayUnits::Millimetres.into();
    let found = said(m, su, None, &spots, units);
    assert!(
        found.red.len() == 1 && found.red[0].0 == "T22" && found.notes.len() == 1 && found.notes[0].contains("T21"),
        "{:?} {:?}",
        found.red,
        found.notes
    );
    let start = std::time::Instant::now();
    assert!(said(m, su, None, &path, units).red.is_empty(), "the end mill was down there first");
    println!("60 tapped holes the end mill opened: {:?}", start.elapsed());
    let start = std::time::Instant::now();
    assert_eq!(said(m, su, None, &path[1..], units).red.len(), 1);
    println!("60 tapped holes on the cone: {:?}", start.elapsed());
}

/// The check in the background stands still while it is told to, says the same afterwards, and a
/// stop reaches it standing still too.
#[test]
fn a_check_in_the_background_stands_still_and_says_the_same() {
    use std::cell::Cell;
    use std::sync::atomic::{AtomicBool, Ordering};
    let (s, setup, _) = session_with_setup("OP50");
    let params = json!({"setup": setup});
    let job = || begin_output(&s, "cam.simulate", &params).unwrap();
    let plain = job().run(&AtomicBool::new(false), &|_| {}).unwrap();
    let asked = Cell::new(0);
    let twice = || {
        asked.set(asked.get() + 1);
        asked.get() % 3 != 0
    };
    let held = job().run_quietly(&AtomicBool::new(false), &twice, &|_| {}).unwrap();
    assert!(asked.get() >= 3, "{}", asked.get());
    assert_eq!((&held["issues"], &held["unchecked"], &held["checked"]), (&plain["issues"], &plain["unchecked"], &plain["checked"]));
    let stop = AtomicBool::new(false);
    let forever = || {
        stop.store(true, Ordering::SeqCst);
        true
    };
    let _ = job().run_quietly(&stop, &forever, &|_| {});
}

/// A setup cut in two vises (several parts per run, step 5): with only the holding
/// vise's offset typed every offset gets its probing range and the missing place is named; with
/// both typed the whole program is checked on the machine, each part in its own offset, and a
/// second vise typed past the travel is said in red.
#[test]
fn a_setup_cut_in_two_vises_is_checked_on_the_machine_once_each_offset_has_its_place() {
    use solidcraft_doc::manufacture::model::{FixtureUse, Frame, OffsetFrom, OffsetPlace, RunOn, WorkOffset};

    use crate::cmd::manufacture_fixture_solids::tests::{plain, vise};
    use crate::cmd::manufacture_machine_check::check_programs;
    let (mut s, setup, op) = session_with_setup("OP20");
    let mut machine = cam_kinematics::vf_2ss();
    machine.id = "vf2ss".into();
    std::sync::Arc::make_mut(&mut s.doc_mut().manufacture).machines.push(machine.clone());
    let mut setup = s.doc.manufacture.setup(&setup).unwrap().clone();
    setup.machine = Some("vf2ss".into());
    let holder = FixtureUse {
        id: String::new(),
        def: vise("0"),
        config: plain(),
        at: None,
        offset: Some(WorkOffset::G54),
        idle: false,
        group: None,
        joined: None, joint: None,
        piece: None,
        jaws: None,
    };
    let held = solidcraft_cam_fixture::place(std::slice::from_ref(&holder), &setup.stock, None).unwrap().fixtures[0].frame;
    let mut second = holder.clone();
    second.id = "vise-2".into();
    second.at = Some(Frame { origin: [held.origin[0] + 203.2, held.origin[1], held.origin[2]], ..held });
    second.offset = Some(WorkOffset::Standard { number: 55 });
    setup.workholding = vec![holder, second];
    // A vise listed that the setup does not have is left out: never asked for, never named.
    setup.run_on = vec![RunOn { use_id: "vise-2".into(), offset_place: None }, RunOn { use_id: "gone".into(), offset_place: None }];
    assert_eq!(setup.runs().len(), 2, "{:?}", setup.run_findings());
    let mid = |a: char| {
        let axis = machine.head_axes.iter().chain(&machine.table_axes).find(|x| x.address == a).unwrap();
        (axis.limits.min.unwrap() + axis.limits.max.unwrap()) / 2.0
    };
    let at = [mid('X') - 101.6, mid('Y'), mid('Z')];
    let typed = |at: [f64; 3]| Some(OffsetPlace { at, from: OffsetFrom::Typed });
    setup.offset_place = typed(at);
    let programs = post_program(&s.doc.manufacture, &setup, &[20], &Default::default(), "OP20", &[hand_path(&op)], None).unwrap();
    assert!(programs.iter().any(|p| p.text.contains("G55")), "{:?}", programs.iter().map(|p| &p.text).collect::<Vec<_>>());
    // G55's place not typed: every offset gets its range, and the missing place is named.
    let found = check_programs(&s.doc.manufacture, &setup, &programs, DisplayUnits::Inches, &|| false);
    assert!(found.notes.iter().any(|n| n.starts_with("Not checked on the machine as a whole: where G55 sits")), "{found:?}");
    assert!(!format!("{found:?}").contains("gone"), "{found:?}");
    for offset in ["G54", "G55"] {
        assert!(found.details.iter().any(|n| n.starts_with(&format!("{offset} X must be probed between "))), "{offset}: {found:?}");
    }
    // Both typed, 8 in apart: the whole program on the machine, each offset said, nothing past travel.
    setup.run_on[0].offset_place = typed([at[0] + 203.2, at[1], at[2]]);
    let found = check_programs(&s.doc.manufacture, &setup, &programs, DisplayUnits::Inches, &|| false);
    assert!(found.alerts.is_empty(), "{found:?}");
    assert!(!found.notes.iter().chain(&found.details).any(|n| n.contains("must be probed")), "{found:?}");
    for offset in ["G54", "G55"] {
        assert!(found.details.iter().any(|n| n.starts_with(&format!("Checked on the machine with {offset} at X "))), "{offset}: {found:?}");
    }
    // Typed where vise-2 stands, 8 in along X from the holding vise: nothing said; 0.002 in off
    // in Y: said, with both places.
    use crate::cmd::manufacture_machine_check::places_off_spacing;
    assert!(
        places_off_spacing(&s, &setup, DisplayUnits::Inches.into()).is_empty(),
        "{:?}",
        places_off_spacing(&s, &setup, DisplayUnits::Inches.into())
    );
    setup.run_on[0].offset_place = typed([at[0] + 203.2, at[1] + 0.0508, at[2]]);
    let off = places_off_spacing(&s, &setup, DisplayUnits::Inches.into());
    assert!(
        off.len() == 1 && off[0].starts_with("G55 is typed at X ") && off[0].contains("Vise (G55) stands where its part needs G55 at X "),
        "{off:?}"
    );
    setup.run_on[0].offset_place = typed([at[0] + 203.2, at[1], at[2]]);
    // G55 typed past X's travel: said in red.
    setup.run_on[0].offset_place = typed([at[0] + 2000.0, at[1], at[2]]);
    let found = check_programs(&s.doc.manufacture, &setup, &programs, DisplayUnits::Inches, &|| false);
    assert!(found.alerts.iter().any(|a| a.starts_with("X goes past its travel")), "{found:?}");
}

/// The check's lines are in the design's unit alone and the post's own in both: one of each is one line.
#[test]
fn a_line_said_in_one_unit_and_in_two_is_said_once() {
    let units = SheetUnits { first: DisplayUnits::Inches, dual: true };
    let both = "the drill stops 0.1000 in [2.540 mm] short".to_string();
    let alone = units.first_alone(&both);
    assert_ne!(alone, both);
    let lines = vec![alone, "other".to_string(), both.clone(), "other".to_string()];
    assert_eq!(super::once_each(lines, units), [both, "other".to_string()]);
}

#[test]
fn a_contour_with_g41_is_timed_like_the_same_one_without() {
    // The time is read off the program: with Wear its cut lies between G41 and G40, and those moves
    // are timed only where the reader is told the operation writes the tool's centre.
    use crate::cmd::manufacture_toolpath::tests::{add_op, part_edge, passes, plate};
    let (mut s, setup) = plate();
    let edge = part_edge(&s, |p| p.y.abs() < 1e-9 && (p.z - 20.0).abs() < 1e-9);
    let mut p = passes(20.0, 15.0);
    p["lead_radius"] = json!(4.0);
    let op = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "contour2d", "edges": [edge], "passes": p, "side": "outside"}));
    with_machine(&mut s, &setup);
    let dir = scratch("timed-comp");
    let mut feeds = Vec::new();
    for comp in ["computer", "wear"] {
        if comp == "wear" {
            run(&mut s, "cam.operation.update", json!({"operation": op, "compensation": comp}));
        }
        run(&mut s, "cam.operation.generate", json!({"setup": setup}));
        let path = dir.join(format!("{comp}.nc"));
        let posted = run(&mut s, "cam.post", json!({"setup": setup, "path": path.to_string_lossy()}));
        let text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(text.contains("G41"), comp == "wear", "{text}");
        assert_eq!(posted["operation_times"][0]["operation"], json!(op), "{posted}");
        feeds.push(posted["operation_times"][0]["feed"].as_f64().unwrap());
    }
    assert!(feeds[0] > 0.0 && (feeds[1] - feeds[0]).abs() < 0.05 * feeds[0], "computer and wear: {feeds:?} s");
    let _ = std::fs::remove_dir_all(&dir);
}

/// One operation the post refuses (tilted, on a vertical) and one the program
/// leaves out (a length offset the control lacks) cut nothing between them, so nothing is moved or written.
#[test]
fn a_refused_operation_and_one_left_out_leave_the_folder_as_it_is() {
    let (mut s, setup, _) = session_with_setup("OP50-1A");
    with_machine(&mut s, &setup);
    let gcode = job_folder(&mut s, "refused-and-left-out");
    let op = gcode.join("OP50");
    let mut kind = json!({"kind": "positional", "origin": [0.0, 0.0, 0.0], "x_axis": [1.0, 0.0, 0.0], "z_axis": [0.0, -1.0, 0.0]});
    kind["strategy"] = json!({"strategy": "face", "passes": face()["passes"].clone()});
    run(
        &mut s,
        "cam.operation.create",
        json!({"setup": setup, "tool": "em10", "name": "Side face", "kind": kind, "spindle_rpm": 9000.0, "cutting_feed": 600.0, "plunge_feed": 300.0}),
    );
    // The first operation posts, so a program is there to be left alone.
    let r = run(&mut s, "cam.post", json!({"setup": setup}));
    assert!(says(&r, "alerts", "Side face is left out of the program"), "refused by the post, not for want of a toolpath: {r}");
    assert_eq!(r["programs"].as_array().unwrap().len(), 1, "{r}");
    run(&mut s, "cam.post", json!({"setup": setup, "post_as": "try_rough"}));
    let there = files_in(&op);
    assert_eq!(there, ["123456_OP50.nc", "123456_OP50BR1.nc", "Setup sheet"]);
    let texts = || ["123456_OP50.nc", "123456_OP50BR1.nc"].map(|f| std::fs::read(op.join(f)).unwrap());
    let before = texts();
    for t in &mut std::sync::Arc::make_mut(&mut s.doc_mut().manufacture).tools {
        t.length_offset = 999;
    }
    for post_as in ["program", "proven"] {
        let r = run(&mut s, "cam.post", json!({"setup": setup, "post_as": post_as}));
        assert_eq!(r["programs"], json!([]), "{r}");
        assert!(says(&r, "alerts", "Side face is left out of the program"), "{r}");
        assert!(says(&r, "alerts", "no toolpath was posted, so no program was written"), "{r}");
        assert_eq!(files_in(&op), there);
        assert_eq!(texts(), before);
        assert!(!gcode.join("Archive G-code").exists(), "{r}");
    }
    let _ = std::fs::remove_dir_all(gcode.parent().unwrap().parent().unwrap());
}

/// An optional stop has no tool: Simulate and Post don't name one as missing in red.
#[test]
fn a_manual_nc_entry_is_never_said_to_use_a_missing_tool() {
    let (mut s, setup) = too_deep_pocket();
    let stop = json!({"kind": "three_axis", "strategy": "manual_nc", "action": "optional_stop"});
    run(&mut s, "cam.operation.create", json!({"setup": setup, "kind": stop}));
    let r = run(&mut s, "cam.simulate", json!({"setup": setup}));
    assert!(!r["alerts"].to_string().contains("not in the program") && !r["unchecked"].to_string().contains("not in the program"), "{r}");
    assert!(r["warnings"].to_string().contains("the machine stops here"), "{r}");
}
