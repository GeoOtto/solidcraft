//! Fixture solids from a STEP model, the obstacles made of them, the part check against what the
//! jaws hold, and the dovetail blank's volume against the hand formula.

use cad_geom::det::DetMath;
use serde_json::Value;
use solidcraft_derive::json;
use solidcraft_doc::manufacture::model::{
    FixtureConfig, FixtureDef, FixtureKind, FixturePart, FixtureUse, Frame, ModelRef, Opening, Parallels, PartRole, QuarterTurn, Seat, Setup, Slide,
    Stock, StockAxis, Tenon,
};
use solidcraft_math::Vec3;

use super::*;
use crate::Session;
use crate::cmd::manufacture_fixture_view::shown_fixtures;

fn run(s: &mut Session, id: &str, params: Value) -> Value {
    s.execute(id, &params).unwrap_or_else(|e| panic!("{id} {params}: {e}"))
}

pub(crate) fn folder() -> tempfile::TempDir {
    tempfile::Builder::new().prefix("solidcraft-fixture-solids-").tempdir_in(solidcraft_io::vfs::temp_dir()).unwrap_or_else(|e| panic!("{e}"))
}

/// A vise of three boxes, written as `vise.step` in `dir`: the base below the jaw floor (z 50), the
/// fixed jaw behind y = 0, the moving jaw from y 50 (the drawn opening), jaws 40 high, 120 long.
/// Returns the file's hash.
pub(crate) fn write_vise(dir: &std::path::Path) -> String {
    write_vise_less(dir, &[])
}

/// [`write_vise`] with a block taken out of the body named: its corner and size.
pub(crate) fn write_vise_less(dir: &std::path::Path, cuts: &[(&str, [i32; 3], [i32; 3])]) -> String {
    let mut s = Session::default();
    for (name, corner, size) in
        [("Body", [-60, -40, 0], [120, 130, 50]), ("Fixed", [-60, -20, 50], [120, 20, 40]), ("Moving", [-60, 50, 50], [120, 20, 40])]
    {
        run(
            &mut s,
            "solid.box",
            json!({"length": size[0], "width": size[1], "height": size[2], "corner": corner, "operation": "new_body", "body_name": name}),
        );
    }
    for (name, corner, size) in cuts {
        let block = json!({"length": size[0], "width": size[1], "height": size[2], "corner": corner, "operation": "cut", "targets": [name]});
        run(&mut s, "solid.box", block);
    }
    let path = dir.join("vise.step");
    run(&mut s, "file.export", json!({"path": path.to_string_lossy()}));
    alone(&path)
}

/// Makes the STEP file at `path` another file than every other test's: a design that holds a vise's
/// text can stand in for its file, also in a test that runs beside it. Returns its hash.
fn alone(path: &std::path::Path) -> String {
    static COUNT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let mut text = std::fs::read_to_string(path).unwrap();
    text.push_str(&format!("/* {} */\n", COUNT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
    std::fs::write(path, &text).unwrap();
    sha256_hex(text.as_bytes())
}

/// A vise whose bed and the housing behind its fixed jaw are one body, with a nut on the bed
/// between the jaws, written into `dir`; with the design it is drawn in.
pub(crate) fn vise_with_housing(dir: &std::path::Path) -> (FixtureDef, Session) {
    let mut s = Session::default();
    let mut run = |id: &str, p: Value| s.execute(id, &p).unwrap_or_else(|e| panic!("{id} {p}: {e}"));
    let mut block = |name: &str, corner: [f64; 3], size: [f64; 3]| {
        let size = json!({"length": size[0], "width": size[1], "height": size[2], "corner": corner, "operation": "new_body", "body_name": name});
        run("solid.box", size);
    };
    // Bed at z 50 with the housing 28.5 over it behind the fixed jaw, and a nut standing 21.6 up
    // between the jaws, from y 10.
    block("Body", [-60.0, -90.0, 0.0], [120.0, 200.0, 50.0]);
    block("Housing", [-60.0, -90.0, 50.0], [120.0, 60.0, 28.5]);
    block("Fixed", [-60.0, -20.0, 50.0], [120.0, 20.0, 40.0]);
    block("Moving", [-60.0, 50.0, 50.0], [120.0, 20.0, 40.0]);
    block("Nut", [-60.0, 10.0, 0.0], [120.0, 30.0, 71.6]);
    run("solid.combine", json!({"operation": "join", "target": "Body", "tools": ["Housing"]}));
    let path = dir.join("vise.step");
    run("file.export", json!({"path": path.to_string_lossy()}));
    let mut def = vise(&alone(&path));
    if let Some(part) = def.parts.iter_mut().find(|p| p.role == PartRole::Base) {
        part.bodies.push("Nut".into());
    }
    (def, s)
}

pub(crate) fn vise(sha256: &str) -> FixtureDef {
    FixtureDef {
        proshop: None,
        id: "vise".into(),
        name: "Vise".into(),
        kind: FixtureKind::Vise,
        source: "test boxes".into(),
        model: ModelRef { path: "vise.step".into(), sha256: sha256.into() },
        parts: vec![
            FixturePart { name: "base".into(), bodies: vec!["Body".into()], role: PartRole::Base },
            FixturePart { name: "fixed".into(), bodies: vec!["Fixed".into()], role: PartRole::FixedJaw },
            FixturePart { name: "moving".into(), bodies: vec!["Moving".into()], role: PartRole::MovingJaw },
        ],
        slide: Some(Slide { axis: [0.0, 1.0, 0.0], model_opening: 50.0, open_max: 200.0, centering: false }),
        jaw_sets: vec![],
        seat: Some(Seat {
            frame: Frame { origin: [0.0, 0.0, 50.0], x_axis: [1.0, 0.0, 0.0], z_axis: [0.0, 0.0, 1.0] },
            jaw_height: 40.0,
            jaw_width: None,
        }),
        mounts: vec![],
        stations: vec![],
        min_grip: None,
        dovetail: None,
        configs: vec![],
        datums: vec![],
        nickname: None,
    }
}

pub(crate) fn plain() -> FixtureConfig {
    FixtureConfig {
        name: String::new(),
        jaw_set: None,
        plain_jaws: false,
        gripper: false,
        opening: Opening::ToStock,
        grip: None,
        turn: QuarterTurn::R0,
        on: None,
        parallels: None,
        cut: None,
        reversed: None,
    }
}

/// A setup with the default WCS (the design's), `stock`, and the vise in `config`.
pub(crate) fn setup(stock: Stock, def: FixtureDef, config: FixtureConfig) -> Setup {
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 40, "width": 30, "height": 20, "body_name": "Part"}));
    run(&mut s, "cam.setup.create", json!({}));
    let mut setup = s.doc.manufacture.setups[0].clone();
    setup.stock = stock;
    setup.workholding = vec![FixtureUse { id: String::new(), def, config, at: None, offset: None, idle: false, group: None, joined: None, joint: None, piece: None, jaws: None }];
    setup
}

fn near(a: Vec3, b: [f64; 3]) -> bool {
    (a.x - b[0]).abs() < 1e-6 && (a.y - b[1]).abs() < 1e-6 && (a.z - b[2]).abs() < 1e-6
}

#[test]
fn a_vises_bodies_are_read_and_moved_round_the_stock() {
    let dir = folder();
    let hash = write_vise(dir.path());
    // 60 x 50 x 30 stock from z -30 to 0; the jaws close on its 50 mm (opening 50, as drawn) and
    // grip all 40 mm: the jaw floor at the stock's bottom, the vise frame at (30, 0, -80).
    let st = setup(Stock::Box { min: [0.0, 0.0, -30.0], max: [60.0, 50.0, 0.0], tenon: None }, vise(&hash), plain());
    let solids = fixture_solids(&st, Some(dir.path()), None, &|| false).unwrap();
    assert!(solids.unchecked.is_empty(), "{:?}", solids.unchecked);
    assert_eq!(solids.solids.len(), 3);
    let bounds = |name: &str| solids.solids.iter().find(|s| s.body == name).unwrap().solid.exact_bounds().unwrap();
    let fixed = bounds("Fixed");
    assert!(near(fixed.min, [-30.0, -20.0, -30.0]) && near(fixed.max, [90.0, 0.0, 10.0]), "{fixed:?}");
    let moving = bounds("Moving");
    assert!(near(moving.min, [-30.0, 50.0, -30.0]) && near(moving.max, [90.0, 70.0, 10.0]), "{moving:?}");
    let base = bounds("Body");
    assert!(near(base.min, [-30.0, -40.0, -80.0]) && near(base.max, [90.0, 90.0, -30.0]), "{base:?}");

    // As obstacles: inside the fixed jaw is below 0, the stock's middle is clear of every jaw.
    let obstacles = fixture_obstacles(&solids).unwrap();
    assert_eq!(obstacles.len(), 1);
    let (id, vise) = &obstacles[0];
    assert_eq!(id, "vise");
    assert!(vise.signed_distance(Vec3::new(30.0, -10.0, -10.0)).unwrap() < 0.0);
    let middle = vise.signed_distance(Vec3::new(30.0, 25.0, -10.0)).unwrap();
    assert!(middle > 0.0 && middle <= 25.0 + 1e-6, "{middle}");
}

