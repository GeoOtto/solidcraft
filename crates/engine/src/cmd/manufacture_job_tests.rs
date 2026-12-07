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
fn open_work_order_answers_only_the_link_the_job_was_given() {
    let mut s = Session::default();
    assert!(refused(&mut s, "cam.job.work_order", json!({})).contains("Open in SolidCraft"));
    s.cam_job = job(&["--part", "P-1", "--job-link", "https://shop.example.com/wo/26-1177"]);
    let v = run(&mut s, "cam.job.work_order", json!({}));
    assert_eq!(v["url"], "https://shop.example.com/wo/26-1177");
    assert_eq!(v["host"], "shop.example.com");
    // It takes nothing, so no caller can hand it an address to open.
    assert!(s.execute("cam.job.work_order", &json!({"url": "https://elsewhere.example"})).is_err());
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
    fs::create_dir_all(root.join("BETA").join("2-12783-04")).unwrap();
    fs::create_dir_all(root.join("GAMMA").join("2-12783-04 A")).unwrap();
    fs::create_dir_all(root.join("GAMMA").join("2-12783-04")).unwrap();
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
    let v = run(&mut s, "cam.job.find_part", json!({"part": "2-12783-04", "jobs_folder": root}));
    assert_eq!(v["found"], "several");
    assert_eq!(v["folders"].as_array().unwrap().len(), 2);
    let v = run(&mut s, "cam.job.find_part", json!({"part": "2-12783-04", "jobs_folder": root, "customer": "gamma"}));
    assert_eq!(v["found"], "one");
    assert_eq!(v["folders"][0]["folder"], "2-12783-04");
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
    assert_eq!(shown["renames"][0]["to"], "P-1_OP50-1A");
    assert_eq!(shown["renames"][1]["to"], "P-1_OP60-1A");
    // The preview changes nothing.
    assert_eq!(s.doc.manufacture.setups[0].name, "Setup1");
    run(&mut s, "cam.setups.name", json!({"renames": shown["renames"].clone()}));
    let m = &s.doc.manufacture;
    assert_eq!((m.setups[0].name.as_str(), m.setups[0].op_number), ("P-1_OP50-1A", Some(50)));
    assert_eq!((m.setups[1].id.as_str(), m.setups[1].op_number), (ids[1].as_str(), Some(60)));
    // One undo puts both back.
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(s.doc.manufacture.setups[1].name, "Setup2");
    assert_eq!(s.doc.manufacture.setups[1].op_number, None);
}

#[test]
fn name_setups_refuses_what_the_preview_did_not_show() {
    let (mut s, ids) = with_setups(&["Setup1"]);
    s.cam_job = job(&["--part", "P-1", "--machine", "OP50=VM-05"]);
    let shown = run(&mut s, "cam.setups.name.preview", json!({}));
    // Another name, another op, or a job that changed since: refused, nothing renamed.
    for bad in [json!([{"setup": ids[0], "to": "Anything", "op": 50}]), json!([{"setup": ids[0], "to": "P-1_OP50-1A", "op": 70}]), json!([])] {
        refused(&mut s, "cam.setups.name", json!({"renames": bad}));
    }
    s.cam_job = job(&["--part", "P-2", "--machine", "OP50=VM-05"]);
    assert!(refused(&mut s, "cam.setups.name", json!({"renames": shown["renames"].clone()})).contains("changed"));
    assert_eq!(s.doc.manufacture.setups[0].name, "Setup1");
}
