//! Program names, numbers and filing by the shop's standard (CNC program names rev F). The
//! examples are the standard's own and those ProShop's setup-name rule is tested on, written out
//! by hand.

use solidcraft_cam_sheet::filing::{
    ARCHIVE_FOLDER, FileStep, ProgramName, Stamp, archive_name, file_stem, filing_plan, find_archive_folder, is_fixture_program, job_numbers,
    o_number, o_word, parse_program_name, program_files, staged_name, up_to_op, with_stage,
};

fn name(text: &str) -> ProgramName {
    let p = parse_program_name(text);
    p.name.unwrap_or_else(|| panic!("{text} reads: {:?}", p.warnings))
}

fn parts(text: &str) -> (String, String, Option<u32>, String, Option<(char, u32)>) {
    let n = name(text);
    (n.part, n.op, n.stage, n.rev, n.try_mark)
}

#[test]
fn names_in_the_standard() {
    assert_eq!(parts("1234-501.a_OP50-2B"), ("1234-501.a".into(), "50".into(), Some(2), "B".into(), None));
    assert_eq!(parts("00STD-4800-0004_OP50-1A"), ("00STD-4800-0004".into(), "50".into(), Some(1), "A".into(), None));
    assert_eq!(parts("x_OP50-1AR3"), ("x".into(), "50".into(), Some(1), "A".into(), Some(('R', 3))));
    // A trailing number makes the letter before it the try's: revision D, rough try 2.
    assert_eq!(parts("x_OP50-1DR2"), ("x".into(), "50".into(), Some(1), "D".into(), Some(('R', 2))));
    assert_eq!(parts("x_OP50-1D"), ("x".into(), "50".into(), Some(1), "D".into(), None));
    assert_eq!(parts("x_OP50-0"), ("x".into(), "50".into(), Some(0), String::new(), None));
    assert_eq!(parts("x_OP50-1AA"), ("x".into(), "50".into(), Some(1), "AA".into(), None));
    // George's own name, written lower case: the try is kept and written upper case.
    let n = name("00STD-4800-0004_OP50-1aT1");
    assert_eq!((n.rev.as_str(), n.try_mark), ("A", Some(('T', 1))));
    assert_eq!(n.to_string(), "00STD-4800-0004_OP50-1AT1");
    // Leading zeros and a space after OP.
    assert_eq!(name("x_op 050-1A").to_string(), "x_OP50-1A");
    // Text after the name (a space or underscore) is not the ending.
    assert_eq!(parts("x_OP50 top side").1, "50");
    assert_eq!(parts("x_OP40.b-1A").1, "40.B");
}

#[test]
fn endings_outside_the_standard_are_named_not_cut_back() {
    for bad in ["x_OP50-1AX2", "x_OP50-1ABCD", "x_OP50-1AT", "x_OP50-1A2B", "x_OP50-A"] {
        let p = parse_program_name(bad);
        assert_eq!(p.name, None, "{bad}");
        assert!(p.warnings[0].contains("not in the shop's naming standard"), "{bad}: {:?}", p.warnings);
    }
    let p = parse_program_name("bracket rough");
    assert_eq!(p.name, None);
    assert!(p.warnings[0].contains("no OP number"));
}

#[test]
fn warnings_for_tries_and_missing_pieces() {
    let p = parse_program_name("x_OP50-1AR3");
    assert!(p.warnings.iter().any(|w| w.contains("must not run production")));
    let p = parse_program_name("OP50A");
    assert!(p.warnings.iter().any(|w| w.contains("no part number")));
    assert!(parse_program_name("1234-501.a_OP50-2B").warnings.is_empty());
}

