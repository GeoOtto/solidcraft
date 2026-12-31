//! 2D contour: the tool runs round the boundary of a region, outside it, inside it or on it,
//! at every depth level, entering by a tangent lead arc or a ramp along the contour.

use cad_values::{Loop2, Region2, Seg2, Vec2};
use solidcraft_cam_model::{Finding, FindingKind, Move, Passes, Side, Tabs};
use solidcraft_kernel_api::BoolOp;
use solidcraft_kernel_api::regions::{RegionPlace, Regions};
use solidcraft_math::prelude::*;

use crate::build::Path;
use crate::clip::{self, Fence, Run};
use crate::comp::{self, Comp, CompLog};
use crate::fixtures::KeepOut;
use crate::geom2::{TOL, arc_meets_seg, check_regions, length, restart_loop, seg_meets_seg, split_full_circles};
use crate::heavy::{Heavy, Standing};
use crate::offset::offset_regions_until;
use crate::remaining::{Remaining, grown, section_of};
use crate::{Cutter, Feeds, Stop, ToolpathError, check_passes, depth_levels};

/// Contour moves round `regions` (the area the chosen edges enclose) on `side`, climb milling.
pub fn contour<K: Regions>(
    kernel: &K,
    regions: &[Region2],
    cutter: Cutter,
    side: Side,
    passes: &Passes,
    feeds: &Feeds,
    stop: Stop,
) -> Result<Vec<Move>, ToolpathError> {
    contour_with(kernel, regions, cutter, side, passes, feeds, None, stop).map(|(moves, _)| moves)
}

/// [`contour`] under cutter compensation at the control when `comp` is set ([`crate::comp`]):
/// each loop at each depth on its compensation leads, where they fit; a loop with no room for
/// them, or a contour on the edge (no side), is cut as [`contour`] cuts it and named.
#[allow(clippy::too_many_arguments)]
pub fn contour_with<K: Regions>(
    kernel: &K,
    regions: &[Region2],
    cutter: Cutter,
    side: Side,
    passes: &Passes,
    feeds: &Feeds,
    comp: Option<&Comp>,
    stop: Stop,
) -> Result<(Vec<Move>, Vec<Finding>), ToolpathError> {
    check_passes(passes)?;
    check_regions(regions)?;
    if regions.is_empty() {
        return Err(ToolpathError::NoGeometry);
    }
    let paths = centre_loops(kernel, regions, cutter, side, passes.radial_stock_to_leave, stop)?;
    let levels = depth_levels(passes)?;
    let mut path = Path::new(*feeds);
    let mut log = CompLog::default();
    let last = levels.last().copied().unwrap_or(passes.bottom);
    for lp in &paths.loops {
        let compensated = match comp {
            Some(c) => {
                let found = comp_start(kernel, lp, &paths, c, cutter.radius, |_, _| true)?;
                if found.is_none() {
                    log.missed(&paths, lp, last);
                }
                found
            }
            None => None,
        };
        let (segs, lead) = match &compensated {
            Some((segs, _)) => (segs.clone(), None),
            None => start_and_lead(kernel, lp, &paths, passes.lead_radius, cutter.radius)?,
        };
        let past = PastStart::of(kernel, &segs, &paths, passes.overlap, lead.map(|(_, out)| out), &[], stop)?;
        let compensated = match compensated {
            Some((segs, leads)) => Some(past_start_comp(kernel, segs, leads, &paths, comp, passes.overlap, &[], stop)?),
            None => None,
        };
        let mut z_above = passes.top;
        for (i, &z) in levels.iter().enumerate() {
            stop.check()?;
            path.section(&format!("depth {}", i + 1), i + 1 == levels.len());
            let p = segs.first().map(|s| s.start()).unwrap_or(Vec2::new(0.0, 0.0));
            if let Some((segs, leads)) = &compensated {
                comp::cut(&mut path, segs, leads, z_above, z, passes.ramp_angle, (passes.retract_height, passes.clearance_height), false)?;
                z_above = z;
                continue;
            }
            match (passes.ramp_angle, lead) {
                (Some(angle), _) => {
                    path.retract_and_enter(p, z_above, passes.retract_height, passes.clearance_height);
                    let rest = path.helix_on_loop(&segs, z_above, z, angle);
                    path.segs_at(&rest, z);
                    path.segs_at(&first_part(&rest, passes.overlap), z);
                }
                (None, Some((lead_in, lead_out))) => {
                    if !round_and_down(&mut path, &paths, &lead_in, &lead_out, z) {
                        path.retract_and_enter(lead_in.start(), z, passes.retract_height, passes.clearance_height);
                    }
                    path.tagged(solidcraft_cam_model::MoveRole::LeadIn, |p| p.segs_at(&[lead_in], z));
                    path.segs_at(&segs, z);
                    path.segs_at(&past.over, z);
                    path.tagged(solidcraft_cam_model::MoveRole::LeadOut, |p| p.segs_at(past.lead_out.as_slice(), z));
                }
                (None, None) => {
                    path.retract_and_enter(p, z, passes.retract_height, passes.clearance_height);
                    path.segs_at(&segs, z);
                    path.segs_at(&past.over, z);
                }
            }
            z_above = z;
        }
    }
    Ok((path.finish(passes.clearance_height), log.findings()))
}

/// How a contour's passes are run, besides how many there are.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Laps {
    /// Every roughing pass goes its whole length, whatever stock is there.
    pub full_passes: bool,
    /// The pass that makes the wall is run once more at the full depth.
    pub repeat_finish: bool,
}

impl From<bool> for Laps {
    fn from(full_passes: bool) -> Self {
        Self { full_passes, repeat_finish: false }
    }
}

/// Contour moves with several passes (Fusion's "multiple stepovers" and "finishing passes"):
/// at every depth, `stepovers` roughing passes `passes.stepover` apart, working in toward the
/// edge; then, at the final depth only, `finish_passes` passes `finish_stepover` apart, the last
/// one on the edge less the radial stock. Each pass is entered as [`contour`] enters its loops.
/// With one roughing pass and no finishing pass this is [`contour`].
///
/// Inside, a pass further from the edge runs on the area shrunk by the tool radius and what it
/// leaves; where that shrunk area vanishes, or splits into more loops than the last pass has
/// (a narrow neck), the pass is dropped at every depth and named by one finding at the last
/// pass's start, at the final depth (Vera, #168). The other passes are cut.
///
/// With `tabs`, every pass at a depth below the tabs' top rises over each tab (see
/// [`crate::tabs`]); the tabs sit where the last pass puts them and every other pass lifts at
/// the point of its loop nearest each. A tab too near where a loop's pass starts is left out and
/// named.
///
/// With `entry` (a point in the operation's plane), every pass of each loop starts at the loop's
/// point nearest it, with its lead there when one fits; where none fits the tool goes straight in
/// there, and that is named.
#[allow(clippy::too_many_arguments)]
pub fn contour_passes<K: Regions>(
    kernel: &K,
    regions: &[Region2],
    cutter: Cutter,
    side: Side,
    passes: &Passes,
    stepovers: u32,
    finish_passes: u32,
    finish_stepover: f64,
    tabs: Option<&Tabs>,
    entry: Option<Vec2>,
    feeds: &Feeds,
    stop: Stop,
) -> Result<(Vec<Move>, Vec<Finding>), ToolpathError> {
    contour_passes_around(
        kernel,
        regions,
        cutter,
        side,
        passes,
        stepovers,
        finish_passes,
        finish_stepover,
        None,
        tabs,
        entry,
        None,
        None,
        None,
        false,
        feeds,
        stop,
    )
}

