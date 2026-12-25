//! Clicks on the stock and on a placed vise, and the probings made from them.

use std::sync::Arc;

use serde_json::Value;
use solidcraft_derive::json;
use solidcraft_doc::manufacture::model::{FixtureConfig, Move, MoveKind, Parallels, Toolpath};

use super::super::manufacture_fixture_solids::tests::{folder, plain, vise, write_vise};
use super::*;

const NEAR: f64 = 1e-6;

fn run(s: &mut Session, id: &str, params: Value) -> Value {
    s.execute(id, &params).unwrap_or_else(|e| panic!("{id} {params}: {e}"))
}

fn near(a: Point, b: Point) -> bool {
    a.iter().zip(&b).all(|(a, b)| (a - b).abs() < NEAR)
}

fn face(name: &str) -> ZeroGeometry {
    ZeroGeometry::Face { name: name.into() }
}

fn axis(name: &str) -> ZeroGeometry {
    ZeroGeometry::Axis { name: name.into() }
}

/// 60 x 50 x 30, its top at z 0.
fn blank() -> Stock {
    Stock::Box { min: [0.0, 0.0, -30.0], max: [60.0, 50.0, 0.0], tenon: None }
}

/// On 25 mm parallels, so the 40 mm jaws hold 15 mm of the blank and end at z -15.
fn on_parallels() -> FixtureConfig {
    FixtureConfig { parallels: Some(Parallels { height: 25.0, fixed_thickness: 3.0, moving_thickness: 6.0, length: None }), ..plain() }
}

/// A 40 x 30 x 20 part in `stock`, held in the test vise when `config` is given, with a probe.
fn job(stock: Stock, config: Option<FixtureConfig>, dir: &Path) -> Session {
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 40, "width": 30, "height": 20, "corner": [10, 10, -25], "body_name": "Part"}));
    run(&mut s, "cam.setup.create", json!({}));
    run(
        &mut s,
        "cam.tools.add",
        json!({"tools": [{
            "id": "P", "number": 24, "length_offset": 24, "diameter_offset": 24,
            "kind": "probe", "description": "6 mm probe", "vendor": null, "product_id": null,
            "diameter": 6.0, "corner_radius": 3.0, "tip_angle": null, "flute_length": 30.0,
            "shoulder_length": 50.0, "body_length": 50.0, "overall_length": 100.0, "shaft_diameter": 6.0,
            "flutes": 0, "thread_pitch": null, "material": null, "coolant": "off", "holder": null, "presets": []
        }]}),
    );
    let hash = write_vise(dir);
    let mut su = s.doc.manufacture.setups[0].clone();
    su.wcs.origin = [0.0; 3];
    su.stock = stock;
    su.workholding = config.into_iter().map(|config| FixtureUse { id: String::new(), def: vise(&hash), config, at: None, offset: None }).collect();
    Arc::make_mut(&mut s.doc_mut().manufacture).setups[0] = su;
    s.cam_fixture_folder = Some(dir.to_string_lossy().into_owned());
    s
}

fn setup(s: &Session) -> &Setup {
    &s.doc.manufacture.setups[0]
}

fn clicked(s: &Session, on: ProbeOn, from: Point, along: Point) -> ZeroPick {
    probe_pick(s, setup(s), on, from, along).unwrap().expect("the click meets something")
}

/// The probe operation made on `picks`, its tip `depth` under the top when typed, and its toolpath.
fn made(s: &mut Session, probe: &str, picks: &[ZeroPick], depth: Option<f64>) -> (Value, Toolpath) {
    let id = setup(s).id.clone();
    let op = run(
        s,
        "cam.operation.create",
        json!({"setup": id, "tool": "P",
               "kind": {"kind": "three_axis", "strategy": "probe", "probe": probe, "target": [], "picks": picks, "depth": depth},
               "spindle_rpm": 0.0, "cutting_feed": 1016.0, "plunge_feed": 1016.0, "coolant": "off"}),
    )["operation"]
        .clone();
    run(s, "cam.operation.generate", json!({"operation": op}));
    let t = serde_json::from_value(run(s, "cam.toolpath", json!({"operation": op}))["toolpath"].clone()).unwrap();
    (op, t)
}

fn probed(s: &mut Session, probe: &str, picks: &[ZeroPick]) -> Toolpath {
    made(s, probe, picks, None).1
}

