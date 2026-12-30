//! `cam.job.import`: a hand-written job folder (analytic shapes only; nothing here was made by
//! another CAM product) brought into a design's program.

use serde_json::Value;
use solidcraft_derive::json;
use solidcraft_doc::manufacture::model::{LoopSide, OperationKind, Side, Strategy};
use solidcraft_doc::manufacture_locked as locked;

use crate::Session;

fn run(s: &mut Session, id: &str, params: Value) -> Value {
    s.execute(id, &params).unwrap_or_else(|e| panic!("{id} {params}: {e}"))
}

fn tool(id: &str, number: u32, diameter: f64) -> Value {
    json!({
        "id": id, "number": number, "length_offset": number, "diameter_offset": number, "kind": "flat_end_mill",
        "description": id, "vendor": null, "product_id": null, "diameter": diameter,
        "corner_radius": 0.0, "tip_angle": null, "flute_length": 25.0,
        "shoulder_length": 25.0, "body_length": 40.0, "overall_length": 75.0, "shaft_diameter": diameter,
        "flutes": 3, "thread_pitch": null, "material": null, "coolant": "flood", "holder": null
    })
}

fn op(id: &str, tool: &str, moves: &str) -> Value {
    json!({
        "id": id, "name": format!("{id} name"), "setup": "s1", "tool": tool, "spindle_rpm": 8000,
        "cutting_feed": 40, "plunge_feed": 10, "coolant": "flood", "compensation": "computer",
        "comp_side": null, "spindle": "cw", "point": "tip", "moves": moves, "source": "test"
    })
}

fn mv(kind: &str, to: [f64; 3], feed: f64) -> Value {
    json!({"kind": {"kind": kind}, "to": to, "axis": [0, 0, 1], "feed": feed})
}

/// A job folder in inches: one setup with its stock, two tools, and the operations given, each
/// with a short straight cut.
fn folder(ops: &[(&str, &str)], stock: bool) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("moves")).unwrap();
    let mut setup = json!({ "id": "s1", "name": "OP10", "origin": [0, 0, 0], "x_axis": [1, 0, 0], "z_axis": [0, 0, 1], "work_offset": "G54" });
    if stock {
        setup["stock"] = json!({ "min": [-1, -1, -0.5], "max": [1, 1, 0] });
    }
    let mut listed = Vec::new();
    for (i, (id, tool)) in ops.iter().enumerate() {
        let file = format!("moves/{id}.json");
        let y = i as f64 * 0.1;
        let moves = json!([mv("rapid", [0.0, y, 1.0], 0.0), mv("linear", [0.0, y, -0.25], 10.0), mv("linear", [1.0, y, -0.25], 40.0)]);
        std::fs::write(dir.path().join(&file), serde_json::to_vec(&moves).unwrap()).unwrap();
        listed.push(op(id, tool, &file));
    }
    let job = json!({
        "format": "solidcraft-cam-job/1", "units": "inch", "source": "hand-written test", "model": null,
        "setups": [setup], "tools": [tool("em", 1, 12.7), tool("em2", 2, 6.35)], "operations": listed
    });
    std::fs::write(dir.path().join("job.json"), serde_json::to_vec(&job).unwrap()).unwrap();
    dir
}

#[test]
fn a_job_folder_becomes_a_setup_with_unchecked_imported_operations_and_stored_moves() {
    let mut s = Session::default();
    let dir = folder(&[("o1", "em"), ("o2", "em2")], true);
    let r = run(&mut s, "cam.job.import", json!({"path": dir.path().to_string_lossy()}));
    assert_eq!((r["setups"].as_array().unwrap().len(), r["operations"].as_array().unwrap().len(), &r["tools_added"]), (1, 2, &json!(2)), "{r}");

    let m = s.doc.manufacture.clone();
    let setup = &m.setups[0];
    assert_eq!((setup.name.as_str(), setup.operations.len()), ("OP10", 2));
    for o in &setup.operations {
        let l = locked::locked_of(&o.kind).expect("an imported toolpath");
        assert!(l.checked.is_none(), "an imported operation arrives unchecked");
        assert_eq!(l.moves, format!("{}.json", l.moves_hash));
        let moves = locked::read(&s.doc.plugin_data, l, false).expect("its moves are in the design");
        // Inches became millimetres.
        assert!((moves[2].to[0] - 25.4).abs() < 1e-9 && (moves[1].to[2] + 6.35).abs() < 1e-9, "{moves:?}");
    }
    assert!(s.doc.binary_data().contains(&"plugin files"), "a plain JSON design can't hold the moves");

    // The same job again: its tools are reused, its moves are the same stored items.
    let files = s.doc.plugin_data.len();
    let again = run(&mut s, "cam.job.import", json!({"path": dir.path().to_string_lossy()}));
    assert_eq!(again["tools_added"], json!(0), "{again}");
    assert_eq!((s.doc.manufacture.setups.len(), s.doc.manufacture.tools.len(), s.doc.plugin_data.len()), (2, 2, files));

    // One undo takes the second import away whole.
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(s.doc.manufacture.setups.len(), 1);
}

#[test]
fn an_operation_that_is_refused_is_left_out_and_named_and_a_bad_folder_changes_nothing() {
    let mut s = Session::default();
    let dir = folder(&[("o1", "em"), ("o2", "missing-tool")], true);
    let r = run(&mut s, "cam.job.import", json!({"path": dir.path().to_string_lossy()}));
    assert_eq!(r["operations"].as_array().unwrap().len(), 1, "{r}");
    assert!(r["notes"].as_array().unwrap().iter().any(|n| n.as_str().unwrap().contains("o2")), "{r}");

    let before = (s.doc.manufacture.clone(), s.doc.plugin_data.len());
    // No stock in the export and no part in the design to size one from.
    let bare = folder(&[("o1", "em")], false);
    let mut empty = Session::default();
    let e = empty.execute("cam.job.import", &json!({"path": bare.path().to_string_lossy()})).unwrap_err().to_string();
    assert!(e.contains("no stock"), "{e}");
    assert!(empty.doc.manufacture.is_empty() && empty.doc.plugin_data.is_empty());
    // Not a job folder at all.
    let nothing = tempfile::tempdir().unwrap();
    assert!(s.execute("cam.job.import", &json!({"path": nothing.path().to_string_lossy()})).is_err());
    assert_eq!((s.doc.manufacture.clone(), s.doc.plugin_data.len()), before);
}

#[test]
fn with_a_part_in_the_design_a_job_with_no_stock_gets_a_box_around_it() {
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 40, "width": 30, "height": 20, "body_name": "Part"}));
    let bare = folder(&[("o1", "em")], false);
    let r = run(&mut s, "cam.job.import", json!({"path": bare.path().to_string_lossy()}));
    let setup = &s.doc.manufacture.setups[0];
    assert_eq!(setup.part_bodies, ["Part"]);
    assert!(setup.stock_rule.is_some(), "the stock follows the part");
    assert!(r["notes"].as_array().unwrap().iter().any(|n| n.as_str().unwrap().contains("no stock")), "{r}");
}

/// The one note on `op`'s toolpath that says why it can't be edited.
fn why_locked(s: &mut Session, op: &Value) -> Vec<String> {
    run(s, "cam.operation.generate", json!({"operation": op}));
    let t = run(s, "cam.toolpath", json!({"operation": op}));
    let notes = t["toolpath"]["findings"].as_array().unwrap().iter().filter(|f| f["kind"] == "note").cloned().collect::<Vec<_>>();
    notes.iter().map(|f| f["text"].as_str().unwrap().to_string()).collect()
}

#[test]
fn a_toolpath_that_came_in_as_moves_only_says_why() {
    let mut s = Session::default();
    let dir = folder(&[("o1", "em"), ("o2", "em2"), ("o3", "em")], true);
    let file = dir.path().join("job.json");
    let mut job: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    job["operations"][0]["settings"] = json!({"locked_reason": " Face is limited to a\npicked {area} "});
    // A block that can't be read: this program's own reason counts, whatever the exporter said.
    job["operations"][1]["settings"] = json!({"locked_reason": "theirs"});
    job["operations"][1]["rebuild"] = json!({"kind": "face", "no such key": 1});
    // The exporter names what it left out; an entry without a name is passed over.
    job["mmt"] = json!({"skipped_operations": [{"id": "9", "name": "Probe Z", "why": "probing"}, {"why": "nameless"}, 5]});
    std::fs::write(&file, serde_json::to_vec(&job).unwrap()).unwrap();
    let r = run(&mut s, "cam.job.import", json!({"path": dir.path().to_string_lossy()}));
    assert_eq!(r["left_out"], json!(["Probe Z was left out by the export: probing"]), "{r}");
    let ops = r["operations"].as_array().unwrap().clone();
    assert_eq!((ops.len(), r["locked"].as_array().unwrap().len()), (3, 3), "{r}");
    assert_eq!(why_locked(&mut s, &ops[0]), ["Can't be edited here, it came in as moves only: Face is limited to a picked area"]);
    let ours = why_locked(&mut s, &ops[1]);
    assert!(ours.len() == 1 && ours[0].contains("no such key") && !ours[0].contains("theirs"), "{ours:?}");
    // Nobody said: it says that much, and the notes count such toolpaths in one line.
    let none = "the export has its moves but no settings to make it again from";
    assert_eq!(why_locked(&mut s, &ops[2]), [format!("Can't be edited here, it came in as moves only: {none}")]);
    let line = format!("1 toolpath can't be edited: {none}");
    assert_eq!(r["notes"].as_array().unwrap().iter().filter(|n| n.as_str() == Some(line.as_str())).count(), 1, "{r}");
    let said = |of: &str| {
        r["notes"].as_array().unwrap().iter().filter(|n| n.as_str().is_some_and(|n| n.contains(of) && n.contains("imported toolpath only"))).count()
    };
    assert_eq!((said("o1 name"), said("o2 name"), said("o3 name")), (1, 1, 0), "{r}");
}

#[test]
fn an_imported_operation_generates_from_its_stored_moves_and_warns_until_checked() {
    let mut s = Session::default();
    let dir = folder(&[("o1", "em")], true);
    let r = run(&mut s, "cam.job.import", json!({"path": dir.path().to_string_lossy()}));
    let op = r["operations"][0].as_str().unwrap().to_string();
    let g = run(&mut s, "cam.operation.generate", json!({"operation": op}));
    assert_eq!(g["generated"].as_array().map(Vec::len), Some(1), "{g}");
    let t = run(&mut s, "cam.toolpath", json!({"operation": op}));
    let moves = t["toolpath"]["moves"].as_array().unwrap();
    assert_eq!(moves.len(), 3, "{t}");
    let kinds: Vec<&str> = t["toolpath"]["findings"].as_array().unwrap().iter().filter_map(|f| f["kind"].as_str()).collect();
    assert!(kinds.contains(&"locked_not_checked") && kinds.contains(&"locked_holder_unproved"), "{kinds:?}");

    // The stored moves taken away: no moves, and a warning that says so.
    s.doc_mut().plugin_data.clear();
    run(&mut s, "cam.operation.generate", json!({"operation": op}));
    let t = run(&mut s, "cam.toolpath", json!({"operation": op}));
    assert!(t["toolpath"]["moves"].as_array().unwrap().is_empty(), "{t}");
    assert!(t["toolpath"]["findings"].as_array().unwrap().iter().any(|f| f["kind"] == "locked_moves_missing"), "{t}");
}

/// A millimetre job for the test plate (`manufacture_toolpath::tests::plate`: 60 x 40 x 20, a
/// pocket 10..30 x 10..30 with its floor at Z 15, a 6 mm hole 10 deep at X 45 Y 20), its setup at
/// the model's origin, with the operations given as `(id, tool, moves, rebuild)`.
fn plate_job(ops: Vec<(&str, &str, Value, Value)>) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("moves")).unwrap();
    let mut listed = Vec::new();
    for (id, tool, moves, rebuild) in ops {
        let file = format!("moves/{id}.json");
        std::fs::write(dir.path().join(&file), serde_json::to_vec(&moves).unwrap()).unwrap();
        let mut o = op(id, tool, &file);
        o["cutting_feed"] = json!(600);
        o["plunge_feed"] = json!(200);
        o["rebuild"] = rebuild;
        listed.push(o);
    }
    let mut drill = tool("dr", 3, 6.0);
    drill["kind"] = json!("drill");
    drill["tip_angle"] = json!(2.0420352248333655);
    let job = json!({
        "format": "solidcraft-cam-job/1", "units": "mm", "source": "hand-written test", "model": null,
        "setups": [{ "id": "s1", "name": "OP10", "origin": [0, 0, 0], "x_axis": [1, 0, 0], "z_axis": [0, 0, 1], "work_offset": "G54",
                     "stock": { "min": [-2, -2, 0], "max": [62, 42, 21] } }],
        "tools": [tool("em", 1, 10.0), drill, chamfer_mill()], "operations": listed
    });
    std::fs::write(dir.path().join("job.json"), serde_json::to_vec(&job).unwrap()).unwrap();
    dir
}

#[test]
fn rebuilt_operations_find_their_picks_on_the_exact_model_and_keep_the_original_off_beside_them() {
    use crate::cmd::manufacture_toolpath::tests::{face_named, floor_face, plate};
    use solidcraft_doc::manufacture::model::{DrillCycle, OperationKind, Strategy};
    use solidcraft_kernel::FaceSurface;
    let (mut s, _) = plate();
    let pocket_moves = round(15.0, 15.0, 25.0, 25.0, 15.0);
    let contour_moves = round(-5.0, -5.0, 65.0, 45.0, 10.0);
    let drill_moves = json!([
        mv("rapid", [45.0, 20.0, 30.0], 0.0),
        {"kind": {"kind": "cycle", "cycle": {"cycle": "drill", "dwell_s": 0.0}, "depth": 10.0, "retract": 22.0}, "to": [45.0, 20.0, 20.0], "axis": [0, 0, 1], "feed": 150.0}
    ]);
    let dir = plate_job(vec![
        (
            "pocket",
            "em",
            pocket_moves.clone(),
            json!({"kind": "pocket2d", "source_type": "2D Pocket", "top": 20, "bottom": 15, "stepdown": 2.5, "feed_height": 5.08,
                   "picks": {"faces": [{"samples": [[20, 20, 15], [12, 28, 15], [29, 11, 15]]}]}}),
        ),
        (
            "contour",
            "em",
            contour_moves,
            // The plate's top outline, and a loop that is on nothing (whole loops: an open chain
            // stays an imported toolpath).
            json!({"kind": "contour2d", "top": 20, "bottom": 10, "side": "outside",
                   "picks": {"edges": rectangles(&[(0.0, 0.0, 60.0, 40.0, 20.0), (0.0, 0.0, 10.0, 10.0, 50.0)])}}),
        ),
        (
            "drill",
            "dr",
            drill_moves,
            json!({"kind": "drill", "cycle": {"cycle": "drill", "dwell_s": 0}, "picks": {"holes": [{"at": [45, 20, 20], "axis": [0, 0, 1], "depth": 10, "diameter": 6}]}}),
        ),
        // Picked on a face that isn't in this model: it stays an imported toolpath.
        ("gone", "em", pocket_moves, json!({"kind": "pocket2d", "picks": {"faces": [{"samples": [[20, 20, 100]]}]}})),
    ]);
    let r = run(&mut s, "cam.job.import", json!({"path": dir.path().to_string_lossy()}));
    assert_eq!(r["rebuilt"].as_array().unwrap().len(), 3, "{r}");
    assert!(
        r["notes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|n| n.as_str().unwrap().contains("\"gone name\"") && n.as_str().unwrap().contains("none of its picked faces")),
        "{r}"
    );

    let m = s.doc.manufacture.clone();
    let ops = &m.setups.last().unwrap().operations;
    // Rebuilt, original (off) under it, three times; then the one left locked, on.
    assert_eq!(ops.len(), 7);
    for pair in ops[..6].chunks(2) {
        let (live, original) = (&pair[0], &pair[1]);
        let i = live.imported.as_ref().expect("rebuilt");
        assert_eq!(i.original.as_deref(), Some(original.id.as_str()));
        assert!(!live.suppressed && original.suppressed && locked::locked_of(&original.kind).is_some());
        assert_eq!(original.name, format!("{} (imported original)", live.name));
    }
    assert!(ops[6].imported.is_none() && !ops[6].suppressed && locked::locked_of(&ops[6].kind).is_some());

    // The pocket's floor is the plate's own exact floor face.
    let OperationKind::ThreeAxis(Strategy::Pocket2d { faces, passes, .. }) = &ops[0].kind else { panic!("{:?}", ops[0].kind) };
    assert_eq!(faces, &vec![floor_face(&s)]);
    assert_eq!((passes.top, passes.bottom, passes.stepdown, passes.ramp_angle), (20.0, 15.0, 2.5, None));
    // A feed height would leave the pocket empty (the strategies refuse one yet): left out, named.
    assert_eq!(passes.feed_height, None);
    assert!(ops[0].imported.as_ref().unwrap().gaps.iter().any(|g| g.contains("feed height (0.2000 in above the top) was left out")));
    assert_eq!(ops[0].imported.as_ref().unwrap().source, "hand-written test: 2D Pocket");
    // What the job didn't give is named once.
    assert!(ops[0].imported.as_ref().unwrap().gaps.iter().any(|g| g.contains("default was used for") && g.contains("step-over")));

    // The contour takes the top outline; the loop that is on nothing is a gap.
    let OperationKind::ThreeAxis(Strategy::Contour2d { edges, .. }) = &ops[2].kind else { panic!("{:?}", ops[2].kind) };
    assert_eq!(edges.len(), 4, "{edges:?}");
    assert!(ops[2].imported.as_ref().unwrap().gaps.iter().any(|g| g == "4 of 8 picked curves are not on this model"));

    // The drill takes the hole's wall, not anything wider above it; the drill fits.
    let hole = face_named(&s, |f| matches!(f, FaceSurface::Cylinder { radius, .. } if (radius - 3.0).abs() < 1e-9));
    let OperationKind::ThreeAxis(Strategy::Drill { holes, cycle, .. }) = &ops[4].kind else { panic!("{:?}", ops[4].kind) };
    assert_eq!((holes, cycle), (&vec![hole], &DrillCycle::Drill { dwell_s: 0.0 }));
    assert!(!ops[4].imported.as_ref().unwrap().gaps.iter().any(|g| g.contains("does not fit")), "{:?}", ops[4].imported);

    // Every rebuilt operation generates as a live one, red until compared; the original being
    // off, only that.
    for live in [&ops[0], &ops[2], &ops[4]] {
        run(&mut s, "cam.operation.generate", json!({"operation": live.id}));
        let t = run(&mut s, "cam.toolpath", json!({"operation": live.id}));
        let kinds: Vec<&str> = t["toolpath"]["findings"].as_array().unwrap().iter().map(|f| f["kind"].as_str().unwrap_or("")).collect();
        assert!(kinds.contains(&"import_not_compared") && !kinds.contains(&"import_original_active"), "{t}");
    }
}

#[test]
fn a_rebuilt_cut_deeper_than_the_original_or_a_drill_too_big_for_its_hole_is_named() {
    use crate::cmd::manufacture_toolpath::tests::plate;
    let (mut s, _) = plate();
    let pocket_moves =
        json!([mv("rapid", [20.0, 20.0, 25.0], 0.0), mv("linear", [20.0, 20.0, 16.0], 200.0), mv("linear", [25.0, 20.0, 16.0], 600.0)]);
    let drill_moves = json!([
        mv("rapid", [45.0, 20.0, 30.0], 0.0),
        {"kind": {"kind": "cycle", "cycle": {"cycle": "drill", "dwell_s": 0.0}, "depth": 10.0, "retract": 22.0}, "to": [45.0, 20.0, 20.0], "axis": [0, 0, 1], "feed": 150.0}
    ]);
    let dir = plate_job(vec![
        // The original stopped 1 mm above the floor; the rebuild says the floor: it stays locked.
        ("pocket", "em", pocket_moves, json!({"kind": "pocket2d", "top": 20, "bottom": 15, "picks": {"faces": [{"samples": [[20, 20, 15]]}]}})),
        // A 10 mm end mill exported as a drilling cycle in a 6 mm hole.
        (
            "drill",
            "em",
            drill_moves,
            json!({"kind": "drill", "picks": {"holes": [{"at": [45, 20, 20], "axis": [0, 0, 1], "depth": 10, "diameter": 6.5}]}}),
        ),
    ]);
    let r = run(&mut s, "cam.job.import", json!({"path": dir.path().to_string_lossy()}));
    assert_eq!((&r["locked"], &r["editable"]), (&json!(["pocket name"]), &json!(["drill name"])), "{r}");
    assert!(r["notes"].to_string().contains("0.0394 in below the original's deepest cut"), "{r}");
    let m = s.doc.manufacture.clone();
    let ops = &m.setups.last().unwrap().operations;
    let gaps = ops[1].imported.as_ref().unwrap().gaps.join(" | ");
    // The hole is 6 across here, 6.5 in the job; the end mill is not a drill, so no fit line.
    assert!(gaps.contains("across here") && !gaps.contains("does not fit"), "{gaps}");
    assert!(gaps.contains("cycle"), "the cycle took Millmold's default: {gaps}");
}

