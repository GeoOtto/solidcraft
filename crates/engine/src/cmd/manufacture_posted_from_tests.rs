use serde_json::json;
use solidcraft_doc::manufacture::model::Stock;

use super::super::manufacture_nc_program::{ProgramState, program_rows};
use super::super::manufacture_output::tests::{scratch, with_machine};
use super::super::manufacture_toolpath::tests::{add_op, floor_face, front_bottom_edge, hole_face, passes, plate, run};
use super::*;

/// The plate with a block beside it that holds it, one face toolpath, posted.
fn posted(folder: &str) -> (Session, String, String, std::path::PathBuf) {
    posted_with(folder, json!({"kind": "three_axis", "strategy": "face", "passes": passes(21.0, 20.0)}))
}

fn posted_with(folder: &str, kind: serde_json::Value) -> (Session, String, String, std::path::PathBuf) {
    let (mut s, setup) = plate();
    run(&mut s, "solid.box", json!({"length": 60, "width": 10, "height": 8, "corner": [0, -14, 0], "operation": "new", "body_name": "Clamp"}));
    run(&mut s, "cam.setup.update", json!({"setup": setup, "fixture_bodies": ["Clamp"]}));
    with_machine(&mut s, &setup);
    let gcode = scratch(folder).join("700001").join("G-Code");
    std::fs::create_dir_all(&gcode).unwrap();
    run(&mut s, "cam.job.set", json!({"op": 50, "sheet_folder": gcode.to_string_lossy()}));
    let op = add_op(&mut s, &setup, kind);
    let r = run(&mut s, "cam.post", json!({"setup": setup}));
    run(&mut s, "cam.program.posted", json!({"setup": setup, "posted": r["posted"]}));
    (s, setup, op, gcode)
}

/// The design of `s` as it is opened from its file: no toolpath made, no body it knew.
fn opened(s: &Session) -> Session {
    let mut doc = (*s.doc).clone();
    let text = serde_json::to_string(&*doc.manufacture).unwrap();
    doc.manufacture = Arc::new(serde_json::from_str(&text).unwrap());
    Session::opened(doc, None)
}

fn first(s: &Session) -> (ProgramState, Vec<Since>) {
    let row = program_rows(s)[0].clone();
    (row.state, row.since)
}

