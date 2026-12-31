//! One op programmed for more than one machine, in the Manufacture panel (George, 2026-12-27, on
//! picture A: "Tabs get built first"): one row for the op with a tab for each machine, what differs
//! between them, and the list that brings changes over from one to the other.

use egui::{Sense, pos2, vec2};
use serde_json::{Value, json};
use solidcraft_engine::doc::manufacture::Manufacture;
use solidcraft_engine::doc::manufacture::model::{
    Operation, Setup, Stock,
    copies::{self, Difference},
};
use solidcraft_theme::Tokens;

use crate::manufacture_rows as rows;
use crate::manufacture_window::{Form, ManufactureWindow, Pick};
use crate::ui_kit::BackingTooltipExt as _;
use crate::{SolveApp, tr, ui_kit};

/// The setup something picked is in.
fn setup_of<'a>(m: &'a Manufacture, pick: Option<&Pick>) -> Option<&'a Setup> {
    match pick? {
        Pick::Setup(id) => m.setups.iter().find(|x| x.id == *id),
        Pick::Operation(id) => m.setups.iter().find(|x| x.operations.iter().any(|o| o.id == *id)),
    }
}

/// Whether the op of `setup` is programmed for another machine too.
pub(crate) fn has_others(m: &Manufacture, setup: &Setup) -> bool {
    copies::versions(&m.setups, setup).nth(1).is_some()
}

/// The setups the panel lists, by their place in the program: one version of each op, the one whose
/// tab is on, where the op's first one stands. What is picked turns its own tab on.
pub(crate) fn listed(m: &Manufacture, w: &mut ManufactureWindow) -> Vec<usize> {
    if let Some(x) = setup_of(m, w.pick.as_ref()).filter(|x| has_others(m, x))
        && !w.tabs.contains(&x.id)
    {
        w.tabs.retain(|t| m.setup(t).is_some_and(|y| y.op_id() != x.op_id()));
        w.tabs.push(x.id.clone());
    }
    let firsts = m.setups.iter().enumerate().filter(|(i, _)| copies::stands_first(&m.setups, *i));
    firsts.map(|(i, x)| m.setups.iter().position(|y| y.op_id() == x.op_id() && w.tabs.contains(&y.id)).unwrap_or(i)).collect()
}

/// The setup meant when nothing is picked: the last op's, the version made first.
pub(crate) fn last_op(m: &Manufacture) -> Option<&Setup> {
    (0..m.setups.len()).rev().find(|i| copies::stands_first(&m.setups, *i)).and_then(|i| m.setups.get(i))
}

/// The machine of `setup` as its tab says it.
pub(crate) fn machine_of(m: &Manufacture, setup: &Setup) -> String {
    let Some(id) = setup.machine.as_deref().filter(|x| !x.is_empty()) else { return tr!("ui.cam.machine_none").to_string() };
    let name = m.machines.iter().find(|x| x.id == id).map_or(id, |x| x.name.as_str());
    copies::short_machine(solidcraft_engine::cmd::machine_shown_name(id, name)).to_string()
}

/// The machine of `setup`, where its op is on more than one.
pub(crate) fn machine_among(m: &Manufacture, setup: &str) -> Option<String> {
    m.setup(setup).filter(|x| has_others(m, x)).map(|x| machine_of(m, x))
}

/// The words for `setup` where the op's name alone could mean another version: "OP50 on VF-2SS".
pub(crate) fn named(m: &Manufacture, setup: &Setup) -> String {
    if has_others(m, setup) {
        tr!("ui.cam.versions_named", name = setup.name.as_str(), machine = &machine_of(m, setup)).to_string()
    } else {
        setup.name.clone()
    }
}

/// A form's title, with the op and the machine it is for where the op is on more than one.
pub(crate) fn titled(app: &SolveApp, title: &str, setup: &str) -> String {
    let m = &app.session.doc.manufacture;
    m.setup(setup).filter(|x| has_others(m, x)).map_or_else(|| title.to_string(), |x| format!("{title} · {}", named(m, x)))
}

/// Whether a later setup goes on from what `id` leaves.
fn goes_on(m: &Manufacture, id: &str) -> bool {
    m.setups.iter().any(|x| matches!(&x.stock, Stock::FromSetup { setup, .. } if setup == id))
}

