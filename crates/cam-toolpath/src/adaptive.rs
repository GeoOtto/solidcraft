//! 2D adaptive clearing: fronts that grow from an entry helix by one radial width of cut at a
//! time, so the tool takes a light side cut instead of the offset pocket's rings
//! (`cam-plan/Plan - 2D adaptive clearing (2026-12-05).md`).
//!
//! The tool-centre region `L0` is the floor shrunk by the tool radius plus the radial stock, as
//! for a pocket; each separate piece of it is cleared on its own. In a piece:
//!
//! - **Entry.** A helix of centre-path radius `h` (half the tool radius, else a quarter) round a
//!   centre `c` accepted exactly: `c` lies in the piece shrunk by `h`, so the helix and the tool
//!   stay inside the piece. Finding `c` is a search for the deepest point (successive exact
//!   erosions); accepting it is an exact placement.
//! - **Fronts.** `F0` is the disk of radius `h` round `c`: the centres the helix has swept, whose
//!   tool discs clear `F0` grown by `r`. Each next front region is `F(k+1) = (Fk grown by ae)
//!   ∩ piece`, every boolean exact. A tool centred anywhere in `F(k+1)` is within `ae` of `Fk`,
//!   so once the boundary of `F(k+1)` has been cut, `F(k+1)` grown by `r` is cleared: the
//!   centre region after the front is `F(k+1)` itself, and along a straight stretch of front the
//!   side cut is exactly `ae` (engagement `acos(1 - ae / r)`).
//! - **What a front cuts.** The boundary of `F(k+1)` minus the parts that are also boundary of
//!   `Fk` (pieces of the piece's own wall already reached): closed loops, or open chains whose
//!   ends lie on `Fk`'s boundary, which an earlier front cut. Climb milling: loops as the region
//!   gives them (outer counter-clockwise, holes clockwise), material on the tool's right.
//! - **Links.** A link between chains stays down when its centre segment lies inside the front
//!   region `F(k+1)`: the tool then never meets more than the front's own width `ae` of uncut
//!   material, though it can meet it head-on for up to `ae` of travel (PR C measures and limits
//!   that). Otherwise the tool lifts; it comes down onto an open chain's start, which lies on cut
//!   floor, or ramps round a closed loop as the pocket does.
//! - **Depths.** Every level is cleared in full from its own helix; the second and later helixes
//!   come down from the floor of the level above.
//!
//! The fronts end at the piece's wall, so the floor the tool can reach (the piece grown by `r`)
//! is cleared, as the pocket's is. Engagement is measured exactly by [`measure`]; holding it under
//! a limit (small loops where a front meets a corner) is the plan's next step, not done here.

use cad_values::{Loop2, Region2, Seg2, Vec2};
use solidcraft_cam_model::{Move, Passes};
use solidcraft_kernel_api::BoolOp;
use solidcraft_kernel_api::regions::{RegionPlace, Regions};
use solidcraft_math::prelude::*;

use crate::build::{Path, v3};
use crate::engagement::engagement;
use crate::geom2::{TOL, check_regions, restart_loop, split_full_circles};
use crate::offset::{BOOLEAN_TOLERANCE, offset_regions_until, segment_band, union_all};
use crate::pocket::link_inside;
use crate::{Cutter, Feeds, MAX_LEVELS, Stop, ToolpathError, check_passes, depth_levels};

/// The entry helix's centre-path radius, as fractions of the tool radius, tried in turn.
pub const HELIX_RADII: [f64; 2] = [0.5, 0.25];

/// Chains of new front shorter than this (mm) are rounding where two boundaries meet, not front.
const MIN_CHAIN: f64 = 1e-3;

/// A chain no farther than this (mm) from the region it grew from is rounding where the fronts
/// meet the wall, not front.
const MIN_FRONT_WIDTH: f64 = 1e-4;

/// One cut of a front: a closed loop, or an open chain whose ends lie on cut floor.
#[derive(Clone, Debug, PartialEq)]
pub struct Chain {
    /// Lines and arcs end to end, in cutting order (no arc of more than half a turn).
    pub segs: Vec<Seg2>,
    pub closed: bool,
}

/// One front: the centre region once it is cut, and its chains in cutting order.
#[derive(Clone, Debug, PartialEq)]
pub struct Front {
    pub region: Vec<Region2>,
    pub chains: Vec<Chain>,
    /// How far this front lies beyond the one before (mm, at most the radial width of cut).
    pub width: f64,
}

/// The plan of one piece of the tool-centre region.
#[derive(Clone, Debug, PartialEq)]
pub struct Piece {
    pub region: Region2,
    /// The entry helix's centre and centre-path radius.
    pub centre: Vec2,
    pub helix: f64,
    pub fronts: Vec<Front>,
}

