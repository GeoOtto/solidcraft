//! Flow finishing (aka Flowline): passes that follow the picked faces' own flow lines, the lines
//! of one surface parameter held fixed, so the tool runs the way the face was laid out: round a
//! fillet, along a blend, across a twisted wall.
//!
//! Each picked face is one patch of passes of its own ([`FlowFace`]). On it:
//!
//! - The passes run along u (v held) or along v (u held), or along whichever way is longer in 3D
//!   ([`FlowAlong::Longer`], measured on the face's middle lines).
//! - Each next line is placed so that nowhere is it farther from the last one than the stepover
//!   (or, asked for a scallop height, than the spacing that leaves that ridge at the face's own
//!   curvature across the passes): the spacing is measured on the face in 3D, so it never runs
//!   wider than asked where the face's parameters stretch.
//! - Along a line, points of the face (inside its trim, facing up the tool axis) are taken close
//!   enough that a chord sags at most a quarter of the tolerance; a line shorter than the
//!   tolerance is left out.
//! - The tool's centre goes over each point set off along the face's normal by the cutter's
//!   round end (ball or bull, in closed form), and the line through those places is followed over
//!   the part chord by chord ([`crate::path::follow`]): the drop alone decides every height, and
//!   every move is proved clear, as Parallel's are. Where another face holds the tool more than
//!   the tolerance above the picked face, it is said once.
//!
//! Which way a pass cuts: lines step one after another across the face; with the spindle turning
//! clockwise seen down the tool axis, the cutter climbs when the metal it cuts is on its right: on a
//! slope the wall it runs along (the round end meets it there, whichever side the next line is
//! on), on a face near flat the next line's side. `Climb` and `Conventional` run every
//! line that way; `Both` runs back and forth, the first face's first line climbing and each
//! later face's from its nearer end, except that lines closing on themselves (the rings of a
//! countersink) all climb: a ring ends beside the start of the next whichever way it runs. A
//! face's lines are taken in order from one side, the higher one where the sides differ in height
//! and the face doesn't carry on from the last; the first face picked goes first, then each time
//! the one with a side nearest where the last pass ended. Nothing depends on the number of cores.
//!
//! With an extension, each pass carries on past both its ends, straight on in line with the face, so
//! the tool comes on and goes off beside it. Not where the end meets another picked face (its own
//! passes cut that) nor on a ring, which has no ends. Out there the pass is only a guide: the tool
//! keeps its height over open air and stops where the rest of the part is in the way.
//!
//! A round end touches a slope above its tip, so the tip goes under a sloped face's bottom edge to
//! finish it ([`lowest_tip`]); a bottom height that stops it sooner is said, with what is left.

use solidcraft_cam_model::{CutDirection, Finding, FindingKind, Move, MoveKind};

use crate::part::{FacePatch, Part3d};
use crate::path::{Known, follow_known};
use crate::search::{Drop, MoveCheck, Surface};
use crate::stack::{Part, Piece, Stack};
use crate::trim::TrimPiece;
use crate::{Stop, SurfaceError};

/// Most lines one face may make; past it the face is left with the lines made and named.
pub const MAX_LINES_PER_FACE: usize = 20_000;
/// Most points one line may hold before its sampling stops refining.
const MAX_LINE_POINTS: usize = 20_000;
/// Samples across a face to measure a gap between lines (and a middle line's length).
const GAP_SAMPLES: usize = 64;
/// Even samples a line starts from, before refining.
const LINE_SAMPLES: usize = 32;
/// Halvings when finding where a line leaves the trim, or the next line's place.
const BISECT: u32 = 40;

/// How far in from the face's edge the first and last lines run, as a share of the way across: a
/// line exactly on the edge would run along the trim.
const EDGE_NUDGE: f64 = 1e-6;

/// How far off a wall the tool runs, as a share of the tolerance the passes are made to.
const WALL_CLEAR: f64 = 0.75;

/// The note said once where another face held the tool above a picked face.
pub const HELD_NOTE: &str = "Another face kept the tool off part of the faces picked to follow (up to {} above them): it was left out";
/// Said in red where the bottom height stops the tool before it touches the foot of the picked faces ({the bottom}, {the
/// most left on them}, {the bottom that finishes them}).
pub const SHORT: &str =
    "The bottom height ({}) stops the tool short, so up to {} is left at the bottom edge of the picked faces. A bottom height of {} finishes them";
/// The bottom height lies between the picked faces' top and bottom ({the bottom}, {the bottom that finishes them}).
pub const STOPS_NOTE: &str =
    "The bottom height ({}) is above the bottom of the picked faces, so the cut stops there. A bottom height of {} finishes them";
/// Said once when a face had more lines than [`MAX_LINES_PER_FACE`].
pub const TOO_MANY_NOTE: &str = "the stepover is too small for a picked face: the rest of it was left after the most passes one face may have";
/// Said once where a face turned away from the tool axis (an undercut) was left out.
pub const UNDERCUT_NOTE: &str = "Part of a picked face faces away from the tool and can't be reached from above: it was left out";
/// Said once when several faces were picked.
pub const SEAM_NOTE: &str = "Each picked face gets passes of its own: where faces meet, their passes may not line up";

/// Which of the face's parameters the passes run along.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FlowAlong {
    /// Whichever way is longer on the face, in 3D.
    Longer,
    /// Along u, v held on each pass.
    U,
    /// Along v, u held on each pass.
    V,
}

/// A face to follow: its index in the [`Part3d`] (as read) and whether its surface's natural
/// normal (∂S/∂u × ∂S/∂v) points out of the material.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FlowFace {
    pub face: usize,
    pub outward: bool,
}

/// What a flow finishing pass is asked for, in the toolpath's frame (mm).
#[derive(Clone, Debug, PartialEq)]
pub struct Flow {
    pub along: FlowAlong,
    /// Most distance between neighbouring passes, measured on the face.
    pub stepover: f64,
    /// A scallop height to leave instead of the stepover (mm). Used with a round-ended cutter.
    pub cusp: Option<f64>,
    /// How far past the face's edge each pass carries on, straight on in line with it (0: not at all).
    pub extension: f64,
    /// The tip never goes below this.
    pub floor: f64,
    /// How far the path may stand from the exact one, never into the part.
    pub tolerance: f64,
    /// Links cross at this, or above the whole part, whichever is higher.
    pub link_z: f64,
    /// Above a pass's start, the height the plunge feed starts from.
    pub plunge_from: f64,
    pub direction: CutDirection,
    pub feed: f64,
    pub plunge_feed: f64,
    /// Smoothing tolerance (as [`crate::parallel::Parallel::smoothing`]).
    pub smoothing: Option<f64>,
}

impl Flow {
    /// Whether the numbers asked for can be used.
    pub(crate) fn check(&self) -> Result<(), SurfaceError> {
        let s = self;
        for (name, v) in [
            ("stepover", s.stepover),
            ("floor", s.floor),
            ("tolerance", s.tolerance),
            ("link height", s.link_z),
            ("plunge height", s.plunge_from),
            ("feed", s.feed),
            ("plunge feed", s.plunge_feed),
        ] {
            if !v.is_finite() {
                return Err(SurfaceError::Parameter { name, value: v });
            }
        }
        if !(s.stepover > 0.0) {
            return Err(SurfaceError::Parameter { name: "stepover", value: s.stepover });
        }
        if let Some(h) = s.cusp
            && !(h.is_finite() && h > 0.0)
        {
            return Err(SurfaceError::Parameter { name: "scallop height", value: h });
        }
        if !(s.extension.is_finite() && s.extension >= 0.0) {
            return Err(SurfaceError::Parameter { name: "tangent extension", value: s.extension });
        }
        if !(s.tolerance > 0.0) {
            return Err(SurfaceError::Parameter { name: "tolerance", value: s.tolerance });
        }
        if s.plunge_from < 0.0 || s.feed <= 0.0 || s.plunge_feed <= 0.0 {
            return Err(SurfaceError::Parameter { name: "feed or plunge height", value: s.feed.min(s.plunge_feed).min(s.plunge_from) });
        }
        if let Some(t) = s.smoothing
            && !(t.is_finite() && t > 0.0 && t <= solidcraft_cam_smooth::MAX_TOLERANCE)
        {
            return Err(SurfaceError::Parameter { name: "smoothing tolerance", value: t });
        }
        Ok(())
    }
}

