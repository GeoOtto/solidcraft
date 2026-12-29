use serde_json::json;

use super::*;

fn list() -> Vec<Entry> {
    let (list, note) = read_answer(&json!({
        "found": true,
        "materials": [
            {"id": "al-6061", "name": "Aluminium 6061", "group": "aluminium", "aliases": ["6061-T6", "6061 T651"]},
            {"id": "ss-304", "name": "Stainless 304", "aliases": []}
        ],
        "problems": []
    }));
    assert_eq!(note, None);
    list
}

#[test]
fn a_typed_grade_picks_its_material_and_a_hand_pick_stands_until_the_text_changes() {
    let mut f = MaterialFields { text: "6061-t6".into(), ..Default::default() };
    f.set_list(list());
    assert_eq!(f.id(), Some("al-6061"));
    f.pick = 2;
    f.follow_text();
    assert_eq!(f.id(), Some("ss-304"), "a hand pick stands");
    f.text = "  stainless   304 ".into();
    f.follow_text();
    assert_eq!(f.id(), Some("ss-304"));
    f.text = "Inconel 718".into();
    f.follow_text();
    assert_eq!(f.id(), Some("ss-304"), "text naming nothing keeps the pick");
}

#[test]
fn a_saved_material_the_file_lacks_is_kept_and_marked() {
    let mut f = edit_fields(&json!({"material": "ti-6al4v", "material_text": "Ti 6-4"}));
    assert_eq!(f.id(), Some("ti-6al4v"));
    f.set_list(list());
    assert_eq!(f.id(), Some("ti-6al4v"));
    assert!(f.list.last().is_some_and(|e| e.missing));
    let mut p = serde_json::Map::new();
    f.params(&mut p);
    assert_eq!(p["material"], "ti-6al4v");
    assert_eq!(p["material_text"], "Ti 6-4");
}

#[test]
fn a_new_setup_sends_only_what_is_set_and_an_edit_clears_with_blank() {
    let mut p = serde_json::Map::new();
    MaterialFields::default().params(&mut p);
    assert!(p.is_empty());
    let mut f = edit_fields(&json!({"material": "al-6061"}));
    f.pick = 0;
    f.params(&mut p);
    assert_eq!(p["material"], "");
    assert_eq!(p["material_text"], "");
}

#[test]
fn a_new_setup_starts_from_the_design_material_of_its_part() {
    let mut doc = solidcraft_engine::doc::Document::default();
    doc.materials.insert("Body2".into(), "Aluminium 6061".into());
    let f = new_fields(&doc, &["Body1".into(), "Body2".into()]);
    assert_eq!(f.text, "Aluminium 6061");
}

#[test]
fn a_short_or_missing_file_says_so() {
    let (list, note) = read_answer(&json!({"found": false, "materials": [], "problems": []}));
    assert!(list.is_empty() && note.is_none(), "no materials file is normal, not a fault");
    let (_, note) = read_answer(&json!({"found": true, "materials": [], "problems": ["x: bad"]}));
    assert!(note.is_some(), "a file with a bad material says some were left out");
}

