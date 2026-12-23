//! Running an operation's edits on a toolpath, and writing the moves back.

use solidcraft_cam_model::{
    Boundary as ModelBoundary, BoundarySeg, EditKind, Finding, FindingKind, Keep, LinkKind, Move, MoveKind, PassRef, SkipReason, Toolpath,
    ToolpathEdit, Vec3,
};

use crate::geom::{Boundary, P2, Seg, dist};
use crate::passes::{Item, Pass, Split, d3, find, split, split_moves};

/// A kept piece shorter than this is dropped (mm): too short to be worth an entry and a retract.
pub const MIN_PIECE: f64 = 0.05;

/// What the edits need to know of the operation besides the toolpath. Heights are absolute Z in
/// the toolpath's frame; feeds mm/min.
#[derive(Clone, Debug, PartialEq)]
pub struct Context {
    /// Height links rise to between passes (the operation's retract height).
    pub retract: f64,
    /// Height the toolpath starts and ends at (the operation's clearance height).
    pub clearance: f64,
    /// Top of the cut (the stock's or the operation's top): a new entry on the first level
    /// starts here.
    pub top: f64,
    /// Depth of one level, 0 when the operation cuts in one level.
    pub stepdown: f64,
    /// The operation's ramp angle (radians); `None`: the operation plunges, so a new entry does.
    pub ramp_angle: Option<f64>,
    pub plunge_feed: f64,
    pub ramp_feed: f64,
    /// The outline of each `geometry` trim boundary, by edit id, read from the design by the
    /// caller (closed loops in the toolpath frame's XY). A geometry trim with none is skipped as
    /// `boundary_unreadable`.
    pub boundaries: Vec<(String, Vec<Vec<BoundarySeg>>)>,
    /// Edits to pass over with a reason (the caller found the motion they add would gouge).
    pub skip: Vec<(String, SkipReason)>,
}

/// The edited toolpath (its findings are the strategy's plus the edits'), the moves the edits
/// made that the strategy did not (links, entries, pieces of cut moves), and the edits that were
/// applied. The caller checks `added` for gouges and collisions; when a stretch fails, it finds
/// the edit that made it by applying the edits one more at a time, and passes that edit back in
/// [`Context::skip`].
#[derive(Clone, Debug, PartialEq)]
pub struct Edited {
    pub toolpath: Toolpath,
    /// Runs of indices into the edited toolpath's moves, each a stretch of new moves.
    pub added: Vec<std::ops::Range<usize>>,
    pub applied: Vec<String>,
}

/// Runs `edits` in order on `t`. Never fails: an edit that cannot be made is skipped and named by
/// an `EditSkipped` finding, and the toolpath still comes out (George's rule). An edit list that is
/// empty, or all off, gives back `t` unchanged.
pub fn apply(t: &Toolpath, edits: &[ToolpathEdit], ctx: &Context) -> Edited {
    let live: Vec<&ToolpathEdit> = edits.iter().filter(|e| e.on).collect();
    if live.is_empty() {
        return Edited { toolpath: t.clone(), added: Vec::new(), applied: Vec::new() };
    }
    let mut s = split(t);
    // A compensated toolpath is not edited yet: an edit could split a compensation span or turn
    // its straight lead-in, and a Control profile would no longer match its centre path.
    let compensated = t.control_profile.is_some() || t.moves.iter().any(|m| matches!(m.kind, MoveKind::Compensation { .. }));
    // Probing is never edited: a trim inside an expanded cycle would leave a touch the control
    // still makes (Verify Vera, #75), and no edit of a probe toolpath is planned yet. Nor is a
    // Manual NC entry (plan "Manual NC": it has nothing to trim, and `doc` refuses edits on it).
    let probing = t.moves.iter().any(|m| matches!(m.kind, MoveKind::ProbeMove | MoveKind::Probe { .. } | MoveKind::Manual { .. }));
    let mut findings = Vec::new();
    let mut applied = Vec::new();
    let sane = [ctx.retract, ctx.clearance, ctx.top, ctx.stepdown, ctx.plunge_feed, ctx.ramp_feed].iter().all(|v| v.is_finite())
        && ctx.plunge_feed > 0.0
        && ctx.ramp_feed > 0.0
        && ctx.stepdown >= 0.0
        && ctx.ramp_angle.is_none_or(|a| a.is_finite() && a > 0.0 && a <= std::f64::consts::FRAC_PI_2);
    for e in live {
        let skip = |why: SkipReason, at: Vec3, findings: &mut Vec<Finding>| {
            findings.push(Finding { at, kind: FindingKind::EditSkipped { edit: e.id.clone(), why } });
        };
        let at = anchor_of(&e.kind, &s);
        if let Some((_, why)) = ctx.skip.iter().find(|(id, _)| *id == e.id) {
            skip(*why, at, &mut findings);
            continue;
        }
        if s.tilted || !sane || compensated || probing {
            skip(SkipReason::NotEditableHere, at, &mut findings);
            continue;
        }
        match edit_one(&mut s, e, ctx, &mut findings) {
            Ok(()) => {
                applied.push(e.id.clone());
                // Read the result back as passes, so the next edit names passes exactly as the
                // person sees them in the edited toolpath.
                let moves = write(&s, ctx);
                let (top, by) = (s.removed_top, s.removed_by.clone());
                s = split_moves(&moves);
                s.removed_top = top;
                s.removed_by = by;
            }
            Err(why) => skip(why, at, &mut findings),
        }
    }
    let mut toolpath = t.clone();
    if !applied.is_empty() {
        toolpath.moves = write(&s, ctx);
    }
    let added = new_runs(&t.moves, &toolpath.moves);
    toolpath.findings.extend(findings);
    Edited { toolpath, added, applied }
}

