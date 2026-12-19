//! What the setup sheet's pictures show, without drawing them: where the camera looks for a
//! setup's 3D and top views, the work offset triad, the stock's outline points, a tool's side
//! outline, and the pictures' file names. The application draws the pictures (transparent PNG,
//! see-through stock) from these; everything here is plain geometry, so it is tested by hand.
//!
//! George's picks (2026-12-06): a 3D view and a top view per setup, a picture per tool, a
//! transparent background and see-through stock. Plan: `cam-plan/Plan - Setup sheet pictures
//! (2026-12-06).md`.

use cad_geom::det::DetMath;
use solidcraft_cam_model::{Holder, Stock, Tool, ToolKind, Vec3, Wcs};

use crate::is_plain_file_name;

/// The clear margin around what a picture shows, as a part of the picture's width or height.
pub const MARGIN: f64 = 0.06;

/// The triad's arrows, as a part of the largest side of what the picture shows.
pub const TRIAD_PART: f64 = 0.15;

/// The triad's arrow length when there is nothing to measure it by, mm.
const TRIAD_FALLBACK: f64 = 10.0;

/// Segments in a quarter circle of a tool outline (a ball or a corner radius).
const ARC_STEPS: usize = 8;

/// How far from unit length or square a frame's axes may be.
const FRAME_TOL: f64 = 1e-6;

/// A right-handed frame with unit, square axes, in design coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Axes {
    pub origin: Vec3,
    pub x: Vec3,
    pub y: Vec3,
    pub z: Vec3,
}

impl Axes {
    /// The setup's WCS as a frame (Y = Z x X, as [`Wcs`] defines it), or `None` when its axes
    /// are not unit, not square, or not finite.
    pub fn of_wcs(wcs: &Wcs) -> Option<Axes> {
        Axes::checked(wcs.origin, wcs.x_axis, cross(wcs.z_axis, wcs.x_axis), wcs.z_axis)
    }

    /// `None` unless the axes are finite, unit, square to each other and right-handed: a
    /// skewed or mirrored frame would put a wrong picture in front of the operator.
    pub fn checked(origin: Vec3, x: Vec3, y: Vec3, z: Vec3) -> Option<Axes> {
        let finite = [origin, x, y, z].iter().all(|v| v.iter().all(|c| c.is_finite()));
        let unit = [x, y, z].iter().all(|v| (dot(*v, *v).sqrt() - 1.0).abs() <= FRAME_TOL);
        let square = dot(x, y).abs() <= FRAME_TOL && dot(y, z).abs() <= FRAME_TOL && dot(z, x).abs() <= FRAME_TOL;
        let right_handed = dot(cross(x, y), z) > 0.5;
        (finite && unit && square && right_handed).then_some(Axes { origin, x, y, z })
    }

    /// A point given in this frame, in design coordinates.
    pub fn point(&self, p: Vec3) -> Vec3 {
        add(self.origin, self.dir(p))
    }

    /// A direction given in this frame, in design coordinates.
    pub fn dir(&self, d: Vec3) -> Vec3 {
        add(add(scale(self.x, d[0]), scale(self.y, d[1])), scale(self.z, d[2]))
    }
}

/// Which of a setup's two pictures.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ViewKind {
    /// From the front-right and above: the eye along WCS (+X, -Y, +Z), WCS Z up the page.
    Iso,
    /// Straight down WCS Z, X to the right and Y up the page.
    Top,
}

/// An orthographic view, in design coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ViewSpec {
    /// The unit direction the camera looks along.
    pub look: Vec3,
    /// Unit screen directions: up the page and to the right.
    pub up: Vec3,
    pub right: Vec3,
    /// The point at the picture's centre.
    pub centre: Vec3,
    /// Half the picture's width and height, mm, margin included.
    pub half_width: f64,
    pub half_height: f64,
}