/// The tabs under the row of `shown`'s op, one for each machine with its cut time, and what the
/// version shown has different from the first. `time` is a setup's cut time. Turning a tab on takes
/// the drawn toolpaths along.
pub(crate) fn tabs(app: &SolveApp, ui: &mut egui::Ui, shown: &str, w: &mut ManufactureWindow, time: impl Fn(&Setup) -> Option<String>) {
    let m = &app.session.doc.manufacture;
    let Some(on) = m.setup(shown).filter(|x| has_others(m, x)) else { return };
    let all: Vec<&Setup> = copies::versions(&m.setups, on).collect();
    if let Some(to) = tab_row(ui, m, &all, shown, time) {
        let ids = |x: &Setup| x.operations.iter().map(|o| o.id.clone()).collect::<Vec<_>>();
        let (from, now) = (ids(on), ids(to));
        let [from, now]: [Vec<&str>; 2] = [&from, &now].map(|x| x.iter().map(String::as_str).collect());
        if !from.is_empty() && !now.is_empty() {
            let eye = crate::manufacture_toolpath_view::setup_shown(ui.ctx(), &from);
            crate::manufacture_toolpath_view::set_ops_shown(ui.ctx(), &now, eye);
        }
        w.pick = Some(Pick::Setup(to.id.clone()));
        w.nc = None;
        w.also.clear();
        ui.ctx().request_repaint();
        return;
    }
    // Said on every version but the first, against the first.
    if let Some(first) = all.first().filter(|x| x.id != shown) {
        let machine = machine_of(m, first);
        differ(ui, first, on, w, |count| {
            let line = if count == "1" {
                tr!("ui.cam.versions_differ_one", machine = &machine)
            } else {
                tr!("ui.cam.versions_differ", machine = &machine, count = count)
            };
            [line.to_string(), tr!("ui.cam.versions_differ_short", machine = &machine, count = count).to_string()]
        });
    }
}

/// Whether `d` is worth a line: more than a speed, a feed or a tool, which each machine has its own of.
fn counts(d: &Difference<'_>) -> bool {
    !matches!(d, Difference::Changed { how, .. } if !how.cut)
}

/// The line that says how many toolpaths of `on` differ from the `first` version's, in the `words` for
/// that count, long and short; pressed, it opens the list that brings changes over.
fn differ(ui: &mut egui::Ui, first: &Setup, on: &Setup, w: &mut ManufactureWindow, words: impl Fn(&str) -> [String; 2]) {
    let count = copies::differing(on, first).iter().filter(|d| counts(d)).count();
    if count == 0 {
        return;
    }
    let [line, short] = words(&count.to_string());
    if differ_line(ui, [&line, &short], &on.id) {
        w.form = Some(Form::BringOver(Box::new(BringOver::new(first, on))));
        w.error = None;
    }
}

/// One op's versions beside each other.
pub(crate) struct Columns {
    pub setups: Vec<Column>,
    /// The toolpaths from the top down, those of one line beside each other: for each column, which
    /// of its toolpaths, if it has one there.
    pub lines: Vec<Vec<Option<usize>>>,
}

/// One machine's column.
pub(crate) struct Column {
    pub id: String,
    /// Its place in the program.
    pub at: usize,
    pub machine: String,
    /// A later setup goes on from what it leaves.
    pub goes_on: bool,
    /// Its toolpaths that aren't alike on every machine.
    pub differ: Vec<usize>,
}

/// The least a column is wide, in rows' heights: a toolpath's name, its time and its marks.
const COLUMN: f32 = 7.5;

/// The versions of `shown`'s op as columns, where its op is on more than one machine and `width`
/// has the room.
pub(crate) fn columns(m: &Manufacture, shown: &str, width: f32) -> Option<Columns> {
    let on = m.setup(shown)?;
    let all: Vec<(usize, &Setup)> = m.setups.iter().enumerate().filter(|(_, x)| x.op_id() == on.op_id()).collect();
    if all.len() < 2 || width < all.len() as f32 * COLUMN * ui_kit::row_height() {
        return None;
    }
    let setups: Vec<&Setup> = all.iter().map(|(_, x)| *x).collect();
    let first = *setups.first()?;
    let place = |x: &Setup, o: &Operation| x.operations.iter().position(|y| y.id == o.id);
    let mut differ = vec![Vec::new(); setups.len()];
    for (at, x) in setups.iter().enumerate().skip(1) {
        for d in copies::differing(x, first).iter().filter(|d| counts(d)) {
            let (here, there) = match d {
                Difference::Changed { here, there, .. } => (Some(*here), Some(*there)),
                Difference::OnlyHere(o) => (Some(*o), None),
                Difference::OnlyThere(o) => (None, Some(*o)),
            };
            differ[at].extend(here.and_then(|o| place(x, o)));
            differ[0].extend(there.and_then(|o| place(first, o)));
        }
    }
    let columns = all.iter().zip(differ).map(|((at, x), differ)| Column {
        id: x.id.clone(),
        at: *at,
        machine: machine_of(m, x),
        goes_on: goes_on(m, &x.id),
        differ,
    });
    Some(Columns { setups: columns.collect(), lines: copies::lined_up(&setups) })
}

