//! A tool-centre chain cut where it enters a fixture's keep-out (cam-plan "Plan - Fixture
//! keep-out for 2.5D toolpaths", path following): split exactly where it meets each keep-out
//! loop, each piece kept or dropped by where its middle lies.

use cad_values::{Region2, Seg2, Vec2};
use solidcraft_kernel_api::regions::{RegionPlace, Regions};
use solidcraft_math::prelude::*;

use crate::adaptive::split_at_points;
use crate::geom2::{TOL, length, seg_meets_seg};
use crate::place::Places;
use crate::{Stop, ToolpathError};

/// The keep-out of every fixture at one depth (`K(z)` per fixture): where the tool centre must
/// not go.
pub(crate) type Fence = [(String, Vec<Region2>)];

/// A stretch of a chain: kept (`dropped` is `None`) or inside the keep-out of the named fixture.
#[derive(Clone, Debug)]
pub(crate) struct Run {
    pub segs: Vec<Seg2>,
    /// Where it starts along the chain it came from (mm).
    pub from: f64,
    pub dropped: Option<String>,
    /// Left out because the tool would touch no stock there ([`runs_in_stock`]).
    pub air: bool,
    /// Where the stretch the fixture stands by starts, when only part of it is this run (the
    /// rest is air): the same place on every pass, so it is named once.
    pub blocked_from: Option<Vec2>,
}

impl Run {
    /// Whether the stretch is cut.
    pub fn kept(&self) -> bool {
        self.dropped.is_none() && !self.air
    }

    pub fn len(&self) -> f64 {
        length(&self.segs)
    }
}

/// The fixture whose keep-out holds `p` (its inside; on the boundary counts as clear: that is
/// exactly the clearance off the fixture).
fn holder<K: Regions>(kernel: &K, keep: &[(String, Vec<Region2>)], p: Vec2) -> Result<Option<String>, ToolpathError> {
    for (name, regions) in keep {
        for r in regions {
            if crate::place::place_of(kernel, r, p)? == RegionPlace::Inside {
                return Ok(Some(name.clone()));
            }
        }
    }
    Ok(None)
}

/// `keep` laid out for asking [`holder`]'s question many times.
fn laid_out(keep: &Fence) -> Vec<(&String, Vec<Places<'_>>)> {
    keep.iter().map(|(name, regions)| (name, regions.iter().map(Places::new).collect())).collect()
}

