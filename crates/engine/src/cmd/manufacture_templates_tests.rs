//! Setup templates: a saved setup's choices make the same setup on another part, a missing
//! fixture or machine is a finding with the setup still made, unknown fields survive, and hostile
//! names never reach a path.

use serde_json::Value;
use solidcraft_derive::json;
use solidcraft_doc::manufacture::model::{FixtureDef, FixtureKind, FixturePart, Frame, ModelRef, PartRole, Seat, Slide};

use super::template_id;
use crate::Session;

fn run(s: &mut Session, id: &str, params: Value) -> Value {
    s.execute(id, &params).unwrap_or_else(|e| panic!("{id} {params}: {e}"))
}

fn refused(s: &mut Session, id: &str, params: Value) -> String {
    match s.execute(id, &params) {
        Ok(v) => panic!("{id} {params} should be refused, gave {v}"),
        Err(e) => e.to_string(),
    }
}

fn folder() -> tempfile::TempDir {
    tempfile::Builder::new().prefix("solidcraft-templates-").tempdir_in(solidcraft_io::vfs::temp_dir()).unwrap_or_else(|e| panic!("{e}"))
}

fn path(dir: &tempfile::TempDir) -> String {
    dir.path().to_string_lossy().into_owned()
}

/// A vise: jaw floor 50 mm up, jaws 40 mm high, opening along +Y up to 200 mm.
fn vise() -> FixtureDef {
    FixtureDef {
        proshop: None,
        id: "vise".into(),
        name: "6 in vise".into(),
        kind: FixtureKind::Vise,
        source: "test".into(),
        model: ModelRef { path: "vise.step".into(), sha256: String::new() },
        parts: vec![
            FixturePart { name: "body".into(), bodies: vec!["Body".into()], role: PartRole::Base },
            FixturePart { name: "fixed".into(), bodies: vec!["Fixed".into()], role: PartRole::FixedJaw },
            FixturePart { name: "moving".into(), bodies: vec!["Moving".into()], role: PartRole::MovingJaw },
        ],
        slide: Some(Slide { axis: [0.0, 1.0, 0.0], model_opening: 50.0, open_max: 200.0, centering: false }),
        jaw_sets: vec![],
        seat: Some(Seat {
            frame: Frame { origin: [0.0, 0.0, 50.0], x_axis: [1.0, 0.0, 0.0], z_axis: [0.0, 0.0, 1.0] },
            jaw_height: 40.0,
            jaw_width: None,
        }),
        mounts: vec![],
        stations: vec![],
        min_grip: Some(5.0),
        dovetail: None,
        configs: vec![],
        datums: vec![],
        nickname: None,
    }
}

/// A library folder holding the vise.
fn library() -> tempfile::TempDir {
    let dir = folder();
    std::fs::write(dir.path().join("vise.step"), b"vise model").unwrap();
    let mut s = Session::default();
    run(&mut s, "cam.fixtures.add", json!({"folder": path(&dir), "fixture": serde_json::to_value(vise()).unwrap()}));
    dir
}

fn with_part(length: f64) -> Session {
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": length, "width": 30, "height": 20, "body_name": "Part"}));
    s
}

/// The vise as the library has it, closed on the stock and turned a quarter.
fn vise_use(dir: &tempfile::TempDir) -> Value {
    let mut s = Session::default();
    let def = run(&mut s, "cam.fixtures.library", json!({"folder": path(dir)}))["fixtures"][0].clone();
    json!({"def": def, "config": {"turn": "r90"}})
}

/// A setup sized around the part, turned onto its side with X along the design's -Y, in G55, in
/// the vise.
fn setup_params(dir: &tempfile::TempDir) -> Value {
    json!({
        "wcs": {"z_axis": [0, -1, 0], "x_axis": [1, 0, 0], "offset": {"kind": "standard", "number": 55}},
        "stock_around": {"side": 2, "top": 1, "bottom": 3, "round_to": 5},
        "workholding": [vise_use(dir)],
    })
}

fn only_setup(s: &Session) -> &solidcraft_doc::manufacture::model::Setup {
    &s.doc.manufacture.setups[0]
}

#[test]
fn a_saved_template_makes_the_same_setup_on_another_part() {
    let dir = library();
    let mut a = with_part(40.0);
    let made = run(&mut a, "cam.setup.create", setup_params(&dir))["setup"].as_str().unwrap().to_string();
    let saved = run(&mut a, "cam.setup.save_template", json!({"folder": path(&dir), "setup": made, "name": "UMC-500 A: Vise, G55"}));
    assert_eq!(saved, json!({"template": "umc-500-a-vise-g55", "replaced": false, "left_out": ["zero"]}));
    assert!(dir.path().join("templates/umc-500-a-vise-g55.json").is_file());
    // Another part: the template and the same choices typed into the form make the same setup.
    let mut b = with_part(70.0);
    let from = run(&mut b, "cam.setup.from_template", json!({"folder": path(&dir), "template": "umc-500-a-vise-g55"}));
    assert_eq!(from["findings"], json!([]));
    let mut c = with_part(70.0);
    run(&mut c, "cam.setup.create", setup_params(&dir));
    let (b, c) = (only_setup(&b), only_setup(&c));
    assert_eq!(b.stock, c.stock);
    assert_eq!(b.stock_rule, c.stock_rule);
    assert_eq!(b.wcs, c.wcs);
    assert_eq!(b.workholding, c.workholding);
    // The list shows it with its fixture.
    let mut s = Session::default();
    let listed = run(&mut s, "cam.setup.templates", json!({"folder": path(&dir)}));
    assert_eq!(listed["templates"][0]["name"], "UMC-500 A: Vise, G55");
    assert_eq!(listed["templates"][0]["fixtures"], json!(["vise"]));
    // The form's fill: the create parameters and the setup's choices, nothing made.
    let fill = run(&mut s, "cam.setup.template_params", json!({"folder": path(&dir), "template": "UMC-500-A-VISE-G55"}));
    assert_eq!(fill["params"]["stock_around"]["side"], 2.0);
    assert_eq!(fill["preview"]["workholding"][0]["def"]["id"], "vise");
    assert_eq!(fill["preview"]["stock_rule"]["kind"], "relative_box");
    assert!(s.doc.manufacture.setups.is_empty());
}