/// The passes and what the strategy has to say about them.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Planned {
    pub moves: Vec<Move>,
    pub findings: Vec<Finding>,
}

const AXIS: [f64; 3] = [0.0, 0.0, 1.0];

fn mv(kind: MoveKind, to: [f64; 3], feed: f64) -> Move {
    Move { kind, to, axis: AXIS, feed, role: Default::default() }
}

pub(crate) fn sub(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
pub(crate) fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
pub(crate) fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
pub(crate) fn len(a: [f64; 3]) -> f64 {
    dot(a, a).sqrt()
}

/// One face read for following: its patches and trim, and the (u, v) box its trim fills.
struct FaceView<'a> {
    face: usize,
    patches: Vec<&'a FacePatch>,
    trim: Option<&'a [TrimPiece]>,
    outward: bool,
    /// `[u0, v0, u1, v1]`.
    rect: [f64; 4],
}

/// A point of a face: where it is and its unit outward normal (`None` where the normal can't be
/// told, at a pole).
#[derive(Clone, Copy, Debug)]
pub(crate) struct OnFace {
    /// Which face it is on (as [`FlowFace::face`]).
    pub face: usize,
    pub p: [f64; 3],
    pub n: Option<[f64; 3]>,
}

impl<'a> FaceView<'a> {
    fn of(part: &'a Part3d, f: FlowFace) -> Option<FaceView<'a>> {
        let patches: Vec<&FacePatch> = part.patches.iter().filter(|p| p.face == f.face).collect();
        let all = patches.iter().map(|p| p.rect).reduce(|a, b| [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])])?;
        let trim = part.trims.get(f.face).and_then(Option::as_deref);
        // A surface may run on past its face: the lines are laid over what the trim fills.
        let rect = match trim.and_then(crate::trim::reach) {
            Some(r) => [r[0].max(all[0]), r[1].max(all[1]), r[2].min(all[2]), r[3].min(all[3])],
            None => all,
        };
        (rect[2] > rect[0] && rect[3] > rect[1]).then_some(FaceView { face: f.face, patches, trim, outward: f.outward, rect })
    }

    /// The face's point at (u, v), from the patch covering it.
    fn point(&self, u: f64, v: f64) -> Option<[f64; 3]> {
        let p = self.patches.iter().find(|p| u >= p.rect[0] && u <= p.rect[2] && v >= p.rect[1] && v <= p.rect[3])?;
        let s = (u - p.rect[0]) / (p.rect[2] - p.rect[0]);
        let t = (v - p.rect[1]) / (p.rect[3] - p.rect[1]);
        p.patch.point(s.clamp(0.0, 1.0), t.clamp(0.0, 1.0))
    }

    /// The point and its outward normal, by differences a millionth of the box across.
    fn at(&self, u: f64, v: f64) -> Option<OnFace> {
        let p = self.point(u, v)?;
        let (du, dv) = (1e-6 * (self.rect[2] - self.rect[0]), 1e-6 * (self.rect[3] - self.rect[1]));
        let (u0, u1) = ((u - du).max(self.rect[0]), (u + du).min(self.rect[2]));
        let (v0, v1) = ((v - dv).max(self.rect[1]), (v + dv).min(self.rect[3]));
        let su = sub(self.point(u1, v)?, self.point(u0, v)?);
        let sv = sub(self.point(u, v1)?, self.point(u, v0)?);
        let c = cross(su, sv);
        let l = len(c);
        let n = (l.is_finite() && l > 1e-12 * len(su).max(len(sv)).powi(2)).then(|| {
            let k = if self.outward { 1.0 / l } else { -1.0 / l };
            [c[0] * k, c[1] * k, c[2] * k]
        });
        Some(OnFace { face: self.face, p, n })
    }

    /// The face's (u, v) at `a` along the pass (the parameter passes run along) and `c` across.
    fn uv(&self, along_u: bool, a: f64, c: f64) -> (f64, f64) {
        if along_u { (a, c) } else { (c, a) }
    }

    /// The range along and across.
    fn ranges(&self, along_u: bool) -> ([f64; 2], [f64; 2]) {
        let (u, v) = ([self.rect[0], self.rect[2]], [self.rect[1], self.rect[3]]);
        if along_u { (u, v) } else { (v, u) }
    }

    /// The stretches of the line across `c` inside the trim (no trim: the whole line).
    fn inside_stretches(&self, along_u: bool, c: f64) -> Vec<[f64; 2]> {
        let (a, _) = self.ranges(along_u);
        let Some(trim) = self.trim else { return vec![a] };
        let mut ts = vec![a[0], a[1]];
        ts.extend(crate::trim::crossings(trim, along_u, c).into_iter().filter(|t| *t > a[0] && *t < a[1]));
        ts.sort_by(f64::total_cmp);
        let mut out: Vec<[f64; 2]> = Vec::new();
        for w in ts.windows(2) {
            let (u, v) = self.uv(along_u, 0.5 * (w[0] + w[1]), c);
            if w[1] - w[0] <= 1e-9 * (a[1] - a[0]) || !crate::trim::winding(trim, u, v).is_some_and(|w| w != 0) {
                continue;
            }
            match out.last_mut() {
                Some(l) if w[0] - l[1] <= 1e-9 * (a[1] - a[0]) => l[1] = w[1],
                _ => out.push([w[0], w[1]]),
            }
        }
        out
    }

    /// The way the next line lies from the one across `c`, at the face's middle.
    fn across(&self, along_u: bool, c: f64) -> [f64; 3] {
        let (a, x) = self.ranges(along_u);
        let d = 1e-4 * (x[1] - x[0]);
        let m = 0.5 * (a[0] + a[1]);
        let at = |c: f64| {
            let (u, v) = self.uv(along_u, m, c);
            self.point(u, v)
        };
        match (at((c - d).max(x[0])), at((c + d).min(x[1]))) {
            (Some(p), Some(q)) => sub(q, p),
            _ => [0.0; 3],
        }
    }

    /// The face's edges, as lines of places no farther than about `apart` from each other.
    fn edges(&self, apart: f64) -> Vec<Vec<OnFace>> {
        let [u0, v0, u1, v1] = self.rect;
        let corners = [[u0, v0, 1.0, 0.0], [u1, v0, 1.0, 0.0], [u1, v1, 1.0, 0.0], [u0, v1, 1.0, 0.0]];
        let whole: Vec<TrimPiece> = (0..4).filter_map(|i| TrimPiece::new(vec![corners[i], corners[(i + 1) % 4]])).collect();
        let line = |piece: &TrimPiece, n: usize| -> Vec<OnFace> {
            (0..=n)
                .filter_map(|k| {
                    let h = crate::bezier::eval(&piece.pts, k as f64 / n as f64);
                    let p = self.point((h[0] / h[2]).clamp(u0, u1), (h[1] / h[2]).clamp(v0, v1))?;
                    Some(OnFace { face: self.face, p, n: None })
                })
                .collect()
        };
        self.trim
            .unwrap_or(&whole)
            .iter()
            .map(|piece| {
                let long: f64 = line(piece, GAP_SAMPLES).windows(2).map(|w| len(sub(w[1].p, w[0].p))).sum();
                line(piece, ((long / apart).ceil() as usize).clamp(GAP_SAMPLES, MAX_LINE_POINTS))
            })
            .collect()
    }

    /// The 3D length of the face's middle line running this way, inside the trim.
    fn length(&self, along_u: bool) -> f64 {
        let (_, x) = self.ranges(along_u);
        let c = 0.5 * (x[0] + x[1]);
        let mut total = 0.0;
        for [t0, t1] in self.inside_stretches(along_u, c) {
            let pts: Vec<[f64; 3]> = (0..=GAP_SAMPLES)
                .filter_map(|k| {
                    let (u, v) = self.uv(along_u, t0 + (t1 - t0) * k as f64 / GAP_SAMPLES as f64, c);
                    self.point(u, v)
                })
                .collect();
            total += pts.windows(2).map(|w| len(sub(w[1], w[0]))).sum::<f64>();
        }
        total
    }
}

