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
use solidcraft_cam_part::PartSolid;
use solidcraft_cam_sim::process::{self, OperationRun, ProcessOptions, SetupRun, snapshot_growth};
use solidcraft_cam_sim::{ClosedMesh, Obstacle, SimError};
use solidcraft_doc::manufacture::ShortStockBody;
use solidcraft_doc::manufacture::model::{Setup, Stock, Tool, Toolpath};
use solidcraft_doc::{Document, FeatureKind, MeshConvertMethod, MeshData};

use super::CommandSpec;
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

pub static COMMANDS: &[CommandSpec] = &[CommandSpec::new(CMD, "Stock to Solid Body", crate::checked!("cam.stock.to_body", to_body))
    .begins_edit()
    .icon("body")
    .contract(&CONTRACT)
    .output(output_schema_for::<StockToBody>)
    .params(
        "setup: id; operation?: id (the stock after it; else after the whole setup); cell?: mm (0.05, at least 0.01); name? → body, feature, cell, grown_by, fit, oversize (the most it stands outside the real stock, mm), triangles, faces, volume (mm³), stored (native | step), warnings (what was left out or changed, in shop words). The material left as a solid body in design coordinates, never smaller than the real stock. A snapshot: it does not follow later edits. One undo step",
    )];

/// How many times a cell too fine for the stock is doubled before the command gives up.
const MAX_COARSENINGS: usize = 6;

/// Why a stock was not made: the cell is too fine for it (a larger one fits), or anything else.
enum Failed {
    TooFine(String),
    Other(crate::EngineError),
}

impl From<crate::EngineError> for Failed {
    fn from(e: crate::EngineError) -> Self {
        Failed::Other(e)
    }
}

/// What a run up to the asked stock needs: each setup's toolpaths with their tools.
struct Planned {
    setups: Vec<(Setup, Vec<(Arc<Toolpath>, Tool)>)>,
    /// The stock asked for: after this operation of the last setup, else after the whole setup.
    operation: Option<String>,
    /// The bodies a body stock names, as solids.
    bodies: Vec<(String, PartSolid)>,
    /// "OP10 Pocket1" or "OP10".
    label: String,
    /// What was left out or done differently from what was asked, in shop words (George,
    /// 2026-12-08: things go through by default; the programmer is told).
    warnings: Vec<String>,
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
    let mut warnings = Vec::new();
    for &i in &order {
        let su = all[i].clone();
        let mut paths = super::manufacture_toolpath::setup_toolpaths(s, &su.id).map_err(|e| bad(CMD, format!("setup {:?}: {e}", su.id)))?;
        if su.id == setup
            && let Some(op) = operation
        {
            let Some(asked) = su.operations.iter().position(|o| o.id == op) else {
                return Err(bad(CMD, format!("setup {setup:?} has no operation {op:?}")));
            };
            // A suppressed operation cuts nothing: its stock is the one before it.
            if let Some(o) = su.operations.get(asked).filter(|o| o.suppressed) {
                warnings.push(format!("'{}' is suppressed, so the stock is the one before it", o.name));
            }
            let before: Vec<&str> = su.operations.iter().take(asked + 1).map(|o| o.id.as_str()).collect();
            paths.retain(|(id, _)| before.contains(&id.as_str()));
        }
        let mut runs = Vec::with_capacity(paths.len());
        for (id, t) in paths {
            let found = su.operations.iter().find(|o| o.id == id);
            let tool_id = found.map(|o| o.tool.clone()).unwrap_or_default();
            match s.doc.manufacture.tool(&tool_id).cloned() {
                Some(tool) => runs.push((t, tool)),
                None => warnings.push(format!(
                    "'{}' has no tool in the job's tool list, so the body is made without its cut",
                    found.map_or(id.as_str(), |o| o.name.as_str())
                )),
            }
        }
        setups.push((su, runs));
    }
    let st = s.world_state()?;
    let mut bodies = Vec::new();
    for (su, _) in &setups {
        if let Stock::Body { body } = &su.stock {
            let b = st.body(body).ok_or_else(|| bad(CMD, format!("setup {:?}: its stock body {body:?} is not in the design", su.id)))?;
            let solid = PartSolid::new(vec![b.body.clone()]).map_err(|e| bad(CMD, format!("setup {:?}: its stock body {body:?}: {e}", su.id)))?;
            bodies.push((body.clone(), solid));
        }
    }
    let target = setups.last().map(|(su, _)| su).ok_or_else(|| bad(CMD, format!("no setup {setup:?}")))?;
    let op_name = operation.and_then(|op| target.operations.iter().find(|o| o.id == op)).map(|o| o.name.clone());
    let head = target.op_number.map_or_else(|| target.name.clone(), |n| format!("OP{n}"));
    let label = match op_name {
        Some(n) => format!("{head} {n}"),
        None => head,
    };
    Ok(Planned { setups, operation: operation.map(str::to_owned), bodies, label, warnings })
}