/// The lines over the columns that say how many toolpaths differ: with more than two machines, one
/// for each that isn't the first.
pub(crate) fn side_differ(app: &SolveApp, ui: &mut egui::Ui, columns: &Columns, w: &mut ManufactureWindow) {
    let m = &app.session.doc.manufacture;
    let mut all = columns.setups.iter().filter_map(|c| m.setup(&c.id));
    let Some(first) = all.next() else { return };
    for x in all {
        let machine = (columns.setups.len() > 2).then(|| machine_of(m, x));
        differ(ui, first, x, w, |count| {
            let line =
                if count == "1" { tr!("ui.cam.versions_side_one").to_string() } else { tr!("ui.cam.versions_side", count = count).to_string() };
            let line = machine.as_ref().map_or(line.clone(), |machine| format!("{machine} · {line}"));
            [line.clone(), line]
        });
    }
}

/// The row of tabs; the version pressed that isn't on.
fn tab_row<'a>(ui: &mut egui::Ui, m: &Manufacture, all: &[&'a Setup], on: &str, time: impl Fn(&Setup) -> Option<String>) -> Option<&'a Setup> {
    let t = Tokens::get();
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), ui_kit::row_height() * 1.2), Sense::hover());
    rows::fill(ui, rect, t.control_fill, false);
    let width = rect.width() / all.len().max(1) as f32;
    let mut pressed = None;
    for (i, x) in all.iter().enumerate() {
        let at = egui::Rect::from_min_size(pos2(rect.left() + i as f32 * width, rect.top()), vec2(width, rect.height()));
        let tab = ui.interact(at, ui.scope_id().with(("cam_version_tab", &x.id)), Sense::click());
        let picked = x.id == on;
        if picked || tab.hovered() {
            ui.painter().rect_filled(at, 0.0, if picked { t.selected_bg } else { t.hover });
        }
        if picked {
            ui.painter().hline(at.x_range(), at.bottom() - 1.0, egui::Stroke::new(2.0, t.form_primary));
        }
        let ink = if picked { t.selected_ink } else { t.form_dim };
        let room = width - 2.0 * t.space_8;
        let after = all.iter().any(|y| goes_on(m, &y.id)) && goes_on(m, &x.id);
        let icon = if after { ui_kit::row_height() * 0.6 } else { 0.0 };
        let gap = if after { t.space_4 } else { 0.0 };
        let machine = machine_of(m, x);
        let says = time(x);
        let short = says.as_deref().map(|s| rows::words(ui, s, egui::FontId::proportional(t.font_small), ink, room));
        // The time goes first where both don't fit: it is on the op's row too.
        let font = if picked { ui_kit::type_face::semibold(t.font_label) } else { egui::FontId::proportional(t.font_label) };
        let whole = rows::words(ui, &machine, font.clone(), ink, f32::INFINITY).size().x;
        let short = short.filter(|s| whole + icon + gap + t.space_8 + s.size().x <= room);
        let beside = short.as_ref().map_or(0.0, |s| s.size().x + t.space_8);
        let name = rows::words(ui, &machine, font, ink, room - icon - gap - beside);
        let mut left = at.center().x - (icon + gap + name.size().x + beside) / 2.0;
        if after {
            let spot = egui::Rect::from_min_size(pos2(left, at.center().y - icon / 2.0), vec2(icon, icon));
            crate::icons::paint_icon(ui.painter(), spot, "cam_stock", 1.0);
            left += icon + gap;
        }
        let end = left + name.size().x + t.space_8;
        ui.painter().galley(pos2(left, at.center().y - name.size().y / 2.0), name, ink);
        if let Some(short) = short {
            ui.painter().galley(pos2(end, at.center().y - short.size().y / 2.0), short, ink);
        }
        tab.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, picked, &machine));
        crate::scenario::publish_target(&format!("cam:version:{}", x.id), at);
        let mut words = tr!("ui.cam.versions_named", name = x.name.as_str(), machine = &machine).to_string();
        if let Some(says) = &says {
            words = format!("{words} · {says}");
        }
        if after {
            words = format!("{words}\n{}", tr!("ui.cam.versions_goes_on"));
        }
        if tab.backing_on_hover_text(words).clicked() && !picked {
            pressed = Some(*x);
        }
    }
    pressed
}

