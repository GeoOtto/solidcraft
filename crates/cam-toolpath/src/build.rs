//! The move list a strategy writes: rapids, feeds, arcs and sections at Z levels, with the
//! linking every strategy shares (retract, rapid over, feed down).

use cad_geom::det::DetMath;
use cad_values::{Seg2, Vec2};
use solidcraft_cam_model::{Move, MoveKind, MoveRole, Vec3};
use solidcraft_math::prelude::*;

use crate::Feeds;
use crate::geom2::TOL;

const AXIS: Vec3 = [0.0, 0.0, 1.0];

pub(crate) struct Path {
    pub moves: Vec<Move>,
    pos: Option<Vec3>,
    feeds: Feeds,
    /// A section named before the first move, written just after it, so every toolpath starts
    /// with a rapid (the post's approach goes to the first move's point).
    pending: Option<(String, bool)>,
    /// What the feed moves written now are for ([`Path::tagged`]); `Auto` lets [`Path::seg`]
    /// tag a level move a cut and a sloped one a ramp, and leaves a straight line to the reader.
    role: MoveRole,
}

/// How far above a floor already cut the plunge feed starts, mm (.1 in): the way down to there is
/// through air.
pub const LANDING: f64 = 2.54;

/// The feed of a helix falling at `angle` that cuts all the way round: the cutting feed, held so
/// that the tool never goes straight down faster than the plunge feed, and never under the ramp's.
pub(crate) fn helix_feed(feeds: &Feeds, angle: f64) -> f64 {
    let down = feeds.plunge / angle.det_sin().max(f64::MIN_POSITIVE);
    feeds.cutting.min(down).max(feeds.ramp)
}

impl Path {
    pub fn new(feeds: Feeds) -> Path {
        Path { moves: Vec::new(), pos: None, feeds, pending: None, role: MoveRole::Auto }
    }

    pub fn pos(&self) -> Option<Vec3> {
        self.pos
    }

    pub fn plunge_feed(&self) -> f64 {
        self.feeds.plunge
    }

    pub fn feeds(&self) -> Feeds {
        self.feeds
    }

    /// Runs `write` with every feed move it writes tagged `role` (George 2026-12-11: every kind
    /// of move its own color), then goes back to the tag before.
    pub fn tagged<R>(&mut self, role: MoveRole, write: impl FnOnce(&mut Path) -> R) -> R {
        let before = std::mem::replace(&mut self.role, role);
        let out = write(self);
        self.role = before;
        out
    }

    pub fn section(&mut self, name: &str, finishing: bool) {
        let Some(to) = self.pos else {
            self.pending = Some((name.to_owned(), finishing));
            return;
        };
        self.moves.push(Move { role: MoveRole::Auto, kind: MoveKind::Section { name: name.to_owned(), finishing }, to, axis: AXIS, feed: 0.0 });
    }

    /// A cutter compensation marker at the current point (`None` turns it off); the next move
    /// must be the straight lead-in or lead-out.
    pub fn compensation(&mut self, side: Option<solidcraft_cam_model::CompSide>) {
        let to = self.pos.unwrap_or([0.0; 3]);
        self.moves.push(Move { role: MoveRole::Auto, kind: MoveKind::Compensation { side }, to, axis: AXIS, feed: 0.0 });
    }

    pub fn rapid(&mut self, to: Vec3) {
        if self.pos.is_some_and(|p| same(p, to)) {
            return;
        }
        self.moves.push(Move { role: MoveRole::Auto, kind: MoveKind::Rapid, to, axis: AXIS, feed: 0.0 });
        self.pos = Some(to);
        if let Some((name, finishing)) = self.pending.take() {
            self.section(&name, finishing);
        }
    }

    /// Forgets every move after the first `mark`.
    pub fn back_to(&mut self, mark: usize) {
        self.moves.truncate(mark);
        self.pos = self.moves.last().map(|m| m.to);
    }

    pub fn line(&mut self, to: Vec3, feed: f64) {
        let role = self.role;
        self.line_as(to, feed, role);
    }

    fn line_as(&mut self, to: Vec3, feed: f64, role: MoveRole) {
        if self.pos.is_some_and(|p| same(p, to)) {
            return;
        }
        self.moves.push(Move { role, kind: MoveKind::Linear, to, axis: AXIS, feed });
        self.pos = Some(to);
    }