#[test]
fn what_the_job_types_wins_over_the_template() {
    let dir = library();
    let mut a = with_part(40.0);
    let made = run(&mut a, "cam.setup.create", setup_params(&dir))["setup"].as_str().unwrap().to_string();
    run(&mut a, "cam.setup.save_template", json!({"folder": path(&dir), "setup": made, "name": "A"}));
    let mut b = with_part(40.0);
    let over = json!({"name": "OP20", "wcs": {"offset": {"kind": "standard", "number": 56}}, "stock_fixed": {"size": [80, 40, 30]}});
    run(&mut b, "cam.setup.from_template", json!({"folder": path(&dir), "template": "a", "setup": over}));
    let s = only_setup(&b);
    assert_eq!(s.name, "OP20");
    // The offset typed for the job, the template's axes kept.
    assert_eq!(serde_json::to_value(s.wcs.offset).unwrap(), json!({"kind": "standard", "number": 56}));
    assert_eq!(s.wcs.z_axis, [0.0, -1.0, 0.0]);
    // The stock typed replaces the template's rule.
    assert_eq!(s.stock_rule, None);
}

/// A stock of fixed sizes that stands off the middle of the part stands as far off it on another
/// part, whatever the part's size and place; one on the middle says nothing of it.
#[test]
fn a_fixed_stock_off_center_is_kept_by_its_template() {
    let dir = folder();
    let mut a = with_part(40.0);
    let fixed = json!({"stock_fixed": {"size": [100.0, 60.0, 30.0], "off_center": [6.0, -4.0], "top": 1.5}});
    let made = run(&mut a, "cam.setup.create", fixed)["setup"].as_str().unwrap().to_string();
    run(&mut a, "cam.setup.save_template", json!({"folder": path(&dir), "setup": made, "name": "Off"}));
    let level = run(&mut a, "cam.setup.create", json!({"stock_fixed": {"size": [100.0, 60.0, 30.0]}}))["setup"].as_str().unwrap().to_string();
    run(&mut a, "cam.setup.save_template", json!({"folder": path(&dir), "setup": level, "name": "Middle"}));
    assert!(!std::fs::read_to_string(dir.path().join("templates/middle.json")).unwrap().contains("off_center"));
    // A part that can't be measured: the stock goes on the middle, and that is said.
    let setup = &mut std::sync::Arc::make_mut(&mut a.doc_mut().manufacture).setups[0];
    setup.part_bodies = vec!["Gone".into()];
    let said = run(&mut a, "cam.setup.save_template", json!({"folder": path(&dir), "setup": made, "name": "Unmeasured"}));
    assert!(said["left_out"].as_array().unwrap().contains(&json!("stock_place")), "{said}");
    let mut b = with_part(70.0);
    run(&mut b, "cam.setup.from_template", json!({"folder": path(&dir), "template": "off"}));
    let mut c = with_part(70.0);
    run(&mut c, "cam.setup.create", json!({"stock_fixed": {"size": [100.0, 60.0, 30.0], "off_center": [6.0, -4.0], "top": 1.5}}));
    assert_eq!(only_setup(&b).stock, only_setup(&c).stock);
}

