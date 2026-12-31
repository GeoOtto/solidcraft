use super::*;

fn answer() -> Value {
    json!({
        "material_group": "Aluminum",
        "surface_speed": 304.8,
        "feed_per_rev": 0.3048,
        "values": [
            {"field": "spindle_rpm", "value": 7640.0, "from": {"kind": "shop_row", "row": "a row"},
                "why": {"tool_kind": "end mill", "diameter": 12.7, "material": "Aluminum", "parts": 38}},
            {"field": "cutting_feed", "value": 2328.0, "from": {"kind": "nearest_diameter", "row": "a row", "row_diameter": 9.525}, "why": {"diameter": 9.525}},
            {"field": "plunge_feed", "value": 500.0, "from": {"kind": "built_in", "why": "no row"}},
            {"field": "stepdown", "value": -1.0, "from": {"kind": "shop_row", "row": "a row"}},
            {"field": "stepover", "value": 5.0, "from": {"kind": "somewhere_new"}},
        ]
    })
}

#[test]
fn only_values_the_form_can_vouch_for_are_read() {
    let f = ShopFeeds::read(&answer());
    assert_eq!(f.value(ShopField::Rpm).map(|v| (v.value, v.from)), Some((7640.0, Source::ShopTable)));
    assert_eq!(f.value(ShopField::CuttingFeed).map(|v| v.from), Some(Source::NearestSize));
    assert_eq!(f.value(ShopField::PlungeFeed).map(|v| v.from), Some(Source::BuiltIn));
    assert_eq!(f.value(ShopField::Stepdown), None, "a negative stepdown is not a value");
    assert_eq!(f.value(ShopField::Stepover), None, "a source this build doesn't know");
    for odd in [json!(null), json!([]), json!({"values": 3}), json!({"values": [{"field": "spindle_rpm", "value": "x", "from": 1}, 4]})] {
        assert_eq!(ShopFeeds::read(&odd), ShopFeeds::default());
    }
}

#[test]
fn the_hover_names_the_source_size_material_and_parts() {
    crate::i18n::install();
    let doc = Document { units: "in".into(), ..Default::default() };
    let f = ShopFeeds::read(&answer());
    let why = |field| why_text(&doc, f.value(field).unwrap());
    let table = why(ShopField::Rpm);
    assert!(table.starts_with("From the shop table\n"), "{table}");
    assert!(table.contains("0.5 in · Aluminum"), "{table}");
    assert!(table.ends_with("Parts it came from: 38"), "{table}");
    assert!(why(ShopField::CuttingFeed).contains("0.375 in"));
    assert_eq!(why(ShopField::PlungeFeed), "Built-in starting value\nThe shop has no numbers for this");
    let listed = json!({"values": [{"field": "spindle_rpm", "value": 900.0, "from": {"kind": "materials_file", "material": "304 Stainless"}}]});
    let v = ShopFeeds::read(&listed).value(ShopField::Rpm).cloned().unwrap();
    assert_eq!(why_text(&doc, &v), "From the shop's materials file, for this material and tool\n304 Stainless");
}

/// A row's speed held for a high-speed steel tool says so in the speed's hover, and a tool whose
/// record is blank says that.
#[test]
fn a_speed_held_for_a_slower_tool_says_so_in_its_hover() {
    let doc = Document::default();
    for (held, words) in [
        (json!("hss"), "Slowed to a high-speed steel tool's speed"),
        (json!("cobalt"), "Slowed to a cobalt tool's speed"),
        (json!("not_known"), "no speed is known here"),
        (json!("not_said"), "The tool's material isn't filled in"),
        (json!(null), ""),
    ] {
        let why = json!({"tool_kind": "drill", "diameter": 12.7, "material": "Steel", "held": held});
        let answer = json!({"values": [{"field": "spindle_rpm", "value": 900.0, "from": {"kind": "shop_row", "row": "r"}, "why": why}]});
        let text = why_text(&doc, ShopFeeds::read(&answer).value(ShopField::Rpm).unwrap());
        assert!(text.contains(words), "{text}");
        assert_eq!(text.lines().count(), if words.is_empty() { 2 } else { 3 }, "{text}");
    }
}