impl Piece {
    /// Where the helix starts and ends (angle 0 of its circle).
    pub fn helix_start(&self) -> Vec2 {
        self.centre + Vec2::new(self.helix, 0.0)
    }

    fn helix_loop(&self) -> Vec<Seg2> {
        split_full_circles(vec![Seg2::Arc { center: self.centre, radius: self.helix, start: 0.0, sweep: std::f64::consts::TAU }])
    }
}

/// The fronts of every piece of `regions`' tool-centre region for `cutter`, leaving
/// `radial_stock`, at radial width of cut `ae` (mm, above 0 and at most the tool radius).
/// `helix` is the entry helix's centre-path radius (above 0, at most the tool radius), or `None`
/// to try [`HELIX_RADII`] in turn.
pub fn plan<K: Regions>(
    kernel: &K,
    regions: &[Region2],
    cutter: Cutter,
    radial_stock: f64,
    ae: f64,
    helix: Option<f64>,
    stop: Stop,
) -> Result<Vec<Piece>, ToolpathError> {
    check_regions(regions)?;
    if regions.is_empty() {
        return Err(ToolpathError::NoGeometry);
    }
    let r = cutter.radius;
    if !(r.is_finite() && r > 0.0) {
        return Err(ToolpathError::Parameter { name: "tool radius", value: r });
    }
    if !(ae.is_finite() && ae > 0.0 && ae <= r) {
        return Err(ToolpathError::Parameter { name: "radial width of cut", value: ae });
    }
    if !(radial_stock.is_finite() && r + radial_stock > 0.0) {
        return Err(ToolpathError::Parameter { name: "radial stock to leave", value: radial_stock });
    }
    if let Some(h) = helix
        && !(h.is_finite() && h > 0.0 && h <= r)
    {
        // Above the tool radius the helix leaves an uncut core round its centre.
        return Err(ToolpathError::Parameter {
            name: "helix diameter (the hole cut: above the tool diameter, at most twice it)",
            value: 2.0 * (h + r),
        });
    }
    let radii: Vec<f64> = match helix {
        Some(h) => vec![h],
        None => HELIX_RADII.iter().map(|f| f * r).collect(),
    };
    let l0 = offset_regions_until(kernel, regions, -(r + radial_stock), stop)?;
    if l0.is_empty() {
        return Err(ToolpathError::ToolDoesNotFit);
    }
    l0.into_iter().map(|piece| piece_plan(kernel, piece, r, ae, &radii, stop)).collect()
}

fn piece_plan<K: Regions>(kernel: &K, piece: Region2, r: f64, ae: f64, radii: &[f64], stop: Stop) -> Result<Piece, ToolpathError> {
    let (centre, helix) = entry(kernel, &piece, r, radii, stop)?;
    let mut prev = vec![disk(centre, helix)];
    let mut pos = centre + Vec2::new(helix, 0.0);
    let mut fronts: Vec<Front> = Vec::new();
    let convex = is_convex(&piece);
    let helix_arc = [Seg2::Arc { center: centre, radius: helix, start: 0.0, sweep: std::f64::consts::TAU }];
    let mut reach = helix;
    for _ in 0..MAX_LEVELS {
        stop.check()?;
        let grows_from = fronts.last().map(|f| f.chains.iter().flat_map(|c| c.segs.iter()).copied().collect::<Vec<_>>());
        let w0 = front_width(grows_from.as_deref().unwrap_or(&helix_arc), r, ae);
        // Where two fronts close round an island they can meet at a point, and the kernel
        // refuses some booleans with edges that touch to rounding. A front a hair narrower
        // (never wider: the floor-coverage proof needs w <= ae) moves the meeting off that point.
        let mut built = None;
        let mut last_err = None;
        for shrink in [1.0, 1.0 - 1e-3, 0.97, 0.9, 0.75] {
            let w = w0 * shrink;
            let attempt = if convex {
                // In a convex piece every point is reached from the helix's disk in a straight
                // line, so a front region is that disk grown by the sum of the widths so far,
                // clipped to the piece: the same region, one boolean instead of a union of bands.
                front_from(kernel, &[disk(centre, reach + w)], &prev, &piece)
            } else {
                let last = fronts.last().map(|f| f.chains.as_slice());
                next_front(kernel, &prev, last, &piece, w, stop)
            };
            match attempt {
                Ok(front) => {
                    built = Some((front, w));
                    break;
                }
                Err(e @ ToolpathError::Kernel(_)) => last_err = Some(e),
                Err(e) => return Err(e),
            }
        }
        let Some(((next, chains), w)) = built else {
            return Err(last_err.unwrap_or(ToolpathError::NoGeometry));
        };
        reach += w;
        if chains.is_empty() {
            reached_the_wall(kernel, &piece, &prev, stop)?;
            return Ok(Piece { region: piece, centre, helix, fronts });
        }
        let chains = order(chains, &mut pos);
        fronts.push(Front { region: next.clone(), chains, width: w });
        prev = next;
    }
    Err(ToolpathError::TooManyPasses)
}