fn cycles(t: &Toolpath) -> Vec<&Move> {
    t.moves.iter().filter(|m| matches!(m.kind, MoveKind::Probe { .. })).collect()
}

/// The findings but the plain notes.
fn faults(t: &Toolpath) -> Vec<&FindingKind> {
    t.findings.iter().map(|f| &f.kind).filter(|k| !matches!(k, FindingKind::Note { .. })).collect()
}

fn says_empty(t: &Toolpath) -> bool {
    t.findings.iter().any(|f| f.kind == FindingKind::ProbeEmptyFixture && f.kind.holds_post())
}

#[test]
fn a_click_on_the_stock_names_its_side_in_the_setups_axes() {
    let dir = folder();
    let mut s = job(blank(), None, dir.path());
    let st = s.world_state().unwrap();
    let click = |s: &Session, stock: &Stock, from, along| stock_from_click(&st, stock, &setup(s).wcs, from, along).unwrap();
    let hit = click(&s, &blank(), [20.0, 30.0, 100.0], [0.0, 0.0, -1.0]).unwrap();
    assert!(hit.geometry == face("+z") && hit.body.is_none() && near(hit.at, [20.0, 30.0, 0.0]), "{hit:?}");
    let hit = click(&s, &blank(), [200.0, 30.0, -10.0], [-1.0, 0.0, 0.0]).unwrap();
    assert!(hit.geometry == face("+x") && near(hit.at, [60.0, 30.0, -10.0]), "{hit:?}");
    assert_eq!(click(&s, &blank(), [200.0, 30.0, 10.0], [-1.0, 0.0, 0.0]), None, "over the top of it");
    // The bottom is met, and refused for a probe.
    assert!(probe_pick(&s, setup(&s), ProbeOn::Stock, [20.0, 30.0, -100.0], [0.0, 0.0, 1.0]).unwrap_err().contains("bottom"));
    // X turned a quarter: the setup's +X side is the one facing the design's +Y.
    Arc::make_mut(&mut s.doc_mut().manufacture).setups[0].wcs.x_axis = [0.0, 1.0, 0.0];
    let hit = click(&s, &blank(), [-20.0, 100.0, -10.0], [0.0, -1.0, 0.0]).unwrap();
    assert!(hit.geometry == face("+x") && near(hit.at, [-20.0, 60.0, -10.0]), "{hit:?}");
    // Round stock and a tube: the round walls answer as axes.
    Arc::make_mut(&mut s.doc_mut().manufacture).setups[0].wcs.x_axis = [1.0, 0.0, 0.0];
    let bar = Stock::Cylinder { center: [0.0; 3], radius: 25.0, z_min: -30.0, z_max: 0.0 };
    let hit = click(&s, &bar, [100.0, 0.0, -10.0], [-1.0, 0.0, 0.0]).unwrap();
    assert!(hit.geometry == axis(ROUND_SIDE) && near(hit.at, [25.0, 0.0, -10.0]), "{hit:?}");
    let tube = Stock::Tube { center: [0.0; 3], outer_radius: 25.0, inner_radius: 20.0, z_min: -30.0, z_max: 0.0 };
    let hit = click(&s, &tube, [0.0, 0.0, -10.0], [-1.0, 0.0, 0.0]).unwrap();
    assert!(hit.geometry == axis(TUBE_HOLE) && near(hit.at, [-20.0, 0.0, -10.0]), "{hit:?}");
    // Carried from an earlier setup: refused in words.
    let carried = Stock::FromSetup { setup: "S".into(), cuts: vec![] };
    assert!(stock_from_click(&st, &carried, &setup(&s).wcs, [0.0; 3], [1.0, 0.0, 0.0]).unwrap_err().contains("earlier setup"));
}

