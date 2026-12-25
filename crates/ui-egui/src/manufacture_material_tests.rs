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

/// George's 2-10865 try (2026-12-24): the list held only "Not in the list" and didn't say why.
#[test]
fn an_empty_list_says_why_and_a_typed_grade_is_known() {
    crate::i18n::install();
    let dir = std::env::temp_dir().join(format!("solidcraft-no-materials-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut app = SolveApp::new(Session::default(), crate::Services::default());
    let mut f = MaterialFields::default();
    refresh(&app, None, &mut f);
    assert_eq!(f.empty_words().unwrap(), tr!("ui.cam.material_empty_no_folder").to_string());
    app.preferences.cam_tool_library = dir.to_string_lossy().into_owned();
    refresh(&app, None, &mut f);
    assert!(f.empty_words().is_some_and(|w| w.contains("materials.json") && w.contains(&app.preferences.cam_tool_library)), "{:?}", f.empty_words());
    f.set_list(list());
    assert_eq!(f.empty_words(), None);
    let group = |t: &str| solidcraft_engine::cmd::manufacture_feeds::material_group(t).map(|(g, _)| g);
    assert_eq!((group("AISI 1020"), group("6061-T6"), group("unobtanium")), (Some("Steel"), Some("Aluminum"), None));
    let _ = std::fs::remove_dir_all(&dir);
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
    assert!(f.waiting.is_some() && f.list.is_empty() && f.note.is_none(), "asked, and nothing said yet");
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
