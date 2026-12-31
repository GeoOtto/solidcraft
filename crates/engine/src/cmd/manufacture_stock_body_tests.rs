use serde_json::{Value, json};
use solidcraft_cam_part::PartSolid;
use solidcraft_cam_sim::{ClosedMesh, Obstacle};
use solidcraft_doc::FeatureKind;
use solidcraft_kernel::FaceSurface;
use solidcraft_kernel_api::Vec3;

use crate::Session;
use crate::cmd::manufacture_toolpath::tests::{add_op, face_named, floor_face, passes, plate, probe_tool, run};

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
    assert_eq!(name, format!("In-process stock after OP10 {op_name}"), "{r}");
    // In a component of its own, named like it, held on the design's origin.
    let owner = s.doc.model_body_component(s.model.state().body(&name).unwrap());
    assert_eq!(s.doc.components.iter().find(|c| c.id == owner).unwrap().name, name);
    assert!(s.doc.occurrence_of(owner).unwrap().grounded);
    let (grow, fit) = (r["grown_by"].as_f64().unwrap(), r["fit"].as_f64().unwrap());
    // The plate's stock is about 79 mm across: the fit bound is half the cell, twice what the
    // mesh is fitted at.
    assert!((fit - 0.5 * CELL).abs() < 1e-12, "{r}");
    assert!((grow - solidcraft_cam_sim::process::snapshot_growth(CELL, fit)).abs() < 1e-12, "{r}");
    let (solid, lo, hi) = body(&s, &name);
    // Never smaller than the real stock.
    let missed: Vec<_> = on_the_real_stock().into_iter().filter(|p| !inside(&solid, *p)).collect();
    assert!(missed.is_empty(), "{} real-stock points outside the body, first {:?}", missed.len(), missed.first());
    // And at most `oversize` bigger: out past that is air.
    let oversize = r["oversize"].as_f64().unwrap();
    // Furthest off at a corner of the plate: the growth and up to half a cell of the grid's own
    // rounding three ways at once, then what lies between two of the measured columns.
    let furthest = 3.0_f64.sqrt() * (grow + 0.5 * CELL) + 0.5 * (2.0_f64.sqrt() + 1.0) * CELL;
    assert!(oversize > grow && oversize < furthest, "{oversize} against {furthest}: {r}");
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

/// A probe takes nothing off: the stock after the cuts behind it is made, and the stock after the
/// probe itself is the setup's own.
#[test]
fn a_probe_before_the_cuts_is_no_reason_to_refuse() {
    let (mut s, setup) = plate();
    run(&mut s, "cam.tools.add", json!({"tools": [probe_tool("P")]}));
    let east = face_named(&s, |f| matches!(f, FaceSurface::Plane { normal, point } if normal.x > 0.99 && (point.x - 60.0).abs() < 1e-9));
    let probe = json!({"setup": setup, "tool": "P", "kind": {"kind": "three_axis", "strategy": "probe", "probe": "surface_x", "target": [east]},
        "spindle_rpm": 0.0, "cutting_feed": 1016.0, "plunge_feed": 1016.0, "coolant": "off"});
    let probe = run(&mut s, "cam.operation.create", probe)["operation"].clone();
    let floor = floor_face(&s);
    let pocket = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "pocket2d", "faces": [floor], "passes": passes(20.0, 15.0)}));
    let mut volume = |params: Value| run(&mut s, "cam.stock.to_body", params)["volume"].as_f64().unwrap();
    let uncut = volume(json!({"setup": setup, "operation": probe, "cell": CELL}));
    assert!(uncut > 64.0 * 44.0 * 21.0, "{uncut}");
    for params in [json!({"setup": setup, "operation": pocket, "cell": CELL}), json!({"setup": setup, "cell": CELL})] {
        let cut = volume(params);
        assert!(cut < uncut - 0.8 * 20.0 * 20.0 * 6.0, "{cut} of {uncut}");
    }
}

/// Two levels one flute length apart left a skin across the pocket, far from any stock.
#[test]
fn levels_a_flute_apart_leave_no_skin_in_the_body() {
    let (mut s, setup, _) = pocketed();
    let m = std::sync::Arc::make_mut(&mut s.doc_mut().manufacture);
    m.tools[0].flute_length = 3.0;
    m.setups[0].operations.clear();
    let floor = floor_face(&s);
    let mut levels = passes(21.0, 15.0);
    levels["stepdown"] = json!(3.0);
    add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "pocket2d", "faces": [floor], "passes": levels}));
    let r = run(&mut s, "cam.stock.to_body", json!({"setup": setup, "cell": CELL}));
    let (solid, ..) = body(&s, r["body"].as_str().unwrap());
    for z in [18.0, 21.0] {
        assert!(!inside(&solid, [20.0, 20.0, z]), "a skin at {z}: {r}");
    }
    let missed: Vec<_> = on_the_real_stock().into_iter().filter(|p| !inside(&solid, *p)).collect();
    assert!(missed.is_empty(), "{missed:?}");
    assert!(r["oversize"].as_f64().unwrap() < 2.0, "{r}");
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
    assert_eq!(name, "In-process stock after OP20");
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