/// A job with one setup, its first tool, and what to ask for them.
fn app_with(tool: Value) -> (SolveApp, String, Tool) {
    let mut s = Session::default();
    s.execute("solid.box", &json!({"length": 40, "width": 30, "height": 20, "body_name": "Part"})).unwrap();
    s.execute("cam.tools.add", &json!({"tools": [tool]})).unwrap();
    let setup = s.execute("cam.setup.create", &json!({"stock_around": {"side": 2.0, "top": 1.0, "bottom": 0.0}})).unwrap();
    s.execute("cam.setup.update", &json!({"setup": setup["setup"], "material_text": "Aluminum 6061-T6"})).unwrap();
    let tool = s.doc.manufacture.tools[0].clone();
    (SolveApp::new(s, crate::Services::default()), setup["setup"].as_str().unwrap().to_string(), tool)
}

fn mill() -> Value {
    json!({"id": "half", "number": 1, "length_offset": 1, "diameter_offset": 1, "description": "", "kind": "flat_end_mill",
        "diameter": 12.7, "corner_radius": 0.0,
        "flute_length": 25.4, "shoulder_length": 25.4, "body_length": 50.8, "overall_length": 76.2, "shaft_diameter": 12.7, "flutes": 3, "material": "carbide", "coolant": "flood"})
}

fn table() -> Value {
    json!({"format": "solidcraft-shop-feeds", "version": 1, "rows": [
        {"group": "Aluminum", "band": "as supplied", "tool": "end mill", "cut": "adaptive", "size_in": 0.5, "sfm": 1000,
            "chip": 0.004, "chip_is": "ipt", "woc_x_dia": 0.2, "doc_x_dia": 1.0, "parts": 12}]})
}