/// A move as exact bits, to tell the strategy's moves from new ones.
fn key(m: &Move) -> Vec<u64> {
    let mut k: Vec<u64> = m.to.iter().chain(&m.axis).map(|v| v.to_bits()).collect();
    k.push(m.feed.to_bits());
    match &m.kind {
        MoveKind::Rapid => k.push(0),
        MoveKind::Linear => k.push(1),
        MoveKind::Arc { center, normal, ccw } => {
            k.push(2 + u64::from(*ccw));
            k.extend(center.iter().chain(normal).map(|v| v.to_bits()));
        }
        MoveKind::Cycle { .. } => k.push(4),
        MoveKind::TextEngrave { .. } => k.push(5),
        MoveKind::Section { .. } => k.push(6),
        MoveKind::Compensation { side } => k.push(match side {
            None => 7,
            Some(solidcraft_cam_model::CompSide::Left) => 8,
            Some(solidcraft_cam_model::CompSide::Right) => 9,
        }),
        MoveKind::ProbeMove => k.push(10),
        MoveKind::Probe { .. } => k.push(11),
        MoveKind::Manual { .. } => k.push(12),
    }
    k
}

/// The runs of `new` that are not moves of `old` (counted, so a repeated move is new the second
/// time it is not in `old`).
fn new_runs(old: &[Move], new: &[Move]) -> Vec<std::ops::Range<usize>> {
    let mut have: std::collections::HashMap<Vec<u64>, usize> = std::collections::HashMap::new();
    for m in old {
        *have.entry(key(m)).or_default() += 1;
    }
    let mut runs: Vec<std::ops::Range<usize>> = Vec::new();
    for (i, m) in new.iter().enumerate() {
        let k = key(m);
        let fresh = match have.get_mut(&k) {
            Some(n) if *n > 0 => {
                *n -= 1;
                false
            }
            _ => true,
        };
        if fresh && !matches!(m.kind, MoveKind::Section { .. }) {
            match runs.last_mut() {
                Some(r) if r.end == i => r.end = i + 1,
                _ => runs.push(i..i + 1),
            }
        }
    }
    runs
}

/// Where a skipped edit is shown: the pass it names, else the first point of its boundary, else
/// the toolpath's first pass.
fn anchor_of(k: &EditKind, s: &Split) -> Vec3 {
    let pass = |r: &PassRef| r.start;
    let first = s.passes.first().map_or([0.0; 3], Pass::start);
    match k {
        EditKind::Trim { boundary: ModelBoundary::Drawn { loops }, .. } => loops
            .iter()
            .flatten()
            .next()
            .map(|b| match b {
                BoundarySeg::Line { a, .. } => [a[0], a[1], first[2]],
                BoundarySeg::Arc { center, .. } => [center[0], center[1], first[2]],
            })
            .unwrap_or(first),
        EditKind::Trim { .. } => first,
        EditKind::DeletePasses { passes } => passes.first().map_or(first, pass),
        EditKind::DeleteSpan { pass: p, .. }
        | EditKind::Split { pass: p, .. }
        | EditKind::Reverse { pass: p }
        | EditKind::MovePass { pass: p, .. }
        | EditKind::Lead { pass: p, .. } => pass(p),
        EditKind::Link { after, .. } => pass(after),
        EditKind::Other => first,
    }
}

fn found(s: &Split, r: &PassRef) -> Result<usize, SkipReason> {
    find(&s.passes, r).ok_or(SkipReason::PassNotFound)
}