/// What held a toolpath to part of the job in the other program is not always in the export. On a
/// real part (2026-12-25) a face held to a small picked area was rebuilt over the whole stock and
/// would have cut into the part. The original's own moves show it: such a toolpath stays locked.
#[test]
fn a_toolpath_held_to_part_of_its_picks_in_the_other_program_stays_locked_and_says_why() {
    use crate::cmd::manufacture_toolpath::tests::plate;
    let (mut s, _) = plate();
    let face = json!({"kind": "face", "top": 21, "bottom": 20, "stepdown": 1, "stepover": 7});
    let outline = rectangle(0.0, 0.0, 60.0, 40.0, 20.0);
    let contour = json!({"kind": "contour2d", "top": 20, "bottom": 10, "side": "outside", "picks": {"edges": outline}});
    let pocket = json!({"kind": "pocket2d", "top": 20, "bottom": 15, "picks": {"faces": [{"samples": [[12, 12, 15], [12, 28, 15], [28, 12, 15], [28, 28, 15]]}]}});
    let chamfer = json!({"kind": "chamfer2d", "chamfer_width": 0.2032, "tip_offset": 0.762, "picks": {"edges": outline}});
    // Down one long side of the plate and across an end, 3 of its 4 sides.
    let three_sides = |d: f64, z: f64| {
        json!([
            mv("rapid", [-d, -d, 30.0], 0.0),
            mv("linear", [-d, -d, z], 200.0),
            mv("linear", [60.0 + d, -d, z], 600.0),
            mv("linear", [60.0 + d, 40.0 + d, z], 600.0),
            mv("linear", [-d, 40.0 + d, z], 600.0)
        ])
    };
    // All the way round higher up, then only part of the way at the bottom.
    let mut two_levels = round(-5.0, -5.0, 65.0, 45.0, 15.0).as_array().unwrap().clone();
    two_levels.extend(three_sides(5.0, 10.0).as_array().unwrap().clone());
    let dir = plate_job(vec![
        ("face all", "em", faced(-2.0, 42.0), face.clone()),
        ("face part", "em", faced(-2.0, 12.0), face),
        ("contour all", "em", round(-5.0, -5.0, 65.0, 45.0, 10.0), contour.clone()),
        ("contour part", "em", three_sides(5.0, 10.0), contour.clone()),
        ("contour lower part", "em", Value::Array(two_levels), contour.clone()),
        // A tapered wall: its bottom pass runs 1 mm further out than the cutter's radius.
        ("contour tapered", "em", round(-6.0, -6.0, 66.0, 46.0, 10.0), contour.clone()),
        // One of its four walls tapered, the other three straight.
        ("contour one tapered", "em", round(-5.0, -5.0, 66.0, 45.0, 10.0), contour.clone()),
        // Down to 9.238, .03 in past the bottom the job gives.
        ("contour short", "em", round(-5.0, -5.0, 65.0, 45.0, 9.238), contour),
        ("pocket all", "em", round(15.0, 15.0, 25.0, 25.0, 15.0), pocket.clone()),
        ("pocket part", "em", round(15.0, 15.0, 16.0, 25.0, 15.0), pocket),
        ("chamfer part", "ch", three_sides(0.762, 19.0348), chamfer),
    ]);
    let r = run(&mut s, "cam.job.import", json!({"path": dir.path().to_string_lossy()}));
    assert_eq!(r["editable"], json!(["face all name", "contour all name", "contour short name", "pocket all name"]), "{r}");
    let notes: Vec<&str> = r["notes"].as_array().unwrap().iter().filter_map(|n| n.as_str()).collect();
    for (name, why) in [
        ("face part", "faces only part of the stock"),
        ("contour part", "only part of its picked edges"),
        ("contour lower part", "only part of its picked edges"),
        ("contour tapered", "stays further from the picked edges"),
        ("contour one tapered", "stays further from the picked edges"),
        ("pocket part", "only part of its picked floor"),
        ("chamfer part", "only part of its picked edges"),
    ] {
        assert!(notes.iter().any(|n| n.contains(&format!("\"{name} name\"")) && n.contains(why)), "{name}: {notes:?}");
    }
    let ops = &s.doc.manufacture.setups.last().unwrap().operations;
    let short = ops.iter().find(|o| o.name == "contour short name").unwrap();
    let gaps = short.imported.as_ref().unwrap().gaps.join(" | ");
    assert!(gaps.contains("stops 0.0300 in above the original's deepest cut"), "{gaps}");
    let all = ops.iter().find(|o| o.name == "contour all name").unwrap();
    assert!(!all.imported.as_ref().unwrap().gaps.join(" ").contains("deepest cut"));
}

/// Brings `jobs` in on `s` and says which stay editable, each just inside what may differ from its
/// original or just past it.
fn editable_of(s: &mut Session, jobs: Vec<(&str, &str, Value, Value, Option<&str>)>) {
    let expected: Vec<(String, Option<String>)> = jobs.iter().map(|j| (j.0.to_string(), j.4.map(str::to_string))).collect();
    let dir = plate_job(jobs.into_iter().map(|(name, tool, moves, block, _)| (name, tool, moves, block)).collect());
    brought_in(s, dir.path(), &expected);
}

fn brought_in(s: &mut Session, folder: &std::path::Path, expected: &[(String, Option<String>)]) {
    let r = run(s, "cam.job.import", json!({"path": folder.to_string_lossy()}));
    let notes: Vec<&str> = r["notes"].as_array().unwrap().iter().filter_map(|n| n.as_str()).collect();
    for (name, why) in expected {
        let editable = r["editable"].as_array().unwrap().contains(&json!(format!("{name} name")));
        assert_eq!(editable, why.is_none(), "{name}: {notes:?}");
        if let Some(why) = why {
            assert!(notes.iter().any(|n| n.contains(&format!("\"{name} name\"")) && n.contains(why)), "{name}: {notes:?}");
        }
    }
}

/// The other program may have made a toolpath on another model than the setup's part. A job that
/// doesn't say is told of once, with how many came in editable.
#[test]
fn an_export_that_does_not_say_which_model_it_cut_is_told_of_once() {
    use crate::cmd::manufacture_toolpath::tests::plate;
    for (said, line) in
        [(0, Some("if 2 editable toolpaths were made on another model")), (1, Some("if 1 editable toolpath was made on another model")), (2, None)]
    {
        let (mut s, _) = plate();
        let block = || contour_block(20.0, 10.0, rectangle(0.0, 0.0, 60.0, 40.0, 20.0));
        let cut = || round(-5.0, -5.0, 65.0, 45.0, 10.0);
        let dir = plate_job(vec![("a", "em", cut(), block()), ("b", "em", cut(), block())]);
        let file = dir.path().join("job.json");
        let mut job: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        for o in job["operations"].as_array_mut().unwrap().iter_mut().take(said) {
            o["settings"] = json!({"own_model": "none"});
        }
        std::fs::write(&file, serde_json::to_vec(&job).unwrap()).unwrap();
        let r = run(&mut s, "cam.job.import", json!({"path": dir.path().to_string_lossy()}));
        assert_eq!(r["editable"].as_array().unwrap().len(), 2, "{r}");
        let told: Vec<&str> = r["notes"].as_array().unwrap().iter().filter_map(|n| n.as_str()).filter(|n| n.contains("another model")).collect();
        assert_eq!(told.len(), usize::from(line.is_some()), "{told:?}");
        assert!(line.is_none_or(|l| told[0].contains(l)), "{told:?}");
    }
}

/// Once round the plate's outside at `z`, `off` its sides, but on the last side only down to `end`.
fn round_until(off: f64, z: f64, end: f64) -> Value {
    json!([
        mv("rapid", [-off, -off, z + 10.0], 0.0),
        mv("linear", [-off, -off, z], 200.0),
        mv("linear", [60.0 + off, -off, z], 600.0),
        mv("linear", [60.0 + off, 40.0 + off, z], 600.0),
        mv("linear", [-off, 40.0 + off, z], 600.0),
        mv("linear", [-off, end, z], 600.0)
    ])
}

/// Each wall is held to the tool's own place beside it: .002 in off it and a tenth of the cutter
/// along it.
#[test]
fn a_rebuilt_contour_runs_where_the_original_ran_along_every_wall() {
    use crate::cmd::manufacture_toolpath::tests::plate;
    let (mut s, _) = plate();
    let outline = rectangle(0.0, 0.0, 60.0, 40.0, 20.0);
    let block =
        |stock: f64| json!({"kind": "contour2d", "top": 20, "bottom": 10, "side": "outside", "wall_stock": stock, "picks": {"edges": outline}});
    let rim = json!({"kind": "contour2d", "top": 20, "bottom": 15, "side": "inside", "picks": {"edges": rectangle(10.0, 10.0, 30.0, 30.0, 20.0)}});
    editable_of(
        &mut s,
        vec![
            ("near", "em", round(-5.0, -5.0, 65.04, 45.0, 10.0), block(0.0), None),
            ("far", "em", round(-5.0, -5.0, 65.2, 45.0, 10.0), block(0.0), Some("stays further")),
            // What it leaves on the wall is part of where it runs.
            ("left", "em", round(-5.25, -5.25, 65.25, 45.25, 10.0), block(0.25), None),
            ("less left", "em", round(-5.25, -5.25, 65.25, 45.25, 10.0), block(0.0), Some("stays further")),
            ("end near", "em", round_until(5.0, 10.0, 0.8), block(0.0), None),
            ("end short", "em", round_until(5.0, 10.0, 3.0), block(0.0), Some("only part of its picked edges")),
            // Inside corners, where the tool can't stand square off the wall.
            ("inside", "em", round(15.0, 15.0, 25.0, 25.0, 15.0), rim.clone(), None),
            ("inside far", "em", round(15.0, 15.0, 24.8, 25.0, 15.0), rim, Some("stays further")),
        ],
    );
}

/// A chamfer is held to where its own cone runs: off its edge, and never deeper than the original.
#[test]
fn a_rebuilt_chamfer_runs_where_the_original_ran_and_no_deeper() {
    use crate::cmd::manufacture_toolpath::tests::plate;
    let (mut s, _) = plate();
    let block = |edges: Value| json!({"kind": "chamfer2d", "chamfer_width": 0.2032, "tip_offset": 0.762, "picks": {"edges": edges}});
    let outline = || block(rectangle(0.0, 0.0, 60.0, 40.0, 20.0));
    let rim = || block(rectangle(10.0, 10.0, 30.0, 30.0, 20.0));
    let (d, z) = (0.762, 20.0 - 0.2032 - 0.762);
    let at = |d: f64, z: f64| round(-d, -d, 60.0 + d, 40.0 + d, z);
    let within = |d: f64| round(10.0 + d, 10.0 + d, 30.0 - d, 30.0 - d, z);
    editable_of(
        &mut s,
        vec![
            ("near", "ch", at(d + 0.04, z), outline(), None),
            ("far", "ch", at(d + 0.2, z), outline(), Some("stays further from the picked edges than Millmold's chamfer")),
            ("one side far", "ch", round(-d, -d, 60.0 + d + 0.2, 40.0 + d, z), outline(), Some("stays further")),
            ("level", "ch", at(d, z + 0.01), outline(), None),
            ("higher", "ch", at(d, z + 0.1), outline(), Some("deeper than the original")),
            ("end near", "ch", round_until(d, z, 0.5), outline(), None),
            ("end short", "ch", round_until(d, z, 3.0), outline(), Some("only part of its picked edges")),
            ("rim", "ch", within(d), rim(), None),
            ("rim far", "ch", within(d + 0.2), rim(), Some("stays further")),
        ],
    );
}

/// Millmold's Face goes over the whole stock, so nothing of the part or what holds it may be
/// higher than what it faces, though the original went round it higher up.
#[test]
fn a_rebuilt_face_stays_locked_with_something_standing_above_it() {
    use crate::cmd::manufacture_toolpath::tests::plate;
    let face = |bottom: f64| json!({"kind": "face", "top": 21, "bottom": bottom, "stepdown": 1, "stepover": 7});
    let lower = |by: f64| {
        let mut moves = faced(-2.0, 42.0);
        for m in moves.as_array_mut().unwrap().iter_mut().skip(1) {
            m["to"][2] = json!(20.0 - by);
        }
        moves
    };
    let (mut s, _) = plate();
    editable_of(
        &mut s,
        vec![("on", "em", lower(0.0), face(20.0), None), ("into", "em", lower(0.1), face(19.9), Some("Part stands above what it faces"))],
    );
    // A clamp on the plate's end, and one clear of the stock.
    for (x, why) in [(50.0, Some("Clamp stands above what it faces")), (70.0, None)] {
        let (mut s, _) = plate();
        run(&mut s, "solid.box", json!({"length": 10, "width": 10, "height": 8, "corner": [x, 10, 20], "operation": "new", "body_name": "Clamp"}));
        clamped(&mut s, lower(0.0), face(20.0), why);
    }
    // A strap clamp, its heel beside the stock: only its strap, higher up, reaches in over it.
    for (from, why) in [(50.0, Some("Clamp stands above what it faces")), (64.0, None)] {
        let (mut s, _) = plate();
        run(&mut s, "solid.box", json!({"length": 8, "width": 10, "height": 36, "corner": [70, 10, 0], "operation": "new", "body_name": "Clamp"}));
        let strap = json!({"length": 78.0 - from, "width": 10, "height": 6, "corner": [from, 10, 30], "operation": "join", "targets": ["Clamp"]});
        run(&mut s, "solid.box", strap);
        clamped(&mut s, lower(0.0), face(20.0), why);
    }
}

/// A face's passes run the way its original's did.
#[test]
fn a_rebuilt_face_runs_the_way_its_original_did() {
    use crate::cmd::manufacture_toolpath::tests::plate;
    use solidcraft_doc::manufacture::model::FaceDirection;
    let (mut s, _) = plate();
    let block = || json!({"kind": "face", "top": 21, "bottom": 20, "stepdown": 1, "stepover": 7});
    let mut along_y = vec![mv("rapid", [-2.0, -6.0, 30.0], 0.0), mv("linear", [-2.0, -6.0, 20.0], 200.0)];
    for i in 0..=10 {
        let x = -2.0 + 6.4 * f64::from(i);
        let (from, to) = if i % 2 == 0 { (-6.0, 46.0) } else { (46.0, -6.0) };
        along_y.extend([mv("linear", [x, from, 20.0], 600.0), mv("linear", [x, to, 20.0], 600.0)]);
    }
    editable_of(&mut s, vec![("x", "em", faced(-2.0, 42.0), block(), None), ("y", "em", Value::Array(along_y), block(), None)]);
    let ops = &s.doc.manufacture.setups.last().unwrap().operations;
    for (name, way) in [("x name", FaceDirection::AlongX), ("y name", FaceDirection::AlongY)] {
        let op = ops.iter().find(|o| o.name == name).unwrap();
        let OperationKind::ThreeAxis(Strategy::Face { direction, .. }) = &op.kind else { panic!("{:?}", op.kind) };
        assert_eq!(*direction, way, "{name}");
    }
}

/// An original that faced one pad of the part and not the stock round it keeps the pad's own
/// outline. With nothing picked, only part of the pad faced or something taller right beside it,
/// it stays locked.
#[test]
fn a_rebuilt_face_keeps_the_outline_its_original_was_held_to() {
    use crate::cmd::manufacture_toolpath::tests::plate;
    let pad = |x1: f64| {
        let mut moves = vec![mv("rapid", [30.0, 11.0, 30.0], 0.0), mv("linear", [30.0, 11.0, 20.6], 200.0)];
        for (y, from, to) in [(11.0, 30.0, x1), (17.5, x1, 30.0), (24.0, 30.0, x1)] {
            moves.extend([mv("linear", [from, y, 20.6], 600.0), mv("linear", [to, y, 20.6], 600.0)]);
        }
        Value::Array(moves)
    };
    let held = json!({"kind": "face", "top": 21, "bottom": 20.6, "stepdown": 1, "stepover": 7,
        "picks": {"faces": [{"samples": [[42, 17, 20.6], [37, 12, 20.6], [48, 23, 20.6]]}]}});
    let mut unpicked = held.clone();
    unpicked.as_object_mut().unwrap().remove("picks");
    let with_pad = || {
        let (mut s, _) = plate();
        run(&mut s, "solid.box", json!({"length": 15, "width": 15, "height": 0.6, "corner": [35, 10, 20], "operation": "join", "targets": ["Part"]}));
        s
    };
    let mut s = with_pad();
    editable_of(
        &mut s,
        vec![
            ("pad", "em", pad(55.0), held.clone(), None),
            ("no pick", "em", pad(55.0), unpicked, Some("only part of the stock")),
            ("half", "em", pad(38.0), held.clone(), Some("only part of the stock")),
        ],
    );
    let ops = &s.doc.manufacture.setups.last().unwrap().operations;
    let op = ops.iter().find(|o| o.name == "pad name").unwrap();
    assert!(matches!(&op.kind, OperationKind::ThreeAxis(Strategy::Face { outline, .. }) if outline.len() == 1), "{:?}", op.kind);
    let id = op.id.clone();
    run(&mut s, "cam.operation.generate", json!({"operation": id}));
    let t = run(&mut s, "cam.toolpath", json!({"operation": id}));
    let low: Vec<f64> = t["toolpath"]["moves"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|m| m["to"][2].as_f64().is_some_and(|z| z < 20.9))
        .filter_map(|m| m["to"][0].as_f64())
        .collect();
    assert!(!low.is_empty() && low.iter().all(|x| (20.0..=65.0).contains(x)), "{low:?}");

    let mut s = with_pad();
    run(&mut s, "solid.box", json!({"length": 5, "width": 15, "height": 8, "corner": [51, 10, 20], "operation": "join", "targets": ["Part"]}));
    editable_of(&mut s, vec![("beside a boss", "em", pad(55.0), held, Some("right beside its picked outline"))]);
}

/// An open contour over the flat beside its picked edge, right up to that edge, is one set to Inside.
#[test]
fn an_open_contour_over_the_flat_beside_its_edge_comes_in_set_to_inside() {
    use crate::cmd::manufacture_toolpath::tests::plate;
    let (mut s, _) = plate();
    run(&mut s, "solid.box", json!({"length": 20, "width": 40, "height": 5, "corner": [40, 0, 15], "operation": "cut", "targets": ["Part"]}));
    let along = |x: f64| json!([mv("rapid", [x, -5.0, 30.0], 0.0), mv("linear", [x, -5.0, 15.0], 200.0), mv("linear", [x, 45.0, 15.0], 600.0)]);
    let block = contour_block(20.0, 15.0, json!([{"kind": "line", "from": [60, 0, 15], "to": [60, 40, 15]}]));
    editable_of(&mut s, vec![("over it", "em", along(55.0), block.clone(), None), ("too far in", "em", along(54.0), block, Some("stays further"))]);
    assert!(matches!(contour_of(&s, "over it"), (edges, Side::Inside, sides, true) if edges.len() == 1 && sides.is_empty()));
}

