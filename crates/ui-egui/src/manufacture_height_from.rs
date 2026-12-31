//! What each of a toolpath's heights is measured from (George, 2026-12-25: "i would like selection
//! options in the heights menus. like stock top model top stock bottom model bottom fixture top and
//! so on"): a list at the top, bottom, clearance and retract, and an offset from what was chosen.
//!
//! The height's own box goes on showing the height itself, so all that reads it still does: typed or
//! dragged, the offset follows it; the offset typed or the level moved, the height follows them.
//! What was chosen is saved with the toolpath, which measures it again before every generate.

use std::sync::atomic::{AtomicBool, Ordering};

use solidcraft_engine::cmd::manufacture_height_levels::{HeightLevelsNow, face_level};
use solidcraft_engine::cmd::manufacture_height_pick::begin_height_look;
use solidcraft_engine::doc::Document;
use solidcraft_engine::doc::expr::Kind as ValueKind;
use solidcraft_engine::doc::manufacture::model::{DrillTop, HeightFrom, HeightRef, HeightRefs, Passes};

use crate::manufacture_height_view::Height;
use crate::manufacture_operation_form::{OperationForm, tip};
use crate::{SolveApp, length_input, ui_kit};

/// A height this close (mm) to its level and offset is still at them: boxes show less.
const SAME: f64 = 1e-3;

/// How wide the list opens: a name and where it is, whatever the panel's width.
const LIST_WIDE: f32 = 190.0;

/// The heights in the order a toolpath saves them; the top first, as the others may be measured
/// from it.
const ORDER: [Height; 4] = [Height::Top, Height::Bottom, Height::Clearance, Height::Retract];

/// What one height is measured from.
#[derive(Clone, Debug, PartialEq)]
struct Measured {
    from: HeightFrom,
    /// The offset's box.
    offset: String,
    /// Where `from` is (mm), as last read; from the saved height until it is.
    level: Option<f64>,
    /// The offset and the level the height's box was last set by, and what it was set to.
    set_by: Option<(String, f64)>,
    set_to: String,
    /// The design a picked face's level was read in.
    read_in: Option<u64>,
    /// The picked face was not found there.
    lost: bool,
    /// The level as last found, and the cut's top then: a clearance or a retract that is lost since
    /// goes up as far as the top does.
    kept: Option<(f64, f64)>,
}

impl Default for Measured {
    fn default() -> Self {
        Self {
            from: HeightFrom::Absolute,
            offset: String::new(),
            level: None,
            set_by: None,
            set_to: String::new(),
            read_in: None,
            lost: false,
            kept: None,
        }
    }
}

impl Measured {
    /// A height saved at `z`, measured by `r`, of an operation whose top is `top`.
    fn saved(doc: &Document, r: &HeightRef, z: f64, top: f64) -> Self {
        if r.from == HeightFrom::Absolute {
            return Self::default();
        }
        let (offset, level) = (length_input::shown(doc, r.offset), z - r.offset);
        let set_by = Some((offset.clone(), level));
        let (set_to, kept) = (length_input::shown(doc, z), Some((level, top)));
        Self { from: r.from.clone(), offset, level: Some(level), set_by, set_to, read_in: None, lost: false, kept }
    }
}

/// What each height of a form is measured from, in [`ORDER`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct HeightsFrom([Measured; 4]);

impl HeightsFrom {
    fn of(&self, height: Height) -> &Measured {
        let [top, bottom, clearance, retract] = &self.0;
        match height {
            Height::Top => top,
            Height::Bottom => bottom,
            Height::Clearance => clearance,
            Height::Retract => retract,
        }
    }

    fn of_mut(&mut self, height: Height) -> &mut Measured {
        let [top, bottom, clearance, retract] = &mut self.0;
        match height {
            Height::Top => top,
            Height::Bottom => bottom,
            Height::Clearance => clearance,
            Height::Retract => retract,
        }
    }

    /// As `p` was saved.
    pub(crate) fn saved(doc: &Document, p: &Passes) -> Self {
        let Some(r) = p.height_refs.as_deref() else { return Self::default() };
        let one = |r: &HeightRef, z: f64| Measured::saved(doc, r, z, p.top);
        Self([one(&r.top, p.top), one(&r.bottom, p.bottom), one(&r.clearance, p.clearance_height), one(&r.retract, p.retract_height)])
    }