#[test]
fn parallels_are_box_obstacles() {
    let dir = folder();
    let hash = write_vise(dir.path());
    let config = FixtureConfig { parallels: Some(Parallels { height: 25.0, fixed_thickness: 3.0, moving_thickness: 6.0, length: None }), ..plain() };
    let st = setup(Stock::Box { min: [0.0, 0.0, -30.0], max: [60.0, 50.0, 0.0], tenon: None }, vise(&hash), config);
    let solids = fixture_solids(&st, Some(dir.path()), None, &|| false).unwrap();
    let obstacles = fixture_obstacles(&solids).unwrap();
    assert_eq!(obstacles.len(), 3);
    // The fixed-jaw parallel: y 0 to 3, z -55 to -30.
    assert!(obstacles[1].1.signed_distance(Vec3::new(30.0, 1.5, -40.0)).unwrap() < 0.0);
    assert!(obstacles[2].1.signed_distance(Vec3::new(30.0, 47.0, -40.0)).unwrap() < 0.0);
    assert!(obstacles[1].1.signed_distance(Vec3::new(30.0, 25.0, -40.0)).unwrap() > 0.0);
}

#[test]
fn a_fixture_whose_model_cant_be_read_is_unchecked_never_absent() {
    let dir = folder();
    let hash = write_vise(dir.path());
    let stock = Stock::Box { min: [0.0, 0.0, -30.0], max: [60.0, 50.0, 0.0], tenon: None };
    let unchecked = |def: FixtureDef, folder: Option<&std::path::Path>| {
        let s = fixture_solids(&setup(stock.clone(), def, plain()), folder, None, &|| false).unwrap();
        assert!(s.solids.is_empty());
        assert_eq!(s.unchecked.len(), 1);
        (s.unchecked[0].reason.clone(), s.findings)
    };
    let (why, _) = unchecked(vise(&hash), None);
    assert!(why.contains("folder"), "{why}");
    let (_, findings) = unchecked(vise(&"0".repeat(64)), Some(dir.path()));
    assert_eq!(findings, vec![SetupFinding::ModelChanged { fixture: "vise".into(), path: "vise.step".into() }]);
    let mut gone = vise(&hash);
    gone.model.path = "gone.step".into();
    let (_, findings) = unchecked(gone, Some(dir.path()));
    assert_eq!(findings, vec![SetupFinding::ModelMissing { fixture: "vise".into(), path: "gone.step".into() }]);
    let mut renamed = vise(&hash);
    renamed.parts[1].bodies = vec!["Jaw".into()];
    let (why, _) = unchecked(renamed, Some(dir.path()));
    assert!(why.contains("\"Jaw\"") && why.contains("Fixed"), "{why}");
    std::fs::write(dir.path().join("vise.f3d"), b"not ours").unwrap();
    let mut f3d = vise(&sha256_hex(b"not ours"));
    f3d.model.path = "vise.f3d".into();
    let (why, _) = unchecked(f3d, Some(dir.path()));
    assert!(why.contains("STEP"), "{why}");
}

#[test]
fn a_part_reaching_into_the_grip_is_found_by_its_common_volume() {
    let dir = folder();
    let hash = write_vise(dir.path());
    let part = {
        let mut s = Session::default();
        run(&mut s, "solid.box", json!({"length": 40, "width": 30, "height": 20, "body_name": "Part"}));
        let st = s.world_state().unwrap();
        vec![("Part".to_owned(), st.body("Part").unwrap().body.clone())]
    };
    // Stock from z -5 to 20 round the 40 x 30 x 20 part. 25 mm parallels in 40 mm jaws: a 15 mm
    // grip, from -5 to 10, so the part's bottom 10 mm is held: 40 x 30 x 10 = 12000 mm³.
    let stock = Stock::Box { min: [-10.0, -10.0, -5.0], max: [50.0, 40.0, 20.0], tenon: None };
    let config = FixtureConfig { parallels: Some(Parallels { height: 25.0, fixed_thickness: 3.0, moving_thickness: 3.0, length: None }), ..plain() };
    let found = part_in_workholding(&setup(stock, vise(&hash), config.clone()), &part, None, &|| false).unwrap();
    let [SetupFinding::PartInWorkholding { fixture, body, volume }] = found.as_slice() else { panic!("{found:?}") };
    assert_eq!((fixture.as_str(), body.as_str()), ("vise", "Part"));
    assert!((volume - 12000.0).abs() < 1e-3, "{volume}");
    // The stock 15 mm lower: the grip ends at -5, just under the part; nothing in common.
    let stock = Stock::Box { min: [-10.0, -10.0, -20.0], max: [50.0, 40.0, 20.0], tenon: None };
    assert_eq!(part_in_workholding(&setup(stock, vise(&hash), config), &part, None, &|| false).unwrap(), vec![]);
}

#[test]
fn a_dovetail_blank_keeps_only_the_tenon_below_its_top() {
    // 80 x 60 x 30 stock, a 0.080 in tenon at 45°: the bottom h of the box narrows to the tenon,
    // a trapezoid w wide at its top and w + 2 h tan a at its foot, so the slab beside it goes:
    // L · h · (across − w − h tan a).
    let (h, a) = (0.080 * 25.4, 45f64.to_radians());
    let tan = a.det_tan();
    let removed = |length: f64, across: f64, w: f64| length * h * (across - w - h * tan);
    for (along, length, across, w) in [
        (StockAxis::X, 80.0, 60.0, 20.0),
        (StockAxis::Y, 60.0, 80.0, 20.0),
        // A foot as wide as the box: only the two flank wedges go, 2 · ½ · h · (h tan a) · L.
        (StockAxis::X, 80.0, 60.0, 60.0 - 2.0 * h * tan),
    ] {
        let stock = Stock::Box { min: [0.0, 0.0, -30.0], max: [80.0, 60.0, 0.0], tenon: Some(Tenon { width: w, height: h, angle: a, along }) };
        let blank = box_stock_solid(&stock).unwrap().unwrap();
        let want = 80.0 * 60.0 * 30.0 - removed(length, across, w);
        let got = blank.volume_at(0.0).unwrap();
        assert!((got - want).abs() < 1e-6 * want, "{along:?} {w}: {got} vs {want}");
        if (across - w - 2.0 * h * tan).abs() < 1e-9 {
            assert!((removed(length, across, w) - 2.0 * 0.5 * h * (h * tan) * length).abs() < 1e-9);
        }
        let b = blank.exact_bounds().unwrap();
        assert!(near(b.max, [80.0, 60.0, 0.0]) && (b.min.z + 30.0).abs() < 1e-6, "{b:?}");
    }
    let plain = Stock::Box { min: [0.0; 3], max: [1.0, 2.0, 3.0], tenon: None };
    assert!((box_stock_solid(&plain).unwrap().unwrap().volume_at(0.0).unwrap() - 6.0).abs() < 1e-9);
    assert!(box_stock_solid(&Stock::Body { body: "Part".into(), also: Vec::new(), tenon: None }).unwrap().is_none());
}

#[test]
fn a_fixture_with_no_body_placed_is_unchecked_never_absent() {
    let dir = folder();
    let hash = write_vise(dir.path());
    let mut bare = vise(&hash);
    bare.parts.clear();
    let stock = Stock::Box { min: [0.0, 0.0, -30.0], max: [60.0, 50.0, 0.0], tenon: None };
    let s = fixture_solids(&setup(stock, bare, plain()), Some(dir.path()), None, &|| false).unwrap();
    assert!(s.solids.is_empty());
    let [Unchecked { fixture, reason }] = s.unchecked.as_slice() else { panic!("{:?}", s.unchecked) };
    assert_eq!(fixture, "vise");
    assert!(reason.contains("placed"), "{reason}");
}

#[test]
fn a_round_stock_is_held_by_its_outline_and_a_box_less_one_is_not_passed() {
    let dir = folder();
    let hash = write_vise(dir.path());
    // A tube 50 across, z -30 to 0: the jaws grip all 40 mm of it, so the zone is its outline's
    // box up to its top.
    let tube = Stock::Tube { center: [30.0, 25.0, 0.0], outer_radius: 25.0, inner_radius: 10.0, z_min: -30.0, z_max: 0.0 };
    let zones = held_zones(&setup(tube, vise(&hash), plain()), None).unwrap();
    assert_eq!(zones, vec![("vise".to_owned(), ([5.0, 0.0, -30.0], [55.0, 50.0, 0.0]))]);
    // A body stock with no box given: the check can't be made, and says so.
    let body = Stock::Body { body: "Part".into(), also: Vec::new(), tenon: None };
    let why = held_zones(&setup(body.clone(), vise(&hash), plain()), None).unwrap_err();
    assert!(why.contains("box"), "{why}");
    let part = vec![("Part".to_owned(), box_stock_solid(&Stock::Box { min: [0.0; 3], max: [1.0; 3], tenon: None }).unwrap().unwrap())];
    assert!(part_in_workholding(&setup(body, vise(&hash), plain()), &part, None, &|| false).is_err());
}

