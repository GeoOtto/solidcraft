//! The fixture library editor's measuring: a fixture's seat from the two faces a person clicks on
//! its model (the fixed jaw's clamping face and the jaw floor), and a plate's or riser's station
//! from the top face and the holes or studs of one spot. Pure geometry on what the kernel read
//! from the model's exact faces; the engine reads the faces (`cam.fixtures.seat_from_faces`,
//! `cam.fixtures.station_from_holes`).

use solidcraft_cam_model::{Frame, Seat};
use solidcraft_math::prelude::*;
use solidcraft_math::{Vec3, Vec3Geom};

/// How far from square two faces, or a hole's axis and its top face, may be: 0.5°.
pub const SQUARE_TOL_DEG: f64 = 0.5;
/// The most holes one station is worked out from.
pub const MAX_STATION_HOLES: usize = 4;
/// How far 4 hole centres may be from a rectangle before it is said, mm.
pub const RECTANGLE_TOL: f64 = 0.05;
/// The longest ProShop link kept, in characters.
pub const MAX_LINK_CHARS: usize = 500;

/// A flat face as the kernel read it: a point on it, its outward unit normal (out of the
/// material) and its corners (the ends of its edges).
#[derive(Clone, Debug)]
pub struct FlatFace {
    pub point: [f64; 3],
    pub normal: [f64; 3],
    pub corners: Vec<[f64; 3]>,
}

/// A hole's or stud's axis: a point on it and its direction (either way).
#[derive(Clone, Copy, Debug)]
pub struct HoleAxis {
    pub origin: [f64; 3],
    pub axis: [f64; 3],
}

/// A seat worked out from two faces, and the way the moving jaw opens (the seat's +Y: from the
/// fixed jaw face into the stock).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SeatFound {
    pub seat: Seat,
    pub slide_axis: [f64; 3],
}

/// A station worked out from holes, with what a person should look at (not refusals).
#[derive(Clone, Debug, PartialEq)]
pub struct StationFound {
    pub frame: Frame,
    /// The centre of each hole on the top face, in the order given.
    pub centres: Vec<[f64; 3]>,
    pub warnings: Vec<String>,
}

fn v(a: [f64; 3]) -> Vec3 {
    Vec3::new(a[0], a[1], a[2])
}

fn arr(p: Vec3) -> [f64; 3] {
    // + 0.0 turns -0 into 0, for a tidy file.
    [p.x + 0.0, p.y + 0.0, p.z + 0.0]
}

fn unit(a: [f64; 3], what: &str) -> Result<Vec3, String> {
    let p = v(a);
    if !p.is_finite() {
        return Err(format!("{what} is not a direction"));
    }
    p.normalized().ok_or_else(|| format!("{what} is not a direction"))
}

fn point(a: [f64; 3], what: &str) -> Result<Vec3, String> {
    let p = v(a);
    if p.is_finite() && p.x.abs() <= crate::MAX_LENGTH && p.y.abs() <= crate::MAX_LENGTH && p.z.abs() <= crate::MAX_LENGTH {
        Ok(p)
    } else {
        Err(format!("{what} is out of range"))
    }
}

fn corners(f: &FlatFace, what: &str) -> Result<Vec<Vec3>, String> {
    if f.corners.is_empty() {
        return Err(format!("the {what} has no corners to measure"));
    }
    if f.corners.len() > crate::MAX_ITEMS * 10 {
        return Err(format!("the {what} has too many corners"));
    }
    f.corners.iter().map(|c| point(*c, &format!("a corner of the {what}"))).collect()
}

/// The sine of [`SQUARE_TOL_DEG`].
fn square_tol() -> f64 {
    SQUARE_TOL_DEG.to_radians().det_sin()
}