/// O + op x 100 + stage, five digits; no stage is 1.
#[test]
fn program_numbers_by_georges_rule() {
    assert_eq!(o_number("50", Some(0)).map(o_word), Ok("O05000".into()));
    assert_eq!(o_number("50", Some(1)).map(o_word), Ok("O05001".into()));
    assert_eq!(o_number("50", Some(2)).map(o_word), Ok("O05002".into()));
    assert_eq!(o_number("110", Some(1)).map(o_word), Ok("O11001".into()));
    assert_eq!(o_number("50", None).map(o_word), Ok("O05001".into()));
    // A fixture uses its own op: FX50_OP10-1A.
    let fx = name("1234-501.a-FX50_OP10-1A");
    assert_eq!(o_number(&fx.op, fx.stage).map(o_word), Ok("O01001".into()));
    // Flagged, never cut short (ProShop issue #14).
    assert!(o_number("1000", Some(1)).expect_err("too big").contains("set it by hand"));
    assert!(o_number("40.B", Some(1)).is_err());
    assert!(o_number("50", Some(100)).is_err());
    assert!(o_number("99999999999", Some(1)).is_err());
}

/// Ops 90 to 99 number in the 8000s, never the 9000s (George, 2026-12-22).
#[test]
fn ops_90_to_99_number_in_the_8000s() {
    assert_eq!(o_number("98", Some(1)).map(o_word), Ok("O08981".into()));
    assert_eq!(o_number("98", Some(0)).map(o_word), Ok("O08980".into()));
    assert_eq!(o_number("90", Some(1)).map(o_word), Ok("O08901".into()));
    assert_eq!(o_number("89", Some(1)).map(o_word), Ok("O08901".into()));
    assert_eq!(o_number("99", Some(9)).map(o_word), Ok("O08999".into()));
    assert_eq!(o_number("100", Some(1)).map(o_word), Ok("O10001".into()));
    assert!(o_number("98", Some(10)).expect_err("no room").contains("OP98-10"));
}

/// No two programs of a job share a number, whichever setup posts first.
#[test]
fn a_jobs_programs_never_share_a_number() {
    // OP89-1 and OP90-1 both read O08901; OP89-2 keeps its own.
    assert_eq!(job_numbers(&[(8901, 1), (8901, 1), (8902, 1)]), vec![vec![8901], vec![8903], vec![8902]]);
    // OP50-1 with a hand-loaded tool and a program after it, beside OP50-2 with one of its own.
    assert_eq!(job_numbers(&[(5001, 3), (5002, 2)]), vec![vec![5001, 5003, 5004], vec![5002, 5005]]);
    // Full to 8999: the next free one is below, never in the 9000s or past them.
    assert_eq!(job_numbers(&[(8999, 2)]), vec![vec![8999, 8998]]);
    assert_eq!(job_numbers(&[(9500, 1), (10001, 2)]), vec![vec![8999], vec![10001, 10002]]);
    assert_eq!(job_numbers(&[]), Vec::<Vec<u32>>::new());
}

#[test]
fn fixture_programs() {
    assert!(is_fixture_program("1234-501.a-FX50_OP10-1A"));
    assert!(is_fixture_program("1234-501.a-FX50.2_OP10-1A"));
    assert!(is_fixture_program("FX-0123_OP10A"));
    assert!(is_fixture_program("vise Fixture plate OP10"));
    assert!(!is_fixture_program("1234-501.a_OP50-2B"));
    assert!(!is_fixture_program("FXA-200_OP50-1A"), "FX inside a word is not the mark");
    assert!(!is_fixture_program("x_OP50-1A FX"), "a mark after the op is not the fixture's");
}

#[test]
fn safe_file_stems() {
    assert_eq!(file_stem("1234-501.a_OP50-2B"), Some("1234-501.a_OP50-2B".into()));
    assert_eq!(file_stem("zz M7/a#1_OP50-1A"), Some("zz M7-a#1_OP50-1A".into()));
    assert_eq!(file_stem("..\\x:OP50."), Some("..-x-OP50".into()));
    assert_eq!(file_stem("CON"), Some("program CON".into()));
    assert_eq!(file_stem("  ..  "), None);
    assert_eq!(file_stem(&"9".repeat(300)).map(|s| s.chars().count()), Some(120));
}

