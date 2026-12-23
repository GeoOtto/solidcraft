use cad_geom::det::DetMath;

use super::*;

const IN: f64 = 25.4;

/// Lines round a box.
fn rect(x: f64, y: f64, w: f64, h: f64) -> Vec<[[f64; 2]; 2]> {
    let c = [[x, y], [x + w, y], [x + w, y + h], [x, y + h]];
    (0..4).map(|k| [c[k], c[(k + 1) % 4]]).collect()
}

fn ring((c, r): ([f64; 2], f64)) -> Vec<[f64; 2]> {
    (0..=48).map(|k| f64::from(k) * std::f64::consts::TAU / 48.0).map(|a| [c[0] + r * a.det_cos(), c[1] + r * a.det_sin()]).collect()
}

fn view(side: Side, lines: Vec<[[f64; 2]; 2]>, circles: Vec<([f64; 2], f64)>) -> ModelView {
    ModelView { side, curves: circles.iter().copied().map(ring).collect(), lines, circles }
}

/// A 3.000 x 2.000 x .750 plate with two Ø.500 holes and a Ø.250 one, its corner at the origin.
fn plate() -> Vec<ModelView> {
    let holes = [([0.75, 1.0], 0.25), ([2.25, 1.0], 0.25), ([1.5, 1.5], 0.125)];
    let holes = |up: f64| holes.iter().map(|(c, r)| ([c[0] * IN, up * c[1] * IN], r * IN)).collect::<Vec<_>>();
    let (l, w, t) = (3.0 * IN, 2.0 * IN, 0.75 * IN);
    vec![
        view(Side::Front, rect(0.0, 0.0, l, t), vec![]),
        view(Side::Back, rect(-l, 0.0, l, t), vec![]),
        view(Side::Top, rect(0.0, 0.0, l, w), holes(1.0)),
        view(Side::Bottom, rect(0.0, -w, l, w), holes(-1.0)),
        view(Side::Right, rect(0.0, 0.0, w, t), vec![]),
        view(Side::Left, rect(-w, 0.0, w, t), vec![]),
    ]
}

/// A 100 x 60 x 40 block, 20 high past x = 60, its corner at (10, 20, 5).
fn step() -> Vec<ModelView> {
    let ell = |s: f64| {
        let p = [[10.0, 5.0], [110.0, 5.0], [110.0, 25.0], [70.0, 25.0], [70.0, 45.0], [10.0, 45.0]].map(|[x, z]| [s * x, z]);
        (0..6).map(|k| [p[k], p[(k + 1) % 6]]).collect::<Vec<_>>()
    };
    let with = |mut lines: Vec<[[f64; 2]; 2]>, more: [[f64; 2]; 2]| {
        lines.push(more);
        lines
    };
    vec![
        view(Side::Front, ell(1.0), vec![]),
        view(Side::Back, ell(-1.0), vec![]),
        view(Side::Top, with(rect(10.0, 20.0, 100.0, 60.0), [[70.0, 20.0], [70.0, 80.0]]), vec![]),
        view(Side::Bottom, rect(10.0, -80.0, 100.0, 60.0), vec![]),
        view(Side::Right, with(rect(20.0, 5.0, 60.0, 40.0), [[20.0, 25.0], [80.0, 25.0]]), vec![]),
        view(Side::Left, rect(-80.0, 5.0, 60.0, 40.0), vec![]),
    ]
}

/// Draw a side of the model with its origin at `origin`.
fn draw(page: &mut PageLines, models: &[ModelView], side: Side, scale: f64, origin: [f64; 2]) {
    let m = models.iter().find(|m| m.side == side).expect("the side");
    let on = |p: [f64; 2]| [origin[0] + scale * p[0], origin[1] + scale * p[1]];
    page.lines.extend(m.lines.iter().map(|l| l.map(on)));
    page.curves.extend(m.curves.iter().map(|c| c.iter().map(|p| on(*p)).collect::<Vec<_>>()));
    page.circles.extend(m.circles.iter().map(|(c, r)| (on(*c), r * scale)));
}

/// A 17 x 11 inch sheet with a border and a title block.
fn sheet() -> PageLines {
    let mut page = PageLines { width_mm: 431.8, height_mm: 279.4, ..PageLines::default() };
    page.lines = rect(7.0, 7.0, 417.8, 265.4);
    page.lines.extend(rect(297.8, 7.0, 127.0, 53.0));
    page.lines.extend([[[297.8, 25.0], [424.8, 25.0]], [[361.0, 7.0], [361.0, 60.0]]]);
    page
}

