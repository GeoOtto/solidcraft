//! Certified lower bounds of the distance from a point to one face.
//!
//! A face lies on its surface and inside its box (the kernel's loose face box), so its
//! distance from a point is at least the larger of the point's distance to the whole untrimmed
//! surface and its distance to the box. Both are measured here without a solve:
//! - planes, cylinders, cones, spheres and tori (and the sphere a ball patch lies on) in
//!   closed form;
//! - B-spline and NURBS surfaces (and every face the kernel parameterises on a B-spline form) by
//!   branch and bound over the control hulls of their Bézier patches: a patch lies in the box of
//!   its control points (weights above zero), so the least box gap over the patches still open
//!   never exceeds the distance, and patches are split until they are smaller than the
//!   tolerance;
//! - any other surface by the box alone.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};

use cad_geom::det::DetMath;
use solidcraft_kernel::api::record::brep::Surface;
use solidcraft_math::{Vec3, Vec3Geom};

/// How a face's surface is bounded.
#[derive(Debug)]
pub(crate) enum SurfaceBound {
    /// `|n · (p − o)|`.
    Plane { origin: Vec3, normal: Vec3 },
    /// A surface of revolution about `axis` through `origin`, by its meridian profile: points
    /// (ρ, h) at distance ρ from the axis and height h along it.
    Revolved { origin: Vec3, axis: Vec3, profile: Profile },
    /// Bézier patches (homogeneous control points, weights above zero), with their boxes.
    Patches(Vec<Patch>),
    /// Nothing but the face's box.
    BoxOnly,
}

/// A meridian profile.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Profile {
    /// The line ρ = r0 + h·slope, both of its sheets (ρ negative is the other side of the axis).
    Line { r0: f64, slope: f64 },
    /// The circle of `radius` about (ρ, h) = (±centre, 0): a sphere (centre 0) or a torus.
    Circle { centre: f64, radius: f64 },
}

/// A rational Bézier patch: `net[i][j]` homogeneous `[wx, wy, wz, w]`, i along u.
#[derive(Debug)]
pub(crate) struct Patch {
    net: Vec<Vec<[f64; 4]>>,
    lo: Vec3,
    hi: Vec3,
    flat: Flat,
    /// Its four quarters once a search has split it, kept for the next one.
    quarters: OnceLock<Quarters>,
}

/// A box about a patch that lies along it: every point of the patch is within the half width of
/// each way from `at`. A box along the axes about a slanted patch is as thick as the patch is
/// wide; this one gets four times thinner with each split, so a bound off it takes a few splits
/// where the other's takes a hundred.
#[derive(Clone, Copy, Debug)]
struct Flat {
    at: Vec3,
    /// Its three ways, unit and square to one another (the last across the patch), with half its
    /// width that way. All zero where the patch's corners span no plane: it is then all of space,
    /// and says nothing.
    ways: [(Vec3, f64); 3],
}

impl Flat {
    /// The box of a patch with the control points `points`, square to its corners' two diagonals
    /// (`a` to `b` and `c` to `d`): a patch lies in the hull of its control points.
    fn of([a, b, c, d]: [Vec3; 4], points: impl Iterator<Item = Vec3> + Clone) -> Flat {
        let normal = (b - a).cross(d - c).normalized().unwrap_or(Vec3::ZERO);
        let along = if normal == Vec3::ZERO { normal } else { (b - a).normalized().unwrap_or(Vec3::ZERO) };
        let size = points.clone().fold(0.0_f64, |m, q| m.max(q.x.abs()).max(q.y.abs()).max(q.z.abs()));
        let mut at = a;
        let ways = [along, normal.cross(along), normal].map(|way| {
            let (least, most) = points.clone().map(|q| way.dot(q - a)).fold((f64::INFINITY, f64::NEG_INFINITY), |(l, m), h| (l.min(h), m.max(h)));
            at += way * ((least + most) / 2.0);
            // Wider by more than the rounding of a point's place along the way.
            (way, (most - least) / 2.0 + 1e-14 * size)
        });
        Flat { at, ways }
    }

    /// No more than how far `p` is from the patch.
    fn gap(&self, p: Vec3) -> f64 {
        let off = p - self.at;
        // The ways are square to one another only to rounding.
        self.ways.iter().map(|(way, half)| (way.dot(off).abs() - half).max(0.0)).fold(0.0, |sum, g| sum + g * g).sqrt() * (1.0 - 1e-14)
    }

    /// Between which ways along `dir` the ray from `p` is within `by` of the box: `None` never.
    fn along(&self, p: Vec3, dir: Vec3, by: f64) -> Option<(f64, f64)> {
        let off = p - self.at;
        let mut both = (f64::NEG_INFINITY, f64::INFINITY);
        for (way, half) in &self.ways {
            let (h, rise, wide) = (way.dot(off), way.dot(dir), half + by);
            // Beside it: a rise this small says nothing of where, so it is taken as within.
            if rise.abs() >= 1e-12 {
                let (a, b) = ((-wide - h) / rise, (wide - h) / rise);
                both = (both.0.max(a.min(b)), both.1.min(a.max(b)));
            }
        }
        (both.0 <= both.1).then_some(both)
    }
}

/// The least a patch measures for its quarters to be kept, mm: the many below it are each needed
/// by few searches.
const KEPT_ABOVE: f64 = 0.5;

/// The most quarters kept at once, over every patch of every solid (some 800 bytes each for a
/// bicubic one). Past it a search splits for itself, as it would with none kept: what is kept
/// changes how long an answer takes, never the answer.
const MOST_KEPT: usize = 100_000;

/// How many quarters are kept now.
static KEPT: AtomicUsize = AtomicUsize::new(0);

/// A patch's quarters, counted in [`KEPT`] while they are held.
#[derive(Debug)]
struct Quarters(Box<[Patch; 4]>);

impl Quarters {
    fn of(q: &Patch) -> Option<Quarters> {
        if q.size() < KEPT_ABOVE || KEPT.load(Ordering::Relaxed) >= MOST_KEPT {
            return None;
        }
        let quarters = Box::new(q.split()?);
        KEPT.fetch_add(4, Ordering::Relaxed);
        Some(Quarters(quarters))
    }
}

impl Drop for Quarters {
    fn drop(&mut self) {
        KEPT.fetch_sub(4, Ordering::Relaxed);
    }
}

/// A patch as a search holds it.
enum Held<'a> {
    /// One of the surface's, or a quarter kept with it.
    Kept(&'a Patch),
    /// One the search split off for itself.
    Own(Patch),
}

impl<'a> Held<'a> {
    fn patch(&self) -> &Patch {
        match self {
            Held::Kept(q) => q,
            Held::Own(q) => q,
        }
    }

    /// Its four quarters: `None` where it cannot be split.
    fn split(self) -> Option<[Held<'a>; 4]> {
        match self {
            Held::Kept(q) => match q.kept_quarters() {
                Some(quarters) => Some(quarters.each_ref().map(Held::Kept)),
                None => Some(q.split()?.map(Held::Own)),
            },
            Held::Own(q) => Some(q.split()?.map(Held::Own)),
        }
    }
}

fn v(a: [f64; 3]) -> Vec3 {
    Vec3::new(a[0], a[1], a[2])
}

/// How far `p` is outside the box `lo..hi` (0 inside it).
pub(crate) fn box_gap(p: Vec3, lo: Vec3, hi: Vec3) -> f64 {
    let g = |x: f64, a: f64, b: f64| (a - x).max(x - b).max(0.0);
    let (x, y, z) = (g(p.x, lo.x, hi.x), g(p.y, lo.y, hi.y), g(p.z, lo.z, hi.z));
    (x * x + y * y + z * z).sqrt()
}

/// How far along the unit `dir` from `p` the ray first reaches the box `lo..hi` (0 inside it,
/// infinite when it never does).
pub(crate) fn ray_to_box(p: Vec3, dir: Vec3, lo: Vec3, hi: Vec3) -> f64 {
    ray_in_box(p, dir, lo, hi).map_or(f64::INFINITY, |(near, _)| near)
}