#[test]
fn a_click_on_a_vise_names_the_jaw_where_it_stands() {
    let dir = folder();
    let s = job(blank(), Some(plain()), dir.path());
    let su = setup(&s);
    let click = |from, along| fixture_from_click(&su.workholding, &su.stock, None, &su.wcs, dir.path(), from, along).unwrap();
    // The moving jaw's face on the blank, at y 50.
    let hit = click([30.0, 25.0, 5.0], [0.0, 2.0, 0.0]).unwrap();
    assert!(hit.fixture == "vise" && hit.body == "Moving" && hit.unusable.is_none() && near(hit.at, [30.0, 50.0, 5.0]), "{hit:?}");
    // Down on the fixed jaw, whose top is at z 10, and between the jaws on the vise's bed.
    let hit = click([30.0, -10.0, 100.0], [0.0, 0.0, -1.0]).unwrap();
    assert!(hit.body == "Fixed" && near(hit.at, [30.0, -10.0, 10.0]), "{hit:?}");
    let hit = click([30.0, 25.0, 100.0], [0.0, 0.0, -1.0]).unwrap();
    assert!(hit.body == "Body" && near(hit.at, [30.0, 25.0, -30.0]), "{hit:?}");
    assert_eq!(click([500.0, 25.0, 100.0], [0.0, 0.0, -1.0]), None);
    // What it picked is drawn there: the bed's outline at z -30.
    let bed = clicked(&s, ProbeOn::Fixture, [30.0, 25.0, 100.0], [0.0, 0.0, -1.0]);
    let lines = pick_outlines(&s, su, &[bed]).remove(0).unwrap();
    assert!(!lines.is_empty() && lines.iter().flatten().all(|q| (q[2] + 30.0).abs() < NEAR), "{lines:?}");
}

#[test]
fn a_side_of_the_stock_is_measured_clear_of_the_jaws() {
    let dir = folder();
    let mut s = job(blank(), Some(on_parallels()), dir.path());
    // Its +X side, at x 60: the ball starts 3 + 5.08 off it, 7 under the top.
    let side = clicked(&s, ProbeOn::Stock, [200.0, 25.0, -5.0], [-1.0, 0.0, 0.0]);
    let t = probed(&mut s, "surface_x", &[side]);
    assert!(cycles(&t).len() == 1 && near(cycles(&t)[0].to, [68.08, 25.0, -7.0]), "{t:?}");
    // The vise was read and checked, so it is not named as unchecked.
    assert_eq!(faults(&t), Vec::<&FindingKind>::new());
    // Over the jaws, which end at z -15: the +Y side is reached above them.
    let back = clicked(&s, ProbeOn::Stock, [30.0, 200.0, -5.0], [0.0, -1.0, 0.0]);
    let t = probed(&mut s, "surface_y", std::slice::from_ref(&back));
    assert!(cycles(&t).len() == 1 && near(cycles(&t)[0].to, [30.0, 58.08, -7.0]) && faults(&t).is_empty(), "{t:?}");
    // Held by all of the jaws, which then stand 10 over the blank: it can't be, and is said.
    let mut s = job(blank(), Some(plain()), dir.path());
    let t = probed(&mut s, "surface_y", &[back]);
    assert!(cycles(&t).is_empty() && faults(&t).iter().any(|k| matches!(k, FindingKind::ProbeCycleLeftOut { .. })), "{t:?}");
}

