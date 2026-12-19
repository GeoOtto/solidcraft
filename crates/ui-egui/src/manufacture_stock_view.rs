//! The stock left after the operation picked in the Manufacture window, drawn see-through over
//! the model in the viewport's overlay pass (George, 2026-12-07: "is in process stock not working
//! still?"). The engine works the stock out (`manufacture_stock_view`) on a thread of its own
//! from a copy of the session; a new pick or an edit starts it again and stops the old run.
//! Display only: nothing here measures or decides geometry.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use egui::{Color32, Stroke};
use solidcraft_engine::cmd::manufacture_stock_view::{KeptStocks, STOPPED, ShownStock, begin_stock_view};
use solidcraft_kernel::api::Vec3;
use solidcraft_viewport::vec::Vec3Ops;

use crate::SolveApp;
use crate::viewport::Proj;

/// Triangles drawn in one frame at most; past it the stock is drawn by its edges alone.
const MAX_DRAWN_TRIANGLES: usize = 150_000;

/// How long a pick or an edit must stay put before the stock is worked out, so clicking down the
/// list or typing in a form doesn't start (and stop) a run each time.
const SETTLE_SECONDS: f64 = 0.5;

/// How far the view may turn before the see-through faces are sorted again (about 3 degrees):
/// the order back to front barely changes inside that, and sorting is the slow part.
const RESORT_COS: f64 = 0.9986;

/// What the stock is for: the session, its design's revision and the operation.
type Key = (u64, u64, String);

/// Answers remembered for picks at the design's revision, so going back to an operation shows
/// its stock at once; older revisions' answers are dropped.
const REMEMBERED: usize = 32;

/// What has been asked and what has come back.
#[derive(Default)]
struct State {
    /// The run in progress.
    running: Option<Running>,
    /// The answers so far, newest first, each with what it was for.
    done: Vec<(Key, Result<Arc<ShownStock>, String>)>,
    /// Every stock worked out, by what it was cut from: a run for a pick whose stock is cut
    /// from the same toolpaths as one already worked out answers at once (only an edit to the
    /// picked operation or one before it cuts the stock again).
    kept: KeptStocks,
    /// The pick waiting to settle, and when it was first seen.
    settling: Option<(Key, f64)>,
}

/// The faces of the stock last drawn, sorted back to front for one view direction, and the
/// mesh last painted for one exact view, so a still view costs nothing and a turning one
/// re-sorts only every few degrees.
#[derive(Default)]
struct Drawn {
    /// The stock these are for, by its triangles' address.
    stock: usize,
    /// The view direction the order was sorted for.
    eye: Option<Vec3>,
    /// Triangle numbers back to front, each with how squarely it faces the eye.
    order: Vec<(u32, f32)>,
    /// The view and colour the mesh was painted for, and the mesh.
    painted: Option<(solidcraft_viewport::Mat4, egui::Rect, Color32, Arc<egui::Mesh>)>,
}

fn drawn_id() -> egui::Id {
    egui::Id::unique("manufacture_stock_view.drawn")
}

struct Running {
    key: Key,
    stop: Arc<AtomicBool>,
    #[cfg(not(target_arch = "wasm32"))]
    worker: crate::starting::Worker<Result<Arc<ShownStock>, String>>,
}

type Shared = Arc<Mutex<State>>;

fn state_id() -> egui::Id {
    egui::Id::unique("manufacture_stock_view.state")
}

fn target_id() -> egui::Id {
    egui::Id::unique("manufacture_stock_view.target")
}

/// The operation the stock is shown after: the picked one, else the last of the picked setup,
/// else the last of the program, so the stock shows without a pick.
fn target(ctx: &egui::Context) -> Option<String> {
    ctx.data(|d| d.get_temp::<Option<String>>(target_id())).flatten()
}

fn hidden_id() -> egui::Id {
    egui::Id::unique("manufacture_stock_view.hidden")
}

fn state(ctx: &egui::Context) -> Shared {
    ctx.data_mut(|d| d.get_temp_mut_or_insert_with(state_id(), Shared::default).clone())
}

/// Whether the stock after the picked operation is shown (on until unticked).
pub(crate) fn shown(ctx: &egui::Context) -> bool {
    !ctx.data(|d| d.get_temp::<bool>(hidden_id()).unwrap_or(false))
}

pub(crate) fn set_shown(ctx: &egui::Context, on: bool) {
    ctx.data_mut(|d| {
        d.insert_temp(hidden_id(), !on);
    });
}

fn stop(r: &Running) {
    r.stop.store(true, Ordering::Relaxed);
}

