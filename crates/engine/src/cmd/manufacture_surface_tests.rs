//! 3D toolpaths made from an operation: the design's exact faces read into the toolpath's frame,
//! surface groups kept, every distance worked out by hand from the shape.

use serde_json::Value;
use solidcraft_derive::json;
use solidcraft_doc::manufacture::model::{FindingKind, MoveKind, MoveRole};
use solidcraft_geom::Seg2Geom as _;
use solidcraft_kernel::FaceSurface;

use super::*;
use crate::Session;
use crate::cmd::manufacture_toolpath::format_geometry_ref;

fn run(s: &mut Session, id: &str, params: Value) -> Value {
    s.execute(id, &params).unwrap_or_else(|e| panic!("{id} {params}: {e}"))
}

/// A 10 mm flat end mill, in the CAM model's JSON.
fn end_mill() -> Value {
    json!({
        "id": "T1", "number": 1, "length_offset": 1, "diameter_offset": 1,
        "kind": "flat_end_mill", "description": "10 mm 3 flute", "vendor": null, "product_id": null,
        "diameter": 10.0, "corner_radius": 0.0, "tip_angle": null, "flute_length": 22.0,
        "shoulder_length": 25.0, "body_length": 40.0, "overall_length": 75.0, "shaft_diameter": 10.0,
        "flutes": 3, "thread_pitch": null, "material": "carbide", "coolant": "flood", "holder": null,
        "presets": []
    })
}

/// A 40 x 40 x 10 plate from the origin up with a 10 x 10 boss 10 high on its middle
/// (15..25, 15..25, 10..20). One setup with stock 2 mm round it and 1 mm on top.
fn boss() -> (Session, String) {
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 40, "width": 40, "height": 10, "corner": [0, 0, 0], "operation": "new", "body_name": "Part"}));
    run(&mut s, "solid.box", json!({"length": 10, "width": 10, "height": 10, "corner": [15, 15, 10], "operation": "join", "targets": ["Part"]}));
    run(&mut s, "cam.tools.add", json!({"tools": [end_mill()]}));
    let setup =
        run(&mut s, "cam.setup.create", json!({"op_number": 10, "part_bodies": ["Part"], "stock_around": {"side": 2.0, "top": 1.0, "bottom": 0.0}}))
            ["setup"]
            .as_str()
            .unwrap()
            .to_string();
    (s, setup)
}

/// The same part with the boss a body of its own, standing on the plate.
fn boss_on_its_own() -> (Session, String) {
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 40, "width": 40, "height": 10, "corner": [0, 0, 0], "operation": "new", "body_name": "Part"}));
    run(&mut s, "solid.box", json!({"length": 10, "width": 10, "height": 10, "corner": [15, 15, 10], "operation": "new", "body_name": "Boss"}));
    run(&mut s, "cam.tools.add", json!({"tools": [end_mill()]}));
    let around = json!({"op_number": 10, "part_bodies": ["Part", "Boss"], "stock_around": {"side": 2.0, "top": 1.0, "bottom": 0.0}});
    let setup = run(&mut s, "cam.setup.create", around)["setup"].as_str().unwrap().to_string();
    (s, setup)
}

/// The boss's top and four sides.
fn boss_faces(s: &Session) -> Vec<String> {
    let st = s.world_state().unwrap();
    let b = st.body("Part").unwrap();
    let names = solidcraft_doc::naming::face_names(b);
    let on_boss = |f: &FaceSurface| match f {
        FaceSurface::Plane { normal, point } => {
            (normal.z.abs() > 0.99 && (point.z - 20.0).abs() < 1e-9)
                || (normal.x.abs() > 0.99 && ((point.x - 15.0).abs() < 1e-9 || (point.x - 25.0).abs() < 1e-9))
                || (normal.y.abs() > 0.99 && ((point.y - 15.0).abs() < 1e-9 || (point.y - 25.0).abs() < 1e-9))
        }
        _ => false,
    };
    let faces: Vec<String> = (0..names.len())
        .filter(|i| solidcraft_kernel::face_surface(&b.body, *i).is_some_and(|f| on_boss(&f)))
        .map(|i| format_geometry_ref("Part", &names[i]))
        .collect();
    assert_eq!(faces.len(), 5, "the boss has a top and four sides");
    faces
}

fn adaptive(surfaces: Value) -> Value {
    json!({"kind": "three_axis", "strategy": "adaptive3d", "faces": [], "optimal_load": 2.0, "tolerance": 0.1,
           "surfaces": surfaces,
           "passes": {"top": 21.0, "bottom": 11.0, "stepdown": 2.5, "stepover": 4.0, "radial_stock_to_leave": 0.0,
                      "axial_stock_to_leave": 0.0, "clearance_height": 36.0, "retract_height": 26.0, "ramp_angle": null, "lead_radius": 0.0}})
}

fn add_op(s: &mut Session, setup: &str, kind: Value) -> String {
    run(
        s,
        "cam.operation.create",
        json!({"setup": setup, "tool": "T1", "kind": kind, "spindle_rpm": 8000.0, "cutting_feed": 1000.0, "plunge_feed": 300.0}),
    )["operation"]
        .as_str()
        .unwrap()
        .to_string()
}

/// A place named as having no pass near enough, or none the tool can make.
fn is_gap(f: &solidcraft_doc::manufacture::model::Finding) -> bool {
    matches!(&f.kind, FindingKind::Unreached)
        || matches!(&f.kind, FindingKind::LeftUncut { why, .. } if why == solidcraft_cam_surface::steep::GAP_LEFT)
}

fn made(s: &Session, op_id: &str) -> Result<Option<(Toolpath, Vec<String>)>, String> {
    let st = s.world_state().unwrap();
    let mfg = &s.doc.manufacture;
    let (si, oi) = mfg.find_operation(op_id).unwrap();
    let setup = &mfg.setups[si];
    let op = &setup.operations[oi];
    let tool = mfg.tool(&op.tool).unwrap();
    generate_3d(&st, &mfg.setups, setup, op, tool, None, Stop::NEVER)
}

/// Why the operation cut nothing: it has a toolpath with no moves and one red line.
fn refused(s: &Session, op_id: &str) -> String {
    let (t, _) = made(s, op_id).unwrap().unwrap();
    assert!(t.moves.is_empty() && t.findings.len() == 1, "{:?}", t.findings);
    let FindingKind::NotMade { why, .. } = &t.findings[0].kind else { panic!("{:?}", t.findings) };
    why.clone()
}

/// Fixtures read once the passes are made, with a stop asked for at that read when `ask` is set.
struct StopAtFixtures {
    ask: bool,
    flag: std::sync::atomic::AtomicBool,
}

impl solidcraft_cam_toolpath::fixtures::Fixtures for StopAtFixtures {
    fn section(&self, _: f64, _: f64, _: f64) -> Result<Vec<(String, Region2)>, String> {
        self.flag.store(self.ask, std::sync::atomic::Ordering::Relaxed);
        Ok(Vec::new())
    }
    fn top(&self) -> Option<f64> {
        // Halfway up the boss: a fixture whose top is under every pass is not read at all.
        Some(15.0)
    }
    fn unchecked(&self) -> Vec<(String, String)> {
        Vec::new()
    }
    fn names(&self) -> Vec<String> {
        vec!["vise".to_string()]
    }
}

/// George, 2026-12-24: "When I added a machine to the setup, the spindle straight up collides and
/// doesn't even show that it's colliding. ... So the machine needs to be part of the generation as
/// well." A short tool in a holder 3 high: with a machine picked its spindle, 9 over the tip, would
/// come 1 into the stock at the lowest level.
#[test]
fn a_machine_in_the_setup_keeps_its_spindle_off_the_stock() {
    use solidcraft_doc::manufacture::model::{Holder, HolderSegment};
    let (mut s, setup) = boss();
    let id = add_op(&mut s, &setup, adaptive(json!([])));
    let segment = HolderSegment { height: 3.0, lower_diameter: 6.0, upper_diameter: 6.0 };
    let holder = Holder { description: "stub".into(), product_id: None, segments: vec![segment] };
    let change = |s: &mut Session, machine: Option<&str>, stick_out: f64, holder: Option<Holder>| {
        let m = std::sync::Arc::make_mut(&mut s.doc_mut().manufacture);
        m.setups.iter_mut().find(|x| x.id == setup).unwrap().machine = machine.map(str::to_string);
        let tool = m.tools.iter_mut().find(|t| t.id == "T1").unwrap();
        (tool.body_length, tool.holder) = (stick_out, holder);
    };
    let machine = solidcraft_cam_kinematics::vf_2ss();
    let name = machine.id.clone();
    let mut unread = machine.clone();
    unread.id = "bare".into();
    unread.models.clear();
    std::sync::Arc::make_mut(&mut s.doc_mut().manufacture).machines.extend([machine, unread]);
    let make = |s: &Session| {
        let m = &s.doc.manufacture;
        let (si, oi) = m.find_operation(&id).unwrap();
        let (setup, op) = (&m.setups[si], &m.setups[si].operations[oi]);
        let st = s.world_state().unwrap();
        let machine = machine_of(m, setup);
        generate_3d_with(&st, &m.setups, setup, op, m.tool("T1").unwrap(), None, None, None, None, machine, Stop::NEVER).unwrap().unwrap().0
    };
    let lowest = |t: &Toolpath| t.moves.iter().map(|m| m.to[2]).fold(f64::INFINITY, f64::min);
    let red = |t: &Toolpath, says: &str| t.findings.iter().any(|f| matches!(&f.kind, FindingKind::LeftUncut { why, .. } if why.starts_with(says)));
    let noted = |t: &Toolpath, says: &str| t.findings.iter().any(|f| matches!(&f.kind, FindingKind::Note { text, .. } if text.starts_with(says)));
    change(&mut s, None, 6.0, Some(holder.clone()));
    let none = make(&s);
    let before = super::super::manufacture_toolpath::key_of(&s, &id);
    assert!(lowest(&none) < 11.01 && !red(&none, "The spindle"), "{:?}", none.findings);
    change(&mut s, Some(&name), 6.0, Some(holder.clone()));
    let kept = make(&s);
    assert_ne!(super::super::manufacture_toolpath::key_of(&s, &id), before, "the toolpath is out of date with a machine picked");
    assert!(lowest(&kept) > 11.5, "the spindle goes into the stock at {}", lowest(&kept));
    assert!(red(&kept, "The spindle would hit the part"), "the boss is in its way: {:?}", kept.findings);
    // Long enough, the same moves as with no machine, and nothing said.
    change(&mut s, Some(&name), 60.0, Some(holder.clone()));
    let long = make(&s);
    assert_eq!(long.moves, none.moves);
    assert!(!long.findings.iter().any(|f| format!("{:?}", f.kind).contains("spindle")), "{:?}", long.findings);
    // What can't be told is said.
    change(&mut s, Some(&name), 6.0, None);
    assert!(red(&make(&s), "The spindle was not checked: the tool has no holder"));
    change(&mut s, Some("bare"), 6.0, Some(holder));
    let bare = make(&s);
    assert!(noted(&bare, "The spindle was not checked: the ") && !red(&bare, "The spindle"), "{:?}", bare.findings);
}

/// George, 2026-12-24: "this stock box is shrink wrapped to the part, and it's still going all the way
/// around even though there's zero stock to cut there." A block the size of its stock with a small
/// step at each corner: the first toolpath, rest on, stays by the corners.
#[test]
fn a_first_adaptive_in_a_box_close_to_the_part_cuts_only_where_stock_is() {
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 80, "width": 60, "height": 20, "corner": [0, 0, 0], "operation": "new", "body_name": "Part"}));
    for (x, y) in [(0, 0), (76, 0), (0, 56), (76, 56)] {
        run(&mut s, "solid.box", json!({"length": 4, "width": 4, "height": 10, "corner": [x, y, 10], "operation": "cut", "targets": ["Part"]}));
    }
    run(&mut s, "cam.tools.add", json!({"tools": [end_mill()]}));
    let around = json!({"op_number": 10, "part_bodies": ["Part"], "stock_around": {"side": 0.0, "top": 0.0, "bottom": 0.0}});
    let setup = run(&mut s, "cam.setup.create", around)["setup"].as_str().unwrap().to_string();
    let mut kind = adaptive(json!([]));
    (kind["rest"], kind["passes"]["top"], kind["passes"]["stepdown"]) = (json!(true), json!(20.0), json!(3.0));
    kind["passes"]["bottom"] = json!(10.0);
    let id = add_op(&mut s, &setup, kind);
    let (path, _) = made(&s, &id).unwrap().unwrap();
    for (x, y) in [(0.0, 0.0), (80.0, 0.0), (0.0, 60.0), (80.0, 60.0)] {
        // The floor is left twice the tolerance high.
        let near = |p: &[f64; 3]| p[2] < 10.3 && (p[0] - x).hypot(p[1] - y) < 7.0;
        assert!(path.moves.iter().any(|m| near(&m.to)), "the corner at {x}, {y} is not cut: {:?}", path.findings);
    }
    // Four levels of the block's outline alone are 1,120: without the box to read, 1,457 was cut.
    let cut = cut_length(&path);
    assert!(cut < 1000.0, "{cut:.0} of cutting for four corners of 4 x 4");
}

/// A lump on a casting whose outline the kernel would not grow a round further was left standing at
/// one level, 2 sq in of it, and the next level fed through it at twice the stepdown with flutes
/// shorter than that (Simone, 2026-12-24). Judged by a height map of the casting, never by what
/// the toolpath says of itself.
#[test]
fn no_level_cuts_deeper_than_its_stepdown_on_a_casting_with_high_lumps() {
    const IN: f64 = 25.4;
    let lumps = [([2.0, 1.5, 0.7], 1.0), ([5.5, 3.0, 0.6], 1.3), ([4.0, 0.0, 0.5], 0.6), ([7.8, 1.0, 0.4], 0.8), ([0.5, 4.5, 0.5], 0.9)];
    let mut s = Session::default();
    let boxed = |s: &mut Session, name: &str, size: [f64; 3], at: [f64; 3]| {
        let [l, w, h] = size.map(|v| v * IN);
        run(s, "solid.box", json!({"length": l, "width": w, "height": h, "corner": at.map(|v| v * IN), "operation": "new", "body_name": name}));
    };
    boxed(&mut s, "Part", [8.0, 5.0, 1.0], [0.0; 3]);
    run(
        &mut s,
        "solid.box",
        json!({"length": 4.0 * IN, "width": 2.0 * IN, "height": IN, "corner": [2.0 * IN, 1.5 * IN, 0.5 * IN], "operation": "cut", "targets": ["Part"]}),
    );
    boxed(&mut s, "Casting", [8.4, 5.4, 1.4], [-0.2; 3]);
    for (c, r) in lumps {
        run(&mut s, "solid.sphere", json!({"center": c.map(|v| v * IN), "radius": r * IN, "operation": "join", "targets": ["Casting"]}));
    }
    let mut tool = end_mill();
    for (k, v) in
        [("diameter", 0.5), ("shaft_diameter", 0.5), ("flute_length", 0.25), ("shoulder_length", 0.25), ("body_length", 2.0), ("overall_length", 3.0)]
    {
        tool[k] = json!(v * IN);
    }
    run(&mut s, "cam.tools.add", json!({"tools": [tool]}));
    let stock = json!({"op_number": 10, "part_bodies": ["Part"], "stock": {"kind": "body", "body": "Casting"}});
    let setup = run(&mut s, "cam.setup.create", stock)["setup"].as_str().unwrap().to_string();
    let mut kind = adaptive(json!([]));
    kind["optimal_load"] = json!(0.1 * IN);
    for (k, v) in [
        ("top", 2.0),
        ("bottom", 1.2),
        ("stepdown", 0.2),
        ("stepover", 0.1),
        ("radial_stock_to_leave", 0.02),
        ("clearance_height", 3.0),
        ("retract_height", 2.5),
    ] {
        kind["passes"][k] = json!(v * IN);
    }
    let id = add_op(&mut s, &setup, kind);
    run(&mut s, "cam.operation.generate", json!({"operation": id}));
    let path: Toolpath = serde_json::from_value(run(&mut s, "cam.toolpath", json!({"operation": id}))["toolpath"].clone()).unwrap();
    // The casting's top over each square millimeter.
    let (nx, ny) = (214_usize, 138_usize);
    let centre = |i: usize, j: usize| (i as f64 + 0.5 - 0.2 * IN, j as f64 + 0.5 - 0.2 * IN);
    let mut top: Vec<f64> = (0..nx * ny)
        .map(|k| {
            let (x, y) = centre(k % nx, k / nx);
            let over = |&([a, b, c], r): &([f64; 3], f64)| {
                let up = (r * IN).powi(2) - (x - a * IN).powi(2) - (y - b * IN).powi(2);
                if up > 0.0 { c * IN + up.sqrt() } else { f64::NEG_INFINITY }
            };
            lumps.iter().map(over).fold(1.2 * IN, f64::max)
        })
        .collect();
    let (mut at, mut deepest) = (path.moves[0].to, (0.0, [0.0; 3]));
    let radius = 0.25 * IN;
    for m in path.moves.iter().filter(|m| !matches!(m.kind, MoveKind::Section { .. })) {
        let points: Vec<[f64; 3]> = match &m.kind {
            MoveKind::Arc { center, ccw, .. } => {
                let r = (at[0] - center[0]).hypot(at[1] - center[1]);
                let from = (at[1] - center[1]).atan2(at[0] - center[0]);
                let by = (m.to[1] - center[1]).atan2(m.to[0] - center[0]) - from;
                let turn = std::f64::consts::TAU;
                let by = if *ccw { by.rem_euclid(turn) } else { -(-by).rem_euclid(turn) };
                let by = if by.abs() < 1e-9 { turn } else { by };
                let n = (r * by.abs()).ceil().max(1.0) as usize;
                let on = |k: usize| k as f64 / n as f64;
                (1..=n)
                    .map(|k| {
                        let (sin, cos) = (from + by * on(k)).sin_cos();
                        [center[0] + r * cos, center[1] + r * sin, at[2] + (m.to[2] - at[2]) * on(k)]
                    })
                    .collect()
            }
            _ => {
                let n = (0..3).map(|k| (m.to[k] - at[k]).powi(2)).sum::<f64>().sqrt().ceil().max(1.0) as usize;
                (1..=n).map(|k| std::array::from_fn(|c| at[c] + (m.to[c] - at[c]) * k as f64 / n as f64)).collect()
            }
        };
        for p in points {
            let near = |v: f64, n: usize| {
                let mid = v + 0.2 * IN;
                ((mid - radius).floor().max(0.0) as usize)..((mid + radius).ceil().clamp(0.0, n as f64) as usize)
            };
            for j in near(p[1], ny) {
                for i in near(p[0], nx) {
                    let (x, y) = centre(i, j);
                    let cell = &mut top[j * nx + i];
                    if (x - p[0]).hypot(y - p[1]) < radius && *cell > p[2] {
                        if *cell - p[2] > deepest.0 {
                            deepest = (*cell - p[2], p);
                        }
                        *cell = p[2];
                    }
                }
            }
        }
        at = m.to;
    }
    assert!(deepest.0 < (0.2 + 0.01) * IN, "{:.3} in deep at {:?}", deepest.0 / IN, deepest.1.map(|v| v / IN));
    assert!(!path.findings.iter().any(|f| matches!(f.kind, FindingKind::Unreached)), "{:?}", path.findings);
    // The high lump is cut away, not only kept off.
    let (i, j) = ((5.7 * IN) as usize, (3.2 * IN) as usize);
    assert!(top[j * nx + i] < 1.2 * IN + 0.2, "the lump still stands to {:.3} in", top[j * nx + i] / IN);
}

/// A stop is never answered with a toolpath, a finished one or an empty one saying why, also where
/// nothing looks at it after it is set (2.5D did, 2026-12-23: a boolean stopped halfway came back as
/// "No toolpath made").
#[test]
fn a_stop_in_a_3d_toolpath_is_an_error_not_a_finished_toolpath() {
    let (mut s, setup) = boss();
    let mut contour = steep_shallow();
    contour["strategy"] = json!("contour3d");
    let ops = [add_op(&mut s, &setup, steep_shallow()), add_op(&mut s, &setup, contour)];
    let st = s.world_state().unwrap();
    let mfg = &s.doc.manufacture;
    for op_id in &ops {
        let (si, oi) = mfg.find_operation(op_id).unwrap();
        let (setup, op) = (&mfg.setups[si], &mfg.setups[si].operations[oi]);
        let make = |ask: bool| {
            let f = StopAtFixtures { ask, flag: std::sync::atomic::AtomicBool::new(false) };
            let got = generate_3d_with(&st, &mfg.setups, setup, op, mfg.tool(&op.tool).unwrap(), None, None, Some(&f), None, None, Stop::on(&f.flag));
            (got, f.flag.load(std::sync::atomic::Ordering::Relaxed))
        };
        let (whole, _) = make(false);
        assert!(whole.unwrap().is_some_and(|(t, _)| !t.moves.is_empty()), "{op_id}: a toolpath with no stop");
        let (stopped, asked) = make(true);
        assert!(asked, "{op_id}: the fixtures were read");
        assert_eq!(stopped.unwrap_err(), solidcraft_cam_surface::SurfaceError::Cancelled.to_string(), "{op_id}");
    }
}

/// How far the tool centre at `p` is from the boss's square seen from above.
fn off_boss(p: [f64; 3]) -> f64 {
    let dx = (15.0 - p[0]).max(p[0] - 25.0).max(0.0);
    let dy = (15.0 - p[1]).max(p[1] - 25.0).max(0.0);
    dx.hypot(dy)
}

/// Every cutting move's ends, at or below the boss's top, stand at least `need` off it.
fn cuts_stay_off(t: &Toolpath, need: f64) -> usize {
    let mut n = 0;
    for m in &t.moves {
        if matches!(m.kind, MoveKind::Rapid | MoveKind::Section { .. }) || m.to[2] > 20.0 {
            continue;
        }
        n += 1;
        let d = off_boss(m.to);
        assert!(d >= need - 1e-6, "{:?} at {:?} is {d} off the boss, inside {need}", m.kind, m.to);
        assert!(m.to[2] >= 11.0 - 1e-9, "below the bottom: {:?}", m.to);
    }
    n
}

#[test]
fn adaptive_roughing_round_a_boss_clears_every_level_and_stays_a_radius_off() {
    let (mut s, setup) = boss();
    let op = add_op(&mut s, &setup, adaptive(json!([])));
    let (t, used) = made(&s, &op).unwrap().expect("a 3D strategy");
    assert_eq!(used, vec!["Part".to_string()]);
    assert!(cuts_stay_off(&t, 5.0) > 0, "it cuts");
    for z in [18.5, 16.0, 13.5, 11.0] {
        assert!(t.moves.iter().any(|m| !matches!(m.kind, MoveKind::Rapid) && (m.to[2] - z).abs() < 1e-9), "nothing cut at {z}");
    }
    assert!(t.findings.iter().all(|f| !matches!(f.kind, FindingKind::Unreached)), "{:?}", t.findings);
}

/// A radius to leave where the boss stands on the plate and is drawn sharp: no cut goes into it, and it
/// is stepped up from the floor with nothing more than a small ridge left on it. The radius is what
/// stands in the stock left on wall and floor, and a boss drawn as a body of its own has it too.
#[test]
fn adaptive_leaves_the_radius_asked_for_at_the_foot_of_a_sharp_wall() {
    for (two, left) in [(false, 0.0), (true, 0.0), (false, 0.5)] {
        the_radius_is_left(two, left);
    }
}

fn the_radius_is_left(two: bool, left: f64) {
    let radius = 3.0;
    let (mut s, setup) = if two { boss_on_its_own() } else { boss() };
    let with = |r: Option<f64>| {
        let mut op = adaptive(json!([]));
        op["passes"]["bottom"] = json!(10.0);
        op["corner_to_leave"] = json!(r);
        op["passes"]["radial_stock_to_leave"] = json!(left);
        op["passes"]["axial_stock_to_leave"] = json!(left);
        op
    };
    // How far the wall stands out `h` over the floor.
    let foot = |h: f64| if h < radius { radius - (radius * radius - (radius - h) * (radius - h)).max(0.0).sqrt() } else { 0.0 };
    let cuts = |t: &Toolpath| -> Vec<[f64; 3]> {
        t.moves.iter().filter(|m| !matches!(m.kind, MoveKind::Rapid | MoveKind::Section { .. }) && m.to[2] <= 20.0).map(|m| m.to).collect()
    };
    let op = add_op(&mut s, &setup, with(None));
    let (plain, _) = made(&s, &op).unwrap().expect("a 3D strategy");
    let nearest = |c: &[[f64; 3]], z: f64| c.iter().filter(|p| (p[2] - z).abs() < 0.2).map(|p| off_boss(*p)).fold(f64::INFINITY, f64::min);
    assert!(nearest(&cuts(&plain), 10.0 + left) < 5.3 + left, "without one the floor is cut up to the wall");
    let op = add_op(&mut s, &setup, with(Some(radius)));
    let (t, _) = made(&s, &op).unwrap().expect("a 3D strategy");
    let c = cuts(&t);
    for p in &c {
        let need = 5.0 + left + foot((p[2] - 10.0 - left).max(0.0));
        assert!(off_boss(*p) >= need - 0.05, "{p:?} is {} off the boss, inside {need}", off_boss(*p));
    }
    // At each height it was cut, up to the radius's own size, no further off than the next step up.
    let mut heights: Vec<f64> = c.iter().map(|p| p[2] - 10.0 - left).filter(|h| *h < radius).collect();
    heights.sort_by(f64::total_cmp);
    heights.dedup_by(|a, b| (*a - *b).abs() < 0.02);
    heights.retain(|h| nearest(&c, 10.0 + left + h) < 5.0 + left + foot(*h) + 0.3);
    println!("stepped up at {heights:?}");
    assert!(heights.len() >= 4, "{heights:?}");
    assert!(heights.windows(2).all(|w| foot(w[0]) - foot(w[1]) < 1.6), "{heights:?}");
    assert!(t.findings.iter().all(|f| !matches!(&f.kind, FindingKind::Note { text, .. } if text.contains("corner radius"))), "{:?}", t.findings);
}

#[test]
fn an_avoided_boss_is_kept_its_clearance_further_off() {
    let (mut s, setup) = boss();
    let faces = boss_faces(&s);
    let op = add_op(&mut s, &setup, adaptive(json!([{"faces": faces, "role": {"role": "avoid", "clearance": 2.0}}])));
    let (t, _) = made(&s, &op).unwrap().expect("a 3D strategy");
    assert!(cuts_stay_off(&t, 7.0) > 0, "it cuts");
}