#[test]
fn a_cancelled_check_leaves_every_fixture_unchecked_and_a_model_is_read_once() {
    let dir = folder();
    let hash = write_vise(dir.path());
    let stock = Stock::Box { min: [0.0, 0.0, -30.0], max: [60.0, 50.0, 0.0], tenon: None };
    let st = setup(stock, vise(&hash), plain());
    let s = fixture_solids(&st, Some(dir.path()), None, &|| true).unwrap();
    assert!(s.solids.is_empty());
    assert_eq!(s.unchecked, vec![Unchecked { fixture: "vise".into(), reason: CANCELLED.into() }]);
    let part = vec![("Part".to_owned(), box_stock_solid(&Stock::Box { min: [10.0; 3], max: [20.0; 3], tenon: None }).unwrap().unwrap())];
    let held = FixtureConfig { grip: Some(10.0), ..plain() };
    let why = part_in_workholding(
        &setup(Stock::Box { min: [0.0, 0.0, -30.0], max: [60.0, 50.0, 0.0], tenon: None }, vise(&hash), held),
        &part,
        None,
        &|| true,
    );
    assert_eq!(why, Err(CANCELLED.to_string()));
    // The model is kept by path and hash: a second read is the same import.
    let file = dir.path().join("vise.step");
    let bytes = std::fs::read(&file).unwrap();
    let first = import_model(&file, &hash, &bytes).unwrap();
    let again = import_model(&file, &hash, &bytes).unwrap();
    assert!(std::sync::Arc::ptr_eq(&first, &again));
}

/// Bill on small-47, 2026-12-25: a design's first probe took 11 s, nearly all of it reading the vise.
#[test]
fn a_model_read_ahead_is_there_for_who_needs_it_and_two_askers_read_it_once() {
    let dir = folder();
    let model = ModelRef { path: "vise.step".into(), sha256: write_vise(dir.path()) };
    let file = dir.path().join("vise.step");
    let kept = || kept_unchanged(&file, file_stamp(&file).unwrap(), &model.sha256);
    // Away, then there: a folder that was out of reach is read once it is back.
    read_ahead(&dir.path().join("away"), std::slice::from_ref(&model));
    assert!(kept().is_none());
    let bytes = std::fs::read(&file).unwrap();
    let (a, b) = std::thread::scope(|scope| {
        let ask = || import_model(&file, &model.sha256, &bytes).unwrap();
        let (a, b) = (scope.spawn(ask), scope.spawn(ask));
        (a.join().unwrap(), b.join().unwrap())
    });
    assert!(Arc::ptr_eq(&a, &b), "one waited for the other");
    read_ahead(dir.path(), std::slice::from_ref(&model));
    assert!(kept().is_some_and(|k| Arc::ptr_eq(&k, &a)));
    // One that doesn't read is not an error here, and holds nobody up afterwards.
    std::fs::write(dir.path().join("bad.step"), "no STEP").unwrap();
    let bad = ModelRef { path: "bad.step".into(), sha256: sha256_hex(b"no STEP") };
    read_ahead(dir.path(), &[bad.clone(), model.clone()]);
    assert!(import_model(&dir.path().join("bad.step"), &bad.sha256, b"no STEP").is_err());
}

#[test]
fn kept_models_are_capped_by_count_and_by_size() {
    let kept =
        |sizes: &[usize]| -> Vec<Kept<()>> { sizes.iter().enumerate().map(|(i, n)| (format!("m{i}.step").into(), String::new(), *n, ())).collect() };
    let names = |k: &[Kept<()>]| k.iter().map(|m| m.0.to_string_lossy().into_owned()).collect::<Vec<_>>();
    let mut many = kept(&[1; 10]);
    trim_kept(&mut many);
    assert_eq!(names(&many), (2..10).map(|i| format!("m{i}.step")).collect::<Vec<_>>(), "the oldest go first");
    let big = MODELS_KEPT_BYTES / 2 + 1;
    let mut heavy = kept(&[big, 10, big]);
    trim_kept(&mut heavy);
    assert_eq!(names(&heavy), ["m1.step", "m2.step"], "two halves and more don't fit");
    let mut huge = kept(&[MODELS_KEPT_BYTES + 1]);
    trim_kept(&mut huge);
    assert!(huge.is_empty(), "a model past the cap is not kept");
}

/// George, 2026-12-24: his vises had come in plain gray. Each body, and each face with a color of
/// its own, is drawn as its model file has it; the light gray of the view is for the rest.
#[test]
fn a_vise_is_drawn_in_its_models_colors() {
    let dir = folder();
    let mut s = Session::default();
    for (name, corner, size) in
        [("Body", [-60, -40, 0], [120, 130, 50]), ("Fixed", [-60, -20, 50], [120, 20, 40]), ("Moving", [-60, 50, 50], [120, 20, 40])]
    {
        let block = json!({"length": size[0], "width": size[1], "height": size[2], "corner": corner, "operation": "new_body", "body_name": name});
        run(&mut s, "solid.box", block);
    }
    run(&mut s, "appearance.assign", json!({"bodies": ["Fixed", "Moving"], "color": "#c02020"}));
    let faces = run(&mut s, "model.faces", json!({"body": "Moving"}));
    let top = faces["faces"].as_array().unwrap().iter().find(|f| f["point"][2] == 90.0).unwrap()["name"].clone();
    run(&mut s, "appearance.assign", json!({"body": "Moving", "faces": [top], "color": "#2040c0"}));
    let path = dir.path().join("vise.step");
    run(&mut s, "file.export", json!({"path": path.to_string_lossy()}));
    let hash = sha256_hex(&std::fs::read(&path).unwrap());
    let st = setup(Stock::Box { min: [0.0, 0.0, -30.0], max: [60.0, 50.0, 0.0], tenon: None }, vise(&hash), plain());
    let shown = shown_fixtures(&st, Some(dir.path()), None, &|| false).unwrap();
    assert_eq!(shown.looks.len(), shown.meshes.len(), "one look for each mesh");
    // The colors on the triangles whose corners all lie at `y`..`y + 20`, by whether they are on top.
    let on = |y: f64, top: bool| {
        let mut out = std::collections::BTreeSet::new();
        for ((_, m), look) in shown.meshes.iter().zip(&shown.looks) {
            for (t, face) in m.triangle_indices().iter().zip(&m.tri_face) {
                let at: Vec<Vec3> = t.iter().map(|k| m.positions[*k as usize]).collect();
                let inside = at.iter().all(|p| p.z >= -30.0 - 1e-6 && p.y >= y - 1e-6 && p.y <= y + 20.0 + 1e-6);
                if inside && at.iter().all(|p| (p.z - 10.0).abs() < 1e-6) == top {
                    out.insert(look.at(*face));
                }
            }
        }
        out
    };
    let (red, blue) = (Some([0xc0, 0x20, 0x20]), Some([0x20, 0x40, 0xc0]));
    assert_eq!((on(-20.0, true), on(-20.0, false)), ([red].into(), [red].into()), "the fixed jaw is all red");
    assert_eq!((on(50.0, true), on(50.0, false)), ([blue].into(), [red].into()), "the moving jaw's top is blue");
}

#[test]
fn shown_fixtures_are_the_placed_meshes_back_in_design_coordinates() {
    let dir = folder();
    let hash = write_vise(dir.path());
    let mut st = setup(Stock::Box { min: [0.0, 0.0, -30.0], max: [60.0, 50.0, 0.0], tenon: None }, vise(&hash), plain());
    // Zero 20 mm above the design's origin: the WCS's -80 is the design's -60.
    st.wcs.origin = [0.0, 0.0, 20.0];
    let shown = shown_fixtures(&st, Some(dir.path()), None, &|| false).unwrap();
    assert!(shown.unchecked.is_empty(), "{:?}", shown.unchecked);
    assert!(!shown.cut_short, "the whole vise is drawn");
    assert!(!shown.meshes.is_empty() && shown.meshes.iter().all(|(id, m)| id == "vise" && !m.triangles.is_empty() && !m.edges.is_empty()));
    let (lo, hi) = shown.meshes.iter().flat_map(|(_, m)| m.positions.iter()).fold(([f64::MAX; 3], [f64::MIN; 3]), |(lo, hi), p| {
        ([lo[0].min(p.x), lo[1].min(p.y), lo[2].min(p.z)], [hi[0].max(p.x), hi[1].max(p.y), hi[2].max(p.z)])
    });
    assert!(near(Vec3::new(lo[0], lo[1], lo[2]), [-30.0, -40.0, -60.0]), "{lo:?}");
    assert!(near(Vec3::new(hi[0], hi[1], hi[2]), [90.0, 90.0, 30.0]), "{hi:?}");
    assert!(shown.boxes.is_empty(), "no parallels");
    // Cancelled before the last body: some meshes, and it says it is a part drawing.
    let calls = std::cell::Cell::new(0_usize);
    let _ = shown_fixtures(&st, Some(dir.path()), None, &|| {
        calls.set(calls.get() + 1);
        false
    });
    let all = calls.get();
    calls.set(0);
    let part = shown_fixtures(&st, Some(dir.path()), None, &|| {
        calls.set(calls.get() + 1);
        calls.get() >= all
    })
    .unwrap();
    assert!(part.cut_short && part.meshes.len() < shown.meshes.len(), "{} of {}", part.meshes.len(), shown.meshes.len());
    // Parallels come as their boxes.
    let mut c = plain();
    c.parallels = Some(Parallels { height: 20.0, fixed_thickness: 5.0, moving_thickness: 5.0, length: None });
    let st = setup(Stock::Box { min: [0.0, 0.0, -30.0], max: [60.0, 50.0, 0.0], tenon: None }, vise(&hash), c);
    let with = shown_fixtures(&st, Some(dir.path()), None, &|| false).unwrap();
    assert_eq!(with.boxes.len(), 2);
    // No folder: nothing drawn, the vise named as unchecked.
    let none = shown_fixtures(&st, None, None, &|| false).unwrap();
    assert!(none.meshes.is_empty() && none.boxes.len() == 2, "only the parallels");
    assert_eq!(none.unchecked.len(), 1);
    // Drawn again with the file unchanged, the kept model is used; once the file changes (its
    // size and time), it is read again and found changed, never drawn from the old copy.
    assert!(!shown_fixtures(&st, Some(dir.path()), None, &|| false).unwrap().meshes.is_empty());
    let file = dir.path().join("vise.step");
    let mut text = std::fs::read(&file).unwrap();
    text.extend_from_slice(b"\n");
    std::fs::write(&file, text).unwrap();
    let changed = shown_fixtures(&st, Some(dir.path()), None, &|| false).unwrap();
    assert!(changed.unchecked.iter().any(|u| u.reason.contains("changed")), "{:?}", changed.unchecked);
}

