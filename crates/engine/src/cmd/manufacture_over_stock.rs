//! A 2D operation's moves between cuts, kept over the stock really standing where it runs. The
//! form's own heights start .400 and .200 in over the part, so with raw stock left over the part
//! (nothing faced it yet) the moves between two pockets ran through it at rapid. The one place
//! every such operation is lifted, whoever set its heights: up only, on the finished moves, so
//! what is cut never changes. The retract goes over the conservative in-process stock under the
//! operation's own moves; the clearance goes over the setup's whole raw stock, since the next
//! operation of the same tool crosses at it. Fern's form shows the same numbers through
//! [`retract_over`] and [`clearance_over`].

use solidcraft_doc::manufacture::Manufacture;
use solidcraft_doc::manufacture::model::{Finding, FindingKind, Move, MoveKind, Operation, OperationKind, Passes, Stock, Strategy};

use super::manufacture_surface::{PLUNGE_FROM, StockTops};
use solidcraft_cam_toolpath::drill::DEFAULT_RETRACT_ABOVE;

/// How far (mm) a lifted retract is over the stock left: .2 in, as the form's own over the part.
const RETRACT_OVER: f64 = 5.08;

/// How far (mm) the clearance is at least over the raw stock: .4 in, as the form's own.
const CLEARANCE_OVER: f64 = 10.16;

/// The least (mm) a move between cuts may be over the stock as read, whatever its skin.
const LEAST_OVER: f64 = 0.25;

/// Two heights this close (mm) are the same.
const SAME: f64 = 1e-3;

/// The most points of the cutting moves the first pass's depth is read at.
const MAX_CUT_SAMPLES: usize = 2000;

/// The retract over stock standing to `standing`.
pub(crate) fn retract_over(standing: f64) -> f64 {
    standing + RETRACT_OVER
}

/// The least clearance over raw stock with its top at `raw_top`.
pub(crate) fn clearance_over(raw_top: f64) -> f64 {
    raw_top + CLEARANCE_OVER
}

/// How far (mm) under [`clearance_over`] the way in and out may be left as it is: .010 in. A
/// clearance moved by a few thousandths looks like noise (Iggy, 2026-12-23).
const CLEAR_ENOUGH: f64 = 0.254;

/// Which rapids of an operation run between its cuts, and the heights they were made from.
pub(crate) struct Links {
    /// Rapids over this are between cuts; under it they are inside what the operation has cut.
    pub floor: f64,
    /// The operation's own top and retract, which raw stock may stand over. `None` for one that
    /// starts over the raw stock's top by itself: checked, without reading the stock left.
    pub heights: Option<(f64, f64)>,
}

/// The [`Links`] of the strategies lifted here; `None` for the others: a probe moves at its
/// clearance over the raw stock, and the 3D strategies have their own.
pub(crate) fn links(strategy: &Strategy) -> Option<Links> {
    Some(match strategy {
        Strategy::Face { passes, .. }
        | Strategy::Contour2d { passes, .. }
        | Strategy::Pocket2d { passes, .. }
        | Strategy::Adaptive2d { passes, .. }
        | Strategy::Slot { passes, .. }
        | Strategy::Trace { passes, .. }
        // A retract typed at the top itself is one too.
        | Strategy::Scribe { passes, .. } => Links { floor: passes.top - 2.0 * SAME, heights: Some((passes.top, passes.retract_height)) },
        // Between its passes a bore's tool goes back to the middle at its own top, inside the hole.
        Strategy::Bore { passes, .. } => Links { floor: passes.top, heights: Some((passes.top, passes.retract_height)) },
        // With no top of its own it starts from its holes', which `strategy_toolpath` knows.
        Strategy::ThreadMill { top, .. } => {
            let top = top.unwrap_or(f64::NEG_INFINITY);
            Links { floor: top, heights: Some((top, top + DEFAULT_RETRACT_ABOVE)) }
        }
        Strategy::Engrave(e) => Links { floor: e.top, heights: Some((e.top, e.top + e.clearance)) },
        Strategy::Drill { .. } | Strategy::Chamfer2d { .. } => Links { floor: f64::NEG_INFINITY, heights: None },
        _ => return None,
    })
}

/// Whether `op` may leave a hole or a pocket that a later tool can come straight down in. Taking the
/// top down, probing and marking leave none.
pub(crate) fn opens(op: &Operation) -> bool {
    let closed = matches!(
        op.kind.strategy(),
        Some(
            Strategy::Face { .. }
                | Strategy::Chamfer2d { .. }
                | Strategy::Trace { .. }
                | Strategy::Scribe { .. }
                | Strategy::Engrave(..)
                | Strategy::Probe(..)
                | Strategy::ManualNc(..)
        )
    );
    !op.suppressed && !closed
}

