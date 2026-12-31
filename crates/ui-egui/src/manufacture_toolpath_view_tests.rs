use egui::{Pos2, Rect, vec2};
use serde_json::{Value, json};

use super::*;
use crate::scenario::Harness;

fn tool() -> Value {
    json!({
        "id": "T1", "number": 1, "length_offset": 1, "diameter_offset": 1,
        "kind": "flat_end_mill", "description": "10 mm", "vendor": null, "product_id": null,
        "diameter": 10.0, "corner_radius": 0.0, "tip_angle": null, "flute_length": 22.0,
        "shoulder_length": 25.0, "body_length": 40.0, "overall_length": 75.0, "shaft_diameter": 10.0,
        "flutes": 3, "thread_pitch": null, "material": "carbide", "coolant": "flood", "holder": null,
        "presets": []
    })
}

/// A face operation on a 40 x 30 box, generated: its id.
pub(crate) fn generated(h: &mut Harness) -> String {
    h.app.run("solid.box", json!({"length": 40, "width": 30, "height": 20, "body_name": "Part"})).unwrap();
    h.app.run("cam.tools.add", json!({"tools": [tool()]})).unwrap();
    let setup = h.app.run("cam.setup.create", json!({"part_bodies": ["Part"], "stock_around": {"side": 2.0, "top": 1.0}})).unwrap()["setup"]
        .as_str()
        .unwrap()
        .to_string();
    let passes = json!({"top": 21.0, "bottom": 20.0, "stepdown": 1.0, "stepover": 7.0, "radial_stock_to_leave": 0.0,
        "axial_stock_to_leave": 0.0, "clearance_height": 35.0, "retract_height": 25.0, "ramp_angle": null, "lead_radius": 0.0});
    let op = h
        .app
        .run(
            "cam.operation.create",
            json!({"setup": setup, "tool": "T1", "kind": {"kind": "three_axis", "strategy": "face", "passes": passes}, "spindle_rpm": 8000.0, "cutting_feed": 1000.0, "plunge_feed": 300.0}),
        )
        .unwrap()["operation"]
        .as_str()
        .unwrap()
        .to_string();
    h.app.run("cam.operation.generate", json!({"operation": op})).unwrap();
    op
}

/// Stroke colours of what `paint` draws, through a camera looking at the box.
fn painted(h: &Harness) -> Vec<Color32> {
    let rect = Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0));
    let cam = solidcraft_viewport::Camera { target: solidcraft_kernel::api::Vec3::new(20.0, 15.0, 20.0), ..Default::default() };
    let proj = Proj { cam, vp: cam.view_proj(4.0 / 3.0, 200.0), rect, bounds: None };
    let out = h.ctx.run_ui(egui::RawInput { screen_rect: Some(rect), ..Default::default() }, |ui| {
        let painter = ui.painter().clone();
        paint(&h.app, &painter, &proj);
    });
    let mut colours = Vec::new();
    fn walk(s: &egui::Shape, out: &mut Vec<Color32>) {
        match s {
            egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, out)),
            egui::Shape::Path(p) => out.push(match p.stroke.color {
                egui::epaint::ColorMode::Solid(c) => c,
                _ => Color32::TRANSPARENT,
            }),
            egui::Shape::LineSegment { stroke, .. } => out.push(stroke.color),
            _ => {}
        }
    }
    out.shapes.iter().for_each(|s| walk(&s.shape, &mut colours));
    colours
}