/// A casting's rounded sides leave columns that touch only at a corner, and cuts to one height that
/// differ in a last digit: "mesh repair could not close the mesh" at nearly any cell (Bill,
/// 2026-12-24).
#[test]
fn a_rounded_casting_is_a_solid_body_that_holds_the_real_stock_and_little_more() {
    let (mut s, _) = plate();
    run(&mut s, "solid.box", json!({"length": 26, "width": 16, "height": 8, "corner": [0, 0, 0], "operation": "new", "body_name": "Casting"}));
    let lumps = [([8.0, 7.0, 6.0], 7.0), ([18.0, 0.0, 5.0], 5.0)];
    for (center, radius) in lumps {
        run(&mut s, "solid.sphere", json!({"center": center, "radius": radius, "operation": "join", "targets": ["Casting"]}));
    }
    let stock = json!({"kind": "body", "body": "Casting"});
    let setup = run(&mut s, "cam.setup.create", json!({"op_number": 20, "part_bodies": ["Part"], "stock": stock}))["setup"].as_str().unwrap().to_string();
    // The coarser cell grows the stock past the 5 mm a body is measured exactly within.
    for cell in [1.5, 2.0] {
        let r = run(&mut s, "cam.stock.to_body", json!({"setup": setup, "cell": cell}));
        let (solid, lo, hi) = body(&s, r["body"].as_str().unwrap());
        let slack = r["oversize"].as_f64().unwrap() + 0.01;
        for (c, radius) in lumps {
            for k in 0..75 {
                // Upper half: directions through a grid of points.
                let n = [f64::from(k % 5) - 2.0, f64::from(k / 5 % 5) - 2.0, f64::from(k / 25) + 0.5];
                let r = (radius - 1e-3) / (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
                let p = [c[0] + n[0] * r, c[1] + n[1] * r, c[2] + n[2] * r];
                assert!(inside(&solid, p), "cell {cell}: {p:?} on the casting is off the solid");
            }
        }
        let (min, max) = ([0.0, -5.0, -1.0], [26.0, 16.0, 13.0]);
        for k in 0..3 {
            assert!(lo[k] <= min[k] && lo[k] >= min[k] - slack && hi[k] >= max[k] && hi[k] <= max[k] + slack, "cell {cell}: {lo:?} {hi:?}");
        }
        // Clear of the lumps, off the top and under the bottom.
        for z in [8.0 + slack, -1.0 - slack] {
            assert!(!inside(&solid, [25.0, 15.0, z]), "cell {cell}: material at z {z}");
        }
    }
}

#[test]
fn a_stock_that_cannot_be_made_is_refused_and_changes_nothing() {
    let (mut s, setup, op) = pocketed();
    assert!(refused(&mut s, json!({"setup": setup, "cell": 0.005})).contains("at least 0.01"));
    assert!(refused(&mut s, json!({"setup": "nope"})).contains("no setup"));
    assert!(refused(&mut s, json!({"setup": setup, "operation": "nope"})).contains("no operation"));
    // 0.01 mm over the 64 × 44 mm stock is 28 M columns, past the simulation's grid.
    let e = refused(&mut s, json!({"setup": setup, "operation": op, "cell": 0.01}));
    assert!(e.contains("column") || e.contains("grid"), "{e}");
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

#[test]
fn a_tight_fit_that_cannot_be_made_gives_way_to_the_wider_one() {
    let (mut s, setup, op) = pocketed();
    let p = super::plan(&mut s, &setup, Some(&op)).unwrap();
    let real = super::real_stock(&p, CELL, &|| false).unwrap();
    let held = super::simulate_as(&p, super::StockModel::Conservative, CELL, 0.0, true, &|| false).unwrap();
    let tried = std::cell::RefCell::new(Vec::new());
    // The first room's mesh has a hole in it, so no solid comes of it.
    let make = |room: f64| {
        let (mut mesh, grow, fit) = super::stock_mesh(&p, &held, CELL, room, &|| false)?;
        if tried.borrow().is_empty() {
            mesh.triangles.pop();
        }
        tried.borrow_mut().push(room);
        Ok((mesh, grow, fit))
    };
    let f = super::fitted(CELL, &real, &make, &|| false, &mut |_| ()).unwrap();
    assert_eq!(*tried.borrow(), super::ROOMS.map(|r| r * CELL));
    assert!((f.fit - 2.0 * CELL).abs() < 1e-12 && f.faces > 6 && f.off > 0.0, "{} {} {}", f.fit, f.faces, f.off);
    // When no room works the reason is given, and a stop asks for no second room.
    let tries = std::cell::Cell::new(0);
    let never = |_: f64| {
        tries.set(tries.get() + 1);
        Err(super::bad(super::CMD, format!("reason {}", tries.get())))
    };
    let why = |stop: bool| super::fitted(CELL, &real, &never, &|| stop, &mut |_| ()).err().unwrap().to_string();
    assert!(why(false).contains("reason 2"));
    assert!(why(true).contains("reason 3") && tries.get() == 3);
}