#[test]
fn strategies_not_built_yet_give_an_empty_toolpath_that_says_so_and_2d_ones_are_left_to_the_toolpath_command() {
    let (mut s, setup) = boss();
    let scallop = add_op(
        &mut s,
        &setup,
        json!({"kind": "three_axis", "strategy": "scallop3d", "faces": [],
               "passes": {"top": 21.0, "bottom": 11.0, "stepdown": 2.5, "stepover": 1.0, "radial_stock_to_leave": 0.0,
                          "axial_stock_to_leave": 0.0, "clearance_height": 36.0, "retract_height": 26.0, "ramp_angle": null, "lead_radius": 0.0}}),
    );
    // Generate never refuses (George, 2026-12-08): no moves, and a red finding that says why.
    assert!(refused(&s, &scallop).contains("not built yet"));
    let face = add_op(
        &mut s,
        &setup,
        json!({"kind": "three_axis", "strategy": "face",
               "passes": {"top": 21.0, "bottom": 20.0, "stepdown": 1.0, "stepover": 4.0, "radial_stock_to_leave": 0.0,
                          "axial_stock_to_leave": 0.0, "clearance_height": 36.0, "retract_height": 26.0, "ramp_angle": null, "lead_radius": 0.0}}),
    );
    assert!(made(&s, &face).unwrap().is_none());
}

/// Faces picked to machine are machined alone (Paul's look-alike, 2026-12-19: a 3D
/// Contour on the countersinks' cones contoured the whole part): the boundary is their outline,
/// a tool width (Adaptive's room) round it.
#[test]
fn picked_faces_bound_the_toolpath_to_their_outline() {
    let (mut s, setup) = boss();
    let faces = boss_faces(&s);
    let mut op = adaptive(json!([]));
    op["faces"] = json!(faces);
    let op = add_op(&mut s, &setup, op);
    let (t, _) = made(&s, &op).unwrap().expect("a 3D strategy");
    assert!(cuts_stay_off(&t, 5.0) > 0, "it cuts");
    for m in t.moves.iter().filter(|m| !matches!(m.kind, MoveKind::Rapid | MoveKind::Section { .. })) {
        // The boss's outline grown by the tool's width, and the outline fit's slack.
        assert!(off_boss(m.to) <= 10.0 + 0.5, "{:?} at {:?} is outside the picked boss's outline", m.kind, m.to);
    }
    assert!(t.findings.iter().all(|f| !matches!(&f.kind, FindingKind::Note { text, .. } if text.contains("whole part"))), "{:?}", t.findings);
}

/// 3D Contour on picked faces: the picked boss's sides are contoured, a second boss beside it
/// is not (it is without the pick), and the tool still never comes nearer the second boss than
/// its radius.
#[test]
fn contour3d_on_picked_faces_contours_only_them() {
    let (mut s, setup) = boss();
    // A small boss in a corner: 2..8 square, up to 16.
    run(&mut s, "solid.box", json!({"length": 6, "width": 6, "height": 6, "corner": [2, 2, 10], "operation": "join", "targets": ["Part"]}));
    let faces = boss_faces(&s);
    let off_small = |p: [f64; 3]| {
        let dx = (2.0 - p[0]).max(p[0] - 8.0).max(0.0);
        let dy = (2.0 - p[1]).max(p[1] - 8.0).max(0.0);
        dx.hypot(dy)
    };
    let tol = 0.0004 * 25.4;
    let mut kind = steep_shallow();
    kind["strategy"] = json!("contour3d");
    let all = add_op(&mut s, &setup, kind.clone());
    let (whole, _) = made(&s, &all).unwrap().expect("a 3D strategy");
    let cutting = |t: &Toolpath| -> Vec<[f64; 3]> {
        t.moves.iter().filter(|m| matches!(m.kind, MoveKind::Linear | MoveKind::Arc { .. })).map(|m| m.to).collect()
    };
    assert!(cutting(&whole).iter().any(|p| off_small(*p) <= 5.0 + tol + 1e-6 && p[2] < 16.0), "without a pick the small boss is contoured too");
    kind["faces"] = json!(faces);
    let picked = add_op(&mut s, &setup, kind);
    let (t, _) = made(&s, &picked).unwrap().expect("a 3D strategy");
    let cuts = cutting(&t);
    assert!(cuts.len() > 8, "only {} contour moves", cuts.len());
    for p in &cuts {
        let d = off_boss(*p);
        assert!(d >= 5.0 - 1e-6 && d <= 5.0 + tol + 1e-6, "{p:?} is {d} off the picked boss: only its sides are contoured");
        // Over the small boss's top (16) the tool may pass over its edge.
        assert!(p[2] >= 16.0 - 1e-6 || off_small(*p) >= 5.0 - 1e-6, "{p:?} is inside the small boss's radius");
    }
    assert!(t.findings.iter().all(|f| !matches!(&f.kind, FindingKind::Note { text, .. } if text.contains("whole part"))), "{:?}", t.findings);
}

/// Flow (George, 2026-12-22) on the boss's top: straight passes on that face alone, the tip on
/// it; with no face picked it says to pick some.
#[test]
fn flow_follows_the_picked_face_and_nothing_else() {
    let (mut s, setup) = boss();
    let faces = boss_faces(&s);
    let top: Vec<String> = {
        let st = s.world_state().unwrap();
        faces
            .into_iter()
            .filter(|f| {
                let (b, i) = locate(&st, &["Part".to_string()], f, RefKind::Face).unwrap();
                matches!(solidcraft_kernel::face_surface(&b.body, i), Some(FaceSurface::Plane { normal, .. }) if normal.z.abs() > 0.99)
            })
            .collect()
    };
    assert_eq!(top.len(), 1);
    let passes = json!({"top": 21.0, "bottom": 11.0, "stepdown": 1.0, "stepover": 1.0, "radial_stock_to_leave": 0.0, "axial_stock_to_leave": 0.0,
                        "clearance_height": 36.0, "retract_height": 26.0, "ramp_angle": null, "lead_radius": 0.0});
    let kind = |faces: &[String], along: &str| json!({"kind": "three_axis", "strategy": "flow3d", "faces": faces, "tolerance": 0.01, "along": along, "direction": "both", "passes": passes.clone()});
    for along in ["u", "v"] {
        let op = add_op(&mut s, &setup, kind(&top, along));
        let (t, _) = made(&s, &op).unwrap().expect("a 3D strategy");
        let cuts: Vec<[f64; 3]> = t.moves.iter().filter(|m| matches!(m.kind, MoveKind::Linear | MoveKind::Arc { .. })).map(|m| m.to).collect();
        assert!(cuts.len() >= 11, "{along}: {} cutting moves", cuts.len());
        let low = cuts.iter().map(|p| p[2]).fold(f64::INFINITY, f64::min);
        assert!((20.0 - 1e-9..20.0 + 0.011).contains(&low), "{along}: the tip runs on the picked top, not {low}");
        for p in &cuts {
            assert!(off_boss(*p) <= 5.0 + 0.02, "{along}: {p:?} left the picked face");
        }
    }
    let op = add_op(&mut s, &setup, kind(&[], "u"));
    let said = match made(&s, &op) {
        Err(why) => why,
        Ok(t) => format!("{:?}", t.map(|(t, _)| t.findings)),
    };
    assert!(said.contains("pick the faces for Flow to follow"), "{said}");
}

/// Picked faces in different surface groups are each cut at their own height, the lowest one too:
/// the boss's top at the operation's stock, and the plate 10 below it in a group that keeps 0.254
/// (Vera, 2026-12-23). The 4 mm tool is less than the drop between them.
#[test]
fn flow_and_blend_cut_a_picked_face_that_a_group_keeps_more_stock_on() {
    let (mut s, setup) = boss();
    let mut small = end_mill();
    for (k, v) in [("id", json!("T2")), ("number", json!(2)), ("diameter", json!(4.0)), ("shaft_diameter", json!(4.0))] {
        small[k] = v;
    }
    run(&mut s, "cam.tools.add", json!({"tools": [small]}));
    let level = |z: f64| -> String {
        let st = s.world_state().unwrap();
        let b = st.body("Part").unwrap();
        let names = solidcraft_doc::naming::face_names(b);
        let at = |i: &usize| matches!(solidcraft_kernel::face_surface(&b.body, *i), Some(FaceSurface::Plane { normal, point }) if normal.z.abs() > 0.99 && (point.z - z).abs() < 1e-9);
        format_geometry_ref("Part", &names[(0..names.len()).find(at).unwrap()])
    };
    let (top, plate) = (level(20.0), level(10.0));
    // The typed top is the boss's own: a group's stock on it still gets cut.
    let passes = json!({"top": 20.0, "bottom": 0.0, "stepdown": 1.0, "stepover": 1.0, "radial_stock_to_leave": 0.0, "axial_stock_to_leave": 0.0,
                        "clearance_height": 36.0, "retract_height": 26.0, "ramp_angle": null, "lead_radius": 0.0});
    let keep = |face: &String| json!([{"faces": [face], "role": {"role": "cut", "radial_stock_to_leave": 0.254, "axial_stock_to_leave": 0.254}}]);
    for strategy in ["flow3d", "blend3d"] {
        for (faces, more, at_z) in
            [([&top, &plate], &plate, [20.0, 10.254]), ([&plate, &top], &plate, [20.0, 10.254]), ([&plate, &top], &top, [20.254, 10.0])]
        {
            let kind = json!({"kind": "three_axis", "strategy": strategy, "faces": faces, "tolerance": 0.01, "direction": "both",
                              "surfaces": keep(more), "passes": passes.clone()});
            let op = run(
                &mut s,
                "cam.operation.create",
                json!({"setup": setup, "tool": "T2", "kind": kind, "spindle_rpm": 8000.0, "cutting_feed": 1000.0, "plunge_feed": 300.0}),
            )["operation"]
                .as_str()
                .unwrap()
                .to_string();
            let (t, _) = made(&s, &op).unwrap().expect("a 3D strategy");
            for z in at_z {
                let at = |m: &Move| (m.to[2] - z).abs() < 0.021;
                let cut: f64 = t
                    .moves
                    .windows(2)
                    .filter(|w| w[1].kind == MoveKind::Linear && at(&w[0]) && at(&w[1]))
                    .map(|w| (w[1].to[0] - w[0].to[0]).hypot(w[1].to[1] - w[0].to[1]))
                    .sum();
                assert!(cut > 80.0, "{strategy}, {faces:?}: only {cut} mm cut at {z}; {:?}", t.findings);
            }
        }
    }
}

/// Flow's and Blend's extension (George, 2026-12-25: "can we get tangential exetention in flow?"):
/// past the boss's top the passes go on level over the plate, keep off a clamp in their way by the
/// setup's clearance, and what they run into of a blank no roughing has been over is named.
fn passes_carried_on_keep_off_a_clamp_and_name_the_stock_they_run_into(strategy: &str) {
    let (mut s, setup) = boss();
    let top = {
        let st = s.world_state().unwrap();
        let b = st.body("Part").unwrap();
        let names = solidcraft_doc::naming::face_names(b);
        let at = |i: &usize| matches!(solidcraft_kernel::face_surface(&b.body, *i), Some(FaceSurface::Plane { normal, point }) if normal.z.abs() > 0.99 && (point.z - 20.0).abs() < 1e-9);
        format_geometry_ref("Part", &names[(0..names.len()).find(at).unwrap()])
    };
    let passes = json!({"top": 20.0, "bottom": 0.0, "stepdown": 1.0, "stepover": 1.0, "radial_stock_to_leave": 0.0, "axial_stock_to_leave": 0.0,
                        "clearance_height": 60.0, "retract_height": 50.0, "ramp_angle": null, "lead_radius": 0.0});
    let [far_out, near] = [20.0, 8.0].map(|extension| {
        let kind = json!({"kind": "three_axis", "strategy": strategy, "faces": [top], "extension": extension, "tolerance": 0.01, "direction": "both", "passes": passes});
        add_op(&mut s, &setup, kind)
    });
    let make = |s: &mut Session, op: &str| -> Toolpath {
        run(s, "cam.operation.generate", json!({"operation": op}));
        serde_json::from_value(run(s, "cam.toolpath", json!({"operation": op}))["toolpath"].clone()).unwrap()
    };
    let cuts =
        |t: &Toolpath| t.moves.iter().filter(|m| m.kind == MoveKind::Linear && (m.to[2] - 20.0).abs() < 0.03).map(|m| m.to).collect::<Vec<_>>();
    // The flat tool 10 across, 20 past every edge or the two ends, never down onto the plate.
    let t = make(&mut s, &far_out);
    let far = |t: &Toolpath, k: usize| cuts(t).iter().map(|p| (p[k] - 20.0).abs()).fold(0.0, f64::max);
    assert!(far(&t, 0).max(far(&t, 1)) > 24.9, "{strategy}: {} by {}", far(&t, 0), far(&t, 1));
    assert!(t.moves.iter().all(|m| m.to[2] > 19.97), "{strategy} went down past the edge");

    // Clamps 40 high on every side, 24 from the middle.
    for (i, (corner, size)) in
        [([44, -10, 0], [6, 60]), ([-10, -10, 0], [6, 60]), ([-4, 44, 0], [48, 6]), ([-4, -10, 0], [48, 6])].into_iter().enumerate()
    {
        run(
            &mut s,
            "solid.box",
            json!({"length": size[0], "width": size[1], "height": 40, "corner": corner, "operation": "new", "body_name": format!("Clamp {i}")}),
        );
    }
    let clamps: Vec<String> = (0..4).map(|i| format!("Clamp {i}")).collect();
    run(&mut s, "cam.setup.update", json!({"setup": setup, "fixture_bodies": clamps}));
    let t = make(&mut s, &far_out);
    let reach = cuts(&t).iter().map(|p| (p[0] - 20.0).abs().max((p[1] - 20.0).abs())).fold(0.0, f64::max);
    assert!(reach <= 24.0 - 5.0 && reach > 5.5, "{strategy}: {reach} from the middle; {:?}", t.findings);

    // The blank 12 over the part, and no roughing before: the first pass begins buried in it, and that is
    // said. (From past the blank's side it only takes the stepover off it at a time.)
    run(&mut s, "cam.setup.update", json!({"setup": setup, "fixture_bodies": [], "stock_around": {"side": 2.0, "top": 12.0, "bottom": 0.0}}));
    run(&mut s, "cam.operation.delete", json!({"operation": far_out}));
    let t = make(&mut s, &near);
    assert!(t.findings.iter().any(|f| format!("{:?}", f.kind).to_lowercase().contains("rough")), "{strategy}: {:?}", t.findings);
}

#[test]
fn flow_carried_on_past_a_face_keeps_off_a_clamp_and_names_uncut_stock() {
    passes_carried_on_keep_off_a_clamp_and_name_the_stock_they_run_into("flow3d");
}

#[test]
fn blend_carried_on_past_a_face_keeps_off_a_clamp_and_names_uncut_stock() {
    passes_carried_on_keep_off_a_clamp_and_name_the_stock_they_run_into("blend3d");
}

/// Blend between two curves reads the picked edges: from the boss top's low-X edge to its high-X
/// one, every pass runs straight along Y, the first on the start edge, the last on the end edge
/// and none more than the stepover (1 mm) from the next.
#[test]
fn blend_between_two_picked_edges_runs_from_one_to_the_other() {
    let (mut s, setup) = boss();
    let top = {
        let st = s.world_state().unwrap();
        let b = st.body("Part").unwrap();
        let names = solidcraft_doc::naming::face_names(b);
        let at = |i: &usize| matches!(solidcraft_kernel::face_surface(&b.body, *i), Some(FaceSurface::Plane { normal, point }) if normal.z.abs() > 0.99 && (point.z - 20.0).abs() < 1e-9);
        format_geometry_ref("Part", &names[(0..names.len()).find(at).unwrap()])
    };
    let edge = |x: f64| -> String {
        let st = s.world_state().unwrap();
        let b = st.body("Part").unwrap();
        let names = solidcraft_doc::naming::edge_names(b);
        let all = b.body.edge_faces_and_points();
        let i = all.iter().position(|(_, on)| on.len() >= 2 && on.iter().all(|p| (p.x - x).abs() < 1e-9 && (p.z - 20.0).abs() < 1e-9)).unwrap();
        format_geometry_ref("Part", &names[i])
    };
    let (low, high) = (edge(15.0), edge(25.0));
    let passes = json!({"top": 20.0, "bottom": 0.0, "stepdown": 1.0, "stepover": 1.0, "radial_stock_to_leave": 0.0, "axial_stock_to_leave": 0.0,
                        "clearance_height": 36.0, "retract_height": 26.0, "ramp_angle": null, "lead_radius": 0.0});
    let mut across = Vec::new();
    for (start, end) in [(&low, &high), (&high, &low)] {
        let kind = json!({"kind": "three_axis", "strategy": "blend3d", "faces": [&top], "curves": {"start": [start], "end": [end]}, "tolerance": 0.01,
                          "direction": "both", "passes": passes.clone()});
        let op = run(
            &mut s,
            "cam.operation.create",
            json!({"setup": setup, "tool": "T1", "kind": kind, "spindle_rpm": 8000.0, "cutting_feed": 1000.0, "plunge_feed": 300.0}),
        )["operation"]
            .as_str()
            .unwrap()
            .to_string();
        let (t, _) = made(&s, &op).unwrap().expect("a 3D strategy");
        let long: Vec<&[Move]> = t
            .moves
            .windows(2)
            .filter(|w| w[1].kind == MoveKind::Linear && (w[1].to[1] - w[0].to[1]).abs() > 5.0 && (w[0].to[2] - 20.0).abs() < 0.021)
            .collect();
        assert!(long.iter().all(|w| (w[1].to[0] - w[0].to[0]).abs() < 0.011), "a pass turned from the edges");
        let at: Vec<f64> = long.iter().map(|w| w[1].to[0]).collect();
        assert!(at.len() >= 11, "{at:?}; {:?}", t.findings);
        assert!(at.windows(2).all(|w| (w[1] - w[0]).abs() <= 1.0 + 1e-6), "{at:?}");
        across.push((at[0], at[at.len() - 1]));
    }
    let ((a, b), (c, d)) = (across[0], across[1]);
    assert!((b - a - 10.0).abs() < 0.03 && (d - c + 10.0).abs() < 0.03, "{across:?}");
    assert!((a - d).abs() < 0.03 && (b - c).abs() < 0.03, "{across:?}");
}

/// An operation that cuts nothing always says why (George's go-through rule; Paul's trial part
/// stand-in, 2026-12-21: a 3D Contour on countersinks under a stock placed wrong gave no moves
/// and no finding): heights that miss the picked faces, or the whole part, are named red.
#[test]
fn a_3d_finish_that_cuts_nothing_says_why() {
    let (mut s, setup) = boss();
    let faces = boss_faces(&s);
    let not_made = |t: &Toolpath| -> Vec<String> {
        t.findings.iter().filter_map(|f| if let FindingKind::NotMade { why, .. } = &f.kind { Some(why.clone()) } else { None }).collect()
    };
    let cuts = |t: &Toolpath| t.moves.iter().filter(|m| !matches!(m.kind, MoveKind::Rapid | MoveKind::Section { .. })).count();
    for (strategy, picked) in [("contour3d", true), ("contour3d", false)] {
        let mut kind = steep_shallow();
        kind["strategy"] = json!(strategy);
        if picked {
            kind["faces"] = json!(faces.clone());
        }
        // Heights well under the part, as a stock placed under it would give.
        kind["passes"]["top"] = json!(-20.0);
        kind["passes"]["bottom"] = json!(-30.0);
        let op = add_op(&mut s, &setup, kind);
        let (t, _) = made(&s, &op).unwrap().expect("a 3D strategy");
        assert_eq!(cuts(&t), 0, "{strategy}: nothing to cut");
        let why = not_made(&t);
        let whose = if picked { "picked faces" } else { "the part" };
        assert!(why.len() == 1 && why[0].starts_with("Nothing cut") && why[0].contains(whose), "{strategy} ({whose}): {why:?}");
    }
    // A finish that does cut says nothing of the kind.
    let mut kind = steep_shallow();
    kind["strategy"] = json!("contour3d");
    let op = add_op(&mut s, &setup, kind);
    let (t, _) = made(&s, &op).unwrap().expect("a 3D strategy");
    assert!(cuts(&t) > 0 && not_made(&t).is_empty(), "{:?}", t.findings);
}

/// A finish on picked slopes that finds nothing to cut says which setting stops it: a slope
/// flatter than 3D Contour's, or a bottom height a ball's tip can't get under the faces with
/// (Fusion comparison, 2026-12-23: a 10 degree bevel and a 45 degree chamfer both gave an empty
/// operation).
#[test]
fn an_empty_finish_on_slopes_names_the_slope_or_the_bottom_height() {
    let passes: Passes = serde_json::from_value(steep_shallow()["passes"].clone()).unwrap();
    let why = |flat, corner| match nothing_cut(21.0, 10.0, Some((10.0, 20.0)), &passes, Some((0.0, 20.0)), flat, corner) {
        FindingKind::NotMade { why, lengths } => (why, lengths),
        other => panic!("{other:?}"),
    };
    let (text, _) = why(Some((10f64.to_radians(), 30f64.to_radians())), 3.175);
    assert!(text.contains("at most 10.0 degrees") && text.contains("30.0 degrees"), "{text}");
    let (text, lengths) = why(None, 3.175);
    assert!(text.contains("tip has to go lower") && lengths == [10.0, 10.0 - 3.175, 3.175], "{text} {lengths:?}");
    let (text, _) = why(None, 0.0);
    assert!(text.contains("no pass met the part"), "{text}");
}

/// Feed length (chords for arcs: enough to compare two toolpaths).
fn cut_length(t: &Toolpath) -> f64 {
    let mut at: Option<[f64; 3]> = None;
    let mut n = 0.0;
    for m in &t.moves {
        if matches!(m.kind, MoveKind::Section { .. }) {
            continue;
        }
        if let Some(p) = at
            && !matches!(m.kind, MoveKind::Rapid)
        {
            n += ((m.to[0] - p[0]).powi(2) + (m.to[1] - p[1]).powi(2) + (m.to[2] - p[2]).powi(2)).sqrt();
        }
        at = Some(m.to);
    }
    n
}

#[test]
fn rest_roughing_after_the_same_roughing_reads_the_conservative_stock_and_cuts_far_less() {
    use solidcraft_cam_sim::process::{OperationRun, ProcessOptions, SetupRun, StockModel, run};
    let (mut s, setup_id) = boss();
    let first = add_op(&mut s, &setup_id, adaptive(json!([])));
    let (full, _) = made(&s, &first).unwrap().expect("a 3D strategy");
    let rest = add_op(&mut s, &setup_id, adaptive(json!([])));
    let st = s.world_state().unwrap();
    let mfg = &s.doc.manufacture;
    let (si, oi) = mfg.find_operation(&rest).unwrap();
    let setup = &mfg.setups[si];
    let op = &setup.operations[oi];
    let tool = mfg.tool(&op.tool).unwrap();
    let options = ProcessOptions { cell: None, model: StockModel::Conservative, ..ProcessOptions::default() };
    let runs = [SetupRun { setup, operations: vec![OperationRun { toolpath: &full, tool }] }];
    let stock = run(&runs, &[], &options, &|| false).unwrap();
    let before = stock.after(&setup_id, &first).expect("the first operation's stock");

    // Untouched stock: the section at any height is the whole stock box (-2..42), and rest
    // roughing over it is the full roughing.
    let start = StockLeft::new(stock.start(&setup_id).unwrap(), setup, None).unwrap();
    let whole = start.section(15.0, 16.0, 0.1).unwrap();
    assert_eq!(whole.len(), 1, "{whole:?}");
    assert!(whole[0].holes.is_empty(), "{whole:?}");
    let (mut lo, mut hi) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
    for seg in &whole[0].outer.segs {
        let (a, b) = match seg {
            Seg2::Line { a, b } => ([a.x, a.y], [b.x, b.y]),
            Seg2::Arc { center, radius, .. } => ([center.x - radius, center.y - radius], [center.x + radius, center.y + radius]),
            other => panic!("a section is lines and arcs: {other:?}"),
        };
        for p in [a, b] {
            for k in 0..2 {
                lo[k] = lo[k].min(p[k]);
                hi[k] = hi[k].max(p[k]);
            }
        }
    }
    assert!(lo[0] <= -2.0 + 1e-6 && lo[1] <= -2.0 + 1e-6 && hi[0] >= 42.0 - 1e-6 && hi[1] >= 42.0 - 1e-6, "{lo:?} {hi:?}");

    let left = StockLeft::new(before, setup, None).unwrap();
    let (again, _) = generate_3d(&st, &mfg.setups, setup, op, tool, Some(&left), Stop::NEVER).unwrap().expect("a 3D strategy");
    let (a, b) = (cut_length(&full), cut_length(&again));
    // Before the floor skin: 2,347 of 8,855 mm at the automatic cell (0.1 mm), all of it the
    // bottom level clearing again the floor the first roughing had cut there.
    assert!(b < 0.05 * a, "rest roughing cut {b} mm after a roughing of {a} mm");
    // What it cuts is still a tool radius off the boss.
    cuts_stay_off(&again, 5.0);
}

#[test]
fn rest_roughing_after_a_shallower_roughing_still_clears_the_levels_below_it() {
    use solidcraft_cam_sim::process::{OperationRun, ProcessOptions, SetupRun, StockModel, run};
    let (mut s, setup_id) = boss();
    let mut shallow = adaptive(json!([]));
    shallow["passes"]["bottom"] = json!(16.0);
    let first = add_op(&mut s, &setup_id, shallow);
    let (upper, _) = made(&s, &first).unwrap().expect("a 3D strategy");
    let rest = add_op(&mut s, &setup_id, adaptive(json!([])));
    let st = s.world_state().unwrap();
    let mfg = &s.doc.manufacture;
    let (si, oi) = mfg.find_operation(&rest).unwrap();
    let setup = &mfg.setups[si];
    let op = &setup.operations[oi];
    let tool = mfg.tool(&op.tool).unwrap();
    let options = ProcessOptions { cell: None, model: StockModel::Conservative, ..ProcessOptions::default() };
    let runs = [SetupRun { setup, operations: vec![OperationRun { toolpath: &upper, tool }] }];
    let stock = run(&runs, &[], &options, &|| false).unwrap();
    let left = StockLeft::new(stock.after(&setup_id, &first).expect("the first operation's stock"), setup, None).unwrap();
    let (again, _) = generate_3d(&st, &mfg.setups, setup, op, tool, Some(&left), Stop::NEVER).unwrap().expect("a 3D strategy");
    let (full, _) = generate_3d(&st, &mfg.setups, setup, op, tool, None, Stop::NEVER).unwrap().expect("a 3D strategy");
    // The levels below 16 were never cut: rest roughing clears each as the full roughing does.
    let below = |t: &Toolpath| -> f64 {
        let mut at: Option<[f64; 3]> = None;
        let mut n = 0.0;
        for m in &t.moves {
            if matches!(m.kind, MoveKind::Section { .. }) {
                continue;
            }
            if let Some(p) = at
                && !matches!(m.kind, MoveKind::Rapid)
                && m.to[2] < 15.0
                && p[2] < 15.0
            {
                n += ((m.to[0] - p[0]).powi(2) + (m.to[1] - p[1]).powi(2)).sqrt();
            }
            at = Some(m.to);
        }
        n
    };
    let (a, b) = (below(&full), below(&again));
    assert!(a > 1000.0, "{a}");
    assert!(b > 0.9 * a, "rest roughing cut {b} mm below 15 where the full roughing cut {a} mm");
    cuts_stay_off(&again, 5.0);
}

