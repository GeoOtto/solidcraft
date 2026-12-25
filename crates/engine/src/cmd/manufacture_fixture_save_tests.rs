//! A fixture the job made its own in the design, saved back to the fixture library: a new model
//! file in the library's coordinates and names, the entry keeping its seat and jaws, the ProShop
//! link carried over and left for the ProShop side, and every refusal before anything is written.

use serde_json::Value;
use solidcraft_derive::json;
use solidcraft_doc::manufacture::model::{FixtureConfig, FixtureDef, FixtureUse, Frame, Opening, QuarterTurn, Stock};

use crate::Session;
use crate::cmd::manufacture_fixture_solids::tests::{folder, plain, vise, write_vise};

fn run(s: &mut Session, id: &str, params: Value) -> Value {
    s.execute(id, &params).unwrap_or_else(|e| panic!("{id} {params}: {e}"))
}

fn refused(s: &mut Session, id: &str, params: Value) -> String {
    match s.execute(id, &params) {
        Ok(v) => panic!("{id} {params} should be refused, gave {v}"),
        Err(e) => e.to_string(),
    }
}

const LINK: &str = "https://proshop.example/procnc/fixtures/FX-12";

fn library(dir: &std::path::Path) -> Vec<FixtureDef> {
    let bytes = std::fs::read(dir.join(solidcraft_cam_fixture::LIBRARY_FILE)).unwrap();
    solidcraft_cam_fixture::read(&bytes).unwrap().library.fixtures
}

fn pending(dir: &std::path::Path) -> Vec<Value> {
    let Ok(entries) = std::fs::read_dir(dir.join(solidcraft_cam_fixture::saved::PENDING_FOLDER)) else { return Vec::new() };
    let mut out: Vec<Value> = entries.flatten().map(|e| serde_json::from_str(&std::fs::read_to_string(e.path()).unwrap()).unwrap()).collect();
    out.sort_by_key(|v| v["fixture"].as_str().unwrap_or_default().to_string());
    out
}

/// A library holding the test vise (linked to its ProShop record), and a design of one part with
/// a setup holding the vise, shown in the design. Gives the session, the folder, the setup's id,
/// the vise's component and its entry's hash.
fn shown_vise() -> (Session, tempfile::TempDir, String, u64, String) {
    shown_as(|def| vec![FixtureUse { id: String::new(), def, config: plain(), at: None, offset: None }], None)
}

/// [`shown_vise`] with the workholding `uses` makes of the library's vise, and `stock` when given.
fn shown_as(uses: impl Fn(FixtureDef) -> Vec<FixtureUse>, stock: Option<Stock>) -> (Session, tempfile::TempDir, String, u64, String) {
    let dir = folder();
    let hash = write_vise(dir.path());
    let folder = dir.path().to_string_lossy().into_owned();
    let mut def = vise(&hash);
    def.proshop = Some(LINK.into());
    let mut s = Session::default();
    let saved = run(&mut s, "cam.fixtures.save", json!({"folder": folder, "fixture": serde_json::to_value(&def).unwrap()}));
    let entry = saved["entry"].as_str().unwrap().to_string();
    run(&mut s, "solid.box", json!({"length": 60, "width": 50, "height": 30, "corner": [0, 0, -30], "body_name": "Part"}));
    run(&mut s, "cam.setup.create", json!({"name": "OP50", "part_bodies": ["Part"]}));
    let setup = s.doc.manufacture.setups[0].id.clone();
    let x = &mut std::sync::Arc::make_mut(&mut s.doc_mut().manufacture).setups[0];
    x.workholding = uses(def);
    if let Some(stock) = stock {
        x.stock = stock;
    }
    let shown = run(&mut s, "cam.setup.fixtures_in_design", json!({"setup": setup, "folder": folder}));
    assert_eq!(shown["unshown"], json!([]), "{shown}");
    let component = shown["fixtures"][0]["component"].as_u64().unwrap_or_else(|| panic!("{shown}"));
    (s, dir, setup, component, entry)
}

/// Each body of a STEP file in `dir` by name, with its box.
fn boxes(dir: &std::path::Path, path: &str) -> Vec<(String, [f64; 3], [f64; 3])> {
    let (imported, _) = crate::cmd::manufacture_fixture_edit::model(dir, path).unwrap();
    let mut out: Vec<_> = imported
        .bodies
        .iter()
        .map(|b| {
            let bb = b.body.exact_bounds().unwrap();
            (b.name.clone(), [bb.min.x, bb.min.y, bb.min.z], [bb.max.x, bb.max.y, bb.max.z])
        })
        .collect();
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

fn same_boxes(a: &[(String, [f64; 3], [f64; 3])], b: &[(String, [f64; 3], [f64; 3])]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| x.0 == y.0 && (0..3).all(|k| (x.1[k] - y.1[k]).abs() < 1e-6 && (x.2[k] - y.2[k]).abs() < 1e-6))
}

