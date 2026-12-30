use serde_json::json;
use solidcraft_engine::doc::kernel::{ImportIssue, ImportReport, IssueKind};

use super::*;
use crate::ui_kit::Status;

/// Save pressed before a new vise was read waits for it, and then nothing more is to be read for it.
#[test]
fn a_save_waits_for_a_new_vise_to_be_read() {
    crate::i18n::install();
    let dir = std::env::temp_dir().join(format!("solidcraft-ui-vises-read-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut s = solidcraft_engine::Session::default();
    s.execute("solid.box", &json!({"length": 40, "width": 30, "height": 20, "body_name": "Bed"})).unwrap();
    s.execute("file.export", &json!({"path": dir.join("vise.step")})).unwrap();
    s.execute("body.rename", &json!({"body": "Bed", "name": "Part"})).unwrap();
    let sha = solidcraft_engine::cmd::manufacture_fixture_solids::sha256_hex(&std::fs::read(dir.join("vise.step")).unwrap());
    let vise = json!({
        "id": "v", "at": {"origin": [0, 0, -100], "x_axis": [1, 0, 0], "z_axis": [0, 0, 1]},
        "def": {"id": "vise", "name": "Vise", "kind": "custom", "source": "test", "model": {"path": "vise.step", "sha256": sha},
            "parts": [{"name": "Bed", "bodies": ["Bed"], "role": "base"}], "slide": null, "jaw_sets": [], "seat": null, "mounts": [],
            "stations": [], "min_grip": null, "dovetail": null, "configs": [], "datums": []},
        "config": {"name": "", "jaw_set": null, "opening": {"kind": "to_stock"}, "grip": null, "turn": "r0", "on": null,
            "parallels": null, "cut": null}
    });
    s.cam_fixture_folder = Some(dir.to_string_lossy().into_owned());
    let mut app = SolveApp::new(s, crate::Services::default());
    let ctx = egui::Context::default();
    let call = |vise: &serde_json::Value| Some(("cam.setup.create", json!({"part_bodies": ["Part"], "workholding": [vise]})));
    let (mut reading, mut run) = (None, call(&vise));
    // With no thread to give it goes on at once.
    app.session.cam_fixture_files_beside = false;
    assert!(!hold(&app, &ctx, &mut reading, (None, None), &mut run) && run.is_some() && reading.is_none());
    app.session.cam_fixture_files_beside = true;
    assert!(!hold(&app, &ctx, &mut reading, (None, None), &mut run));
    assert!(run.is_none() && reading.is_some());
    // At once it says nothing, which would only flash; then it stands over Save.
    assert!(line(&ctx, reading.as_ref()).is_none() && line(&ctx, None).is_none());
    ctx.run_ui(egui::RawInput { time: Some(1.0), ..Default::default() }, |_| {}).textures_delta.clear();
    assert_eq!(line(&ctx, reading.as_ref()).map(|c| c.line).as_deref(), Some(tr!("ui.cam.setup_reading_vises")));
    let mut on = false;
    for _ in 0..5000 {
        // Pressed again meanwhile, it waits as well.
        run = call(&vise);
        on = hold(&app, &ctx, &mut reading, (None, None), &mut run);
        if on {
            break;
        }
        assert!(run.is_none());
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    assert!(on && run.is_some() && reading.is_none());
    let (id, p) = run.take().unwrap();
    let made = app.session.execute(id, &p).unwrap();
    assert!(made.get("not_in_design").is_none(), "{made}");
    // Small flaws mended in the maker's file put no mark on its step; anything missing does.
    let step = app.session.doc.features.last().unwrap().id;
    for (kind, mark) in [(IssueKind::Repaired, None), (IssueKind::FaceLeftOut, Some(Status::Warning))] {
        let issue = ImportIssue { kind, item: Some(1), part: "Bed".into(), paths: Vec::new(), faces: 0, times: 1, detail: "solid 'Bed'".into() };
        let report = ImportReport { parts: 1, solids: 1, issues: vec![issue], single_root: true, ..Default::default() };
        let result = app.session.model.results.iter_mut().find(|r| r.id == step).unwrap();
        (result.warning, result.import_report) = (Some("mended".into()), Some(Arc::new(report)));
        assert_eq!(crate::timeline::feature_status(&app, step), mark, "{kind:?}");
    }
    // Saved again as it is, or with no vise, there is nothing to wait for.
    let setup = made["setup"].as_str().unwrap().to_string();
    for workholding in [json!([vise]), json!([])] {
        let mut run = Some(("cam.setup.update", json!({"setup": setup, "workholding": workholding})));
        assert!(!hold(&app, &ctx, &mut reading, (Some(&setup), None), &mut run) && run.is_some() && reading.is_none());
    }
    std::fs::remove_dir_all(&dir).unwrap();
}
