//! Setup sheet picture geometry. Every expected value is worked out by hand (projections onto
//! the view's axes, outline points from the tool's sizes), never taken from another program.

use cad_geom::det::DetMath;
use std::collections::BTreeMap;

use solidcraft_cam_model::{Coolant, Holder, HolderSegment, Stock, Tool, ToolKind, Vec3, Wcs, WorkOffset};
use solidcraft_cam_sheet::pictures::{
    Axes, MARGIN, TriadAxis, ViewKind, ViewSpec, picture_names, pixel, setup_view, stock_points, tool_outline, tool_picture_name, triad,
};

const SIZE: [f64; 2] = [1200.0, 900.0];
const ASPECT: f64 = 4.0 / 3.0;

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() <= 1e-9 * (1.0 + a.abs().max(b.abs()))
}

fn close3(a: Vec3, b: Vec3) -> bool {
    (0..3).all(|i| close(a[i], b[i]))
}

fn wcs(origin: Vec3, x: Vec3, z: Vec3) -> Axes {
    let w = Wcs { origin, x_axis: x, z_axis: z, offset: WorkOffset::G54 };
    Axes::of_wcs(&w).expect("a good frame")
}

fn plain() -> Axes {
    wcs([0.0; 3], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0])
}

fn block(axes: &Axes) -> Vec<Vec3> {
    let stock = Stock::Box { min: [0.0, 0.0, 0.0], max: [100.0, 50.0, 25.0], tenon: None };
    stock_points(axes, &stock).expect("box corners")
}

fn view(axes: &Axes, points: &[Vec3], kind: ViewKind) -> ViewSpec {
    setup_view(axes, points, kind, ASPECT).expect("a view")
}

/// 100 x 50 x 25 box, eye along (+X, -Y, +Z). Right = (X + Y)/sqrt2, up = (-X + Y + 2Z)/sqrt6.
/// Across: 0 to 150/sqrt2; up: -100/sqrt6 (corner 100,0,0) to 100/sqrt6 (corner 0,50,25).
/// With the 6% margin each side the halves are 75/sqrt2/0.88 and 100/sqrt6/0.88; at 4:3 the
/// height rules (1.299 < 1.333), so the width is the height times 4/3. Depth runs from -125/sqrt3
/// to 50/sqrt3, so the centre is the box's centre, (50, 25, 12.5).
#[test]
fn iso_view_of_a_block_is_worked_by_hand() {
    let a = plain();
    let v = view(&a, &block(&a), ViewKind::Iso);
    let (s2, s3, s6) = (2f64.sqrt(), 3f64.sqrt(), 6f64.sqrt());
    assert!(close3(v.right, [1.0 / s2, 1.0 / s2, 0.0]));
    assert!(close3(v.up, [-1.0 / s6, 1.0 / s6, 2.0 / s6]));
    assert!(close3(v.look, [-1.0 / s3, 1.0 / s3, -1.0 / s3]));
    assert!(close3(v.centre, [50.0, 25.0, 12.5]));
    let half_h = 100.0 / s6 / (1.0 - 2.0 * MARGIN);
    assert!(close(v.half_height, half_h));
    assert!(close(v.half_width, half_h * ASPECT));
    // The corner (0, 0, 25): across 0, up 50/sqrt6, so left of centre by 75/sqrt2.
    let p = pixel(&v, SIZE, [0.0, 0.0, 25.0]);
    assert!(close(p[0], (1.0 - 75.0 / s2 / v.half_width) / 2.0 * SIZE[0]));
    assert!(close(p[1], (1.0 - 50.0 / s6 / v.half_height) / 2.0 * SIZE[1]));
}

