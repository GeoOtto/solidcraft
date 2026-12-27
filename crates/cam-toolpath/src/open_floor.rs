//! Floors with open sides. A picked floor beside a wall of the part, but running out to the
//! part's edge or over a lower floor, is cleared off those sides: read as closed walls, they
//! leave stock standing along the edge, and a floor narrower than the tool is not cut at all
//! (George's SurfCAM bar, 2026-12-22: a floor open on two sides was left whole).

use cad_values::{Loop2, Region2, Seg2, Vec2};
use solidcraft_kernel_api::BoolOp;
use solidcraft_kernel_api::regions::{RegionPlace, Regions};
use solidcraft_math::prelude::*;

use crate::adaptive::split_at_points;
use crate::error::ToolpathError;
use crate::face::Rect;
use crate::geom2::{TOL, seg_meets_seg, split_full_circles};
use crate::offset::offset_regions;

/// What a picked floor stands beside, for each of `Geometry::regions`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FloorSides {
    /// No wall of the part beside it (a top), or not read: the pick as it is.
    #[default]
    Outline,
    /// Walls all round.
    Closed,
    /// Walls beside it, and sides where the floor runs out: cleared off those.
    Open,
    /// As [`Self::Open`], with the bottom set below the floor on purpose: the part under the pick
    /// is cut away, so it is not in the tool's way.
    CutInto,
}

impl FloorSides {
    /// Whether the floor is cleared off sides it runs out on.
    pub fn run_off(self) -> bool {
        matches!(self, Self::Open | Self::CutInto)
    }
}

/// How far (mm) an area must pass a pick to count as run off it, and how far inside the pick the
/// part must stand to be in its way: past a wall's own reading error.
pub(crate) const CLEARLY: f64 = 0.05;

/// How far (mm) a strip starts inside the pick, so the two overlap rather than meet edge to edge.
const OVERLAP: f64 = 0.01;

/// What the open sides of picked floors run out over, and how far.
pub(crate) struct RunOff<'a> {
    /// The part above the floor (never smaller than it is): what must not be cut.
    pub standing: &'a [Region2],
    /// The whole part, seen from above.
    pub whole: &'a [Region2],
    /// The stock with room round it for the tool; `None` where it isn't known.
    pub within: Option<&'a [Region2]>,
    /// How far to run out over a lower floor: enough for the tool to leave the pick.
    pub over_part: f64,
    /// How far to run out where the part ends: past the stock's edge, measured from the part's own
    /// box. Farther where a side stands back from that box ([`way_out`]).
    pub past_part: f64,
    /// The stock's edges; `None` where they aren't known.
    pub stock: Option<crate::face::Rect>,
    /// The tool's radius: a lower ledge narrower than this counts as the part's end.
    pub radius: f64,
}

/// The areas to clear for `picked`, and whether any was run off its open sides. Each open side
/// is carried straight out ([`strips_of`]), so only what is beside the pick is added, never what
/// lies round the end of a wall; it is kept within the stock, and the part standing above the
/// floor is taken away. An open pick the part stands on is left as picked: its floor is not at
/// the operation's depth. One cut into on purpose stands on nothing: the part under it goes.
pub(crate) fn run_off<K: Regions>(kernel: &K, picked: &[Region2], sides: &[FloorSides], off: &RunOff) -> Result<(Vec<Region2>, bool), ToolpathError> {
    let boolean = |a: &[Region2], b: &[Region2], op: BoolOp| crate::remaining::combine(kernel, a, b, op);
    let mut out: Vec<Region2> = Vec::new();
    let mut ran_off = false;
    for (i, pick) in picked.iter().enumerate() {
        let mut area = vec![pick.clone()];
        let side = sides.get(i).copied().unwrap_or_default();
        if side.run_off() {
            let mut less = Vec::new();
            let into = side == FloorSides::CutInto && !off.standing.is_empty();
            if into {
                let left = boolean(off.standing, std::slice::from_ref(pick), BoolOp::Cut)?;
                // Not worth the toolpath: a part the kernel can't trim this way stays as read.
                less = without_strips(kernel, pick, &left).unwrap_or(left);
            }
            let off = &RunOff { standing: if into { &less } else { off.standing }, ..*off };
            let run = match straight_out(kernel, pick, off) {
                Ok(run) => run,
                Err(e) => Some(grown_out(kernel, pick, off).ok().flatten().ok_or(e)?),
            };
            if let Some(run) = run {
                area = run;
                ran_off = true;
            }
        }
        // Areas run off beside each other overlap; picks left as they are stay as they were.
        out = if ran_off && !out.is_empty() { boolean(&out, &area, BoolOp::Union)? } else { out.into_iter().chain(area).collect() };
    }
    Ok((out, ran_off))
}

