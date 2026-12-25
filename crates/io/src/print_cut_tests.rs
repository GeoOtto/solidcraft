use super::*;
use crate::print_views::Side;

/// A 100 x 50 mm sheet at 10 pixels a millimetre, white but for the given lines drawn 0.4 mm wide.
fn picture(lines: &[[[f64; 2]; 2]]) -> PagePicture {
    let (w, h) = (1000usize, 500usize);
    let mut mask = Mask { w, h, off: vec![false; w * h] };
    for l in lines {
        mask.line([l[0][0] * 10.0, 500.0 - l[0][1] * 10.0], [l[1][0] * 10.0, 500.0 - l[1][1] * 10.0], 2.0, true);
    }
    let rgba = mask.off.iter().flat_map(|on| if *on { [0, 0, 0, 255] } else { [255; 4] }).collect();
    PagePicture { width: 1000, height: 500, rgba }
}

fn found(area: [f64; 4], lines: Vec<usize>) -> FoundView {
    let owned = Owned { lines, ..Owned::default() };
    FoundView { side: Side::Top, axes: [1, 2], scale: 1.0, origin: [0.0, 0.0], outline: area, area, fit: 1.0, also: vec![], owned }
}

/// The colour and alpha the cut shows at a place on the sheet.
fn at(cut: &Cut, p: [f64; 2]) -> [u8; 4] {
    let shown = image::load_from_memory(&cut.png).expect("a PNG").to_rgba8();
    assert_eq!([shown.width(), shown.height()], cut.pixels);
    let across = f64::from(cut.pixels[0]) / (cut.rect[2] - cut.rect[0]);
    shown.get_pixel(((p[0] - cut.rect[0]) * across) as u32, ((cut.rect[3] - p[1]) * across) as u32).0
}

#[test]
fn a_cut_shows_its_own_ink_light_on_clear_and_nothing_elses() {
    // The view's line, a neighbour's crossing its area, a border line running through, and a loose
    // short line inside.
    let lines = vec![[[10.0, 20.0], [40.0, 20.0]], [[30.0, 10.0], [30.0, 28.0]], [[0.0, 12.0], [100.0, 12.0]], [[12.0, 25.0], [16.0, 25.0]]];
    let page = PageLines { width_mm: 100.0, height_mm: 50.0, lines: lines.clone(), ..PageLines::default() };
    let views = [found([10.0, 10.0, 40.0, 30.0], vec![0]), found([28.0, 8.0, 60.0, 28.0], vec![1])];
    let cut = cut_view(&picture(&lines), &page, &[], &views, 0).expect("cuts");
    assert!((cut.rect[0] - 9.0).abs() < 0.11 && (cut.rect[3] - 31.0).abs() < 0.11, "{:?}", cut.rect);
    let own = at(&cut, [20.0, 20.0]);
    assert!(own[3] == 255 && own[0] > 240, "light and solid: {own:?}");
    let edge = at(&cut, [20.0, 20.33]);
    assert!(edge[3] > 150 && edge[0] < 60, "a dark edge beside it: {edge:?}");
    assert_eq!(at(&cut, [20.0, 23.0])[3], 0, "clear paper");
    assert_eq!(at(&cut, [30.0, 15.0])[3], 0, "the neighbour's line is gone");
    assert_eq!(at(&cut, [30.0, 20.0])[3], 255, "but not where the view's own line crosses it");
    assert_eq!(at(&cut, [20.0, 12.0])[3], 0, "the border is gone");
    assert_eq!(at(&cut, [14.0, 25.0])[3], 255, "a loose line inside stays");
}

#[test]
fn a_cut_off_the_page_or_of_another_picture_is_refused() {
    let page = PageLines { width_mm: 100.0, height_mm: 50.0, ..PageLines::default() };
    let good = picture(&[]);
    for area in [[200.0, 200.0, 300.0, 300.0], [f64::NAN; 4]] {
        let _ = cut_view(&good, &page, &[], &[found(area, vec![9])], 0);
    }
    assert!(cut_view(&good, &page, &[], &[], 0).is_err());
    let short = PagePicture { width: 1000, height: 500, rgba: vec![0; 10] };
    assert!(cut_view(&short, &page, &[], &[found([0.0, 0.0, 9.0, 9.0], vec![])], 0).is_err());
    assert!(cut_view(&good, &PageLines::default(), &[], &[found([0.0, 0.0, 9.0, 9.0], vec![])], 0).is_err());
}

#[test]
fn a_dimensions_line_goes_with_the_number_over_or_beside_it_and_an_edge_does_not() {
    // Between two witness lines run past it, and an edge of the part with its neighbours at its ends.
    let across = [[20.0, 40.0], [60.0, 40.0]];
    let up = [[80.0, 10.0], [80.0, 30.0]];
    let witnesses = [[[20.0, 30.0], [20.0, 41.0]], [[60.0, 30.0], [60.0, 41.0]], [[70.0, 10.0], [81.0, 10.0]], [[70.0, 30.0], [81.0, 30.0]]];
    let edge = [[[20.0, 5.0], [60.0, 5.0]], [[20.0, 5.0], [20.0, 25.0]], [[60.0, 5.0], [60.0, 25.0]]];
    let lines: Vec<[[f64; 2]; 2]> = [across, up].into_iter().chain(witnesses).chain(edge).collect();
    let words = |x: f64, y: f64| [[x, y], [x + 6.0, y], [x + 6.0, y + 3.0], [x, y + 3.0]];
    let by = |k: usize, corners: [[f64; 2]; 4]| {
        let mid = |a: [f64; 2], b: [f64; 2]| [f64::midpoint(a[0], b[0]), f64::midpoint(a[1], b[1])];
        runs_by(lines[k], mid(corners[0], corners[3]), mid(corners[1], corners[2]), 3.0) && between_witnesses(k, &lines)
    };
    assert!(by(0, words(37.0, 41.0)), "over it");
    assert!(by(1, words(82.0, 18.0)), "beside it");
    assert!(!by(0, words(37.0, 48.0)) && !by(1, words(90.0, 18.0)), "words further off are another's");
    assert!(!by(0, words(64.0, 41.0)), "past its end");
    assert!(!by(6, words(37.0, 6.0)), "an edge of the part");
}