#[test]
fn generated_toolpaths_draw_rapids_and_cuts_and_the_picked_one_highlighted() {
    let mut h = Harness::new();
    assert!(painted(&h).is_empty(), "nothing generated, nothing drawn");
    let op = generated(&mut h);
    let t = Tokens::get();
    assert!(painted(&h).is_empty(), "a toolpath is hidden until its operation is selected");
    // Selected, alone: the plain colours, so rapids and cuts read apart.
    set_selected(&h.ctx, std::slice::from_ref(&op));
    set_picked(&h.ctx, Some(op.clone()));
    assert_eq!(picked(&h.ctx), Some(op.clone()));
    let colours = painted(&h);
    let (cut, rapid) = (role_colour(&t, ShownRole::Cut), role_colour(&t, ShownRole::Rapid));
    assert!(colours.contains(&cut), "cuts in the cutting colour");
    assert!(colours.contains(&rapid), "rapids in their own colour");
    assert_ne!(cut, rapid);
    // Each kind of move its own colour, only cutting blue (George, 2026-12-11).
    let colours_of: std::collections::HashSet<_> = t.toolpath_moves.iter().collect();
    assert_eq!(colours_of.len(), t.toolpath_moves.len(), "every kind of move its own colour");
    let roles = roles_in(&drawn_toolpaths(&h.app, &h.ctx));
    assert!(roles.contains(&ShownRole::Cut) && roles.contains(&ShownRole::Rapid), "{roles:?}");
    // Among others, the picked one is in the selection colour and the others dimmed.
    let passes = json!({"top": 21.0, "bottom": 20.0, "stepdown": 1.0, "stepover": 5.0, "radial_stock_to_leave": 0.0,
        "axial_stock_to_leave": 0.0, "clearance_height": 35.0, "retract_height": 25.0, "ramp_angle": null, "lead_radius": 0.0});
    let setup = h.app.session.doc.manufacture.setups[0].id.clone();
    let other = h
        .app
        .run(
            "cam.operation.create",
            json!({"setup": setup, "tool": "T1", "kind": {"kind": "three_axis", "strategy": "face", "passes": passes}, "spindle_rpm": 8000.0, "cutting_feed": 1000.0, "plunge_feed": 300.0}),
        )
        .unwrap()["operation"]
        .as_str()
        .unwrap()
        .to_string();
    h.app.run("cam.operation.generate", json!({"operation": other})).unwrap();
    let alone = painted(&h).len();
    set_selected(&h.ctx, &[op.clone(), other.clone()]);
    let colours = painted(&h);
    assert!(colours.len() > alone, "both selected, both drawn");
    assert!(colours.contains(&cut), "the picked operation in full colour");
    assert!(colours.contains(&faded(cut)) && colours.contains(&faded(rapid)), "the others dimmed: {colours:?}");
    // An eye turned off hides its toolpath even while selected.
    set_ops_shown(&h.ctx, &[other.as_str()], false);
    assert_eq!(painted(&h).len(), alone);
    set_ops_shown(&h.ctx, &[other.as_str()], true);
    // Nothing selected: nothing drawn.
    set_picked(&h.ctx, None);
    set_selected(&h.ctx, &[]);
    assert!(painted(&h).is_empty());
    set_selected(&h.ctx, std::slice::from_ref(&op));
    assert!(!painted(&h).is_empty());
    // Editing the operation leaves its old toolpath drawn faded, as out of date, until it is
    // generated again (George, 2026-12-08).
    h.app.run("cam.operation.update", json!({"operation": op, "cutting_feed": 900.0})).unwrap();
    let colours = painted(&h);
    assert!(!colours.is_empty() && !colours.contains(&cut) && colours.contains(&faded(cut)), "faded, not gone");
    h.app.run("cam.operation.generate", json!({"operation": op})).unwrap();
    assert!(painted(&h).contains(&cut));
    // Coloured by feed only while the window's tick box is on: cuts leave the accent colour for
    // the feed scale, rapids keep theirs, and the legend corner gets the key.
    assert!(feed_legend(&h.app).is_none());
    crate::manufacture_window::open(&mut h.app);
    assert!(feed_legend(&h.app).is_none(), "off until ticked");
    if let Some(w) = h.app.manufacture.as_mut() {
        w.feed_colours = true;
    }
    let colours = painted(&h);
    assert!(colours.contains(&rapid) && !colours.contains(&cut), "{colours:?}");
    assert!(colours.iter().any(|c| !t.toolpath_moves.contains(c)), "cuts drawn in the feed scale: {colours:?}");
    let (_, _, rows) = feed_legend(&h.app).expect("a key while coloured by feed");
    assert_eq!(rows.len(), 3);
    h.app.manufacture = None;
    assert!(feed_legend(&h.app).is_none(), "the window closed, plain colours again");
}

#[test]
fn an_operation_says_how_long_its_toolpath_took_to_generate() {
    assert_eq!(time_text(0.0412), "0.04 s");
    assert_eq!(time_text(4.24), "4.2 s");
    assert_eq!(time_text(59.96), "1 min 0 s");
    assert_eq!(time_text(72.4), "1 min 12 s");
    assert_eq!(time_text(f64::NAN), "0.00 s");
    let mut h = Harness::new();
    assert!(Made::of(&h.app).generated_in(&["none"]).is_none(), "nothing generated, no time");
    let op = generated(&mut h);
    let took = generate_time(&h.app, &op).expect("a generated operation keeps its time");
    assert!(took > 0.0);
    assert_eq!(Made::of(&h.app).generated_in(&[op.as_str()]), Some(tr!("ui.cam.generated_in", time = &time_text(took)).to_string()));
    // Generated again with nothing changed, it keeps the time it was made in.
    h.app.run("cam.operation.generate", json!({"operation": op})).unwrap();
    assert_eq!(generate_time(&h.app, &op), Some(took));
    // Edited, its old toolpath and its time are gone until it is generated again.
    h.app.run("cam.operation.update", json!({"operation": op, "cutting_feed": 900.0})).unwrap();
    assert!(Made::of(&h.app).generated_in(&[op.as_str()]).is_none());
}