/// How far (mm) apart corners of loosely read outlines may lie in X or Y and still be meant to line
/// up: twice what an edge may stand off its plane to be read there.
const LINES_UP: f64 = 2e-3;

/// `lists` of outlines and the `stock` rectangle with the corners between straight sides moved so
/// that those within [`LINES_UP`] of each other in X, or in Y, are at the very same one.
pub(crate) fn lined_up<const N: usize>(lists: [&[Region2]; N], stock: Option<Rect>) -> ([Vec<Region2>; N], Option<Rect>) {
    let corners = lists.iter().flat_map(|l| l.iter()).flat_map(|r| r.loops()).flat_map(|l| l.segs.iter().map(|s| s.start()));
    let of_stock = stock.iter().flat_map(|(a, b)| [Vec2::new(a[0], a[1]), Vec2::new(b[0], b[1])]);
    let (mut xs, mut ys): (Vec<f64>, Vec<f64>) = corners.chain(of_stock).map(|p| (p.x, p.y)).unzip();
    for all in [&mut xs, &mut ys] {
        all.sort_by(f64::total_cmp);
        // The first of each group stands for the rest.
        all.dedup_by(|b, a| *b - *a <= LINES_UP);
    }
    let at = |all: &[f64], v: f64| all.get(all.partition_point(|a| *a <= v).saturating_sub(1)).copied().unwrap_or(v);
    let moved = |lp: &Loop2| {
        let n = lp.segs.len();
        let line = |i: usize| matches!(lp.segs[i % n], Seg2::Line { .. });
        let corner = |i: usize, p: Vec2| if line(i) && line(i + n - 1) { Vec2::new(at(&xs, p.x), at(&ys, p.y)) } else { p };
        let side = |(i, s): (usize, &Seg2)| match s {
            Seg2::Line { a, b } => Some(Seg2::Line { a: corner(i, *a), b: corner(i + 1, *b) }).filter(|s| s.start() != s.end()),
            s => Some(s.clone()),
        };
        Loop2 { segs: lp.segs.iter().enumerate().filter_map(side).collect() }
    };
    let out = lists.map(|l| l.iter().map(|r| Region2 { outer: moved(&r.outer), holes: r.holes.iter().map(moved).collect() }).collect());
    (out, stock.map(|(a, b)| ([at(&xs, a[0]), at(&ys, a[1])], [at(&xs, b[0]), at(&ys, b[1])])))
}

/// `pick` carried straight out of its open sides; `None` where it stays as picked.
fn straight_out<K: Regions>(kernel: &K, pick: &Region2, off: &RunOff<'_>) -> Result<Option<Vec<Region2>>, ToolpathError> {
    let boolean = |a: &[Region2], b: &[Region2], op: BoolOp| crate::remaining::combine(kernel, a, b, op);
    let one = std::slice::from_ref(pick);
    let part = off.standing;
    let (plain_pick, rough) = plain(pick, off.radius);
    let mut inside = offset_regions(kernel, &[plain_pick], -(rough + CLEARLY))?;
    if inside.is_empty() && rough > 0.0 {
        inside = offset_regions(kernel, one, -CLEARLY)?;
    }
    let stands_on = !inside.is_empty() && !part.is_empty() && !boolean(&inside, part, BoolOp::Intersect)?.is_empty();
    if !inside.is_empty() && !stands_on {
        let ((near, far), outline) = strips_of(kernel, &pick.outer, off)?;
        let union = |strips: Vec<Region2>| -> Result<Vec<Region2>, ToolpathError> {
            let mut all: Vec<Region2> = Vec::new();
            for s in strips {
                all = if all.is_empty() { vec![s] } else { boolean(&all, &[s], BoolOp::Union)? };
            }
            Ok(all)
        };
        let (mut strips, mut far) = (union(near)?, union(far)?);
        for h in &pick.holes {
            let over = over_hole(kernel, h, off.over_part)?;
            strips = if strips.is_empty() { over } else { boolean(&strips, &over, BoolOp::Union)? };
        }
        if !far.is_empty() && !off.whole.is_empty() {
            let whole: Vec<Region2> = off.whole.iter().map(|r| plain(r, off.radius).0).collect();
            far = boolean(&far, &whole, BoolOp::Cut)?;
        }
        if !far.is_empty() {
            strips = if strips.is_empty() { far } else { boolean(&strips, &far, BoolOp::Union)? };
        }
        if let Some(within) = off.within
            && !strips.is_empty()
        {
            strips = boolean(&strips, within, BoolOp::Intersect)?;
        }
        if !part.is_empty() && !strips.is_empty() {
            strips = boolean(&strips, part, BoolOp::Cut)?;
        }
        // The strips reach well inside the pick along a plain outline's runs, so what of it lies
        // within the drawing of those is left to them: nothing past the pick comes in unchecked.
        let grown = match &outline {
            _ if strips.is_empty() => Vec::new(),
            None => boolean(one, &strips, BoolOp::Union)?,
            Some(plainer) => {
                let mut base = vec![Region2 { outer: plainer.outer.clone(), holes: pick.holes.clone() }];
                for e in &plainer.edge {
                    base = boolean(&base, std::slice::from_ref(e), BoolOp::Cut)?;
                }
                boolean(&base, &strips, BoolOp::Union)?
            }
        };
        let mut kept = Vec::new();
        for piece in grown {
            if !boolean(std::slice::from_ref(&piece), &inside, BoolOp::Intersect)?.is_empty() {
                kept.push(piece);
            }
        }
        let (outer, rough) = plain(&Region2 { outer: pick.outer.clone(), holes: Vec::new() }, off.radius);
        let past = offset_regions(kernel, &[outer], rough + CLEARLY)?;
        if !kept.is_empty() && !boolean(&kept, &past, BoolOp::Cut)?.is_empty() {
            return Ok(Some(kept));
        }
    }
    Ok(None)
}