/// Checks exactly that the fronts, now ended, reached the whole piece: the fronts can stop
/// growing short of the wall where their bands are built a little short (see [`chain_band`]),
/// and stopping there silently would leave floor uncut. Anything of `piece` outside the last
/// front region wider than [`MIN_FRONT_WIDTH`] refuses, naming a point of it.
fn reached_the_wall<K: Regions>(kernel: &K, piece: &Region2, last: &[Region2], stop: Stop) -> Result<(), ToolpathError> {
    let left = kernel.region_boolean(std::slice::from_ref(piece), last, BoolOp::Cut, BOOLEAN_TOLERANCE).map_err(ToolpathError::kernel)?;
    if left.is_empty() {
        return Ok(());
    }
    let wide = offset_regions_until(kernel, &left, -MIN_FRONT_WIDTH, stop)?;
    match wide.first().and_then(|r| r.outer.segs.first()) {
        None => Ok(()),
        Some(s) => {
            let at = s.start();
            Err(ToolpathError::Unreached { x: at.x, y: at.y })
        }
    }
}

/// The width of the front that grows from the tool-centre path `from`: `ae`, or less where an
/// arc of it turns counter-clockwise (climb milling: material outside the arc, wrapping the tool,
/// as when a bore is opened). See [`concave_width`]. A short arc (under half the tool radius
/// long: the tool pivoting round a chain's end, an inside corner of material) or one so tight that
/// it would need less than a tenth of `ae` does not set the width: one such pivot would make every
/// front of the part narrow, and the corner loops take those stretches.
pub fn front_width(from: &[Seg2], r: f64, ae: f64) -> f64 {
    let floor = MIN_WIDTH_FRACTION * ae;
    let mut w = ae;
    for s in from {
        if let Seg2::Arc { radius, sweep, .. } = *s
            && sweep > 0.0
            && radius * sweep >= r / 2.0
        {
            let c = concave_width(radius, r, ae);
            if c >= floor {
                w = w.min(c);
            }
        }
    }
    w
}

/// The smallest front width as a fraction of `ae`: where a concave cut needs less, the corner
/// loops take the load.
pub const MIN_WIDTH_FRACTION: f64 = 0.1;

/// The width `w` at which a tool of radius `r` whose centre runs on the circle of radius
/// `rho0 + w`, round cleared material out to radius `rho0 + r` (the previous centre circle of
/// radius `rho0` grown by `r`), has exactly the engagement of a straight side cut of width `ae`,
/// `L = acos(1 - ae / r)`.
///
/// The tool circle (centre at distance `s` from the middle) meets the cleared edge (radius `R1`)
/// where the angle from the outward direction is `acos((R1² - s² - r²) / (2 s r))`, so the
/// engagement equals `L` when `R1² = s² + r² + 2 s r cos L`. With `R1 = rho0 + r` this is a
/// quadratic in `s`: `s = -r cos L + sqrt(r² cos² L + (rho0 + r)² - r²)`, and `w = s - rho0`. It
/// tends to `ae` as `rho0` grows (a straight wall) and is at most `ae`.
pub fn concave_width(rho0: f64, r: f64, ae: f64) -> f64 {
    let c = 1.0 - ae / r;
    let s = -r * c + (r * r * c * c + (rho0 + r) * (rho0 + r) - r * r).max(0.0).sqrt();
    (s - rho0).clamp(0.0, ae)
}

/// The front after the centre region `prev` in `piece`: the region `(prev grown by ae) ∩ piece`
/// and the chains of its boundary that are not boundary of `prev` (unordered; none once the
/// fronts have reached the wall).
///
/// `cut` is the last front's chains (`None` for `prev` given whole, as the helix's disk): `prev`
/// grown by `ae` is `prev` united with the radius-`ae` bands round its boundary, and only those
/// chains need a band. The rest of `prev`'s boundary lies on the piece's wall (a point of it
/// inside the piece would be inside the next region, so not on its boundary): its band reaches
/// into `prev` or out of the piece, except at its ends, which are a chain's ends too.
pub fn next_front<K: Regions>(
    kernel: &K,
    prev: &[Region2],
    cut: Option<&[Chain]>,
    piece: &Region2,
    ae: f64,
    stop: Stop,
) -> Result<(Vec<Region2>, Vec<Chain>), ToolpathError> {
    let grown = match cut {
        None => offset_regions_until(kernel, prev, ae, stop)?,
        Some(chains) => match grow_by_chains(kernel, prev, chains, ae, stop) {
            // The kernel refuses a few unions of near-tangent bands; the whole offset is the same
            // region, built from every boundary segment instead.
            Err(ToolpathError::Kernel(_)) => {
                let loops: Vec<Chain> = prev.iter().flat_map(|r| r.loops()).map(|lp| Chain { segs: lp.segs.clone(), closed: true }).collect();
                grow_by_chains(kernel, prev, &loops, ae, stop)?
            }
            other => other?,
        },
    };
    front_from(kernel, &grown, prev, piece)
}

