//! The shop's speeds and feeds on the operation and tool forms (George, 2026-12-22): what the
//! shop's own table gives for a tool, material and operation type, as `cam.feeds.suggest` answers.
//! A new operation starts at those values; each box says where its value came from, and one the
//! person typed over has a button to go back. Shown in the design's unit.

use std::sync::{Arc, OnceLock};

use serde_json::{Value, json};
use solidcraft_engine::Session;
use solidcraft_engine::doc::Document;
use solidcraft_engine::doc::manufacture::Manufacture;
use solidcraft_engine::doc::manufacture::model::{FeedField, Tool, ToolKind};

use crate::{SolveApp, length_input, ui_kit};

/// The boxes the table can fill, in the order [`ShopFeeds::values`] keeps them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ShopField {
    Rpm,
    CuttingFeed,
    PlungeFeed,
    Stepdown,
    /// The stepover, or an adaptive operation's optimal load.
    Stepover,
}

impl ShopField {
    pub(crate) const ALL: [ShopField; 5] = [ShopField::Rpm, ShopField::CuttingFeed, ShopField::PlungeFeed, ShopField::Stepdown, ShopField::Stepover];

    pub(crate) fn of(field: FeedField) -> ShopField {
        match field {
            FeedField::SpindleRpm => ShopField::Rpm,
            FeedField::CuttingFeed => ShopField::CuttingFeed,
            FeedField::PlungeFeed => ShopField::PlungeFeed,
            FeedField::Stepdown => ShopField::Stepdown,
            FeedField::Stepover => ShopField::Stepover,
        }
    }

    /// The field's name in the commands.
    pub(crate) fn key(self) -> &'static str {
        match self {
            ShopField::Rpm => "spindle_rpm",
            ShopField::CuttingFeed => "cutting_feed",
            ShopField::PlungeFeed => "plunge_feed",
            ShopField::Stepdown => "stepdown",
            ShopField::Stepover => "stepover",
        }
    }
}

/// Where a value came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Source {
    /// The table has this tool size in this material.
    ShopTable,
    /// The table's nearest size, scaled to this tool.
    NearestSize,
    /// The table has nothing for it: the tool's own speeds and feeds.
    ToolPreset,
    /// Worked out from the shop's materials file for the material and what the tool is made of.
    MaterialsFile,
    /// Nor has the tool: the app's own starting value.
    BuiltIn,
}

impl Source {
    /// Whether the number is the shop table's, for this size or a near one.
    fn is_table(self) -> bool {
        matches!(self, Source::ShopTable | Source::NearestSize)
    }
}

/// Whether the shop's folder could be read for an answer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Folder {
    #[default]
    Read,
    /// No tool library folder is set in Preferences.
    NotSet,
    /// It is set, but it isn't there now or doesn't answer.
    Unreachable,
}

/// The table row behind a value; what the answer leaves out is not shown.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Why {
    kind: Option<ToolKind>,
    /// The row's tool diameter, mm.
    diameter: Option<f64>,
    material: Option<String>,
    /// How many of the shop's parts the row came from.
    parts: Option<u64>,
    /// What became of the row's speed for a tool of high-speed steel, or one whose record doesn't say.
    hold: Option<Hold>,
    /// The speed typed on the form that the feed was moved to, as shown; `None` at the answer's own.
    pub(crate) moved_to: Option<String>,
    /// Whether the shop had its say: a value of the tool's or the app's own names the reason.
    folder: Folder,
}

/// The table's speeds are for carbide: what was done with one for a slower tool.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Hold {
    Hss,
    Cobalt,
    /// No speed is known to hold it to.
    NotKnown,
    /// The tool's record doesn't say what it is made of.
    NotSaid,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ShopValue {
    /// Rev/min, mm/min or mm.
    pub value: f64,
    pub from: Source,
    pub why: Why,
}

/// One answer of `cam.feeds.suggest`.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct ShopFeeds {
    pub material: Option<String>,
    /// m/min.
    pub surface_speed: Option<f64>,
    /// mm for each turn.
    pub feed_per_rev: Option<f64>,
    folder: Folder,
    values: [Option<ShopValue>; 5],
}

fn positive(v: &Value) -> Option<f64> {
    v.as_f64().filter(|v| v.is_finite() && *v > 0.0)
}