/// An original that also cut where its picks don't say, as a pattern's copies do, stays locked:
/// rebuilt it would cut the picked place alone.
#[test]
fn a_toolpath_with_copies_its_picks_do_not_name_stays_locked() {
    use crate::cmd::manufacture_toolpath::tests::plate;
    let (mut s, _) = plate();
    // The part 200 long, with the plate's pocket again 130 further on.
    run(&mut s, "solid.box", json!({"length": 141, "width": 40, "height": 20, "corner": [59, 0, 0], "operation": "join", "targets": ["Part"]}));
    run(&mut s, "solid.box", json!({"length": 20, "width": 20, "height": 5, "corner": [140, 10, 15], "operation": "cut", "targets": ["Part"]}));
    let one = || round(15.0, 15.0, 25.0, 25.0, 15.0);
    let both = || joined(&[one(), round(145.0, 15.0, 155.0, 25.0, 15.0)]);
    let floor = |x: f64| json!({"samples": [[x, 20, 15]]});
    let pocket = |faces: Vec<Value>| json!({"kind": "pocket2d", "top": 20, "bottom": 15, "picks": {"faces": faces}});
    let near = (10.0, 10.0, 30.0, 30.0, 15.0);
    let far = (140.0, 10.0, 160.0, 30.0, 15.0);
    let copies = Some("copies in a pattern");
    editable_of(
        &mut s,
        vec![
            ("one", "em", one(), pocket(vec![floor(20.0)]), None),
            ("a copy", "em", both(), pocket(vec![floor(20.0)]), copies),
            ("both", "em", both(), pocket(vec![floor(20.0), floor(150.0)]), None),
            ("contour copy", "em", both(), contour_block(20.0, 15.0, rectangles(&[near])), copies),
            ("both contours", "em", both(), contour_block(20.0, 15.0, rectangles(&[near, far])), None),
        ],
    );
}

/// One face, `block`, in a setup held by the body "Clamp".
fn clamped(s: &mut Session, moves: Value, block: Value, why: Option<&str>) {
    let dir = plate_job(vec![("clamped", "em", moves, block)]);
    edit_job(&dir, |job| {
        job["bodies"] = json!([{"name": "Part", "role": "part"}, {"name": "Clamp", "role": "fixture"}]);
        job["setups"][0]["part_bodies"] = json!(["Part"]);
        job["setups"][0]["fixture_bodies"] = json!(["Clamp"]);
    });
    brought_in(s, dir.path(), &[("clamped".into(), why.map(str::to_string))]);
}

fn edit_job(dir: &tempfile::TempDir, change: impl FnOnce(&mut Value)) {
    let file = dir.path().join("job.json");
    let mut job: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    change(&mut job);
    std::fs::write(&file, serde_json::to_vec(&job).unwrap()).unwrap();
}

/// The whole of a picked floor is held to the original, not only the points the job gives on it.
#[test]
fn a_rebuilt_pocket_stays_locked_when_a_strip_of_its_floor_was_never_cut() {
    use crate::cmd::manufacture_toolpath::tests::plate;
    let (mut s, _) = plate();
    // One point, in the middle, which every one of these cuts.
    let block = || json!({"kind": "pocket2d", "top": 20, "bottom": 15, "picks": {"faces": [{"samples": [[20, 20, 15]]}]}});
    editable_of(
        &mut s,
        vec![
            ("all", "em", round(15.0, 15.0, 25.0, 25.0, 15.0), block(), None),
            ("nearly", "em", round(15.0, 15.0, 24.5, 25.0, 15.0), block(), None),
            ("strip", "em", round(15.0, 15.0, 22.0, 25.0, 15.0), block(), Some("only part of its picked floor")),
        ],
    );
}

/// `lists` of moves as one.
fn joined(lists: &[Value]) -> Value {
    Value::Array(lists.iter().flat_map(|l| l.as_array().cloned().unwrap()).collect())
}

/// An island's walls are held to the original as the pocket's own are.
#[test]
fn a_rebuilt_pocket_with_an_island_stays_locked_when_a_strip_beside_the_island_was_never_cut() {
    use crate::cmd::manufacture_toolpath::tests::plate;
    let (mut s, _) = plate();
    run(&mut s, "solid.box", json!({"length": 30, "width": 30, "height": 5, "corner": [10, 5, 15], "operation": "cut", "targets": ["Part"]}));
    run(&mut s, "solid.box", json!({"length": 4, "width": 4, "height": 5, "corner": [23, 18, 15], "operation": "join", "targets": ["Part"]}));
    let block = || json!({"kind": "pocket2d", "top": 20, "bottom": 15, "picks": {"faces": [{"samples": [[15, 10, 15]]}]}});
    let outer = || round(15.0, 10.0, 35.0, 30.0, 15.0);
    // The tool's middle round the island, `off` its sides.
    let around = |off: f64| round(23.0 - off, 18.0 - off, 27.0 + off, 22.0 + off, 15.0);
    editable_of(
        &mut s,
        vec![
            ("all", "em", joined(&[outer(), around(5.0)]), block(), None),
            ("nearly", "em", joined(&[outer(), around(5.5)]), block(), None),
            ("beside it", "em", joined(&[outer(), around(7.0)]), block(), Some("only part of its picked floor")),
            ("not round it", "em", outer(), block(), Some("only part of its picked floor")),
        ],
    );
}

/// A big floor is looked at as closely as a small one, or not at all.
#[test]
fn a_strip_left_in_a_big_pocket_is_found_and_one_too_big_to_look_at_stays_locked() {
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 520, "width": 520, "height": 20, "corner": [0, 0, 0], "operation": "new", "body_name": "Part"}));
    run(&mut s, "solid.box", json!({"length": 500, "width": 500, "height": 5, "corner": [10, 10, 15], "operation": "cut", "targets": ["Part"]}));
    // Passes along X with a 1/4 in tool, none with its middle in `skipped`.
    let passes = |skipped: std::ops::Range<f64>| {
        let mut moves = vec![mv("rapid", [13.175, 13.175, 30.0], 0.0)];
        for i in 0..=200 {
            let y = 13.175 + (506.825 - 13.175) * f64::from(i) / 200.0;
            if !skipped.contains(&y) {
                let (from, to) = if i % 2 == 0 { (13.175, 506.825) } else { (506.825, 13.175) };
                moves.push(mv("linear", [from, y, 15.0], 600.0));
                moves.push(mv("linear", [to, y, 15.0], 600.0));
            }
        }
        Value::Array(moves)
    };
    let block = || json!({"kind": "pocket2d", "top": 20, "bottom": 15, "picks": {"faces": [{"samples": [[20, 20, 15]]}]}});
    let jobs = vec![
        ("whole", "quarter", passes(0.0..0.0), block(), None),
        // Its passes 9 mm apart or more there, over 2.6 of it left between them.
        ("strip", "quarter", passes(255.0..264.0), block(), Some("only part of its picked floor")),
        ("small tool", "small", passes(0.0..0.0), block(), Some("too big for its cutter")),
    ];
    let expected: Vec<(String, Option<String>)> = jobs.iter().map(|j| (j.0.to_string(), j.4.map(str::to_string))).collect();
    let dir = plate_job(jobs.into_iter().map(|(name, tool, moves, block, _)| (name, tool, moves, block)).collect());
    edit_job(&dir, |job| {
        let tools = job["tools"].as_array_mut().unwrap();
        tools.extend([tool("quarter", 4, 6.35), tool("small", 5, 2.0)]);
    });
    brought_in(&mut s, dir.path(), &expected);
}

/// A 2D adaptive takes the picked floor and its own optimal load, not the step-over, and is held to
/// its original as a pocket is.
#[test]
fn an_imported_adaptive_keeps_its_floor_load_and_rest() {
    use crate::cmd::manufacture_toolpath::tests::{floor_face, plate};
    let (mut s, _) = plate();
    let block = |more: Value| {
        let mut b = json!({"kind": "adaptive2d", "top": 20, "bottom": 15, "wall_stock": 0.25, "picks": {"faces": [{"samples": [[20, 20, 15]]}]}});
        b.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        b
    };
    let whole = joined(&[round(15.25, 15.25, 24.75, 24.75, 15.0), json!([mv("linear", [20.0, 20.0, 15.0], 600.0)])]);
    let corner = json!([mv("rapid", [15.25, 15.25, 30.0], 0.0), mv("linear", [15.25, 15.25, 15.0], 200.0), mv("linear", [17.0, 15.25, 15.0], 600.0)]);
    editable_of(
        &mut s,
        vec![
            ("own", "em", whole.clone(), block(json!({"optimal_load": 1.5, "stepover": 4, "rest": true})), None),
            ("default", "em", whole, block(json!({})), None),
            ("corner", "em", corner.clone(), block(json!({"optimal_load": 1.5})), Some("only part of its picked floor")),
            // Only what was left there: a compare says whether that is all that held it.
            ("left over", "em", corner, block(json!({"optimal_load": 1.5, "rest": true})), None),
        ],
    );
    let ops = &s.doc.manufacture.setups.last().unwrap().operations;
    let of = |name: &str| ops.iter().find(|o| o.name == format!("{name} name")).unwrap();
    let OperationKind::ThreeAxis(Strategy::Adaptive2d { faces, passes, optimal_load, rest, from_outside, .. }) = &of("own").kind else {
        panic!("{:?}", of("own").kind)
    };
    assert_eq!((faces, *optimal_load, *rest, *from_outside), (&vec![floor_face(&s)], 1.5, true, false));
    assert_eq!((passes.top, passes.bottom, passes.radial_stock_to_leave), (20.0, 15.0, 0.25));
    let waits = |name: &str| (of(name).suppressed, of(name).imported.as_ref().unwrap().waits);
    assert_eq!((waits("own"), waits("left over")), ((false, false), (true, true)));
    let said = |name: &str| of(name).imported.as_ref().unwrap().gaps.join("; ");
    assert!(!said("own").contains("optimal load") && !said("own").contains("step-over"), "{}", said("own"));
    let OperationKind::ThreeAxis(Strategy::Adaptive2d { optimal_load, rest, .. }) = &of("default").kind else { panic!("{:?}", of("default").kind) };
    // The 10 mm end mill has no step-over of its own.
    assert_eq!((*optimal_load, *rest), (4.0, false));
    assert!(said("default").contains("optimal load") && !said("default").contains("step-over"), "{}", said("default"));
}

/// A 2D adaptive or a pocket picked by edge loops clears inside them or round them, as its original
/// did, and stays locked where the original did both or only part of it.
#[test]
fn an_adaptive_picked_by_its_edges_clears_the_side_its_original_did() {
    use crate::cmd::manufacture_toolpath::tests::plate;
    let (mut s, _) = plate();
    run(&mut s, "solid.box", json!({"length": 30, "width": 30, "height": 5, "corner": [10, 5, 15], "operation": "cut", "targets": ["Part"]}));
    run(&mut s, "solid.box", json!({"length": 4, "width": 4, "height": 5, "corner": [23, 18, 15], "operation": "join", "targets": ["Part"]}));
    let block = |kind: &str, bottom: f64, edges: Value| json!({"kind": kind, "top": 20, "bottom": bottom, "picks": {"edges": edges}});
    let part = || rectangle(0.0, 0.0, 60.0, 40.0, 20.0);
    let pocket = || rectangle(10.0, 5.0, 40.0, 35.0, 20.0);
    let with_island = || rectangles(&[(10.0, 5.0, 40.0, 35.0, 20.0), (23.0, 18.0, 27.0, 22.0, 20.0)]);
    let around = |z: f64| round(-5.0, -5.0, 65.0, 45.0, z);
    let walls = || round(15.0, 10.0, 35.0, 30.0, 15.0);
    let inside = || joined(&[walls(), round(18.0, 13.0, 32.0, 27.0, 15.0)]);
    editable_of(
        &mut s,
        vec![
            ("inside", "em", inside(), block("adaptive2d", 15.0, pocket()), None),
            ("island", "em", inside(), block("adaptive2d", 15.0, with_island()), None),
            ("pocket", "em", inside(), block("pocket2d", 15.0, pocket()), None),
            ("a strip", "em", walls(), block("adaptive2d", 15.0, pocket()), Some("only part of the area inside")),
            ("round", "em", around(5.0), block("adaptive2d", 5.0, part()), None),
            ("three sides", "em", round_until(5.0, 5.0, 30.0), block("adaptive2d", 5.0, part()), Some("only part of the stock round")),
            ("both", "em", joined(&[around(15.0), inside()]), block("adaptive2d", 15.0, pocket()), Some("inside its picked edges and outside")),
            ("pocket round", "em", around(5.0), block("pocket2d", 5.0, part()), Some("only clears inside them")),
        ],
    );
    let id_of = |s: &Session, name: &str| {
        let op = s.doc.manufacture.setups.last().unwrap().operations.iter().find(|o| o.name == format!("{name} name")).unwrap();
        let OperationKind::ThreeAxis(Strategy::Adaptive2d { faces, from_outside, .. }) = &op.kind else { panic!("{:?}", op.kind) };
        (op.id.clone(), faces.len(), *from_outside)
    };
    assert_eq!((id_of(&s, "inside").1, id_of(&s, "inside").2), (1, false));
    assert_eq!((id_of(&s, "island").1, id_of(&s, "island").2), (1, false));
    let (id, picks, outside) = id_of(&s, "round");
    assert_eq!((picks, outside), (1, true));
    // It clears the stock and stays off the part.
    run(&mut s, "cam.operation.generate", json!({"operation": id}));
    let t = run(&mut s, "cam.toolpath", json!({"operation": id}));
    let low: Vec<[f64; 3]> = t["toolpath"]["moves"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| std::array::from_fn(|i| m["to"][i].as_f64().unwrap()))
        .filter(|p: &[f64; 3]| p[2] < 19.9)
        .collect();
    assert!(!low.is_empty(), "{t}");
    let past = |v: f64, end: f64| (-v).max(v - end).max(0.0);
    assert!(low.iter().all(|p| past(p[0], 60.0).powi(2) + past(p[1], 40.0).powi(2) > 4.99f64.powi(2)), "{low:?}");
}

/// A top or a bottom off a face by an exported number's rounding is that face's height, and one
/// that is really off it stays as it came.
#[test]
fn an_imported_height_a_hair_off_a_face_is_the_face_s_own() {
    use crate::cmd::manufacture_toolpath::tests::plate;
    let (mut s, _) = plate();
    let whole = |z: f64| joined(&[round(15.0, 15.0, 25.0, 25.0, z), json!([mv("linear", [20.0, 20.0, z], 600.0)])]);
    let block = |top: f64, bottom: f64| json!({"kind": "pocket2d", "top": top, "bottom": bottom, "picks": {"faces": [{"samples": [[20, 20, 15]]}]}});
    editable_of(
        &mut s,
        vec![("hair", "em", whole(14.999_995), block(20.000_004, 14.999_995), None), ("off", "em", whole(15.0), block(20.01, 15.01), None)],
    );
    let ops = &s.doc.manufacture.setups.last().unwrap().operations;
    let heights = |name: &str| {
        let op = ops.iter().find(|o| o.name == format!("{name} name")).unwrap();
        let OperationKind::ThreeAxis(Strategy::Pocket2d { passes, .. }) = &op.kind else { panic!("{:?}", op.kind) };
        (passes.top, passes.bottom)
    };
    assert_eq!(heights("hair"), (20.0, 15.0));
    assert_eq!(heights("off"), (20.01, 15.01));
}

/// A height that came with what it was measured from is that reference where it reads the same
/// here, and follows the stock from then on; one that doesn't stays its number and says so.
#[test]
fn an_imported_height_keeps_what_it_was_measured_from() {
    use crate::cmd::manufacture_toolpath::tests::{floor_face, plate};
    use solidcraft_doc::manufacture::model::HeightFrom;
    let (mut s, _) = plate();
    let whole = joined(&[round(15.0, 15.0, 25.0, 25.0, 15.0), json!([mv("linear", [20.0, 20.0, 15.0], 600.0)])]);
    let floor = json!({"samples": [[20, 20, 15]]});
    // The stock of the job is 1 mm over the part.
    let block = |stock_top: f64| {
        json!({"kind": "pocket2d", "top": 21, "bottom": 15, "retract": 26, "clearance": 30, "picks": {"faces": [floor]},
            "heights_from": {"top": {"from": "stock_top", "offset": stock_top}, "bottom": {"from": "pick", "face": floor},
                "retract": {"from": "top", "offset": 5}, "clearance": {"from": "retract", "offset": 4}}})
    };
    editable_of(&mut s, vec![("same", "em", whole.clone(), block(0.0), None), ("other", "em", whole, block(2.0), None)]);
    let read = |s: &Session, name: &str| {
        let op = s.doc.manufacture.setups.last().unwrap().operations.iter().find(|o| o.name == format!("{name} name")).unwrap().clone();
        let OperationKind::ThreeAxis(Strategy::Pocket2d { passes, .. }) = op.kind else { panic!("{:?}", op.kind) };
        let r = passes.height_refs.clone().unwrap();
        let refs = [&r.top, &r.bottom, &r.retract, &r.clearance].map(|h| (h.from.clone(), (h.offset * 1e6).round() / 1e6));
        (op.id, refs, [passes.top, passes.bottom, passes.retract_height, passes.clearance_height], op.imported.unwrap().gaps.join("; "))
    };
    let face = HeightFrom::Face { face: floor_face(&s) };
    let (id, refs, heights, gaps) = read(&s, "same");
    assert_eq!(refs, [(HeightFrom::StockTop, 0.0), (face.clone(), 0.0), (HeightFrom::Top, 5.0), (HeightFrom::Top, 9.0)]);
    assert!(heights == [21.0, 15.0, 26.0, 30.0] && !gaps.contains("measured from"), "{heights:?} {gaps}");
    let (_, refs, heights, gaps) = read(&s, "other");
    assert_eq!(refs, [(HeightFrom::Absolute, 21.0), (face, 0.0), (HeightFrom::Top, 5.0), (HeightFrom::Top, 9.0)]);
    assert!(heights == [21.0, 15.0, 26.0, 30.0] && gaps.contains("its top is the number it had"), "{heights:?} {gaps}");
    let mut stock = serde_json::to_value(&s.doc.manufacture.setups.last().unwrap().stock).unwrap();
    assert_eq!(stock["max"][2], json!(21.0), "{stock}");
    stock["max"][2] = json!(23.0);
    std::sync::Arc::make_mut(&mut s.doc_mut().manufacture).setups.last_mut().unwrap().stock = serde_json::from_value(stock).unwrap();
    run(&mut s, "cam.operation.resolve_heights", json!({"operation": id}));
    assert_eq!(read(&s, "same").2, [23.0, 15.0, 28.0, 32.0]);
}