/// A clamp modeled in the design is kept clear of like a library vise, with no word that it is
/// not: beside the stock in a vise, and beside the part in a setup the clamp alone holds.
#[test]
fn a_fixture_body_of_the_design_is_checked_and_not_said_as_unchecked() {
    let clamped = |held: Option<FixtureConfig>, x: f64, top: f64, dir: &Path| {
        let mut s = job(blank(), held, dir);
        let clamp = json!({"length": 18, "width": 20, "height": 20, "corner": [x, 15, top - 20.0], "operation": "new_body", "body_name": "Clamp"});
        run(&mut s, "solid.box", clamp);
        Arc::make_mut(&mut s.doc_mut().manufacture).setups[0].fixture_bodies = vec!["Clamp".into()];
        s
    };
    // The stock's side at x 60, its top at 0.
    let stock = |top: f64| {
        let dir = folder();
        let mut s = clamped(Some(on_parallels()), 62.0, top, dir.path());
        let pick = clicked(&s, ProbeOn::Stock, [100.0, 25.0, -5.0], [-1.0, 0.0, 0.0]);
        probed(&mut s, "surface_x", &[pick])
    };
    // The part's side at x 50, its top at -5, with nothing picked on the stock or a fixture.
    let part = |top: f64| {
        let dir = folder();
        let mut s = clamped(None, 52.0, top, dir.path());
        let id = setup(&s).id.clone();
        let east = super::super::manufacture_toolpath::tests::face_named(
            &s,
            |f| matches!(f, FaceSurface::Plane { normal, point } if normal.x > 0.99 && (point.x - 50.0).abs() < 1e-9),
        );
        let made = run(
            &mut s,
            "cam.operation.create",
            json!({"setup": id, "tool": "P", "kind": {"kind": "three_axis", "strategy": "probe", "probe": "surface_x", "target": [east]},
                   "spindle_rpm": 0.0, "cutting_feed": 1016.0, "plunge_feed": 1016.0, "coolant": "off"}),
        );
        run(&mut s, "cam.operation.generate", json!({"operation": made["operation"]}));
        serde_json::from_value::<Toolpath>(run(&mut s, "cam.toolpath", json!({"operation": made["operation"]}))["toolpath"].clone()).unwrap()
    };
    let near = |k: &&FindingKind| matches!(k, FindingKind::ProbeNearFixture { fixture, .. } if fixture.contains("Clamp"));
    for (far, close) in [(stock(-20.0), stock(-4.5)), (part(-25.0), part(-9.5))] {
        assert!(cycles(&far).len() == 1 && faults(&far).is_empty(), "{far:?}");
        // Higher than the wall's top lets it go: that is said, and only that.
        assert!(faults(&close).len() == 1 && faults(&close).iter().all(near), "{close:?}");
    }
}

#[test]
fn a_vise_is_measured_where_its_jaws_are() {
    let dir = folder();
    let mut s = job(blank(), Some(on_parallels()), dir.path());
    // The top of the fixed jaw, beside the blank: clear with the blank in.
    let top = clicked(&s, ProbeOn::Fixture, [30.0, -10.0, 100.0], [0.0, 0.0, -1.0]);
    let t = probed(&mut s, "surface_z", &[top]);
    assert!(cycles(&t).len() == 1 && !says_empty(&t) && faults(&t).is_empty(), "{t:?}");
    // The middle between the jaws: the blank is there, so it is made for the empty vise and said.
    let fixed = clicked(&s, ProbeOn::Fixture, [30.0, 25.0, -20.0], [0.0, -1.0, 0.0]);
    let moving = clicked(&s, ProbeOn::Fixture, [30.0, 25.0, -20.0], [0.0, 1.0, 0.0]);
    let t = probed(&mut s, "pocket_y", &[fixed.clone(), moving.clone()]);
    assert!(cycles(&t).len() == 1 && (cycles(&t)[0].to[1] - 25.0).abs() < NEAR && says_empty(&t), "{t:?}");
    // A 40 wide blank: the moving jaw closes to it, and the same picks follow.
    let narrow = Stock::Box { min: [0.0, 0.0, -30.0], max: [60.0, 40.0, 0.0], tenon: None };
    let mut s = job(narrow, Some(on_parallels()), dir.path());
    let t = probed(&mut s, "pocket_y", &[fixed.clone(), moving.clone()]);
    assert!(cycles(&t).len() == 1 && (cycles(&t)[0].to[1] - 20.0).abs() < NEAR, "{t:?}");
    // The vise taken out, or its jaw no longer there: never the old place, and why is said.
    let mut s = job(blank(), None, dir.path());
    let t = probed(&mut s, "surface_y", std::slice::from_ref(&fixed));
    assert!(
        t.moves.is_empty() && matches!(&t.findings[0].kind, FindingKind::NotMade { why, .. } if why.contains("no longer in this setup")),
        "{t:?}"
    );
    let mut s = job(blank(), Some(on_parallels()), dir.path());
    let gone = ZeroPick::Fixture { fixture: "vise".into(), body: "Riser".into(), geometry: face("Riser:face:0") };
    let t = probed(&mut s, "surface_y", &[gone, fixed]);
    assert!(cycles(&t).len() == 1 && faults(&t).iter().any(|k| matches!(k, FindingKind::PickLeftOut { why, .. } if why.contains("Riser"))), "{t:?}");
}