#[test]
fn three_of_one_vise_are_three_obstacles_each_named_by_its_use() {
    let dir = folder();
    let hash = write_vise(dir.path());
    let mut st = setup(Stock::Box { min: [0.0, 0.0, -30.0], max: [60.0, 50.0, 0.0], tenon: None }, vise(&hash), plain());
    // The job is in the first; the other two stand idle on the table, 240 and 480 mm along X.
    let idle = |x: f64| Some(Frame { origin: [x, 0.0, -100.0], x_axis: [1.0, 0.0, 0.0], z_axis: [0.0, 0.0, 1.0] });
    for (id, x) in [("vise-2", 240.0), ("vise-3", 480.0)] {
        st.workholding.push(FixtureUse { id: id.into(), def: vise(&hash), config: plain(), at: idle(x), offset: None, idle: false, group: None, joined: None, joint: None, piece: None, jaws: None });
    }
    let solids = fixture_solids(&st, Some(dir.path()), None, &|| false).unwrap();
    assert!(solids.unchecked.is_empty() && solids.findings.is_empty(), "{:?} {:?}", solids.unchecked, solids.findings);
    assert_eq!(solids.solids.len(), 9);
    for id in ["vise", "vise-2", "vise-3"] {
        assert_eq!(solids.solids.iter().filter(|s| s.fixture == id).count(), 3, "{id}");
    }
    // The second stands as its model is drawn, moved to its place.
    let second = solids.solids.iter().find(|s| s.fixture == "vise-2" && s.body == "Fixed").unwrap().solid.exact_bounds().unwrap();
    assert!(near(second.min, [180.0, -20.0, -50.0]) && near(second.max, [300.0, 0.0, -10.0]), "{second:?}");
    let obstacles = fixture_obstacles(&solids).unwrap();
    assert_eq!(obstacles.iter().map(|(id, _)| id.as_str()).collect::<Vec<_>>(), ["vise", "vise-2", "vise-3"]);
    assert!(obstacles[1].1.signed_distance(Vec3::new(240.0, -10.0, -30.0)).unwrap() < 0.0);
    assert!(obstacles[0].1.signed_distance(Vec3::new(240.0, -10.0, -30.0)).unwrap() > 0.0);
    // Only the first holds the stock.
    let zones = held_zones(&st, None).unwrap();
    assert_eq!(zones.iter().map(|(id, _)| id.as_str()).collect::<Vec<_>>(), ["vise"]);

    // A model that changed leaves every use of it unchecked, each by its own name.
    for u in &mut st.workholding {
        u.def.model.sha256 = "0".repeat(64);
    }
    let solids = fixture_solids(&st, Some(dir.path()), None, &|| false).unwrap();
    assert_eq!(solids.unchecked.iter().map(|u| u.fixture.as_str()).collect::<Vec<_>>(), ["vise", "vise-2", "vise-3"]);
    assert!(solids.findings.contains(&SetupFinding::ModelChanged { fixture: "vise-2".into(), path: "vise.step".into() }));
}

#[test]
fn a_fixture_body_is_given_where_it_stands_with_names_that_do_not_move() {
    use solidcraft_doc::manufacture::model::Wcs;
    use solidcraft_kernel::FaceSurface;
    let dir = folder();
    let hash = write_vise(dir.path());
    let st = setup(Stock::Box { min: [0.0, 0.0, -30.0], max: [60.0, 50.0, 0.0], tenon: None }, vise(&hash), plain());
    let wcs: Wcs = st.wcs.clone();
    let body = |uses: &[FixtureUse], stock: &Stock, id: &str, name: &str| fixture_body(uses, stock, None, &wcs, Some(dir.path()), id, name);
    // The fixed jaw's face against the stock is the plane y = 0; the moving jaw's, y = 50.
    let against_stock = |b: &solidcraft_doc::ModelBody, y: f64| {
        let names = solidcraft_doc::naming::face_names(b);
        (0..names.len())
            .find(|i| matches!(solidcraft_kernel::face_surface(&b.body, *i), Some(FaceSurface::Plane { normal, point }) if normal.vec().y.abs() > 0.5 && (point.y - y).abs() < 1e-9))
            .map(|i| names[i].clone())
            .unwrap_or_else(|| panic!("no face at y {y}: {names:?}"))
    };
    let fixed = body(&st.workholding, &st.stock, "vise", "Fixed").unwrap();
    let fixed_face = against_stock(&fixed, 0.0);
    assert!(fixed_face.starts_with("Fixed:face:"), "{fixed_face}");
    let moving = body(&st.workholding, &st.stock, "vise", "Moving").unwrap();
    let moving_face = against_stock(&moving, 50.0);

    // A wider stock: the moving jaw is 20 mm further, and its face has the name it had.
    let wide = Stock::Box { min: [0.0, 0.0, -30.0], max: [60.0, 70.0, 0.0], tenon: None };
    let moved = body(&st.workholding, &wide, "vise", "Moving").unwrap();
    assert_eq!(against_stock(&moved, 70.0), moving_face);
    assert_eq!(against_stock(&body(&st.workholding, &wide, "vise", "Fixed").unwrap(), 0.0), fixed_face);

    // The second of two vises is read by its own id, where it stands.
    let mut two = st.workholding.clone();
    let at = Frame { origin: [240.0, 0.0, -100.0], x_axis: [1.0, 0.0, 0.0], z_axis: [0.0, 0.0, 1.0] };
    two.push(FixtureUse { id: "vise-2".into(), def: vise(&hash), config: plain(), at: Some(at), offset: None, idle: false, group: None, joined: None, joint: None, piece: None, jaws: None });
    let second = body(&two, &st.stock, "vise-2", "Fixed").unwrap();
    let b = second.body.exact_bounds().unwrap();
    assert!(near(b.min, [180.0, -20.0, -50.0]) && near(b.max, [300.0, 0.0, -10.0]), "{b:?}");

    // Said in words when it can't be given.
    let why = body(&st.workholding, &st.stock, "kurt", "Fixed").unwrap_err();
    assert!(why.contains("no longer in this setup"), "{why}");
    let why = body(&st.workholding, &st.stock, "vise", "Jaw").unwrap_err();
    assert!(why.contains("no body \"Jaw\"") && why.contains("Fixed"), "{why}");
    let mut changed = st.workholding.clone();
    changed[0].def.model.sha256 = "0".repeat(64);
    let why = body(&changed, &st.stock, "vise", "Fixed").unwrap_err();
    assert!(why.contains("changed"), "{why}");
    let why = fixture_body(&st.workholding, &st.stock, None, &wcs, None, "vise", "Fixed").unwrap_err();
    assert!(why.contains("folder"), "{why}");
}

#[test]
fn a_second_vise_on_the_first_ones_stock_is_unchecked_by_name_until_it_has_its_place() {
    let dir = folder();
    let hash = write_vise(dir.path());
    let mut st = setup(Stock::Box { min: [0.0, 0.0, -30.0], max: [60.0, 50.0, 0.0], tenon: None }, vise(&hash), plain());
    st.workholding.push(FixtureUse { id: "vise-2".into(), def: vise(&hash), config: plain(), at: None, offset: None, idle: false, group: None, joined: None, joint: None, piece: None, jaws: None });
    let solids = fixture_solids(&st, Some(dir.path()), None, &|| false).unwrap();
    assert_eq!(solids.unchecked.len(), 1, "{:?}", solids.unchecked);
    assert_eq!(solids.unchecked[0].fixture, "vise-2");
    assert!(solids.unchecked[0].reason.contains("same stock as vise"), "{}", solids.unchecked[0].reason);
    assert!(solids.solids.iter().all(|s| s.fixture == "vise"), "the first is checked as ever");
    assert!(solids.findings.contains(&SetupFinding::StockHeldTwice { fixture: "vise-2".into(), first: "vise".into() }));
    // Given its place, it is checked.
    st.workholding[1].at = Some(Frame { origin: [240.0, 0.0, -100.0], x_axis: [1.0, 0.0, 0.0], z_axis: [0.0, 0.0, 1.0] });
    let solids = fixture_solids(&st, Some(dir.path()), None, &|| false).unwrap();
    assert!(solids.unchecked.is_empty() && solids.findings.is_empty(), "{:?} {:?}", solids.unchecked, solids.findings);
}

