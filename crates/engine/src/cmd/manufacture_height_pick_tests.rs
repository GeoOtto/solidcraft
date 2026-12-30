//! Clicks on a placed vise, for a toolpath's heights.

use std::sync::Arc;

use serde_json::Value;
use solidcraft_derive::json;
use solidcraft_doc::manufacture::model::{FixtureConfig, FixtureUse, Parallels, Stock};

use super::super::manufacture_fixture_solids::tests::{folder, plain, vise, write_vise};
use super::*;

const DOWN: Point = [0.0, 0.0, -1.0];
/// How far beside a click an edge still counts here, mm.
const BESIDE: f64 = 1.0;

fn run(s: &mut Session, id: &str, params: Value) -> Value {
    s.execute(id, &params).unwrap_or_else(|e| panic!("{id} {params}: {e}"))
}

/// 60 x 50 x 30 stock, its top at z 0, in the test vise on 25 mm parallels: the jaws' tops are at
/// z -15, the bed at -55. The zero is `zero` in the design.
fn job(dir: &Path, zero: Point) -> Session {
    let mut s = Session::default();
    let hash = write_vise(dir);
    run(&mut s, "solid.box", json!({"length": 40, "width": 30, "height": 20, "body_name": "Part"}));
    run(&mut s, "cam.setup.create", json!({}));
    let on = Parallels { height: 25.0, fixed_thickness: 3.0, moving_thickness: 6.0, length: None };
    let mut su = s.doc.manufacture.setups[0].clone();
    su.wcs.origin = zero;
    su.stock = Stock::Box { min: [0.0, 0.0, -30.0], max: [60.0, 50.0, 0.0], tenon: None };
    su.workholding = vec![FixtureUse {
        id: String::new(),
        def: vise(&hash),
        config: FixtureConfig { parallels: Some(on), ..plain() },
        at: None,
        offset: None,
        idle: false,
        group: None,
        joined: None, joint: None,
        piece: None,
        jaws: None,
    }];
    Arc::make_mut(&mut s.doc_mut().manufacture).setups[0] = su;
    s.cam_fixture_folder = Some(dir.to_string_lossy().into_owned());
    s
}

fn click(s: &Session, plane: Option<(Point, Point, Point)>, from: Point, along: Point) -> Option<HeightHit> {
    // Beside: across the ray, whichever way it runs.
    let side = if along[0].abs() > 0.5 { [0.0, BESIDE, 0.0] } else { [BESIDE, 0.0, 0.0] };
    let beside = (std::array::from_fn(|i| from[i] + side[i]), along);
    let look = begin_height_look(s, &s.doc.manufacture.setups[0], plane).unwrap();
    look.click(&ViewClick { origin: from, direction: along, beside }, &|| false).unwrap()
}

fn at(hit: Option<HeightHit>, low: f64, high: f64) {
    let h = hit.expect("the click meets the vise");
    assert!((h.z_min - low).abs() < 1e-6 && (h.z_max - high).abs() < 1e-6, "{h:?}, not {low} to {high}");
}

#[test]
fn a_click_on_the_vise_gives_its_heights() {
    let dir = folder();
    let s = job(dir.path(), [0.0; 3]);
    // The top of the fixed jaw, straight down on it.
    let top = click(&s, None, [30.0, -10.0, 100.0], DOWN);
    at(top.clone(), -15.0, -15.0);
    assert!(top.is_some_and(|h| (h.away - 115.0).abs() < 1e-6 && h.from.is_some()));
    // Its back, in the middle: from its bottom to its top.
    at(click(&s, None, [30.0, -200.0, -35.0], [0.0, 1.0, 0.0]), -55.0, -15.0);
    // The same back by its top edge: the edge alone, a little under it or a little past it.
    at(click(&s, None, [30.0, -200.0, -15.5], [0.0, 1.0, 0.0]), -15.0, -15.0);
    at(click(&s, None, [30.0, -200.0, -14.5], [0.0, 1.0, 0.0]), -15.0, -15.0);
    assert_eq!(click(&s, None, [30.0, -200.0, -10.0], [0.0, 1.0, 0.0]), None, "over the jaw");
    // A parallel under the stock, and the bed between them.
    at(click(&s, None, [30.0, 1.5, 100.0], DOWN), -30.0, -30.0);
    at(click(&s, None, [30.0, 25.0, 100.0], DOWN), -55.0, -55.0);
}

/// The flat face clicked is found again where the vise puts it later: as the part's own faces are.
#[test]
fn a_picked_jaw_top_goes_with_the_vise() {
    let dir = folder();
    let mut s = job(dir.path(), [0.0; 3]);
    let level = |s: &Session, from: &HeightFrom| {
        let look = begin_height_look(s, &s.doc.manufacture.setups[0], None).unwrap();
        let (drawn, read) = (look.level(from, true, &|| false), look.level(from, false, &|| false));
        assert_eq!(drawn, read);
        read
    };
    let from = click(&s, None, [30.0, -10.0, 100.0], DOWN).and_then(|h| h.from).expect("the jaw's top has a name");
    assert!(level(&s, &from).is_some_and(|z| (z + 15.0).abs() < 1e-6));
    // Parallels 5 mm higher: the part sits 5 mm higher in the vise, so the jaw is 5 mm lower.
    let su = &mut Arc::make_mut(&mut s.doc_mut().manufacture).setups[0];
    su.workholding[0].config.parallels.as_mut().unwrap().height = 30.0;
    assert!(level(&s, &from).is_some_and(|z| (z + 20.0).abs() < 1e-6), "{:?}", level(&s, &from));
    // Seen from the side it is no level, and with the vise gone there is none.
    let along_x = Some(([10.0, 0.0, 0.0], [0.0, 1.0, 0.0], [1.0, 0.0, 0.0]));
    let look = begin_height_look(&s, &s.doc.manufacture.setups[0], along_x).unwrap();
    assert_eq!(look.level(&from, true, &|| false), None);
    Arc::make_mut(&mut s.doc_mut().manufacture).setups[0].workholding.clear();
    assert_eq!(level(&s, &from), None);
    // An edge is no face to go on following.
    let s = job(dir.path(), [0.0; 3]);
    assert!(click(&s, None, [30.0, -200.0, -15.5], [0.0, 1.0, 0.0]).is_some_and(|h| h.from.is_none()));
}

#[test]
fn the_heights_are_the_toolpaths_own() {
    let dir = folder();
    // The zero up in the design: the vise goes with it, and its heights stay what they are.
    let s = job(dir.path(), [5.0, 0.0, 40.0]);
    at(click(&s, None, [35.0, -10.0, 200.0], DOWN), -15.0, -15.0);
    // On a plane turned to look along +X, a height is how far along X: the jaw's end, at 90.
    let s = job(dir.path(), [0.0; 3]);
    let along_x = Some(([10.0, 0.0, 0.0], [0.0, 1.0, 0.0], [1.0, 0.0, 0.0]));
    at(click(&s, along_x, [300.0, -10.0, -35.0], [-1.0, 0.0, 0.0]), 80.0, 80.0);
}

#[test]
fn a_vise_that_cant_be_read_is_said() {
    let dir = folder();
    let s = job(dir.path(), [0.0; 3]);
    std::fs::remove_file(dir.path().join("vise.step")).unwrap();
    let look = begin_height_look(&s, &s.doc.manufacture.setups[0], None).unwrap();
    let from = [30.0, -10.0, 100.0];
    let why = look.click(&ViewClick { origin: from, direction: DOWN, beside: (from, DOWN) }, &|| false).unwrap_err();
    assert!(why.contains("Vise"), "{why}");
}
