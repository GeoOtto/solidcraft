//! Stock to a solid body (`cam.stock.to_body`): the material left after an operation or a setup
//! becomes an ordinary solid body in the design, which the design's own STEP export then writes
//! at its true size (George, 2026-12-06: Fusion only gives an STL, "at a weird size").
//!
//! How (cam-plan "Plan - Stock to a solid body"): the stock is simulated again at a fine cell
//! (cam-sim `process::run`), grown so the result is never smaller than the real stock
//! ([`snapshot_growth`]); its dexels become a closed mesh (`DexelStock::solid_mesh`); that mesh is
//! converted to a solid by the design's own `mesh.convert` (reconstruct) in a scratch design, and
//! only the converted B-rep comes into this design, as a base feature like an imported STEP body.
//! The mesh is never saved.
//!
//! The body is a snapshot: it does not follow later toolpath edits. Nothing in CAM decides
//! anything from it.

use std::sync::Arc;

use serde_json::Value;
use solidcraft_cam_sim::process::{self, OperationRun, ProcessOptions, SetupRun, StockModel, snapshot_growth};
use solidcraft_cam_sim::{Against, ClosedMesh, Obstacle};
use solidcraft_doc::manufacture::model::{Setup, Stock, Tool, Toolpath};
use solidcraft_doc::{Document, FeatureKind, MeshConvertMethod, MeshData};

use super::CommandSpec;
use super::manufacture_stock_check::{ReadStock, stock_solid};
use super::remove_history::{Frozen, FrozenPayload, freeze};
use crate::params::bad;
use crate::schema::manufacture_stock::{StockToBody, StockToBodyParams};
use crate::schema::{TypedContract, output_schema_for};
use crate::{Result, Session};

const CMD: &str = "cam.stock.to_body";
const CONTRACT: TypedContract<StockToBodyParams> = TypedContract::new();

/// The cell the stock is simulated at when none is given, mm.
pub const DEFAULT_CELL: f64 = 0.05;
/// The finest cell allowed, mm.
pub const MIN_CELL: f64 = 0.01;
/// The most triangles the stock's mesh may have (Vera's cap on the plan: the fitting time grows
/// with the count).
pub const MAX_TRIANGLES: usize = 200_000;

pub static COMMANDS: &[CommandSpec] = &[CommandSpec::new(CMD, "In-Process Stock to Solid Body", crate::checked!("cam.stock.to_body", to_body))
    .begins_edit()
    .icon("body")
    .contract(&CONTRACT)
    .output(output_schema_for::<StockToBody>)
    .params(
        "setup: id; operation?: id (the stock after it; else after the whole setup); cell?: mm (0.05, at least 0.01); name? → body, feature, cell, grown_by, fit, oversize (the most it stands outside the real stock, as measured, mm), triangles, faces, volume (mm³), stored (native | step). The material left as a solid body in a component of its own named like it, in design coordinates, never smaller than the real stock. A snapshot: it does not follow later edits. One undo step",
    )];

/// What a run up to the asked stock needs: each setup's toolpaths with their tools.
struct Planned {
    setups: Vec<(Setup, Vec<(Arc<Toolpath>, Tool)>)>,
    /// The stock asked for: after this operation of the last setup, else after the whole setup.
    operation: Option<String>,
    /// The bodies a body stock names, as solids.
    bodies: Vec<ReadStock>,
    /// "OP10 Pocket1" or "OP10".
    label: String,
}

/// The setups the target's stock comes from, earliest first: the target, the setup its stock is
/// taken from, and so on.
fn chain(setups: &[Setup], target: &str) -> Result<Vec<usize>> {
    let find = |id: &str| setups.iter().position(|s| s.id == id);
    let mut at = find(target).ok_or_else(|| bad(CMD, format!("no setup {target:?}")))?;
    let mut out = vec![at];
    while let Stock::FromSetup { setup, .. } = &setups[at].stock {
        at = find(setup).ok_or_else(|| bad(CMD, format!("setup {:?} takes its stock from {setup:?}, which is not in the program", setups[at].id)))?;
        if out.contains(&at) || out.len() > setups.len() {
            return Err(bad(CMD, format!("setup {target:?}'s stock comes round to itself through {:?}", setups[at].id)));
        }
        out.push(at);
    }
    out.reverse();
    Ok(out)
}