    /// As a drill's start `top` was saved.
    pub(crate) fn of_drill(doc: &Document, top: &DrillTop) -> Self {
        let mut all = Self::default();
        if let Some(r) = top.from.as_deref() {
            *all.of_mut(Height::Top) = Measured::saved(doc, r, top.z, top.z);
        }
        all
    }

    /// Whether `height` is measured from something, not typed or filled in.
    pub(crate) fn chosen(&self, height: Height) -> bool {
        self.of(height).from != HeightFrom::Absolute
    }

    /// The offset's box of `height`.
    pub(crate) fn offset_mut(&mut self, height: Height) -> &mut String {
        &mut self.of_mut(height).offset
    }

    /// The offset's box says another way what the height was set by.
    pub(crate) fn offset_is_set(&mut self, height: Height) {
        let m = self.of_mut(height);
        if let Some((offset, _)) = &mut m.set_by {
            offset.clone_from(&m.offset);
        }
    }

    /// `height` is a plain one again: typed, or filled in by the form.
    pub(crate) fn forget(&mut self, height: Height) {
        *self.of_mut(height) = Measured::default();
    }

    /// Whether a height waits for its level to be read.
    pub(crate) fn waits(&self) -> bool {
        self.0.iter().any(|m| m.from != HeightFrom::Absolute && m.set_by.is_none())
    }
}

/// The heights were set anew in another work plane: what they are measured from is read again there.
pub(crate) fn read_again(form: &mut OperationForm) {
    for height in ORDER {
        // A box changed from here on was typed.
        let set_to = height.text(form).to_string();
        let m = form.heights_from.of_mut(height);
        (m.level, m.set_by, m.read_in, m.kept, m.set_to) = (None, None, None, None, set_to);
    }
}

/// The height references saved with `now`, the top, bottom, clearance and retract in mm: what each
/// is measured from, or, with a mark, that the form filled it in (`follows`).
/// `None` when there is neither: plain heights.
pub(crate) fn refs(doc: &Document, form: &OperationForm, now: [f64; 4], follows: [bool; 4]) -> Option<Box<HeightRefs>> {
    let [top, bottom, clearance, retract] = follows;
    let one = |height: Height, now: f64, follows: bool| {
        let m = form.heights_from.of(height);
        let typed = HeightRef { from: HeightFrom::Absolute, offset: now, follows, lost_over_top: None };
        if m.from == HeightFrom::Absolute {
            return typed;
        }
        let offset = form.eval(doc, &m.offset, ValueKind::Length).ok();
        let offset = match m.level {
            // A height typed since moves the offset, not what it is measured from.
            Some(level) => offset.filter(|o| (level + o - now).abs() < SAME).unwrap_or(now - level),
            // Not read yet: the toolpath reads it when it is made.
            None => match offset.filter(|_| height.text(form) == m.set_to) {
                Some(offset) => offset,
                // Typed since: that number stands.
                None => return typed,
            },
        };
        HeightRef { from: m.from.clone(), offset, follows: false, lost_over_top: None }
    };
    let [t, b, c, r] = now;
    let made = HeightRefs {
        top: one(Height::Top, t, top),
        bottom: one(Height::Bottom, b, bottom),
        clearance: one(Height::Clearance, c, clearance),
        retract: one(Height::Retract, r, retract),
    };
    let plain = [&made.top, &made.bottom, &made.clearance, &made.retract].iter().all(|r| r.from == HeightFrom::Absolute && !r.follows);
    (!plain).then(|| Box::new(made))
}

