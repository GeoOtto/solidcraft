use serde_json::json;

use super::*;
use crate::manufacture_stock::{fill_blanks, new_fields, refill};

const IN: f64 = 25.4;

fn stock(rows: serde_json::Value) -> PartStockFields {
    let file = json!({
        "format": "millmold-part-stock", "version": 1, "read_at": "2026-12-23T09:40:00-05:00", "part": "TEST-1", "part_stock": rows,
    });
    PartStockFields::as_read(part_stock::parse(file.to_string().as_bytes()).map(Some))
}

fn block(height: f64, width: f64, length: f64) -> serde_json::Value {
    json!({"shape": "box", "unit": "in", "height": height, "width": width, "length": length, "sure": true, "typed": format!("{height} x {width} x {length}")})
}

fn inch_doc() -> solidcraft_engine::doc::Document {
    solidcraft_engine::doc::Document { units: "in".into(), ..Default::default() }
}

/// The box around a part `size` inches with `top` on top.
fn around(size: [f64; 3], top: f64) -> serde_json::Value {
    json!({"kind": "box", "min": [0.0, 0.0, 0.0], "max": [size[0] * IN, size[1] * IN, (size[2] + top) * IN]})
}

/// George (2026-12-23): "they should fill from proshop". The block's sides go to the part's
/// biggest to biggest, unchanged; what is typed stays.
#[test]
fn a_fixed_box_fills_with_proshops_size() {
    crate::i18n::install();
    let doc = inch_doc();
    let shown = |v: f64| crate::length_input::shown(&doc, v * IN);
    let mut f = new_fields(&doc, vec![], vec![]);
    f.kind = crate::manufacture_stock::index_of(StockType::FixedBox);
    f.proshop = stock(json!([block(0.75, 5.625, 8.0)]));
    f.filled.part = Some([5.5 * IN, 7.75 * IN, 0.5 * IN]);
    f.top = "0.1".into();
    fill_blanks(&doc, &mut f, &around([5.5, 7.75, 0.5], 0.1));
    assert_eq!(f.size, [shown(5.625), shown(8.0), shown(0.75)]);
    assert_eq!(f.fixed_top, "0.1");
    let source = f.proshop.source(StockType::FixedBox).unwrap();
    assert!(source.contains("0.75 x 5.625 x 8") && source.contains("TEST-1") && source.contains("12/23/2026"), "{source}");
    assert_eq!(crate::manufacture_stock::smaller_than_part(&doc, &f), None);
    // Opened for a Work Order the file has no rows for: the hover says these are the Part's.
    f.proshop.job.work_order = Some("26-1".into());
    assert!(f.proshop.source(StockType::FixedBox).unwrap().contains("not this Work Order"));
    // Typed over, it stays; the others still follow.
    f.size[1] = "9".into();
    f.filled.part = Some([5.5 * IN, 5.0 * IN, 7.75 * IN]);
    refill(&doc, &mut f, &around([5.5, 5.0, 7.75], 0.1));
    assert_eq!(f.size, [shown(5.625), "9".to_string(), shown(8.0)]);
}

/// More on top than ProShop's height leaves over the part would put the stock's bottom above the
/// part's; and one smaller than the part is filled as it is and said in red.
#[test]
fn proshops_size_is_never_changed_and_one_too_small_is_said() {
    crate::i18n::install();
    let doc = inch_doc();
    let shown = |v: f64| crate::length_input::shown(&doc, v * IN);
    let mut f = new_fields(&doc, vec![], vec![]);
    f.kind = crate::manufacture_stock::index_of(StockType::FixedBox);
    f.proshop = stock(json!([block(0.75, 5.625, 8.0)]));
    f.filled.part = Some([8.25 * IN, 5.0 * IN, 0.7 * IN]);
    f.top = "0.1".into();
    fill_blanks(&doc, &mut f, &around([8.25, 5.0, 0.7], 0.1));
    assert_eq!(f.size, [shown(8.0), shown(5.625), shown(0.75)]);
    assert_eq!(f.fixed_top, shown(0.05));
    let why = crate::manufacture_stock::smaller_than_part(&doc, &f).unwrap();
    assert!(why.contains(&shown(0.25)) && why.contains(tr!("ui.cam.stock_size_x")) && !why.contains(tr!("ui.cam.stock_size_y")), "{why}");
    // A dovetail blank needs the tenon's height under the part as well.
    f.kind = crate::manufacture_stock::index_of(StockType::FixedDovetail);
    let why = crate::manufacture_stock::smaller_than_part(&doc, &f).unwrap();
    assert!(why.contains(&shown(0.03)), "{why}");
}

