use super::*;

/// An empty folder of its own; removed when dropped.
struct Folder(std::path::PathBuf);

impl Folder {
    fn path(&self) -> &std::path::Path {
        &self.0
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn folder(name: &str) -> Folder {
    let root = solidcraft_engine::io::vfs::temp_dir().join(format!("sc-shop-defaults-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    Folder(root)
}

/// With no library folder the page shows the built-in values, read only, and says where to
/// choose the folder.
#[test]
fn with_no_folder_the_page_shows_the_built_ins_and_says_so() {
    let mut h = crate::scenario::Harness::new();
    h.app.home.open = false;
    h.app.preferences.default_units = "in".into();
    open_at(&mut h.app, PAGE_MANUFACTURE);
    h.frames(4);
    for key in
        ["cam_clearance_above", "cam_tool_library", "cam_shop_site", "cam_rigid_tap", "cam_heavy_bite", "cam_engrave_feed", "cam_defaults_save"]
    {
        assert!(crate::scenario::rect_of(&format!("prefs:{key}")).is_some(), "{key} is drawn");
    }
    assert!(h.widget("Clearance above the highest point").is_some());
    assert_eq!(h.app.prefs_window.cam_defaults.edit, ShopDefaults::default());
}

/// The page reads the shop's file, Save writes it for every PC, and Restore Defaults puts the
/// built-in values in the copy being edited.
#[test]
fn the_page_reads_and_saves_the_shops_file() {
    let dir = folder("save");
    let mut app = SolveApp::new(Default::default(), Default::default());
    app.preferences.cam_tool_library = dir.path().to_string_lossy().into_owned();
    refresh(&mut app);
    assert_eq!(app.prefs_window.cam_defaults.sha256, None);
    app.prefs_window.cam_defaults.edit.clearance_above = 25.4;
    save(&mut app);
    assert_eq!(app.prefs_window.cam_defaults.error, None);
    assert!(dir.path().join("shop-defaults.json").is_file());
    assert_eq!(app.prefs_window.cam_defaults.saved.clearance_above, 25.4);
    // Another PC reads the same values.
    let mut other = SolveApp::new(Default::default(), Default::default());
    other.preferences.cam_tool_library = app.preferences.cam_tool_library.clone();
    refresh(&mut other);
    assert_eq!(other.prefs_window.cam_defaults.saved.clearance_above, 25.4);
    defaults(&mut app, PAGE_MANUFACTURE);
    assert_eq!(app.prefs_window.cam_defaults.edit, ShopDefaults::default());
    assert_eq!(app.preferences.cam_tool_library, dir.path().to_string_lossy(), "the folder is kept");
}

/// The drill cart is one of the folder's libraries; one that is gone from the folder stays named
/// until another is picked.
#[test]
fn the_drill_cart_is_picked_from_the_folders_libraries() {
    let dir = folder("cart");
    let file = serde_json::json!({"format": "solidcraft-tool-library/1", "name": "Drill Cart", "source": null, "tools": []});
    std::fs::write(dir.path().join("Drill Cart.json"), file.to_string()).unwrap();
    let mut h = crate::scenario::Harness::new();
    h.app.home.open = false;
    h.app.preferences.cam_tool_library = dir.path().to_string_lossy().into_owned();
    open_at(&mut h.app, PAGE_MANUFACTURE);
    h.frames(4);
    assert_eq!(h.app.prefs_window.cam_defaults.libraries, ["Drill Cart"]);
    assert_eq!(h.app.prefs_window.cam_defaults.edit.drill_cart, "", "none to start");
    assert!(crate::scenario::rect_of("prefs:cam_drill_cart").is_some());
    for cart in ["Drill Cart", "Old Cart"] {
        h.app.prefs_window.cam_defaults.edit.drill_cart = cart.into();
        h.frames(3);
        assert_eq!(h.app.prefs_window.cam_defaults.edit.drill_cart, cart, "drawing the row keeps it");
        save(&mut h.app);
        assert_eq!((h.app.prefs_window.cam_defaults.error.clone(), h.app.prefs_window.cam_defaults.saved.drill_cart.as_str()), (None, cart));
    }
}

/// A bad value in the file is named on the page and reads as the built-in value.
#[test]
fn a_bad_value_in_the_file_is_named_and_never_used() {
    let dir = folder("bad");
    std::fs::write(dir.path().join("shop-defaults.json"), r#"{"format": "solidcraft-shop-defaults/1", "clearance_above": 0}"#).unwrap();
    let mut app = SolveApp::new(Default::default(), Default::default());
    app.preferences.cam_tool_library = dir.path().to_string_lossy().into_owned();
    refresh(&mut app);
    let page = &app.prefs_window.cam_defaults;
    assert_eq!(page.edit.clearance_above, ShopDefaults::default().clearance_above);
    assert!(page.bad.iter().any(|b| b.starts_with("clearance_above")), "{:?}", page.bad);
}

/// The folder box reads the file once the typing ends, not on every key (Bench Ben, on #416),
/// and a shop unit other than inches shows in that unit.
#[test]
fn the_file_is_read_once_the_folder_typing_ends() {
    let dir = folder("typing");
    let mut app = SolveApp::new(Default::default(), Default::default());
    app.prefs_window.cam_defaults.typing = true;
    app.preferences.cam_tool_library = dir.path().to_string_lossy().into_owned();
    refresh(&mut app);
    assert_eq!(app.prefs_window.cam_defaults.read_from, None, "not read while typing");
    app.prefs_window.cam_defaults.typing = false;
    refresh(&mut app);
    assert_eq!(app.prefs_window.cam_defaults.read_from.as_deref(), Some(app.preferences.cam_tool_library.as_str()));
    for (units, want) in [("in", ("in", 25.4)), ("cm", ("cm", 10.0)), ("ft", ("ft", 304.8)), ("mm", ("mm", 1.0)), ("parsec", ("mm", 1.0))] {
        app.preferences.default_units = units.into();
        assert_eq!(unit(&app), want, "{units}");
    }
}

/// After another PC saved, Save is refused; reading again takes the other PC's values. A file
/// that can't be read is named and a save writes a good one over it (Verify Vera, on #416).
#[test]
fn a_refused_save_reads_again_and_a_broken_file_is_saved_over() {
    let dir = folder("again");
    let mut app = SolveApp::new(Default::default(), Default::default());
    app.preferences.cam_tool_library = dir.path().to_string_lossy().into_owned();
    refresh(&mut app);
    let mut other = SolveApp::new(Default::default(), Default::default());
    other.preferences.cam_tool_library = app.preferences.cam_tool_library.clone();
    refresh(&mut other);
    other.prefs_window.cam_defaults.edit.lead_radius = 2.0;
    save(&mut other);
    assert_eq!(other.prefs_window.cam_defaults.error, None);
    app.prefs_window.cam_defaults.edit.lead_radius = 3.0;
    save(&mut app);
    assert!(app.prefs_window.cam_defaults.error.as_deref().is_some_and(|e| e.contains("someone else")));
    // What the Read again button does.
    app.prefs_window.cam_defaults.read_from = None;
    refresh(&mut app);
    assert_eq!(app.prefs_window.cam_defaults.error, None);
    assert_eq!(app.prefs_window.cam_defaults.edit.lead_radius, 2.0);

    std::fs::write(dir.path().join("shop-defaults.json"), "not json").unwrap();
    app.prefs_window.cam_defaults.read_from = None;
    refresh(&mut app);
    assert!(app.prefs_window.cam_defaults.bad.iter().any(|b| b.starts_with("file")), "{:?}", app.prefs_window.cam_defaults.bad);
    app.prefs_window.cam_defaults.edit.lead_radius = 4.0;
    save(&mut app);
    assert_eq!(app.prefs_window.cam_defaults.error, None);
    assert_eq!(app.prefs_window.cam_defaults.saved.lead_radius, 4.0);
    assert!(app.prefs_window.cam_defaults.bad.is_empty());
}

/// Turn the wheel over the page until `target` is inside it.
fn reveal(h: &mut crate::scenario::Harness, target: &str) {
    for _ in 0..60 {
        let page = crate::scenario::rect_of("prefs:page_body").expect("the page").shrink(20.0);
        let at = crate::scenario::rect_of(target).unwrap_or_else(|| panic!("{target} is drawn"));
        if page.top() <= at.top() && at.bottom() <= page.bottom() {
            return;
        }
        let delta = if at.top() < page.top() { 80 } else { -80 };
        h.call("ui.scroll", serde_json::json!({"x": page.center().x, "y": page.center().y, "delta": delta}));
        h.frames(20);
    }
    panic!("{target} could not be scrolled into the page: {:?}", crate::scenario::rect_of(target));
}

/// The person's own defaults: listed by toolpath type, changed by typing, taken back one at a
/// time or all together, and put back.
#[test]
fn my_defaults_are_listed_changed_and_reset() {
    let press = |h: &mut crate::scenario::Harness, target: &str| {
        reveal(h, target);
        h.step(&serde_json::json!({"click": {"handle": target}})).unwrap_or_else(|e| panic!("{target}: {e}"));
        h.frames(3);
    };
    let mut h = crate::scenario::Harness::new();
    h.app.home.open = false;
    h.app.preferences.default_units = "in".into();
    let kept = my_defaults::Saved::from([
        ("pocket2d.stepover".to_string(), Amount::OfDiameter(0.45)),
        ("pocket2d.radial_stock".to_string(), Amount::Mm(0.254)),
        ("setup.tenon_height".to_string(), Amount::Mm(6.35)),
        ("later.box".to_string(), Amount::Mm(1.0)),
    ]);
    h.app.preferences.cam_my_defaults = kept.clone();
    open_at(&mut h.app, PAGE_MANUFACTURE);
    h.frames(4);
    assert!(crate::scenario::rect_of("prefs:cam_mine:later.box").is_none(), "an unknown one is not listed");
    // Drawing changes nothing.
    assert_eq!(h.app.preferences.cam_my_defaults, kept);
    reveal(&mut h, "prefs:cam_mine_reset:pocket2d.stepover");
    let page = crate::scenario::rect_of("prefs:page_body").expect("the page");
    let button = crate::scenario::rect_of("prefs:cam_mine_reset:pocket2d.stepover").expect("Reset");
    assert!(page.left() <= button.left() && button.right() <= page.right(), "Reset is on the page: {button:?} in {page:?}");
    press(&mut h, "prefs:cam_mine_reset:pocket2d.stepover");
    assert!(!h.app.preferences.cam_my_defaults.contains_key("pocket2d.stepover"));
    assert_eq!(h.app.preferences.cam_my_defaults.len(), 3, "only that one");
    press(&mut h, "prefs:cam_mine_reset_all");
    assert!(h.app.preferences.cam_my_defaults.is_empty());
    press(&mut h, "prefs:cam_mine_put_back");
    assert_eq!(h.app.preferences.cam_my_defaults.len(), 3);
}

/// What Manufacture calls one cut of a setup is the shop's choice (George, 2026-12-23): a
/// toolpath unless Preferences says operation, in the panel, the commands and every language that
/// has the words. Restore Defaults goes back to toolpath.
#[test]
fn a_cut_is_called_a_toolpath_or_an_operation_as_preferences_say() {
    let mut h = crate::scenario::Harness::new();
    h.app.home.open = false;
    h.frames(2);
    assert_eq!(tr!("cmd.cam.operation.create"), "New Toolpath");
    assert_eq!(solidcraft_ui_text::tr_by_id("ui.cam.operation_title"), "Toolpath");
    assert_eq!(solidcraft_ui_text::tr_command("cam.operation.delete", "Delete Toolpath"), "Delete Toolpath");
    open_at(&mut h.app, PAGE_MANUFACTURE);
    h.frames(4);
    assert!(crate::scenario::rect_of("prefs:cam_say_operation").is_some(), "the choice is on the page");
    h.app.preferences.cam_say_operation = true;
    h.frames(2);
    assert_eq!(tr!("cmd.cam.operation.create"), "New Operation");
    assert_eq!(solidcraft_ui_text::tr_by_id("ui.cam.operation_title"), "Operation");
    assert_eq!(tr!("prefs.manufacture.mine_every"), "Every operation");
    assert_eq!(solidcraft_ui_text::tr_command("cam.operation.delete", "Delete Toolpath"), "Delete Operation");
    assert_eq!(tr!("ui.cam.setup_line", name = "Setup 1", offset = "G54", count = "3"), "Setup 1 · G54 · 3 operations");
    // A language with the word its own way, and one with neither, which reads as English.
    {
        let _german = solidcraft_ui_text::scope("de");
        assert_eq!(tr!("ui.cam.setup_line", name = "A", offset = "G54", count = "3"), "A · G54 · 3 Operationen");
        let _french = solidcraft_ui_text::scope("fr");
        assert_eq!(tr!("cmd.cam.operation.create"), "New Operation");
    }
    defaults(&mut h.app, PAGE_MANUFACTURE);
    h.frames(2);
    assert_eq!(tr!("cmd.cam.operation.create"), "New Toolpath");
}

/// No Manufacture message says "operation" for a cut by default, and each that says it on request
/// says "toolpath" otherwise.
#[test]
fn manufacture_says_operation_only_when_asked() {
    let says = |text: &str| text.split(|c: char| !c.is_alphabetic()).any(|w| matches!(w.to_lowercase().as_str(), "operation" | "operations"));
    let the_setting = "prefs.manufacture.toolpath_word";
    let mut wrong = Vec::new();
    solidcraft_ui_text::each_english_message(|id, text| {
        let filled: String = text.split('{').map(|part| part.split_once('}').map_or(part, |(_, after)| after)).collect();
        if let Some(said) = id.strip_prefix("operation_word.") {
            if !says(&filled) || said.starts_with("operation_word.") {
                wrong.push(format!("{id}: {text}"));
            }
        } else if ["cmd.cam.", "help.cam.", "manufacture.", "prefs.manufacture.", "ui.cam.", "ui.cam_"].iter().any(|p| id.starts_with(p))
            && !id.starts_with(the_setting)
            && says(&filled)
        {
            wrong.push(format!("{id}: {text}"));
        }
    });
    assert!(wrong.is_empty(), "{wrong:#?}");
}
