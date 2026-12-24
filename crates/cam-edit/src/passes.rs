//! A toolpath read as passes: runs of moves at feed between rapids. A drill cycle or an engraving
//! is a pass of its own. Each pass keeps the rapids that led to it in the strategy's toolpath, so
//! a link between two passes the edits left alone is written back move for move.

use cad_geom::det::DetMath;
use solidcraft_cam_model::{Move, MoveKind, PassRef, Toolpath, Vec3};

use crate::geom::{P2, Seg};

/// One step of a pass.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Item {
    /// A line or an arc (a helix when the heights differ) at feed, in the XY plane, from height
    /// `z0` to `z1`, linear in the parameter.
    Feed { seg: Seg, z0: f64, z1: f64, feed: f64 },
    /// A move the edits cannot cut (a drill cycle, an engraving, an arc in another plane):
    /// kept or dropped whole. `from` is where the tool is before it.
    Whole { mv: Move, from: Vec3 },
    /// A named section; it moves nowhere.
    Section(Move),
}

impl Item {
    pub fn start3(&self) -> Option<Vec3> {
        match self {
            Item::Feed { seg, z0, .. } => {
                let p = seg.start();
                Some([p[0], p[1], *z0])
            }
            Item::Whole { from, .. } => Some(*from),
            Item::Section(_) => None,
        }
    }

    pub fn end3(&self) -> Option<Vec3> {
        match self {
            Item::Feed { seg, z1, .. } => {
                let p = seg.end();
                Some([p[0], p[1], *z1])
            }
            Item::Whole { mv, .. } => Some(mv.to),
            Item::Section(_) => None,
        }
    }

    /// Length at feed (a helix's true length; a cycle's depth).
    pub fn length(&self) -> f64 {
        match self {
            Item::Feed { seg, z0, z1, .. } => (seg.length().det_powi(2) + (z1 - z0).det_powi(2)).sqrt(),
            Item::Whole { mv, from } => match &mv.kind {
                MoveKind::Cycle { depth, .. } => *depth,
                MoveKind::TextEngrave { strokes, .. } => {
                    let mut at = *from;
                    let mut sum = 0.0;
                    for s in strokes {
                        if !matches!(s.kind, MoveKind::Rapid) {
                            sum += d3(at, s.to);
                        }
                        at = s.to;
                    }
                    sum
                }
                _ => d3(*from, mv.to),
            },
            Item::Section(_) => 0.0,
        }
    }

    /// The lowest height the tool reaches on it.
    pub fn low(&self) -> Option<f64> {
        match self {
            Item::Feed { z0, z1, .. } => Some(z0.min(*z1)),
            Item::Whole { mv, from } => Some(match &mv.kind {
                MoveKind::Cycle { depth, .. } => mv.to[2] - depth,
                MoveKind::TextEngrave { depth, .. } => mv.to[2] - depth,
                _ => from[2].min(mv.to[2]),
            }),
            Item::Section(_) => None,
        }
    }
}

pub(crate) fn d3(a: Vec3, b: Vec3) -> f64 {
    ((a[0] - b[0]).det_powi(2) + (a[1] - b[1]).det_powi(2) + (a[2] - b[2]).det_powi(2)).sqrt()
}

/// A pass and where it came from.
#[derive(Clone, Debug)]
pub(crate) struct Pass {
    pub items: Vec<Item>,
    /// Where the tool is before the first item: the end of the link that leads to it.
    pub from: Vec3,
    /// The strategy's rapids before this pass (its link), and the pass it came after (`None` for
    /// the first), while the link may still be written back as it was.
    pub link: Vec<Move>,
    pub after: Option<usize>,
    /// The pass's number in the strategy's toolpath.
    pub origin: usize,
    /// Its first items are the strategy's own entry (it was not cut short at the start).
    pub own_entry: bool,
    /// How to go from this pass to the next, when an edit said.
    pub link_out: Option<solidcraft_cam_model::LinkKind>,
    /// The edit that last changed it, for naming any motion it adds.
    pub changed_by: Option<String>,
}

impl Pass {
    pub fn start(&self) -> Vec3 {
        self.from
    }

    pub fn end(&self) -> Vec3 {
        self.items.iter().rev().find_map(Item::end3).unwrap_or(self.from)
    }

    pub fn length(&self) -> f64 {
        self.items.iter().map(Item::length).sum()
    }

    pub fn low(&self) -> f64 {
        self.items.iter().filter_map(Item::low).fold(f64::INFINITY, f64::min)
    }

