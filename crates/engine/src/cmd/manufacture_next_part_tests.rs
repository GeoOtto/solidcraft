use serde_json::{Value, json};
use solidcraft_doc::manufacture::model::{FixtureAvoid, FixtureUse, Setup, SetupFinding, Stock, StockAxis, Tenon, ZeroPick};

use super::*;
use crate::Session;
use crate::cmd::manufacture_toolpath::tests::{add_op, plate};

fn run(s: &mut Session, id: &str, p: Value) -> Value {
    s.execute(id, &p).unwrap_or_else(|e| panic!("{id}: {e}"))
}

fn setups(s: &Session) -> &[Setup] {
    &s.doc.manufacture.setups
}

fn names(s: &Session) -> Vec<&str> {
    setups(s).iter().map(|x| x.name.as_str()).collect()
}

/// `plate` with its one setup called `name`.
fn job(name: &str) -> (Session, String) {
    let (mut s, setup) = plate();
    run(
        &mut s,
        "cam.setup.update",
        json!({"setup": setup, "name": name, "op_number": 50, "material_text": "6061-T6", "wcs": {"offset": {"kind": "standard", "number": 55}}}),
    );
    (s, setup)
}

fn face(s: &mut Session, setup: &str) -> String {
    let passes = json!({"top": 21.0, "bottom": 20.0, "stepdown": 1.0, "stepover": 4.0, "radial_stock_to_leave": 0.0, "axial_stock_to_leave": 0.0,
                        "clearance_height": 35.0, "retract_height": 25.0, "ramp_angle": null, "lead_radius": 0.0});
    add_op(s, setup, json!({"kind": "three_axis", "strategy": "face", "passes": passes}))
}

#[test]
fn op50_becomes_op50_1_and_a_new_op50_2_starts_where_it_leaves_off() {
    let (mut s, first) = job("OP50");
    face(&mut s, &first);
    let after = run(&mut s, "cam.setup.create", json!({"name": "OP60", "stock": {"kind": "from_setup", "setup": first}}))["setup"]
        .as_str()
        .unwrap()
        .to_string();
    let was = setups(&s)[0].clone();
    let r = run(&mut s, "cam.setup.next_part", json!({"setup": first}));
    let second = r["setup"].as_str().unwrap().to_string();
    assert_eq!((&r["name"], &r["renamed"], &r["after"]), (&json!("OP50-2"), &json!("OP50-1"), &json!(first)));
    assert_eq!(names(&s), ["OP50-1", "OP50-2", "OP60"]);
    let (one, two, next) = (&setups(&s)[0], &setups(&s)[1], &setups(&s)[2]);
    // The first keeps all it had but its name.
    assert_eq!(*one, Setup { name: "OP50-1".into(), ..was });
    assert_eq!((&two.id, two.op_number, &two.machine, &two.wcs), (&second, Some(50), &one.machine, &one.wcs));
    assert_eq!((&two.part_bodies, &two.material_text), (&one.part_bodies, &one.material_text));
    assert!(two.operations.is_empty() && two.findings.is_empty());
    assert_eq!(two.stock, Stock::FromSetup { setup: first.clone(), cuts: Vec::new(), tenon: None });
    assert_eq!(two.zero_from, Some(vec![ZeroPick::Setup { setup: first.clone() }]));
    // What took its stock from OP50 takes it from the last part of OP50 now.
    assert_eq!((&next.id, &next.stock), (&after, &Stock::FromSetup { setup: second.clone(), cuts: Vec::new(), tenon: None }));
    // Asked of either part, the next one goes last.
    assert_eq!(run(&mut s, "cam.setup.next_part", json!({"setup": first}))["name"], json!("OP50-3"));
    assert_eq!(names(&s), ["OP50-1", "OP50-2", "OP50-3", "OP60"]);
    assert_eq!(setups(&s)[2].stock, Stock::FromSetup { setup: second, cuts: Vec::new(), tenon: None });
    // One undo step each.
    run(&mut s, "edit.undo", json!({}));
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(names(&s), ["OP50", "OP60"]);
    assert_eq!(setups(&s)[1].stock, Stock::FromSetup { setup: first.clone(), cuts: Vec::new(), tenon: None });
    assert!(s.execute("cam.setup.next_part", &json!({"setup": "gone"})).is_err());
}

