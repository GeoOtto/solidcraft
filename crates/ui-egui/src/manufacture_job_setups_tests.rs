//! Make Setups from ProShop: what the list shows, that what OK makes is what it showed, and that
//! each setup is the one New Setup would have made.

use serde_json::json;

use super::*;

fn job(args: &[&str]) -> JobContext {
    solidcraft_cam_sheet::take_job_args(args.iter().map(|a| a.to_string())).expect("job").0
}

const TWO_OPS: &[&str] = &["--part", "P-1", "--machine", "OP50=C-05_Mill", "--machine", "OP60=C-Small"];

/// A job file's ops, as ProShop writes them.
fn job_ops(ops: &[&str]) -> JobContext {
    use solidcraft_cam_sheet::job_file::{from_json, merge_into};
    let ops: Vec<_> = ops.iter().map(|op| json!({ "op": op, "machining": true })).collect();
    let file = json!({ "format": "solidcraft-job", "version": 1, "part": { "number": "P-1" }, "ops": ops }).to_string();
    let mut job = JobContext::default();
    merge_into(&mut job, from_json(&file).unwrap(), None).unwrap();
    job
}

/// An inch design with one 4 x 3 x 1 block, opened for a job.
fn app(args: &[&str]) -> SolveApp {
    let mut app = SolveApp::new(solidcraft_engine::Session::default(), Default::default());
    app.preferences.default_units = "in".into();
    app.run("document.units", json!({ "units": "in" })).unwrap();
    app.run("solid.box", json!({ "length": "4 in", "width": "3 in", "height": "1 in" })).unwrap();
    app.session.cam_job = job(args);
    app
}

fn opened(app: &mut SolveApp) -> MakeSetups {
    assert!(start(app, MAKE_SETUPS));
    app.manufacture_job.make.take().expect("the list is open")
}

/// The stock column as the open list draws it.
fn stock_column(app: &mut SolveApp, list: &mut MakeSetups) -> Vec<(String, String)> {
    manufacture_window::in_shop_unit(app, |app| {
        let params = list.params(app).unwrap();
        stocks(app, list, &params)
    })
}

fn names(app: &SolveApp) -> Vec<String> {
    app.session.doc.manufacture.setups.iter().map(|s| s.name.clone()).collect()
}

#[test]
fn the_list_opens_only_with_ops_to_make_and_makes_nothing_before_ok() {
    let mut app = app(&[]);
    assert!(start(&mut app, MAKE_SETUPS));
    assert!(app.manufacture_job.make.is_none(), "no job: the reason goes in the status line");
    app.session.cam_job = job(TWO_OPS);
    let list = opened(&mut app);
    assert_eq!(list.picks().len(), 2);
    assert!(app.session.doc.manufacture.setups.is_empty());
}

#[test]
fn ok_makes_the_setups_new_setup_would_make() {
    let mut a = app(TWO_OPS);
    let list = opened(&mut a);
    make(&mut a, list);
    assert_eq!(names(&a), ["P-1_OP50-1A", "P-1_OP60-1A"]);
    // The same two made one at a time with New Setup's own form.
    let mut b = app(&[]);
    for (name, op) in [("P-1_OP50-1A", "50"), ("P-1_OP60-1A", "60")] {
        manufacture_window::start(&mut b, "cam.setup.create");
        let params = manufacture_window::in_shop_unit(&mut b, |b| {
            let mut form = manufacture_window::open_setup_form(b).expect("New Setup is open");
            (form.name, form.op_number, form.machine) = (name.into(), op.into(), Some(String::new()));
            manufacture_window::setup_params(&b.session.doc, &form).unwrap()
        });
        b.run("cam.setup.create", params).unwrap();
    }
    let json = |app: &SolveApp| serde_json::to_value(&app.session.doc.manufacture.setups).unwrap();
    assert_eq!(json(&a), json(&b));
    // One undo takes both off again.
    a.run("edit.undo", json!({})).unwrap();
    assert!(names(&a).is_empty());
}

