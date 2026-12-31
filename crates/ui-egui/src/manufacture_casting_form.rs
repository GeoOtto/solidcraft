//! The Stock section's "Casting or weldment" (George, 2026-12-22): a copy of the part changed to
//! match the casting as he measures it. He clicks holes to fill them, or clicks a face or a bore
//! and types what it really measures; the list keeps every change, and the copy is the setup's
//! stock. The part itself never changes.
//!
//! The engine does the work (`cam.stock.copy_part`, `.fill_holes`, `.move_face`,
//! `.undo_change`), off the window's thread. While a tool here is on, the part is hidden and its
//! copy shown, so a click lands on the copy lying in the same place.

use std::cell::RefCell;

use serde_json::{Value, json};
use solidcraft_engine::Sel;
use solidcraft_engine::cmd::manufacture_casting::{casting_changes, feature_faces, feature_map, short_of_part};
use solidcraft_engine::cmd::manufacture_casting_feature::FeatureMap;
use solidcraft_engine::doc::expr::Kind;
use solidcraft_engine::kernel::query::Query;
use solidcraft_engine::kernel::{FaceSurface, face_surface};
use solidcraft_engine::schema::manufacture_casting::{CastingChange, ShortFace};
use solidcraft_kernel::api::record::Vec3;

use crate::SolveApp;
use crate::length_input;
use crate::manufacture_operation_form::format_geometry_ref;
use crate::manufacture_window::{Form, shop_error};
use crate::ui_kit;
use crate::ui_kit::BackingTooltipExt as _;
use crate::viewport::Hit;

/// What the next click in the view does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    /// Closes the hole, slot, pocket or notch clicked.
    Fill,
    /// Picks the face, hole or boss to move.
    Face,
    /// Picks what the face is measured from.
    From,
}

/// The face being moved and what is typed for it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Moving {
    pub face: String,
    /// `flat`, `hole`, `boss` or `other`.
    pub kind: String,
    /// What the face is measured from (a flat face).
    pub from: Option<String>,
    /// The size on the model now, mm, and the extra material for each mm more of it.
    pub model: Option<f64>,
    pub extra_per_size: f64,
    pub measured: String,
    pub extra: String,
}

/// The casting stock's fields.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CastingFields {
    /// The part's bodies, kept in step by the setup form.
    pub part: Vec<String>,
    /// The copies being changed; empty until the first change.
    pub copies: Vec<String>,
    pub tool: Option<Tool>,
    pub same_size: bool,
    /// Faces are picked one by one, for a feature that can't be told apart.
    pub by_hand: bool,
    /// The faces picked so far, by name and as the view lights them.
    pub picked: Vec<(String, Sel)>,
    pub moving: Option<Moving>,
    /// The face being moved, kept selected so it stays lit in the view.
    lit: Option<Sel>,
    pub changes: Vec<CastingChange>,
    /// Where the part stands out of the casting.
    pub short: Vec<ShortFace>,
    /// Whether a copy could not be held against the part.
    pub unchecked: bool,
    /// The design revision `changes` was read at.
    read_at: Option<u64>,
    pub notes: Vec<String>,
    pub error: Option<String>,
}

impl CastingFields {
    /// The fields of a setup whose stock is `bodies`, when they are copies changed here.
    pub fn of_stock(app: &SolveApp, bodies: &[String]) -> Option<Self> {
        let list = casting_changes(&app.session, bodies);
        (list.copies && (!list.changes.is_empty() || bodies.iter().all(|b| b.contains(" casting")))).then(|| CastingFields {
            copies: bodies.to_vec(),
            changes: list.changes,
            ..CastingFields::default()
        })
    }

    fn arm(&mut self, tool: Option<Tool>) {
        self.tool = tool;
        self.error = None;
        if !matches!(tool, Some(Tool::Face | Tool::From)) {
            self.moving = None;
        }
        if tool != Some(Tool::Fill) {
            self.picked.clear();
        }
    }