fn edit_one(s: &mut Split, e: &ToolpathEdit, ctx: &Context, findings: &mut Vec<Finding>) -> Result<(), SkipReason> {
    let id = &e.id;
    match &e.kind {
        EditKind::Trim { boundary, keep, z_min, z_max } => {
            let loops = match boundary {
                ModelBoundary::Drawn { loops } => loops.clone(),
                ModelBoundary::Geometry { .. } => {
                    ctx.boundaries.iter().find(|(e, _)| e == id).map(|(_, l)| l.clone()).ok_or(SkipReason::BoundaryUnreadable)?
                }
            };
            let b = boundary_of(&loops).ok_or(SkipReason::BoundaryUnreadable)?;
            trim(s, id, &b, *keep, *z_min, *z_max, findings)
        }
        EditKind::DeletePasses { passes } => {
            let mut idx = Vec::with_capacity(passes.len());
            for r in passes {
                idx.push(found(s, r)?);
            }
            idx.sort_unstable();
            idx.dedup();
            if idx.len() == s.passes.iter().filter(|p| p.has_cut()).count() {
                return Err(SkipReason::LeftNothing);
            }
            let mut removed = Vec::new();
            for i in idx.into_iter().rev() {
                removed.push(s.passes.remove(i));
                if let Some(next) = s.passes.get_mut(i) {
                    next.changed_by = Some(id.clone());
                }
            }
            removed.reverse();
            for p in &removed {
                left_uncut(findings, &mut s.removed_top, id, &[(p.items.clone(), p.length())]);
            }
            Ok(())
        }
        EditKind::DeleteSpan { pass, from, to } => {
            let i = found(s, pass)?;
            let a = locate(&s.passes[i], *from).ok_or(SkipReason::PassNotFound)?;
            let b = locate(&s.passes[i], *to).ok_or(SkipReason::PassNotFound)?;
            let (a, b) = if a <= b { (a, b) } else { (b, a) };
            let p = s.passes.remove(i);
            let (before, _) = cut_at(&p.items, a);
            let (upto_b, after) = cut_at(&p.items, b);
            let a_in = if a.0 == b.0 { (a.0, if b.1 > 1e-12 { a.1 / b.1 } else { 0.0 }) } else { a };
            let (_, gone) = cut_at(&upto_b, a_in);
            let gone_len: f64 = gone.iter().map(Item::length).sum();
            left_uncut(findings, &mut s.removed_top, id, &[(gone, gone_len)]);
            let mut put = Vec::new();
            if length_of(&before) >= MIN_PIECE {
                put.push(Pass { items: before, changed_by: Some(id.clone()), ..p.clone() });
            }
            if length_of(&after) >= MIN_PIECE {
                put.push(piece_pass(&p, after, id));
            }
            if put.is_empty() && !s.passes.iter().any(Pass::has_cut) {
                s.passes.insert(i, p);
                return Err(SkipReason::LeftNothing);
            }
            for (k, q) in put.into_iter().enumerate() {
                s.passes.insert(i + k, q);
            }
            Ok(())
        }
        EditKind::Split { pass, at } => {
            let i = found(s, pass)?;
            let p = &s.passes[i];
            if p.items.iter().any(|it| matches!(it, Item::Whole { .. })) {
                return Err(SkipReason::NotEditableHere);
            }
            let a = locate(p, *at).ok_or(SkipReason::PassNotFound)?;
            let (first, second) = cut_at(&p.items, a);
            if length_of(&first) < MIN_PIECE || length_of(&second) < MIN_PIECE {
                return Err(SkipReason::NotEditableHere);
            }
            let p = s.passes.remove(i);
            let tail = piece_pass(&p, second, id);
            s.passes.insert(i, Pass { items: first, changed_by: Some(id.clone()), ..p });
            s.passes.insert(i + 1, tail);
            Ok(())
        }
        EditKind::Reverse { pass } => {
            let i = found(s, pass)?;
            let p = &s.passes[i];
            if p.items.iter().any(|it| matches!(it, Item::Whole { .. })) {
                return Err(SkipReason::NotEditableHere);
            }
            // The pass's own way in and out straight up and down are dropped: a reversed pass gets a
            // new entry, and the link lifts it at the end.
            let vertical = |i: &Item| matches!(i, Item::Feed { seg, .. } if seg.length() <= 1e-9);
            let body: Vec<&Item> = {
                let mut b: Vec<&Item> = p.items.iter().collect();
                while b.iter().find(|i| !matches!(i, Item::Section(_))).is_some_and(|i| vertical(i)) {
                    if let Some(at) = b.iter().position(|i| !matches!(i, Item::Section(_))) {
                        b.remove(at);
                    }
                }
                while b.last().is_some_and(|i| vertical(i)) {
                    b.pop();
                }
                b
            };
            let mut items: Vec<Item> = body
                .into_iter()
                .rev()
                .map(|it| match it {
                    Item::Feed { seg, z0, z1, feed } => Item::Feed { seg: seg.reversed(), z0: *z1, z1: *z0, feed: *feed },
                    other => other.clone(),
                })
                .collect();
            // Sections name what follows them: keep them in front.
            let (mut secs, cut): (Vec<Item>, Vec<Item>) = items.drain(..).partition(|i| matches!(i, Item::Section(_)));
            secs.extend(cut);
            let old = s.passes.remove(i);
            let mut q = piece_pass(&old, secs, id);
            q.link_out = old.link_out;
            s.passes.insert(i, q);
            Ok(())
        }
        EditKind::MovePass { pass, before } => {
            let i = found(s, pass)?;
            let j = match before {
                Some(r) => Some(found(s, r)?),
                None => None,
            };
            if j == Some(i) {
                return Ok(());
            }
            let mut p = s.passes.remove(i);
            p.changed_by = Some(id.clone());
            let at = match j {
                Some(j) if j > i => j - 1,
                Some(j) => j,
                None => s.passes.len(),
            };
            if cuts_uncleared(&s.passes[..at], &p, &s.passes[at..], ctx) {
                s.passes.insert(i, p);
                return Err(SkipReason::CutsUnclearedLevel);
            }
            s.passes.insert(at, p);
            if let Some(next) = s.passes.get_mut(at + 1) {
                next.changed_by = Some(id.clone());
            }
            Ok(())
        }
        EditKind::Link { after, link } => {
            let i = found(s, after)?;
            if i + 1 >= s.passes.len() {
                return Err(SkipReason::NotEditableHere);
            }
            // Staying down waits for the check against the stock left uncut (plan, Vera on #39).
            if matches!(link, LinkKind::StayDown) {
                return Err(SkipReason::NotEditableHere);
            }
            if let LinkKind::Height { z } = link {
                let need = s.passes[i].end()[2].max(s.passes[i + 1].start()[2]);
                if *z < need {
                    return Err(SkipReason::NotEditableHere);
                }
            }
            s.passes[i].link_out = Some(*link);
            s.passes[i + 1].changed_by = Some(id.clone());
            Ok(())
        }
        // Leads come in their own step of the plan, with the gouge check on what they add; an
        // edit kind from a newer file is not known here.
        EditKind::Lead { .. } | EditKind::Other => Err(SkipReason::NotEditableHere),
    }
}