/// The stock asked for, simulated at `cell` and grown by `grow`. An operation that cannot be
/// simulated is left out and named in `warnings`.
fn simulate(
    p: &Planned,
    cell: f64,
    grow: f64,
    with_operations: bool,
    warnings: &mut Vec<String>,
    cancel: &dyn Fn() -> bool,
) -> std::result::Result<process::InProcessStock, Failed> {
    let runs: Vec<SetupRun<'_>> = p
        .setups
        .iter()
        .map(|(su, ops)| SetupRun {
            setup: su,
            operations: if with_operations { ops.iter().map(|(t, tool)| OperationRun { toolpath: t, tool }).collect() } else { Vec::new() },
        })
        .collect();
    let bodies: Vec<(&str, &dyn Obstacle)> = p.bodies.iter().map(|(n, b)| (n.as_str(), b as &dyn Obstacle)).collect();
    let options = ProcessOptions { cell: Some(cell), grow, ..ProcessOptions::default() };
    let done = process::run(&runs, &bodies, &options, cancel).map_err(|e| match e {
        SimError::TooMuchWork(why) => Failed::TooFine(why),
        e => Failed::Other(bad(CMD, e.to_string())),
    })?;
    if !done.complete {
        return Err(bad(CMD, "cancelled").into());
    }
    let (su, _) = p.setups.last().ok_or_else(|| bad(CMD, "no setup"))?;
    if with_operations {
        let name = |id: &str| {
            p.setups.iter().find_map(|(su, _)| su.operations.iter().find(|o| o.id == id)).map_or_else(|| id.to_string(), |o| o.name.clone())
        };
        for st in &done.setups {
            for op in &st.operations {
                if let Err(e) = &op.report {
                    warnings.push(format!("'{}' could not be simulated, so the body is made without its cut ({e})", name(&op.operation)));
                }
            }
        }
    }
    // Moves the run could not follow and setups it could not make a stock for are left out of
    // the body: each is said (George's go-through rule), the operations that failed whole above.
    let setup_name = |id: &str| p.setups.iter().find(|(su, _)| su.id == id).map_or_else(|| id.to_string(), |(su, _)| su.name.clone());
    let op_name =
        |id: &str| p.setups.iter().find_map(|(su, _)| su.operations.iter().find(|o| o.id == id)).map_or_else(|| id.to_string(), |o| o.name.clone());
    warnings.extend(
        super::manufacture_stock_view::run_notes_named(&done, &op_name, &setup_name)
            .into_iter()
            .filter(|n| !n.contains("could not be followed to its end"))
            .map(|n| n.replace("are in the stock", "are in the body")),
    );
    let stock = match (&p.operation, with_operations) {
        (Some(op), true) => done.after(&su.id, op),
        _ => done.after_setup(&su.id),
    };
    let stock = match stock {
        Some(x) => Some(x),
        // The asked operation was left out: the stock after the last one before it that ran.
        None => p.operation.as_ref().and_then(|_| done.after_setup(&su.id)),
    };
    Ok(stock.cloned().ok_or_else(|| bad(CMD, format!("setup {:?} has no stock", su.id)))?)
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

/// How far `mesh.convert` (reconstruct, at a tolerance of `cell` or finer: [`fit_tolerances`])
/// may put a fitted face from the mesh it fits, for a mesh `diagonal` mm across: its doubt band,
/// the larger of twice the tolerance and a thousandth of the diagonal (feature-mesh-fit `deviation::doubt_rel`). A face
/// further off is left as the mesh's own facets.
fn fit_bound(cell: f64, diagonal: f64) -> f64 {
    (2.0 * cell).max(1e-3 * diagonal)
}

/// How many times a mesh that came out bigger than its growth was sized for is made again, grown
/// more (Verify Vera, 2026-12-08: grow more rather than settle for a body inside the stock).
const MAX_REGROWS: usize = 2;

/// What [`grown_to_fit`] made: the thing, the growth and fit bound it was made with, and how far
/// it may still sit inside the real stock (0 when its fit bound covers it).
struct Fitted<M> {
    made: M,
    grow: f64,
    fit: f64,
    short_by: f64,
}

/// The fit bound for a stock `d0` mm across before growth, grown by the growth that bound asks
/// for: growing by g moves each face of the box out by g, so the diagonal grows by at most 2·√3·g.
fn sized_fit(cell: f64, d0: f64) -> f64 {
    let mut fit = fit_bound(cell, d0);
    for _ in 0..3 {
        fit = fit.max(fit_bound(cell, d0 + 2.0 * 3f64.sqrt() * snapshot_growth(cell, fit)));
    }
    fit
}

/// Makes the stock's mesh with `make(grow)` (the mesh and its diagonal), the growth sized for a
/// stock `d0` mm across. When the mesh comes out bigger than that, so `mesh.convert` may put a
/// face further off than the growth allows, it is made again grown for the size it came out
/// (plus a hundredth of a cell), at most [`MAX_REGROWS`] times; what still falls short is
/// returned in `short_by`, never hidden.
fn grown_to_fit<M>(cell: f64, d0: f64, mut make: impl FnMut(f64) -> std::result::Result<(M, f64), Failed>) -> std::result::Result<Fitted<M>, Failed> {
    let mut fit = sized_fit(cell, d0);
    let mut tries = 0;
    loop {
        let grow = snapshot_growth(cell, fit);
        let (made, d) = make(grow)?;
        let wanted = fit_bound(cell, d);
        if wanted <= fit || tries == MAX_REGROWS {
            return Ok(Fitted { made, grow, fit, short_by: (wanted - fit).max(0.0) });
        }
        tries += 1;
        // The mesh is `d` across at this growth; growing it more by Δ adds at most 2·√3·Δ.
        let mut next = wanted;
        for _ in 0..3 {
            next = next.max(fit_bound(cell, d + 2.0 * 3f64.sqrt() * (snapshot_growth(cell, next) - grow)));
        }
        fit = next + cell / 100.0;
    }
}

/// The stock as the closed mesh to convert, the growth it was made with, the fit bound it allows
/// for, and how far it may still sit inside the real stock (0 when covered). The growth depends
/// on the mesh's size (through the fit bound), so it is sized from the stock before any cut
/// (which holds every later stock), then checked on the mesh and grown again when short.
fn stock_mesh(
    p: &Planned,
    cell: f64,
    warnings: &mut Vec<String>,
    cancel: &dyn Fn() -> bool,
) -> std::result::Result<(ClosedMesh, f64, f64, f64), Failed> {
    let start = simulate(p, cell, 0.0, false, &mut Vec::new(), cancel)?;
    let (lo, hi) = start.bounds().ok_or_else(|| bad(CMD, "the stock has no material"))?;
    let d0 = diagonal([lo.x, lo.y, lo.z], [hi.x, hi.y, hi.z]);
    let mut these = Vec::new();
    let fitted = grown_to_fit(cell, d0, |grow| {
        these.clear();
        let stock = simulate(p, cell, grow, true, &mut these, cancel)?;
        let mesh = stock.solid_mesh(MAX_TRIANGLES).map_err(|e| match e {
            SimError::TooMuchWork(why) => Failed::TooFine(why),
            e => Failed::Other(bad(CMD, e.to_string())),
        })?;
        let (lo, hi) = mesh_box(&mesh);
        let d = diagonal(lo, hi);
        Ok((mesh, d))
    })?;
    if fitted.short_by > 0.0 {
        these.push(short_words(fitted.short_by));
    }
    warnings.append(&mut these);
    Ok((fitted.made, fitted.grow, fitted.fit, fitted.short_by))
}

/// The warning for a stock body that may be `short_by` mm inside the real stock, in shop words.
pub(crate) fn short_words(short_by: f64) -> String {
    format!("the stock body may be up to {short_by:.3} mm smaller than the real stock: heights, air moves and links that use it may reach into metal")
}

/// The tolerances the mesh is fitted to, tried in turn: a quarter of the cell, then a quarter of
/// the mesh's shortest edge when that is smaller. The dexel mesh is all flat facets with steps a
/// cell wide (or less, where the cut depths differ a little), and the solid is built through a
/// STEP round trip that merges edges shorter than the fit tolerance: fitted at the cell itself, a
/// pocket's stepped walls came back open ("an edge is used by one face only"). A finer fit puts
/// the faces nearer the mesh, so [`fit_bound`] at the cell still holds.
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
    let first = cell / 4.0;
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
fn convert(mesh: &ClosedMesh, cell: f64) -> Result<(Frozen, usize, f64)> {
    let mut last = None;
    for tolerance in fit_tolerances(mesh, cell) {
        match convert_at(mesh, tolerance) {
            Ok(done) => return Ok(done),
            Err(e) => last = Some(e),
        }
    }
    Err(last.unwrap_or_else(|| bad(CMD, "the stock's mesh could not be made a solid")))
}

fn convert_at(mesh: &ClosedMesh, tolerance: f64) -> Result<(Frozen, usize, f64)> {
    const NAME: &str = "Stock";
    let mut doc = Document::default();
    let data = MeshData {
        name: NAME.into(),
        positions: mesh.positions.iter().flatten().copied().collect(),
        triangles: mesh.triangles.iter().flatten().copied().collect(),
        corner_normals: Default::default(),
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
    Ok((freeze(&scratch, body)?, faces, volume))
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
    let mut warnings = planned.warnings.clone();
    // A cell too fine for the stock (too many columns or triangles) is doubled until one fits,
    // and the reply says which cell was used.
    let mut cell = cell;
    let mut made = None;
    let mut why = String::new();
    for _ in 0..=MAX_COARSENINGS {
        let mut these = Vec::new();
        match stock_mesh(&planned, cell, &mut these, &|| false) {
            Ok(m) => {
                warnings.append(&mut these);
                made = Some(m);
                break;
            }
            Err(Failed::TooFine(w)) => {
                why = w;
                cell *= 2.0;
            }
            Err(Failed::Other(e)) => return Err(e),
        }
    }
    let Some((mesh, grow, fit, short_by)) = made else {
        return Err(bad(CMD, format!("the stock has too much detail for a body, even at a {} mm grid ({why})", cell / 2.0)));
    };
    if cell > r.cell.unwrap_or(DEFAULT_CELL) {
        warnings.push(format!("made at a {cell} mm grid: the one asked for has too much detail for this stock"));
    }
    let triangles = mesh.triangles.len();
    let (frozen, faces, volume) = convert(&mesh, cell)?;
    let state = s.model.state();
    let wanted = r.name.as_deref().map(str::trim).filter(|n| !n.is_empty()).map_or_else(|| format!("Stock after {}", planned.label), str::to_owned);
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
    if let Some(f) = doc.feature_mut(feature) {
        // The root component: the mesh was made in design coordinates.
        f.component = 0;
        f.body_names = vec![name.clone()];
    }
    // A body that may be short travels with that shortfall: every setup cutting from it warns.
    if short_by > 0.0 {
        let mfg = Arc::make_mut(&mut doc.manufacture);
        mfg.short_stock_bodies.push(ShortStockBody { feature, short_by });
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
        oversize: grow + fit + std::f64::consts::SQRT_2 * cell / 2.0,
        triangles,
        faces,
        volume,
        stored: stored.into(),
        warnings,
    };
    serde_json::to_value(reply).map_err(|e| bad(CMD, e.to_string()))
}

#[cfg(test)]
#[path = "manufacture_stock_body_tests.rs"]
mod tests;
