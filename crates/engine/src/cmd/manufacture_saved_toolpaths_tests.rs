use serde_json::json;
use solidcraft_doc::manufacture::Manufacture;
use solidcraft_doc::manufacture::model::{MoveKind, Strategy};

use super::super::manufacture_toolpath::tests::{add_op, passes, plate, run};
use super::super::manufacture_toolpath::{Has, operations_without_toolpath};
use super::*;

thread_local! {
    /// The most this thread's saves keep, and the build it is.
    pub(super) static MOST: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
    pub(super) static BUILD: std::cell::Cell<Option<&'static str>> = const { std::cell::Cell::new(None) };
}

/// The plate with a face toolpath and one round it, both made and saved in a file: the session, the
/// two operations and the file.
fn saved_job(name: &str) -> (Session, [String; 2], std::path::PathBuf) {
    let (mut s, setup) = plate();
    let face = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "face", "passes": passes(21.0, 20.0)}));
    let second = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "face", "passes": passes(20.0, 19.0)}));
    run(&mut s, "cam.operation.generate", json!({"setup": setup}));
    let dir = std::env::temp_dir().join(format!("mm_saved_toolpaths_{name}_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("job.sc");
    run(&mut s, "file.save", json!({"path": file}));
    (s, [face, second], file)
}

fn opened(file: &std::path::Path) -> Session {
    let mut s = Session::default();
    run(&mut s, "doc.open", json!({"path": file}));
    s
}

fn its(s: &Session, op: &str) -> Option<Toolpath> {
    saved(s, &s.world_state().unwrap(), op).map(|(t, _)| t)
}

#[test]
fn a_job_opened_again_has_its_toolpaths_and_makes_again_only_what_was_changed() {
    let (s, [face, second], file) = saved_job("opened");
    assert!(!s.doc.plugin_data.keys().any(|k| is_ours(k)), "the open design has nothing of it");
    let made = |s: &Session, op: &str| {
        let st = s.world_state().unwrap();
        super::super::manufacture_toolpath::made_for_saving(s, &st).into_iter().find(|(o, ..)| o == op).map(|(_, t, _)| (*t).clone())
    };
    let again = opened(&file);
    assert_eq!(operations_without_toolpath(&again), [face.clone(), second.clone()], "nothing in hand yet");
    for op in [&face, &second] {
        assert!(made(&s, op).is_some());
        assert_eq!(its(&again, op), made(&s, op), "the same to the last digit");
    }
    assert!(crate::plugin::storage::list(&again).is_empty(), "no plugin is missing");
    begin_take_up(&again).unwrap().run();
    assert_eq!(operations_without_toolpath(&again), Vec::<String>::new());
    assert_eq!(made(&again, &face), made(&s, &face));
    assert!(begin_take_up(&again).is_none());

    // One changed before they are taken in hand is out of date, not never made.
    let mut changed = opened(&file);
    std::sync::Arc::make_mut(&mut changed.doc_mut().manufacture).setups[0].operations[1].cutting_feed += 1.0;
    begin_take_up(&changed).unwrap().run();
    let has = |op: &str| super::super::manufacture_toolpath::statuses(&changed).iter().find(|o| o.operation == op).map(|o| o.has.clone());
    assert!(matches!(has(&face), Some(Has::Current { .. })), "{:?}", has(&face));
    assert_eq!(has(&second), Some(Has::OutOfDate { last: None }));

    // Whatever one was made from that is not the same leaves it out.
    let after = |change: &dyn Fn(&mut Session)| {
        let mut s = opened(&file);
        change(&mut s);
        [&face, &second].map(|op| its(&s, op).is_some())
    };
    let mfg = |s: &mut Session, change: &dyn Fn(&mut Manufacture)| change(std::sync::Arc::make_mut(&mut s.doc_mut().manufacture));
    assert_eq!(after(&|_| ()), [true, true]);
    assert_eq!(after(&|s| mfg(s, &|m| m.setups[0].operations[1].cutting_feed += 1.0)), [true, false]);
    assert_eq!(after(&|s| mfg(s, &|m| m.setups[0].operations[1].name.push('X'))), [true, true], "a name cuts nothing");
    assert_eq!(after(&|s| mfg(s, &|m| m.tools[0].diameter += 0.1)), [false, false]);
    assert_eq!(after(&|s| mfg(s, &|m| m.setups[0].wcs.origin[2] += 0.1)), [false, false]);
    let hole = |s: &mut Session| {
        run(
            s,
            "solid.cylinder",
            json!({"radius": 2, "height": 5, "base": [50, 30, 20], "axis": [0, 0, -1], "operation": "cut", "targets": ["Part"]}),
        );
    };
    assert_eq!(after(&hole), [false, false], "the part itself");
    let _ = std::fs::remove_dir_all(file.parent().unwrap());
}

#[test]
fn a_saved_toolpath_that_is_not_what_its_name_says_is_never_taken() {
    let (_, [face, second], file) = saved_job("damaged");
    let mut s = opened(&file);
    let moves = index_of(&s.doc).into_iter().find(|x| x.operation == face).unwrap().moves;
    let key = file_of(&moves);
    let mut bytes = s.doc.plugin_data[&key].to_vec();
    *bytes.last_mut().unwrap() ^= 1;
    s.doc_mut().plugin_data.insert(key, bytes.into());
    assert_eq!((its(&s, &face).is_some(), its(&s, &second).is_some()), (false, true));
    s.doc_mut().plugin_data.insert(INDEX.to_string(), b"{\"format\": 99, \"toolpaths\": 3}".to_vec().into());
    assert!(its(&s, &second).is_none() && begin_take_up(&s).is_none());
    let _ = std::fs::remove_dir_all(file.parent().unwrap());
}

#[test]
fn saving_keeps_the_newest_of_each_and_one_not_in_hand_as_the_file_had_it() {
    let (_, [face, second], file) = saved_job("again");
    let mut s = opened(&file);
    // Saved before any was taken in hand.
    run(&mut s, "file.save", json!({"path": file}));
    let mut s = opened(&file);
    assert!(its(&s, &face).is_some() && its(&s, &second).is_some());
    let setup = s.doc.manufacture.setups[0].id.clone();
    run(&mut s, "cam.operation.update", json!({"operation": face, "cutting_feed": 777.0}));
    run(&mut s, "cam.operation.generate", json!({"setup": setup}));
    run(&mut s, "cam.operation.delete", json!({"operation": second}));
    run(&mut s, "file.save", json!({"path": file}));
    let s = opened(&file);
    let taken = its(&s, &face).unwrap();
    assert!(taken.moves.iter().any(|m| matches!(m.kind, MoveKind::Linear) && m.feed == 777.0));
    assert_eq!(s.doc.plugin_data.keys().filter(|k| is_ours(k)).count(), 2, "the list and the one toolpath");
    // Plain JSON has no room for them, and is still written.
    let mut s = s;
    let json_file = file.with_extension("json");
    run(&mut s, "file.save", json!({"path": json_file, "format": "json"}));
    assert!(!std::fs::read_to_string(&json_file).unwrap().contains(STORE));
    let _ = std::fs::remove_dir_all(file.parent().unwrap());
}

/// A job saved before its file kept toolpaths opens as it did: none, never made, and made when asked.
#[test]
fn an_older_job_file_opens_with_no_toolpaths_and_makes_them_as_before() {
    let (_, ops, file) = saved_job("older");
    let mut s = opened(&file);
    s.doc_mut().plugin_data.retain(|k, _| !is_ours(k));
    assert!(begin_take_up(&s).is_none() && ops.iter().all(|op| its(&s, op).is_none()));
    let has = |s: &Session| super::super::manufacture_toolpath::statuses(s).iter().map(|o| o.has.clone()).collect::<Vec<_>>();
    assert_eq!(has(&s), [Has::None, Has::None]);
    let setup = s.doc.manufacture.setups[0].id.clone();
    run(&mut s, "cam.operation.generate", json!({"setup": setup}));
    assert!(has(&s).iter().all(|h| matches!(h, Has::Current { .. })), "{:?}", has(&s));
    let _ = std::fs::remove_dir_all(file.parent().unwrap());
}

/// The plate faced, then roughed where that left stock, saved and opened again.
fn rest_job(name: &str) -> (Session, [String; 2], std::path::PathBuf) {
    let (mut s, setup) = plate();
    let face = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "face", "passes": passes(21.0, 20.0)}));
    let rest = json!({"kind": "three_axis", "strategy": "adaptive3d", "faces": [], "optimal_load": 2.0, "tolerance": 0.1, "rest": true,
        "passes": passes(20.0, 15.0)});
    let rest = add_op(&mut s, &setup, rest);
    run(&mut s, "cam.operation.generate", json!({"setup": setup}));
    let dir = std::env::temp_dir().join(format!("mm_saved_toolpaths_{name}_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("job.sc");
    run(&mut s, "file.save", json!({"path": file}));
    (opened(&file), [face, rest], file)
}

/// One that cuts what an earlier one left is taken only with that very one: by its number, not by
/// what it was made from, which can be the same for two that aren't.
#[test]
fn a_toolpath_is_taken_only_after_the_very_ones_it_was_made_after() {
    let (s, [face, rest], file) = rest_job("after");
    assert_eq!((earlier(&s, &face), earlier(&s, &rest)), (Some(Vec::new()), Some(vec![face.clone()])));
    let after = |change: &dyn Fn(&mut Vec<Saved>)| {
        let mut s = opened(&file);
        let mut toolpaths = index_of(&s.doc);
        change(&mut toolpaths);
        s.doc_mut().plugin_data.insert(INDEX.to_string(), serde_json::to_vec(&Index { format: FORMAT, toolpaths }).unwrap().into());
        [&face, &rest].map(|op| its(&s, op).is_some())
    };
    let of = |list: &[Saved], op: &str| list.iter().position(|x| x.operation == op).unwrap();
    assert_eq!(after(&|_| ()), [true, true]);
    assert_eq!(after(&|l| l.retain(|x| x.operation != face)), [false, false], "the earlier one isn't there");
    let other = |l: &mut Vec<Saved>| {
        let (a, b) = (of(l, &face), of(l, &rest));
        l[a].moves = l[b].moves.clone();
    };
    assert!(!after(&other)[1], "the earlier one is another");
    assert_eq!(
        after(&|l| {
            let at = of(l, &rest);
            l[at].after.clear();
        }),
        [true, false],
        "it doesn't say which it was made after"
    );
    let _ = std::fs::remove_dir_all(file.parent().unwrap());
}

/// What makes toolpaths may have changed from one build to the next without a name for it.
#[test]
fn a_toolpath_another_build_made_opens_out_of_date() {
    BUILD.set(Some("one"));
    let (_, [face, second], file) = saved_job("build");
    let s = opened(&file);
    assert!(its(&s, &face).is_some());
    BUILD.set(Some("two"));
    assert!(its(&s, &face).is_none() && its(&s, &second).is_none());
    begin_take_up(&s).unwrap().run();
    let statuses = super::super::manufacture_toolpath::statuses(&s);
    assert!(statuses.iter().all(|o| o.has == Has::OutOfDate { last: None }), "{:?}", statuses.iter().map(|o| o.has.clone()).collect::<Vec<_>>());
    let _ = std::fs::remove_dir_all(file.parent().unwrap());
}

/// The longest are left out where there is no room, and one made after one of them with it. Saving
/// says which.
#[test]
fn saving_says_which_toolpaths_the_file_had_no_room_for() {
    let (mut s, [face, rest], file) = rest_job("room");
    begin_take_up(&s).unwrap().run();
    let name = |s: &Session, op: &str| operation_name(s, op);
    let bytes = |s: &Session, op: &str| {
        let moves = index_of(&s.doc).into_iter().find(|x| x.operation == op).unwrap().moves;
        s.doc.plugin_data[&file_of(&moves)].len()
    };
    let (short, long) = (bytes(&s, &face), bytes(&s, &rest));
    assert!(short < long, "{short} {long}");
    let mut save = |most: usize| {
        MOST.set(Some(most));
        let said = run(&mut s, "file.save", json!({"path": file}));
        let again = opened(&file);
        let kept = [&face, &rest].map(|op| index_of(&again.doc).iter().any(|x| x.operation == **op));
        (kept, serde_json::to_string(&said["warnings"]).unwrap())
    };
    let (kept, said) = save(short + long);
    assert!(kept == [true, true] && !said.contains("no room"), "{said}");
    let (kept, said) = save(long);
    assert_eq!(kept, [true, false]);
    assert!(said.contains("no room") && said.contains(&name(&opened(&file), &rest)), "{said}");
    let (kept, said) = save(short - 1);
    assert_eq!(kept, [false, false]);
    assert!(said.contains(&name(&opened(&file), &face)) && said.contains(&name(&opened(&file), &rest)), "{said}");
    let _ = std::fs::remove_dir_all(file.parent().unwrap());
}

fn operation_name(s: &Session, op: &str) -> String {
    let (si, oi) = s.doc.manufacture.find_operation(op).unwrap();
    s.doc.manufacture.setups[si].operations[oi].name.clone()
}

/// Verify Export and the export stamp go by the design's content: making its toolpaths is no change
/// to it.
#[test]
fn making_toolpaths_and_saving_leaves_the_designs_content_as_it_was() {
    let (mut s, setup) = plate();
    add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "face", "passes": passes(21.0, 20.0)}));
    let print = |s: &Session| {
        let bytes = s.container_bytes(None, solidcraft_io::DesignCompression::Fast, false, false, None, true).unwrap();
        let kept = solidcraft_io::read_design(&bytes).unwrap().plugin_data.keys().any(|k| is_ours(k));
        (kept, solidcraft_io::design_content_sha256(&bytes).unwrap())
    };
    let before = print(&s);
    run(&mut s, "cam.operation.generate", json!({"setup": setup}));
    let after = print(&s);
    assert_eq!((before.0, after.0), (false, true));
    assert_eq!(before.1, after.1);
}

