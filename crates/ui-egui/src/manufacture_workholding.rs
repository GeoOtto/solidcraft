//! The setup form's Fixture section: the vises, plates and part fixtures from the shop's fixture
//! library (the folder in Preferences) that hold the setup's stock, each in one of its saved setups
//! or as set here (jaws, turn, opening, parallels, what it stands on). It builds the `workholding`
//! parameter of `cam.setup.create` and `cam.setup.update`; the command places and checks the
//! fixtures around the stock (George, 2026-12-05: fixtures belong to the CAM setup only).
//!
//! A new setup starts with the library's default fixture in its first saved setup (the shop's: a 6"
//! Kurt vise). Parallels are asked each time, height and each thickness (George, 2026-12-06).
//! Lengths are typed and shown in the shop's unit and sent in mm.
//!
//! A fixture too involved for the library is modelled in the design itself (George, 2026-12-06:
//! "when fixtures are more complicated, I like to do them in the model"): the section's "Fixtures
//! in the design" ticks pick those bodies (`fixture_bodies`), which are then never part of the part.

use serde_json::{Value, json};
use solidcraft_engine::cmd::manufacture_fixture_files::fixture_read_from_design;
use solidcraft_engine::cmd::manufacture_fixture_piece::PieceNow;
use solidcraft_engine::cmd::manufacture_jaw_versions::{sides_of, step_of, without_picks};
use solidcraft_engine::cmd::manufacture_new_plate::only_in_design;
use solidcraft_engine::cmd::manufacture_pick::{JawsAbove, JawsOver};
use solidcraft_engine::cmd::manufacture_stock_holding::CUT_TO_SIZE;
use solidcraft_engine::doc::Document;
use solidcraft_engine::doc::expr::Kind;
use solidcraft_engine::doc::manufacture::model::{
    DesignPiece, FixtureAvoid, FixtureConfig, FixtureDef, FixtureGroup, FixtureKind, FixtureUse, Frame, JawBlank, JawCut, JawGrip, JawSet,
    JawsTurned, Mount, Opening, Parallels, QuarterTurn, ReversedJaws, Seat, SetupFinding, WorkOffset,
};
use solidcraft_theme::Tokens;

use crate::SolveApp;
use crate::length_input;
use crate::manufacture_fixture_build::{self as build, Build};
use crate::manufacture_fixture_to_library as to_library;
use crate::manufacture_jaw_pick as jaw_pick;
use crate::manufacture_my_defaults::{self as my_defaults, Field as Own};
use crate::manufacture_page as page;
use crate::manufacture_piece_joint::{self as piece_joint, Asked, Jointed};
use crate::manufacture_setup_art as art;
use crate::manufacture_stock_joint::{self as joint, Joined, Joining, Place};
use crate::ui_kit::{self, BackingTooltipExt as _};

pub(crate) const TURNS: [QuarterTurn; 4] = [QuarterTurn::R0, QuarterTurn::R90, QuarterTurn::R180, QuarterTurn::R270];
const TURN_NAMES: [&str; 4] = ["0°", "90°", "180°", "270°"];

/// One fixture in the setup, as typed.
#[derive(Clone, Debug, PartialEq)]
pub struct UseFields {
    /// The use's own id in the setup, kept as it was made; empty: the fixture's id.
    pub id: String,
    /// The setup's copy of the fixture's definition.
    pub def: FixtureDef,
    /// Where a fixture with no seat stands, kept as it was made.
    pub at: Option<Frame>,
    /// Where it is joined to the part or stock, when it is; else it is placed by itself.
    pub joined: Option<Joined>,
    /// Where it is joined by a point of its own, to the part or stock or to what it stands on.
    pub joint: Option<Jointed>,
    /// The component of the design it is, kept as it was made.
    pub piece: Option<DesignPiece>,
    /// The component of the design its soft jaws are, kept as it was made.
    pub jaws: Option<DesignPiece>,
    /// 0: as set here; `i`: the fixture's saved setup `i - 1`, as it was picked.
    pub config: usize,
    /// 0: the jaws the model shows (picked by themselves where the fixture has gripper or
    /// dovetail jaws); `i`: jaw set `i - 1`.
    pub jaw_set: usize,
    /// The jaws the model shows, picked on purpose: none are picked for the stock.
    pub plain_jaws: bool,
    /// Square stock held in the gripper jaws.
    pub gripper: bool,
    /// The jaws cut to the part (soft jaws): how far it goes into each and the room round it.
    pub cut: bool,
    pub cut_into: String,
    pub cut_clearance: String,
    /// The sizes of soft jaws that go on in place of the vise's own.
    pub blank: jaw_pick::SizeBoxes,
    /// Those that were on before other jaws were picked: Soft jaws puts them on again.
    pub blank_was: Option<[JawBlank; 2]>,
    /// Which jaws are turned end for end: 0 none, 1 both, 2 the fixed jaw, 3 the moving one.
    pub reversed: usize,
    /// What turning does to them, as the setup last drawn or saved read it off the model.
    pub turns: Vec<JawsTurned>,
    /// Whether both, only the fixed one and only the moving one can be, as last drawn; `None` while
    /// that isn't known.
    pub can_reverse: Option<[bool; 3]>,
    /// The stock's dovetail doesn't sit in it as last drawn.
    pub dovetail_wrong: bool,
    /// An index into [`TURNS`].
    pub turn: usize,
    /// 0: closed on the stock; 1: the typed opening; 2: closed on the part an earlier setup cut.
    pub opening: usize,
    /// Closed on the stock, how far that stands past the part in what an earlier setup left, as last
    /// measured; `None` for the bar as it was.
    pub stock_left: Option<[f64; 4]>,
    /// How the jaws close in the setup as it is saved; `None` for a vise put in since.
    pub opening_saved: Option<Opening>,
    /// Nobody has picked how the jaws close: on the part in what an earlier setup left, which is
    /// smaller than the box round all of it, else on the stock.
    pub opening_follows: bool,
    /// The typed opening is round the part in what an earlier setup left: typed since there is
    /// such a thing, not opened from a setup saved with one round the bar.
    pub typed_on_part: bool,
    pub opening_value: String,
    pub parallels: bool,
    pub parallel_height: String,
    pub parallel_fixed: String,
    pub parallel_moving: String,
    /// Blank: the jaws' width. Left alone, it shows that width and follows it.
    pub parallel_length: String,
    /// Blank: the seat's full jaw height. Left alone, it shows [`starting_grip`] and follows the
    /// stock and the jaws.
    pub grip: String,
    /// The jaw width and the grip last shown in the boxes above: a box still showing them follows
    /// where they came from. The width is then sent blank (the contract's "the jaws' own").
    pub length_shown: String,
    pub grip_shown: String,
    /// The full jaw height as last shown: a grip that says it is sent blank.
    pub jaw_shown: String,
    /// The fixture it stands on, by id; `None` for the table.
    pub on: Option<String>,
    /// The joint point it stands on there, counted from 1; never shown.
    pub station: u32,
    pub on_turn: usize,
    /// Its own place on what it stands on, off any joint point, kept as it was made.
    pub on_at: Option<Frame>,
    /// It holds no stock where it stands on another fixture (one on the table is `table`).
    pub idle: bool,
    /// The saved fixture it came in with.
    pub group: Option<FixtureGroup>,
    /// The name to save the fixture's setup under.
    pub save_name: String,
    /// The name to save its soft jaws under.
    pub jaws_name: String,
    /// It stands in a place of its own on the table (a fixture with a seat then holds nothing):
    /// where, in the WCS, typed, and which way it is turned from `table_base`.
    pub table: bool,
    pub table_x: String,
    pub table_y: String,
    pub table_z: String,
    /// An index into [`TURNS`].
    pub table_turn: usize,
    /// The way it stands before the turn: the place it was given, or the place worked out
    /// beside another fixture.
    pub table_base: Option<Frame>,
    /// Its place on the table is still to be worked out, beside this fixture (a use id).
    pub place_beside: Option<String>,
    /// The work offset its parts run in, as typed (`G55`, `G154 P3`); blank for none.
    pub offset: String,
}

/// The Fixture section's fields.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct WorkholdingFields {
    /// The library folder the fixtures were read from (Preferences); empty for none.
    pub folder: String,
    /// The library has been read (on the form's first frame, and again when the folder changes).
    pub read: bool,
    pub library: Vec<FixtureDef>,
    /// The one with the star, shown first.
    pub default_fixture: Option<String>,
    /// Why the library could not be read, or what it skipped.
    pub library_note: Option<String>,
    pub uses: Vec<UseFields>,
    /// "Change in Design" was pressed on this one, by use id, in this frame.
    pub to_design: Option<String>,
    /// "Save to the library" of a fixture changed in the design.
    pub to_library: crate::manufacture_fixture_to_library::ToLibrary,
    /// Building a fixture out of library pieces: what is being added, and where it goes.
    pub build: Build,
    /// The last library write's answer, shown under the fixture it was for.
    pub saved: Option<(usize, Result<(), String>)>,
    /// The parameter the fields made when the form opened (an edit sends it only when changed);
    /// `None` for a new setup.
    pub loaded: Option<Value>,
    /// Bodies of the design that are fixtures, in the design's body order.
    pub design: Vec<String>,
    /// What they were when the form opened, so an edit sends them only when changed.
    pub design_was: Option<Vec<String>>,
    /// Ids fixtures taken out of this form were known by: not given to another fixture.
    pub retired: Vec<String>,
    /// A fixture standing on the table being dragged in the view: which (an index into `uses`)
    /// and where on it the press was, from its place (WCS X and Y, mm).
    pub table_drag: Option<(usize, [f64; 2])>,
    /// The shop's parallels height as shown, filled in when parallels are ticked with no height
    /// yet; empty: left for the person to type.
    pub parallels_height: String,
    /// A fixture standing on the table picked to hold the stock (a use id): the stock moves into
    /// it once the form's setup is worked out, the table staying as it stood.
    pub hold: Option<String>,
    /// Why the stock could not be moved into the fixture picked.
    pub hold_note: Option<(String, String)>,
    /// The fixture holding the stock and its typed offset, when the setup's own offset last
    /// followed it (or as the form opened), so the setup's offset follows a change only.
    pub holder_was: Option<(String, String)>,
    /// The setup's own offset as the fixtures last took it ([`follow_offsets`]): what a vise added
    /// next is numbered from. Empty until the form's setup is first worked out.
    pub setup_offset: String,
    /// Fixtures left out of the view by the eye on their card (use ids), while the form is open.
    /// The view only: the check still keeps the tool clear of them.
    pub hidden: Vec<String>,
    /// How far the setup's toolpaths stay off its fixtures, and what the boxes opened with: beside
    /// them, then over them. For all its toolpaths; each can have its own (a jaw run over close
    /// needed it typed on every toolpath, 2026-12-25).
    pub clearance: [String; 2],
    pub clearance_was: [String; 2],
    /// The setup's stock height along its Z, mm, from the drawn stock: with no shop height,
    /// ticked parallels start tall enough that the part stands [`PARALLEL_SHOWS`] above the jaws.
    pub stock_height: Option<f64>,
    /// The bar under the part there is to hold it by, mm, from the drawn stock: the grip and the
    /// parallels start within it.
    pub bar_under: Option<f64>,
    /// The stock is what an earlier setup left, so jaws can close on the part in it.
    pub last_stock: bool,
    /// The vises whose jaws hold the part's own sides, and by how much, mm, as last drawn.
    pub on_sides: Vec<(String, f64)>,
    /// How far each vise's jaws are open, mm, as last drawn: what a typed opening starts from.
    pub openings: Vec<(String, f64)>,
    /// What the last setup leaves where a vise is placed on the finished part, as last drawn.
    pub left_on: Vec<SetupFinding>,
    /// Whether the last setup's toolpaths cut the sides a vise would hold to size; `None` while
    /// that is being read.
    pub sides_cut: Option<bool>,
    /// How far the stock the last setup's toolpaths leave stands past the part between the jaws
    /// ([`Opening::ToLeft`]), `Some(None)` where they leave the bar as it was; `None` while that is
    /// being read, and while a toolpath of it is out of date and the rest cut nothing there.
    pub on_sides_left: Option<Option<[f64; 4]>>,
    /// Said once when the folder in Preferences had no library and one was found beside it.
    pub library_found: Option<String>,
    /// The vises that get the same part.
    pub same_part: crate::manufacture_same_part::SamePartFields,
}

impl WorkholdingFields {
    /// What the shop calls the fixture of `u`: by the library's nickname now, so one given after
    /// the setup was made shows in it too.
    pub(crate) fn called<'a>(&'a self, u: &'a UseFields) -> &'a str {
        self.library.iter().find(|d| d.id == u.def.id && d.nickname.is_some()).unwrap_or(&u.def).called()
    }
}

/// How far the part goes into each soft jaw until another depth is typed, mm (1/8 in).
pub(crate) const CUT_INTO: f64 = 3.175;

/// A fixture as the library saves it untouched: closed on the stock, not turned, on the table.
pub(crate) fn plain_config() -> FixtureConfig {
    FixtureConfig {
        name: String::new(),
        jaw_set: None,
        plain_jaws: false,
        gripper: false,
        opening: Opening::ToStock,
        grip: None,
        turn: QuarterTurn::R0,
        on: None,
        parallels: None,
        cut: None,
        reversed: None,
    }
}

