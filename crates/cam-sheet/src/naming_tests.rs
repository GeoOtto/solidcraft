//! Program names and folders for a ProShop job (proshop-project #14 and #8).

use super::*;

fn named(part: &str, op: u32, setup: &str) -> String {
    setup_program(part, op, setup, false).0.to_string()
}

#[test]
fn a_setup_posts_under_the_shops_standard_name() {
    assert_eq!(named("102936-1007-0010", 98, "OP98"), "102936-1007-0010_OP98-1A");
    assert_eq!(named("102936", 98, "Setup 1"), "102936_OP98-1A");
    assert_eq!(named("102936", 20, "OP20 rough"), "102936_OP20-1A");
    // The setup's own stage, revision and try are kept; a setup that only probes is stage 0.
    assert_eq!(named("7501-201.a", 50, "7501-201.a_OP50-2B"), "7501-201.a_OP50-2B");
    assert_eq!(named("7501-201.a", 60, "OP60B"), "7501-201.a_OP60-1B");
    assert_eq!(setup_program("7501-201.a", 50, "OP50", true).0.to_string(), "7501-201.a_OP50-0A");
    assert_eq!(named("7501-201.a", 50, "OP50 finish and probe"), "7501-201.a_OP50-1A");
    // A fixture's program keeps the part its own name gives.
    assert_eq!(named("7501-201.a", 10, "7501-201.a-FX50_OP10"), "7501-201.a-FX50_OP10-1A");
}

#[test]
fn an_ending_the_standard_cant_read_and_a_try_are_said() {
    let (name, notes) = setup_program("P", 50, "OP50-1AX2", false);
    assert_eq!(name.to_string(), "P_OP50-1A");
    assert!(notes.iter().any(|n| n.contains("OP50-1AX2")), "{notes:?}");
    let (name, notes) = setup_program("P", 50, "OP50-1ar3", false);
    assert_eq!(name.to_string(), "P_OP50-1AR3");
    assert!(notes.iter().any(|n| n.contains("must not run production")), "{notes:?}");
    assert!(setup_program("P", 50, "Setup 1", false).1.is_empty());
}

#[test]
fn the_part_comes_from_the_k_part_folder_else_the_jobs_part_number() {
    let gcode = r"K:\Current Projects\Falcon\102936-1007-0010\G-Code";
    assert_eq!(part_for_name(Some(gcode), Some("FAL1-102936-1007-0010")).as_deref(), Some("102936-1007-0010"));
    assert_eq!(part_for_name(Some("/k/Falcon/102936/G-Code/"), None).as_deref(), Some("102936"));
    assert_eq!(part_for_name(Some(r"K:\G-Code"), Some("P-1")).as_deref(), Some("P-1"));
    assert_eq!(part_for_name(Some(r"C:\programs"), Some("P-1")).as_deref(), Some("P-1"));
    assert_eq!(part_for_name(None, Some("  ")), None);
}

#[test]
fn cam_data_sits_beside_the_g_code_folder() {
    assert_eq!(cam_data_folder(r"K:\Current Projects\Falcon\102936\G-Code").as_deref(), Some(r"K:\Current Projects\Falcon\102936\CAM_Data"));
    assert_eq!(cam_data_folder("/k/Falcon/102936/g-code/").as_deref(), Some("/k/Falcon/102936/CAM_Data"));
    assert_eq!(cam_data_folder(r"\\server\k\102936\G-Code\").as_deref(), Some(r"\\server\k\102936\CAM_Data"));
    assert_eq!(cam_data_folder(r"K:\G-Code"), None);
    assert_eq!(cam_data_folder(r"K:\Falcon\102936\Programs"), None);
}
