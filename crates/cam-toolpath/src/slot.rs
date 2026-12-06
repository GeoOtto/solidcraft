//! Slot: the tool's centre runs along a chain of lines and arcs (the slot's centreline), full
//! width, at every depth level, going back and forth so it stays down between levels. With a
//! ramp angle each level is reached by ramping along the chain (back and forth as often as the
//! chain is too short for the ramp); without one, it plunges at the chain's end.

use cad_values::Seg2;
use solidcraft_cam_model::{Move, Passes};
use solidcraft_math::prelude::*;

use crate::build::Path;
use crate::geom2::{TOL, split_full_circles};
use crate::{Feeds, MAX_LEVELS, Stop, ToolpathError, check_passes, depth_levels};

/// Slot moves along each chain of `paths` (each a list of segments end to end).
pub fn slot(paths: &[Vec<Seg2>], passes: &Passes, feeds: &Feeds, stop: Stop) -> Result<Vec<Move>, ToolpathError> {
    check_passes(passes)?;
    if paths.is_empty() {
        return Err(ToolpathError::NoGeometry);
    }
    for chain in paths {
        check_chain(chain)?;
    }
    let levels = depth_levels(passes)?;
    let mut path = Path::new(*feeds);
    for chain in paths {
        along_chain(&mut path, chain, false, &levels, passes, feeds, stop)?;
    }
    Ok(path.finish(passes.clearance_height))
}

/// Cuts `chain` at each of `levels` (top down), staying down between levels. An open chain runs
/// there and back; a closed one (`closed`: it ends where it starts) runs round. With a ramp angle
/// each level is reached by ramping along the chain (back and forth, or round, as often as the
/// chain is too short for the ramp); without one, it plunges where the tool is.
pub(crate) fn along_chain(
    path: &mut Path,
    chain: &[Seg2],
    closed: bool,
    levels: &[f64],
    passes: &Passes,
    feeds: &Feeds,
    stop: Stop,
) -> Result<(), ToolpathError> {
    let forward = split_full_circles(chain.to_vec());
    let backward: Vec<Seg2> = forward.iter().rev().map(|s| s.reversed()).collect();
    let Some(start) = forward.first().map(|s| s.start()) else { return Ok(()) };
    path.retract_and_enter(start, passes.top, passes.retract_height, passes.clearance_height);
    // Open: where the tool is on the chain, its start or its end; each pass runs to the other.
    let mut at_start = true;
    // Closed: the loop from where the tool is round to it again.
    let mut round = forward.clone();
    let mut z_above = passes.top;
    for (i, &z) in levels.iter().enumerate() {
        stop.check()?;
        path.section(&format!("depth {}", i + 1), i + 1 == levels.len());
        if closed {
            if let Some(angle) = passes.ramp_angle {
                round = path.ramp_on_loop(&round, z_above, z, angle);
            } else if let Some(p) = path.pos() {
                path.line([p[0], p[1], z], feeds.plunge);
            }
            path.segs_at(&round, z);
            z_above = z;
            continue;
        }
        if let Some(angle) = passes.ramp_angle {
            // Ramp along the chain, turning at each end, until the level is reached; the last
            // ramp leg ends at `z`.
            let mut z_now = z_above;
            let mut legs = 0usize;
            while z_now > z + TOL {
                let leg = if at_start { &forward } else { &backward };
                z_now = path.ramp_open(leg, z_now, z, angle);
                at_start = !at_start;
                legs += 1;
                if legs > MAX_LEVELS {
                    return Err(ToolpathError::TooManyPasses);
                }
            }
        } else if let Some(p) = path.pos() {
            path.line([p[0], p[1], z], feeds.plunge);
        }
        // The whole chain at `z` (the ramp's legs ran partly above it).
        let leg = if at_start { &forward } else { &backward };
        path.segs_at(leg, z);
        at_start = !at_start;
        z_above = z;
    }
    Ok(())
}

/// A chain of lines and arcs whose segments meet end to end.
pub(crate) fn check_chain(chain: &[Seg2]) -> Result<(), ToolpathError> {
    if chain.is_empty() {
        return Err(ToolpathError::NoGeometry);
    }
    let region = cad_values::Region2 { outer: cad_values::Loop2 { segs: chain.to_vec() }, holes: Vec::new() };
    crate::geom2::check_regions(std::slice::from_ref(&region))?;
    for w in chain.windows(2) {
        if w[0].end().dist(w[1].start()) > 1e-6 {
            return Err(ToolpathError::Parameter { name: "slot chain gap", value: w[0].end().dist(w[1].start()) });
        }
    }
    Ok(())
}