/// `pick` grown all round past the stock in one step, for one the kernel can't carry straight out
/// of its sides. `None` where the part stands as near: growing goes round the end of a wall.
fn grown_out<K: Regions>(kernel: &K, pick: &Region2, off: &RunOff<'_>) -> Result<Option<Vec<Region2>>, ToolpathError> {
    let boolean = |a: &[Region2], b: &[Region2], op: BoolOp| crate::remaining::combine(kernel, a, b, op);
    let outer = Region2 { outer: pick.outer.clone(), holes: Vec::new() };
    let mut grown = offset_regions(kernel, &[outer], off.over_part.max(off.past_part))?;
    if !off.standing.is_empty() && !boolean(&grown, off.standing, BoolOp::Intersect)?.is_empty() {
        return Ok(None);
    }
    if let Some(within) = off.within {
        grown = boolean(&grown, within, BoolOp::Intersect)?;
    }
    Ok((!grown.is_empty()).then_some(grown))
}

/// The room out over the hole `h` of a pick, `reach` in from its edge all round: stock standing
/// over a hole or a lower floor there is cleared like that past an open side. What stands in it (a
/// boss) is taken away after.
fn over_hole<K: Regions>(kernel: &K, h: &Loop2, reach: f64) -> Result<Vec<Region2>, ToolpathError> {
    let hole = [counter_clockwise(h.clone())];
    let mut over = offset_regions(kernel, &hole, OVERLAP)?;
    let middle = offset_regions(kernel, &hole, -reach)?;
    if !middle.is_empty() {
        over = crate::remaining::combine(kernel, &over, &middle, BoolOp::Cut)?;
    }
    Ok(over)
}

/// What is just past a stretch of a pick's edge.
#[derive(Clone, Copy, PartialEq)]
enum Past {
    /// The part, standing above the floor: closed.
    Wall,
    /// A lower floor of the part.
    LowerFloor,
    /// No part.
    Nothing,
}

