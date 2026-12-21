use super::*;

fn library() -> ToolLibrary {
    match crate::read(include_str!("../tests/libraries/metric.json").as_bytes()) {
        Ok(imported) => imported.library,
        Err(e) => panic!("{e}"),
    }
}

fn get<'a>(lib: &'a ToolLibrary, id: &str) -> Option<&'a Tool> {
    lib.tools.iter().find(|t| t.id == id)
}

fn edit(lib: &mut ToolLibrary, id: &str, f: impl FnOnce(&mut Tool)) {
    match lib.tools.iter_mut().find(|t| t.id == id) {
        Some(t) => f(t),
        None => panic!("no {id}"),
    }
}

fn ids(lib: &ToolLibrary) -> Vec<&str> {
    lib.tools.iter().map(|t| t.id.as_str()).collect()
}

#[test]
fn two_people_changing_different_tools_both_keep_their_work() {
    let base = library();
    let mut mine = base.clone();
    let mut theirs = base.clone();
    edit(&mut mine, "mm-010", |t| t.number = 40);
    edit(&mut theirs, "mm-014", |t| t.flutes = 4);
    let merged = merge(&base, &mine, &theirs);
    assert!(merged.conflicts.is_empty());
    assert_eq!(get(&merged.library, "mm-010").map(|t| t.number), Some(40));
    assert_eq!(get(&merged.library, "mm-014").map(|t| t.flutes), Some(4));
    assert_eq!(merged.library.tools.len(), base.tools.len());
}

#[test]
fn additions_and_removals_on_either_side_are_kept() {
    let base = library();
    let mut mine = base.clone();
    let mut theirs = base.clone();
    let mut new_mine = base.tools[0].clone();
    new_mine.id = "mine-new".into();
    mine.tools.push(new_mine);
    mine.tools.retain(|t| t.id != "mm-012");
    let mut new_theirs = base.tools[1].clone();
    new_theirs.id = "theirs-new".into();
    theirs.tools.insert(0, new_theirs);
    theirs.tools.retain(|t| t.id != "mm-016");
    let merged = merge(&base, &mine, &theirs);
    assert!(merged.conflicts.is_empty());
    let got = ids(&merged.library);
    assert_eq!(got.first(), Some(&"theirs-new"));
    assert_eq!(got.last(), Some(&"mine-new"));
    assert!(!got.contains(&"mm-012") && !got.contains(&"mm-016"));
    assert_eq!(got.len(), base.tools.len());
}

#[test]
fn the_same_change_on_both_sides_is_no_conflict() {
    let base = library();
    let mut mine = base.clone();
    edit(&mut mine, "mm-018", |t| t.diameter = 8.01);
    let merged = merge(&base, &mine, &mine.clone());
    assert!(merged.conflicts.is_empty());
    assert_eq!(merged.library, mine);
}

#[test]
fn both_changing_one_tool_is_a_conflict_that_keeps_the_files_version_until_settled() {
    let base = library();
    let mut mine = base.clone();
    let mut theirs = base.clone();
    edit(&mut mine, "mm-011", |t| t.diameter = 6.5);
    edit(&mut theirs, "mm-011", |t| t.flutes = 2);
    let mut merged = merge(&base, &mine, &theirs);
    assert_eq!(merged.conflicts.len(), 1);
    assert_eq!(merged.conflicts[0].id, "mm-011");
    assert_eq!(merged.conflicts[0].fields, vec!["diameter", "flutes"]);
    assert_eq!(get(&merged.library, "mm-011"), get(&theirs, "mm-011"));
    assert!(merged.resolve("mm-011", Side::Mine));
    assert!(merged.conflicts.is_empty());
    assert_eq!(get(&merged.library, "mm-011"), get(&mine, "mm-011"));
    assert!(!merged.resolve("mm-011", Side::Mine));
}

#[test]
fn a_tool_changed_on_one_side_and_removed_on_the_other_is_a_conflict() {
    let base = library();
    let mut mine = base.clone();
    let mut theirs = base.clone();
    edit(&mut mine, "mm-019", |t| t.flutes = 2);
    theirs.tools.retain(|t| t.id != "mm-019");
    let mut merged = merge(&base, &mine, &theirs);
    assert_eq!(merged.conflicts.len(), 1);
    assert!(merged.conflicts[0].theirs.is_none() && merged.conflicts[0].fields.is_empty());
    assert!(get(&merged.library, "mm-019").is_none());
    merged.resolve("mm-019", Side::Mine);
    assert_eq!(get(&merged.library, "mm-019").map(|t| t.flutes), Some(2));

    // The other way round: removed here, changed in the file; keeping the removal takes it out.
    let mut merged = merge(&base, &theirs, &mine);
    assert_eq!(get(&merged.library, "mm-019").map(|t| t.flutes), Some(2));
    merged.resolve("mm-019", Side::Mine);
    assert!(get(&merged.library, "mm-019").is_none());
}

#[test]
fn a_renamed_library_keeps_the_new_name() {
    let base = library();
    let mut mine = base.clone();
    mine.name = "Mill tools".into();
    let mut theirs = base.clone();
    theirs.source = Some("elsewhere".into());
    let merged = merge(&base, &mine, &theirs);
    assert_eq!(merged.library.name, "Mill tools");
    assert_eq!(merged.library.source.as_deref(), Some("elsewhere"));
}

#[test]
fn two_new_tools_given_one_t_number_are_reported_as_a_clash() {
    let base = library();
    let mut mine = base.clone();
    let mut theirs = base.clone();
    let mut a = base.tools[0].clone();
    a.id = "mine-new".into();
    a.number = 99;
    mine.tools.push(a);
    let mut b = base.tools[1].clone();
    b.id = "theirs-new".into();
    b.number = 99;
    theirs.tools.push(b);
    let mut merged = merge(&base, &mine, &theirs);
    assert!(merged.conflicts.is_empty());
    assert_eq!(merged.number_clashes(), vec![(99, vec!["theirs-new".to_string(), "mine-new".to_string()])]);
    edit(&mut merged.library, "mine-new", |t| t.number = 98);
    assert_eq!(merged.number_clashes(), vec![]);
}

/// A machine list's stamp follows the save that changed it, else the file's (plan #587).
#[test]
fn the_machine_list_stamp_is_the_saves_when_it_changed_it_else_the_files() {
    let base = library();
    let stamped = |job: &str| {
        Some(solidcraft_cam_model::LoadoutStamp { job: job.into(), at: "2026-12-21T19:04:00Z".into(), changes: vec!["T5: loaded EM .5".into()] })
    };
    let mut mine = base.clone();
    let mut theirs = base.clone();
    theirs.set_by = stamped("other job");
    assert_eq!(merge(&base, &mine, &theirs).library.set_by, stamped("other job"));
    mine.set_by = stamped("this job");
    assert_eq!(merge(&base, &mine, &theirs).library.set_by, stamped("this job"));
}
