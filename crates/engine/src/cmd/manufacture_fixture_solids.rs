//! A setup's workholding as exact solids: each fixture's bodies read from its model file in the
//! fixture library folder and moved where `cam-fixture` places them, the parallels as boxes, and
//! the check that a part body reaches into what the jaws or a dovetail fixture hold.
//!
//! Everything here is in the setup's WCS, the frame `cam-sim` checks toolpaths in. A fixture
//! whose model can't be read (no library folder, the file missing, changed since it was added,
//! not STEP, or without a body the fixture names) is listed in [`FixtureSolids::unchecked`] and
//! has no solid: a simulation must say its fixtures were not checked, never treat them as absent
//! (`cam-plan/INTERFACES.md`, workholding).
//!
//! Reading a model and building its solids is slow (a STEP import, then per-face bounds): call
//! this off the window thread, with a cancel the caller's Cancel button sets. The last
//! [`MODELS_KEPT`] models read (up to [`MODELS_KEPT_BYTES`] of text) are kept by path and hash, so a check run again (each press of
//! Post) imports none of them again; a file that changed has another hash and is read afresh.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use solidcraft_cam_fixture::{PlacedParallel, StockBox, place};
use solidcraft_cam_part::PartSolid;
use solidcraft_cam_sim::{BoxSolid, Obstacle};
use solidcraft_doc::manufacture::model::{Frame, Setup, SetupFinding, Stock, Wcs};
use solidcraft_kernel::{Body, BoolOp};
use solidcraft_math::Vec3;

/// Common volume over which a part body counts as reaching into the workholding, mm³.
pub const PART_IN_WORKHOLDING_VOLUME: f64 = 1e-3;

/// The largest fixture model file read, in bytes.
pub const MAX_MODEL_TEXT: u64 = 256 << 20;

/// How many fixture models stay read between calls.
pub const MODELS_KEPT: usize = 8;

/// The most STEP text, in bytes, whose imports stay read between calls (an import holds several
/// times its text): the oldest go first.
pub const MODELS_KEPT_BYTES: usize = 128 << 20;

/// A model kept: the file, its hash, its text's size, its import.
type Kept<T> = (PathBuf, String, usize, T);

/// The models read lately. Newest last.
static MODELS: Mutex<Vec<Kept<Arc<solidcraft_kernel::StepImport>>>> = Mutex::new(Vec::new());

/// Drop the oldest kept models until at most [`MODELS_KEPT`] are kept, holding at most
/// [`MODELS_KEPT_BYTES`] of text. One model bigger than that is not kept at all.
fn trim_kept<T>(kept: &mut Vec<Kept<T>>) {
    let mut bytes: usize = kept.iter().map(|k| k.2).sum();
    let mut drop = 0;
    while drop < kept.len() && (kept.len() - drop > MODELS_KEPT || bytes > MODELS_KEPT_BYTES) {
        bytes -= kept[drop].2;
        drop += 1;
    }
    kept.drain(..drop);
}

/// The model at `file` with hash `sha256`, read again only when it isn't kept.
fn import_model(file: &Path, sha256: &str, text: &[u8]) -> Result<Arc<solidcraft_kernel::StepImport>, String> {
    if let Ok(kept) = MODELS.lock()
        && let Some((_, _, _, import)) = kept.iter().find(|(f, h, _, _)| f == file && h == sha256)
    {
        return Ok(import.clone());
    }
    let import = solidcraft_kernel::step_import_shared(&String::from_utf8_lossy(text)).map_err(|e| e.to_string())?;
    // A poisoned lock only means nothing is kept this time.
    if let Ok(mut kept) = MODELS.lock() {
        kept.retain(|(f, _, _, _)| f != file);
        kept.push((file.to_path_buf(), sha256.to_string(), text.len(), import.clone()));
        trim_kept(&mut kept);
    }
    Ok(import)
}

/// A file's size and modified time.
type Stamp = (u64, std::time::SystemTime);