#[test]
fn rest_roughing_still_cuts_a_ledge_just_thicker_than_the_floor_skin() {
    use solidcraft_cam_sim::process::{OperationRun, ProcessOptions, SetupRun, StockModel, run};
    let (mut s, setup_id) = boss();
    // The first roughing stops 0.24 mm above the rest's bottom level: a real ledge, 0.05 mm more
    // than the skin the stock reader shows over a cut floor at the automatic 0.1 mm cell.
    let mut higher = adaptive(json!([]));
    higher["passes"]["bottom"] = json!(11.24);
    let first = add_op(&mut s, &setup_id, higher);
    let (upper, _) = made(&s, &first).unwrap().expect("a 3D strategy");
    let rest = add_op(&mut s, &setup_id, adaptive(json!([])));
    let st = s.world_state().unwrap();
    let mfg = &s.doc.manufacture;
    let (si, oi) = mfg.find_operation(&rest).unwrap();
    let setup = &mfg.setups[si];
    let op = &setup.operations[oi];
    let tool = mfg.tool(&op.tool).unwrap();
    let options = ProcessOptions { cell: None, model: StockModel::Conservative, ..ProcessOptions::default() };
    let runs = [SetupRun { setup, operations: vec![OperationRun { toolpath: &upper, tool }] }];
    let stock = run(&runs, &[], &options, &|| false).unwrap();
    let left = StockLeft::new(stock.after(&setup_id, &first).expect("the first operation's stock"), setup, None).unwrap();
    assert!(0.24 > left.floor_skin() + 0.05 - 1e-9, "skin {}", left.floor_skin());
    let (again, _) = generate_3d(&st, &mfg.setups, setup, op, tool, Some(&left), Stop::NEVER).unwrap().expect("a 3D strategy");
    let (full, _) = generate_3d(&st, &mfg.setups, setup, op, tool, None, Stop::NEVER).unwrap().expect("a 3D strategy");
    // What stands after the first roughing alone, then with the rest after it, then with all of it
    // cut again: the rest has to take off the whole ledge, however few inches it feeds for that.
    let stands = |then: Option<&Toolpath>| {
        let operations = std::iter::once(&upper).chain(then).map(|toolpath| OperationRun { toolpath, tool }).collect();
        run(&[SetupRun { setup, operations }], &[], &options, &|| false).unwrap().after_setup(&setup_id).unwrap().volume()
    };
    let (before, rested, cleared) = (stands(None), stands(Some(&again)), stands(Some(&full)));
    let ledge = before - cleared;
    assert!(ledge > 300.0, "{ledge} mm3 of ledge");
    assert!(rested - cleared < 0.01 * ledge, "rest roughing leaves {} mm3 of the {ledge} mm3 ledge", rested - cleared);
}

fn steep_shallow() -> Value {
    json!({"kind": "three_axis", "strategy": "steep_shallow3d", "faces": [], "slope": 45f64.to_radians(),
           "passes": {"top": 21.0, "bottom": 10.0, "stepdown": 2.5, "stepover": 3.0, "radial_stock_to_leave": 0.0,
                      "axial_stock_to_leave": 0.0, "clearance_height": 36.0, "retract_height": 26.0, "ramp_angle": null, "lead_radius": 0.0}})
}

/// The highest a rapid that moves across stands (both its ends), or `None` with no such rapid.
fn lowest_crossing(t: &Toolpath) -> Option<f64> {
    let mut at: Option<[f64; 3]> = None;
    let mut low: Option<f64> = None;
    for m in &t.moves {
        if let Some(p) = at
            && m.kind == MoveKind::Rapid
            && (m.to[0] - p[0]).hypot(m.to[1] - p[1]) > 1e-9
        {
            let z = p[2].min(m.to[2]);
            low = Some(low.map_or(z, |l: f64| l.min(z)));
        }
        if !matches!(m.kind, MoveKind::Section { .. }) {
            at = Some(m.to);
        }
    }
    low
}

/// Steep and shallow round the boss: contours a radius off its sides, and the links between
/// passes cross over a fixture body taller than the part (a clamp 40 high beside the plate), not
/// at the operation's retract height through it (Verify Vera, 2026-12-06).
#[test]
fn steep_and_shallow_contours_the_boss_and_links_over_a_fixture_taller_than_the_part() {
    let (mut s, setup) = boss();
    let op = add_op(&mut s, &setup, steep_shallow());
    let (t, _) = made(&s, &op).unwrap().expect("a 3D strategy");
    let tol = 0.0004 * 25.4;
    let mut contour = 0;
    for m in &t.moves {
        if m.kind == MoveKind::Linear && m.to[2] > 10.5 && m.to[2] < 19.5 {
            let d = off_boss(m.to);
            assert!(d >= 5.0 - 1e-6 && d <= 5.0 + tol, "{:?} is {d} off the boss, want 5", m.to);
            contour += 1;
        }
    }
    assert!(contour > 8, "only {contour} contour moves");
    assert!(t.findings.iter().all(|f| !is_gap(f)), "{:?}", t.findings);
    let low = lowest_crossing(&t).expect("links");
    assert!(low < 40.0, "with no fixture the links cross at {low}");

    // The same with a clamp 40 high beside the plate as a fixture body of the setup.
    run(&mut s, "solid.box", json!({"length": 6, "width": 40, "height": 40, "corner": [44, 0, 0], "operation": "new", "body_name": "Clamp"}));
    run(&mut s, "cam.setup.update", json!({"setup": setup, "fixture_bodies": ["Clamp"]}));
    // As the toolpath is made: the fixtures keep it out, and a hop between two passes that stays
    // under the clamp's top is a feed beside it, never a rapid.
    run(&mut s, "cam.operation.generate", json!({"operation": op}));
    let t: Toolpath = serde_json::from_value(run(&mut s, "cam.toolpath", json!({"operation": op}))["toolpath"].clone()).unwrap();
    let low = lowest_crossing(&t).expect("links");
    assert!(low >= 40.0, "a rapid crosses at {low}, below the clamp's top (40)");
    let mut at: Option<[f64; 3]> = None;
    // (An arc is looked at along its chord: here they are only the short turns round the boss.)
    for m in t.moves.iter().filter(|m| !m.kind.is_marker()) {
        if let Some(p) = at.filter(|p| p[2].min(m.to[2]) < 40.0) {
            for k in 0..=20 {
                let on = |i: usize| p[i] + (m.to[i] - p[i]) * f64::from(k) / 20.0;
                let off = (44.0 - on(0)).max(on(0) - 50.0).max(0.0).hypot((-on(1)).max(on(1) - 40.0).max(0.0));
                assert!(off >= 5.0 - 1e-6, "the tool's center comes {off} from the clamp on the way to {:?}", m.to);
            }
        }
        at = Some(m.to);
    }
}

#[test]
fn the_stock_left_on_a_big_plate_is_read_at_a_fine_tolerance() {
    // George's plate (2026-12-07): about 10 x 8 in, roughed at 0.004 in. 2,523 x 2,032 squares
    // of 0.1016 mm was refused as too much work; it is read in slightly larger squares instead.
    use solidcraft_cam_sim::process::{ProcessOptions, SetupRun, StockModel, run as simulate};
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 252, "width": 202, "height": 50, "corner": [0, 0, 0], "operation": "new", "body_name": "Part"}));
    let setup_id =
        run(&mut s, "cam.setup.create", json!({"op_number": 10, "part_bodies": ["Part"], "stock_around": {"side": 2.0, "top": 1.0, "bottom": 0.0}}))
            ["setup"]
            .as_str()
            .unwrap()
            .to_string();
    let mfg = &s.doc.manufacture;
    let setup = mfg.setups.iter().find(|x| x.id == setup_id).unwrap();
    let options = ProcessOptions { cell: None, model: StockModel::Conservative, ..ProcessOptions::default() };
    let runs = [SetupRun { setup, operations: vec![] }];
    let stock = simulate(&runs, &[], &options, &|| false).unwrap();
    let left = StockLeft::new(stock.start(&setup_id).unwrap(), setup, None).unwrap();
    let whole = left.section(20.0, 25.0, 0.1016).expect("a big plate is read, never refused");
    assert_eq!(whole.len(), 1, "{} regions", whole.len());
    let (mut lo, mut hi) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
    for seg in &whole[0].outer.segs {
        if let Seg2::Line { a, b } = seg {
            for p in [[a.x, a.y], [b.x, b.y]] {
                for k in 0..2 {
                    lo[k] = lo[k].min(p[k]);
                    hi[k] = hi[k].max(p[k]);
                }
            }
        }
    }
    // The whole stock (-2..254, -2..204) is inside, and nothing reaches far past it.
    assert!(lo[0] <= -2.0 + 1e-6 && lo[1] <= -2.0 + 1e-6 && hi[0] >= 254.0 - 1e-6 && hi[1] >= 204.0 - 1e-6, "{lo:?} {hi:?}");
    assert!(lo[0] >= -3.0 && lo[1] >= -3.0 && hi[0] <= 255.0 && hi[1] <= 205.0, "{lo:?} {hi:?}");
}

/// The part's outline as the boundary (George, 2026-12-08: "It should just be the profile of the
/// part"): a 10 mm block in stock 20 mm bigger all round is cut only within its outline grown by
/// a tool width, never out over the rest of the stock but for the one lane it comes in along from the
/// stock's edge, which it says; the stock boundary goes out to it.
#[test]
fn the_part_outline_boundary_keeps_the_tool_round_the_part_not_over_the_whole_stock() {
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 10, "width": 10, "height": 10, "corner": [15, 15, 0], "operation": "new", "body_name": "Part"}));
    run(&mut s, "cam.tools.add", json!({"tools": [end_mill()]}));
    let setup =
        run(&mut s, "cam.setup.create", json!({"op_number": 10, "part_bodies": ["Part"], "stock_around": {"side": 20.0, "top": 1.0, "bottom": 0.0}}))
            ["setup"]
            .as_str()
            .unwrap()
            .to_string();
    let mut op = adaptive(json!([]));
    op["passes"]["top"] = json!(11.0);
    op["passes"]["bottom"] = json!(5.0);
    let farthest = |t: &Toolpath| t.moves.iter().filter(|m| m.kind == MoveKind::Linear).map(|m| off_boss(m.to)).fold(0.0, f64::max);
    let mut part = op.clone();
    part["boundary"] = json!({"boundary": "part"});
    let part = add_op(&mut s, &setup, part);
    let (t, _) = made(&s, &part).unwrap().expect("a 3D strategy");
    assert!(t.moves.iter().any(|m| m.kind == MoveKind::Linear), "it cuts");
    // The block is 15..25 square like the boss; the outline grown by 10 mm, plus a cell or two. Past it
    // only the lane: a tool diameter wide for the center, on one side.
    let past: Vec<[f64; 3]> = t.moves.iter().filter(|m| m.kind == MoveKind::Linear && off_boss(m.to) > 11.0).map(|m| m.to).collect();
    let wide = |k: usize| past.iter().map(|p| p[k]).fold(f64::NEG_INFINITY, f64::max) - past.iter().map(|p| p[k]).fold(f64::INFINITY, f64::min);
    assert!(!past.is_empty() && wide(0).min(wide(1)) <= 10.0 + 0.5, "{} by {} mm past the outline grown by a tool width", wide(0), wide(1));
    assert!(t.findings.iter().any(|f| matches!(&f.kind, FindingKind::Note { text, .. } if text.contains("lane"))), "{:?}", t.findings);
    let stock = add_op(&mut s, &setup, op);
    let (all, _) = made(&s, &stock).unwrap().expect("a 3D strategy");
    assert!(farthest(&all) > 15.0, "the stock boundary goes out over the stock: {}", farthest(&all));
}

#[test]
fn adaptive_roughing_comes_down_beside_the_stock_and_warns_that_the_sides_were_not_checked() {
    // George (2026-12-09): 3D Adaptive comes in from outside the stock. The stock runs 2 mm round
    // the 40 x 40 plate (-2..42) up to 21; the tool (radius 5) comes straight down where it
    // stands clear of it, and cuts in from the side: no helix, no ramp. Later entries on a level
    // may come down where that level is already cut; the first one on each level is the one
    // that meets uncut stock, so it must stand beside it.
    let (mut s, setup) = boss();
    let op = add_op(&mut s, &setup, adaptive(json!([])));
    let (t, _) = made(&s, &op).unwrap().expect("a 3D strategy");
    first_entries_stand_beside_the_stock(&t);
}

/// A first operation with rest on has nothing to rest from: it roughs plainly and comes in from
/// outside too (George, 2026-12-09: "we want to avoid these little circles when it is open").
#[test]
fn rest_adaptive_roughing_also_comes_down_beside_the_stock() {
    let (mut s, setup) = boss();
    let mut op = adaptive(json!([]));
    op["rest"] = json!(true);
    let op = add_op(&mut s, &setup, op);
    let (t, _) = made(&s, &op).unwrap().expect("a 3D strategy");
    first_entries_stand_beside_the_stock(&t);
}

/// Every level's first descent is straight down and a tool radius clear of the stock (-2..42),
/// and the sides are flagged once as not checked.
fn first_entries_stand_beside_the_stock(t: &Toolpath) {
    let mut last: Option<[f64; 3]> = None;
    let mut levels: Vec<f64> = Vec::new();
    for m in &t.moves {
        if matches!(m.kind, MoveKind::Section { .. }) {
            continue;
        }
        if let Some(p) = last
            && !matches!(m.kind, MoveKind::Rapid)
            && m.to[2] < p[2] - 1e-9
        {
            assert!((p[0] - m.to[0]).abs() < 1e-9 && (p[1] - m.to[1]).abs() < 1e-9, "straight down: {p:?} -> {:?}", m.to);
            if m.to[2] < 21.0 && !levels.iter().any(|z| (z - m.to[2]).abs() < 1e-6) {
                levels.push(m.to[2]);
                let out = (-2.0 - m.to[0]).max(m.to[0] - 42.0).max((-2.0 - m.to[1]).max(m.to[1] - 42.0));
                assert!(out >= 5.0 - 1e-6, "a level's first entry beside the stock, a radius clear of it: {:?}", m.to);
            }
        }
        last = Some(m.to);
    }
    assert!(!levels.is_empty());
    // Nothing said of a vise the setup doesn't have (George's card, 2026-12-25).
    assert!(!t.findings.iter().any(|f| matches!(f.kind, FindingKind::FixtureUnchecked { .. })), "{:?}", t.findings);
}

/// All the way round (George, 2026-12-09: "id like this to be able to go all the way around the
/// part if we want to"): the tool's centre goes out past the stock (-2..42) by at least its
/// radius on every side, so no side of the stock is left.
#[test]
fn the_around_boundary_takes_the_tool_round_every_side_of_the_stock() {
    let (mut s, setup) = boss();
    let mut op = adaptive(json!([]));
    op["boundary"] = json!({"boundary": "around"});
    let op = add_op(&mut s, &setup, op);
    let (t, _) = made(&s, &op).unwrap().expect("a 3D strategy");
    let cuts: Vec<[f64; 3]> = t.moves.iter().filter(|m| m.kind == MoveKind::Linear || matches!(m.kind, MoveKind::Arc { .. })).map(|m| m.to).collect();
    assert!(!cuts.is_empty());
    let (mut lo, mut hi) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
    for p in &cuts {
        for k in 0..2 {
            lo[k] = lo[k].min(p[k]);
            hi[k] = hi[k].max(p[k]);
        }
    }
    // The tool's centre passes well outside the stock (-2..42) on every side, so no side is left.
    // (A lap wholly in the air beside the stock cuts nothing and is left out since Theo's
    // out-of-air ring, so the centre need not reach a whole radius out.)
    for k in 0..2 {
        assert!(lo[k] <= -4.0 && hi[k] >= 44.0, "the cuts span {lo:?}..{hi:?}");
    }
}

/// Riding over openings (George, 2026-12-09: "id like to be able to have the 3d toolpaths avoid
/// holes if i want"): a 14 mm square hole through a 40 mm plate. Without the option the 10 mm
/// tool drops into it; with openings up to 20 mm capped no cut goes below the plate's top over
/// it, and the toolpath says one opening was ridden over.
#[test]
fn finishing_rides_over_a_capped_hole_instead_of_dropping_in() {
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 40, "width": 40, "height": 10, "corner": [0, 0, 0], "operation": "new", "body_name": "Part"}));
    run(&mut s, "solid.box", json!({"length": 14, "width": 14, "height": 10, "corner": [13, 13, 0], "operation": "cut", "targets": ["Part"]}));
    run(&mut s, "cam.tools.add", json!({"tools": [end_mill()]}));
    let setup =
        run(&mut s, "cam.setup.create", json!({"op_number": 10, "part_bodies": ["Part"], "stock_around": {"side": 2.0, "top": 1.0, "bottom": 0.0}}))
            ["setup"]
            .as_str()
            .unwrap()
            .to_string();
    let op = |cap: Value| {
        json!({"kind": "three_axis", "strategy": "parallel3d", "faces": [], "angle": 0.0, "tolerance": 0.1, "surfaces": [],
               "boundary": {"boundary": "stock"}, "cap_openings": cap,
               "passes": {"top": 11.0, "bottom": 0.0, "stepdown": 2.0, "stepover": 3.0, "radial_stock_to_leave": 0.0,
                          "axial_stock_to_leave": 0.0, "clearance_height": 36.0, "retract_height": 26.0, "ramp_angle": null, "lead_radius": 0.0}})
    };
    let in_hole = |t: &Toolpath| {
        t.moves
            .iter()
            .filter(|m| m.kind == MoveKind::Linear && (16.0..24.0).contains(&m.to[0]) && (16.0..24.0).contains(&m.to[1]))
            .map(|m| m.to[2])
            .fold(f64::INFINITY, f64::min)
    };
    let open = add_op(&mut s, &setup, op(Value::Null));
    let (t, _) = made(&s, &open).unwrap().expect("a 3D strategy");
    assert!(in_hole(&t) < 9.0, "without caps the tool goes into the hole: lowest {}", in_hole(&t));
    let capped = add_op(&mut s, &setup, op(json!(20.0)));
    let (t, _) = made(&s, &capped).unwrap().expect("a 3D strategy");
    assert!(in_hole(&t) >= 10.0 - 1e-6, "capped, nothing goes below the top over the hole: lowest {}", in_hole(&t));
    let said = t.findings.iter().any(|f| format!("{:?}", f.kind).contains("Rode over 1 opening"));
    assert!(said, "{:?}", t.findings);
}

/// A hole the stock still fills is passed over, and cut as the part shows it once it is drilled
/// (2026-12-23): a 14 mm hole through a 40 mm plate, a 10 mm tool. A command that
/// leaves the option out has it on, one that says no goes down the hole, and a round pocket too
/// shallow for a hole is cut either way.
#[test]
fn finishing_passes_over_a_hole_until_it_is_drilled() {
    use crate::cmd::manufacture_toolpath::toolpath_of;
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 60, "width": 40, "height": 10, "corner": [0, 0, 0], "operation": "new", "body_name": "Part"}));
    let mut cut = |x: f64, r: f64, deep: f64| {
        run(
            &mut s,
            "solid.cylinder",
            json!({"radius": r, "height": deep, "base": [x, 20, 10], "axis": [0, 0, -1], "operation": "cut", "targets": ["Part"]}),
        )
    };
    cut(15.0, 7.0, 10.0);
    cut(42.0, 10.0, 3.0);
    let mut drill = end_mill();
    for (key, value) in
        [("id", json!("T2")), ("number", json!(2)), ("kind", json!("drill")), ("diameter", json!(14.0)), ("shaft_diameter", json!(14.0))]
    {
        drill[key] = value;
    }
    drill["tip_angle"] = json!(118f64.to_radians());
    run(&mut s, "cam.tools.add", json!({"tools": [end_mill(), drill]}));
    let setup =
        run(&mut s, "cam.setup.create", json!({"op_number": 10, "part_bodies": ["Part"], "stock_around": {"side": 2.0, "top": 1.0, "bottom": 0.0}}))
            ["setup"]
            .as_str()
            .unwrap()
            .to_string();
    let mut kind = json!({"kind": "three_axis", "strategy": "parallel3d", "faces": [], "angle": 0.0, "tolerance": 0.1, "surfaces": [],
        "boundary": {"boundary": "stock"},
        "passes": {"top": 11.0, "bottom": 0.0, "stepdown": 2.0, "stepover": 3.0, "radial_stock_to_leave": 0.0,
                   "axial_stock_to_leave": 0.0, "clearance_height": 36.0, "retract_height": 26.0, "ramp_angle": null, "lead_radius": 0.0}});
    let covered = add_op(&mut s, &setup, kind.clone());
    kind["cover_undrilled"] = json!(false);
    let open = add_op(&mut s, &setup, kind.clone());
    let wall = {
        let st = s.world_state().unwrap();
        let b = st.body("Part").unwrap();
        let names = solidcraft_doc::naming::face_names(b);
        let i = (0..names.len())
            .find(
                |i| matches!(solidcraft_kernel::face_surface(&b.body, *i), Some(FaceSurface::Cylinder { radius, .. }) if (radius - 7.0).abs() < 1e-9),
            )
            .unwrap();
        format_geometry_ref("Part", &names[i])
    };
    kind["cover_undrilled"] = json!(true);
    kind["surfaces"] = json!([{"faces": [wall], "role": {"role": "cut", "radial_stock_to_leave": 0.0, "axial_stock_to_leave": 0.0}}]);
    let picked = add_op(&mut s, &setup, kind);
    // The lowest cut near the hole's middle, near the shallow pocket's, and whether it was said.
    let read = |s: &Session, op: &str| {
        let (t, _, _) = toolpath_of(s, &s.world_state().unwrap(), op).unwrap();
        let low = |x: f64| {
            // Along each cut, not at its ends alone: one across a flat floor is a single long move.
            t.moves
                .windows(2)
                .filter(|w| w[1].kind == MoveKind::Linear)
                .flat_map(|w| {
                    (0..=100).map(move |k| {
                        let f = k as f64 / 100.0;
                        [0, 1, 2].map(|c| w[0].to[c] + f * (w[1].to[c] - w[0].to[c]))
                    })
                })
                .filter(|p| (p[0] - x).hypot(p[1] - 20.0) < 1.9)
                .map(|p| p[2])
                .fold(f64::INFINITY, f64::min)
        };
        let said = t
            .findings
            .iter()
            .any(|f| matches!(&f.kind, FindingKind::Note { text, .. } if text.starts_with("1 hole not drilled yet was passed over (")));
        (low(15.0), low(42.0), said)
    };
    let (hole, pocket, said) = read(&s, &covered);
    assert!((10.0 - 1e-6..10.2).contains(&hole) && said, "still full: passed over and said ({hole}, {said})");
    assert!((pocket - 7.0).abs() < 0.2, "a shallow round pocket is cut to its floor: {pocket}");
    let (hole, _, said) = read(&s, &open);
    assert!(hole < 9.0 && !said, "with the option off it goes in ({hole}, {said})");
    let (hole, _, said) = read(&s, &picked);
    assert!(hole < 9.0 && !said, "its own wall was picked: cut ({hole}, {said})");

    run(
        &mut s,
        "cam.operation.create",
        json!({"setup": setup, "tool": "T2", "before": covered, "spindle_rpm": 800.0, "cutting_feed": 80.0, "plunge_feed": 80.0,
               "kind": {"kind": "three_axis", "strategy": "drill", "holes": [wall], "cycle": {"cycle": "drill", "dwell_s": 0.0}}}),
    );
    let (hole, _, said) = read(&s, &covered);
    assert!(hole < 9.0 && !said, "drilled: cut as the part shows it ({hole}, {said})");
}

