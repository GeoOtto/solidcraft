//! The pop-up that lists a toolpath's warnings, or what the check and Post found.
//!
//! The Manufacture panels show one short line with a count; a click on it opens this list
//! (George, 2026-12-23: "they should be in a pop up you click to see"). Lines that say the same
//! with other numbers fold into one, the worst first, and a line that has a place shows it in
//! the view.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use solidcraft_engine::cmd::manufacture_toolpath::ShownFinding;
use solidcraft_engine::doc::manufacture::model::{FindingKind, Level};

use crate::{SolveApp, tr, ui_kit};

/// How many rows the list takes before it scrolls.
const LIST_ROWS: f32 = 18.0;

/// How long a clicked mark's line is scrolled to, frames.
const REVEAL_FRAMES: u8 = 4;

/// What the pop-up lists.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Of {
    /// The warnings of an operation's current toolpath.
    Operation(String),
    /// What the background check and the last Post found in a setup.
    Output(String),
    /// The red lines a saved NC program was last posted with.
    Program(String),
    /// What is off with a setup's own stock, zero or heights, then the red lines of its toolpaths.
    Setup(String),
    /// What there is to know of the shown setup's fixtures.
    Fixtures,
    /// The warnings of the operation being typed in a form, as [`offer_draft`] gives them.
    Draft,
}

#[derive(Clone)]
struct Popup {
    document: String,
    of: Of,
    /// The folded lines that are open, by [`fold_key`].
    open: BTreeSet<String>,
    /// The place last shown, marked bigger in the view.
    spot: Option<[f64; 3]>,
    /// Frames left in which the lines of `spot` are unfolded and scrolled to: a mark was clicked in
    /// the view, and the card takes a frame to find its size.
    reveal: u8,
    /// The card this list is drawn in. A card reopens where it last was, so a form's list has its
    /// own for each place the form can be, or it could reopen over the form's boxes.
    card: egui::Id,
}

/// The warnings of a form's operation that is not saved yet.
#[derive(Clone)]
struct Draft {
    name: String,
    lines: Arc<Vec<Line>>,
    /// The form, for the list to open beside it.
    form: egui::Rect,
    pass: u64,
}

fn popup_id() -> egui::Id {
    egui::Id::unique("sc_cam_warnings")
}

fn draft_id() -> egui::Id {
    egui::Id::unique("sc_cam_warnings_draft")
}

/// Opens the list of `of` (in place of the one shown).
pub(crate) fn open(app: &SolveApp, ctx: &egui::Context, of: Of) {
    open_with(app, ctx, of, None);
}

/// Opens the list of `of` at the lines whose mark in the view is at `mark`. What is unfolded in it
/// already stays so.
pub(crate) fn open_at(app: &SolveApp, ctx: &egui::Context, of: Of, mark: [f64; 3]) {
    open_with(app, ctx, of, Some(mark));
}

fn open_with(app: &SolveApp, ctx: &egui::Context, of: Of, mark: Option<[f64; 3]>) {
    let form = ctx.data(|d| d.get_temp::<Draft>(draft_id())).filter(|_| of == Of::Draft).map(|d| d.form);
    let card = form.map_or_else(popup_id, |f| popup_id().with((f.left().round() as i32, f.right().round() as i32)));
    let shown = ctx.data(|d| d.get_temp::<Popup>(popup_id())).filter(|p| mark.is_some() && p.of == of);
    let unfolded = shown.map(|p| p.open).unwrap_or_default();
    let reveal = if mark.is_some() { REVEAL_FRAMES } else { 0 };
    let popup = Popup { document: app.session.document_id.clone(), of, open: unfolded, spot: mark, reveal, card };
    ctx.data_mut(|d| d.insert_temp(popup_id(), popup));
}

/// What the pop-up lists now, if it is open.
pub(crate) fn opened(ctx: &egui::Context) -> Option<Of> {
    ctx.data(|d| d.get_temp::<Popup>(popup_id())).map(|p| p.of)
}

/// Whether the list of `of` is open and at the lines whose mark is at `mark`.
pub(crate) fn shows(ctx: &egui::Context, of: &Of, mark: [f64; 3]) -> bool {
    ctx.data(|d| d.get_temp::<Popup>(popup_id())).is_some_and(|p| p.of == *of && p.spot == Some(mark))
}