    pub fn has_cut(&self) -> bool {
        self.items.iter().any(|i| !matches!(i, Item::Section(_)))
    }

    pub fn reference(&self, index: usize) -> PassRef {
        let low = self.low();
        PassRef {
            index: index as u32,
            start: self.start(),
            end: self.end(),
            z: if low.is_finite() { low } else { self.from[2] },
            length: self.length(),
        }
    }
}

/// A toolpath split into passes, with the rapids before the first and after the last.
#[derive(Clone, Debug)]
pub(crate) struct Split {
    pub head: Vec<Move>,
    pub passes: Vec<Pass>,
    pub tail: Vec<Move>,
    /// Some move turns the tool off +Z (a simultaneous multi-axis toolpath): only edits that do
    /// not move the tool may be made, and these edits all do.
    pub tilted: bool,
    /// The highest level an edit removed cutting at: links of passes at or below it are rebuilt
    /// to the clearance height, since material left there may stand in a kept link's way.
    pub removed_top: Option<f64>,
    /// The last edit that removed cutting, to name the links rebuilt because of it.
    pub removed_by: Option<String>,
}

fn is_z(v: Vec3) -> bool {
    v[0].abs() <= 1e-9 && v[1].abs() <= 1e-9 && v[2] > 0.0
}

fn xy(p: Vec3) -> P2 {
    [p[0], p[1]]
}

/// The arc `mv` from `from` as a plane piece, when it lies in a plane square to Z.
fn arc_seg(from: Vec3, to: Vec3, center: Vec3, normal: Vec3, ccw: bool) -> Option<Seg> {
    if normal[0].abs() > 1e-9 || normal[1].abs() > 1e-9 || normal[2] == 0.0 {
        return None;
    }
    let c = xy(center);
    let r = crate::geom::dist(c, xy(from));
    let r_end = crate::geom::dist(c, xy(to));
    if !(r.is_finite() && r > 1e-9) || (r - r_end).abs() > 1e-4 * r.max(1.0) {
        return None;
    }
    let ccw = ccw == (normal[2] > 0.0);
    let a0 = (from[1] - c[1]).det_atan2(from[0] - c[0]);
    let a1 = (to[1] - c[1]).det_atan2(to[0] - c[0]);
    let tau = std::f64::consts::TAU;
    let mut sweep = if ccw { (a1 - a0).rem_euclid(tau) } else { -(a0 - a1).rem_euclid(tau) };
    if sweep.abs() <= 1e-12 {
        sweep = if ccw { tau } else { -tau };
    }
    Some(Seg::Arc { c, r, a0, sweep })
}

/// Reads the toolpath's moves into passes.
pub(crate) fn split(t: &Toolpath) -> Split {
    split_moves(&t.moves)
}

/// Reads moves into passes.
pub(crate) fn split_moves(moves: &[Move]) -> Split {
    let mut head = Vec::new();
    let mut passes: Vec<Pass> = Vec::new();
    let mut link: Vec<Move> = Vec::new();
    let mut open: Option<Pass> = None;
    let mut pos: Vec3 = [0.0, 0.0, 0.0];
    let mut seen_cut = false;
    let mut tilted = false;
    let close = |open: &mut Option<Pass>, passes: &mut Vec<Pass>| {
        if let Some(p) = open.take() {
            passes.push(p);
        }
    };
    let start = |pos: Vec3, link: &mut Vec<Move>, passes: &Vec<Pass>| Pass {
        items: Vec::new(),
        from: pos,
        link: std::mem::take(link),
        after: passes.len().checked_sub(1),
        origin: passes.len(),
        own_entry: true,
        link_out: None,
        changed_by: None,
    };
    for mv in moves {
        if !is_z(mv.axis) {
            tilted = true;
        }
        match &mv.kind {
            MoveKind::Rapid => {
                close(&mut open, &mut passes);
                if seen_cut {
                    link.push(mv.clone());
                } else {
                    head.push(mv.clone());
                }
                pos = mv.to;
            }
            // A compensation marker rides like a section (no edit applies to a compensated
            // toolpath anyway).
            MoveKind::Section { .. } | MoveKind::Compensation { .. } => match open.as_mut() {
                Some(p) => p.items.push(Item::Section(mv.clone())),
                // A section between passes rides with the next pass's link.
                None if seen_cut => link.push(mv.clone()),
                None => head.push(mv.clone()),
            },
            // A probe move is kept whole, like a cycle (no edit applies to probing anyway), and so
            // is a Manual NC entry.
            MoveKind::Cycle { .. } | MoveKind::TextEngrave { .. } | MoveKind::ProbeMove | MoveKind::Probe { .. } | MoveKind::Manual { .. } => {
                close(&mut open, &mut passes);
                if !seen_cut {
                    seen_cut = true;
                }
                let mut p = start(pos, &mut link, &passes);
                p.items.push(Item::Whole { mv: mv.clone(), from: pos });
                passes.push(p);
                pos = mv.to;
            }
            MoveKind::Linear | MoveKind::Arc { .. } => {
                if open.is_none() {
                    seen_cut = true;
                    open = Some(start(pos, &mut link, &passes));
                }
                let item = match &mv.kind {
                    MoveKind::Linear => Some(Item::Feed { seg: Seg::Line { a: xy(pos), b: xy(mv.to) }, z0: pos[2], z1: mv.to[2], feed: mv.feed }),
                    MoveKind::Arc { center, normal, ccw } => {
                        arc_seg(pos, mv.to, *center, *normal, *ccw).map(|seg| Item::Feed { seg, z0: pos[2], z1: mv.to[2], feed: mv.feed })
                    }
                    _ => None,
                };
                let item = item.unwrap_or_else(|| Item::Whole { mv: mv.clone(), from: pos });
                if let Some(p) = open.as_mut() {
                    p.items.push(item);
                }
                pos = mv.to;
            }
        }
    }
    close(&mut open, &mut passes);
    // The rapids after the last pass are the tail.
    let tail = if seen_cut { link } else { Vec::new() };
    Split { head, passes, tail, tilted, removed_top: None, removed_by: None }
}