/// Reads the picked faces' levels again when the design changed: a fixture's on a worker thread with
/// `ctx`, for its model may have to come from the shop drive.
pub(crate) fn read_faces(app: &SolveApp, ctx: Option<&egui::Context>, form: &mut OperationForm) {
    read_fixture_faces(app, ctx, form);
    let now = app.session.work_revision();
    for height in ORDER {
        let m = form.heights_from.of(height);
        let HeightFrom::Face { face } = &m.from else { continue };
        if m.read_in == Some(now) {
            continue;
        }
        // One that is gone keeps the last height, as the toolpath does; both say so.
        let level = face_level(&app.session, &form.setup, form.plane(), face);
        let m = form.heights_from.of_mut(height);
        (m.level, m.read_in, m.lost) = (level.or(m.level), Some(now), level.is_none());
    }
}

fn read_fixture_faces(app: &SolveApp, ctx: Option<&egui::Context>, form: &mut OperationForm) {
    let on_fixture = |h: Height| Some(&form.heights_from.of(h).from).filter(|f| matches!(f, HeightFrom::FixtureFace { .. })).cloned();
    let faces: Vec<HeightFrom> = ORDER.into_iter().filter_map(on_fixture).collect();
    if faces.is_empty() {
        return;
    }
    let of = serde_json::json!({"faces": faces, "plane": form.plane(), "folder": app.session.cam_fixture_folder});
    let key = (app.session.uid, app.session.work_revision(), form.setup.clone(), of);
    let mut read = std::mem::take(&mut form.fixture_faces);
    read.follow(ctx, key, || {
        let look = begin_height_look(&app.session, app.session.doc.manufacture.setup(&form.setup)?, form.plane().copied()).ok()?;
        Some(move |stop: &AtomicBool| {
            let level = |from: HeightFrom| look.level(&from, true, &|| stop.load(Ordering::Relaxed)).map(|z| (from, z));
            Some(faces.into_iter().filter_map(level).collect::<Vec<_>>())
        })
    });
    form.fixture_faces = read;
}

/// Every height measured from something goes with it; a height typed or dragged since sets its
/// offset. While someone is `typing`, a blank box stays blank.
pub(crate) fn settle(doc: &Document, form: &mut OperationForm, typing: bool) {
    let levels = form.clear.levels().copied();
    for height in ORDER {
        if !form.heights_from.chosen(height) {
            continue;
        }
        // The form fills it in no more.
        *height.filled_mut(form) = None;
        let from = form.heights_from.of(height).from.clone();
        let level = match &from {
            HeightFrom::Top => form.eval(doc, &form.top, ValueKind::Length).ok(),
            HeightFrom::FixtureFace { .. } => form.fixture_faces.read.as_ref().and_then(|all| all.iter().find(|(f, _)| *f == from)).map(|(_, z)| *z),
            HeightFrom::Face { .. } => {
                let m = form.heights_from.of(height);
                m.level.filter(|_| m.read_in.is_some() && !m.lost)
            }
            from => levels.and_then(|l| l.of(from)),
        };
        let text = height.text(form).to_string();
        let top = form.eval(doc, &form.top, ValueKind::Length).ok();
        let m = form.heights_from.of(height);
        let kept = level.zip(top).or(m.kept);
        let raised = match (height, kept, top) {
            (Height::Clearance | Height::Retract, Some((was, over)), Some(top)) => Some(was + (top - over).max(0.0)),
            _ => None,
        };
        let Some(level) = level.or(raised).or(m.level) else { continue };
        let mut m = Measured { level: Some(level), kept, ..m.clone() };
        let blank = text.trim().is_empty();
        if m.offset.trim().is_empty() && !typing {
            m.offset = length_input::shown(doc, 0.0);
        }
        let mut put = None;
        if text != m.set_to && !blank {
            if let Ok(z) = form.eval(doc, &text, ValueKind::Length) {
                m.offset = length_input::shown(doc, z - level);
                (m.set_by, m.set_to) = (Some((m.offset.clone(), level)), text);
            }
        } else if (m.set_by.as_ref() != Some(&(m.offset.clone(), level)) || blank && !typing)
            && let Ok(offset) = form.eval(doc, &m.offset, ValueKind::Length)
        {
            let shown = length_input::shown(doc, level + offset);
            (m.set_by, m.set_to) = (Some((m.offset.clone(), level)), shown.clone());
            put = Some(shown);
        }
        *form.heights_from.of_mut(height) = m;
        if let Some(shown) = put {
            *height.text_mut(form) = shown;
        }
    }
}

