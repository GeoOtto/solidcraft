//! The toolpath, setup and Manual NC forms open at once: one is worked in, and the others wait with
//! what is typed in them, each a line over the form that brings it up.

use solidcraft_engine::doc::Document;
use solidcraft_engine::doc::manufacture::model::{Operation, Setup};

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
    /// How often the form worked in was drawn, up to [`FILLED`].
    drawn: u8,
    /// What the form worked in was opened with.
    from: Option<From>,
}

/// After this many draws an opened form's boxes hold what it fills in by itself.
const FILLED: u8 = 2;

/// What a form was opened with: something else saved since is not to be put back unseen.
struct From {
    saved: Saved,
    /// What it would have saved then; `None` before its boxes were filled.
    sent: Option<String>,
}

/// What is saved of a form's toolpath, and its setup without its toolpaths and its name; of a setup's
/// form its setup alone.
#[derive(PartialEq)]
struct Saved(Option<Operation>, Option<Setup>);

struct Waiting {
    form: Form,
    /// Its place among the lines: the order the forms were opened in.
    opened: u64,
    /// When it was last worked in: the latest comes up as the one worked in closes.
    left: u64,
    from: Option<From>,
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
        Form::SaveTemplate(_)
        | Form::Fixtures(_)
        | Form::Machines(_)
        | Form::Program(_)
        | Form::Change(_)
        | Form::BringOver(_)
        | Form::DeleteVersion(_) => None,
    }
}

/// Whether `form` stays open as another one opens: not one just started with nothing in it, nor
/// one about something else than a setup or a toolpath.
fn waits(form: &Form) -> bool {
    use crate::manufacture_operation_layout::Choosing;
    match form {
        Form::Setup(_) | Form::Manual(_) => true,
        Form::Operation(f) => f.editing.is_some() || !(f.choosing == Choosing::First || f.nothing_picked()),
        Form::SaveTemplate(_)
        | Form::Fixtures(_)
        | Form::Machines(_)
        | Form::Program(_)
        | Form::Change(_)
        | Form::BringOver(_)
        | Form::DeleteVersion(_) => false,
    }
}

impl OpenForms {
    /// The ones that wait.
    pub(crate) fn forms(&self) -> impl Iterator<Item = &Form> {
        self.waiting.iter().map(|o| &o.form)
    }

    pub(crate) fn forms_mut(&mut self) -> impl Iterator<Item = &mut Form> {
        self.waiting.iter_mut().map(|o| &mut o.form)
    }

    pub(crate) fn any(&self) -> bool {
        !self.waiting.is_empty()
    }

    /// Which opened form is worked in: each one has a number of its own.
    pub(crate) fn opened(&self) -> u64 {
        self.opened
    }

    fn next(&mut self) -> u64 {
        self.count += 1;
        self.count
    }