/// `config` as the library keeps it, for a job of any stock.
fn on_any_stock(config: &FixtureConfig) -> FixtureConfig {
    let opening = match config.opening {
        Opening::ToPart | Opening::ToLeft { .. } => Opening::ToStock,
        Opening::ValueOnPart { mm } => Opening::Value { mm },
        own => own,
    };
    FixtureConfig { opening, ..config.clone() }
}

fn turn_index(t: QuarterTurn) -> usize {
    TURNS.iter().position(|x| *x == t).unwrap_or(0)
}

/// Whether `config` is the saved setup `saved`: all of it, or all but a grip the saved one leaves
/// to the job's stock. Jaws closed on the part are the saved setup's jaws closed on the stock.
fn same_saved(saved: &FixtureConfig, config: &FixtureConfig) -> bool {
    let config = &on_any_stock(config);
    saved == config || (saved.grip.is_none() && *saved == FixtureConfig { grip: None, ..config.clone() })
}

/// The fields showing `config` on fixture `def`.
pub(crate) fn use_fields(doc: &Document, def: FixtureDef, config: &FixtureConfig, at: Option<Frame>) -> UseFields {
    let len = |mm: f64| length_input::shown(doc, mm);
    let saved = def.configs.iter().position(|c| !config.name.is_empty() && same_saved(c, config)).map_or(0, |i| i + 1);
    let jaw_set = config.jaw_set.as_ref().and_then(|n| def.jaw_sets.iter().position(|j| &j.name == n)).map_or(0, |i| i + 1);
    let p = config.parallels;
    UseFields {
        id: String::new(),
        at,
        joined: None,
        joint: None,
        piece: None,
        jaws: None,
        config: saved,
        jaw_set,
        plain_jaws: config.plain_jaws,
        gripper: config.gripper,
        cut: config.cut.is_some(),
        cut_into: config.cut.map(|c| len(c.into)).unwrap_or_default(),
        cut_clearance: config.cut.map(|c| len(c.clearance)).unwrap_or_default(),
        blank: jaw_pick::SizeBoxes::default(),
        blank_was: None,
        reversed: config.reversed.as_ref().map_or(0, |r| match (r.fixed, r.moving) {
            (true, true) => 1,
            (true, false) => 2,
            (false, true) => 3,
            (false, false) => 0,
        }),
        turns: config.reversed.as_ref().map(|r| r.turns.clone()).unwrap_or_default(),
        can_reverse: None,
        dovetail_wrong: false,
        turn: turn_index(config.turn),
        opening: match config.opening {
            Opening::ToStock | Opening::ToLeft { .. } => 0,
            Opening::Value { .. } | Opening::ValueOnPart { .. } => 1,
            Opening::ToPart => 2,
        },
        stock_left: if let Opening::ToLeft { past } = config.opening { Some(past) } else { None },
        opening_saved: None,
        opening_follows: false,
        typed_on_part: matches!(config.opening, Opening::ValueOnPart { .. }),
        opening_value: config.opening.typed().map(len).unwrap_or_default(),
        parallels: p.is_some(),
        parallel_height: p.map(|p| len(p.height)).unwrap_or_default(),
        parallel_fixed: p.map(|p| len(p.fixed_thickness)).unwrap_or_default(),
        parallel_moving: p.map(|p| len(p.moving_thickness)).unwrap_or_default(),
        parallel_length: p.and_then(|p| p.length).map(len).unwrap_or_default(),
        grip: config.grip.map(len).unwrap_or_default(),
        length_shown: String::new(),
        grip_shown: String::new(),
        jaw_shown: String::new(),
        on: config.on.as_ref().map(|m| m.fixture.clone()),
        station: config.on.as_ref().map_or(1, |m| m.station),
        on_turn: config.on.as_ref().map_or(0, |m| turn_index(m.turn)),
        on_at: config.on.as_ref().and_then(|m| m.at),
        idle: false,
        group: None,
        save_name: config.name.clone(),
        jaws_name: String::new(),
        table: at.is_some(),
        table_x: at.map(|a| len(a.origin[0])).unwrap_or_default(),
        table_y: at.map(|a| len(a.origin[1])).unwrap_or_default(),
        table_z: at.map(|a| len(a.origin[2])).unwrap_or_default(),
        table_turn: 0,
        table_base: at,
        place_beside: None,
        offset: String::new(),
        def,
    }
}

/// The fields showing use `u` as a setup holds it.
pub(crate) fn fields_of(doc: &Document, u: FixtureUse) -> UseFields {
    let on_part = u.is_on_part();
    let joined = u.joined.map(|j| Joined::of(doc, j));
    let joint = u.joint.map(|j| Jointed::of(doc, j));
    let opening_saved = Some(u.config.opening);
    // One on the part or stock has no place of its own on the table to show.
    let table = use_fields(doc, u.def, &u.config, u.at.filter(|_| !on_part));
    UseFields {
        id: u.id,
        offset: offset_shown(u.offset),
        idle: u.idle || (on_part && seated(&table.def)),
        at: u.at,
        joint,
        group: u.group,
        joined,
        piece: u.piece,
        jaws: u.jaws,
        opening_saved,
        ..table
    }
}

/// Whether a fixture holds stock in jaws or on a seat (else it stands on the table, or on
/// another fixture, by its mounts).
pub(crate) fn seated(def: &FixtureDef) -> bool {
    def.seat.is_some() || !def.jaw_sets.is_empty()
}

/// Where a fixture standing idle on the table stands, from its typed place and turn.
fn table_at(doc: &Document, u: &UseFields) -> Result<Frame, String> {
    let mm = |v: &str| length_input::eval(doc, v, Kind::Length).map_err(|e| format!("{}: {e}", tr!("ui.cam.fix_table_place")));
    let origin = [mm(&u.table_x)?, mm(&u.table_y)?, mm(&u.table_z)?];
    let base = u.table_base.unwrap_or(Frame { origin, x_axis: [1.0, 0.0, 0.0], z_axis: [0.0, 0.0, 1.0] });
    Ok(base.turned(origin, TURNS.get(u.table_turn).copied().unwrap_or_default()))
}

/// The ids fixtures of this form are or were known by.
pub(crate) fn taken_ids(f: &WorkholdingFields) -> Vec<&str> {
    f.uses.iter().map(UseFields::use_id).chain(f.retired.iter().map(String::as_str)).collect()
}

/// A library fixture as a setup takes it: in its first saved setup, else plain. The first with a
/// seat holds the stock; the next holds nothing and stands on the table beside it, till moved.
/// So does a second plate or riser.
pub(crate) fn fresh_use(doc: &Document, def: &FixtureDef, f: &WorkholdingFields) -> UseFields {
    let config = def.configs.first().cloned().unwrap_or_else(plain_config);
    let id = FixtureUse::next_id(&def.id, &taken_ids(f));
    // The first use of a fixture is known by the fixture's id, as in every file so far.
    let beside = build::beside(f, seated(def));
    UseFields {
        id: if id == def.id { String::new() } else { id },
        table: beside.is_some(),
        place_beside: beside,
        offset: if seated(def) { next_offset(f, holder_of(f).is_none()) } else { String::new() },
        opening_follows: config.opening == Opening::ToStock,
        ..use_fields(doc, def.clone(), &config, None)
    }
}

/// A fixture's work offset as its row shows it: `G55`, `G154 P3`, blank for none.
fn offset_shown(offset: Option<WorkOffset>) -> String {
    offset.and_then(|o| serde_json::to_value(o).ok()).map(|v| crate::manufacture_window::offset_text(&v)).unwrap_or_default()
}

/// Every work offset there is, as a row shows it: G54 to G59, then G154 P1 to P99.
fn all_offsets() -> impl Iterator<Item = String> {
    (54..=59).map(|n| format!("G{n}")).chain((1..=99).map(|p| format!("G154 P{p}")))
}

/// `typed` as a row shows it; `None` when it is blank or no work offset.
fn offset_read(typed: &str) -> Option<String> {
    crate::manufacture_window::parse_offset(typed).map(|v| crate::manufacture_window::offset_text(&v))
}

/// The offsets the fixtures of `f` other than use `but` run in: two never share one.
fn offsets_taken(f: &WorkholdingFields, but: &str) -> Vec<String> {
    f.uses.iter().filter(|u| u.use_id() != but).filter_map(|u| offset_read(&u.offset)).collect()
}

/// The offset a vise added now starts in: the setup's for the first, the next free one for each
/// after it (G54, G55, G56 on a table with three vises).
fn next_offset(f: &WorkholdingFields, holds: bool) -> String {
    let Some(setup) = offset_read(&f.setup_offset) else { return String::new() };
    let taken = offsets_taken(f, "");
    if holds && !taken.contains(&setup) {
        return setup;
    }
    all_offsets().find(|o| *o != setup && !taken.contains(o)).unwrap_or_default()
}

/// Gives the vises among `ids`, the pieces of a saved fixture just added, the offsets
/// [`next_offset`] says: those with none, and those whose own another vise here already runs in.
pub(crate) fn give_offsets(f: &mut WorkholdingFields, ids: &[String]) {
    for id in ids {
        let taken = offsets_taken(f, id);
        let Some(u) = f.uses.iter_mut().find(|u| u.use_id() == id && seated(&u.def)) else { continue };
        if offset_read(&u.offset).is_some_and(|o| !taken.contains(&o)) {
            continue;
        }
        u.offset.clear();
        let holds = u.holds();
        let offset = next_offset(f, holds);
        if let Some(u) = f.uses.iter_mut().find(|u| u.use_id() == id) {
            u.offset = offset;
        }
    }
}

/// Keeps the setup's offset and that of the vise holding the stock one: a new holder, or a new
/// offset on it, moves the setup's; the setup's typed anew moves the holder's when it had the
/// setup's. A vise the stock leaves keeps the offset it ran in.
pub fn follow_offsets(f: &mut WorkholdingFields, setup: &mut String) {
    let was = f.setup_offset.clone();
    if let Some(now) = offset_read(setup) {
        if offset_read(&was).is_some_and(|w| w != now)
            && let Some((id, typed)) = holder_of(f)
            && f.holder_was.as_ref().is_some_and(|(h, o)| *h == id && *o == typed)
            && offset_read(&typed) == offset_read(&was)
            && !offsets_taken(f, &id).contains(&now)
        {
            if let Some(u) = f.uses.iter_mut().find(|u| u.use_id() == id) {
                u.offset = now.clone();
            }
            f.holder_was = holder_of(f);
        }
        f.setup_offset = now;
    }
    let left = f.holder_was.as_ref().map(|(id, _)| id.clone());
    if let Some(left) = left
        && holder_of(f).is_some_and(|(id, typed)| id != left && offset_read(&typed).is_some_and(|o| o != f.setup_offset))
        && !offsets_taken(f, &left).contains(&f.setup_offset)
        && let Some(u) = f.uses.iter_mut().find(|u| u.use_id() == left && u.offset.trim().is_empty())
    {
        u.offset = f.setup_offset.clone();
    }
    if let Some(offset) = followed_offset(f) {
        f.setup_offset = offset.clone();
        *setup = offset;
    }
}

/// Whether a vise's offset is another than a lone vise starts in, or can't be read.
fn offset_of_its_own(u: &UseFields) -> bool {
    !u.offset.trim().is_empty() && offset_read(&u.offset).as_deref() != Some("G54")
}

/// A vise's work offset: picked from the ones no other vise has.
fn offset_row(ui: &mut egui::Ui, u: &mut UseFields, taken: &[String]) {
    let none = if u.holds() { tr!("ui.cam.fix_offset_setup") } else { tr!("ui.cam.box_none") };
    let now = offset_read(&u.offset);
    let offsets: Vec<String> = all_offsets().filter(|o| !taken.contains(o) || now.as_ref() == Some(o)).collect();
    let mut at = now.and_then(|n| offsets.iter().position(|o| *o == n)).map_or(0, |i| i + 1);
    let was = at;
    let names: Vec<&str> = std::iter::once(none).chain(offsets.iter().map(String::as_str)).collect();
    ui_kit::with_row_label_tooltip(ui, tr!("ui.cam.fix_offset_tip"), |ui| {
        ui_kit::choice_row(ui, tr!("ui.cam.fix_offset"), "cam_fix_offset", &mut at, &names);
    });
    if at != was {
        u.offset = at.checked_sub(1).and_then(|i| offsets.get(i)).cloned().unwrap_or_default();
    }
}

/// A fixture's typed work offset: `None` when blank.
fn typed_offset(u: &UseFields) -> Result<Option<WorkOffset>, String> {
    if u.offset.trim().is_empty() {
        return Ok(None);
    }
    crate::manufacture_window::parse_offset(&u.offset)
        .and_then(|v| serde_json::from_value(v).ok())
        .map(Some)
        .ok_or_else(|| tr!("ui.cam.bad_offset").to_string())
}

/// The fixture holding the stock (one with a seat that is not set to hold nothing) and its
/// typed offset.
pub(crate) fn holder_of(f: &WorkholdingFields) -> Option<(String, String)> {
    // The one placed by itself first, as the engine takes it: one joined beside it runs in its offset.
    let holds = || f.uses.iter().filter(|u| u.holds());
    holds().find(|u| u.joined.is_none()).or_else(|| holds().next()).map(|u| (u.use_id().to_string(), u.offset.trim().to_string()))
}

