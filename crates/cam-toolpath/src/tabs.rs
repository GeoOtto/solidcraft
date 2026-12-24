//! Holding tabs on a 2D contour: at each depth below the tabs' top the tool rises over every
//! tab and comes back down past it, so a strip of material holds the part to the stock.
//!
//! A pass round a loop is a walk along its segments by distance `t`; its height is a
//! [`Profile`], piecewise linear in `t`, that may jump (straight up or down) at a knot. The tabs'
//! profile is the cutting depth everywhere except over each tab, where the tool centre stays at
//! the tabs' top over the tab's width plus the tool's diameter (so the uncut strip at the tool's
//! edge is the tab's width), and, with `ramp`, climbs to it and back at 45 degrees outside that.
//! An entry ramp's profile is joined to it by taking the higher of the two at every point.

use cad_values::{Seg2, Vec2};
use solidcraft_cam_model::{TabPlacement, Tabs, Vec3, Wcs};
use solidcraft_math::prelude::*;

use crate::build::{Path, v3};
use crate::geom2::{TOL, length};

/// Heights along a walk: knots `(t, height just before, height just after)`, `t` rising;
/// linear between knots, constant past the ends.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Profile {
    pub knots: Vec<(f64, f64, f64)>,
}

impl Profile {
    /// `z` from `0` to `len`.
    pub fn flat(z: f64, len: f64) -> Profile {
        Profile { knots: vec![(0.0, z, z), (len.max(0.0), z, z)] }
    }

    /// Straight lines through `points` (`(t, z)`, `t` rising), with no jumps.
    pub fn through(points: &[(f64, f64)]) -> Profile {
        Profile { knots: points.iter().map(|&(t, z)| (t, z, z)).collect() }
    }

    fn at(&self, t: f64, before: bool) -> f64 {
        let k = &self.knots;
        let Some(first) = k.first() else { return 0.0 };
        if t < first.0 - KNOT_TOL {
            return first.1;
        }
        for (i, &(tk, zl, zr)) in k.iter().enumerate() {
            if (t - tk).abs() <= KNOT_TOL {
                return if before { zl } else { zr };
            }
            if let Some(&(tn, zn, _)) = k.get(i + 1)
                && t < tn - KNOT_TOL
            {
                let f = if tn - tk > 0.0 { (t - tk) / (tn - tk) } else { 0.0 };
                return zr + (zn - zr) * f;
            }
        }
        k.last().map(|l| l.2).unwrap_or(first.2)
    }

    /// The stretch from `s0` to `s1` of the walk, as a walk of its own from 0.
    pub fn window(&self, s0: f64, s1: f64) -> Profile {
        let z0 = self.at(s0, false);
        let mut knots = vec![(0.0, z0, z0)];
        knots.extend(self.knots.iter().filter(|k| k.0 > s0 + KNOT_TOL && k.0 < s1 - KNOT_TOL).map(|&(t, zl, zr)| (t - s0, zl, zr)));
        let z1 = self.at(s1, true);
        knots.push(((s1 - s0).max(0.0), z1, z1));
        Profile { knots }
    }

    /// The height where the walk starts.
    pub fn start(&self) -> f64 {
        self.at(0.0, false)
    }

    /// The highest it stands anywhere from `s0` to `s1` of the walk.
    pub fn highest(&self, s0: f64, s1: f64) -> f64 {
        let w = self.window(s0, s1);
        // At its ends only the side inside the stretch counts, which `window` has kept.
        w.knots.iter().map(|k| k.1.max(k.2)).fold(f64::NEG_INFINITY, f64::max)
    }