/// The strips straight out from the open stretches of the outline `outer`, square to it, and the
/// corners between two that meet at an outside corner: those over a lower floor or as wide as one
/// (`over_part`), and those out to the stock's edge where the part ends ([`way_out`]). Where runs
/// of small sides were made plain, the outline that way too.
fn strips_of<K: Regions>(kernel: &K, outer: &Loop2, off: &RunOff<'_>) -> Result<(Strips, Option<Plainer>), ToolpathError> {
    // Counter-clockwise, so outward is on the right.
    let outer = if outer.signed_area() < 0.0 { outer.reversed() } else { outer.clone() };
    let lies_in = |regions: &[Region2], q: Vec2| -> Result<bool, ToolpathError> {
        for r in regions {
            if crate::place::place_of(kernel, r, q)? != RegionPlace::Outside {
                return Ok(true);
            }
        }
        Ok(false)
    };
    let mut stretches: Vec<(Seg2, Past)> = Vec::new();
    for s in split_full_circles(outer.segs.clone()) {
        let mut points: Vec<Vec2> = Vec::new();
        for (regions, by) in [(off.standing, CLEARLY), (off.whole, off.radius)] {
            let Some(moved) = moved_out(&s, by) else { continue };
            for k in regions.iter().flat_map(|r| r.loops()).flat_map(|lp| &lp.segs) {
                points.extend(seg_meets_seg(&moved, k).into_iter().map(|q| s.point_at(s.closest_param(q))));
            }
        }
        let first = stretches.len();
        for piece in split_at_points(&s, &points) {
            let beside = |by: f64| moved_out(&piece, by).map(|m| m.mid());
            let past = match (beside(CLEARLY), beside(off.radius)) {
                (Some(q), _) if lies_in(off.standing, q)? => Past::Wall,
                (_, Some(q)) if !lies_in(off.whole, q)? => Past::Nothing,
                _ => Past::LowerFloor,
            };
            stretches.push((piece, past));
        }
        let of_side = stretches.split_off(first);
        stretches.extend(without_crumbs(of_side, &s));
    }
    let ways: Vec<f64> = stretches.iter().map(|(s, past)| if *past == Past::Nothing { way_out(s, off) } else { off.past_part }).collect();
    let (small, (mut near, mut far), plain) = small_sides(kernel, &stretches, &ways, off)?;
    for (i, (s, past)) in stretches.iter().enumerate() {
        if *past == Past::Wall {
            continue;
        }
        let after = (i + 1) % stretches.len();
        if !small[i] {
            near.extend(strip(s, off.over_part));
            if *past == Past::Nothing {
                far.extend(strip(s, ways[i]));
            }
        } else if small[after] {
            continue;
        }
        let way = ways[i].max(ways[after]);
        let Some((next, after)) = stretches.get(after).filter(|(_, p)| *p != Past::Wall) else { continue };
        near.extend(corner(s, next, off.over_part));
        if (*past, *after) == (Past::Nothing, Past::Nothing) {
            far.extend(corner(s, next, way));
        }
    }
    Ok(((near, far), plain))
}

/// The stretches `pieces` of the side `s`, each crumb of it (on a loosely fitted part, a wall or a
/// lower floor beside the side ends a hair short of it) taken for what the longest whole stretch
/// next to it is: no way out where that is a wall, and never what keeps two open sides from meeting
/// at their corner. A crumb of wall stays a wall.
fn without_crumbs(pieces: Vec<(Seg2, Past)>, s: &Seg2) -> Vec<(Seg2, Past)> {
    let is_crumb = |(piece, _): &(Seg2, Past)| piece.length() < CLEARLY && piece.length() < 0.5 * s.length();
    let mut out = Vec::with_capacity(pieces.len());
    for (i, piece) in pieces.iter().enumerate() {
        let mut past = piece.1;
        if past != Past::Wall && is_crumb(piece) {
            let before = pieces.iter().take(i).rev().find(|p| !is_crumb(p));
            let after = pieces.iter().skip(i + 1).find(|p| !is_crumb(p));
            if let Some(whole) = before.into_iter().chain(after).max_by(|a, b| a.0.length().total_cmp(&b.0.length())) {
                past = whole.1;
            }
        }
        out.push((piece.0, past));
    }
    out
}

/// How far out of the side `s`, past which the part ends, the stock's edge is, with the room past
/// it: a ledge that sticks out elsewhere makes the part's box say too little (Verify Vera on #850).
/// Never less than the box says; and that alone where the part stands again farther out.
fn way_out(s: &Seg2, off: &RunOff<'_>) -> f64 {
    let Some(([x0, y0], [x1, y1])) = off.stock else { return off.past_part };
    let corners = [Vec2::new(x0, y0), Vec2::new(x1, y0), Vec2::new(x1, y1), Vec2::new(x0, y1)];
    let mut way = off.past_part;
    for t in [0.02, 0.5, 0.98] {
        let from = s.point_at(t);
        let Some(out) = moved_out(s, off.radius).and_then(|m| (m.point_at(t) - from).normalized()) else { continue };
        let far = corners.iter().map(|c| (*c - from).dot(out)).fold(0.0, f64::max) + off.over_part;
        let ray = Seg2::Line { a: from + out * off.radius, b: from + out * far.max(2.0 * off.radius) };
        if off.whole.iter().flat_map(|r| r.loops()).flat_map(|lp| &lp.segs).any(|k| !seg_meets_seg(&ray, k).is_empty()) {
            return off.past_part;
        }
        way = way.max(far);
    }
    way
}

/// Strips over a lower floor or as wide as one, and those out to the stock's edge.
type Strips = (Vec<Region2>, Vec<Region2>);

/// What [`small_sides`] made of an outline: the outline with its runs of small sides plain, and
/// what lies within the plain drawing of those runs, so that without it nothing is past the pick.
struct Plainer {
    outer: Loop2,
    edge: Vec<Region2>,
}

/// Runs of at least this many sides, each shorter than the tool's radius, are run off as one.
const SMALL_SIDES: usize = 6;

