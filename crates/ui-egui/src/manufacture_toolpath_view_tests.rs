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
fn generated(h: &mut Harness) -> String {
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
    assert!(colours.contains(&t.accent), "cuts in the accent colour");
    assert!(colours.contains(&t.warning), "rapids in the warning colour");
    set_picked(&h.ctx, Some(op.clone()));
    assert_eq!(picked(&h.ctx), Some(op.clone()));
    let colours = painted(&h);
    assert!(colours.iter().all(|c| *c == t.sel_edge), "the picked operation in the selection colour");
    set_picked(&h.ctx, None);
    set_shown(&h.ctx, false);
    assert!(painted(&h).is_empty());
    set_shown(&h.ctx, true);
    assert!(!painted(&h).is_empty());
    // Editing the operation leaves its old toolpath undrawn until it is generated again.
    h.app.run("cam.operation.update", json!({"operation": op, "cutting_feed": 900.0})).unwrap();
    assert!(painted(&h).is_empty());
    h.app.run("cam.operation.generate", json!({"operation": op})).unwrap();
    assert!(!painted(&h).is_empty());
    // Coloured by feed only while the window's tick box is on: cuts leave the accent colour for
    // the feed scale, rapids keep theirs, and the legend corner gets the key.
    assert!(feed_legend(&h.app).is_none());
    crate::manufacture_window::open(&mut h.app);
    assert!(feed_legend(&h.app).is_none(), "off until ticked");
    if let Some(w) = h.app.manufacture.as_mut() {
        w.feed_colours = true;
    }
    let colours = painted(&h);
    assert!(colours.contains(&t.warning) && !colours.contains(&t.accent), "{colours:?}");
    assert!(colours.iter().any(|c| *c != t.warning), "cuts drawn in the feed scale: {colours:?}");
    let (_, _, rows) = feed_legend(&h.app).expect("a key while coloured by feed");
    assert_eq!(rows.len(), 3);
    h.app.manufacture = None;
    assert!(feed_legend(&h.app).is_none(), "the window closed, plain colours again");
}

#[test]
fn the_last_generate_marks_the_operations_it_could_not_make() {
    let ctx = egui::Context::default();
    let failed = Ok(json!({"generated": [{"operation": "op-1"}], "failed": [{"operation": "op-2", "error": "pick the holes"}]}));
    note_generate(&ctx, &json!({"setup": "setup-1"}), &failed);
    assert_eq!(failure(&ctx, "op-2").as_deref(), Some("pick the holes"));
    assert_eq!(failure(&ctx, "op-1"), None);
    note_generate(&ctx, &json!({"operation": "op-1"}), &Err("its tool is not in the program".into()));
    assert_eq!(failure(&ctx, "op-1").as_deref(), Some("its tool is not in the program"));
    note_generate(&ctx, &json!({"operation": "op-2"}), &Ok(json!({"generated": [{"operation": "op-2"}], "failed": []})));
    assert_eq!(failure(&ctx, "op-2"), None);
    assert!(failure(&ctx, "op-1").is_some());
}

#[test]
fn every_kind_of_finding_reads_in_words_with_its_numbers() {
    use solidcraft_engine::doc::manufacture::model::FindingKind;
    // Angles in whole degrees, lengths in millimetres to two places.
    let corner = finding_text(&FindingKind::CornerEngagement { angle: std::f64::consts::FRAC_PI_2, area: 1.0, bound_area: 0.5 });
    assert_eq!(corner, tr!("ui.cam.finding.corner_engagement", angle = "90").to_string());
    let over =
        finding_text(&FindingKind::EngagementOverLimit { angle: std::f64::consts::FRAC_PI_3, limit: std::f64::consts::FRAC_PI_6, length: 2.5 });
    assert_eq!(over, tr!("ui.cam.finding.engagement_over_limit", angle = "60", limit = "30", length = "2.50").to_string());
    assert_eq!(finding_text(&FindingKind::NoEntry { helix_diameter: 3.0 }), tr!("ui.cam.finding.no_entry", diameter = "3.00").to_string());
    assert_eq!(finding_text(&FindingKind::TooNarrow { needs: 6.0 }), tr!("ui.cam.finding.too_narrow", needs = "6.00").to_string());
    assert_eq!(finding_text(&FindingKind::Unreached), tr!("ui.cam.finding.unreached").to_string());
    assert_eq!(finding_text(&FindingKind::Other), tr!("ui.cam.finding.other").to_string());
    use solidcraft_engine::doc::manufacture::model::EntryKind;
    let entry = |entry| finding_text(&FindingKind::NotCentreCutting { entry });
    assert_eq!(entry(EntryKind::Plunge), tr!("ui.cam.finding.not_centre_cutting_plunge").to_string());
    assert_eq!(entry(EntryKind::Ramp), tr!("ui.cam.finding.not_centre_cutting_ramp").to_string());
    assert_eq!(entry(EntryKind::Helix), tr!("ui.cam.finding.not_centre_cutting_helix").to_string());
    assert_eq!(finding_text(&FindingKind::EntryAssumesCleared), tr!("ui.cam.finding.entry_assumes_cleared").to_string());
    assert_eq!(
        finding_text(&FindingKind::EditLeftUncut { edit: "e1".into(), length: 12.5 }),
        tr!("ui.cam.finding.edit_left_uncut", length = "12.50").to_string()
    );
    assert_eq!(finding_text(&FindingKind::HolderLimited { lift: 3.5 }), tr!("ui.cam.finding.holder_limited", lift = "3.50").to_string());
    assert_eq!(
        finding_text(&FindingKind::RestSkipped { operation: "Rough".into(), why: "no face".into() }),
        tr!("ui.cam.finding.rest_skipped", operation = "Rough").to_string()
    );
}

#[test]
fn a_clicked_finding_is_framed_in_the_view_and_ringed_larger() {
    let mut h = Harness::new();
    let op = generated(&mut h);
    let f = ShownFinding { at: solidcraft_kernel::api::Vec3::new(100.0, 50.0, 20.0), kind: FindingKind::Unreached };
    assert_eq!(focused(&h.ctx), None);
    // At once, not animated, so the camera can be read right after.
    h.app.preferences.look_at_anim = false;
    let before = h.app.cam;
    let ctx = h.ctx.clone();
    show_finding(&mut h.app, &ctx, &op, 0, &f);
    assert_eq!(focused(&h.ctx), Some((op, 0)));
    // The view is aimed at the spot (the fit settles on the box round it, so within its size).
    let to = h.app.cam;
    let dist2 = |p: solidcraft_kernel::api::Vec3| {
        let d = p - f.at;
        d.x * d.x + d.y * d.y + d.z * d.z
    };
    assert!(dist2(to.target) < dist2(before.target), "{:?} vs {:?}", to.target, before.target);
    assert!(dist2(to.target) < 12.0 * 12.0, "{:?} vs {:?}", to.target, f.at);
}

#[test]
fn feeds_run_from_the_slow_end_of_the_scale_to_the_fast_end() {
    use solidcraft_engine::cmd::manufacture_toolpath::DisplayPath;
    let t = Tokens::get();
    let path = |rapid: bool, feed: f64| DisplayPath { rapid, feed, points: Vec::new() };
    let tp = ShownToolpath {
        operation: "op".into(),
        setup: "s".into(),
        paths: std::sync::Arc::new(vec![path(true, 0.0), path(false, 300.0), path(false, 1200.0), path(false, 600.0), path(false, f64::NAN)]),
        axis: None,
        findings: std::sync::Arc::new(Vec::new()),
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
