use pdf_writer::{Finish, Name, Pdf, Rect, Ref};

use super::*;
use crate::print_read::{TextSpan, read_print_text};

/// A one-page 17 x 11 print with `content` drawn in Helvetica, turned by `rotate`.
fn print(content: &str, rotate: Option<i32>) -> Vec<u8> {
    let (catalog, tree, page, font_id, content_id) = (Ref::new(1), Ref::new(2), Ref::new(3), Ref::new(4), Ref::new(5));
    let mut doc = Pdf::new();
    doc.catalog(catalog).pages(tree);
    doc.pages(tree).kids([page]).count(1);
    let mut p = doc.page(page);
    p.media_box(Rect::new(0.0, 0.0, 1224.0, 792.0)).parent(tree).contents(content_id);
    if let Some(r) = rotate {
        p.rotate(r);
    }
    p.resources().fonts().pair(Name(b"F1"), font_id);
    p.finish();
    let mut f = doc.type1_font(font_id);
    f.base_font(Name(b"Helvetica")).encoding_predefined(Name(b"WinAnsiEncoding"));
    f.first_char(32);
    f.widths(vec![500.0; 95]);
    f.finish();
    doc.stream(content_id, content.as_bytes());
    doc.finish()
}

fn page_spans(bytes: &[u8]) -> (Vec<TextSpan>, f64, f64) {
    let text = read_print_text(bytes).expect("reads");
    let page = &text.pages[0];
    (page.spans.clone(), page.width_mm, page.height_mm)
}

/// A span's box as the feature list gives it: shares of the viewed sheet from the top left.
fn area_of(s: &TextSpan, w: f64, h: f64) -> [f64; 4] {
    let xs = s.corners.iter().map(|c| c[0]);
    let ys = s.corners.iter().map(|c| c[1]);
    let (x0, x1) = (xs.clone().fold(f64::MAX, f64::min), xs.fold(f64::MIN, f64::max));
    let (y0, y1) = (ys.clone().fold(f64::MAX, f64::min), ys.fold(f64::MIN, f64::max));
    [x0 / w, 1.0 - y1 / h, x1 / w, 1.0 - y0 / h]
}

#[test]
fn a_tag_stands_upright_beside_its_callout_on_every_turn_of_the_page() {
    for rotate in [None, Some(90), Some(180), Some(270)] {
        let original = print("BT /F1 12 Tf 600 400 Td (2.362) Tj ET", rotate);
        let (spans, w, h) = page_spans(&original);
        let callout = spans.iter().find(|s| s.text == "2.362").expect("callout read");
        let area = area_of(callout, w, h);
        let tagged = tag_print(&original, &[Tag { number: 15, page: 1, area, status: TagStatus::Waiting }]).expect("tags");
        assert_eq!(tagged.drawn, 1, "{rotate:?}");
        assert!(tagged.skipped.is_empty(), "{:?}", tagged.skipped);
        let (after, w2, h2) = page_spans(&tagged.pdf);
        assert!((w2 - w).abs() < 1e-9 && (h2 - h).abs() < 1e-9, "the sheet keeps its size");
        let same = after.iter().find(|s| s.text == "2.362").expect("the print's own text is still there");
        assert!((same.at[0] - callout.at[0]).abs() < 1e-6 && (same.at[1] - callout.at[1]).abs() < 1e-6, "{rotate:?}: the print did not move");
        let tag = after.iter().find(|s| s.text == "15").unwrap_or_else(|| panic!("{rotate:?}: tag 15 read back from {after:?}"));
        assert!(tag.angle.abs() < 1e-6, "{rotate:?}: the tag reads level, angle {}", tag.angle);
        let left = area[0] * w;
        let tag_right = tag.corners.iter().map(|c| c[0]).fold(f64::MIN, f64::max);
        assert!(tag_right < left, "{rotate:?}: tag ends at {tag_right} mm, left of the callout at {left} mm");
        let (top, bottom) = ((1.0 - area[1]) * h, (1.0 - area[3]) * h);
        assert!(tag.at[1] > bottom - 5.0 && tag.at[1] < top + 5.0, "{rotate:?}: tag at {} mm beside {bottom}..{top}", tag.at[1]);
        assert!(after.iter().any(|s| s.text.starts_with("TAGGED COPY")), "{rotate:?}: the header says it is a copy");
    }
}

