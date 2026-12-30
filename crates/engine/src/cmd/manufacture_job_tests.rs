//! Open Work Order, Open Job and Name Setups: what they answer, what they refuse, and that the
//! rename takes only what the preview showed.

use std::fs::{self, File};
use std::path::Path;
use std::time::{Duration, SystemTime};

use serde_json::Value;
use solidcraft_derive::json;

use crate::Session;

fn run(s: &mut Session, id: &str, params: Value) -> Value {
    s.execute(id, &params).unwrap_or_else(|e| panic!("{id} {params}: {e}"))
}

fn refused(s: &mut Session, id: &str, params: Value) -> String {
    match s.execute(id, &params) {
        Ok(v) => panic!("{id} {params} should be refused, gave {v}"),
        Err(e) => e.to_string(),
    }
}

fn job(args: &[&str]) -> solidcraft_cam_sheet::JobContext {
    solidcraft_cam_sheet::take_job_args(args.iter().map(|a| a.to_string())).expect("job").0
}

#[test]
fn open_work_order_answers_the_jobs_own_link_else_the_page_that_finds_the_part() {
    let mut s = Session::default();
    assert!(refused(&mut s, "cam.job.work_order", json!({})).contains("part's folder"));
    s.cam_job = job(&["--part", "P-1", "--job-link", "https://shop.example.com/wo/26-1177"]);
    let v = run(&mut s, "cam.job.work_order", json!({}));
    assert_eq!(v["url"], "https://shop.example.com/wo/26-1177");
    assert_eq!(v["host"], "shop.example.com");
    // No caller can hand it a whole address to open.
    assert!(s.execute("cam.job.work_order", &json!({"url": "https://elsewhere.example"})).is_err());
    // With no link of its own: the page that finds the part, from where the design is saved.
    s.cam_job = job(&[]);
    s.path = Some("/jobs/ACME/TP-1000/CAM_Data/TP-1000.sc".into());
    let ask = |site: &str, folder: &str| json!({"site": site, "customers_folder": folder});
    let v = run(&mut s, "cam.job.work_order", ask("https://shop.example.com", "/jobs"));
    assert_eq!(
        (v["url"].as_str(), v["host"].as_str()),
        (Some("https://shop.example.com/procnc/parts/#mmtOpenWorkOrder=ACME/TP-1000"), Some("shop.example.com"))
    );
    assert!(refused(&mut s, "cam.job.work_order", ask("https://shop.example.com", "/elsewhere")).contains("part's folder"));
    for site in ["", "http://shop.example.com", "https://shop.example.com/x"] {
        assert!(refused(&mut s, "cam.job.work_order", ask(site, "/jobs")).contains("https://"), "{site}");
    }
}

fn touch(path: &Path, age_secs: u64) {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).unwrap();
    }
    let f = File::create(path).unwrap();
    f.set_modified(SystemTime::now() - Duration::from_secs(age_secs)).unwrap();
}

/// jobs/<customer>/<part>/... as on the shop's jobs drive.
fn jobs_folder() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let part = root.join("ACME").join("TP-1000 (ProShop Import)");
    touch(&part.join("CAM_Data").join("TP-1000 old.sc"), 7200);
    touch(&part.join("CAM_Data").join("TP-1000.sc"), 60);
    touch(&part.join("TP-1000_3D_Model_Rev_B.step"), 3600);
    fs::create_dir_all(part.join("G-Code")).unwrap();
    fs::create_dir_all(root.join("ACME").join("TP-100")).unwrap();
    fs::create_dir_all(root.join("BETA").join("9-99999-04")).unwrap();
    fs::create_dir_all(root.join("GAMMA").join("9-99999-04 A")).unwrap();
    fs::create_dir_all(root.join("GAMMA").join("9-99999-04")).unwrap();
    dir
}