/// Whether `op` takes stock away.
fn cuts(op: &Operation) -> bool {
    !op.suppressed && !matches!(op.kind.strategy(), Some(Strategy::Probe(..) | Strategy::ManualNc(..)))
}

/// Whether operation `(si, oi)` must read the stock left before it to know its moves clear it:
/// it goes straight down into a pocket after something that may have opened a way in ([`opens`]), or
/// raw stock could stand within a tenth of an inch of its retract, or that far over its top (its
/// first pass is then deeper than it says). Stock given as a body or by an earlier setup has no
/// top to compare here, so it is read.
pub(crate) fn reads_stock(mfg: &Manufacture, si: usize, oi: usize) -> bool {
    let Some(setup) = mfg.setups.get(si) else { return false };
    let Some(op) = setup.operations.get(oi) else { return false };
    let (strategy, plane) = match &op.kind {
        OperationKind::ThreeAxis(st) => (st, None),
        OperationKind::Positional { strategy, origin, x_axis, z_axis, .. } => (strategy, Some((*origin, *x_axis, *z_axis))),
        OperationKind::MultiAxis(_) => return false,
    };
    let Some(Links { heights: Some((top, retract)), .. }) = links(strategy) else { return false };
    // Entered straight down, it matters whether a hole was drilled there first.
    if let Strategy::Pocket2d { passes, .. } | Strategy::Adaptive2d { passes, .. } = strategy
        && passes.ramp_angle.is_none()
        && setup.operations.iter().take(oi).any(opens)
    {
        return true;
    }
    // One that goes down on a slope starts over the stock really there, which a toolpath before it may
    // have taken down.
    let slopes = match strategy {
        Strategy::Bore { .. } => true,
        Strategy::Pocket2d { passes, .. }
        | Strategy::Adaptive2d { passes, .. }
        | Strategy::Contour2d { passes, .. }
        | Strategy::Slot { passes, .. } => passes.ramp_angle.is_some(),
        _ => false,
    };
    if slopes && setup.operations.iter().take(oi).any(cuts) {
        return true;
    }
    match &setup.stock {
        Stock::Body { .. } | Stock::FromSetup { .. } => true,
        stock => solidcraft_cam_toolpath::face::stock_extent(stock, plane.as_ref()).is_ok_and(|(_, hi)| {
            let raw = hi[2];
            raw > top + SAME && (retract + SAME < raw + DEFAULT_RETRACT_ABOVE || top + PLUNGE_FROM < raw)
        }),
    }
}

/// The stock a lifted operation runs over.
pub(crate) struct Standing<'a> {
    pub tops: StockTops<'a>,
    /// How far over the real stock `tops` may read (mm).
    pub skin: f64,
    /// How wide (mm) a sliver of stock already cut away may still show in `tops`.
    pub edge: f64,
    /// The raw stock's own top, exact.
    pub raw_top: f64,
    /// The tool's radius.
    pub radius: f64,
    /// Something was cut before, but not in a way that can be read here (a tilted operation).
    /// Moves between cuts then go over the raw stock, and the ways down stay as they are, for the
    /// background check to answer: fed from the raw stock's top, each would cut air for inches.
    pub blind: bool,
}