/// Files that read with a hash at a stamp, newest last: [`MODELS_KEPT`] of them.
static STAMPS: Mutex<Vec<(PathBuf, Stamp, String)>> = Mutex::new(Vec::new());

/// `file`'s size and modified time, when the drive gives them.
fn file_stamp(file: &Path) -> Option<Stamp> {
    let m = std::fs::metadata(file).ok()?;
    Some((m.len(), m.modified().ok()?))
}

/// Remember that `file` at `stamp` read with hash `sha256`.
fn keep_stamp(file: &Path, stamp: Stamp, sha256: &str) {
    if let Ok(mut s) = STAMPS.lock() {
        s.retain(|(f, _, _)| f != file);
        s.push((file.to_path_buf(), stamp, sha256.to_string()));
        let over = s.len().saturating_sub(MODELS_KEPT);
        s.drain(..over);
    }
}

/// The kept import of `file` when it still has the stamp it had when it read with hash `sha256`.
fn kept_unchanged(file: &Path, stamp: Stamp, sha256: &str) -> Option<Arc<solidcraft_kernel::StepImport>> {
    let same = STAMPS.lock().ok()?.iter().any(|(f, st, h)| f == file && *st == stamp && h == sha256);
    if !same {
        return None;
    }
    MODELS.lock().ok()?.iter().find(|(f, h, _, _)| f == file && h == sha256).map(|k| k.3.clone())
}

/// What a cancelled check leaves a fixture.
const CANCELLED: &str = "the check was cancelled";

/// One body of a fixture, in the WCS.
pub struct FixtureSolid {
    pub fixture: String,
    /// The body's name in the fixture's model.
    pub body: String,
    pub solid: Body,
}

/// A fixture with no solids, and why.
#[derive(Clone, Debug, PartialEq)]
pub struct Unchecked {
    pub fixture: String,
    pub reason: String,
}

/// A setup's workholding as solids.
pub struct FixtureSolids {
    pub solids: Vec<FixtureSolid>,
    pub parallels: Vec<PlacedParallel>,
    /// Placement findings, then a `ModelMissing` or `ModelChanged` per fixture whose file is so.
    pub findings: Vec<SetupFinding>,
    pub unchecked: Vec<Unchecked>,
}

/// The column-major matrix of a frame: model coordinates to the frame's parent.
pub fn frame_matrix(f: &Frame) -> [[f64; 4]; 4] {
    let (x, z) = (f.x_axis, f.z_axis);
    let y = [z[1] * x[2] - z[2] * x[1], z[2] * x[0] - z[0] * x[2], z[0] * x[1] - z[1] * x[0]];
    [[x[0], x[1], x[2], 0.0], [y[0], y[1], y[2], 0.0], [z[0], z[1], z[2], 0.0], [f.origin[0], f.origin[1], f.origin[2], 1.0]]
}