#[test]
fn no_body_is_given_of_a_vise_standing_on_another_ones_stock() {
    let dir = folder();
    let hash = write_vise(dir.path());
    let mut st = setup(Stock::Box { min: [0.0, 0.0, -30.0], max: [60.0, 50.0, 0.0], tenon: None }, vise(&hash), plain());
    st.workholding.push(FixtureUse { id: "vise-2".into(), def: vise(&hash), config: plain(), at: None, offset: None, idle: false, group: None, joined: None, joint: None, piece: None, jaws: None });
    let wcs = st.wcs.clone();
    // A zero picked on it would be a made-up zero.
    let why = fixture_body(&st.workholding, &st.stock, None, &wcs, Some(dir.path()), "vise-2", "Fixed").unwrap_err();
    assert!(why.contains("same stock as vise") && why.contains("place on the table"), "{why}");
    assert!(fixture_body(&st.workholding, &st.stock, None, &wcs, Some(dir.path()), "vise", "Fixed").is_ok());
}

#[test]
fn a_vise_added_to_stand_on_the_table_starts_beside_the_one_holding_the_stock() {
    use serde_json::json;
    let dir = folder();
    let hash = write_vise(dir.path());
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 40, "width": 30, "height": 20, "body_name": "Part"}));
    let one = FixtureUse { id: String::new(), def: vise(&hash), config: plain(), at: None, offset: None, idle: false, group: None, joined: None, joint: None, piece: None, jaws: None };
    let params = json!({"stock": {"kind": "box", "min": [0, 0, -30], "max": [60, 50, 0]}, "workholding": [one]});
    // The vise's mount (its model's origin, under the jaws) is at (30, 0, -80); its bodies span
    // 120 mm along X, so the next starts 120 + 25.4 further along.
    let at = table_place(&s, &params, "vise", None, Some(dir.path())).unwrap();
    assert!(near(Vec3::new(at.origin[0], at.origin[1], at.origin[2]), [30.0 + 120.0 + TABLE_GAP, 0.0, -80.0]), "{at:?}");
    assert_eq!((at.x_axis, at.z_axis), ([1.0, 0.0, 0.0], [0.0, 0.0, 1.0]));
    // Drawn 200 mm further along its own X, the new one starts that much nearer: the gap between
    // the two is what is kept, not the step.
    let mut far = one.clone();
    far.def.mounts = vec![Frame { origin: [-200.0, 0.0, 0.0], x_axis: [1.0, 0.0, 0.0], z_axis: [0.0, 0.0, 1.0] }];
    let at = table_place(&s, &params, "vise", Some(&far), Some(dir.path())).unwrap();
    assert!((at.origin[0] - (30.0 + 120.0 + TABLE_GAP - 200.0)).abs() < 1e-6, "{at:?}");
    // Its model can't be read: a fixed step.
    let at = table_place(&s, &params, "vise", None, None).unwrap();
    assert!((at.origin[0] - (30.0 + TABLE_STEP_UNMEASURED)).abs() < 1e-9, "{at:?}");
    // Placed there, it stands idle beside the first and nothing is held twice.
    let mut two = params.clone();
    two["workholding"].as_array_mut().unwrap().push(json!({"id": "vise-2", "def": vise(&hash), "config": plain(), "at": at}));
    let setup = super::super::manufacture::setup_preview(&s, &two).unwrap();
    let solids = fixture_solids(&setup, Some(dir.path()), None, &|| false).unwrap();
    assert!(solids.findings.is_empty() && solids.unchecked.is_empty(), "{:?} {:?}", solids.findings, solids.unchecked);
    // A third one goes past both, never into the second.
    let at = table_place(&s, &two, "vise", None, Some(dir.path())).unwrap();
    assert!(near(Vec3::new(at.origin[0], at.origin[1], at.origin[2]), [30.0 + TABLE_STEP_UNMEASURED + 120.0 + TABLE_GAP, 0.0, -80.0]), "{at:?}");
    assert!(table_place(&s, &params, "kurt", None, None).unwrap_err().contains("kurt"));
}

/// Soft jaw plates in their own file, `jaws.step`, drawn 50 mm below where they sit on the test
/// vise (its jaw floor): each 120 long, 20 thick and 30 high, where the vise's own jaws are.
fn write_jaws(dir: &std::path::Path) -> String {
    write_jaws_named(dir, ["Soft fixed", "Soft moving"])
}

/// [`write_jaws`] with the two plates named as given.
fn write_jaws_named(dir: &std::path::Path, names: [&str; 2]) -> String {
    let mut s = Session::default();
    for (name, corner) in [(names[0], [-60, -20, 0]), (names[1], [-60, 50, 0])] {
        run(&mut s, "solid.box", json!({"length": 120, "width": 20, "height": 30, "corner": corner, "operation": "new_body", "body_name": name}));
    }
    let path = dir.join("jaws.step");
    run(&mut s, "file.export", json!({"path": path.to_string_lossy()}));
    sha256_hex(&std::fs::read(&path).unwrap())
}

pub(crate) fn vise_with_soft_jaws(vise_sha: &str, jaws_sha: &str, up: f64, replaces: &[&str]) -> FixtureDef {
    let mut def = vise(vise_sha);
    def.jaw_sets = vec![solidcraft_doc::manufacture::model::JawSet {
        name: "Soft".into(),
        fixed_bodies: vec!["Soft fixed".into()],
        moving_bodies: vec!["Soft moving".into()],
        seat: None,
        grips: Default::default(),
        model: Some(ModelRef { path: "jaws.step".into(), sha256: jaws_sha.into() }),
        frame: Some(Frame { origin: [0.0, 0.0, up], x_axis: [1.0, 0.0, 0.0], z_axis: [0.0, 0.0, 1.0] }),
        replaces: replaces.iter().map(|s| s.to_string()).collect(),
        grip_inset: None,
        pair: None,
    }];
    def
}

pub(crate) fn soft() -> FixtureConfig {
    FixtureConfig { jaw_set: Some("Soft".into()), ..plain() }
}