impl Standing<'_> {
    /// Whether the stock left could be read (else the raw stock stands for it everywhere).
    fn read(&self) -> bool {
        !matches!(self.tops, StockTops::Raw(_))
    }

    /// Whether no stock stands higher than `at` under the tool there, or anywhere within `beside` of it.
    pub(crate) fn open_at(&self, at: [f64; 3], beside: f64) -> bool {
        at[2] >= self.raw_top || self.tops.near_whole(at[0], at[1], self.radius + beside).is_some_and(|top| top.is_none_or(|z| z <= at[2]))
    }

    /// The highest stock under a rapid from `a` to `b` over the tool's whole disc, and where.
    fn under(&self, a: [f64; 3], b: [f64; 3]) -> Option<(f64, [f64; 3])> {
        // Points half a radius apart, each read a quarter radius wider: no gap between two.
        let step = (0.5 * self.radius).max(LEAST_OVER);
        let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
        let n = (dx.hypot(dy) / step).ceil().clamp(1.0, 1e6) as usize;
        let mut best: Option<(f64, [f64; 3])> = None;
        for k in 0..=n {
            let t = k as f64 / n as f64;
            let (x, y) = (a[0] + t * dx, a[1] + t * dy);
            let top = self.tops.near_whole(x, y, self.radius + 0.5 * step).flatten().map(|z| z.min(self.raw_top));
            if let Some(top) = top.filter(|top| best.is_none_or(|(b, _)| *top > b)) {
                best = Some((top, [x, y, top]));
            }
        }
        best
    }

    /// The top of what stands under the tool at `p` over more than the width a cut edge may show in
    /// the conservative copy: a face that ends right at the stock's edge leaves nothing there, and
    /// the copy shows a sliver as tall as the raw stock.
    fn solid_under(&self, p: [f64; 3]) -> Option<f64> {
        let (at, w) = (|x: f64, y: f64| self.tops.near_whole(x, y, 0.0).flatten(), self.edge);
        let step = 0.5 * self.radius;
        let mut best: Option<f64> = None;
        for (i, j) in [(0, 0), (1, 0), (-1, 0), (0, 1), (0, -1), (1, 1), (1, -1), (-1, 1), (-1, -1)] {
            let (x, y) = (p[0] + f64::from(i) * step, p[1] + f64::from(j) * step);
            let around = [(0.0, 0.0), (w, 0.0), (-w, 0.0), (0.0, w), (0.0, -w)].map(|(dx, dy)| at(x + dx, y + dy));
            let low = around.into_iter().try_fold(f64::INFINITY, |low, top| top.map(|t| low.min(t)));
            best = low.into_iter().chain(best).reduce(f64::max);
        }
        best
    }

    /// The lowest a move between cuts may run over stock read at `top`: a tenth of an inch over
    /// the real stock, never under what was read.
    fn least(&self, top: f64) -> f64 {
        (top - if top < self.raw_top { self.skin } else { 0.0 } + DEFAULT_RETRACT_ABOVE).max(top + LEAST_OVER)
    }
}