/// The setup's offset as it should now read, when the fixture holding the stock changed, or its
/// offset did, since the setup's offset last followed it: that fixture's offset. `None` leaves
/// the setup's offset as typed.
pub fn followed_offset(f: &mut WorkholdingFields) -> Option<String> {
    let now = holder_of(f);
    if now == f.holder_was {
        return None;
    }
    f.holder_was = now.clone();
    let (_, typed) = now?;
    crate::manufacture_window::parse_offset(&typed).map(|v| crate::manufacture_window::offset_text(&v))
}

impl UseFields {
    /// What the setup knows this fixture by (`FixtureUse::use_id`).
    pub fn use_id(&self) -> &str {
        if self.id.is_empty() { &self.def.id } else { &self.id }
    }

    /// Whether it is the one the stock goes in.
    pub(crate) fn holds(&self) -> bool {
        seated(&self.def) && !self.table && !self.idle && self.place_beside.is_none()
    }

    /// Whether it is joined to the part or stock by a point of its own, not standing on the table.
    pub(crate) fn on_part(&self) -> bool {
        self.joint.as_ref().is_some_and(|j| j.to.is_some())
    }

    /// Whether where it is joined says how high the stock sits in it, not its grip.
    fn height_joined(&self) -> bool {
        self.holds() && !self.parallels && self.joined.as_ref().is_some_and(|j| !j.keep_grip)
    }
}

/// What a fixture's typed fields make, or why they can't.
pub(crate) fn config_of(doc: &Document, u: &UseFields) -> Result<FixtureConfig, String> {
    let mm = |v: &str| length_input::eval(doc, v, Kind::Length).map_err(|e| e.to_string());
    let opt = |v: &str| if v.trim().is_empty() { Ok(None) } else { mm(v).map(Some) };
    // A box still showing the jaws' own size is the jaws' own: sent blank.
    let own = |v: &str, shown: &str| if v.trim() == shown.trim() { Ok(None) } else { opt(v) };
    // The sizes are in the jaws already; a box that doesn't read is said.
    jaw_pick::typed_sizes(doc, u)?;
    let seat = u.def.seat.is_some() || !u.def.jaw_sets.is_empty();
    let parallels = if seat && u.parallels {
        Some(Parallels {
            height: mm(&u.parallel_height)?,
            fixed_thickness: mm(&u.parallel_fixed)?,
            moving_thickness: mm(&u.parallel_moving)?,
            length: own(&u.parallel_length, &u.length_shown)?,
        })
    } else {
        None
    };
    let on = u.on.as_ref().map(|fixture| Mount {
        fixture: fixture.clone(),
        station: u.station.max(1),
        turn: TURNS.get(u.on_turn).copied().unwrap_or_default(),
        at: u.on_at,
    });
    let mut config = FixtureConfig {
        name: String::new(),
        jaw_set: u.jaw_set.checked_sub(1).and_then(|i| u.def.jaw_sets.get(i)).map(|j| j.name.clone()),
        plain_jaws: u.plain_jaws && u.jaw_set == 0,
        gripper: u.gripper && u.def.jaw_sets.iter().any(|j| j.grips == JawGrip::Gripper),
        opening: match u.opening {
            _ if u.def.slide.is_none() => Opening::ToStock,
            1 if u.typed_on_part => Opening::ValueOnPart { mm: mm(&u.opening_value)? },
            1 => Opening::Value { mm: mm(&u.opening_value)? },
            2 => Opening::ToPart,
            _ => u.stock_left.map_or(Opening::ToStock, |past| Opening::ToLeft { past }),
        },
        grip: if seat && parallels.is_none() { own(&u.grip, &full_jaw(doc, u))? } else { None },
        turn: TURNS.get(u.turn).copied().unwrap_or_default(),
        on,
        parallels,
        cut: if seat && u.cut { Some(JawCut { into: mm(&u.cut_into)?, clearance: opt(&u.cut_clearance)?.unwrap_or(0.0), to: None }) } else { None },
        reversed: reversed_jaws(u),
    };
    // A saved setup left as it was keeps its name.
    if let Some(saved) = u.config.checked_sub(1).and_then(|i| u.def.configs.get(i)) {
        config.name = saved.name.clone();
        // A grip that follows the stock is still the saved setup, which names none.
        if on_any_stock(&config) != *saved && !(follows_stock(u) && same_saved(saved, &config)) {
            config.name.clear();
        }
    }
    Ok(config)
}

/// Read the library in `folder`; an empty folder reads nothing.
pub(crate) fn read_library(app: &mut SolveApp, f: &mut WorkholdingFields, folder: &str) {
    f.folder = folder.to_string();
    f.library.clear();
    f.default_fixture = None;
    f.library_note = None;
    if folder.trim().is_empty() {
        f.build.saved.clear();
        return;
    }
    match app.session.execute("cam.fixtures.library", &json!({ "folder": folder })) {
        Ok(answer) => {
            f.library = answer["fixtures"].as_array().into_iter().flatten().filter_map(|d| serde_json::from_value(d.clone()).ok()).collect();
            f.default_fixture = answer["default_fixture"].as_str().map(str::to_string);
            let skipped = answer["problems"].as_array().map_or(0, Vec::len);
            if skipped > 0 {
                f.library_note = Some(format!("{} {skipped}", tr!("ui.cam.fix_library_skipped")));
            } else if f.library.is_empty() {
                // Model files alone are not a library: each fixture is added to its list first.
                let listed = std::path::Path::new(folder).join(solidcraft_engine::cmd::manufacture_pick::LIBRARY_FILE).is_file();
                f.library_note = Some(if listed {
                    tr!("ui.cam.fix_library_empty").to_string()
                } else {
                    tr!("ui.cam.fix_library_not_here", folder = folder).to_string()
                });
            }
        }
        Err(e) => f.library_note = Some(crate::manufacture_shop_folder::why(folder, &e.to_string())),
    }
    f.build.read(app, folder, &f.library);
}

/// Fields for a new setup: no fixture until one is picked (George 2026-12-09: "I don't like the
/// setups having the Kurt vise in there by default"); a template the user picks brings its own fixtures.
pub fn new_fields() -> WorkholdingFields {
    WorkholdingFields::default()
}

/// Fields showing setup `s` (the program's JSON) as it was made.
pub fn edit_fields(doc: &Document, s: &Value) -> WorkholdingFields {
    let mut f = WorkholdingFields::default();
    let uses: Vec<FixtureUse> = serde_json::from_value(s["workholding"].clone()).unwrap_or_default();
    f.uses = uses.into_iter().map(|u| fields_of(doc, u)).collect();
    // Saved without a grip, it holds the full jaw height: it does not move because it was opened.
    for u in &mut f.uses {
        if u.holds() && !u.parallels && u.grip.is_empty() {
            u.grip = full_jaw(doc, u);
        }
    }
    f.holder_was = holder_of(&f);
    f.loaded = Some(list_param(doc, &f).unwrap_or(Value::Null));
    f.design = s["fixture_bodies"].as_array().into_iter().flatten().filter_map(|b| b.as_str().map(str::to_owned)).collect();
    f.design_was = Some(f.design.clone());
    f.build.on_machine = crate::manufacture_on_machine::OnMachine::opened(&s["offset_place"]);
    f.same_part = crate::manufacture_same_part::SamePartFields::opened(s);
    let avoid = serde_json::from_value::<Option<FixtureAvoid>>(s["fixture_avoid"].clone()).ok().flatten();
    clearance_opens(doc, &mut f, FixtureAvoid::of(avoid, None));
    f
}

fn clearance_opens(doc: &Document, f: &mut WorkholdingFields, avoid: FixtureAvoid) {
    f.clearance = [avoid.radial, avoid.axial].map(|mm| length_input::shown(doc, mm));
    f.clearance_was.clone_from(&f.clearance);
}

/// The setup's Clearance to fixtures, once there is something to stay off: beside them, and over
/// them (George, 2026-12-29: "separate Wall and Floor fields on the same line").
pub fn show_clearance(ui: &mut egui::Ui, doc: &Document, f: &mut WorkholdingFields) {
    if f.clearance_was.iter().all(String::is_empty) {
        clearance_opens(doc, f, FixtureAvoid::DEFAULT);
    }
    if f.uses.is_empty() && f.design.is_empty() && f.clearance == f.clearance_was {
        return;
    }
    // The short word leaves the two boxes room for their units in a narrow panel.
    ui_kit::with_row_label_tooltip(ui, tr!("ui.cam.fix_clearance_tip"), |ui| {
        ui_kit::with_own_unit(ui, length_input::unit(doc), |ui| {
            ui_kit::boxes_row(ui, tr!("ui.cam.fix_clear_row"), &[tr!("ui.cam_op_unit_wall"), tr!("ui.cam_op_unit_floor")], |ui, i| {
                if let Some(text) = f.clearance.get_mut(i) {
                    ui_kit::expr_row_positive(ui, tr!("ui.cam_op_fixture_clearance"), text);
                }
            });
        });
    });
}

/// The `fixture_avoid` parameter the two boxes make: `None` while they are as they opened. Both
/// emptied, they clear the setup's; one emptied is the shop's own distance. The shop's own distance
/// typed is the setup's own like any other, so it
/// stands over a person's default too.
pub fn clearance_param(doc: &Document, f: &WorkholdingFields) -> Result<Option<Value>, String> {
    let typed = f.clearance.each_ref().map(|t| t.trim());
    if typed == f.clearance_was.each_ref().map(|t| t.trim()) {
        return Ok(None);
    }
    if typed.iter().all(|t| t.is_empty()) {
        return Ok(Some(json!({"set": null})));
    }
    let bad = |reason: &str| tr!("ui.cam_op_bad_value", field = tr!("ui.cam_op_fixture_clearance"), reason = reason).to_string();
    let read = |text: &str, shop: f64| {
        if text.is_empty() { Ok(shop) } else { length_input::eval(doc, text, Kind::Length).map_err(|e| bad(&e.to_string())) }
    };
    let avoid = FixtureAvoid { radial: read(typed[0], FixtureAvoid::DEFAULT.radial)?, axial: read(typed[1], FixtureAvoid::DEFAULT.axial)? };
    if !avoid.is_valid() {
        return Err(bad(&typed.join(", ")));
    }
    Ok(Some(json!({"set": {"radial": avoid.radial, "axial": avoid.axial}})))
}

/// Fields for a NEW setup holding `uses` (a setup template's fixtures). The library is read on the
/// first frame as for any form; nothing is taken as already sent.
pub fn template_fields(doc: &Document, uses: &[FixtureUse]) -> WorkholdingFields {
    let uses = uses
        .iter()
        .map(|u| {
            let mut u = u.clone();
            // Placing refuses a grip with parallels.
            if u.config.parallels.is_some() {
                u.config.grip = None;
            }
            fields_of(doc, u)
        })
        .collect();
    WorkholdingFields { uses, ..WorkholdingFields::default() }
}

/// The `fixture_bodies` parameter the ticks make: `None` when an edit leaves them as they were,
/// or a new setup has none.
pub fn design_param(f: &WorkholdingFields) -> Option<Value> {
    match &f.design_was {
        Some(was) if *was == f.design => None,
        None if f.design.is_empty() => None,
        _ => Some(json!(f.design)),
    }
}

/// "Fixtures in the design": one tick per body of the design. A body ticked here stops being part
/// of the part (`part`, the Model section's ticks), and one ticked as the part again stops being a
/// fixture.
pub fn show_design(ui: &mut egui::Ui, f: &mut WorkholdingFields, bodies: &[String], part: &mut Vec<String>) {
    f.design.retain(|b| bodies.contains(b) && !part.contains(b));
    if bodies.len() < 2 {
        return;
    }
    ui_kit::text(ui, tr!("ui.cam.fix_design"), ui_kit::Text::Heading("cam_fix_design"));
    for body in bodies {
        let mut on = f.design.contains(body);
        ui.push_id(("cam_fix_design", body.as_str()), |ui| {
            if ui_kit::checkbox(ui, body, &mut on).changed() {
                if on {
                    f.design.push(body.clone());
                    f.design.sort_by_key(|b| bodies.iter().position(|x| x == b));
                    part.retain(|b| b != body);
                } else {
                    f.design.retain(|b| b != body);
                }
            }
        });
    }
}

/// Read the library on the form's first frame, and again when its folder (Preferences, or Choose)
/// changes. With none in Preferences, the shop's own folder is read when this computer has it
/// (the drive is asked on the form's first frame only; after that its cached answer is used).
pub fn refresh(app: &mut SolveApp, f: &mut WorkholdingFields) {
    let folder = crate::manufacture_fixture_view::library_folder(app, !f.read);
    if f.read && f.folder == folder {
        return;
    }
    let found = crate::manufacture_fixture_view::settle_folder(app);
    read_library(app, f, found.as_ref().map_or(&folder, |(_, now)| now));
    if let Some((was, now)) = found {
        let count = f.library.len().to_string();
        f.library_found = Some(tr!("ui.cam.fix_library_one_up", was = &was, now = &now, count = &count).to_string());
    }
    f.read = true;
}

pub(crate) fn list_param(doc: &Document, f: &WorkholdingFields) -> Result<Value, String> {
    serde_json::to_value(uses_of(doc, f)?).map_err(|e| e.to_string())
}