fn plan(s: &mut Session, setup: &str, operation: Option<&str>) -> Result<Planned> {
    let all = s.doc.manufacture.setups.clone();
    let order = chain(&all, setup)?;
    let mut setups = Vec::with_capacity(order.len());
    for &i in &order {
        let su = all[i].clone();
        let mut paths = super::manufacture_toolpath::setup_toolpaths(s, &su.id).map_err(|e| bad(CMD, format!("setup {:?}: {e}", su.id)))?;
        if su.id == setup
            && let Some(op) = operation
        {
            let at = paths.iter().position(|(id, _)| id == op).ok_or_else(|| {
                if su.operations.iter().any(|o| o.id == op) {
                    bad(CMD, format!("{op:?} is suppressed: it leaves no stock of its own"))
                } else {
                    bad(CMD, format!("setup {setup:?} has no operation {op:?}"))
                }
            })?;
            paths.truncate(at + 1);
        }
        // A probe takes nothing off: the stock after one is the stock before it.
        paths.retain(|(id, _)| !su.operations.iter().any(|o| o.id == *id && super::manufacture_toolpath::is_probe_op(&s.doc.manufacture, o)));
        let mut runs = Vec::with_capacity(paths.len());
        for (id, t) in paths {
            let tool_id = su.operations.iter().find(|o| o.id == id).map(|o| o.tool.clone()).unwrap_or_default();
            let tool = s
                .doc
                .manufacture
                .tool(&tool_id)
                .cloned()
                .ok_or_else(|| bad(CMD, format!("{id:?}: its tool {tool_id:?} is not in the program")))?;
            runs.push((t, tool));
        }
        setups.push((su, runs));
    }
    let st = s.world_state()?;
    let mut bodies = Vec::new();
    for (su, _) in &setups {
        bodies.extend(stock_solid(&st, &su.stock).map_err(|e| bad(CMD, format!("setup {:?}: {e}", su.id)))?);
    }
    let target = setups.last().map(|(su, _)| su).ok_or_else(|| bad(CMD, format!("no setup {setup:?}")))?;
    let op_name = operation.and_then(|op| target.operations.iter().find(|o| o.id == op)).map(|o| o.name.clone());
    let head = target.op_number.map_or_else(|| target.name.clone(), |n| format!("OP{n}"));
    let label = match op_name {
        Some(n) => format!("{head} {n}"),
        None => head,
    };
    // The stock after the one asked for is the stock after the last that cuts; with none that does,
    // the setup's own.
    let last = setups.last().and_then(|(_, runs)| runs.last()).map(|(t, _)| t.operation.clone());
    Ok(Planned { operation: operation.and(last), setups, bodies, label })
}

/// The stock asked for, simulated at `cell` and grown by `grow`.
fn simulate(p: &Planned, cell: f64, grow: f64, with_operations: bool, cancel: &dyn Fn() -> bool) -> Result<process::InProcessStock> {
    simulate_as(p, StockModel::Centre, cell, grow, with_operations, cancel)
}

