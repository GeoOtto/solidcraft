//! The stock left after the operation picked in the Manufacture window, drawn see-through over
//! the model, from the model scene on the graphics card (George, 2026-12-07: "is in process stock not working
//! still?"). The engine works the stock out (`manufacture_stock_view`) on a thread of its own
//! from a copy of the session; a new pick or an edit starts it again and stops the old run.
//! Display only: nothing here measures or decides geometry.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use egui::{Color32, Stroke};
use solidcraft_engine::cmd::manufacture_stock_view::{STOPPED, ShownStock, StockToolpaths, begin_stock_view, stock_toolpaths};
use solidcraft_engine::cmd::manufacture_toolpath::toolpaths_made;
use solidcraft_kernel::api::Vec3;
use solidcraft_theme::Tokens;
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

/// What the stock is for: the session, its design's revision, the operation, and the toolpaths it
/// is cut with ([`StockToolpaths::key`]).
type Key = (u64, u64, String, u64);

/// What [`StockToolpaths`] were last asked for: the session, its design's revision, the
/// operation, and how many toolpaths had been made.
type Asked = (u64, u64, String, u64);

/// What has been asked and what has come back.
#[derive(Default)]
struct State {
    /// The run in progress.
    running: Option<Running>,
    /// The last answer.
    done: Option<Done>,
    /// The pick waiting to settle, and when it was first seen.
    settling: Option<(Key, f64)>,
    /// The toolpaths there are for the stock, asked again only when something changed.
    toolpaths: Option<(Asked, StockToolpaths)>,
    /// Whether the last answer, made for another operation than the one picked now, is still that
    /// operation's stock: asked again only when something changed.
    earlier: Option<(Asked, bool)>,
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
    /// The triangles toward the eye, back to front.
    order: Vec<u32>,
    /// The view and colour the mesh was painted for, and the mesh.
    painted: Option<(solidcraft_viewport::Mat4, egui::Rect, Color32, Arc<egui::Mesh>)>,
}

fn drawn_id() -> egui::Id {
    egui::Id::unique("manufacture_stock_view.drawn")
}

/// An answer, and what it was made for and from.
struct Done {
    key: Key,
    from: StockToolpaths,
    answer: Result<Arc<ShownStock>, String>,
}