/// A web across the vise's own jaws keeps the ball's tip a millimetre over them, and one that
/// can't is made and named in red (the shop's bar, .003 in over the jaws, 2026-12-25).
#[test]
fn a_probe_over_a_library_vises_jaws_stays_clear_or_says_how_close() {
    let web = |parallels: f64| {
        let dir = folder();
        let config =
            FixtureConfig { parallels: Some(Parallels { height: parallels, fixed_thickness: 3.0, moving_thickness: 6.0, length: None }), ..plain() };
        let mut s = job(blank(), Some(config), dir.path());
        let id = setup(&s).id.clone();
        let made = run(
            &mut s,
            "cam.operation.create",
            json!({"setup": id, "tool": "P", "kind": {"kind": "three_axis", "strategy": "probe", "probe": "web_y", "target": [], "from_stock": true},
                   "spindle_rpm": 0.0, "cutting_feed": 1016.0, "plunge_feed": 1016.0, "coolant": "off"}),
        );
        run(&mut s, "cam.operation.generate", json!({"operation": made["operation"]}));
        let t: Toolpath = serde_json::from_value(run(&mut s, "cam.toolpath", json!({"operation": made["operation"]}))["toolpath"].clone()).unwrap();
        let tip = t.moves.iter().find_map(|m| match &m.kind {
            MoveKind::Probe { cycle: solidcraft_doc::manufacture::model::ProbeCycle::Web { z, .. }, .. } => Some(*z),
            _ => None,
        });
        let close = t.findings.iter().find_map(|f| match &f.kind {
            FindingKind::ProbeNearFixture { gap, .. } if f.kind.holds_post() => Some(*gap),
            _ => None,
        });
        (tip, close, t)
    };
    // Jaws 40 tall, the blank's bottom at -30 on the parallels: their tops are at 10 - parallels.
    // On 25 (-15) the tip is 7 under the top. On 16.5 (-6.5) that is .5 over them: lifted to 1.
    let (tip, close, t) = web(25.0);
    assert!((tip.unwrap() + 7.0).abs() < NEAR && close.is_none(), "{t:?}");
    let (tip, close, t) = web(16.5);
    assert!((tip.unwrap() + 5.5).abs() < NEAR && close.is_none(), "{t:?}");
    // On 14.5 (-4.5) the wall's top lets the tip go no higher than -4: .5 over them, in red.
    let (tip, close, t) = web(14.5);
    assert!((tip.unwrap() + 4.0).abs() < NEAR && (close.unwrap() - 0.5).abs() < NEAR, "{t:?}");
}

#[test]
fn a_body_as_the_stock_is_measured_on_its_own_faces() {
    let dir = folder();
    let mut s = job(blank(), None, dir.path());
    run(&mut s, "solid.box", json!({"length": 60, "width": 50, "height": 30, "corner": [0, 0, -30], "operation": "new_body", "body_name": "Blank"}));
    Arc::make_mut(&mut s.doc_mut().manufacture).setups[0].stock = Stock::Body { body: "Blank".into(), also: vec![] };
    let side = clicked(&s, ProbeOn::Stock, [200.0, 25.0, -5.0], [-1.0, 0.0, 0.0]);
    let t = probed(&mut s, "surface_x", &[side]);
    assert!(cycles(&t).len() == 1 && near(cycles(&t)[0].to, [68.08, 25.0, -7.0]) && faults(&t).is_empty(), "{t:?}");
}

#[test]
fn a_fixture_the_kernel_cannot_section_is_named_and_takes_no_cycle_away() {
    let dir = folder();
    let mut s = job(blank(), Some(on_parallels()), dir.path());
    let stl = dir.path().join("block.stl");
    let mut block = Session::default();
    run(&mut block, "solid.box", json!({"length": 200, "width": 200, "height": 60, "corner": [-70, -70, -50], "body_name": "Block"}));
    run(&mut block, "file.export", json!({"path": stl.to_string_lossy()}));
    run(&mut s, "file.insert_mesh", json!({"path": stl.to_string_lossy()}));
    let st = s.world_state().unwrap();
    let su = setup(&s);
    let mut solids = fixture_solids(su, Some(dir.path()), None, &|| false).unwrap();
    let mesh = st.bodies.iter().find(|b| b.body.is_mesh()).expect("the mesh");
    solids.solids[0].solid = mesh.body.clone();
    let frame = Frame::of_wcs(&su.wcs).unwrap();
    let mut around = Around { frame: &frame, reach: None, floor: -40.0, idle: false, stop: None, obstacles: Vec::new() };
    let standing = Standing::new(&st, su, Some(dir.path()), None, &|| false);
    let said = standing.keep_clear_of(&solids, &mut around, &|_| ObstacleKind::Fixture, None).unwrap();
    assert!(matches!(&said[..], [FindingKind::FixtureUnchecked { fixture, .. }] if fixture == "vise"), "{said:?}");
    // The box round it all would stand over the blank; the two bodies that read are still there.
    assert!(around.obstacles.len() == 2 && around.obstacles.iter().all(|o| o.top < 0.0), "{:?}", around.obstacles);
}