    /// Reads the size of the face being moved off the model and fills the boxes with it.
    fn measure(&mut self, app: &mut SolveApp, face: String, from: Option<String>) -> Result<(), String> {
        let mut p = json!({ "face": face });
        if let Some(from) = &from {
            p["from"] = json!(from);
        }
        let read = app.session.execute("cam.stock.face_size", &p).map_err(|e| e.to_string())?;
        let model = read["size"].as_f64();
        if from.is_some() && model.is_none() {
            return Err(tr!("ui.cam.casting_not_parallel").to_string());
        }
        let shown = |mm: f64| length_input::shown(&app.session.doc, mm);
        self.moving = Some(Moving {
            kind: read["kind"].as_str().unwrap_or("other").to_string(),
            from: read["from"].as_str().map(str::to_string),
            extra_per_size: read["extra_per_size"].as_f64().unwrap_or(1.0),
            measured: model.map(shown).unwrap_or_default(),
            extra: shown(0.0),
            model,
            face,
        });
        Ok(())
    }
}

/// What the finished work was.
#[derive(Clone, Debug, PartialEq)]
enum Doing {
    /// The part was copied; then the tool goes on.
    Copy,
    Change,
}

struct Running {
    /// The design it is for.
    document: String,
    doing: Doing,
    #[cfg(not(target_arch = "wasm32"))]
    worker: crate::starting::Worker<Result<solidcraft_engine::ComputedCommands, String>>,
}

#[derive(Default)]
struct State {
    running: Option<Running>,
    /// A change finished in place (no thread to run it on).
    done: Option<(Doing, Result<Value, String>)>,
    /// The bodies hidden while the copy is worked on, to show again after.
    hidden: Vec<String>,
    /// The copies shown while they are worked on, to hide again after.
    shown: Vec<String>,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::default();
}

fn busy() -> bool {
    STATE.with(|s| s.borrow().running.is_some())
}

/// Starts `command` off the window's thread; its answer is taken up by [`finish`].
fn start(app: &mut SolveApp, ctx: &egui::Context, command: &str, params: Value, doing: Doing) {
    if busy() {
        return;
    }
    let commands = vec![(command.to_string(), params)];
    #[cfg(not(target_arch = "wasm32"))]
    {
        let scratch = app.session.scratch();
        let asked = commands.clone();
        let work = move || scratch.compute_commands(&asked, None).map_err(|e| e.to_string());
        if let Ok(worker) = crate::starting::Worker::spawn("cam-casting", ctx.clone(), work) {
            let document = app.session.document_id.clone();
            STATE.with(|s| s.borrow_mut().running = Some(Running { document, doing, worker }));
            return;
        }
    }
    let answer = commands.into_iter().map(|(id, p)| app.run(&id, p)).last().unwrap_or(Ok(Value::Null));
    STATE.with(|s| s.borrow_mut().done = Some((doing, answer)));
    ctx.request_repaint();
}

/// The finished work's answer, once, already part of the design.
fn finish(app: &mut SolveApp) -> Option<(Doing, Result<Value, String>)> {
    if let Some(done) = STATE.with(|s| s.borrow_mut().done.take()) {
        return Some(done);
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        use crate::starting::Poll;
        let polled = STATE.with(|s| s.borrow().running.as_ref().map(|r| r.worker.poll()));
        let answer = match polled? {
            Poll::Running => return None,
            Poll::Done(answer) => answer,
            Poll::Failed => Err(tr!("ui.cam.casting_crashed").to_string()),
        };
        let running = STATE.with(|s| s.borrow_mut().running.take())?;
        // Work for a design that is no longer the open one is dropped.
        if running.document != app.session.document_id {
            return None;
        }
        let answer = answer.and_then(|prepared| {
            let mut last = Value::Null;
            for (id, reply) in app.session.accept_commands(prepared).map_err(|e| e.to_string())? {
                last = app.command_completed(&id, Ok(reply))?;
            }
            Ok(last)
        });
        Some((running.doing, answer))
    }
    #[cfg(target_arch = "wasm32")]
    None
}

