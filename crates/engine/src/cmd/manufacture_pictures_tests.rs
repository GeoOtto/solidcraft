//! The setup sheet's pictures: the camera matches the view `cam-sheet` lays out, round shapes
//! face out, and a drawn setup shows its zero over everything, the stock see-through and the part
//! solid (plan step 2's checks, drawn by the CPU rasterizer whatever renderer another test has
//! installed).

use serde_json::Value;
use solidcraft_cam_sheet::pictures::{self as pic, Axes, ViewKind};
use solidcraft_derive::json;
use solidcraft_doc::manufacture::model::Stock;

use super::*;
use crate::Session;

fn run(s: &mut Session, id: &str, params: Value) -> Value {
    s.execute(id, &params).unwrap_or_else(|e| panic!("{id} {params}: {e}"))
}

fn end_mill(diameter: f64) -> Value {
    json!({
        "id": "em10", "number": 1, "length_offset": 1, "diameter_offset": 1,
        "kind": "flat_end_mill", "description": "10 mm 3 flute", "vendor": null, "product_id": null,
        "diameter": diameter, "corner_radius": 0.0, "tip_angle": null, "flute_length": 22.0,
        "shoulder_length": 25.0, "body_length": 40.0, "overall_length": 75.0, "shaft_diameter": 10.0,
        "flutes": 3, "thread_pitch": null, "material": "carbide", "coolant": "flood", "holder": null,
        "presets": []
    })
}

/// A 40 x 30 x 20 part with one face operation, in a box stock 10 mm bigger on every side and
/// 5 mm above, the zero at the stock's top front left corner. Returns the session, the setup's
/// id and the part's box (design coordinates).
fn plate() -> (Session, String, [[f64; 3]; 2]) {
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 40, "width": 30, "height": 20, "body_name": "Part"}));
    run(&mut s, "cam.tools.add", json!({"tools": [end_mill(10.0)]}));
    let setup = run(&mut s, "cam.setup.create", json!({"name": "OP10"}))["setup"].as_str().unwrap().to_string();
    let face = json!({"kind": "three_axis", "strategy": "face", "passes": {"top": 0.0, "bottom": -1.0, "stepdown": 1.0, "stepover": 7.0,
        "radial_stock_to_leave": 0.0, "axial_stock_to_leave": 0.0, "clearance_height": 15.0, "retract_height": 5.0,
        "ramp_angle": null, "lead_radius": 1.0}});
    run(
        &mut s,
        "cam.operation.create",
        json!({"setup": setup, "tool": "em10", "kind": face, "spindle_rpm": 9000.0, "cutting_feed": 600.0, "plunge_feed": 300.0}),
    );
    let world = s.world_state().unwrap();
    let mesh = world.body("Part").unwrap().mesh_uncached();
    let (mut lo, mut hi) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
    for p in &mesh.positions {
        for (k, c) in [p.x, p.y, p.z].into_iter().enumerate() {
            lo[k] = lo[k].min(c);
            hi[k] = hi[k].max(c);
        }
    }
    let m = std::sync::Arc::make_mut(&mut s.doc_mut().manufacture);
    let su = m.setups.iter_mut().find(|x| x.id == setup).unwrap();
    su.part_bodies = vec!["Part".into()];
    su.fixture_bodies.clear();
    su.workholding.clear();
    // The zero at the stock's top front left corner; the stock in WCS coordinates.
    let origin = [lo[0] - 10.0, lo[1] - 10.0, hi[2] + 5.0];
    su.wcs.origin = origin;
    su.wcs.x_axis = [1.0, 0.0, 0.0];
    su.wcs.z_axis = [0.0, 0.0, 1.0];
    let size = [hi[0] - lo[0] + 20.0, hi[1] - lo[1] + 20.0, hi[2] - lo[2] + 5.0];
    su.stock = Stock::Box { min: [0.0, 0.0, -size[2]], max: [size[0], size[1], 0.0], tenon: None };
    (s, setup, [lo, hi])
}

fn decode(png: &[u8]) -> image::RgbaImage {
    image::load_from_memory_with_format(png, image::ImageFormat::Png).unwrap().into_rgba8()
}

fn alpha(img: &image::RgbaImage, at: [f64; 2]) -> u8 {
    img.get_pixel(at[0].round() as u32, at[1].round() as u32)[3]
}