/// Roughing goes straight over a hole the stock still fills, with rest on and off, and says so; with
/// the option off it goes down it, and so it does once the hole is drilled. An opening no wider than
/// the typed width is ridden over whatever its shape.
#[test]
fn a_3d_adaptive_passes_over_a_hole_until_it_is_drilled() {
    use crate::cmd::manufacture_toolpath::toolpath_of;
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 70, "width": 40, "height": 20, "corner": [0, 0, 0], "operation": "new", "body_name": "Part"}));
    // A hole through, a blind one with a flat floor, and a square pocket.
    for (x, deep) in [(14.0, 20.0), (56.0, 14.0)] {
        run(
            &mut s,
            "solid.cylinder",
            json!({"radius": 9.0, "height": deep, "base": [x, 20, 20], "axis": [0, 0, -1], "operation": "cut", "targets": ["Part"]}),
        );
    }
    run(&mut s, "solid.box", json!({"length": 16, "width": 16, "height": 12, "corner": [27, 12, 8], "operation": "cut", "targets": ["Part"]}));
    let mut drill = end_mill();
    for (key, value) in
        [("id", json!("T2")), ("number", json!(2)), ("kind", json!("drill")), ("diameter", json!(18.0)), ("shaft_diameter", json!(18.0))]
    {
        drill[key] = value;
    }
    drill["tip_angle"] = json!(118f64.to_radians());
    run(&mut s, "cam.tools.add", json!({"tools": [end_mill(), drill]}));
    let setup =
        run(&mut s, "cam.setup.create", json!({"op_number": 10, "part_bodies": ["Part"], "stock_around": {"side": 2.0, "top": 2.0, "bottom": 0.0}}))
            ["setup"]
            .as_str()
            .unwrap()
            .to_string();
    // Left out of a command, resting and passing over holes are both on.
    let kind = json!({"kind": "three_axis", "strategy": "adaptive3d", "faces": [], "optimal_load": 3.0, "tolerance": 0.1, "surfaces": [],
        "boundary": {"boundary": "stock"}, "flats": true,
        "passes": {"top": 22.0, "bottom": 0.0, "stepdown": 6.0, "stepover": 3.0, "radial_stock_to_leave": 0.3,
                   "axial_stock_to_leave": 0.3, "clearance_height": 46.0, "retract_height": 36.0, "ramp_angle": null, "lead_radius": 0.0}});
    let with = |fields: Value| {
        let mut kind = kind.clone();
        for (key, value) in fields.as_object().unwrap() {
            kind[key] = value.clone();
        }
        kind
    };
    let read = |s: &Session, op: &str| {
        let (t, _, _) = toolpath_of(s, &s.world_state().unwrap(), op).unwrap();
        // The lowest anything is cut over an opening, also by a move that ends far from it; laps can close
        // round the middle with no move through it.
        let low = |x: f64| {
            let over = |w: &[solidcraft_doc::manufacture::model::Move]| {
                let (a, b) = (w[0].to, w[1].to);
                let near = |k: i32| {
                    let at = |i: usize| a[i] + (b[i] - a[i]) * f64::from(k) / 40.0;
                    (at(0) - x).abs() < 6.0 && (at(1) - 20.0).abs() < 6.0
                };
                (w[1].kind != MoveKind::Rapid && (0..=40).any(near)).then_some(b[2])
            };
            t.moves.windows(2).filter_map(over).fold(f64::INFINITY, f64::min)
        };
        let notes: Vec<String> = t
            .findings
            .iter()
            .filter_map(|f| match &f.kind {
                FindingKind::Note { text, .. } => Some(text.clone()),
                FindingKind::PickLeftOut { why, .. } | FindingKind::LeftUncut { why, .. } => Some(why.clone()),
                _ => None,
            })
            .collect();
        ([low(14.0), low(56.0), low(35.0)], notes)
    };
    let over = |z: f64| (20.3 - 1e-6..20.6).contains(&z);
    let says = |notes: &[String], what: &str| notes.iter().any(|n| n.contains(what));
    let left_standing = |notes: &[String]| says(notes, "flat floor");

    let covered = add_op(&mut s, &setup, with(json!({})));
    let ([through, blind, pocket], notes) = read(&s, &covered);
    assert!(over(through) && over(blind), "the stock fills them: passed over ({through}, {blind})");
    assert!(pocket < 8.5, "a square pocket is roughed: {pocket}");
    assert!(says(&notes, "2 holes not drilled yet were passed over") && !left_standing(&notes), "{notes:?}");

    let whole = add_op(&mut s, &setup, with(json!({"rest": false})));
    let ([through, blind, pocket], notes) = read(&s, &whole);
    assert!(over(through) && over(blind) && pocket < 8.5, "rest off: {through} {blind} {pocket}");
    assert!(says(&notes, "2 holes were passed over") && !left_standing(&notes), "{notes:?}");

    let down = add_op(&mut s, &setup, with(json!({"rest": false, "cover_undrilled": false})));
    let ([through, blind, _], notes) = read(&s, &down);
    assert!(through < 1.0 && blind < 6.5 && !says(&notes, "passed over"), "off, it goes in: {through} {blind} {notes:?}");

    let ridden = add_op(&mut s, &setup, with(json!({"rest": false, "cover_undrilled": false, "cap_openings": 17.0})));
    let ([through, _, pocket], notes) = read(&s, &ridden);
    assert!(over(pocket) && through < 1.0 && says(&notes, "Rode over 1 opening"), "only the pocket is that narrow: {pocket} {through} {notes:?}");

    // Drilled first, the part is roughed as it is, down to the drill's own floor.
    let wall = {
        let st = s.world_state().unwrap();
        let b = st.body("Part").unwrap();
        let names = solidcraft_doc::naming::face_names(b);
        let i = (0..names.len())
            .find(|i| {
                matches!(solidcraft_kernel::face_surface(&b.body, *i), Some(FaceSurface::Cylinder { radius, origin, .. })
                    if (radius - 9.0).abs() < 1e-9 && (origin.x - 14.0).abs() < 1e-6)
            })
            .unwrap();
        format_geometry_ref("Part", &names[i])
    };
    run(
        &mut s,
        "cam.operation.create",
        json!({"setup": setup, "tool": "T2", "before": covered, "spindle_rpm": 800.0, "cutting_feed": 80.0, "plunge_feed": 80.0,
               "kind": {"kind": "three_axis", "strategy": "drill", "holes": [wall], "cycle": {"cycle": "drill", "dwell_s": 0.0}}}),
    );
    let ([_, blind, _], notes) = read(&s, &covered);
    assert!(over(blind) && says(&notes, "1 hole not drilled yet was passed over"), "the other is still full: {blind} {notes:?}");
}

/// The whole stock as the boundary, on a block held by its sides in two jaws and a bottom under the
/// stock: it comes off all the way round down to the jaws, nothing is cut nearer to them than the
/// clearance, and past their ends it goes on down to the bottom.
#[test]
fn a_3d_adaptive_round_the_whole_stock_keeps_off_the_jaws() {
    use crate::cmd::manufacture_toolpath::toolpath_of;
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 50, "width": 30, "height": 30, "corner": [15, 15, 0], "operation": "new", "body_name": "Part"}));
    run(&mut s, "cam.tools.add", json!({"tools": [end_mill()]}));
    // The stock is 80 x 60 x 32, its sides at Y 0 and 60, 12 deep in the jaws.
    for (y, name) in [(-20.0, "Fixed jaw"), (60.0, "Moving jaw")] {
        run(&mut s, "solid.box", json!({"length": 80, "width": 20, "height": 22, "corner": [0, y, -10], "operation": "new", "body_name": name}));
    }
    let setup =
        run(&mut s, "cam.setup.create", json!({"op_number": 10, "part_bodies": ["Part"], "stock_around": {"side": 15.0, "top": 2.0, "bottom": 0.0}}))
            ["setup"]
            .as_str()
            .unwrap()
            .to_string();
    run(&mut s, "cam.setup.update", json!({"setup": setup, "fixture_bodies": ["Fixed jaw", "Moving jaw"]}));
    let kind = json!({"kind": "three_axis", "strategy": "adaptive3d", "faces": [], "optimal_load": 3.0, "tolerance": 0.1, "surfaces": [],
        "boundary": {"boundary": "stock"}, "flats": true,
        "passes": {"top": 32.0, "bottom": -1.27, "stepdown": 6.0, "stepover": 3.0, "radial_stock_to_leave": 0.3,
                   "axial_stock_to_leave": 0.3, "clearance_height": 56.0, "retract_height": 46.0, "ramp_angle": null, "lead_radius": 0.0}});
    let op = add_op(&mut s, &setup, kind);
    let (t, _, _) = toolpath_of(&s, &s.world_state().unwrap(), &op).unwrap();
    let cuts: Vec<[f64; 3]> = t.moves.iter().filter(|m| m.kind != MoveKind::Rapid).map(|m| m.to).collect();
    // Above the jaws the tool goes over the stock's very edge on both sides.
    let side = |out: &dyn Fn(&[f64; 3]) -> bool| cuts.iter().any(|p| p[2] > 12.0 && p[2] < 25.0 && out(p));
    assert!(side(&|p| p[1] < 5.0) && side(&|p| p[1] > 55.0) && side(&|p| p[0] < 5.0) && side(&|p| p[0] > 75.0), "all the way round");
    // The tool is 5 in radius; the clearance is .100 in unless the setup says other.
    let off_a_jaw = |p: &[f64; 3]| {
        let along = (-p[0]).max(p[0] - 80.0).max(0.0);
        p[1].min(60.0 - p[1]).max(0.0).hypot(along)
    };
    let near = |p: &&[f64; 3]| p[2] < 12.0 - 1e-6 && off_a_jaw(p) < 5.0 + 2.54 - 0.2;
    assert_eq!(cuts.iter().find(near), None, "nothing is cut beside a jaw's face, under its top");
    // Down to the bottom beside the stock's free ends.
    assert!(cuts.iter().any(|p| p[0] < 0.0 && p[2] < 0.0) && cuts.iter().any(|p| p[0] > 80.0 && p[2] < 0.0), "the ends are cut to the bottom");
}

/// Flats (George, 2026-12-10: "I also want it to detect where flats are"): the boss's top at 20
/// lies between the stock's top (21) and the first level (18.5). With flats on, a level just
/// above it clears over the boss; the plate's top (10) is below the bottom and adds nothing.
#[test]
fn adaptive_with_flats_clears_just_above_the_boss_top() {
    let (mut s, setup) = boss();
    let over_boss = |t: &Toolpath| {
        t.moves
            .iter()
            .filter(|m| matches!(m.kind, MoveKind::Linear | MoveKind::Arc { .. }) && off_boss(m.to) == 0.0)
            .map(|m| m.to[2])
            .fold(f64::INFINITY, f64::min)
    };
    let plain = add_op(&mut s, &setup, adaptive(json!([])));
    let (t, _) = made(&s, &plain).unwrap().expect("a 3D strategy");
    assert!(over_boss(&t) > 21.0 - 1e-9, "without flats nothing is cut over the boss: {}", over_boss(&t));
    let mut op = adaptive(json!([]));
    op["flats"] = json!(true);
    op["fine_stepdown"] = json!(0.5);
    let op = add_op(&mut s, &setup, op);
    let (t, _) = made(&s, &op).unwrap().expect("a 3D strategy");
    let z = over_boss(&t);
    assert!((20.0..=20.0 + 2.0 * 0.1 + 1e-6).contains(&z), "a level just above the boss top: {z}");
    assert!(
        !t.moves.iter().any(|m| !matches!(m.kind, MoveKind::Rapid | MoveKind::Section { .. }) && m.to[2] < 11.0 - 1e-9),
        "nothing below the bottom"
    );
}

/// 3D Contour round the boss: Steep and shallow's contours on the boss's sides, a radius off
/// them, and nothing on the flat plate or the boss's top (those are left for another finish).
#[test]
fn contour3d_cuts_only_the_boss_sides() {
    let (mut s, setup) = boss();
    let mut kind = steep_shallow();
    kind["strategy"] = json!("contour3d");
    let op = add_op(&mut s, &setup, kind);
    let (t, _) = made(&s, &op).unwrap().expect("a 3D strategy");
    let tol = 0.0004 * 25.4;
    let mut contour = 0;
    for m in &t.moves {
        if !matches!(m.kind, MoveKind::Linear | MoveKind::Arc { .. }) {
            continue;
        }
        let d = off_boss(m.to);
        assert!(d >= 5.0 - 1e-6 && d <= 5.0 + tol + 1e-6, "{:?} at {:?} is {d} off the boss: only its sides are contoured", m.kind, m.to);
        contour += 1;
    }
    assert!(contour > 8, "only {contour} contour moves");
    assert!(t.findings.iter().all(|f| !is_gap(f)), "{:?}", t.findings);
    let both = add_op(&mut s, &setup, steep_shallow());
    let (ss, _) = made(&s, &both).unwrap().expect("a 3D strategy");
    let cuts = |t: &Toolpath| t.moves.iter().filter(|m| matches!(m.kind, MoveKind::Linear | MoveKind::Arc { .. })).count();
    assert!(cuts(&ss) > cuts(&t), "steep and shallow {} vs contour {}", cuts(&ss), cuts(&t));
}

/// Two bosses `height` tall on a plate, contoured `stepdown` at a time with a 1/8 ball with .500
/// flutes out of raw stock, with a clamp beside the part or none: the toolpath's lifts out of a
/// cut, how many of them go up in two rapids, and what the check says of rapids through stock.
fn lifts_between_two_bosses(height: f64, stepdown: f64, clamp: bool) -> (usize, usize, Vec<Value>) {
    use crate::cmd::manufacture_toolpath::toolpath_of;
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 60, "width": 40, "height": 10, "corner": [0, 0, 0], "operation": "new", "body_name": "Part"}));
    for x in [10, 24] {
        let boss = json!({"length": 10, "width": 10, "height": height, "corner": [x, 15, 10], "operation": "join", "targets": ["Part"]});
        run(&mut s, "solid.box", boss);
    }
    run(&mut s, "solid.box", json!({"length": 6, "width": 40, "height": 60, "corner": [70, 0, 0], "operation": "new", "body_name": "Clamp"}));
    let mut ball = end_mill();
    (ball["kind"], ball["diameter"], ball["corner_radius"]) = (json!("ball_end_mill"), json!(3.175), json!(1.5875));
    ball["shaft_diameter"] = json!(3.175);
    (ball["flute_length"], ball["shoulder_length"], ball["body_length"]) = (json!(12.7), json!(12.7), json!(60.0));
    run(&mut s, "cam.tools.add", json!({"tools": [ball]}));
    let around = json!({"op_number": 10, "part_bodies": ["Part"], "stock_around": {"side": 2.0, "top": 1.0, "bottom": 0.0}});
    let setup = run(&mut s, "cam.setup.create", around)["setup"].as_str().unwrap().to_string();
    let mut kind = steep_shallow();
    kind["strategy"] = json!("contour3d");
    (kind["passes"]["top"], kind["passes"]["stepdown"]) = (json!(11.0 + height), json!(stepdown));
    (kind["passes"]["clearance_height"], kind["passes"]["retract_height"]) = (json!(26.0 + height), json!(16.0 + height));
    let op = add_op(&mut s, &setup, kind);
    if clamp {
        run(&mut s, "cam.setup.update", json!({"setup": setup, "fixture_bodies": ["Clamp"]}));
    }
    let st = s.world_state().unwrap();
    let (t, _, _) = toolpath_of(&s, &st, &op).unwrap();
    let moves: Vec<&Move> = t.moves.iter().filter(|m| !m.kind.is_marker()).collect();
    let up = |a: &Move, b: &Move| b.kind == MoveKind::Rapid && b.to[2] > a.to[2] && (a.to[0] - b.to[0]).hypot(a.to[1] - b.to[1]) < 1e-9;
    let lifts = moves.windows(2).filter(|w| w[0].kind != MoveKind::Rapid && up(w[0], w[1])).count();
    let twice = moves.windows(3).filter(|w| up(w[0], w[1]) && up(w[1], w[2])).count();
    run(&mut s, "cam.operation.generate", json!({"setup": setup}));
    let said = run(&mut s, "cam.simulate", json!({"setup": setup}));
    let rapids = said["issues"].as_array().unwrap().iter().filter(|i| i["kind"] == "rapid_into_stock").cloned().collect();
    (lifts, twice, rapids)
}

/// A low hop taken up over the stock on its way leaves the cut in one lift. In two, only the first
/// comes right after a feed, and the stock check can read the second as a rapid through stock that
/// stands over the flutes. A fixture brings two lifts out where there were none: the link height
/// goes over it, so hops that stay low are quicker more often.
#[test]
fn a_3d_contour_lifts_out_of_its_cut_in_one_rapid_with_a_fixture_or_none() {
    // Steps the flutes reach and steps deeper than them.
    for (height, stepdown) in [(16.0, 2.5), (28.0, 14.0)] {
        for clamp in [false, true] {
            let (lifts, twice, rapids) = lifts_between_two_bosses(height, stepdown, clamp);
            let case = format!("{height} tall, {stepdown} a step, clamp: {clamp}");
            assert!(lifts >= 3, "{case}: {lifts} lifts");
            assert_eq!(twice, 0, "{case}: lifts in two rapids, of {lifts}");
            assert!(rapids.is_empty(), "{case}: {rapids:?}");
        }
    }
}

/// The lowest end of a rapid that goes down, or `None` with none.
fn lowest_rapid_down(t: &Toolpath) -> Option<f64> {
    let mut at: Option<[f64; 3]> = None;
    let mut low: Option<f64> = None;
    for m in &t.moves {
        if let Some(p) = at
            && m.kind == MoveKind::Rapid
            && m.to[2] < p[2]
        {
            low = Some(low.map_or(m.to[2], |l: f64| l.min(m.to[2])));
        }
        at = Some(m.to);
    }
    low
}

/// Finishing knows only the part: with nothing roughed first, Steep and shallow's plunges came
/// down at a rapid to 2.54 over each contour, deep in the stock (Sid, 2026-12-10, on George's
/// plate: 195 rapids into the stock). Made as the program makes it, each rapid stops 2.54 over
/// the stock left before it (the whole stock here, top 21 grown by its cell) and the rest is fed;
/// after a roughing that cleared round the boss, the rapids come down low again.
#[test]
fn finishing_plunges_feed_from_above_the_stock_left_not_rapid_into_it() {
    use crate::cmd::manufacture_toolpath::toolpath_of;
    let (mut s, setup) = boss();
    let op = add_op(&mut s, &setup, steep_shallow());
    let (bare, _) = made(&s, &op).unwrap().expect("a 3D strategy");
    let low = lowest_rapid_down(&bare).expect("rapids down");
    assert!(low < 21.0, "the passes alone rapid down to {low}: the test needs them inside the stock");
    let st = s.world_state().unwrap();
    let (t, _, _) = toolpath_of(&s, &st, &op).unwrap();
    let low = lowest_rapid_down(&t).expect("rapids down");
    assert!(low >= 21.0 + 2.54 - 1e-9, "a rapid comes down to {low}, inside 2.54 of the stock's top (21)");
    // The same points, only some of the way at the feed.
    let ends = |t: &Toolpath| t.moves.iter().filter(|m| m.kind != MoveKind::Rapid).count();
    assert!(ends(&t) > ends(&bare), "no plunge was fed");
    assert!(t.moves.iter().filter(|m| m.kind == MoveKind::Linear && m.feed == 300.0).count() > 0, "the plunges feed at the plunge feed");
    for m in &t.moves {
        assert!(bare.moves.iter().any(|b| b.to == m.to) || m.kind == MoveKind::Rapid, "a new point {:?} that is not a rapid's stop", m.to);
    }
    assert!(!t.findings.iter().any(|f| matches!(&f.kind, FindingKind::Note { text, .. } if text.contains("could not be read"))), "{:?}", t.findings);

    // A roughing first clears round the boss: plunges there rapid well below the stock's top.
    let (mut s, setup) = boss();
    add_op(&mut s, &setup, adaptive(json!([])));
    let op = add_op(&mut s, &setup, steep_shallow());
    let st = s.world_state().unwrap();
    let (t, _, _) = toolpath_of(&s, &st, &op).unwrap();
    let low = lowest_rapid_down(&t).expect("rapids down");
    assert!(low < 21.0, "after the roughing the rapids still stop at {low}");
    // The contours on the boss's sides start touching the boss: its wall (and the conservative
    // copy's skin on it) is not stock to feed down through, so a plunge to a contour well below
    // the boss's top (20) is not fed from over it (Bill, 2026-12-10: a plate's S&S +15 min).
    let mut at: Option<[f64; 3]> = None;
    let mut stop: Option<f64> = None;
    let mut checked = 0;
    for m in &t.moves {
        if let Some(p) = at {
            let down = m.to[2] < p[2] && (m.to[0] - p[0]).hypot(m.to[1] - p[1]) < 1e-9;
            if down && m.kind == MoveKind::Rapid {
                stop = Some(m.to[2]);
            } else if down && m.kind == MoveKind::Linear && m.to[2] < 17.0 && off_boss(m.to) < 5.5 {
                if let Some(z) = stop {
                    assert!(z < 20.0, "a plunge to {:?} beside the boss feeds from {z}, over the boss's top", m.to);
                    checked += 1;
                }
                stop = None;
            } else if !(m.kind == MoveKind::Linear && stop == Some(m.to[2])) {
                // Fed across onto the start from a column beside it, the descent goes on.
                stop = None;
            }
        }
        at = Some(m.to);
    }
    assert!(checked > 0, "no plunge beside the boss below 17");
}

fn rapid(to: [f64; 3]) -> Move {
    Move { kind: MoveKind::Rapid, to, axis: [0.0, 0.0, 1.0], feed: 0.0, role: Default::default() }
}

/// A thin pin (radius 0.05) at (4.5, 1.0), top 5, the rest flat at 0; read over a disc of `r`.
fn rib() -> StockTops<'static> {
    StockTops::Given(Box::new(|x: f64, y: f64, r: f64| Some(Some(if (x - 4.5).hypot(y - 1.0) <= 0.05 + r { 5.0 } else { 0.0 }))))
}

/// A thread mill or a bore comes down at a rapid to over the stock, then feeds; a rapid that ends
/// above the stock, one up and one across are left as they are.
#[test]
fn a_rapid_down_into_stock_is_fed_from_above_it_and_nothing_else_changes() {
    let mut moves = vec![rapid([4.5, 1.0, 20.0]), rapid([4.5, 1.0, 1.0]), rapid([4.5, 1.0, 20.0]), rapid([0.0, 1.0, 20.0]), rapid([0.0, 1.0, 0.5])];
    let through = feed_down_into_stock(&mut moves, &rib(), 1.0, 300.0);
    assert_eq!(through, vec![([4.5, 1.0, 5.0], 4.0)], "where it feeds through stock, and how much stands there");
    let zs: Vec<(bool, f64)> = moves.iter().map(|m| (m.kind == MoveKind::Rapid, m.to[2])).collect();
    assert_eq!(zs, vec![(true, 20.0), (true, 5.0 + PLUNGE_FROM), (false, 1.0), (true, 20.0), (true, 20.0), (true, 0.5)]);
    assert_eq!(moves[2].feed, 300.0);
}

/// Verify Vera (2026-12-10): a rapid passing a thin pin that falls between two samples is
/// still seen, and taken over it with a note's point; the first move counts as coming straight
/// down; a rapid just at the stock's top is changed, one well over it is not.
#[test]
fn rapids_near_stock_are_fed_between_samples_and_from_the_first_move() {
    // Radius 1 along x from 0 to 10: samples at whole x. The pin's edge (y 0.95) is under the
    // swept tool, but 1.118 from the samples at x 4 and 5: the tool's disc alone misses it, the
    // half-step reach does not.
    let tops = rib();
    let mut moves = vec![rapid([0.0, 0.0, 4.0]), rapid([10.0, 0.0, 4.0])];
    let fed = feed_into_stock(&mut moves, &tops, 1.0, 2.54, 1000.0, 300.0);
    // Its tip 1 mm under the pin's top: up, over the pin and down, all of it rapids.
    let at: Vec<[f64; 3]> = moves.iter().map(|m| m.to).collect();
    assert!(moves.iter().all(|m| m.kind == MoveKind::Rapid) && at.len() == 4, "{moves:?}");
    assert!(at[1][2] > 5.24 && at[1][..2] == [0.0, 0.0] && at[2] == [10.0, 0.0, at[1][2]] && at[3] == [10.0, 0.0, 4.0], "{at:?}");
    assert_eq!(fed.through, Some([0.0, 0.0, 4.0]));
    // Well over the rib: a rapid.
    let mut moves = vec![rapid([0.0, 0.0, 6.0]), rapid([10.0, 0.0, 6.0])];
    let fed = feed_into_stock(&mut moves, &tops, 1.0, 2.54, 1000.0, 300.0);
    assert_eq!(moves[1].kind, MoveKind::Rapid);
    assert_eq!(fed, Fed::default());
    // Tip at the rib's top: over it too, the quicker way for a long one, and nothing to report.
    let mut moves = vec![rapid([0.0, 0.0, 5.0]), rapid([10.0, 0.0, 5.0])];
    let fed = feed_into_stock(&mut moves, &tops, 1.0, 2.54, 1000.0, 300.0);
    assert!(fed == Fed { changed: 1, through: None } && moves.len() == 4, "{fed:?} {moves:?}");
    // A short one beside it is fed across, at the cutting feed and not the plunge feed.
    let mut moves = vec![Move { kind: MoveKind::Linear, feed: 1000.0, ..rapid([4.0, 1.0, 5.0]) }, rapid([4.4, 1.0, 5.0])];
    feed_into_stock(&mut moves, &tops, 1.0, 2.54, 1000.0, 300.0);
    assert!(moves.len() == 2 && moves[1].kind == MoveKind::Linear && moves[1].feed == 1000.0, "{moves:?}");
    // The first move straight to a point in the stock: a rapid to 2.54 over it, then fed.
    let mut moves = vec![
        rapid([4.5, 1.0, 1.0]),
        Move { kind: MoveKind::Linear, to: [6.0, 1.0, 1.0], axis: [0.0, 0.0, 1.0], feed: 1000.0, role: Default::default() },
    ];
    let fed = feed_into_stock(&mut moves, &tops, 1.0, 2.54, 1000.0, 300.0);
    assert_eq!(fed.changed, 1);
    assert_eq!(moves[0].kind, MoveKind::Rapid);
    assert!((moves[0].to[2] - 7.54).abs() < 1e-9, "{moves:?}");
    assert_eq!((moves[1].kind.clone(), moves[1].to, moves[1].feed), (MoveKind::Linear, [4.5, 1.0, 1.0], 300.0));
    // Unknown stock: everything down is fed, from where it starts.
    let mut moves = vec![rapid([0.0, 0.0, 30.0]), rapid([0.0, 0.0, 3.0])];
    feed_into_stock(&mut moves, &StockTops::Unknown, 1.0, 2.54, 1000.0, 300.0);
    assert_eq!(moves.iter().map(|m| m.kind.clone()).collect::<Vec<_>>(), [MoveKind::Linear, MoveKind::Linear], "{moves:?}");
}