/// A pass put between `before` and `after` cuts some level before the level above it is
/// cleared there: a higher pass it overlaps comes after it, or a deeper pass it overlaps comes
/// before it.
fn cuts_uncleared(before: &[Pass], p: &Pass, after: &[Pass], ctx: &Context) -> bool {
    let (lo, hi) = xy_box(p);
    let overlaps = |q: &Pass| {
        let (qlo, qhi) = xy_box(q);
        lo[0] <= qhi[0] && qlo[0] <= hi[0] && lo[1] <= qhi[1] && qlo[1] <= hi[1]
    };
    let cuts_below_top = |q: &Pass| q.low() < ctx.top - 1e-9;
    after.iter().any(|q| q.low() > p.low() + 1e-6 && cuts_below_top(q) && overlaps(q))
        || before.iter().any(|q| q.low() < p.low() - 1e-6 && cuts_below_top(p) && overlaps(q))
}

fn xy_box(p: &Pass) -> (P2, P2) {
    let mut lo = [f64::INFINITY; 2];
    let mut hi = [f64::NEG_INFINITY; 2];
    for it in &p.items {
        let (a, b) = match it {
            Item::Feed { seg, .. } => crate::geom::bbox(seg),
            Item::Whole { mv, from } => ([mv.to[0].min(from[0]), mv.to[1].min(from[1])], [mv.to[0].max(from[0]), mv.to[1].max(from[1])]),
            Item::Section(_) => continue,
        };
        lo = [lo[0].min(a[0]), lo[1].min(a[1])];
        hi = [hi[0].max(b[0]), hi[1].max(b[1])];
    }
    (lo, hi)
}

/// A new pass made of `items` cut from `p`: it needs a new entry and a new link.
fn piece_pass(p: &Pass, items: Vec<Item>, edit: &str) -> Pass {
    let from = items.iter().find_map(Item::start3).unwrap_or(p.from);
    Pass { items, from, link: Vec::new(), after: None, origin: p.origin, own_entry: false, link_out: None, changed_by: Some(edit.to_string()) }
}

fn length_of(items: &[Item]) -> f64 {
    items.iter().map(Item::length).sum()
}

/// A place along a pass: item index and parameter on it.
type Place = (usize, f64);

/// The place on `p` nearest `q` (XY and Z), when it is within 0.01 mm of the pass.
fn locate(p: &Pass, q: Vec3) -> Option<Place> {
    let mut best: Option<(f64, Place)> = None;
    for (i, it) in p.items.iter().enumerate() {
        if let Item::Feed { seg, z0, z1, .. } = it {
            let t = nearest_param(seg, [q[0], q[1]]);
            let at = seg.point(t);
            let z = z0 + (z1 - z0) * t;
            let d = d3([at[0], at[1], z], q);
            if best.is_none_or(|(bd, _)| d < bd) {
                best = Some((d, (i, t)));
            }
        }
    }
    best.and_then(|(d, place)| (d <= 0.01).then_some(place))
}

fn nearest_param(s: &Seg, q: P2) -> f64 {
    match *s {
        Seg::Line { a, b } => {
            let d = [b[0] - a[0], b[1] - a[1]];
            let len2 = d[0] * d[0] + d[1] * d[1];
            if len2 <= 1e-24 { 0.0 } else { (((q[0] - a[0]) * d[0] + (q[1] - a[1]) * d[1]) / len2).clamp(0.0, 1.0) }
        }
        Seg::Arc { c, a0, sweep, .. } => {
            let ang = (q[1] - c[1]).atan2(q[0] - c[0]);
            let tau = std::f64::consts::TAU;
            let along = if sweep > 0.0 { (ang - a0).rem_euclid(tau) } else { (a0 - ang).rem_euclid(tau) };
            let span = sweep.abs();
            if along <= span {
                along / span
            } else if (along - span) < (tau - along) {
                1.0
            } else {
                0.0
            }
        }
    }
}

/// `items` cut in two at `at`.
fn cut_at(items: &[Item], at: Place) -> (Vec<Item>, Vec<Item>) {
    let (i, t) = at;
    let mut a: Vec<Item> = items[..i.min(items.len())].to_vec();
    let mut b = Vec::new();
    if let Some(it) = items.get(i) {
        match it {
            Item::Feed { seg, z0, z1, feed } => {
                let zt = z0 + (z1 - z0) * t;
                if t > 1e-12 {
                    a.push(Item::Feed { seg: seg.piece(0.0, t), z0: *z0, z1: zt, feed: *feed });
                }
                if t < 1.0 - 1e-12 {
                    b.push(Item::Feed { seg: seg.piece(t, 1.0), z0: zt, z1: *z1, feed: *feed });
                }
            }
            other => b.push(other.clone()),
        }
        b.extend(items[i + 1..].iter().cloned());
    }
    (a, b)
}