#[test]
fn a_callout_at_the_left_edge_gets_its_tag_on_the_right() {
    let original = print("BT /F1 12 Tf 3 400 Td (1.000) Tj ET", None);
    let (spans, w, h) = page_spans(&original);
    let area = area_of(spans.iter().find(|s| s.text == "1.000").expect("read"), w, h);
    let tagged = tag_print(&original, &[Tag { number: 3, page: 1, area, status: TagStatus::Accepted }]).expect("tags");
    let (after, _, _) = page_spans(&tagged.pdf);
    let tag = after.iter().find(|s| s.text == "3").expect("tag read back");
    assert!(tag.at[0] > area[2] * w, "tag at {} mm, right of {} mm", tag.at[0], area[2] * w);
}

#[test]
fn two_tags_on_one_spot_do_not_sit_on_each_other() {
    let original = print("BT /F1 12 Tf 600 400 Td (2.362) Tj ET", None);
    let area = [0.5, 0.5, 0.55, 0.52];
    let tagged = tag_print(
        &original,
        &[Tag { number: 1, page: 1, area, status: TagStatus::Waiting }, Tag { number: 2, page: 1, area, status: TagStatus::NotFound }],
    )
    .expect("tags");
    let (after, _, _) = page_spans(&tagged.pdf);
    let one = after.iter().find(|s| s.text == "1").expect("1");
    let two = after.iter().find(|s| s.text == "2").expect("2");
    assert!((one.at[1] - two.at[1]).abs() > 4.0, "{:?} vs {:?}", one.at, two.at);
}

#[test]
fn tags_that_do_not_fit_the_print_are_skipped_by_name() {
    let original = print("BT /F1 12 Tf 600 400 Td (2.362) Tj ET", None);
    let tagged = tag_print(
        &original,
        &[
            Tag { number: 7, page: 2, area: [0.1, 0.1, 0.2, 0.2], status: TagStatus::Waiting },
            Tag { number: 8, page: 1, area: [f64::NAN, 0.1, 0.2, 0.2], status: TagStatus::Waiting },
            Tag { number: 9, page: 1, area: [0.3, 0.1, 0.2, 0.2], status: TagStatus::Waiting },
            Tag { number: 10, page: 1, area: [0.1, 0.1, 0.2, 0.2], status: TagStatus::LeftOut },
        ],
    )
    .expect("tags");
    assert_eq!(tagged.drawn, 1);
    assert_eq!(tagged.skipped.len(), 3, "{:?}", tagged.skipped);
    assert!(tagged.skipped.iter().any(|w| w.starts_with("F7: the print has no page 2")), "{:?}", tagged.skipped);
}

#[test]
fn what_is_not_a_print_is_refused_not_a_crash() {
    let tag = Tag { number: 1, page: 1, area: [0.1, 0.1, 0.2, 0.2], status: TagStatus::Waiting };
    for bytes in [&b""[..], b"not a pdf", b"%PDF-1.7\n1 0 obj << /Type /Catalog /Pages 9 0 R >> endobj\ntrailer << /Root 1 0 R >>\n%%EOF"] {
        let _ = tag_print(bytes, &[tag]);
    }
    let original = print("BT /F1 12 Tf 600 400 Td (2.362) Tj ET", None);
    for cut in [10, original.len() / 3, original.len() / 2, original.len() - 8] {
        let _ = tag_print(&original[..cut], &[tag]);
    }
    let too_many = vec![tag; MAX_TAGS + 1];
    assert!(tag_print(&original, &too_many).is_err());
}

#[test]
fn the_viewed_sheet_maps_back_onto_the_page_for_every_turn() {
    // A viewed corner goes back to the page corner it came from (Sheet::view's inverse).
    for (rotate, viewed, page) in [
        (0, [0.0, 0.0], [0.0, 0.0]),
        (90, [0.0, 0.0], [1224.0, 0.0]),
        (180, [0.0, 0.0], [1224.0, 792.0]),
        (270, [0.0, 0.0], [0.0, 792.0]),
        (90, [792.0, 1224.0], [0.0, 792.0]),
    ] {
        let bytes = print("", Some(rotate));
        let doc = Document::load_mem(&bytes).expect("loads");
        let id = *doc.get_pages().get(&1).expect("page 1");
        let sheet = Sheet::of(&doc, doc.get_dictionary(id).ok());
        let p = viewed_to_page_point(&sheet, viewed);
        assert!((p[0] - page[0]).abs() < 1e-9 && (p[1] - page[1]).abs() < 1e-9, "{rotate}: {viewed:?} -> {p:?}, want {page:?}");
    }
}