/// The fixtures the fields make, those still being placed left out.
pub(crate) fn uses_of(doc: &Document, f: &WorkholdingFields) -> Result<Vec<FixtureUse>, String> {
    let mut out = Vec::with_capacity(f.uses.len());
    let waiting = build::waiting(f);
    let holder = holder_of(f).map(|(id, _)| id);
    for u in &f.uses {
        // Its place, or that of what it stands on, still being worked out: sent once it has one.
        if waiting.contains(&u.use_id()) {
            continue;
        }
        let config = config_of(doc, u).map_err(|e| format!("{}: {e}", u.def.name))?;
        let joint = u.joint.as_ref().map(|j| j.read(doc)).transpose().map_err(|e| format!("{}: {e}", u.def.name))?;
        // (Where one on the part was last put, worked out again from its joint.)
        let at = match u.at {
            at if u.on_part() => at,
            _ if u.table => Some(table_at(doc, u).map_err(|e| format!("{}: {e}", u.def.name))?),
            _ => None,
        };
        let joined = match &u.joined {
            Some(j) if u.holds() => Some(j.read(doc).map_err(|e| format!("{}: {e}", u.def.name))?),
            _ => None,
        };
        // One joined beside the holder runs in the holder's offset: its own is kept for when it
        // holds something else.
        let shares = joined.is_some() && holder.as_deref() != Some(u.use_id());
        let offset = if shares { None } else { typed_offset(u).map_err(|e| format!("{}: {e}", u.def.name))? };
        out.push(FixtureUse {
            id: u.id.clone(),
            def: u.def.clone(),
            config,
            at,
            offset,
            idle: u.idle && !u.table,
            group: u.group.clone(),
            joined,
            joint,
            piece: u.piece.clone(),
            jaws: u.jaws.clone(),
        });
    }
    Ok(out)
}

/// The `workholding` parameter the fields make. `None` when an edit leaves the fixtures as they
/// were, or a new setup has none.
pub fn workholding_param(doc: &Document, f: &WorkholdingFields) -> Result<Option<Value>, String> {
    let list = list_param(doc, f)?;
    Ok(match &f.loaded {
        Some(loaded) if *loaded == list => None,
        None if f.uses.is_empty() => None,
        _ => Some(list),
    })
}

/// The definition with its saved setups and nickname left out, to tell a changed fixture from a
/// new setup saved or a name given.
fn without_configs(def: &FixtureDef) -> FixtureDef {
    FixtureDef { configs: Vec::new(), nickname: None, ..without_picks(def).into_owned() }
}

/// Ask for the library folder with the host's dialog; the form reads it on its next frame.
pub(crate) fn choose_folder(app: &mut SolveApp) {
    if app.services.pick_folder.is_none() {
        app.set_status(tr!("ui.cam.fix_no_picker").to_string(), true);
        return;
    }
    let current = app.preferences.cam_fixture_library.clone();
    app.pick_folder(&current, |app, path| {
        if let Some(p) = path {
            app.preferences.cam_fixture_library = p;
        }
    });
}

/// Save fixture `i`'s setup to the library under its typed name.
fn save_config(app: &mut SolveApp, f: &mut WorkholdingFields, i: usize) {
    let Some(u) = f.uses.get(i) else { return };
    let name = u.save_name.trim().to_string();
    let result = if name.is_empty() {
        Err(tr!("ui.cam.fix_save_needs_name").to_string())
    } else {
        config_of(&app.session.doc, u).and_then(|mut config| {
            // The grip that follows this job's stock is not the fixture's own.
            if follows_stock(u) {
                config.grip = None;
            }
            config = on_any_stock(&config);
            config.name = name;
            let p = json!({ "folder": f.folder, "fixture": u.def.id, "config": config });
            app.session.execute("cam.fixtures.config.save", &p).map(|_| config).map_err(|e| e.to_string())
        })
    };
    match result {
        Ok(config) => {
            let folder = f.folder.clone();
            read_library(app, f, &folder);
            if let Some(u) = f.uses.get_mut(i) {
                match u.def.configs.iter_mut().find(|c| c.name == config.name) {
                    Some(old) => *old = config.clone(),
                    None => u.def.configs.push(config.clone()),
                }
                u.config = u.def.configs.iter().position(|c| *c == config).map_or(0, |k| k + 1);
            }
            f.saved = Some((i, Ok(())));
        }
        Err(e) => f.saved = Some((i, Err(e))),
    }
}

/// How far the stock stands above the jaws on parallels nobody sized, mm (George, 2026-12-19).
pub(crate) const PARALLEL_SHOWS: f64 = 0.25 * 25.4;
/// A parallel's thickness nobody typed, mm: 1/8 in (George, 2026-12-19).
pub(crate) const PARALLEL_THICKNESS: f64 = 0.125 * 25.4;

/// Parallels ticked on or off. Ticked on, an empty box starts filled (George, 2026-12-17: nothing
/// blank): the height is the shop's (`shop`, as shown), else tall enough that the stock
/// (`stock_height`, mm) stands [`PARALLEL_SHOWS`] above the jaws, kept between 1/8 in and 1/8 in
/// under the jaw tops, and that the jaws stay on the bar under the part (`bar`, mm); each thickness
/// is [`PARALLEL_THICKNESS`].
pub(crate) fn tick_parallels(doc: &Document, u: &mut UseFields, shop: &str, stock_height: Option<f64>, bar: Option<f64>) {
    u.parallels = !u.parallels;
    if !u.parallels {
        return;
    }
    let len = |mm: f64| length_input::shown(doc, mm);
    if u.parallel_height.trim().is_empty() {
        u.parallel_height = if shop.trim().is_empty() {
            match (seat_of(u).map(|s| s.jaw_height), stock_height) {
                (Some(jaw), Some(h)) if jaw > 2.0 * PARALLEL_THICKNESS => {
                    let deepest = bar.map_or(f64::INFINITY, on_the_bar);
                    let least = PARALLEL_THICKNESS.min(deepest);
                    len((jaw - (h - PARALLEL_SHOWS).min(deepest)).clamp(PARALLEL_THICKNESS, jaw - least))
                }
                _ => String::new(),
            }
        } else {
            shop.to_string()
        };
    }
    for t in [&mut u.parallel_fixed, &mut u.parallel_moving] {
        if t.trim().is_empty() {
            *t = len(PARALLEL_THICKNESS);
        }
    }
}

/// The jaws `u` turns end for end, as its setup holds them.
fn reversed_jaws(u: &UseFields) -> Option<ReversedJaws> {
    let (fixed, moving) = (matches!(u.reversed, 1 | 2), matches!(u.reversed, 1 | 3));
    (u.def.slide.is_some() && (fixed || moving)).then(|| ReversedJaws { fixed, moving, turns: u.turns.clone() })
}

/// The jaws `u` holds with: the ones picked, or with "Gripper" ticked its gripper jaws. `None` for
/// the jaws the model shows.
fn set_of(u: &UseFields) -> Option<&JawSet> {
    match u.jaw_set.checked_sub(1) {
        Some(k) => u.def.jaw_sets.get(k),
        None => u.def.jaw_sets.iter().find(|j| u.gripper && !u.plain_jaws && j.grips == JawGrip::Gripper && j.seat.is_some()),
    }
}

/// The seat the stock stands in: the picked jaw set's, else the fixture's own; less high in jaws
/// turned end for end that hold it higher.
fn seat_of(u: &UseFields) -> Option<Seat> {
    let set = set_of(u);
    let seat = set.and_then(|j| j.seat).or(u.def.seat)?;
    let rise = rise_of(u);
    if rise == 0.0 {
        return Some(seat);
    }
    // The jaws' height is typed and the rise is read off the model: to the shop's tenth, like both.
    Some(Seat { jaw_height: ((seat.jaw_height - rise) / TENTH).round() * TENTH, ..seat })
}

/// The shop's tenth, 0.0001 in, in mm.
const TENTH: f64 = 0.00254;

/// How much higher the stock sits in `u`'s jaws as they are turned.
fn rise_of(u: &UseFields) -> f64 {
    let set = set_of(u);
    let turned = reversed_jaws(u).map(|r| r.of(set.map(|s| s.name.as_str())).into_iter().flatten().fold(0.0_f64, |most, t| most.max(t.rise)));
    let whole = set.and_then(|j| j.seat).or(u.def.seat).map_or(0.0, |s| s.jaw_height);
    turned.filter(|r| r.is_finite() && *r < whole).unwrap_or(0.0)
}

/// Takes from the setup as drawn how each reversed jaw turns, for the grip its box shows, and the
/// sizes of soft jaws nobody typed.
pub(crate) fn take_turns(f: &mut WorkholdingFields, made: &[FixtureUse]) {
    for u in &mut f.uses {
        let Some(drawn) = made.iter().find(|m| m.use_id() == u.use_id()) else { continue };
        if let Some(r) = drawn.config.reversed.as_ref().filter(|r| r.turns != u.turns) {
            u.turns.clone_from(&r.turns);
        }
        jaw_pick::take_blanks(u, drawn);
    }
}

/// Takes from the setup as drawn which jaws can be reversed, and where its dovetail doesn't sit.
pub(crate) fn take_said(f: &mut WorkholdingFields, drawn: &solidcraft_engine::cmd::manufacture_pick::Preview) {
    for u in &mut f.uses {
        let id = u.use_id().to_string();
        u.can_reverse = drawn.can_reverse.iter().find(|(on, _)| *on == id).map(|(_, can)| *can);
        u.dovetail_wrong = drawn.dovetail.iter().any(|v| said_of(v) == Some(&id));
    }
}

/// The fixture a finding about the stock's dovetail is of.
fn said_of(v: &SetupFinding) -> Option<&String> {
    match v {
        SetupFinding::TenonDoesNotFit { fixture, .. } | SetupFinding::JawSetMissing { fixture, .. } => Some(fixture),
        _ => None,
    }
}

/// Why the stock's dovetail isn't held, for the line over Save.
pub(crate) fn dovetail_wrong(f: &WorkholdingFields, found: &[SetupFinding]) -> Vec<String> {
    let line = |v: &SetupFinding| {
        let name = &f.uses.iter().find(|u| Some(u.use_id()) == said_of(v).map(String::as_str))?.def.name;
        Some(match v {
            SetupFinding::TenonDoesNotFit { reason, .. } => tr!("ui.cam.fix_dovetail_off", name = name, why = reason),
            _ => tr!("ui.cam.fix_dovetail_no_jaws", name = name),
        })
    };
    found.iter().filter_map(line).collect()
}

/// Which jaws are turned end for end: none, both, or the one on either side of the stock, by the
/// axes the view shows.
fn reversed_row(ui: &mut egui::Ui, u: &mut UseFields) {
    let turn = TURNS.get(u.turn).copied().unwrap_or_default();
    let Some([fixed, moving]) = solidcraft_engine::cmd::manufacture_reversed_jaws::sides(&u.def, turn) else { return };
    let (one, two) = (tr!("ui.cam.fix_reversed_one", side = fixed), tr!("ui.cam.fix_reversed_one", side = moving));
    let was = u.reversed;
    let mut picked = was;
    ui_kit::with_row_label_tooltip(ui, tr!("ui.cam.fix_reversed_tip"), |ui| {
        let label = tr!("ui.cam.fix_reversed");
        let ways = [tr!("ui.cam.fix_reversed_none"), tr!("ui.cam.fix_reversed_both"), &one, &two];
        // As made is always there; the others where the model shows a way to put the jaws back on.
        let can = |way: usize| way == 0 || u.can_reverse.is_none_or(|can| can.get(way - 1) == Some(&true));
        ui_kit::row(ui, label, |ui| {
            ui_kit::dropdown_menu(ui, "cam_fix_reversed", ways.get(was).copied().unwrap_or_default(), |ui| {
                for (way, words) in ways.iter().enumerate() {
                    let item = ui.add_enabled_ui(can(way), |ui| ui_kit::list_picker(ui, &format!("cam_fix_reversed_{way}"), words, way == was)).inner;
                    crate::scenario::publish_target(&format!("dialog:{label}:{words}"), item.rect);
                    let item = if can(way) { item } else { item.backing_on_disabled_hover_text(tr!("ui.cam.fix_reversed_no_way")) };
                    if item.clicked() {
                        picked = way;
                    }
                }
            });
        });
    });
    // An opening typed for the jaws as they were holds nothing now: they close by themselves.
    if picked != was {
        u.reversed = picked;
        (u.opening, u.opening_follows) = (0, true);
    }
}

/// A box left to its source shows the source's value and follows it when the source changes;
/// one typed over (or cleared) is the person's (George, 2026-12-17: nothing defaults to blank).
pub(crate) fn follow(text: &mut String, shown: &mut String, now: Option<String>) {
    let now = now.unwrap_or_default();
    if *text == *shown {
        text.clone_from(&now);
    }
    *shown = now;
}

/// How far under the part's bottom the jaws start, mm (.010 in), so the tool can finish its sides.
const UNDER_THE_PART: f64 = 0.254;

/// The deepest the jaws start on the `bar` left under the part to hold it by.
fn on_the_bar(bar: f64) -> f64 {
    (bar - UNDER_THE_PART).max(bar / 2.0)
}

/// The grip nobody typed: the stock stands [`PARALLEL_SHOWS`] above the jaws, so the tool has room
/// over them; at least half of thin stock is held, and never more than the jaws are high. With
/// `bar` under the part to hold it by, the jaws stay on that, below where its sides get cut.
fn starting_grip(jaw_height: f64, stock_height: f64, bar: Option<f64>) -> f64 {
    let grip = (stock_height - PARALLEL_SHOWS).max(stock_height / 2.0).min(jaw_height);
    bar.map_or(grip, |bar| grip.min(on_the_bar(bar)))
}

