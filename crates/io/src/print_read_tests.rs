use pdf_writer::{Finish, Name, Pdf, Rect, Ref};

use super::*;

/// A one-page PDF: `content` drawn with font `F1` (named `font`, 1000-unit widths of 500 when
/// `widths` is false) and an optional form `X1` drawing `form` through `matrix`.
fn pdf(content: &str, font: &str, rotate: Option<i32>, form: Option<(&str, [f32; 6])>) -> Vec<u8> {
    let (catalog, tree, page, font_id, content_id, form_id) = (Ref::new(1), Ref::new(2), Ref::new(3), Ref::new(4), Ref::new(5), Ref::new(6));
    let mut doc = Pdf::new();
    doc.catalog(catalog).pages(tree);
    doc.pages(tree).kids([page]).count(1);
    let mut p = doc.page(page);
    p.media_box(Rect::new(0.0, 0.0, 1224.0, 792.0)).parent(tree).contents(content_id);
    if let Some(r) = rotate {
        p.rotate(r);
    }
    {
        let mut res = p.resources();
        res.fonts().pair(Name(b"F1"), font_id);
        if form.is_some() {
            res.x_objects().pair(Name(b"X1"), form_id);
        }
    }
    p.finish();
    let mut f = doc.type1_font(font_id);
    f.base_font(Name(font.as_bytes())).encoding_predefined(Name(b"WinAnsiEncoding"));
    f.first_char(32);
    f.widths(vec![500.0; 95]);
    f.finish();
    doc.stream(content_id, content.as_bytes());
    if let Some((body, m)) = form {
        let mut x = doc.form_xobject(form_id, body.as_bytes());
        x.bbox(Rect::new(0.0, 0.0, 1224.0, 792.0)).matrix(m);
        x.resources().fonts().pair(Name(b"F1"), font_id);
        x.finish();
    }
    doc.finish()
}

fn spans(bytes: &[u8]) -> Vec<TextSpan> {
    let text = read_print_text(bytes).expect("reads");
    assert_eq!(text.pages.len(), 1);
    text.pages[0].spans.clone()
}

fn near(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-6
}

#[test]
fn words_on_one_baseline_join_and_far_words_part() {
    // 10 pt Helvetica-like glyphs of half an em: "2X" ends at 110 pt; ".177 THRU" starts 3 pt on
    // (0.3 em: a space); "STK." far to the right is its own span.
    let s = spans(&pdf("BT /F1 10 Tf 100 200 Td (2X) Tj 13 0 Td (.177 THRU) Tj ET BT /F1 10 Tf 400 200 Td (STK.) Tj ET", "Helvetica", None, None));
    let texts: Vec<&str> = s.iter().map(|s| s.text.as_str()).collect();
    assert_eq!(texts, ["2X .177 THRU", "STK."]);
    let first = &s[0];
    assert!(near(first.at[0], 100.0 * MM_PER_PT) && near(first.at[1], 200.0 * MM_PER_PT), "{:?}", first.at);
    assert!(near(first.angle, 0.0));
    assert!(near(first.size, 10.0 * MM_PER_PT));
    // 2 glyphs, 3 pt gap, 9 glyphs: 5 + 5 + 3 + 45 = 58 pt.
    assert!(near(first.length, 58.0 * MM_PER_PT), "{}", first.length);
}

#[test]
fn kerning_in_a_shown_array_keeps_one_span() {
    let s = spans(&pdf("BT /F1 12 Tf 50 50 Td [(1.2) -20 (50) 40 (0)] TJ ET", "Helvetica", None, None));
    assert_eq!(s.len(), 1);
    assert_eq!(s[0].text, "1.2500");
}

#[test]
fn turned_text_reads_along_its_own_direction() {
    // Text turned a quarter counter-clockwise, as ordinate dims along X are.
    let s = spans(&pdf("BT /F1 10 Tf 0 1 -1 0 300 100 Tm (4.887) Tj ET", "Helvetica", None, None));
    assert_eq!(s.len(), 1);
    assert!(near(s[0].angle, 90.0), "{}", s[0].angle);
    assert!(near(s[0].at[0], 300.0 * MM_PER_PT) && near(s[0].at[1], 100.0 * MM_PER_PT));
    assert!(near(s[0].corners[1][1], 125.0 * MM_PER_PT + 0.0), "{:?}", s[0].corners);
}