/// Between which ways along the unit `dir` from `p` (0 or more) the ray is in the box `lo..hi`:
/// `None` when it never is.
fn ray_in_box(p: Vec3, dir: Vec3, lo: Vec3, hi: Vec3) -> Option<(f64, f64)> {
    let (mut t0, mut t1) = (0.0_f64, f64::INFINITY);
    for (o, d, a, b) in [(p.x, dir.x, lo.x, hi.x), (p.y, dir.y, lo.y, hi.y), (p.z, dir.z, lo.z, hi.z)] {
        if d.abs() < 1e-300 {
            if o < a || o > b {
                return None;
            }
        } else {
            let (u, w) = ((a - o) / d, (b - o) / d);
            t0 = t0.max(u.min(w));
            t1 = t1.min(u.max(w));
        }
    }
    (t0 <= t1 && t0.is_finite()).then_some((t0, t1))
}

/// The most control points one surface may expand to (beyond it the face is bounded by its box).
const MAX_NET: usize = 200_000;

/// How near its cone a cone's B-spline form must be proved to lie to be bounded as the cone (mm).
const FORM_ON_CONE: f64 = 1e-9;
/// The highest degree of a form [`strays`] is asked of (a cone's is 2 by 1).
const MAX_FORM_DEGREE: usize = 6;

/// How finely a distance bound is wanted. Splitting a slanted patch down to the tolerance some
/// way off it takes thousands of splits a point, most of them for nothing.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Need {
    /// To the tolerance, unless it comes to this: more is as good as this.
    Fine(f64),
    /// As [`Need::Fine`], and to within a fifth of itself where that already says it stays below.
    Rough(f64),
}

/// The share of itself a [`Need::Rough`] bound may be short.
const ROUGH: f64 = 0.2;

/// How small a patch a ray meets is split, as a share of how far along the ray it is.
const RAY_ROUGH: f64 = 0.1;

impl Need {
    /// Whether the bound `d`, from a patch of `size` that may hold the nearest point, will do,
    /// where the surface has a point as near as `near`.
    fn met(self, d: f64, size: f64, near: f64) -> bool {
        match self {
            Need::Fine(enough) => d >= enough,
            Need::Rough(enough) => d >= enough || (near.min(d + size) - d <= ROUGH * d && near.min(d + size) < enough),
        }
    }
}

impl SurfaceBound {
    /// The bound for a face on `surface`, or on `form` when the kernel parameterises the face on
    /// that B-spline. A plane, cylinder or sphere held as a rational B-spline is that surface
    /// exactly (the form only gives it the kernel's parameters), so it is bounded in closed form;
    /// a cone or torus that carries a form has the form as its geometry (the record's rule for a
    /// cone narrower than 10⁻¹² and a tube that reaches the axis), and so does every other
    /// surface. A cone whose form is proved here to lie on it ([`strays`], within
    /// [`FORM_ON_CONE`]) is bounded as the cone: the kernel holds every cone on a form, and a
    /// bore with a chamfered mouth was never cleared whole for it (146 s for one bore of
    /// George's comparison part 10).
    pub(crate) fn of(surface: &Surface, form: Option<&Surface>) -> SurfaceBound {
        let exact_held = matches!(
            surface,
            Surface::Plane { .. } | Surface::PlaneThrough { .. } | Surface::Cylinder { .. } | Surface::Sphere { .. } | Surface::BallPatch { .. }
        );
        if exact_held && let Some(b) = analytic(surface) {
            return b;
        }
        if let Some(b) = form.and_then(spline_bound) {
            if matches!(surface, Surface::Cone { .. })
                && let Some(cone) = analytic(surface)
                && let SurfaceBound::Patches(patches) = &b
                && strays(patches, &cone).is_some_and(|d| d <= FORM_ON_CONE)
            {
                return cone;
            }
            return b;
        }
        if form.is_some() {
            return SurfaceBound::BoxOnly;
        }
        analytic(surface).or_else(|| spline_bound(surface)).unwrap_or(SurfaceBound::BoxOnly)
    }

    /// The torus a face on `surface` lies on whose geometry is the B-spline `form`, where the form
    /// is proved to lie on it ([`strays_off_ring`], within [`FORM_ON_CONE`]). `None` for any other
    /// face. The form still bounds the distance, since it ends where the face's quarter of the
    /// tube does; the torus says what no patch can ([`SurfaceBound::beside`],
    /// [`SurfaceBound::crossing`]).
    pub(crate) fn ring_of(surface: &Surface, bound: &SurfaceBound) -> Option<SurfaceBound> {
        let (Surface::Torus { .. }, SurfaceBound::Patches(patches)) = (surface, bound) else { return None };
        let ring = analytic(surface)?;
        strays_off_ring(patches, &ring).is_some_and(|d| d <= FORM_ON_CONE).then_some(ring)
    }

    /// A lower bound of the distance from `p` to the surface, as far as it lies in `lo..hi`;
    /// patches are split until under `tol` across, at most `budget` splits.
    pub(crate) fn lower(&self, p: Vec3, lo: Vec3, hi: Vec3, tol: f64, budget: usize) -> f64 {
        self.lower_to(p, lo, hi, tol, budget, Need::Fine(f64::INFINITY))
    }