/// Top view: X right, Y up. 100 x 50 with margins is 56.82 x 28.41 halves; at 4:3 the width
/// rules (2 > 1.333), so the height is 3/4 of it. Depth along -Z: centre at Z 12.5.
#[test]
fn top_view_of_a_block_is_worked_by_hand() {
    let a = plain();
    let v = view(&a, &block(&a), ViewKind::Top);
    assert!(close3(v.right, [1.0, 0.0, 0.0]));
    assert!(close3(v.up, [0.0, 1.0, 0.0]));
    assert!(close3(v.look, [0.0, 0.0, -1.0]));
    assert!(close3(v.centre, [50.0, 25.0, 12.5]));
    let half_w = 50.0 / (1.0 - 2.0 * MARGIN);
    assert!(close(v.half_width, half_w));
    assert!(close(v.half_height, half_w * 0.75));
    // The X arrow points right on the page and Y up.
    let o = pixel(&v, SIZE, [0.0; 3]);
    let x = pixel(&v, SIZE, [10.0, 0.0, 0.0]);
    let y = pixel(&v, SIZE, [0.0, 10.0, 0.0]);
    assert!(x[0] > o[0] && close(x[1], o[1]));
    assert!(y[1] < o[1] && close(y[0], o[0]));
}

/// A WCS turned a quarter about Z gives the same picture: each WCS corner lands on the same pixel.
#[test]
fn a_turned_wcs_gives_the_same_picture() {
    let a = plain();
    let t = wcs([200.0, -40.0, 7.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]);
    for kind in [ViewKind::Iso, ViewKind::Top] {
        let (va, vt) = (view(&a, &block(&a), kind), view(&t, &block(&t), kind));
        assert!(close(va.half_width, vt.half_width) && close(va.half_height, vt.half_height));
        for c in [[0.0, 0.0, 0.0], [100.0, 50.0, 25.0], [100.0, 0.0, 25.0]] {
            let (pa, pt) = (pixel(&va, SIZE, a.point(c)), pixel(&vt, SIZE, t.point(c)));
            assert!((pa[0] - pt[0]).abs() < 1e-6 && (pa[1] - pt[1]).abs() < 1e-6, "{kind:?} {c:?}");
        }
    }
}

/// A 3+2 plane with Z along design -Y: Y = Z x X = design +Z. The top view looks along design
/// +Y with design Z up the page.
#[test]
fn a_tilted_plane_is_seen_square_on() {
    let a = wcs([0.0; 3], [1.0, 0.0, 0.0], [0.0, -1.0, 0.0]);
    let v = view(&a, &block(&a), ViewKind::Top);
    assert!(close3(v.look, [0.0, 1.0, 0.0]));
    assert!(close3(v.up, [0.0, 0.0, 1.0]));
    assert!(close3(v.right, [1.0, 0.0, 0.0]));
}

/// A skewed or mirrored frame never gets a picture (Vera, #66).
#[test]
fn skewed_and_mirrored_frames_are_refused() {
    let w = Wcs { origin: [0.0; 3], x_axis: [1.0, 0.0, 0.0], z_axis: [0.1, 0.0, 0.995], offset: WorkOffset::G54 };
    assert!(Axes::of_wcs(&w).is_none());
    let w = Wcs { origin: [0.0; 3], x_axis: [2.0, 0.0, 0.0], z_axis: [0.0, 0.0, 1.0], offset: WorkOffset::G54 };
    assert!(Axes::of_wcs(&w).is_none());
    let w = Wcs { origin: [f64::NAN, 0.0, 0.0], x_axis: [1.0, 0.0, 0.0], z_axis: [0.0, 0.0, 1.0], offset: WorkOffset::G54 };
    assert!(Axes::of_wcs(&w).is_none());
    let (x, y, z) = ([1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]);
    assert!(Axes::checked([0.0; 3], x, y, z).is_some());
    assert!(Axes::checked([0.0; 3], x, y, [0.0, 0.0, -1.0]).is_none(), "left-handed");
    assert!(Axes::checked([0.0; 3], y, x, z).is_none(), "X and Y swapped");
}