/// How far off a run of small sides may be drawn, as a part of the tool's radius.
const ROUGH: f64 = 0.1;

/// The strips past an outline's runs of small sides (a curve from another CAD comes as hundreds),
/// which `stretches` they cover, and the outline with those runs made plain. One strip a side
/// would be hundreds of joins, which take long and which the kernel ends up refusing. So the
/// outline is grown in one step instead, and what lies past a run is cut out of that, square off
/// the run's two ends. `ways`: how far out each stretch goes where the part ends.
fn small_sides<K: Regions>(
    kernel: &K,
    stretches: &[(Seg2, Past)],
    ways: &[f64],
    off: &RunOff<'_>,
) -> Result<(Vec<bool>, Strips, Option<Plainer>), ToolpathError> {
    let n = stretches.len();
    let is_small = |i: usize| stretches[i].1 != Past::Wall && stretches[i].0.length() < off.radius;
    let (runs, _) = runs_of(n, is_small);
    let mut covered = vec![false; n];
    let mut strips = (Vec::new(), Vec::new());
    if runs.is_empty() {
        return Ok((covered, strips, None));
    }
    let boolean = |a: &[Region2], b: &[Region2], op: BoolOp| crate::remaining::combine(kernel, a, b, op);
    // The kernel's time goes with the number of sides, so the runs are first made plain, within
    // `rough`; that much more is grown, and that much more of the pick overlapped.
    let rough = ROUGH * off.radius;
    let sides: Vec<Seg2> = stretches.iter().map(|s| s.0).collect();
    let plain = [counter_clockwise(plainer(&sides, &runs, rough))];
    let core = offset_regions(kernel, &plain, -(rough + CLEARLY))?;
    let grown = |reach: f64| -> Result<Vec<Region2>, ToolpathError> { boolean(&offset_regions(kernel, &plain, reach + rough)?, &core, BoolOp::Cut) };
    let near = grown(off.over_part)?;
    let edge = boolean(&offset_regions(kernel, &plain, rough + CLEARLY)?, &offset_regions(kernel, &plain, -(rough + 0.5 * CLEARLY))?, BoolOp::Cut)?;
    let mut far: Option<(f64, Vec<Region2>)> = None;
    let mut edges = Vec::new();
    for (first, count) in runs {
        let beside = |ring: &[Region2], reach: f64, (first, count): (usize, usize)| -> Result<Vec<Region2>, ToolpathError> {
            let side = |k: usize| &stretches[(first + k) % n];
            let mut left = ring.to_vec();
            // Where the outline turns in, the way square off an end can cross the run again.
            let mut across = false;
            let mut chords: Vec<Seg2> = Vec::new();
            if count < n {
                let run: Vec<Seg2> = (0..count).map(|k| side(k).0).collect();
                chords = plain_run(&run, false, rough);
                let back: Vec<Seg2> = run.iter().rev().map(|s| s.reversed()).collect();
                let wall = |i: usize| stretches[i % n].1 == Past::Wall;
                let (before, after) = ((first + n - 1) % n, (first + count) % n);
                let ends = [
                    (end_of(&run, off.radius, wall(before)), wall(before), stretches[before].0.end_tangent() * -1.0, 1.0),
                    (end_of(&back, off.radius, wall(after)), wall(after), stretches[after].0.start_tangent(), -1.0),
                ];
                for (end, wall, beyond, turn) in ends {
                    let Some((at, along)) = end else { continue };
                    let to = at + along.perp() * (-2.0 * turn * reach);
                    let off_end = Seg2::Line { a: at + (to - at) * (rough / reach.max(rough)), b: to };
                    across |= chords.iter().any(|c| !seg_meets_seg(&off_end, c).is_empty());
                    // From well inside the core, halfway between the run and the side beyond it.
                    let angle = (turn * along.cross(beyond)).det_atan2(along.dot(beyond)).rem_euclid(std::f64::consts::TAU);
                    let (sin, cos) = ((0.5 * angle).det_sin(), (0.5 * angle).det_cos());
                    let from = at + (along * cos + along.perp() * (turn * sin)) * (2.0 * (rough + 2.0 * CLEARLY) / sin.max(0.1));
                    // Right at a wall, or a hair over the strip of an open side.
                    let (a, b) = (along * if wall { 0.0 } else { -OVERLAP }, along * -CLEARLY);
                    let knife = Loop2::polygon(&[from + a, at + a, to + a, to + b, at + b, from + b]);
                    left = boolean(&left, &[counter_clockwise(knife)], BoolOp::Cut)?;
                }
            }
            let mut kept = Vec::new();
            for piece in left {
                for k in 0..count {
                    let Some(q) = moved_out(&side(k).0, 2.0 * CLEARLY).map(|m| m.mid()) else { continue };
                    if crate::place::place_of(kernel, &piece, q)? != RegionPlace::Outside {
                        kept.push(piece);
                        break;
                    }
                }
            }
            // Then what is cut away past it is carried straight out of the sides between.
            if across && chords.len() > 2 {
                kept.extend(chords[1..chords.len() - 1].iter().filter_map(|c| strip(c, reach)));
            }
            Ok(kept)
        };
        strips.0.extend(beside(&near, off.over_part, (first, count))?);
        edges.extend(beside(&edge, rough + CLEARLY, (first, count))?);
        for run in past_the_part(stretches, (first, count)) {
            let way = (0..run.1).map(|k| ways[(run.0 + k) % n]).fold(off.past_part, f64::max);
            if far.as_ref().is_none_or(|(w, _)| *w != way) {
                far = Some((way, grown(way)?));
            }
            strips.1.extend(beside(far.as_ref().map(|f| f.1.as_slice()).unwrap_or_default(), way, run)?);
        }
        (0..count).for_each(|k| covered[(first + k) % n] = true);
    }
    let [plain] = plain;
    Ok((covered, strips, Some(Plainer { outer: plain.outer, edge: edges })))
}