/// The full jaw height as a box shows it; blank without jaws.
fn full_jaw(doc: &Document, u: &UseFields) -> String {
    seat_of(u).map(|s| length_input::shown(doc, s.jaw_height)).unwrap_or_default()
}

/// How far the stock held by its grip alone sits above the vise's bed, mm: nothing carries it there
/// but parallels that high (Verify Vera, 2026-12-23). `None` on the bed, on parallels, in jaws cut
/// to the part, and while the grip doesn't read.
fn above_bed(doc: &Document, u: &UseFields) -> Option<f64> {
    let jaw = seat_of(u)?.jaw_height + rise_of(u);
    let grip = length_input::eval(doc, &u.grip, Kind::Length).ok()?;
    (u.holds() && !u.parallels && !u.cut && jaw - grip > 0.01).then_some(jaw - grip)
}

/// Whether the grip is still the one that follows the stock, not a typed one.
fn follows_stock(u: &UseFields) -> bool {
    u.holds() && !u.grip.is_empty() && u.grip == u.grip_shown
}

/// The boxes left alone show what they follow: the grip the stock's height (`stock_height`, mm;
/// `None` while it doesn't read, which leaves the grip as it is, within the jaws), the `bar` under
/// the part and the jaws', the parallels' length the jaws' width.
pub(crate) fn follow_jaws(doc: &Document, u: &mut UseFields, stock_height: Option<f64>, bar: Option<f64>) {
    let len = |mm: f64| length_input::shown(doc, mm);
    let (jaw, width) = seat_of(u).map_or((None, None), |s| (Some(s.jaw_height), s.jaw_width.map(len)));
    follow(&mut u.parallel_length, &mut u.length_shown, width);
    let full = full_jaw(doc, u);
    let was = std::mem::replace(&mut u.jaw_shown, full.clone());
    let alone = u.grip == u.grip_shown;
    // The whole jaw, kept from a saved setup or typed, stays the whole jaw when the jaws change.
    if !alone && u.grip == was {
        u.grip.clone_from(&full);
    }
    let now = match (u.holds(), jaw, stock_height.filter(|h| h.is_finite() && *h > 0.0)) {
        (true, Some(jaw), Some(h)) => len(starting_grip(jaw, h, bar)),
        // Never deeper than the jaws picked: it was worked out for the ones before.
        (true, Some(jaw), None) if alone && length_input::eval(doc, &u.grip, Kind::Length).is_ok_and(|g| g > jaw) => full,
        (true, Some(_), None) if !(alone && u.grip == was) => return,
        _ => full,
    };
    follow(&mut u.grip, &mut u.grip_shown, Some(now));
}

/// Whether the jaws, closed on the stock before and after, close on another width of it than the
/// setup is saved with: Save then moves the vise, whatever it was pressed for.
pub(crate) fn closes_elsewhere(u: &UseFields) -> bool {
    match u.opening_saved {
        Some(Opening::ToStock) if u.opening == 0 => u.stock_left.is_some(),
        Some(Opening::ToLeft { past }) if u.opening == 0 => {
            u.stock_left.is_none_or(|now| now.into_iter().zip(past).any(|(now, was)| (now - was).abs() > CUT_TO_SIZE))
        }
        _ => false,
    }
}

/// [`follow_jaws`] for every fixture of the setup, whether or not its card is in sight.
pub(crate) fn follow_stock(doc: &Document, f: &mut WorkholdingFields) {
    let (height, bar, last, sides_cut) = (f.stock_height, f.bar_under, f.last_stock, f.sides_cut);
    let left = if last { f.on_sides_left } else { Some(None) };
    f.uses.iter_mut().for_each(|u| {
        // Jaws closed on the part, once the stock is not an earlier setup's, close on the stock.
        if !last && u.opening == 2 {
            u.opening = 0;
        }
        // On the part once its sides are cut: before that, as after a first squaring, its finished
        // sides are inside the stock.
        if let Some(cut) = sides_cut.filter(|_| u.opening_follows) {
            u.opening = if last && cut { 2 } else { 0 };
        }
        if let Some(left) = left {
            u.stock_left = left;
        }
        follow_jaws(doc, u, height, bar);
    });
}

/// The picture of a kind of fixture.
pub(crate) fn kind_art(def: &FixtureDef) -> fn(&egui::Painter, egui::Rect) {
    match def.kind {
        FixtureKind::Vise | FixtureKind::Dovetail => art::vise,
        FixtureKind::Plate => art::riser,
        FixtureKind::Custom => art::clamp,
    }
}

/// The top of a piece's card: its picture and name, where it stands, whether it holds the stock,
/// and the button that takes it out. True when that was pressed.
fn card_head(ui: &mut egui::Ui, u: &UseFields, (called, folder): (&str, &str), on: Option<&str>, changed: bool, hidden: &mut bool) -> bool {
    let t = Tokens::get();
    let mut remove = false;
    let row = ui_kit::row_height();
    let stands = on.map(|name| tr!("ui.cam.fix_card_on", name = name).to_string());
    let mut name = stands.map_or_else(|| called.to_string(), |on| format!("{called} ({on})"));
    let small = |words: &str, ink| ui.painter().layout_no_wrap(words.to_owned(), egui::FontId::proportional(t.font_small), ink);
    let holds = u.holds().then(|| {
        if u.dovetail_wrong { small(tr!("ui.cam.fix_dovetail_badge"), t.warning) } else { small(tr!("ui.cam.fix_holds_stock"), t.form_success) }
    });
    let changed = changed.then(|| small(tr!("ui.cam.fix_piece_changed"), t.warning));
    let badge_in = |ui: &mut egui::Ui, words: std::sync::Arc<egui::Galley>, fill, ink| {
        let (at, drawn) = ui.allocate_exact_size(words.size() + egui::vec2(t.space_12, t.space_4), egui::Sense::hover());
        ui.painter().rect_filled(at, at.height() / 2.0, fill);
        ui.painter().galley(at.center() - words.size() / 2.0, words, ink);
        drawn
    };
    let badge = |ui: &mut egui::Ui, words| {
        let (fill, ink) = if u.dovetail_wrong { (t.warning.gamma_multiply(0.2), t.warning) } else { (t.form_success_fill, t.form_success) };
        badge_in(ui, words, fill, ink);
    };
    // In a narrow panel the name keeps the line to itself, never cut short for the badge.
    // What it stands on is left off first: its own row below says that too.
    let width = |words: &str| ui.painter().layout_no_wrap(words.to_owned(), egui::FontId::proportional(t.font_label), t.form_ink).size().x;
    let room = ui.available_width() - row * 3.3 - t.space_16 * 2.0;
    let mut long = width(&name);
    if long > room {
        name = called.to_string();
        long = width(&name);
    }
    // Two marks go on a line of their own, one after the other.
    let beside = changed.is_none() && holds.as_ref().is_none_or(|words| long + words.size().x + t.space_16 < room);
    let mut holds = holds;
    ui.horizontal(|ui| {
        let (at, art) = ui.allocate_exact_size(egui::vec2(row * 1.3, row), egui::Sense::hover());
        let what = crate::manufacture_fixture_hover::What::Library(&u.def);
        crate::manufacture_fixture_hover::paint(ui, at, folder, what, kind_art(&u.def));
        crate::manufacture_fixture_hover::show(ui, &art, folder, what, &u.def.name);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let (at, _) = ui.allocate_exact_size(egui::vec2(row, row), egui::Sense::hover());
            remove = ui_kit::icon_button_at(ui, at, "close", tr!("ui.cam.fix_remove")).clicked();
            crate::scenario::publish_target(&format!("cam:fix-remove:{}", u.use_id()), at);
            let (at, _) = ui.allocate_exact_size(egui::vec2(row, row), egui::Sense::hover());
            let label = if *hidden { tr!("ui.cam.fix_piece_show") } else { tr!("ui.cam.fix_piece_hide") };
            if ui_kit::icon_button_colored(ui, at, "eye", label, hidden.then_some(t.text_dim)).clicked() {
                *hidden = !*hidden;
            }
            crate::scenario::publish_target(&format!("cam:fix-eye:{}", u.use_id()), at);
            if let Some(words) = holds.take_if(|_| beside) {
                badge(ui, words);
            }
            // A name wider than the row goes under it, on as many lines as it takes.
            if long <= room {
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    ui_kit::text(ui, &name, ui_kit::Text::Cell);
                });
            }
        });
    });
    if long > room {
        ui_kit::text(ui, &name, ui_kit::Text::Report("cam_fix_name", false));
    }
    if holds.is_some() || changed.is_some() {
        ui.horizontal_wrapped(|ui| {
            if let Some(words) = holds {
                badge(ui, words);
            }
            if let Some(words) = changed {
                badge_in(ui, words, t.warning.gamma_multiply(0.2), t.warning).backing_on_hover_text(tr!("ui.cam.fix_piece_edited"));
            }
        });
    }
    if called != u.def.name {
        ui_kit::text(ui, &u.def.name, ui_kit::Text::Note("cam_fix_part_number"));
    }
    remove
}

/// How deep the stock sits in the jaws, marked while it follows the stock (or, holding none, the
/// jaws).
fn grip_row(ui: &mut egui::Ui, u: &mut UseFields, label: &str) {
    let mark = (!u.grip.is_empty() && u.grip == u.grip_shown)
        .then(|| page::follows(if u.holds() { tr!("ui.cam.fix_grip_follows_stock") } else { tr!("ui.cam.fix_follows_jaws") }));
    ui_kit::marked_expr_row(ui, label, &mut u.grip, tr!("ui.cam.fix_grip_hint"), mark);
}

/// The grip with how far that leaves the stock above the vise's bed beside it (George, 2026-12-30).
/// On the bed it says 0 instead of going away, or the grip's box would change its width while it is
/// typed in.
fn grip_and_bed(doc: &Document, ui: &mut egui::Ui, u: &mut UseFields) {
    if !u.holds() || seat_of(u).is_none() {
        return grip_row(ui, u, tr!("ui.cam.fix_grip"));
    }
    page::pair(
        ui,
        u,
        |ui, u| {
            let at = ui.scope(|ui| grip_row(ui, u, tr!("ui.cam.fix_grip"))).response.rect;
            crate::scenario::publish_target("cam:fix-grip", at);
        },
        |ui, u| {
            let reads = length_input::eval(doc, &u.grip, Kind::Length).is_ok();
            let above = above_bed(doc, u).unwrap_or(0.0);
            let up = if reads { crate::manufacture_window::tenths(doc, above) } else { "-".to_string() };
            // As deep as jaws turned round go, the stock sits on what is under them.
            let on_step = rise_of(u) > 0.0 && (above - rise_of(u)).abs() < TENTH;
            let tip = match (on_step, u.reversed) {
                // Only one jaw is turned: nothing is under the stock at the other.
                (true, 2 | 3) => tr!("ui.cam.fix_on_one_step_tip"),
                (true, _) => tr!("ui.cam.fix_on_step_tip"),
                _ => tr!("ui.cam.fix_above_bed_tip"),
            };
            ui_kit::with_row_label_tooltip(ui, tip, |ui| {
                let at = ui_kit::value_row(ui, tr!("ui.cam.fix_above_bed"), &up).rect;
                crate::scenario::publish_target("cam:fix-above-bed", at);
            });
        },
    );
}

/// The row went from way of closing `was` to the one now in `u`. A typed opening starts as far open
/// as the vise is right then, `now` mm, else as its model is drawn (George, 2026-12-31: "It should
/// just show what it was automatically doing, so I can adjust it from there").
fn opening_picked(doc: &Document, u: &mut UseFields, was: usize, now: Option<f64>) {
    u.opening_follows &= u.opening == was;
    if let Some(slide) = u.def.slide.filter(|_| u.opening == 1 && was != 1) {
        u.opening_value = length_input::shown_up(doc, now.filter(|mm| mm.is_finite()).unwrap_or(slide.model_opening));
    }
}

/// How far the jaws are open: closed on the stock, typed, or on the part.
fn opening_rows(doc: &Document, ui: &mut egui::Ui, u: &mut UseFields, last_stock: bool, now: Option<f64>) {
    if u.def.slide.is_none() {
        return;
    }
    let kinds = [tr!("ui.cam.fix_opening_closed"), tr!("ui.cam.fix_opening_typed"), tr!("ui.cam.fix_opening_part")];
    let kinds = if last_stock { &kinds[..] } else { &kinds[..2] };
    let was = (u.opening, u.opening_value.clone());
    ui_kit::choice_row(ui, tr!("ui.cam.fix_opening"), "cam_fix_opening", &mut u.opening, kinds);
    opening_picked(doc, u, was.0, now);
    if u.opening == 1 {
        ui_kit::expr_row(ui, tr!("ui.cam.fix_opening_value"), &mut u.opening_value);
    }
    if (u.opening, &u.opening_value) != (was.0, &was.1) {
        u.typed_on_part = last_stock;
    }
    if last_stock && closes_elsewhere(u) {
        ui_kit::text(ui, tr!("ui.cam.fix_closes_elsewhere"), ui_kit::Text::Note("cam_fix_closes_elsewhere"));
    }
}