/// The column-major matrix taking design coordinates into the WCS.
pub fn design_to_wcs(w: &Wcs) -> [[f64; 4]; 4] {
    let (x, z) = (w.x_axis, w.z_axis);
    let y = [z[1] * x[2] - z[2] * x[1], z[2] * x[0] - z[0] * x[2], z[0] * x[1] - z[1] * x[0]];
    let dot = |a: [f64; 3], b: [f64; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let o = w.origin;
    // Rows of the rotation are the WCS axes; the shift takes the WCS origin to 0.
    [[x[0], y[0], z[0], 0.0], [x[1], y[1], z[1], 0.0], [x[2], y[2], z[2], 0.0], [-dot(x, o), -dot(y, o), -dot(z, o), 1.0]]
}

/// The SHA-256 of `bytes`, in lower-case hex.
pub fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::Digest;
    sha2::Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

/// The setup's workholding as solids in its WCS. `folder` is the fixture library folder (`None`
/// when none is set: every fixture is unchecked); `stock_box` the stock's box in the WCS for a
/// body or earlier-setup stock. `cancel` is asked before each fixture's model is read and each
/// body moved; once it answers true, the fixtures not done are unchecked, "the check was
/// cancelled".
///
/// # Errors
/// The placement's refusal (`cam-fixture`'s [`place`]), in words.
pub fn fixture_solids(setup: &Setup, folder: Option<&Path>, stock_box: Option<StockBox>, cancel: &dyn Fn() -> bool) -> Result<FixtureSolids, String> {
    solids_of(setup, folder, stock_box, cancel, false)
}

/// [`fixture_solids`]; with `by_stamp`, a model whose file still has the size and time it had when
/// it last read with the right hash is taken from the kept models without reading it again (for
/// drawing only: checks always read and hash the file).
fn solids_of(
    setup: &Setup,
    folder: Option<&Path>,
    stock_box: Option<StockBox>,
    cancel: &dyn Fn() -> bool,
    by_stamp: bool,
) -> Result<FixtureSolids, String> {
    let placed = place(&setup.workholding, &setup.stock, stock_box).map_err(|e| e.to_string())?;
    let mut out = FixtureSolids { solids: Vec::new(), parallels: placed.parallels.clone(), findings: placed.findings.clone(), unchecked: Vec::new() };
    for u in &setup.workholding {
        let id = &u.def.id;
        let path = &u.def.model.path;
        let mut skip = |reason: String| out.unchecked.push(Unchecked { fixture: id.clone(), reason });
        if cancel() {
            skip(CANCELLED.into());
            continue;
        }
        let Some(folder) = folder else {
            skip("no fixture library folder is set".into());
            continue;
        };
        if !solidcraft_cam_fixture::model_path_is_valid(path) {
            skip(format!("its model path {path:?} is not inside the library folder"));
            continue;
        }
        let file = folder.join(path);
        let stamp = file_stamp(&file);
        let unchanged = if by_stamp { stamp.and_then(|st| kept_unchanged(&file, st, &u.def.model.sha256)) } else { None };
        let imported = if let Some(i) = unchanged {
            i
        } else {
            let Some(bytes) = crate::slicer_icon::read_capped(&file, MAX_MODEL_TEXT) else {
                out.findings.push(SetupFinding::ModelMissing { fixture: id.clone(), path: path.clone() });
                out.unchecked.push(Unchecked { fixture: id.clone(), reason: format!("its model {path:?} is missing or can't be read") });
                continue;
            };
            if sha256_hex(&bytes) != u.def.model.sha256 {
                out.findings.push(SetupFinding::ModelChanged { fixture: id.clone(), path: path.clone() });
                out.unchecked.push(Unchecked { fixture: id.clone(), reason: format!("its model {path:?} changed since it was added; add it again") });
                continue;
            }
            let lower = path.to_ascii_lowercase();
            if !(lower.ends_with(".step") || lower.ends_with(".stp")) {
                skip(format!("its model {path:?} is not a STEP file; only STEP models are read so far"));
                continue;
            }
            match import_model(&file, &u.def.model.sha256, &bytes) {
                Ok(i) => {
                    if let Some(st) = stamp {
                        keep_stamp(&file, st, &u.def.model.sha256);
                    }
                    i
                }
                Err(e) => {
                    skip(format!("its model {path:?} does not read: {e}"));
                    continue;
                }
            }
        };
        let mut mine = Vec::new();
        let mut why = None;
        for b in placed.bodies.iter().filter(|b| &b.fixture == id) {
            if cancel() {
                why = Some(CANCELLED.to_string());
                break;
            }
            let Some(found) = imported.bodies.iter().find(|i| i.name == b.body) else {
                let names: Vec<&str> = imported.bodies.iter().take(12).map(|i| i.name.as_str()).collect();
                why = Some(format!("its model has no body named {:?} (it has {})", b.body, names.join(", ")));
                break;
            };
            match solidcraft_kernel::transform_matrix(&found.body, frame_matrix(&b.frame)) {
                Ok(solid) => mine.push(FixtureSolid { fixture: id.clone(), body: b.body.clone(), solid }),
                Err(e) => {
                    why = Some(format!("body {:?} can't be moved into place: {e}", b.body));
                    break;
                }
            }
        }
        match why {
            Some(reason) => skip(reason),
            // Nothing of it placed is never "checked and clear".
            None if mine.is_empty() => skip("none of its model's bodies were placed".into()),
            None => out.solids.extend(mine),
        }
    }
    Ok(out)
}

/// The most triangles [`shown_fixtures`] gives, so a detailed vise model can't stall the view.
pub const MAX_SHOWN_TRIANGLES: usize = 1_500_000;

/// A setup's workholding to draw, in design coordinates, each piece with its fixture's id: the
/// fixtures' bodies as display meshes (their triangles shaded, their own edges drawn) and the
/// parallels as boxes. Display only: nothing decides geometry from it.
#[derive(Clone, Debug, Default)]
pub struct ShownFixtures {
    pub meshes: Vec<(String, solidcraft_geom::Mesh)>,
    /// The parallels' boxes in the WCS, by their low and high corners: placed with `to_design`.
    pub boxes: Vec<(String, [f64; 3], [f64; 3])>,
    /// The WCS-to-design matrix (by columns) the boxes are placed with.
    pub to_design: [[f64; 4]; 4],
    /// Fixtures with nothing to draw (no library folder, a missing or changed model), and why.
    pub unchecked: Vec<Unchecked>,
    /// Only part of the workholding is in `meshes`: the models had more than
    /// [`MAX_SHOWN_TRIANGLES`] triangles, a body would not mesh, or the work was cancelled. The
    /// view says so, so a part drawing never reads as all.
    pub cut_short: bool,
}

/// The matrix (by columns) taking WCS coordinates back into the design's.
pub fn wcs_to_design(w: &Wcs) -> [[f64; 4]; 4] {
    let (x, z) = (w.x_axis, w.z_axis);
    let y = [z[1] * x[2] - z[2] * x[1], z[2] * x[0] - z[0] * x[2], z[0] * x[1] - z[1] * x[0]];
    [[x[0], x[1], x[2], 0.0], [y[0], y[1], y[2], 0.0], [z[0], z[1], z[2], 0.0], [w.origin[0], w.origin[1], w.origin[2], 1.0]]
}

/// The setup's workholding placed and read as in [`fixture_solids`], meshed for display and taken
/// back from the WCS into design coordinates. Slow the first time a model is read
/// (a STEP import): call it off the window thread.
///
/// # Errors
/// The placement's refusal, in words.
pub fn shown_fixtures(setup: &Setup, folder: Option<&Path>, stock_box: Option<StockBox>, cancel: &dyn Fn() -> bool) -> Result<ShownFixtures, String> {
    let solids = solids_of(setup, folder, stock_box, cancel, true)?;
    let to_design = wcs_to_design(&setup.wcs);
    let mut out = ShownFixtures { meshes: Vec::new(), boxes: Vec::new(), to_design, unchecked: solids.unchecked.clone(), cut_short: false };
    let mut triangles = 0;
    for s in &solids.solids {
        if cancel() {
            out.cut_short = true;
            break;
        }
        // Fine enough to read as the vise, coarse enough for a big casting: a thousandth of it.
        let chord = (s.solid.size() * 1e-3).max(0.05);
        let Some(mesh) = s.solid.mesh(&solidcraft_kernel::MeshTolerance::chord(chord)).ok().and_then(|m| solidcraft_kernel::body::placed_mesh(&m, &to_design)) else {
            out.cut_short = true;
            continue;
        };
        triangles += mesh.triangles.len();
        if triangles > MAX_SHOWN_TRIANGLES {
            out.cut_short = true;
            break;
        }
        out.meshes.push((s.fixture.clone(), mesh));
    }
    out.boxes = solids.parallels.iter().map(|p| (p.fixture.clone(), p.min, p.max)).collect();
    Ok(out)
}

/// The workholding as `cam-sim` obstacles: one per fixture (the union of its bodies), then one
/// per parallel, each with the fixture's id.
///
/// # Errors
/// A fixture body the kernel can't measure, in words.
pub fn fixture_obstacles(solids: &FixtureSolids) -> Result<Vec<(String, Box<dyn Obstacle>)>, String> {
    let mut out: Vec<(String, Box<dyn Obstacle>)> = Vec::new();
    let mut ids: Vec<&str> = Vec::new();
    for s in &solids.solids {
        if !ids.contains(&s.fixture.as_str()) {
            ids.push(&s.fixture);
        }
    }
    for id in ids {
        let bodies: Vec<Body> = solids.solids.iter().filter(|s| s.fixture == id).map(|s| s.solid.clone()).collect();
        let solid = PartSolid::new(bodies).map_err(|e| format!("fixture `{id}`: {e}"))?;
        out.push((id.to_owned(), Box::new(solid)));
    }
    for p in &solids.parallels {
        let v = |a: [f64; 3]| Vec3::new(a[0], a[1], a[2]);
        out.push((p.fixture.clone(), Box::new(BoxSolid { min: v(p.min), max: v(p.max) })));
    }
    Ok(out)
}

/// The zones a part must stay out of, as WCS boxes, each with its fixture: for a fixture with a
/// seat, the stock's width between the jaws over the grip depth from the stock's bottom; for a
/// dovetail stock, the whole box up to the tenon's top.
pub fn held_zones(setup: &Setup, stock_box: Option<StockBox>) -> Result<Vec<(String, StockBox)>, String> {
    let placed = place(&setup.workholding, &setup.stock, stock_box).map_err(|e| e.to_string())?;
    // Nothing grips: nothing is held. Else the stock's box, which a body or an earlier setup's
    // result has only when given: without it the check is not made, never passed.
    if placed.fixtures.iter().all(|f| f.grip.is_none()) {
        return Ok(Vec::new());
    }
    let b = solidcraft_cam_fixture::stock_bounds(&setup.stock, stock_box).map_err(|e| e.to_string())?;
    let mut zones = Vec::new();
    for (u, f) in setup.workholding.iter().zip(&placed.fixtures) {
        let Some(grip) = f.grip else { continue };
        let top = (b.0[2] + grip).min(b.1[2]);
        if let (Stock::Box { tenon: Some(t), .. }, solidcraft_doc::manufacture::model::FixtureKind::Dovetail) = (&setup.stock, u.def.kind) {
            zones.push((u.def.id.clone(), (b.0, [b.1[0], b.1[1], b.0[2] + t.height])));
        } else if top > b.0[2] {
            zones.push((u.def.id.clone(), (b.0, [b.1[0], b.1[1], top])));
        }
    }
    Ok(zones)
}

/// `PartInWorkholding` for each part body that has more than [`PART_IN_WORKHOLDING_VOLUME`] in
/// common with a held zone: an exact kernel boolean, never a mesh. `parts` are the part bodies by
/// name, in design coordinates.
///
/// # Errors
/// A boolean or volume the kernel can't give, or `cancel` answering true, in words: the check is
/// then not made, never passed.
pub fn part_in_workholding(
    setup: &Setup,
    parts: &[(String, Body)],
    stock_box: Option<StockBox>,
    cancel: &dyn Fn() -> bool,
) -> Result<Vec<SetupFinding>, String> {
    let zones = held_zones(setup, stock_box)?;
    let mut findings = Vec::new();
    if zones.is_empty() {
        return Ok(findings);
    }
    let to_wcs = design_to_wcs(&setup.wcs);
    for (name, body) in parts {
        let part = solidcraft_kernel::transform_matrix(body, to_wcs).map_err(|e| format!("part body {name:?}: {e}"))?;
        for (fixture, (lo, hi)) in &zones {
            if cancel() {
                return Err(CANCELLED.into());
            }
            let zone = solidcraft_kernel::box_solid(Vec3::new(lo[0], lo[1], lo[2]), Vec3::new(hi[0], hi[1], hi[2]))
                .map_err(|e| format!("the zone `{fixture}` holds: {e}"))?;
            let common =
                solidcraft_kernel::boolean(&part, &zone, BoolOp::Intersect).map_err(|e| format!("part body {name:?} in `{fixture}`: {e}"))?;
            let Some(common) = common else { continue };
            let volume = common.volume_at(0.0).ok_or_else(|| format!("part body {name:?} in `{fixture}`: the common volume can't be measured"))?;
            if volume > PART_IN_WORKHOLDING_VOLUME {
                findings.push(SetupFinding::PartInWorkholding { fixture: fixture.clone(), body: name.clone(), volume });
            }
        }
    }
    Ok(findings)
}

/// A box stock as an exact solid in the WCS. A dovetail blank's bottom `height` narrows to the
/// tenon (`cam_model::Tenon`): everything of that slab outside the tenon's flanks is gone, the two
/// flank wedges and, when the tenon's foot is narrower than the box, the shoulders beside it.
/// `None` for other stock.
///
/// # Errors
/// The kernel's refusal, in words.
pub fn box_stock_solid(stock: &Stock) -> Result<Option<Body>, String> {
    let Stock::Box { min, max, tenon } = stock else { return Ok(None) };
    let v = |a: [f64; 3]| Vec3::new(a[0], a[1], a[2]);
    let whole = solidcraft_kernel::box_solid(v(*min), v(*max)).map_err(|e| format!("the stock: {e}"))?;
    let Some(t) = tenon else { return Ok(Some(whole)) };
    let (along, across) = match t.along {
        solidcraft_doc::manufacture::model::StockAxis::X => (0, 1),
        solidcraft_doc::manufacture::model::StockAxis::Y => (1, 0),
    };
    let top = min[2] + t.height;
    let centre = (min[across] + max[across]) / 2.0;
    let big = 4.0 * (0..3).map(|k| max[k] - min[k]).fold(0.0, f64::max);
    // The slab the tenon is cut from, and what of it lies between the two flanks.
    let slab = solidcraft_kernel::box_solid(v(*min), v([max[0], max[1], top])).map_err(|e| format!("the tenon's slab: {e}"))?;
    let mut kept = slab.clone();
    for side in [1.0, -1.0] {
        // A box on the tenon's side of its top edge, then turned about that edge so its face
        // leans out by the flank angle going down.
        let edge = centre + side * t.width / 2.0;
        let (mut lo, mut hi) = ([min[0] - big, min[1] - big, top - big], [max[0] + big, max[1] + big, top + big]);
        if side > 0.0 {
            hi[across] = edge;
        } else {
            lo[across] = edge;
        }
        let keep = solidcraft_kernel::box_solid(v(lo), v(hi)).map_err(|e| format!("the tenon's flank: {e}"))?;
        let mut axis = [0.0; 3];
        axis[along] = 1.0;
        let mut out = [0.0; 3];
        out[across] = side;
        // Turning `out` about `axis` by +angle moves it toward (axis × out); the flank's outward
        // normal leans up (+Z), so turn by the angle's sign that makes (axis × out) point up.
        let up = axis[0] * out[1] - axis[1] * out[0];
        let mut origin = [0.0; 3];
        origin[across] = edge;
        origin[2] = top;
        let keep = solidcraft_kernel::transform(&keep, Vec3::new(0.0, 0.0, 0.0), v(origin), v(axis), t.angle * up.signum())
            .map_err(|e| format!("the tenon's flank: {e}"))?;
        kept = solidcraft_kernel::boolean(&kept, &keep, BoolOp::Intersect)
            .map_err(|e| format!("the tenon: {e}"))?
            .ok_or_else(|| "the tenon has no material between its flanks".to_owned())?;
    }
    let wedges = solidcraft_kernel::boolean(&slab, &kept, BoolOp::Cut).map_err(|e| format!("the flank wedges: {e}"))?;
    match wedges {
        None => Ok(Some(whole)),
        Some(w) => solidcraft_kernel::boolean(&whole, &w, BoolOp::Cut)
            .map_err(|e| format!("the dovetail blank: {e}"))?
            .map(Some)
            .ok_or_else(|| "the dovetail blank has no material".to_owned()),
    }
}

#[cfg(test)]
#[path = "manufacture_fixture_solids_tests.rs"]
mod tests;