/// A low hop ends just over the face beside a deep step: too low to go across to a column clear of
/// the wall's leftover, so the tool goes up over that face and down the column at a rapid. It fed
/// the whole way down through air at the plunge feed (1224's joined build, 2026-12-23). Where there
/// is only a little to feed, or going up opens no column, the way down is as it was.
#[test]
fn a_low_hop_beside_a_deep_step_goes_up_to_reach_a_clear_way_down() {
    // The face at 10 for x <= 0, its leftover read by the whole disc only; the step's floor at 0.
    let wall = |reach: f64| move |x: f64, _y: f64, r: f64| Some(Some(if x - reach * r <= 0.0 { 10.0 } else { 0.0 }));
    let tops = StockTops::GivenWhole(Box::new(wall(0.5)), Box::new(wall(1.0)));
    let link = |to: [f64; 3]| Move { role: MoveRole::Link, ..rapid(to) };
    let line = |to: [f64; 3]| Move { kind: MoveKind::Linear, to, axis: [0.0, 0.0, 1.0], feed: 1000.0, role: Default::default() };
    // The hop ended at 10.2 (fed there): down to `z` at the start of a pass along the wall.
    let down = |tops: &StockTops<'_>, z: f64| {
        let mut moves = vec![rapid([0.8, 0.0, 20.0]), line([0.8, 0.0, 10.2]), link([0.8, 0.0, z]), line([0.8, 30.0, z])];
        feed_into_stock(&mut moves, tops, 1.0, FINISH_FROM, 1000.0, 300.0);
        moves
    };
    let moves = down(&tops, 1.0);
    assert!(moves.iter().all(|m| m.feed != 300.0), "nothing is fed down through air: {moves:?}");
    let rapids_down: Vec<_> = moves.windows(2).filter(|w| w[1].kind == MoveKind::Rapid && w[1].to[2] < w[0].to[2] - 1e-9).collect();
    let last = rapids_down.last().unwrap();
    // Over the face by the clearance before it goes across, and clear of it over the whole disc.
    assert!(last[0].to[2] >= 10.0 + FINISH_FROM && last[1].to[2] == 1.0 && last[1].to[0] > 1.0, "{moves:?}");
    // Every way across is a feed (a low hop is no rapid), or at the height of the retract.
    let across = |w: &&[Move]| (w[1].to[0] - w[0].to[0]).hypot(w[1].to[1] - w[0].to[1]) > 1e-9;
    assert!(moves.windows(2).filter(across).all(|w| w[1].kind == MoveKind::Linear), "{moves:?}");
    // The face's leftover all round: no column however high it goes, so it feeds down from there.
    let well = StockTops::GivenWhole(Box::new(wall(0.5)), Box::new(|_, _, r| Some(Some(if r > 0.9 { 10.0 } else { 0.0 }))));
    let moves = down(&well, 1.0);
    assert!(moves.iter().any(|m| m.feed == 300.0 && m.to[2] == 1.0) && moves.iter().all(|m| m.to[2] <= 20.0), "{moves:?}");
    assert_eq!(moves.len(), 4, "{moves:?}");
}

/// A low hop goes over the stock an operation before left, never fed through it however little
/// stands in the way, and up to the link height where that is quicker or the stock can't be told.
#[test]
fn a_low_hop_goes_over_the_stock_left_by_the_tool_before() {
    let link = |to: [f64; 3]| Move { role: MoveRole::Link, ..rapid(to) };
    let line = |to: [f64; 3]| Move { kind: MoveKind::Linear, to, axis: [0.0, 0.0, 1.0], feed: 1000.0, role: Default::default() };
    // From one pass over to the next, 1 up: the height and the feed it goes across at.
    let across = |tops: StockTops<'_>| {
        let mut moves = vec![
            rapid([-9.0, 0.0, 40.0]),
            line([0.0, 0.0, 0.0]),
            link([0.0, 0.0, 1.0]),
            link([4.0, 0.0, 1.0]),
            line([4.0, 0.0, 0.0]),
            rapid([4.0, 0.0, 40.0]),
        ];
        feed_into_stock(&mut moves, &tops, 1.0, FINISH_FROM, 1000.0, 300.0);
        let way = moves.windows(2).skip(1).find(|w| w[1].to[0] > w[0].to[0] + 3.0).unwrap_or_else(|| panic!("{moves:?}"));
        assert_eq!(way[0].to[2], way[1].to[2], "{moves:?}");
        (way[1].to[2], way[1].kind == MoveKind::Rapid, way[1].feed)
    };
    // A strip between the two passes, as tall as said.
    let strip = |tall: f64| StockTops::Given(Box::new(move |x: f64, _: f64, r: f64| Some(Some(if (x - 2.0).abs() <= r { tall } else { 0.0 }))));
    assert_eq!(across(strip(0.5)), (1.0, false, hop::link_feed(1000.0)), "clear of it: as low as it was");
    // Just under the tip, just over it, and well over it.
    for tall in [0.9, 1.1, 5.0] {
        let (z, rapid, feed) = across(strip(tall));
        assert!((z - tall - SIDEWAYS_CLEAR).abs() < 1e-3 && !rapid && feed == hop::link_feed(1000.0), "{tall}: {z} {rapid} {feed}");
    }
    assert_eq!(across(strip(39.0)), (40.0, true, 0.0), "too tall to be worth it");
    let hidden = StockTops::Given(Box::new(|x: f64, _: f64, _: f64| if x > 3.0 { Some(Some(0.0)) } else { None }));
    assert_eq!(across(hidden).0, 40.0, "not known");
}

/// After a low hop the tool comes down on the pass's own path only where the pass runs straight
/// there: on a bend the straight way across cuts the corner, and a clamp may stand inside it.
#[test]
fn a_low_hop_cuts_no_corner_of_the_pass_it_comes_down_on() {
    let line = |to: [f64; 3]| Move { kind: MoveKind::Linear, to, axis: [0.0, 0.0, 1.0], feed: 1000.0, role: Default::default() };
    // A wall's leftover from x 4 on: the pass starts beside it and is clear of it from about x 3 on.
    let wall = |reach: f64| move |x: f64, _: f64, r: f64| Some(Some(if x + reach * r > 4.0 { 6.0 } else { 0.0 }));
    // Down at `z` on the way to the pass: where the tool first comes down to it.
    let down_at = |role: MoveRole, pass: &[Move]| {
        let tops = StockTops::GivenWhole(Box::new(wall(0.0)), Box::new(wall(1.0)));
        let mut moves = vec![rapid([-9.0, 0.0, 9.0]), Move { role, ..rapid([3.9, 0.0, 9.0]) }, Move { role, ..rapid([3.9, 0.0, 1.0]) }];
        moves.extend_from_slice(pass);
        feed_into_stock(&mut moves, &tops, 1.0, FINISH_FROM, 1000.0, 300.0);
        moves.iter().find(|m| m.to[2] <= 1.0).unwrap().to
    };
    let straight = [line([3.5, 0.0, 1.0]), line([-4.0, 0.0, 1.0])];
    let bent = [line([3.9, 0.3, 1.0]), line([-4.0, 0.3, 1.0])];
    let arc = [
        Move { kind: MoveKind::Arc { center: [2.9, 0.0, 1.0], normal: [0.0, 0.0, 1.0], ccw: true }, ..line([2.9, 1.0, 1.0]) },
        line([-4.0, 1.0, 1.0]),
    ];
    for role in [MoveRole::Link, MoveRole::Auto] {
        let at = down_at(role, &straight);
        assert!(at[0] < 3.0 && at[1] == 0.0, "{role:?}: {at:?}");
    }
    for pass in [&bent, &arc] {
        // From the link height the corner is far below.
        let high = down_at(MoveRole::Auto, pass);
        assert!(high[1] > 0.2, "{high:?}");
        // Beside the start at most, never over on the pass past the bend.
        let low = down_at(MoveRole::Link, pass);
        assert!(low[1].abs() < 1e-9 || (low[0] - 3.9).hypot(low[1]) <= 0.5 + 1e-9, "{low:?}");
        assert!(low != high, "{low:?}");
    }
}

/// Bill (2026-12-18): a pass start beside a wall's leftover, clear of it as read inside
/// the leftover band but not over the whole disc, is not rapided down beside it: the tool comes
/// down in a column on the pass's own path a little way on, clear of the whole disc, and feeds
/// back along the path to the start (it never leaves the path, so it can't meet the part). With
/// no such column on the path (it climbs above the start), it comes down just beside the start;
/// with none there either, it feeds from over the stock (SurfCAM row 188, 2026-12-23: a rapid down
/// along a plate's uncut corner).
#[test]
fn a_pass_start_beside_a_wall_leftover_comes_down_on_its_own_path() {
    // A wall's leftover at x <= 0, top 10, the rest flat at 0. Read inside the band (`near`) the
    // disc reaches half a radius, over the whole disc a whole one.
    let wall = |reach: f64| move |x: f64, _y: f64, r: f64| Some(Some(if x - reach * r <= 0.0 { 10.0 } else { 0.0 }));
    let tops = StockTops::GivenWhole(Box::new(wall(0.5)), Box::new(wall(1.0)));
    let line = |to: [f64; 3]| Move { kind: MoveKind::Linear, to, axis: [0.0, 0.0, 1.0], feed: 1000.0, role: Default::default() };
    let mut moves = vec![rapid([5.0, 0.0, 20.0]), rapid([0.8, 0.0, 20.0]), rapid([0.8, 0.0, 3.0]), line([0.8, 0.0, 1.0]), line([4.0, 0.0, 1.0])];
    let fed = feed_into_stock(&mut moves, &tops, 1.0, 2.54, 1000.0, 300.0);
    assert_eq!(fed.changed, 1, "{moves:?}");
    let got: Vec<_> = moves.iter().map(|m| (m.kind.clone(), m.to, m.feed)).collect();
    let near = |a: [f64; 3], b: [f64; 3]| a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-9);
    assert_eq!(got.len(), 7, "{got:?}");
    // Across high to x 1.05 (a quarter radius on along the pass, the first clear of the wall's
    // leftover over the whole disc), down there at a rapid, fed back to the start.
    assert!(got[2].0 == MoveKind::Rapid && near(got[2].1, [1.05, 0.0, 20.0]), "{got:?}");
    assert!(got[3].0 == MoveKind::Rapid && near(got[3].1, [1.05, 0.0, 3.0]), "{got:?}");
    assert!(got[4].0 == MoveKind::Linear && near(got[4].1, [0.8, 0.0, 3.0]) && got[4].2 == 1000.0, "{got:?}");
    assert!(near(got[5].1, [0.8, 0.0, 1.0]) && near(got[6].1, [4.0, 0.0, 1.0]), "{got:?}");
    // The pass climbs over the start before any clear column: down just beside it instead, the
    // nearest place clear of the whole disc, and fed across onto the start.
    let mut moves = vec![rapid([5.0, 0.0, 20.0]), rapid([0.8, 0.0, 20.0]), rapid([0.8, 0.0, 3.0]), line([0.9, 0.0, 3.5]), line([4.0, 0.0, 3.5])];
    let fed = feed_into_stock(&mut moves, &tops, 1.0, 2.54, 1000.0, 300.0);
    assert_eq!(fed.changed, 1, "{moves:?}");
    assert!(moves[3].kind == MoveKind::Rapid && moves[3].to[0] > 1.0 && moves[3].to[2] == 3.0, "{moves:?}");
    assert!(moves[4].kind == MoveKind::Linear && near(moves[4].to, [0.8, 0.0, 3.0]) && moves[4].feed == 1000.0, "{moves:?}");
    // A floor the roughing left (at 2) under the start as well: the column goes down to over that
    // floor, not over the wall, and the rest is fed at the start.
    let on_floor = |reach: f64| move |x: f64, _y: f64, r: f64| Some(Some(if x - reach * r <= 0.0 { 10.0 } else { 2.0 }));
    let tops = StockTops::GivenWhole(Box::new(on_floor(0.5)), Box::new(on_floor(1.0)));
    let mut moves = vec![rapid([5.0, 0.0, 20.0]), rapid([0.8, 0.0, 20.0]), rapid([0.8, 0.0, 3.0]), line([0.8, 0.0, 1.0]), line([4.0, 0.0, 1.0])];
    feed_into_stock(&mut moves, &tops, 1.0, 2.54, 1000.0, 300.0);
    let over = 2.0 + 2.54 + OVER_FLOOR;
    assert!(moves[3].kind == MoveKind::Rapid && near(moves[3].to, [1.05, 0.0, over]), "{moves:?}");
    assert!(moves[4].kind == MoveKind::Linear && near(moves[4].to, [0.8, 0.0, over]) && moves[4].feed == 1000.0, "{moves:?}");
    assert!(moves[5].kind == MoveKind::Linear && near(moves[5].to, [0.8, 0.0, 3.0]) && moves[5].feed == 300.0, "{moves:?}");
    // Stock all round but where the start stands: nowhere clear, so it feeds from over the stock
    // and never rapids down beside it.
    let hole = StockTops::GivenWhole(Box::new(|_, _, _| Some(Some(0.0))), Box::new(|_, _, _| Some(Some(10.0))));
    let mut moves = vec![rapid([5.0, 0.0, 20.0]), rapid([0.8, 0.0, 20.0]), rapid([0.8, 0.0, 3.0]), line([4.0, 0.0, 3.0])];
    feed_into_stock(&mut moves, &hole, 1.0, 2.54, 1000.0, 300.0);
    assert!(moves[2].kind == MoveKind::Rapid && (moves[2].to[2] - 12.54).abs() < 1e-9, "{moves:?}");
    assert!(moves[3].kind == MoveKind::Linear && near(moves[3].to, [0.8, 0.0, 3.0]) && moves[3].feed == 300.0, "{moves:?}");
}

/// A crossing low beside a wall with only its leftover in the disc's outer ring is no rapid down
/// there, and not said to go through stock no roughing took; clear over the whole disc it stays
/// one (Verify Vera, 2026-12-23).
#[test]
fn a_rapid_along_a_wall_leftover_is_not_a_rapid_and_not_noted() {
    let wall = |reach: f64| move |x: f64, _y: f64, r: f64| Some(Some(if x - reach * r <= 0.0 { 10.0 } else { 0.0 }));
    let tops = StockTops::GivenWhole(Box::new(wall(0.5)), Box::new(wall(1.0)));
    for (x, stays, through) in [(0.8, false, false), (1.2, true, false), (0.4, false, true)] {
        let mut moves = vec![rapid([x, 0.0, 20.0]), Move { kind: MoveKind::Linear, ..rapid([x, 0.0, 3.0]) }, rapid([x, 4.0, 3.0])];
        let fed = feed_into_stock(&mut moves, &tops, 1.0, 2.54, 1000.0, 300.0);
        let low = moves.windows(2).any(|w| w[1].kind == MoveKind::Rapid && w[0].to[1] != w[1].to[1] && w[0].to[2].min(w[1].to[2]) < 10.0);
        assert!(low == stays && fed.through.is_some() == through, "at {x}: {moves:?}");
    }
}

/// A round end is read where it is: over a slope, a step beside it and a thin pin, the height read
/// is never lower than the lowest the tool may really stand (its end sampled finely), and never
/// more than a small share of the radius higher; read as a flat disc it stood up to a radius over.
#[test]
fn a_round_end_is_read_where_it_touches_the_stock() {
    let (radius, n) = (3.175, 400);
    let slope = |x: f64, _y: f64| x;
    let step = |x: f64, _y: f64| if x > 2.0 { 3.0 } else { 0.0 };
    let pin = |x: f64, y: f64| if (x - 1.0).hypot(y) < 0.2 { 2.0 } else { 0.0 };
    let stocks: [&dyn Fn(f64, f64) -> f64; 3] = [&slope, &step, &pin];
    // The points of the disc, finely: where from the axis, and how far out.
    let points: Vec<(f64, f64, f64)> = (0..=n)
        .flat_map(|k| (0..180).map(move |a| (radius * k as f64 / n as f64, (2.0 * a as f64).to_radians())))
        .map(|(r, a)| (r * a.cos(), r * a.sin(), r))
        .collect();
    for (which, height) in stocks.iter().enumerate() {
        for corner in [radius, 0.8] {
            let top = |r: f64| Some(points.iter().filter(|p| p.2 <= r + 1e-9).map(|p| height(p.0, p.1)).max_by(f64::total_cmp));
            let flat = radius - corner;
            let rise = |r: f64| if r <= flat { 0.0 } else { corner - (corner * corner - (r - flat).powi(2)).max(0.0).sqrt() };
            let real = points.iter().map(|p| height(p.0, p.1) - rise(p.2)).fold(f64::NEG_INFINITY, f64::max);
            let got = round_top(top, radius.into(), corner).unwrap().unwrap();
            assert!(got >= real - 1e-9, "stock {which}, corner {corner}: read {got}, the tool stands at {real}");
            assert!(got <= real + 0.25 * corner + 0.02, "stock {which}, corner {corner}: read {got}, the tool stands at {real}");
        }
    }
    // Nothing there, not told, and a flat end.
    assert_eq!(round_top(|_| Some(None), 3.0.into(), 3.0), Some(None));
    assert_eq!(round_top(|_| None, 3.0.into(), 3.0), None);
    assert_eq!(round_top(|r| Some(Some(r)), 3.0.into(), 0.0), Some(Some(3.0)));
}

/// Verify Vera (2026-12-23): between two places a sideways rapid is read at, the ball's tip passes
/// right over a thin ridge that is half a step from both. The reading is held against the ball
/// swept over the half steps, finely, and a rapid too close over the ridge is fed wherever along it
/// the ridge stands.
#[test]
fn a_ridge_between_two_places_read_is_not_taken_for_lower_than_it_is() {
    const TOP: f64 = 5.0;
    for (radius, corner) in [(6.35, 6.35), (12.7, 12.7), (12.7, 3.0), (6.35, 0.0)] {
        // A ridge along Y at `at`, thinner than anything.
        let ridge = |at: f64| move |x: f64, _y: f64, r: f64| Some(Some(if (x - at).abs() <= r { TOP } else { 0.0 }));
        let flat = radius - corner;
        let rise = |out: f64| if out <= flat { 0.0 } else { corner - (corner * corner - (out - flat).powi(2)).max(0.0).sqrt() };
        // Places read `radius` apart, as along a rapid: the tool's axis anywhere within half a step
        // of the middle one is never taken for lower than the highest of the three.
        let half = 0.5 * radius;
        for k in 0..=60 {
            let at = f64::from(k) * 0.02 * (radius + half);
            let real = (0..=1000)
                .map(|j| (at - half * (f64::from(j) / 500.0 - 1.0)).abs())
                .filter(|out| *out <= radius)
                .map(|out| TOP - rise(out))
                .fold(0.0, f64::max);
            let tops = StockTops::GivenRound(Box::new(ridge(at)), corner);
            let read = |x: f64| tops.near(x, 0.0, Reach::from(radius).along(half)).flatten().unwrap();
            let got = [-radius, 0.0, radius].map(read).into_iter().fold(0.0, f64::max);
            assert!(got >= real - 1e-9, "ridge at {at}, tool {radius}: read {got}, the tool stands at {real}");
            // The rapid's own way, level and slanted, passing just too close over the ridge: fed.
            for drop in [0.0, 2.0, 5.0, 12.0, -5.0] {
                let near = (0..=4000)
                    .map(|j| f64::from(j) / 4000.0)
                    .map(|t| ((4.0 * t - 2.0) * radius - at, t))
                    .filter(|(out, _)| out.abs() <= radius)
                    .map(|(out, t)| rise(out.abs()) - t * drop)
                    .fold(f64::INFINITY, f64::min);
                let from = TOP + SIDEWAYS_CLEAR - 0.01 - near;
                let mut moves = vec![rapid([-2.0 * radius, 0.0, from]), rapid([2.0 * radius, 0.0, from - drop])];
                let fed = feed_into_stock(&mut moves, &tops, radius, FINISH_FROM, 1000.0, 300.0);
                assert!(fed.changed > 0, "ridge at {at}, tool {radius} (corner {corner}), {drop} down: {moves:?}");
            }
        }
    }
}

/// A rapid across a face of the blank no tool has cut keeps the .1 in a rapid down does; across a
/// cut one it keeps [`SIDEWAYS_CLEAR`].
#[test]
fn a_rapid_across_a_raw_face_keeps_a_tenth_of_an_inch() {
    let flat = || Box::new(|_: f64, _: f64, _: f64| Some(Some(5.0)));
    let across = |tops: &StockTops<'_>, over: f64| {
        let mut moves = vec![rapid([0.0, 0.0, 5.0 + over]), rapid([20.0, 0.0, 5.0 + over])];
        feed_into_stock(&mut moves, tops, 3.0, FINISH_FROM, 1000.0, 300.0);
        // The straight rapid is still there: neither fed nor taken up and over.
        let (at, last) = (moves[moves.len() - 2].to, moves.last().unwrap());
        last.kind == MoveKind::Rapid && at == [0.0, 0.0, 5.0 + over]
    };
    let (raw, cut) = (StockTops::GivenRaw(flat()), StockTops::Given(flat()));
    assert!(across(&raw, PLUNGE_FROM + 0.01) && !across(&raw, PLUNGE_FROM - 0.01));
    assert!(across(&cut, SIDEWAYS_CLEAR + 0.01) && !across(&cut, SIDEWAYS_CLEAR - 0.01));
}

/// A low hop's way across is a feed: a machine's rapid goes at 45 degrees first and then along one
/// axis, into a boss the straight line passes (Verify Vera, 2026-12-23: from X0 Y0 to X2 Y.6 with a
/// 1/4 in ball, a 1/2 in boss at X.75 Y.75). Up and down stay rapids, a way across at the link height
/// too, and so does nothing else change.
#[test]
fn a_low_hop_crosses_at_a_feed_beside_a_boss() {
    let inch = 25.4;
    let link = |to: [f64; 3]| Move { role: MoveRole::Link, ..rapid(to) };
    let ends = [[0.0, 0.0], [2.0 * inch, 0.6 * inch]];
    let boss = |p: [f64; 2]| (p[0] - 0.75 * inch).hypot(p[1] - 0.75 * inch) - 0.375 * inch;
    let along = |a: [f64; 2], b: [f64; 2]| {
        (0..=100).map(|k| f64::from(k) / 100.0).map(|t| boss([a[0] + t * (b[0] - a[0]), a[1] + t * (b[1] - a[1])])).fold(f64::INFINITY, f64::min)
    };
    // The line clears the boss; the rapid's own way does not.
    let bend = [0.6 * inch, 0.6 * inch];
    assert!(along(ends[0], ends[1]) > 0.1 * inch && along(ends[0], bend).min(along(bend, ends[1])) < -0.2 * inch);
    let hop = vec![rapid([0.0, 0.0, 20.0]), link([0.0, 0.0, 2.0]), link([ends[1][0], ends[1][1], 2.0]), link([ends[1][0], ends[1][1], 1.0])];
    let tops = StockTops::Given(Box::new(|_, _, _| Some(None)));
    let mut moves = hop.clone();
    feed_into_stock(&mut moves, &tops, 0.125 * inch, FINISH_FROM, 1143.0, 300.0);
    assert_eq!(moves.len(), hop.len());
    assert_eq!((&moves[2].kind, moves[2].feed, moves[2].role), (&MoveKind::Linear, hop::link_feed(1143.0), MoveRole::Link));
    assert!([0, 1, 3].iter().all(|k| moves[*k] == hop[*k]), "{moves:?}");
    // At the link height it was a rapid and stays one.
    let mut high = vec![rapid([0.0, 0.0, 20.0]), rapid([50.0, 10.0, 20.0])];
    feed_into_stock(&mut high, &tops, 0.125 * inch, FINISH_FROM, 1143.0, 300.0);
    assert_eq!(high[1].kind, MoveKind::Rapid);
    // Over stock in the way: up, across at a feed, down.
    let wall = StockTops::Given(Box::new(|x: f64, _, r: f64| Some(Some(if (x - 25.0).abs() <= r { 10.0 } else { 0.0 }))));
    // The link height here too far up to be the quicker way.
    let mut moves = hop;
    moves[0].to[2] = 400.0;
    feed_into_stock(&mut moves, &wall, 0.125 * inch, FINISH_FROM, 1143.0, 300.0);
    let mut at = moves[0].to;
    for m in &moves[1..] {
        let sideways = (m.to[0] - at[0]).hypot(m.to[1] - at[1]) > 1e-9;
        assert!(!sideways || (m.kind == MoveKind::Linear && m.to[2] >= 10.0 + SIDEWAYS_CLEAR), "{moves:?}");
        at = m.to;
    }
}

/// Part 10's pocket floors (2026-12-26): a 1/8 ball with .500 flutes ran through a strip .53 tall
/// no roughing took, and each way up to the link over it was two rapids. The second read as a
/// rapid through stock .45 in deep: 87 red lines on a toolpath that only lifted out of its cut. It
/// is one rapid, and what is really wrong, the shank rubbing the strip, is still said.
#[test]
fn a_ball_lifts_out_of_a_strip_taller_than_its_flutes_in_one_rapid() {
    const IN: f64 = 25.4;
    let link = |to: [f64; 3]| Move { role: MoveRole::Link, ..rapid(to) };
    let cut = |to: [f64; 3]| Move { kind: MoveKind::Linear, feed: 1000.0, ..rapid(to) };
    let (r, floor, top) = (0.0625 * IN, 0.47 * IN, IN);
    let strip = StockTops::Given(Box::new(move |_, y: f64, r: f64| Some(if y >= -r { Some(top) } else { None })));
    // In from open air, through the strip, a low hop over to the next pass and back out.
    let hop = floor + 1.0;
    let mut moves = vec![
        rapid([0.0, -5.0, 40.0]),
        rapid([0.0, -5.0, floor]),
        cut([0.0, 20.0, floor]),
        link([0.0, 20.0, hop]),
        link([0.3, 20.0, hop]),
        link([0.3, 20.0, floor]),
        cut([0.3, -5.0, floor]),
        rapid([0.3, -5.0, 40.0]),
    ];
    feed_into_stock(&mut moves, &strip, r, FINISH_FROM, 1000.0, 300.0);
    // A hop cut short at a jaw goes on up to the link height: that is one rapid too.
    let mut jaw = vec![rapid([0.0, 0.0, 40.0]), cut([0.0, 0.0, floor]), link([0.0, 0.0, hop]), rapid([0.0, 0.0, 40.0]), rapid([9.0, 0.0, 40.0])];
    feed_into_stock(&mut jaw, &StockTops::Given(Box::new(|_, _, _| Some(None))), r, FINISH_FROM, 1000.0, 300.0);
    assert_eq!(jaw.iter().map(|m| m.to[2]).collect::<Vec<_>>(), [40.0, floor, 40.0, 40.0]);
    let up = |w: &[Move]| w[1].kind == MoveKind::Rapid && w[1].to[..2] == w[0].to[..2] && w[1].to[2] > w[0].to[2];
    assert!(moves.windows(3).all(|w| !(up(&w[..2]) && up(&w[1..]))), "{moves:?}");
    assert!(moves.windows(2).any(|w| up(w) && w[1].to[2] > top), "it still goes over the strip: {moves:?}");

    let mut tool: solidcraft_doc::manufacture::model::Tool = serde_json::from_value(end_mill()).unwrap();
    tool.kind = solidcraft_doc::manufacture::model::ToolKind::BallEndMill;
    (tool.diameter, tool.shaft_diameter, tool.corner_radius) = (2.0 * r, 2.0 * r, r);
    (tool.flute_length, tool.shoulder_length) = (0.5 * IN, 0.5 * IN);
    let toolpath = Toolpath {
        operation: "floor".into(),
        tool: "T1".into(),
        spindle_rpm: 10000.0,
        coolant: solidcraft_doc::manufacture::model::Coolant::Flood,
        work_plane: None,
        moves,
        findings: Vec::new(),
        control_profile: None,
    };
    let mut stock = solidcraft_cam_sim::DexelStock::boxed([-4.0, 0.0, 0.0], [4.0, 30.0, top], 0.25).unwrap();
    let report = solidcraft_cam_sim::simulate(&toolpath, &tool, &mut stock, &solidcraft_cam_sim::SimOptions::default()).unwrap();
    let rapids = report.events.iter().filter(|e| matches!(e.kind, solidcraft_cam_sim::EventKind::RapidIntoStock { .. })).count();
    assert_eq!(rapids, 0, "{:?}", report.events);
    assert!(
        report.events.iter().any(|e| matches!(e.kind, solidcraft_cam_sim::EventKind::StockCollision { part: solidcraft_cam_sim::ToolPart::Shank })),
        "the shank rubs"
    );
}

