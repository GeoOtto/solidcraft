//! Picking the stock or a fixture with the probe (George, 2026-12-23: "i need to be able to select
//! the stock box or fixture with the probe"). A probing operation measures on the part, the stock
//! or the fixtures; on the last two a click in the view goes to them ([`view`]), not to the part
//! behind them. The stock always covers the part, so the form asks which is meant first.
//!
//! The engine works out what a click meets, what each pick's face looks like now and why one can't
//! be probed (`manufacture_probe_picks`); nothing here measures the model. A fixture's model may
//! have to come from the shop drive, so what needs one is read beside the window: the last answer
//! is drawn until the new one is there, and clicks on a fixture are taken in turn (Gus, 2026-12-24).

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};

use egui::Stroke;
use solidcraft_engine::cmd::manufacture_fixture_files::fixture_files_changed;
use solidcraft_engine::cmd::manufacture_probe_picks::{ProbeOn, ROUND_SIDE, begin_probe_look, probe_pick};
use solidcraft_engine::cmd::manufacture_toolpath::ProbeFaces;
use solidcraft_engine::cmd::manufacture_zero::by_typed_name;
use solidcraft_engine::doc::manufacture::Manufacture;
use solidcraft_engine::doc::manufacture::model::{Probe, Setup, Stock, ZeroGeometry, ZeroPick};
use solidcraft_theme::Tokens;

use crate::SolveApp;
use crate::manufacture_operation_form::{OperationForm, PartRead, PickInto, StrategyChoice, tip};
use crate::manufacture_window::Form;
use crate::ui_kit;
use crate::viewport::Proj;

/// The choices of "Measure on", in the row's order.
const PART: usize = 0;
const STOCK: usize = 1;
const FIXTURE: usize = 2;

type Line = Vec<[f64; 3]>;

/// A probing's choice of what to touch, and its picks on the stock and the fixtures.
#[derive(Clone, Debug, Default)]
pub struct ProbePicks {
    on: usize,
    picks: Vec<ZeroPick>,
    /// Picks on the stock while the fixtures are measured, and the other way round: kept, so going
    /// back finds them, but not measured.
    aside: Vec<ZeroPick>,
    /// The operation came with the stock ticked and part walls picked to say which of its sides:
    /// kept so until a side of the stock itself is picked.
    by_walls: bool,
    /// The picks changed and what they are is not read yet, which sets what is measured
    /// ([`OperationForm::measure_by`]).
    changed: bool,
    /// What the last click did when it picked nothing.
    note: Option<String>,
    /// The row the pointer is on.
    hover: Option<usize>,
    /// The last answer, and the read of the next.
    seen: Seen,
    seeing: PartRead<Seen>,
    /// Clicks on the fixtures not answered yet, first in front, each with its number.
    clicks: VecDeque<Click>,
    clicked: u64,
    hit: PartRead<Hit>,
    /// The stock's face under the pointer, as a click there would pick it.
    under: PartRead<Under>,
}

/// The stock's face the pointer is on, and its outline.
type Under = Option<(ZeroPick, Vec<Line>)>;

/// A click in the view, as the ray under the pointer in design coordinates.
#[derive(Clone, Debug)]
struct Click {
    number: u64,
    origin: [f64; 3],
    direction: [f64; 3],
}

/// What a click met: a face to touch, nothing, or why it can't be probed.
type Hit = Result<Option<ZeroPick>, String>;

/// The picks as the engine saw them, each with its face's outline or why it can't be probed.
#[derive(Clone, Debug, Default)]
struct Seen {
    faces: Vec<(ZeroPick, Result<Vec<Line>, String>)>,
    stock: Vec<Line>,
    /// The picks together, for the type that measures them.
    together: Option<ProbeFaces>,
}

impl Seen {
    /// What was seen of `pick`; `None` while it is still being read.
    fn face(&self, pick: &ZeroPick) -> Option<&Result<Vec<Line>, String>> {
        self.faces.iter().find(|(p, _)| p == pick).map(|(_, seen)| seen)
    }
}