#[test]
fn a_jaw_version_from_its_own_file_stands_in_for_the_vises_jaws() {
    let dir = folder();
    let hash = write_vise(dir.path());
    let jaws = write_jaws(dir.path());
    let stock = Stock::Box { min: [0.0, 0.0, -30.0], max: [60.0, 50.0, 0.0], tenon: None };
    let st = setup(stock.clone(), vise_with_soft_jaws(&hash, &jaws, 50.0, &["Fixed", "Moving"]), soft());
    let solids = fixture_solids(&st, Some(dir.path()), None, &|| false).unwrap();
    assert!(solids.unchecked.is_empty(), "{:?}", solids.unchecked);
    let mut names: Vec<&str> = solids.solids.iter().map(|s| s.body.as_str()).collect();
    names.sort_unstable();
    assert_eq!(names, ["Body", "Soft fixed", "Soft moving"]);
    // Where the vise's own fixed jaw stands (see the test above), 30 high instead of 40.
    let fixed = solids.solids.iter().find(|s| s.body == "Soft fixed").unwrap().solid.exact_bounds().unwrap();
    assert!(near(fixed.min, [-30.0, -20.0, -30.0]) && near(fixed.max, [90.0, 0.0, 0.0]), "{fixed:?}");

    // A frame that puts the plates far from the jaws they replace: not checked, said why.
    let away = setup(stock.clone(), vise_with_soft_jaws(&hash, &jaws, 500.0, &["Fixed", "Moving"]), soft());
    let solids = fixture_solids(&away, Some(dir.path()), None, &|| false).unwrap();
    assert!(solids.solids.is_empty());
    assert!(solids.unchecked[0].reason.contains("stand away from the jaws they replace"), "{:?}", solids.unchecked);

    // A set that replaces nothing is still held to its place: plates put 500 mm up are clear of
    // every vise body, so nothing overlaps, and still they are not checked.
    let floating = setup(stock.clone(), vise_with_soft_jaws(&hash, &jaws, 500.0, &[]), soft());
    let solids = fixture_solids(&floating, Some(dir.path()), None, &|| false).unwrap();
    assert!(solids.solids.is_empty());
    assert!(solids.unchecked[0].reason.contains("stand away from the vise they go on"), "{:?}", solids.unchecked);
    // Plates that sit on top of the vise's jaws (added, replacing nothing) are checked.
    let on_top = setup(stock.clone(), vise_with_soft_jaws(&hash, &jaws, 90.0, &[]), soft());
    let solids = fixture_solids(&on_top, Some(dir.path()), None, &|| false).unwrap();
    assert!(solids.unchecked.is_empty(), "{:?}", solids.unchecked);
    assert_eq!(solids.solids.len(), 5);

    // A plate inside a body it does not replace: not checked, the body named.
    let half = setup(stock.clone(), vise_with_soft_jaws(&hash, &jaws, 50.0, &["Fixed"]), soft());
    let solids = fixture_solids(&half, Some(dir.path()), None, &|| false).unwrap();
    assert!(solids.unchecked[0].reason.contains("\"Soft moving\" sits inside fixture body \"Moving\""), "{:?}", solids.unchecked);

    // A toolpath keeps off jaws that don't fit where they are drawn, and says so (Verify Vera).
    for (st, says) in [(&away, "stand away from"), (&floating, "stand away from"), (&half, "sits inside")] {
        let kept = super::solids_to_keep_off(st, (Some(dir.path()), None), None, &|| false).unwrap();
        assert!(kept.unchecked.is_empty(), "{:?}", kept.unchecked);
        let [doubt] = &kept.as_drawn[..] else { panic!("{:?}", kept.as_drawn) };
        assert!(solidcraft_doc::manufacture::model::kept_off_as_drawn(&doubt.reason) && doubt.reason.contains(says), "{doubt:?}");
        let mut there: Vec<&str> = kept.solids.iter().map(|b| b.body.as_str()).collect();
        there.sort_unstable();
        let drawn = super::solids_of(st, Some(dir.path()), None, &|| false, true).unwrap();
        let mut seen: Vec<&str> = drawn.solids.iter().map(|b| b.body.as_str()).collect();
        seen.sort_unstable();
        assert_eq!(there, seen, "what is drawn is kept off");
    }

    // Its file held to its hash as the vise's is: a changed file is said by its path.
    let changed = setup(stock.clone(), vise_with_soft_jaws(&hash, &"0".repeat(64), 50.0, &["Fixed", "Moving"]), soft());
    let solids = fixture_solids(&changed, Some(dir.path()), None, &|| false).unwrap();
    assert!(solids.findings.contains(&SetupFinding::ModelChanged { fixture: "vise".into(), path: "jaws.step".into() }), "{:?}", solids.findings);
    assert!(solids.solids.is_empty() && solids.unchecked[0].reason.contains("Soft jaws' model"));
    // Jaws that can't be read are not drawn, so they are not said to be kept off.
    let kept = super::solids_to_keep_off(&changed, (Some(dir.path()), None), None, &|| false).unwrap();
    assert!(kept.solids.is_empty() && kept.as_drawn.is_empty() && kept.unchecked.len() == 1, "{:?}", kept.unchecked);

    // Anything worked out from the workholding is worked out again for another jaw file.
    assert_ne!(workholding_key(&st), workholding_key(&changed));
    // Plain jaws on purpose: the vise's own.
    let plain_on_purpose = setup(stock, vise_with_soft_jaws(&hash, &jaws, 50.0, &["Fixed", "Moving"]), FixtureConfig { plain_jaws: true, ..plain() });
    let solids = fixture_solids(&plain_on_purpose, Some(dir.path()), None, &|| false).unwrap();
    assert_eq!(solids.solids.len(), 3);
    assert!(solids.solids.iter().any(|s| s.body == "Fixed"));
}

/// Two different jaws picked one by one, each from its own file, though the files name their bodies
/// alike: each side comes from the file picked for it, and one side can keep the vise's own jaw.
#[test]
fn two_different_jaws_are_each_read_from_their_own_file() {
    use solidcraft_cam_fixture::pair::fit;
    let dir = folder();
    let hash = write_vise(dir.path());
    // The other set is lower: 20 high, not 30.
    let low = {
        let mut s = Session::default();
        for (name, y) in [("Soft fixed", -20), ("Soft moving", 50)] {
            run(
                &mut s,
                "solid.box",
                json!({"length": 120, "width": 20, "height": 20, "corner": [-60, y, 0], "operation": "new_body", "body_name": name}),
            );
        }
        let path = dir.path().join("low.step");
        run(&mut s, "file.export", json!({"path": path.to_string_lossy()}));
        sha256_hex(&std::fs::read(&path).unwrap())
    };
    let mut def = vise_with_soft_jaws(&hash, &write_jaws(dir.path()), 50.0, &["Fixed", "Moving"]);
    let mut other = def.jaw_sets[0].clone();
    other.name = "Low".into();
    other.model = Some(ModelRef { path: "low.step".into(), sha256: low });
    def.jaw_sets.push(other);
    let stock = Stock::Box { min: [0.0, 0.0, -30.0], max: [60.0, 50.0, 0.0], tenon: None };
    let high = |fixed, moving| {
        let mut def = def.clone();
        let jaw_set = fit(&mut def, fixed, moving).expect("they go together");
        let st = setup(stock.clone(), def, FixtureConfig { jaw_set, ..plain() });
        let solids = fixture_solids(&st, Some(dir.path()), None, &|| false).unwrap();
        assert!(solids.unchecked.is_empty(), "{:?}", solids.unchecked);
        let mut out: Vec<(String, f64)> = solids
            .solids
            .iter()
            .filter(|b| b.body != "Body")
            .map(|b| (b.body.clone(), b.solid.exact_bounds().map(|r| (r.max.z - r.min.z).round()).unwrap()))
            .collect();
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out
    };
    let both = |a: &str, x, b: &str, y| vec![(a.to_string(), x), (b.to_string(), y)];
    assert_eq!(high(Some("Soft"), Some("Low")), both("Soft fixed", 30.0, "Soft moving", 20.0));
    assert_eq!(high(Some("Low"), Some("Soft")), both("Soft fixed", 20.0, "Soft moving", 30.0));
    assert_eq!(high(None, Some("Low")), both("Fixed", 40.0, "Soft moving", 20.0));
    assert_eq!(high(Some("Low"), None), both("Moving", 40.0, "Soft fixed", 20.0));
}

/// A gripper step cut in the vise's own jaws comes out of both, and square stock sits down in it; a
/// jaw with no metal there leaves the vise unchecked, by name.
#[test]
fn a_gripper_step_comes_out_of_the_vises_own_jaws() {
    use solidcraft_cam_fixture::pair::{STEP, fit_step};
    let dir = folder();
    let hash = write_vise(dir.path());
    let stock = Stock::Box { min: [0.0, 0.0, -30.0], max: [60.0, 50.0, 0.0], tenon: None };
    let stepped = |hash: &str| {
        let mut def = vise(hash);
        let jaw_set = fit_step(&mut def).ok();
        assert!(jaw_set.is_some());
        setup(stock.clone(), def, FixtureConfig { jaw_set, ..plain() })
    };
    let st = stepped(&hash);
    let solids = fixture_solids(&st, Some(dir.path()), None, &|| false).unwrap();
    assert!(solids.unchecked.is_empty(), "{:?}", solids.unchecked);
    // The step leans back at 45 degrees, so it is .095 wider at its floor than at the jaw's top.
    let out = STEP.deep * (STEP.back + STEP.deep / 2.0) * 120.0;
    let jaw = |name: &str| &solids.solids.iter().find(|b| b.body == name).unwrap_or_else(|| panic!("no {name}")).solid;
    for name in ["Fixed", "Moving"] {
        let left = jaw(name).volume_at(0.0).unwrap();
        assert!((120.0 * 20.0 * 40.0 - left - out).abs() < 1e-3, "{name}: {left}");
    }
    // The stock stands on the step's floor, its sides against the step's edge.
    let [fixed, moving] = ["Fixed", "Moving"].map(|n| jaw(n).exact_bounds().unwrap());
    assert!((fixed.max.z - (-30.0 + STEP.deep)).abs() < 1e-6, "{fixed:?}");
    assert!((moving.min.y - fixed.max.y - (50.0 - 2.0 * STEP.back)).abs() < 1e-6, "{fixed:?} {moving:?}");
    // Without the step it is other metal.
    let whole = setup(stock.clone(), vise(&hash), plain());
    assert_ne!(workholding_key(&st), workholding_key(&whole));

    // The fixed jaw is 10 lower than the library says: nothing of it is where the step goes.
    let low = write_vise_less(dir.path(), &[("Fixed", [-60, -20, 80], [120, 20, 10])]);
    let solids = fixture_solids(&stepped(&low), Some(dir.path()), None, &|| false).unwrap();
    assert!(solids.unchecked.iter().any(|u| u.reason.contains("no metal where the gripper step")), "{:?}", solids.unchecked);
}