#[test]
fn a_probing_with_no_cycle_to_make_reads_no_vise_in_slices() {
    // A wall too short for the probe was said after 127.6 s: with no cycle nothing told where the
    // probe goes, so every body of the vise was cut at every height first (2026-12-24).
    let dir = folder();
    let mut s = job(blank(), Some(on_parallels()), dir.path());
    let side = clicked(&s, ProbeOn::Stock, [-100.0, 25.0, -5.0], [1.0, 0.0, 0.0]);
    assert_eq!(cycles(&made(&mut s, "surface_x", std::slice::from_ref(&side), None).1).len(), 1);
    // Typed under the wall's foot: no wall there to touch.
    let (_, t) = made(&mut s, "surface_x", &[side], Some(33.5));
    let short =
        |k: &&FindingKind| matches!(k, FindingKind::ProbeCycleLeftOut { why: solidcraft_doc::manufacture::model::ProbeLeftOut::WallTooShort, .. });
    assert!(t.moves.is_empty() && faults(&t).iter().any(short), "{t:?}");
    assert!(!faults(&t).iter().any(|k| matches!(k, FindingKind::FixtureUnchecked { .. })), "{t:?}");
    // What is kept of the vise is a box for each body, for its height; with a cycle, its slices.
    let st = s.world_state().unwrap();
    let su = setup(&s);
    let solids = fixture_solids(su, Some(dir.path()), None, &|| false).unwrap();
    let standing = Standing::new(&st, su, Some(dir.path()), None, &|| false);
    let frame = Frame::of_wcs(&su.wcs).unwrap();
    let read = |idle: bool| {
        let mut around = Around { frame: &frame, reach: None, floor: f64::NEG_INFINITY, idle, stop: None, obstacles: Vec::new() };
        let said = standing.keep_clear_of(&solids, &mut around, &|_| ObstacleKind::Fixture, None).unwrap();
        assert!(said.is_empty(), "{said:?}");
        around.obstacles
    };
    let (boxes, slices) = (read(true), read(false));
    assert_eq!(boxes.len(), solids.solids.len());
    let top = |o: &[Obstacle]| o.iter().map(|o| o.top).fold(f64::NEG_INFINITY, f64::max);
    // The kernel's box is a hair (2e-5) over the body.
    assert!((0.0..1e-3).contains(&(top(&boxes) - top(&slices))), "{} {}", top(&boxes), top(&slices));
}

#[test]
fn a_probe_lifted_over_a_jaw_still_sees_the_step_beside_it() {
    // A web across a blank 60 x 50, its tip 7 under the top. The jaw on the -Y side is at -6.5
    // where the ball passes, so the tip is lifted to -5.5. Its back stands to -2, over where the
    // tip was going and beside the ball, whose far side comes down at Y -11.08.
    let web = |step: f64| {
        let dir = folder();
        let mut s = job(blank(), None, dir.path());
        run(
            &mut s,
            "solid.box",
            json!({"length": 80, "width": 40, "height": 20, "corner": [-10, -41, -26.5], "operation": "new", "body_name": "Jaw"}),
        );
        run(
            &mut s,
            "solid.box",
            json!({"length": 80, "width": 41.0 + step, "height": 10, "corner": [-10, -41, -12], "operation": "join", "targets": ["Jaw"]}),
        );
        // Steps out of the probe's reach, at heights of their own.
        run(&mut s, "solid.box", json!({"length": 5, "width": 5, "height": 3.3, "corner": [-10, -41, -2], "operation": "join", "targets": ["Jaw"]}));
        let mut su = setup(&s).clone();
        su.fixture_bodies = vec!["Jaw".into()];
        Arc::make_mut(&mut s.doc_mut().manufacture).setups[0] = su;
        let picks = [200.0, -200.0].map(|y| clicked(&s, ProbeOn::Stock, [30.0, y, -5.0], [0.0, -f64::signum(y), 0.0]));
        made(&mut s, "web_y", &picks, None).1
    };
    let tip = |t: &Toolpath| match cycles(t).first()?.kind {
        MoveKind::Probe { cycle: solidcraft_doc::manufacture::model::ProbeCycle::Web { z, .. }, .. } => Some(z),
        _ => None,
    };
    let left_out = |t: &Toolpath| faults(t).iter().any(|k| matches!(k, FindingKind::ProbeCycleLeftOut { .. }));
    let clear = web(-11.3);
    assert!((tip(&clear).expect("a cycle") + 5.5).abs() < 1e-3 && !left_out(&clear), "{clear:?}");
    let hit = web(-10.8);
    assert!(tip(&hit).is_none() && left_out(&hit), "{hit:?}");
}

