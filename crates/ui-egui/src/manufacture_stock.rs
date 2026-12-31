//! The setup form's Stock section: the stock type (a box, cylinder or tube sized around the part
//! or of fixed sizes, a body of the design, or what an earlier setup left) and only that type's
//! fields. It builds the `stock_around`, `stock_fixed` or `stock` parameter of `cam.setup.create`
//! and `cam.setup.update`; the command does the sizing, on the part's exact bounds.
//!
//! Lengths are typed and shown in the design's unit and sent in mm.
//!
//! A stock from an earlier setup can list saw cuts made by hand between the two setups. A cut is
//! added square to an axis of the earlier setup's WCS or along a selected flat face; the engine
//! (`cam.saw_cut.plane`) turns it into the model's plane in design coordinates and reads a stored
//! one back, so this file does no geometry.

use cad_geom::det::DetMath as _;
use serde_json::{Value, json};
use solidcraft_engine::doc::Document;
use solidcraft_engine::doc::expr::Kind;

use crate::SolveApp;
use crate::length_input;
use crate::manufacture_my_defaults::{self as my_defaults, Field as Own};
use crate::manufacture_page as page;
use crate::manufacture_part_stock::Given;
use crate::manufacture_setup_art as art;
use crate::manufacture_setup_figure::{self as figure, StockDim};
use crate::ui_kit;
use crate::ui_kit::BackingTooltipExt as _;

/// The stock types, in the picker's order, with their label ids.
pub const STOCK_TYPES: &[(StockType, &str)] = &[
    (StockType::RelativeBox, "ui.cam.stock_relative_box"),
    (StockType::FixedBox, "ui.cam.stock_fixed_box"),
    (StockType::RelativeDovetail, "ui.cam.stock_relative_dovetail"),
    (StockType::FixedDovetail, "ui.cam.stock_fixed_dovetail"),
    (StockType::RelativeCylinder, "ui.cam.stock_relative_cylinder"),
    (StockType::FixedCylinder, "ui.cam.stock_fixed_cylinder"),
    (StockType::RelativeTube, "ui.cam.stock_relative_tube"),
    (StockType::FixedTube, "ui.cam.stock_fixed_tube"),
    (StockType::Body, "ui.cam.stock_body"),
    (StockType::Casting, "ui.cam.stock_casting"),
    (StockType::FromSetup, "ui.cam.stock_from_setup"),
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StockType {
    #[default]
    RelativeBox,
    FixedBox,
    /// A box blank with a dovetail tenon on its bottom.
    RelativeDovetail,
    FixedDovetail,
    RelativeCylinder,
    FixedCylinder,
    RelativeTube,
    FixedTube,
    Body,
    /// A copy of the part, changed to match the casting or weldment as measured.
    Casting,
    FromSetup,
}

impl StockType {
    pub(crate) fn relative(self) -> bool {
        matches!(self, StockType::RelativeBox | StockType::RelativeDovetail | StockType::RelativeCylinder | StockType::RelativeTube)
    }

    pub(crate) fn dovetail(self) -> bool {
        matches!(self, StockType::RelativeDovetail | StockType::FixedDovetail)
    }

    /// The stock around the part whose size a fixed-size stock of this type starts at: a box for
    /// a box or dovetail blank, a cylinder for a round bar or tube.
    pub(crate) fn around(self) -> Option<StockType> {
        match self {
            StockType::FixedBox | StockType::FixedDovetail | StockType::RelativeDovetail => Some(StockType::RelativeBox),
            StockType::FixedCylinder | StockType::FixedTube | StockType::RelativeTube => Some(StockType::RelativeCylinder),
            _ => None,
        }
    }

    pub(crate) fn boxed(self) -> bool {
        matches!(self, StockType::FixedBox | StockType::FixedDovetail)
    }

    fn shape(self) -> &'static str {
        match self {
            StockType::RelativeCylinder | StockType::FixedCylinder => "cylinder",
            StockType::RelativeTube | StockType::FixedTube => "tube",
            _ => "box",
        }
    }
}

/// The Stock section's fields, as typed.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StockFields {
    /// An index into [`STOCK_TYPES`].
    pub kind: usize,
    pub side: String,
    pub top: String,
    pub bottom: String,
    /// Round sizes up to a whole number of this; 0 (or blank) for no rounding. A new form shows
    /// 0, never a blank box (George, 2026-12-17: nothing defaults to blank).
    pub round_to: String,
    pub size: [String; 3],
    pub diameter: String,
    pub length: String,
    pub inner_diameter: String,
    /// A fixed stock's top above the part's top.
    pub fixed_top: String,
    /// More of a box around the part on one side only, in X and Y ("0.5" on the plus side, "-0.5"
    /// on the minus side).
    pub extra: [String; 2],
    /// How far a fixed stock's middle is from the part's, in X and Y.
    pub off_center: [String; 2],
    /// Where a saved fixed stock stands (the middle in X and Y and the top, in the setup's WCS),
    /// until the part's own place is read and `off_center` and `fixed_top` can say it.
    pub stands: Option<[f64; 3]>,
    /// What the form put in the sizes above itself.
    pub filled: FilledSizes,
    /// The stock sizes ProShop has for the part.
    pub proshop: crate::manufacture_part_stock::PartStockFields,
    /// A dovetail blank's tenon: its width at the top, height, flank angle from vertical, and
    /// the axis it runs along (0 X, 1 Y).
    pub tenon_width: String,
    /// The tenon width the form last filled in itself (2/3 of a fixed box across the tenon): while
    /// the box still holds it, it follows the sizes; typed over, it stays.
    pub tenon_width_filled: Option<String>,
    pub tenon_height: String,
    pub tenon_angle: String,
    pub tenon_along: usize,
    /// How much picking a dovetail blank added to its height (mm), so going back to a plain box
    /// takes off exactly that even when the tenon's height was typed over since. `None`: nothing
    /// added in this form (a dovetail setup opened as saved).
    pub tenon_added: Option<f64>,
    /// The design's bodies, and the ones picked for a stock from a selection, in that order. One
    /// that is gone from the design stays picked, so an edit doesn't change the stock by itself.
    pub bodies: Vec<String>,
    pub picked: Vec<String>,
    /// The design's bodies when the stock began to be drawn from here: the ones made since are the
    /// stock once the form is on screen again ([`take_drawn`]).
    pub drawing: Option<Vec<String>>,
    /// The component worked in before that, by its id, and its placement.
    pub drawing_from: (u64, Option<Vec<u64>>),
    /// Whether the stock's bodies are still exact copies of the part, and the design revision and
    /// the bodies that was read for.
    pub still_part: Option<(u64, Vec<String>, bool)>,
    /// A casting or weldment: the part's copy and its changes.
    pub casting: crate::manufacture_casting_form::CastingFields,
    /// The other setups `(id, name)`, and the picked one for a stock from an earlier setup.
    pub setups: Vec<(String, String)>,
    pub from_setup: usize,
    /// Saw cuts made by hand after the earlier setup, in order.
    pub cuts: Vec<SawCutRow>,
    /// The cut being typed: an axis of the earlier setup's WCS (0 X, 1 Y, 2 Z), where it crosses
    /// it, and the side kept (0 the − side, 1 the + side).
    pub cut_axis: usize,
    pub cut_at: String,
    pub cut_keep: usize,
    /// Why the last cut could not be added.
    pub cut_error: Option<String>,
    /// A cut's plane being dragged in the view.
    pub drag: Option<CutDrag>,
    /// The parameter the fields made when the form opened: an edit sends the stock only when it
    /// differs.
    pub loaded: Option<(String, Value)>,
    /// The stock was changed in Design: its typed size is shown here, and locked until it is put
    /// back to it.
    pub changed: bool,
    /// The button for that was pressed; the form takes it.
    pub put_back: bool,
    /// The line that a size is smaller than the part is in view.
    pub said_smaller: bool,
}

/// The sizes the form filled in itself, as it wrote them. A box that still holds its own follows
/// the part; one typed over, or cleared to type again, is left alone.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FilledSizes {
    size: [String; 3],
    diameter: String,
    length: String,
    inner_diameter: String,
    /// Which boxes have held a size, whoever put it there, in [`StockFields::size_boxes`]' order:
    /// one of these left blank was cleared to type again.
    held: [bool; 6],
    /// The row of ProShop's that was last put in the boxes ([`PartStockFields::picked`]).
    ///
    /// [`PartStockFields::picked`]: crate::manufacture_part_stock::PartStockFields::picked
    picked: usize,
    /// The top above the part as it was before the extra on top went in it, and with it in.
    top: Option<(String, String)>,
    /// The sizes ProShop gave (mm).
    given: Given,
    /// The part's own size along the setup's X, Y and Z (mm), nothing added; round stock's
    /// diameter twice.
    pub part: Option<[f64; 3]>,
    /// What `part` was last read from: not again at each key in an extra.
    pub part_from: Option<Value>,
    /// What the sizes were last worked out from, so an unchanged form does not do it again.
    pub from: Option<Value>,
    /// The setup's axes as `part` was read, and the ones the boxes hold the stock along.
    pub axes: Option<Axes>,
    pub stands_in: Option<(Axes, [f64; 3])>,
}

/// A setup's X, Y and Z in design coordinates.
pub type Axes = [[f64; 3]; 3];

/// One saw cut as the model stores it (a plane in design coordinates, its normal into the
/// offcut) and as the earlier setup's WCS reads it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SawCutRow {
    pub point: [f64; 3],
    pub normal: [f64; 3],
    pub note: String,
    /// `(axis 0..3, where it crosses it in mm, the + side kept)`; `None` for an angled cut.
    pub read: Option<(usize, f64, bool)>,
    /// The setup `read` was worked out in; empty when not read yet.
    pub read_for: String,
    /// Where it crosses its axis, as typed (the design's unit).
    pub at_text: String,
}

