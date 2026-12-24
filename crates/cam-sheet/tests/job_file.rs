//! The job file (`--job`): read as hostile input, added to the flags, refused when they disagree.

use solidcraft_cam_sheet::job::take_job_args_with;
use solidcraft_cam_sheet::job_file::{
    JobFile, MAX_JOB_FILE_BYTES, MAX_STOCK_ROWS, StockShape, from_bytes, from_json, merge_into, parse_timestamp, read_job_file,
};
use solidcraft_cam_sheet::{JobContext, PlannedMachine, PlannedOp};

/// 2026-12-09T13:00:00Z.
const NOW: i64 = 1_796_821_200;

fn full() -> String {
    r#"{
      "format": "solidcraft-job", "version": 1, "length_unit": "in",
      "written": "2026-12-09T08:00:00-05:00",
      "work_order": {"number": "26-1238", "quantity": 40, "due": "2026-12-18", "leave_by": "2026-12-16", "status": "Active",
                     "link": "https://shop.example.com/workorders/26-1238"},
      "part": {"number": "1234-501", "rev": "A", "name": "Cover plate"},
      "stock": [{"material": "Aluminum", "grade": "6061-T6", "shape": "plate", "size": {"x": 4.25, "y": 2.5, "z": 0.75},
                 "inventory_id": "MAT-45", "note": "saw cut 4.25", "ops": [50, 50, 60]},
                {"material": "Aluminum", "shape": "bar_round", "diameter": 1.0, "length": 6.0}],
      "ops": [{"op": 10, "description": "Plan", "kind": "Planning"},
              {"op": 50, "description": "Mill top", "kind": "CNC", "resource": "VM-05", "setup_minutes": 30.0, "run_minutes": 4.5}],
      "fixtures": [{"id": "FX-0123", "ops": [50], "link": "https://shop.example.com/fixtures/FX-0123"}],
      "folders": {"part": "K:\\Current Projects\\ACME\\1234-501", "designs": "K:\\Current Projects\\ACME\\1234-501\\CAM_Data",
                  "programs": "K:\\Current Projects\\ACME\\1234-501\\G-Code"},
      "future_key": {"ignored": true}
    }"#
    .to_string()
}