/// The most opaque pixel within `r` pixels of `at`.
fn alpha_near(img: &image::RgbaImage, at: [f64; 2], r: i64) -> u8 {
    let mut best = 0;
    for dx in -r..=r {
        for dy in -r..=r {
            let (x, y) = (at[0].round() as i64 + dx, at[1].round() as i64 + dy);
            if x >= 0 && y >= 0 && (x as u32) < img.width() && (y as u32) < img.height() {
                best = best.max(img.get_pixel(x as u32, y as u32)[3]);
            }
        }
    }
    best
}

#[test]
fn the_camera_sees_what_the_view_lays_out() {
    let identity = Axes::checked([0.0; 3], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]).unwrap();
    let c = std::f64::consts::FRAC_1_SQRT_2;
    // A 3+2 plane: turned 45 degrees about X, then 30 about the new Z.
    let tilted = {
        let (s30, c30) = (0.5f64, 3f64.sqrt() / 2.0);
        let x = [c30, s30 * c, s30 * c];
        let z = [0.0, -c, c];
        let y = [z[1] * x[2] - z[2] * x[1], z[2] * x[0] - z[0] * x[2], z[0] * x[1] - z[1] * x[0]];
        Axes::checked([5.0, 6.0, 7.0], x, y, z).unwrap()
    };
    let points = [[0.0, 0.0, 0.0], [100.0, 50.0, 25.0], [-20.0, 10.0, 40.0]];
    for axes in [identity, tilted] {
        for kind in [ViewKind::Iso, ViewKind::Top] {
            let view = pic::setup_view(&axes, &points, kind, 4.0 / 3.0).unwrap();
            let camera = camera_for(&view).unwrap_or_else(|| panic!("{kind:?} {axes:?}"));
            let (r, u, _) = camera.basis();
            assert!((r - v(view.right)).len2() < 1e-12 && (u - v(view.up)).len2() < 1e-12, "{kind:?}");
            assert!((camera.half_height() - view.half_height).abs() < 1e-9);
        }
    }
}

#[test]
fn a_turned_profile_faces_out() {
    // A cylinder, and a tube whose bore faces in.
    for profile in [vec![[0.0, 0.0], [5.0, 0.0], [5.0, 10.0], [0.0, 10.0]], vec![[2.0, 0.0], [5.0, 0.0], [5.0, 10.0], [2.0, 10.0], [2.0, 0.0]]] {
        let mesh = revolve(&profile, [1.0, 2.0, 0.0]);
        assert!(!mesh.triangles.is_empty());
        let mut faced = 0;
        for t in &mesh.triangles {
            let [a, b, c] = t.map(|i| mesh.positions[i as usize]);
            let n = (b - a).cross(c - a);
            if n.len2() < 1e-18 {
                continue;
            }
            assert!(n.dot(mesh.normals[t[0] as usize]) > 0.0, "a triangle winds against its normal");
            faced += 1;
        }
        assert!(faced > 0);
    }
    // Hostile sizes draw nothing rather than panic.
    let mut scene = Scene::default();
    let axes = Axes::checked([0.0; 3], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]).unwrap();
    assert!(round(&mut scene, &[[0.0, 0.0], [f64::NAN, 1.0]], &axes, [0.0; 3], Rgb(0, 0, 0), 1.0).is_err());
    assert!(round(&mut scene, &[[0.0, 0.0], [-1.0, 1.0]], &axes, [0.0; 3], Rgb(0, 0, 0), 1.0).is_err());
    assert!(round(&mut scene, &[[0.0, 0.0]], &axes, [0.0; 3], Rgb(0, 0, 0), 1.0).is_err());
}