/// Several rows, or one ProShop's side wasn't sure of, fill nothing until one is picked: the
/// part's own size is there meanwhile.
#[test]
fn an_unsure_or_unpicked_row_fills_nothing_by_itself() {
    crate::i18n::install();
    let doc = inch_doc();
    let shown = |v: f64| crate::length_input::shown(&doc, v * IN);
    let mut unsure = block(0.75, 5.625, 8.0);
    unsure["sure"] = json!(false);
    unsure["notes"] = json!(["The width may be a wall."]);
    for rows in [json!([block(1.0, 4.0, 4.0), unsure.clone()]), json!([{"shape": "round", "unit": "in", "diameter": 9.0, "sure": true}, unsure])] {
        let mut f = new_fields(&doc, vec![], vec![]);
        f.kind = crate::manufacture_stock::index_of(StockType::FixedBox);
        f.proshop = stock(rows);
        f.filled.part = Some([5.0 * IN, 5.0 * IN, 0.5 * IN]);
        fill_blanks(&doc, &mut f, &around([5.0, 5.0, 0.5], 0.0));
        assert_eq!(f.size, [shown(5.0), shown(5.0), shown(0.5)]);
        assert!(f.proshop.asks(StockType::FixedBox) && f.proshop.source(StockType::FixedBox).is_none());
        // The round row is not a block's, so it is not in the list.
        f.proshop.picked = f.proshop.rows(StockType::FixedBox).len();
        refill(&doc, &mut f, &around([5.0, 5.0, 0.5], 0.0));
        assert_eq!(f.size, [shown(5.625), shown(8.0), shown(0.75)]);
        assert!(f.proshop.source(StockType::FixedBox).unwrap().contains("may be a wall"));
    }
}

/// A round row fills a round stock, a tube's bore comes from its wall, and a size ProShop doesn't
/// have comes from the part.
#[test]
fn round_and_tube_rows_fill_theirs_and_a_missing_size_comes_from_the_part() {
    crate::i18n::install();
    let doc = inch_doc();
    let shown = |v: f64| crate::length_input::shown(&doc, v * IN);
    let mut f = new_fields(&doc, vec![], vec![]);
    f.proshop = stock(json!([
        {"shape": "round", "unit": "in", "diameter": 2.5, "sure": true},
        {"shape": "tube", "unit": "in", "diameter": 3.0, "wall": 0.25, "length": 4.0, "sure": true},
    ]));
    f.filled.part = Some([2.0 * IN, 2.0 * IN, 3.0 * IN]);
    let part = json!({"kind": "cylinder", "radius": 1.0 * IN, "z_min": 0.0, "z_max": 3.0 * IN});
    f.kind = crate::manufacture_stock::index_of(StockType::FixedCylinder);
    fill_blanks(&doc, &mut f, &part);
    assert_eq!((f.diameter.as_str(), f.length.as_str()), (shown(2.5).as_str(), shown(3.0).as_str()));
    f.kind = crate::manufacture_stock::index_of(StockType::FixedTube);
    refill(&doc, &mut f, &part);
    assert_eq!((f.diameter.as_str(), f.inner_diameter.as_str(), f.length.as_str()), (shown(3.0).as_str(), shown(2.5).as_str(), shown(4.0).as_str()));
}

/// No file, and one that is damaged, leave the part's own size.
#[test]
fn without_a_file_the_parts_size_is_used() {
    let doc = inch_doc();
    for read in [Ok(None), Err("damaged".to_string())] {
        let mut f = new_fields(&doc, vec![], vec![]);
        f.kind = crate::manufacture_stock::index_of(StockType::FixedBox);
        f.proshop = PartStockFields::as_read(read);
        f.filled.part = Some([IN; 3]);
        fill_blanks(&doc, &mut f, &around([1.0, 1.0, 1.0], 0.0));
        assert!(!f.has_blank_size() && !f.proshop.asks(StockType::FixedBox));
    }
}

/// A setup opened as saved: the row picked in the list is asked for, so it goes in the boxes; one
/// typed over after that stays. The only row, which nobody picked, changes nothing there.
#[test]
fn a_picked_row_sets_a_saved_setups_sizes() {
    crate::i18n::install();
    let doc = inch_doc();
    let shown = |v: f64| crate::length_input::shown(&doc, v * IN);
    let saved = json!({"id": "s", "stock": around([6.0, 9.0, 1.0], 0.0)});
    let around = around([5.0, 7.0, 0.5], 0.0);
    let open = |rows: serde_json::Value| {
        let mut f = crate::manufacture_stock::edit_fields(&doc, &saved, vec![], vec![]);
        f.proshop = stock(rows);
        f.filled.part = Some([5.0 * IN, 7.0 * IN, 0.5 * IN]);
        f.note_held();
        refill(&doc, &mut f, &around);
        assert_eq!(f.size, [shown(6.0), shown(9.0), shown(1.0)]);
        f
    };
    open(json!([block(0.75, 5.625, 8.0)]));
    let mut f = open(json!([block(1.0, 7.0, 7.0), block(0.75, 5.625, 8.0)]));
    f.proshop.picked = 2;
    refill(&doc, &mut f, &around);
    assert_eq!(f.size, [shown(5.625), shown(8.0), shown(0.75)]);
    f.size[0] = "6".into();
    f.note_held();
    refill(&doc, &mut f, &around);
    assert_eq!(f.size, ["6".to_string(), shown(8.0), shown(0.75)]);
}