/// A cut's plane held in the view: which cut (`None`: the one being typed), its value when the
/// press began (mm in the earlier setup's WCS) and where the press was (screen points).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CutDrag {
    pub cut: Option<usize>,
    pub from: f64,
    pub press: [f32; 2],
}

impl StockFields {
    /// A second or later setup starts from what the last setup left, as most of the shop's later
    /// setups do (two in three, in its Fusion jobs); the first starts as a box around the part.
    /// `last`: that setup's id, the last in the list when it isn't there.
    pub fn after_earlier_setups(mut self, last: Option<&str>) -> Self {
        let last = self.setups.iter().position(|(id, _)| Some(id.as_str()) == last).or(self.setups.len().checked_sub(1));
        if let Some(last) = last {
            self.kind = index_of(StockType::FromSetup);
            self.from_setup = last;
        }
        self
    }

    /// Whether the picked type has a size left blank that [`fill_blanks`] fills.
    #[cfg(test)]
    pub fn has_blank_size(&self) -> bool {
        let t = self.stock_type();
        let blank = |v: &String| v.trim().is_empty();
        let fixed = !t.relative() && t.around().is_some();
        (fixed && t.boxed() && self.size.iter().any(blank))
            || (fixed && !t.boxed() && (blank(&self.diameter) || blank(&self.length)))
            || (matches!(t, StockType::FixedTube | StockType::RelativeTube) && blank(&self.inner_diameter))
            || (t.dovetail() && blank(&self.tenon_width))
    }

    /// Each size box a fixed stock (or a tube) can have, with what the form last filled in it.
    fn size_boxes(&mut self) -> [(&mut String, &mut String); 6] {
        let [x, y, z] = &mut self.size;
        let was = &mut self.filled;
        let [wx, wy, wz] = &mut was.size;
        [
            (x, wx),
            (y, wy),
            (z, wz),
            (&mut self.diameter, &mut was.diameter),
            (&mut self.length, &mut was.length),
            (&mut self.inner_diameter, &mut was.inner_diameter),
        ]
    }

    /// Another type picked: a box cleared earlier is filled again like any blank one.
    pub fn forget_cleared(&mut self) {
        let mut held = self.filled.held;
        for ((text, was), held) in self.size_boxes().into_iter().zip(&mut held) {
            if text.trim().is_empty() {
                was.clear();
                *held = false;
            }
        }
        self.filled.held = held;
        self.filled.from = None;
    }

    /// Remembers which boxes hold a size, so that one cleared to type again stays clear.
    pub fn note_held(&mut self) {
        let mut held = self.filled.held;
        for ((text, _), held) in self.size_boxes().into_iter().zip(&mut held) {
            *held |= !text.trim().is_empty();
        }
        self.filled.held = held;
    }

    /// Another of ProShop's rows picked, or its sizes gotten with the button: they are asked for,
    /// so they go in every box there is a size for, typed or not.
    fn make_room_for_the_picked_row(&mut self, doc: &Document) {
        let gotten = self.proshop.take();
        let picked = self.filled.picked != self.proshop.picked && self.proshop.picked != 0;
        self.filled.picked = self.proshop.picked;
        if !gotten && !picked {
            return;
        }
        let given = given(doc, self);
        let mut held = self.filled.held;
        let sizes = [given.size[0], given.size[1], given.size[2], given.diameter, given.length, given.inner_diameter];
        for (((text, _), held), size) in self.size_boxes().into_iter().zip(&mut held).zip(sizes) {
            if size.is_some() {
                text.clear();
                *held = false;
            }
        }
        self.filled.held = held;
    }

    /// Adds `bodies` (one body, or a component's) to the picked stock, or takes them out when
    /// every one is in it already.
    pub fn toggle_picked(&mut self, bodies: &[String]) {
        if bodies.iter().all(|b| self.picked.contains(b)) {
            self.picked.retain(|b| !bodies.contains(b));
            return;
        }
        for b in bodies {
            if self.bodies.contains(b) && !self.picked.contains(b) {
                self.picked.push(b.clone());
            }
        }
        let all = &self.bodies;
        self.picked.sort_by_key(|b| all.iter().position(|x| x == b).unwrap_or(usize::MAX));
    }

    /// The bodies the tick list shows: the design's, then the picked ones that are no longer in
    /// it (`true`), so one that is gone can be unticked and the setup saved.
    pub fn body_rows(&self) -> Vec<(String, bool)> {
        let gone = self.picked.iter().filter(|b| !self.bodies.contains(b)).map(|b| (b.clone(), true));
        self.bodies.iter().map(|b| (b.clone(), false)).chain(gone).collect()
    }

    /// The bodies the stock is made of: the ones picked, or a casting's copies.
    pub fn stock_bodies(&self) -> &[String] {
        match self.stock_type() {
            StockType::Body => &self.picked,
            StockType::Casting => &self.casting.copies,
            _ => &[],
        }
    }

    /// Reads [`Self::still_part`] again when the design or the bodies are others.
    pub fn read_still_part(&mut self, s: &solidcraft_engine::Session) {
        let bodies = self.stock_bodies();
        let now = s.doc_revision();
        if self.still_part.as_ref().is_some_and(|(at, of, _)| *at == now && of == bodies) {
            return;
        }
        let same = solidcraft_engine::cmd::manufacture_casting::still_the_part(s, bodies);
        self.still_part = Some((now, bodies.to_vec(), same));
    }

    /// Whether the stock is made of copies nothing was changed on: it leaves nothing to cut.
    pub fn nothing_to_cut(&self) -> bool {
        self.still_part.as_ref().is_some_and(|(_, of, same)| *same && of == self.stock_bodies())
    }

    pub fn is_casting(&self) -> bool {
        self.stock_type() == StockType::Casting
    }

    /// A stock that is a copy of the part changed here opens on its changes.
    pub fn with_casting(mut self, app: &SolveApp) -> Self {
        if self.stock_type() == StockType::Body
            && let Some(casting) = crate::manufacture_casting_form::CastingFields::of_stock(app, &self.picked)
        {
            self.casting = casting;
            self.kind = index_of(StockType::Casting);
        }
        self
    }

    pub fn stock_type(&self) -> StockType {
        STOCK_TYPES.get(self.kind).map_or(StockType::RelativeBox, |(t, _)| *t)
    }
}

pub(crate) fn index_of(t: StockType) -> usize {
    STOCK_TYPES.iter().position(|(x, _)| *x == t).unwrap_or(0)
}

/// The shop's dovetail tenon: always 0.080" high with 45 degree flanks; only its width changes
/// from job to job (George, 2026-12-06).
const TENON_HEIGHT_MM: f64 = 0.080 * 25.4;
const TENON_ANGLE_DEG: f64 = 45.0;

/// Fields for a new setup: a box around the part, nothing added.
pub fn new_fields(doc: &Document, bodies: Vec<String>, setups: Vec<(String, String)>) -> StockFields {
    let zero = length_input::shown(doc, 0.0);
    StockFields {
        side: zero.clone(),
        top: zero.clone(),
        bottom: zero.clone(),
        round_to: zero.clone(),
        extra: [zero.clone(), zero.clone()],
        off_center: [zero.clone(), zero.clone()],
        fixed_top: zero,
        tenon_height: length_input::shown(doc, TENON_HEIGHT_MM),
        tenon_angle: format!("{} deg", trim_number(TENON_ANGLE_DEG)),
        bodies,
        setups,
        ..StockFields::default()
    }
}

/// Fields showing setup `s` (the program's JSON) as it was made.
pub fn edit_fields(doc: &Document, s: &Value, bodies: Vec<String>, setups: Vec<(String, String)>) -> StockFields {
    let mut f = new_fields(doc, bodies, setups);
    let len = |v: &Value| v.as_f64().map(|mm| length_input::shown(doc, mm)).unwrap_or_default();
    f.changed = s["stock_typed"].is_object();
    let stock = if f.changed { &s["stock_typed"]["stock"] } else { &s["stock"] };
    let rule = &s["stock_rule"];
    if rule.is_object() {
        f.side = len(&rule["side"]);
        f.top = len(&rule["top"]);
        f.bottom = len(&rule["bottom"]);
        f.round_to = if rule["round_to"].is_number() { len(&rule["round_to"]) } else { length_input::shown(doc, 0.0) };
        f.extra = [0, 1].map(|i| length_input::shown(doc, rule["extra"][i].as_f64().unwrap_or(0.0)));
    }
    let num = |k: &str| stock[k].as_f64().unwrap_or(0.0);
    let tenon = &stock["tenon"];
    let kind = match (stock["kind"].as_str().unwrap_or(""), rule.is_object()) {
        ("box", true) if tenon.is_object() => StockType::RelativeDovetail,
        ("box", false) if tenon.is_object() => StockType::FixedDovetail,
        ("box", true) => StockType::RelativeBox,
        ("cylinder", true) => StockType::RelativeCylinder,
        ("tube", true) => StockType::RelativeTube,
        ("box", false) => StockType::FixedBox,
        ("cylinder", false) => StockType::FixedCylinder,
        ("tube", false) => StockType::FixedTube,
        ("body", _) => StockType::Body,
        ("from_setup", _) => StockType::FromSetup,
        _ => StockType::RelativeBox,
    };
    f.kind = index_of(kind);
    match stock["kind"].as_str() {
        Some("box") => {
            for (i, v) in f.size.iter_mut().enumerate() {
                let (lo, hi) = (stock["min"][i].as_f64().unwrap_or(0.0), stock["max"][i].as_f64().unwrap_or(0.0));
                *v = length_input::shown(doc, hi - lo);
            }
            if tenon.is_object() {
                f.tenon_width = len(&tenon["width"]);
                f.tenon_height = len(&tenon["height"]);
                f.tenon_angle = format!("{} deg", trim_number(tenon["angle"].as_f64().unwrap_or(0.0).to_degrees()));
                f.tenon_along = usize::from(tenon["along"] == "y");
            }
        }
        Some("cylinder") => {
            f.diameter = length_input::shown(doc, 2.0 * num("radius"));
            f.length = length_input::shown(doc, num("z_max") - num("z_min"));
        }
        Some("tube") => {
            f.diameter = length_input::shown(doc, 2.0 * num("outer_radius"));
            f.inner_diameter = length_input::shown(doc, 2.0 * num("inner_radius"));
            f.length = length_input::shown(doc, num("z_max") - num("z_min"));
        }
        Some("body") => {
            let also = stock["also"].as_array().into_iter().flatten();
            f.picked = std::iter::once(&stock["body"]).chain(also).filter_map(|b| b.as_str().map(str::to_owned)).collect();
        }
        Some("from_setup") => {
            f.from_setup = f.setups.iter().position(|(id, _)| stock["setup"] == **id).unwrap_or(0);
            f.cuts = stock["cuts"].as_array().into_iter().flatten().filter_map(cut_row).collect();
        }
        _ => {}
    }
    // How a fixed stock stands over the part is not stored: it is worked out once the part's place
    // is read ([`say_where_it_stands`]).
    f.stands = (!rule.is_object()).then(|| middle_and_top(stock)).flatten();
    f.loaded = stock_param(doc, &f).ok().flatten();
    f
}