fn text(words: &str, x: f64, y: f64) -> TextSpan {
    let (w, h) = (2.0 * words.len() as f64, 3.0);
    TextSpan {
        text: words.to_owned(),
        at: [x, y],
        corners: [[x, y], [x + w, y], [x + w, y + h], [x, y + h]],
        size: h,
        length: w,
        angle: 0.0,
        group: None,
    }
}

fn sides(found: &[FoundView]) -> Vec<Side> {
    let mut s: Vec<Side> = found.iter().map(|f| f.side).collect();
    s.sort_by_key(|s| Side::ALL.iter().position(|a| a == s));
    s
}

fn of(found: &[FoundView], side: Side) -> &FoundView {
    found.iter().find(|f| f.side == side).unwrap_or_else(|| panic!("no {side:?} in {found:?}"))
}

fn placed(f: &FoundView, scale: f64, origin: [f64; 2]) {
    assert!((f.scale / scale - 1.0).abs() < 1e-3, "{f:?}");
    assert!(sheet_length(minus(f.origin, origin)) < 0.1, "{f:?} should be at {origin:?}");
}

#[test]
fn every_side_faces_its_reader() {
    // Right-handed: the front is seen from -y, the top from +z, the right from +x.
    let out = [(Side::Front, -2), (Side::Back, 2), (Side::Top, 3), (Side::Bottom, -3), (Side::Right, 1), (Side::Left, -1)];
    for (side, toward) in out {
        assert_eq!(toward_reader(side.axes()), toward, "{side:?}");
    }
}

#[test]
fn a_plates_top_and_front_are_found_with_their_dimensions() {
    let models = plate();
    let mut page = sheet();
    let (top, front) = ([70.0, 134.0], [70.0, 81.0]);
    draw(&mut page, &models, Side::Top, 1.0, top);
    draw(&mut page, &models, Side::Front, 1.0, front);
    // 3.000 under the top view, .750 beside the front, a note far off, and the title block's text.
    let dim = page.lines.len();
    page.lines.extend([[[70.0, 130.0], [70.0, 120.0]], [[146.2, 130.0], [146.2, 120.0]], [[70.0, 122.0], [146.2, 122.0]]]);
    page.lines.extend([[[150.0, 81.0], [162.0, 81.0]], [[150.0, 100.05], [162.0, 100.05]], [[160.0, 81.0], [160.0, 100.05]]]);
    // The .750 stands 4 mm off its dimension line.
    let spans = vec![text("3.000", 100.0, 118.5), text(".750", 164.0, 89.0), text("NOTES:", 21.0, 40.0), text("SCALE 1:1", 366.0, 12.0)];
    let found = find_views(&page, &spans, &models, &stated_scales(&spans));
    assert_eq!(sides(&found), [Side::Front, Side::Top], "{found:#?}");
    placed(of(&found, Side::Top), 1.0, top);
    placed(of(&found, Side::Front), 1.0, front);
    let (t, f) = (of(&found, Side::Top), of(&found, Side::Front));
    assert_eq!((t.axes, f.axes), ([1, 2], [1, 3]));
    assert!(t.fit > 0.99 && f.fit > 0.99);
    // Each settles which side the other is.
    assert!(t.also.is_empty() && f.also.is_empty(), "{:?} {:?}", t.also, f.also);
    assert_eq!((t.owned.spans.as_slice(), f.owned.spans.as_slice()), ([0usize].as_slice(), [1usize].as_slice()));
    assert!((dim..dim + 3).all(|i| t.owned.lines.contains(&i)) && (dim + 3..dim + 6).all(|i| f.owned.lines.contains(&i)));
    // Neither takes the border or the title block.
    assert!(t.owned.lines.iter().chain(&f.owned.lines).all(|i| *i >= 10));
    assert!(t.area[1] <= 118.6 && t.area[3] < 200.0, "{:?}", t.area);
}

#[test]
fn a_view_alone_names_the_side_it_could_also_be() {
    // Through holes only, the same from above and below, and no second view to tell by.
    let models = plate();
    let mut page = sheet();
    draw(&mut page, &models, Side::Top, 1.0, [70.0, 134.0]);
    let found = find_views(&page, &[], &models, &[1.0]);
    assert_eq!((sides(&found), found[0].also.as_slice()), (vec![Side::Top], [Side::Bottom].as_slice()), "{found:#?}");
    // The step's top shows an edge its bottom does not.
    let mut page = sheet();
    draw(&mut page, &step(), Side::Top, 1.0, [60.0, 100.0]);
    let found = find_views(&page, &[], &step(), &[1.0]);
    assert_eq!((sides(&found), found[0].also.as_slice()), (vec![Side::Top], [].as_slice()), "{found:#?}");
}

