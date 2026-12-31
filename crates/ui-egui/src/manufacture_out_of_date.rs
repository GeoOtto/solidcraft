//! What says that a posted program is not what the design makes now, wherever you are: an orange
//! mark on its setup's row, folded or not, and on its own, and a dot on Post. What was changed is on
//! hover. The posted programs are looked at beside the window after each change to the design.

use std::sync::mpsc;

use egui::{Color32, Pos2, pos2, vec2};
use solidcraft_engine::cmd::manufacture_nc_program::{ProgramRow, ProgramState, Since, program_rows};
use solidcraft_engine::cmd::manufacture_posted_from::{LookDone, begin, take};
use solidcraft_theme::Tokens;

use crate::{SolveApp, tr, ui_kit};

/// The look at the posted programs going on.
#[derive(Default)]
pub(crate) struct Looks {
    going: Option<mpsc::Receiver<LookDone>>,
}

impl Looks {
    /// Once a frame: takes in the look that is done and starts the next when one is due.
    pub(crate) fn tick(&mut self, app: &SolveApp, ctx: &egui::Context) {
        match self.going.as_ref().map(mpsc::Receiver::try_recv) {
            Some(Ok(done)) => take(done),
            Some(Err(mpsc::TryRecvError::Empty)) => return,
            Some(Err(mpsc::TryRecvError::Disconnected)) | None => {}
        }
        self.going = None;
        // With no thread to give, each is looked at where it is asked for.
        if !app.session.cam_fixture_files_beside {
            return;
        }
        let Some(look) = begin(&app.session) else { return };
        let (tx, rx) = mpsc::channel();
        let wake = ctx.clone();
        let started = crate::worker::spawn("posted programs", move || {
            let _ = tx.send(look.run());
            wake.request_repaint();
        });
        if started.is_ok() {
            self.going = Some(rx);
        }
    }
}

/// The posted programs of `setup` that are out of date.
pub(crate) fn of_setup<'a>(app: &SolveApp, rows: &'a [ProgramRow], setup: &str) -> Vec<&'a ProgramRow> {
    let programs = &app.session.doc.manufacture.nc_programs;
    let counts = |r: &&ProgramRow| r.state == ProgramState::Changed && programs.iter().any(|p| p.id == r.id && p.setup == setup);
    rows.iter().filter(counts).collect()
}

/// What was changed since `row` was posted, a line each.
pub(crate) fn words(row: &ProgramRow) -> Vec<String> {
    row.since.iter().map(since).collect()
}

/// The programs `out` of setup `setup` with what was changed since each was posted, for its row's hover.
pub(crate) fn all_words(out: &[&ProgramRow], setup: &str) -> String {
    let one = |p: &&ProgramRow| {
        let head = format!("{}: {}", p.name.as_deref().unwrap_or(setup), tr!("ui.cam.nc.changed"));
        std::iter::once(head).chain(words(p)).collect::<Vec<_>>().join("\n")
    };
    out.iter().map(one).collect::<Vec<_>>().join("\n")
}

fn since(what: &Since) -> String {
    match what {
        Since::Toolpath(name) if name.is_empty() => tr!("ui.cam.since.toolpaths").to_string(),
        Since::Toolpath(name) => tr!("ui.cam.since.named", name = name).to_string(),
        Since::Toolpaths => tr!("ui.cam.since.toolpaths").to_string(),
        Since::Tool(number) => tr!("ui.cam.since.named", name = &format!("T{number}")).to_string(),
        Since::Machine => tr!("ui.cam.since.machine").to_string(),
        Since::Zero => tr!("ui.cam.since.zero").to_string(),
        Since::Stock => tr!("ui.cam.since.stock").to_string(),
        Since::Setup => tr!("ui.cam.since.setup").to_string(),
        Since::Fixture(name) if name.is_empty() => tr!("ui.cam.since.fixtures").to_string(),
        Since::Fixture(name) => tr!("ui.cam.since.fixture", name = name).to_string(),
        Since::Part => tr!("ui.cam.since.part").to_string(),
        Since::Sketch => tr!("ui.cam.since.sketch").to_string(),
        Since::Before(name) => tr!("ui.cam.since.before", name = name).to_string(),
        Since::Fix => tr!("ui.cam.since.fix").to_string(),
    }
}

/// The width the mark takes in a setup's row.
pub(crate) fn room() -> f32 {
    ui_kit::row_height() * 0.8
}

/// The mark: an arrow that goes round, `size` high.
pub(crate) fn mark(painter: &egui::Painter, at: Pos2, size: f32, ink: Color32) {
    let r = size / 2.0;
    let on = |deg: f32| at + egui::Vec2::angled(deg.to_radians()) * r;
    let stroke = egui::Stroke::new((size * 0.13).max(1.2), ink);
    painter.add(egui::Shape::line((0..=24).map(|k| on(40.0 + 290.0 * k as f32 / 24.0)).collect(), stroke));
    // Its head, at the end of the turn.
    let tip = pos2(at.x + r * 1.05, at.y - r * 0.05);
    painter.line_segment([tip, tip + vec2(0.0, -r * 0.85)], stroke);
    painter.line_segment([tip, tip + vec2(-r * 0.85, 0.0)], stroke);
}

/// The dot on Post while a posted program is out of date, and which setups' on hover.
pub(crate) fn on_post(app: &SolveApp, ui: &egui::Ui, post: egui::Response) -> egui::Response {
    let rows = program_rows(&app.session);
    let setups = app.session.doc.manufacture.setups.iter().filter(|s| !of_setup(app, &rows, &s.id).is_empty());
    let names: Vec<&str> = setups.map(|s| s.name.as_str()).collect();
    if names.is_empty() {
        return post;
    }
    let ink = Tokens::get().warning;
    let side = ui_kit::row_height();
    ui.painter().circle_filled(post.rect.right_top() + vec2(-side * 0.08, side * 0.08), side * 0.14, ink);
    crate::scenario::publish_target("cam:post:out-of-date", post.rect);
    let setups = names.join(", ");
    let said = if names.len() == 1 { tr!("ui.cam.since.one", setups = &setups) } else { tr!("ui.cam.since.many", setups = &setups) }.to_string();
    post.on_hover_ui(|ui| {
        ui.colored_label(ink, tr!("ui.cam.since.title"));
        ui.label(said);
    })
}