/// The middle in X and Y and the top of a box or round stock as saved, in the setup's WCS.
pub(crate) fn middle_and_top(stock: &Value) -> Option<[f64; 3]> {
    let at = |v: &Value| v.as_f64().filter(|v| v.is_finite());
    match stock["kind"].as_str()? {
        "box" => {
            let middle = |i: usize| Some((at(&stock["min"][i])? + at(&stock["max"][i])?) / 2.0);
            Some([middle(0)?, middle(1)?, at(&stock["max"][2])?])
        }
        "cylinder" | "tube" => Some([at(&stock["center"][0])?, at(&stock["center"][1])?, at(&stock["z_max"])?]),
        _ => None,
    }
}

/// Shows a saved fixed stock's place over the part, once the part's own (`part`, as
/// [`middle_and_top`]) is read: a size changed after that leaves the stock where it stood.
pub(crate) fn say_where_it_stands(doc: &Document, f: &mut StockFields, part: [f64; 3]) {
    let Some(stands) = f.stands.take() else { return };
    let off = [0, 1, 2].map(|i| stands[i] - part[i]).map(|mm| if mm.abs() < 1e-6 { 0.0 } else { mm });
    f.off_center = [0, 1].map(|i| length_input::shown(doc, off[i]));
    f.fixed_top = length_input::shown(doc, off[2]);
    // Nothing was changed by saying it: an edit that leaves the stock alone still makes none.
    let mut saved = f.loaded.take();
    if let Some((name, p)) = &mut saved
        && name == "stock_fixed"
        && let (Ok(top), Ok(off)) = (length_input::eval(doc, &f.fixed_top, Kind::Length), side_pair(doc, &f.off_center))
    {
        p["top"] = json!(top);
        if let Some(off) = off {
            p["off_center"] = json!(off);
        }
    }
    f.loaded = saved;
}

/// A fixed stock taken along when the setup's axes turn: see [`turn`].
pub struct Turned {
    /// The boxes of [`StockFields::size`] as they read along the new axes: `None` when those are
    /// not square to the old ones, so the sizes the form filled in are the part's own there.
    sizes: Option<[String; 3]>,
    /// From the part's middle to the stock's, in design coordinates; `None` for a round stock put
    /// on its side, which has no place to keep.
    middle: Option<[f64; 3]>,
    axes: Axes,
}

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// Which old axis each of the setup's new ones lies nearest to, and whether each lies along it.
fn nearest(old: &Axes, new: &Axes) -> ([usize; 3], bool) {
    const WAYS: [[usize; 3]; 6] = [[0, 1, 2], [0, 2, 1], [1, 0, 2], [2, 1, 0], [1, 2, 0], [2, 0, 1]];
    let near = |way: &[usize; 3]| -> f64 { (0..3).map(|i| dot(new[i], old[way[i]]).abs()).sum() };
    let best = WAYS.iter().fold((WAYS[0], near(&WAYS[0])), |best, way| if near(way) > best.1 + 1e-9 { (*way, near(way)) } else { best });
    (best.0, best.1 > 3.0 - 1e-9)
}

/// The height of a dovetail blank's tenon, mm; 0 with none.
fn tenon_under(doc: &Document, f: &StockFields) -> f64 {
    let typed = length_input::eval(doc, &f.tenon_height, Kind::Length).ok().filter(|mm| mm.is_finite() && *mm > 0.0);
    if f.stock_type().dovetail() { typed.unwrap_or(TENON_HEIGHT_MM) } else { 0.0 }
}

/// A fixed stock's size along the setup's Z over any tenon, and its top above the part's, mm.
fn height_and_top(doc: &Document, f: &StockFields) -> Option<(f64, f64)> {
    let mm = |v: &str| length_input::eval(doc, v, Kind::Length).ok().filter(|mm| mm.is_finite());
    let height = mm(if f.stock_type().boxed() { &f.size[2] } else { &f.length })?;
    let top = if f.fixed_top.trim().is_empty() { 0.0 } else { mm(&f.fixed_top)? };
    Some((height - tenon_under(doc, f), top))
}

/// The setup now faces along `axes`: the typed stock stays where it is around the part, so
/// its sizes move to the boxes of the axes they lie along now. A dovetail blank's tenon stays at the bottom, so it is the block over it that stays. `None`
/// when the axes are the ones the boxes are for already. [`settle_turned`] goes after it, once the
/// part is read along the new axes.
pub(crate) fn turn(doc: &Document, f: &mut StockFields, axes: Axes) -> Option<Turned> {
    let (old, part) = f.filled.stands_in.filter(|_| !f.changed)?;
    if old.iter().zip(&axes).all(|(a, b)| dot(*a, *b) > 1.0 - 1e-12) {
        return None;
    }
    let (from, square) = nearest(&old, &axes);
    let off = side_pair(doc, &f.off_center).ok().map(Option::unwrap_or_default);
    // A bar stands along the setup's Z: on its side it is another stock.
    let stands = f.stock_type().boxed() || from[2] == 2;
    let middle = height_and_top(doc, f).zip(off).filter(|_| stands).map(|((height, top), off)| {
        let up = top + (part[2] - height) / 2.0;
        [0, 1, 2].map(|i| off[0] * old[0][i] + off[1] * old[1][i] + up * old[2][i])
    });
    let tenon = tenon_under(doc, f);
    let turned = |texts: &[String; 3]| {
        [0, 1, 2].map(|i| {
            let text = &texts[from[i]];
            // The tenon is under the new bottom, not on the side it was turned to.
            let more = f64::from(u8::from(i == 2)) - f64::from(u8::from(from[i] == 2));
            match length_input::eval(doc, text, Kind::Length) {
                Ok(mm) if tenon > 0.0 && more != 0.0 => length_input::shown(doc, mm + more * tenon),
                _ => text.clone(),
            }
        })
    };
    let (sizes, was) = (turned(&f.size), turned(&f.filled.size));
    (f.size, f.filled.size) = (sizes.clone(), was);
    let held = f.filled.held;
    for (i, from) in from.into_iter().enumerate() {
        f.filled.held[i] = held[from];
    }
    // The tenon runs along the same side of the blank after a turn about Z.
    if from == [1, 0, 2] {
        f.tenon_along = usize::from(f.tenon_along == 0);
    }
    Some(Turned { sizes: square.then_some(sizes), middle, axes })
}

/// Puts the stock [`turn`] took along back where it stood, `part` being the part's size along the
/// new axes and any size still following the part filled in.
pub(crate) fn settle_turned(doc: &Document, f: &mut StockFields, turned: Turned, part: [f64; 3]) {
    // What was added on one side only is on another side now, so sizes with it in stay typed.
    let added = [&f.side, &f.top, &f.bottom, &f.round_to, &f.extra[0], &f.extra[1]];
    let added = added.iter().any(|v| length_input::eval(doc, v, Kind::Length).is_ok_and(|mm| mm != 0.0));
    for (i, size) in turned.sizes.into_iter().flatten().enumerate().filter(|(_, size)| !size.trim().is_empty()) {
        let follows = f.size[i] == f.filled.size[i] && !added;
        if follows {
            f.filled.size[i].clone_from(&size);
        } else if f.filled.size[i] == size {
            f.filled.size[i].clear();
        }
        f.size[i] = size;
    }
    let Some(middle) = turned.middle else { return };
    // With no height to go by, the place waits as it was.
    let Some((height, _)) = height_and_top(doc, f) else { return };
    let [x, y, z] = turned.axes.map(|axis| dot(middle, axis));
    let place = |text: &mut String, mm: f64| {
        let mm = if mm.abs() < 1e-5 { 0.0 } else { mm };
        // A place that stays the same stays as typed.
        if !length_input::eval(doc, text, Kind::Length).is_ok_and(|was| (was - mm).abs() < 1e-4) {
            *text = length_input::shown(doc, mm);
        }
    };
    place(&mut f.off_center[0], x);
    place(&mut f.off_center[1], y);
    place(&mut f.fixed_top, z + (height - part[2]) / 2.0);
    f.filled.top = None;
}

/// A fixed box as it reads with the setup facing along `axes`, for drawing what a click would do:
/// `f` itself for axes not square to its own.
pub(crate) fn seen_along(doc: &Document, f: &StockFields, axes: Axes) -> StockFields {
    let mut seen = f.clone();
    let Some((old, part)) = f.filled.stands_in else { return seen };
    let (from, square) = nearest(&old, &axes);
    if square && let Some(turned) = turn(doc, &mut seen, axes) {
        settle_turned(doc, &mut seen, turned, from.map(|i| part[i]));
    }
    seen
}