/// `prev` united with the radius-`ae` bands round `chains`.
fn grow_by_chains<K: Regions>(kernel: &K, prev: &[Region2], chains: &[Chain], ae: f64, stop: Stop) -> Result<Vec<Region2>, ToolpathError> {
    let mut bands = Vec::new();
    for c in chains {
        bands.extend(chain_band(c, ae)?);
    }
    let bands = union_all(kernel, bands, stop)?;
    if bands.is_empty() {
        return Ok(prev.to_vec());
    }
    kernel.region_boolean(prev, &bands, BoolOp::Union, BOOLEAN_TOLERANCE).map_err(ToolpathError::kernel)
}

/// The front region `grown ∩ piece` after `prev`, and its new chains.
fn front_from<K: Regions>(kernel: &K, grown: &[Region2], prev: &[Region2], piece: &Region2) -> Result<(Vec<Region2>, Vec<Chain>), ToolpathError> {
    let next = kernel.region_boolean(grown, std::slice::from_ref(piece), BoolOp::Intersect, BOOLEAN_TOLERANCE).map_err(ToolpathError::kernel)?;
    // A boolean keeps every boundary a piece of an input boundary, so a loop gathers runs of arcs
    // on one circle (or lines on one line) from fronts before; joined back into one, the next
    // offset has fewer bands and the kernel fewer near-coincident ends.
    let next: Vec<Region2> = next
        .into_iter()
        .map(|r| Region2 {
            outer: Loop2 { segs: merge_runs(&r.outer.segs, true) },
            holes: r.holes.iter().map(|h| Loop2 { segs: merge_runs(&h.segs, true) }).collect(),
        })
        .collect();
    let chains = new_chains(kernel, &next, prev)?.into_iter().filter(|c| chain_width(c, prev) >= MIN_FRONT_WIDTH).collect();
    Ok((next, chains))
}

/// How far `chain` lies from the boundary of `prev` at its widest, judged at every segment's
/// ends and middle, so a chain thin in one place and wide in another is kept.
fn chain_width(chain: &Chain, prev: &[Region2]) -> f64 {
    let dist = |p: Vec2| prev.iter().flat_map(|r| r.loops()).flat_map(|lp| lp.segs.iter()).map(|s| s.distance_to(p)).fold(f64::INFINITY, f64::min);
    chain.segs.iter().flat_map(|s| [s.start(), s.mid(), s.end()]).map(dist).fold(0.0, f64::max)
}

/// Whether `piece` is convex: no hole, every arc counter-clockwise, and every joint turning left.
fn is_convex(piece: &Region2) -> bool {
    let segs = &piece.outer.segs;
    piece.holes.is_empty()
        && segs.iter().all(|s| !matches!(*s, Seg2::Arc { sweep, .. } if sweep < 0.0))
        && segs.iter().zip(segs.iter().cycle().skip(1)).all(|(a, b)| a.end_tangent().cross(b.start_tangent()) >= -1e-9)
}

/// The region a disk of radius `ae` sweeps along `chain`, as pieces whose union it is: one body
/// per run of lines on one line or arcs on one circle (a whole circle is one annulus) and a disk
/// at each end of each run. Where this is a little short of the exact sweep (a tight arc's body,
/// a tiny run, two disks almost on one point), the front is narrower there, never wider: any
/// region between `Fk` and `Fk` grown by `ae` whose new boundary is cut keeps the floor-coverage
/// proof, and the kernel is spared edges a few thousandths long that it cannot read back.
fn chain_band(chain: &Chain, ae: f64) -> Result<Vec<Region2>, ToolpathError> {
    let tiny = TINY_PIECE.min(ae / 4.0);
    let runs = merge_runs(&chain.segs, chain.closed);
    let mut out = Vec::new();
    for (i, s) in runs.iter().enumerate() {
        // A run shorter than this has only the disk at its start.
        if s.length() < tiny {
            out.push(disk(s.start(), ae));
            continue;
        }
        out.push(body(s, ae)?);
        out.push(disk(s.end(), ae));
        if i == 0 && !chain.closed {
            out.push(disk(s.start(), ae));
        }
    }
    // Two disks whose centres are a few thousandths apart meet at a near-tangent the kernel
    // cannot read back; one of them is enough (the front a sliver narrower there, never wider).
    let mut kept: Vec<Region2> = Vec::with_capacity(out.len());
    for piece in out {
        let centre = disk_centre(&piece);
        if let Some(c) = centre
            && kept.iter().filter_map(disk_centre).any(|k| k.dist(c) < tiny)
        {
            continue;
        }
        kept.push(piece);
    }
    Ok(kept)
}

