//! A setup's zero made from picks: faces, edges, axes and corners on the part, the stock or a
//! fixture, in any mix that pins one point (`cam-plan/Plan - Zero from picks on part, stock and
//! fixture (2026-12-07).md`, Verify Vera's rulings in it).
//!
//! `Wcs.origin` stays the stored truth every reader uses; `Setup::zero_from` only records how it
//! was made, so the picks can be solved again and compared. A zero never moves by itself.
//!
//! The solver here is pure: each pick, once a caller has read its exact geometry, is a
//! [`ZeroRule`] (a plane, a line or a point in design coordinates), and [`solve`] says where zero
//! is, which way it can still slide, or which two picks disagree.

use cad_geom::det::DetMath;
use serde::{Deserialize, Serialize};

use crate::Vec3;

/// The most picks one zero may hold: bounds hostile input; three planes are the most a real one
/// needs, and a few more may agree with them.
pub const MAX_ZERO_PICKS: usize = 8;

/// The most rules [`solve`] takes: a pick that sets only some axes gives one plane per axis, so
/// [`MAX_ZERO_PICKS`] picks can give up to three times as many rules.
pub const MAX_ZERO_RULES: usize = 3 * MAX_ZERO_PICKS;
/// Two picks pin the same direction when their directions are within this angle (0.5°, the seat
/// and chamfer picks' angle): they must then agree in position, or they clash.
pub const ZERO_SAME_DIRECTION: f64 = 0.5 * std::f64::consts::PI / 180.0;
/// A pick must add a direction at least this far (5°) from what earlier picks pin; between
/// [`ZERO_SAME_DIRECTION`] and this, two faces a few degrees apart would put zero far away, and
/// the picks are refused as nearly parallel.
pub const ZERO_SQUARE_ENOUGH: f64 = 5.0 * std::f64::consts::PI / 180.0;
/// Every pick must lie within this distance of the solved zero, mm (one micron: an imported
/// fixture's faces carry about 1e-7 rad of rounding, 2e-5 mm over 200 mm, and nothing the shop
/// measures is this small). Beyond it the picks clash; nothing is averaged, and zero still sits
/// exactly on the earliest picks.
pub const ZERO_AGREE_TOL: f64 = 1e-3;
/// A stored zero has moved from where its picks solve to when it is further than this, mm. The
/// geometry is exact, so anything over it is a real move.
pub const ZERO_MOVED_TOL: f64 = 1e-6;

/// The farthest a [`ZeroPick::Away`] puts zero from its pick, mm (10 m: past any table here).
pub const MAX_ZERO_AWAY: f64 = 1e4;