impl ProbePicks {
    /// A saved probing's.
    pub(crate) fn read(p: &Probe) -> Self {
        let on = match p.picks.last() {
            Some(ZeroPick::Stock { .. }) => STOCK,
            Some(_) => FIXTURE,
            None if p.from_stock => STOCK,
            None => PART,
        };
        ProbePicks { on, picks: p.picks.clone(), by_walls: p.from_stock && p.picks.is_empty() && !p.target.is_empty(), ..Default::default() }
    }

    pub(crate) fn on_part(&self) -> bool {
        self.on == PART
    }

    /// Whether a saved probing says by walls of the part which sides of the stock it measures.
    pub(crate) fn by_part_walls(&self) -> bool {
        self.by_walls
    }

    /// What the picks are to a probe, once read.
    pub(crate) fn faces(&self) -> Option<&ProbeFaces> {
        let read = !self.picks.is_empty() && self.seen.faces.iter().map(|(p, _)| p).eq(&self.picks);
        self.seen.together.as_ref().filter(|_| read)
    }

    /// The picks that measure the top and the middle of `bar`, the stock as a typed box or round one, and
    /// whether they are what is picked. `None` with other sides of it picked, or on another stock.
    pub(crate) fn top_and_center(&self, bar: Option<&Stock>) -> Option<(Vec<ZeroPick>, bool)> {
        let face = |name: &str| ZeroPick::Stock { geometry: ZeroGeometry::Face { name: name.into() } };
        let mut all = vec![face("+z")];
        match bar? {
            Stock::Box { .. } => all.extend(["-x", "+x", "-y", "+y"].map(face)),
            Stock::Cylinder { .. } | Stock::Tube { .. } => all.push(ZeroPick::Stock { geometry: ZeroGeometry::Axis { name: ROUND_SIDE.into() } }),
            _ => return None,
        }
        let now = all.len() == self.picks.len() && all.iter().all(|p| self.picks.contains(p));
        (self.on == STOCK && !self.by_walls && (now || self.picks.is_empty() || self.picks == all[..1])).then_some((all, now))
    }

    /// Picks `picks` in place of those there.
    pub(crate) fn pick_all(&mut self, picks: Vec<ZeroPick>) {
        self.changed = !picks.is_empty();
        self.picks = picks;
        self.note = None;
    }

    /// Chooses what is measured. Picks are kept, so going back finds them again.
    pub(crate) fn choose(&mut self, on: usize) {
        self.on = on.min(FIXTURE);
        self.note = None;
        self.clicks.clear();
        if self.on != PART {
            let mut all = std::mem::take(&mut self.picks);
            all.append(&mut self.aside);
            (self.picks, self.aside) = all.into_iter().partition(|p| matches!(p, ZeroPick::Stock { .. }) == (self.on == STOCK));
            self.changed = !self.picks.is_empty();
        }
    }

    /// Sets what is measured by the picks once more, for another tool axis.
    pub(crate) fn read_again(&mut self) {
        self.changed = self.on != PART && !self.picks.is_empty();
    }

    /// The stock with no side of it picked: all of it, for a type that needs none.
    pub(crate) fn whole_stock(&self) -> bool {
        self.on == STOCK && self.picks.is_empty()
    }

    /// What is still to be picked, if anything (`no_walls`: no part face is picked), for a type
    /// the whole stock does not answer.
    pub(crate) fn needs(&self, no_walls: bool) -> Option<&'static str> {
        match self.on {
            // Not saved without the face that was clicked last, nor before it says what is measured.
            FIXTURE if !self.clicks.is_empty() || (self.changed && !self.picks.is_empty()) => Some(tr!("ui.cam_op_probe_reading_fixture")),
            STOCK if self.changed && !self.picks.is_empty() => Some(tr!("ui.cam_op_probe_reading_stock")),
            PART => no_walls.then(|| tr!("ui.cam_op_need_probe_target")),
            _ if !self.picks.is_empty() => None,
            STOCK => (!self.by_walls || no_walls).then(|| tr!("ui.cam_op_probe_need_stock")),
            _ => Some(tr!("ui.cam_op_probe_need_fixture")),
        }
    }

    /// What the operation saves of the part faces in `target` and of the picks here: only those
    /// that are measured.
    pub(crate) fn saved(&self, target: Vec<String>) -> (Vec<String>, Vec<ZeroPick>) {
        match self.on {
            PART => (target, Vec::new()),
            _ if !self.picks.is_empty() => (Vec::new(), self.picks.clone()),
            _ if self.by_walls => (target, Vec::new()),
            _ => Default::default(),
        }
    }

    /// Adds a clicked face, or takes it out when it is in already.
    fn toggle(&mut self, pick: ZeroPick) {
        self.note = None;
        match self.picks.iter().position(|p| *p == pick) {
            Some(i) => {
                self.picks.remove(i);
            }
            None => self.picks.push(pick),
        }
    }

    /// A click on the fixtures, answered in its turn ([`answer_clicks`]).
    fn wait_for(&mut self, origin: [f64; 3], direction: [f64; 3]) {
        self.note = None;
        self.clicked += 1;
        self.clicks.push_back(Click { number: self.clicked, origin, direction });
    }

    /// Takes what a click on `on` met.
    fn take(&mut self, on: ProbeOn, hit: Hit) {
        match hit {
            Ok(Some(pick)) => {
                self.toggle(pick);
                self.changed = true;
            }
            Ok(None) if on == ProbeOn::Stock => self.note = Some(tr!("ui.cam_op_probe_missed_stock").to_string()),
            Ok(None) => self.note = Some(tr!("ui.cam_op_probe_missed_fixture").to_string()),
            Err(why) => self.note = Some(why),
        }
    }
}

