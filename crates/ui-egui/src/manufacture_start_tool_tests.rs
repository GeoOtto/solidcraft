use serde_json::{Value, json};

use super::*;
use crate::manufacture_tool_shelf::Shelf;
use crate::scenario::Harness;

fn tool(id: &str, n: u32, kind: &str) -> Value {
    json!({
        "id": id, "number": n, "length_offset": n, "diameter_offset": n, "kind": kind, "description": id, "diameter": 12.7,
        "corner_radius": 0.0, "flute_length": 25.4, "shoulder_length": 25.4, "body_length": 38.1, "overall_length": 0.0,
        "shaft_diameter": 12.7, "flutes": 3, "coolant": "flood"
    })
}

fn shop() -> Vec<ShopTool> {
    [
        Shelf::of("750 - In Machine - 750", &[tool("far-probe", 1, "probe"), tool("far-ball", 2, "ball_end_mill")]),
        Shelf::of("500 - Out Machine - 500", &[tool("out-reamer", 3, "reamer"), tool("out-thread", 4, "thread_mill")]),
        Shelf::of(
            "500 - In Machine - 500",
            &[
                tool("spot", 6, "spot_drill"),
                tool("drill-9", 9, "drill"),
                tool("drill-8", 8, "drill"),
                tool("mill-7", 7, "flat_end_mill"),
                tool("bull-5", 5, "bull_nose_end_mill"),
                tool("face", 20, "face_mill"),
                tool("probe", 40, "probe"),
            ],
        ),
    ]
    .iter()
    .flat_map(|s| s.tools.iter().cloned())
    .collect()
}

/// The first of the type's kinds the machine has, of that kind the job's own tool, else the lowest
/// T number; never one from another machine, one taken out, or one whose number is another tool's.
#[test]
fn the_best_tool_of_the_type_in_the_machine_comes_first() {
    let (_, setup) = crate::manufacture_operation_form::tests::job();
    let umc = crate::manufacture_tool_shelf::tests::machine("haas-umc-500");
    let pick = |job: &[Value], strategy: StrategyChoice| {
        let mut p = Manufacture::default();
        p.tools = job.iter().map(|t| serde_json::from_value(t.clone()).unwrap()).collect();
        match best(&p, &setup, &umc, &shop(), strategy) {
            Some(Picked::Job(id)) => Some((id, false)),
            Some(Picked::Shop(t)) => Some((t["id"].as_str().unwrap().to_string(), true)),
            Some(Picked::Edit(_)) | None => None,
        }
    };
    let library = |id: &str| Some((id.to_string(), true));
    let own = |id: &str| Some((id.to_string(), false));
    use StrategyChoice as S;
    for (strategy, id) in [
        (S::Probe, "probe"),
        (S::ProbeGeometry, "probe"),
        (S::Face, "face"),
        (S::Contour, "bull-5"),
        (S::Drill, "drill-8"),
        (S::Chamfer, "spot"),
        (S::Engrave, "spot"),
        (S::Parallel, "bull-5"),
    ] {
        assert_eq!(pick(&[], strategy), library(id), "{strategy:?}");
    }
    assert_eq!(pick(&[], S::ThreadMill), None, "the only one is out of the machine");
    let mill = tool("ours", 30, "flat_end_mill");
    assert_eq!(pick(&[mill.clone()], S::Contour), own("ours"), "one the job uses before one it doesn't");
    assert_eq!(pick(&[mill.clone()], S::Face), library("face"), "a better kind before one the job uses");
    assert_eq!(pick(&[tool("ours", 8, "flat_end_mill")], S::Drill), library("drill-9"), "T8 is another tool in this job");
    assert_eq!(pick(&[mill, tool("their-face", 31, "face_mill")], S::Face), own("their-face"));
}

/// A folder with the machine's library in it, for one test.
struct Folder(std::path::PathBuf);