/// One pick of a setup's zero: what it is on and which geometry of it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "on", rename_all = "snake_case")]
pub enum ZeroPick {
    /// On a body of the part to machine.
    Part { body: String, geometry: ZeroGeometry },
    /// On the setup's stock, by the stock's own names. Only an exactly defined stock (a box, a
    /// cylinder, a picked body) can be picked for a zero; stock carried from an earlier setup is
    /// refused there, and in a probing means the bar that setup started with.
    Stock { geometry: ZeroGeometry },
    /// On a library fixture in the setup's workholding. `fixture` is its `FixtureUse::use_id`
    /// (its own id in the setup, so one of three like vises is told from the others), never its
    /// place in the list: a removed fixture leaves the pick
    /// unresolved, and it never lands on the fixture next to it. `body` is the body's path in the
    /// fixture's model.
    Fixture { fixture: String, body: String, geometry: ZeroGeometry },
    /// On a design body that is a fixture (`Setup.fixture_bodies`).
    DesignFixture { body: String, geometry: ZeroGeometry },
    /// A named datum of a library fixture (`FixtureDef.datums`), by the fixture's
    /// `FixtureUse::use_id` and the datum's id.
    Datum { fixture: String, datum: String },
    /// Another pick that sets only these setup axes (George, 2026-12-21: "click somewhere for x
    /// and y to be and then set z to bottom of stock"). A corner or centre sets each listed axis
    /// to its own coordinate; a flat face must be square to the one axis it sets; a straight
    /// edge or an axis must be square to every axis it sets. Read with [`on_axes`]. The inner
    /// pick is never itself an `Axes` pick.
    Axes { axes: Vec<SetupAxis>, pick: Box<ZeroPick> },
    /// One setup axis from a side of an exact box, in the setup's axes: the stock's (refused on
    /// stock carried from an earlier setup, like every stock pick) or the part bodies'.
    Side { of: BoxOf, axis: SetupAxis, side: BoxSide },
    /// One setup axis a typed distance from what another pick gives it: `by` mm along that axis,
    /// toward its plus side (zero a set height over the vise's bed). The inner pick is any that
    /// can set that axis: a side of a box on the same axis, or a pick as [`ZeroPick::Axes`] takes.
    Away { axis: SetupAxis, by: f64, pick: Box<ZeroPick> },
    /// The zero point of an earlier setup in the program, by its id (George, 2026-12-21: "being
    /// able to select same origin as previous setup"): read as a spot in design coordinates, one
    /// plane per axis of this setup it sets. It reads that setup's stored `Wcs.origin`, never its
    /// picks. When a command moves that zero, this setup follows in the same step (George: "i
    /// would like it to follow") and carries a `SetupFinding::ZeroFollowed` note; a zero that
    /// moves any other way is reported, never followed. A setup that is gone, this one, or one
    /// that is not earlier leaves it unresolved.
    Setup { setup: String },
    /// A construction point, axis or plane of the design, by its feature id; `name` is its name
    /// as the Browser shows it, kept for the words. A point is a corner, an axis a line through
    /// zero, a plane a face zero lies in (George, 2026-12-22: "it wont let you select a
    /// construction point"). A feature that is gone or suppressed leaves the pick unresolved.
    Construction { feature: u64, name: String },
    /// A point of a sketch, or the center of a sketch circle or arc, by the sketch's feature id
    /// and the point's or the curve's id in it (George, 2026-12-22: clicking a circle should give
    /// its center). Zero is that point. A sketch or an id that is gone leaves the pick
    /// unresolved.
    Sketch { sketch: u64, id: String },
    /// A kind of pick a newer version wrote. It can not be resolved here, so the zero counts as
    /// not checked.
    #[serde(other)]
    Unknown,
}

/// The geometry a pick takes from its body, by the body's persistent names.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ZeroGeometry {
    /// A flat face: zero lies in its plane.
    Face { name: String },
    /// Two parallel flat faces: zero lies in the plane half-way between them.
    MidFaces { a: String, b: String },
    /// A straight edge: zero lies on its line.
    Edge { name: String },
    /// The axis of a bore, boss or dowel (a cylinder or cone face, or a round edge): zero lies on
    /// it.
    Axis { name: String },
    /// A corner, or the centre of a round edge: zero is that point.
    Point { name: String },
    /// A spot clicked on a flat or curved face where no corner or centre was near: zero is
    /// `at` (design coordinates), which must still lie on the face when the picks are solved
    /// again, or the pick no longer resolves.
    OnFace { name: String, at: Vec3 },
    /// A kind of geometry a newer version wrote. It can not be resolved here, so the zero counts
    /// as not checked (Verify Vera on #633: a newer geometry inside a known pick still reads).
    #[serde(other)]
    Unknown,
}

/// One of the setup's own axes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SetupAxis {
    X,
    Y,
    Z,
}

/// Whose exact box a [`ZeroPick::Side`] is on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BoxOf {
    Stock,
    Part,
}

/// Which side of a box along one setup axis: low (left, front, bottom), the middle, or high
/// (right, back, top).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BoxSide {
    Min,
    Mid,
    Max,
}