/// Picks alone don't show that a finish cuts as its original did: a rebuilt Flow comes in off with
/// its original on, and only a compare that matches switches them round.
#[test]
fn a_rebuilt_flow_waits_for_a_compare_before_it_takes_over() {
    use solidcraft_doc::manufacture::model::FlowLines;
    let bar = || {
        let mut s = Session::default();
        run(
            &mut s,
            "solid.cylinder",
            json!({"radius": 10, "height": 60, "base": [0, 20, 10], "axis": [1, 0, 0], "operation": "new", "body_name": "Part"}),
        );
        s
    };
    let block = |more: Value| {
        let mut b = json!({"kind": "flow3d", "top": 20, "bottom": 10, "stepover": 2, "tolerance": 0.01, "picks": {"faces": [{"samples": [[30, 17, 10.0 + 91f64.sqrt()]]}]}});
        b.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        b
    };
    // Lengthwise over the top of the bar, and round it.
    let along = json!([mv("rapid", [0.0, 20.0, 30.0], 0.0), mv("linear", [0.0, 20.0, 20.0], 200.0), mv("linear", [60.0, 20.0, 20.0], 600.0)]);
    let over = |x: f64| (0..=20).map(move |i| [x, 15.0 + 0.5 * f64::from(i), 10.0 + (100.0 - (0.5 * f64::from(i) - 5.0).powi(2)).sqrt()]);
    let mut round = vec![mv("rapid", [30.0, 15.0, 30.0], 0.0)];
    round.extend(over(30.0).map(|p| mv("linear", p, 600.0)));
    let mut s = bar();
    editable_of(
        &mut s,
        vec![
            ("along", "em", along.clone(), block(json!({})), None),
            ("round", "em", Value::Array(round), block(json!({"cusp": 0.01})), None),
            ("steep only", "em", along.clone(), block(json!({"slope_from": 30})), Some("range of slopes")),
            ("in layers", "em", along, block(json!({"layers": true})), Some("several layers")),
        ],
    );
    let pair = |s: &Session, name: &str| {
        let ops = &s.doc.manufacture.setups.last().unwrap().operations;
        let live = ops.iter().find(|o| o.name == format!("{name} name")).unwrap().clone();
        let original = live.imported.as_ref().unwrap().original.clone().unwrap();
        let original = ops.iter().find(|o| o.id == original).unwrap().clone();
        (live, original)
    };
    let lines = |s: &Session, name: &str| {
        let (live, original) = pair(s, name);
        assert!(live.suppressed && !original.suppressed && live.imported.as_ref().unwrap().waits, "{name}");
        let OperationKind::ThreeAxis(Strategy::Flow3d { along, cusp, .. }) = live.kind else { panic!("{:?}", live.kind) };
        (along, cusp)
    };
    let (a, b) = (lines(&s, "along"), lines(&s, "round"));
    assert!(a.0 != b.0 && a.0 != FlowLines::Longer && b.0 != FlowLines::Longer, "{a:?} {b:?}");
    assert_eq!((a.1, b.1), (None, Some(0.01)));

    // One pass is not what the rebuilt one cuts: the original stays on.
    let id = pair(&s, "along").0.id;
    let c = run(&mut s, "cam.operation.compare_import", json!({"operation": id}));
    assert_eq!(c["within_tolerance"], false, "{c}");
    lines(&s, "along");
    run(&mut s, "cam.operation.generate", json!({"operation": id}));
    let t = run(&mut s, "cam.toolpath", json!({"operation": id}));
    let findings = t["toolpath"]["findings"].as_array().unwrap();
    assert!(findings.iter().any(|f| f["text"].as_str().is_some_and(|m| m.starts_with("Off until it's compared"))), "{findings:?}");

    // Switched on by hand, uncompared: it takes over all the same.
    let id = pair(&s, "round").0.id;
    run(&mut s, "cam.operation.update", json!({"operation": id, "suppressed": false}));
    let (live, original) = pair(&s, "round");
    assert!(!live.suppressed && original.suppressed && !live.imported.unwrap().waits);

    // The rebuilt one's own moves brought in as an original: the two match, and it takes over.
    let mut same = bar();
    editable_of(&mut same, vec![("same", "em", t["toolpath"]["moves"].clone(), block(json!({})), None)]);
    let id = pair(&same, "same").0.id;
    let c = run(&mut same, "cam.operation.compare_import", json!({"operation": id}));
    assert_eq!(c["within_tolerance"], true, "{c}");
    let (live, original) = pair(&same, "same");
    assert!(!live.suppressed && original.suppressed && !live.imported.unwrap().waits);

    // An original 1 mm lower, put first in the list: it is not stock already gone, so the two differ.
    let mut low = bar();
    let mut moves = t["toolpath"]["moves"].clone();
    for m in moves.as_array_mut().unwrap() {
        m["to"][2] = json!(m["to"][2].as_f64().unwrap() - 1.0);
    }
    editable_of(&mut low, vec![("low", "em", moves, block(json!({})), None)]);
    let (live, original) = pair(&low, "low");
    let stock_before = |s: &mut Session| {
        let c = run(s, "cam.operation.compare_import", json!({"operation": live.id}));
        (c, pair(s, "low").0.imported.unwrap().compared.unwrap().stock_key.unwrap())
    };
    let (_, after_it) = stock_before(&mut low);
    run(&mut low, "cam.operation.move", json!({"operation": original.id, "before": live.id}));
    let (c, first) = stock_before(&mut low);
    assert_eq!(first, after_it, "the stock before it is the same wherever its original is in the list");
    assert!(c["within_tolerance"] == false && c["leaves"].as_f64().unwrap() > 0.5, "{c}");
}

/// An adaptive that cut both ways does here too. A 2D Contour that did stays locked: said by the job,
/// or seen in its moves, where a wall was run along one way at one depth and the other way at the next.
#[test]
fn an_original_that_cut_both_ways_is_never_turned_into_a_one_way_one_unsaid() {
    use crate::cmd::manufacture_toolpath::tests::plate;
    let (mut s, _) = plate();
    // Along the plate's front side, the wall on the left going to +X.
    let side = |ways: &[bool]| {
        let mut moves = Vec::new();
        for (i, right) in ways.iter().enumerate() {
            let z = 16.0 - 2.0 * i as f64;
            let ends = if *right { [-6.0, 66.0] } else { [66.0, -6.0] };
            moves.extend([mv("rapid", [ends[0], -5.0, 30.0], 0.0), mv("linear", [ends[0], -5.0, z], 200.0), mv("linear", [ends[1], -5.0, z], 600.0)]);
        }
        json!(moves)
    };
    let front = |more: Value| {
        let mut b = contour_block(20.0, 10.0, json!([{"kind": "line", "from": [0, 0, 20], "to": [60, 0, 20]}]));
        b.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        b
    };
    let floor = |more: Value| {
        let mut b = json!({"kind": "adaptive2d", "top": 20, "bottom": 15, "optimal_load": 2, "picks": {"faces": [{"samples": [[20, 20, 15], [12, 28, 15], [29, 11, 15]]}]}});
        b.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        b
    };
    let cleared = round(15.0, 15.0, 25.0, 25.0, 15.0);
    editable_of(
        &mut s,
        vec![
            ("one way", "em", side(&[false, false, false, false]), front(json!({})), None),
            ("back and forth", "em", side(&[false, true, false, true]), front(json!({})), None),
            ("told", "em", side(&[false, false, false, false]), front(json!({"direction": "both"})), None),
            ("conventional", "em", side(&[true, true, true, true]), front(json!({})), None),
            ("adaptive", "em", cleared.clone(), floor(json!({"direction": "both"})), None),
            ("adaptive unsaid", "em", cleared, floor(json!({})), None),
        ],
    );
    let of = |name: &str| {
        let ops = &s.doc.manufacture.setups.last().unwrap().operations;
        let op = ops.iter().find(|o| o.name == format!("{name} name")).unwrap();
        (op.both_ways, op.imported.as_ref().unwrap().gaps.join(" | "))
    };
    for name in ["back and forth", "told"] {
        let (both, gaps) = of(name);
        assert!(both && gaps.contains("the roughing passes along open edges do"), "{name}: {gaps}");
    }
    assert!(
        !of("one way").0 && !of("one way").1.contains("conventional") && of("conventional").1.contains("every pass climbs"),
        "{:?}",
        of("conventional")
    );
    let (told, unsaid) = (of("adaptive"), of("adaptive unsaid"));
    assert!(told.0 && !told.1.contains("one way") && !unsaid.0 && unsaid.1.contains("cutting one way"), "{told:?} {unsaid:?}");
}

/// Parallel, 3D Contour and Steep and Shallow keep their faces, their slopes and a boundary that
/// holds where the tool touches; the way the rows run is read from the moves where the job doesn't say.
#[test]
fn imported_3d_finishes_keep_their_faces_slopes_and_boundary() {
    use crate::cmd::manufacture_toolpath::tests::plate;
    use solidcraft_doc::manufacture::model::{Boundary3d, BoundaryBy, CutDirection};
    let (mut s, _) = plate();
    // Rows 30 degrees round from X, with short ways between their ends.
    let way = 30f64.to_radians();
    let mut moves = vec![mv("rapid", [20.0, 5.0, 30.0], 0.0)];
    for i in 0..5 {
        let start = [20.0 - f64::from(i) * way.sin(), 5.0 + f64::from(i) * way.cos()];
        let ends = if i % 2 == 0 { [0.0, 20.0] } else { [20.0, 0.0] };
        moves.extend(ends.map(|run| mv("linear", [start[0] + run * way.cos(), start[1] + run * way.sin(), 20.0], 600.0)));
    }
    let moves = json!(moves);
    let block = |kind: &str, more: Value| {
        let mut b = json!({"kind": kind, "top": 20, "bottom": 10, "stepover": 1, "stepdown": 1, "tolerance": 0.01});
        b.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        b
    };
    let held = |contact: bool, tool: &str| json!({"chains": [rectangle(10.0, 10.0, 50.0, 30.0, 20.0)], "contact": contact, "tool": tool});
    let top = json!([{"mode": "avoid", "whole_model": true}, {"mode": "machine", "faces": [{"samples": [[50, 35, 20], [5, 5, 20]]}]}]);
    editable_of(
        &mut s,
        vec![
            (
                "rows",
                "em",
                moves.clone(),
                block("parallel3d", json!({"slope_to": 40, "picks": {"boundary": held(true, "center"), "surfaces": top}})),
                None,
            ),
            (
                "typed",
                "em",
                moves.clone(),
                block("parallel3d", json!({"angle": 90, "cusp": 0.02, "direction": "both", "picks": {"boundary": held(false, "inside")}})),
                None,
            ),
            ("walls", "em", moves.clone(), block("contour3d", json!({"slope_from": 50, "spiral": true})), None),
            ("both", "em", moves.clone(), block("steep_shallow3d", json!({"steep_angle": 45, "cusp": 0.01, "slope_from": 5})), None),
            ("layers", "em", moves, block("parallel3d", json!({"layers": true})), Some("several layers")),
        ],
    );
    let of = |name: &str| {
        let ops = &s.doc.manufacture.setups.last().unwrap().operations;
        let op = ops.iter().find(|o| o.name == format!("{name} name")).unwrap().clone();
        let imported = op.imported.unwrap();
        assert!(op.suppressed && imported.waits, "{name}");
        let OperationKind::ThreeAxis(strategy) = op.kind else { panic!("{:?}", op.kind) };
        (strategy, imported.gaps.join(" | "))
    };
    let degrees = |a: f64| (a.to_degrees() * 100.0).round() / 100.0;
    let width = |b: &Boundary3d| {
        let Boundary3d::Region { loops } = b else { panic!("{b:?}") };
        let x = || loops[0].iter().map(|p| p[0]);
        x().fold(f64::MIN, f64::max) - x().fold(f64::MAX, f64::min)
    };
    let (Strategy::Parallel3d { faces, angle, boundary, boundary_by, slope_from, slope_to, .. }, gaps) = of("rows") else { panic!() };
    assert_eq!((faces.len(), degrees(angle), degrees(slope_from), degrees(slope_to), boundary_by), (1, 30.0, 0.0, 40.0, BoundaryBy::Contact));
    assert!((width(&boundary) - 40.0).abs() < 1e-6 && !gaps.contains("pass angle") && gaps.contains("cut direction"), "{gaps}");
    let (Strategy::Parallel3d { faces, angle, boundary, boundary_by, direction, .. }, gaps) = of("typed") else { panic!() };
    assert_eq!((faces.len(), degrees(angle), boundary_by, direction), (0, 90.0, BoundaryBy::Center, CutDirection::Both));
    assert!((width(&boundary) - 30.0).abs() < 1e-6 && !gaps.contains("cut direction") && gaps.contains("ridge height"), "{gaps}");
    let (Strategy::Contour3d { slope, slope_to, spiral, boundary, .. }, gaps) = of("walls") else { panic!() };
    assert_eq!((degrees(slope), degrees(slope_to), spiral, boundary), (50.0, 90.0, true, Boundary3d::Stock));
    assert!(gaps.contains("boundary") && !gaps.contains("step-over"), "{gaps}");
    let (Strategy::SteepShallow3d { slope, slope_from, cusp, shallow_angle, .. }, gaps) = of("both") else { panic!() };
    assert_eq!((degrees(slope), degrees(slope_from), cusp, shallow_angle), (45.0, 5.0, Some(0.01), None));
    assert!(gaps.contains("straight shallow rows and their angle") && !gaps.contains("ridge height"), "{gaps}");
}

/// A blend comes in with its faces and the curves it ran between, switched off as a flow is. A
/// step-over measured at the tool's tip is the one on the faces that takes as many passes.
#[test]
fn an_imported_blend_keeps_its_curves_and_its_number_of_passes() {
    use crate::cmd::manufacture_toolpath::tests::plate;
    let blend = |s: &Session, name: &str| {
        let ops = &s.doc.manufacture.setups.last().unwrap().operations;
        let op = ops.iter().find(|o| o.name == format!("{name} name")).unwrap().clone();
        let imported = op.imported.unwrap();
        assert!(op.suppressed && imported.waits, "{name}");
        let OperationKind::ThreeAxis(Strategy::Blend3d { faces, passes, curves, extension, .. }) = op.kind else { panic!("{:?}", op.kind) };
        (faces.len(), passes.stepover, curves, extension, imported.gaps.join(" | "))
    };
    // A 20 mm bar on its side, cut lengthwise with a 10 mm ball.
    let mut s = Session::default();
    run(
        &mut s,
        "solid.cylinder",
        json!({"radius": 10, "height": 60, "base": [0, 20, 10], "axis": [1, 0, 0], "operation": "new", "body_name": "Part"}),
    );
    let mut moves = vec![mv("rapid", [0.0, 20.0, 30.0], 0.0)];
    for (i, a) in [-0.4f64, -0.2, 0.0, 0.2, 0.4].into_iter().enumerate() {
        let ends = if i % 2 == 0 { [0.0, 60.0] } else { [60.0, 0.0] };
        moves.extend(ends.map(|x| mv("linear", [x, 20.0 + 15.0 * a.sin(), 5.0 + 15.0 * a.cos()], 600.0)));
    }
    let block = |at: Value| json!({"kind": "blend3d", "top": 20, "bottom": 10, "stepover": 3, "stepover_at": at, "extension": 1, "tolerance": 0.01, "picks": {"faces": [{"samples": [[30, 17, 10.0 + 91f64.sqrt()]]}]}});
    let names = ["tip", "face", "unsaid"];
    let dir = plate_job(names.iter().map(|n| (*n, "em", json!(moves), block(if *n == "unsaid" { Value::Null } else { json!(n) }))).collect());
    let file = dir.path().join("job.json");
    let mut job: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    job["tools"][0]["kind"] = json!("ball_end_mill");
    job["tools"][0]["corner_radius"] = json!(5.0);
    std::fs::write(&file, serde_json::to_vec(&job).unwrap()).unwrap();
    brought_in(&mut s, dir.path(), &names.map(|n| (n.to_string(), None)));
    let [tip, face, unsaid] = names.map(|n| blend(&s, n));
    assert!((tip.1 - 2.0).abs() < 0.05 && tip.4.contains("measured at the tool's tip") && tip.4.contains("for as many passes"), "{tip:?}");
    assert!(face.1 == 3.0 && !face.4.contains("step-over"), "{face:?}");
    assert!(unsaid.1 == 3.0 && unsaid.4.contains("doesn't say if its step-over"), "{unsaid:?}");
    assert!((face.0, face.3) == (1, 1.0) && face.2.is_none() && face.4.contains("from the outline of its faces"), "{face:?}");

    // Between two edges of the plate's pocket floor.
    let (mut s, _) = plate();
    let side = |y: f64| json!([{"kind": "line", "from": [10, y, 15], "to": [30, y, 15]}]);
    let cut = round(15.0, 15.0, 25.0, 25.0, 15.0);
    let between = |curves: Value| json!({"kind": "blend3d", "top": 20, "bottom": 15, "stepover": 2, "stepover_at": "face", "picks": {"faces": [{"samples": [[20, 20, 15], [12, 28, 15]]}], "curves": curves}});
    editable_of(
        &mut s,
        vec![
            ("two", "em", cut.clone(), between(json!([side(10.0), side(30.0)])), None),
            ("three", "em", cut.clone(), between(json!([side(10.0), side(20.0), side(30.0)])), Some("runs through 3 picked curves")),
            ("loose", "em", cut, between(json!([side(10.0), side(25.0)])), Some("curves that are not edges of this model")),
        ],
    );
    let two = blend(&s, "two");
    let curves = two.2.unwrap();
    assert!(curves.start.len() == 1 && curves.end.len() == 1 && curves.start != curves.end, "{curves:?}");
}

/// A contour keeps its own passes, and an edge given as points is found like any other.
#[test]
fn an_imported_contour_keeps_its_passes_and_finds_an_edge_given_as_points() {
    use crate::cmd::manufacture_toolpath::tests::plate;
    let (mut s, _) = plate();
    let outline = |bow: f64| {
        let mut e = rectangle(0.0, 0.0, 60.0, 40.0, 20.0);
        e[0] = json!({"kind": "points", "points": [[60, 0, 20], [35, bow, 20], [0, 0, 20]]});
        e
    };
    let block = |bow: f64| {
        let mut b = contour_block(20.0, 10.0, outline(bow));
        b.as_object_mut().unwrap().extend(json!({"roughing_passes": 3, "stepover": 2, "finish_passes": 1}).as_object().unwrap().clone());
        b
    };
    let cut = round(-5.0, -5.0, 65.0, 45.0, 10.0);
    let told = |take_stock: bool| {
        let mut b = block(0.0);
        b["take_stock"] = json!(take_stock);
        b["repeat_finish"] = json!(take_stock);
        b
    };
    editable_of(
        &mut s,
        vec![
            ("passes", "em", cut.clone(), block(0.0), None),
            ("bowed", "em", cut.clone(), block(1.0), None),
            ("full", "em", cut.clone(), told(false), None),
            ("stock", "em", cut, told(true), None),
        ],
    );
    let ops = &s.doc.manufacture.setups.last().unwrap().operations;
    let of = |name: &str| ops.iter().find(|o| o.name == format!("{name} name")).unwrap();
    let OperationKind::ThreeAxis(Strategy::Contour2d { edges, stepovers, finish_passes, .. }) = &of("passes").kind else { panic!() };
    assert_eq!((edges.len(), *stepovers, *finish_passes), (4, 3, 1));
    let gaps = |name: &str| of(name).imported.as_ref().unwrap().gaps.join(" | ");
    let full = |name: &str| matches!(of(name).kind, OperationKind::ThreeAxis(Strategy::Contour2d { full_passes: true, .. }));
    assert_eq!(["passes", "full", "stock"].map(full), [true, true, false]);
    let again = |name: &str| matches!(of(name).kind, OperationKind::ThreeAxis(Strategy::Contour2d { spring_pass: true, .. }));
    assert_eq!(["passes", "full", "stock"].map(again), [false, false, true]);
    assert_eq!(["passes", "full", "stock"].map(|n| gaps(n).contains("take the stock into account")), [true, false, false], "{}", gaps("passes"));
    assert!(!gaps("passes").contains("not on this model") && gaps("bowed").contains("1 of 4 picked curves"), "{} {}", gaps("passes"), gaps("bowed"));
}

/// Which way a contour cut is read beside its edge: a way in and out far longer than the edge, one
/// that turns back on itself too, doesn't make it one cut both ways.
#[test]
fn long_ways_in_and_out_of_a_short_edge_do_not_read_as_cutting_both_ways() {
    use crate::cmd::manufacture_toolpath::tests::plate;
    let (mut s, _) = plate();
    // A tongue 6 mm wide at the plate's end.
    for y in [0, 23] {
        run(&mut s, "solid.box", json!({"length": 10, "width": 17, "height": 20, "corner": [50, y, 0], "operation": "cut", "targets": ["Part"]}));
    }
    let edge = json!([{"kind": "line", "from": [60, 17, 20], "to": [60, 23, 20]}]);
    let through = |points: &[[f64; 2]]| {
        let mut moves = vec![mv("rapid", [points[0][0], points[0][1], 30.0], 0.0)];
        moves.extend(points.iter().map(|p| mv("linear", [p[0], p[1], 10.0], 600.0)));
        Value::Array(moves)
    };
    let straight = through(&[[65.0, 63.0], [65.0, -23.0]]);
    let back = through(&[[72.0, 30.0], [72.0, 44.0], [65.0, 44.0], [65.0, -4.0], [72.0, -4.0], [72.0, 10.0]]);
    let there_and_back = through(&[[65.0, 63.0], [65.0, -23.0], [65.0, 63.0]]);
    editable_of(
        &mut s,
        vec![
            ("straight", "em", straight, contour_block(20.0, 10.0, edge.clone()), None),
            ("back", "em", back, contour_block(20.0, 10.0, edge.clone()), None),
            ("both", "em", there_and_back, contour_block(20.0, 10.0, edge), None),
        ],
    );
    let ops = &s.doc.manufacture.setups.last().unwrap().operations;
    let both = |name: &str| ops.iter().find(|o| o.name == format!("{name} name")).unwrap().both_ways;
    assert_eq!(["straight", "back", "both"].map(both), [false, false, true]);
}

