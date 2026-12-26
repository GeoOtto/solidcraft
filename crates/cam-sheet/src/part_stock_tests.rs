use serde_json::json;

use super::*;

fn file(rows: Value) -> Value {
    json!({"format": "millmold-part-stock", "version": 1, "read_at": "2026-12-23T09:40:00-05:00", "part": "TEST-1", "part_stock": rows})
}

fn parsed(v: &Value) -> PartStock {
    parse(v.to_string().as_bytes()).unwrap()
}

fn bar() -> Value {
    json!({"shape": "box", "unit": "in", "height": 0.75, "width": 5.625, "length": 8.0, "sure": true, "typed": "0.75 x 5.625 x 8.0",
           "stock_type": "Rectangular Bar", "material": "Steel", "grade": "1018", "parts_per_length": "2", "row_note": "Item A"})
}

fn near(a: Option<f64>, b: f64) -> bool {
    a.is_some_and(|a| (a - b).abs() < 1e-9)
}

#[test]
fn a_bar_comes_in_as_millimetres_with_its_words() {
    let p = parsed(&file(json!([bar()])));
    let r = &p.rows_for(&JobContext::default()).1[0];
    let StockShape::Box { height, width, length } = r.shape else { panic!("{r:?}") };
    assert!(near(height, 19.05) && near(width, 142.875) && near(length, 203.2), "{r:?}");
    assert!(r.sure && r.notes.is_empty() && r.parts_per_length == "2");
    assert_eq!(r.words(), "0.75 x 5.625 x 8.0, Rectangular Bar, 1018, Item A");
    assert_eq!((p.part.as_str(), p.read_at.as_str()), ("TEST-1", "2026-12-23T09:40:00-05:00"));
}

#[test]
fn round_and_tube_come_in_and_a_wall_that_leaves_no_hole_does_not() {
    let p = parsed(&file(json!([
        {"shape": "round", "unit": "mm", "diameter": 50, "length": 80, "sure": true},
        {"shape": "tube", "unit": "in", "diameter": 2, "wall": 0.25, "length": 3, "sure": true},
        {"shape": "tube", "unit": "in", "diameter": 2, "wall": 1, "length": 3, "sure": true},
        {"shape": "hex", "unit": "in", "height": 1, "sure": true}
    ])));
    let r = p.rows_for(&JobContext::default()).1;
    assert_eq!(r[0].shape, StockShape::Round { diameter: Some(50.0), length: Some(80.0) });
    let StockShape::Tube { diameter, wall, length } = r[1].shape else { panic!("{r:?}") };
    assert!(near(diameter, 50.8) && near(wall, 6.35) && near(length, 76.2));
    assert!(matches!(r[2].shape, StockShape::Tube { wall: None, .. }) && !r[2].sure, "{:?}", r[2]);
    assert_eq!(r[3].shape, StockShape::Other);
}

#[test]
fn a_size_without_a_unit_or_that_is_no_size_is_left_out_and_said() {
    let mut no_unit = bar();
    no_unit.as_object_mut().unwrap().remove("unit");
    let p = parsed(&file(json!([no_unit, {"shape": "box", "unit": "in", "height": 0, "width": "2 1/2", "length": 1e9, "sure": true}])));
    for r in p.rows_for(&JobContext::default()).1 {
        assert_eq!(r.shape, StockShape::Box { height: None, width: None, length: None }, "{r:?}");
        assert!(!r.sure && r.notes.len() == 3, "{r:?}");
    }
    // A size ProShop doesn't have is only missing, with nothing to say.
    let p = parsed(&file(json!([{"shape": "round", "unit": "in", "diameter": 1, "length": null, "sure": true}])));
    assert!(p.part_rows[0].sure && p.part_rows[0].notes.is_empty());
}

#[test]
fn the_work_orders_rows_count_for_that_work_order_only() {
    let mut v = file(json!([bar()]));
    v["work_order"] = json!({"number": "99-0001", "stock": [{"shape": "round", "unit": "in", "diameter": 1, "length": 2, "sure": true}]});
    let p = parsed(&v);
    let job = |part: Option<&str>, wo: Option<&str>| JobContext {
        part_number: part.map(str::to_string),
        work_order: wo.map(str::to_string),
        ..JobContext::default()
    };
    let round = |j: &JobContext| {
        let (from, rows) = p.rows_for(j);
        let round = matches!(rows[0].shape, StockShape::Round { .. });
        assert_eq!(from == RowsFrom::WorkOrder, round);
        round
    };
    assert!(round(&job(Some("test-1"), Some(" 99-0001 "))));
    assert!(!round(&job(Some("TEST-1"), Some("99-0002"))));
    assert!(!round(&job(Some("TEST-1"), None)));
    assert!(!round(&job(None, None)));
    // Another part's file never fills this one, whatever the Work Order.
    assert!(p.rows_for(&job(Some("TEST-2"), Some("99-0001"))).1.is_empty());
    // A file that names no part can be checked by nobody.
    let nameless = PartStock { part: String::new(), ..p.clone() };
    assert!(nameless.rows_for(&job(None, None)).1.is_empty());
    // A Work Order with no rows of its own says nothing about the stock.
    v["work_order"]["stock"] = json!([]);
    assert_eq!(parsed(&v).rows_for(&job(Some("TEST-1"), Some("99-0001"))).1.len(), 1);
}