/// Which way the jaws are, and what the stock sits on in them: the grip, or the parallels.
/// What a right-click asked for the parallels' height, for [`my_defaults::setup_act`].
fn jaw_rows(
    doc: &Document,
    ui: &mut egui::Ui,
    u: &mut UseFields,
    shop_height: &str,
    (stock_height, bar): (Option<f64>, Option<f64>),
    (on_sides, left_on): (Option<f64>, &[SetupFinding]),
    own: &my_defaults::Saved,
    shop: Option<&solidcraft_cam_library::shop_defaults::ShopDefaults>,
) -> Option<my_defaults::Ask> {
    let mut asked = None;
    if u.def.slide.is_some() {
        reversed_row(ui, u);
    }
    if u.def.seat.is_none() && u.def.jaw_sets.is_empty() {
        return None;
    }
    if ui_kit::checkbox_row_with_help(ui, "cam_fix_parallels", tr!("ui.cam.fix_parallels"), u.parallels, tr!("ui.cam.fix_parallels_tip")) {
        tick_parallels(doc, u, shop_height, stock_height, bar);
    }
    if u.parallels {
        asked = my_defaults::setup_row(doc, own, shop, ui, Own::ParallelsHeight, &mut u.parallel_height, |ui, text| {
            ui_kit::expr_row(ui, tr!("ui.cam.fix_parallel_height"), text);
        });
        ui_kit::expr_row(ui, tr!("ui.cam.fix_parallel_fixed"), &mut u.parallel_fixed);
        ui_kit::expr_row(ui, tr!("ui.cam.fix_parallel_moving"), &mut u.parallel_moving);
        let follows = !u.parallel_length.is_empty() && u.parallel_length == u.length_shown;
        let mark = follows.then(|| page::follows(tr!("ui.cam.fix_follows_jaws")));
        ui_kit::marked_expr_row(ui, tr!("ui.cam.fix_parallel_length"), &mut u.parallel_length, tr!("ui.cam.fix_parallel_length_hint"), mark);
    } else if !u.cut && !u.height_joined() {
        grip_and_bed(doc, ui, u);
        if let Some(by) = on_sides {
            let by = crate::manufacture_window::tenths(doc, by);
            ui_kit::text(ui, &tr!("ui.cam.fix_jaws_on_sides", by = &by), ui_kit::Text::Note("cam_fix_on_sides"));
        }
    }
    let on_part = u.opening == 2 || (u.opening == 1 && u.typed_on_part);
    // Closed on the stock left, the jaws stand where its sides are; the bed under the part's bottom.
    let on_left = u.opening == 0 && u.stock_left.is_some();
    let said = |f: &&SetupFinding| on_part || (on_left && matches!(f, SetupFinding::StockLeftWhereHeld { on_bed: true, .. }));
    let left_on: Vec<SetupFinding> = left_on.iter().filter(said).cloned().collect();
    for (id, line) in left_lines(doc, u.use_id(), &left_on) {
        ui_kit::text(ui, &line, ui_kit::Text::Note(id));
    }
    asked
}

/// `u` as the library's `lib` again, with the setups saved for it here. A new component comes in when
/// the setup is saved; one changed in Design stays there. The joint points it had are the answer.
pub(crate) fn as_in_library(u: &mut UseFields, lib: &FixtureDef) -> Vec<Frame> {
    u.piece = None;
    let configs = std::mem::take(&mut u.def.configs);
    let were = std::mem::take(&mut u.def.stations);
    let named = u.jaw_set.checked_sub(1).and_then(|k| u.def.jaw_sets.get(k)).map(|j| j.name.clone());
    let stepped = u.jaw_set.checked_sub(1).and_then(|k| u.def.jaw_sets.get(k)).is_some_and(|j| step_of(j).is_some());
    let blanks = jaw_pick::blanks_on(u).cloned();
    let jaws = sides_of(&u.def, named.as_deref()).map(|n| n.map(str::to_string));
    u.def = FixtureDef { configs, ..lib.clone() };
    // The jaws that were on go on again, as the library has them now.
    if stepped && jaw_pick::put_step(u) {
        // A step cut in the vise's own jaws is cut again.
    } else if blanks.is_some_and(|b| jaw_pick::put_blanks(u, &b)) {
        // Soft jaws of their own size stay that size.
    } else if named.is_some() {
        jaw_pick::put_on(u, [jaws[0].as_deref(), jaws[1].as_deref()]);
    }
    were
}

/// The setup's other fixtures the library has changed since, as it has them now. Those changed in the
/// design stay as they are: each has a button of its own.
fn others_as_in_library(app: &SolveApp, f: &mut WorkholdingFields) {
    for i in 0..f.uses.len() {
        let Some(u) = f.uses.get_mut(i) else { continue };
        let changed = u.piece.as_ref().is_some_and(|p| crate::manufacture_fixture_view::piece_state(app, p).0 != PieceNow::AsInLibrary);
        if changed || only_in_design(&u.def) {
            continue;
        }
        let lib = f.library.iter().find(|d| d.id == u.def.id && without_configs(d) != without_configs(&u.def));
        if let Some(lib) = lib {
            let (id, were) = (u.use_id().to_string(), as_in_library(u, lib));
            build::keep_on(f, &id, &were);
        }
    }
}

