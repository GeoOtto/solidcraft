use super::*;
use crate::materials::{read, write};

#[test]
fn every_built_in_material_has_a_speed_group_and_no_two_share_a_name() {
    // The file's own rules hold for the list too: ids and names are each used once.
    let again = read(write(common()).unwrap().as_bytes()).unwrap();
    assert!(again.problems.is_empty(), "{:?}", again.problems.iter().map(ToString::to_string).collect::<Vec<_>>());
    assert_eq!(again.materials.materials.len(), COMMON.len());
    for m in &common().materials {
        assert!(!m.group.is_empty(), "{} has no group", m.name);
        assert!(m.cutting.is_empty(), "{}: names only", m.name);
        for alias in &m.aliases {
            assert!(material_group(alias).is_none_or(|g| Some(g) == material_group(&m.name)), "{alias} is cut as something else than {}", m.name);
        }
    }
    assert_eq!(material_group("4140 Steel, pre-hard").unwrap().1, "pre-hard (28-40 HRC)");
}

#[test]
fn the_shops_own_material_takes_the_place_of_the_built_in_one() {
    assert_eq!(common().matching("6061-t6").unwrap().id, "al-6061");
    let mut shop = Materials::default();
    assert_eq!(beside(&shop).len(), COMMON.len());
    shop.materials.push(Material {
        id: "ours".into(),
        name: "Alu".into(),
        aliases: vec!["6061-T6".into()],
        ..common().by_id("al-7075").unwrap().clone()
    });
    shop.materials.push(common().by_id("ss-304").unwrap().clone());
    let of = |id: &str| of_shop(&shop, id).map(|m| m.id.as_str());
    assert_eq!((of("al-6061"), of("ours"), of("al-7075")), (Some("ours"), Some("ours"), None));
    let left = beside(&shop);
    assert_eq!(left.len(), COMMON.len() - 2);
    assert!(left.iter().all(|m| m.id != "al-6061" && m.id != "ss-304"));
}
