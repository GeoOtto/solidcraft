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
    assert!(of("haas-vm-3-2017", "VM3-A") && !of("haas-vm-3-2017", "VM6"));
    assert!(of("mazak-vc-ez-16x", "EZ16X - Out Machine -16X"));
    assert!(of("haas-smm2", "Super Mini Mill 2 - Shear Hangers"));
    assert_eq!(rank("500", None), OTHER, "no machine yet: every library alike");
    let named = Machine { tool_library: Some("Library".into()), ..umc };
    assert_eq!(rank("Library", Some(&named)), 0, "the library a machine names itself comes first");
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