/// The spacing on a face that leaves a ridge `h` tall between two passes of a round end of
/// radius `r` on a face curving `k` (1/mm, positive convex) across them.
pub(crate) fn cusp_spacing(h: f64, r: f64, k: f64) -> f64 {
    // A ridge can be no taller than the round end.
    let h = h.min(r);
    let flat = 2.0 * (h * (2.0 * r - h)).max(0.0).sqrt();
    let bend = 1.0 + r * k;
    // A hollow tighter than the round end: the tool can't sit in it anyway; spaced as flat.
    if bend > 0.05 { flat / bend.sqrt() } else { flat }
}

/// The places the tool's centre goes over for a point of the face and its outward normal: the
/// round end's centre is `corner` along the normal; the tool's axis is `flat` further across.
/// `clear` more along the normal keeps the tool's side off a wall it would otherwise graze: a tool
/// touching a wall edge-on has no height at which that can be proved, and would climb the wall.
fn centre_of(on: OnFace, cutter: &Piece, clear: f64) -> Option<[f64; 2]> {
    let n = on.n?;
    let r = cutter.corner + clear;
    let c = [on.p[0] + r * n[0], on.p[1] + r * n[1]];
    let h = n[0].hypot(n[1]);
    if h <= 1e-12 || cutter.flat <= 0.0 {
        return Some(c);
    }
    Some([c[0] + cutter.flat * n[0] / h, c[1] + cutter.flat * n[1] / h])
}

/// Where a point's tip would stand on the face alone (no other face holding it).
fn tip_of(on: OnFace, cutter: &Piece) -> Option<f64> {
    let n = on.n?;
    Some(on.p[2] + cutter.corner * n[2] - cutter.corner - cutter.lift)
}

/// How low the tip of a tool with a round end of radius `corner` (0: none) has to go to touch the whole of `face` that faces
/// up: under the face's own lowest place wherever that is sloped, as a round end touches a slope above its tip. `None`
/// when none of the face can be read or reached from above.
pub fn lowest_tip(guide: &Part3d, face: FlowFace, corner: f64) -> Option<f64> {
    let view = FaceView::of(guide, face)?;
    let corner = corner.max(0.0);
    // A form asks this of every picked face on the window's own thread, so the way a place faces (four more
    // places read) is worked out only where the tip could go lower than it does already: never more than
    // the round end's radius under the place.
    let mut lowest: Option<f64> = None;
    for along_u in [true, false] {
        let (_, x) = view.ranges(along_u);
        for i in 0..=GAP_SAMPLES {
            let c = x[0] + (x[1] - x[0]) * (i as f64 / GAP_SAMPLES as f64).clamp(EDGE_NUDGE, 1.0 - EDGE_NUDGE);
            for [t0, t1] in view.inside_stretches(along_u, c) {
                for k in 0..=GAP_SAMPLES {
                    let (u, v) = view.uv(along_u, t0 + (t1 - t0) * k as f64 / GAP_SAMPLES as f64, c);
                    let Some(p) = view.point(u, v) else { continue };
                    if lowest.is_some_and(|low| p[2] - corner >= low) {
                        continue;
                    }
                    let Some(OnFace { n: Some(n), .. }) = view.at(u, v) else { continue };
                    if n[2] >= -crate::blend::UPRIGHT {
                        let tip = p[2] - corner * (1.0 - n[2].clamp(0.0, 1.0));
                        lowest = Some(lowest.map_or(tip, |low| low.min(tip)));
                    }
                }
            }
        }
    }
    lowest
}

/// One line across the face: its stretches inside the trim, in order along it, and the way the
/// next line lies from it.
struct Row {
    stretches: Vec<Vec<OnFace>>,
    across: [f64; 3],
}

/// A line's stretches inside the face: its points, close enough that no chord sags over `sag`.
fn line_points(face: &FaceView, along_u: bool, c: f64, sag: f64, undercut: &mut bool) -> Vec<Vec<OnFace>> {
    let (a, _) = face.ranges(along_u);
    let span = a[1] - a[0];
    let on = |t: f64| {
        let (u, v) = face.uv(along_u, t, c);
        face.at(u, v)
    };
    // Facing away from the tool axis: an undercut, out of reach from above.
    let up = |p: &OnFace| p.n.is_none_or(|n| n[2] >= -1e-9);
    let mut out: Vec<Vec<OnFace>> = Vec::new();
    // Inside or outside changes only where the line crosses the trim.
    for [t0, t1] in face.inside_stretches(along_u, c) {
        let mut run: Vec<(f64, OnFace)> = Vec::new();
        let mut before: Option<(f64, bool)> = None;
        for k in 0..=LINE_SAMPLES {
            let t = t0 + (t1 - t0) * k as f64 / LINE_SAMPLES as f64;
            let Some(p) = on(t) else { continue };
            let here = up(&p);
            *undercut |= !here;
            if let Some((tb, was)) = before
                && was != here
            {
                // Where the face turns away, found by halving, kept on the side that faces up.
                let (mut good, mut bad) = if was { (tb, t) } else { (t, tb) };
                for _ in 0..BISECT {
                    let m = 0.5 * (good + bad);
                    if on(m).is_some_and(|q| up(&q)) { good = m } else { bad = m }
                }
                if let Some(q) = on(good) {
                    run.push((good, q));
                }
                if was {
                    refine(&mut run, &on, sag, span, &mut out);
                }
            }
            if here && run.last().is_none_or(|l| t > l.0) {
                run.push((t, p));
            }
            before = Some((t, here));
        }
        refine(&mut run, &on, sag, span, &mut out);
    }
    out
}

/// `run` with points added until every chord's middle is within `sag` of the face, moved to `out`.
fn refine(run: &mut Vec<(f64, OnFace)>, on: &dyn Fn(f64) -> Option<OnFace>, sag: f64, span: f64, out: &mut Vec<Vec<OnFace>>) {
    let mut from = std::mem::take(run);
    from.reverse();
    let Some(mut last) = from.pop() else { return };
    let mut done = vec![last.1];
    // The points still ahead, the nearest at the end.
    while let Some(&next) = from.last() {
        let m = 0.5 * (last.0 + next.0);
        if next.0 - last.0 > 1e-12 * span
            && done.len() + from.len() < MAX_LINE_POINTS
            && let Some(q) = on(m)
        {
            let mid = [0.5 * (last.1.p[0] + next.1.p[0]), 0.5 * (last.1.p[1] + next.1.p[1]), 0.5 * (last.1.p[2] + next.1.p[2])];
            if len(sub(q.p, mid)) > sag {
                from.push((m, q));
                continue;
            }
        }
        done.push(next.1);
        last = next;
        from.pop();
    }
    if done.len() >= 2 {
        out.push(done);
    }
}