struct Running {
    key: Key,
    from: StockToolpaths,
    stop: Arc<AtomicBool>,
    #[cfg(not(target_arch = "wasm32"))]
    worker: crate::starting::Worker<Result<ShownStock, String>>,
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
/// is drawn, after it has set the picked operation. After an edit the stock drawn is the one up to
/// the edited toolpath, until the new ones are made (George, 2026-12-23). `generating` is whether a
/// Generate is being made: a stock that still holds waits for all of its toolpaths, not worked out
/// again at each one. It never makes one itself, so an operation whose Generate is stopped stays
/// without (Bill, 2026-12-23).
pub(crate) fn tick(app: &SolveApp, ctx: &egui::Context, after: Option<String>, generating: bool) {
    ctx.data_mut(|d| d.insert_temp(target_id(), after));
    let shared = state(ctx);
    let Ok(mut st) = shared.lock() else { return };
    let Some(op) = target(ctx).filter(|_| shown(ctx)) else {
        if let Some(r) = st.running.take() {
            stop(&r);
        }
        return;
    };
    let (uid, revision) = (app.session.uid, app.session.work_revision());
    let asked = (uid, revision, op.clone(), toolpaths_made());
    let toolpaths = match &st.toolpaths {
        Some((a, t)) if *a == asked => t.clone(),
        _ => {
            let t = stock_toolpaths(&app.session, &op);
            st.toolpaths = Some((asked, t.clone()));
            t
        }
    };
    let earlier = st.done.as_ref().filter(|d| d.key.2 != op && d.answer.is_ok()).map(|d| (d.key.2.clone(), d.from.clone()));
    if let Some((of, from)) = earlier {
        let asked = (uid, revision, of, toolpaths_made());
        if st.earlier.as_ref().is_none_or(|(a, _)| *a != asked) {
            let holds = stock_toolpaths(&app.session, &asked.2).still_holds(&from);
            st.earlier = Some((asked, holds));
        }
    }
    let key: Key = (uid, revision, op, toolpaths.key);
    if st.done.as_ref().is_some_and(|d| d.key == key) {
        st.settling = None;
        return;
    }
    // While the missing toolpaths are being made, a stock that still holds is enough: the whole
    // one is asked for when they are there.
    let waits = generating && toolpaths.missing;
    let enough = |k: &Key, from: &StockToolpaths| *k == key || (waits && k.2 == key.2 && toolpaths.still_holds(from));
    if st.running.as_ref().is_some_and(|r| enough(&r.key, &r.from)) {
        st.settling = None;
        poll(&mut st);
        return;
    }
    if let Some(r) = st.running.take() {
        stop(&r);
    }
    if st.done.as_ref().is_some_and(|d| d.answer.is_ok() && enough(&d.key, &d.from)) {
        st.settling = None;
        return;
    }
    // Wait for the pick or the edit to settle before starting a run.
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
    let job = match begin_stock_view(&app.session, &key.2) {
        Ok(job) => job,
        Err(e) => {
            st.done = Some(Done { key, from: toolpaths, answer: Err(e) });
            return;
        }
    };
    let flag = Arc::new(AtomicBool::new(false));
    #[cfg(not(target_arch = "wasm32"))]
    {
        let f = flag.clone();
        match crate::starting::Worker::spawn("cam-stock-view", ctx.clone(), move || job.run(&f)) {
            Ok(worker) => st.running = Some(Running { key, from: toolpaths, stop: flag, worker }),
            Err(e) => st.done = Some(Done { key, from: toolpaths, answer: Err(e.to_string()) }),
        }
    }
    // The browser has no threads: the stock is worked out in place.
    #[cfg(target_arch = "wasm32")]
    {
        let answer = job.run(&flag).map(Arc::new);
        st.done = Some(Done { key, from: toolpaths, answer });
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn poll(st: &mut State) {
    use crate::starting::Poll;
    let Some(r) = st.running.as_ref() else { return };
    let answer = match r.worker.poll() {
        Poll::Running => return,
        Poll::Done(a) => a.map(Arc::new),
        Poll::Failed => Err(tr!("ui.cam.stock_crashed").to_string()),
    };
    if let Some(r) = st.running.take() {
        // A stopped run's answer is for a pick that is gone.
        if !matches!(&answer, Err(e) if e == STOPPED) {
            st.done = Some(Done { key: r.key, from: r.from, answer });
        }
    }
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
    if st.working_on(&picked) {
        return Some(tr!("ui.cam.stock_working").to_string());
    }
    match st.holding(&picked)? {
        Ok(s) if !s.notes.is_empty() => Some(s.notes.join("\n")),
        Ok(_) => None,
        Err(e) => Some(tr!("ui.cam.stock_failed", why = e).to_string()),
    }
}

impl State {
    /// The last answer for `operation`, unless the design has changed under it: a stock that
    /// starts from an edited blank or holds the cut of an edited toolpath is never shown.
    fn holding(&self, operation: &str) -> Option<&Result<Arc<ShownStock>, String>> {
        let d = self.done.as_ref().filter(|d| d.key.2 == operation)?;
        let (_, now) = self.toolpaths.as_ref().filter(|(asked, _)| asked.2 == operation)?;
        now.still_holds(&d.from).then_some(&d.answer)
    }

    /// Whether the stock after `operation` is being worked out, or about to be.
    fn working_on(&self, operation: &str) -> bool {
        self.running.as_ref().is_some_and(|r| r.key.2 == operation) || self.settling.as_ref().is_some_and(|(k, _)| k.2 == operation)
    }

    /// The stock drawn until the one after `operation` is there: the last one worked out, when only
    /// the pick has changed since. Taken away at once it left the part bare for seconds at every
    /// pick (George, 2026-12-29: "The stock disappeared entirely"). One an edit has put out of date
    /// is never kept.
    fn until_ready(&self, operation: &str) -> Option<&Arc<ShownStock>> {
        let d = self.done.as_ref().filter(|_| self.working_on(operation))?;
        let (asked, holds) = self.earlier.as_ref()?;
        d.answer.as_ref().ok().filter(|_| *holds && asked.2 == d.key.2)
    }
}

/// The stock to draw: the last one worked out for the picked operation, while it still holds, and
/// until there is one the stock drawn before ([`State::until_ready`]).
fn current(ctx: &egui::Context) -> Option<Arc<ShownStock>> {
    if !shown(ctx) {
        return None;
    }
    let picked = target(ctx)?;
    let shared = state(ctx);
    let st = shared.lock().ok()?;
    match st.holding(&picked) {
        Some(answer) => answer.as_ref().ok().cloned(),
        None => st.until_ready(&picked).cloned(),
    }
}

fn v(a: [f64; 3]) -> Vec3 {
    Vec3::new(a[0], a[1], a[2])
}

/// How solid one stock face is drawn: light enough that a toolpath under it still reads.
const FACE_ALPHA: u8 = 50;

/// How solid a face is drawn that something ran into the stock left: it is what to look at.
const STRUCK_ALPHA: u8 = 190;

/// The color of face `i` of `stock`, and how solid it is drawn: `red` where a holder, the machine's
/// spindle or a rapid went through material (George, 2026-12-24).
fn face_color(stock: &ShownStock, i: usize, color: Color32, red: Color32) -> [u8; 4] {
    if stock.struck.get(i).copied().unwrap_or(false) {
        let [r, g, b, _] = red.to_array();
        return [r, g, b, STRUCK_ALPHA];
    }
    let [r, g, b, _] = color.to_array();
    [r, g, b, FACE_ALPHA]
}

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
        let mut faces: Vec<(f64, u32)> = Vec::with_capacity(stock.triangles.len());
        for (i, tri) in stock.triangles.iter().enumerate() {
            let [a, b, c] = tri.map(point);
            // Only the faces toward the eye (wound outward, so their normal points back at it):
            // one see-through layer over the toolpaths, never a stack of them (Bill, 12-19).
            if (b - a).cross(c - a).dot(eye) >= 0.0 {
                continue;
            }
            let depth = ((a + b + c) * (1.0 / 3.0)).dot(eye);
            faces.push((depth, i as u32));
        }
        faces.sort_by(|x, y| y.0.partial_cmp(&x.0).unwrap_or(std::cmp::Ordering::Equal));
        drawn.order = faces.into_iter().map(|(_, i)| i).collect();
        drawn.eye = Some(eye);
    }
    let mut mesh = egui::Mesh::default();
    let red = Tokens::get().error;
    for &i in &drawn.order {
        let Some(tri) = stock.triangles.get(i as usize) else { continue };
        let [a, b, c] = tri.map(point);
        let (Some(pa), Some(pb), Some(pc)) = (proj.to_screen(a), proj.to_screen(b), proj.to_screen(c)) else { continue };
        let normals = stock.normals.get(i as usize).copied().unwrap_or_default();
        let base = mesh.vertices.len() as u32;
        let [r, g, b, alpha] = face_color(stock, i as usize, accent, red);
        for (p, n) in [pa, pb, pc].into_iter().zip(normals) {
            // Shaded by how squarely the material's surface there faces the eye.
            let facing = -(f64::from(n[0]) * eye.x + f64::from(n[1]) * eye.y + f64::from(n[2]) * eye.z);
            let shade = 0.55 + 0.45 * facing.clamp(0.0, 1.0) as f32;
            let part = |c: u8| (f32::from(c) * shade) as u8;
            mesh.colored_vertex(p, Color32::from_rgba_unmultiplied(part(r), part(g), part(b), alpha));
        }
        mesh.add_triangle(base, base + 1, base + 2);
    }
    let mesh = Arc::new(mesh);
    drawn.painted = Some((proj.vp, proj.rect, accent, mesh.clone()));
    mesh
}

/// The width of the stock's edges, points.
pub(crate) const EDGE_WIDTH: f32 = 1.2;

/// What the model scene draws of the stock, kept on the graphics card while the camera moves.
/// Before 2026-12-23 every face toward the eye and every crease was projected and made again on
/// the processor in each frame of an orbit, pan or zoom (George: "showing in process stock
/// noticeably slows down the 3d nav").
struct ScenePlan {
    /// The design the plan was made for.
    document: String,
    /// Changes whenever anything drawn changes; part of the model scene's key.
    key: u64,
    /// Kept, so that no other stock can take its address while the key is by it.
    stock: Arc<ShownStock>,
    colour: Color32,
    /// Physical pixels per egui point (the card's line widths are in pixels).
    ppp: f32,
}

thread_local! {
    /// The window thread's plan: the frame that prepares it builds the model scene on it.
    static SCENE_PLAN: std::cell::RefCell<Option<ScenePlan>> = const { std::cell::RefCell::new(None) };
}

/// The still stock to draw now: none with the Manufacture window closed, while the playback draws
/// its own stock, as cut so far, or while an open setup form draws the stock being typed in. It
/// stays until the playback's first one is there, so the view is never without.
pub(crate) fn still(app: &SolveApp, ctx: &egui::Context) -> Option<Arc<ShownStock>> {
    app.manufacture.as_ref().filter(|w| w.is_on(&app.session.document_id))?;
    if crate::manufacture_playback_view::draws_stock(ctx) || crate::manufacture_setup::draws_stock(app) {
        return None;
    }
    current(ctx)
}

/// Works out which stock this frame's model scene draws ([`add_to_scene`]); call it before the
/// model scene's key is taken.
pub(crate) fn prepare(app: &SolveApp, ctx: &egui::Context) {
    use std::hash::{Hash, Hasher};
    let plan = still(app, ctx).map(|stock| {
        let (colour, ppp) = (crate::prefs::cam_stock_colour(&app.preferences), ctx.pixels_per_point());
        let mut h = std::collections::hash_map::DefaultHasher::new();
        (Arc::as_ptr(&stock) as usize, colour, ppp.to_bits()).hash(&mut h);
        ScenePlan { document: app.session.document_id.clone(), key: h.finish(), stock, colour, ppp }
    });
    SCENE_PLAN.set(plan);
}

/// What [`add_to_scene`] draws, as one number, for the model scene's key.
pub(crate) fn scene_key(app: &SolveApp) -> u64 {
    SCENE_PLAN.with_borrow(|plan| plan.as_ref().filter(|p| p.document == app.session.document_id).map_or(0, |p| p.key))
}

/// The stock into the model scene: its faces toward the eye see-through over everything, and its
/// edges as lines ([`prepare`] says which stock).
pub(crate) fn add_to_scene(app: &SolveApp, sc: &mut crate::gpu::GpuScene) {
    SCENE_PLAN.with_borrow(|plan| {
        if let Some(p) = plan.as_ref().filter(|p| p.document == app.session.document_id) {
            scene_stock(sc, &p.stock, p.colour, EDGE_WIDTH * p.ppp);
        }
    });
}

/// A stock into a scene: its faces see-through ([`GpuScene::skin`](crate::gpu::GpuScene)) and its
/// edges `width` pixels wide.
pub(crate) fn scene_stock(sc: &mut crate::gpu::GpuScene, stock: &ShownStock, colour: Color32, width: f32) {
    let point = |k: u32| v(stock.positions.get(k as usize).copied().unwrap_or_default());
    let red = Tokens::get().error;
    for (i, (tri, normals)) in stock.triangles.iter().zip(stock.normals.iter()).enumerate() {
        let face = sc.color(face_color(stock, i, colour, red));
        for (p, n) in tri.map(point).into_iter().zip(normals) {
            sc.skin_tri(p.to_f32(), *n, face);
        }
    }
    let edge = sc.color(crate::viewport::c4(colour));
    for [a, b] in stock.edges.iter() {
        sc.line(v(*a).to_f32(), v(*b).to_f32(), edge, width, true);
    }
}

/// Draws the stock where there is no graphics card to ([`add_to_scene`]), as in tests.
pub(crate) fn paint(app: &SolveApp, painter: &egui::Painter, proj: &Proj) {
    if app.viewport.gpu.is_some() {
        return;
    }
    let Some(stock) = still(app, painter.ctx()) else { return };
    paint_stock(painter, proj, &stock, crate::prefs::cam_stock_colour(&app.preferences));
}

/// Draws a stock see-through in `colour`, its faces shaded by how squarely they face the eye,
/// back to front, and its edges as lines.
pub(crate) fn paint_stock(painter: &egui::Painter, proj: &Proj, stock: &ShownStock, colour: egui::Color32) {
    let (_, eye) = proj.ray(proj.rect.center());
    if stock.triangles.len() <= MAX_DRAWN_TRIANGLES {
        let ctx = painter.ctx();
        let drawn = ctx.data_mut(|d| d.get_temp_mut_or_insert_with(drawn_id(), || Arc::new(Mutex::new(Drawn::default()))).clone());
        if let Ok(mut drawn) = drawn.lock() {
            let mesh = faces_mesh(&mut drawn, stock, proj, eye, colour);
            painter.add(egui::Shape::mesh(mesh));
        }
    }
    let edge = Stroke::new(EDGE_WIDTH, colour);
    for [a, b] in stock.edges.iter() {
        if let (Some(a), Some(b)) = (proj.to_screen(v(*a)), proj.to_screen(v(*b))) {
            painter.line_segment([a, b], edge);
        }
    }
}

#[cfg(test)]
#[path = "manufacture_stock_view_tests.rs"]
mod tests;
