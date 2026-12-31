//! The shop's own speeds and feeds as an operation's starting values. The table (`shop-feeds.json`,
//! read by `cam-library`'s [`shop_feeds`]) stays in the shop's tool library folder; nothing here
//! needs it: with no table, or one that can't be read, the values come from the tool's preset or
//! the built-in starting numbers, and each says so.
//!
//! `cam.feeds.suggest` answers what the table would give. `cam.operation.create`,
//! `cam.operation.update` and `cam.setup.update` fill it in when their call names the folder, only
//! over values nobody typed ([`Operation::feeds_filled`] is the list of the filled ones).

use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime};

use model::{FeedField, FeedFrom, FeedsSource, FilledFeed, Operation, OperationKind, Setup, Strategy, Tool};
use serde_json::{Value, json};
use solidcraft_cam_library::common;
use solidcraft_cam_library::feeds::preset_for;
use solidcraft_cam_library::materials::{self, Material, Materials, ToolMaterial};
use solidcraft_cam_library::shop_feeds::{self, ChipIs, Given, Hold, Query, Suggestion, Table};
use solidcraft_doc::manufacture::{self as mfg, Manufacture, model};

use super::CommandSpec;
use super::manufacture_heights::passes_mut;
use super::manufacture_materials::MATERIALS_FILE;
use crate::params::bad;
use crate::schema::manufacture::FillField;
use crate::schema::manufacture_feeds::*;
use crate::schema::{TypedContract, output_schema_for};
use crate::{Result, Session};

const SUGGEST: TypedContract<FeedsSuggestParams> = TypedContract::new();

pub static COMMANDS: &[CommandSpec] = &[CommandSpec::new("cam.feeds.suggest", "Shop Speeds and Feeds", crate::checked!("cam.feeds.suggest", ask))
    .icon("list")
    .contract(&SUGGEST)
    .output(output_schema_for::<FeedsSuggested>)
    .noundo()
    .read_only()
    .doc_only()
    .params("folder?: the folder holding shop-feeds.json (none, or one that can't be reached: the tool's own or built-in values); operation?: id; or setup: id, tool: id or whole tool, strategy?: tag → material_group, band, tool_kind, cut, values: [{field, value, from, why?}], surface_speed m/min, chip mm, chip_is, feed_per_rev mm, folder: read|not_set|unreachable, notes: [text]")];

/// Said where the table's stepdown is more than the tool can cut level under level.
const STEPDOWN_IN_FLUTES: &str = "the stepdown is held to the tool's flute length";
const STEPDOWN_OVER_FOOT: &str = "the stepdown is held to keep the shank over the stock the tool's round end leaves along the walls at each depth";

const SPEEDS: [FeedField; 3] = [FeedField::SpindleRpm, FeedField::CuttingFeed, FeedField::PlungeFeed];

impl From<FillField> for FeedField {
    fn from(f: FillField) -> Self {
        match f {
            FillField::SpindleRpm => FeedField::SpindleRpm,
            FillField::CuttingFeed => FeedField::CuttingFeed,
            FillField::PlungeFeed => FeedField::PlungeFeed,
            FillField::Stepover => FeedField::Stepover,
            FillField::Stepdown => FeedField::Stepdown,
        }
    }
}

/// The shop's files as they read now. Never an error: without them, the values come from
/// elsewhere and say why.
pub(super) struct Shop {
    folder: FolderIs,
    table: std::result::Result<Table, String>,
    materials: Option<Materials>,
}

/// A file's change time and size; `None` when it isn't there.
type Stamp = Option<(Option<SystemTime>, u64)>;

/// Whether the shop's folder could be looked in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FolderIs {
    There,
    NotSet,
    Unreachable,
}

impl FolderIs {
    fn now(folder: &str) -> FolderIs {
        match folder.trim() {
            "" => FolderIs::NotSet,
            f if Path::new(f).is_dir() => FolderIs::There,
            _ => FolderIs::Unreachable,
        }
    }

    /// The answer's word for it.
    fn word(self) -> &'static str {
        match self {
            FolderIs::There => "read",
            FolderIs::NotSet => "not_set",
            FolderIs::Unreachable => "unreachable",
        }
    }

    /// Why a built-in value stands in for the shop's.
    fn why(self) -> Option<&'static str> {
        match self {
            FolderIs::There => None,
            FolderIs::NotSet => Some("no tool library folder is set"),
            FolderIs::Unreachable => Some("the shop's folder can't be reached"),
        }
    }
}

/// Whether to look in the shop's folder before filling from it. It is on a shared drive, and the
/// look alone can take a second.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Look {
    /// See first whether its files changed.
    Now,
    /// The caller shows the values as last read: from that reading, without looking again.
    AsRead,
    /// The caller found it out of reach and shows what stands in for the shop's values: worked out
    /// without looking (a drive that hangs would hold the window).
    Away,
}

