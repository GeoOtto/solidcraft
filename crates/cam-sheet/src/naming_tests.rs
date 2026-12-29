//! Program names and folders for a ProShop job (proshop-project #14 and #8).

use super::*;

fn named(part: &str, op: u32, setup: &str) -> String {
    setup_program(part, op, setup, false).0.to_string()
}

#[test]
fn a_setup_posts_under_the_shops_standard_name() {
    assert_eq!(named("123456-5007-0010", 98, "OP98"), "123456-5007-0010_OP98-1A");
    assert_eq!(named("123456", 98, "Setup 1"), "123456_OP98-1A");
    assert_eq!(named("123456", 20, "OP20 rough"), "123456_OP20-1A");
    // The setup's own stage, revision and try are kept; a setup that only probes is stage 0.
    assert_eq!(named("1234-501.a", 50, "1234-501.a_OP50-2B"), "1234-501.a_OP50-2B");
    assert_eq!(named("1234-501.a", 60, "OP60B"), "1234-501.a_OP60-1B");
    assert_eq!(setup_program("1234-501.a", 50, "OP50", true).0.to_string(), "1234-501.a_OP50-0A");
    assert_eq!(named("1234-501.a", 50, "OP50 finish and probe"), "1234-501.a_OP50-1A");
    // A fixture's program keeps the part its own name gives.
    assert_eq!(named("1234-501.a", 10, "1234-501.a-FX50_OP10"), "1234-501.a-FX50_OP10-1A");
}

#[test]
fn an_ending_the_standard_cant_read_is_said_and_a_try_is_kept() {
    let (name, notes) = setup_program("P", 50, "OP50-1AX2", false);
    assert_eq!(name.to_string(), "P_OP50-1A");
    assert!(notes.iter().any(|n| n.contains("OP50-1AX2")), "{notes:?}");
    // A try is kept; the post marks it (`tries::try_line`).
    let (name, _) = setup_program("P", 50, "OP50-1ar3", false);
    assert_eq!(name.to_string(), "P_OP50-1AR3");
    assert!(setup_program("P", 50, "Setup 1", false).1.is_empty());
}

#[test]
fn the_part_comes_from_the_k_part_folder_else_the_jobs_part_number() {
    let gcode = r"K:\Current Projects\Acme\123456-5007-0010\G-Code";
    assert_eq!(part_for_name(Some(gcode), Some("ACM1-123456-5007-0010")).as_deref(), Some("123456-5007-0010"));
    assert_eq!(part_for_name(Some("/k/Acme/123456/G-Code/"), None).as_deref(), Some("123456"));
    assert_eq!(part_for_name(Some(r"K:\G-Code"), Some("P-1")).as_deref(), Some("P-1"));
    assert_eq!(part_for_name(Some(r"C:\programs"), Some("P-1")).as_deref(), Some("P-1"));
    assert_eq!(part_for_name(None, Some("  ")), None);
}

