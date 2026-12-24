//! A tool-centre chain cut where it enters a fixture's keep-out (cam-plan "Plan - Fixture
//! keep-out for 2.5D toolpaths", path following): split exactly where it meets each keep-out
//! loop, each piece kept or dropped by where its middle lies.

use cad_values::{Region2, Seg2, Vec2};
use solidcraft_kernel_api::regions::{RegionPlace, Regions};
use solidcraft_math::prelude::*;

use crate::adaptive::split_at_points;
use crate::geom2::{TOL, length, seg_meets_seg};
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
}

impl Run {
    pub fn len(&self) -> f64 {
        length(&self.segs)
    }
}

/// The fixture whose keep-out holds `p` (its inside; on the boundary counts as clear: that is
/// exactly the clearance off the fixture).
fn holder<K: Regions>(kernel: &K, keep: &[(String, Vec<Region2>)], p: Vec2) -> Result<Option<String>, ToolpathError> {
    for (name, regions) in keep {
        for r in regions {
            if kernel.region_place(r, p).map_err(ToolpathError::kernel)? == RegionPlace::Inside {
                return Ok(Some(name.clone()));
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
            let dropped = holder(kernel, keep, piece.mid())?;
            match out.last_mut() {
                Some(last) if last.dropped == dropped => last.segs.push(piece),
                _ => out.push(Run { segs: vec![piece], from: at, dropped }),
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

/// Cuts the closed loop `segs` at `z` outside `fence`: each kept run entered straight down from
/// `retract` (the tool lifts straight up at its end, on the keep-out's edge), each dropped run
/// pushed to `blocked` as (fixture, length, start).
#[allow(clippy::too_many_arguments)]
pub(crate) fn cut_loop_outside<K: Regions>(
    kernel: &K,
    path: &mut crate::build::Path,
    segs: &[Seg2],
    z: f64,
    retract: f64,
    clearance: f64,
    fence: &Fence,
    blocked: &mut Vec<(String, f64, Vec2)>,
    stop: Stop,
) -> Result<(), ToolpathError> {
    for r in runs(kernel, segs, true, fence, stop)? {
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