/// Shows the copies and hides the part while a tool is on, and puts both back after, however the
/// form was closed. Every frame.
pub(crate) fn tick(app: &mut SolveApp) {
    let (was_hidden, was_shown) = STATE.with(|s| (s.borrow().hidden.clone(), s.borrow().shown.clone()));
    let (part, copies) = match app.manufacture.as_ref().filter(|w| w.is_on(&app.session.document_id)).and_then(|w| w.form.as_ref()) {
        Some(Form::Setup(f)) if f.stock.is_casting() && f.stock.casting.tool.is_some() && !f.stock.casting.copies.is_empty() => {
            (f.stock.casting.part.clone(), f.stock.casting.copies.clone())
        }
        _ => (Vec::new(), Vec::new()),
    };
    if copies == was_shown {
        return;
    }
    // A face left lit by a form that closed is let go.
    if copies.is_empty() && !app.session.selection.is_empty() {
        let _ = app.run("select.set", json!({ "items": [] }));
    }
    set_visible(app, &was_hidden, true);
    set_visible(app, &was_shown, false);
    let hidden: Vec<String> = part.into_iter().filter(|b| app.session.body_visible(b)).collect();
    set_visible(app, &hidden, false);
    set_visible(app, &copies, true);
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        s.hidden = hidden;
        s.shown = copies;
    });
}

fn set_visible(app: &mut SolveApp, bodies: &[String], visible: bool) {
    // A body gone since (its copy was undone, another design opened) has nothing to show or hide.
    let here = |b: &str| app.session.model.state().body(b).is_some();
    let bodies: Vec<&String> = bodies.iter().filter(|b| here(b) && app.session.body_visible(b) != visible).collect();
    if !bodies.is_empty() {
        let _ = app.run("browser.visibility", json!({ "items": bodies, "visible": visible }));
    }
}

/// The hole or boss whose rim was clicked: a click on a small hole mostly lands on its edge.
fn rim_of(app: &SolveApp, clicked: &Sel) -> Option<Sel> {
    let Sel::Edge { body, index, point } = clicked else { return None };
    let st = app.session.model.state();
    let b = &st.body(body)?.body;
    let topology = Query::of(b);
    if topology.edge_is_line(*index) {
        return None;
    }
    let round = |i: &usize| matches!(face_surface(b, *i), Some(FaceSurface::Cylinder { .. }));
    let face = topology.edge_faces(*index).into_iter().find(round)?;
    Some(Sel::Face { body: body.clone(), index: face, point: *point })
}

/// A click in the view while a tool here is on: taken by it, and the selection cleared so the
/// click does nothing else.
pub(crate) fn take_click(app: &mut SolveApp, ctx: &egui::Context, f: &mut CastingFields) {
    let Some(tool) = f.tool else { return };
    let mut clicked = app.session.selection.first().cloned();
    if let Some(round) = clicked.as_ref().and_then(|c| rim_of(app, c)) {
        clicked = Some(round);
    }
    let Some(Sel::Face { body, index, .. }) = clicked.clone() else { return };
    if clicked == f.lit {
        return;
    }
    let was_lit = f.lit.clone();
    clear_selection(app, f);
    if busy() || f.copies.is_empty() {
        return;
    }
    f.error = None;
    if !f.copies.contains(&body) {
        f.error = Some(tr!("ui.cam.casting_click_copy").to_string());
        return;
    }
    let face = {
        let st = app.session.model.state();
        let name = st.body(&body).and_then(|b| solidcraft_engine::doc::naming::face_names(b).get(index).cloned());
        name.map(|n| format_geometry_ref(&body, &n))
    };
    let Some(face) = face else { return };
    match tool {
        // A second click on a face lets go of it.
        Tool::Fill if f.by_hand => match f.picked.iter().position(|(name, _)| *name == face) {
            Some(i) => drop(f.picked.remove(i)),
            None => f.picked.extend(clicked.map(|c| (face, c))),
        },
        Tool::Fill => {
            let units = length_input::unit(&app.session.doc).to_string();
            start(app, ctx, "cam.stock.fill_holes", json!({ "faces": [face], "same_size": f.same_size, "units": units }), Doing::Change);
        }
        Tool::Face => {
            f.error = f.measure(app, face, None).err();
            if f.error.is_none() {
                f.lit = clicked;
            }
        }
        Tool::From => {
            f.lit = was_lit;
            if let Some(moving) = f.moving.as_ref().map(|m| m.face.clone()) {
                f.error = f.measure(app, moving, Some(face)).err();
            }
            if f.error.is_none() {
                f.tool = Some(Tool::Face);
            }
        }
    }
}