impl Look {
    /// From a call's `feeds_folder_away` and `feeds_folder_as_read`.
    pub(super) fn of(away: bool, as_read: bool) -> Look {
        match (away, as_read) {
            (true, _) => Look::Away,
            (false, true) => Look::AsRead,
            (false, false) => Look::Now,
        }
    }
}

/// The folder and its two files as they were when read.
type Stamps = (FolderIs, [Stamp; 2]);

/// The last folder read, kept so a form that asks as someone types does not read the shared drive
/// each time.
struct Kept {
    folder: String,
    checked: web_time::Instant,
    stamps: Stamps,
    shop: Arc<Shop>,
}

static KEPT: Mutex<Option<Kept>> = Mutex::new(None);

/// How long an answer to a question may be old before the files are looked at again.
const LOOK_AGAIN: Duration = Duration::from_secs(2);

fn stamps(folder: &str) -> Stamps {
    let is = FolderIs::now(folder);
    if is != FolderIs::There {
        return (is, [None, None]);
    }
    let files = [shop_feeds::FILE, MATERIALS_FILE].map(|name| {
        let m = std::fs::metadata(Path::new(folder).join(name)).ok()?;
        Some((m.modified().ok(), m.len()))
    });
    (is, files)
}

/// The speeds and feeds table's group and hardness band for a material's words; `None` for one it
/// doesn't know.
#[must_use]
pub fn material_group(text: &str) -> Option<(&'static str, &'static str)> {
    shop_feeds::material_group(text)
}

/// Reads the shop's speeds and feeds in `folder` when they changed, and keeps them for a command
/// told `feeds_folder_as_read`; answers whether the folder could be reached. For a form to call
/// beside the window, so its Save never waits on a shared drive.
pub fn keep_shop_feeds(folder: &str) -> bool {
    Shop::kept(folder, true).folder == FolderIs::There
}

impl Shop {
    /// The folder's files, read again only when one of them changed. `now`: look whether they did,
    /// however lately they were looked at (what is filled in and saved is always the file's).
    pub(super) fn kept(folder: &str, now: bool) -> Arc<Shop> {
        let slot = || KEPT.lock().unwrap_or_else(PoisonError::into_inner);
        if !now && let Some(k) = slot().as_ref().filter(|k| k.folder == folder && k.checked.elapsed() < LOOK_AGAIN) {
            return k.shop.clone();
        }
        let stamps = stamps(folder);
        if let Some(k) = slot().as_mut().filter(|k| k.folder == folder && k.stamps == stamps) {
            k.checked = web_time::Instant::now();
            return k.shop.clone();
        }
        let shop = Arc::new(Shop::read(folder, stamps.0));
        *slot() = Some(Kept { folder: folder.to_string(), checked: web_time::Instant::now(), stamps, shop: shop.clone() });
        shop
    }

    /// The shop found by `look`.
    fn by(folder: &str, look: Look) -> Arc<Shop> {
        let as_read = || KEPT.lock().unwrap_or_else(PoisonError::into_inner).as_ref().filter(|k| k.folder == folder).map(|k| k.shop.clone());
        match look {
            Look::Away => Arc::new(Shop::read(folder, FolderIs::Unreachable)),
            Look::AsRead => as_read().unwrap_or_else(|| Shop::kept(folder, true)),
            Look::Now => Shop::kept(folder, true),
        }
    }

    /// The shop to fill `fields` of an operation from, found by `look`. A folder found gone only now
    /// fills no number the call gives: a built-in one never takes the place of the shop's shown on
    /// the form just before. `speeds` and `steps`: whether the call gave those.
    pub(super) fn to_fill(folder: &str, look: Look, fields: &mut Vec<FeedField>, speeds: [bool; 3], steps: bool) -> Arc<Shop> {
        let shop = Shop::by(folder, look);
        if look != Look::Away && shop.folder == FolderIs::Unreachable {
            fields.retain(|f| match SPEEDS.iter().position(|s| s == f) {
                Some(i) => !speeds.get(i).copied().unwrap_or(false),
                None => !steps,
            });
        }
        shop
    }

    fn read(folder: &str, is: FolderIs) -> Shop {
        if let Some(why) = is.why() {
            return Shop { folder: is, table: Err(why.to_string()), materials: None };
        }
        let dir = Path::new(folder);
        let path = dir.join(shop_feeds::FILE);
        let table = if !path.exists() {
            Err("no shop speeds and feeds file in the tool library folder".to_string())
        } else {
            crate::slicer_icon::read_capped(&path, shop_feeds::MAX_FILE_BYTES as u64)
                .ok_or_else(|| "the shop speeds and feeds file can't be read".to_string())
                .and_then(|b| shop_feeds::read(&b))
        };
        let materials = crate::slicer_icon::read_capped(&dir.join(MATERIALS_FILE), materials::MAX_FILE_BYTES as u64)
            .and_then(|b| materials::read(&b).ok())
            .map(|r| r.materials);
        Shop { folder: is, table, materials }
    }

