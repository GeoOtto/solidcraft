//! The job screens: what a press does with and without a job, which file Open Job opens, and the
//! words it says.

use serde_json::json;

use super::*;

fn app() -> SolveApp {
    SolveApp::new(solidcraft_engine::Session::default(), Default::default())
}

fn job(args: &[&str]) -> solidcraft_cam_sheet::JobContext {
    solidcraft_cam_sheet::take_job_args(args.iter().map(|a| a.to_string())).expect("job").0
}

#[test]
fn open_work_order_opens_only_the_jobs_own_link_and_only_on_a_press() {
    let mut app = app();
    assert!(start(&mut app, WORK_ORDER));
    assert!(app.manufacture_job.open_link.is_none(), "no job, no link");
    app.session.cam_job = job(&["--part", "P-1", "--job-link", "https://shop.example.com/wo/1"]);
    assert!(app.manufacture_job.open_link.is_none(), "having a link opens nothing by itself");
    assert!(start(&mut app, WORK_ORDER));
    assert_eq!(app.manufacture_job.open_link.as_deref(), Some("https://shop.example.com/wo/1"));
    assert!(!start(&mut app, "cam.program"), "other ids are not ours");
}

#[test]
fn a_design_opened_by_hand_goes_to_its_parts_page_and_names_its_setups() {
    let mut app = app();
    app.preferences.cam_customers_folder = "/jobs".into();
    app.preferences.cam_shop_site = "https://shop.example.com/".into();
    app.session.path = Some("/jobs/ACME/TP-1000/CAM_Data/TP-1000.sc".into());
    assert!(start(&mut app, WORK_ORDER));
    assert_eq!(app.manufacture_job.open_link.take().as_deref(), Some("https://shop.example.com/procnc/parts/#mmtOpenWorkOrder=ACME/TP-1000"));
    app.preferences.cam_shop_site = String::new();
    assert!(start(&mut app, WORK_ORDER));
    assert!(app.manufacture_job.open_link.is_none(), "no address, no page");
    app.run("solid.box", json!({"length": 10, "width": 10, "height": 10})).unwrap();
    app.run("cam.setup.create", json!({"name": "Setup1", "op_number": 50})).unwrap();
    assert!(start(&mut app, NAME_SETUPS));
    assert_eq!(app.manufacture_job.names.clone().expect("card")["renames"][0]["to"], "TP-1000_OP50-1A");
}

#[test]
fn name_setups_shows_its_card_only_when_there_is_something_to_name_from() {
    let mut app = app();
    assert!(start(&mut app, NAME_SETUPS));
    assert!(app.manufacture_job.names.is_none(), "no job: the reason goes in the status line");
    app.run("solid.box", json!({"length": 10, "width": 10, "height": 10})).unwrap();
    app.run("cam.setup.create", json!({"name": "Setup1"})).unwrap();
    app.session.cam_job = job(&["--part", "P-1", "--machine", "OP50=VM-05"]);
    assert!(start(&mut app, NAME_SETUPS));
    let shown = app.manufacture_job.names.clone().expect("card");
    assert_eq!(shown["renames"][0]["to"], "P-1_OP50-1A");
    assert_eq!(app.session.doc.manufacture.setups[0].name, "Setup1", "nothing renamed before OK");
}

#[test]
fn open_job_opens_the_design_else_the_newest_model_and_says_which() {
    crate::i18n::install();
    let now = 10 * 86_400;
    let answer = json!({
        "found": "one",
        "design": {"file": "TP-1000.sc", "path": "/jobs/A/TP-1000/CAM_Data/TP-1000.sc", "modified": now - 100},
        "models": [{"file": "TP-1000.step", "path": "/jobs/A/TP-1000/TP-1000.step", "modified": now - 3 * 86_400}],
        "sheet_folder": "/jobs/A/TP-1000/G-Code"
    });
    let (path, words) = file_to_open(&answer, now).unwrap();
    assert!(path.ends_with("TP-1000.sc") && words.contains("TP-1000.sc") && words.contains("today"), "{words}");
    let mut no_design = answer.clone();
    no_design["design"] = serde_json::Value::Null;
    let (path, words) = file_to_open(&no_design, now).unwrap();
    assert!(path.ends_with("TP-1000.step") && words.contains("3 days"), "{words}");
    no_design["models"] = json!([]);
    assert!(file_to_open(&no_design, now).is_none());
    assert_eq!(job_for(" TP-1000 ", &answer), json!({"part": "TP-1000", "sheet_folder": "/jobs/A/TP-1000/G-Code"}));
    assert_eq!(job_for("TP-1000", &json!({"sheet_folder": null})), json!({"part": "TP-1000"}));
}

/// Waits for the search running beside the window, and takes its answer.
fn searched(app: &mut SolveApp) {
    let until = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while app.manufacture_job.search.is_some() && std::time::Instant::now() < until {
        poll_search(app);
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    assert!(app.manufacture_job.search.is_none(), "the search answered");
}

#[test]
fn open_job_waits_for_a_slow_folder_beside_the_window_and_cancel_lets_it_go() {
    let mut app = app();
    assert!(start(&mut app, OPEN_JOB));
    // A drive that has not answered yet.
    let (tx, rx) = std::sync::mpsc::channel();
    app.manufacture_job.search = Some(("TP-1000".into(), rx));
    poll_search(&mut app);
    assert!(app.manufacture_job.search.is_some(), "still looking");
    assert!(app.manufacture_job.open_job.as_ref().is_some_and(|c| c.error.is_none() && c.answer.is_none()));
    // Cancel: a late answer has nowhere to go and brings nothing back.
    close_open_job(&mut app);
    assert!(tx.send(Ok(json!({"found": "none"}))).is_err());
    poll_search(&mut app);
    assert!(app.manufacture_job.open_job.is_none() && app.manufacture_job.pending.is_none());
}

#[test]
fn open_job_lists_several_folders_for_a_pick_and_opens_none_by_itself() {
    let dir = std::env::temp_dir().join(format!("solidcraft-open-job-{}", std::process::id()));
    for customer in ["BETA", "GAMMA"] {
        std::fs::create_dir_all(dir.join(customer).join("9-99999-04").join("CAM_Data")).unwrap();
    }
    let mut app = app();
    app.preferences.cam_jobs_folder = dir.to_string_lossy().into_owned();
    assert!(start(&mut app, OPEN_JOB));
    find(&mut app, "9-99999-04", None);
    searched(&mut app);
    let card = app.manufacture_job.open_job.clone().expect("still open");
    assert_eq!(card.answer.as_ref().unwrap()["found"], "several");
    assert!(app.manufacture_job.pending.is_none(), "nothing guessed, nothing opened");
    find(&mut app, "9-99999-04", Some("GAMMA"));
    searched(&mut app);
    let card = app.manufacture_job.open_job.clone().expect("open: GAMMA's folder has nothing to open");
    assert!(card.error.as_deref().unwrap_or_default().contains("9-99999-04"));
    let _ = std::fs::remove_dir_all(&dir);
}