/// The centre of a disk made by [`disk`], or `None` for any other region.
fn disk_centre(r: &Region2) -> Option<Vec2> {
    match (r.holes.is_empty(), r.outer.segs.as_slice()) {
        (true, [Seg2::Arc { center, sweep, .. }]) if sweep.abs() >= std::f64::consts::TAU - 1e-12 => Some(*center),
        _ => None,
    }
}

/// Pieces of a chain shorter than this (mm) are banded by their end disks alone.
/// At most a quarter of the front's width, so narrow fronts don't lean on the end check.
const TINY_PIECE: f64 = 5e-2;

/// `segs` with neighbours on one line, or on one circle turning the same way, joined.
fn merge_runs(segs: &[Seg2], closed: bool) -> Vec<Seg2> {
    let mut out: Vec<Seg2> = Vec::with_capacity(segs.len());
    for &s in segs {
        if let Some(last) = out.last_mut()
            && let Some(j) = join(last, &s)
        {
            *last = j;
            continue;
        }
        out.push(s);
    }
    if closed
        && out.len() > 1
        && let (Some(&last), Some(&first)) = (out.last(), out.first())
        && let Some(j) = join(&last, &first)
    {
        out.pop();
        out[0] = j;
    }
    out
}

/// `a` then `b` as one line or arc, when they lie on one line or circle and turn the same way.
fn join(a: &Seg2, b: &Seg2) -> Option<Seg2> {
    if a.end().dist(b.start()) > BOOLEAN_TOLERANCE {
        return None;
    }
    match (*a, *b) {
        (Seg2::Line { a: p, b: q }, Seg2::Line { b: e, .. }) => {
            let d = q - p;
            let len = d.len();
            ((e - p).cross(d).abs() <= BOOLEAN_TOLERANCE * len && (e - q).dot(d) > 0.0).then_some(Seg2::Line { a: p, b: e })
        }
        (Seg2::Arc { center: c1, radius: r1, start, sweep: w1 }, Seg2::Arc { center: c2, radius: r2, sweep: w2, .. }) => {
            let w = w1 + w2;
            (c1.dist(c2) <= BOOLEAN_TOLERANCE && (r1 - r2).abs() <= BOOLEAN_TOLERANCE && w1 * w2 > 0.0 && w.abs() <= std::f64::consts::TAU + 1e-9)
                .then_some(Seg2::Arc { center: c1, radius: r1, start, sweep: w.clamp(-std::f64::consts::TAU, std::f64::consts::TAU) })
        }
        _ => None,
    }
}

/// The points whose foot on `s` (square to it) lies on it, within `ae` of it: a rectangle for a
/// line; an annular sector for an arc (a sector to the centre when `ae` reaches it; a whole circle
/// gives an annulus or a disk).
fn body(s: &Seg2, ae: f64) -> Result<Region2, ToolpathError> {
    match *s {
        Seg2::Line { a, b } => {
            let Some(d) = (b - a).normalized() else { return Ok(disk(a, ae)) };
            let n = d.perp() * ae;
            Ok(Region2 { outer: Loop2::polygon(&[a - n, b - n, b + n, a + n]), holes: Vec::new() })
        }
        Seg2::Arc { center, radius, start, sweep } => {
            // On the arc's inner side the body stops at half the arc's radius: a tight arc (the
            // tool pivoting round a chain's end) would otherwise give an inner arc a few
            // thousandths long, or a sector to the centre. Stopping short only makes the front
            // narrower there, never wider.
            let (lo, w) = if sweep >= 0.0 { (start, sweep) } else { (start + sweep, -sweep) };
            let outer = radius + ae;
            let inner = (radius - ae).max(radius / 2.0);
            let at = |rad: f64, ang: f64| center + Vec2::from_angle(ang) * rad;
            if w >= std::f64::consts::TAU - 1e-12 {
                return Ok(Region2 { outer: Loop2::circle(center, outer), holes: vec![Loop2::circle(center, inner).reversed()] });
            }
            Ok(Region2 {
                outer: Loop2 {
                    segs: vec![
                        Seg2::Arc { center, radius: outer, start: lo, sweep: w },
                        Seg2::Line { a: at(outer, lo + w), b: at(inner, lo + w) },
                        Seg2::Arc { center, radius: inner, start: lo + w, sweep: -w },
                        Seg2::Line { a: at(inner, lo), b: at(outer, lo) },
                    ],
                },
                holes: Vec::new(),
            })
        }
        _ => Err(ToolpathError::FreeForm),
    }
}