fn words(v: &Value) -> Option<String> {
    v.as_str().map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned)
}

/// The table's word for a tool type, as the type this build has a (translated) name for.
fn tool_kind(word: &str) -> Option<ToolKind> {
    Some(match word {
        "end mill" => ToolKind::FlatEndMill,
        "ball mill" => ToolKind::BallEndMill,
        "face mill" => ToolKind::FaceMill,
        "chamfer mill" => ToolKind::ChamferMill,
        "dovetail mill" => ToolKind::DovetailMill,
        "slot mill" => ToolKind::SlotMill,
        "drill" => ToolKind::Drill,
        "reamer" => ToolKind::Reamer,
        "boring bar" => ToolKind::BoringBar,
        "thread mill" => ToolKind::ThreadMill,
        "tap" => ToolKind::Tap,
        _ => return None,
    })
}

impl ShopFeeds {
    /// The command's answer. A value that is missing, not a positive number, or from a source
    /// this build doesn't know is left out rather than shown as the shop's.
    pub(crate) fn read(answer: &Value) -> ShopFeeds {
        let folder = match answer["folder"].as_str() {
            Some("not_set") => Folder::NotSet,
            Some("unreachable") => Folder::Unreachable,
            _ => Folder::Read,
        };
        let value = |field: ShopField| {
            let v = answer["values"].as_array()?.iter().find(|v| v["field"] == field.key())?;
            let from = match v["from"]["kind"].as_str()? {
                "shop_row" => Source::ShopTable,
                "nearest_diameter" => Source::NearestSize,
                "tool_preset" => Source::ToolPreset,
                "materials_file" => Source::MaterialsFile,
                "built_in" => Source::BuiltIn,
                _ => return None,
            };
            let why = &v["why"];
            let why = Why {
                kind: why["tool_kind"].as_str().and_then(tool_kind),
                diameter: positive(&why["diameter"]),
                material: words(&why["material"]).or_else(|| words(&v["from"]["material"])),
                parts: why["parts"].as_u64().filter(|n| *n > 0),
                hold: match why["held"].as_str() {
                    Some("hss") => Some(Hold::Hss),
                    Some("cobalt") => Some(Hold::Cobalt),
                    Some("not_known") => Some(Hold::NotKnown),
                    Some("not_said") => Some(Hold::NotSaid),
                    _ => None,
                },
                moved_to: None,
                folder,
            };
            Some(ShopValue { value: positive(&v["value"])?, from, why })
        };
        ShopFeeds {
            material: words(&answer["material_group"]),
            surface_speed: positive(&answer["surface_speed"]),
            feed_per_rev: positive(&answer["feed_per_rev"]),
            folder,
            values: ShopField::ALL.map(value),
        }
    }

    /// The answer for a folder that is set but didn't answer in time.
    fn unreachable(mut self) -> ShopFeeds {
        self.folder = Folder::Unreachable;
        for v in self.values.iter_mut().flatten() {
            v.why.folder = Folder::Unreachable;
        }
        self
    }

    pub(crate) fn value(&self, field: ShopField) -> Option<&ShopValue> {
        ShopField::ALL.iter().position(|f| *f == field).and_then(|i| self.values.get(i)).and_then(Option::as_ref)
    }
}

/// What an answer was asked for: asked again only when one of these changes.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Asked {
    /// The tool library folder, where the table is.
    folder: String,
    setup: String,
    /// The setup's material, the job's words for it, and its machine (its top speed).
    material: [Option<String>; 3],
    strategy: Option<&'static str>,
    tool: Tool,
}

/// The last answer and what it was asked for, and the question being asked now.
#[derive(Clone, Debug, Default)]
pub(crate) struct Held {
    asked: Option<Asked>,
    answer: Option<ShopFeeds>,
    /// The values shown for the same question until the shop's folder answered it.
    before: Option<ShopFeeds>,
    waiting: Option<Waiting>,
    /// When the folder was last asked.
    tried: Option<web_time::Instant>,
}

/// A question on its way: a thread puts the answer in `slot`, `None` when there is none.
#[derive(Clone, Debug)]
struct Waiting {
    asked: Asked,
    slot: Arc<OnceLock<Option<ShopFeeds>>>,
    since: web_time::Instant,
}