    /// The setup's material in the materials file: the one chosen, else the one the job's words name.
    fn listed(&self, setup: &Setup) -> Option<(&Material, &Materials)> {
        let all = self.materials.as_ref()?;
        let chosen = setup.material.as_deref().and_then(|id| common::of_shop(all, id));
        chosen.or_else(|| all.matching(setup.material_text.as_deref()?)).map(|m| (m, all))
    }

    /// The tool's preset to use where the table has no row: the one for the setup's material, else
    /// one for its group, else (`general`) the first that names no material. One made for another
    /// material is never taken.
    fn preset(&self, setup: &Setup, tool: &Tool, general: bool) -> Option<usize> {
        let usable = |p: &model::Preset| p.spindle_rpm > 0.0 && p.cutting_feed > 0.0 && p.plunge_feed > 0.0;
        let find = |want: &dyn Fn(&model::Preset) -> bool| tool.presets.iter().position(|p| usable(p) && want(p));
        if general {
            let says_nothing = |p: &model::Preset| p.material.as_deref().is_none_or(|t| t.trim().is_empty());
            let no_material = setup.material.is_none() && setup.material_text.is_none();
            return find(&|p| no_material || says_nothing(p));
        }
        let listed = self.listed(setup).and_then(|(m, _)| preset_for(tool, m));
        let group = self.material(setup);
        listed.and_then(|l| find(&|p| p == l)).or_else(|| {
            let group = group?;
            find(&|p| p.material.as_deref().and_then(shop_feeds::material_group).is_some_and(|(g, b)| g == group.0 && b == group.1))
        })
    }

    /// The table's group and band for the setup's material: from the job's own words for it, else
    /// the name and group it has in the materials file or the built-in list, else its id.
    fn material(&self, setup: &Setup) -> Option<(String, String)> {
        let shops = |id| self.materials.as_ref().and_then(|all| common::of_shop(all, id));
        let chosen = setup.material.as_deref().and_then(|id| shops(id).or_else(|| common::common().by_id(id)));
        [setup.material_text.as_deref(), chosen.map(|m| m.name.as_str()), chosen.map(|m| m.group.as_str()), setup.material.as_deref()]
            .into_iter()
            .flatten()
            .find_map(shop_feeds::material_group)
            .map(|(g, b)| (g.to_string(), b.to_string()))
    }

    fn suggest(&self, m: &Manufacture, setup: &Setup, tool: &Tool, cut: &str, down_walls: bool) -> Option<(Query, Suggestion, Option<usize>)> {
        let q = Query {
            material: self.material(setup),
            tool: shop_feeds::tool_words(tool.kind)?.to_string(),
            cut: cut.to_string(),
            diameter: tool.diameter,
            flutes: tool.flutes,
            made_of: shop_feeds::tool_material(tool),
            says: shop_feeds::record_says(tool),
            tap_pitch: (tool.kind == model::ToolKind::Tap).then_some(tool.thread_pitch).flatten(),
            max_rpm: setup.machine.as_deref().and_then(|id| m.machines.iter().find(|x| x.id == id)).map(|x| x.max_spindle_rpm),
        };
        let mut s = shop_feeds::suggest(self.table.as_ref().map_err(String::as_str), &q);
        // The table's depth is the shop's usual; this tool may be shorter than theirs.
        if let Some(d) = s.stepdown.as_mut() {
            let held = tool.hold_stepdown(d.value, down_walls);
            if held < d.value {
                d.value = held;
                s.notes.push(if held == tool.flute_length { STEPDOWN_IN_FLUTES } else { STEPDOWN_OVER_FOOT }.into());
            }
        }
        // With no row: the tool's own preset for the material, else the materials file's numbers,
        // else the tool's general preset, and the built-in ones only when there is nothing else.
        if !matches!(s.spindle_rpm.from, FeedFrom::BuiltIn { .. }) {
            return Some((q, s, None));
        }
        let mut preset = self.preset(setup, tool, false);
        if preset.is_none() {
            match self.listed(setup).and_then(|(x, all)| shop_feeds::from_materials(&s, tool, x, all, q.max_rpm)) {
                Some(worked_out) => s = worked_out,
                None => preset = self.preset(setup, tool, true),
            }
        }
        Some((q, s, preset))
    }
}

/// The setup's material in the table's groups, from the words saved with the job alone.
fn group_said(setup: &Setup) -> Option<&'static str> {
    let id = setup.material.as_deref();
    let common = id.and_then(|id| common::common().by_id(id));
    [setup.material_text.as_deref(), common.map(|m| m.name.as_str()), common.map(|m| m.group.as_str()), id]
        .into_iter()
        .flatten()
        .find_map(shop_feeds::material_group)
        .map(|(g, _)| g)
}

fn group_of(p: &model::Preset) -> Option<&'static str> {
    p.material.as_deref().and_then(shop_feeds::material_group).map(|(g, _)| g)
}