#[test]
fn the_second_part_follows_the_zero_of_the_first_and_changes_nothing_in_it() {
    let (mut s, first) = job("OP50");
    let second = run(&mut s, "cam.setup.next_part", json!({"setup": first}))["setup"].as_str().unwrap().to_string();
    let mut origin = setups(&s)[0].wcs.origin;
    origin[0] += 5.0;
    run(&mut s, "cam.setup.update", json!({"setup": first, "wcs": {"origin": origin}}));
    assert_eq!((setups(&s)[0].wcs.origin, setups(&s)[1].wcs.origin), (origin, origin));
    let one = setups(&s)[0].clone();
    run(&mut s, "cam.setup.update", json!({"setup": second, "material_text": "17-4", "wcs": {"offset": {"kind": "standard", "number": 56}}}));
    assert_eq!(setups(&s)[0], one);
}

#[test]
fn a_part_is_named_after_its_op_whatever_else_the_name_says() {
    let of = |names: &[(&str, Option<u32>)], at: usize| {
        let (s, _) = plate();
        let made: Vec<Setup> = names
            .iter()
            .enumerate()
            .map(|(i, (name, op))| Setup { id: format!("s{i}"), name: (*name).into(), op_number: *op, ..setups(&s)[0].clone() })
            .collect();
        let x = split(&made, &[], &format!("s{at}")).unwrap();
        (x.last, x.renamed, x.name)
    };
    let to = |last: usize, renamed: Option<&str>, name: &str| (last, renamed.map(str::to_string), name.to_string());
    assert_eq!(of(&[("OP50 rough", None)], 0), to(0, Some("OP50-1 rough"), "OP50-2"));
    // The revision stays with the program it belongs to.
    assert_eq!(of(&[("1234-501.a_OP50B", None)], 0), to(0, Some("1234-501.a_OP50-1B"), "1234-501.a_OP50-2"));
    assert_eq!(of(&[("OP50-1", None), ("OP60", None)], 0), to(0, None, "OP50-2"));
    // The op number only in its box.
    assert_eq!(of(&[("First side", Some(50))], 0), to(0, Some("OP50-1 First side"), "OP50-2"));
    // Another piece's OP50 is another op.
    assert_eq!(of(&[("1234-501.a_OP50-1A", None), ("1234-501.b_OP50-1A", None)], 0), to(0, None, "1234-501.a_OP50-2"));
    // Two that would post as the same -1: the last one is the second part already.
    assert_eq!(of(&[("OP50 rough", None), ("OP50 finish", None)], 0), to(1, Some("OP50-2 finish"), "OP50-3"));
    // The probe program.
    assert_eq!(of(&[("OP50-0", None)], 0), to(0, None, "OP50-1"));
    // An ending the shop's standard can't read stays as typed.
    assert_eq!(of(&[("OP50-1AX2", None)], 0), to(0, None, "OP50-2"));
    assert_eq!(of(&[("Side 1", None)], 0), to(0, None, "Side 1 part 2"));
    assert_eq!(of(&[("Side 1", None), ("Side 1 part 2", None)], 0), to(1, None, "Side 1 part 3"));
}

/// OP50 posts a second program of its own as OP50-2: the next part is OP50-3.
#[test]
fn a_new_part_never_takes_the_number_of_a_copied_program() {
    let (mut s, first) = job("OP50");
    face(&mut s, &first);
    let own = run(&mut s, "cam.program.create", json!({"setup": first}))["program"].as_str().unwrap().to_string();
    run(&mut s, "cam.program.copy", json!({"program": own}));
    let r = run(&mut s, "cam.setup.next_part", json!({"setup": first}));
    assert_eq!((&r["name"], &r["renamed"]), (&json!("OP50-3"), &json!("OP50-1")));
}

/// Where the vise's bodies stand in the design's own coordinates, by name.
fn vise_at(s: &Session, setup: &str, dir: &std::path::Path) -> Vec<(String, [f64; 3], [f64; 3])> {
    let x = s.doc.manufacture.setup(setup).unwrap();
    let around = crate::cmd::manufacture_toolpath::fixture_stock_box(s, x);
    let solids = crate::cmd::manufacture_fixture_solids::fixture_solids(x, Some(dir), around, &|| false).unwrap();
    assert!(solids.unchecked.is_empty() && !solids.solids.is_empty(), "{:?}", solids.unchecked);
    let at = |v: solidcraft_math::Vec3| [v.x, v.y, v.z].map(|c| (c * 1e6).round() / 1e6);
    solids
        .solids
        .iter()
        .map(|x| {
            let b = x.solid.exact_bounds().unwrap();
            (x.body.clone(), at(b.min), at(b.max))
        })
        .collect()
}

