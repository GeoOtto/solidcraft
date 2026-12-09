use serde_json::{Value, json};
use solidcraft_cam_part::PartSolid;
use solidcraft_cam_sim::{ClosedMesh, Obstacle};
use solidcraft_doc::FeatureKind;
use solidcraft_kernel_api::Vec3;

use crate::Session;
use crate::cmd::manufacture_toolpath::tests::{add_op, floor_face, passes, plate, run};

/// Coarse enough for a debug build: the plate's stock is 256 × 176 columns.
const CELL: f64 = 0.25;

fn refused(s: &mut Session, params: Value) -> String {
    let before = s.doc.to_json();
    let e = match s.execute("cam.stock.to_body", &params) {
        Ok(v) => panic!("{params} should be refused, gave {v}"),
        Err(e) => e.to_string(),
    };
    assert_eq!(s.doc.to_json(), before, "a refusal changes nothing: {params}");
    e
}

/// The body's solid and its box, from the design.
fn body(s: &Session, name: &str) -> (PartSolid, [f64; 3], [f64; 3]) {
    let st = s.world_state().unwrap();
    let b = st.body(name).unwrap_or_else(|| panic!("no body {name}"));
    assert!(!b.body.is_mesh(), "{name} is a mesh");
    let m = solidcraft_kernel::measure(&b.body).unwrap();
    (PartSolid::new(vec![b.body.clone()]).unwrap(), [m.bbox.min.x, m.bbox.min.y, m.bbox.min.z], [m.bbox.max.x, m.bbox.max.y, m.bbox.max.z])
}

fn inside(solid: &PartSolid, p: [f64; 3]) -> bool {
    solid.signed_distance(Vec3::new(p[0], p[1], p[2])).unwrap() <= 0.0
}

/// Points on the plate's real stock after the pocket, each 1e-4 into the material: the stock box
/// (-2, -2, 0) to (62, 42, 21) on its six faces, and the pocket's floor (z 15) and its four walls
/// (10..30 in X and Y), which the pocket cuts up to and never past.
fn on_the_real_stock() -> Vec<[f64; 3]> {
    const IN: f64 = 1e-4;
    let mut out = Vec::new();
    for k in 0..=8 {
        let t = f64::from(k) / 8.0;
        let (x, y) = (-2.0 + 64.0 * t, -2.0 + 44.0 * t);
        for u in [0.1, 0.5, 0.9] {
            let (ux, uy, uz) = (-2.0 + 64.0 * u, -2.0 + 44.0 * u, 21.0 * u);
            out.extend([[-2.0 + IN, y, uz], [62.0 - IN, y, uz], [x, -2.0 + IN, uz], [x, 42.0 - IN, uz], [x, uy, IN], [ux, y, 0.0 + IN]]);
            // The top, away from the pocket (the tool may enter through the top over it).
            if !(9.0..=31.0).contains(&x) || !(9.0..=31.0).contains(&uy) {
                out.push([x, uy, 21.0 - IN]);
            }
        }
        let w = 12.0 + 16.0 * t;
        for z in [15.5, 17.0, 19.5] {
            out.extend([[10.0 - IN, w, z], [30.0 + IN, w, z], [w, 10.0 - IN, z], [w, 30.0 + IN, z]]);
        }
        for v in [12.0, 20.0, 28.0] {
            out.push([w, v, 15.0 - IN]);
        }
    }
    out
}

fn pocketed() -> (Session, String, String) {
    let (mut s, setup) = plate();
    let floor = floor_face(&s);
    let op = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "pocket2d", "faces": [floor], "passes": passes(20.0, 15.0)}));
    (s, setup, op)
}