/// [`simulate`], as the copy `model`.
fn simulate_as(
    p: &Planned,
    model: StockModel,
    cell: f64,
    grow: f64,
    with_operations: bool,
    cancel: &dyn Fn() -> bool,
) -> Result<process::InProcessStock> {
    let runs: Vec<SetupRun<'_>> = p
        .setups
        .iter()
        .map(|(su, ops)| SetupRun {
            setup: su,
            operations: if with_operations { ops.iter().map(|(t, tool)| OperationRun { toolpath: t, tool }).collect() } else { Vec::new() },
        })
        .collect();
    let bodies: Vec<(&str, &(dyn Obstacle + Sync))> = p.bodies.iter().map(|r| (r.name.as_str(), &*r.solid as &(dyn Obstacle + Sync))).collect();
    let options = ProcessOptions { cell: Some(cell), grow, model, ..ProcessOptions::default() };
    let done = process::run(&runs, &bodies, &options, cancel).map_err(|e| bad(CMD, e.to_string()))?;
    if !done.complete {
        return Err(bad(CMD, "cancelled"));
    }
    let (su, _) = p.setups.last().ok_or_else(|| bad(CMD, "no setup"))?;
    if with_operations {
        for st in &done.setups {
            for op in &st.operations {
                if let Err(e) = &op.report {
                    return Err(bad(CMD, format!("operation {:?} could not be simulated: {e}", op.operation)));
                }
            }
        }
    }
    let stock = match (&p.operation, with_operations) {
        (Some(op), true) => done.after(&su.id, op),
        _ => done.after_setup(&su.id),
    };
    stock.cloned().ok_or_else(|| bad(CMD, format!("setup {:?} has no stock", su.id)))
}

fn diagonal(lo: [f64; 3], hi: [f64; 3]) -> f64 {
    (0..3).map(|k| (hi[k] - lo[k]).powi(2)).sum::<f64>().sqrt()
}

fn mesh_box(m: &ClosedMesh) -> ([f64; 3], [f64; 3]) {
    let mut lo = [f64::INFINITY; 3];
    let mut hi = [f64::NEG_INFINITY; 3];
    for p in &m.positions {
        for k in 0..3 {
            lo[k] = lo[k].min(p[k]);
            hi[k] = hi[k].max(p[k]);
        }
    }
    (lo, hi)
}

/// How far `mesh.convert` (reconstruct, at `tolerance` or finer: [`fit_tolerances`])
/// may put a fitted face from the mesh it fits, for a mesh `diagonal` mm across: its doubt band,
/// the larger of twice the tolerance and a thousandth of the diagonal (feature-mesh-fit `deviation::doubt_rel`). A face
/// further off is left as the mesh's own facets.
fn fit_bound(tolerance: f64, diagonal: f64) -> f64 {
    (2.0 * tolerance).max(1e-3 * diagonal)
}

/// The tolerances whose [`fit_bound`] the stock is grown for, in cells, tried in turn: the one the
/// mesh is really fitted at first, then the whole cell, should a face come out further off than
/// that ([`compared`]).
const ROOMS: [f64; 2] = [FIRST_FIT, 1.0];

/// The first tolerance the mesh is fitted at, in cells ([`fit_tolerances`]).
const FIRST_FIT: f64 = 0.25;

/// The most the body stands outside the real stock, from what was measured on columns `cell`
/// apart: what lies between two columns, and between two heights along one, can be that much
/// further off.
fn oversize(measured: f64, cell: f64) -> f64 {
    measured + (std::f64::consts::SQRT_2 + 1.0) * cell / 2.0
}

/// The stock as the closed mesh to convert, the growth it was made with and the fit bound it
/// allows for. The growth depends on the mesh's size (through the fit bound), so it is sized
/// from the stock before any cut (which holds every later stock), then checked on the mesh.
/// `room` is the tolerance the fit's bound is for ([`ROOMS`]), mm. `held` is the stock's
/// [`StockModel::Conservative`] copy, to tell its skins by.
fn stock_mesh(p: &Planned, held: &process::InProcessStock, cell: f64, room: f64, cancel: &dyn Fn() -> bool) -> Result<(ClosedMesh, f64, f64)> {
    let start = simulate(p, cell, 0.0, false, cancel)?;
    let (lo, hi) = start.bounds().ok_or_else(|| bad(CMD, "the stock has no material"))?;
    let d0 = diagonal([lo.x, lo.y, lo.z], [hi.x, hi.y, hi.z]);
    // Growing by g moves each face of the box out by g, so the diagonal grows by at most 2·√3·g.
    // Joining rounds the heights out by at most a quarter of a cell more.
    let mut fit = fit_bound(room, d0);
    for _ in 0..3 {
        fit = fit_bound(room, d0 + 2.0 * 3f64.sqrt() * (snapshot_growth(cell, fit) + cell / 4.0));
    }
    let grow = snapshot_growth(cell, fit);
    // Two levels a flute length apart leave a skin between them that isn't there: the flutes are
    // shrunk to grow the stock.
    let stock = simulate(p, cell, grow, true, cancel)?.without_skins(held, grow);
    // A sloping or rounded surface touches itself at corners of the grid, which no solid can.
    let mesh = stock.body_mesh(MAX_TRIANGLES).map_err(|e| bad(CMD, e.to_string()))?;
    let (lo, hi) = mesh_box(&mesh);
    let d = diagonal(lo, hi);
    if fit_bound(room, d) > fit {
        return Err(bad(CMD, format!("the stock's mesh is {d:.3} mm across, more than the {d0:.3} mm its growth was sized for")));
    }
    Ok((mesh, grow, fit))
}