#[test]
fn a_toolpaths_row_and_its_setup_say_how_long_it_cuts() {
    // George, 2026-12-24: "Something I use a lot that I'm not seeing is the toolpath cut time".
    let mut h = Harness::new();
    let op = generated(&mut h);
    h.app.run("document.units", json!({"units": "in"})).unwrap();
    h.app.run("cam.operation.generate", json!({"operation": op})).unwrap();
    let time = shown_toolpaths(&h.app.session)[0].cut_time;
    let clock = crate::manufacture_actions::cut_clock(time.total());
    assert!(time.total() > 0.5, "{time:?}");
    let made = Made::of(&h.app);
    let row = made.cut_time(&[op.as_str()]).expect("a made toolpath has a cut time");
    assert_eq!(row.short, clock);
    // No machine on this setup: the hover says rapids are not in it and what to do about it.
    assert_eq!(row.words, format!("{}\n{}", tr!("ui.cam.cut_time_hint_no_machine", time = &clock), tr!("ui.cam.cut_time_longer")));
    // In several vises it says how many the time is for, and that the moves between aren't in it.
    assert_eq!(time.vises, 1);
    let (_, words) = super::cut_time_words(&super::CutTime { vises: 3, ..time });
    assert!(words.contains(&*tr!("ui.cam.cut_time_vises", count = "3")), "{words}");
    // A setup with one not made yet says its total is not the whole of it.
    let total = made.cut_time(&[op.as_str(), "not-made"]).unwrap();
    assert_eq!(total.short, format!("{clock}+"));
    assert!(total.words.ends_with(&*tr!("ui.cam.cut_time_missing", count = "1")), "{}", total.words);
    assert!(made.cut_time(&["not-made"]).is_none());
    // On screen with nothing picked or hovered: on the row and on its setup.
    crate::manufacture_window::open(&mut h.app);
    h.frames(3);
    let mut shown = 0;
    for s in &h.shapes {
        crate::test_support::each_shape(&s.shape, &mut |s| shown += usize::from(matches!(s, egui::Shape::Text(t) if t.galley.text() == clock)));
    }
    assert_eq!(shown, 2, "{clock} on both rows");
    // A changed toolpath's old time is gone until it is made again.
    h.app.run("cam.operation.update", json!({"operation": op, "cutting_feed": 900.0})).unwrap();
    assert!(Made::of(&h.app).cut_time(&[op.as_str()]).is_none());
}