#[test]
fn a_file_that_is_not_ours_or_newer_is_refused_and_odd_fields_are_not() {
    for bad in ["", "{", "[]", "null", "{\"format\":\"other\",\"version\":1}", "{\"format\":\"millmold-part-stock\"}"] {
        assert!(parse(bad.as_bytes()).is_err(), "{bad}");
    }
    let mut v = file(json!([bar()]));
    v["version"] = json!(2);
    assert!(parse(v.to_string().as_bytes()).unwrap_err().contains("newer"));
    let odd = json!({"format": "millmold-part-stock", "version": 1, "part": 7, "part_stock": [3, {"shape": 4, "notes": "x", "typed": ["y"]}], "work_order": "z"});
    let p = parsed(&odd);
    assert_eq!((p.part_rows.len(), p.work_order), (1, None));
    let mut marked = b"\xef\xbb\xbf".to_vec();
    marked.extend(file(json!([])).to_string().bytes());
    assert!(parse(&marked).is_ok());
    let many = parsed(&file(json!(vec![bar(); MAX_ROWS + 5])));
    assert_eq!(many.part_rows.len(), MAX_ROWS);
}

#[test]
fn the_file_is_found_from_the_parts_folder() {
    let job = |folder: &str| JobContext { sheet_folder: Some(folder.into()), ..JobContext::default() };
    let none = JobContext::default();
    let find = |j: &JobContext, design| super::find(j, design, "K:\\Jobs");
    let want = Some(PathBuf::from("K:\\Jobs\\ACME\\1234-5\\Part Information\\Part Stock.json"));
    assert_eq!(find(&job("K:\\Jobs\\ACME\\1234-5\\G-Code"), None), want);
    // The folder is written as the path has it.
    let lower = Some(PathBuf::from("K:\\jobs\\ACME\\1234-5\\Part Information\\Part Stock.json"));
    assert_eq!(find(&none, Some("K:\\jobs\\ACME\\1234-5\\CAM_Data\\1234-5.sc")), lower);
    // The job wins over where the open model happens to be.
    assert_eq!(find(&job("K:\\Jobs\\ACME\\1234-5\\G-Code"), Some("K:\\Jobs\\B\\9\\Models\\9.step")), want);
    let design = Some("K:\\Jobs\\ACME\\1234-5\\a.sc");
    for customers in ["K:\\Jobs\\", "k:/jobs/", " K:\\Jobs "] {
        assert_eq!(super::find(&none, design, customers), want, "{customers}");
    }
    // Deeper, on a server, and on another system.
    let at = |path, customers| super::find(&none, Some(path), customers).map(|p| p.to_string_lossy().into_owned());
    assert_eq!(at("K:\\Shop\\Jobs\\A\\1\\a.sc", "K:\\Shop\\Jobs").as_deref(), Some("K:\\Shop\\Jobs\\A\\1\\Part Information\\Part Stock.json"));
    assert_eq!(
        at("\\\\srv\\share\\Jobs\\A\\1\\a.sc", "\\\\srv\\share\\Jobs").as_deref(),
        Some("\\\\srv\\share\\Jobs\\A\\1\\Part Information\\Part Stock.json")
    );
    assert_eq!(at("/mnt/k/Jobs/ACME/12/a.sc", "/mnt/k/Jobs").as_deref(), Some("/mnt/k/Jobs/ACME/12/Part Information/Part Stock.json"));
    // A whole drive of customers.
    for customers in ["K:", "K:\\"] {
        assert_eq!(at("K:\\ACME\\12\\a.sc", customers).as_deref(), Some("K:\\ACME\\12\\Part Information\\Part Stock.json"));
    }
    // No customers folder set.
    for customers in ["", " ", "\\"] {
        assert_eq!(at("K:\\Jobs\\ACME\\1234-5\\a.sc", customers), None, "{customers:?}");
    }
    for not_a_part in [
        "",
        "C:\\Users\\me\\Desktop\\a.sc",
        "K:\\Jobs",
        "K:\\Jobs\\ACME\\a.sc",
        "K:\\Jobs\\..\\x\\a.sc",
        "K:\\Jobs\\ACME\\..\\a.sc",
        "K:\\Jobs\\\\1234\\a.sc",
        "K:\\Jobs 2\\ACME\\1234-5\\a.sc",
        "C:\\backup\\Jobs\\ACME\\1234-5\\a.sc",
        "C:\\Jobs\\ACME\\1234-5\\a.sc",
    ] {
        assert_eq!(find(&none, Some(not_a_part)), None, "{not_a_part}");
    }
}

#[test]
fn a_missing_file_is_no_answer_and_a_folder_or_a_huge_one_is_refused() {
    let dir = std::env::temp_dir().join(format!("millmold-part-stock-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    assert_eq!(read(&dir.join("none.json")), Ok(None));
    assert!(read(&dir).is_err());
    let path = dir.join("a.json");
    std::fs::write(&path, file(json!([bar()])).to_string()).unwrap();
    assert_eq!(read(&path).unwrap().unwrap().part_rows.len(), 1);
    std::fs::write(&path, vec![b' '; MAX_BYTES as usize + 1]).unwrap();
    assert!(read(&path).unwrap_err().contains("too large"));
    std::fs::remove_dir_all(&dir).unwrap();
}