/// The seat from the fixed jaw's clamping face and the jaw floor (or the parallel rest), both flat.
/// Its Z is the floor's normal (up out of the jaws), its Y the jaw face's normal made square to
/// Z (from the fixed jaw into the stock), its origin on both planes at the middle of the jaw face
/// along X. Jaw height: from the floor to the top of the jaw face; jaw width: the jaw face along X.
///
/// # Errors
/// When the faces are not square to each other within [`SQUARE_TOL_DEG`], when the floor does not
/// reach out further in front of the jaw face than behind it (the jaw face must face into the
/// stock, along the floor toward the moving jaw), or
/// when the jaw face does not stand up above the floor (the floor must face up the stock's side).
pub fn seat_from_faces(jaw: &FlatFace, floor: &FlatFace) -> Result<SeatFound, String> {
    let nj = unit(jaw.normal, "the jaw face's normal")?;
    let z = unit(floor.normal, "the floor's normal")?;
    let pj = point(jaw.point, "the jaw face")?;
    let pf = point(floor.point, "the floor")?;
    let jc = corners(jaw, "jaw face")?;
    let fc = corners(floor, "floor")?;
    if nj.dot(z).abs() > square_tol() {
        return Err(format!("the jaw face and the floor must be square to each other (within {SQUARE_TOL_DEG}°)"));
    }
    let Some(y) = (nj - z * nj.dot(z)).normalized() else { return Err("the jaw face and the floor are the same direction".into()) };
    let x = y.cross(z);
    let size = jc.iter().chain(fc.iter()).fold(0.0_f64, |m, c| m.max((*c - pj).len()));
    let tol = (size * 1e-6).max(1e-6);
    // The floor reaches out in front of the jaw face, on the side it faces (the stock's), further
    // than it runs on behind it (under the fixed jaw): a vise's floor runs on toward the moving
    // jaw.
    let front = fc.iter().map(|c| (*c - pj).dot(nj)).fold(f64::NEG_INFINITY, f64::max);
    let behind = fc.iter().map(|c| (pj - *c).dot(nj)).fold(f64::NEG_INFINITY, f64::max);
    if front <= tol || front <= behind {
        return Err(
            "the jaw face must face along the floor toward the moving jaw: pick the fixed jaw's clamping face, the one toward the stock".into()
        );
    }
    // The jaw face stands above the floor, on the side the floor faces: up.
    let height = jc.iter().map(|c| (*c - pf).dot(z)).fold(f64::NEG_INFINITY, f64::max);
    if height <= tol {
        return Err("the floor must face up toward the jaw face: pick the floor the stock sits on".into());
    }
    // The point on both planes nearest the jaw face's first corner, then moved along X to the
    // middle of the jaw face.
    let q = jc.first().copied().unwrap_or(pj);
    let b = (pf - q).dot(z);
    let along = y.dot(nj);
    if along.abs() <= f64::EPSILON {
        return Err("the jaw face and the floor are the same direction".into());
    }
    let a = (pj - q - z * b).dot(nj) / along;
    let on_both = q + y * a + z * b;
    let (lo, hi) = jc.iter().map(|c| (*c - on_both).dot(x)).fold((f64::INFINITY, f64::NEG_INFINITY), |(l, h), t| (l.min(t), h.max(t)));
    let origin = on_both + x * ((lo + hi) * 0.5);
    let width = hi - lo;
    let jaw_height = jc.iter().map(|c| (*c - origin).dot(z)).fold(f64::NEG_INFINITY, f64::max);
    let seat = Seat { frame: Frame { origin: arr(origin), x_axis: arr(x), z_axis: arr(z) }, jaw_height, jaw_width: (width > tol).then_some(width) };
    Ok(SeatFound { seat, slide_axis: arr(y) })
}

/// The seat turned half round about its Z: the fixed jaw on the other side of the stock, as seen
/// from the front of the machine (a Kurt's fixed jaw is at the back, a Chick's toward the
/// operator). The slide axis is the model's own and stays: the moving jaw still opens away from
/// the fixed jaw, now along the seat's -Y.
#[must_use]
pub fn seat_turned(s: SeatFound) -> SeatFound {
    let f = s.seat.frame;
    let x = f.x_axis;
    SeatFound { seat: Seat { frame: Frame { x_axis: [-x[0] + 0.0, -x[1] + 0.0, -x[2] + 0.0], ..f }, ..s.seat }, slide_axis: s.slide_axis }
}

/// The seat of a vise made self-centering (`on`) or not: its origin moved from the fixed jaw's face
/// to the middle line between the jaw faces as the model is drawn, or back
/// ([`solidcraft_cam_model::Slide::centering`]).
#[must_use]
pub fn seat_centered(seat: Seat, slide: &solidcraft_cam_model::Slide, on: bool) -> Seat {
    let half = if on { 0.5 } else { -0.5 } * slide.model_opening;
    let [x, y, z] = seat.frame.origin;
    let a = slide.axis;
    Seat { frame: Frame { origin: [x + a[0] * half, y + a[1] * half, z + a[2] * half], ..seat.frame }, ..seat }
}