/// How close an anchor must be: points within 0.01 mm, length within 0.1 % (and 0.01 mm).
const NEAR: f64 = 0.01;

/// How high the feed straight down to a pass starts is no part of what names it: the strategies
/// rapid part of the way where the floor above is cut, and an edit above puts the feed back.
fn matches(p: &PassRef, q: &PassRef) -> bool {
    let higher = p.start[2] - q.start[2];
    d3([p.start[0], p.start[1], q.start[2]], q.start) <= NEAR
        && d3(p.end, q.end) <= NEAR
        && (p.z - q.z).abs() <= NEAR
        && (p.length - q.length - higher).abs() <= NEAR.max(1e-3 * p.length.abs().max(q.length.abs()))
}

/// The pass `r` names: the one at its index when the anchor matches there, else the only pass
/// anywhere whose anchor matches. `None` when no pass or more than one matches: an edit is never
/// applied to a pass it may not mean.
pub(crate) fn find(passes: &[Pass], r: &PassRef) -> Option<usize> {
    let at = r.index as usize;
    if passes.get(at).is_some_and(|p| matches(&p.reference(at), r)) {
        return Some(at);
    }
    let mut hits = passes.iter().enumerate().filter(|(i, p)| matches(&p.reference(*i), r)).map(|(i, _)| i);
    let first = hits.next()?;
    if hits.next().is_some() {
        return None;
    }
    Some(first)
}

/// Every pass of a toolpath with the reference an edit names it by, in order.
pub fn pass_refs(t: &Toolpath) -> Vec<PassRef> {
    split(t).passes.iter().enumerate().map(|(i, p)| p.reference(i)).collect()
}

/// Which of the toolpath's moves each pass holds (the same passes as [`pass_refs`], in order):
/// for a picked move, its pass. A section between two passes belongs to neither.
pub fn pass_moves(t: &Toolpath) -> Vec<std::ops::Range<usize>> {
    let mut out: Vec<std::ops::Range<usize>> = Vec::new();
    let mut open: Option<std::ops::Range<usize>> = None;
    for (i, mv) in t.moves.iter().enumerate() {
        match &mv.kind {
            MoveKind::Rapid => out.extend(open.take()),
            MoveKind::Section { .. } | MoveKind::Compensation { .. } => {
                if let Some(r) = open.as_mut() {
                    r.end = i + 1;
                }
            }
            // As `split` does: each is a pass of its own.
            MoveKind::Cycle { .. } | MoveKind::TextEngrave { .. } | MoveKind::ProbeMove | MoveKind::Probe { .. } | MoveKind::Manual { .. } => {
                out.extend(open.take());
                out.push(i..i + 1);
            }
            MoveKind::Linear | MoveKind::Arc { .. } => match open.as_mut() {
                Some(r) => r.end = i + 1,
                None => open = Some(i..i + 1),
            },
        }
    }
    out.extend(open);
    out
}