/// The parts of a run (its first side and how many) past which the part ends. A change that lasts
/// fewer than [`SMALL_SIDES`] sides is a ripple, and goes with what is before it.
fn past_the_part(stretches: &[(Seg2, Past)], (first, count): (usize, usize)) -> Vec<(usize, usize)> {
    let n = stretches.len();
    let ends = |k: usize| stretches[(first + k) % n].1 == Past::Nothing;
    let mut parts: Vec<(usize, usize, bool)> = Vec::new();
    let mut k = 0;
    while k < count {
        let same = (k..count).take_while(|&j| ends(j) == ends(k)).count();
        match parts.last_mut() {
            Some(last) if same < SMALL_SIDES || last.2 == ends(k) => last.1 += same,
            // One that starts with a ripple goes with what follows.
            Some(last) if last.1 < SMALL_SIDES => (last.1, last.2) = (last.1 + same, ends(k)),
            _ => parts.push((k, same, ends(k))),
        }
        k += same;
    }
    parts.into_iter().filter(|p| p.2).map(|p| ((first + p.0) % n, p.1)).collect()
}

/// The runs of at least [`SMALL_SIDES`] small sides of an outline of `n`, each as its first side
/// and how many it has, and whether one goes all the way round.
fn runs_of(n: usize, is_small: impl Fn(usize) -> bool) -> (Vec<(usize, usize)>, bool) {
    let Some(end) = (0..n).find(|&i| !is_small(i)) else { return if n < SMALL_SIDES { (Vec::new(), false) } else { (vec![(0, n)], true) } };
    let (mut runs, mut count) = (Vec::new(), 0);
    for i in end + 1..=end + n {
        if is_small(i % n) {
            count += 1;
            continue;
        }
        if count >= SMALL_SIDES {
            runs.push(((i - count) % n, count));
        }
        count = 0;
    }
    (runs, false)
}

/// The outline of `sides`, each of `runs` drawn with as few straight sides as stay within `rough`
/// of it.
fn plainer(sides: &[Seg2], runs: &[(usize, usize)], rough: f64) -> Loop2 {
    let n = sides.len();
    let start = runs.first().map_or(0, |r| r.0);
    let side = |i: usize| &sides[(start + i) % n];
    let mut segs = Vec::new();
    let mut i = 0;
    while i < n {
        let Some(&(_, count)) = runs.iter().find(|r| r.0 == (start + i) % n) else {
            segs.push(*side(i));
            i += 1;
            continue;
        };
        let run: Vec<Seg2> = (i..i + count).map(|k| *side(k)).collect();
        segs.extend(plain_run(&run, count == n, rough));
        i += count;
    }
    Loop2 { segs }
}

/// The joined sides `run` as few straight ones, within `rough`; `round` when it ends where it starts.
fn plain_run(run: &[Seg2], round: bool, rough: f64) -> Vec<Seg2> {
    let Some(end) = run.last().map(|s| s.end()) else { return Vec::new() };
    let mut pts: Vec<Vec2> = run.iter().flat_map(|s| [s.start(), s.mid()]).collect();
    pts.push(end);
    // The farthest point from a straight side splits it, until none is farther than `rough`.
    // One that goes all the way round starts as two halves.
    let last = pts.len() - 1;
    let (mut kept, mut todo) = (vec![0], if round { vec![(last / 2, last), (0, last / 2)] } else { vec![(0, last)] });
    while let Some((a, b)) = todo.pop() {
        let line = Seg2::Line { a: pts[a], b: pts[b] };
        let away = |k: usize| line.point_at(line.closest_param(pts[k])).dist(pts[k]);
        match (a + 1..b).map(|k| (k, away(k))).max_by(|x, y| x.1.total_cmp(&y.1)) {
            Some((k, d)) if d > rough => todo.extend([(k, b), (a, k)]),
            _ => kept.push(b),
        }
    }
    kept.windows(2).map(|w| Seg2::Line { a: pts[w[0]], b: pts[w[1]] }).collect()
}