/// One fixture's rows. True when it is to be removed.
fn use_rows(app: &mut SolveApp, ui: &mut egui::Ui, f: &mut WorkholdingFields, i: usize) -> bool {
    // Only a right-click's menu says the shop's value: no file is read for a form left open.
    let shop = ui_kit::row_menu_wanted(ui.ctx()).then(|| crate::manufacture_window::shop_defaults(app)).flatten();
    let own = app.preferences.cam_my_defaults.clone();
    let mut parallels = None;
    let doc = &app.session.doc;
    // What it can stand on: any other with a joint point that does not stand on this one.
    let others: Vec<(String, String)> = f.uses.get(i).map(|u| build::parents(f, u.use_id())).unwrap_or_default();
    let was_on = f.uses.get(i).and_then(|u| u.on.clone());
    let only_here = f.uses.get(i).is_some_and(|u| only_in_design(&u.def));
    let library_def = f.uses.get(i).filter(|_| !only_here).and_then(|u| f.library.iter().find(|d| d.id == u.def.id)).cloned();
    let (can_keep, mut keep) = (!f.folder.is_empty(), false);
    // The fixture holding the stock, when it is another, and where one put on the table starts.
    let holder = f.uses.iter().enumerate().find(|(k, o)| *k != i && o.holds() && o.joined.is_none()).map(|(_, o)| o.use_id().to_string());
    let beside = build::beside(f, true);
    let mut moving = f.uses.get(i).is_some_and(|u| f.build.moving.as_deref() == Some(u.use_id()));
    let mut takes_stock = false;
    let hold_note = f.hold_note.clone();
    let last_stock = f.last_stock;
    let mut hold = None;
    let mut joints_were = None;
    let mut the_others = false;
    let on_name = was_on.as_ref().and_then(|on| f.uses.iter().find(|o| o.use_id() == on)).map(|o| f.called(o).to_string());
    let (stock_height, bar) = (f.stock_height, f.bar_under);
    let main = holder_of(f).map(|(id, _)| id);
    let was_joined = joint::holds(f);
    let (mut back, mut role, mut picked) = (false, false, None);
    let taken = f.uses.get(i).map(|u| offsets_taken(f, u.use_id())).unwrap_or_default();
    // With one vise the opening follows the stock and the offset is the setup's: both go under
    // More until there is another vise to tell it from (George, 2026-12-29).
    let several = f.uses.iter().filter(|u| seated(&u.def)).count() > 1;
    let mut own_offset = false;
    // Anything but the usual in them stays in sight (Verify Vera, 2026-12-29).
    let (opening_out, offset_out) = f.uses.get(i).map_or((several, several), |u| (several || u.opening != 0, several || offset_of_its_own(u)));
    let mut hidden = f.uses.get(i).is_some_and(|u| f.hidden.iter().any(|h| h == u.use_id()));
    let was_hidden = hidden;
    let on_table = crate::manufacture_on_machine::on_the_table(doc, f, i);
    // What a person did to a piece that is a component of the design.
    let changed = f
        .uses
        .get(i)
        .and_then(|u| u.piece.as_ref())
        .map(|p| crate::manufacture_fixture_view::piece_state(app, p).0)
        .filter(|now| *now != PieceNow::AsInLibrary);
    let jaws_changed = f
        .uses
        .get(i)
        .and_then(|u| u.jaws.as_ref())
        .map(|p| crate::manufacture_fixture_view::piece_state(app, p).0)
        .filter(|now| *now != PieceNow::AsInLibrary);
    let moved = f.uses.get(i).is_some_and(|u| u.piece.iter().chain(&u.jaws).any(|p| crate::manufacture_fixture_view::piece_state(app, p).2));
    let (called, folder) = (f.uses.get(i).map(|u| f.called(u).to_string()).unwrap_or_default(), f.folder.clone());
    let drawn = f.build.not_drawn.is_none();
    let Some(u) = f.uses.get_mut(i) else { return false };
    follow_jaws(doc, u, stock_height, bar);
    let is_changed = matches!(changed, Some(PieceNow::Edited));
    let remove = card_head(ui, u, (&called, &folder), on_name.as_deref(), is_changed, &mut hidden);
    if let Some(g) = &u.group {
        ui_kit::text(ui, &tr!("ui.cam.fix_from_saved", name = g.name.as_str()), ui_kit::Text::Note("cam_fix_from_saved"));
    }
    if moved {
        ui_kit::text(ui, tr!("ui.cam.fix_piece_elsewhere"), ui_kit::Text::Note("cam_fix_piece_elsewhere"));
    }
    if only_here {
        if let Some(PieceNow::Lost(why)) = &changed {
            ui_kit::text(ui, &tr!("ui.cam.fix_piece_lost", why = why.as_str()), ui_kit::Text::Error("cam_fix_piece_lost"));
            // It is made from its sizes again when the setup is saved.
            if ui_kit::icon_label_button(ui, tr!("ui.cam.fix_plate_again"), "plus", true, false).clicked() {
                u.piece = None;
            }
        }
        // Another change is said by the mark at the card's top.
        if !matches!(changed, Some(PieceNow::Lost(_))) {
            let button = ui_kit::icon_label_button(ui, tr!("ui.cam.fix_plate_keep"), "save", can_keep, false);
            keep = button.on_hover_text(tr!("ui.cam.fix_plate_keep_tip")).clicked();
        }
    }
    if fixture_read_from_design(&app.session, &u.def) {
        ui_kit::text(ui, tr!("ui.cam.fix_file_gone"), ui_kit::Text::Note("cam_fix_file_gone"));
    }
    // (One changed in Design has its button at the end of the card.)
    if let Some(lib) = &library_def
        && !is_changed
        && (changed.is_some() || without_configs(lib) != without_configs(&u.def))
    {
        match &changed {
            Some(PieceNow::Lost(why)) => {
                ui_kit::text(ui, &tr!("ui.cam.fix_piece_lost", why = why.as_str()), ui_kit::Text::Error("cam_fix_piece_lost"));
            }
            _ => {
                ui_kit::text(ui, tr!("ui.cam.fix_changed"), ui_kit::Text::Note("cam_fix_changed"));
            }
        }
        let button = ui_kit::icon_label_button(ui, tr!("ui.cam.fix_use_library"), "library", true, false);
        crate::scenario::publish_target(&format!("cam:fix-use-library:{}", u.use_id()), button.rect);
        if button.backing_on_hover_text(tr!("ui.cam.fix_use_library_tip")).clicked() {
            joints_were = Some(as_in_library(u, lib));
            the_others = true;
        }
    }
    // A saved setup picked fills the rows; a row changed afterwards makes it "as set here".
    let mut names = vec![tr!("ui.cam.fix_config_typed").to_string()];
    names.extend(u.def.configs.iter().map(|c| c.name.clone()));
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let before = u.config;
    if !u.def.configs.is_empty() {
        ui_kit::choice_row(ui, tr!("ui.cam.fix_config"), "cam_fix_config", &mut u.config, &names);
    }
    if u.config != before
        && let Some(saved) = u.config.checked_sub(1).and_then(|k| u.def.configs.get(k)).cloned()
    {
        // Where it stands is this setup's; the saved setup is its jaws, turn, opening and parallels.
        let new = use_fields(doc, u.def.clone(), &saved, None);
        let opening_follows = saved.opening == Opening::ToStock;
        *u = UseFields {
            id: u.id.clone(),
            at: u.at,
            joined: u.joined.clone(),
            joint: u.joint.clone(),
            piece: u.piece.clone(),
            jaws: u.jaws.clone(),
            on: u.on.clone(),
            station: u.station,
            on_turn: u.on_turn,
            on_at: u.on_at,
            opening_saved: u.opening_saved,
            opening_follows,
            typed_on_part: last_stock,
            idle: u.idle,
            group: u.group.clone(),
            table: u.table,
            table_x: u.table_x.clone(),
            table_y: u.table_y.clone(),
            table_z: u.table_z.clone(),
            table_turn: u.table_turn,
            table_base: u.table_base,
            place_beside: u.place_beside.clone(),
            offset: u.offset.clone(),
            ..new
        };
    }
    let holds = seated(&u.def) && u.def.slide.is_some() && !(u.table || u.idle);
    if jaw_pick::is_vise(&u.def) || !u.def.jaw_sets.is_empty() {
        jaw_pick::show(ui, doc, u, &mut f.build.jaw, &folder, holds);
    }
    if holds {
        if let Some(now) = jaws_changed.filter(|_| u.cut && u.jaws.is_some()) {
            match &now {
                PieceNow::Lost(why) => ui_kit::text(ui, &tr!("ui.cam.fix_piece_lost", why = why.as_str()), ui_kit::Text::Error("cam_fix_jaws_lost")),
                _ => ui_kit::text(ui, tr!("ui.cam.fix_jaws_edited"), ui_kit::Text::Note("cam_fix_jaws_edited")),
            };
            let again = ui_kit::icon_label_button(ui, tr!("ui.cam.fix_jaws_again"), "cam_fixture", true, false);
            if again.backing_on_hover_text(tr!("ui.cam.fix_jaws_again_tip")).clicked() {
                // New ones are cut when the setup is saved; the changed ones stay in the design.
                u.jaws = None;
            }
        }
        if u.cut {
            if !u.height_joined() {
                grip_row(ui, u, tr!("ui.cam.fix_cut_depth"));
            }
            page::pair(
                ui,
                u,
                |ui, u| {
                    ui_kit::expr_row(ui, tr!("ui.cam.fix_cut_into"), &mut u.cut_into);
                },
                |ui, u| {
                    ui_kit::expr_row(ui, tr!("ui.cam.fix_cut_clearance"), &mut u.cut_clearance);
                },
            );
        }
    }
    if seated(&u.def) {
        let kinds = [tr!("ui.cam.fix_holds_stock"), tr!("ui.cam.fix_holds_nothing")];
        let was = usize::from(u.table || u.idle);
        let mut empty = was;
        ui_kit::choice_row(ui, tr!("ui.cam.fix_role"), "cam_fix_role", &mut empty, &kinds);
        if empty != was {
            role = true;
            if empty == 0 && holder.is_some() && u.place_beside.is_none() {
                // Another vise holds the stock: the stock moves into this one and the vises
                // all stay where they stand (worked out with the rest of the setup).
                hold = Some(u.use_id().to_string());
            } else if empty == 0 {
                takes_stock = true;
            } else if u.on.is_some() {
                (u.idle, u.joined) = (true, None);
            } else {
                (u.table, u.joined) = (true, None);
                if u.table_x.trim().is_empty() {
                    u.place_beside = beside.clone().filter(|b| b != u.use_id());
                }
            }
        }
        // Joined beside the one that holds the stock, it runs in that one's offset.
        if u.joined.is_none() || main.as_deref().is_none_or(|m| m == u.use_id()) {
            own_offset = true;
            if offset_out {
                offset_row(ui, u, &taken);
            }
            if typed_offset(u).is_err() {
                ui_kit::text(ui, tr!("ui.cam.bad_offset"), ui_kit::Text::Error("cam_fix_offset_bad"));
            }
        }
        if u.def.seat.is_some() {
            let was = f.build.joining.as_ref().is_some_and(|j| j.id == u.use_id());
            if piece_joint::picked_in_row(u) {
                picked = joint::place_row(ui, u, &f.build, on_name.as_deref(), drawn);
            }
            if picked.is_some() {
                f.build.joining = (picked == Some(Place::Part)).then(|| Joining { id: u.use_id().to_string(), point: None, wrong: None });
                f.build.piece = None;
            }
            back = joint::show_rows(ui, u, &mut f.build.joining, drawn) || (picked == Some(Place::Automatic) && u.joined.is_some());
            // The points to click are on its jaws: it has to be seen.
            let joins = f.build.joining.as_ref().is_some_and(|j| j.id == u.use_id());
            hidden &= was || !joins;
            if joins && !was {
                (f.build.joint, f.build.piece) = (None, None);
            }
        }
        if let Some((_, why)) = hold_note.as_ref().filter(|(id, _)| id == u.use_id()) {
            ui_kit::text(ui, &tr!("ui.cam.fix_hold_failed", why = why), ui_kit::Text::Error("cam_fix_hold_failed"));
        }
    }
    let mut asked = piece_joint::show_rows(ui, u, &called, on_name.as_deref(), &mut f.build, drawn);
    match picked {
        Some(Place::Fixture) => asked = Asked::Join,
        // One joined both ways comes off the part first.
        Some(Place::Automatic) if u.joined.is_none() && u.joint.is_some() => asked = Asked::TakeOff,
        _ => {}
    }
    // The points to click are on it: it has to be seen.
    hidden &= asked != Asked::Join;
    if u.on.is_none() && u.joint.is_none() {
        if u.place_beside.is_some() {
            ui_kit::text(ui, tr!("ui.cam.fix_table_placing"), ui_kit::Text::Note("cam_fix_table_placing"));
        } else if u.table {
            ui_kit::with_row_label_tooltip(ui, tr!("ui.cam.fix_table_tip"), |ui| {
                // Two pairs, so Tab goes X, Y, Z, turned.
                page::pair(
                    ui,
                    u,
                    |ui, u| {
                        ui_kit::expr_row(ui, tr!("ui.cam.fix_table_x"), &mut u.table_x);
                    },
                    |ui, u| {
                        ui_kit::expr_row(ui, tr!("ui.cam.fix_table_y"), &mut u.table_y);
                    },
                );
                page::pair(
                    ui,
                    u,
                    |ui, u| {
                        ui_kit::expr_row(ui, tr!("ui.cam.fix_table_z"), &mut u.table_z);
                    },
                    |ui, u| {
                        ui_kit::choice_row(ui, tr!("ui.cam.fix_table_turn"), "cam_fix_table_turn", &mut u.table_turn, &TURN_NAMES);
                    },
                );
            });
        }
    }
    // (A joint says what it stands on, and where.)
    if u.joint.is_none() && (!others.is_empty() || u.on.is_some()) {
        let mut names = vec![tr!("ui.cam.fix_on_table").to_string()];
        names.extend(others.iter().map(|(_, n)| n.clone()));
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        let mut on = u.on.as_ref().and_then(|id| others.iter().position(|(o, _)| o == id)).map_or(0, |k| k + 1);
        ui_kit::choice_row(ui, tr!("ui.cam.fix_on"), "cam_fix_on", &mut on, &names);
        u.on = on.checked_sub(1).and_then(|k| others.get(k)).map(|(id, _)| id.clone());
        if u.on.is_some() {
            ui_kit::choice_row(ui, tr!("ui.cam.fix_on_turn"), "cam_fix_on_turn", &mut u.on_turn, &TURN_NAMES);
        }
        if ui_kit::checkbox_row(ui, "cam_fix_move", tr!("ui.cam.fix_move"), moving) {
            moving = !moving;
        }
        if moving {
            ui_kit::text(ui, tr!("ui.cam.fix_move_tip"), ui_kit::Text::Note("cam_fix_move_tip"));
        }
    }
    let mut to_design = false;
    if !matches!(changed, Some(PieceNow::Lost(_))) {
        let button = ui_kit::icon_label_button(ui, tr!("cmd.cam.setup.fixture_in_design"), "edit", true, false);
        crate::scenario::publish_target(&format!("cam:fix-design:{}", u.use_id()), button.rect);
        to_design = button.backing_on_hover_text(tr!("ui.cam.fix_in_design_tip")).clicked();
    }
    let mut save_there = None;
    if is_changed && !only_here && can_keep {
        save_there = to_library::rows(ui, &mut f.to_library, u, library_def.as_ref());
    } else {
        to_library::said(ui, &f.to_library, u.use_id());
    }
    if let Some(lib) = library_def.as_ref().filter(|_| is_changed) {
        let button = ui_kit::icon_label_button(ui, tr!("ui.cam.fix_use_library"), "library", true, false);
        if button.backing_on_hover_text(tr!("ui.cam.fix_piece_fresh_tip")).clicked() {
            joints_were = Some(as_in_library(u, lib));
        }
    }
    // What a person sets less often, folded: egui keeps each fold as it was left.
    let (mut save, mut save_jaws) = (false, false);
    let can_save = library_def.is_some() && !f.folder.is_empty();
    let (shop_height, stock_up) = (&f.parallels_height, (f.stock_height, f.bar_under));
    let sides = (f.on_sides.iter().find(|(id, _)| id == u.use_id()).map(|(_, by)| *by), f.left_on.as_slice());
    let now_open = f.openings.iter().find(|(id, _)| id == u.use_id()).map(|(_, mm)| *mm);
    if opening_out {
        opening_rows(doc, ui, u, last_stock, now_open);
    }
    if u.holds() {
        parallels = jaw_rows(doc, ui, u, shop_height, stock_up, sides, &own, shop.as_ref());
    }
    ui_kit::section(ui, "cam_fix_more", tr!("ui.cam.fix_more"), false, |ui| {
        ui_kit::choice_row(ui, tr!("ui.cam.fix_turn"), "cam_fix_turn", &mut u.turn, &TURN_NAMES);
        if !opening_out {
            opening_rows(doc, ui, u, last_stock, now_open);
        }
        if own_offset && !offset_out {
            offset_row(ui, u, &taken);
        }
        if !u.holds() {
            parallels = jaw_rows(doc, ui, u, shop_height, stock_up, sides, &own, shop.as_ref());
        }
        if on_table {
            crate::manufacture_on_machine::show_rows(ui, &mut f.build.on_machine, &u.def.name);
        }
        if can_save {
            ui_kit::text_row(ui, tr!("ui.cam.fix_save_name"), &mut u.save_name, tr!("ui.cam.fix_save_name_hint"));
            save = ui_kit::icon_label_button(ui, tr!("ui.cam.fix_save"), "save", true, false).clicked();
            save_jaws = jaw_pick::save_rows(ui, u);
        }
    });
    let id = u.use_id().to_string();
    let now_on = u.on.clone();
    if to_design {
        f.to_design = Some(id.clone());
    }
    if hidden != was_hidden {
        f.hidden.retain(|h| *h != id);
        if hidden {
            f.hidden.push(id.clone());
        }
        ui.ctx().request_repaint();
    }
    // A row changed since a saved setup was picked: it is now set here.
    if let Some(saved) = u.config.checked_sub(1).and_then(|k| u.def.configs.get(k))
        && config_of(doc, u).is_ok_and(|c| c.name != saved.name)
    {
        u.config = 0;
    }
    if let Some(were) = joints_were {
        build::keep_on(f, &id, &were);
    }
    if the_others {
        others_as_in_library(app, f);
    }
    if moving {
        f.build.moving = Some(id.clone());
        f.build.piece = None;
    } else if f.build.moving.as_ref() == Some(&id) {
        f.build.moving = None;
    }
    if now_on != was_on {
        match now_on {
            // Its first joint point nothing stands on; another one is clicked in the view.
            Some(parent) => {
                let joint = build::free_joint_on(f, &parent, &id).unwrap_or(1);
                build::stand_on(f, &id, &parent, joint);
            }
            None => build::stand_on_table(f, &id),
        }
    }
    if takes_stock {
        build::take_stock(f, &id);
    }
    // (The stock moved into another vise, `hold`, really moves: the setup then takes that one's
    // offset, as between vises placed by themselves.)
    if role && (was_joined || joint::holds(f)) {
        joint::keep_offset(f, main);
    }
    match asked {
        Asked::Nothing => {}
        Asked::Join => piece_joint::start(f, &id),
        Asked::TakeOff => piece_joint::take_off(f, &id),
    }
    if back {
        joint::back_to_automatic(f, &id);
    }
    if hold.is_some() {
        f.hold = hold;
        f.hold_note = None;
    }
    if let Some(ask) = parallels {
        // Parallels ticked on another fixture of this setup start the same way.
        f.parallels_height = f.uses.get(i).map(|u| u.parallel_height.clone()).unwrap_or_default();
        my_defaults::setup_act(&app.session.doc, &mut app.preferences.cam_my_defaults, Own::ParallelsHeight, ask);
    }
    if save {
        save_config(app, f, i);
    }
    if save_jaws {
        f.saved = Some((i, jaw_pick::save_blanks(app, f, i)));
    }
    if let Some(ask) = save_there {
        to_library::start(app, ui.ctx(), f, &id, ask);
    }
    if keep {
        f.build.notes.clear();
        if let Err(why) = build::plate_to_library(app, f, i) {
            f.build.notes.push(why);
        }
    }
    match &f.saved {
        Some((k, Ok(()))) if *k == i => {
            ui_kit::text(ui, tr!("ui.cam.fix_saved"), ui_kit::Text::Note("cam_fix_saved"));
        }
        Some((k, Err(e))) if *k == i => {
            ui_kit::text(ui, e, ui_kit::Text::Error("cam_fix_save_error"));
        }
        _ => {}
    }
    remove
}

/// Whether the setup has nothing at all to hold its stock: no piece from the library and no body of
/// the design.
pub(crate) fn nothing_holds(f: &WorkholdingFields) -> bool {
    f.uses.is_empty() && f.design.is_empty()
}

/// What is said in the card of vise `id` of what the last setup leaves where it is placed.
fn left_lines(doc: &Document, id: &str, found: &[SetupFinding]) -> Vec<(&'static str, String)> {
    let line = |f: &SetupFinding| {
        let SetupFinding::StockLeftWhereHeld { fixture, on_bed, by } = f else { return None };
        let by = by.map(|by| crate::manufacture_window::tenths(doc, by));
        (fixture == id).then(|| match (on_bed, by) {
            (false, Some(by)) => ("cam_fix_left_on_sides", tr!("ui.cam.fix_left_on_sides", by = &by).to_string()),
            (false, None) => ("cam_fix_left_on_sides", tr!("ui.cam.fix_left_on_sides_unknown").to_string()),
            (true, Some(by)) => ("cam_fix_left_on_bottom", tr!("ui.cam.fix_left_on_bottom", by = &by).to_string()),
            (true, None) => ("cam_fix_left_on_bottom", tr!("ui.cam.fix_left_on_bottom_unknown").to_string()),
        })
    };
    found.iter().filter_map(line).collect()
}