#[test]
fn a_job_opened_again_tells_what_was_changed_since_its_program_was_posted() {
    let (s, setup, op, gcode) = posted("from-opened");
    let same = opened(&s);
    assert_eq!(first(&same), (ProgramState::Posted, Vec::new()));
    assert!(super::super::manufacture_toolpath::statuses(&same).made().is_empty(), "looking makes no toolpath");

    let after = |change: &dyn Fn(&mut Session)| {
        let mut s = opened(&s);
        change(&mut s);
        first(&s)
    };
    let changed = |since: &[Since]| (ProgramState::Changed, since.to_vec());
    let hole = |s: &mut Session, x: f64| {
        run(s, "solid.cylinder", json!({"radius": 2, "height": 5, "base": [x, 30, 20], "axis": [0, 0, -1], "operation": "cut", "targets": ["Part"]}))
    };
    assert_eq!(after(&|s| drop(hole(s, 50.0))), changed(&[Since::Part]));
    let clamp = |s: &mut Session| {
        run(s, "solid.box", json!({"length": 5, "width": 5, "height": 9, "corner": [0, -14, 0], "operation": "join", "targets": ["Clamp"]}))
    };
    assert_eq!(after(&|s| drop(clamp(s))), changed(&[Since::Fixture("Clamp".into())]));
    assert_eq!(after(&|s| drop(run(s, "cam.operation.update", json!({"operation": op, "cutting_feed": 900.0})))).0, ProgramState::Changed);
    let mfg = |s: &mut Session, change: &dyn Fn(&mut Manufacture)| change(Arc::make_mut(&mut s.doc_mut().manufacture));
    let named = |s: &Session| Since::Toolpath(s.doc.manufacture.setups[0].operations[0].name.clone());
    assert_eq!(after(&|s| mfg(s, &|m| m.setups[0].operations[0].cutting_feed = 900.0)), changed(&[named(&s)]));
    let math = || solidcraft_doc::manufacture::model::FieldFormula { field: "top".into(), text: "1 + 2".into(), unit: "in".into() };
    let typed = |s: &mut Session| mfg(s, &|m| m.setups[0].operations[0].formulas.push(math()));
    assert_eq!(after(&typed), (ProgramState::Posted, Vec::new()), "the math in a box, not what it gives");
    assert_eq!(after(&|s| mfg(s, &|m| m.setups[0].wcs.origin[0] += 1.0)), changed(&[Since::Zero]));
    assert_eq!(after(&|s| mfg(s, &|m| m.tools[0].number += 1)), changed(&[Since::Tool(s.doc.manufacture.tools[0].number + 1)]));
    assert_eq!(after(&|s| mfg(s, &|m| m.machines[0].name.push('X'))), changed(&[Since::Machine]));
    assert_eq!(after(&|s| mfg(s, &|m| m.setups[0].op_number = Some(60))), changed(&[Since::Setup]));
    assert_eq!(
        after(&|s| mfg(s, &|m| m.setups[0].stock = Stock::Cylinder { center: [0.0; 3], radius: 50.0, z_min: 0.0, z_max: 21.0 })),
        changed(&[Since::Stock])
    );
    // What this setup does not read says nothing of its program.
    assert_eq!(
        after(&|s| mfg(s, &|m| {
            let mut other = m.setups[0].clone();
            (other.id, other.name) = ("other".into(), "OP60".into());
            other.wcs.origin[0] += 5.0;
            m.setups.push(other);
        })),
        (ProgramState::Posted, Vec::new())
    );
    let unread = |s: &mut Session| {
        run(s, "solid.box", json!({"length": 5, "width": 5, "height": 5, "corner": [200, 0, 0], "operation": "new", "body_name": "Else"}))
    };
    assert_eq!(after(&|s| drop(unread(s))), (ProgramState::Posted, Vec::new()));
    let _ = (setup, std::fs::remove_dir_all(gcode.parent().unwrap().parent().unwrap()));
}

#[test]
fn a_program_that_did_not_say_what_it_was_made_from_or_says_more_than_is_known_is_never_as_posted() {
    let (s, _, _, gcode) = posted("from-older");
    let with = |change: &dyn Fn(&mut LastPost)| {
        let mut s = opened(&s);
        change(Arc::make_mut(&mut s.doc_mut().manufacture).nc_programs[0].last_post.as_mut().unwrap());
        first(&s)
    };
    assert_eq!(with(&|l| l.from.clear()), (ProgramState::NotChecked, Vec::new()));
    // The one number an older version kept still tells that something was changed.
    assert_eq!(with(&|l| (l.from, l.made_from) = (Vec::new(), "0.0".into())).0, ProgramState::Changed);
    assert_eq!(with(&|l| l.from.retain(|p| p.what != what::BODY)), (ProgramState::Changed, vec![Since::Part]));
    assert_eq!(
        with(&|l| l.from.iter_mut().filter(|p| p.what == what::BODY).for_each(|p| p.print.clear())),
        (ProgramState::Changed, vec![Since::Part])
    );
    let unknown = PostedFrom { what: "air".into(), id: String::new(), print: "1".into() };
    assert_eq!(with(&|l| l.from.push(unknown.clone())), (ProgramState::Changed, vec![Since::Setup]));
    let fixes = |l: &mut LastPost| l.from.iter_mut().filter(|p| p.what == what::FIXES).for_each(|p| p.print = text_print(b"gone"));
    assert_eq!(with(&fixes), (ProgramState::Changed, vec![Since::Fix]));
    let _ = std::fs::remove_dir_all(gcode.parent().unwrap().parent().unwrap());
}