/// The view of `kind` for a setup whose WCS is `axes`, fitted to `points` (design coordinates:
/// the stock's, the part's and the fixture's outline points, and the triad's tips) with
/// [`MARGIN`] clear on every side, at `aspect` = width / height. `None` for no finite point or a
/// bad aspect.
pub fn setup_view(axes: &Axes, points: &[Vec3], kind: ViewKind, aspect: f64) -> Option<ViewSpec> {
    if !(aspect.is_finite() && aspect > 0.0) {
        return None;
    }
    let (look, up) = match kind {
        ViewKind::Iso => {
            let s3 = 3f64.sqrt();
            let s6 = 6f64.sqrt();
            (axes.dir([-1.0 / s3, 1.0 / s3, -1.0 / s3]), axes.dir([-1.0 / s6, 1.0 / s6, 2.0 / s6]))
        }
        ViewKind::Top => (scale(axes.z, -1.0), axes.y),
    };
    let right = cross(look, up);
    let mut range: Option<([f64; 3], [f64; 3])> = None;
    for p in points.iter().filter(|p| p.iter().all(|c| c.is_finite())) {
        let q = [dot(*p, right), dot(*p, up), dot(*p, look)];
        range = Some(match range {
            None => (q, q),
            Some((lo, hi)) => ([lo[0].min(q[0]), lo[1].min(q[1]), lo[2].min(q[2])], [hi[0].max(q[0]), hi[1].max(q[1]), hi[2].max(q[2])]),
        });
    }
    let (lo, hi) = range?;
    let mid = |i: usize| (lo[i] + hi[i]) / 2.0;
    let centre = add(add(scale(right, mid(0)), scale(up, mid(1))), scale(look, mid(2)));
    let grow = 1.0 / (1.0 - 2.0 * MARGIN);
    // A single point, or a flat thing seen edge on, still gets a picture of some size.
    let mut half_width = ((hi[0] - lo[0]) / 2.0 * grow).max(f64::MIN_POSITIVE);
    let mut half_height = ((hi[1] - lo[1]) / 2.0 * grow).max(f64::MIN_POSITIVE);
    if half_width / half_height < aspect {
        half_width = half_height * aspect;
    } else {
        half_height = half_width / aspect;
    }
    if !(half_width.is_finite() && half_height.is_finite()) {
        return None;
    }
    Some(ViewSpec { look, up, right, centre, half_width, half_height })
}

/// Where a design point lands in a picture of `size` pixels (width, height) drawn with `view`:
/// pixels from the top left, x to the right and y down.
pub fn pixel(view: &ViewSpec, size: [f64; 2], p: Vec3) -> [f64; 2] {
    let d = sub(p, view.centre);
    let u = dot(d, view.right) / view.half_width;
    let v = dot(d, view.up) / view.half_height;
    [(u + 1.0) / 2.0 * size[0], (1.0 - v) / 2.0 * size[1]]
}

/// One arrow of the triad.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TriadAxis {
    X,
    Y,
    Z,
}

/// The work offset triad: an arrow along each WCS axis from its origin, [`TRIAD_PART`] of the
/// largest side of `points`' box long. Its tips go into [`setup_view`]'s points, so the zero is
/// always in the picture. The application draws it over everything, the see-through stock
/// included (Vera, #66).
pub fn triad(axes: &Axes, points: &[Vec3]) -> [(Vec3, Vec3, TriadAxis); 3] {
    let length = largest_side(points).map_or(TRIAD_FALLBACK, |s| s * TRIAD_PART);
    let length = if length > 0.0 { length } else { TRIAD_FALLBACK };
    let o = axes.origin;
    [
        (o, add(o, scale(axes.x, length)), TriadAxis::X),
        (o, add(o, scale(axes.y, length)), TriadAxis::Y),
        (o, add(o, scale(axes.z, length)), TriadAxis::Z),
    ]
}

fn largest_side(points: &[Vec3]) -> Option<f64> {
    let mut it = points.iter().filter(|p| p.iter().all(|c| c.is_finite()));
    let first = *it.next()?;
    let (lo, hi) = it.fold((first, first), |(lo, hi), p| {
        ([lo[0].min(p[0]), lo[1].min(p[1]), lo[2].min(p[2])], [hi[0].max(p[0]), hi[1].max(p[1]), hi[2].max(p[2])])
    });
    Some((hi[0] - lo[0]).max(hi[1] - lo[1]).max(hi[2] - lo[2]))
}

