//! A setup's fixtures as toolpath generation reads them: what `cam-toolpath`'s keep-out asks of
//! the engine (plan "Fixture keep-out for 2.5D toolpaths", input 3, the first adapter).
//!
//! Every fixture body is taken as its exact bounding box in the operation's frame (the WCS, or
//! the work plane for 3+2), cut to the band of heights asked for. That is a superset of the
//! fixture's material and it is exact for jaws, parallels and plates, which are boxes. A body
//! that is not square to the frame (a jaw seen from the side in a tilted work plane, a round
//! or angled fixture) gets a box larger than itself: more is kept out than must be, never less.
//! The boxes come from exact geometry, never from a mesh.
//!
//! Library fixtures are named by their use in the setup ([`FixtureUse::use_id`]), the design's
//! own fixture bodies by the body's name. A fixture that could not be read is in
//! [`FixtureKeepout::unchecked`] with its reason: unknown, never clear.

use std::path::Path;

use solidcraft_cam_fixture::StockBox;
use solidcraft_cam_toolpath::{Loop2, Region2, Seg2, Vec2};
use solidcraft_doc::manufacture::model::Setup;
use solidcraft_kernel::Body;
use solidcraft_math::Vec3;

use super::manufacture_fixture_solids::{design_to_wcs, fixture_solids, sha256_hex};

/// One fixture body's box in the operation's frame.
#[derive(Clone, Debug, PartialEq)]
pub struct KeepoutBox {
    pub fixture: String,
    pub min: [f64; 3],
    pub max: [f64; 3],
}

/// The setup's fixtures in one operation's frame.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FixtureKeepout {
    pub boxes: Vec<KeepoutBox>,
    /// Fixtures not read, each with why.
    pub unchecked: Vec<(String, String)>,
    /// Whether the setup models any fixture at all (library workholding or design fixture
    /// bodies). `false` is "nothing modelled", never "clear": the real vise is not drawn, so a
    /// strategy must not take the room beside the stock as free (Verify Vera).
    pub modelled: bool,
}

/// `a` then `b` (column-major, as [`super::manufacture_fixture_solids::frame_matrix`] makes).
fn then(a: &[[f64; 4]; 4], b: &[[f64; 4]; 4]) -> [[f64; 4]; 4] {
    std::array::from_fn(|col| std::array::from_fn(|row| (0..4).map(|k| b[k][row] * a[col][k]).sum()))
}

/// No change.
pub const SAME_FRAME: [[f64; 4]; 4] = [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [0.0, 0.0, 0.0, 1.0]];

fn box_of(body: &Body, to_frame: &[[f64; 4]; 4]) -> Result<([f64; 3], [f64; 3]), String> {
    let moved = solidcraft_kernel::transform_matrix(body, *to_frame).map_err(|e| e.to_string())?;
    let b = moved.exact_bounds().map_err(|e| e.to_string())?;
    Ok(([b.min.x, b.min.y, b.min.z], [b.max.x, b.max.y, b.max.z]))
}

/// The fixtures of `setup` for an operation whose frame is `wcs_to_frame` from the setup's WCS
/// ([`SAME_FRAME`] for a three-axis operation; for a work plane given in the WCS, the inverse of
/// its frame's matrix). `design` are the design's fixture bodies (`Setup.fixture_bodies`), by
/// name, in design coordinates. `folder` is the fixture library folder and `stock_box` the
/// stock's box when it is a body or an earlier setup's result, as for
/// [`fixture_solids`]. A library fixture or a body that can't be read or measured is unchecked
/// with its reason; so is every fixture when the placement is refused.
pub fn fixture_keepout(
    setup: &Setup,
    design: &[(String, Body)],
    folder: Option<&Path>,
    stock_box: Option<StockBox>,
    wcs_to_frame: &[[f64; 4]; 4],
    cancel: &dyn Fn() -> bool,
) -> FixtureKeepout {
    let mut out = FixtureKeepout { modelled: !setup.workholding.is_empty() || !setup.fixture_bodies.is_empty(), ..FixtureKeepout::default() };
    match fixture_solids(setup, folder, stock_box, cancel) {
        Ok(solids) => {
            out.unchecked.extend(solids.unchecked.iter().map(|u| (u.fixture.clone(), u.reason.clone())));
            let mut failed: Vec<String> = Vec::new();
            for s in &solids.solids {
                if failed.contains(&s.fixture) {
                    continue;
                }
                match box_of(&s.solid, wcs_to_frame) {
                    Ok((min, max)) => out.boxes.push(KeepoutBox { fixture: s.fixture.clone(), min, max }),
                    Err(e) => {
                        // A fixture is checked whole or not at all.
                        out.boxes.retain(|b| b.fixture != s.fixture);
                        out.unchecked.push((s.fixture.clone(), format!("its body {:?} can't be measured: {e}", s.body)));
                        failed.push(s.fixture.clone());
                    }
                }
            }
            for p in &solids.parallels {
                if failed.contains(&p.fixture) {
                    continue;
                }
                let v = |a: [f64; 3]| Vec3::new(a[0], a[1], a[2]);
                let boxed = solidcraft_kernel::box_solid(v(p.min), v(p.max)).map_err(|e| e.to_string()).and_then(|b| box_of(&b, wcs_to_frame));
                match boxed {
                    Ok((min, max)) => out.boxes.push(KeepoutBox { fixture: p.fixture.clone(), min, max }),
                    Err(e) => {
                        out.boxes.retain(|b| b.fixture != p.fixture);
                        out.unchecked.push((p.fixture.clone(), format!("its parallels can't be measured: {e}")));
                        failed.push(p.fixture.clone());
                    }
                }
            }
        }
        Err(why) => {
            for u in &setup.workholding {
                out.unchecked.push((u.use_id().to_string(), format!("the fixtures could not be placed: {why}")));
            }
        }
    }
    let design_to_frame = then(&design_to_wcs(&setup.wcs), wcs_to_frame);
    for name in &setup.fixture_bodies {
        let found = design.iter().find(|(n, _)| n == name);
        let boxed = match found {
            None => Err("the design has no body of that name".to_string()),
            Some(_) if cancel() => Err("the check was cancelled".to_string()),
            Some((_, body)) => box_of(body, &design_to_frame),
        };
        match boxed {
            Ok((min, max)) => out.boxes.push(KeepoutBox { fixture: name.clone(), min, max }),
            Err(e) => out.unchecked.push((name.clone(), e)),
        }
    }
    out
}