#[test]
fn a_missing_fixture_or_machine_is_a_finding_and_the_setup_is_still_made() {
    let dir = library();
    std::fs::create_dir_all(dir.path().join("templates")).unwrap();
    let template = json!({
        "id": "umc-750-a", "name": "UMC-750 A", "machine": "umc-750",
        "workholding": [
            {"fixture": "riser-4816", "config": {}},
            {"fixture": "vise", "config": {"on": {"fixture": "riser-4816", "station": 1}}},
        ],
    });
    std::fs::write(dir.path().join("templates/umc-750-a.json"), template.to_string()).unwrap();
    let mut s = with_part(40.0);
    let made = run(&mut s, "cam.setup.from_template", json!({"folder": path(&dir), "template": "umc-750-a"}));
    let findings: Vec<&str> = made["findings"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
    assert_eq!(findings.len(), 3, "{made}");
    assert!(findings[0].contains("umc-750"), "{made}");
    assert!(findings[1].contains("riser-4816"), "{made}");
    assert!(findings[2].contains("stands on"), "{made}");
    assert_eq!(s.doc.manufacture.setups.len(), 1);
    assert!(only_setup(&s).workholding.is_empty());
    // The template's machine is not known: no machine is guessed.
    assert_eq!(only_setup(&s).machine, None);
    // Not the program's own either, once it has one.
    let mut other = with_part(40.0);
    run(&mut other, "cam.setup.create", json!({"machine": "haas-umc-750"}));
    run(&mut other, "cam.setup.from_template", json!({"folder": path(&dir), "template": "umc-750-a"}));
    let on: Vec<_> = other.doc.manufacture.setups.iter().map(|x| x.machine.as_deref()).collect();
    assert_eq!(on, [Some("haas-umc-750"), None]);
    // Both fixtures left out stay on the setup, for its sheet and simulation.
    use solidcraft_doc::manufacture::model::SetupFinding;
    assert_eq!(
        only_setup(&s).findings,
        vec![SetupFinding::FixtureMissing { fixture: "riser-4816".into() }, SetupFinding::FixtureMissing { fixture: "vise".into() }]
    );
}

#[test]
fn a_machines_default_template_comes_first() {
    let dir = folder();
    std::fs::create_dir_all(dir.path().join("templates")).unwrap();
    for (id, name, machine, default) in
        [("b", "B", "umc-500", false), ("c", "C", "umc-500", true), ("a", "A", "umc-500", false), ("z", "Z", "vf-2ss", false)]
    {
        let t = json!({"id": id, "name": name, "machine": machine, "default": default});
        std::fs::write(dir.path().join(format!("templates/{id}.json")), t.to_string()).unwrap();
    }
    std::fs::write(dir.path().join("templates/broken.json"), "{ not json").unwrap();
    let mut s = Session::default();
    let listed = run(&mut s, "cam.setup.templates", json!({"folder": path(&dir), "machine": "umc-500"}));
    let ids: Vec<&str> = listed["templates"].as_array().unwrap().iter().filter_map(|t| t["id"].as_str()).collect();
    assert_eq!(ids, ["c", "a", "b"]);
    // An unreadable file is listed as a problem; the rest are still read.
    assert_eq!(listed["problems"][0]["file"], "broken.json");
}

#[test]
fn saving_keeps_what_a_newer_build_wrote_and_ids_are_one_file_whatever_their_case() {
    let dir = library();
    std::fs::create_dir_all(dir.path().join("templates")).unwrap();
    let newer = json!({"id": "UMC-A", "name": "Old", "probe_cycle": {"kind": "boss"}, "operations": [{"kind": "probe"}]});
    std::fs::write(dir.path().join("templates/UMC-A.json"), newer.to_string()).unwrap();
    let mut s = with_part(40.0);
    let made = run(&mut s, "cam.setup.create", setup_params(&dir))["setup"].as_str().unwrap().to_string();
    let e = refused(&mut s, "cam.setup.save_template", json!({"folder": path(&dir), "setup": made, "name": "New", "id": "umc-a"}));
    assert!(e.contains("Replace"), "{e}");
    let saved = run(&mut s, "cam.setup.save_template", json!({"folder": path(&dir), "setup": made, "name": "New", "id": "umc-a", "replace": true}));
    assert_eq!(saved["replaced"], true);
    let files: Vec<String> =
        std::fs::read_dir(dir.path().join("templates")).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    assert_eq!(files, ["umc-a.json"]);
    let text = std::fs::read_to_string(dir.path().join("templates/umc-a.json")).unwrap();
    let back: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(back["name"], "New");
    assert_eq!(back["probe_cycle"]["kind"], "boss");
    assert_eq!(back["operations"][0]["kind"], "probe");
}

#[test]
fn hostile_template_calls_never_reach_a_path() {
    assert_eq!(template_id("../../etc/passwd").as_deref(), Some("etc-passwd"));
    assert_eq!(template_id("C:\\Windows").as_deref(), Some("c-windows"));
    assert_eq!(template_id("  ...  "), None);
    assert_eq!(template_id(&"x".repeat(81)), None);
    let dir = library();
    let mut s = with_part(40.0);
    let made = run(&mut s, "cam.setup.create", json!({}))["setup"].as_str().unwrap().to_string();
    assert!(refused(&mut s, "cam.setup.save_template", json!({"folder": path(&dir), "setup": made, "name": "", "id": "a"})).contains("name"));
    assert!(refused(&mut s, "cam.setup.save_template", json!({"folder": path(&dir), "setup": made, "name": "x", "id": "/"})).contains("id"));
    assert!(refused(&mut s, "cam.setup.save_template", json!({"folder": path(&dir), "setup": "nope", "name": "x"})).contains("nope"));
    assert!(refused(&mut s, "cam.setup.templates", json!({"folder": "/no/such/folder"})).contains("not a folder"));
    assert!(refused(&mut s, "cam.setup.from_template", json!({"folder": path(&dir), "template": "../x"})).contains("no template"));
    assert!(refused(&mut s, "cam.setup.from_template", json!({"folder": path(&dir), "template": "x", "setup": 3})).contains("no template"));
    // Saving never writes outside the templates folder.
    run(&mut s, "cam.setup.save_template", json!({"folder": path(&dir), "setup": made, "name": "../../escape"}));
    assert!(dir.path().join("templates/escape.json").is_file());
}

#[test]
fn a_fixture_named_twice_in_a_template_is_made_once_and_stays_a_finding() {
    use solidcraft_doc::manufacture::model::SetupFinding;
    let dir = library();
    std::fs::create_dir_all(dir.path().join("templates")).unwrap();
    let template = json!({
        "id": "vf-2ss-a", "name": "VF-2SS A",
        "workholding": [{"fixture": "vise", "config": {}}, {"fixture": "vise", "config": {}}],
    });
    std::fs::write(dir.path().join("templates/vf-2ss-a.json"), template.to_string()).unwrap();
    let mut s = with_part(40.0);
    let made = run(&mut s, "cam.setup.from_template", json!({"folder": path(&dir), "template": "vf-2ss-a"}));
    assert!(made["findings"].to_string().contains("twice"), "{made}");
    assert_eq!(only_setup(&s).workholding.len(), 1);
    assert_eq!(only_setup(&s).findings, vec![SetupFinding::FixtureTwiceInTemplate { fixture: "vise".into() }]);
}

/// Three vises on a VF-2SS table, one per work offset (George, 2026-12-07): the setup runs in the
/// offset of the vise holding the stock, follows it when another vise takes the stock, keeps a
/// typed offset otherwise (said, not red), and a template keeps each vise's offset.
#[test]
fn three_vises_carry_g54_g55_g56_and_the_setup_runs_in_the_holding_ones() {
    use solidcraft_doc::manufacture::model::{SetupFinding, WorkOffset};
    let dir = library();
    let mut s = with_part(40.0);
    let g = |number: u8| json!({"kind": "standard", "number": number});
    let vise_at = |id: &str, number: u8, x: Option<f64>| {
        let mut u = vise_use(&dir);
        u["id"] = json!(id);
        u["offset"] = g(number);
        if let Some(x) = x {
            u["at"] = json!({"origin": [x, 0, -100], "x_axis": [1, 0, 0], "z_axis": [0, 0, 1]});
        }
        u
    };
    let three = |holder: usize| {
        (0..3usize)
            .map(|k| {
                let id = if k == 0 { "vise".to_string() } else { format!("vise-{}", k + 1) };
                let number = 54 + u8::try_from(k).unwrap();
                vise_at(&id, number, (k != holder).then_some(250.0 * f64::from(u8::try_from(k).unwrap())))
            })
            .collect::<Vec<_>>()
    };
    // Made in the middle vise, with G54 typed: it runs in G55, and the reply says so.
    let reply = run(
        &mut s,
        "cam.setup.create",
        json!({"stock_around": {"side": 2, "top": 1, "bottom": 3}, "workholding": three(1), "wcs": {"offset": g(54)}}),
    );
    assert_eq!(reply["offset_changed"], "work offset changed from G54 to G55: vise-2 holds the stock");
    let made = reply["setup"].as_str().unwrap().to_string();
    let n = |number| WorkOffset::Standard { number };
    assert_eq!(only_setup(&s).wcs.offset, n(55));
    assert!(only_setup(&s).offset_findings().is_empty());
    // The stock moved into the first vise: G54, said.
    let reply = run(&mut s, "cam.setup.update", json!({"setup": made, "workholding": three(0)}));
    assert_eq!(only_setup(&s).wcs.offset, n(54));
    assert_eq!(reply["offset_changed"], "work offset changed from G55 to G54: vise holds the stock");
    // A typed offset stays, and is said in red against the holding vise's.
    let reply = run(&mut s, "cam.setup.update", json!({"setup": made, "wcs": {"offset": g(57)}}));
    assert!(reply.get("offset_changed").is_none(), "{reply}");
    assert_eq!(only_setup(&s).wcs.offset, n(57));
    let said = only_setup(&s).offset_findings();
    assert_eq!(said, vec![SetupFinding::OffsetDiffersFromFixture { fixture: "vise".into(), fixture_offset: n(54), setup_offset: n(57) }]);
    assert!(said[0].is_red());
    // The same workholding sent again (the form's save) leaves the typed offset alone.
    run(&mut s, "cam.setup.update", json!({"setup": made, "name": "OP 50", "workholding": three(0)}));
    assert_eq!(only_setup(&s).wcs.offset, n(57));
    // Two vises in one offset are refused.
    let mut twice = three(1);
    twice[2]["offset"] = g(55);
    assert!(refused(&mut s, "cam.setup.update", json!({"setup": made, "workholding": twice})).contains("same work offset"));
    // A template keeps each vise's offset, and the setup it makes runs in the holder's.
    run(&mut s, "cam.setup.update", json!({"setup": made, "workholding": three(2), "run_on": ["vise", "vise-2"], "run_order": "by_part"}));
    run(&mut s, "cam.setup.save_template", json!({"folder": path(&dir), "setup": made, "name": "VF-2SS three vises"}));
    let mut b = with_part(70.0);
    let from = run(&mut b, "cam.setup.from_template", json!({"folder": path(&dir), "template": "vf-2ss-three-vises"}));
    assert_eq!(from["findings"], json!([]));
    // The template file keeps each vise's offset (a round trip on disk).
    let file: Value = serde_json::from_str(&std::fs::read_to_string(dir.path().join("templates/vf-2ss-three-vises.json")).unwrap()).unwrap();
    let kept: Vec<&Value> = file["workholding"].as_array().unwrap().iter().map(|w| &w["offset"]).collect();
    assert_eq!(kept, [&g(54), &g(55), &g(56)]);
    let offsets: Vec<_> = only_setup(&b).workholding.iter().map(|u| u.offset).collect();
    assert_eq!(offsets, [Some(n(54)), Some(n(55)), Some(n(56))]);
    assert_eq!(only_setup(&b).wcs.offset, n(56));
    // And the vises the same part is cut in, in their order.
    assert_eq!(only_setup(&b).run_on, only_setup(&s).run_on);
    assert_eq!((only_setup(&b).run_on.len(), only_setup(&b).run_order), (2, solidcraft_doc::manufacture::model::RunOrder::ByPart));
}

/// Two different jaws are a jaw set only the holding vise's own copy has. The other vises the part
/// runs in get it too, and a template picks the two again from the library's vise.
#[test]
fn two_picked_jaws_go_on_every_vise_of_the_setup_and_into_its_template() {
    use solidcraft_cam_fixture::pair::{fit, picked};
    use solidcraft_doc::manufacture::model::{FixtureUse, JawGrip, JawSet};
    let dir = folder();
    std::fs::write(dir.path().join("vise.step"), b"vise model").unwrap();
    let set = |name: &str, up: f64| JawSet {
        name: name.into(),
        fixed_bodies: vec![format!("{name} A")],
        moving_bodies: vec![format!("{name} B")],
        seat: Some(Seat { frame: Frame { origin: [0.0, 0.0, up], ..Frame::IDENTITY }, jaw_height: 90.0 - up, jaw_width: None }),
        grips: JawGrip::Plain,
        model: None,
        frame: None,
        replaces: vec!["Fixed".into(), "Moving".into()],
        grip_inset: None,
        pair: None,
    };
    let def = FixtureDef { jaw_sets: vec![set("Tall", 60.0), set("Step", 70.0)], ..vise() };
    let mut s = with_part(40.0);
    run(&mut s, "cam.fixtures.add", json!({"folder": path(&dir), "fixture": def}));
    let mut two = run(&mut s, "cam.fixtures.library", json!({"folder": path(&dir)}))["fixtures"][0].clone();
    let one = two.clone();
    let mut with_two: FixtureDef = serde_json::from_value(two).unwrap();
    let name = fit(&mut with_two, Some("Tall"), None).unwrap().unwrap();
    two = json!(with_two);
    let at = json!({"origin": [250, 0, -100], "x_axis": [1, 0, 0], "z_axis": [0, 0, 1]});
    let uses = |def: &Value, jaws: &str| {
        json!([
            {"def": def, "config": {"jaw_set": jaws}, "offset": {"kind": "standard", "number": 54}},
            {"id": "vise-2", "def": one, "config": {}, "at": at, "offset": {"kind": "standard", "number": 55}},
        ])
    };
    let params = json!({"stock_around": {"side": 2, "top": 1, "bottom": 3}, "workholding": uses(&two, &name), "run_on": ["vise-2"]});
    let made = run(&mut s, "cam.setup.create", params)["setup"].as_str().unwrap().to_string();
    let runs = |s: &Session| only_setup(s).runs().len();
    let on = |u: &FixtureUse| picked(u).map(|p| p.map(|n| n.map(str::to_string)));
    let expected = Some([Some("Tall".to_string()), None]);
    let drawn = |s: &Session, id: &str| {
        let su = only_setup(s);
        let placed = solidcraft_cam_fixture::place(&su.workholding, &su.stock, None).unwrap();
        placed.bodies.into_iter().filter(|b| b.fixture == id).map(|b| b.body).collect::<Vec<_>>()
    };
    assert!(only_setup(&s).workholding.iter().all(|u| on(u) == expected), "{:?}", only_setup(&s).workholding);
    assert_eq!((runs(&s), drawn(&s, "vise-2")), (2, drawn(&s, "vise")));
    assert!(drawn(&s, "vise").contains(&"Tall A".to_string()) && drawn(&s, "vise").contains(&"Moving".to_string()));
    // The template names the two sides, not the set only the setup has.
    let save = json!({"folder": path(&dir), "setup": made, "name": "Two jaws"});
    run(&mut s, "cam.setup.save_template", save);
    let file = dir.path().join("templates/two-jaws.json");
    let mut saved: Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    let held = &saved["workholding"][0];
    assert_eq!((&held["jaws"], &held["config"]["jaw_set"]), (&json!({"fixed": "Tall"}), &Value::Null));
    let from = json!({"folder": path(&dir), "template": "two-jaws"});
    let mut b = with_part(70.0);
    assert_eq!(run(&mut b, "cam.setup.from_template", from.clone())["findings"], json!([]));
    assert!(only_setup(&b).workholding.iter().all(|u| on(u) == expected));
    // A jaw the library no longer has, picked with another or for both sides: said, and still made.
    saved["workholding"][0]["jaws"] = json!({"fixed": "Tall", "moving": "Gone"});
    saved["workholding"][1]["jaws"] = Value::Null;
    saved["workholding"][1]["config"]["jaw_set"] = json!("Gone");
    std::fs::write(&file, saved.to_string()).unwrap();
    let mut c = with_part(70.0);
    let said = run(&mut c, "cam.setup.from_template", from)["findings"].clone();
    assert_eq!(said.as_array().unwrap().iter().filter(|f| f.as_str().unwrap().contains("pick them again")).count(), 2, "{said}");
    assert!(only_setup(&c).workholding.iter().all(|u| on(u).is_none()));
    // A gripper step cut in the vise's own jaws goes the same way: the template says it, and cuts it again.
    let mut stepped: FixtureDef = serde_json::from_value(one.clone()).unwrap();
    let name = solidcraft_cam_fixture::pair::fit_step(&mut stepped).unwrap();
    run(&mut s, "cam.setup.update", json!({"setup": made, "workholding": uses(&json!(stepped), &name)}));
    let has_step = |u: &FixtureUse| {
        let set = u.config.jaw_set.as_ref().and_then(|n| u.def.jaw_sets.iter().find(|j| &j.name == n));
        set.is_some_and(|j| solidcraft_cam_fixture::pair::step_of(j).is_some())
    };
    assert!(only_setup(&s).workholding.iter().all(has_step), "{:?}", only_setup(&s).workholding);
    run(&mut s, "cam.setup.save_template", json!({"folder": path(&dir), "setup": made, "name": "Step"}));
    let mut d = with_part(70.0);
    assert_eq!(run(&mut d, "cam.setup.from_template", json!({"folder": path(&dir), "template": "step"}))["findings"], json!([]));
    assert!(only_setup(&d).workholding.iter().all(has_step), "{:?}", only_setup(&d).workholding);
    // Soft jaws of a size of their own: the sizes go along, and the vise's own jaws are read again.
    let mut soft: FixtureDef = serde_json::from_value(one.clone()).unwrap();
    let blank = |thickness| solidcraft_doc::manufacture::model::JawBlank { thickness, height: 50.0, width: 110.0, own: None };
    let name = solidcraft_cam_fixture::soft_blank::fit_blanks(&mut soft, &[blank(25.0), blank(30.0)]).unwrap();
    run(&mut s, "cam.setup.update", json!({"setup": made, "workholding": uses(&json!(soft), &name)}));
    let blanks = |s: &Session| -> Vec<_> {
        let set = |u: &FixtureUse| u.def.jaw_sets.iter().find(|j| Some(&j.name) == u.config.jaw_set.as_ref()).cloned();
        only_setup(s).workholding.iter().map(|u| set(u).and_then(|j| j.pair?.blank)).collect()
    };
    assert!(blanks(&s).iter().all(|b| b.as_ref().is_some_and(|b| b[1].thickness == 30.0)), "{:?}", blanks(&s));
    run(&mut s, "cam.setup.save_template", json!({"folder": path(&dir), "setup": made, "name": "Blanks"}));
    assert!(!std::fs::read_to_string(dir.path().join("templates/blanks.json")).unwrap().contains("takes"));
    let mut e = with_part(70.0);
    assert_eq!(run(&mut e, "cam.setup.from_template", json!({"folder": path(&dir), "template": "blanks"}))["findings"], json!([]));
    assert_eq!(blanks(&e), blanks(&s));
    // One set on both sides again: no pick of two is left on either.
    run(&mut s, "cam.setup.update", json!({"setup": made, "workholding": uses(&one, "Step")}));
    assert!(only_setup(&s).workholding.iter().all(|u| u.def.jaw_sets.len() == 2 && u.config.jaw_set.as_deref() == Some("Step")));
    assert_eq!(runs(&s), 2);
}

#[test]
fn a_template_of_three_vises_with_no_places_stands_the_others_on_the_table_beside_the_holder() {
    use crate::cmd::manufacture_fixture_solids::TABLE_STEP_UNMEASURED;
    use solidcraft_doc::manufacture::model::{SetupFinding, WorkOffset};
    // The VF-2SS: three vises, G54 to G56, and nobody has said where they stand (George places
    // them in the setup; he is never asked for the spacing).
    let dir = library();
    std::fs::create_dir_all(dir.path().join("templates")).unwrap();
    let g = |number: u8| json!({"kind": "standard", "number": number});
    let template = json!({
        "id": "vf-2ss-three-vises", "name": "VF-2SS three vises",
        "workholding": [
            {"fixture": "vise", "config": {}, "offset": g(54)},
            {"fixture": "vise", "id": "vise-2", "config": {}, "offset": g(55)},
            {"fixture": "vise", "id": "vise-3", "config": {}, "offset": g(56)},
        ],
    });
    std::fs::write(dir.path().join("templates/vf-2ss-three-vises.json"), template.to_string()).unwrap();
    let mut s = with_part(40.0);
    let made = run(&mut s, "cam.setup.from_template", json!({"folder": path(&dir), "template": "vf-2ss-three-vises"}));
    let findings: Vec<&str> = made["findings"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
    assert_eq!(findings.len(), 2, "{made}");
    assert!(findings[0].contains("\"vise-2\"") && findings[0].contains("beside \"vise\""), "{made}");
    assert!(findings[1].contains("\"vise-3\"") && findings[1].contains("beside \"vise-2\""), "{made}");
    let setup = only_setup(&s);
    // The first holds the stock, in G54; the others stand idle in a row along X, a vise's step
    // apart (this test's model can't be read, so the unmeasured step), each in its own offset.
    assert_eq!(setup.wcs.offset, WorkOffset::Standard { number: 54 });
    assert!(setup.workholding[0].at.is_none());
    let (a, b) = (setup.workholding[1].at.unwrap(), setup.workholding[2].at.unwrap());
    assert!((b.origin[0] - a.origin[0] - TABLE_STEP_UNMEASURED).abs() < 1e-6, "{a:?} {b:?}");
    assert!((b.origin[1] - a.origin[1]).abs() < 1e-6 && (b.origin[2] - a.origin[2]).abs() < 1e-6, "{a:?} {b:?}");
    assert!(!setup.findings.iter().any(|f| matches!(f, SetupFinding::StockHeldTwice { .. })), "{:?}", setup.findings);
    let offsets: Vec<_> = setup.workholding.iter().map(|u| u.offset).collect();
    assert_eq!(
        offsets,
        [Some(WorkOffset::Standard { number: 54 }), Some(WorkOffset::Standard { number: 55 }), Some(WorkOffset::Standard { number: 56 })]
    );
}

#[test]
fn a_template_vise_whose_place_cant_be_worked_out_is_left_unplaced_and_said_in_red() {
    use solidcraft_doc::manufacture::model::SetupFinding;
    // Never put where nobody stands it (on top of the first vise or the part): left with no place,
    // and the finding says to place it first.
    let mut findings = Vec::new();
    let at = super::stand_beside("vise-2", "vise", Err("the stock can't be made".into()), &mut findings);
    assert_eq!(at, None);
    assert_eq!(findings.len(), 1);
    assert!(findings[0].contains("could not be placed beside \"vise\"") && findings[0].contains("before trusting the fixture check"), "{findings:?}");
    // Left so, it stands with the holder: placing names it as holding the stock a second time,
    // which is red and leaves its fixture not checked.
    let dir = library();
    let mut s = with_part(40.0);
    let mut second = vise_use(&dir);
    second["id"] = json!("vise-2");
    run(&mut s, "cam.setup.create", json!({"stock_around": {"side": 2, "top": 1, "bottom": 3}, "workholding": [vise_use(&dir), second]}));
    let setup = only_setup(&s);
    let placed = solidcraft_cam_fixture::place(&setup.workholding, &setup.stock, None).unwrap();
    let twice: Vec<&SetupFinding> = placed.findings.iter().filter(|f| matches!(f, SetupFinding::StockHeldTwice { .. })).collect();
    assert_eq!(twice.len(), 1, "{:?}", placed.findings);
    assert!(twice[0].is_red());
    // Placed beside: the finding to drag it.
    let mut findings = Vec::new();
    let frame = Frame { origin: [254.0, 0.0, 0.0], x_axis: [1.0, 0.0, 0.0], z_axis: [0.0, 0.0, 1.0] };
    assert_eq!(super::stand_beside("vise-2", "vise", Ok(frame), &mut findings), Some(frame));
    assert!(findings[0].contains("stands on the table beside \"vise\""), "{findings:?}");
}

/// George (2026-12-07): the VF-2SS has three vises, one work offset each, and each vise's zero is
/// "the fixed jaw face the vise surface and the center". A template keeps the vise, its offset
/// and that zero by the vise's named places, so a new job on that vise starts zeroed.
#[test]
fn a_template_keeps_a_vises_zero_places_with_its_work_offset() {
    use crate::cmd::manufacture_zero::{ZeroCheck, check_setup};
    let dir = folder();
    std::fs::write(dir.path().join("vise.step"), b"vise model").unwrap();
    let mut def = serde_json::to_value(vise()).unwrap();
    let seat = [0.0, 0.0, 50.0];
    def["datums"] = json!([
        {"id": "fixed-jaw", "name": "Fixed jaw face", "kind": "plane", "frame": {"origin": seat, "x_axis": [1, 0, 0], "z_axis": [0, 1, 0]}},
        {"id": "bed", "name": "Vise bed (under the parallels)", "kind": "plane", "frame": {"origin": seat, "x_axis": [1, 0, 0], "z_axis": [0, 0, 1]}},
        {"id": "center", "name": "Center of the jaws", "kind": "plane", "frame": {"origin": seat, "x_axis": [0, 1, 0], "z_axis": [1, 0, 0]}},
    ]);
    run(&mut Session::default(), "cam.fixtures.add", json!({"folder": path(&dir), "fixture": def}));
    let library = run(&mut Session::default(), "cam.fixtures.library", json!({"folder": path(&dir)}))["fixtures"][0].clone();
    let datum = |d: &str| json!({"on": "datum", "fixture": "vise-2", "datum": d});
    let picks = json!([datum("fixed-jaw"), datum("bed"), datum("center")]);
    let params = json!({
        "wcs": {"offset": {"kind": "standard", "number": 55}, "origin_at": {"at": "picks", "picks": picks}},
        "stock_around": {"side": 2, "top": 1, "bottom": 3, "round_to": 5},
        "workholding": [{"id": "vise-2", "def": library, "config": {}}],
    });
    let mut a = with_part(40.0);
    let made = run(&mut a, "cam.setup.create", params.clone())["setup"].as_str().unwrap().to_string();
    run(&mut a, "cam.setup.save_template", json!({"folder": path(&dir), "setup": made, "name": "VF-2SS vise 2, G55"}));
    let file = dir.path().join("templates/vf-2ss-vise-2-g55.json");
    let saved: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    assert_eq!(saved["zero_from"], picks);
    assert_eq!(saved["workholding"][0]["id"], "vise-2");

    // A longer part: the template and the same choices typed into the form make the same setup,
    // zeroed on the vise.
    let from = json!({"folder": path(&dir), "template": "vf-2ss-vise-2-g55"});
    let mut b = with_part(70.0);
    assert_eq!(run(&mut b, "cam.setup.from_template", from.clone())["findings"], json!([]));
    let mut c = with_part(70.0);
    run(&mut c, "cam.setup.create", params);
    assert_eq!(only_setup(&b).wcs, only_setup(&c).wcs);
    assert_eq!(only_setup(&b).zero_from, only_setup(&c).zero_from);
    assert_eq!(only_setup(&b).zero_from.as_ref().map(Vec::len), Some(3));
    assert_eq!(check_setup(&b, only_setup(&b)), ZeroCheck::Holds);
    let fill = run(&mut Session::default(), "cam.setup.template_params", from.clone());
    assert_eq!(fill["preview"]["zero_from"], picks);

    // A zero typed for the job replaces the template's.
    let mut d = with_part(70.0);
    let mut typed = from.clone();
    typed["setup"] = json!({"wcs": {"origin_at": {"at": "design"}}});
    run(&mut d, "cam.setup.from_template", typed);
    assert_eq!(only_setup(&d).zero_from, None);
    assert_eq!(only_setup(&d).wcs.origin, [0.0; 3]);
    assert_eq!(only_setup(&d).wcs.offset, only_setup(&b).wcs.offset);

    // A zero picked on the part belongs to that job: the template keeps none.
    let d_id = only_setup(&d).id.clone();
    run(&mut d, "cam.setup.save_template", json!({"folder": path(&dir), "setup": d_id, "name": "Design zero"}));
    let plain: Value = serde_json::from_slice(&std::fs::read(dir.path().join("templates/design-zero.json")).unwrap()).unwrap();
    assert_eq!(plain.get("zero_from"), None);

    // A named place the library's vise no longer has: the setup is still made, with the vise,
    // and the job is told to set its zero.
    let mut gone = saved.clone();
    gone["zero_from"][2]["datum"] = json!("middle");
    std::fs::write(&file, serde_json::to_vec(&gone).unwrap()).unwrap();
    let mut e = with_part(70.0);
    let findings = run(&mut e, "cam.setup.from_template", from)["findings"].clone();
    assert!(findings[0].as_str().unwrap().contains("\"middle\" of fixture \"vise-2\""), "{findings}");
    assert_eq!(only_setup(&e).zero_from, None);
    assert_eq!(only_setup(&e).workholding.len(), 1);
    // The setup itself says so, for the sheet and Post's warnings, until the job sets its zero.
    let unset = |s: &Session| {
        only_setup(s).findings.iter().any(|f| {
            matches!(f, solidcraft_doc::manufacture::model::SetupFinding::ZeroNotFromTemplate { why } if why.contains("\"middle\" of fixture \"vise-2\""))
        })
    };
    assert!(unset(&e), "{:?}", only_setup(&e).findings);
    let id = only_setup(&e).id.clone();
    run(&mut e, "cam.setup.update", json!({"setup": id, "wcs": {"origin": [1.0, 2.0, 3.0]}}));
    assert!(!unset(&e), "a zero typed for the job settles it: {:?}", only_setup(&e).findings);
}

/// Zero on stock sides and the vise's bed, one of them a typed distance off, means the same on
/// every job: the template keeps it. What it can't keep is answered.
#[test]
fn a_template_keeps_a_zero_on_stock_sides_and_says_what_it_leaves_out() {
    let dir = folder();
    std::fs::write(dir.path().join("vise.step"), b"vise model").unwrap();
    run(&mut Session::default(), "cam.fixtures.add", json!({"folder": path(&dir), "fixture": vise()}));
    let library = run(&mut Session::default(), "cam.fixtures.library", json!({"folder": path(&dir)}))["fixtures"][0].clone();
    let side = |axis: &str, side: &str| json!({"on": "side", "of": "stock", "axis": axis, "side": side});
    let bed = json!({"on": "axes", "axes": ["z"], "pick": {"on": "datum", "fixture": "vise-1", "datum": "vise:bed"}});
    let picks = json!([side("x", "min"), {"on": "away", "axis": "y", "by": 5.0, "pick": side("y", "mid")}, bed]);
    let params = json!({
        "wcs": {"origin_at": {"at": "picks", "picks": picks}},
        "stock_around": {"side": 2, "top": 1, "bottom": 3},
        "workholding": [{"id": "vise-1", "def": library, "config": {}}],
    });
    let mut a = with_part(40.0);
    let made = run(&mut a, "cam.setup.create", params.clone())["setup"].clone();
    let saved = run(&mut a, "cam.setup.save_template", json!({"folder": path(&dir), "setup": made, "name": "Sides"}));
    assert_eq!(saved["left_out"], json!([]));
    let from = json!({"folder": path(&dir), "template": "sides"});
    let (mut b, mut c) = (with_part(70.0), with_part(70.0));
    assert_eq!(run(&mut b, "cam.setup.from_template", from.clone())["findings"], json!([]));
    run(&mut c, "cam.setup.create", params);
    assert_eq!(only_setup(&b).wcs, only_setup(&c).wcs);
    assert_eq!(only_setup(&b).zero_from, only_setup(&c).zero_from);
    assert_eq!(only_setup(&b).zero_from.as_ref().map(Vec::len), Some(3));

    // A side this job can't give leaves only the zero to set: the vise stays.
    let file = dir.path().join("templates/sides.json");
    let mut odd: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    odd["zero_from"] = json!([side("x", "min")]);
    std::fs::write(&file, serde_json::to_vec(&odd).unwrap()).unwrap();
    let mut d = with_part(70.0);
    let findings = run(&mut d, "cam.setup.from_template", from)["findings"].clone();
    assert!(findings[0].as_str().unwrap().contains("set the zero for this job"), "{findings}");
    assert_eq!((only_setup(&d).workholding.len(), &only_setup(&d).zero_from), (1, &None));
    assert!(only_setup(&d).findings.iter().any(|f| matches!(f, solidcraft_doc::manufacture::model::SetupFinding::ZeroNotFromTemplate { .. })));

    // So is a material, whether it is one of the shop's or only the job's own words.
    let id = only_setup(&d).id.clone();
    let left = |d: &mut Session| {
        run(d, "cam.setup.save_template", json!({"folder": path(&dir), "setup": id, "name": "Stuff", "replace": true}))["left_out"].clone()
    };
    std::sync::Arc::make_mut(&mut d.doc_mut().manufacture).setups[0].material_text = Some("6061".into());
    assert_eq!(left(&mut d), json!(["material", "zero"]));
    let setup = &mut std::sync::Arc::make_mut(&mut d.doc_mut().manufacture).setups[0];
    (setup.material, setup.material_text) = (Some("6061-t6".into()), None);
    assert_eq!(left(&mut d), json!(["material", "zero"]));
    std::sync::Arc::make_mut(&mut d.doc_mut().manufacture).setups[0].material = None;

    // Zero set another way is one job's: it is answered as left out.
    let id = only_setup(&d).id.clone();
    let saved = run(&mut d, "cam.setup.save_template", json!({"folder": path(&dir), "setup": id, "name": "No zero"}));
    assert_eq!(saved["left_out"], json!(["zero"]));
}