/// The Manufacture panel and an open form in an inch job at a narrow panel's width, painted: the
/// form's cut time is there before Save, from its own toolpath. Kept as pictures on request.
#[test]
fn the_panel_and_the_open_form_show_the_cut_time_in_a_narrow_panel() {
    let mut h = Harness::new();
    let op = generated(&mut h);
    h.app.run("document.units", json!({"units": "in"})).unwrap();
    h.app.run("cam.operation.generate", json!({"operation": op})).unwrap();
    let setup = h.app.session.doc.manufacture.setups[0].id.clone();
    let passes = json!({"top": 21.0, "bottom": 20.0, "stepdown": 1.0, "stepover": 5.0, "radial_stock_to_leave": 0.0,
        "axial_stock_to_leave": 0.0, "clearance_height": 35.0, "retract_height": 25.0, "ramp_angle": null, "lead_radius": 0.0});
    let more = json!({"setup": setup, "tool": "T1", "kind": {"kind": "three_axis", "strategy": "face", "passes": passes},
        "spindle_rpm": 8000.0, "cutting_feed": 1000.0, "plunge_feed": 300.0});
    h.app.run("cam.operation.create", more).unwrap();
    crate::manufacture_window::open(&mut h.app);
    // Only the one made is wanted here: with live updates on the other would be made too.
    if let Some(w) = h.app.manufacture.as_mut() {
        w.live_on = false;
        w.pick = Some(crate::manufacture_window::Pick::Operation(op.clone()));
    }
    h.frames(3);
    let clock = crate::manufacture_actions::cut_clock(shown_toolpaths(&h.app.session)[0].cut_time.total());
    let paint = |h: &mut Harness, name: &str, width: f32| {
        let ctx = crate::fonts::test_context();
        set_selected(&ctx, std::slice::from_ref(&op));
        let screen = Rect::from_min_size(Pos2::ZERO, vec2(width, 900.0));
        let (mut textures, mut words) = (Default::default(), Vec::new());
        for last in [false, false, false, true] {
            let mut frame = ctx.run_ui(egui::RawInput { screen_rect: Some(screen), ..Default::default() }, |ui| {
                ui.painter().rect_filled(screen, 0.0, Tokens::get().panel);
                if h.app.manufacture.as_ref().is_some_and(|w| w.form.is_some()) {
                    crate::manufacture_window::form_content(&mut h.app, ui);
                } else {
                    crate::manufacture_window::panel_content(&mut h.app, ui);
                }
            });
            crate::ui_kit::test_textures_update(&mut textures, &frame.textures_delta);
            frame.textures_delta.clear();
            if !last {
                continue;
            }
            for s in &frame.shapes {
                crate::test_support::each_shape(&s.shape, &mut |s| {
                    if let egui::Shape::Text(t) = s {
                        words.push((t.galley.text().to_string(), t.visual_bounding_rect()));
                    }
                });
            }
            if let Some(dir) = std::env::var_os("SOLIDCRAFT_CUT_TIME_EVIDENCE") {
                let path = std::path::Path::new(&dir).join(format!("{name}-{width}.png"));
                crate::ui_kit::test_raster(&ctx, frame.shapes, frame.pixels_per_point, screen, &textures).save(path).unwrap();
            }
        }
        words
    };
    for width in [300.0, 420.0] {
        let words = paint(&mut h, "panel", width);
        assert!(words.iter().any(|(t, at)| t.starts_with(&clock) && at.right() <= width), "{clock} at {width}: {words:?}");
    }
    // The form open on it with its feed changed: its own toolpath's time, before Save.
    let program = h.app.run("cam.program", json!({})).unwrap()["program"].clone();
    let mut form = crate::manufacture_operation_form::OperationForm::edit(&h.app.session.doc, &program, &op).unwrap();
    form.cutting_feed = "10".into();
    if let Some(w) = h.app.manufacture.as_mut() {
        w.live_on = true;
        w.form = Some(crate::manufacture_window::Form::Operation(Box::new(form)));
    }
    let made = |h: &Harness| h.app.manufacture.as_ref().and_then(|w| w.live.shown().filter(|(_, now)| *now).map(|(t, _)| t.cut_time.total()));
    let from = std::time::Instant::now();
    while made(&h).is_none() && from.elapsed().as_secs() < 60 {
        h.frames(1);
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let slower = crate::manufacture_actions::cut_clock(made(&h).expect("the open form's toolpath is made"));
    assert_ne!(slower, clock, "a slower feed takes longer");
    for width in [300.0, 420.0] {
        let words = paint(&mut h, "form", width);
        let at = words.iter().find(|(t, _)| *t == slower).unwrap_or_else(|| panic!("{slower} at {width}: {words:?}")).1;
        assert!(at.right() <= width && at.left() > 0.0, "{at:?}");
    }
}

#[test]
fn the_colour_key_puts_each_name_right_beside_its_line() {
    // George, 2026-12-24: "Can you make this a little clearer?" Each line stood above its word.
    let mut h = Harness::new();
    let op = generated(&mut h);
    set_selected(&h.ctx, std::slice::from_ref(&op));
    let roles = roles_in(&drawn_toolpaths(&h.app, &h.ctx));
    assert!(roles.len() >= 2, "{roles:?}");
    for width in [150.0, 260.0, 600.0] {
        let ctx = h.ctx.clone();
        let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(700.0, 600.0))), ..Default::default() };
        let mut out = ctx.run_ui(input, |ui| {
            ui.set_max_width(width);
            colour_key(&h.app, ui);
        });
        out.textures_delta.clear();
        let (mut words, mut lines) = (Vec::new(), Vec::new());
        for s in &out.shapes {
            crate::test_support::each_shape(&s.shape, &mut |s| match s {
                egui::Shape::Text(t) => words.push(t.visual_bounding_rect()),
                egui::Shape::LineSegment { points, .. } => lines.push(*points),
                _ => {}
            });
        }
        assert_eq!(words.len(), roles.len(), "one name a kind of move drawn, at {width}");
        for word in &words {
            let beside = lines.iter().any(|[a, b]| word.y_range().contains(a.y) && b.x < word.left() && word.left() - b.x < 16.0);
            assert!(beside, "a line right beside {word:?} at {width}: {lines:?}");
        }
    }
    // Only the tail played (Verify Vera, 2026-12-24): the key stays, for the tail's colours.
    let setup = h.app.session.doc.manufacture.setups[0].id.clone();
    crate::manufacture_playback_view::start(&h.ctx, &setup, None);
    crate::manufacture_window::open(&mut h.app);
    crate::manufacture_window::tests::wait_for(&mut h, "playing", &|h| crate::manufacture_playback_view::phase(&h.ctx) == "playing");
    set_selected(&h.ctx, std::slice::from_ref(&op));
    let mut names = |lines: u8| {
        h.app.preferences.cam_play_lines = lines;
        let ctx = h.ctx.clone();
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| colour_key(&h.app, ui));
        out.textures_delta.clear();
        let mut n = 0;
        for s in &out.shapes {
            crate::test_support::each_shape(&s.shape, &mut |s| n += usize::from(matches!(s, egui::Shape::Text(_))));
        }
        n
    };
    assert_eq!([names(0), names(1), names(2)], [roles.len(), roles.len(), 0], "All, Tail, None");
    h.app.preferences.cam_play_lines = 0;
    crate::manufacture_playback_view::exit(&h.ctx);
    // An out-of-date toolpath is still drawn, faded: its colours stay in the key.
    h.app.run("cam.operation.update", json!({"operation": op, "cutting_feed": 900.0})).unwrap();
    assert!(drawn_toolpaths(&h.app, &h.ctx).is_empty() && !out_of_date_drawn(&h.app, &h.ctx).is_empty());
}