    /// The higher of `self` and `other` at every `t` in `0..=len`.
    pub fn max(&self, other: &Profile, len: f64) -> Profile {
        let mut ts: Vec<f64> = self.knots.iter().chain(&other.knots).map(|k| k.0).filter(|&t| t > KNOT_TOL && t < len - KNOT_TOL).collect();
        ts.push(0.0);
        ts.push(len);
        ts.sort_by(f64::total_cmp);
        ts.dedup_by(|a, b| (*a - *b).abs() <= KNOT_TOL);
        let mut all = Vec::with_capacity(ts.len() * 2);
        for w in ts.windows(2) {
            all.push(w[0]);
            let d0 = self.at(w[0], false) - other.at(w[0], false);
            let d1 = self.at(w[1], true) - other.at(w[1], true);
            if d0 * d1 < 0.0 {
                all.push(w[0] + (w[1] - w[0]) * d0 / (d0 - d1));
            }
        }
        all.extend(ts.last());
        let knots = all.into_iter().map(|t| (t, self.at(t, true).max(other.at(t, true)), self.at(t, false).max(other.at(t, false)))).collect();
        Profile { knots }
    }
}

/// Knots closer than this along the walk (mm) are one.
const KNOT_TOL: f64 = 1e-9;

/// The tabs' profile for a walk of `len` round a loop of length `lap`: `z` but over each tab
/// (centres `centres` along the loop, the tool centre raised over `half` either side of each, up
/// to `top`), on every lap the walk makes. `None` when `z` is at or above `top`.
pub(crate) fn profile(centres: &[f64], lap: f64, len: f64, half: f64, z: f64, top: f64, ramp: bool) -> Option<Profile> {
    if z >= top - TOL || centres.is_empty() || lap <= TOL {
        return None;
    }
    let run = if ramp { top - z } else { 0.0 };
    let laps = (len / lap).ceil().max(1.0) as usize;
    let mut out = Profile::flat(z, len);
    for k in 0..=laps {
        for &c in centres {
            let m = c + k as f64 * lap;
            let (a, b) = (m - half, m + half);
            if b + run < -TOL || a - run > len + TOL {
                continue;
            }
            let tab = if ramp {
                Profile::through(&[(a - run, z), (a, top), (b, top), (b + run, z)])
            } else {
                Profile { knots: vec![(a, z, top), (b, top, z)] }
            };
            out = out.max(&tab, len);
        }
    }
    Some(out)
}

/// Distance along the closed chain `segs` of the point nearest `p`, and how far `p` is from it.
pub(crate) fn along(segs: &[Seg2], p: Vec2) -> (f64, f64) {
    let mut best = (0.0, f64::INFINITY);
    let mut done = 0.0;
    for s in segs {
        let t = s.closest_param(p);
        let d = s.point_at(t).dist(p);
        let l = s.length();
        if d < best.1 {
            best = (done + t * l, d);
        }
        done += l;
    }
    best
}

/// The point at distance `s` along the closed chain `segs` (wrapped round its length).
pub(crate) fn point_along(segs: &[Seg2], s: f64) -> Option<Vec2> {
    let total = length(segs);
    if total <= TOL {
        return segs.first().map(|s| s.start());
    }
    let mut s = s.rem_euclid(total);
    for seg in segs {
        let l = seg.length();
        if s <= l || l <= 0.0 {
            return Some(seg.point_at(if l > 0.0 { s / l } else { 0.0 }));
        }
        s -= l;
    }
    segs.last().map(|s| s.end())
}

/// Where the tabs sit on the loops a contour's last pass runs round (`edge`, each a closed chain
/// from where that pass starts it): evenly along each loop, the first half a gap from the
/// start (so none is where the tool comes in), or at the picked points.
pub(crate) fn places(tabs: &Tabs, edge: &[Vec<Seg2>]) -> Vec<Vec2> {
    match &tabs.placement {
        TabPlacement::Even { count } => {
            let n = (*count).max(1);
            edge.iter()
                .flat_map(|segs| {
                    let lap = length(segs);
                    (0..n).filter_map(move |k| point_along(segs, lap * (f64::from(k) + 0.5) / f64::from(n)))
                })
                .collect()
        }
        TabPlacement::At { points } => points.iter().map(|p| Vec2::new(p[0], p[1])).collect(),
    }
}