/// The orange line that opens the list of what differs: the first of `words`, or the shorter other
/// one in a panel too narrow for it.
fn differ_line(ui: &mut egui::Ui, [words, short]: [&str; 2], key: &str) -> bool {
    let t = Tokens::get();
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), ui_kit::row_height()), Sense::hover());
    let line = ui.interact(rect, ui.scope_id().with(("cam_versions_differ", key)), Sense::click());
    rows::fill(ui, rect, t.warning.gamma_multiply(if line.hovered() { 0.25 } else { 0.15 }), false);
    let side = ui_kit::row_height() * 0.6;
    crate::icons::paint_icon(ui.painter(), egui::Rect::from_min_size(pos2(rect.left(), rect.center().y - side / 2.0), vec2(side, side)), "swap", 1.0);
    let left = rect.left() + side + t.space_8;
    let (font, room) = (egui::FontId::proportional(t.font_label), rect.right() - left);
    let whole = rows::words(ui, words, font.clone(), t.warning, f32::INFINITY);
    let shown = if whole.size().x <= room { whole } else { rows::words(ui, short, font, t.warning, room) };
    ui.painter().galley(pos2(left, rect.center().y - shown.size().y / 2.0), shown, t.warning);
    line.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, words));
    crate::scenario::publish_target(&format!("cam:versions-differ:{key}"), rect);
    line.on_hover_cursor(egui::CursorIcon::PointingHand).backing_on_hover_text(format!("{words}\n{}", tr!("ui.cam.versions_differ.about"))).clicked()
}

/// Which version of the op before it `setup` goes on from, in words, when there is more than one;
/// and whether that op's versions cut differently now that `made` says both have their toolpaths.
pub(crate) fn stock_words(m: &Manufacture, setup: &Setup, made: impl Fn(&Setup) -> bool) -> Option<(String, Option<String>)> {
    let Stock::FromSetup { setup: from, .. } = &setup.stock else { return None };
    let from = m.setup(from).filter(|x| has_others(m, x))?;
    let line = tr!("ui.cam.versions_stock_from", name = &named(m, from)).to_string();
    let other = |x: &&Setup| x.id != from.id && made(x) && copies::differing(from, x).iter().any(counts);
    let differs = made(from) && copies::versions(&m.setups, from).any(|x| other(&x));
    Some((line, differs.then(|| tr!("ui.cam.versions_other_stock", name = from.name.as_str()).to_string())))
}

/// The machines `setup`'s op has no version for yet, of `machines` (id and name).
pub(crate) fn free_machines(m: &Manufacture, setup: &str, machines: Vec<(String, String)>) -> Vec<(String, String)> {
    let Some(x) = m.setup(setup) else { return Vec::new() };
    let taken: Vec<&str> = copies::versions(&m.setups, x).filter_map(|v| v.machine.as_deref()).collect();
    machines.into_iter().filter(|(id, _)| !taken.contains(&id.as_str())).collect()
}

/// The id of a menu item that copies a setup for machine `id`.
pub(crate) fn copy_item(id: &str) -> String {
    format!("cam:copy_for:{id}")
}

/// Asks before a setup that later ones go on from is deleted, when another version takes its place.
#[derive(Clone, Debug, PartialEq)]
pub struct DeleteVersion {
    pub setup: String,
}

impl DeleteVersion {
    /// `setup`, when deleting it changes what a later setup goes on from.
    pub(crate) fn asked(m: &Manufacture, setup: &str) -> Option<Self> {
        let x = m.setup(setup)?;
        (has_others(m, x) && m.setups.iter().any(|y| copies::goes_on_from(y, setup))).then(|| Self { setup: setup.to_string() })
    }
}