#[test]
fn the_eyes_in_the_manufacture_tree_show_and_hide_each_operation_and_a_whole_setup() {
    let mut h = Harness::new();
    let op = generated(&mut h);
    let setup = h.app.session.doc.manufacture.setups[0].id.clone();
    crate::manufacture_window::open(&mut h.app);
    h.frames(3);
    let click = |h: &mut Harness, handle: &str| h.step(&json!({"click": {"handle": handle}})).unwrap_or_else(|e| panic!("{handle}: {e}"));
    // Every eye starts on, and with nothing selected no toolpath is drawn.
    assert!(op_shown(&h.ctx, &op) && setup_shown(&h.ctx, &[op.as_str()]));
    assert!(painted(&h).is_empty(), "hidden until selected");
    // Selecting the operation's row shows its toolpath; selecting its setup shows the setup's.
    click(&mut h, &format!("cam:{op}"));
    h.frames(2);
    assert!(!painted(&h).is_empty(), "the selected operation's toolpath shows");
    // Its eye turned off hides it, selected or not (George, 2026-12-10).
    click(&mut h, &format!("cam:{op}:eye"));
    h.frames(2);
    assert!(!op_shown(&h.ctx, &op) && !setup_shown(&h.ctx, &[op.as_str()]));
    assert!(painted(&h).is_empty(), "an eye off hides the selected toolpath");
    click(&mut h, &format!("cam:{op}:eye"));
    h.frames(2);
    assert!(op_shown(&h.ctx, &op));
    click(&mut h, &format!("cam:{setup}"));
    h.frames(2);
    assert!(!painted(&h).is_empty(), "a selected setup shows its operations' toolpaths");
    // The setup's eye turns every eye of the setup off, and on again.
    click(&mut h, &format!("cam:{setup}:eye"));
    h.frames(2);
    assert!(!op_shown(&h.ctx, &op));
    assert!(painted(&h).is_empty(), "the setup's eye off hides everything under it");
    click(&mut h, &format!("cam:{setup}:eye"));
    h.frames(2);
    assert!(op_shown(&h.ctx, &op));
    assert!(!painted(&h).is_empty());
    // Selecting something else hides it again.
    if let Some(w) = h.app.manufacture.as_mut() {
        w.pick = None;
    }
    h.frames(2);
    assert!(painted(&h).is_empty());
    // Hiding is only how it is drawn: the toolpath is still current.
    assert_eq!(h.app.run("cam.operation.generate", json!({"operation": op})).unwrap()["generated"][0]["reused"], json!(true));
}

