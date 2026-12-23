use std::sync::atomic::Ordering;

use pdf_writer::{Finish, Name, Pdf, Rect, Ref};

use super::*;

/// A 17 x 11 print turned by `rotate` drawing `content`, with Helvetica (not embedded) as `F1`.
fn print(content: &[u8], rotate: Option<i32>) -> Vec<u8> {
    let (catalog, tree, page, font, stream) = (Ref::new(1), Ref::new(2), Ref::new(3), Ref::new(4), Ref::new(5));
    let mut doc = Pdf::new();
    doc.catalog(catalog).pages(tree);
    doc.pages(tree).kids([page]).count(1);
    let mut p = doc.page(page);
    p.media_box(Rect::new(0.0, 0.0, 1224.0, 792.0)).parent(tree).contents(stream);
    if let Some(r) = rotate {
        p.rotate(r);
    }
    p.resources().fonts().pair(Name(b"F1"), font);
    p.finish();
    doc.type1_font(font).base_font(Name(b"Helvetica")).encoding_predefined(Name(b"WinAnsiEncoding"));
    doc.stream(stream, content);
    doc.finish()
}

const SQUARE: &[u8] = b"0 0 0 rg 100 100 100 100 re f";

fn dark(p: &PagePicture, x: u32, y: u32) -> bool {
    let i = ((y * p.width + x) * 4) as usize;
    p.rgba[i] < 64
}

#[test]
fn a_page_is_drawn_as_it_is_viewed() {
    let _turn = one_at_a_time();
    let flat = render_page(&print(SQUARE, None), 1, 1224).expect("draws");
    assert_eq!((flat.width, flat.height), (1224, 792));
    // The square sits 100..200 pt from the left and from the bottom.
    assert!(dark(&flat, 150, 792 - 150) && !dark(&flat, 600, 400));
    let turned = render_page(&print(SQUARE, Some(90)), 1, 1224).expect("draws");
    assert_eq!((turned.width, turned.height), (792, 1224), "turned a quarter, the sheet stands up");
    // Seen turned clockwise, the page's lower left is the top left.
    assert!(dark(&turned, 150, 150), "square at the top left");
    assert!(turned.rgba.chunks(4).all(|p| p[3] == 255), "opaque, white behind");
}

#[test]
fn text_in_a_font_the_print_does_not_carry_is_still_drawn() {
    let _turn = one_at_a_time();
    // Helvetica named, not embedded: the stand-in font draws the letters.
    let drawn = render_page(&print(b"BT /F1 60 Tf 100 600 Td (HHHH) Tj ET", None), 1, 1224).expect("draws");
    let anywhere = (100..300u32).flat_map(|x| (792 - 660..792 - 600u32).map(move |y| (x, y))).filter(|&(x, y)| dark(&drawn, x, y)).count();
    assert!(anywhere > 200, "ink where the text is: {anywhere} dark pixels");
    let blank = render_page(&print(b"", None), 1, 1224).expect("draws");
    assert!(!(100..300u32).any(|x| (792 - 660..792 - 600u32).any(|y| dark(&blank, x, y))));
}

#[test]
fn what_is_not_a_print_is_refused_not_a_crash() {
    let _turn = one_at_a_time();
    for bad in [&b""[..], b"not a pdf", b"%PDF-1.7\n1 0 obj << /Type /Catalog /Pages 9 0 R >> endobj\ntrailer << /Root 1 0 R >>\n%%EOF"] {
        let err = render_page(bad, 1, 800).expect_err("refused").to_string();
        assert!(err.starts_with("page 1 could not be drawn"), "{err}");
    }
    let good = print(SQUARE, None);
    assert!(render_page(&good, 2, 800).is_err(), "no page 2");
    assert!(render_page(&good, 0, 800).is_err(), "pages count from 1");
    assert!(render_page(&good, MAX_PAGES + 1, 800).is_err());
    for cut in [10, good.len() / 3, good.len() / 2, good.len() - 8] {
        let _ = render_page(&good[..cut], 1, 800);
    }
    let big = render_page(&good, 1, u32::MAX).expect("draws");
    assert!(big.width.max(big.height) <= MAX_SIDE_PX);
}

#[test]
fn deeply_nested_drawing_is_refused_or_drawn_never_a_crash() {
    let _turn = one_at_a_time();
    // Saved states, a nested array and a nested dictionary, each far deeper than any print.
    let depth = 100_000;
    let states = [b"q ".repeat(depth), SQUARE.to_vec(), b" Q".repeat(depth)].concat();
    let _ = render_page(&print(&states, None), 1, 400);
    let arrays = [b"[".repeat(depth), b"]".repeat(depth), b" pop".to_vec()].concat();
    let _ = render_page(&print(&arrays, None), 1, 400);
    let mut nested = print(SQUARE, None);
    let at = nested.windows(7).position(|w| w == b"trailer").unwrap_or(nested.len());
    let deep = [b"9 0 obj ".to_vec(), b"<< /A ".repeat(depth), b">>".repeat(depth), b" endobj\n".to_vec()].concat();
    nested.splice(at..at, deep);
    let _ = render_page(&nested, 1, 400);
}

/// The drawing threads are counted across the whole test binary, so the tests that start them
/// take turns.
static DRAWING: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn one_at_a_time() -> std::sync::MutexGuard<'static, ()> {
    DRAWING.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn slow_print() -> Vec<u8> {
    print(&[b"0 0 0 rg ".to_vec(), b"100 100 900 500 re f ".repeat(200_000)].concat(), None)
}

#[test]
fn a_page_that_takes_too_long_is_given_up() {
    let _turn = one_at_a_time();
    let err = render_within(&slow_print(), 1, 2000, Duration::from_millis(1));
    assert!(err.is_err_and(|e| e.to_string().contains("took longer")), "given up, not waited on");
    wait_for_none_running();
}

#[test]
fn drawings_given_up_cannot_pile_up() {
    let _turn = one_at_a_time();
    wait_for_none_running();
    let slow = slow_print();
    for _ in 0..MAX_RUNNING {
        let err = render_within(&slow, 1, 2000, Duration::from_millis(1));
        assert!(err.is_err_and(|e| e.to_string().contains("took longer")));
    }
    let started = std::time::Instant::now();
    assert!(all_busy());
    assert_eq!(render_within(&slow, 1, 2000, Duration::from_secs(60)).expect("not this page's failure"), None, "no place free");
    let err = render_page(&slow, 1, 2000).expect_err("refused");
    assert!(err.to_string().contains("still running"), "{err}");
    assert!(started.elapsed() < Duration::from_secs(1), "refused at once");
    wait_for_none_running();
    assert!(render_page(&print(SQUARE, None), 1, 400).is_ok(), "drawing again once they have finished");
}

fn wait_for_none_running() {
    while RUNNING.load(Ordering::Acquire) > 0 {
        std::thread::sleep(Duration::from_millis(20));
    }
}