    /// [`SurfaceBound::lower`], no finer than `need` asks.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn lower_to(&self, p: Vec3, lo: Vec3, hi: Vec3, tol: f64, budget: usize, need: Need) -> f64 {
        match self {
            SurfaceBound::Plane { origin, normal } => normal.dot(p - *origin).abs(),
            SurfaceBound::Revolved { origin, axis, profile } => {
                let w = p - *origin;
                let h = w.dot(*axis);
                let rho = (w.len2() - h * h).max(0.0).sqrt();
                profile.distance(rho, h)
            }
            SurfaceBound::Patches(patches) => patches_lower(patches, p, lo, hi, tol, budget, need),
            SurfaceBound::BoxOnly => 0.0,
        }
    }

    /// Whether the ray from `p` along the unit `dir` surely keeps further than `by` from a spline
    /// surface as far as it lies in `lo..hi`: patches the ray passes by are dropped, those it does
    /// not are split until under `by` across, or under a [`RAY_ROUGH`] share of how far along the
    /// ray they are (it meets the surface there, or passes too near for a look worth its splits),
    /// at most `budget` splits. `None` for any other surface.
    pub(crate) fn ray_passes(&self, p: Vec3, dir: Vec3, lo: Vec3, hi: Vec3, by: f64, budget: usize) -> Option<bool> {
        let SurfaceBound::Patches(patches) = self else { return None };
        let grown = Vec3::new(by, by, by);
        // How far along the ray it is first within `by` of the patch's box and of its own at once.
        let met = |q: &Patch| -> Option<f64> {
            let (a, b) = (q.lo.max(lo), q.hi.min(hi));
            if !(a.x <= b.x && a.y <= b.y && a.z <= b.z) {
                return None;
            }
            let (near, far) = ray_in_box(p, dir, a - grown, b + grown)?;
            let (into, out) = q.flat.along(p, dir, by)?;
            (into.max(near) <= out.min(far)).then_some(into.max(near))
        };
        let mut open: Vec<(f64, Held)> = patches.iter().filter_map(|q| Some((met(q)?, Held::Kept(q)))).collect();
        for _ in 0..budget {
            let Some((ahead, q)) = open.pop() else { return Some(true) };
            if q.patch().size() <= by.max(RAY_ROUGH * ahead) {
                return Some(false);
            }
            let Some(children) = q.split() else { return Some(false) };
            open.extend(children.into_iter().filter_map(|c| Some((met(c.patch())?, c))));
        }
        Some(open.is_empty())
    }

    /// How far from `p` along the unit `dir` a face on this surface (within `tol` of it) keeps
    /// its distance more than `m` from `level`, and whether only while the ray also stays more
    /// than `level + m` from the face's edges.
    /// - Further than `level + m + tol` from a plane: until the ray comes that near it (never,
    ///   moving away or beside it).
    /// - Nearer than `level - m - tol` to a plane: the face's every interior point is nearer
    ///   than `level - m`, so only its edges can be that far, until the ray leaves the slab.
    /// - A cylinder whose axis runs along `dir`: its distances (to its near and far sides) do
    ///   not change along the ray, so likewise from its edges alone, or never.
    /// - Anything else by the sphere of [`SurfaceBound::lower`]; 0 where nothing is known.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn clear_along(
        &self,
        p: Vec3,
        dir: Vec3,
        level: f64,
        m: f64,
        tol: f64,
        lo: Vec3,
        hi: Vec3,
        spline: f64,
        budget: usize,
    ) -> (f64, bool) {
        let band = m + tol;
        match self {
            SurfaceBound::Plane { origin, normal } => {
                let s = normal.dot(p - *origin);
                let v = normal.dot(dir);
                let a = s.abs();
                if a > level + band {
                    (if s * v < 0.0 { (a - level - band) / v.abs() } else { f64::INFINITY }, false)
                } else if a < level - band {
                    // Leaves the slab |s| < level - band on the side it moves to.
                    let out = if v == 0.0 { f64::INFINITY } else { (level - band - s * v.signum()) / v.abs() };
                    (out.max(0.0), true)
                } else {
                    (0.0, false)
                }
            }
            SurfaceBound::Revolved { origin, axis, profile: Profile::Line { r0, slope } } if *slope == 0.0 && axis.cross(dir).len() < 1e-12 => {
                let w = p - *origin;
                let h = w.dot(*axis);
                let rho = (w.len2() - h * h).max(0.0).sqrt();
                let sides = [(rho - r0).abs(), rho + r0.abs()];
                if sides.iter().all(|d| (d - level).abs() > band) { (f64::INFINITY, sides.iter().any(|d| *d < level)) } else { (0.0, false) }
            }
            _ => ((self.lower(p, lo, hi, spline, budget) - level - band).max(0.0), false),
        }
    }

    /// How far `p` is off the surface to its `normal`'s side (below 0 behind it), where the
    /// surface is in closed form and within `near` of `p` is one sheet curving no tighter than
    /// three times that: exact, the nearest point of the surface being on that sheet. `None` for
    /// any other surface, and nearer than four times `near` to an axis or the middle of a round.
    pub(crate) fn beside(&self, p: Vec3, near: f64) -> Option<(f64, Vec3)> {
        let clear = 4.0 * near;
        let (d, normal) = match self {
            SurfaceBound::Plane { origin, normal } => (normal.dot(p - *origin), *normal),
            SurfaceBound::Revolved { origin, axis, profile } => {
                let w = p - *origin;
                let h = w.dot(*axis);
                let out = w - *axis * h;
                let rho = out.len();
                if !(rho > clear) {
                    return None;
                }
                let out = out * (1.0 / rho);
                match *profile {
                    Profile::Line { r0, slope } => {
                        // The sheet on `p`'s side of the axis.
                        let sheet = if r0 + h * slope < 0.0 { -1.0 } else { 1.0 };
                        let long = (1.0 + slope * slope).sqrt();
                        // The other sheet: near a cone that is almost flat, both may be.
                        if !((rho + (r0 + h * slope).abs()) / long > clear) {
                            return None;
                        }
                        ((rho - sheet * (r0 + h * slope)) / long, (out - *axis * (sheet * slope)) * (1.0 / long))
                    }
                    Profile::Circle { centre, radius } => {
                        let c = out * (rho - centre) + *axis * h;
                        let far = c.len();
                        // A ring's tube may be small beside `near`: all of the ring within `near`
                        // of `p` is one sheet at any size. Going round the axis away from `p` only
                        // takes a point of it further off, as does going round the tube, so every
                        // point of it that near is joined to the nearest one through others.
                        let ring = centre > radius && far > 1e-6;
                        if !(ring || far > clear && radius > clear) {
                            return None;
                        }
                        (far - radius, c * (1.0 / far))
                    }
                }
            }
            SurfaceBound::Patches(_) | SurfaceBound::BoxOnly => return None,
        };
        (d.is_finite() && normal.is_finite()).then_some((d, normal))
    }

    /// The radius of a corner radius this could be, of a tool along `axis`: a ring's own round,
    /// or a cylinder lying square to the tool.
    pub(crate) fn round_of(&self, axis: Vec3) -> Option<f64> {
        match self {
            SurfaceBound::Revolved { profile: Profile::Circle { centre, radius }, .. } if *centre > 0.0 => Some(*radius),
            SurfaceBound::Revolved { axis: along, profile: Profile::Line { r0, slope }, .. } if *slope == 0.0 && along.dot(axis).abs() < 1e-3 => {
                Some(r0.abs())
            }
            _ => None,
        }
    }

    /// How much of the way along the surface from the foot of `p` on it counts towards the distance
    /// from `p`, at least: with `s` the distance to the foot, no point of the surface `w` from the
    /// foot is nearer `p` than √(s² + share × w²). 1 on a plane, less where the surface bends round
    /// `p`. For a surface and a `p` that [`SurfaceBound::beside`] answers for.
    ///
    /// Round a circle of radius r from a point c off its middle, a chord w stands for w² × c / r
    /// more of the distance squared; a surface of revolution is one such circle about its axis and
    /// its profile, a line (all of w²) or a circle, and the two shares add up.
    pub(crate) fn share_along(&self, p: Vec3) -> f64 {
        let SurfaceBound::Revolved { origin, axis, profile } = self else {
            return if matches!(self, SurfaceBound::Plane { .. }) { 1.0 } else { 0.0 };
        };
        let w = p - *origin;
        let h = w.dot(*axis);
        let rho = (w - *axis * h).len();
        // The foot's own distance off the axis, and the share along the profile.
        let (foot, along) = match *profile {
            Profile::Line { r0, slope } => {
                let r = r0 + h * slope;
                let sheet = if r < 0.0 { -1.0 } else { 1.0 };
                (rho - (rho - sheet * r) / (1.0 + slope * slope), 1.0)
            }
            Profile::Circle { centre, radius } => {
                let far = ((rho - centre) * (rho - centre) + h * h).sqrt();
                (centre + (rho - centre) * radius / far, far / radius)
            }
        };
        let share = (rho / foot).min(along).min(1.0);
        if foot > 0.0 && share.is_finite() { share.max(0.0) } else { 0.0 }
    }

    /// Whether a line that meets the surface at 25 degrees off square at most surely keeps off it
    /// again for `by` past there: a small tube is soon through. For a `p` that
    /// [`SurfaceBound::beside`] answers for within `by` (its other surfaces have the room).
    pub(crate) fn met_once_in(&self, by: f64) -> bool {
        match self {
            SurfaceBound::Revolved { profile: Profile::Circle { radius, .. }, .. } => 1.6 * radius > by,
            _ => true,
        }
    }

    /// Whether this is a spline's patches: for tests.
    #[cfg(test)]
    pub(crate) fn is_patches(&self) -> bool {
        matches!(self, SurfaceBound::Patches(_))
    }

    /// Whether the bound is the box alone.
    pub(crate) fn box_only(&self) -> bool {
        matches!(self, SurfaceBound::BoxOnly)
    }
}

impl Profile {
    /// The distance from the meridian point (ρ ≥ 0, h) to the revolved profile: the nearest
    /// profile point at the same longitude, exact for the untrimmed surface.
    fn distance(&self, rho: f64, h: f64) -> f64 {
        match *self {
            Profile::Line { r0, slope } => {
                // Both sheets: ρ' = ±(r0 + h' slope).
                let n = (1.0 + slope * slope).sqrt();
                let a = (rho - r0 - slope * h).abs() / n;
                let b = (rho + r0 + slope * h).abs() / n;
                a.min(b)
            }
            Profile::Circle { centre, radius } => {
                let a = ((rho - centre).det_hypot(h) - radius).abs();
                let b = ((rho + centre).det_hypot(h) - radius).abs();
                a.min(b)
            }
        }
    }
}

fn unit(a: Vec3) -> Option<Vec3> {
    let l = a.len();
    (l.is_finite() && l > 1e-300).then(|| a * (1.0 / l))
}