#[test]
fn text_inside_a_form_is_placed_through_the_form() {
    let s =
        spans(&pdf("q 1 0 0 1 10 20 cm /X1 Do Q", "Helvetica", None, Some(("BT /F1 10 Tf 100 100 Td (R.06) Tj ET", [2.0, 0.0, 0.0, 2.0, 5.0, 5.0]))));
    assert_eq!(s.len(), 1);
    assert_eq!(s[0].text, "R.06");
    // Form matrix (scale 2, +5) then the page's +10, +20.
    assert!(near(s[0].at[0], 215.0 * MM_PER_PT) && near(s[0].at[1], 225.0 * MM_PER_PT), "{:?}", s[0].at);
    assert!(near(s[0].size, 20.0 * MM_PER_PT));
}

#[test]
fn a_turned_page_is_read_as_it_is_viewed() {
    let text = read_print_text(&pdf("BT /F1 10 Tf 100 200 Td (A) Tj ET", "Helvetica", Some(90), None)).expect("reads");
    let page = &text.pages[0];
    assert_eq!(page.rotate, 90);
    assert!(near(page.width_mm, 792.0 * MM_PER_PT) && near(page.height_mm, 1224.0 * MM_PER_PT));
    let s = &page.spans[0];
    // Turned a quarter clockwise: (x, y) is seen at (y, width - x), reading downward.
    assert!(near(s.at[0], 200.0 * MM_PER_PT) && near(s.at[1], 1124.0 * MM_PER_PT), "{:?}", s.at);
    assert!(near(s.angle, -90.0), "{}", s.angle);
}

#[test]
fn a_drafting_symbol_font_reads_as_its_symbols() {
    let s = spans(&pdf("BT /F1 10 Tf 100 100 Td (n3.4 ` .5~ THRU) Tj ET", "ABCDEF+AIGDT", None, None));
    assert_eq!(s[0].text, "\u{2300}3.4 \u{00B1} .5\u{00B0} THRU");
    // The same letters in a text font stay letters.
    let s = spans(&pdf("BT /F1 10 Tf 100 100 Td (n3.4) Tj ET", "ArialMT", None, None));
    assert_eq!(s[0].text, "n3.4");
}

#[test]
fn stacked_values_are_separate_spans() {
    // A stacked limit: upper value above the lower one, each its own span.
    let s = spans(&pdf(
        "BT /F1 10 Tf 100 100 Td (1.251) Tj ET BT /F1 6 Tf 130 104 Td (+.001) Tj ET BT /F1 6 Tf 130 97 Td (-.000) Tj ET",
        "Helvetica",
        None,
        None,
    ));
    let texts: Vec<&str> = s.iter().map(|s| s.text.as_str()).collect();
    assert_eq!(texts, ["1.251", "+.001", "-.000"]);
}

#[test]
fn what_is_not_a_pdf_is_refused_not_a_crash() {
    for junk in [&b""[..], b"%PDF-1.7\n", b"not a pdf at all", &[0xFFu8; 4096]] {
        assert!(read_print_text(junk).is_err());
    }
    // A page whose content is garbage reads as a page with no text.
    let text = read_print_text(&pdf("BT /F1 10 Tf (unterminated", "Helvetica", None, None));
    if let Ok(text) = text {
        assert!(text.pages[0].spans.len() <= 1);
    }
}

#[test]
fn glyphs_placed_one_by_one_join_into_one_span() {
    // Some writers (SolidCraft's own sheet PDFs among them) place every glyph with its own Tm.
    let s = spans(&pdf("BT /F1 10 Tf 1 0 0 1 100 100 Tm (2.) Tj 1 0 0 1 110 100 Tm (36) Tj 1 0 0 1 120 100 Tm (2) Tj ET", "Helvetica", None, None));
    assert_eq!(s.len(), 1);
    assert_eq!(s[0].text, "2.362");
}

#[test]
fn broken_and_cut_short_pdfs_are_refused_or_read_never_a_crash() {
    let whole = pdf(
        "BT /F1 12 Tf 100 700 Td (2X .177 THRU) Tj ET q 1 0 0 1 10 10 cm /X1 Do Q",
        "Helvetica",
        Some(90),
        Some(("BT /F1 10 Tf 0 0 Td (1.250) Tj ET", [1.0, 0.0, 0.0, 1.0, 50.0, 50.0])),
    );
    assert!(read_print_text(&whole).is_ok());
    // Every cut a seventh of the way along, byte by byte.
    for end in (0..whole.len()).step_by(7) {
        let _ = read_print_text(&whole[..end]);
    }
    // A few hundred seeded byte flips.
    let mut seed: u64 = 0x5e_ed0f_9a17;
    for _ in 0..300 {
        let mut broken = whole.clone();
        for _ in 0..4 {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            let at = (seed >> 33) as usize % broken.len();
            broken[at] ^= (seed >> 24) as u8 | 1;
        }
        let _ = read_print_text(&broken);
    }
}