/// The vises whose jaws hold the part's own sides with stock still on them, and by how much, mm.
pub(crate) fn on_sides(above: &[JawsAbove]) -> Vec<(String, f64)> {
    above.iter().filter(|a| a.over == JawsOver::PartSides).map(|a| (a.fixture.clone(), a.by)).collect()
}

/// Jaws that stand above the stock or the part they hold, in the setup as last drawn: the tool
/// would meet them before the part's top is done.
pub(crate) fn jaws_above(doc: &Document, f: &WorkholdingFields, above: &[JawsAbove]) -> Vec<String> {
    above
        .iter()
        .filter_map(|a| {
            let u = f.uses.iter().find(|u| u.use_id() == a.fixture)?;
            let (name, by) = (u.def.name.as_str(), crate::manufacture_window::tenths(doc, a.by));
            Some(match a.over {
                JawsOver::Stock => tr!("ui.cam.fix_jaws_above_stock", name = name, by = &by).to_string(),
                JawsOver::Part => tr!("ui.cam.fix_jaws_above_part", name = name, by = &by).to_string(),
                JawsOver::PartBottom => tr!("ui.cam.fix_jaws_above_bottom", name = name, by = &by).to_string(),
                // Nothing to put right: a plain note under the vise's Grip.
                JawsOver::PartSides => return None,
            })
        })
        .collect()
}

/// Vises that would have to open further than they can to hold the stock, or whose typed opening
/// is not on it, in the setup as last drawn.
pub(crate) fn open_too_far(doc: &Document, f: &WorkholdingFields, vises: &[SetupFinding], reversed: &[(String, [bool; 2], f64)]) -> Vec<String> {
    let line = |v: &SetupFinding| {
        let shown = |mm: f64| crate::manufacture_window::tenths(doc, mm);
        let named = |id: &String| Some(f.uses.iter().find(|u| u.use_id() == id)?.def.name.as_str());
        if let SetupFinding::OpeningNotOnStock { fixture, opening, stock } = v {
            let (at, wide, by) = (shown(*opening), shown(*stock), shown((opening - stock).abs()));
            let name = named(fixture)?;
            return Some(if opening > stock {
                tr!("ui.cam.fix_opening_loose", name = name, at = &at, wide = &wide, by = &by).to_string()
            } else {
                tr!("ui.cam.fix_opening_in", name = name, at = &at, wide = &wide, by = &by).to_string()
            });
        }
        let SetupFinding::OpeningOutOfRange { fixture, needed, max } = v else { return None };
        let u = f.uses.iter().find(|u| u.use_id() == fixture)?;
        let said = tr!("ui.cam.fix_open_too_far", name = u.def.name.as_str(), needed = &shown(*needed), most = &shown(*max)).to_string();
        let wide = reversed.iter().find(|(id, ..)| id == fixture).and_then(|(_, which, wide)| {
            let wide = shown(*wide);
            if *which == [true, true] {
                return Some(tr!("ui.cam.fix_open_reversed", wide = &wide).to_string());
            }
            let turn = TURNS.get(u.turn).copied().unwrap_or_default();
            let [fixed, moving] = solidcraft_engine::cmd::manufacture_reversed_jaws::sides(&u.def, turn)?;
            Some(tr!("ui.cam.fix_open_reversed_one", side = if which[0] { fixed } else { moving }, wide = &wide).to_string())
        });
        Some([Some(said), wide].into_iter().flatten().collect::<Vec<_>>().join(" "))
    };
    vises.iter().filter_map(line).collect()
}

/// Vises opened to a typed length below 0: the jaws stand past each other, which is how a wide part
/// was held before jaws could be reversed. They stay so, and it is said.
fn past_closed(doc: &Document, f: &WorkholdingFields) -> Vec<String> {
    let below = |u: &&UseFields| {
        u.def.slide.is_some() && u.opening == 1 && u.reversed == 0 && length_input::eval(doc, &u.opening_value, Kind::Length).is_ok_and(|mm| mm < 0.0)
    };
    f.uses.iter().filter(below).map(|u| tr!("ui.cam.fix_past_closed", name = u.def.name.as_str()).to_string()).collect()
}

/// What is wrong with the jaws the setup as last drawn reverses, and vises typed past closed.
pub(crate) fn reversed_wrong(doc: &Document, f: &WorkholdingFields, found: &[SetupFinding]) -> Vec<String> {
    let named = |id: &str| f.uses.iter().find(|u| u.use_id() == id).map(|u| u.def.name.clone());
    let shown = |mm: f64| crate::manufacture_window::tenths(doc, mm);
    let line = |v: &SetupFinding| match v {
        SetupFinding::JawsNotReversed { fixture } => Some(tr!("ui.cam.fix_reversed_not", name = &named(fixture)?).to_string()),
        SetupFinding::OpeningTooSmall { fixture, needed, least } => {
            Some(tr!("ui.cam.fix_reversed_small", name = &named(fixture)?, needed = &shown(*needed), least = &shown(*least)).to_string())
        }
        _ => None,
    };
    found.iter().filter_map(line).chain(past_closed(doc, f)).collect()
}

/// What to look at in the fixture before Save, for the line over it: nothing picked, a plate whose
/// place is only a guess, fixtures that can't be drawn, a library that can't be read.
pub(crate) fn missing(f: &WorkholdingFields) -> Vec<String> {
    let none = nothing_holds(f).then(|| tr!("ui.cam.fix_nothing_holds_how").to_string());
    let guess = build::guessed(f).map(|name| tr!("ui.cam.fix_place_guessed", name = name).to_string());
    let undrawn = f.build.not_drawn.as_ref().map(|why| tr!("ui.cam.fix_not_drawn", why = why.as_str()).to_string());
    // Shown in red inside the section, which may be folded.
    let held = f.hold_note.as_ref().map(|(_, why)| tr!("ui.cam.fix_hold_failed", why = why).to_string());
    [none, guess, undrawn, held, library_said(f).cloned()].into_iter().flatten().chain(f.build.notes.iter().cloned()).collect()
}

/// What is wrong with the library, but for a folder out of reach: the form says that once, at its top.
fn library_said(f: &WorkholdingFields) -> Option<&String> {
    f.library_note.as_ref().filter(|n| **n != crate::manufacture_shop_folder::away())
}

/// The library's folder and the button that changes it.
fn library_rows(app: &mut SolveApp, ui: &mut egui::Ui, f: &WorkholdingFields) {
    let none = f.folder.is_empty();
    if !none {
        ui_kit::value_row(ui, tr!("ui.cam.fix_library"), &f.folder);
    }
    let mut choose = ui_kit::icon_label_button(ui, tr!("ui.cam.fix_library_choose"), "library", true, false);
    if none {
        choose = choose.on_hover_text(tr!("ui.cam.fix_library_none"));
    }
    if choose.clicked() {
        choose_folder(app);
    }
}

/// What the form asks for before anything holds the stock, in a dashed box nobody scrolls past
/// (George, 2026-12-23).
fn asked<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let t = Tokens::get();
    let drawn = egui::Frame::NONE.inner_margin(t.space_8).show(ui, |ui| {
        ui_kit::status_line(ui, tr!("ui.cam.fix_nothing_holds_add"), ui_kit::StatusTone::Warning);
        add(ui)
    });
    let r = drawn.response.rect.shrink(1.0);
    let round = [r.left_top(), r.right_top(), r.right_bottom(), r.left_bottom(), r.left_top()];
    ui.painter().extend(egui::Shape::dashed_line(&round, egui::Stroke::new(1.5, t.warning), 6.0, 4.0));
    crate::scenario::publish_target("cam:fix-asked", r);
    drawn.inner
}

/// Draw the Fixture section.
pub fn show(app: &mut SolveApp, ui: &mut egui::Ui, f: &mut WorkholdingFields) {
    refresh(app, f);
    to_library::finish(app, f);
    let t = Tokens::get();
    let unread = f.folder.is_empty() || f.library_note.is_some();
    if let Some(note) = library_said(f) {
        ui_kit::text(ui, note, ui_kit::Text::Error("cam_fix_library_note"));
    }
    if let Some(found) = &f.library_found {
        ui_kit::text(ui, found, ui_kit::Text::Note("cam_fix_library_found"));
    }
    let mut add = |ui: &mut egui::Ui, f: &mut WorkholdingFields| {
        // Its folder is set in Preferences; it is asked for here only while it can't be read
        // (George, 2026-12-23: no fixture library section beside the fixture cards).
        if unread {
            library_rows(app, ui, f);
        }
        build::show_add(app, ui, f);
    };
    if nothing_holds(f) {
        asked(ui, |ui| add(ui, f))
    } else {
        add(ui, f)
    }
    let mut remove = None;
    // Each piece, set in, right under the one it stands on, so two of the same riser read apart.
    for (i, deep) in build::tree(f) {
        let deep = deep.min(3);
        ui.push_id(("cam_fix_use", i), |ui| {
            ui.add_space(t.space_6);
            let set_in = (t.space_16 * deep as f32) as i8;
            egui::Frame::NONE
                .outer_margin(egui::Margin { left: set_in, ..egui::Margin::ZERO })
                .inner_margin(t.space_8)
                .stroke(t.control_border_stroke(t.control_border))
                .corner_radius(t.control_radius)
                .show(ui, |ui| {
                    if use_rows(app, ui, f, i) {
                        remove = Some(i);
                    }
                });
        });
    }
    if let Some(i) = remove {
        build::remove(f, i);
    }
    crate::manufacture_same_part::show(ui, f);
    build::show_save(ui, f);
    build::give_places(f);
}

/// Works out where each fixture waiting for its place on the table stands: beside the fixture
/// named, from the setup the form's other rows make (`params`, without it). The engine's place
/// is written into its rows, to change by typing; one the engine can't place starts at the
/// WCS zero.
pub fn settle_places(app: &SolveApp, f: &mut WorkholdingFields, params: &Value) {
    let folder = (!f.folder.is_empty()).then(|| std::path::PathBuf::from(&f.folder));
    for u in f.uses.iter_mut() {
        let Some(beside) = u.place_beside.take() else { continue };
        // Itself as it will stand, so its own width is what keeps it clear of the other.
        let new = config_of(&app.session.doc, u).ok().map(|config| FixtureUse {
            id: u.use_id().to_string(),
            def: u.def.clone(),
            config,
            at: None,
            offset: None,
            idle: u.idle,
            group: None,
            joined: None,
            joint: None,
            piece: None,
            jaws: None,
        });
        let found = solidcraft_engine::cmd::manufacture_fixture_solids::table_place(&app.session, params, &beside, new.as_ref(), folder.as_deref());
        let len = |mm: f64| length_input::shown(&app.session.doc, mm);
        let at = found.unwrap_or(Frame { origin: [0.0; 3], x_axis: [1.0, 0.0, 0.0], z_axis: [0.0, 0.0, 1.0] });
        (u.table_x, u.table_y, u.table_z) = (len(at.origin[0]), len(at.origin[1]), len(at.origin[2]));
        u.table_base = Some(at);
        u.table_turn = 0;
    }
}

/// Moves the stock into the fixture picked to hold it ([`WorkholdingFields::hold`]), from the
/// setup the form's rows make (`params`, with that fixture still standing on the table): the one
/// that held it stands where it was, and every fixture on the table keeps its place against the
/// others. One that can't be worked out is left as it was, with the reason under it.
pub fn settle_holder(app: &SolveApp, f: &mut WorkholdingFields, params: &Value) {
    let Some(holder) = f.hold.take() else { return };
    let moved = match solidcraft_engine::cmd::manufacture_fixture_solids::hold_stock_in(&app.session, params, &holder) {
        Ok(moved) => moved,
        Err(why) => {
            f.hold_note = Some((holder, why));
            return;
        }
    };
    let len = |mm: f64| length_input::shown(&app.session.doc, mm);
    for u in f.uses.iter_mut() {
        let Some(w) = moved.iter().find(|w| w.use_id() == u.use_id()) else { continue };
        u.idle = w.idle;
        if w.joined.is_none() {
            u.joined = None;
        }
        if w.is_on_part() {
            u.at = w.at;
            continue;
        }
        if u.on_part() {
            u.joint = None;
        }
        // Picked so the table does not turn under the machine.
        u.turn = turn_index(w.config.turn);
        match w.at {
            None => u.table = false,
            Some(at) => {
                u.table = true;
                (u.table_x, u.table_y, u.table_z) = (len(at.origin[0]), len(at.origin[1]), len(at.origin[2]));
                u.table_base = Some(at);
                u.table_turn = 0;
            }
        }
    }
}

/// Hands the engine the fixture library folder the forms read, so Generate keeps the tool clear of
/// the setups' library fixtures (none: they are named unchecked). Before each command, and each
/// frame of the Manufacture window, whose workers copy the session without a command. True when
/// the folder changed.
pub(crate) fn sync_fixture_folder(session: &mut solidcraft_engine::Session, prefs: &crate::prefs::Prefs) -> bool {
    let folder = Some(crate::manufacture_fixture_view::folder_of(prefs, false)).filter(|f| !f.is_empty());
    let changed = session.cam_fixture_folder != folder;
    if changed {
        session.cam_fixture_folder = folder;
    }
    changed
}

#[cfg(test)]
#[path = "manufacture_workholding_tests.rs"]
pub(crate) mod tests;