/// A trace follows the part's own edges, and a sketch made of the lines that are none.
#[test]
fn an_imported_trace_follows_its_edges_and_a_sketch_of_its_other_lines() {
    use crate::cmd::manufacture_toolpath::tests::plate;
    let (mut s, _) = plate();
    let line = |a: [f64; 2], b: [f64; 2], z: f64| json!({"kind": "line", "from": [a[0], a[1], z], "to": [b[0], b[1], z]});
    // Two lines that meet, and a half circle after them that is drawn clockwise.
    let mark = |z: f64| {
        json!([line([10.0, 32.0], [30.0, 32.0], 20.0), line([30.0, 32.0], [30.0, 36.0], z),
            {"kind": "arc", "from": [34, 36, 20], "to": [30, 36, 20], "center": [32, 36, 20], "normal": [0, 0, 1]}])
    };
    let block = |edges: Value| json!({"kind": "trace", "top": 20, "bottom": 19.8, "picks": {"edges": edges}});
    let run_along = |off: f64, end: f64| {
        let mut m = vec![
            mv("rapid", [10.0, 32.0 + off, 30.0], 0.0),
            mv("linear", [10.0, 32.0 + off, 19.8], 200.0),
            mv("linear", [30.0, 32.0 + off, 19.8], 600.0),
        ];
        m.push(mv("linear", [30.0, 36.0 + off, 19.8], 600.0));
        for i in 1..=32 {
            let a = std::f64::consts::PI * (1.0 - end * f64::from(i) / 32.0);
            m.push(mv("linear", [32.0 + 2.0 * a.cos(), 36.0 + off + 2.0 * a.sin(), 19.8], 600.0));
        }
        Value::Array(m)
    };
    let two = json!([front_edge(), line([0.0, 5.0], [60.0, 5.0], 20.0)]);
    let along = |y: f64| json!([mv("rapid", [0.0, y, 30.0], 0.0), mv("linear", [0.0, y, 19.8], 200.0), mv("linear", [60.0, y, 19.8], 600.0)]);
    editable_of(
        &mut s,
        vec![
            ("mark", "em", run_along(0.0, 1.0), block(mark(20.0)), None),
            ("both", "em", joined(&[along(0.0), along(5.0)]), block(two), None),
            ("beside", "em", run_along(-1.0, 1.0), block(mark(20.0)), Some("beside its lines")),
            ("part", "em", along(5.0), block(json!([front_edge(), line([0.0, 5.0], [60.0, 5.0], 20.0)])), Some("only part of its picked edges")),
            ("copies", "em", joined(&[along(0.0), along(35.0)]), block(json!([front_edge()])), Some("copies in a pattern")),
            ("stepped", "em", run_along(0.0, 1.0), block(mark(18.0)), Some("aren't all at one height")),
        ],
    );
    let of = |s: &Session, name: &str| {
        let ops = &s.doc.manufacture.setups.last().unwrap().operations;
        let op = ops.iter().find(|o| o.name == format!("{name} name")).unwrap();
        let OperationKind::ThreeAxis(Strategy::Trace { curves, sketch_curves, .. }) = &op.kind else { panic!("{:?}", op.kind) };
        (op.id.clone(), curves.len(), sketch_curves.clone(), op.suppressed)
    };
    let (mark, edges, drawn, off) = of(&s, "mark");
    assert!(edges == 0 && !off && drawn.len() == 1 && drawn[0].curves.is_empty());
    let made = s.doc.feature(drawn[0].sketch).unwrap();
    assert_eq!(made.name, "mark name lines");
    let solidcraft_doc::FeatureKind::Sketch { sketch, .. } = &made.kind else { panic!() };
    // The lines meet at one point each, the arc has its center, and every sketch has its origin.
    assert_eq!((sketch.curves.len(), sketch.points.len()), (3, 6));
    let (_, edges, drawn, _) = of(&s, "both");
    assert!(edges == 1 && drawn.len() == 1);
    run(&mut s, "cam.operation.generate", json!({"operation": mark}));
    let t = run(&mut s, "cam.toolpath", json!({"operation": mark}));
    let low: Vec<[f64; 2]> = t["toolpath"]["moves"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|m| (m["to"][2].as_f64().unwrap() - 19.8).abs() < 1e-6)
        .map(|m| [0, 1].map(|k| m["to"][k].as_f64().unwrap()))
        .collect();
    let on = |p: &[f64; 2]| {
        let first = (p[1] - 32.0).abs() < 0.01 && (10.0..=30.0).contains(&p[0]);
        let second = (p[0] - 30.0).abs() < 0.01 && (32.0..=36.01).contains(&p[1]);
        first || second || (((p[0] - 32.0).powi(2) + (p[1] - 36.0).powi(2)).sqrt() - 2.0).abs() < 0.01 && p[1] > 35.99
    };
    assert!(low.len() >= 4 && low.iter().all(on), "{low:?} {}", t["toolpath"]["findings"]);
}

/// A roughing keeps the boundary, the faces to cut and the faces to keep off that it was picked
/// with, and waits off beside its original as Flow does.
#[test]
fn a_rebuilt_3d_adaptive_keeps_its_boundary_and_the_faces_it_keeps_off() {
    use crate::cmd::manufacture_toolpath::tests::plate;
    use solidcraft_doc::manufacture::model::{Boundary3d, SurfaceRole};
    let (mut s, _) = plate();
    let block = |boundary: Value, more: Value| {
        let mut b = json!({"kind": "adaptive3d", "top": 20, "bottom": 15, "stepdown": 5, "optimal_load": 1, "tolerance": 0.1, "flats": true,
            "picks": {"boundary": boundary, "surfaces": [
                {"mode": "avoid", "whole_model": true}, {"mode": "machine", "faces": [{"samples": [[20, 20, 15]]}]},
                {"mode": "avoid", "faces": [{"samples": [[50, 5, 20]]}], "wall_clearance": 1}]}});
        b.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        b
    };
    let pocket = rectangle(10.0, 10.0, 30.0, 30.0, 20.0);
    // Its lines out of order run backwards, and a loop inside another is a hole in it.
    let mut backwards = pocket.as_array().unwrap().clone();
    backwards.reverse();
    let hole = json!([{"kind": "arc", "from": [50, 20, 20], "to": [50, 20, 20], "center": [45, 20, 20], "normal": [0, 0, 1]}]);
    let around = rectangle(0.0, 0.0, 60.0, 40.0, 20.0);
    let cut = round(15.0, 15.0, 25.0, 25.0, 15.0);
    let inside = |chains: Value| json!({"chains": chains, "tool": "inside"});
    // A line along the tool axis, by itself and in a loop that is good without it.
    let line = |from: [f64; 3], to: [f64; 3]| json!({"kind": "line", "from": from, "to": to});
    let (down, up) = (line([10.0, 10.0, 20.0], [10.0, 10.0, 15.0]), line([10.0, 10.0, 15.0], [10.0, 10.0, 20.0]));
    let mut stepped = pocket.as_array().unwrap().clone();
    stepped.splice(0..0, [up.clone()]);
    stepped[1] = line([10.0, 10.0, 20.0], [30.0, 10.0, 20.0]);
    stepped[4] = line([10.0, 30.0, 20.0], [10.0, 10.0, 15.0]);
    let sawtooth: Vec<[f64; 3]> = (0..1000).map(|i| [10.0 + 0.01 * f64::from(i), f64::from(i % 2), 20.0]).collect();
    let long = Value::Array(vec![json!({"kind": "points", "points": sawtooth}); 6]);
    editable_of(
        &mut s,
        vec![
            ("held", "em", cut.clone(), block(inside(json!([pocket])), json!({"fine_stepdown": 5})), None),
            ("backwards", "em", cut.clone(), block(inside(json!([backwards])), json!({"fine_stepdown": 1})), None),
            ("ring", "em", cut.clone(), block(json!({"chains": [hole, around], "offset": 1}), json!({})), None),
            ("touching", "em", cut.clone(), block(json!({"chains": [pocket], "contact": true}), json!({})), None),
            ("stepped", "em", cut.clone(), block(inside(json!([stepped])), json!({})), None),
            ("no area", "em", cut.clone(), block(inside(json!([pocket, [down, up]])), json!({})), Some("has no area")),
            ("long", "em", cut.clone(), block(inside(json!([long])), json!({})), Some("5000 lines")),
            ("deep", "em", cut.clone(), block(inside(json!([pocket])), json!({"bottom": 12})), None),
            ("open", "em", cut.clone(), block(inside(json!([[front_edge()]])), json!({})), Some("doesn't close")),
            (
                "too tight",
                "em",
                cut.clone(),
                block(json!({"chains": [hole], "tool": "inside", "offset": -1}), json!({})),
                Some("does not fit inside"),
            ),
            ("bitten", "em", cut.clone(), block(json!({"chains": [around, rectangle(0.0, 10.0, 8.0, 30.0, 20.0)]}), json!({})), None),
            ("beside", "em", cut.clone(), block(json!({"chains": [pocket, rectangle(30.0, 10.0, 50.0, 30.0, 20.0)]}), json!({})), None),
            (
                "corner",
                "em",
                cut.clone(),
                block(json!({"chains": [pocket, rectangle(30.0, 30.0, 50.0, 38.0, 20.0)]}), json!({})),
                Some("touch at a corner"),
            ),
            ("partly", "em", cut.clone(), block(json!({"chains": [pocket, rectangle(30.0, 20.0, 50.0, 38.0, 20.0)]}), json!({})), None),
            ("steep only", "em", cut, block(inside(json!([pocket])), json!({"slope_from": 30})), Some("range of slopes")),
        ],
    );
    let box_of = |l: &[[f64; 2]]| {
        l.iter()
            .fold([f64::MAX, f64::MAX, f64::MIN, f64::MIN], |b, p| [b[0].min(p[0]), b[1].min(p[1]), b[2].max(p[0]), b[3].max(p[1])])
            .map(f64::round)
    };
    let read = |s: &Session, name: &str| {
        let ops = &s.doc.manufacture.setups.last().unwrap().operations;
        let op = ops.iter().find(|o| o.name == format!("{name} name")).unwrap();
        assert!(op.suppressed && op.imported.as_ref().unwrap().waits, "{name}");
        let OperationKind::ThreeAxis(Strategy::Adaptive3d {
            faces,
            boundary: Boundary3d::Region { loops },
            surfaces,
            flats: true,
            fine_stepdown,
            ..
        }) = &op.kind
        else {
            panic!("{:?}", op.kind)
        };
        assert!(faces.len() == 1 && surfaces.len() == 1 && surfaces[0].role == SurfaceRole::Avoid { clearance: 1.0 }, "{faces:?} {surfaces:?}");
        let fine = match name {
            "held" => Some(5.0),
            "backwards" => Some(1.0),
            _ => None,
        };
        assert_eq!(*fine_stepdown, fine, "{name}");
        (op.id.clone(), loops.iter().map(|l| box_of(l)).collect::<Vec<_>>())
    };
    assert_eq!(read(&s, "held").1, [[15.0, 15.0, 25.0, 25.0]]);
    assert_eq!(read(&s, "backwards").1, [[15.0, 15.0, 25.0, 25.0]]);
    assert_eq!(read(&s, "stepped").1, [[15.0, 15.0, 25.0, 25.0]]);
    let gaps = |name: &str| {
        let ops = &s.doc.manufacture.setups.last().unwrap().operations;
        ops.iter().find(|o| o.name == format!("{name} name")).unwrap().imported.as_ref().unwrap().gaps.join(" | ")
    };
    assert!(gaps("deep").contains("below the original's deepest cut") && !gaps("held").contains("deepest cut"), "{}", gaps("deep"));
    assert_eq!(read(&s, "ring").1, [[-1.0, -1.0, 61.0, 41.0], [41.0, 16.0, 49.0, 24.0]]);
    assert_eq!(read(&s, "touching").1, [[5.0, 5.0, 35.0, 35.0]]);
    // Loops that share an edge: the space between them, and two side by side as one.
    for (name, held, area) in
        [("bitten", [0.0, 0.0, 60.0, 40.0], 2240.0), ("beside", [10.0, 10.0, 50.0, 30.0], 800.0), ("partly", [10.0, 10.0, 50.0, 38.0], 760.0)]
    {
        assert_eq!(read(&s, name).1, [held], "{name}");
        let ops = &s.doc.manufacture.setups.last().unwrap().operations;
        let op = ops.iter().find(|o| o.name == format!("{name} name")).unwrap();
        let OperationKind::ThreeAxis(Strategy::Adaptive3d { boundary: Boundary3d::Region { loops }, .. }) = &op.kind else { panic!("{:?}", op.kind) };
        assert!((solidcraft_cam_surface::region::area2(&loops[0]) / 2.0 - area).abs() < 1e-3, "{name}: {loops:?}");
    }
    let id = read(&s, "held").0;
    run(&mut s, "cam.operation.generate", json!({"operation": id}));
    let t = run(&mut s, "cam.toolpath", json!({"operation": id}));
    let cuts: Vec<[f64; 2]> = t["toolpath"]["moves"].as_array().unwrap().iter().map(|m| [0, 1].map(|k| m["to"][k].as_f64().unwrap())).collect();
    assert!(cuts.len() > 4 && cuts.iter().all(|p| p.iter().all(|v| (14.9..=25.1).contains(v))), "{cuts:?}");
}

/// In a round pocket little wider than the tool no place is an inside corner.
#[test]
fn a_rebuilt_contour_in_a_tight_round_pocket_is_held_to_its_wall() {
    use crate::cmd::manufacture_toolpath::tests::plate;
    let (mut s, _) = plate();
    run(
        &mut s,
        "solid.cylinder",
        json!({"radius": 5.9, "height": 5, "base": [45, 20, 20], "axis": [0, 0, -1], "operation": "cut", "targets": ["Part"]}),
    );
    let half = |from: f64, to: f64| json!({"kind": "arc", "from": [from, 20, 20], "to": [to, 20, 20], "center": [45, 20, 20], "normal": [0, 0, 1]});
    let block = || json!({"kind": "contour2d", "top": 20, "bottom": 15, "side": "inside", "picks": {"edges": [half(50.9, 39.1), half(39.1, 50.9)]}});
    // The tool's middle once round a circle of radius `r`.
    let around = |r: f64| {
        let at = |i: i32| {
            let a = std::f64::consts::TAU * f64::from(i) / 48.0;
            [45.0 + r * a.cos(), 20.0 + r * a.sin(), 15.0]
        };
        let mut moves = vec![mv("rapid", [45.0 + r, 20.0, 30.0], 0.0)];
        moves.extend((0..=48).map(|i| mv("linear", at(i), 600.0)));
        Value::Array(moves)
    };
    editable_of(&mut s, vec![("near", "em", around(0.9), block(), None), ("thick", "em", around(0.6), block(), Some("stays further"))]);
}

/// The same holds in a tilted work plane: here the tool looks along X at the plate's end.
#[test]
fn a_tilted_face_and_contour_are_held_to_their_originals_in_their_own_plane() {
    use crate::cmd::manufacture_toolpath::tests::plate;
    let (mut s, _) = plate();
    // X of the plane is the design's Y and its Y the design's Z, at the end face.
    let plane = json!({"origin": [60, 0, 0], "x_axis": [0, 1, 0], "z_axis": [1, 0, 0]});
    let faces = |to: f64| {
        json!([
            mv("rapid", [-8.0, 3.0, 20.0], 0.0),
            mv("linear", [-8.0, 3.0, 0.0], 200.0),
            mv("linear", [48.0, 3.0, 0.0], 600.0),
            mv("linear", [48.0, 10.0, 0.0], 600.0),
            mv("linear", [-8.0, 10.0, 0.0], 600.0),
            mv("linear", [-8.0, to, 0.0], 600.0),
            mv("linear", [48.0, to, 0.0], 600.0)
        ])
    };
    let face = json!({"kind": "face", "top": 2, "bottom": 0, "stepdown": 2, "stepover": 7});
    let end = json!([
        {"kind": "line", "from": [60, 0, 0], "to": [60, 40, 0]},
        {"kind": "line", "from": [60, 40, 0], "to": [60, 40, 20]},
        {"kind": "line", "from": [60, 40, 20], "to": [60, 0, 20]},
        {"kind": "line", "from": [60, 0, 20], "to": [60, 0, 0]}
    ]);
    let contour = json!({"kind": "contour2d", "top": 0, "bottom": -5, "side": "outside", "picks": {"edges": end}});
    let jobs = vec![
        ("face", "em", faces(17.0), face.clone(), None),
        ("face part", "em", faces(12.0), face, Some("faces only part of the stock")),
        ("contour", "em", round(-5.0, -5.0, 45.0, 25.0, -5.0), contour.clone(), None),
        ("contour far", "em", round(-5.0, -5.0, 45.2, 25.0, -5.0), contour, Some("stays further")),
    ];
    let expected: Vec<(String, Option<String>)> = jobs.iter().map(|j| (j.0.to_string(), j.4.map(str::to_string))).collect();
    let dir = plate_job(jobs.into_iter().map(|(name, tool, moves, block, _)| (name, tool, moves, block)).collect());
    edit_job(&dir, |job| {
        for o in job["operations"].as_array_mut().unwrap() {
            o["work_plane"] = plane.clone();
        }
    });
    brought_in(&mut s, dir.path(), &expected);
}

/// A 1/4 in 90 degree chamfer mill, sharp at the point.
fn chamfer_mill() -> Value {
    let mut t = tool("ch", 18, 6.35);
    t["kind"] = json!("chamfer_mill");
    t["tip_angle"] = json!(std::f64::consts::FRAC_PI_2);
    t["tip_diameter"] = json!(0.0);
    t
}

#[test]
fn a_chamfer_is_rebuilt_on_its_picked_top_edges_with_its_width_and_tip_offset() {
    use crate::cmd::manufacture_toolpath::tests::plate;
    use solidcraft_doc::manufacture::model::{OperationKind, Strategy};
    let (mut s, _) = plate();
    // The tool's point 0.2 + 0.76 below the top, its axis 0.76 off the plate's outside edges
    // (a 0.2 mm edge break with a 90 degree mill).
    let (d, z) = (0.762, 20.0 - 0.2032 - 0.762);
    let moves = round(-d, -d, 60.0 + d, 40.0 + d, z);
    let block = json!({"kind": "chamfer2d", "source_type": "2D Chamfer", "chamfer_width": 0.2032, "tip_offset": 0.762,
                       "picks": {"edges": rectangle(0.0, 0.0, 60.0, 40.0, 20.0)}});
    let dir = plate_job(vec![
        ("chamfer", "ch", moves.clone(), block.clone()),
        // The end mill has no tip angle: it stays an imported toolpath, and says why.
        ("flat", "em", moves.clone(), block),
        // No width: the block is refused when read, and the toolpath stays locked.
        ("nowidth", "ch", moves, json!({"kind": "chamfer2d", "picks": {"edges": rectangle(0.0, 0.0, 60.0, 40.0, 20.0)}})),
    ]);
    let r = run(&mut s, "cam.job.import", json!({"path": dir.path().to_string_lossy()}));
    assert_eq!(r["rebuilt"].as_array().unwrap().len(), 1, "{r}");
    let notes = r["notes"].as_array().unwrap().iter().map(|n| n.as_str().unwrap().to_string()).collect::<Vec<_>>().join(" | ");
    assert!(notes.contains("no tip angle"), "{notes}");
    assert!(notes.contains("chamfer_width"), "{notes}");

    let m = s.doc.manufacture.clone();
    let ops = &m.setups.last().unwrap().operations;
    // Rebuilt chamfer, its original (off), then the two left locked.
    assert_eq!(ops.len(), 4);
    let OperationKind::ThreeAxis(Strategy::Chamfer2d { edges, width, tip_offset, leads, past_model, open_chain, .. }) = &ops[0].kind else {
        panic!("{:?}", ops[0].kind)
    };
    // The width is past a modelled chamfer, as the source's is; the four edges close a loop.
    assert!(*past_model && !*open_chain);
    assert_eq!(edges.len(), 4, "{edges:?}");
    assert!((width - 0.2032).abs() < 1e-9 && (tip_offset - 0.762).abs() < 1e-9 && leads.is_some());
    assert!(ops[1].suppressed && locked::locked_of(&ops[1].kind).is_some());
    let gaps = ops[0].imported.as_ref().unwrap().gaps.join(" | ");
    // Only the leads took Millmold's default; heights and step-downs don't apply to a chamfer.
    assert!(gaps.contains("default was used for: leads") && !gaps.contains("step-down") && !gaps.contains("top"), "{gaps}");
    for o in &ops[2..] {
        assert!(o.imported.is_none() && !o.suppressed && locked::locked_of(&o.kind).is_some(), "{o:?}");
    }

    // The rebuilt chamfer generates as a live operation, red until compared.
    run(&mut s, "cam.operation.generate", json!({"operation": ops[0].id}));
    let t = run(&mut s, "cam.toolpath", json!({"operation": ops[0].id}));
    let kinds: Vec<&str> = t["toolpath"]["findings"].as_array().unwrap().iter().map(|f| f["kind"].as_str().unwrap_or("")).collect();
    assert!(kinds.contains(&"import_not_compared"), "{t}");
    assert!(t["toolpath"]["moves"].as_array().is_some_and(|m| !m.is_empty()), "{t}");
}