const WHEN: Stamp = Stamp { year: 2026, month: 12, day: 6, hour: 15, minute: 30 };

#[test]
fn archive_and_staged_names() {
    assert_eq!(archive_name("50", "x_OP50-1A.nc", WHEN, &[]), "OP50 x_OP50-1A (replaced 2026-12-06 1530).nc");
    let taken = vec!["op50 x_OP50-1A (replaced 2026-12-06 1530).NC".to_string()];
    assert_eq!(archive_name("50", "x_OP50-1A.nc", WHEN, &taken), "OP50 x_OP50-1A (replaced 2026-12-06 1530) (2).nc");
    assert_eq!(archive_name("50", "x_OP50-1A.sheet.json", WHEN, &[]), "OP50 x_OP50-1A.sheet (replaced 2026-12-06 1530).json");
    assert_eq!(staged_name("x_OP50-1A.nc", &[]), "x_OP50-1A.new.nc");
    assert_eq!(staged_name("x_OP50-1A.nc", &["X_OP50-1A.NEW.nc".into()]), "x_OP50-1A.new (2).nc");
    assert_eq!(find_archive_folder(&["OP50".into(), " archive g-code".into()]), Some(" archive g-code".into()));
    assert_eq!(find_archive_folder(&["OP50".into()]), None);
}

fn s(v: &[&str]) -> Vec<String> {
    v.iter().map(|x| x.to_string()).collect()
}

#[test]
fn filing_a_new_program_and_its_sheet() {
    let plan = filing_plan("50", &s(&["x_OP50-1A.nc", "x_OP50-1A.sheet.json"]), &[], &s(&["Archive G-code", "OP40"]), &[], WHEN);
    assert_eq!(plan.archive_folder, "Archive G-code");
    assert!(!plan.make_archive);
    assert_eq!(plan.steps, vec![FileStep::New { file: "x_OP50-1A.nc".into() }, FileStep::New { file: "x_OP50-1A.sheet.json".into() }]);
}

/// The old program is archived, never overwritten in place, whether it came from an earlier post
/// or was edited by hand since (Vera, plan check): the plan does not look at its bytes, and only
/// a byte-for-byte identical file is left alone by the caller.
#[test]
fn replacing_archives_the_old_file() {
    let plan = filing_plan("50", &s(&["x_OP50-1A.nc"]), &s(&["X_OP50-1A.NC", "notes.txt"]), &s(&["OP50"]), &[], WHEN);
    assert!(plan.make_archive);
    assert_eq!(plan.archive_folder, ARCHIVE_FOLDER);
    assert_eq!(
        plan.steps,
        vec![FileStep::Replace {
            file: "X_OP50-1A.NC".into(),
            staged: "X_OP50-1A.new.NC".into(),
            archived: "OP50 X_OP50-1A (replaced 2026-12-06 1530).NC".into(),
        }]
    );
}

/// Two replaces in one minute: the second archived copy gets " (2)", and the staged names differ.
#[test]
fn two_replaces_in_one_minute() {
    let archive = s(&["OP50 x_OP50-1A (replaced 2026-12-06 1530).nc"]);
    let plan = filing_plan("50", &s(&["x_OP50-1A.nc"]), &s(&["x_OP50-1A.nc", "x_OP50-1A.new.nc"]), &s(&["Archive G-code"]), &archive, WHEN);
    assert_eq!(
        plan.steps,
        vec![FileStep::Replace {
            file: "x_OP50-1A.nc".into(),
            staged: "x_OP50-1A.new (2).nc".into(),
            archived: "OP50 x_OP50-1A (replaced 2026-12-06 1530) (2).nc".into(),
        }]
    );
}