/// How long a question may take before the form says it is reading the shop's table.
const SAY_READING: std::time::Duration = std::time::Duration::from_millis(400);

/// How long the form waits for the shared drive before it fills in without it.
pub(crate) const GIVE_UP: std::time::Duration = std::time::Duration::from_secs(3);

/// How often a folder that can't be reached is tried again while the form is open.
const TRY_AGAIN: std::time::Duration = std::time::Duration::from_secs(10);

/// The most questions on their way at once, over every form: a drive that hangs keeps its thread,
/// and opening more forms must not add one each.
#[cfg(not(target_arch = "wasm32"))]
const MOST_WAITING: usize = 4;

#[cfg(not(target_arch = "wasm32"))]
static WAITING: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

impl Held {
    /// The shop's folder is set and can't be reached, so nothing shown is the shop's.
    pub(crate) fn unreachable(&self) -> bool {
        self.answer.as_ref().is_some_and(|a| a.folder == Folder::Unreachable)
    }

    /// Whether the answer took the place of values shown while the folder was away.
    pub(crate) fn came_back(&self) -> bool {
        self.before.is_some()
    }

    /// Whether the answer that just came may go in `field`'s box: over values shown while the
    /// folder was away, only where one of the app's own stood (Verify Vera, 2026-12-23).
    pub(crate) fn may_fill(&self, field: ShopField) -> bool {
        self.before.as_ref().and_then(|b| b.value(field)).is_none_or(|v| v.from == Source::BuiltIn)
    }

    pub(crate) fn answer(&self) -> Option<&ShopFeeds> {
        self.answer.as_ref()
    }

    /// The table is taking long enough to say so (a slow shared drive).
    pub(crate) fn reading(&self) -> bool {
        self.answer.is_none() && self.waiting.as_ref().is_some_and(|w| w.since.elapsed() > SAY_READING)
    }

    /// The folder the answer came from or, with [`Held::unreachable`], should have; `None` when
    /// there is no answer.
    pub(crate) fn folder(&self) -> Option<&str> {
        self.answer.as_ref().and(self.asked.as_ref()).map(|a| a.folder.as_str())
    }

    /// Fill in from the tool's own speeds or the app's, reading nothing from the drive.
    fn without_the_folder(&mut self, program: &Arc<Manufacture>, asked: Asked) {
        self.answer = suggested(program.clone(), &asked, "").map(ShopFeeds::unreachable);
        (self.asked, self.before) = (Some(asked), None);
    }

    #[cfg(test)]
    pub(crate) fn set_answer(&mut self, answer: ShopFeeds) {
        self.answer = Some(answer);
    }
}

/// Whether the shop's folder can be reached, asked beside the window while a form that will use it
/// on OK is open. The same look reads its speeds and feeds when they changed, so OK fills from that
/// reading (`feeds_folder_as_read`) and a slow or hanging drive never holds the window.
#[derive(Clone, Debug, Default)]
pub(crate) struct Reach {
    folder: String,
    /// The last answer.
    there: Option<bool>,
    asked: Option<web_time::Instant>,
    waiting: Option<Arc<OnceLock<bool>>>,
}

impl Reach {
    /// Whether `folder` is out of reach, as far as is known now: asked again every [`TRY_AGAIN`].
    /// Not answered yet, or not for [`GIVE_UP`], counts as out of reach. Without `ctx` (and in the
    /// browser) it is looked at here.
    pub(crate) fn away(&mut self, ctx: Option<&egui::Context>, folder: &str) -> bool {
        if self.folder != folder {
            *self = Reach { folder: folder.to_owned(), ..Reach::default() };
        }
        if let Some(there) = self.waiting.as_ref().and_then(|w| w.get().copied()) {
            (self.there, self.waiting) = (Some(there), None);
        }
        let since = self.asked.map(|t| t.elapsed());
        if self.waiting.is_some() {
            if since.is_some_and(|t| t > GIVE_UP) {
                self.there = None;
            }
        } else if since.is_none_or(|t| t > TRY_AGAIN) {
            self.asked = Some(web_time::Instant::now());
            #[cfg(not(target_arch = "wasm32"))]
            if let Some(ctx) = ctx.cloned() {
                let folder = folder.to_owned();
                self.waiting = beside(&ctx, move || solidcraft_engine::cmd::keep_shop_feeds(&folder));
                if self.waiting.is_none() {
                    self.there = None;
                }
                return self.there != Some(true);
            }
            #[cfg(target_arch = "wasm32")]
            let _ = ctx;
            self.there = Some(solidcraft_engine::cmd::keep_shop_feeds(folder));
        }
        self.there != Some(true)
    }
}