/// Whether a vise's fixed jaw is at the back of the machine (away from the operator, +Y) when it
/// is set on the table unturned: its moving jaw then opens toward the operator, along the
/// seat's -Y (a Kurt). `false`: the fixed jaw is toward the operator (a Chick). `None` without a
/// seat and a slide, or with a seat or slide that is not a frame and a direction.
#[must_use]
pub fn fixed_jaw_at_back(def: &solidcraft_cam_model::FixtureDef) -> Option<bool> {
    let seat = def.seat.as_ref()?;
    let slide = def.slide.as_ref()?;
    let r = crate::place::rigid(&seat.frame, "seat").ok()?;
    let along = r.y.dot(unit(slide.axis, "the slide axis").ok()?);
    (along.abs() > 0.5).then_some(along < 0.0)
}

/// The opening a vise's model is drawn at: the gap from the fixed jaw's clamping face to the
/// moving jaw's, which must face it.
///
/// # Errors
/// When the two faces do not face each other within [`SQUARE_TOL_DEG`], or the moving jaw's face
/// is behind the fixed jaw's.
pub fn model_opening(jaw: &FlatFace, moving: &FlatFace) -> Result<f64, String> {
    let nj = unit(jaw.normal, "the jaw face's normal")?;
    let nm = unit(moving.normal, "the moving jaw face's normal")?;
    let pj = point(jaw.point, "the jaw face")?;
    let pm = point(moving.point, "the moving jaw's face")?;
    if nj.dot(nm) > -SQUARE_TOL_DEG.to_radians().det_cos() {
        return Err(format!("the moving jaw's face must face the fixed jaw's face (within {SQUARE_TOL_DEG}°)"));
    }
    let gap = (pm - pj).dot(nj);
    if gap < -1e-6 {
        return Err("the moving jaw's face is behind the fixed jaw's: pick the two faces that close on the stock".into());
    }
    Ok(gap.max(0.0))
}

/// A station from the top face and the holes (or studs) of one spot: 1 hole gives its centre, 2
/// to 4 the middle of their centres, each centre where the hole's axis meets the top face. Its Z
/// is the top face's normal; its X the model's X laid on the face (the model's Y where X stands
/// square to the face).
///
/// # Errors
/// No holes or more than [`MAX_STATION_HOLES`], or a hole whose axis is not square to the top face
/// within [`SQUARE_TOL_DEG`].
pub fn station_from_holes(top: &FlatFace, holes: &[HoleAxis]) -> Result<StationFound, String> {
    if holes.is_empty() || holes.len() > MAX_STATION_HOLES {
        return Err(format!("pick 1 to {MAX_STATION_HOLES} holes"));
    }
    let z = unit(top.normal, "the top face's normal")?;
    let pt = point(top.point, "the top face")?;
    let mut centres = Vec::with_capacity(holes.len());
    for (i, h) in holes.iter().enumerate() {
        let a = unit(h.axis, &format!("hole {}'s axis", i + 1))?;
        let o = point(h.origin, &format!("hole {}", i + 1))?;
        if a.cross(z).len() > square_tol() {
            return Err(format!("hole {} is not square to the top face (within {SQUARE_TOL_DEG}°)", i + 1));
        }
        let along = a.dot(z);
        let t = (pt - o).dot(z) / along;
        centres.push(o + a * t);
    }
    let n = centres.len() as f64;
    let mid = centres.iter().fold(Vec3::new(0.0, 0.0, 0.0), |s, c| s + *c) * (1.0 / n);
    let lay = |d: Vec3| (d - z * d.dot(z)).normalized();
    let x = lay(Vec3::new(1.0, 0.0, 0.0))
        .filter(|x| x.dot(Vec3::new(1.0, 0.0, 0.0)) > square_tol())
        .or_else(|| lay(Vec3::new(0.0, 1.0, 0.0)))
        .ok_or_else(|| "the top face has no direction to lay X along".to_string())?;
    let mut warnings = Vec::new();
    if let [a, b, c, d] = centres[..]
        && !is_rectangle([a, b, c, d])
    {
        warnings.push(format!(
            "the 4 holes are not the corners of a rectangle (within {RECTANGLE_TOL} mm): the station is the middle of their centres; check the holes picked"
        ));
    }
    for (i, a) in centres.iter().enumerate() {
        if centres[..i].iter().any(|b| a.dist(*b) <= RECTANGLE_TOL) {
            warnings.push(format!("hole {} has the same centre as an earlier one", i + 1));
        }
    }
    Ok(StationFound { frame: Frame { origin: arr(mid), x_axis: arr(x), z_axis: arr(z) }, centres: centres.into_iter().map(arr).collect(), warnings })
}