/// The lines across a face, in order from one side.
fn face_rows(face: &FaceView, s: &Flow, cutters: &Cutters, notes: &mut Notes, stop: Stop) -> Result<Vec<Row>, SurfaceError> {
    let along_u = match s.along {
        FlowAlong::U => true,
        FlowAlong::V => false,
        FlowAlong::Longer => face.length(true) >= face.length(false),
    };
    let cutter = cutters.of(face.face);
    let cusp = s.cusp.filter(|_| cutter.corner > 0.0);
    let (a, across) = face.ranges(along_u);
    let samples = |c: f64| -> Vec<Option<OnFace>> {
        (0..=GAP_SAMPLES)
            .map(|k| {
                let (u, v) = face.uv(along_u, a[0] + (a[1] - a[0]) * k as f64 / GAP_SAMPLES as f64, c);
                if cusp.is_some() { face.at(u, v) } else { face.point(u, v).map(|p| OnFace { face: face.face, p, n: None }) }
            })
            .collect()
    };
    // How far apart two lines stand at their worst, as a share of the most allowed there. Read
    // over the whole of the face's box, trimmed away or not: a trim between two samples or two
    // lines is then never jumped over.
    let share = |from: &[Option<OnFace>], to: &[Option<OnFace>]| {
        from.iter().zip(to).fold(0.0f64, |worst, (p, q)| {
            let (Some(p), Some(q)) = (p, q) else { return worst };
            let d = sub(q.p, p.p);
            let dd = dot(d, d);
            let most = match cusp {
                Some(h) => {
                    // The face's curvature across the passes, positive where it bulges out.
                    let k = match (p.n, q.n) {
                        (Some(a), Some(b)) if dd > 0.0 => dot(sub(b, a), d) / dd,
                        _ => 0.0,
                    };
                    cusp_spacing(h, cutter.corner, k)
                }
                None => s.stepover,
            };
            worst.max(dd.sqrt() / most.max(f64::MIN_POSITIVE))
        })
    };
    let span = across[1] - across[0];
    let (first, end) = (across[0] + EDGE_NUDGE * span, across[1] - EDGE_NUDGE * span);
    let mut rows: Vec<Row> = Vec::new();
    let mut c = first;
    let mut here = samples(c);
    let mut step = span / 16.0;
    let mut made = 0usize;
    loop {
        stop.check()?;
        let stretches: Vec<Vec<OnFace>> = line_points(face, along_u, c, 0.25 * s.tolerance, &mut notes.undercut)
            .into_iter()
            .filter(|st| st.windows(2).map(|w| len(sub(w[1].p, w[0].p))).sum::<f64>() > s.tolerance)
            .collect();
        if !stretches.is_empty() {
            rows.push(Row { stretches, across: face.across(along_u, c) });
        }
        if c >= end {
            break;
        }
        made += 1;
        if made >= MAX_LINES_PER_FACE {
            notes.too_many = true;
            break;
        }
        // The farthest next line the spacing allows: stepped out until it is too far, then halved
        // until it stands within a few hundredths of the most allowed.
        let mut good: Option<(f64, Vec<Option<OnFace>>)> = None;
        let mut bad: Option<f64> = None;
        for _ in 0..BISECT {
            let base = good.as_ref().map_or(c, |g| g.0);
            let try_at = match bad {
                Some(b) => 0.5 * (base + b),
                None => (base + step).min(end),
            };
            let there = samples(try_at);
            let sh = share(&here, &there);
            if sh <= 1.0 {
                let enough = try_at >= end || sh > 0.97;
                good = Some((try_at, there));
                if enough {
                    break;
                }
                if bad.is_none() {
                    step *= 2.0;
                }
            } else {
                bad = Some(try_at);
            }
        }
        let Some((next, there)) = good.filter(|g| g.0 > c) else {
            notes.too_many = true;
            break;
        };
        step = next - c;
        c = next;
        here = there;
    }
    Ok(rows)
}

/// The lines Flow follows on one face: each its points on the face (contact points, before the
/// tool is set off from them), in order across the face. For checking the spacing.
pub fn lines_on(guide: &Part3d, face: FlowFace, s: &Flow, cutters: &Cutters) -> Vec<Vec<[f64; 3]>> {
    let Some(view) = FaceView::of(guide, face) else { return Vec::new() };
    face_rows(&view, s, cutters, &mut Notes::default(), Stop::NEVER)
        .unwrap_or_default()
        .into_iter()
        .flat_map(|r| r.stretches)
        .map(|l| l.into_iter().map(|on| on.p).collect())
        .collect()
}

/// How much of `cuts` (feed moves, each its two ends) runs along `face`'s own lines, U and V, mm.
/// A move counts where its middle is within `reach` of the face and it runs within about 25 degrees
/// of one of them.
pub fn runs_along(part: &Part3d, face: FlowFace, cuts: &[[[f64; 3]; 2]], reach: f64) -> [f64; 2] {
    const PLACES: usize = 24;
    const ALONG: f64 = 0.9;
    let Some(view) = FaceView::of(part, face) else { return [0.0; 2] };
    let [u0, v0, u1, v1] = view.rect;
    let at = |i: usize, j: usize| (u0 + (u1 - u0) * i as f64 / PLACES as f64, v0 + (v1 - v0) * j as f64 / PLACES as f64);
    let unit = |d: [f64; 3]| Some(len(d)).filter(|l| l.is_finite() && *l > 1e-9).map(|l| [d[0] / l, d[1] / l, d[2] / l]);
    let mut spots = Vec::with_capacity(PLACES * PLACES);
    for i in 0..PLACES {
        for j in 0..PLACES {
            let ((u, v), (next_u, next_v)) = (at(i, j), at(i + 1, j + 1));
            if view.trim.is_some_and(|t| crate::trim::winding(t, u, v) == Some(0)) {
                continue;
            }
            let Some(p) = view.point(u, v) else { continue };
            let along = |q: Option<[f64; 3]>| q.and_then(|q| unit(sub(q, p)));
            spots.push((p, [along(view.point(next_u, v)), along(view.point(u, next_v))]));
        }
    }
    let mut run = [0.0; 2];
    for [a, b] in cuts {
        let Some(way) = unit(sub(*b, *a)) else { continue };
        let middle = [0.5 * (a[0] + b[0]), 0.5 * (a[1] + b[1]), 0.5 * (a[2] + b[2])];
        let near = spots.iter().map(|(p, ways)| (len(sub(*p, middle)), ways)).min_by(|x, y| x.0.total_cmp(&y.0));
        let Some((_, ways)) = near.filter(|(d, _)| *d <= reach) else { continue };
        for (sum, w) in run.iter_mut().zip(ways) {
            if w.is_some_and(|w| (w[0] * way[0] + w[1] * way[1] + w[2] * way[2]).abs() > ALONG) {
                *sum += len(sub(*b, *a));
            }
        }
    }
    run
}