impl ZeroPick {
    /// Whether this pick is well formed as a pick list entry: an [`ZeroPick::Axes`] lists one to
    /// three different axes and does not hold another `Axes` pick.
    ///
    /// # Errors
    /// What is wrong, in words.
    pub fn check(&self) -> Result<(), String> {
        if let Self::Setup { setup } = self {
            return if setup.is_empty() || setup.len() > 200 { Err("a pick of another setup's zero names that setup".into()) } else { Ok(()) };
        }
        match self {
            Self::Construction { name, .. } if name.len() > 200 => return Err("a construction pick's name is too long".into()),
            Self::Sketch { id, .. } if id.is_empty() || id.len() > 200 => return Err("a sketch pick names the point or circle it is on".into()),
            _ => {}
        }
        if let Self::Away { axis, by, pick } = self {
            if !(by.is_finite() && by.abs() <= MAX_ZERO_AWAY) {
                return Err("the distance typed for zero is not a usable one".into());
            }
            return match &**pick {
                Self::Axes { .. } | Self::Away { .. } => Err("a distance from a pick holds a pick for some axes or another distance".into()),
                Self::Side { axis: of, .. } if of != axis => Err("a distance along one axis is from a side on another".into()),
                inner => inner.check(),
            };
        }
        let Self::Axes { axes, pick } = self else { return Ok(()) };
        if axes.is_empty() || axes.len() > 3 {
            return Err("a pick for some axes names one to three of X, Y and Z".into());
        }
        let mut seen = axes.clone();
        seen.sort_unstable();
        seen.dedup();
        if seen.len() != axes.len() {
            return Err("a pick names the same axis twice".into());
        }
        if matches!(**pick, Self::Axes { .. } | Self::Away { .. }) {
            return Err("a pick for some axes holds another such pick".into());
        }
        if matches!(**pick, Self::Side { .. }) {
            return Err("a side of a box already names its own axis: it is not held in a pick for some axes".into());
        }
        pick.check()
    }
}

/// The rules a pick pins when it sets only the setup axes `axes` (unit directions, design
/// coordinates): one plane per axis, square to it.
///
/// A point sets each axis to its own coordinate. A plane must be square to its one axis (within
/// [`ZERO_SAME_DIRECTION`]) and sets it. A line must be square to every axis it sets.
///
/// # Errors
/// A plane given more than one axis, or turned from it; a line along an axis it sets; no axes,
/// or an axis or rule of no length or not finite: in words.
pub fn on_axes(rule: ZeroRule, axes: &[Vec3]) -> Result<Vec<ZeroRule>, String> {
    if axes.is_empty() || axes.len() > 3 {
        return Err("a pick for some axes names one to three of them".into());
    }
    let axes = axes.iter().map(|a| unit(*a).ok_or_else(|| "a setup axis has no length".to_string())).collect::<Result<Vec<_>, _>>()?;
    let plane = |point: Vec3, normal: Vec3| ZeroRule::Plane { point, normal };
    match rule {
        ZeroRule::Point(q) if finite(q) => Ok(axes.iter().map(|a| plane(q, *a)).collect()),
        ZeroRule::Plane { point, normal } if finite(point) => {
            let n = unit(normal).ok_or_else(|| "the face has no direction".to_string())?;
            let [a] = axes.as_slice() else { return Err("a flat face sets one axis, the one it is square to".into()) };
            if norm(cross(n, *a)) > ZERO_SAME_DIRECTION.det_sin() {
                return Err("the face is not square to that axis: pick a face square to it".into());
            }
            Ok(vec![plane(point, *a)])
        }
        ZeroRule::Line { point, direction } if finite(point) => {
            let d = unit(direction).ok_or_else(|| "the edge has no direction".to_string())?;
            if axes.iter().any(|a| dot(d, *a).abs() > ZERO_SAME_DIRECTION.det_sin()) {
                return Err("the edge runs along an axis it would set: pick one square to it".into());
            }
            Ok(axes.iter().map(|a| plane(point, *a)).collect())
        }
        _ => Err("the pick has no usable geometry".into()),
    }
}