/// The place last shown from the list, for its mark in the view.
pub(crate) fn spot(ctx: &egui::Context) -> Option<[f64; 3]> {
    ctx.data(|d| d.get_temp::<Popup>(popup_id())).and_then(|p| p.spot)
}

fn close(ctx: &egui::Context) {
    ctx.data_mut(|d| d.remove::<Popup>(popup_id()));
}

/// What to check on the operation of the form drawn in `form`, given each time the form is drawn; the list
/// ([`Of::Draft`]) closes once they stop coming.
pub(crate) fn offer_draft(ctx: &egui::Context, name: &str, lines: Arc<Vec<Line>>, form: egui::Rect) {
    let draft = Draft { name: name.to_string(), lines, form, pass: ctx.cumulative_pass_nr() };
    ctx.data_mut(|d| d.insert_temp(draft_id(), draft));
}

/// Esc closes the list and nothing else: called before a panel reads the key, so an open form
/// under the list is not lost with it.
pub(crate) fn escape(ctx: &egui::Context) {
    if opened(ctx).is_some() && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
        close(ctx);
    }
}

/// One line of the list.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Line {
    pub(crate) text: String,
    /// A real problem; the others are things to know.
    pub(crate) red: bool,
    /// Normal, or taken care of already: in no count, and listed gray under Details.
    pub(crate) quiet: bool,
    /// How bad, against others that say the same.
    pub(crate) size: Option<f64>,
    /// Where in the design, mm.
    pub(crate) at: Option<[f64; 3]>,
    /// Where its mark is drawn in the view, mm: every finding has one, also those about the whole
    /// toolpath, whose point is no place to go to.
    pub(crate) mark: Option<[f64; 3]>,
    /// The words before this byte name a toolpath and never fold: "Pocket 1" and "Pocket 2" are
    /// two toolpaths, not one line with another number.
    pub(crate) named: usize,
    /// Lines with the same one go together whatever their words; blank: by their words.
    pub(crate) sort: String,
    /// Its words already count the lines that go with it: it stands before them as it is.
    pub(crate) leads: bool,
}

impl Line {
    pub(crate) fn words(text: &str, red: bool) -> Self {
        Self { text: text.to_string(), red, quiet: false, size: None, at: None, mark: None, named: 0, sort: String::new(), leads: false }
    }

    /// A line of the check or of Post, which starts with the name of its toolpath.
    pub(crate) fn of_toolpath(text: String, size: Option<f64>, at: Option<[f64; 3]>) -> Self {
        let named = text.find(", move ").or_else(|| text.find(": ")).unwrap_or(0);
        Self { text, red: true, quiet: false, size, at, mark: at, named, sort: String::new(), leads: false }
    }

    /// The line goes with the others of `sort`.
    pub(crate) fn under(self, sort: String) -> Self {
        Self { sort, ..self }
    }

    /// The line stands for the others of `sort` and counts them in its words.
    pub(crate) fn leading(self, sort: String) -> Self {
        let leads = !sort.is_empty();
        Self { sort, leads, ..self }
    }
}

/// Lines that say the same with other numbers, the worst first.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Group {
    key: String,
    pub(crate) lines: Vec<Line>,
}

/// `line`'s words with every number (its sign and decimal point too) as `#`: what lines that say
/// the same share. A toolpath's name in it stays as it is.
fn fold_key(line: &Line) -> String {
    if !line.sort.is_empty() {
        return format!("={}", line.sort);
    }
    let (name, words) = line.text.split_at_checked(line.named).unwrap_or(("", &line.text));
    let mut key = String::from(match (line.red, line.quiet) {
        (true, _) => "!",
        (_, true) => "~",
        _ => "",
    });
    key.push_str(name);
    let mut chars = words.chars().peekable();
    let mut in_number = false;
    while let Some(c) = chars.next() {
        let digit = c.is_ascii_digit() || (matches!(c, '.' | '-') && chars.peek().is_some_and(|n| n.is_ascii_digit() || *n == '.'));
        if !digit {
            key.push(c);
        } else if !in_number {
            key.push('#');
        }
        in_number = digit;
    }
    key
}

