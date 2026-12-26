//! The one-page operation form: linked speeds, the type picker and the one-line checks.

use serde_json::{Value, json};
use solidcraft_engine::Session;

use super::*;
use crate::manufacture_operation_form::OperationForm;
use crate::scenario::Harness;
use crate::{Services, SolveApp};

/// An inch job with a 1/2" three flute end mill, a 1/4" drill and a 1/4-20 tap.
fn job() -> (SolveApp, String) {
    let mut app = SolveApp::new(Session::default(), Services::default());
    let mut run = |id: &str, params: Value| app.run(id, params.clone()).unwrap_or_else(|e| panic!("{id} {params}: {e}"));
    run("document.units", json!({"units": "in"}));
    run("solid.box", json!({"length": "4 in", "width": "3 in", "height": "1 in", "body_name": "Part"}));
    let setup = run("cam.setup.create", json!({}))["setup"].as_str().expect("a setup").to_string();
    let tool = |id: &str, number: u32, kind: &str, d: f64, flutes: u32, pitch: Option<f64>| {
        json!({
            "id": id, "number": number, "length_offset": number, "diameter_offset": number,
            "kind": kind, "description": id, "vendor": null, "product_id": null,
            "diameter": d, "corner_radius": 0.0, "tip_angle": if kind == "drill" { Some(118f64.to_radians()) } else { None },
            "flute_length": 25.4, "shoulder_length": 25.4, "body_length": 50.8, "overall_length": 76.2,
            "shaft_diameter": d, "flutes": flutes, "thread_pitch": pitch, "material": "carbide", "coolant": "flood",
            "holder": null, "presets": []
        })
    };
    run("cam.tools.add", json!({"tools": [tool("em", 1, "flat_end_mill", 12.7, 3, None)]}));
    run("cam.tools.add", json!({"tools": [tool("dr", 2, "drill", 6.35, 2, None)]}));
    run("cam.tools.add", json!({"tools": [tool("tap", 3, "tap", 6.35, 3, Some(1.27))]}));
    (app, setup)
}

fn form(app: &mut SolveApp, setup: &str, s: StrategyChoice, tool: &str) -> OperationForm {
    let program = app.run("cam.program", json!({})).expect("the program")["program"].clone();
    let mut form = OperationForm::new(&app.session.doc, &program, setup, s);
    form.tool = tool.into();
    form.links = SpeedLinks::default();
    form
}

fn near(text: &str, want: f64, by: f64) {
    let v: f64 = text.parse().unwrap_or_else(|_| panic!("a number: {text}"));
    assert!((v - want).abs() <= by, "{v}, not {want}");
}

#[test]
fn surface_speed_and_chip_load_follow_the_speed_and_feed_and_set_them_when_typed() {
    let (mut app, setup) = job();
    let mut f = form(&mut app, &setup, StrategyChoice::Face, "em");
    let doc = &app.session.doc;
    f.spindle_rpm = "5000".into();
    f.set_feed_text("60".into());
    link_speeds(doc, &mut f);
    // SFM = rpm x diameter x pi / 12; IPT = feed / (rpm x flutes).
    near(&f.links.surface, 654.5, 1.0);
    near(&f.links.chip, 0.004, 1e-9);
    let size = tool_size(doc, &f).expect("a sized tool");

    // SFM typed: the rpm follows it, and the box keeps what was typed.
    f.links.surface = "800".into();
    take_surface(doc, &mut f, size);
    near(&f.spindle_rpm, 6111.5, 1.0);
    link_speeds(doc, &mut f);
    assert_eq!(f.links.surface, "800");

    // Chip load typed: the feed follows, and follows the speed after that.
    f.links.chip = ".005".into();
    take_chip(doc, &mut f, size);
    near(f.feed_text(), 6112.0 * 3.0 * 0.005, 0.2);
    f.spindle_rpm = "4000".into();
    link_speeds(doc, &mut f);
    near(f.feed_text(), 60.0, 0.1);
    assert_eq!(f.links.chip, ".005");

    // A feed typed over lets the chip load go.
    f.set_feed_text("30".into());
    link_speeds(doc, &mut f);
    near(&f.links.chip, 0.0025, 1e-9);
    f.spindle_rpm = "8000".into();
    link_speeds(doc, &mut f);
    assert_eq!(f.feed_text(), "30");
}