/// [`contour_passes`] among fixtures (cam-plan "Plan - Fixture keep-out", path following):
/// with `keep`, each pass at each depth is cut where its tool centres enter `K(z)` of a fixture
/// ([`KeepOut::at`]); the tool lifts straight up there (`passes` must carry heights already
/// raised over the fixtures, [`KeepOut::lift`]), and comes back in where the pass leaves the
/// keep-out: down a ramp along the pass when a ramp angle is set and the stretch is long enough,
/// else on a lead arc clear of the fixtures (from behind the point, else from ahead of it, else
/// slid along the pass a lead's width at a time, at most [`MAX_LEAD_SLIDES`] times; what it slides
/// past is left uncut), else straight down, named once. Every stretch left out at the final depth
/// is named by one [`FindingKind::FixtureBlocked`] with its length, per fixture and place.
///
/// With `comp` (cutter compensation at the control), every pass is cut on its compensation
/// leads as [`contour_with`] cuts it, but a pass that lifts over tabs or is cut round a fixture,
/// which is cut as Computer and named once. A roughing pass that meets no stock is left out all the
/// same; one that meets any is cut whole: a pass in pieces has no place for the leads.
///
/// With `remaining`, the stock before the operation (a superset of what is there), each roughing
/// pass is cut only where the tool could touch it at that depth and [`STOCK_MARGIN`] past there,
/// and a pass that touches none, however near it goes, is left out ([`stock_reach`]). A pass is
/// cut wherever a full lap of it would cut anything, so nothing is left that full laps would
/// take. A stretch starts and ends off the stock: the tool goes straight down there, never on a
/// ramp, which would leave a wedge under it. A gap so short that feeding across it is quicker
/// than lifting and feeding down again is fed across. The passes
/// that make the wall stay whole: every finishing pass, or with none the last roughing pass. Stock
/// that can't be read leaves full laps, and a note says so. With `full_passes` every pass goes all
/// the way round, whatever stock is there. Either way a roughing pass that cuts a lot wider than
/// its stepover is said ([`crate::heavy`]), and so is a spot narrower than the tool that an inside
/// contour's passes go round and never over ([`crate::middle`]).
///
/// The finishing passes go round at the full depth, or, where the wall is deeper than the tool's
/// `flutes` (mm; `None`: not known), at as few even depths as stay within them, each pass all the
/// way down before the next ([`crate::flute_levels`]). A repeat is one more of the last.
#[allow(clippy::too_many_arguments)]
pub fn contour_passes_around<K: Regions>(
    kernel: &K,
    regions: &[Region2],
    cutter: Cutter,
    side: Side,
    passes: &Passes,
    stepovers: u32,
    finish_passes: u32,
    finish_stepover: f64,
    flutes: Option<f64>,
    tabs: Option<&Tabs>,
    entry: Option<Vec2>,
    keep: Option<&KeepOut>,
    comp: Option<&Comp>,
    remaining: Option<&dyn Remaining>,
    laps: impl Into<Laps>,
    feeds: &Feeds,
    stop: Stop,
) -> Result<(Vec<Move>, Vec<Finding>), ToolpathError> {
    let Laps { full_passes, repeat_finish } = laps.into();
    // One roughing pass is not trimmed: only what steps in toward the edge.
    let mut remaining = remaining.filter(|_| stepovers > 1);
    if stepovers == 1 && finish_passes == 0 && !repeat_finish && tabs.is_none() && entry.is_none() && keep.is_none() {
        return contour_with(kernel, regions, cutter, side, passes, feeds, comp, stop);
    }
    check_passes(passes)?;
    check_regions(regions)?;
    if regions.is_empty() {
        return Err(ToolpathError::NoGeometry);
    }
    if !(1..=MAX_PASSES).contains(&stepovers) || finish_passes > MAX_PASSES {
        return Err(ToolpathError::TooManyPasses);
    }
    if stepovers > 1 && !(passes.stepover.is_finite() && passes.stepover > 0.0) {
        return Err(ToolpathError::Parameter { name: "stepover", value: passes.stepover });
    }
    if !(finish_stepover.is_finite() && finish_stepover >= 0.0) || (finish_passes > 1 && finish_stepover <= 0.0) {
        return Err(ToolpathError::Parameter { name: "finishing stepover", value: finish_stepover });
    }
    if side == Side::On && (stepovers > 1 || finish_passes > 0) {
        return Err(ToolpathError::Unsupported("several passes on a contour run on the edge (no side to step toward)"));
    }
    let stock = passes.radial_stock_to_leave;
    let finish_band = f64::from(finish_passes) * finish_stepover;
    // Stock left by each pass, outermost first.
    let rough: Vec<f64> = (0..stepovers).rev().map(|k| stock + finish_band + f64::from(k) * passes.stepover).collect();
    let mut finish: Vec<f64> = (0..finish_passes).rev().map(|j| stock + f64::from(j) * finish_stepover).collect();
    if repeat_finish {
        finish.push(stock);
    }
    let levels = depth_levels(passes)?;
    // The centre loops of every pass, the same at each depth; a pass inside that vanishes or
    // splits is dropped (None) and named once.
    let mut edge = centre_loops(kernel, regions, cutter, side, stock, stop)?;
    edge.entry = entry;
    let mut findings = Vec::new();
    let mut dropped = 0usize;
    let mut loops_of = |left: f64| -> Result<Option<CentreLoops>, ToolpathError> {
        let picked = |mut p: CentreLoops| {
            p.entry = entry;
            p
        };
        if side != Side::Inside || left <= stock {
            return centre_loops(kernel, regions, cutter, side, left, stop).map(|p| Some(picked(p)));
        }
        match centre_loops(kernel, regions, cutter, side, left, stop) {
            Ok(p) if p.loops.len() == edge.loops.len() => Ok(Some(picked(p))),
            Ok(_) | Err(ToolpathError::ToolDoesNotFit) => {
                dropped += 1;
                Ok(None)
            }
            Err(e) => Err(e),
        }
    };
    let rough_left = rough;
    let finish_left = finish;
    let rough: Vec<Option<CentreLoops>> = rough_left.iter().map(|&left| loops_of(left)).collect::<Result<_, _>>()?;
    let finish: Vec<Option<CentreLoops>> = finish_left.iter().map(|&left| loops_of(left)).collect::<Result<_, _>>()?;
    // How far past each finish pass the roughing cleared (centre to centre): the outermost kept
    // roughing pass's stock less the finish pass's. A finish lead reaches about its radius off
    // the path, so it is shortened to fit there, but for one that follows the roughing's own
    // lead in ([`FenceLog::led_before`]).
    let cleared = rough_left.iter().zip(&rough).filter(|(_, p)| p.is_some()).map(|(l, _)| *l).fold(f64::NEG_INFINITY, f64::max);
    if dropped > 0
        && let (Some(&z), Some(p)) = (levels.last(), edge.loops.first().and_then(|l| l.segs.first()).map(|s| s.start()))
    {
        let text = if dropped == 1 {
            "1 contour pass left out: no room for it inside the area".to_string()
        } else {
            format!("{dropped} contour passes left out: no room for them inside the area")
        };
        findings.push(Finding { at: [p.x, p.y, z], kind: FindingKind::note(text, &[]) });
    }
    let finish_lead = |left: f64| {
        // The pass on the edge once more: its own lead is cut already.
        if finish_passes == 0 {
            return passes.lead_radius;
        }
        let room = (cleared - left).max(0.0);
        let lead = passes.lead_radius.min(lead_in_room(room, cutter.radius + left));
        if lead > MIN_LEAD { lead } else { 0.0 }
    };
    // A picked start with no room for the lead there: the tool goes straight in at the pick.
    if let (Some(_), Some(&z), None) = (entry, levels.last(), passes.ramp_angle)
        && passes.lead_radius > MIN_LEAD
    {
        for lp in &edge.loops {
            let (segs, lead) = start_and_lead(kernel, lp, &edge, passes.lead_radius, cutter.radius)?;
            if let (None, Some(p)) = (lead, segs.first().map(|s| s.start())) {
                let text = "No room for the lead at the picked start: the tool goes straight down there".to_string();
                findings.push(Finding { at: [p.x, p.y, z], kind: FindingKind::note(text, &[]) });
            }
        }
    }
    let mut tab_cut = match (tabs, levels.last()) {
        (Some(t), Some(&z)) => Some(TabCut::new(kernel, t, &edge, passes, cutter.radius, z, &mut findings)?),
        _ => None,
    };
    // A tab too near where any pass comes in on its loop is left out of every pass, so the
    // tool never cuts through it on one pass and lifts over it on another (Bench Ben, #222).
    if let Some(t) = tab_cut.as_mut() {
        let mut out = Vec::new();
        let rough_passes = rough.iter().flatten().map(|p| (p, passes.lead_radius));
        let finish_passes = finish_left.iter().zip(&finish).filter_map(|(left, p)| p.as_ref().map(|p| (p, finish_lead(*left))));
        for (paths, lead) in rough_passes.chain(finish_passes) {
            for (k, lp) in paths.loops.iter().enumerate() {
                let (segs, _) = start_and_lead(kernel, lp, paths, lead, cutter.radius)?;
                t.centres(&paths.loops, k, &segs, &mut out);
            }
        }
        t.left_out = out;
    }
    let mut dropped_tabs: Vec<Vec2> = Vec::new();
    let mut path = Path::new(*feeds);
    let last = levels.len();
    let mut z_above = passes.top;
    let mut log = FenceLog::default();
    let mut heavy = Heavy::new(stepovers, passes.stepover, cutter.radius, remaining.map_or(0.0, skin_of));
    // Whether there is stock to read and none of it at any depth, for any pass.
    let mut in_air = stepovers > 1 && remaining.is_some() && !full_passes;
    let fence_at = |z: f64| -> Result<Option<Vec<(String, Vec<Region2>)>>, ToolpathError> { keep.map(|k| k.at(kernel, z)).transpose() };
    // The passes of one depth run on into each other round each loop where every pass has the same
    // loops; else each pass goes round them all, lifting between.
    let counts: Vec<usize> = rough.iter().flatten().map(|p| p.loops.len()).collect();
    let laps: Vec<Option<usize>> = match counts.first() {
        Some(&n) if counts.len() > 1 && tab_cut.is_none() && counts.iter().all(|c| *c == n) => (0..n).map(Some).collect(),
        _ => vec![None],
    };
    for (i, &z) in levels.iter().enumerate() {
        let finishing = i + 1 == last && finish.is_empty();
        path.section(&format!("depth {}", i + 1), finishing);
        let fence = fence_at(z)?;
        log.record = i + 1 == last;
        // The stock from this depth up to the one above: what stood higher went at the depths
        // above, whose passes are the same.
        let band_top = if i == 0 { remaining.and_then(|r| r.top()).map_or(z_above, |t| t.max(z_above)) } else { z_above };
        let read = |r: &dyn Remaining| StockAt::read(kernel, r, (z, band_top.max(z)), cutter.radius, !finish.is_empty(), stop);
        let at_depth = match remaining.map(read).transpose() {
            Ok(at_depth) => at_depth,
            Err(ToolpathError::Cancelled) => return Err(ToolpathError::Cancelled),
            Err(why) => {
                remaining = None;
                let at = edge.loops.first().and_then(|l| l.segs.first()).map_or([0.0, 0.0, z], |s| [s.start().x, s.start().y, z]);
                findings.push(Finding { at, kind: FindingKind::note(stock_unread(&why), &[]) });
                None
            }
        };
        let mut standing = at_depth.as_ref().map(|s| Standing::new(kernel, &s.section, cutter.radius, z));
        // Feeding across a gap this long takes no longer than the feed back down to depth: from the
        // feed height at the first depth, and below it from just over the depth cut before
        // ([`rapids_down`](crate::entry::rapids_down) rapids down to there).
        let fed_from = feeds.feed_plane.map_or(passes.retract_height, |f| f.min(passes.retract_height));
        let fed_from = if i == 0 { fed_from } else { fed_from.min(z_above + crate::entry::ENTRY_GAP) };
        let down = (fed_from - z).max(0.0);
        let short = down * feeds.cutting / feeds.plunge;
        // What each pass did at this depth, over all its loops.
        let mut met = vec![Met::default(); rough.len()];
        for lap in &laps {
            log.ended = None;
            for (k, paths) in rough.iter().enumerate() {
                let Some(paths) = paths else { continue };
                let wall = finish.is_empty() && k + 1 == rough.len();
                let tabs = tab_cut.as_ref().map(|t| (t, &mut dropped_tabs));
                let more = rough[k + 1..].iter().any(Option::is_some);
                let stock = at_depth.as_ref().filter(|_| !wall && !full_passes).map(|s| s.for_pass(more, short));
                let round = Round {
                    lead_radius: passes.lead_radius,
                    z_above,
                    z,
                    lead_first: false,
                    fence: fence.as_deref(),
                    comp,
                    stock,
                    only: *lap,
                    steps_in: !(wall && entry.is_some()),
                };
                log.met = Met::default();
                pass_round(kernel, &mut path, paths, passes, cutter.radius, round, tabs, &mut log, stop)?;
                if let Some(m) = met.get_mut(k) {
                    m.air |= log.met.air;
                    m.cut |= log.met.cut;
                }
                let ran = std::mem::take(&mut log.ran);
                if let Some(standing) = standing.as_mut() {
                    standing.cut(&ran, &mut heavy, stop)?;
                }
            }
        }
        log.ended = None;
        let trimmed = if finish.is_empty() { rough.len().saturating_sub(1) } else { rough.len() };
        in_air &= rough.iter().zip(&met).take(trimmed).all(|(p, m)| p.is_none() || (m.air && !m.cut));
        if in_air {
            // The last pass is cut whole, stock or none.
            let whole = finish.last().or(rough.last()).and_then(Option::as_ref);
            let loops = || whole.iter().flat_map(|p| &p.loops).map(|l| (l.segs.as_slice(), true));
            in_air = at_depth.as_ref().map_or(Ok(false), |s| s.misses(kernel, loops(), stop))?;
        }
        z_above = z;
    }
    if let Some(&z) = levels.last()
        && in_air
    {
        let at = edge.loops.first().and_then(|l| l.segs.first()).map_or([0.0, 0.0, z], |s| [s.start().x, s.start().y, z]);
        findings.push(Finding { at, kind: FindingKind::note(ALL_IN_AIR, &[]) });
    }
    findings.extend(heavy.finding());
    // Only a warning: a middle that can't be read is not said.
    if let (Side::Inside, Some(&z), Some(p)) = (side, levels.last(), rough.iter().chain(&finish).flatten().next()) {
        match crate::middle::left_standing(kernel, &p.loops, cutter, z, remaining, stop) {
            Ok(found) => findings.extend(found),
            Err(ToolpathError::Cancelled) => return Err(ToolpathError::Cancelled),
            Err(_) => {}
        }
    }
    if let Some(&z) = levels.last()
        && !finish.is_empty()
    {
        // The finishing band stands the whole height of the wall: enter on a lead from the
        // roughed side when one fits, else down a ramp from the top, else as contour does.
        // Each loop goes all the way down before the next, so the tool goes round and down.
        path.section("finish", true);
        let mut plunged = None;
        let roughed = FenceLog { led: std::mem::take(&mut log.led), ..Default::default() };
        let depths = crate::flute_levels(passes, flutes, cutter.corner)?;
        let fences = depths.iter().map(|&z| fence_at(z)).collect::<Result<Vec<_>, _>>()?;
        for (left, paths) in finish_left.iter().zip(&finish) {
            let Some(paths) = paths else { continue };
            let short = finish_lead(*left);
            for (only, lp) in paths.loops.iter().enumerate() {
                // As long as the roughing's own where that one cut the way in for it.
                let long = if short < passes.lead_radius { start_and_lead(kernel, lp, paths, passes.lead_radius, cutter.radius)?.1 } else { None };
                let led = long.is_some_and(|(lead_in, _)| roughed.led_before(&lead_in, cutter.radius, &levels));
                let lead = if led { passes.lead_radius } else { short };
                let mut z_above = passes.top;
                for (i, (&z, fence)) in depths.iter().zip(&fences).enumerate() {
                    log.record = i + 1 == depths.len();
                    let tabs = tab_cut.as_ref().map(|t| (t, &mut dropped_tabs));
                    let round = Round {
                        lead_radius: lead,
                        z_above,
                        z,
                        lead_first: true,
                        fence: fence.as_deref(),
                        comp,
                        stock: None,
                        only: Some(only),
                        steps_in: false,
                    };
                    let entered = pass_round(kernel, &mut path, paths, passes, cutter.radius, round, tabs, &mut log, stop)?;
                    if passes.lead_radius > MIN_LEAD && lead == 0.0 && passes.ramp_angle.is_none() {
                        plunged = plunged.or(entered);
                    }
                    z_above = z;
                }
            }
        }
        if let Some(p) = plunged {
            let text = "Finish pass plunges at its start: the roughing cleared no room for its lead".to_string();
            findings.push(Finding { at: [p.x, p.y, z], kind: FindingKind::note(text, &[]) });
        }
    }
    if let Some(&z) = levels.last() {
        // One finding per stretch: the same stretch on every pass lies within the passes' spread
        // and a tool's width of the first named.
        let spread = rough_left.first().copied().unwrap_or(stock) - stock + 2.0 * cutter.radius + TOL;
        let mut named: Vec<(String, f64, Vec2)> = Vec::new();
        for (name, len, p) in std::mem::take(&mut log.blocked) {
            match named.iter_mut().find(|(n, _, q)| *n == name && q.dist(p) <= spread) {
                Some(e) => e.1 = e.1.max(len),
                None => named.push((name, len, p)),
            }
        }
        for (fixture, length, p) in named {
            findings.push(Finding { at: [p.x, p.y, z], kind: FindingKind::FixtureBlocked { fixture, length } });
        }
        if let Some(p) = log.plunged {
            let text = "Goes straight down where it comes in beside a fixture or a wall of the part: no room for a ramp or lead there";
            findings.push(Finding { at: [p.x, p.y, z], kind: FindingKind::note(text, &[]) });
        }
    }
    findings.extend(log.comp.findings());
    if let (Some(t), Some(&z)) = (&tab_cut, levels.last()) {
        for &p in &t.left_out {
            let text = "Tab left out: it is within {} of where the tool comes in on that loop";
            findings.push(Finding { at: [p.x, p.y, z], kind: FindingKind::note(text, &[t.half + t.run]) });
        }
    }
    Ok((path.finish(passes.clearance_height), findings))
}