/// Takes out the faces picked one by one, together, and closes the gap.
fn remove_picked(app: &mut SolveApp, ctx: &egui::Context, f: &CastingFields) {
    let faces: Vec<&str> = f.picked.iter().map(|(name, _)| name.as_str()).collect();
    let units = length_input::unit(&app.session.doc).to_string();
    start(app, ctx, "cam.stock.fill_holes", json!({ "faces": faces, "just_these": true, "units": units }), Doing::Change);
}

/// How the faces of one copy join up, and the feature last pointed at on it.
struct Joined {
    body: String,
    map: Reading,
    pointed: Option<(usize, Vec<usize>)>,
}

/// A copy's [`FeatureMap`]: on a big casting it takes tenths of a second to read, so it is read off
/// the window's thread.
enum Reading {
    #[cfg(not(target_arch = "wasm32"))]
    Running(crate::starting::Worker<FeatureMap>),
    Read(FeatureMap),
    /// The copy is gone, or reading it failed: only the face under the pointer lights.
    None,
}

/// The copies as they were read, for one state of one design.
struct Maps {
    document: String,
    revision: u64,
    of: Vec<Joined>,
}

thread_local! {
    static MAPS: RefCell<Option<Maps>> = const { RefCell::new(None) };
}

/// Has the features of `copies` read, so they light under the pointer. Every frame the tool is on.
fn read_maps(app: &SolveApp, ctx: &egui::Context, copies: &[String]) {
    let (document, revision) = (app.session.document_id.to_string(), app.session.doc_revision());
    MAPS.with(|kept| {
        let mut kept = kept.borrow_mut();
        let same = |k: &Maps| k.document == document && k.revision == revision && k.of.iter().map(|j| &j.body).eq(copies);
        if !kept.as_ref().is_some_and(same) {
            let of = copies.iter().map(|b| Joined { body: b.clone(), map: start_reading(app, ctx, b), pointed: None }).collect();
            *kept = Some(Maps { document, revision, of });
        }
        #[cfg(not(target_arch = "wasm32"))]
        for j in kept.iter_mut().flat_map(|k| &mut k.of) {
            if let Reading::Running(worker) = &j.map {
                match worker.poll() {
                    crate::starting::Poll::Running => {}
                    crate::starting::Poll::Done(map) => j.map = Reading::Read(map),
                    crate::starting::Poll::Failed => j.map = Reading::None,
                }
            }
        }
    });
}

#[cfg_attr(target_arch = "wasm32", allow(unused_variables))]
fn start_reading(app: &SolveApp, ctx: &egui::Context, body: &str) -> Reading {
    #[cfg(not(target_arch = "wasm32"))]
    if let Some(read) = feature_map(&app.session, body)
        && let Ok(worker) = crate::starting::Worker::spawn("cam-casting-features", ctx.clone(), read)
    {
        return Reading::Running(worker);
    }
    feature_map(&app.session, body).map_or(Reading::None, |read| Reading::Read(read()))
}