#[test]
fn open_job_finds_the_part_folder_its_newest_design_and_its_g_code_folder() {
    let jobs = jobs_folder();
    let root = jobs.path().to_string_lossy().into_owned();
    let mut s = Session::default();
    let v = run(&mut s, "cam.job.find_part", json!({"part": "tp-1000", "jobs_folder": root}));
    assert_eq!(v["found"], "one");
    assert_eq!(v["folders"][0]["folder"], "TP-1000 (ProShop Import)");
    assert_eq!(v["design"]["file"], "TP-1000.sc");
    assert_eq!(v["models"][0]["file"], "TP-1000_3D_Model_Rev_B.step");
    assert!(v["sheet_folder"].as_str().unwrap().ends_with("G-Code"));
    // TP-100 is its own folder, never TP-1000's.
    let v = run(&mut s, "cam.job.find_part", json!({"part": "TP-100", "jobs_folder": root}));
    assert_eq!(v["folders"][0]["folder"], "TP-100");
    assert!(v["design"].is_null());
    assert!(v["warnings"].as_array().unwrap().iter().any(|w| w.as_str().unwrap().contains("G-Code")));
}

#[test]
fn open_job_lists_equal_matches_and_a_customer_picks_one() {
    let jobs = jobs_folder();
    let root = jobs.path().to_string_lossy().into_owned();
    let mut s = Session::default();
    let v = run(&mut s, "cam.job.find_part", json!({"part": "9-99999-04", "jobs_folder": root}));
    assert_eq!(v["found"], "several");
    assert_eq!(v["folders"].as_array().unwrap().len(), 2);
    let v = run(&mut s, "cam.job.find_part", json!({"part": "9-99999-04", "jobs_folder": root, "customer": "gamma"}));
    assert_eq!(v["found"], "one");
    assert_eq!(v["folders"][0]["folder"], "9-99999-04");
    let v = run(&mut s, "cam.job.find_part", json!({"part": "NOPE-1", "jobs_folder": root}));
    assert_eq!(v["found"], "none");
}

#[test]
fn open_job_refuses_hostile_numbers_and_a_missing_jobs_folder() {
    let jobs = jobs_folder();
    let root = jobs.path().to_string_lossy().into_owned();
    let mut s = Session::default();
    for part in ["../ACME", "ACME/TP-100", "C:TP", "TP\u{0}", ""] {
        refused(&mut s, "cam.job.find_part", json!({"part": part, "jobs_folder": root}));
    }
    assert!(refused(&mut s, "cam.job.find_part", json!({"part": "TP-100", "jobs_folder": ""})).contains("jobs folder"));
    assert!(refused(&mut s, "cam.job.find_part", json!({"part": "TP-100", "jobs_folder": "relative/jobs"})).contains("jobs folder"));
    let gone = jobs.path().join("not here").to_string_lossy().into_owned();
    assert!(refused(&mut s, "cam.job.find_part", json!({"part": "TP-100", "jobs_folder": gone})).contains("can't be read"));
    assert!(refused(&mut s, "cam.job.find_part", json!({"part": "TP-100", "jobs_folder": root, "customer": "../ACME"})).contains("no customer"));
}

fn with_setups(names: &[&str]) -> (Session, Vec<String>) {
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 40, "width": 30, "height": 20, "body_name": "Part"}));
    let ids = names.iter().map(|n| run(&mut s, "cam.setup.create", json!({"name": n}))["setup"].as_str().unwrap().to_string()).collect();
    (s, ids)
}

#[test]
fn name_setups_shows_then_renames_and_sets_the_op() {
    let (mut s, ids) = with_setups(&["Setup1", "Setup2"]);
    assert!(refused(&mut s, "cam.setups.name.preview", json!({})).contains("ProShop"));
    s.cam_job = job(&["--part", "P-1", "--machine", "OP50=VM-05", "--machine", "OP60=VM-05"]);
    let shown = run(&mut s, "cam.setups.name.preview", json!({}));
    assert_eq!(shown["renames"][0]["to"], "P-1_OP50");
    assert_eq!(shown["renames"][1]["to"], "P-1_OP60");
    // The preview changes nothing.
    assert_eq!(s.doc.manufacture.setups[0].name, "Setup1");
    run(&mut s, "cam.setups.name", json!({"renames": shown["renames"].clone()}));
    let m = &s.doc.manufacture;
    assert_eq!((m.setups[0].name.as_str(), m.setups[0].op_number), ("P-1_OP50", Some(50)));
    assert_eq!((m.setups[1].id.as_str(), m.setups[1].op_number), (ids[1].as_str(), Some(60)));
    // One undo puts both back.
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(s.doc.manufacture.setups[1].name, "Setup2");
    assert_eq!(s.doc.manufacture.setups[1].op_number, None);
}