#[test]
fn a_jaw_probing_goes_out_of_date_when_the_stock_it_closes_on_changes_in_an_earlier_setup() {
    let dir = folder();
    let mut s = job(blank(), Some(on_parallels()), dir.path());
    let mut second = setup(&s).clone();
    second.id = "second".into();
    second.stock = Stock::FromSetup { setup: setup(&s).id.clone(), cuts: vec![] };
    Arc::make_mut(&mut s.doc_mut().manufacture).setups.push(second);
    let jaw = ZeroPick::Fixture { fixture: "vise".into(), body: "Moving".into(), geometry: face("Moving:face:0") };
    let op = run(
        &mut s,
        "cam.operation.create",
        json!({"setup": "second", "tool": "P", "kind": {"kind": "three_axis", "strategy": "probe", "probe": "surface_y", "target": [], "picks": [jaw]},
               "spindle_rpm": 0.0, "cutting_feed": 1016.0, "plunge_feed": 1016.0, "coolant": "off"}),
    )["operation"]
        .as_str()
        .unwrap()
        .to_string();
    let key = |s: &Session| super::super::manufacture_toolpath::key_of(s, &op).unwrap().0;
    let before = key(&s);
    assert_eq!(before, key(&s));
    Arc::make_mut(&mut s.doc_mut().manufacture).setups[0].stock = Stock::Box { min: [0.0, 0.0, -30.0], max: [60.0, 40.0, 0.0], tenon: None };
    assert_ne!(before, key(&s), "the jaw closed 10 mm further");
}

#[test]
fn the_views_look_goes_to_another_thread_and_a_stopped_one_reads_no_fixture() {
    let dir = folder();
    let s = job(blank(), Some(plain()), dir.path());
    let jaw = clicked(&s, ProbeOn::Fixture, [30.0, 25.0, 5.0], [0.0, 1.0, 0.0]);
    let look = begin_probe_look(&s, setup(&s), true).unwrap();
    let here = pick_outlines(&s, setup(&s), std::slice::from_ref(&jaw));
    assert!(here[0].as_ref().is_ok_and(|l| !l.is_empty()));
    let (there, stopped) = std::thread::spawn(move || {
        let picks = [jaw];
        (look.outlines(&picks, &|| false), look.outlines(&picks, &|| true))
    })
    .join()
    .unwrap();
    assert_eq!(there, here);
    assert!(stopped[0].is_err());
}

/// A second vise like the first, `along` further in X and `down` lower, which the setup runs in too if `run`.
fn second_vise(su: &mut Setup, along: f64, down: f64, run: bool) {
    use solidcraft_doc::manufacture::model::{Frame as Place, RunOn, WorkOffset};
    let held = place(&su.workholding, &su.stock, None).unwrap().fixtures[0].frame;
    let mut second = su.workholding[0].clone();
    second.id = "vise-2".into();
    second.at = Some(Place { origin: [held.origin[0] + along, held.origin[1], held.origin[2] - down], ..held });
    second.offset = Some(WorkOffset::Standard { number: 55 });
    su.workholding[0].offset = Some(WorkOffset::G54);
    su.workholding.push(second);
    if run {
        su.run_on = vec![RunOn { use_id: "vise-2".into(), offset_place: None }];
        assert_eq!(su.runs().len(), 2, "{:?}", su.run_findings());
    }
}