fn head(rest: &str) -> String {
    format!(r#"{{"format": "solidcraft-job", "version": 1{rest}}}"#)
}

#[test]
fn a_full_file_reads_every_key_in_mm() {
    let f = from_json(&full()).unwrap();
    assert_eq!(f.work_order.as_deref(), Some("26-1238"));
    assert_eq!(f.quantity, Some(40));
    assert_eq!((f.due.as_deref(), f.leave_by.as_deref(), f.status.as_deref()), (Some("2026-12-18"), Some("2026-12-16"), Some("Active")));
    assert_eq!((f.part_number.as_deref(), f.revision.as_deref(), f.part_name.as_deref()), (Some("1234-501"), Some("A"), Some("Cover plate")));
    let plate = &f.stock[0];
    assert_eq!(plate.shape, StockShape::Plate);
    let size = plate.size.unwrap();
    assert!((size[0] - 107.95).abs() < 1e-9 && (size[1] - 63.5).abs() < 1e-9 && (size[2] - 19.05).abs() < 1e-9);
    assert_eq!(plate.ops, vec![50, 60], "sorted, each once");
    assert_eq!(plate.grade.as_deref(), Some("6061-T6"));
    let bar = &f.stock[1];
    assert_eq!(bar.shape, StockShape::BarRound);
    assert!((bar.diameter.unwrap() - 25.4).abs() < 1e-9 && (bar.length.unwrap() - 152.4).abs() < 1e-9);
    assert_eq!(f.ops.len(), 2);
    assert_eq!(f.ops[1].resource.as_deref(), Some("VM-05"));
    assert_eq!(f.ops[1].run_minutes, Some(4.5));
    assert_eq!(f.fixtures[0].id, "FX-0123");
    assert_eq!(f.programs_folder.as_deref(), Some("K:\\Current Projects\\ACME\\1234-501\\G-Code"));
    assert_eq!(f.written_at, Some(NOW), "08:00 at -05:00 is 13:00 UTC");
    assert!(f.notes.is_empty(), "{:?}", f.notes);
}

#[test]
fn only_our_format_and_version_are_read() {
    assert!(from_json(&head("")).unwrap() == JobFile::default());
    assert!(from_json(r#"{"format": "solidcraft-job", "version": 2}"#).unwrap_err().contains("version 2"));
    assert!(from_json(r#"{"format": "solidcraft-job"}"#).unwrap_err().contains("no version"));
    assert!(from_json(r#"{"format": "something-else", "version": 1}"#).is_err());
    assert!(from_json("[1, 2]").is_err());
    assert!(from_json("not json").is_err());
    assert!(from_bytes(&[0xff, 0xfe]).is_err());
}

#[test]
fn a_file_over_the_cap_is_refused_while_reading() {
    let big = head(&format!(r#", "pad": "{}""#, "x".repeat((2 << 20) as usize)));
    assert!(from_bytes(big.as_bytes()).unwrap_err().contains("larger than"));
    let dir = std::env::temp_dir().join(format!("solidcraft-job-file-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("big.json");
    std::fs::write(&path, &big).unwrap();
    assert!(read_job_file(&path.to_string_lossy()).unwrap_err().contains("larger than"));
    // Just under the cap reads.
    let fits = head(&format!(r#", "pad": "{}""#, "x".repeat((MAX_JOB_FILE_BYTES - 100) as usize)));
    std::fs::write(&path, &fits).unwrap();
    assert!(read_job_file(&path.to_string_lossy()).is_ok());
    // A folder is not a job file.
    assert!(read_job_file(&dir.to_string_lossy()).unwrap_err().contains("not a file"));
    assert!(read_job_file(&dir.join("missing.json").to_string_lossy()).is_err());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_bad_identity_refuses_and_a_bad_detail_is_dropped() {
    // The Work Order, part, revision and folders refuse the job, like their flags.
    for bad in [
        r#", "work_order": {"number": "26\u0007-1238"}"#,
        r#", "work_order": {"number": 261238}"#,
        r#", "part": {"number": ""}"#,
        r#", "part": {"rev": "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"}"#,
        r#", "folders": {"programs": "K:\\G-\u0001Code"}"#,
    ] {
        assert!(from_json(&head(bad)).unwrap_err().starts_with("The job was not loaded"), "{bad}");
    }
    // Anything else is dropped and said.
    let f = from_json(&head(
        r#", "work_order": {"status": "Act\u0000ive", "due": "2026-02-30", "leave_by": "2028-02-29", "quantity": 40.5,
            "link": "https://good@evil.example.com/"},
           "part": {"name": 7}"#,
    ))
    .unwrap();
    assert_eq!((f.status, f.due, f.quantity, f.link, f.part_name), (None, None, None, None, None));
    assert_eq!(f.leave_by.as_deref(), Some("2028-02-29"), "a leap day is a real date");
    assert_eq!(f.notes.len(), 5, "{:?}", f.notes);
}

#[test]
fn a_quantity_is_a_whole_number_of_at_least_one() {
    let q = |v: &str| from_json(&head(&format!(r#", "work_order": {{"quantity": {v}}}"#))).unwrap().quantity;
    assert_eq!(q("40"), Some(40));
    assert_eq!(q("40.0"), Some(40));
    assert_eq!(q("40.5"), None);
    assert_eq!(q("0"), None);
    assert_eq!(q("-3"), None);
    assert_eq!(q("1e300"), None);
    assert_eq!(q("\"40\""), None);
}

#[test]
fn lengths_need_their_unit_and_must_be_positive() {
    // No unit: the sizes are left out, never read as inches; the material stays.
    let f = from_json(&head(r#", "stock": [{"material": "Steel", "size": {"x": 4, "y": 2, "z": 1}, "diameter": 1}]"#)).unwrap();
    assert_eq!(f.stock[0].material.as_deref(), Some("Steel"));
    assert!(f.stock[0].size.is_none() && f.stock[0].diameter.is_none());
    assert!(f.notes.iter().any(|n| n.contains("length_unit")), "{:?}", f.notes);
    let f = from_json(&head(r#", "length_unit": "ft", "stock": [{"size": {"x": 4, "y": 2, "z": 1}}]"#)).unwrap();
    assert!(f.stock[0].size.is_none());
    // A negative, zero or huge size is left out and said.
    let f = from_json(&head(r#", "length_unit": "mm", "stock": [{"size": {"x": -4, "y": 2, "z": 1}, "diameter": 0, "length": 1e12}]"#)).unwrap();
    assert!(f.stock[0].size.is_none() && f.stock[0].diameter.is_none() && f.stock[0].length.is_none());
    assert!(f.notes.iter().any(|n| n.contains("positive length")));
    // An unknown shape reads as other.
    let f = from_json(&head(r#", "stock": [{"shape": "hexagon"}, {"shape": "TUBE"}]"#)).unwrap();
    assert_eq!((f.stock[0].shape, f.stock[1].shape), (StockShape::Other, StockShape::Tube));
}

#[test]
fn long_lists_are_cut_and_bad_rows_dropped() {
    let rows = vec![r#"{"material": "Steel"}"#; MAX_STOCK_ROWS + 1].join(",");
    let f = from_json(&head(&format!(r#", "stock": [{rows}]"#))).unwrap();
    assert_eq!(f.stock.len(), MAX_STOCK_ROWS);
    assert!(f.notes.iter().any(|n| n.contains("only the first 64")));
    let f = from_json(&head(
        r#", "stock": [7], "ops": [{"op": -1}, {"op": 50}, {"op": 50}, {"op": 60, "setup_minutes": -5, "resource": "VM\u0001"}],
           "fixtures": [{"ops": [50]}, {"id": "FX-1", "link": "javascript:alert(1)"}]"#,
    ))
    .unwrap();
    assert!(f.stock.is_empty());
    assert_eq!(f.ops.iter().map(|o| o.op).collect::<Vec<_>>(), vec![50, 60]);
    assert_eq!((f.ops[1].setup_minutes, f.ops[1].resource.as_deref()), (None, None));
    assert_eq!(f.fixtures.len(), 1);
    assert!(f.fixtures[0].link.is_none());
}

#[test]
fn a_lettered_op_is_its_own_op_and_only_machining_ops_name_setups() {
    let rows = r#", "part": {"number": "1234-501"}, "written": "2026-12-09T08:00:00-05:00", "ops": [
        {"op": "50", "description": "Side 1", "machining": true, "resource": "VF-2SS"},
        {"op": "50.a", "description": "Side 2", "machining": true, "resource": "VM-Small"},
        {"op": "50.A", "resource": "VM-05"},
        {"op": "60.a", "description": "Deburr", "machining": false, "resource": "BENCH"},
        {"op": 70, "description": "Inspect", "machining": false, "resource": "INSPECT-01"},
        {"op": 80, "resource": "VM-05", "machining": "yes"},
        {"op": "a"}, {"op": "90."}, {"op": "90.1"}, {"op": "90.abcde"}, {"op": 90.5}, {"op": "99999999999"}]"#;
    let f = from_json(&head(rows)).unwrap();
    assert_eq!(f.ops.iter().map(|o| o.number()).collect::<Vec<_>>(), ["50", "50.a", "60.a", "70", "80"]);
    assert_eq!(f.ops.iter().map(|o| o.machining).collect::<Vec<_>>(), [Some(true), Some(true), Some(false), Some(false), None]);
    assert!(f.notes.iter().any(|n| n.contains("OP50.A is listed twice")), "{:?}", f.notes);
    assert_eq!(f.notes.iter().filter(|n| n.contains("no usable op number")).count(), 6, "{:?}", f.notes);
    let mut job = JobContext::default();
    merge_into(&mut job, f, Some(NOW)).unwrap();
    // OP50 keeps its own machine and name; the inspection op's work center names no setup.
    let planned = |op, resource: &str| PlannedMachine { op: Some(op), resource: resource.into() };
    assert_eq!(job.machines, vec![planned(50, "VF-2SS"), planned(80, "VM-05")]);
    assert_eq!(job.op_names[0], PlannedOp { op: 50, name: "Side 1".into() });
    let said: Vec<_> = job.notes.iter().filter(|n| n.contains("with a letter")).collect();
    assert!(said.len() == 1 && said[0].contains("OP50.a") && !said[0].contains("60.a"), "{said:?}");
    // A row's own `ops`: text reads as a number, and an op left out is said, never dropped quietly.
    let f = from_json(&head(r#", "stock": [{"ops": ["50", 60, "50.a", "x"]}], "fixtures": [{"id": "FX-1", "ops": ["50.b"]}]"#)).unwrap();
    assert_eq!((f.stock[0].ops.clone(), f.fixtures[0].ops.len()), (vec![50, 60], 0));
    assert_eq!(f.notes.len(), 3, "{:?}", f.notes);
    assert!(f.notes[0].contains("stock row 1 is for OP50.a") && f.notes[2].contains("fixture FX-1 is for OP50.b"), "{:?}", f.notes);
}

#[test]
fn the_file_adds_to_the_flags_and_must_agree_with_them() {
    let flags = |args: &[&str]| take_job_args_with(args.iter().map(|a| a.to_string()), &|_| from_json(&full()), Some(NOW));
    // Agreeing flags, in another case and with the folder's separators turned: loaded.
    let (job, rest) = flags(&[
        "--work-order",
        " 26-1238 ",
        "--part=1234-501",
        "--rev",
        "a",
        "--sheet-folder",
        "k:/current projects/acme/1234-501/g-code/",
        "--job",
        "x.json",
        "part.step",
    ])
    .unwrap();
    assert_eq!(rest, vec!["part.step".to_string()]);
    assert_eq!(job.work_order.as_deref(), Some("26-1238"), "the flag's own value is kept");
    assert_eq!(job.quantity, Some(40));
    assert_eq!(job.part_name.as_deref(), Some("Cover plate"));
    assert_eq!(job.link.as_deref(), Some("https://shop.example.com/workorders/26-1238"));
    assert_eq!(job.machines, vec![PlannedMachine { op: Some(50), resource: "VM-05".into() }]);
    assert_eq!(job.op_names, vec![PlannedOp { op: 10, name: "Plan".into() }, PlannedOp { op: 50, name: "Mill top".into() }]);
    assert_eq!(job.stock.len(), 2);
    assert!(job.notes.is_empty(), "{:?}", job.notes);
    // Each disagreeing flag refuses the whole job and names both values.
    for (args, both) in [
        (vec!["--work-order", "26-1239"], ["26-1239", "26-1238"]),
        (vec!["--part", "1234-502"], ["1234-502", "1234-501"]),
        (vec!["--rev", "B"], ["B", "A"]),
        (vec!["--sheet-folder", "K:\\Other\\G-Code"], ["K:\\\\Other\\\\G-Code", "G-Code"]),
        (vec!["--machine", "OP50=VF-2SS"], ["VF-2SS", "VM-05"]),
        (vec!["--op-name", "OP50=Mill bottom"], ["Mill bottom", "Mill top"]),
    ] {
        let mut a = args.clone();
        a.extend(["--job", "x.json"]);
        let e = flags(&a).unwrap_err();
        assert!(e.starts_with("The job was not loaded") && both.iter().all(|b| e.contains(b)), "{args:?}: {e}");
    }
    // A flag for something the file leaves out stays.
    let (job, _) = flags(&["--machine", "OP60=VF-2SS", "--job", "x.json"]).unwrap();
    assert_eq!(job.planned_machine(Some(60)), Some("VF-2SS"));
    assert_eq!(job.planned_machine(Some(50)), Some("VM-05"));
    // The file is named once, and a file that can't be read refuses the job.
    assert!(flags(&["--job", "a.json", "--job=b.json"]).unwrap_err().contains("twice"));
    assert!(take_job_args_with(["--job".to_string(), "x".to_string()], &|_| Err("gone".into()), None).unwrap_err().contains("gone"));
    assert!(flags(&["--job"]).unwrap_err().contains("needs a value"));
}

#[test]
fn a_partial_size_and_a_fixture_link_that_is_not_text_are_noted() {
    let read = |rest: &str| from_json(&head(rest)).unwrap();
    let part = read(r#", "length_unit": "in", "stock": [{"size": {"x": 1, "y": 2, "z": 3}}, {"size": {"x": 1, "z": null}}]"#);
    assert_eq!(part.stock[1].size, None);
    assert_eq!(part.notes, ["stock row 2: size needs x, y and z, so it is left out"]);
    let link = read(r#", "fixtures": [{"id": "FX-1", "link": 7}]"#);
    assert_eq!(link.fixtures[0].link, None);
    assert_eq!(link.notes, ["fixture FX-1's link is not text, so it is left out"]);
}

#[test]
fn a_file_written_long_ago_or_at_no_time_may_be_out_of_date() {
    let at = |written: &str, now: Option<i64>| {
        let mut job = JobContext::default();
        let text = full().replace("2026-12-09T08:00:00-05:00", written);
        merge_into(&mut job, from_json(&text).unwrap(), now).unwrap();
        job.notes
    };
    assert!(at("2026-12-09T12:55:00Z", Some(NOW)).is_empty(), "five minutes old");
    assert!(at("2026-12-09T12:49:00Z", Some(NOW))[0].starts_with("The job file was written 2026-12-09T12:49:00Z"));
    assert!(!at("2026-12-09T13:30:00Z", Some(NOW)).is_empty(), "a clock half an hour ahead is doubted too");
    assert!(at("2026-12-09T12:00:00Z", None).is_empty(), "no clock to judge by");
    let none = at("not a time", Some(NOW));
    assert!(none.iter().any(|n| n.contains("does not say when")), "{none:?}");
}

#[test]
fn timestamps_carry_their_offset() {
    assert_eq!(parse_timestamp("1970-01-01T00:00:00Z"), Some(0));
    assert_eq!(parse_timestamp("2026-12-09T13:00:00Z"), Some(NOW));
    assert_eq!(parse_timestamp("2026-12-09T08:00:00.250-05:00"), Some(NOW));
    assert_eq!(parse_timestamp("2026-12-09T14:30:00+01:30"), Some(NOW));
    for bad in [
        "2026-12-09T13:00:00",
        "2026-12-09 13:00:00Z",
        "2026-13-09T13:00:00Z",
        "2026-12-09T25:00:00Z",
        "2026-12-09T13:00:00+5:00",
        "",
        "2026-12-09T13:00:00.Z",
    ] {
        assert_eq!(parse_timestamp(bad), None, "{bad}");
    }
}
