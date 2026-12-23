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

#[test]
fn names_compare_by_the_tool_library_rule() {
    for t in ["  6061-T6 ", "Stainless\t304", "ÄLU 7075", ""] {
        assert_eq!(normalise(t), solidcraft_cam_library::materials::normalise(t));
    }
}