/// Whether what `height` is measured from was looked for and is not there, or can't be read: the
/// height stays where it last was, a clearance or a retract over a top that went up with it.
fn is_lost(form: &OperationForm, height: Height) -> bool {
    let m = form.heights_from.of(height);
    match &m.from {
        HeightFrom::Absolute | HeightFrom::Top => false,
        HeightFrom::Face { .. } => m.lost,
        from @ HeightFrom::FixtureFace { .. } => form.fixture_faces.ended() && !form.fixture_faces.read.iter().flatten().any(|(f, _)| f == from),
        from => form.clear.levels().is_some_and(|l| l.of(from).is_none()),
    }
}

/// How far (mm) over what it is measured from `height` starts: the clearance and the retract as far
/// as they start over what stands highest, for a rapid never goes at the thing itself.
fn starts_over(doc: &Document, form: &OperationForm, height: Height) -> f64 {
    let (clearance, retract) = form.above(doc);
    match height {
        Height::Clearance => clearance,
        Height::Retract => retract,
        Height::Top | Height::Bottom => 0.0,
    }
}

/// `height` was picked at `z` mm: measured from the flat face it was picked on, or a plain height.
/// The clearance and the retract stand over what was picked.
pub(crate) fn picked(doc: &Document, form: &mut OperationForm, height: Height, z: f64, from: Option<HeightFrom>) {
    let up = starts_over(doc, form, height);
    put_at(doc, form, height, (z, up), from);
}

/// `height` was dragged onto the level `from`, at `z` mm, and let go there: measured from it, and
/// right at it, where the hand put it.
pub(crate) fn let_go_on(doc: &Document, form: &mut OperationForm, height: Height, z: f64, from: HeightFrom) {
    put_at(doc, form, height, (z, 0.0), Some(from));
}

/// `height` at `up` mm over `z`, measured from `from` there, or a plain height.
fn put_at(doc: &Document, form: &mut OperationForm, height: Height, (z, up): (f64, f64), from: Option<HeightFrom>) {
    let shown = length_input::shown(doc, z + up);
    height.text_mut(form).clone_from(&shown);
    form.heights_from.forget(height);
    if let Some(from) = from {
        let offset = length_input::shown(doc, up);
        let set_by = Some((offset.clone(), z));
        let kept = form.eval(doc, &form.top, ValueKind::Length).ok().map(|top| (z, top));
        *form.heights_from.of_mut(height) = Measured { from, offset, level: Some(z), set_by, set_to: shown, read_in: None, lost: false, kept };
        *height.filled_mut(form) = None;
    }
}

/// One line of the list.
#[derive(Clone, Debug, PartialEq)]
enum Choice {
    /// The form fills it in.
    Automatic,
    /// Typed, from the setup's zero.
    Typed,
    From(HeightFrom),
}

impl Choice {
    fn name(&self) -> &'static str {
        match self {
            Choice::Automatic => tr!("ui.cam_op_from_automatic"),
            Choice::Typed | Choice::From(HeightFrom::Absolute) => tr!("ui.cam_op_from_typed"),
            Choice::From(HeightFrom::StockTop) => tr!("ui.cam_op_from_stock_top"),
            Choice::From(HeightFrom::ModelTop) => tr!("ui.cam_op_from_model_top"),
            Choice::From(HeightFrom::StockBottom) => tr!("ui.cam_op_from_stock_bottom"),
            Choice::From(HeightFrom::ModelBottom) => tr!("ui.cam_op_from_model_bottom"),
            Choice::From(HeightFrom::FixtureTop) => tr!("ui.cam_op_from_fixture_top"),
            Choice::From(HeightFrom::Top) => tr!("ui.cam_op_from_cut_top"),
            Choice::From(HeightFrom::Face { .. } | HeightFrom::FixtureFace { .. }) => tr!("ui.cam_op_from_face"),
        }
    }
}

/// What a level is called in the list.
pub(crate) fn level_name(from: &HeightFrom) -> &'static str {
    Choice::From(from.clone()).name()
}