#[test]
fn the_jobs_own_copy_is_saved_as_a_new_fixture_with_its_jaws_and_proshop_link() {
    let (mut s, dir, setup, component, _) = shown_vise();
    let folder = dir.path().to_string_lossy().into_owned();
    // Still the library's model: there is nothing of the job's own to save.
    let e = refused(&mut s, "cam.fixtures.save_from_design", json!({"setup": setup, "use": "vise", "as": "new", "id": "vise-own", "folder": folder}));
    assert!(e.contains("still the library's model"), "{e}");
    run(&mut s, "component.break_link", json!({"component": component}));

    let reply = run(
        &mut s,
        "cam.fixtures.save_from_design",
        json!({"setup": setup, "use": "vise", "as": "new", "id": "vise-own", "name": "Vise, own", "folder": folder}),
    );
    assert_eq!(reply["fixture"], "vise-own");
    assert_eq!(reply["replaced"], false);
    assert_eq!(reply["proshop"], LINK, "the link of the fixture it came from is kept");
    assert_eq!(reply["notes"], json!([]), "nothing reshaped, nothing to check");
    let path = reply["model"].as_str().unwrap().to_string();
    assert!(path.starts_with("models/vise-own ") && path.ends_with(".step"), "{path}");
    let bytes = std::fs::read(dir.path().join(&path)).unwrap();
    assert_eq!(reply["sha256"].as_str().unwrap(), crate::cmd::manufacture_fixture_solids::sha256_hex(&bytes));
    // Written in the model's own coordinates, by the names the library reads: the same bodies as
    // the vise's file, wherever the setup placed them in the design.
    assert!(same_boxes(&boxes(dir.path(), &path), &boxes(dir.path(), "vise.step")), "{:?}", boxes(dir.path(), &path));

    // The library keeps both; the new one is the old one with its own id, name and model.
    let lib = library(dir.path());
    assert_eq!(lib.iter().map(|f| f.id.as_str()).collect::<Vec<_>>(), ["vise", "vise-own"]);
    let (old, new) = (&lib[0], &lib[1]);
    assert_eq!(new.name, "Vise, own");
    assert_eq!(new.model.path, path);
    assert_eq!((&new.parts, &new.seat, &new.slide), (&old.parts, &old.seat, &old.slide));
    assert_eq!(reply["entry"].as_str().unwrap(), crate::cmd::manufacture_fixture_edit::entry_hash(new));
    // A backup of the library as it was.
    assert!(dir.path().join(crate::cmd::manufacture_fixture_edit::BACKUP_FILE).exists());
    // One record for the ProShop side.
    let records = pending(dir.path());
    assert_eq!(records.len(), 1, "{records:?}");
    assert_eq!(records[0]["fixture"], "vise-own");
    assert_eq!(records[0]["proshop"], LINK);
    assert_eq!(records[0]["model"], path.as_str());
    assert_eq!(records[0]["replaced"], false);

    // Saved again in the same second, nothing is written over.
    let again =
        run(&mut s, "cam.fixtures.save_from_design", json!({"setup": setup, "use": "vise", "as": "new", "id": "vise-own-2", "folder": folder}));
    assert_ne!(again["model"], reply["model"]);
    assert_eq!(std::fs::read(dir.path().join(&path)).unwrap(), bytes);
}

#[test]
fn a_replaced_fixture_keeps_its_id_and_is_refused_when_the_library_changed_meanwhile() {
    let (mut s, dir, setup, component, entry) = shown_vise();
    let folder = dir.path().to_string_lossy().into_owned();
    run(&mut s, "component.break_link", json!({"component": component}));
    let models = || std::fs::read_dir(dir.path().join(super::MODELS_FOLDER)).map(|r| r.count()).unwrap_or(0);

    // Changed by someone else since it was listed: refused, nothing written.
    let e = refused(
        &mut s,
        "cam.fixtures.save_from_design",
        json!({"setup": setup, "use": "vise", "as": "replace", "was": "0".repeat(64), "folder": folder}),
    );
    assert!(e.contains("changed by someone else"), "{e}");
    assert_eq!(models(), 0);
    assert!(pending(dir.path()).is_empty());

    let reply = run(&mut s, "cam.fixtures.save_from_design", json!({"setup": setup, "use": "vise", "as": "replace", "was": entry, "folder": folder}));
    assert_eq!((reply["fixture"].as_str(), reply["replaced"].as_bool()), (Some("vise"), Some(true)));
    let lib = library(dir.path());
    assert_eq!(lib.len(), 1);
    assert_eq!(lib[0].model.path, reply["model"].as_str().unwrap());
    assert_eq!(lib[0].proshop.as_deref(), Some(LINK));
    let records = pending(dir.path());
    assert_eq!((records.len(), &records[0]["replaced"]), (1, &json!(true)));
    // A replace without the entry as listed is refused in words that say what to do.
    let e = refused(&mut s, "cam.fixtures.save_from_design", json!({"setup": setup, "use": "vise", "as": "replace", "folder": folder}));
    assert!(e.contains("list the library again"), "{e}");
    // A replace never takes a new id.
    let e =
        refused(&mut s, "cam.fixtures.save_from_design", json!({"setup": setup, "use": "vise", "as": "replace", "id": "other", "folder": folder}));
    assert!(e.contains("keeps its id"), "{e}");
}