#[test]
fn a_drills_chip_load_is_a_turn_and_sets_the_feed_down_the_hole() {
    let (mut app, setup) = job();
    let mut f = form(&mut app, &setup, StrategyChoice::Drill, "dr");
    let doc = &app.session.doc;
    let size = tool_size(doc, &f).expect("a sized tool");
    f.spindle_rpm = "3000".into();
    link_speeds(doc, &mut f);
    f.links.chip = ".004".into();
    take_chip(doc, &mut f, size);
    near(&f.plunge_feed, 12.0, 0.05);
}

/// The linked boxes take math like every other box (Vera, 2026-12-23).
#[test]
fn surface_speed_and_chip_load_take_math() {
    let (mut app, setup) = job();
    let mut f = form(&mut app, &setup, StrategyChoice::Face, "em");
    let doc = &app.session.doc;
    f.spindle_rpm = "5000".into();
    f.set_feed_text("60".into());
    link_speeds(doc, &mut f);
    let size = tool_size(doc, &f).expect("a sized tool");
    f.links.surface = "250*2".into();
    take_surface(doc, &mut f, size);
    near(&f.spindle_rpm, 3819.7, 1.0);
    f.links.chip = "1/64".into();
    take_chip(doc, &mut f, size);
    near(f.feed_text(), 3819.7 * 3.0 / 64.0, 0.2);
    link_speeds(doc, &mut f);
    assert_eq!((f.links.surface.as_str(), f.links.chip.as_str()), ("250*2", "1/64"), "the words typed stay");
}

/// Words that don't read are said while typed, and give way to the worked-out number when left.
#[test]
fn a_linked_box_that_does_not_read_is_said_then_put_back() {
    let (mut app, setup) = job();
    let mut f = form(&mut app, &setup, StrategyChoice::Face, "em");
    let doc = &app.session.doc;
    f.spindle_rpm = "5000".into();
    f.set_feed_text("60".into());
    f.plunge_feed = "20".into();
    link_speeds(doc, &mut f);
    assert!(f.command(doc).is_ok(), "{:?}", f.command(doc));
    f.links.surface = "fast".into();
    f.links.chip = String::new();
    settle(&mut f, 0, "Surface (SFM)", true, |t| number(doc, t, ValueKind::Unitless).is_some());
    settle(&mut f, 1, "Chip load (IPT)", true, |t| number(doc, t, ValueKind::Length).is_some());
    link_speeds(doc, &mut f);
    assert_eq!(f.links.surface, "fast");
    let why = f.command(doc).expect_err("not saved without it");
    assert!(why.contains("Surface (SFM)") && why.contains("fast"), "{why}");
    settle(&mut f, 0, "Surface (SFM)", false, |t| number(doc, t, ValueKind::Unitless).is_some());
    settle(&mut f, 1, "Chip load (IPT)", false, |t| number(doc, t, ValueKind::Length).is_some());
    link_speeds(doc, &mut f);
    near(&f.links.surface, 654.5, 1.0);
    near(&f.links.chip, 0.004, 1e-9);
    assert!(f.command(doc).is_ok());
}

/// Bad words left in a linked box don't stop Save once another tool takes the box away (Verify
/// Vera on #791): a tap's chip load is its pitch, to read only.
#[test]
fn a_linked_box_that_is_gone_does_not_stop_save() {
    let (mut app, setup) = job();
    let mut f = form(&mut app, &setup, StrategyChoice::Face, "em");
    let doc = &app.session.doc;
    f.spindle_rpm = "5000".into();
    f.set_feed_text("60".into());
    f.plunge_feed = "20".into();
    for tool in ["tap", "gone"] {
        f.links.unread = [Some(("Surface (SFM)", "fast".into())), Some(("Chip load (IPT)", "big".into()))];
        f.tool = tool.into();
        let ctx = egui::Context::default();
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            surface_row(doc, ui, &mut f);
            chip_row(doc, ui, &mut f);
        });
        out.textures_delta.clear();
        assert_eq!(f.links.unread, [None, None], "{tool}");
    }
}