fn analytic(s: &Surface) -> Option<SurfaceBound> {
    let frame_axes = |f: &solidcraft_kernel::api::record::brep::Frame| {
        let (x, y) = (v(f.x_axis), v(f.y_axis));
        Some((v(f.origin), unit(x.cross(y))?))
    };
    let finite = |x: f64| x.is_finite();
    Some(match s {
        Surface::Plane { origin, u_axis, v_axis } => SurfaceBound::Plane { origin: v(*origin), normal: unit(v(*u_axis).cross(v(*v_axis)))? },
        Surface::PlaneThrough { origin, u_point, v_point } => {
            let o = v(*origin);
            SurfaceBound::Plane { origin: o, normal: unit((v(*u_point) - o).cross(v(*v_point) - o))? }
        }
        Surface::Cylinder { frame, radius } if finite(*radius) => {
            let (origin, axis) = frame_axes(frame)?;
            SurfaceBound::Revolved { origin, axis, profile: Profile::Line { r0: radius.abs(), slope: 0.0 } }
        }
        Surface::Cone { frame, radius_at_origin, half_angle } if finite(*radius_at_origin) && finite(*half_angle) => {
            let (origin, axis) = frame_axes(frame)?;
            let slope = half_angle.det_tan();
            if !slope.is_finite() {
                return None;
            }
            SurfaceBound::Revolved { origin, axis, profile: Profile::Line { r0: *radius_at_origin, slope } }
        }
        Surface::Sphere { frame, radius } if finite(*radius) => {
            let (origin, axis) = frame_axes(frame)?;
            SurfaceBound::Revolved { origin, axis, profile: Profile::Circle { centre: 0.0, radius: radius.abs() } }
        }
        Surface::Torus { frame, major_radius, minor_radius, .. } if finite(*major_radius) && finite(*minor_radius) => {
            let (origin, axis) = frame_axes(frame)?;
            SurfaceBound::Revolved { origin, axis, profile: Profile::Circle { centre: *major_radius, radius: minor_radius.abs() } }
        }
        Surface::BallPatch { center, radius } if finite(*radius) => {
            SurfaceBound::Revolved { origin: v(*center), axis: Vec3::Z, profile: Profile::Circle { centre: 0.0, radius: radius.abs() } }
        }
        _ => return None,
    })
}

/// The Bézier patches of a B-spline or NURBS surface, or `None` for another surface, a net that
/// is malformed or too large, or a weight not above zero.
fn spline_bound(s: &Surface) -> Option<SurfaceBound> {
    let (uk, vk, net): (&[f64], &[f64], Vec<Vec<[f64; 4]>>) = match s {
        Surface::Spline { u_knots, v_knots, points } => {
            (u_knots, v_knots, points.iter().map(|row| row.iter().map(|p| [p[0], p[1], p[2], 1.0]).collect()).collect())
        }
        Surface::RationalSpline { u_knots, v_knots, homogeneous } => (u_knots, v_knots, homogeneous.clone()),
        _ => return None,
    };
    let nu = net.len();
    let nv = net.first()?.len();
    if nu == 0 || nv == 0 || net.iter().any(|r| r.len() != nv) || nu * nv > MAX_NET {
        return None;
    }
    if net.iter().flatten().any(|h| !(h.iter().all(|x| x.is_finite()) && h[3] > 0.0)) {
        return None;
    }
    let pu = uk.len().checked_sub(nu + 1)?;
    let pv = vk.len().checked_sub(nv + 1)?;
    if pu == 0 || pv == 0 || pu > 30 || pv > 30 || !sorted(uk) || !sorted(vk) {
        return None;
    }
    // Rows along u for each v: extract along u first (net[i][j], i along u).
    let columns: Vec<Vec<[f64; 4]>> = (0..nv).map(|j| net.iter().filter_map(|r| r.get(j).copied()).collect()).collect();
    let mut u_segments: Vec<Vec<Vec<[f64; 4]>>> = Vec::new(); // [segment][j][i]
    for col in &columns {
        let segs = bezier_segments(uk, pu, col)?;
        if u_segments.is_empty() {
            u_segments = segs.into_iter().map(|s| vec![s]).collect();
        } else {
            if segs.len() != u_segments.len() {
                return None;
            }
            for (k, s) in segs.into_iter().enumerate() {
                u_segments.get_mut(k)?.push(s);
            }
        }
    }
    let mut patches = Vec::new();
    for seg in &u_segments {
        // seg[j][a]: a along u (pu + 1 points), j along v (nv points). Extract along v for each a.
        let mut per_a: Vec<Vec<Vec<[f64; 4]>>> = Vec::new(); // [a][vseg][b]
        for a in 0..=pu {
            let row: Vec<[f64; 4]> = seg.iter().filter_map(|c| c.get(a).copied()).collect();
            per_a.push(bezier_segments(vk, pv, &row)?);
        }
        let count = per_a.first()?.len();
        for k in 0..count {
            let net: Vec<Vec<[f64; 4]>> = per_a.iter().map(|segs| segs.get(k).cloned().unwrap_or_default()).collect();
            if net.iter().any(|r| r.len() != pv + 1) {
                return None;
            }
            patches.push(Patch::new(net)?);
        }
        if patches.len() > MAX_NET {
            return None;
        }
    }
    (!patches.is_empty()).then_some(SurfaceBound::Patches(patches))
}

/// How far any point of `patches` can be from the whole of `cone` (or cylinder), proved: `None`
/// where nothing is.
///
/// With (x, y, h) a point's place in the cone's frame and r = r0 + h·slope, x² + y² − r² is
/// (ρ − |r|)(ρ + |r|), so the point is at most |x² + y² − r²| / |r| from the cone. Over a patch,
/// that polynomial times the weight squared is again a Bézier net, which nowhere leaves the range
/// of its control values: the most of them over the least weight squared bounds it at every point.
/// A patch that reaches the apex (r through 0) is not said.
fn strays(patches: &[Patch], cone: &SurfaceBound) -> Option<f64> {
    let SurfaceBound::Revolved { origin, axis, profile: Profile::Line { r0, slope } } = cone else { return None };
    let e1 = if axis.x.abs() < 0.6 { Vec3::new(1.0, 0.0, 0.0) } else { Vec3::new(0.0, 1.0, 0.0) };
    let e1 = unit(e1 - *axis * e1.dot(*axis))?;
    let e2 = axis.cross(e1);
    let mut worst = 0.0_f64;
    for patch in patches {
        // The net's x·w, y·w and r·w.
        let coordinate = |f: &dyn Fn(Vec3, f64) -> f64| -> Vec<Vec<f64>> {
            patch.net.iter().map(|row| row.iter().map(|q| f(Vec3::new(q[0], q[1], q[2]) - *origin * q[3], q[3])).collect()).collect()
        };
        let x = coordinate(&|q, _| q.dot(e1));
        let y = coordinate(&|q, _| q.dot(e2));
        let r = coordinate(&|q, w| r0 * w + slope * q.dot(*axis));
        let (xx, yy, rr) = (squared(&x)?, squared(&y)?, squared(&r)?);
        let most = xx.iter().zip(&yy).zip(&rr).map(|((a, b), c)| (a + b - c).abs()).fold(0.0, f64::max);
        let weights = || patch.net.iter().flatten().map(|q| q[3]);
        let lightest = weights().fold(f64::INFINITY, f64::min);
        // r at every point is a weighted mean of its control values.
        let radii = || r.iter().flatten().zip(weights()).map(|(r, w)| r / w);
        let (low, high) = (radii().fold(f64::INFINITY, f64::min), radii().fold(f64::NEG_INFINITY, f64::max));
        let least = if low > 0.0 {
            low
        } else if high < 0.0 {
            -high
        } else {
            return None;
        };
        worst = worst.max(most / (lightest * lightest) / least);
    }
    worst.is_finite().then_some(worst)
}