/// The face of a copy under the pointer while "Remove a Feature" is on.
fn pointed_at(app: &SolveApp) -> Option<(&str, usize, Vec3)> {
    let Form::Setup(f) = app.manufacture.as_ref()?.form.as_ref()? else { return None };
    let casting = &f.stock.casting;
    if casting.tool != Some(Tool::Fill) || busy() {
        return None;
    }
    match app.viewport.hover.as_ref()? {
        Hit::Face { body, index, point, .. } if casting.copies.contains(body) => Some((body, *index, *point)),
        _ => None,
    }
}

/// The faces picked one by one so far, and whether they are picked that way.
fn by_hand(app: &SolveApp) -> Option<&[(String, Sel)]> {
    let Form::Setup(f) = app.manufacture.as_ref()?.form.as_ref()? else { return None };
    let casting = &f.stock.casting;
    (casting.tool == Some(Tool::Fill) && casting.by_hand).then_some(casting.picked.as_slice())
}

/// Does pointing at a face light its feature now, or are faces picked? Cheap: the view asks it
/// every frame.
pub(crate) fn lights(app: &SolveApp) -> bool {
    pointed_at(app).is_some() || by_hand(app).is_some_and(|p| !p.is_empty())
}

/// Every face of the hole, slot, pocket or notch under the pointer: what a click would close. With
/// faces picked one by one, those picked and the one under the pointer.
pub(crate) fn highlighted(app: &SolveApp) -> Vec<Sel> {
    if let Some(picked) = by_hand(app) {
        let under = pointed_at(app).map(|(body, index, point)| Sel::Face { body: body.to_string(), index, point });
        return picked.iter().map(|(_, sel)| sel.clone()).chain(under).collect();
    }
    let Some((body, face, point)) = pointed_at(app) else { return Vec::new() };
    let (document, revision) = (app.session.document_id.to_string(), app.session.doc_revision());
    let feature = MAPS.with(|kept| {
        let mut kept = kept.borrow_mut();
        let j = kept.as_mut().filter(|k| k.document == document && k.revision == revision)?.of.iter_mut().find(|j| j.body == body)?;
        let Reading::Read(map) = &j.map else { return None };
        if j.pointed.as_ref().is_none_or(|(f, _)| *f != face) {
            j.pointed = Some((face, feature_faces(&app.session, map, body, face)));
        }
        j.pointed.as_ref().map(|(_, faces)| faces.clone())
    });
    // Until the copy is read, the face itself.
    feature.unwrap_or_else(|| vec![face]).into_iter().map(|index| Sel::Face { body: body.to_string(), index, point }).collect()
}

/// Lights the face being moved, and nothing once there is none.
fn light(app: &mut SolveApp, f: &mut CastingFields) {
    if f.moving.is_none() && f.lit.is_some() {
        clear_selection(app, f);
    } else if f.lit.is_some() && app.session.selection.is_empty() {
        app.session.selection.extend(f.lit.clone());
    }
}

fn clear_selection(app: &mut SolveApp, f: &mut CastingFields) {
    f.lit = None;
    let _ = app.run("select.set", json!({ "items": [] }));
}

/// Keeps the typed size and the extra material saying the same thing: the one typed last leads.
/// `None` while the text does not read as a length.
pub(crate) fn link(app: &SolveApp, m: &mut Moving, size_typed: bool) -> Option<()> {
    let model = m.model?;
    let doc = &app.session.doc;
    let read = |t: &str| length_input::eval(doc, t, Kind::Length).ok();
    if size_typed {
        m.extra = length_input::shown(doc, (read(&m.measured)? - model) * m.extra_per_size);
    } else {
        m.measured = length_input::shown(doc, model + read(&m.extra)? / m.extra_per_size);
    }
    Some(())
}