/// `region` with its runs of sides shorter than `radius` made plain, and how far that may be off.
/// For what needs no exact edge: the kernel's time goes with the number of sides.
fn plain(region: &Region2, radius: f64) -> (Region2, f64) {
    let mut off = 0.0;
    let mut one = |l: &Loop2| {
        let (runs, _) = runs_of(l.segs.len(), |i| l.segs[i].length() < radius);
        if runs.is_empty() {
            return l.clone();
        }
        off = ROUGH * radius;
        plainer(&l.segs, &runs, off)
    };
    let plain = Region2 { outer: one(&region.outer), holes: region.holes.iter().map(&mut one).collect() };
    (plain, off)
}

/// Where `run` starts and which way it goes there. Beside a wall a ripple in the first sides
/// doesn't count: when they turn away from where the run goes over its first `over`, that is the
/// way it goes.
fn end_of(run: &[Seg2], over: f64, wall: bool) -> Option<(Vec2, Vec2)> {
    let first = run.first()?;
    let (at, along) = (first.start(), first.start_tangent().normalized()?);
    let far = run.iter().map(|s| s.end()).find(|p| p.dist(at) >= over).or_else(|| run.last().map(|s| s.end()))?;
    let ahead = (far - at).normalized().unwrap_or(along);
    Some((at, if wall && ahead.dot(along) < 0.94 { ahead } else { along }))
}

/// `s` moved `by` to its right; an arc turning right keeps at least half its radius. `None` for a
/// shape with no direction.
fn moved_out(s: &Seg2, by: f64) -> Option<Seg2> {
    match *s {
        Seg2::Line { a, b } => {
            let n = (b - a).normalized()?.perp() * -by;
            Some(Seg2::Line { a: a + n, b: b + n })
        }
        Seg2::Arc { center, radius, start, sweep } => {
            let radius = if sweep > 0.0 { radius + by } else { (radius - by).max(0.5 * radius) };
            Some(Seg2::Arc { center, radius, start, sweep })
        }
        _ => None,
    }
}

/// The area from `s` out to `reach` on its right, starting a hair on its left. An arc turning
/// right closes in on its own center and stops short of it.
fn strip(s: &Seg2, reach: f64) -> Option<Region2> {
    let (near, far) = match *s {
        Seg2::Line { .. } => (moved_out(s, -OVERLAP)?, moved_out(s, reach)?),
        Seg2::Arc { center, radius, start, sweep } => {
            let at = |radius: f64| Seg2::Arc { center, radius, start, sweep };
            match sweep > 0.0 {
                true => (at((radius - OVERLAP).max(0.5 * radius)), at(radius + reach)),
                false => (at(radius + OVERLAP), at((radius - reach).max(OVERLAP.min(0.5 * radius)))),
            }
        }
        _ => return None,
    };
    if s.length() <= TOL {
        return None;
    }
    let back = far.reversed();
    let segs = vec![near, Seg2::Line { a: near.end(), b: back.start() }, back, Seg2::Line { a: back.end(), b: near.start() }];
    Some(counter_clockwise(Loop2 { segs }))
}

/// The corner between the strips of `s` and of `next` after it, `reach` out, where the outline
/// turns left there: squared off up to a right angle, cut across past one.
fn corner(s: &Seg2, next: &Seg2, reach: f64) -> Option<Region2> {
    let p = next.start();
    let (d, e) = (s.end_tangent().normalized()?, next.start_tangent().normalized()?);
    let turn = d.cross(e).atan2(d.dot(e));
    if turn <= 1e-3 {
        return None;
    }
    let (n, m) = (d.perp() * -reach, e.perp() * -reach);
    // Starts a hair inside both strips.
    let back = (n + m).normalized().map_or(Vec2::new(0.0, 0.0), |u| u * -OVERLAP);
    let mut pts = vec![p + back, p + n - d * OVERLAP];
    let square = (0.5 * turn).tan();
    if square < 1.0 + 1e-6 {
        pts.push(p + n + d * (reach * square));
    } else {
        pts.extend([p + n + d * reach, p + m - e * reach]);
    }
    pts.push(p + m + e * OVERLAP);
    Some(counter_clockwise(Loop2::polygon(&pts)))
}