/// Runs `ask` on a thread of its own and wakes the form with its answer; `None` when
/// [`MOST_WAITING`] are still out, or no thread starts. A panic answers `T::default()`.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn beside<T: Default + Send + Sync + 'static>(ctx: &egui::Context, ask: impl FnOnce() -> T + Send + 'static) -> Option<Arc<OnceLock<T>>> {
    use std::sync::atomic::Ordering;
    if WAITING.fetch_add(1, Ordering::SeqCst) >= MOST_WAITING {
        WAITING.fetch_sub(1, Ordering::SeqCst);
        return None;
    }
    let slot = Arc::new(OnceLock::new());
    let (put, ctx) = (Arc::clone(&slot), ctx.clone());
    let started = std::thread::Builder::new().name("shop speeds and feeds".into()).spawn(move || {
        let answer = std::panic::catch_unwind(std::panic::AssertUnwindSafe(ask)).unwrap_or_default();
        let _ = put.set(answer);
        WAITING.fetch_sub(1, Ordering::SeqCst);
        ctx.request_repaint();
    });
    if started.is_err() {
        WAITING.fetch_sub(1, Ordering::SeqCst);
        return None;
    }
    Some(slot)
}

/// `tool` without what the table doesn't look at, so typing a name or number in the tool form
/// asks nothing.
fn sized(tool: &Tool) -> Tool {
    Tool { number: 0, length_offset: 0, diameter_offset: 0, source: None, description: String::new(), ..tool.clone() }
}

/// Ask for `tool` in `setup`, once each time something the answer depends on changes. The table is
/// on the shared drive, so it is read beside the window: with `ctx`, a thread asks and wakes the
/// form (one question at a time, the newest next); without it (and in the browser) the answer is
/// there at once. Returns whether a new answer for these values came in. With no folder set, or
/// one that is gone or doesn't answer in [`GIVE_UP`], the answer is the tool's own speeds or the
/// app's, marked so, and a folder that is away is tried again every [`TRY_AGAIN`].
pub(crate) fn read_once(
    app: &SolveApp,
    ctx: Option<&egui::Context>,
    held: &mut Held,
    setup: &str,
    strategy: Option<&'static str>,
    tool: &Tool,
) -> bool {
    let program = &app.session.doc.manufacture;
    let folder = app.preferences.cam_tool_library.trim().to_owned();
    let material = program.setup(setup).map(|s| [s.material.clone(), s.material_text.clone(), s.machine.clone()]).unwrap_or_default();
    let asked = Asked { folder, setup: setup.to_owned(), material, strategy, tool: sized(tool) };
    let mut came = false;
    let mut again = false;
    if let Some(w) = held.waiting.take() {
        let Some(answer) = w.slot.get().cloned() else {
            let stuck = w.since.elapsed() > GIVE_UP;
            held.waiting = Some(w);
            if !stuck {
                if let Some(ctx) = ctx {
                    ctx.request_repaint_after(SAY_READING);
                }
                return false;
            }
            // The thread that hangs keeps waiting, alone, and wakes the form when it is through.
            if held.asked.as_ref() == Some(&asked) && held.answer.is_some() {
                return false;
            }
            held.without_the_folder(program, asked);
            return true;
        };
        if w.asked == asked && held.asked.as_ref() == Some(&asked) && held.unreachable() {
            // The folder that was away: the values shown stay unless it is back.
            if answer.as_ref().is_some_and(|a| a.folder == Folder::Read) {
                held.before = std::mem::replace(&mut held.answer, answer);
                came = true;
            }
        } else if w.asked == asked || !held.unreachable() {
            came = w.asked == asked;
            (held.asked, held.answer, held.before) = (Some(w.asked), answer, None);
        } else {
            // It answered for an older question; the one on the form can be asked now.
            again = true;
        }
    }
    if held.asked.as_ref() == Some(&asked) && !again {
        let away = held.unreachable();
        if !away || held.tried.is_some_and(|t| t.elapsed() < TRY_AGAIN) {
            if let Some(ctx) = ctx.filter(|_| away) {
                ctx.request_repaint_after(TRY_AGAIN);
            }
            return came;
        }
    }
    held.tried = Some(web_time::Instant::now());
    // Only the program is read, so the question needs no design.
    let question = asked.clone();
    let on_disk = !asked.folder.is_empty();
    let copy = program.clone();
    let ask = move || suggested(copy, &question, &question.folder);
    #[cfg(not(target_arch = "wasm32"))]
    if let Some(ctx) = ctx.filter(|_| on_disk) {
        let new = held.asked.as_ref() != Some(&asked);
        let Some(slot) = beside(ctx, ask) else {
            ctx.request_repaint_after(TRY_AGAIN);
            if new {
                held.without_the_folder(program, asked);
            }
            return new;
        };
        // The last answer was for something else: nothing is marked as the shop's until this one is
        // in. The same question asked again keeps what is shown.
        if new {
            held.answer = None;
        }
        held.waiting = Some(Waiting { asked, slot, since: web_time::Instant::now() });
        return false;
    }
    #[cfg(target_arch = "wasm32")]
    let _ = (ctx, on_disk);
    let answer = ask();
    let same = held.asked.as_ref() == Some(&asked) && held.unreachable();
    if same && answer.as_ref().is_none_or(|a| a.folder != Folder::Read) {
        return came;
    }
    held.before = held.answer.take().filter(|_| same);
    (held.asked, held.answer) = (Some(asked), answer);
    true
}