/// The triad is 15% of the box's largest side (100 mm: 15 mm arrows), and with its tips in the
/// framing it stays inside the picture even when the zero is off the stock.
#[test]
fn the_triad_is_always_in_the_picture() {
    let a = plain();
    let t = triad(&a, &block(&a));
    assert_eq!(t[0], ([0.0; 3], [15.0, 0.0, 0.0], TriadAxis::X));
    assert_eq!(t[1], ([0.0; 3], [0.0, 15.0, 0.0], TriadAxis::Y));
    assert_eq!(t[2], ([0.0; 3], [0.0, 0.0, 15.0], TriadAxis::Z));
    let off = wcs([-60.0, -60.0, 40.0], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]);
    let stock = Stock::Box { min: [60.0, 60.0, -40.0], max: [160.0, 110.0, -15.0], tenon: None };
    let mut points = stock_points(&off, &stock).expect("corners");
    let t = triad(&off, &points);
    points.extend(t.iter().flat_map(|(o, tip, _)| [*o, *tip]));
    for kind in [ViewKind::Iso, ViewKind::Top] {
        let v = view(&off, &points, kind);
        for p in &points {
            let q = pixel(&v, SIZE, *p);
            assert!(q[0] >= -1e-6 && q[0] <= SIZE[0] + 1e-6 && q[1] >= -1e-6 && q[1] <= SIZE[1] + 1e-6, "{kind:?} {p:?} at {q:?}");
        }
    }
}

/// A cylinder is framed by its outside: centre (10, 0), radius 25, Z -10 to 0 gives corners at
/// X -15 and 35, Y -25 and 25.
#[test]
fn round_stock_is_framed_by_its_outside() {
    let a = plain();
    let stock = Stock::Cylinder { center: [10.0, 0.0, 0.0], radius: 25.0, z_min: -10.0, z_max: 0.0 };
    let pts = stock_points(&a, &stock).expect("corners");
    assert_eq!(pts.len(), 8);
    let v = view(&a, &pts, ViewKind::Top);
    assert!(close3(v.centre, [10.0, 0.0, -5.0]));
    // 50 x 50 with margins: 25/0.88 each half; at 4:3 the height rules.
    assert!(close(v.half_height, 25.0 / (1.0 - 2.0 * MARGIN)));
}

/// A tube is framed by its outside diameter, not its bore: centre (0, 20), outside radius 30,
/// bore 20, Z 0 to 40. Top view: 60 x 60 with margins, 30/0.88 each half; at 4:3 the height
/// rules. The bore changes nothing.
#[test]
fn tube_stock_is_framed_by_its_outside() {
    let a = plain();
    let tube = Stock::Tube { center: [0.0, 20.0, 0.0], outer_radius: 30.0, inner_radius: 20.0, z_min: 0.0, z_max: 40.0 };
    let pts = stock_points(&a, &tube).expect("corners");
    let v = view(&a, &pts, ViewKind::Top);
    assert!(close3(v.centre, [0.0, 20.0, 20.0]));
    assert!(close(v.half_height, 30.0 / (1.0 - 2.0 * MARGIN)));
    let solid = Stock::Cylinder { center: [0.0, 20.0, 0.0], radius: 30.0, z_min: 0.0, z_max: 40.0 };
    assert_eq!(stock_points(&a, &solid), Some(pts));
    let bad = Stock::Tube { center: [0.0; 3], outer_radius: f64::NAN, inner_radius: 1.0, z_min: 0.0, z_max: 1.0 };
    assert!(stock_points(&a, &bad).is_none());
}

#[test]
fn hostile_framing_never_panics() {
    let a = plain();
    assert!(setup_view(&a, &[], ViewKind::Iso, ASPECT).is_none());
    assert!(setup_view(&a, &[[f64::NAN, 0.0, 0.0]], ViewKind::Iso, ASPECT).is_none());
    assert!(setup_view(&a, &block(&a), ViewKind::Iso, 0.0).is_none());
    assert!(setup_view(&a, &block(&a), ViewKind::Iso, f64::INFINITY).is_none());
    assert!(setup_view(&a, &[[1e308, 0.0, 0.0], [-1e308, 0.0, 0.0]], ViewKind::Top, ASPECT).is_none());
    // One point still gets a (tiny) picture.
    assert!(setup_view(&a, &[[1.0, 2.0, 3.0]], ViewKind::Top, ASPECT).is_some());
    let bad = Stock::Box { min: [0.0, f64::NAN, 0.0], max: [1.0; 3], tenon: None };
    assert!(stock_points(&a, &bad).is_none());
    assert!(stock_points(&a, &Stock::Body { body: "b".into(), also: Vec::new() }).is_none());
    let t = triad(&a, &[]);
    assert_eq!(t[0].1, [10.0, 0.0, 0.0]);
}

