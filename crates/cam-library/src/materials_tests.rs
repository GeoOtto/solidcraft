use super::*;

const GOOD: &str = r#"{
  "format": "solidcraft-materials/1",
  "materials": [
    {"id": "al-6061", "name": "6061 Aluminum", "group": "Aluminum", "aliases": ["6061-T6", "AL 6061"], "source": "general start",
     "cutting": [{"tool_material": "carbide", "speed": {"low": 200, "high": 400},
                  "chip_load": [{"diameter": 3, "low": 0.02, "high": 0.04}, {"diameter": 12, "low": 0.06, "high": 0.1}]}]},
    {"id": "4140ph", "name": "4140 prehard", "aliases": ["4140 PH"], "cutting": []}
  ]
}"#;

#[test]
fn a_good_file_reads_and_writes_back_the_same() {
    let read = read(GOOD.as_bytes()).unwrap();
    assert_eq!(read.problems, vec![]);
    assert_eq!(read.materials.materials.len(), 2);
    assert_eq!(read.materials.reach, default_reach());
    let again = super::read(write(&read.materials).unwrap().as_bytes()).unwrap();
    assert_eq!(again.materials, read.materials);
}

#[test]
fn names_match_exactly_after_folding_case_and_spaces_only() {
    let m = read(GOOD.as_bytes()).unwrap().materials;
    assert_eq!(m.matching(" 6061-t6 ").map(|m| m.id.as_str()), Some("al-6061"));
    assert_eq!(m.matching("al   6061").map(|m| m.id.as_str()), Some("al-6061"));
    assert_eq!(m.matching("4140  ph").map(|m| m.id.as_str()), Some("4140ph"));
    assert_eq!(m.matching("6061"), None);
    assert_eq!(m.matching("6061T6"), None);
    assert_eq!(m.matching(""), None);
    assert_eq!(m.by_id("4140ph").map(|m| m.name.as_str()), Some("4140 prehard"));
}

#[test]
fn a_bad_material_is_left_out_by_name_and_the_rest_load() {
    let file = r#"{"materials": [
      {"id": "a", "name": "A", "cutting": [{"tool_material": "carbide", "speed": {"low": 300, "high": 200}}]},
      {"id": "b", "name": "B", "cutting": [{"tool_material": "carbide", "speed": {"low": 100, "high": 200},
          "chip_load": [{"diameter": 12, "low": 0.1, "high": 0.2}, {"diameter": 3, "low": 0.1, "high": 0.2}]}]},
      {"id": "c", "name": "C", "aliases": ["6061-T6"]},
      {"id": "d", "name": "D", "aliases": ["6061-t6"]},
      {"id": "c", "name": "E"},
      {"id": "f", "name": 5},
      {"id": "", "name": "G"},
      {"id": "h", "name": "H", "cutting": [{"tool_material": "carbide", "speed": {"low": 1, "high": 2}, "slot_factor": 3}]},
      "not a material"
    ]}"#;
    let read = read(file.as_bytes()).unwrap();
    let kept: Vec<&str> = read.materials.materials.iter().map(|m| m.id.as_str()).collect();
    assert_eq!(kept, vec!["c"]);
    let said: Vec<String> = read.problems.iter().map(ToString::to_string).collect();
    assert_eq!(said.len(), 8, "{said:?}");
    assert!(said[0].starts_with("material 1 (A): surface speed"), "{said:?}");
    assert!(said[1].contains("not in order"), "{said:?}");
    assert!(said[2].starts_with("material 4 (D): the name \"6061-t6\" is already C's"), "{said:?}");
    assert!(said[3].contains("the id c is used"), "{said:?}");
    assert!(said[4].starts_with("material 6 (f): does not read"), "{said:?}");
    assert!(said[5].contains("no id"), "{said:?}");
    assert!(said[6].contains("slot factor"), "{said:?}");
    assert!(said[7].starts_with("material 9 (unnamed)"), "{said:?}");
}

#[test]
fn a_damaged_table_falls_back_to_the_standard_one_and_says_so() {
    let read = read(br#"{"materials": [], "reach": [{"ratio": 5, "factor": 2}], "thinning_cap": 0.5}"#).unwrap();
    assert_eq!(read.materials.reach, default_reach());
    assert_eq!(read.materials.thinning_cap(), DEFAULT_THINNING_CAP);
    assert_eq!(read.problems.len(), 2);
}

#[test]
fn the_reach_table_scales_from_each_steps_ratio_up() {
    let m = Materials::default();
    assert_eq!(m.reach_factor(2.0), 1.0);
    assert_eq!(m.reach_factor(3.9), 1.0);
    assert_eq!(m.reach_factor(4.0), 0.85);
    assert_eq!(m.reach_factor(6.0), 0.55);
    assert_eq!(m.reach_factor(6.5), 0.45);
    assert_eq!(m.reach_factor(f64::NAN), 1.0);
}

#[test]
fn bands_follow_a_straight_line_hold_above_and_shrink_below_the_table() {
    let pts = [ByDiameter { diameter: 2.0, low: 1.0, high: 2.0 }, ByDiameter { diameter: 4.0, low: 3.0, high: 6.0 }];
    assert_eq!(at_diameter(&pts, 1.0), Some(Band { low: 0.5, high: 1.0 }));
    assert_eq!(at_diameter(&pts, 2.0), Some(Band { low: 1.0, high: 2.0 }));
    assert_eq!(at_diameter(&pts, 0.0), Some(Band { low: 0.0, high: 0.0 }));
    assert!(below_table(&pts, 1.0) && !below_table(&pts, 2.0) && !below_table(&[], 1.0));
    assert_eq!(at_diameter(&pts, 3.0), Some(Band { low: 2.0, high: 4.0 }));
    assert_eq!(at_diameter(&pts, 9.0), Some(Band { low: 3.0, high: 6.0 }));
    assert_eq!(at_diameter(&[], 3.0), None);
}

#[test]
fn tool_materials_are_read_from_the_tools_text() {
    assert_eq!(ToolMaterial::from_text("Carbide"), Some(ToolMaterial::Carbide));
    assert_eq!(ToolMaterial::from_text("HSS"), Some(ToolMaterial::Hss));
    assert_eq!(ToolMaterial::from_text("hss cobalt"), Some(ToolMaterial::Cobalt));
    assert_eq!(ToolMaterial::from_text("ceramics"), Some(ToolMaterial::Insert));
    assert_eq!(ToolMaterial::from_text("unobtainium"), None);
}

#[test]
fn whole_file_refusals() {
    assert!(matches!(read(b"nope"), Err(LibraryError::NotJson(_))));
    assert!(matches!(read(b"[]"), Err(LibraryError::Damaged(_) | LibraryError::Format(_))));
    assert!(matches!(read(br#"{"materials": 5}"#), Err(LibraryError::Damaged(_))));
    assert!(matches!(read(br#"{"format": "solidcraft-tool-library/1", "materials": []}"#), Err(LibraryError::Format(_))));
    assert!(matches!(read(&vec![b' '; MAX_FILE_BYTES + 1]), Err(LibraryError::TooLarge(_))));
}
