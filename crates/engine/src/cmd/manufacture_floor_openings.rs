//! Slots and other openings of a picked floor that run out under or along the part's walls. The
//! face's own outline bites round them, and a pocket kept off it leaves the stock over the opening
//! standing: a post the next tool runs into.

use solidcraft_cam_toolpath::{Loop2, Region2, Seg2, Vec2};
use solidcraft_kernel::Solidcore;
use solidcraft_kernel_api::BoolOp;
use solidcraft_kernel_api::regions::{RegionPlace, Regions};
use solidcraft_math::prelude::*;

use super::manufacture_toolpath::{section_near, seg_reversed};

/// The widest opening (mm) milled over: an inch, as 3D finishing's holes. A lower floor wider than
/// that has room for a toolpath of its own, and a ledge round it is all that was picked.
const WIDEST: f64 = 25.4;
/// How far (mm) an opening's outline, read just under the floor, may stand in from its mouth: a
/// rounded or broken edge.
const MOUTH: f64 = 1.0;
/// How far (mm) past a side of the floor the part is looked for.
const PAST: f64 = 0.05;

/// `regions` (the areas a picked floor clears) with the openings beside them added. `above` is the
/// part just over the floor; `below` reads it just under, asked for only when a side of the floor
/// has no wall on it.
pub(super) fn with_openings_beside(
    regions: Vec<Region2>,
    above: &[Region2],
    below: impl FnOnce() -> Result<Vec<Region2>, String>,
) -> Result<Vec<Region2>, String> {
    let within =
        |all: &[Region2], p: Vec2| all.iter().any(|r| matches!(Solidcore.region_place(r, p), Ok(RegionPlace::Inside | RegionPlace::Boundary)));
    // An outline runs with its area on the left.
    let open = |s: &Seg2| {
        [0.25, 0.5, 0.75].iter().any(|t| {
            let along = s.derivative(*t);
            let long = along.length();
            long > 0.0 && !within(above, s.point_at(*t) + Vec2::new(along.y, -along.x) * (PAST / long))
        })
    };
    if !regions.iter().flat_map(|r| &r.outer.segs).any(open) {
        return Ok(regions);
    }
    let below = below()?;
    let below = section_near(&below, &regions);
    let refused = |e: solidcraft_kernel_api::KernelError| e.to_string();
    let grown = |r: &Region2, by: f64| solidcraft_cam_toolpath::offset::offset_regions(&Solidcore, std::slice::from_ref(r), by);
    let mut out = Vec::with_capacity(regions.len());
    for region in regions {
        let beside = |lp: &&Loop2| lp.segs.iter().any(|s| matches!(Solidcore.region_place(&region, s.mid()), Ok(RegionPlace::Outside)));
        let mut openings = Vec::new();
        for lp in below.iter().flat_map(|r| &r.holes).filter(beside) {
            let Some(segs) = lp.segs.iter().rev().map(seg_reversed).collect::<Option<Vec<Seg2>>>() else { continue };
            let mouth = Region2 { outer: Loop2 { segs }, holes: Vec::new() };
            // An outline that can't be grown is left as the floor's own.
            let (Ok(wide), Ok(mouth)) = (grown(&mouth, -WIDEST / 2.0), grown(&mouth, MOUTH)) else { continue };
            if !wide.is_empty() {
                continue;
            }
            let clear =
                if above.is_empty() { mouth.to_vec() } else { Solidcore.region_boolean(&mouth, above, BoolOp::Cut, 1e-6).map_err(refused)? };
            for piece in clear {
                // What a wall parts from the floor is not the floor's.
                let one = std::slice::from_ref(&piece);
                if !Solidcore.region_boolean(one, std::slice::from_ref(&region), BoolOp::Intersect, 1e-6).map_err(refused)?.is_empty() {
                    openings.extend(of_the_floor(&region, piece)?);
                }
            }
        }
        let mut area = vec![region];
        for piece in openings {
            area = Solidcore.region_boolean(&area, &[piece], BoolOp::Union, 1e-6).map_err(refused)?;
        }
        out.extend(area);
    }
    Ok(out)
}

/// The part of the opening `piece` that goes with the floor `region`: all of it where walls close
/// it in, and what lies inside the floor's own sides where it leaves through one, as a slot milled
/// on out of the pocket does. Nobody picked the rest of that slot.
fn of_the_floor(region: &Region2, piece: Region2) -> Result<Vec<Region2>, String> {
    let refused = |e: solidcraft_kernel_api::KernelError| e.to_string();
    let segs = &region.outer.segs;
    let on: Vec<bool> =
        segs.iter().map(|s| matches!(Solidcore.region_place(&piece, s.mid()), Ok(RegionPlace::Inside | RegionPlace::Boundary))).collect();
    // A floor with the opening all round it has no side for it to leave through.
    let Some(first) = on.iter().position(|on| !on) else { return Ok(vec![piece]) };
    // The floor's outline with a straight side across each mouth of the opening, and the widest.
    let (mut outline, mut widest) = (Vec::with_capacity(segs.len()), 0.0_f64);
    let mut from: Option<Vec2> = None;
    for k in 0..=segs.len() {
        let i = (first + k) % segs.len();
        if on[i] {
            from.get_or_insert(segs[i].point_at(0.0));
            continue;
        }
        if let Some(a) = from.take() {
            let b = segs[i].point_at(0.0);
            widest = widest.max((b - a).length());
            outline.push(Seg2::Line { a, b });
        }
        if k < segs.len() {
            outline.push(segs[i].clone());
        }
    }
    let one = std::slice::from_ref(region);
    let straight = Region2 { outer: Loop2 { segs: outline }, holes: region.holes.clone() };
    let within = Solidcore.region_boolean(one, &[straight], BoolOp::Union, 1e-6).unwrap_or_else(|_| one.to_vec());
    // A round wall or a corner stands out past that line by half the mouth at the most, and a
    // groove along a wall by less.
    let near = solidcraft_cam_toolpath::offset::offset_regions(&Solidcore, &within, widest / 2.0 + MOUTH).map_err(|e| e.to_string())?;
    let one = std::slice::from_ref(&piece);
    if Solidcore.region_boolean(one, &near, BoolOp::Cut, 1e-6).map_err(refused)?.is_empty() {
        return Ok(vec![piece]);
    }
    Solidcore.region_boolean(one, &within, BoolOp::Intersect, 1e-6).map_err(refused)
}