/// What `height` is measured from now.
fn chosen_now(form: &OperationForm, height: Height) -> Choice {
    match &form.heights_from.of(height).from {
        HeightFrom::Absolute if height.is_filled(form) => Choice::Automatic,
        HeightFrom::Absolute => Choice::Typed,
        from => Choice::From(from.clone()),
    }
}

/// The list for `height`: what the setup has, and what it is measured from now.
fn choices(form: &OperationForm, height: Height) -> Vec<Choice> {
    let levels = form.clear.levels().copied().unwrap_or_else(HeightLevelsNow::default);
    let now = chosen_now(form, height);
    let named = [HeightFrom::StockTop, HeightFrom::ModelTop, HeightFrom::StockBottom, HeightFrom::ModelBottom, HeightFrom::FixtureTop];
    let mut out = vec![Choice::Automatic, Choice::Typed];
    out.extend(named.into_iter().filter(|f| levels.of(f).is_some()).map(Choice::From));
    if height != Height::Top {
        out.push(Choice::From(HeightFrom::Top));
    }
    if !out.contains(&now) {
        out.push(now);
    }
    out
}

/// Measures `height` from `choice`: at it, or for the clearance and the retract, as far over it as
/// they start over what stands highest.
fn choose(doc: &Document, form: &mut OperationForm, height: Height, choice: Choice) {
    let was = height.text(form).to_string();
    form.heights_from.forget(height);
    *height.filled_mut(form) = None;
    match choice {
        Choice::Typed | Choice::From(HeightFrom::Absolute) => height.text_mut(form).clone_from(&was),
        Choice::Automatic => {
            height.text_mut(form).clear();
            form.drive_defaults(doc);
            // Nothing to fill it from: never blank.
            if height.text(form).trim().is_empty() {
                *height.text_mut(form) = was;
            }
        }
        Choice::From(from) => {
            let up = starts_over(doc, form, height);
            // The top of the cut as the bottom is no depth at all: the one it has stays.
            let deep = |f: &OperationForm| Some(f.eval(doc, &was, ValueKind::Length).ok()? - f.eval(doc, &f.top, ValueKind::Length).ok()?);
            let offset = if height == Height::Bottom && from == HeightFrom::Top { deep(form).unwrap_or(up) } else { up };
            let set_to = height.text(form).to_string();
            *form.heights_from.of_mut(height) = Measured { from, offset: length_input::shown(doc, offset), set_to, ..Measured::default() };
            settle(doc, form, false);
        }
    }
}

/// What a height's box reads while nobody types in it, when it is measured from something: that, and
/// how far over or under it ("Stock top +0.1"). A height filled in or typed is its own number.
fn says(doc: &Document, form: &OperationForm, height: Height) -> Option<String> {
    if !form.heights_from.chosen(height) {
        return None;
    }
    let name = chosen_now(form, height).name();
    // In the design's own unit the number is enough, so more of it fits.
    let typed = form.heights_from.of(height).offset.trim();
    let alone = typed.strip_suffix(length_input::unit(doc)).map(str::trim_end).filter(|n| n.ends_with(|c: char| c.is_ascii_digit() || c == '.'));
    let offset = alone.unwrap_or(typed);
    let at_it = offset.is_empty() || form.eval(doc, offset, ValueKind::Length).is_ok_and(|v| v.abs() < SAME);
    let sign = if offset.starts_with(['-', '+']) { "" } else { "+" };
    Some(if at_it { name.to_string() } else { format!("{name} {sign}{offset}") })
}

/// What [`says`] reads as what the height is measured from and how far off it is, for a narrow box to
/// keep the second whole.
fn parted<'a>(says: &'a str, name: &str) -> (&'a str, &'a str) {
    says.strip_prefix(name).map_or((says, ""), |off| (&says[..name.len()], off.trim_start()))
}

