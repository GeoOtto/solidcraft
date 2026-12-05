use super::*;

fn library() -> ToolLibrary {
    let text = include_str!("../tests/libraries/metric.json");
    match crate::read(text.as_bytes()) {
        Ok(imported) => imported.library,
        Err(e) => panic!("{e}"),
    }
}

fn ids(refs: &[ToolRef]) -> Vec<&str> {
    refs.iter().filter_map(|r| r.id.as_deref()).collect()
}

#[test]
fn the_same_library_changes_nothing() {
    let lib = library();
    let c = compare(&lib, &lib);
    assert!(c.is_empty());
    assert_eq!(c.unchanged, lib.tools.len());
}

#[test]
fn tools_are_matched_by_id_not_by_number_or_place() {
    let old = library();
    let mut new = old.clone();
    new.tools.reverse();
    // T10 moved to pocket 40: one changed tool, not one removed and one added.
    if let Some(t) = new.tools.iter_mut().find(|t| t.id == "mm-010") {
        t.number = 40;
        t.length_offset = 40;
        t.diameter = 20.5;
    }
    let c = compare(&old, &new);
    assert!(c.added.is_empty() && c.removed.is_empty());
    assert_eq!(c.changed.len(), 1);
    assert_eq!(c.changed[0].tool.id.as_deref(), Some("mm-010"));
    assert_eq!(c.changed[0].fields, vec!["diameter", "length_offset", "number"]);
    assert_eq!(c.unchanged, old.tools.len() - 1);
}

#[test]
fn added_removed_and_changed_tools_are_listed() {
    let old = library();
    let mut new = old.clone();
    new.tools.retain(|t| t.id != "mm-012" && t.id != "mm-016");
    let mut fresh = new.tools[0].clone();
    fresh.id = "mm-099".into();
    fresh.number = 99;
    new.tools.push(fresh);
    new.tools[1].flutes += 1;
    if let Some(h) = new.tools[2].holder.as_mut() {
        h.description = "another".into();
    } else {
        new.tools[2].vendor = Some("vendor".into());
    }
    let c = compare(&old, &new);
    assert_eq!(ids(&c.added), vec!["mm-099"]);
    assert_eq!(ids(&c.removed), vec!["mm-012", "mm-016"]);
    let changed: Vec<_> = c.changed.iter().map(|ch| (ch.tool.id.as_deref().unwrap_or(""), ch.fields.clone())).collect();
    assert_eq!(changed, vec![("mm-011", vec!["flutes".to_string()]), ("mm-013", vec!["vendor".to_string()])]);
}

#[test]
fn a_number_written_through_inches_and_back_is_the_same() {
    let old = library();
    let mut new = old.clone();
    new.tools[0].diameter = (new.tools[0].diameter / 25.4) * 25.4 + 1e-12;
    assert!(compare(&old, &new).is_empty());
    new.tools[0].diameter += 1e-6;
    assert_eq!(compare(&old, &new).changed.len(), 1);
}

#[test]
fn replacing_keeps_the_removed_tools_only_when_asked() {
    let old = library();
    let mut new = old.clone();
    new.tools.truncate(3);
    assert_eq!(replace(&old, &new, false), new);
    let kept = replace(&old, &new, true);
    assert_eq!(kept.tools.len(), old.tools.len());
    assert_eq!(kept.tools[..3], new.tools[..]);
    assert_eq!(kept.tools[3..], old.tools[3..]);
}