/// Where a joint point goes on a face: a frame on the face (its Z the face's `normal`, its X
/// `toward` laid on the face, or the next axis round where that stands square to it) at `middle`
/// brought onto the face through `on`, and how far `on` is from there along its X and Y.
///
/// # Errors
/// A point, normal or direction that is not finite, or no direction to lay X along.
pub fn joint_on_face(on: [f64; 3], normal: [f64; 3], middle: [f64; 3], toward: &Frame) -> Result<(Frame, [f64; 2]), String> {
    let z = unit(normal, "the face's normal")?;
    let on = point(on, "the point")?;
    let middle = point(middle, "the face's middle")?;
    let (ex, ez) = (unit(toward.x_axis, "X")?, unit(toward.z_axis, "Z")?);
    let lay = |d: Vec3| (d - z * d.dot(z)).normalized().filter(|x| x.dot(d) > 0.5);
    let x = lay(ex).or_else(|| lay(ez.cross(ex))).ok_or_else(|| "the face has no direction to lay X along".to_string())?;
    let origin = middle + z * (on - middle).dot(z);
    let off = on - origin;
    Ok((Frame { origin: arr(origin), x_axis: arr(x), z_axis: arr(z) }, [off.dot(x), off.dot(z.cross(x))]))
}

/// Where a joint point goes at a hole (or stud): the middle of the end of its round face that
/// looks back along `seen` (the way the person looked), Z out of it, X `toward`'s as in
/// [`joint_on_face`]. `ends` are the face's corners; with none, `on` stands in for its end.
///
/// # Errors
/// As [`joint_on_face`].
pub fn joint_at_hole(hole: &HoleAxis, ends: &[[f64; 3]], on: [f64; 3], seen: [f64; 3], toward: &Frame) -> Result<Frame, String> {
    let a = unit(hole.axis, "the hole's axis")?;
    let z = if a.dot(unit(seen, "the view")?) > 0.0 { -a } else { a };
    let o = point(hole.origin, "the hole")?;
    let up = |p: &[f64; 3]| (v(*p) - o).dot(z);
    let end = arr(o + z * ends.iter().map(up).max_by(f64::total_cmp).unwrap_or_else(|| up(&on)));
    joint_on_face(end, arr(z), end, toward).map(|(frame, _)| frame)
}

/// Whether a click at `on`, looking along `seen`, went down the hole about `hole` to what is at the
/// bottom of its round face (a counterbore's floor, a drill point): inside its radius, with the
/// round face (`ends` are its corners) between there and the person. A click on top of a round
/// boss, or beside a stud, is neither.
#[must_use]
pub fn went_down_hole(hole: &HoleAxis, radius: f64, ends: &[[f64; 3]], on: [f64; 3], seen: [f64; 3]) -> bool {
    let (Ok(a), Ok(seen), Ok(o), Ok(on)) = (unit(hole.axis, "axis"), unit(seen, "view"), point(hole.origin, "hole"), point(on, "click")) else {
        return false;
    };
    let z = if a.dot(seen) > 0.0 { -a } else { a };
    let from = on - o;
    let up = from.dot(z);
    let mid = |p: &[f64; 3]| (v(*p) - o).dot(z);
    let (low, high) = ends.iter().map(mid).fold((f64::INFINITY, f64::NEG_INFINITY), |(l, h), u| (l.min(u), h.max(u)));
    from.dist(z * up) < radius && low < high && up < (low + high) / 2.0
}

/// How near (mm) two exactly round faces' axes and radii are when they are of one round.
pub const SAME_ROUND: f64 = 1e-6;

/// Whether two round faces are of one round: the same axis and radius within `tol` (mm):
/// [`SAME_ROUND`], or what a round fitted to a free-form face may be off. The axes may lean apart
/// by a thousandth of `tol` per mm.
#[must_use]
pub fn same_round(a: (&HoleAxis, f64), b: (&HoleAxis, f64), tol: f64) -> bool {
    let (Ok(z), Ok(z2)) = (unit(a.0.axis, "axis"), unit(b.0.axis, "axis")) else { return false };
    let by = v(b.0.origin) - v(a.0.origin);
    z.cross(z2).len() < tol * 1e-3 && (a.1 - b.1).abs() < tol && (by - z * by.dot(z)).len() < tol
}

/// Whether round faces about one axis go all the way round it, as a hole or stud does and a
/// rounded corner or a slot's end does not. `edges` are the two ends of each edge they share with
/// other faces: one running along the axis is where the round stops.
#[must_use]
pub fn goes_round(hole: &HoleAxis, edges: &[[[f64; 3]; 2]]) -> bool {
    let Ok(z) = unit(hole.axis, "axis") else { return false };
    edges.iter().all(|[a, b]| {
        let by = v(*b) - v(*a);
        let along = by.dot(z);
        !(along.abs() > ALONG_TOL && (by - z * along).len() < ALONG_TOL)
    })
}