/// A vise's own jaw nut that reaches a little into the soft jaw's slot doesn't leave the whole vise
/// unchecked: both are checked.
#[test]
fn a_jaw_nut_that_reaches_into_a_soft_jaw_leaves_the_vise_checked() {
    let dir = folder();
    let jaws = write_jaws(dir.path());
    let stock = Stock::Box { min: [0.0, 0.0, -30.0], max: [60.0, 50.0, 0.0], tenon: None };
    let with_nut = |height: i32, bed: i32, up: f64| {
        let mut s = Session::default();
        for (name, corner, size) in [
            ("Body", [-60, -40, 0], [120, 130, bed]),
            ("Fixed", [-60, -20, 50], [120, 20, 40]),
            ("Moving", [-60, 50, 50], [120, 20, 40]),
            // Its top 1 mm is in the fixed jaw.
            ("Nut", [-10, -15, 51 - height], [20, 10, height]),
        ] {
            let block = json!({"length": size[0], "width": size[1], "height": size[2], "corner": corner, "operation": "new_body", "body_name": name});
            run(&mut s, "solid.box", block);
        }
        let path = dir.path().join("vise.step");
        run(&mut s, "file.export", json!({"path": path.to_string_lossy()}));
        let mut def = vise_with_soft_jaws(&sha256_hex(&std::fs::read(&path).unwrap()), &jaws, up, &["Fixed", "Moving"]);
        def.parts[0].bodies.push("Nut".into());
        fixture_solids(&setup(stock.clone(), def, soft()), Some(dir.path()), None, &|| false).unwrap()
    };
    let deep = with_nut(10, 40, 50.0);
    assert!(deep.solids.is_empty() && deep.unchecked[0].reason.contains("sits inside fixture body \"Nut\""), "{:?}", deep.unchecked);
    let checked = with_nut(150, 40, 50.0);
    assert!(checked.unchecked.is_empty(), "{:?}", checked.unchecked);
    assert!(checked.solids.iter().any(|b| b.body == "Nut") && checked.solids.iter().any(|b| b.body == "Soft fixed"));
    // Jaws .2 mm down in the bed, less than 1% of theirs, stand in the wrong place, nut or no nut.
    let sunk = with_nut(150, 50, 49.8);
    assert!(sunk.solids.is_empty() && sunk.unchecked[0].reason.contains("sits inside fixture body \"Body\""), "{:?}", sunk.unchecked);
}

#[test]
fn a_jaw_version_in_its_own_file_is_never_read_from_the_vises_model_by_a_shared_name() {
    let dir = folder();
    let hash = write_vise(dir.path());
    let mut def = vise(&hash);
    // Its bodies are named as the vise's own jaws are.
    def.jaw_sets = vec![solidcraft_doc::manufacture::model::JawSet {
        name: "Soft".into(),
        fixed_bodies: vec!["Fixed".into()],
        moving_bodies: vec!["Moving".into()],
        seat: None,
        grips: Default::default(),
        model: Some(ModelRef { path: "jaws.step".into(), sha256: "a".repeat(64) }),
        frame: None,
        replaces: vec!["Fixed".into(), "Moving".into()],
        grip_inset: None,
        pair: None,
    }];
    let config = FixtureConfig { jaw_set: Some("Soft".into()), ..plain() };
    let st = setup(Stock::Box { min: [0.0, 0.0, -30.0], max: [60.0, 50.0, 0.0], tenon: None }, def, config);
    let solids = fixture_solids(&st, Some(dir.path()), None, &|| false).unwrap();
    assert!(solids.solids.is_empty(), "{:?}", solids.solids.iter().map(|s| &s.body).collect::<Vec<_>>());
    assert_eq!(solids.unchecked.len(), 1);
    // Looked for in its own file (missing here), never in the vise's model.
    assert!(solids.unchecked[0].reason.contains("Soft jaws' model"), "{:?}", solids.unchecked);
}

#[test]
fn a_jaw_version_body_named_as_a_vise_body_is_taken_from_the_jaws_file_at_the_sets_place() {
    let dir = folder();
    let hash = write_vise(dir.path());
    // The jaws file's plates are named "Fixed" and "Moving", as the vise's own jaws are, but
    // are 30 high where the vise's are 40.
    let jaws = write_jaws_named(dir.path(), ["Fixed", "Moving"]);
    let mut def = vise_with_soft_jaws(&hash, &jaws, 50.0, &["Fixed", "Moving"]);
    def.jaw_sets[0].fixed_bodies = vec!["Fixed".into()];
    def.jaw_sets[0].moving_bodies = vec!["Moving".into()];
    let st = setup(Stock::Box { min: [0.0, 0.0, -30.0], max: [60.0, 50.0, 0.0], tenon: None }, def, soft());
    let solids = fixture_solids(&st, Some(dir.path()), None, &|| false).unwrap();
    assert!(solids.unchecked.is_empty(), "{:?}", solids.unchecked);
    let fixed: Vec<_> = solids.solids.iter().filter(|s| s.body == "Fixed").collect();
    assert_eq!(fixed.len(), 1);
    // The jaws file's plate where the set's frame puts it (as "Soft fixed" in the test above),
    // never the vise's own 40-high jaw.
    let b = fixed[0].solid.exact_bounds().unwrap();
    assert!(near(b.min, [-30.0, -20.0, -30.0]) && near(b.max, [90.0, 0.0, 0.0]), "{b:?}");
}

/// [`write_vise`]'s jaws made to be turned: thicker, on two bolts each, their backs stepped 20 back
/// from half way up.
fn write_stepped_vise(dir: &std::path::Path) -> String {
    let mut s = Session::default();
    let block = |corner: [i32; 3], size: [i32; 3]| json!({"length": size[0], "width": size[1], "height": size[2], "corner": corner});
    let with = |mut p: Value, more: Value| {
        for (k, v) in more.as_object().unwrap() {
            p[k.as_str()] = v.clone();
        }
        p
    };
    for (name, corner, size) in
        [("Body", [-60, -80, 0], [120, 210, 50]), ("Fixed", [-60, -50, 50], [120, 50, 40]), ("Moving", [-60, 50, 50], [120, 50, 40])]
    {
        run(&mut s, "solid.box", with(block(corner, size), json!({"operation": "new_body", "body_name": name})));
    }
    // The step out of each back: what is left above Z 70 is 20 thick, its back 20 behind the grip.
    for (name, corner) in [("Fixed", [-60, -50, 70]), ("Moving", [-60, 70, 70])] {
        run(&mut s, "solid.box", with(block(corner, [120, 30, 20]), json!({"operation": "cut", "targets": [name]})));
    }
    for (name, y) in [("Fixed", -30), ("Moving", 80)] {
        for x in [-30, 30] {
            run(
                &mut s,
                "solid.cylinder",
                json!({"radius": 4, "height": 60, "base": [x, y, 40], "axis": [0, 0, 1], "operation": "cut", "targets": [name]}),
            );
        }
    }
    let path = dir.join("vise.step");
    run(&mut s, "file.export", json!({"path": path.to_string_lossy()}));
    sha256_hex(&std::fs::read(&path).unwrap())
}

#[test]
fn reversed_jaws_are_read_off_the_model_and_stand_turned_in_every_check() {
    let dir = folder();
    let hash = write_stepped_vise(dir.path());
    let mut s = Session { cam_fixture_folder: Some(dir.path().to_string_lossy().into_owned()), ..Session::default() };
    run(&mut s, "solid.box", json!({"length": 60, "width": 210, "height": 30, "body_name": "Part"}));
    // 210 wide: more than the 200 the vise opens as made.
    let mut workholding = serde_json::to_value(FixtureUse {
        id: String::new(), def: vise(&hash), config: plain(), at: None, offset: None, idle: false, group: None, joined: None, joint: None, piece: None, jaws: None,
    })
    .unwrap();
    let asked = |w: &Value| json!({"stock_around": {"side": 0, "top": 0, "bottom": 0}, "workholding": [w]});
    let drawn = crate::cmd::manufacture_pick::preview(&s, &asked(&workholding)).unwrap();
    // The grip face 30 in front of the bolts, the raised back 10 in front of them the other way:
    // each jaw stands 40 further back turned.
    assert_eq!(drawn.wide_reversed, vec![("vise".to_string(), [true, true], 280.0)], "{:?}", drawn.open_too_far);
    assert_eq!(drawn.can_reverse, vec![("vise".to_string(), [true; 3])]);
    // With its own jaws cut to a gripper step there is no way round for either, and none is offered.
    let mut stepped: FixtureUse = serde_json::from_value(workholding.clone()).unwrap();
    stepped.config.jaw_set = solidcraft_cam_fixture::pair::fit_step(&mut stepped.def).ok();
    let drawn = crate::cmd::manufacture_pick::preview(&s, &asked(&serde_json::to_value(stepped).unwrap())).unwrap();
    assert_eq!(drawn.can_reverse, vec![("vise".to_string(), [false; 3])]);
    workholding["config"]["reversed"] = json!({"fixed": true, "moving": true});
    let drawn = crate::cmd::manufacture_pick::preview(&s, &asked(&workholding)).unwrap();
    assert!(drawn.open_too_far.is_empty() && drawn.reversed.is_empty(), "{drawn:?}");
    run(&mut s, "cam.setup.create", asked(&workholding));
    let st = crate::cmd::manufacture_stock_joint::follow(&s, &s.doc.manufacture.setups[0]).into_owned();
    let turns = &st.workholding[0].config.reversed.as_ref().unwrap().turns;
    let fixed = turns[0].fixed.as_ref().unwrap();
    assert!((fixed.back - 40.0).abs() < 1e-6 && (fixed.rise - 20.0).abs() < 1e-6 && (fixed.about[1] + 30.0).abs() < 1e-6, "{fixed:?}");

    let solids = fixture_solids(&st, Some(dir.path()), None, &|| false).unwrap();
    assert!(solids.unchecked.is_empty(), "{:?}", solids.unchecked);
    let Stock::Box { min, max, .. } = st.stock else { panic!("a box") };
    let bounds = |name: &str| solids.solids.iter().find(|b| b.body == name).unwrap().solid.exact_bounds().unwrap();
    // Turned, each jaw's low step reaches 30 under the stock, its raised part stands behind the
    // stock's side: 70 from the step's edge to the back of the turned grip face.
    let (one, two) = (bounds("Fixed"), bounds("Moving"));
    assert!((one.max.y - (min[1] + 30.0)).abs() < 1e-6 && (two.min.y - (max[1] - 30.0)).abs() < 1e-6, "{one:?} {two:?}");
    assert!((one.min.y - (min[1] - 20.0)).abs() < 1e-6 && (one.max.z - (min[2] + 20.0)).abs() < 1e-6, "{one:?}");
    let obstacles = fixture_obstacles(&solids).unwrap();
    let mid = [(min[0] + max[0]) / 2.0, min[1] + 1.0, min[2] + 1.0];
    assert!(obstacles[0].1.signed_distance(Vec3::new(mid[0], mid[1], mid[2])).unwrap() > 0.0, "the stock's corner is clear");
    assert!(obstacles[0].1.signed_distance(Vec3::new(mid[0], min[1] - 10.0, mid[2])).unwrap() < 0.0, "the raised part is behind it");
}