/// Two typed lengths in X and Y, in mm; `None` when both are 0.
fn side_pair(doc: &Document, typed: &[String; 2]) -> Result<Option<[f64; 2]>, String> {
    let mm = |v: &str| if v.trim().is_empty() { Ok(0.0) } else { length_input::eval(doc, v, Kind::Length).map_err(|e| e.to_string()) };
    let pair = [mm(&typed[0])?, mm(&typed[1])?];
    Ok((pair != [0.0; 2]).then_some(pair))
}

/// The stock parameter the fields make: its name and value. `None` when an edit leaves the stock
/// as it was. Lengths are read in the design's unit.
pub fn stock_param(doc: &Document, f: &StockFields) -> Result<Option<(String, Value)>, String> {
    let mm = |v: &str| length_input::eval(doc, v, Kind::Length).map_err(|e| e.to_string());
    let mm_or_zero = |v: &str| if v.trim().is_empty() { Ok(0.0) } else { mm(v) };
    let t = f.stock_type();
    let param = match t {
        StockType::Body | StockType::Casting => {
            let none = || if t == StockType::Casting { tr!("ui.cam.casting_none") } else { tr!("ui.cam.stock_no_body") }.to_string();
            let (body, also) = f.stock_bodies().split_first().ok_or_else(none)?;
            let mut p = json!({ "kind": "body", "body": body });
            if !also.is_empty() {
                p["also"] = json!(also);
            }
            ("stock".to_string(), p)
        }
        StockType::FromSetup => {
            let (setup, _) = f.setups.get(f.from_setup).ok_or_else(|| tr!("ui.cam.stock_no_setup").to_string())?;
            let mut p = json!({ "kind": "from_setup", "setup": setup });
            if !f.cuts.is_empty() {
                p["cuts"] = f.cuts.iter().map(cut_json).collect();
            }
            ("stock".to_string(), p)
        }
        _ if t.relative() => {
            let mut p = json!({ "shape": t.shape(), "side": mm_or_zero(&f.side)?, "top": mm_or_zero(&f.top)?, "bottom": mm_or_zero(&f.bottom)? });
            let round_to = mm_or_zero(&f.round_to)?;
            if round_to > 0.0 {
                p["round_to"] = json!(round_to);
            }
            if t.shape() == "box"
                && let Some(extra) = side_pair(doc, &f.extra)?
            {
                p["extra"] = json!(extra);
            }
            if t == StockType::RelativeTube {
                p["inner_diameter"] = json!(mm(&f.inner_diameter)?);
            }
            if t.dovetail() {
                p["tenon"] = tenon(doc, f)?;
            }
            ("stock_around".to_string(), p)
        }
        _ => {
            let mut p = json!({ "shape": t.shape(), "top": mm_or_zero(&f.fixed_top)? });
            if let Some(off) = side_pair(doc, &f.off_center)? {
                p["off_center"] = json!(off);
            }
            if t.boxed() {
                p["size"] = json!([mm(&f.size[0])?, mm(&f.size[1])?, mm(&f.size[2])?]);
                if t.dovetail() {
                    p["tenon"] = tenon(doc, f)?;
                }
            } else {
                p["diameter"] = json!(mm(&f.diameter)?);
                p["length"] = json!(mm(&f.length)?);
                if t == StockType::FixedTube {
                    p["inner_diameter"] = json!(mm(&f.inner_diameter)?);
                }
            }
            ("stock_fixed".to_string(), p)
        }
    };
    Ok((f.loaded.as_ref() != Some(&param)).then_some(param))
}

/// The WCS axes as `cam.saw_cut.plane` names them.
const AXIS_NAMES: [&str; 3] = ["x", "y", "z"];

/// A stored cut's row (not read in a WCS yet); `None` for a cut with no finite plane.
fn cut_row(v: &Value) -> Option<SawCutRow> {
    let v3 = |v: &Value| -> Option<[f64; 3]> {
        let a = v.as_array()?;
        let mut out = [0.0; 3];
        for (o, x) in out.iter_mut().zip(a) {
            *o = x.as_f64().filter(|x| x.is_finite())?;
        }
        (a.len() == 3).then_some(out)
    };
    Some(SawCutRow { point: v3(&v["point"])?, normal: v3(&v["normal"])?, note: v["note"].as_str().unwrap_or("").to_string(), ..SawCutRow::default() })
}

/// A cut as the model's JSON.
fn cut_json(c: &SawCutRow) -> Value {
    let mut v = json!({ "point": c.point, "normal": c.normal });
    if !c.note.trim().is_empty() {
        v["note"] = json!(c.note.trim());
    }
    v
}

/// A row from `cam.saw_cut.plane`'s answer, read in `setup`.
fn cut_from_answer(answer: &Value, setup: &str, note: String) -> Option<SawCutRow> {
    let mut row = cut_row(answer)?;
    row.note = note;
    row.read = match (answer["axis"].as_str(), answer["at"].as_f64(), answer["keep"].as_str()) {
        (Some(axis), Some(at), Some(keep)) => AXIS_NAMES.iter().position(|a| *a == axis).map(|i| (i, at, keep == "plus")),
        _ => None,
    };
    row.read_for = setup.to_string();
    Some(row)
}

/// Moves cut `row` (square to an axis) to cross its axis at `at` mm, keeping its side and note.
pub(crate) fn place_cut(app: &mut SolveApp, setup: &str, row: &mut SawCutRow, at: f64) {
    let Some((axis, _, plus)) = row.read else { return };
    let axis = AXIS_NAMES.get(axis).copied().unwrap_or("x");
    let keep = if plus { "plus" } else { "minus" };
    let p = json!({ "setup": setup, "axis": axis, "at": at, "keep": keep });
    if let Some(moved) = app.session.execute("cam.saw_cut.plane", &p).ok().and_then(|a| cut_from_answer(&a, setup, std::mem::take(&mut row.note))) {
        let note = moved.note.clone();
        *row = SawCutRow { at_text: length_input::shown(&app.session.doc, at), note, ..moved };
    }
}

/// The cut in the earlier setup's words: `X 2.500" · keep the −X side`.
fn cut_words(doc: &Document, c: &SawCutRow) -> String {
    match c.read {
        Some((axis, at, plus)) => {
            let letter = ["X", "Y", "Z"].get(axis).copied().unwrap_or("?");
            let side = format!("{}{letter}", if plus { "+" } else { "−" });
            tr!("ui.cam.saw_cut_square", axis = letter, at = &length_input::shown(doc, at), side = &side).to_string()
        }
        None => tr!("ui.cam.saw_cut_angled").to_string(),
    }
}

/// Reads each cut in `setup`'s WCS where it was not read there yet (an edit's stored cuts, or
/// a changed pick of the earlier setup).
pub(crate) fn read_cuts(app: &mut SolveApp, f: &mut StockFields, setup: &str) {
    for c in f.cuts.iter_mut().filter(|c| c.read_for != setup) {
        let answer = app.session.execute("cam.saw_cut.plane", &json!({ "setup": setup, "point": c.point, "normal": c.normal }));
        let note = std::mem::take(&mut c.note);
        match answer.ok().and_then(|a| cut_from_answer(&a, setup, note.clone())) {
            Some(row) => {
                let at_text = row.read.map(|(_, at, _)| length_input::shown(&app.session.doc, at)).unwrap_or_default();
                *c = SawCutRow { at_text, ..row };
            }
            None => {
                c.note = note;
                c.read = None;
                c.read_for = setup.to_string();
            }
        }
    }
}

/// Adds the typed cut, or the cut along the selected flat face (`from_face`), to the earlier
/// setup's list; why not, in `cut_error`.
pub(crate) fn add_cut(app: &mut SolveApp, f: &mut StockFields, from_face: bool) {
    let Some(setup) = f.setups.get(f.from_setup).map(|(id, _)| id.clone()) else { return };
    let ask = if from_face {
        selected_face(app).map(|face| json!({ "setup": setup, "face": face }))
    } else {
        let axis = AXIS_NAMES.get(f.cut_axis).copied().unwrap_or("x");
        let keep = if f.cut_keep == 1 { "plus" } else { "minus" };
        length_input::eval(&app.session.doc, &f.cut_at, Kind::Length)
            .map_err(|e| e.to_string())
            .map(|at| json!({ "setup": setup, "axis": axis, "at": at, "keep": keep }))
    };
    let answer = ask.and_then(|p| app.session.execute("cam.saw_cut.plane", &p).map_err(|e| e.to_string()));
    match answer.map(|a| cut_from_answer(&a, &setup, String::new())) {
        Ok(Some(row)) => {
            let at_text = row.read.map(|(_, at, _)| length_input::shown(&app.session.doc, at)).unwrap_or_default();
            f.cuts.push(SawCutRow { at_text, ..row });
            f.cut_at.clear();
            f.cut_error = None;
        }
        Ok(None) => f.cut_error = Some(tr!("ui.cam.saw_cut_need_face").to_string()),
        Err(e) => f.cut_error = Some(e),
    }
}