/// The tolerances the mesh is fitted to, tried in turn: a quarter of the cell, then a quarter of
/// the mesh's shortest edge when that is smaller. The dexel mesh is all flat facets with steps a
/// cell wide (or less, where the cut depths differ a little), and the solid is built through a
/// STEP round trip that merges edges shorter than the fit tolerance: fitted at the cell itself, a
/// pocket's stepped walls came back open ("an edge is used by one face only"). A finer fit puts
/// the faces nearer the mesh, so [`fit_bound`] at the first one still holds.
fn fit_tolerances(mesh: &ClosedMesh, cell: f64) -> Vec<f64> {
    let shortest = mesh
        .triangles
        .iter()
        .flat_map(|t| (0..3).map(move |k| (t[k], t[(k + 1) % 3])))
        .filter_map(|(a, b)| {
            let (p, q) = (mesh.positions.get(a as usize)?, mesh.positions.get(b as usize)?);
            Some(((p[0] - q[0]).powi(2) + (p[1] - q[1]).powi(2) + (p[2] - q[2]).powi(2)).sqrt())
        })
        .filter(|l| *l > 0.0)
        .fold(f64::INFINITY, f64::min);
    let first = FIRST_FIT * cell;
    let mut out = vec![first];
    if shortest.is_finite() && shortest / 4.0 < first {
        out.push((shortest / 4.0).max(MIN_FIT_TOLERANCE));
    }
    out
}

/// The finest fit asked of `mesh.convert`, mm.
const MIN_FIT_TOLERANCE: f64 = 1e-4;

/// The closed mesh as a solid, converted by `mesh.convert` (reconstruct) in a scratch design of
/// its own, frozen into the payload of a base feature. Each of [`fit_tolerances`] is tried until
/// one builds; the last one's refusal is the answer when none does.
fn convert(mesh: &ClosedMesh, cell: f64) -> Result<Converted> {
    let mut last = None;
    for tolerance in fit_tolerances(mesh, cell) {
        match convert_at(mesh, tolerance) {
            Ok(done) => return Ok(done),
            Err(e) => last = Some(e),
        }
    }
    Err(last.unwrap_or_else(|| bad(CMD, "the stock's mesh could not be made a solid")))
}

/// A stock's mesh as a solid.
struct Converted {
    frozen: Frozen,
    body: solidcraft_kernel::Body,
    faces: usize,
    volume: f64,
    /// What it was fitted at, mm.
    tolerance: f64,
}

/// How `body` compares with `real`, the stock as it is (not grown), or `None` once `cancel` has
/// answered: read on facets no more than [`MEASURE_CHORD`] off its faces, else on its faces.
fn compared(body: &solidcraft_kernel::Body, real: &process::InProcessStock, cancel: &dyn Fn() -> bool) -> Result<Option<Against>> {
    let unread = |e: String| bad(CMD, format!("the stock's body could not be measured against the stock: {e}"));
    let exact = solidcraft_cam_part::PartSolid::for_stock(vec![body.clone()]).map_err(|e| unread(e.to_string()))?.with_exact_within(f64::MAX);
    let solid: Box<dyn Obstacle + Send + Sync> = match solidcraft_cam_part::FacetSolid::for_stock(exact, MEASURE_CHORD) {
        Ok(facets) => Box::new(facets),
        Err((exact, _)) => exact,
    };
    real.against(solid.as_ref(), cancel).map_err(|e| unread(e.to_string()))
}

