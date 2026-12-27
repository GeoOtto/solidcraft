//! Posted programs are filed without ever writing over a different one.

use std::path::PathBuf;

use super::*;

fn op_folder(name: &str) -> (PathBuf, PathBuf) {
    let root = std::env::temp_dir().join(format!("solidcraft-filing-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let op = root.join("G-Code").join("OP50");
    std::fs::create_dir_all(&op).unwrap();
    (root, op)
}

fn names(folder: &Path) -> Vec<String> {
    let mut n = listing(folder).unwrap();
    n.sort();
    n
}

#[test]
fn a_different_program_of_the_same_name_goes_to_the_archive_and_the_same_one_changes_nothing() {
    let (root, op) = op_folder("replace");
    let name = "1234-501.a_OP50-1A.nc".to_string();
    assert!(file_programs(Some(50), &op, &[(name.clone(), "FIRST")]).unwrap().is_empty());
    // Posted again unchanged: nothing moves.
    assert!(file_programs(Some(50), &op, &[(name.clone(), "FIRST")]).unwrap().is_empty());
    let archive = root.join("G-Code").join("Archive G-code");
    assert!(!archive.exists());
    // Posted different: the old one is in the archive, the new one alone in the op's folder.
    let notes = file_programs(Some(50), &op, &[(name.clone(), "SECOND")]).unwrap();
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert_eq!(names(&op), vec![name.clone()]);
    assert_eq!(std::fs::read_to_string(op.join(&name)).unwrap(), "SECOND");
    let kept = names(&archive);
    assert!(kept.len() == 1 && kept[0].starts_with("OP50 1234-501.a_OP50-1A (replaced "), "{kept:?}");
    assert_eq!(std::fs::read_to_string(archive.join(&kept[0])).unwrap(), "FIRST");
    // Again within the minute: both old ones are kept.
    file_programs(Some(50), &op, &[(name, "THIRD")]).unwrap();
    assert_eq!(names(&archive).len(), 2);
    // More than a line has Windows line ends, as the shop's other programs, and is known again.
    let two = [("P2_OP50-1A.nc".to_string(), "FIRST\nSECOND\n")];
    for _ in 0..2 {
        assert!(file_programs(Some(50), &op, &two).unwrap().is_empty());
        assert_eq!(std::fs::read(op.join(&two[0].0)).unwrap(), b"FIRST\r\nSECOND\r\n");
    }
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn a_program_that_cant_be_archived_stays_where_it_was() {
    let (root, op) = op_folder("stuck");
    let name = "P_OP50-1A.nc".to_string();
    file_programs(Some(50), &op, &[(name.clone(), "FIRST")]).unwrap();
    // The archive's name is taken by a file, so nothing can be moved into it.
    std::fs::write(root.join("G-Code").join("Archive G-code"), "x").unwrap();
    assert!(file_programs(Some(50), &op, &[(name.clone(), "SECOND")]).is_err());
    assert_eq!(names(&op), vec![name.clone()], "no staged file is left");
    assert_eq!(std::fs::read_to_string(op.join(&name)).unwrap(), "FIRST");
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn a_program_outside_an_op_folder_has_its_archive_beside_it() {
    let (root, op) = op_folder("beside");
    let name = "P.nc".to_string();
    for folder in ["loose", "OPEN JOBS", "No op number", "OP60.a"] {
        let folder = op.with_file_name(folder);
        std::fs::create_dir_all(&folder).unwrap();
        file_programs(None, &folder, &[(name.clone(), "FIRST")]).unwrap();
        file_programs(None, &folder, &[(name.clone(), "SECOND")]).unwrap();
    }
    let kept = |folder: PathBuf| names(&folder.join("Archive G-code")).len();
    let gcode = root.join("G-Code");
    assert_eq!((kept(gcode.join("loose")), kept(gcode.join("OPEN JOBS")), kept(gcode)), (1, 1, 2));
    std::fs::remove_dir_all(&root).unwrap();
}
