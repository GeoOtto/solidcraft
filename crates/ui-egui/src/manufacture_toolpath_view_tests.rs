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
    let colours = painted(&h);
    let (cut, rapid) = (role_colour(&t, ShownRole::Cut), role_colour(&t, ShownRole::Rapid));
    assert!(colours.contains(&cut), "cuts in the cutting colour");
    assert!(colours.contains(&rapid), "rapids in their own colour");
    assert_ne!(cut, rapid);
    // Each kind of move its own colour, only cutting blue (George, 2026-12-11).
    let colours_of: std::collections::HashSet<_> = t.toolpath_moves.iter().collect();
    assert_eq!(colours_of.len(), t.toolpath_moves.len(), "every kind of move its own colour");
    let roles = roles_in(&solidcraft_engine::cmd::manufacture_toolpath::shown_toolpaths(&h.app.session));
    assert!(roles.contains(&ShownRole::Cut) && roles.contains(&ShownRole::Rapid), "{roles:?}");
    // Picked alone, it keeps its colours: it stands out only among others.
    set_picked(&h.ctx, Some(op.clone()));
    assert_eq!(picked(&h.ctx), Some(op.clone()));
    let colours = painted(&h);
    assert!(colours.contains(&cut) && !colours.contains(&faded(cut)), "{colours:?}");
    set_picked(&h.ctx, None);
    set_shown(&h.ctx, false);
    assert!(painted(&h).is_empty());
    set_shown(&h.ctx, true);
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
fn every_kind_of_finding_reads_in_words_with_its_numbers() {
    use solidcraft_engine::doc::manufacture::model::FindingKind;
    // Angles in whole degrees, lengths in millimetres to two places.
    let corner = finding_text(&FindingKind::CornerEngagement { angle: std::f64::consts::FRAC_PI_2, area: 1.0, bound_area: 0.5 });
    assert_eq!(corner, tr!("ui.cam.finding.corner_engagement", angle = "90").to_string());
    let over = finding_text(&FindingKind::EngagementOverLimit {
        angle: std::f64::consts::FRAC_PI_3,
        limit: std::f64::consts::FRAC_PI_6,
        length: 2.5,
        spots: 1,
        longest: 0.0,
    });
    assert_eq!(over, tr!("ui.cam.finding.engagement_over_limit", angle = "60", limit = "30", length = "2.50").to_string());
    // Several short stretches folded together read as spots, with the longest.
    let spots = finding_text(&FindingKind::EngagementOverLimit {
        angle: std::f64::consts::FRAC_PI_3,
        limit: std::f64::consts::FRAC_PI_6,
        length: 9.0,
        spots: 4,
        longest: 3.0,
    });
    assert_eq!(
        spots,
        tr!("ui.cam.finding.engagement_over_limit_spots", spots = "4", longest = "3.00", length = "9.00", angle = "60", limit = "30").to_string()
    );
    assert_eq!(finding_text(&FindingKind::NoEntry { helix_diameter: 3.0 }), tr!("ui.cam.finding.no_entry", diameter = "3.00").to_string());
    assert_eq!(finding_text(&FindingKind::TooNarrow { needs: 6.0 }), tr!("ui.cam.finding.too_narrow", needs = "6.00").to_string());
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
        tr!("ui.cam.finding.edit_left_uncut", edit = "e1", length = "12.50").to_string()
    );
    assert_eq!(
        finding_text(&FindingKind::FixtureBlocked { fixture: "vise".into(), length: 12.5 }),
        tr!("ui.cam.finding.fixture_blocked", fixture = "vise", length = "12.50").to_string()
    );
    assert_eq!(
        finding_text(&FindingKind::FixtureUnchecked { fixture: "clamp".into(), reason: "its model is missing".into() }),
        tr!("ui.cam.finding.fixture_unchecked", fixture = "clamp", reason = "its model is missing").to_string()
    );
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
    const IN: f64 = 25.4;
    let mut h = Harness::new();
    h.app.preferences.default_units = "in".into();
    h.app.run("document.units", json!({"units": "in"})).unwrap();
    h.app.run("solid.box", json!({"length": 6, "width": 4, "height": 1, "body_name": "Part"})).unwrap();
    let mut half = tool();
    for (key, inches) in [
        ("diameter", 0.5),
        ("shaft_diameter", 0.5),
        ("flute_length", 1.0),
        ("shoulder_length", 1.125),
        ("body_length", 1.75),
        ("overall_length", 3.0),
    ] {
        half[key] = json!(inches * IN);
    }
    half["description"] = json!("1/2 in end mill");
    h.app.run("cam.tools.add", json!({"tools": [half]})).unwrap();
    // On a machine, so its rapids are in the time.
    let setup = json!({"part_bodies": ["Part"], "machine": "haas-vf-2ss", "stock_around": {"side": 0.125 * IN, "top": 0.05 * IN}});
    let setup = h.app.run("cam.setup.create", setup).unwrap()["setup"].as_str().unwrap().to_string();
    let mut face = |stepover: f64| {
        let passes = json!({"top": 1.05 * IN, "bottom": IN, "stepdown": 0.05 * IN, "stepover": stepover * IN, "radial_stock_to_leave": 0.0,
            "axial_stock_to_leave": 0.0, "clearance_height": 2.0 * IN, "retract_height": 1.25 * IN, "ramp_angle": null, "lead_radius": 0.0});
        let op = json!({"setup": setup, "tool": "T1", "kind": {"kind": "three_axis", "strategy": "face", "passes": passes},
            "spindle_rpm": 8000.0, "cutting_feed": 60.0 * IN, "plunge_feed": 20.0 * IN});
        h.app.run("cam.operation.create", op).unwrap()["operation"].as_str().unwrap().to_string()
    };
    let op = face(0.35);
    face(0.25);
    h.app.run("cam.operation.generate", json!({"operation": op})).unwrap();
    // 13 passes .35 apart, each about 7 in long at 60 in/min: a minute and a half, with the rapids.
    let time = shown_toolpaths(&h.app.session)[0].cut_time;
    assert!((70.0..150.0).contains(&time.feed_s) && time.rapid_s.is_some_and(|r| r > 0.0), "{time:?}");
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
    let roles = roles_in(&drawn_toolpaths(&h.app));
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
    // An out-of-date toolpath is still drawn, faded: its colours stay in the key.
    h.app.run("cam.operation.update", json!({"operation": op, "cutting_feed": 900.0})).unwrap();
    assert!(drawn_toolpaths(&h.app).is_empty() && !out_of_date(&h.app).is_empty());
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
        cut_time: CutTime::default(),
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

