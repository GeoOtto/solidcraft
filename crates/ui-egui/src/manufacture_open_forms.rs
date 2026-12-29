//! The toolpath, setup and Manual NC forms open at once: one is worked in, and the others wait with
//! what is typed in them, each a line over the form that brings it up.

use solidcraft_engine::doc::Document;

use crate::manufacture_window::{Form, ManufactureWindow, keep_form};
use crate::{SolveApp, manufacture_rows as rows, tr, ui_kit};

/// The most lines in sight at once; more scroll.
const MOST_SEEN: usize = 5;

/// The forms open beside the one worked in.
#[derive(Default)]
pub(crate) struct OpenForms {
    waiting: Vec<Waiting>,
    /// When the form worked in was opened, as [`Waiting::opened`].
    opened: u64,
    count: u64,
    /// The form worked in was brought up again, and not drawn since.
    brought: bool,
}

struct Waiting {
    form: Form,
    /// Its place among the lines: the order the forms were opened in.
    opened: u64,
    /// When it was last worked in: the latest comes up as the one worked in closes.
    left: u64,
}

/// What a form edits: a form is open on it only once.
#[derive(PartialEq)]
enum On<'a> {
    Setup(&'a str),
    Toolpath(&'a str),
}

fn on(form: &Form) -> Option<On<'_>> {
    match form {
        Form::Setup(f) => f.editing.as_deref().map(On::Setup),
        Form::Operation(f) => f.editing.as_deref().map(On::Toolpath),
        Form::Manual(f) => f.editing.as_deref().map(On::Toolpath),
        Form::SaveTemplate(_) | Form::Fixtures(_) | Form::Program(_) => None,
    }
}

/// Whether `form` stays open as another one opens: not one just started with nothing in it, nor
/// one about something else than a setup or a toolpath.
fn waits(form: &Form) -> bool {
    use crate::manufacture_operation_layout::Choosing;
    match form {
        Form::Setup(_) | Form::Manual(_) => true,
        Form::Operation(f) => f.editing.is_some() || !(f.choosing == Choosing::First || f.nothing_picked()),
        Form::SaveTemplate(_) | Form::Fixtures(_) | Form::Program(_) => false,
    }
}

impl OpenForms {
    pub(crate) fn any(&self) -> bool {
        !self.waiting.is_empty()
    }

    fn next(&mut self) -> u64 {
        self.count += 1;
        self.count
    }

    /// After a command: those whose setup or toolpath is gone are closed.
    pub(crate) fn keep(&mut self, doc: &Document) {
        let kept = std::mem::take(&mut self.waiting).into_iter();
        self.waiting = kept.filter_map(|w| Some(Waiting { form: keep_form(doc, w.form)?, ..w })).collect();
    }
}

/// Makes `form` the one worked in; the one that was waits, or is closed where it doesn't
/// ([`waits`]). One already open on the same thing is brought up as it was left instead.
pub(crate) fn open(w: &mut ManufactureWindow, form: Form) {
    let what = on(&form);
    if what.is_some() && w.form.as_ref().is_some_and(|f| on(f) == what) {
        return;
    }
    let same = w.open_forms.waiting.iter().position(|o| what.is_some() && on(&o.form) == what);
    if let Some(at) = same {
        return bring(w, at);
    }
    // A setup not saved yet and another new one, or a toolpath with nothing picked and another new
    // one of its type: started over.
    let over = match (&w.form, &form) {
        (Some(Form::Setup(a)), Form::Setup(b)) => a.editing.is_none() && b.editing.is_none(),
        (Some(Form::Operation(a)), Form::Operation(b)) => {
            a.editing.is_none() && b.editing.is_none() && a.strategy == b.strategy && a.geometry.is_empty()
        }
        _ => false,
    };
    if !over {
        leave(w);
    }
    w.open_forms.opened = w.open_forms.next();
    w.open_forms.brought = false;
    w.form = Some(form);
}

/// The form worked in waits, where it does.
fn leave(w: &mut ManufactureWindow) {
    if let Some(form) = w.form.take().filter(waits) {
        let (opened, left) = (w.open_forms.opened, w.open_forms.next());
        w.open_forms.waiting.push(Waiting { form, opened, left });
    }
}

fn bring(w: &mut ManufactureWindow, at: usize) {
    if at >= w.open_forms.waiting.len() {
        return;
    }
    let up = w.open_forms.waiting.remove(at);
    leave(w);
    w.open_forms.opened = up.opened;
    w.open_forms.brought = true;
    w.form = Some(up.form);
    w.error = None;
    w.scroll_to_top();
}