/// `rule`, one a single setup axis is set by, moved `by` mm along `axis` (a direction, design
/// coordinates).
///
/// # Errors
/// An axis of no length, in words.
pub fn moved_along(rule: ZeroRule, axis: Vec3, by: f64) -> Result<ZeroRule, String> {
    let a = unit(axis).ok_or_else(|| "a setup axis has no length".to_string())?;
    Ok(match rule {
        ZeroRule::Plane { point, normal } => ZeroRule::Plane { point: add_scaled(point, a, by), normal },
        ZeroRule::Line { point, direction } => ZeroRule::Line { point: add_scaled(point, a, by), direction },
        ZeroRule::Point(q) => ZeroRule::Point(add_scaled(q, a, by)),
    })
}

/// What a fixture datum is, read from its frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DatumKind {
    /// The plane through the frame's origin, square to its Z.
    Plane,
    /// The line through the frame's origin along its Z.
    Axis,
    /// The frame's origin.
    Point,
}

/// A named place on a library fixture that a zero can be put on with one click: a vise's fixed
/// jaw face, its bed, the middle of its jaws. In the fixture's own model frame.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FixtureDatum {
    /// Unique among the fixture's datums.
    pub id: String,
    /// What the shop calls it ("Fixed jaw face").
    pub name: String,
    pub kind: DatumKind,
    pub frame: crate::Frame,
    /// It rides the moving jaw, so it moves with the opening (and, with the jaws closed on the
    /// stock, whenever the stock changes). A zero on it says so when it is picked.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub moves_with_jaw: bool,
    /// It rides the fixed jaw. On a centering vise (`Slide::centering`) that jaw moves too, so it
    /// moves with the opening as `moves_with_jaw` does; on any other fixture it stands with the
    /// fixture. A datum with neither stands with the fixture (on a centering vise, the middle
    /// line between the jaws).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub on_fixed_jaw: bool,
}

/// A pick's exact geometry in design coordinates: what [`solve`] works from.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ZeroRule {
    /// Zero lies in the plane through `point` with this `normal`.
    Plane { point: Vec3, normal: Vec3 },
    /// Zero lies on the line through `point` along `direction`.
    Line { point: Vec3, direction: Vec3 },
    /// Zero is this point.
    Point(Vec3),
}

/// Where the picks put zero.
#[derive(Clone, Debug, PartialEq)]
pub enum ZeroSolve {
    /// One point obeys every pick.
    Pinned(Vec3),
    /// The picks leave zero free to slide along these unit directions (one, two or, with no
    /// picks, three, square to each other).
    Free(Vec<Vec3>),
    /// Picks `first` and `second` (places in the list) pin the same thing `by` mm apart.
    Clash { first: usize, second: usize, by: f64 },
    /// Picks `first` and `second` are nearly parallel: together they would put zero far away.
    NearlyParallel { first: usize, second: usize },
}

fn dot(a: Vec3, b: Vec3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: Vec3, b: Vec3) -> Vec3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn sub(a: Vec3, b: Vec3) -> Vec3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn add_scaled(a: Vec3, b: Vec3, k: f64) -> Vec3 {
    [a[0] + b[0] * k, a[1] + b[1] * k, a[2] + b[2] * k]
}

fn norm(a: Vec3) -> f64 {
    dot(a, a).sqrt()
}

fn unit(a: Vec3) -> Option<Vec3> {
    let n = norm(a);
    (n.is_finite() && n > 1e-12).then(|| [a[0] / n, a[1] / n, a[2] / n])
}

fn finite(a: Vec3) -> bool {
    a.iter().all(|v| v.is_finite())
}

/// A unit vector square to `d` (a unit vector): the cross product with the axis `d` is least
/// along.
fn any_square_to(d: Vec3) -> Vec3 {
    let axis = if d[0].abs() <= d[1].abs() && d[0].abs() <= d[2].abs() {
        [1.0, 0.0, 0.0]
    } else if d[1].abs() <= d[2].abs() {
        [0.0, 1.0, 0.0]
    } else {
        [0.0, 0.0, 1.0]
    };
    unit(cross(d, axis)).unwrap_or([0.0, 0.0, 1.0])
}