/// The open operation form's setup and choice, when a click goes to the stock or a fixture.
fn probe_form(app: &SolveApp) -> Option<(&OperationForm, &Setup)> {
    let Form::Operation(f) = app.manufacture.as_ref().filter(|w| w.is_on(&app.session.document_id))?.form.as_ref()? else { return None };
    let shown = f.strategy == StrategyChoice::Probe && f.kept_kind.is_none() && !f.probe_on.on_part();
    shown.then(|| app.session.doc.manufacture.setup(&f.setup).map(|s| (&**f, s))).flatten()
}

fn form_mut(app: &mut SolveApp) -> Option<&mut OperationForm> {
    match app.manufacture.as_mut()?.form.as_mut()? {
        Form::Operation(f) => Some(f),
        _ => None,
    }
}

fn picks_mut(app: &mut SolveApp) -> Option<&mut ProbePicks> {
    form_mut(app).map(|f| &mut f.probe_on)
}

/// Reads the picks' faces again when the picks, the design or a fixture's file changed, on a worker
/// thread with `ctx`. The last answer stays until the new one is there.
fn refresh(app: &mut SolveApp, ctx: Option<&egui::Context>) {
    let Some((f, setup)) = probe_form(app) else { return };
    let o = &f.probe_on;
    let s = &app.session;
    let by = serde_json::json!([o.on, s.cam_fixture_folder, fixture_files_changed(), o.picks, f.plane()]);
    // What was picked on a plain stock is known at once; a body, a casting's say, takes a while.
    let ctx = ctx.filter(|_| o.on != STOCK || !o.changed || matches!(setup.stock, Stock::Body { .. } | Stock::FromSetup { .. }));
    let key = (s.uid, s.revision, setup.id.clone(), by);
    let mut seeing = o.seeing.clone();
    if seeing.settled(&key) && !o.changed {
        return;
    }
    seeing.follow(ctx, key.clone(), || {
        let (picks, on_stock, plane) = (o.picks.clone(), o.on == STOCK, f.plane().copied());
        let look = begin_probe_look(s, setup, !on_stock && !picks.is_empty());
        Some(move |stop: &AtomicBool| {
            let (faces, together) = match &look {
                Ok(look) => look.seen(&picks, plane.as_ref(), &|| stop.load(Ordering::Relaxed)),
                Err(why) => (picks.iter().map(|_| Err(why.clone())).collect(), None),
            };
            let stock = look.ok().filter(|_| on_stock).map(|l| l.stock_edges()).unwrap_or_default();
            Some(Seen { faces: picks.into_iter().zip(faces).collect(), stock, together })
        })
    });
    let settled = seeing.settled(&key);
    let Some(form) = form_mut(app) else { return };
    let o = &mut form.probe_on;
    if let Some(seen) = &seeing.read {
        o.seen = seen.clone();
    }
    o.seeing = seeing;
    if settled && std::mem::take(&mut o.changed) {
        // A read that ended without an answer says nothing of the picks.
        if let Some(faces) = o.faces().cloned() {
            form.measure_by(&faces);
        }
    }
}