/// `job("OP50")` held in the test vise, on a dovetail `tenon` when given.
fn held(dir: &std::path::Path, tenon: Option<Tenon>) -> (Session, String) {
    use crate::cmd::manufacture_fixture_solids::tests::{plain, vise, write_vise};
    let (mut s, first) = job("OP50");
    let def = vise(&write_vise(dir));
    let x = manufacture(&mut s).setup_mut(&first).unwrap();
    x.workholding = vec![FixtureUse {
        id: String::new(),
        def,
        config: plain(),
        at: None,
        offset: None,
        idle: false,
        group: None,
        joined: None,
        piece: None,
        jaws: None,
    }];
    let Stock::Box { tenon: t, .. } = &mut x.stock else { panic!("{:?}", x.stock) };
    *t = tenon;
    (s, first)
}

#[test]
fn the_second_part_stands_in_the_vise_where_the_first_did() {
    let dir = crate::cmd::manufacture_fixture_solids::tests::folder();
    let tenon = Tenon { width: 25.0, height: 2.0, angle: 0.35, along: StockAxis::X };
    let mut stood = Vec::new();
    for t in [None, Some(tenon)] {
        let (mut s, first) = held(dir.path(), t);
        // A pass over the top: the vise doesn't move for what part 1 cuts.
        face(&mut s, &first);
        let second = run(&mut s, "cam.setup.next_part", json!({"setup": first}))["setup"].as_str().unwrap().to_string();
        let one = vise_at(&s, &first, dir.path());
        assert_eq!(vise_at(&s, &second, dir.path()), one, "tenon {t:?}");
        assert_eq!(s.doc.manufacture.setup(&second).unwrap().stock.tenon().copied(), t);
        stood.push(one);
    }
    assert_ne!(stood[0], stood[1], "the jaws close on the tenon, not on the block");
}

#[test]
fn the_second_part_keeps_its_tenon_until_it_is_turned_over() {
    let dir = crate::cmd::manufacture_fixture_solids::tests::folder();
    let tenon = Tenon { width: 25.0, height: 2.0, angle: 0.35, along: StockAxis::X };
    let (mut s, first) = held(dir.path(), Some(tenon));
    let second = run(&mut s, "cam.setup.next_part", json!({"setup": first}))["setup"].as_str().unwrap().to_string();
    let third = run(&mut s, "cam.setup.next_part", json!({"setup": first}))["setup"].as_str().unwrap().to_string();
    let has = |s: &Session, id: &str| s.doc.manufacture.setup(id).unwrap().stock.tenon().copied();
    assert_eq!((has(&s, &second), has(&s, &third)), (Some(tenon), Some(tenon)));
    // The setup form gives the stock without it, as every caller does.
    run(&mut s, "cam.setup.update", json!({"setup": second, "name": "OP50-2 finish", "stock": {"kind": "from_setup", "setup": first}}));
    assert_eq!(has(&s, &second), Some(tenon));
    // Another tenon under the first part is another tenon under all of them.
    let mut stock = serde_json::to_value(&s.doc.manufacture.setup(&first).unwrap().stock).unwrap();
    stock["tenon"]["width"] = json!(20.0);
    run(&mut s, "cam.setup.update", json!({"setup": first, "stock": stock}));
    let narrow = Some(Tenon { width: 20.0, ..tenon });
    assert_eq!((has(&s, &first), has(&s, &second), has(&s, &third)), (narrow, narrow, narrow));
    // Turned over, the part stands on its other side; what follows it that way up has none either.
    run(&mut s, "cam.setup.update", json!({"setup": second, "wcs": {"z_axis": [0, 0, -1]}}));
    assert_eq!((has(&s, &second), has(&s, &third)), (None, None));
    // One that never had a tenon isn't given one.
    let other = run(&mut s, "cam.setup.create", json!({"name": "OP60", "stock": {"kind": "from_setup", "setup": first}}))["setup"]
        .as_str()
        .unwrap()
        .to_string();
    run(&mut s, "cam.setup.update", json!({"setup": other, "name": "OP70"}));
    assert_eq!(has(&s, &other), None);
}

