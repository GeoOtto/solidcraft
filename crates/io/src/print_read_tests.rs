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

/// A one-page landscape letter sheet (792 x 612 pt) that draws picture `Im1` over the whole page;
/// `image` fills in the picture's dictionary.
fn scan_pdf(data: &[u8], rotate: Option<i32>, image: impl FnOnce(&mut pdf_writer::writers::ImageXObject)) -> Vec<u8> {
    let (catalog, tree, page, content_id, image_id) = (Ref::new(1), Ref::new(2), Ref::new(3), Ref::new(4), Ref::new(5));
    let mut doc = Pdf::new();
    doc.catalog(catalog).pages(tree);
    doc.pages(tree).kids([page]).count(1);
    let mut p = doc.page(page);
    p.media_box(Rect::new(0.0, 0.0, 792.0, 612.0)).parent(tree).contents(content_id);
    if let Some(r) = rotate {
        p.rotate(r);
    }
    p.resources().x_objects().pair(Name(b"Im1"), image_id);
    p.finish();
    doc.stream(content_id, b"q 792 0 0 612 0 0 cm /Im1 Do Q");
    let mut x = doc.image_xobject(image_id, data);
    image(&mut x);
    x.finish();
    doc.finish()
}

fn one_picture(bytes: &[u8]) -> PagePicture {
    let mut pictures = page_pictures(bytes, 1).expect("pictures");
    assert_eq!(pictures.len(), 1);
    pictures.remove(0)
}

fn gray_pixels(png: &[u8]) -> (u32, u32, Vec<u8>) {
    let img = image::load_from_memory_with_format(png, image::ImageFormat::Png).expect("a PNG").to_luma8();
    (img.width(), img.height(), img.into_raw())
}

#[test]
fn a_scans_gray_picture_comes_out_with_where_its_pixels_sit() {
    let samples = [0u8, 64, 128, 255, 255, 128, 64, 0];
    let bytes = scan_pdf(&samples, None, |x| {
        x.width(4).height(2).bits_per_component(8).color_space_name(Name(b"DeviceGray"));
    });
    let pic = one_picture(&bytes);
    assert_eq!((pic.format, pic.width_px, pic.height_px), ("png", 4, 2));
    assert_eq!(gray_pixels(&pic.bytes), (4, 2, samples.to_vec()));
    // Pixel (0, 0) is the sheet's top-left corner; x runs right 198 pt a pixel, y down 306 pt.
    let mm = 25.4 / 72.0;
    let m = pic.to_sheet_mm;
    let want = [198.0 * mm, 0.0, 0.0, -306.0 * mm, 0.0, 612.0 * mm];
    assert!(m.iter().zip(want).all(|(a, b)| near(*a, b)), "{m:?}");
    assert!(near(pic.width_mm, 792.0 * mm) && near(pic.height_mm, 612.0 * mm));
}

#[test]
fn a_turned_scan_page_places_its_pixels_as_viewed() {
    let bytes = scan_pdf(&[0u8; 8], Some(90), |x| {
        x.width(4).height(2).bits_per_component(8).color_space_name(Name(b"DeviceGray"));
    });
    let pic = one_picture(&bytes);
    // Turned a quarter clockwise: the picture's top-left lands at the viewed sheet's top-right.
    let mm = 25.4 / 72.0;
    let m = pic.to_sheet_mm;
    let at = |x: f64, y: f64| [m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5]];
    let corner = at(0.0, 0.0);
    assert!(near(corner[0], 612.0 * mm) && near(corner[1], 792.0 * mm), "{m:?}");
    let far = at(4.0, 2.0);
    assert!(near(far[0], 0.0) && near(far[1], 0.0), "{m:?}");
    assert!(near(pic.width_mm, 612.0 * mm));
}

#[test]
fn a_scans_jpeg_is_passed_through_as_stored() {
    let jpeg = [0xFFu8, 0xD8, 0xFF, 0xE0, 1, 2, 3, 4, 0xFF, 0xD9];
    let bytes = scan_pdf(&jpeg, None, |x| {
        x.filter(pdf_writer::Filter::DctDecode);
        x.width(1700).height(1100).bits_per_component(8).color_space_name(Name(b"DeviceGray"));
    });
    let pic = one_picture(&bytes);
    assert_eq!((pic.format, pic.bytes.as_slice(), pic.width_px), ("jpg", jpeg.as_slice(), 1700));
}