/// The form worked in closed: the one worked in before it comes up.
pub(crate) fn after_close(doc: &Document, w: &mut ManufactureWindow) {
    if w.form.is_some() || !w.open_forms.any() {
        return;
    }
    w.open_forms.keep(doc);
    let last = w.open_forms.waiting.iter().enumerate().max_by_key(|(_, o)| o.left).map(|(at, _)| at);
    if let Some(at) = last {
        bring(w, at);
    }
}

/// Before the form worked in is drawn: brought up again, what was selected in the view for another
/// form is no pick for it.
pub(crate) fn settle(app: &mut SolveApp, w: &mut ManufactureWindow) {
    if std::mem::take(&mut w.open_forms.brought) && !app.session.selection.is_empty() {
        let _ = app.run("select.set", serde_json::json!({"items": []}));
    }
}

/// A form's line: its picture, its name, and the setup it is in.
fn line_of(app: &SolveApp, form: &Form) -> (&'static str, String, String) {
    let setup = |id: &str| app.session.doc.manufacture.setup(id).map(|s| s.name.clone()).unwrap_or_default();
    let or = |name: &str, other: &str| if name.trim().is_empty() { other.to_string() } else { name.trim().to_string() };
    match form {
        Form::Setup(f) => ("cam_setup", crate::manufacture_window::setup_name(app, f), String::new()),
        Form::Operation(f) => (crate::manufacture_operation_layout::picture(f.strategy), or(&f.name, f.strategy.label()), setup(&f.setup)),
        Form::Manual(f) => ("cam_manual_nc", tr!("cmd.cam.operation.manual_nc").to_string(), setup(&f.setup)),
        Form::SaveTemplate(f) => ("cam_setup", tr!("cmd.cam.setup.save_template").to_string(), setup(&f.setup)),
        Form::Fixtures(_) => ("cam_setup", tr!("ui.cam.fixlib_heading").to_string(), String::new()),
        Form::Program(f) => ("cam_post", tr!("ui.cam.nc.title").to_string(), setup(&f.setup)),
    }
}

enum Press {
    Bring(usize),
    Close(usize),
    CloseThis,
}

/// The lines of the open forms, in the order they were opened, over the one worked in: a press on
/// one brings it up, its X closes it without saving. Nothing while only one is open.
pub(crate) fn lines(app: &mut SolveApp, ui: &mut egui::Ui, w: &mut ManufactureWindow) {
    if !w.open_forms.any() {
        return;
    }
    let Some(this) = &w.form else { return };
    let mut all: Vec<(u64, Option<usize>, &Form)> = w.open_forms.waiting.iter().enumerate().map(|(i, o)| (o.opened, Some(i), &o.form)).collect();
    all.push((w.open_forms.opened, None, this));
    all.sort_by_key(|(opened, ..)| *opened);
    let shown: Vec<_> = all.iter().map(|(opened, at, form)| (*opened, *at, line_of(app, form))).collect();
    let mut press = None;
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        let most = MOST_SEEN as f32 * rows::BAND;
        egui::ScrollArea::vertical().id_salt("cam_open_forms").max_height(most).auto_shrink([false, true]).show(ui, |ui| {
            for (place, (opened, at, (icon, name, setup))) in shown.iter().enumerate() {
                let key = format!("open_form:{opened}");
                let band = rows::Band {
                    key: &key,
                    title: name,
                    detail: setup,
                    picked: at.is_none(),
                    end: rows::end_room(),
                    tight: true,
                    ..Default::default()
                };
                let row = rows::band_with(ui, &band, Some(icon)).row;
                crate::scenario::publish_target(&format!("cam:open-form:{place}"), row.rect);
                let end = rows::end_button(row.rect);
                let close =
                    ui.push_id(("cam_open_form_close", opened), |ui| ui_kit::icon_button_at(ui, end, "close", tr!("ui.cam_open_forms_close"))).inner;
                crate::scenario::publish_target(&format!("cam:open-form-close:{place}"), end);
                if close.clicked() {
                    press = Some(at.map_or(Press::CloseThis, Press::Close));
                } else if let (true, Some(at)) = (row.clicked(), at) {
                    press = Some(Press::Bring(*at));
                }
                row.on_hover_text(if at.is_none() { tr!("ui.cam_open_forms_this") } else { tr!("ui.cam_open_forms_bring") });
            }
        });
    });
    ui.add_space(solidcraft_theme::Tokens::get().space_8);
    match press {
        Some(Press::Bring(at)) => bring(w, at),
        Some(Press::Close(at)) => {
            w.open_forms.waiting.remove(at);
        }
        Some(Press::CloseThis) => {
            (w.form, w.error) = (None, None);
        }
        None => return,
    }
    ui.ctx().request_repaint();
}

#[cfg(test)]
#[path = "manufacture_open_forms_tests.rs"]
mod tests;