/// The preset a tool starts with in `setup` when nobody named one: the first for the setup's
/// material, else the first that doesn't name another, else its first. So a tool's aluminum
/// preset is never taken for steel beside one that fits.
#[must_use]
pub fn starting_preset(tool: &Tool, setup: Option<&Setup>) -> Option<usize> {
    let first = (!tool.presets.is_empty()).then_some(0);
    let Some(group) = setup.and_then(group_said) else { return first };
    let find = |want: &dyn Fn(&model::Preset) -> bool| tool.presets.iter().position(want);
    find(&|p| group_of(p) == Some(group)).or_else(|| find(&|p| group_of(p).is_none())).or(first)
}

/// How far over the held speed a filled one may be before it is said.
const FAST_BY: f64 = 1.10;

/// `toolpath` with a yellow line where its operation's speed was filled in from the shop's table
/// as for carbide and the tool's record says high-speed steel or cobalt, and one where it runs its
/// tool's aluminum preset in steel. Asked each time a toolpath is handed out: nothing it is made
/// from tells, and a job saved with such a speed keeps it until the speeds are filled in again.
pub(super) fn with_speed_findings(s: &Session, op_id: &str, toolpath: Arc<model::Toolpath>) -> Arc<model::Toolpath> {
    let m = &s.doc.manufacture;
    let of = |(si, oi): (usize, usize)| m.setups.get(si).and_then(|x| Some((x, x.operations.get(oi)?)));
    let Some((setup, op)) = m.find_operation(op_id).and_then(of) else { return toolpath };
    let Some(tool) = m.tool(&op.tool) else { return toolpath };
    let mut lines = Vec::new();
    let top = setup.machine.as_deref().and_then(|id| m.machines.iter().find(|x| x.id == id)).map(|x| x.max_spindle_rpm);
    let filled = op.feeds_filled.iter().find(|x| x.field == FeedField::SpindleRpm);
    if let Some((made_of, rpm)) = filled.and_then(|f| shop_feeds::held_rpm(tool, &f.from, top)).filter(|(_, r)| op.spindle_rpm > r * FAST_BY) {
        let made_of = if made_of == ToolMaterial::Cobalt { "cobalt" } else { "high-speed steel" };
        lines.push(format!(
            "The spindle speed filled in, {:.0} rpm, is a carbide speed and this tool is {made_of}: about {rpm:.0} rpm suits it. Fill the speeds in again, or type one",
            op.spindle_rpm
        ));
    }
    let preset = op.preset.and_then(|i| tool.presets.get(i));
    if preset.and_then(group_of) == Some("Aluminum") && matches!(group_said(setup), Some("Steel" | "Stainless steel")) {
        lines.push(
            "The speeds are from the tool's preset for aluminum, and this setup's material is steel: pick another preset, or type the speeds".into(),
        );
    }
    if lines.is_empty() {
        return toolpath;
    }
    let at = toolpath.moves.first().map_or([0.0; 3], |m| m.to);
    let mut held = (*toolpath).clone();
    held.findings.extend(lines.into_iter().map(|text| model::Finding { at, kind: model::FindingKind::note(text, &[]) }));
    Arc::new(held)
}

/// The tools that only make or finish holes.
fn holes_only(kind: model::ToolKind) -> bool {
    use model::ToolKind::{BoringBar, CenterDrill, CounterBore, CounterSink, Drill, Reamer, SpotDrill, Tap};
    matches!(kind, Drill | SpotDrill | CenterDrill | CounterSink | CounterBore | Reamer | BoringBar | Tap)
}

/// The table's word for the kind of cut a strategy makes with a tool; `None` for a strategy that
/// carries its own feeds or has none.
fn cut_of_tag(tag: &str, tool: &Tool) -> Option<&'static str> {
    Some(match tag {
        "engrave" | "probe" | "manual_nc" | "locked" => return None,
        "drill" => "holes",
        "bore" if tool.kind == model::ToolKind::BoringBar => "holes",
        "adaptive2d" | "adaptive3d" => "adaptive",
        "parallel3d" | "scallop3d" | "pencil3d" | "contour3d" | "steep_shallow3d" | "flow3d" | "blend3d" | "flow" | "multi_axis_contour" => {
            "3D finishing"
        }
        _ => "2D and other",
    })
}

/// Whether a toolpath goes down level under level beside walls it leaves standing, where the tool's round
/// end leaves a foot of stock its body must clear.
fn down_walls(kind: &OperationKind) -> bool {
    matches!(kind, OperationKind::ThreeAxis(Strategy::Adaptive3d { .. }) | OperationKind::Positional { strategy: Strategy::Adaptive3d { .. }, .. })
}