/// Where a contour's tabs are and how the tool rises over them.
struct TabCut {
    /// Each tab's centre, on the last pass's loop.
    at: Vec<Vec2>,
    /// How far either side of a tab's centre the tool centre stays up: half its width plus the
    /// tool radius.
    half: f64,
    /// The tabs' top: the final depth plus their height.
    top: f64,
    /// The 45 degree climb outside `half` at the final depth (0 without a ramp).
    run: f64,
    ramp: bool,
    /// Tabs left out of every pass: too near where some pass comes in on its loop.
    left_out: Vec<Vec2>,
}

impl TabCut {
    /// The tabs on the last pass's loops (`edge`), at final depth `z`. Findings, never refusals
    /// (Vera, #213): a picked spot farther than the tool's diameter from every loop gets no tab
    /// (probably picked on the wrong thing); tabs as tall as the cut leave their stretches uncut
    /// at every depth; tabs that cover a whole loop leave nothing cut between them.
    fn new<K: Regions>(
        kernel: &K,
        tabs: &Tabs,
        edge: &CentreLoops,
        passes: &Passes,
        tool_radius: f64,
        z: f64,
        findings: &mut Vec<Finding>,
    ) -> Result<TabCut, ToolpathError> {
        let chains = edge
            .loops
            .iter()
            .map(|lp| start_and_lead(kernel, lp, edge, passes.lead_radius, tool_radius).map(|(segs, _)| segs))
            .collect::<Result<Vec<_>, _>>()?;
        let half = tabs.width / 2.0 + tool_radius;
        let mut at = Vec::new();
        for p in crate::tabs::places(tabs, &chains) {
            let off = chains.iter().map(|c| crate::tabs::along(c, p).1).fold(f64::INFINITY, f64::min);
            if off > 2.0 * tool_radius + TOL {
                let text = "Picked tab spot is {} from the contour: no tab placed there";
                findings.push(Finding { at: [p.x, p.y, z], kind: FindingKind::note(text, &[off]) });
                continue;
            }
            at.push(p);
        }
        if passes.top - z <= tabs.height + TOL {
            let text = "Tabs stand {} tall, as tall as the cut: their stretches are not cut at any depth";
            let p = at.first().copied().unwrap_or(Vec2::new(0.0, 0.0));
            findings.push(Finding { at: [p.x, p.y, z], kind: FindingKind::note(text, &[tabs.height]) });
        }
        for c in &chains {
            let lap = length(c);
            let on = at
                .iter()
                .filter(|&&p| {
                    let mine = crate::tabs::along(c, p).1;
                    chains.iter().all(|o| crate::tabs::along(o, p).1 >= mine - TOL)
                })
                .count();
            if lap > TOL
                && on as f64 * 2.0 * half >= lap - TOL
                && let Some(p) = c.first().map(|s| s.start())
            {
                let text = "Tabs cover the whole loop: nothing is cut between them";
                findings.push(Finding { at: [p.x, p.y, z], kind: FindingKind::note(text, &[]) });
            }
        }
        Ok(TabCut { at, half, top: z + tabs.height, run: if tabs.ramp { tabs.height } else { 0.0 }, ramp: tabs.ramp, left_out: Vec::new() })
    }

    /// The tab centres along `segs` (loop `k` of `loops`, restarted where its pass starts): those
    /// nearest that loop, less any too near the start (pushed to `dropped` once each).
    fn centres(&self, loops: &[cad_values::Loop2], k: usize, segs: &[Seg2], dropped: &mut Vec<Vec2>) -> Vec<f64> {
        let lap = length(segs);
        let mut out = Vec::new();
        for &p in self.at.iter().filter(|p| !self.left_out.iter().any(|q| q.dist(**p) <= TOL)) {
            let nearest =
                loops.iter().enumerate().map(|(i, lp)| (i, crate::tabs::along(&lp.segs, p).1)).min_by(|a, b| a.1.total_cmp(&b.1)).map(|(i, _)| i);
            if nearest != Some(k) {
                continue;
            }
            let s = crate::tabs::along(segs, p).0;
            let reach = self.half + self.run;
            if s - reach < TOL || s + reach > lap - TOL {
                if !dropped.iter().any(|q| q.dist(p) <= TOL) {
                    dropped.push(p);
                }
                continue;
            }
            out.push(s);
        }
        out
    }
}

/// A finding when the stock reaches more than one `stepover` past what an outside contour's
/// outermost pass cuts (the part grown by the tool radius and `outermost_left`, plus the tool's
/// diameter): those roughing passes leave a ring or corners of stock standing (Vera, #168).
/// `stock` is the stock's outline (lowest and highest X, Y). The finding is at a corner of what
/// is left, at `z`. `None` for other sides, or when the passes reach the stock.
#[allow(clippy::too_many_arguments)]
pub fn stock_past_outermost<K: Regions>(
    kernel: &K,
    regions: &[Region2],
    cutter: Cutter,
    side: Side,
    stock: ([f64; 2], [f64; 2]),
    outermost_left: f64,
    stepover: f64,
    z: f64,
    stop: Stop,
) -> Result<Option<Finding>, ToolpathError> {
    if side != Side::Outside {
        return Ok(None);
    }
    let reach = offset_regions_until(kernel, regions, 2.0 * cutter.radius + outermost_left + stepover, stop)?;
    let ([x0, y0], [x1, y1]) = stock;
    let (a, b, c, d) = (Vec2::new(x0, y0), Vec2::new(x1, y0), Vec2::new(x1, y1), Vec2::new(x0, y1));
    let outline = Region2 {
        outer: Loop2 { segs: vec![Seg2::Line { a, b }, Seg2::Line { a: b, b: c }, Seg2::Line { a: c, b: d }, Seg2::Line { a: d, b: a }] },
        holes: vec![],
    };
    let left = kernel.region_boolean(&[outline], &reach, BoolOp::Cut, crate::offset::BOOLEAN_TOLERANCE).map_err(ToolpathError::kernel)?;
    // Slivers thinner than the boolean's tolerance are not stock left standing.
    let at = left.iter().filter(|r| r.area() > TOL).find_map(|r| r.outer.segs.first().map(|s| s.start()));
    let text = "Stock stands more than one stepover ({}) past what the outermost contour pass cuts";
    Ok(at.map(|p| Finding { at: [p.x, p.y, z], kind: FindingKind::note(text, &[stepover]) }))
}

/// How far (mm) past the stock a trimmed roughing pass starts and ends, on top of the tool's
/// radius: the tool comes straight down there clear of the stock.
pub const STOCK_MARGIN: f64 = 0.5;

/// How closely (mm) the stock is read to trim roughing passes to it.
const STOCK_TOL: f64 = 0.1;

/// How far (mm) above a pass's depth the stock is read from, so a floor already cut to that
/// depth is not stock: a tenth of what a machine can hold.
const FLOOR_CUT: f64 = 1e-3;

/// Said where the roughing passes can't be cut to the stock.
pub(crate) fn stock_unread(why: &ToolpathError) -> String {
    format!("Roughing passes cut full laps: the stock left could not be read ({why})")
}

/// Said once where a contour of several roughing passes meets no stock at all. Some of them left
/// out for want of stock is as it should be, and nothing is said.
pub(crate) const ALL_IN_AIR: &str = "Nothing to cut here: the setup's stock, less what the toolpaths before cut, doesn't reach this toolpath";

/// How much wider than the stock its reader may show it.
pub(crate) fn skin_of(remaining: &dyn Remaining) -> f64 {
    remaining.wall_skin() + remaining.section_spread(STOCK_TOL)
}