fn tool(kind: ToolKind, diameter: f64) -> Tool {
    Tool {
        id: "t".into(),
        number: 5,
        length_offset: 5,
        diameter_offset: 5,
        kind,
        description: String::new(),
        vendor: None,
        product_id: None,
        diameter,
        corner_radius: 0.0,
        tip_angle: None,
        flute_length: 25.0,
        shoulder_length: 25.0,
        body_length: 40.0,
        overall_length: 75.0,
        shaft_diameter: diameter,
        neck_diameter: None,
        shaft: Vec::new(),
        taper_angle: None,
        flutes: 3,
        thread_pitch: None,
        thread_teeth: None,
        centre_cutting: None,
        profile_angle: None,
        tip_diameter: None,
        material: None,
        coolant: Coolant::Flood,
        manual_tool_change: false,
        holder: None,
        presets: Vec::new(),
        extra: BTreeMap::new(),
        source: None,
    }
}

fn close_outline(a: &[[f64; 2]], b: &[[f64; 2]]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(p, q)| close(p[0], q[0]) && close(p[1], q[1]))
}

/// A 1/2" flat end mill: 12.7 dia, 25 flutes, 40 out, 12.7 shank.
#[test]
fn flat_end_mill_outline() {
    let o = tool_outline(&tool(ToolKind::FlatEndMill, 12.7)).expect("drawn");
    let r = 6.35;
    assert!(close_outline(&o.cutter, &[[0.0, 0.0], [r, 0.0], [r, 25.0], [r, 25.0], [r, 40.0], [0.0, 40.0]]));
    assert_eq!(o.holder, None);
    assert_eq!(o.warning, None);
}

/// A 10 mm ball: a quarter circle about (0, 5) from the tip to (5, 5), then the flutes.
#[test]
fn ball_end_mill_outline() {
    let o = tool_outline(&tool(ToolKind::BallEndMill, 10.0)).expect("drawn");
    assert_eq!(o.cutter[0], [0.0, 0.0]);
    assert!(close(o.cutter[8][0], 5.0) && close(o.cutter[8][1], 5.0));
    // Every arc point is 5 from the ball's centre.
    for p in &o.cutter[1..=8] {
        assert!(close((p[0] * p[0] + (p[1] - 5.0) * (p[1] - 5.0)).sqrt(), 5.0));
    }
    assert_eq!(o.cutter[9], [5.0, 25.0]);
}

/// A 10 mm drill at 118 degrees: the point is 5 / tan 59 = 3.0043 mm long.
#[test]
fn drill_outline_and_its_point() {
    let mut t = tool(ToolKind::Drill, 10.0);
    t.tip_angle = Some(118f64.to_radians());
    let o = tool_outline(&t).expect("drawn");
    assert!(close(o.cutter[1][0], 5.0));
    assert!(close(o.cutter[1][1], 5.0 / 59f64.to_radians().det_tan()));
    t.tip_angle = None;
    let e = tool_outline(&t).expect_err("no tip angle");
    assert!(e.contains("T5") && e.contains("tip angle"), "{e}");
}

/// Bull nose 10 mm with a 1 mm corner: flat to (4, 0), then a quarter circle about (4, 1) to (5, 1).
#[test]
fn bull_nose_outline_needs_its_corner() {
    let mut t = tool(ToolKind::BullNoseEndMill, 10.0);
    t.corner_radius = 1.0;
    let o = tool_outline(&t).expect("drawn");
    assert_eq!(o.cutter[1], [4.0, 0.0]);
    assert!(close(o.cutter[9][0], 5.0) && close(o.cutter[9][1], 1.0));
    t.corner_radius = 0.0;
    assert!(tool_outline(&t).expect_err("no corner").contains("corner radius"));
    t.corner_radius = 6.0;
    assert!(tool_outline(&t).is_err());
}