#[test]
fn a_black_and_white_fax_scan_is_decoded() {
    // 16 x 3: a black bar across the middle row's left half.
    let rows: [[bool; 16]; 3] = [[false; 16], std::array::from_fn(|i| i < 8), [false; 16]];
    let mut enc = fax::encoder::Encoder::new(fax::VecWriter::new());
    for row in &rows {
        enc.encode_line(row.iter().map(|b| if *b { fax::Color::Black } else { fax::Color::White }), 16).expect("encodes");
    }
    let data = enc.finish().expect("ends").finish();
    let bytes = scan_pdf(&data, None, |x| {
        x.filter(pdf_writer::Filter::CcittFaxDecode);
        x.decode_parms().k(-1).columns(16).rows(3);
        x.width(16).height(3).bits_per_component(1).color_space_name(Name(b"DeviceGray"));
    });
    let pic = one_picture(&bytes);
    let want: Vec<u8> = rows.iter().flatten().map(|b| if *b { 0 } else { 255 }).collect();
    assert_eq!(gray_pixels(&pic.bytes), (16, 3, want));
    assert_eq!(pic.short_rows, 0);
}

/// 64 rows of a 64-wide checker band, fax-coded.
fn fax_rows() -> (Vec<u8>, Vec<Vec<bool>>) {
    let rows: Vec<Vec<bool>> = (0..64).map(|y| (0..64).map(|x| (x / 4 + y / 4) % 2 == 0).collect()).collect();
    let mut enc = fax::encoder::Encoder::new(fax::VecWriter::new());
    for row in &rows {
        enc.encode_line(row.iter().map(|b| if *b { fax::Color::Black } else { fax::Color::White }), 64).expect("encodes");
    }
    (enc.finish().expect("ends").finish(), rows)
}

fn fax_pdf(data: &[u8], k: i32, byte_align: bool) -> Vec<u8> {
    scan_pdf(data, None, |x| {
        x.filter(pdf_writer::Filter::CcittFaxDecode);
        let mut parms = x.decode_parms();
        parms.k(k).columns(64).rows(64);
        if byte_align {
            parms.encoded_byte_align(true);
        }
        drop(parms);
        x.width(64).height(64).bits_per_component(1).color_space_name(Name(b"DeviceGray"));
    })
}

#[test]
fn a_fax_scan_cut_short_says_how_many_rows_are_missing() {
    let (data, rows) = fax_rows();
    let pic = one_picture(&fax_pdf(&data[..data.len() / 2], -1, false));
    assert!(pic.short_rows > 0 && pic.short_rows < 64, "{}", pic.short_rows);
    let (_, _, got) = gray_pixels(&pic.bytes);
    let kept = 64 - pic.short_rows as usize;
    let want: Vec<u8> = rows[..kept].iter().flatten().map(|b| if *b { 0 } else { 255 }).collect();
    assert_eq!(&got[..kept * 64], want.as_slice(), "the rows decoded are the picture's own");
    assert!(got[kept * 64..].iter().all(|v| *v == 255));
}

#[test]
fn fax_kinds_not_tried_here_are_refused_by_name() {
    let (data, _) = fax_rows();
    let e = page_pictures(&fax_pdf(&data, 0, false), 1).expect_err("Group 3");
    assert!(e.to_string().contains("Group 3"), "{e}");
    let e = page_pictures(&fax_pdf(&data, -1, true), 1).expect_err("byte-aligned");
    assert!(e.to_string().contains("byte-aligned"), "{e}");
    // A JPEG turned negative or stored as CMYK is refused, not shown wrong.
    let jpeg = [0xFFu8, 0xD8, 0xFF, 0xD9];
    let inverted = scan_pdf(&jpeg, None, |x| {
        x.filter(pdf_writer::Filter::DctDecode);
        x.width(8).height(8).bits_per_component(8).color_space_name(Name(b"DeviceGray")).decode([1.0, 0.0]);
    });
    assert!(page_pictures(&inverted, 1).expect_err("inverted").to_string().contains("inverted"));
    let cmyk = scan_pdf(&jpeg, None, |x| {
        x.filter(pdf_writer::Filter::DctDecode);
        x.width(8).height(8).bits_per_component(8).color_space_name(Name(b"DeviceCMYK"));
    });
    assert!(page_pictures(&cmyk, 1).expect_err("CMYK").to_string().contains("CMYK"));
}

#[test]
fn one_bit_samples_with_a_turned_decode_come_out_the_right_way() {
    // 8 x 1, bits 1010 0000; Decode [1 0] makes a 1 bit black.
    let bytes = scan_pdf(&[0b1010_0000], None, |x| {
        x.width(8).height(1).bits_per_component(1).color_space_name(Name(b"DeviceGray")).decode([1.0, 0.0]);
    });
    let pic = one_picture(&bytes);
    assert_eq!(gray_pixels(&pic.bytes).2, [0, 255, 0, 255, 255, 255, 255, 255]);
}