/// The stock at one depth, as the roughing passes there find it.
pub(crate) struct StockAt {
    /// The material from the depth up to the one above.
    pub section: Vec<Region2>,
    /// The tool centres that could touch it, and those near it, for a pass with another after it.
    skinned: (Vec<Region2>, Vec<Region2>),
    /// The same for the last roughing pass before a finish, which leaves it nothing
    /// ([`stock_reach`]).
    to_finish: Option<(Vec<Region2>, Vec<Region2>)>,
}

impl StockAt {
    /// `remaining` between the heights `low` and `high`, for a tool of `radius`; `finish` when
    /// finishing passes come after the roughing.
    pub(crate) fn read<K: Regions>(
        kernel: &K,
        remaining: &dyn Remaining,
        (low, high): (f64, f64),
        radius: f64,
        finish: bool,
        stop: Stop,
    ) -> Result<StockAt, ToolpathError> {
        let section = section_of(remaining, (low + FLOOR_CUT).min(high), high, STOCK_TOL)?;
        let reach = |skin: bool| stock_reach(kernel, remaining, &section, radius, skin, stop);
        let skinned = reach(true)?;
        let to_finish = if finish { Some(reach(false)?) } else { None };
        Ok(StockAt { section, skinned, to_finish })
    }

    /// Whether the tool touches none of it along `runs` (each with whether it closes), the skin a
    /// reader adds counted as stock: only sure air is.
    pub(crate) fn misses<'s, K: Regions>(
        &self,
        kernel: &K,
        runs: impl Iterator<Item = (&'s [Seg2], bool)>,
        stop: Stop,
    ) -> Result<bool, ToolpathError> {
        for (segs, closed) in runs {
            match clip::runs_in_stock(kernel, segs, closed, &[], self.for_pass(false, 0.0), stop) {
                Ok(runs) if !runs.iter().any(|r| r.kept()) => {}
                Err(ToolpathError::Cancelled) => return Err(ToolpathError::Cancelled),
                // Only a note goes by this: what can't be told is not said, and the passes stay.
                Ok(_) | Err(_) => return Ok(false),
            }
        }
        Ok(true)
    }

    /// Where a roughing pass is cut; `more` when another comes after it.
    pub(crate) fn for_pass(&self, more: bool, short: f64) -> clip::InStock<'_> {
        let (touch, reach) = self.to_finish.as_ref().filter(|_| !more).unwrap_or(&self.skinned);
        clip::InStock { touch, reach, short }
    }
}

/// The tool centres where a tool of radius `radius` could touch `section`, the material of
/// `remaining` in a band of heights (outside them it cuts air), and the same with [`STOCK_MARGIN`] more. With `skin`,
/// material no deeper than the stock's own excess (its skin and what a section adds) is not a touch,
/// as it may not be there: a pass goes round no corner in the air, and the roughing pass after it
/// takes what there was. A finish takes the wall's whole height at once, so nothing is left to it.
fn stock_reach<K: Regions>(
    kernel: &K,
    remaining: &dyn Remaining,
    section: &[Region2],
    radius: f64,
    skin: bool,
    stop: Stop,
) -> Result<(Vec<Region2>, Vec<Region2>), ToolpathError> {
    if section.is_empty() {
        return Ok((Vec::new(), Vec::new()));
    }
    let skin = if skin { crate::rough3d::wall_skin_allowed(remaining.wall_skin(), remaining.section_spread(STOCK_TOL)) } else { 0.0 };
    let touch = grown(kernel, section, (radius - skin).max(0.5 * radius))?;
    stop.check()?;
    Ok((touch, grown(kernel, section, radius + STOCK_MARGIN)?))
}

/// Most roughing (or finishing) passes a contour takes (as `doc` caps them).
pub const MAX_PASSES: u32 = 50;

/// Shortest lead arc a finish pass takes (mm); a shorter room gives no lead.
const MIN_LEAD: f64 = 0.05;

/// The largest lead arc that stays within `room` past a path `d` from the part when the pass
/// starts at a corner: the quarter-circle lead's far end is `radius` back along the path and
/// `radius` out from it, so on the corner's arc (radius `d` about the part's corner) it lies
/// `sqrt((d + radius)^2 + radius^2)` from the corner, more than `d + radius`. Solving that for
/// `d + room` gives the radius; on a straight side the lead then strays less than `room`.
fn lead_in_room(room: f64, d: f64) -> f64 {
    let d = d.max(0.0);
    let reach = (d + room).powi(2) - d * d;
    if !(room > 0.0 && reach > 0.0) {
        return 0.0;
    }
    ((d * d + 2.0 * reach).sqrt() - d) / 2.0
}

/// What the passes among fixtures left out and where they went straight down.
#[derive(Default)]
struct FenceLog {
    /// Stretches left out (fixture, length, start), kept only while `record` (the final depth).
    blocked: Vec<(String, f64, Vec2)>,
    record: bool,
    plunged: Option<Vec2>,
    /// Where the pass before ended its loop, before its lead-out: the moves so far, and the
    /// direction it ran there. `None` when the next pass can't go on from it.
    ended: Option<(usize, Vec2)>,
    /// The loops cut without compensation.
    comp: CompLog,
    met: Met,
    /// What a pass cut at its depth, stretch by stretch, less its leads.
    ran: Vec<Vec<Seg2>>,
    /// The lead-in arcs whole passes came in on, each with its depth.
    led: Vec<(f64, Seg2)>,
}

impl FenceLog {
    /// Whether a roughing pass came in on `lead`'s own arc at every one of `depths`, only farther
    /// from the wall: a lead starts out toward the wall, so the finish pass's comes down where theirs
    /// cut, all but [`LEAD_SLIVER`] of the tool.
    fn led_before(&self, lead: &Seg2, tool_radius: f64, depths: &[f64]) -> bool {
        let Seg2::Arc { radius: rho, .. } = *lead else { return false };
        let Some(toward) = lead.start_tangent().normalized() else { return false };
        let cut_there = |had: &Seg2| {
            let Seg2::Arc { radius, .. } = *had else { return false };
            let over = lead.start() - had.start();
            let (deep, aside) = (over.dot(toward), over.dot(toward.perp()).abs());
            radius >= rho - TOUCH && deep >= -TOUCH && aside + deep * deep / (2.0 * radius) <= LEAD_SLIVER * tool_radius
        };
        depths.iter().all(|z| self.led.iter().any(|(at, had)| at == z && cut_there(had)))
    }
}

/// How much of its radius a tool may come down on beside where a lead before it cut.
const LEAD_SLIVER: f64 = 0.04;

/// What a pass met: whether it left a stretch out for want of stock, and whether it cut any.
#[derive(Clone, Copy, Default)]
struct Met {
    air: bool,
    cut: bool,
}

/// How one pass is entered: from `z_above` to `z`, by a ramp, or a lead arc of at most
/// `lead_radius` (tried first when `lead_first`), or straight down; kept out of `fence`.
#[derive(Clone, Copy)]
struct Round<'a> {
    lead_radius: f64,
    z_above: f64,
    z: f64,
    lead_first: bool,
    fence: Option<&'a Fence>,
    /// Cutter compensation at the control ([`crate::comp`]).
    comp: Option<&'a Comp>,
    /// Where the stock is; `None` cuts full laps.
    stock: Option<clip::InStock<'a>>,
    /// The one loop to go round, stepping in from the pass before it ([`step_in`]) where that
    /// fits. `None` goes round every loop, each entered from above.
    only: Option<usize>,
    /// Whether it may be stepped into: not a wall whose start is picked, which starts there.
    steps_in: bool,
}

/// Most times a lead is slid along a pass to come back in clear of a fixture.
pub const MAX_LEAD_SLIDES: usize = 8;

