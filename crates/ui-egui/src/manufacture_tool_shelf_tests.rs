use super::*;

/// One of the shop's machines, as a setup on it puts it in the job.
pub(crate) fn machine(id: &str) -> Machine {
    let mut s = solidcraft_engine::Session::default();
    s.execute("solid.box", &json!({"length": 40, "width": 30, "height": 20})).unwrap();
    s.execute("cam.setup.create", &json!({"machine": id})).unwrap();
    s.doc.manufacture.machines.iter().find(|m| m.id == id).cloned().unwrap()
}

/// The shop's own library names: each goes with its machine, the tools in it first.
#[test]
fn a_library_goes_with_the_machine_its_name_says() {
    let umc = machine("haas-umc-500");
    let ranks = ["500 - In Machine - 500", "500", "500 - Out Machine - 500", "750 - In Machine-750", "_VF2ss", "Library", "M Tools"]
        .map(|l| rank(l, Some(&umc)));
    assert_eq!(ranks, [0, 1, 2, OTHER, OTHER, OTHER, OTHER]);
    let of = |id: &str, library: &str| rank(library, Some(&machine(id))) != OTHER;
    assert!(of("haas-vf-2ss", "_VF2ss") && !of("haas-vf-2ss", "VF9"));
    // Two machines of one kind: each has its own letter's, both the one that says no letter.
    assert!(of("haas-vm-3-2013", "VM3-A") && !of("haas-vm-3-2013", "VM3-B"));
    assert!(of("haas-vm-3-2017", "VM3-B") && !of("haas-vm-3-2017", "VM3-A") && !of("haas-vm-3-2017", "VM6"));
    assert!(of("haas-vm-3-2013", "VM3") && of("haas-vm-3-2017", "VM3"));
    // Each library of the shop's is one machine's only.
    for library in ["500 - In Machine - 500", "750 - Out Machine - 750", "EZ16X - In Machine - 16X", "VM3-A", "VM3-B", "VM6", "VF9", "_VF2ss"] {
        let its: Vec<String> =
            solidcraft_engine::cmd::shop_machines().into_iter().filter(|m| rank(library, Some(m)) != OTHER).map(|m| m.id).collect();
        assert_eq!(its.len(), 1, "{library}: {its:?}");
    }
    assert!(of("mazak-vc-ez-16x", "EZ16X - Out Machine -16X"));
    assert!(of("haas-smm2", "Super Mini Mill 2 - Shear Hangers"));
    assert_eq!(rank("500", None), OTHER, "no machine yet: every library alike");
    let named = Machine { tool_library: Some("Library".into()), ..umc };
    assert_eq!(rank("Library", Some(&named)), 0, "the library a machine names itself comes first");
}

/// A tool from another machine's library goes under Other however well its shape suits the toolpath:
/// it stands in that machine. A library that names no machine, or a job with none picked, says nothing.
#[test]
fn a_tool_from_another_machines_library_does_not_suit_the_toolpath() {
    let umc = machine("haas-umc-500");
    assert!(elsewhere("750 - In Machine-750", Some(&umc)) && elsewhere("_VF2ss", Some(&umc)));
    assert!(!elsewhere("500 - In Machine - 500", Some(&umc)) && !elsewhere("M Tools", Some(&umc)));
    assert!(!elsewhere("_VF2ss", None));
    let vm3 = machine("haas-vm-3-2013");
    assert!(elsewhere("VM3-B", Some(&vm3)) && !elsewhere("VM3-A", Some(&vm3)));
}

/// The app as it is right after its start, while the shop's folder is looked for; the answer goes in
/// what this gives.
pub(crate) fn still_looking(ctx: &egui::Context) -> Arc<OnceLock<bool>> {
    let looked = Looked::default();
    ctx.data_mut(|d| d.insert_temp(looked_id(), Arc::clone(&looked)));
    looked
}

/// With no folder set, every frame of an open form asks whether the shop's drive has one. The
/// drive is looked at once, on a thread: a frame never waits for it, and later frames don't look.
#[test]
fn the_shops_drive_is_looked_at_once_and_no_frame_waits_for_it() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let ctx = egui::Context::default();
    let looks = Arc::new(AtomicUsize::new(0));
    let (answer, waits) = std::sync::mpsc::channel::<bool>();
    let count = Arc::clone(&looks);
    let first = shop_folder_there(&ctx, move || {
        count.fetch_add(1, Ordering::SeqCst);
        waits.recv().unwrap_or(false)
    });
    assert!(!first, "back at once, with the drive not answering");
    let frame = |ctx: &egui::Context, found: bool| {
        let count = Arc::clone(&looks);
        shop_folder_there(ctx, move || {
            count.fetch_add(1, Ordering::SeqCst);
            found
        })
    };
    let settles = |want: bool| {
        (0..500).any(|_| {
            std::thread::sleep(std::time::Duration::from_millis(2));
            frame(&ctx, true) == want
        })
    };
    look_again(&ctx);
    assert!((0..20).all(|_| !frame(&ctx, true)), "still waiting: no second look");
    answer.send(true).unwrap();
    assert!(settles(true), "found once the drive answers");
    look_again(&ctx);
    assert!(frame(&ctx, false));
    assert_eq!(looks.load(Ordering::SeqCst), 1);
}