/// The lines folded: red ones first, each kind where its first line stood.
pub(crate) fn fold(lines: Vec<Line>) -> Vec<Group> {
    let mut groups: Vec<Group> = Vec::new();
    let mut place: BTreeMap<String, usize> = BTreeMap::new();
    for line in lines {
        let key = fold_key(&line);
        match place.get(&key).and_then(|i| groups.get_mut(*i)) {
            Some(group) => group.lines.push(line),
            None => {
                place.insert(key.clone(), groups.len());
                groups.push(Group { key, lines: vec![line] });
            }
        }
    }
    let size = |l: &Line| l.size.unwrap_or(f64::NEG_INFINITY);
    for g in &mut groups {
        g.lines.sort_by(|a, b| b.leads.cmp(&a.leads).then(size(b).total_cmp(&size(a))));
    }
    groups.sort_by_key(|g| !g.lines.iter().any(|l| l.red));
    groups
}

/// The one line of a group: its worst, and how many more there are.
pub(crate) fn head_text(group: &Group) -> String {
    let Some(first) = group.lines.first() else { return String::new() };
    let count = group.lines.len().to_string();
    match (group.lines.len(), first.size) {
        (0 | 1, _) => first.text.clone(),
        _ if first.leads => first.text.clone(),
        (n, Some(_)) => tr!("ui.cam.warnings.worst_of", text = &first.text, count = &(n - 1).to_string()).to_string(),
        (_, None) => tr!("ui.cam.warnings.first_of", text = &first.text, count = &count).to_string(),
    }
}

/// The words beside a group's button: its one line, or only how many when they are listed right under
/// it, where the first is that same line.
fn title(group: &Group, is_open: bool) -> String {
    if is_open { tr!("ui.cam.warnings.listed", count = &group.lines.len().to_string()).to_string() } else { head_text(group) }
}

/// How bad a finding is, against others of its kind.
fn size_of(kind: &FindingKind) -> Option<f64> {
    match kind {
        FindingKind::CornerEngagement { angle, .. } | FindingKind::EngagementOverLimit { angle, .. } => Some(*angle),
        FindingKind::HolderLimited { lift } => Some(*lift),
        FindingKind::DrillsIntoFixture { depth, .. } | FindingKind::DrillsIntoPart { depth, .. } => Some(*depth),
        FindingKind::WiderThanHole { tool, hole, .. } => Some(tool - hole),
        FindingKind::TooNarrow { needs } => Some(*needs),
        FindingKind::EditLeftUncut { length, .. } | FindingKind::FixtureBlocked { length, .. } | FindingKind::PartBlocked { length, .. } => {
            Some(*length)
        }
        FindingKind::CoreLeft { diameter, .. } => Some(*diameter),
        FindingKind::ImportCutsDeeper { by, .. } | FindingKind::ImportLeavesMore { by, .. } => Some(*by),
        _ => None,
    }
}

/// Whether a finding's point is where the trouble is. The others are about the whole operation:
/// their point is the frame's origin or the toolpath's first point.
fn has_place(kind: &FindingKind) -> bool {
    !matches!(
        kind,
        FindingKind::PickLeftOut { .. }
            | FindingKind::NotMade { .. }
            | FindingKind::PartNotKept { .. }
            | FindingKind::ModelBodyLeftOut { .. }
            | FindingKind::HeightUnresolved { .. }
            | FindingKind::RestSkipped { .. }
            | FindingKind::ZeroPicksMoved { .. }
            | FindingKind::StockChangeBroken { .. }
            | FindingKind::LockedNotChecked
            | FindingKind::LockedModelChanged { .. }
            | FindingKind::LockedMovesMissing
            | FindingKind::LockedHolderUnproved { .. }
            | FindingKind::ImportGap { .. }
            | FindingKind::ImportNotCompared
            | FindingKind::Pasted { .. }
            | FindingKind::ImportOriginalActive { .. }
            | FindingKind::ImportCompareCoarse { .. }
            | FindingKind::ManualPassThrough { .. }
            | FindingKind::FixtureUnchecked { .. }
            | FindingKind::Other
    )
}