#[test]
fn a_setup_eye_is_open_while_any_of_its_toolpaths_is_shown() {
    let ctx = egui::Context::default();
    assert!(setup_shown(&ctx, &[]) && setup_shown(&ctx, &["a", "b"]), "every eye starts on");
    set_ops_shown(&ctx, &["a", "b", "c"], false);
    assert!(!setup_shown(&ctx, &["a", "b"]));
    set_ops_shown(&ctx, &["a"], true);
    assert!(setup_shown(&ctx, &["a", "b"]), "one still shown");
    set_ops_shown(&ctx, &["a"], false);
    set_ops_shown(&ctx, &["c"], true);
    assert!(!setup_shown(&ctx, &["a", "b"]));
    assert!(setup_shown(&ctx, &["c"]), "another setup's operations are untouched");
    assert!(!op_shown(&ctx, "a") && !op_shown(&ctx, "b") && op_shown(&ctx, "c"));
}

#[test]
fn every_kind_of_finding_reads_in_words_with_its_numbers() {
    use solidcraft_engine::doc::manufacture::model::FindingKind;
    // Angles in whole degrees, lengths in millimetres to two places.
    let corner = finding_text(&FindingKind::CornerEngagement { angle: std::f64::consts::FRAC_PI_2, area: 1.0, bound_area: 0.5, limit: None });
    assert_eq!(corner, tr!("ui.cam.finding.corner_engagement", angle = "90").to_string());
    // What the app did about it, and what is left to do where that isn't enough.
    let limited = |limit: f64| finding_text(&FindingKind::CornerEngagement { angle: 3.0, area: 1.0, bound_area: 0.5, limit: Some(limit) });
    assert_eq!(limited(2.0), tr!("ui.cam.finding.corner_slowed", angle = "172").to_string());
    assert_eq!(limited(0.3), tr!("ui.cam.finding.corner_slowest", angle = "172").to_string());
    let over = finding_text(&FindingKind::EngagementOverLimit {
        angle: std::f64::consts::FRAC_PI_3,
        limit: std::f64::consts::FRAC_PI_6,
        length: 2.5,
        mean: None,
        load: None,
        spots: 1,
        longest: 0.0,
    });
    assert_eq!(over, tr!("ui.cam.finding.engagement_over_limit", angle = "60", limit = "30", length = "2.50 mm").to_string());
    // An Adaptive's, in lengths: 90° for a 60° load is twice as wide, 180° four times.
    let kind = FindingKind::EngagementOverLimit {
        angle: std::f64::consts::PI,
        limit: std::f64::consts::FRAC_PI_3,
        length: 2.5,
        mean: Some(std::f64::consts::FRAC_PI_2),
        load: Some(1.5),
        spots: 1,
        longest: 0.0,
    };
    assert_eq!(
        finding_text(&kind),
        tr!("ui.cam.finding.engagement_wide_along", wide = "3.00 mm", length = "2.50 mm", worst = "6.00 mm", load = "1.50 mm").to_string()
    );
    // Several short stretches folded together read as spots, with the longest.
    let spots = FindingKind::EngagementOverLimit {
        angle: std::f64::consts::PI,
        limit: std::f64::consts::FRAC_PI_3,
        length: 9.0,
        mean: Some(std::f64::consts::FRAC_PI_2),
        load: Some(1.5),
        spots: 4,
        longest: 3.0,
    };
    let text = finding_text(&spots);
    assert!(["3.00 mm", "4 ", "9.00 mm", "6.00 mm", "1.50 mm"].iter().all(|part| text.contains(part)), "{text}");
    assert_eq!(finding_text(&FindingKind::NoEntry { helix_diameter: 3.0 }), tr!("ui.cam.finding.no_entry", diameter = "3.00 mm").to_string());
    assert_eq!(finding_text(&FindingKind::TooNarrow { needs: 6.0 }), tr!("ui.cam.finding.too_narrow", needs = "6.00 mm").to_string());
    let core = |loose| finding_text(&FindingKind::CoreLeft { diameter: 1.5, loose });
    assert_eq!(core(true), tr!("ui.cam.finding.core_loose", diameter = "1.50 mm (0.0591 in)").to_string());
    assert_eq!(core(false), tr!("ui.cam.finding.core_left", diameter = "1.50 mm (0.0591 in)").to_string());
    assert_eq!(finding_text(&FindingKind::Unreached), tr!("ui.cam.finding.unreached").to_string());
    assert_eq!(finding_text(&FindingKind::Other), tr!("ui.cam.finding.other").to_string());
    // A Manual NC entry's typed lines: the moving kind tells the operator to single-block them.
    // These read the words themselves, so the catalogs must be installed.
    crate::i18n::install();
    let typed = finding_text(&FindingKind::ManualPassThrough { lines: 3, moves: true });
    assert!(typed.contains('3') && typed.contains("single block"), "{typed}");
    assert!(!finding_text(&FindingKind::ManualPassThrough { lines: 2, moves: false }).contains("single block"));
    assert_eq!(
        finding_text(&FindingKind::EditLeftUncut { edit: "e1".into(), length: 12.5 }),
        tr!("ui.cam.finding.edit_left_uncut", length = "12.50 mm").to_string()
    );
    assert_eq!(
        finding_text(&FindingKind::FixtureBlocked { fixture: "vise".into(), length: 12.5 }),
        tr!("ui.cam.finding.fixture_blocked", fixture = "vise", length = "12.50 mm").to_string()
    );
    assert_eq!(
        finding_text(&FindingKind::FixtureUnchecked { fixture: "clamp".into(), reason: "its model is missing".into() }),
        tr!("ui.cam.finding.fixture_unchecked", fixture = "clamp", reason = "its model is missing").to_string()
    );
}