/// [`holder`] of a keep-out laid out.
fn holder_in<K: Regions>(kernel: &K, keep: &[(&String, Vec<Places<'_>>)], p: Vec2) -> Result<Option<String>, ToolpathError> {
    for (name, regions) in keep {
        for r in regions {
            if r.place(kernel, p)? == RegionPlace::Inside {
                return Ok(Some((*name).clone()));
            }
        }
    }
    Ok(None)
}

/// `segs` (closed when `closed`) as runs in order, kept and dropped by `keep`. A closed chain's
/// runs are turned to start with a kept one (the last run then ends where the first starts);
/// `from` stays the distance along `segs`, so a turned run's `from` may be past where a later
/// one starts. Empty when `segs` is.
pub(crate) fn runs<K: Regions>(
    kernel: &K,
    segs: &[Seg2],
    closed: bool,
    keep: &[(String, Vec<Region2>)],
    stop: Stop,
) -> Result<Vec<Run>, ToolpathError> {
    let mut out: Vec<Run> = Vec::new();
    let mut at = 0.0;
    let places = laid_out(keep);
    for s in segs {
        stop.check()?;
        let mut points: Vec<Vec2> = Vec::new();
        for (_, regions) in keep {
            for r in regions {
                for lp in r.loops() {
                    for k in &lp.segs {
                        points.extend(seg_meets_seg(s, k));
                    }
                }
            }
        }
        for piece in split_at_points(s, &points) {
            let len = piece.length();
            let dropped = holder_in(kernel, &places, piece.mid())?;
            match out.last_mut() {
                Some(last) if last.dropped == dropped => last.segs.push(piece),
                _ => out.push(Run { segs: vec![piece], from: at, dropped, air: false, blocked_from: None }),
            }
            at += len;
        }
    }
    if closed && out.len() > 1 {
        // The last run and the first meet at the chain's start: one run if alike.
        if out.first().map(|r| &r.dropped) == out.last().map(|r| &r.dropped)
            && let Some(last) = out.pop()
            && let Some(first) = out.first_mut()
        {
            let mut segs = last.segs;
            segs.append(&mut first.segs);
            first.segs = segs;
            first.from = last.from;
        }
        if let Some(i) = out.iter().position(|r| r.dropped.is_none()) {
            out.rotate_left(i);
        }
    }
    Ok(out)
}

/// Where a chain among stock is cut ([`runs_in_stock`]).
#[derive(Clone, Copy)]
pub(crate) struct InStock<'a> {
    /// The tool centres that could touch stock (a superset): a stretch that meets none cuts air.
    pub touch: &'a [Region2],
    /// `touch` and a margin more: how far a stretch that does meet stock is cut past it.
    pub reach: &'a [Region2],
    /// The longest stretch of air fed across rather than lifted over.
    pub short: f64,
}

/// The chain `segs` (closed when `closed`) as [`runs`] splits it, and also where it cuts air ([`Run::air`]),
/// whether or not a fixture stands there: outside every region of `stock.reach`, and any stretch
/// inside them that meets none of `stock.touch` (it only passes near stock, as a pass going round
/// a square corner does). An air stretch no longer than `stock.short`, clear of every fixture, is
/// kept: feeding across it is quicker than lifting over it (at an open chain's ends there is
/// nothing to feed across to). A chain with nothing left out comes back as one run from its own
/// start.
pub(crate) fn runs_in_stock<K: Regions>(
    kernel: &K,
    segs: &[Seg2],
    closed: bool,
    keep: &Fence,
    stock: InStock,
    stop: Stop,
) -> Result<Vec<Run>, ToolpathError> {
    let InStock { touch, reach, short } = stock;
    struct Piece {
        seg: Seg2,
        from: f64,
        fixture: Option<String>,
        air: bool,
        touches: bool,
    }
    let within = |regions: &[Places<'_>], p: Vec2| -> Result<bool, ToolpathError> {
        for r in regions {
            if r.place(kernel, p)? != RegionPlace::Outside {
                return Ok(true);
            }
        }
        Ok(false)
    };
    let places = laid_out(keep);
    let [touch_in, reach_in] = [touch, reach].map(|of| of.iter().map(Places::new).collect::<Vec<_>>());
    let mut pieces: Vec<Piece> = Vec::new();
    let mut at = 0.0;
    for s in segs {
        stop.check()?;
        let mut points: Vec<Vec2> = Vec::new();
        for lp in keep.iter().flat_map(|(_, rs)| rs).chain(reach).chain(touch).flat_map(|r| r.loops()) {
            for k in &lp.segs {
                points.extend(seg_meets_seg(s, k));
            }
        }
        for seg in split_at_points(s, &points) {
            let mid = seg.mid();
            let touches = within(&touch_in, mid)?;
            let air = !touches && !within(&reach_in, mid)?;
            let len = seg.length();
            pieces.push(Piece { fixture: holder_in(kernel, &places, mid)?, seg, from: at, air, touches });
            at += len;
        }
    }
    // Start where stock gives way to air (or back), so no stretch is cut in two by a closed
    // chain's own start. An open one starts where it starts.
    let n = pieces.len();
    let change = |pieces: &[Piece]| if closed { (0..n).find(|&i| pieces[i].air != pieces[(i + n - 1) % n].air) } else { Some(0).filter(|_| n > 0) };
    let first = change(&pieces).unwrap_or(0);
    pieces.rotate_left(first);
    for group in pieces.chunk_by_mut(|a, b| a.air == b.air) {
        if !group.iter().any(|p| p.touches) {
            group.iter_mut().for_each(|p| p.air = true);
        }
    }
    if let Some(i) = change(&pieces) {
        pieces.rotate_left(i);
        let mut done = 0;
        for group in pieces.chunk_by_mut(|a, b| a.air == b.air) {
            let at_an_end = !closed && (done == 0 || done + group.len() == n);
            done += group.len();
            let len: f64 = group.iter().map(|p| p.seg.length()).sum();
            if group.iter().all(|p| p.air && p.fixture.is_none()) && len <= short && !at_an_end {
                group.iter_mut().for_each(|p| p.air = false);
            }
        }
    }
    if pieces.iter().all(|p| !p.air && p.fixture.is_none()) {
        return Ok(vec![Run { segs: segs.to_vec(), from: 0.0, dropped: None, air: false, blocked_from: None }]);
    }
    // Where the fixture stretch each piece is part of starts, round a loop.
    let starts: Vec<Option<Vec2>> = (0..n)
        .map(|i| {
            pieces[i].fixture.as_ref()?;
            let back = (0..if closed { n } else { i + 1 }).take_while(|k| pieces[(i + n - k) % n].fixture == pieces[i].fixture).last().unwrap_or(0);
            Some(pieces[(i + n - back) % n].seg.start())
        })
        .collect();
    let mut out: Vec<Run> = Vec::new();
    for (p, blocked_from) in pieces.into_iter().zip(starts) {
        let dropped = if p.air { None } else { p.fixture };
        match out.last_mut() {
            Some(last) if last.air == p.air && last.dropped == dropped => last.segs.push(p.seg),
            _ => out.push(Run { segs: vec![p.seg], from: p.from, dropped, air: p.air, blocked_from }),
        }
    }
    if !closed {
        return Ok(out);
    }
    // The last run and the first meet: one run if alike.
    if out.len() > 1
        && out.first().map(|r| (&r.dropped, r.air)) == out.last().map(|r| (&r.dropped, r.air))
        && let Some(mut last) = out.pop()
        && let Some(first) = out.first_mut()
    {
        last.segs.append(&mut first.segs);
        *first = last;
    }
    // The first stretch cut along the chain comes first.
    let first = out.iter().enumerate().filter(|(_, r)| r.kept()).min_by(|(_, a), (_, b)| a.from.total_cmp(&b.from)).map(|(i, _)| i);
    if let Some(i) = first {
        out.rotate_left(i);
    }
    Ok(out)
}

/// Whether every one of `segs` stays out of `keep`: it meets no keep-out loop (but at its own
/// ends, where it may touch) and its middle is outside.
pub(crate) fn clear_of<K: Regions>(kernel: &K, segs: &[Seg2], keep: &[(String, Vec<Region2>)], stop: Stop) -> Result<bool, ToolpathError> {
    for s in segs {
        stop.check()?;
        if holder(kernel, keep, s.mid())?.is_some() || holder(kernel, keep, s.start())?.is_some() || holder(kernel, keep, s.end())?.is_some() {
            return Ok(false);
        }
        for (_, regions) in keep {
            for r in regions {
                for lp in r.loops() {
                    for k in &lp.segs {
                        if seg_meets_seg(s, k).into_iter().any(|q| q.dist(s.start()) > TOL && q.dist(s.end()) > TOL) {
                            return Ok(false);
                        }
                    }
                }
            }
        }
    }
    Ok(true)
}

/// `segs` from distance `d` along it to its end.
pub(crate) fn from_distance(segs: &[Seg2], d: f64) -> Vec<Seg2> {
    let mut done = 0.0;
    let mut out = Vec::new();
    for s in segs {
        let len = s.length();
        if done + len <= d + TOL {
            done += len;
            continue;
        }
        if done >= d - TOL || len <= TOL {
            out.push(*s);
        } else {
            out.push(s.part((d - done) / len, 1.0));
        }
        done += len;
    }
    out
}

/// Cuts `segs` (a closed loop when `closed`) at `z` outside `fence`: each kept run entered straight down from
/// `retract` (the tool lifts straight up at its end, on the keep-out's edge), each dropped run
/// pushed to `blocked` as (fixture, length, start).
#[allow(clippy::too_many_arguments)]
pub(crate) fn cut_outside<K: Regions>(
    kernel: &K,
    path: &mut crate::build::Path,
    segs: &[Seg2],
    closed: bool,
    z: f64,
    retract: f64,
    clearance: f64,
    fence: &Fence,
    blocked: &mut Vec<(String, f64, Vec2)>,
    stop: Stop,
) -> Result<(), ToolpathError> {
    for r in runs(kernel, segs, closed, fence, stop)? {
        let Some(p) = r.segs.first().map(|s| s.start()) else { continue };
        match &r.dropped {
            Some(name) => blocked.push((name.clone(), r.len(), p)),
            None => {
                path.retract_and_enter(p, z, retract, clearance);
                path.segs_at(&r.segs, z);
            }
        }
    }
    Ok(())
}