/// A block `tall` high from 2 off the tool's center in y, the rest flat at 0.
fn block_beside(tall: f64) -> StockTops<'static> {
    StockTops::Given(Box::new(move |_, y, r| Some(Some(if y + r >= 2.0 { tall } else { 0.0 }))))
}

/// A shank 3 round from 8 over the tip and a holder 10 round from 30 over it, on a cutter 1 round.
fn shank_and_holder<'a>(cutter: &'a StockTops<'a>) -> StockTops<'a> {
    StockTops::WholeTool { cutter, wider: vec![(8.0, 2.0), (30.0, 9.0)], highest: None }
}

/// Stock beside the cutter that only the wider shank or the holder would meet stops a rapid down
/// where that part is still over it, and lifts a rapid across until it is; stock they just clear
/// changes nothing.
#[test]
fn a_finishs_rapids_see_stock_only_the_shank_or_the_holder_would_meet() {
    let line = |to: [f64; 3]| Move { kind: MoveKind::Linear, feed: 1000.0, ..rapid(to) };
    let down = |tall: f64, y: f64| {
        let mut moves = vec![rapid([0.0, y, 90.0]), rapid([0.0, y, 5.0]), line([0.0, y, 4.0]), line([-9.0, y, 4.0])];
        let fed = feed_into_stock(&mut moves, &shank_and_holder(&block_beside(tall)), 1.0, 2.54, 1000.0, 300.0);
        (fed.changed, moves.iter().filter(|m| m.kind == MoveKind::Rapid).map(|m| m.to[2]).fold(f64::MAX, f64::min))
    };
    // The shank: 20 tall less the 8 it starts at.
    assert_eq!(down(20.0, 0.0), (1, 12.0 + 2.54));
    // Only the holder, 5 farther out: 40 tall less its 30.
    assert_eq!(down(40.0, -5.0), (1, 10.0 + 2.54));
    // Both reach it: whichever asks for more, the shank here.
    assert_eq!(down(40.0, 0.0), (1, 32.0 + 2.54));
    // The shank just over the block with the tip at 5, and the holder over one farther out.
    assert_eq!(down(12.9 - 2.54, 0.0), (0, 5.0));
    assert_eq!(down(34.9 - 2.54, -5.0), (0, 5.0));
    let across = |z: f64| {
        let mut moves = vec![line([-20.0, 0.0, z]), rapid([20.0, 0.0, z])];
        let fed = feed_into_stock(&mut moves, &shank_and_holder(&block_beside(20.0)), 1.0, 2.54, 1000.0, 300.0);
        (fed.changed, moves.iter().map(|m| m.to[2]).fold(f64::MIN, f64::max))
    };
    let (changed, over) = across(11.0);
    assert!(changed > 0 && (12.25..12.26).contains(&over), "{changed} {over}");
    assert_eq!(across(12.26), (0, 12.26));
}

/// A finish beside stock taller than its stick-out, held against the stock check: read for the
/// cutter alone the way down stays a rapid and takes the holder through the stock; read for the
/// whole tool it is fed there, and the check still says that the holder rubs.
#[test]
fn a_finishs_rapid_down_beside_tall_stock_never_takes_the_holder_through_it() {
    use solidcraft_cam_sim::{EventKind, ToolPart};
    let (s, setup_id) = boss();
    let setup = s.doc.manufacture.setup(&setup_id).unwrap();
    let mut tool: solidcraft_doc::manufacture::model::Tool = serde_json::from_value(end_mill()).unwrap();
    tool.kind = solidcraft_doc::manufacture::model::ToolKind::BallEndMill;
    (tool.diameter, tool.shaft_diameter, tool.corner_radius) = (6.0, 6.0, 3.0);
    (tool.flute_length, tool.shoulder_length, tool.body_length) = (10.0, 10.0, 10.0);
    let nose = json!({"height": 50.0, "lower_diameter": 28.0, "upper_diameter": 28.0});
    tool.holder = Some(serde_json::from_value(json!({"description": "Holder", "product_id": null, "segments": [nose]})).unwrap());
    let blank = || solidcraft_cam_sim::DexelStock::boxed([0.0, 0.0, 0.0], [40.0, 40.0, 20.0], 0.25).unwrap();
    // The wall is at X 0, the tool a millimetre off it, its tip at 2: the holder is 8 under the top.
    let hits = |whole: bool| {
        let stock = solidcraft_cam_sim::process::InProcessStock { dexels: blank(), frame: solidcraft_math::Rigid3::IDENTITY };
        let left = StockLeft::new(&stock, setup, None).unwrap();
        let cutter = StockTops::Left(&left);
        let line = |to: [f64; 3]| Move { kind: MoveKind::Linear, feed: 1000.0, ..rapid(to) };
        let mut moves = vec![rapid([-4.0, 10.0, 60.0]), rapid([-4.0, 10.0, 2.0]), line([-4.0, 30.0, 2.0]), rapid([-4.0, 30.0, 60.0])];
        let wider = if whole { wider_parts(&tool) } else { Vec::new() };
        let tops = StockTops::WholeTool { cutter: &cutter, wider, highest: None };
        feed_into_stock(&mut moves, &tops, 3.0, FINISH_FROM, 1000.0, 300.0);
        let toolpath = Toolpath {
            operation: "finish".into(),
            tool: "T1".into(),
            spindle_rpm: 10000.0,
            coolant: solidcraft_doc::manufacture::model::Coolant::Flood,
            work_plane: None,
            moves,
            findings: Vec::new(),
            control_profile: None,
        };
        let report = solidcraft_cam_sim::simulate(&toolpath, &tool, &mut blank(), &solidcraft_cam_sim::SimOptions::default()).unwrap();
        let count = |kind: EventKind| report.events.iter().filter(|e| e.kind == kind).count();
        (count(EventKind::RapidIntoStock { part: ToolPart::Holder }), count(EventKind::StockCollision { part: ToolPart::Holder }))
    };
    let (rapids, _) = hits(false);
    assert!(rapids > 0, "the holder goes through the stock at a rapid, or this shows nothing");
    let (rapids, rubs) = hits(true);
    assert!(rapids == 0 && rubs > 0, "{rapids} rapids and {rubs} feeds through the stock");
}

/// The end's rise of a ball lowers what stands under the ball, never what the shank or holder would
/// meet; no part is looked under that starts over all the stock; stock that can't be told there is
/// never taken for clear.
#[test]
fn a_part_over_the_cutter_is_flat_and_is_not_looked_under_over_all_the_stock() {
    let ball = StockTops::GivenRound(Box::new(|_, y, r| Some(Some(if y + r >= 2.0 { 20.0 } else { 0.0 }))), 1.0);
    let read = |tops: &StockTops<'_>| (tops.near(0.0, 0.0, 1.0), tops.near_whole(0.0, 0.0, 1.0));
    assert_eq!(read(&shank_and_holder(&ball)), (Some(Some(12.0)), Some(Some(12.0))));
    let seen = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let note = seen.clone();
    let flat = StockTops::Given(Box::new(move |_, _, r| {
        note.borrow_mut().push(r);
        Some(Some(0.0))
    }));
    let tops = StockTops::WholeTool { cutter: &flat, wider: vec![(8.0, 2.0), (30.0, 9.0)], highest: Some(20.0) };
    assert_eq!(tops.near(0.0, 0.0, 1.0), Some(Some(0.0)));
    assert_eq!(*seen.borrow(), [1.0, 3.0], "the cutter and the shank, not the holder");
    let far = StockTops::Given(Box::new(|_, _, r| (r < 5.0).then_some(Some(0.0))));
    let mut moves = vec![rapid([0.0, 0.0, 90.0]), rapid([0.0, 0.0, 5.0])];
    feed_into_stock(&mut moves, &shank_and_holder(&far), 1.0, 2.54, 1000.0, 300.0);
    assert_eq!(moves[1].kind, MoveKind::Linear, "{moves:?}");
}

/// Only what reaches farther out than all under it counts, from where it starts.
#[test]
fn the_wider_parts_of_a_tool_are_its_shank_and_the_holders_steps() {
    let mut tool: solidcraft_doc::manufacture::model::Tool = serde_json::from_value(end_mill()).unwrap();
    (tool.diameter, tool.shaft_diameter, tool.flute_length, tool.shoulder_length, tool.body_length) = (6.0, 10.0, 12.0, 12.0, 40.0);
    let step = |height: f64, lower: f64, upper: f64| json!({"height": height, "lower_diameter": lower, "upper_diameter": upper});
    tool.holder = Some(
        serde_json::from_value(
            json!({"description": "Holder", "product_id": null, "segments": [step(5.0, 20.0, 20.0), step(30.0, 16.0, 16.0), step(9.0, 50.0, 50.0)]}),
        )
        .unwrap(),
    );
    // The shank, the holder's nose and its flange; not the slimmer body between them.
    assert_eq!(wider_parts(&tool), [(12.0, 2.0), (40.0, 7.0), (75.0, 22.0)]);
    (tool.shaft_diameter, tool.holder) = (6.0, None);
    assert_eq!(wider_parts(&tool), []);
}

/// With no roughing before it, a hop between two passes meets the blank as it came: said, though a
/// hop past what a roughing leaves beside it is not.
#[test]
fn a_low_hop_through_the_blank_itself_says_no_roughing_has_been() {
    let link = |to: [f64; 3]| Move { role: MoveRole::Link, ..rapid(to) };
    let hop = || vec![rapid([0.0, 0.0, 20.0]), link([0.0, 0.0, 2.0]), link([10.0, 0.0, 2.0]), link([10.0, 0.0, 1.0])];
    let flat = || Box::new(|_: f64, _: f64, _: f64| Some(Some(8.0)));
    let said = |tops: &StockTops<'_>| feed_into_stock(&mut hop(), tops, 3.0, FINISH_FROM, 1000.0, 300.0).through.is_some();
    assert!(said(&StockTops::GivenRaw(flat())));
    assert!(!said(&StockTops::Given(flat())));
}

/// A face of the blank is told from one a tool has cut in any view: straight down, from the side
/// and tilted; a blank that can't be told, or one sawn by hand on the way, is raw everywhere.
#[test]
fn a_face_of_the_blank_is_told_from_a_cut_one() {
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 40, "width": 30, "height": 20, "corner": [0, 0, 0], "operation": "new", "body_name": "Part"}));
    run(
        &mut s,
        "cam.setup.create",
        json!({"op_number": 10, "part_bodies": ["Part"], "stock": {"kind": "box", "min": [0, 0, 0], "max": [40, 30, 20]}}),
    );
    let mut setup = s.doc.manufacture.setups[0].clone();
    let blank = |setup: &Setup, z: [f64; 3], x: [f64; 3]| Blank::of(setup, &plane_frame(&setup.wcs, Some(([0.0; 3], x, z))).unwrap());
    let down = blank(&setup, [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]).unwrap();
    assert!(down.may_be(20.0, 5.0, 5.0, 3.0) && !down.may_be(19.9, 5.0, 5.0, 3.0));
    // From the front (Y = 0): the face is at 0, what is behind it lower.
    let side = blank(&setup, [0.0, -1.0, 0.0], [1.0, 0.0, 0.0]).unwrap();
    assert!(side.may_be(0.0, 5.0, 5.0, 3.0) && !side.may_be(-0.1, 5.0, 5.0, 3.0));
    // Tipped 22.2 degrees about Y: the top climbs across the view, and a disc of 3 takes in as much
    // lower a place of it as it reaches.
    let (sin, cos) = 22.2f64.to_radians().sin_cos();
    let tipped = blank(&setup, [sin, 0.0, cos], [cos, 0.0, -sin]).unwrap();
    // The blank's top at (20, 15, 20), in the view.
    let (x, z) = (20.0 * cos - 20.0 * sin, 20.0 * sin + 20.0 * cos);
    let lower = 3.0 * sin / cos;
    assert!(tipped.may_be(z, x, 15.0, 0.0) && !tipped.may_be(z - 0.1, x, 15.0, 0.0));
    assert!(tipped.may_be(z - lower, x, 15.0, 3.0) && !tipped.may_be(z - lower - 0.1, x, 15.0, 3.0));
    assert!(Blank::Unknown.may_be(-100.0, 0.0, 0.0, 1.0));
    // A bar: its end is told, its side is not.
    setup.stock =
        serde_json::from_value(serde_json::json!({"kind": "cylinder", "center": [0, 0, 0], "radius": 10.0, "z_min": 0.0, "z_max": 20.0})).unwrap();
    let end = blank(&setup, [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]).unwrap();
    assert!(end.may_be(20.0, 0.0, 0.0, 3.0) && !end.may_be(19.9, 0.0, 0.0, 3.0));
    assert!(blank(&setup, [0.0, -1.0, 0.0], [1.0, 0.0, 0.0]).is_none());
}

/// The area of a counter-clockwise outline of lines.
fn area(regions: &[Region2]) -> f64 {
    regions.iter().flat_map(|g| &g.outer.segs).map(|s| 0.5 * (s.start().x * s.end().y - s.end().x * s.start().y)).sum()
}

/// On a tilted plane the stock is what stands in the band of heights asked, not the box round the
/// tilted stock: a cube seen along its own diagonal is a point at the top, a triangle a little
/// under it, and a hexagon at its middle.
#[test]
fn a_tilted_stock_is_read_as_its_own_shape_not_the_box_round_it() {
    let n = 1.0 / 3f64.sqrt();
    let h = 1.0 / 2f64.sqrt();
    // The origin at the cube's top corner, Z along the diagonal.
    let plane = ([10.0, 10.0, 10.0], [h, -h, 0.0], [n, n, n]);
    let cube = Stock::Box { min: [0.0; 3], max: [10.0; 3], tenon: None };
    let p = StockPrism::of(&cube, Some(&plane)).unwrap();
    assert!(p.top.abs() < 1e-9);
    // `d` under the corner the cut is a triangle with sides d·√6: area (√3/4)·6d².
    for d in [1.0, 3.0, 5.0] {
        let got = area(&p.section(-d, 0.0, 0.1).unwrap());
        assert!((got - 3f64.sqrt() * 1.5 * d * d).abs() < 1e-6, "{d}: {got}");
    }
    // Every height at once: the cube's shadow, √3 of a face.
    let all = area(&p.section(-20.0, 0.0, 0.1).unwrap());
    assert!((all - 100.0 * 3f64.sqrt()).abs() < 1e-6, "{all}");
    assert!(p.section(0.5, 1.0, 0.1).unwrap().is_empty());
    // A bar on its side reads at least its own rectangle, and no more than 1% wider.
    let bar = Stock::Cylinder { center: [0.0, 0.0, 0.0], radius: 5.0, z_min: 0.0, z_max: 40.0 };
    let side = ([0.0, 0.0, 0.0], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]);
    let got = area(&StockPrism::of(&bar, Some(&side)).unwrap().section(-20.0, 20.0, 0.1).unwrap());
    assert!((400.0 - 1e-6..404.0).contains(&got), "{got}");
}

/// Finn's pocket (2026-12-22): its floor picked alone, 3D Adaptive cuts the pocket from the top
/// down to its floor, not nothing.
#[test]
fn adaptive_roughing_on_a_picked_pocket_floor_clears_the_pocket() {
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 60, "width": 60, "height": 20, "corner": [0, 0, 0], "operation": "new", "body_name": "Part"}));
    run(
        &mut s,
        "solid.cylinder",
        json!({"radius": 20, "height": 6, "base": [30, 30, 20], "axis": [0, 0, -1], "operation": "cut", "targets": ["Part"]}),
    );
    run(&mut s, "cam.tools.add", json!({"tools": [end_mill()]}));
    let setup =
        run(&mut s, "cam.setup.create", json!({"op_number": 10, "part_bodies": ["Part"], "stock_around": {"side": 2.0, "top": 1.0, "bottom": 0.0}}))
            ["setup"]
            .clone();
    let floor = {
        let st = s.world_state().unwrap();
        let b = st.body("Part").unwrap();
        let names = solidcraft_doc::naming::face_names(b);
        let at = (0..names.len())
            .find(|i| {
                matches!(solidcraft_kernel::face_surface(&b.body, *i), Some(FaceSurface::Plane { normal, point })
                    if normal.z.abs() > 0.99 && (point.z - 14.0).abs() < 1e-9)
            })
            .expect("the pocket has a floor");
        format_geometry_ref("Part", &names[at])
    };
    let mut kind = adaptive(json!([]));
    kind["faces"] = json!([floor]);
    kind["passes"]["bottom"] = json!(14.0);
    let op = add_op(&mut s, setup.as_str().unwrap(), kind);
    let (t, _) = made(&s, &op).unwrap().expect("a 3D strategy");
    let cuts = t.moves.iter().filter(|m| matches!(m.kind, MoveKind::Linear | MoveKind::Arc { .. }));
    let lowest = cuts.map(|m| m.to[2]).fold(f64::INFINITY, f64::min);
    assert!((14.0..=14.0 + 2.0 * 0.1 + 1e-6).contains(&lowest), "the floor at 14 is cleared, got {lowest}");
}

/// A step in the front of a 2 x 2 x 1 in block, roughed from above, then finished from the front
/// (the trunnion at 90 degrees) with a 1/4 ball. The stock the roughing left is read in that view:
/// each way down feeds only the last bit over it. The read was refused at exactly 90 degrees, so
/// all of them fed from in front of the raw block: 12.7 in of straight down on this part, and
/// hours on one part (2026-12-23). No rapid goes into the stock the roughing left.
#[test]
fn a_finish_from_the_side_reads_the_stock_the_roughing_left() {
    const IN: f64 = 25.4;
    // How much the roughing leaves on the step's wall, half an inch behind the front.
    let (wall, left) = (-0.5 * IN, 0.01 * IN);
    let mut s = Session::default();
    run(
        &mut s,
        "solid.box",
        json!({"length": 2.0 * IN, "width": 2.0 * IN, "height": IN, "corner": [0, 0, 0], "operation": "new", "body_name": "Part"}),
    );
    run(
        &mut s,
        "solid.box",
        json!({"length": 1.4 * IN, "width": 0.5 * IN, "height": 0.6 * IN, "corner": [0.3 * IN, 0, 0.4 * IN], "operation": "cut", "targets": ["Part"]}),
    );
    run(&mut s, "document.units", json!({"units": "in"}));
    let mut rougher = end_mill();
    rougher["diameter"] = json!(0.375 * IN);
    rougher["shaft_diameter"] = json!(0.375 * IN);
    let mut ball = end_mill();
    ball["id"] = json!("T2");
    ball["number"] = json!(2);
    ball["kind"] = json!("ball_end_mill");
    ball["diameter"] = json!(0.25 * IN);
    ball["shaft_diameter"] = json!(0.25 * IN);
    ball["corner_radius"] = json!(0.125 * IN);
    run(&mut s, "cam.tools.add", json!({"tools": [rougher, ball]}));
    let setup = run(
        &mut s,
        "cam.setup.create",
        json!({"op_number": 10, "part_bodies": ["Part"], "stock": {"kind": "box", "min": [0, 0, 0], "max": [2.0 * IN, 2.0 * IN, IN]}}),
    )["setup"]
        .as_str()
        .unwrap()
        .to_string();
    let mut toolpath = |tool: &str, kind: Value| -> Toolpath {
        let op = run(
            &mut s,
            "cam.operation.create",
            json!({"setup": setup, "tool": tool, "kind": kind, "spindle_rpm": 8000.0, "cutting_feed": 1000.0, "plunge_feed": 13.0 * IN}),
        )["operation"]
            .as_str()
            .unwrap()
            .to_string();
        run(&mut s, "cam.operation.generate", json!({"operation": op}));
        serde_json::from_value(run(&mut s, "cam.toolpath", json!({"operation": op}))["toolpath"].clone()).unwrap()
    };
    let passes = |top: f64, bottom: f64, stepdown: f64, stepover: f64, left: f64| {
        json!({"top": top, "bottom": bottom, "stepdown": stepdown, "stepover": stepover, "radial_stock_to_leave": left, "axial_stock_to_leave": left,
               "clearance_height": top + 15.0, "retract_height": top + 5.0, "ramp_angle": null, "lead_radius": 0.0})
    };
    toolpath(
        "T1",
        json!({"kind": "three_axis", "strategy": "adaptive3d", "faces": [], "optimal_load": 0.1 * IN, "tolerance": 0.1,
               "boundary": {"boundary": "stock"}, "passes": passes(IN, 0.4 * IN, 0.3 * IN, 0.1 * IN, left)}),
    );
    let t = toolpath(
        "T2",
        json!({"kind": "positional", "origin": [0.0, 0.0, 0.0], "x_axis": [1.0, 0.0, 0.0], "z_axis": [0.0, -1.0, 0.0],
               "strategy": {"strategy": "steep_shallow3d", "faces": [], "boundary": {"boundary": "part"}, "slope": 30f64.to_radians(),
                            "tolerance": 0.01, "passes": passes(0.0, wall, 0.05 * IN, 0.05 * IN, 0.0)}}),
    );
    let unread = |f: &&Finding| matches!(&f.kind, FindingKind::Note { text, .. } if text.contains("could not be read"));
    assert!(t.findings.iter().find(unread).is_none(), "{:?}", t.findings);
    let (mut downs, mut fed, mut lowest) = (0, 0.0, f64::INFINITY);
    let mut at: Option<[f64; 3]> = None;
    // Whether the move before was a rapid: one way down can be fed in two moves.
    let mut rapid = false;
    // The ways down onto the blank's own front, that nothing has cut: a tool's width clear of the
    // step. A blank can stand proud of its size, so the rapid stops a tenth of an inch over it.
    let onto_blank = |to: [f64; 3]| {
        let r = 0.15 * IN;
        to[2] > -0.02 * IN && (to[0] < 0.3 * IN - r || to[0] > 1.7 * IN + r || to[1] < 0.4 * IN - r)
    };
    let mut raw = 0;
    for m in t.moves.iter().filter(|m| !m.kind.is_marker()) {
        if let Some(p) = at
            && m.kind == MoveKind::Linear
            && (m.to[0] - p[0]).hypot(m.to[1] - p[1]) < 1e-9
            && m.to[2] < p[2] - 1e-9
        {
            if onto_blank(m.to) {
                raw += 1;
                assert!(!rapid || p[2] >= PLUNGE_FROM - 1e-6, "a rapid stops {} in over the blank's own face", p[2] / IN);
            } else if m.to[2] < -0.02 * IN {
                downs += 1;
                fed += p[2] - m.to[2];
            }
        }
        if m.kind == MoveKind::Rapid {
            lowest = f64::min(lowest, m.to[2]);
        }
        rapid = m.kind == MoveKind::Rapid;
        at = Some(m.to);
    }
    assert!(downs > 0 && lowest < 0.5 * wall, "it comes down at a rapid into the step: {downs} ways down, lowest rapid {} in", lowest / IN);
    assert!(lowest >= wall + left - 1e-6, "a rapid goes into the stock left on the wall: {} in", lowest / IN);
    assert!(raw > 0, "it cuts the blank's own front too");
    let each = fed / f64::from(downs) / IN;
    assert!(each < 0.08, "{downs} ways down feed {each} in each, {} in in all", fed / IN);
}

/// A cone that came in as two half faces is cut all the way round when an operation names one
/// half: the same toolpath as naming both (SurfCAM comparison, 2026-12-22: half was cut, with no
/// warning).
#[test]
fn a_cone_named_by_one_half_face_is_cut_all_the_way_round() {
    use crate::cmd::manufacture_toolpath::tests::{split_pieces, split_walls};
    let (mut s, setup) = split_walls();
    let halves = split_pieces(&s, true);
    assert!(halves.len() >= 2, "{halves:?}");
    let mut kind = steep_shallow();
    kind["strategy"] = json!("contour3d");
    kind["passes"]["top"] = json!(12.7);
    kind["passes"]["bottom"] = json!(6.35);
    kind["passes"]["stepdown"] = json!(1.0);
    let mut path_of = |faces: &[String]| {
        kind["faces"] = json!(faces);
        let op = add_op(&mut s, &setup, kind.clone());
        made(&s, &op).unwrap().expect("a 3D strategy").0
    };
    let whole = path_of(&halves);
    let st_cuts = |t: &Toolpath| -> Vec<[f64; 3]> {
        t.moves.iter().filter(|m| matches!(m.kind, MoveKind::Linear | MoveKind::Arc { .. })).map(|m| m.to).collect()
    };
    for half in &halves {
        let one = path_of(std::slice::from_ref(half));
        assert_eq!(st_cuts(&one), st_cuts(&whole), "{half}");
    }
    // Both sides of the split: the cuts are centered on the hole across it.
    let xs: Vec<f64> = st_cuts(&whole).iter().map(|p| p[0]).collect();
    let (lo, hi) = xs.iter().fold((f64::MAX, f64::MIN), |(a, b), x| (a.min(*x), b.max(*x)));
    assert!(hi - lo > 1.0, "{lo} to {hi}: cut on one side only");
}