/// How far any point of `patches` can be from the whole of the torus `ring`, proved, as
/// [`strays`] does for a cone: `None` where nothing is.
///
/// With ρ, h a point's place off and along the axis and s how far it is from the middle of the
/// tube (at ρ = R), (ρ² + h² + R² − r²)² − 4R²ρ² is (s² − r²)((ρ + R)² + h² − r²), whose second
/// factor is at least R² − r². So the point is at most that polynomial's size / (R² − r²) / r
/// from the torus, and the polynomial times the weight to the fourth is again a Bézier net.
fn strays_off_ring(patches: &[Patch], ring: &SurfaceBound) -> Option<f64> {
    let SurfaceBound::Revolved { origin, axis, profile: Profile::Circle { centre, radius } } = ring else { return None };
    let (big, small) = (*centre, *radius);
    if !(small > 0.0 && big > small) {
        return None;
    }
    let mut worst = 0.0_f64;
    for patch in patches {
        let coordinate = |f: &dyn Fn(Vec3, f64) -> f64| -> Vec<Vec<f64>> {
            patch.net.iter().map(|row| row.iter().map(|q| f(Vec3::new(q[0], q[1], q[2]) - *origin * q[3], q[3])).collect()).collect()
        };
        let wide = 2 * patch.net.first()?.len().checked_sub(1)? + 1;
        let rows = |net: Vec<f64>| -> Vec<Vec<f64>> { net.chunks(wide).map(<[f64]>::to_vec).collect() };
        let square = |f: &dyn Fn(Vec3, f64) -> f64| squared(&coordinate(f));
        let (xx, yy, zz) = (square(&|q, _| q.x)?, square(&|q, _| q.y)?, square(&|q, _| q.z)?);
        let (hh, ww) = (square(&|q, _| q.dot(*axis))?, square(&|_, w| w)?);
        let all = xx.iter().zip(&yy).zip(&zz).map(|((x, y), z)| x + y + z);
        // ρ² + h² + R² − r², and 4R²ρ² as 2R × 2R × (all of it less h²) × 1.
        let sum: Vec<f64> = all.clone().zip(&ww).map(|(a, w)| a + (big * big - small * small) * w).collect();
        let off: Vec<f64> = all.zip(&hh).map(|(a, h)| 4.0 * big * big * (a - h)).collect();
        let (sum, off) = (squared(&rows(sum))?, product(&rows(off), &rows(ww))?);
        let most = sum.iter().zip(&off).map(|(a, b)| (a - b).abs()).fold(0.0, f64::max);
        let lightest = patch.net.iter().flatten().map(|q| q[3]).fold(f64::INFINITY, f64::min);
        worst = worst.max(most / (lightest * lightest * lightest * lightest) / (big * big - small * small) / small);
    }
    worst.is_finite().then_some(worst)
}

/// The control values of the square of the Bézier polynomial with control values `net`, row by
/// row; `None` past [`MAX_FORM_DEGREE`].
fn squared(net: &[Vec<f64>]) -> Option<Vec<f64>> {
    product(net, net)
}

/// The control values of the product of two Bézier polynomials of the same degrees, as
/// [`squared`] gives them.
fn product(net: &[Vec<f64>], other: &[Vec<f64>]) -> Option<Vec<f64>> {
    let (pu, pv) = (net.len().checked_sub(1)?, net.first()?.len().checked_sub(1)?);
    if pu > MAX_FORM_DEGREE || pv > MAX_FORM_DEGREE {
        return None;
    }
    let choose = |n: usize, k: usize| (0..k).fold(1.0, |c, i| c * (n - i) as f64 / (i + 1) as f64);
    let mut out = Vec::with_capacity((2 * pu + 1) * (2 * pv + 1));
    for k in 0..=2 * pu {
        for l in 0..=2 * pv {
            let mut sum = 0.0;
            for i in k.saturating_sub(pu)..=k.min(pu) {
                for j in l.saturating_sub(pv)..=l.min(pv) {
                    let (a, b) = (net.get(i)?.get(j)?, other.get(k - i)?.get(l - j)?);
                    sum += choose(pu, i) * choose(pu, k - i) * choose(pv, j) * choose(pv, l - j) * a * b;
                }
            }
            out.push(sum / (choose(2 * pu, k) * choose(2 * pv, l)));
        }
    }
    Some(out)
}

fn sorted(k: &[f64]) -> bool {
    k.iter().all(|x| x.is_finite()) && k.windows(2).all(|w| w.first() <= w.get(1))
}

/// The Bézier control points of each non-empty span of the B-spline curve of degree `p` on the
/// full knot vector `knots` with homogeneous `points`, over its domain `knots[p]..knots[n]`.
fn bezier_segments(knots: &[f64], p: usize, points: &[[f64; 4]]) -> Option<Vec<Vec<[f64; 4]>>> {
    let n = points.len();
    let (a, b) = (*knots.get(p)?, *knots.get(n)?);
    if !(a < b) {
        return None;
    }
    let mut k = knots.to_vec();
    let mut pts = points.to_vec();
    // Every distinct knot in [a, b] to multiplicity p (inserting at most p at each).
    let mut distinct: Vec<f64> = k.iter().copied().filter(|x| *x >= a && *x <= b).collect();
    distinct.dedup();
    for u in distinct {
        let mult = k.iter().filter(|x| **x == u).count();
        for _ in mult..p {
            insert_knot(&mut k, &mut pts, p, u)?;
        }
    }
    // Spans [k_i, k_{i+1}] inside [a, b] with k_i < k_{i+1}: their points are P[i-p..=i].
    let mut out = Vec::new();
    for i in p..k.len().saturating_sub(p + 1) {
        let (k0, k1) = (*k.get(i)?, *k.get(i + 1)?);
        if k0 < k1 && k0 >= a && k1 <= b {
            out.push(pts.get(i.checked_sub(p)?..=i)?.to_vec());
        }
    }
    (!out.is_empty()).then_some(out)
}

/// Boehm's insertion of the knot `u` once (homogeneous points).
fn insert_knot(k: &mut Vec<f64>, pts: &mut Vec<[f64; 4]>, p: usize, u: f64) -> Option<()> {
    // The span: k[s] ≤ u < k[s+1], taking the last such s with k[s] ≤ u (u at a knot: after it).
    let s = k.iter().rposition(|x| *x <= u)?;
    let s = s.min(pts.len().checked_sub(1)?).max(p);
    let mut new = Vec::with_capacity(pts.len() + 1);
    for i in 0..=pts.len() {
        let q = if i + p <= s {
            *pts.get(i)?
        } else if i > s {
            *pts.get(i - 1)?
        } else {
            let (ki, kip) = (*k.get(i)?, *k.get(i + p)?);
            let alpha = if kip > ki { (u - ki) / (kip - ki) } else { 0.0 };
            let (a, b) = (*pts.get(i - 1)?, *pts.get(i)?);
            [0, 1, 2, 3].map(|c| (1.0 - alpha) * a[c] + alpha * b[c])
        };
        new.push(q);
    }
    k.insert(s + 1, u);
    *pts = new;
    Some(())
}

impl Patch {
    fn new(net: Vec<Vec<[f64; 4]>>) -> Option<Patch> {
        let mut lo = Vec3::new(f64::INFINITY, f64::INFINITY, f64::INFINITY);
        let mut hi = -lo;
        for h in net.iter().flatten() {
            if !(h[3] > 0.0) {
                return None;
            }
            let q = Vec3::new(h[0] / h[3], h[1] / h[3], h[2] / h[3]);
            if !q.is_finite() {
                return None;
            }
            lo = lo.min(q);
            hi = hi.max(q);
        }
        let at = |h: &[f64; 4]| Vec3::new(h[0] / h[3], h[1] / h[3], h[2] / h[3]);
        let (first, last) = (net.first()?, net.last()?);
        let corners = [at(first.first()?), at(last.last()?), at(first.last()?), at(last.first()?)];
        let flat = Flat::of(corners, net.iter().flatten().map(at));
        Some(Patch { net, lo, hi, flat, quarters: OnceLock::new() })
    }

    /// Its quarters as kept, kept now where there is room for them.
    fn kept_quarters(&self) -> Option<&[Patch; 4]> {
        if self.quarters.get().is_none() {
            // Another search may keep them first: then these are dropped.
            let _ = self.quarters.set(Quarters::of(self)?);
        }
        self.quarters.get().map(|q| &*q.0)
    }

    /// The patch split at the middle of both parameters.
    fn split(&self) -> Option<[Patch; 4]> {
        let (left, right): (Vec<_>, Vec<_>) = self.net.iter().map(|col| halves(col)).collect::<Option<Vec<_>>>()?.into_iter().unzip();
        // left[i][j] etc. are halves along v (each row i of net is along v). Now split along u.
        let along_u = |half: &Vec<Vec<[f64; 4]>>| -> Option<(Vec<Vec<[f64; 4]>>, Vec<Vec<[f64; 4]>>)> {
            let nv = half.first()?.len();
            let mut a = vec![Vec::new(); half.len()];
            let mut b = vec![Vec::new(); half.len()];
            for j in 0..nv {
                let col: Vec<[f64; 4]> = half.iter().filter_map(|r| r.get(j).copied()).collect();
                let (x, y) = halves(&col)?;
                for (i, (p, q)) in x.into_iter().zip(y).enumerate() {
                    a.get_mut(i)?.push(p);
                    b.get_mut(i)?.push(q);
                }
            }
            Some((a, b))
        };
        let (ll, rl) = along_u(&left)?;
        let (lr, rr) = along_u(&right)?;
        Some([Patch::new(ll)?, Patch::new(rl)?, Patch::new(lr)?, Patch::new(rr)?])
    }