/// With a vise's file out of reach a toolpath held in it is not known to be right: made again.
#[test]
fn a_toolpath_held_in_a_vise_nobody_can_read_is_not_taken() {
    use super::super::manufacture_fixture_solids::tests::{plain, vise, write_vise};
    use solidcraft_doc::manufacture::model::FixtureUse;
    let (mut s, [face, _], file) = saved_job("vise");
    let dir = file.with_file_name("Library");
    let gone = file.with_file_name("Gone");
    std::fs::create_dir_all(&dir).unwrap();
    let def = vise(&write_vise(&dir));
    let held = FixtureUse { id: String::new(), def, config: plain(), at: None, offset: None };
    std::sync::Arc::make_mut(&mut s.doc_mut().manufacture).setups[0].workholding = vec![held];
    s.cam_fixture_folder = Some(dir.to_string_lossy().into_owned());
    let setup = s.doc.manufacture.setups[0].id.clone();
    run(&mut s, "cam.operation.generate", json!({"setup": setup}));
    run(&mut s, "file.save", json!({"path": file}));
    let taken = || {
        let mut s = opened(&file);
        s.cam_fixture_folder = Some(dir.to_string_lossy().into_owned());
        its(&s, &face).is_some()
    };
    assert!(taken());
    std::fs::rename(&dir, &gone).unwrap();
    assert!(!taken());
    std::fs::rename(&gone, &dir).unwrap();
    assert!(taken());
    let _ = std::fs::remove_dir_all(file.parent().unwrap());
}