/// Which of `groups` (each a contour cut on its own) lies nearest `p`, the first on a tie.
pub(crate) fn nearest_group(groups: &[Vec<&[Seg2]>], p: Vec2) -> Option<usize> {
    let off = |g: &Vec<&[Seg2]>| g.iter().map(|c| along(c, p).1).fold(f64::INFINITY, f64::min);
    groups.iter().enumerate().map(|(i, g)| (i, off(g))).min_by(|a, b| a.1.total_cmp(&b.1)).map(|(i, _)| i)
}

/// The tabs each of `groups` carries when one operation cuts them one after another: evenly
/// spaced tabs stand on every one, a picked spot on the nearest alone. `None` for a group with
/// no tab.
pub(crate) fn share(tabs: &Tabs, groups: &[Vec<&[Seg2]>]) -> Vec<Option<Tabs>> {
    let TabPlacement::At { points } = &tabs.placement else { return vec![Some(tabs.clone()); groups.len()] };
    let nearest: Vec<Option<usize>> = points.iter().map(|p| nearest_group(groups, Vec2::new(p[0], p[1]))).collect();
    (0..groups.len())
        .map(|k| {
            let points: Vec<_> = points.iter().zip(&nearest).filter(|(_, n)| **n == Some(k)).map(|(p, _)| *p).collect();
            (!points.is_empty()).then(|| Tabs { placement: TabPlacement::At { points }, ..tabs.clone() })
        })
        .collect()
}

/// `tabs` with its picked spots (design coordinates, so they stay on the part when the zero
/// moves) taken into the operation's frame: the setup's WCS, then a 3+2 operation's work plane
/// (origin and X, Z axes in the WCS). Evenly spaced tabs need no frame.
pub(crate) fn in_op_frame(tabs: &Tabs, wcs: &Wcs, work_plane: Option<&(Vec3, Vec3, Vec3)>) -> Tabs {
    let TabPlacement::At { points } = &tabs.placement else { return tabs.clone() };
    let points = points.iter().map(|&p| point_in_op_frame(p, wcs, work_plane)).collect();
    Tabs { placement: TabPlacement::At { points }, ..tabs.clone() }
}