/// Lifts the rapids of `moves` between cuts (those over `floor`, see [`Links`]) over the stock
/// standing under them, all to one height, and its first and last to the clearance over the raw
/// stock. Only the rapids move: up, across, down, never a slant under the new height. Each way
/// down is a rapid to a tenth of an inch over the stock at that place and fed from there. With
/// every rapid clear, only the way in and out may change. Says so when the retract was lifted.
pub(crate) fn lift(moves: &mut Vec<Move>, over: &Standing<'_>, floor: f64, plunge_feed: f64) -> Option<Finding> {
    let is_link = |m: &Move| matches!(m.kind, MoveKind::Rapid) && m.to[2] > floor + SAME;
    // The way in and out, over all the raw stock.
    let clearance = clearance_over(over.raw_top);
    let raise = |z: &mut f64| {
        if *z < clearance - CLEAR_ENOUGH {
            *z = clearance;
        }
    };
    let mut rapids = moves.iter_mut().filter(|m| !m.kind.is_marker());
    if let Some(first) = rapids.next().filter(|m| is_link(m)) {
        raise(&mut first.to[2]);
    }
    // Only a move straight up: any other is not the way out.
    let n = moves.iter().rposition(|m| !m.kind.is_marker());
    let before = n.and_then(|n| moves[..n].iter().rfind(|m| !m.kind.is_marker())).map(|m| m.to);
    if let (Some(n), Some(before)) = (n, before)
        && is_link(&moves[n])
        && (moves[n].to[0] - before[0]).hypot(moves[n].to[1] - before[1]) <= SAME
        && moves[n].to[2] >= before[2]
    {
        raise(&mut moves[n].to[2]);
    }
    let mut last: Option<[f64; 3]> = None;
    let mut highest: Option<(f64, [f64; 3])> = None;
    let mut low = false;
    let flat = |a: [f64; 3], b: [f64; 3]| (a[0] - b[0]).hypot(a[1] - b[1]) <= SAME;
    // A way straight down stops at the operation's own feed height, which may be typed closer
    // than a move across may run: there it only has to be clear of the stock.
    let clear_down = |from: [f64; 3], to: [f64; 3], top: f64| flat(from, to) && to[2] < from[2] && to[2] >= top + LEAST_OVER;
    let mut read = |from: [f64; 3], to: [f64; 3]| {
        if let Some((top, at)) = over.under(from, to) {
            low |= to[2] + SAME < over.least(top) && !clear_down(from, to, top);
            if highest.is_none_or(|(h, _)| top > h) {
                highest = Some((top, at));
            }
        }
    };
    for m in moves.iter().filter(|m| !m.kind.is_marker()) {
        let from = last.replace(m.to).unwrap_or(m.to);
        if is_link(m) {
            read(from, m.to);
        }
        // The control's text cycle goes from letter to letter at its own retract.
        if let MoveKind::TextEngrave { strokes, .. } = &m.kind {
            let mut from = m.to;
            for s in strokes {
                let p = std::mem::replace(&mut from, s.to);
                if is_link(s) {
                    read(p, s.to);
                }
            }
        }
    }
    let lifted = highest.filter(|_| low).map(|(top, at)| (retract_over(top), at));
    let (z, at) = lifted?;
    let mut out: Vec<Move> = Vec::with_capacity(moves.len() + 16);
    let mut now: Option<[f64; 3]> = None;
    // Where the move before went to as it was made.
    let mut made_to: Option<[f64; 3]> = None;
    let mut compensated = false;
    let mut left = std::mem::take(moves).into_iter().peekable();
    // What follows a move, past the marks between them.
    let mut after: Vec<Move> = Vec::new();
    while let Some(mut m) = after.pop().or_else(|| left.next()) {
        if let MoveKind::Compensation { side } = &m.kind {
            compensated = side.is_some();
        }
        if let MoveKind::TextEngrave { retract, strokes, .. } = &mut m.kind {
            for s in strokes.iter_mut().filter(|s| matches!(s.kind, MoveKind::Rapid) && s.to[2] >= *retract - SAME) {
                s.to[2] = s.to[2].max(z);
            }
            *retract = retract.max(z);
        }
        // Under compensation nothing may be put between the control's lead-in and lead-out: the
        // red line stays.
        if m.kind.is_marker() || compensated || !is_link(&m) {
            if !m.kind.is_marker() {
                (now, made_to) = (Some(m.to), Some(m.to));
            }
            out.push(m);
            continue;
        }
        let was = m.to;
        let from = made_to.replace(was).unwrap_or(was);
        if let Some(p) = now.filter(|p| !flat(*p, was) && p[2] < z - SAME) {
            out.push(Move { to: [p[0], p[1], z], ..m.clone() });
        }
        m.to[2] = was[2].max(z);
        // Two rapids to one place now: once.
        if now != Some(m.to) {
            out.push(m.clone());
        }
        now = Some(m.to);
        // The next real move, the marks before it kept in their places.
        let mut marks = Vec::new();
        while let Some(k) = left.next_if(|k| k.kind.is_marker()) {
            marks.push(k);
        }
        let next = left.peek();
        after.extend(marks.into_iter().rev());
        // The control's own cycles come down by themselves, and another link stays up.
        let Some(next) = next.filter(|n| !is_link(n) && matches!(n.kind, MoveKind::Rapid | MoveKind::Linear | MoveKind::Arc { .. })) else {
            continue;
        };
        let start = match over.under(was, was) {
            Some((top, _)) if !over.blind && !clear_down(from, was, top) => was[2].max(top + PLUNGE_FROM),
            _ => was[2],
        };
        if start < m.to[2] - SAME {
            out.push(Move { to: [was[0], was[1], start], ..m.clone() });
            now = Some([was[0], was[1], start]);
        }
        // A cut that doesn't start straight down starts from where it did: fed down to there.
        if start > was[2] + SAME && !flat(was, next.to) {
            out.push(Move { kind: MoveKind::Linear, to: was, feed: plunge_feed, ..m });
            now = Some(was);
        }
    }
    *moves = out;
    let text = match (over.read(), over.blind) {
        (true, _) => "Retract raised to {}, over the stock left",
        (false, false) => "Retract raised to {}, over the raw stock's top",
        (false, true) => {
            "Retract raised to {}, over the raw stock's top: what the toolpaths before left could not be read here. Run Simulate to check the way down"
        }
    };
    Some(Finding { at, kind: FindingKind::note(text, &[z]) })
}

/// The red line for stock no operation before has cut standing over `passes.top` where `moves`
/// cut: the first pass takes it with its own depth, in one bite. Only from the stock really left:
/// raw stock may have been faced off since.
pub(crate) fn deep_first_cut(passes: &Passes, moves: &[Move], over: &Standing<'_>) -> Option<Finding> {
    if !over.read() {
        return None;
    }
    let cuts: Vec<[f64; 3]> =
        moves.iter().filter(|m| !m.kind.is_marker() && !matches!(m.kind, MoveKind::Rapid) && m.to[2] < passes.top).map(|m| m.to).collect();
    let every = cuts.len().div_ceil(MAX_CUT_SAMPLES).max(1);
    let read = cuts.iter().step_by(every).filter_map(|p| over.solid_under(*p).map(|t| (t, *p)));
    let (top, at) = read.max_by(|a, b| a.0.total_cmp(&b.0))?;
    // Read at the raw stock's own top it is that; under it, less the skin.
    let top = if top >= over.raw_top - LEAST_OVER { over.raw_top } else { top - over.skin };
    let above = top - passes.top;
    if above <= LEAST_OVER + over.skin {
        return None;
    }
    let depth = above + passes.stepdown.min(passes.top - passes.bottom).max(0.0);
    Some(Finding { at, kind: FindingKind::DeepFirstCut { over: above, depth } })
}
