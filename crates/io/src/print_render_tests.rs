use pdf_writer::{Finish, Name, Pdf, Rect, Ref};

use super::*;

/// A 17 x 11 print turned by `rotate` with a filled black square near the page's lower left.
fn print(rotate: Option<i32>) -> Vec<u8> {
    let (catalog, tree, page, content) = (Ref::new(1), Ref::new(2), Ref::new(3), Ref::new(4));
    let mut doc = Pdf::new();
    doc.catalog(catalog).pages(tree);
    doc.pages(tree).kids([page]).count(1);
    let mut p = doc.page(page);
    p.media_box(Rect::new(0.0, 0.0, 1224.0, 792.0)).parent(tree).contents(content);
    if let Some(r) = rotate {
        p.rotate(r);
    }
    p.finish();
    doc.stream(content, b"0 0 0 rg 100 100 100 100 re f");
    doc.finish()
}

fn dark(p: &PagePicture, x: u32, y: u32) -> bool {
    let i = ((y * p.width + x) * 4) as usize;
    p.rgba[i] < 64
}

#[test]
fn a_page_is_drawn_as_it_is_viewed() {
    let flat = render_page(&print(None), 1, 1224).expect("draws");
    assert_eq!((flat.width, flat.height), (1224, 792));
    // The square sits 100..200 pt from the left and from the bottom.
    assert!(dark(&flat, 150, 792 - 150) && !dark(&flat, 600, 400));
    let turned = render_page(&print(Some(90)), 1, 1224).expect("draws");
    assert_eq!((turned.width, turned.height), (792, 1224), "turned a quarter, the sheet stands up");
    // Seen turned clockwise, the page's lower left is the top left.
    assert!(dark(&turned, 150, 150), "square at the top left");
    assert!(turned.rgba.chunks(4).all(|p| p[3] == 255), "opaque, white behind");
}

#[test]
fn what_is_not_a_print_is_refused_not_a_crash() {
    assert!(render_page(b"", 1, 800).is_err());
    assert!(render_page(b"not a pdf", 1, 800).is_err());
    let good = print(None);
    assert!(render_page(&good, 2, 800).is_err(), "no page 2");
    assert!(render_page(&good, 0, 800).is_err(), "pages count from 1");
    for cut in [10, good.len() / 3, good.len() / 2, good.len() - 8] {
        let _ = render_page(&good[..cut], 1, 800);
    }
    let big = render_page(&good, 1, u32::MAX).expect("draws");
    assert!(big.width.max(big.height) <= MAX_SIDE_PX);
}