/// One `EditLeftUncut` per height for the stretches an edit removed: at the middle of the longest
/// stretch there, with their total length.
fn left_uncut(findings: &mut Vec<Finding>, top: &mut Option<f64>, edit: &str, removed: &[(Vec<Item>, f64)]) {
    let mut by_level: Vec<(f64, f64, f64, Vec3)> = Vec::new(); // (z, total, longest, at)
    for (items, _) in removed {
        // Along the floor: a straight plunge or lift adds nothing; a hole or text counts whole.
        let floor: f64 = items
            .iter()
            .map(|i| match i {
                Item::Feed { seg, .. } => seg.length(),
                other => other.length(),
            })
            .sum();
        let len = &floor;
        if *len < MIN_PIECE {
            continue;
        }
        let Some(mid) = middle(items) else { continue };
        let z = items.iter().filter_map(Item::low).fold(f64::INFINITY, f64::min);
        let hi = items.iter().filter_map(Item::start3).chain(items.iter().filter_map(Item::end3)).map(|p| p[2]).fold(z, f64::max);
        *top = Some(top.map_or(hi, |t| t.max(hi)));
        match by_level.iter_mut().find(|l| (l.0 - z).abs() <= 1e-6) {
            Some(l) => {
                l.1 += len;
                if *len > l.2 {
                    l.2 = *len;
                    l.3 = mid;
                }
            }
            None => by_level.push((z, *len, *len, mid)),
        }
    }
    for (_, total, _, at) in by_level {
        findings.push(Finding { at, kind: FindingKind::EditLeftUncut { edit: edit.to_string(), length: total } });
    }
}

/// The point halfway along `items`.
fn middle(items: &[Item]) -> Option<Vec3> {
    let half = length_of(items) / 2.0;
    let mut done = 0.0;
    for it in items {
        let l = it.length();
        if done + l >= half && l > 0.0 {
            return Some(match it {
                Item::Feed { seg, z0, z1, .. } => {
                    let t = ((half - done) / l).clamp(0.0, 1.0);
                    let p = seg.point(t);
                    [p[0], p[1], z0 + (z1 - z0) * t]
                }
                other => other.end3()?,
            });
        }
        done += l;
    }
    items.iter().find_map(Item::end3)
}

fn boundary_of(loops: &[Vec<BoundarySeg>]) -> Option<Boundary> {
    let mut segs = Vec::new();
    for l in loops {
        for b in l {
            let s = match *b {
                BoundarySeg::Line { a, b } => Seg::Line { a, b },
                BoundarySeg::Arc { center, radius, start, sweep } => Seg::Arc { c: center, r: radius, a0: start, sweep },
            };
            let ok = match s {
                Seg::Line { a, b } => a.iter().chain(&b).all(|v| v.is_finite()),
                Seg::Arc { c, r, a0, sweep } => c.iter().all(|v| v.is_finite()) && r.is_finite() && r > 0.0 && a0.is_finite() && sweep.is_finite(),
            };
            if !ok {
                return None;
            }
            segs.push(s);
        }
    }
    (!segs.is_empty()).then(|| Boundary::new(segs))
}

fn in_band(z: f64, lo: Option<f64>, hi: Option<f64>) -> bool {
    lo.is_none_or(|l| z >= l - 1e-9) && hi.is_none_or(|h| z <= h + 1e-9)
}

