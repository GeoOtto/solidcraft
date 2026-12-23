//! What holds the stock, read with the vise's own model: its real jaw top, what is said when it
//! can't be read, a tilted operation, and the key a toolpath reading it needs.

use solidcraft_doc::manufacture::model::Stock;

use super::super::manufacture_fixture_keepout::fixture_keepout_key;
use super::super::manufacture_fixture_solids::tests::{folder, plain, setup, vise, write_vise};
use super::*;

fn stock() -> Stock {
    Stock::Box { min: [0.0, 0.0, -30.0], max: [60.0, 50.0, 0.0], tenon: None }
}

fn typed(st: &mut Setup, jaw_height: f64) {
    if let Some(seat) = &mut st.workholding[0].def.seat {
        seat.jaw_height = jaw_height;
    }
}

#[test]
fn the_jaw_top_is_the_higher_of_the_librarys_and_the_models() {
    let dir = folder();
    let hash = write_vise(dir.path());
    // The model's jaws are 40 high from the bed at z -30, as the library says.
    let mut st = setup(stock(), vise(&hash), plain());
    let read = |st: &Setup| stock_holding(st, Some(dir.path()), None, &SAME_FRAME, &|| false);
    let h = read(&st);
    assert!(h.none.is_none() && h.cautions.is_empty(), "{h:?}");
    assert!((h.jaw_top_z().unwrap() - 10.0).abs() < 1e-6, "{h:?}");
    // Typed 5 too low: the model's top, and it is said.
    typed(&mut st, 35.0);
    let h = read(&st);
    assert!((h.jaw_top_z().unwrap() - 10.0).abs() < 1e-6, "{h:?}");
    assert!(matches!(&h.cautions[..], [HoldNote::ModelHigher { by, .. }] if (by - 5.0).abs() < 1e-6), "{h:?}");
    // Typed 5 too high: the library's.
    typed(&mut st, 45.0);
    let h = read(&st);
    assert!((h.jaw_top_z().unwrap() - 15.0).abs() < 1e-6, "{h:?}");
    assert!(matches!(&h.cautions[..], [HoldNote::TypedHigher { .. }]), "{h:?}");
}

#[test]
fn a_model_that_is_not_read_leaves_the_librarys_number_and_says_so() {
    let dir = folder();
    let st = setup(stock(), vise(&write_vise(dir.path())), plain());
    let h = stock_holding(&st, None, None, &SAME_FRAME, &|| false);
    assert!((h.jaw_top_z().unwrap() - 10.0).abs() < 1e-6, "{h:?}");
    assert!(matches!(&h.cautions[..], [HoldNote::TypedOnly { why, .. }] if why.contains("no fixture library folder")), "{h:?}");
}

#[test]
fn no_jaws_and_tilted_operations_have_no_height() {
    let dir = folder();
    let mut st = setup(stock(), vise(&write_vise(dir.path())), plain());
    // The tool along the WCS's Y.
    let tilted = [[1.0, 0.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [0.0, -1.0, 0.0, 0.0], [0.0, 0.0, 0.0, 1.0]];
    let h = stock_holding(&st, Some(dir.path()), None, &tilted, &|| false);
    assert!(h.holds.len() == 1 && h.jaw_top_z().is_none() && h.held_sides().is_none(), "{h:?}");
    st.workholding.clear();
    let none = |st: &Setup| stock_holding(st, Some(dir.path()), None, &SAME_FRAME, &|| false).none;
    assert_eq!(none(&st), Some(HoldNote::NothingModelled));
    st.fixture_bodies = vec!["Clamp".into()];
    assert_eq!(none(&st), Some(HoldNote::NoJaws));
}

#[test]
fn a_typed_jaw_height_alone_changes_the_toolpaths_key() {
    let dir = folder();
    let mut st = setup(stock(), vise(&write_vise(dir.path())), plain());
    let key = |st: &Setup| fixture_keepout_key(st, Some(dir.path()), None, &SAME_FRAME);
    let before = key(&st);
    typed(&mut st, 35.0);
    assert_ne!(before, key(&st));
}
