//! A height picked on what holds the part (George, 2026-12-25: "I cant select the vise when
//! selecting heights"). A vise, jaw, riser, plate or clamp of the setup is drawn over the design,
//! so the view's selection never has it: while a height waits for its click, a click in the view
//! goes to the workholding too, and the nearer of that and the part under the pointer is taken.
//!
//! The engine works out what the click meets and how high that is (`manufacture_height_pick`). A
//! fixture's model may have to come from the shop drive, so it is read beside the window.

use std::sync::atomic::{AtomicBool, Ordering};

use cad_values::Vec3;
use solidcraft_engine::cmd::manufacture_height_pick::{HeightHit, ViewClick, begin_height_look};
use solidcraft_engine::doc::manufacture::model::Setup;
use solidcraft_engine::geom::Vec3Geom as _;

use crate::SolveApp;
use crate::manufacture_operation_form::{HeightPick, OperationForm, PartRead, PickInto, PickedHeight, put_height};
use crate::manufacture_window::Form;
use crate::viewport::Proj;

/// How far from an edge (screen points) a click still means it.
const BESIDE: f32 = 6.0;

/// The click a height waits on.
#[derive(Clone, Debug, Default)]
pub struct HeightClick {
    /// How many there were, so each is read by itself.
    number: u64,
    waits: Option<Waiting>,
    hit: PartRead<Result<Option<HeightHit>, String>>,
}

#[derive(Clone, Debug)]
struct Waiting {
    which: HeightPick,
    click: ViewClick,
    /// What the click selected of the design: how far along the ray, and its height or why none.
    part: Option<(f64, Result<PickedHeight, String>)>,
}

impl HeightClick {
    /// Whether a click is being read.
    pub(crate) fn reading(&self) -> bool {
        self.waits.is_some()
    }

    /// Takes `z`, the height of what the same click selected of the design at `point`, to weigh
    /// against the workholding; `false` when no click is being read.
    pub(crate) fn take_part(&mut self, point: Option<Vec3>, z: Result<PickedHeight, String>) -> bool {
        let Some(w) = &mut self.waits else { return false };
        let (o, d) = (Vec3::from(w.click.origin), Vec3::from(w.click.direction));
        let away = point.map_or(f64::INFINITY, |p| (p - o).dot(d) / d.len());
        w.part = Some((away, z));
        true
    }

    /// The click of `p`, for `which`.
    fn begin(&mut self, which: HeightPick, proj: &Proj, p: egui::Pos2) {
        let ray = |p| {
            let (o, d) = proj.ray(p);
            ([o.x, o.y, o.z], [d.x, d.y, d.z])
        };
        let (origin, direction) = ray(p);
        self.wait(which, ViewClick { origin, direction, beside: ray(p + egui::vec2(BESIDE, 0.0)) });
    }

    fn wait(&mut self, which: HeightPick, click: ViewClick) {
        self.number += 1;
        self.waits = Some(Waiting { which, click, part: None });
    }
}

/// The open form and its setup while a height waits for a click and there is workholding to click.
fn open(app: &SolveApp) -> Option<(&OperationForm, &Setup, HeightPick)> {
    let Form::Operation(f) = app.manufacture.as_ref().filter(|w| w.is_on(&app.session.document_id))?.form.as_ref()? else { return None };
    let PickInto::Height(which) = f.pick_into else { return None };
    let setup = app.session.doc.manufacture.setup(&f.setup).filter(|s| !s.workholding.is_empty())?;
    Some((f, setup, which))
}

fn form_mut(app: &mut SolveApp) -> Option<&mut OperationForm> {
    match app.manufacture.as_mut()?.form.as_mut()? {
        Form::Operation(f) => Some(f),
        _ => None,
    }
}

/// While a height waits for its click: takes `clicked`, a click that reached the view itself, and
/// puts in the height what it met once that is read.
pub(crate) fn view(app: &mut SolveApp, ctx: &egui::Context, proj: &Proj, clicked: Option<egui::Pos2>) {
    let Some((_, _, which)) = open(app) else {
        // Stopped, or the form went to something else.
        if let Some(f) = form_mut(app)
            && f.height_click.reading()
        {
            f.height_click = HeightClick { number: f.height_click.number, ..Default::default() };
        }
        return;
    };
    if let Some(p) = clicked.filter(|p| !crate::shell::covered(app, *p))
        && crate::manufacture_fixture_view::drawn()
        && let Some(f) = form_mut(app)
    {
        f.height_click.begin(which, proj, p);
        ctx.request_repaint();
        // What it selected of the design is taken as the form is drawn next.
        return;
    }
    answer(app, Some(ctx));
}

/// Reads the waiting click, on a worker thread with `ctx`, and puts its height in the form.
fn answer(app: &mut SolveApp, ctx: Option<&egui::Context>) {
    let Some((f, setup, which)) = open(app) else { return };
    let Some(w) = f.height_click.waits.clone() else { return };
    let key = (app.session.uid, f.height_click.number, setup.id.clone(), serde_json::Value::Null);
    let mut hit = f.height_click.hit.clone();
    hit.follow(ctx, key.clone(), || {
        let look = begin_height_look(&app.session, setup, f.plane().copied());
        let click = w.click;
        Some(move |stop: &AtomicBool| Some(look.and_then(|l| l.click(&click, &|| stop.load(Ordering::Relaxed)))))
    });
    let (settled, met) = (hit.settled(&key), hit.read.clone());
    let end = |h: &HeightHit| PickedHeight { z: if which == HeightPick::Bottom { h.z_min } else { h.z_max }, from: h.from.clone() };
    let z = match (met, w.part) {
        _ if !settled || w.which != which => None,
        (Some(Ok(Some(h))), Some((away, part))) if away <= h.away => Some(part.or(Ok(end(&h)))),
        (Some(Ok(Some(h))), _) => Some(Ok(end(&h))),
        (_, Some((_, part))) => Some(part),
        // Beside everything: still waiting for a click, as ever.
        (Some(Ok(None)), None) => None,
        (Some(Err(why)), None) => Some(Err(why)),
        (None, None) => Some(Err(tr!("ui.cam_op_probe_unread_fixture").to_string())),
    };
    let doc = std::sync::Arc::clone(&app.session.doc);
    let Some(f) = form_mut(app) else { return };
    f.height_click.hit = hit;
    if !settled {
        return;
    }
    f.height_click.waits = None;
    match z {
        Some(Ok(z)) => {
            f.pick_into = PickInto::Geometry;
            put_height(&doc, f, which, z);
        }
        // Still waiting, with why: the next click is another try.
        Some(Err(why)) => f.note = Some(why),
        None => {}
    }
}

#[cfg(test)]
#[path = "manufacture_height_pick_tests.rs"]
mod tests;