/// A chip load typed before there is a speed waits for it.
#[test]
fn a_chip_load_typed_first_sets_the_feed_once_there_is_a_speed() {
    let (mut app, setup) = job();
    let mut f = form(&mut app, &setup, StrategyChoice::Face, "em");
    let doc = &app.session.doc;
    f.spindle_rpm.clear();
    f.set_feed_text(String::new());
    link_speeds(doc, &mut f);
    let size = tool_size(doc, &f).expect("a sized tool");
    f.links.chip = ".005".into();
    take_chip(doc, &mut f, size);
    link_speeds(doc, &mut f);
    // Typed a figure at a time, one of them not a number.
    for rpm in ["4", "4*", "4*1", "4*1000"] {
        f.spindle_rpm = rpm.into();
        link_speeds(doc, &mut f);
    }
    near(f.feed_text(), 60.0, 0.1);
    assert_eq!(f.links.chip, ".005");
}

#[test]
fn a_small_chip_load_shows_one_more_figure() {
    assert_eq!([0.00015, 0.00096, 0.0012, 0.005].map(shown_chip), ["0.00015", "0.00096", "0.0012", "0.005"]);
}

/// A drill shows one feed; with nothing in the cutting feed it can't show, it still saves
/// (Vera, 2026-12-23).
#[test]
fn a_new_drill_with_no_preset_saves_and_its_unseen_feed_stays_out_of_a_mill() {
    let (mut app, setup) = job();
    let mut f = form(&mut app, &setup, StrategyChoice::Drill, "dr");
    f.geometry = vec!["Part::anything".into()];
    f.spindle_rpm = "3000".into();
    f.plunge_feed = "12".into();
    f.cutting_feed.clear();
    let (id, params) = f.command(&app.session.doc).expect("a drill with one feed");
    assert_eq!(params["cutting_feed"], params["plunge_feed"]);
    let saved = app.run(id, params).expect("saved")["operation"].as_str().expect("its id").to_string();

    let program = app.run("cam.program", json!({})).expect("the program")["program"].clone();
    let mut f = OperationForm::edit(&app.session.doc, &program, &saved).expect("its form");
    let doc = &app.session.doc;
    f.switch_strategy(doc, doc.manufacture.tool("em"), StrategyChoice::Contour);
    assert_eq!(f.cutting_feed, "", "the drill's feed was never on the page");

    // One typed on a mill comes back with it.
    f.cutting_feed = "40".into();
    f.switch_strategy(doc, None, StrategyChoice::Drill);
    f.switch_strategy(doc, None, StrategyChoice::Contour);
    assert_eq!(f.cutting_feed, "40");
}

#[test]
fn half_typed_or_bad_numbers_leave_the_speed_and_feed_alone() {
    let (mut app, setup) = job();
    let mut f = form(&mut app, &setup, StrategyChoice::Face, "em");
    let doc = &app.session.doc;
    f.spindle_rpm = "5000".into();
    f.set_feed_text("60".into());
    link_speeds(doc, &mut f);
    let size = tool_size(doc, &f).expect("a sized tool");
    for bad in ["", ".", "0", "-3", "abc", "inf", "NaN"] {
        f.links.surface = bad.into();
        take_surface(doc, &mut f, size);
        f.links.chip = bad.into();
        take_chip(doc, &mut f, size);
        assert_eq!((f.spindle_rpm.as_str(), f.feed_text()), ("5000", "60"), "{bad}");
    }
    // No tool: nothing to work from.
    f.tool = "gone".into();
    link_speeds(doc, &mut f);
    assert_eq!(f.links, SpeedLinks::default());
}