/// What `cam.feeds.suggest` gives for the question, read from `folder`.
fn suggested(program: Arc<Manufacture>, asked: &Asked, folder: &str) -> Option<ShopFeeds> {
    let mut p = json!({"folder": folder, "setup": asked.setup, "tool": asked.tool});
    if let (Some(word), Some(p)) = (asked.strategy, p.as_object_mut()) {
        p.insert("strategy".into(), json!(word));
    }
    let mut s = Session::default();
    s.doc_mut().manufacture = program;
    s.execute("cam.feeds.suggest", &p).ok().map(|v| ShopFeeds::read(&v))
}

/// The hover: where the value came from, then the table row's tool, size, material and parts.
pub(crate) fn why_text(doc: &Document, v: &ShopValue) -> String {
    let source = match v.from {
        Source::ShopTable => tr!("ui.cam_shop_feeds_table"),
        Source::NearestSize => tr!("ui.cam_shop_feeds_nearest"),
        Source::ToolPreset => tr!("ui.cam_shop_feeds_preset"),
        Source::MaterialsFile => tr!("ui.cam_shop_feeds_materials"),
        Source::BuiltIn => tr!("ui.cam_shop_feeds_built_in"),
    };
    let mut lines = vec![source.to_string()];
    let own = matches!(v.from, Source::ToolPreset | Source::BuiltIn);
    let size = v.why.diameter.map(|d| length_input::shown(doc, d));
    let tool = [v.why.kind.map(|k| crate::manufacture_tools::kind_label(k).to_string()), size];
    let row: Vec<String> = tool.into_iter().chain([v.why.material.clone()]).flatten().collect();
    if !row.is_empty() && !own {
        lines.push(row.join(" · "));
    }
    if let Some(n) = v.why.parts.filter(|_| !own) {
        lines.push(tr!("ui.cam_shop_feeds_parts", count = &n.to_string()).to_string());
    }
    if own {
        lines.push(
            match v.why.folder {
                Folder::Read => tr!("ui.cam_shop_feeds_no_row"),
                Folder::NotSet => tr!("ui.cam_shop_feeds_no_folder"),
                Folder::Unreachable => tr!("ui.cam_shop_feeds_unreachable"),
            }
            .to_string(),
        );
    }
    if let Some(hold) = v.why.hold {
        lines.push(
            match hold {
                Hold::Hss => tr!("ui.cam_shop_feeds_held_hss"),
                Hold::Cobalt => tr!("ui.cam_shop_feeds_held_cobalt"),
                Hold::NotKnown => tr!("ui.cam_shop_feeds_not_held"),
                Hold::NotSaid => tr!("ui.cam_shop_feeds_tool_material_blank"),
            }
            .to_string(),
        );
    }
    if let Some(rpm) = &v.why.moved_to {
        lines.push(tr!("ui.cam_shop_feeds_moved", rpm = rpm).to_string());
    }
    lines.join("\n")
}