/// The four lines of a rectangle at height `z`, as picked curves.
fn rectangle(x0: f64, y0: f64, x1: f64, y1: f64, z: f64) -> Value {
    json!([
        {"kind": "line", "from": [x0, y0, z], "to": [x1, y0, z]},
        {"kind": "line", "from": [x1, y0, z], "to": [x1, y1, z]},
        {"kind": "line", "from": [x1, y1, z], "to": [x0, y1, z]},
        {"kind": "line", "from": [x0, y1, z], "to": [x0, y0, z]}
    ])
}

/// The 10 mm end mill's centre going round a rectangle at height `z`.
fn round(x0: f64, y0: f64, x1: f64, y1: f64, z: f64) -> Value {
    json!([
        mv("rapid", [x0, y0, z + 10.0], 0.0),
        mv("linear", [x0, y0, z], 200.0),
        mv("linear", [x1, y0, z], 600.0),
        mv("linear", [x1, y1, z], 600.0),
        mv("linear", [x0, y1, z], 600.0),
        mv("linear", [x0, y0, z], 600.0)
    ])
}

/// The 10 mm end mill facing [`plate_job`]'s stock down to 20, in passes along X from `y0` to `y1`.
fn faced(y0: f64, y1: f64) -> Value {
    let mut moves = vec![mv("rapid", [-6.0, y0, 30.0], 0.0), mv("linear", [-6.0, y0, 20.0], 200.0)];
    let n = ((y1 - y0) / 7.0).ceil() as usize;
    for i in 0..=n {
        let y = y0 + (y1 - y0) * i as f64 / n as f64;
        let (from, to) = if i % 2 == 0 { (-6.0, 66.0) } else { (66.0, -6.0) };
        moves.push(mv("linear", [from, y, 20.0], 600.0));
        moves.push(mv("linear", [to, y, 20.0], 600.0));
    }
    Value::Array(moves)
}

/// Picked curves: each list of rectangles `(x0, y0, x1, y1, z)` as lines.
fn rectangles(list: &[(f64, f64, f64, f64, f64)]) -> Value {
    Value::Array(list.iter().flat_map(|r| rectangle(r.0, r.1, r.2, r.3, r.4).as_array().cloned().unwrap_or_default()).collect())
}

fn contour_block(top: f64, bottom: f64, edges: Value) -> Value {
    json!({"kind": "contour2d", "top": top, "bottom": bottom, "picks": {"edges": edges}})
}

#[test]
fn a_contour_with_no_side_given_takes_it_from_the_original_toolpath_and_is_never_guessed() {
    use crate::cmd::manufacture_toolpath::tests::plate;
    use solidcraft_doc::manufacture::model::{OperationKind, Side, Strategy};
    let (mut s, _) = plate();
    let pocket_rim = (10.0, 10.0, 30.0, 30.0, 20.0);
    let pocket_floor = (10.0, 10.0, 30.0, 30.0, 15.0);
    let outline = (0.0, 0.0, 60.0, 40.0, 20.0);
    let inside_round = round(15.0, 15.0, 25.0, 25.0, 16.0);
    let dir = plate_job(vec![
        // The pocket's wall, cut from inside it.
        ("inside", "em", inside_round.clone(), contour_block(20.0, 16.0, rectangles(&[pocket_rim]))),
        // The plate's outline, cut from outside.
        ("outside", "em", round(-5.0, -5.0, 65.0, 45.0, 10.0), contour_block(20.0, 10.0, rectangles(&[outline]))),
        // The pocket wall picked at its top and its bottom: two loops, one side.
        ("two levels", "em", inside_round.clone(), contour_block(20.0, 16.0, rectangles(&[pocket_rim, pocket_floor]))),
        // The outline and the pocket wall in one contour, but only the pocket cut: the outline's
        // side is not shown, so it stays an imported toolpath.
        ("outline too", "em", inside_round.clone(), contour_block(20.0, 16.0, rectangles(&[outline, pocket_rim]))),
        // Only one wall of the pocket cut: too little of the loop to read its side.
        (
            "one wall",
            "em",
            json!([mv("rapid", [15.0, 15.0, 26.0], 0.0), mv("linear", [15.0, 15.0, 16.0], 200.0), mv("linear", [25.0, 15.0, 16.0], 600.0)]),
            contour_block(20.0, 16.0, rectangles(&[pocket_rim])),
        ),
        // A toolpath nowhere near its edges says nothing.
        ("unsure", "em", round(100.0, 100.0, 110.0, 110.0, 10.0), contour_block(20.0, 10.0, rectangles(&[outline]))),
    ]);
    let r = run(&mut s, "cam.job.import", json!({"path": dir.path().to_string_lossy()}));
    assert_eq!(r["rebuilt"].as_array().unwrap().len(), 3, "{r}");
    let notes: Vec<&str> = r["notes"].as_array().unwrap().iter().filter_map(|n| n.as_str()).collect();
    for name in ["outline too", "one wall", "unsure"] {
        assert!(notes.iter().any(|n| n.contains(&format!("\"{name} name\"")) && n.contains("which side to cut")), "{name}: {notes:?}");
    }
    let m = s.doc.manufacture.clone();
    let ops = &m.setups.last().unwrap().operations;
    let side = |i: usize, loops: usize| match &ops[i].kind {
        OperationKind::ThreeAxis(Strategy::Contour2d { side, edges, passes, .. }) => {
            assert_eq!(edges.len(), 4 * loops, "{edges:?}");
            assert_eq!(passes.stepdown, 0.0, "nobody typed one, so it stays left alone");
            *side
        }
        k => panic!("{k:?}"),
    };
    assert_eq!((side(0, 1), side(2, 1), side(4, 2)), (Side::Inside, Side::Outside, Side::Inside));
    // The leads are Millmold's, and say so; the side came from the toolpath, so it is no default.
    let gaps = ops[0].imported.as_ref().unwrap().gaps.join(" | ");
    assert!(gaps.contains("leads") && !gaps.contains("side"), "{gaps}");
}

/// The plate's front (Y 0) and back (Y 40) top edges, as picked curves.
fn front_edge() -> Value {
    json!({"kind": "line", "from": [0.0, 0.0, 20.0], "to": [60.0, 0.0, 20.0]})
}
fn back_edge() -> Value {
    json!({"kind": "line", "from": [60.0, 40.0, 20.0], "to": [0.0, 40.0, 20.0]})
}

/// The 10 mm end mill going along X from `x0` to `x1` at `y`, 10 down.
fn pass(y: f64, x0: f64, x1: f64) -> Value {
    json!([mv("rapid", [x0, y, 30.0], 0.0), mv("linear", [x0, y, 10.0], 200.0), mv("linear", [x1, y, 10.0], 600.0)])
}

/// The contour `name` is rebuilt as: its picks, its side, the runs or loops on another one and
/// whether it is open.
fn contour_of(s: &Session, name: &str) -> (Vec<String>, Side, Vec<LoopSide>, bool) {
    let m = &s.doc.manufacture;
    let named = format!("{name} name");
    let op = m.setups.last().unwrap().operations.iter().find(|o| o.name == named).unwrap();
    let OperationKind::ThreeAxis(Strategy::Contour2d { edges, side, sides, open_chain, .. }) = &op.kind else { panic!("{:?}", op.kind) };
    (edges.clone(), *side, sides.clone(), *open_chain)
}

/// Edges picked from end to end come in as an open contour, from the side the original cut them on.
#[test]
fn an_open_chain_contour_is_rebuilt_where_its_original_ran_or_stays_locked_and_says_why() {
    use crate::cmd::manufacture_toolpath::tests::plate;
    let (mut s, _) = plate();
    let block = |edges: Vec<Value>| contour_block(20.0, 10.0, Value::Array(edges));
    let both = || vec![front_edge(), back_edge()];
    editable_of(
        &mut s,
        vec![
            ("front", "em", pass(-5.0, -5.0, 65.0), block(vec![front_edge()]), None),
            ("both", "em", joined(&[pass(-5.0, -5.0, 65.0), pass(45.0, 65.0, -5.0)]), block(both()), None),
            // Down the line itself, and one of two that way.
            ("on it", "em", pass(0.0, -5.0, 65.0), block(vec![front_edge()]), None),
            ("back on it", "em", joined(&[pass(-5.0, -5.0, 65.0), pass(40.0, 65.0, -5.0)]), block(both()), None),
            ("one of two", "em", pass(-5.0, -5.0, 65.0), block(both()), Some("only part of its picked edges")),
            ("short", "em", pass(-5.0, -5.0, 50.0), block(vec![front_edge()]), Some("only part of its picked edges")),
            ("further off", "em", pass(-5.2, -5.0, 65.0), block(vec![front_edge()]), Some("stays further")),
            ("in the metal", "em", pass(5.0, -5.0, 65.0), block(vec![front_edge()]), Some("the metal's side")),
        ],
    );
    assert!(matches!(contour_of(&s, "front"), (edges, Side::Outside, sides, true) if edges.len() == 1 && sides.is_empty()));
    assert!(matches!(contour_of(&s, "both"), (edges, Side::Outside, sides, true) if edges.len() == 2 && sides.is_empty()));
    assert!(matches!(contour_of(&s, "on it"), (_, Side::On, sides, true) if sides.is_empty()));
    let (edges, side, sides, open) = contour_of(&s, "back on it");
    assert!(open && side == Side::Outside && edges.len() == 2 && sides.len() == 1, "{sides:?}");
    assert!(sides[0].side == Side::On && edges.contains(&sides[0].edge), "{sides:?}");

    // It is cut: beside the front only, and nowhere over the part.
    let id = s.doc.manufacture.setups.last().unwrap().operations.iter().find(|o| o.name == "front name").unwrap().id.clone();
    run(&mut s, "cam.operation.generate", json!({"operation": id}));
    let t = run(&mut s, "cam.toolpath", json!({"operation": id}));
    let low: Vec<f64> = t["toolpath"]["moves"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|m| m["to"][2].as_f64().is_some_and(|z| z < 19.0))
        .filter_map(|m| m["to"][1].as_f64())
        .collect();
    assert!(!low.is_empty() && low.iter().all(|y| *y <= -5.0 + 1e-6), "{low:?}");
}

/// An open contour goes on until it is out of the stock. Where the original lifted before that, the
/// toolpath says how much further it goes.
#[test]
fn an_open_contour_that_runs_on_past_its_original_says_how_far() {
    use crate::cmd::manufacture_toolpath::tests::plate;
    let runs_on = |stock_to: f64| {
        let (mut s, _) = plate();
        let dir = plate_job(vec![("front", "em", pass(-5.0, -5.0, 65.0), contour_block(20.0, 10.0, json!([front_edge()])))]);
        edit_job(&dir, |job| job["setups"][0]["stock"]["max"][0] = json!(stock_to));
        brought_in(&mut s, dir.path(), &[("front".into(), None)]);
        let op = s.doc.manufacture.setups.last().unwrap().operations[0].clone();
        op.imported.unwrap().gaps.into_iter().find(|g| g.contains("runs on until it is out of the stock"))
    };
    assert_eq!(runs_on(62.0), None);
    // The stock ends at X 100: the tool goes on to X 105, the original's cut ended at X 70.
    let said = runs_on(100.0).unwrap();
    assert!(said.contains("up to 1.3"), "{said}");
}

/// With a stock that can't be measured, the generated toolpath says what it ran out of instead.
#[test]
fn an_imported_open_contour_says_when_its_stock_could_not_be_measured() {
    use crate::cmd::manufacture_toolpath::tests::plate;
    let (mut s, _) = plate();
    editable_of(&mut s, vec![("front", "em", pass(-5.0, -5.0, 65.0), contour_block(20.0, 10.0, json!([front_edge()])), None)]);
    let setup = std::sync::Arc::make_mut(&mut s.doc_mut().manufacture).setups.last_mut().unwrap();
    setup.stock = solidcraft_doc::manufacture::model::Stock::Body { body: "Gone".into(), also: Vec::new(), tenon: None };
    let op = setup.operations[0].id.clone();
    run(&mut s, "cam.operation.generate", json!({"operation": op}));
    let t = run(&mut s, "cam.toolpath", json!({"operation": op}));
    let findings = t["toolpath"]["findings"].as_array().unwrap();
    assert!(findings.iter().any(|f| f["why"].as_str().is_some_and(|m| m.contains("could not be measured"))), "{findings:?}");
}

/// An outline cut from outside and a pocket's wall from inside, picked in one contour.
#[test]
fn each_loop_of_an_imported_contour_is_cut_on_its_own_side() {
    use crate::cmd::manufacture_toolpath::tests::plate;
    let (mut s, _) = plate();
    let picks = rectangles(&[(0.0, 0.0, 60.0, 40.0, 20.0), (10.0, 10.0, 30.0, 30.0, 20.0)]);
    let moves = joined(&[round(-5.0, -5.0, 65.0, 45.0, 16.0), round(15.0, 15.0, 25.0, 25.0, 16.0)]);
    // The one side a job can give for all of them is wrong for one: the moves go before it.
    let mut given = contour_block(20.0, 16.0, picks.clone());
    given["side"] = json!("outside");
    editable_of(&mut s, vec![("two", "em", moves.clone(), contour_block(20.0, 16.0, picks), None), ("given", "em", moves, given, None)]);
    for name in ["two", "given"] {
        let (edges, side, sides, open) = contour_of(&s, name);
        assert!(!open && edges.len() == 8 && sides.len() == 1, "{name}: {sides:?}");
        assert!(sides[0].side != side && side != Side::On && sides[0].side != Side::On, "{name}: {side:?} {sides:?}");
    }
}

#[test]
fn open_chain_ends_are_counted_and_a_full_circle_closes_on_itself() {
    use crate::cmd::manufacture_rebuild::open_ends;
    use solidcraft_cam_import::PickCurve;
    let line = |from: [f64; 3], to: [f64; 3]| PickCurve::Line { from, to };
    let square = [
        line([0.0, 0.0, 0.0], [1.0, 0.0, 0.0]),
        line([1.0, 0.0, 0.0], [1.0, 1.0, 0.0]),
        line([1.0, 1.0, 0.0], [0.0, 1.0, 0.0]),
        line([0.0, 1.0, 0.0], [0.0, 0.0, 0.0]),
    ];
    assert_eq!(open_ends(&square), 0);
    assert_eq!(open_ends(&square[..3]), 2);
    let circle = PickCurve::Arc { from: [1.0, 0.0, 0.0], to: [1.0, 0.0, 0.0], center: [0.0; 3], normal: [0.0, 0.0, 1.0] };
    assert_eq!(open_ends(&[circle]), 0);
}

#[test]
fn a_compare_is_kept_on_the_operation_until_its_cut_changes() {
    use crate::cmd::manufacture_toolpath::tests::plate;
    let (mut s, _) = plate();
    let dir = plate_job(vec![("face", "em", faced(-2.0, 42.0), json!({"kind": "face", "top": 21, "bottom": 20, "stepdown": 1, "stepover": 7}))]);
    let r = run(&mut s, "cam.job.import", json!({"path": dir.path().to_string_lossy()}));
    let op = r["rebuilt"][0].as_str().unwrap().to_string();
    let kinds = |s: &mut Session| -> Vec<String> {
        run(s, "cam.operation.generate", json!({"operation": op}));
        let t = run(s, "cam.toolpath", json!({"operation": op}));
        t["toolpath"]["findings"].as_array().unwrap().iter().filter_map(|f| f["kind"].as_str().map(str::to_string)).collect()
    };
    // Set deeper here than the original went: an import never brings that in by itself.
    let (si, oi) = s.doc.manufacture.find_operation(&op).unwrap();
    let mut deeper = serde_json::to_value(&s.doc.manufacture.setups[si].operations[oi].kind).unwrap();
    deeper["passes"]["bottom"] = json!(19.5);
    run(&mut s, "cam.operation.update", json!({"operation": op, "kind": deeper}));
    assert!(kinds(&mut s).contains(&"import_not_compared".to_string()));
    let c = run(&mut s, "cam.operation.compare_import", json!({"operation": op}));
    assert!(c["cell"].as_f64().unwrap() <= 0.0508, "{c}");
    let after = kinds(&mut s);
    assert!(!after.contains(&"import_not_compared".to_string()), "{after:?}");
    // The rebuilt face goes deeper than its original: it is red, not a match.
    assert!(after.contains(&"import_cuts_deeper".to_string()), "{after:?} {c}");
    // A rename is not a change of cut; a new step-over is.
    run(&mut s, "cam.operation.update", json!({"operation": op, "name": "Face again"}));
    assert!(!kinds(&mut s).contains(&"import_not_compared".to_string()));
    let (si, oi) = s.doc.manufacture.find_operation(&op).unwrap();
    let mut kind = serde_json::to_value(&s.doc.manufacture.setups[si].operations[oi].kind).unwrap();
    kind["passes"]["stepover"] = json!(5.0);
    run(&mut s, "cam.operation.update", json!({"operation": op, "kind": kind}));
    assert!(kinds(&mut s).contains(&"import_not_compared".to_string()));
}

/// The window works a compare out on a copy beside it, then runs it for real: that run takes the
/// copy's answer, or its refusal, and cuts nothing again; a design changed since is compared anew.
#[test]
fn a_compare_worked_out_ahead_is_taken_by_the_run_that_follows() {
    use crate::cmd::manufacture_import_compare::COMPARED;
    use crate::cmd::manufacture_toolpath::tests::plate;
    const CMD: &str = "cam.operation.compare_import";
    let (mut s, _) = plate();
    let dir = plate_job(vec![("face", "em", faced(-2.0, 42.0), json!({"kind": "face", "top": 21, "bottom": 20, "stepdown": 1, "stepover": 7}))]);
    let r = run(&mut s, "cam.job.import", json!({"path": dir.path().to_string_lossy()}));
    let op = r["rebuilt"][0].as_str().unwrap().to_string();
    let original = {
        let (si, oi) = s.doc.manufacture.find_operation(&op).unwrap();
        s.doc.manufacture.setups[si].operations[oi].imported.as_ref().unwrap().original.clone().unwrap()
    };
    let compared = |s: &Session| {
        let (si, oi) = s.doc.manufacture.find_operation(&op).unwrap();
        s.doc.manufacture.setups[si].operations[oi].imported.as_ref().unwrap().compared.clone()
    };
    let ahead = |s: &mut Session, id: &str| {
        let ahead = s.ahead();
        let kept = ahead.kept();
        let _ = ahead.evaluate(&[(CMD.to_string(), json!({"operation": id}))]);
        s.model.keep(Some(kept));
        COMPARED.with(|n| n.set(0));
    };
    ahead(&mut s, &op);
    assert!(compared(&s).is_none(), "only the copy has it so far");
    run(&mut s, CMD, json!({"operation": op}));
    assert_eq!(COMPARED.with(|n| n.get()), 0, "taken from the copy");
    let here = compared(&s).unwrap();
    s.model.keep(None);
    run(&mut s, "edit.undo", json!({}));
    assert!(compared(&s).is_none(), "one undo takes it back");
    run(&mut s, CMD, json!({"operation": op}));
    assert_eq!(compared(&s).unwrap(), here, "the same as worked out here");
    // A refusal is taken too, in the same words.
    let plain = s.execute(CMD, &json!({"operation": original})).unwrap_err().to_string();
    ahead(&mut s, &original);
    assert_eq!(s.execute(CMD, &json!({"operation": original})).unwrap_err().to_string(), plain);
    assert_eq!(COMPARED.with(|n| n.get()), 0);
    // The design changed since the copy was made: worked out here.
    ahead(&mut s, &op);
    run(&mut s, "cam.operation.update", json!({"operation": op, "name": "Face again"}));
    run(&mut s, CMD, json!({"operation": op}));
    assert_eq!(COMPARED.with(|n| n.get()), 1);
    s.model.keep(None);
    // Deleted while its compare waited its turn: said plainly, with no id.
    run(&mut s, "cam.operation.delete", json!({"operation": op}));
    let gone = s.execute(CMD, &json!({"operation": op})).unwrap_err().to_string();
    assert!(gone.contains("no longer in the program") && !gone.contains(&op), "{gone}");
}