/// The question of a [`DeleteVersion`]; whether it stays open.
pub(crate) fn delete_form(
    app: &SolveApp,
    ui: &mut egui::Ui,
    f: &DeleteVersion,
    run: &mut Option<(&'static str, Value)>,
    error: &mut Option<String>,
) -> bool {
    let m = &app.session.doc.manufacture;
    let Some(x) = m.setup(&f.setup) else { return false };
    ui_kit::text(ui, &tr!("ui.cam.versions_delete", name = &named(m, x)), ui_kit::Text::Heading("cam_delete_version"));
    if let Some(other) = copies::takes_over(&m.setups, &x.id) {
        let next = m.setups.iter().filter(|y| copies::goes_on_from(y, &x.id));
        for (i, y) in next.enumerate() {
            let line = tr!("ui.cam.versions_delete_next", name = y.name.as_str(), machine = &machine_of(m, other));
            ui_kit::text(ui, &line, ui_kit::Text::Note(&format!("cam_delete_version_{i}")));
        }
    }
    let params = || Ok(("cam.setup.delete", json!({ "setup": f.setup })));
    crate::manufacture_window::form_buttons_named(ui, (tr!("ui.cam.delete"), "delete", true), params, run, error)
}

/// The list that brings what was changed on one version over to the other.
#[derive(Clone, Debug, PartialEq)]
pub struct BringOver {
    /// The two versions, by setup id: the first one made, and the other.
    pub setups: [String; 2],
    /// Which of them the changes go to.
    pub to: usize,
    /// What is ticked, by its line's key.
    pub ticked: Vec<String>,
}

/// One line of the list.
#[derive(Clone, Debug, PartialEq)]
struct Line {
    key: String,
    icon: &'static str,
    name: String,
    /// What it does to the version it goes to.
    says: String,
    what: Brings,
}

#[derive(Clone, Debug, PartialEq)]
enum Brings {
    Cut(String),
    Feeds(String),
    Remove(String),
}

impl BringOver {
    fn new(first: &Setup, other: &Setup) -> Self {
        Self { setups: [first.id.clone(), other.id.clone()], to: 1, ticked: Vec::new() }
    }

    /// Both setups are still there.
    pub(crate) fn stands(&self, m: &Manufacture) -> bool {
        self.setups.iter().all(|id| m.setup(id).is_some())
    }

    fn params(&self, lines: &[Line]) -> Value {
        let ticked = |pick: fn(&Brings) -> Option<&String>| -> Vec<&String> {
            lines.iter().filter(|l| self.ticked.contains(&l.key)).filter_map(|l| pick(&l.what)).collect()
        };
        let [from, to] = if self.to == 0 { [1, 0] } else { [0, 1] };
        json!({
            "from": self.setups[from],
            "to": self.setups[to],
            "cuts": ticked(|w| if let Brings::Cut(id) = w { Some(id) } else { None }),
            "feeds": ticked(|w| if let Brings::Feeds(id) = w { Some(id) } else { None }),
            "remove": ticked(|w| if let Brings::Remove(id) = w { Some(id) } else { None }),
        })
    }
}

/// What bringing `from`'s toolpaths to `to` can change: the cuts, then the speeds, feeds and tools.
fn lines(app: &SolveApp, from: &Setup, to: &Setup) -> (Vec<Line>, Vec<Line>) {
    let m = &app.session.doc.manufacture;
    let (mut cuts, mut feeds) = (Vec::new(), Vec::new());
    for d in copies::differing(from, to) {
        match d {
            Difference::Changed { here, there, how } => {
                let line = |key: &str, says: Vec<String>, what| Line {
                    key: format!("{key}:{}", here.id),
                    icon: icon_of(here),
                    name: here.name.clone(),
                    says: says.join(" · "),
                    what,
                };
                if how.cut {
                    cuts.push(line("cut", cut_words(app, there, here), Brings::Cut(here.id.clone())));
                }
                if how.feeds {
                    feeds.push(line("feeds", feed_words(app, m, there, here), Brings::Feeds(here.id.clone())));
                }
            }
            Difference::OnlyHere(o) => cuts.push(Line {
                key: format!("cut:{}", o.id),
                icon: icon_of(o),
                name: o.name.clone(),
                says: tr!("ui.cam.versions_added").to_string(),
                what: Brings::Cut(o.id.clone()),
            }),
            Difference::OnlyThere(o) => cuts.push(Line {
                key: format!("remove:{}", o.id),
                icon: icon_of(o),
                name: o.name.clone(),
                says: tr!("ui.cam.versions_removed").to_string(),
                what: Brings::Remove(o.id.clone()),
            }),
        }
    }
    (cuts, feeds)
}

fn icon_of(o: &Operation) -> &'static str {
    serde_json::to_value(o).map_or("cam_program", |v| crate::manufacture_window::operation_icon(&v))
}