/// How far apart passes stand on `face`, for each mm between their tips, where `cuts` (feed moves
/// of the tip, each its two ends) ran over it: the sum over the cuts, each by its length, and the
/// length summed. The tool has a round end of radius `corner` round a flat one of radius `flat`. A
/// cut counts where its middle is within `reach` of where the tip stands on the face.
pub fn face_for_tip(part: &Part3d, face: FlowFace, cuts: &[[[f64; 3]; 2]], (corner, flat): (f64, f64), reach: f64) -> [f64; 2] {
    const PLACES: usize = 24;
    /// Past this the tip all but stands still as the touch moves on, or the other way round.
    const MOST: f64 = 20.0;
    /// So short a step of the face or the tip says nothing.
    const LEAST: f64 = 1e-9;
    let Some(view) = FaceView::of(part, face) else { return [0.0; 2] };
    let dot = |a: [f64; 3], b: [f64; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let cross = |a: [f64; 3], b: [f64; 3]| [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
    let unit = |d: [f64; 3]| Some(len(d)).filter(|l| l.is_finite() && *l > LEAST).map(|l| [d[0] / l, d[1] / l, d[2] / l]);
    let [u0, v0, u1, v1] = view.rect;
    // A hair inside the face's own ends, where it still has a way it faces.
    let share = |half: usize| (half as f64 / (2 * PLACES) as f64).clamp(EDGE_NUDGE, 1.0 - EDGE_NUDGE);
    // Where it is touched, the way it faces there, and where the tip then stands.
    let stand = |i: usize, j: usize| {
        let on = view.at(u0 + (u1 - u0) * share(i), v0 + (v1 - v0) * share(j))?;
        let n = on.n.filter(|n| n[2] >= -1e-9)?;
        let out = unit([n[0], n[1], 0.0]).unwrap_or_default();
        let tip = [0, 1, 2].map(|k| on.p[k] + corner * n[k] + flat * out[k]);
        Some((on.p, n, [tip[0], tip[1], tip[2] - corner]))
    };
    let mut spots = Vec::with_capacity(PLACES * PLACES);
    for i in 0..PLACES {
        for j in 0..PLACES {
            // The middle of a square of the face, and the steps from side to side of it.
            let (i, j) = (2 * i + 1, 2 * j + 1);
            if view.trim.is_some_and(|t| crate::trim::winding(t, u0 + (u1 - u0) * share(i), v0 + (v1 - v0) * share(j)) == Some(0)) {
                continue;
            }
            let Some((_, n, tip)) = stand(i, j) else { continue };
            let across = |a: usize, b: usize, c: usize, d: usize| {
                let (from, to) = (stand(a, b)?, stand(c, d)?);
                Some((sub(to.0, from.0), sub(to.2, from.2)))
            };
            let (Some(u), Some(v)) = (across(i - 1, j, i + 1, j), across(i, j - 1, i, j + 1)) else { continue };
            spots.push((tip, n, [u.0, v.0], [u.1, v.1]));
        }
    }
    let mut sum = [0.0; 2];
    for [a, b] in cuts {
        let run = len(sub(*b, *a));
        let Some(way) = unit(sub(*b, *a)) else { continue };
        let middle = [0, 1, 2].map(|k| 0.5 * (a[k] + b[k]));
        let near = spots.iter().map(|s| (len(sub(s.0, middle)), s)).min_by(|x, y| x.0.total_cmp(&y.0));
        let Some((_, (_, n, [pu, pv], [tu, tv]))) = near.filter(|(d, _)| *d <= reach) else { continue };
        // On its way down to the face or off it.
        if dot(*n, way).abs() > 0.5 {
            continue;
        }
        // A mm across the pass on the face, as steps along its own two ways, and the tip's step for it.
        let Some(side) = unit(cross(*n, way)) else { continue };
        let (uu, uv, vv, us, vs) = (dot(*pu, *pu), dot(*pu, *pv), dot(*pv, *pv), dot(*pu, side), dot(*pv, side));
        let square = uu * vv - uv * uv;
        if square.is_nan() || square <= 1e-9 * uu * vv {
            continue;
        }
        let (by_u, by_v) = ((us * vv - vs * uv) / square, (vs * uu - us * uv) / square);
        let step = [0, 1, 2].map(|k| by_u * tu[k] + by_v * tv[k]);
        let past = dot(step, way);
        let apart = len(sub(step, way.map(|w| w * past)));
        if apart.is_finite() && (1.0 / MOST..=MOST).contains(&apart) {
            sum = [sum[0] + run / apart, sum[1] + run];
        }
    }
    sum
}

#[derive(Default)]
struct Notes {
    undercut: bool,
    too_many: bool,
}

/// A place of a pass: where the tool's centre goes, and where the tip would stand on the picked
/// face alone.
#[derive(Clone, Copy, Debug)]
struct Spot {
    c: [f64; 2],
    tip: f64,
    /// Laid past the faces: the tip keeps this height over open air instead of dropping.
    hold: bool,
    /// The height of the place on the face it touches there.
    on: f64,
    /// How far up the face faces there (its normal's rise).
    up: f64,
}

/// Where the bottom height kept the tip off a picked face.
#[derive(Clone, Copy, Debug)]
struct Short {
    at: [f64; 3],
    /// The most metal left, square to the face.
    left: f64,
    /// The bottom height that touches every place met.
    finishes: f64,
    /// The faces go on under the bottom height.
    through: bool,
}

impl Short {
    /// Both together: the worse place, and the bottom that finishes them all.
    fn and(self, o: Short) -> Short {
        let worse = if o.left > self.left { o } else { self };
        Short { finishes: self.finishes.min(o.finishes), through: self.through || o.through, ..worse }
    }
}

/// How much a round end of radius `corner` leaves on a face, square to it, at a place whose touching tip would stand
/// `short` under the bottom height; `up` is the normal's rise there.
fn left_by(short: f64, up: f64, corner: f64) -> f64 {
    let along = (1.0 - up * up).max(0.0).sqrt();
    let arc = |off: f64| if off < corner { corner - (corner * corner - off * off).sqrt() } else { f64::INFINITY };
    // The pass over the place itself, held up; or the lowest one that still touches, further up the face.
    (short * up + arc(short * along)).min(if along > 0.0 { arc(short / along) } else { f64::INFINITY })
}

/// A pass to cut: its places on the faces, in order.
pub(crate) struct Pass {
    pub line: Vec<OnFace>,
    /// Past the faces, in line with them: only a guide, with no metal of its own to leave.
    pub guide_only: bool,
    /// Whether the first and the last place are past the faces, in line with the pass.
    pub guide_ends: [bool; 2],
}

impl Pass {
    /// The stretches of it the tool can be set on from above, and whether any of it faces away.
    fn spots(&self, cutters: &Cutters, clear: f64) -> (Vec<Vec<Spot>>, bool) {
        let mut out = vec![Vec::new()];
        let mut undercut = false;
        for (i, on) in self.line.iter().enumerate() {
            // At a pole the normal can't be told: the places either side say enough.
            let Some(n) = on.n else { continue };
            if n[2] < -crate::blend::UPRIGHT {
                undercut = true;
                if out.last().is_some_and(|l: &Vec<Spot>| !l.is_empty()) {
                    out.push(Vec::new());
                }
            } else if let (Some(c), Some(tip), Some(run)) =
                (centre_of(*on, cutters.of(on.face), clear), tip_of(*on, cutters.of(on.face)), out.last_mut())
            {
                run.push(Spot {
                    c,
                    tip,
                    on: on.p[2],
                    up: n[2],
                    hold: self.guide_only || (self.guide_ends[0] && i == 0) || (self.guide_ends[1] && i + 1 == self.line.len()),
                });
            }
        }
        out.retain(|l| l.len() >= 2);
        (out, undercut)
    }
}

/// `line` with the places left out that stand no more than `sag` off the straight between those
/// kept: a pass over a flat then asks a few questions, not one for every facet it crosses.
fn thinned(line: Vec<Spot>, sag: f64) -> Vec<Spot> {
    let at = |s: &Spot| [s.c[0], s.c[1], s.tip];
    let mut keep = vec![false; line.len()];
    let (Some(k0), Some(k1)) = (keep.first().map(|_| 0), line.len().checked_sub(1)) else { return line };
    keep[k0] = true;
    keep[k1] = true;
    let mut work = vec![(k0, k1)];
    while let Some((i, j)) = work.pop() {
        let (a, b) = (at(&line[i]), at(&line[j]));
        let e = sub(b, a);
        let ee = dot(e, e);
        let (mut worst, mut most) = (0, sag);
        for (k, s) in line.iter().enumerate().take(j).skip(i + 1) {
            let q = sub(at(s), a);
            let t = if ee > 0.0 { (dot(q, e) / ee).clamp(0.0, 1.0) } else { 0.0 };
            let d = len([q[0] - t * e[0], q[1] - t * e[1], q[2] - t * e[2]]);
            if d > most {
                (worst, most) = (k, d);
            }
        }
        if worst > 0 {
            keep[worst] = true;
            work.push((i, worst));
            work.push((worst, j));
        }
    }
    line.into_iter().zip(keep).filter(|(_, k)| *k).map(|(s, _)| s).collect()
}

/// Whether a pass on this face may carry on past an end of it standing here.
type Free<'a> = &'a dyn Fn(usize, [f64; 3]) -> bool;

/// The passes over the faces in cutting order (the module's rules), each carried on past its ends
/// by `extension` where it is [`Free`] to.
fn passes_in_order(
    mut patches: Vec<Vec<Row>>,
    direction: CutDirection,
    stepover: f64,
    cutters: &Cutters,
    clear: f64,
    (extension, free): (f64, Free),
) -> Vec<Vec<Spot>> {
    let spots = |st: &[OnFace]| -> Vec<Spot> {
        st.iter()
            .filter_map(|&on| {
                let cutter = cutters.of(on.face);
                Some(Spot { c: centre_of(on, cutter, clear)?, tip: tip_of(on, cutter)?, hold: false, on: on.p[2], up: on.n?[2] })
            })
            .collect()
    };
    let off = |on: &OnFace, e: [f64; 2]| centre_of(*on, cutters.of(on.face), clear).map_or(f64::INFINITY, |c| (c[0] - e[0]).hypot(c[1] - e[1]));
    // How near a row's nearer end comes to `e`, and whether that is its last point.
    let near = |r: &Row, e: [f64; 2]| -> (f64, bool) {
        let a = r.stretches.first().and_then(|s| s.first()).map_or(f64::INFINITY, |p| off(p, e));
        let b = r.stretches.last().and_then(|s| s.last()).map_or(f64::INFINITY, |p| off(p, e));
        if b < a { (b, true) } else { (a, false) }
    };
    // How high a row lies, over its places.
    let height = |r: &Row| {
        let all = || r.stretches.iter().flatten().map(|o| o.p[2]);
        all().sum::<f64>() / all().count().max(1) as f64
    };
    // A row that ends where it starts.
    let ring = |r: &Row| match &r.stretches[..] {
        [one] => one.first().zip(one.last()).is_some_and(|(a, b)| len(sub(a.p, b.p)) <= 1e-3),
        _ => false,
    };
    let reach = 2.0 * (cutters.widest().flat + cutters.widest().corner);
    let mut out: Vec<Vec<Spot>> = Vec::new();
    let mut at: Option<[f64; 2]> = None;
    while !patches.is_empty() {
        // The face, and the side of it, that starts nearest.
        let (mut pick, mut from_last) = (0, false);
        let mut best = f64::INFINITY;
        if let Some(e) = at {
            for (i, rows) in patches.iter().enumerate() {
                for (r, last) in [(rows.first(), false), (rows.last(), true)] {
                    if let Some(d) = r.map(|r| near(r, e).0)
                        && d < best
                    {
                        (best, pick, from_last) = (d, i, last);
                    }
                }
            }
        }
        let mut rows = patches.remove(pick);
        // From the top down (the shop's way), unless it goes on from where the last face ended.
        let ends = [rows.first(), rows.last()].map(|r| r.map_or(0.0, height));
        if at.is_none_or(|_| best > reach) && (ends[0] - ends[1]).abs() > 1e-6 {
            from_last = ends[1] > ends[0];
        }
        if from_last {
            rows.reverse();
        }
        let mut back = false;
        for (k, row) in rows.iter_mut().enumerate() {
            // Whether running the line as laid climbs: the metal it cuts on the right of travel. That
            // lies where the round end meets the face (up a slope's wall), and on the next line's side.
            let st = row.stretches.iter().max_by_key(|s| s.len());
            let climbs = st.is_none_or(|st| {
                let m = st.len() / 2;
                let t = sub(st[m].p, st[m.saturating_sub(1)].p);
                let side = if from_last { -1.0 } else { 1.0 };
                let n = st[m].n.unwrap_or(AXIS);
                let next = 0.5 * side * stepover / len(row.across).max(f64::MIN_POSITIVE);
                let corner = cutters.of(st[m].face).corner;
                let metal = [row.across[0] * next - n[0] * corner, row.across[1] * next - n[1] * corner];
                metal[0] * t[1] - metal[1] * t[0] > 0.0
            });
            back = match direction {
                CutDirection::Climb => !climbs,
                CutDirection::Conventional => climbs,
                // A ring ends where the next one starts either way: every ring climbs.
                CutDirection::Both if ring(row) => !climbs,
                CutDirection::Both if k > 0 => !back,
                CutDirection::Both => at.map_or(!climbs, |e| near(row, e).1),
            };
            if back {
                row.stretches.reverse();
                row.stretches.iter_mut().for_each(|s| s.reverse());
            }
            let round = ring(row);
            for st in &mut row.stretches {
                let mut ran = [false; 2];
                if extension > 0.0
                    && !round
                    && let Some(face) = st.first().map(|on| on.face)
                {
                    ran = crate::blend::run_on(st, extension, &|p| free(face, p));
                }
                let mut p = spots(st);
                if let Some(first) = p.first_mut().filter(|_| ran[0]) {
                    first.hold = true;
                }
                if let Some(last) = p.last_mut().filter(|_| ran[1]) {
                    last.hold = true;
                }
                if p.len() >= 2 {
                    at = p.last().map(|x| x.c);
                    out.push(p);
                }
            }
        }
    }
    out
}

/// Flow passes over `part` with `stack`, following `faces` of `guide` (the picked faces as read,
/// in the toolpath's frame); `cutters` is the stack's round end as it meets each of them.
#[allow(clippy::too_many_arguments)]
pub fn flow(
    part: &dyn Surface,
    guide: &Part3d,
    faces: &[FlowFace],
    stack: &Stack,
    cutters: &Cutters,
    s: &Flow,
    stop: Stop,
) -> Result<Planned, SurfaceError> {
    s.check()?;
    stop.check()?;
    stop.report(0.0);
    let mut notes = Notes::default();
    let mut patches: Vec<Vec<Row>> = Vec::new();
    for f in faces {
        let Some(view) = FaceView::of(guide, *f) else { continue };
        let rows = face_rows(&view, s, cutters, &mut notes, Stop::quiet(stop.flag()))?;
        if !rows.is_empty() {
            patches.push(rows);
        }
    }
    let several = patches.len() > 1;
    // Where a pass ends on the edge of another picked face it goes no farther.
    let reach = 4.0 * s.tolerance;
    let mut edges: Vec<(usize, crate::blend::Near)> = Vec::new();
    if s.extension > 0.0 && several {
        for f in faces {
            stop.check()?;
            let Some(view) = FaceView::of(guide, *f) else { continue };
            edges.push((view.face, crate::blend::Near::new(view.edges(2.0 * reach).iter().map(Vec::as_slice), 2.0 * reach)));
        }
    }
    let free = |face: usize, p: [f64; 3]| edges.iter().all(|(other, near)| *other == face || near.to(p).is_none_or(|d| d > reach));
    let passes = passes_in_order(patches, s.direction, s.stepover, cutters, WALL_CLEAR * s.tolerance, (s.extension, &free));

    let mut out = follow_passes(part, stack, cutters.widest(), &passes, s, s.direction == CutDirection::Both, stop)?;
    let first_cut = out.moves.iter().find(|m| !matches!(m.kind, MoveKind::Rapid)).map_or([0.0; 3], |m| m.to);
    if notes.undercut {
        out.findings.push(Finding { at: first_cut, kind: FindingKind::note(UNDERCUT_NOTE, &[]) });
    }
    if notes.too_many {
        out.findings.push(Finding { at: first_cut, kind: left_uncut(TOO_MANY_NOTE) });
    }
    if several {
        out.findings.push(Finding { at: first_cut, kind: FindingKind::note(SEAM_NOTE, &[]) });
    }
    Ok(out)
}

/// Passes laid on the faces some other way (Blend), cut as Flow cuts its own, in the order given.
pub(crate) fn cut_passes(
    part: &dyn Surface,
    stack: &Stack,
    cutters: &Cutters,
    passes: &[Pass],
    s: &Flow,
    stop: Stop,
) -> Result<Planned, SurfaceError> {
    let mut undercut = false;
    let mut spots: Vec<Vec<Spot>> = Vec::with_capacity(passes.len());
    for p in passes {
        let (runs, under) = p.spots(cutters, WALL_CLEAR * s.tolerance);
        undercut |= under && !p.guide_only;
        spots.extend(runs.into_iter().map(|r| thinned(r, 0.25 * s.tolerance)));
    }
    // A closed pass ends where the next one in starts, whichever way it is cut: step over to it.
    let mut out = follow_passes(part, stack, cutters.widest(), &spots, s, true, stop)?;
    if undercut {
        let at = out.moves.iter().find(|m| !matches!(m.kind, MoveKind::Rapid)).map_or([0.0; 3], |m| m.to);
        out.findings.push(Finding { at, kind: FindingKind::note(UNDERCUT_NOTE, &[]) });
    }
    Ok(out)
}

/// The passes dropped on the part, followed, linked, smoothed and checked. With `step_over` a pass
/// that starts by the last one's end is fed across to instead of lifted to.
#[allow(clippy::too_many_arguments)]
fn follow_passes(
    part: &dyn Surface,
    stack: &Stack,
    cutter: &Piece,
    passes: &[Vec<Spot>],
    s: &Flow,
    step_over: bool,
    stop: Stop,
) -> Result<Planned, SurfaceError> {
    // Each pass followed over the part chord by chord: a pass's heights depend on nothing but the
    // pass, so they are followed on every core at once and joined in their order.
    let half = 0.5 * s.tolerance;
    let flag = stop.flag();
    let total = passes.len().max(1) as f64;
    let link_z = part.bounds().map_or(s.link_z, |b| (b.max[2] + stack.below_tip() + s.tolerance).max(s.link_z));
    let followed = solidcraft_cam_par::try_map_watched(
        passes.len(),
        |i| {
            let stop = Stop::quiet(flag);
            let Some(pass) = passes.get(i) else { return Ok(None) };
            let mut runs: Vec<Vec<[f64; 3]>> = Vec::new();
            let mut unsettled = None;
            let mut held: f64 = 0.0;
            let mut held_at = None;
            let mut short: Option<Short> = None;
            // How far another face holds the tip above where the picked face alone would, if by
            // more than the tolerance: there the tool can't touch the picked face, so there is
            // nothing to cut (it would only climb the other face).
            let mut off = |p: &Spot| -> Result<(bool, Drop), SurfaceError> {
                let d = part.drop_near(stack, p.c[0], p.c[1], p.tip, half, stop)?;
                let z = d.z.unwrap_or(s.floor).max(s.floor);
                let lift = z - p.tip.max(s.floor);
                if lift > s.tolerance && lift > held && !p.hold {
                    held = lift;
                    held_at = Some([p.c[0], p.c[1], z]);
                }
                // The bottom height, and nothing else, holds the tip off the face.
                let touch = d.z.map_or(p.tip, |z| z.max(p.tip));
                if !p.hold && s.floor - touch > s.tolerance {
                    let through = p.on < s.floor - s.tolerance;
                    let here = Short { at: [p.c[0], p.c[1], z], left: left_by(s.floor - touch, p.up, cutter.corner), finishes: touch, through };
                    short = Some(short.map_or(here, |w| w.and(here)));
                }
                Ok((lift > s.tolerance, d))
            };
            let mut open: Vec<(Spot, Drop)> = Vec::new();
            let mut parts: Vec<Vec<(Spot, Drop)>> = Vec::new();
            let mut before: Option<(Spot, Drop, bool)> = None;
            for &p in pass {
                stop.check()?;
                let (is_off, d) = off(&p)?;
                if let Some((q, dq, was_off)) = before
                    && was_off != is_off
                {
                    // Where the other face takes over, by halving, kept on the side that touches.
                    let (mut good, mut bad) = if was_off { ((p, d), q) } else { ((q, dq), p) };
                    while (good.0.c[0] - bad.c[0]).hypot(good.0.c[1] - bad.c[1]) > s.tolerance {
                        let g = good.0;
                        let m = Spot { c: [0.5 * (g.c[0] + bad.c[0]), 0.5 * (g.c[1] + bad.c[1])], tip: 0.5 * (g.tip + bad.tip), ..g };
                        if m.c == g.c || m.c == bad.c {
                            break;
                        }
                        let (o, dm) = off(&m)?;
                        if o { bad = m } else { good = (m, dm) }
                    }
                    open.push(good);
                    if !was_off {
                        parts.push(std::mem::take(&mut open));
                    }
                }
                if !is_off {
                    open.push((p, d));
                }
                before = Some((p, d, is_off));
            }
            parts.push(open);
            for part_of in parts {
                let mut points: Vec<[f64; 3]> = Vec::new();
                for w in part_of.windows(2) {
                    // Past the faces' edge there may be nothing under the tool to rest on.
                    if w[0].0.hold || w[1].0.hold {
                        level(part, stack, w, s, &mut points, stop)?;
                        continue;
                    }
                    let known = Known { from: points.last().copied(), drops: Some([w[0].1, w[1].1]) };
                    // Set a hair off the last of a face, over a wall below it, the tool rests on nothing:
                    // it stays at the face, and doesn't fall down the wall to the bottom height.
                    let floor = (w[0].0.tip.min(w[1].0.tip) - s.tolerance).max(s.floor);
                    let f = follow_known(part, stack, w[0].0.c, w[1].0.c, &known, floor, s.tolerance, stop)?;
                    if unsettled.is_none() {
                        unsettled = f.unsettled.first().copied();
                    }
                    // A chord starts at the point the last one ended at.
                    for &q in &f.points {
                        if points.last() != Some(&q) {
                            points.push(q);
                        }
                    }
                }
                if points.len() >= 2 {
                    runs.push(points);
                }
            }
            Ok(Some((runs, unsettled, held_at.map(|q| (q, held)), short)))
        },
        &mut |started| stop.report(0.9 * started as f64 / total),
    )?;
    let mut out = Planned::default();
    let mut pass_starts = Vec::new();
    let mut last: Option<[f64; 3]> = None;
    let mut most_held: Option<([f64; 3], f64)> = None;
    let mut most_short: Option<Short> = None;
    let lift = s.smoothing.map_or(0.0, |t| (2.0 * crate::smooth::SAG_SHARE * s.tolerance).min(0.5 * t));
    for (runs, unsettled, held, short) in followed.into_iter().flatten() {
        stop.check()?;
        if let Some(p) = unsettled {
            out.findings.push(Finding { at: p, kind: FindingKind::Unreached });
        }
        if let Some((q, h)) = held
            && most_held.is_none_or(|m| h > m.1)
        {
            most_held = Some((q, h));
        }
        most_short = match (most_short, short) {
            (Some(a), Some(b)) => Some(a.and(b)),
            (a, b) => a.or(b),
        };
        for mut points in runs {
            if lift > 0.0 {
                for p in &mut points {
                    p[2] += lift;
                }
            }
            let (Some(&first), Some(&end)) = (points.first(), points.last()) else { continue };
            pass_starts.push(out.moves.len());
            link(part, stack, &mut out, last, first, link_z, cutter.corner, s, step_over, stop)?;
            pass_starts.push(out.moves.len());
            for &p in &points[1..] {
                out.moves.push(mv(MoveKind::Linear, p, s.feed));
            }
            last = Some(end);
        }
    }
    if let Some(end) = last {
        out.moves.push(mv(MoveKind::Rapid, [end[0], end[1], link_z], 0.0));
    }
    let proved = crate::smooth::Proved::at(s.tolerance);
    if let Some(t) = s.smoothing {
        let guard = crate::smooth::SharedGuard { part, stack, region: None, proved: &proved, flag };
        let cancelled = || Stop::quiet(flag).check().is_err();
        let smoothed =
            solidcraft_cam_smooth::smooth_spread(&out.moves, None, t - lift, &guard, &|k| pass_starts.binary_search(&k).is_ok(), &cancelled)
                .map_err(|e| match e {
                    solidcraft_cam_smooth::SmoothError::Cancelled => SurfaceError::Cancelled,
                    solidcraft_cam_smooth::SmoothError::Tolerance(v) => SurfaceError::Parameter { name: "smoothing tolerance", value: v },
                })?;
        out.moves = smoothed.moves;
    }
    crate::verify::verify_rest(part, stack, None, &out.moves, None, s.tolerance, &proved, stop)?;
    if let Some((q, h)) = most_held {
        out.findings.push(Finding { at: q, kind: FindingKind::note(HELD_NOTE, &[h]) });
    }
    match most_short {
        Some(w) if w.through => out.findings.push(Finding { at: w.at, kind: FindingKind::note(STOPS_NOTE, &[s.floor, w.finishes]) }),
        Some(w) if w.left > s.tolerance => {
            let lengths = vec![s.floor, w.left, w.finishes];
            out.findings.push(Finding { at: w.at, kind: FindingKind::LeftUncut { why: SHORT.to_string(), lengths } });
        }
        _ => {}
    }
    out.findings = crate::steep::held_once(std::mem::take(&mut out.findings));
    stop.report(1.0);
    Ok(out)
}

/// A chord past the faces, cut at the height laid: over open air the tool doesn't drop, and where
/// the part stands higher it rides over it as anywhere else.
fn level(part: &dyn Surface, stack: &Stack, w: &[(Spot, Drop)], s: &Flow, points: &mut Vec<[f64; 3]>, stop: Stop) -> Result<(), SurfaceError> {
    let half = 0.5 * s.tolerance;
    let top = |p: &Spot, d: &Drop| [p.c[0], p.c[1], d.z.unwrap_or(s.floor).max(p.tip).max(s.floor) + half];
    let (a, b) = (points.last().copied().unwrap_or(top(&w[0].0, &w[0].1)), top(&w[1].0, &w[1].1));
    if part.check_move(stack, a, b, 0.5 * half, stop)? == MoveCheck::Clear {
        if points.is_empty() {
            points.push(a);
        }
        points.push(b);
        return Ok(());
    }
    // Never under the lower end, so no lower than laid by more than the chord itself falls.
    let floor = w[0].0.tip.min(w[1].0.tip).max(s.floor);
    let known = Known { from: points.last().copied(), drops: None };
    let f = follow_known(part, stack, w[0].0.c, w[1].0.c, &known, floor, s.tolerance, stop)?;
    for q in f.points {
        if points.last() != Some(&q) {
            points.push(q);
        }
    }
    Ok(())
}

/// From the last pass's end to the next pass's start: down along a proved-clear feed move when the
/// two are close and `step_over` allows it, else up, across above the part and down.
#[allow(clippy::too_many_arguments)]
fn link(
    part: &dyn Surface,
    stack: &Stack,
    out: &mut Planned,
    last: Option<[f64; 3]>,
    to: [f64; 3],
    link_z: f64,
    corner: f64,
    s: &Flow,
    step_over: bool,
    stop: Stop,
) -> Result<(), SurfaceError> {
    if let Some(end) = last {
        let apart = match s.cusp.filter(|_| corner > 0.0) {
            Some(h) => cusp_spacing(h, corner, 0.0),
            None => s.stepover,
        };
        let near = len(sub(to, end)) <= 2.0 * apart;
        if near && step_over && part.check_move(stack, end, to, 0.25 * s.tolerance, stop)? == MoveCheck::Clear {
            out.moves.push(mv(MoveKind::Linear, to, s.feed));
            return Ok(());
        }
        out.moves.push(mv(MoveKind::Rapid, [end[0], end[1], link_z], 0.0));
    }
    out.moves.push(mv(MoveKind::Rapid, [to[0], to[1], link_z], 0.0));
    let from = to[2] + s.plunge_from;
    if from < link_z {
        out.moves.push(mv(MoveKind::Rapid, [to[0], to[1], from], 0.0));
    }
    out.moves.push(mv(MoveKind::Linear, to, s.plunge_feed));
    Ok(())
}

/// Which of each face of `bodies` (in [`Part3d::read`]'s order) has its natural normal pointing
/// out of the material: the first shell use of the face says (a face no shell uses: out).
pub fn outward_faces(bodies: &[&solidcraft_kernel_api::record::brep::Brep]) -> Vec<bool> {
    let mut out = Vec::new();
    for b in bodies {
        let mut own = vec![None; b.faces.len()];
        for sh in &b.shells {
            if let solidcraft_kernel_api::record::brep::Shell::Faces { faces, .. } = sh {
                for of in faces {
                    if let Some(slot) = own.get_mut(of.face as usize)
                        && slot.is_none()
                    {
                        *slot = Some(of.forward);
                    }
                }
            }
        }
        out.extend(own.into_iter().map(|o| o.unwrap_or(true)));
    }
    out
}

/// Metal left on the picked faces because of how the operation is set: red, as work not done is.
pub(crate) fn left_uncut(why: &str) -> FindingKind {
    FindingKind::PickLeftOut { pick: String::new(), why: why.to_string() }
}

/// The stack's round end as it meets each followed face: faces in different surface groups keep
/// different stock, so the tool stands off them by different amounts.
#[derive(Clone, Debug, PartialEq)]
pub struct Cutters {
    first: Piece,
    /// The faces that differ from `first`.
    others: Vec<(usize, Piece)>,
}

impl Cutters {
    /// One round end for every face.
    pub fn one(cutter: Piece) -> Cutters {
        Cutters { first: cutter, others: Vec::new() }
    }

    /// For `faces`, each with its surface group. `None` when the tool has no flutes for one of them.
    pub fn of_groups(stack: &Stack, faces: impl IntoIterator<Item = (usize, usize)>) -> Option<Cutters> {
        let mut out: Option<Cutters> = None;
        for (face, group) in faces {
            let cutter = cutter_of(stack, group)?;
            match &mut out {
                None => out = Some(Cutters::one(cutter)),
                Some(c) if c.first != cutter => c.others.push((face, cutter)),
                Some(_) => {}
            }
        }
        out
    }

    pub(crate) fn of(&self, face: usize) -> &Piece {
        self.others.iter().find(|(f, _)| *f == face).map_or(&self.first, |(_, c)| c)
    }

    /// The one with the biggest round corner.
    pub(crate) fn widest(&self) -> &Piece {
        self.others.iter().map(|(_, c)| c).fold(&self.first, |a, b| if b.corner > a.corner { b } else { a })
    }

    /// Whether every face is met by a round corner, which a scallop height needs.
    pub fn round(&self) -> bool {
        self.first.corner > 0.0 && self.others.iter().all(|(_, c)| c.corner > 0.0)
    }
}

/// The flutes' lowest piece of `stack` for faces of group `group` (the round end that meets them).
pub fn cutter_of(stack: &Stack, group: usize) -> Option<Piece> {
    stack.group(group).iter().filter(|p| p.part == Part::Flutes).min_by(|a, b| a.lift.total_cmp(&b.lift)).copied()
}