/// A height's row: its box, and the list of what it is measured from behind the arrow in it, so all
/// of it is one line (George, 2026-12-26). Whether `mark`, the button to pick it on the model, was
/// pressed.
pub(crate) fn row(
    doc: &Document,
    ui: &mut egui::Ui,
    form: &mut OperationForm,
    height: Height,
    (label, help): (&str, &str),
    mark: Option<ui_kit::RowMark<'_>>,
) -> bool {
    let (name, offset_label) = match height {
        Height::Top => (tr!("ui.cam_op_top_from"), tr!("ui.cam_op_top_offset")),
        Height::Bottom => (tr!("ui.cam_op_bottom_from"), tr!("ui.cam_op_bottom_offset")),
        Height::Clearance => (tr!("ui.cam_op_clearance_from"), tr!("ui.cam_op_clearance_offset")),
        Height::Retract => (tr!("ui.cam_op_retract_from"), tr!("ui.cam_op_retract_offset")),
    };
    let levels = form.clear.levels().copied().unwrap_or_default();
    let top = form.eval(doc, &form.top, ValueKind::Length).ok();
    // Each with where it is now, so the list is read without trying them.
    let at = |c: &Choice| {
        let z = match c {
            Choice::From(HeightFrom::Top) => top,
            Choice::From(from) => levels.of(from),
            Choice::Automatic | Choice::Typed => None,
        };
        z.map(|z| length_input::shown(doc, z)).unwrap_or_default()
    };
    let now = chosen_now(form, height);
    let list: Vec<(Choice, String)> = choices(form, height).into_iter().map(|c| (c.clone(), at(&c))).collect();
    let says = says(doc, form, height);
    let help = match &says {
        Some(says) => format!("{help}\n\n{says} = {}\n{}", height.text(form), tr!("ui.cam_op_tip_height_typed_over", what = now.name())),
        None => help.to_string(),
    };
    // A height that may still go up once the vise is read shows that, not a number to go by.
    let reading = matches!(height, Height::Clearance | Height::Retract) && form.still_reading(height);
    let says = says.or_else(|| reading.then(|| tr!("ui.cam_op_height_reading").to_string()));
    let mut offset = form.heights_from.chosen(height).then(|| form.heights_from.of(height).offset.clone());
    let mut chosen = None;
    let mut add = |ui: &mut egui::Ui| {
        // The offset's row would take all the width there is.
        ui.set_max_width(LIST_WIDE);
        for (choice, at) in &list {
            let line = ui_kit::valued_option(ui, *choice == now, choice.name(), at, LIST_WIDE);
            solidcraft_ui_registry::publish_target(&format!("dialog:{name}:{}", choice.name()), line.rect);
            if line.clicked() {
                chosen = Some(choice.clone());
                ui.close();
            }
        }
        if let Some(offset) = &mut offset {
            ui.separator();
            tip(ui, tr!("ui.cam_op_tip_height_offset"), |ui| ui_kit::expr_row(ui, offset_label, offset));
        }
    };
    let rows = ui_kit::RowList { tip: tr!("ui.cam_op_tip_height_from"), says: says.as_deref().map(|s| parted(s, now.name())), add: &mut add };
    let (_, pressed) = tip(ui, &help, |ui| ui_kit::listed_signed_row(ui, label, height.text_mut(form), rows, mark));
    if let Some(offset) = offset {
        form.heights_from.of_mut(height).offset = offset;
    }
    if let Some(choice) = chosen.filter(|c| *c != now) {
        choose(doc, form, height, choice);
    }
    pressed
}

/// Whether the level a person chose for `height` is gone.
pub(crate) fn lost(form: &OperationForm, height: Height) -> bool {
    form.heights_from.chosen(height) && is_lost(form, height)
}

/// The line under a height whose level is gone; none else.
pub(crate) fn lost_line(ui: &mut egui::Ui, form: &OperationForm, height: Height) {
    if !lost(form, height) {
        return;
    }
    let (m, now) = (form.heights_from.of(height), chosen_now(form, height));
    let up = m.level.zip(m.kept).is_some_and(|(level, (was, _))| level > was + SAME);
    let line = if up { tr!("ui.cam_op_height_from_lost_up", what = now.name()) } else { tr!("ui.cam_op_height_from_lost", what = now.name()) };
    ui_kit::status_line(ui, line.as_str(), ui_kit::StatusTone::Warning);
}

#[cfg(test)]
#[path = "manufacture_height_from_tests.rs"]
mod tests;
