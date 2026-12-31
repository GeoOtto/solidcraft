use std::cell::RefCell;

use super::*;

/// An empty folder of this test's own.
fn temp(tag: &str) -> std::path::PathBuf {
    let dir = solidcraft_engine::io::vfs::temp_dir().join(format!("sc-machines-shelf-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn looks(wanted: &str, kept: Option<&Path>) -> Vec<Read> {
    let got = RefCell::new(Vec::new());
    look(wanted, kept, &|read| got.borrow_mut().push(read));
    got.into_inner()
}

#[test]
fn the_last_list_stands_in_while_the_folder_is_away() {
    let (shop, pc) = (temp("shop"), temp("pc"));
    let (folder, kept) = (shop.join("Machines"), pc.join("kept.json"));
    std::fs::create_dir(&folder).unwrap();
    let at = folder.to_string_lossy().into_owned();
    let mut session = solidcraft_engine::Session::default();
    let machine = serde_json::json!({"based_on": "haas-vf-2ss", "name": "Second mill"});
    session.execute("cam.machines.save", &serde_json::json!({"folder": at, "machine": machine})).unwrap();

    let first = looks(&at, Some(&kept));
    assert_eq!(first.len(), 1, "nothing was kept yet");
    assert!(first[0].away.is_none() && !first[0].meanwhile);
    let list = first[0].list.clone().unwrap();
    assert!(list.machines.iter().any(|l| l.machine.name == "Second mill"));

    // The kept copy comes at once, then the folder's.
    let again = looks(&at, Some(&kept));
    assert_eq!(again.iter().map(|r| r.meanwhile).collect::<Vec<_>>(), [true, false]);
    std::fs::remove_dir_all(&folder).unwrap();
    let gone = looks(&at, Some(&kept)).pop().unwrap();
    assert!(gone.away.is_some());
    assert_eq!(gone.list, Some(list), "the last one read");
    // Another folder's copy is not this one's.
    let other = looks(&pc.join("other").to_string_lossy(), Some(&kept));
    assert!(other.len() == 1 && other[0].list.is_none() && other[0].away.is_some());
}
