//! Soft jaws cut to the part, in the setup (George, 2026-12-22: "soft jaws in that we can use and
//! boolean from the setup", with "no clearance").
//!
//! The blank jaws stay as the library has them. A fixture told to cut them ([`JawCut`]) gets each
//! jaw less the part where the part sits, by the kernel's exact boolean, worked out from the part
//! as it is now: change the part, or how it is held, and the jaws change with it. With clearance
//! the part is grown by it first.

use solidcraft_doc::ModelState;
use solidcraft_doc::manufacture::model::{FixtureUse, PartRole, Setup};
use solidcraft_kernel::{Body, BoolOp};

use super::manufacture_fixture_solids::{FixtureSolids, Unchecked, design_to_wcs};

/// The setup's part bodies, by name, in design coordinates.
pub fn part_bodies(setup: &Setup, st: &ModelState) -> Vec<(String, Body)> {
    setup.part_bodies.iter().filter_map(|n| st.body(n).map(|b| (n.clone(), b.body.clone()))).collect()
}

/// Whether any fixture of the setup has jaws to cut.
#[must_use]
pub fn wanted(workholding: &[FixtureUse]) -> bool {
    workholding.iter().any(|u| u.config.cut.is_some())
}

/// The jaw bodies of `u` with `fitted` in it (a jaw version by name, else the fixture's own jaws).
fn jaws_of<'a>(u: &'a FixtureUse, fitted: Option<&str>) -> Vec<&'a str> {
    match fitted.and_then(|n| u.def.jaw_sets.iter().find(|s| s.name == n)) {
        Some(set) => set.fixed_bodies.iter().chain(&set.moving_bodies).map(String::as_str).collect(),
        None => {
            let jaws = u.def.parts.iter().filter(|p| matches!(p.role, PartRole::FixedJaw | PartRole::MovingJaw));
            jaws.flat_map(|p| p.bodies.iter().map(String::as_str)).collect()
        }
    }
}

/// A cut that failed or left nothing leaves its fixture out of the check and the drawing, with why:
/// jaws drawn uncut would read as ready.
fn leave_out(solids: &mut FixtureSolids, fixture: &str, reason: String) {
    solids.solids.retain(|s| s.fixture != fixture);
    solids.unchecked.push(Unchecked { fixture: fixture.to_string(), reason });
}

/// Cuts `parts` out of the jaws of every fixture in `solids` told to, and gives back the names of
/// the fixtures cut. `fitted` is the jaw version in each use, as placed.
///
/// `parts` are in design coordinates; `cancel` is asked before each cut.
pub fn cut_to_part(
    solids: &mut FixtureSolids,
    setup: &Setup,
    fitted: &dyn Fn(&str) -> Option<String>,
    parts: &[(String, Body)],
    cancel: &dyn Fn() -> bool,
) -> Vec<String> {
    let mut done = Vec::new();
    let to_wcs = design_to_wcs(&setup.wcs);
    for u in &setup.workholding {
        let Some(cut) = u.config.cut else { continue };
        let id = u.use_id();
        // One that is not read, or holds no stock, has nothing to cut to.
        if u.idle || u.at.is_some() || !solids.solids.iter().any(|s| s.fixture == id) {
            continue;
        }
        if parts.is_empty() {
            leave_out(solids, id, "the setup has no part to cut the jaws to".into());
            continue;
        }
        let jaws = jaws_of(u, fitted(id).as_deref());
        let made = (|| -> Result<Vec<(usize, Body)>, String> {
            let mut tools = Vec::with_capacity(parts.len());
            for (name, body) in parts {
                let placed = solidcraft_kernel::transform_matrix(body, to_wcs).map_err(|e| format!("part {name:?}: {e}"))?;
                tools.push(if cut.clearance > 0.0 {
                    solidcraft_kernel::offset_tool(&placed, None, cut.clearance, None)
                        .map_err(|e| format!("the clearance round part {name:?} can't be made ({e}); set it to 0"))?
                } else {
                    placed
                });
            }
            let mut out = Vec::new();
            for (k, s) in solids.solids.iter().enumerate() {
                if s.fixture != id || !jaws.contains(&s.body.as_str()) {
                    continue;
                }
                let mut jaw = s.solid.clone();
                for tool in &tools {
                    if cancel() {
                        return Err("the check was cancelled".into());
                    }
                    jaw = solidcraft_kernel::boolean(&jaw, tool, BoolOp::Cut)
                        .map_err(|e| format!("jaw {:?} can't be cut to the part: {e}", s.body))?
                        .ok_or_else(|| format!("the cut leaves nothing of jaw {:?}", s.body))?;
                }
                out.push((k, jaw));
            }
            if out.is_empty() { Err("it has no jaws to cut".into()) } else { Ok(out) }
        })();
        match made {
            Ok(cut) => {
                for (k, jaw) in cut {
                    if let Some(s) = solids.solids.get_mut(k) {
                        s.solid = jaw;
                    }
                }
                done.push(id.to_string());
            }
            Err(why) => leave_out(solids, id, why),
        }
    }
    done
}

#[cfg(test)]
#[path = "manufacture_soft_jaws_tests.rs"]
mod tests;