/// Answers the clicks waiting on the fixtures, one after the other, on a worker thread with `ctx`.
fn answer_clicks(app: &mut SolveApp, ctx: Option<&egui::Context>) {
    while let Some((f, setup)) = probe_form(app)
        && let Some(c) = f.probe_on.clicks.front().cloned()
    {
        // By its number alone: a click is about the design as it was when it was made.
        let key = (app.session.uid, c.number, setup.id.clone(), serde_json::Value::Null);
        let mut hit = f.probe_on.hit.clone();
        hit.follow(ctx, key.clone(), || {
            let look = begin_probe_look(&app.session, setup, true);
            Some(move |_: &AtomicBool| Some(look.and_then(|l| l.click(ProbeOn::Fixture, c.origin, c.direction))))
        });
        let (settled, met) = (hit.settled(&key), hit.read.clone());
        let Some(o) = picks_mut(app) else { return };
        o.hit = hit;
        if !settled {
            return;
        }
        o.clicks.pop_front();
        // A read that ended without an answer missed nothing.
        o.take(ProbeOn::Fixture, met.unwrap_or_else(|| Err(tr!("ui.cam_op_probe_unread_fixture").to_string())));
    }
}

/// Whether a click in the view picks a side of the stock: what is under the pointer in the design
/// is then neither lit nor picked.
pub(crate) fn picks_stock(app: &SolveApp) -> bool {
    probe_form(app).is_some_and(|(f, _)| f.probe_on.on == STOCK && f.pick_into == PickInto::Geometry)
}

/// Reads the stock's face under the pointer `at`, a body's on a worker thread with `ctx`.
fn point_at(app: &mut SolveApp, ctx: Option<&egui::Context>, proj: &Proj, at: Option<egui::Pos2>) {
    let on_stock = picks_stock(app);
    let Some((f, setup)) = probe_form(app) else { return };
    let mut under = f.probe_on.under.clone();
    match at.filter(|p| on_stock && !crate::shell::covered(app, *p)) {
        None => under.clear(),
        Some(p) => {
            let (o, d) = proj.ray(p);
            let (origin, direction) = ([o.x, o.y, o.z], [d.x, d.y, d.z]);
            let s = &app.session;
            let ctx = ctx.filter(|_| matches!(setup.stock, Stock::Body { .. } | Stock::FromSetup { .. }));
            let key = (s.uid, s.revision, setup.id.clone(), serde_json::json!([origin, direction]));
            under.follow(ctx, key, || {
                let look = begin_probe_look(s, setup, false).ok()?;
                Some(move |stop: &AtomicBool| {
                    let pick = look.click(ProbeOn::Stock, origin, direction).ok().flatten()?;
                    let (outlines, _) = look.seen(std::slice::from_ref(&pick), None, &|| stop.load(Ordering::Relaxed));
                    let lines = outlines.into_iter().next()?.ok()?;
                    Some(Some((pick, lines)))
                })
            });
        }
    }
    if let Some(o) = picks_mut(app) {
        o.under = under;
    }
}

/// The outline round `points` on the screen, for a face of a plain stock, which is never hollow.
fn around(mut points: Vec<egui::Pos2>) -> Vec<egui::Pos2> {
    points.sort_by(|a, b| a.x.total_cmp(&b.x).then(a.y.total_cmp(&b.y)));
    points.dedup();
    let half = |points: &mut dyn Iterator<Item = egui::Pos2>| {
        let mut out: Vec<egui::Pos2> = Vec::new();
        for p in points {
            while let [.., a, b] = out[..]
                && (b - a).x * (p - a).y - (b - a).y * (p - a).x <= 0.0
            {
                out.pop();
            }
            out.push(p);
        }
        out.pop();
        out
    };
    let mut out = half(&mut points.iter().copied());
    out.extend(half(&mut points.iter().rev().copied()));
    out
}