/// The rows under "Casting or weldment".
pub(crate) fn show(app: &mut SolveApp, ui: &mut egui::Ui, f: &mut CastingFields) {
    let ctx = ui.ctx().clone();
    if let Some((doing, answer)) = finish(app) {
        match answer {
            Ok(v) if doing == Doing::Copy => {
                f.copies = v["bodies"].as_array().into_iter().flatten().filter_map(|b| b.as_str().map(str::to_string)).collect();
            }
            Ok(v) => {
                f.notes = v["notes"].as_array().into_iter().flatten().filter_map(|n| n.as_str().map(str::to_string)).collect();
                for later in v["failing"].as_array().into_iter().flatten().filter_map(Value::as_str) {
                    f.notes.push(tr!("ui.cam.casting_failing", change = later).to_string());
                }
                f.moving = None;
            }
            Err(e) => {
                f.error = Some(shop_error(&e).to_string());
                if doing == Doing::Copy {
                    f.tool = None;
                }
            }
        }
    }
    refresh(app, f);
    take_click(app, &ctx, f);
    light(app, f);

    ui_kit::text(ui, tr!("ui.cam.casting_note"), ui_kit::Text::Note("cam_casting_note"));
    ui.horizontal_wrapped(|ui| {
        for (tool, icon, label, tip) in [
            (Tool::Fill, "delete_face", tr!("ui.cam.casting_fill"), tr!("ui.cam.casting_fill_tip")),
            (Tool::Face, "offset_face", tr!("ui.cam.casting_move"), tr!("ui.cam.casting_move_tip")),
        ] {
            let on = f.tool == Some(tool) || (tool == Tool::Face && f.tool == Some(Tool::From));
            let button = ui_kit::icon_label_action(ui, label, Some(icon), !f.part.is_empty() || !f.copies.is_empty(), on);
            crate::scenario::publish_target(if tool == Tool::Fill { "cam:casting:fill" } else { "cam:casting:move" }, button.rect);
            if button.backing_on_hover_text(tip).clicked() {
                f.arm(if on { None } else { Some(tool) });
                // The first tool pressed copies the part.
                if f.tool.is_some() && f.copies.is_empty() {
                    start(app, &ctx, "cam.stock.copy_part", json!({ "bodies": f.part }), Doing::Copy);
                }
            }
        }
    });
    if busy() {
        ui.horizontal(|ui| {
            ui_kit::text(ui, tr!("ui.cam.casting_working"), ui_kit::Text::Note("cam_casting_working"));
        });
        ctx.request_repaint_after(std::time::Duration::from_millis(100));
    } else if f.tool == Some(Tool::Fill) {
        let click = if f.by_hand { tr!("ui.cam.casting_click_faces") } else { tr!("ui.cam.casting_click_hole") };
        ui_kit::text(ui, click, ui_kit::Text::Note("cam_casting_click"));
    } else if f.tool == Some(Tool::Face) && f.moving.is_none() {
        ui_kit::text(ui, tr!("ui.cam.casting_click_face"), ui_kit::Text::Note("cam_casting_click"));
    } else if f.tool == Some(Tool::From) {
        ui_kit::text(ui, tr!("ui.cam.casting_click_from"), ui_kit::Text::Note("cam_casting_click"));
    }
    if f.tool == Some(Tool::Fill) {
        if !f.by_hand && !busy() {
            read_maps(app, &ctx, &f.copies);
        }
        if !f.by_hand {
            ui_kit::checkbox(ui, tr!("ui.cam.casting_same_size"), &mut f.same_size).backing_on_hover_text(tr!("ui.cam.casting_same_size_tip"));
        }
        if ui_kit::checkbox(ui, tr!("ui.cam.casting_by_hand"), &mut f.by_hand).backing_on_hover_text(tr!("ui.cam.casting_by_hand_tip")).changed() {
            f.picked.clear();
        }
        if f.by_hand {
            let ready = !f.picked.is_empty() && !busy();
            let count = f.picked.len().to_string();
            let button = ui_kit::icon_label_action(ui, &tr!("ui.cam.casting_remove_picked", count = &count), Some("delete_face"), ready, true);
            crate::scenario::publish_target("cam:casting:remove_picked", button.rect);
            if button.backing_on_hover_text(tr!("ui.cam.casting_remove_picked_tip")).clicked() {
                remove_picked(app, &ctx, f);
            }
        }
    }
    if f.moving.is_some() {
        move_rows(app, ui, &ctx, f);
    }
    if let Some(e) = &f.error {
        ui_kit::text(ui, e, ui_kit::Text::Error("cam_casting_error"));
    }
    for (i, note) in f.notes.iter().enumerate() {
        ui_kit::text(ui, note, ui_kit::Text::Note(&format!("cam_casting_after_{i}")));
    }
    short_rows(app, ui, f);
    change_rows(app, ui, &ctx, f);
}

