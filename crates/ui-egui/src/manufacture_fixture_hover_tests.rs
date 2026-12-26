//! What is kept of a fixture's picture in a row.

use super::trimmed;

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