/// A Steep and Shallow from before the last pass at a sharp edge was kept could leave stock along
/// it: a program posted from one says it is from before a fix. One of another kind goes on as it was.
#[test]
fn a_program_with_a_toolpath_from_before_its_fix_says_so() {
    let steep = json!({"kind": "three_axis", "strategy": "steep_shallow3d", "faces": [], "slope": 45f64.to_radians(), "passes": passes(21.0, 15.0)});
    let edge = front_bottom_edge(&plate().0);
    let contour = json!({"kind": "three_axis", "strategy": "contour2d", "edges": [edge], "side": "outside", "passes": passes(21.0, 0.0)});
    for (kind, then) in [(steep, (ProgramState::Changed, vec![Since::Fix])), (contour, (ProgramState::Posted, Vec::new()))] {
        let (s, _, op, gcode) = posted_with("from-before-a-fix", kind);
        let mut s = opened(&s);
        let last = Arc::make_mut(&mut s.doc_mut().manufacture).nc_programs[0].last_post.as_mut().unwrap();
        // As it was posted when no kind had a fix to its name.
        last.from.iter_mut().filter(|p| p.what == what::FIXES && p.id == op).for_each(|p| p.print = text_print(b""));
        assert_eq!(first(&s), then);
        let _ = std::fs::remove_dir_all(gcode.parent().unwrap().parent().unwrap());
    }
}

/// The list is only good while it names whatever a toolpath reads: a body read and not in it could be
/// changed without a word.
#[test]
fn every_body_a_toolpath_reads_is_in_the_list() {
    let (mut s, setup) = plate();
    for (name, x, z) in [("Clamp", -30.0, 0.0), ("Bar", 80.0, 0.0), ("Post", 20.0, 60.0), ("Else", 160.0, 0.0)] {
        run(&mut s, "solid.box", json!({"length": 20, "width": 20, "height": 12, "corner": [x, 0, z], "operation": "new", "body_name": name}));
    }
    run(&mut s, "cam.setup.update", json!({"setup": setup, "fixture_bodies": ["Clamp"], "stock": {"kind": "body", "body": "Bar"}}));
    let floor = floor_face(&s);
    let mut p = passes(21.0, 15.0);
    p["height_refs"] = json!({"top": {"from": {"kind": "absolute"}, "offset": 21.0}, "bottom": {"from": {"kind": "face", "face": floor}, "offset": 0.0},
        "clearance": {"from": {"kind": "absolute"}, "offset": 36.0}, "retract": {"from": {"kind": "absolute"}, "offset": 26.0}});
    let box_of = json!({"boundary": "box", "around": {"what": "bodies", "bodies": ["Post"]}, "offsets": [0.0, 0.0, 0.0, 0.0]});
    let (hole, edge) = (hole_face(&s), front_bottom_edge(&s));
    let kinds = [
        (json!({"kind": "three_axis", "strategy": "face", "passes": passes(21.0, 20.0)}), None),
        (json!({"kind": "three_axis", "strategy": "pocket2d", "passes": p, "faces": [floor]}), None),
        (json!({"kind": "three_axis", "strategy": "parallel3d", "faces": [], "passes": passes(21.0, 0.0), "angle": 0.0, "boundary": box_of}), None),
        (json!({"kind": "three_axis", "strategy": "drill", "holes": [hole], "cycle": {"cycle": "drill", "dwell_s": 0.0}}), None),
        (
            json!({"kind": "three_axis", "strategy": "adaptive3d", "faces": [], "optimal_load": 2.0, "tolerance": 0.1, "rest": true, "passes": passes(21.0, 15.0)}),
            None,
        ),
        (json!({"kind": "three_axis", "strategy": "contour2d", "edges": [edge], "side": "outside", "passes": passes(20.0, 0.0)}), Some("Else")),
    ];
    // The second time with no part picked in the setup.
    for (at, (kind, model)) in kinds.iter().chain(&kinds).enumerate() {
        if at == kinds.len() {
            Arc::make_mut(&mut s.doc_mut().manufacture).setups[0].part_bodies.clear();
        }
        let op = add_op(&mut s, &setup, kind.clone());
        if let Some(model) = model {
            run(&mut s, "cam.operation.update", json!({"operation": op, "model": {"set": {"bodies": [model]}}}));
        }
        reads_only_what_is_listed(&mut s, &setup, &op, at < kinds.len());
    }
}