fn gone(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("solidcraft-ui-feeds-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

/// No folder and a folder that is gone both give a speed (George, 2026-12-23: nothing blank), each
/// with its own reason, and never call it the shop table's.
#[test]
fn without_the_shops_folder_the_values_are_built_in_and_say_why() {
    crate::i18n::install();
    let (mut app, setup, tool) = app_with(mill());
    for (folder, why, away) in [
        (String::new(), "No tool library folder is set", false),
        (gone("none").to_string_lossy().into_owned(), "The shop's folder can't be reached", true),
    ] {
        app.preferences.cam_tool_library = folder;
        let mut held = Held::default();
        assert!(read_once(&app, None, &mut held, &setup, Some("adaptive2d"), &tool));
        assert!(!read_once(&app, None, &mut held, &setup, Some("adaptive2d"), &tool), "asked once, not every frame");
        let rpm = held.answer().unwrap().value(ShopField::Rpm).unwrap();
        assert_eq!(rpm.from, Source::BuiltIn);
        assert_eq!(why_text(&app.session.doc, rpm), format!("Built-in starting value\n{why}"));
        assert_eq!(held.unreachable(), away);
    }
}

/// A drive that hangs: after a few seconds the form fills without it, a changed tool gets its own
/// numbers with no second thread, and what the drive says at last is taken.
#[test]
fn a_folder_that_hangs_is_filled_in_without_it() {
    let (mut app, setup, tool) = app_with(mill());
    let dir = gone("hangs");
    app.preferences.cam_tool_library = dir.to_string_lossy().into_owned();
    let ctx = egui::Context::default();
    let mut held = Held::default();
    let asked = |tool: &Tool| Asked {
        folder: dir.to_string_lossy().into_owned(),
        setup: setup.clone(),
        material: [None, Some("Aluminum 6061-T6".into()), None],
        strategy: Some("adaptive2d"),
        tool: sized(tool),
    };
    let slot = Arc::new(OnceLock::new());
    let wait = |held: &mut Held, since| held.waiting = Some(Waiting { asked: asked(&tool), slot: Arc::clone(&slot), since });
    let ask = |held: &mut Held, tool: &Tool| read_once(&app, Some(&ctx), held, &setup, Some("adaptive2d"), tool);
    wait(&mut held, web_time::Instant::now());
    assert!(!ask(&mut held, &tool) && held.answer().is_none(), "it waits a little");
    let long_ago = web_time::Instant::now().checked_sub(GIVE_UP * 2).unwrap();
    wait(&mut held, long_ago);
    assert!(ask(&mut held, &tool) && held.unreachable());
    let rpm = |held: &Held| held.answer().unwrap().value(ShopField::Rpm).unwrap().value;
    let first = rpm(&held);
    let small = Tool { diameter: 6.35, ..tool.clone() };
    assert!(ask(&mut held, &small));
    assert!(rpm(&held) > first, "the smaller tool turns faster");
    assert!(!ask(&mut held, &small));
    assert!(held.waiting.as_ref().is_some_and(|w| Arc::ptr_eq(&w.slot, &slot)), "still the one question");
    assert!(ask(&mut held, &tool));

    let back = json!({"folder": "read", "values": [{"field": "spindle_rpm", "value": 7640.0, "from": {"kind": "shop_row"}}]});
    slot.set(Some(ShopFeeds::read(&back))).unwrap();
    assert!(ask(&mut held, &tool) && held.came_back() && !held.unreachable());
    assert_eq!(rpm(&held), 7640.0);
}

/// The folder is back while the form is open: a box still at a built-in value takes the shop's and
/// its mark; one typed in stays.
#[test]
fn a_folder_that_comes_back_fills_only_what_was_built_in() {
    use crate::manufacture_operation_form::{OperationForm, StrategyChoice, read_shop_feeds};
    let (mut app, setup, _) = app_with(mill());
    let dir = gone("back");
    app.preferences.cam_tool_library = dir.to_string_lossy().into_owned();
    let program = app.run("cam.program", json!({})).unwrap()["program"].clone();
    let mut form = OperationForm::new(&app.session.doc, &program, &setup, StrategyChoice::Adaptive);
    read_shop_feeds(&app, None, &mut form);
    let (stood_in, feed) = (form.spindle_rpm.clone(), form.cutting_feed.clone());
    assert!(form.shop_feeds.unreachable() && !stood_in.is_empty() && !feed.is_empty());
    form.plunge_feed = "123".into();
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("shop-feeds.json"), table().to_string()).unwrap();
    read_shop_feeds(&app, None, &mut form);
    assert_eq!(form.spindle_rpm, stood_in, "not looked at every frame");
    std::thread::sleep(std::time::Duration::from_millis(2100));
    form.shop_feeds.tried = web_time::Instant::now().checked_sub(TRY_AGAIN * 2);
    read_shop_feeds(&app, None, &mut form);
    // 1000 SFM on a .500 cutter.
    assert_eq!(form.spindle_rpm, "7639");
    assert_eq!(form.shop_feeds.answer().unwrap().value(ShopField::Rpm).unwrap().from, Source::ShopTable);
    assert_ne!(form.cutting_feed, feed);
    assert_eq!(form.plunge_feed, "123");
    std::fs::remove_dir_all(&dir).ok();
}

/// Over values shown while the folder was away, only the app's own give way to the shop's: the
/// tool's own speeds stay.
#[test]
fn the_tools_own_speeds_stay_when_the_folder_comes_back() {
    let read = |kind: &str| ShopFeeds::read(&json!({"values": [{"field": "spindle_rpm", "value": 5.0, "from": {"kind": kind}}]}));
    let held = |kind: &str| Held { before: Some(read(kind)), answer: Some(read("shop_row")), ..Default::default() };
    assert!(held("built_in").may_fill(ShopField::Rpm) && !held("tool_preset").may_fill(ShopField::Rpm));
    assert!(Held { answer: Some(read("shop_row")), ..Default::default() }.may_fill(ShopField::Rpm));
}

/// A tap with the folder gone still feeds its pitch, and a saved toolpath opened then is unchanged.
#[test]
fn with_the_folder_gone_a_tap_feeds_its_pitch_and_a_saved_toolpath_is_unchanged() {
    use crate::manufacture_operation_form::{OperationForm, StrategyChoice, read_shop_feeds};
    let mut tap = mill();
    (tap["kind"], tap["thread_pitch"]) = (json!("tap"), json!(1.27));
    let (mut app, setup, tool) = app_with(tap);
    app.preferences.cam_tool_library = gone("tap").to_string_lossy().into_owned();
    let mut held = Held::default();
    read_once(&app, None, &mut held, &setup, Some("drill"), &tool);
    let a = held.answer().unwrap();
    let [rpm, feed] = [ShopField::Rpm, ShopField::CuttingFeed].map(|f| a.value(f).unwrap().value);
    assert!((feed / rpm - 1.27).abs() < 1e-9, "{feed} at {rpm}");

    let (mut app, setup, _) = app_with(mill());
    app.preferences.cam_tool_library = gone("saved").to_string_lossy().into_owned();
    let program = app.run("cam.program", json!({})).unwrap()["program"].clone();
    let mut form = OperationForm::new(&app.session.doc, &program, &setup, StrategyChoice::Face);
    // OK saves the numbers shown, marked as built in, and doesn't look at the drive for them.
    read_shop_feeds(&app, None, &mut form);
    let rpm = form.shop_feeds.answer().unwrap().value(ShopField::Rpm).unwrap().value;
    let (id, params) = form.save_command(&app.session.doc).unwrap();
    assert_eq!(params["feeds_folder_away"], true);
    app.run(id, params).unwrap();
    let kept = &app.session.doc.manufacture.setups[0].operations[0];
    assert!((kept.spindle_rpm - rpm).abs() < 1e-9 && kept.feeds_filled.len() >= 3, "{kept:?}");
    use solidcraft_engine::doc::manufacture::model::FeedFrom;
    // The speed and the feed stand in for the shop's; a mill's plunge says it is half the feed.
    let why: Vec<&str> =
        kept.feeds_filled.iter().filter_map(|f| if let FeedFrom::BuiltIn { why } = &f.from { Some(why.as_str()) } else { None }).collect();
    assert_eq!(why.len(), kept.feeds_filled.len(), "all built in: {:?}", kept.feeds_filled);
    assert_eq!(why.iter().filter(|w| w.contains("can't be reached")).count(), 2, "{why:?}");

    (form.spindle_rpm, form.cutting_feed, form.plunge_feed) = ("4321".into(), "1234".into(), "321".into());
    let (id, params) = form.save_command(&app.session.doc).unwrap();
    let op = app.run(id, params).unwrap()["operation"].as_str().unwrap().to_string();
    let program = app.run("cam.program", json!({})).unwrap()["program"].clone();
    let mut saved = OperationForm::edit(&app.session.doc, &program, &op).unwrap();
    read_shop_feeds(&app, None, &mut saved);
    assert!(saved.shop_feeds.unreachable());
    assert_eq!((saved.spindle_rpm.as_str(), saved.cutting_feed.as_str(), saved.plunge_feed.as_str()), ("4321", "1234", "321"));
}

/// The setup form's Save asks beside the window whether the folder is there: gone, hanging and not
/// answered yet are all "away", and it is asked again later.
#[test]
fn whether_the_folder_can_be_reached_is_asked_beside_the_window() {
    let ctx = egui::Context::default();
    let dir = gone("reach");
    let folder = dir.to_string_lossy().into_owned();
    let wait = |r: &mut Reach| {
        for _ in 0..200 {
            if r.waiting.as_ref().is_none_or(|w| w.get().is_some()) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        r.away(Some(&ctx), &folder)
    };
    let mut r = Reach::default();
    r.away(Some(&ctx), &folder);
    assert!(wait(&mut r), "not there");
    std::fs::create_dir_all(&dir).unwrap();
    assert!(r.away(Some(&ctx), &folder), "not asked every frame");
    r.asked = web_time::Instant::now().checked_sub(TRY_AGAIN * 2);
    r.away(Some(&ctx), &folder);
    assert!(!wait(&mut r), "back");
    // A question that hangs: the last answer stands a little, then it counts as away.
    r.waiting = Some(Arc::new(OnceLock::new()));
    r.asked = Some(web_time::Instant::now());
    assert!(!r.away(Some(&ctx), &folder));
    r.asked = web_time::Instant::now().checked_sub(GIVE_UP * 2);
    assert!(r.away(Some(&ctx), &folder));
    std::fs::remove_dir_all(&dir).ok();
}