/// An entry helix's centre and centre-path radius in `piece`, accepted exactly.
fn entry<K: Regions>(kernel: &K, piece: &Region2, r: f64, radii: &[f64], stop: Stop) -> Result<(Vec2, f64), ToolpathError> {
    let one = std::slice::from_ref(piece);
    for &h in radii {
        let room = offset_regions_until(kernel, one, -h, stop)?;
        if room.is_empty() {
            continue;
        }
        for c in deepest_points(kernel, &room, r, stop)? {
            let mut placed = false;
            for region in &room {
                placed |= kernel.region_place(region, c).map_err(ToolpathError::kernel)? != RegionPlace::Outside;
            }
            if placed {
                return Ok((c, h));
            }
        }
    }
    let at = piece.outer.segs.first().map(|s| s.start()).unwrap_or(Vec2::new(0.0, 0.0));
    let h = radii.iter().copied().fold(f64::INFINITY, f64::min);
    Err(ToolpathError::NoEntry { x: at.x, y: at.y, helix_diameter: 2.0 * (h + r) })
}

/// Candidate helix centres, best first: points of the deepest non-empty erosion of `room`
/// (found by doubling, then halving the step four times), its loops' centroids then their
/// segments' middles.
fn deepest_points<K: Regions>(kernel: &K, room: &[Region2], r: f64, stop: Stop) -> Result<Vec<Vec2>, ToolpathError> {
    let mut deep = room.to_vec();
    let mut lo = 0.0;
    let mut hi = None;
    let mut d = r;
    for _ in 0..64 {
        let e = offset_regions_until(kernel, room, -d, stop)?;
        if e.is_empty() {
            hi = Some(d);
            break;
        }
        deep = e;
        lo = d;
        d *= 2.0;
    }
    if let Some(mut hi) = hi {
        for _ in 0..4 {
            let mid = (lo + hi) / 2.0;
            let e = offset_regions_until(kernel, room, -mid, stop)?;
            if e.is_empty() {
                hi = mid;
            } else {
                deep = e;
                lo = mid;
            }
        }
    }
    let mut out = Vec::new();
    for region in &deep {
        out.push(region.outer.centroid());
    }
    for region in &deep {
        out.extend(region.outer.segs.iter().map(|s| s.mid()));
    }
    Ok(out)
}

/// The parts of `next`'s boundary that are not boundary of `prev`, as chains: a loop with no
/// such part is a closed chain; otherwise each run of new segments between two old ones.
fn new_chains<K: Regions>(kernel: &K, next: &[Region2], prev: &[Region2]) -> Result<Vec<Chain>, ToolpathError> {
    let corners: Vec<Vec2> = prev.iter().flat_map(|r| r.loops()).flat_map(|lp| lp.segs.iter().map(|s| s.start())).collect();
    let mut out = Vec::new();
    for region in next {
        for lp in region.loops() {
            let mut pieces: Vec<(Seg2, bool)> = Vec::new();
            for s in &lp.segs {
                for part in split_at_points(s, &corners) {
                    let mut old = false;
                    for p in prev {
                        old |= kernel.region_place(p, part.mid()).map_err(ToolpathError::kernel)? == RegionPlace::Boundary;
                    }
                    pieces.push((part, !old));
                }
            }
            if pieces.iter().all(|p| p.1) {
                let segs = pieces.into_iter().map(|p| p.0).collect::<Vec<_>>();
                if crate::geom2::length(&segs) >= MIN_CHAIN {
                    out.push(Chain { segs, closed: true });
                }
                continue;
            }
            // Start just after an old piece, so every run of new pieces is whole.
            let Some(first_old) = pieces.iter().position(|p| !p.1) else { continue };
            let n = pieces.len();
            let mut run: Vec<Seg2> = Vec::new();
            for k in 1..=n {
                let (s, new) = pieces[(first_old + k) % n];
                if new {
                    run.push(s);
                } else if !run.is_empty() {
                    let segs = std::mem::take(&mut run);
                    if crate::geom2::length(&segs) >= MIN_CHAIN {
                        out.push(Chain { segs, closed: false });
                    }
                }
            }
        }
    }
    Ok(out)
}

