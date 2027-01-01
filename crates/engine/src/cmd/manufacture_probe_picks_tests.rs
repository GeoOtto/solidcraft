//! Clicks on the stock and on a placed vise, and the probings made from them.

use std::sync::Arc;

use serde_json::Value;
use solidcraft_derive::json;
use solidcraft_doc::manufacture::model::{FixtureConfig, JawCut, JawTurn, JawsTurned, Move, MoveKind, Parallels, ReversedJaws, Toolpath};

use super::super::manufacture_fixture_solids::tests::{folder, plain, vise, vise_with_housing, write_vise};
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
    su.workholding = config
        .into_iter()
        .map(|config| FixtureUse { id: String::new(), def: vise(&hash), config, at: None, offset: None, idle: false, group: None, joined: None, joint: None, piece: None, jaws: None })
        .collect();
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
    let (op, t) = made(s, probe, picks, None);
    // The part check agrees: no move of it meets the vise.
    assert_eq!(said(s, &op, &t), 0);
    let su = setup(s);
    let of = |id: &str| id == op.as_str().unwrap();
    let (op, tool) = (su.operations.iter().find(|o| of(&o.id)).unwrap(), &s.doc.manufacture.tools[0]);
    let (hits, _, unread) = super::super::manufacture_toolpath::library_fixture_hits(s, su, op, None, tool, &t, &|_| true, &|| false).unwrap();
    assert!(hits.is_empty() && unread.is_empty(), "{hits:?} {unread:?}");
    t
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
    // Carried from a setup that is not there: refused in words.
    let carried = Stock::FromSetup { setup: "S".into(), cuts: vec![], tenon: None };
    assert!(stock_from_click(&st, &carried, &setup(&s).wcs, [0.0; 3], [1.0, 0.0, 0.0]).unwrap_err().contains("not in the program"));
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