/// George, 2026-12-29: "The material library is still not set up." The common materials are there
/// with no folder, with one that has no materials file, and with a drive that can't be read.
#[test]
fn the_common_materials_are_always_listed_and_picked_by_a_typed_grade() {
    crate::i18n::install();
    let dir = std::env::temp_dir().join(format!("solidcraft-no-materials-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut app = SolveApp::new(Session::default(), crate::Services::default());
    let away = dir.join("not here").to_string_lossy().into_owned();
    for (folder, noted) in [(String::new(), false), (dir.to_string_lossy().into_owned(), false), (away, true)] {
        app.preferences.cam_tool_library = folder;
        let mut f = MaterialFields { text: "Steel 1018".into(), ..Default::default() };
        refresh(&app, None, &mut f);
        assert_eq!((f.id(), f.note.is_some()), (Some("st-1018"), noted), "{:?}", app.preferences.cam_tool_library);
        assert!(f.list.len() > 20 && f.list.iter().all(|e| !e.missing));
    }
    let _ = std::fs::remove_dir_all(&dir);
    let group = |t: &str| solidcraft_engine::cmd::manufacture_feeds::material_group(t).map(|(g, _)| g);
    assert_eq!((group("AISI 1020"), group("6061-T6"), group("unobtanium")), (Some("Steel"), Some("Aluminum"), None));
}

/// Opening a setup and pressing OK gives back the material it was saved with, whatever its words
/// name and whichever list came in.
#[test]
fn a_saved_material_stays_when_its_form_opens() {
    let own = |id: &str, name: &str, alias: &str| Entry { id: id.into(), name: name.into(), aliases: vec![alias.into()], missing: false };
    let shops = || vec![own("shop-61", "61 bar", "6061-T6"), own("shop-ph", "4140 our pre-hard", "4140 ours")];
    let saved = |id: &str, text: &str, lists: Vec<Vec<Entry>>| {
        let mut f = edit_fields(&json!({"material": id, "material_text": text}));
        for list in lists {
            f.set_list(list);
            f.follow_text();
        }
        let mut p = serde_json::Map::new();
        f.params(&mut p);
        (p["material"].as_str().unwrap().to_string(), f.list[f.pick - 1].missing)
    };
    // The shop's own, with its drive away: only the common list there.
    assert_eq!(saved("shop-61", "6061-T6", vec![built_in()]), ("shop-61".into(), true));
    // The shop's own that the words name less well than a common one does.
    assert_eq!(saved("shop-ph", "4140", vec![built_in(), shops().into_iter().chain(built_in()).collect()]), ("shop-ph".into(), false));
    // A common one the shop's file now has under an id of its own.
    assert_eq!(saved("al-6061", "6061-T6", vec![built_in(), shops()]), ("al-6061".into(), false));
}

#[test]
fn a_material_the_text_picked_becomes_the_shops_own_when_its_file_comes_in() {
    let mut f = MaterialFields { text: "6061-T6".into(), ..Default::default() };
    f.set_list(built_in());
    assert_eq!(f.id(), Some("al-6061"));
    f.set_list(vec![Entry { id: "shop-61".into(), name: "61 bar".into(), aliases: vec!["6061-T6".into()], missing: false }]);
    assert_eq!((f.id(), f.list.len()), (Some("shop-61"), 1));
    // One picked by hand stays, by its common name.
    f.set_list(built_in());
    f.pick = 1 + f.list.iter().position(|e| e.id == "al-7075").unwrap();
    f.set_list(list());
    assert_eq!((f.id(), f.list.last().map(|e| e.name.as_str())), (Some("al-7075"), Some("7075 Aluminum")));
}

#[test]
fn names_compare_by_the_tool_library_rule() {
    for t in ["  6061-T6 ", "Stainless\t304", "ÄLU 7075", ""] {
        assert_eq!(normalise(t), solidcraft_cam_library::materials::normalise(t));
    }
}

/// The materials are on a shared drive: the setup form is drawn and typed in while they are read,
/// and a drive that hangs is said so without holding the window. A late answer still comes in.
#[test]
fn the_list_is_read_beside_the_window() {
    let ctx = egui::Context::default();
    let mut app = SolveApp::new(Session::default(), crate::Services::default());
    let dir = std::env::temp_dir().join(format!("solidcraft-setup-materials-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    app.preferences.cam_tool_library = dir.to_string_lossy().into_owned();
    let mut f = MaterialFields { text: "6061-t6".into(), ..Default::default() };
    refresh(&app, Some(&ctx), &mut f);
    assert!(f.waiting.is_some() && f.id() == Some("al-6061") && f.note.is_none(), "asked, with the common materials meanwhile");
    for _ in 0..200 {
        refresh(&app, Some(&ctx), &mut f);
        if f.waiting.is_none() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(f.waiting.is_none() && f.note.is_none(), "a folder with no materials file is not a fault");
    // One that hangs, then answers after all.
    let slot = Arc::new(OnceLock::new());
    let long_ago = web_time::Instant::now().checked_sub(shop_feeds::GIVE_UP * 2).unwrap();
    f.waiting = Some((Arc::clone(&slot), long_ago));
    refresh(&app, Some(&ctx), &mut f);
    assert!(f.note.is_some() && f.waiting.is_some(), "said, and still waited for");
    let answer = json!({"found": true, "materials": [{"id": "al-6061", "name": "Aluminum 6061", "aliases": ["6061-T6"]}], "problems": []});
    slot.set(Some(Ok(answer))).unwrap();
    refresh(&app, Some(&ctx), &mut f);
    assert_eq!((f.id(), f.note.is_none(), f.waiting.is_none()), (Some("al-6061"), true, true));
    // A folder that isn't there says why.
    std::fs::remove_dir_all(&dir).ok();
    let mut f = MaterialFields::default();
    refresh(&app, None, &mut f);
    assert!(f.note.is_some());
}