/// `s` split at every point of `points` that lies on it (within the boolean tolerance), not at
/// its ends.
fn split_at_points(s: &Seg2, points: &[Vec2]) -> Vec<Seg2> {
    let len = s.length();
    if len <= TOL {
        return vec![*s];
    }
    let mut ts: Vec<f64> = points
        .iter()
        .filter_map(|&p| {
            let t = s.closest_param(p);
            (s.point_at(t).dist(p) <= BOOLEAN_TOLERANCE && t * len > 1e-6 && (1.0 - t) * len > 1e-6).then_some(t)
        })
        .collect();
    if ts.is_empty() {
        return vec![*s];
    }
    ts.sort_by(f64::total_cmp);
    ts.dedup_by(|a, b| (*a - *b) * len < 1e-6);
    let mut out = Vec::with_capacity(ts.len() + 1);
    let mut t0 = 0.0;
    for t in ts.into_iter().chain(std::iter::once(1.0)) {
        out.push(s.part(t0, t));
        t0 = t;
    }
    out
}

/// `chains` in cutting order from `pos`, nearest start next; a closed loop is restarted at its
/// point nearest the tool. Leaves `pos` at the last chain's end.
fn order(mut chains: Vec<Chain>, pos: &mut Vec2) -> Vec<Chain> {
    let mut out = Vec::with_capacity(chains.len());
    while !chains.is_empty() {
        let mut best = (0, f64::INFINITY, 0, 0.0);
        for (i, c) in chains.iter().enumerate() {
            if c.closed {
                for (j, s) in c.segs.iter().enumerate() {
                    let t = s.closest_param(*pos);
                    let d = s.point_at(t).dist(*pos);
                    if d < best.1 {
                        best = (i, d, j, t);
                    }
                }
            } else if let Some(s) = c.segs.first() {
                let d = s.start().dist(*pos);
                if d < best.1 {
                    best = (i, d, 0, 0.0);
                }
            }
        }
        let mut c = chains.swap_remove(best.0);
        if c.closed {
            c.segs = restart_loop(&Loop2 { segs: c.segs }, best.2, best.3);
        }
        c.segs = split_full_circles(c.segs);
        if let Some(e) = c.segs.last() {
            *pos = e.end();
        }
        out.push(c);
    }
    out
}

/// 2D adaptive clearing of `regions` (floors, islands as holes) at radial width of cut `ae` (the
/// operation's `optimal_load`, mm), every depth level in full. With a ramp angle, a set
/// `passes.helix_diameter` (the hole the entry cuts) is the helix used, refused when it doesn't
/// fit; without one the entry plunges and the helix diameter is not read.
pub fn adaptive<K: Regions>(
    kernel: &K,
    regions: &[Region2],
    cutter: Cutter,
    passes: &Passes,
    ae: f64,
    feeds: &Feeds,
    stop: Stop,
) -> Result<Vec<Move>, ToolpathError> {
    check_passes(passes)?;
    let helix = match (passes.ramp_angle, passes.helix_diameter) {
        (Some(_), Some(d)) => Some((d - 2.0 * cutter.radius) / 2.0),
        _ => None,
    };
    let pieces = plan(kernel, regions, cutter, passes.radial_stock_to_leave, ae, helix, stop)?;
    let levels = depth_levels(passes)?;
    let mut path = Path::new(*feeds);
    let mut z_above = passes.top;
    for (i, &z) in levels.iter().enumerate() {
        path.section(&format!("depth {}", i + 1), i + 1 == levels.len());
        for piece in &pieces {
            stop.check()?;
            // The helix comes down from the floor above, linked there inside the piece when the
            // tool is already at that height.
            let hs = piece.helix_start();
            let linked = match path.pos() {
                Some(q) if (q[2] - z_above).abs() <= TOL => link_inside(kernel, std::slice::from_ref(&piece.region), Vec2::new(q[0], q[1]), hs)?,
                _ => false,
            };
            if linked {
                path.line(v3(hs, z_above), feeds.cutting);
            } else {
                path.retract_and_enter(hs, z_above, passes.retract_height, passes.clearance_height);
            }
            descend_on_loop(&mut path, &piece.helix_loop(), z_above, z, passes, feeds);
            for front in &piece.fronts {
                for chain in &front.chains {
                    stop.check()?;
                    let Some(q) = chain.segs.first().map(|s| s.start()) else { continue };
                    let here = path.pos().map(|p| Vec2::new(p[0], p[1]));
                    let down = path.pos().is_some_and(|p| (p[2] - z).abs() <= TOL);
                    if let Some(h) = here
                        && down
                        && link_inside(kernel, &front.region, h, q)?
                    {
                        path.line(v3(q, z), feeds.cutting);
                        path.segs_at(&chain.segs, z);
                    } else if !chain.closed {
                        // An open chain starts on floor an earlier front cut at this level.
                        path.retract_and_enter(q, z, passes.retract_height, passes.clearance_height);
                        path.segs_at(&chain.segs, z);
                    } else {
                        path.retract_and_enter(q, z_above, passes.retract_height, passes.clearance_height);
                        descend_on_loop(&mut path, &chain.segs, z_above, z, passes, feeds);
                    }
                }
            }
        }
        z_above = z;
    }
    Ok(path.finish(passes.clearance_height))
}