/// Keeps the stock in step with the pick and the design: called each frame the Manufacture window
/// is drawn, after it has set the picked operation.
pub(crate) fn tick(app: &SolveApp, ctx: &egui::Context, after: Option<String>) {
    ctx.data_mut(|d| d.insert_temp(target_id(), after));
    let shared = state(ctx);
    let Ok(mut st) = shared.lock() else { return };
    let wanted = target(ctx).filter(|_| shown(ctx)).map(|op| (app.session.uid, app.session.doc_revision(), op));
    let Some(key) = wanted else {
        if let Some(r) = st.running.take() {
            stop(&r);
        }
        return;
    };
    if st.done.iter().any(|(k, _)| *k == key) {
        st.settling = None;
        // A run for another pick goes on to its end and is remembered too.
        poll(&mut st);
        return;
    }
    if st.running.as_ref().is_some_and(|r| r.key == key) {
        poll(&mut st);
        return;
    }
    // Wait for the pick or the edit to settle before starting a run; a run for another pick goes
    // on meanwhile, so a quick look at another operation and back loses nothing.
    poll(&mut st);
    let now = ctx.input(|i| i.time);
    let since = match &st.settling {
        Some((k, t)) if *k == key => now - t,
        _ => {
            st.settling = Some((key.clone(), now));
            0.0
        }
    };
    if since < SETTLE_SECONDS {
        ctx.request_repaint_after(std::time::Duration::from_secs_f64(SETTLE_SECONDS - since));
        return;
    }
    st.settling = None;
    if let Some(r) = st.running.take() {
        stop(&r);
    }
    let job = match begin_stock_view(&app.session, &key.2) {
        Ok(job) => job,
        Err(e) => {
            remember(&mut st, key, Err(e));
            return;
        }
    };
    let flag = Arc::new(AtomicBool::new(false));
    #[cfg(not(target_arch = "wasm32"))]
    {
        let f = flag.clone();
        let kept = st.kept.clone();
        match crate::starting::Worker::spawn("cam-stock-view", ctx.clone(), move || job.run_kept(&f, &kept)) {
            Ok(worker) => st.running = Some(Running { key, stop: flag, worker }),
            Err(e) => remember(&mut st, key, Err(e.to_string())),
        }
    }
    // The browser has no threads: the stock is worked out in place.
    #[cfg(target_arch = "wasm32")]
    {
        let answer = job.run_kept(&flag, &st.kept);
        remember(&mut st, key, answer);
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn poll(st: &mut State) {
    use crate::starting::Poll;
    let Some(r) = st.running.as_ref() else { return };
    let answer = match r.worker.poll() {
        Poll::Running => return,
        Poll::Done(a) => a,
        Poll::Failed => Err(tr!("ui.cam.stock_crashed").to_string()),
    };
    if let Some(r) = st.running.take() {
        // A stopped run's answer is for a pick that is gone: keep the last stock drawn instead.
        if !matches!(&answer, Err(e) if e == STOPPED) {
            remember(st, r.key, answer);
        }
    }
}

/// Puts an answer first, dropping answers for an older design (they can never be asked for
/// again) and the oldest past [`REMEMBERED`].
fn remember(st: &mut State, key: Key, answer: Result<Arc<ShownStock>, String>) {
    st.done.retain(|(k, _)| k.0 == key.0 && k.1 == key.1 && *k != key);
    st.done.insert(0, (key, answer));
    st.done.truncate(REMEMBERED);
}

/// The newest answer for the stock after `picked`: while an edit is worked out, the one from
/// before it.
fn answer_for<'s>(st: &'s State, picked: &str) -> Option<&'s Result<Arc<ShownStock>, String>> {
    st.done.iter().find(|(k, _)| k.2 == picked).map(|(_, a)| a)
}

#[cfg(target_arch = "wasm32")]
fn poll(_: &mut State) {}

/// What to say under the tick box: working, what could not be shown, or why there is none.
pub(crate) fn status(ctx: &egui::Context) -> Option<String> {
    if !shown(ctx) {
        return None;
    }
    let shared = state(ctx);
    let st = shared.lock().ok()?;
    let picked = target(ctx)?;
    if st.running.as_ref().is_some_and(|r| r.key.2 == picked) || st.settling.as_ref().is_some_and(|(k, _)| k.2 == picked) {
        return Some(tr!("ui.cam.stock_working").to_string());
    }
    match answer_for(&st, &picked) {
        Some(Ok(s)) if !s.notes.is_empty() => Some(s.notes.join("\n")),
        Some(Err(e)) => Some(tr!("ui.cam.stock_failed", why = e).to_string()),
        _ => None,
    }
}

/// The stock to draw: the last one worked out for the picked operation.
fn current(ctx: &egui::Context) -> Option<Arc<ShownStock>> {
    if !shown(ctx) {
        return None;
    }
    let picked = target(ctx)?;
    let shared = state(ctx);
    let st = shared.lock().ok()?;
    match answer_for(&st, &picked) {
        Some(Ok(s)) => Some(s.clone()),
        _ => None,
    }
}

fn v(a: [f64; 3]) -> Vec3 {
    Vec3::new(a[0], a[1], a[2])
}