impl Folder {
    fn new(name: &str) -> Folder {
        let dir = std::env::temp_dir().join(format!("solidcraft-start-tool-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let tools = [tool("mill", 7, "flat_end_mill"), tool("drill", 8, "drill"), tool("probe", 40, "probe")];
        let file = json!({"format": "solidcraft-tool-library/1", "name": "500 - In Machine - 500", "source": null, "tools": tools});
        std::fs::write(dir.join("500 - In Machine - 500.json"), file.to_string()).unwrap();
        Folder(dir)
    }

    /// The window with a part in a setup on `machine`, and this folder's tools.
    fn window(&self, machine: Value) -> Harness {
        let mut h = Harness::new();
        h.app.home.open = false;
        h.app.preferences.cam_tool_library = self.0.to_string_lossy().to_string();
        h.app.run("solid.box", json!({"length": 40, "width": 30, "height": 20, "body_name": "Part"})).unwrap();
        h.app.run("cam.setup.create", machine).unwrap();
        h
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn form(h: &mut Harness) -> &mut OperationForm {
    match h.app.manufacture.as_mut().and_then(|w| w.form.as_mut()) {
        Some(Form::Operation(f)) => f,
        _ => panic!("no toolpath form is open"),
    }
}

/// A new toolpath of `strategy`, once the libraries are read.
fn start(h: &mut Harness, strategy: StrategyChoice) {
    let program = crate::manufacture_window::program(&mut h.app);
    let new = crate::manufacture_window::new_operation_form(&mut h.app, &program, Some(strategy)).unwrap();
    crate::manufacture_window::open(&mut h.app);
    crate::manufacture_open_forms::open(h.app.manufacture.as_mut().unwrap(), Form::Operation(Box::new(new)));
    for _ in 0..500 {
        h.frames(1);
        if !form(h).library.tools.is_empty() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    h.frames(5);
}

fn job(h: &Harness) -> Vec<String> {
    h.app.session.doc.manufacture.tools.iter().map(|t| t.id.clone()).collect()
}

/// The open form's tool, and the job's tools.
fn on(h: &mut Harness) -> String {
    let tool = form(h).tool.clone();
    format!("{tool} of {}", job(h).join(", "))
}

/// A new Probe starts on the machine's probe; closed without saving, the job is as it was. Another
/// type takes its own tool, one picked by hand stays, and a saved toolpath keeps its tool.
#[test]
fn a_new_toolpath_starts_on_the_machines_tool_and_leaves_none_behind() {
    let folder = Folder::new("probe");
    let mut h = folder.window(json!({"machine": "haas-umc-500"}));
    start(&mut h, StrategyChoice::Probe);
    assert_eq!(form(&mut h).tool, "probe");
    assert_eq!(job(&h), ["probe"]);
    crate::manufacture_window::close_form(&mut h.app);
    h.frames(3);
    assert!(job(&h).is_empty(), "{:?}", job(&h));

    start(&mut h, StrategyChoice::Contour);
    assert_eq!(on(&mut h), "mill of mill");
    // Another tool instead: the first goes back.
    let drill = h.app.session.doc.manufacture.tool("mill").cloned().unwrap();
    let mut other = serde_json::to_value(drill).unwrap();
    (other["id"], other["number"]) = (json!("other"), json!(12));
    h.app.run("cam.tools.add", json!({"tools": [other]})).unwrap();
    let doc = h.app.session.doc.clone();
    form(&mut h).take_tool(&doc, doc.manufacture.tool("other").unwrap());
    h.frames(3);
    assert_eq!(on(&mut h), "other of other");
    crate::manufacture_window::close_form(&mut h.app);
    h.frames(3);
    assert_eq!(job(&h), ["other"], "one the person added stays");

    // A type nothing in the machine is for, then one there is a tool for.
    start(&mut h, StrategyChoice::ThreadMill);
    assert_eq!(form(&mut h).tool, "");
    form(&mut h).strategy = StrategyChoice::Drill;
    let program = crate::manufacture_window::program(&mut h.app);
    let doc = h.app.session.doc.clone();
    form(&mut h).tool_for_type(&doc, &program, false);
    h.frames(3);
    assert_eq!(form(&mut h).tool, "drill");
    crate::manufacture_window::close_form(&mut h.app);
    h.frames(3);
    assert_eq!(job(&h), ["other"]);

    // Saved with it: the job's from then on.
    start(&mut h, StrategyChoice::Face);
    assert_eq!(form(&mut h).tool, "other", "the job's own of the same kind first");
    h.app.run("cam.tool.remove", json!({"tool": "other"})).unwrap();
    crate::manufacture_window::close_form(&mut h.app);
    h.frames(3);
    start(&mut h, StrategyChoice::Face);
    let doc = h.app.session.doc.clone();
    let (command, params) = form(&mut h).command(&doc).unwrap();
    h.app.run(command, params).unwrap();
    crate::manufacture_window::close_form(&mut h.app);
    h.frames(3);
    assert_eq!(job(&h), ["mill"]);
}

/// With no machine in the setup nothing is taken from a library, and a tool picked before the
/// libraries came in stays.
#[test]
fn nothing_is_taken_without_a_machine_or_over_a_picked_tool() {
    let folder = Folder::new("none");
    let mut h = folder.window(json!({}));
    start(&mut h, StrategyChoice::Contour);
    assert_eq!(on(&mut h), " of ");

    let mut h = folder.window(json!({"machine": "haas-umc-500"}));
    h.app.run("cam.tools.add", json!({"tools": [tool("ball", 3, "ball_end_mill")]})).unwrap();
    let program = crate::manufacture_window::program(&mut h.app);
    let mut new = crate::manufacture_window::new_operation_form(&mut h.app, &program, Some(StrategyChoice::Contour)).unwrap();
    assert_eq!(new.tool, "ball", "all the job has");
    new.tool_to_start = false;
    crate::manufacture_window::open(&mut h.app);
    crate::manufacture_open_forms::open(h.app.manufacture.as_mut().unwrap(), Form::Operation(Box::new(new)));
    h.frames(30);
    assert_eq!(on(&mut h), "ball of ball");
}

/// The first form after the app starts is open before the shop's folder is found: it is on the job's
/// own tool until then, and on the machine's after, unless the person typed beside the first.
#[test]
fn the_first_toolpath_after_the_start_waits_for_the_shops_folder() {
    let folder = Folder::new("first");
    for typed in [false, true] {
        let mut h = folder.window(json!({"machine": "haas-umc-500"}));
        h.app.run("cam.tools.add", json!({"tools": [tool("ball", 3, "ball_end_mill")]})).unwrap();
        let there = std::mem::take(&mut h.app.preferences.cam_tool_library);
        let looked = crate::manufacture_tool_shelf::tests::still_looking(&h.ctx);
        let program = crate::manufacture_window::program(&mut h.app);
        let new = crate::manufacture_window::new_operation_form(&mut h.app, &program, Some(StrategyChoice::Contour)).unwrap();
        crate::manufacture_window::open(&mut h.app);
        crate::manufacture_open_forms::open(h.app.manufacture.as_mut().unwrap(), Form::Operation(Box::new(new)));
        h.frames(5);
        assert_eq!(on(&mut h), "ball of ball", "the shop's tools aren't known yet");
        assert!(form(&mut h).tool_to_start);
        if typed {
            form(&mut h).mine.type_in(crate::manufacture_my_defaults::Field::Stepdown);
            h.frames(2);
        }
        looked.set(true).unwrap();
        h.app.preferences.cam_tool_library = there;
        for _ in 0..500 {
            h.frames(1);
            if !form(&mut h).library.tools.is_empty() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        h.frames(5);
        assert_eq!(on(&mut h), if typed { "ball of ball" } else { "mill of ball, mill" });
        assert!(!form(&mut h).tool_to_start);
    }
}

/// Press the pencil of tool `id` in the open form's Tool list.
fn pencil(h: &mut Harness, id: &str) {
    let press = |h: &mut Harness, at: egui::Pos2| {
        let button = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        h.frame_with(vec![egui::Event::PointerMoved(at)]);
        h.frame_with(vec![button(true)]);
        h.frame_with(vec![button(false)]);
        h.frames(4);
    };
    solidcraft_ui_registry::clear_handles();
    h.frames(2);
    let list = solidcraft_ui_registry::rect_of("cam:op-tool").expect("the Tool row");
    press(h, list.center());
    let at = solidcraft_ui_registry::rect_of(&format!("cam:op-tool-edit:{id}")).unwrap_or_else(|| panic!("a pencil on {id}"));
    press(h, at.center());
}

/// A pencil in the Tool list: the shop's tool joins the job, the toolpath takes it, and its own form
/// opens. Saved there, the panel is gone again and the boxes the tool filled follow it, while one
/// the person typed in stays.
#[test]
fn a_pencil_edits_the_tool_and_goes_back_to_the_toolpath() {
    let folder = Folder::new("pencil");
    let mut h = folder.window(json!({"machine": "haas-umc-500"}));
    start(&mut h, StrategyChoice::Contour);
    assert_eq!(on(&mut h), "mill of mill");
    pencil(&mut h, "drill");
    assert_eq!(form(&mut h).tool, "drill");
    assert!(job(&h).contains(&"drill".to_string()), "{:?}", job(&h));
    let editing = |h: &Harness| h.app.manufacture_tools.as_ref().and_then(|w| w.form.as_ref()).and_then(|f| f.editing.clone());
    assert_eq!(editing(&h).as_deref(), Some("drill"));
    assert!(crate::manufacture_tools::panel_open(&h.app));
    // Canceled: back, and nothing else.
    h.app.manufacture_tools.as_mut().unwrap().form = None;
    h.frames(3);
    assert!(!crate::manufacture_tools::panel_open(&h.app));

    pencil(&mut h, "mill");
    assert_eq!(form(&mut h).tool, "mill");
    assert_eq!(editing(&h).as_deref(), Some("mill"));
    form(&mut h).stepdown = "1".into();
    let (stepover, wider) = (form(&mut h).stepover.clone(), h.app.session.doc.manufacture.tool("mill").cloned().unwrap());
    let mut wider = serde_json::to_value(wider).unwrap();
    wider["diameter"] = json!(25.4);
    h.app.run("cam.tools.add", json!({"tools": [wider]})).unwrap();
    h.app.manufacture_tools.as_mut().unwrap().form = None;
    h.frames(3);
    assert!(!crate::manufacture_tools::panel_open(&h.app));
    assert_eq!(form(&mut h).stepdown, "1");
    let mm = |h: &mut Harness, text: &str| {
        let doc = h.app.session.doc.clone();
        form(h).eval(&doc, text, solidcraft_engine::doc::expr::Kind::Length).unwrap()
    };
    let now = form(&mut h).stepover.clone();
    let (was, now) = (mm(&mut h, &stepover), mm(&mut h, &now));
    assert!((now - 2.0 * was).abs() < 1e-3, "{was} then {now}");
}