/// Fusion migration step 3: a second setup's stock is the first one's in-process stock, pointed
/// at the setup made here; an out-of-date operation with no top and bottom to rebuild from is
/// named and left out, never stored with no moves.
#[test]
fn a_compare_reads_air_from_the_stock_before_it_and_a_toolpath_before_it_made_again_unkeeps_it() {
    use crate::cmd::manufacture_toolpath::tests::plate;
    use solidcraft_doc::manufacture::model::ToolKind;
    let (mut s, _) = plate();
    let dir = plate_job(vec![
        // An earlier imported toolpath, kept as it came: a drill down at (50, 30).
        (
            "pre",
            "dr",
            json!([mv("rapid", [50.0, 30.0, 30.0], 0.0), mv("linear", [50.0, 30.0, 15.0], 100.0), mv("rapid", [50.0, 30.0, 30.0], 0.0)]),
            Value::Null,
        ),
        ("face", "em", faced(-2.0, 42.0), json!({"kind": "face", "top": 21, "bottom": 20, "stepdown": 1, "stepover": 7})),
    ]);
    let r = run(&mut s, "cam.job.import", json!({"path": dir.path().to_string_lossy()}));
    let op = r["rebuilt"][0].as_str().unwrap().to_string();
    // Stopped before anything is made: it says so, and makes neither toolpath first.
    let progress = std::sync::Arc::new(solidcraft_doc::progress::Progress::default());
    progress.cancel();
    let why = solidcraft_doc::progress::watch(progress, || s.execute("cam.operation.compare_import", &json!({"operation": op}))).unwrap_err();
    assert!(why.to_string().contains("was cancelled"), "{why}");
    assert!(s.execute("cam.toolpath", &json!({"operation": op})).is_err());
    let kinds = |s: &mut Session| -> Vec<String> {
        run(s, "cam.operation.generate", json!({"operation": op}));
        let t = run(s, "cam.toolpath", json!({"operation": op}));
        t["toolpath"]["findings"].as_array().unwrap().iter().filter_map(|f| f["kind"].as_str().map(str::to_string)).collect()
    };
    run(&mut s, "cam.operation.compare_import", json!({"operation": op}));
    let (si, oi) = s.doc.manufacture.find_operation(&op).unwrap();
    let c = s.doc.manufacture.setups[si].operations[oi].imported.as_ref().unwrap().compared.clone().unwrap();
    assert!(c.stock_key.is_some() && c.air_not_known.is_none(), "{c:?}");
    assert!(!kinds(&mut s).contains(&"import_not_compared".to_string()));
    // The drill before it changes: its operation is the same, its toolpath is made again.
    let mut p = (*s.doc.manufacture).clone();
    let drill = p.tools.iter_mut().find(|t| t.kind == ToolKind::Drill).unwrap();
    drill.diameter = 8.0;
    s.doc_mut().manufacture = std::sync::Arc::new(p);
    // Only reading the toolpath says so too, and makes nothing: the drill still has none.
    let read = run(&mut s, "cam.toolpath", json!({"operation": op}));
    let shown: Vec<&str> = read["toolpath"]["findings"].as_array().unwrap().iter().filter_map(|f| f["kind"].as_str()).collect();
    assert!(shown.contains(&"import_not_compared") && !shown.contains(&"import_cuts_deeper"), "{shown:?}");
    // So does the list in the panel, on every ask.
    for _ in 0..2 {
        let listed: Vec<String> = crate::cmd::manufacture_toolpath::shown_toolpaths(&s)
            .iter()
            .filter(|t| t.operation == op)
            .flat_map(|t| t.findings.iter())
            .map(|f| serde_json::to_value(&f.kind).unwrap()["kind"].as_str().unwrap().to_string())
            .collect();
        assert!(listed.iter().any(|k| k == "import_not_compared") && !listed.iter().any(|k| k == "import_cuts_deeper"), "{listed:?}");
    }
    let before = s.doc.manufacture.setups[si].operations[0].id.clone();
    assert!(s.execute("cam.toolpath", &json!({"operation": before})).is_err());
    let after = kinds(&mut s);
    assert!(after.contains(&"import_not_compared".to_string()), "{after:?}");
    assert!(!after.iter().any(|k| k == "import_cuts_deeper" || k == "import_leaves_more"), "{after:?}");
}

#[test]
fn stock_from_the_preceding_setup_follows_it_and_an_out_of_date_toolpath_is_named() {
    let dir = folder(&[("o1", "em")], true);
    let path = dir.path().join("job.json");
    let mut job: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    let mut second = job["setups"][0].clone();
    second["id"] = json!("s2");
    second["name"] = json!("OP20");
    second["stock"] = json!({"kind": "preceding_setup", "setup": "s1"});
    job["setups"].as_array_mut().unwrap().push(second);
    let mut stale = op("o2", "em", "moves/none.json");
    stale.as_object_mut().unwrap().remove("moves");
    stale["toolpath"] = json!("out_of_date");
    stale["rebuild"] = json!({"kind": "face", "source_type": "Face"});
    job["operations"].as_array_mut().unwrap().push(stale);
    std::fs::write(&path, serde_json::to_vec(&job).unwrap()).unwrap();

    let mut s = Session::default();
    let r = run(&mut s, "cam.job.import", json!({"path": dir.path().to_string_lossy()}));
    let m = &s.doc.manufacture;
    assert_eq!(m.setups.len(), 2, "{r}");
    match &m.setups[1].stock {
        solidcraft_doc::manufacture::model::Stock::FromSetup { setup, .. } => assert_eq!(setup, &m.setups[0].id),
        other => panic!("{other:?}"),
    }
    assert_eq!(r["operations"].as_array().unwrap().len(), 1, "{r}");
    let notes = r["notes"].to_string();
    assert!(notes.contains("o2 name") && notes.contains("out of date"), "{notes}");
}

/// Fusion migration step 3: what a setup says about itself comes over where this design has it
/// and is named where it doesn't; an out-of-date operation becomes a live one from its rebuild
/// block with no original and a gap saying so; a suppressed one stays off.
#[test]
fn setup_fields_come_over_and_an_out_of_date_operation_is_rebuilt_with_nothing_to_compare() {
    use crate::cmd::manufacture_toolpath::tests::{floor_face, plate};
    use solidcraft_doc::manufacture::model::{OperationKind, Strategy};
    let (mut s, _) = plate();
    let pocket = json!({"kind": "pocket2d", "source_type": "2D Pocket", "top": 20, "bottom": 15, "stepdown": 2.5,
                        "picks": {"faces": [{"samples": [[20, 20, 15], [12, 28, 15], [29, 11, 15]]}]}});
    let moves = round(15.0, 15.0, 25.0, 25.0, 15.0);
    let dir = plate_job(vec![("stale", "em", json!([]), pocket.clone()), ("off", "em", moves, pocket)]);
    let path = dir.path().join("job.json");
    let mut job: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    job["bodies"] = json!([{"name": "Part", "role": "part", "source": "t"}, {"name": "Gone", "role": "part", "source": "t"}]);
    let setup = &mut job["setups"][0];
    setup["op_number"] = json!(50);
    setup["machine"] = json!("no-such-machine");
    setup["part_bodies"] = json!(["Part", "Gone"]);
    setup["fixtures"] = json!([{"library": "Kurt 6in"}]);
    let stale = &mut job["operations"][0];
    stale.as_object_mut().unwrap().remove("moves");
    stale["toolpath"] = json!("out_of_date");
    stale["optional"] = json!(true);
    // As many gaps of its own as are kept: the line that it was out of date still stands.
    let most = solidcraft_doc::manufacture::model::ImportedFrom::MAX_GAPS;
    stale["rebuild"]["gaps"] = (0..most).map(|k| json!(format!("gap {k}"))).collect();
    job["operations"][1]["suppressed"] = json!(true);
    job["programs"] = json!([{"name": "1001", "number": 1001, "comment": "OP50", "operations": ["stale", "off"]}]);
    std::fs::write(&path, serde_json::to_vec(&job).unwrap()).unwrap();

    let r = run(&mut s, "cam.job.import", json!({"path": dir.path().to_string_lossy()}));
    let notes = r["notes"].to_string();
    for said in [
        "\\\"Gone\\\" is not in this design",
        "library fixture \\\"Kurt 6in\\\" was not placed",
        "machine \\\"no-such-machine\\\"",
        "was optional",
        "number 1001",
    ] {
        assert!(notes.contains(said), "{said} not in {notes}");
    }
    let made = s.doc.manufacture.setups.last().unwrap().clone();
    assert_eq!((made.op_number, made.machine.as_deref(), made.part_bodies.clone()), (Some(50), None, vec!["Part".to_string()]));

    // The stale one: live, on, no original under it, and it says why it can't be compared.
    let ops = &made.operations;
    assert_eq!(ops.len(), 3, "{r}");
    let i = ops[0].imported.as_ref().expect("rebuilt");
    assert!(i.original.is_none() && !ops[0].suppressed && locked::locked_of(&ops[0].kind).is_none());
    assert!(i.gaps[0].contains("nothing to compare") && i.gaps.len() == most, "{:?}", i.gaps);
    let OperationKind::ThreeAxis(Strategy::Pocket2d { faces, passes, .. }) = &ops[0].kind else { panic!("{:?}", ops[0].kind) };
    assert_eq!((faces, passes.top, passes.bottom), (&vec![floor_face(&s)], 20.0, 15.0));
    // The suppressed one: its rebuilt operation stays off, its original off under it.
    assert!(ops[1].suppressed && ops[2].suppressed);
    assert_eq!(ops[1].imported.as_ref().unwrap().original.as_deref(), Some(ops[2].id.as_str()));

    run(&mut s, "cam.operation.generate", json!({"operation": ops[0].id.clone()}));
    let t = run(&mut s, "cam.toolpath", json!({"operation": ops[0].id.clone()}));
    assert!(t["toolpath"]["findings"].to_string().contains("import_not_compared"), "{t}");
}

/// A stock body this design doesn't have never gets in: the setup takes a box around the part and
/// says so. A body listed in another role than stock or part is named when used as stock.
#[test]
fn a_stock_body_missing_from_the_design_becomes_a_box_and_a_wrong_role_is_named() {
    use crate::cmd::manufacture_toolpath::tests::plate;
    use solidcraft_doc::manufacture::model::Stock;
    let (mut s, _) = plate();
    let moves = json!([mv("rapid", [20.0, 20.0, 25.0], 0.0), mv("linear", [20.0, 20.0, 15.0], 200.0)]);
    let dir = plate_job(vec![("o1", "em", moves, Value::Null)]);
    let path = dir.path().join("job.json");
    let mut job: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    job["operations"][0].as_object_mut().unwrap().remove("rebuild");
    job["bodies"] = json!([{"name": "Gone", "role": "stock", "source": "t"}, {"name": "Part", "role": "fixture", "source": "t"}]);
    job["setups"][0]["stock"] = json!({"kind": "body", "body": "Gone"});
    let mut second = job["setups"][0].clone();
    second["id"] = json!("s2");
    second["name"] = json!("OP20");
    second["stock"] = json!({"kind": "body", "body": "Part"});
    job["setups"].as_array_mut().unwrap().push(second);
    std::fs::write(&path, serde_json::to_vec(&job).unwrap()).unwrap();

    let r = run(&mut s, "cam.job.import", json!({"path": dir.path().to_string_lossy()}));
    let notes = r["notes"].to_string();
    assert!(notes.contains("Gone") && notes.contains("box around the part"), "{notes}");
    assert!(notes.contains("listed as a fixture body"), "{notes}");
    let setups = &s.doc.manufacture.setups;
    let made = &setups[setups.len() - 2..];
    assert!(!matches!(made[0].stock, Stock::Body { .. }), "{:?}", made[0].stock);
    assert!(made[0].stock_rule.is_some());
    assert!(matches!(&made[1].stock, Stock::Body { body, .. } if body == "Part"), "{:?}", made[1].stock);
}

/// An imported job's tools keep their T number, H and D as the job has them, also when the tool
/// comes in under a new id because the program holds a different one.
#[test]
fn an_imported_jobs_tools_keep_their_offsets() {
    let mut s = Session::default();
    let dir = folder(&[("o1", "em"), ("o2", "em2")], true);
    let offsets = |s: &Session| -> Vec<[u32; 3]> { s.doc.manufacture.tools.iter().map(|t| [t.number, t.length_offset, t.diameter_offset]).collect() };
    run(&mut s, "cam.job.import", json!({"path": dir.path().to_string_lossy()}));
    assert_eq!(offsets(&s), [[1, 1, 1], [2, 2, 2]]);
    let file = dir.path().join("job.json");
    let mut job: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    job["tools"][1]["length_offset"] = json!(22);
    std::fs::write(&file, job.to_string()).unwrap();
    run(&mut s, "cam.job.import", json!({"path": dir.path().to_string_lossy()}));
    assert_eq!(offsets(&s), [[1, 1, 1], [2, 2, 2], [2, 22, 2]]);
}

/// A finished export in `<root>/PART-1/CAM_Data/Fusion export/<name>`: a plate's own STEP file, a
/// pocket that can be rebuilt, one that can't, and one with a tool the job doesn't hold.
fn export_of_a_plate(root: &std::path::Path, name: &str) -> std::path::PathBuf {
    use crate::cmd::manufacture_toolpath::tests::plate;
    let pocket = json!({"kind": "pocket2d", "source_type": "2D Pocket", "top": 20, "bottom": 15, "stepdown": 2.5,
                        "picks": {"faces": [{"samples": [[20, 20, 15], [12, 28, 15], [29, 11, 15]]}]}});
    let moves = round(15.0, 15.0, 25.0, 25.0, 15.0);
    let dir = plate_job(vec![
        ("live", "em", moves.clone(), pocket.clone()),
        ("held", "em", moves.clone(), Value::Null),
        ("lost", "no-such-tool", moves, Value::Null),
    ]);
    let folder = root.join("PART-1").join("CAM_Data").join("Fusion export").join(name);
    std::fs::create_dir_all(folder.join("moves")).unwrap();
    for file in ["live", "held", "lost"].map(|id| format!("moves/{id}.json")) {
        std::fs::copy(dir.path().join(&file), folder.join(&file)).unwrap();
    }
    let mut job: Value = serde_json::from_slice(&std::fs::read(dir.path().join("job.json")).unwrap()).unwrap();
    job["model"] = json!("model.step");
    job["bodies"] = json!([{"name": "Part", "role": "part", "source": "t"}]);
    job["setups"][0]["part_bodies"] = json!(["Part"]);
    job["setups"][0]["machine"] = json!("haas-vf-2ss");
    let (mut plate, _) = plate();
    run(&mut plate, "file.export_step", json!({"path": folder.join("model.step").to_string_lossy()}));
    std::fs::write(folder.join("job.json"), serde_json::to_vec(&job).unwrap()).unwrap();
    folder
}

/// The Fusion button's hand-over (George, 2026-12-24): the export opens as a new, unsaved design
/// from its own model, and says what can be edited, what is locked and what was left out.
#[test]
fn an_export_opens_as_a_new_unsaved_design_with_its_model_and_its_toolpaths() {
    let root = tempfile::tempdir().unwrap();
    let folder = export_of_a_plate(root.path(), "Plate v2");
    // Newer, but still being written: never taken.
    let unfinished = folder.with_file_name("Plate v3.partial");
    std::fs::create_dir(&unfinished).unwrap();
    std::fs::copy(folder.join("job.json"), unfinished.join("job.json")).unwrap();

    let mut s = Session::default();
    // The part's own folder finds its newest finished export.
    let r = run(&mut s, "cam.job.open", json!({"path": root.path().join("PART-1").to_string_lossy()}));
    assert_eq!((&r["path"], &r["name"], &r["part"]), (&json!(folder.to_string_lossy()), &json!("Plate v2"), &json!("PART-1")), "{r}");
    assert!(r["sheet_folder"].is_null(), "that part has no G-Code folder: {r}");
    assert_eq!(r["bodies"], json!(["Part"]), "the solid keeps the name the job knows it by");
    let job = &r["job"];
    assert_eq!((&job["editable"], &job["locked"]), (&json!(["live name"]), &json!(["held name"])), "{r}");
    assert!(job["left_out"].as_array().is_some_and(|l| l.len() == 1 && l[0].as_str().unwrap().contains("lost")), "{r}");

    let setup = &s.doc.manufacture.setups[0];
    assert_eq!((setup.part_bodies.as_slice(), setup.operations.len()), (["Part".to_string()].as_slice(), 3), "live, its original, held");
    assert_eq!(setup.machine.as_deref(), Some("haas-vf-2ss"), "a new design has no machines, so the shop's is added: {r}");
    assert_eq!(s.doc.manufacture.machines.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(), ["haas-vf-2ss"]);
    assert!(s.path.is_none() && s.undo.is_empty() && s.is_dirty(), "a new design nobody has saved yet");
    assert_eq!(s.doc.name, "Plate v2");

    // The export's own folder, once the part has a G-Code folder.
    std::fs::create_dir(root.path().join("PART-1").join("G-Code")).unwrap();
    let again = run(&mut Session::default(), "cam.job.open", json!({"path": folder.to_string_lossy()}));
    assert_eq!(again["sheet_folder"], json!(root.path().join("PART-1").join("G-Code").to_string_lossy()), "{again}");
}

#[test]
fn an_export_that_cannot_be_opened_says_why_and_leaves_the_open_design_alone() {
    let root = tempfile::tempdir().unwrap();
    let folder = export_of_a_plate(root.path(), "Plate v2");
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 40, "width": 30, "height": 20, "body_name": "Mine"}));
    let before = s.doc.clone();
    let mut refused = |path: &std::path::Path| s.execute("cam.job.open", &json!({"path": path.to_string_lossy()})).unwrap_err().to_string();

    let empty = tempfile::tempdir().unwrap();
    assert!(refused(empty.path()).contains("no export in this folder"));
    assert!(refused(&empty.path().join("gone")).contains("can't be opened"));
    let unfinished = folder.with_file_name("Plate v2.partial");
    std::fs::rename(&folder, &unfinished).unwrap();
    assert!(refused(&unfinished).contains("isn't finished"));
    std::fs::rename(&unfinished, &folder).unwrap();

    // A model outside the folder is never read, a missing one is named, and so is a job without one.
    let job = folder.join("job.json");
    let mut given: Value = serde_json::from_slice(&std::fs::read(&job).unwrap()).unwrap();
    for (model, said) in [(json!("../model.step"), "model.step"), (json!("gone.step"), "gone.step"), (Value::Null, "no model")] {
        given["model"] = model;
        std::fs::write(&job, serde_json::to_vec(&given).unwrap()).unwrap();
        let e = refused(&folder);
        assert!(e.contains(said), "{said} not in {e}");
    }
    assert!(std::sync::Arc::ptr_eq(&s.doc, &before), "nothing of the open design changed");
}