/// The saw cuts' rows under a stock from an earlier setup: each cut with its side, note and
/// remove, then a typed cut and a cut along the selected face.
fn saw_cuts(app: &mut SolveApp, ui: &mut egui::Ui, f: &mut StockFields) {
    let Some(setup) = f.setups.get(f.from_setup).map(|(id, _)| id.clone()) else { return };
    read_cuts(app, f, &setup);
    let mut retyped = Vec::new();
    let doc = &app.session.doc;
    ui_kit::with_row_label_tooltip(ui, tr!("ui.cam.saw_cuts_tip"), |ui| {
        ui_kit::text(ui, tr!("ui.cam.saw_cuts"), ui_kit::Text::Heading("cam_saw_cuts")).backing_on_hover_text(tr!("ui.cam.saw_cuts_tip"));
        let mut remove = None;
        for (i, c) in f.cuts.iter_mut().enumerate() {
            ui.push_id(("cam_saw_cut", i), |ui| {
                ui_kit::text(ui, &format!("{}. {}", i + 1, cut_words(doc, c)), ui_kit::Text::Cell);
                let typed = c.read.is_some()
                    && ui_kit::with_row_label_tooltip(ui, tr!("ui.cam.saw_cut_drag_note"), |ui| {
                        ui_kit::expr_row(ui, tr!("ui.cam.saw_cut_at"), &mut c.at_text)
                    });
                if typed {
                    retyped.push(i);
                }
                ui_kit::text_row(ui, tr!("ui.cam.saw_cut_note"), &mut c.note, tr!("ui.cam.box_none"));
                ui.horizontal_wrapped(|ui| {
                    if ui_kit::icon_label_button(ui, tr!("ui.cam.saw_cut_flip"), "", true, false).clicked() {
                        c.normal = c.normal.map(|x| -x);
                        if let Some((_, _, plus)) = &mut c.read {
                            *plus = !*plus;
                        }
                    }
                    if ui_kit::icon_label_button(ui, tr!("ui.cam.saw_cut_remove"), "delete", true, true).clicked() {
                        remove = Some(i);
                    }
                });
            });
        }
        if let Some(i) = remove {
            f.cuts.remove(i);
        }
        let axes = ["X", "Y", "Z"];
        ui_kit::choice_row(ui, tr!("ui.cam.saw_cut_axis"), "cam_saw_cut_axis", &mut f.cut_axis, &axes);
        ui_kit::hint_row(ui, tr!("ui.cam.saw_cut_at"), &mut f.cut_at, tr!("ui.cam.on_machine_hint"));
        let letter = axes.get(f.cut_axis).copied().unwrap_or("X");
        let keep = [format!("−{letter}"), format!("+{letter}")];
        let keep: Vec<&str> = keep.iter().map(String::as_str).collect();
        ui_kit::choice_row(ui, tr!("ui.cam.saw_cut_keep"), "cam_saw_cut_keep", &mut f.cut_keep, &keep);
    });
    // A value typed in a cut's row moves its plane.
    for i in retyped {
        let typed = f.cuts.get(i).map(|c| length_input::eval(&app.session.doc, &c.at_text, Kind::Length));
        if let (Some(Ok(at)), Some(c)) = (typed, f.cuts.get_mut(i)) {
            let mut row = std::mem::take(c);
            let text = row.at_text.clone();
            place_cut(app, &setup, &mut row, at);
            row.at_text = text;
            if let Some(c) = f.cuts.get_mut(i) {
                *c = row;
            }
        }
    }
    let mut add = None;
    ui.horizontal_wrapped(|ui| {
        let room = f.cuts.len() < solidcraft_engine::doc::manufacture::MAX_SAW_CUTS;
        if ui_kit::icon_label_button(ui, tr!("ui.cam.saw_cut_add"), "add", room && !f.cut_at.trim().is_empty(), false).clicked() {
            add = Some(false);
        }
        if ui_kit::icon_label_button(ui, tr!("ui.cam.saw_cut_from_face"), "", room, false).clicked() {
            add = Some(true);
        }
    });
    if let Some(from_face) = add {
        add_cut(app, f, from_face);
    }
    if let Some(e) = &f.cut_error {
        ui_kit::text(ui, e, ui_kit::Text::Error("cam_saw_cut_error"));
    }
}

/// The one flat face of the part that is selected, as a geometry reference.
fn selected_face(app: &SolveApp) -> Result<String, String> {
    let st = app.session.world_state().map_err(|e| e.to_string())?;
    let picked = crate::manufacture_operation_form::flat_faces_from_selection(&st, &app.session.selection);
    match picked.refs.as_slice() {
        [one] => Ok(one.clone()),
        _ => Err(tr!("ui.cam.saw_cut_need_face").to_string()),
    }
}

/// The part's size along X, Y and Z in `around` (a stock parameter with nothing added), mm.
pub fn part_size(around: &Value) -> Option<[f64; 3]> {
    let span = |lo: &Value, hi: &Value| lo.as_f64().zip(hi.as_f64()).map(|(lo, hi)| hi - lo).filter(|v| v.is_finite());
    if around["kind"] == "box" {
        let side = |i: usize| span(&around["min"][i], &around["max"][i]);
        return Some([side(0)?, side(1)?, side(2)?]);
    }
    let across = 2.0 * around["radius"].as_f64().filter(|r| r.is_finite())?;
    Some([across, across, span(&around["z_min"], &around["z_max"])?])
}

/// What the part takes of a fixed stock along X, Y and Z: its size, and the tenon under it.
fn needed(doc: &Document, f: &StockFields) -> Option<[f64; 3]> {
    let [x, y, z] = f.filled.part?;
    Some([x, y, z + tenon_under(doc, f)])
}

/// What ProShop's row gives the boxes of the picked type.
fn given(doc: &Document, f: &StockFields) -> Given {
    let t = f.stock_type();
    let row = f.proshop.row(t).filter(|_| !t.relative());
    row.zip(needed(doc, f)).map(|(row, part)| crate::manufacture_part_stock::given(row, part)).unwrap_or_default()
}

/// Which sizes of a fixed stock are smaller than the part, in the boxes' own names; `None` when it
/// is big enough, or a size doesn't read yet.
pub(crate) fn smaller_than_part(doc: &Document, f: &StockFields) -> Option<String> {
    let t = f.stock_type();
    let [x, y, z] = needed(doc, f)?;
    let boxes: Vec<(&str, &String, f64)> = if t.boxed() {
        let [sx, sy, sz] = &f.size;
        vec![(tr!("ui.cam.stock_size_x"), sx, x), (tr!("ui.cam.stock_size_y"), sy, y), (tr!("ui.cam.stock_size_z"), sz, z)]
    } else {
        vec![(tr!("ui.cam.stock_diameter"), &f.diameter, x), (tr!("ui.cam.stock_length"), &f.length, z)]
    };
    let short = |(name, text, part): (&str, &String, f64)| {
        let mm = length_input::eval(doc, text, Kind::Length).ok()?;
        // Less than half a thousandth is the box's own rounding.
        let less = part - mm;
        // To the ten-thousandth of an inch: the last digits of a size worked out mean nothing.
        let shown = length_input::shown(doc, (less / 0.00254).round() * 0.00254);
        (less > 0.0127).then(|| tr!("ui.cam.stock_smaller_by", size = name, by = &shown).to_string())
    };
    let short: Vec<String> = boxes.into_iter().filter_map(short).collect();
    (!short.is_empty()).then(|| tr!("ui.cam.stock_smaller", sizes = &short.join(", ")).to_string())
}

/// The sizes the form filled in, worked out again from `around` (see [`fill_blanks`]): the ones
/// typed over and the ones cleared to type again stay as they are.
pub fn refill(doc: &Document, f: &mut StockFields, around: &Value) {
    f.make_room_for_the_picked_row(doc);
    let held = f.filled.held;
    let blank = f.size_boxes().map(|(text, _)| text.trim().is_empty());
    for (text, was) in f.size_boxes() {
        if *text == *was {
            text.clear();
        }
    }
    if let Some((before, with)) = f.filled.top.take()
        && f.fixed_top == with
    {
        f.fixed_top = before;
    }
    fill_blanks(doc, f, around);
    for (((text, _), blank), held) in f.size_boxes().into_iter().zip(blank).zip(held) {
        if blank && held {
            text.clear();
        }
    }
}

/// A block's or bar's size (as saved, in the setup's WCS) in the design's unit: `4 x 3 x 1 in`,
/// or `⌀2 x 6 in` for a bar or tube.
pub(crate) fn size_words(doc: &Document, stock: &Value) -> Option<String> {
    let [x, y, z] = part_size(stock)?;
    let (x, y, z) = (length_input::shown(doc, x), length_input::shown(doc, y), length_input::shown(doc, z));
    let bare = |v: &str| v.split_once(' ').map_or(v, |(n, _)| n).to_string();
    Some(if stock["kind"] == "box" { format!("{} x {} x {z}", bare(&x), bare(&y)) } else { format!("⌀{} x {z}", bare(&x)) })
}

/// Fills the sizes `f` leaves blank from `around`, the stock (as saved, in the setup's WCS) that a
/// box or cylinder around the part would be: a fixed-size stock starts at that size, a tube's
/// bore at half its outside, a tenon at two thirds of the blank across it, kept clear of the
/// blank's edges by its flanks (George, 2026-12-17: nothing starts blank). A dovetail blank's
/// height has its tenon under the part, and what was added on top around the part stays on top
/// (Verify Vera on #682). A typed size stays.
pub fn fill_blanks(doc: &Document, f: &mut StockFields, around: &Value) {
    let blank = f.size_boxes().map(|(text, _)| text.trim().is_empty());
    let top = f.fixed_top.clone();
    fill_from(doc, f, around);
    for ((text, was), blank) in f.size_boxes().into_iter().zip(blank) {
        if blank {
            was.clone_from(text);
        }
    }
    if f.fixed_top != top {
        f.filled.top = Some((top, f.fixed_top.clone()));
    }
}