#[test]
fn name_setups_of_a_design_opened_by_hand_goes_by_each_setups_own_op() {
    let (mut s, ids) = with_setups(&["Setup1", "Setup2"]);
    run(&mut s, "cam.setup.update", json!({"setup": ids[0], "op_number": 50}));
    run(&mut s, "cam.setup.update", json!({"setup": ids[1], "op_number": 60}));
    s.path = Some("/jobs/ACME/TP-1000/CAM_Data/TP-1000.sc".into());
    let folder = json!({"customers_folder": "/jobs"});
    let shown = run(&mut s, "cam.setups.name.preview", folder);
    let to: Vec<&str> = shown["renames"].as_array().unwrap().iter().filter_map(|r| r["to"].as_str()).collect();
    assert_eq!(to, ["TP-1000_OP50", "TP-1000_OP60"]);
    run(&mut s, "cam.setups.name", json!({"renames": shown["renames"].clone(), "customers_folder": "/jobs"}));
    assert_eq!(s.doc.manufacture.setups[1].name, "TP-1000_OP60");
}

#[test]
fn name_setups_refuses_what_the_preview_did_not_show() {
    let (mut s, ids) = with_setups(&["Setup1"]);
    s.cam_job = job(&["--part", "P-1", "--machine", "OP50=VM-05"]);
    let shown = run(&mut s, "cam.setups.name.preview", json!({}));
    // Another name, another op, or a job that changed since: refused, nothing renamed.
    for bad in [json!([{"setup": ids[0], "to": "Anything", "op": 50}]), json!([{"setup": ids[0], "to": "P-1_OP50", "op": 70}]), json!([])] {
        refused(&mut s, "cam.setups.name", json!({"renames": bad}));
    }
    s.cam_job = job(&["--part", "P-2", "--machine", "OP50=VM-05"]);
    assert!(refused(&mut s, "cam.setups.name", json!({"renames": shown["renames"].clone()})).contains("changed"));
    assert_eq!(s.doc.manufacture.setups[0].name, "Setup1");
}

#[test]
fn setups_from_the_job_are_shown_then_made_each_from_the_one_before() {
    let (mut s, _) = with_setups(&[]);
    assert!(refused(&mut s, "cam.setups.from_job.preview", json!({})).contains("ProShop"));
    s.cam_job = job(&["--part", "P-1", "--machine", "OP60=C-Small", "--machine", "OP50=C-05_Mill A", "--op-name", "OP50=Side 1"]);
    let id = solidcraft_cam_kinematics::vf_2ss().id;
    let cells = json!({ "machine_resources": { id.as_str(): ["c-05"] } });
    let shown = run(&mut s, "cam.setups.from_job.preview", cells);
    let rows = shown["rows"].as_array().unwrap();
    assert_eq!((rows[0]["name"].as_str(), rows[0]["description"].as_str()), (Some("P-1_OP50"), Some("Side 1")));
    assert_eq!(rows[0]["machine"].as_str(), Some(id.as_str()));
    assert_eq!((rows[1]["op"].as_u64(), &rows[1]["machine"]), (Some(60), &Value::Null), "a group is no machine");
    assert!(s.doc.manufacture.setups.is_empty(), "the preview makes nothing");
    let picks = json!([{"op": 60, "name": "P-1_OP60"}, {"op": 50, "name": "P-1_OP50", "machine": id}]);
    let first = json!({"stock_fixed": {"shape": "box", "size": [50.0, 40.0, 25.0], "top": 0.0}});
    let made = run(&mut s, "cam.setups.from_job", json!({"setups": picks, "first": first, "next": first}));
    let setups = &s.doc.manufacture.setups;
    assert_eq!(setups.iter().map(|x| x.name.as_str()).collect::<Vec<_>>(), ["P-1_OP50", "P-1_OP60"]);
    assert_eq!(setups.iter().map(|x| x.op_number).collect::<Vec<_>>(), [Some(50), Some(60)]);
    assert_eq!((setups[0].machine.as_deref(), setups[1].machine.as_deref()), (Some(id.as_str()), None));
    assert_eq!(made["setups"][1], setups[1].id.as_str());
    // The first is the size given; the second is what the first leaves, whatever was given.
    let stock = |i: usize| serde_json::to_value(&setups[i].stock).unwrap();
    assert_eq!((stock(0)["kind"].as_str(), stock(1)["kind"].as_str()), (Some("box"), Some("from_setup")));
    assert_eq!(stock(1)["setup"], setups[0].id.as_str());
    assert!(refused(&mut s, "cam.setups.from_job.preview", json!({})).contains("has its setup"));
    run(&mut s, "edit.undo", json!({}));
    assert!(s.doc.manufacture.setups.is_empty(), "one undo takes all of them off");
    assert!(s.doc.manufacture.machines.is_empty(), "with the machine they brought");
}