/// One pinned direction: zero's coordinate along `dir` is `value`; `pick` is the pick that
/// pinned it.
#[derive(Clone, Copy)]
struct Pin {
    dir: Vec3,
    value: f64,
    pick: usize,
}

/// What is pinned so far: up to three unit directions, square to each other.
struct Pinned {
    pins: Vec<Pin>,
}

enum Step {
    Added,
    Agrees,
    Stop(ZeroSolve),
}

impl Pinned {
    /// The part of `a` outside what is pinned.
    fn outside(&self, a: Vec3) -> Vec3 {
        self.pins.iter().fold(a, |r, p| add_scaled(r, p.dir, -dot(a, p.dir)))
    }

    /// The earliest pick whose direction `a` leans on most: the one a clash or a near-parallel
    /// is named against.
    fn leans_on(&self, a: Vec3) -> usize {
        let mut best = (0.0_f64, 0);
        for p in &self.pins {
            let k = dot(a, p.dir).abs();
            if k > best.0 + 1e-12 {
                best = (k, p.pick);
            }
        }
        best.1
    }

    /// The point nearest `q` that obeys every pin.
    fn nearest(&self, q: Vec3) -> Vec3 {
        self.pins.iter().fold(q, |r, p| add_scaled(r, p.dir, p.value - dot(q, p.dir)))
    }

    /// Take the rule "zero's coordinate along the unit direction `a` is that of `q`", from pick
    /// `pick`.
    fn take(&mut self, a: Vec3, q: Vec3, pick: usize) -> Step {
        let r = self.outside(a);
        let sine = norm(r);
        if sine <= ZERO_SAME_DIRECTION.det_sin() {
            // The same direction as what is pinned: it must agree where the pick is.
            let by = dot(a, sub(self.nearest(q), q)).abs();
            return if by <= ZERO_AGREE_TOL { Step::Agrees } else { Step::Stop(ZeroSolve::Clash { first: self.leans_on(a), second: pick, by }) };
        }
        if sine < ZERO_SQUARE_ENOUGH.det_sin() {
            return Step::Stop(ZeroSolve::NearlyParallel { first: self.leans_on(a), second: pick });
        }
        let Some(dir) = unit(r) else { return Step::Agrees };
        // Along `dir`, zero is where the rule's plane meets what is already pinned.
        let base = self.nearest(q);
        let value = dot(dir, base) + dot(a, sub(q, base)) / sine;
        self.pins.push(Pin { dir, value, pick });
        Step::Added
    }

    fn point(&self) -> Option<Vec3> {
        (self.pins.len() == 3).then(|| self.pins.iter().fold([0.0; 3], |p, pin| add_scaled(p, pin.dir, pin.value)))
    }