/// A 1 degree side taper widens the flutes from 5 at the tip to 5 + 25 tan 1 at their top.
#[test]
fn tapered_flat_mill_widens_toward_the_shank() {
    let mut t = tool(ToolKind::TaperedMill, 10.0);
    t.taper_angle = Some(1f64.to_radians());
    t.shaft_diameter = 12.0;
    let o = tool_outline(&t).expect("drawn");
    assert!(close(o.cutter[2][0], 5.0 + 25.0 * 1f64.to_radians().det_tan()));
    assert_eq!(o.cutter[3], [6.0, 25.0]);
}

/// A necked tool: flutes to 25, neck 8 dia to 32, then the 10 mm shank to 40.
#[test]
fn necked_tool_outline() {
    let mut t = tool(ToolKind::FlatEndMill, 10.0);
    t.neck_diameter = Some(8.0);
    t.shoulder_length = 32.0;
    let o = tool_outline(&t).expect("drawn");
    assert!(close_outline(&o.cutter, &[[0.0, 0.0], [5.0, 0.0], [5.0, 25.0], [4.0, 25.0], [4.0, 32.0], [5.0, 32.0], [5.0, 40.0], [0.0, 40.0]]));
}

/// No half-right pictures (Vera, #66): a missing size or an undrawn kind gives no picture.
#[test]
fn no_picture_rather_than_a_wrong_one() {
    for (kind, word) in [(ToolKind::Tap, "tap"), (ToolKind::ThreadMill, "thread mill"), (ToolKind::Other, "this kind")] {
        let e = tool_outline(&tool(kind, 10.0)).expect_err("not drawn");
        assert!(e.contains(word), "{e}");
    }
    let mut t = tool(ToolKind::BallEndMill, 10.0);
    t.taper_angle = Some(0.02);
    assert!(tool_outline(&t).is_err());
    for bad in [f64::NAN, 0.0, -3.0, f64::INFINITY] {
        assert!(tool_outline(&tool(ToolKind::FlatEndMill, bad)).expect_err("diameter").contains("diameter"));
        let mut t = tool(ToolKind::FlatEndMill, 10.0);
        t.body_length = bad;
        assert!(tool_outline(&t).expect_err("stick-out").contains("stick-out"));
        let mut t = tool(ToolKind::FlatEndMill, 10.0);
        t.flute_length = bad;
        assert!(tool_outline(&t).is_err());
    }
    let mut t = tool(ToolKind::FlatEndMill, 10.0);
    t.flute_length = 50.0;
    assert!(tool_outline(&t).is_err(), "flutes past the stick-out");
    let mut t = tool(ToolKind::FlatEndMill, 10.0);
    t.neck_diameter = Some(f64::NAN);
    assert!(tool_outline(&t).is_err());
}

/// The holder sits above the stick-out; a bad holder leaves only the holder out, with a warning.
#[test]
fn holder_outline_or_a_warning() {
    let mut t = tool(ToolKind::FlatEndMill, 10.0);
    t.holder = Some(Holder {
        description: "h".into(),
        product_id: None,
        segments: vec![
            HolderSegment { height: 20.0, lower_diameter: 20.0, upper_diameter: 30.0 },
            HolderSegment { height: 10.0, lower_diameter: 40.0, upper_diameter: 40.0 },
        ],
    });
    let o = tool_outline(&t).expect("drawn");
    let h = o.holder.expect("holder");
    assert_eq!(h, vec![[0.0, 40.0], [10.0, 40.0], [15.0, 60.0], [20.0, 60.0], [20.0, 70.0], [0.0, 70.0]]);
    if let Some(holder) = t.holder.as_mut() {
        holder.segments[1].height = f64::NAN;
    }
    let o = tool_outline(&t).expect("cutter still drawn");
    assert_eq!(o.holder, None);
    assert!(o.warning.is_some_and(|w| w.contains("holder")));
}

#[test]
fn picture_names_follow_the_sheet() {
    assert_eq!(picture_names("12-345_OP50-1A"), Some(("12-345_OP50-1A setup.png".into(), "12-345_OP50-1A top.png".into())));
    assert_eq!(tool_picture_name("12-345_OP50-1A", 5), Some("12-345_OP50-1A T5.png".into()));
    assert_eq!(picture_names("a/b"), None);
    assert_eq!(picture_names("C:x"), None);
    assert_eq!(tool_picture_name(&"x".repeat(200), 1), None);
}