/// The most changed values one line names.
const MOST_NAMED: usize = 3;

/// What changes in the cut of `was` when it becomes that of `now`: the lengths and depths a person
/// knows by name, each with both values, and the rest as one word.
fn cut_words(app: &SolveApp, was: &Operation, now: &Operation) -> Vec<String> {
    let read = |o: &Operation| serde_json::to_value(&o.kind).unwrap_or_default();
    let mut changed = Vec::new();
    differing_values("", &read(was), &read(now), &mut changed);
    let mut out = Vec::new();
    for (key, a, b) in &changed {
        let Some(label) = label_of(key) else { continue };
        let (Some(a), Some(b)) = (a.as_f64(), b.as_f64()) else { continue };
        let shown = |v: f64| if key.contains("angle") { format!("{:.1}°", v.to_degrees()) } else { crate::length_input::shown(&app.session.doc, v) };
        out.push(becomes(label, &shown(a), &shown(b)));
    }
    let more = out.len() > MOST_NAMED || out.len() < changed.len() || was.edits != now.edits || out.is_empty();
    out.truncate(MOST_NAMED);
    if more {
        out.push(if out.is_empty() { tr!("ui.cam.versions_settings") } else { tr!("ui.cam.versions_more") }.to_string());
    }
    out
}

fn becomes(what: &str, a: &str, b: &str) -> String {
    tr!("ui.cam.versions_becomes", what = what, from = a, to = b).to_string()
}

/// Every value `a` and `b` don't have alike, by the name of the innermost field it is in.
fn differing_values(name: &str, a: &Value, b: &Value, out: &mut Vec<(String, Value, Value)>) {
    match (a, b) {
        (Value::Object(x), Value::Object(y)) => {
            let keys: std::collections::BTreeSet<&String> = x.keys().chain(y.keys()).collect();
            for k in keys {
                differing_values(k, x.get(k).unwrap_or(&Value::Null), y.get(k).unwrap_or(&Value::Null), out);
            }
        }
        _ if a != b => out.push((name.to_string(), a.clone(), b.clone())),
        _ => {}
    }
}

/// What the forms call a saved length or angle.
fn label_of(key: &str) -> Option<&'static str> {
    Some(match key {
        "stepdown" => tr!("ui.cam_op_stepdown"),
        "stepover" => tr!("ui.cam_op_stepover"),
        "peck" => tr!("ui.cam_op_cycle_peck"),
        "top" => tr!("ui.cam_op_top"),
        "bottom" => tr!("ui.cam_op_bottom"),
        "retract_height" => tr!("ui.cam_op_retract"),
        "clearance_height" => tr!("ui.cam_op_clearance"),
        "ramp_angle" => tr!("ui.cam_op_ramp_angle"),
        "lead_radius" => tr!("ui.cam_op_lead_radius"),
        "tolerance" => tr!("ui.cam_op_tolerance"),
        _ => return None,
    })
}

fn feed_words(app: &SolveApp, m: &Manufacture, was: &Operation, now: &Operation) -> Vec<String> {
    let tool = |o: &Operation| m.tool(&o.tool).map_or(o.tool.clone(), |t| format!("T{}", t.number));
    let mut out = Vec::new();
    if was.tool != now.tool {
        out.push(becomes(tr!("ui.cam_op_tool"), &tool(was), &tool(now)));
    }
    if was.spindle_rpm != now.spindle_rpm {
        out.push(becomes(tr!("ui.cam_op_row_speed"), &format!("{:.0}", was.spindle_rpm), &format!("{:.0}", now.spindle_rpm)));
    }
    if was.cutting_feed != now.cutting_feed {
        let (k, unit) = crate::prefs::unit_scale(&app.session.doc.units);
        let shown = |v: f64| format!("{:.1} {unit}/min", v * k);
        out.push(becomes(tr!("ui.cam.versions_feed"), &shown(was.cutting_feed), &shown(now.cutting_feed)));
    }
    if was.coolant != now.coolant {
        out.push(tr!("ui.cam_op_coolant").to_string());
    }
    if out.is_empty() {
        out.push(tr!("ui.cam.versions_settings").to_string());
    }
    out
}