    /// One line or arc of the plane at heights `z0` (its start) to `z1` (its end): a helix when
    /// they differ.
    pub fn seg(&mut self, s: &Seg2, z0: f64, z1: f64, feed: f64) {
        let role = match self.role {
            MoveRole::Auto if (z0 - z1).abs() > TOL => MoveRole::Ramp,
            MoveRole::Auto => MoveRole::Cut,
            r => r,
        };
        match *s {
            Seg2::Arc { center, radius, sweep, .. }
                if radius * sweep.abs() >= crate::MIN_ARC_CHORD && s.start().dist(s.end()) >= crate::MIN_ARC_CHORD =>
            {
                let e = s.end();
                let to = [e.x, e.y, z1];
                self.moves.push(Move {
                    role,
                    kind: MoveKind::Arc { center: [center.x, center.y, z0], normal: AXIS, ccw: sweep > 0.0 },
                    to,
                    axis: AXIS,
                    feed,
                });
                self.pos = Some(to);
            }
            _ => {
                let e = s.end();
                self.line_as([e.x, e.y, z1], feed, role);
            }
        }
    }

    /// The quarter turn, standing upright along X, down onto a pass that starts at `at` or
    /// (`down` false) up off one that ends there. `out` is which way is away from the pass along
    /// X (1 or -1): the arc's other end is `radius` that way and `radius` up.
    pub fn upright_arc(&mut self, at: Vec3, out: f64, radius: f64, down: bool, feed: f64) {
        let (to, role) = if down { (at, MoveRole::LeadIn) } else { ([at[0] + out * radius, at[1], at[2] + radius], MoveRole::LeadOut) };
        let kind = MoveKind::Arc { center: [at[0], at[1], at[2] + radius], normal: [0.0, 1.0, 0.0], ccw: (out > 0.0) == down };
        self.moves.push(Move { role, kind, to, axis: AXIS, feed });
        self.pos = Some(to);
    }

    /// Cuts `segs` at `z`.
    pub fn segs_at(&mut self, segs: &[Seg2], z: f64) {
        let f = self.feeds.cutting;
        for s in segs {
            self.seg(s, z, z, f);
        }
    }

    /// Cuts `segs` at `z`, at the cutting feed times the factor of each stretch in `slow`
    /// (`(from, to, factor)` in mm along `segs`, sorted and apart; the cutting feed elsewhere).
    pub fn segs_at_slowed(&mut self, segs: &[Seg2], z: f64, slow: &[(f64, f64, f64)]) {
        if slow.is_empty() {
            self.segs_at(segs, z);
            return;
        }
        let f = self.feeds.cutting;
        let mut along = 0.0;
        // The stretches not yet passed: a long pass has thousands of them, and of segments.
        let mut ahead = slow;
        for s in segs {
            let len = s.length();
            while let [(_, b, _), rest @ ..] = ahead
                && *b <= along
            {
                ahead = rest;
            }
            // The cuts inside this segment, as parameters, with the factor after each.
            let mut marks: Vec<(f64, f64)> = vec![(0.0, factor_at(ahead, along + 0.5 * len.min(TOL)))];
            for (i, &(a, b, k)) in ahead.iter().enumerate().take_while(|(_, s)| s.0 < along + len) {
                for (x, after) in [(a, k), (b, factor_at(ahead.get(i..).unwrap_or(&[]), b + TOL))] {
                    let t = (x - along) / len.max(TOL);
                    if t > 1e-9 && t < 1.0 - 1e-9 && (x - along) > TOL && (along + len - x) > TOL {
                        marks.push((t, after));
                    }
                }
            }
            marks.sort_by(|p, q| p.0.total_cmp(&q.0));
            if marks.len() == 1 {
                self.seg(s, z, z, f * marks[0].1);
            } else {
                for (i, &(t0, k)) in marks.iter().enumerate() {
                    let t1 = marks.get(i + 1).map_or(1.0, |m| m.0);
                    if t1 - t0 <= 1e-12 {
                        continue;
                    }
                    self.seg(&s.part(t0, t1), z, z, f * k);
                }
            }
            along += len;
        }
    }