#[test]
fn a_page_with_no_picture_or_an_unread_kind_says_so() {
    let text_only = pdf("BT /F1 12 Tf 100 100 Td (1.250) Tj ET", "Helvetica", None, None);
    let e = page_pictures(&text_only, 1).expect_err("no picture");
    assert!(e.to_string().contains("draws no picture"), "{e}");
    assert!(page_pictures(&text_only, 2).expect_err("no page").to_string().contains("no page 2"));
    let jbig2 = scan_pdf(&[0u8; 4], None, |x| {
        x.filter(pdf_writer::Filter::Jbig2Decode);
        x.width(4).height(4).bits_per_component(1).color_space_name(Name(b"DeviceGray"));
    });
    assert!(page_pictures(&jbig2, 1).expect_err("JBIG2").to_string().contains("JBIG2"));
    // Samples short of the picture's size are refused, not read past.
    let short = scan_pdf(&[0u8; 3], None, |x| {
        x.width(4).height(4).bits_per_component(8).color_space_name(Name(b"DeviceGray"));
    });
    assert!(page_pictures(&short, 1).is_err());
}

#[test]
fn a_picture_placed_turned_is_placed_through_its_whole_matrix() {
    // Placed a quarter turn counter-clockwise over the page: "0 612 -792 0 792 0 cm" puts the
    // image's x along the sheet's y. With the page's origin at (100, 50) its box starts there.
    let (catalog, tree, page, content_id, image_id) = (Ref::new(1), Ref::new(2), Ref::new(3), Ref::new(4), Ref::new(5));
    let mut doc = Pdf::new();
    doc.catalog(catalog).pages(tree);
    doc.pages(tree).kids([page]).count(1);
    let mut p = doc.page(page);
    p.media_box(Rect::new(100.0, 50.0, 892.0, 662.0)).parent(tree).contents(content_id);
    p.resources().x_objects().pair(Name(b"Im1"), image_id);
    p.finish();
    doc.stream(content_id, b"q 0 612 -792 0 892 50 cm /Im1 Do Q");
    let mut x = doc.image_xobject(image_id, &[0u8; 8]);
    x.width(4).height(2).bits_per_component(8).color_space_name(Name(b"DeviceGray"));
    x.finish();
    let pic = one_picture(&doc.finish());
    let mm = 25.4 / 72.0;
    let m = pic.to_sheet_mm;
    let at = |x: f64, y: f64| [m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5]];
    // Image space (0, 1), the picture's top-left, goes to (892 - 792, 50) - origin = (0, 0)... worked through:
    // (u, v) -> (-792 v + 892, 612 u + 50); top-left (0, 1) -> (100, 50) -> sheet (0, 0).
    let tl = at(0.0, 0.0);
    assert!(near(tl[0], 0.0) && near(tl[1], 0.0), "{m:?}");
    // One pixel right is a quarter of 612 pt up the sheet; one pixel down is half of 792 pt right.
    assert!(near(m[0], 0.0) && near(m[1], 153.0 * mm) && near(m[2], 396.0 * mm) && near(m[3], 0.0), "{m:?}");
    let far = at(4.0, 2.0);
    assert!(near(far[0], 792.0 * mm) && near(far[1], 612.0 * mm), "{m:?}");
}

#[test]
fn every_picture_on_a_page_comes_out_biggest_first() {
    let (catalog, tree, page, content_id, small, big) = (Ref::new(1), Ref::new(2), Ref::new(3), Ref::new(4), Ref::new(5), Ref::new(6));
    let mut doc = Pdf::new();
    doc.catalog(catalog).pages(tree);
    doc.pages(tree).kids([page]).count(1);
    let mut p = doc.page(page);
    p.media_box(Rect::new(0.0, 0.0, 792.0, 612.0)).parent(tree).contents(content_id);
    p.resources().x_objects().pairs([(Name(b"S"), small), (Name(b"B"), big)]);
    p.finish();
    doc.stream(content_id, b"q 50 0 0 50 10 10 cm /S Do Q q 700 0 0 500 60 60 cm /B Do Q");
    for (id, w) in [(small, 1), (big, 2)] {
        let samples = vec![128u8; w];
        let mut x = doc.image_xobject(id, &samples);
        x.width(w as i32).height(1).bits_per_component(8).color_space_name(Name(b"DeviceGray"));
        x.finish();
    }
    let pictures = page_pictures(&doc.finish(), 1).expect("pictures");
    let got: Vec<(u32, u32)> = pictures.iter().map(|p| (p.picture, p.width_px)).collect();
    assert_eq!(got, [(1, 2), (2, 1)]);
}