/// One pass round every loop of `paths` at `round.z`, entered from `round.z_above` by a ramp
/// along the loop, or a lead arc (first, when `lead_first`), or straight down; where the loop
/// enters `round.fence`, cut there ([`cut_runs`]). Returns where the first loop was entered.
#[allow(clippy::too_many_arguments)]
fn pass_round<K: Regions>(
    kernel: &K,
    path: &mut Path,
    paths: &CentreLoops,
    passes: &Passes,
    tool_radius: f64,
    round: Round,
    mut tabs: Option<(&TabCut, &mut Vec<Vec2>)>,
    log: &mut FenceLog,
    stop: Stop,
) -> Result<Option<Vec2>, ToolpathError> {
    let Round { lead_radius, z_above, z, lead_first, fence, comp, stock, only, steps_in } = round;
    let mut first = None;
    for (k, lp) in paths.loops.iter().enumerate() {
        if only.is_some_and(|o| o != k) {
            continue;
        }
        stop.check()?;
        let ended = log.ended.take();
        // Under compensation: on its own leads, unless it lifts over tabs or round a fixture.
        if let Some(c) = comp {
            match comp_start(kernel, lp, paths, c, tool_radius, |_, _| true)? {
                None => log.comp.missed(paths, lp, z),
                Some((segs, leads)) => {
                    let fenced = match fence.filter(|f| !f.is_empty()) {
                        Some(f) => {
                            let runs = clip::runs(kernel, &segs, true, f, stop)?;
                            runs.iter().any(|r| r.dropped.is_some()) || !clip::clear_of(kernel, &comp::pieces(&segs, &leads), f, stop)?
                        }
                        None => false,
                    };
                    if tabs.is_some() || fenced {
                        let p = segs.first().map_or(Vec2::new(0.0, 0.0), |s| s.start());
                        log.comp.lifted.get_or_insert([p.x, p.y, z]);
                    } else {
                        // In no stock at all, left out; in any, cut whole.
                        if let Some(stock) = stock
                            && clip::runs_in_stock(kernel, &segs, true, &[], stock, stop)?.iter().all(|r| !r.kept())
                        {
                            log.met.air = true;
                            continue;
                        }
                        log.met.cut = true;
                        log.ran.push(segs.clone());
                        let (segs, leads) = past_start_comp(kernel, segs, leads, paths, Some(c), passes.overlap, fence.unwrap_or(&[]), stop)?;
                        first.get_or_insert(segs.first().map_or(Vec2::new(0.0, 0.0), |s| s.start()));
                        comp::cut(path, &segs, &leads, z_above, z, passes.ramp_angle, (passes.retract_height, passes.clearance_height), false)?;
                        continue;
                    }
                }
            }
        }
        let (segs, mut lead) = start_and_lead(kernel, lp, paths, lead_radius, tool_radius)?;
        let p = segs.first().map(|s| s.start()).unwrap_or(Vec2::new(0.0, 0.0));
        first.get_or_insert(p);
        if fence.is_some_and(|f| !f.is_empty()) || stock.is_some() {
            let f = fence.unwrap_or(&[]);
            let runs = match stock {
                Some(stock) => clip::runs_in_stock(kernel, &segs, true, f, stock, stop)?,
                None => clip::runs(kernel, &segs, true, f, stop)?,
            };
            log.met.air |= runs.iter().any(|r| r.air);
            if runs.iter().any(|r| !r.kept()) {
                log.met.cut |= runs.iter().any(|r| r.kept());
                log.ran.extend(runs.iter().filter(|r| r.kept()).map(|r| r.segs.clone()));
                let centres = tabs.as_mut().map(|(t, dropped)| (*t, t.centres(&paths.loops, k, &segs, dropped)));
                cut_runs(kernel, path, paths, passes, round, &segs, &runs, centres, f, log)?;
                continue;
            }
            if let Some((a, b)) = lead
                && !clip::clear_of(kernel, &[a, b], f, stop)?
            {
                lead = None;
                if passes.ramp_angle.is_none() {
                    log.plunged.get_or_insert(p);
                }
            }
        }
        log.met.cut = true;
        log.ran.push(segs.clone());
        let past = PastStart::of(kernel, &segs, paths, passes.overlap, lead.map(|(_, out)| out), fence.unwrap_or(&[]), stop)?;
        // On from the pass before, staying down.
        if steps_in
            && only.is_some()
            && let Some((mark, dir)) = ended
            && let Some((over, segs)) =
                step_in(kernel, path, mark, dir, lp, paths, z, tool_radius, STEP_IN_MOST * passes.stepover, fence.unwrap_or(&[]), stop)?
        {
            path.back_to(mark);
            path.segs_at(&over, z);
            path.segs_at(&segs, z);
            let mut out = None;
            if let Some((keep, place)) = &paths.keep
                && lead_radius > MIN_LEAD
                && let Some((_, arc)) = lead_at(kernel, &segs, keep, *place, lead_radius)?
                && clip::clear_of(kernel, &[arc], fence.unwrap_or(&[]), stop)?
            {
                out = Some(arc);
            }
            let past = PastStart::of(kernel, &segs, paths, passes.overlap, out, fence.unwrap_or(&[]), stop)?;
            path.segs_at(&past.over, z);
            log.ended = past.over.last().or(segs.last()).and_then(|s| s.end_tangent().normalized()).map(|d| (path.moves.len(), d));
            path.tagged(solidcraft_cam_model::MoveRole::LeadOut, |p| p.segs_at(past.lead_out.as_slice(), z));
            continue;
        }
        // A lead arc when asked first, or when there is no ramp to come down on.
        let ramp = passes.ramp_angle.filter(|_| z_above > z && !(lead_first && lead.is_some()));
        // Over tabs: the walk round the loop, as heights (the entry ramp's first, then the loop).
        let lap = length(&segs);
        let over = tabs.as_mut().and_then(|(t, dropped)| {
            let centres = t.centres(&paths.loops, k, &segs, dropped);
            let entry = ramp.map(|a| (z_above - z) / a.tan()).filter(|r| r.is_finite() && *r > TOL).unwrap_or(0.0);
            let len = entry + lap;
            let lifted = crate::tabs::profile(&centres, lap, len, t.half, z, t.top, t.ramp)?;
            let entered = crate::tabs::Profile::through(&[(0.0, z_above), (entry, z), (len, z)]);
            Some(if entry > 0.0 { lifted.max(&entered, len) } else { lifted })
        });
        if let Some(prof) = over {
            match (ramp, lead) {
                (None, Some((lead_in, lead_out))) => {
                    path.retract_and_enter(lead_in.start(), z, passes.retract_height, passes.clearance_height);
                    path.tagged(solidcraft_cam_model::MoveRole::LeadIn, |p| p.segs_at(&[lead_in], z));
                    log.led.push((z, lead_in));
                    crate::tabs::follow(path, &segs, &prof, None);
                    // Not up a tab a second time.
                    let on = prof.highest(0.0, length(&past.over)) <= z + TOL;
                    let lead_out = past.lead_out.filter(|_| on).unwrap_or(lead_out);
                    if on {
                        path.segs_at(&past.over, z);
                    }
                    path.tagged(solidcraft_cam_model::MoveRole::LeadOut, |p| p.segs_at(&[lead_out], z));
                }
                (Some(angle), _) => {
                    path.retract_and_enter(p, z_above, passes.retract_height, passes.clearance_height);
                    crate::tabs::follow(path, &segs, &prof, helix_entry(path, z_above - z, angle, lap));
                }
                (None, None) => {
                    path.retract_and_enter(p, z, passes.retract_height, passes.clearance_height);
                    crate::tabs::follow(path, &segs, &prof, None);
                }
            }
            continue;
        }
        match (ramp, lead) {
            (Some(angle), _) => {
                path.retract_and_enter(p, z_above, passes.retract_height, passes.clearance_height);
                let rest = path.helix_on_loop(&segs, z_above, z, angle);
                path.segs_at(&rest, z);
                let over = first_part(&rest, passes.overlap);
                path.segs_at(&over, z);
                log.ended = over.last().or(rest.last()).and_then(|s| s.end_tangent().normalized()).map(|d| (path.moves.len(), d));
            }
            (None, Some((lead_in, lead_out))) => {
                // Among fixtures the way round is kept out of them as the leads are.
                let clear = match fence.filter(|f| !f.is_empty()) {
                    Some(f) => clip::clear_of(kernel, &[rest_of_lead_circle(&lead_in)], f, stop)?,
                    None => true,
                };
                if !(clear && round_and_down(path, paths, &lead_in, &lead_out, z)) {
                    path.retract_and_enter(lead_in.start(), z, passes.retract_height, passes.clearance_height);
                }
                path.tagged(solidcraft_cam_model::MoveRole::LeadIn, |p| p.segs_at(&[lead_in], z));
                log.led.push((z, lead_in));
                path.segs_at(&segs, z);
                path.segs_at(&past.over, z);
                log.ended = past.over.last().or(segs.last()).and_then(|s| s.end_tangent().normalized()).map(|d| (path.moves.len(), d));
                path.tagged(solidcraft_cam_model::MoveRole::LeadOut, |p| p.segs_at(past.lead_out.as_slice(), z));
            }
            _ => {
                path.retract_and_enter(p, z, passes.retract_height, passes.clearance_height);
                path.segs_at(&segs, z);
                path.segs_at(&past.over, z);
                log.ended = past.over.last().or(segs.last()).and_then(|s| s.end_tangent().normalized()).map(|d| (path.moves.len(), d));
            }
        }
    }
    Ok(first)
}

/// What a closed pass runs again past its start, so that no mark is left where it came in, and its
/// way off from there.
struct PastStart {
    over: Vec<Seg2>,
    lead_out: Option<Seg2>,
}

/// The shares of the overlap asked for that are tried, till one has room for the lead out.
const OVERLAP_SHARES: [f64; 3] = [1.0, 0.5, 0.25];

impl PastStart {
    /// The first `overlap` of the closed pass `segs` (once round at most) again, and `lead_out`, its way
    /// off at its start, from the end of that. Where a wall or `fence` leaves no room there the overlap
    /// is shorter, or none.
    fn of<K: Regions>(
        kernel: &K,
        segs: &[Seg2],
        paths: &CentreLoops,
        overlap: f64,
        lead_out: Option<Seg2>,
        fence: &Fence,
        stop: Stop,
    ) -> Result<Self, ToolpathError> {
        let (Some(Seg2::Arc { radius, .. }), Some((keep, place))) = (lead_out, &paths.keep) else {
            return Ok(Self { over: first_part(segs, overlap), lead_out });
        };
        for share in OVERLAP_SHARES {
            let over = first_part(segs, share * overlap);
            if over.is_empty() {
                break;
            }
            if let Some((_, out)) = lead_at(kernel, &on_from(segs, share * overlap), keep, *place, radius)?
                && clip::clear_of(kernel, &[out], fence, stop)?
            {
                return Ok(Self { over, lead_out: Some(out) });
            }
        }
        Ok(Self { over: Vec::new(), lead_out })
    }
}

/// The compensated pass `segs` on `leads` run on past its start as [`PastStart::of`] says, its way off
/// from there.
#[allow(clippy::too_many_arguments)]
pub(crate) fn past_start_comp<K: Regions>(
    kernel: &K,
    mut segs: Vec<Seg2>,
    leads: comp::Leads,
    paths: &CentreLoops,
    comp: Option<&Comp>,
    overlap: f64,
    fence: &Fence,
    stop: Stop,
) -> Result<(Vec<Seg2>, comp::Leads), ToolpathError> {
    let (Some(comp), Some((keep, place))) = (comp, &paths.keep) else { return Ok((segs, leads)) };
    for share in OVERLAP_SHARES {
        let over = first_part(&segs, share * overlap);
        if over.is_empty() {
            break;
        }
        let rest = on_from(&segs, share * overlap);
        if let Some(there) = comp::leads_at(kernel, &rest, keep, *place, comp)?
            && clip::clear_of(kernel, &comp::pieces(&rest, &there), fence, stop)?
        {
            segs.extend(over);
            return Ok((segs, comp::Leads { arc_out: there.arc_out, end: there.end, ..leads }));
        }
    }
    Ok((segs, leads))
}

/// The first `d` of `segs`, all of it at most.
pub(crate) fn first_part(segs: &[Seg2], d: f64) -> Vec<Seg2> {
    let mut left = d;
    let mut out = Vec::new();
    for s in segs {
        if !(left > TOL) {
            break;
        }
        let len = s.length();
        if len <= left + TOL {
            out.push(*s);
        } else {
            out.push(s.part(0.0, left / len));
        }
        left -= len;
    }
    out
}

/// The closed pass `segs` from `d` along it, or from its start where that is all of it.
fn on_from(segs: &[Seg2], d: f64) -> Vec<Seg2> {
    let rest = clip::from_distance(segs, d);
    if rest.is_empty() { segs.to_vec() } else { rest }
}

/// How far along the next pass, in steps across to it, the way over from the pass before runs:
/// longer turns wider and bites in more slowly.
const STEP_IN_ALONG: [f64; 3] = [3.0, 2.0, 1.5];

/// The widest step across fed at full depth, in stepovers: a square corner makes one of 1.41. A
/// wider one is to another loop, or over a pass that was left out, through stock nothing cut
/// (Verify Vera, 2026-12-23).
const STEP_IN_MOST: f64 = 1.5;