/// A plate with a line drawn over its top face and a clamp beside it, and the line's Scribe:
/// the setup and the operation.
pub(in crate::cmd) fn scribed(name: &str) -> (Session, String, String) {
    let dir = std::env::temp_dir().join(format!("mm_saved_toolpaths_{name}_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("Plate.step");
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 10, "width": 10, "height": 10}));
    run(&mut s, "file.export", json!({"path": file}));
    // A line 1 mm over the top face, outside any solid.
    let line = "#900020=(GEOMETRIC_REPRESENTATION_CONTEXT(3)GLOBAL_UNCERTAINTY_ASSIGNED_CONTEXT((#900021))GLOBAL_UNIT_ASSIGNED_CONTEXT((#900022,#900023))REPRESENTATION_CONTEXT('',''));\n\
        #900021=UNCERTAINTY_MEASURE_WITH_UNIT(LENGTH_MEASURE(1.E-6),#900022,'','');\n\
        #900022=(LENGTH_UNIT()NAMED_UNIT(*)SI_UNIT(.MILLI.,.METRE.));\n\
        #900023=(NAMED_UNIT(*)PLANE_ANGLE_UNIT()SI_UNIT($,.RADIAN.));\n\
        #900900=CARTESIAN_POINT('',(0.,5.,11.));\n#900901=CARTESIAN_POINT('',(10.,5.,11.));\n#900902=DIRECTION('',(1.,0.,0.));\n\
        #900903=VECTOR('',#900902,1.);\n#900904=LINE('',#900900,#900903);\n\
        #900905=TRIMMED_CURVE('L',#900904,(#900900),(#900901),.T.,.CARTESIAN.);\n\
        #900911=GEOMETRIC_CURVE_SET('L',(#900905));\n\
        #900060=GEOMETRICALLY_BOUNDED_WIREFRAME_SHAPE_REPRESENTATION('',(#900911),#900020);\n";
    let text = std::fs::read_to_string(&file).unwrap();
    let (data, end) = text.rsplit_once("ENDSEC;").unwrap();
    std::fs::write(&file, format!("{data}{line}ENDSEC;{end}")).unwrap();
    let mut s = Session::default();
    run(&mut s, "file.insert_step", json!({"path": file}));
    let body = s.model.state().bodies[0].name.clone();
    let line = run(&mut s, "model.curves", json!({}))["curves"][0]["reference"].clone();
    run(&mut s, "solid.box", json!({"length": 5, "width": 5, "height": 30, "corner": [20, 0, 0], "operation": "new", "body_name": "Clamp"}));
    let mut ball = super::super::manufacture_toolpath::tests::end_mill("T1");
    (ball["kind"], ball["diameter"], ball["shaft_diameter"], ball["corner_radius"]) = (json!("ball_end_mill"), json!(3.0), json!(3.0), json!(1.5));
    run(&mut s, "cam.tools.add", json!({"tools": [ball]}));
    let setup = json!({"op_number": 10, "part_bodies": [body], "stock_around": {"side": 2.0, "top": 1.0, "bottom": 0.0}});
    let setup = run(&mut s, "cam.setup.create", setup)["setup"].as_str().unwrap().to_string();
    run(&mut s, "cam.setup.update", json!({"setup": setup, "fixture_bodies": ["Clamp"]}));
    let op = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "scribe", "curves": [line], "depth": 0.1, "passes": passes(0.0, 0.0)}));
    let _ = std::fs::remove_dir_all(dir);
    (s, setup, op)
}