/// The page says what nobody typed and what sets it; a typed box is left out of the line.
#[test]
fn boxes_that_work_themselves_out_say_what_from() {
    let (mut app, setup) = job();
    let mut f = form(&mut app, &setup, StrategyChoice::Contour, "em");
    let doc = &app.session.doc;
    f.top = "1".into();
    f.filled.top = Some("1".into());
    f.bottom = "0".into();
    f.filled.bottom = Some("0".into());
    f.drive_defaults(doc);
    let said = follows(doc, &f);
    assert!(said.contains(tr!("ui.cam_op_top")) && said.contains(tr!("ui.cam_op_bottom")) && said.contains(tr!("ui.cam_op_stepdown")), "{said}");
    f.top = "0.9".into();
    let said = follows(doc, &f);
    assert!(!said.contains(tr!("ui.cam_op_top")) && said.contains(tr!("ui.cam_op_bottom")), "{said}");
}

#[test]
fn every_type_is_in_the_picker_once_with_its_own_picture_and_found_by_shop_names() {
    let shown: Vec<StrategyChoice> = groups().iter().flat_map(|(_, _, s)| s.iter().copied()).collect();
    assert_eq!(shown.len(), StrategyChoice::ALL.len());
    for &s in StrategyChoice::ALL {
        assert_eq!(shown.iter().filter(|x| **x == s).count(), 1, "{}", s.label());
        assert!(finds(s, s.label()), "{}", s.label());
    }
    let pictures: std::collections::BTreeSet<_> = shown.iter().map(|s| picture(*s)).collect();
    assert_eq!(pictures.len(), shown.len(), "{pictures:?}");
    for (word, s) in
        [("tap", StrategyChoice::Drill), ("raster", StrategyChoice::Parallel), ("deburr", StrategyChoice::Chamfer), ("ream", StrategyChoice::Drill)]
    {
        assert!(finds(s, word), "{word}");
    }
    assert!(!finds(StrategyChoice::Face, "tap"));
}

fn open(h: &mut Harness, form: OperationForm) {
    h.app.home.open = false;
    crate::manufacture_window::open(&mut h.app);
    h.app.manufacture.as_mut().expect("window open").form = Some(crate::manufacture_window::Form::Operation(Box::new(form)));
    h.frames(3);
}

fn shown(h: &mut Harness) -> &mut OperationForm {
    match h.app.manufacture.as_mut().and_then(|w| w.form.as_mut()) {
        Some(crate::manufacture_window::Form::Operation(f)) => f,
        _ => panic!("the form is open"),
    }
}

fn press(h: &mut Harness, target: &str) {
    h.step(&json!({"click": {"handle": target}})).unwrap_or_else(|e| panic!("{target}: {e}"));
    h.frames(3);
}

#[test]
fn a_new_operation_asks_for_its_type_first_and_the_type_can_be_changed() {
    let (mut app, setup) = job();
    let mut f = form(&mut app, &setup, StrategyChoice::Face, "em");
    f.choosing = Choosing::First;
    let mut h = Harness::new();
    *h.app = app;
    open(&mut h, f);
    // No boxes yet, and nothing to save.
    assert!(crate::scenario::handles("cam:op-section:").iter().all(|(n, _)| !n.ends_with(tr!("ui.cam_op_section_tool"))));
    let program = h.app.run("cam.program", json!({})).expect("the program")["program"].clone();
    let doc = h.app.session.doc.clone();
    assert!(shown(&mut h).draft(&doc, &program).is_none());
    press(&mut h, "cam:op-type:cam_pocket");
    assert_eq!((shown(&mut h).strategy, shown(&mut h).choosing), (StrategyChoice::Pocket, Choosing::No));
    // The sections, top to bottom.
    let y = |text: &str| crate::scenario::handle_at(&format!("cam:op-section:{text}")).unwrap_or_else(|| panic!("{text}")).y;
    let order = [tr!("ui.cam_op_section_tool"), tr!("ui.cam_op_section_cut"), tr!("ui.cam_op_section_depths")].map(y);
    assert!(order[0] < order[1] && order[1] < order[2], "{order:?}");
    // The same type picked again changes nothing typed.
    shown(&mut h).stepdown = "0.123".into();
    press(&mut h, "cam:op-change-type");
    assert_eq!(shown(&mut h).choosing, Choosing::Change);
    press(&mut h, "cam:op-type:cam_pocket");
    assert_eq!(shown(&mut h).stepdown, "0.123");
}