fn fill_from(doc: &Document, f: &mut StockFields, around: &Value) {
    let t = f.stock_type();
    let num = |k: &str| around[k].as_f64().filter(|v| v.is_finite());
    let fill = |v: &mut String, mm: Option<f64>| {
        if v.trim().is_empty()
            && let Some(mm) = mm.filter(|mm| *mm > 0.0)
        {
            *v = length_input::shown(doc, mm);
        }
    };
    let extents: Option<[f64; 3]> = (around["kind"] == "box").then(|| {
        let side = |i: usize| around["min"][i].as_f64().zip(around["max"][i].as_f64()).map_or(0.0, |(lo, hi)| hi - lo);
        [side(0), side(1), side(2)]
    });
    let round = (around["kind"] == "cylinder").then(|| (num("radius").map(|r| 2.0 * r), num("z_max").zip(num("z_min")).map(|(hi, lo)| hi - lo)));
    let read = |v: &str, kind: Kind| length_input::eval(doc, v, kind).ok().filter(|n| n.is_finite());
    let tenon_height = read(&f.tenon_height, Kind::Length).filter(|mm| *mm > 0.0).unwrap_or(TENON_HEIGHT_MM);
    let given = given(doc, f);
    f.filled.given = given;
    if !t.relative() {
        // The height filled here has the extra on top in it: the stock's top goes up by that, not
        // its bottom down. A top typed over stays.
        let height = if t.boxed() { &f.size[2] } else { &f.length };
        let top_untouched = f.fixed_top.trim().is_empty() || read(&f.fixed_top, Kind::Length) == Some(0.0);
        if height.trim().is_empty() && top_untouched && read(&f.top, Kind::Length).is_some_and(|mm| mm > 0.0) {
            f.fixed_top = f.top.clone();
            // ProShop's height is what it is: no more goes on top than it leaves over the part.
            let height = if t.boxed() { given.size[2] } else { given.length };
            if let Some(spare) = height.zip(needed(doc, f)).map(|(h, [_, _, part])| (h - part).max(0.0))
                && read(&f.top, Kind::Length).is_some_and(|top| top > spare)
            {
                f.fixed_top = length_input::shown(doc, spare);
            }
        }
        if let Some(mut e) = extents.filter(|_| t.boxed()) {
            // Unless the bottom of the box around the part already has it ([`room_for_tenon`]).
            if t.dovetail() && f.tenon_added.is_none() {
                e[2] += tenon_height;
            }
            for ((v, mm), given) in f.size.iter_mut().zip(e).zip(given.size) {
                fill(v, given.or(Some(mm)));
            }
        }
        if let Some((diameter, length)) = round.filter(|_| !t.boxed()) {
            fill(&mut f.diameter, given.diameter.or(diameter));
            fill(&mut f.length, given.length.or(length));
        }
    }
    let typed = |v: &str| length_input::eval(doc, v, Kind::Length).ok().filter(|mm| mm.is_finite() && *mm > 0.0);
    if matches!(t, StockType::FixedTube | StockType::RelativeTube) {
        let outside = if t.relative() { round.and_then(|(d, _)| d) } else { typed(&f.diameter) };
        fill(&mut f.inner_diameter, given.inner_diameter.or(outside.map(|d| d / 2.0)));
    }
    if t.dovetail() {
        let across_at = usize::from(f.tenon_along == 0);
        let across = if t.relative() { extents.map(|e| e[across_at]) } else { f.size.get(across_at).and_then(|v| typed(v)) };
        let angle = read(&f.tenon_angle, Kind::Angle).unwrap_or(TENON_ANGLE_DEG.to_radians());
        let width = across.map(|a| (a * TENON_SHARE).min(a - 2.0 * tenon_height * angle.det_tan()));
        if f.tenon_width.trim().is_empty() {
            fill(&mut f.tenon_width, width);
            // Filled, not typed: it still follows the stock's size.
            f.tenon_width_filled = Some(f.tenon_width.clone());
        }
    }
}

/// A dovetail blank's tenon parameter: lengths in mm, the angle in radians; no width when the
/// width box is blank.
fn tenon(doc: &Document, f: &StockFields) -> Result<Value, String> {
    let mm = |v: &str| length_input::eval(doc, v, Kind::Length).map_err(|e| e.to_string());
    let angle =
        if f.tenon_angle.trim().is_empty() { 0.0 } else { length_input::eval(doc, &f.tenon_angle, Kind::Angle).map_err(|e| e.to_string())? };
    let along = if f.tenon_along == 1 { "y" } else { "x" };
    let mut t = json!({ "height": mm(&f.tenon_height)?, "angle": angle, "along": along });
    // Left blank, the engine makes it 2/3 of the stock across the tenon.
    if !f.tenon_width.trim().is_empty() {
        t["width"] = json!(mm(&f.tenon_width)?);
    }
    Ok(t)
}

/// A number without trailing zeros.
fn trim_number(v: f64) -> String {
    let text = format!("{v:.6}");
    let text = text.trim_end_matches('0').trim_end_matches('.');
    if text == "-0" || text.is_empty() { "0".into() } else { text.into() }
}

/// The share of the stock across a tenon that a new tenon takes (George, 2026-12-09: "a dovetail
/// should by default be 2/3 of the stock in that direction").
const TENON_SHARE: f64 = 2.0 / 3.0;

/// A fixed dovetail blank's tenon width, when its box is blank or still holds what the form put
/// there: 2/3 of the box across the tenon (George, 2026-12-17: nothing opens blank).
pub fn drive_tenon_width(doc: &Document, f: &mut StockFields) {
    let t = f.stock_type();
    if !t.dovetail() || t.relative() {
        return;
    }
    let across = if f.tenon_along == 1 { &f.size[0] } else { &f.size[1] };
    let Ok(across) = length_input::eval(doc, across, Kind::Length) else { return };
    let value = length_input::shown(doc, across * TENON_SHARE);
    if f.tenon_width.trim().is_empty() || f.tenon_width_filled.as_deref() == Some(f.tenon_width.as_str()) {
        f.tenon_width.clone_from(&value);
        f.tenon_width_filled = Some(value);
    }
}

/// A length row a person can have their own default for (its right-click menu).
fn own_row(app: &mut SolveApp, ui: &mut egui::Ui, field: Own, label: &str, text: &mut String) {
    // Only a right-click's menu says the shop's value: no file is read for a form left open.
    let shop = ui_kit::row_menu_wanted(ui.ctx()).then(|| crate::manufacture_window::shop_defaults(app)).flatten();
    let doc = &app.session.doc;
    let saved = &mut app.preferences.cam_my_defaults;
    let asked = my_defaults::setup_row(doc, saved, shop.as_ref(), ui, field, text, |ui, text| {
        ui_kit::expr_row(ui, label, text);
    });
    if let Some(ask) = asked {
        my_defaults::setup_act(doc, saved, field, ask);
    }
}

/// The shapes the form offers as pictures. Each is one or two of [`STOCK_TYPES`]: added around the
/// part, and a fixed size.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Shape {
    Box,
    Round,
    Tube,
    Dovetail,
    Last,
    Other,
}

impl Shape {
    fn of(t: StockType) -> Self {
        match t {
            StockType::RelativeBox | StockType::FixedBox => Shape::Box,
            StockType::RelativeCylinder | StockType::FixedCylinder => Shape::Round,
            StockType::RelativeTube | StockType::FixedTube => Shape::Tube,
            StockType::RelativeDovetail | StockType::FixedDovetail => Shape::Dovetail,
            StockType::FromSetup => Shape::Last,
            StockType::Body | StockType::Casting => Shape::Other,
        }
    }

    /// The stock type this shape is, `fixed` in size or around the part.
    fn stock_type(self, fixed: bool) -> StockType {
        match (self, fixed) {
            (Shape::Box, false) => StockType::RelativeBox,
            (Shape::Box, true) => StockType::FixedBox,
            (Shape::Round, false) => StockType::RelativeCylinder,
            (Shape::Round, true) => StockType::FixedCylinder,
            (Shape::Tube, false) => StockType::RelativeTube,
            (Shape::Tube, true) => StockType::FixedTube,
            (Shape::Dovetail, false) => StockType::RelativeDovetail,
            (Shape::Dovetail, true) => StockType::FixedDovetail,
            (Shape::Last, _) => StockType::FromSetup,
            (Shape::Other, _) => StockType::Body,
        }
    }
}

/// The stock's shape as pictures, then how its size is given (or which of the other kinds it is).
fn pick_shape(ui: &mut egui::Ui, f: &mut StockFields) {
    let now = Shape::of(f.stock_type());
    let shapes = [
        (Shape::Box, art::block as fn(&egui::Painter, egui::Rect), tr!("ui.cam.shape_box"), tr!("ui.cam.shape_box_tip")),
        (Shape::Round, art::round, tr!("ui.cam.shape_round"), tr!("ui.cam.shape_round_tip")),
        (Shape::Tube, art::tube, tr!("ui.cam.shape_tube"), tr!("ui.cam.shape_tube_tip")),
        (Shape::Dovetail, art::dovetail, tr!("ui.cam.shape_dovetail"), tr!("ui.cam.shape_dovetail_tip")),
        (Shape::Last, art::left_over, tr!("ui.cam.shape_last"), tr!("ui.cam.shape_last_tip")),
        (Shape::Other, art::other, tr!("ui.cam.shape_other"), tr!("ui.cam.shape_other_tip")),
    ];
    // The first setup has none before it.
    let shown: Vec<_> = shapes.into_iter().filter(|(s, ..)| *s != Shape::Last || now == Shape::Last || !f.setups.is_empty()).collect();
    let tiles: Vec<page::Tile<'_>> = shown
        .iter()
        .map(|(s, draw, label, about)| page::Tile {
            art: page::Art::Drawn(*draw),
            label,
            about,
            on: *s == now,
            target: format!("cam:stock-shape:{}", format!("{s:?}").to_lowercase()),
        })
        .collect();
    let t = f.stock_type();
    let fixed = t.around().is_some() && !t.relative();
    if let Some((s, ..)) = page::tile_line(ui, "cam_stock_shape", &tiles).and_then(|i| shown.get(i))
        && *s != now
    {
        f.kind = index_of(s.stock_type(fixed));
        return;
    }
    let choices = match now {
        Shape::Last => return,
        Shape::Other => [(StockType::Body, tr!("ui.cam.stock_body")), (StockType::Casting, tr!("ui.cam.stock_casting"))],
        shape => [(shape.stock_type(false), tr!("ui.cam.stock_added")), (shape.stock_type(true), tr!("ui.cam.stock_fixed"))],
    };
    let mut at = usize::from(choices[1].0 == t);
    ui.add_space(solidcraft_theme::Tokens::get().space_4);
    if ui_kit::segmented(ui, &mut at, &choices.map(|(_, words)| words), ui_kit::Segments::default())
        && let Some((picked, _)) = choices.get(at)
    {
        f.kind = index_of(*picked);
    }
}