/// While a probing measures the stock or the fixtures: draws the stock's edges, the picked faces
/// and the stock's face under the pointer (`over`), and takes `clicked`, a click that reached the
/// view itself, as a pick on them.
pub(crate) fn view(
    app: &mut SolveApp,
    ui: &mut egui::Ui,
    painter: &egui::Painter,
    proj: &Proj,
    clicked: Option<egui::Pos2>,
    over: Option<egui::Pos2>,
) {
    if probe_form(app).is_none() {
        return;
    }
    if let Some(p) = clicked.filter(|p| !crate::shell::covered(app, *p)) {
        click(app, proj, p);
        ui.ctx().request_repaint();
    }
    answer_clicks(app, Some(ui.ctx()));
    refresh(app, Some(ui.ctx()));
    point_at(app, Some(ui.ctx()), proj, over);
    let Some((f, setup)) = probe_form(app) else { return };
    let o = &f.probe_on;
    let tk = Tokens::get();
    let draw = |lines: &[Line], stroke: Stroke| {
        for l in lines {
            for w in l.windows(2) {
                if let [a, b] = w
                    && let (Some(a), Some(b)) = (proj.to_screen((*a).into()), proj.to_screen((*b).into()))
                {
                    painter.line_segment([a, b], stroke);
                }
            }
        }
    };
    // A side of a plain stock is filled in as well, the way a face of the part lights up.
    let plain = o.on == STOCK && !matches!(setup.stock, Stock::Body { .. } | Stock::FromSetup { .. });
    let fill = |lines: &[Line], strength: f32| {
        if plain {
            fill_side(painter, proj, lines, tk.sel_edge.gamma_multiply(strength));
        }
    };
    let whole = f.stock_alone();
    draw(&o.seen.stock, Stroke::new(if whole { 2.5 } else { 1.0 }, if whole { tk.sel_edge } else { tk.text_dim }));
    for (i, pick) in o.picks.iter().enumerate() {
        if let Some(Ok(lines)) = o.seen.face(pick) {
            fill(lines, 0.3);
            draw(lines, Stroke::new(if o.hover == Some(i) { 5.0 } else { 3.0 }, tk.sel_edge));
        }
    }
    // One picked already is lit as it is: the click takes it out.
    if let Some(Some((_, lines))) = o.under.read.as_ref().filter(|u| u.as_ref().is_some_and(|(p, _)| !o.picks.contains(p))) {
        fill(lines, 0.15);
        draw(lines, Stroke::new(2.0, tk.sel_edge));
    }
}

/// Fills in the side of a stock that `lines` go round.
fn fill_side(painter: &egui::Painter, proj: &Proj, lines: &[Line], color: egui::Color32) {
    let shown = around(lines.iter().flatten().filter_map(|p| proj.to_screen((*p).into())).collect());
    if shown.len() > 2 {
        painter.add(egui::Shape::convex_polygon(shown, color, Stroke::NONE));
    }
}

/// Takes a click at `p` in the view as a pick.
fn click(app: &mut SolveApp, proj: &Proj, p: egui::Pos2) {
    let Some((f, setup)) = probe_form(app) else { return };
    // The tool's tilt or a height being picked is a click on the part, as ever.
    if f.pick_into != PickInto::Geometry {
        return;
    }
    let (o, d) = proj.ray(p);
    let (origin, direction) = ([o.x, o.y, o.z], [d.x, d.y, d.z]);
    // The stock is in the design: nothing to wait for.
    let hit = (f.probe_on.on == STOCK).then(|| probe_pick(&app.session, setup, ProbeOn::Stock, origin, direction));
    let Some(picks) = picks_mut(app) else { return };
    match hit {
        Some(hit) => picks.take(ProbeOn::Stock, hit),
        None => picks.wait_for(origin, direction),
    }
}