/// Makes `op` and holds the bodies it read against the list; `some`: it has to read one.
fn reads_only_what_is_listed(s: &mut Session, setup: &str, op: &str, some: bool) {
    let done = s.execute("cam.operation.generate", &json!({"operation": op}));
    let read = super::super::manufacture_toolpath::bodies_read_by(s, op);
    assert!(!some || !read.is_empty(), "{done:?}");
    let its = s.doc.manufacture.setup(setup).unwrap().clone();
    let kind = &its.operations.iter().find(|o| o.id == op).unwrap().kind;
    let list = posted_from(s, &its, &[]);
    for body in read {
        assert!(list.iter().any(|p| p.id == body && [what::BODY, what::FIXTURE_BODY].contains(&p.what.as_str())), "{kind:?} reads {body}: {list:?}");
    }
}

/// A plate with a line drawn over its top face and a clamp beside it, and the line's Scribe:
/// the setup and the operation.
pub(in crate::cmd) fn scribed(name: &str) -> (Session, String, String) {
    let dir = scratch(name);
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

/// The same for a line scribed on the part: with no part picked in the setup it makes nothing and
/// reads nothing.
#[test]
fn every_body_a_scribed_line_reads_is_in_the_list() {
    let (mut s, setup, op) = scribed("from-scribe");
    reads_only_what_is_listed(&mut s, &setup, &op, true);
    Arc::make_mut(&mut s.doc_mut().manufacture).setups[0].part_bodies.clear();
    assert!(s.execute("cam.operation.generate", &json!({"operation": op})).is_ok());
    reads_only_what_is_listed(&mut s, &setup, &op, false);
}

/// A component moved with its shape as it was: what holds the part stands somewhere else.
#[test]
fn a_fixtures_component_moved_puts_its_program_out_of_date() {
    let (mut s, setup, _, gcode) = posted("from-moved");
    let holds = run(&mut s, "component.from_bodies", json!({"bodies": ["Clamp"]}))["components"][0]["component"].as_u64().unwrap();
    let clamp = s.doc.manufacture.setups[0].fixture_bodies[0].clone();
    let r = run(&mut s, "cam.post", json!({"setup": setup}));
    run(&mut s, "cam.program.posted", json!({"setup": setup, "posted": r["posted"]}));
    assert_eq!(first(&s), (ProgramState::Posted, Vec::new()));
    for capture in [true, false] {
        let mut s = opened(&s);
        assert_eq!(first(&s), (ProgramState::Posted, Vec::new()));
        let occurrence = s.doc.occurrences.iter().find(|o| o.component == holds).unwrap().id;
        run(
            &mut s,
            "occurrence.move",
            json!({"occurrence": occurrence, "space": "world", "translate": [0, -5, 0], "capture": capture, "move_grounded": true}),
        );
        assert_eq!(first(&s), (ProgramState::Changed, vec![Since::Fixture(clamp.clone())]), "{capture}");
    }
    let _ = std::fs::remove_dir_all(gcode.parent().unwrap().parent().unwrap());
}

/// A program of a part of the setup, whose toolpath cuts what an earlier one left that isn't in it: that
/// one changed is told by its name. Its speeds leave the same stock, and one that nothing here goes by
/// is none of its business.
#[test]
fn a_toolpath_a_program_goes_by_and_leaves_out_puts_it_out_of_date() {
    let (mut s, setup, face, gcode) = posted("from-earlier");
    let rest = json!({"kind": "three_axis", "strategy": "adaptive3d", "faces": [], "optimal_load": 2.0, "tolerance": 0.1, "rest": true,
        "passes": passes(20.0, 15.0)});
    let rest = add_op(&mut s, &setup, rest);
    let after = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "face", "passes": passes(20.0, 19.0)}));
    let p = json!({"setup": setup, "operations": [rest], "try_as": "F"});
    let id = run(&mut s, "cam.program.create", p)["program"].as_str().unwrap().to_string();
    let r = run(&mut s, "cam.post", json!({"setup": setup, "program": id}));
    run(&mut s, "cam.program.posted", json!({"setup": setup, "program": id, "posted": r["posted"]}));
    let after_changing = |op: &str, change: &dyn Fn(&mut Operation)| {
        let mut s = opened(&s);
        let m = Arc::make_mut(&mut s.doc_mut().manufacture);
        change(m.setups[0].operations.iter_mut().find(|o| o.id == op).unwrap());
        let row = program_rows(&s).iter().find(|r| r.id == id).unwrap().clone();
        (row.state, row.since)
    };
    assert_eq!(after_changing(&face, &|_| {}), (ProgramState::Posted, Vec::new()));
    let name = s.doc.manufacture.setups[0].operations[0].name.clone();
    let lower =
        |o: &mut Operation| o.kind = serde_json::from_value(json!({"kind": "three_axis", "strategy": "face", "passes": passes(21.0, 20.5)})).unwrap();
    assert_eq!(after_changing(&face, &lower), (ProgramState::Changed, vec![Since::Toolpath(name.clone())]));
    assert_eq!(after_changing(&face, &|o| o.suppressed = true), (ProgramState::Changed, vec![Since::Toolpath(name)]));
    assert_eq!(after_changing(&face, &|o| o.cutting_feed *= 2.0), (ProgramState::Posted, Vec::new()));
    assert_eq!(after_changing(&after, &lower), (ProgramState::Posted, Vec::new()));
    let _ = std::fs::remove_dir_all(gcode.parent().unwrap().parent().unwrap());
}