/// The bottom a Flow starts with (`cam.geometry.measure` with `tip_radius`) lets the ball touch the
/// whole of a countersink's cone, whichever half face is asked about (roadblock on a real part,
/// 2026-12-25: the cone's own bottom edge left .009 there, with nothing said).
#[test]
fn a_ball_finishes_a_countersink_from_the_measured_tip_height() {
    use crate::cmd::manufacture_toolpath::tests::{split_pieces, split_walls};
    use solidcraft_cam_surface::flow::SHORT;
    let (mut s, setup) = split_walls();
    let halves = split_pieces(&s, true);
    let r = 0.09375 * 25.4;
    let m = run(&mut s, "cam.geometry.measure", json!({"setup": setup, "refs": halves, "tip_radius": r}));
    let edge = m["items"][0]["z_min"].as_f64().unwrap();
    let low = m["items"][0]["tip_low"].as_f64().unwrap();
    // The cone leans 45 degrees.
    assert!((edge - low - r * (1.0 - std::f64::consts::FRAC_1_SQRT_2)).abs() < 1e-3, "{edge} to {low}");
    assert!((m["items"][1]["tip_low"].as_f64().unwrap() - low).abs() < 1e-6);
    let flat = run(&mut s, "cam.geometry.measure", json!({"setup": setup, "refs": halves, "tip_radius": 0.0}));
    assert!((flat["items"][0]["tip_low"].as_f64().unwrap() - edge).abs() < 1e-3);
    // A pick added to one already measured is measured too, and the first keeps its answer.
    let ask = |s: &mut Session, refs: Vec<&String>| run(s, "cam.geometry.measure", json!({"setup": setup, "refs": refs, "tip_radius": r}));
    let lows = |m: &Value| -> Vec<f64> { m["items"].as_array().unwrap().iter().map(|i| i["tip_low"].as_f64().unwrap()).collect() };
    let one = lows(&ask(&mut s, vec![&halves[1]]));
    let both = lows(&ask(&mut s, vec![&halves[0], &halves[1]]));
    assert_eq!((both[0], both[1]), (low, one[0]));
    assert!(run(&mut s, "cam.geometry.measure", json!({"setup": setup, "refs": halves}))["items"][0].get("tip_low").is_none());

    let mut ball = end_mill();
    for (k, v) in
        [("id", json!("ball")), ("number", json!(9)), ("kind", json!("ball_end_mill")), ("diameter", json!(2.0 * r)), ("corner_radius", json!(r))]
    {
        ball[k] = v;
    }
    run(&mut s, "cam.tools.add", json!({"tools": [ball]}));
    let mut short = |bottom: f64| {
        let passes = json!({"top": 12.7, "bottom": bottom, "stepdown": 1.0, "stepover": 0.25, "radial_stock_to_leave": 0.0, "axial_stock_to_leave": 0.0,
                            "clearance_height": 36.0, "retract_height": 26.0, "ramp_angle": null, "lead_radius": 0.0});
        let kind = json!({"kind": "three_axis", "strategy": "flow3d", "faces": halves, "tolerance": 0.01, "along": "longer", "direction": "both", "passes": passes});
        let op = run(
            &mut s,
            "cam.operation.create",
            json!({"setup": setup, "tool": "ball", "kind": kind, "spindle_rpm": 8000.0, "cutting_feed": 1000.0, "plunge_feed": 300.0}),
        )["operation"]
            .as_str()
            .unwrap()
            .to_string();
        let (t, _) = made(&s, &op).unwrap().expect("a 3D strategy");
        t.findings.iter().any(|f| matches!(&f.kind, FindingKind::LeftUncut { why, .. } if why == SHORT))
    };
    assert!(short(edge), "the cone's own bottom edge stops the ball short");
    assert!(!short(low), "the measured tip height finishes it");
}

/// A finishing pass through stock no roughing took is named with its depth and length, straight
/// down and looked at from the side; what a roughed wall still has on it is not, whichever way the
/// wall runs, nor is the corner a bigger roughing tool could not reach (Verify Vera, 2026-12-23).
#[test]
fn a_finishing_pass_through_stock_no_roughing_took_is_named_and_a_roughed_wall_is_not() {
    use solidcraft_cam_sim::process::{OperationRun, ProcessOptions, SetupRun, StockModel, run};
    use solidcraft_doc::manufacture::model::MoveRole;
    // A .25 ball after the 10 mm roughing tool, .010 and .020 left on.
    const R: f64 = 0.125 * 25.4;
    const FLOOR: f64 = 5.0;
    let (mut s, setup_id) = boss();
    let first = add_op(&mut s, &setup_id, adaptive(json!([])));
    let (made, _) = made(&s, &first).unwrap().expect("a 3D strategy");
    let mfg = &s.doc.manufacture;
    let (si, oi) = mfg.find_operation(&first).unwrap();
    let setup = &mfg.setups[si];
    let tool = mfg.tool(&setup.operations[oi].tool).unwrap();
    let line =
        |kind: MoveKind, role: MoveRole, to: [f64; 3]| Move { kind, role, to, ..Move::arc([0.0; 3], [0.0; 3], [0.0, 0.0, 1.0], true, 500.0, role) };
    let pass = |from: [f64; 3], to: [f64; 3]| [line(MoveKind::Rapid, MoveRole::Link, from), line(MoveKind::Linear, MoveRole::Cut, to)];
    let deepest = |left: &StockLeft<'_>, moves: &[Move]| left.unroughed(moves, R, || false).unwrap();
    // The two walls of the roughed corner: x = 30 and y = 30, or both turned 45 degrees about (0, 0).
    for (turned, leave) in [(false, 0.254), (false, 0.508), (true, 0.254), (true, 0.508)] {
        let place = |p: [f64; 2], z: f64| {
            let k = std::f64::consts::FRAC_1_SQRT_2;
            if turned { [k * (p[0] - p[1]) + 20.0, k * (p[0] + p[1]) - 20.0, z] } else { [p[0], p[1], z] }
        };
        let edge = 30.0 - leave - 5.0;
        let mut moves = Vec::new();
        let mut y = edge;
        while y > -40.0 {
            moves.extend(pass(place([-40.0, y], FLOOR), place([edge, y], FLOOR)));
            y -= 4.0;
        }
        let roughing = Toolpath { moves, findings: Vec::new(), ..made.clone() };
        let options = ProcessOptions { cell: None, model: StockModel::Conservative, ..ProcessOptions::default() };
        let runs = [SetupRun { setup, operations: vec![OperationRun { toolpath: &roughing, tool }] }];
        let stock = run(&runs, &[], &options, &|| false).unwrap();
        let start = StockLeft::new(stock.start(&setup_id).unwrap(), setup, None).unwrap();
        let left = StockLeft::new(stock.after(&setup_id, &first).unwrap(), setup, None).unwrap();
        // Along one wall into the corner and out along the other, touching both.
        let near = 30.0 - R;
        let mut moves = pass(place([5.0, near], FLOOR), place([near, near], FLOOR)).to_vec();
        moves.push(line(MoveKind::Linear, MoveRole::Cut, place([near, 5.0], FLOOR)));
        assert_eq!(deepest(&left, &moves), None, "turned {turned}, {leave} left on");
        let found = deepest(&start, &moves).expect("solid stock, 21 high");
        assert!((found.depth - 16.0).abs() < 0.3 && found.length > 40.0, "{found:?}");
        // The same from the side: 8 mm in from the blank's front, clear of the roughed floor, then
        // under it.
        let side = Some(([0.0; 3], [1.0, 0.0, 0.0], [0.0, -1.0, 0.0]));
        let left = StockLeft::new(stock.after(&setup_id, &first).unwrap(), setup, side).unwrap();
        if !turned {
            assert_eq!(deepest(&left, &pass([0.0, 12.0, -6.0], [22.0, 12.0, -6.0])), None);
        }
        let found = deepest(&left, &pass([0.0, 0.5, -6.0], [22.0, 0.5, -6.0])).expect("under the roughed floor");
        assert!((found.depth - 8.0).abs() < 0.5 && found.length > 20.0 - R, "{found:?}");
        assert!(left.unroughed(&moves, R, || true).is_err(), "stopped, it says nothing is known");
    }
}

/// A 3 x 2 in dome of a 12 in ball and a casting .1 in over it all round, with a Flow finish as the
/// shop runs one: a .375 ball, .0002 in scallops, .0004 in tolerance.
fn casting_dome(x: f64, y: f64) -> (Session, String) {
    const IN: f64 = 25.4;
    let mut s = Session::default();
    for (name, top, over) in [("Part", 2.0, 0.0), ("Casting", 2.1, 0.1)] {
        let (length, width) = ((x + 2.0 * over) * IN, (y + 2.0 * over) * IN);
        run(
            &mut s,
            "solid.box",
            json!({"length": length, "width": width, "height": 3.0 * IN, "corner": [-over * IN, -over * IN, 0], "operation": "new", "body_name": name}),
        );
        run(
            &mut s,
            "solid.sphere",
            json!({"radius": 12.0 * IN, "center": [0.5 * x * IN, 0.5 * y * IN, (top - 12.0) * IN], "operation": "intersect", "targets": [name]}),
        );
    }
    run(&mut s, "document.units", json!({"units": "in"}));
    let mut ball = end_mill();
    for (k, v) in [
        ("kind", json!("ball_end_mill")),
        ("diameter", json!(0.375 * IN)),
        ("shaft_diameter", json!(0.375 * IN)),
        ("corner_radius", json!(0.1875 * IN)),
    ] {
        ball[k] = v;
    }
    run(&mut s, "cam.tools.add", json!({"tools": [ball]}));
    let setup =
        run(&mut s, "cam.setup.create", json!({"op_number": 10, "part_bodies": ["Part"], "stock": {"kind": "body", "body": "Casting"}}))["setup"]
            .as_str()
            .unwrap()
            .to_string();
    let dome = {
        let st = s.world_state().unwrap();
        let b = st.body("Part").unwrap();
        let names = solidcraft_doc::naming::face_names(b);
        let round = (0..names.len()).find(|i| matches!(solidcraft_kernel::face_surface(&b.body, *i), Some(FaceSurface::Sphere { .. }))).unwrap();
        format_geometry_ref("Part", &names[round])
    };
    let passes = json!({"top": 2.2 * IN, "bottom": 0.0, "stepdown": 1.0, "stepover": 0.0173 * IN, "radial_stock_to_leave": 0.0, "axial_stock_to_leave": 0.0,
                        "clearance_height": 3.0 * IN, "retract_height": 2.5 * IN, "ramp_angle": null, "lead_radius": 0.0});
    let op = add_op(
        &mut s,
        &setup,
        json!({"kind": "three_axis", "strategy": "flow3d", "faces": [dome], "along": "longer", "cusp": 0.0002 * IN,
                                           "tolerance": 0.0004 * IN, "direction": "both", "passes": passes}),
    );
    (s, op)
}

/// George, 2026-12-24: "Stop still doesn't work." The part's facets are made to an eighth of the
/// tolerance, seconds of work on a casting, and nothing in that listened: a stop set before the
/// part is read ends the reading there, with no facets kept or taken for the part.
#[test]
fn a_stop_ends_the_reading_of_the_part() {
    use std::time::{Duration, Instant};
    let (s, _) = casting_dome(2.0, 1.0);
    let st = s.world_state().unwrap();
    let body = &st.body("Part").unwrap().body;
    let frame = SurfaceFrame::new([0.0; 3], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]).unwrap();
    // As fine as a face's facets go, so the press comes while the kernel is still making them.
    let read = || facets_of(&[(body, Vec::new())], &frame, 1.0e-5 * 25.4, None).map(|(f, ..)| f);
    let stop = solidcraft_kernel::Stop::new();
    let (refused, lag) = std::thread::scope(|scope| {
        let reading = scope.spawn(|| (stop.within(read).err(), Instant::now()));
        std::thread::sleep(Duration::from_millis(20));
        let pressed = Instant::now();
        stop.stop();
        let (refused, ended) = reading.join().unwrap();
        (refused, ended.saturating_duration_since(pressed))
    });
    // It is the kernel that ends, not the look at its facets once they are all made.
    let ends = solidcraft_kernel::KernelError::Stopped("mesh cancelled".into()).to_string();
    assert_eq!(refused, Some(ends));
    assert!(lag < Duration::from_secs(1), "ended {lag:?} after the press");
    // Nothing of it was kept.
    assert!(read().is_ok());
}

#[test]
#[ignore = "timing, prints only"]
fn how_long_a_stop_takes() {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{Duration, Instant};
    let v = |k: &str, d: f64| std::env::var(k).ok().and_then(|v| v.parse().ok()).unwrap_or(d);
    let mut at = v("FROM", 0.1);
    loop {
        // A session of its own each time: nothing kept from the last one.
        let (mut s, op) = casting_dome(v("X", 6.0), v("Y", 4.0));
        // Rounds on the part and the casting, which make many facets.
        for (name, more) in [("Part", 0.0), ("Casting", 0.05)] {
            for n in 0..v("ROUNDS", 0.0) as usize {
                let at = [(0.5 + (n % 6) as f64) * 25.4, (0.5 + (n / 6) as f64) * 25.4, 2.0 * 25.4];
                run(&mut s, "solid.sphere", json!({"radius": (0.4 + more) * 25.4, "center": at, "operation": "join", "targets": [name]}));
            }
        }
        let stop = AtomicBool::new(false);
        let job = crate::cmd::manufacture_toolpath::begin_generate(&s, &json!({"operation": op})).unwrap();
        let began = Instant::now();
        let (took, done) = std::thread::scope(|scope| {
            let h = scope.spawn(|| {
                let r = job.run(&stop, &|_, _| {});
                (Instant::now(), r.stopped.len())
            });
            std::thread::sleep(Duration::from_secs_f64(at));
            stop.store(true, Ordering::Relaxed);
            let pressed = Instant::now();
            let (end, n) = h.join().unwrap();
            if n == 0 {
                println!("LAG the whole of it: {:.2} s", (end - began).as_secs_f64());
            }
            (end.checked_duration_since(pressed).unwrap_or_default().as_secs_f64(), n == 0)
        });
        println!("LAG stop at {at:.2} s: ended {took:.2} s later{}", if done { ", made whole" } else { "" });
        if done {
            break;
        }
        at += v("STEP", 0.5);
    }
}

/// The grid rest roughing asks for goes by the size of the stock and the tolerance alone: none on
/// a small one, a third of a mm on a big one, and none past the most columns.
#[test]
fn a_finer_stock_is_asked_for_where_it_tells_a_finished_wall_and_none_past_the_most_columns() {
    let of = |x: f64, y: f64| {
        let cell = (x * y / 250_000.0).sqrt();
        let dexels = solidcraft_cam_sim::DexelStock::boxed([0.0; 3], [x, y, 10.0], cell).unwrap();
        solidcraft_cam_sim::InProcessStock { dexels, frame: Rigid3::IDENTITY }
    };
    let setup = |x_axis: [f64; 3]| {
        let mut setup = boss().0.doc.manufacture.setups[0].clone();
        (setup.wcs.origin, setup.wcs.x_axis, setup.wcs.z_axis) = ([0.0; 3], x_axis, [0.0, 0.0, 1.0]);
        setup
    };
    let square = setup([1.0, 0.0, 0.0]);
    let asked = |s: &solidcraft_cam_sim::InProcessStock, setup: &Setup| StockLeft::new(s, setup, None).unwrap().finer_cell(0.1);
    assert_eq!(asked(&of(100.0, 100.0), &square), None, "a small one is told as it is");
    let big = of(600.0, 500.0);
    let cell = asked(&big, &square).expect("a finer grid");
    assert!(cell > 0.3 && cell < 0.36, "{cell}");
    let by = StockLeft::new(&big, &square, None).unwrap();
    assert!(!by.tells_walls(0.1));
    assert_eq!(asked(&of(1000.0, 900.0), &square), None, "past the most columns");
    // Turned a tenth of a degree the section is sampled, in more squares than it takes.
    let (sin, cos) = 0.1_f64.to_radians().sin_cos();
    assert_eq!(asked(&big, &setup([cos, sin, 0.0])), None);
}

/// Two picked loops that share an edge: every 3D toolpath cuts the space between them.
#[test]
fn a_boundary_of_loops_that_share_an_edge_is_cut_between_them() {
    let (mut s, setup) = boss();
    let sq = |x0: f64, y0: f64, x1: f64, y1: f64| json!([[x0, y0], [x1, y0], [x1, y1], [x0, y1]]);
    let region = json!({"boundary": "region", "loops": [sq(2.0, 2.0, 38.0, 38.0), sq(2.0, 2.0, 12.0, 38.0)]});
    let mut kind = steep_shallow();
    kind["boundary"] = region;
    for by in ["center", "contact"] {
        kind["boundary_by"] = json!(by);
        let op = add_op(&mut s, &setup, kind.clone());
        let (t, _) = made(&s, &op).unwrap().expect("a 3D strategy");
        let xs: Vec<f64> = t.moves.iter().filter(|m| matches!(m.kind, MoveKind::Linear | MoveKind::Arc { .. })).map(|m| m.to[0]).collect();
        let (lo, hi) = (xs.iter().copied().fold(f64::INFINITY, f64::min), xs.iter().copied().fold(f64::NEG_INFINITY, f64::max));
        assert!(!xs.is_empty() && hi > 30.0, "{by}: nothing was cut");
        assert!(by == "contact" || lo > 12.0 - 0.01, "{by}: the island was cut into, at {lo}");
    }
}

/// A 3D toolpath held in the box round a picked body cuts inside it, each side moved by its own
/// offset, follows that body when it moves or goes, and cuts nothing where nothing is left of the box.
#[test]
fn a_box_round_a_picked_body_holds_the_tool_and_follows_the_body() {
    let (mut s, setup) = boss();
    run(&mut s, "solid.box", json!({"length": 10, "width": 8, "height": 2, "corner": [4, 6, 60], "operation": "new", "body_name": "Mark"}));
    let held = |mut kind: Value, offsets: [f64; 4]| {
        kind["boundary"] = json!({"boundary": "box", "around": {"what": "bodies", "bodies": ["Mark"]}, "offsets": offsets});
        kind
    };
    for kind in [steep_shallow(), adaptive(json!([]))] {
        let op = add_op(&mut s, &setup, held(kind.clone(), [1.0, 2.0, 3.0, 4.0]));
        let (t, _) = made(&s, &op).unwrap().expect("a 3D strategy");
        let cuts = t.moves.iter().filter(|m| matches!(m.kind, MoveKind::Linear | MoveKind::Arc { .. }));
        let b =
            cuts.fold([f64::MAX, f64::MIN, f64::MAX, f64::MIN], |b, m| [b[0].min(m.to[0]), b[1].max(m.to[0]), b[2].min(m.to[1]), b[3].max(m.to[1])]);
        assert!(b[0] > 2.99 && b[1] < 16.01 && b[2] > 2.99 && b[3] < 18.01, "outside its box: {b:?}");
        assert!(b[1] - b[0] > 10.0 && b[3] - b[2] > 10.0, "only part of its box: {b:?}");
        let gone = add_op(&mut s, &setup, held(kind, [0.0, 0.0, -4.0, -4.0]));
        assert!(refused(&s, &gone).contains("nothing is left"));
    }
    let op = s.doc.manufacture.setups[0].operations[0].id.clone();
    let on_screen = |s: &crate::Session| super::super::manufacture_toolpath::shown_toolpaths(s).iter().any(|t| t.operation == op);
    let generated = |s: &mut crate::Session| run(s, "cam.operation.generate", json!({"operation": op}))["generated"][0]["findings"].to_string();
    generated(&mut s);
    assert!(on_screen(&s));
    run(&mut s, "body.rename", json!({"body": "Mark", "name": "Stop"}));
    let kind = serde_json::to_string(&s.doc.manufacture.setups[0].operations[0].kind).unwrap();
    assert!(kind.contains("Stop") && !kind.contains("Mark"), "{kind}");
    generated(&mut s);
    run(&mut s, "solid.remove", json!({"bodies": ["Stop"]}));
    assert!(!on_screen(&s), "still current without the body its box goes round");
    assert!(generated(&mut s).contains("Stop"));
    run(&mut s, "edit.undo", json!({}));
    assert!(!on_screen(&s), "still said to be not made with the body back");
}

/// A 3D toolpath held in a sketch cuts inside it and beside its island, and is out of date when the
/// sketch changes; an open one cuts nothing and says so.
#[test]
fn a_sketched_boundary_holds_the_tool_and_follows_the_sketch() {
    let (mut s, setup) = boss();
    run(&mut s, "sketch.create", json!({"plane": "XY", "name": "Held"}));
    run(&mut s, "sketch.circle.center", json!({"center": [20, 20], "radius": 15}));
    run(&mut s, "sketch.circle.center", json!({"center": [20, 20], "radius": 5}));
    run(&mut s, "sketch.finish", json!({}));
    let sketch = s.world_state().unwrap().sketches.last().unwrap().feature;
    let mut kind = steep_shallow();
    kind["boundary"] = json!({"boundary": "sketch", "sketch_curves": [{"sketch": sketch, "curves": []}], "offset": 1.0});
    let op = add_op(&mut s, &setup, kind);
    let cut = |s: &crate::Session, op: &str| {
        let (t, _) = made(s, op).unwrap().expect("a 3D strategy");
        let away = |m: &Move| ((m.to[0] - 20.0).powi(2) + (m.to[1] - 20.0).powi(2)).sqrt();
        let far = t.moves.iter().filter(|m| matches!(m.kind, MoveKind::Linear | MoveKind::Arc { .. })).map(away);
        far.fold([f64::MAX, f64::MIN], |a, d| [a[0].min(d), a[1].max(d)])
    };
    let [near, far] = cut(&s, &op);
    assert!(near > 3.99 && far < 16.01 && far > 14.0, "{near} to {far}");
    // By where the tool touches, its center may go past the loop: 5 past the boss' corners, which
    // are 7.07 from its middle.
    run(&mut s, "sketch.create", json!({"plane": "XY", "name": "Close"}));
    run(&mut s, "sketch.circle.center", json!({"center": [20, 20], "radius": 8}));
    run(&mut s, "sketch.finish", json!({}));
    let close = s.world_state().unwrap().sketches.last().unwrap().feature;
    let [by_center, by_contact] = ["center", "contact"].map(|by| {
        let mut kind = steep_shallow();
        kind["boundary"] = json!({"boundary": "sketch", "sketch_curves": [{"sketch": close, "curves": []}], "offset": 0.0});
        kind["boundary_by"] = json!(by);
        let op = add_op(&mut s, &setup, kind);
        cut(&s, &op)[1]
    });
    assert!(by_center < 8.01 && by_contact > 11.5 && by_contact < 13.0, "{by_center}, {by_contact}");
    run(&mut s, "cam.operation.generate", json!({"operation": op}));
    let current = |s: &crate::Session| super::super::manufacture_toolpath::shown_toolpaths(s).iter().any(|t| t.operation == op);
    assert!(current(&s));
    run(&mut s, "sketch.edit", json!({"sketch": "Held"}));
    run(&mut s, "sketch.line", json!({"points": [[0, 0], [3, 0]]}));
    run(&mut s, "sketch.finish", json!({}));
    assert!(!current(&s), "still current with its sketch changed");
    assert!(refused(&s, &op).contains("doesn't close"));
}

/// The outline of a picked face holds the tool as the part's own outline does: its center goes past the
/// face by the tool's reach and no further.
#[test]
fn an_outline_of_picked_faces_holds_the_tool_beside_them() {
    let (mut s, setup) = boss();
    let top = {
        let st = s.world_state().unwrap();
        let b = st.body("Part").unwrap();
        let level = |i: &usize| matches!(solidcraft_kernel::face_surface(&b.body, *i), Some(FaceSurface::Plane { normal, point }) if normal.z > 0.99 && (point.z - 20.0).abs() < 1e-9);
        let names = solidcraft_doc::naming::face_names(b);
        (0..names.len()).filter(level).map(|i| format_geometry_ref("Part", &names[i])).collect::<Vec<_>>()
    };
    assert_eq!(top.len(), 1);
    for (kind, past) in [(steep_shallow(), 0.5), (adaptive(json!([])), 1.0)] {
        let mut kind = kind;
        kind["boundary"] = json!({"boundary": "faces", "faces": top});
        let op = add_op(&mut s, &setup, kind);
        let (t, _) = made(&s, &op).unwrap().expect("a 3D strategy");
        let reach = past * end_mill()["diameter"].as_f64().unwrap() + 1.0;
        let cuts: Vec<_> = t.moves.iter().filter(|m| matches!(m.kind, MoveKind::Linear | MoveKind::Arc { .. })).collect();
        let on = |k: usize| cuts.iter().fold([f64::MAX, f64::MIN], |b, m| [b[0].min(m.to[k]), b[1].max(m.to[k])]);
        for [lo, hi] in [on(0), on(1)] {
            assert!(lo > 15.0 - reach && hi < 25.0 + reach && hi - lo > 9.0, "{lo} to {hi}, reach {reach}");
        }
    }
}

/// 3D Adaptive stays out of a loop drawn inside its boundary, whichever way round that loop runs.
#[test]
fn a_3d_adaptive_stays_out_of_a_loop_inside_its_boundary() {
    let (mut s, setup) = boss();
    let mut lengths = Vec::new();
    for turned in [None, Some(false), Some(true)] {
        let mut loops = vec![vec![[-3.0, -3.0], [43.0, -3.0], [43.0, 43.0], [-3.0, 43.0]]];
        let mut inner = vec![[1.0, 12.0], [8.0, 12.0], [8.0, 28.0], [1.0, 28.0]];
        if turned == Some(true) {
            inner.reverse();
        }
        if turned.is_some() {
            loops.push(inner);
        }
        let mut kind = adaptive(json!([]));
        kind["boundary"] = json!({"boundary": "region", "loops": loops});
        let op = add_op(&mut s, &setup, kind);
        let (t, _) = made(&s, &op).unwrap().expect("a 3D strategy");
        let low = t.moves.iter().map(|m| m.to[2]).fold(f64::MAX, f64::min);
        let cut = |m: &&solidcraft_doc::manufacture::model::Move| matches!(m.kind, MoveKind::Linear | MoveKind::Arc { .. }) && m.to[2] < low + 0.01;
        let within = t.moves.iter().filter(cut).filter(|m| m.to[0] > 1.1 && m.to[0] < 7.9 && m.to[1] > 12.1 && m.to[1] < 27.9).count();
        lengths.push(within);
    }
    assert!(lengths[0] > 0 && lengths[1..] == [0, 0], "{lengths:?}");
}

/// A stepdown deeper than the flutes is one red line where the tool steps down a wall, whatever its
/// shape, and one as deep as they are none.
#[test]
fn stepping_down_past_the_flutes_is_said_in_red_in_3d() {
    let deep = |f: &solidcraft_doc::manufacture::model::Finding| match f.kind {
        FindingKind::DeeperThanFlutes { cut, flutes } => Some([cut, flutes]),
        _ => None,
    };
    let mut contour = steep_shallow();
    contour["strategy"] = json!("contour3d");
    for mut kind in [adaptive(json!([])), contour, steep_shallow()] {
        let (mut s, setup) = boss();
        kind["passes"]["stepdown"] = json!(8.0);
        let op = add_op(&mut s, &setup, kind.clone());
        let mut said = |flutes: f64, corner: f64| {
            let tool = &mut std::sync::Arc::make_mut(&mut s.doc_mut().manufacture).tools[0];
            (tool.flute_length, tool.corner_radius) = (flutes, corner);
            let (t, _) = made(&s, &op).unwrap().expect("a 3D strategy");
            assert!(!t.moves.is_empty());
            t.findings.iter().filter_map(deep).collect::<Vec<_>>()
        };
        let deepest = said(4.0, 0.0);
        assert!(matches!(deepest[..], [[cut, 4.0]] if cut > 4.1 && cut <= 8.0 + 1e-6), "{kind}: {deepest:?}");
        assert!(matches!(said(4.0, 1.0)[..], [[cut, 4.0]] if cut > 4.1 && cut <= 8.0 + 1e-6), "{kind}");
        assert_eq!(said(deepest[0][0], 0.0), Vec::<[f64; 2]>::new(), "{kind}");
    }
}