/// The button reads the file in the open design's part folder and puts its size in every box, typed or not. With nothing there,
/// one line says why, and the typed sizes stay.
#[test]
fn the_button_gets_the_sizes_or_says_why_not() {
    let customers = std::env::temp_dir().join(format!("solidcraft-part-stock-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&customers);
    let part = customers.join("ACME").join("TEST-1");
    std::fs::create_dir_all(part.join("Part Information")).unwrap();
    let mut h = crate::scenario::Harness::new();
    h.app.home.open = false;
    h.app.session.doc_mut().units = "in".into();
    let shown = |v: f64| crate::length_input::shown(&inch_doc(), v * IN);
    let typed = ["9", "8", "7"].map(String::from);
    let press = |app: &SolveApp, rows: Option<serde_json::Value>, t: StockType| {
        let file = part.join("Part Information").join("Part Stock.json");
        let _ = std::fs::remove_file(&file);
        if let Some(rows) = rows {
            let at =
                json!({"format": "millmold-part-stock", "version": 1, "read_at": "2026-12-23T09:40:00-05:00", "part": "TEST-1", "part_stock": rows});
            std::fs::write(&file, at.to_string()).unwrap();
        }
        let doc = &app.session.doc;
        let mut f = new_fields(doc, vec![], vec![]);
        f.kind = crate::manufacture_stock::index_of(t);
        f.filled.part = Some([5.5 * IN, 7.75 * IN, 0.5 * IN]);
        f.size.clone_from(&typed);
        f.note_held();
        f.proshop.get(app, &egui::Context::default());
        for _ in 0..500 {
            if !f.proshop.reading() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        if let Some(to) = f.proshop.answered(t) {
            f.kind = crate::manufacture_stock::index_of(to);
        }
        let bar = json!({"kind": "cylinder", "radius": 1.0 * IN, "z_min": 0.0, "z_max": 3.0 * IN});
        let round = f.stock_type() == StockType::FixedCylinder;
        refill(doc, &mut f, &if round { bar } else { around([5.5, 7.75, 0.5], 0.0) });
        f
    };
    let one = json!([block(0.75, 5.625, 8.0)]);
    let round = json!([{"shape": "round", "unit": "in", "diameter": 2.5, "length": 4.0, "sure": true}]);
    h.app.preferences.cam_customers_folder = customers.display().to_string();
    let f = press(&h.app, Some(one.clone()), StockType::FixedBox);
    assert_eq!((&f.size, f.proshop.nothing()), (&typed, Some(tr!("ui.cam.stock_proshop_no_folder").to_string())), "never saved");
    // Opened by hand: no job, only where the design is.
    h.app.session.path = Some(part.join("TEST-1.sc").display().to_string());
    let f = press(&h.app, Some(one.clone()), StockType::FixedBox);
    assert_eq!((f.size.clone(), f.proshop.nothing()), ([shown(5.625), shown(8.0), shown(0.75)], None));
    assert_eq!(f.proshop.day(StockType::FixedBox).as_deref(), Some("12/23/2026"));
    let f = press(&h.app, Some(json!([block(1.0, 4.0, 4.0), block(0.75, 5.625, 8.0)])), StockType::FixedBox);
    assert!(f.size == typed && f.proshop.asks(StockType::FixedBox) && f.proshop.nothing().is_none(), "the person picks");
    let f = press(&h.app, Some(round), StockType::FixedBox);
    assert_eq!((f.stock_type(), &f.diameter, &f.length), (StockType::FixedCylinder, &shown(2.5), &shown(4.0)));
    let f = press(&h.app, None, StockType::FixedBox);
    assert_eq!((&f.size, f.proshop.nothing()), (&typed, Some(tr!("ui.cam.stock_proshop_none").to_string())));
    h.app.session.cam_job.part_number = Some("TEST-2".into());
    let f = press(&h.app, Some(one), StockType::FixedBox);
    assert_eq!((&f.size, f.proshop.nothing()), (&typed, Some(tr!("ui.cam.stock_proshop_other_part", part = "TEST-1").to_string())));
    // The shop's drive is not there.
    let away = customers.join("Away").display().to_string();
    h.app.preferences.cam_customers_folder.clone_from(&away);
    h.app.session.path = Some(format!("{away}/ACME/TEST-1/TEST-1.sc"));
    let f = press(&h.app, None, StockType::FixedBox);
    assert_eq!((&f.size, f.proshop.nothing()), (&typed, Some(tr!("ui.cam.stock_proshop_away", folder = &away).to_string())));
    let _ = std::fs::remove_dir_all(&customers);
}