    fn size(&self) -> f64 {
        (self.hi - self.lo).len()
    }

    /// Its corners, which are on the surface.
    fn corners(&self) -> impl Iterator<Item = Vec3> + '_ {
        [self.net.first(), self.net.last()]
            .into_iter()
            .flatten()
            .flat_map(|row| [row.first(), row.last()])
            .flatten()
            .map(|h| Vec3::new(h[0] / h[3], h[1] / h[3], h[2] / h[3]))
    }
}

/// De Casteljau at ½: the two halves of a Bézier polygon.
fn halves(points: &[[f64; 4]]) -> Option<(Vec<[f64; 4]>, Vec<[f64; 4]>)> {
    let n = points.len();
    let mut work = points.to_vec();
    let mut left = Vec::with_capacity(n);
    let mut right = Vec::with_capacity(n);
    left.push(*work.first()?);
    right.push(*work.last()?);
    for r in 1..n {
        for i in 0..n - r {
            let (a, b) = (*work.get(i)?, *work.get(i + 1)?);
            *work.get_mut(i)? = [0, 1, 2, 3].map(|c| 0.5 * (a[c] + b[c]));
        }
        left.push(*work.first()?);
        right.push(*work.get(n - r - 1)?);
    }
    right.reverse();
    Some((left, right))
}

/// The least distance from `p` to the patches, as far as they lie in `lo..hi`, from below:
/// best first, each patch's box (clipped to `lo..hi`) its bound, until the nearest open patch is
/// under `tol` across or `budget` patches have been split.
fn patches_lower(patches: &[Patch], p: Vec3, lo: Vec3, hi: Vec3, tol: f64, budget: usize, need: Need) -> f64 {
    use std::cmp::Ordering;
    use std::collections::BinaryHeap;
    struct Open<'a>(f64, Held<'a>);
    impl PartialEq for Open<'_> {
        fn eq(&self, o: &Self) -> bool {
            self.0 == o.0
        }
    }
    impl Eq for Open<'_> {}
    impl PartialOrd for Open<'_> {
        fn partial_cmp(&self, o: &Self) -> Option<Ordering> {
            Some(self.cmp(o))
        }
    }
    impl Ord for Open<'_> {
        fn cmp(&self, o: &Self) -> Ordering {
            o.0.total_cmp(&self.0)
        }
    }
    // A patch's bound: its box clipped to the face's box (empty: the patch holds none of the
    // face, so it is dropped), or its own box where that is further.
    let bound = |q: &Patch| -> Option<f64> {
        let (a, b) = (q.lo.max(lo), q.hi.min(hi));
        (a.x <= b.x && a.y <= b.y && a.z <= b.z).then(|| box_gap(p, a, b).max(q.flat.gap(p)))
    };
    let mut heap: BinaryHeap<Open> = patches.iter().filter_map(|q| bound(q).map(|d| Open(d, Held::Kept(q)))).collect();
    let mut splits = 0;
    let mut near = f64::INFINITY;
    while let Some(Open(d, q)) = heap.pop() {
        // No patch left is nearer than `d`: it stands as a bound wherever the search stops.
        let size = q.patch().size();
        near = q.patch().corners().filter(|c| box_gap(*c, lo, hi) <= 0.0).fold(near, |n, c| n.min(c.dist(p)));
        if size <= tol || splits >= budget || need.met(d, size, near) {
            return d;
        }
        splits += 1;
        match q.split() {
            Some(children) => {
                for c in children {
                    if let Some(dc) = bound(c.patch()) {
                        // A child lies inside its parent, so its distance is at least the
                        // parent's proved bound: keep the larger of the two (the child's own box,
                        // rounded, can come out a hair below it).
                        heap.push(Open(dc.max(d), c));
                    }
                }
            }
            None => return d,
        }
    }
    // Every patch dropped: none of the surface lies in the face's box, so the box bound stands.
    box_gap(p, lo, hi)
}

#[cfg(test)]
mod tests {
    use super::*;

    const BIG: f64 = 1.0e6;
    fn everywhere() -> (Vec3, Vec3) {
        (Vec3::new(-BIG, -BIG, -BIG), Vec3::new(BIG, BIG, BIG))
    }

    /// y(x) = (x² − 1)² + 0.3 x on x ∈ [−2, 2] as a quartic Bézier in u (x = 4u − 2), swept
    /// along z from 0 to 10 (linear in v): two valleys, the right one lower.
    fn w_curve(x: f64) -> f64 {
        (x * x - 1.0).det_powi(2) + 0.3 * x
    }

    fn w_surface() -> Surface {
        // The power form of y in u, then its Bézier ordinates: with x = 4u − 2,
        // y(u) = Σ c_k u^k; Bézier b_i = Σ_{k ≤ i} C(i,k)/C(4,k) c_k.
        let c = poly_in_u();
        let choose = |n: usize, k: usize| -> f64 { (0..k).fold(1.0, |acc, i| acc * (n - i) as f64 / (i + 1) as f64) };
        let b: Vec<f64> = (0..=4).map(|i| (0..=i).map(|k| choose(i, k) / choose(4, k) * c[k]).sum()).collect();
        let points: Vec<Vec<[f64; 3]>> = (0..=4).map(|i| [0.0, 10.0].iter().map(|z| [-2.0 + i as f64, b[i], *z]).collect()).collect();
        Surface::Spline { u_knots: vec![0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0, 1.0], v_knots: vec![0.0, 0.0, 1.0, 1.0], points }
    }

    /// The coefficients of y(4u − 2) in powers of u.
    fn poly_in_u() -> [f64; 5] {
        // x = 4u − 2: x² = 16u² − 16u + 4; x² − 1 = 16u² − 16u + 3;
        // (x² − 1)² = 256u⁴ − 512u³ + 352u² − 96u + 9; + 0.3x = 1.2u − 0.6.
        [9.0 - 0.6, -96.0 + 1.2, 352.0, -512.0, 256.0]
    }

    /// The distance from (px, py) to the curve, by dense sampling and a golden-section polish:
    /// the reference.
    fn true_distance(px: f64, py: f64) -> f64 {
        let d = |x: f64| (x - px).det_hypot(w_curve(x) - py);
        let n = 200_000;
        let mut best = (f64::INFINITY, 0.0);
        for i in 0..=n {
            let x = -2.0 + 4.0 * i as f64 / n as f64;
            let v = d(x);
            if v < best.0 {
                best = (v, x);
            }
        }
        let (mut a, mut b) = ((best.1 - 4.0 / n as f64).max(-2.0), (best.1 + 4.0 / n as f64).min(2.0));
        for _ in 0..100 {
            let (m1, m2) = (a + (b - a) * 0.382, a + (b - a) * 0.618);
            if d(m1) < d(m2) { b = m2 } else { a = m1 }
        }
        d(0.5 * (a + b)).min(best.0)
    }

    #[test]
    fn the_bezier_form_is_the_curve() {
        // The Bézier ordinates evaluate to the polynomial (checks the test's own surface).
        let Surface::Spline { points, .. } = w_surface() else { return };
        let b: Vec<f64> = points.iter().map(|r| r[0][1]).collect();
        for k in 0..=20 {
            let u = k as f64 / 20.0;
            let mut w = b.clone();
            for r in 1..5 {
                for i in 0..5 - r {
                    w[i] = (1.0 - u) * w[i] + u * w[i + 1];
                }
            }
            assert!((w[0] - w_curve(4.0 * u - 2.0)).abs() < 1e-9);
        }
    }