/// The dovetail tenon under a blank.
fn tenon_rows(app: &mut SolveApp, ui: &mut egui::Ui, f: &mut StockFields) {
    page::pair(
        ui,
        f,
        |ui, f| {
            let follows = f.tenon_width_filled.as_ref() == Some(&f.tenon_width);
            let mark = follows.then(|| page::follows(tr!("ui.cam.tenon_width_follows")));
            ui_kit::with_row_label_tooltip(ui, tr!("ui.cam.tenon_width_blank"), |ui| {
                ui_kit::marked_expr_row(ui, tr!("ui.cam.tenon_width"), &mut f.tenon_width, tr!("ui.cam.tenon_width_hint"), mark);
            });
        },
        |ui, f| {
            own_row(app, ui, Own::TenonHeight, tr!("ui.cam.tenon_height"), &mut f.tenon_height);
        },
    );
    page::pair(
        ui,
        f,
        |ui, f| {
            ui_kit::expr_row(ui, tr!("ui.cam.tenon_angle"), &mut f.tenon_angle);
        },
        |ui, f| {
            let along = [tr!("ui.cam.along_x"), tr!("ui.cam.along_y")];
            ui_kit::choice_row(ui, tr!("ui.cam.tenon_along"), "cam_tenon_along", &mut f.tenon_along, &along);
        },
    );
}

/// The sizes of a box, round bar, tube or dovetail blank, beside the picture they are of.
fn sizes(ui: &mut egui::Ui, f: &mut StockFields) {
    let t = f.stock_type();
    // Where a size came from is in its hover, not a line of its own (George, 2026-12-23: "we dont
    // need the extra text").
    let from_proshop = f.proshop.source(t);
    let around = match f.proshop.error() {
        Some(why) => format!("{}\n{}", tr!("ui.cam.stock_from_part"), tr!("ui.cam.stock_proshop_error", why = why)),
        None => tr!("ui.cam.stock_from_part").to_string(),
    };
    let filled = |ui: &mut egui::Ui, label: &str, text: &mut String, was: &str, given: Option<f64>| {
        let filled = !text.trim().is_empty() && text.as_str() == was;
        let tip = from_proshop.as_ref().filter(|_| given.is_some()).unwrap_or(&around);
        // Drawn the same with nothing to say: another box after the first key would end the typing.
        ui_kit::with_row_label_tooltip(ui, if filled { tip.as_str() } else { "" }, |ui| ui_kit::expr_row(ui, label, text))
    };
    let rows = |ui: &mut egui::Ui, f: &mut StockFields, hot: &mut Option<StockDim>| {
        if t.relative() {
            page::watch(ui, hot, StockDim::Side, |ui| ui_kit::expr_row(ui, tr!("ui.cam.stock_side"), &mut f.side));
            // Along the setup's Z, so on a flipped setup "top" is the part's other face: said in
            // the words and the hovers (from a flipped setup read backwards).
            let boxes = [tr!("ui.cam.stock_unit_above"), tr!("ui.cam.stock_unit_below")];
            ui_kit::with_row_label_tooltip(ui, tr!("ui.cam.stock_height_help"), |ui| {
                ui_kit::boxes_row(ui, tr!("ui.cam.stock_height"), &boxes, |ui, i| {
                    let (dim, help, label, text) = match i {
                        0 => (StockDim::Top, tr!("ui.cam.stock_top_help"), tr!("ui.cam.stock_top"), &mut f.top),
                        _ => (StockDim::Bottom, tr!("ui.cam.stock_bottom_help"), tr!("ui.cam.stock_bottom"), &mut f.bottom),
                    };
                    page::watch(ui, hot, dim, |ui| ui_kit::with_row_label_tooltip(ui, help, |ui| ui_kit::expr_row(ui, label, text)));
                })
            });
        } else if t.boxed() {
            let (was, given) = (&f.filled.size, f.filled.given.size);
            let [x, y, z] = &mut f.size;
            page::watch(ui, hot, StockDim::Across, |ui| filled(ui, tr!("ui.cam.stock_size_x"), x, &was[0], given[0]));
            page::watch(ui, hot, StockDim::Depth, |ui| filled(ui, tr!("ui.cam.stock_size_y"), y, &was[1], given[1]));
            page::watch(ui, hot, StockDim::Height, |ui| filled(ui, tr!("ui.cam.stock_size_z"), z, &was[2], given[2]));
        } else {
            let was = &f.filled;
            page::watch(ui, hot, StockDim::Across, |ui| filled(ui, tr!("ui.cam.stock_diameter"), &mut f.diameter, &was.diameter, was.given.diameter));
            page::watch(ui, hot, StockDim::Height, |ui| filled(ui, tr!("ui.cam.stock_length"), &mut f.length, &was.length, was.given.length));
        }
        if Shape::of(t) == Shape::Tube {
            // A tube around the part has a typed bore, one of a fixed size a bore filled in.
            let was = &f.filled;
            page::watch(ui, hot, StockDim::Inner, |ui| {
                if t.relative() {
                    ui_kit::expr_row(ui, tr!("ui.cam.stock_inner_diameter"), &mut f.inner_diameter)
                } else {
                    filled(ui, tr!("ui.cam.stock_inner_diameter"), &mut f.inner_diameter, &was.inner_diameter, was.given.inner_diameter)
                }
            });
        }
        if !t.relative() {
            page::watch(ui, hot, StockDim::Top, |ui| {
                ui_kit::with_row_label_tooltip(ui, tr!("ui.cam.stock_fixed_note"), |ui| {
                    ui_kit::expr_row(ui, tr!("ui.cam.stock_fixed_top"), &mut f.fixed_top)
                })
            });
        }
        // The stock to one side of the part (George, 2026-12-29).
        let (help, label, pair) = match t.relative() {
            true if t.shape() != "box" => return,
            true => (tr!("help.cam.stock_extra"), tr!("ui.cam.stock_extra"), &mut f.extra),
            false => (tr!("help.cam.stock_off_center"), tr!("ui.cam.stock_off_center"), &mut f.off_center),
        };
        ui_kit::with_row_label_tooltip(ui, help, |ui| {
            ui_kit::boxes_row(ui, label, &["X", "Y"], |ui, i| {
                let axis = if i == 0 { "X" } else { "Y" };
                ui_kit::expr_row(ui, &format!("{label} {axis}"), &mut pair[i.min(1)]);
            })
        });
    };
    page::beside_picture(ui, f, "cam:stock-picture", rows, |ui, f, pic, hot| {
        let text = |d: StockDim| {
            let typed = match d {
                StockDim::Side => &f.side,
                StockDim::Top if t.relative() => &f.top,
                StockDim::Top => &f.fixed_top,
                StockDim::Bottom => &f.bottom,
                StockDim::Across if t.boxed() => &f.size[0],
                StockDim::Across => &f.diameter,
                StockDim::Depth => &f.size[1],
                StockDim::Height if t.boxed() => &f.size[2],
                StockDim::Height => &f.length,
                StockDim::Inner => &f.inner_diameter,
            };
            typed.trim().to_string()
        };
        let shown = figure::Shown { kind: t, text: &text, part_word: tr!("ui.cam.figure_part"), stock_word: tr!("ui.cam.figure_stock") };
        figure::paint_stock(ui.painter(), pic, &shown, hot);
    });
}

/// The stock's rows seldom changed, for the form's More: rounding a stock around the part up.
pub(crate) fn show_more(app: &mut SolveApp, ui: &mut egui::Ui, f: &mut StockFields) {
    if f.stock_type().relative() {
        let locked = f.changed;
        ui.add_enabled_ui(!locked, |ui| own_row(app, ui, Own::StockRoundTo, tr!("ui.cam.stock_round_to"), &mut f.round_to));
    }
}

/// What the component a drawn stock is made in is called.
const DRAWN_STOCK: &str = "Stock";

/// The names of [`stock_only`]'s bodies, and the session and revision they are of.
type StockOnly = ((u64, u64), std::rc::Rc<Vec<String>>);

thread_local! {
    /// The last [`stock_only`]: it is asked for every body in every frame.
    static STOCK_ONLY: std::cell::RefCell<Option<StockOnly>> = const { std::cell::RefCell::new(None) };
}

/// The design's bodies that are only a saved setup's stock: no setup's part and no fixture.
pub(crate) fn stock_only(app: &SolveApp) -> std::rc::Rc<Vec<String>> {
    use solidcraft_engine::doc::manufacture::model::Stock;
    let key = (app.session.uid, app.session.work_revision());
    if let Some(kept) = STOCK_ONLY.with_borrow(|k| k.as_ref().filter(|(of, _)| *of == key).map(|(_, names)| names.clone())) {
        return kept;
    }
    let setups = &app.session.doc.manufacture.setups;
    let used = |b: &String| setups.iter().any(|s| s.part_bodies.contains(b) || s.fixture_bodies.contains(b));
    let of = setups.iter().filter_map(|s| match &s.stock {
        Stock::Body { body, also, .. } => Some(std::iter::once(body).chain(also)),
        _ => None,
    });
    let names = std::rc::Rc::new(of.flatten().filter(|b| !used(b)).cloned().collect::<Vec<_>>());
    STOCK_ONLY.set(Some((key, names.clone())));
    names
}

