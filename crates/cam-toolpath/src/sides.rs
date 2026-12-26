//! A 2D contour whose loops are cut on different sides: what keeps the pass of one side out of the
//! part the other side's loop is the edge of.

use cad_values::{Loop2, Region2, Seg2, Vec2};
use solidcraft_cam_model::{Operation, Side, Strategy, Tool};
use solidcraft_kernel_api::BoolOp;
use solidcraft_kernel_api::regions::Regions;
use solidcraft_math::prelude::*;

use crate::fixtures::OwnSection;
use crate::probe::ObstacleKind;
use crate::{Finding, FindingKind, SideGroup, bore, contour, offset, weld};

/// Two heights closer than this (mm) have nothing between them.
const THIN: f64 = 1e-4;

/// One whole outline: its group, itself and the height it was picked at.
struct Outline {
    group: usize,
    region: Region2,
    top: f64,
}

/// An outline cut from outside that stands within one cut from inside (a boss in a pocket): the
/// pass round the boss is kept out of the pocket's wall, and the pass along the wall out of the
/// boss, down to the bottom. The picks of one side say nothing of the other's by themselves.
/// `groups`' outlines are closed ([`weld::geometry`]). Gives a note for two outlines of different
/// sides that touch, and for two it can't tell about.
pub(crate) fn keep_apart<K: Regions>(kernel: &K, groups: &mut [SideGroup], op: &Operation, tool: &Tool) -> Vec<Finding> {
    let Some(Strategy::Contour2d { passes, stepovers, finish_passes, finish_stepover, .. }) = op.kind.strategy() else { return Vec::new() };
    let bottom = passes.bottom;
    // As far off the boss as the furthest pass's tool gets, its leads and run-out with it.
    let leads = passes.leads.map_or(2.0 * passes.lead_radius.max(0.0), |l| 2.0 * l.radius.max(0.0) + l.straight.max(0.0));
    let wide = 2.0 * tool.diameter
        + bore::OPEN_RUN_OUT
        + leads
        + passes.radial_stock_to_leave.max(0.0)
        + f64::from(*finish_passes) * finish_stepover.max(0.0)
        + f64::from(stepovers.saturating_sub(1)) * passes.stepover.max(0.0);
    let (mut inside, mut outside) = (Vec::new(), Vec::new());
    for (group, SideGroup { side, geometry: g, .. }) in groups.iter().enumerate().filter(|(_, g)| g.side != Side::On) {
        let top = g.top.unwrap_or(0.0);
        let picked = g.regions.iter().enumerate();
        let picked = picked.map(|(i, r)| Outline { group, region: r.clone(), top: g.region_tops.get(i).copied().unwrap_or(top) });
        if *side == Side::Inside { &mut inside } else { &mut outside }.extend(picked);
        inside.extend(g.openings.iter().map(|r| Outline { group, region: r.clone(), top }));
    }
    let (mut touch, mut untold) = (None, None);
    for boss in &outside {
        for pocket in inside.iter().filter(|o| o.group != boss.group) {
            let at = |p: Vec2| [p.x, p.y, boss.top];
            match contour::stands_inside(kernel, &boss.region, &pocket.region) {
                Ok(true) => {
                    let whole = |o: &Outline, regions| (o.top - bottom >= THIN).then_some((regions, bottom, o.top));
                    let round = whole(boss, vec![boss.region.clone()]);
                    let wall = wall_sections(kernel, groups.get(pocket.group), pocket, bottom, wide);
                    for (group, sections) in [(pocket.group, round.into_iter().collect()), (boss.group, wall)] {
                        if let Some(SideGroup { geometry, body, .. }) = groups.get_mut(group) {
                            let own = |(regions, bottom, top)| OwnSection { name: body.clone(), regions, bottom, top, over: None };
                            geometry.own_part.extend(sections.into_iter().map(own));
                        }
                    }
                }
                Ok(false) if touch.is_none() => {
                    let near = |p: Vec2| pocket.region.outer.segs.iter().any(|s| s.distance_to(p) < 1e-3);
                    let ends = boss.region.outer.segs.iter().flat_map(|s| [s.start(), s.point_at(0.5)]);
                    touch = ends.into_iter().find(|p| near(*p)).map(|p| {
                        let text = "Two picked outlines cut on different sides touch here: check the wall between them";
                        Finding { at: at(p), kind: FindingKind::note(text, &[]) }
                    });
                }
                Ok(false) => {}
                Err(why) => {
                    log::warn!("{}: whether one outline stands in another: {why}", op.name);
                    untold = untold.or_else(|| {
                        let p = boss.region.outer.segs.first()?.start();
                        let text = "An outline here doesn't close, so the passes of the two sides were not kept out of each other: check the wall between them";
                        Some(Finding { at: at(p), kind: FindingKind::note(text, &[]) })
                    });
                }
            }
        }
    }
    touch.into_iter().chain(untold).collect()
}