#[test]
fn setups_from_the_job_are_all_made_or_none() {
    let (mut s, _) = with_setups(&[]);
    s.cam_job = job(&["--part", "P-1", "--machine", "OP50=C-05", "--machine", "OP60=C-05"]);
    let pick = |op: u32, name: &str| json!({"op": op, "name": name});
    let (a, b) = (pick(50, "P-1_OP50"), pick(60, "P-1_OP60"));
    // Not what the list shows, one op twice, or nothing.
    for bad in [json!([pick(70, "P-1_OP70")]), json!([a, pick(60, "Mine")]), json!([a, a]), json!([])] {
        refused(&mut s, "cam.setups.from_job", json!({"setups": bad}));
    }
    // The second can't be made, so the first isn't either.
    let gone = json!({"op": 60, "name": "P-1_OP60", "machine": "no such machine"});
    refused(&mut s, "cam.setups.from_job", json!({"setups": [a, gone]}));
    refused(&mut s, "cam.setups.from_job", json!({"setups": [a, b], "next": {"part_bodies": ["Not here"]}}));
    refused(&mut s, "cam.setups.from_job", json!({"setups": [a, b], "first": 5}));
    assert!(s.doc.manufacture.setups.is_empty() && s.doc.manufacture.machines.is_empty());
    s.cam_job = job(&["--part", "P-2", "--machine", "OP50=C-05"]);
    assert!(refused(&mut s, "cam.setups.from_job", json!({"setups": [a]})).contains("changed"));
}

#[test]
fn two_machines_with_one_work_cell_are_named_and_neither_is_picked() {
    let (mut s, _) = with_setups(&[]);
    s.cam_job = job(&["--part", "P-1", "--machine", "OP50=C-05"]);
    let (a, b) = (solidcraft_cam_kinematics::vf_2ss(), solidcraft_cam_kinematics::vm_6());
    let cells = json!({ "machine_resources": { a.id.as_str(): ["C-05"], b.id.as_str(): ["C-05_other"] } });
    let row = run(&mut s, "cam.setups.from_job.preview", cells)["rows"][0].clone();
    assert!(row["machine"].is_null());
    assert_eq!(row["same_machines"], json!([a.name, b.name]));
}

#[test]
fn a_fixtures_setup_is_never_the_one_before() {
    let pick = |op: u32| json!({"op": op, "name": format!("P-1_OP{op}")});
    let block = json!({"stock_fixed": {"shape": "box", "size": [50.0, 40.0, 25.0], "top": 0.0}});
    let stock = |s: &Session, i: usize| serde_json::to_value(&s.doc.manufacture.setups[i].stock).unwrap();
    // Soft jaws alone: the first new setup is the part's first, from its own stock.
    let (mut s, _) = with_setups(&["P-1-FX50_OP10-1A"]);
    s.cam_job = job(&["--part", "P-1", "--machine", "OP50=C-05", "--machine", "OP60=C-05"]);
    assert_eq!(run(&mut s, "cam.setups.from_job.preview", json!({}))["setups"], json!([]));
    run(&mut s, "cam.setups.from_job", json!({"setups": [pick(50), pick(60)], "first": block, "next": block}));
    assert_eq!(stock(&s, 1)["kind"], "box");
    assert_eq!(stock(&s, 2)["setup"], s.doc.manufacture.setups[1].id.as_str());
    // Soft jaws last: the next one starts from the part's setup before them.
    let (mut s, ids) = with_setups(&["P-1_OP50", "P-1-FX60_OP10-1A"]);
    s.cam_job = job(&["--part", "P-1", "--machine", "OP50=C-05", "--machine", "OP60=C-05"]);
    assert_eq!(run(&mut s, "cam.setups.from_job.preview", json!({}))["setups"], json!([ids[0]]));
    run(&mut s, "cam.setups.from_job", json!({"setups": [pick(60)], "next": block}));
    assert_eq!(stock(&s, 2)["setup"], ids[0].as_str());
}