#[test]
fn every_types_form_draws_at_a_narrow_and_a_wide_panel() {
    let (mut app, setup) = job();
    for &s in StrategyChoice::ALL {
        let tool = if s == StrategyChoice::Drill { "dr" } else { "em" };
        let mut f = form(&mut app, &setup, s, tool);
        let program = app.run("cam.program", json!({})).expect("the program")["program"].clone();
        for width in [260.0, 420.0, 700.0] {
            let ctx = egui::Context::default();
            let screen = Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 900.0));
            for _ in 0..2 {
                let input = egui::RawInput { screen_rect: Some(screen), ..Default::default() };
                let mut run = None;
                let mut out = ctx.run_ui(input, |ui| {
                    crate::manufacture_operation_form::show(&mut app, ui, &program, &mut f, &mut run, &mut None);
                });
                out.textures_delta.clear();
                assert!(run.is_none());
            }
        }
    }
}

/// With no tool picked every form still draws, and says nothing of what the tool sets.
#[test]
fn a_form_with_no_tool_draws() {
    let (mut app, setup) = job();
    for &s in StrategyChoice::ALL {
        let tool = if s == StrategyChoice::Drill { "dr" } else { "em" };
        let mut f = form(&mut app, &setup, s, tool);
        f.tool.clear();
        let program = json!({});
        let ctx = egui::Context::default();
        for _ in 0..2 {
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
                crate::manufacture_operation_form::show(&mut app, ui, &program, &mut f, &mut None, &mut None);
            });
            out.textures_delta.clear();
        }
        assert!(f.tool.is_empty(), "no tool was offered, so none is picked");
    }
}

/// Any number of things to check stays on one line over the buttons, and its button asks for the
/// list: the form's boxes and buttons are never pushed away (George, 2026-12-22).
#[test]
fn things_to_check_never_push_the_buttons_away() {
    use crate::manufacture_window::{Checks, Then, form_buttons, with_pinned_checks};
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let checks = Checks { line: "40 warnings".into(), tone: ui_kit::StatusTone::Warning, then: Then::Show, cut_time: None };
    let screen = Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(300.0, 600.0));
    let frame = |events: Vec<egui::Event>| {
        let input = egui::RawInput { screen_rect: Some(screen), events, ..Default::default() };
        let mut pressed = None;
        let mut out = ctx.run_ui(input, |ui| {
            pressed = with_pinned_checks(ui, "test_checks", false, None, Some(&checks), |ui| {
                ui.label("a box");
                form_buttons(ui, || Err("never pressed".into()), &mut None, &mut None);
            });
        });
        out.textures_delta.clear();
        let nodes = out.platform_output.accesskit_update.expect("a tree").nodes;
        let at = move |text: &str| nodes.iter().find(|(_, n)| n.value() == Some(text) || n.label() == Some(text))?.1.bounds();
        (pressed, at)
    };
    let _ = frame(Vec::new());
    let (pressed, at) = frame(Vec::new());
    let save = at(tr!("ui.cam.save")).expect("Save");
    assert!(at("40 warnings").is_some_and(|b| b.y1 <= save.y0 + 1.0), "on its line over the buttons");
    assert!(pressed.is_none());
    let show = crate::scenario::handle_at("cam:checks-show").expect("Show");
    let button = |pressed| egui::Event::PointerButton { pos: show, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
    let _ = frame(vec![egui::Event::PointerMoved(show), button(true)]);
    let (pressed, at) = frame(vec![button(false)]);
    assert_eq!(pressed, Some(Then::Show));
    assert_eq!(at(tr!("ui.cam.save")), Some(save));
}