/// Whether the view leaves `body` out in the Manufacture tab, because the setup's stock is drawn in
/// its place: solid, it hides the part and takes the clicks meant for it. It is back in the
/// design's own tabs, while a setup's form is on picked bodies for its stock or waits for a body of
/// the part, and in the form of a toolpath that goes by it or waits for a body.
pub(crate) fn is_left_to_the_stock(app: &SolveApp, body: &str) -> bool {
    use crate::manufacture_window::{Form, TAB};
    let Some(w) = app.manufacture.as_ref().filter(|w| app.ui.tab == TAB && w.is_on(&app.session.document_id)) else { return false };
    if !stock_only(app).iter().any(|b| b == body) {
        return false;
    }
    match &w.form {
        Some(Form::Setup(f)) => {
            !matches!(f.stock.stock_type(), StockType::Body | StockType::Casting) && f.place.pick != Some(crate::manufacture_setup::PickFor::Part)
        }
        Some(Form::Operation(f)) => {
            let mut saved = app.session.doc.manufacture.setups.iter().flat_map(|s| &s.operations).filter(|o| f.editing.as_ref() == Some(&o.id));
            let own_model = saved.any(|o| o.model.as_ref().is_some_and(|m| m.bodies.iter().any(|b| b == body)));
            !own_model && !crate::manufacture_boundary_form::goes_by_body(f, body)
        }
        _ => true,
    }
}

/// The bodies [`is_left_to_the_stock`] says so of.
pub(crate) fn left_to_the_stock(app: &SolveApp) -> Vec<String> {
    stock_only(app).iter().filter(|b| is_left_to_the_stock(app, b)).cloned().collect()
}

/// Draws the stock with the design's own tools (George, 2026-12-29): a new component for it is
/// made, the design's tab opened and a sketch started. The setup form stays as it is behind the tab.
pub(crate) fn draw_stock(app: &mut SolveApp, f: &mut StockFields) {
    let before = crate::manufacture_window::design_bodies(app);
    let from = (app.session.active_component, app.session.active_occurrence_path.clone());
    // In the design itself: inside a vise being changed there it would be one of the vise's parts.
    if app.run("component.create", json!({ "name": DRAWN_STOCK, "parent": 0 })).is_err() {
        return;
    }
    f.drawing = Some(before);
    f.drawing_from = from;
    app.ui.tab = "MODEL".into();
    app.start("sketch.create");
}

/// Back at the form, the bodies made since [`draw_stock`] are the picked stock, and the component
/// worked in before is worked in again. Nothing made yet: it goes on waiting.
pub(crate) fn take_drawn(app: &mut SolveApp, f: &mut StockFields) {
    let Some(before) = &f.drawing else { return };
    if app.ui.tab != crate::manufacture_window::TAB {
        return;
    }
    let now = crate::manufacture_window::design_bodies(app);
    let made: Vec<String> = now.iter().filter(|b| !before.contains(b)).cloned().collect();
    if made.is_empty() {
        return;
    }
    f.drawing = None;
    f.bodies = now;
    f.picked = made;
    let (component, path) = std::mem::take(&mut f.drawing_from);
    let mut back = json!({ "component": component });
    if let Some(path) = path {
        back["occurrence"] = json!(path.last());
        back["path"] = json!(path);
    }
    // Gone meanwhile: the whole design.
    if app.run("component.activate", back).is_err() {
        let _ = app.run("component.activate", json!({ "component": 0 }));
    }
}

/// The stock grows by the tenon's height when a dovetail blank is picked, and gives it back when
/// one is left (George 2026-12-09: "when dt it the stock should know that it needs to be .080
/// taller"): the blank keeps its size above the part's bottom and the tenon is under it. A box
/// around the part grows at its bottom; a fixed box in its height. Typed over afterwards like
/// any size. `before` is the type picked before this change.
pub fn room_for_tenon(doc: &Document, f: &mut StockFields, before: StockType) {
    let after = f.stock_type();
    if before.dovetail() == after.dovetail() {
        return;
    }
    let (t, sign) = if after.dovetail() { (after, 1.0) } else { (before, -1.0) };
    // A fixed height left blank is filled with the tenon in it ([`fill_blanks`]), and one the
    // form filled in is worked out again for the new type.
    if !t.relative() && (f.size[2].trim().is_empty() || f.size[2] == f.filled.size[2]) {
        // The bottom of the box around the part had the tenon in it: going back takes it out.
        if !after.dovetail()
            && let Some(h) = f.tenon_added.take()
            && let Ok(bottom) = length_input::eval(doc, &f.bottom, Kind::Length)
        {
            f.bottom = length_input::shown(doc, (bottom - h).max(0.0));
        }
        return;
    }
    // Going back takes off what was added; with nothing added here, the tenon's height now.
    let typed = || length_input::eval(doc, &f.tenon_height, Kind::Length).unwrap_or(TENON_HEIGHT_MM);
    let h = if after.dovetail() { typed() } else { f.tenon_added.take().unwrap_or_else(typed) };
    let field = if t.relative() { &mut f.bottom } else { &mut f.size[2] };
    // A size that doesn't read is left for the person to type.
    let now = if field.trim().is_empty() { Ok(0.0) } else { length_input::eval(doc, field, Kind::Length) };
    if let Ok(now) = now {
        *field = length_input::shown(doc, (now + sign * h).max(0.0));
        if after.dovetail() {
            f.tenon_added = Some(h);
        }
    }
}

/// Draw the Stock section.
pub fn show(app: &mut SolveApp, ui: &mut egui::Ui, f: &mut StockFields) {
    if f.changed {
        ui_kit::text(ui, tr!("ui.cam.stock_changed"), ui_kit::Text::Note("cam_stock_changed"));
        ui_kit::with_row_label_tooltip(ui, tr!("ui.cam.stock_as_typed_tip"), |ui| {
            let button = ui_kit::icon_label_button(ui, tr!("cmd.cam.setup.stock_as_typed"), "cam_stock", true, false);
            crate::scenario::publish_target("cam:stock-as-typed", button.rect);
            f.put_back = button.clicked();
        });
    }
    let locked = f.changed;
    ui.add_enabled_ui(!locked, |ui| rows(app, ui, f));
}

/// The button that gets the stock's sizes from ProShop, the day they are of, and why there are none.
fn get_from_proshop(app: &SolveApp, ui: &mut egui::Ui, f: &mut StockFields) {
    let t = f.stock_type();
    ui.horizontal_wrapped(|ui| {
        let button = ui_kit::icon_label_button(ui, tr!("ui.cam.stock_proshop_get"), "import", !f.proshop.getting(), false)
            .backing_on_hover_text(tr!("help.cam.stock_proshop_get"));
        crate::scenario::publish_target("cam:stock-from-proshop", button.rect);
        if button.clicked() {
            f.proshop.get(app, ui.ctx());
        }
        if let Some(day) = f.proshop.day(t) {
            ui_kit::text(ui, &tr!("ui.cam.stock_proshop_day", day = &day), ui_kit::Text::Note("cam_stock_proshop_day"));
        }
    });
    if let Some(to) = f.proshop.answered(t) {
        f.kind = index_of(to);
        room_for_tenon(&app.session.doc, f, t);
        f.filled.from = None;
        ui.ctx().request_repaint();
    }
    if let Some(why) = f.proshop.nothing() {
        ui_kit::text(ui, &why, ui_kit::Text::Note("cam_stock_proshop_none"));
    }
}

/// The section's shapes and the rows of the one picked.
fn rows(app: &mut SolveApp, ui: &mut egui::Ui, f: &mut StockFields) {
    let before = f.stock_type();
    pick_shape(ui, f);
    f.read_still_part(&app.session);
    room_for_tenon(&app.session.doc, f, before);
    drive_tenon_width(&app.session.doc, f);
    let t = f.stock_type();
    // Its rows are of another shape: the row picked before is not among them.
    if before.boxed() != t.boxed() || (before == StockType::FixedTube) != (t == StockType::FixedTube) {
        f.proshop.picked = 0;
    }
    match t {
        StockType::Body => {
            take_drawn(app, f);
            for (body, gone) in f.body_rows() {
                let mut on = f.picked.contains(&body);
                let label = if gone { tr!("ui.cam.stock_body_gone", body = &body).to_string() } else { body.clone() };
                ui.push_id(("cam_stock_body", body.as_str()), |ui| {
                    if ui_kit::checkbox(ui, &label, &mut on).changed() {
                        f.toggle_picked(std::slice::from_ref(&body));
                    }
                });
            }
            if ui_kit::icon_label_button(ui, tr!("ui.cam.stock_draw"), "sketch", true, false)
                .backing_on_hover_text(tr!("help.cam.stock_draw"))
                .clicked()
            {
                draw_stock(app, f);
            }
        }
        StockType::Casting => crate::manufacture_casting_form::show(app, ui, &mut f.casting),
        StockType::FromSetup => {
            let setups: Vec<&str> = f.setups.iter().map(|(_, name)| name.as_str()).collect();
            ui_kit::choice_row(ui, tr!("ui.cam.stock_setup_pick"), "cam_stock_setup", &mut f.from_setup, &setups);
            saw_cuts(app, ui, f);
        }
        _ => {
            // Several of ProShop's rows fit, or it isn't sure of the one: the programmer says.
            let rows: Vec<String> = f.proshop.rows(t).iter().map(|r| r.words()).collect();
            if f.proshop.asks(t) {
                let none = tr!("ui.cam.stock_proshop_pick").to_string();
                let names: Vec<&str> = std::iter::once(&none).chain(&rows).map(String::as_str).collect();
                f.proshop.picked = f.proshop.picked.min(rows.len());
                ui_kit::choice_row(ui, tr!("ui.cam.stock_proshop"), "cam_stock_proshop", &mut f.proshop.picked, &names);
            }
            if !t.relative() {
                get_from_proshop(app, ui, f);
            }
            let typing = page::typed_in(ui, |ui| sizes(ui, f));
            // The changed one is held against the part by the engine, as it is.
            let why = Some(()).filter(|()| !f.changed).and_then(|()| smaller_than_part(&app.session.doc, f));
            // A size half typed is always too small: a new line waits until the box is left.
            f.said_smaller = why.is_some() && (f.said_smaller || !typing);
            if let Some(why) = why.filter(|_| f.said_smaller) {
                ui_kit::text(ui, &why, ui_kit::Text::Error("cam_stock_smaller"));
            }
            if t.dovetail() {
                page::kept(ui, "cam_stock_tenon", |ui| tenon_rows(app, ui, f));
            }
        }
    }
}