#[test]
fn the_stock_after_a_pocket_is_a_solid_body_that_holds_the_real_stock_and_little_more() {
    let (mut s, setup, op) = pocketed();
    let json_before = s.doc.to_json().len();
    let r = run(&mut s, "cam.stock.to_body", json!({"setup": setup, "operation": op, "cell": CELL}));
    let name = r["body"].as_str().unwrap().to_string();
    let op_name = s.doc.manufacture.setups[0].operations[0].name.clone();
    assert_eq!(name, format!("Stock after OP10 {op_name}"), "{r}");
    let (grow, fit) = (r["grown_by"].as_f64().unwrap(), r["fit"].as_f64().unwrap());
    // The plate's stock is about 79 mm across: the fit bound is twice the cell.
    assert!((fit - 2.0 * CELL).abs() < 1e-12, "{r}");
    assert!((grow - solidcraft_cam_sim::process::snapshot_growth(CELL, fit)).abs() < 1e-12, "{r}");
    let (solid, lo, hi) = body(&s, &name);
    // Never smaller than the real stock.
    let missed: Vec<_> = on_the_real_stock().into_iter().filter(|p| !inside(&solid, *p)).collect();
    assert!(missed.is_empty(), "{} real-stock points outside the body, first {:?}", missed.len(), missed.first());
    // And at most `oversize` bigger: out past that is air.
    let oversize = r["oversize"].as_f64().unwrap();
    assert!((oversize - (grow + fit + std::f64::consts::SQRT_2 * CELL / 2.0)).abs() < 1e-12, "{r}");
    let slack = oversize + 0.01;
    for p in
        [[20.0, 20.0, 15.0 + slack], [10.0 + slack, 20.0, 18.0], [30.0 - slack, 20.0, 18.0], [-2.0 - slack, 20.0, 10.0], [30.0, 20.0, 21.0 + slack]]
    {
        assert!(!inside(&solid, p), "{p:?} is more than {slack} mm off the real stock, yet in the body");
    }
    for k in 0..3 {
        let (rlo, rhi) = ([-2.0, -2.0, 0.0][k], [62.0, 42.0, 21.0][k]);
        assert!(lo[k] <= rlo && lo[k] >= rlo - slack && hi[k] >= rhi && hi[k] <= rhi + slack, "{lo:?} {hi:?}");
    }
    let volume = r["volume"].as_f64().unwrap();
    let grown_box = (64.0 + 2.0 * slack) * (44.0 + 2.0 * slack) * (21.0 + 2.0 * slack);
    assert!(volume < grown_box && volume > 64.0 * 44.0 * 21.0 - 20.0 * 20.0 * 6.0, "{volume}");
    // Only the B-rep is kept: no mesh feature in the design.
    assert!(!s.doc.features.iter().any(|f| matches!(f.kind, FeatureKind::MeshImport { .. } | FeatureKind::MeshConvert { .. })));
    assert_eq!(r["stored"], "native", "{r}");
    eprintln!("design grew by {} bytes for a body of {} faces from {} triangles", s.doc.to_json().len() - json_before, r["faces"], r["triangles"]);
    // One undo step; a second run makes a second body.
    run(&mut s, "edit.undo", json!({}));
    assert!(s.world_state().unwrap().body(&name).is_none());
    run(&mut s, "edit.redo", json!({}));
    assert!(s.world_state().unwrap().body(&name).is_some());
    let again = run(&mut s, "cam.stock.to_body", json!({"setup": setup, "operation": op, "cell": CELL}));
    assert_ne!(again["body"], r["body"]);
}

