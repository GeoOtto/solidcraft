//! The operation form: strategies' parameters, geometry picked from the selection by name, the
//! design's unit, and a saved operation read back into the form.

use cad_geom::det::DetMath;
use serde_json::{Value, json};
use solidcraft_engine::Sel;
use solidcraft_engine::Session;
use solidcraft_engine::kernel::FaceSurface;
use solidcraft_kernel::api::record::Vec3;

use crate::manufacture_operation_form::*;
use crate::{Services, SolveApp};

pub(crate) fn run(app: &mut SolveApp, id: &str, params: Value) -> Value {
    app.run(id, params.clone()).unwrap_or_else(|e| panic!("{id} {params}: {e}"))
}

/// A 10 mm flat end mill with one preset, in the CAM model's JSON.
pub(crate) fn end_mill() -> Value {
    json!({
        "id": "em10", "number": 3, "length_offset": 3, "diameter_offset": 3,
        "kind": "flat_end_mill", "description": "10 mm 3 flute", "vendor": null, "product_id": null,
        "diameter": 10.0, "corner_radius": 0.0, "tip_angle": null, "flute_length": 22.0,
        "shoulder_length": 25.0, "body_length": 40.0, "overall_length": 75.0, "shaft_diameter": 10.0,
        "flutes": 3, "thread_pitch": null, "material": "carbide", "coolant": "flood", "holder": null,
        "presets": [{
            "name": "Aluminium", "material": "aluminium", "spindle_rpm": 9000.0, "ramp_spindle_rpm": null,
            "cutting_feed": 2000.0, "entry_feed": 1000.0, "exit_feed": 2000.0, "ramp_feed": 800.0,
            "plunge_feed": 500.0, "feed_per_tooth": null, "stepdown": null, "stepover": null, "coolant": "flood"
        }]
    })
}

/// Picks [`job`]'s end mill in a form that started with no tool: a new Drill, Thread Mill or Chamfer
/// doesn't take one by itself.
pub(crate) fn end_mill_picked(app: &SolveApp, form: &mut OperationForm) {
    if form.tool.is_empty() {
        let tool = app.session.doc.manufacture.tool("em10").cloned().expect("the job's end mill");
        form.take_tool(&app.session.doc, &tool);
    }
}

/// A 40 x 30 x 20 mm block named Part with an 8 mm hole through it, one tool, and one setup with
/// stock 1 mm over the top: the app and the setup's id.
pub(crate) fn job() -> (SolveApp, String) {
    let mut s = Session::default();
    let mut go = |id: &str, p: Value| s.execute(id, &p).unwrap_or_else(|e| panic!("{id}: {e}"));
    go("solid.box", json!({"length": 40, "width": 30, "height": 20, "body_name": "Part"}));
    go("solid.cylinder", json!({"diameter": 8, "height": 20, "base": [20, 15, 0], "operation": "cut", "targets": ["Part"]}));
    go("cam.tools.add", json!({"tools": [end_mill()]}));
    let setup = go("cam.setup.create", json!({"stock_around": {"side": 2.0, "top": 1.0, "bottom": 0.0}}))["setup"].as_str().unwrap().to_string();
    (SolveApp::new(s, Services::default()), setup)
}

/// Picks judged in the setup's WCS.
fn wcs<'a>(app: &'a SolveApp, st: &'a solidcraft_engine::doc::ModelState, setup: &'a str) -> Level<'a> {
    Level { session: &app.session, state: st, setup, plane: None, walls: false, climbs: false, uprights: false }
}

/// The level edges of Part (round the top and bottom), as picks.
fn level_edges(app: &SolveApp, setup: &str) -> Vec<Sel> {
    let st = app.session.world_state().unwrap();
    let n = solidcraft_engine::doc::naming::edge_names(st.body("Part").unwrap()).len();
    (0..n)
        .map(|i| Sel::Edge { body: "Part".into(), index: i, point: Vec3::new(0.0, 0.0, 0.0) })
        .filter(|e| refs_from_selection(&wcs(app, &st, setup), std::slice::from_ref(e), Geometry::Edges).refs.len() == 1)
        .collect()
}

/// The block's top face, as a pick.
fn top(app: &SolveApp) -> Sel {
    faces(app).into_iter().find(|(_, s)| matches!(s, Some(FaceSurface::Plane { normal, .. }) if normal.z > 0.99)).map(|(p, _)| p).unwrap()
}

pub(crate) fn program(app: &mut SolveApp) -> Value {
    run(app, "cam.program", json!({}))["program"].clone()
}

/// Every face of Part, as a pick, with its exact surface.
fn faces(app: &SolveApp) -> Vec<(Sel, Option<FaceSurface>)> {
    let st = app.session.world_state().unwrap();
    let b = st.body("Part").unwrap();
    let count = solidcraft_engine::doc::naming::face_names(b).len();
    (0..count)
        .map(|i| (Sel::Face { body: "Part".into(), index: i, point: Vec3::new(0.0, 0.0, 0.0) }, solidcraft_engine::kernel::face_surface(&b.body, i)))
        .collect()
}

#[test]
fn a_reference_splits_at_the_last_separator() {
    assert_eq!(parse_geometry_ref("Part::F2:top"), (Some("Part"), "F2:top"));
    assert_eq!(parse_geometry_ref("A::B::F2:side:l1|F2:top"), (Some("A::B"), "F2:side:l1|F2:top"));
    assert_eq!(parse_geometry_ref("F2:top"), (None, "F2:top"));
    let r = format_geometry_ref("Plate::1", "F4:top@F6.2");
    assert_eq!(parse_geometry_ref(&r), (Some("Plate::1"), "F4:top@F6.2"));
}

#[test]
fn floors_take_flat_faces_facing_the_tool_and_holes_round_walls_along_it_by_name() {
    let (app, setup) = job();
    let picks = faces(&app);
    let flat: Vec<Sel> = picks.iter().filter(|(_, s)| matches!(s, Some(FaceSurface::Plane { .. }))).map(|(p, _)| p.clone()).collect();
    let round: Vec<Sel> = picks.iter().filter(|(_, s)| matches!(s, Some(FaceSurface::Cylinder { .. }))).map(|(p, _)| p.clone()).collect();
    assert_eq!(flat.len(), 6, "a block's six sides");
    assert!(!round.is_empty(), "the hole's wall");
    let all: Vec<Sel> = picks.iter().map(|(p, _)| p.clone()).collect();
    let st = app.session.world_state().unwrap();
    let names = solidcraft_engine::doc::naming::face_names(st.body("Part").unwrap());

    let at = wcs(&app, &st, &setup);
    let floors = refs_from_selection(&at, &all, Geometry::Floors);
    assert_eq!(floors.refs.len() + floors.skipped, all.len());
    // Only the top faces up the tool axis: the sides and the bottom are left out, as are the
    // hole's walls.
    assert_eq!(floors.refs.len(), 1);
    for r in &floors.refs {
        let (body, name) = parse_geometry_ref(r);
        assert_eq!(body, Some("Part"));
        assert!(names.iter().any(|n| n == name), "{r} is a face name of Part");
    }
    let holes = refs_from_selection(&at, &all, Geometry::Holes);
    assert_eq!(holes.skipped, flat.len());
    assert!(!holes.refs.is_empty());
    // Bore takes walls too (a slot's or pocket's, bored round their loop): the block's four
    // sides, never its top or bottom.
    let bore = Level { walls: true, ..wcs(&app, &st, &setup) };
    let walls = refs_from_selection(&bore, &all, Geometry::Holes);
    assert_eq!(walls.refs.len(), holes.refs.len() + 4);
    assert_eq!(walls.skipped, 2);
    // Faces are not edges; a pick twice is one reference.
    assert_eq!(refs_from_selection(&at, &flat, Geometry::Edges).refs.len(), 0);
    let twice = vec![top(&app), top(&app)];
    assert_eq!(refs_from_selection(&at, &twice, Geometry::Floors).refs.len(), 1);
}

#[test]
fn level_edges_are_named_by_the_faces_they_separate() {
    let (app, setup) = job();
    let st = app.session.world_state().unwrap();
    let b = st.body("Part").unwrap();
    let edge_names = solidcraft_engine::doc::naming::edge_names(b);
    assert!(!edge_names.is_empty());
    let picks: Vec<Sel> = (0..edge_names.len()).map(|i| Sel::Edge { body: "Part".into(), index: i, point: Vec3::new(0.0, 0.0, 0.0) }).collect();
    let got = refs_from_selection(&wcs(&app, &st, &setup), &picks, Geometry::Edges);
    // The four upright edges (and the hole's seam) are not level to the tool: left out.
    assert!(got.skipped >= 4, "{got:?}");
    assert_eq!(got.refs.len() + got.skipped, picks.len());
    // Between two faces `<a>|<b>`.
    assert!(got.refs.iter().any(|r| parse_geometry_ref(r).1.contains('|')), "{:?}", got.refs);
    assert!(got.refs.iter().all(|r| parse_geometry_ref(r).0 == Some("Part") && !parse_geometry_ref(r).1.is_empty()), "{:?}", got.refs);
}

#[test]
fn a_new_pocket_is_made_from_the_form_and_reads_back_the_same() {
    let (mut app, setup) = job();
    let p = program(&mut app);
    let mut form = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Pocket);
    // The first tool and its preset; heights from the stock (20 mm part, 1 mm over).
    assert_eq!(form.tool, "em10");
    assert_eq!(form.spindle_rpm, "9000");
    assert_eq!(form.cutting_feed, "2000", "per minute, the unit in the label");
    assert_eq!(form.stepover, "4 mm", "40% of the diameter");
    assert_eq!(form.top, "21 mm");
    assert_eq!(form.clearance, "31 mm");
    // No floor yet: refused with what to do.
    assert!(form.command(&app.session.doc).is_err());

    let st = app.session.world_state().unwrap();
    form.geometry = refs_from_selection(&wcs(&app, &st, &setup), &[top(&app)], Geometry::Floors).refs;
    form.bottom = "12 mm".into();
    form.name = "Pocket the top".into();
    let (id, params) = form.command(&app.session.doc).unwrap();
    assert_eq!(id, "cam.operation.create");
    let op = run(&mut app, id, params)["operation"].as_str().unwrap().to_string();

    let p = program(&mut app);
    let saved = &p["setups"][0]["operations"][0];
    assert_eq!(saved["name"], "Pocket the top");
    assert_eq!(saved["kind"]["strategy"], "pocket2d");
    assert_eq!(saved["kind"]["passes"]["bottom"], 12.0);
    assert_eq!(saved["kind"]["faces"], json!(form.geometry));
    assert_eq!(saved["cutting_feed"], 2000.0);
    assert_eq!(saved["coolant"], "flood");

    let back = OperationForm::edit(&app.session.doc, &p, &op).unwrap();
    assert_eq!(back.strategy, StrategyChoice::Pocket);
    assert_eq!(back.geometry, form.geometry);
    assert_eq!((back.top.as_str(), back.bottom.as_str(), back.stepover.as_str()), ("21 mm", "12 mm", "4 mm"));
    assert_eq!(back.ramp_angle, "3 deg");
    let mut back = back;
    back.name = "Pocket 2".into();
    let (id, params) = back.command(&app.session.doc).unwrap();
    assert_eq!(id, "cam.operation.update");
    assert_eq!(params["operation"], json!(op));
    run(&mut app, id, params);
    let mut renamed = saved.clone();
    renamed["name"] = json!("Pocket 2");
    assert_eq!(program(&mut app)["setups"][0]["operations"][0], renamed, "only the name changed");
}

#[test]
fn feeds_and_lengths_are_typed_in_the_design_unit() {
    let (mut app, setup) = job();
    run(&mut app, "document.units", json!({"units": "in"}));
    let p = program(&mut app);
    let mut form = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Face);
    assert_eq!(form.cutting_feed, "78.7", "2000 mm/min in in/min, to one place");
    form.cutting_feed = "20".into();
    form.plunge_feed = "5".into();
    form.top = "0.8".into();
    form.bottom = "0.75".into();
    form.stepdown = "0.05".into();
    form.clearance = "1.5".into();
    form.retract = "1".into();
    let (_, params) = form.command(&app.session.doc).unwrap();
    assert!((params["cutting_feed"].as_f64().unwrap() - 508.0).abs() < 1e-9);
    assert!((params["plunge_feed"].as_f64().unwrap() - 127.0).abs() < 1e-9);
    let passes = &params["kind"]["passes"];
    assert!((passes["top"].as_f64().unwrap() - 20.32).abs() < 1e-9);
    assert!((passes["bottom"].as_f64().unwrap() - 19.05).abs() < 1e-9);
    assert!(passes["ramp_angle"].is_null(), "straight down unless the ramp box is ticked (George, 2026-12-08)");
    run(&mut app, "cam.operation.create", params);
    form.ramp = true;
    let (_, params) = form.command(&app.session.doc).unwrap();
    assert!((params["kind"]["passes"]["ramp_angle"].as_f64().unwrap() - 3f64.to_radians()).abs() < 1e-12, "3 deg when ticked");
}

#[test]
fn every_strategy_makes_an_operation_the_program_takes() {
    let (mut app, setup) = job();
    let p = program(&mut app);
    let st = app.session.world_state().unwrap();
    let all: Vec<Sel> = faces(&app).into_iter().map(|(p, _)| p).collect();
    let edge = level_edges(&app, &setup).remove(0);
    // What each kind of geometry picks, worked out before the loop runs commands on the app.
    let (edges, floors, holes) = {
        let at = wcs(&app, &st, &setup);
        let pick = |sel: &[Sel], g| refs_from_selection(&at, sel, g).refs;
        (pick(std::slice::from_ref(&edge), Geometry::Edges), pick(&all, Geometry::Floors), pick(&all, Geometry::Holes))
    };
    for &choice in StrategyChoice::ALL {
        if choice.is_probe() {
            continue; // needs a probe: its own test
        }
        let mut form = OperationForm::new(&app.session.doc, &p, &setup, choice);
        end_mill_picked(&app, &mut form);
        form.bottom = "15 mm".into();
        form.text = "OP 20".into();
        form.geometry = match choice.geometry() {
            Geometry::None => Vec::new(),
            Geometry::Edges | Geometry::Curve => edges.clone(),
            // Flow and Blend follow picked faces: they need some.
            Geometry::Surfaces if matches!(choice, StrategyChoice::Flow | StrategyChoice::Blend) => floors.clone(),
            Geometry::Surface | Geometry::Surfaces => Vec::new(),
            Geometry::Floors => floors.clone(),
            Geometry::Holes => holes.clone(),
        };
        for cycle in 0..5 {
            form.cycle = cycle;
            let (id, params) = form.command(&app.session.doc).unwrap_or_else(|e| panic!("{choice:?}: {e}"));
            run(&mut app, id, params);
            if choice != StrategyChoice::Drill {
                break;
            }
        }
    }
    let p = program(&mut app);
    let strategies: Vec<&str> = p["setups"][0]["operations"].as_array().unwrap().iter().map(|o| o["kind"]["strategy"].as_str().unwrap()).collect();
    assert_eq!(
        strategies,
        [
            "face",
            "contour2d",
            "pocket2d",
            "adaptive2d",
            "drill",
            "drill",
            "drill",
            "drill",
            "drill",
            "thread_mill",
            "bore",
            "slot",
            "chamfer2d",
            "trace",
            "engrave",
            "adaptive3d",
            "parallel3d",
            "flow3d",
            "blend3d",
            "steep_shallow3d",
            "contour3d"
        ]
    );
    let cycles: Vec<&str> = p["setups"][0]["operations"].as_array().unwrap().iter().filter_map(|o| o["kind"]["cycle"]["cycle"].as_str()).collect();
    assert_eq!(cycles, ["drill", "peck", "chip_break", "tap", "bore"]);
}

/// Every pass that closes on a wall starts at .050 in past where it began; one saved before the box was
/// there comes back at 0, and a type with no such pass saves none.
#[test]
fn a_new_closed_pass_runs_on_past_its_start_and_a_saved_one_as_it_was() {
    let (mut app, setup) = job();
    let st = app.session.world_state().unwrap();
    let all: Vec<Sel> = faces(&app).into_iter().map(|(p, _)| p).collect();
    let edge = level_edges(&app, &setup).remove(0);
    let picks = {
        let at = wcs(&app, &st, &setup);
        [(vec![edge], Geometry::Edges), (all.clone(), Geometry::Floors), (all, Geometry::Holes), (Vec::new(), Geometry::None)]
            .map(|(sel, g)| refs_from_selection(&at, &sel, g).refs)
    };
    for (choice, geometry) in [StrategyChoice::Contour, StrategyChoice::Pocket, StrategyChoice::Bore, StrategyChoice::Face].into_iter().zip(picks) {
        let p = program(&mut app);
        let mut form = OperationForm::new(&app.session.doc, &p, &setup, choice);
        let runs_on = choice != StrategyChoice::Face;
        assert_eq!((choice.closes_on_a_wall(), &form.overlap), (runs_on, &length_input::shown(&app.session.doc, 1.27)));
        form.geometry = geometry;
        form.bottom = "15 mm".into();
        let (id, mut params) = form.command(&app.session.doc).unwrap();
        let passes = &mut params["kind"]["passes"];
        assert_eq!(passes.get("overlap").and_then(Value::as_f64), runs_on.then_some(1.27), "{choice:?}");
        passes.as_object_mut().unwrap().remove("overlap");
        let op = run(&mut app, id, params)["operation"].as_str().unwrap().to_string();
        let p = program(&mut app);
        let back = OperationForm::edit(&app.session.doc, &p, &op).unwrap();
        assert_eq!(back.overlap, length_input::shown(&app.session.doc, 0.0), "{choice:?}");
        assert!(back.command(&app.session.doc).unwrap().1["kind"]["passes"].get("overlap").is_none(), "{choice:?}");
    }
}

/// Flow (George, 2026-12-22: "We just need a flow toolpath"): the picked faces, which way the
/// passes run and a typed scallop height save and read back; with no face it says what to pick.
#[test]
fn a_flow_saves_and_reads_back() {
    let (mut app, setup) = job();
    let p = program(&mut app);
    let mut form = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Flow);
    assert_eq!(form.command(&app.session.doc).unwrap_err(), tr!("ui.cam_op_need_flow_faces"));
    let floors = {
        let st = app.session.world_state().unwrap();
        refs_from_selection(&wcs(&app, &st, &setup), &[top(&app)], Geometry::Surfaces).refs
    };
    form.geometry = floors.clone();
    form.bottom = "15 mm".into();
    let (_, params) = form.command(&app.session.doc).unwrap();
    let kind = &params["kind"];
    assert_eq!((kind["strategy"].as_str(), kind["along"].as_str(), kind["direction"].as_str()), (Some("flow3d"), Some("longer"), Some("both")));
    assert_eq!(kind["extension"], 0.0, "a new one stops at the edges");
    assert!(kind["cusp"].is_null(), "spaced by the stepover until a height is typed");
    assert!(kind["passes"]["ramp_angle"].is_null(), "no ramp by default");
    form.flow_along = 2;
    form.blend_extension = "0.25 in".into();
    form.cusp = "0.005 mm".into();
    form.cusp_typed = true;
    let (id, params) = form.command(&app.session.doc).unwrap();
    let op = run(&mut app, id, params)["operation"].as_str().unwrap().to_string();
    let p = program(&mut app);
    assert_eq!(p["setups"][0]["operations"][0]["kind"]["cusp"], 0.005);
    assert_eq!(p["setups"][0]["operations"][0]["kind"]["extension"], 6.35);
    let back = OperationForm::edit(&app.session.doc, &p, &op).unwrap();
    assert_eq!((back.strategy, back.flow_along, back.cusp.as_str(), back.cusp_typed), (StrategyChoice::Flow, 2, "0.005 mm", true));
    let (_, again) = back.command(&app.session.doc).unwrap();
    assert_eq!(again["kind"]["extension"], 6.35);
    assert_eq!(back.geometry, floors);
}

/// A boundary with nothing picked yet is refused under Parallel, and not once the toolpath is a Flow
/// or a Blend, which have no Boundary row to pick it in.
#[test]
fn a_boundary_left_unpicked_doesnt_hold_up_a_flow_or_a_blend() {
    let (mut app, setup) = job();
    let p = program(&mut app);
    let floors = {
        let st = app.session.world_state().unwrap();
        refs_from_selection(&wcs(&app, &st, &setup), &[top(&app)], Geometry::Surfaces).refs
    };
    let doc = &app.session.doc;
    for boundary in [2, 7, 8] {
        for choice in [StrategyChoice::Flow, StrategyChoice::Blend] {
            let mut form = OperationForm::new(doc, &p, &setup, StrategyChoice::Parallel);
            form.geometry = floors.clone();
            form.bottom = "15 mm".into();
            form.boundary = boundary;
            assert!(form.command(doc).is_err(), "{boundary}: Parallel asks for it");
            let tool = doc.manufacture.tool(&form.tool).cloned();
            form.switch_strategy(doc, tool.as_ref(), choice);
            form.geometry = floors.clone();
            assert_eq!(form.command(doc).err(), None, "{boundary}: {choice:?}");
        }
    }
}

/// Blend (George, 2026-12-22: "I like to use the surface offset settings" and the tangent
/// extension; 2026-12-25: "i want one edge to the next"): the picked faces and the extension save
/// and read back; a new one finds its two edges itself, stops at them and has no ramp, and an order
/// left over from picked curves is not saved without them.
#[test]
fn a_blend_saves_and_reads_back() {
    let (mut app, setup) = job();
    let p = program(&mut app);
    let mut form = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Blend);
    assert_eq!(form.command(&app.session.doc).unwrap_err(), tr!("ui.cam_op_need_blend_faces"));
    let floors = {
        let st = app.session.world_state().unwrap();
        refs_from_selection(&wcs(&app, &st, &setup), &[top(&app)], Geometry::Surfaces).refs
    };
    form.geometry = floors.clone();
    form.bottom = "15 mm".into();
    let (_, params) = form.command(&app.session.doc).unwrap();
    let kind = &params["kind"];
    assert_eq!((kind["strategy"].as_str(), kind["order"].as_str(), kind["extension"].as_f64()), (Some("blend3d"), Some("outside_in"), Some(0.0)));
    assert!(kind["passes"]["ramp_angle"].is_null(), "no ramp by default");
    form.blend_extension = "0.25 in".into();
    form.blend_order = 1;
    let (id, params) = form.command(&app.session.doc).unwrap();
    let op = run(&mut app, id, params)["operation"].as_str().unwrap().to_string();
    let p = program(&mut app);
    assert_eq!(p["setups"][0]["operations"][0]["kind"]["extension"], 6.35);
    let back = OperationForm::edit(&app.session.doc, &p, &op).unwrap();
    assert_eq!((back.strategy, back.blend_from, back.blend_order), (StrategyChoice::Blend, 0, 0));
    assert_eq!(back.geometry, floors);
    let (_, again) = back.command(&app.session.doc).unwrap();
    assert_eq!(again["kind"]["extension"], 6.35);
    // A tick for the other two edges.
    assert_eq!(again["kind"]["turned"], false);
    let mut other = back.clone();
    other.blend_turned = true;
    let (id, params) = other.command(&app.session.doc).unwrap();
    run(&mut app, id, params);
    let p = program(&mut app);
    let back = OperationForm::edit(&app.session.doc, &p, &op).unwrap();
    assert!(back.blend_turned);
}

/// Blend between two curves (Fusion's "Offset Passes Using: Curve Selection"): each curve takes
/// its own edge clicks, the faces stay as picked, and the two save and read back.
#[test]
fn a_blend_between_two_curves_picks_each_and_reads_back() {
    let (mut app, setup) = job();
    let p = program(&mut app);
    let mut form = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Blend);
    form.geometry = {
        let st = app.session.world_state().unwrap();
        refs_from_selection(&wcs(&app, &st, &setup), &[top(&app)], Geometry::Surfaces).refs
    };
    form.bottom = "15 mm".into();
    let faces = form.geometry.clone();
    form.blend_from = 1;
    assert_eq!(form.command(&app.session.doc).unwrap_err(), tr!("ui.cam_op_need_blend_start"));
    let front = |q: &Vec3| q.y.abs() < 1e-9 && (q.z - 20.0).abs() < 1e-9;
    let left = |q: &Vec3| q.x.abs() < 1e-9 && (q.z - 20.0).abs() < 1e-9;
    form.pick_into = PickInto::BlendCurve(0);
    click_edge(&mut app, front);
    live_pick(&mut app, &mut form, false);
    assert_eq!(form.blend_curves[0].len(), 1, "one side of the top, not its whole loop: {:?}", form.note);
    assert_eq!(form.command(&app.session.doc).unwrap_err(), tr!("ui.cam_op_need_blend_end"));
    form.pick_into = PickInto::BlendCurve(1);
    click_edge(&mut app, left);
    live_pick(&mut app, &mut form, false);
    assert_eq!(form.blend_curves[1].len(), 1, "{:?}", form.note);
    assert_ne!(form.blend_curves[0], form.blend_curves[1]);
    assert_eq!(form.geometry, faces);
    refresh_shown(&app, &mut form);
    assert_eq!(form.shown.curves.len(), 2, "both are lit on the model");
    let (id, params) = form.command(&app.session.doc).unwrap();
    let op = run(&mut app, id, params)["operation"].as_str().unwrap().to_string();
    let p = program(&mut app);
    let back = OperationForm::edit(&app.session.doc, &p, &op).unwrap();
    assert_eq!((back.blend_from, &back.blend_curves), (1, &form.blend_curves));
    // Back to the faces alone, no curve is saved.
    form.blend_from = 0;
    let (_, params) = form.command(&app.session.doc).unwrap();
    assert!(params["kind"]["curves"].is_null());
}

/// Bore (holes or bosses, one way round) and Trace (edges, an optional chamfer with no tip offset)
/// save and read back (George uses Bore a lot, 2026-12-07).
#[test]
fn a_bore_and_a_trace_save_and_read_back() {
    let (mut app, setup) = job();
    let p = program(&mut app);
    let st = app.session.world_state().unwrap();
    let all: Vec<Sel> = faces(&app).into_iter().map(|(p, _)| p).collect();
    let edge = level_edges(&app, &setup).remove(0);
    let (edges, holes) = {
        let at = wcs(&app, &st, &setup);
        (refs_from_selection(&at, std::slice::from_ref(&edge), Geometry::Edges).refs, refs_from_selection(&at, &all, Geometry::Holes).refs)
    };

    let mut bore = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Bore);
    assert_eq!(bore.tool, "em10", "an end mill suits a bore");
    bore.geometry = holes.clone();
    bore.bottom = "5 mm".into();
    assert!(bore.bore_pitch.is_empty(), "blank: 10% of the tool");
    let (_, params) = bore.command(&app.session.doc).unwrap();
    let kind = &params["kind"];
    assert_eq!((kind["strategy"].as_str(), kind["internal"].as_bool(), kind["direction"].as_str()), (Some("bore"), Some(true), Some("climb")));
    assert!(kind["pitch"].is_null());
    assert_eq!(kind["finishing_passes"], 1);
    // No stepdown row on a bore, so a blank one (from a new contour) never stops Save; and it
    // takes at least one finishing turn, naming the field (Bench Ben).
    bore.stepdown.clear();
    assert!(bore.command(&app.session.doc).is_ok());
    bore.bore_finish = "0".into();
    assert!(bore.command(&app.session.doc).unwrap_err().starts_with(tr!("ui.cam_op_bore_finish")));
    bore.bore_finish = "1".into();
    // Passes: All clears the hole and saves no number; 1 to 100, else named.
    assert_eq!(bore.bore_passes, tr!("ui.cam_op_bore_passes_all"));
    for (text, wanted) in [("", None), ("all", None), (" ALL ", None), ("1", Some(1)), ("100", Some(100))] {
        bore.bore_passes = text.into();
        assert_eq!(bore.command(&app.session.doc).unwrap().1["kind"]["radial_passes"].as_u64(), wanted, "{text:?}");
    }
    for text in ["0", "101", "1.5", "two"] {
        bore.bore_passes = text.into();
        assert!(bore.command(&app.session.doc).unwrap_err().starts_with(tr!("ui.cam_op_bore_passes")), "{text}");
    }
    // The number All takes is read for the picked holes, whatever number is typed, and only holes
    // have the row.
    bore.bore_passes = "100".into();
    refresh_bore_count(&app, &mut bore);
    assert_eq!(bore.bore_count.read.unwrap().all, None, "a 10 mm tool in the 8 mm hole");
    let mut small = end_mill();
    small["id"] = json!("em4");
    small["number"] = json!(4);
    small["diameter"] = json!(4.0);
    small["shaft_diameter"] = json!(4.0);
    run(&mut app, "cam.tools.add", json!({"tools": [small]}));
    bore.tool = "em4".into();
    bore.bore_passes = "1".into();
    refresh_bore_count(&app, &mut bore);
    let one = bore.bore_count.read.unwrap();
    assert!(one.applies && one.all.is_some_and(|(few, many)| few >= 1 && many >= few), "{one:?}");
    bore.bore_finish = "3".into();
    refresh_bore_count(&app, &mut bore);
    assert!(bore.bore_count.read.unwrap().all.unwrap().1 > one.all.unwrap().1, "more finishing passes, more passes in all");
    // A saved operation that clears the hole still does when saved untouched.
    bore.bore_passes = tr!("ui.cam_op_bore_passes_all").into();
    let (id, params) = bore.command(&app.session.doc).unwrap();
    let whole = run(&mut app, id, params)["operation"].as_str().unwrap().to_string();
    let now = program(&mut app);
    let back = OperationForm::edit(&app.session.doc, &now, &whole).unwrap();
    assert!(back.command(&app.session.doc).unwrap().1["kind"]["radial_passes"].is_null());
    bore.internal = false;
    bore.bore_passes = "two".into();
    assert!(bore.command(&app.session.doc).is_ok(), "a boss has no Passes row, so it never stops Save");
    refresh_bore_count(&app, &mut bore);
    assert!(!bore.bore_count.read.unwrap().applies);
    bore.bore_pitch = "1.5 mm".into();
    bore.bore_finish = "2".into();
    bore.bore_passes = "2".into();
    bore.bore_direction = 1;
    bore.spring_pass = true;
    let (id, params) = bore.command(&app.session.doc).unwrap();
    let op = run(&mut app, id, params)["operation"].as_str().unwrap().to_string();
    let p2 = program(&mut app);
    let back = OperationForm::edit(&app.session.doc, &p2, &op).unwrap();
    assert_eq!(back.strategy, StrategyChoice::Bore);
    assert_eq!(
        (back.internal, back.bore_pitch.as_str(), back.bore_finish.as_str(), back.bore_direction, back.spring_pass),
        (false, "1.5 mm", "2", 1, true)
    );
    assert_eq!(back.bore_passes, "2", "a number of passes is kept through an edit");
    assert_eq!(back.geometry, holes);

    let mut trace = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Trace);
    trace.geometry = edges.clone();
    trace.bottom = "19 mm".into();
    trace.axial_offset = "0.2 mm".into();
    trace.trace_chamfer = true;
    trace.chamfer_width = "0.5 mm".into();
    let (id, params) = trace.command(&app.session.doc).unwrap();
    assert_eq!(params["kind"]["chamfer"], json!({"width": 0.5, "tip_offset": 0.0}), "never a tip offset");
    let op = run(&mut app, id, params)["operation"].as_str().unwrap().to_string();
    let p2 = program(&mut app);
    let back = OperationForm::edit(&app.session.doc, &p2, &op).unwrap();
    assert_eq!(
        (back.strategy, back.trace_chamfer, back.chamfer_width.as_str(), back.axial_offset.as_str()),
        (StrategyChoice::Trace, true, "0.5 mm", "0.2 mm")
    );
    assert_eq!(back.geometry, edges);
}

/// The boundaries made from picks: what a new one starts with, that its offset goes with the tool
/// until somebody types it, and that each is saved and read back as it was.
#[test]
fn a_box_a_circle_a_chain_and_a_sketch_are_saved_and_read_back() {
    use crate::manufacture_boundary_form::{BOX, CHAIN, CIRCLE, SKETCH};
    let (mut app, setup) = job();
    let edges: Vec<String> = {
        let st = app.session.world_state().unwrap();
        refs_from_selection(&wcs(&app, &st, &setup), &level_edges(&app, &setup)[..1], Geometry::Edges).refs
    };
    let face = refs_from_selection(&wcs(&app, &app.session.world_state().unwrap(), &setup), &[top(&app)], Geometry::Surfaces).refs;
    run(&mut app, "sketch.create", json!({"plane": {"origin": [0, 0, 20], "x_dir": [1, 0, 0], "y_dir": [0, 1, 0]}, "name": "Limit"}));
    run(&mut app, "sketch.line", json!({"points": [[2, 2], [30, 2], [30, 20], [2, 2]]}));
    run(&mut app, "sketch.finish", json!({}));
    let sketch = app.session.world_state().unwrap().sketches.last().unwrap().feature;
    let p = program(&mut app);
    let through = |app: &mut SolveApp, form: &OperationForm| {
        let (id, params) = form.command(&app.session.doc).unwrap();
        let op = run(app, id, params.clone())["operation"].as_str().unwrap().to_string();
        let p = program(app);
        (params["kind"].to_string(), OperationForm::edit(&app.session.doc, &p, &op).unwrap())
    };
    for choice in [StrategyChoice::Parallel, StrategyChoice::Adaptive3d] {
        // A box round the part starts a tool's diameter and the stock left past it, on all sides.
        let mut form = OperationForm::new(&app.session.doc, &p, &setup, choice);
        form.boundary = BOX;
        form.radial_stock = "1 mm".into();
        form.drive_defaults(&app.session.doc);
        assert_eq!(form.limit.offset, "11 mm");
        form.radial_stock = "2 mm".into();
        form.drive_defaults(&app.session.doc);
        assert!(form.limit.sides.iter().all(|s| s == "12 mm"), "it goes with the stock to leave: {:?}", form.limit.sides);
        let (_, back) = through(&mut app, &form);
        assert_eq!((back.boundary, back.limit.offset.as_str(), back.limit.around), (BOX, "12 mm", 0));
        // One side of its own: Offset is blank, and it stays through a save and another tool's reach.
        form.limit.set_side(1, "3 mm".into());
        assert!(form.limit.offset.is_empty() && form.limit.differ());
        form.radial_stock = "4 mm".into();
        form.drive_defaults(&app.session.doc);
        (form.limit.around, form.limit.faces) = (1, face.clone());
        let (_, back) = through(&mut app, &form);
        assert_eq!(back.limit.sides, ["12 mm", "3 mm", "12 mm", "12 mm"]);
        assert_eq!((back.limit.offset.as_str(), back.limit.around, &back.limit.faces), ("", 1, &face));
        // Nothing picked is said, not saved as something else.
        form.limit.faces.clear();
        assert_eq!(form.command(&app.session.doc).unwrap_err(), tr!("ui.cam_op_need_limit_faces"));

        let mut form = OperationForm::new(&app.session.doc, &p, &setup, choice);
        form.boundary = CIRCLE;
        form.limit.around = 2;
        assert_eq!(form.command(&app.session.doc).unwrap_err(), tr!("ui.cam_op_need_limit_bodies"));
        form.limit.bodies = vec!["Part".into()];
        form.limit.offset = "-1.5 mm".into();
        let (_, back) = through(&mut app, &form);
        assert_eq!((back.boundary, back.limit.offset.as_str(), back.limit.bodies.as_slice()), (CIRCLE, "-1.5 mm", ["Part".to_string()].as_slice()));

        let mut form = OperationForm::new(&app.session.doc, &p, &setup, choice);
        form.boundary = CHAIN;
        form.drive_defaults(&app.session.doc);
        assert_eq!(form.limit.offset, "0 mm", "a chain is drawn where the limit is meant to be");
        assert_eq!(form.command(&app.session.doc).unwrap_err(), tr!("ui.cam_op_need_limit_chain"));
        form.limit.edges = edges.clone();
        let (_, back) = through(&mut app, &form);
        assert_eq!((back.boundary, &back.limit.edges, back.limit.offset.as_str()), (CHAIN, &edges, "0 mm"));

        let mut form = OperationForm::new(&app.session.doc, &p, &setup, choice);
        form.boundary = SKETCH;
        form.drive_defaults(&app.session.doc);
        assert_eq!(form.command(&app.session.doc).unwrap_err(), tr!("ui.cam_op_need_limit_sketch"));
        form.trace_sketch = vec![solidcraft_engine::doc::manufacture::model::SketchCurves { sketch, curves: Vec::new() }];
        let (kind, back) = through(&mut app, &form);
        assert_eq!((back.boundary, &back.trace_sketch), (SKETCH, &form.trace_sketch), "{kind}");
    }
}

/// A Face's own boundary: each of the four drawn ones starts at just what it is made from and goes through
/// a save, picked faces are left out beside it, and the choice is kept into a 3D type and back.
#[test]
fn a_faces_box_circle_chain_and_sketch_are_saved_and_read_back() {
    use crate::manufacture_boundary_form::{BOX, CHAIN, CIRCLE, SKETCH, WHOLE};
    let (mut app, setup) = job();
    let edges: Vec<String> = {
        let st = app.session.world_state().unwrap();
        refs_from_selection(&wcs(&app, &st, &setup), &level_edges(&app, &setup)[..1], Geometry::Edges).refs
    };
    run(&mut app, "sketch.create", json!({"plane": "XY", "name": "Area"}));
    run(&mut app, "sketch.circle.center", json!({"center": [10, 10], "radius": 5}));
    run(&mut app, "sketch.finish", json!({}));
    let sketch = app.session.world_state().unwrap().sketches.last().unwrap().feature;
    let p = program(&mut app);
    for choice in [BOX, CIRCLE, CHAIN, SKETCH] {
        let mut form = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Face);
        form.face_outline = vec!["Part::a_face".into()];
        form.boundary = choice;
        form.limit.edges = edges.clone();
        form.trace_sketch = vec![solidcraft_engine::doc::manufacture::model::SketchCurves { sketch, curves: Vec::new() }];
        form.drive_defaults(&app.session.doc);
        assert_eq!(form.limit.offset, "0 mm", "the tool runs past the area by itself");
        form.limit.offset = "2 mm".into();
        form.limit.sides = std::array::from_fn(|_| "2 mm".into());
        let (id, params) = form.command(&app.session.doc).unwrap();
        assert!(params["kind"].get("outline").is_none_or(|o| *o == json!([])), "{params}");
        let op = run(&mut app, id, params)["operation"].as_str().unwrap().to_string();
        let prog = program(&mut app);
        let back = OperationForm::edit(&app.session.doc, &prog, &op).unwrap();
        assert_eq!((back.boundary, back.limit.offset.as_str()), (choice, "2 mm"));
        let tool = app.session.doc.manufacture.tool(&back.tool).cloned();
        let mut other = back;
        other.switch_strategy(&app.session.doc, tool.as_ref(), StrategyChoice::Adaptive3d);
        assert_eq!(other.boundary, choice);
        other.boundary = StrategyChoice::Adaptive3d.first_boundary();
        other.switch_strategy(&app.session.doc, tool.as_ref(), StrategyChoice::Face);
        assert_eq!(other.boundary, WHOLE);
        assert!(other.command(&app.session.doc).unwrap().1["kind"].get("boundary").is_none_or(Value::is_null));
    }
}

/// The 3D finishes' slopes, what limits them in a drawn boundary, how the shallow passes run, and an
/// adaptive's way between passes: what a new form starts with, saved and read back.
#[test]
fn slopes_limits_and_ways_between_passes_are_saved_and_read_back() {
    use solidcraft_engine::doc::manufacture::model::{BetweenPasses, BoundaryBy, ShallowPasses};
    use std::f64::consts::FRAC_PI_2;
    let (mut app, setup) = job();
    let saved = |app: &mut SolveApp, form: &OperationForm| {
        let (id, params) = form.command(&app.session.doc).unwrap();
        let op = run(app, id, params.clone())["operation"].as_str().unwrap().to_string();
        let p = program(app);
        (params["kind"].clone(), OperationForm::edit(&app.session.doc, &p, &op).unwrap())
    };
    let p = program(&mut app);
    for choice in [StrategyChoice::Parallel, StrategyChoice::SteepShallow, StrategyChoice::Contour3d] {
        let contour = choice == StrategyChoice::Contour3d;
        let mut form = OperationForm::new(&app.session.doc, &p, &setup, choice);
        assert_eq!((form.slope_from.as_str(), form.slope_to.as_str()), ("0 deg", "90 deg"), "every slope");
        assert_eq!((form.boundary_by, form.shallow_passes), (BoundaryBy::Contact, ShallowPasses::Straight));
        let kind = form.command(&app.session.doc).unwrap().1["kind"].clone();
        let of = |kind: &Value, name: &str, usual: f64| kind.get(name).and_then(Value::as_f64).unwrap_or(usual);
        assert_eq!((of(&kind, "slope_from", 0.0), of(&kind, "slope_to", FRAC_PI_2)), (0.0, FRAC_PI_2), "{choice:?}");
        form.slope = "40 deg".into();
        (form.slope_from, form.slope_to) = ("30 deg".into(), "60 deg".into());
        form.boundary_by = BoundaryBy::Center;
        form.shallow_passes = ShallowPasses::FollowEdge;
        let (kind, back) = saved(&mut app, &form);
        assert!((of(&kind, "slope_to", 0.0) - 60_f64.to_radians()).abs() < 1e-9, "{choice:?}: {kind}");
        assert_eq!((back.slope_to.as_str(), back.boundary_by), ("60 deg", BoundaryBy::Center), "{choice:?}");
        assert_eq!(back.slope_from, if contour { "0 deg" } else { "30 deg" }, "a contour starts at its steep angle");
        let follows = choice == StrategyChoice::SteepShallow;
        assert_eq!(back.shallow_passes, if follows { ShallowPasses::FollowEdge } else { ShallowPasses::Straight });
        // Down to the bottom height until asked to stop at the part, right at its edge until typed.
        assert!(kind.get("past_part").is_none() && !back.stop_at_part, "{choice:?}: {kind}");
        form.stop_at_part = true;
        let past = |kind: &Value| kind.get("past_part").and_then(Value::as_f64);
        assert_eq!(past(&saved(&mut app, &form).0), if choice == StrategyChoice::Parallel { None } else { Some(0.0) });
        form.past_part = "3 mm".into();
        let (kind, back) = saved(&mut app, &form);
        if choice != StrategyChoice::Parallel {
            assert!(past(&kind) == Some(3.0) && back.stop_at_part && back.past_part != "0", "{choice:?}: {kind} {}", back.past_part);
        }
        // From must be under to.
        form.slope_to = if contour { "40 deg" } else { "30 deg" }.into();
        assert_eq!(form.command(&app.session.doc).unwrap_err(), tr!("ui.cam_op_bad_slopes"), "{choice:?}");
        form.slope_to = "95 deg".into();
        assert_eq!(form.command(&app.session.doc).unwrap_err(), tr!("ui.cam_op_bad_slopes"), "{choice:?}");
    }
    let mut form = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Adaptive3d);
    assert_eq!(form.between_passes, BetweenPasses::StayDown);
    form.between_passes = BetweenPasses::Quicker;
    let (kind, back) = saved(&mut app, &form);
    assert_eq!((kind["between_passes"].as_str(), back.between_passes), (Some("quicker"), BetweenPasses::Quicker));
    // The tool's own corner radius is shown and not saved, so it goes with another tool; a typed one is.
    for choice in [StrategyChoice::Adaptive, StrategyChoice::Adaptive3d] {
        let mut form = OperationForm::new(&app.session.doc, &p, &setup, choice);
        form.drive_defaults(&app.session.doc);
        if choice == StrategyChoice::Adaptive {
            let st = app.session.world_state().unwrap();
            form.geometry = refs_from_selection(&wcs(&app, &st, &setup), &[top(&app)], Geometry::Floors).refs;
            form.bottom = "12 mm".into();
        }
        assert!(!form.corner_to_leave.is_empty(), "no box is blank");
        let (kind, back) = saved(&mut app, &form);
        assert!(kind.get("corner_to_leave").is_none(), "{kind}");
        let mut back = back;
        back.drive_defaults(&app.session.doc);
        assert_eq!(back.corner_to_leave, form.corner_to_leave);
        form.corner_to_leave = "3 mm".into();
        let (kind, back) = saved(&mut app, &form);
        assert_eq!(kind["corner_to_leave"].as_f64(), Some(3.0));
        assert!(!back.corner_to_leave.is_empty() && back.corner_to_leave != "0");
        if choice == StrategyChoice::Adaptive3d {
            // Over holes not drilled yet from the start, and over an opening once ticked: twice the
            // tool wide, for whichever tool is picked, until a width is typed.
            assert!(form.cover_undrilled && !form.cap_holes);
            assert!(kind["cover_undrilled"].as_bool() == Some(true) && kind.get("cap_openings").is_none(), "{kind}");
            let tool = app.session.doc.manufacture.tool(&form.tool).unwrap().diameter;
            form.cap_holes = true;
            let (kind, over) = saved(&mut app, &form);
            assert_eq!(kind["cap_openings"].as_f64(), Some(2.0 * tool));
            assert!(over.cap_holes && over.cap_width == form.cap_width);
            form.cap_width = "7 mm".into();
            form.drive_defaults(&app.session.doc);
            let (kind, _) = saved(&mut app, &form);
            assert_eq!(kind["cap_openings"].as_f64(), Some(7.0), "a typed width stays");
            (form.cover_undrilled, form.cap_holes) = (false, false);
            let (kind, back) = saved(&mut app, &form);
            assert!(kind["cover_undrilled"].as_bool() == Some(false) && !back.cover_undrilled, "{kind}");
            (form.stop_at_part, form.past_part) = (true, "2 mm".into());
            let (kind, held) = saved(&mut app, &form);
            assert!(kind["past_part"].as_f64() == Some(2.0) && held.stop_at_part, "{kind}");
        }
    }
}

/// A Trace takes sketch lines and texts beside edges: a letter is its whole text, a second click
/// takes it out, a sketch clicked in the browser is all of it, and the picks are saved and read back.
#[test]
fn a_trace_takes_sketch_lines_and_text() {
    let (mut app, setup) = job();
    run(&mut app, "sketch.create", json!({"plane": {"origin": [5, 5, 20], "x_dir": [1, 0, 0], "y_dir": [0, 1, 0]}, "name": "Marks"}));
    run(&mut app, "sketch.line", json!({"points": [[0, 0], [20, 0]]}));
    run(&mut app, "sketch.text", json!({"text": "OP 50", "at": [2, 12], "height": 6}));
    run(&mut app, "sketch.finish", json!({}));
    let p = program(&mut app);
    let st = app.session.world_state().unwrap();
    let marks = st.sketches.last().unwrap().clone();
    let sketch = marks.feature;
    let pick = |letter: bool| marks.sketch.curves.iter().find(|c| c.link.is_some() == letter && !c.construction).unwrap().id.clone();
    let mut form = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Trace);
    assert!(form.nothing_picked());
    assert_eq!(form.kind(&app.session.doc).unwrap_err(), tr!("ui.cam_op_need_trace"));
    let click = |app: &mut SolveApp, form: &mut OperationForm, sel: Sel| {
        app.session.selection = vec![sel];
        live_pick(app, form, false);
        refresh_shown(app, form);
        assert!(app.session.selection.is_empty() && form.note.is_none(), "{:?}", form.note);
    };
    let curve = |letter: bool| Sel::ExternalSketchCurve { sketch, id: pick(letter) };
    click(&mut app, &mut form, curve(true));
    click(&mut app, &mut form, curve(false));
    assert_eq!(form.sketch_rows.labels(), ["Marks: OP 50", "Marks: line"]);
    assert_eq!(form.sketch_rows.lit(false).len(), marks.sketch.curves.iter().filter(|c| !c.construction).count());
    assert!(form.sketch_rows.lit(true).is_empty(), "the pointer on an edge's row lights that alone");
    assert!(!form.nothing_picked());
    click(&mut app, &mut form, curve(false));
    assert_eq!(form.sketch_rows.labels(), ["Marks: OP 50"]);
    // Nobody typed a depth: a mark .010 in under the sketch, which a chamfer's width replaces.
    form.drive_defaults(&app.session.doc);
    assert_eq!((form.bottom.as_str(), form.axial_offset.as_str()), ("20 mm", "0.254 mm"));
    form.trace_chamfer = true;
    form.drive_defaults(&app.session.doc);
    assert_eq!(form.axial_offset, "0 mm");
    form.trace_chamfer = false;
    form.axial_offset = "0.5 mm".into();
    form.drive_defaults(&app.session.doc);
    assert_eq!(form.axial_offset, "0.5 mm", "typed: kept");
    form.bottom = "19.8 mm".into();
    let (id, params) = form.command(&app.session.doc).unwrap();
    let op = run(&mut app, id, params)["operation"].as_str().unwrap().to_string();
    let p2 = program(&mut app);
    let back = OperationForm::edit(&app.session.doc, &p2, &op).unwrap();
    assert_eq!((&back.trace_sketch, back.geometry.len()), (&form.trace_sketch, 0));
    // The whole sketch takes the place of its picks, and goes with a second click.
    click(&mut app, &mut form, Sel::Feature { id: sketch });
    assert_eq!(form.sketch_rows.labels(), ["Marks"]);
    click(&mut app, &mut form, Sel::Feature { id: sketch });
    assert!(form.trace_sketch.is_empty() && form.nothing_picked());
}

/// A new contour comes straight down in one full-depth pass (George, 2026-12-07): no ramp, and
/// a blank or 0 stepdown is the whole depth. A preset's stepdown still counts.
#[test]
fn a_new_contour_has_no_ramp_and_cuts_in_one_pass() {
    let (mut app, setup) = job();
    let p = program(&mut app);
    let edge = level_edges(&app, &setup).remove(0);
    let st = app.session.world_state().unwrap();
    let edges = refs_from_selection(&wcs(&app, &st, &setup), std::slice::from_ref(&edge), Geometry::Edges).refs;
    let mut form = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Contour);
    assert!(!form.ramp);
    assert!(form.stepdown.is_empty(), "the preset gives no stepdown: one pass");
    form.geometry = edges;
    form.bottom = "12 mm".into();
    let (id, params) = form.command(&app.session.doc).unwrap();
    assert!(params["kind"]["passes"]["ramp_angle"].is_null());
    assert_eq!(params["kind"]["passes"]["stepdown"], 0.0, "left alone: Generate works the passes out");
    form.stepdown = "0".into();
    assert_eq!(form.command(&app.session.doc).unwrap().1["kind"]["passes"]["stepdown"], 0.0);
    let op = run(&mut app, id, params)["operation"].as_str().unwrap().to_string();
    let p2 = program(&mut app);
    let back = OperationForm::edit(&app.session.doc, &p2, &op).unwrap();
    assert!(back.stepdown.is_empty() && !back.ramp, "read back as one pass, no ramp");

    // Other types keep their half-diameter stepdown, also when switched to and back; no type
    // starts with a ramp (George, 2026-12-08).
    let mut pocket = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Pocket);
    assert!(!pocket.ramp);
    assert_eq!(pocket.stepdown, "5 mm");
    let tool = program_of(&p).tool("em10").cloned();
    pocket.switch_strategy(&app.session.doc, tool.as_ref(), StrategyChoice::Contour);
    assert!(!pocket.ramp && pocket.stepdown.is_empty());
    pocket.switch_strategy(&app.session.doc, tool.as_ref(), StrategyChoice::Pocket);
    assert!(!pocket.ramp);
    assert_eq!(pocket.stepdown, "5 mm");
}

/// George, 2026-12-23: a stepdown never opens deeper than the flutes. A contour left alone shows
/// the even passes and is saved as 0 for Generate to work out; one typed, or saved past the
/// flutes, stays as it is.
#[test]
fn a_stepdown_left_alone_is_held_to_the_flutes() {
    let (mut app, setup) = job();
    let mut short = end_mill();
    short["flute_length"] = json!(4.0);
    short["shoulder_length"] = json!(4.0);
    run(&mut app, "cam.tools.add", json!({"tools": [short]}));
    let p = program(&mut app);
    let edge = level_edges(&app, &setup).remove(0);
    let st = app.session.world_state().unwrap();
    let edges = refs_from_selection(&wcs(&app, &st, &setup), std::slice::from_ref(&edge), Geometry::Edges).refs;
    let doc = &app.session.doc;
    let mut form = OperationForm::new(doc, &p, &setup, StrategyChoice::Contour);
    form.geometry = edges;
    form.bottom = "12 mm".into();
    form.drive_defaults(doc);
    assert_eq!(form.stepdown, "3 mm", "9 mm deep on 4 mm of flute: three passes");
    let saved = |form: &OperationForm, doc: &Document| form.command(doc).unwrap().1["kind"]["passes"]["stepdown"].as_f64().unwrap();
    assert_eq!(saved(&form, doc), 0.0);
    form.bottom = "17 mm".into();
    form.drive_defaults(doc);
    assert_eq!(form.stepdown, "4 mm", "exactly the flutes: one pass");
    form.bottom = "12 mm".into();
    form.stepdown = "9 mm".into();
    form.drive_defaults(doc);
    assert_eq!(saved(&form, doc), 9.0, "typed past the flutes: kept");
    let (id, params) = form.command(doc).unwrap();
    let op = run(&mut app, id, params)["operation"].as_str().unwrap().to_string();
    let p = program(&mut app);
    let doc = &app.session.doc;
    let mut back = OperationForm::edit(doc, &p, &op).unwrap();
    back.drive_defaults(doc);
    assert_eq!((back.stepdown.as_str(), saved(&back, doc)), ("9 mm", 9.0), "saved past the flutes: kept");
    for strategy in [StrategyChoice::Pocket, StrategyChoice::Adaptive, StrategyChoice::Face, StrategyChoice::Slot] {
        let form = OperationForm::new(doc, &p, &setup, strategy);
        assert_eq!(form.stepdown, "4 mm", "{strategy:?}: half the tool is 5 mm");
    }
}

/// A number typed over the same number the form had put there is the person's: it stays when what
/// filled it moves. A box left alone, or filled by a row itself, still follows.
#[test]
fn a_number_typed_over_the_same_number_stays() {
    let (mut app, setup) = job();
    let mut short = end_mill();
    short["flute_length"] = json!(4.0);
    short["shoulder_length"] = json!(4.0);
    run(&mut app, "cam.tools.add", json!({"tools": [short]}));
    let p = program(&mut app);
    let doc = &app.session.doc;
    let mut form = OperationForm::new(doc, &p, &setup, StrategyChoice::Contour);
    form.bottom = "12 mm".into();
    form.drive_defaults(doc);
    let filled = (form.stepdown.clone(), form.spindle_rpm.clone());
    assert_eq!(filled.0, "3 mm");
    // One frame of the rows for each keystroke: a digit rubbed out, and typed again.
    let keys = |form: &mut OperationForm, stepdown: &str, rpm: &str| {
        let was = form.followers();
        (form.stepdown, form.spindle_rpm) = (stepdown.into(), rpm.into());
        form.keep_typed(&was);
    };
    let mut typed = form.clone();
    keys(&mut typed, "mm", "1");
    keys(&mut typed, &filled.0, &filled.1);
    keys(&mut form, &filled.0, &filled.1);
    assert_eq!(typed.shop_filled[0], None, "the speed is the person's");
    assert_eq!(form.shop_filled[0].as_ref(), Some(&filled.1), "left alone");
    for (form, stepdown) in [(&mut typed, "3 mm"), (&mut form, "4 mm")] {
        form.bottom = "17 mm".into();
        form.drive_defaults(doc);
        assert_eq!(form.stepdown, stepdown);
    }
    // Filled by a row while it is drawn, as a pick does: it goes on following.
    let was = form.followers();
    (form.top, form.filled.top) = ("20 mm".into(), Some("20 mm".into()));
    form.keep_typed(&was);
    assert_eq!(form.filled.top.as_deref(), Some("20 mm"));
}

/// A contour's own stepdown leaves no rib of the tool's corner on the wall, and the line under it
/// gives each pass's depth. A ball's round end is over half its flutes, so a rib can stay and
/// nothing is said of one; a typed stepdown has no line (Vera, 2026-12-25).
#[test]
fn a_contours_own_stepdown_leaves_no_rib_of_the_corner() {
    let said = |tool: Value| {
        let (mut app, setup) = job();
        run(&mut app, "cam.tools.add", json!({"tools": [tool]}));
        let p = program(&mut app);
        let doc = &app.session.doc;
        let mut form = OperationForm::new(doc, &p, &setup, StrategyChoice::Contour);
        form.bottom = "12 mm".into();
        form.drive_defaults(doc);
        let own = (form.stepdown.clone(), form.contour_passes_said(doc));
        form.stepdown = "9 mm".into();
        form.drive_defaults(doc);
        assert_eq!(form.contour_passes_said(doc), None, "typed");
        own
    };
    let mut tool = end_mill();
    (tool["flute_length"], tool["shoulder_length"]) = (json!(5.0), json!(5.0));
    let plain = |count, depth| Some(tr!("ui.cam_op_flute_passes", count = count, depth = depth, flutes = "5 mm").to_string());
    assert_eq!(said(tool.clone()), ("4.5 mm".into(), plain("2", "4.5 mm")), "9 mm deep, a sharp corner");
    let mut bull = tool.clone();
    bull["corner_radius"] = json!(1.0);
    let no_rib = tr!("ui.cam_op_flute_passes_corner", count = "3", depth = "3 mm").to_string();
    assert_eq!(said(bull), ("3 mm".into(), Some(no_rib)));
    let mut ball = tool;
    ball["kind"] = json!("ball_end_mill");
    assert_eq!(said(ball).1, plain("4", "2.25 mm"));
}

/// 3D Adaptive's own stepdown stays under the flutes by the foot of stock the tool's corner leaves on the
/// walls, so the shank clears it, and the form says so; a typed one stays (Vera, 2026-12-25).
#[test]
fn a_3d_adaptives_stepdown_left_alone_keeps_the_shank_off_the_walls() {
    let (mut app, setup) = job();
    let mut short = end_mill();
    (short["flute_length"], short["shoulder_length"], short["corner_radius"]) = (json!(4.0), json!(4.0), json!(1.0));
    run(&mut app, "cam.tools.add", json!({"tools": [short]}));
    let p = program(&mut app);
    let doc = &app.session.doc;
    let mut form = OperationForm::new(doc, &p, &setup, StrategyChoice::Adaptive3d);
    form.drive_defaults(doc);
    assert_eq!((form.stepdown.as_str(), form.held_under_flutes(doc)), ("3 mm", Some(4.0)));
    form.stepdown = "4 mm".into();
    form.drive_defaults(doc);
    assert_eq!((form.stepdown.as_str(), form.held_under_flutes(doc)), ("4 mm", None), "typed: kept");
    let mut form = OperationForm::new(doc, &p, &setup, StrategyChoice::Adaptive);
    assert_eq!((form.stepdown.as_str(), form.held_under_flutes(doc)), ("4 mm", None));
    // A new toolpath changed to 3D Adaptive and back, with no preset and no row of the table.
    let tool = doc.manufacture.tool(&form.tool);
    for (choice, stepdown) in [(StrategyChoice::Adaptive3d, "3 mm"), (StrategyChoice::Adaptive, "4 mm")] {
        form.drive_defaults(doc);
        form.switch_strategy(doc, tool, choice);
        assert_eq!(form.stepdown, stepdown);
    }
    // A typed one goes along as it is.
    form.stepdown = "3.7 mm".into();
    form.switch_strategy(doc, tool, StrategyChoice::Adaptive3d);
    assert_eq!(form.stepdown, "3.7 mm");
}

/// The form says when the tool is too big for the picks (values that follow, 2026-12-23): here
/// round the inside of an 8 mm hole with a 10 mm end mill, off the same picks Generate reads.
#[test]
fn a_tool_too_big_for_the_picks_is_said_on_the_form() {
    let (mut app, setup) = job();
    let p = program(&mut app);
    let rims = level_edges(&app, &setup);
    let st = app.session.world_state().unwrap();
    let refs = |e: &Sel| refs_from_selection(&wcs(&app, &st, &setup), std::slice::from_ref(e), Geometry::Edges).refs;
    let mut form = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Contour);
    form.side = 1;
    form.bottom = "12 mm".into();
    refresh_tool_fit(&app, None, &mut form);
    assert_eq!(form.tool_fit.read, None, "nothing picked");
    let said = |form: &OperationForm| tool_fit_lines(&app.session.doc, form).into_iter().map(|(line, _)| line).collect::<Vec<_>>();
    let shut: Vec<Vec<String>> = rims
        .iter()
        .filter_map(|e| {
            form.geometry = refs(e);
            refresh_tool_fit(&app, None, &mut form);
            form.tool_fit.read.as_ref().is_some_and(|f| f.fit.shut.is_some()).then(|| said(&form))
        })
        .collect();
    let line = tr!("ui.cam_op_fit_shut", needs = "10 mm", width = "8 mm").to_string();
    assert!(!shut.is_empty() && shut.iter().all(|l| *l == [line.clone()]), "{shut:?}");
    // Round the block from outside its corners stand out: nothing to say.
    form.side = 0;
    refresh_tool_fit(&app, None, &mut form);
    assert!(said(&form).is_empty(), "{:?}", form.tool_fit.read);
    form.geometry.clear();
    refresh_tool_fit(&app, None, &mut form);
    assert_eq!(form.tool_fit.read, None, "no answer of the picks before");
}

/// A finish offers to have the toolpath before it leave stock (Verify Vera, 2026-12-23): the tick
/// changes nothing until Save, goes when it no longer holds, and is never saved unchecked.
#[test]
fn a_finish_has_the_toolpath_before_it_leave_stock_only_once_it_is_saved() {
    let (mut app, setup) = job();
    let p = program(&mut app);
    let st = app.session.world_state().unwrap();
    // The four edges round the block at the bottom, of which one names the loop.
    let round = level_edges(&app, &setup)
        .iter()
        .map(|e| refs_from_selection(&wcs(&app, &st, &setup), std::slice::from_ref(e), Geometry::Edges).refs)
        .collect::<Vec<_>>();
    let form_on = |app: &SolveApp, edge: &[String]| {
        let mut form = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Contour);
        form.geometry = edge.to_vec();
        (form.top, form.bottom) = ("21 mm".into(), "0 mm".into());
        form
    };
    let walls = |app: &SolveApp, i: usize| match &app.session.doc.manufacture.setups[0].operations[i].kind {
        OperationKind::ThreeAxis(Strategy::Contour2d { passes, .. }) => passes.radial_stock_to_leave,
        k => panic!("{k:?}"),
    };
    let save = |app: &mut SolveApp, form: &OperationForm| {
        let (id, params) = form.save_command(&app.session.doc).unwrap();
        run(app, id, params)
    };
    let edge = &round[0];
    let first = form_on(&app, edge);
    let rough = save(&mut app, &first)["operation"].as_str().unwrap().to_string();
    assert_eq!(walls(&app, 0), 0.0);

    let mut form = form_on(&app, edge);
    refresh_finish_after(&app, None, &mut form);
    let offered = form.finish_after.read.clone().unwrap().before;
    assert_eq!(offered.iter().map(|c| c.operation.as_str()).collect::<Vec<_>>(), [rough.as_str()]);
    form.leave_on.push(rough.clone());
    assert_eq!(walls(&app, 0), 0.0, "a tick alone changes nothing");
    // The answer not in yet: Save says so rather than leave stock on a guess.
    let ctx = egui::Context::default();
    form.bottom = "1 mm".into();
    refresh_finish_after(&app, Some(&ctx), &mut form);
    assert!(form.finish_after.read.is_none() && form.leave_on.len() == 1);
    assert_eq!(form.save_command(&app.session.doc).unwrap_err(), tr!("ui.cam_op_leave_on_wait"));
    // Not as deep as the one before it any more: the tick goes with the offer.
    let since = std::time::Instant::now();
    while form.finish_after.job.is_some() {
        assert!(since.elapsed().as_secs() < 60, "the read never ended");
        refresh_finish_after(&app, Some(&ctx), &mut form);
    }
    assert!(form.leave_on.is_empty());

    form.bottom = "0 mm".into();
    form.leave_on.push(rough);
    form.finish_after = PartRead::default();
    refresh_finish_after(&app, None, &mut form);
    save(&mut app, &form);
    assert!((walls(&app, 0) - offered[0].leaves).abs() < 1e-9 && walls(&app, 1) == 0.0);
    run(&mut app, "edit.undo", json!({}));
    assert_eq!((walls(&app, 0), app.session.doc.manufacture.setups[0].operations.len()), (0.0, 1));
}

/// The picks are read on a worker thread, so the form never waits on a big part (Verify Vera,
/// 2026-12-23): no line until the answer for the picks as they are now is in, and an answer for
/// picks taken back never shows, whether it lands before or after the change.
#[test]
fn an_answer_about_other_picks_never_shows_on_the_form() {
    let (mut app, setup) = job();
    let p = program(&mut app);
    let ctx = egui::Context::default();
    let st = app.session.world_state().unwrap();
    let refs = |e: &Sel| refs_from_selection(&wcs(&app, &st, &setup), std::slice::from_ref(e), Geometry::Edges).refs;
    let mut form = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Contour);
    form.side = 1;
    form.bottom = "12 mm".into();
    // The hole's rim, which the tool doesn't go into, and the picks it has nothing to say of.
    let mut read = |g: Vec<String>| {
        form.geometry = g;
        refresh_tool_fit(&app, None, &mut form);
        form.tool_fit.read.as_ref().is_some_and(|f| f.fit.shut.is_some())
    };
    let (shut, other): (Vec<_>, Vec<_>) = level_edges(&app, &setup).iter().map(refs).partition(|g| read(g.clone()));
    let (hole, block) = (shut[0].clone(), other[0].clone());
    let ended = |form: &OperationForm| {
        let since = std::time::Instant::now();
        while form.tool_fit.job.as_ref().is_some_and(|j| j.answer.get().is_none()) {
            assert!(since.elapsed().as_secs() < 60, "the read never ended");
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    };
    for lands_first in [true, false] {
        let mut form = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Contour);
        form.side = 1;
        form.bottom = "12 mm".into();
        form.geometry = hole.clone();
        refresh_tool_fit(&app, Some(&ctx), &mut form);
        assert!(form.tool_fit.read.is_none() && form.tool_fit.job.is_some(), "read on the window's thread");
        if lands_first {
            ended(&form);
        }
        form.geometry = block.clone();
        for _ in 0..3 {
            refresh_tool_fit(&app, Some(&ctx), &mut form);
            assert!(form.tool_fit.read.as_ref().is_none_or(|f| f.fit.shut.is_none()), "the hole's answer for the block");
            ended(&form);
        }
        refresh_tool_fit(&app, Some(&ctx), &mut form);
        assert!(form.tool_fit.job.is_none() && form.tool_fit.read.as_ref().is_none_or(|f| f.fit.shut.is_none()));
        // And back: the hole's own answer comes, once.
        form.geometry = hole.clone();
        refresh_tool_fit(&app, Some(&ctx), &mut form);
        assert!(form.tool_fit.read.is_none(), "an answer before it was read");
        ended(&form);
        refresh_tool_fit(&app, Some(&ctx), &mut form);
        assert!(form.tool_fit.read.as_ref().is_some_and(|f| f.fit.shut.is_some()));
        // Taken back while it is read: nothing said, whatever lands.
        form.geometry = block.clone();
        refresh_tool_fit(&app, Some(&ctx), &mut form);
        form.geometry.clear();
        refresh_tool_fit(&app, Some(&ctx), &mut form);
        ended(&form);
        refresh_tool_fit(&app, Some(&ctx), &mut form);
        assert!(form.tool_fit.read.is_none());
    }
}

/// No box opens blank (George, 2026-12-17): a contour's stepdown shows the full depth and
/// follows the heights, a bore's pitch shows 10% of the tool and is saved as the tool's own, the
/// hole size range shows the tool's diameter. A typed value stays.
#[test]
fn boxes_that_were_blank_show_what_drives_them_until_typed_over() {
    let (mut app, setup) = job();
    let p = program(&mut app);
    let st = app.session.world_state().unwrap();
    let all: Vec<Sel> = faces(&app).into_iter().map(|(p, _)| p).collect();
    let holes = refs_from_selection(&wcs(&app, &st, &setup), &all, Geometry::Holes).refs;
    let doc = &app.session.doc;
    let mut contour = OperationForm::new(doc, &p, &setup, StrategyChoice::Contour);
    contour.bottom = "12 mm".into();
    contour.drive_defaults(doc);
    assert_eq!(contour.stepdown, "9 mm", "21 mm down to 12 mm: one pass");
    contour.bottom = "15 mm".into();
    contour.drive_defaults(doc);
    assert_eq!(contour.stepdown, "6 mm", "follows the bottom");
    contour.stepdown = "2 mm".into();
    contour.bottom = "12 mm".into();
    contour.drive_defaults(doc);
    assert_eq!(contour.stepdown, "2 mm", "a typed stepdown stays");
    contour.stepdown.clear();
    contour.drive_defaults(doc);
    assert_eq!(contour.stepdown, "9 mm", "cleared, it is driven again");
    // Top and bottom at one height is told, once there is something to cut.
    let mut flat = contour.clone();
    flat.bottom = flat.top.clone();
    flat.geometry = vec!["Part::edge".into()];
    assert_eq!(flat.no_depth(doc), Some(tr!("ui.cam_op_no_depth")));
    flat.geometry.clear();
    assert_eq!(flat.no_depth(doc), None);
    contour.geometry = vec!["Part::edge".into()];
    assert_eq!(contour.no_depth(doc), None);
    contour.geometry.clear();

    let mut bore = OperationForm::new(doc, &p, &setup, StrategyChoice::Bore);
    bore.drive_defaults(doc);
    assert_eq!(bore.bore_pitch, "1 mm", "10% of the 10 mm end mill");
    assert_eq!((bore.hole_from.as_str(), bore.hole_to.as_str()), ("10 mm", "10 mm"));
    bore.geometry = holes;
    bore.bottom = "5 mm".into();
    assert!(bore.command(doc).unwrap().1["kind"]["pitch"].is_null(), "the shown 10% is the tool's own");
    bore.bore_pitch = "1.5 mm".into();
    bore.drive_defaults(doc);
    assert_eq!(bore.bore_pitch, "1.5 mm");
    assert_eq!(bore.command(doc).unwrap().1["kind"]["pitch"], 1.5);
    // How far it goes past a through hole follows the tool until it is typed; 0 is a typed one.
    let past = doc.manufacture.tool(&bore.tool).unwrap().bore_break_through();
    assert_eq!(bore.bore_through, crate::length_input::shown(doc, past));
    let saved = |form: &OperationForm| form.command(doc).unwrap().1["kind"].get("break_through").and_then(Value::as_f64);
    bore.filled.bottom = Some(bore.bottom.clone());
    assert!(bore.bores_past_the_end() && saved(&bore).is_none());
    for (typed, mm) in [("9 mm", 9.0), ("0", 0.0)] {
        bore.bore_through = typed.into();
        bore.drive_defaults(doc);
        assert_eq!(saved(&bore), Some(mm));
    }
    // A bottom somebody typed is where it stops, and a boss has no far side: no box, nothing saved.
    bore.filled.bottom = None;
    assert!(!bore.bores_past_the_end() && saved(&bore).is_none());
    bore.filled.bottom = Some(bore.bottom.clone());
    bore.internal = false;
    assert!(!bore.bores_past_the_end() && saved(&bore).is_none());
}

/// A new drilling picks every hole its drill fits, in one operation (George, 2026-12-07); a
/// hole picked by hand stops the next tool replacing the list.
#[test]
fn a_new_drilling_picks_every_hole_its_drill_fits() {
    let (mut app, setup) = job();
    let mut drill = end_mill();
    drill["id"] = json!("dr8");
    drill["number"] = json!(8);
    drill["kind"] = json!("drill");
    drill["diameter"] = json!(8.0);
    drill["tip_angle"] = json!(118f64.to_radians());
    let mut small = drill.clone();
    small["id"] = json!("dr5");
    small["number"] = json!(5);
    small["diameter"] = json!(5.0);
    run(&mut app, "cam.tools.add", json!({"tools": [drill, small]}));
    let p = program(&mut app);
    let mut form = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Drill);
    form.tool = "dr8".into();
    holes_for_tool(&mut app, &mut form);
    assert_eq!(form.geometry.len(), 1, "the 8 mm hole: {:?}", form.geometry);
    assert!(form.auto_holes);
    assert_eq!(form.auto_holes_said, tr!("ui.cam_op_holes_for_tool", count = "1", size = "8 mm").to_string());
    assert_eq!(form.note, None, "told in the hover, not on the form");
    // A real warning still shows on the form (Verify Vera, 2026-12-23): a height pick with nothing
    // selected, and no hole for the next tool.
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let shown = |app: &mut SolveApp, form: &mut OperationForm, words: &str| {
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(420.0, 3000.0));
        let mut nodes = Vec::new();
        for _ in 0..2 {
            let mut out = ctx.run_ui(egui::RawInput { screen_rect: Some(screen), ..Default::default() }, |ui| {
                show(app, ui, &p, form, &mut None, &mut None);
            });
            out.textures_delta.clear();
            nodes = out.platform_output.accesskit_update.map(|u| u.nodes).unwrap_or_default();
        }
        nodes.iter().any(|(_, n)| n.value() == Some(words) || n.label() == Some(words))
    };
    let said = form.auto_holes_said.clone();
    assert!(!shown(&mut app, &mut form, &said));
    form.pick_into = PickInto::Height(HeightPick::Top);
    form.note = selected_height(&mut app, &form, HeightPick::Top).err();
    form.pick_into = PickInto::Geometry;
    assert!(form.auto_holes, "the holes are still the form's own pick");
    assert!(shown(&mut app, &mut form, tr!("ui.cam_op_height_need_pick")));
    // Another drill: no hole its size, so the list follows it to empty; back again, back in.
    form.tool = "dr5".into();
    holes_for_tool(&mut app, &mut form);
    assert!(form.geometry.is_empty());
    // Nothing is wrong, so nothing is said in sight: the row's hover has it.
    assert_eq!((form.note.as_deref(), form.auto_holes_said.as_str()), (None, tr!("ui.cam_op_no_hole_for_tool", size = "5 mm").as_ref()));
    form.tool = "dr8".into();
    holes_for_tool(&mut app, &mut form);
    assert_eq!(form.geometry.len(), 1);
    // Picked by hand from here: a tool change leaves the list alone.
    form.auto_holes = false;
    form.tool = "dr5".into();
    holes_for_tool(&mut app, &mut form);
    assert_eq!(form.geometry.len(), 1);
}

/// A new drilling leaves out a hole the tool can only reach through the part, and says so (Bill,
/// 2026-12-25: it took one under a web and went through the web). A click still picks it.
#[test]
fn a_new_drilling_leaves_out_a_hole_with_part_over_it() {
    let (mut app, setup) = job();
    // The same size up from the bottom, 8 mm short of the top; and one of 5 mm, alone in its size.
    run(&mut app, "solid.cylinder", json!({"diameter": 8, "height": 12, "base": [8, 8, 0], "operation": "cut", "targets": ["Part"]}));
    run(&mut app, "solid.cylinder", json!({"diameter": 5, "height": 12, "base": [32, 8, 0], "operation": "cut", "targets": ["Part"]}));
    let drill = |id: &str, number: u32, d: f64| {
        let mut t = end_mill();
        (t["id"], t["number"], t["kind"], t["diameter"]) = (json!(id), json!(number), json!("drill"), json!(d));
        t["tip_angle"] = json!(118f64.to_radians());
        t
    };
    run(&mut app, "cam.tools.add", json!({"tools": [drill("dr8", 8, 8.0), drill("dr5", 5, 5.0)]}));
    let p = program(&mut app);
    let mut form = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Drill);
    let covered = |size: &str| tr!("ui.cam_op_holes_covered", count = "1", size = size).to_string();
    form.tool = "dr8".into();
    holes_for_tool(&mut app, &mut form);
    assert_eq!(form.geometry.len(), 2, "every hole stays until the part is read");
    drop_covered(&mut app, None, &mut form);
    assert_eq!((form.geometry.len(), form.diameters.len()), (1, 1), "{:?}", form.geometry);
    assert_eq!(form.note, Some(covered("8 mm")), "said on the form, not only in the row's hover");
    let every: Vec<String> = all_holes(&mut app, &form).into_iter().filter(|(_, d)| (d - 8.0).abs() < 1e-6).map(|(r, _)| r).collect();
    assert_eq!(every.len(), 2);
    // Added by hand, it stays.
    add_holes(&mut app, &mut form, |d| (d - 8.0).abs() < 1e-6);
    form.auto_holes = false;
    drop_covered(&mut app, None, &mut form);
    assert_eq!(form.geometry.len(), 2);
    (form.auto_holes, form.tool) = (true, "dr5".into());
    holes_for_tool(&mut app, &mut form);
    drop_covered(&mut app, None, &mut form);
    assert!(form.geometry.is_empty() && !form.auto_holes);
    assert_eq!(form.note, Some(covered("5 mm")));

    // Looked at from the other side, the tool gets to it (Verify Vera): the form picks again.
    let look = |app: &mut SolveApp, form: &mut OperationForm| {
        holes_for_tool(app, form);
        drop_covered(app, None, form);
        form.geometry.len()
    };
    let under = Some(([0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, -1.0]));
    form.take_plane(&app.session.doc, 1, under);
    assert_eq!((look(&mut app, &mut form), form.note.clone()), (1, None));
    form.take_plane(&app.session.doc, 0, None);
    assert_eq!(look(&mut app, &mut form), 0);
    // One blind from above, gone when looked at from under; nothing picked by hand is
    // replaced, and a list emptied by hand stays empty.
    run(&mut app, "solid.cylinder", json!({"diameter": 8, "height": 12, "base": [32, 22, 8], "operation": "cut", "targets": ["Part"]}));
    form.tool = "dr8".into();
    assert_eq!(look(&mut app, &mut form), 2, "the through one and the one from above");
    let from_above = form.geometry.clone();
    form.take_plane(&app.session.doc, 1, under);
    assert_eq!(look(&mut app, &mut form), 2, "the through one and the one from under");
    assert_ne!(form.geometry, from_above);
    form.auto_holes = false;
    form.take_plane(&app.session.doc, 0, None);
    assert_eq!(look(&mut app, &mut form), 0, "picked by hand for the other way");
    form.clear_picks();
    form.take_plane(&app.session.doc, 1, under);
    assert_eq!(look(&mut app, &mut form), 0, "emptied by hand");
}

/// A drilling can chamfer its holes' top edges (George, 2026-12-07; contract #236): sized by
/// width or top diameter, a hole picked by a click on its top edge, no tap while it chamfers, and a
/// chamfering tool's size never picks holes. It saves and reads back.
#[test]
fn a_drilling_chamfers_its_holes_top_edges() {
    let (mut app, setup) = job();
    let mut spot = end_mill();
    spot["id"] = json!("sp90");
    spot["number"] = json!(12);
    spot["kind"] = json!("spot_drill");
    spot["diameter"] = json!(8.0);
    spot["tip_angle"] = json!(std::f64::consts::FRAC_PI_2);
    run(&mut app, "cam.tools.add", json!({"tools": [spot]}));
    let p = program(&mut app);
    let mut form = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Drill);
    form.hole_chamfer = true;
    form.tool = "sp90".into();
    holes_for_tool(&mut app, &mut form);
    assert!(form.geometry.is_empty(), "an 8 mm spot drill picks no 8 mm holes while it chamfers");

    // A click on the hole's top edge picks it, by its wall.
    let top = |q: &Vec3| ((q.x - 20.0).det_hypot(q.y - 15.0) - 4.0).abs() < 1e-6 && (q.z - 20.0).abs() < 1e-6;
    click_edge(&mut app, top);
    live_pick(&mut app, &mut form, false);
    assert_eq!(form.geometry.len(), 1, "{:?} {:?}", form.geometry, form.note);
    assert!(form.geometry[0].starts_with("Part::") && !form.geometry[0].contains('|'), "a face name: {}", form.geometry[0]);
    refresh_shown(&app, &mut form);
    assert_eq!(form.shown.rows.iter().map(|r| r.kind).collect::<Vec<_>>(), vec![RowKind::Hole]);
    // A top edge a toolpath was saved with is shown as one, and a click on it takes it out.
    let wall = std::mem::take(&mut form.geometry);
    click_edge(&mut app, top);
    form.geometry = {
        let st = app.session.world_state().unwrap();
        let at = Level { session: &app.session, state: &st, setup: &setup, plane: None, walls: false, climbs: false, uprights: false };
        hole_rims(&at, &app.session.selection)
    };
    refresh_shown(&app, &mut form);
    assert_eq!(form.shown.rows.iter().map(|r| r.label.as_str()).collect::<Vec<_>>(), vec![tr!("ui.cam_op_row_hole_top", n = "1").as_str()]);
    click_edge(&mut app, top);
    live_pick(&mut app, &mut form, false);
    assert!(form.geometry.is_empty(), "{:?}", form.geometry);
    form.geometry = wall;
    // Unticked, the top edge still stands for its hole;
    // a second click takes it out, a third puts it back.
    form.hole_chamfer = false;
    let before = form.geometry.clone();
    click_edge(&mut app, top);
    live_pick(&mut app, &mut form, false);
    assert!(form.geometry.is_empty());
    click_edge(&mut app, top);
    live_pick(&mut app, &mut form, false);
    assert_eq!(form.geometry, before);
    // A straight edge is no hole's rim.
    click_edge(&mut app, |q: &Vec3| q.y.abs() < 1e-9 && (q.z - 20.0).abs() < 1e-9);
    live_pick(&mut app, &mut form, false);
    assert_eq!(form.geometry, before);
    form.hole_chamfer = true;

    // No tap while chamfering.
    form.cycle = 3;
    assert_eq!(form.command(&app.session.doc).unwrap_err(), tr!("ui.cam_op_hole_chamfer_no_tap"));
    form.cycle = 0;
    form.hole_chamfer_size = "0".into();
    assert!(form.command(&app.session.doc).unwrap_err().starts_with(tr!("ui.cam_op_hole_chamfer_width")));
    form.hole_chamfer_size = "0.5 mm".into();
    let (_, params) = form.command(&app.session.doc).unwrap();
    assert_eq!(params["kind"]["chamfer"], json!({"by": "width", "width": 0.5}));
    form.hole_chamfer_by = 1;
    form.hole_chamfer_size = "9 mm".into();
    let (id, params) = form.command(&app.session.doc).unwrap();
    assert_eq!(params["kind"]["chamfer"], json!({"by": "top_diameter", "diameter": 9.0}));
    let op = run(&mut app, id, params)["operation"].as_str().unwrap().to_string();
    let p2 = program(&mut app);
    let back = OperationForm::edit(&app.session.doc, &p2, &op).unwrap();
    assert_eq!((back.hole_chamfer, back.hole_chamfer_by, back.hole_chamfer_size.as_str()), (true, 1, "9 mm"));
    assert_eq!(back.geometry, form.geometry);
    // Unticked, a drilling saves no chamfer at all.
    form.hole_chamfer = false;
    let (_, params) = form.command(&app.session.doc).unwrap();
    assert!(params["kind"].get("chamfer").is_none_or(Value::is_null), "{}", params["kind"]);
}

/// The tool list offers the job's tools, then the setup's machine's library tools not in the
/// job yet (George via Tess, 2026-12-07); picking one brings it into the job at a free number,
/// keeping its library id, and into the form.
#[test]
fn a_library_tool_is_offered_after_the_jobs_and_joins_the_job_when_picked() {
    let (mut app, setup) = job();
    let p = program(&mut app);
    let mut form = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Drill);
    let mut drill = end_mill();
    drill["id"] = json!("lib-dr8");
    drill["number"] = json!(3);
    drill["length_offset"] = json!(3);
    drill["diameter_offset"] = json!(3);
    drill["kind"] = json!("drill");
    drill["diameter"] = json!(8.0);
    drill["tip_angle"] = json!(118f64.to_radians());
    let mut same = end_mill();
    same["number"] = json!(3);
    let mut probe = end_mill();
    probe["id"] = json!("lib-probe");
    probe["number"] = json!(40);
    probe["kind"] = json!("probe");
    form.library = crate::manufacture_tool_shelf::Shelf::of("K", &[drill, same, probe]);
    let offered = |app: &SolveApp, form: &OperationForm| -> Vec<Value> {
        let job = &app.session.doc.manufacture;
        let shop = crate::manufacture_tool_choice::offered(&form.library.tools, job, None, StrategyChoice::Drill, |_| true);
        shop.into_iter().map(|(_, t)| crate::manufacture_tool_picker::linked(&t.record, &t.library)).collect()
    };
    // The job's em10 is not offered again; a probe is not offered to a drilling.
    let mut tools = offered(&app, &form);
    assert_eq!(tools.iter().map(|t| t["id"].clone()).collect::<Vec<_>>(), [json!("lib-dr8")]);
    let tool = tools.remove(0);
    take_library_tool(&mut app, &p, &mut form, tool);
    let p2 = program(&mut app);
    let added = p2["tools"].as_array().unwrap().iter().find(|t| t["id"] == "lib-dr8").cloned().expect("in the job");
    assert_eq!(added["number"], 4, "T3 is the job's end mill, so the next free number");
    assert_eq!((&added["length_offset"], &added["diameter_offset"]), (&json!(4), &json!(4)), "H and D go with the T number");
    assert_eq!(form.tool, "lib-dr8");
    assert_eq!(form.note.as_deref(), Some("T3 is taken in this job, so this tool is T4."));
    assert_eq!(added["source"]["library"], "K", "linked to its library, as one added in the Tools panel");
    assert!(offered(&app, &form).is_empty(), "now a job tool");
}

#[test]
fn a_bad_value_is_refused_with_its_field() {
    let (mut app, setup) = job();
    let p = program(&mut app);
    let mut form = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Face);
    form.stepdown = "two".into();
    let e = form.command(&app.session.doc).unwrap_err();
    assert!(e.starts_with(tr!("ui.cam_op_stepdown")), "{e}");
    form.stepdown = "1".into();
    form.tool.clear();
    assert_eq!(form.command(&app.session.doc).unwrap_err(), tr!("ui.cam_op_need_tool"));
}

#[test]
fn heights_come_from_the_measured_geometry() {
    let (mut app, setup) = job();
    let p = program(&mut app);
    let doc = &app.session.doc;
    let measure = json!({"items": [{"ref": "Part::a", "kind": "plane", "z_min": 12.0, "z_max": 12.0}, {"ref": "Part::b", "kind": "plane", "z_min": 8.0, "z_max": 8.0}],
                         "part_top": 20.0, "stock_top": 21.0, "stock_bottom": 0.0});
    let mut pocket = OperationForm::new(doc, &p, &setup, StrategyChoice::Pocket);
    pocket.take_heights(doc, &measure);
    assert_eq!(
        (pocket.top.as_str(), pocket.bottom.as_str(), pocket.retract.as_str()),
        ("20 mm", "8 mm", "26 mm"),
        "5 over the stock, which stands over the part"
    );
    let mut face = OperationForm::new(doc, &p, &setup, StrategyChoice::Face);
    face.take_heights(doc, &measure);
    assert_eq!((face.top.as_str(), face.bottom.as_str()), ("21 mm", "20 mm"));
    // A body stock has no stock top: Face starts at the part's.
    let mut body_stock = measure.clone();
    body_stock["stock_top"] = Value::Null;
    face.take_heights(doc, &body_stock);
    assert_eq!(face.top, "20 mm");
}

#[test]
fn a_height_the_person_typed_stays_when_the_picks_change() {
    let (mut app, setup) = job();
    let p = program(&mut app);
    let doc = &app.session.doc;
    let floors = |z: f64| json!({"items": [{"ref": "Part::a", "kind": "plane", "z_min": z, "z_max": z}], "part_top": 20.0, "stock_top": 21.0, "stock_bottom": 0.0});
    let mut pocket = OperationForm::new(doc, &p, &setup, StrategyChoice::Pocket);
    pocket.take_heights(doc, &floors(12.0));
    assert_eq!((pocket.top.as_str(), pocket.bottom.as_str()), ("20 mm", "12 mm"));
    // The person types a top and a retract; then adds a deeper floor.
    pocket.top = "19 mm".into();
    pocket.retract = "30 mm".into();
    pocket.take_heights(doc, &floors(8.0));
    assert_eq!((pocket.top.as_str(), pocket.retract.as_str()), ("19 mm", "30 mm"), "typed heights stay");
    assert_eq!((pocket.bottom.as_str(), pocket.clearance.as_str()), ("8 mm", "31 mm"), "the others follow the picks");
    // A typed bottom stays too.
    pocket.bottom = "5 mm".into();
    pocket.take_heights(doc, &floors(10.0));
    assert_eq!(pocket.bottom, "5 mm");

    // An edited operation's saved heights are the person's.
    let mut face = OperationForm::new(doc, &p, &setup, StrategyChoice::Face);
    face.top = "21.5 mm".into();
    let (id, params) = face.command(doc).unwrap();
    let op = run(&mut app, id, params)["operation"].as_str().unwrap().to_string();
    let p = program(&mut app);
    let doc = &app.session.doc;
    let mut edit = OperationForm::edit(doc, &p, &op).unwrap();
    edit.take_heights(doc, &floors(2.0));
    assert_eq!(edit.top, "21.5 mm");
}

#[test]
fn an_operation_with_no_form_keeps_its_strategy_and_a_tilted_one_its_plane() {
    let (mut app, setup) = job();
    let passes = json!({"top": 20.0, "bottom": 10.0, "stepdown": 1.0, "stepover": 4.0, "radial_stock_to_leave": 0.0,
                        "axial_stock_to_leave": 0.0, "clearance_height": 30.0, "retract_height": 25.0, "ramp_angle": null, "lead_radius": 1.0});
    let adaptive = json!({"kind": "three_axis", "strategy": "scallop3d", "faces": ["Part::F1:top"], "passes": passes});
    let tilted = json!({"kind": "positional", "origin": [0.0, 0.0, 20.0], "x_axis": [1.0, 0.0, 0.0], "z_axis": [0.0, 1.0, 0.0],
                        "strategy": {"strategy": "face", "passes": passes}});
    let a =
        run(&mut app, "cam.operation.create", json!({"setup": setup, "tool": "em10", "kind": adaptive}))["operation"].as_str().unwrap().to_string();
    let b = run(&mut app, "cam.operation.create", json!({"setup": setup, "tool": "em10", "kind": tilted}))["operation"].as_str().unwrap().to_string();
    let p = program(&mut app);

    let mut form = OperationForm::edit(&app.session.doc, &p, &a).unwrap();
    assert!(form.kept_kind.is_some());
    form.spindle_rpm = "8000".into();
    let (_, params) = form.command(&app.session.doc).unwrap();
    assert_eq!(params["kind"], p["setups"][0]["operations"][0]["kind"]);
    assert_eq!(params["spindle_rpm"], 8000.0);

    let mut form = OperationForm::edit(&app.session.doc, &p, &b).unwrap();
    assert_eq!(form.strategy, StrategyChoice::Face);
    form.stepdown = "2 mm".into();
    let (_, params) = form.command(&app.session.doc).unwrap();
    assert_eq!(params["kind"]["kind"], "positional");
    assert_eq!(params["kind"]["z_axis"], json!([0.0, 1.0, 0.0]));
    assert_eq!(params["kind"]["strategy"]["passes"]["stepdown"], 2.0);
    run(&mut app, "cam.operation.update", params);
}

#[test]
fn an_engraving_starts_from_the_shops_defaults_and_reads_back() {
    let (mut app, setup) = job();
    let p = program(&mut app);
    let mut form = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Engrave);
    // 0.125 in letters, 0.005 in deep, R 0.1 in above, F15 E10.
    assert_eq!((form.letter_height.as_str(), form.depth.as_str(), form.engrave_clearance.as_str()), ("3.175 mm", "0.127 mm", "2.54 mm"));
    assert_eq!((form.cutting_feed.as_str(), form.plunge_feed.as_str()), ("381", "254"), "F15 E10 in/min, shown per minute in mm");
    assert_eq!(form.engrave_top, "21 mm", "the stock top until a face is picked");
    assert!(form.command(&app.session.doc).is_err(), "no text yet");

    // A face gives the height and is kept by name.
    let st = app.session.world_state().unwrap();
    let flat: Vec<Sel> = faces(&app).into_iter().filter(|(_, s)| matches!(s, Some(FaceSurface::Plane { .. }))).map(|(p, _)| p).collect();
    let one = refs_from_selection(&wcs(&app, &st, &setup), &flat, Geometry::Surface);
    assert_eq!((one.refs.len(), one.skipped), (1, flat.len() - 1), "one face, the top");
    form.geometry = one.refs;
    form.engrave_top = "20 mm".into();
    form.text = "12-3456 REV A".into();
    form.start_x = "5 mm".into();
    form.start_y = "4 mm".into();
    form.angle = "90 deg".into();
    let (id, params) = form.command(&app.session.doc).unwrap();
    let op = run(&mut app, id, params)["operation"].as_str().unwrap().to_string();
    let p = program(&mut app);
    let kind = &p["setups"][0]["operations"][0]["kind"];
    assert_eq!(kind["strategy"], "engrave");
    assert_eq!(kind["content"], json!({"content": "text", "text": "12-3456 REV A"}));
    assert_eq!(kind["start"], json!([5.0, 4.0]));
    assert_eq!(kind["face"], json!(form.geometry[0]));
    assert!((kind["angle"].as_f64().unwrap() - std::f64::consts::FRAC_PI_2).abs() < 1e-12);
    assert_eq!(kind["sharp_corners"], true);

    let back = OperationForm::edit(&app.session.doc, &p, &op).unwrap();
    assert_eq!(back.strategy, StrategyChoice::Engrave);
    assert_eq!((back.text.as_str(), back.angle.as_str(), back.depth.as_str()), ("12-3456 REV A", "90 deg", "0.127 mm"));
    assert_eq!(back.geometry, form.geometry);
}

#[test]
fn a_deep_or_tall_engraving_asks_again_and_a_serial_number_takes_digits() {
    let (mut app, setup) = job();
    let p = program(&mut app);
    let mut form = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Engrave);
    form.serial = true;
    form.digits = "5".into();
    let (_, params) = form.command(&app.session.doc).unwrap();
    assert_eq!(params["kind"]["content"], json!({"content": "serial_number", "digits": 5}));

    form.depth = "1 mm".into();
    let warning = form.engrave_warning(&app.session.doc).unwrap();
    assert_eq!(form.command(&app.session.doc).unwrap_err(), warning);
    form.ask_again = Some(warning);
    assert!(form.command(&app.session.doc).is_ok(), "the same values again are kept");
    form.letter_height = "30 mm".into();
    assert!(form.command(&app.session.doc).is_err(), "a new reason asks again");
    form.depth = "0.5 mm".into();
    form.letter_height = "20 mm".into();
    assert_eq!(form.engrave_warning(&app.session.doc), None);
    let params = form.command(&app.session.doc).unwrap().1;
    run(&mut app, "cam.operation.create", params);
}

#[test]
fn editing_keeps_what_the_form_does_not_show() {
    let (mut app, setup) = job();
    let passes = json!({"top": 20.0, "bottom": 10.0, "stepdown": 1.0, "stepover": 4.0, "radial_stock_to_leave": 0.0,
                        "axial_stock_to_leave": 0.0, "clearance_height": 30.0, "retract_height": 25.0, "ramp_angle": 0.05,
                        "lead_radius": 1.0, "helix_diameter": 14.0});
    let face = json!({"kind": "three_axis", "strategy": "face", "passes": passes});
    let op = run(&mut app, "cam.operation.create", json!({"setup": setup, "tool": "em10", "kind": face}))["operation"].as_str().unwrap().to_string();
    let p = program(&mut app);
    let mut form = OperationForm::edit(&app.session.doc, &p, &op).unwrap();
    form.stepdown = "2 mm".into();
    let (id, params) = form.command(&app.session.doc).unwrap();
    run(&mut app, id, params);
    let saved = &program(&mut app)["setups"][0]["operations"][0]["kind"]["passes"];
    assert_eq!(saved["stepdown"], 2.0);
    assert_eq!(saved["helix_diameter"], 14.0, "kept though the form has no box for it");
    // A new operation has none.
    let fresh = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Face);
    assert_eq!(fresh.command(&app.session.doc).unwrap().1["kind"]["passes"]["helix_diameter"], Value::Null);
}

#[test]
fn a_face_sets_the_tool_orientation_and_picks_follow_its_plane() {
    let (mut app, setup) = job();
    let p = program(&mut app);
    let mut form = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Pocket);
    let right = faces(&app).into_iter().find(|(_, s)| matches!(s, Some(FaceSurface::Plane { normal, .. }) if normal.x > 0.99)).unwrap().0;
    let bottom = faces(&app).into_iter().find(|(_, s)| matches!(s, Some(FaceSurface::Plane { normal, .. }) if normal.z < -0.99)).unwrap().0;

    // Select face with nothing picked yet: Save says what to do.
    form.take_plane(&app.session.doc, 1, None);
    form.geometry = vec!["Part::anything".into()];
    assert_eq!(form.command(&app.session.doc).unwrap_err(), tr!("ui.cam_op_plane_none"));
    form.geometry.clear();
    app.session.selection = vec![];
    pick_plane(&mut app, &mut form, PlaneChange::Face);
    assert_eq!(form.plane_note.as_deref(), Some(tr!("ui.cam_op_plane_need_face")));

    // The right side (x = 40): the tool along +X, the WCS origin moved onto it, X from WCS Y.
    app.session.selection = vec![right.clone()];
    pick_plane(&mut app, &mut form, PlaneChange::Face);
    assert_eq!(form.plane_note, None);
    assert_eq!(form.work_plane, Some(([40.0, 0.0, 0.0], [0.0, 1.0, 0.0], [1.0, 0.0, 0.0])));
    assert!(form.plane_info.as_deref().is_some_and(|i| i.contains("no machine")), "{:?}", form.plane_info);
    assert!(form.plane_face.is_some());
    pick_plane(&mut app, &mut form, PlaneChange::Flip);
    assert_eq!(form.work_plane.map(|p| p.1), Some([0.0, -1.0, 0.0]));

    // In that plane the side is a floor and the top is not.
    let st = app.session.world_state().unwrap();
    let at = Level { session: &app.session, state: &st, setup: &setup, plane: form.plane(), walls: false, climbs: false, uprights: false };
    assert_eq!(refs_from_selection(&at, &[top(&app)], Geometry::Floors).refs.len(), 0);
    let floor = refs_from_selection(&at, std::slice::from_ref(&right), Geometry::Floors).refs;
    assert_eq!(floor.len(), 1);
    form.geometry = floor;
    form.bottom = "-5 mm".into();
    let (id, params) = form.command(&app.session.doc).unwrap();
    assert_eq!(params["kind"]["kind"], "positional");
    let op = run(&mut app, id, params)["operation"].as_str().unwrap().to_string();
    let p = program(&mut app);
    let again = OperationForm::edit(&app.session.doc, &p, &op).unwrap();
    assert_eq!((again.orientation, again.work_plane), (1, form.work_plane));

    // The bottom faces down: with no machine to tilt that far, the plane is still taken (the
    // programmer decides, George 2026-12-08), with why in red.
    app.session.selection = vec![bottom];
    pick_plane(&mut app, &mut form, PlaneChange::Face);
    assert!(form.plane_out_of_reach, "{:?}", form.plane_info);
    assert!(form.plane_info.as_deref().is_some_and(|n| n.contains("points down")), "{:?}", form.plane_info);
    assert!(form.work_plane.is_some_and(|p| p.2[2] < -0.99), "{:?}", form.work_plane);
    assert!(form.plane_note.is_none());

    // Back to the setup's WCS: the plane and the picks made for it go.
    form.take_plane(&app.session.doc, 0, None);
    assert_eq!((form.work_plane, form.geometry.len(), form.plane_face.clone()), (None, 0, None));
    assert_eq!(form.note.as_deref(), Some(tr!("ui.cam_op_plane_picks_cleared")));
}

/// The casting's bores, 2026-12-25: picking the face a bore is square to dropped the bore already
/// picked, and said nothing. A hole along the new axis stays; one across it goes, and that is said.
#[test]
fn picking_the_tool_orientation_keeps_the_holes_along_it() {
    let (mut app, setup) = job();
    let p = program(&mut app);
    let hole = faces(&app).into_iter().find(|(_, s)| matches!(s, Some(FaceSurface::Cylinder { .. }))).unwrap().0;
    let right = faces(&app).into_iter().find(|(_, s)| matches!(s, Some(FaceSurface::Plane { normal, .. }) if normal.x > 0.99)).unwrap().0;
    let mut form = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Bore);
    let click = |app: &mut SolveApp, form: &mut OperationForm, on: &Sel| {
        app.session.selection = vec![on.clone()];
        live_pick(app, form, false);
    };
    click(&mut app, &mut form, &hole);
    let picked = form.geometry.clone();
    assert_eq!(picked.len(), 1, "{:?}", form.note);
    for (face, left, note) in [(top(&app), picked, None), (right, Vec::new(), Some(tr!("ui.cam_op_plane_picks_cleared")))] {
        turn_to(&app, &mut form, 1, None);
        form.pick_into = PickInto::PlaneFace;
        click(&mut app, &mut form, &face);
        assert_eq!(form.pick_into, PickInto::Geometry);
        assert!(form.work_plane.is_some(), "{:?}", form.plane_note);
        assert_eq!((form.geometry.clone(), form.note.as_deref()), (left, note));
    }
}

#[test]
fn switching_the_type_keeps_the_tool_heights_and_edges_that_still_apply() {
    let (mut app, setup) = job();
    let p = program(&mut app);
    let edge = level_edges(&app, &setup).remove(0);
    let st = app.session.world_state().unwrap();
    let mut form = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Contour);
    form.geometry = refs_from_selection(&wcs(&app, &st, &setup), std::slice::from_ref(&edge), Geometry::Edges).refs;
    form.top = "20 mm".into();
    form.bottom = "14 mm".into();
    form.stepdown = "1.5 mm".into();
    form.cutting_feed = "1234".into();
    let (id, params) = form.command(&app.session.doc).unwrap();
    let op = run(&mut app, id, params)["operation"].as_str().unwrap().to_string();

    // Edit it and turn the contour into a slot along the same edge.
    let p = program(&mut app);
    let tool = serde_json::from_value::<solidcraft_engine::doc::manufacture::Manufacture>(p.clone()).unwrap().tools[0].clone();
    let mut form = OperationForm::edit(&app.session.doc, &p, &op).unwrap();
    let edges = form.geometry.clone();
    assert_eq!(edges.len(), 1);
    form.switch_strategy(&app.session.doc, Some(&tool), StrategyChoice::Slot);
    assert_eq!(form.geometry, edges, "a slot takes edges too");
    assert_eq!((form.top.as_str(), form.bottom.as_str(), form.stepdown.as_str()), ("20 mm", "14 mm", "1.5 mm"));
    assert_eq!((form.tool.as_str(), form.cutting_feed.as_str()), ("em10", "1234"), "the tool and the typed feed stay");
    let (id, params) = form.command(&app.session.doc).unwrap();
    assert_eq!(id, "cam.operation.update");
    run(&mut app, id, params);
    let saved = &program(&mut app)["setups"][0]["operations"][0]["kind"];
    assert_eq!(saved["strategy"], "slot");
    assert_eq!(saved["edges"], json!(edges));

    // A pocket takes floors: the edges go, the heights stay. Engraving brings its own feeds.
    form.switch_strategy(&app.session.doc, Some(&tool), StrategyChoice::Pocket);
    assert!(form.geometry.is_empty());
    assert_eq!(form.bottom, "14 mm");
    form.switch_strategy(&app.session.doc, Some(&tool), StrategyChoice::Engrave);
    assert_eq!((form.cutting_feed.as_str(), form.plunge_feed.as_str()), ("381", "254"));
    form.switch_strategy(&app.session.doc, Some(&tool), StrategyChoice::Face);
    assert_eq!(form.cutting_feed, "2000", "back to the tool's preset");
}

/// The edge of Part whose points all pass `on`, as a click in the view.
fn click_edge(app: &mut SolveApp, on: impl Fn(&Vec3) -> bool) {
    let st = app.session.world_state().unwrap();
    let b = st.body("Part").unwrap();
    let all = b.body.edge_faces_and_points();
    let Some(i) = all.iter().position(|(_, pts)| pts.len() >= 2 && pts.iter().all(&on)) else {
        let ends: Vec<_> =
            all.iter().filter_map(|(_, p)| Some(([p.first()?.x, p.first()?.y, p.first()?.z], [p.last()?.x, p.last()?.y, p.last()?.z]))).collect();
        panic!("no such edge; the edges' ends: {ends:?}");
    };
    run(app, "select.set", json!({"items": [{"type": "edge", "body": "Part", "index": i, "point": [0.0, 0.0, 0.0]}]}));
}

/// Small chamfers start at a round size of the design's own unit (Bill, 2026-12-24: 0.019685 in).
#[test]
fn a_new_chamfer_starts_at_a_round_width_in_inches_too() {
    let (mut app, setup) = job();
    for (unit, width) in [("mm", "0.5 mm"), ("in", "0.02 in")] {
        run(&mut app, "document.units", json!({"units": unit}));
        let p = program(&mut app);
        let form = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Chamfer);
        assert_eq!([&form.chamfer_width, &form.hole_chamfer_size], [width, width], "{unit}");
    }
}

/// Bill, 2026-12-24, on a 2D Chamfer: "Click the edges to cut" stayed red after the edges were
/// picked, and with the edges un-picked the old toolpath stayed drawn beside "Edges: 0".
#[test]
fn picking_the_edges_clears_saves_red_line_and_un_picking_them_takes_the_toolpath_away() {
    use crate::manufacture_window::Form;
    let (app, setup) = job();
    let mut h = crate::scenario::Harness::new();
    *h.app = app;
    h.app.home.open = false;
    h.call("ui.resize", json!({"width": 1400, "height": 1000}));
    crate::manufacture_window::open(&mut h.app);
    let p = program(&mut h.app);
    let form = OperationForm::new(&h.app.session.doc, &p, &setup, StrategyChoice::Contour);
    let w = h.app.manufacture.as_mut().expect("window open");
    (w.live_on, w.form) = (true, Some(Form::Operation(Box::new(form))));
    h.settle();
    let error = |h: &crate::scenario::Harness| h.app.manufacture.as_ref().and_then(|w| w.error.clone());
    let edges = |h: &crate::scenario::Harness| match h.app.manufacture.as_ref().and_then(|w| w.form.as_ref()) {
        Some(Form::Operation(f)) => f.geometry.len(),
        _ => panic!("the form is open"),
    };
    let click = |h: &mut crate::scenario::Harness| {
        click_edge(&mut h.app, |q| q.y.abs() < 1e-9 && (q.z - 20.0).abs() < 1e-9);
        h.frames(2);
    };
    h.run(&json!([{"widget": tr!("ui.cam.save")}])).unwrap();
    assert_eq!(error(&h).as_deref(), Some(tr!("ui.cam_op_need_edges")));
    h.frames(2);
    assert!(error(&h).is_some(), "it stays until the edges are there");
    click(&mut h);
    assert!(edges(&h) > 0 && error(&h).is_none(), "{:?}", error(&h));

    let live = |h: &crate::scenario::Harness| h.app.manufacture.as_ref().is_some_and(|w| w.live.shown().is_some());
    for _ in 0..3000 {
        h.frame();
        if live(&h) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(live(&h), "the Contour's toolpath is drawn");
    click(&mut h);
    assert_eq!(edges(&h), 0, "a second click takes the loop out");
    assert!(!live(&h), "nothing is left to cut, so nothing is drawn");
}

/// A 2D chamfer saved before Width meant the extra past a modelled chamfer (2026-12-22) keeps
/// its old meaning when saved again with its Width unchanged (cut as before, shown red), and takes
/// the new one once Width is changed.
#[test]
fn a_chamfer_saved_before_width_meant_past_the_model_keeps_it_until_width_is_changed() {
    let (mut app, setup) = job();
    let p = program(&mut app);
    let mut form = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Chamfer);
    end_mill_picked(&app, &mut form);
    click_edge(&mut app, |q| q.y.abs() < 1e-9 && (q.z - 20.0).abs() < 1e-9);
    live_pick(&mut app, &mut form, false);
    assert!(!form.geometry.is_empty(), "{:?}", form.note);
    form.chamfer_width = "2 mm".into();
    let (id, mut params) = form.command(&app.session.doc).unwrap();
    assert_eq!(params["kind"]["past_model"], json!(true), "a new operation means extra past the model");
    // As an older file reads: `past_model` false (a command that leaves it out means true).
    params["kind"]["past_model"] = json!(false);
    let op = run(&mut app, id, params)["operation"].as_str().unwrap().to_string();
    let p = program(&mut app);
    let mut back = OperationForm::edit(&app.session.doc, &p, &op).unwrap();
    assert_eq!(back.chamfer_width, "2 mm");
    let (_, again) = back.command(&app.session.doc).unwrap();
    assert_eq!(again["kind"]["past_model"], json!(false), "saved unchanged: still cut as before");
    // The same length typed again, in other units: no change.
    back.chamfer_width = "0.07874015748 in".into();
    let (_, retyped) = back.command(&app.session.doc).unwrap();
    assert_eq!(retyped["kind"]["past_model"], json!(false), "the same 2 mm in inches is no change");
    back.chamfer_width = "0.07874 in".into();
    let (_, shown) = back.command(&app.session.doc).unwrap();
    assert_eq!(shown["kind"]["past_model"], json!(false), "as an inch form shows 2 mm: no change");
    back.chamfer_width = "2.0 mm".into();
    let (_, retyped) = back.command(&app.session.doc).unwrap();
    assert_eq!(retyped["kind"]["past_model"], json!(false));
    back.chamfer_width = "0.5 mm".into();
    let (_, changed) = back.command(&app.session.doc).unwrap();
    assert_eq!(changed["kind"]["past_model"], json!(true), "a new Width: extra past the model");
}

/// A chamfer already modelled on the part (George, 2026-12-07): a click on its face, or on its
/// wall-side edge, picks the edges along its wall side (the sharp edge it replaced, all round),
/// and takes its width; a chamfer mill at another angle is named.
#[test]
fn a_click_on_a_modelled_chamfer_picks_its_wall_edges_and_takes_its_width() {
    let (mut app, setup) = job();
    let tops = [[20.0, 0.0, 20.0], [40.0, 15.0, 20.0], [20.0, 30.0, 20.0], [0.0, 15.0, 20.0]];
    run(&mut app, "solid.chamfer", json!({"edges": tops, "distance": 2, "body": "Part"}));
    let mut chamfer_mill = end_mill();
    chamfer_mill["id"] = json!("cm90");
    chamfer_mill["number"] = json!(18);
    chamfer_mill["kind"] = json!("chamfer_mill");
    chamfer_mill["tip_angle"] = json!(std::f64::consts::FRAC_PI_2);
    run(&mut app, "cam.tools.add", json!({"tools": [chamfer_mill]}));
    let p = program(&mut app);
    let sloped: Vec<Sel> = {
        let st = app.session.world_state().unwrap();
        faces(&app)
            .into_iter()
            .map(|(f, _)| f)
            .filter(|f| matches!(f, Sel::Face { index, .. } if solidcraft_engine::cmd::manufacture_plane::chamfer_face(&st, &app.session, &setup, None, "Part", *index).is_some()))
            .collect()
    };
    assert_eq!(sloped.len(), 4, "the four chamfer faces, and no others");

    let mut form = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Chamfer);
    form.tool = "cm90".into();
    app.session.selection = vec![sloped[0].clone()];
    live_pick(&mut app, &mut form, false);
    assert_eq!(form.geometry.len(), 4, "one click: the wall-side edges all round: {:?}", form.geometry);
    // Width is what is cut past the modelled chamfer: 0, as modelled (George, 2026-12-22).
    assert_eq!(form.chamfer_width, "0 mm");
    assert_eq!(form.note.as_deref(), Some(tr!("ui.cam_op_chamfer_past_model", width = "2 mm").as_ref()));
    {
        // Every edge picked runs along the wall, 2 mm down: where the sharp edge was.
        let st = app.session.world_state().unwrap();
        let b = st.body("Part").unwrap();
        let names = solidcraft_engine::doc::naming::edge_names(b);
        let all = b.body.edge_faces_and_points();
        for r in &form.geometry {
            let name = r.rsplit("::").next().unwrap();
            let i = names.iter().position(|n| n == name).unwrap();
            assert!(all[i].1.iter().all(|q| (q.z - 18.0).abs() < 1e-6), "{r}");
        }
    }

    // A click on one of those edges again takes the chain out; on it once more, back in, and an
    // end mill (no tip angle) says nothing of angles.
    let wall_edge = |q: &Vec3| q.y.abs() < 1e-9 && (q.z - 18.0).abs() < 1e-9;
    click_edge(&mut app, wall_edge);
    live_pick(&mut app, &mut form, false);
    assert!(form.geometry.is_empty());
    form.chamfer_width = String::new();
    form.tool = "em10".into();
    click_edge(&mut app, wall_edge);
    live_pick(&mut app, &mut form, false);
    assert_eq!((form.geometry.len(), form.chamfer_width.as_str()), (4, "0 mm"));

    // A 60° spot drill's side is 30° from the axis: not this 45° chamfer.
    let mut spot = end_mill();
    spot["id"] = json!("sp60");
    spot["number"] = json!(19);
    spot["kind"] = json!("spot_drill");
    spot["tip_angle"] = json!(60f64.to_radians());
    run(&mut app, "cam.tools.add", json!({"tools": [spot]}));
    form.geometry.clear();
    form.tool = "sp60".into();
    app.session.selection = vec![sloped[1].clone()];
    live_pick(&mut app, &mut form, false);
    // The width note stays; the angle warning shows apart from it, and goes with a 90° mill.
    assert_eq!(form.note.as_deref(), Some(tr!("ui.cam_op_chamfer_past_model", width = "2 mm").as_ref()));
    let off = crate::manufacture_operation_form::chamfer_angle_off(&app.session.doc, &form);
    assert_eq!(off.as_deref(), Some(tr!("ui.cam_op_chamfer_angle_off", angle = "45°", tool = "30°").as_ref()));
    form.tool = "cm90".into();
    assert_eq!(crate::manufacture_operation_form::chamfer_angle_off(&app.session.doc, &form), None);
}

/// A block 60 x 40 x 20 with its right half stepped down to z 10. An open chain on its front goes
/// down the step and on, is one row, and its Bottom is the low edge's height.
#[test]
fn an_open_chain_goes_down_over_a_step_as_one_pick() {
    let mut app = SolveApp::new(Session::default(), Services::default());
    run(&mut app, "solid.box", json!({"length": 60, "width": 40, "height": 20, "corner": [0, 0, 0], "operation": "new", "body_name": "Part"}));
    run(&mut app, "solid.box", json!({"length": 30, "width": 40, "height": 10, "corner": [30, 0, 10], "operation": "cut", "targets": ["Part"]}));
    let setup = run(&mut app, "cam.setup.create", json!({"part_bodies": ["Part"]}))["setup"].as_str().unwrap().to_string();
    let p = program(&mut app);
    let mut form = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Contour);
    (form.contour_open_chain, form.open_chain_set) = (true, true);
    let at = |x: Option<f64>, z: Option<f64>| {
        move |q: &Vec3| q.y.abs() < 1e-9 && x.is_none_or(|x| (q.x - x).abs() < 1e-9) && z.is_none_or(|z| (q.z - z).abs() < 1e-9)
    };
    click_edge(&mut app, at(None, Some(20.0)));
    live_pick(&mut app, &mut form, false);
    assert_eq!((form.geometry.len(), form.note.as_deref()), (3, None), "{:?}", form.geometry);
    refresh_shown(&app, &mut form);
    assert_eq!((form.shown.rows.len(), form.shown.rows[0].kind), (1, RowKind::Chain));
    let (st, low) = (app.session.world_state().unwrap(), at(None, Some(10.0)));
    let i = st.body("Part").unwrap().body.edge_faces_and_points().iter().position(|(_, pts)| pts.len() >= 2 && pts.iter().all(&low)).unwrap();
    let [low, _] = solidcraft_engine::cmd::manufacture_plane::edge_height(&st, &app.session, &setup, None, "Part", i).unwrap();
    assert_eq!(form.bottom, crate::length_input::shown(&app.session.doc, low));
    assert_eq!(form.cuts_into_floor(&app.session.doc), None, "round the outside there is no floor");
    // The low edge is in it already: a click there takes the whole chain out.
    click_edge(&mut app, at(None, Some(10.0)));
    live_pick(&mut app, &mut form, false);
    assert!(form.geometry.is_empty(), "{:?}", form.geometry);
    // Clicked on the step's own upright edge, it is the same chain.
    click_edge(&mut app, at(Some(30.0), None));
    live_pick(&mut app, &mut form, false);
    assert_eq!((form.geometry.len(), form.note.as_deref()), (3, None), "{:?}", form.geometry);
    // One edge at a time, the upright one first: it waits for the level ones, then all are one chain.
    form.geometry.clear();
    for (i, edge) in [(Some(30.0), None), (None, Some(20.0)), (None, Some(10.0))].into_iter().enumerate() {
        click_edge(&mut app, at(edge.0, edge.1));
        live_pick(&mut app, &mut form, true);
        assert_eq!(form.geometry.len(), i + 1, "{:?} {:?}", form.geometry, form.note);
        let waits = tr!("ui.cam_op_upright_needs_level");
        assert_eq!(form.note.as_deref(), (i == 0).then_some(waits.as_ref()));
    }
    refresh_shown(&app, &mut form);
    assert_eq!((form.shown.rows.len(), form.shown.rows[0].kind), (1, RowKind::Chain));
}

/// A wall whose floor steps up from z 10 to 15 at x 30, chained along its foot: Bottom is the lowest
/// point, and the form says that it cuts into the higher floor until that is typed.
#[test]
fn a_chain_along_a_walls_foot_says_that_its_bottom_cuts_the_higher_floor() {
    let mut app = SolveApp::new(Session::default(), Services::default());
    run(&mut app, "solid.box", json!({"length": 60, "width": 60, "height": 30, "corner": [0, 0, 0], "operation": "new", "body_name": "Part"}));
    run(&mut app, "solid.box", json!({"length": 30, "width": 40, "height": 20, "corner": [0, 0, 10], "operation": "cut", "targets": ["Part"]}));
    run(&mut app, "solid.box", json!({"length": 30, "width": 40, "height": 15, "corner": [30, 0, 15], "operation": "cut", "targets": ["Part"]}));
    let setup = run(&mut app, "cam.setup.create", json!({"part_bodies": ["Part"]}))["setup"].as_str().unwrap().to_string();
    let p = program(&mut app);
    let mut form = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Contour);
    (form.contour_open_chain, form.open_chain_set) = (true, true);
    let foot = |q: &Vec3| (q.y - 40.0).abs() < 1e-9;
    let edges: [&dyn Fn(&Vec3) -> bool; 3] =
        [&|q| foot(q) && (q.z - 10.0).abs() < 1e-9, &|q| foot(q) && (q.x - 30.0).abs() < 1e-9 && q.z < 15.1, &|q| {
            foot(q) && (q.z - 15.0).abs() < 1e-9
        }];
    for on in edges {
        click_edge(&mut app, on);
        live_pick(&mut app, &mut form, true);
    }
    assert_eq!(form.geometry.len(), 3, "{:?} {:?}", form.geometry, form.note);
    let doc = &app.session.doc;
    assert_eq!(form.bottom, crate::length_input::shown(doc, 10.0));
    let said = |mm: f64| Some(tr!("ui.cam_op_cuts_higher_floor", depth = &crate::length_input::shown(doc, mm)).to_string());
    assert_eq!(form.cuts_into_floor(doc), said(5.0));
    form.axial_stock = "2 mm".into();
    assert_eq!(form.cuts_into_floor(doc), said(3.0));
    form.axial_stock = "0 mm".into();
    form.bottom = "15 mm".into();
    assert_eq!(form.cuts_into_floor(doc), None);
}

#[test]
fn a_click_in_the_view_picks_straight_into_the_form() {
    let (mut app, setup) = job();
    let p = program(&mut app);
    let mut form = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Contour);
    let front_top = |q: &Vec3| q.y.abs() < 1e-9 && (q.z - 20.0).abs() < 1e-9;
    // An edge click brings the whole loop round the top, and clears the selection.
    click_edge(&mut app, front_top);
    live_pick(&mut app, &mut form, false);
    assert_eq!(form.geometry.len(), 4, "{:?}", form.geometry);
    assert!(app.session.selection.is_empty());
    // The same click again takes the loop out.
    click_edge(&mut app, front_top);
    live_pick(&mut app, &mut form, false);
    assert!(form.geometry.is_empty());
    // Alt: the edge alone.
    click_edge(&mut app, front_top);
    live_pick(&mut app, &mut form, true);
    assert_eq!(form.geometry.len(), 1);
    // The Single edges switch does what Alt does, for PCs whose window manager keeps Alt.
    form.geometry.clear();
    form.single_edges = true;
    click_edge(&mut app, front_top);
    live_pick(&mut app, &mut form, false);
    assert_eq!(form.geometry.len(), 1);
    form.single_edges = false;
    // An upright edge is not level: nothing is taken, and the form says what it wants.
    click_edge(&mut app, |q: &Vec3| q.x.abs() < 1e-9 && q.y.abs() < 1e-9);
    live_pick(&mut app, &mut form, false);
    assert_eq!(form.geometry.len(), 1);
    assert_eq!(form.note.as_deref(), Some(tr!("ui.cam_op_why_edge_not_level").as_ref()));

    // After Pick face, the next click makes the tool orientation, then picks go to the geometry.
    let right =
        faces(&app).into_iter().find(|(_, s)| matches!(s, Some(FaceSurface::Plane { normal, .. }) if normal.x > 0.99)).map(|(p, _)| p).unwrap();
    form.orientation = 1;
    form.pick_into = PickInto::PlaneFace;
    let Sel::Face { index, .. } = right else { panic!("a face") };
    run(&mut app, "select.set", json!({"items": [{"type": "face", "body": "Part", "index": index, "point": [40.0, 15.0, 10.0]}]}));
    live_pick(&mut app, &mut form, false);
    assert!(form.work_plane.is_some(), "{:?}", form.plane_note);
    assert_eq!(form.pick_into, PickInto::Geometry);
    assert!(app.session.selection.is_empty());
    // The edge picked before is no edge to cut from this side, and the form says it is gone.
    assert_eq!(form.note.as_deref(), Some(tr!("ui.cam_op_plane_picks_cleared").as_ref()));
    // With nothing to lose, it says the next click goes to what to cut (George, 2026-12-10).
    assert!(form.geometry.is_empty());
    (form.work_plane, form.note, form.pick_into) = (None, None, PickInto::PlaneFace);
    run(&mut app, "select.set", json!({"items": [{"type": "face", "body": "Part", "index": index, "point": [40.0, 15.0, 10.0]}]}));
    live_pick(&mut app, &mut form, false);
    assert!(form.work_plane.is_some(), "{:?}", form.plane_note);
    assert_eq!(form.note.as_deref(), Some(tr!("ui.cam_op_plane_now_geometry").as_ref()));
}

#[test]
fn a_floor_click_not_square_to_the_tool_says_how_far_it_is_turned() {
    let (app, setup) = job();
    let st = app.session.world_state().unwrap();
    let side =
        faces(&app).into_iter().find(|(_, s)| matches!(s, Some(FaceSurface::Plane { normal, .. }) if normal.x > 0.99)).map(|(p, _)| p).unwrap();
    let picked = refs_from_selection(&wcs(&app, &st, &setup), &[side], Geometry::Floors);
    assert!(picked.refs.is_empty());
    assert_eq!(picked.why.as_deref(), Some(tr!("ui.cam_op_why_tilted", angle = "90").as_ref()));
    let picked = refs_from_selection(&wcs(&app, &st, &setup), &[top(&app)], Geometry::Floors);
    assert_eq!((picked.refs.len(), picked.why), (1, None));
}

/// A bore on a tilted face, walked by hand 2026-12-25: a click on its wall answered "click the
/// holes' round walls", the very thing just done.
#[test]
fn a_hole_click_not_along_the_tool_says_how_far_it_is_tilted() {
    let (app, setup) = job();
    let st = app.session.world_state().unwrap();
    let hole = faces(&app).into_iter().find(|(_, s)| matches!(s, Some(FaceSurface::Cylinder { .. }))).unwrap().0;
    let (sin, cos) = 30f64.to_radians().det_sin_cos();
    let plane = ([0.0, 0.0, 0.0], [cos, 0.0, -sin], [sin, 0.0, cos]);
    let at = Level { session: &app.session, state: &st, setup: &setup, plane: Some(&plane), walls: true, climbs: false, uprights: false };
    let picked = refs_from_selection(&at, std::slice::from_ref(&hole), Geometry::Holes);
    assert!(picked.refs.is_empty());
    assert_eq!(picked.why.as_deref(), Some(tr!("ui.cam_op_why_wall_tilted", angle = "30").as_ref()));
    // A flat face is no hole, tilted or not.
    let picked = refs_from_selection(&at, &[top(&app)], Geometry::Holes);
    assert_eq!((picked.refs.len(), picked.why), (0, None));
}

/// A new Drill on a part whose only hole of its size is tilted says so, where it said there was no
/// hole of that size (walked by hand, 2026-12-25).
#[test]
fn a_new_drilling_says_when_the_hole_of_its_size_is_tilted() {
    let (mut app, setup) = job();
    let mut t = end_mill();
    (t["id"], t["number"], t["kind"], t["diameter"]) = (json!("dr8"), json!(8), json!("drill"), json!(8.0));
    t["tip_angle"] = json!(118f64.to_radians());
    run(&mut app, "cam.tools.add", json!({"tools": [t]}));
    let p = program(&mut app);
    let (sin, cos) = 30f64.to_radians().det_sin_cos();
    let mut form = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Drill);
    let st = app.session.world_state().unwrap();
    let tilted = |app: &SolveApp, plane: Option<&_>, d: f64| {
        solidcraft_engine::cmd::manufacture_plane::tilted_hole(&st, &app.session, &setup, plane, d, DRILL_FITS)
    };
    assert_eq!(tilted(&app, None, 8.0), None, "the hole is along the tool");
    let plane = ([0.0, 0.0, 0.0], [cos, 0.0, -sin], [sin, 0.0, cos]);
    assert!((tilted(&app, Some(&plane), 8.0).unwrap().to_degrees() - 30.0).abs() < 1e-6);
    assert_eq!(tilted(&app, Some(&plane), 5.0), None, "none of that size");
    form.take_plane(&app.session.doc, 1, Some(plane));
    form.tool = "dr8".into();
    holes_for_tool(&mut app, &mut form);
    assert!(form.geometry.is_empty());
    assert_eq!(form.note.as_deref(), Some(tr!("ui.cam_op_hole_for_tool_tilted", size = "8 mm", angle = "30").as_ref()));
}

#[test]
fn an_adaptive_clear_takes_a_tenth_of_the_tool_and_keeps_its_heavy_cut_choice() {
    let (mut app, setup) = job();
    let p = program(&mut app);
    let mut form = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Adaptive);
    assert_eq!(form.optimal_load, "1 mm", "10% of the 10 mm tool, its preset giving no stepover");
    assert_eq!(form.heavy_bite, 0, "slow the feed unless asked");
    let st = app.session.world_state().unwrap();
    form.geometry = refs_from_selection(&wcs(&app, &st, &setup), &[top(&app)], Geometry::Floors).refs;
    form.bottom = "12 mm".into();
    form.optimal_load = "1.5 mm".into();
    form.heavy_bite = 1;
    let (id, params) = form.command(&app.session.doc).unwrap();
    let op = run(&mut app, id, params)["operation"].as_str().unwrap().to_string();
    let p = program(&mut app);
    let saved = &p["setups"][0]["operations"][0]["kind"];
    assert_eq!(saved["strategy"], "adaptive2d");
    assert_eq!(saved["optimal_load"], 1.5);
    assert_eq!(saved["heavy_bite"], "even_bite");
    assert_eq!(saved["from_outside"], false);
    let back = OperationForm::edit(&app.session.doc, &p, &op).unwrap();
    assert_eq!(back.strategy, StrategyChoice::Adaptive);
    assert_eq!((back.optimal_load.as_str(), back.heavy_bite), ("1.5 mm", 1));
}

/// The light cuts line is long: a narrow panel wraps it, and a wide one keeps it on one line.
#[test]
fn the_light_cuts_line_wraps_in_a_narrow_panel() {
    let ctx = crate::fonts::test_context();
    let row = |width: f32| {
        let mut size = egui::Vec2::ZERO;
        let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 200.0))), ..Default::default() };
        let mut output =
            ctx.run_ui(input, |ui| size = light_cuts_row(ui, "Leichte Schnitte schneller, bis 1.5 x: 120 in/min", &mut true).rect.size());
        output.textures_delta.clear();
        size
    };
    let (wide, narrow) = (row(600.0), row(180.0));
    assert!(narrow.x <= 180.0 && narrow.y > wide.y, "{wide:?} {narrow:?}");
}

/// An Adaptive's feed when not cutting follows the cutting feed until a number is typed; emptied and
/// left, it is worked out again. A typed one is saved, and stays when the cutting feed changes.
#[test]
fn the_feed_when_not_cutting_can_be_typed() {
    let (mut app, setup) = job();
    run(&mut app, "document.units", json!({"units": "in"}));
    let p = program(&mut app);
    let st = app.session.world_state().unwrap();
    let floor = refs_from_selection(&wcs(&app, &st, &setup), &[top(&app)], Geometry::Floors).refs;
    for choice in [StrategyChoice::Adaptive, StrategyChoice::Adaptive3d] {
        let mut form = OperationForm::new(&app.session.doc, &p, &setup, choice);
        (form.geometry, form.bottom, form.cutting_feed) = (floor.clone(), ".5".into(), "40".into());
        let ctx = egui::Context::default();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(420.0, 3000.0));
        let mut frame = |form: &mut OperationForm, events: Vec<egui::Event>| {
            let (mut run, mut error) = (None, None);
            let mut out = ctx.run_ui(egui::RawInput { screen_rect: Some(screen), events, ..Default::default() }, |ui| {
                show(&mut app, ui, &p, form, &mut run, &mut error);
            });
            out.textures_delta.clear();
        };
        let feed: StepAndCusp = |f| (&mut f.free_feed, &mut f.cutting_feed);
        frame(&mut form, vec![]);
        frame(&mut form, vec![]);
        assert_eq!((form.free_feed.as_str(), form.free_feed_typed), ("120", false), "three times the cut");
        type_over(&mut frame, &mut form, feed, false, "77");
        assert_eq!((form.free_feed.as_str(), form.free_feed_typed), ("77", true));
        form.cutting_feed = "30".into();
        frame(&mut form, vec![]);
        assert_eq!(form.free_feed, "77", "a typed one stays");
        let mut saved = form.clone();
        type_over(&mut frame, &mut form, feed, false, "");
        assert_eq!(form.free_feed, "", "empty while the cursor is in it");
        // On to the next box, which then has the cursor.
        let tab = |pressed| egui::Event::Key { key: egui::Key::Tab, physical_key: None, pressed, repeat: false, modifiers: egui::Modifiers::NONE };
        frame(&mut form, vec![tab(true), tab(false)]);
        frame(&mut form, vec![]);
        frame(&mut form, vec![]);
        // Going from box to box may round the feed it follows.
        let three = 3.0 * form.cutting_feed.parse::<f64>().unwrap();
        assert!(!form.free_feed_typed && (form.free_feed.parse::<f64>().unwrap() - three).abs() < 0.2, "worked out again: {}", form.free_feed);
        assert_eq!(form.draft(&app.session.doc, &p).unwrap().1.free_feed, None);

        assert_eq!(saved.draft(&app.session.doc, &p).unwrap().1.free_feed.map(f64::round), Some(1956.0));
        let (id, params) = saved.command(&app.session.doc).unwrap();
        let op = run(&mut app, id, params)["operation"].as_str().unwrap().to_string();
        let now = program(&mut app);
        saved = OperationForm::edit(&app.session.doc, &now, &op).unwrap();
        assert_eq!((saved.free_feed.as_str(), saved.free_feed_typed), ("77", true), "kept when it is opened again");
        saved.free_feed_typed = false;
        let (id, params) = saved.command(&app.session.doc).unwrap();
        run(&mut app, id, params);
        let now = program(&mut app);
        assert!(!OperationForm::edit(&app.session.doc, &now, &op).unwrap().free_feed_typed);
    }
}

#[test]
fn an_adaptives_light_cuts_speed_up_until_unticked_and_both_ways_is_kept() {
    let (mut app, setup) = job();
    run(&mut app, "document.units", json!({"units": "in"}));
    let p = program(&mut app);
    let st = app.session.world_state().unwrap();
    let floor = refs_from_selection(&wcs(&app, &st, &setup), &[top(&app)], Geometry::Floors).refs;
    for choice in [StrategyChoice::Adaptive, StrategyChoice::Adaptive3d] {
        let mut form = OperationForm::new(&app.session.doc, &p, &setup, choice);
        assert!(form.speed_up_light_cuts && !form.both_ways, "on, and off, for a new operation");
        form.geometry = floor.clone();
        form.bottom = ".5".into();
        form.cutting_feed = "80".into();
        assert_eq!(form.light_cuts_text(&app.session.doc), "Light cuts speed up, up to 1.5 x: 120 in/min");
        form.cutting_feed = "?".into();
        assert_eq!(form.light_cuts_text(&app.session.doc), "Light cuts speed up");
        form.cutting_feed = "80".into();
        form.speed_up_light_cuts = false;
        form.both_ways = true;
        assert_eq!(form.light_cuts_text(&app.session.doc), "Light cuts speed up");
        let live = form.draft(&app.session.doc, &p).unwrap().1;
        assert!(!live.speed_up_light_cuts && live.both_ways, "the live toolpath follows the boxes");
        let (id, params) = form.command(&app.session.doc).unwrap();
        let op = run(&mut app, id, params)["operation"].as_str().unwrap().to_string();
        let now = program(&mut app);
        let mut back = OperationForm::edit(&app.session.doc, &now, &op).unwrap();
        assert!(!back.speed_up_light_cuts && back.both_ways, "kept when the operation is opened again");
        back.speed_up_light_cuts = true;
        back.both_ways = false;
        let (id, params) = back.command(&app.session.doc).unwrap();
        run(&mut app, id, params);
        let now = program(&mut app);
        let back = OperationForm::edit(&app.session.doc, &now, &op).unwrap();
        assert!(back.speed_up_light_cuts && !back.both_ways);
    }
    let pocket = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Pocket);
    assert!(!pocket.strategy.speeds_up_light_cuts(), "no such row on a pocket");
}

#[test]
fn a_thread_mill_takes_the_thread_named_on_the_print_or_a_typed_pitch() {
    let (mut app, setup) = job();
    run(&mut app, "document.units", json!({"units": "in"}));
    let p = program(&mut app);
    let st = app.session.world_state().unwrap();
    let all: Vec<Sel> = faces(&app).into_iter().map(|(p, _)| p).collect();
    let holes = refs_from_selection(&wcs(&app, &st, &setup), &all, Geometry::Holes).refs;
    let mut form = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::ThreadMill);
    end_mill_picked(&app, &mut form);
    form.geometry = holes.clone();

    // The catalogue lists hole sizes by series; a size fills the thread.
    let series = thread_series(true);
    let unc = series.iter().position(|(_, name)| name == "UNC").expect("UNC is a hole series");
    let sizes = thread_sizes(series[unc].0, true);
    assert!(sizes.iter().any(|s| s == "1/2-13 UNC"), "{sizes:?}");

    // Named: the pitch, starts, hand and major diameter are the thread's.
    form.thread = "1/2-13 UNC-2B".into();
    let (id, params) = form.command(&app.session.doc).unwrap();
    let kind = &params["kind"];
    assert_eq!(kind["strategy"], "thread_mill");
    assert_eq!(kind["thread"], "1/2-13 UNC-2B");
    assert!((kind["pitch"].as_f64().unwrap() - 25.4 / 13.0).abs() < 1e-9);
    assert!((kind["major_diameter"].as_f64().unwrap() - 12.7).abs() < 1e-9);
    assert_eq!((kind["starts"].as_u64(), kind["hand"].as_str(), kind["internal"].as_bool()), (Some(1), Some("right"), Some(true)));
    assert_eq!(
        (kind["top"].clone(), kind["thread_depth"].clone(), kind["teeth_per_step"].clone()),
        (Value::Null, Value::Null, Value::Null),
        "left to the hole"
    );
    let op = run(&mut app, id, params)["operation"].as_str().unwrap().to_string();
    let p = program(&mut app);
    let back = OperationForm::edit(&app.session.doc, &p, &op).unwrap();
    assert_eq!((back.strategy, back.thread.as_str(), back.thread_series), (StrategyChoice::ThreadMill, "1/2-13 UNC-2B", unc));
    assert_eq!(back.thread_top, "", "an empty box stays empty");

    // A shaft thread on a hole, and a name it can't read, are refused by name.
    form.thread = "1/2-13 UNC-2A".into();
    assert!(form.command(&app.session.doc).unwrap_err().contains("1/2-13 UNC-2A"));
    form.thread = "1/2-13 UNQ".into();
    assert!(form.command(&app.session.doc).unwrap_err().contains("1/2-13 UNQ"));

    // Typed: the pitch in the design's unit, a left hand, two radial passes and a spring pass.
    form.thread.clear();
    form.pitch = "0.05".into();
    form.hand = 1;
    form.radial_passes = "2".into();
    form.spring_pass = true;
    form.thread_bottom = "0.25".into();
    let (_, params) = form.command(&app.session.doc).unwrap();
    let kind = &params["kind"];
    assert_eq!(kind["thread"], Value::Null);
    assert!((kind["pitch"].as_f64().unwrap() - 1.27).abs() < 1e-9);
    assert!((kind["bottom"].as_f64().unwrap() - 6.35).abs() < 1e-9);
    assert_eq!((kind["hand"].as_str(), kind["radial_passes"].as_u64(), kind["spring_pass"].as_bool()), (Some("left"), Some(2), Some(true)));
    form.radial_passes = "two".into();
    assert!(form.command(&app.session.doc).is_err());
}

/// The job's first tool, made another one.
fn set_tool(app: &mut SolveApp, tool: Tool) {
    let doc = std::sync::Arc::make_mut(&mut app.session.doc);
    std::sync::Arc::make_mut(&mut doc.manufacture).tools[0] = tool;
}

/// George, 2026-12-23: nothing blank. A thread mill's boxes show what will be cut, and are still
/// saved as automatic, so another hole, thread or tool brings its own.
#[test]
fn a_thread_mills_boxes_show_what_it_will_cut() {
    let (mut app, setup) = job();
    run(&mut app, "document.units", json!({"units": "in"}));
    let mut mill = app.session.doc.manufacture.tools[0].clone();
    (mill.kind, mill.thread_pitch, mill.thread_teeth, mill.profile_angle) = (ToolKind::ThreadMill, Some(1.27), Some(4), None);
    set_tool(&mut app, mill.clone());
    let p = program(&mut app);
    let st = app.session.world_state().unwrap();
    let all: Vec<Sel> = faces(&app).into_iter().map(|(p, _)| p).collect();
    let holes = refs_from_selection(&wcs(&app, &st, &setup), &all, Geometry::Holes).refs;
    let shown = |app: &SolveApp, mm: f64| crate::length_input::shown(&app.session.doc, mm);
    let inch = |app: &SolveApp, text: &str| crate::length_input::eval(&app.session.doc, text, ValueKind::Length).unwrap() / 25.4;

    let mut form = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::ThreadMill);
    form.drive_defaults(&app.session.doc);
    assert_eq!((form.pitch.clone(), form.teeth_per_step.as_str()), (shown(&app, 1.27), "4"), "the tool's own");
    assert_eq!((form.major.as_str(), form.thread_top.as_str(), form.thread_bottom.as_str()), ("", "", ""), "no hole picked yet");

    form.geometry = holes.clone();
    measure(&mut app, &mut form);
    form.drive_defaults(&app.session.doc);
    // A .3150 hole and a .0500 pitch: .0271 deep a side, so .3691 major; the hole is .7874 deep.
    assert!((inch(&app, &form.thread_depth) - 0.027065).abs() < 1e-4, "{}", form.thread_depth);
    assert!((inch(&app, &form.major) - 0.36909).abs() < 2e-4, "{}", form.major);
    assert!((inch(&app, &form.thread_top) - inch(&app, &form.thread_bottom) - 0.7874).abs() < 2e-4);
    let (_, params) = form.command(&app.session.doc).unwrap();
    for key in ["major_diameter", "thread_depth", "top", "bottom", "teeth_per_step"] {
        assert_eq!(params["kind"][key], Value::Null, "{key} stays automatic");
    }
    // Clear takes the hole's numbers with the hole.
    form.clear_picks();
    form.drive_defaults(&app.session.doc);
    assert_eq!((form.major.as_str(), form.thread_top.as_str(), form.thread_bottom.as_str()), ("", "", ""));
    form.geometry = holes.clone();
    measure(&mut app, &mut form);

    // A named thread brings its own, and a second one after it; both are saved with the thread.
    for (name, major, depth) in [("1/2-13 UNC-2B", 0.5, 0.5413 / 13.0), ("3/8-16 UNC-2B", 0.375, 0.5413 / 16.0)] {
        form.thread = name.into();
        form.drive_defaults(&app.session.doc);
        assert!((inch(&app, &form.major) - major).abs() < 1e-4, "{name}: {}", form.major);
        assert!((inch(&app, &form.thread_depth) - depth).abs() < 1e-4, "{name}: {}", form.thread_depth);
        let (_, params) = form.command(&app.session.doc).unwrap();
        assert!((params["kind"]["major_diameter"].as_f64().unwrap() / 25.4 - major).abs() < 1e-9);
    }

    // Holes that differ have no one number; typed amounts stay and are saved.
    form.walls = vec![[0.0, -10.0, 8.0], [0.0, -12.0, 8.0]];
    form.thread_depth = "0.03 in".into();
    form.teeth_per_step = "2".into();
    form.drive_defaults(&app.session.doc);
    assert_eq!((form.thread_top.clone(), form.thread_bottom.as_str()), (shown(&app, 0.0), ""));
    let (_, params) = form.command(&app.session.doc).unwrap();
    let kind = &params["kind"];
    assert!((kind["thread_depth"].as_f64().unwrap() - 0.762).abs() < 1e-9);
    assert_eq!((kind["teeth_per_step"].as_u64(), kind["bottom"].clone()), (Some(2), Value::Null));

    // A mill that isn't 60 degrees has no standard depth: the box waits for one.
    mill.profile_angle = Some(55f64.to_radians());
    set_tool(&mut app, mill);
    let mut other = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::ThreadMill);
    other.drive_defaults(&app.session.doc);
    assert_eq!(other.thread_depth, "");
}

/// The trial box for the new Adaptive passes is off on a new toolpath, an unticked one saves as it did
/// before the box was there, and a ticked one stays ticked through a reopen and another Save.
#[test]
fn the_trial_box_for_the_new_adaptive_passes_stays_as_saved() {
    let (mut app, setup) = job();
    let p = program(&mut app);
    let mut form = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Adaptive3d);
    assert!(!form.new_passes, "a trial: off");
    let (id, params) = form.command(&app.session.doc).unwrap();
    let op = run(&mut app, id, params)["operation"].as_str().unwrap().to_string();
    assert!(program(&mut app)["setups"][0]["operations"][0]["kind"].get("new_passes").is_none(), "older versions read it as before");
    let p = program(&mut app);
    form = OperationForm::edit(&app.session.doc, &p, &op).unwrap();
    assert!(!form.new_passes);
    form.new_passes = true;
    for time in ["ticked", "reopened and saved with another box changed"] {
        form.rough_rest = time == "ticked";
        let (id, params) = form.command(&app.session.doc).unwrap();
        assert_eq!(params["kind"]["new_passes"], true, "{time}");
        run(&mut app, id, params);
        let p = program(&mut app);
        form = OperationForm::edit(&app.session.doc, &p, &op).unwrap();
        assert!(form.new_passes, "{time}");
    }
    form.new_passes = false;
    let (id, params) = form.command(&app.session.doc).unwrap();
    run(&mut app, id, params);
    let p = program(&mut app);
    assert!(!OperationForm::edit(&app.session.doc, &p, &op).unwrap().new_passes, "off again");
}

#[test]
fn a_3d_operation_takes_its_tolerance_boundary_and_face_groups_and_reads_back() {
    let (mut app, setup) = job();
    let p = program(&mut app);
    let st = app.session.world_state().unwrap();
    let all: Vec<Sel> = faces(&app).into_iter().map(|(p, _)| p).collect();
    let at = wcs(&app, &st, &setup);
    // Any face counts, at any slope: the hole's wall too.
    let every = refs_from_selection(&at, &all, Geometry::Surfaces).refs;
    assert_eq!(every.len(), all.len());
    let top_face = refs_from_selection(&at, &[top(&app)], Geometry::Surfaces).refs;
    let wall = refs_from_selection(&at, &all, Geometry::Holes).refs;

    let mut form = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Adaptive3d);
    assert_eq!(form.tolerance, "0.1016 mm", "George's roughing tolerance");
    assert!(form.geometry.is_empty());
    // No faces picked is the whole part.
    let (_, params) = form.command(&app.session.doc).unwrap();
    assert_eq!(params["kind"]["faces"], json!([]));
    assert_eq!(params["kind"]["passes"]["stepover"], params["kind"]["optimal_load"], "each level cleared at the load");
    assert_eq!(params["kind"]["boundary"]["boundary"], "stock", "a new 3D Adaptive starts all the way round the stock");
    for finish in [StrategyChoice::Parallel, StrategyChoice::SteepShallow, StrategyChoice::Contour3d] {
        let mut made = OperationForm::new(&app.session.doc, &p, &setup, finish);
        assert_eq!(made.boundary, 0, "a new finish stays round the part");
        // Changed into the other, a boundary nobody touched is the new type's own; a picked one stays.
        made.switch_strategy(&app.session.doc, None, StrategyChoice::Adaptive3d);
        assert_eq!(made.boundary, 1);
        made.switch_strategy(&app.session.doc, None, finish);
        assert_eq!(made.boundary, 0);
        made.boundary = 3;
        made.switch_strategy(&app.session.doc, None, StrategyChoice::Adaptive3d);
        assert_eq!(made.boundary, 3);
    }

    // Bounded by the top face's outline, the hole wall kept off by 0.5 mm.
    form.boundary = 2;
    assert!(form.command(&app.session.doc).is_err(), "a face boundary needs faces");
    form.boundary_faces = top_face.clone();
    form.groups.push(GroupForm { role: 0, faces: Vec::new(), first: "0.5 mm".into(), second: String::new(), ..Default::default() });
    assert!(form.command(&app.session.doc).unwrap_err().contains('1'), "the empty group is named");
    form.groups[0].faces = wall.clone();
    let (id, params) = form.command(&app.session.doc).unwrap();
    let op = run(&mut app, id, params)["operation"].as_str().unwrap().to_string();
    let p = program(&mut app);
    let kind = &p["setups"][0]["operations"][0]["kind"];
    assert_eq!(kind["strategy"], "adaptive3d");
    assert_eq!(kind["boundary"], json!({"boundary": "faces", "faces": top_face}));
    assert_eq!(kind["surfaces"], json!([{"faces": wall, "role": {"role": "avoid", "clearance": 0.5}}]));
    let back = OperationForm::edit(&app.session.doc, &p, &op).unwrap();
    assert_eq!((back.strategy, back.boundary, back.boundary_faces.clone()), (StrategyChoice::Adaptive3d, 2, top_face.clone()));
    assert_eq!(back.groups, form.groups);

    // Switching to a finishing strategy takes the finishing tolerance; Steep and Shallow starts
    // steep at George's 30 degrees, and a cleared slope is refused.
    let mut form = back;
    form.switch_strategy(&app.session.doc, None, StrategyChoice::SteepShallow);
    assert_eq!((form.tolerance.as_str(), form.slope.as_str()), ("0.01016 mm", "30 deg"));
    form.slope.clear();
    assert!(form.command(&app.session.doc).is_err());
    form.slope = "40 deg".into();
    form.cut_direction = 2;
    form.groups[0] = GroupForm { role: 1, faces: wall.clone(), first: "0.2 mm".into(), second: "0.1 mm".into(), ..Default::default() };
    let (_, params) = form.command(&app.session.doc).unwrap();
    let kind = &params["kind"];
    assert!((kind["slope"].as_f64().unwrap() - 40f64.to_radians()).abs() < 1e-12);
    assert_eq!(kind["direction"], "both");
    assert_eq!(kind["surfaces"][0]["role"], json!({"role": "cut", "radial_stock_to_leave": 0.2, "axial_stock_to_leave": 0.1}));
    // The Blend band starts at George's 15% of the tool and is his to change; blank or 0 is
    // parallel only, past the most it is refused.
    assert_eq!(form.blend_band, "15");
    assert!((kind["edge_band"].as_f64().unwrap() - 0.15).abs() < 1e-12);
    for (typed, share) in [("25 %", Some(0.25)), ("", Some(0.0)), ("0", Some(0.0)), ("250", None), ("-5", None), ("abc", None)] {
        form.blend_band = typed.into();
        match (form.command(&app.session.doc), share) {
            (Ok((_, p)), Some(v)) => assert!((p["kind"]["edge_band"].as_f64().unwrap() - v).abs() < 1e-12, "{typed}"),
            (Err(e), None) => assert!(e.contains("200"), "{typed}: {e}"),
            (r, _) => panic!("{typed}: {r:?}"),
        }
    }
    form.blend_band = "25".into();
    let (_, params) = form.command(&app.session.doc).unwrap();
    let op = run(&mut app, "cam.operation.update", params)["operation"].as_str().map(str::to_string);
    let p = program(&mut app);
    let id = op.unwrap_or_else(|| p["setups"][0]["operations"][0]["id"].as_str().unwrap().to_string());
    let back = OperationForm::edit(&app.session.doc, &p, &id).unwrap();
    assert_eq!(back.blend_band, "25");
}

#[test]
fn a_probe_operation_lists_probes_only_never_spins_and_updates_the_setups_offset() {
    let (mut app, setup) = job();
    run(&mut app, "document.units", json!({"units": "in"}));
    let mut probe = end_mill();
    probe["id"] = json!("probe6");
    probe["number"] = json!(24);
    probe["length_offset"] = json!(24);
    probe["diameter_offset"] = json!(24);
    probe["kind"] = json!("probe");
    probe["description"] = json!("6 mm stylus");
    probe["diameter"] = json!(6.0);
    // No feeds of its own, as in the shop's libraries: Save reads none of the boxes it does not show.
    probe["presets"] = json!([]);
    run(&mut app, "cam.tools.add", json!({"tools": [probe]}));
    let p = program(&mut app);

    // A cutting operation never offers the probe; a probing one offers only it.
    let pocket = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Pocket);
    assert_eq!(pocket.tool, "em10");
    let mut form = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Probe);
    assert_eq!(form.tool, "probe6");
    // The shop's settings: 0.4 in overtravel at 40 in/min.
    assert_eq!((form.overtravel.as_str(), form.probe_feed.as_str()), ("0.4 in", "40"));
    assert_eq!(super::offset_name(solidcraft_engine::doc::manufacture::model::WorkOffset::Extended { p: 3 }), "G154 P3");

    assert!(form.command(&app.session.doc).is_err(), "nothing to touch");
    form.probe_on.choose(1);
    assert!(form.command(&app.session.doc).is_ok(), "the stock box needs no picks");
    assert!(form.stock_alone(), "and the form says so, not that nothing is picked");
    let kind = |k| PROBE_KINDS.iter().position(|p| *p == k).unwrap();
    form.probe_kind = kind(ProbeKind::WebX);
    assert!(form.command(&app.session.doc).is_ok(), "nor does its width");
    form.probe_kind = kind(ProbeKind::SurfaceX);
    assert!(form.command(&app.session.doc).is_err(), "one side of it is a pick");
    assert!(!form.stock_alone());
    form.probe_kind = kind(ProbeKind::SurfaceZ);
    form.probe_on.choose(0);
    let st = app.session.world_state().unwrap();
    form.geometry = refs_from_selection(&wcs(&app, &st, &setup), &[top(&app)], Geometry::Surfaces).refs;
    form.spindle_rpm = "5000".into();
    form.coolant = 1;
    let (id, params) = form.command(&app.session.doc).unwrap();
    let kind = &params["kind"];
    assert_eq!((kind["strategy"].as_str(), kind["probe"].as_str()), (Some("probe"), Some("surface_z")));
    assert!((kind["overtravel"].as_f64().unwrap() - 10.16).abs() < 1e-9);
    assert!((kind["feed"].as_f64().unwrap() - 1016.0).abs() < 1e-9);
    assert_eq!((params["spindle_rpm"].as_f64(), params["coolant"].as_str()), (Some(0.0), Some("off")), "a probe never spins or runs coolant");
    assert!((params["cutting_feed"].as_f64().unwrap() - 1016.0).abs() < 1e-9);
    let op = run(&mut app, id, params)["operation"].as_str().unwrap().to_string();

    let p = program(&mut app);
    let mut back = OperationForm::edit(&app.session.doc, &p, &op).unwrap();
    assert_eq!((back.strategy, back.tool.as_str(), back.geometry.clone()), (StrategyChoice::Probe, "probe6", form.geometry.clone()));
    back.probe_kind = 8; // bore
    back.overtravel = "0.3".into();
    let (_, params) = back.command(&app.session.doc).unwrap();
    assert_eq!(params["kind"]["probe"], "bore");
    assert!((params["kind"]["overtravel"].as_f64().unwrap() - 7.62).abs() < 1e-9);
    assert!(params["kind"].get("update").is_none(), "the work offset is the default and is left out");
    // The depth is worked out until one is typed, and a typed one comes back.
    assert!(params["kind"].get("depth").is_none(), "{params}");
    back.probe_depth_typed = true;
    back.probe_depth = "0.25".into();
    let (id, typed) = back.command(&app.session.doc).unwrap();
    assert!((typed["kind"]["depth"].as_f64().unwrap() - 6.35).abs() < 1e-9);
    run(&mut app, id, typed);
    let p = program(&mut app);
    let mut again = OperationForm::edit(&app.session.doc, &p, &op).unwrap();
    assert!(again.probe_depth_typed && again.probe_depth.starts_with("0.25"), "{}", again.probe_depth);
    // A face is touched from above: it has no depth, whatever was typed before.
    again.probe_kind = 0;
    assert!(again.command(&app.session.doc).unwrap().1["kind"].get("depth").is_none());

    // Probe Geometry on the same bore checks its size (George, 2026-12-22: the plain use), and
    // changes nothing on the control.
    let picked = back.geometry.clone();
    back.switch_strategy(&app.session.doc, None, StrategyChoice::ProbeGeometry);
    assert_eq!((back.probe_kind, back.geometry.len()), (8, 0));
    // A size is one a tool cut: on the part, whatever Probe was measuring on.
    back.probe_on.choose(1);
    back.switch_strategy(&app.session.doc, None, StrategyChoice::Probe);
    back.probe_on.choose(1);
    back.switch_strategy(&app.session.doc, None, StrategyChoice::ProbeGeometry);
    assert!(back.probe_on.on_part());
    back.geometry = picked;
    back.tool = "probe6".into();
    let update = |f: &OperationForm, app: &SolveApp| f.command(&app.session.doc).unwrap().1["kind"]["update"].clone();
    let u = update(&back, &app);
    assert_eq!(u["set"], "check_size");
    assert!((u["tolerance"].as_f64().unwrap() - 0.127).abs() < 1e-9, ".005 in");
    // Or it corrects the tool that cut it: the tool is named, past .010 in the machine stops.
    back.probe_corrects = true;
    assert_eq!(back.command(&app.session.doc).unwrap_err(), tr!("ui.cam_op_probe_update_no_tool"));
    back.probe_update_tool = "em10".into();
    back.probe_null_band = "0.001".into();
    back.probe_stock_left = "0.005".into();
    let (id, params) = back.command(&app.session.doc).unwrap();
    let u = &params["kind"]["update"];
    assert_eq!((u["set"].as_str(), u["tool"].as_str()), (Some("tool_offset"), Some("em10")));
    assert!((u["null_band"].as_f64().unwrap() - 0.0254).abs() < 1e-9);
    assert!((u["limit"].as_f64().unwrap() - 0.254).abs() < 1e-9);
    assert!((params["kind"]["stock_left"].as_f64().unwrap() - 0.127).abs() < 1e-9);
    run(&mut app, id, params);
    let p = program(&mut app);
    let again = OperationForm::edit(&app.session.doc, &p, &op).unwrap();
    assert_eq!((again.strategy, again.probe_corrects), (StrategyChoice::ProbeGeometry, true));
    assert_eq!(
        [&again.probe_update_tool, &again.probe_null_band, &again.probe_limit, &again.probe_stock_left].map(String::as_str),
        ["em10", "0.001 in", "0.01 in", "0.005 in"]
    );
    // A rectangle is two sizes: they are checked, never both corrected.
    back.probe_kind = 2;
    assert_eq!(update(&back, &app)["set"], "check_size");
    back.probe_kind = 8;
    // Print result: off on a new operation and left out of the file; a choice is saved and read back.
    assert_eq!(again.probe_print, solidcraft_engine::doc::manufacture::model::ProbePrint::Off);
    assert!(back.command(&app.session.doc).unwrap().1["kind"].get("print").is_none(), "off is left out");
    back.probe_print = solidcraft_engine::doc::manufacture::model::ProbePrint::NextComponent;
    let (id, params) = back.command(&app.session.doc).unwrap();
    assert_eq!(params["kind"]["print"], "next_component");
    run(&mut app, id, params);
    let p = program(&mut app);
    assert_eq!(
        OperationForm::edit(&app.session.doc, &p, &op).unwrap().probe_print,
        solidcraft_engine::doc::manufacture::model::ProbePrint::NextComponent
    );
    back.probe_print = solidcraft_engine::doc::manufacture::model::ProbePrint::Off;
    // Probe sets the work offset, whatever Probe Geometry was left at; the corners are offered.
    let picked = back.geometry.clone();
    back.switch_strategy(&app.session.doc, None, StrategyChoice::Probe);
    back.geometry = picked;
    back.probe_kind = 1;
    let (_, params) = back.command(&app.session.doc).unwrap();
    assert_eq!(params["kind"]["probe"], "corner_external");
    assert!(params["kind"].get("update").is_none() && params["kind"].get("stock_left").is_none());
    back.probe_kind = 14;
    assert_eq!(back.command(&app.session.doc).unwrap().1["kind"]["probe"], "corner_internal");

    // Leaving probing drops the probe: the tool row then takes the first cutter.
    let probe_tool = p["tools"].as_array().unwrap().iter().find(|t| t["id"] == "probe6").cloned().unwrap();
    let probe_tool: solidcraft_engine::doc::manufacture::model::Tool = serde_json::from_value(probe_tool).unwrap();
    back.switch_strategy(&app.session.doc, Some(&probe_tool), StrategyChoice::Pocket);
    assert_eq!((back.tool.as_str(), back.geometry.len()), ("", 0));
}

/// Correcting the tool starts on the last cut of a wall before the probe, never a drill or a
/// chamfer after it: its tool, and the stock it left (George, 2026-12-22: probe after the
/// semi-finish, then finish with the same end mill). The stock follows the tool, and goes back to
/// 0 for a check, unless it was typed.
#[test]
fn probe_geometry_starts_on_the_last_wall_cut_before_it() {
    let (mut app, setup) = job();
    let mut em12 = end_mill();
    em12["id"] = json!("em12");
    em12["number"] = json!(12);
    run(&mut app, "cam.tools.add", json!({"tools": [em12]}));
    let edge = level_edges(&app, &setup).remove(0);
    let edges = {
        let st = app.session.world_state().unwrap();
        refs_from_selection(&wcs(&app, &st, &setup), &[edge], Geometry::Edges).refs
    };
    let p = program(&mut app);
    let probe = |p: &Value, app: &SolveApp| OperationForm::new(&app.session.doc, p, &setup, StrategyChoice::ProbeGeometry);
    assert_eq!(super::last_cut(&super::program_of(&p), &probe(&p, &app), None), None);
    let cut = |app: &mut SolveApp, tool: &str, left: &str| {
        let p = program(app);
        let mut sfn = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Contour);
        sfn.geometry = edges.clone();
        sfn.tool = tool.into();
        sfn.radial_stock = left.into();
        let (id, params) = sfn.command(&app.session.doc).unwrap();
        run(app, id, params);
    };
    cut(&mut app, "em12", "0.254 mm");
    cut(&mut app, "em10", "0.127 mm");
    // The holes drilled between the semi-finish and the probe: never the tool to correct.
    run(
        &mut app,
        "cam.operation.create",
        json!({"setup": setup, "tool": "em10", "kind": {"kind": "three_axis", "strategy": "drill", "holes": ["part::hole"], "cycle": {"cycle": "drill", "dwell_s": 0.0}}}),
    );
    let p = super::program_of(&program(&mut app));
    let doc = &app.session.doc;
    let mut form = OperationForm::new(doc, &serde_json::to_value(&p).unwrap(), &setup, StrategyChoice::ProbeGeometry);
    super::fill_correction(&p, &mut form, doc, false);
    assert_eq!(form.probe_stock_left, crate::length_input::shown(doc, 0.0));
    super::fill_correction(&p, &mut form, doc, true);
    assert_eq!((form.probe_update_tool.as_str(), form.probe_stock_left.clone()), ("em10", crate::length_input::shown(doc, 0.127)));
    // Another tool chosen: its own cut's stock.
    form.probe_update_tool = "em12".into();
    form.probe_tool_offered = false;
    super::fill_correction(&p, &mut form, doc, true);
    assert_eq!((form.probe_update_tool.as_str(), form.probe_stock_left.clone()), ("em12", crate::length_input::shown(doc, 0.254)));
    // Back to checking a size: a finished one.
    super::fill_correction(&p, &mut form, doc, false);
    assert_eq!(form.probe_stock_left, crate::length_input::shown(doc, 0.0));
    // Typed: kept through both.
    form.probe_stock_left = "0.05 mm".into();
    super::fill_correction(&p, &mut form, doc, true);
    form.probe_update_tool = "em10".into();
    super::fill_correction(&p, &mut form, doc, true);
    super::fill_correction(&p, &mut form, doc, false);
    assert_eq!(form.probe_stock_left, "0.05 mm");
}

#[test]
fn a_new_operation_is_named_by_its_tools_code_and_what_it_does_and_a_typed_name_stays() {
    let (mut app, setup) = job();
    run(&mut app, "document.units", json!({"units": "in"}));
    let tool = |id: &str, kind: &str, description: &str, diameter: f64, radius: f64| {
        let mut t = end_mill();
        t["id"] = json!(id);
        t["kind"] = json!(kind);
        t["description"] = json!(description);
        t["diameter"] = json!(diameter);
        t["corner_radius"] = json!(radius);
        t
    };
    run(
        &mut app,
        "cam.tools.add",
        json!({"tools": [
            tool("bull", "bull_nose_end_mill", "1/2 bull nose", 12.7, 0.762),
            tool("ball", "ball_end_mill", "", 6.35, 3.175),
            tool("spot", "spot_drill", "SP .5 (90 deg carbide)", 12.7, 0.0),
            tool("m16", "bull_nose_end_mill", "", 16.0, 1.5),
            tool("odd", "flat_end_mill", "", 16.0001, 0.0),
        ]}),
    );
    let mut p = program(&mut app);
    let mut form = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Face);
    form.tool = "bull".into();
    form.name_by_default(&app.session.doc, &p);
    assert_eq!(form.name, "EM .5 R.03 Face", "built from the kind, size and corner radius");
    let (_, params) = form.command(&app.session.doc).unwrap();
    run(&mut app, "cam.operation.create", params);
    p = program(&mut app);

    // The same tool and type again: numbered.
    let mut form = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Face);
    form.tool = "bull".into();
    form.name_by_default(&app.session.doc, &p);
    assert_eq!(form.name, "EM .5 R.03 Face 1");

    // A new tool or type names it again while the name is the form's own.
    form.tool = "ball".into();
    form.switch_strategy(&app.session.doc, None, StrategyChoice::Parallel);
    form.name_by_default(&app.session.doc, &p);
    assert_eq!(form.name, "BM .25 Parallel FN", "a finishing type that leaves nothing is a finish");
    form.tool = "spot".into();
    form.switch_strategy(&app.session.doc, None, StrategyChoice::Drill);
    form.name_by_default(&app.session.doc, &p);
    assert_eq!(form.name, "SP .5 Drill", "from the tool itself, never its description");
    form.tool = "m16".into();
    form.switch_strategy(&app.session.doc, None, StrategyChoice::Pocket);
    form.name_by_default(&app.session.doc, &p);
    assert_eq!(form.name, "EM 16mm R1.5 Pocket FN", "a metric tool in its own wording");
    form.tool = "odd".into();
    form.name_by_default(&app.session.doc, &p);
    assert_eq!(form.name, "EM .6299 Pocket FN", "an odd size to four places in inches");

    // The stage follows the stock to leave (George, 2026-12-06): leaving stock is a semi-finish,
    // adaptive clearing is a rough, and the hole types take no stage.
    form.radial_stock = "0.01".into();
    form.name_by_default(&app.session.doc, &p);
    assert_eq!(form.name, "EM .6299 Pocket SF");
    form.radial_stock = "0".into();
    form.axial_stock = "0.005".into();
    form.name_by_default(&app.session.doc, &p);
    assert_eq!(form.name, "EM .6299 Pocket SF", "axial stock counts too");
    form.switch_strategy(&app.session.doc, None, StrategyChoice::Adaptive);
    form.name_by_default(&app.session.doc, &p);
    assert_eq!(form.name, "EM .6299 Adaptive RGH");
    form.axial_stock = "0".into();
    form.switch_strategy(&app.session.doc, None, StrategyChoice::Contour);
    form.name_by_default(&app.session.doc, &p);
    assert_eq!(form.name, "EM .6299 Contour FN");
    assert!(super::made_name(&app.session.doc, None, StrategyChoice::Contour, "Contour SF 2"), "a numbered staged name is the form's");

    // A typed name is the person's: a new tool leaves it.
    form.name = "SPOT ALL HOLES".into();
    form.tool = "em10".into();
    form.name_by_default(&app.session.doc, &p);
    assert_eq!(form.name, "SPOT ALL HOLES");

    // An operation being edited follows its tool and type too while its name is the form's
    // (George, 2026-12-08), without counting itself as taken.
    let op = p["setups"][0]["operations"][0]["id"].as_str().unwrap().to_string();
    let mut edit = OperationForm::edit(&app.session.doc, &p, &op).unwrap();
    edit.name_by_default(&app.session.doc, &p);
    assert_eq!(edit.name, "EM .5 R.03 Face", "opened as saved");
    edit.tool = "ball".into();
    edit.name_by_default(&app.session.doc, &p);
    assert_eq!(edit.name, "BM .25 Face");
    let (_, params) = edit.command(&app.session.doc).unwrap();
    run(&mut app, "cam.operation.update", params);
    p = program(&mut app);

    // A name typed over is kept through an edit.
    let mut edit = OperationForm::edit(&app.session.doc, &p, &op).unwrap();
    edit.name = "TOP FACE".into();
    let (_, params) = edit.command(&app.session.doc).unwrap();
    run(&mut app, "cam.operation.update", params);
    p = program(&mut app);
    let mut edit = OperationForm::edit(&app.session.doc, &p, &op).unwrap();
    edit.tool = "bull".into();
    edit.name_by_default(&app.session.doc, &p);
    assert_eq!(edit.name, "TOP FACE");

    // The tool list names the tool once, from the tool: number, kind and size.
    let ball: solidcraft_engine::doc::manufacture::model::Tool =
        serde_json::from_value(p["tools"].as_array().unwrap().iter().find(|t| t["id"] == "ball").cloned().unwrap()).unwrap();
    assert_eq!(super::tool_label(&app.session.doc, &ball), format!("T{} BM .25 [6.35]", ball.number));

    // In a millimetre design an inch tool keeps its inch size, and a name an older form made
    // with the size in mm is the form's and is made again.
    run(&mut app, "document.units", json!({"units": "mm"}));
    run(&mut app, "cam.tools.add", json!({"tools": [tool("b16th", "ball_end_mill", "BM.0625 (2FL)", 1.5875, 0.79375)]}));
    p = program(&mut app);
    let mut form = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Adaptive3d);
    form.tool = "b16th".into();
    form.name = "BM 1.5875 3D Adaptive".into();
    let (_, params) = form.command(&app.session.doc).unwrap();
    let made = run(&mut app, "cam.operation.create", params);
    p = program(&mut app);
    let old = made["operation"].as_str().unwrap().to_string();
    let mut edit = OperationForm::edit(&app.session.doc, &p, &old).unwrap();
    edit.name_by_default(&app.session.doc, &p);
    assert_eq!(edit.name, "BM .0625 3D Adaptive RGH");
}

#[test]
fn a_contour_takes_roughing_and_finishing_passes_and_reads_them_back() {
    let (mut app, setup) = job();
    let p = program(&mut app);
    let edge = level_edges(&app, &setup).remove(0);
    let st = app.session.world_state().unwrap();
    let mut form = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Contour);
    form.geometry = refs_from_selection(&wcs(&app, &st, &setup), std::slice::from_ref(&edge), Geometry::Edges).refs;
    let (_, params) = form.command(&app.session.doc).unwrap();
    let kind = &params["kind"];
    assert_eq!(
        (&kind["stepovers"], &kind["finish_passes"], &kind["finish_stepover"]),
        (&json!(1), &json!(0), &json!(0.0)),
        "one pass on the wall, as before"
    );

    form.rough_passes = "3".into();
    form.stepover = "2 mm".into();
    form.finish_passes = "2".into();
    form.finish_stepover = "0.25 mm".into();
    let (id, params) = form.command(&app.session.doc).unwrap();
    let op = run(&mut app, id, params)["operation"].as_str().unwrap().to_string();
    let p = program(&mut app);
    let saved = &p["setups"][0]["operations"][0]["kind"];
    assert_eq!((&saved["stepovers"], &saved["finish_passes"], &saved["finish_stepover"]), (&json!(3), &json!(2), &json!(0.25)));
    let back = OperationForm::edit(&app.session.doc, &p, &op).unwrap();
    assert_eq!((back.rough_passes.as_str(), back.finish_passes.as_str(), back.finish_stepover.as_str()), ("3", "2", "0.25 mm"));

    // Saved with no finishing passes (stepover stored 0), the form shows the default stepover,
    // so a finishing pass added later is not on the same line.
    let mut none = back.clone();
    none.finish_passes = "0".into();
    let (id, params) = none.command(&app.session.doc).unwrap();
    assert_eq!(id, "cam.operation.update");
    run(&mut app, id, params);
    let p = program(&mut app);
    assert_eq!(p["setups"][0]["operations"][0]["kind"]["finish_stepover"], json!(0.0));
    let back = OperationForm::edit(&app.session.doc, &p, &op).unwrap();
    let fresh = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Contour);
    assert_eq!(back.finish_stepover, fresh.finish_stepover);

    // A count that isn't a whole number is refused by name.
    form.finish_passes = "two".into();
    assert!(form.command(&app.session.doc).unwrap_err().contains("two"));
}

/// A new contour's roughing passes are trimmed to the stock (George, 2026-12-26: "so it cuts less
/// air"). The box is gray at one pass, unticks for whole passes, and is saved and read back.
#[test]
fn a_contours_passes_are_trimmed_to_the_stock_until_unticked() {
    let (app, setup) = job();
    let mut h = crate::scenario::Harness::new();
    *h.app = app;
    h.app.home.open = false;
    h.call("ui.resize", json!({"width": 1400, "height": 2400}));
    crate::manufacture_window::open(&mut h.app);
    let p = program(&mut h.app);
    let edge = level_edges(&h.app, &setup).remove(0);
    let st = h.app.session.world_state().unwrap();
    let mut form = OperationForm::new(&h.app.session.doc, &p, &setup, StrategyChoice::Contour);
    form.geometry = refs_from_selection(&wcs(&h.app, &st, &setup), std::slice::from_ref(&edge), Geometry::Edges).refs;
    h.app.manufacture.as_mut().expect("window open").form = Some(crate::manufacture_window::Form::Operation(Box::new(form)));
    fn open(h: &mut crate::scenario::Harness) -> &mut OperationForm {
        match h.app.manufacture.as_mut().and_then(|w| w.form.as_mut()) {
            Some(crate::manufacture_window::Form::Operation(f)) => f,
            _ => panic!("the form is open"),
        }
    }
    let row = tr!("ui.cam_op_trim_to_stock");
    // One pass and nothing to finish: there is nothing to trim, so there is no box.
    // With a finish pass after it the one rough pass is trimmed, so the box is live.
    for (passes, finish, whole) in [("1", "0", false), ("3", "0", true), ("3", "0", false), ("1", "1", true), ("1", "1", false)] {
        (open(&mut h).rough_passes, open(&mut h).finish_passes) = (passes.into(), finish.into());
        h.settle();
        assert_eq!(h.widget(row).is_some(), (passes, finish) != ("1", "0"), "{passes} + {finish}: the box is on the page");
        let _ = h.step(&json!({"widget": row}));
        h.settle();
        assert_eq!(open(&mut h).contour_full_passes, whole, "{passes} + {finish} passes");
    }
    for whole in [false, true] {
        let mut form = open(&mut h).clone();
        form.contour_full_passes = whole;
        let (id, params) = form.command(&h.app.session.doc).unwrap();
        assert_eq!(params["kind"]["full_passes"].as_bool().unwrap_or_default(), whole);
        let op = run(&mut h.app, id, params)["operation"].as_str().unwrap().to_string();
        let p = program(&mut h.app);
        assert_eq!(OperationForm::edit(&h.app.session.doc, &p, &op).unwrap().contour_full_passes, whole);
    }
}

/// A new Face has no finish pass and runs the quicker way; a depth typed for it and each way of
/// running the passes is saved and read back, and a depth below nothing is not.
#[test]
fn a_faces_finish_depth_and_pass_direction_are_saved_and_read_back() {
    let (app, setup) = job();
    let mut h = crate::scenario::Harness::new();
    *h.app = app;
    h.app.home.open = false;
    h.call("ui.resize", json!({"width": 1400, "height": 2400}));
    crate::manufacture_window::open(&mut h.app);
    let p = program(&mut h.app);
    let new = OperationForm::new(&h.app.session.doc, &p, &setup, StrategyChoice::Face);
    assert_eq!(new.face_direction, FaceDirection::Automatic);
    let kind = |form: &OperationForm, h: &crate::scenario::Harness| form.command(&h.app.session.doc).unwrap().1["kind"].clone();
    assert_eq!(kind(&new, &h)["finish_depth"].as_f64().unwrap_or_default(), 0.0);
    h.app.manufacture.as_mut().expect("window open").form = Some(crate::manufacture_window::Form::Operation(Box::new(new.clone())));
    h.settle();
    for row in [tr!("ui.cam_op_finish_depth"), tr!("ui.cam_op_face_direction")] {
        assert!(h.widget(row).is_some(), "{row}: on the page");
    }
    let mut typed = new;
    typed.face_finish_depth = "0.5 mm".into();
    for (direction, saved) in [(FaceDirection::AlongX, None), (FaceDirection::AlongY, Some("along_y")), (FaceDirection::Automatic, Some("automatic"))]
    {
        typed.face_direction = direction;
        let (id, params) = typed.command(&h.app.session.doc).unwrap();
        assert!((params["kind"]["finish_depth"].as_f64().unwrap() - 0.5).abs() < 1e-9, "{}", params["kind"]);
        assert_eq!(params["kind"]["direction"].as_str(), saved);
        let op = run(&mut h.app, id, params)["operation"].as_str().unwrap().to_string();
        let p = program(&mut h.app);
        let read = OperationForm::edit(&h.app.session.doc, &p, &op).unwrap();
        assert_eq!(read.face_direction, direction);
        assert!((kind(&read, &h)["finish_depth"].as_f64().unwrap() - 0.5).abs() < 1e-9);
    }
    typed.face_finish_depth = "-1 mm".into();
    let refused = typed.command(&h.app.session.doc).unwrap_err();
    assert!(refused.contains(tr!("ui.cam_op_finish_depth")), "{refused}");
}

/// A new contour's rough passes follow the stock beside its edges, until a number is typed: the
/// stock, the stepover and the finish passes each move the count, and what can't be told is 1.
/// The box that repeats the finish pass is live only with one, and is saved and read back.
#[test]
fn a_contours_rough_passes_follow_the_stock_until_typed() {
    let (mut app, setup) = job();
    let p = program(&mut app);
    let edge = level_edges(&app, &setup).remove(0);
    let st = app.session.world_state().unwrap();
    let mut form = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Contour);
    form.geometry = refs_from_selection(&wcs(&app, &st, &setup), std::slice::from_ref(&edge), Geometry::Edges).refs;
    refresh_tool_fit(&app, None, &mut form);
    form.stepover = "2 mm".into();
    let doc = &app.session.doc;
    let radius = doc.manufacture.tool(&form.tool).unwrap().diameter / 2.0;
    let beside = |form: &mut OperationForm, mm: Option<f64>| {
        form.tool_fit.read.as_mut().expect("the picks are read").stock_beside = mm;
        form.follow_values(doc, false);
        form.rough_passes.clone()
    };
    let count = |mm: f64, left: f64| solidcraft_engine::cmd::manufacture_toolpath::rough_passes(mm, left, 2.0, radius).unwrap().to_string();
    assert_eq!(beside(&mut form, None), "1");
    let five = beside(&mut form, Some(5.0));
    assert_eq!(five, count(5.0, 0.0));
    assert_ne!(five, "1");
    (form.finish_passes, form.finish_stepover) = ("2".into(), "1 mm".into());
    assert_eq!(beside(&mut form, Some(5.0)), count(5.0, 2.0));
    form.finish_passes = "".into();
    let kept = form.rough_passes.clone();
    assert_eq!(beside(&mut form, Some(9.0)), kept, "half typed: it stays");
    form.finish_passes = "1".into();
    form.rough_passes = "7".into();
    assert_eq!(beside(&mut form, Some(5.0)), "7", "typed");
    assert!(!form.contour_spring_pass);
    form.contour_spring_pass = true;
    let (id, params) = form.command(&app.session.doc).unwrap();
    assert_eq!(params["kind"]["spring_pass"], json!(true));
    let op = run(&mut app, id, params)["operation"].as_str().unwrap().to_string();
    let p = program(&mut app);
    let mut back = OperationForm::edit(&app.session.doc, &p, &op).unwrap();
    assert!(back.contour_spring_pass);
    refresh_tool_fit(&app, None, &mut back);
    back.follow_values(&app.session.doc, false);
    assert_eq!(back.rough_passes, "7", "a saved count stays");
}

/// Holding tabs: none until ticked, then 4 of .25 x .04 in ramped over (George, 2026-12-06), each
/// box saved and read back; tabs saved at picked places stay there; unticked, they are gone.
#[test]
fn contour_tabs_are_off_until_ticked_and_read_back() {
    let (mut app, setup) = job();
    let p = program(&mut app);
    let edge = level_edges(&app, &setup).remove(0);
    let st = app.session.world_state().unwrap();
    let edges = refs_from_selection(&wcs(&app, &st, &setup), &[edge], Geometry::Edges).refs;
    let mut form = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Contour);
    form.geometry = edges;
    let tabs = |app: &SolveApp, form: &OperationForm| form.command(&app.session.doc).map(|(_, params)| params["kind"]["tabs"].clone());
    assert!(tabs(&app, &form).unwrap().is_null());
    form.contour_tabs.on = true;
    let start = json!({"placement": {"kind": "even", "count": 4}, "width": 6.35, "height": 1.016, "ramp": true});
    assert_eq!(tabs(&app, &form).unwrap(), start);
    // Typed over. The tool is 10 mm across, and a box can be typed by it.
    (form.contour_tabs.count, form.contour_tabs.width, form.contour_tabs.ramp) = ("6".into(), "dia / 2".into(), false);
    let typed = json!({"placement": {"kind": "even", "count": 6}, "width": 5.0, "height": 1.016, "ramp": false});
    assert_eq!(tabs(&app, &form).unwrap(), typed);
    for bad in ["0", "2.5", "101", ""] {
        let good = std::mem::replace(&mut form.contour_tabs.count, bad.into());
        assert!(tabs(&app, &form).unwrap_err().contains(tr!("ui.cam_op_tab_count")), "{bad}");
        form.contour_tabs.count = good;
    }
    let good = std::mem::replace(&mut form.contour_tabs.height, "0".into());
    assert!(tabs(&app, &form).unwrap_err().contains(tr!("ui.cam_op_tab_height")));
    form.contour_tabs.height = good;

    let (id, params) = form.command(&app.session.doc).unwrap();
    let op = run(&mut app, id, params)["operation"].as_str().unwrap().to_string();
    let p = program(&mut app);
    let back = OperationForm::edit(&app.session.doc, &p, &op).unwrap();
    assert!(back.contour_tabs.on);
    assert_eq!(tabs(&app, &back).unwrap(), typed);

    let picked = json!({"placement": {"kind": "at", "points": [[1.0, 2.0, 0.0]]}, "width": 5.0, "height": 1.016, "ramp": false});
    let mut kind = back.kind(&app.session.doc).unwrap();
    kind["tabs"] = picked.clone();
    run(&mut app, "cam.operation.update", json!({"operation": op, "kind": kind}));
    let p = program(&mut app);
    let mut back = OperationForm::edit(&app.session.doc, &p, &op).unwrap();
    assert_eq!(tabs(&app, &back).unwrap(), picked);

    back.contour_tabs.on = false;
    let (id, params) = back.command(&app.session.doc).unwrap();
    run(&mut app, id, params);
    let p = program(&mut app);
    assert!(p["setups"][0]["operations"][0]["kind"]["tabs"].is_null());
    assert!(!OperationForm::edit(&app.session.doc, &p, &op).unwrap().contour_tabs.on);
}

/// Taller tabs on a thick part, more of them round a long outline; a typed number and a saved one stay.
#[test]
fn contour_tabs_start_by_the_part_until_typed() {
    let (mut app, setup) = job();
    run(&mut app, "solid.box", json!({"length": 900, "width": 300, "height": 60, "corner": [0, 0, 0], "operation": "join", "targets": ["Part"]}));
    let p = program(&mut app);
    let mut form = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Contour);
    let mm =
        |app: &SolveApp, form: &OperationForm, text: &str| form.eval(&app.session.doc, text, solidcraft_engine::doc::expr::Kind::Length).unwrap();
    let small = (form.contour_tabs.count.clone(), form.contour_tabs.height.clone());
    assert_eq!(small.0, "4");
    assert!((mm(&app, &form, &small.1) - 0.04 * 25.4).abs() < 1e-3, "{}", small.1);
    let shown = |app: &SolveApp, form: &mut OperationForm| {
        refresh_tool_fit(app, None, form);
        refresh_starting_tabs(app, form);
        (form.contour_tabs.count.clone(), form.contour_tabs.height.clone())
    };
    assert_eq!(shown(&app, &mut form), small, "nothing picked");
    // 2400 mm round, 60 thick: 16 tabs, and the tallest a tab starts at, .125 in.
    click_edge(&mut app, |q| q.y.abs() < 1e-9 && (q.z - 60.0).abs() < 1e-9);
    live_pick(&mut app, &mut form, false);
    let (count, height) = shown(&app, &mut form);
    assert_eq!(count, "16");
    assert!((mm(&app, &form, &height) - 0.125 * 25.4).abs() < 1e-3, "{height}");
    // Typed: it stays, and the other box still follows.
    form.contour_tabs.count = "10".into();
    form.geometry.clear();
    assert_eq!(shown(&app, &mut form), ("10".into(), small.1.clone()), "nothing picked any more");
    click_edge(&mut app, |q| q.y.abs() < 1e-9 && (q.z - 60.0).abs() < 1e-9);
    live_pick(&mut app, &mut form, false);
    assert_eq!(shown(&app, &mut form), ("10".into(), height));
    // Saved with its own numbers: they stay, whatever is picked after.
    let saved = solidcraft_engine::doc::manufacture::model::Tabs::starting(0.0, 0.0);
    form.contour_tabs = crate::manufacture_contour_tabs::TabRows::read(&app.session.doc, Some(&saved));
    assert_eq!(shown(&app, &mut form), small);
    form.geometry.clear();
    assert_eq!(shown(&app, &mut form), small);
    click_edge(&mut app, |q| q.y.abs() < 1e-9 && (q.z - 60.0).abs() < 1e-9);
    live_pick(&mut app, &mut form, false);
    assert!(!form.geometry.is_empty());
    assert_eq!(shown(&app, &mut form), small);
}

/// Clicks put the tabs where they land, leave the edges to cut alone, and take a tab out again; a
/// click at another height over a place is that place. With the last out they are even again.
#[test]
fn contour_tabs_stand_where_the_part_is_clicked() {
    let (mut app, setup) = job();
    let p = program(&mut app);
    let mut form = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Contour);
    click_edge(&mut app, |q| q.y.abs() < 1e-9 && (q.z - 20.0).abs() < 1e-9);
    live_pick(&mut app, &mut form, false);
    let cut = form.geometry.clone();
    assert_eq!(cut.len(), 4);
    form.contour_tabs.on = true;
    form.pick_into = PickInto::Tabs;
    let click = |app: &mut SolveApp, form: &mut OperationForm, at: [f64; 3]| {
        run(app, "select.set", json!({"items": [{"type": "face", "body": "Part", "index": 0, "point": at}]}));
        live_pick(app, form, false);
        assert!(app.session.selection.is_empty());
        assert_eq!(form.pick_into, PickInto::Tabs, "until Done");
        let tabs = form.contour_tabs.tabs(|text| form.eval(&app.session.doc, text, solidcraft_engine::doc::expr::Kind::Length));
        serde_json::to_value(tabs.unwrap()).unwrap()["placement"].clone()
    };
    let at = |points: Value| json!({"kind": "at", "points": points});
    assert_eq!(click(&mut app, &mut form, [5.0, 0.0, 10.0]), at(json!([[5.0, 0.0, 10.0]])));
    assert_eq!(click(&mut app, &mut form, [20.0, 0.0, 10.0]), at(json!([[5.0, 0.0, 10.0], [20.0, 0.0, 10.0]])));
    // Inside the first tab's .25 in, and lower down the wall.
    assert_eq!(click(&mut app, &mut form, [8.0, 0.0, 1.0]), at(json!([[20.0, 0.0, 10.0]])));
    let even = json!({"kind": "even", "count": 4});
    assert_eq!(click(&mut app, &mut form, [20.0, 0.0, 10.0]), even);
    assert_eq!(form.geometry, cut);
    // Unticked with a place picked: ticked again, they start evenly spaced, and clicks pick edges.
    click(&mut app, &mut form, [20.0, 0.0, 10.0]);
    form.contour_tabs.on = false;
    let ctx = egui::Context::default();
    ctx.run_ui(egui::RawInput::default(), |ui| crate::manufacture_contour_tabs::draw(ui, &mut form)).textures_delta.clear();
    assert_eq!(form.pick_into, PickInto::Geometry);
    form.contour_tabs.on = true;
    assert_eq!(form.kind(&app.session.doc).unwrap()["tabs"]["placement"], even);
}

/// Cutter comp at the control (G41/G42): Computer until chosen, saved and read back, and dropped
/// when the operation turns into one that can't place it.
#[test]
fn cutter_comp_is_chosen_on_walls_and_read_back() {
    let (mut app, setup) = job();
    let p = program(&mut app);
    let edge = level_edges(&app, &setup).remove(0);
    let edges = {
        let st = app.session.world_state().unwrap();
        refs_from_selection(&wcs(&app, &st, &setup), &[edge], Geometry::Edges).refs
    };
    let mut form = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Contour);
    form.geometry = edges;
    assert_eq!(form.command(&app.session.doc).unwrap().1["compensation"], "computer");
    form.compensation = 1;
    let (id, params) = form.command(&app.session.doc).unwrap();
    assert_eq!(params["compensation"], "wear");
    let op = run(&mut app, id, params)["operation"].as_str().unwrap().to_string();
    let p = program(&mut app);
    assert_eq!(p["setups"][0]["operations"][0]["compensation"], "wear");
    let mut back = OperationForm::edit(&app.session.doc, &p, &op).unwrap();
    assert_eq!(back.compensation, 1);
    assert_eq!(StrategyChoice::Chamfer.compensations().len(), 3, "a chamfer has no Control");
    assert_eq!(StrategyChoice::Bore.compensations().len(), 3, "nor has a bore");
    assert_eq!(StrategyChoice::ThreadMill.compensations().len(), 3, "nor a thread");
    back.switch_strategy(&app.session.doc, None, StrategyChoice::Face);
    assert_eq!(back.compensation(), solidcraft_engine::doc::manufacture::model::Compensation::Computer);
}

#[test]
fn faces_of_a_colour_are_picked_in_one_click_and_a_colour_filter_keeps_clicks_to_it() {
    let (mut app, setup) = job();
    // Paint the top face and the hole's wall red, the bottom blue.
    run(&mut app, "appearance.assign", json!({"faces": [[5, 5, 20]], "color": "#ff0000"}));
    run(&mut app, "appearance.assign", json!({"faces": [[16, 15, 10]], "color": "#ff0000"}));
    run(&mut app, "appearance.assign", json!({"faces": [[5, 5, 0]], "color": "#0000ff"}));
    let colours = face_colours(&app, &setup);
    let red = colours.iter().find(|(c, _)| *c == [255, 0, 0]).expect("red faces");
    assert_eq!(red.1.len(), 2, "{colours:?}");
    assert!(colours.iter().any(|(c, f)| *c == [0, 0, 255] && f.len() == 1));

    // A 3D operation takes faces of any slope: the two red faces in one click, out on the second.
    let p = program(&mut app);
    let mut form = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Parallel);
    pick_colour(&mut app, &mut form, [255, 0, 0]);
    assert_eq!(form.geometry.len(), 2);
    pick_colour(&mut app, &mut form, [255, 0, 0]);
    assert!(form.geometry.is_empty());

    // A pocket takes floors only: the red top, not the red hole wall.
    let mut pocket = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Pocket);
    pick_colour(&mut app, &mut pocket, [255, 0, 0]);
    assert_eq!(pocket.geometry.len(), 1);
    assert_eq!(pocket.colour, Some([255, 0, 0]));

    // The list is built once and kept while nothing changes; a face painted later is seen.
    let first = colours_of(&app, &mut pocket);
    assert!(std::rc::Rc::ptr_eq(&first, &colours_of(&app, &mut pocket)), "built again with nothing changed");
    run(&mut app, "appearance.assign", json!({"faces": [[5, 5, 0]], "color": "#ff0000"}));
    let after = colours_of(&app, &mut pocket);
    assert!(!after.iter().any(|(c, _)| *c == [0, 0, 255]), "{after:?}");
    assert_eq!(after.iter().find(|(c, _)| *c == [255, 0, 0]).map(|(_, f)| f.len()), Some(3));
}

#[test]
fn enter_saves_the_form_with_the_value_being_typed() {
    let (app, setup) = job();
    let mut h = crate::scenario::Harness::new();
    *h.app = app;
    h.app.home.open = false;
    crate::manufacture_window::open(&mut h.app);
    let p = program(&mut h.app);
    let form = OperationForm::new(&h.app.session.doc, &p, &setup, StrategyChoice::Face);
    h.app.manufacture.as_mut().expect("window open").form = Some(crate::manufacture_window::Form::Operation(Box::new(form)));
    h.frames(2);
    assert!(h.app.session.doc.manufacture.setups[0].operations.is_empty());
    // Nothing has the keyboard: Enter counts with the pointer over the form.
    let area = match h.app.manufacture.as_ref().and_then(|w| w.form.as_ref()) {
        Some(crate::manufacture_window::Form::Operation(f)) => f.area.expect("drawn"),
        _ => panic!("the form is open"),
    };
    h.app.synthetic.push(egui::Event::PointerMoved(area.center()));
    h.frames(1);
    h.app.synthetic.push(egui::Event::Key {
        key: egui::Key::Enter,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    });
    h.frames(2);
    assert_eq!(h.app.session.doc.manufacture.setups[0].operations.len(), 1, "{:?}", h.app.manufacture.as_ref().and_then(|w| w.error.clone()));
}

/// Every toolpath with passes shows a box for each spacing it cuts by, and none for one it doesn't:
/// one without its box would go on cutting by a saved value nobody sees.
#[test]
fn every_spacing_a_toolpath_cuts_by_has_its_box() {
    use StrategyChoice as S;
    let (app, setup) = job();
    let mut h = crate::scenario::Harness::new();
    *h.app = app;
    h.app.home.open = false;
    // Tall enough for the whole form without scrolling.
    h.call("ui.resize", json!({"width": 1400, "height": 2400}));
    crate::manufacture_window::open(&mut h.app);
    let p = program(&mut h.app);
    let end = h.app.session.doc.manufacture.tools[0].clone();
    let (down, over, load) = (tr!("ui.cam_op_stepdown"), tr!("ui.cam_op_stepover"), tr!("ui.cam_op_optimal_load"));
    let (walls, floors) = (tr!("ui.cam_op_cusp_walls"), tr!("ui.cam_op_cusp"));
    for &strategy in S::ALL.iter().filter(|s| s.has_passes()) {
        for kind in [ToolKind::FlatEndMill, ToolKind::BallEndMill] {
            let ball = kind == ToolKind::BallEndMill;
            let mut wanted = match strategy {
                S::Face | S::Contour | S::Pocket | S::Trace | S::SteepShallow => vec![down, over],
                S::Adaptive | S::Adaptive3d => vec![down, load],
                S::Slot | S::Contour3d => vec![down],
                _ => vec![over],
            };
            if ball && matches!(strategy, S::SteepShallow | S::Contour3d) {
                wanted.push(walls);
            }
            if ball && matches!(strategy, S::SteepShallow | S::Parallel | S::Flow | S::Blend) {
                wanted.push(floors);
            }
            let mut form = OperationForm::new(&h.app.session.doc, &p, &setup, strategy);
            // A contour's one pass is stepped over to by no other.
            form.rough_passes = "3".into();
            let tool = Tool { id: format!("{kind:?}"), kind, ..end.clone() };
            let tools = &mut std::sync::Arc::make_mut(&mut h.app.session.doc_mut().manufacture).tools;
            tools.retain(|t| t.id != tool.id);
            tools.push(tool.clone());
            form.take_tool(&h.app.session.doc, &tool);
            h.app.manufacture.as_mut().expect("window open").form = Some(crate::manufacture_window::Form::Operation(Box::new(form)));
            h.settle();
            let shown: Vec<_> = [down, over, load, walls, floors].into_iter().filter(|row| drawn(row)).collect();
            let mut missing = wanted.clone();
            missing.retain(|row| !shown.contains(row));
            assert!(missing.is_empty() && shown.len() == wanted.len(), "{strategy:?} with {kind:?}: {shown:?} for {wanted:?}");
        }
    }
}

/// Cutter comp is a button on the Tool section's band, on every toolpath but drilling and probing,
/// and is set from its list. Where the control has no wall to offset from, the button opens nothing.
#[test]
fn cutter_comp_is_a_button_on_the_tool_section() {
    let (app, setup) = job();
    let mut h = crate::scenario::Harness::new();
    *h.app = app;
    h.app.home.open = false;
    // Tall enough for the whole form without scrolling.
    h.call("ui.resize", json!({"width": 1400, "height": 2400}));
    crate::manufacture_window::open(&mut h.app);
    let p = program(&mut h.app);
    let of = |h: &crate::scenario::Harness| match &h.app.manufacture.as_ref().expect("window open").form {
        Some(crate::manufacture_window::Form::Operation(form)) => form.compensation,
        _ => panic!("the form is open"),
    };
    for &strategy in StrategyChoice::ALL {
        let form = OperationForm::new(&h.app.session.doc, &p, &setup, strategy);
        let there = crate::manufacture_comp::has_button(&form);
        assert_eq!(there, !strategy.is_probe() && strategy != StrategyChoice::Drill, "{strategy:?}");
        h.app.manufacture.as_mut().expect("window open").form = Some(crate::manufacture_window::Form::Operation(Box::new(form)));
        h.settle();
        assert_eq!(crate::scenario::handle_at("cam:op-comp").is_some(), there, "{strategy:?}");
        assert!(!drawn(tr!("ui.cam_op_compensation")), "{strategy:?}: no row of its own");
        if !there {
            continue;
        }
        let before = of(&h);
        h.step(&json!({"click": {"handle": "cam:op-comp"}})).unwrap();
        let choice = strategy.compensations().len() > 1;
        assert_eq!(crate::scenario::handle_at("menu:cam_comp:1").is_some(), choice, "{strategy:?}");
        if choice {
            h.step(&json!({"click": {"handle": "menu:cam_comp:1"}})).unwrap();
            assert_eq!((before, of(&h)), (0, 1), "{strategy:?}");
        }
    }
}

/// Whether the last frame drew the row `row` with its box. A closed line starts with the same words.
fn drawn(row: &str) -> bool {
    solidcraft_ui_registry::rect_of(&format!("dialog:control:{row}")).is_some_and(|r| r.is_positive())
}

/// Settings that can't change anything now are not drawn: each comes back with what turns it on, and one
/// with a value somebody chose stays. What a hidden box holds never changes the cut.
#[test]
fn a_row_that_can_change_nothing_is_hidden_until_it_can() {
    let (app, setup) = job();
    let mut h = crate::scenario::Harness::new();
    *h.app = app;
    h.app.home.open = false;
    h.call("ui.resize", json!({"width": 1400, "height": 2400}));
    crate::manufacture_window::open(&mut h.app);
    super::open_lines(&h.ctx);
    let show = |h: &mut crate::scenario::Harness, form: &OperationForm| {
        h.app.manufacture.as_mut().expect("window open").form = Some(crate::manufacture_window::Form::Operation(Box::new(form.clone())));
        h.settle();
    };
    let p = program(&mut h.app);
    let new = |h: &crate::scenario::Harness, strategy| OperationForm::new(&h.app.session.doc, &p, &setup, strategy);

    // Contour: one pass steps over to no other, and has nothing to trim.
    let (over, down, trim) = (tr!("ui.cam_op_stepover"), tr!("ui.cam_op_stepdown"), tr!("ui.cam_op_trim_to_stock"));
    let mut contour = new(&h, StrategyChoice::Contour);
    let edge = level_edges(&h.app, &setup).remove(0);
    let st = h.app.session.world_state().unwrap();
    contour.geometry = refs_from_selection(&wcs(&h.app, &st, &setup), std::slice::from_ref(&edge), Geometry::Edges).refs;
    for (rough, finish, over_shown, trim_shown) in [("1", "0", false, false), ("3", "0", true, true), ("1", "1", false, true)] {
        (contour.rough_passes, contour.finish_passes) = (rough.into(), finish.into());
        show(&mut h, &contour);
        assert!(drawn(down), "{rough} + {finish}: the stepdown is always there");
        assert_eq!((drawn(over), h.widget(trim).is_some()), (over_shown, trim_shown), "{rough} + {finish} passes");
    }
    // While a box has the cursor nothing goes: the "1" may be the start of a "12".
    contour.rough_passes = "3".into();
    show(&mut h, &contour);
    let typing = egui::Id::unique("a box being typed in");
    h.ctx.memory_mut(|m| m.request_focus(typing));
    assert!(drawn(over));
    match h.app.manufacture.as_mut().and_then(|w| w.form.as_mut()) {
        Some(crate::manufacture_window::Form::Operation(f)) => f.rough_passes = "1".into(),
        _ => panic!("the form is open"),
    }
    h.frames(1);
    assert!(drawn(over));
    h.ctx.memory_mut(|m| m.surrender_focus(typing));
    h.settle();
    assert!(!drawn(over));
    // Trimming turned off is somebody's choice: it stays to be seen.
    (contour.rough_passes, contour.finish_passes) = ("1".into(), "0".into());
    contour.contour_full_passes = true;
    show(&mut h, &contour);
    assert!(h.widget(trim).is_some());
    contour.contour_full_passes = false;
    // The hidden stepover makes the same cut whatever it is, and a chosen one is there again when the
    // toolpath is opened.
    show(&mut h, &contour);
    let starts = match h.app.manufacture.as_ref().and_then(|w| w.form.as_ref()) {
        Some(crate::manufacture_window::Form::Operation(f)) => f.stepover.clone(),
        _ => panic!("the form is open"),
    };
    let mut cuts = Vec::new();
    for stepover in [starts, "1.25 mm".to_string()] {
        contour.stepover = stepover;
        let (id, params) = contour.command(&h.app.session.doc).unwrap();
        let op = run(&mut h.app, id, params)["operation"].as_str().unwrap().to_string();
        run(&mut h.app, "cam.operation.generate", json!({"operation": op}));
        let mut cut = run(&mut h.app, "cam.toolpath", json!({"operation": op}));
        let moves = cut["toolpath"]["moves"].take();
        assert!(moves.as_array().is_some_and(|m| !m.is_empty()), "{cut}");
        cuts.push(moves);
        let p = program(&mut h.app);
        let again = OperationForm::edit(&h.app.session.doc, &p, &op).unwrap();
        show(&mut h, &again);
        assert_eq!(drawn(over), cuts.len() == 2, "{}", again.stepover);
    }
    assert_eq!(cuts[0], cuts[1]);

    // Steep and Shallow: only straight passes leave a band to blend.
    let band = tr!("ui.cam_op_blend_band");
    let mut steep = new(&h, StrategyChoice::SteepShallow);
    for (passes, there) in [(ShallowPasses::Straight, true), (ShallowPasses::FollowEdge, false)] {
        steep.shallow_passes = passes;
        show(&mut h, &steep);
        assert_eq!(drawn(band), there);
    }

    // Drill: with no fixture in the setup there is no wall or floor to stay off.
    let (wall, drill) = (tr!("ui.cam_op_fixture_wall"), new(&h, StrategyChoice::Drill));
    show(&mut h, &drill);
    assert!(!drawn(wall));
    let doc = std::sync::Arc::make_mut(&mut h.app.session.doc);
    let with = std::sync::Arc::make_mut(&mut doc.manufacture).setups.iter_mut().find(|s| s.id == setup).unwrap();
    with.fixture_bodies.push("Jaw".into());
    show(&mut h, &drill);
    assert!(drawn(wall));

    // Bore: a bottom somebody set is where it stops, so nothing is cut past it.
    let past = tr!("ui.cam_op_break_through");
    let mut bore = new(&h, StrategyChoice::Bore);
    bore.internal = true;
    bore.bottom = "-3 mm".into();
    bore.filled.bottom = Some(bore.bottom.clone());
    show(&mut h, &bore);
    assert!(drawn(past));
    bore.filled.bottom = None;
    bore.bore_through = String::new();
    show(&mut h, &bore);
    assert!(!drawn(past));
}

/// Probe Geometry on one page: what to measure, what to do after and the size up front; the feed,
/// the overtravel and the clearance on closed lines.
#[test]
fn probe_geometry_keeps_its_rare_rows_on_closed_lines() {
    let (app, setup) = job();
    let mut h = crate::scenario::Harness::new();
    *h.app = app;
    h.app.home.open = false;
    h.call("ui.resize", json!({"width": 1400, "height": 2400}));
    crate::manufacture_window::open(&mut h.app);
    let p = program(&mut h.app);
    let mut form = OperationForm::new(&h.app.session.doc, &p, &setup, StrategyChoice::ProbeGeometry);
    form.probe_corrects = true;
    h.app.manufacture.as_mut().expect("window open").form = Some(crate::manufacture_window::Form::Operation(Box::new(form)));
    h.settle();
    let front = [tr!("ui.cam_op_probe_kind"), tr!("ui.cam_op_probe_after"), tr!("ui.cam_op_probe_stock_left"), tr!("ui.cam_op_probe_limit")];
    let rare = [tr!("ui.cam_op_probe_null_band"), tr!("ui.cam_op_overtravel"), tr!("ui.cam_op_probe_clearance"), tr!("ui.cam_op_probe_print")];
    for row in front {
        assert!(h.widget(row).is_some(), "{row} is on the page");
    }
    for row in rare {
        assert!(!drawn(row), "{row} waits on a closed line");
    }
    assert!(h.widget(tr!("ui.cam_op_probe_on")).is_none(), "a size is measured on the part");
    // How deep it goes is on the page too: Automatic, and a box that is never blank once typed.
    assert!(h.widget(tr!("ui.cam_op_probe_depth")).is_some() && h.widget(tr!("ui.cam_op_probe_depth_value")).is_none());
    let form = |h: &mut crate::scenario::Harness| match h.app.manufacture.as_mut().and_then(|w| w.form.as_mut()) {
        Some(crate::manufacture_window::Form::Operation(f)) => {
            f.probe_depth_typed = true;
            f.probe_depth.clone()
        }
        _ => panic!("no form"),
    };
    form(&mut h);
    h.settle();
    assert!(h.widget(tr!("ui.cam_op_probe_depth_value")).is_some() && !form(&mut h).is_empty());
    // It starts where Automatic put the tip once a toolpath was made: .2392 in is over jaws the
    // ball's own .2756 would pass by .003 in.
    if let Some(crate::manufacture_window::Form::Operation(f)) = h.app.manufacture.as_mut().and_then(|w| w.form.as_mut()) {
        (f.probe_depth, f.probe_depth_made) = (String::new(), Some(6.0757));
    }
    h.settle();
    assert_eq!(form(&mut h), crate::manufacture_operation_form::limit_text(&h.app.session.doc, 6.0757, true));
    super::open_lines(&h.ctx);
    h.settle();
    for row in rare {
        assert!(drawn(row), "{row} is on the open line");
    }
}

/// Enter in a box elsewhere in the window (a Browser rename, the command search) is not the form's:
/// it stays open and saves nothing. Enter in a hole size box picks the holes (Bench Ben).
#[test]
fn enter_outside_the_form_leaves_it_open_and_enter_in_a_hole_size_box_picks_holes() {
    let (mut app, setup) = job();
    let p = program(&mut app);
    let ctx = egui::Context::default();
    let outside = egui::Id::unique("a box outside the form");
    let mut typed = String::from("Bracket");
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1400.0, 1000.0));
    // Each Enter is a press and a release, so the next one is fresh rather than a held key.
    let key = |pressed| egui::Event::Key { key: egui::Key::Enter, physical_key: None, pressed, repeat: false, modifiers: egui::Modifiers::NONE };
    let enter = [key(true), key(false)];
    let mut frame = |app: &mut SolveApp, form: &mut OperationForm, events: Vec<egui::Event>| {
        let (mut run, mut error, mut open) = (None, None, true);
        let mut out = ctx.run_ui(egui::RawInput { screen_rect: Some(screen), events, ..Default::default() }, |ui| {
            ui.horizontal_top(|ui| {
                ui.add(egui::TextEdit::singleline(&mut typed).id(outside).desired_width(200.0));
                ui.vertical(|ui| open = show(app, ui, &p, form, &mut run, &mut error));
            });
        });
        out.textures_delta.clear();
        (run, open)
    };

    let mut form = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Face);
    frame(&mut app, &mut form, Vec::new());
    ctx.memory_mut(|m| m.request_focus(outside));
    frame(&mut app, &mut form, Vec::new());
    assert_eq!(ctx.memory(|m| m.focused()), Some(outside));
    let over_form = egui::Event::PointerMoved(form.area.expect("drawn").center());
    let (run, open) = frame(&mut app, &mut form, [vec![over_form.clone()], enter.to_vec()].concat());
    assert!(run.is_none() && open, "Enter in another box neither saves nor closes the form");

    // The same Enter with the form under the pointer and nothing focused saves.
    ctx.memory_mut(|m| m.surrender_focus(outside));
    frame(&mut app, &mut form, vec![over_form.clone()]);
    let (run, _) = frame(&mut app, &mut form, enter.to_vec());
    assert!(run.is_some(), "Enter over the form saves it");

    // A drill: Enter in the hole size boxes picks the holes in the range instead of saving.
    super::open_lines(&ctx);
    let mut form = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Drill);
    frame(&mut app, &mut form, Vec::new());
    frame(&mut app, &mut form, Vec::new());
    let boxes = form.hole_boxes.expect("the hole size boxes are drawn");
    let at = egui::pos2(boxes.right() - 8.0, boxes.top() + 6.0);
    let press = egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed: true, modifiers: egui::Modifiers::NONE };
    let release = egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed: false, modifiers: egui::Modifiers::NONE };
    frame(&mut app, &mut form, vec![egui::Event::PointerMoved(at), press, release]);
    assert!(ctx.memory(|m| m.focused()).is_some_and(|id| id != outside), "a hole size box has the keyboard");
    form.hole_from = "1".into();
    form.hole_to = "2".into();
    form.note = None;
    let (run, open) = frame(&mut app, &mut form, enter.to_vec());
    assert!(run.is_none() && open, "Enter in a hole size box does not save");
    assert!(form.note.is_some(), "it ran Pick holes in range");
}

#[test]
fn an_engraving_names_a_character_it_cannot_cut_and_takes_the_part_number_in_one_press() {
    let (mut app, setup) = job();
    let p = program(&mut app);
    let mut form = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Engrave);
    // Dashes are fine on the cycle; a backslash is not, and Save says so in shop words.
    form.text = "10000-1000-0001".into();
    assert_eq!(cannot_engrave(&form.text), None);
    form.text = "10000\\1000".into();
    assert_eq!(cannot_engrave(&form.text).as_deref(), Some("\\"));
    let err = form.command(&app.session.doc).unwrap_err();
    assert!(err.contains('\\') && !err.contains("cam."), "{err}");
    form.text.retain(solidcraft_cam_engrave::allowed);
    assert_eq!(form.text, "100001000");

    // The part number: the design's property first, else the file's name.
    app.session.path = Some("/jobs/10000-1000-0001.scd".into());
    assert_eq!(part_number(&app).as_deref(), Some("10000-1000-0001"));
    // A model filed by the shop's ERP: its part number alone, never the words after it (George).
    app.session.path = Some("/jobs/20000-2000-0002_1_2000020000._3D_Model_Rev_A.scd".into());
    assert_eq!(part_number(&app).as_deref(), Some("20000-2000-0002"));
    for (name, part) in [
        ("30000-03-300-300X003_1_X003._3D_Model_Rev_01A", "30000-03-300-300X003"),
        ("AB000001S_1_AB000001S Angle Bracket._3D_Model_Rev_1", "AB000001S"),
        ("1234-567_1_1234567._3D_Model_Rev_A", "1234-567"),
        ("Bracket_3D_Model_Rev_B", "Bracket"),
        ("Plain name_2", "Plain name_2"),
    ] {
        assert_eq!(shop_part_number(name), part, "{name}");
    }
    run(&mut app, "document.metadata.set", json!({"key": "part_number", "value": "PN-0001"}));
    assert_eq!(part_number(&app).as_deref(), Some("PN-0001"));
}

#[test]
fn a_picked_loop_is_one_row_in_shop_words_and_its_picks_are_lit_on_the_model() {
    let (mut app, setup) = job();
    let p = program(&mut app);
    let mut form = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Contour);
    let front_top = |q: &Vec3| q.y.abs() < 1e-9 && (q.z - 20.0).abs() < 1e-9;
    click_edge(&mut app, front_top);
    live_pick(&mut app, &mut form, false);
    // And one edge of the bottom loop on its own.
    click_edge(&mut app, |q: &Vec3| q.y.abs() < 1e-9 && q.z.abs() < 1e-9);
    live_pick(&mut app, &mut form, true);
    assert_eq!(form.geometry.len(), 5);
    refresh_shown(&app, &mut form);
    let labels: Vec<&str> = form.shown.rows.iter().map(|r| r.label.as_str()).collect();
    let at = |mm: f64| crate::length_input::shown(&app.session.doc, mm);
    assert_eq!(
        labels,
        [
            tr!("ui.cam_op_row_loop_z", n = "1", count = "4", z = &at(20.0)).to_string(),
            tr!("ui.cam_op_row_edge_z", n = "1", z = &at(0.0)).to_string()
        ]
    );
    assert_eq!(
        edge_counts(&form.shown.rows),
        format!("{}, {}", tr!("ui.cam_op_count_loops", count = "1"), tr!("ui.cam_op_edges_picked", count = "1"))
    );
    assert!(labels.iter().all(|l| !l.contains("::")), "no persistent names: {labels:?}");

    // While the form is open its picks are lit; the pointer on a row lights just that row.
    crate::manufacture_window::open(&mut app);
    app.manufacture.as_mut().unwrap().form = Some(crate::manufacture_window::Form::Operation(Box::new(form.clone())));
    assert_eq!(highlighted(&app).len(), 5);
    if let Some(crate::manufacture_window::Form::Operation(f)) = app.manufacture.as_mut().and_then(|w| w.form.as_mut()) {
        f.hover_row = Some(1);
    }
    assert_eq!(highlighted(&app).len(), 1);
    assert!(!app.highlighted().is_empty());

    // The bin on the loop's row takes the whole loop out.
    let row = form.shown.rows[0].refs.clone();
    let mut keep: Vec<String> = form.geometry.clone();
    for i in row.into_iter().rev() {
        keep.remove(i);
    }
    assert_eq!(keep.len(), 1);
}

#[test]
fn tools_suited_to_the_operation_come_first_and_a_new_operation_starts_on_one() {
    let (mut app, setup) = job();
    let mut drill = end_mill();
    drill["id"] = json!("dr6");
    drill["number"] = json!(4);
    drill["kind"] = json!("drill");
    drill["tip_angle"] = json!(2.0);
    drill["description"] = json!("6 mm drill");
    run(&mut app, "cam.tools.add", json!({"tools": [drill]}));
    let p = program(&mut app);
    let m = program_of(&p);
    let (suited, others) = tools_for(&m, "", StrategyChoice::Drill);
    assert_eq!((suited.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(), others.len()), (vec!["dr6"], 1));
    let (suited, _) = tools_for(&m, "", StrategyChoice::Contour);
    assert_eq!(suited.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(), vec!["em10"]);
    // The drill, though listed second in the program, is what a new drilling op starts on.
    assert_eq!(OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Drill).tool, "dr6");
    assert_eq!(OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Pocket).tool, "em10");
    // An end mill out of another machine's library, listed after a drill: still before the drill.
    let (suited, others) = tools_for(&m, "", StrategyChoice::Contour);
    let drill = tools_for(&m, "", StrategyChoice::Drill).0;
    let away = [drill[0], suited[0]];
    assert_eq!(starting_tool(StrategyChoice::Contour, &[], &away).map(|t| t.id.as_str()), Some("em10"));
    assert_eq!(starting_tool(StrategyChoice::Contour, &[], &others).map(|t| t.id.as_str()), None, "a drill cuts no contour");
}

/// New Toolpath picks its type after the form has opened on Face: the tool is the type's own then,
/// not the face mill Face started on, and with no drill in the job a Drill asks for one.
#[test]
fn a_type_picked_first_starts_on_a_tool_of_its_own() {
    use crate::manufacture_operation_layout::no_tool_word;
    let (mut app, setup) = job();
    let tool = |id: &str, number: u32, kind: &str| {
        let mut t = end_mill();
        (t["id"], t["number"], t["kind"], t["diameter"]) = (json!(id), json!(number), json!(kind), json!(50.8));
        t["tip_angle"] = if kind == "drill" { json!(2.0) } else { Value::Null };
        t
    };
    let form_for = |app: &mut SolveApp, first: StrategyChoice, then: StrategyChoice, fresh: bool| {
        let p = program(app);
        let doc = &app.session.doc;
        let mut form = OperationForm::new(doc, &p, &setup, first);
        form.take_tool(doc, program_of(&p).tool("fm2").expect("the face mill"));
        form.follow_values(doc, false);
        let was = program_of(&p).tool(&form.tool).cloned();
        form.switch_strategy(doc, was.as_ref(), then);
        form.tool_for_type(doc, &p, fresh);
        form.follow_values(doc, false);
        form
    };
    run(&mut app, "cam.tools.add", json!({"tools": [tool("fm2", 1, "face_mill")]}));
    assert_eq!(form_for(&mut app, StrategyChoice::Face, StrategyChoice::Contour, true).tool, "em10", "an end mill's work");
    assert_eq!(form_for(&mut app, StrategyChoice::Face, StrategyChoice::Contour, false).tool, "fm2", "changed later: the tool stays");
    for fresh in [true, false] {
        let form = form_for(&mut app, StrategyChoice::Face, StrategyChoice::Drill, fresh);
        assert_eq!((form.tool.as_str(), form.spindle_rpm.as_str()), ("", ""));
        assert_eq!((form.hole_from.as_str(), form.hole_to.as_str()), ("", ""), "no hole size from a face mill");
        assert_eq!(form.command(&app.session.doc).unwrap_err(), tr!("ui.cam_op_need_tool"));
    }
    assert_ne!(no_tool_word(StrategyChoice::Drill), no_tool_word(StrategyChoice::Contour));
    run(&mut app, "cam.tools.add", json!({"tools": [tool("dr", 9, "drill")]}));
    for fresh in [true, false] {
        assert_eq!(form_for(&mut app, StrategyChoice::Face, StrategyChoice::Drill, fresh).tool, "dr");
    }
}

/// A saved Drill opened again has its holes' sizes, and a face left selected in the view is no click
/// for it (trial part, 2026-12-25: "Click the holes' round walls" over holes that were picked).
#[test]
fn a_saved_drill_opened_again_has_its_holes_and_their_sizes() {
    for strategy in [StrategyChoice::Drill, StrategyChoice::Bore, StrategyChoice::ThreadMill] {
        let (mut app, setup) = job();
        let p = program(&mut app);
        let mut form = OperationForm::new(&app.session.doc, &p, &setup, strategy);
        end_mill_picked(&app, &mut form);
        let holes = all_holes(&mut app, &form);
        form.geometry = vec![holes[0].0.clone()];
        measure(&mut app, &mut form);
        let (id, params) = form.command(&app.session.doc).unwrap();
        let op = run(&mut app, id, params.clone())["operation"].as_str().unwrap().to_string();
        let p = program(&mut app);
        let mut edit = OperationForm::edit(&app.session.doc, &p, &op).unwrap();
        let saved = (edit.top.clone(), edit.bottom.clone(), edit.geometry.clone());
        let selected = top(&app);
        run(&mut app, "select.set", json!({"items": [selected]}));
        assert!(!app.session.selection.is_empty());
        opened_again(&mut app, &mut edit);
        live_pick(&mut app, &mut edit, false);
        assert_eq!((edit.top.clone(), edit.bottom.clone(), edit.geometry.clone()), saved);
        assert_eq!((edit.note.as_deref(), edit.diameters.clone()), (None, vec![holes[0].clone()]), "{strategy:?}");
        refresh_shown(&app, &mut edit);
        assert!(edit.shown.rows[0].label.contains("8 mm"), "{}", edit.shown.rows[0].label);
        // Saved with nothing touched it is the toolpath it was.
        edit.follow_values(&app.session.doc, false);
        let (_, again) = edit.command(&app.session.doc).unwrap();
        assert_eq!(again["kind"], params["kind"], "{strategy:?}");
    }
}

/// A Drill saved with a face mill that could not get to one of its holes, opened again and given the
/// right drill: every hole picked is still picked, and all are drilled.
#[test]
fn a_hole_the_first_tool_could_not_reach_stays_picked_for_the_next_tool() {
    let (mut app, setup) = job();
    run(&mut app, "solid.cylinder", json!({"diameter": 8, "height": 20, "base": [32, 15, 0], "operation": "cut", "targets": ["Part"]}));
    run(&mut app, "solid.box", json!({"length": 10, "width": 30, "height": 32, "corner": [40, 0, 0], "operation": "new", "body_name": "Rib"}));
    run(&mut app, "cam.setup.update", json!({"setup": setup, "part_bodies": ["Part", "Rib"]}));
    let mut mill = end_mill();
    (mill["id"], mill["number"], mill["kind"], mill["diameter"]) = (json!("fm20"), json!(2), json!("face_mill"), json!(20.0));
    let mut drill = end_mill();
    (drill["id"], drill["number"], drill["kind"], drill["diameter"]) = (json!("dr8"), json!(3), json!("drill"), json!(8.0));
    drill["shaft_diameter"] = json!(8.0);
    drill["tip_angle"] = json!(118f64.to_radians());
    run(&mut app, "cam.tools.add", json!({"tools": [mill, drill]}));
    let p = program(&mut app);
    let mut form = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Drill);
    form.take_tool(&app.session.doc, &app.session.doc.manufacture.tool("fm20").unwrap().clone());
    holes_for_tool(&mut app, &mut form);
    let holes = all_holes(&mut app, &form);
    form.geometry = vec![holes[0].0.clone()];
    measure(&mut app, &mut form);
    add_holes(&mut app, &mut form, |d| (d - 8.0).abs() <= 0.001);
    let picked = form.geometry.clone();
    assert_eq!(picked.len(), 2);
    let (id, params) = form.command(&app.session.doc).unwrap();
    let op = run(&mut app, id, params)["operation"].as_str().unwrap().to_string();
    let drilled = |app: &mut SolveApp| {
        run(app, "cam.operation.generate", json!({"operation": op}));
        let t = run(app, "cam.toolpath", json!({"operation": op, "moves": false}));
        t["stats"]["holes"].as_u64().unwrap()
    };
    assert_eq!(drilled(&mut app), 1, "the face mill meets the rib at the other");
    let p = program(&mut app);
    let mut edit = OperationForm::edit(&app.session.doc, &p, &op).unwrap();
    opened_again(&mut app, &mut edit);
    live_pick(&mut app, &mut edit, false);
    edit.take_tool(&app.session.doc, &app.session.doc.manufacture.tool("dr8").unwrap().clone());
    holes_for_tool(&mut app, &mut edit);
    drop_covered(&mut app, None, &mut edit);
    live_pick(&mut app, &mut edit, false);
    assert_eq!(edit.geometry, picked);
    let (id, params) = edit.command(&app.session.doc).unwrap();
    run(&mut app, id, params);
    assert_eq!(drilled(&mut app), 2);
}

#[test]
fn holes_of_the_same_diameter_or_in_a_range_come_in_one_press() {
    let (mut app, setup) = job();
    // A second 8 mm hole and a 5 mm one beside the first.
    run(&mut app, "solid.cylinder", json!({"diameter": 8, "height": 20, "base": [8, 8, 0], "operation": "cut", "targets": ["Part"]}));
    run(&mut app, "solid.cylinder", json!({"diameter": 5, "height": 20, "base": [32, 8, 0], "operation": "cut", "targets": ["Part"]}));
    let p = program(&mut app);
    let mut form = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Drill);
    let holes = all_holes(&mut app, &form);
    assert_eq!(holes.len(), 3, "{holes:?}");
    let first = holes.iter().find(|(_, d)| (d - 8.0).abs() < 1e-6).unwrap().0.clone();
    form.geometry = vec![first];
    measure(&mut app, &mut form);
    assert_eq!(form.diameters.len(), 1);
    add_holes(&mut app, &mut form, |d| (d - 8.0).abs() <= 0.001);
    assert_eq!(form.geometry.len(), 2, "both 8 mm holes");
    // 4 to 6 mm brings the 5 mm hole as well.
    add_holes(&mut app, &mut form, |d| (4.0..=6.0).contains(&d));
    assert_eq!(form.geometry.len(), 3);
    refresh_shown(&app, &mut form);
    assert!(form.shown.rows.iter().any(|r| r.label.contains('5')), "{:?}", form.shown.rows.iter().map(|r| &r.label).collect::<Vec<_>>());
}

/// Holes picked by hand say nothing under By size; a drill really too big for one says so on that
/// hole's own row, and a tap drill in a hole drawn at the thread's inside diameter doesn't.
#[test]
fn a_drill_too_big_for_a_hole_is_said_on_its_row_alone() {
    let (mut app, setup) = job();
    run(&mut app, "solid.cylinder", json!({"diameter": 5, "height": 20, "base": [32, 8, 0], "operation": "cut", "targets": ["Part"]}));
    let p = program(&mut app);
    let mut form = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Drill);
    let drill = |app: &mut SolveApp, id: &str, size: f64| {
        let mut t = end_mill();
        (t["id"], t["number"], t["kind"], t["diameter"], t["shaft_diameter"]) = (json!(id), json!(7), json!("drill"), json!(size), json!(size));
        t["tip_angle"] = json!(118f64.to_radians());
        run(app, "cam.tools.add", json!({"tools": [t]}));
    };
    for (id, size) in [("just", 5.1), ("over", 5.6), ("far", 8.0)] {
        drill(&mut app, id, size);
    }
    add_holes(&mut app, &mut form, |_| true);
    assert_eq!((form.geometry.len(), form.note.as_deref()), (2, None), "nothing is said of holes that came in");
    refresh_shown(&app, &mut form);
    let mut marked = |id: &str| -> Vec<String> {
        form.tool = id.into();
        form.shown.rows.iter().filter_map(|r| drill_too_big(&app.session.doc, &form, r)).map(|(words, _)| words).collect()
    };
    assert_eq!(marked("just"), Vec::<String>::new());
    let over = marked("over");
    assert!(over.len() == 1 && over[0].contains("0.6 mm"), "{over:?}");
    assert_eq!(marked("far").len(), 1, "the 8 mm hole takes it");
    form.hole_chamfer = true;
    assert!(form.shown.rows.iter().all(|r| drill_too_big(&app.session.doc, &form, r).is_none()), "a chamfer of the holes is wider than them");
}

/// A .625 x .375 deep counterbore bored with a 1 in deep hole (Bill's check, 2026-12-23): the Bottom
/// box says each goes to its own until a depth is typed, and holes of one depth show it.
#[test]
fn a_bore_s_holes_each_go_to_their_own_bottom_until_one_is_typed() {
    const IN: f64 = 25.4;
    let mut s = Session::default();
    let mut go = |id: &str, p: Value| s.execute(id, &p).unwrap_or_else(|e| panic!("{id}: {e}"));
    go("document.units", json!({"units": "in"}));
    go("solid.box", json!({"length": 4, "width": 3, "height": 1, "corner": [0, 0, -IN], "body_name": "Part"}));
    for (x, radius, height) in [(1.0, 0.3125, 0.375), (2.0, 0.25, 1.0), (3.0, 0.25, 1.0)] {
        go(
            "solid.cylinder",
            json!({"radius": radius, "height": height, "base": [x * IN, IN, 0], "axis": [0, 0, -1], "operation": "cut", "targets": ["Part"]}),
        );
    }
    go("cam.tools.add", json!({"tools": [end_mill()]}));
    let setup = go("cam.setup.create", json!({"stock_around": {"side": 0.0, "top": 0.0, "bottom": 0.0}}))["setup"].as_str().unwrap().to_string();
    let mut app = SolveApp::new(s, Services::default());
    let p = program(&mut app);
    let mut form = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Bore);
    let holes = all_holes(&mut app, &form);
    let of = |d: f64| holes.iter().filter(|h| (h.1 / IN - d).abs() < 1e-6).map(|h| h.0.clone()).collect::<Vec<_>>();
    let (counterbore, through) = (of(0.625), of(0.5));
    assert_eq!((counterbore.len(), through.len()), (1, 2), "{holes:?}");
    let saved = |form: &OperationForm, app: &SolveApp| {
        let (_, params) = form.command(&app.session.doc).unwrap();
        let passes = &params["kind"]["passes"];
        (passes["bottom"].as_f64().unwrap() / IN, passes["height_refs"]["bottom"]["follows"] == json!(true), params)
    };
    let each = tr!("ui.cam_op_hint_each_hole");
    let deep = length_input::shown(&app.session.doc, -IN);

    // One depth: shown, and still each hole's own.
    form.geometry = through.clone();
    measure(&mut app, &mut form);
    assert_eq!(form.bottom, deep);
    assert!(saved(&form, &app).1);
    form.geometry.extend(counterbore);
    measure(&mut app, &mut form);
    assert_eq!((form.bottom.as_str(), form.bottom_text()), (each, deep.as_str()));
    let (bottom, own, params) = saved(&form, &app);
    assert!((bottom + 1.0).abs() < 1e-6 && own, "{params}");
    // Opened again it says the same.
    let op = run(&mut app, "cam.operation.create", params)["operation"].as_str().unwrap().to_string();
    let p = program(&mut app);
    let mut edit = OperationForm::edit(&app.session.doc, &p, &op).unwrap();
    measure(&mut app, &mut edit);
    assert_eq!(edit.bottom, each);
    // A typed one is every hole's, also when it is the deepest; cleared and left, back to their own.
    edit.bottom = "-1".into();
    measure(&mut app, &mut edit);
    let (bottom, own, _) = saved(&edit, &app);
    assert!((bottom + 1.0).abs() < 1e-6 && !own && edit.bottom == "-1");
    edit.bottom.clear();
    edit.drive_defaults(&app.session.doc);
    assert_eq!(edit.bottom, each);
    // Another type of toolpath gets the height, not the words, and keeps it as the form goes on,
    // whether the holes stay picked or not.
    for kind in [StrategyChoice::ThreadMill, StrategyChoice::Pocket] {
        let mut form = form.clone();
        form.switch_strategy(&app.session.doc, None, kind);
        assert_eq!(form.bottom, deep, "{kind:?}");
        form.follow_values(&app.session.doc, false);
        assert_eq!(form.bottom, deep, "{kind:?}");
    }
}

#[test]
fn speeds_and_feeds_show_rounded_and_save_exact() {
    let (mut app, setup) = job();
    run(&mut app, "document.units", json!({"units": "in"}));
    let mut t = end_mill();
    t["id"] = json!("odd");
    t["number"] = json!(4);
    t["presets"][0]["spindle_rpm"] = json!(3819.718634);
    t["presets"][0]["cutting_feed"] = json!(45.836624 * 25.4);
    t["presets"][0]["plunge_feed"] = json!(13.333333 * 25.4);
    run(&mut app, "cam.tools.add", json!({"tools": [t.clone()]}));
    let p = program(&mut app);
    let tool: Tool = serde_json::from_value(t).unwrap();
    let mut form = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Face);
    form.take_tool(&app.session.doc, &tool);
    assert_eq!((form.spindle_rpm.as_str(), form.cutting_feed.as_str(), form.plunge_feed.as_str()), ("3820", "45.8", "13.3"));
    let (_, params) = form.command(&app.session.doc).unwrap();
    let got = |k: &str| params[k].as_f64().unwrap();
    assert_eq!(
        (got("spindle_rpm"), got("cutting_feed"), got("plunge_feed")),
        (3819.718634, 45.836624 * 25.4, 13.333333 * 25.4),
        "left as shown: saved exact"
    );

    form.cutting_feed = "40".into();
    let (_, params) = form.command(&app.session.doc).unwrap();
    assert!((params["cutting_feed"].as_f64().unwrap() - 1016.0).abs() < 1e-9, "a typed feed is what was typed");
    assert_eq!(params["spindle_rpm"].as_f64(), Some(3819.718634));
}

/// Two feeds rounded to the same text each keep their own value, in one form and across forms. A
/// new 3D Adaptive's feed went back to the rounded one once another tool's looked the same, and
/// Save made its toolpath again (Bill's screen check, 2026-12-23).
#[test]
fn a_feed_that_looks_like_another_keeps_its_own_value() {
    let (mut app, setup) = job();
    run(&mut app, "document.units", json!({"units": "in"}));
    let tool = |id: &str, number: u32, rpm: f64, cutting: f64, plunge: f64| {
        let mut t = end_mill();
        (t["id"], t["number"]) = (json!(id), json!(number));
        let preset = &mut t["presets"][0];
        (preset["spindle_rpm"], preset["cutting_feed"], preset["plunge_feed"]) = (json!(rpm), json!(cutting * 25.4), json!(plunge * 25.4));
        t
    };
    let tools = [tool("one", 4, 3819.718634, 3.4377, 3.3511), tool("two", 5, 3820.2, 3.4211, 3.44)];
    run(&mut app, "cam.tools.add", json!({"tools": tools.clone()}));
    let p = program(&mut app);
    let doc = &app.session.doc;
    let forms = tools.map(|t| {
        let tool: Tool = serde_json::from_value(t).unwrap();
        let mut form = OperationForm::new(doc, &p, &setup, StrategyChoice::Face);
        form.take_tool(doc, &tool);
        (form, tool.presets[0].clone())
    });
    for (form, preset) in &forms {
        assert_eq!([&form.spindle_rpm, &form.cutting_feed, &form.plunge_feed], ["3820", "3.4", "3.4"]);
        let (_, params) = form.command(doc).unwrap();
        let got = |k: &str| params[k].as_f64().unwrap();
        assert_eq!([got("spindle_rpm"), got("cutting_feed"), got("plunge_feed")], [preset.spindle_rpm, preset.cutting_feed, preset.plunge_feed]);
    }
}

/// A free-form wall that isn't round says so, not only that a hole is wanted.
#[test]
fn a_wall_that_is_not_round_says_so_when_it_is_picked_as_a_hole() {
    let (mut app, setup) = job();
    run(&mut app, "sketch.create", json!({"plane": "XY"}));
    let half = [[1.0, 0.0], [1.0, 0.6], [0.5, 1.2], [-0.5, 1.2], [-1.0, 0.6], [-1.0, 0.0]];
    for turn in [1.0, -1.0] {
        let points = half.map(|[a, b]| [8.0 + 4.0 * a * turn, 8.0 + 4.0 * b * turn]);
        run(&mut app, "sketch.spline.control_point", json!({"points": points}));
    }
    run(&mut app, "sketch.finish", json!({}));
    run(&mut app, "solid.extrude", json!({"distance": 20.0, "operation": "cut"}));
    let p = program(&mut app);
    let wall = faces(&app).iter().position(|(_, s)| s.is_none()).expect("a free-form wall");
    for choice in [StrategyChoice::Drill, StrategyChoice::Bore] {
        let mut form = OperationForm::new(&app.session.doc, &p, &setup, choice);
        run(&mut app, "select.set", json!({"items": [{"type": "face", "body": "Part", "index": wall, "point": [0.0, 0.0, 0.0]}]}));
        live_pick(&mut app, &mut form, false);
        assert!(form.geometry.is_empty(), "{:?}", form.geometry);
        assert_eq!(form.note.as_deref(), Some(tr!("ui.cam_op_why_hole_not_round")));
    }
}

#[test]
fn a_drilled_holes_modelled_countersink_fills_the_chamfer_width() {
    let (mut app, setup) = job();
    run(&mut app, "solid.chamfer", json!({"edges": [[24, 15, 20]], "distance": 1.27, "body": "Part"}));
    let p = program(&mut app);
    let mut form = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Drill);
    form.hole_chamfer = true;
    // The round edge where the countersink meets the hole's wall stands for the hole.
    click_edge(&mut app, |q: &Vec3| ((q.x - 20.0).det_hypot(q.y - 15.0) - 4.0).abs() < 1e-6 && (q.z - 18.73).abs() < 1e-6);
    live_pick(&mut app, &mut form, false);
    assert_eq!(form.geometry.len(), 1, "{:?} {:?}", form.geometry, form.note);
    assert_eq!((form.hole_chamfer_by, form.hole_chamfer_size.as_str()), (0, "1.27 mm"), "the countersink's width out from the wall");
}

/// Theo's walk of a real plate, 2026-12-25: from above, a countersunk hole's wide rim and its
/// countersink are what there is to click, and neither took the hole.
#[test]
fn a_countersinks_wide_rim_and_its_cone_stand_for_the_hole() {
    let (mut app, setup) = job();
    run(&mut app, "solid.chamfer", json!({"edges": [[24, 15, 20]], "distance": 1.27, "body": "Part"}));
    // A boss with its top edge chamfered stands for no hole by its rim.
    run(&mut app, "solid.cylinder", json!({"radius": 3, "height": 4, "base": [8, 8, 20], "axis": [0, 0, 1], "operation": "join"}));
    run(&mut app, "solid.chamfer", json!({"edges": [[11, 8, 24]], "distance": 0.5, "body": "Part"}));
    let p = program(&mut app);
    let round = |x: f64, y: f64, r: f64, z: f64| move |q: &Vec3| ((q.x - x).det_hypot(q.y - y) - r).abs() < 1e-6 && (q.z - z).abs() < 1e-6;
    let cone = faces(&app)
        .iter()
        .position(|(_, s)| matches!(s, Some(FaceSurface::Cone { apex, .. }) if (apex.x - 20.0).abs() < 1e-6 && (apex.y - 15.0).abs() < 1e-6))
        .expect("the countersink");
    for choice in [StrategyChoice::Drill, StrategyChoice::Bore, StrategyChoice::ThreadMill] {
        let mut form = OperationForm::new(&app.session.doc, &p, &setup, choice);
        form.hole_chamfer = true;
        click_edge(&mut app, round(20.0, 15.0, 4.0, 18.73));
        live_pick(&mut app, &mut form, false);
        let narrow = std::mem::take(&mut form.geometry);
        assert_eq!(narrow.len(), 1, "{choice:?}: {:?}", form.note);
        click_edge(&mut app, round(20.0, 15.0, 5.27, 20.0));
        live_pick(&mut app, &mut form, false);
        assert_eq!(form.geometry, narrow, "{choice:?}: {:?}", form.note);
        if choice == StrategyChoice::Drill {
            assert_eq!(form.hole_chamfer_size, "1.27 mm");
        }
        // Clicked again, by its cone, it is taken out.
        run(&mut app, "select.set", json!({"items": [{"type": "face", "body": "Part", "index": cone, "point": [25.0, 15.0, 19.5]}]}));
        live_pick(&mut app, &mut form, false);
        assert!(form.geometry.is_empty(), "{choice:?}: {:?}", form.geometry);
        click_edge(&mut app, round(8.0, 8.0, 2.5, 24.0));
        live_pick(&mut app, &mut form, false);
        assert!(form.geometry.is_empty(), "{choice:?}, a boss's top: {:?}", form.geometry);
    }
}

/// Whether a Bore or a Thread Mill cuts a hole or a boss is read off the walls picked: nobody says it.
#[test]
fn the_picked_walls_say_whether_a_bore_cuts_holes_or_bosses() {
    let (mut app, setup) = job();
    // A boss as wide as the hole beside it, and an outside corner's round of that size.
    run(&mut app, "solid.cylinder", json!({"radius": 4, "height": 6, "base": [8, 8, 20], "axis": [0, 0, 1], "operation": "join"}));
    run(&mut app, "solid.fillet", json!({"edges": [[40, 30, 10]], "radius": 4, "body": "Part"}));
    let p = program(&mut app);
    let wall = |app: &SolveApp, x: f64, y: f64| {
        let along = |s: &Option<FaceSurface>| matches!(s, Some(FaceSurface::Cylinder { origin, .. }) if (origin.x - x).abs() < 1e-6 && (origin.y - y).abs() < 1e-6);
        faces(app).iter().position(|(_, s)| along(s)).expect("a round wall there")
    };
    let click = |app: &mut SolveApp, form: &mut OperationForm, x: f64, y: f64| {
        let index = wall(app, x, y);
        run(app, "select.set", json!({"items": [{"type": "face", "body": "Part", "index": index, "point": [x + 4.0, y, 15.0]}]}));
        live_pick(app, form, false);
    };
    let (hole, boss, corner) = ((20.0, 15.0), (8.0, 8.0), (36.0, 26.0));
    for choice in [StrategyChoice::Bore, StrategyChoice::ThreadMill] {
        let mut form = OperationForm::new(&app.session.doc, &p, &setup, choice);
        click(&mut app, &mut form, boss.0, boss.1);
        assert_eq!((form.internal, form.side_asked, form.geometry.len()), (false, false, 1), "{choice:?}: {:?}", form.note);
        // The other kind goes out again, with a word.
        click(&mut app, &mut form, hole.0, hole.1);
        assert_eq!((form.internal, form.geometry.len()), (false, 1), "{choice:?}");
        assert!(form.note.as_deref().is_some_and(|n| n.starts_with("Holes left out: 1.")), "{:?}", form.note);
        // By size, bosses come with a boss: not the hole, nor the corner's round.
        add_holes(&mut app, &mut form, |d| (d - 8.0).abs() < 1e-6);
        assert_eq!((form.internal, form.geometry.len()), (false, 1), "{choice:?}: {:?}", form.geometry);
        // Taken out, and a hole picked instead: it cuts holes.
        click(&mut app, &mut form, boss.0, boss.1);
        assert!(form.geometry.is_empty(), "{choice:?}");
        click(&mut app, &mut form, hole.0, hole.1);
        assert_eq!((form.internal, form.side_asked, form.geometry.len()), (true, false, 1), "{choice:?}: {:?}", form.note);
        add_holes(&mut app, &mut form, |d| (d - 8.0).abs() < 1e-6);
        assert_eq!(form.geometry.len(), 1, "{choice:?}: {:?}", form.geometry);
        // A piece of a round wall bowing out can be either: asked, and what is said stays.
        form.clear_picks();
        click(&mut app, &mut form, corner.0, corner.1);
        assert!(form.side_asked, "{choice:?}: {:?}", form.geometry);
        form.internal = false;
        read_side(&app, &mut form);
        assert!(!form.internal, "{choice:?}");
    }
    // Saved, and opened again.
    let mut form = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Bore);
    click(&mut app, &mut form, boss.0, boss.1);
    let (command, params) = form.command(&app.session.doc).unwrap();
    assert_eq!(params["kind"]["internal"], false);
    let saved = run(&mut app, command, params);
    let id = saved["operation"].as_str().unwrap().to_string();
    let open = |app: &mut SolveApp| {
        let p = program(app);
        let mut form = OperationForm::edit(&app.session.doc, &p, &id).unwrap();
        form.note = None;
        read_side(app, &mut form);
        form
    };
    assert_eq!(open(&mut app).note, None, "saved to cut what its walls are");
    // Saved the wrong way round: put right, with a word.
    let mut kind = serde_json::to_value(&app.session.doc.manufacture.setups[0].operations[0].kind).unwrap();
    kind["internal"] = json!(true);
    run(&mut app, "cam.operation.update", json!({"operation": id, "kind": kind}));
    let turned = open(&mut app);
    assert_eq!((turned.internal, turned.note.as_deref()), (false, Some(tr!("ui.cam_op_side_now_bosses"))));
    // A new Drill's holes by size are holes only.
    let form = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Drill);
    assert_eq!(all_holes(&mut app, &form).len(), 1, "{saved}");
}

/// What a cone in a hole stands for goes by where it is: a chamfered step's is the small hole's under
/// it and leaves the counterbore its own rim, a drill's point is nothing, and a countersink on the
/// far side counts in the setup it faces (Vera, 2026-12-25).
#[test]
fn a_cone_in_a_hole_stands_for_the_wall_under_it_alone() {
    let (mut app, first) = job();
    let drill = |app: &mut SolveApp, x: f64, r: f64, from: f64| {
        run(app, "solid.cylinder", json!({"radius": r, "height": 20.0 - from, "base": [x, 8, from], "operation": "cut", "targets": ["Part"]}));
    };
    drill(&mut app, 8.0, 1.5, 0.0);
    drill(&mut app, 8.0, 3.5, 12.0);
    run(&mut app, "solid.chamfer", json!({"edges": [[9.5, 8, 12]], "distance": 1, "body": "Part"}));
    drill(&mut app, 32.0, 2.0, 10.0);
    run(
        &mut app,
        "solid.cone",
        json!({"radius": 2, "height": 1.2, "base": [32, 8, 10], "axis": [0, 0, -1], "operation": "cut", "targets": ["Part"]}),
    );
    run(&mut app, "solid.chamfer", json!({"edges": [[24, 15, 0]], "distance": 1, "body": "Part"}));
    let over = json!({"part_bodies": ["Part"], "stock_around": {"side": 2.0},
        "wcs": {"origin": [0.0, 0.0, 0.0], "x_axis": [1.0, 0.0, 0.0], "z_axis": [0.0, 0.0, -1.0]}});
    let flipped = run(&mut app, "cam.setup.create", over)["setup"].as_str().unwrap().to_string();
    let p = program(&mut app);
    let cone = |app: &SolveApp, x: f64| {
        let is = |s: &Option<FaceSurface>| matches!(s, Some(FaceSurface::Cone { apex, .. }) if (apex.x - x).abs() < 1e-6);
        json!({"type": "face", "body": "Part", "index": faces(app).iter().position(|(_, s)| is(s)).unwrap(), "point": [0.0, 0.0, 0.0]})
    };
    // The radius of each wall the form lists.
    let walls = |app: &SolveApp, form: &OperationForm| -> Vec<f64> {
        let st = app.session.world_state().unwrap();
        let names = solidcraft_engine::doc::naming::face_names(st.body("Part").unwrap());
        let radius = |(n, (_, s)): (&String, (Sel, Option<FaceSurface>))| match s {
            Some(FaceSurface::Cylinder { radius, .. }) if form.geometry.contains(&format_geometry_ref("Part", n)) => {
                Some((radius * 1e3).round() / 1e3)
            }
            _ => None,
        };
        names.iter().zip(faces(app)).filter_map(radius).collect()
    };
    let taken = |app: &mut SolveApp, setup: &str| {
        let mut form = OperationForm::new(&app.session.doc, &p, setup, StrategyChoice::Drill);
        live_pick(app, &mut form, false);
        (form.geometry.len(), walls(app, &form))
    };
    let ring = |x: f64, y: f64, r: f64, z: f64| move |q: &Vec3| ((q.x - x).det_hypot(q.y - y) - r).abs() < 1e-6 && (q.z - z).abs() < 1e-6;
    let click = |app: &mut SolveApp, item: Value| run(app, "select.set", json!({"items": [item]}));

    let step = cone(&app, 8.0);
    click(&mut app, step);
    assert_eq!(taken(&mut app, &first), (1, vec![1.5]), "the step's cone");
    click_edge(&mut app, ring(8.0, 8.0, 3.5, 12.0));
    assert_eq!(taken(&mut app, &first), (1, vec![3.5]), "the counterbore's own rim");
    let point = cone(&app, 32.0);
    click(&mut app, point);
    assert_eq!(taken(&mut app, &first).0, 0, "a drill's point");
    let far = cone(&app, 20.0);
    click(&mut app, far);
    assert_eq!(taken(&mut app, &flipped), (1, vec![4.0]), "a countersink the turned setup faces");
    click_edge(&mut app, ring(20.0, 15.0, 5.0, 0.0));
    assert_eq!(taken(&mut app, &flipped), (1, vec![4.0]), "its wide rim");
}

#[test]
fn a_new_3d_operation_cuts_to_the_parts_bottom_and_inch_heights_start_round() {
    let (mut app, setup) = job();
    run(&mut app, "document.units", json!({"units": "in"}));
    let p = program(&mut app);
    let mut form = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Adaptive3d);
    // Stock given as a body has no top or bottom of its own: the part's are used.
    form.take_heights(&app.session.doc, &json!({"items": [], "part_top": 0.0, "part_bottom": -25.4, "stock_top": null, "stock_bottom": null}));
    assert_eq!((form.top.as_str(), form.bottom.as_str()), ("0 in", "-1 in"));
    assert_eq!((form.clearance.as_str(), form.retract.as_str()), ("0.4 in", "0.2 in"), "round in inches, not 10 mm and 5 mm converted");
    // A real measure of the job's part gives its bottom too.
    measure(&mut app, &mut form);
    assert_eq!(form.bottom, "0 in", "the part's bottom at Z0 of this job");
    assert_eq!(form.top, crate::length_input::shown(&app.session.doc, 21.0), "the stock's top");
}

/// Generate while the form is open (George, 2026-12-09): the form gives its unsaved operation,
/// nothing written; an edited operation keeps its id, so OK reuses what was made.
#[test]
fn the_form_gives_its_unsaved_operation_for_a_live_toolpath() {
    let (mut app, setup) = job();
    let p = program(&mut app);
    let mut form = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Face);
    let before = app.session.work_revision();
    let (s, op) = form.draft(&app.session.doc, &p).expect("a new face reads");
    assert_eq!(app.session.work_revision(), before, "drafting writes nothing");
    assert_eq!((s.as_str(), op.id.as_str(), op.tool.as_str()), (setup.as_str(), "draft", form.tool.as_str()));
    form.cutting_feed = "nonsense".into();
    assert!(form.draft(&app.session.doc, &p).is_none(), "a value that doesn't read gives no draft");
    form.cutting_feed = "500".into();
    let (_, params) = form.command(&app.session.doc).unwrap();
    let id = run(&mut app, "cam.operation.create", params)["operation"].as_str().unwrap().to_string();
    let p = program(&mut app);
    let mut edit = OperationForm::edit(&app.session.doc, &p, &id).unwrap();
    edit.cutting_feed = "250".into();
    let (_, op) = edit.draft(&app.session.doc, &p).unwrap();
    assert_eq!(op.id, id);
    assert!((op.cutting_feed - 250.0).abs() < 1e-9, "{}", op.cutting_feed);
}

/// A typed value may use the operation's tool's sizes (George, 2026-12-09: "I use the parameter
/// flute length a lot when programming"). Bare numbers beside them are in the design's unit.
#[test]
fn a_typed_value_can_use_the_tools_flute_length_and_diameter() {
    use solidcraft_engine::doc::expr::Kind;
    let (mut app, _) = job();
    run(&mut app, "document.units", json!({"units": "in"}));
    let doc = &app.session.doc;
    let tool = doc.manufacture.tool("em10");
    let read = |text: &str| eval_with_tool(doc, tool, text, Kind::Length).unwrap_or(f64::NAN);
    assert!((read("-flute") + 22.0).abs() < 1e-9, "flute is the 22 mm flute length");
    assert!((read("-flute + .02") - (-22.0 + 0.02 * 25.4)).abs() < 1e-9, ".02 beside a tool word is inches");
    assert!((read("dia * 0.4") - 4.0).abs() < 1e-9, "40% of the 10 mm diameter");
    assert!((read("-tool_fluteLength") + 22.0).abs() < 1e-9);
    assert!((read("0.5") - 12.7).abs() < 1e-9, "a plain number reads as before");
    let missing = eval_with_tool(doc, tool, "-pitch", Kind::Length).unwrap_err().to_string();
    assert!(missing.contains("this tool has no pitch"), "never a depth of 0: {missing}");
    assert!(eval_with_tool(doc, None, "-flute", Kind::Length).is_err(), "no tool, no flute");
    for (typed, mm) in [("-flute length", -22.0), ("diameter / 2", 5.0), ("Diameter", 10.0), ("1/2", 12.7), ("3*.125", 9.525), ("1 1/2", 38.1)] {
        assert!((read(typed) - mm).abs() < 1e-9, "{typed}: {}", read(typed));
    }
    let out = tool.unwrap().body_length;
    assert!(out > 0.0 && (read("stick-out") - out).abs() < 1e-9 && (read("stickout - flute") - (out - 22.0)).abs() < 1e-9);
}

/// A parameter of the design's own called `diameter` is that one; the tool's is then offered, and
/// read, in its long spelling.
#[test]
fn a_design_parameter_named_like_a_tool_size_is_the_designs() {
    use solidcraft_engine::doc::expr::Kind;
    let (mut app, _) = job();
    run(&mut app, "parameters.add", json!({"name": "diameter", "expression": "3 mm"}));
    let doc = &app.session.doc;
    let tool = doc.manufacture.tool("em10");
    let read = |text: &str| eval_with_tool(doc, tool, text, Kind::Length).unwrap_or(f64::NAN);
    assert_eq!((read("diameter"), read("tool_diameter"), read("dia"), read("tool diameter")), (3.0, 10.0, 10.0, 10.0));
    let offered: Vec<_> = tool_suggestions(doc, tool.unwrap()).into_iter().map(|s| s.shown.text).collect();
    assert!(offered.contains(&"tool_diameter".to_string()) && !offered.contains(&"diameter".to_string()), "{offered:?}");
}

/// The list under a toolpath's box has its tool's sizes with their values, beside the design's
/// parameters, and a box anywhere else doesn't.
#[test]
fn a_tools_sizes_are_listed_while_a_name_is_typed() {
    let (mut app, _) = job();
    run(&mut app, "document.units", json!({"units": "in"}));
    run(&mut app, "parameters.add", json!({"name": "flat_depth", "expression": "0.5 in"}));
    let ctx = crate::fonts::test_context();
    crate::params_dialog::publish(&mut app, &ctx);
    let sizes = || tool_suggestions(&app.session.doc, app.session.doc.manufacture.tool("em10").unwrap());
    let listed = |word: &str, sizes: Vec<crate::params_dialog::ToolSuggestion>| {
        let mut out = Vec::new();
        let mut frame = ctx.run_ui(egui::RawInput::default(), |ui| {
            out = crate::params_dialog::with_tool_sizes(ui, sizes.clone(), |ui| crate::params_dialog::suggestions(ui.ctx(), word));
        });
        frame.textures_delta.clear();
        out.into_iter().map(|s| (s.text, s.kind, s.detail)).collect::<Vec<_>>()
    };
    let found = listed("fl", sizes());
    assert_eq!(found[0], ("flute_length".into(), "tool".into(), "0.8661 in".into()));
    assert!(found.iter().any(|(text, kind, _)| text == "flat_depth" && kind == "parameter"), "{found:?}");
    assert_eq!(listed("dia", sizes())[0].0, "diameter");
    assert_eq!(listed("flute l", sizes()).len(), 1);
    assert!(listed("flute length", sizes()).iter().all(|(_, kind, _)| kind == "tool"));
    assert!(listed("fl", Vec::new()).iter().all(|(_, kind, _)| kind != "tool"), "only in the toolpath's own boxes");
}

/// Typed in the open form, "flute l" and Enter puts the size's name in the box, and it reads.
#[test]
fn a_tool_size_is_picked_from_the_list_in_the_open_form() {
    let (app, setup) = job();
    let mut h = crate::scenario::Harness::new();
    *h.app = app;
    h.app.home.open = false;
    crate::manufacture_window::open(&mut h.app);
    let p = program(&mut h.app);
    let form = OperationForm::new(&h.app.session.doc, &p, &setup, StrategyChoice::Pocket);
    h.app.manufacture.as_mut().expect("window open").form = Some(crate::manufacture_window::Form::Operation(Box::new(form)));
    h.settle();
    let stepdown = |h: &crate::scenario::Harness| match &h.app.manufacture.as_ref().expect("window open").form {
        Some(crate::manufacture_window::Form::Operation(f)) => f.stepdown.clone(),
        _ => panic!("the form is open"),
    };
    let mut row = h.widget(tr!("ui.cam_op_stepdown")).expect("the Stepdown box");
    for _ in 0..40 {
        if row[1] < 700.0 {
            break;
        }
        h.call("ui.scroll", json!({"x": row[0], "y": 600.0, "delta": -80}));
        h.frames(20);
        row = h.widget(tr!("ui.cam_op_stepdown")).expect("the Stepdown box");
    }
    h.run(&json!([{"click": row}, {"key": "A", "ctrl": true}, {"text": "flute l"}])).unwrap();
    h.frames(3);
    assert_eq!(stepdown(&h), "flute l");
    assert_eq!(crate::expression_complete::popup_state(&h.ctx), Some((1, true)));
    h.run(&json!([{"key": "Enter"}])).unwrap();
    h.frames(3);
    assert_eq!(stepdown(&h), "flute_length");
    let doc = &h.app.session.doc;
    let Some(crate::manufacture_window::Form::Operation(f)) = &h.app.manufacture.as_ref().expect("window open").form else {
        panic!("the form is open")
    };
    let tool = doc.manufacture.tool(&f.tool).expect("a tool");
    assert!((f.eval(doc, &f.stepdown, ValueKind::Length).unwrap() - tool.flute_length).abs() < 1e-9);
}

/// "Pick on the model" under a height: one click sets it, exact, and the toolpaths are hidden
/// while the form waits for the click (George, 2026-12-09).
#[test]
fn a_height_picked_on_the_model_hides_the_toolpaths_meanwhile() {
    let (mut app, setup) = job();
    let p = program(&mut app);
    let mut form = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Pocket);
    let mm = |doc: &solidcraft_engine::doc::Document, text: &str| {
        crate::length_input::eval(doc, text, solidcraft_engine::doc::expr::Kind::Length).unwrap_or(f64::NAN)
    };

    form.pick_into = PickInto::Height(HeightPick::Top);
    app.session.selection = vec![top(&app)];
    live_pick(&mut app, &mut form, false);
    assert_eq!(form.pick_into, PickInto::Geometry, "one click, then back to the geometry");
    assert!(form.geometry.is_empty(), "a height click picks no geometry");

    form.pick_into = PickInto::Height(HeightPick::Bottom);
    click_edge(&mut app, |q: &Vec3| q.y.abs() < 1e-9 && q.z.abs() < 1e-9);
    live_pick(&mut app, &mut form, false);
    let doc = &app.session.doc;
    assert!((mm(doc, &form.top) - mm(doc, &form.bottom) - 20.0).abs() < 1e-6, "{} to {}: the 20 mm block", form.top, form.bottom);

    let ctx = egui::Context::default();
    assert!(!crate::manufacture_toolpath_view::picking_on_model(&ctx));
    crate::manufacture_toolpath_view::hide_while_picking(&ctx);
    assert!(crate::manufacture_toolpath_view::picking_on_model(&ctx), "hidden while the pick waits");
    assert!(crate::manufacture_toolpath_view::drawn_toolpaths(&app, &ctx).is_empty());
}

/// "Pick on the model" at Pass angle: one click on an edge or a face says which way the passes run
/// (George, 2026-12-25); one that gives no way leaves the angle and waits for another.
#[test]
fn the_pass_angle_is_picked_on_the_model() {
    let (mut app, setup) = job();
    let p = program(&mut app);
    let mut form = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Parallel);
    let was = form.parallel_angle.clone();
    form.pick_into = PickInto::PassAngle;
    // An edge standing up.
    click_edge(&mut app, |q: &Vec3| q.x.abs() < 1e-9 && q.y.abs() < 1e-9);
    live_pick(&mut app, &mut form, false);
    assert!(form.pick_into == PickInto::PassAngle && form.parallel_angle == was);
    assert_eq!(form.note.as_deref(), Some(tr!("ui.cam_op_angle_need_pick")));
    // One along Y.
    click_edge(&mut app, |q: &Vec3| q.x.abs() < 1e-9 && q.z.abs() < 1e-9);
    live_pick(&mut app, &mut form, false);
    assert!(form.pick_into == PickInto::Geometry && form.note.is_none() && form.geometry.is_empty());
    assert_eq!(form.parallel_angle, "90 deg");
}

/// A height cleared and left goes back to what the picks give; one being typed in stays as it is
/// (George, 2026-12-25: an empty Bottom height while it waited for a click).
#[test]
fn a_height_left_blank_is_filled_again() {
    let (mut app, setup) = job();
    let p = program(&mut app);
    for kind in [StrategyChoice::Pocket, StrategyChoice::Adaptive3d, StrategyChoice::Face] {
        let mut form = OperationForm::new(&app.session.doc, &p, &setup, kind);
        form.take_heights(&app.session.doc, &json!({"items": [], "part_top": 20.0, "part_bottom": 0.0, "stock_top": 21.0, "stock_bottom": 0.0}));
        form.follow_values(&app.session.doc, false);
        let was = (form.top.clone(), form.bottom.clone());
        assert!(!was.0.is_empty() && !was.1.is_empty(), "{kind:?}: {was:?}");
        (form.top, form.bottom) = Default::default();
        form.follow_values(&app.session.doc, true);
        assert!(form.top.is_empty() && form.bottom.is_empty(), "{kind:?}: someone is typing");
        form.follow_values(&app.session.doc, false);
        assert_eq!((form.top.clone(), form.bottom.clone()), was, "{kind:?}");
        // A typed one is kept.
        form.bottom = "3".into();
        form.follow_values(&app.session.doc, false);
        assert_eq!(form.bottom, "3", "{kind:?}");
    }
    // With its picks taken away, it is the part's bottom, not theirs.
    let mut form = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Pocket);
    let shown = |mm: f64| length_input::shown(&app.session.doc, mm);
    for (items, bottom) in [(json!([{"z_min": 12.0, "z_max": 20.0}]), 12.0), (json!([]), 0.0)] {
        form.take_heights(&app.session.doc, &json!({"items": items, "part_top": 20.0, "part_bottom": 0.0, "stock_top": 21.0, "stock_bottom": 0.0}));
        form.bottom.clear();
        form.follow_values(&app.session.doc, false);
        assert_eq!(form.bottom, shown(bottom));
    }
}

/// Every 3D finishing stepover shows the cusp height it leaves, and typing a height sets the
/// stepover that leaves it (George, 2026-12-09). A flat end leaves none.
#[test]
fn a_cusp_height_follows_the_stepover_and_typing_one_sets_it() {
    use crate::length_input;
    use solidcraft_engine::doc::expr::Kind;
    let (app, _) = job();
    let doc = &app.session.doc;
    let ctx = egui::Context::default();
    let mm = |text: &str| length_input::eval(doc, text, Kind::Length).unwrap_or(f64::NAN);
    let ball = Some(3.175);
    let frame = |rho: Option<f64>, spacing: &mut String, cusp: &mut String, typed: &mut bool| {
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| cusp_row(doc, ui, rho, spacing, cusp, typed, Cusp::Floors));
        out.textures_delta.clear();
    };
    let (mut spacing, mut cusp, mut typed) = (length_input::shown(doc, 1.0), String::new(), false);
    frame(ball, &mut spacing, &mut cusp, &mut typed);
    let want = solidcraft_cam_library::cusp::height(3.175, 1.0).unwrap_or_default();
    assert!((mm(&cusp) - want).abs() < 1e-6, "{cusp} for a 1 mm stepover");

    cusp = length_input::shown(doc, 0.01);
    typed = true;
    frame(ball, &mut spacing, &mut cusp, &mut typed);
    let want = solidcraft_cam_library::cusp::spacing(3.175, 0.01).unwrap_or_default();
    assert!((mm(&spacing) - want).abs() < 1e-6, "{spacing} for a 0.01 mm cusp");
    assert!(typed, "the typed height keeps leading");

    frame(None, &mut spacing, &mut cusp, &mut typed);
    assert!(!typed, "a flat end has no cusp to lead with");
    assert!((mm(&spacing) - want).abs() < 1e-6, "a flat end leaves the stepover as it was");
}

/// A form's step box and the cusp height box beside it.
type StepAndCusp = fn(&mut OperationForm) -> (&mut String, &mut String);

/// Tabs to the step's box, or to the cusp height's (`height`), told by the stray letter that lands
/// in it, and types `text` over what it holds, a key a frame.
fn type_over(frame: &mut dyn FnMut(&mut OperationForm, Vec<egui::Event>), form: &mut OperationForm, pair: StepAndCusp, height: bool, text: &str) {
    let press =
        |k, modifiers| [true, false].map(|pressed| egui::Event::Key { key: k, physical_key: None, pressed, repeat: false, modifiers }).to_vec();
    for _ in 0..200 {
        frame(form, press(egui::Key::Tab, egui::Modifiers::NONE));
        frame(form, vec![]);
        frame(form, vec![egui::Event::Text("q".into())]);
        let (step, cusp) = pair(form);
        let here = if height { cusp } else { step }.contains('q');
        if !here {
            frame(form, press(egui::Key::Backspace, egui::Modifiers::NONE));
            continue;
        }
        frame(form, press(egui::Key::A, egui::Modifiers::COMMAND));
        frame(form, press(egui::Key::Backspace, egui::Modifiers::NONE));
        for c in text.chars() {
            frame(form, vec![egui::Event::Text(c.to_string())]);
        }
        frame(form, vec![]);
        frame(form, vec![]);
        return;
    }
    panic!("{:?}: no box to type in, height {height}", form.strategy);
}

/// George (2026-12-23, Steep and Shallow): "it wouldn't let me adjust the cusp height only the
/// step I should be able to do either". Typed key by key in the open form, whichever of the two is
/// typed stays as typed and the other follows. An emptied height is filled again once left.
#[test]
fn a_cusp_height_or_its_step_can_be_typed_in_every_finishing_form() {
    use crate::length_input;
    use solidcraft_engine::doc::expr::Kind;
    let (mut app, setup) = job();
    let mut ball = end_mill();
    ball["id"] = json!("ball");
    ball["kind"] = json!("ball_end_mill");
    ball["diameter"] = json!(6.35);
    ball["corner_radius"] = json!(3.175);
    run(&mut app, "cam.tools.add", json!({"tools": [ball]}));
    run(&mut app, "document.units", json!({"units": "in"}));
    let p = program(&mut app);
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(420.0, 3000.0));
    let floors: StepAndCusp = |f| (&mut f.stepover, &mut f.cusp);
    let walls: StepAndCusp = |f| (&mut f.stepdown, &mut f.wall_cusp);
    let doc = app.session.doc.clone();
    let inches = |text: &str| length_input::eval(&doc, text, Kind::Length).unwrap_or(f64::NAN) / 25.4;
    let height = |step: f64| solidcraft_cam_library::cusp::height(0.125, step).unwrap();
    let step = |height: f64| solidcraft_cam_library::cusp::spacing(0.125, height).unwrap();
    for (choice, pair) in [
        (StrategyChoice::SteepShallow, floors),
        (StrategyChoice::SteepShallow, walls),
        (StrategyChoice::Contour3d, walls),
        (StrategyChoice::Parallel, floors),
        (StrategyChoice::Flow, floors),
        (StrategyChoice::Blend, floors),
    ] {
        let mut form = OperationForm::new(&doc, &p, &setup, choice);
        form.tool = "ball".into();
        form.radial_stock = "0".into();
        let ctx = egui::Context::default();
        let mut frame = |form: &mut OperationForm, events: Vec<egui::Event>| {
            let (mut run, mut error) = (None, None);
            let mut out = ctx.run_ui(egui::RawInput { screen_rect: Some(screen), events, ..Default::default() }, |ui| {
                show(&mut app, ui, &p, form, &mut run, &mut error);
            });
            out.textures_delta.clear();
        };
        frame(&mut form, vec![]);
        frame(&mut form, vec![]);
        for typed in [".0005", ".0002"] {
            type_over(&mut frame, &mut form, pair, true, typed);
            let (at, cusp) = pair(&mut form);
            assert_eq!(cusp, typed, "{choice:?}: the height stays as typed");
            assert!((inches(at) - step(inches(typed))).abs() < 1e-5, "{choice:?}: {at} for a {typed} height");
            // The step typed over it leads again.
            type_over(&mut frame, &mut form, pair, false, ".015");
            let (at, cusp) = pair(&mut form);
            assert_eq!(at, ".015", "{choice:?}: the step stays as typed");
            assert!((inches(cusp) - height(0.015)).abs() < 1e-6, "{choice:?}: {cusp} for a .015 step");
        }
        type_over(&mut frame, &mut form, pair, true, "");
        assert_eq!(pair(&mut form).1, "", "{choice:?}: empty while the cursor is in it");
        // Tab, straight into the next box.
        let tab = [true, false].map(|pressed| egui::Event::Key {
            key: egui::Key::Tab,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        });
        frame(&mut form, tab.to_vec());
        frame(&mut form, vec![]);
        frame(&mut form, vec![]);
        let (at, cusp) = pair(&mut form);
        assert!((inches(cusp) - height(inches(at))).abs() < 1e-6, "{choice:?}: {cusp} for a {at} step once left");
    }
}

/// "Twice a typed depth didn't stick; typing slower did" (trial part run, 2026-12-25). A depth typed
/// all at once stays, with the Tab right behind it, a click in the next box, or a click on the part,
/// which fills the heights in again while the box still has the keyboard.
#[test]
fn a_depth_typed_fast_stays_whatever_comes_right_behind_it() {
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Next {
        Tab,
        Box,
        Part,
    }
    let (mut app, setup) = job();
    run(&mut app, "document.units", json!({"units": "in"}));
    let p = program(&mut app);
    let doc = app.session.doc.clone();
    let all: Vec<Sel> = faces(&app).into_iter().map(|(f, _)| f).collect();
    let picks = |app: &SolveApp, choice| {
        let st = app.session.world_state().unwrap();
        let (sel, of) = match choice {
            StrategyChoice::Contour => (level_edges(app, &setup), Geometry::Edges),
            StrategyChoice::Bore => (all.clone(), Geometry::Holes),
            _ => (vec![top(app)], Geometry::Floors),
        };
        refs_from_selection(&wcs(app, &st, &setup), &sel, of).refs
    };
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(420.0, 3000.0));
    let heights: StepAndCusp = |f| (&mut f.top, &mut f.bottom);
    let key = |key, modifiers| [true, false].map(|pressed| egui::Event::Key { key, physical_key: None, pressed, repeat: false, modifiers });
    for choice in [StrategyChoice::Contour, StrategyChoice::Pocket, StrategyChoice::Face, StrategyChoice::Bore, StrategyChoice::Adaptive] {
        let refs = picks(&app, choice);
        assert!(!refs.is_empty(), "{choice:?} has something to pick");
        for (bottom, next) in [false, true].into_iter().flat_map(|b| [Next::Tab, Next::Box, Next::Part].map(|n| (b, n))) {
            let mut form = OperationForm::new(&doc, &p, &setup, choice);
            let ctx = egui::Context::default();
            let mut frame = |form: &mut OperationForm, events: Vec<egui::Event>| {
                solidcraft_ui_registry::clear_handles();
                let (mut run, mut error) = (None, None);
                let mut out = ctx.run_ui(egui::RawInput { screen_rect: Some(screen), events, ..Default::default() }, |ui| {
                    show(&mut app, ui, &p, form, &mut run, &mut error);
                });
                out.textures_delta.clear();
            };
            frame(&mut form, vec![]);
            // Into the box, then everything in one frame, as a quick hand on a slow frame has it.
            type_over(&mut frame, &mut form, heights, bottom, ".1");
            let mut typed = key(egui::Key::A, egui::Modifiers::COMMAND).to_vec();
            typed.extend(".3125".chars().map(|c| egui::Event::Text(c.to_string())));
            if next == Next::Tab {
                typed.extend(key(egui::Key::Tab, egui::Modifiers::NONE));
            }
            frame(&mut form, typed);
            match next {
                Next::Tab => {}
                // A frame of its own: the app holds a click behind typing back that long
                // (`hold_click_after_typing`).
                Next::Box => {
                    let row = format!("dialog:control:{}", if bottom { tr!("ui.cam_op_top") } else { tr!("ui.cam_op_bottom") });
                    let pos = solidcraft_ui_registry::rect_of(&row).expect("the other height is drawn").center();
                    let button =
                        |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
                    frame(&mut form, vec![egui::Event::PointerMoved(pos), button(true), button(false)]);
                    frame(&mut form, vec![egui::Event::Text("q".into())]);
                    let (top, foot) = heights(&mut form);
                    assert!(if bottom { top } else { foot }.contains('q'), "{choice:?}: the next box has the keyboard");
                }
                Next::Part => form.geometry.clone_from(&refs),
            }
            // What the form fills in is worked out anew.
            form.measured = false;
            (0..4).for_each(|_| frame(&mut form, vec![]));
            let (top, foot) = heights(&mut form);
            assert_eq!(if bottom { foot } else { top }, ".3125", "{choice:?}, bottom {bottom}, then {next:?}");
        }
    }
}

/// The built-in shop defaults are the numbers a new form started with before the shop file
/// existed, in an inch design, for every type: seeding from them changes nothing (Verify Vera on
/// #416).
#[test]
fn the_built_in_shop_defaults_seed_the_same_form_as_before() {
    let (mut app, setup) = job();
    run(&mut app, "document.units", json!({"units": "in"}));
    let p = program(&mut app);
    for choice in StrategyChoice::ALL {
        let plain = OperationForm::new(&app.session.doc, &p, &setup, *choice);
        let mut seeded = plain.clone().seeded(&app.session.doc, &p, Some(solidcraft_cam_library::shop_defaults::ShopDefaults::default()));
        assert!(seeded.shop.is_some());
        seeded.shop = None;
        assert_eq!(format!("{seeded:?}"), format!("{plain:?}"), "{choice:?}");
    }
}

/// A shop file's values show in a new form, are sent as the numbers shown, and a saved operation
/// keeps them when the file changes.
#[test]
fn a_new_operation_starts_from_the_shops_file_and_sends_what_it_shows() {
    let folder = solidcraft_engine::io::vfs::temp_dir().join(format!("sc-op-shop-defaults-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).unwrap();
    let (mut app, setup) = job();
    assert!(crate::manufacture_window::shop_defaults(&mut app).is_none(), "no folder: built-ins");
    app.preferences.cam_tool_library = folder.to_string_lossy().into_owned();
    assert!(crate::manufacture_window::shop_defaults(&mut app).is_none(), "no file yet: built-ins");

    let mut d = solidcraft_cam_library::shop_defaults::ShopDefaults {
        clearance_above: 15.0,
        retract_above: 3.0,
        ramp_angle: 2.0,
        engrave_feed: 500.0,
        ..Default::default()
    };
    let folder_text = app.preferences.cam_tool_library.clone();
    run(&mut app, "cam.shop_defaults.save", json!({"folder": folder_text, "defaults": d, "base": null}));
    crate::manufacture_window::forget_shop_defaults();
    let shop = crate::manufacture_window::shop_defaults(&mut app);
    assert_eq!(shop.as_ref(), Some(&d));

    let p = program(&mut app);
    let mut form = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Pocket).seeded(&app.session.doc, &p, shop.clone());
    assert_eq!((form.clearance.as_str(), form.retract.as_str()), ("36 mm", "24 mm"), "21 mm top + the shop's");
    assert_eq!(form.ramp_angle, "2 deg");
    let st = app.session.world_state().unwrap();
    form.geometry = refs_from_selection(&wcs(&app, &st, &setup), &[top(&app)], Geometry::Floors).refs;
    form.bottom = "12 mm".into();
    form.ramp = true;
    let (id, params) = form.command(&app.session.doc).unwrap();
    assert_eq!(params["kind"]["passes"]["clearance_height"], 36.0, "{params}");
    assert!((params["kind"]["passes"]["ramp_angle"].as_f64().unwrap() - 2f64.to_radians()).abs() < 1e-12);
    run(&mut app, id, params);

    let engrave = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Engrave).seeded(&app.session.doc, &p, shop);
    assert_eq!(engrave.cutting_feed, "500");

    // Another file afterwards: the saved operation keeps what it was sent.
    d.clearance_above = 40.0;
    let base = run(&mut app, "cam.shop_defaults", json!({"folder": folder_text}))["sha256"].clone();
    run(&mut app, "cam.shop_defaults.save", json!({"folder": folder_text, "defaults": d, "base": base}));
    let p = program(&mut app);
    assert_eq!(p["setups"][0]["operations"][0]["kind"]["passes"]["clearance_height"], 36.0);
    let _ = std::fs::remove_dir_all(&folder);
}

/// A new lead follows the tool at the shop's share of its diameter (Verify Vera on #462); the
/// file's fixed lead radius seeds nothing.
#[test]
fn a_new_leads_radius_is_the_shops_share_of_the_tools_diameter() {
    let (mut app, setup) = job();
    let p = program(&mut app);
    let plain = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Contour);
    assert_eq!(plain.lead_radius, "2.5 mm", "a quarter of the 10 mm tool");
    let shop = solidcraft_cam_library::shop_defaults::ShopDefaults { lead_radius_of_diameter: 0.5, lead_radius: 7.0, ..Default::default() };
    let mut form = plain.seeded(&app.session.doc, &p, Some(shop));
    assert_eq!(form.lead_radius, "5 mm", "half the diameter; the fixed 7 mm is not used");
    let tool = program_of(&p).tool("em10").cloned();
    form.switch_strategy(&app.session.doc, tool.as_ref(), StrategyChoice::Pocket);
    form.switch_strategy(&app.session.doc, tool.as_ref(), StrategyChoice::Contour);
    assert_eq!(form.lead_radius, "5 mm");
}

/// A new 2D Chamfer leads on and off by its tool's size (George, 2026-12-07); one saved with no
/// leads, or with its own, keeps them when it is opened and saved again.
#[test]
fn a_new_chamfer_leads_on_and_off_and_a_saved_one_keeps_what_it_had() {
    let (mut app, setup) = job();
    let p = program(&mut app);
    let mut form = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Chamfer);
    end_mill_picked(&app, &mut form);
    click_edge(&mut app, |q| q.y.abs() < 1e-9 && (q.z - 20.0).abs() < 1e-9);
    live_pick(&mut app, &mut form, false);
    let leads = form.kind(&app.session.doc).unwrap()["leads"].clone();
    assert!((leads["radius"].as_f64().unwrap() - 2.5).abs() < 1e-9 && leads["lead_out"] == json!(true), "{leads}");
    let (id, mut params) = form.command(&app.session.doc).unwrap();
    for own in [json!(null), json!({"radius": 1.25, "sweep": 1.5, "straight": 0.0, "lead_out": false})] {
        params["kind"]["leads"] = own.clone();
        let op = run(&mut app, id, params.clone())["operation"].as_str().unwrap().to_string();
        let p = program(&mut app);
        let again = OperationForm::edit(&app.session.doc, &p, &op).unwrap();
        assert_eq!(again.kind(&app.session.doc).unwrap()["leads"], own);
        // Another radius typed is the one saved.
        let mut typed = again.clone();
        typed.lead_radius = "2 mm".into();
        assert_eq!(typed.kind(&app.session.doc).unwrap()["leads"]["radius"], json!(2.0));
    }
    // A new one takes the radius in the box too.
    form.lead_radius = "3 mm".into();
    assert_eq!(form.kind(&app.session.doc).unwrap()["leads"]["radius"], json!(3.0));
    // 0 is no lead at all, typed on a new one or over saved leads, as a saved one with none shows it.
    form.lead_radius = "0 mm".into();
    assert_eq!(form.kind(&app.session.doc).unwrap()["leads"], json!(null));
    params["kind"]["leads"] = json!({"radius": 1.25, "sweep": 1.5, "straight": 0.0, "lead_out": true});
    let op = run(&mut app, id, params)["operation"].as_str().unwrap().to_string();
    let p = program(&mut app);
    let mut again = OperationForm::edit(&app.session.doc, &p, &op).unwrap();
    again.lead_radius = "0 mm".into();
    assert_eq!(again.kind(&app.session.doc).unwrap()["leads"], json!(null));
}

/// A new Face holds no numbers of its own for its run past the stock and its arc:
/// they are worked out from the cutter's diameter each time it is generated, so they
/// follow the tool, and still do once it is saved and opened again (George, 2026-12-23).
#[test]
fn a_face_leaves_its_run_out_and_arc_to_the_cutter() {
    let (mut app, setup) = job();
    let mut big = end_mill();
    (big["id"], big["number"], big["diameter"], big["shaft_diameter"]) = (json!("em50"), json!(9), json!(50.0), json!(50.0));
    run(&mut app, "cam.tools.add", json!({"tools": [big]}));
    let p = program(&mut app);
    let shop = solidcraft_cam_library::shop_defaults::ShopDefaults::default();
    let mut form = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Face).seeded(&app.session.doc, &p, Some(shop));
    for tool in [form.tool.clone(), "em50".to_string()] {
        form.tool = tool;
        form.drive_defaults(&app.session.doc);
        assert!(form.kind(&app.session.doc).unwrap()["ends"].is_null(), "{}", form.tool);
    }
    let (id, params) = form.command(&app.session.doc).unwrap();
    let op = run(&mut app, id, params)["operation"].as_str().unwrap().to_string();
    let p = program(&mut app);
    let mut form = OperationForm::edit(&app.session.doc, &p, &op).unwrap();
    form.drive_defaults(&app.session.doc);
    assert!(form.kind(&app.session.doc).unwrap()["ends"].is_null());
}

/// A Face saved with ends of its own keeps them, says what they are, and follows another tool by
/// its size; the button takes the cutter's instead (Verify Vera).
#[test]
fn a_face_saved_with_its_own_ends_says_so_and_goes_back_to_the_cutters() {
    let (mut app, setup) = job();
    let mut big = end_mill();
    (big["id"], big["number"], big["diameter"], big["shaft_diameter"]) = (json!("em50"), json!(9), json!(50.0), json!(50.0));
    run(&mut app, "cam.tools.add", json!({"tools": [big]}));
    let p = program(&mut app);
    let new = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Face);
    let mut kind = new.kind(&app.session.doc).unwrap();
    kind["ends"] = json!({"extension": 7.0, "arc_radius": 2.0});
    let params = json!({"setup": setup, "tool": new.tool, "kind": kind, "spindle_rpm": 8000.0, "cutting_feed": 1000.0, "plunge_feed": 300.0});
    app.run("cam.operation.create", params).unwrap();
    let last = |p: &Value| p["setups"][0]["operations"].as_array().unwrap().last().unwrap().clone();
    let p = program(&mut app);
    let op = last(&p)["id"].as_str().unwrap().to_string();
    assert_eq!(last(&p)["kind"]["ends"]["extension"], json!(7.0), "saved with them");
    let mut form = OperationForm::edit(&app.session.doc, &p, &op).unwrap();
    form.drive_defaults(&app.session.doc);
    let doc = &app.session.doc;
    let ends = |form: &OperationForm| form.kind(doc).unwrap()["ends"].clone();
    let shown = |run: f64, arc: f64| {
        let len = |mm: f64| crate::length_input::shown(doc, mm);
        Some(tr!("ui.cam_op_face_ends_value", run = &len(run), arc = &len(arc)).to_string())
    };
    assert_eq!(ends(&form), json!({"extension": 7.0, "arc_radius": 2.0}));
    assert_eq!(form.face_ends_text(doc), shown(2.0, 2.0), "the 10 mm tool's edge, 2 mm past the stock");
    let saved = form.face_ends.replace(solidcraft_engine::doc::manufacture::model::FaceEnds { extension: 3.0, arc_radius: 2.0 });
    let len = |mm: f64| crate::length_input::shown(doc, mm);
    let short = tr!("ui.cam_op_face_ends_short", run = &len(2.0), arc = &len(2.0)).to_string();
    assert_eq!(form.face_ends_text(doc), Some(short), "the edge stops 2 mm short of the stock's");
    form.face_ends = saved;
    let small = std::mem::replace(&mut form.tool, "em50".to_string());
    assert_eq!(ends(&form), json!({"extension": 35.0, "arc_radius": 10.0}));
    form.tool = small;
    // The button.
    form.face_ends = None;
    let cutters = solidcraft_engine::doc::manufacture::model::FaceEnds::for_tool(10.0);
    assert_eq!(form.face_ends_text(doc), shown(cutters.extension - 5.0, cutters.arc_radius));
    let (id, params) = form.command(&app.session.doc).unwrap();
    run(&mut app, id, params);
    let p = program(&mut app);
    assert!(last(&p)["kind"]["ends"].is_null(), "{}", last(&p));
}

/// The tool axis is always on the form of a machine that tilts and never on a 3-axis one's, whose
/// setup says it all; with no machine named, or for a toolpath already tilted, it is there.
#[test]
fn the_tool_axis_is_on_the_form_only_where_the_machine_tilts() {
    let (mut app, no_machine) = job();
    let vertical = run(&mut app, "cam.setup.create", json!({"machine": "haas-vf-2ss"}))["setup"].as_str().unwrap().to_string();
    let tilting = run(&mut app, "cam.setup.create", json!({"machine": "haas-umc-750"}))["setup"].as_str().unwrap().to_string();
    let p = program(&mut app);
    let doc = &app.session.doc;
    let form = |setup: &str| OperationForm::new(doc, &p, setup, StrategyChoice::Pocket);
    assert!(!orientation_on_form(doc, &form(&vertical)), "a 3-axis machine: not there");
    assert!(orientation_on_form(doc, &form(&tilting)), "a machine that tilts: on the form");
    assert!(orientation_on_form(doc, &form(&no_machine)), "no machine named: nothing assumed");
    let mut on_face = form(&vertical);
    on_face.orientation = 1;
    assert!(orientation_on_form(doc, &on_face), "already on a face: on the form");

    // Drawn: no row of it on the 3-axis machine; on the other, a box that says it goes with the setup.
    let mut h = crate::scenario::Harness::new();
    *h.app = app;
    h.app.home.open = false;
    h.call("ui.resize", json!({"width": 1400, "height": 2400}));
    crate::manufacture_window::open(&mut h.app);
    let row = format!("cam:pick-box:{}", tr!("ui.cam_op_orientation"));
    for (setup, there) in [(&vertical, false), (&tilting, true)] {
        let form = OperationForm::new(&h.app.session.doc, &p, setup, StrategyChoice::Pocket);
        h.app.manufacture.as_mut().expect("window open").form = Some(crate::manufacture_window::Form::Operation(Box::new(form)));
        h.settle();
        assert_eq!(crate::scenario::handle_at(&row).is_some(), there, "{setup}");
        assert_eq!(h.widget(tr!("ui.cam_op_orientation")).is_some(), there, "{setup}");
    }
    // One click arms the box, another gives the clicks back to the geometry.
    let into = |h: &crate::scenario::Harness| match &h.app.manufacture.as_ref().expect("window open").form {
        Some(crate::manufacture_window::Form::Operation(form)) => form.pick_into,
        _ => panic!("the form is open"),
    };
    h.step(&json!({"click": {"handle": row}})).unwrap();
    assert_eq!(into(&h), PickInto::PlaneFace);
    h.step(&json!({"click": {"handle": row}})).unwrap();
    assert_eq!(into(&h), PickInto::Geometry);
}

/// The two rotary angles stand the tool as a click on the face does, show the face's own angles,
/// and none at all is the setup's axis.
#[test]
fn typed_angles_stand_the_tool_as_the_face_does() {
    let (mut app, _) = job();
    let setup = run(&mut app, "cam.setup.create", json!({"machine": "haas-umc-750"}))["setup"].as_str().unwrap().to_string();
    let p = program(&mut app);
    let right = faces(&app).into_iter().find(|(_, s)| matches!(s, Some(FaceSurface::Plane { normal, .. }) if normal.x > 0.99)).unwrap().0;
    let mut by_face = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Pocket);
    app.session.selection = vec![right];
    pick_plane(&mut app, &mut by_face, PlaneChange::Face);
    assert!(by_face.plane_angles.iter().all(|a| !a.is_empty()), "the face's angles: {:?}", by_face.plane_angles);
    assert!(!crate::manufacture_tool_axis::typed(&by_face));

    let mut typed = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Pocket);
    typed.plane_angles = by_face.plane_angles.clone();
    assert!(crate::manufacture_tool_axis::typed(&typed));
    pick_plane(&mut app, &mut typed, PlaneChange::Angles);
    let z = |form: &OperationForm| form.work_plane.expect("tilted").2;
    assert!(z(&typed).iter().zip(z(&by_face)).all(|(a, b)| (a - b).abs() < 1e-6), "{:?} {:?}", z(&typed), z(&by_face));
    assert_eq!((typed.orientation, typed.plane_face.clone()), (1, None));

    typed.plane_angles = ["not a number".into(), "0".into()];
    pick_plane(&mut app, &mut typed, PlaneChange::Angles);
    assert_eq!(typed.plane_note.as_deref(), Some(tr!("ui.cam_op_axis_unread")));
    assert!(typed.work_plane.is_some() && !crate::manufacture_tool_axis::typed(&typed), "it stands as it did");
    // Turned about the tool alone, it still points straight down, and it says so.
    typed.plane_angles = ["0".into(), "30".into()];
    pick_plane(&mut app, &mut typed, PlaneChange::Angles);
    assert!((z(&typed)[2] - 1.0).abs() < 1e-9);
    assert_eq!(typed.plane_note.as_deref(), Some(tr!("ui.cam_op_axis_upright")));
    typed.plane_angles = by_face.plane_angles.clone();
    pick_plane(&mut app, &mut typed, PlaneChange::Angles);
    assert_eq!(typed.plane_note, None);
    typed.plane_angles = ["0".into(), "0".into()];
    pick_plane(&mut app, &mut typed, PlaneChange::Angles);
    assert_eq!((typed.orientation, typed.work_plane), (0, None));
}

/// A saved operation whose rarely changed value is not the shop default shows it: the row in the
/// More fold notes the shop's value, and the fold opens by itself once. A new one seeded from the
/// shop defaults notes nothing and stays closed.
#[test]
fn a_saved_operation_with_a_row_off_the_shop_default_opens_the_more_fold() {
    let shop = solidcraft_cam_library::shop_defaults::ShopDefaults::default();
    let (mut app, setup) = job();
    let p = program(&mut app);
    let doc = &app.session.doc;
    let new = OperationForm::new(doc, &p, &setup, StrategyChoice::Drill).seeded(doc, &p, Some(shop.clone()));
    assert!(off_shop(doc, &new).is_empty(), "a new one starts at the shop default");
    let mut saved = new.clone();
    saved.dwell = "0.5".into();
    let off = off_shop(doc, &saved);
    assert_eq!(off.len(), 1, "{off:?}");
    assert_eq!(off[0].0, Rare::Dwell);
    assert!(off_shop(doc, &saved.clone().with_shop(None)).is_empty(), "no shop defaults read: nothing is off");

    // A length compared as shown: the same 0.5 mm typed in inches is not off.
    let mut chamfer = OperationForm::new(doc, &p, &setup, StrategyChoice::Chamfer).seeded(doc, &p, Some(shop.clone()));
    let mm = length_input_eval(doc, &chamfer.tip_offset);
    chamfer.tip_offset = format!("{} in", mm / 25.4);
    assert!(off_shop(doc, &chamfer).is_empty(), "{:?}", chamfer.tip_offset);
    chamfer.tip_offset = "1 mm".into();
    assert_eq!(off_shop(doc, &chamfer).first().map(|o| o.0), Some(Rare::TipOffset));

    let mut parallel = OperationForm::new(doc, &p, &setup, StrategyChoice::Parallel).seeded(doc, &p, Some(shop));
    assert!(off_shop(doc, &parallel).is_empty());
    parallel.tolerance = "0.7 mm".into();
    assert_eq!(off_shop(doc, &parallel).first().map(|o| o.0), Some(Rare::Tolerance));

    // Drawn: the fold opens once for a row in it that is off, and a new one stays closed. A
    // drill's dwell and a chamfer's tip offset are rows in sight, so they open nothing.
    let mut h = crate::scenario::Harness::new();
    *h.app = app;
    h.app.home.open = false;
    crate::manufacture_window::open(&mut h.app);
    for (form, opens) in [(new, false), (saved, false), (chamfer, false), (parallel, true)] {
        h.app.manufacture.as_mut().expect("window open").form = Some(crate::manufacture_window::Form::Operation(Box::new(form)));
        h.frames(2);
        let opened = match h.app.manufacture.as_ref().and_then(|w| w.form.as_ref()) {
            Some(crate::manufacture_window::Form::Operation(f)) => f.more_opened,
            _ => panic!("the form is open"),
        };
        assert_eq!(opened, opens);
    }
}

fn length_input_eval(doc: &solidcraft_engine::doc::Document, text: &str) -> f64 {
    crate::length_input::eval(doc, text, solidcraft_engine::doc::expr::Kind::Length).unwrap()
}

/// One wall gives the whole loop (George, 2026-12-19): a contour takes the floor-side loop of a
/// clicked wall, a floor is left out and says so, each wall adds its own loop and a second click
/// takes it out; a 2D chamfer takes the wall's top loop; hovering lights what a click would add.
#[test]
fn a_wall_click_picks_its_whole_loop_and_a_floor_is_left_out() {
    let (mut app, setup) = job();
    let p = program(&mut app);
    let mut form = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Contour);
    let face_where = |app: &SolveApp, f: &dyn Fn(&FaceSurface) -> bool| {
        let Some(Sel::Face { index, .. }) = faces(app).into_iter().find(|(_, s)| s.as_ref().is_some_and(f)).map(|(p, _)| p) else { panic!("face") };
        index
    };
    let click_face = |app: &mut SolveApp, index: usize| {
        run(app, "select.set", json!({"items": [{"type": "face", "body": "Part", "index": index, "point": [0.0, 0.0, 0.0]}]}));
    };
    let front = face_where(&app, &|s| matches!(s, FaceSurface::Plane { normal, .. } if normal.y < -0.99));
    let hole = face_where(&app, &|s| matches!(s, FaceSurface::Cylinder { .. }));
    let top_face = face_where(&app, &|s| matches!(s, FaceSurface::Plane { normal, .. } if normal.z > 0.99));
    let st = app.session.world_state().unwrap();
    let pts = st.body("Part").unwrap().body.edge_faces_and_points();
    let height = |r: &str, app: &SolveApp| {
        let st = app.session.world_state().unwrap();
        let names = solidcraft_engine::doc::naming::edge_names(st.body("Part").unwrap());
        let name = r.rsplit_once("::").map_or(r, |(_, n)| n);
        let i = names.iter().position(|n| n == name).expect("edge name");
        pts[i].1[0].z
    };

    // The front wall: the bottom outline, four edges at the floor side.
    click_face(&mut app, front);
    live_pick(&mut app, &mut form, false);
    assert_eq!(form.geometry.len(), 4, "{:?} {:?}", form.geometry, form.note);
    assert!(form.geometry.iter().all(|r| height(r, &app).abs() < 1e-9));
    assert!(app.session.selection.is_empty());
    // The top face is a floor: left out, and the form says so.
    click_face(&mut app, top_face);
    live_pick(&mut app, &mut form, false);
    assert_eq!(form.geometry.len(), 4);
    assert_eq!(form.note.as_deref(), Some(tr!("ui.cam_op_why_floor_for_walls").as_ref()));
    // The hole's wall adds its own loop beside the outline.
    click_face(&mut app, hole);
    live_pick(&mut app, &mut form, false);
    let with_hole = form.geometry.len();
    assert!(with_hole > 4, "{:?}", form.geometry);
    // The front wall again takes its loop out and keeps the hole's.
    click_face(&mut app, front);
    live_pick(&mut app, &mut form, false);
    assert_eq!(form.geometry.len(), with_hole - 4);

    // Hovering the front wall lights the four edges a click would add.
    app.viewport.hover = Some(crate::viewport::Hit::Face { body: "Part".into(), index: front, point: Vec3::new(0.0, 0.0, 0.0) });
    preview_hover(&app, &mut form, false);
    assert_eq!(form.hover_pick.1.len(), 4);
    assert!(form.hover_pick.1.iter().all(|s| matches!(s, Sel::Edge { .. })));
    // Over the top face nothing is lit: a contour would not take it.
    app.viewport.hover = Some(crate::viewport::Hit::Face { body: "Part".into(), index: top_face, point: Vec3::new(0.0, 0.0, 0.0) });
    preview_hover(&app, &mut form, false);
    assert!(form.hover_pick.1.is_empty());

    // A 2D chamfer takes the wall's top loop, the sharp edges round the top.
    let mut chamfer = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Chamfer);
    click_face(&mut app, front);
    live_pick(&mut app, &mut chamfer, false);
    assert_eq!(chamfer.geometry.len(), 4, "{:?} {:?}", chamfer.geometry, chamfer.note);
    assert!(chamfer.geometry.iter().all(|r| (height(r, &app) - 20.0).abs() < 1e-9));
}

/// A pocket or 2D adaptive takes an edge of an opening where there is no floor: one click clears
/// everything inside its loop, another edge of the same loop takes it out, and floors mix in.
#[test]
fn an_edge_of_an_opening_clears_everything_inside_it() {
    let (mut app, setup) = job();
    // A square window through the part, away from the hole.
    run(&mut app, "solid.box", json!({"length": 6, "width": 8, "height": 20, "corner": [30, 5, 0], "operation": "cut", "targets": ["Part"]}));
    let p = program(&mut app);
    let st = app.session.world_state().unwrap();
    let all = st.body("Part").unwrap().body.edge_faces_and_points();
    let inside = |(_, pts): &(Vec<u32>, Vec<Vec3>), x: [f64; 2], y: [f64; 2]| {
        pts.iter().all(|p| p.z.abs() < 1e-9 && p.x > x[0] - 1e-6 && p.x < x[1] + 1e-6 && p.y > y[0] - 1e-6 && p.y < y[1] + 1e-6)
    };
    let of = |x: [f64; 2], y: [f64; 2]| -> Vec<usize> { (0..all.len()).filter(|i| inside(&all[*i], x, y)).collect() };
    let (window, hole) = (of([30.0, 36.0], [5.0, 13.0]), of([16.0, 24.0], [11.0, 19.0]));
    assert_eq!(window.len(), 4);
    let upright = (0..all.len()).find(|i| all[*i].1.iter().any(|p| p.z > 1.0) && all[*i].1.iter().any(|p| p.z < 1e-9)).unwrap();
    let click = |app: &mut SolveApp, index: usize| {
        run(app, "select.set", json!({"items": [{"type": "edge", "body": "Part", "index": index, "point": [0.0, 0.0, 0.0]}]}));
    };
    for choice in [StrategyChoice::Pocket, StrategyChoice::Adaptive] {
        let mut form = OperationForm::new(&app.session.doc, &p, &setup, choice);
        // Pointing at one side lights all four.
        app.viewport.hover = Some(crate::viewport::Hit::Edge {
            body: "Part".into(),
            index: window[0],
            mid: Vec3::new(0.0, 0.0, 0.0),
            point: Vec3::new(0.0, 0.0, 0.0),
        });
        preview_hover(&app, &mut form, false);
        assert_eq!(form.hover_pick.1.len(), 4);
        click(&mut app, window[0]);
        live_pick(&mut app, &mut form, false);
        assert_eq!(form.geometry.len(), 1, "{:?} {:?}", form.geometry, form.note);
        refresh_shown(&app, &mut form);
        assert_eq!((form.shown.rows.len(), form.shown.rows[0].kind, form.shown.rows[0].sels.len()), (1, RowKind::Loop, 4));
        assert!(form.shown.rows[0].label.starts_with("Inside edge loop 1 at Z 0"), "{}", form.shown.rows[0].label);
        // The round hole's edge and a floor beside it.
        click(&mut app, hole[0]);
        live_pick(&mut app, &mut form, false);
        let Sel::Face { index, .. } = top(&app) else { panic!("a face") };
        run(&mut app, "select.set", json!({"items": [{"type": "face", "body": "Part", "index": index, "point": [0.0, 0.0, 0.0]}]}));
        live_pick(&mut app, &mut form, false);
        assert_eq!(form.geometry.len(), 3, "{:?} {:?}", form.geometry, form.note);
        // Another side of the window takes the window out.
        click(&mut app, window[2]);
        live_pick(&mut app, &mut form, false);
        assert_eq!(form.geometry.len(), 2);
        // All four sides selected together are one pick, and once more take it out.
        let sides: Vec<Value> = window.iter().map(|i| json!({"type": "edge", "body": "Part", "index": i, "point": [0.0, 0.0, 0.0]})).collect();
        for picked in [3, 2] {
            run(&mut app, "select.set", json!({"items": sides}));
            live_pick(&mut app, &mut form, false);
            assert_eq!(form.geometry.len(), picked, "{:?}", form.geometry);
        }
        // An upright edge says why it is not taken.
        click(&mut app, upright);
        live_pick(&mut app, &mut form, false);
        assert_eq!(form.geometry.len(), 2);
        assert_eq!(form.note.as_deref(), Some(tr!("ui.cam_op_why_edge_not_level").as_ref()));
    }
}

/// A new 3D operation starts at the shop's roughing or finishing tolerance and a new thread mill
/// at its radial passes; a saved one off them says so in the More fold.
#[test]
fn the_3d_tolerance_and_thread_passes_start_from_the_shop_and_say_when_off() {
    let shop = solidcraft_cam_library::shop_defaults::ShopDefaults {
        rough_tolerance: 0.05,
        finish_tolerance: 0.005,
        thread_radial_passes: 3,
        ..Default::default()
    };
    let (mut app, setup) = job();
    let p = program(&mut app);
    let doc = &app.session.doc;
    let seed = |s| OperationForm::new(doc, &p, &setup, s).seeded(doc, &p, Some(shop.clone()));
    let rough = seed(StrategyChoice::Adaptive3d);
    assert_eq!(rough.tolerance, crate::length_input::shown(doc, 0.05));
    let mut finish = seed(StrategyChoice::Parallel);
    assert_eq!(finish.tolerance, crate::length_input::shown(doc, 0.005));
    let mut thread = seed(StrategyChoice::ThreadMill);
    assert_eq!(thread.radial_passes, "3");
    for form in [&rough, &finish, &thread] {
        assert!(off_shop(doc, form).is_empty(), "{:?}", form.strategy);
    }
    finish.tolerance = crate::length_input::shown(doc, 0.05);
    assert_eq!(off_shop(doc, &finish), [(Rare::Tolerance, crate::length_input::shown(doc, 0.005))]);
    thread.radial_passes = "1".into();
    assert_eq!(off_shop(doc, &thread), [(Rare::RadialPasses, "3".to_string())]);
}

/// One click on an edge of a slot open at the part's side takes the smooth chain round its end
/// (George, 2026-12-20): one row, "Chain 1"; a second click takes it out. The slot (6 wide, 5
/// deep, its closed end's corners rounded r 2) comes in from the right side; its top edges are
/// chamfered 1 mm, so the chamfer's lower edge lies on no level face loop.
#[test]
fn one_click_on_an_open_slot_edge_takes_its_chain_and_a_second_click_takes_it_out() {
    let (mut app, setup) = job();
    run(&mut app, "solid.box", json!({"length": 11, "width": 6, "height": 5, "corner": [30, 22, 15], "operation": "cut", "targets": ["Part"]}));
    run(&mut app, "solid.fillet", json!({"edges": [[30, 22, 17], [30, 28, 17]], "radius": 2, "body": "Part"}));
    let tops = json!([[35, 22, 20], [30.586, 22.586, 20], [30, 25, 20], [30.586, 27.414, 20], [35, 28, 20]]);
    run(&mut app, "solid.chamfer", json!({"edges": tops, "distance": 1, "body": "Part"}));
    let p = program(&mut app);
    let mut form = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Contour);
    // The person had Inside: an open chain cuts on its air side, and Inside comes back when the
    // box goes off (Verify Vera on #586).
    form.side = 1;
    let slot_side = |q: &Vec3| (q.y - 22.0).abs() < 1e-6 && (q.z - 19.0).abs() < 1e-6 && q.x > 31.0;
    click_edge(&mut app, slot_side);
    live_pick(&mut app, &mut form, false);
    let n = form.geometry.len();
    assert!(n >= 3, "both sides and the round end: {:?} {:?}", form.geometry, form.note);
    refresh_shown(&app, &mut form);
    let labels: Vec<&str> = form.shown.rows.iter().map(|r| r.label.as_str()).collect();
    let z = crate::length_input::shown(&app.session.doc, 19.0);
    assert_eq!(labels, [tr!("ui.cam_op_row_chain_z", n = "1", count = &n.to_string(), z = &z).to_string()]);
    // An open chain ticks Open chain by itself (Theo's open_chain, Verify Vera 2026-12-20).
    assert!(form.contour_open_chain, "an open chain's picks tick it");
    form.spindle_rpm = "5000".into();
    let (_, params) = form.command(&app.session.doc).unwrap();
    assert_eq!(params["kind"]["open_chain"], true);
    assert_eq!(form.side, 0, "the air side");
    click_edge(&mut app, slot_side);
    live_pick(&mut app, &mut form, false);
    assert!(form.geometry.is_empty(), "{:?}", form.geometry);
    refresh_shown(&app, &mut form);
    assert!(!form.contour_open_chain, "no picks, no open chain");
    assert_eq!(form.side, 1, "the closed-chain side comes back");
    // A loop (the block's bottom outline) leaves it unticked: the whole-loop meaning.
    click_edge(&mut app, |q: &Vec3| q.y.abs() < 1e-6 && q.z.abs() < 1e-6);
    live_pick(&mut app, &mut form, false);
    refresh_shown(&app, &mut form);
    assert!(form.shown.rows.iter().all(|r| r.kind == super::RowKind::Loop), "{:?}", form.shown.rows.iter().map(|r| &r.label).collect::<Vec<_>>());
    assert!(!form.contour_open_chain, "a loop leaves it off");
    form.geometry.clear();
    // One edge picked alone is cut alone (2026-12-22).
    click_edge(&mut app, |q: &Vec3| q.y.abs() < 1e-6 && q.z.abs() < 1e-6);
    live_pick(&mut app, &mut form, true);
    refresh_shown(&app, &mut form);
    assert_eq!(form.geometry.len(), 1, "{:?}", form.geometry);
    assert!(form.shown.rows.iter().all(|r| r.kind == super::RowKind::Edge), "{:?}", form.shown.rows.iter().map(|r| &r.label).collect::<Vec<_>>());
    assert!(form.contour_open_chain, "one edge alone ticks it");
    let (_, params) = form.command(&app.session.doc).unwrap();
    assert_eq!(params["kind"]["open_chain"], true, "{params}");
    // A hole's rim is one edge and a whole loop: still cut round (Bill's screen check, 2026-12-23).
    form.geometry.clear();
    click_edge(&mut app, |q: &Vec3| ((q.x - 20.0).det_hypot(q.y - 15.0) - 4.0).abs() < 1e-6 && (q.z - 20.0).abs() < 1e-6);
    live_pick(&mut app, &mut form, false);
    refresh_shown(&app, &mut form);
    assert!(form.shown.rows.iter().all(|r| r.kind == super::RowKind::Ring) && form.geometry.len() == 1, "{:?}", form.geometry);
    assert!(!form.contour_open_chain, "a rim leaves it off");
    // The 10 mm tool doesn't go in the 8 mm hole, and the form says so, ticked by hand too.
    form.side = 1;
    for open in [false, true] {
        set_open_chain(&mut form, open);
        refresh_tool_fit(&app, None, &mut form);
        let lines = tool_fit_lines(&app.session.doc, &form);
        assert!(lines.iter().any(|(_, tone)| *tone == crate::ui_kit::StatusTone::Warning), "open chain {open}: {lines:?}");
    }
    // Set by hand, the picks no longer move it.
    form.open_chain_set = true;
    form.contour_open_chain = true;
    form.geometry.clear();
    refresh_shown(&app, &mut form);
    assert!(form.contour_open_chain, "a hand tick stays");
}

/// A colour picks on a contour what clicks on its faces would (selection plan, step 2): the red
/// front wall gives the block's bottom outline, the red hole wall the hole's bottom ring, and the
/// red top, a floor, is left out and said so; a second swatch click takes them all out.
#[test]
fn a_colour_on_a_contour_picks_its_walls_loops_and_leaves_its_floors_out() {
    let (mut app, setup) = job();
    run(&mut app, "appearance.assign", json!({"faces": [[5, 5, 20]], "color": "#ff0000"}));
    run(&mut app, "appearance.assign", json!({"faces": [[16, 15, 10]], "color": "#ff0000"}));
    run(&mut app, "appearance.assign", json!({"faces": [[5, 0, 10]], "color": "#ff0000"}));
    let p = program(&mut app);
    let mut form = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Contour);
    pick_colour(&mut app, &mut form, [255, 0, 0]);
    let st = app.session.world_state().unwrap();
    let b = st.body("Part").unwrap();
    let names = solidcraft_engine::doc::naming::edge_names(b);
    let pts = b.body.edge_faces_and_points();
    let picked: Vec<&Vec<Vec3>> = form
        .geometry
        .iter()
        .map(|r| {
            let name = r.rsplit_once("::").map_or(r.as_str(), |(_, n)| n);
            &pts[names.iter().position(|n| n == name).expect("edge name")].1
        })
        .collect();
    assert!(picked.len() >= 5, "outline and ring: {:?} {:?}", form.geometry, form.note);
    assert!(picked.iter().all(|e| e.iter().all(|q| q.z.abs() < 1e-9)), "all at the bottom");
    assert!(picked.iter().any(|e| e.iter().all(|q| (q.x - 20.0).det_hypot(q.y - 15.0) < 4.0 + 1e-6)), "the ring");
    let note = form.note.clone().unwrap_or_default();
    assert!(note.contains(&tr!("ui.cam_op_why_floor_for_walls").to_string()), "{note}");
    pick_colour(&mut app, &mut form, [255, 0, 0]);
    assert!(form.geometry.is_empty(), "{:?}", form.geometry);
}

/// A pocket's floor row says its Z, and hovering a loop that is picked already shows it unlit,
/// since a click there takes it out (selection plan, step 3).
#[test]
fn a_floor_row_says_its_z_and_hovering_a_picked_loop_shows_it_coming_out() {
    let (mut app, setup) = job();
    let p = program(&mut app);
    let mut pocket = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Pocket);
    let top = faces(&app)
        .into_iter()
        .find_map(|(p, s)| s.filter(|s| matches!(s, FaceSurface::Plane { normal, .. } if normal.z > 0.99)).map(|_| p))
        .expect("top face");
    let Sel::Face { index, .. } = top else { panic!("a face") };
    run(&mut app, "select.set", json!({"items": [{"type": "face", "body": "Part", "index": index, "point": [5.0, 5.0, 20.0]}]}));
    live_pick(&mut app, &mut pocket, false);
    refresh_shown(&app, &mut pocket);
    let z = crate::length_input::shown(&app.session.doc, 20.0);
    assert_eq!(pocket.shown.rows.iter().map(|r| r.label.clone()).collect::<Vec<_>>(), [tr!("ui.cam_op_row_floor_z", n = "1", z = &z).to_string()]);

    let mut form = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Contour);
    click_edge(&mut app, |q: &Vec3| q.y.abs() < 1e-9 && (q.z - 20.0).abs() < 1e-9);
    live_pick(&mut app, &mut form, false);
    assert_eq!(form.geometry.len(), 4);
    let st = app.session.world_state().unwrap();
    let edge = st
        .body("Part")
        .unwrap()
        .body
        .edge_faces_and_points()
        .iter()
        .position(|(_, p)| p.iter().all(|q| q.y.abs() < 1e-9 && (q.z - 20.0).abs() < 1e-9))
        .expect("edge");
    app.viewport.hover =
        Some(crate::viewport::Hit::Edge { body: "Part".into(), index: edge, mid: Vec3::new(0.0, 0.0, 0.0), point: Vec3::new(0.0, 0.0, 0.0) });
    preview_hover(&app, &mut form, false);
    assert!(form.hover_out, "picked already: a click takes it out");
    // Another loop, not picked: lit as an add.
    let bottom = st
        .body("Part")
        .unwrap()
        .body
        .edge_faces_and_points()
        .iter()
        .position(|(_, p)| p.iter().all(|q| q.y.abs() < 1e-9 && q.z.abs() < 1e-9))
        .expect("edge");
    app.viewport.hover =
        Some(crate::viewport::Hit::Edge { body: "Part".into(), index: bottom, mid: Vec3::new(0.0, 0.0, 0.0), point: Vec3::new(0.0, 0.0, 0.0) });
    preview_hover(&app, &mut form, false);
    assert!(!form.hover_out);
    assert_eq!(form.hover_pick.1.len(), 4);
}

/// The pick just clicked is lit while the pointer is still on it, and the view draws its highlights
/// again for it (seen by hand, 2026-12-25: the hole clicked last stayed unlit, as if the click had
/// done nothing).
#[test]
fn a_click_shows_at_once_what_it_did() {
    let (mut app, setup) = job();
    let p = program(&mut app);
    let round = faces(&app).into_iter().find(|(_, s)| matches!(s, Some(FaceSurface::Cylinder { .. }))).expect("the hole").0;
    let Sel::Face { index, .. } = round else { panic!("a face") };
    let hover = Some(crate::viewport::Hit::Face { body: "Part".into(), index, point: Vec3::new(0.0, 0.0, 0.0) });
    crate::manufacture_window::open(&mut app);
    let form = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Drill);
    app.manufacture.as_mut().unwrap().form = Some(crate::manufacture_window::Form::Operation(Box::new(form)));
    let click = |app: &mut SolveApp| {
        run(app, "select.set", json!({"items": [{"type": "face", "body": "Part", "index": index, "point": [0.0, 0.0, 0.0]}]}));
        let mut w = app.manufacture.take().unwrap();
        let Some(crate::manufacture_window::Form::Operation(form)) = &mut w.form else { panic!("the form") };
        live_pick(app, form, false);
        refresh_shown(app, form);
        app.manufacture = Some(w);
    };
    let lit = |app: &mut SolveApp| {
        hover_now(app, false);
        let lit = highlighted(app).iter().any(|s| matches!(s, Sel::Face { index: i, .. } if *i == index));
        (lit, crate::viewport::highlight_key(app))
    };
    let before = lit(&mut app).0;
    app.viewport.hover.clone_from(&hover);
    let on = lit(&mut app);
    assert_eq!((before, on.0), (false, true), "a click would pick it");
    click(&mut app);
    assert!(lit(&mut app).0, "picked, and still under the pointer");
    app.viewport.hover = None;
    let off = lit(&mut app);
    assert!(off.0, "picked, and the pointer is off it");
    // The view draws its highlights again when only the form's picks change.
    let with_picks = |app: &mut SolveApp, picks: Vec<String>| {
        let mut w = app.manufacture.take().unwrap();
        let Some(crate::manufacture_window::Form::Operation(form)) = &mut w.form else { panic!("the form") };
        let had = std::mem::replace(&mut form.geometry, picks);
        refresh_shown(app, form);
        app.manufacture = Some(w);
        had
    };
    let picks = with_picks(&mut app, Vec::new());
    let none = lit(&mut app);
    assert!(!none.0 && none.1 != off.1);
    with_picks(&mut app, picks);
    assert_eq!(lit(&mut app), off);
    // Back on it, it goes unlit: a click takes it out, and then it stays so.
    app.viewport.hover.clone_from(&hover);
    assert!(!lit(&mut app).0);
    click(&mut app);
    assert!(!lit(&mut app).0, "taken out, and still under the pointer");
    app.viewport.hover = None;
    assert!(!lit(&mut app).0);
}

/// The shop's table (George, 2026-12-22): a new operation starts at its values, a typed box
/// stays and can go back, the app's own stepover never replaces the tool's, a contour keeps
/// its one full-depth pass, and a saved operation is never moved.
#[test]
fn a_new_operation_starts_at_the_shops_speeds_and_a_typed_one_can_go_back() {
    use crate::manufacture_shop_feeds::{Held, ShopFeeds, ShopField, read_once};
    let (mut app, setup) = job();
    let p = program(&mut app);
    let value = |field: &str, v: f64, from: &str| json!({"field": field, "value": v, "from": {"kind": from}, "why": {"parts": 38}});
    let answer = json!({"values": [
        value("spindle_rpm", 7640.0, "shop_row"),
        value("cutting_feed", 1500.0, "nearest_diameter"),
        value("plunge_feed", 123.0, "built_in"),
        value("stepdown", 4.0, "shop_row"),
        value("stepover", 3.0, "shop_row"),
    ]});
    let mut held = Held::default();
    let tool = app.session.doc.manufacture.tools[0].clone();
    assert!(!tool.presets.is_empty(), "the test's end mill has its own feeds");
    assert!(read_once(&app, None, &mut held, &setup, Some("pocket2d"), &tool));
    assert!(!read_once(&app, None, &mut held, &setup, Some("pocket2d"), &tool), "asked once, not every frame");
    held.set_answer(ShopFeeds::read(&answer));
    let doc = &app.session.doc;

    let mut form = OperationForm::new(doc, &p, &setup, StrategyChoice::Pocket);
    form.cutting_feed = "900".into();
    form.shop_feeds.clone_from(&held);
    form.take_shop(doc);
    assert_eq!((form.spindle_rpm.as_str(), form.stepdown.as_str(), form.stepover.as_str()), ("7640", "4 mm", "3 mm"));
    assert_eq!(form.cutting_feed, "900", "a typed feed stays");
    assert_eq!(form.plunge_feed, "123", "the speeds and feeds come as one set, never one from another material's");
    form.use_shop(doc, ShopField::CuttingFeed);
    assert_eq!(form.cutting_feed, "1500");

    let mut adaptive = OperationForm::new(doc, &p, &setup, StrategyChoice::Pocket);
    adaptive.switch_strategy(doc, Some(&tool), StrategyChoice::Adaptive);
    adaptive.shop_feeds.clone_from(&held);
    adaptive.take_shop(doc);
    assert_eq!(adaptive.optimal_load, "3 mm", "an adaptive's stepover is its optimal load");

    let mut contour = OperationForm::new(doc, &p, &setup, StrategyChoice::Contour);
    contour.drive_defaults(doc);
    let one_pass = contour.stepdown.clone();
    contour.shop_feeds.clone_from(&held);
    contour.take_shop(doc);
    assert_eq!(contour.stepdown, one_pass);
    assert_eq!(contour.spindle_rpm, "7640");

    // The app's own stepover never replaces one the tool gives.
    let mut own = end_mill();
    own["presets"][0]["stepover"] = json!(1.5);
    run(&mut app, "cam.tools.add", json!({"tools": [own]}));
    let p = program(&mut app);
    let doc = &app.session.doc;
    let mut pocket = OperationForm::new(doc, &p, &setup, StrategyChoice::Pocket);
    let mut guess = Held::default();
    guess.set_answer(ShopFeeds::read(&json!({"values": [value("stepover", 1.0, "built_in"), value("spindle_rpm", 5000.0, "built_in")]})));
    pocket.shop_feeds = guess;
    pocket.take_shop(doc);
    assert_eq!((pocket.stepover.as_str(), pocket.spindle_rpm.as_str()), ("1.5 mm", "5000"));

    let (id, params) = OperationForm::new(doc, &p, &setup, StrategyChoice::Face).command(doc).unwrap();
    let made = run(&mut app, id, params);
    let named = json!({"feeds_kept": [made["operation"]]});
    let told = crate::manufacture_window::kept_feeds(&app.session.doc, &named).unwrap();
    assert!(told.contains(&app.session.doc.manufacture.setup(&setup).unwrap().operations[0].name), "{told}");
    assert_eq!(crate::manufacture_window::kept_feeds(&app.session.doc, &json!({"setup": setup})), None);
    let p = program(&mut app);
    let doc = &app.session.doc;
    let mut saved = OperationForm::edit(doc, &p, made["operation"].as_str().unwrap()).unwrap();
    let before = (saved.spindle_rpm.clone(), saved.stepdown.clone());
    saved.shop_feeds = held;
    saved.take_shop(doc);
    assert_eq!((saved.spindle_rpm.clone(), saved.stepdown.clone()), before, "a saved operation keeps its own");
}

/// A spindle speed typed on the form moves the feeds the form filled, so the chip stays the same
/// (half the speed at the full feed is twice the chip), says so, and goes back with the speed. A
/// feed the person typed stays.
#[test]
fn a_typed_speed_moves_the_feeds_nobody_typed() {
    use crate::manufacture_shop_feeds::{Held, ShopFeeds, ShopField, read_once, why_text};
    let (mut app, setup) = job();
    let p = program(&mut app);
    let tool = app.session.doc.manufacture.tools[0].clone();
    let mut held = Held::default();
    read_once(&app, None, &mut held, &setup, Some("pocket2d"), &tool);
    let value = |field: &str, v: f64| json!({"field": field, "value": v, "from": {"kind": "shop_row"}});
    held.set_answer(ShopFeeds::read(&json!({"values": [value("spindle_rpm", 8000.0), value("cutting_feed", 1500.0), value("plunge_feed", 600.0)]})));
    let doc = &app.session.doc;
    let mut form = OperationForm::new(doc, &p, &setup, StrategyChoice::Pocket);
    form.shop_feeds = held;
    form.take_shop(doc);
    form.follow_speed(doc);
    // Typed a digit at a time, the feeds never drift.
    for typed in ["3", "33", "333", "3333", "", "4000"] {
        form.spindle_rpm = typed.into();
        form.follow_speed(doc);
    }
    assert_eq!((form.cutting_feed.as_str(), form.plunge_feed.as_str()), ("750", "300"));
    let (moved, shown) = form.shop_value(doc, ShopField::CuttingFeed).unwrap();
    assert!(form.holds_shop(doc, ShopField::CuttingFeed, &shown), "still the shop's, for this speed: {shown}");
    assert!(why_text(doc, &moved).contains(&tr!("ui.cam_shop_feeds_moved", rpm = "4000").to_string()));
    form.plunge_feed = "123".into();
    form.spindle_rpm = "8000".into();
    form.follow_speed(doc);
    assert_eq!((form.cutting_feed.as_str(), form.plunge_feed.as_str()), ("1500", "123"));
    let (own, _) = form.shop_value(doc, ShopField::CuttingFeed).unwrap();
    assert!(!why_text(doc, &own).contains("8000"));
}

/// A tap's program feeds one pitch a turn: another feed typed is said not to be used, and a tap
/// with no pitch asks for one.
#[test]
fn a_tap_says_when_its_feed_is_not_its_pitch() {
    crate::i18n::install();
    let (mut app, setup) = job();
    let tap = |id: &str, number: u32, pitch: Option<f64>| {
        let mut t = end_mill();
        (t["id"], t["number"], t["kind"], t["thread_pitch"]) = (json!(id), json!(number), json!("tap"), json!(pitch));
        t
    };
    run(&mut app, "cam.tools.add", json!({"tools": [tap("tap", 7, Some(1.25)), tap("bare", 8, None)]}));
    let p = program(&mut app);
    let doc = &app.session.doc;
    let mut form = OperationForm::new(doc, &p, &setup, StrategyChoice::Drill);
    form.cycle = CYCLES.iter().position(|c| *c == "tap").unwrap();
    form.tool = "tap".into();
    (form.spindle_rpm, form.plunge_feed) = ("400".into(), "500".into());
    assert_eq!(form.tap_feed_note(doc), None);
    form.plunge_feed = "900".into();
    let said = form.tap_feed_note(doc).unwrap();
    assert!(said.contains("500"), "{said}");
    form.tool = "bare".into();
    assert_eq!(form.tap_feed_note(doc).as_deref(), Some(tr!("ui.cam_op_tap_no_pitch")));
}

/// Drill to says how deep the tool goes: the same as Generate cuts, with the point and Break through,
/// read again when a value changes and not on every frame.
#[test]
fn drill_to_says_how_deep_the_tool_goes() {
    let (mut app, setup) = job();
    let mut drill = end_mill();
    (drill["id"], drill["number"], drill["kind"], drill["tip_angle"]) = (json!("dr6"), json!(9), json!("drill"), json!(118f64.to_radians()));
    (drill["diameter"], drill["shaft_diameter"]) = (json!(6.0), json!(6.0));
    run(&mut app, "cam.tools.add", json!({"tools": [drill]}));
    run(&mut app, "solid.cylinder", json!({"diameter": 6, "height": 30, "base": [21, 8, -5], "operation": "cut", "targets": ["Part"]}));
    let p = program(&mut app);
    let mut form = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Drill);
    refresh_drill_deep(&app, &mut form);
    assert_eq!(form.drill_deep.read, None, "nothing picked");
    let tool = app.session.doc.manufacture.tool("dr6").cloned().unwrap();
    form.take_tool(&app.session.doc, &tool);
    holes_for_tool(&mut app, &mut form);
    assert_eq!(form.geometry.len(), 1);
    form.break_through = "0".into();
    refresh_drill_deep(&app, &mut form);
    let (least, most) = form.drill_deep.read.unwrap();
    assert_eq!(least, most, "one hole");
    form.break_through = "1.5 mm".into();
    refresh_drill_deep(&app, &mut form);
    let deeper = form.drill_deep.read.unwrap().1;
    assert!((deeper - most - 1.5).abs() < 1e-9, "{most} {deeper}");
    let (id, params) = form.command(&app.session.doc).unwrap();
    let op = run(&mut app, id, params)["operation"].as_str().unwrap().to_string();
    run(&mut app, "cam.operation.generate", json!({"operation": op}));
    let path = run(&mut app, "cam.toolpath", json!({"operation": op}))["toolpath"].clone();
    let cycle = path["moves"].as_array().unwrap().iter().find(|m| m.to_string().contains("\"cycle\"")).unwrap();
    assert!((find_depth(cycle) - deeper).abs() < 1e-6, "{cycle} {deeper}");
    // A value that can't be read takes the old number away.
    form.break_through = "x".into();
    refresh_drill_deep(&app, &mut form);
    assert_eq!(form.drill_deep.read, None);
}

/// Drill to a picked face: the depth stays as it was until a flat face square to the tool is clicked,
/// then the drill goes down to it, and that is saved and read back. Another choice lets it go.
#[test]
fn a_drill_goes_down_to_the_face_that_is_picked() {
    let (mut app, setup) = job();
    let mut drill = end_mill();
    (drill["id"], drill["number"], drill["kind"], drill["tip_angle"]) = (json!("dr6"), json!(9), json!("drill"), json!(118f64.to_radians()));
    (drill["diameter"], drill["shaft_diameter"]) = (json!(6.0), json!(6.0));
    run(&mut app, "cam.tools.add", json!({"tools": [drill]}));
    run(&mut app, "solid.cylinder", json!({"diameter": 6, "height": 10, "base": [21, 8, 14], "operation": "cut", "targets": ["Part"]}));
    let p = program(&mut app);
    let mut form = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Drill);
    let tool = app.session.doc.manufacture.tool("dr6").cloned().unwrap();
    form.take_tool(&app.session.doc, &tool);
    holes_for_tool(&mut app, &mut form);
    assert_eq!(form.geometry.len(), 1);
    (form.tip_through, form.break_through) = (false, "0".into());
    let holes = form.geometry.clone();
    let deep = |app: &SolveApp, form: &mut OperationForm| {
        refresh_drill_deep(app, form);
        form.drill_deep.read.unwrap().1
    };
    let own = deep(&app, &mut form);
    form.pick_into = PickInto::DrillFace;
    let click = |app: &mut SolveApp, form: &mut OperationForm, facing: fn(&Vec3) -> bool| {
        let flat = |s: &Option<FaceSurface>| matches!(s, Some(FaceSurface::Plane { normal, .. }) if facing(&normal.vec()));
        let index = faces(app).iter().position(|(_, s)| flat(s)).unwrap();
        run(app, "select.set", json!({"items": [{"type": "face", "body": "Part", "index": index, "point": [0.0, 0.0, 0.0]}]}));
        live_pick(app, form, false);
    };
    click(&mut app, &mut form, |n| n.x > 0.9);
    assert_eq!(form.note.as_deref(), Some(tr!("ui.cam_op_drill_face_need_pick")));
    assert!(form.pick_into == PickInto::DrillFace && form.drill_bottom_face.is_none());
    assert_eq!(deep(&app, &mut form), own, "as deep as it was");
    click(&mut app, &mut form, |n| n.z < -0.9);
    assert!(form.pick_into == PickInto::Geometry && form.note.is_none() && form.drill_depth == 2);
    assert_eq!(form.geometry, holes, "the face is not one of the holes");
    let to_face = deep(&app, &mut form);
    assert!(to_face > own + 1.0, "{own} {to_face}");
    let (id, params) = form.command(&app.session.doc).unwrap();
    assert_eq!(params["kind"]["bottom_face"].as_str(), form.drill_bottom_face.as_deref());
    let op = run(&mut app, id, params)["operation"].as_str().unwrap().to_string();
    let p = program(&mut app);
    let mut read = OperationForm::edit(&app.session.doc, &p, &op).unwrap();
    assert_eq!((read.drill_depth, &read.drill_bottom_face), (2, &form.drill_bottom_face));
    // The face wins over the stock's bottom, also where a file has both.
    let mut both = read.command(&app.session.doc).unwrap().1;
    both["kind"]["to_stock_bottom"] = json!(true);
    run(&mut app, "cam.operation.update", both);
    let p = program(&mut app);
    assert_eq!(OperationForm::edit(&app.session.doc, &p, &op).unwrap().drill_depth, 2);
    read.drill_depth = 1;
    let kind = &read.command(&app.session.doc).unwrap().1["kind"];
    assert!(kind.get("bottom_face").is_none() && kind["to_stock_bottom"] == true, "{kind}");
}

/// Stay inside on a Face: flat faces and loops are picked until Done, a click on one picked takes it
/// out, and they are saved, read back and lit. The whole stock lets them go.
#[test]
fn a_face_stays_inside_the_outline_that_is_picked() {
    let (mut app, setup) = job();
    let p = program(&mut app);
    let mut form = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Face);
    let outline = |params: &Value| params["kind"].get("outline").cloned();
    assert_eq!(outline(&form.command(&app.session.doc).unwrap().1), None, "the whole stock to start with");
    form.pick_into = PickInto::FaceOutline;
    let click = |app: &mut SolveApp, form: &mut OperationForm, facing: fn(&Vec3) -> bool| {
        let flat = |s: &Option<FaceSurface>| matches!(s, Some(FaceSurface::Plane { normal, .. }) if facing(&normal.vec()));
        let index = faces(app).iter().position(|(_, s)| flat(s)).unwrap();
        run(app, "select.set", json!({"items": [{"type": "face", "body": "Part", "index": index, "point": [0.0, 0.0, 0.0]}]}));
        live_pick(app, form, false);
    };
    // A wall has no outline to stay inside of, and says so.
    click(&mut app, &mut form, |n| n.x > 0.9);
    assert!(form.face_outline.is_empty() && form.note.is_some());
    click(&mut app, &mut form, |n| n.z > 0.9);
    assert_eq!((form.face_outline.len(), &form.note, form.pick_into), (1, &None, PickInto::FaceOutline), "until Done");
    let rim = |q: &Vec3| q.x < 1e-6 && (q.z - 20.0).abs() < 1e-6;
    click_edge(&mut app, rim);
    live_pick(&mut app, &mut form, false);
    assert_eq!(form.face_outline.len(), 2);
    refresh_shown(&app, &mut form);
    let edges = form.shown.outline.iter().filter(|s| matches!(s, Sel::Edge { .. })).count();
    assert_eq!((form.shown.outline.len(), edges), (5, 4), "the face, and the loop's four edges");
    // Another edge of the same loop stands for it.
    click_edge(&mut app, |q| q.y < 1e-6 && (q.z - 20.0).abs() < 1e-6);
    live_pick(&mut app, &mut form, false);
    assert_eq!(form.face_outline.len(), 1);
    assert!(form.geometry.is_empty());
    let (id, params) = form.command(&app.session.doc).unwrap();
    assert_eq!(outline(&params), Some(json!(form.face_outline)));
    let op = run(&mut app, id, params)["operation"].as_str().unwrap().to_string();
    let p = program(&mut app);
    let read = OperationForm::edit(&app.session.doc, &p, &op).unwrap();
    assert_eq!((&read.face_outline, read.pick_into), (&form.face_outline, PickInto::Geometry));
    click(&mut app, &mut form, |n| n.z > 0.9);
    assert!(form.face_outline.is_empty(), "a second click takes it out");
}

/// An open edge has three sides, the metal's among them, and a saved one is read as it is. Cut both
/// ways is offered on an open chain alone and saved with it.
#[test]
fn an_open_edge_is_cut_on_the_metals_side_and_both_ways() {
    let (mut app, setup) = job();
    let p = program(&mut app);
    let mut form = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Contour);
    super::choose_pick(&mut form, 1);
    click_edge(&mut app, |q: &Vec3| q.x < 1e-6 && (q.z - 20.0).abs() < 1e-6);
    live_pick(&mut app, &mut form, false);
    refresh_shown(&app, &mut form);
    assert!(form.contour_open_chain && !form.both_ways);
    assert_eq!((super::side_names(true).0.len(), super::side_names(false).0.len()), (3, 3));
    form.put_side(0, 1);
    form.side_set = true;
    form.both_ways = true;
    (form.top, form.bottom) = ("20 mm".into(), "10 mm".into());
    let (id, params) = form.command(&app.session.doc).unwrap();
    assert_eq!((&params["kind"]["side"], &params["both_ways"]), (&json!(SIDES[1]), &json!(true)), "{params}");
    let op = run(&mut app, id, params)["operation"].as_str().unwrap().to_string();
    let p = program(&mut app);
    let read = OperationForm::edit(&app.session.doc, &p, &op).unwrap();
    assert!((read.side, read.both_ways, read.contour_open_chain) == (1, true, true), "{} {}", read.side, read.both_ways);
    let mut h = crate::scenario::Harness::new();
    *h.app = app;
    h.app.home.open = false;
    h.call("ui.resize", json!({"width": 1400, "height": 2400}));
    crate::manufacture_window::open(&mut h.app);
    for open in [true, false] {
        let mut form = read.clone();
        if !open {
            set_open_chain(&mut form, false);
            form.open_chain_set = true;
        }
        h.app.manufacture.as_mut().expect("window open").form = Some(crate::manufacture_window::Form::Operation(Box::new(form)));
        h.settle();
        assert_eq!(h.widget(tr!("ui.cam_op_both_ways")).is_some(), open);
    }
}

/// A tap sets the Cycle to Tap by itself and picks the holes of its tap drill's size, not those of
/// its own (home PC, 2026-12-26: an M6 tap stayed on Drill, G81, and took 15 clearance holes and
/// neither M6 hole). Another tool puts the Cycle back.
#[test]
fn a_tap_sets_its_cycle_and_picks_its_tap_drill_holes() {
    let (mut app, setup) = job();
    let hole = |app: &mut SolveApp, d: f64, x: f64| {
        run(app, "solid.cylinder", json!({"diameter": d, "height": 30, "base": [x, 8, -5], "operation": "cut", "targets": ["Part"]}));
    };
    for (d, x) in [(4.917, 5.0), (5.0, 13.0), (6.0, 21.0), (5.5, 30.0)] {
        hole(&mut app, d, x);
    }
    let tool = |id: &str, number: u32, kind: &str, d: f64, pitch: Option<f64>| {
        let mut t = end_mill();
        (t["id"], t["number"], t["kind"], t["diameter"], t["thread_pitch"]) = (json!(id), json!(number), json!(kind), json!(d), json!(pitch));
        t
    };
    let tools = [
        tool("m6", 6, "tap", 6.0, Some(1.0)),
        tool("bare", 7, "tap", 6.0, None),
        tool("m12", 8, "tap", 12.0, Some(1.75)),
        tool("dr6", 9, "drill", 6.0, None),
    ];
    run(&mut app, "cam.tools.add", json!({"tools": tools}));
    let p = program(&mut app);
    let mut form = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Drill);
    let take = |app: &mut SolveApp, form: &mut OperationForm, id: &str| {
        let tool = app.session.doc.manufacture.tool(id).cloned().unwrap();
        form.take_tool(&app.session.doc, &tool);
        holes_for_tool(app, form);
        let mut found: Vec<f64> = form.diameters.iter().map(|(_, d)| (d * 1e3).round() / 1e3).collect();
        found.sort_by(f64::total_cmp);
        (CYCLES[form.cycle], found)
    };
    form.hole_chamfer = true;
    assert_eq!(take(&mut app, &mut form, "m6"), ("tap", vec![4.917, 5.0]));
    assert!(!form.hole_chamfer);
    assert_eq!(form.auto_holes_said, tr!("ui.cam_op_holes_for_tap", count = "2", size = "6 mm").to_string());
    assert_eq!(form.note, Some(tr!("ui.cam_op_tap_holes_by_size", count = "2").to_string()), "a guess is said in sight");
    assert_eq!(form.command(&app.session.doc).unwrap().1["kind"]["cycle"]["cycle"], "tap");
    assert_eq!(take(&mut app, &mut form, "dr6"), ("drill", vec![6.0]));
    // A cycle picked by hand for a drill stays with the next drill.
    form.cycle = 1;
    assert_eq!(take(&mut app, &mut form, "dr6").0, "peck");
    assert_eq!(take(&mut app, &mut form, "bare"), ("tap", vec![]));
    assert_eq!(form.note.as_deref(), Some(tr!("ui.cam_op_tap_holes_no_pitch")));
    assert_eq!(take(&mut app, &mut form, "m12"), ("tap", vec![]));
    let none = tr!("ui.cam_op_no_hole_for_tap", size = "12 mm", from = "10.096 mm", to = "10.47 mm").to_string();
    assert_eq!((form.note.clone(), form.auto_holes_said.clone()), (None, none));
    // The size boxes hold what it looked for, not the tap's own size (Bill, 2026-12-26).
    form.follow_values(&app.session.doc, false);
    assert_eq!((form.hole_from.as_str(), form.hole_to.as_str()), ("10.096 mm", "10.47 mm"));
    app.session.doc_mut().units = "in".into();
    assert_eq!(take(&mut app, &mut form, "dr6").0, "drill");
    take(&mut app, &mut form, "m12");
    let said = form.auto_holes_said.clone();
    assert!(said.contains(".3975 in") && said.contains(".4122 in"), "{said}");
    app.session.doc_mut().units = "mm".into();

    // A tap, a reamer and a boring bar set their cycle, and a tool that is not for holes says what it does.
    let doc = &app.session.doc;
    let mut pick = |kind: ToolKind| {
        let tool = Tool { kind, ..doc.manufacture.tool("dr6").cloned().unwrap() };
        form.take_tool(doc, &tool);
        CYCLES[form.cycle]
    };
    let kinds = [ToolKind::Reamer, ToolKind::Drill, ToolKind::Tap, ToolKind::BoringBar, ToolKind::SpotDrill];
    assert_eq!(kinds.map(&mut pick), ["bore", "drill", "tap", "bore", "drill"]);
    let mut doc = solidcraft_engine::doc::Document::clone(doc);
    let mut says = |kind: ToolKind, chamfer: bool| {
        std::sync::Arc::make_mut(&mut doc.manufacture).tools.iter_mut().filter(|t| t.id == "dr6").for_each(|t| t.kind = kind);
        form.hole_chamfer = chamfer;
        let line = form.not_a_drill(&doc);
        form.break_through = "-1".into();
        let short = form.not_a_drill(&doc);
        form.break_through = "0".into();
        assert_eq!(short, line.filter(|l| *l != NotADrill::StartsHoles), "stopped short of the bottom");
        line
    };
    assert_eq!(says(ToolKind::Drill, false), None);
    assert_eq!(says(ToolKind::ThreadMill, false), Some(NotADrill::ThreadMill));
    assert_eq!(says(ToolKind::FaceMill, false), Some(NotADrill::Mill));
    assert_eq!(says(ToolKind::SpotDrill, false), Some(NotADrill::StartsHoles));
    assert_eq!(says(ToolKind::SpotDrill, true), Some(NotADrill::NoPoint), "a drill's angle was never given");
    assert_eq!(says(ToolKind::Tap, false), Some(NotADrill::Tap), "on the drill cycle");

    // The type changed to Drill with the tap in it.
    let mut form = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::ThreadMill);
    form.tool = "m6".into();
    let tap = app.session.doc.manufacture.tool("m6").cloned();
    form.switch_strategy(&app.session.doc, tap.as_ref(), StrategyChoice::Drill);
    assert_eq!(CYCLES[form.cycle], "tap");
}

/// A spot drill picked in a new Drill is as deep as its point makes the hole's chamfer, not as deep
/// as the hole, and a drill after it goes to the hole's depth again. A chamfer ticked by hand stays.
#[test]
fn a_spot_drill_gets_its_depth_from_its_point() {
    let (mut app, setup) = job();
    app.session.doc_mut().units = "in".into();
    let p = program(&mut app);
    let mut form = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Drill);
    let doc = app.session.doc.clone();
    let of = |kind: ToolKind| Tool { kind, tip_angle: Some(std::f64::consts::FRAC_PI_2), ..doc.manufacture.tools[0].clone() };
    let pick = |form: &mut OperationForm, kind: ToolKind| {
        form.take_tool(&doc, &of(kind));
        (CYCLES[form.cycle], form.hole_chamfer)
    };
    assert_eq!(pick(&mut form, ToolKind::Drill), ("drill", false));
    let kinds = [ToolKind::SpotDrill, ToolKind::CenterDrill, ToolKind::CounterSink, ToolKind::ChamferMill];
    for (kind, size) in kinds.into_iter().zip([0.01, 0.01, 0.02, 0.02]) {
        assert_eq!(pick(&mut form, kind), ("drill", true), "{kind:?}");
        assert_eq!((form.hole_chamfer_by, form.hole_chamfer_size.clone()), (0, length_input::shown(&doc, size * 25.4)), "{kind:?}");
    }
    form.hole_chamfer_size = "0.03 in".into();
    pick(&mut form, ToolKind::SpotDrill);
    assert_eq!(form.hole_chamfer_size, "0.03 in", "a typed size stays");
    assert_eq!(pick(&mut form, ToolKind::Drill), ("drill", false));
    assert_eq!(pick(&mut form, ToolKind::SpotDrill), ("drill", true));
    assert_eq!(pick(&mut form, ToolKind::Tap), ("tap", false));
    // Bore picked by hand stays with the next drill.
    assert_eq!(pick(&mut form, ToolKind::Drill), ("drill", false));
    form.cycle = 4;
    assert_eq!(pick(&mut form, ToolKind::Drill), ("bore", false));
    form.hole_chamfer = true;
    form.cycle = 0;
    assert_eq!(pick(&mut form, ToolKind::SpotDrill), ("drill", true));
    assert_eq!(pick(&mut form, ToolKind::Drill), ("drill", true), "ticked by hand");
}

/// Drawn: a Drill saved with a tap on another cycle keeps it and says so, until its button is
/// pressed; a thread mill's button makes the toolpath the type it is for, with its holes.
#[test]
fn a_wrong_drill_tool_is_put_right_with_one_button() {
    let (mut app, setup) = job();
    run(&mut app, "solid.cylinder", json!({"diameter": 5, "height": 30, "base": [8, 8, -5], "operation": "cut", "targets": ["Part"]}));
    let tool = |id: &str, kind: &str, d: f64| {
        let mut t = end_mill();
        (t["id"], t["number"], t["kind"], t["diameter"], t["thread_pitch"]) = (json!(id), json!(6), json!(kind), json!(d), json!(1.0));
        t
    };
    run(&mut app, "cam.tools.add", json!({"tools": [tool("m6", "tap", 6.0)]}));
    run(&mut app, "cam.tools.add", json!({"tools": [tool("tm", "thread_mill", 4.0)]}));
    let p = program(&mut app);
    let mut form = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Drill);
    let tap = app.session.doc.manufacture.tool("m6").cloned().unwrap();
    form.take_tool(&app.session.doc, &tap);
    holes_for_tool(&mut app, &mut form);
    form.cycle = 0;
    let (id, params) = form.command(&app.session.doc).unwrap();
    let op = run(&mut app, id, params)["operation"].as_str().unwrap().to_string();
    let p = program(&mut app);
    let back = OperationForm::edit(&app.session.doc, &p, &op).unwrap();
    assert_eq!((CYCLES[back.cycle], back.not_a_drill(&app.session.doc)), ("drill", Some(NotADrill::Tap)), "kept as saved, and said");
    let mut h = crate::scenario::Harness::new();
    // Tall enough for the whole form: a press on a button scrolled away goes nowhere.
    h.call("ui.resize", json!({"width": 1600, "height": 2400}));
    *h.app = app;
    h.app.home.open = false;
    crate::manufacture_window::open(&mut h.app);
    h.app.manufacture.as_mut().expect("window open").form = Some(crate::manufacture_window::Form::Operation(Box::new(back)));
    h.frames(3);
    let form =
        |h: &mut crate::scenario::Harness, f: &mut dyn FnMut(&mut OperationForm)| match h.app.manufacture.as_mut().and_then(|w| w.form.as_mut()) {
            Some(crate::manufacture_window::Form::Operation(open)) => f(open),
            _ => panic!("the form is open"),
        };
    let press = |h: &mut crate::scenario::Harness, key: &str| {
        let pos = solidcraft_ui_registry::rect_of(&format!("dialog:action:{key}")).expect("the button is drawn").center();
        for pressed in [None, Some(true), Some(false)] {
            h.app.synthetic.push(match pressed {
                None => egui::Event::PointerMoved(pos),
                Some(pressed) => egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE },
            });
            h.frames(1);
        }
        h.frames(1);
    };
    form(&mut h, &mut |f| assert_eq!(CYCLES[f.cycle], "drill", "drawing it changes nothing"));
    press(&mut h, "cam_op_drill_set_tap");
    form(&mut h, &mut |f| assert_eq!(CYCLES[f.cycle], "tap"));
    assert!(solidcraft_ui_registry::rect_of("dialog:action:cam_op_drill_set_tap").is_none(), "nothing left to put right");
    let mill = h.app.session.doc.manufacture.tool("tm").cloned().unwrap();
    let doc = h.app.session.doc.clone();
    let mut holes = Vec::new();
    form(&mut h, &mut |f| {
        f.take_tool(&doc, &mill);
        holes = f.geometry.clone();
    });
    h.frames(2);
    press(&mut h, "cam_op_drill_change_to");
    form(&mut h, &mut |f| assert_eq!((f.strategy, f.tool.as_str(), &f.geometry), (StrategyChoice::ThreadMill, "tm", &holes)));
    assert_eq!(holes.len(), 1);
}

/// A hole marked in the design as the tap's thread is picked whatever size it is drawn at, and one
/// marked as another thread is not, though it is the tap drill's size.
#[test]
fn a_tap_picks_the_holes_marked_as_its_thread() {
    let (mut app, setup) = job();
    let holes = [(6.0, 5.0, "M6"), (5.0, 15.0, "M5x0.5")];
    for (d, x, _) in holes {
        run(&mut app, "solid.cylinder", json!({"diameter": d, "height": 30, "base": [x, 8, -5], "operation": "cut", "targets": ["Part"]}));
    }
    let mut tap = end_mill();
    (tap["id"], tap["number"], tap["kind"], tap["diameter"], tap["thread_pitch"]) = (json!("m6"), json!(6), json!("tap"), json!(6.0), json!(1.0));
    run(&mut app, "cam.tools.add", json!({"tools": [tap]}));
    let p = program(&mut app);
    let mut form = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Drill);
    for (d, x, size) in holes {
        run(&mut app, "solid.thread", json!({"face": [x + d / 2.0, 8, 10], "designation": size, "modeled": false}));
    }
    form.tool = "m6".into();
    holes_for_tool(&mut app, &mut form);
    let found: Vec<f64> = form.diameters.iter().map(|(_, d)| (d * 1e3).round() / 1e3).collect();
    assert_eq!(found, [6.0]);
}

/// Drawn: a box the person typed over has a button at its end, and pressing it puts the shop's
/// value back; a box holding the shop's value has none.
#[test]
fn the_button_beside_a_typed_speed_puts_the_shops_back() {
    use crate::manufacture_shop_feeds::{Held, ShopFeeds, read_once};
    let (mut app, setup) = job();
    let p = program(&mut app);
    let tool = app.session.doc.manufacture.tools[0].clone();
    let mut held = Held::default();
    read_once(&app, None, &mut held, &setup, Some("face"), &tool);
    held.set_answer(ShopFeeds::read(&json!({"values": [{"field": "spindle_rpm", "value": 7640.0, "from": {"kind": "shop_row"}}]})));
    let mut form = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Face);
    form.shop_feeds = held;
    form.spindle_rpm = "900".into();
    let mut h = crate::scenario::Harness::new();
    *h.app = app;
    h.app.home.open = false;
    crate::manufacture_window::open(&mut h.app);
    h.app.manufacture.as_mut().expect("window open").form = Some(crate::manufacture_window::Form::Operation(Box::new(form)));
    h.frames(3);
    let mark = format!("dialog:mark:{}", tr!("ui.cam_op_spindle"));
    let press = |h: &mut crate::scenario::Harness| {
        let pos = solidcraft_ui_registry::rect_of(&mark).expect("the mark is drawn").center();
        for pressed in [None, Some(true), Some(false)] {
            h.app.synthetic.push(match pressed {
                None => egui::Event::PointerMoved(pos),
                Some(pressed) => egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE },
            });
            h.frames(1);
        }
        h.frames(1);
        match h.app.manufacture.as_ref().and_then(|w| w.form.as_ref()) {
            Some(crate::manufacture_window::Form::Operation(f)) => f.spindle_rpm.clone(),
            _ => panic!("the form is open"),
        }
    };
    assert_eq!(press(&mut h), "7640");
    assert!(solidcraft_ui_registry::rect_of(&mark).is_none(), "the shop's own value has nothing to put back");
}

/// Drawn in the whole window of a small laptop, the form's panel as wide as it opens: every speed and
/// feed is there with its unit, a typed one too.
#[test]
fn speeds_and_feeds_keep_their_units_in_the_panel_as_it_opens() {
    fn words(shape: &egui::Shape, said: &mut Vec<String>) {
        match shape {
            egui::Shape::Text(text) => said.push(text.galley.text().to_owned()),
            egui::Shape::Vec(shapes) => shapes.iter().for_each(|shape| words(shape, said)),
            _ => {}
        }
    }
    let kinds = [(StrategyChoice::Face, ToolKind::FlatEndMill, "IPT"), (StrategyChoice::Drill, ToolKind::Drill, "IPR")];
    for (strategy, kind, chip) in kinds {
        for typed in [None, Some("955"), Some("20586")] {
            let (mut app, setup) = job();
            app.preferences.default_units = "in".into();
            run(&mut app, "document.units", json!({"units": "in"}));
            std::sync::Arc::make_mut(&mut app.session.doc_mut().manufacture).tools[0].kind = kind;
            let p = program(&mut app);
            let mut form = OperationForm::new(&app.session.doc, &p, &setup, strategy);
            if let Some(typed) = typed {
                form.spindle_rpm = typed.into();
            }
            let mut h = crate::scenario::Harness::new();
            *h.app = app;
            h.app.home.open = false;
            h.call("ui.resize", json!({"width": 1366, "height": 768}));
            crate::manufacture_window::open(&mut h.app);
            h.app.manufacture.as_mut().expect("window open").form = Some(crate::manufacture_window::Form::Operation(Box::new(form)));
            h.frames(12);
            let frame = h.app.universal_panel_frame().unwrap();
            let panel = frame.layout.sections.iter().find(|section| section.instance.0 == "manufacture-form").expect("the form's panel");
            let width = panel.outer.size.width;
            assert!(width < 260.0, "it opens at the usual width of a side: {width}");
            let mut said = Vec::new();
            h.shapes.iter().for_each(|shape| words(&shape.shape, &mut said));
            for unit in ["rpm", "SFM", "IPM", chip] {
                assert!(said.iter().any(|word| word == unit), "{strategy:?} {typed:?} at {width}: no {unit} in {said:?}");
            }
            if let Some(typed) = typed {
                assert!(said.iter().any(|word| word == typed), "{typed}");
            }
            // The row's picture, or the button that puts the value back in its place.
            for row in [tr!("ui.cam_op_row_speed"), tr!("ui.cam_op_row_feed")] {
                let label = solidcraft_ui_registry::rect_of(&format!("dialog:label:{row}")).unwrap_or_else(|| panic!("{row}"));
                let picture = egui::Rect::from_min_size(label.min, egui::vec2(16.0, label.height()));
                let drawn = h.shapes.iter().any(|shape| {
                    let at = shape.shape.visual_bounding_rect();
                    at.is_positive() && at.width() < 30.0 && picture.contains(at.center()) && shape.clip_rect.contains(at.center())
                });
                assert!(drawn, "{strategy:?} {typed:?}: no picture on {row}");
            }
        }
    }
}

/// Save writes down the very operation its toolpath was made from, whichever numbers the shop's
/// table filled in: one a last digit off is made all over again (every new 3D Adaptive was, 7 s on
/// a 30 in part, 2026-12-24). For every type of toolpath, in an inch design.
#[test]
fn a_saved_operation_is_the_one_its_form_made_the_toolpath_of() {
    let dir = std::env::temp_dir().join(format!("solidcraft-op-form-as-made-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let row = |cut: &str, size: f64, sfm: u32, ipt: f64, woc: f64| {
        json!({"group": "Aluminum", "band": "as supplied", "tool": "end mill", "cut": cut, "size_in": size, "sfm": sfm,
            "chip": ipt, "chip_is": "ipt", "woc_x_dia": woc, "doc_x_dia": 0.37, "parts": 12})
    };
    let rows: Vec<Value> = [0.4375, 2.0]
        .into_iter()
        .flat_map(|d| {
            [row("adaptive", d, 1010, 0.0037, 0.23), row("2D and other", d, 970, 0.0041, 0.31), row("3D finishing", d, 1130, 0.0029, 0.017)]
        })
        .collect();
    std::fs::write(dir.join("shop-feeds.json"), json!({"format": "solidcraft-shop-feeds", "version": 1, "rows": rows}).to_string()).unwrap();

    let (mut again, mut tried) = (Vec::new(), Vec::new());
    for (diameter, material, folder) in [(0.4375, true, true), (2.0, true, true), (2.0, false, true), (2.0, false, false)] {
        let (mut app, setup) = job();
        run(&mut app, "document.units", json!({"units": "in"}));
        let mut tool = end_mill();
        (tool["diameter"], tool["shaft_diameter"]) = (json!(diameter * 25.4), json!(diameter * 25.4));
        run(&mut app, "cam.tools.add", json!({"tools": [tool]}));
        if material {
            run(&mut app, "cam.setup.update", json!({"setup": setup, "material_text": "Aluminum 6061-T6"}));
        }
        if folder {
            app.preferences.cam_tool_library = dir.to_string_lossy().into_owned();
        }
        for &choice in StrategyChoice::ALL {
            let p = program(&mut app);
            let mut form = OperationForm::new(&app.session.doc, &p, &setup, choice);
            let st = app.session.world_state().unwrap();
            let at = wcs(&app, &st, &setup);
            let picked = match choice {
                StrategyChoice::Pocket | StrategyChoice::Adaptive => refs_from_selection(&at, &[top(&app)], Geometry::Floors),
                StrategyChoice::Contour | StrategyChoice::Trace | StrategyChoice::Chamfer | StrategyChoice::Slot => {
                    refs_from_selection(&at, &level_edges(&app, &setup), Geometry::Edges)
                }
                StrategyChoice::Drill | StrategyChoice::Bore | StrategyChoice::ThreadMill => {
                    let walls: Vec<Sel> =
                        faces(&app).into_iter().filter(|(_, s)| matches!(s, Some(FaceSurface::Cylinder { .. }))).map(|(f, _)| f).collect();
                    refs_from_selection(&at, &walls, Geometry::Holes)
                }
                _ => Default::default(),
            };
            if !picked.refs.is_empty() {
                form.geometry = picked.refs;
            }
            (form.top, form.bottom) = (".8 in".into(), ".4 in".into());
            read_shop_feeds(&app, None, &mut form);
            // As the window does each frame.
            (0..3).for_each(|_| form.follow_speed(&app.session.doc));
            let Some((_, draft)) = form.draft(&app.session.doc, &p) else { continue };
            let Ok((id, params)) = form.save_command(&app.session.doc) else { continue };
            let filled = params["fill"].as_array().map_or(0, Vec::len);
            let Ok(saved) = app.run(id, params) else { continue };
            tried.push((choice, filled));
            if solidcraft_engine::cmd::manufacture_toolpath::saved_as(&app.session, &setup, &draft).is_none() {
                let op = app.session.doc.manufacture.setups[0].operations.last().unwrap();
                again.push(format!(
                    "{choice:?}, {diameter} in, material {material}, folder {folder}:\n  form {}\n  saved {}",
                    json!(draft),
                    json!(op)
                ));
            }
            // Opened again with a height changed: the same (a type with no clearance has nothing changed).
            let p = program(&mut app);
            let op = saved["operation"].as_str().unwrap().to_string();
            let mut form = OperationForm::edit(&app.session.doc, &p, &op).unwrap();
            form.clearance = "1.7 in".into();
            read_shop_feeds(&app, None, &mut form);
            (0..3).for_each(|_| form.follow_speed(&app.session.doc));
            let (_, draft) = form.draft(&app.session.doc, &p).unwrap();
            let (id, params) = form.save_command(&app.session.doc).unwrap();
            let changed = app.run(id, params).map_err(|e| e.to_string());
            assert!(changed.as_ref().err().is_none_or(|e| e.contains("nothing to change")), "{choice:?}: {changed:?}");
            if changed.is_ok() && solidcraft_engine::cmd::manufacture_toolpath::saved_as(&app.session, &setup, &draft).is_none() {
                let op = app.session.doc.manufacture.setups[0].operations.last().unwrap();
                again.push(format!(
                    "{choice:?} edited, {diameter} in, material {material}, folder {folder}:\n  form {}\n  saved {}",
                    json!(draft),
                    json!(op)
                ));
            }
            run(&mut app, "cam.operation.delete", json!({"operation": saved["operation"]}));
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
    assert!(again.is_empty(), "made again on Save:\n{}\ntried {tried:?}", again.join("\n"));
    let filled = |choice| tried.iter().any(|(c, n)| *c == choice && *n > 0);
    for choice in [
        StrategyChoice::Face,
        StrategyChoice::Pocket,
        StrategyChoice::Contour,
        StrategyChoice::Adaptive,
        StrategyChoice::Adaptive3d,
        StrategyChoice::Parallel,
    ] {
        assert!(filled(choice), "{choice:?} takes the table's numbers: {tried:?}");
    }
}

/// The whole way, with a made-up table in the library folder: a new operation starts at the
/// table's numbers, the saved one remembers which are the table's, a typed one stays typed, and
/// opening it later moves nothing until its tool changes.
#[test]
fn a_saved_operation_remembers_which_numbers_the_shops_table_gave() {
    let dir = std::env::temp_dir().join(format!("solidcraft-op-form-shop-feeds-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let table = |sfm: u32| {
        json!({"format": "solidcraft-shop-feeds", "version": 1, "rows": [
            {"group": "Aluminum", "band": "as supplied", "tool": "end mill", "cut": "adaptive", "size_in": 0.39370079, "sfm": sfm,
                "chip": 0.004, "chip_is": "ipt", "woc_x_dia": 0.2, "doc_x_dia": 1.0, "parts": 12},
        ]})
    };
    std::fs::write(dir.join("shop-feeds.json"), table(1000).to_string()).unwrap();
    let (mut app, setup) = job();
    // The table is no tool library.
    assert_eq!(run(&mut app, "cam.tools.library", json!({"folder": dir.to_string_lossy()}))["libraries"], json!([]));
    run(&mut app, "cam.setup.update", json!({"setup": setup, "material_text": "Aluminum 6061-T6"}));
    app.preferences.cam_tool_library = dir.to_string_lossy().into_owned();
    let p = program(&mut app);
    let st = app.session.world_state().unwrap();
    let mut form = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Adaptive);
    form.geometry = refs_from_selection(&wcs(&app, &st, &setup), &[top(&app)], Geometry::Floors).refs;
    form.top = "20 mm".into();
    form.bottom = "10 mm".into();
    // Asked beside the window: nothing yet, then the same answer as asked at once.
    let ctx = egui::Context::default();
    let mut beside = form.clone();
    let until = web_time::Instant::now() + std::time::Duration::from_secs(60);
    while beside.shop_feeds.answer().is_none() && web_time::Instant::now() < until {
        read_shop_feeds(&app, Some(&ctx), &mut beside);
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    read_shop_feeds(&app, None, &mut form);
    assert!(form.shop_feeds.answer().is_some());
    assert_eq!(beside.shop_feeds.answer(), form.shop_feeds.answer());
    assert_eq!(beside.spindle_rpm, form.spindle_rpm);
    let rpm = form.spindle_rpm.clone();
    assert_ne!(rpm, "9000", "the table's speed goes before the tool's own");
    assert_eq!(form.optimal_load, "2 mm", "0.2 of the diameter");
    form.stepdown = "7 mm".into();

    let (id, params) = form.save_command(&app.session.doc).unwrap();
    assert_eq!(params["fill"], json!(["spindle_rpm", "cutting_feed", "plunge_feed", "stepover"]), "{params}");
    let shown = [params["spindle_rpm"].clone(), params["cutting_feed"].clone(), params["plunge_feed"].clone()];
    let op = run(&mut app, id, params)["operation"].as_str().unwrap().to_string();
    let saved = |app: &SolveApp| app.session.doc.manufacture.setups[0].operations[0].clone();
    let o = saved(&app);
    for (got, shown) in [o.spindle_rpm, o.cutting_feed, o.plunge_feed].into_iter().zip(shown) {
        let shown = shown.as_f64().unwrap();
        assert!((got - shown).abs() <= 1e-6 * shown, "saved {got}, shown {shown}");
    }
    assert_eq!(o.feeds_filled.len(), 4, "{:?}", o.feeds_filled);

    // The table changes; the saved operation opens as it was saved, and says what it is now.
    std::fs::write(dir.join("shop-feeds.json"), table(500).to_string() + " ").unwrap();
    std::thread::sleep(std::time::Duration::from_millis(2100));
    let p = program(&mut app);
    let mut form = OperationForm::edit(&app.session.doc, &p, &op).unwrap();
    read_shop_feeds(&app, None, &mut form);
    assert_eq!((form.spindle_rpm.as_str(), form.stepdown.as_str()), (rpm.as_str(), "7 mm"));
    let (_, now) = form.shop_value(&app.session.doc, ShopField::Rpm).unwrap();
    assert_ne!(now, rpm);
    let (_, params) = form.save_command(&app.session.doc).unwrap();
    assert!(!params["fill"].as_array().is_some_and(|f| f.contains(&json!("spindle_rpm"))), "an old number is not the table's now: {params}");

    // A speed typed over: its feeds are saved as shown, not scaled to it.
    form.use_shop(&app.session.doc, ShopField::Rpm);
    form.use_shop(&app.session.doc, ShopField::CuttingFeed);
    form.spindle_rpm = "3000".into();
    let (id, params) = form.save_command(&app.session.doc).unwrap();
    let feed = params["cutting_feed"].as_f64().unwrap();
    run(&mut app, id, params);
    let o = saved(&app);
    assert_eq!((o.spindle_rpm, o.cutting_feed), (3000.0, feed));
    std::fs::remove_dir_all(&dir).ok();
}

/// Both ways a library tool goes into a job at another T number (Add from library, and picking it
/// in an operation), through to the posted program: a wrong H runs the tool at another one's length.
#[test]
fn a_library_tool_put_at_another_t_number_posts_its_own_h() {
    let (mut app, setup) = job();
    run(&mut app, "cam.setup.update", json!({"setup": setup, "machine": "haas-vf-2ss"}));
    let library = |id: &str, h: u32, d: u32| {
        let mut t = end_mill();
        (t["id"], t["length_offset"], t["diameter_offset"]) = (json!(id), json!(h), json!(d));
        t
    };
    // Add from library: T3 typed as T9.
    let p = program(&mut app);
    let tools = [library("listed", 3, 3), library("own-h", 33, 3)];
    let mut picker = crate::manufacture_tool_picker::LibraryPicker {
        libraries: vec!["VF-2SS".into()],
        tools: tools.to_vec(),
        tool_library: vec![0, 0],
        ..Default::default()
    };
    let job_tools = p["tools"].as_array().unwrap();
    for (i, t) in ["9", "10"].into_iter().enumerate() {
        picker.tick(job_tools, i, true);
        let key = picker.key(i);
        picker.pockets.insert(key, t.into());
    }
    let added = picker.additions(job_tools).unwrap();
    run(&mut app, "cam.tools.add", json!({"tools": added}));
    // Picked in an operation: T3 is taken, so the next free number, T4.
    let p = program(&mut app);
    let mut form = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Face);
    take_library_tool(&mut app, &p, &mut form, library("picked", 3, 3));
    let p = program(&mut app);
    take_library_tool(&mut app, &p, &mut form, library("picked-own-h", 34, 3));
    // Its own number free: nothing to say.
    let mut seventh = library("seventh", 7, 7);
    seventh["number"] = json!(7);
    form.note = None;
    let p = program(&mut app);
    take_library_tool(&mut app, &p, &mut form, seventh);
    assert_eq!((form.tool.as_str(), &form.note), ("seventh", &None));
    // What follows its T number has no mark; what was set apart keeps its number and is marked.
    let p = program(&mut app);
    let apart = |id: &str| crate::manufacture_tool_offsets::apart(p["tools"].as_array().unwrap().iter().find(|t| t["id"] == id).unwrap());
    let marks = ["listed", "own-h", "picked", "picked-own-h"].map(apart);
    assert_eq!(marks, [None, Some("H33".to_string()), None, Some("H34".to_string())]);
    let passes = json!({
        "top": 21.0, "bottom": 20.0, "stepdown": 1.0, "stepover": 5.0, "radial_stock_to_leave": 0.0, "axial_stock_to_leave": 0.0,
        "clearance_height": 40.0, "retract_height": 30.0, "ramp_angle": null, "lead_radius": 0.0
    });
    let kind = json!({"kind": "three_axis", "strategy": "face", "passes": passes});
    for tool in ["listed", "own-h", "picked", "picked-own-h"] {
        run(&mut app, "cam.operation.create", json!({"setup": setup, "tool": tool, "kind": kind}));
    }
    let dir = std::env::temp_dir().join(format!("millmold-h-follows-t-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("a.nc");
    let r = run(&mut app, "cam.post", json!({"setup": setup, "path": path.to_string_lossy(), "program_number": 1234}));
    let nc = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{e}: {r}"));
    let _ = std::fs::remove_dir_all(&dir);
    // The H each tool is called with, in the order cut.
    let code = nc.lines().filter(|l| !l.trim_start().starts_with('('));
    let mut calls: Vec<&str> =
        code.flat_map(str::split_whitespace).filter(|w| w.strip_prefix('H').is_some_and(|n| n.parse::<u32>().is_ok())).collect();
    calls.dedup();
    assert_eq!(calls, ["H9", "H33", "H4", "H34"], "an H set apart from the T number in the library is kept:\n{nc}");
}

/// A new drilling starts feeding .3 in above each hole (the shop's file may say otherwise), and
/// the program's R word is that height; an older one keeps the R it had until it is changed, and
/// no drilling loses its tip through or break through by being opened and saved.
#[test]
fn a_drills_feed_height_is_its_r_plane_in_the_program() {
    let (mut app, _) = job();
    run(&mut app, "document.units", json!({"units": "in"}));
    // Stock flush with the part's top, so nothing stands over the hole.
    let stock = json!({"side": 2.0, "top": 0.0, "bottom": 0.0});
    let setup = run(&mut app, "cam.setup.create", json!({"machine": "haas-vf-2ss", "stock_around": stock}))["setup"].as_str().unwrap().to_string();
    let mut drill = end_mill();
    drill["id"] = json!("dr8");
    drill["number"] = json!(5);
    drill["kind"] = json!("drill");
    drill["diameter"] = json!(8.0);
    drill["tip_angle"] = json!(118f64.to_radians());
    run(&mut app, "cam.tools.add", json!({"tools": [drill]}));
    let p = program(&mut app);
    let mut form = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Drill);
    form.tool = "dr8".into();
    holes_for_tool(&mut app, &mut form);
    assert_eq!(form.geometry.len(), 1);
    assert_eq!(form.drill_feed_height, "0.3 in");
    form.drill_feed_height = ".25".into();
    form.drill_depth = 1;
    form.tip_through = true;
    form.break_through = ".05".into();
    let (id, params) = form.command(&app.session.doc).unwrap();
    let op = run(&mut app, id, params)["operation"].as_str().unwrap().to_string();
    let dir = std::env::temp_dir().join(format!("solidcraft-drill-r-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("r.nc");
    run(&mut app, "cam.post", json!({"setup": setup, "path": path.to_string_lossy(), "program_number": 1}));
    let text = std::fs::read_to_string(&path).unwrap();
    std::fs::remove_dir_all(&dir).ok();
    // R is .25 in over the hole's top.
    let word = |line: &str, w: char| line.split_whitespace().find_map(|t| t.strip_prefix(w)).and_then(|n| n.parse::<f64>().ok());
    let block = text.lines().find(|l| l.contains("G81")).unwrap_or_else(|| panic!("{text}"));
    let saved = app.session.doc.manufacture.setup(&setup).unwrap().clone();
    let top = 20.0 - saved.wcs.origin[2];
    assert!((word(block, 'R').unwrap() - (top / 25.4 + 0.25)).abs() < 2e-4, "{block}");

    let p = program(&mut app);
    let again = OperationForm::edit(&app.session.doc, &p, &op).unwrap();
    assert_eq!((again.drill_feed_height.as_str(), again.drill_depth, again.tip_through), ("0.25 in", 1, true));
    let (_, same) = again.command(&app.session.doc).unwrap();
    assert!((same["kind"]["break_through"].as_f64().unwrap() - 1.27).abs() < 1e-6, "{same}");

    // An older drilling has no feed height: shown as what it does, saved as it was.
    let mut kind = same["kind"].clone();
    kind.as_object_mut().unwrap().remove("feed_height");
    run(&mut app, "cam.operation.update", json!({"operation": op, "kind": kind}));
    let p = program(&mut app);
    let mut old = OperationForm::edit(&app.session.doc, &p, &op).unwrap();
    assert!(old.command(&app.session.doc).unwrap().1["kind"].get("feed_height").is_none());
    old.drill_feed_height = ".1".into();
    assert_eq!(old.command(&app.session.doc).unwrap().1["kind"]["feed_height"], 2.54);
}

/// The clearance to fixtures (George, 2026-12-24: "where can i overide the clearance to be smaller")
/// opens at the setup's distance, .100 without one, and is the toolpath's own once it is changed.
#[test]
fn the_clearance_to_fixtures_is_the_toolpaths_own_once_it_is_changed() {
    let (mut app, _) = job();
    run(&mut app, "document.units", json!({"units": "in"}));
    let setup = run(&mut app, "cam.setup.create", json!({"machine": "haas-vf-2ss"}))["setup"].as_str().unwrap().to_string();
    let mut drill = end_mill();
    drill["id"] = json!("dr8");
    drill["number"] = json!(5);
    drill["kind"] = json!("drill");
    drill["diameter"] = json!(8.0);
    drill["tip_angle"] = json!(118f64.to_radians());
    run(&mut app, "cam.tools.add", json!({"tools": [drill]}));
    let p = program(&mut app);
    let mut form = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Drill);
    form.tool = "dr8".into();
    holes_for_tool(&mut app, &mut form);
    assert_eq!((form.fixture_clearance.as_str(), form.fixture_floor.as_str()), ("0.1 in", "0.1 in"));
    let sent = |form: &OperationForm, app: &SolveApp| form.command(&app.session.doc).unwrap().1.get("fixture_avoid").cloned();
    assert_eq!(sent(&form, &app), None, "left alone, it follows the setup");
    // One box typed in leaves the other at the setup's.
    form.fixture_clearance = ".02".into();
    let one = sent(&form, &app).unwrap();
    assert!((one["set"]["radial"].as_f64().unwrap() - 0.508).abs() < 1e-9 && (one["set"]["axial"].as_f64().unwrap() - 2.54).abs() < 1e-9, "{one}");
    form.fixture_floor = ".02".into();
    let near = |v: &Value| (v["radial"].as_f64().unwrap() - 0.508).abs() < 1e-9 && (v["axial"].as_f64().unwrap() - 0.508).abs() < 1e-9;
    let own = sent(&form, &app).unwrap();
    assert!(near(&own["set"]), "{own}");
    // The toolpath made while the form is open keeps the same distance.
    let (_, draft) = form.draft(&app.session.doc, &p).unwrap();
    assert!((draft.fixture_avoid.unwrap().radial - 0.508).abs() < 1e-9);
    let (id, params) = form.command(&app.session.doc).unwrap();
    let op = run(&mut app, id, params)["operation"].as_str().unwrap().to_string();
    let p = program(&mut app);
    let again = OperationForm::edit(&app.session.doc, &p, &op).unwrap();
    assert_eq!((again.fixture_clearance.as_str(), again.fixture_floor.as_str()), ("0.02 in", "0.02 in"));
    assert_eq!(sent(&again, &app), None, "opened and saved as it is");
    // Less than none is refused by name; none at all is fine.
    let mut form = again;
    form.fixture_clearance = "-.01".into();
    assert!(form.command(&app.session.doc).unwrap_err().contains(tr!("ui.cam_op_fixture_wall")));
    form.fixture_clearance = "0".into();
    form.fixture_floor = "-.01".into();
    assert!(form.command(&app.session.doc).unwrap_err().contains(tr!("ui.cam_op_fixture_floor")));
    form.fixture_floor = ".02".into();
    assert_eq!(sent(&form, &app).unwrap()["set"]["radial"], 0.0);
    // A setup's own distance shows in a new form.
    run(&mut app, "cam.setup.update", json!({"setup": setup, "fixture_avoid": {"set": {"radial": 1.27, "axial": 5.08}}}));
    let p = program(&mut app);
    let mut new = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Drill);
    assert_eq!((new.fixture_clearance.as_str(), new.fixture_floor.as_str()), ("0.05 in", "0.2 in"));
    new.tool = "dr8".into();
    holes_for_tool(&mut app, &mut new);
    assert_eq!(sent(&new, &app), None, "opened and left: the wall's is not made the floor's");
    assert!(!OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Probe).keeps_off_fixtures());
}

/// A blind hole with a drill point, picked by its wall, is drilled with nothing said about the
/// pick; its cone says it is not a hole's wall.
#[test]
fn a_cone_bottom_hole_picked_by_its_wall_is_drilled_with_no_note() {
    let (mut app, setup) = job();
    run(
        &mut app,
        "solid.hole",
        json!({"position": [8, 8, 20], "diameter": 5, "depth": 9, "type": "drilled", "tip_angle": "118 deg", "name": "Blind"}),
    );
    let mut drill = end_mill();
    drill["id"] = json!("dr5");
    drill["number"] = json!(6);
    drill["kind"] = json!("drill");
    drill["diameter"] = json!(5.0);
    drill["tip_angle"] = json!(118f64.to_radians());
    run(&mut app, "cam.tools.add", json!({"tools": [drill]}));
    let named: Vec<(String, Option<FaceSurface>)> = {
        let st = app.session.world_state().unwrap();
        let b = st.body("Part").unwrap();
        solidcraft_engine::doc::naming::face_names(b)
            .iter()
            .cloned()
            .enumerate()
            .map(|(i, n)| (n, solidcraft_kernel::face_surface(&b.body, i)))
            .collect()
    };
    let wall = named.iter().find(|(_, f)| matches!(f, Some(FaceSurface::Cylinder { radius, .. }) if (radius - 2.5).abs() < 1e-9)).unwrap().0.clone();
    // As the form writes it, and as a script may, with no body.
    for pick in [format!("Part::{wall}"), wall] {
        let p = program(&mut app);
        let mut form = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Drill);
        form.tool = "dr5".into();
        form.auto_holes = false;
        form.geometry = vec![pick.clone()];
        let (id, params) = form.command(&app.session.doc).unwrap();
        let op = run(&mut app, id, params)["operation"].as_str().unwrap().to_string();
        run(&mut app, "cam.operation.generate", json!({"operation": op}));
        let t = run(&mut app, "cam.toolpath", json!({"operation": op}))["toolpath"].clone();
        assert!(!t["findings"].to_string().contains("not round"), "{pick} of {named:?}: {}", t["findings"]);
        let depths: Vec<f64> = t["moves"].as_array().unwrap().iter().filter(|m| m.to_string().contains("\"cycle\"")).map(find_depth).collect();
        assert_eq!(depths.len(), 1, "{pick}: {}", t["findings"]);
        // Full size to the foot of the wall: the drill's 118° point goes down into the modelled cone.
        let point = 2.5 / 59f64.to_radians().det_tan();
        assert!((depths[0] - 9.0 - point).abs() < 1e-6, "{depths:?}");
    }
}

/// The first `depth` anywhere in a saved move.
fn find_depth(v: &Value) -> f64 {
    match v {
        Value::Object(m) => {
            m.get("depth").and_then(Value::as_f64).unwrap_or_else(|| m.values().map(find_depth).find(|d| d.is_finite()).unwrap_or(f64::NAN))
        }
        _ => f64::NAN,
    }
}

/// A 2 x 2 x 1/2 in block in an inch design, its Ø1/2 in hole's wall and the cone over it each
/// two half faces, as many STEP files bring them in: the app and the setup's id.
fn split_job() -> (SolveApp, String) {
    use solidcraft_kernel::api::record::Plane;
    use solidcraft_kernel::{SplitTool, split_faces, step_export};
    // Lengths are inches; points are mm.
    let mut s = Session::default();
    let mut go = |id: &str, p: Value| s.execute(id, &p).unwrap_or_else(|e| panic!("{id}: {e}"));
    go("document.units", json!({"units": "in"}));
    go("solid.box", json!({"length": 2, "width": 2, "height": 0.5, "body_name": "Part"}));
    go("solid.cylinder", json!({"radius": 0.25, "height": 0.5, "base": [25.4, 25.4, 0], "operation": "cut", "targets": ["Part"]}));
    go(
        "solid.cone",
        json!({"radius": 0.5, "top_radius": 0.25, "height": 0.25, "base": [25.4, 25.4, 12.7], "axis": [0, 0, -1],
               "operation": "cut", "targets": ["Part"]}),
    );
    let st = s.world_state().unwrap();
    let whole = &st.body("Part").unwrap().body;
    let round: Vec<usize> =
        (0..whole.face_count()).filter(|i| !matches!(solidcraft_kernel::face_surface(whole, *i), Some(FaceSurface::Plane { .. }))).collect();
    let along = Plane { origin: Vec3::new(25.4, 25.4, 0.0), x: Vec3::new(0.0, 1.0, 0.0), y: Vec3::new(0.0, 0.0, 1.0) };
    let halves = split_faces(whole, &round, &SplitTool::Plane(along)).unwrap();
    let path = std::env::temp_dir().join(format!("solidcraft-form-halves-{}-{:?}.step", std::process::id(), std::thread::current().id()));
    std::fs::write(&path, step_export(&[&halves], "SolidCraft").unwrap()).unwrap();
    let mut s = Session::default();
    let mut go = |id: &str, p: Value| s.execute(id, &p).unwrap_or_else(|e| panic!("{id}: {e}"));
    go("document.units", json!({"units": "in"}));
    go("file.insert_step", json!({"path": path.to_string_lossy()}));
    go("cam.tools.add", json!({"tools": [end_mill()]}));
    let setup = go("cam.setup.create", json!({"stock_around": {"side": 0.1, "top": 0.0, "bottom": 0.0}}))["setup"].as_str().unwrap().to_string();
    let _ = std::fs::remove_file(&path);
    (SolveApp::new(s, Services::default()), setup)
}

/// The pieces of [`split_job`]'s hole wall, or of its cone, as picks.
fn split_pieces(app: &SolveApp, cone: bool) -> Vec<Sel> {
    let st = app.session.world_state().unwrap();
    let b = &st.bodies[0];
    (0..b.body.face_count())
        .filter(|i| match solidcraft_kernel::face_surface(&b.body, *i) {
            Some(FaceSurface::Cone { .. }) => cone,
            Some(FaceSurface::Cylinder { .. }) => !cone,
            _ => false,
        })
        .map(|index| Sel::Face { body: b.name.clone(), index, point: Vec3::new(0.0, 0.0, 0.0) })
        .collect()
}

/// A Flow on a countersink starts with its bottom low enough for the ball to touch the whole cone
/// (2026-12-25), follows the tool picked while nobody types one, and keeps a
/// typed one.
#[test]
fn a_flows_bottom_goes_under_a_countersink_as_far_as_its_ball_needs() {
    let (mut app, setup) = split_job();
    let ball = |id: &str, number: i64, d: f64| {
        let mut t = end_mill();
        for (k, v) in [
            ("id", json!(id)),
            ("number", json!(number)),
            ("kind", json!("ball_end_mill")),
            ("diameter", json!(d)),
            ("corner_radius", json!(d / 2.0)),
        ] {
            t[k] = v;
        }
        t
    };
    run(&mut app, "cam.tools.add", json!({"tools": [ball("b3", 11, 4.7625), ball("b4", 12, 6.35)]}));
    let p = program(&mut app);
    let cone = {
        let st = app.session.world_state().unwrap();
        refs_from_selection(&wcs(&app, &st, &setup), &split_pieces(&app, true), Geometry::Surfaces).refs
    };
    let edge = run(&mut app, "cam.geometry.measure", json!({"setup": setup, "refs": cone}))["items"][0]["z_min"].as_f64().unwrap();
    // The cone leans 45 degrees, so the ball touches it this far above its tip.
    let under = |d: f64| edge - 0.5 * d * (1.0 - std::f64::consts::FRAC_1_SQRT_2);
    let bottom = |app: &SolveApp, form: &OperationForm| crate::length_input::eval(&app.session.doc, &form.bottom, ValueKind::Length).unwrap();
    let mut form = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Flow);
    form.geometry = cone.clone();
    for (id, d) in [("b3", 4.7625), ("b4", 6.35)] {
        form.take_tool(&app.session.doc, app.session.doc.manufacture.tool(id).unwrap());
        assert_ne!(form.measured_for, tip_radius(&app.session.doc.manufacture, &form), "the next draw measures again");
        measure(&mut app, &mut form);
        let b = bottom(&app, &form);
        assert!((b - under(d)).abs() < 2e-3, "{id}: {b} against {}", under(d));
    }
    // Saved and opened again it still goes with the tool.
    let (id, params) = form.command(&app.session.doc).unwrap();
    let op = run(&mut app, id, params)["operation"].as_str().unwrap().to_string();
    let p = program(&mut app);
    let mut back = OperationForm::edit(&app.session.doc, &p, &op).unwrap();
    back.take_tool(&app.session.doc, app.session.doc.manufacture.tool("b3").unwrap());
    measure(&mut app, &mut back);
    assert!((bottom(&app, &back) - under(4.7625)).abs() < 2e-3);
    back.bottom = "0.2 in".into();
    measure(&mut app, &mut back);
    assert_eq!(back.bottom, "0.2 in", "a typed bottom stays");
    // The other 3D toolpaths stop at the cone's own bottom edge, as before.
    let mut par = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Parallel);
    par.geometry = cone;
    par.take_tool(&app.session.doc, app.session.doc.manufacture.tool("b3").unwrap());
    measure(&mut app, &mut par);
    assert!((bottom(&app, &par) - edge).abs() < 2e-3);
}

/// One click on a round face takes all of it when it came in as two half faces, for a 3D
/// operation's faces and for holes; a click on the other half takes it out again, and it reads
/// as one pick (Iggy, 2026-12-22: half a cone was cut, with no warning).
#[test]
fn one_click_takes_a_round_face_that_came_in_as_two_halves() {
    let (mut app, setup) = split_job();
    let click = |app: &mut SolveApp, form: &mut OperationForm, face: &Sel| {
        let Sel::Face { body, index, .. } = face else { panic!("a face") };
        run(app, "select.set", json!({"items": [{"type": "face", "body": body, "index": index, "point": [0.0, 0.0, 0.0]}]}));
        live_pick(app, form, false);
        refresh_shown(app, form);
    };
    let p = program(&mut app);
    for (strategy, cone) in
        [(StrategyChoice::SteepShallow, true), (StrategyChoice::Drill, false), (StrategyChoice::Bore, false), (StrategyChoice::Probe, false)]
    {
        let pieces = split_pieces(&app, cone);
        assert!(pieces.len() >= 2, "{pieces:?}");
        let refs = if strategy == StrategyChoice::SteepShallow { pieces.len() } else { 1 };
        let mut form = OperationForm::new(&app.session.doc, &p, &setup, strategy);
        form.geometry.clear();
        click(&mut app, &mut form, &pieces[0]);
        assert_eq!(form.geometry.len(), refs, "{strategy:?}: {:?}", form.geometry);
        assert_eq!(form.shown.rows.len(), 1, "{strategy:?}: one round face is one row");
        assert_eq!(form.shown.rows[0].sels.len(), pieces.len(), "{strategy:?}: every piece lights");
        click(&mut app, &mut form, &pieces[1]);
        assert!(form.geometry.is_empty(), "{strategy:?}: the other half takes it out: {:?}", form.geometry);
    }
    // An older job may name one half of a face to cut, or both halves of a hole: it is one row,
    // and one click on any piece takes all of it out.
    let st = app.session.world_state().unwrap();
    for (strategy, cone, named) in [(StrategyChoice::SteepShallow, true, 1), (StrategyChoice::Drill, false, 2), (StrategyChoice::Bore, false, 2)] {
        let pieces = split_pieces(&app, cone);
        for clicked in &pieces[..2] {
            let mut form = OperationForm::new(&app.session.doc, &p, &setup, strategy);
            form.geometry = refs_from_selection(&wcs(&app, &st, &setup), &pieces[..named], Geometry::Surfaces).refs;
            refresh_shown(&app, &mut form);
            assert_eq!((form.geometry.len(), form.shown.rows.len()), (named, 1), "{strategy:?}");
            click(&mut app, &mut form, clicked);
            assert!(form.geometry.is_empty(), "{strategy:?}, {clicked:?}: {:?}", form.geometry);
        }
    }
    // Holes found by size: the hole once, not once a half.
    let form = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Drill);
    assert_eq!(all_holes(&mut app, &form).len(), 1);
}

/// George (2026-12-23): "i keep getting kicked out of the text boxes while i am trying to change
/// these". Every box of every form keeps the cursor while its toolpath starts and stops being
/// made and while a line above the form comes and goes, and takes what is typed meanwhile.
#[test]
fn every_box_keeps_the_cursor_while_the_toolpath_is_made() {
    use crate::manufacture_window::{Form, form_content, open};
    let (mut app, setup) = job();
    open(&mut app);
    let p = program(&mut app);
    let key = |key, pressed| egui::Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: egui::Modifiers::NONE };
    let mut kinds: Vec<Option<StrategyChoice>> = StrategyChoice::ALL.iter().copied().map(Some).collect();
    kinds.push(None);
    for kind in kinds {
        app.start("cam.setup.create");
        if let Some(choice) = kind {
            let mut form = OperationForm::new(&app.session.doc, &p, &setup, choice);
            form.contour_tabs.on = true;
            app.manufacture.as_mut().unwrap().form = Some(Form::Operation(Box::new(form)));
        }
        let ctx = egui::Context::default();
        let frame = |app: &mut SolveApp, generating: bool, extra: bool, width: f32, events: Vec<egui::Event>| {
            app.manufacture.as_mut().unwrap().live.pretend_generating(generating);
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 3000.0));
            let mut out = ctx.run_ui(egui::RawInput { screen_rect: Some(screen), events, ..Default::default() }, |ui| {
                if extra {
                    ui.label("a line that comes and goes");
                }
                form_content(app, ui);
            });
            out.textures_delta.clear();
            let focused = ctx.memory(|m| m.focused());
            focused.filter(|id| egui::TextEdit::load_state(&ctx, *id).is_some())
        };
        frame(&mut app, false, false, 420.0, vec![]);
        frame(&mut app, false, false, 420.0, vec![]);
        let mut boxes: Vec<egui::Id> = Vec::new();
        for _ in 0..120 {
            let tab = vec![key(egui::Key::Tab, true), key(egui::Key::Tab, false)];
            frame(&mut app, false, false, 420.0, tab);
            let Some(at) = frame(&mut app, false, false, 420.0, vec![]) else { continue };
            if boxes.contains(&at) {
                break;
            }
            boxes.push(at);
            // The narrow form has its picture over the boxes, the wide one beside them.
            let changes = [(true, false, 420.0), (false, false, 420.0), (true, true, 420.0), (false, true, 300.0), (false, false, 420.0)];
            for (generating, extra, width) in changes {
                let now = frame(&mut app, generating, extra, width, vec![egui::Event::Text("1".into())]);
                assert_eq!(now, Some(at), "{kind:?}, box {}, generating {generating}, a line above {extra}, {width} wide", boxes.len());
            }
        }
        assert!(!boxes.is_empty(), "{kind:?} has boxes to type in");
    }
}

/// George's rule: every control explains itself on hover. On 2026-12-23 no box of any toolpath form
/// did, on its label, its picture or the box, with More open or closed.
#[test]
fn every_row_of_every_toolpath_form_explains_itself_on_hover() {
    use crate::manufacture_window::{Form, form_content, open};
    let (mut app, setup) = job();
    open(&mut app);
    let p = program(&mut app);
    let mut silent = Vec::new();
    for kind in StrategyChoice::ALL {
        let form = OperationForm::new(&app.session.doc, &p, &setup, *kind).seeded(&app.session.doc, &p, Some(ShopDefaults::default()));
        app.manufacture.as_mut().unwrap().form = Some(Form::Operation(Box::new(form)));
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        ctx.global_style_mut(|style| style.interaction.tooltip_delay = 0.0);
        let mut time = 0.0;
        let mut frame = |app: &mut SolveApp, events: Vec<egui::Event>| {
            time += 0.5;
            solidcraft_ui_registry::clear_handles();
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(420.0, 3000.0));
            let input = egui::RawInput { screen_rect: Some(screen), time: Some(time), focused: true, events, ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| form_content(app, ui));
            out.textures_delta.clear();
            out.platform_output.accesskit_update.map(|u| u.nodes).unwrap_or_default()
        };
        frame(&mut app, vec![]);
        super::open_lines(&ctx);
        (0..4).for_each(|_| drop(frame(&mut app, vec![])));
        let mut places = Vec::new();
        for part in ["dialog:label:", "dialog:control:", "dialog:widget:"] {
            places.extend(solidcraft_ui_registry::rects(part).into_iter().filter(|(_, r)| r.is_positive()));
        }
        assert!(places.len() > 10, "{kind:?} has rows");
        for (name, rect) in places {
            frame(&mut app, vec![egui::Event::PointerGone]);
            frame(&mut app, vec![egui::Event::PointerMoved(rect.center())]);
            frame(&mut app, vec![]);
            frame(&mut app, vec![]);
            let shows = ctx.memory(|m| m.layer_ids().any(|l| l.order == egui::Order::Tooltip && m.areas().visible_last_frame(&l)));
            if !shows {
                silent.push(format!("{kind:?}: {name}"));
            }
        }
    }
    assert!(silent.is_empty(), "nothing on hover:\n{}", silent.join("\n"));
}

/// George, 2026-12-24, on a drill's form in a narrow panel: "text is overlapping here when the view
/// is squished". No name is cut short, in every type at every width a panel is dragged to.
#[test]
fn no_row_name_is_cut_short_in_a_narrow_panel() {
    use crate::manufacture_window::{Form, form_content, open};
    let (mut app, setup) = job();
    open(&mut app);
    let p = program(&mut app);
    let t = solidcraft_theme::Tokens::get();
    let mut cut = Vec::new();
    for kind in StrategyChoice::ALL {
        for width in [300.0, 335.0, 350.0, 368.0, 390.0, 440.0, 520.0_f32] {
            let form = OperationForm::new(&app.session.doc, &p, &setup, *kind).seeded(&app.session.doc, &p, Some(ShopDefaults::default()));
            app.manufacture.as_mut().unwrap().form = Some(Form::Operation(Box::new(form)));
            let ctx = egui::Context::default();
            super::open_lines(&ctx);
            for step in 0..3 {
                solidcraft_ui_registry::clear_handles();
                let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 3000.0));
                let input = egui::RawInput { screen_rect: Some(screen), time: Some(step as f64), focused: true, ..Default::default() };
                ctx.run_ui(input, |ui| form_content(&mut app, ui)).textures_delta.clear();
            }
            for (name, rect) in solidcraft_ui_registry::rects("dialog:label:").into_iter().filter(|(_, r)| r.is_positive()) {
                let words = name.trim_start_matches("dialog:label:").to_string();
                let need = ctx
                    .fonts_mut(|f| {
                        f.layout_no_wrap(
                            words,
                            egui::FontId::proportional(if rect.height() < t.control_height { t.font_small } else { t.font_label }),
                            t.form_ink,
                        )
                    })
                    .size()
                    .x;
                if need + t.form_icon_size + t.space_4 > rect.width() {
                    cut.push(format!("{kind:?} at {width}: {name} has {} of {need}", rect.width()));
                }
            }
        }
    }
    assert!(cut.is_empty(), "cut short:\n{}", cut.join("\n"));
}

/// Pictures of every form in narrow panels, its lines closed and open, for a person to look at: set
/// the folder to write them to. The 2D Contour has two loops picked, the Drill a hole.
#[test]
fn narrow_panel_evidence() {
    use crate::manufacture_window::{Form, form_content, open};
    use StrategyChoice as S;
    let Some(dir) = std::env::var_os("SOLIDCRAFT_NARROW_FORM_EVIDENCE").map(std::path::PathBuf::from) else { return };
    let language = std::env::var("SOLIDCRAFT_NARROW_FORM_LANGUAGE").unwrap_or_else(|_| "en".into());
    crate::i18n::install();
    let _language = solidcraft_ui_text::scope(&language);
    let (mut app, setup) = job();
    app.preferences.default_units = "in".into();
    run(&mut app, "solid.box", json!({"length": 6, "width": 8, "height": 10, "corner": [30, 5, 10], "operation": "cut", "targets": ["Part"]}));
    // A second hole, not as deep.
    run(&mut app, "solid.cylinder", json!({"diameter": 8, "height": 12.3, "base": [7, 23, 7.7], "operation": "cut", "targets": ["Part"]}));
    run(&mut app, "document.units", json!({"units": "in"}));
    open(&mut app);
    let p = program(&mut app);
    let kinds = [
        S::Probe,
        S::ProbeGeometry,
        S::Face,
        S::Contour,
        S::Pocket,
        S::Drill,
        S::Slot,
        S::Chamfer,
        S::Engrave,
        S::Adaptive,
        S::ThreadMill,
        S::Bore,
        S::Trace,
        S::Adaptive3d,
        S::Parallel,
        S::Flow,
        S::Blend,
        S::SteepShallow,
        S::Contour3d,
    ];
    // The Drill also with a tool that isn't a drill, a tap on the cycle an old file can have it on.
    let mut drills = vec![None; kinds.len()];
    let end = app.session.doc.manufacture.tools[0].clone();
    drills.extend([ToolKind::SpotDrill, ToolKind::Tap, ToolKind::ThreadMill].map(Some));
    for (kind, other) in kinds.into_iter().chain([S::Drill; 3]).zip(drills) {
        for (width, all) in [(250.0, false), (300.0, false), (340.0, true), (440.0_f32, false)] {
            let mut form = OperationForm::new(&app.session.doc, &p, &setup, kind).seeded(&app.session.doc, &p, Some(ShopDefaults::default()));
            if let Some(kind) = other {
                let id = format!("{kind:?}");
                let tool = Tool { id, kind, tip_angle: Some(std::f64::consts::FRAC_PI_2), ..end.clone() };
                let tools = &mut std::sync::Arc::make_mut(&mut app.session.doc_mut().manufacture).tools;
                tools.retain(|t| t.id != tool.id);
                tools.push(tool.clone());
                form.take_tool(&app.session.doc, &tool);
                form.cycle = 0;
            }
            if kind == S::Contour {
                form.contour_tabs.on = all;
                for on in [&(|q: &Vec3| q.x > 29.9 && q.x < 36.1 && q.y > 4.9 && q.y < 13.1 && q.z > 19.9) as &dyn Fn(&Vec3) -> bool, &|q| {
                    q.x < 1e-6 && q.z > 19.9
                }] {
                    click_edge(&mut app, on);
                    live_pick(&mut app, &mut form, false);
                    refresh_shown(&app, &mut form);
                }
            }
            if kind == S::Drill {
                for (x, y) in [(20.0, 15.0), (7.0, 23.0)] {
                    click_edge(&mut app, |q| ((q.x - x).det_hypot(q.y - y) - 4.0).abs() < 1e-6 && q.z > 19.9);
                    live_pick(&mut app, &mut form, false);
                }
                (form.drill_depth, form.dwell) = (usize::from(all), "0.5".into());
            }
            if all && matches!(kind, S::Adaptive3d | S::Parallel) {
                form.tolerance = "0.0123".into();
            }
            // Speeds typed over, so the button that puts them back is there too.
            if width < 320.0 && !form.strategy.is_probe() {
                (form.spindle_rpm, form.cutting_feed) = ("12000".into(), "118.5".into());
            }
            app.manufacture.as_mut().unwrap().form = Some(Form::Operation(Box::new(form)));
            let ctx = crate::fonts::test_context();
            if all {
                super::open_lines(&ctx);
            }
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, if all { 1700.0 } else { 1100.0 }));
            let mut textures = Default::default();
            for step in 0..6 {
                solidcraft_ui_registry::clear_handles();
                let input = egui::RawInput { screen_rect: Some(screen), time: Some(step as f64 * 0.1), focused: true, ..Default::default() };
                let mut out = ctx.run_ui(input, |ui| {
                    ui.painter().rect_filled(screen, 0.0, solidcraft_theme::Tokens::get().dialog_bg);
                    form_content(&mut app, ui);
                });
                crate::ui_kit::test_textures_update(&mut textures, &out.textures_delta);
                out.textures_delta.clear();
                if step == 5 {
                    let shot = crate::ui_kit::test_raster(&ctx, out.shapes, out.pixels_per_point, screen, &textures);
                    let open = if all { "-open" } else { "" };
                    let tool = other.map(|k| format!("-{k:?}")).unwrap_or_default();
                    shot.save(dir.join(format!("{kind:?}{tool}-{width}{open}.png"))).unwrap();
                }
            }
        }
    }
}

/// The wheel turned far enough to reach any form's end.
fn wheel_down() -> egui::Event {
    egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::vec2(0.0, -5000.0),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Unknown,
        modifiers: egui::Modifiers::NONE,
    }
}

/// With the form scrolled to its end on a small screen, the rows slid down one when the line over
/// Save went away after a typed value, so the next value went in the box above (2026-12-23: 1.5 in
/// typed into Stepdown). Nothing moves while a value is typed or its toolpath is made, with More
/// open, the shop's defaults read and a contour deeper than the flutes.
#[test]
fn no_box_moves_while_a_value_is_typed_or_the_toolpath_is_made() {
    use crate::manufacture_window::{Form, form_content, open};
    let (mut app, setup) = job();
    let mut short = end_mill();
    short["flute_length"] = json!(8.0);
    std::sync::Arc::make_mut(&mut app.session.doc_mut().manufacture).tools = vec![serde_json::from_value(short).unwrap()];
    open(&mut app);
    let p = program(&mut app);
    let key = |key, pressed| egui::Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: egui::Modifiers::NONE };
    let mut moved = Vec::new();
    for kind in StrategyChoice::ALL {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut time = 0.0;
        // The tall screen shows every box; the small one scrolls as the cursor goes down the form.
        // How it scrolls is the same for every form, so two are enough there.
        let small = matches!(kind, StrategyChoice::Adaptive3d | StrategyChoice::Contour).then_some(420.0);
        for height in std::iter::once(3000.0).chain(small) {
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(420.0, height));
            let form = OperationForm::new(&app.session.doc, &p, &setup, *kind).seeded(&app.session.doc, &p, Some(ShopDefaults::default()));
            app.manufacture.as_mut().unwrap().form = Some(Form::Operation(Box::new(form)));
            let mut frame = |app: &mut SolveApp, generating: bool, events: Vec<egui::Event>| {
                time += 0.5;
                app.manufacture.as_mut().unwrap().live.pretend_generating(generating);
                let input = egui::RawInput { screen_rect: Some(screen), time: Some(time), events, ..Default::default() };
                let mut out = ctx.run_ui(input, |ui| form_content(app, ui));
                out.textures_delta.clear();
                out.platform_output.accesskit_update.map(|u| u.nodes).unwrap_or_default()
            };
            frame(&mut app, false, vec![]);
            if height > 1000.0 {
                super::open_lines(&ctx);
                (0..4).for_each(|_| drop(frame(&mut app, false, vec![])));
            }
            let mut boxes: Vec<egui::Id> = Vec::new();
            let mut at_end = 0;
            for _ in 0..120 {
                frame(&mut app, true, vec![key(egui::Key::Tab, true), key(egui::Key::Tab, false)]);
                (0..4).for_each(|_| drop(frame(&mut app, true, vec![])));
                let Some(at) = ctx.memory(|m| m.focused()).filter(|id| egui::TextEdit::load_state(&ctx, *id).is_some()) else { continue };
                if boxes.contains(&at) {
                    break;
                }
                boxes.push(at);
                if height < 1000.0 {
                    // Typing in a box half out of sight brings it into view, as it should.
                    frame(&mut app, true, vec![egui::Event::Text("1".into())]);
                    (0..4).for_each(|_| drop(frame(&mut app, true, vec![])));
                    // Then to the form's very end, as far as the box stays in sight.
                    frame(&mut app, true, vec![egui::Event::PointerMoved(egui::pos2(100.0, 100.0)), wheel_down()]);
                    (0..12).for_each(|_| drop(frame(&mut app, true, vec![])));
                    if ctx.read_response(at).is_none_or(|r| r.rect.top() < 40.0) {
                        continue;
                    }
                    at_end += 1;
                }
                let places = || boxes.iter().filter_map(|id| Some((*id, ctx.read_response(*id)?.rect.top()))).collect::<Vec<_>>();
                let before = places();
                for (step, generating, typed) in [("typed", true, "1"), ("nothing to say", false, ""), ("made again", true, "")] {
                    let events = if typed.is_empty() { vec![] } else { vec![egui::Event::Text(typed.into())] };
                    frame(&mut app, generating, events);
                    (0..3).for_each(|_| drop(frame(&mut app, generating, vec![])));
                    let now = places();
                    let slid =
                        |(id, was): &(egui::Id, f32)| now.iter().find(|n| n.0 == *id).map(|n| (*was, n.1)).filter(|(a, b)| (a - b).abs() > 0.5);
                    if let Some((was, is)) = before.iter().find_map(slid) {
                        moved.push(format!("{kind:?}, {height} high, box {}, {step}: {was} to {is}", boxes.len()));
                    }
                }
            }
            assert!(!boxes.is_empty(), "{kind:?} has boxes to type in");
            assert!(height > 1000.0 || at_end > 0, "{kind:?} has boxes in sight at its end");
        }
    }
    assert!(moved.is_empty(), "{}", moved.join("\n"));
}

/// All the forms scroll in one place: after a long one is left scrolled to its end, the next one
/// opens at its top, where it is with nothing opened before it.
#[test]
fn a_form_opens_at_its_top_after_a_long_one_was_scrolled_to_its_end() {
    use crate::manufacture_window::{form_content, open};
    let (mut app, _) = job();
    open(&mut app);
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(420.0, 420.0));
    // The top of the open form's highest box, after `events`.
    let first = |app: &mut SolveApp, ctx: &egui::Context, events: Vec<egui::Event>| {
        let mut events = Some(events);
        let mut nodes = Vec::new();
        for _ in 0..20 {
            let time = Some(ctx.input(|i| i.time) + 0.5);
            let input = egui::RawInput { screen_rect: Some(screen), time, events: events.take().unwrap_or_default(), ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| form_content(app, ui));
            out.textures_delta.clear();
            nodes = out.platform_output.accesskit_update.expect("a tree").nodes;
        }
        let boxes = nodes.iter().filter(|(_, n)| n.role() == egui::accesskit::Role::TextInput);
        boxes.filter_map(|(_, n)| n.bounds()).map(|b| b.y0).fold(f64::INFINITY, f64::min)
    };
    let new = || {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        ctx
    };
    for command in ["cam.operation.manual_nc", "cam.setup.create", "cam.operation.probe", "cam.operation.drill", "cam.operation.contour"] {
        app.manufacture.as_mut().unwrap().form = None;
        app.start(command);
        let alone = first(&mut app, &new(), vec![]);
        assert!((0.0..420.0).contains(&alone), "{command}: {alone}");
        let ctx = new();
        app.manufacture.as_mut().unwrap().form = None;
        app.start("cam.operation.adaptive3d");
        let long = first(&mut app, &ctx, vec![]);
        let end = first(&mut app, &ctx, vec![egui::Event::PointerMoved(egui::pos2(100.0, 100.0)), wheel_down()]);
        assert!(end < long, "scrolled: {long} to {end}");
        app.manufacture.as_mut().unwrap().form = None;
        app.start(command);
        let after = first(&mut app, &ctx, vec![]);
        assert!((after - alone).abs() < 0.5, "{command} opened at {after}, not {alone}");
    }
    // The same kind twice, the first one closed with the panel's X or replaced while open: the
    // form is not drawn in between.
    for command in ["cam.setup.create", "cam.operation.adaptive3d", "cam.operation.contour"] {
        for close in [true, false] {
            let ctx = new();
            app.start(command);
            let top = first(&mut app, &ctx, vec![]);
            // Under the lines of the forms that wait.
            let end = first(&mut app, &ctx, vec![egui::Event::PointerMoved(egui::pos2(100.0, 300.0)), wheel_down()]);
            assert!(end < top, "{command} scrolled: {top} to {end}");
            if close {
                crate::manufacture_window::close_form(&mut app);
            }
            app.start(command);
            let again = first(&mut app, &ctx, vec![]);
            assert!((again - top).abs() < 0.5, "{command} opened again at {again}, not {top} (closed: {close})");
        }
    }
}

/// George's screenshot (2026-12-23): "Add tools first" stayed under a form that had its tool.
#[test]
fn a_form_opens_without_what_was_said_before_it() {
    let (mut app, _) = job();
    crate::manufacture_window::open(&mut app);
    for command in ["cam.operation.adaptive3d", "cam.setup.create", "cam.operation.manual_nc"] {
        let w = app.manufacture.as_mut().unwrap();
        (w.form, w.error) = (None, Some("Add tools first".into()));
        app.start(command);
        let w = app.manufacture.as_ref().unwrap();
        assert!(w.form.is_some(), "{command}: {:?}", w.error);
        assert_eq!(w.error, None, "{command}");
    }
}

/// A box emptied to type a new number in stays empty while the cursor is in it, and has its
/// default again once it is left.
#[test]
fn a_cleared_box_is_not_filled_again_until_it_is_left() {
    let (mut app, setup) = job();
    let p = program(&mut app);
    let ctx = egui::Context::default();
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(420.0, 3000.0));
    let mut form = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Contour);
    let mut frame = |form: &mut OperationForm, events: Vec<egui::Event>| {
        let (mut run, mut error) = (None, None);
        let mut out = ctx.run_ui(egui::RawInput { screen_rect: Some(screen), events, ..Default::default() }, |ui| {
            show(&mut app, ui, &p, form, &mut run, &mut error);
        });
        out.textures_delta.clear();
    };
    frame(&mut form, vec![]);
    frame(&mut form, vec![]);
    let filled = form.stepdown.clone();
    assert!(!filled.is_empty());
    // The cursor in a box of the form, by Tab.
    let mut focused = None;
    for _ in 0..60 {
        let tab = |pressed| egui::Event::Key { key: egui::Key::Tab, physical_key: None, pressed, repeat: false, modifiers: egui::Modifiers::NONE };
        frame(&mut form, vec![tab(true), tab(false)]);
        frame(&mut form, vec![]);
        focused = ctx.memory(|m| m.focused()).filter(|id| egui::TextEdit::load_state(&ctx, *id).is_some());
        if focused.is_some() {
            break;
        }
    }
    let at = focused.expect("a box of the form has the cursor");
    // A box that follows another keeps following while that one is typed in.
    form.bottom = "12.5 mm".into();
    frame(&mut form, vec![]);
    let follows = form.stepdown.clone();
    assert_ne!(follows, filled);
    form.bottom = form.filled.bottom.clone().unwrap();
    frame(&mut form, vec![]);
    assert_eq!(form.stepdown, filled);
    form.stepdown.clear();
    frame(&mut form, vec![]);
    frame(&mut form, vec![]);
    assert_eq!(form.stepdown, "");
    ctx.memory_mut(|m| m.surrender_focus(at));
    frame(&mut form, vec![]);
    frame(&mut form, vec![]);
    assert_eq!(form.stepdown, filled);
}

/// George (2026-12-23): "rgh stratigies should already have stock to leave". Only a new roughing
/// type opens with it, by its tool's size; a typed amount stays, and another type starts at 0.
#[test]
fn a_new_roughing_operation_leaves_stock_by_its_tool() {
    let (mut app, setup) = job();
    let p = program(&mut app);
    let doc = &app.session.doc;
    let shown = |mm: f64| crate::length_input::shown(doc, mm);
    let tool = doc.manufacture.tools[0].clone();
    let leaves = shown(rough_leaves(tool.diameter));
    let none = shown(0.0);
    assert_ne!(leaves, none);
    for &choice in StrategyChoice::ALL {
        let mut form = OperationForm::new(doc, &p, &setup, choice);
        form.tool = tool.id.clone();
        form.drive_defaults(doc);
        let want = if matches!(choice, StrategyChoice::Adaptive | StrategyChoice::Adaptive3d) { &leaves } else { &none };
        assert_eq!((&form.radial_stock, &form.axial_stock), (want, want), "{choice:?}");
    }

    let mut form = OperationForm::new(doc, &p, &setup, StrategyChoice::Adaptive3d);
    form.tool = tool.id.clone();
    form.drive_defaults(doc);
    form.switch_strategy(doc, Some(&tool), StrategyChoice::Pocket);
    form.drive_defaults(doc);
    assert_eq!((form.radial_stock.clone(), form.axial_stock.clone()), (shown(0.0), shown(0.0)));

    // Typed, 0 too, it stays with any type.
    form.switch_strategy(doc, Some(&tool), StrategyChoice::Adaptive);
    form.drive_defaults(doc);
    form.radial_stock = "0".into();
    form.axial_stock = "0.3 mm".into();
    form.drive_defaults(doc);
    form.switch_strategy(doc, Some(&tool), StrategyChoice::Pocket);
    form.drive_defaults(doc);
    assert_eq!((form.radial_stock.as_str(), form.axial_stock.as_str()), ("0", "0.3 mm"));

    // A typed amount of an operation opened to edit is the one it was saved with.
    let mut saved = OperationForm::new(doc, &p, &setup, StrategyChoice::Adaptive);
    saved.tool = tool.id.clone();
    saved.editing = Some("op".into());
    saved.filled = Filled::default();
    saved.drive_defaults(doc);
    assert_eq!(saved.radial_stock, shown(0.0));
}

/// A face group set to Cut starts with what the rest of the toolpath leaves; the same number never
/// becomes the clearance of a group set back to Avoid.
#[test]
fn a_group_set_to_cut_leaves_what_the_toolpath_leaves() {
    let stock = ["0.02 in", "0.01 in"];
    let mut g = GroupForm { role: 1, faces: Vec::new(), first: "0 in".into(), second: String::new(), ..Default::default() };
    g.role_changed(0, stock, "0 in");
    assert_eq!((g.first.as_str(), g.second.as_str()), ("0.02 in", "0.01 in"));
    g.role = 0;
    g.role_changed(1, stock, "0 in");
    assert_eq!((g.first.as_str(), g.second.as_str()), ("0 in", "0 in"));
    // A typed amount stays.
    g.first = "0.1 in".into();
    g.role = 1;
    g.role_changed(0, stock, "0 in");
    assert_eq!((g.first.as_str(), g.second.as_str()), ("0.1 in", "0.01 in"));
}

/// A group cut with the roughing stock doesn't keep it when the type is changed to a finishing one
/// (Verify Vera on #774): a finish would leave those faces heavy. It follows the tool and the
/// stock typed for the rest too; an amount typed for the group stays.
#[test]
fn a_cut_groups_stock_follows_the_type_and_the_tool() {
    let (mut app, setup) = job();
    let [half, quarter] = [("half", 9, 12.7), ("quarter", 10, 6.35)].map(|(id, number, d)| {
        let mut tool = end_mill();
        (tool["id"], tool["number"], tool["diameter"], tool["shaft_diameter"]) = (json!(id), json!(number), json!(d), json!(d));
        run(&mut app, "cam.tools.add", json!({"tools": [tool]}));
        app.session.doc.manufacture.tool(id).unwrap().clone()
    });
    let p = program(&mut app);
    let doc = &app.session.doc;
    let shown = |mm: f64| crate::length_input::shown(doc, mm);
    let mut form = OperationForm::new(doc, &p, &setup, StrategyChoice::Adaptive3d);
    let boxes = |form: &OperationForm| (form.groups[0].first.clone(), form.groups[0].second.clone());
    let both = |text: String| (text.clone(), text);
    form.take_tool(doc, &half);
    form.groups.push(GroupForm::new(&shown(0.0)));
    form.groups[0].role = 1;
    form.drive_defaults(doc);
    assert_eq!(boxes(&form), both(shown(0.508)));
    form.take_tool(doc, &quarter);
    form.drive_defaults(doc);
    assert_eq!(boxes(&form), both(shown(0.254)));
    form.radial_stock = "0.4 mm".into();
    form.drive_defaults(doc);
    assert_eq!(boxes(&form), ("0.4 mm".into(), shown(0.254)));
    form.switch_strategy(doc, Some(&quarter), StrategyChoice::Parallel);
    form.drive_defaults(doc);
    assert_eq!(boxes(&form), both(shown(0.0)), "a finish leaves none of it");

    form.groups[0].first = "0.1 mm".into();
    form.switch_strategy(doc, Some(&quarter), StrategyChoice::Adaptive3d);
    form.drive_defaults(doc);
    assert_eq!(boxes(&form), ("0.1 mm".into(), shown(0.254)), "typed stays");

    // A saved group's amounts are the person's.
    form.groups[0] = GroupForm { role: 1, first: shown(0.0), second: shown(0.0), ..Default::default() };
    form.drive_defaults(doc);
    assert_eq!(boxes(&form), both(shown(0.0)));
}

#[test]
fn a_roughing_operation_leaves_four_percent_of_its_tool_within_limits() {
    // Diameter and what is left, both in inches.
    for (d, leaves) in [(0.5, 0.020), (0.375, 0.015), (0.25, 0.010), (0.2, 0.008), (0.0625, 0.005), (2.0, 0.020), (0.0, 0.020), (f64::NAN, 0.020)] {
        assert!((rough_leaves(d * 25.4) - leaves * 25.4).abs() < 1e-9, "{d}: {}", rough_leaves(d * 25.4) / 25.4);
    }
}

/// Enter with the cursor still in a box saves the values that follow it too: a new Bottom is
/// still one full-depth pass (Verify Vera, 2026-12-23).
#[test]
fn enter_in_a_box_saves_what_follows_it() {
    let (mut app, setup) = job();
    let p = program(&mut app);
    let ctx = egui::Context::default();
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(420.0, 3000.0));
    let mut form = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Contour);
    let edge = level_edges(&app, &setup).remove(0);
    form.geometry = {
        let st = app.session.world_state().unwrap();
        refs_from_selection(&wcs(&app, &st, &setup), std::slice::from_ref(&edge), Geometry::Edges).refs
    };
    let mut frame = |form: &mut OperationForm, events: Vec<egui::Event>| {
        let (mut run, mut error) = (None, None);
        let mut out = ctx.run_ui(egui::RawInput { screen_rect: Some(screen), events, ..Default::default() }, |ui| {
            show(&mut app, ui, &p, form, &mut run, &mut error);
        });
        out.textures_delta.clear();
        assert_eq!(error, None);
        run
    };
    let press = |key, pressed| egui::Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: egui::Modifiers::NONE };
    frame(&mut form, vec![]);
    frame(&mut form, vec![]);
    for _ in 0..60 {
        frame(&mut form, vec![press(egui::Key::Tab, true), press(egui::Key::Tab, false)]);
        frame(&mut form, vec![]);
        if ctx.memory(|m| m.focused()).is_some_and(|id| egui::TextEdit::load_state(&ctx, id).is_some()) {
            break;
        }
    }
    form.top = "21 mm".into();
    form.bottom = "2 mm".into();
    let (_, params) = frame(&mut form, vec![press(egui::Key::Enter, true)]).expect("Enter saves");
    let passes = &params["kind"]["passes"];
    // Its stepdown box follows to the full depth, saved as 0: one pass, or as few as the flutes reach.
    assert_eq!(form.stepdown, "19 mm");
    assert_eq!((passes["bottom"].as_f64(), passes["stepdown"].as_f64()), (Some(2.0), Some(0.0)), "{params}");
}

/// George, 2026-12-23: heights are set by the stock and the fixture, not only the part. A height
/// nobody typed goes over what stands highest; a typed one stays, and says when it is below it.
#[test]
fn clearance_and_retract_go_over_the_stock_and_the_fixture() {
    use crate::manufacture_clear_heights::{below, hover};
    let (mut app, setup) = job();
    run(&mut app, "document.units", json!({"units": "in"}));
    // Half an inch of stock over the part.
    run(&mut app, "cam.setup.update", json!({"setup": setup, "stock_around": {"side": 2.0, "top": 12.7, "bottom": 0.0}}));
    let inch = |app: &SolveApp, text: &str| crate::length_input::eval(&app.session.doc, text, ValueKind::Length).unwrap() / 25.4;
    let part = 20.0 / 25.4;
    let p = program(&mut app);
    let mut form = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Pocket);
    measure(&mut app, &mut form);
    read_clear(&app, None, &mut form);
    let near = |a: f64, b: f64| assert!((a - b).abs() < 2e-4, "{a} is not {b}");
    near(inch(&app, &form.top), part);
    near(inch(&app, &form.retract), part + 0.5 + 0.2);
    near(inch(&app, &form.clearance), part + 0.5 + 0.4);
    // Another pick measures again, and the heights stay over the stock.
    measure(&mut app, &mut form);
    near(inch(&app, &form.retract), part + 0.5 + 0.2);

    // A 3 in clamp beside it (the box in the design's inches): over that, and the hover names it.
    run(&mut app, "solid.box", json!({"length": 0.4, "width": 1.2, "height": 3.0, "corner": [2.4, 0, 0], "operation": "new", "body_name": "Clamp"}));
    run(&mut app, "cam.setup.update", json!({"setup": setup, "fixture_bodies": ["Clamp"]}));
    read_clear(&app, None, &mut form);
    near(inch(&app, &form.retract), 3.2);
    near(inch(&app, &form.clearance), 3.4);
    let clear = form.clear.answer().cloned().unwrap();
    let over = clear.retract.clone().unwrap();
    assert!(hover("Tip.", Some(&over), Some(&clear)).contains("Clamp"));
    assert_eq!(below(&app.session.doc, 25.4 * 3.2, &over), None);

    // Typed under the clamp: it stays, and says by how much it is under.
    form.retract = "2.9".into();
    form.clear = Default::default();
    read_clear(&app, None, &mut form);
    assert_eq!(form.retract, "2.9");
    near(inch(&app, &form.clearance), 3.4);
    let line = below(&app.session.doc, 25.4 * 2.9, &over).unwrap();
    assert!(line.contains("Clamp") && line.contains("0.1"), "{line}");
}

/// Asked beside the window, once: the box is filled when the answer comes, and nothing is asked
/// again until what it depends on changes.
#[test]
fn what_stands_highest_is_worked_out_beside_the_window() {
    let (mut app, setup) = job();
    let p = program(&mut app);
    let mut form = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Pocket);
    let ctx = egui::Context::default();
    let end = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while form.clear.answer().is_none() {
        assert!(std::time::Instant::now() < end, "no answer");
        read_clear(&app, Some(&ctx), &mut form);
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert_eq!(form.retract, "26 mm", "1 mm of stock over the 20 mm part, and 5 over that");
    // Set by hand to see whether it is asked again: it isn't.
    let shown = form.clear.answer().cloned().unwrap();
    form.clear.set_answer(solidcraft_engine::schema::manufacture_toolpath::ClearHeights { retract: None, ..shown });
    read_clear(&app, Some(&ctx), &mut form);
    assert!(form.clear.answer().unwrap().retract.is_none());
}

/// Saved and opened again: a height nobody typed is filled in from what stands there now, and a
/// typed one is as it was typed.
#[test]
fn a_saved_height_nobody_typed_still_follows_the_stock_and_a_typed_one_stays() {
    let (mut app, setup) = job();
    let p = program(&mut app);
    let mut form = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Face);
    measure(&mut app, &mut form);
    read_clear(&app, None, &mut form);
    assert_eq!((form.clearance.as_str(), form.retract.as_str()), ("31 mm", "26 mm"));
    form.clearance = "40 mm".into();
    let (id, params) = form.command(&app.session.doc).unwrap();
    let refs = &params["kind"]["passes"]["height_refs"];
    assert_eq!((&refs["retract"]["follows"], refs["retract"]["offset"].as_f64()), (&json!(true), Some(26.0)), "{refs}");
    assert_eq!((&refs["clearance"]["follows"], refs["clearance"]["offset"].as_f64()), (&Value::Null, Some(40.0)), "{refs}");
    let op = run(&mut app, id, params)["operation"].as_str().unwrap().to_string();

    // 5 mm of stock over the part instead of 1.
    run(&mut app, "cam.setup.update", json!({"setup": setup, "stock_around": {"side": 2.0, "top": 5.0, "bottom": 0.0}}));
    let p = program(&mut app);
    let mut edit = OperationForm::edit(&app.session.doc, &p, &op).unwrap();
    assert_eq!((edit.clearance.as_str(), edit.retract.as_str()), ("40 mm", "26 mm"), "as saved");
    // Saved before the engine has said what stands highest, it goes on following.
    assert!(edit.clear.answer().is_none());
    let (_, params) = edit.command(&app.session.doc).unwrap();
    let refs = &params["kind"]["passes"]["height_refs"];
    assert_eq!((&refs["retract"]["follows"], &refs["clearance"]["follows"]), (&json!(true), &Value::Null), "{refs}");
    read_clear(&app, None, &mut edit);
    assert_eq!((edit.clearance.as_str(), edit.retract.as_str()), ("40 mm", "30 mm"));

    // All typed: plain heights again, as an older build saves them.
    (edit.top, edit.bottom, edit.retract) = ("21.5 mm".into(), "19 mm".into(), "35 mm".into());
    let (_, params) = edit.command(&app.session.doc).unwrap();
    assert!(params["kind"]["passes"].get("height_refs").is_none_or(Value::is_null), "{params}");

    // A box cleared and left goes back to following.
    edit.retract.clear();
    edit.drive_defaults(&app.session.doc);
    assert_eq!(edit.retract, "30 mm");
}

/// Bill, 2026-12-24: an island's top picked with stock over it gave the same top and bottom, so
/// nothing was cut. On the part's top a pocket and a 2D adaptive start at the stock's.
#[test]
fn a_pocket_or_adaptive_on_the_parts_top_starts_at_the_stocks_top() {
    let (mut app, setup) = job();
    // A step 7.62 mm (.3 in) down one end of the part, and .4 in of stock over it all.
    run(&mut app, "solid.box", json!({"length": 12, "width": 30, "height": 20, "corner": [0, 0, 12.38], "operation": "cut", "targets": ["Part"]}));
    run(&mut app, "document.units", json!({"units": "in"}));
    run(&mut app, "cam.setup.update", json!({"setup": setup, "stock_around": {"side": 2.0, "top": 10.16, "bottom": 0.0}}));
    let inch = |app: &SolveApp, text: &str| crate::length_input::eval(&app.session.doc, text, ValueKind::Length).unwrap() / 25.4;
    let near = |a: f64, b: f64| assert!((a - b).abs() < 2e-4, "{a} is not {b}");
    let part = 20.0 / 25.4;
    let st = app.session.world_state().unwrap();
    let up: Vec<(Sel, f64)> = faces(&app)
        .into_iter()
        .filter_map(|(p, s)| match s {
            Some(FaceSurface::Plane { normal, point }) if normal.z > 0.99 => Some((p, point.z / 25.4)),
            _ => None,
        })
        .collect();
    let at = |z: f64| up.iter().find(|(_, h)| (h - z).abs() < 1e-3).unwrap().0.clone();
    let refs = |app: &SolveApp, picks: &[Sel]| refs_from_selection(&wcs(app, &st, &setup), picks, Geometry::Floors).refs;
    let (island, step) = (refs(&app, &[at(part)]), refs(&app, &[at(12.38 / 25.4)]));
    assert_eq!((island.len(), step.len()), (1, 1));
    let p = program(&mut app);
    for strategy in [StrategyChoice::Pocket, StrategyChoice::Adaptive] {
        let mut form = OperationForm::new(&app.session.doc, &p, &setup, strategy);
        form.geometry = island.clone();
        measure(&mut app, &mut form);
        near(inch(&app, &form.top), part + 0.4);
        near(inch(&app, &form.bottom), part);
        read_clear(&app, None, &mut form);
        form.drive_defaults(&app.session.doc);
        near(inch(&app, &form.top), part + 0.4);

        // The step's floor is lower than the part's top: from the part's top, as before.
        form.geometry = [island.clone(), step.clone()].concat();
        measure(&mut app, &mut form);
        form.drive_defaults(&app.session.doc);
        near(inch(&app, &form.top), part);
        near(inch(&app, &form.bottom), 12.38 / 25.4);

        // A typed top stays.
        form.top = "1.0".into();
        form.geometry = island.clone();
        measure(&mut app, &mut form);
        form.drive_defaults(&app.session.doc);
        assert_eq!(form.top, "1.0");
    }
    // A contour of the same top is not touched.
    let mut contour = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Contour);
    contour.geometry = island.clone();
    measure(&mut app, &mut contour);
    near(inch(&app, &contour.top), part);

    // After a face took the stock down to the part, there is none to start over.
    let mut face = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Face);
    measure(&mut app, &mut face);
    face.drive_defaults(&app.session.doc);
    let (id, params) = face.command(&app.session.doc).unwrap();
    let op = run(&mut app, id, params)["operation"].as_str().unwrap().to_string();
    run(&mut app, "cam.operation.generate", json!({"operation": op}));
    let p = program(&mut app);
    let mut form = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Pocket);
    form.geometry = island;
    read_clear(&app, None, &mut form);
    measure(&mut app, &mut form);
    near(inch(&app, &form.top), part);
}

/// A pocket's or 2D adaptive's picks far under the part's top: after a toolpath took the stock down there
/// it starts at that stock. Before, for a typed top and for flutes too short to reach up beside what is
/// left on the walls, as it did.
#[test]
fn a_pocket_or_adaptive_low_on_the_part_starts_at_the_stock_there() {
    let (mut app, setup) = job();
    run(&mut app, "solid.box", json!({"length": 22, "width": 30, "height": 20, "corner": [18, 0, 12], "operation": "cut", "targets": ["Part"]}));
    run(&mut app, "solid.box", json!({"length": 14, "width": 14, "height": 20, "corner": [22, 8, 8], "operation": "cut", "targets": ["Part"]}));
    let st = app.session.world_state().unwrap();
    let floor = faces(&app)
        .into_iter()
        .find(|(_, s)| matches!(s, Some(FaceSurface::Plane { normal, point }) if normal.z > 0.99 && (point.z - 8.0).abs() < 1e-3))
        .unwrap()
        .0;
    let floor = refs_from_selection(&wcs(&app, &st, &setup), &[floor], Geometry::Floors).refs;
    let top = |app: &mut SolveApp, strategy, typed: Option<&str>| {
        let p = program(app);
        let mut form = OperationForm::new(&app.session.doc, &p, &setup, strategy);
        form.geometry = floor.clone();
        measure(app, &mut form);
        if let Some(t) = typed {
            form.top = t.into();
        }
        read_clear(app, None, &mut form);
        form.drive_defaults(&app.session.doc);
        // Picks taken away: as it would start with none.
        let shown = form.top.clone();
        form.geometry.clear();
        measure(app, &mut form);
        read_clear(app, None, &mut form);
        form.drive_defaults(&app.session.doc);
        (shown, form.top)
    };
    let both = [StrategyChoice::Pocket, StrategyChoice::Adaptive];
    for strategy in both {
        assert_eq!(top(&mut app, strategy, None).0, "20 mm", "nothing cut yet");
    }
    let prog = program(&mut app);
    let mut p = OperationForm::new(&app.session.doc, &prog, &setup, StrategyChoice::Face);
    measure(&mut app, &mut p);
    p.bottom = "12 mm".into();
    p.drive_defaults(&app.session.doc);
    let (id, params) = p.command(&app.session.doc).unwrap();
    let op = run(&mut app, id, params)["operation"].as_str().unwrap().to_string();
    run(&mut app, "cam.operation.generate", json!({"operation": op}));
    for strategy in both {
        assert_eq!(top(&mut app, strategy, None), ("12 mm".into(), "20 mm".into()));
        assert_eq!(top(&mut app, strategy, Some("15 mm")).0, "15 mm");
    }
    for t in &mut std::sync::Arc::make_mut(&mut app.session.doc_mut().manufacture).tools {
        t.flute_length = 6.0;
    }
    for strategy in both {
        assert_eq!(top(&mut app, strategy, None).0, "20 mm");
    }
}

/// A bore's Top starts .050 in over the stock standing over the picked hole, and over the hole itself once
/// that is cut away; a typed one stays, and a cleared one goes back.
#[test]
fn a_bore_starts_just_over_its_hole() {
    let (mut app, setup) = job();
    let st = app.session.world_state().unwrap();
    let wall = faces(&app).into_iter().find(|(_, s)| matches!(s, Some(FaceSurface::Cylinder { .. }))).unwrap().0;
    let wall = refs_from_selection(&wcs(&app, &st, &setup), &[wall], Geometry::Holes).refs;
    assert_eq!(wall.len(), 1);
    let shown = |app: &SolveApp, mm: f64| length_input::shown(&app.session.doc, mm);
    let top = |app: &mut SolveApp, typed: &str| {
        let p = program(app);
        let mut form = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Bore);
        form.geometry = wall.clone();
        measure(app, &mut form);
        if !typed.is_empty() {
            form.top = typed.into();
        }
        read_clear(app, None, &mut form);
        form.drive_defaults(&app.session.doc);
        let first = form.top.clone();
        form.top.clear();
        form.drive_defaults(&app.session.doc);
        (first, form.top)
    };
    // The raw stock is 1 mm over the part's 20.
    let over = shown(&app, 21.0 + 1.27);
    assert_eq!(top(&mut app, ""), (over.clone(), over.clone()));
    assert_eq!(top(&mut app, "25 mm"), ("25 mm".into(), over));
    let prog = program(&mut app);
    let mut p = OperationForm::new(&app.session.doc, &prog, &setup, StrategyChoice::Face);
    measure(&mut app, &mut p);
    p.bottom = "20 mm".into();
    p.drive_defaults(&app.session.doc);
    let (id, params) = p.command(&app.session.doc).unwrap();
    let op = run(&mut app, id, params)["operation"].as_str().unwrap().to_string();
    run(&mut app, "cam.operation.generate", json!({"operation": op}));
    assert_eq!(top(&mut app, "").0, shown(&app, 20.0 + 1.27));
}

/// A drill's Top shows where it starts: over the stock standing on the hole, and at the hole once that is
/// cut away, with nothing saved. A typed or measured one is saved, read back, and let go when cleared.
#[test]
fn a_drills_top_follows_the_stock_until_it_is_typed() {
    let (mut app, setup) = job();
    let mut drill = end_mill();
    (drill["id"], drill["number"], drill["kind"], drill["tip_angle"]) = (json!("dr8"), json!(5), json!("drill"), json!(118f64.to_radians()));
    drill["diameter"] = json!(8.0);
    run(&mut app, "cam.tools.add", json!({"tools": [drill]}));
    let form = |app: &mut SolveApp| {
        let p = program(app);
        let mut form = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Drill);
        form.tool = "dr8".into();
        holes_for_tool(app, &mut form);
        assert_eq!(form.geometry.len(), 1);
        read_clear(app, None, &mut form);
        form.drive_defaults(&app.session.doc);
        form
    };
    // The raw stock is 1 mm over the part's 20.
    let mut f = form(&mut app);
    assert_eq!(f.top, "21 mm");
    assert!(f.kind(&app.session.doc).unwrap().get("top").is_none());
    let prog = program(&mut app);
    let mut p = OperationForm::new(&app.session.doc, &prog, &setup, StrategyChoice::Face);
    measure(&mut app, &mut p);
    p.bottom = "20 mm".into();
    p.drive_defaults(&app.session.doc);
    let (id, params) = p.command(&app.session.doc).unwrap();
    let op = run(&mut app, id, params)["operation"].as_str().unwrap().to_string();
    run(&mut app, "cam.operation.generate", json!({"operation": op}));
    assert_eq!(form(&mut app).top, "20 mm");

    f.top = "23 mm".into();
    f.drive_defaults(&app.session.doc);
    assert_eq!(f.top, "23 mm", "typed: it stays");
    let (id, params) = f.command(&app.session.doc).unwrap();
    assert!((params["kind"]["top"]["z"].as_f64().unwrap() - 23.0).abs() < 1e-9, "{params}");
    let op = run(&mut app, id, params)["operation"].as_str().unwrap().to_string();
    let prog = program(&mut app);
    let mut back = OperationForm::edit(&app.session.doc, &prog, &op).unwrap();
    opened_again(&mut app, &mut back);
    read_clear(&app, None, &mut back);
    back.drive_defaults(&app.session.doc);
    assert_eq!(back.top, "23 mm");
    back.top.clear();
    back.drive_defaults(&app.session.doc);
    assert_eq!(back.top, "20 mm");
    assert!(back.kind(&app.session.doc).unwrap().get("top").is_none());
    // Measured from the part's top, and so read back.
    crate::manufacture_height_from::picked(&app.session.doc, &mut back, crate::manufacture_height_view::Height::Top, 20.0, Some(solidcraft_engine::doc::manufacture::model::HeightFrom::ModelTop));
    let kind = back.kind(&app.session.doc).unwrap();
    assert_eq!(kind["top"]["from"]["from"]["kind"], "model_top", "{kind}");
    let (id, params) = back.command(&app.session.doc).unwrap();
    run(&mut app, id, params);
    let prog = program(&mut app);
    let again = OperationForm::edit(&app.session.doc, &prog, &op).unwrap();
    assert_eq!(again.kind(&app.session.doc).unwrap()["top"], kind["top"]);
}

/// On stock left by another setup a face, and a 3D toolpath, start at that stock's top: the face
/// went in at the finished height in one pass, under an inch of raw stock.
#[test]
fn a_face_on_the_last_setups_stock_starts_at_its_top() {
    let (mut app, first) = job();
    // 10 mm of stock under the part, over it once the part is turned over.
    run(&mut app, "cam.setup.update", json!({"setup": first, "stock_around": {"side": 2.0, "top": 1.0, "bottom": 10.0}}));
    let flipped = json!({"part_bodies": ["Part"], "stock": {"kind": "from_setup", "setup": first},
        "wcs": {"origin": [0.0, 0.0, 0.0], "x_axis": [1.0, 0.0, 0.0], "z_axis": [0.0, 0.0, -1.0]}});
    let setup = run(&mut app, "cam.setup.create", flipped)["setup"].as_str().unwrap().to_string();
    let mm = |app: &SolveApp, text: &str| crate::length_input::eval(&app.session.doc, text, ValueKind::Length).unwrap();
    let p = program(&mut app);
    for strategy in [StrategyChoice::Face, StrategyChoice::Adaptive3d] {
        // Both orders the answers come in.
        for clear_first in [true, false] {
            let mut form = OperationForm::new(&app.session.doc, &p, &setup, strategy);
            if clear_first {
                read_clear(&app, None, &mut form);
            }
            measure(&mut app, &mut form);
            read_clear(&app, None, &mut form);
            form.drive_defaults(&app.session.doc);
            assert!((mm(&app, &form.top) - 10.0).abs() < 1e-3, "{strategy:?}: {}", form.top);
            // A typed top stays.
            form.top = "4 mm".into();
            form.drive_defaults(&app.session.doc);
            assert_eq!(form.top, "4 mm");
        }
    }
    let mut face = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Face);
    measure(&mut app, &mut face);
    assert!(mm(&app, &face.bottom).abs() < 1e-6, "down to the part: {}", face.bottom);
}

/// Theo and Bill, 2026-12-24: From outside ticks itself on the part's top with the bottom below
/// it, and nowhere else; a tick by hand stays, and a saved toolpath keeps its own.
#[test]
fn from_outside_ticks_itself_on_the_parts_top_only() {
    let (mut app, setup) = job();
    // A closed pocket 6 mm deep beside the hole.
    run(&mut app, "solid.box", json!({"length": 8, "width": 16, "height": 6, "corner": [4, 6, 14], "operation": "cut", "targets": ["Part"]}));
    let st = app.session.world_state().unwrap();
    let floor = faces(&app)
        .into_iter()
        .find(|(_, s)| matches!(s, Some(FaceSurface::Plane { normal, point }) if normal.z > 0.99 && (point.z - 14.0).abs() < 1e-6))
        .unwrap()
        .0;
    let island = refs_from_selection(&wcs(&app, &st, &setup), &[top(&app)], Geometry::Floors).refs;
    let floor = refs_from_selection(&wcs(&app, &st, &setup), &[floor], Geometry::Floors).refs;
    let mouth: Vec<String> = level_edges(&app, &setup)
        .iter()
        .flat_map(|e| refs_from_selection(&wcs(&app, &st, &setup), std::slice::from_ref(e), Geometry::Edges).refs)
        .collect();
    let p = program(&mut app);
    let pick = |app: &mut SolveApp, form: &mut OperationForm, refs: &[String]| {
        form.geometry = refs.to_vec();
        measure(app, form);
        form.drive_defaults(&app.session.doc);
    };
    let saved = |app: &SolveApp, form: &OperationForm| form.command(&app.session.doc).unwrap().1["kind"]["from_outside"].clone();

    let mut form = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Adaptive);
    pick(&mut app, &mut form, &island);
    assert_eq!(form.bottom, "20 mm");
    assert!(!form.clears_outside(&app.session.doc), "down to the picked face: it is cleared over");
    form.bottom = "5 mm".into();
    assert!(form.clears_outside(&app.session.doc));
    assert_eq!(saved(&app, &form), json!(true));
    // The floor stock counts: a bottom under the face by less than it still cuts to the face.
    form.bottom = "19.9 mm".into();
    form.axial_stock = "0.5 mm".into();
    assert!(!form.clears_outside(&app.session.doc));

    // The same deeper bottom on a floor inside walls, on both, and on an edge at the part's top.
    let edge = mouth.iter().find(|r| {
        let m = run(&mut app, "cam.geometry.measure", json!({"setup": setup, "refs": [r]}));
        m["items"][0]["z_min"].as_f64().is_some_and(|z| (z - 20.0).abs() < 1e-6)
    });
    let edge = vec![edge.unwrap().clone()];
    for refs in [floor.clone(), [island.clone(), floor.clone()].concat(), edge.clone(), [island.clone(), edge].concat()] {
        let mut form = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Adaptive);
        pick(&mut app, &mut form, &refs);
        form.bottom = "5 mm".into();
        assert!(!form.clears_outside(&app.session.doc), "{refs:?}");
        assert_eq!(saved(&app, &form), json!(false), "{refs:?}");
    }

    // Unticked by hand it stays off, saved off and read back off.
    let mut form = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Adaptive);
    pick(&mut app, &mut form, &island);
    form.bottom = "5 mm".into();
    (form.from_outside, form.from_outside_set) = (false, true);
    pick(&mut app, &mut form, &island);
    assert_eq!(saved(&app, &form), json!(false));
    let (id, params) = form.command(&app.session.doc).unwrap();
    let op = run(&mut app, id, params)["operation"].as_str().unwrap().to_string();
    let now = program(&mut app);
    let mut back = OperationForm::edit(&app.session.doc, &now, &op).unwrap();
    measure(&mut app, &mut back);
    back.drive_defaults(&app.session.doc);
    assert!(!back.clears_outside(&app.session.doc), "as it was saved");

    // Stock given as a body has no outline to come in from.
    run(&mut app, "solid.box", json!({"length": 50, "width": 40, "height": 25, "corner": [-5, -5, 0], "operation": "new", "body_name": "Stock"}));
    run(&mut app, "cam.setup.update", json!({"setup": setup, "stock": {"kind": "body", "body": "Stock"}}));
    let mut form = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Adaptive);
    pick(&mut app, &mut form, &island);
    form.bottom = "5 mm".into();
    assert!(!form.clears_outside(&app.session.doc));
}

/// Clicks the one edge of Part whose points are all at height `z` and `r` from the hole's axis.
fn click_round(app: &mut SolveApp, r: f64, z: f64) {
    click_edge(app, |q: &Vec3| ((q.x - 20.0).det_hypot(q.y - 15.0) - r).abs() < 1e-6 && (q.z - z).abs() < 1e-6);
}

/// The look-alike's walk, 2026-12-25: a through hole countersunk from the far side was drilled only
/// to where the countersink starts, and a plain one left its point's cone in the bottom. A new
/// drilling goes through where every hole is open below; a box unticked by hand stays off.
#[test]
fn a_new_drilling_takes_its_point_through_holes_open_below_and_no_others() {
    let mut drill = end_mill();
    for (key, value) in
        [("id", json!("dr8")), ("number", json!(5)), ("kind", json!("drill")), ("diameter", json!(8.0)), ("tip_angle", json!(118f64.to_radians()))]
    {
        drill[key] = value;
    }
    let form_of = |app: &mut SolveApp, setup: &str| {
        run(app, "cam.tools.add", json!({"tools": [drill.clone()]}));
        let p = program(app);
        let mut form = OperationForm::new(&app.session.doc, &p, setup, StrategyChoice::Drill);
        form.tool = "dr8".into();
        holes_for_tool(app, &mut form);
        assert_eq!(form.geometry.len(), 1, "{:?}", form.note);
        refresh_under(app, None, &mut form);
        my_defaults::tip_by_holes(&app.session.doc, &mut form);
        form
    };
    // Plain through, and with a countersink all round its bottom.
    for countersunk in [false, true] {
        let (mut app, setup) = job();
        if countersunk {
            run(&mut app, "solid.chamfer", json!({"edges": [[24, 15, 0]], "distance": 3.0, "body": "Part"}));
        }
        let mut form = form_of(&mut app, &setup);
        assert!(form.tip_through, "countersunk {countersunk}: open {:?}", form.open_under.read);
        form.hole_chamfer = true;
        my_defaults::tip_by_holes(&app.session.doc, &mut form);
        assert!(!form.tip_through, "a hole chamfer's depth is its own");
    }
    // A blind one: the part closes it 5 mm up.
    let (mut app, setup) = job();
    run(&mut app, "solid.cylinder", json!({"diameter": 8, "height": 5, "base": [20, 15, 0], "operation": "join", "targets": ["Part"]}));
    let mut form = form_of(&mut app, &setup);
    assert!(!form.tip_through, "open {:?}", form.open_under.read);
    // Through holes beside it go through by themselves; to a picked face every hole goes there.
    let doc = &app.session.doc;
    let under = |form: &mut OperationForm, open: &[f64]| form.open_under.read = Some(open.to_vec());
    under(&mut form, &[0.0, 1e6, 1e6]);
    assert!(form.point_clears(doc));
    form.drill_depth = DRILL_TO_FACE;
    assert!(!form.point_clears(doc));
    form.drill_depth = 0;
    under(&mut form, &[1e6, 1e6]);
    assert!(form.point_clears(doc));
}

/// Break through starts at .050 in with a through hole picked and at 0 with none, follows the picks and
/// a cleared box, and leaves a typed number alone. A drilling saved so follows on when it is changed;
/// one saved before keeps going past every hole.
#[test]
fn a_drills_break_through_goes_by_the_picked_holes() {
    let mut drill = end_mill();
    for (key, value) in
        [("id", json!("dr8")), ("number", json!(5)), ("kind", json!("drill")), ("diameter", json!(8.0)), ("tip_angle", json!(118f64.to_radians()))]
    {
        drill[key] = value;
    }
    let (mut app, setup) = job();
    run(&mut app, "cam.tools.add", json!({"tools": [drill]}));
    let p = program(&mut app);
    let mut form = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Drill);
    form.tool = "dr8".into();
    holes_for_tool(&mut app, &mut form);
    let doc = &app.session.doc;
    let shown = |mm: f64| length_input::shown(doc, mm);
    let follow = |form: &mut OperationForm, open: &[f64]| {
        form.open_under.read = Some(open.to_vec());
        my_defaults::tip_by_holes(doc, form);
        form.drive_defaults(doc);
    };
    let saved = |form: &OperationForm| {
        let kind = form.kind(doc).unwrap();
        (kind["break_through"].as_f64().unwrap(), kind["tip_through"].as_bool().unwrap(), kind.get("through_only").is_some_and(|v| v == true))
    };
    follow(&mut form, &[0.0]);
    assert_eq!(form.break_through, shown(0.0));
    assert_eq!(saved(&form), (0.0, false, true));
    follow(&mut form, &[0.0, 1e6]);
    assert_eq!(form.break_through, shown(1.27));
    let through = form.kind(doc).unwrap();
    assert_eq!(saved(&form), (1.27, true, true));
    // A tap goes by its own rule, and so does a picked face.
    form.set_cycle("tap");
    follow(&mut form, &[0.0, 1e6]);
    assert_eq!(form.break_through, shown(0.0));
    assert!(!saved(&form).2);
    form.set_cycle("drill");
    follow(&mut form, &[0.0, 1e6]);
    assert_eq!(form.break_through, shown(1.27));
    // Typed, it stays, for the through holes; with none, it is for the blind ones asked for.
    form.break_through = "3 mm".into();
    follow(&mut form, &[0.0]);
    assert_eq!((form.break_through.as_str(), saved(&form)), ("3 mm", (3.0, false, false)));
    follow(&mut form, &[0.0, 1e6]);
    assert_eq!(saved(&form), (3.0, true, true));
    form.break_through.clear();
    follow(&mut form, &[0.0, 1e6]);
    assert_eq!(form.break_through, shown(1.27));

    let (id, mut params) = form.command(doc).unwrap();
    let mut before = through.clone();
    before.as_object_mut().unwrap().remove("through_only");
    let ids = [through, before].map(|kind| {
        params["kind"] = kind;
        run(&mut app, id, params.clone())["operation"].as_str().unwrap().to_string()
    });
    let p = program(&mut app);
    let doc = &app.session.doc;
    let again = ids.map(|op| {
        let mut back = OperationForm::edit(doc, &p, &op).unwrap();
        back.open_under.read = Some(vec![0.0]);
        my_defaults::tip_by_holes(doc, &mut back);
        back.drive_defaults(doc);
        let kind = back.kind(doc).unwrap();
        (back.break_through, kind["break_through"].as_f64().unwrap(), kind.get("through_only").is_some())
    });
    let shown = |mm: f64| length_input::shown(doc, mm);
    assert_eq!(again, [(shown(0.0), 0.0, true), (shown(1.27), 1.27, false)], "the first follows on, the old one is as it was saved");
}

/// The look-alike's walk, 2026-12-25: a contour picked by a slot's floor edge started on Outside, in
/// the part. It starts on the side of the wall the tool can be on; a side chosen by hand stays.
#[test]
fn a_new_contour_starts_on_the_air_side_of_its_wall() {
    let (mut app, setup) = job();
    run(&mut app, "solid.box", json!({"length": 6, "width": 8, "height": 10, "corner": [30, 5, 10], "operation": "cut", "targets": ["Part"]}));
    // A boss on the top.
    run(&mut app, "solid.box", json!({"length": 6, "width": 8, "height": 3, "corner": [4, 5, 20], "operation": "join", "targets": ["Part"]}));
    let p = program(&mut app);
    let pocket = |q: &Vec3, z: f64| q.x > 29.9 && q.x < 36.1 && q.y > 4.9 && q.y < 13.1 && (q.z - z).abs() < 1e-6;
    let boss = |q: &Vec3, z: f64| q.x > 3.9 && q.x < 10.1 && q.y > 4.9 && q.y < 13.1 && (q.z - z).abs() < 1e-6;
    let pick = |app: &mut SolveApp, form: &mut OperationForm, on: &dyn Fn(&Vec3) -> bool| {
        click_edge(app, on);
        live_pick(app, form, false);
        refresh_shown(app, form);
        assert_eq!(form.shown.rows.len(), 1, "{:?} {:?}", form.shown.rows, form.note);
    };
    let new = |app: &SolveApp| OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Contour);
    let cases: [(&str, &dyn Fn(&Vec3) -> bool, Side); 7] = [
        ("the pocket's floor", &|q| pocket(q, 10.0), Side::Inside),
        ("the pocket's top", &|q| pocket(q, 20.0), Side::Inside),
        ("the boss's foot", &|q| boss(q, 20.0), Side::Outside),
        ("the boss's top", &|q| boss(q, 23.0), Side::Outside),
        ("the part's top", &|q| q.x < 1e-6 && (q.z - 20.0).abs() < 1e-6, Side::Outside),
        ("the part's bottom", &|q| q.x < 1e-6 && q.z.abs() < 1e-6, Side::Outside),
        ("the hole's top", &|q| ((q.x - 20.0).det_hypot(q.y - 15.0) - 4.0).abs() < 1e-6 && (q.z - 20.0).abs() < 1e-6, Side::Inside),
    ];
    for (what, on, side) in cases {
        let mut form = new(&app);
        pick(&mut app, &mut form, on);
        assert_eq!(SIDES[form.side], side, "{what}");
    }
    let mut form = new(&app);
    pick(&mut app, &mut form, &|q| pocket(q, 10.0));
    form.put_side(0, 0);
    form.side_set = true;
    refresh_shown(&app, &mut form);
    assert_eq!(form.side, 0, "the person's own side stays");
    // Through Open chain on and off too. A loop picked after it finds its own, unless they were On.
    for open in [true, false] {
        set_open_chain(&mut form, open);
        form.open_chain_set = true;
    }
    refresh_shown(&app, &mut form);
    assert_eq!(form.side, 0, "still theirs");
    for (theirs, next) in [(0, 1), (2, 2)] {
        form.side = theirs;
        form.clear_picks();
        pick(&mut app, &mut form, &|q| pocket(q, 20.0));
        assert_eq!(form.side, next, "{theirs}");
    }

    // Several loops are each on their own side (George, 2026-12-26: "The side selection should be
    // per loop"): the pocket inside, the part's own outline outside.
    let mut form = new(&app);
    pick(&mut app, &mut form, &|q| pocket(q, 20.0));
    let more = |app: &mut SolveApp, form: &mut OperationForm, on: &dyn Fn(&Vec3) -> bool| {
        click_edge(app, on);
        live_pick(app, form, false);
        refresh_shown(app, form);
        form.shown.rows.iter().map(|r| form.side_of(&form.geometry[r.refs[0]])).collect::<Vec<usize>>()
    };
    assert_eq!(more(&mut app, &mut form, &|q| q.x < 1e-6 && (q.z - 20.0).abs() < 1e-6), [1, 0]);
    let long: Vec<f64> = form.shown.rows.iter().map(|r| (r.length.unwrap_or(0.0) * 1e6).round() / 1e6).collect();
    assert!(long[0] > 0.0 && long[1] > long[0], "each line says how long its loop is: {long:?}");
    // Turned by a person it stays, whatever is picked after it, and a new loop still finds its own.
    form.put_side(0, 2);
    form.side_set = true;
    assert_eq!(more(&mut app, &mut form, &|q| boss(q, 23.0)), [2, 0, 0]);
    set_open_chain(&mut form, true);
    set_open_chain(&mut form, false);
    let sides: Vec<usize> = form.shown.rows.iter().map(|r| form.side_of(&form.geometry[r.refs[0]])).collect();
    assert_eq!(sides, [2, 0, 0], "Open chain on and off again changes none");
    // Two picks of one loop, as a file can have them: the first listed is the side of both.
    let mut twice = form.clone();
    let other = twice.shown.rows.pop().unwrap().refs;
    let theirs: Vec<(String, usize)> = other.iter().map(|i| (twice.geometry[*i].clone(), 1)).collect();
    twice.sides.extend(theirs);
    twice.shown.rows[1].refs.extend(&other);
    super::sides_by_walls(&app, &mut twice);
    let joined: Vec<usize> = twice.shown.rows[1].refs.iter().map(|i| twice.side_of(&twice.geometry[*i])).collect();
    assert!(joined.len() > other.len() && joined.iter().all(|side| *side == 0), "{joined:?}");
    // Saved and opened again each loop is on its side: the file names only those off the toolpath's own.
    form.top = "20 mm".into();
    form.bottom = "10 mm".into();
    let (id, params) = form.command(&app.session.doc).unwrap();
    let op = run(&mut app, id, params)["operation"].as_str().unwrap().to_string();
    let p2 = program(&mut app);
    let kind = &p2["setups"][0]["operations"][0]["kind"];
    let off: Vec<(&str, usize)> = form.shown.rows.iter().map(|r| form.geometry[r.refs[0]].as_str()).map(|e| (e, form.side_of(e))).collect();
    let off: Vec<Value> = off.iter().filter(|(_, side)| *side != form.side).map(|(e, side)| json!({"edge": e, "side": SIDES[*side]})).collect();
    assert!(!off.is_empty());
    assert_eq!((&kind["side"], &kind["sides"]), (&json!(SIDES[form.side]), &json!(off)));
    let mut back = OperationForm::edit(&app.session.doc, &p2, &op).unwrap();
    refresh_shown(&app, &mut back);
    let sides: Vec<usize> = back.shown.rows.iter().map(|r| back.side_of(&back.geometry[r.refs[0]])).collect();
    assert_eq!(sides, [2, 0, 0], "as saved: {:?}", back.sides);
    // The first of a loop's picks taken out, which the file names it by: the others keep its side.
    assert!(back.shown.rows[0].refs.len() > 1);
    let first = back.shown.rows[0].refs[0];
    back.geometry.remove(first);
    refresh_shown(&app, &mut back);
    assert_eq!(back.side_of(&back.geometry[back.shown.rows[0].refs[0]]), 2, "{:?}", back.sides);
    // A loop taken out takes its side with it.
    let gone: Vec<usize> = form.shown.rows[0].refs.clone();
    let mut at = 0;
    form.geometry.retain(|_| {
        at += 1;
        !gone.contains(&(at - 1))
    });
    refresh_shown(&app, &mut form);
    assert!(form.sides.keys().all(|pick| form.geometry.contains(pick)), "{:?}", form.sides);
}

/// A loop whose side is a guess says so until a person has looked: a press on the side it is on
/// already is a look too (Vera, 2026-12-26).
#[test]
fn a_press_on_the_side_a_loop_is_on_settles_a_guessed_one() {
    let (mut app, setup) = job();
    let p = program(&mut app);
    let mut form = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Contour);
    click_edge(&mut app, |q| q.x < 1e-6 && (q.z - 20.0).abs() < 1e-6);
    live_pick(&mut app, &mut form, false);
    refresh_shown(&app, &mut form);
    form.unread_sides = form.geometry.iter().cloned().collect();
    assert_eq!((super::unread_loops(&form), form.side), (vec![0], 0));
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(420.0, 3000.0));
    let mut time = 0.0;
    let mut frame = |form: &mut OperationForm, events: Vec<egui::Event>| {
        time += 0.05;
        let input = egui::RawInput { screen_rect: Some(screen), time: Some(time), events, ..Default::default() };
        let mut out = ctx.run_ui(input, |ui| {
            show(&mut app, ui, &p, form, &mut None, &mut None);
        });
        out.textures_delta.clear();
        out.platform_output.accesskit_update.expect("a tree").nodes
    };
    for _ in 0..3 {
        frame(&mut form, vec![]);
    }
    let nodes = frame(&mut form, vec![]);
    let out = nodes.iter().find(|(_, n)| n.label() == Some(tr!("ui.cam_op_pick_out"))).and_then(|(_, n)| n.bounds()).expect("Out on the loop's line");
    let at = egui::pos2(((out.x0 + out.x1) / 2.0) as f32, ((out.y0 + out.y1) / 2.0) as f32);
    let button = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
    for events in [vec![egui::Event::PointerMoved(at)], vec![button(true)], vec![button(false)], vec![]] {
        frame(&mut form, events);
    }
    assert!(super::unread_loops(&form).is_empty(), "{:?}", form.unread_sides);
    assert_eq!((form.side, form.side_set), (0, true));
}

/// The same part's slot, 2026-12-25: from straight above the edge under the mouse is the wall's top
/// one, and the contour then "cuts no depth". It goes down to the wall's foot, never through a floor.
#[test]
fn a_contour_picked_by_the_top_edge_goes_down_to_its_walls_foot() {
    let (mut app, setup) = job();
    run(&mut app, "solid.box", json!({"length": 6, "width": 8, "height": 10, "corner": [30, 5, 10], "operation": "cut", "targets": ["Part"]}));
    // Half the pocket goes 4 mm deeper.
    run(&mut app, "solid.box", json!({"length": 6, "width": 4, "height": 4, "corner": [30, 5, 6], "operation": "cut", "targets": ["Part"]}));
    let p = program(&mut app);
    let pocket = |q: &Vec3, z: f64| q.x > 29.9 && q.x < 36.1 && q.y > 4.9 && q.y < 13.1 && (q.z - z).abs() < 1e-6;
    let cases: [(&str, &dyn Fn(&Vec3) -> bool, &str); 3] = [
        ("the pocket's top: its higher floor", &|q| pocket(q, 20.0), "10 mm"),
        ("the pocket's higher floor: as picked", &|q| pocket(q, 10.0) && q.y > 12.9, "10 mm"),
        ("the part's top", &|q| q.x < 1e-6 && (q.z - 20.0).abs() < 1e-6, "0 mm"),
    ];
    for (what, on, bottom) in cases {
        let mut form = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Contour);
        click_edge(&mut app, on);
        live_pick(&mut app, &mut form, false);
        measure(&mut app, &mut form);
        assert_eq!(form.bottom, bottom, "{what}: {:?} {:?}", form.geometry, form.walls_foot);
        assert_eq!(form.no_depth(&app.session.doc), None, "{what}");
    }
    // One wall alone that ends on both floors: the higher.
    let mut form = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Contour);
    set_open_chain(&mut form, true);
    form.open_chain_set = true;
    click_edge(&mut app, |q| (q.x - 30.0).abs() < 1e-6 && (q.z - 20.0).abs() < 1e-6);
    live_pick(&mut app, &mut form, false);
    measure(&mut app, &mut form);
    assert_eq!((form.geometry.len(), form.bottom.as_str()), (1, "10 mm"));
}

/// Pick on Edge and one edge clicked: that edge is cut and not its loop (Vera, 2026-12-26). It goes
/// by what is picked, so after Chain, or after a chain that came by itself, a loop closes it again.
#[test]
fn an_edge_picked_with_edge_is_cut_alone_and_a_loop_after_it_whole() {
    let (mut app, setup) = job();
    let p = program(&mut app);
    for strategy in [StrategyChoice::Contour, StrategyChoice::Chamfer] {
        let mut form = OperationForm::new(&app.session.doc, &p, &setup, strategy);
        let pick = |app: &mut SolveApp, form: &mut OperationForm| {
            form.geometry.clear();
            refresh_shown(app, form);
            click_edge(app, |q: &Vec3| q.x < 1e-6 && (q.z - 20.0).abs() < 1e-6);
            live_pick(app, form, false);
            refresh_shown(app, form);
            (form.geometry.len(), form.contour_open_chain)
        };
        super::choose_pick(&mut form, 1);
        assert_eq!(pick(&mut app, &mut form), (1, true), "{strategy:?}: Edge");
        super::choose_pick(&mut form, 0);
        assert_eq!(pick(&mut app, &mut form), (4, false), "{strategy:?}: Loop after it");
        super::choose_pick(&mut form, 2);
        assert!(form.contour_open_chain && form.open_chain_set);
        super::choose_pick(&mut form, 1);
        assert_eq!(pick(&mut app, &mut form), (1, true), "{strategy:?}: Edge after Chain");
    }
}

/// A line opened for what one form holds is closed on the next, and one a person opened is not.
#[test]
fn a_line_opened_for_one_form_is_closed_on_the_next() {
    use crate::manufacture_rows::{fold, fold_once_opened, unfold, unfold_once};
    let ctx = egui::Context::default();
    let open = |key: &str| {
        let mut open = false;
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| open = fold(ui, key, None, "Tabs", "4", true));
        out.textures_delta.clear();
        open
    };
    unfold_once(&ctx, "a");
    unfold(&ctx, "b");
    assert!(open("a") && open("b"));
    fold_once_opened(&ctx);
    assert!(!open("a") && open("b"));
}

/// The look-alike's walk, 2026-12-25: from straight above, all there is of a bore to click is its
/// rim, which a probe refused; and its wall left Measure on Surface Z, which measures no bore.
#[test]
fn a_probe_takes_a_bores_rim_as_its_wall_and_measures_a_bore() {
    let (mut app, setup) = job();
    let p = program(&mut app);
    let mut form = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Probe);
    form.pick_into = PickInto::Geometry;
    click_round(&mut app, 4.0, 20.0);
    live_pick(&mut app, &mut form, false);
    assert_eq!(form.geometry.len(), 1, "{:?}", form.note);
    assert_eq!(PROBE_KINDS[form.probe_kind], ProbeKind::Bore);
    let (body, name) = parse_geometry_ref(&form.geometry[0]);
    let st = app.session.world_state().unwrap();
    let names = solidcraft_engine::doc::naming::face_names(st.body(body.unwrap()).unwrap());
    assert!(names.iter().any(|n| n == name), "the wall, a face: {name}");
    // The rim again takes it out, and a flat face is a surface again.
    click_round(&mut app, 4.0, 20.0);
    live_pick(&mut app, &mut form, false);
    assert!(form.geometry.is_empty());
    let Sel::Face { index, .. } = top(&app) else { panic!("a face") };
    run(&mut app, "select.set", json!({"items": [{"type": "face", "body": "Part", "index": index, "point": [0.0, 0.0, 0.0]}]}));
    live_pick(&mut app, &mut form, false);
    assert_eq!(PROBE_KINDS[form.probe_kind], ProbeKind::SurfaceZ);
    // The part's own outline is no bore.
    form.clear_picks();
    click_edge(&mut app, |q: &Vec3| q.x.abs() < 1e-6 && (q.z - 20.0).abs() < 1e-6);
    live_pick(&mut app, &mut form, false);
    assert!(form.geometry.is_empty(), "{:?}", form.geometry);
}

/// George, 2026-12-26: "Probe asks to select the type of operation but it should be able to
/// determine that from the faces I select". Each click sets Measure again; a type chosen by hand
/// stays while the faces fit it.
#[test]
fn a_probe_measures_what_the_faces_picked_say() {
    let (mut app, setup) = job();
    let p = program(&mut app);
    let new = |app: &SolveApp, strategy| {
        let mut form = OperationForm::new(&app.session.doc, &p, &setup, strategy);
        form.pick_into = PickInto::Geometry;
        form
    };
    let click = |app: &mut SolveApp, form: &mut OperationForm, x: f64, y: f64| {
        let is = |s: &Option<FaceSurface>| matches!(s, Some(FaceSurface::Plane { normal, .. }) if (normal.x - x).abs() + (normal.y - y).abs() < 1e-6);
        let Some((Sel::Face { index, .. }, _)) = faces(app).into_iter().find(|(_, s)| is(s)) else { panic!("a wall facing {x}, {y}") };
        run(app, "select.set", json!({"items": [{"type": "face", "body": "Part", "index": index, "point": [0.0, 0.0, 0.0]}]}));
        live_pick(app, form, false);
        PROBE_KINDS[form.probe_kind]
    };
    let mut form = new(&app, StrategyChoice::Probe);
    assert_eq!(click(&mut app, &mut form, -1.0, 0.0), ProbeKind::SurfaceX);
    assert_eq!(click(&mut app, &mut form, 1.0, 0.0), ProbeKind::WebX);
    assert_eq!(click(&mut app, &mut form, 0.0, -1.0), ProbeKind::RectBoss);
    assert_eq!(click(&mut app, &mut form, 0.0, 1.0), ProbeKind::RectBoss);
    // Taken out again: the front and the right wall are a corner, and the right wall a surface.
    click(&mut app, &mut form, 0.0, 1.0);
    assert_eq!(click(&mut app, &mut form, -1.0, 0.0), ProbeKind::CornerExternal);
    assert_eq!(click(&mut app, &mut form, 0.0, -1.0), ProbeKind::SurfaceX);
    // By hand: an angle on that wall stays, until a second wall no angle takes.
    form.probe_kind = PROBE_KINDS.iter().position(|k| *k == ProbeKind::AngleX).unwrap();
    super::measure_what_was_picked(&app, &mut form);
    assert_eq!(PROBE_KINDS[form.probe_kind], ProbeKind::AngleX);
    assert_eq!(click(&mut app, &mut form, -1.0, 0.0), ProbeKind::WebX);
    // An angle asked for along the other axis than its wall's is that wall's angle, not its surface.
    let mut form = new(&app, StrategyChoice::Probe);
    form.probe_kind = PROBE_KINDS.iter().position(|k| *k == ProbeKind::AngleY).unwrap();
    assert_eq!(click(&mut app, &mut form, 1.0, 0.0), ProbeKind::AngleX);
    // By hand first, then the walls for it.
    let mut form = new(&app, StrategyChoice::Probe);
    form.probe_kind = PROBE_KINDS.iter().position(|k| *k == ProbeKind::WebY).unwrap();
    assert_eq!(click(&mut app, &mut form, 0.0, 1.0), ProbeKind::WebY);
    assert_eq!(click(&mut app, &mut form, 0.0, -1.0), ProbeKind::WebY);
    // Probe Geometry offers sizes only: one wall leaves it as it was, two are a web.
    let mut form = new(&app, StrategyChoice::ProbeGeometry);
    form.clear_picks();
    let first = PROBE_KINDS[form.probe_kind];
    assert_eq!(click(&mut app, &mut form, 1.0, 0.0), first);
    assert_eq!(click(&mut app, &mut form, -1.0, 0.0), ProbeKind::WebX);
}

/// The top and the center of a rectangle in one toolpath, from its top alone.
#[test]
fn a_top_of_the_part_brings_its_walls_for_the_center() {
    let (mut app, setup) = job();
    let mut probe = end_mill();
    for (key, value) in [("id", json!("probe6")), ("number", json!(24)), ("kind", json!("probe")), ("diameter", json!(6.0))] {
        probe[key] = value;
    }
    for offset in ["length_offset", "diameter_offset"] {
        probe[offset] = json!(24);
    }
    run(&mut app, "cam.tools.add", json!({"tools": [probe]}));
    let p = program(&mut app);
    let mut form = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Probe);
    // A form not drawn yet has no tool.
    form.tool = "probe6".into();
    form.pick_into = PickInto::Geometry;
    let top = top(&app);
    let Sel::Face { index, .. } = top else { panic!("a face") };
    run(&mut app, "select.set", json!({"items": [{"type": "face", "body": "Part", "index": index, "point": [0.0, 0.0, 0.0]}]}));
    live_pick(&mut app, &mut form, false);
    let surface_z = PROBE_KINDS.iter().position(|k| *k == ProbeKind::SurfaceZ).unwrap();
    assert_eq!(form.kinds_offered(None), [surface_z]);
    let alone = form.geometry.clone();
    let (picks, now) = form.top_and_center(None).expect("a block's top");
    assert!(!now);
    form.pick_top_and_center(picks, None);
    super::measure_what_was_picked(&app, &mut form);
    assert_eq!((form.geometry.len(), PROBE_KINDS[form.probe_kind]), (5, ProbeKind::RectBoss));
    let saved = form.command(&app.session.doc).unwrap().1;
    assert_eq!((saved["kind"]["probe"].as_str(), saved["kind"]["target"].as_array().map(Vec::len)), (Some("rect_boss"), Some(5)));
    // And back to the top alone.
    let (picks, now) = form.top_and_center(None).unwrap();
    assert!(now);
    form.pick_top_and_center(picks, Some(surface_z));
    super::measure_what_was_picked(&app, &mut form);
    assert_eq!((&form.geometry, form.probe_kind), (&alone, surface_z));
}

/// A saved probing opens on the type it was saved with, also where its walls would say another.
#[test]
fn a_saved_probing_keeps_its_type_until_its_faces_change() {
    let (mut app, setup) = job();
    let wall = faces(&app).into_iter().find(|(_, s)| matches!(s, Some(FaceSurface::Plane { normal, .. }) if normal.x > 0.99)).unwrap().0;
    let refs = {
        let st = app.session.world_state().unwrap();
        refs_from_selection(&wcs(&app, &st, &setup), &[wall], Geometry::Surfaces).refs
    };
    let p = program(&mut app);
    let mut form = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Probe);
    form.geometry = refs;
    form.probe_kind_for.clone_from(&form.geometry);
    form.probe_kind = PROBE_KINDS.iter().position(|k| *k == ProbeKind::Bore).unwrap();
    super::measure_what_was_picked(&app, &mut form);
    assert_eq!(PROBE_KINDS[form.probe_kind], ProbeKind::Bore, "nothing was picked since it was read");
}

/// A drill no hole fits says which size it looked for and what to do in its row's hover, not "0 holes ... picked".
#[test]
fn a_drill_that_fits_no_hole_says_so() {
    let (mut app, setup) = job();
    let p = program(&mut app);
    let mut form = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Drill);
    form.tool = "em10".into();
    holes_for_tool(&mut app, &mut form);
    let said = &form.auto_holes_said;
    assert!(form.geometry.is_empty() && form.note.is_none() && said.starts_with("No hole here is 10 mm"), "{:?} {said}", form.note);
}

/// Programming 2-sided plates by hand, 2026-12-25: looking straight down, a click on a hole's edge
/// took its bottom edge, in two halves, and the drill then cut nothing. Any rim is the hole.
#[test]
fn a_click_on_either_rim_of_a_hole_is_the_hole() {
    let (mut app, setup) = job();
    let p = program(&mut app);
    for choice in [StrategyChoice::Drill, StrategyChoice::Bore] {
        for z in [0.0, 20.0] {
            let mut form = OperationForm::new(&app.session.doc, &p, &setup, choice);
            click_round(&mut app, 4.0, z);
            live_pick(&mut app, &mut form, false);
            assert_eq!(form.geometry.len(), 1, "{choice:?} at {z}: {:?}", form.note);
            assert_eq!(form.diameters.len(), 1, "read as a hole");
            // The other rim is the same hole: it goes out again.
            click_round(&mut app, 4.0, 20.0 - z);
            live_pick(&mut app, &mut form, false);
            assert!(form.geometry.is_empty(), "{choice:?} at {z}: {:?}", form.geometry);
        }
    }
}

/// Programming a two-sided plate by hand, 2026-12-25: with Open chain ticked, one click on a slot's
/// floor edge still took the whole loop round the floor.
#[test]
fn a_click_with_open_chain_ticked_takes_one_wall_not_the_loop() {
    let (mut app, setup) = job();
    // A slot out both ends, clear of the hole.
    run(&mut app, "solid.box", json!({"length": 6, "width": 30, "height": 10, "corner": [30, 0, 10], "operation": "cut", "targets": ["Part"]}));
    let p = program(&mut app);
    let foot = |q: &Vec3| (q.x - 30.0).abs() < 1e-6 && (q.z - 10.0).abs() < 1e-6;
    for (ticked, edges) in [(false, 4), (true, 1)] {
        let mut form = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Contour);
        if ticked {
            set_open_chain(&mut form, true);
            form.open_chain_set = true;
        }
        click_edge(&mut app, foot);
        live_pick(&mut app, &mut form, false);
        assert_eq!(form.geometry.len(), edges, "ticked {ticked}: {:?} {:?}", form.geometry, form.note);
    }
}

/// Neither form's Coolant list had air through the tool: a toolpath saved with it read Off, and
/// saving the form turned it off.
#[test]
fn air_through_the_tool_is_a_coolant_choice_in_both_forms() {
    let (mut app, setup) = job();
    let mut blown = end_mill();
    (blown["id"], blown["number"], blown["coolant"]) = (json!("blown"), json!(6), json!("air_through_tool"));
    run(&mut app, "cam.tools.add", json!({"tools": [blown]}));
    let p = program(&mut app);
    let tool = p["tools"].as_array().unwrap().iter().find(|t| t["id"] == "blown").unwrap();
    let (_, params) = crate::manufacture_tools::ToolForm::edit(&app.session.doc, tool).command(&app.session.doc, &p).unwrap();
    assert_eq!(params["tools"][0]["coolant"], "air_through_tool");
    let mut form = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Face);
    form.coolant = 5;
    let (id, params) = form.command(&app.session.doc).unwrap();
    assert_eq!(params["coolant"], "air_through_tool");
    run(&mut app, id, params);
    let p = program(&mut app);
    let saved = &p["setups"][0]["operations"][0];
    let back = OperationForm::edit(&app.session.doc, &p, saved["id"].as_str().unwrap()).unwrap();
    assert_eq!((saved["coolant"].as_str(), back.coolant), (Some("air_through_tool"), 5));
}

/// The same day: Bore's Diameter from and to both read the tool's own size, so Add holes found none.
#[test]
fn a_bores_size_range_starts_at_every_hole_its_tool_goes_in() {
    let (mut app, setup) = job();
    let p = program(&mut app);
    for (choice, to) in [(StrategyChoice::Bore, "8 mm"), (StrategyChoice::Drill, "5 mm")] {
        let mut small = end_mill();
        (small["id"], small["number"], small["diameter"]) = (json!("em5"), json!(6), json!(5.0));
        run(&mut app, "cam.tools.add", json!({"tools": [small]}));
        let mut form = OperationForm::new(&app.session.doc, &p, &setup, choice);
        form.tool = "em5".into();
        read_widest_hole(&mut app, &mut form);
        if let Some((_, [_, widest])) = form.widest_hole {
            let every = all_holes(&mut app, &form);
            assert_eq!(widest, every.iter().map(|(_, d)| *d).fold(0.0, f64::max), "{every:?}");
        }
        form.follow_values(&app.session.doc, false);
        assert_eq!((form.hole_from.as_str(), form.hole_to.as_str()), ("5 mm", to), "{choice:?}");
    }
}

/// With a toolpath form open a click beside a corner takes the edge there: no form has a use for
/// the corner, and a chamfer refused it (trial part run, 2026-12-25).
#[test]
fn beside_a_corner_a_form_takes_the_edge() {
    use crate::viewport::Hit;
    let mut app = SolveApp::new(solidcraft_engine::Session::default(), crate::Services::default());
    app.run("solid.box", json!({"length": 40, "width": 30, "height": 20, "body_name": "Part"})).unwrap();
    let at = cad_values::Vec3::new(0.0, 0.0, 20.0);
    let hits = [Hit::Vertex { body: "Part".into(), point: at }, Hit::Edge { body: "Part".into(), index: 0, mid: at, point: at }];
    let picked = |app: &SolveApp| crate::viewport::candidate(app, &hits).map(|x| x.1);
    assert!(matches!(picked(&app), Some(Sel::Vertex { .. })), "with no form the corner is there to pick");
    let setup = run(&mut app, "cam.setup.create", json!({"part_bodies": ["Part"]}))["setup"].as_str().unwrap().to_string();
    let p = program(&mut app);
    let form = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Chamfer);
    crate::manufacture_window::open(&mut app);
    app.manufacture.as_mut().unwrap().form = Some(crate::manufacture_window::Form::Operation(Box::new(form)));
    assert!(matches!(picked(&app), Some(Sel::Edge { index: 0, .. })), "{:?}", picked(&app));
}

/// A note is saved with its lines and comes back, is taken off when cleared, and while it is typed
/// nothing the live toolpath is made from changes.
#[test]
fn a_note_to_the_operator_is_kept_and_changes_no_toolpath() {
    let (mut app, setup) = job();
    let p = program(&mut app);
    let mut form = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Face);
    let (_, plain) = form.command(&app.session.doc).unwrap();
    assert!(plain.get("note").is_none());
    let before = form.draft(&app.session.doc, &p);
    assert!(before.is_some());
    form.note_to_operator = " Check the bore\nthen turn the clamp ".into();
    assert_eq!(form.draft(&app.session.doc, &p), before);
    let (id, params) = form.command(&app.session.doc).unwrap();
    let made = app.run(id, params).unwrap();
    let op = made["operation"].as_str().unwrap().to_string();
    let saved = |app: &SolveApp| app.session.doc.manufacture.setups[0].operations.iter().find(|o| o.id == op).unwrap().note.clone();
    assert_eq!(saved(&app), "Check the bore\nthen turn the clamp");

    let p = program(&mut app);
    let mut form = OperationForm::edit(&app.session.doc, &p, &op).unwrap();
    assert_eq!(form.note_to_operator, "Check the bore\nthen turn the clamp");
    let before = form.draft(&app.session.doc, &p);
    form.note_to_operator = "Something else".into();
    assert_eq!(form.draft(&app.session.doc, &p), before);
    form.note_to_operator.clear();
    let (id, params) = form.command(&app.session.doc).unwrap();
    app.run(id, params).unwrap();
    assert_eq!(saved(&app), "");
}

#[test]
fn a_typed_probe_depth_starts_at_a_round_number_in_inches() {
    let (mut app, _) = job();
    for (unit, depth, made) in [("mm", "7 mm", "7 mm"), ("in", "0.28 in", "0.2756 in")] {
        run(&mut app, "document.units", json!({"units": unit}));
        assert_eq!(crate::manufacture_operation_form::typed_depth_start(&app.session.doc, 6.0), depth, "{unit}");
        // From the depth Automatic made, 7 mm here, it is no longer than anyone would type.
        assert_eq!(crate::manufacture_operation_form::limit_text(&app.session.doc, 7.0, true), made, "{unit}");
    }
}