fn front_edge(s: &Session, z: f64) -> String {
    edge_along(s, 0.0, z)
}

fn edge_along(s: &Session, y: f64, z: f64) -> String {
    let st = s.world_state().unwrap();
    let b = st.body("Part").unwrap();
    let names = solidcraft_doc::naming::edge_names(b);
    let edges = b.body.edge_faces_and_points();
    let i = edges.iter().position(|(_, pts)| pts.len() >= 2 && pts.iter().all(|p| (p.z - z).abs() < 1e-9 && (p.y - y).abs() < 1e-9)).expect("edge");
    super::super::manufacture_toolpath::format_geometry_ref("Part", &names[i])
}

/// Which kinds have a toolpath pinned below, by the name they are saved under. A new kind has to be
/// put here: pinned, or with why it isn't.
fn pinned(strategy: &Strategy) -> bool {
    match strategy {
        Strategy::Face { .. }
        | Strategy::Contour2d { .. }
        | Strategy::Pocket2d { .. }
        | Strategy::Adaptive2d { .. }
        | Strategy::Slot { .. }
        | Strategy::Chamfer2d { .. }
        | Strategy::Drill { .. }
        | Strategy::ThreadMill { .. }
        | Strategy::Bore { .. }
        | Strategy::Adaptive3d { .. }
        | Strategy::Parallel3d { .. }
        | Strategy::SteepShallow3d { .. }
        | Strategy::Trace { .. }
        | Strategy::Flow3d { .. }
        | Strategy::Blend3d { .. }
        | Strategy::Engrave(_)
        | Strategy::Probe(_)
        | Strategy::Scribe { .. } => true,
        // Not made yet, or not made here at all.
        Strategy::Contour3d { .. }
        | Strategy::DovetailFlanks { .. }
        | Strategy::Scallop3d { .. }
        | Strategy::Pencil3d { .. }
        | Strategy::Locked(_)
        | Strategy::ManualNc(_) => false,
    }
}