fn counter_clockwise(outer: Loop2) -> Region2 {
    Region2 { outer: if outer.signed_area() < 0.0 { outer.reversed() } else { outer }, holes: Vec::new() }
}

/// `part` (what is left of it beside `pick`) less the strips thinner than [`CLEARLY`] along the
/// pick's own edge. The part is read never smaller than it is, so past a round or slanted open
/// edge a hair of it can stand beyond the pick, and that is no wall. Only what lies within
/// `CLEARLY` of the pick goes.
fn without_strips<K: Regions>(kernel: &K, pick: &Region2, part: &[Region2]) -> Result<Vec<Region2>, ToolpathError> {
    let boolean = |a: &[Region2], b: &[Region2], op: BoolOp| crate::remaining::combine(kernel, a, b, op);
    // Only the band of the part along the pick is looked at, so a big part costs nothing.
    let band = boolean(part, &offset_regions(kernel, std::slice::from_ref(pick), 4.0 * CLEARLY)?, BoolOp::Intersect)?;
    if band.is_empty() {
        return Ok(part.to_vec());
    }
    // What a disc `CLEARLY` across fits into stands; it is given back a little past its size, so a
    // wall keeps its square corners.
    let walls = offset_regions(kernel, &offset_regions(kernel, &band, -0.5 * CLEARLY)?, 0.75 * CLEARLY)?;
    let thin = if walls.is_empty() { band } else { boolean(&band, &walls, BoolOp::Cut)? };
    if thin.is_empty() {
        return Ok(part.to_vec());
    }
    // Side by side with one edge of the pick at a time: past a wall's end that is not over the wall
    // itself, and the tip of its sharp corner, which the disc doesn't fit into either, is short.
    let mut part = part.to_vec();
    // A circle all the way round is one edge: it goes as its two halves.
    for along in split_full_circles(pick.outer.segs.clone()).iter().filter_map(just_outside) {
        for strip in boolean(&thin, std::slice::from_ref(&along), BoolOp::Intersect)? {
            let points = || strip.outer.segs.iter().map(|s| s.start());
            if points().any(|a| points().any(|b| (a.x - b.x).det_hypot(a.y - b.y) > 4.0 * CLEARLY)) {
                part = boolean(&part, &[strip], BoolOp::Cut)?;
            }
        }
    }
    Ok(part)
}

/// The area up to [`CLEARLY`] outside `side`, a line or an arc of an outline that goes
/// counter-clockwise, square off its two ends.
fn just_outside(side: &Seg2) -> Option<Region2> {
    let segs = match *side {
        Seg2::Line { a, b } => {
            let (x, y) = (b.x - a.x, b.y - a.y);
            let k = CLEARLY / x.det_hypot(y);
            if !k.is_finite() {
                return None;
            }
            let off = |p: Vec2| Vec2::new(p.x + y * k, p.y - x * k);
            Loop2::polygon(&[a, off(a), off(b), b]).segs
        }
        Seg2::Arc { center, radius, start, sweep } => {
            // Out is away from the center where the outline bulges, toward it where it is hollow.
            let far = Seg2::Arc { center, radius: if sweep > 0.0 { radius + CLEARLY } else { radius - CLEARLY }, start, sweep };
            if radius <= 2.0 * CLEARLY || sweep.abs() >= std::f64::consts::TAU - 1e-6 {
                return None;
            }
            let back = Seg2::Arc { center, radius, start: start + sweep, sweep: -sweep };
            vec![Seg2::Line { a: side.start(), b: far.start() }, far, Seg2::Line { a: far.end(), b: side.end() }, back]
        }
        _ => return None,
    };
    Some(Region2 { outer: Loop2 { segs }, holes: Vec::new() })
}

/// How far the stock `outline` stands past the part's own box, on the side where it stands
/// farthest: what a floor at the part's edge is grown by to reach the stock's.
pub(crate) fn stock_past(outline: crate::face::Rect, part: &[Region2]) -> f64 {
    let points = || part.iter().flat_map(|r| r.outer.segs.iter()).map(|s| s.start());
    let edge = |of: fn(Vec2) -> f64, pick: fn(f64, f64) -> f64| points().map(of).reduce(pick);
    let ([x0, y0], [x1, y1]) = outline;
    let (Some(a), Some(b), Some(c), Some(d)) = (edge(|p| p.x, f64::min), edge(|p| p.y, f64::min), edge(|p| p.x, f64::max), edge(|p| p.y, f64::max))
    else {
        return 0.0;
    };
    [a - x0, b - y0, x1 - c, y1 - d].into_iter().fold(0.0, f64::max)
}