#[test]
fn a_setup_picture_shows_the_zero_on_top_the_stock_see_through_and_the_part_solid() {
    let (s, setup, [lo, hi]) = plate();
    let su = s.doc.manufacture.setups.iter().find(|x| x.id == setup).unwrap().clone();
    let made = make_with(&s, &su, "OP10 PLATE", &|| false, None);
    assert_eq!(made.setup.as_deref(), Some("OP10 PLATE setup.png"), "{:?}", made.warnings);
    assert_eq!(made.top.as_deref(), Some("OP10 PLATE top.png"));
    assert_eq!(made.tools.get("em10").map(String::as_str), Some("OP10 PLATE T1.png"));
    let built = setup_scene(&s, &su).unwrap();
    let size = [f64::from(SETUP_SIZE[0]), f64::from(SETUP_SIZE[1])];
    for (kind, name) in [(ViewKind::Iso, "OP10 PLATE setup.png"), (ViewKind::Top, "OP10 PLATE top.png")] {
        let png = &made.files.iter().find(|(n, _)| n == name).unwrap().1;
        let img = decode(png);
        assert_eq!((img.width(), img.height()), (SETUP_SIZE[0], SETUP_SIZE[1]));
        assert_eq!(img.get_pixel(0, 0)[3], 0, "{name}: the corner is clear");
        let view = pic::setup_view(&built.axes, &built.points, kind, size[0] / size[1]).unwrap();
        let at = |p: [f64; 3]| pic::pixel(&view, size, p);
        // The zero sits inside the stock's top face's corner, and still shows.
        let zero = at(su.wcs.origin);
        assert!(alpha_near(&img, zero, 2) > 240, "{name}: the zero is drawn over the stock");
        // The part's top face's middle: solid.
        let part_top = [(lo[0] + hi[0]) / 2.0, (lo[1] + hi[1]) / 2.0, hi[2]];
        assert!(alpha(&img, at(part_top)) > 250, "{name}: the part is solid");
        // Stock alone: beside the part, 5 mm in from the stock's edge, on its top face.
        let stock_only = [lo[0] - 5.0, (lo[1] + hi[1]) / 2.0, hi[2] + 5.0];
        let a = alpha(&img, at(stock_only));
        assert!((25..=153).contains(&a), "{name}: the stock is see-through ({a})");
        if kind == ViewKind::Top {
            let x_tip = at([su.wcs.origin[0] + 10.0, su.wcs.origin[1], su.wcs.origin[2]]);
            assert!(x_tip[0] > zero[0] + 5.0 && (x_tip[1] - zero[1]).abs() < 1.0, "the top view's X points right");
        }
    }
}

/// A side setup (3+2 or a part on its end): the work Z along design +X, X along design +Y, the
/// zero on the middle of the stock's top. Box and round stock must land around the part, so a
/// mix-up of frames in `placed` or `round` shows as stock beside the part, or none over it.
#[test]
fn a_turned_zero_puts_box_and_round_stock_around_the_part() {
    let (mut s, setup, [lo, hi]) = plate();
    let (cy, cz) = ((lo[1] + hi[1]) / 2.0, (lo[2] + hi[2]) / 2.0);
    let (hw, hh, len) = ((hi[1] - lo[1]) / 2.0, (hi[2] - lo[2]) / 2.0, hi[0] - lo[0] + 15.0);
    let origin = [hi[0] + 5.0, cy, cz];
    // Design point of a WCS point: x along design +Y, y along design +Z, z along design +X.
    let design = |w: [f64; 3]| [origin[0] + w[2], origin[1] + w[0], origin[2] + w[1]];
    let reach = (hw * hw + hh * hh).sqrt();
    let stocks = [
        // (stock, a WCS point in stock only, a WCS point outside the stock)
        (
            Stock::Box { min: [-hw - 10.0, -hh - 10.0, -len], max: [hw + 10.0, hh + 10.0, 0.0], tenon: None },
            [-hw - 5.0, 0.0, 0.0],
            [-hw - 15.0, 0.0, 0.0],
        ),
        (
            Stock::Cylinder { center: [0.0, 0.0, 0.0], radius: reach + 7.0, z_min: -len, z_max: 0.0 },
            [-reach - 4.0, 0.0, 0.0],
            [-reach - 12.0, 0.0, 0.0],
        ),
    ];
    let size = [f64::from(SETUP_SIZE[0]), f64::from(SETUP_SIZE[1])];
    for (stock, stock_only, outside) in stocks {
        let su = {
            let m = std::sync::Arc::make_mut(&mut s.doc_mut().manufacture);
            let su = m.setups.iter_mut().find(|x| x.id == setup).unwrap();
            su.wcs.origin = origin;
            su.wcs.x_axis = [0.0, 1.0, 0.0];
            su.wcs.z_axis = [1.0, 0.0, 0.0];
            su.stock = stock.clone();
            su.clone()
        };
        let made = make_with(&s, &su, "OP20 SIDE", &|| false, None);
        assert!(made.setup.is_some() && made.top.is_some(), "{stock:?}: {:?}", made.warnings);
        let built = setup_scene(&s, &su).unwrap();
        for (kind, name) in [(ViewKind::Iso, "OP20 SIDE setup.png"), (ViewKind::Top, "OP20 SIDE top.png")] {
            let img = decode(&made.files.iter().find(|(n, _)| n == name).unwrap().1);
            let view = pic::setup_view(&built.axes, &built.points, kind, size[0] / size[1]).unwrap();
            let at = |p: [f64; 3]| pic::pixel(&view, size, p);
            assert!(alpha_near(&img, at(origin), 2) > 240, "{stock:?} {name}: the zero shows");
            // The part's face under the zero (design +X end), beside the triad: solid.
            assert!(alpha(&img, at([hi[0], cy - 5.0, cz - 5.0])) > 250, "{stock:?} {name}: the part is solid");
            let a = alpha(&img, at(design(stock_only)));
            assert!((25..=153).contains(&a), "{stock:?} {name}: stock beside the part is see-through ({a})");
            if kind == ViewKind::Top {
                assert_eq!(alpha(&img, at(design(outside))), 0, "{stock:?}: nothing past the stock's edge");
                let x_tip = at(design([10.0, 0.0, 0.0]));
                let zero = at(origin);
                assert!(x_tip[0] > zero[0] + 5.0 && (x_tip[1] - zero[1]).abs() < 1.0, "{stock:?}: the top view's X points right");
            }
        }
    }
}