    fn free(&self) -> Vec<Vec3> {
        match self.pins.as_slice() {
            [] => vec![[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            [a] => {
                let u = any_square_to(a.dir);
                vec![u, cross(a.dir, u)]
            }
            [a, b] => unit(cross(a.dir, b.dir)).into_iter().collect(),
            _ => Vec::new(),
        }
    }
}

/// How far `p` is from obeying `rule`, mm.
fn off(rule: &ZeroRule, p: Vec3) -> f64 {
    match rule {
        ZeroRule::Plane { point, normal } => unit(*normal).map_or(f64::INFINITY, |n| dot(n, sub(p, *point)).abs()),
        ZeroRule::Line { point, direction } => unit(*direction).map_or(f64::INFINITY, |d| {
            let v = sub(p, *point);
            norm(add_scaled(v, d, -dot(v, d)))
        }),
        ZeroRule::Point(q) => norm(sub(p, *q)),
    }
}

/// Where the picks put zero, in the coordinates the rules are in.
///
/// The earliest picks in the list that pin a point decide it, and every later pick is checked
/// against that point: nothing is averaged, so two picks that disagree are named, not blended.
/// Once the point is known every pick is held to it within [`ZERO_AGREE_TOL`], the ones taken as
/// agreeing earlier too, so the result is never more than that off any pick.
/// Directions within [`ZERO_SAME_DIRECTION`] count as the same direction and must agree within
/// [`ZERO_AGREE_TOL`]; a pick less than [`ZERO_SQUARE_ENOUGH`] from what is already pinned is
/// refused as nearly parallel.
///
/// # Errors
/// More than [`MAX_ZERO_RULES`] rules, a value that is not finite, or a normal or direction of
/// no length: in words, naming the pick by its place in the list from 1.
pub fn solve(rules: &[ZeroRule]) -> Result<ZeroSolve, String> {
    if rules.len() > MAX_ZERO_RULES {
        return Err(format!("a zero takes at most {MAX_ZERO_PICKS} picks"));
    }
    let mut pinned = Pinned { pins: Vec::with_capacity(3) };
    for (i, rule) in rules.iter().enumerate() {
        let bad = || format!("pick {} has no usable geometry", i + 1);
        if pinned.point().is_some() {
            // Zero is pinned: a later pick only has to agree with it, checked below.
            continue;
        }
        // The directions this pick pins, those lying in what is already pinned first, so each
        // is judged against the earlier picks by its true angle to them.
        let (directions, q): (Vec<Vec3>, Vec3) = match rule {
            ZeroRule::Plane { point, normal } => {
                let n = unit(*normal).filter(|_| finite(*point)).ok_or_else(bad)?;
                (vec![n], *point)
            }
            ZeroRule::Line { point, direction } => {
                let d = unit(*direction).filter(|_| finite(*point)).ok_or_else(bad)?;
                let first = match pinned.pins.as_slice() {
                    // Square to the line and as near the pinned direction as it gets.
                    [a] => unit(add_scaled(a.dir, d, -dot(a.dir, d))),
                    // Square to the line and inside the pinned plane.
                    [a, b] => unit(cross(cross(a.dir, b.dir), d)),
                    _ => None,
                }
                .unwrap_or_else(|| any_square_to(d));
                (vec![first, cross(d, first)], *point)
            }
            ZeroRule::Point(q) => {
                if !finite(*q) {
                    return Err(bad());
                }
                let mut dirs: Vec<Vec3> = pinned.pins.iter().map(|p| p.dir).collect();
                dirs.extend(pinned.free());
                (dirs, *q)
            }
        };
        for a in directions {
            if let Step::Stop(stop) = pinned.take(a, q, i) {
                return Ok(stop);
            }
        }
    }
    let Some(p) = pinned.point() else { return Ok(ZeroSolve::Free(pinned.free())) };
    // Every pick is held to the point the earliest ones gave, also those taken as agreeing
    // before the point was known: they were judged only where they were picked, and a face up
    // to [`ZERO_SAME_DIRECTION`] off another can be far from zero a long way along it.
    for (i, rule) in rules.iter().enumerate() {
        let by = off(rule, p);
        if !by.is_finite() {
            return Err(format!("pick {} has no usable geometry", i + 1));
        }
        if by > ZERO_AGREE_TOL {
            let first = match rule {
                ZeroRule::Plane { normal, .. } => unit(*normal).map_or(0, |n| pinned.leans_on(n)),
                _ => pinned.pins.first().map_or(0, |p| p.pick),
            };
            return Ok(ZeroSolve::Clash { first, second: i, by });
        }
    }
    Ok(ZeroSolve::Pinned(p))
}

/// Whether a stored zero has moved from where its picks solve to now.
#[must_use]
pub fn zero_moved(stored: Vec3, solved: Vec3) -> Option<f64> {
    let by = norm(sub(stored, solved));
    (!by.is_finite() || by > ZERO_MOVED_TOL).then_some(by)
}