/// The way from the end of the pass before (after `mark` moves of `path`, running along `dir`) into
/// the loop `lp` at the same depth `z`, and that loop from where it is met: two arcs that ease
/// across the step, so the bite grows from nothing to the stepover and the tool neither lifts nor
/// comes straight down (SurfCAM row 18, 2026-12-23: six lifts a depth). `None` where they would
/// touch the finished side, `fence`, or stock past the pass before, turn tighter than half the
/// tool's radius, or step across more than `most`.
#[allow(clippy::too_many_arguments)]
fn step_in<K: Regions>(
    kernel: &K,
    path: &Path,
    mark: usize,
    dir: Vec2,
    lp: &Loop2,
    paths: &CentreLoops,
    z: f64,
    tool_radius: f64,
    most: f64,
    fence: &Fence,
    stop: Stop,
) -> Result<Option<(Vec<Seg2>, Vec<Seg2>)>, ToolpathError> {
    let (Some((keep, place)), Some(at)) = (&paths.keep, mark.checked_sub(1).and_then(|i| path.moves.get(i)).map(|m| m.to)) else {
        return Ok(None);
    };
    if (at[2] - z).abs() > TOL {
        return Ok(None);
    }
    let from = Vec2::new(at[0], at[1]);
    let (i, t) = nearest_on(lp, from);
    let round = split_full_circles(restart_loop(lp, i, t));
    let across = |q: Vec2| lp.segs.iter().map(|s| s.distance_to(q)).fold(f64::INFINITY, f64::min);
    let step = across(from);
    if step <= TOL || step > most {
        return Ok(None);
    }
    for along in STEP_IN_ALONG {
        if along * step > 0.5 * length(&round) {
            continue;
        }
        let Some(to) = clip::from_distance(&round, along * step).first().map(|s| s.start()) else { continue };
        let (i, t) = nearest_on(lp, to);
        let segs = split_full_circles(restart_loop(lp, i, t));
        let Some(first) = segs.first() else { continue };
        let Some(over) = first.start_tangent().normalized().and_then(|d| two_arcs(from, dir, first.start(), d)) else { continue };
        let wide = over.iter().all(|s| !matches!(s, Seg2::Arc { radius, .. } if *radius < 0.5 * tool_radius));
        // Between the two passes all the way: never past the one before, into stock it left.
        let between = over.iter().all(|s| (1..=8).all(|k| across(s.point_at(f64::from(k) / 8.0)) <= step + TOUCH));
        let clear = |s: &Seg2| {
            !keep
                .iter()
                .flat_map(|r| r.loops())
                .flat_map(|lp| &lp.segs)
                .any(|k| seg_meets_seg(s, k).into_iter().any(|q| q.dist(first.start()) > TOUCH))
        };
        if !(wide && between && over.iter().all(clear)) {
            continue;
        }
        let q = over.first().map_or(from, |s| s.mid());
        let mut inside = false;
        for region in keep {
            inside |= crate::place::place_of(kernel, region, q)? == RegionPlace::Inside;
        }
        if inside == (*place == RegionPlace::Inside) && clip::clear_of(kernel, &over, fence, stop)? {
            return Ok(Some((over, segs)));
        }
    }
    Ok(None)
}

/// Two arcs from `a` (running along the unit `da`) to `b` (along the unit `db`), meeting in one
/// direction halfway. `None` when there is no such pair going forward.
fn two_arcs(a: Vec2, da: Vec2, b: Vec2, db: Vec2) -> Option<Vec<Seg2>> {
    let v = b - a;
    let both = da + db;
    let apart = 2.0 * (1.0 - da.dot(db));
    let d = if apart.abs() < 1e-9 { v.dot(v) / (4.0 * v.dot(db)) } else { ((v.dot(both).powi(2) + apart * v.dot(v)).sqrt() - v.dot(both)) / apart };
    if !(d.is_finite() && d > TOL) {
        return None;
    }
    let m = (a + b + (da - db) * d) * 0.5;
    let arc = |p: Vec2, dir: Vec2, q: Vec2| -> Seg2 {
        let c = q - p;
        let n = dir.perp();
        let off = n.dot(c);
        if off.abs() < 1e-9 * c.length() {
            return Seg2::Line { a: p, b: q };
        }
        let signed = c.dot(c) / (2.0 * off);
        let center = p + n * signed;
        Seg2::Arc { center, radius: signed.abs(), start: (p - center).angle(), sweep: 2.0 * dir.cross(c).atan2(dir.dot(c)) }
    };
    let one = arc(a, da, m);
    let two = arc(m, one.end_tangent().normalized()?, b);
    Some(vec![one, two])
}

/// The half of the lead circle between the end of the lead-out and the start of `lead_in`, on the
/// free side: the lead-in and lead-out are its other two quarters.
fn rest_of_lead_circle(lead_in: &Seg2) -> Seg2 {
    match *lead_in {
        Seg2::Arc { center, radius, start, sweep } => {
            Seg2::Arc { center, radius, start: start - sweep.signum() * std::f64::consts::PI, sweep: sweep.signum() * std::f64::consts::PI }
        }
        other => other,
    }
}

/// From the end of a pass's lead-out down to `z` at the start of the next pass's `lead_in`,
/// round the rest of the lead circle: off the part, without lifting and going straight down
/// beside it (George, 2026-12-23: "Go round and down"). It can come down through stock no pass
/// has cut, so it is fed all the way: at the cutting feed, slowed where that would go down faster
/// than the plunge feed. Returns whether it was done: only from right above, a depth down, and
/// where the circle meets the kept-out region nowhere but where the pass touches it. A pass that
/// is not whole, one on a ramp and an open chain lift.
fn round_and_down(path: &mut Path, paths: &CentreLoops, lead_in: &Seg2, lead_out: &Seg2, z: f64) -> bool {
    let Some([x, y, from]) = path.pos() else { return false };
    let (end, touch) = (lead_out.end(), lead_in.end());
    let drop = from - z;
    // A pass that ran on past its start came off a little farther on: back over there first, where the
    // two ways off have cut.
    let back = Seg2::Line { a: Vec2::new(x, y), b: end };
    let near = matches!(*lead_in, Seg2::Arc { radius, .. } if back.length() <= radius);
    if drop <= TOL || !(near || back.length() <= 1e-6) {
        return false;
    }
    let half = rest_of_lead_circle(lead_in);
    let joins = half.start().dist(end) <= 1e-6 && half.end().dist(lead_in.start()) <= 1e-6;
    let meets = paths.keep.iter().flat_map(|(regions, _)| regions.iter()).flat_map(|r| r.loops()).flat_map(|lp| lp.segs.iter()).any(|seg| {
        arc_meets_seg(&half, seg).into_iter().any(|q| q.dist(touch) > TOUCH) || (back.length() > 1e-6 && !seg_meets_seg(&back, seg).is_empty())
    });
    if !joins || meets {
        return false;
    }
    let feeds = path.feeds();
    let feed = feeds.cutting.min(feeds.plunge * half.length().hypot(drop) / drop);
    if back.length() > 1e-6 {
        path.tagged(solidcraft_cam_model::MoveRole::LeadOut, |p| p.segs_at(&[back], from));
    }
    path.tagged(solidcraft_cam_model::MoveRole::LeadIn, |p| p.seg(&half, from, z, feed));
    true
}

/// How a stretch of a pass among fixtures is entered.
enum Entry {
    /// Down a ramp of this length along the stretch.
    Ramp(f64),
    /// On this lead arc.
    Lead(Seg2),
    /// Straight down.
    Down,
}

/// One pass round the loop `segs` (restarted where the pass starts) where it enters `fence`:
/// the kept `runs` cut one by one, each entered as [`contour_passes_around`] says, the tool
/// lifting straight up at each one's end (the end is on the keep-out's edge, clear all the way
/// up to the raised retract height). Each dropped run is logged with the length the next kept
/// run's lead slid past.
#[allow(clippy::too_many_arguments)]
fn cut_runs<K: Regions>(
    kernel: &K,
    path: &mut Path,
    paths: &CentreLoops,
    passes: &Passes,
    round: Round,
    segs: &[Seg2],
    runs: &[Run],
    tabs: Option<(&TabCut, Vec<f64>)>,
    fence: &Fence,
    log: &mut FenceLog,
) -> Result<(), ToolpathError> {
    let Round { lead_radius, z_above, z, lead_first, .. } = round;
    let lap = length(segs);
    let mut skipped = vec![0.0; runs.len()];
    for (j, r) in runs.iter().enumerate() {
        if !r.kept() {
            continue;
        }
        // After air the stretch starts clear of the stock: straight down, then into it along
        // the pass. A ramp or a slid lead would leave stock standing.
        let off_stock = runs.get((j + runs.len() - 1) % runs.len()).is_some_and(|before| before.air);
        let len = r.len();
        if len <= TOL {
            continue;
        }
        // Heights along the stretch: over the tabs where they stand, else the depth.
        let base = tabs
            .as_ref()
            .and_then(|(t, centres)| crate::tabs::profile(centres, lap, r.from + len, t.half, z, t.top, t.ramp))
            .map(|p| p.window(r.from, r.from + len))
            .unwrap_or_else(|| crate::tabs::Profile::flat(z, len));
        let ramp = passes
            .ramp_angle
            .filter(|_| z_above > z + TOL)
            .map(|a| (z_above - z) / a.tan())
            .filter(|run| run.is_finite() && *run > TOL && *run <= len - TOL);
        let lead = || lead_on_run(kernel, paths, lead_radius, &r.segs, len, &base, z, fence);
        let (d, how) = match (lead_first, ramp) {
            _ if off_stock => (0.0, Entry::Down),
            (true, ramp) => match lead()? {
                Some((d, arc)) => (d, Entry::Lead(arc)),
                None => (0.0, ramp.map_or(Entry::Down, Entry::Ramp)),
            },
            (false, Some(run)) => (0.0, Entry::Ramp(run)),
            (false, None) => lead()?.map_or((0.0, Entry::Down), |(d, arc)| (d, Entry::Lead(arc))),
        };
        skipped[j] = d;
        let rest = clip::from_distance(&r.segs, d);
        let rest_len = len - d;
        let prof = base.window(d, len);
        let Some(p) = rest.first().map(|s| s.start()) else { continue };
        match how {
            Entry::Ramp(run) => {
                path.retract_and_enter(p, z_above.max(prof.start()), passes.retract_height, passes.clearance_height);
                let entered = crate::tabs::Profile::through(&[(0.0, z_above), (run, z), (rest_len, z)]);
                crate::tabs::follow(path, &rest, &prof.max(&entered, rest_len), None);
            }
            Entry::Lead(arc) => {
                path.retract_and_enter(arc.start(), z, passes.retract_height, passes.clearance_height);
                path.segs_at(&[arc], z);
                crate::tabs::follow(path, &rest, &prof, None);
            }
            Entry::Down => {
                path.retract_and_enter(p, prof.start(), passes.retract_height, passes.clearance_height);
                if !off_stock && (passes.ramp_angle.is_some() || lead_radius > MIN_LEAD) {
                    log.plunged.get_or_insert(p);
                }
                crate::tabs::follow(path, &rest, &prof, None);
            }
        }
    }
    if log.record {
        for (j, r) in runs.iter().enumerate() {
            let (Some(name), Some(p)) = (&r.dropped, r.blocked_from.or(r.segs.first().map(|s| s.start()))) else { continue };
            let next = skipped.get((j + 1) % runs.len()).copied().unwrap_or(0.0);
            log.blocked.push((name.clone(), r.len() + next, p));
        }
    }
    Ok(())
}