/// A toolpath's findings as lines, lengths in `unit`. Red is what [`FindingKind::holds_post`]
/// ranks as work not done or not checked; a corner over the limit is not. What is normal for a
/// toolpath ([`Level::Quiet`]) is among them, marked so.
pub(crate) fn finding_lines(findings: &[ShownFinding], unit: &str) -> Vec<Line> {
    let length = |mm: f64| solidcraft_engine::doc::display_units::format_length(mm, unit, 3);
    findings
        .iter()
        .map(|f| Line {
            text: crate::manufacture_toolpath_view::finding_text_with(&f.kind, &length),
            red: f.kind.level() == Level::Red,
            quiet: f.kind.level() == Level::Quiet,
            size: size_of(&f.kind),
            at: Some([f.at.x, f.at.y, f.at.z]).filter(|p| has_place(&f.kind) && p.iter().all(|x| x.is_finite())),
            mark: Some([f.at.x, f.at.y, f.at.z]),
            named: 0,
            sort: String::new(),
            leads: false,
        })
        .collect()
}

/// How many lines a list has: what a panel shows, counted on every frame without the words.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Counts {
    pub(crate) red: usize,
    pub(crate) other: usize,
    /// The ones that are only there for whoever looks: no panel shows how many.
    pub(crate) quiet: usize,
}

impl Counts {
    fn of(levels: impl Iterator<Item = Level>) -> Self {
        levels.fold(Self::default(), |mut c, level| {
            match level {
                Level::Red => c.red += 1,
                Level::Yellow => c.other += 1,
                Level::Quiet => c.quiet += 1,
            }
            c
        })
    }

    pub(crate) fn of_lines(lines: &[Line]) -> Self {
        Self::of(lines.iter().map(|l| match (l.red, l.quiet) {
            (true, _) => Level::Red,
            (_, true) => Level::Quiet,
            _ => Level::Yellow,
        }))
    }
}

/// How many lines [`finding_lines`] gives.
pub(crate) fn finding_counts(findings: &[ShownFinding]) -> Counts {
    Counts::of(findings.iter().map(|f| f.kind.level()))
}

/// The one short line a panel keeps for a list, and whether it is red. None with no lines but quiet
/// ones.
pub(crate) fn summary(counts: Counts) -> Option<(String, bool)> {
    match (counts.red, counts.other) {
        (0, 0) => None,
        (0, n) => Some((tr!("ui.cam.findings_count", count = &n.to_string()).to_string(), false)),
        (n, 0) => Some((tr!("ui.cam.warnings.problems", count = &n.to_string()).to_string(), true)),
        (n, m) => Some((tr!("ui.cam.warnings.problems_and_warnings", problems = &n.to_string(), warnings = &m.to_string()).to_string(), true)),
    }
}

fn tone(red: bool) -> ui_kit::StatusTone {
    if red { ui_kit::StatusTone::Error } else { ui_kit::StatusTone::Warning }
}

impl Line {
    fn tone(&self) -> ui_kit::StatusTone {
        if self.quiet && !self.red { ui_kit::StatusTone::Dim } else { tone(self.red) }
    }
}