#[test]
fn cam_data_sits_beside_the_g_code_folder() {
    assert_eq!(cam_data_folder(r"K:\Current Projects\Acme\123456\G-Code").as_deref(), Some(r"K:\Current Projects\Acme\123456\CAM_Data"));
    assert_eq!(cam_data_folder("/k/Acme/123456/g-code/").as_deref(), Some("/k/Acme/123456/CAM_Data"));
    assert_eq!(cam_data_folder(r"\\server\k\123456\G-Code\").as_deref(), Some(r"\\server\k\123456\CAM_Data"));
    assert_eq!(cam_data_folder(r"K:\G-Code"), None);
    assert_eq!(cam_data_folder(r"K:\Acme\123456\Programs"), None);
}

#[test]
fn a_lettered_op_is_read_from_the_setups_name_and_has_its_own_folder() {
    let op = |op, letter: Option<&str>| JobOp { op, letter: letter.map(str::to_string), ..JobOp::default() };
    let job = JobContext {
        part_number: Some("ACM1-7501-201".into()),
        sheet_folder: Some(r"K:\Current Projects\Acme\7501-201\G-Code".into()),
        ops: vec![op(50, None), op(50, Some("A")), op(60, Some("a"))],
        ..JobContext::default()
    };
    let read = |name: &str, op| lettered_op(&job, name, op).map(JobOp::number);
    // The letter on the part (the customer's number or the shop's), or on the op.
    assert_eq!(read("7501-201.a_OP50-1A", None).as_deref(), Some("50.A"));
    assert_eq!(read("ACM1-7501-201.A_OP60-2B", Some(60)).as_deref(), Some("60.a"));
    assert_eq!(read("OP50.a", Some(50)).as_deref(), Some("50.A"));
    // The plain op, another letter, another part, a set op number that differs, a fixture's program.
    for (name, op) in [
        ("7501-201_OP50-1A", None),
        ("7501-201.b_OP50-1A", None),
        ("9999.a_OP50-1A", None),
        ("7501-201.a_OP50-1A", Some(60)),
        ("7501-201.a-FX50_OP50-1A", None),
        ("Setup 1", Some(50)),
    ] {
        let found = read(name, op);
        assert_eq!(found, None, "{name} {op:?}");
    }
    assert_eq!(op_folder_names(&job, 50, "OP50.a"), ["OP50.A", "7501-201.a_OP50"]);
    assert_eq!(op_folder_names(&job, 50, "OP50"), ["OP50", "7501-201_OP50"]);
    assert_eq!(part_with_letter("7501-201", "B").as_deref(), Some("7501-201.b"));
    assert_eq!(part_with_letter("7501-201.50", "b").as_deref(), Some("7501-201.50.b"), "a number is not a piece's letter");
    assert_eq!(part_with_letter("7501-201.a", "b"), None);
}

#[test]
fn an_op_folder_can_carry_the_part_like_its_program() {
    let job = |part: &str, folder: Option<&str>, letter: Option<&str>| JobContext {
        part_number: Some(part.into()),
        sheet_folder: folder.map(str::to_string),
        ops: letter.map(|l| JobOp { op: 50, letter: Some(l.into()), ..JobOp::default() }).into_iter().collect(),
        ..JobContext::default()
    };
    let part = |j: &JobContext, setup: &str| folder_names(j, 50, setup, true);
    // The part as the program has it; its revision, stage and try stay out.
    let k = job("ACM1-7501-201", Some(r"K:\Current Projects\Acme\7501-201\G-Code"), None);
    assert_eq!(part(&k, "7501-201_OP50-2BR3"), ["7501-201_OP50", "OP50"]);
    assert_eq!(part(&k, "Setup 1"), ["7501-201_OP50", "OP50"]);
    // A fixture's own program has its own folder.
    assert_eq!(part(&k, "7501-201-FX50_OP50-1A"), ["7501-201-FX50_OP50", "OP50"]);
    // Two pieces of a part never share one, also when the part's number ends in a letter already.
    assert_eq!(part(&job("7501-201", None, Some("B")), "OP50.b"), ["7501-201.b_OP50", "OP50.B"]);
    assert_eq!(part(&job("7501-201.a", None, Some("B")), "OP50.b"), ["7501-201.a_OP50.B", "OP50.B"]);
    // Characters Windows refuses, and no part at all.
    assert_eq!(part(&job("7501/201", None, None), "OP50"), ["7501-201_OP50", "OP50"]);
    assert_eq!(part(&job(" ", None, None), "OP50"), ["OP50", "OP50"]);
}

#[test]
fn a_design_is_named_for_the_part_and_its_revision() {
    assert_eq!(design_name("7501-201", Some("B")), "7501-201_Rev_B");
    assert_eq!(design_name("7501-201", Some(" rev. B ")), "7501-201_Rev_B");
    assert_eq!(design_name("7501-201", Some("Revised")), "7501-201_Rev_Revised");
    assert_eq!(design_name("7501-201", Some("A/B")), "7501-201_Rev_A-B");
    assert_eq!(design_name("7501-201", Some("-")), "7501-201_Rev_-");
    // Not known: the part alone, as before.
    assert_eq!([design_name("7501-201", None), design_name("7501-201", Some("  "))], ["7501-201", "7501-201"]);
}

#[test]
fn a_design_of_another_revision_is_told_by_its_name() {
    let other = |stem: &str, rev: Option<&str>| names_another_rev(stem, "7501-201", rev);
    assert!(other("7501-201_Rev_B", Some("C")) && other("7501-201_rev_b (2)", Some("C")) && other("7501-201_Rev_AB", Some("A")));
    assert!(!other("7501-201_Rev_B", Some("b")) && !other("7501-201_Rev_B (2)", Some("B")) && !other("7501-201_Rev_B fixture", Some("B")));
    // A revision that starts like the job's is another one, either way round.
    for (named, job) in [("A-1", "A"), ("A.1", "A"), ("A-B", "A"), ("A", "A-1"), ("A", "A.1"), ("A", "A/B")] {
        assert!(other(&format!("7501-201_Rev_{named}"), Some(job)), "{named} for {job}");
    }
    assert!(!other("7501-201_Rev_A-B", Some("A/B")) && !other("7501-201_Rev_A-1 (2)", Some("A-1")));
    // It says nothing of its revision, the job doesn't either, or it is another part's.
    assert!(!other("7501-201", Some("C")) && !other("7501-201_Rev_B", None) && !other("7501-2010_Rev_B", Some("C")) && !other("75", Some("C")));
}