#[test]
fn an_op_with_a_letter_is_made_as_its_own_piece() {
    use solidcraft_cam_sheet::job_file::{from_json, merge_into};
    let cut = |op: &str| format!(r#"{{"op": "{op}", "machining": true}}"#);
    let ops = ["50", "50.a", "60", "60.a"].map(cut).join(",");
    let file = format!(r#"{{"format": "solidcraft-job", "version": 1, "part": {{"number": "P-1"}}, "ops": [{ops}]}}"#);
    let (mut s, _) = with_setups(&[]);
    merge_into(&mut s.cam_job, from_json(&file).unwrap(), None).unwrap();
    let rows = run(&mut s, "cam.setups.from_job.preview", json!({}))["rows"].clone();
    let picks: Vec<Value> = rows.as_array().unwrap().iter().map(|r| json!({"op": r["op"], "name": r["name"]})).collect();
    let block = |z: f64| json!({"stock_fixed": {"shape": "box", "size": [50.0, 40.0, z], "top": 0.0}});
    // Two setups of one op number, and each piece's second starts from its own first.
    run(&mut s, "cam.setups.from_job", json!({"setups": picks[..3], "first": block(25.0), "piece_first": block(12.0), "next": {}}));
    let stock = |s: &Session, i: usize| serde_json::to_value(&s.doc.manufacture.setups[i].stock).unwrap();
    let id = |s: &Session, i: usize| s.doc.manufacture.setups[i].id.clone();
    let named: Vec<_> = s.doc.manufacture.setups.iter().map(|x| (x.name.as_str(), x.op_number)).collect();
    assert_eq!(named, [("P-1_OP50", Some(50)), ("P-1.a_OP50", Some(50)), ("P-1_OP60", Some(60))]);
    assert_eq!((stock(&s, 0)["kind"].as_str(), stock(&s, 1)["kind"].as_str()), (Some("box"), Some("box")));
    assert_ne!(stock(&s, 0), stock(&s, 1));
    assert_eq!(stock(&s, 2)["setup"], id(&s, 0).as_str(), "OP60 starts from OP50, not from piece a");
    let shown = run(&mut s, "cam.setups.from_job.preview", json!({}));
    assert_eq!((shown["rows"].as_array().unwrap().len(), &shown["rows"][0]["before"]), (1, &json!(id(&s, 1))));
    run(&mut s, "cam.setups.from_job", json!({"setups": picks[3..], "next": {}}));
    assert_eq!(stock(&s, 3)["setup"], id(&s, 1).as_str());
}

/// Opened by itself from the part's folder, a design posts to that part's programs, as one opened
/// for its job does; saved on for another part, to the other's.
#[test]
fn a_design_opened_from_a_parts_folder_posts_to_that_part() {
    let root = tempfile::tempdir().unwrap();
    let part = |name: &str, programs: bool| {
        let design = root.path().join(name).join("CAM_Data");
        std::fs::create_dir_all(&design).unwrap();
        let g_code = root.path().join(name).join("G-Code");
        if programs {
            std::fs::create_dir_all(&g_code).unwrap();
        }
        (design.join("Plate.sc").to_string_lossy().into_owned(), Some(g_code.to_string_lossy().into_owned()).filter(|_| programs))
    };
    let ((one, its), (two, others), (bare, none)) = (part("TP-1", true), part("TP-2", true), part("TP-3", false));
    let outside = root.path().join("Plate.sc").to_string_lossy().into_owned();
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 60, "width": 40, "height": 20}));
    for (path, folder) in [(&outside, &None), (&one, &its), (&two, &others), (&bare, &none), (&one, &its)] {
        run(&mut s, "file.save_as", json!({"path": path}));
        assert_eq!(s.cam_job.sheet_folder, *folder, "saved as {path}");
    }
    let mut s = Session::default();
    for (path, folder) in [(&one, &its), (&two, &others), (&outside, &None), (&bare, &none)] {
        run(&mut s, "doc.open", json!({"path": path}));
        assert_eq!(s.cam_job.sheet_folder, *folder, "opened {path}");
    }
    // A job that was given keeps its own folder.
    s.cam_job = job(&["--part", "TP-9", "--sheet-folder", &outside]);
    run(&mut s, "file.save_as", json!({"path": one}));
    assert_eq!(s.cam_job.sheet_folder.as_deref(), Some(outside.as_str()));
}
