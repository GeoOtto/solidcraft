//! Picking the stock or a fixture with the probe (George, 2026-12-23: "i need to be able to select
//! the stock box or fixture with the probe"). A probing operation measures on the part, the stock
//! or the fixtures; on the last two a click in the view goes to them ([`view`]), not to the part
//! behind them. The stock always covers the part, so the form asks which is meant first.
//!
//! The engine works out what a click meets, what each pick's face looks like now and why one can't
//! be probed (`manufacture_probe_picks`); nothing here measures the model.

use egui::Stroke;
use solidcraft_engine::cmd::manufacture_probe_picks::{ProbeOn, pick_outlines, probe_pick, stock_edges};
use solidcraft_engine::doc::manufacture::Manufacture;
use solidcraft_engine::doc::manufacture::model::{Probe, Setup, Stock, ZeroGeometry, ZeroPick};
use solidcraft_theme::Tokens;

use crate::SolveApp;
use crate::manufacture_operation_form::{OperationForm, PickInto, StrategyChoice, tip};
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
    /// What the last click did when it picked nothing.
    note: Option<String>,
    /// The row the pointer is on.
    hover: Option<usize>,
    seen: Seen,
}

/// The picks as the engine sees them now, and what that was read for.
#[derive(Clone, Debug, Default)]
struct Seen {
    key: String,
    faces: Vec<Result<Vec<Line>, String>>,
    stock: Vec<Line>,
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

    /// Chooses what is measured. Picks are kept, so going back finds them again.
    pub(crate) fn choose(&mut self, on: usize) {
        self.on = on.min(FIXTURE);
        self.note = None;
        if self.on != PART {
            let mut all = std::mem::take(&mut self.picks);
            all.append(&mut self.aside);
            (self.picks, self.aside) = all.into_iter().partition(|p| matches!(p, ZeroPick::Stock { .. }) == (self.on == STOCK));
        }
    }

    /// The stock with no side of it picked: all of it, for a type that needs none.
    pub(crate) fn whole_stock(&self) -> bool {
        self.on == STOCK && self.picks.is_empty()
    }

    /// What is still to be picked, if anything (`no_walls`: no part face is picked), for a type
    /// the whole stock does not answer.
    pub(crate) fn needs(&self, no_walls: bool) -> Option<&'static str> {
        match self.on {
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
}

/// The open operation form's setup and choice, when a click goes to the stock or a fixture.
fn open(app: &SolveApp) -> Option<(&OperationForm, &Setup)> {
    let Form::Operation(f) = app.manufacture.as_ref().filter(|w| w.is_on(&app.session.document_id))?.form.as_ref()? else { return None };
    let shown = f.strategy == StrategyChoice::Probe && f.kept_kind.is_none() && !f.probe_on.on_part();
    shown.then(|| app.session.doc.manufacture.setup(&f.setup).map(|s| (&**f, s))).flatten()
}

fn picks_mut(app: &mut SolveApp) -> Option<&mut ProbePicks> {
    match app.manufacture.as_mut()?.form.as_mut()? {
        Form::Operation(f) => Some(&mut f.probe_on),
        _ => None,
    }
}

/// Reads the picks' faces again when the picks, the design or the fixture folder changed.
fn refresh(app: &mut SolveApp) {
    let Some((f, setup)) = open(app) else { return };
    let o = &f.probe_on;
    let key =
        format!("{}|{}|{}|{}|{:?}|{:?}", app.session.document_id, app.session.revision, setup.id, o.on, app.session.cam_fixture_folder, o.picks);
    if o.seen.key == key {
        return;
    }
    let faces = pick_outlines(&app.session, setup, &o.picks);
    let stock = if o.on == STOCK { stock_edges(&app.session, setup) } else { Vec::new() };
    if let Some(o) = picks_mut(app) {
        o.seen = Seen { key, faces, stock };
    }
}

/// While a probing measures the stock or the fixtures: draws the stock's edges and the picked
/// faces, and takes `clicked`, a click that reached the view itself, as a pick on them.
pub(crate) fn view(app: &mut SolveApp, ui: &mut egui::Ui, painter: &egui::Painter, proj: &Proj, clicked: Option<egui::Pos2>) {
    if open(app).is_none() {
        return;
    }
    refresh(app);
    if let Some(p) = clicked.filter(|p| !crate::shell::covered(app, *p)) {
        click(app, proj, p);
        refresh(app);
        ui.ctx().request_repaint();
    }
    let Some((f, _)) = open(app) else { return };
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
    let whole = f.stock_alone();
    draw(&o.seen.stock, Stroke::new(if whole { 2.5 } else { 1.0 }, if whole { tk.sel_edge } else { tk.text_dim }));
    for (i, lines) in o.seen.faces.iter().enumerate() {
        if let Ok(lines) = lines {
            draw(lines, Stroke::new(if o.hover == Some(i) { 5.0 } else { 3.0 }, tk.sel_edge));
        }
    }
}

/// Takes a click at `p` in the view as a pick.
fn click(app: &mut SolveApp, proj: &Proj, p: egui::Pos2) {
    let Some((f, setup)) = open(app) else { return };
    // The tool's tilt or a height being picked is a click on the part, as ever.
    if f.pick_into != PickInto::Geometry {
        return;
    }
    let on = if f.probe_on.on == STOCK { ProbeOn::Stock } else { ProbeOn::Fixture };
    let (o, d) = proj.ray(p);
    let hit = probe_pick(&app.session, setup, on, [o.x, o.y, o.z], [d.x, d.y, d.z]);
    let Some(picks) = picks_mut(app) else { return };
    match hit {
        Ok(Some(pick)) => picks.toggle(pick),
        Ok(None) if on == ProbeOn::Stock => picks.note = Some(tr!("ui.cam_op_probe_missed_stock").to_string()),
        Ok(None) => picks.note = Some(tr!("ui.cam_op_probe_missed_fixture").to_string()),
        Err(why) => picks.note = Some(why),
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
            _ if matches!(setup.map(|s| &s.stock), Some(Stock::Body { .. })) => on_body("", tr!("ui.cam_op_probe_on_stock"), geometry),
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
    ui_kit::value_row(ui, tr!("ui.cam_op_geometry"), &what);
    let none = o.on == FIXTURE && setup.is_some_and(|s| s.workholding.is_empty() && s.fixture_bodies.is_empty());
    if none {
        ui_kit::status_line(ui, tr!("ui.cam_op_probe_no_fixture"), ui_kit::StatusTone::Warning);
    } else {
        let how = if o.on == STOCK { tr!("ui.cam_op_probe_stock_how") } else { tr!("ui.cam_op_probe_fixture_how") };
        ui_kit::status_line(ui, how, ui_kit::StatusTone::Dim);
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
        if let Some(Err(why)) = o.seen.faces.get(i).filter(|_| o.seen.faces.len() == o.picks.len()) {
            ui_kit::status_line(ui, why, ui_kit::StatusTone::Error);
        }
    }
    o.hover = hover;
    if let Some(i) = out {
        o.picks.remove(i);
        o.note = None;
    }
    if let Some(note) = &o.note {
        ui_kit::status_line(ui, note, ui_kit::StatusTone::Warning);
    }
    true
}

#[cfg(test)]
#[path = "manufacture_probe_pick_tests.rs"]
mod tests;