/// A lead arc onto the kept stretch `run` (length `len`, heights `base`) clear of `fence`: at
/// its start, from behind or else from ahead, or slid along it a lead's width at a time (at most
/// [`MAX_LEAD_SLIDES`] times), never onto a tab or over one, with how far it slid. `None` with no
/// lead wanted or none fitting.
///
/// A stretch that starts where the keep-out ends has no room behind it, and sliding left a lead's
/// width of the wall standing right beside the part (George's comparison part 8, 2026-12-23). The
/// lead-out's arc run backwards touches down at the same point from the open side; the tool stops
/// there and goes on, as it stops at the stretch's other end.
#[allow(clippy::too_many_arguments)]
fn lead_on_run<K: Regions>(
    kernel: &K,
    paths: &CentreLoops,
    radius: f64,
    run: &[Seg2],
    len: f64,
    base: &crate::tabs::Profile,
    z: f64,
    fence: &Fence,
) -> Result<Option<(f64, Seg2)>, ToolpathError> {
    let (Some((keep, place)), true) = (&paths.keep, radius > MIN_LEAD) else {
        return Ok(None);
    };
    let step = 2.0 * radius;
    for k in 0..=MAX_LEAD_SLIDES {
        let d = k as f64 * step;
        if d + step > len + TOL {
            break;
        }
        if base.window(d, len).start() > z + TOL {
            continue;
        }
        let rest = clip::from_distance(run, d);
        let Some((behind, out)) = lead_at(kernel, &rest, keep, *place, radius)? else {
            continue;
        };
        // Neither arc over a tab: it is at depth all along, beside as much of the wall as it is long.
        for (arc, from, to) in [(behind, d - behind.length(), d), (out.reversed(), d, d + out.length())] {
            if base.highest(from.max(0.0), to.min(len)) <= z + TOL && clip::clear_of(kernel, &[arc], fence, Stop::NEVER)? {
                return Ok(Some((d, arc)));
            }
        }
    }
    Ok(None)
}

/// The tool-centre loops of a contour, oriented for climb milling (material on the tool's
/// right), and the region the tool centre may not enter for its leads.
pub struct CentreLoops {
    pub loops: Vec<Loop2>,
    /// The tool centre must stay `Outside` (outside contours) or `Inside` (inside contours) this
    /// region; `None` for a contour on the boundary.
    pub keep: Option<(Vec<Region2>, RegionPlace)>,
    /// A picked start in the operation's plane (George, 2026-12-07): each loop starts at its
    /// point nearest it instead of at a corner. `None`: [`starts`] chooses.
    pub entry: Option<Vec2>,
}

/// The loops the tool centre follows for a contour on `side` of `regions`, leaving `stock`.
pub fn centre_loops<K: Regions>(
    kernel: &K,
    regions: &[Region2],
    cutter: Cutter,
    side: Side,
    stock: f64,
    stop: Stop,
) -> Result<CentreLoops, ToolpathError> {
    let d = cutter.radius + stock;
    if d <= 0.0 && side != Side::On {
        return Err(ToolpathError::Parameter { name: "radial stock to leave", value: stock });
    }
    match side {
        Side::Outside => {
            let mut grown = Vec::new();
            for apart in one_inside_another(kernel, regions)? {
                grown.extend(offset_regions_until(kernel, &apart, d, stop)?);
            }
            // Round the outside clockwise: the part is on the right.
            let loops = grown.iter().map(|r| r.outer.reversed()).collect();
            Ok(CentreLoops { loops, keep: Some((grown, RegionPlace::Outside)), entry: None })
        }
        Side::Inside => {
            let shrunk = offset_regions_until(kernel, regions, -d, stop)?;
            if shrunk.is_empty() {
                return Err(ToolpathError::ToolDoesNotFit);
            }
            // Outer loops counter-clockwise and holes clockwise already put the wall on the right.
            let loops = shrunk.iter().flat_map(|r| r.loops().cloned()).collect();
            Ok(CentreLoops { loops, keep: Some((shrunk, RegionPlace::Inside)), entry: None })
        }
        Side::On => Ok(CentreLoops { loops: regions.iter().flat_map(|r| r.loops().cloned()).collect(), keep: None, entry: None }),
    }
}

/// Whether `r` stands wholly inside `round`'s outline, touching it nowhere: a boss and the floor it
/// stands on, both picked.
pub fn stands_inside<K: Regions>(kernel: &K, r: &Region2, round: &Region2) -> Result<bool, ToolpathError> {
    let bounds = |r: &Region2| {
        let (mut lo, mut hi) = (Vec2::new(f64::INFINITY, f64::INFINITY), Vec2::new(f64::NEG_INFINITY, f64::NEG_INFINITY));
        for b in r.outer.segs.iter().map(Seg2::bounds) {
            lo = Vec2::new(lo.x.min(b.min.x), lo.y.min(b.min.y));
            hi = Vec2::new(hi.x.max(b.max.x), hi.y.max(b.max.y));
        }
        (lo, hi)
    };
    let ((lo, hi), (l, h)) = (bounds(r), bounds(round));
    // The one it stands in is wider than it both ways.
    if r.outer.segs.is_empty() || !(l.x < lo.x && l.y < lo.y && h.x > hi.x && h.y > hi.y) {
        return Ok(false);
    }
    let round = Region2 { outer: round.outer.clone(), holes: Vec::new() };
    for p in r.outer.segs.iter().flat_map(|s| [s.start(), s.point_at(0.5)]) {
        if kernel.region_place(&round, p).map_err(ToolpathError::kernel)? != RegionPlace::Inside {
            return Ok(false);
        }
    }
    Ok(true)
}

/// `regions` in groups grown apart: an outline standing inside another ([`stands_inside`]) is gone
/// round on its own. Grown together with the one round it, it would be lost in it, and never cut.
fn one_inside_another<K: Regions>(kernel: &K, regions: &[Region2]) -> Result<Vec<Vec<Region2>>, ToolpathError> {
    let mut groups: Vec<Vec<Region2>> = Vec::new();
    for (i, r) in regions.iter().enumerate() {
        let mut deep = 0;
        for (j, round) in regions.iter().enumerate() {
            deep += usize::from(i != j && stands_inside(kernel, r, round)?);
        }
        if groups.len() <= deep {
            groups.resize(deep + 1, Vec::new());
        }
        if let Some(group) = groups.get_mut(deep) {
            group.push(r.clone());
        }
    }
    groups.retain(|g| !g.is_empty());
    Ok(groups)
}

/// How near `p` (mm) a lead arc may meet the contour: they touch there, and a tangent meeting
/// comes back from the circle-line maths as two points up to the square root of rounding apart.
const TOUCH: f64 = 1e-3;

/// Where a contour starts, best first: its corners, so the mark the lead leaves on the wall sits
/// at a corner rather than in the middle of a face (George, 2026-12-07). A corner is a joint
/// where the path turns by at least [`CORNER_TURN`], or the middle of an arc of at least that
/// sweep no wider than twice the tool radius (the arc a tool centre runs round an outside
/// corner, or a small fillet). The sharpest turn comes first; the middle of the longest segment
/// comes last, for a loop with no corner (a circle).
fn starts(lp: &Loop2, tool_radius: f64) -> Vec<(usize, f64)> {
    let n = lp.segs.len();
    let mut corners: Vec<(f64, usize, f64)> = Vec::new();
    for (i, seg) in lp.segs.iter().enumerate() {
        let prev = &lp.segs[(i + n - 1) % n];
        if let (Some(a), Some(b)) = (prev.end_tangent().normalized(), seg.start_tangent().normalized()) {
            let turn = a.dot(b).clamp(-1.0, 1.0).acos();
            if turn >= CORNER_TURN {
                corners.push((turn, i, 0.0));
            }
        }
        if let Seg2::Arc { radius, sweep, .. } = seg
            && sweep.abs() >= CORNER_TURN
            && *radius <= 2.0 * tool_radius + TOL
        {
            corners.push((sweep.abs(), i, 0.5));
        }
    }
    corners.sort_by(|a, b| b.0.total_cmp(&a.0));
    let mut out: Vec<(usize, f64)> = corners.into_iter().map(|(_, i, t)| (i, t)).collect();
    let longest = lp.segs.iter().enumerate().max_by(|a, b| a.1.length().total_cmp(&b.1.length())).map(|(i, _)| i).unwrap_or(0);
    out.push((longest, 0.5));
    out
}

/// The segment of `lp` and the parameter on it (0..1) of its point nearest `q`.
pub(crate) fn nearest_on(lp: &Loop2, q: Vec2) -> (usize, f64) {
    let mut best = (0, 0.0, f64::INFINITY);
    for (i, seg) in lp.segs.iter().enumerate() {
        let t = seg.closest_param(q);
        let d = seg.point_at(t).dist(q);
        if d < best.2 {
            best = (i, t, d);
        }
    }
    (best.0, best.1)
}

/// The least turn (radians) that makes a corner to start a contour at: 30°.
pub const CORNER_TURN: f64 = std::f64::consts::FRAC_PI_6;

/// `lp` restarted where its compensation leads fit ([`comp::leads_at`]), with them: at the
/// picked start (`paths.entry`), else at its corners ([`starts`]; a sharp one tried again along
/// the side after it) but never in the middle of an arc (the arc a tool centre runs round an
/// outside corner is a corner of no radius on the part's edge, where the control can't start
/// compensation), else in the middle of its sides, longest first. `None` with no room anywhere,
/// or no side to compensate (a contour on the edge).
pub(crate) fn comp_start<K: Regions>(
    kernel: &K,
    lp: &Loop2,
    paths: &CentreLoops,
    comp: &Comp,
    tool_radius: f64,
    clear: impl Fn(&[Seg2], Vec2) -> bool,
) -> Result<Option<(Vec<Seg2>, comp::Leads)>, ToolpathError> {
    let Some((keep, place)) = &paths.keep else { return Ok(None) };
    let mut candidates: Vec<(usize, f64)> = match paths.entry {
        Some(q) => vec![nearest_on(lp, q)],
        None => starts(lp, tool_radius).into_iter().filter(|&(i, t)| !(t > 0.0 && matches!(lp.segs.get(i), Some(Seg2::Arc { .. })))).collect(),
    };
    if paths.entry.is_none() {
        let mut sides: Vec<usize> = (0..lp.segs.len()).filter(|&i| matches!(lp.segs[i], Seg2::Line { .. })).collect();
        sides.sort_by(|&a, &b| lp.segs[b].length().total_cmp(&lp.segs[a].length()));
        candidates.extend(sides.into_iter().map(|i| (i, 0.5)));
        if candidates.is_empty() {
            candidates.push((0, 0.0));
        }
    }
    let reach = comp.straight.max(2.0 * comp.radius);
    for (i, t) in candidates {
        let mut tries = vec![t];
        if t <= 0.0
            && let Some(seg) = lp.segs.get(i)
            && seg.length() > 2.0 * reach
        {
            tries.push(reach / seg.length());
        }
        for t in tries {
            let segs = split_full_circles(restart_loop(lp, i, t));
            if let Some(leads) = comp::leads_at(kernel, &segs, keep, *place, comp)?
                && clear(&comp::pieces(&segs, &leads), segs.first().map_or(leads.start, |s| s.start()))
            {
                return Ok(Some((segs, leads)));
            }
        }
    }
    Ok(None)
}