fn cut_of(kind: &OperationKind, tool: &Tool) -> Option<&'static str> {
    let tag = match kind {
        OperationKind::ThreeAxis(st) | OperationKind::Positional { strategy: st, .. } => match st {
            Strategy::Engrave(_) | Strategy::Probe(_) | Strategy::ManualNc(_) | Strategy::Locked(_) => return None,
            Strategy::Drill { .. } => "drill",
            Strategy::Bore { .. } => "bore",
            Strategy::Adaptive2d { .. } | Strategy::Adaptive3d { .. } => "adaptive2d",
            Strategy::Parallel3d { .. }
            | Strategy::Scallop3d { .. }
            | Strategy::Pencil3d { .. }
            | Strategy::Contour3d { .. }
            | Strategy::Flow3d { .. }
            | Strategy::Blend3d { .. }
            | Strategy::SteepShallow3d { .. } => "parallel3d",
            _ => "contour2d",
        },
        OperationKind::MultiAxis(model::MultiAxisStrategy::Locked(_)) => return None,
        OperationKind::MultiAxis(model::MultiAxisStrategy::Swarf { .. }) => "contour2d",
        OperationKind::MultiAxis(_) => "flow",
    };
    cut_of_tag(tag, tool)
}

/// The kind of cut the table is asked for, when it fills this operation at all.
pub(super) fn filled_cut(kind: &OperationKind, tool: &Tool) -> Option<&'static str> {
    shop_feeds::tool_words(tool.kind)?;
    cut_of(kind, tool)
}

/// An adaptive operation's width of cut, which is what the table's stepover means for it.
fn width_mut(kind: &mut OperationKind) -> Option<&mut f64> {
    match kind {
        OperationKind::ThreeAxis(st) | OperationKind::Positional { strategy: st, .. } => match st {
            Strategy::Adaptive2d { optimal_load, .. } | Strategy::Adaptive3d { optimal_load, .. } => Some(optimal_load),
            _ => None,
        },
        OperationKind::MultiAxis(_) => None,
    }
}

fn step(kind: &OperationKind, field: FeedField) -> Option<f64> {
    let mut kind = kind.clone();
    if field == FeedField::Stepdown {
        return passes_mut(&mut kind).map(|p| p.stepdown);
    }
    if let Some(w) = width_mut(&mut kind) {
        return Some(*w);
    }
    passes_mut(&mut kind).map(|p| p.stepover)
}

/// Sets a step; false for an operation that has none. An adaptive one keeps its width of cut and
/// its passes' stepover the same, as its form does.
fn set_step(kind: &mut OperationKind, field: FeedField, value: f64) -> bool {
    if let Some(w) = width_mut(kind).filter(|_| field == FeedField::Stepover) {
        *w = value;
    }
    let Some(p) = passes_mut(kind) else { return false };
    *(if field == FeedField::Stepover { &mut p.stepover } else { &mut p.stepdown }) = value;
    true
}

/// Whether a value sent again is the one already there: a form's inches come back a hair off.
fn same(a: f64, b: f64) -> bool {
    (a - b).abs() <= 1e-6 * a.abs().max(b.abs()).max(1e-6)
}

/// `fresh`, or `was` where the two are one value shown and read back: the call's own number stays, so
/// what is saved is, to the last digit, what the form's toolpath was made from. Another last digit
/// would have that toolpath made all over again.
fn settled(was: f64, fresh: f64) -> f64 {
    if same(was, fresh) { was } else { fresh }
}

/// Whether two lengths are one value shown and read back: a box shows an inch to six places.
fn same_length(a: f64, b: f64) -> bool {
    const HALF_THE_LAST_PLACE: f64 = 0.51e-6 * 25.4;
    (a - b).abs() <= HALF_THE_LAST_PLACE || same(a, b)
}

fn words(text: &str) -> String {
    text.chars().take(mfg::MAX_FEED_WORDS).collect()
}

/// The cutting and plunge feeds of `tool`'s preset `p`. A tap with a pitch feeds one pitch a turn,
/// whatever its preset says: any other feed strips the thread.
fn preset_feeds(tool: &Tool, p: &model::Preset) -> (f64, f64) {
    match tool.thread_pitch.filter(|x| tool.kind == model::ToolKind::Tap && x.is_finite() && *x > 0.0) {
        Some(pitch) => (p.spindle_rpm * pitch, p.spindle_rpm * pitch),
        None => (p.cutting_feed, p.plunge_feed),
    }
}

