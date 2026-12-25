//! A click in the view while a height waits for one: on the vise, on the part before or behind it,
//! and beside both.

use serde_json::json;

use super::*;
use crate::manufacture_operation_form::StrategyChoice;
use solidcraft_engine::doc::manufacture::model::Parallels;

/// A part and a setup in the test vise, whose jaws end at z 10, with a pocket's form open whose
/// top waits for a click. The folder the vise is read from comes with it.
fn waiting() -> (SolveApp, std::path::PathBuf) {
    static NUMBER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let one = NUMBER.fetch_add(1, Ordering::Relaxed);
    let root = solidcraft_engine::io::vfs::temp_dir().join(format!("sc-height-pick-{}-{one}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let def = crate::manufacture_fixture_view::tests::library_with_a_vise(&root);
    let mut app = SolveApp::new(solidcraft_engine::Session::default(), crate::Services::default());
    let mut go = |id: &str, p: serde_json::Value| app.run(id, p).unwrap_or_else(|e| panic!("{id}: {e}"));
    go("solid.box", json!({"length": 40, "width": 30, "height": 20, "corner": [0, 0, -20], "body_name": "Part"}));
    let stock = json!({"kind": "box", "min": [0, 0, -30], "max": [60, 50, 0]});
    let setup = go("cam.setup.create", json!({"stock": stock, "workholding": [{"def": def, "config": {}}]}))["setup"].as_str().unwrap().to_string();
    let program = go("cam.program", json!({}))["program"].clone();
    app.session.cam_fixture_folder = Some(root.to_string_lossy().into_owned());
    let mut form = OperationForm::new(&app.session.doc, &program, &setup, StrategyChoice::Pocket);
    form.pick_into = PickInto::Height(HeightPick::Top);
    crate::manufacture_window::open(&mut app);
    app.manufacture.as_mut().unwrap().form = Some(Form::Operation(Box::new(form)));
    (app, root)
}

/// A click straight down on the top of the fixed jaw, at z 10.
fn above() -> ViewClick {
    let on = |x: f64| ([x, -10.0, 100.0], [0.0, 0.0, -1.0]);
    ViewClick { origin: on(30.0).0, direction: on(30.0).1, beside: on(30.6) }
}

/// Draws frames until the click is answered, as the window does.
fn answered(app: &mut SolveApp) -> &mut OperationForm {
    let ctx = egui::Context::default();
    for _ in 0..10_000 {
        answer(app, Some(&ctx));
        if !form_mut(app).unwrap().height_click.reading() {
            return form_mut(app).unwrap();
        }
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    panic!("the read never ended");
}

fn mm(app: &SolveApp, text: &str) -> f64 {
    crate::length_input::eval(&app.session.doc, text, solidcraft_engine::doc::expr::Kind::Length).unwrap()
}

#[test]
fn a_click_on_the_vise_sets_the_height() {
    let (mut app, root) = waiting();
    let before = form_mut(&mut app).unwrap().top.clone();
    form_mut(&mut app).unwrap().height_click.wait(HeightPick::Top, above());
    let f = answered(&mut app);
    assert!(f.pick_into == PickInto::Geometry && f.note.is_none(), "{:?}", f.note);
    let top = f.top.clone();
    assert!((mm(&app, &top) - 10.0).abs() < 1e-6, "{top}, the jaw's top is at 10 (was {before})");
    // Parallels put under the part: the jaw is 5 mm lower on it, and the height with it.
    let on = Parallels { height: 5.0, fixed_thickness: 3.0, moving_thickness: 6.0, length: None };
    std::sync::Arc::make_mut(&mut app.session.doc_mut().manufacture).setups[0].workholding[0].config.parallels = Some(on);
    let mut form = form_mut(&mut app).unwrap().clone();
    crate::manufacture_operation_form::read_clear(&app, None, &mut form);
    assert!((mm(&app, &form.top) - 5.0).abs() < 1e-6, "{}", form.top);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn the_nearer_of_the_vise_and_the_part_is_taken() {
    let (mut app, root) = waiting();
    // The jaw's top is 90 along the ray: the part 5 over it is in front, 5 under it behind.
    for (point, want) in [(15.0, 15.0), (5.0, 10.0)] {
        let f = form_mut(&mut app).unwrap();
        f.pick_into = PickInto::Height(HeightPick::Top);
        f.height_click.wait(HeightPick::Top, above());
        assert!(f.height_click.take_part(Some(Vec3::new(30.0, -10.0, point)), Ok(PickedHeight { z: point, from: None })));
        let top = answered(&mut app).top.clone();
        assert!((mm(&app, &top) - want).abs() < 1e-6, "{top}, not {want}");
    }
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn a_click_beside_everything_leaves_the_height_waiting() {
    let (mut app, root) = waiting();
    let far = |x: f64| ([x, 500.0, 100.0], [0.0, 0.0, -1.0]);
    let click = ViewClick { origin: far(30.0).0, direction: far(30.0).1, beside: far(30.6) };
    let f = form_mut(&mut app).unwrap();
    let before = f.top.clone();
    f.height_click.wait(HeightPick::Top, click);
    let f = answered(&mut app);
    assert!(f.pick_into == PickInto::Height(HeightPick::Top) && f.top == before && f.note.is_none());
    // Nothing is waited for with no click out: what is selected of the part is taken at once.
    assert!(!f.height_click.take_part(None, Ok(PickedHeight { z: 1.0, from: None })));
    // Stopped while a click is read: its answer sets nothing.
    f.height_click.wait(HeightPick::Top, above());
    f.pick_into = PickInto::Geometry;
    let proj = crate::viewport::projection(&app, egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0)));
    view(&mut app, &egui::Context::default(), &proj, None);
    let f = form_mut(&mut app).unwrap();
    assert!(!f.height_click.reading() && f.top == before);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn a_click_in_the_view_is_read_where_the_pointer_is() {
    let (mut app, root) = waiting();
    let proj = crate::viewport::projection(&app, egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0)));
    // On the fixed jaw's top, off the end of the part.
    let at = proj.to_screen(Vec3::new(75.0, -10.0, 10.0)).expect("the jaw is in view");
    view(&mut app, &egui::Context::default(), &proj, Some(at));
    assert!(form_mut(&mut app).unwrap().height_click.reading());
    let top = answered(&mut app).top.clone();
    assert!((mm(&app, &top) - 10.0).abs() < 1e-6, "{top}");
    let _ = std::fs::remove_dir_all(root);
}