#[test]
fn an_unchecked_first_row_moves_the_first_stock_to_the_next() {
    let mut app = app(TWO_OPS);
    let mut list = opened(&mut app);
    let both = stock_column(&mut app, &mut list);
    assert!(both[0].0.contains("4 x 3 x 1 in"), "{both:?}");
    assert!(both[1].0.contains("OP 50"), "{both:?}");
    list.rows[0].make = false;
    let one = stock_column(&mut app, &mut list);
    assert_eq!((one[0].0.as_str(), &one[1]), ("", &both[0]));
    make(&mut app, list);
    assert_eq!(names(&app), ["P-1_OP60-1A"]);
    assert!(!matches!(app.session.doc.manufacture.setups[0].stock, solidcraft_engine::doc::manufacture::model::Stock::FromSetup { .. }));
    // The op left out comes before a setup now, so it is listed but can't be checked.
    let list = opened(&mut app);
    assert!(list.picks().is_empty());
    assert!(row_note(&list.shown["rows"][0]).unwrap().contains("P-1_OP60-1A"));
}

#[test]
fn a_machine_changed_in_the_list_is_the_one_made() {
    let mut app = app(TWO_OPS);
    let mut list = opened(&mut app);
    assert!(list.rows.iter().all(|r| r.machine.is_empty()), "no work cell is named, so no machine is filled in");
    assert!(machine_note(&list.shown["rows"][1]).contains("C-Small"));
    let (id, _) = list.machines[2].clone();
    list.rows[1].machine.clone_from(&id);
    make(&mut app, list);
    let setups = &app.session.doc.manufacture.setups;
    assert_eq!((setups[0].machine.as_deref(), setups[1].machine.as_deref()), (None, Some(id.as_str())));
}

#[test]
fn a_job_changed_while_the_list_is_open_shows_the_new_list_and_makes_nothing() {
    let mut app = app(TWO_OPS);
    let mut list = opened(&mut app);
    list.rows[1].make = false;
    app.session.cam_job = job(&["--part", "P-1", "--machine", "OP50=C-05_Mill", "--machine", "OP60=C-Small", "--machine", "OP70=C-Small"]);
    make(&mut app, list);
    assert!(names(&app).is_empty(), "OK made what the list did not show");
    let list = app.manufacture_job.make.take().expect("the new list");
    assert!(list.changed);
    assert_eq!(list.rows.iter().map(|r| r.make).collect::<Vec<_>>(), [true, false, true], "a row still there keeps what was set");
    make(&mut app, list);
    assert_eq!(names(&app), ["P-1_OP50-1A", "P-1_OP70-1A"]);
}

#[test]
fn the_first_setup_takes_proshops_one_sure_size() {
    use solidcraft_engine::cmd::manufacture_output::part_stock::{PartStock, StockRow, StockShape};
    let inch = 25.4;
    let row = |sure| StockRow {
        shape: StockShape::Box { height: Some(1.25 * inch), width: Some(3.5 * inch), length: Some(4.5 * inch) },
        sure,
        typed: "1.25 x 3.5 x 4.5".into(),
        stock_type: String::new(),
        material: String::new(),
        grade: String::new(),
        spec: String::new(),
        parts_per_length: String::new(),
        row_note: String::new(),
        notes: Vec::new(),
    };
    let stock = |rows| Ok(Some(PartStock { part: "P-1".into(), part_rows: rows, ..PartStock::default() }));
    for (rows, wanted) in [(vec![row(true)], "4.5 x 3.5 x 1.25 in"), (vec![row(true), row(true)], "4 x 3 x 1 in"), (vec![row(false)], "4 x 3 x 1 in")]
    {
        let mut app = app(TWO_OPS);
        let mut list = opened(&mut app);
        let first = &mut list.first.as_mut().unwrap().form;
        first.stock.proshop = crate::manufacture_part_stock::PartStockFields::as_read(stock(rows));
        let words = manufacture_window::in_shop_unit(&mut app, |app| {
            manufacture_window::settle_start(app, &egui::Context::default(), first);
            let params = manufacture_window::setup_params(&app.session.doc, first).unwrap();
            manufacture_window::start_stock_words(app, first, &params)
        });
        assert!(words.0.contains(wanted), "{words:?}, not {wanted}");
        assert_eq!(words.0.contains("ProShop"), wanted.starts_with("4.5"), "{words:?}");
        assert!(words.1.contains("ProShop"), "the hover says why: {words:?}");
    }
}