/// A pick in shop words.
fn words(pick: &ZeroPick, setup: Option<&Setup>) -> String {
    let round = |g: &ZeroGeometry| matches!(g, ZeroGeometry::Axis { .. });
    let on_body = |fixture: &str, body: &str, g: &ZeroGeometry| {
        let what = if round(g) { tr!("ui.cam_op_probe_round_face") } else { tr!("ui.cam_op_probe_flat_face") };
        if fixture == body || fixture.is_empty() { format!("{body}, {what}") } else { format!("{fixture}, {body}, {what}") }
    };
    match pick {
        ZeroPick::Stock { geometry } => match geometry {
            ZeroGeometry::Axis { name } if name == "hole" => tr!("ui.cam_op_probe_stock_hole").to_string(),
            ZeroGeometry::Axis { .. } => tr!("ui.cam_op_probe_stock_round").to_string(),
            // A side of a typed stock keeps its own words where that was changed in Design since.
            _ if setup.is_some_and(|s| matches!(s.stock, Stock::Body { .. }) && !by_typed_name(geometry, s.typed_stock())) => {
                on_body("", tr!("ui.cam_op_probe_on_stock"), geometry)
            }
            _ => serde_json::to_value(pick).map(|v| crate::manufacture_setup::zero_pick_words(&v, &[])).unwrap_or_default(),
        },
        ZeroPick::Fixture { fixture, body, geometry } => {
            let name = setup.and_then(|s| s.workholding.iter().find(|u| u.use_id() == fixture)).map_or(fixture.as_str(), |u| u.def.name.as_str());
            on_body(name, body, geometry)
        }
        ZeroPick::DesignFixture { body, geometry } => on_body("", body, geometry),
        _ => String::new(),
    }
}

/// The form's rows: what the probe measures on, and on the stock or a fixture what is picked
/// there. `true` when those take the place of the part's picks.
pub(crate) fn rows(ui: &mut egui::Ui, p: &Manufacture, form: &mut OperationForm) -> bool {
    let on = [tr!("ui.cam_op_probe_on_part"), tr!("ui.cam_op_probe_on_stock"), tr!("ui.cam_op_probe_on_fixture")];
    let mut at = form.probe_on.on;
    tip(ui, tr!("ui.cam_op_tip_probe_on"), |ui| ui_kit::choice_row(ui, tr!("ui.cam_op_probe_on"), "cam_op_probe_on", &mut at, &on));
    if at != form.probe_on.on {
        form.probe_on.choose(at);
        // The part's faces, once back on them, say again what is measured.
        form.probe_kind_for.clear();
        if at == FIXTURE {
            crate::manufacture_fixture_view::unhide();
        }
        ui.ctx().request_repaint();
    }
    if form.probe_on.on_part() {
        return false;
    }
    let setup = p.setup(&form.setup);
    let (alone, walls) = (form.stock_alone(), form.geometry.len());
    let o = &mut form.probe_on;
    let what = if alone {
        tr!("ui.cam_op_probe_from_stock_whole").to_string()
    } else if o.picks.is_empty() && o.by_walls && walls > 0 {
        tr!("ui.cam_op_probe_by_walls").to_string()
    } else if o.picks.is_empty() {
        tr!("ui.cam_op_probe_none_picked").to_string()
    } else {
        tr!("ui.cam_op_faces_picked", count = &o.picks.len().to_string()).to_string()
    };
    let how = if o.on == STOCK { tr!("ui.cam_op_probe_stock_how") } else { tr!("ui.cam_op_probe_fixture_how") };
    tip(ui, how, |ui| ui_kit::value_row(ui, tr!("ui.cam_op_geometry"), &what));
    let none = o.on == FIXTURE && setup.is_some_and(|s| s.workholding.is_empty() && s.fixture_bodies.is_empty());
    if none {
        ui_kit::status_line(ui, tr!("ui.cam_op_probe_no_fixture"), ui_kit::StatusTone::Warning);
    }
    let (mut hover, mut out) = (None, None);
    for (i, pick) in o.picks.iter().enumerate() {
        let line = ui.scope(|ui| ui_kit::row(ui, &words(pick, setup), |ui| ui_kit::bin_button(ui, tr!("ui.cam_op_pick_remove"))));
        if line.inner.clicked() {
            out = Some(i);
        }
        if ui.rect_contains_pointer(line.response.rect) {
            hover = Some(i);
        }
        if let Some(Err(why)) = o.seen.face(pick) {
            ui_kit::status_line(ui, why, ui_kit::StatusTone::Error);
        }
    }
    o.hover = hover;
    if let Some(i) = out {
        o.picks.remove(i);
        o.changed = true;
        o.note = None;
    }
    if !o.clicks.is_empty() {
        ui_kit::status_line(ui, tr!("ui.cam_op_probe_reading_fixture"), ui_kit::StatusTone::Dim);
    } else if let Some(note) = &o.note {
        ui_kit::status_line(ui, note, ui_kit::StatusTone::Warning);
    }
    true
}

#[cfg(test)]
#[path = "manufacture_probe_pick_tests.rs"]
mod tests;