/// A STEP file holds a solid once however often it is placed, so a job has one name for a vise jaw
/// used at both ends (proshop-project #40): every placement is a fixture, and it is said.
#[test]
fn a_fixture_placed_more_than_once_is_a_fixture_at_every_place() {
    use solidcraft_kernel::{ExportBody, ExportProduct, StepHeader, api::record::Vec3, box_solid, step_export_products};
    let root = tempfile::tempdir().unwrap();
    let folder = export_of_a_plate(root.path(), "Plate v2");
    let part = box_solid(Vec3::ZERO, Vec3::new(60.0, 40.0, 20.0)).unwrap();
    let jaw = box_solid(Vec3::ZERO, Vec3::new(60.0, 10.0, 15.0)).unwrap();
    let at = |y: f64| [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [0.0, y, -10.0, 1.0]];
    let product = |name: &str, solid: &str, body| ExportProduct {
        name: name.into(),
        bodies: vec![ExportBody { name: solid.into(), body, color: None }],
        children: Vec::new(),
    };
    let mut here = at(0.0);
    here[3][2] = 0.0;
    let children = vec![(1, here, "Plate:1".into()), (2, at(-10.0), "Jaw:1".into()), (2, at(40.0), "Jaw:2".into()), (3, at(90.0), "Other:1".into())];
    let products = vec![
        ExportProduct { name: "Job".into(), bodies: Vec::new(), children },
        product("Plate", "Part", &part),
        product("Vise jaw", "Jaw", &jaw),
        product("Bench", "Bench", &jaw),
    ];
    std::fs::write(folder.join("model.step"), step_export_products(&products, 0, &StepHeader::default()).unwrap()).unwrap();
    let file = folder.join("job.json");
    let mut job: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    job["bodies"] = json!([{"name": "Part", "role": "part"}, {"name": "Jaw", "role": "fixture"}]);
    job["setups"][0]["fixture_bodies"] = json!(["Jaw"]);
    std::fs::write(&file, serde_json::to_vec(&job).unwrap()).unwrap();

    let mut s = Session::default();
    let r = run(&mut s, "cam.job.open", json!({"path": folder.to_string_lossy()}));
    let setup = &s.doc.manufacture.setups[0];
    let ys: Vec<f64> = setup.fixture_bodies.iter().map(|n| s.world_state().unwrap().body(n).unwrap().body.exact_bounds().unwrap().min.y).collect();
    assert_eq!(ys, [-10.0, 40.0], "both jaws, and not the bench nobody listed: {:?}", setup.fixture_bodies);
    assert_eq!(setup.part_bodies, ["Part"]);
    let notes = r["job"]["notes"].to_string();
    assert!(notes.contains("in the model 2 times"), "{notes}");

    // The same way round, a setup can cut a later placement of its part.
    job["bodies"] = json!([{"name": "Jaw", "role": "part"}]);
    job["setups"][0]["fixture_bodies"] = json!([]);
    job["setups"][0]["part_bodies"] = json!(["Jaw"]);
    for (placement, y, said) in [
        (json!(null), -10.0, Some("in the model 2 times, and only the first")),
        (json!(1), -10.0, None),
        (json!(2), 40.0, None),
        (json!(3), -10.0, Some("so the first is used")),
    ] {
        job["setups"][0]["part_placement"] = placement;
        std::fs::write(&file, serde_json::to_vec(&job).unwrap()).unwrap();
        let mut s = Session::default();
        let r = run(&mut s, "cam.job.open", json!({"path": folder.to_string_lossy()}));
        let part = &s.doc.manufacture.setups[0].part_bodies;
        let at = s.world_state().unwrap().body(&part[0]).unwrap().body.exact_bounds().unwrap().min.y;
        assert_eq!((part.len(), at), (1, y), "{r}");
        let notes = r["job"]["notes"].to_string();
        for text in ["in the model 2 times, and only the first", "so the first is used"] {
            assert_eq!(notes.contains(text), said == Some(text), "{notes}");
        }
    }
}

/// `part_placement` counts down the file's assembly, a copy inside a sub-assembly where the file has
/// it: the design's own list counted it last, or two such copies the wrong way round, and the
/// wrong one was the part with nothing said.
#[test]
fn a_part_inside_a_sub_assembly_is_counted_where_the_file_has_it() {
    use solidcraft_kernel::{ExportBody, ExportProduct, StepHeader, api::record::Vec3, box_solid, step_export_products};
    let root = tempfile::tempdir().unwrap();
    let folder = export_of_a_plate(root.path(), "Plate v2");
    let part = box_solid(Vec3::ZERO, Vec3::new(60.0, 40.0, 20.0)).unwrap();
    let at = |x: f64| [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [x, 0.0, 0.0, 1.0]];
    let plate =
        || ExportProduct { name: "Plate".into(), bodies: vec![ExportBody { name: "Part".into(), body: &part, color: None }], children: Vec::new() };
    let holds = |name: &str, children: Vec<(usize, _, String)>| ExportProduct { name: name.into(), bodies: Vec::new(), children };
    let placed = |x: f64, name: &str| (1, at(x), name.to_string());
    let sub = |i: usize, x: f64, name: &str| (i, at(x), name.to_string());
    let cases = [
        // One nested and first in the file, then two in the root.
        (
            vec![
                holds("Job", vec![sub(2, 1000.0, "Left:1"), placed(300.0, "Plate:2"), placed(100.0, "Plate:3")]),
                plate(),
                holds("Left", vec![placed(10.0, "Plate:1")]),
            ],
            vec![1010.0, 300.0, 100.0],
        ),
        // Between the two.
        (
            vec![
                holds("Job", vec![placed(300.0, "Plate:1"), sub(2, 1000.0, "Left:1"), placed(100.0, "Plate:3")]),
                plate(),
                holds("Left", vec![placed(10.0, "Plate:2")]),
            ],
            vec![300.0, 1010.0, 100.0],
        ),
        // One in each of two sub-assemblies.
        (
            vec![
                holds("Job", vec![sub(2, 1000.0, "Left:1"), sub(3, 2000.0, "Right:1")]),
                plate(),
                holds("Left", vec![placed(10.0, "Plate:1")]),
                holds("Right", vec![placed(20.0, "Plate:2")]),
            ],
            vec![1010.0, 2020.0],
        ),
        // A sub-assembly of two, placed twice, with one in the root between them.
        (
            vec![
                holds("Job", vec![sub(2, 1000.0, "Left:1"), placed(300.0, "Plate:3"), sub(2, 2000.0, "Left:2")]),
                plate(),
                holds("Left", vec![placed(10.0, "Plate:1"), placed(20.0, "Plate:2")]),
            ],
            vec![1010.0, 1020.0, 300.0, 2010.0, 2020.0],
        ),
    ];
    let file = folder.join("job.json");
    let mut job: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    job["bodies"] = json!([{"name": "Part", "role": "part"}]);
    job["setups"][0]["part_bodies"] = json!(["Part"]);
    let mut got = Vec::new();
    for (products, _) in &cases {
        std::fs::write(folder.join("model.step"), step_export_products(products, 0, &StepHeader::default()).unwrap()).unwrap();
        let mut order = Vec::new();
        for n in 1..=cases[got.len()].1.len() {
            job["setups"][0]["part_placement"] = json!(n);
            std::fs::write(&file, serde_json::to_vec(&job).unwrap()).unwrap();
            let mut s = Session::default();
            run(&mut s, "cam.job.open", json!({"path": folder.to_string_lossy()}));
            let part = &s.doc.manufacture.setups[0].part_bodies;
            order.push(s.world_state().unwrap().body(&part[0]).unwrap().body.exact_bounds().unwrap().min.x);
        }
        got.push(order);
    }
    assert_eq!(got, cases.map(|c| c.1));
}

/// A drilling job on [`plate`](crate::cmd::manufacture_toolpath::tests::plate)'s 6 mm hole, its
/// floor at z 10 and the drill 117 degrees at the point, going `depth` below `at` each.
fn drill_job(holes: &[([f64; 3], f64)]) -> Value {
    let picks: Vec<Value> = holes.iter().map(|(at, depth)| json!({"at": at, "axis": [0, 0, 1], "depth": depth, "diameter": 6})).collect();
    json!({"kind": "drill", "cycle": {"cycle": "drill", "dwell_s": 0}, "picks": {"holes": picks}})
}

/// A picked hole the original never drilled, or not as deep, is not drilled by the rebuilt one.
#[test]
fn a_rebuilt_drill_leaves_out_a_hole_its_original_never_drilled() {
    use crate::cmd::manufacture_toolpath::tests::plate;
    use solidcraft_doc::manufacture::model::{OperationKind, Strategy};
    let (mut s, _) = plate();
    run(
        &mut s,
        "solid.cylinder",
        json!({"radius": 3, "height": 10, "base": [45, 32, 20], "axis": [0, 0, -1], "operation": "cut", "targets": ["Part"]}),
    );
    let cycle = |y: f64, depth: f64| json!({"kind": {"kind": "cycle", "cycle": {"cycle": "drill", "dwell_s": 0.0}, "depth": depth, "retract": 22.0}, "to": [45.0, y, 20.0], "axis": [0, 0, 1], "feed": 150.0});
    let (first, second) = (([45.0, 20.0, 20.0], 10.0), ([45.0, 32.0, 20.0], 10.0));
    let from = || mv("rapid", [45.0, 20.0, 30.0], 0.0);
    let mut by_size = drill_job(&[first, second]);
    by_size["same_diameter"] = json!(true);
    editable_of(
        &mut s,
        vec![
            ("both", "dr", json!([from(), cycle(20.0, 10.0), cycle(32.0, 10.0)]), drill_job(&[first, second]), None),
            ("one", "dr", json!([from(), cycle(20.0, 10.0)]), drill_job(&[first, second]), None),
            ("one shallow", "dr", json!([from(), cycle(20.0, 10.0), cycle(32.0, 9.9)]), drill_job(&[first, second]), None),
            ("by size", "dr", json!([from(), cycle(20.0, 10.0), cycle(32.0, 10.0)]), by_size, None),
            ("a copy", "dr", json!([from(), cycle(20.0, 10.0), cycle(32.0, 10.0)]), drill_job(&[first]), Some("copies in a pattern")),
            ("none", "dr", json!([from(), cycle(20.0, 9.9)]), drill_job(&[first]), Some("none of its picked holes")),
            // Straight down as a feed move, not a cycle.
            ("fed", "dr", json!([mv("rapid", [45.0, 20.0, 22.0], 0.0), mv("linear", [45.0, 20.0, 10.0], 150.0)]), drill_job(&[first]), None),
        ],
    );
    let ops = &s.doc.manufacture.setups.last().unwrap().operations;
    for (name, count) in [("both", 2), ("one", 1), ("one shallow", 1), ("by size", 2)] {
        let op = ops.iter().find(|o| o.name == format!("{name} name")).unwrap();
        let OperationKind::ThreeAxis(Strategy::Drill { holes, .. }) = &op.kind else { panic!("{name}: {:?}", op.kind) };
        let gaps = op.imported.as_ref().unwrap().gaps.join(" | ");
        assert_eq!((holes.len(), gaps.contains("was left out: the original doesn't drill it that deep")), (count, count == 1), "{name}: {gaps}");
        assert_eq!(gaps.contains("picked by their diameter"), name == "by size", "{name}: {gaps}");
    }
}

/// A spot drill or a countersink stops above its hole's floor on purpose: it comes in as the
/// chamfer it leaves, as deep as its original ran. One that chamfers nothing stays locked.
#[test]
fn an_imported_countersink_is_as_deep_as_its_original() {
    use crate::cmd::manufacture_toolpath::tests::plate;
    use solidcraft_doc::manufacture::model::HoleChamfer;
    let (mut s, _) = plate();
    // A 4 mm hole beside the plate's own 6 mm one, both 10 deep.
    run(
        &mut s,
        "solid.cylinder",
        json!({"radius": 2, "height": 10, "base": [45, 32, 20], "axis": [0, 0, -1], "operation": "cut", "targets": ["Part"]}),
    );
    let (big, small) = ([45.0, 20.0, 20.0], [45.0, 32.0, 20.0]);
    let job = |name, holes: &[([f64; 3], f64, f64)]| {
        let mut moves = vec![mv("rapid", [45.0, 20.0, 30.0], 0.0)];
        moves.extend(holes.iter().map(|(at, depth, _)| {
            json!({"kind": {"kind": "cycle", "cycle": {"cycle": "drill", "dwell_s": 0.0}, "depth": depth, "retract": 22.0}, "to": at, "axis": [0, 0, 1], "feed": 150.0})
        }));
        let picks: Vec<Value> = holes.iter().map(|(at, depth, dia)| json!({"at": at, "axis": [0, 0, 1], "depth": depth, "diameter": dia})).collect();
        (name, "cs", Value::Array(moves), json!({"kind": "drill", "cycle": {"cycle": "drill", "dwell_s": 0}, "picks": {"holes": picks}}))
    };
    let jobs = vec![
        (job("same top", &[(big, 4.0, 6.0), (small, 4.0, 4.0)]), None),
        (job("same width", &[(big, 4.0, 6.0), (small, 3.0, 4.0)]), None),
        // It starts where the stock still stands, 1 mm over the hole.
        (job("high", &[([45.0, 20.0, 21.0], 5.0, 6.0)]), None),
        (job("uneven", &[(big, 4.0, 6.0), (small, 4.5, 4.0)]), Some("to different sizes")),
        (job("a mark", &[(big, 2.0, 6.0)]), Some("it only marks its holes")),
        // Past its 12 mm across, down in the hole.
        (job("too deep", &[(big, 7.0, 6.0)]), Some("above the floor of its hole")),
    ];
    let expected: Vec<(String, Option<String>)> = jobs.iter().map(|(j, why)| (j.0.to_string(), why.map(str::to_string))).collect();
    let dir = plate_job(jobs.into_iter().map(|(j, _)| j).collect());
    edit_job(&dir, |job| {
        let mut t = tool("cs", 7, 12.0);
        t["kind"] = json!("chamfer_mill");
        t["tip_angle"] = json!(std::f64::consts::FRAC_PI_2);
        job["tools"].as_array_mut().unwrap().push(t);
    });
    brought_in(&mut s, dir.path(), &expected);
    let ops = s.doc.manufacture.setups.last().unwrap().operations.clone();
    for (name, size, by_top, deepest) in
        [("same top", 8.0, true, vec![16.0, 16.0]), ("same width", 1.0, false, vec![16.0, 17.0]), ("high", 8.0, true, vec![16.0])]
    {
        let op = ops.iter().find(|o| o.name == format!("{name} name")).unwrap();
        let OperationKind::ThreeAxis(Strategy::Drill { chamfer: Some(c), tip_through, break_through, .. }) = &op.kind else {
            panic!("{name}: {:?}", op.kind)
        };
        let (top, asked) = match c {
            HoleChamfer::TopDiameter { diameter } => (true, *diameter),
            HoleChamfer::Width { width } => (false, *width),
        };
        assert!(top == by_top && (asked - size).abs() < 1e-9 && !tip_through && *break_through == 0.0, "{name}: {c:?}");
        let gaps = op.imported.as_ref().unwrap().gaps.join(" | ");
        assert_eq!(gaps.contains("it starts at the top of the hole"), name == "high", "{name}: {gaps}");
        run(&mut s, "cam.operation.generate", json!({"operation": op.id}));
        let t = run(&mut s, "cam.toolpath", json!({"operation": op.id}));
        let mut ends: Vec<f64> =
            t["toolpath"]["moves"].as_array().unwrap().iter().filter_map(|m| Some(m["to"][2].as_f64()? - m["kind"]["depth"].as_f64()?)).collect();
        ends.sort_by(f64::total_cmp);
        assert!(ends.len() == deepest.len() && ends.iter().zip(&deepest).all(|(a, b)| (a - b).abs() < 1e-6), "{name}: {ends:?}");
    }
}

#[test]
fn a_toolpath_not_rebuilt_because_its_setup_is_full_says_so() {
    let (mut s, _) = crate::cmd::manufacture_toolpath::tests::plate();
    let moves = json!([mv("rapid", [45.0, 20.0, 30.0], 0.0),
        {"kind": {"kind": "cycle", "cycle": {"cycle": "drill", "dwell_s": 0.0}, "depth": 10.0, "retract": 22.0}, "to": [45.0, 20.0, 20.0], "axis": [0, 0, 1], "feed": 150.0}]);
    // One place is left: enough for the imported toolpath, not for a rebuilt one beside it.
    let before: Vec<String> = (1..solidcraft_doc::manufacture::MAX_OPERATIONS).map(|i| format!("o{i}")).collect();
    let mut ops: Vec<_> = before.iter().map(|id| (id.as_str(), "dr", moves.clone(), Value::Null)).collect();
    ops.push(("last", "dr", moves.clone(), drill_job(&[([45.0, 20.0, 20.0], 10.0)])));
    let dir = plate_job(ops);
    let file = dir.path().join("job.json");
    let mut job: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    job["operations"].as_array_mut().unwrap().last_mut().unwrap()["settings"] = json!({"locked_reason": "theirs"});
    std::fs::write(&file, serde_json::to_vec(&job).unwrap()).unwrap();
    let r = run(&mut s, "cam.job.import", json!({"path": dir.path().to_string_lossy()}));
    assert!(r["rebuilt"].as_array().is_none_or(Vec::is_empty), "{}", r["notes"]);
    let last = s.doc.manufacture.setups.last().unwrap().operations.last().unwrap();
    assert_eq!((last.name.as_str(), locked::locked_of(&last.kind).unwrap().why.as_str()), ("last name", "its setup is full"));
}

/// The drills the Fusion button sends go past the hole by their point, and more to break through.
/// They came in editable and stopped at the hole's floor, short by that much (proshop-project #40).
#[test]
fn a_rebuilt_drill_goes_as_deep_as_the_original_or_stays_locked_and_says_why() {
    use crate::cmd::manufacture_toolpath::tests::plate;
    use solidcraft_doc::manufacture::model::{self, MoveKind, OperationKind, Strategy};
    let (mut s, _) = plate();
    // A second hole, 6 mm and 15 deep, and a 6 mm hole under a 10 mm counterbore 4 deep.
    for (r, h, at) in [(3.0, 15.0, [45.0, 32.0, 20.0]), (3.0, 12.0, [45.0, 8.0, 20.0]), (5.0, 4.0, [45.0, 8.0, 20.0])] {
        run(&mut s, "solid.cylinder", json!({"radius": r, "height": h, "base": at, "axis": [0, 0, -1], "operation": "cut", "targets": ["Part"]}));
    }
    let point = 3.0 / cad_geom::det::tan(2.0420352248333655_f64 / 2.0);
    let (first, deeper, bored) = ([45.0, 20.0, 20.0], [45.0, 32.0, 20.0], [45.0, 8.0, 20.0]);
    let drilled = |holes: &[([f64; 3], f64)]| {
        let mut moves = vec![mv("rapid", [45.0, 20.0, 30.0], 0.0)];
        moves.extend(holes.iter().map(|(at, depth)| {
            json!({"kind": {"kind": "cycle", "cycle": {"cycle": "drill", "dwell_s": 0.0}, "depth": depth, "retract": 22.0}, "to": at, "axis": [0, 0, 1], "feed": 150.0})
        }));
        Value::Array(moves)
    };
    let job = |name, holes: &[([f64; 3], f64)]| (name, "dr", drilled(holes), drill_job(holes));
    let dir = plate_job(vec![
        job("floor", &[(first, 10.0)]),
        job("point", &[(first, 10.0 + point)]),
        job("break", &[(first, 10.0 + point + 1.27), (deeper, 15.0 + point + 1.27)]),
        job("less", &[(first, 10.5)]),
        job("bored", &[(bored, 12.0 + point)]),
        job("far", &[(first, 40.0)]),
        job("short", &[(first, 6.0)]),
        job("uneven", &[(first, 10.0), (deeper, 15.0 + point)]),
    ]);
    let r = run(&mut s, "cam.job.import", json!({"path": dir.path().to_string_lossy()}));
    let ops = s.doc.manufacture.setups.last().unwrap().operations.clone();
    let of = |name: &str| ops.iter().find(|o| o.name == format!("{name} name")).unwrap().clone();
    for (name, tip, past, deepest) in [
        ("floor", false, 0.0, vec![10.0]),
        ("point", true, 0.0, vec![10.0 - point]),
        ("break", true, 1.27, vec![5.0 - point - 1.27, 10.0 - point - 1.27]),
        ("less", false, 0.5, vec![9.5]),
        ("bored", true, 0.0, vec![8.0 - point]),
        ("far", true, 30.0 - point, vec![-20.0]),
    ] {
        let op = of(name);
        let OperationKind::ThreeAxis(Strategy::Drill { tip_through, break_through, .. }) = &op.kind else { panic!("{name}: {:?}", op.kind) };
        assert_eq!(*tip_through, tip, "{name}");
        assert!((break_through - past).abs() < 1e-9, "{name}: {break_through}");
        let gaps = op.imported.as_ref().unwrap().gaps.join(" | ");
        assert!(!gaps.contains("default was used"), "a drill has no heights or step-downs to default: {gaps}");
        assert_eq!(gaps.contains("it starts at the top of the hole"), name == "bored", "{name}: {gaps}");
        // Where the toolpath itself ends, not only what the form shows.
        run(&mut s, "cam.operation.generate", json!({"operation": op.id}));
        let t = run(&mut s, "cam.toolpath", json!({"operation": op.id}));
        let made: Vec<model::Move> = serde_json::from_value(t["toolpath"]["moves"].clone()).unwrap();
        let mut ends: Vec<f64> =
            made.iter().filter_map(|m| if let MoveKind::Cycle { depth, .. } = m.kind { Some(m.to[2] - depth) } else { None }).collect();
        ends.sort_by(f64::total_cmp);
        assert!(ends.len() == deepest.len() && ends.iter().zip(&deepest).all(|(a, b)| (a - b).abs() < 1e-6), "{name}: {ends:?} for {deepest:?}");
    }
    let notes = r["notes"].to_string();
    for (name, why) in [("short", "above the floor of its hole"), ("uneven", "different depths past their floors")] {
        assert!(locked::locked_of(&of(name).kind).is_some(), "{name} stays locked");
        assert!(notes.contains(why), "{notes}");
    }
}