/// Where the casting measures short of the finished part, in orange: nothing to machine there.
fn short_rows(app: &SolveApp, ui: &mut egui::Ui, f: &CastingFields) {
    if f.unchecked {
        let t = solidcraft_theme::Tokens::get();
        let line = tr!("ui.cam.casting_short_unchecked").to_string();
        ui.add(egui::Label::new(egui::RichText::new(line).size(t.font_small).color(t.warning)).wrap());
    }
    let doc = &app.session.doc;
    let mut said: Vec<String> = Vec::new();
    for s in &f.short {
        let by = length_input::shown(doc, s.by);
        let size = s.diameter.map(|d| length_input::shown(doc, d)).unwrap_or_default();
        let line = match (s.kind.as_str(), &s.side) {
            ("hole", _) => tr!("ui.cam.casting_short_hole", by = &by, size = &size),
            ("boss", _) => tr!("ui.cam.casting_short_boss", by = &by, size = &size),
            (_, Some(side)) => tr!("ui.cam.casting_short_flat", by = &by, side = side),
            _ => tr!("ui.cam.casting_short_slanted", by = &by),
        }
        .to_string();
        // A bore's two halves are one hole.
        if !said.contains(&line) {
            let t = solidcraft_theme::Tokens::get();
            ui.add(egui::Label::new(egui::RichText::new(&line).size(t.font_small).color(t.warning)).wrap())
                .backing_on_hover_text(tr!("ui.cam.casting_short_tip"));
            said.push(line);
        }
    }
}

/// Reads the list again when the design changed (a change made, or undone with Ctrl+Z).
fn refresh(app: &SolveApp, f: &mut CastingFields) {
    let now = app.session.doc_revision();
    if f.read_at == Some(now) || f.copies.is_empty() {
        return;
    }
    f.read_at = Some(now);
    let st = app.session.model.state();
    f.copies.retain(|c| st.body(c).is_some());
    drop(st);
    f.changes = casting_changes(&app.session, &f.copies).changes;
    let (short, unchecked) = short_of_part(&app.session, &f.copies);
    (f.short, f.unchecked) = (short, !unchecked.is_empty());
    // A face picked before the change may be gone or somewhere else.
    f.picked.clear();
    if f.copies.is_empty() {
        f.arm(None);
    }
}