/// One small toolpath of each kind, by the print of its moves. When one of these differs, what makes
/// that kind has changed: a job file still has the ones made before. If those could gouge, crash or
/// leave stock, name the fix in `manufacture_fixes::FIXES`, so that they open out of date. Then
/// put the new print here.
#[test]
fn a_kind_of_toolpath_that_comes_out_different_is_seen_here() {
    use super::super::manufacture_toolpath::tests::{end_mill, face_named, floor_face, hole_face, probe_tool};
    use solidcraft_kernel::FaceSurface;
    let (mut s, setup) = plate();
    let tool = |id: &str, number: u32, kind: &str, diameter: f64| {
        let mut t = end_mill(id);
        (t["number"], t["kind"], t["diameter"], t["shaft_diameter"]) = (json!(number), json!(kind), json!(diameter), json!(diameter));
        t
    };
    let mut threader = tool("T4", 4, "thread_mill", 4.0);
    threader["thread_pitch"] = json!(1.0);
    let mut chamfer = tool("T5", 5, "chamfer_mill", 6.0);
    chamfer["tip_angle"] = json!(std::f64::consts::FRAC_PI_2);
    let tools = json!([
        tool("T2", 2, "flat_end_mill", 3.0),
        tool("T3", 3, "drill", 6.0),
        threader,
        chamfer,
        tool("T6", 6, "ball_end_mill", 6.0),
        probe_tool("P")
    ]);
    run(&mut s, "cam.tools.add", json!({"tools": tools}));
    let (floor, edge, hole) = (floor_face(&s), front_edge(&s, 0.0), hole_face(&s));
    let top = face_named(&s, |f| matches!(f, FaceSurface::Plane { normal, point } if normal.z > 0.99 && (point.z - 20.0).abs() < 1e-9));
    let east = face_named(&s, |f| matches!(f, FaceSurface::Plane { normal, point } if normal.x > 0.99 && (point.x - 60.0).abs() < 1e-9));
    let kinds: Vec<(&str, serde_json::Value)> = vec![
        ("T1", json!({"strategy": "face", "passes": passes(21.0, 20.0)})),
        ("T1", json!({"strategy": "contour2d", "edges": [edge], "side": "outside", "passes": passes(20.0, 0.0)})),
        ("T1", json!({"strategy": "pocket2d", "faces": [floor], "passes": passes(20.0, 15.0)})),
        ("T1", json!({"strategy": "adaptive2d", "faces": [floor], "optimal_load": 1.0, "passes": passes(20.0, 15.0)})),
        ("T1", json!({"strategy": "slot", "edges": [edge], "passes": passes(20.0, 18.0)})),
        ("T5", json!({"strategy": "chamfer2d", "edges": [front_edge(&s, 20.0)], "width": 0.5, "tip_offset": 0.5})),
        ("T3", json!({"strategy": "drill", "holes": [hole], "cycle": {"cycle": "drill", "dwell_s": 0.0}})),
        ("T4", json!({"strategy": "thread_mill", "holes": [hole], "internal": true, "pitch": 1.0, "major_diameter": 7.0})),
        ("T2", json!({"strategy": "bore", "holes": [hole], "internal": true, "passes": passes(20.0, 10.0)})),
        ("T1", json!({"strategy": "adaptive3d", "faces": [], "optimal_load": 2.0, "tolerance": 0.1, "rest": false, "passes": passes(21.0, 15.0)})),
        ("T6", json!({"strategy": "parallel3d", "faces": [], "angle": 0.0, "tolerance": 0.1, "passes": passes(21.0, 15.0)})),
        ("T6", json!({"strategy": "steep_shallow3d", "faces": [], "slope": 45f64.to_radians(), "passes": passes(21.0, 15.0)})),
        ("T1", json!({"strategy": "trace", "curves": [edge], "passes": passes(20.0, 19.0)})),
        ("T6", json!({"strategy": "flow3d", "faces": [floor], "tolerance": 0.1, "along": "u", "direction": "both", "passes": passes(21.0, 14.0)})),
        (
            "T6",
            json!({"strategy": "blend3d", "faces": [top], "curves": {"start": [front_edge(&s, 20.0)], "end": [edge_along(&s, 40.0, 20.0)]},
            "tolerance": 0.1, "direction": "both", "passes": passes(21.0, 0.0)}),
        ),
        (
            "T2",
            json!({"strategy": "engrave", "content": {"content": "text", "text": "I"}, "start": [5.0, 5.0], "top": 20.0, "face": null,
            "height": 4.0, "depth": 0.2, "angle": 0.0, "clearance": 2.0, "sharp_corners": false}),
        ),
        ("P", json!({"strategy": "probe", "probe": "surface_x", "target": [east]})),
    ];
    let print = |s: &mut Session, name: String, op: &str| {
        run(s, "cam.operation.generate", json!({"operation": op}));
        let t = run(s, "cam.toolpath", json!({"operation": op}))["toolpath"].clone();
        let t: Toolpath = serde_json::from_value(t).unwrap();
        assert!(t.moves.iter().any(|m| !matches!(m.kind, MoveKind::Rapid)), "{name} cuts nothing: {:?}", t.findings);
        (name, super::super::manufacture_shape_print::moves_print(&t).unwrap()[..16].to_string())
    };
    let mut now = Vec::new();
    for (tool, mut kind) in kinds {
        let name = kind["strategy"].as_str().unwrap().to_string();
        assert!(pinned(&serde_json::from_value(kind.clone()).unwrap()), "{name}");
        kind["kind"] = json!("three_axis");
        // By itself in the setup, so that no kind goes by what another one leaves.
        let op = json!({"setup": setup, "tool": tool, "kind": kind, "spindle_rpm": 8000.0, "cutting_feed": 1000.0, "plunge_feed": 300.0});
        let op = run(&mut s, "cam.operation.create", op)["operation"].as_str().unwrap().to_string();
        now.push(print(&mut s, name, &op));
        run(&mut s, "cam.operation.delete", json!({"operation": op}));
    }
    // A drawn line, which this plate doesn't have.
    let (mut s, _, op) = scribed("pin-scribe");
    now.push(print(&mut s, "scribe".into(), &op));
    let now: Vec<(&str, &str)> = now.iter().map(|(a, b)| (a.as_str(), b.as_str())).collect();
    assert_eq!(now, PINNED);
}

const PINNED: &[(&str, &str)] = &[
    ("face", "398461ee4fffe821"),
    ("contour2d", "590c2e9fe3be680b"),
    ("pocket2d", "aef0606f40b428c4"),
    ("adaptive2d", "d161ca670b01aba9"),
    ("slot", "78ebd6a47e7b6d2e"),
    ("chamfer2d", "7de2b7c8f6537f86"),
    ("drill", "f1b64e74819f9e8d"),
    ("thread_mill", "a82425070d0cd846"),
    ("bore", "f54eb226fd4fa159"),
    ("adaptive3d", "5afe5237fd9ed5b8"),
    ("parallel3d", "7b2ae39c5f1441c4"),
    ("steep_shallow3d", "6cf0edd51259b486"),
    ("trace", "6a94034f2737afa4"),
    ("flow3d", "597bae0148823e47"),
    ("blend3d", "3f78d43aeb9e2bcb"),
    ("engrave", "167d6ecb87b829bc"),
    ("probe", "28b216a20ceb15dc"),
    ("scribe", "63a20793dff01eff"),
];