fn passes(top: f64, bottom: f64) -> Value {
    json!({"top": top, "bottom": bottom, "stepdown": 30.0, "stepover": 4.0, "radial_stock_to_leave": 0.0, "axial_stock_to_leave": 0.0,
           "clearance_height": 35.0, "retract_height": 25.0, "ramp_angle": null, "lead_radius": 0.0})
}

/// The setup's findings with those worked out for Post and the sheet.
fn said(s: &Session, setup: &str) -> Vec<SetupFinding> {
    crate::cmd::manufacture_stock_holding::with_heights(s, s.doc.manufacture.setup(setup).unwrap().clone()).findings
}

#[test]
fn a_dovetail_the_first_part_mills_into_is_said_in_the_second() {
    let dir = crate::cmd::manufacture_fixture_solids::tests::folder();
    let tenon = Tenon { width: 25.0, height: 2.0, angle: 0.35, along: StockAxis::X };
    let cut_into = |bottom: f64| {
        let (mut s, first) = held(dir.path(), Some(tenon));
        manufacture(&mut s).setup_mut(&first).unwrap().fixture_avoid = Some(FixtureAvoid { radial: 0.0, axial: 0.0 });
        let op = add_op(&mut s, &first, json!({"kind": "three_axis", "strategy": "face", "passes": passes(21.0, bottom)}));
        run(&mut s, "cam.operation.generate", json!({"operation": op}));
        let second = run(&mut s, "cam.setup.next_part", json!({"setup": first}))["setup"].as_str().unwrap().to_string();
        let found = said(&s, &second);
        assert!(!said(&s, &first).iter().any(|f| matches!(f, SetupFinding::TenonCut { .. })), "only what comes after");
        found.iter().any(|f| *f == SetupFinding::TenonCut { fixture: "vise".into() } && f.is_red())
    };
    // The dovetail is the lowest 2 mm: down to its root, then half way into it.
    assert_eq!((cut_into(20.0), cut_into(2.0), cut_into(1.0)), (false, false, true));
}

#[test]
fn a_held_side_the_first_part_cuts_leaves_the_vise_where_it_was() {
    let dir = crate::cmd::manufacture_fixture_solids::tests::folder();
    let (mut s, first) = held(dir.path(), None);
    manufacture(&mut s).setup_mut(&first).unwrap().fixture_avoid = Some(FixtureAvoid { radial: 0.0, axial: 0.0 });
    let edges: Vec<String> = {
        let st = s.world_state().unwrap();
        let b = st.body("Part").unwrap();
        let names = solidcraft_doc::naming::edge_names(b);
        let bottom = b.body.edge_faces_and_points().into_iter().enumerate().filter(|(_, (_, p))| p.len() == 2 && p.iter().all(|p| p.z.abs() < 1e-9));
        bottom.map(|(i, _)| crate::cmd::manufacture_toolpath::format_geometry_ref("Part", &names[i])).collect()
    };
    assert_eq!(edges.len(), 4);
    let sides = json!({"kind": "three_axis", "strategy": "contour2d", "edges": edges, "side": "outside", "passes": passes(21.0, 0.0)});
    let op = add_op(&mut s, &first, sides);
    run(&mut s, "cam.operation.generate", json!({"operation": op}));
    let second = run(&mut s, "cam.setup.next_part", json!({"setup": first}))["setup"].as_str().unwrap().to_string();
    assert_eq!(vise_at(&s, &second, dir.path()), vise_at(&s, &first, dir.path()));
    let narrower = |id: &str| said(&s, id).iter().any(|f| matches!(f, SetupFinding::JawsNotOnStockLeft { .. }));
    assert_eq!((narrower(&first), narrower(&second)), (false, true), "the jaws are open wider than what is left");
}

#[test]
fn finished_toolpaths_stay_through_the_split() {
    use crate::cmd::manufacture_toolpath::setup_toolpaths_key;
    let (mut s, first) = job("OP50");
    let op = face(&mut s, &first);
    run(&mut s, "cam.operation.generate", json!({"operation": op}));
    let made = setup_toolpaths_key(&s, &first).unwrap();
    run(&mut s, "cam.setup.next_part", json!({"setup": first}));
    assert_eq!((names(&s)[0], setup_toolpaths_key(&s, &first)), ("OP50-1", Some(made)));
}