/// A point picked on the part (design coordinates, mm) in the operation's frame: through the
/// setup's WCS, then into the 3+2 work plane when there is one. Its x and y are the pick
/// projected along the tool axis onto the operation's plane.
pub(crate) fn point_in_op_frame(p: Vec3, wcs: &Wcs, work_plane: Option<&(Vec3, Vec3, Vec3)>) -> Vec3 {
    let dot = |a: Vec3, b: Vec3| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let sub = |a: Vec3, b: Vec3| [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
    let cross = |a: Vec3, b: Vec3| [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
    let into = |p: Vec3, o: Vec3, x: Vec3, z: Vec3| {
        let d = sub(p, o);
        [dot(d, x), dot(d, cross(z, x)), dot(d, z)]
    };
    let w = into(p, wcs.origin, wcs.x_axis, wcs.z_axis);
    match work_plane {
        Some(&(o, x, z)) => into(w, o, x, z),
        None => w,
    }
}

/// Follows the closed chain `segs` from its start for `prof`'s length (round again when longer
/// than the chain) at `prof`'s heights: climbing and level stretches at the cutting feed,
/// falling ones at the ramp feed (up to `helix`'s distance at its feed instead), straight drops at
/// the plunge feed.
pub(crate) fn follow(path: &mut Path, segs: &[Seg2], prof: &Profile, helix: Option<(f64, f64)>) {
    let lap = length(segs);
    let feeds = path.feeds();
    let Some(&(t_end, _, _)) = prof.knots.last() else { return };
    if lap <= TOL || segs.is_empty() {
        return;
    }
    let mut prev: Option<(f64, f64)> = None; // (t, height just after)
    for &(t, zl, zr) in &prof.knots {
        let t = t.clamp(0.0, t_end);
        if let Some((t0, z0)) = prev
            && t > t0 + KNOT_TOL
        {
            for (piece, a, b) in chain_between(segs, lap, t0, t) {
                let za = z0 + (zl - z0) * (a - t0) / (t - t0);
                let zb = z0 + (zl - z0) * (b - t0) / (t - t0);
                let down = helix.filter(|(to, _)| b <= to + KNOT_TOL).map_or(feeds.ramp, |(_, feed)| feed);
                let feed = if zb < za - TOL { down } else { feeds.cutting };
                path.seg(&piece, za, zb, feed);
            }
        } else if prev.is_none() {
            // The walk starts where the path stands: come to the first height there.
            if let Some(p) = point_along(segs, t) {
                let feed = if path.pos().is_some_and(|q| q[2] > zl + TOL) { feeds.plunge } else { feeds.cutting };
                path.line(v3(p, zl), feed);
            }
        }
        if (zr - zl).abs() > TOL
            && let Some(p) = point_along(segs, t)
        {
            path.line(v3(p, zr), if zr < zl { feeds.plunge } else { feeds.cutting });
        }
        prev = Some((t, zr));
    }
}

/// The pieces of the closed chain `segs` (length `lap`) from distance `t0` to `t1` along a walk
/// that goes round as often as needed, each with the walk distances at its ends.
fn chain_between(segs: &[Seg2], lap: f64, t0: f64, t1: f64) -> Vec<(Seg2, f64, f64)> {
    let mut out = Vec::new();
    let mut base = (t0 / lap).floor() * lap;
    let mut guard = 0usize;
    while base < t1 - KNOT_TOL && guard <= crate::MAX_LEVELS {
        let mut s = base;
        for seg in segs {
            let l = seg.length();
            let (a, b) = (s.max(t0), (s + l).min(t1));
            if b > a + KNOT_TOL && l > 0.0 {
                let (u0, u1) = ((a - s) / l, (b - s) / l);
                let piece = if u0 <= 1e-12 && u1 >= 1.0 - 1e-12 { *seg } else { seg.part(u0.max(0.0), u1.min(1.0)) };
                out.push((piece, a, b));
            }
            s += l;
        }
        base += lap;
        guard += 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_higher_of_two_profiles_meets_where_they_cross() {
        let ramp = Profile::through(&[(0.0, 5.0), (10.0, 0.0), (20.0, 0.0)]);
        let tab = Profile::through(&[(0.0, 0.0), (4.0, 0.0), (6.0, 2.0), (14.0, 2.0), (16.0, 0.0), (20.0, 0.0)]);
        let m = ramp.max(&tab, 20.0);
        // The ramp is 3 at t = 4 and falls 0.5 a mm; the tab climbs 1 a mm from 4: they meet at
        // 4 + 3 / 1.5 = 6 (height 2), then the tab's top runs to 14.
        assert!((m.at(6.0, true) - 2.0).abs() < 1e-9, "{m:?}");
        assert!((m.at(5.0, true) - 2.5).abs() < 1e-9);
        assert!((m.at(10.0, true) - 2.0).abs() < 1e-9);
        assert!((m.at(18.0, true)).abs() < 1e-9);
    }

    #[test]
    fn a_square_tab_jumps_up_and_down_and_overlapping_tabs_merge() {
        let p = profile(&[10.0, 12.0], 40.0, 40.0, 3.0, -5.0, -4.0, false).unwrap();
        assert_eq!(p.at(7.0, true), -5.0);
        assert_eq!(p.at(7.0, false), -4.0);
        assert_eq!(p.at(11.0, true), -4.0);
        assert_eq!(p.at(15.0, true), -4.0);
        assert_eq!(p.at(15.0, false), -5.0);
        assert!(profile(&[10.0], 40.0, 40.0, 3.0, -4.0, -4.0, false).is_none(), "at or above the tabs' top");
        // Ramped: 45 degrees outside the raised stretch.
        let r = profile(&[20.0], 40.0, 40.0, 3.0, -5.0, -4.0, true).unwrap();
        assert!((r.at(16.5, true) + 4.5).abs() < 1e-9 && r.at(15.5, true) == -5.0, "{r:?}");
    }
}