/// A folder that wasn't there is looked for again when the Tools panel reads the libraries again.
#[test]
fn a_missing_shop_folder_is_looked_for_again_by_the_tools_panel() {
    let ctx = egui::Context::default();
    assert!(!shop_folder_there(&ctx, || false));
    let answered = |ctx: &egui::Context| ctx.data(|d| d.get_temp::<Looked>(looked_id())).is_some_and(|l| l.get().is_some());
    let wait = || {
        (0..500).any(|_| {
            answered(&ctx) || {
                std::thread::sleep(std::time::Duration::from_millis(2));
                false
            }
        })
    };
    assert!(wait());
    assert!(!shop_folder_there(&ctx, || true), "not by itself");
    look_again(&ctx);
    assert!(!shop_folder_there(&ctx, || true));
    assert!(wait());
    assert!(shop_folder_there(&ctx, || false));
}

fn shop_tool(id: &str, diameter: f64) -> Value {
    json!({
        "id": id, "number": 5, "length_offset": 5, "diameter_offset": 5, "kind": "flat_end_mill", "description": id, "diameter": diameter,
        "corner_radius": 0.0, "flute_length": 25.4, "shoulder_length": 25.4, "body_length": 38.1, "overall_length": 0.0,
        "shaft_diameter": diameter, "flutes": 3, "coolant": "flood"
    })
}

fn write_library(folder: &std::path::Path, tools: &[Value]) {
    let file = json!({"format": "solidcraft-tool-library/1", "name": "500", "source": null, "tools": tools});
    std::fs::write(folder.join("500.json"), file.to_string()).unwrap();
}

/// The libraries kept on this PC show first, then what the shared drive holds now; with the drive
/// gone they stay, and the panel says why nothing newer shows.
#[test]
fn the_libraries_kept_on_this_pc_show_before_the_shared_drive_answers() {
    let dir = std::env::temp_dir().join(format!("solidcraft-kept-libraries-{}", std::process::id()));
    let (shop, kept) = (dir.join("shop"), dir.join("kept.json"));
    std::fs::create_dir_all(&shop).unwrap();
    let write = |ids: &[&str]| write_library(&shop, &ids.iter().map(|id| shop_tool(id, 12.7)).collect::<Vec<_>>());
    let from = ReadFrom { folder: shop.to_string_lossy().to_string(), jobs: Vec::new(), design: None };
    let read = || {
        let mut first = None;
        let read = from.read(Some(&kept), false, |r| first = Some(tools_of(&r).len()));
        (first, tools_of(&read).len(), read.no_folder.is_some())
    };
    write(&["a"]);
    assert_eq!(read(), (None, 1, false), "nothing kept yet");
    write(&["a", "b"]);
    assert_eq!(read(), (Some(1), 2, false));
    std::fs::remove_dir_all(&shop).unwrap();
    assert_eq!(read(), (Some(2), 2, true), "away from the shop");
    let _ = std::fs::remove_dir_all(&dir);
}

/// While the kept copy shows, a tool changes on the shared drive and another is deleted. The form
/// and the panel go over to what the drive holds; one picked from the kept copy before that stays
/// in the job as it was picked, and the job's tool list says what became of it.
#[test]
fn a_tool_picked_from_the_kept_copy_says_when_its_library_has_moved_on() {
    let dir = std::env::temp_dir().join(format!("solidcraft-kept-moved-on-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut h = crate::scenario::Harness::new();
    h.app.home.open = false;
    h.app.preferences.cam_tool_library = dir.to_string_lossy().to_string();
    let ctx = h.ctx.clone();
    let from = place(&mut h.app, &ctx);
    let tools = json!([shop_tool("same", 12.7), shop_tool("changed", 12.7), shop_tool("deleted", 6.35)]);
    let library = Library { link: "500".into(), name: "500".into(), job: false, tools };
    let kept = Read { libraries: vec![library], ..Default::default() };
    ctx.data_mut(|d| d.insert_temp(last_id(), Last { from: from.clone(), read: Arc::new(kept), at: None }));
    write_library(&dir, &[shop_tool("same", 12.7), shop_tool("changed", 10.0)]);

    let ids = |shelf: &Shelf| shelf.tools.iter().map(|t| (t.tool.id.clone(), t.tool.diameter)).collect::<Vec<_>>();
    let mut shelf = Shelf::default();
    shelf.refresh(&mut h.app, &ctx);
    assert_eq!(ids(&shelf), [("same".into(), 12.7), ("changed".into(), 12.7), ("deleted".into(), 6.35)], "the kept copy, at once");
    let picked: Vec<Value> = shelf.tools.iter().map(|t| crate::manufacture_tool_picker::linked(&t.record, &t.library)).collect();
    for _ in 0..500 {
        shelf.refresh(&mut h.app, &ctx);
        if shelf.waiting.is_none() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert_eq!(ids(&shelf), [("same".into(), 12.7), ("changed".into(), 10.0)], "then what the shared drive holds");

    let tools: Vec<_> = picked.into_iter().map(|t| serde_json::from_value(t).unwrap()).collect();
    let state = crate::manufacture_tools::library_states(&from.folder, tools);
    assert_eq!(state.get("same").map(String::as_str), Some("same"));
    assert_eq!(state.get("changed").map(String::as_str), Some("master_changed"));
    assert_eq!(state.get("deleted").map(String::as_str), Some("master_gone"));
    let _ = std::fs::remove_dir_all(&dir);
}
