use cad_geom::det::DetMath;
use pdf_writer::{Finish, Name, Pdf, Rect, Ref};

use super::*;
use crate::print_read::MM_PER_PT;

/// A one-page 17 x 11 inch sheet drawing `content`, and `form` as `X1` through `matrix`.
fn sheet(content: &str, rotate: Option<i32>, form: Option<(&str, [f32; 6])>) -> Vec<u8> {
    let (catalog, tree, page, content_id, form_id) = (Ref::new(1), Ref::new(2), Ref::new(3), Ref::new(4), Ref::new(5));
    let mut doc = Pdf::new();
    doc.catalog(catalog).pages(tree);
    doc.pages(tree).kids([page]).count(1);
    let mut p = doc.page(page);
    p.media_box(Rect::new(0.0, 0.0, 1224.0, 792.0)).parent(tree).contents(content_id);
    if let Some(r) = rotate {
        p.rotate(r);
    }
    if form.is_some() {
        p.resources().x_objects().pair(Name(b"X1"), form_id);
    }
    p.finish();
    doc.stream(content_id, content.as_bytes());
    if let Some((body, m)) = form {
        doc.form_xobject(form_id, body.as_bytes()).bbox(Rect::new(0.0, 0.0, 1224.0, 792.0)).matrix(m);
    }
    doc.finish()
}

fn near(a: [f64; 2], b: [f64; 2]) -> bool {
    (a[0] - b[0]).abs() < 1e-3 && (a[1] - b[1]).abs() < 1e-3
}

const CIRCLE: &str =
    "118 200 m 118 209.94 109.94 218 100 218 c 90.06 218 82 209.94 82 200 c 82 190.06 90.06 182 100 182 c 109.94 182 118 190.06 118 200 c S";

#[test]
fn drawn_lines_come_out_where_the_sheet_shows_them() {
    let read =
        read_page_lines(&sheet("q 2 0 0 2 10 20 cm 0 0 m 72 0 l 72 36 l h S Q 100 100 50 30 re f 5 5 m 9 9 l n", None, None), 1).expect("reads");
    assert!((read.width_mm - 431.8).abs() < 1e-6 && (read.height_mm - 279.4).abs() < 1e-6 && !read.cut_short);
    // Three sides of the triangle and four of the box; the path that only clips is not drawn.
    assert_eq!(read.lines.len(), 7, "{:?}", read.lines);
    let at = |x: f64, y: f64| [x * MM_PER_PT, y * MM_PER_PT];
    assert!(near(read.lines[0][0], at(10.0, 20.0)) && near(read.lines[0][1], at(154.0, 20.0)), "{:?}", read.lines[0]);
    assert!(near(read.lines[2][1], at(10.0, 20.0)), "closed");
    assert!(near(read.lines[4][1], at(150.0, 130.0)));
}

#[test]
fn a_circle_drawn_in_arcs_or_in_short_lines_is_one_circle() {
    let mut chords = String::from("318 200 m ");
    for k in 1..24 {
        let a = f64::from(k) * std::f64::consts::TAU / 24.0;
        chords += &format!("{:.4} {:.4} l ", 300.0 + 18.0 * a.det_cos(), 200.0 + 18.0 * a.det_sin());
    }
    let read = read_page_lines(&sheet(&format!("{CIRCLE} {chords} h S"), None, None), 1).expect("reads");
    assert_eq!(read.circles.len(), 2, "{:?}", read.circles);
    for ((center, radius), x) in read.circles.iter().zip([100.0, 300.0]) {
        assert!((center[0] - x * MM_PER_PT).abs() < 0.05 && (center[1] - 200.0 * MM_PER_PT).abs() < 0.05, "{center:?}");
        assert!((radius - 18.0 * MM_PER_PT).abs() < 0.05, "{radius}");
    }
}

#[test]
fn a_turned_page_and_a_form_are_read_as_viewed() {
    let form = Some(("0 0 m 72 0 l S", [1.0, 0.0, 0.0, 1.0, 100.0, 50.0]));
    let read = read_page_lines(&sheet("/X1 Do", Some(90), form), 1).expect("reads");
    assert!((read.width_mm - 279.4).abs() < 1e-6 && (read.height_mm - 431.8).abs() < 1e-6);
    // Turned a quarter clockwise: the sheet's right is the page's up, its down the page's right.
    let at = |x: f64, y: f64| [x * MM_PER_PT, y * MM_PER_PT];
    assert_eq!(read.lines.len(), 1);
    assert!(near(read.lines[0][0], at(50.0, 1224.0 - 100.0)) && near(read.lines[0][1], at(50.0, 1224.0 - 172.0)), "{:?}", read.lines[0]);
}

#[test]
fn what_cannot_be_read_is_an_error_never_a_crash() {
    assert!(read_page_lines(b"not a pdf", 1).is_err());
    let good = sheet(&format!("{CIRCLE} 0 0 m 10 10 l S"), None, None);
    assert!(read_page_lines(&good, 2).is_err(), "no such page");
    // Cut short anywhere, or with odd operands: read or refused.
    for end in (0..good.len()).step_by(97) {
        let _ = read_page_lines(&good[..end], 1);
    }
    for odd in ["l l l S", "1 m h h S Q Q Q", "1e39 1e39 m 5 5 l S", "0 0 m 1 1 1 c S", "/X1 Do", "0 0 0 0 0 0 cm 1 1 m 2 2 l S"] {
        let read = read_page_lines(&sheet(odd, None, None), 1).expect("reads");
        assert!(read.lines.iter().flatten().flatten().all(|v| v.is_finite()), "{odd}");
    }
}

#[test]
fn a_form_that_draws_itself_stops() {
    // The form has no resources of its own, so it finds itself by the page's.
    let read = read_page_lines(&sheet("/X1 Do", None, Some(("0 0 m 9 0 l S /X1 Do", [1.0, 0.0, 0.0, 1.0, 1.0, 1.0]))), 1).expect("reads");
    assert!(read.cut_short && read.lines.len() <= MAX_FORM_DEPTH + 1, "{}", read.lines.len());
}