/// Fills `fields` of `op` for its tool, its kind of cut and `setup`'s material, and lists each with
/// where it came from. A speed already typed keeps its place: the feeds filled beside it follow it.
/// The tool's preset brings its coolant with all three speeds, unless `keep_coolant`.
pub(super) fn fill(op: &mut Operation, fields: &[FeedField], keep_coolant: bool, shop: &Shop, m: &Manufacture, setup: &Setup) {
    let Some(tool) = m.tool(&op.tool) else { return };
    let Some((_, s, chosen)) = cut_of(&op.kind, tool).and_then(|cut| shop.suggest(m, setup, tool, cut, down_walls(&op.kind))) else { return };
    let asked = |f: FeedField| fields.contains(&f);
    let put = |filled: &mut Vec<FilledFeed>, field: FeedField, from: FeedFrom| {
        filled.retain(|x| x.field != field);
        let from = match from {
            FeedFrom::ShopRow { row } => FeedFrom::ShopRow { row: words(&row) },
            FeedFrom::NearestDiameter { row, row_diameter } => FeedFrom::NearestDiameter { row: words(&row), row_diameter },
            FeedFrom::ToolPreset { name } => FeedFrom::ToolPreset { name: words(&name) },
            FeedFrom::MaterialsFile { material } => FeedFrom::MaterialsFile { material: words(&material) },
            FeedFrom::BuiltIn { why } => FeedFrom::BuiltIn { why: words(&why) },
        };
        filled.push(FilledFeed { field, from });
    };
    let preset = chosen.and_then(|i| Some((i, tool.presets.get(i)?)));
    if SPEEDS.iter().any(|f| asked(*f)) {
        op.preset = None;
        if let Some((i, p)) = preset {
            if SPEEDS.iter().all(|f| asked(*f)) {
                if !keep_coolant {
                    op.coolant = p.coolant;
                }
                // With another coolant the values are the operation's own, as for one given by hand.
                op.preset = (op.coolant == p.coolant).then_some(i);
            }
            // Beside a speed typed by hand the feeds keep the preset's feed for each turn.
            let turns = if asked(FeedField::SpindleRpm) { 1.0 } else { op.spindle_rpm / p.spindle_rpm };
            let (cutting, plunge) = preset_feeds(tool, p);
            for (field, at, v) in [
                (FeedField::SpindleRpm, &mut op.spindle_rpm, p.spindle_rpm),
                (FeedField::CuttingFeed, &mut op.cutting_feed, cutting * turns),
                (FeedField::PlungeFeed, &mut op.plunge_feed, plunge * turns),
            ] {
                if asked(field) {
                    *at = settled(*at, v);
                    put(&mut op.feeds_filled, field, FeedFrom::ToolPreset { name: p.name.clone() });
                }
            }
        } else {
            if asked(FeedField::SpindleRpm) {
                op.spindle_rpm = settled(op.spindle_rpm, s.spindle_rpm.value);
                put(&mut op.feeds_filled, FeedField::SpindleRpm, s.spindle_rpm.from.clone());
            }
            if asked(FeedField::CuttingFeed) {
                op.cutting_feed = settled(op.cutting_feed, op.spindle_rpm * s.feed_per_rev);
                put(&mut op.feeds_filled, FeedField::CuttingFeed, s.cutting_feed.from.clone());
            }
            if asked(FeedField::PlungeFeed) {
                let share = if s.cutting_feed.value > 0.0 { s.plunge_feed.value / s.cutting_feed.value } else { 1.0 };
                op.plunge_feed = settled(op.plunge_feed, op.cutting_feed * share);
                put(&mut op.feeds_filled, FeedField::PlungeFeed, s.plunge_feed.from.clone());
            }
        }
    }
    for (field, given) in [(FeedField::Stepover, &s.stepover), (FeedField::Stepdown, &s.stepdown)] {
        if !asked(field) {
            continue;
        }
        op.feeds_filled.retain(|x| x.field != field);
        let was = step(&op.kind, field);
        let there = |g: &Given| was.is_some_and(|was| same_length(was, g.value));
        if let Some(Given { from, .. }) = given.as_ref().filter(|g| there(g) || set_step(&mut op.kind, field, g.value)) {
            put(&mut op.feeds_filled, field, from.clone());
        }
    }
    settle_source(op);
}

/// `feeds_source` in step with what is still filled in.
fn settle_source(op: &mut Operation) {
    if op.preset.is_none() {
        let filled = SPEEDS.iter().any(|f| op.feeds_filled.iter().any(|x| x.field == *f));
        op.feeds_source = if filled { FeedsSource::Calculated } else { FeedsSource::Typed };
    }
}

/// The values of a new operation nobody typed: the speeds and feeds its call left out (none when
/// it named a preset), and any it names in `fill`.
pub(super) fn untyped_of_new(typed: [bool; 3], preset_named: bool, fill: &[FillField]) -> Vec<FeedField> {
    let left_out = SPEEDS.into_iter().zip(typed).filter(|(_, typed)| !typed && !preset_named).map(|(f, _)| f);
    let mut out: Vec<FeedField> = left_out.collect();
    out.extend(fill.iter().map(|f| FeedField::from(*f)).filter(|f| !(preset_named && SPEEDS.contains(f))));
    out
}

/// What an edit's call gave, as far as filling goes.
pub(super) struct EditGave<'a> {
    pub preset: bool,
    pub coolant: bool,
    /// The operation's kind, and so its steps.
    pub kind: bool,
    pub speeds: [Option<f64>; 3],
    pub folder: Option<&'a str>,
    pub look: Look,
    pub fill: &'a [FillField],
}