#[test]
fn a_fixtures_setup_is_passed_over() {
    use solidcraft_engine::doc::manufacture::model::Stock;
    // Soft jaws alone: OP50 is the part's first and starts from its own stock.
    let mut app = app(TWO_OPS);
    app.run("cam.setup.create", json!({ "name": "P-1-FX50_OP10-1A" })).unwrap();
    let mut list = opened(&mut app);
    let shown = stock_column(&mut app, &mut list);
    assert!(shown[0].0.contains("4 x 3 x 1 in") && shown[1].0.contains("OP 50"), "{shown:?}");
    list.rows[1].make = false;
    make(&mut app, list);
    assert!(!matches!(app.session.doc.manufacture.setups[1].stock, Stock::FromSetup { .. }));
    // Soft jaws last: OP60 starts from what OP50 leaves.
    app.run("cam.setup.create", json!({ "name": "P-1-FX60_OP10-1A" })).unwrap();
    let mut list = opened(&mut app);
    let shown = stock_column(&mut app, &mut list);
    let at = list.listed().position(|(r, _)| r["op"] == 60).unwrap();
    assert!(shown[at].0.contains("OP 50"), "{shown:?}");
    make(&mut app, list);
    let setups = &app.session.doc.manufacture.setups;
    assert!(matches!(&setups[3].stock, Stock::FromSetup { setup, .. } if *setup == setups[1].id), "{:?}", setups[3].stock);
}

#[test]
fn the_stock_says_it_is_being_read_until_the_drive_answers() {
    use crate::manufacture_part_stock::PartStockFields;
    let mut app = app(TWO_OPS);
    let mut list = opened(&mut app);
    list.first.as_mut().unwrap().form.stock.proshop = PartStockFields::still_reading();
    let shown = stock_column(&mut app, &mut list);
    assert!(shown[0].0.contains("Reading") && !shown[0].0.contains("around"), "{shown:?}");
    assert_eq!(list.picks().len(), 2, "OK can still be pressed");
    list.first.as_mut().unwrap().form.stock.proshop = PartStockFields::as_read(Ok(None));
    assert!(stock_column(&mut app, &mut list)[0].0.contains("4 x 3 x 1 in, around"));
}

#[test]
fn the_first_stock_is_worked_out_again_only_when_something_changed() {
    let mut app = app(TWO_OPS);
    let mut list = opened(&mut app);
    let shown = stock_column(&mut app, &mut list);
    // A mark in the kept answer stays as long as it is not worked out again.
    list.first.as_mut().unwrap().words.1.0.push('*');
    assert_eq!(stock_column(&mut app, &mut list)[0].0, format!("{}*", shown[0].0));
    list.first.as_mut().unwrap().form.stock.top = "1 in".into();
    let grown = stock_column(&mut app, &mut list);
    assert!(!grown[0].0.contains('*') && grown[0].0 != shown[0].0, "{grown:?}");
}

#[test]
fn an_op_with_a_letter_waits_unchecked_and_follows_only_its_own_piece() {
    use crate::manufacture_part_stock::PartStockFields;
    let mut app = app(&[]);
    app.session.cam_job = job_ops(&["50", "50.a", "60", "60.a"]);
    let mut list = opened(&mut app);
    assert_eq!(list.rows.iter().map(|r| r.make).collect::<Vec<_>>(), [true, false, true, false]);
    assert!(row_note(&list.shown["rows"][1]).unwrap().contains("50.a"));
    assert!(stock_column(&mut app, &mut list)[2].0.contains("OP 50"));
    list.rows.iter_mut().for_each(|r| r.make = true);
    // The part's size is still being read; the piece doesn't wait for it.
    list.first.as_mut().unwrap().form.stock.proshop = PartStockFields::still_reading();
    let shown = stock_column(&mut app, &mut list);
    assert!(shown[0].0.contains("Reading") && shown[1].0.contains("4 x 3 x 1 in, around"), "{shown:?}");
    assert!(!shown[2].0.contains("50.a") && shown[3].0.contains("OP 50.a"), "{shown:?}");
    list.rows[3].make = false;
    make(&mut app, list);
    assert_eq!(names(&app), ["P-1_OP50-1A", "P-1.a_OP50-1A", "P-1_OP60-1A"]);
    // The piece has a setup now, so its next op is checked and starts from that one.
    let mut list = opened(&mut app);
    assert!(list.rows[0].make && list.piece.is_none());
    assert!(stock_column(&mut app, &mut list)[0].0.contains("OP 50.a"));
}