#[allow(clippy::too_many_arguments)]
fn trim(
    s: &mut Split,
    id: &str,
    b: &Boundary,
    keep: Keep,
    z_min: Option<f64>,
    z_max: Option<f64>,
    findings: &mut Vec<Finding>,
) -> Result<(), SkipReason> {
    let wanted = |p: P2| b.contains(p) == (keep == Keep::Inside);
    let mut out: Vec<Pass> = Vec::new();
    let mut removed: Vec<(Vec<Item>, f64)> = Vec::new();
    let mut changed = false;
    for p in &s.passes {
        // Runs of kept items; a new run starts after anything removed.
        let mut runs: Vec<(bool, Vec<Item>)> = vec![(true, Vec::new())];
        let mut gone: Vec<Item> = Vec::new();
        let mut cut_any = false;
        let mut push_kept = |runs: &mut Vec<(bool, Vec<Item>)>, gone: &mut Vec<Item>, it: Item| {
            if !gone.is_empty() {
                let g = std::mem::take(gone);
                let l = length_of(&g);
                removed.push((g, l));
                runs.push((false, Vec::new()));
            }
            if let Some(r) = runs.last_mut() {
                r.1.push(it);
            }
        };
        for it in &p.items {
            match it {
                // A move belongs to the level it reaches down to.
                Item::Feed { seg, z0, z1, feed } if in_band(z0.min(*z1), z_min, z_max) => {
                    let mut ts = vec![0.0];
                    ts.extend(b.cuts(seg));
                    ts.push(1.0);
                    for w in ts.windows(2) {
                        let (ta, tb) = (w[0], w[1]);
                        let piece = seg.piece(ta, tb);
                        let za = z0 + (z1 - z0) * ta;
                        let zb = z0 + (z1 - z0) * tb;
                        let sub = Item::Feed { seg: piece, z0: za, z1: zb, feed: *feed };
                        if wanted(piece.point(0.5)) {
                            push_kept(&mut runs, &mut gone, sub);
                        } else {
                            cut_any = true;
                            gone.push(sub);
                        }
                    }
                }
                Item::Whole { mv, .. } if in_band(it.low().unwrap_or(mv.to[2]), z_min, z_max) => {
                    let keep_it = wanted([mv.to[0], mv.to[1]]);
                    if let MoveKind::TextEngrave { strokes, .. } = &mv.kind
                        && strokes.iter().any(|st| wanted([st.to[0], st.to[1]]) != keep_it)
                    {
                        findings
                            .push(Finding { at: mv.to, kind: FindingKind::EditSkipped { edit: id.to_string(), why: SkipReason::NotEditableHere } });
                    }
                    if keep_it {
                        push_kept(&mut runs, &mut gone, it.clone());
                    } else {
                        cut_any = true;
                        gone.push(it.clone());
                    }
                }
                other => push_kept(&mut runs, &mut gone, other.clone()),
            }
        }
        if !gone.is_empty() {
            let l = length_of(&gone);
            removed.push((gone, l));
        }
        if !cut_any {
            out.push(p.clone());
            continue;
        }
        changed = true;
        for (k, (first, items)) in runs.into_iter().enumerate() {
            let l = length_of(&items);
            if !items.iter().any(|i| !matches!(i, Item::Section(_))) {
                continue;
            }
            if l < MIN_PIECE && !items.iter().any(|i| matches!(i, Item::Whole { .. })) {
                removed.push((items, l));
                continue;
            }
            if k == 0 && first {
                out.push(Pass { items, changed_by: Some(id.to_string()), ..p.clone() });
            } else {
                out.push(piece_pass(p, items, id));
            }
        }
    }
    if !changed {
        return Ok(());
    }
    if !out.iter().any(Pass::has_cut) {
        return Err(SkipReason::LeftNothing);
    }
    s.passes = out;
    left_uncut(findings, &mut s.removed_top, id, &removed);
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// Writing the moves back

struct Out {
    moves: Vec<Move>,
    pos: Option<Vec3>,
}

const Z: Vec3 = [0.0, 0.0, 1.0];

impl Out {
    fn rapid(&mut self, to: Vec3) {
        if self.pos.is_some_and(|p| d3(p, to) <= 1e-9) {
            return;
        }
        self.moves.push(Move { role: solidcraft_cam_model::MoveRole::Auto, kind: MoveKind::Rapid, to, axis: Z, feed: 0.0 });
        self.pos = Some(to);
    }

    fn line(&mut self, to: Vec3, feed: f64) {
        if self.pos.is_some_and(|p| d3(p, to) <= 1e-9) {
            return;
        }
        self.moves.push(Move { role: solidcraft_cam_model::MoveRole::Auto, kind: MoveKind::Linear, to, axis: Z, feed });
        self.pos = Some(to);
    }

    fn feed_item(&mut self, seg: &Seg, z0: f64, z1: f64, feed: f64) {
        let e = seg.end();
        let to = [e[0], e[1], z1];
        match *seg {
            Seg::Arc { c, sweep, r, .. } if r * sweep.abs() >= MIN_ARC_CHORD && (dist(seg.start(), e) >= MIN_ARC_CHORD || sweep.abs() >= 6.0) => {
                self.moves.push(Move {
                    role: solidcraft_cam_model::MoveRole::Auto,
                    kind: MoveKind::Arc { center: [c[0], c[1], z0], normal: Z, ccw: sweep > 0.0 },
                    to,
                    axis: Z,
                    feed,
                });
                self.pos = Some(to);
            }
            _ => self.line(to, feed),
        }
    }

    fn item(&mut self, it: &Item) {
        match it {
            Item::Feed { seg, z0, z1, feed } => self.feed_item(seg, *z0, *z1, *feed),
            Item::Whole { mv, .. } => {
                self.moves.push(mv.clone());
                self.pos = Some(mv.to);
            }
            Item::Section(mv) => {
                let mut m = mv.clone();
                if let Some(p) = self.pos {
                    m.to = p;
                }
                self.moves.push(m);
            }
        }
    }
}

/// How far (mm) over the top of the cut a rapid's end still counts as down in it.
const IN_THE_CUT: f64 = 0.51;

impl Out {
    /// A rapid of the strategy's to `to`. The strategies rapid down over floor the passes before
    /// have cleared; with one of those edited (not `whole`) that floor may still be stock, so
    /// down in the cut it is fed from the retract height (Verify Vera, 2026-12-23). A strategy
    /// without depths has one height for all three and never rapids down over its own floor.
    fn strategy_rapid(&mut self, to: Vec3, ctx: &Context, whole: bool) {
        let depths = ctx.retract > ctx.top || ctx.clearance > ctx.top;
        let goes_down = self.pos.is_none_or(|p| to[2] < p[2] - 1e-9);
        if whole || !depths || !goes_down || to[2] >= ctx.top + IN_THE_CUT {
            self.rapid(to);
            return;
        }
        let from = ctx.retract.max(ctx.top + IN_THE_CUT);
        let from = self.pos.map_or(from, |p| from.min(p[2])).max(to[2]);
        self.rapid([to[0], to[1], from]);
        self.line(to, ctx.plunge_feed);
    }
}

/// Arcs shorter than this (chord or length, mm) are written as lines, as the strategies do.
pub const MIN_ARC_CHORD: f64 = 0.005;

/// The moves of the edited passes: the strategy's own links where two passes are still the
/// neighbours they were, new links and entries elsewhere.
fn write(s: &Split, ctx: &Context) -> Vec<Move> {
    let mut o = Out { moves: Vec::new(), pos: None };
    // Whether every pass so far is the strategy's own, in its place and entered as it was.
    let mut whole = true;
    for (k, p) in s.passes.iter().enumerate() {
        let prev = k.checked_sub(1).and_then(|j| s.passes.get(j));
        let below_removed = s.removed_top.is_some_and(|t| p.low() <= t + 1e-9);
        let untouched_link = p.own_entry
            && !below_removed
            && p.changed_by.is_none()
            && match prev {
                None => p.after.is_none(),
                Some(q) => p.after == Some(q.origin) && q.link_out.is_none() && q.changed_by.is_none(),
            };
        if untouched_link {
            if k == 0 {
                for m in &s.head {
                    o.moves.push(m.clone());
                    o.pos = Some(m.to);
                }
            }
            for m in &p.link {
                if !whole && m.kind == MoveKind::Rapid {
                    o.strategy_rapid(m.to, ctx, whole);
                    continue;
                }
                o.moves.push(m.clone());
                if !matches!(m.kind, MoveKind::Section { .. }) {
                    o.pos = Some(m.to);
                }
            }
        } else {
            whole = false;
            link_into(&mut o, s, k, prev, ctx, below_removed);
        }
        whole &= p.origin == k && p.changed_by.is_none();
        for it in &p.items {
            o.item(it);
        }
    }
    let last_untouched = s.passes.last().is_some_and(|p| p.changed_by.is_none() && p.link_out.is_none() && p.origin + 1 == count_origin(s));
    if last_untouched {
        o.moves.extend(s.tail.iter().cloned());
    } else if let Some(p) = o.pos {
        o.rapid([p[0], p[1], ctx.clearance.max(p[2])]);
    }
    o.moves
}

fn count_origin(s: &Split) -> usize {
    s.passes.iter().map(|p| p.origin + 1).max().unwrap_or(0)
}

/// A new link from where the tool is to pass `k`, and its entry when it lost its own.
fn link_into(o: &mut Out, s: &Split, k: usize, prev: Option<&Pass>, ctx: &Context, high: bool) {
    let p = &s.passes[k];
    let Some(first) = p.items.iter().find(|i| !matches!(i, Item::Section(_))) else { return };
    // Where the cut starts, and the point the link must reach before it.
    let cut_start = first.start3().unwrap_or(p.from);
    let target = if p.own_entry || matches!(first, Item::Whole { .. }) { p.from } else { cut_start };
    let height = match prev.and_then(|q| q.link_out) {
        Some(LinkKind::Clearance) => ctx.clearance,
        Some(LinkKind::Height { z }) => z,
        Some(LinkKind::StayDown) => f64::NAN,
        Some(LinkKind::Retract) | None => {
            if o.pos.is_none() || high {
                ctx.clearance
            } else {
                ctx.retract
            }
        }
    };
    match o.pos {
        None => {
            o.rapid([target[0], target[1], ctx.clearance.max(target[2])]);
        }
        Some(at) if height.is_nan() => {
            // Stay down: straight across at the next cut's feed, then on to where it starts.
            let f = match first {
                Item::Feed { feed, .. } => *feed,
                _ => ctx.plunge_feed,
            };
            o.line([target[0], target[1], at[2]], f);
            o.line(if p.own_entry { target } else { cut_start }, f);
            return;
        }
        Some(at) => {
            let up = height.max(at[2]).max(target[2].min(height));
            o.rapid([at[0], at[1], up]);
            o.rapid([target[0], target[1], up]);
        }
    }
    // Sections that rode with the old link stay ahead of the pass.
    for m in p.link.iter().filter(|m| matches!(m.kind, MoveKind::Section { .. })) {
        o.item(&Item::Section(m.clone()));
    }
    if p.own_entry || matches!(first, Item::Whole { .. }) {
        if let Some(at) = o.pos
            && target[2] <= at[2] + 1e-9
        {
            o.strategy_rapid(target, ctx, false);
        } else {
            o.line(target, ctx.plunge_feed);
        }
        return;
    }
    entry(o, p, cut_start, ctx);
}

/// Whether the feed moves written so far cut, at height `z`, along every point of `path` (each
/// point within 1e-6 mm of a flat feed move at `z`): only then has the level above cleared the
/// way for a ramp that starts at `z` (Verify Vera on #39: checked on the move list, never
/// assumed). Points every 0.1 mm and at every piece's ends.
fn level_cut_along(moves: &[Move], z: f64, path: &[Seg]) -> bool {
    let mut flat: Vec<Seg> = Vec::new();
    let mut at: Option<Vec3> = None;
    for m in moves {
        if let Some(p) = at
            && (p[2] - z).abs() <= 1e-6
            && (m.to[2] - z).abs() <= 1e-6
        {
            match &m.kind {
                MoveKind::Linear => flat.push(Seg::Line { a: [p[0], p[1]], b: [m.to[0], m.to[1]] }),
                MoveKind::Arc { center, normal, ccw } if normal[0] == 0.0 && normal[1] == 0.0 => {
                    let c = [center[0], center[1]];
                    let r = dist(c, [p[0], p[1]]);
                    let a0 = (p[1] - c[1]).atan2(p[0] - c[0]);
                    let a1 = (m.to[1] - c[1]).atan2(m.to[0] - c[0]);
                    let ccw = *ccw == (normal[2] > 0.0);
                    let tau = std::f64::consts::TAU;
                    let mut sw = if ccw { (a1 - a0).rem_euclid(tau) } else { -(a0 - a1).rem_euclid(tau) };
                    if sw.abs() <= 1e-12 {
                        sw = if ccw { tau } else { -tau };
                    }
                    flat.push(Seg::Arc { c, r, a0, sweep: sw });
                }
                _ => {}
            }
        }
        if !matches!(m.kind, MoveKind::Section { .. }) {
            at = Some(m.to);
        }
    }
    if flat.is_empty() {
        return false;
    }
    let near = |q: P2| flat.iter().any(|f| dist(f.point(nearest_param(f, q)), q) <= 1e-6);
    path.iter().all(|sg| {
        let n = ((sg.length() / 0.1).ceil() as usize).clamp(1, 100_000);
        (0..=n).all(|i| near(sg.point(i as f64 / n as f64)))
    })
}

/// The XY pieces the ramp from `z_hi` to `z_lo` walks along `path` (forward, back, ...).
fn walk_path(path: &[Seg], z_lo: f64, z_hi: f64, ctx: &Context) -> Vec<Seg> {
    let Some(angle) = ctx.ramp_angle else { return path.to_vec() };
    let run = (z_hi - z_lo) / angle.tan();
    let total: f64 = path.iter().map(Seg::length).sum();
    if !(run.is_finite() && total > 0.0) {
        return path.to_vec();
    }
    // Back and forth covers the path itself; more than one leg needs the whole path.
    if run >= total {
        return path.to_vec();
    }
    let mut out = Vec::new();
    let mut done = 0.0;
    for sg in path {
        let l = sg.length();
        if done + l >= run {
            out.push(sg.piece(0.0, if l > 0.0 { ((run - done) / l).clamp(0.0, 1.0) } else { 1.0 }));
            break;
        }
        out.push(*sg);
        done += l;
    }
    out
}

/// A new entry for a pass that lost its own: down to the level above at the plunge feed (or by
/// rapid to the retract height first), then a ramp along the pass's own path at the operation's
/// ramp angle, back and forth when the pass is shorter than the ramp, and back along it to where
/// the cut starts. With no ramp angle the operation plunges, and so does this.
fn entry(o: &mut Out, p: &Pass, start: Vec3, ctx: &Context) {
    let z_lo = start[2];
    let Some(at) = o.pos else { return };
    let path: Vec<Seg> = p
        .items
        .iter()
        .filter_map(|i| match i {
            Item::Feed { seg, .. } => Some(*seg),
            _ => None,
        })
        .collect();
    let total: f64 = path.iter().map(Seg::length).sum();
    // Start from the level above only where it is cut along this whole path already; else from
    // the top.
    let above = (z_lo + ctx.stepdown).min(ctx.top);
    let z_hi = if ctx.stepdown > 0.0 && above < ctx.top - 1e-9 && level_cut_along(&o.moves, above, &walk_path(&path, z_lo, above, ctx)) {
        above
    } else {
        ctx.top
    }
    .max(z_lo);
    let r = ctx.retract.max(z_hi);
    if at[2] > r + 1e-9 {
        o.rapid([start[0], start[1], r]);
    }
    let ramp = match ctx.ramp_angle {
        Some(a) if z_hi - z_lo > 1e-9 && total >= MIN_PIECE => Some(a),
        _ => None,
    };
    let Some(angle) = ramp else {
        o.line(start, ctx.plunge_feed);
        return;
    };
    o.line([start[0], start[1], z_hi], ctx.plunge_feed);
    let run = (z_hi - z_lo) / angle.tan();
    // Walk the path forward, then back, ... until `run` is covered, going down as it goes.
    let mut done = 0.0;
    let mut forward = true;
    let mut guard = 0usize;
    let mut trail: Vec<Seg> = Vec::new(); // the pieces walked on the last leg, to return along
    'walk: loop {
        trail.clear();
        let leg: Vec<Seg> = if forward { path.clone() } else { path.iter().rev().map(Seg::reversed).collect() };
        for sg in leg {
            let l = sg.length();
            let z0 = z_hi - (z_hi - z_lo) * (done / run).min(1.0);
            if done + l >= run - 1e-12 {
                let t = if l > 0.0 { ((run - done) / l).clamp(0.0, 1.0) } else { 1.0 };
                let piece = sg.piece(0.0, t);
                o.feed_item(&piece, z0, z_lo, ctx.ramp_feed);
                trail.push(piece);
                break 'walk;
            }
            done += l;
            let z1 = z_hi - (z_hi - z_lo) * (done / run);
            o.feed_item(&sg, z0, z1, ctx.ramp_feed);
            trail.push(sg);
        }
        forward = !forward;
        guard += 1;
        if guard > 10_000 {
            break;
        }
    }
    // Back to where the cut starts, at its height: along the last leg reversed, then (when that
    // leg ran backwards) nothing more; when it ran forwards, it ends at the start.
    let back: Vec<Seg> = trail.iter().rev().map(Seg::reversed).collect();
    let feed = p
        .items
        .iter()
        .find_map(|i| match i {
            Item::Feed { feed, .. } => Some(*feed),
            _ => None,
        })
        .unwrap_or(ctx.ramp_feed);
    if forward {
        for sg in &back {
            o.feed_item(sg, z_lo, z_lo, feed);
        }
    } else {
        // The last leg ran backwards from the end: the start is further along it.
        let rest: Vec<Seg> = {
            let leg: Vec<Seg> = path.iter().rev().map(Seg::reversed).collect();
            let walked = trail.len();
            let mut r = Vec::new();
            if let (Some(last), Some(full)) = (trail.last(), leg.get(walked.saturating_sub(1))) {
                let lt = last.length();
                let fl = full.length();
                if fl > 0.0 && lt < fl - 1e-12 {
                    r.push(full.piece(lt / fl, 1.0));
                }
            }
            r.extend(leg.iter().skip(walked).copied());
            r
        };
        for sg in &rest {
            o.feed_item(sg, z_lo, z_lo, feed);
        }
    }
    o.line(start, feed);
}