/// The corners of the stock's box in design coordinates, for framing; the stock itself is drawn
/// as the model gives it (a tube with its bore). Round stock is framed by its outside. `None` for stock that is a body (its mesh's points frame it) or whose
/// numbers are not finite.
pub fn stock_points(axes: &Axes, stock: &Stock) -> Option<Vec<Vec3>> {
    let (min, max) = match stock {
        Stock::Box { min, max, .. } => (*min, *max),
        Stock::Cylinder { center, radius: r, z_min, z_max } | Stock::Tube { center, outer_radius: r, z_min, z_max, .. } => {
            let r = r.abs();
            ([center[0] - r, center[1] - r, *z_min], [center[0] + r, center[1] + r, *z_max])
        }
        Stock::Body { .. } | Stock::FromSetup { .. } => return None,
    };
    if !min.iter().chain(max.iter()).all(|c| c.is_finite()) {
        return None;
    }
    let mut out = Vec::with_capacity(8);
    for i in 0..8 {
        let pick = |axis: usize| if i & (1 << axis) == 0 { min[axis] } else { max[axis] };
        out.push(axes.point([pick(0), pick(1), pick(2)]));
    }
    Some(out)
}

/// A tool's side outline: the right half, as (radius, height) mm from the tip up, starting and
/// ending on the axis. The application revolves it to draw the tool.
#[derive(Clone, Debug, PartialEq)]
pub struct ToolOutline {
    pub cutter: Vec<[f64; 2]>,
    /// The holder above the stick-out, or `None` when the tool has none or it could not be drawn
    /// (then `warning` says why).
    pub holder: Option<Vec<[f64; 2]>>,
    pub warning: Option<String>,
}

/// The tool's outline, or the reason it gets no picture. No size the shape depends on is
/// guessed: a missing one, or a kind the outline does not model, means no picture and a warning
/// (Vera, #66). Only the holder may be left out on its own.
pub fn tool_outline(tool: &Tool) -> Result<ToolOutline, String> {
    let t = format!("T{}", tool.number);
    let need = |name: &str, v: f64| -> Result<f64, String> {
        if v.is_finite() && v > 0.0 { Ok(v) } else { Err(format!("No picture of {t}: its {name} is not set")) }
    };
    let r = need("diameter", tool.diameter)? / 2.0;
    let flutes = need("flute length", tool.flute_length)?;
    let stick_out = need("stick-out", tool.body_length)?;
    let shank = need("shank diameter", tool.shaft_diameter)? / 2.0;
    let tapered = tool.taper_angle.is_some_and(|a| a != 0.0);
    let point = |name: &str| -> Result<f64, String> {
        match tool.tip_angle {
            Some(a) if a.is_finite() && a > 0.0 && a < std::f64::consts::PI => Ok(r / (a / 2.0).det_tan()),
            _ => Err(format!("No picture of {t}: the {name}'s tip angle is not set")),
        }
    };
    let mut cutter = vec![[0.0, 0.0]];
    let mut flute_top_r = r;
    match tool.kind {
        ToolKind::FlatEndMill | ToolKind::TaperedMill | ToolKind::FaceMill | ToolKind::Reamer | ToolKind::CounterBore => {
            cutter.push([r, 0.0]);
            if tapered {
                let a = tool.taper_angle.unwrap_or(0.0).abs();
                if !(a.is_finite() && a < std::f64::consts::FRAC_PI_2) {
                    return Err(format!("No picture of {t}: its taper angle is not usable"));
                }
                flute_top_r = r + flutes * a.det_tan();
            }
        }
        ToolKind::BallEndMill if !tapered => {
            if flutes < r {
                return Err(format!("No picture of {t}: its flutes are shorter than its ball"));
            }
            arc(&mut cutter, [0.0, r], r);
        }
        ToolKind::BullNoseEndMill if !tapered => {
            let c = tool.corner_radius;
            if !(c.is_finite() && c > 0.0 && c <= r) {
                return Err(format!("No picture of {t}: its corner radius is not set"));
            }
            if flutes < c {
                return Err(format!("No picture of {t}: its flutes are shorter than its corner radius"));
            }
            cutter.push([r - c, 0.0]);
            arc(&mut cutter, [r - c, c], c);
        }
        ToolKind::ChamferMill | ToolKind::Drill | ToolKind::SpotDrill | ToolKind::CounterSink if !tapered => {
            let name = if tool.kind == ToolKind::ChamferMill { "chamfer mill" } else { "drill" };
            let h = point(name)?;
            if h > flutes {
                return Err(format!("No picture of {t}: its point is longer than its flutes"));
            }
            cutter.push([r, h]);
        }
        kind => {
            let shape = if tapered { "tapered tool of this kind" } else { kind_name(kind) };
            return Err(format!("No picture of {t}: the sheet can't draw a {shape} yet"));
        }
    }
    if flutes > stick_out {
        return Err(format!("No picture of {t}: its flutes are longer than its stick-out"));
    }
    cutter.push([flute_top_r, flutes]);
    match tool.neck_diameter {
        Some(n) if n.is_finite() && n > 0.0 && tool.shoulder_length.is_finite() && tool.shoulder_length > flutes => {
            let shoulder = tool.shoulder_length.min(stick_out);
            cutter.push([n / 2.0, flutes]);
            cutter.push([n / 2.0, shoulder]);
            cutter.push([shank, shoulder]);
        }
        Some(_) => return Err(format!("No picture of {t}: its neck is not set")),
        None => cutter.push([shank, flutes]),
    }
    cutter.push([shank, stick_out]);
    cutter.push([0.0, stick_out]);
    let (holder, warning) = match &tool.holder {
        None => (None, None),
        Some(h) => match holder_outline(h, stick_out) {
            Some(o) => (Some(o), None),
            None => (None, Some(format!("{t}'s holder is not drawn: its sizes are not set"))),
        },
    };
    Ok(ToolOutline { cutter, holder, warning })
}