/// How far the facets a finished body is measured on may stand off its faces, mm. Its faces are
/// the stock's flats, which the facets are on.
const MEASURE_CHORD: f64 = 1e-3;

/// The longest piece of a column of the real stock that may be outside the body, mm: the kernel's
/// own tolerance.
const SHORT: f64 = 1e-6;

/// The stock as it is, not grown, to measure the finished body by: with half the cell, or the cell
/// itself where that is too much work.
fn real_stock(p: &Planned, cell: f64, cancel: &dyn Fn() -> bool) -> Result<process::InProcessStock> {
    let fine = simulate(p, cell / 2.0, 0.0, true, cancel);
    if cancel() { fine } else { fine.or_else(|_| simulate(p, cell, 0.0, true, cancel)) }
}

/// The finished body, and how it was made.
struct Fitted {
    frozen: Frozen,
    faces: usize,
    volume: f64,
    triangles: usize,
    grow: f64,
    fit: f64,
    /// The most it was measured to stand off the real stock, mm.
    off: f64,
}

/// The first of [`ROOMS`] whose mesh (`make`, given the room in mm) becomes a solid that holds all
/// of `real`. A room that can't be made, converted or measured passes to the next; when none
/// works the last one's reason is the answer. A stop ends it at once.
fn fitted(
    cell: f64,
    real: &process::InProcessStock,
    make: &dyn Fn(f64) -> Result<(ClosedMesh, f64, f64)>,
    cancel: &dyn Fn() -> bool,
    lap: &mut dyn FnMut(&str),
) -> Result<Fitted> {
    let mut why = None;
    for room in ROOMS.map(|r| r * cell) {
        let mut in_room = || {
            let (mesh, grow, fit) = make(room)?;
            let done = convert(&mesh, cell)?;
            lap("stock grown and made a solid");
            let seen = compared(&done.body, real, cancel)?.ok_or_else(|| bad(CMD, "cancelled"))?;
            lap("solid measured against the stock");
            // The bound the growth allowed for must be the one of the fit really used.
            if !(seen.short <= SHORT && done.tolerance <= room) {
                log::warn!("{CMD}: grown by {grow:.3} mm, the solid leaves out {:.4} mm of the stock", seen.short);
                return Err(bad(CMD, "the solid came out smaller than the stock in places, so none was made: try another cell"));
            }
            let Converted { frozen, faces, volume, .. } = done;
            Ok(Fitted { frozen, faces, volume, triangles: mesh.triangles.len(), grow, fit, off: seen.off })
        };
        match in_room() {
            Ok(f) => return Ok(f),
            Err(e) if cancel() => return Err(e),
            Err(e) => {
                log::warn!("{CMD}: with {room:.3} mm of room: {e}");
                why = Some(e);
            }
        }
    }
    Err(why.unwrap_or_else(|| bad(CMD, "the stock's mesh could not be made a solid")))
}

fn convert_at(mesh: &ClosedMesh, tolerance: f64) -> Result<Converted> {
    const NAME: &str = "Stock";
    let mut doc = Document::default();
    let data = MeshData {
        name: NAME.into(),
        positions: mesh.positions.iter().flatten().copied().collect(),
        triangles: mesh.triangles.iter().flatten().copied().collect(),
        corner_normals: Default::default(),
        fan_diagonals: Default::default(),
        color: None,
    };
    doc.add_feature(FeatureKind::MeshImport { file: "stock".into(), meshes: vec![data] }, Some("Stock mesh"))?;
    let id = doc.add_feature(
        FeatureKind::MeshConvert {
            body: NAME.into(),
            tolerance: format!("{tolerance} mm").into(),
            method: MeshConvertMethod::Reconstruct,
            repair: mesh.self_touching,
        },
        Some("Stock solid"),
    )?;
    let scratch = Session::new(doc);
    if let Some(e) = scratch.model.result(id).and_then(|r| r.error.clone()) {
        return Err(bad(CMD, format!("the stock's mesh could not be made a solid: {e}")));
    }
    let state = scratch.model.state();
    let body = state.body(NAME).ok_or_else(|| bad(CMD, "the stock's mesh did not become a body"))?;
    if body.body.is_mesh() {
        return Err(bad(CMD, "the stock's mesh stayed a mesh"));
    }
    let faces = body.body.face_count();
    let volume = solidcraft_kernel::measure(&body.body)?.volume;
    Ok(Converted { frozen: freeze(&scratch, body)?, body: body.body.clone(), faces, volume, tolerance })
}