/// On a graphics card a toolpath's moves are lines in the model scene, its rapids dashed, made
/// once and kept while the camera moves. Projecting and making every point again in every frame
/// made an orbit or zoom choppy (George, 2026-12-17).
#[test]
fn on_a_graphics_card_the_moves_are_kept_in_the_model_scene() {
    let mut h = Harness::new();
    generated(&mut h);
    let t = Tokens::get();
    let (cut, rapid) = (role_colour(&t, ShownRole::Cut), role_colour(&t, ShownRole::Rapid));
    // Without a card, as in the other tests, every move is painted.
    let colours = painted(&h);
    assert!(colours.contains(&cut) && colours.contains(&rapid));
    h.app.viewport.gpu = Some(crate::gpu::GpuTarget {
        format: egui_wgpu::wgpu::TextureFormat::Rgba8Unorm,
        depth: None,
        samples: 1,
        tess: false,
        oit: false,
        edges: false,
    });
    set_shown(&h.ctx, false);
    prepare(&h.app, &h.ctx);
    assert_eq!(scene_key(&h.app), 0, "hidden: nothing of it in the scene");
    let without = crate::viewport::build_scene(&h.app).overlay.len();
    set_shown(&h.ctx, true);
    prepare(&h.app, &h.ctx);
    let key = scene_key(&h.app);
    assert_ne!(key, 0);
    let scene = crate::viewport::build_scene(&h.app);
    assert!(!scene.dashed.is_empty(), "the rapids are dashed lines in it");
    assert!(scene.overlay.len() > without, "the cuts are lines in it");
    let colours = painted(&h);
    assert!(!colours.contains(&cut) && !colours.contains(&rapid), "no move is painted again each frame: {colours:?}");
    prepare(&h.app, &h.ctx);
    assert_eq!(scene_key(&h.app), key, "the same toolpaths, the same look: the scene is kept");
}

/// A job opened again with live updates off has the toolpaths its file kept, with nobody asking.
#[test]
fn a_job_opened_with_live_updates_off_has_the_toolpaths_it_was_saved_with() {
    use solidcraft_engine::cmd::manufacture_toolpath::operations_without_toolpath;
    let mut h = Harness::new();
    let op = generated(&mut h);
    let dir = std::env::temp_dir().join(format!("mm_opened_with_toolpaths_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("job.sc");
    h.app.run("file.save", json!({"path": file})).unwrap();
    h.app.run("doc.open", json!({"path": file})).unwrap();
    assert_eq!(operations_without_toolpath(&h.app.session), std::slice::from_ref(&op));
    crate::manufacture_window::open(&mut h.app);
    if let Some(w) = h.app.manufacture.as_mut() {
        w.live_on = false;
    }
    let from = std::time::Instant::now();
    while !operations_without_toolpath(&h.app.session).is_empty() && from.elapsed().as_secs() < 60 {
        h.frames(1);
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let shown = shown_toolpaths(&h.app.session);
    assert!(shown.len() == 1 && shown[0].operation == op, "{}", shown.len());
    let _ = std::fs::remove_dir_all(dir);
}