/// One file asked for twice (ignoring case) is written once, never twice to one name (Vera, #118).
#[test]
fn a_name_given_twice_is_filed_once() {
    let plan = filing_plan("50", &s(&["x_OP50-1A.nc", "X_OP50-1A.NC", "x_OP50-1A.sheet.json"]), &[], &s(&["Archive G-code"]), &[], WHEN);
    assert_eq!(plan.steps, vec![FileStep::New { file: "x_OP50-1A.nc".into() }, FileStep::New { file: "x_OP50-1A.sheet.json".into() }]);
    assert_eq!(plan.warnings, vec!["X_OP50-1A.NC was given twice, so it is filed once".to_string()]);
    let plan = filing_plan("50", &s(&["x_OP50-1A.nc", "x_OP50-1A.nc"]), &s(&["x_OP50-1A.nc"]), &s(&["Archive G-code"]), &[], WHEN);
    assert_eq!(plan.steps.len(), 1, "one replace, one archived copy");
}

/// What is implied is written only where the name said it, and both ways are one program.
#[test]
fn a_name_is_written_the_way_it_was_read() {
    for text in ["x_OP50", "x_OP50A", "x_OP50-1", "x_OP50-1A", "x_OP50R1", "x_OP50-1AR1", "x_OP50B", "x_OP50-2", "x_OP50-0", "x_OP40.B-1R1"] {
        assert_eq!(name(text).to_string(), text);
    }
    assert!(name("x_OP50").is(&name("X_OP50-1A")) && name("x_OP50R1").is(&name("x_OP50-1AR1")));
    for other in ["x_OP50-2", "x_OP50-0", "x_OP50B", "x_OP50R1", "x_OP60", "y_OP50"] {
        assert!(!name("x_OP50").is(&name(other)), "{other}");
    }
    let lettered = solidcraft_cam_sheet::filing::ProgramName { spelled: Default::default(), ..name("x_OP40.B-1AR1") };
    assert!(name(&lettered.to_string()).is(&lettered), "{lettered}");
}

/// OP50 into OP50-1 and OP50-2: only the part number is put in.
#[test]
fn a_part_number_goes_in_after_the_op() {
    for (typed, with, up_to) in [
        ("OP50", Some("OP50-1"), "OP50"),
        ("OP50 rough", Some("OP50-1 rough"), "OP50"),
        ("123456-7001-0020_OP98B", Some("123456-7001-0020_OP98-1B"), "123456-7001-0020_OP98"),
        ("1234-501.a_op40", Some("1234-501.a_op40-1"), "1234-501.a_op40"),
        ("OP50-2A", None, "OP50"),
    ] {
        assert_eq!((with_stage(typed, 1).as_deref(), up_to_op(typed).as_deref()), (with, Some(up_to)), "{typed}");
    }
    assert_eq!((with_stage("Side 1", 1), up_to_op("Side 1")), (None, None));
}

#[test]
fn hostile_names_never_panic() {
    for t in ["", "OP", "_OP", "OP-", "x_OP50-", "x_OP50-99999999999A", "ÖP50", "x_OP5\u{0}0", &"OP1".repeat(500), "x_OP50-1Ä", "x_OP50.-1A"] {
        let _ = parse_program_name(t);
        let _ = is_fixture_program(t);
        let _ = file_stem(t);
        let _ = archive_name("50", t, WHEN, &[]);
    }
}

#[test]
fn a_program_and_its_sheet_side_by_side() {
    assert_eq!(program_files("1234-501.a_OP50-2B", "nc"), Some(("1234-501.a_OP50-2B.nc".into(), "1234-501.a_OP50-2B.sheet.json".into())));
    assert_eq!(program_files("x_OP50-1A", ".eia"), Some(("x_OP50-1A.eia".into(), "x_OP50-1A.sheet.json".into())));
    assert_eq!(program_files("x_OP50-1A", "../"), None);
    assert_eq!(program_files("..", "nc"), None);
}
