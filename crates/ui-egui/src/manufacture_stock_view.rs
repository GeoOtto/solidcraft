//! The stock left after the operation picked in the Manufacture window, drawn see-through over
//! the model in the viewport's overlay pass (George, 2026-12-07: "is in process stock not working
//! still?"). The engine works the stock out (`manufacture_stock_view`) on a thread of its own
//! from a copy of the session; a new pick or an edit starts it again and stops the old run.
//! Display only: nothing here measures or decides geometry.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use egui::{Color32, Stroke};
use solidcraft_engine::cmd::manufacture_stock_view::{STOPPED, ShownStock, begin_stock_view};
use solidcraft_kernel::api::Vec3;
use solidcraft_theme::Tokens;
use solidcraft_viewport::vec::Vec3Ops;

use crate::SolveApp;
use crate::viewport::Proj;

/// Triangles drawn in one frame at most; past it the stock is drawn by its edges alone.
const MAX_DRAWN_TRIANGLES: usize = 150_000;

/// What the stock is for: the session, its design's revision and the operation.
type Key = (u64, u64, String);

/// What has been asked and what has come back.
#[derive(Default)]
struct State {
    /// The run in progress.
    running: Option<Running>,
    /// The last answer, and what it was for.
    done: Option<(Key, Result<Arc<ShownStock>, String>)>,
}

struct Running {
    key: Key,
    stop: Arc<AtomicBool>,
    #[cfg(not(target_arch = "wasm32"))]
    worker: crate::starting::Worker<Result<ShownStock, String>>,
}

type Shared = Arc<Mutex<State>>;

fn state_id() -> egui::Id {
    egui::Id::unique("manufacture_stock_view.state")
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
pub(crate) fn tick(app: &SolveApp, ctx: &egui::Context) {
    let shared = state(ctx);
    let Ok(mut st) = shared.lock() else { return };
    let wanted = crate::manufacture_toolpath_view::picked(ctx).filter(|_| shown(ctx)).map(|op| (app.session.uid, app.session.doc_revision(), op));
    let Some(key) = wanted else {
        if let Some(r) = st.running.take() {
            stop(&r);
        }
        return;
    };
    if st.done.as_ref().is_some_and(|(k, _)| *k == key) {
        return;
    }
    if st.running.as_ref().is_some_and(|r| r.key == key) {
        poll(&mut st);
        return;
    }
    if let Some(r) = st.running.take() {
        stop(&r);
    }
    let job = match begin_stock_view(&app.session, &key.2) {
        Ok(job) => job,
        Err(e) => {
            st.done = Some((key, Err(e)));
            return;
        }
    };
    let flag = Arc::new(AtomicBool::new(false));
    #[cfg(not(target_arch = "wasm32"))]
    {
        let f = flag.clone();
        match crate::starting::Worker::spawn("cam-stock-view", ctx.clone(), move || job.run(&f)) {
            Ok(worker) => st.running = Some(Running { key, stop: flag, worker }),
            Err(e) => st.done = Some((key, Err(e.to_string()))),
        }
    }
    // The browser has no threads: the stock is worked out in place.
    #[cfg(target_arch = "wasm32")]
    {
        let answer = job.run(&flag).map(Arc::new);
        st.done = Some((key, answer));
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn poll(st: &mut State) {
    use crate::starting::Poll;
    let Some(r) = st.running.as_ref() else { return };
    let answer = match r.worker.poll() {
        Poll::Running => return,
        Poll::Done(a) => a.map(Arc::new),
        Poll::Failed => Err("the stock could not be worked out".into()),
    };
    if let Some(r) = st.running.take() {
        // A stopped run's answer is for a pick that is gone: keep the last stock drawn instead.
        if !matches!(&answer, Err(e) if e == STOPPED) {
            st.done = Some((r.key, answer));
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
    let picked = crate::manufacture_toolpath_view::picked(ctx)?;
    if st.running.as_ref().is_some_and(|r| r.key.2 == picked) {
        return Some(tr!("ui.cam.stock_working").to_string());
    }
    match &st.done {
        Some((k, Ok(s))) if k.2 == picked && !s.notes.is_empty() => Some(s.notes.join("\n")),
        Some((k, Err(e))) if k.2 == picked => Some(tr!("ui.cam.stock_failed", why = e).to_string()),
        _ => None,
    }
}

/// The stock to draw: the last one worked out for the picked operation.
fn current(ctx: &egui::Context) -> Option<Arc<ShownStock>> {
    if !shown(ctx) {
        return None;
    }
    let picked = crate::manufacture_toolpath_view::picked(ctx)?;
    let shared = state(ctx);
    let st = shared.lock().ok()?;
    match &st.done {
        Some((k, Ok(s))) if k.2 == picked => Some(s.clone()),
        _ => None,
    }
}

fn v(a: [f64; 3]) -> Vec3 {
    Vec3::new(a[0], a[1], a[2])
}

/// Draws the stock see-through, its faces shaded by how squarely they face the eye, back to
/// front, and its creases as lines.
pub(crate) fn paint(app: &SolveApp, painter: &egui::Painter, proj: &Proj) {
    if app.manufacture.as_ref().is_none_or(|w| !w.is_on(&app.session.document_id)) {
        return;
    }
    let Some(stock) = current(painter.ctx()) else { return };
    let t = Tokens::get();
    let (_, eye) = proj.ray(proj.rect.center());
    if stock.triangles.len() <= MAX_DRAWN_TRIANGLES {
        let mut faces: Vec<(f64, [egui::Pos2; 3], f32)> = Vec::with_capacity(stock.triangles.len());
        for tri in stock.triangles.iter() {
            let [a, b, c] = tri.map(|k| stock.positions.get(k as usize).copied().unwrap_or_default());
            let (Some(pa), Some(pb), Some(pc)) = (proj.to_screen(v(a)), proj.to_screen(v(b)), proj.to_screen(v(c))) else { continue };
            let (u, w) = (v(b) - v(a), v(c) - v(a));
            let n = u.cross(w);
            let l = n.len();
            if l <= 0.0 {
                continue;
            }
            let facing = (n.dot(eye) / l).abs() as f32;
            let depth = ((v(a) + v(b) + v(c)) * (1.0 / 3.0)).dot(eye);
            faces.push((depth, [pa, pb, pc], facing));
        }
        faces.sort_by(|x, y| y.0.partial_cmp(&x.0).unwrap_or(std::cmp::Ordering::Equal));
        let mut mesh = egui::Mesh::default();
        for (_, pts, facing) in faces {
            let shade = 0.55 + 0.45 * facing;
            let c = t.accent;
            let colour = Color32::from_rgba_unmultiplied(
                (f32::from(c.r()) * shade) as u8,
                (f32::from(c.g()) * shade) as u8,
                (f32::from(c.b()) * shade) as u8,
                70,
            );
            let base = mesh.vertices.len() as u32;
            for p in pts {
                mesh.colored_vertex(p, colour);
            }
            mesh.add_triangle(base, base + 1, base + 2);
        }
        painter.add(egui::Shape::mesh(mesh));
    }
    let edge = Stroke::new(1.2, t.accent);
    for [a, b] in stock.edges.iter() {
        if let (Some(a), Some(b)) = (proj.to_screen(v(*a)), proj.to_screen(v(*b))) {
            painter.line_segment([a, b], edge);
        }
    }
}

#[cfg(test)]
#[path = "manufacture_stock_view_tests.rs"]
mod tests;
