//! What is kept of a fixture's picture in a row.

use serde_json::json;

use super::*;

#[test]
fn a_rows_picture_is_what_was_drawn_and_no_larger_than_asked() {
    let mut whole = image::RgbaImage::new(100, 80);
    assert!(trimmed(&whole, 50).is_none(), "nothing was drawn");
    for (x, y) in [(20, 10), (59, 29)] {
        whole.put_pixel(x, y, image::Rgba([9, 9, 9, 255]));
    }
    assert_eq!(trimmed(&whole, 50).map(|i| i.dimensions()), Some((40, 20)));
    assert_eq!(trimmed(&whole, 10).map(|i| i.dimensions()), Some((10, 5)), "smaller, in the same shape");
}

#[test]
fn a_changed_fixture_is_another_picture_here_too() {
    let vise = crate::manufacture_fixture_build::tests::vise();
    let mut less = vise.clone();
    less.parts.clear();
    assert!(!vise.parts.is_empty(), "the vise shows something");
    assert_ne!(What::Library(&vise).key("K:/"), What::Library(&less).key("K:/"), "one model file, other bodies");
    // One saved from several shows its pieces as the library has them now.
    let saved = |def: &FixtureDef, hash: &str| saved_pictures(std::iter::once(def), &json!({"hashes": [hash]}));
    let key = |picture: u64| What::Saved { id: "two", picture }.key("K:/");
    assert_eq!(key(saved(&vise, "a")), key(saved(&vise, "a")));
    assert_ne!(key(saved(&vise, "a")), key(saved(&less, "a")));
    assert_ne!(key(saved(&vise, "a")), key(saved(&vise, "b")));
}