/// A vise like a Kurt, written into `dir`: each jaw 20 thick and 40 high, bolted on from the side to
/// a block 34 high, 60 deep behind the fixed jaw and 100 behind the moving one, its two bolt holes
/// right through. The definition's jaws are the jaw and the block.
fn side_bolted_vise(dir: &std::path::Path) -> FixtureDef {
    let mut s = Session::default();
    let boxes = [
        ("Body", [-60, -100, 0], [120, 300, 50]),
        ("Fixed", [-60, -20, 50], [120, 20, 40]),
        ("Fixed block", [-60, -80, 50], [120, 60, 34]),
        ("Moving", [-60, 50, 50], [120, 20, 40]),
        ("Moving block", [-60, 70, 50], [120, 100, 34]),
    ];
    for (name, corner, size) in boxes {
        let p = json!({"length": size[0], "width": size[1], "height": size[2], "corner": corner, "operation": "new_body", "body_name": name});
        run(&mut s, "solid.box", p);
    }
    for (names, y, long) in [(["Fixed", "Fixed block"], -90, 100), (["Moving", "Moving block"], 40, 140)] {
        for x in [-30, 30] {
            let p = json!({"radius": 4, "height": long, "base": [x, y, 70], "axis": [0, 1, 0], "operation": "cut", "targets": names});
            run(&mut s, "solid.cylinder", p);
        }
    }
    let path = dir.join("vise.step");
    run(&mut s, "file.export", json!({"path": path.to_string_lossy()}));
    let mut def = vise(&alone(&path));
    for (part, block) in def.parts.iter_mut().filter(|p| p.role != PartRole::Base).zip(["Fixed block", "Moving block"]) {
        part.bodies.push(block.into());
    }
    def
}

/// George, 2026-12-30: a Kurt's jaws go from the inside to the outside, and "just one may be moved".
#[test]
fn a_jaw_bolted_on_from_the_side_goes_to_the_outside_in_every_check() {
    let dir = folder();
    let def = side_bolted_vise(dir.path());
    let mut s = Session { cam_fixture_folder: Some(dir.path().to_string_lossy().into_owned()), ..Session::default() };
    run(&mut s, "solid.box", json!({"length": 60, "width": 310, "height": 30, "body_name": "Part"}));
    let mut workholding = serde_json::to_value(FixtureUse {
        id: String::new(), def, config: plain(), at: None, offset: None, idle: false, group: None, joined: None, joint: None, piece: None, jaws: None,
    })
    .unwrap();
    let asked = |w: &Value| json!({"stock_around": {"side": 0, "top": 0, "bottom": 0}, "workholding": [w]});
    // 310 is past the 200 it opens as made. The moving jaw outside adds its block,
    // 100, and the 20 it takes up on the inside: 320, so the fixed jaw can stay.
    let drawn = crate::cmd::manufacture_pick::preview(&s, &asked(&workholding)).unwrap();
    assert_eq!(drawn.wide_reversed, vec![("vise".to_string(), [false, true], 320.0)], "{:?}", drawn.open_too_far);

    for (fixed, moving) in [(false, true), (true, true)] {
        workholding["config"]["reversed"] = json!({"fixed": fixed, "moving": moving});
        let drawn = crate::cmd::manufacture_pick::preview(&s, &asked(&workholding)).unwrap();
        assert!(drawn.open_too_far.is_empty() && drawn.reversed.is_empty(), "{:?} {:?}", drawn.open_too_far, drawn.reversed);
        run(&mut s, "cam.setup.create", asked(&workholding));
        let st = crate::cmd::manufacture_stock_joint::follow(&s, s.doc.manufacture.setups.last().unwrap()).into_owned();
        let solids = fixture_solids(&st, Some(dir.path()), None, &|| false).unwrap();
        assert!(solids.unchecked.is_empty(), "{:?}", solids.unchecked);
        let Stock::Box { min, max, .. } = st.stock else { panic!("a box") };
        let bounds = |name: &str| solids.solids.iter().find(|b| b.body == name).unwrap().solid.exact_bounds().unwrap();
        // The stock sits on the blocks, 34 up from the bed, and the jaws hold 6 of it.
        let (jaw, block) = (bounds("Moving"), bounds("Moving block"));
        assert!((jaw.min.y - max[1]).abs() < 1e-6 && (jaw.max.y - (max[1] + 20.0)).abs() < 1e-6, "{jaw:?}");
        assert!((jaw.max.z - (min[2] + 6.0)).abs() < 1e-6 && (block.max.z - min[2]).abs() < 1e-6, "{jaw:?} {block:?}");
        assert!((block.max.y - max[1]).abs() < 1e-6 && (block.min.y - (max[1] - 100.0)).abs() < 1e-6, "{block:?}");
        let (jaw, block) = (bounds("Fixed"), bounds("Fixed block"));
        assert!((jaw.max.y - min[1]).abs() < 1e-6 && (jaw.min.y - (min[1] - 20.0)).abs() < 1e-6, "{jaw:?}");
        let near = if fixed { min[1] + 60.0 } else { min[1] - 20.0 };
        assert!((block.max.y - near).abs() < 1e-6, "{block:?}");
    }
}

#[test]
fn a_vise_running_a_copy_is_closed_on_it_like_the_holder() {
    let dir = folder();
    let hash = write_vise(dir.path());
    // 60 x 60 stock: the holder opens to 60, its moving jaw 10 mm past where it is drawn, its
    // frame at (30, 0, -80). The second stands 240 mm along X.
    let mut st = setup(Stock::Box { min: [0.0, 0.0, -30.0], max: [60.0, 60.0, 0.0], tenon: None }, vise(&hash), plain());
    let at = Some(Frame { origin: [270.0, 0.0, -80.0], x_axis: [1.0, 0.0, 0.0], z_axis: [0.0, 0.0, 1.0] });
    let g55 = Some(solidcraft_doc::manufacture::model::WorkOffset::Standard { number: 55 });
    st.workholding.push(FixtureUse {
        id: "vise-2".into(),
        def: vise(&hash),
        config: plain(),
        at,
        offset: g55,
        idle: false,
        group: None,
        joined: None, joint: None,
        piece: None,
        jaws: None,
    });
    let moving = |st: &Setup| {
        let solids = fixture_solids(st, Some(dir.path()), None, &|| false).unwrap();
        assert!(solids.unchecked.is_empty(), "{:?}", solids.unchecked);
        solids.solids.iter().find(|s| s.fixture == "vise-2" && s.body == "Moving").unwrap().solid.exact_bounds().unwrap()
    };
    // Idle, it stands as drawn: 50 mm open.
    let idle = moving(&st);
    assert!(near(idle.min, [210.0, 50.0, -30.0]) && near(idle.max, [330.0, 70.0, 10.0]), "{idle:?}");
    // Running a copy, it is closed on that copy as the holder is on the stock: 60 mm open.
    st.run_on.push(solidcraft_doc::manufacture::model::RunOn { use_id: "vise-2".into(), offset_place: None });
    let run = moving(&st);
    assert!(near(run.min, [210.0, 60.0, -30.0]) && near(run.max, [330.0, 80.0, 10.0]), "{run:?}");
    // And the setup's placement says how its copy is moved from the stock.
    let placed = solidcraft_cam_fixture::place_setup(&st, None).unwrap();
    assert_eq!(placed.runs.len(), 1);
    assert_eq!(placed.runs[0].motion.origin, [240.0, 0.0, 0.0]);
}