#[test]
fn a_save_that_cannot_be_made_is_refused_before_anything_is_written() {
    let (mut s, dir, setup, component, _) = shown_vise();
    let folder = dir.path().to_string_lossy().into_owned();
    run(&mut s, "component.break_link", json!({"component": component}));
    let save = |extra: Value| {
        let mut p = json!({"setup": setup, "use": "vise", "as": "new", "folder": folder});
        for (k, v) in extra.as_object().unwrap() {
            p[k] = v.clone();
        }
        p
    };
    for (extra, why) in [
        (json!({}), "needs its `id`"),
        (json!({"id": "vise"}), "already has"),
        (json!({"id": "vise-own", "proshop": "http://proshop.example/fx"}), "https://"),
        (json!({"id": "vise-own", "use": "nope"}), "no fixture"),
        (json!({"id": "vise-own", "setup": "nope"}), "no setup"),
        (json!({"id": "vise-own", "as": "sideways"}), "sideways"),
    ] {
        let e = refused(&mut s, "cam.fixtures.save_from_design", save(extra.clone()));
        assert!(e.contains(why), "{extra}: {e}");
    }
    // A body the fixture names, renamed in the design: the library would lose that jaw.
    let state = s.model.state();
    let moving = state.bodies.iter().find(|b| b.definition_name() == "Moving").map(|b| b.name.clone()).unwrap();
    drop(state);
    run(&mut s, "body.rename", json!({"body": moving, "name": "Jaw"}));
    let e = refused(&mut s, "cam.fixtures.save_from_design", save(json!({"id": "vise-own"})));
    assert!(e.contains("\"Moving\" is no longer in the design"), "{e}");
    assert!(!dir.path().join(super::MODELS_FOLDER).exists(), "no model is left behind");
    assert_eq!(library(dir.path()).len(), 1);
    assert!(pending(dir.path()).is_empty());
}

#[test]
fn a_turned_vise_closed_on_its_stock_is_saved_as_its_model_is_drawn() {
    // The vise holding the stock is turned a quarter and closed 20 mm past how it is drawn; a
    // second stands on the table turned and opened wide. The design shows them where the setup
    // puts them; the library takes the model as it is drawn, every jaw where its file has it.
    let turned = FixtureConfig { turn: QuarterTurn::R90, ..plain() };
    let wide = FixtureConfig { opening: Opening::Value { mm: 120.0 }, ..plain() };
    let at = Frame { origin: [300.0, 100.0, -80.0], x_axis: [0.0, 1.0, 0.0], z_axis: [0.0, 0.0, 1.0] };
    let (mut s, dir, setup, component, _) = shown_as(
        |def| {
            vec![
                FixtureUse { id: String::new(), def: def.clone(), config: turned.clone(), at: None, offset: None },
                FixtureUse { id: "vise-2".into(), def, config: wide.clone(), at: Some(at), offset: None },
            ]
        },
        Some(Stock::Box { min: [0.0, 0.0, -30.0], max: [70.0, 50.0, 0.0], tenon: None }),
    );
    let folder = dir.path().to_string_lossy().into_owned();
    // The holder's jaws are closed on the stock's 70 mm, not drawn at 50.
    let placed = run(&mut s, "cam.setup.placement", json!({"setup": setup, "folder": folder}));
    assert_eq!((placed["fixtures"][0]["opening"].as_f64(), placed["fixtures"][1]["opening"].as_f64()), (Some(70.0), Some(120.0)), "{placed}");
    run(&mut s, "component.break_link", json!({"component": component}));
    let reply = run(&mut s, "cam.fixtures.save_from_design", json!({"setup": setup, "use": "vise", "as": "new", "id": "vise-own", "folder": folder}));
    let path = reply["model"].as_str().unwrap();
    assert!(same_boxes(&boxes(dir.path(), path), &boxes(dir.path(), "vise.step")), "{:?}", boxes(dir.path(), path));
    assert_eq!(reply["notes"], json!([]));

    // The fixed jaw made 5 mm taller in the design: saved, with a note to check its settings.
    let state = s.model.state();
    let fixed = state.bodies.iter().find(|b| b.definition_name() == "Fixed").map(|b| b.name.clone()).unwrap();
    drop(state);
    run(&mut s, "solid.move", json!({"bodies": [fixed], "translate": [0, 0, 5]}));
    let reply =
        run(&mut s, "cam.fixtures.save_from_design", json!({"setup": setup, "use": "vise", "as": "new", "id": "vise-tall", "folder": folder}));
    let notes = reply["notes"].as_array().unwrap();
    assert_eq!(notes.len(), 1, "{notes:?}");
    let note = notes[0].as_str().unwrap();
    assert!(note.starts_with("Fixed changed shape") && note.contains("kept from Vise") && note.contains("fixture editor"), "{note}");
    assert!(library(dir.path()).iter().any(|f| f.id == "vise-tall"));
}