#[test]
fn look_alike_sides_are_told_apart_by_where_they_are_drawn() {
    // Both ends of the step block read as boxes; a third-angle sheet at half scale.
    let models = step();
    let mut page = sheet();
    let views = [(Side::Front, [80.0, 90.0]), (Side::Top, [80.0, 130.0]), (Side::Right, [170.0, 90.0])];
    for (side, origin) in views {
        draw(&mut page, &models, side, 0.5, origin);
    }
    let found = find_views(&page, &[], &models, &[0.5]);
    assert_eq!(sides(&found), [Side::Front, Side::Top, Side::Right], "{found:#?}");
    for (side, origin) in views {
        placed(of(&found, side), 0.5, origin);
        assert_eq!(of(&found, side).axes, side.axes(), "{side:?}");
    }
}

#[test]
fn a_scale_the_sheet_does_not_name_is_found_from_the_lengths() {
    let models = step();
    let mut page = sheet();
    draw(&mut page, &models, Side::Front, 0.75, [60.0, 100.0]);
    draw(&mut page, &models, Side::Top, 0.75, [60.0, 150.0]);
    let found = find_views(&page, &[], &models, &[]);
    placed(of(&found, Side::Front), 0.75, [60.0, 100.0]);
    placed(of(&found, Side::Top), 0.75, [60.0, 150.0]);
}

#[test]
fn a_view_drawn_on_its_side_says_so() {
    // The front turned a quarter counter-clockwise: the sheet's right shows -z, its up +x.
    let models = step();
    let mut page = sheet();
    let origin = [150.0, 60.0];
    let turned = |p: [f64; 2]| [origin[0] - p[1], origin[1] + p[0]];
    page.lines.extend(models[0].lines.iter().map(|l| l.map(turned)));
    let found = find_views(&page, &[], &models, &[]);
    assert_eq!(found.len(), 1, "{found:#?}");
    // A mirrored L turned the other way is the back: the front is the plainer reading.
    assert_eq!((found[0].side, found[0].axes), (Side::Front, [-3, 1]));
    placed(&found[0], 1.0, origin);
}

#[test]
fn a_sheet_of_something_else_has_no_views() {
    let mut page = sheet();
    draw(&mut page, &step(), Side::Front, 1.0, [60.0, 100.0]);
    // The plate's own sides are boxes the L does not draw.
    assert_eq!(find_views(&page, &[], &plate(), &[]), vec![]);
    assert_eq!(find_views(&sheet(), &[], &[], &[1.0]), vec![]);
}

#[test]
fn odd_input_is_no_views_never_a_crash() {
    let models = plate();
    for (width_mm, height_mm) in [(0.0, 0.0), (f64::NAN, 100.0), (1e9, 1e9), (2.0, 2.0)] {
        let page = PageLines { width_mm, height_mm, lines: rect(0.0, 0.0, 76.2, 50.8), ..PageLines::default() };
        let _ = find_views(&page, &[], &models, &[f64::NAN, 0.0, -1.0, f64::INFINITY]);
    }
    let mut page = sheet();
    page.lines.extend([[[f64::NAN, 1.0], [f64::INFINITY, 2.0]], [[1e300, -1e300], [-1e300, 1e300]], [[5.0, 5.0], [5.0, 5.0]]]);
    page.curves.extend([vec![], vec![[1.0, 1.0]], vec![[f64::NAN; 2]; 3]]);
    page.circles.push(([f64::NAN; 2], f64::NAN));
    let bad = vec![view(Side::Top, vec![[[f64::NAN; 2]; 2]], vec![([0.0; 2], 0.0)]), view(Side::Front, vec![], vec![])];
    let _ = find_views(&page, &[text("X", f64::NAN, 1e300)], &bad, &[]);
    let _ = find_views(&page, &[text("X", f64::NAN, 1e300)], &models, &[]);
}

#[test]
fn the_scales_a_sheet_names_are_read() {
    let spans = ["SCALE 1:2", "SCALE: 4/1", "3:1", "DATE 12/22", "SCALE", "1:0"].map(|t| text(t, 0.0, 0.0));
    assert_eq!(stated_scales(&spans), [0.5, 4.0, 3.0]);
}