    /// Lifts to `retract`, rapids over `p` and feeds down to `z` (plunge feed): the safe link.
    pub fn retract_and_enter(&mut self, p: Vec2, z: f64, retract: f64, clearance: f64) {
        match self.pos {
            None => {
                self.rapid([p.x, p.y, clearance]);
                self.rapid([p.x, p.y, retract]);
            }
            Some(q) => {
                let up = retract.max(q[2]);
                self.rapid([q[0], q[1], up]);
                self.rapid([p.x, p.y, up]);
                self.rapid([p.x, p.y, retract]);
            }
        }
        self.down_from(p, retract, z);
    }

    /// Straight down over `p` from `from` to `z`: at rapid to the feed plane when it lies between
    /// them, then at the plunge feed.
    pub fn down_from(&mut self, p: Vec2, from: f64, z: f64) {
        if let Some(fp) = self.feeds.feed_plane
            && fp < from
            && fp > z
        {
            self.rapid([p.x, p.y, fp]);
        }
        let f = self.feeds.plunge;
        self.line([p.x, p.y, z], f);
    }

    /// [`Self::retract_and_enter`] where the tool's whole column is already cut (or air) down to
    /// `z`: down at `fast` to [`LANDING`] above it, the plunge feed only from there.
    pub fn retract_and_land(&mut self, p: Vec2, z: f64, retract: f64, clearance: f64, fast: f64) {
        self.retract_and_enter(p, z, retract, clearance);
        let above = z + LANDING;
        let plunge = self.feeds.plunge;
        if fast > plunge
            && let [.., before, down] = self.moves.as_mut_slice()
            && before.to[2] > above + TOL
        {
            down.to[2] = above;
            down.feed = fast;
            self.pos = Some([p.x, p.y, above]);
            self.line([p.x, p.y, z], plunge);
        }
    }

    /// Ramps down along `segs` (a closed loop starting at the current point) from `z_from` to
    /// `z_to` at `angle`, going round as often as needed, and returns the segment list the cut
    /// at `z_to` must follow to finish the loop from where the ramp ended.
    pub fn ramp_on_loop(&mut self, segs: &[Seg2], z_from: f64, z_to: f64, angle: f64) -> Vec<Seg2> {
        self.ramp_on_loop_at(segs, z_from, z_to, angle, self.feeds.ramp)
    }

    /// [`Path::ramp_on_loop`] for a pass along a wall: one that goes at least once all round on the
    /// way down is the cut itself, not a way in, and runs at [`helix_feed`] (SurfCAM row 39,
    /// 2026-12-23: a 3,861 in helix ran at the plunge feed, 128 min in place of 43).
    pub fn helix_on_loop(&mut self, segs: &[Seg2], z_from: f64, z_to: f64, angle: f64) -> Vec<Seg2> {
        let round = (z_from - z_to) / angle.det_tan() >= crate::geom2::length(segs) - TOL;
        let feed = if round { helix_feed(&self.feeds, angle) } else { self.feeds.ramp };
        self.ramp_on_loop_at(segs, z_from, z_to, angle, feed)
    }

    fn ramp_on_loop_at(&mut self, segs: &[Seg2], z_from: f64, z_to: f64, angle: f64, f: f64) -> Vec<Seg2> {
        let total = crate::geom2::length(segs);
        let drop = z_from - z_to;
        if total <= TOL || drop <= TOL {
            return segs.to_vec();
        }
        let run = drop / angle.det_tan();
        let mut done = 0.0;
        let mut guard = 0usize;
        loop {
            for (i, s) in segs.iter().enumerate() {
                let len = s.length();
                let z0 = z_from - drop * done / run;
                if done + len >= run - TOL {
                    let t = ((run - done) / len).clamp(0.0, 1.0);
                    let (a, b) = s.split_at(t);
                    self.seg(&a, z0, z_to, f);
                    let mut rest = Vec::with_capacity(segs.len() + 1);
                    if t < 1.0 - 1e-12 {
                        rest.push(b);
                    }
                    rest.extend(segs[i + 1..].iter().copied());
                    rest.extend(segs[..i].iter().copied());
                    if t > 1e-12 {
                        rest.push(a);
                    }
                    return rest;
                }
                done += len;
                self.seg(s, z0, z_from - drop * done / run, f);
            }
            guard += 1;
            if guard > crate::MAX_LEVELS {
                return segs.to_vec();
            }
        }
    }