/// A drawn boundary by the contact point: the boss's sides are cut where the tool touches them
/// inside the line, its center a radius past it; the same boundary for the center cuts none of
/// them. A file says which only where it isn't the center.
#[test]
fn a_boundary_by_the_contact_point_cuts_the_walls_that_stand_inside_it() {
    let (mut s, setup) = boss();
    let region = json!({"boundary": "region", "loops": [[[14.0, 14.0], [26.0, 14.0], [26.0, 20.0], [14.0, 20.0]]]});
    let mut kind = steep_shallow();
    kind["boundary"] = region;
    for strategy in ["contour3d", "steep_shallow3d"] {
        kind["strategy"] = json!(strategy);
        let mut sides = |by: Option<&str>| -> Vec<[f64; 3]> {
            let mut kind = kind.clone();
            if let Some(by) = by {
                kind["boundary_by"] = json!(by);
            }
            let op = add_op(&mut s, &setup, kind);
            let (si, oi) = s.doc.manufacture.find_operation(&op).unwrap();
            let saved = serde_json::to_value(&s.doc.manufacture.setups[si].operations[oi]).unwrap().to_string();
            assert_eq!(saved.contains("boundary_by"), by == Some("contact"), "{saved}");
            let (t, _) = made(&s, &op).unwrap().expect("a 3D strategy");
            t.moves
                .iter()
                .filter(|m| matches!(m.kind, MoveKind::Linear | MoveKind::Arc { .. }))
                .map(|m| m.to)
                .filter(|p| off_boss(*p) > 4.9)
                .collect()
        };
        assert!(sides(None).is_empty() && sides(Some("center")).is_empty(), "{strategy}: the center stays inside the line");
        let cut = sides(Some("contact"));
        let far = |k: usize| cut.iter().fold([f64::MAX, f64::MIN], |b, p| [b[0].min(p[k]), b[1].max(p[k])]);
        let ([x0, x1], [y0, y1]) = (far(0), far(1));
        assert!(
            (x0 - 10.0).abs() < 0.1 && (x1 - 30.0).abs() < 0.1 && (y0 - 10.0).abs() < 0.1 && (y1 - 20.0).abs() < 0.2,
            "{strategy}: {x0} {x1} {y0} {y1}"
        );
    }
}

/// Slopes from 85 to 90 degrees finish the boss's sides alone, from 0 to 30 only what is flat, with
/// every strategy that has them; a file says the slopes only where not all of them are asked for.
#[test]
fn a_finish_held_to_steep_or_to_flat_slopes_leaves_the_rest_alone() {
    let (mut s, setup) = boss();
    for strategy in ["steep_shallow3d", "parallel3d"] {
        for (from, to) in [(0.0f64, 90.0f64), (85.0, 90.0), (0.0, 30.0)] {
            let mut kind = steep_shallow();
            kind["strategy"] = json!(strategy);
            if strategy == "parallel3d" {
                kind.as_object_mut().unwrap().remove("slope");
                kind["angle"] = json!(0.0);
            }
            if from > 0.0 {
                kind["slope_from"] = json!(from.to_radians());
            }
            if to < 90.0 {
                kind["slope_to"] = json!(to.to_radians());
            }
            let op = add_op(&mut s, &setup, kind);
            let (si, oi) = s.doc.manufacture.find_operation(&op).unwrap();
            let saved = serde_json::to_value(&s.doc.manufacture.setups[si].operations[oi]).unwrap().to_string();
            assert_eq!([saved.contains("slope_from"), saved.contains("slope_to")], [from > 0.0, to < 90.0], "{saved}");
            let (t, _) = made(&s, &op).unwrap().expect("a 3D strategy");
            let cut: Vec<[f64; 3]> = t.moves.iter().filter(|m| matches!(m.kind, MoveKind::Linear | MoveKind::Arc { .. })).map(|m| m.to).collect();
            // Beside a side, between the plate and the boss's top; on the plate well off the boss; over its top.
            let side = cut.iter().filter(|p| (off_boss(**p) - 5.0).abs() < 0.3 && p[2] > 11.0 && p[2] < 19.0).count();
            let plate = cut.iter().filter(|p| off_boss(**p) > 7.0 && p[2] < 10.2).count();
            // A row over the top may be one straight cut with both its ends past the edge.
            let over_top = |w: &&[Move]| {
                let (a, b) = (w[0].to, w[1].to);
                let level = [a, b].iter().all(|p| (p[2] - 20.0).abs() < 0.2);
                w[1].kind == MoveKind::Linear && level && off_boss([0.5 * (a[0] + b[0]), 0.5 * (a[1] + b[1]), 20.0]) < 4.0
            };
            let top = t.moves.windows(2).filter(over_top).count();
            let what = format!("{strategy} from {from} to {to}: {side} beside, {plate} on the plate, {top} on top");
            assert_eq!([plate > 0, top > 0], [from == 0.0; 2], "{what}");
            // Parallel climbs a side only where its rows cross it.
            assert!(if to < 90.0 { side == 0 } else { side > 0 || strategy == "parallel3d" }, "{what}");
        }
    }
    // A range the wrong way round is refused.
    let mut kind = steep_shallow();
    kind["slope_from"] = json!(1.0);
    kind["slope_to"] = json!(0.5);
    let op = json!({"setup": setup, "tool": "T1", "kind": kind, "spindle_rpm": 8000.0, "cutting_feed": 1000.0, "plunge_feed": 300.0});
    assert!(s.execute("cam.operation.create", &op).is_err());
}

/// A part that ends higher on one side: its walls are cut down to the bottom height all round, or,
/// held to the part, to its own lower edge on each side and the distance typed past it, roughing too,
/// whose own levels are further apart. A file says so only where it is asked for.
#[test]
fn a_cut_held_to_the_part_stops_at_its_lower_edge_on_each_side() {
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 40, "width": 40, "height": 20, "corner": [0, 0, 0], "operation": "new", "body_name": "Part"}));
    run(&mut s, "solid.box", json!({"length": 20, "width": 40, "height": 8, "corner": [20, 0, 0], "operation": "cut", "targets": ["Part"]}));
    run(&mut s, "cam.tools.add", json!({"tools": [end_mill()]}));
    let setup = json!({"op_number": 10, "part_bodies": ["Part"], "stock_around": {"side": 2.0, "top": 1.0, "bottom": 5.0}});
    let setup = run(&mut s, "cam.setup.create", setup)["setup"].as_str().unwrap().to_string();
    for strategy in ["steep_shallow3d", "contour3d", "adaptive3d"] {
        for past in [None, Some(0.0), Some(2.0)] {
            let rough = strategy == "adaptive3d";
            let mut kind = if rough { adaptive(json!([])) } else { steep_shallow() };
            kind["strategy"] = json!(strategy);
            kind["boundary"] = json!({"boundary": "part"});
            (kind["passes"]["bottom"], kind["passes"]["stepdown"]) = (json!(-4.0), json!(if rough { 5.0 } else { 1.0 }));
            if let Some(past) = past {
                kind["past_part"] = json!(past);
            }
            let op = add_op(&mut s, &setup, kind);
            let (si, oi) = s.doc.manufacture.find_operation(&op).unwrap();
            let saved = serde_json::to_value(&s.doc.manufacture.setups[si].operations[oi]).unwrap().to_string();
            assert_eq!(saved.contains("past_part"), past.is_some(), "{saved}");
            let (t, _) = made(&s, &op).unwrap().expect("a 3D strategy");
            // The lowest cut along the middle of each end.
            let lowest = |side: &dyn Fn(f64) -> bool| {
                let near = |p: [f64; 3]| side(p[0]) && p[2] < 19.0;
                let ways = t.moves.windows(2).filter(|w| w[1].kind == MoveKind::Linear && near(w[0].to) && near(w[1].to));
                ways.filter(|w| (w[0].to[2] - w[1].to[2]).abs() < 1e-6).map(|w| w[1].to[2]).fold(f64::INFINITY, f64::min)
            };
            let (low, high) = (lowest(&|x| x < -4.0), lowest(&|x| x > 44.0));
            let want = past.map_or([-4.0; 2], |past| [-past, 8.0 - past]);
            let what = format!("{strategy}, {past:?} past: {low} and {high}, not {want:?}");
            assert!(low >= want[0] - 0.05 && low < want[0] + 1.05 && high >= want[1] - 0.05 && high < want[1] + 1.05, "{what}");
        }
    }
    let mut kind = steep_shallow();
    kind["past_part"] = json!(-1.0);
    let op = json!({"setup": setup, "tool": "T1", "kind": kind, "spindle_rpm": 8000.0, "cutting_feed": 1000.0, "plunge_feed": 300.0});
    assert!(s.execute("cam.operation.create", &op).is_err(), "a distance above the edge is refused");
}

/// Shallow passes that follow the edge go round the boss in loops, not in straight rows across.
#[test]
fn shallow_passes_that_follow_the_edge_go_round_the_boss() {
    let (mut s, setup) = boss();
    let mut round = |follow: bool| {
        let mut kind = steep_shallow();
        if follow {
            kind["shallow_passes"] = json!("follow_edge");
        }
        let op = add_op(&mut s, &setup, kind);
        let (t, _) = made(&s, &op).unwrap().expect("a 3D strategy");
        // Of the feed on the plate: how much runs along Y beside the boss's two sides in X.
        let (mut along, mut all) = (0.0, 0.0);
        for w in t.moves.windows(2).filter(|w| w[1].kind == MoveKind::Linear && w[1].to[2] < 10.2 && w[0].to[2] < 10.2) {
            let (dx, dy) = ((w[1].to[0] - w[0].to[0]).abs(), (w[1].to[1] - w[0].to[1]).abs());
            all += dx.hypot(dy);
            along += dy;
        }
        assert!(all > 100.0, "{follow}: {all} mm on the plate");
        along / all
    };
    let (rows, loops) = (round(false), round(true));
    assert!(rows < 0.4 && loops > 0.4 && loops < 0.6, "straight {rows}, round {loops}");
}

/// Made on a body in place of the part: the cutter goes by that body, and every way from cut to cut
/// goes over the real part too, which stands taller between the two pockets.
#[test]
fn a_finish_on_a_body_in_place_of_the_part_rapids_over_the_real_part() {
    let mut s = Session::default();
    // The same plate twice, two pockets in each 5 deep; between them the real part stands 15 higher.
    for name in ["Part", "Low"] {
        run(&mut s, "solid.box", json!({"length": 80, "width": 40, "height": 10, "corner": [0, 0, 0], "operation": "new", "body_name": name}));
        for x in [5, 50] {
            let pocket = json!({"length": 25, "width": 30, "height": 10, "corner": [x, 5, 5], "operation": "cut", "targets": [name]});
            run(&mut s, "solid.box", pocket);
        }
    }
    run(&mut s, "solid.box", json!({"length": 10, "width": 30, "height": 15, "corner": [35, 5, 10], "operation": "join", "targets": ["Part"]}));
    run(&mut s, "cam.tools.add", json!({"tools": [end_mill()]}));
    let setup = |s: &mut Session, number: u32, part: &str| {
        // No higher than the plate: only the real part itself makes a way between the pockets go high.
        let stock = json!({"kind": "box", "min": [0, 0, 0], "max": [80, 40, 10]});
        run(s, "cam.setup.create", json!({"op_number": number, "part_bodies": [part], "stock": stock}))["setup"].as_str().unwrap().to_string()
    };
    let floors = |s: &Session, body: &str| {
        let st = s.world_state().unwrap();
        let b = st.body(body).unwrap();
        let names = solidcraft_doc::naming::face_names(b);
        let floor = |i: usize| matches!(solidcraft_kernel::face_surface(&b.body, i), Some(FaceSurface::Plane { normal, point }) if normal.z.abs() > 0.99 && (point.z - 5.0).abs() < 1e-9);
        (0..names.len()).filter(|i| floor(*i)).map(|i| format_geometry_ref(body, &names[i])).collect::<Vec<_>>()
    };
    // The retract height clears the low plate, not the real part.
    let parallel = |faces: &[String]| {
        json!({"kind": "three_axis", "strategy": "parallel3d", "faces": faces, "angle": 0.0, "tolerance": 0.05,
               "passes": {"top": 26.0, "bottom": 0.0, "stepdown": 2.5, "stepover": 3.0, "radial_stock_to_leave": 0.0,
                          "axial_stock_to_leave": 0.0, "clearance_height": 50.0, "retract_height": 14.0, "ramp_angle": null, "lead_radius": 0.0}})
    };
    let low = floors(&s, "Low");
    assert_eq!(low.len(), 2);
    let (alone, held) = (setup(&mut s, 50, "Low"), setup(&mut s, 60, "Part"));
    let (alone, held) = (add_op(&mut s, &alone, parallel(&low)), add_op(&mut s, &held, parallel(&low)));
    run(&mut s, "cam.operation.update", json!({"operation": held, "model": {"set": {"bodies": ["Low"], "in_place": true}}}));
    let get = |s: &Session, op: &str| made(s, op).unwrap().unwrap().0;
    // The lowest the tool goes across between the pockets, by anything but a cut.
    let across = |t: &Toolpath| {
        let over = |w: &[Move]| w[0].to[0].min(w[1].to[0]) < 32.0 && w[0].to[0].max(w[1].to[0]) > 48.0;
        t.moves.windows(2).filter(|w| over(w)).map(|w| w[0].to[2].min(w[1].to[2])).fold(f64::INFINITY, f64::min)
    };
    let (alone, on_low) = (get(&s, &alone), get(&s, &held));
    assert!(across(&alone) < 25.0, "with nothing between them it goes over low: {}", across(&alone));
    assert!(across(&on_low) > 25.0 && across(&on_low).is_finite(), "{}", across(&on_low));
    let cuts = |t: &Toolpath| t.moves.iter().filter(|m| m.kind == MoveKind::Linear && (m.to[2] - 5.0).abs() < 0.1).count();
    assert!(cuts(&on_low) > 10 && cuts(&on_low) >= cuts(&alone) * 9 / 10, "{} of {}", cuts(&on_low), cuts(&alone));

    // The part check reads the real part and finds nothing there; a change to either body puts it out of date.
    let kept = run(&mut s, "cam.operation.generate", json!({"operation": held}))["generated"][0]["findings"].to_string();
    assert!(!kept.contains("model_body_left_out"), "{kept}");
    assert!(kept.contains("Made from Low instead of the setup's part"), "{kept}");
    let shown = super::super::manufacture_toolpath::toolpath_of(&s, &s.world_state().unwrap(), &held).unwrap().0;
    let shown = super::super::manufacture_own_model::in_place_lines(&s.doc.manufacture.setups[1], &[(held.clone(), shown)]);
    assert_eq!(shown.len(), 1, "{shown:?}");
    let in_setup = s.doc.manufacture.setups[1].id.clone();
    let said = run(&mut s, "cam.simulate", json!({"setup": in_setup}))["alerts"].to_string().to_lowercase();
    assert!(!said.contains("rapid") && !said.contains("holder"), "{said}");
    let current = |s: &Session| super::super::manufacture_toolpath::shown_toolpaths(s).iter().any(|t| t.operation == held);
    assert!(current(&s));
    for body in ["Low", "Part"] {
        let nick = json!({"length": 2, "width": 2, "height": 2, "corner": [0, 0, 8], "operation": "cut", "targets": [body]});
        run(&mut s, "solid.box", nick);
        assert!(!current(&s), "still current with {body} changed");
        run(&mut s, "cam.operation.generate", json!({"operation": held}));
        assert!(current(&s));
    }

    // A pick on a body that isn't in the model is left out, never found on the one that is.
    let mixed = [low[0].clone(), floors(&s, "Part")[1].clone()];
    run(&mut s, "cam.operation.update", json!({"operation": held, "kind": parallel(&mixed)}));
    let one = get(&s, &held);
    assert!(one.findings.iter().any(|f| matches!(&f.kind, FindingKind::ModelBodyLeftOut { body, .. } if body == "Part")), "{:?}", one.findings);
    assert!(across(&one).is_infinite() && cuts(&one) > 5, "{} {}", across(&one), cuts(&one));
    run(&mut s, "cam.operation.update", json!({"operation": held, "kind": parallel(&mixed[1..])}));
    assert!(refused(&s, &held).contains("none of the picked faces"));
}

/// 3D Adaptive on a slab in place of a part with a post on it: links that would stay down through the
/// post go over it and over the clamp on top of it, and come down onto the cut at the plunge feed.
/// What it leaves is told against the slab, so the post is not said to be left.
#[test]
fn a_roughing_on_a_body_in_place_of_the_part_feeds_down_after_going_over_it() {
    let mut s = Session::default();
    for name in ["Part", "Low"] {
        run(&mut s, "solid.box", json!({"length": 80, "width": 40, "height": 5, "corner": [0, 0, 0], "operation": "new", "body_name": name}));
    }
    run(&mut s, "solid.box", json!({"length": 20, "width": 16, "height": 20, "corner": [30, 12, 5], "operation": "join", "targets": ["Part"]}));
    run(&mut s, "solid.box", json!({"length": 4, "width": 4, "height": 45, "corner": [38, 18, 25], "operation": "new", "body_name": "Clamp"}));
    run(&mut s, "cam.tools.add", json!({"tools": [end_mill()]}));
    let stock = json!({"kind": "box", "min": [0, 0, 0], "max": [80, 40, 10]});
    let params = json!({"op_number": 50, "part_bodies": ["Part"], "stock": stock, "fixture_bodies": ["Clamp"]});
    let setup = run(&mut s, "cam.setup.create", params)["setup"].as_str().unwrap().to_string();
    let mut kind = adaptive(json!([]));
    kind["passes"]["top"] = json!(10.0);
    kind["passes"]["bottom"] = json!(5.0);
    kind["passes"]["stepdown"] = json!(5.0);
    kind["passes"]["retract_height"] = json!(14.0);
    let op = add_op(&mut s, &setup, kind);
    run(&mut s, "cam.operation.update", json!({"operation": op, "model": {"set": {"bodies": ["Low"], "in_place": true}}}));
    let said = run(&mut s, "cam.operation.generate", json!({"operation": op}))["generated"][0]["findings"].to_string();
    assert!(!said.contains("left_uncut") && !said.contains("core_left"), "{said}");
    let t = super::super::manufacture_toolpath::toolpath_of(&s, &s.world_state().unwrap(), &op).unwrap().0;
    // Every point of a move, a millimeter apart, that isn't a cut, and stands lower than it may.
    let at_post = |x: f64, y: f64, by: f64| x > 30.0 - by && x < 50.0 + by && y > 12.0 - by && y < 28.0 + by;
    let (mut over, mut fed) = (0, 0);
    for w in t.moves.windows(2) {
        let (a, b, m) = (w[0].to, w[1].to, &w[1]);
        let along = (b[0] - a[0]).hypot(b[1] - a[1]);
        let cut = m.kind != MoveKind::Rapid && !matches!(m.role, MoveRole::Link | MoveRole::Plunge | MoveRole::Retract);
        if along > 1e-6 && !cut {
            let n = along.ceil() as usize;
            for i in 0..=n {
                let p: [f64; 3] = std::array::from_fn(|k| a[k] + (b[k] - a[k]) * i as f64 / n as f64);
                assert!(!at_post(p[0], p[1], 4.5) || p[2] > 25.0, "through the post at {p:?}: {m:?}");
                let clamp = (p[0] - 40.0).abs() < 6.5 && (p[1] - 20.0).abs() < 6.5;
                assert!(!clamp || p[2] > 70.0, "into the clamp at {p:?}: {m:?}");
                over += usize::from(at_post(p[0], p[1], 0.0));
            }
        }
        if along < 1e-6 && b[2] < a[2] && b[2] < 5.5 {
            assert!(m.kind == MoveKind::Linear, "a rapid down onto the floor: {a:?} {m:?}");
            fed += 1;
        }
    }
    assert!(over > 0 && fed > 1, "{over} over the post, {fed} down");
}

/// A holder that clears the body machined but not the part it stands in for stays off the part: beside a
/// wall only the real part has, the tool comes down as far out as its holder needs.
#[test]
fn a_holder_stays_off_the_part_where_the_body_in_its_place_is_lower() {
    use solidcraft_doc::manufacture::model::{Holder, HolderSegment};
    let mut s = Session::default();
    for name in ["Part", "Low"] {
        run(&mut s, "solid.box", json!({"length": 80, "width": 40, "height": 10, "corner": [0, 0, 0], "operation": "new", "body_name": name}));
    }
    run(&mut s, "solid.box", json!({"length": 10, "width": 40, "height": 40, "corner": [35, 0, 10], "operation": "join", "targets": ["Part"]}));
    run(&mut s, "cam.tools.add", json!({"tools": [end_mill()]}));
    let stock = json!({"kind": "box", "min": [0, 0, 0], "max": [80, 40, 10]});
    let setup =
        run(&mut s, "cam.setup.create", json!({"op_number": 50, "part_bodies": ["Part"], "stock": stock}))["setup"].as_str().unwrap().to_string();
    let top = {
        let st = s.world_state().unwrap();
        let b = st.body("Low").unwrap();
        let names = solidcraft_doc::naming::face_names(b);
        let up = |i: &usize| matches!(solidcraft_kernel::face_surface(&b.body, *i), Some(FaceSurface::Plane { normal, point }) if normal.z.abs() > 0.99 && (point.z - 10.0).abs() < 1e-9);
        (0..names.len()).filter(up).map(|i| format_geometry_ref("Low", &names[i])).collect::<Vec<_>>()
    };
    let kind = json!({"kind": "three_axis", "strategy": "parallel3d", "faces": top, "angle": 0.0, "tolerance": 0.05,
        "passes": {"top": 11.0, "bottom": 0.0, "stepdown": 2.5, "stepover": 4.0, "radial_stock_to_leave": 0.0,
                   "axial_stock_to_leave": 0.0, "clearance_height": 80.0, "retract_height": 75.0, "ramp_angle": null, "lead_radius": 0.0}});
    let op = add_op(&mut s, &setup, kind);
    run(&mut s, "cam.operation.update", json!({"operation": op, "model": {"set": {"bodies": ["Low"], "in_place": true}}}));
    // Of the cuts on the plate: whether there are any, and the nearest to the middle of the wall.
    let mut nearest = |stick_out: f64, flutes: f64| {
        let m = std::sync::Arc::make_mut(&mut s.doc_mut().manufacture);
        let tool = m.tools.iter_mut().find(|t| t.id == "T1").unwrap();
        (tool.body_length, tool.shoulder_length, tool.flute_length) = (stick_out, flutes, flutes);
        let nose = HolderSegment { height: 30.0, lower_diameter: 30.0, upper_diameter: 30.0 };
        tool.holder = Some(Holder { description: "nose".into(), product_id: None, segments: vec![nose] });
        let (t, _) = made(&s, &op).unwrap().unwrap();
        let ends = t.moves.windows(2).filter(|w| w[1].kind == MoveKind::Linear && w[0].to[2].max(w[1].to[2]) < 11.0);
        let across = |w: &[Move]| {
            if (w[0].to[0] - 40.0) * (w[1].to[0] - 40.0) <= 0.0 { 0.0 } else { (w[0].to[0] - 40.0).abs().min((w[1].to[0] - 40.0).abs()) }
        };
        ends.map(across).fold(f64::INFINITY, f64::min)
    };
    // Its flutes taller than the wall: the cutter goes by the plate alone.
    assert!(nearest(80.0, 60.0) < 1.0);
    // The wall is 5 either side of its middle, the holder 15 round and under the wall's top.
    let near = nearest(20.0, 15.0);
    assert!((19.9..24.0).contains(&near), "{near}");
}

/// Two toolpaths alike but for the body they machine, made in one go: each has the heights of its own.
#[test]
fn toolpaths_alike_but_for_their_model_are_each_made_on_their_own() {
    let mut s = Session::default();
    for (name, height) in [("Part", 10), ("High", 14)] {
        run(&mut s, "solid.box", json!({"length": 80, "width": 40, "height": height, "corner": [0, 0, 0], "operation": "new", "body_name": name}));
    }
    run(&mut s, "cam.tools.add", json!({"tools": [end_mill()]}));
    let stock = json!({"kind": "box", "min": [0, 0, 0], "max": [80, 40, 16]});
    let setup =
        run(&mut s, "cam.setup.create", json!({"op_number": 50, "part_bodies": ["Part"], "stock": stock}))["setup"].as_str().unwrap().to_string();
    let kind = json!({"kind": "three_axis", "strategy": "parallel3d", "faces": [], "angle": 0.0, "tolerance": 0.05,
        "passes": {"top": 16.0, "bottom": 9.0, "stepdown": 2.5, "stepover": 4.0, "radial_stock_to_leave": 0.0,
                   "axial_stock_to_leave": 0.0, "clearance_height": 30.0, "retract_height": 25.0, "ramp_angle": null, "lead_radius": 0.0}});
    let ops = [0, 1, 2].map(|_| add_op(&mut s, &setup, kind.clone()));
    run(&mut s, "cam.operation.update", json!({"operation": ops[1], "model": {"set": {"bodies": ["High"], "in_place": true}}}));
    run(&mut s, "cam.operation.generate", json!({"setup": setup}));
    // The lowest cut over the plate.
    let mut height = |op: &str| {
        let t = run(&mut s, "cam.toolpath", json!({"operation": op}));
        let moves: Vec<Move> = serde_json::from_value(t["toolpath"]["moves"].clone()).unwrap();
        let over = |m: &&Move| m.kind == MoveKind::Linear && (0.0..=80.0).contains(&m.to[0]) && (0.0..=40.0).contains(&m.to[1]);
        moves.iter().filter(over).map(|m| m.to[2]).fold(f64::INFINITY, f64::min)
    };
    for (op, z) in ops.iter().zip([10.0, 14.0, 10.0]) {
        let at = height(op);
        assert!((at - z).abs() < 0.06, "{at} against {z}");
    }
}