#[test]
fn feeds_run_from_the_slow_end_of_the_scale_to_the_fast_end() {
    use solidcraft_engine::cmd::manufacture_toolpath::DisplayPath;
    let t = Tokens::get();
    let path = |rapid: bool, feed: f64| DisplayPath {
        rapid,
        role: if rapid { ShownRole::Rapid } else { ShownRole::Cut },
        feed,
        points: Vec::new(),
        moves: Vec::new(),
    };
    let tp = ShownToolpath {
        operation: "op".into(),
        setup: "s".into(),
        paths: std::sync::Arc::new(vec![path(true, 0.0), path(false, 300.0), path(false, 1200.0), path(false, 600.0), path(false, f64::NAN)]),
        axis: None,
        findings: std::sync::Arc::new(Vec::new()),
        generate_time_s: 0.0,
        cut_time: Default::default(),
        probe_depth: None,
    };
    // Rapids and unreadable feeds stay out of the range.
    let range = feed_range([&tp]).unwrap();
    assert_eq!(range, (300.0, 1200.0));
    assert_eq!(feed_place(300.0, range), 0.0);
    assert_eq!(feed_place(1200.0, range), 1.0);
    assert_eq!(feed_place(750.0, range), 0.5);
    assert_eq!(feed_place(500.0, (500.0, 500.0)), 0.5, "one feed sits in the middle of the scale");
    let [slow, middle, fast] = t.analysis.curvature;
    assert_eq!(feed_colour(&t, 0.0), solidcraft_theme::srgb(slow));
    assert_eq!(feed_colour(&t, 0.5), solidcraft_theme::srgb(middle));
    assert_eq!(feed_colour(&t, 1.0), solidcraft_theme::srgb(fast));
    let empty = ShownToolpath { paths: std::sync::Arc::new(vec![path(true, 0.0)]), ..tp };
    assert!(feed_range([&empty]).is_none(), "no move at feed, no key");
}

#[test]
fn a_generate_error_on_an_operations_row_is_said_without_command_names_or_stored_face_names() {
    let pick = |r: &str| (r == "PLATE-1::F3:face:12|F3:face:34").then(|| ("edges".to_string(), 2));
    let raw = "invalid parameters for `cam.operation.generate`: operation \"EM .5 Chamfer\": `PLATE-1::F3:face:12|F3:face:34` borders no flat face at right angles to the tool axis";
    assert_eq!(shop_words_with(raw, pick), format!("{} borders no flat face at right angles to the tool axis", tr!("ui.cam.picked_edge", n = "2")));
    // A stored name no pick holds, and a hint naming a command.
    assert_eq!(
        shop_words_with("`Part::F1:face:9` has no current toolpath: generate it first (cam.operation.generate)", pick),
        format!("{} has no current toolpath: generate it first", tr!("ui.cam.picked_item"))
    );
    // Plain words pass through.
    assert_eq!(shop_words_with("pick the holes", pick), "pick the holes");
}