/// One setup cut in two vises: a clamp beside the second one only is what the probe meets there.
/// The one set of moves is planned to clear it, and where it can't, the line says in which vise.
#[test]
fn a_probe_is_kept_clear_in_every_vise_the_setup_runs_in() {
    // The clamp stands 2 to 20 off the blank's +X side, up to `top`, at the second vise.
    let side = |top: Option<f64>, both: bool| {
        let dir = folder();
        let mut s = job(blank(), Some(on_parallels()), dir.path());
        if let Some(top) = top {
            let clamp =
                json!({"length": 18, "width": 20, "height": 20, "corner": [362, 15, top - 20.0], "operation": "new_body", "body_name": "Clamp"});
            run(&mut s, "solid.box", clamp);
        }
        let su = &mut Arc::make_mut(&mut s.doc_mut().manufacture).setups[0];
        su.fixture_bodies = top.map(|_| "Clamp".to_string()).into_iter().collect();
        second_vise(su, 300.0, 0.0, both);
        let pick = clicked(&s, ProbeOn::Stock, [100.0, 25.0, -5.0], [-1.0, 0.0, 0.0]);
        probed(&mut s, "surface_x", &[pick])
    };
    // Nothing beside either vise, or a clamp the setup never goes to: as in one vise.
    for (top, both) in [(None, true), (Some(-7.5), false)] {
        let t = side(top, both);
        assert!(cycles(&t).len() == 1 && near(cycles(&t)[0].to, [68.08, 25.0, -7.0]) && faults(&t).is_empty(), "{t:?}");
    }
    // The clamp's top is .5 under the tip there: lifted to 1.
    let t = side(Some(-7.5), true);
    assert!(cycles(&t).len() == 1 && near(cycles(&t)[0].to, [68.08, 25.0, -6.5]) && faults(&t).is_empty(), "{t:?}");
    // Higher than the wall's top lets it go: said, with the vise it is in.
    let t = side(Some(-4.5), true);
    let close = |k: &&FindingKind| matches!(k, FindingKind::ProbeNearFixture { fixture, .. } if fixture.contains("Clamp") && fixture.contains("vise-2 (G55)"));
    assert!(faults(&t).iter().any(close), "{t:?}");
}

/// Two vises so close that the stock in one is in the probe's way in the other. The second stands
/// lower, so each side tells them apart: on the +X side the second's stock, a step down, is met
/// from the first; on the -X side the first's, a step up, from the second.
#[test]
fn the_stock_in_the_next_vise_is_kept_clear_of_from_each() {
    let side = |along: f64, down: f64, x: f64| {
        let dir = folder();
        let mut s = job(blank(), Some(on_parallels()), dir.path());
        second_vise(&mut Arc::make_mut(&mut s.doc_mut().manufacture).setups[0], along, down, true);
        let pick = clicked(&s, ProbeOn::Stock, [30.0 + 70.0 * x, 25.0, -5.0], [-x, 0.0, 0.0]);
        probed(&mut s, "surface_x", &[pick])
    };
    for x in [1.0, -1.0] {
        let t = side(300.0, 7.5, x);
        assert!(cycles(&t).len() == 1 && faults(&t).is_empty(), "{x}: {t:?}");
    }
    // The blank is 60 long, so 9 between the two. Down 7.5, the tip is lifted to 1 over it.
    let t = side(69.0, 7.5, 1.0);
    assert!(cycles(&t).len() == 1 && near(cycles(&t)[0].to, [68.08, 25.0, -6.5]) && faults(&t).is_empty(), "{t:?}");
    // Down 4.5, that is higher than the wall's top lets it go: said, with both vises.
    let t = side(69.0, 4.5, 1.0);
    let close = |k: &&FindingKind| matches!(k, FindingKind::ProbeNearFixture { fixture, .. } if fixture == "the stock in vise-2 (G55), probing in vise (G54)");
    assert!(cycles(&t).len() == 1 && faults(&t).iter().any(close), "{t:?}");
    // The other way it stands over the tip: nothing is probed.
    let t = side(69.0, 4.5, -1.0);
    assert!(cycles(&t).is_empty() && faults(&t).iter().any(|k| matches!(k, FindingKind::ProbeCycleLeftOut { .. })), "{t:?}");
}