/// A line of words that can be clicked: `tip` says what the click does.
fn clicked(ui: &mut egui::Ui, text: &str, tone: ui_kit::StatusTone, tip: &str) -> (bool, egui::Rect) {
    let r = ui_kit::status_line(ui, text, tone).interact(egui::Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(tip);
    (r.clicked(), r.rect)
}

/// Why the toolpath with these findings is empty, in the unit `unit`; `None` when it cuts. Said
/// where a list's count would stand: "Problems: 1" on a toolpath with no moves reads as made
/// (George, 2026-12-24: "i want toolpaths to be clear about why they are not generating").
pub(crate) fn why_empty(findings: &[ShownFinding], unit: &str) -> Option<String> {
    let f = findings.iter().find(|f| matches!(f.kind, FindingKind::NotMade { .. }))?;
    finding_lines(std::slice::from_ref(f), unit).pop().map(|l| l.text)
}

/// Draws the short line of a list in a panel; a click opens the list of `of`. True when clicked.
pub(crate) fn summary_line(app: &SolveApp, ui: &mut egui::Ui, of: Of, counts: Counts) -> bool {
    let Some((words, red)) = summary(counts) else { return false };
    summary_words(app, ui, of, &words, red)
}

/// [`summary_line`] with the words given.
pub(crate) fn summary_words(app: &SolveApp, ui: &mut egui::Ui, of: Of, words: &str, red: bool) -> bool {
    let (open_it, rect) = clicked(ui, words, tone(red), tr!("ui.cam.warnings.open_tip"));
    crate::scenario::publish_target(
        &match &of {
            Of::Operation(op) => format!("cam:warnings:{op}"),
            Of::Output(setup) => format!("cam:found:{setup}"),
            Of::Program(id) => format!("cam:nc-found:{id}"),
            Of::Setup(setup) => format!("cam:setup-warnings:{setup}"),
            Of::Fixtures => "cam:fixture-warnings".to_string(),
            Of::Draft => "cam:warnings-draft".to_string(),
        },
        rect,
    );
    if open_it {
        open(app, ui.ctx(), of);
    }
    open_it
}

/// Draws the pop-up when it is open. Called once per frame.
pub(crate) fn show(app: &mut SolveApp, ctx: &egui::Context) {
    escape(ctx);
    let Some(popup) = ctx.data(|d| d.get_temp::<Popup>(popup_id())) else { return };
    if popup.document != app.session.document_id || !crate::manufacture_window::panel_available(app) {
        close(ctx);
        return;
    }
    crate::manufacture_window::in_shop_unit(app, |app| draw(app, ctx, popup));
}

/// The title and lines of `of`; None once there is no such operation, setup or form.
fn contents(app: &SolveApp, ctx: &egui::Context, of: &Of) -> Option<(String, Vec<Line>)> {
    match of {
        Of::Operation(id) => {
            let name = app.session.doc.manufacture.setups.iter().flat_map(|s| &s.operations).find(|o| o.id == *id)?.name.clone();
            Some((tr!("ui.cam.warnings.title", name = &name).to_string(), crate::manufacture_toolpath_view::warning_lines(app, id)))
        }
        Of::Output(id) => {
            let m = &app.session.doc.manufacture;
            let name = crate::manufacture_versions::named(m, m.setup(id)?);
            Some((tr!("ui.cam.warnings.output_title", name = &name).to_string(), crate::manufacture_actions::found_lines(app, id)))
        }
        Of::Program(id) => {
            let last = crate::manufacture_nc_program::find(app, id)?.last_post.as_ref()?;
            let lines = last.alerts.iter().map(|a| Line { red: true, ..Line::of_toolpath(a.clone(), None, None) }).collect();
            Some((tr!("ui.cam.warnings.title", name = &last.name).to_string(), lines))
        }
        Of::Setup(id) => {
            let at = app.session.doc.manufacture.setups.iter().position(|s| s.id == *id)?;
            let m = &app.session.doc.manufacture;
            let name = &crate::manufacture_versions::named(m, &m.setups[at]);
            let mut lines = crate::manufacture_window::setup_warnings(app, ctx).get(at).cloned().unwrap_or_default();
            let mut own: Vec<(String, Line)> = Vec::new();
            for op in app.session.doc.manufacture.setups[at].operations.iter().filter(|o| !o.suppressed) {
                let too_long = solidcraft_engine::doc::manufacture::model::TOO_LONG;
                let its = crate::manufacture_toolpath_view::warning_lines(app, &op.id).into_iter().filter(|l| l.red || l.text.starts_with(too_long));
                own.extend(its.map(|l| (op.name.clone(), l)));
            }
            lines.extend(once_for_all(own));
            // What a toolpath says itself the check says again: it stands here once.
            let again = crate::manufacture_actions::said_themselves(app, id);
            lines.extend(crate::manufacture_actions::found_lines(app, id).into_iter().filter(|l| l.red && !again.contains(&l.text)));
            Some((tr!("ui.cam.warnings.title", name = name).to_string(), lines))
        }
        Of::Fixtures => {
            let (setup, _) = crate::manufacture_fixture_view::shown_setup(app).filter(|(s, _)| !s.workholding.is_empty())?;
            Some((
                tr!("ui.cam.warnings.title", name = &crate::manufacture_versions::named(&app.session.doc.manufacture, &setup)).to_string(),
                crate::manufacture_fixture_view::noted(ctx),
            ))
        }
        Of::Draft => {
            let draft = ctx.data(|d| d.get_temp::<Draft>(draft_id())).filter(|d| ctx.cumulative_pass_nr().saturating_sub(d.pass) <= 2)?;
            Some((tr!("ui.cam.warnings.title", name = &draft.name).to_string(), draft.lines.to_vec()))
        }
    }
}

/// The toolpaths' own lines for their setup's list, each with its toolpath's name: what several say
/// in the same words, like a fixture that can't be read, is one line that names them all.
fn once_for_all(own: Vec<(String, Line)>) -> Vec<Line> {
    let mut said: Vec<(Vec<String>, Line)> = Vec::new();
    for (name, line) in own {
        match said.iter_mut().find(|(_, l)| l.text == line.text && l.red == line.red) {
            Some((names, l)) => {
                if !names.contains(&name) {
                    names.push(name);
                    // Of several, no one place stands for it.
                    l.at = None;
                }
            }
            None => said.push((vec![name], line)),
        }
    }
    said.into_iter().map(|(names, l)| Line { red: l.red, ..Line::of_toolpath(format!("{}: {}", names.join(", "), l.text), l.size, l.at) }).collect()
}

/// Where the list of a form in `form` opens: beside it, on the side with more room, so it never
/// covers the boxes it is about.
fn beside(form: egui::Rect, window: egui::Rect) -> (egui::Align2, egui::Pos2) {
    let gap = solidcraft_theme::Tokens::get().space_16;
    if form.left() - window.left() >= window.right() - form.right() {
        (egui::Align2::RIGHT_TOP, egui::pos2(form.left() - gap, form.top()))
    } else {
        (egui::Align2::LEFT_TOP, egui::pos2(form.right() + gap, form.top()))
    }
}

fn draw(app: &mut SolveApp, ctx: &egui::Context, mut popup: Popup) {
    let Some((title, lines)) = contents(app, ctx, &popup.of) else {
        close(ctx);
        return;
    };
    let (quiet, lines): (Vec<Line>, Vec<Line>) = lines.into_iter().partition(|l| l.quiet && !l.red);
    let groups = fold(lines);
    if popup.reveal > 0 {
        let folded = groups.iter().filter(|g| g.lines.len() > 1 && g.lines.iter().any(|l| l.mark.is_some() && l.mark == popup.spot));
        popup.open.extend(folded.map(|g| g.key.clone()));
        ctx.request_repaint();
    }
    let clicked = Clicked { mark: popup.spot, reveal: popup.reveal > 0 };
    popup.reveal = popup.reveal.saturating_sub(1);
    let mut go = None;
    let form = ctx.data(|d| d.get_temp::<Draft>(draft_id())).filter(|_| popup.of == Of::Draft).map(|d| d.form);
    let (pivot, at) = form.map_or_else(|| crate::shell::floating_editor_anchor(app, ctx), |form| beside(form, ctx.content_rect()));
    // `valid` is false so that Enter, which saves the open form, does nothing here.
    let (closed, action) = ui_kit::Window::new(popup.card, "warning", &title)
        .label_icons(crate::manufacture_label_icons::for_label)
        .placed(pivot, at)
        .actions("", tr!("ui.close"), None)
        .show(ctx, false, |ui| {
            if groups.is_empty() {
                ui_kit::status_line(ui, tr!("ui.cam.warnings.none"), ui_kit::StatusTone::Dim);
            }
            egui::ScrollArea::vertical().id_salt("cam_warnings_list").max_height(ui_kit::row_height() * LIST_ROWS).auto_shrink([false, true]).show(
                ui,
                |ui| {
                    let mut first = clicked;
                    for (i, g) in groups.iter().enumerate() {
                        if let Some(at) = group_rows(ui, i, g, &mut popup.open, &mut first) {
                            go = Some(at);
                        }
                    }
                    go = details(ui, groups.len(), quiet, groups.is_empty(), &mut popup.open).or(go);
                },
            );
        });
    if closed || action == ui_kit::Action::Cancel {
        close(ctx);
        return;
    }
    if let Some(at) = go {
        popup.spot = Some(at);
        app.frame_bounds(crate::manufacture_actions::hit_view(at));
    }
    ctx.data_mut(|d| d.insert_temp(popup_id(), popup));
}

/// Set while the Details under a list are not as they first show.
const DETAILS: &str = "details";

/// What is normal for this toolpath, under one gray line that opens it: there for whoever looks.
/// Closed under warnings, `first_open` where there is nothing else to see.
/// `from` is how many groups stand over it. The place asked for, when one was clicked.
fn details(ui: &mut egui::Ui, from: usize, quiet: Vec<Line>, first_open: bool, open: &mut BTreeSet<String>) -> Option<[f64; 3]> {
    if quiet.is_empty() {
        return None;
    }
    let shown = first_open != open.contains(DETAILS);
    let mut toggle = false;
    ui.horizontal(|ui| {
        let words = if shown { tr!("ui.cam.warnings.fold") } else { tr!("ui.cam.warnings.list_all") };
        let button = ui_kit::button(ui, words, ui_kit::Button::Small);
        crate::scenario::publish_target("cam:warnings-details", button.rect);
        let words = tr!("ui.cam.warnings.details", count = &quiet.len().to_string());
        toggle = button.clicked() | clicked(ui, &words, ui_kit::StatusTone::Dim, tr!("ui.cam.warnings.details_tip")).0;
    });
    if toggle && !open.remove(DETAILS) {
        open.insert(DETAILS.to_string());
    }
    if !shown {
        return None;
    }
    let mut go = None;
    ui.indent("cam_warnings_details", |ui| {
        for (i, g) in fold(quiet).iter().enumerate() {
            go = group_rows(ui, from + i, g, open, &mut Clicked { mark: None, reveal: false }).or(go);
        }
    });
    go
}

/// The mark whose lines stand out in the list, and whether the next of them is still to be scrolled to.
#[derive(Clone, Copy)]
struct Clicked {
    mark: Option<[f64; 3]>,
    reveal: bool,
}

/// One folded line and, when open, the lines in it. The place asked for, when one was clicked.
fn group_rows(ui: &mut egui::Ui, i: usize, group: &Group, open: &mut BTreeSet<String>, shown: &mut Clicked) -> Option<[f64; 3]> {
    let first = group.lines.first()?;
    if group.lines.len() == 1 {
        return line_row(ui, first, shown);
    }
    let is_open = open.contains(&group.key);
    let mut toggle = false;
    ui.horizontal(|ui| {
        let words = if is_open { tr!("ui.cam.warnings.fold") } else { tr!("ui.cam.warnings.list_all") };
        let button = ui_kit::button(ui, words, ui_kit::Button::Small);
        crate::scenario::publish_target(&format!("cam:warnings-fold:{i}"), button.rect);
        toggle = button.clicked() | clicked(ui, &title(group, is_open), first.tone(), tr!("ui.cam.warnings.list_tip")).0;
    });
    if toggle && !open.remove(&group.key) {
        open.insert(group.key.clone());
    }
    if !is_open {
        return None;
    }
    let mut go = None;
    ui.indent(("cam_warnings_group", i), |ui| {
        for line in &group.lines {
            go = line_row(ui, line, shown).or(go);
        }
    });
    go
}

/// One line; the place it names, when it was clicked. The line of the mark shown in the view stands
/// out, and is scrolled to when that mark was just clicked.
fn line_row(ui: &mut egui::Ui, line: &Line, shown: &mut Clicked) -> Option<[f64; 3]> {
    let lit = line.mark.is_some() && line.mark == shown.mark;
    let behind = ui.painter().add(egui::Shape::Noop);
    let row = ui.scope(|ui| {
        let Some(at) = line.at else {
            ui_kit::status_line(ui, &line.text, line.tone());
            return None;
        };
        let mut go = false;
        ui.horizontal(|ui| {
            let button = ui_kit::button(ui, tr!("manufacture.output.show_hit"), ui_kit::Button::Small);
            go = button.clicked() | clicked(ui, &line.text, line.tone(), tr!("ui.cam.warnings.show_tip")).0;
        });
        go.then_some(at)
    });
    if lit {
        let t = solidcraft_theme::Tokens::get();
        let rect = row.response.rect;
        ui.painter().set(behind, egui::Shape::rect_stroke(rect, t.control_radius, egui::Stroke::new(1.0, t.accent), egui::StrokeKind::Outside));
        solidcraft_ui_registry::publish_rect("cam:warnings-shown", rect);
        if std::mem::take(&mut shown.reveal) {
            ui.scroll_to_rect(rect, Some(egui::Align::Center));
        }
    }
    row.inner
}

#[cfg(test)]
#[path = "manufacture_warnings_tests.rs"]
mod tests;