#[test]
fn a_new_name_keeps_the_toolpaths_and_the_stock_the_next_op_starts_from() {
    use crate::cmd::{manufacture_stock_view::stock_toolpaths, manufacture_toolpath::setup_toolpaths_key};
    let (mut s, first) = job("OP50");
    let op = face(&mut s, &first);
    let after = run(&mut s, "cam.setup.create", json!({"name": "OP60", "stock": {"kind": "from_setup", "setup": first}}))["setup"]
        .as_str()
        .unwrap()
        .to_string();
    let next = face(&mut s, &after);
    for o in [&op, &next] {
        run(&mut s, "cam.operation.generate", json!({"operation": o}));
    }
    let now = |s: &Session| (setup_toolpaths_key(s, &first), setup_toolpaths_key(s, &after), stock_toolpaths(s, &next));
    let made = now(&s);
    assert!(made.0.is_some() && made.1.is_some() && !made.2.missing);
    for (setup, name) in [(&first, "OP50 rough"), (&after, "OP60 finish")] {
        run(&mut s, "cam.setup.update", json!({"setup": setup, "name": name}));
        assert!(now(&s) == made, "{name}");
    }
}

/// The line that a piece came over without its change by hand says the first part's name: the
/// second part's toolpaths don't follow it, nor does the stock already simulated for them.
#[test]
fn a_new_name_in_the_line_about_a_piece_keeps_the_second_parts_toolpaths_and_stock() {
    use crate::cmd::manufacture_toolpath::{setup_toolpaths_key, stock_left};
    let (mut s, first) = job("OP50");
    let op = face(&mut s, &first);
    let second = run(&mut s, "cam.setup.next_part", json!({"setup": first}))["setup"].as_str().unwrap().to_string();
    let next = face(&mut s, &second);
    let line = |from: &str| SetupFinding::PieceNotCopied { fixture: "p".into(), jaws: false, from: from.into(), component: None };
    std::sync::Arc::make_mut(&mut s.doc_mut().manufacture).setups[1].findings.push(line("OP50-1"));
    for o in [&op, &next] {
        run(&mut s, "cam.operation.generate", json!({"operation": o}));
    }
    for setup in [&first, &second] {
        run(&mut s, "cam.simulate", json!({"setup": setup}));
    }
    let cut = |s: &Session| stock_left(s, &setups(s)[1]).map(|l| l.cut);
    let made = setup_toolpaths_key(&s, &second);
    assert!(made.is_some() && cut(&s) == Some(true), "{:?}", cut(&s));
    run(&mut s, "cam.setup.update", json!({"setup": first, "name": "OP50-1 rough"}));
    assert_eq!(setups(&s)[1].findings, [line("OP50-1 rough")]);
    assert_eq!((setup_toolpaths_key(&s, &second), cut(&s)), (made, Some(true)));
}

#[test]
fn the_view_draws_the_dovetail_under_the_second_part_as_under_the_first() {
    let dir = crate::cmd::manufacture_fixture_solids::tests::folder();
    let (mut s, first) = held(dir.path(), Some(Tenon { width: 25.0, height: 2.0, angle: 0.35, along: StockAxis::X }));
    let second = run(&mut s, "cam.setup.next_part", json!({"setup": first}))["setup"].as_str().unwrap().to_string();
    let drawn = |p: Value| crate::cmd::manufacture_pick::preview(&s, &p).unwrap().stock_edges;
    let edges = drawn(json!({"setup": first}));
    assert!(edges.len() > 12, "the block and the dovetail: {}", edges.len());
    assert_eq!(drawn(json!({"setup": second})), edges);
    // As the setup form asks for it, which never says the dovetail.
    assert_eq!(drawn(json!({"setup": second, "stock": {"kind": "from_setup", "setup": first}})), edges);
}

#[test]
fn a_design_from_before_there_was_a_tenon_on_it_reads_and_saves_the_same() {
    let older = json!({"kind": "from_setup", "setup": "setup-1"});
    let stock: Stock = serde_json::from_value(older.clone()).unwrap();
    assert_eq!(stock, Stock::FromSetup { setup: "setup-1".into(), cuts: Vec::new(), tenon: None });
    let mut saved = serde_json::to_value(&stock).unwrap();
    assert_eq!(saved.as_object_mut().unwrap().remove("tenon"), None);
}
