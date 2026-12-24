//! The SolidCraft side of the shop's Open Work Order, open-part and Name Setups commands.

use solidcraft_cam_sheet::open::{
    FolderMatch, PartFolder, PlannedHold, Rename, SetupNow, find_part_folder, newest_design, planned_setups, propose_setup_names,
};
use solidcraft_cam_sheet::{JobContext, take_job_args};

fn args(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

#[test]
fn job_link_and_op_names_are_taken_and_checked() {
    let (job, rest) = take_job_args(args(&[
        "--job-link",
        "https://shop.example.com/procnc/workorders/26-1177",
        "--op-name",
        "OP40=DT Dovetail",
        "--op-name=50=Mill",
        "part.step",
    ]))
    .expect("taken");
    assert_eq!(rest, vec!["part.step".to_string()]);
    assert_eq!(job.link.as_deref(), Some("https://shop.example.com/procnc/workorders/26-1177"));
    assert_eq!(job.link_host(), Some("shop.example.com"));
    assert_eq!(job.op_names.len(), 2);
    assert_eq!((job.op_names[0].op, job.op_names[0].name.as_str()), (40, "DT Dovetail"));
    // A user name in front of the host only misleads, so it is refused (Vera, #202).
    assert!(take_job_args(args(&["--job-link", "https://good.example.com@evil.example.net/x"])).expect_err("user@").contains("user name"));
    let (job, _) = take_job_args(args(&["--job-link", "https://shop.example.com/a?b=c@d"])).expect("an @ after the host is fine");
    assert_eq!(job.link_host(), Some("shop.example.com"));
    for bad in ["file:///C:/x", "javascript:alert(1)", "https://", "https://a b", "https://a\u{7}b", "ftp://x"] {
        assert!(take_job_args(args(&["--job-link", bad])).is_err(), "{bad}");
    }
    assert!(take_job_args(args(&["--job-link", &format!("https://x/{}", "a".repeat(3000))])).is_err());
    assert!(take_job_args(args(&["--job-link", "https://a", "--job-link", "https://b"])).expect_err("twice").contains("twice"));
    for bad in ["40", "x=DT", "40=", &format!("40={}", "d".repeat(200)), "40=a\u{0}b"] {
        assert!(take_job_args(args(&["--op-name", bad])).is_err(), "{bad}");
    }
    assert!(take_job_args(args(&["--op-name", "40=DT", "--op-name", "OP40=Saw"])).expect_err("twice").contains("OP40"));
}

/// The link is never written anywhere: not the sheet's job, not a saved design (Vera, #201).
#[test]
fn the_job_link_is_never_saved() {
    let (job, _) = take_job_args(args(&["--job-link", "https://shop.example.com/wo/1", "--part", "P"])).expect("taken");
    let text = serde_json::to_string(&job).expect("json");
    assert!(!text.contains("shop.example.com"), "{text}");
    let back: JobContext =
        serde_json::from_str(r#"{"work_order":null,"part_number":"P","revision":null,"op_number":null,"sheet_folder":null,"link":"https://evil"}"#)
            .expect("read");
    assert_eq!(back.link, None);
}

fn pf(customer: &str, folder: &str) -> PartFolder {
    PartFolder { customer: customer.into(), folder: folder.into() }
}

#[test]
fn part_folders_by_the_filers_rule() {
    let listing = vec![
        pf("ACME", "9-99999-04"),
        pf("ACME", "9-99999-04 A"),
        pf("TP Co", "TP-1000 (ProShop Import)"),
        pf("TP Co", "TP-100"),
        pf("Beta", "X-1"),
        pf("Gamma", "x-1"),
    ];
    assert_eq!(find_part_folder("9-99999-04", &listing), Ok(FolderMatch::One(pf("ACME", "9-99999-04"))));
    assert_eq!(find_part_folder("9-99999-04 a", &listing), Ok(FolderMatch::One(pf("ACME", "9-99999-04 A"))));
    assert_eq!(find_part_folder("TP-1000", &listing), Ok(FolderMatch::One(pf("TP Co", "TP-1000 (ProShop Import)"))));
    assert_eq!(find_part_folder("TP-100", &listing), Ok(FolderMatch::One(pf("TP Co", "TP-100"))));
    // The same part under two customers: both listed, nothing guessed.
    assert_eq!(find_part_folder(" X-1 ", &listing), Ok(FolderMatch::Several(vec![pf("Beta", "X-1"), pf("Gamma", "x-1")])));
    assert_eq!(find_part_folder("NOPE", &listing), Ok(FolderMatch::None));
    for bad in ["", "..", "a/b", "a\\b", "C:x", "..\\..\\Windows", "a\u{0}", &"9".repeat(65)] {
        assert!(find_part_folder(bad, &listing).is_err(), "{bad:?}");
    }
}

#[test]
fn the_newest_design_is_opened() {
    let listing = vec![("old.sc".to_string(), 100), ("part.step".to_string(), 900), ("New.SC".to_string(), 500), ("notes.txt".to_string(), 999)];
    assert_eq!(newest_design(&listing).map(|(n, t)| (n.as_str(), *t)), Some(("New.SC", 500)));
    assert_eq!(newest_design(&[("a.step".to_string(), 1)]), None);
}

fn job(part: Option<&str>, machine_ops: &[u32], op_names: &[&str]) -> JobContext {
    let mut a = Vec::new();
    if let Some(p) = part {
        a.extend(args(&["--part", p]));
    }
    for op in machine_ops {
        a.extend(args(&["--machine", &format!("OP{op}=VM-05")]));
    }
    for o in op_names {
        a.extend(args(&["--op-name", o]));
    }
    take_job_args(a).expect("job").0
}

fn setups(names: &[&str]) -> Vec<SetupNow> {
    names.iter().enumerate().map(|(i, n)| SetupNow { id: format!("s{i}"), name: n.to_string(), op_number: None }).collect()
}

#[test]
fn name_setups_from_the_jobs_ops() {
    // A dovetail op on the saw (no machine) still gets a setup, first; then the CNC ops.
    let j = job(Some("1234-501.a"), &[50, 60], &["OP40=DT on saw", "OP30=Saw cut"]);
    let p = propose_setup_names(&j, &setups(&["Setup1", "Setup2", "Setup3", "Setup4"]));
    assert_eq!(
        p.renames,
        vec![
            Rename { setup_id: "s0".into(), from: "Setup1".into(), to: "1234-501.a_OP40-1A".into(), op: 40 },
            Rename { setup_id: "s1".into(), from: "Setup2".into(), to: "1234-501.a_OP50-1A".into(), op: 50 },
            Rename { setup_id: "s2".into(), from: "Setup3".into(), to: "1234-501.a_OP60-1A".into(), op: 60 },
        ]
    );
    assert_eq!(p.left_alone, vec![("Setup4".to_string(), "no op left for it on the Work Order".to_string())]);
}

/// A setup named for an op keeps its name, and an earlier unnamed setup never takes that op;
/// a fixture setup is never touched.
#[test]
fn named_and_fixture_setups_are_left_alone() {
    let j = job(Some("P"), &[50, 60], &[]);
    let p = propose_setup_names(&j, &setups(&["Setup1", "P_OP50-2B", "P-FX50_OP10-1A"]));
    assert_eq!(p.renames, vec![Rename { setup_id: "s0".into(), from: "Setup1".into(), to: "P_OP60-1A".into(), op: 60 }]);
    assert_eq!(
        p.left_alone,
        vec![("P_OP50-2B".to_string(), "already named for OP50".to_string()), ("P-FX50_OP10-1A".to_string(), "a fixture program".to_string())]
    );
    let none = propose_setup_names(&job(None, &[50], &[]), &setups(&["Setup1"]));
    assert!(none.renames.is_empty() && none.left_alone[0].1.contains("no part number"));
}

/// A job for `part` with these `ops` rows from a job file.
fn job_with(part: &str, ops: &[&str]) -> JobContext {
    use solidcraft_cam_sheet::job_file::{from_json, merge_into};
    let mut j = JobContext::default();
    let file = format!(r#"{{"format": "solidcraft-job", "version": 1, "part": {{"number": "{part}"}}, "ops": [{}]}}"#, ops.join(","));
    merge_into(&mut j, from_json(&file).unwrap(), None).unwrap();
    j
}

fn cut(op: &str) -> String {
    format!(r#"{{"op": "{op}", "machining": true, "resource": "VF-2SS"}}"#)
}

fn names(j: &JobContext, s: &[SetupNow]) -> Vec<String> {
    propose_setup_names(j, s).renames.into_iter().map(|r| r.to).collect()
}

/// OP50.a is a separate piece: its letter goes on the part, in lower case, and it comes after OP50
/// (George, 2026-12-24, proshop-project #27).
#[test]
fn an_op_with_a_letter_puts_it_on_the_part() {
    let three = setups(&["Setup1", "Setup2", "Setup3"]);
    let j = job_with("P", &[&cut("60"), &cut("50.B"), &cut("50")]);
    assert_eq!(names(&j, &three), ["P_OP50-1A", "P.b_OP50-1A", "P_OP60-1A"]);
    assert!(!j.notes.iter().any(|n| n.contains("50")), "{:?}", j.notes);
    // Named already, on the part or on the op, or set for OP50 too: kept, and offered to no other.
    let mut some = setups(&["Setup1", "p.B_OP50-1A", "Setup3"]);
    assert_eq!(names(&j, &some), ["P_OP50-1A", "P_OP60-1A"]);
    some[1].op_number = Some(50);
    assert_eq!(names(&j, &some), ["P_OP50-1A", "P_OP60-1A"]);
    assert_eq!(propose_setup_names(&j, &some).left_alone, [("p.B_OP50-1A".to_string(), "already set for OP50.B".to_string())]);
    assert_eq!(names(&j, &setups(&["Setup1", "P_OP50.b-1A", "Setup3"])), ["P_OP50-1A", "P_OP60-1A"]);
    // Set for OP50 where only OP50.a is planned: that one's, so no other setup gets it.
    let mut rough = setups(&["Rough", "Setup2"]);
    rough[0].op_number = Some(50);
    assert_eq!(names(&job_with("P", &[&cut("50.a"), &cut("60")]), &rough), ["P_OP60-1A"]);
    // One that is not cut on a machine names nothing.
    let deburr = r#"{"op": "60.a", "machining": false, "resource": "BENCH"}"#;
    assert_eq!(names(&job_with("P", &[&cut("50"), deburr, &cut("70")]), &three), ["P_OP50-1A", "P_OP70-1A"]);
}

/// A part that is one piece already (`P.a`) gets no second letter: OP50.b's setup is left to the
/// person, and is not handed to OP60 (Verify Vera, #775).
#[test]
fn a_part_that_ends_in_a_letter_leaves_a_lettered_op_to_the_person() {
    let three = setups(&["Setup1", "Setup2", "Setup3"]);
    let j = job_with("P-1.a", &[&cut("50"), &cut("50.b"), &cut("60")]);
    assert_eq!(names(&j, &three), ["P-1.a_OP50-1A"]);
    let left = propose_setup_names(&j, &three).left_alone;
    assert!(left.len() == 2 && left.iter().all(|(_, why)| why.contains("OP50.b comes next")), "{left:?}");
    // Named by hand, the next one is OP60 again.
    assert_eq!(names(&j, &setups(&["Setup1", "P-1.a_OP50.B-1A", "Setup3"])), ["P-1.a_OP50-1A", "P-1.a_OP60-1A"]);
}

/// A setup already set for an OP number keeps its name, whatever it is called, and its op is
/// never given to another setup (plan #201).
#[test]
fn a_setup_set_for_an_op_is_left_alone() {
    let j = job(Some("P"), &[50, 60], &[]);
    let mut s = setups(&["Setup1", "Roughing"]);
    s[1].op_number = Some(50);
    let p = propose_setup_names(&j, &s);
    assert_eq!(p.renames, vec![Rename { setup_id: "s0".into(), from: "Setup1".into(), to: "P_OP60-1A".into(), op: 60 }]);
    assert_eq!(p.left_alone, vec![("Roughing".to_string(), "already set for OP50".to_string())]);
}

fn job_file(ops: &str) -> JobContext {
    use solidcraft_cam_sheet::job_file::{from_json, merge_into};
    let mut j = JobContext::default();
    let file = format!(r#"{{"format": "solidcraft-job", "version": 1, "part": {{"number": "P"}}, "ops": [{ops}]}}"#);
    merge_into(&mut j, from_json(&file).unwrap(), None).unwrap();
    j
}

const FIVE_OPS: &str = r#"{"op": 100, "description": "Final inspection", "machining": false, "resource": "BENCH"},
    {"op": 60, "description": "Side 2", "machining": true, "resource": "C-Small"},
    {"op": 40, "description": "DT Dovetail", "machining": false},
    {"op": 50, "description": "Side 1", "resource": "C-05"},
    {"op": 30, "description": "Saw", "machining": false}"#;

#[test]
fn setups_are_planned_for_the_machining_ops_in_op_order() {
    let rows = planned_setups(&job_file(FIVE_OPS), &[]);
    let read: Vec<_> = rows.iter().map(|r| (r.number.as_str(), r.name.as_deref().unwrap(), r.resource.as_deref())).collect();
    assert_eq!(read, [("40", "P_OP40-1A", None), ("50", "P_OP50-1A", Some("C-05")), ("60", "P_OP60-1A", Some("C-Small"))]);
    assert!(rows.iter().all(|r| r.hold.is_none() && r.piece.is_none()));
    assert_eq!(rows[2].description.as_deref(), Some("Side 2"));
    let mut no_part = job_file(FIVE_OPS);
    no_part.part_number = None;
    assert!(planned_setups(&no_part, &[]).is_empty());
}

#[test]
fn an_op_with_a_setup_is_left_out_and_one_before_it_is_held() {
    let j = job_file(FIVE_OPS);
    // By its op number, by the shop's name, and by a plain "OP50".
    for (name, op) in [("Roughing", Some(50)), ("P_OP50-1A", None), ("OP50", None)] {
        let mut s = setups(&[name]);
        s[0].op_number = op;
        let rows = planned_setups(&j, &s);
        assert_eq!(rows.iter().map(|r| r.op).collect::<Vec<_>>(), [40, 60], "{name}");
        assert_eq!(rows[0].hold, Some(PlannedHold::Before(name.into())));
        assert_eq!(rows[1].hold, None);
    }
    // A setup with no op is the first op's, by Name Setups' order: never made a second time.
    let rows = planned_setups(&j, &setups(&["Setup 1"]));
    assert_eq!(rows[0].hold, Some(PlannedHold::Unnamed("Setup 1".into())));
    assert_eq!(rows[1].hold, None);
    // A fixture's own setup is no op's.
    assert!(planned_setups(&j, &setups(&["P-FX50_OP10-1A"])).iter().all(|r| r.hold.is_none()));
}

/// OP50.a cuts a separate piece: it gets its own name, and only that piece's setups hold it.
#[test]
fn an_op_with_a_letter_is_planned_as_its_own_piece() {
    let j = job_with("P", &[&cut("70"), &cut("60"), &cut("50.A"), &cut("50")]);
    let held = |s: &[SetupNow]| planned_setups(&j, s).into_iter().map(|r| (r.number, r.hold)).collect::<Vec<_>>();
    let rows = planned_setups(&j, &[]);
    let read: Vec<_> = rows.iter().map(|r| (r.number.as_str(), r.name.as_deref().unwrap(), r.piece.as_deref())).collect();
    assert_eq!(read, [("50", "P_OP50-1A", None), ("50.A", "P.a_OP50-1A", Some("a")), ("60", "P_OP60-1A", None), ("70", "P_OP70-1A", None)]);
    assert!(rows.iter().all(|r| r.hold.is_none() && r.resource.as_deref() == Some("VF-2SS")));
    // OP60 of the part is there: that is no setup of piece a, and OP50 comes before it.
    let before = |name: &str| Some(PlannedHold::Before(name.into()));
    assert_eq!(held(&setups(&["P_OP60-1A"])), [("50".to_string(), before("P_OP60-1A")), ("50.A".into(), None), ("70".into(), None)]);
    // An op of piece a that the job doesn't have holds only that piece.
    assert_eq!(held(&setups(&["P.a_OP60-1A"]))[..2], [("50".to_string(), None), ("50.A".into(), before("P.a_OP60-1A"))]);
    // Made already, with the letter on the part or on the op.
    for name in ["P.a_OP50-1A", "P_OP50.A-1A"] {
        assert_eq!(held(&setups(&["P_OP50-1A", name])), [("60".to_string(), None), ("70".into(), None)], "{name}");
    }
    // The part is one piece already: OP50.b can't be named, and holds back no other op.
    let rows = planned_setups(&job_with("P-1.a", &[&cut("50"), &cut("50.b"), &cut("60")]), &[]);
    assert_eq!(rows.iter().map(|r| r.hold.clone()).collect::<Vec<_>>(), [None, Some(PlannedHold::Lettered), None]);
}

#[test]
fn a_machining_op_with_no_machine_planned_yet_still_gets_a_setup() {
    let j = job_file(r#"{"op": 50, "description": "Side 1", "machining": true}, {"op": 60, "machining": false}, {"op": 70}"#);
    let rows = planned_setups(&j, &[]);
    assert_eq!(rows.iter().map(|r| (r.op, r.resource.as_deref(), r.description.as_deref())).collect::<Vec<_>>(), [(50, None, Some("Side 1"))]);
    assert_eq!(names(&j, &setups(&["Setup1", "Setup2"])), ["P_OP50-1A"]);
}