/// After an edit: takes the values it typed off the filled list, then, with the shop's folder
/// named, fills afresh what was filled before when the tool or the kind of cut changed, and
/// whatever `fill` asks for. A value given as it already was is typed only beside a new tool or
/// kind of cut, when it is a choice to keep it, and never when `fill` names it.
pub(super) fn after_edit(before: &Operation, op: &mut Operation, given: &EditGave, m: &Manufacture, setup: &Setup) {
    let cut = |o: &Operation| m.tool(&o.tool).and_then(|t| cut_of(&o.kind, t));
    let new_cut = op.tool != before.tool || cut(op) != cut(before);
    let asked: Vec<FeedField> = given.fill.iter().map(|f| FeedField::from(*f)).collect();
    let kept = |f: FeedField| new_cut && !asked.contains(&f);
    let was = [before.spindle_rpm, before.cutting_feed, before.plunge_feed];
    let typed: Vec<FeedField> = SPEEDS
        .into_iter()
        .zip(given.speeds)
        .zip(was)
        .filter(|((f, v), was)| v.is_some_and(|v| kept(*f) || !same(v, *was)))
        .map(|((f, _), _)| f)
        .chain([FeedField::Stepover, FeedField::Stepdown].into_iter().filter(|f| match (step(&before.kind, *f), step(&op.kind, *f)) {
            (Some(a), Some(b)) => (given.kind && kept(*f)) || !same(a, b),
            (_, None) => true,
            _ => false,
        }))
        .collect();
    // A preset named in this call, or brought by a new tool with no table to ask, is a choice of
    // all three speeds.
    let preset_took = given.preset || (given.folder.is_none() && op.preset.is_some() && op.tool != before.tool);
    op.feeds_filled.retain(|x| !typed.contains(&x.field) && !(preset_took && SPEEDS.contains(&x.field)));
    // A new speed on its own: the feeds nobody typed follow it, keeping their feed for each turn.
    if typed.contains(&FeedField::SpindleRpm) && before.spindle_rpm > 0.0 {
        let turns = op.spindle_rpm / before.spindle_rpm;
        let filled = |f: FeedField| op.feeds_filled.iter().any(|x| x.field == f);
        let (cutting, plunge) = (filled(FeedField::CuttingFeed), filled(FeedField::PlungeFeed));
        if cutting {
            op.cutting_feed = before.cutting_feed * turns;
        }
        if plunge {
            op.plunge_feed = before.plunge_feed * turns;
        }
    }
    if let Some(folder) = given.folder {
        let mut fields = asked;
        if new_cut {
            fields.extend(op.feeds_filled.iter().map(|x| x.field));
            if before.preset.is_some() && !given.preset {
                fields.extend(SPEEDS.into_iter().filter(|f| !typed.contains(f)));
            }
        }
        if !fields.is_empty() {
            let shop = Shop::to_fill(folder, given.look, &mut fields, given.speeds.map(|v| v.is_some()), given.kind);
            fill(op, &fields, given.coolant, &shop, m, setup);
        }
    }
    settle_source(op);
}

/// Fills afresh every value the table filled in the operations of a setup whose material or
/// machine changed; answers the operations that changed, and those that kept what they had because
/// their checks refused the new values. While the shop's folder can't be reached (`look` away: the caller
/// found it so, and it isn't looked at), only a `new_material` changes anything: for another machine
/// alone nothing better is known than the shop's numbers (Verify Vera, 2026-12-23).
pub(super) fn after_material(setup: &mut Setup, folder: &str, look: Look, new_material: bool, m: &Manufacture) -> (Vec<String>, Vec<String>) {
    let (mut changed, mut kept) = (Vec::new(), Vec::new());
    if setup.operations.iter().all(|o| o.feeds_filled.is_empty()) {
        return (changed, kept);
    }
    if look == Look::Away && !new_material {
        return (changed, kept);
    }
    let shop = Shop::by(folder, look);
    if shop.folder == FolderIs::Unreachable && !new_material {
        return (changed, kept);
    }
    for i in 0..setup.operations.len() {
        let Some(before) = setup.operations.get(i) else { break };
        let fields: Vec<FeedField> = before.feeds_filled.iter().map(|x| x.field).collect();
        if fields.is_empty() {
            continue;
        }
        let mut op = before.clone();
        fill(&mut op, &fields, true, &shop, m, setup);
        let fits = mfg::check_operation(&mut op).is_ok() && m.tool(&op.tool).is_none_or(|t| mfg::check_operation_tool(&op, t).is_ok());
        if setup.operations.get(i) == Some(&op) {
            continue;
        }
        if !fits {
            kept.push(op.id.clone());
        } else {
            changed.push(op.id.clone());
            if let Some(at) = setup.operations.get_mut(i) {
                *at = op;
            }
        }
    }
    (changed, kept)
}