impl FixtureKeepout {
    /// The fixture material anywhere in the heights `low..=high`, seen along the frame's Z: one
    /// rectangle per body that reaches into the band, widened by `tol`, with its fixture.
    pub fn section(&self, low: f64, high: f64, tol: f64) -> Vec<(String, Region2)> {
        let tol = if tol.is_finite() && tol > 0.0 { tol } else { 0.0 };
        self.boxes
            .iter()
            .filter(|b| b.min[2] <= high && b.max[2] >= low)
            .map(|b| {
                let (x0, y0, x1, y1) = (b.min[0] - tol, b.min[1] - tol, b.max[0] + tol, b.max[1] + tol);
                let corners = [Vec2::new(x0, y0), Vec2::new(x1, y0), Vec2::new(x1, y1), Vec2::new(x0, y1)];
                let segs = (0..4).map(|i| Seg2::Line { a: corners[i], b: corners[(i + 1) % 4] }).collect();
                (b.fixture.clone(), Region2 { outer: Loop2 { segs }, holes: Vec::new() })
            })
            .collect()
    }

    /// The highest fixture point, if any fixture was read.
    pub fn top(&self) -> Option<f64> {
        self.boxes.iter().map(|b| b.max[2]).reduce(f64::max)
    }

    /// Every checked fixture's name, once, in the setup's order.
    pub fn names(&self) -> Vec<String> {
        let mut names: Vec<String> = Vec::new();
        for b in &self.boxes {
            if !names.contains(&b.fixture) {
                names.push(b.fixture.clone());
            }
        }
        names
    }
}

/// A key for everything [`fixture_keepout`] reads apart from the design's bodies: the setup's
/// workholding, fixture body names and zero (WCS), the stock box the library fixtures are placed
/// on, the operation's frame, the library file as it is now, and each model file's size and
/// time. A design body's change is the caller's (the toolpath key covers the design). It changes whenever the answer could (and sometimes when it
/// would not): an edited or removed library entry, a model swapped on disk, a folder set or
/// cleared. A toolpath made under another key is out of date.
pub fn fixture_keepout_key(setup: &Setup, folder: Option<&Path>, stock_box: Option<StockBox>, wcs_to_frame: &[[f64; 4]; 4]) -> String {
    let mut text = serde_json::to_vec(&setup.workholding).unwrap_or_default();
    text.extend(serde_json::to_vec(&setup.fixture_bodies).unwrap_or_default());
    text.extend(serde_json::to_vec(&setup.wcs).unwrap_or_default());
    // The fixtures are placed around the stock: a box stock that changes size or gains a tenon
    // moves them (Verify Vera, #340 condition 3).
    text.extend(serde_json::to_vec(&setup.stock).unwrap_or_default());
    // Debug prints every f64 exactly (shortest round-trip form).
    text.extend(format!("{stock_box:?}{wcs_to_frame:?}").as_bytes());
    if let Some(folder) = folder.filter(|_| !setup.workholding.is_empty()) {
        text.extend(folder.to_string_lossy().as_bytes());
        let library =
            crate::slicer_icon::read_capped(&folder.join(solidcraft_cam_fixture::LIBRARY_FILE), solidcraft_cam_fixture::MAX_FILE_BYTES as u64);
        text.extend(sha256_hex(&library.unwrap_or_default()).as_bytes());
        for u in &setup.workholding {
            let stamp = if solidcraft_cam_fixture::model_path_is_valid(&u.def.model.path) {
                std::fs::metadata(folder.join(&u.def.model.path)).ok().map(|m| (m.len(), m.modified().ok()))
            } else {
                None
            };
            text.extend(format!("{stamp:?}").as_bytes());
        }
    }
    sha256_hex(&text)
}

#[cfg(test)]
#[path = "manufacture_fixture_keepout_tests.rs"]
mod tests;