#[test]
fn a_tool_picture_stands_upright_and_a_tool_without_sizes_has_none() {
    let (mut s, setup, _) = plate();
    let su = s.doc.manufacture.setups.iter().find(|x| x.id == setup).unwrap().clone();
    let tool = s.doc.manufacture.tools.iter().find(|t| t.id == "em10").unwrap().clone();
    let (png, note) = draw_tool(&tool, None).unwrap();
    assert!(note.is_none());
    let img = decode(&png);
    assert_eq!((img.width(), img.height()), (TOOL_SIZE[0], TOOL_SIZE[1]));
    assert_eq!(img.get_pixel(0, 0)[3], 0);
    // Taller than wide: the tool stands up.
    let drawn: Vec<(u32, u32)> = img.enumerate_pixels().filter(|(_, _, p)| p[3] > 32).map(|(x, y, _)| (x, y)).collect();
    let (w, h) = (
        drawn.iter().map(|p| p.0).max().unwrap() - drawn.iter().map(|p| p.0).min().unwrap(),
        drawn.iter().map(|p| p.1).max().unwrap() - drawn.iter().map(|p| p.1).min().unwrap(),
    );
    assert!(h > 2 * w, "{w} x {h}");
    // A diameter that is not a number: no picture, said, and the setup's pictures still drawn.
    let m = std::sync::Arc::make_mut(&mut s.doc_mut().manufacture);
    m.tools.iter_mut().for_each(|t| t.diameter = f64::NAN);
    let made = make_with(&s, &su, "OP10 PLATE", &|| false, None);
    assert!(made.tools.is_empty());
    assert!(made.warnings.iter().any(|w| w.starts_with("No picture of T1")), "{:?}", made.warnings);
    assert!(made.setup.is_some() && made.top.is_some());
}

#[test]
fn stopped_pictures_and_a_stem_that_is_no_file_name_draw_nothing() {
    let (s, setup, _) = plate();
    let su = s.doc.manufacture.setups.iter().find(|x| x.id == setup).unwrap().clone();
    let stopped = make_with(&s, &su, "OP10", &|| true, None);
    assert!(stopped.files.is_empty() && stopped.setup.is_none());
    assert!(stopped.warnings.iter().any(|w| w == "The pictures were stopped"));
    let bad = make_with(&s, &su, "a/b", &|| false, None);
    assert!(bad.files.is_empty());
    // A picture dropped (its file not written) is named nowhere.
    let mut made = make_with(&s, &su, "OP10", &|| false, None);
    made.drop_file("OP10 setup.png");
    made.drop_file("OP10 T1.png");
    assert!(made.setup.is_none() && made.tools.is_empty() && made.top.is_some());
}