    #[test]
    fn a_spline_with_two_nearest_valleys_is_bounded_from_below_to_tolerance() {
        let s = SurfaceBound::of(&w_surface(), None);
        assert!(matches!(s, SurfaceBound::Patches(_)));
        let (lo, hi) = everywhere();
        let tol = 0.005;
        // Points between the two valleys, and above, below and beside the curve; z within the
        // sweep (the distance is then the curve's in the plane).
        for (px, py) in [(0.0, -0.4), (0.1, -1.0), (-0.2, -0.3), (0.0, 2.0), (-1.0, -0.6), (1.5, 3.0), (-3.0, 1.0)] {
            let truth = true_distance(px, py);
            let lower = s.lower(Vec3::new(px, py, 5.0), lo, hi, tol, 100_000);
            assert!(lower <= truth + 1e-9, "({px}, {py}): {lower} above the true {truth}");
            assert!(lower >= truth - 2.0 * tol, "({px}, {py}): {lower} far under the true {truth}");
        }
        // Off the sweep's end the distance grows: still bounded from below.
        let truth = true_distance(0.0, -0.4).det_hypot(3.0);
        let lower = s.lower(Vec3::new(0.0, -0.4, 13.0), lo, hi, tol, 100_000);
        assert!(lower <= truth + 1e-9 && lower >= truth - 2.0 * tol, "{lower} vs {truth}");
    }

    #[test]
    fn a_clipped_and_cut_short_search_still_bounds_from_below() {
        let s = SurfaceBound::of(&w_surface(), None);
        let p = Vec3::new(0.0, -0.4, 5.0);
        let truth = true_distance(0.0, -0.4);
        // A budget of a few splits gives a looser bound, never a higher one.
        for budget in [0, 1, 3, 10, 30] {
            let (lo, hi) = everywhere();
            assert!(s.lower(p, lo, hi, 0.001, budget) <= truth + 1e-9);
        }
        // A face box holding only the left valley: the bound is the distance to that part.
        let (lo, hi) = (Vec3::new(-2.0, -BIG, -BIG), Vec3::new(0.0, BIG, BIG));
        let left = {
            let d = |x: f64| x.det_hypot(w_curve(x) + 0.4);
            (0..=200_000).map(|i| d(-2.0 + 2.0 * i as f64 / 200_000.0)).fold(f64::INFINITY, f64::min)
        };
        let lower = s.lower(p, lo, hi, 0.005, 100_000);
        assert!(lower <= left + 1e-9 && lower >= left - 0.01, "{lower}: left valley {left}, whole {truth}");
    }

    #[test]
    fn a_knot_vector_with_inner_knots_extracts_the_same_surface() {
        // The same quartic with an extra knot at u = 0.5 (Boehm by hand through insert_knot),
        // as an unclamped net would come: the bound is unchanged to tolerance.
        let Surface::Spline { u_knots, v_knots, points } = w_surface() else { return };
        let mut cols: Vec<Vec<[f64; 4]>> = Vec::new();
        for j in 0..2 {
            let mut k = u_knots.clone();
            let mut pts: Vec<[f64; 4]> = points.iter().map(|r| [r[j][0], r[j][1], r[j][2], 1.0]).collect();
            insert_knot(&mut k, &mut pts, 4, 0.5).unwrap_or_default();
            insert_knot(&mut k, &mut pts, 4, 0.25).unwrap_or_default();
            cols.push(pts);
            if j == 1 {
                let net: Vec<Vec<[f64; 3]>> =
                    (0..cols[0].len()).map(|i| (0..2).map(|jj| [cols[jj][i][0], cols[jj][i][1], cols[jj][i][2]]).collect()).collect();
                let refined = Surface::Spline { u_knots: k, v_knots: v_knots.clone(), points: net };
                let s = SurfaceBound::of(&refined, None);
                let (lo, hi) = everywhere();
                for (px, py) in [(0.0, -0.4), (0.0, 2.0), (1.5, 3.0)] {
                    let truth = true_distance(px, py);
                    let lower = s.lower(Vec3::new(px, py, 5.0), lo, hi, 0.005, 100_000);
                    assert!(lower <= truth + 1e-9 && lower >= truth - 0.01, "({px}, {py}): {lower} vs {truth}");
                }
            }
        }
    }

    #[test]
    fn analytic_surfaces_are_their_exact_distances() {
        use solidcraft_kernel::api::record::brep::Frame;
        let frame = Frame { origin: [1.0, 2.0, 3.0], x_axis: [1.0, 0.0, 0.0], y_axis: [0.0, 1.0, 0.0] };
        let (lo, hi) = everywhere();
        let at = |s: &Surface, p: [f64; 3]| SurfaceBound::of(s, None).lower(v(p), lo, hi, 0.01, 10);
        let cyl = Surface::Cylinder { frame: frame.clone(), radius: 2.0 };
        assert!((at(&cyl, [6.0, 2.0, 50.0]) - 3.0).abs() < 1e-12 && (at(&cyl, [1.5, 2.0, 0.0]) - 1.5).abs() < 1e-12);
        let sph = Surface::Sphere { frame: frame.clone(), radius: 2.0 };
        assert!((at(&sph, [1.0, 2.0, 8.0]) - 3.0).abs() < 1e-12);
        // A torus of ring 5 and tube 1: from its centre 4, from above the ring at height 3, 2.
        let tor = Surface::Torus { frame: frame.clone(), major_radius: 5.0, minor_radius: 1.0, tube_start: 0.0 };
        assert!((at(&tor, [1.0, 2.0, 3.0]) - 4.0).abs() < 1e-12 && (at(&tor, [6.0, 2.0, 6.0]) - 2.0).abs() < 1e-12);
        // A 45° cone with radius 1 at the origin: the point on its axis 1 below the origin is at
        // the apex... a point (ρ, h) = (5, 0) is (5 − 1)/√2 from the side.
        let cone = Surface::Cone { frame, radius_at_origin: 1.0, half_angle: std::f64::consts::FRAC_PI_4 };
        assert!((at(&cone, [6.0, 2.0, 3.0]) - 4.0 / 2.0_f64.sqrt()).abs() < 1e-12);
        let plane = Surface::Plane { origin: [0.0, 0.0, 1.0], u_axis: [1.0, 0.0, 0.0], v_axis: [0.0, 1.0, 0.0] };
        assert!((at(&plane, [7.0, -3.0, -2.0]) - 3.0).abs() < 1e-12);
    }

    /// A quarter of a cone's form as the kernel holds it: a rational arc at each of two heights
    /// about the axis z through (30, 20), 6.35 across at z = 10, opening at 45°.
    fn quarter_cone(nudge: f64) -> Surface {
        let ring = |z: f64| {
            let (r, w) = (6.35 + (z - 10.0), std::f64::consts::FRAC_1_SQRT_2);
            [[30.0 + r, 20.0, 1.0], [30.0 + r, 20.0 + r, w], [30.0, 20.0 + r, 1.0]].map(|[x, y, w]| [x * w, y * w, z * w, w])
        };
        let (a, mut b) = (ring(10.0), ring(10.5));
        b[1][0] += nudge;
        let homogeneous = a.iter().zip(&b).map(|(a, b)| vec![*a, *b]).collect();
        Surface::RationalSpline { u_knots: vec![0.0, 0.0, 0.0, 1.0, 1.0, 1.0], v_knots: vec![0.0, 0.0, 1.0, 1.0], homogeneous }
    }

    #[test]
    fn a_cones_form_is_taken_for_the_cone_only_where_it_is_proved_to_lie_on_it() {
        use solidcraft_kernel::api::record::brep::Frame;
        let frame = |at: [f64; 3]| Frame { origin: at, x_axis: [1.0, 0.0, 0.0], y_axis: [0.0, 1.0, 0.0] };
        let cone = |at: [f64; 3], r: f64, half_angle: f64| Surface::Cone { frame: frame(at), radius_at_origin: r, half_angle };
        let own = cone([30.0, 20.0, 10.0], 6.35, std::f64::consts::FRAC_PI_4);
        let closed = |s: &Surface, form: &Surface| matches!(SurfaceBound::of(s, Some(form)), SurfaceBound::Revolved { .. });
        assert!(closed(&own, &quarter_cone(0.0)));
        // A form a hair off the cone, or a cone the form is not on, keeps the form.
        assert!(!closed(&own, &quarter_cone(1e-6)));
        assert!(!closed(&cone([30.0, 20.0, 10.0], 6.35 + 1e-6, std::f64::consts::FRAC_PI_4), &quarter_cone(0.0)));
        assert!(!closed(&cone([30.0 + 1e-6, 20.0, 10.0], 6.35, std::f64::consts::FRAC_PI_4), &quarter_cone(0.0)));
        assert!(!closed(&cone([30.0, 20.0, 10.0], 6.35, std::f64::consts::FRAC_PI_4 + 1e-5), &quarter_cone(0.0)));
        // What is proved is never less than the form is really off: walked along the nudged ring.
        let nudged = quarter_cone(1e-4);
        let (Some(SurfaceBound::Patches(patches)), Some(whole)) = (spline_bound(&nudged), analytic(&own)) else { panic!("a spline and a cone") };
        let proved = strays(&patches, &whole).unwrap();
        let Surface::RationalSpline { homogeneous, .. } = &nudged else { panic!("a spline") };
        let (lo, hi) = everywhere();
        let mut off = 0.0_f64;
        for k in 0..=100 {
            let t = f64::from(k) / 100.0;
            let b = [(1.0 - t) * (1.0 - t), 2.0 * t * (1.0 - t), t * t];
            let q = [0, 1, 2, 3].map(|c| (0..3).map(|i| b[i] * homogeneous[i][1][c]).sum::<f64>());
            off = off.max(whole.lower(Vec3::new(q[0] / q[3], q[1] / q[3], q[2] / q[3]), lo, hi, 0.01, 10));
        }
        assert!(off > 1e-6 && proved >= off, "{proved} proved, {off} off");
    }