/// How near an edge's ends must be to one line along the axis to run along it, mm.
const ALONG_TOL: f64 = 1e-4;

/// `frame` moved `by` along its own X and Y.
#[must_use]
pub fn moved_on_face(frame: &Frame, by: [f64; 2]) -> Frame {
    let (x, z) = (v(frame.x_axis), v(frame.z_axis));
    Frame { origin: arr(v(frame.origin) + x * by[0] + z.cross(x) * by[1]), ..*frame }
}

/// Which of the joint points `at` (by place in the list) is nearest the middle of them all, of those
/// `free` says can be taken: the first of any as near.
#[must_use]
pub fn nearest_the_middle(at: &[Frame], free: impl Fn(usize) -> bool) -> Option<usize> {
    let first = v(at.first()?.origin);
    let (low, high) = at.iter().fold((first, first), |(l, h), f| (l.min(v(f.origin)), h.max(v(f.origin))));
    let middle = (low + high) * 0.5;
    let far = |i: usize| at.get(i).map_or(f64::INFINITY, |f| (v(f.origin) - middle).length());
    // Within a thousandth of a millimetre is as near: a file's numbers are not that good.
    (0..at.len()).filter(|i| free(*i)).fold(None, |best: Option<usize>, i| match best {
        Some(b) if far(i) >= far(b) - 1e-3 => Some(b),
        _ => Some(i),
    })
}

/// Four points are a rectangle's corners in some order: for one pairing into diagonals, the
/// diagonals share their middle and are as long as each other.
fn is_rectangle(p: [Vec3; 4]) -> bool {
    let [a, b, c, d] = p;
    [((a, b), (c, d)), ((a, c), (b, d)), ((a, d), (b, c))].iter().any(|((p, q), (r, s))| {
        let m1 = (*p + *q) * 0.5;
        let m2 = (*r + *s) * 0.5;
        m1.dist(m2) <= RECTANGLE_TOL && (p.dist(*q) - r.dist(*s)).abs() <= RECTANGLE_TOL
    })
}

/// A ProShop record link: `https://`, a host, no spaces or control characters, at most
/// [`MAX_LINK_CHARS`] characters.
#[must_use]
pub fn proshop_link_is_valid(link: &str) -> bool {
    let Some(rest) = link.strip_prefix("https://") else { return false };
    let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
    link.chars().count() <= MAX_LINK_CHARS && !host.is_empty() && !link.chars().any(|c| c.is_whitespace() || c.is_control())
}

/// What a library fixture still lacks for the shop to use it fully, one plain line each (the
/// library check, `cam.fixtures.check`): its ProShop record link (proshop-project issue #26: every
/// fixture links to its record), its zero points, and on a vise the three a zero goes on (the
/// fixed jaw face, the bed, the middle of the jaws) and its jaw versions. A datum counts for a
/// place by its name, or for the fixed jaw by riding it. Empty: nothing lacking.
#[must_use]
pub fn library_gaps(def: &solidcraft_cam_model::FixtureDef) -> Vec<String> {
    let mut out = Vec::new();
    if def.proshop.is_none() {
        out.push("no ProShop record is linked".to_string());
    }
    let vise = def.seat.is_some() && def.slide.is_some();
    if def.datums.is_empty() {
        out.push(if vise { "no zero points (fixed jaw face, bed, middle of the jaws)".to_string() } else { "no zero points".to_string() });
    } else if vise {
        let named = |words: &[&str]| def.datums.iter().any(|d| words.iter().any(|w| d.name.to_lowercase().contains(w)));
        if !def.datums.iter().any(|d| d.on_fixed_jaw) && !named(&["fixed"]) {
            out.push("no zero point on the fixed jaw face".to_string());
        }
        if !named(&["bed", "floor"]) {
            out.push("no zero point on the bed".to_string());
        }
        if !named(&["middle", "center", "centre", "mid"]) {
            out.push("no zero point in the middle of the jaws".to_string());
        }
    }
    if vise && def.kind == solidcraft_cam_model::FixtureKind::Vise && def.jaw_sets.is_empty() {
        out.push("no jaw versions (gripper, dovetail or soft jaws)".to_string());
    }
    out
}

#[cfg(test)]
#[path = "edit_tests.rs"]
mod tests;