/// A row for a box the table can fill: marked while the box holds the table's value (`shown`),
/// with a button to put it back once it doesn't. Returns whether Enter was accepted in the box
/// and whether the button was pressed (the caller puts the value back).
pub(crate) fn row(
    doc: &Document,
    ui: &mut egui::Ui,
    label: &str,
    text: &mut String,
    hint: &str,
    shop: Option<(&ShopValue, &str, bool)>,
) -> (bool, bool) {
    let Some((value, shown, holds)) = shop else { return ui_kit::marked_expr_row(ui, label, text, hint, None) };
    let why = why_text(doc, value);
    let (icon, tip) = match (holds, value.from) {
        (true, Source::ShopTable | Source::NearestSize | Source::MaterialsFile) => ("library", why),
        (true, Source::ToolPreset | Source::BuiltIn) => ("cam_tool", why),
        (false, Source::ShopTable | Source::NearestSize | Source::MaterialsFile) => {
            ("reset", format!("{}\n{why}", tr!("ui.cam_shop_feeds_use", value = shown)))
        }
        (false, Source::ToolPreset) => ("reset", format!("{}\n{why}", tr!("ui.cam_shop_feeds_use_preset", value = shown))),
        (false, Source::BuiltIn) => ("reset", format!("{}\n{why}", tr!("ui.cam_shop_feeds_use_built_in", value = shown))),
    };
    ui_kit::marked_expr_row(ui, label, text, hint, Some(ui_kit::RowMark { icon, tip: &tip, button: !holds }))
}

/// The table's surface speed and chip load for the tool being edited, under its own feeds: SFM
/// with IPT, or IPR for hole tools (`per_rev`), in the design's unit. Nothing when the table has
/// neither.
pub(crate) fn tool_rows(ui: &mut egui::Ui, doc: &Document, feeds: &ShopFeeds, flutes: u32, per_rev: bool) {
    // The tool's own numbers are in the boxes above and built-in ones are not the shop's, so
    // neither is shown here.
    let Some(value) = [ShopField::Rpm, ShopField::CuttingFeed].iter().filter_map(|f| feeds.value(*f)).find(|v| v.from.is_table()) else {
        return;
    };
    let inch = length_input::unit(doc) == "in";
    let (len, surf) = if inch { (25.4, 0.3048) } else { (1.0, 1.0) };
    let speed = feeds.surface_speed.map(|s| {
        let unit = if inch { tr!("ui.cam_feeds_sfm") } else { tr!("ui.cam_feeds_m_min") };
        (unit, trimmed(s / surf, 0))
    });
    let load = feeds.feed_per_rev.and_then(|f| {
        let places = if inch { 5 } else { 4 };
        let per_tooth = f / f64::from(flutes.max(1)) / len;
        match (per_rev, inch) {
            (true, true) => Some((tr!("ui.cam_feeds_ipr"), trimmed(f / len, places))),
            (true, false) => Some((tr!("ui.cam_feeds_mm_rev"), trimmed(f / len, places))),
            (false, _) if flutes == 0 => None,
            (false, true) => Some((tr!("ui.cam_feeds_ipt"), trimmed(per_tooth, places))),
            (false, false) => Some((tr!("ui.cam_feeds_mm_tooth"), trimmed(per_tooth, places))),
        }
    });
    if speed.is_none() && load.is_none() {
        return;
    }
    let heading = match &feeds.material {
        Some(m) => tr!("ui.cam_shop_feeds_heading_material", material = m).to_string(),
        None => tr!("ui.cam_shop_feeds_heading").to_string(),
    };
    ui_kit::text(ui, &heading, ui_kit::Text::Note("cam_tool_shop_feeds"));
    let why = why_text(doc, value);
    ui_kit::with_row_label_tooltip(ui, &why, |ui| {
        for (label, text) in [speed, load].into_iter().flatten() {
            ui_kit::value_row(ui, label, &text);
        }
    });
}

fn trimmed(v: f64, places: usize) -> String {
    let s = format!("{v:.places$}");
    if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.').to_owned() } else { s }
}

#[cfg(test)]
#[path = "manufacture_shop_feeds_tests.rs"]
mod tests;