    /// The machine `id` was just added for the setup whose Machine list asked: it is that setup's now.
    pub(crate) fn give_machine(&mut self, id: &str) {
        let asked = self.waiting.iter_mut().filter_map(|w| if let Form::Setup(f) = &mut w.form { Some(f) } else { None });
        if let Some(f) = asked.into_iter().find(|f| f.list.waits) {
            f.machine = Some(id.to_string());
        }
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
    (w.open_forms.brought, w.open_forms.drawn, w.open_forms.from) = (false, 0, None);
    w.form = Some(form);
}

/// A press for a new setup while one not saved yet is open: that one stays, or comes up where it
/// waits with nothing typed in it. False where a new one is to be opened.
pub(crate) fn new_setup_again(doc: &Document, w: &mut ManufactureWindow) -> bool {
    let new = |form: &Form| matches!(form, Form::Setup(f) if f.editing.is_none());
    if w.form.as_ref().is_some_and(new) {
        return true;
    }
    let untouched = |o: &Waiting| {
        let opened_with = o.from.as_ref().and_then(|from| from.sent.as_ref());
        new(&o.form) && opened_with.is_none_or(|opened| *opened == sent(doc, &o.form))
    };
    let Some(at) = w.open_forms.waiting.iter().position(untouched) else { return false };
    bring(w, at);
    true
}

/// The form worked in waits, where it does.
fn leave(w: &mut ManufactureWindow) {
    if let Some(form) = w.form.take().filter(waits) {
        let (opened, left) = (w.open_forms.opened, w.open_forms.next());
        let from = w.open_forms.from.take();
        w.open_forms.waiting.push(Waiting { form, opened, left, from });
    }
}

fn bring(w: &mut ManufactureWindow, at: usize) {
    if at >= w.open_forms.waiting.len() {
        return;
    }
    let up = w.open_forms.waiting.remove(at);
    leave(w);
    w.open_forms.opened = up.opened;
    (w.open_forms.brought, w.open_forms.drawn, w.open_forms.from) = (true, FILLED, up.from);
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

/// Before the form worked in is drawn. Brought up again, what was selected in the view for another
/// form is no pick for it, and what was saved of its toolpath or setup meanwhile is not put back by
/// it unseen: with nothing typed in it the form is read again, else it says so.
pub(crate) fn settle(app: &mut SolveApp, w: &mut ManufactureWindow) {
    let brought = std::mem::take(&mut w.open_forms.brought);
    if brought && !app.session.selection.is_empty() {
        let _ = app.run("select.set", serde_json::json!({"items": []}));
    }
    let Some(form) = &w.form else { return };
    let doc = &app.session.doc;
    if brought && let Some(from) = &mut w.open_forms.from {
        let now = saved(doc, form);
        if now != from.saved {
            let typed = from.sent.is_none() || from.sent != Some(sent(doc, form));
            // Its own values, or for a toolpath only those of its setup.
            let own = matches!(form, Form::Setup(_)) || now.0 != from.saved.0;
            from.saved = now;
            let again = if typed { None } else { again(app, form) };
            match again {
                Some(form) => {
                    w.form = Some(form);
                    (w.open_forms.drawn, w.open_forms.from) = (0, None);
                }
                None if own => w.error = Some(tr!("ui.cam_open_forms_changed").to_string()),
                None => w.error = Some(tr!("ui.cam_open_forms_setup_changed").to_string()),
            }
        }
    }
    let Some(form) = &w.form else { return };
    let doc = &app.session.doc;
    let from = w.open_forms.from.get_or_insert_with(|| From { saved: saved(doc, form), sent: None });
    if w.open_forms.drawn < FILLED {
        w.open_forms.drawn += 1;
    } else if from.sent.is_none() && !brought {
        from.sent = Some(sent(doc, form));
    }
}

fn saved(doc: &Document, form: &Form) -> Saved {
    let mfg = &doc.manufacture;
    let of_setup = |id: &str, named: bool| {
        let setup = mfg.setup(id)?;
        let name = if named { setup.name.clone() } else { String::new() };
        Some(Setup { operations: Vec::new(), name, ..setup.clone() })
    };
    let toolpath = |id: &Option<String>| {
        let (si, oi) = mfg.find_operation(id.as_deref()?)?;
        mfg.setups.get(si)?.operations.get(oi).cloned()
    };
    match form {
        Form::Setup(f) => Saved(None, f.editing.as_deref().and_then(|id| of_setup(id, true))),
        Form::Operation(f) => Saved(toolpath(&f.editing), of_setup(&f.setup, false)),
        Form::Manual(f) => Saved(toolpath(&f.editing), of_setup(&f.setup, false)),
        Form::SaveTemplate(_)
        | Form::Fixtures(_)
        | Form::Machines(_)
        | Form::Program(_)
        | Form::Change(_)
        | Form::BringOver(_)
        | Form::DeleteVersion(_) => Saved(None, None),
    }
}

/// What `form` would save as it stands, or why it can't.
fn sent(doc: &Document, form: &Form) -> String {
    match form {
        Form::Setup(f) => format!("{:?}", crate::manufacture_window::setup_params(doc, f)),
        Form::Operation(f) => format!("{:?}", f.command(doc)),
        Form::Manual(f) => format!("{:?}", f.save(doc)),
        Form::SaveTemplate(_)
        | Form::Fixtures(_)
        | Form::Machines(_)
        | Form::Program(_)
        | Form::Change(_)
        | Form::BringOver(_)
        | Form::DeleteVersion(_) => String::new(),
    }
}

/// `form` as it opens now; `None` for one of something not saved yet.
fn again(app: &mut SolveApp, form: &Form) -> Option<Form> {
    let program = crate::manufacture_window::program(app);
    match on(form)? {
        On::Setup(id) => crate::manufacture_window::edit_setup(app, &program, id),
        On::Toolpath(id) => crate::manufacture_window::edit_toolpath(app, &program, id),
    }
}

/// A form's line: its picture, its name, and the setup it is in.
fn line_of(app: &SolveApp, form: &Form) -> (&'static str, String, String) {
    let m = &app.session.doc.manufacture;
    let setup = |id: &str| m.setup(id).map(|s| crate::manufacture_versions::named(m, s)).unwrap_or_default();
    let or = |name: &str, other: &str| if name.trim().is_empty() { other.to_string() } else { name.trim().to_string() };
    match form {
        Form::Setup(f) => ("cam_setup", crate::manufacture_window::setup_name(app, f), String::new()),
        Form::Operation(f) => (crate::manufacture_operation_layout::picture(f.strategy), or(&f.name, f.strategy.label()), setup(&f.setup)),
        Form::Manual(f) => ("cam_manual_nc", tr!("cmd.cam.operation.manual_nc").to_string(), setup(&f.setup)),
        Form::SaveTemplate(f) => ("cam_setup", tr!("cmd.cam.setup.save_template").to_string(), setup(&f.setup)),
        Form::Fixtures(_) => ("cam_setup", tr!("ui.cam.fixlib_heading").to_string(), String::new()),
        Form::Machines(_) => ("cam_machine", tr!("ui.cam.machlib_heading").to_string(), String::new()),
        Form::Program(f) => ("cam_post", tr!("ui.cam.nc.title").to_string(), setup(&f.setup)),
        Form::Change(f) => ("cam_setup", f.title(), String::new()),
        Form::BringOver(f) => ("copy", tr!("cmd.cam.setup.bring_over").to_string(), f.setups.get(f.to).map(|id| setup(id)).unwrap_or_default()),
        Form::DeleteVersion(f) => ("delete", tr!("cmd.cam.setup.delete").to_string(), setup(&f.setup)),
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
    // An undo can have taken away what one was open on.
    w.open_forms.keep(&app.session.doc);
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