#[test]
fn the_body_comes_back_from_step_at_its_size_in_an_inch_design() {
    let (mut s, setup, _) = pocketed();
    run(&mut s, "document.units", json!({"units": "in"}));
    let r = run(&mut s, "cam.stock.to_body", json!({"setup": setup, "cell": CELL, "name": "Stock"}));
    let (_, lo, hi) = body(&s, "Stock");
    let dir = std::env::temp_dir().join(format!("solidcraft-stock-body-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("stock.step");
    run(&mut s, "file.export", json!({"path": path.to_string_lossy(), "format": "step", "bodies": ["Stock"]}));
    let mut d = Session::default();
    run(&mut d, "document.units", json!({"units": "in"}));
    run(&mut d, "file.insert_step", json!({"path": path.to_string_lossy()}));
    let st = d.world_state().unwrap();
    let [read] = st.bodies.as_slice() else { panic!("{} bodies read back", st.bodies.len()) };
    let m = solidcraft_kernel::measure(&read.body).unwrap();
    let (rlo, rhi) = ([m.bbox.min.x, m.bbox.min.y, m.bbox.min.z], [m.bbox.max.x, m.bbox.max.y, m.bbox.max.z]);
    for k in 0..3 {
        assert!((rlo[k] - lo[k]).abs() < 1e-6 && (rhi[k] - hi[k]).abs() < 1e-6, "{rlo:?} {rhi:?} vs {lo:?} {hi:?}");
    }
    // The stock is 64 mm (2.52 in) long, not 64 inches or 1/25.4 of it.
    assert!((rhi[0] - rlo[0] - 64.0).abs() <= 2.0 * r["oversize"].as_f64().unwrap(), "{rlo:?} {rhi:?}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_sawn_stock_on_a_flipped_setup_lands_where_the_design_has_it() {
    let (mut s, one, _) = pocketed();
    // Upside down (Z down, X along the design's X), its stock the first setup's sawn at Y 20.
    let two = run(
        &mut s,
        "cam.setup.create",
        json!({"op_number": 20, "wcs": {"origin": [0.0, 0.0, 21.0], "x_axis": [1.0, 0.0, 0.0], "z_axis": [0.0, 0.0, -1.0]},
               "stock": {"kind": "from_setup", "setup": one, "cuts": [{"point": [0.0, 20.0, 0.0], "normal": [0.0, 1.0, 0.0], "note": ""}]}}),
    )["setup"]
        .as_str()
        .unwrap()
        .to_string();
    let r = run(&mut s, "cam.stock.to_body", json!({"setup": two, "cell": CELL}));
    let name = r["body"].as_str().unwrap().to_string();
    assert_eq!(name, "Stock after OP20");
    let slack = r["oversize"].as_f64().unwrap() + 0.01;
    let (solid, lo, hi) = body(&s, &name);
    let (want_lo, want_hi) = ([-2.0, -2.0, 0.0], [62.0, 20.0, 21.0]);
    for k in 0..3 {
        assert!(lo[k] <= want_lo[k] && lo[k] >= want_lo[k] - slack && hi[k] >= want_hi[k] && hi[k] <= want_hi[k] + slack, "{lo:?} {hi:?}");
    }
    // The kept side's real material is in it, the pocket's floor included; the offcut is not.
    let kept: Vec<_> = on_the_real_stock().into_iter().filter(|p| p[1] <= 20.0 - 1e-3).collect();
    assert!(kept.iter().all(|p| inside(&solid, *p)), "{:?}", kept.iter().find(|p| !inside(&solid, **p)));
    assert!(!inside(&solid, [30.0, 20.0 + slack, 10.0]));
}

#[test]
fn a_stock_that_cannot_be_made_is_refused_and_changes_nothing() {
    let (mut s, setup, op) = pocketed();
    assert!(refused(&mut s, json!({"setup": setup, "cell": 0.005})).contains("at least 0.01"));
    assert!(refused(&mut s, json!({"setup": "nope"})).contains("no setup"));
    assert!(refused(&mut s, json!({"setup": setup, "operation": "nope"})).contains("no operation"));
    let _ = op;
}

#[test]
fn a_stock_goes_through_with_warnings_for_what_it_could_not_do_as_asked() {
    // George, 2026-12-08: things go through by default and the programmer is told.
    let (mut s, setup, op) = pocketed();
    // 0.01 mm over the 64 × 44 mm stock is 28 M columns, past the simulation's grid: the cell is
    // doubled until it fits (0.04 mm: 1.8 M), and the reply says so.
    let r = run(&mut s, "cam.stock.to_body", json!({"setup": setup, "operation": op, "cell": 0.01}));
    assert!(r["cell"].as_f64().unwrap() > 0.01, "{r}");
    let warnings: Vec<String> = serde_json::from_value(r["warnings"].clone()).unwrap();
    assert!(warnings.iter().any(|w| w.contains("grid")), "{warnings:?}");
    // A suppressed operation's stock is the one before it, said in words.
    run(&mut s, "cam.operation.update", json!({"operation": op, "suppressed": true}));
    let r = run(&mut s, "cam.stock.to_body", json!({"setup": setup, "operation": op, "cell": CELL}));
    let warnings: Vec<String> = serde_json::from_value(r["warnings"].clone()).unwrap();
    assert!(warnings.iter().any(|w| w.contains("is suppressed")), "{warnings:?}");
    // The uncut stock: 64 × 44 × 21, give or take the growth.
    let v = r["volume"].as_f64().unwrap();
    assert!((64.0 * 44.0 * 21.0 - 1.0..66.0 * 46.0 * 23.0).contains(&v), "{v}");
}

#[test]
fn a_mesh_bigger_than_its_growth_was_sized_for_is_grown_again_until_its_fit_covers_it() {
    use super::{Failed, fit_bound, grown_to_fit};
    use solidcraft_cam_sim::process::snapshot_growth;
    const C: f64 = 0.05;
    // Sized for an 80 mm stock (fit 0.1, twice the cell), the mesh comes out 300 mm across
    // (fit wanted 0.3): it is made again, grown for that, and then covered.
    let mut first = None;
    let mut calls = 0;
    let fitted = grown_to_fit(C, 80.0, |grow| {
        calls += 1;
        let g0 = *first.get_or_insert(grow);
        // Growing by Δ more adds at most 2·√3·Δ to the diagonal.
        Ok::<_, Failed>(((), 300.0 + 2.0 * 3f64.sqrt() * (grow - g0)))
    })
    .unwrap_or_else(|_| panic!("made"));
    assert_eq!(calls, 2);
    assert_eq!(fitted.short_by, 0.0);
    let d = 300.0 + 2.0 * 3f64.sqrt() * (fitted.grow - first.unwrap());
    assert!(fitted.fit >= fit_bound(C, d), "{} < {}", fitted.fit, fit_bound(C, d));
    assert!((fitted.grow - snapshot_growth(C, fitted.fit)).abs() < 1e-12);
    // A mesh that keeps coming out ten times bigger is tried twice more, then made with what it
    // still falls short of said, never hidden.
    let mut calls = 0;
    let fitted = grown_to_fit(C, 80.0, |_| {
        calls += 1;
        Ok::<_, Failed>(((), 1000.0 * 10f64.powi(calls)))
    })
    .unwrap_or_else(|_| panic!("made"));
    assert_eq!(calls, 3);
    assert!((fitted.short_by - (fit_bound(C, 1.0e6) - fitted.fit)).abs() < 1e-9 && fitted.short_by > 0.0, "{}", fitted.short_by);
    // One that fits at once is made once.
    let mut calls = 0;
    let fitted = grown_to_fit(C, 80.0, |_| {
        calls += 1;
        Ok::<_, Failed>(((), 80.5))
    })
    .unwrap_or_else(|_| panic!("made"));
    assert!(calls == 1 && fitted.short_by == 0.0);
}

#[test]
fn a_stock_body_that_may_be_short_warns_on_every_operation_that_cuts_from_it() {
    use std::sync::Arc;

    use solidcraft_doc::manufacture::ShortStockBody;
    use solidcraft_doc::manufacture::model::{FindingKind, Stock};

    use crate::cmd::manufacture_toolpath::{short_stock, toolpath_of};

    let (mut s, setup, op) = pocketed();
    let r = run(&mut s, "cam.stock.to_body", json!({"setup": setup, "operation": op, "cell": CELL}));
    let (name, feature) = (r["body"].as_str().unwrap().to_string(), r["feature"].as_u64().unwrap());
    let warned = |s: &Session| {
        let st = s.world_state().unwrap();
        let (t, _, _) = toolpath_of(s, &st, &op).unwrap();
        t.findings.iter().any(|f| f.kind == FindingKind::StockBodyShort { feature, short_by: 0.2 } && f.kind.holds_post())
    };
    // The setup cuts from the body; a second setup's stock comes from the first.
    let mut doc = (*s.doc).clone();
    let mfg = Arc::make_mut(&mut doc.manufacture);
    mfg.setups[0].stock = Stock::Body { body: name.clone() };
    let mut later = mfg.setups[0].clone();
    later.id = "later".into();
    later.operations.clear();
    later.stock = Stock::FromSetup { setup: setup.clone(), cuts: Vec::new() };
    mfg.setups.push(later);
    s.set_doc(doc);
    s.refresh();
    // Nothing recorded: no warning.
    assert_eq!(short_stock(&s, &setup), None);
    assert!(!warned(&s));
    // Recorded as up to 0.2 mm short: the operation warns, and so does the setup after it.
    let mut doc = (*s.doc).clone();
    Arc::make_mut(&mut doc.manufacture).short_stock_bodies.push(ShortStockBody { feature, short_by: 0.2 });
    s.set_doc(doc);
    s.refresh();
    assert_eq!(short_stock(&s, &setup), Some((feature, 0.2)));
    assert_eq!(short_stock(&s, "later"), Some((feature, 0.2)));
    assert!(warned(&s));
    // It travels with the design.
    let back = solidcraft_doc::Document::from_json(&s.doc.to_json()).unwrap();
    assert_eq!(back.manufacture.short_stock_bodies, vec![ShortStockBody { feature, short_by: 0.2 }]);
}

#[test]
fn the_stock_mesh_is_fitted_finer_than_its_steps() {
    // A cell of 0.25 with a 0.02 step somewhere: a quarter of the cell first, then a quarter of
    // that step. Fitted at the cell itself, the STEP round trip merged the cell-wide steps of a
    // pocket's walls and the body came back open.
    let mesh = ClosedMesh {
        positions: vec![[0.0, 0.0, 0.0], [0.25, 0.0, 0.0], [0.25, 0.25, 0.0], [0.25, 0.25, 0.02]],
        triangles: vec![[0, 1, 2], [0, 2, 3], [0, 3, 1], [1, 3, 2]],
        self_touching: false,
    };
    let t = super::fit_tolerances(&mesh, 0.25);
    assert_eq!(t.len(), 2, "{t:?}");
    assert!((t[0] - 0.0625).abs() < 1e-12 && (t[1] - 0.005).abs() < 1e-12, "{t:?}");
    // No edge shorter than the cell: one try.
    let square = ClosedMesh { positions: vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]], ..mesh };
    assert_eq!(super::fit_tolerances(&square, 0.25), vec![0.0625]);
}