/// The cut time is on its own line over the things to check, its room the same with a time, a
/// greyed one or none yet, and whole in a narrow panel (George, 2026-12-24: he wants it before Save).
#[test]
fn the_cut_time_has_its_own_line_in_the_form_and_is_never_cut_short() {
    use crate::manufacture_window::{Checks, CutTimeNow, Then, with_pinned_checks};
    let ctx = egui::Context::default();
    let tone = ui_kit::StatusTone::Dim;
    let look = |width: f32, time: &str, old: bool| {
        let now = CutTimeNow { time: time.into(), hint: String::new(), old };
        let checks = Checks { line: "Generating".into(), tone, then: Then::Nothing, cut_time: Some(now) };
        let screen = Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 600.0));
        let mut fields = Rect::NOTHING;
        let mut out = ctx.run_ui(egui::RawInput { screen_rect: Some(screen), ..Default::default() }, |ui| {
            with_pinned_checks(ui, "test_cut_time", false, None, Some(&checks), |ui| fields = ui.clip_rect());
        });
        out.textures_delta.clear();
        let mut texts: Vec<(String, Rect)> = Vec::new();
        for s in &out.shapes {
            crate::test_support::each_shape(&s.shape, &mut |s| {
                if let egui::Shape::Text(t) = s {
                    texts.push((t.galley.text().to_string(), t.visual_bounding_rect()));
                }
            });
        }
        (fields, texts)
    };
    let (room, _) = look(300.0, "1:02:05", false);
    for (time, old) in [("1:02:05", true), (tr!("ui.cam.cut_time_none"), true), ("<0:01", false)] {
        assert_eq!(look(300.0, time, old).0, room, "{time}: the rows above never move");
    }
    for width in [300.0, 180.0, 110.0] {
        let (_, texts) = look(width, "1:02:05", false);
        let find = |what: &str| texts.iter().find(|(t, _)| t == what).unwrap_or_else(|| panic!("{what} at {width}: {texts:?}")).1;
        let (words, time, line) = (find(tr!("ui.cam.cut_time")), find("1:02:05"), find("Generating"));
        assert!(time.right() <= width && time.left() >= 0.0 && words.right() <= time.left(), "{width}: {words:?} {time:?}");
        assert!(time.bottom() <= line.center().y, "over the line of what to check: {time:?} {line:?}");
    }
}

/// A form scrolled to its end keeps its rows in place when it gets a row shorter, and what is left
/// of one that gets much shorter is in sight, not scrolled past.
#[test]
fn a_form_that_gets_shorter_is_never_scrolled_past() {
    use crate::manufacture_window::with_pinned_checks;
    let ctx = egui::Context::default();
    let screen = Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(300.0, 400.0));
    let mut time = 0.0;
    // Where the last of `rows` rows is.
    let mut frame = |rows: usize, events: Vec<egui::Event>| {
        time += 0.5;
        let mut last = Rect::NOTHING;
        let input = egui::RawInput { screen_rect: Some(screen), time: Some(time), events, ..Default::default() };
        let mut out = ctx.run_ui(input, |ui| {
            with_pinned_checks(ui, "test_rows", false, None, None, |ui| {
                for _ in 0..rows {
                    last = ui.allocate_exact_size(egui::vec2(50.0, 20.0), egui::Sense::hover()).0;
                }
            });
        });
        out.textures_delta.clear();
        last
    };
    frame(60, vec![]);
    let wheel = egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::vec2(0.0, -5000.0),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Unknown,
        modifiers: egui::Modifiers::NONE,
    };
    frame(60, vec![egui::Event::PointerMoved(egui::pos2(100.0, 100.0)), wheel]);
    let end = (0..20).map(|_| frame(60, vec![])).last().unwrap();
    assert!(end.bottom() < 400.0 && end.top() > 250.0, "at its end: {end:?}");
    let shorter = (0..4).map(|_| frame(59, vec![])).last().unwrap();
    assert!((shorter.top() - (end.top() - (end.height() + ctx.global_style().spacing.item_spacing.y))).abs() < 0.5, "{end:?} to {shorter:?}");
    for rows in [30, 12, 3] {
        let left = (0..4).map(|_| frame(rows, vec![])).last().unwrap();
        assert!(left.top() >= 0.0 && left.bottom() <= 400.0, "{rows} rows left: {left:?}");
    }
}