/// The part round `pocket` from `bottom` up to its picked height, `wide` past it every way. Where
/// the pocket is open at a side there is no wall: only what the part itself has there counts.
fn wall_sections<K: Regions>(kernel: &K, group: Option<&SideGroup>, pocket: &Outline, bottom: f64, wide: f64) -> Vec<(Vec<Region2>, f64, f64)> {
    let Some(band) = band_round(&pocket.region, wide).filter(|_| pocket.top - bottom >= THIN) else { return Vec::new() };
    let whole = vec![(vec![band.clone()], bottom, pocket.top)];
    let Some(g) = group.map(|g| &g.geometry) else { return whole };
    // The open sides were read before the outline was closed: its corners may be off by that much.
    let same = |a: Vec2, b: Vec2| a.dist(b) <= 2.0 * weld::WIDEST_GAP;
    let is_open = |s: &Seg2| g.open_sides.iter().any(|o| same(o.start(), s.start()) && same(o.end(), s.end()));
    if !pocket.region.outer.segs.iter().any(is_open) {
        return whole;
    }
    let part = g.obstacles.iter().filter(|o| o.kind == ObstacleKind::Part);
    let of_part = part.map(|o| (o, o.bottom.max(bottom), o.top.min(pocket.top))).filter(|(_, lo, hi)| hi - lo >= THIN);
    let cut = of_part.map(|(o, lo, hi)| {
        let band = std::slice::from_ref(&band);
        kernel.region_boolean(band, &o.regions, BoolOp::Intersect, offset::BOOLEAN_TOLERANCE).map(|r| (r, lo, hi))
    });
    match cut.collect::<Result<Vec<_>, _>>() {
        Ok(cut) => cut.into_iter().filter(|(r, ..)| !r.is_empty()).collect(),
        Err(_) => whole,
    }
}

/// What lies round `pocket`'s outline, `wide` past it every way.
fn band_round(pocket: &Region2, wide: f64) -> Option<Region2> {
    let (mut lo, mut hi) = (Vec2::new(f64::INFINITY, f64::INFINITY), Vec2::new(f64::NEG_INFINITY, f64::NEG_INFINITY));
    for b in pocket.outer.segs.iter().map(Seg2::bounds) {
        lo = Vec2::new(lo.x.min(b.min.x), lo.y.min(b.min.y));
        hi = Vec2::new(hi.x.max(b.max.x), hi.y.max(b.max.y));
    }
    let (lo, hi) = (lo - Vec2::new(wide, wide), hi + Vec2::new(wide, wide));
    if !(lo.x.is_finite() && lo.y.is_finite() && hi.x.is_finite() && hi.y.is_finite()) {
        return None;
    }
    let turned = |s: &Seg2| match *s {
        Seg2::Line { a, b } => Some(Seg2::Line { a: b, b: a }),
        Seg2::Arc { center, radius, start, sweep } => Some(Seg2::Arc { center, radius, start: start + sweep, sweep: -sweep }),
        _ => None,
    };
    let hole = pocket.outer.segs.iter().rev().map(turned).collect::<Option<Vec<Seg2>>>()?;
    let outer = Loop2::polygon(&[lo, Vec2::new(hi.x, lo.y), hi, Vec2::new(lo.x, hi.y)]);
    Some(Region2 { outer, holes: vec![Loop2 { segs: hole }] })
}