/// The list of a [`BringOver`]; whether it stays open.
pub(crate) fn bring_form(
    app: &SolveApp,
    ui: &mut egui::Ui,
    f: &mut BringOver,
    run: &mut Option<(&'static str, Value)>,
    error: &mut Option<String>,
) -> bool {
    let m = &app.session.doc.manufacture;
    let [Some(first), Some(other)] = [0, 1].map(|i| m.setup(&f.setups[i])) else { return false };
    ui_kit::text(ui, &tr!("ui.cam.versions_heading", name = first.name.as_str()), ui_kit::Text::Heading("cam_bring_over"));
    let to = [first, other].map(|x| tr!("ui.cam.versions_to", machine = &machine_of(m, x)).to_string());
    if ui_kit::segmented(ui, &mut f.to, &[to[0].as_str(), to[1].as_str()], ui_kit::Segments::default()) {
        f.ticked.clear();
    }
    let (from, to) = if f.to == 0 { (other, first) } else { (first, other) };
    let (cuts, feeds) = lines(app, from, to);
    for line in &cuts {
        tick(ui, line, &mut f.ticked);
    }
    if cuts.is_empty() {
        ui_kit::text(ui, tr!("ui.cam.versions_same_cuts"), ui_kit::Text::Note("cam_bring_none"));
    }
    if let Some(line) = apart_words(from, to) {
        ui_kit::text(ui, &line, ui_kit::Text::Note("cam_bring_apart"));
    }
    if !feeds.is_empty() {
        let name = tr!("ui.cam.versions_feeds", count = &feeds.len().to_string()).to_string();
        let open = rows::fold(ui, "cam_bring_feeds", None, &name, "", false);
        ui_kit::text(ui, tr!("ui.cam.versions_feeds_kept"), ui_kit::Text::Note("cam_bring_feeds_kept"));
        if open {
            for line in &feeds {
                tick(ui, line, &mut f.ticked);
            }
        }
    }
    let all: Vec<Line> = cuts.into_iter().chain(feeds).collect();
    f.ticked.retain(|t| all.iter().any(|l| l.key == *t));
    ui_kit::text(ui, tr!("ui.cam.versions_after"), ui_kit::Text::Note("cam_bring_after"));
    let words = tr!("ui.cam.versions_bring", count = &f.ticked.len().to_string()).to_string();
    let params = || Ok(("cam.setup.bring_over", f.params(&all)));
    crate::manufacture_window::form_buttons_named(ui, (&words, "copy", !f.ticked.is_empty()), params, run, error)
}

/// What the two setups don't have alike beside their toolpaths, `None` for two that stand alike.
pub(crate) fn apart_words(from: &Setup, to: &Setup) -> Option<String> {
    let copies::StandsApart { zero, stock, fixtures } = copies::stands_apart(from, to);
    let each =
        [(zero, tr!("ui.cam.versions_apart_zero")), (stock, tr!("ui.cam.versions_apart_stock")), (fixtures, tr!("ui.cam.versions_apart_fixtures"))];
    let what: Vec<&str> = each.into_iter().filter(|(apart, _)| *apart).map(|(_, word)| word).collect();
    (!what.is_empty()).then(|| tr!("ui.cam.versions_apart", what = &what.join(", ")).to_string())
}

fn tick(ui: &mut egui::Ui, line: &Line, ticked: &mut Vec<String>) {
    let mut on = ticked.contains(&line.key);
    let was = on;
    let tick = ui_kit::checkbox_icon(ui, &line.name, line.icon, &mut on);
    crate::scenario::publish_target(&format!("cam:bring:{}", line.key), tick.rect);
    ui.horizontal(|ui| {
        ui.add_space(ui_kit::row_height());
        ui_kit::text(ui, &line.says, ui_kit::Text::Note(&format!("cam_bring_{}", line.key)));
    });
    if on != was {
        if on { ticked.push(line.key.clone()) } else { ticked.retain(|t| *t != line.key) }
    }
}