/// How solid one stock face is drawn: light enough that a toolpath under it still reads.
const FACE_ALPHA: u8 = 50;

/// The see-through faces toward the eye as one mesh: the last one when the view hasn't moved, else projected
/// again in the kept order, sorted afresh only once the view has turned past [`RESORT_COS`].
fn faces_mesh(drawn: &mut Drawn, stock: &ShownStock, proj: &Proj, eye: Vec3, accent: Color32) -> Arc<egui::Mesh> {
    let id = stock.triangles.as_ptr() as usize;
    if drawn.stock != id {
        *drawn = Drawn { stock: id, ..Drawn::default() };
    }
    if let Some((vp, rect, painted_in, mesh)) = &drawn.painted
        && *vp == proj.vp
        && *rect == proj.rect
        && *painted_in == accent
    {
        return mesh.clone();
    }
    let point = |k: u32| v(stock.positions.get(k as usize).copied().unwrap_or_default());
    if drawn.eye.is_none_or(|e| e.dot(eye) < RESORT_COS) {
        let mut faces: Vec<(f64, u32, f32)> = Vec::with_capacity(stock.triangles.len());
        for (i, tri) in stock.triangles.iter().enumerate() {
            let [a, b, c] = tri.map(point);
            let n = (b - a).cross(c - a);
            let l = n.len();
            if l <= 0.0 {
                continue;
            }
            // Only the faces toward the eye (wound outward, so their normal points back at it):
            // one see-through layer over the toolpaths, never a stack of them (Bill, 12-19).
            let facing = (-n.dot(eye) / l) as f32;
            if facing <= 0.0 {
                continue;
            }
            let depth = ((a + b + c) * (1.0 / 3.0)).dot(eye);
            faces.push((depth, i as u32, facing));
        }
        faces.sort_by(|x, y| y.0.partial_cmp(&x.0).unwrap_or(std::cmp::Ordering::Equal));
        drawn.order = faces.into_iter().map(|(_, i, f)| (i, f)).collect();
        drawn.eye = Some(eye);
    }
    let mut mesh = egui::Mesh::default();
    for &(i, facing) in &drawn.order {
        let Some(tri) = stock.triangles.get(i as usize) else { continue };
        let [a, b, c] = tri.map(point);
        let (Some(pa), Some(pb), Some(pc)) = (proj.to_screen(a), proj.to_screen(b), proj.to_screen(c)) else { continue };
        let shade = 0.55 + 0.45 * facing;
        let colour = Color32::from_rgba_unmultiplied(
            (f32::from(accent.r()) * shade) as u8,
            (f32::from(accent.g()) * shade) as u8,
            (f32::from(accent.b()) * shade) as u8,
            FACE_ALPHA,
        );
        let base = mesh.vertices.len() as u32;
        for p in [pa, pb, pc] {
            mesh.colored_vertex(p, colour);
        }
        mesh.add_triangle(base, base + 1, base + 2);
    }
    let mesh = Arc::new(mesh);
    drawn.painted = Some((proj.vp, proj.rect, accent, mesh.clone()));
    mesh
}

/// Draws the stock see-through, its faces shaded by how squarely they face the eye, back to
/// front, and its creases as lines.
pub(crate) fn paint(app: &SolveApp, painter: &egui::Painter, proj: &Proj) {
    if app.manufacture.as_ref().is_none_or(|w| !w.is_on(&app.session.document_id)) {
        return;
    }
    // The playback draws its own stock, as cut so far.
    if crate::manufacture_playback_view::active(painter.ctx()) {
        return;
    }
    let Some(stock) = current(painter.ctx()) else { return };
    paint_stock(painter, proj, &stock, crate::prefs::cam_stock_colour(&app.preferences));
}

/// Draws a stock see-through in `colour` (the in-process stock colour), its faces shaded by how
/// squarely they face the eye, back to front, and its creases as lines.
pub(crate) fn paint_stock(painter: &egui::Painter, proj: &Proj, stock: &ShownStock, colour: Color32) {
    let (_, eye) = proj.ray(proj.rect.center());
    if stock.triangles.len() <= MAX_DRAWN_TRIANGLES {
        let ctx = painter.ctx();
        let drawn = ctx.data_mut(|d| d.get_temp_mut_or_insert_with(drawn_id(), || Arc::new(Mutex::new(Drawn::default()))).clone());
        if let Ok(mut drawn) = drawn.lock() {
            let mesh = faces_mesh(&mut drawn, stock, proj, eye, colour);
            painter.add(egui::Shape::mesh(mesh));
        }
    }
    let edge = Stroke::new(1.2, colour);
    for [a, b] in stock.edges.iter() {
        if let (Some(a), Some(b)) = (proj.to_screen(v(*a)), proj.to_screen(v(*b))) {
            painter.line_segment([a, b], edge);
        }
    }
}

#[cfg(test)]
#[path = "manufacture_stock_view_tests.rs"]
mod tests;