/// From the loop's start at `z_from`, down to `z` (ramping round the loop at the ramp angle, or a
/// plunge without one), then the whole loop at `z`.
fn descend_on_loop(path: &mut Path, segs: &[Seg2], z_from: f64, z: f64, passes: &Passes, feeds: &Feeds) {
    match passes.ramp_angle {
        Some(angle) => {
            let rest = path.ramp_on_loop(segs, z_from, z, angle);
            path.segs_at(&rest, z);
        }
        None => {
            if let Some(p) = segs.first().map(|s| s.start()) {
                path.line(v3(p, z), feeds.plunge);
            }
            path.segs_at(segs, z);
        }
    }
}

/// The engagement of the tool at one point of a front.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sample {
    pub at: Vec2,
    /// Which front (0 = the first after the helix).
    pub front: usize,
    /// Engagement angle, radians (front half of the tool, so 0 to pi).
    pub angle: f64,
}

/// The exact engagement along every front of `piece`, sampled about every `spacing` mm, against
/// the uncut material at that moment: `floor` minus the cleared region before the front (the
/// previous front region grown by `r`) minus the tool's sweep so far along this front.
pub fn measure<K: Regions>(kernel: &K, floor: &[Region2], piece: &Piece, r: f64, spacing: f64, stop: Stop) -> Result<Vec<Sample>, ToolpathError> {
    if !(spacing.is_finite() && spacing > 0.0) {
        return Err(ToolpathError::Parameter { name: "sample spacing", value: spacing });
    }
    // The floor a hair beyond its walls: the tool never reaches past a wall, so this changes no
    // engagement, and no sweep along a wall then shares the wall's edge with the material (the
    // kernel refuses some booleans of edges that coincide to rounding).
    let floor = offset_regions_until(kernel, floor, WALL_MARGIN, stop)?;
    let mut prev = vec![disk(piece.centre, piece.helix)];
    let mut out = Vec::new();
    for (k, front) in piece.fronts.iter().enumerate() {
        let cleared = offset_regions_until(kernel, &prev, r, stop)?;
        let mut material = cut(kernel, &floor, &cleared)?;
        for chain in &front.chains {
            for s in &chain.segs {
                stop.check()?;
                let len = s.length();
                let n = (len / spacing).ceil().max(1.0) as usize;
                for j in 1..=n {
                    let t = j as f64 / n as f64;
                    // The sweep up to just behind the tool, so the circle ahead is in material.
                    let behind = t - (1e-3 / len.max(TOL)).min(t);
                    let here = if behind * len > 1e-4 { sweep_off(kernel, &material, &s.part(0.0, behind), r, stop)? } else { material.clone() };
                    let at = s.point_at(t);
                    let angle = engagement(kernel, &here, at, r, Some(s.derivative(t)))?;
                    out.push(Sample { at, front: k, angle });
                }
                material = sweep_off(kernel, &material, s, r, stop)?;
            }
        }
        prev = front.region.clone();
    }
    Ok(out)
}

/// How far past the walls [`measure`] takes the floor (mm).
const WALL_MARGIN: f64 = 1e-3;

/// `material` minus the tool's sweep along `s`.
fn sweep_off<K: Regions>(kernel: &K, material: &[Region2], s: &Seg2, r: f64, stop: Stop) -> Result<Vec<Region2>, ToolpathError> {
    cut(kernel, material, &band(kernel, s, r, stop)?)
}

fn band<K: Regions>(kernel: &K, s: &Seg2, r: f64, stop: Stop) -> Result<Vec<Region2>, ToolpathError> {
    union_all(kernel, segment_band(s, r)?, stop)
}

fn cut<K: Regions>(kernel: &K, a: &[Region2], b: &[Region2]) -> Result<Vec<Region2>, ToolpathError> {
    if a.is_empty() || b.is_empty() {
        return Ok(a.to_vec());
    }
    kernel.region_boolean(a, b, BoolOp::Cut, BOOLEAN_TOLERANCE).map_err(ToolpathError::kernel)
}

fn disk(c: Vec2, r: f64) -> Region2 {
    Region2 { outer: Loop2::circle(c, r), holes: Vec::new() }
}