/// `lp` restarted at its picked start (`paths.entry`, its point nearest the pick), else at its
/// first start ([`starts`]) where a lead of at most `radius` fits on the
/// free side (at a sharp inside corner, two lead radii along the side after it), with the lead-in and lead-out arcs there. With no lead wanted, or none fitting
/// anywhere, it starts in the middle of its longest side with no lead: a plunge or ramp at a
/// corner would go in against two walls at once (Bench Ben, #208).
fn start_and_lead<K: Regions>(
    kernel: &K,
    lp: &Loop2,
    paths: &CentreLoops,
    radius: f64,
    tool_radius: f64,
) -> Result<(Vec<Seg2>, Option<(Seg2, Seg2)>), ToolpathError> {
    let candidates = match paths.entry {
        Some(q) => vec![nearest_on(lp, q)],
        None => starts(lp, tool_radius),
    };
    let restart = |(i, t): (usize, f64)| split_full_circles(restart_loop(lp, i, t));
    let plain = candidates.last().copied().unwrap_or((0, 0.5));
    if restart(plain).is_empty() {
        return Err(ToolpathError::NoGeometry);
    }
    let (Some((keep, place)), true) = (&paths.keep, radius > TOL) else {
        return Ok((restart(plain), None));
    };
    for &(i, t) in &candidates {
        // A lead arc set right at a sharp inside corner would run back over the wall before it:
        // a joint that fails is tried again a lead's width (two radii) along its side, so the
        // mark still sits by the corner.
        let mut tries = vec![t];
        if t <= 0.0
            && let Some(seg) = lp.segs.get(i)
            && seg.length() > 4.0 * radius
        {
            tries.push(2.0 * radius / seg.length());
        }
        for t in tries {
            let segs = restart((i, t));
            if let Some(lead) = lead_at(kernel, &segs, keep, *place, radius)? {
                return Ok((segs, Some(lead)));
            }
        }
    }
    Ok((restart(plain), None))
}

/// The lead-in and lead-out arcs (at most `radius`, halved up to three times to fit) at the start
/// of `segs`, on the free side, meeting no loop of `keep` but where they touch the contour.
fn lead_at<K: Regions>(kernel: &K, segs: &[Seg2], keep: &[Region2], place: RegionPlace, radius: f64) -> Result<Option<(Seg2, Seg2)>, ToolpathError> {
    let Some(first) = segs.first() else {
        return Ok(None);
    };
    let p = first.start();
    let Some(d) = first.start_tangent().normalized() else {
        return Ok(None);
    };
    // An outline round this one (a floor picked with the boss on it) is no wall to a lead of this
    // one, which stands on it: the floor's own walls are the fence's.
    let mid = first.mid();
    let mut own: Vec<&Region2> = Vec::new();
    for region in keep {
        if place != RegionPlace::Outside || kernel.region_place(region, mid).map_err(ToolpathError::kernel)? != RegionPlace::Inside {
            own.push(region);
        }
    }
    let free = d.perp();
    let mut rho = radius;
    for _ in 0..4 {
        let c = p + free * rho;
        let lead_in = Seg2::Arc { center: c, radius: rho, start: (-d).angle(), sweep: std::f64::consts::FRAC_PI_2 };
        let lead_out = Seg2::Arc { center: c, radius: rho, start: (-free).angle(), sweep: std::f64::consts::FRAC_PI_2 };
        // Exact: neither arc meets a loop of the kept-out region except where it touches the
        // contour at `p`, and the lead-in's middle lies on the free side.
        let mut fits = true;
        'loops: for region in own.iter() {
            for lp in region.loops() {
                for seg in &lp.segs {
                    let meets = arc_meets_seg(&lead_in, seg).into_iter().chain(arc_meets_seg(&lead_out, seg));
                    if meets.into_iter().any(|q| q.dist(p) > TOUCH) {
                        fits = false;
                        break 'loops;
                    }
                }
            }
        }
        if fits {
            let q = lead_in.mid();
            let mut inside_any = false;
            for region in own.iter() {
                inside_any |= crate::place::place_of(kernel, region, q)? == RegionPlace::Inside;
            }
            fits = match place {
                RegionPlace::Outside => !inside_any,
                _ => inside_any,
            };
        }
        if fits {
            return Ok(Some((lead_in, lead_out)));
        }
        rho /= 2.0;
    }
    Ok(None)
}

/// How far along the walk round a loop `lap` long the way down of `drop` at `angle` runs at
/// [`helix_feed`], and that feed: where it goes all the way round, and so is the cut itself.
fn helix_entry(path: &Path, drop: f64, angle: f64, lap: f64) -> Option<(f64, f64)> {
    let run = drop / angle.tan();
    (run.is_finite() && run >= lap - TOL).then(|| (run, crate::build::helix_feed(&path.feeds(), angle)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use solidcraft_cam_model::{Coolant, MoveKind};
    use solidcraft_kernel::backend::Solidcore;

    #[test]
    fn a_lead_counts_as_cut_only_with_a_roughing_lead_at_every_depth() {
        let lead = |aside: f64| Seg2::Arc { center: Vec2::new(aside, 0.0), radius: 4.0, start: 0.0, sweep: 1.5 };
        let log = |led: &[(f64, f64)]| FenceLog { led: led.iter().map(|&(z, aside)| (z, lead(aside))).collect(), ..Default::default() };
        let depths = [-3.0, -6.0];
        assert!(log(&[(-3.0, 0.0), (-6.0, 0.0)]).led_before(&lead(0.0), 5.0, &depths));
        // Two passes at one depth say nothing of the other.
        assert!(!log(&[(-3.0, 0.0), (-3.0, 0.0)]).led_before(&lead(0.0), 5.0, &depths));
        // Nor does one that came down somewhere else.
        assert!(!log(&[(-3.0, 0.0), (-6.0, 3.0)]).led_before(&lead(0.0), 5.0, &depths));
    }

    #[test]
    fn a_pass_is_stepped_into_only_from_the_one_beside_it() {
        // Two islands 40 apart, whose loops two passes may list in another order, and a pass
        // left out between two others: the tool would feed at full depth across what is between.
        let ring = |x: f64, left: f64| {
            let island = Region2 { outer: Loop2::circle(Vec2::new(x, 0.0), 10.0), holes: Vec::new() };
            centre_loops(&Solidcore, &[island], Cutter { radius: 5.0, centre_cutting: None, corner: 0.0 }, Side::Outside, left, Stop::NEVER).unwrap()
        };
        let mut path = Path::new(feeds());
        let out = split_full_circles(ring(0.0, 8.0).loops[0].segs.clone());
        path.retract_and_enter(out[0].start(), -3.0, 5.0, 15.0);
        path.segs_at(&out, -3.0);
        let (mark, dir) = (path.moves.len(), out.last().unwrap().end_tangent().normalized().unwrap());
        let into = |paths: &CentreLoops| {
            step_in(&Solidcore, &path, mark, dir, &paths.loops[0], paths, -3.0, 5.0, STEP_IN_MOST * 4.0, &[], Stop::NEVER).unwrap().is_some()
        };
        assert!(into(&ring(0.0, 4.0)), "the pass beside it");
        assert!(!into(&ring(0.0, 0.0)), "over a pass left out");
        assert!(!into(&ring(40.0, 4.0)), "the other island");
    }

    fn feeds() -> Feeds {
        Feeds {
            spindle_rpm: 8000.0,
            cutting: 1000.0,
            plunge: 300.0,
            ramp: 500.0,
            coolant: Coolant::Off,
            feed_plane: None,
            light_cuts: 1.0,
            both_ways: false,
            link: None,
        }
    }

    fn box_of(w: f64, h: f64) -> Region2 {
        let at = |x: f64, y: f64| Vec2::new(x, y);
        let segs = [(at(0.0, 0.0), at(w, 0.0)), (at(w, 0.0), at(w, h)), (at(w, h), at(0.0, h)), (at(0.0, h), at(0.0, 0.0))];
        Region2 { outer: Loop2 { segs: segs.map(|(a, b)| Seg2::Line { a, b }).to_vec() }, holes: Vec::new() }
    }

    /// The moves from the end of one depth's lead-out to the start of the next depth's lead-in,
    /// at the height each ends, for a contour of `r` in inches.
    fn between_depths(r: Region2, side: Side, lead: f64) -> (Vec<Move>, [f64; 3]) {
        const INCH: f64 = 25.4;
        let p = Passes {
            top: 0.0,
            bottom: -0.5 * INCH,
            stepdown: 0.25 * INCH,
            stepover: 0.1 * INCH,
            radial_stock_to_leave: 0.0,
            axial_stock_to_leave: 0.0,
            clearance_height: 15.0,
            retract_height: 5.0,
            ramp_angle: None,
            lead_radius: lead * INCH,
            helix_diameter: None,
            feed_height: None,
            height_refs: None,
            leads: None,
            overlap: 0.0,
        };
        let moves =
            contour(&Solidcore, &[r], Cutter { radius: 0.25 * INCH, centre_cutting: None, corner: 0.0 }, side, &p, &feeds(), Stop::NEVER).unwrap();
        let cut: Vec<&Move> = moves.iter().filter(|m| !matches!(m.kind, MoveKind::Section { .. })).collect();
        let last = cut.iter().rposition(|m| (m.to[2] + 0.25 * INCH).abs() < 1e-9).unwrap();
        let next = (last + 1..cut.len()).find(|&i| (cut[i].to[2] + 0.5 * INCH).abs() < 1e-9).unwrap();
        (cut[last + 1..=next].iter().map(|m| (*m).clone()).collect(), cut[last].to)
    }

    #[test]
    fn a_contour_goes_round_and_down_to_its_next_depth_off_the_part() {
        // Outside a 4 x 2 in block, two depths .25 in apart, a .1 in lead: from the end of the
        // lead-out the tool goes half way round the lead circle and .25 in down in one arc.
        const INCH: f64 = 25.4;
        let block = || box_of(4.0 * INCH, 2.0 * INCH);
        let (down, from) = between_depths(block(), Side::Outside, 0.1);
        assert_eq!(down.len(), 1, "{down:?}");
        let MoveKind::Arc { center, .. } = down[0].kind else { panic!("{down:?}") };
        let (to, r) = (down[0].to, 0.1 * INCH);
        assert!(((from[0] - center[0]).hypot(from[1] - center[1]) - r).abs() < 1e-6);
        assert!((from[0] + to[0] - 2.0 * center[0]).abs() < 1e-6 && (from[1] + to[1] - 2.0 * center[1]).abs() < 1e-6);
        // The circle is clear of the block by the tool's radius everywhere.
        let outside = |c: f64, hi: f64| (-c).max(c - hi).max(0.0);
        assert!(outside(center[0], 4.0 * INCH).hypot(outside(center[1], 2.0 * INCH)) >= 0.25 * INCH + r - 1e-6);
        // Never down faster than the plunge feed, never along faster than the cutting feed.
        let (f, len) = (feeds(), std::f64::consts::PI * r);
        let drop = 0.25 * INCH;
        assert!(down[0].feed <= f.cutting + 1e-9 && down[0].feed * drop / len.hypot(drop) <= f.plunge + 1e-9, "{}", down[0].feed);
    }

    #[test]
    fn a_contour_lifts_between_depths_where_there_is_no_way_round() {
        const INCH: f64 = 25.4;
        // In a slot .7 in wide the .5 in tool has .2 in of room: the way round a .15 in lead circle
        // would cut the far wall, so the tool lifts and goes straight down as before.
        let slot = box_of(4.0 * INCH, 0.7 * INCH);
        let (down, _) = between_depths(slot, Side::Inside, 0.15);
        assert!(down.iter().any(|m| m.to[2] > -0.25 * INCH + 1e-6), "{down:?}");
        // With no lead there is no circle to go round.
        let (down, _) = between_depths(box_of(4.0 * INCH, 2.0 * INCH), Side::Outside, 0.0);
        assert!(down.iter().any(|m| m.to[2] > -0.25 * INCH + 1e-6), "{down:?}");
    }
}