fn move_rows(app: &mut SolveApp, ui: &mut egui::Ui, ctx: &egui::Context, f: &mut CastingFields) {
    let Some(mut m) = f.moving.take() else { return };
    let flat = m.kind == "flat";
    let what = match m.kind.as_str() {
        "flat" => tr!("ui.cam.casting_flat"),
        "hole" => tr!("ui.cam.casting_hole"),
        "boss" => tr!("ui.cam.casting_boss"),
        _ => tr!("ui.cam.casting_other"),
    };
    let line = match m.model {
        Some(mm) => tr!("ui.cam.casting_model_size", what = what, size = &length_input::shown(&app.session.doc, mm)).to_string(),
        None => what.to_string(),
    };
    ui_kit::text(ui, &line, ui_kit::Text::Cell);
    if flat {
        ui.horizontal(|ui| {
            let on = f.tool == Some(Tool::From);
            if ui_kit::icon_label_action(ui, tr!("ui.cam.casting_from"), Some("measure"), true, on)
                .backing_on_hover_text(tr!("ui.cam.casting_from_tip"))
                .clicked()
            {
                f.tool = Some(if on { Tool::Face } else { Tool::From });
            }
        });
    }
    // Enter in either box moves the face; the other box follows as the size is typed.
    let mut entered = false;
    if m.model.is_some() {
        let (label, tip) = if flat {
            (tr!("ui.cam.casting_measured"), tr!("ui.cam.casting_measured_tip"))
        } else {
            (tr!("ui.cam.casting_measured_diameter"), tr!("ui.cam.casting_measured_diameter_tip"))
        };
        ui_kit::with_row_label_tooltip(ui, tip, |ui| {
            let was = m.measured.clone();
            entered |= ui_kit::expr_row(ui, label, &mut m.measured);
            if m.measured != was {
                link(app, &mut m, true);
            }
        });
    }
    ui_kit::with_row_label_tooltip(ui, tr!("ui.cam.casting_extra_tip"), |ui| {
        let was = m.extra.clone();
        entered |= ui_kit::expr_row(ui, tr!("ui.cam.casting_extra"), &mut m.extra);
        if m.extra != was {
            link(app, &mut m, false);
        }
    });
    let extra = length_input::eval(&app.session.doc, &m.extra, Kind::Length).ok().filter(|e| e.abs() > 1e-6);
    let button = ui_kit::icon_label_action(ui, tr!("ui.cam.casting_apply"), Some("offset_face"), extra.is_some() && !busy(), true);
    crate::scenario::publish_target("cam:casting:apply", button.rect);
    let pressed = button.backing_on_hover_text(tr!("ui.cam.casting_apply_tip")).clicked();
    if (pressed || (entered && !busy()))
        && let Some(extra) = extra
    {
        let units = length_input::unit(&app.session.doc).to_string();
        start(app, ctx, "cam.stock.move_face", json!({ "faces": [m.face], "extra": extra, "units": units }), Doing::Change);
    }
    f.moving = Some(m);
}

/// The changes made, each with its remove, and Start over.
fn change_rows(app: &mut SolveApp, ui: &mut egui::Ui, ctx: &egui::Context, f: &mut CastingFields) {
    if f.changes.is_empty() {
        return;
    }
    ui_kit::text(ui, tr!("ui.cam.casting_changes"), ui_kit::Text::Heading("cam_casting_changes"));
    let mut undo: Option<Vec<solidcraft_engine::doc::ids::ObjectId>> = None;
    for (i, c) in f.changes.iter().enumerate() {
        ui.push_id(("cam_casting_change", c.change), |ui| {
            ui.horizontal(|ui| {
                let button = ui.add_enabled_ui(!busy(), |ui| ui_kit::bin_button(ui, tr!("ui.cam.casting_remove_tip"))).inner;
                crate::scenario::publish_target(&format!("cam:casting:remove:{i}"), button.rect);
                if button.clicked() {
                    undo = Some(vec![c.change]);
                }
                ui_kit::text(ui, &format!("{}. {}", i + 1, c.name), ui_kit::Text::Cell);
            });
            if c.error.is_some() {
                ui_kit::text(ui, tr!("ui.cam.casting_broken"), ui_kit::Text::Error("cam_casting_broken"));
            }
        });
    }
    if ui_kit::icon_label_button(ui, tr!("ui.cam.casting_start_over"), "undo", !busy(), true)
        .backing_on_hover_text(tr!("ui.cam.casting_start_over_tip"))
        .clicked()
    {
        undo = Some(f.changes.iter().map(|c| c.change).collect());
    }
    if let Some(changes) = undo {
        f.notes.clear();
        start(app, ctx, "cam.stock.undo_change", json!({ "changes": changes }), Doing::Change);
    }
}

#[cfg(test)]
#[path = "manufacture_casting_form_tests.rs"]
mod tests;