fn ask(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "cam.feeds.suggest";
    let r: FeedsSuggestParams = crate::schema::read(CMD, p)?;
    let m = &s.doc.manufacture;
    let named = match &r.operation {
        Some(id) => Some(
            m.setups
                .iter()
                .find_map(|x| x.operations.iter().find(|o| o.id == *id).map(|o| (x, o)))
                .ok_or_else(|| bad(CMD, format!("no operation {id:?}")))?,
        ),
        None => None,
    };
    let setup = match (&r.setup, named) {
        (Some(id), _) => m.setups.iter().find(|x| x.id == *id).ok_or_else(|| bad(CMD, format!("no setup {id:?}")))?,
        (None, Some((setup, _))) => setup,
        (None, None) => return Err(bad(CMD, "give `operation`, or `setup` and `tool`")),
    };
    let in_program = |id: &str| m.tool(id).ok_or_else(|| bad(CMD, format!("no tool {id:?} in the program")));
    let given: Tool;
    let tool = match (&r.tool, named) {
        (Some(Value::String(id)), _) => in_program(id)?,
        (Some(whole), _) => {
            given = serde_json::from_value(whole.clone()).map_err(|e| bad(CMD, format!("`tool`: {e}")))?;
            &given
        }
        (None, Some((_, o))) => in_program(&o.tool)?,
        (None, None) => return Err(bad(CMD, "`tool`: a tool id")),
    };
    let cut = match (&r.strategy, named) {
        (Some(tag), _) => cut_of_tag(tag, tool),
        (None, Some((_, o))) => cut_of(&o.kind, tool),
        // A tool on its own (the tool form): the cut its kind is mostly for.
        (None, None) => cut_of_tag(if holes_only(tool.kind) { "drill" } else { "contour2d" }, tool),
    };
    let walls = match (&r.strategy, named) {
        (Some(tag), _) => tag == "adaptive3d",
        (None, Some((_, o))) => down_walls(&o.kind),
        (None, None) => false,
    };
    let shop = Shop::kept(&r.folder, false);
    let (q, g, chosen) = cut
        .and_then(|c| shop.suggest(m, setup, tool, c, walls))
        .ok_or_else(|| bad(CMD, "this kind of toolpath takes no speeds and feeds from the table"))?;
    let speeds = [(FeedField::SpindleRpm, &g.spindle_rpm), (FeedField::CuttingFeed, &g.cutting_feed), (FeedField::PlungeFeed, &g.plunge_feed)];
    let steps = [(FeedField::Stepover, &g.stepover), (FeedField::Stepdown, &g.stepdown)];
    let preset = chosen.and_then(|i| tool.presets.get(i));
    let row = g.row.as_ref();
    let said = |f: FeedField, v: &Given| {
        let mut out = json!({ "field": f, "value": v.value, "from": v.from });
        let held = g.hold.filter(|_| f == FeedField::SpindleRpm).map(|h| match h {
            Hold::Held(ToolMaterial::Cobalt) => "cobalt",
            Hold::Held(_) => "hss",
            Hold::NotKnown(_) => "not_known",
            Hold::NotSaid => "not_said",
        });
        if let (Some(r), false, Some(o)) = (row, matches!(v.from, FeedFrom::BuiltIn { .. }), out.as_object_mut()) {
            let material = if r.band == "as supplied" { r.group.clone() } else { format!("{} · {}", r.group, r.band) };
            o.insert(
                "why".into(),
                json!({ "tool_kind": r.tool, "diameter": r.size_in * 25.4, "material": material, "parts": r.parts, "held": held }),
            );
        }
        out
    };
    let mut values: Vec<Value> = match preset {
        Some(p) => SPEEDS
            .into_iter()
            .zip([p.spindle_rpm, preset_feeds(tool, p).0, preset_feeds(tool, p).1])
            .map(|(f, v)| json!({ "field": f, "value": v, "from": FeedFrom::ToolPreset { name: p.name.clone() } }))
            .collect(),
        None => speeds.into_iter().map(|(f, v)| said(f, v)).collect(),
    };
    values.extend(steps.into_iter().filter_map(|(f, v)| v.as_ref().map(|v| said(f, v))));
    let (mut surface_speed, mut feed_per_rev, mut chip) = (g.surface_speed, g.feed_per_rev, g.chip);
    if let Some(p) = preset {
        surface_speed = p.spindle_rpm * std::f64::consts::PI * tool.diameter / 1000.0;
        feed_per_rev = preset_feeds(tool, p).0 / p.spindle_rpm;
        chip = if g.chip_is == ChipIs::PerTooth { feed_per_rev / f64::from(tool.flutes.max(1)) } else { feed_per_rev };
    }
    let mut notes = g.notes;
    if let Some(why) = shop.folder.why() {
        notes.push(format!("{why}: these are the tool's own or built-in starting values, not the shop's"));
    }
    if let Some((n, first)) = shop.table.as_ref().ok().and_then(|t| Some((t.left_out.len(), t.left_out.first()?))) {
        notes.push(format!("{n} rows of the shop's table could not be read; the first: {first}"));
    }
    let (material_group, band) = q.material.unzip();
    let answer = FeedsSuggested {
        material_group,
        band,
        tool_kind: q.tool,
        cut: q.cut,
        values,
        surface_speed,
        chip,
        chip_is: if g.chip_is == ChipIs::PerTooth { "per_tooth" } else { "per_rev" }.into(),
        feed_per_rev,
        folder: shop.folder.word().into(),
        notes,
    };
    serde_json::to_value(answer).map_err(|e| bad(CMD, e.to_string()))
}

#[cfg(test)]
#[path = "manufacture_feeds_tests.rs"]
mod tests;