    /// Ramps along the open chain `segs` (starting at the current point) from `z_from` down to
    /// `z_to` at `angle`; once `z_to` is reached the rest of the chain runs at `z_to`. Returns the
    /// height reached at the chain's end.
    pub fn ramp_open(&mut self, segs: &[Seg2], z_from: f64, z_to: f64, angle: f64) -> f64 {
        let drop = z_from - z_to;
        if drop <= TOL {
            self.segs_at(segs, z_to);
            return z_to;
        }
        let run = drop / angle.det_tan();
        let f = self.feeds.ramp;
        let cut = self.feeds.cutting;
        let mut done = 0.0;
        let mut z_now = z_from;
        for s in segs {
            let len = s.length();
            if z_now <= z_to + TOL {
                self.seg(s, z_to, z_to, cut);
                continue;
            }
            if done + len >= run - TOL {
                let t = if len > TOL { ((run - done) / len).clamp(0.0, 1.0) } else { 1.0 };
                let (a, b) = s.split_at(t);
                self.seg(&a, z_now, z_to, f);
                if t < 1.0 - 1e-12 {
                    self.seg(&b, z_to, z_to, cut);
                }
                z_now = z_to;
            } else {
                done += len;
                let z1 = z_from - drop * done / run;
                self.seg(s, z_now, z1, f);
                z_now = z1;
            }
        }
        z_now
    }

    pub fn finish(mut self, clearance: f64) -> Vec<Move> {
        if let Some(p) = self.pos {
            self.rapid([p[0], p[1], clearance.max(p[2])]);
        }
        self.moves
    }
}

/// The feed factor at `x` mm along: the factor of the stretch of `slow` (sorted and apart) holding
/// it, else 1.
fn factor_at(slow: &[(f64, f64, f64)], x: f64) -> f64 {
    slow.iter().take_while(|s| s.0 <= x).find(|s| x < s.1).map_or(1.0, |s| s.2)
}

fn same(a: Vec3, b: Vec3) -> bool {
    (a[0] - b[0]).abs() <= TOL && (a[1] - b[1]).abs() <= TOL && (a[2] - b[2]).abs() <= TOL
}

pub(crate) fn v3(p: Vec2, z: f64) -> Vec3 {
    [p.x, p.y, z]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A long pass at a light load has thousands of lines and arcs and thousands of feed changes: with
    /// each looked at for each, one level of a plain block took 50 s. Here 20,000 of either, and every
    /// piece runs at the feed of the stretch its middle lies in.
    #[test]
    fn a_long_pass_with_many_feed_changes_gets_the_right_feeds_at_once() {
        const N: usize = 20_000;
        let at = |i: usize| Vec2::new(i as f64 * 0.7, 0.0);
        let segs: Vec<Seg2> = (0..N).map(|i| Seg2::Line { a: at(i), b: at(i + 1) }).collect();
        // Within one line, over an end of it, and right up to the next.
        let slow: Vec<(f64, f64, f64)> = (0..N)
            .map(|i| {
                let from = i as f64 * 0.7 + 0.2;
                (from, from + [0.3, 0.6, 0.7][i % 3], [0.5, 0.8][i % 2])
            })
            .collect();
        let feeds = Feeds {
            spindle_rpm: 8000.0,
            cutting: 1000.0,
            plunge: 100.0,
            ramp: 100.0,
            coolant: solidcraft_cam_model::Coolant::Off,
            feed_plane: None,
            link: 3000.0,
            link_gap: crate::FREE_GAP,
            both_ways: false,
        };
        let mut path = Path::new(feeds);
        path.segs_at_slowed(&segs, 0.0, &slow);
        assert!((path.moves.last().unwrap().to[0] - N as f64 * 0.7).abs() < 1e-6);
        assert!(path.moves.len() > 2 * N);
        let mut from = 0.0;
        for m in &path.moves {
            let mid = 0.5 * (from + m.to[0]);
            // The stretch that begins last before it.
            let i = ((mid - 0.2) / 0.7).floor();
            let f = if i < 0.0 { 1.0 } else { slow.get(i as usize).filter(|s| mid < s.1).map_or(1.0, |s| s.2) };
            assert!((m.feed - 1000.0 * f).abs() < 1e-9, "{from} to {}: {} for {}", m.to[0], m.feed, 1000.0 * f);
            from = m.to[0];
        }
    }
}