/// A quarter circle of radius `r` about `centre`, from straight below it to straight out.
fn arc(out: &mut Vec<[f64; 2]>, centre: [f64; 2], r: f64) {
    for i in 1..=ARC_STEPS {
        let a = -std::f64::consts::FRAC_PI_2 + std::f64::consts::FRAC_PI_2 * i as f64 / ARC_STEPS as f64;
        out.push([centre[0] + r * a.det_cos(), centre[1] + r * a.det_sin()]);
    }
}

fn holder_outline(holder: &Holder, from: f64) -> Option<Vec<[f64; 2]>> {
    if holder.segments.is_empty() {
        return None;
    }
    let mut z = from;
    let mut out = vec![[0.0, z]];
    for s in &holder.segments {
        let ok = |v: f64| v.is_finite() && v > 0.0;
        if !(ok(s.height) && ok(s.lower_diameter) && ok(s.upper_diameter)) {
            return None;
        }
        out.push([s.lower_diameter / 2.0, z]);
        z += s.height;
        out.push([s.upper_diameter / 2.0, z]);
    }
    out.push([0.0, z]);
    z.is_finite().then_some(out)
}

fn kind_name(kind: ToolKind) -> &'static str {
    match kind {
        ToolKind::SlotMill => "slot mill",
        ToolKind::LollipopMill => "lollipop mill",
        ToolKind::DovetailMill => "dovetail mill",
        ToolKind::ThreadMill => "thread mill",
        ToolKind::CenterDrill => "center drill",
        ToolKind::BoringBar => "boring bar",
        ToolKind::Tap => "tap",
        ToolKind::Probe => "probe",
        _ => "tool of this kind",
    }
}

/// The setup's two pictures' file names for a sheet named `<stem>.sheet.json`:
/// `<stem> setup.png` and `<stem> top.png`. `None` when the stem would not make a plain file
/// name.
pub fn picture_names(stem: &str) -> Option<(String, String)> {
    Some((plain_name(format!("{stem} setup.png"))?, plain_name(format!("{stem} top.png"))?))
}

/// A tool's picture's file name: `<stem> T5.png`.
pub fn tool_picture_name(stem: &str, number: u32) -> Option<String> {
    plain_name(format!("{stem} T{number}.png"))
}

fn plain_name(name: String) -> Option<String> {
    is_plain_file_name(&name).then_some(name)
}

fn dot(a: Vec3, b: Vec3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: Vec3, b: Vec3) -> Vec3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn add(a: Vec3, b: Vec3) -> Vec3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

fn sub(a: Vec3, b: Vec3) -> Vec3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn scale(a: Vec3, s: f64) -> Vec3 {
    [a[0] * s, a[1] * s, a[2] * s]
}