/// Held in a vise of the shop's library, whose folder then can't be reached: nothing says that the
/// vise was changed, nor that it wasn't. What was really changed is still told.
#[test]
fn a_vise_whose_files_are_out_of_reach_is_not_said_to_be_changed() {
    use super::super::manufacture_fixture_solids::tests::{plain, vise, write_vise};
    let (mut s, setup, _, gcode) = posted("from-vise");
    let dir = gcode.with_file_name("Library");
    let gone = gcode.with_file_name("Gone");
    std::fs::create_dir_all(&dir).unwrap();
    let held = FixtureUse {
        id: String::new(),
        def: vise(&write_vise(&dir)),
        config: plain(),
        at: None,
        offset: None,
        idle: false,
        group: None,
        joined: None, joint: None,
        piece: None,
        jaws: None,
    };
    Arc::make_mut(&mut s.doc_mut().manufacture).setups[0].workholding = vec![held];
    let opened = |s: &Session| {
        let mut again = opened(s);
        again.cam_fixture_folder = Some(dir.to_string_lossy().into_owned());
        again.cam_job = s.cam_job.clone();
        again
    };
    let post = |s: &mut Session| {
        let r = run(s, "cam.post", json!({"setup": setup}));
        run(s, "cam.program.posted", json!({"setup": setup, "posted": r["posted"]}));
    };
    let away = |s: &Session| program_rows(s)[0].files_away;
    let mut s = opened(&s);
    post(&mut s);
    let here = opened(&s);
    assert_eq!((first(&here), away(&here)), ((ProgramState::Posted, Vec::new()), false));

    std::fs::rename(&dir, &gone).unwrap();
    let mut there = opened(&s);
    assert_eq!((first(&there), away(&there)), ((ProgramState::NotChecked, Vec::new()), true));
    Arc::make_mut(&mut there.doc_mut().manufacture).setups[0].wcs.origin[0] += 1.0;
    assert_eq!((first(&there), away(&there)), ((ProgramState::Changed, vec![Since::Zero]), false));
    // Posted while nobody could read it: that is never held to be the same later.
    let mut blind = opened(&s);
    post(&mut blind);
    assert_eq!((first(&blind), away(&blind)), ((ProgramState::NotChecked, Vec::new()), true));

    std::fs::rename(&gone, &dir).unwrap();
    let back = opened(&s);
    assert_eq!((first(&back), away(&back)), ((ProgramState::Posted, Vec::new()), false));
    let blind = opened(&blind);
    assert_eq!((first(&blind), away(&blind)), ((ProgramState::NotChecked, Vec::new()), true));
    std::fs::write(dir.join("vise.step"), b"another").unwrap();
    assert_eq!(first(&opened(&s)), (ProgramState::Changed, vec![Since::Fixture("Vise".into())]));
    let _ = std::fs::remove_dir_all(gcode.parent().unwrap().parent().unwrap());
}