/// The vise's housing stands higher than the bed, in one body with it: a probe down between the
/// jaws meets neither, a nut on the bed is named, and a probe in the housing still hits.
#[test]
fn a_probe_between_the_jaws_is_clear_of_the_bed_beside_the_housing() {
    let dir = folder();
    // Parallels just higher than the nut, so the blank's end can be touched low down.
    let parallels = Some(Parallels { height: 21.7, fixed_thickness: 3.0, moving_thickness: 6.0, length: None });
    let mut s = job(blank(), Some(FixtureConfig { parallels, ..plain() }), dir.path());
    Arc::make_mut(&mut s.doc_mut().manufacture).setups[0].workholding[0].def = vise_with_housing(dir.path()).0;
    let end = [clicked(&s, ProbeOn::Stock, [-100.0, 25.0, -5.0], [1.0, 0.0, 0.0])];
    let hits = |s: &Session, op: &Value, t: &Toolpath| {
        let su = setup(s);
        let op = su.operations.iter().find(|o| Some(o.id.as_str()) == op.as_str()).unwrap();
        let tool = &s.doc.manufacture.tools[0];
        let (hits, _, unread) = super::super::manufacture_toolpath::library_fixture_hits(s, su, op, None, tool, t, &|_| true, &|| false).unwrap();
        assert!(unread.is_empty(), "{unread:?}");
        hits
    };
    let close = |t: &Toolpath| {
        t.findings.iter().find_map(|f| match &f.kind {
            FindingKind::ProbeNearFixture { fixture, gap } => Some((fixture.clone(), *gap)),
            _ => None,
        })
    };
    // The bed is at -51.7, the nut ends at -30.1 and the housing at -23.2: the tip at -28 is under the
    // housing's top and 2.1 over the nut.
    let (op, t) = made(&mut s, "surface_x", &end, Some(28.0));
    assert!(cycles(&t).len() == 1 && close(&t).is_none() && hits(&s, &op, &t).is_empty(), "{t:?}");
    // The same moves 2.5 lower are in the nut, and 70 back they are in the housing.
    let moved = |by: Point| {
        let mut t = t.clone();
        t.moves.iter_mut().for_each(|m| m.to = std::array::from_fn(|i| m.to[i] + by[i]));
        t
    };
    assert!(!hits(&s, &op, &moved([0.0, 0.0, -2.5])).is_empty(), "the nut");
    assert!(!hits(&s, &op, &moved([0.0, -70.0, 0.0])).is_empty(), "the housing");
    // Simulate and Post say the same.
    assert_eq!(said(&s, &op, &t), 0);
    assert!(said(&s, &op, &moved([0.0, 0.0, -2.5])) > 0 && said(&s, &op, &moved([0.0, -70.0, 0.0])) > 0);
    // Typed .8 over the nut is a plain note by its name, .4 over it is red; into it, it isn't made.
    let (_, t) = made(&mut s, "surface_x", &end, Some(29.3));
    let noted = |k: &FindingKind| matches!(k, FindingKind::Note { text, lengths } if text.contains("above Nut") && (lengths[0] - 0.8).abs() < NEAR);
    assert!(close(&t).is_none() && t.findings.iter().any(|f| noted(&f.kind)), "{t:?}");
    let (op, t) = made(&mut s, "surface_x", &end, Some(29.7));
    let (name, gap) = close(&t).unwrap_or_else(|| panic!("{t:?}"));
    assert!(name == "Nut" && (gap - 0.4).abs() < NEAR && cycles(&t).len() == 1 && hits(&s, &op, &t).is_empty(), "{name} {gap}");
    let (_, t) = made(&mut s, "surface_x", &end, Some(31.0));
    assert!(cycles(&t).is_empty() && faults(&t).iter().any(|k| matches!(k, FindingKind::ProbeCycleLeftOut { .. })), "{t:?}");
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
        // What the form's Typed box starts at: the blank's top is at 0.
        assert!((crate::cmd::manufacture_toolpath::shown_toolpaths(&s)[0].probe_depth.unwrap() + tip.unwrap()).abs() < NEAR);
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

/// The check goes down every side a cycle measures, not only where it starts: the same cycles over
/// jaws that came up since they were made are met, each kind of them (Verify Vera, 2026-12-26).
#[test]
fn a_jaw_under_any_side_a_probe_goes_down_is_met() {
    use solidcraft_doc::manufacture::model::{ProbeAxis, ProbeCycle, ProbeUpdate};
    let dir = folder();
    let mut s = job(blank(), Some(on_parallels()), dir.path());
    let sides = [ZeroPick::Stock { geometry: face("-y") }, ZeroPick::Stock { geometry: face("+y") }];
    let (on_stock, made) = made(&mut s, "web_y", &sides, None);
    let jaw = clicked(&s, ProbeOn::Fixture, [30.0, 25.0, -20.0], [0.0, -1.0, 0.0]);
    let (on_jaw, _) = self::made(&mut s, "surface_y", &[jaw], None);
    let hits = |s: &Session, op: &Value, t: &Toolpath| {
        let (su, tool) = (setup(s), &s.doc.manufacture.tools[0]);
        let op = su.operations.iter().find(|o| Some(o.id.as_str()) == op.as_str()).unwrap();
        super::super::manufacture_toolpath::library_fixture_hits(s, su, op, None, tool, t, &|_| true, &|| false).unwrap().0
    };
    assert!(cycles(&made).len() == 1 && hits(&s, &on_stock, &made).is_empty(), "{made:?}");
    // The jaws' tops are at z -15 and they hold the blank at y 0 and y 50.
    let axis = ProbeAxis::Y;
    let at = |z: f64| {
        [
            ("web", 5.0, ProbeCycle::Web { axis, width: 50.0, z }),
            ("boss", 5.0, ProbeCycle::Boss { diameter: 50.0, z }),
            ("pocket", z, ProbeCycle::Pocket { axis, width: 50.0 }),
            ("bore", z, ProbeCycle::Bore { diameter: 50.0 }),
        ]
    };
    let path = |start: f64, cycle: ProbeCycle| {
        let probe = MoveKind::Probe { cycle, overtravel: 2.0, clearance: 3.0, stylus_radius: 3.0, update: ProbeUpdate::WorkOffset };
        let go = |kind: MoveKind, z: f64| Move { kind, to: [30.0, 25.0, z], feed: 1000.0, ..made.moves[0].clone() };
        let moves = vec![go(MoveKind::Rapid, 20.0), go(MoveKind::ProbeMove, start), go(probe, start), go(MoveKind::ProbeMove, 20.0)];
        Toolpath { moves, ..made.clone() }
    };
    for (kind, start, cycle) in at(-14.0) {
        let found = hits(&s, &on_stock, &path(start, cycle));
        assert!(found.is_empty(), "{kind}: {found:?}");
    }
    for (kind, start, cycle) in at(-20.0) {
        let found = hits(&s, &on_stock, &path(start, cycle.clone()));
        assert!(!found.is_empty() && found.iter().all(|h| h.move_index == 2), "{kind}: {found:?}");
        // One that measures the jaws runs into them on purpose, but never comes down on one.
        let found = hits(&s, &on_jaw, &path(start, cycle));
        assert_eq!(found.is_empty(), matches!(kind, "pocket" | "bore"), "{kind}: {found:?}");
    }
    // The vise put on lower parallels after the web was made: its jaws stand where it goes down.
    let config = &mut Arc::make_mut(&mut s.doc_mut().manufacture).setups[0].workholding[0].config;
    config.parallels.as_mut().unwrap().height = 5.0;
    assert!(!hits(&s, &on_stock, &made).is_empty());
}

/// How many of `op`'s toolpath `t`'s moves Simulate and Post say hit a fixture.
fn said(s: &Session, op: &Value, t: &Toolpath) -> usize {
    let toolpaths = [(op.as_str().unwrap().to_string(), Arc::new(t.clone()))];
    let (hits, unchecked) = super::super::manufacture_output::issues_with(s, setup(s), &toolpaths);
    assert!(unchecked.is_empty() && hits.iter().all(|h| h.kind == "fixture" && h.message.contains("the probe's ")), "{hits:?} {unchecked:?}");
    hits.iter().map(|h| h.move_index).collect::<std::collections::BTreeSet<_>>().len()
}

/// A vise whose file is gone since the probing was made is said for it as for a cut, never read as
/// clear.
#[test]
fn a_probing_beside_a_vise_that_cannot_be_read_any_more_is_not_clear() {
    let dir = folder();
    let mut s = job(blank(), Some(on_parallels()), dir.path());
    let sides = [ZeroPick::Stock { geometry: face("-x") }, ZeroPick::Stock { geometry: face("+x") }];
    let (op, t) = made(&mut s, "web_x", &sides, None);
    assert_eq!((cycles(&t).len(), said(&s, &op, &t)), (1, 0));
    s.cam_fixture_folder = Some(dir.path().join("gone").to_string_lossy().into_owned());
    let toolpaths = [(op.as_str().unwrap().to_string(), Arc::new(t))];
    let (hits, unchecked) = super::super::manufacture_output::issues_with(&s, setup(&s), &toolpaths);
    assert!(hits.is_empty(), "{hits:?}");
    assert!(unchecked.iter().any(|w| w.contains("could not be read, so nothing checks against it")), "{unchecked:?}");
}

fn block(s: &mut Session, name: &str, [length, width, height]: Point, corner: Point) {
    run(s, "solid.box", json!({"length": length, "width": width, "height": height, "corner": corner, "operation": "new_body", "body_name": name}));
}

/// The same for a fixture drawn in the design: a clamp put in where a side is measured, after the
/// probing was made, is met by the ball on its way down and said (Verify Vera, 2026-12-26).
#[test]
fn a_clamp_of_the_design_moved_in_under_a_probed_side_is_said() {
    // A clamp on the +Y side, its top at `top`, over where the ball comes down at Y 53 to 61.
    let met = |top: f64| {
        let dir = folder();
        let mut s = job(blank(), None, dir.path());
        let sides = [ZeroPick::Stock { geometry: face("-y") }, ZeroPick::Stock { geometry: face("+y") }];
        let (op, t) = made(&mut s, "web_y", &sides, None);
        assert!(cycles(&t).len() == 1, "{t:?}");
        block(&mut s, "Clamp", [20.0; 3], [20.0, 52.0, top - 20.0]);
        Arc::make_mut(&mut s.doc_mut().manufacture).setups[0].fixture_bodies = vec!["Clamp".into()];
        said(&s, &op, &t)
    };
    // The tip goes 7 down.
    assert_eq!((met(-9.0), met(-3.0)), (0, 1));
}

/// A clamp of the design that is itself measured: the ball's touch on it is no hit, another one
/// beside it is; and moving or resizing it puts the toolpath out of date. Hidden, it still stands
/// there.
#[test]
fn a_measured_clamp_is_no_hit_and_a_changed_one_makes_the_toolpath_again() {
    use super::super::manufacture_toolpath::tests::out_of_date;
    let dir = folder();
    let mut s = job(blank(), None, dir.path());
    block(&mut s, "Clamp", [20.0, 20.0, 18.0], [20.0, 80.0, -20.0]);
    Arc::make_mut(&mut s.doc_mut().manufacture).setups[0].fixture_bodies = vec!["Clamp".into()];
    let side = clicked(&s, ProbeOn::Fixture, [200.0, 90.0, -8.0], [-1.0, 0.0, 0.0]);
    let (op, t) = made(&mut s, "surface_x", &[side], None);
    assert!(cycles(&t).len() == 1, "{t:?}");
    assert_eq!(said(&s, &op, &t), 0);

    let again = |s: &mut Session, id: &str, change: Value| {
        run(s, "cam.operation.generate", json!({"operation": op}));
        assert!(out_of_date(s).is_empty());
        run(s, id, change);
        !out_of_date(s).is_empty()
    };
    assert!(!again(&mut s, "browser.visibility", json!({"items": ["Clamp"], "visible": false})));
    assert_eq!(said(&s, &op, &t), 0);
    assert!(again(&mut s, "solid.move", json!({"bodies": ["Clamp"], "translate": [0, 0, -1]})));
    let corner = json!({"length": 5, "width": 5, "height": 5, "corner": [20, 80, -8], "operation": "cut", "targets": ["Clamp"]});
    assert!(again(&mut s, "solid.box", corner));
    block(&mut s, "Stop", [15.0, 20.0, 17.0], [43.0, 80.0, -20.0]);
    Arc::make_mut(&mut s.doc_mut().manufacture).setups[0].fixture_bodies.push("Stop".into());
    assert!(said(&s, &op, &t) > 0 && !out_of_date(&s).is_empty());
}

#[test]
#[ignore = "timing, prints only"]
fn timing_of_a_probing_checked_against_three_vises() {
    use super::super::manufacture_fixture_solids::tests::write_vise_less;
    use solidcraft_doc::manufacture::model::Frame;
    let dir = folder();
    let mut s = job(blank(), Some(on_parallels()), dir.path());
    // Pockets in the backs of the jaws: about 1,000 faces a vise.
    let pockets: Vec<(&str, [i32; 3], [i32; 3])> = [("Fixed", -20), ("Moving", 67)]
        .iter()
        .flat_map(|&(jaw, y)| (0..100).map(move |k| (jaw, [-58 + 5 * (k % 23), y, 52 + 7 * (k / 23)], [3, 3, 4])))
        .collect();
    let hash = write_vise_less(dir.path(), &pockets);
    let su = &mut Arc::make_mut(&mut s.doc_mut().manufacture).setups[0];
    su.workholding[0].def = vise(&hash);
    for (id, x) in [("left", -300.0), ("right", 300.0)] {
        let mut more = su.workholding[0].clone();
        more.id = id.into();
        more.at = Some(Frame { origin: [x, 0.0, -80.0], ..Frame::IDENTITY });
        su.workholding.push(more);
    }
    let sides = [ZeroPick::Stock { geometry: face("-x") }, ZeroPick::Stock { geometry: face("+x") }];
    for run_in_all in [false, true] {
        let su = &mut Arc::make_mut(&mut s.doc_mut().manufacture).setups[0];
        for (k, v) in su.workholding.iter_mut().enumerate() {
            v.offset = Some(solidcraft_doc::manufacture::model::WorkOffset::Standard { number: 54 + k as u8 });
        }
        let others = ["left", "right"].map(|id| solidcraft_doc::manufacture::model::RunOn { use_id: id.into(), offset_place: None });
        su.run_on = others.into_iter().filter(|_| run_in_all).collect();
        println!("run in {} of the three vises", su.runs().len());
        for read in ["the vises read", "the vises known"] {
            let began = std::time::Instant::now();
            let (op, t) = made(&mut s, "web_x", &sides, None);
            println!("made, {read}: {:.2} s, {} cycles", began.elapsed().as_secs_f64(), cycles(&t).len());
            let began = std::time::Instant::now();
            let hits = said(&s, &op, &t);
            println!("checked: {:.2} s, {hits} hits", began.elapsed().as_secs_f64());
        }
    }
}

/// A jaw face picked before its jaw was turned end for end is at the back now: the probing is made
/// there and says so; the face that holds the stock now is not said (Verify Vera, 2026-12-24).
#[test]
fn a_probing_on_the_back_of_a_reversed_jaw_says_so() {
    let dir = folder();
    let s = job(blank(), Some(on_parallels()), dir.path());
    let inside = |s: &Session| clicked(s, ProbeOn::Fixture, [30.0, 25.0, -20.0], [0.0, -1.0, 0.0]);
    let was = inside(&s);
    let turn = |body: &str, y: f64| Some(JawTurn { bodies: vec![body.into()], about: [0.0, y, 0.0], back: 0.0, rise: 0.0, outside: None });
    let turns = vec![JawsTurned { set: None, fixed: turn("Fixed", -10.0), moving: turn("Moving", 60.0) }];
    for (fixed, back) in [(true, true), (false, false)] {
        let config = FixtureConfig { reversed: Some(ReversedJaws { fixed, moving: true, turns: turns.clone() }), ..on_parallels() };
        let mut s = job(blank(), Some(config), dir.path());
        let says = |t: &Toolpath| t.findings.iter().any(|f| matches!(&f.kind, FindingKind::ProbeTurnedJaw { jaw } if jaw.ends_with("Fixed")));
        let t = probed(&mut s, "surface_y", std::slice::from_ref(&was));
        assert_eq!(says(&t), back, "{t:?}");
        let y = if back { -28.08 } else { 8.08 };
        assert!(cycles(&t).iter().all(|m| (m.to[1] - y).abs() < NEAR), "{t:?}");
        let now = inside(&s);
        assert_eq!(now != was, back);
        let t = probed(&mut s, "surface_y", &[now]);
        assert!(!says(&t), "{t:?}");
    }
}

#[test]
fn a_body_as_the_stock_is_measured_on_its_own_faces() {
    let dir = folder();
    let mut s = job(blank(), None, dir.path());
    run(&mut s, "solid.box", json!({"length": 60, "width": 50, "height": 30, "corner": [0, 0, -30], "operation": "new_body", "body_name": "Blank"}));
    Arc::make_mut(&mut s.doc_mut().manufacture).setups[0].stock = Stock::Body { body: "Blank".into(), also: vec![], tenon: None };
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
    let standing = Standing::new(&st, su, &Bar::of(&s.doc.manufacture, su), Some(dir.path()), None, &|| false);
    let said = standing.keep_clear_of(&solids, &mut around, &|_, _| ObstacleKind::Fixture, Stop::NEVER).unwrap();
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
    let short = |k: &&FindingKind| matches!(k, FindingKind::ProbeCycleLeftOut { why: solidcraft_doc::manufacture::model::ProbeLeftOut::WallTooShort, .. });
    assert!(t.moves.is_empty() && faults(&t).iter().any(short), "{t:?}");
    assert!(!faults(&t).iter().any(|k| matches!(k, FindingKind::FixtureUnchecked { .. })), "{t:?}");
    // What is kept of the vise is a box for each body, for its height; with a cycle, its slices.
    let st = s.world_state().unwrap();
    let su = setup(&s);
    let solids = fixture_solids(su, Some(dir.path()), None, &|| false).unwrap();
    let standing = Standing::new(&st, su, &Bar::of(&s.doc.manufacture, su), Some(dir.path()), None, &|| false);
    let frame = Frame::of_wcs(&su.wcs).unwrap();
    let read = |idle: bool| {
        let mut around = Around { frame: &frame, reach: None, floor: f64::NEG_INFINITY, idle, stop: None, obstacles: Vec::new() };
        let said = standing.keep_clear_of(&solids, &mut around, &|_, _| ObstacleKind::Fixture, Stop::NEVER).unwrap();
        assert!(said.is_empty(), "{said:?}");
        around.obstacles
    };
    let (boxes, slices) = (read(true), read(false));
    assert_eq!(boxes.len(), solids.solids.len());
    let top = |o: &[Obstacle]| o.iter().map(|o| o.top).fold(f64::NEG_INFINITY, f64::max);
    // The kernel's box is a hair (2e-5) over the body.
    assert!((0.0..1e-3).contains(&(top(&boxes) - top(&slices))), "{} {}", top(&boxes), top(&slices));
}

/// Bill on a Preview, 2026-12-25: 186 s for a web across a whole stock that was no box, in a vise.
/// Nothing said where the probe goes, so the vise was sliced everywhere, from its foot up.
#[test]
fn a_whole_stock_that_is_a_body_reads_the_vise_only_where_the_probe_goes() {
    let vise_read = |body: bool| {
        let dir = folder();
        let mut s = job(blank(), Some(on_parallels()), dir.path());
        if body {
            run(&mut s, "solid.box", json!({"length": 60, "width": 50, "height": 30, "corner": [0, 0, -30], "operation": "new_body", "body_name": "Bar"}));
            Arc::make_mut(&mut s.doc_mut().manufacture).setups[0].stock = Stock::Body { body: "Bar".into(), also: Vec::new(), tenon: None };
        }
        let st = s.world_state().unwrap();
        let (su, tool) = (setup(&s), &s.doc.manufacture.tools[0]);
        let web = json!({"probe": "web_y", "target": [], "from_stock": true});
        let web: Probe = serde_json::from_value(web).unwrap();
        let (frame, mut g) = (Frame::of_wcs(&su.wcs).unwrap(), Geometry::default());
        read(&s, &st, su, (0, None), &frame, &web, tool, &mut g, &mut Vec::new(), Stop::NEVER).unwrap();
        g.obstacles.iter().filter(|o| o.kind == ObstacleKind::Fixture).map(|o| (o.name.clone(), o.bottom, o.top)).collect::<Vec<_>>()
    };
    let as_a_box = vise_read(false);
    assert!(!as_a_box.is_empty());
    assert_eq!(vise_read(true), as_a_box);
}

#[test]
fn a_probe_lifted_over_a_jaw_still_sees_the_step_beside_it() {
    // A web across a blank 60 x 50, its tip 7 under the top. The jaw on the -Y side is at -6.5
    // where the ball passes, so the tip is lifted to -5.5. Its back stands to -2, over where the
    // tip was going and beside the ball, whose far side comes down at Y -11.08.
    let web = |step: f64| {
        let dir = folder();
        let mut s = job(blank(), None, dir.path());
        run(&mut s, "solid.box", json!({"length": 80, "width": 40, "height": 20, "corner": [-10, -41, -26.5], "operation": "new", "body_name": "Jaw"}));
        run(&mut s, "solid.box", json!({"length": 80, "width": 41.0 + step, "height": 10, "corner": [-10, -41, -12], "operation": "join", "targets": ["Jaw"]}));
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
    second.stock = Stock::FromSetup { setup: setup(&s).id.clone(), cuts: vec![], tenon: None };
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
fn a_soft_jaw_cut_to_the_part_is_kept_clear_of_as_cut_and_cannot_be_picked() {
    let dir = folder();
    let soft = FixtureConfig { grip: Some(10.0), cut: Some(JawCut { into: 5.0, clearance: 0.0, to: None }), ..plain() };
    let mut s = job(blank(), Some(soft), dir.path());
    // A part as wide as the stock, so 5 mm of it is in each jaw.
    run(&mut s, "solid.box", json!({"length": 60, "width": 50, "height": 30, "corner": [0, 0, -30], "operation": "new_body", "body_name": "Wide"}));
    Arc::make_mut(&mut s.doc_mut().manufacture).setups[0].part_bodies = vec!["Wide".into()];
    let st = s.world_state().unwrap();
    let volume = |solids: &FixtureSolids, body: &str| {
        let jaw = solids.solids.iter().find(|x| x.body == body).unwrap_or_else(|| panic!("{:?}", solids.unchecked));
        jaw.solid.volume_at(0.0).unwrap()
    };
    let blanks = fixture_solids(setup(&s), Some(dir.path()), None, &|| false).unwrap();
    let standing = Standing::new(&st, setup(&s), &Bar::of(&s.doc.manufacture, setup(&s)), Some(dir.path()), None, &|| false);
    let cut = standing.fixtures.as_ref().unwrap();
    for jaw in ["Fixed", "Moving"] {
        // 60 long, 5 into the jaw, 10 deep.
        assert!((volume(&blanks, jaw) - volume(cut, jaw) - 3000.0).abs() < 1e-3, "{jaw}");
        let pick = ZeroPick::Fixture { fixture: "vise".into(), body: jaw.into(), geometry: face("+z") };
        let why = standing.find(&pick).err().unwrap();
        assert!(why.contains("soft jaw cut to the part"), "{why}");
    }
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

/// The plate (60 x 40 x 20) cut out all round in a bar 2 mm bigger that hangs `under` below it, and
/// turned over: its second setup has the bar's bottom up, at z 0, and what the first one left as
/// its stock. Returns the session, the first setup's contour and the second setup.
fn flipped(under: f64) -> (Session, String, String) {
    use crate::cmd::manufacture_toolpath::tests::{add_op, front_bottom_edge, passes, plate, probe_tool};
    let (mut s, first) = plate();
    let bar = json!({"kind": "box", "min": [-2, -2, -under], "max": [62, 42, 21]});
    run(&mut s, "cam.setup.update", json!({"setup": first, "stock": bar}));
    let front = front_bottom_edge(&s);
    let contour = json!({"kind": "three_axis", "strategy": "contour2d", "edges": [front], "passes": passes(21.0, 0.0), "side": "outside"});
    let contour = add_op(&mut s, &first, contour);
    run(&mut s, "cam.tools.add", json!({"tools": [probe_tool("P")]}));
    let wcs = json!({"origin": [0.0, 0.0, -under], "x_axis": [1.0, 0.0, 0.0], "z_axis": [0.0, 0.0, -1.0]});
    let second = json!({"op_number": 20, "part_bodies": ["Part"], "wcs": wcs, "stock": {"kind": "from_setup", "setup": first}});
    let second = run(&mut s, "cam.setup.create", second)["setup"].as_str().unwrap().to_string();
    (s, contour, second)
}

fn probe_in(s: &mut Session, setup: &str, probe: &str, more: Value) -> (String, Toolpath) {
    let mut kind = json!({"kind": "three_axis", "strategy": "probe", "probe": probe, "target": []});
    for (k, x) in more.as_object().unwrap() {
        kind[k.as_str()] = x.clone();
    }
    let op = json!({"setup": setup, "tool": "P", "kind": kind, "spindle_rpm": 0.0, "cutting_feed": 1016.0, "plunge_feed": 1016.0, "coolant": "off"});
    let op = run(s, "cam.operation.create", op)["operation"].as_str().unwrap().to_string();
    let t = toolpath_of(s, &op);
    (op, t)
}

fn toolpath_of(s: &mut Session, op: &str) -> Toolpath {
    run(s, "cam.operation.generate", json!({"operation": op}));
    serde_json::from_value(run(s, "cam.toolpath", json!({"operation": op}))["toolpath"].clone()).unwrap()
}

/// The flat faces of the part that look each way of `out`, as an operation's `target` has them.
fn part_faces(s: &Session, out: &[Point]) -> Vec<String> {
    let st = s.world_state().unwrap();
    let b = st.body("Part").unwrap();
    let names = face_names(b);
    let looks = |f: usize, way: Point| matches!(solidcraft_kernel::face_surface(&b.body, f), Some(FaceSurface::Plane { normal, .. }) if near(p(normal.vec()), way));
    out.iter().map(|way| format!("Part::{}", names[(0..names.len()).find(|f| looks(*f, *way)).unwrap()])).collect()
}

fn second_of(s: &Session, id: &str) -> Setup {
    s.doc.manufacture.setup(id).unwrap().clone()
}

/// George on a real part, 2026-12-24: after the flip, Measure on Stock said the stock from an
/// earlier setup has no exact faces to probe. The bar's own sides are clicked, in the flipped
/// setup's axes, and touched only on what the first side left of them.
#[test]
fn a_side_of_the_bar_is_probed_after_the_flip_where_the_first_setup_left_it() {
    // 10 of the bar under the part, now on top: its sides stand from z 0 down to -10.
    let (mut s, contour, second) = flipped(10.0);
    let su = second_of(&s, &second);
    let click = |from: Point, along: Point| probe_pick(&s, &su, ProbeOn::Stock, from, along).unwrap().unwrap();
    // The bar's back, design y 42, is the flipped setup's Y minus side.
    let picks = [click([30.0, 200.0, -5.0], [0.0, -1.0, 0.0]), click([30.0, -200.0, -5.0], [0.0, 1.0, 0.0])];
    let named = |name: &str| ZeroPick::Stock { geometry: face(name) };
    assert_eq!(picks, [named("-y"), named("+y")]);
    assert_eq!(click([30.0, 20.0, -200.0], [0.0, 0.0, 1.0]), named("+z"));
    assert!(!stock_edges(&s, &su).is_empty());
    let (web, t) = probe_in(&mut s, &second, "web_y", json!({"picks": picks}));
    let cycle = |t: &Toolpath| match cycles(t)[..] {
        [Move { kind: MoveKind::Probe { cycle, .. }, .. }] => cycle.clone(),
        _ => panic!("{t:?}"),
    };
    // Its own 44 mm, the ball 1 below its radius under the top.
    let web_at = |t: &Toolpath| match cycle(t) {
        solidcraft_doc::manufacture::model::ProbeCycle::Web { width, z, .. } => (width, z),
        other => panic!("{other:?}"),
    };
    assert!((web_at(&t).0 - 44.0).abs() < NEAR && (web_at(&t).1 + 7.0).abs() < NEAR, "{t:?}");
    // The whole stock, not clicked: the same.
    let (_, whole) = probe_in(&mut s, &second, "web_y", json!({"from_stock": true}));
    assert_eq!(web_at(&whole), web_at(&t));
    // The part's walls picked and then measured on the stock: still only the stock's.
    let walls = part_faces(&s, &[[0.0, 1.0, 0.0], [0.0, -1.0, 0.0]]);
    let (_, on_part) = probe_in(&mut s, &second, "web_y", json!({"from_stock": true, "target": walls}));
    assert_eq!(on_part.moves, whole.moves);
    // Typed past what is left (the ball's middle at -10, on the part's height): not made.
    let (_, deep) = probe_in(&mut s, &second, "web_y", json!({"picks": picks, "depth": 13.0}));
    assert!(cycles(&deep).is_empty(), "{deep:?}");
    // The first setup cuts 9.6 lower: too little of the side is left, and the probing is made again.
    let mut lower =
        serde_json::to_value(s.doc.manufacture.find_operation(&contour).map(|(i, j)| s.doc.manufacture.setups[i].operations[j].kind.clone()))
            .unwrap();
    lower["passes"]["bottom"] = json!(-9.6);
    run(&mut s, "cam.operation.update", json!({"operation": contour, "kind": lower}));
    let t = toolpath_of(&mut s, &web);
    assert!(cycles(&t).is_empty() && faults(&t).iter().any(|k| matches!(k, FindingKind::ProbeCycleLeftOut { .. })), "{t:?}");
}

#[test]
fn a_thin_slab_left_after_the_flip_is_probed_halfway_down_it() {
    // 4 of the bar left on top: with a 6 mm ball the depth worked out from the whole bar put its
    // middle at -4, on the slab's edge.
    let (mut s, _, second) = flipped(4.0);
    let side = json!([{"on": "stock", "geometry": {"kind": "face", "name": "-y"}}]);
    let (_, t) = probe_in(&mut s, &second, "surface_y", json!({"picks": side}));
    let at = cycles(&t)[0].to[2] + 3.0;
    assert!((-2.0..-1.2).contains(&at) && faults(&t).is_empty(), "{at}: {t:?}");
    let (_, t) = probe_in(&mut s, &second, "surface_y", json!({"picks": side, "depth": 4.5}));
    assert!(cycles(&t).len() == 1 && (cycles(&t)[0].to[2] + 4.5).abs() < NEAR, "{t:?}");
}

#[test]
fn the_top_after_the_flip_is_touched_off_its_holes_and_not_at_all_once_it_is_cut() {
    let (mut s, _, second) = flipped(10.0);
    let top = json!({"picks": [{"on": "stock", "geometry": {"kind": "face", "name": "+z"}}]});
    let (op, t) = probe_in(&mut s, &second, "surface_z", top.clone());
    let at = cycles(&t)[0].to;
    assert!((at[0] - 30.0).abs() < 1.0 && (at[1] + 20.0).abs() < 1.0, "its middle: {t:?}");
    // Its pocket cut right down through the bar from the first side: beside the hole.
    let first = s.doc.manufacture.setups[0].id.clone();
    let edges = run(&mut s, "model.edges", json!({"body": "Part"}))["edges"].clone();
    // The pocket floor's four; the drilled hole's seam has its middle at that height too.
    let on_floor = |e: &&Value| (e["mid"][2].as_f64().unwrap() - 15.0).abs() < 1e-9 && e["mid"][0].as_f64().unwrap() < 31.0;
    let floor: Vec<Value> = edges.as_array().unwrap().iter().filter(on_floor).map(|e| e["name"].clone()).collect();
    assert_eq!(floor.len(), 4, "{edges}");
    let hole = json!({"kind": "three_axis", "strategy": "contour2d", "edges": floor, "side": "inside",
                      "passes": super::super::manufacture_toolpath::tests::passes(21.0, -10.0)});
    let _ = super::super::manufacture_toolpath::tests::add_op(&mut s, &first, hole);
    let at = cycles(&toolpath_of(&mut s, &op))[0].to;
    assert!(!((7.0..33.0).contains(&at[0]) && (-33.0..-7.0).contains(&at[1])), "in the hole: {at:?}");
    // Faced off by the operation before it: nothing of it is left.
    let mut faced = super::super::manufacture_toolpath::tests::passes(0.0, -1.0);
    faced["stepover"] = json!(5.0);
    let face_off = json!({"kind": "three_axis", "strategy": "face", "passes": faced});
    let _ = super::super::manufacture_toolpath::tests::add_op(&mut s, &second, face_off);
    let (_, t) = probe_in(&mut s, &second, "surface_z", top);
    assert!(cycles(&t).is_empty() && format!("{:?}", t.findings).contains("left nothing of the stock +Z"), "{t:?}");
}

/// Verify Vera, 2026-12-25: a side squared by less than the simulated stock's skin still stands in
/// it at its full height, so it was taken for the bar's own side and nothing was said.
#[test]
fn a_side_of_the_bar_the_first_setup_skimmed_is_said_with_how_much() {
    use crate::cmd::manufacture_toolpath::tests::passes;
    let (mut s, contour, second) = flipped(10.0);
    let first = s.doc.manufacture.setups[0].id.clone();
    // Round the part 1.9 off it, down through the whole bar: .1 comes off only a side 2 off it.
    let mut heights = passes(21.0, -10.0);
    heights["radial_stock_to_leave"] = json!(1.9);
    let mut kind = serde_json::to_value(&s.doc.manufacture.setups[0].operations[0].kind).unwrap();
    kind["passes"] = heights;
    run(&mut s, "cam.operation.update", json!({"operation": contour, "kind": kind.clone()}));
    let bar = |s: &mut Session, low: f64, high: f64| {
        let stock = json!({"kind": "box", "min": [low, -1.9, -10.0], "max": [high, 41.9, 21]});
        run(s, "cam.setup.update", json!({"setup": first, "stock": stock}));
    };
    let said = |s: &mut Session, probe: &str, sides: &[&str]| -> Vec<f64> {
        let picks: Vec<Value> = sides.iter().map(|n| json!({"on": "stock", "geometry": {"kind": "face", "name": n}})).collect();
        let (_, t) = probe_in(s, &second, probe, json!({"picks": picks}));
        assert_eq!(cycles(&t).len(), 1, "{t:?}");
        let off = t.findings.iter().filter_map(|f| match &f.kind {
            FindingKind::ProbeWarning { why, lengths } if why.contains("cut about {} off the stock") => lengths.first().copied(),
            _ => None,
        });
        off.collect()
    };
    let about = |x: &[f64]| {
        println!("said {x:?}");
        x.len() == 1 && (x[0] - 0.1).abs() < 0.03
    };
    bar(&mut s, -1.9, 62.0);
    assert!(about(&said(&mut s, "surface_x", &["+x"])));
    assert!(said(&mut s, "surface_x", &["-x"]).is_empty(), "only rubbed");
    assert!(about(&said(&mut s, "web_x", &["-x", "+x"])));
    // Both sides lost the same: the web's middle is where it was, a side alone is not.
    bar(&mut s, -2.0, 62.0);
    assert!(said(&mut s, "web_x", &["-x", "+x"]).is_empty());
    assert!(about(&said(&mut s, "surface_x", &["-x"])));
    // Skimmed for only some of its height: touched where it was not, and nothing to say.
    kind["passes"]["bottom"] = json!(0.0);
    run(&mut s, "cam.operation.update", json!({"operation": contour, "kind": kind}));
    assert!(said(&mut s, "surface_x", &["+x"]).is_empty());
}

/// Bill on small-46, 2026-12-25: .010 in off a side was said in X, and the same cut in Y left
/// nothing to probe, by where the grid's rows fell.
#[test]
fn the_same_cut_off_any_side_says_the_same() {
    use crate::cmd::manufacture_toolpath::tests::passes;
    let (mut s, contour, second) = flipped(10.0);
    let first = s.doc.manufacture.setups[0].id.clone();
    let mut kind = serde_json::to_value(&s.doc.manufacture.setups[0].operations[0].kind).unwrap();
    kind["passes"] = passes(21.0, -10.0);
    kind["passes"]["radial_stock_to_leave"] = json!(1.5);
    run(&mut s, "cam.operation.update", json!({"operation": contour, "kind": kind}));
    let bar = |s: &mut Session, off: f64| {
        let out = 1.5 + off;
        let stock = json!({"kind": "box", "min": [-out, -out, -10.0], "max": [60.0 + out, 40.0 + out, 21]});
        run(s, "cam.setup.update", json!({"setup": first, "stock": stock}));
    };
    let probed = |s: &mut Session, name: &str| {
        let probe = if name.ends_with('x') { "surface_x" } else { "surface_y" };
        let picks = json!([{"on": "stock", "geometry": {"kind": "face", "name": name}}]);
        probe_in(s, &second, probe, json!({"picks": picks})).1
    };
    // Only met: nothing came off, whichever side it is.
    bar(&mut s, 0.0);
    for name in ["+x", "-x", "+y", "-y"] {
        let t = probed(&mut s, name);
        assert!(cycles(&t).len() == 1 && !format!("{:?}", t.findings).contains("cut about"), "{name}: {t:?}");
    }
    for off in [0.127, 0.254, 0.381, 0.508, 0.762] {
        bar(&mut s, off);
        for name in ["+x", "-x", "+y", "-y"] {
            let t = probed(&mut s, name);
            let said = t.findings.iter().find_map(|f| match &f.kind {
                FindingKind::ProbeWarning { why, lengths } if why.contains("cut about {} off the stock") => lengths.first().copied(),
                _ => None,
            });
            println!("{off} off {name}: {said:?}");
            assert!(cycles(&t).len() == 1 && said.is_some_and(|x| (x - off).abs() < 0.06), "{off} off {name}: {t:?}");
        }
    }
    // A sixteenth off: that side of the bar is gone, whichever it is.
    bar(&mut s, 1.5875);
    for name in ["+x", "-x", "+y", "-y"] {
        let t = probed(&mut s, name);
        assert!(cycles(&t).is_empty() && format!("{:?}", t.findings).contains("left nothing of the stock"), "{name}: {t:?}");
    }
}

/// A round bar touched four times round: .010 off one side alone moves its middle, whether its top
/// was faced with a face mill first or not.
#[test]
fn a_round_bar_skimmed_on_one_side_is_said_with_how_much() {
    use crate::cmd::manufacture_toolpath::tests::{add_op_with, end_mill, passes};
    let (mut s, contour, second) = flipped(10.0);
    let first = s.doc.manufacture.setups[0].id.clone();
    // Round the plate far out, its middle at (30, 20): straight along Y 40 + leave, over the bar.
    let leave = 18.0;
    let mut kind = serde_json::to_value(&s.doc.manufacture.setups[0].operations[0].kind).unwrap();
    kind["passes"] = passes(21.0, -10.0);
    kind["passes"]["radial_stock_to_leave"] = json!(leave);
    run(&mut s, "cam.operation.update", json!({"operation": contour, "kind": kind}));
    // `off` comes off its back (Y plus) and the front is only met.
    let bar = |s: &mut Session, off: f64| {
        let stock =
            json!({"kind": "cylinder", "center": [30.0, 20.0 + off / 2.0, 0.0], "radius": 20.0 + leave + off / 2.0, "z_min": -10.0, "z_max": 21.0});
        run(s, "cam.setup.update", json!({"setup": first, "stock": stock}));
    };
    let said = |s: &mut Session| {
        let picks = json!([{"on": "stock", "geometry": {"kind": "axis", "name": ROUND_SIDE}}]);
        let (_, t) = probe_in(s, &second, "boss", json!({"picks": picks}));
        assert_eq!(cycles(&t).len(), 1, "{t:?}");
        t.findings.iter().find_map(|f| match &f.kind {
            FindingKind::ProbeWarning { why, lengths } if why.contains("cut about {} off the stock") => lengths.first().copied(),
            _ => None,
        })
    };
    let about = |x: Option<f64>| x.is_some_and(|x| (x - 0.254).abs() < 0.06);
    bar(&mut s, 0.0);
    assert_eq!(said(&mut s), None, "met on both sides and cut on neither");
    bar(&mut s, 0.254);
    let x = said(&mut s);
    assert!(about(x), "{x:?}");
    let mut mill = end_mill("F");
    for (key, value) in [("number", json!(4)), ("kind", json!("face_mill")), ("diameter", json!(50.8)), ("corner_radius", json!(2.0))] {
        mill[key] = value;
    }
    run(&mut s, "cam.tools.add", json!({"tools": [mill]}));
    let mut faced = passes(0.0, -1.0);
    faced["stepover"] = json!(30.0);
    add_op_with(&mut s, &second, "F", json!({"kind": "three_axis", "strategy": "face", "passes": faced}));
    let x = said(&mut s);
    assert!(about(x), "faced: {x:?}");
}

/// The skim is found through a setup that cut nothing there, and a Stop is heard in the look.
#[test]
fn a_skim_from_two_setups_back_is_said_and_the_look_stops() {
    use crate::cmd::manufacture_toolpath::tests::passes;
    let (mut s, contour, second) = flipped(10.0);
    let first = s.doc.manufacture.setups[0].id.clone();
    let mut kind = serde_json::to_value(&s.doc.manufacture.setups[0].operations[0].kind).unwrap();
    kind["passes"] = passes(21.0, -10.0);
    kind["passes"]["radial_stock_to_leave"] = json!(1.9);
    run(&mut s, "cam.operation.update", json!({"operation": contour, "kind": kind}));
    let bar = json!({"kind": "box", "min": [-1.9, -1.9, -10.0], "max": [62.0, 41.9, 21]});
    run(&mut s, "cam.setup.update", json!({"setup": first, "stock": bar}));
    // The third setup stands as the first does.
    let wcs = json!({"origin": [0.0, 0.0, 21.0], "x_axis": [1.0, 0.0, 0.0], "z_axis": [0.0, 0.0, 1.0]});
    let third = json!({"op_number": 30, "part_bodies": ["Part"], "wcs": wcs, "stock": {"kind": "from_setup", "setup": second}});
    let third = run(&mut s, "cam.setup.create", third)["setup"].as_str().unwrap().to_string();
    let said = |s: &mut Session, side: &str| {
        let picks = json!([{"on": "stock", "geometry": {"kind": "face", "name": side}}]);
        let (_, t) = probe_in(s, &third, "surface_x", json!({"picks": picks}));
        assert_eq!(cycles(&t).len(), 1, "{t:?}");
        t.findings.iter().any(|f| matches!(&f.kind, FindingKind::ProbeWarning { why, .. } if why.contains("cut about {} off the stock")))
    };
    assert!(said(&mut s, "+x") && !said(&mut s, "-x"));
    let (st, su) = (s.world_state().unwrap(), second_of(&s, &third));
    let frame = Frame::new(su.wcs.origin, su.wcs.x_axis, su.wcs.z_axis).unwrap();
    let flag = AtomicBool::new(false);
    let skims = Skims { s: &s, st: &st, setup: &su, oi: 0, work_plane: None, frame: &frame, stop: Stop::on(&flag) };
    let side = [Touch { spots: vec![(62.0, 17.0), (62.0, 23.0)], inward: (-1.0, 0.0) }];
    let looked = skims.close_up(&side, (-31.0, 0.0), 0.15).unwrap();
    assert!((looked[0].off((-31.0, 0.0)) - 0.1).abs() < 0.03 && looked[0].whole.is_empty(), "{:?}", looked[0].looks);
    flag.store(true, std::sync::atomic::Ordering::Relaxed);
    assert_eq!(skims.close_up(&side, (-31.0, 0.0), 0.15).err().as_deref(), Some(STOPPED));
}

#[test]
fn a_round_wall_is_off_only_when_it_lost_more_on_one_side() {
    let round = ProbeFeature::Cylinder { center: Vec2::new(0.0, 0.0), diameter: 50.0, internal: false, bottom: -10.0, top: 0.0 };
    assert_eq!(off_by(ProbeKind::Boss, &[(round.clone(), vec![0.2, 0.2, 0.2, 0.2])]), [0.0]);
    assert_eq!(off_by(ProbeKind::Boss, &[(round, vec![0.0, 0.0, 0.0, 0.3])]), [0.3]);
}

/// A casting has no "top side" to go by when the whole stock is asked for after the flip.
#[test]
fn a_whole_body_stock_after_the_flip_asks_for_a_click_on_its_face() {
    let (mut s, _, second) = flipped(10.0);
    let first = s.doc.manufacture.setups[0].id.clone();
    run(&mut s, "cam.setup.update", json!({"setup": first, "stock": {"kind": "body", "body": "Part"}}));
    let kind = json!({"kind": "three_axis", "strategy": "probe", "probe": "surface_z", "target": [], "from_stock": true});
    let op = json!({"setup": second, "tool": "P", "kind": kind, "spindle_rpm": 0.0, "cutting_feed": 1016.0, "plunge_feed": 1016.0, "coolant": "off"});
    let op = run(&mut s, "cam.operation.create", op)["operation"].clone();
    let said = run(&mut s, "cam.operation.generate", json!({"operation": op})).to_string();
    assert!(said.contains("say where to probe it: click its face") && !said.contains("pick it again"), "{said}");
}

/// A probing on what an earlier setup left waits for that setup's toolpaths in a Generate, or each
/// was made twice, once beside it and once for it.
#[test]
fn a_probing_on_the_stock_an_earlier_setup_left_waits_for_its_toolpaths() {
    let (mut s, contour, second) = flipped(10.0);
    let (web, _) = probe_in(&mut s, &second, "web_y", json!({"from_stock": true}));
    let waits = |s: &Session| crate::cmd::manufacture_generate_order::waits_for(s, &web, std::slice::from_ref(&contour));
    assert_eq!(waits(&s), Some(contour.clone()));
}

#[test]
fn a_bar_sawn_between_the_setups_is_probed_on_the_sawn_side() {
    let (s, _, second) = flipped(10.0);
    let mut su = second_of(&s, &second);
    let first = s.doc.manufacture.setups[0].id.clone();
    su.stock =
        Stock::FromSetup { setup: first, cuts: vec![SawCut { point: [55.0, 0.0, 0.0], normal: [2.0, 0.0, 0.0], note: String::new() }], tenon: None };
    let st = s.world_state().unwrap();
    let hit = bar_from_click(&st, &Bar::of(&s.doc.manufacture, &su), &su.wcs, [200.0, 20.0, -5.0], [-1.0, 0.0, 0.0]).unwrap().unwrap();
    assert!(hit.geometry == face("+x") && near(hit.at, [55.0, 20.0, -5.0]), "{hit:?}");
}

/// The bar of [`flipped`], its +X end alone skimmed by .1 down its whole height.
fn skimmed_bar() -> Session {
    let (mut s, contour, _) = flipped(10.0);
    let first = s.doc.manufacture.setups[0].id.clone();
    let mut kind = serde_json::to_value(&s.doc.manufacture.setups[0].operations[0].kind).unwrap();
    kind["passes"] = crate::cmd::manufacture_toolpath::tests::passes(21.0, -10.0);
    kind["passes"]["radial_stock_to_leave"] = json!(1.9);
    run(&mut s, "cam.operation.update", json!({"operation": contour, "kind": kind}));
    let bar = json!({"kind": "box", "min": [-1.9, -1.9, -10.0], "max": [62.0, 41.9, 21]});
    run(&mut s, "cam.setup.update", json!({"setup": first, "stock": bar}));
    s
}

/// A setup on what the first one left, stood with the bar's end at `x` up (`up` its way out).
fn stood(s: &mut Session, x: f64, up: f64) -> String {
    let first = s.doc.manufacture.setups[0].id.clone();
    let wcs = json!({"origin": [x, 0.0, 0.0], "x_axis": [0.0, 1.0, 0.0], "z_axis": [up, 0.0, 0.0]});
    let stood = json!({"op_number": 30, "part_bodies": ["Part"], "wcs": wcs, "stock": {"kind": "from_setup", "setup": first}});
    run(s, "cam.setup.create", stood)["setup"].as_str().unwrap().to_string()
}

fn on_stock(name: &str) -> Value {
    json!({"picks": [{"on": "stock", "geometry": {"kind": "face", "name": name}}]})
}

/// The lengths in the notes of `t` with `words` in them.
fn noted(t: &Toolpath, words: &str) -> Vec<f64> {
    let of = |f: &Finding| match &f.kind {
        FindingKind::Note { text: why, lengths, .. } | FindingKind::ProbeWarning { why, lengths } if why.contains(words) => lengths.first().copied(),
        _ => None,
    };
    t.findings.iter().filter_map(of).collect()
}

/// Verify Vera, 2026-12-25: a side the first setup skimmed is the top once the part stands on its
/// other side.
#[test]
fn a_skimmed_side_stood_up_as_the_top_is_said_with_how_much() {
    let mut s = skimmed_bar();
    let up = stood(&mut s, 62.0, 1.0);
    let (_, t) = probe_in(&mut s, &up, "surface_z", on_stock("+z"));
    let off = noted(&t, "cut about {} off the stock +Z");
    assert!(cycles(&t).len() == 1 && off.len() == 1 && (off[0] - 0.1).abs() < 0.03, "{t:?}");
    // The other end was only rubbed.
    let down = stood(&mut s, -1.9, -1.0);
    let (_, t) = probe_in(&mut s, &down, "surface_z", on_stock("+z"));
    assert!(cycles(&t).len() == 1 && noted(&t, "cut about").is_empty(), "{t:?}");
}

/// Stood up, a wall that was the bar's top is as wide in the grid's columns as it is tall.
#[test]
fn a_wall_too_big_for_the_fine_grid_says_what_could_not_be_seen() {
    let mut s = skimmed_bar();
    let up = stood(&mut s, 62.0, 1.0);
    let (_, t) = probe_in(&mut s, &up, "angle_x", on_stock("+y"));
    let least = noted(&t, "is too long to check for a cut of less than {}");
    assert!(least.len() == 1 && (0.051..0.15).contains(&least[0]), "{t:?}");
    // Touched in one place only, the grid need not be wider.
    let (_, t) = probe_in(&mut s, &up, "surface_y", on_stock("+y"));
    assert!(cycles(&t).len() == 1 && noted(&t, "is too long to check").is_empty(), "{t:?}");
}

#[test]
fn a_look_that_fails_is_said_and_the_side_is_probed_all_the_same() {
    let s = skimmed_bar();
    let (st, su) = (s.world_state().unwrap(), s.doc.manufacture.setups[1].clone());
    let (ends, _) = stock_before_operation(&s, &st, &su, 0, Stop::NEVER).unwrap();
    let left = StockLeft::new(ends.after_setup(&su.id).unwrap(), &su, None).unwrap();
    let frame = Frame::new(su.wcs.origin, su.wcs.x_axis, su.wcs.z_axis).unwrap();
    let mut gone = su.clone();
    gone.id = "not in the program".into();
    let skims = Skims { s: &s, st: &st, setup: &gone, oi: 0, work_plane: None, frame: &frame, stop: Stop::NEVER };
    let side = ProbeFeature::Side { axis: ProbeAxis::X, outward: 1.0, at: 62.0, along: (-41.9, 1.9), bottom: -31.0, top: 0.0 };
    let reach = Reach { probe: ProbeKind::SurfaceX, ball: 3.0, clearance: 5.0, walls: Vec::new() };
    let (feature, taken) = left_of(&left, &side, &reach, &skims).unwrap().unwrap();
    // Said with the most it can be: the stock's skin where the wall still shows, twice that where it doesn't.
    let skin = left.wall_skin();
    assert!(matches!(taken, Taken::Unread(most) if most > skin && most <= SKIMMED.max(skin) + 2.0 * skin), "{taken:?} {skin}");
    let said = skimmed(ProbeKind::SurfaceX, &[("stock +X".into(), feature, taken)]);
    assert!(
        matches!(&said[..], [FindingKind::ProbeWarning { why, lengths }] if why.starts_with("Couldn't check whether") && why.contains("up to {}") && lengths.len() == 1),
        "{said:?}"
    );
}

/// The saw cut makes a new side, 1 off the part, which the second setup then skims.
#[test]
fn a_sawn_side_skimmed_after_the_saw_is_said_with_how_much() {
    use crate::cmd::manufacture_toolpath::tests::{add_op, front_bottom_edge, passes};
    let (mut s, _, second) = flipped(10.0);
    let first = s.doc.manufacture.setups[0].id.clone();
    let cut = json!({"point": [61.0, 0.0, 0.0], "normal": [1.0, 0.0, 0.0]});
    run(&mut s, "cam.setup.update", json!({"setup": second, "stock": {"kind": "from_setup", "setup": first, "cuts": [cut]}}));
    let (_, t) = probe_in(&mut s, &second, "surface_x", on_stock("+x"));
    assert!(cycles(&t).len() == 1 && noted(&t, "cut about").is_empty(), "{t:?}");
    let mut heights = passes(0.0, -10.0);
    heights["radial_stock_to_leave"] = json!(0.9);
    let front = front_bottom_edge(&s);
    let _ = add_op(&mut s, &second, json!({"kind": "three_axis", "strategy": "contour2d", "edges": [front], "passes": heights, "side": "outside"}));
    let (_, t) = probe_in(&mut s, &second, "surface_x", on_stock("+x"));
    let off = noted(&t, "cut about {} off the stock +X");
    assert!(off.len() == 1 && (off[0] - 0.1).abs() < 0.03, "{t:?}");
}

#[test]
fn only_what_surely_stands_of_a_wall_is_counted() {
    // A cut's end is taken the skin short, the wall's own end is not.
    assert_eq!(surely(&[(-30.0, -20.0), (-10.0, 0.0)], 0.5, (-30.0, 0.0)), [(-30.0, -20.5), (-9.5, 0.0)]);
    assert_eq!(surely(&[(-10.0, -9.2)], 0.5, (-30.0, 0.0)), []);
    assert_eq!(both(&[(-30.0, -20.0), (-10.0, 0.0)], &[(-25.0, -5.0)]), [(-25.0, -20.0), (-10.0, -5.0)]);
    // The highest the ball fits, else the tallest.
    assert_eq!(tallest(&[(-30.0, -20.0), (-3.0, 0.0), (0.0, 0.2)]), Some((-3.0, 0.0)));
    assert_eq!(tallest(&[(-0.2, 0.0), (-9.0, -8.5)]), Some((-9.0, -8.5)));
    assert_eq!(tallest(&[]), None);
}

/// The stock's sides, a vise's jaw and the part's own walls say what a probing measures, in the
/// setup's axes and in a plane of its own (George, 2026-12-26).
#[test]
fn the_faces_picked_on_the_stock_a_fixture_or_the_part_say_what_is_measured() {
    use super::super::manufacture_toolpath::probe_faces;
    let dir = folder();
    let mut s = job(blank(), Some(on_parallels()), dir.path());
    let kind = |s: &Session, picks: &[ZeroPick], plane| {
        let (outlines, faces) = begin_probe_look(s, setup(s), true).unwrap().seen(picks, plane, &|| false);
        assert_eq!(outlines.len(), picks.len());
        faces.and_then(|f| f.kind())
    };
    let side = |name: &str| ZeroPick::Stock { geometry: face(name) };
    assert_eq!(kind(&s, &[side("+z")], None), Some(ProbeKind::SurfaceZ));
    assert_eq!(kind(&s, &[side("-y")], None), Some(ProbeKind::SurfaceY));
    assert_eq!(kind(&s, &[side("-x"), side("+x")], None), Some(ProbeKind::WebX));
    assert_eq!(kind(&s, &["-x", "+x", "-y", "+y"].map(side), None), Some(ProbeKind::RectBoss));
    assert_eq!(kind(&s, &[side("+y"), side("-x")], None), Some(ProbeKind::CornerExternal));
    let jaw = clicked(&s, ProbeOn::Fixture, [30.0, -200.0, -20.0], [0.0, 1.0, 0.0]);
    assert_eq!(kind(&s, &[jaw], None), Some(ProbeKind::SurfaceY));
    // A side that isn't there any more says nothing.
    assert_eq!(kind(&s, &[side("+x"), side("gone")], None), None);
    // Looked at along the design's X: the +X side is the top.
    let across = ([0.0; 3], [0.0, 1.0, 0.0], [1.0, 0.0, 0.0]);
    assert_eq!(kind(&s, &[side("+x")], Some(&across)), Some(ProbeKind::SurfaceZ));
    // The part's walls, by their names.
    let part = |s: &Session, on: &[Point]| {
        let st = s.world_state().unwrap();
        let b = st.body("Part").unwrap();
        let names = face_names(b);
        let refs: Vec<String> = on
            .iter()
            .map(|at| {
                let is = |i: &usize| matches!(solidcraft_kernel::face_surface(&b.body, *i), Some(FaceSurface::Plane { normal, .. }) if near([normal.x, normal.y, normal.z], *at));
                format!("Part::{}", names[(0..names.len()).find(is).unwrap()])
            })
            .collect();
        probe_faces(&st, setup(s), None, &refs)
    };
    let (left, right) = ([-1.0, 0.0, 0.0], [1.0, 0.0, 0.0]);
    let faces = part(&s, &[left]).unwrap();
    assert!(
        faces.kind() == Some(ProbeKind::SurfaceX) && faces.fit(ProbeKind::AngleX) && faces.fit(ProbeKind::WebX) && !faces.fit(ProbeKind::SurfaceZ)
    );
    assert_eq!(part(&s, &[left, right]).unwrap().kind(), Some(ProbeKind::WebX));
    // The setup's X turned a quarter: the same two walls are across Y.
    Arc::make_mut(&mut s.doc_mut().manufacture).setups[0].wcs.x_axis = [0.0, 1.0, 0.0];
    assert_eq!(part(&s, &[left, right]).unwrap().kind(), Some(ProbeKind::WebY));
}

/// The blank of the setup as its component in the design, cut there with a box (design axes).
fn cut_in_design(s: &mut Session, size: Point, corner: Point) {
    let taller = Stock::Box { min: [0.0, 0.0, -30.0], max: [60.0, 50.0, 1.0], tenon: None };
    cut_blank_in_design(s, &taller, size, corner);
}

/// [`cut_in_design`] for any blank; `taller` is that blank at another height.
fn cut_blank_in_design(s: &mut Session, taller: &Stock, size: Point, corner: Point) {
    use crate::cmd::manufacture_fixture_piece::piece_bodies;
    let id = setup(s).id.clone();
    let stock = serde_json::to_value(&setup(s).stock).unwrap();
    // Saved with a size of its own once, so that the setup makes its component.
    let taller = serde_json::to_value(taller).unwrap();
    run(s, "cam.setup.update", json!({"setup": id, "stock": taller}));
    run(s, "cam.setup.update", json!({"setup": id, "stock": stock}));
    let piece = setup(s).stock_piece.clone().unwrap();
    let body = piece_bodies(s, &piece).remove(0);
    run(s, "component.activate", json!({"component": piece.component}));
    run(s, "solid.box", json!({"length": size[0], "width": size[1], "height": size[2], "corner": corner, "operation": "cut", "targets": [body]}));
    run(s, "component.activate", json!({"component": 0}));
    assert!(setup(s).stock_typed.is_some());
}

#[test]
fn a_side_of_a_stock_changed_in_design_is_probed_only_where_its_metal_still_is() {
    let dir = tempfile::tempdir().unwrap();
    let side = ZeroPick::Stock { geometry: face("+x") };
    // Its far corner cut away: the middle of the side is still there, and probed as before.
    let mut s = job(blank(), None, dir.path());
    let before = probed(&mut s, "surface_x", std::slice::from_ref(&side));
    cut_in_design(&mut s, [20.0, 10.0, 60.0], [50.0, 45.0, -40.0]);
    let after = probed(&mut s, "surface_x", std::slice::from_ref(&side));
    assert!(faults(&after).is_empty(), "{:?}", faults(&after));
    let points = |t: &Toolpath| cycles(t).iter().map(|m| m.to.map(|v| (v * 1e4).round())).collect::<Vec<_>>();
    assert_eq!(points(&after), points(&before));
    // Cut away where the probe comes to it: red, naming the side.
    let mut s = job(blank(), None, dir.path());
    cut_in_design(&mut s, [20.0, 20.0, 60.0], [50.0, 15.0, -40.0]);
    let id = setup(&s).id.clone();
    let op = run(
        &mut s,
        "cam.operation.create",
        json!({"setup": id, "tool": "P",
               "kind": {"kind": "three_axis", "strategy": "probe", "probe": "surface_x", "target": [], "picks": [side], "depth": null},
               "spindle_rpm": 0.0, "cutting_feed": 1016.0, "plunge_feed": 1016.0, "coolant": "off"}),
    )["operation"]
        .clone();
    let made = s.execute("cam.operation.generate", &json!({"operation": op}));
    let words = match made {
        Err(e) => e.to_string(),
        Ok(_) => run(&mut s, "cam.toolpath", json!({"operation": op}))["toolpath"]["findings"].to_string(),
    };
    assert!(words.contains("was cut away in Design"), "{words}");
}

/// Picked on the part's faces and set to measure the stock, a probing measures only the stock, also
/// once the stock is changed in Design: a little off one end, or one corner.
#[test]
fn a_probing_picked_on_the_part_measures_a_stock_changed_in_design() {
    let (left, right, front, back, top) = ([-1.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, -1.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]);
    let wants: [(&str, &[Point]); 3] = [("web_x", &[left, right]), ("rect_boss", &[left, right, front, back]), ("surface_z", &[top])];
    // The width across X its cycle expects.
    let across = |t: &Toolpath| {
        cycles(t).iter().find_map(|m| match &m.kind {
            MoveKind::Probe { cycle: solidcraft_doc::manufacture::model::ProbeCycle::Web { width, .. }, .. } => Some(*width),
            _ => None,
        })
    };
    for (size, corner, width) in [([20.0, 90.0, 60.0], [58.73, -20.0, -40.0], 58.73), ([20.0, 20.0, 60.0], [59.5, 49.5, -40.0], 60.0)] {
        for (probe, faces) in wants {
            let dir = tempfile::tempdir().unwrap();
            let mut s = job(blank(), None, dir.path());
            let id = setup(&s).id.clone();
            let target = part_faces(&s, faces);
            let (op, typed) = probe_in(&mut s, &id, probe, json!({"from_stock": true, "target": target}));
            assert!(!cycles(&typed).is_empty() && faults(&typed).is_empty(), "{probe}: {typed:?}");
            cut_in_design(&mut s, size, corner);
            let changed = toolpath_of(&mut s, &op);
            assert!(faults(&changed).is_empty(), "{probe}: {:?}", faults(&changed));
            assert_eq!(cycles(&changed).len(), cycles(&typed).len(), "{probe}: {changed:?}");
            if probe == "web_x" {
                assert!((across(&changed).unwrap() - width).abs() < NEAR, "{changed:?}");
            }
            // The very probing nothing is picked for.
            let (_, unpicked) = probe_in(&mut s, &id, probe, json!({"from_stock": true}));
            assert_eq!(changed.moves, unpicked.moves, "{probe}");
        }
    }
}

/// The same on a round bar, picked on a round face of the part.
#[test]
fn a_boss_picked_on_the_part_measures_a_round_bar_changed_in_design() {
    let bar = |z_max: f64| Stock::Cylinder { center: [30.0, 25.0, 0.0], radius: 28.0, z_min: -30.0, z_max };
    let dir = tempfile::tempdir().unwrap();
    let mut s = job(bar(0.0), None, dir.path());
    let pin = json!({"radius": 8, "height": 3, "base": [30, 25, -5], "axis": [0, 0, 1], "operation": "join", "targets": ["Part"]});
    run(&mut s, "solid.cylinder", pin);
    let id = setup(&s).id.clone();
    // The part grew, and the setup's first stock with it: the bar is given again.
    run(&mut s, "cam.setup.update", json!({"setup": id, "stock": serde_json::to_value(bar(0.0)).unwrap()}));
    let round = {
        let st = s.world_state().unwrap();
        let b = st.body("Part").unwrap();
        let names = face_names(b);
        let is_round = |f: &usize| matches!(solidcraft_kernel::face_surface(&b.body, *f), Some(FaceSurface::Cylinder { .. }));
        format!("Part::{}", names[(0..names.len()).find(is_round).unwrap()])
    };
    let (op, typed) = probe_in(&mut s, &id, "boss", json!({"from_stock": true, "target": [round]}));
    cut_blank_in_design(&mut s, &bar(1.0), [20.0, 20.0, 60.0], [48.0, 43.0, -40.0]);
    let changed = toolpath_of(&mut s, &op);
    for t in [&typed, &changed] {
        let whole = |m: &&Move| matches!(&m.kind, MoveKind::Probe { cycle: solidcraft_doc::manufacture::model::ProbeCycle::Boss { diameter, .. }, .. } if (diameter - 56.0).abs() < NEAR);
        assert!(cycles(t).len() == 1 && cycles(t).iter().all(whole) && faults(t).is_empty(), "{t:?}");
    }
    let (_, unpicked) = probe_in(&mut s, &id, "boss", json!({"from_stock": true}));
    assert_eq!(changed.moves, unpicked.moves);
}

/// Measured on the stock, the top is touched in the middle of the stock, over whatever face of the
/// part was picked, before and after the stock is changed in Design.
#[test]
fn the_top_of_the_stock_is_touched_in_its_middle_whatever_was_picked_on_the_part() {
    let long = |z_max: f64| Stock::Box { min: [0.0, 0.0, -30.0], max: [90.0, 50.0, z_max], tenon: None };
    let dir = tempfile::tempdir().unwrap();
    let mut s = job(long(0.0), None, dir.path());
    let id = setup(&s).id.clone();
    // The part's own top has its middle at x 30.
    let target = part_faces(&s, &[[0.0, 0.0, 1.0]]);
    let (op, typed) = probe_in(&mut s, &id, "surface_z", json!({"from_stock": true, "target": target}));
    cut_blank_in_design(&mut s, &long(1.0), [20.0, 20.0, 60.0], [89.5, 49.5, -40.0]);
    let changed = toolpath_of(&mut s, &op);
    for t in [&typed, &changed] {
        let at = cycles(t)[0].to;
        assert!((at[0] - 45.0).abs() < 1.0 && (at[1] - 25.0).abs() < 1.0 && faults(t).is_empty(), "{t:?}");
    }
}

/// A side, corner or angle probe picked on the part and measured on the stock touches the stock's own
/// side where it stands now, and says so in red where that was cut away in Design.
#[test]
fn a_side_or_corner_picked_on_the_part_is_red_where_the_stock_was_cut_away_in_design() {
    let (right, back) = ([1.0, 0.0, 0.0], [0.0, 1.0, 0.0]);
    let wants: [(&str, &[Point], [f64; 2]); 3] =
        [("surface_x", &[right], [15.0, 20.0]), ("corner_external", &[right, back], [40.0, 20.0]), ("angle_x", &[right], [40.0, 20.0])];
    for (probe, faces, [from, long]) in wants {
        // What is cut away: nothing the probe comes to (a .020 in corner), then the wall where it does.
        for (size, corner, there) in [([20.0, 20.0, 60.0], [59.5, 49.5, -40.0], true), ([20.0, long, 60.0], [50.0, from, -40.0], false)] {
            let dir = tempfile::tempdir().unwrap();
            let mut s = job(blank(), None, dir.path());
            let id = setup(&s).id.clone();
            let target = part_faces(&s, faces);
            let (op, typed) = probe_in(&mut s, &id, probe, json!({"from_stock": true, "target": target}));
            assert!(cycles(&typed).len() == 1 && faults(&typed).is_empty(), "{probe}: {typed:?}");
            // On the stock as typed it goes where it always has: 5.08 off the wall and the ball 1 under its radius.
            let start = cycles(&typed)[0].to;
            let y = if probe == "corner_external" { 58.08 } else { 25.0 };
            assert!(near(start, [68.08, y, -7.0]), "{probe}: {start:?}");
            cut_in_design(&mut s, size, corner);
            let t = toolpath_of(&mut s, &op);
            if there {
                assert_eq!(t.moves, typed.moves, "{probe}: {:?}", t.findings);
                assert!(faults(&t).is_empty(), "{probe}: {:?}", t.findings);
            } else {
                assert!(cycles(&t).is_empty() && format!("{:?}", t.findings).contains("was cut away in Design"), "{probe}: {t:?}");
            }
        }
    }
}

/// Only the angle's second touch, or only one of the corner's two walls, is cut away: red all the same.
#[test]
fn a_probing_with_one_of_its_two_touches_cut_away_is_not_made() {
    let (right, back) = ([1.0, 0.0, 0.0], [0.0, 1.0, 0.0]);
    // The angle's touches are 4 mm in from the wall's ends, the corner's 8.08 from the corner.
    let wants: [(&str, &[Point], Point, Point); 2] = [
        ("angle_x", &[right], [20.0, 20.0, 60.0], [50.0, -12.0, -40.0]),
        ("corner_external", &[right, back], [5.0, 20.0, 60.0], [49.0, 45.0, -40.0]),
    ];
    for (probe, faces, size, corner) in wants {
        let dir = tempfile::tempdir().unwrap();
        let mut s = job(blank(), None, dir.path());
        let id = setup(&s).id.clone();
        let target = part_faces(&s, faces);
        let (op, _) = probe_in(&mut s, &id, probe, json!({"from_stock": true, "target": target}));
        cut_in_design(&mut s, size, corner);
        let t = toolpath_of(&mut s, &op);
        assert!(cycles(&t).is_empty() && format!("{:?}", t.findings).contains("was cut away in Design"), "{probe}: {t:?}");
    }
}

/// .050 in off the bar's back, held in the vise: the touch and the place it expects both move in,
/// and the probe stays clear of the jaw beside it.
#[test]
fn a_side_moved_in_by_design_is_probed_where_it_is_now_clear_of_the_jaw() {
    use solidcraft_doc::manufacture::model::ProbeCycle;
    let dir = tempfile::tempdir().unwrap();
    let mut s = job(blank(), Some(on_parallels()), dir.path());
    let id = setup(&s).id.clone();
    let target = part_faces(&s, &[[0.0, 1.0, 0.0]]);
    let (op, typed) = probe_in(&mut s, &id, "surface_y", json!({"from_stock": true, "target": target}));
    cut_in_design(&mut s, [90.0, 20.0, 60.0], [-20.0, 48.73, -40.0]);
    let moved = toolpath_of(&mut s, &op);
    for (t, wall) in [(&typed, 50.0), (&moved, 48.73)] {
        let place = |m: &&Move| match &m.kind {
            MoveKind::Probe { cycle: ProbeCycle::Surface { target, .. }, .. } => Some(*target),
            _ => None,
        };
        let at = cycles(t).iter().find_map(place).unwrap();
        assert!((at - wall).abs() < NEAR && (cycles(t)[0].to[1] - wall - 8.08).abs() < NEAR && faults(t).is_empty(), "{t:?}");
        assert_eq!(said(&s, &json!(op), t), 0);
    }
}

/// The same on what an earlier setup left: what is touched of the bar's own sides is only what still
/// stands of them, as with those sides picked.
#[test]
fn a_side_or_corner_picked_on_the_part_is_probed_on_what_the_first_setup_left_of_the_bar() {
    let (mut s, _, second) = flipped(10.0);
    // The design's Y plus side is the flipped setup's Y minus.
    let (right, back) = ([1.0, 0.0, 0.0], [0.0, 1.0, 0.0]);
    let side = |name: &str| json!({"on": "stock", "geometry": {"kind": "face", "name": name}});
    let wants: [(&str, &[Point], &[&str]); 5] = [
        ("surface_x", &[right], &["+x"]),
        ("surface_y", &[back], &["-y"]),
        ("angle_x", &[right], &["+x"]),
        ("angle_y", &[back], &["-y"]),
        ("corner_external", &[right, back], &["+x", "-y"]),
    ];
    for (probe, faces, sides) in wants {
        let target = part_faces(&s, faces);
        let (_, on_part) = probe_in(&mut s, &second, probe, json!({"from_stock": true, "target": target}));
        let picks: Vec<Value> = sides.iter().map(|n| side(n)).collect();
        let (_, picked) = probe_in(&mut s, &second, probe, json!({"picks": picks}));
        // An angle probe after another toolpath says so, and that is all there is to say.
        let only_its_order = faults(&picked).iter().all(|k| matches!(k, FindingKind::AngleProbeNotFirst { .. }));
        assert!(cycles(&picked).len() == 1 && only_its_order, "{probe}: {picked:?}");
        assert_eq!(on_part.moves, picked.moves, "{probe}");
    }
}

/// The top and the center of a rectangle in one toolpath. On the stock, on what an
/// earlier setup left of it, and on the part round the top picked there.
#[test]
fn the_top_and_the_middle_are_probed_in_one_toolpath() {
    use super::super::manufacture_toolpath::walls_round_top;
    use solidcraft_doc::manufacture::model::ProbeCycle as C;
    let side = |name: &str| ZeroPick::Stock { geometry: face(name) };
    let all = ["-x", "+x", "-y", "+y", "+z"].map(side);
    let measured = |t: &Toolpath| -> Vec<C> {
        cycles(t).into_iter().map(|m| if let MoveKind::Probe { cycle, .. } = &m.kind { cycle.clone() } else { panic!("{m:?}") }).collect()
    };
    let dir = folder();
    let mut s = job(blank(), Some(on_parallels()), dir.path());
    let t = probed(&mut s, "rect_boss", &all);
    let (z, middle) = (probed(&mut s, "surface_z", &all[4..]), probed(&mut s, "rect_boss", &all[..4]));
    assert_eq!(measured(&z), [C::Surface { axis: ProbeAxis::Z, target: 0.0 }]);
    assert_eq!(measured(&t), [measured(&z), measured(&middle)].concat());
    assert_eq!(measured(&t).len(), 3);
    assert_eq!(faults(&t), Vec::<&FindingKind>::new());
    // A size is measured on the sides alone, and says so.
    let id = setup(&s).id.clone();
    let kind = json!({"kind": "three_axis", "strategy": "probe", "probe": "rect_boss", "target": [], "picks": all, "update": {"set": "check_size", "tolerance": 0.1}});
    let op = json!({"setup": id, "tool": "P", "kind": kind, "spindle_rpm": 0.0, "cutting_feed": 1016.0, "plunge_feed": 1016.0, "coolant": "off"});
    let op = run(&mut s, "cam.operation.create", op)["operation"].clone();
    assert!(format!("{:?}", s.execute("cam.operation.generate", &json!({"operation": op}))).contains("the walls alone"));

    // The part's top finds its own four walls.
    let walls = |s: &Session| {
        let top = part_faces(s, &[[0.0, 0.0, 1.0]]);
        let round = walls_round_top(&s.world_state().unwrap(), setup(s), None, &top[0]);
        (top, round)
    };
    let out = [[-1.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, -1.0, 0.0], [0.0, 1.0, 0.0]];
    let (top, round) = walls(&s);
    assert_eq!(round, Some(part_faces(&s, &out)));
    assert_eq!(walls_round_top(&s.world_state().unwrap(), setup(&s), None, &round.unwrap()[0]), None, "a wall is no top");
    drop(top);
    // Also with a chamfer between them; not where a wall is gone round a corner.
    run(&mut s, "solid.chamfer", json!({"body": "Part", "edges": [[30, 10, -5]], "distance": 2}));
    assert_eq!(walls(&s).1, Some(part_faces(&s, &out)));

    // After the flip, what the first setup left of the bar.
    let (mut s, _, second) = flipped(10.0);
    let (_, t) = probe_in(&mut s, &second, "rect_boss", json!({"picks": all}));
    assert!(matches!(measured(&t)[..], [C::Surface { axis: ProbeAxis::Z, .. }, C::Web { axis: ProbeAxis::X, .. }, C::Web { axis: ProbeAxis::Y, .. }]), "{t:?}");
    assert_eq!(faults(&t), Vec::<&FindingKind>::new());
}

/// A round boss's top finds its round wall, and a square one on a round blank its own four.
#[test]
fn a_top_finds_only_the_walls_that_come_up_to_it() {
    use super::super::manufacture_toolpath::walls_round_top;
    let dir = folder();
    let mut s = job(blank(), None, dir.path());
    // The part is 40 x 30 with its top at -5: a round boss on it, 10 tall.
    run(&mut s, "solid.cylinder", json!({"radius": 8, "height": 10, "base": [30, 25, -5], "axis": [0, 0, 1], "operation": "join", "targets": ["Part"]}));
    let st = s.world_state().unwrap();
    let b = st.body("Part").unwrap();
    let names = face_names(b);
    let at = |z: f64| {
        let is = |f: &usize| matches!(solidcraft_kernel::face_surface(&b.body, *f), Some(FaceSurface::Plane { normal, point }) if normal.z > 0.99 && (point.z - z).abs() < NEAR);
        format!("Part::{}", names[(0..names.len()).find(is).unwrap()])
    };
    let wall = (0..names.len()).find(|f| matches!(solidcraft_kernel::face_surface(&b.body, *f), Some(FaceSurface::Cylinder { .. }))).unwrap();
    assert_eq!(walls_round_top(&st, setup(&s), None, &at(5.0)), Some(vec![format!("Part::{}", names[wall])]));
    // The plate's own top, round the boss: the plate's four walls.
    assert_eq!(walls_round_top(&st, setup(&s), None, &at(-5.0)).map(|w| w.len()), Some(4));
}