    /// A quarter round the axis z of a quarter round the tube of a torus of 0.5 at 100.5, about
    /// (30, 20), as the kernel holds a corner radius.
    fn quarter_ring(nudge: f64) -> Surface {
        let w = std::f64::consts::FRAC_1_SQRT_2;
        let tube = [[100.0, 5.0, 1.0], [100.0, 4.5, w], [100.5, 4.5, 1.0]];
        let mut homogeneous: Vec<Vec<[f64; 4]>> = tube
            .iter()
            .map(|&[r, z, v]| {
                let round = [[r, 0.0, 1.0], [r, r, w], [0.0, r, 1.0]];
                round.iter().map(|&[x, y, u]| [(30.0 + x) * u * v, (20.0 + y) * u * v, z * u * v, u * v]).collect()
            })
            .collect();
        homogeneous[1][1][0] += nudge;
        let knots = || vec![0.0, 0.0, 0.0, 1.0, 1.0, 1.0];
        Surface::RationalSpline { u_knots: knots(), v_knots: knots(), homogeneous }
    }

    #[test]
    fn a_corner_radius_is_taken_for_its_ring_only_where_its_form_is_proved_to_lie_on_it() {
        use solidcraft_kernel::api::record::brep::Frame;
        let torus = |x: f64, major: f64, minor: f64| Surface::Torus {
            frame: Frame { origin: [x, 20.0, 5.0], x_axis: [1.0, 0.0, 0.0], y_axis: [0.0, 1.0, 0.0] },
            major_radius: major,
            minor_radius: minor,
            tube_start: 0.0,
        };
        let taken = |s: &Surface, form: &Surface| SurfaceBound::ring_of(s, &SurfaceBound::of(s, Some(form))).is_some();
        let own = torus(30.0, 100.5, 0.5);
        assert!(taken(&own, &quarter_ring(0.0)));
        assert!(!taken(&own, &quarter_ring(1e-6)), "a form a hair off it");
        for other in [torus(30.0 + 1e-6, 100.5, 0.5), torus(30.0, 100.5 + 1e-6, 0.5), torus(30.0, 100.5, 0.5 + 1e-6)] {
            assert!(!taken(&other, &quarter_ring(0.0)), "a ring the form is not on");
        }
        // What is proved is never less than the form is really off.
        let nudged = quarter_ring(1e-3);
        let (Some(SurfaceBound::Patches(patches)), Some(ring)) = (spline_bound(&nudged), analytic(&own)) else { panic!("a spline and a ring") };
        let proved = strays_off_ring(&patches, &ring).unwrap();
        let Surface::RationalSpline { homogeneous, .. } = &nudged else { panic!("a spline") };
        let (lo, hi) = everywhere();
        let share = |t: f64| [(1.0 - t) * (1.0 - t), 2.0 * t * (1.0 - t), t * t];
        let mut off = 0.0_f64;
        for (k, l) in (0..=40).flat_map(|k| (0..=40).map(move |l| (k, l))) {
            let (a, b) = (share(f64::from(k) / 40.0), share(f64::from(l) / 40.0));
            let q = [0, 1, 2, 3].map(|c| (0..9).map(|i| a[i / 3] * b[i % 3] * homogeneous[i / 3][i % 3][c]).sum::<f64>());
            off = off.max(ring.lower(Vec3::new(q[0] / q[3], q[1] / q[3], q[2] / q[3]), lo, hi, 0.01, 10));
        }
        assert!(off > 1e-5 && proved >= off, "{proved} proved, {off} off");
    }

    /// What a search keeps of its splits changes no answer: the same with nothing kept, on the
    /// first search and on one that finds its quarters kept.
    #[test]
    fn kept_quarters_change_no_answer() {
        let (lo, hi) = everywhere();
        let points: Vec<Vec3> =
            (0..60_i32).map(|k| Vec3::new(f64::from(k % 10) * 0.5 - 2.2, f64::from(k % 7) - 1.5, f64::from(k % 6) * 2.0 - 0.5)).collect();
        let dir = Vec3::new(0.6, 0.0, 0.8);
        let ask = |s: &SurfaceBound| -> Vec<(f64, f64, Option<bool>)> {
            let one = |p: &Vec3| {
                (s.lower(*p, lo, hi, 0.005, 300), s.lower_to(*p, lo, hi, 0.005, 150, Need::Rough(0.5)), s.ray_passes(*p, dir, lo, hi, 0.01, 400))
            };
            points.iter().map(one).collect()
        };
        let kept = |s: &SurfaceBound| matches!(s, SurfaceBound::Patches(q) if q.iter().any(|q| q.quarters.get().is_some()));
        let fresh = || spline_bound(&w_surface()).unwrap();
        // No room for any (other tests only run slower meanwhile).
        KEPT.fetch_add(MOST_KEPT, Ordering::Relaxed);
        let without = fresh();
        let want = ask(&without);
        assert!(!kept(&without));
        KEPT.fetch_sub(MOST_KEPT, Ordering::Relaxed);
        let with = fresh();
        assert_eq!(ask(&with), want, "keeping");
        assert!(kept(&with));
        assert_eq!(ask(&with), want, "kept");
    }

    /// A patch lies in its own box: its quarters' quarters' corners are points of the surface, no
    /// point is further from the box than from them, and four splits on the box's thickness is a
    /// small share of the patch's size.
    #[test]
    fn a_patch_lies_in_its_own_box_and_the_box_thins_with_every_split() {
        let Some(SurfaceBound::Patches(patches)) = spline_bound(&w_surface()) else { panic!("patches") };
        let quarters = |of: Vec<Patch>| -> Vec<Patch> { of.iter().flat_map(|q| q.split().unwrap()).collect() };
        let mut level: Vec<Patch> = patches;
        for depth in 0..5 {
            for q in &level {
                let inner = quarters(quarters(vec![Patch::new(q.net.clone()).unwrap()]));
                for c in inner.iter().flat_map(Patch::corners) {
                    assert!(q.flat.gap(c) <= 0.0, "depth {depth}: {c:?} is {} out of the box", q.flat.gap(c));
                    for off in [[3.0, 0.1, -0.2], [-0.2, 2.0, 0.3], [0.1, -0.3, -4.0], [1.0, -1.0, 0.5], [0.01, 0.0, 0.02]] {
                        let p = c + Vec3::new(off[0], off[1], off[2]);
                        assert!(q.flat.gap(p) <= p.dist(c) + 1e-12, "depth {depth}: {p:?} is {} off the box, {} off {c:?}", q.flat.gap(p), p.dist(c));
                    }
                    // A ray through a point of the patch is in its box there.
                    let dir = Vec3::new(0.48, 0.6, 0.64);
                    let (into, out) = q.flat.along(c - dir * 3.0, dir, 1e-9).unwrap();
                    assert!(into <= 3.0 && out >= 3.0, "{into}..{out}");
                }
                assert!(depth < 4 || q.flat.ways[2].1 < 0.1 * q.size(), "{} thick of {}", q.flat.ways[2].1, q.size());
            }
            level = quarters(level);
        }
    }
}