fn to_body(s: &mut Session, p: &Value) -> Result<Value> {
    let r: StockToBodyParams = crate::schema::read(CMD, p)?;
    let cell = r.cell.unwrap_or(DEFAULT_CELL);
    if !cell.is_finite() || cell < MIN_CELL {
        return Err(bad(CMD, format!("`cell` must be at least {MIN_CELL} mm")));
    }
    if s.doc.marker.is_some_and(|m| m < s.doc.features.len()) {
        return Err(bad(CMD, "the history marker is rolled back: move it to the end first"));
    }
    let planned = plan(s, &r.setup, r.operation.as_deref())?;
    let cancel = || false;
    let mut clock = std::time::Instant::now();
    let mut lap = |what: &str| {
        log::info!("{CMD}: {what} in {:.2} s", clock.elapsed().as_secs_f64());
        clock = std::time::Instant::now();
    };
    let real = real_stock(&planned, cell, &cancel)?;
    lap("stock to measure by");
    let held = simulate_as(&planned, StockModel::Conservative, cell, 0.0, true, &cancel)?;
    lap("stock to tell its skins by");
    let make = |room: f64| stock_mesh(&planned, &held, cell, room, &cancel);
    let Fitted { frozen, faces, volume, triangles, grow, fit, off } = fitted(cell, &real, &make, &cancel, &mut lap)?;
    let state = s.model.state();
    let wanted = r.name.as_deref().map(str::trim).filter(|n| !n.is_empty()).map_or_else(|| format!("In-process stock after {}", planned.label), str::to_owned);
    let mut doc = (*s.doc).clone();
    let taken = |n: &str| state.body(n).is_some() || doc.features.iter().any(|f| f.name == n);
    let name = if taken(&wanted) { solidcraft_doc::copy_name(&wanted, taken) } else { wanted };
    let (step, records, stored) = match &frozen.payload {
        FrozenPayload::Records(rec) => (Arc::from(""), Some(rec.clone()), "native"),
        FrozenPayload::Step(st) => (st.clone(), None, "step"),
    };
    let feature = doc.add_feature(
        FeatureKind::Import { file: name.clone(), step, components: Vec::new(), skip: Vec::new(), records, body_index: None },
        Some(&name),
    )?;
    // A component of its own, held where it is: placed on the design's origin, so the mesh made in
    // design coordinates lies where the stock is.
    let component = doc.add_component(Some(&name), 0)?;
    if let Some(o) = doc.occurrences.iter_mut().find(|o| o.component == component) {
        o.grounded = true;
    }
    if let Some(f) = doc.feature_mut(feature) {
        f.component = component;
        f.body_names = vec![name.clone()];
    }
    s.set_doc(doc);
    s.selection.clear();
    s.refresh();
    if let Some(e) = s.model.result(feature).and_then(|r| r.error.clone()) {
        return Err(bad(CMD, format!("the stock's body could not be built: {e}")));
    }
    if s.model.state().body(&name).is_none() {
        return Err(bad(CMD, "the stock's body did not come in"));
    }
    let reply = StockToBody {
        body: name.clone(),
        feature,
        name,
        cell,
        grown_by: grow,
        fit,
        oversize: oversize(off, real.dexels.cell()) + planned.bodies.iter().map(|b| b.proud).fold(0.0, f64::max),
        triangles,
        faces,
        volume,
        stored: stored.into(),
    };
    serde_json::to_value(reply).map_err(|e| bad(CMD, e.to_string()))
}

#[cfg(test)]
#[path = "manufacture_stock_body_tests.rs"]
mod tests;