/// On a graphics card a toolpath's moves are lines in the model scene, its rapids dashed, made once and
/// kept while the camera moves. Projecting and re-making
/// every point of a 3D toolpath on every frame made an orbit or zoom choppy (George, 2026-12-17).
#[test]
fn on_a_graphics_card_the_moves_are_kept_in_the_model_scene() {
    let mut h = Harness::new();
    let op = generated(&mut h);
    // Not selected: no toolpath drawn, so the model scene holds none of it.
    prepare(&h.app, &h.ctx);
    let overlay_without = crate::viewport::build_scene(&h.app).overlay.len();
    set_selected(&h.ctx, std::slice::from_ref(&op));
    let t = Tokens::get();
    let (cut, rapid) = (role_colour(&t, ShownRole::Cut), role_colour(&t, ShownRole::Rapid));
    // Without a card (as here until now) everything is painted.
    prepare(&h.app, &h.ctx);
    assert!(painted(&h).contains(&cut));
    h.app.viewport.gpu = Some(crate::gpu::GpuTarget {
        format: egui_wgpu::wgpu::TextureFormat::Rgba8Unorm,
        depth: None,
        samples: 1,
        tess: false,
        oit: false,
        edges: false,
    });
    let key_before = scene_key(&h.app);
    prepare(&h.app, &h.ctx);
    assert_eq!(scene_key(&h.app), key_before, "the same toolpaths, the same look: the scene is kept");
    let scene = crate::viewport::build_scene(&h.app);
    let overlay = scene.overlay.len();
    assert!(!scene.dashed.is_empty(), "the rapids are dashed lines in it");
    assert!(overlay > overlay_without, "the cuts are lines in the model scene: {overlay} vs {overlay_without}");
    let colours = painted(&h);
    assert!(!colours.contains(&cut) && !colours.contains(&rapid), "no move is painted again each frame: {colours:?}");
    // Hidden by its eye: the scene changes and holds none of it.
    set_ops_shown(&h.ctx, &[op.as_str()], false);
    prepare(&h.app, &h.ctx);
    assert_ne!(scene_key(&h.app), key_before);
    let hidden = crate::viewport::build_scene(&h.app);
    assert!(hidden.overlay.len() == overlay_without && hidden.dashed.is_empty());
}

/// A click takes the mark it is on, the nearest of two close together, and none beside them; of two
/// toolpaths' marks on one spot it takes the picked toolpath's.
#[test]
fn a_click_on_a_findings_mark_finds_its_toolpath_and_place() {
    use solidcraft_kernel::api::Vec3;
    let rect = egui::Rect::from_min_size(Pos2::ZERO, egui::vec2(800.0, 600.0));
    let cam = solidcraft_viewport::Camera { target: Vec3::new(20.0, 15.0, 20.0), ..Default::default() };
    let proj = Proj { cam, vp: cam.view_proj(4.0 / 3.0, 200.0), rect, bounds: None };
    let with = |operation: &str, at: &[Vec3]| ShownToolpath {
        operation: operation.into(),
        setup: "s".into(),
        paths: Default::default(),
        axis: None,
        findings: std::sync::Arc::new(at.iter().map(|at| ShownFinding { at: *at, kind: FindingKind::Other }).collect()),
        generate_time_s: 0.0,
        cut_time: Default::default(),
        probe_depth: None,
    };
    let (a, b) = (Vec3::new(20.0, 15.0, 20.0), Vec3::new(40.0, 15.0, 20.0));
    let drawn = [with("one", &[a, b]), with("two", &[a])];
    let on = |p: Vec3| proj.to_screen(p).expect("on screen");
    let found = |picked, at| mark_at(&drawn, picked, &proj, at);
    assert!((on(a) - on(b)).length() > 3.0 * FINDING_REACH);
    assert_eq!(found(None, on(b) + egui::vec2(FINDING_MARK, 0.0)), Some(("one".to_string(), [40.0, 15.0, 20.0])));
    assert_eq!(found(Some("two"), on(a)).map(|m| m.0).as_deref(), Some("two"));
    assert_eq!(found(Some("one"), on(a)).map(|m| m.0).as_deref(), Some("one"));
    assert_eq!(found(None, on(b) + egui::vec2(FINDING_REACH + 1.0, 0.0)), None);
    // What is normal for a toolpath has no mark: nothing is drawn there, so nothing takes the click.
    let mut calm = with("calm", &[a]);
    calm.findings = std::sync::Arc::new(vec![ShownFinding { at: a, kind: FindingKind::note("Retract raised to {}, over the stock left", &[5.0]) }]);
    assert_eq!(marked(&calm).count(), 0);
    assert_eq!(mark_at(&[calm], None, &proj, on(a)), None);
}