/// Nothing on a new operation's form is blank (George, 2026-12-23: "our rule that nothing is
/// blank by default"): with no tool in the job, with a tool that has no speeds, and with no part
/// or stock, every box holds a value or a plain word.
#[test]
fn no_box_of_a_new_operation_is_blank() {
    let mut blank = std::collections::BTreeSet::new();
    for case in ["no tool", "no speeds", "no stock"] {
        for &s in StrategyChoice::ALL {
            let (mut app, setup) = if case == "no speeds" { job() } else { bare_job(case == "no stock") };
            let program = app.run("cam.program", json!({})).expect("the program")["program"].clone();
            let mut f = OperationForm::new(&app.session.doc, &program, &setup, s);
            let ctx = egui::Context::default();
            ctx.enable_accesskit();
            let screen = Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(420.0, 3000.0));
            let mut frame = |events: Vec<egui::Event>| {
                let mut out = ctx.run_ui(egui::RawInput { screen_rect: Some(screen), events, ..Default::default() }, |ui| {
                    crate::manufacture_operation_form::show(&mut app, ui, &program, &mut f, &mut None, &mut None);
                });
                out.textures_delta.clear();
                out.platform_output.accesskit_update.expect("a tree").nodes
            };
            let _ = frame(Vec::new());
            crate::manufacture_operation_form::open_lines(&ctx);
            for _ in 0..30 {
                let _ = frame(Vec::new());
            }
            for (_, n) in frame(Vec::new()) {
                if n.role() == egui::accesskit::Role::TextInput
                    && n.value().is_none_or(|v| v.trim().is_empty())
                    && n.placeholder().is_none_or(|p| p.trim().is_empty())
                {
                    blank.insert(format!("{case}, {s:?}: {}", n.label().unwrap_or("?")));
                }
            }
        }
    }
    assert!(blank.is_empty(), "blank boxes:\n{}", blank.into_iter().collect::<Vec<_>>().join("\n"));
}

/// An inch job with a part and a setup, no tools; `lost` takes away the part and the stock body
/// the setup is on.
fn bare_job(lost: bool) -> (SolveApp, String) {
    let mut app = SolveApp::new(Session::default(), Services::default());
    app.run("document.units", json!({"units": "in"})).expect("inches");
    app.run("solid.box", json!({"length": "4 in", "width": "3 in", "height": "1 in", "body_name": "Part"})).expect("a part");
    let setup = app.run("cam.setup.create", json!({})).expect("a setup")["setup"].as_str().expect("its id").to_string();
    if lost {
        let job = &mut std::sync::Arc::make_mut(&mut app.session.doc).manufacture;
        let s = std::sync::Arc::make_mut(job).setups.first_mut().expect("the setup");
        s.part_bodies.clear();
        s.stock = serde_json::from_value(json!({"kind": "body", "body": "gone"})).expect("a stock body");
    }
    (app, setup)
}

/// A tap's feed per turn is its own pitch, whatever feed is typed, with places enough to tell 13
/// threads an inch from a 2 mm pitch.
#[test]
fn a_taps_feed_per_turn_is_its_pitch_to_five_places() {
    let (mut app, setup) = job();
    let mut chip = |pitch: Option<f64>, feed: &str| {
        let doc = &app.session.doc;
        let (mut tap, number) = (json!(doc.manufacture.tool("tap").expect("the tap")), doc.manufacture.tools.len() + 10);
        let id = format!("tap{number}");
        (tap["id"], tap["number"], tap["thread_pitch"]) = (json!(id), json!(number), json!(pitch));
        app.run("cam.tools.add", json!({"tools": [tap]})).expect("a tap of this pitch");
        let mut f = form(&mut app, &setup, StrategyChoice::Drill, &id);
        f.spindle_rpm = "500".into();
        f.set_feed_text(feed.into());
        link_speeds(&app.session.doc, &mut f);
        f.links.chip
    };
    assert_eq!(chip(Some(25.4 / 13.0), "38.46"), "0.07692");
    assert_eq!(chip(Some(2.0), "38.46"), "0.07874");
    assert_eq!(chip(Some(25.4 / 20.0), "25"), "0.0500", "a pitch is written with four places");
    assert_eq!(chip(Some(0.5), "10"), "0.01969", "the feed typed is not what it cuts at");
    assert_eq!(chip(None, "10"), "0.02", "no pitch to go by");
}
