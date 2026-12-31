//! The setup form's model, orientation and origin sections, in the order George sets a job up
//! (2026-12-06): the model, then the stock, then the fixture, then which way the part sits, then
//! where zero is, then the work offset. The engine works every point out from exact geometry
//! (`wcs.origin_at`); this file only gathers the choices.

use serde_json::{Map, Value, json};
use solidcraft_engine::Sel;
use solidcraft_engine::doc::{Document, expr::Kind};

use crate::manufacture_page as page;
use crate::manufacture_setup_figure as figure;
use crate::ui_kit;
use crate::ui_kit::BackingTooltipExt as _;

/// The six directions an axis can point along, in design coordinates, with their labels.
pub const DIRECTIONS: [(&str, [f64; 3]); 6] = [
    ("ui.cam.dir_px", [1.0, 0.0, 0.0]),
    ("ui.cam.dir_nx", [-1.0, 0.0, 0.0]),
    ("ui.cam.dir_py", [0.0, 1.0, 0.0]),
    ("ui.cam.dir_ny", [0.0, -1.0, 0.0]),
    ("ui.cam.dir_pz", [0.0, 0.0, 1.0]),
    ("ui.cam.dir_nz", [0.0, 0.0, -1.0]),
];

const PLUS_Z: usize = 4;
const PLUS_X: usize = 0;

/// Where zero goes.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Origin {
    /// Left as the setup has it (an edit that does not touch it).
    #[default]
    AsSet,
    /// A point of the stock box: each axis 0 low, 1 middle, 2 high, in the WCS.
    Stock([usize; 3]),
    /// A point of the part's box.
    Model([usize; 3]),
    /// A picked corner or round edge: its reference and where it was clicked.
    Picked(Option<(String, [f64; 3])>),
    /// The design's own 0,0,0.
    Design,
    /// Where picked faces, edges, axes, corners and a fixture's named places meet (George,
    /// 2026-12-07: "sometimes a part of the fixture is the zero", "3 planes or 2 axis or whatever
    /// combo"). Each is a CAM-model zero pick as the command takes it; the engine reads every one
    /// from exact geometry and says where they put zero.
    Picks(Vec<Value>),
    /// Each setup axis from its own place (George, 2026-12-21: "click somewhere for x and y to
    /// be and then set z to bottom of stock or model"; "same origin as previous setup"). Sent as
    /// zero picks: axes from the same place share one.
    Axes([AxisFrom; 3]),
}

/// Where one setup axis takes zero from.
#[derive(Clone, Debug, PartialEq)]
pub enum AxisFrom {
    /// A side of a box along that axis: the part's when `part`, else the stock's; `side` is 0 low
    /// (left, front, bottom), 1 middle, 2 high (right, back, top).
    Side { part: bool, side: usize },
    /// A spot clicked on the model: the zero pick it makes (a corner, a round edge's center or a
    /// spot on a face), or `None` until one is clicked.
    Spot(Option<Value>),
    /// The same spot as an earlier setup's zero, by that setup's id. That setup's zero moving
    /// moves this one too (George, 2026-12-21: "i would like it to follow").
    Setup(String),
}

/// The rows a setup set axis by axis starts with: the sides zero was on (left, front and top
/// from anything else), of the part when it was on the part or when the stock has no box of its
/// own to take a side of.
fn new_axes(was: &Origin, no_stock_box: bool) -> [AxisFrom; 3] {
    let (part, sides) = match was {
        Origin::Model(s) => (true, *s),
        Origin::Stock(s) => (no_stock_box, *s),
        _ => (no_stock_box, [0, 0, 2]),
    };
    sides.map(|side| AxisFrom::Side { part, side })
}

const AXIS_NAMES: [&str; 3] = ["x", "y", "z"];

/// The side labels of each setup axis.
const SIDE_KEYS: [[&str; 3]; 3] = [
    ["ui.cam.side_left", "ui.cam.side_centre", "ui.cam.side_right"],
    ["ui.cam.side_front", "ui.cam.side_centre", "ui.cam.side_back"],
    ["ui.cam.side_bottom", "ui.cam.side_middle", "ui.cam.side_top"],
];

/// The zero picks axis-by-axis rows make: a box side is one pick per axis; axes taking the same
/// clicked spot or the same earlier setup share one pick, which names those axes (all three: the
/// spot or setup alone).
///
/// `away` is how far zero is from each row's place along its axis, mm; an axis with a distance has
/// a pick of its own.
pub fn axes_picks(rows: &[AxisFrom; 3], away: [f64; 3]) -> Result<Vec<Value>, String> {
    let mut picks = Vec::new();
    let mut shared: Vec<(Value, Vec<&str>)> = Vec::new();
    for (i, row) in rows.iter().enumerate() {
        let off = |pick: Value| json!({"on": "away", "axis": AXIS_NAMES[i], "by": away[i], "pick": pick});
        let inner = match row {
            AxisFrom::Side { part, side } => {
                let of = if *part { "part" } else { "stock" };
                let side = ["min", "mid", "max"][(*side).min(2)];
                let axis = AXIS_NAMES[i];
                let pick = json!({"on": "side", "of": of, "axis": axis, "side": side});
                picks.push(if away[i] == 0.0 { pick } else { off(pick) });
                continue;
            }
            AxisFrom::Spot(None) => return Err(tr!("ui.cam.axis_spot_first", axis = &AXIS_NAMES[i].to_uppercase()).to_string()),
            AxisFrom::Spot(Some(pick)) => pick.clone(),
            AxisFrom::Setup(id) => json!({"on": "setup", "setup": id}),
        };
        if away[i] != 0.0 {
            picks.push(off(inner));
            continue;
        }
        match shared.iter_mut().find(|(p, _)| *p == inner) {
            Some((_, axes)) => axes.push(AXIS_NAMES[i]),
            None => shared.push((inner, vec![AXIS_NAMES[i]])),
        }
    }
    for (inner, axes) in shared {
        picks.push(if axes.len() == 3 { inner } else { json!({"on": "axes", "axes": axes, "pick": inner}) });
    }
    Ok(picks)
}

/// The axis-by-axis rows saved `picks` came from, when they are such rows: every axis set once,
/// by a box side, a spot or an earlier setup.
///
/// With them, how far zero is from each row's place, mm.
pub fn axes_rows(picks: &[Value]) -> Option<([AxisFrom; 3], [f64; 3])> {
    let mut rows: [Option<AxisFrom>; 3] = [None, None, None];
    let mut away = [0.0; 3];
    let mut set = |axis: &Value, from: AxisFrom| -> Option<()> {
        let i = AXIS_NAMES.iter().position(|a| axis.as_str() == Some(*a))?;
        rows[i].is_none().then_some(())?;
        rows[i] = Some(from);
        Some(())
    };
    let from = |inner: &Value| -> Option<AxisFrom> {
        match inner["on"].as_str()? {
            "setup" => Some(AxisFrom::Setup(inner["setup"].as_str()?.to_string())),
            "part" | "stock" | "design_fixture" if ["point", "on_face", "axis"].iter().any(|k| inner["geometry"]["kind"] == *k) => {
                Some(AxisFrom::Spot(Some(inner.clone())))
            }
            "construction" | "sketch" | "datum" | "fixture" => Some(AxisFrom::Spot(Some(inner.clone()))),
            _ => None,
        }
    };
    let side_of = |pick: &Value| {
        let side = ["min", "mid", "max"].iter().position(|s| pick["side"].as_str() == Some(*s))?;
        Some(AxisFrom::Side { part: pick["of"] == "part", side })
    };
    for pick in picks {
        match pick["on"].as_str()? {
            "side" => set(&pick["axis"], side_of(pick)?)?,
            "away" => {
                let inner = &pick["pick"];
                let i = AXIS_NAMES.iter().position(|a| pick["axis"].as_str() == Some(*a))?;
                away[i] = pick["by"].as_f64()?;
                set(&pick["axis"], if inner["on"] == "side" { side_of(inner)? } else { from(inner)? })?;
            }
            "axes" => {
                let f = from(&pick["pick"])?;
                for axis in pick["axes"].as_array()? {
                    set(axis, f.clone())?;
                }
            }
            _ => {
                let f = from(pick)?;
                for axis in AXIS_NAMES {
                    set(&json!(axis), f.clone())?;
                }
            }
        }
    }
    let [Some(x), Some(y), Some(z)] = rows else { return None };
    Some(([x, y, z], away))
}

/// The names the axis rows are said with: the setups before this one and the fixtures.
#[derive(Clone, Copy, Debug)]
pub struct Names<'a> {
    pub earlier: &'a [(String, String)],
    pub fixtures: &'a [ZeroFixture],
}

/// One axis row in words: "Stock: Left", "Part: Top", "A corner of Body1", "Same spot as OP 50's
/// zero".
pub fn axis_words(axis: usize, row: &AxisFrom, names: Names<'_>) -> String {
    match row {
        AxisFrom::Side { part, side } => {
            let side = solidcraft_ui_text::tr_by_id(SIDE_KEYS[axis.min(2)][(*side).min(2)]).to_string();
            if *part { tr!("ui.cam.axis_on_part", side = &side) } else { tr!("ui.cam.axis_on_stock", side = &side) }.to_string()
        }
        AxisFrom::Spot(None) => tr!("ui.cam.axis_spot_none").to_string(),
        AxisFrom::Spot(Some(pick)) if pick["on"] == "datum" || pick["on"] == "fixture" => zero_pick_words(pick, names.fixtures),
        AxisFrom::Spot(Some(pick)) => spot_words(pick),
        AxisFrom::Setup(id) => {
            let name = names.earlier.iter().find(|(i, _)| i == id).map_or(id.as_str(), |(_, n)| n.as_str());
            tr!("ui.cam.axis_same_as", setup = name).to_string()
        }
    }
}

/// A pick on the design's own reference geometry in words; `None` for any other pick.
fn reference_words(pick: &Value) -> Option<String> {
    match pick["on"].as_str()? {
        "construction" => Some(tr!("ui.cam.zero_what_construction", name = pick["name"].as_str().unwrap_or_default()).to_string()),
        "sketch" => Some(tr!("ui.cam.zero_what_sketch").to_string()),
        _ => None,
    }
}

/// A distance box as it is said after its place: " +0.5", " -0.25"; nothing for none.
fn away_words(text: &str) -> String {
    let text = text.trim();
    if text.is_empty() || text.parse::<f64>() == Ok(0.0) {
        String::new()
    } else if text.starts_with(['-', '+']) {
        format!(" {text}")
    } else {
        format!(" +{text}")
    }
}

/// A clicked spot in words, by what it snapped to.
fn spot_words(pick: &Value) -> String {
    if let Some(words) = reference_words(pick) {
        return words;
    }
    let body = pick["body"].as_str().map_or_else(|| tr!("ui.cam.origin_word_stock").to_string(), str::to_string);
    match pick["geometry"]["kind"].as_str() {
        Some("on_face") => tr!("ui.cam.spot_on_face", body = &body).to_string(),
        Some("point") => tr!("ui.cam.spot_point", body = &body).to_string(),
        Some("axis") => tr!("ui.cam.zero_what_axis", body = &body).to_string(),
        _ => tr!("ui.cam.zero_what_unknown").to_string(),
    }
}

/// The most picks a zero takes (the CAM model's limit).
pub const MAX_ZERO_PICKS: usize = solidcraft_engine::doc::manufacture::model::MAX_ZERO_PICKS;

/// A fixture of the setup with named places zero can go on.
#[derive(Clone, Debug, PartialEq)]
pub struct ZeroFixture {
    /// The name the setup knows the fixture by.
    pub id: String,
    pub name: String,
    /// Its places: id, name, and whether the one click that takes a fixture's zero leaves it out
    /// (it rides the moving jaw, or another place sets that axis).
    pub datums: Vec<(String, String, bool)>,
}

/// The stock's sides and middles a zero pick can name, with their labels: left and right are
/// along X, front and back along Y, as the stock origin rows have them.
const STOCK_PLACES: [(&str, &str, &str); 9] = [
    ("ui.cam.zero_stock_top", "+z", ""),
    ("ui.cam.zero_stock_bottom", "-z", ""),
    ("ui.cam.zero_stock_left", "-x", ""),
    ("ui.cam.zero_stock_right", "+x", ""),
    ("ui.cam.zero_stock_front", "-y", ""),
    ("ui.cam.zero_stock_back", "+y", ""),
    ("ui.cam.zero_stock_mid_x", "-x", "+x"),
    ("ui.cam.zero_stock_mid_y", "-y", "+y"),
    ("ui.cam.zero_stock_mid_z", "-z", "+z"),
];

fn stock_pick(place: usize) -> Value {
    let (_, a, b) = STOCK_PLACES[place.min(STOCK_PLACES.len() - 1)];
    if b.is_empty() {
        json!({"on": "stock", "geometry": {"kind": "face", "name": a}})
    } else {
        json!({"on": "stock", "geometry": {"kind": "mid_faces", "a": a, "b": b}})
    }
}

pub(crate) fn datum_pick(fixture: &str, datum: &str) -> Value {
    json!({"on": "datum", "fixture": fixture, "datum": datum})
}

/// One zero pick in words: what was picked, on what.
pub fn zero_pick_words(pick: &Value, fixtures: &[ZeroFixture]) -> String {
    let text = |v: &Value| v.as_str().unwrap_or_default().to_string();
    if let Some(words) = reference_words(pick) {
        return words;
    }
    let on = text(&pick["on"]);
    if on == "datum" {
        let (id, datum) = (text(&pick["fixture"]), text(&pick["datum"]));
        let fixture = fixtures.iter().find(|f| f.id == id);
        let name = fixture.and_then(|f| f.datums.iter().find(|d| d.0 == datum)).map_or(datum, |d| d.1.clone());
        return tr!("ui.cam.zero_what_datum", fixture = &fixture.map_or(id, |f| f.name.clone()), datum = &name).to_string();
    }
    if on == "stock"
        && let Some((key, ..)) = STOCK_PLACES.iter().find(|(_, a, b)| {
            let g = &pick["geometry"];
            if b.is_empty() { g["kind"] == "face" && g["name"] == *a } else { g["kind"] == "mid_faces" && g["a"] == *a && g["b"] == *b }
        })
    {
        return solidcraft_ui_text::tr_by_id(key).to_string();
    }
    let body = match on.as_str() {
        "stock" => tr!("ui.cam.origin_word_stock").to_string(),
        "part" | "design_fixture" => text(&pick["body"]),
        // What the person knows it by, not the name of a body in its model.
        "fixture" => fixtures.iter().find(|f| pick["fixture"] == f.id.as_str()).map_or_else(|| text(&pick["fixture"]), |f| f.name.clone()),
        _ => return tr!("ui.cam.zero_what_unknown").to_string(),
    };
    match pick["geometry"]["kind"].as_str() {
        Some("face") => tr!("ui.cam.zero_what_face", body = &body).to_string(),
        Some("mid_faces") => tr!("ui.cam.zero_what_mid", body = &body).to_string(),
        Some("edge") => tr!("ui.cam.zero_what_edge", body = &body).to_string(),
        Some("axis") => tr!("ui.cam.zero_what_axis", body = &body).to_string(),
        Some("point") => tr!("ui.cam.zero_what_point", body = &body).to_string(),
        _ => tr!("ui.cam.zero_what_unknown").to_string(),
    }
}

/// What a new setup starts with: top of stock, front-left corner, until George picks the default.
pub const NEW_ORIGIN: Origin = Origin::Stock([0, 0, 2]);

/// What the next click in the view sets (George, 2026-12-07: "It should just let me select a
/// face"). The dropdowns stay as the fallback.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PickFor {
    /// A flat face's outward normal, or a straight edge, becomes the tool axis.
    #[default]
    ToolAxis,
    /// A flat face's normal or a straight edge, laid square to the tool axis, becomes X.
    X,
    /// A corner (an edge clicked near its end), a round edge's centre, or a flat face's height.
    Origin,
    /// A body clicked anywhere is added to the part to machine, or taken out when it is in
    /// (George, 2026-12-07: picked for him, but his to change). Stays armed for the next body.
    Part,
    /// A flat face, a straight edge, the wall of a bore or a corner joins the zero picks, or
    /// leaves them when it is in already. Stays armed for the next one.
    Zero,
    /// A spot for the ticked axes of an axis-by-axis zero: an edge clicked near its end gives
    /// that corner, a round edge its center, a face the spot clicked.
    Spot,
    /// A body or component clicked in the view or the Browser joins the stock, or is taken out
    /// when it is in (George, 2026-12-22). Stays armed for the next one.
    Stock,
}

/// The form's model, orientation and origin choices.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Placement {
    /// Every body of the design, and the ones ticked as the part.
    pub bodies: Vec<String>,
    pub part: Vec<String>,
    /// What the design is called, for the one body of a design with no other: a body out of a STEP
    /// file is often named for the last feature cut in it (2026-12-24).
    pub called: Option<String>,
    /// What the part bodies were when the form opened, so an edit sends them only when changed.
    pub part_was: Option<Vec<String>>,
    /// The tool axis and X directions (indices into [`DIRECTIONS`]); `None` keeps a setup's own
    /// axes when they are not one of the six.
    pub z: Option<usize>,
    pub x: Option<usize>,
    /// The axes the form opened with, so an edit sends them only when changed.
    pub axes_were: Option<(Option<usize>, Option<usize>)>,
    /// A picked tool axis or X that is not one of the six directions (design coordinates); it
    /// stands in for `z` / `x` while they are `None`.
    pub z_free: Option<[f64; 3]>,
    pub x_free: Option<[f64; 3]>,
    pub origin: Origin,
    /// What the next click in the view sets; `None` leaves clicks alone.
    pub pick: Option<PickFor>,
    /// The design bodies that are fixtures and the body that is the stock, as the form has them
    /// now (the window keeps them in step): a zero pick on one says which it is on.
    pub fixture_bodies: Vec<String>,
    pub stock_body: Option<String>,
    /// The picks the setup's zero was made from when the form opened, if any.
    pub zero_was: Option<Vec<Value>>,
    /// The place the "From the stock" row offers (an index into the stock's places).
    pub stock_place: usize,
    /// The setups before this one in the program, by id, with the words the form names each by
    /// ("OP 50"): an axis can take the same spot as one's zero.
    pub earlier: Vec<(String, String)>,
    /// The axes the next clicked spot sets, when zero is set axis by axis (X and Y at first).
    pub spot_axes: [bool; 3],
    /// The stock is carried over from an earlier setup, so it has no box whose sides zero can
    /// take: axis by axis starts on the part's.
    pub no_stock_box: bool,
    /// How far zero is from where the rows put it along X, Y and Z, as typed (George's vise jobs:
    /// zero a set distance off the bed); blank is none.
    pub away: [String; 3],
    /// The distances the setup's zero was saved with, as the boxes show them.
    pub away_was: [String; 3],
    /// The setup's fixtures with places for zero, the one holding the stock first, and for each
    /// setup axis their places square to it (the window keeps both in step).
    pub fixtures: Vec<ZeroFixture>,
    pub square: [Vec<Value>; 3],
    /// For a zero left as it is: the side of the part (or else the stock) it is on along each axis,
    /// when on one.
    pub sides_now: [Option<solidcraft_engine::cmd::manufacture_zero_click::SideOn>; 3],
    /// Why the last click in the view on a fixture set nothing.
    pub missed: Option<String>,
}

/// The distance boxes of a zero right on its places.
fn no_distance() -> [String; 3] {
    ["0".into(), "0".into(), "0".into()]
}

/// The place id of a vise's bed, the floor its jaws stand on.
const BED: &str = "vise:bed";

impl Placement {
    /// A new setup: the visible bodies, the design's axes, zero at [`NEW_ORIGIN`].
    pub fn new(bodies: Vec<String>, visible: impl Fn(&str) -> bool) -> Self {
        let part = bodies.iter().filter(|b| visible(b)).cloned().collect();
        let (z, x) = (Some(PLUS_Z), Some(PLUS_X));
        // A new setup takes its tool axis from the first face clicked.
        Self {
            bodies,
            part,
            part_was: None,
            z,
            x,
            axes_were: None,
            z_free: None,
            x_free: None,
            origin: NEW_ORIGIN,
            pick: Some(PickFor::ToolAxis),
            spot_axes: [true, true, false],
            away: no_distance(),
            ..Self::default()
        }
    }

    /// An existing setup, as the program has it.
    pub fn edit(bodies: Vec<String>, setup: &Value) -> Self {
        let part: Vec<String> = setup["part_bodies"].as_array().into_iter().flatten().filter_map(|b| b.as_str().map(str::to_owned)).collect();
        let z = direction(&setup["wcs"]["z_axis"]);
        let x = direction(&setup["wcs"]["x_axis"]);
        Self {
            bodies,
            part: part.clone(),
            part_was: Some(part),
            z,
            x,
            axes_were: Some((z, x)),
            z_free: None,
            x_free: None,
            origin: Origin::AsSet,
            pick: None,
            zero_was: setup["zero_from"].as_array().cloned(),
            spot_axes: [true, true, false],
            away: no_distance(),
            ..Self::default()
        }
    }

    /// What the form calls a body of the design.
    pub fn body_words<'a>(&'a self, body: &'a str) -> &'a str {
        self.called.as_deref().filter(|_| self.bodies.len() == 1).unwrap_or(body)
    }

    fn names(&self) -> Names<'_> {
        Names { earlier: &self.earlier, fixtures: &self.fixtures }
    }

    /// How far zero is from where its rows put it, mm; none for a zero not set by rows.
    ///
    /// # Errors
    /// A distance that can't be read, in words.
    pub fn away_mm(&self, doc: &Document) -> Result<[f64; 3], String> {
        let mut by = [0.0; 3];
        if !matches!(self.origin, Origin::Stock(_) | Origin::Model(_) | Origin::Axes(_)) {
            return Ok(by);
        }
        for (i, text) in self.away.iter().enumerate().filter(|(_, t)| !t.trim().is_empty()) {
            by[i] = crate::length_input::eval(doc, text, Kind::Length)
                .map_err(|_| tr!("ui.cam.zero_away_unread", axis = &AXIS_NAMES[i].to_uppercase()).to_string())?;
        }
        Ok(by)
    }

    /// The rows zero is set by, axis by axis, without moving it: a side it is on stays, and an
    /// axis whose place can't be told waits for a click.
    fn rows_now(&self) -> [AxisFrom; 3] {
        let told = |part: bool, sides: [Option<usize>; 3]| sides.map(|s| s.map_or(AxisFrom::Spot(None), |side| AxisFrom::Side { part, side }));
        match &self.origin {
            Origin::Axes(rows) => rows.clone(),
            Origin::Model(s) => told(true, s.map(Some)),
            Origin::Stock(s) => told(self.no_stock_box, s.map(Some)),
            Origin::AsSet => match self.zero_was.as_deref() {
                Some(was) => axes_rows(was).map_or_else(|| told(false, [None; 3]), |(rows, _)| rows),
                None => self.sides_now.map(|s| s.map_or(AxisFrom::Spot(None), |(part, side)| AxisFrom::Side { part, side })),
            },
            Origin::Picked(_) | Origin::Design | Origin::Picks(_) => told(false, [None; 3]),
        }
    }

    /// The distances the setup was saved with; none for a zero that had none.
    fn saved_away(&self) -> [String; 3] {
        if self.away_was.iter().any(String::is_empty) { no_distance() } else { self.away_was.clone() }
    }

    /// The first vise's bed as a zero pick: the one holding the stock when there are several.
    fn bed(&self) -> Option<Value> {
        self.fixtures.iter().find(|x| x.datums.iter().any(|d| d.0 == BED)).map(|x| datum_pick(&x.id, BED))
    }

    /// Whether Z is on `pick`.
    fn z_is_on(&self, pick: &Value) -> bool {
        match &self.origin {
            Origin::Axes(rows) => matches!(&rows[2], AxisFrom::Spot(Some(p)) if p == pick),
            Origin::Picks(picks) => picks.contains(pick),
            _ => false,
        }
    }

    /// Put setup axis `axis` on a fixture's place; the other two stay where they are.
    fn set_axis(&mut self, axis: usize, pick: Value) {
        self.set_axes(&[axis], &pick);
    }

    /// [`Self::set_axis`] for every one of `axes`: a hole on a riser sets X and Y.
    fn set_axes(&mut self, axes: &[usize], pick: &Value) {
        let mut rows = self.rows_now();
        if matches!(self.origin, Origin::AsSet) {
            self.away = self.saved_away();
        }
        for axis in axes {
            if let (Some(row), Some(away)) = (rows.get_mut(*axis), self.away.get_mut(*axis)) {
                (*row, *away) = (AxisFrom::Spot(Some(pick.clone())), "0".into());
            }
        }
        self.origin = Origin::Axes(rows);
        // An axis whose place could not be told is what the next click is for.
        if let Origin::Axes(rows) = &self.origin {
            let open = [0, 1, 2].map(|i| rows[i] == AxisFrom::Spot(None));
            if open.contains(&true) {
                (self.spot_axes, self.pick) = (open, Some(PickFor::Spot));
            }
        }
    }

    /// Whether the click in the view that is waited for can be one on a fixture's place.
    pub fn takes_fixture(&self) -> bool {
        matches!(self.pick, Some(PickFor::Spot | PickFor::Zero | PickFor::Origin))
    }

    /// Take a click on a fixture: `pick` is the place clicked, `None` for a face that is none of
    /// `fixture`'s, which is then said with the places it has. `sets`: the setup axes a face or hole
    /// that is no named place can set.
    pub fn take_fixture(&mut self, fixture: &str, pick: Option<Value>, sets: &[usize]) {
        self.missed = None;
        let of = self.fixtures.iter().find(|x| x.id == fixture);
        let name = of.map_or_else(|| fixture.to_string(), |x| x.name.clone());
        let Some(pick) = pick else {
            // Those that can set an axis, one that lies on another left out.
            let can = |d: &&(String, String, bool)| self.square.iter().flatten().any(|p| *p == datum_pick(fixture, &d.0));
            let has = of.map(|x| x.datums.iter().filter(can).map(|d| d.1.as_str()).collect::<Vec<_>>().join(", ")).unwrap_or_default();
            self.missed = Some(if of.is_none_or(|x| x.datums.is_empty()) {
                tr!("ui.cam.zero_fixture_no_places", fixture = &name).to_string()
            } else if has.is_empty() {
                tr!("ui.cam.zero_fixture_not_square", fixture = &name).to_string()
            } else {
                tr!("ui.cam.zero_fixture_not_there", fixture = &name, places = &has).to_string()
            });
            return;
        };
        if self.pick == Some(PickFor::Zero) {
            self.missed = self.toggle_zero_pick(pick).err();
            return;
        }
        // A flat place sets the one axis it is square to, whichever are ticked; a hole its two.
        let axes = self.square.iter().position(|at| at.contains(&pick)).map_or_else(|| sets.to_vec(), |axis| vec![axis]);
        if axes.is_empty() {
            self.missed = Some(tr!("ui.cam.zero_fixture_not_square", fixture = &name).to_string());
            return;
        }
        if self.pick == Some(PickFor::Origin) {
            self.pick = None;
        }
        self.set_axes(&axes, &pick);
    }

    /// The command fields these choices set: `part_bodies`, and `wcs`'s axes and `origin_at`.
    pub fn params(&self, doc: &Document, wcs: &mut Map<String, Value>, p: &mut Map<String, Value>) -> Result<(), String> {
        if self.part.is_empty() {
            return Err(tr!("ui.cam.no_part_bodies").to_string());
        }
        if self.part_was.as_ref().is_none_or(|was| *was != self.part) {
            p.insert("part_bodies".into(), json!(self.part));
        }
        let picked = self.z_free.is_some() || self.x_free.is_some();
        if (picked || self.axes_were.is_none_or(|was| was != (self.z, self.x)))
            && let (Some(z), Some(x)) = (self.z_dir(), self.x_dir())
        {
            wcs.insert("z_axis".into(), json!(z));
            wcs.insert("x_axis".into(), json!(x));
        }
        let sides = |s: &[usize; 3]| s.map(|i| ["min", "mid", "max"][i.min(2)]);
        let away = self.away_mm(doc)?;
        let at = match &self.origin {
            Origin::AsSet => None,
            Origin::Stock(_) | Origin::Model(_) if away != [0.0; 3] => Some(json!({"at": "picks", "picks": axes_picks(&self.rows_now(), away)?})),
            Origin::Stock(s) => Some(json!({"at": "stock", "x": sides(s)[0], "y": sides(s)[1], "z": sides(s)[2]})),
            Origin::Model(s) => Some(json!({"at": "model", "x": sides(s)[0], "y": sides(s)[1], "z": sides(s)[2]})),
            Origin::Picked(Some((geometry, near))) => Some(json!({"at": "point", "geometry": geometry, "near": near})),
            Origin::Picked(None) => return Err(tr!("ui.cam.origin_pick_first").to_string()),
            Origin::Design => Some(json!({"at": "design"})),
            Origin::Picks(picks) if picks.is_empty() => return Err(tr!("ui.cam.zero_picks_none").to_string()),
            Origin::Picks(picks) => Some(json!({"at": "picks", "picks": picks})),
            Origin::Axes(rows) => Some(json!({"at": "picks", "picks": axes_picks(rows, away)?})),
        };
        if let Some(at) = at {
            wcs.insert("origin_at".into(), at);
        }
        Ok(())
    }
}

impl Placement {
    /// [`Placement::toggle_part`] for a component's bodies: all of them join, or all are taken
    /// out when every one is in.
    pub fn toggle_parts(&mut self, bodies: &[String]) {
        let all_in = bodies.iter().all(|b| self.part.contains(b));
        for b in bodies {
            if self.part.contains(b) == all_in {
                self.toggle_part(b);
            }
        }
    }

    /// Ticks `body` as part of the part to machine, or unticks it when it is; the list keeps the
    /// design's body order.
    pub fn toggle_part(&mut self, body: &str) {
        if self.part.iter().any(|b| b == body) {
            self.part.retain(|b| b != body);
        } else if self.bodies.iter().any(|b| b == body) {
            self.part.push(body.to_owned());
            let bodies = &self.bodies;
            self.part.sort_by_key(|b| bodies.iter().position(|x| x == b));
        }
    }

    /// The tool axis as a direction, when known.
    /// Add `pick` to the zero picks, or take it out when it is in: the list is the origin from
    /// then on.
    pub fn toggle_zero_pick(&mut self, pick: Value) -> Result<(), String> {
        if !matches!(self.origin, Origin::Picks(_)) {
            self.origin = Origin::Picks(Vec::new());
        }
        let Origin::Picks(picks) = &mut self.origin else { return Ok(()) };
        if let Some(i) = picks.iter().position(|p| *p == pick) {
            picks.remove(i);
        } else if picks.len() >= MAX_ZERO_PICKS {
            return Err(tr!("ui.cam.zero_picks_full", most = &MAX_ZERO_PICKS.to_string()).to_string());
        } else {
            picks.push(pick);
        }
        Ok(())
    }

    /// Put a clicked spot on the ticked axes, replacing what they had (Verify Vera on #630).
    pub fn set_spot(&mut self, pick: Value) -> Result<(), String> {
        if !self.spot_axes.iter().any(|t| *t) {
            return Err(tr!("ui.cam.spot_no_axes").to_string());
        }
        if !matches!(self.origin, Origin::Axes(_)) {
            self.origin = Origin::Axes(new_axes(&self.origin, self.no_stock_box));
        }
        if let Origin::Axes(rows) = &mut self.origin {
            for (row, on) in rows.iter_mut().zip(self.spot_axes) {
                if on {
                    *row = AxisFrom::Spot(Some(pick.clone()));
                }
            }
        }
        Ok(())
    }

    /// The zero picks the origin sends, when it is set from picks.
    pub fn zero_picks(&self, doc: &Document) -> Option<Vec<Value>> {
        let away = self.away_mm(doc).ok()?;
        match &self.origin {
            Origin::Picks(p) => Some(p.clone()),
            Origin::Stock(_) | Origin::Model(_) if away != [0.0; 3] => axes_picks(&self.rows_now(), away).ok(),
            Origin::Axes(rows) => axes_picks(rows, away).ok(),
            _ => None,
        }
    }

    pub fn z_dir(&self) -> Option<[f64; 3]> {
        self.z_free.or(self.z.map(|z| DIRECTIONS[z].1))
    }

    /// X as a direction, when known.
    pub fn x_dir(&self) -> Option<[f64; 3]> {
        self.x_free.or(self.x.map(|x| DIRECTIONS[x].1))
    }

    fn set_z(&mut self, d: [f64; 3]) {
        self.z = index_of(d);
        self.z_free = if self.z.is_some() { None } else { Some(d) };
    }

    fn set_x(&mut self, d: [f64; 3]) {
        self.x = index_of(d);
        self.x_free = if self.x.is_some() { None } else { Some(d) };
    }

    /// Turn the tool axis round; X stays square to it.
    pub fn flip_z(&mut self) {
        if let Some(z) = self.z_dir() {
            self.set_z(z.map(|c| -c));
        }
    }

    /// Turn X round.
    pub fn flip_x(&mut self) {
        if let Some(x) = self.x_dir() {
            self.set_x(x.map(|c| -c));
        }
    }

    /// A zero pick of `geometry` on design body `body`: on the stock, a fixture or the part, as
    /// the form has the body now.
    fn on_body(&self, body: &str, geometry: &solidcraft_engine::doc::manufacture::model::ZeroGeometry) -> Result<Value, String> {
        let geometry = serde_json::to_value(geometry).map_err(|e| e.to_string())?;
        Ok(if self.stock_body.as_deref() == Some(body) {
            json!({"on": "stock", "geometry": geometry})
        } else if self.fixture_bodies.iter().any(|b| b == body) {
            json!({"on": "design_fixture", "body": body, "geometry": geometry})
        } else {
            json!({"on": "part", "body": body, "geometry": geometry})
        })
    }

    /// The zero pick a click on the part gives when it is on a corner or, for the plain origin
    /// click, the wall of a bore or boss along the tool axis (George, 2026-12-22); `None` leaves
    /// the click to the face and edge rules.
    fn point_pick(&self, st: &solidcraft_engine::doc::ModelState, item: &Sel, want: PickFor) -> Result<Option<Value>, String> {
        use solidcraft_engine::cmd::manufacture_zero;
        if let Sel::Vertex { body, point } = item
            && !body.is_empty()
        {
            return self.on_body(body, &manufacture_zero::corner(st, body, [point.x, point.y, point.z])?).map(Some);
        }
        if let (PickFor::Origin, Sel::Face { body, index, .. }) = (want, item)
            && let Some((geometry, rule)) = manufacture_zero::wall_axis(st, body, *index)
        {
            let axes = self.axes().ok_or_else(|| tr!("ui.cam.pick_tool_axis_first").to_string())?;
            manufacture_zero::origin_axes(&rule, &axes)?;
            return self.on_body(body, &geometry).map(Some);
        }
        Ok(None)
    }

    /// The setup's X, Y and Z as directions, once the tool axis is known.
    pub(crate) fn axes(&self) -> Option<[[f64; 3]; 3]> {
        let z = self.z_dir()?;
        let x = solidcraft_engine::cmd::manufacture_pick::x_for(z, self.x_dir())?;
        Some([x, [z[1] * x[2] - z[2] * x[1], z[2] * x[0] - z[0] * x[2], z[0] * x[1] - z[1] * x[0]], z])
    }

    /// The directions of the ticked axes; empty while the tool axis is not known.
    fn ticked_axes(&self) -> Vec<[f64; 3]> {
        self.axes().map(|axes| axes.into_iter().zip(self.spot_axes).filter(|(_, on)| *on).map(|(a, _)| a).collect()).unwrap_or_default()
    }

    /// Put a [`Placement::point_pick`] where `want` says: on the list, on the ticked axes, or,
    /// for the plain origin click, on all three axes for a point and on X and Y for a hole's
    /// center, whose Z stays as the axis rows have it.
    fn take_point(&mut self, want: PickFor, pick: Value) -> Result<(), String> {
        match want {
            PickFor::Zero => self.toggle_zero_pick(pick),
            PickFor::Origin => {
                let sets = [true, true, pick["geometry"]["kind"] != "axis"];
                self.set_origin_axes(sets, pick)
            }
            _ => self.set_spot(pick),
        }
    }

    /// A click on an upright bore's wall with Z ticked beside X or Y: its center on those, and Z
    /// stays as it was, as a click on the bore's rim does (2026-12-24: it gave the
    /// spot clicked). `false` when `item` is no such wall.
    fn take_bore(&mut self, st: &solidcraft_engine::doc::ModelState, item: &Sel) -> Result<bool, String> {
        use solidcraft_engine::cmd::manufacture_zero;
        let ([x, y, true], Some(axes), Sel::Face { body, index, .. }) = (self.spot_axes, self.axes(), item) else { return Ok(false) };
        let Some((geometry, rule)) = manufacture_zero::wall_axis(st, body, *index) else { return Ok(false) };
        let flat: Vec<_> = [(x, axes[0]), (y, axes[1])].into_iter().filter(|(on, _)| *on).map(|(_, a)| a).collect();
        if flat.is_empty() || manufacture_zero::sets_axes(&rule, &flat).is_err() {
            return Ok(false);
        }
        let pick = self.on_body(body, &geometry)?;
        self.spot_axes = [x, y, false];
        let set = self.set_spot(pick);
        self.spot_axes = [x, y, true];
        set.map(|()| true)
    }

    /// Put `pick` on the axes `sets` for the plain origin click, which is then done; the ticks
    /// stay as they were.
    fn set_origin_axes(&mut self, sets: [bool; 3], pick: Value) -> Result<(), String> {
        let ticked = std::mem::replace(&mut self.spot_axes, sets);
        let set = self.set_spot(pick);
        self.spot_axes = ticked;
        self.pick = None;
        set
    }

    /// [`Placement::take_click`], and the design's own reference geometry too: a construction
    /// point, axis or plane, a sketch point or circle. One that can not set the axes it is
    /// clicked for says so and leaves the origin as it was (Verify Vera on #685).
    pub fn take_pick(&mut self, s: &solidcraft_engine::Session, item: &Sel) -> Result<(), String> {
        use solidcraft_engine::cmd::manufacture_zero;
        self.missed = None;
        let st = s.world_state().map_err(|e| e.to_string())?;
        let Some(want @ (PickFor::Spot | PickFor::Zero | PickFor::Origin)) = self.pick else { return self.take_click(&st, item) };
        let Some(pick) = manufacture_zero::reference(&st, item).transpose()? else { return self.take_click(&st, item) };
        let rule = manufacture_zero::click_rule(s, &pick)?;
        let value = serde_json::to_value(&pick).map_err(|e| e.to_string())?;
        match want {
            PickFor::Zero => self.toggle_zero_pick(value),
            PickFor::Origin => {
                let axes = self.axes().ok_or_else(|| tr!("ui.cam.pick_tool_axis_first").to_string())?;
                self.set_origin_axes(manufacture_zero::origin_axes(&rule, &axes)?, value)
            }
            _ => {
                manufacture_zero::sets_axes(&rule, &self.ticked_axes())?;
                self.set_spot(value)
            }
        }
    }

    /// Take one click in the view for what [`Placement::pick`] is waiting for, then wait for the
    /// next thing in George's order (tool axis, X, zero). The engine reads every direction and
    /// point from exact geometry.
    pub fn take_click(&mut self, st: &solidcraft_engine::doc::ModelState, item: &Sel) -> Result<(), String> {
        use solidcraft_engine::cmd::manufacture_pick::{Clicked, direction, x_for, x_square_to};
        let Some(want) = self.pick else { return Ok(()) };
        // Bodies are taken by the form, which can read a component's.
        if matches!(want, PickFor::Part | PickFor::Stock) {
            return Ok(());
        }
        if matches!(want, PickFor::Spot | PickFor::Zero | PickFor::Origin)
            && let Some(pick) = self.point_pick(st, item, want)?
        {
            return self.take_point(want, pick);
        }
        if want == PickFor::Spot && self.take_bore(st, item)? {
            return Ok(());
        }
        let clicked = match item {
            Sel::Face { body, index, .. } => Clicked::Face { body, index: *index },
            Sel::Edge { body, index, point } => Clicked::Edge { body, index: *index, near: [point.x, point.y, point.z] },
            _ => return Err(tr!("ui.cam.pick_face_or_edge").to_string()),
        };
        match want {
            PickFor::Spot => {
                let at = match item {
                    Sel::Face { point, .. } | Sel::Edge { point, .. } => [point.x, point.y, point.z],
                    _ => [f64::NAN; 3],
                };
                let (body, geometry) = solidcraft_engine::cmd::manufacture_zero::spot(st, clicked, at, &self.ticked_axes())?;
                let pick = self.on_body(&body, &geometry)?;
                self.set_spot(pick)?;
            }
            PickFor::Zero => {
                let (body, geometry) = solidcraft_engine::cmd::manufacture_zero::clicked(st, clicked)?;
                let pick = self.on_body(&body, &geometry)?;
                self.toggle_zero_pick(pick)?;
            }
            PickFor::ToolAxis => {
                let z = direction(st, clicked)?;
                self.set_z(z);
                if self.x_dir().and_then(|x| x_square_to(z, x)).is_none_or(|x| Some(x) != self.x_dir()) {
                    let x = x_for(z, self.x_dir()).ok_or_else(|| tr!("ui.cam.pick_no_x").to_string())?;
                    self.set_x(x);
                }
                self.pick = Some(PickFor::X);
            }
            PickFor::X => {
                let z = self.z_dir().ok_or_else(|| tr!("ui.cam.pick_tool_axis_first").to_string())?;
                let x = x_square_to(z, direction(st, clicked)?).ok_or_else(|| tr!("ui.cam.pick_x_along_z").to_string())?;
                self.set_x(x);
                self.pick = Some(PickFor::Origin);
            }
            PickFor::Part | PickFor::Stock => {}
            PickFor::Origin => {
                let (body, name) = match item {
                    Sel::Face { body, index, .. } => {
                        (body, solidcraft_engine::doc::naming::face_names(st.body(body).ok_or("no body")?).get(*index).cloned())
                    }
                    Sel::Edge { body, index, .. } => {
                        (body, solidcraft_engine::doc::naming::edge_names(st.body(body).ok_or("no body")?).get(*index).cloned())
                    }
                    _ => return Ok(()),
                };
                let name = name.ok_or_else(|| tr!("ui.cam.pick_face_or_edge").to_string())?;
                // A face takes zero's height only when flat and square to the tool axis: said at
                // the click, not at Save (Bench Ben).
                if let (Sel::Face { body, index, .. }, Some(z)) = (item, self.z_dir()) {
                    solidcraft_engine::cmd::manufacture_pick::zero_face(st, body, *index, z)?;
                }
                let at = match item {
                    Sel::Face { point, .. } | Sel::Edge { point, .. } => [point.x, point.y, point.z],
                    _ => [0.0; 3],
                };
                self.origin = Origin::Picked(Some((crate::manufacture_operation_form::format_geometry_ref(body, &name), at)));
                self.pick = None;
            }
        }
        Ok(())
    }
}

/// Which of [`DIRECTIONS`] direction `d` is, if any.
fn index_of(d: [f64; 3]) -> Option<usize> {
    DIRECTIONS.iter().position(|(_, e)| d.iter().zip(e).all(|(p, q)| (p - q).abs() < 1e-9))
}

/// Which of [`DIRECTIONS`] a stored axis is, if any.
fn direction(v: &Value) -> Option<usize> {
    let a: Vec<f64> = v.as_array()?.iter().filter_map(Value::as_f64).collect();
    DIRECTIONS.iter().position(|(_, d)| a.len() == 3 && a.iter().zip(d).all(|(p, q)| (p - q).abs() < 1e-9))
}

/// The X directions square to tool axis `z`.
pub fn x_choices(z: usize) -> Vec<usize> {
    (0..DIRECTIONS.len()).filter(|i| i / 2 != z / 2).collect()
}

/// The Part section: the bodies picked for the setup (a new setup starts with every
/// body showing), one tick each, and Click in view to add or take out a body by clicking it.
pub fn show_model(ui: &mut egui::Ui, f: &mut Placement) {
    let bodies = f.bodies.clone();
    for body in &bodies {
        let mut on = f.part.contains(body);
        ui.push_id(("cam_setup_part", body.as_str()), |ui| {
            if ui_kit::checkbox(ui, f.body_words(body), &mut on).on_hover_text(tr!("ui.cam.part_note")).changed() {
                f.toggle_part(body);
            }
        });
    }
    pick_row(ui, f, PickFor::Part);
}

/// The Orientation section: the tool axis, then X among the directions square to it.
pub fn show_orientation(ui: &mut egui::Ui, f: &mut Placement) {
    page::pair(ui, f, z_row, x_row);
    pick_note(ui, f, &[PickFor::ToolAxis, PickFor::X]);
}

/// The words of a direction that is not one of the six: as the setup has it, or as picked.
fn custom_words(f: &Placement) -> &'static str {
    if f.z_free.is_some() || f.x_free.is_some() { tr!("ui.cam.as_picked") } else { tr!("ui.cam.as_set") }
}

fn z_row(ui: &mut egui::Ui, f: &mut Placement) {
    let mut options: Vec<&str> = DIRECTIONS.iter().map(|(key, _)| solidcraft_ui_text::tr_by_id(key)).collect();
    // A setup whose axes are not one of the six shows "As set" first until one is picked.
    let custom = f.z.is_none() || f.x.is_none();
    if custom {
        options.insert(0, custom_words(f));
    }
    let mut at = f.z.map_or(0, |z| z + usize::from(custom));
    ui_kit::row(ui, tr!("ui.cam.tool_axis"), |ui| {
        with_pick(ui, f, PickFor::ToolAxis, "cam:pick-tool-axis", |ui, f| {
            if ui_kit::dropdown(ui, "cam_setup_z", &mut at, &options).changed()
                && let Some(z) = at.checked_sub(usize::from(custom))
            {
                f.z = Some(z);
                f.z_free = None;
                if f.x.is_none_or(|x| !x_choices(z).contains(&x)) {
                    f.x = x_choices(z).first().copied();
                    f.x_free = None;
                }
            }
        });
    });
}

fn x_row(ui: &mut egui::Ui, f: &mut Placement) {
    // With the tool axis picked off the model there is no list to choose X from, only a click.
    let xs = f.z.map(x_choices).unwrap_or_default();
    // An X that is not one of the four square to Z shows "As set" until one is picked (Bench Ben).
    let custom = f.x.is_none_or(|x| !xs.contains(&x));
    let mut options: Vec<&str> = xs.iter().filter_map(|i| DIRECTIONS.get(*i)).map(|(key, _)| solidcraft_ui_text::tr_by_id(key)).collect();
    if custom {
        options.insert(0, custom_words(f));
    }
    let mut at = f.x.and_then(|x| xs.iter().position(|i| *i == x)).map_or(0, |i| i + usize::from(custom));
    ui_kit::row(ui, tr!("ui.cam.x_axis"), |ui| {
        with_pick(ui, f, PickFor::X, "cam:pick-x", |ui, f| {
            if ui_kit::dropdown(ui, "cam_setup_x", &mut at, &options).changed()
                && let Some(i) = at.checked_sub(usize::from(custom))
            {
                f.x = xs.get(i).copied();
                f.x_free = None;
            }
        });
    });
}

/// What a click in the view would set, and the words of its button.
fn pick_words(what: PickFor) -> (&'static str, &'static str) {
    match what {
        PickFor::ToolAxis => (tr!("ui.cam.pick_tool_axis"), tr!("ui.cam.pick_tool_axis_tip")),
        PickFor::X => (tr!("ui.cam.pick_x"), tr!("ui.cam.pick_x_tip")),
        PickFor::Origin => (tr!("ui.cam.pick_origin"), tr!("ui.cam.pick_origin_tip")),
        PickFor::Part => (tr!("ui.cam.pick_part"), tr!("ui.cam.pick_part_tip")),
        PickFor::Zero => (tr!("ui.cam.pick_zero"), tr!("ui.cam.pick_zero_tip")),
        PickFor::Spot => (tr!("ui.cam.pick_spot"), tr!("ui.cam.pick_spot_tip")),
        PickFor::Stock => (tr!("ui.cam.pick_stock"), tr!("ui.cam.pick_stock_tip")),
    }
}

/// A row's control with the button that waits for a click in the view at its end, and one that
/// turns the direction round when it has one.
fn with_pick<R>(ui: &mut egui::Ui, f: &mut Placement, what: PickFor, target: &str, add: impl FnOnce(&mut egui::Ui, &mut Placement) -> R) -> R {
    let armed = f.pick == Some(what);
    let flip = match what {
        PickFor::ToolAxis => f.z_dir().is_some(),
        PickFor::X => f.x_dir().is_some(),
        _ => false,
    };
    let turn = format!("{target}:flip");
    let mut ends = vec![page::End { icon: "select", help: pick_words(what).1, on: armed, target }];
    if flip {
        ends.push(page::End { icon: "reverse_normal", help: tr!("ui.cam.flip_tip"), on: false, target: &turn });
    }
    let (out, pressed) = page::with_ends(ui, &ends, |ui| add(ui, f));
    match pressed {
        Some(0) => f.pick = if armed { None } else { Some(what) },
        Some(_) if what == PickFor::ToolAxis => f.flip_z(),
        Some(_) => f.flip_x(),
        None => {}
    }
    out
}

/// What the armed pick waits for, under the row its button is in.
fn pick_note(ui: &mut egui::Ui, f: &Placement, of: &[PickFor]) {
    if let Some(what) = f.pick.filter(|p| of.contains(p)) {
        ui_kit::text(ui, pick_words(what).0, ui_kit::Text::Note("cam_setup_pick_note"));
    }
}

/// "Click in view" (armed: the next click sets this) and, for an axis, "Flip".
pub(crate) fn pick_row(ui: &mut egui::Ui, f: &mut Placement, what: PickFor) {
    let (note, tip) = pick_words(what);
    let armed = f.pick == Some(what);
    ui.horizontal(|ui| {
        // Armed (waiting for the click) shows as the strong button.
        if ui_kit::icon_label_action(ui, tr!("ui.cam.click_in_view"), Some("select"), true, armed).backing_on_hover_text(tip).clicked() {
            f.pick = if armed { None } else { Some(what) };
        }
        let flip = match what {
            PickFor::ToolAxis => f.z_dir().is_some(),
            PickFor::X => f.x_dir().is_some(),
            PickFor::Origin | PickFor::Part | PickFor::Zero | PickFor::Spot | PickFor::Stock => false,
        };
        if flip
            && ui_kit::icon_label_button(ui, tr!("ui.cam.flip"), "reverse_normal", true, false)
                .backing_on_hover_text(tr!("ui.cam.flip_tip"))
                .clicked()
        {
            if what == PickFor::ToolAxis { f.flip_z() } else { f.flip_x() }
        }
    });
    if armed {
        ui_kit::text(ui, note, ui_kit::Text::Note("cam_setup_pick_note"));
    }
}

/// The kinds of zero besides the stock's and the part's places, as the Other list has them.
const OTHER_ZEROS: [&str; 5] = ["ui.cam.as_set", "ui.cam.origin_picked", "ui.cam.origin_picks", "ui.cam.origin_axes", "ui.cam.origin_design"];

/// The parts of the choice over the picture: on the stock, the part or the fixture, or another way.
const ON_STOCK: usize = 0;
const ON_PART: usize = 1;
const ON_FIXTURE: usize = 2;
const OTHER: usize = 3;

/// Whether zero is picked on the fixture's own places and nothing else.
fn on_fixture(f: &Placement) -> bool {
    matches!(&f.origin, Origin::Picks(p) if !p.is_empty() && p.iter().all(|pick| pick.get("fixture").is_some()))
}

/// The fixed places of the first fixture that has any: where zero goes for "Fixture".
fn fixture_zero(fixtures: &[ZeroFixture]) -> Option<Vec<Value>> {
    let fixed = |x: &ZeroFixture| x.datums.iter().filter(|d| !d.2).map(|d| datum_pick(&x.id, &d.0)).collect::<Vec<_>>();
    fixtures.iter().map(fixed).find(|picks| !picks.is_empty())
}

/// Zero moved to place `kind` of [`OTHER_ZEROS`].
fn other_zero(f: &mut Placement, kind: usize) {
    f.origin = match kind {
        1 => {
            f.pick = Some(PickFor::Origin);
            Origin::Picked(None)
        }
        2 => {
            f.pick = Some(PickFor::Zero);
            // A setup that was zeroed from picks starts from them.
            Origin::Picks(f.zero_was.clone().unwrap_or_default())
        }
        3 => {
            // A setup that was zeroed axis by axis starts from its rows.
            f.pick = Some(PickFor::Spot);
            match f.zero_was.as_deref().and_then(axes_rows) {
                Some((rows, _)) => {
                    f.away = f.saved_away();
                    Origin::Axes(rows)
                }
                None => Origin::Axes(new_axes(&f.origin, f.no_stock_box)),
            }
        }
        4 => Origin::Design,
        _ => Origin::AsSet,
    };
}

/// The three places zero is at on a box, X, Y and Z, each with a button that takes that one axis
/// from a click in the view instead.
fn side_rows(ui: &mut egui::Ui, f: &mut Placement) {
    let labels = ["ui.cam.origin_x", "ui.cam.origin_y", "ui.cam.origin_z"];
    let targets = ["cam:pick-zero-x", "cam:pick-zero-y", "cam:pick-zero-z"];
    let mut spot = None;
    if let Origin::Stock(sides) | Origin::Model(sides) = &mut f.origin {
        for (i, side) in sides.iter_mut().enumerate() {
            let names = SIDE_KEYS[i].map(solidcraft_ui_text::tr_by_id);
            let end = page::End { icon: "select", help: tr!("ui.cam.pick_axis_tip"), on: false, target: targets[i] };
            ui_kit::row(ui, solidcraft_ui_text::tr_by_id(labels[i]), |ui| {
                let id = format!("cam_setup_origin_{}", AXIS_NAMES[i]);
                let (_, pressed) = page::with_ends(ui, &[end], |ui| ui_kit::dropdown(ui, &id, side, &names));
                if pressed.is_some() {
                    spot = Some(i);
                }
            });
        }
    }
    if let Some(i) = spot {
        // The other two stay where they are.
        f.origin = Origin::Axes(new_axes(&f.origin, f.no_stock_box));
        f.spot_axes = [false; 3];
        f.spot_axes[i] = true;
        f.pick = Some(PickFor::Spot);
    }
}

/// Where zero is: on the stock, the part, the fixture, or another way; and the picture from above
/// whose dots are pressed for it. `fixtures` are the setup's fixtures with named places; `read` is
/// what the engine makes of the zero picks as they stand (the axes each pins, and where they put
/// zero or what is missing); `size` is the stock's X and Y.
pub fn show_origin(
    ui: &mut egui::Ui,
    f: &mut Placement,
    editing: bool,
    fixtures: &[ZeroFixture],
    read: Option<&solidcraft_engine::cmd::manufacture_zero::ZeroRead>,
    size: Option<[f64; 2]>,
) {
    let was = match &f.origin {
        Origin::Stock(_) => ON_STOCK,
        Origin::Model(_) => ON_PART,
        Origin::Picks(_) if on_fixture(f) => ON_FIXTURE,
        _ => OTHER,
    };
    let sides = match &f.origin {
        Origin::Stock(s) | Origin::Model(s) => *s,
        _ => [0, 0, 2],
    };
    let mut at = was;
    let place = fixture_zero(fixtures);
    // With no fixture in the setup there is none to put zero on.
    let on = [
        (ON_STOCK, tr!("ui.cam.origin_stock"), "cam:zero-on:stock"),
        (ON_PART, tr!("ui.cam.origin_model"), "cam:zero-on:part"),
        (ON_FIXTURE, tr!("ui.cam.fix_heading"), "cam:zero-on:fixture"),
        (OTHER, tr!("ui.cam.zero_other"), "cam:zero-on:other"),
    ];
    let on: Vec<_> = on.into_iter().filter(|(k, ..)| *k != ON_FIXTURE || !fixtures.is_empty() || was == ON_FIXTURE).collect();
    let words: Vec<&str> = on.iter().map(|(_, word, _)| *word).collect();
    let targets: Vec<&str> = on.iter().map(|(.., target)| *target).collect();
    let mut shown = on.iter().position(|(k, ..)| *k == was).unwrap_or_default();
    let segments = ui_kit::Segments { targets: &targets, ..Default::default() };
    let pressed = ui_kit::segmented(ui, &mut shown, &words, segments);
    if let Some((k, ..)) = on.get(shown) {
        at = *k;
    }
    if pressed && at != was {
        match (at, place) {
            (ON_STOCK, _) => f.origin = Origin::Stock(sides),
            (ON_PART, _) => f.origin = Origin::Model(sides),
            (ON_FIXTURE, Some(picks)) => f.origin = Origin::Picks(picks),
            // A riser has no named place: the next click on it says where.
            (ON_FIXTURE, None) => other_zero(f, 3),
            _ => other_zero(f, 3),
        }
    }
    let rows = |ui: &mut egui::Ui, f: &mut Placement, _: &mut Option<()>| match f.origin {
        Origin::Stock(_) | Origin::Model(_) => side_rows(ui, f),
        _ => other_rows(ui, f, editing, fixtures, read, on_fixture(f)),
    };
    let mut pressed = None;
    page::beside_picture(ui, f, "cam:zero-picture", rows, |ui, f, pic, _| {
        let now = match &f.origin {
            Origin::Stock([x, y, _]) | Origin::Model([x, y, _]) => Some([*x, *y]),
            _ => None,
        };
        let names = [SIDE_KEYS[0], SIDE_KEYS[1]].map(|keys| keys.map(solidcraft_ui_text::tr_by_id));
        let caption = if matches!(f.origin, Origin::Model(_)) { tr!("ui.cam.zero_above_part") } else { tr!("ui.cam.zero_above_stock") };
        pressed = figure::zero_dots(ui, pic, now, size, names, caption);
    });
    if let Some([x, y]) = pressed {
        let on_part = f.no_stock_box || matches!(f.origin, Origin::Model(_));
        let to = [x, y, sides[2]];
        f.origin = if on_part { Origin::Model(to) } else { Origin::Stock(to) };
        f.pick = None;
    }
    away_boxes(ui, f);
    bed_button(ui, f);
    if let Some(why) = &f.missed {
        ui_kit::text(ui, why, ui_kit::Text::Error("cam_zero_missed"));
    }
}

/// How far zero is from the places its rows have, a box for each axis (George sets zero a typed
/// distance off a vise).
fn away_boxes(ui: &mut egui::Ui, f: &mut Placement) {
    if !matches!(f.origin, Origin::Stock(_) | Origin::Model(_) | Origin::Axes(_)) {
        return;
    }
    let labels = [tr!("ui.cam.zero_away_x"), tr!("ui.cam.zero_away_y"), tr!("ui.cam.zero_away_z")];
    ui_kit::with_labels_above(ui, |ui| {
        ui.columns(3, |cells| {
            for ((cell, label), text) in cells.iter_mut().zip(labels).zip(&mut f.away) {
                ui_kit::with_row_label_tooltip(cell, tr!("ui.cam.zero_away_tip"), |ui| ui_kit::expr_row(ui, label, text));
            }
        });
    });
}

/// "Z on the vise bed", for a setup with a vise: how George sets Z on every vise job.
fn bed_button(ui: &mut egui::Ui, f: &mut Placement) {
    let Some(bed) = f.bed() else { return };
    let look = if f.z_is_on(&bed) { ui_kit::Button::SmallSelected } else { ui_kit::Button::Small };
    if ui_kit::button(ui, tr!("ui.cam.zero_z_on_bed"), look).backing_on_hover_text(tr!("ui.cam.zero_z_on_bed_tip")).clicked() {
        f.pick = None;
        f.missed = None;
        f.set_axis(2, bed);
    }
}

/// The rows of a zero that is not simply a place on the stock or the part.
fn other_rows(
    ui: &mut egui::Ui,
    f: &mut Placement,
    editing: bool,
    fixtures: &[ZeroFixture],
    read: Option<&solidcraft_engine::cmd::manufacture_zero::ZeroRead>,
    fixture_only: bool,
) {
    if !fixture_only {
        // "As set" is there only for a setup that has a zero already.
        let first = usize::from(!editing);
        let names: Vec<&str> = OTHER_ZEROS.iter().skip(first).map(|k| solidcraft_ui_text::tr_by_id(k)).collect();
        let mut kind = match f.origin {
            Origin::Picked(_) => 1usize,
            Origin::Picks(_) => 2,
            Origin::Axes(_) => 3,
            Origin::Design => 4,
            _ => 0,
        }
        .saturating_sub(first);
        if ui_kit::choice_row(ui, tr!("ui.cam.origin"), "cam_setup_origin_kind", &mut kind, &names).changed() {
            other_zero(f, kind + first);
        }
    }
    if matches!(f.origin, Origin::AsSet)
        && let Some(was) = f.zero_was.clone()
    {
        ui_kit::text(ui, &saved_zero_words(&was), ui_kit::Text::Note("cam_zero_saved_picks"));
        if ui_kit::button(ui, tr!("ui.cam.zero_again"), ui_kit::Button::Small).backing_on_hover_text(tr!("ui.cam.zero_again_tip")).clicked() {
            f.origin = match axes_rows(&was) {
                Some((rows, _)) => {
                    f.away = f.saved_away();
                    Origin::Axes(rows)
                }
                None => Origin::Picks(was),
            };
        }
    }
    if matches!(f.origin, Origin::Picks(_)) {
        show_zero_picks(ui, f, fixtures, read);
        return;
    }
    if matches!(f.origin, Origin::Axes(_)) {
        show_axes(ui, f, read);
        return;
    }
    if let Origin::Picked(pick) = &f.origin {
        let shown = pick.as_ref().map_or_else(|| tr!("ui.cam.origin_none_picked").to_string(), |(r, _)| r.clone());
        ui_kit::value_row(ui, tr!("ui.cam.origin_point"), &shown);
    }
    pick_row(ui, f, PickFor::Origin);
}

/// What a saved setup's zero was set from: axis by axis, or how many picks.
fn saved_zero_words(was: &[Value]) -> String {
    if axes_rows(was).is_some() {
        tr!("ui.cam.zero_from_axes_saved").to_string()
    } else if was.len() == 1 {
        tr!("ui.cam.zero_from_one_pick_saved").to_string()
    } else {
        tr!("ui.cam.zero_from_picks_saved", n = &was.len().to_string()).to_string()
    }
}

/// Zero axis by axis: one row each for X, Y and Z (a side of the stock or the part, the clicked
/// spot, or the same spot as an earlier setup's zero), then the spot's own row: which axes the
/// next click sets, and Click in view. What the engine makes of them shows below.
fn show_axes(ui: &mut egui::Ui, f: &mut Placement, read: Option<&solidcraft_engine::cmd::manufacture_zero::ZeroRead>) {
    let Origin::Axes(rows) = &f.origin else { return };
    let mut rows = rows.clone();
    let labels = ["ui.cam.origin_x", "ui.cam.origin_y", "ui.cam.origin_z"];
    for (i, row) in rows.iter_mut().enumerate() {
        // The choices: stock sides, part sides, the spot, then each earlier setup.
        let mut choices: Vec<AxisFrom> = (0..6).map(|k| AxisFrom::Side { part: k >= 3, side: k % 3 }).collect();
        let spot = match row {
            AxisFrom::Spot(Some(p)) if p["on"] != "datum" => row.clone(),
            _ => AxisFrom::Spot(None),
        };
        choices.push(spot);
        // The places of the fixtures square to this axis: the vise's bed for Z.
        choices.extend(f.square[i].iter().map(|p| AxisFrom::Spot(Some(p.clone()))));
        choices.extend(f.earlier.iter().map(|(id, _)| AxisFrom::Setup(id.clone())));
        // A setup no longer before this one still shows, so the row says what it holds.
        if !choices.contains(row) {
            choices.push(row.clone());
        }
        let names: Vec<String> = choices.iter().map(|c| axis_words(i, c, f.names())).collect();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        let mut at = choices.iter().position(|c| c == row).unwrap_or(0);
        let id = format!("cam_setup_axis_{}", AXIS_NAMES[i]);
        if ui_kit::choice_row(ui, solidcraft_ui_text::tr_by_id(labels[i]), &id, &mut at, &names).changed()
            && let Some(c) = choices.get(at)
        {
            *row = c.clone();
            if matches!(row, AxisFrom::Spot(None)) {
                // Picking the spot row arms the click for that axis alone.
                f.spot_axes = [false; 3];
                f.spot_axes[i] = true;
                f.pick = Some(PickFor::Spot);
            }
        }
    }
    f.origin = Origin::Axes(rows);
    // The ticks sit in the rows' own field column: a label beside them takes all the width it is
    // given, and pushed them off the form's right edge.
    ui_kit::row(ui, tr!("ui.cam.spot_for"), |ui| {
        ui.horizontal(|ui| {
            for (i, name) in ["X", "Y", "Z"].into_iter().enumerate() {
                ui.push_id(("cam_spot_axis", i), |ui| {
                    ui_kit::checkbox(ui, name, &mut f.spot_axes[i]).backing_on_hover_text(tr!("ui.cam.spot_for_tip"))
                });
            }
        });
    });
    pick_row(ui, f, PickFor::Spot);
    if let Some(r) = read {
        for why in r.pins.iter().filter_map(|p| p.as_ref().err()) {
            ui_kit::text(ui, why, ui_kit::Text::Error("cam_zero_pick_error"));
        }
        match &r.zero {
            Ok(_) => {}
            Err(why) => {
                ui_kit::text(ui, why, ui_kit::Text::Note("cam_zero_state"));
            }
        }
    }
}

/// The zero picks as a list in words ("1. Y: 6 in vise: Fixed jaw face"), each with Remove; what
/// the engine makes of them; and the ways to add one: a click in the view, a side of the stock,
/// a fixture's named places.
fn show_zero_picks(
    ui: &mut egui::Ui,
    f: &mut Placement,
    fixtures: &[ZeroFixture],
    read: Option<&solidcraft_engine::cmd::manufacture_zero::ZeroRead>,
) {
    let picks = match &f.origin {
        Origin::Picks(p) => p.clone(),
        _ => return,
    };
    let mut remove = None;
    for (i, pick) in picks.iter().enumerate() {
        let what = zero_pick_words(pick, fixtures);
        let n = (i + 1).to_string();
        // The engine's reading is of the same list only when it is as long.
        let pins = read.filter(|r| r.pins.len() == picks.len()).and_then(|r| r.pins.get(i));
        let line = match pins {
            Some(Ok(pins)) if !pins.is_empty() => tr!("ui.cam.zero_pick_pins", n = &n, pins = pins, what = &what).to_string(),
            _ => tr!("ui.cam.zero_pick_line", n = &n, what = &what).to_string(),
        };
        ui.push_id(("cam_zero_pick", i), |ui| {
            // The words wrap in the room beside the button: on one line, a vise's long names
            // pushed Remove and the buttons below off the panel's right edge.
            ui.horizontal(|ui| {
                let size = ui_kit::row_height();
                let room = (ui.available_width() - size - ui.spacing().item_spacing.x).max(size);
                ui.vertical(|ui| {
                    ui.set_width(room);
                    ui_kit::text(ui, &line, ui_kit::Text::Report("cam_zero_pick", false));
                });
                let (at, _) = ui.allocate_exact_size(egui::vec2(size, size), egui::Sense::hover());
                if ui_kit::icon_button_at(ui, at, "close", tr!("ui.cam.zero_pick_remove_tip")).clicked() {
                    remove = Some(i);
                }
            });
            if let Some(Err(why)) = pins {
                ui_kit::text(ui, why, ui_kit::Text::Error("cam_zero_pick_error"));
            }
        });
    }
    if let (Some(i), Origin::Picks(p)) = (remove, &mut f.origin) {
        p.remove(i);
    }
    if let Some(r) = read.filter(|r| !picks.is_empty() && r.pins.len() == picks.len()) {
        match &r.zero {
            Ok(_) => {}
            Err(why) => {
                ui_kit::text(ui, why, ui_kit::Text::Note("cam_zero_state"));
            }
        }
    }
    pick_row(ui, f, PickFor::Zero);
    // A side or the middle of the stock.
    let names: Vec<String> = STOCK_PLACES.iter().map(|(key, ..)| solidcraft_ui_text::tr_by_id(key).to_string()).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    ui_kit::choice_row(ui, tr!("ui.cam.zero_stock_add"), "cam_zero_stock_place", &mut f.stock_place, &names);
    let mut add = Vec::new();
    let mut only = None;
    if ui_kit::button(ui, tr!("ui.cam.zero_stock_add_button"), ui_kit::Button::Small).clicked() {
        add.push(stock_pick(f.stock_place));
    }
    // A fixture's own places: all its fixed ones in one click, or one at a time.
    for (k, fixture) in fixtures.iter().enumerate().filter(|(_, x)| !x.datums.is_empty()) {
        ui.push_id(("cam_zero_fixture", k), |ui| {
            let fixed: Vec<Value> = fixture.datums.iter().filter(|d| !d.2).map(|d| datum_pick(&fixture.id, &d.0)).collect();
            if !fixed.is_empty()
                && ui_kit::button(ui, tr!("ui.cam.zero_on_fixture", fixture = &fixture.name), ui_kit::Button::Small)
                    .backing_on_hover_text(tr!("ui.cam.zero_on_fixture_tip"))
                    .clicked()
            {
                only = Some(fixed);
            }
            ui.horizontal_wrapped(|ui| {
                for (id, name, _) in &fixture.datums {
                    let pick = datum_pick(&fixture.id, id);
                    let look = if picks.contains(&pick) { ui_kit::Button::SmallSelected } else { ui_kit::Button::Small };
                    if ui_kit::button(ui, name, look).clicked() {
                        add.push(pick);
                    }
                }
            });
        });
    }
    if let Some(only) = only {
        f.origin = Origin::Picks(only);
    }
    for pick in add {
        // A full list says so where the picks are listed, at Save.
        let _ = f.toggle_zero_pick(pick);
    }
}

/// The "Zero is at" line: where zero goes, in words, as the view shows it.
pub fn show_origin_words(ui: &mut egui::Ui, words: Option<&str>) {
    if let Some(words) = words {
        ui_kit::with_row_label_tooltip(ui, tr!("ui.cam.origin_fixed_note"), |ui| ui_kit::value_row(ui, tr!("ui.cam.zero_is_at"), words));
    }
}

/// Where zero is, in words: "Stock: Top, Back, Left", "A corner of the part", ... (George,
/// 2026-12-07: the picker must say what point it is). `None` while it is left as set.
pub fn origin_words(f: &Placement, st: Option<&solidcraft_engine::doc::ModelState>) -> Option<String> {
    use solidcraft_engine::cmd::manufacture_pick::{Zero, zero_kind};
    let side = |key: &str| solidcraft_ui_text::tr_by_id(key).to_string();
    let boxed = |what: &str, s: &[usize; 3]| {
        let x = side(["ui.cam.side_left", "ui.cam.side_centre", "ui.cam.side_right"][s[0].min(2)]);
        let y = side(["ui.cam.side_front", "ui.cam.side_centre", "ui.cam.side_back"][s[1].min(2)]);
        let z = side(["ui.cam.side_bottom", "ui.cam.side_middle", "ui.cam.side_top"][s[2].min(2)]);
        let mut words = tr!("ui.cam.origin_words", what = &side(what), z = &z, y = &y, x = &x).to_string();
        for (i, axis) in AXIS_NAMES.iter().enumerate() {
            let away = away_words(&f.away[i]);
            if !away.is_empty() {
                words.push_str(&format!(" · {}{away}", axis.to_uppercase()));
            }
        }
        words
    };
    let row = |i: usize, r: &AxisFrom| format!("{}{}", axis_words(i, r, f.names()), away_words(&f.away[i]));
    match &f.origin {
        Origin::AsSet => None,
        Origin::Stock(s) => Some(boxed("ui.cam.origin_word_stock", s)),
        Origin::Model(s) => Some(boxed("ui.cam.origin_word_part", s)),
        Origin::Design => Some(tr!("ui.cam.origin_design").to_string()),
        Origin::Picked(None) => Some(tr!("ui.cam.origin_none_picked").to_string()),
        Origin::Picks(picks) => Some(tr!("ui.cam.zero_from_picks", n = &picks.len().to_string()).to_string()),
        Origin::Axes(rows) => Some(tr!("ui.cam.origin_axes_words", x = &row(0, &rows[0]), y = &row(1, &rows[1]), z = &row(2, &rows[2])).to_string()),
        Origin::Picked(Some((r, _))) => Some(match st.and_then(|st| zero_kind(st, r)) {
            Some(Zero::Corner) => tr!("ui.cam.zero_corner").to_string(),
            Some(Zero::RoundCentre) => tr!("ui.cam.zero_round_centre").to_string(),
            Some(Zero::FaceHeight) => tr!("ui.cam.zero_face_height").to_string(),
            None => r.clone(),
        }),
    }
}

/// Whether an open setup form has a stock of its own to draw ([`paint`]).
pub(crate) fn draws_stock(app: &crate::SolveApp) -> bool {
    matches!(app.manufacture.as_ref().and_then(|w| w.form.as_ref()), Some(crate::manufacture_window::Form::Setup(f)) if f.drawn().is_some())
}

/// How wide the edges of an open form's stock are drawn.
const STOCK_LINE: f32 = 1.5;

/// The edges of an open setup form's stock, and their color.
fn stock_lines(app: &crate::SolveApp) -> Option<(&[[[f64; 3]; 2]], egui::Color32)> {
    let Some(crate::manufacture_window::Form::Setup(f)) = app.manufacture.as_ref()?.form.as_ref() else { return None };
    let (_, p) = f.preview.as_ref()?;
    Some((p.as_ref()?.stock_edges.as_slice(), crate::prefs::cam_stock_colour(&app.preferences)))
}

/// What [`add_to_highlight`] draws, for the highlight's key.
pub(crate) fn hash_lines(app: &crate::SolveApp, h: &mut impl std::hash::Hasher) {
    use std::hash::Hash;
    let lines = stock_lines(app).map(|(edges, colour)| {
        let bits: Vec<u64> = edges.iter().flatten().flatten().map(|x| x.to_bits()).collect();
        (bits, colour)
    });
    (lines, app.viewport.pixels_per_point().to_bits()).hash(h);
}

/// The edges of an open setup form's stock, hidden where the part is in front of them.
pub(crate) fn add_to_highlight(app: &crate::SolveApp, sc: &mut crate::gpu::GpuScene) {
    let Some((edges, colour)) = stock_lines(app) else { return };
    let (colour, width) = (sc.color(crate::viewport::c4(colour)), STOCK_LINE * app.viewport.pixels_per_point());
    let at = |[x, y, z]: [f64; 3]| [x as f32, y as f32, z as f32];
    for [a, b] in edges {
        sc.guide_line(at(*a), at(*b), colour, width);
    }
}

/// The setup the open form would make, drawn in the view: the stock as a see-through box (or
/// round bar) and zero as an X/Y/Z triad, updated as the form is typed in or a pick is hovered
/// (George, 2026-12-07). Display only; the engine works every point out.
pub(crate) fn paint(app: &crate::SolveApp, painter: &egui::Painter, proj: &crate::viewport::Proj) {
    use solidcraft_kernel::api::Vec3;
    let Some(crate::manufacture_window::Form::Setup(f)) = app.manufacture.as_ref().and_then(|w| w.form.as_ref()) else { return };
    let Some(p) = f.drawn() else { return };
    let t = solidcraft_theme::Tokens::get();
    let v = |a: [f64; 3]| Vec3::new(a[0], a[1], a[2]);
    // The in-process stock's own color, so the stock is one color from the setup to the last cut
    // (George, 2026-12-23).
    let stock = crate::prefs::cam_stock_colour(&app.preferences);
    let fill = stock.gamma_multiply(0.12);
    for face in &p.stock_faces {
        let pts: Option<Vec<egui::Pos2>> = face.iter().map(|q| proj.to_screen(v(*q))).collect();
        if let Some(pts) = pts
            && pts.len() >= 3
        {
            painter.add(egui::Shape::convex_polygon(pts, fill, egui::Stroke::NONE));
        }
    }
    let edge = egui::Stroke::new(STOCK_LINE, stock);
    // With a graphics card the part hides those behind it ([`add_to_highlight`]).
    for [a, b] in p.stock_edges.iter().filter(|_| app.viewport.gpu.is_none()) {
        if let (Some(a), Some(b)) = (proj.to_screen(v(*a)), proj.to_screen(v(*b))) {
            painter.line_segment([a, b], edge);
        }
    }
    let Some(at) = proj.to_screen(v(p.origin)) else { return };
    for (dir, colour) in [(p.x, t.figure_axis_x), (p.y, t.figure_axis_y), (p.z, t.figure_axis_z)] {
        let tip = [p.origin[0] + dir[0], p.origin[1] + dir[1], p.origin[2] + dir[2]];
        let Some(b) = proj.to_screen(v(tip)) else { continue };
        let d = b - at;
        let l = d.length();
        if l.is_finite() && l > 0.5 {
            painter.arrow(at, d * (TRIAD / l), egui::Stroke::new(2.5, colour));
        }
    }
    painter.circle_filled(at, 4.0, t.sel_edge);
}

/// Length of the zero triad's arrows on screen, points.
const TRIAD: f32 = 48.0;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn x_never_lies_along_the_tool_axis() {
        for (z, (_, zd)) in DIRECTIONS.iter().enumerate() {
            let xs = x_choices(z);
            assert_eq!(xs.len(), 4);
            for x in xs {
                let dot: f64 = zd.iter().zip(DIRECTIONS[x].1).map(|(a, b)| a * b).sum();
                assert_eq!(dot, 0.0, "{z} {x}");
            }
        }
    }

    #[test]
    fn a_clicked_body_joins_the_part_in_design_order_and_a_second_click_takes_it_out() {
        let mut f = Placement::new(vec!["Part".into(), "Insert".into(), "Vise".into()], |b| b == "Vise");
        assert_eq!(f.part, ["Vise"], "a new setup starts with the bodies showing");
        f.toggle_part("Insert");
        f.toggle_part("Part");
        assert_eq!(f.part, ["Part", "Insert", "Vise"]);
        f.toggle_part("Vise");
        assert_eq!(f.part, ["Part", "Insert"]);
        f.toggle_part("Gone");
        assert_eq!(f.part, ["Part", "Insert"], "a name the design doesn't have is never added");
        let (mut wcs, mut p) = (Map::new(), Map::new());
        f.params(&Document::default(), &mut wcs, &mut p).unwrap();
        assert_eq!(p["part_bodies"], json!(["Part", "Insert"]));
    }

    #[test]
    fn a_new_setup_sends_its_part_axes_and_origin_and_an_edit_only_what_changed() {
        let mut f = Placement::new(vec!["Part".into(), "Vise".into()], |b| b == "Part");
        let (mut wcs, mut p) = (Map::new(), Map::new());
        f.params(&Document::default(), &mut wcs, &mut p).unwrap();
        assert_eq!(p["part_bodies"], json!(["Part"]));
        assert_eq!(wcs["z_axis"], json!([0.0, 0.0, 1.0]));
        assert_eq!(wcs["origin_at"], json!({"at": "stock", "x": "min", "y": "min", "z": "max"}));

        let setup = json!({"part_bodies": ["Part"], "wcs": {"z_axis": [0.0, 0.0, 1.0], "x_axis": [1.0, 0.0, 0.0]}});
        f = Placement::edit(vec!["Part".into(), "Vise".into()], &setup);
        let (mut wcs, mut p) = (Map::new(), Map::new());
        f.params(&Document::default(), &mut wcs, &mut p).unwrap();
        assert!(wcs.is_empty() && p.is_empty(), "{wcs:?} {p:?}");

        f.z = Some(5);
        f.x = Some(2);
        f.origin = Origin::Picked(None);
        assert!(f.params(&Document::default(), &mut Map::new(), &mut Map::new()).is_err(), "a picked origin needs a pick");
        f.origin = Origin::Picked(Some(("Part::edge".into(), [1.0, 2.0, 3.0])));
        f.part.clear();
        assert!(f.params(&Document::default(), &mut Map::new(), &mut Map::new()).is_err(), "a setup needs a part body");
        f.part = vec!["Part".into()];
        let (mut wcs, mut p) = (Map::new(), Map::new());
        f.params(&Document::default(), &mut wcs, &mut p).unwrap();
        assert_eq!(wcs["z_axis"], json!([0.0, 0.0, -1.0]));
        assert_eq!(wcs["x_axis"], json!([0.0, 1.0, 0.0]));
        assert_eq!(wcs["origin_at"], json!({"at": "point", "geometry": "Part::edge", "near": [1.0, 2.0, 3.0]}));
    }

    #[test]
    fn a_setup_turned_some_other_way_keeps_its_axes() {
        let setup = json!({"part_bodies": ["Part"], "wcs": {"z_axis": [0.0, 0.6, 0.8], "x_axis": [1.0, 0.0, 0.0]}});
        let f = Placement::edit(vec!["Part".into()], &setup);
        assert_eq!((f.z, f.x), (None, Some(PLUS_X)));
        let mut wcs = Map::new();
        f.params(&Document::default(), &mut wcs, &mut Map::new()).unwrap();
        assert!(!wcs.contains_key("z_axis"));
    }

    /// Clicks in the view set the tool axis, then X, then zero (George, 2026-12-07).
    #[test]
    fn clicks_set_the_tool_axis_then_x_then_zero() {
        use solidcraft_kernel::api::Vec3;
        let mut s = solidcraft_engine::Session::default();
        s.execute("solid.box", &json!({"length": 40, "width": 30, "height": 20, "body_name": "Part"})).unwrap();
        let st = s.world_state().unwrap();
        let b = st.body("Part").unwrap();
        let normal = |i: usize| match solidcraft_kernel::face_surface(&b.body, i) {
            Some(solidcraft_kernel::FaceSurface::Plane { normal, .. }) => [normal.vec().x, normal.vec().y, normal.vec().z],
            _ => [0.0; 3],
        };
        let face_along = |d: [f64; 3]| (0..b.body.face_count()).find(|i| normal(*i) == d).unwrap();
        let face = |i: usize| Sel::Face { body: "Part".into(), index: i, point: Vec3::new(0.0, 0.0, 0.0) };
        let mut f = Placement::new(vec!["Part".into()], |_| true);
        assert_eq!(f.pick, Some(PickFor::ToolAxis), "a new setup waits for the tool axis");
        // The part stood on its end: the +X face up. X follows to a direction square to it.
        f.take_click(&st, &face(face_along([1.0, 0.0, 0.0]))).unwrap();
        assert_eq!((f.z, f.pick), (Some(0), Some(PickFor::X)));
        assert!(f.x.is_some_and(|x| x_choices(0).contains(&x)));
        // X out of the -Y face.
        f.take_click(&st, &face(face_along([0.0, -1.0, 0.0]))).unwrap();
        assert_eq!((f.x, f.pick), (Some(3), Some(PickFor::Origin)));
        f.flip_x();
        assert_eq!(f.x, Some(2));
        f.flip_z();
        assert_eq!((f.z, f.x), (Some(1), Some(2)), "X stays square to a flipped tool axis");
        // Zero on a face's height.
        let top = face_along([-1.0, 0.0, 0.0]);
        f.take_click(&st, &face(top)).unwrap();
        let name = solidcraft_engine::doc::naming::face_names(b)[top].clone();
        assert!(matches!(&f.origin, Origin::Picked(Some((r, _))) if *r == format!("Part::{name}")), "{:?}", f.origin);
        assert_eq!(f.pick, None);
        assert!(origin_words(&f, Some(&st)).is_some());
        let (mut wcs, mut p) = (Map::new(), Map::new());
        f.params(&Document::default(), &mut wcs, &mut p).unwrap();
        assert_eq!(wcs["z_axis"], json!([-1.0, 0.0, 0.0]));
        assert_eq!(wcs["x_axis"], json!([0.0, 1.0, 0.0]));
        // X along the tool axis is refused, and nothing changes.
        f.pick = Some(PickFor::X);
        assert!(f.take_click(&st, &face(face_along([1.0, 0.0, 0.0]))).is_err());
        assert_eq!((f.x, f.pick), (Some(2), Some(PickFor::X)));
        assert!(f.take_click(&st, &Sel::Body { name: "Part".into() }).is_err());
    }

    /// George, 2026-12-07: zero from any mix of faces, edges and fixture places, listed in words.
    #[test]
    fn zero_picks_are_gathered_by_clicks_listed_in_words_and_sent_as_they_are() {
        use solidcraft_kernel::api::Vec3;
        let mut s = solidcraft_engine::Session::default();
        s.execute("solid.box", &json!({"length": 40, "width": 30, "height": 20, "body_name": "Part"})).unwrap();
        s.execute("solid.box", &json!({"length": 10, "width": 10, "height": 10, "corner": [100, 0, 0], "body_name": "Clamp"})).unwrap();
        let st = s.world_state().unwrap();
        let flat = |body: &str, d: [f64; 3]| {
            let b = st.body(body).unwrap();
            let i = (0..b.body.face_count())
                .find(|i| matches!(solidcraft_kernel::face_surface(&b.body, *i), Some(solidcraft_kernel::FaceSurface::Plane { normal, .. }) if [normal.vec().x, normal.vec().y, normal.vec().z] == d))
                .unwrap();
            (Sel::Face { body: body.into(), index: i, point: Vec3::new(0.0, 0.0, 0.0) }, solidcraft_engine::doc::naming::face_names(b)[i].clone())
        };
        let mut f = Placement::new(vec!["Part".into(), "Clamp".into()], |b| b == "Part");
        f.fixture_bodies = vec!["Clamp".into()];
        f.pick = Some(PickFor::Zero);
        let (top, top_name) = flat("Part", [0.0, 0.0, 1.0]);
        let (side, side_name) = flat("Clamp", [1.0, 0.0, 0.0]);
        f.take_click(&st, &top).unwrap();
        f.take_click(&st, &side).unwrap();
        assert_eq!(f.pick, Some(PickFor::Zero), "it keeps taking clicks");
        let part = json!({"on": "part", "body": "Part", "geometry": {"kind": "face", "name": top_name}});
        let clamp = json!({"on": "design_fixture", "body": "Clamp", "geometry": {"kind": "face", "name": side_name}});
        assert_eq!(f.origin, Origin::Picks(vec![part.clone(), clamp.clone()]));
        // The same face again takes it out; a place of the vise and a side of the stock join.
        f.take_click(&st, &top).unwrap();
        f.toggle_zero_pick(datum_pick("vise", "fixed-jaw")).unwrap();
        f.toggle_zero_pick(stock_pick(8)).unwrap();
        let picks = vec![clamp, json!({"on": "datum", "fixture": "vise", "datum": "fixed-jaw"}), stock_pick(8)];
        assert_eq!(f.origin, Origin::Picks(picks.clone()));
        assert_eq!(stock_pick(8), json!({"on": "stock", "geometry": {"kind": "mid_faces", "a": "-z", "b": "+z"}}));
        let (mut wcs, mut p) = (Map::new(), Map::new());
        f.params(&Document::default(), &mut wcs, &mut p).unwrap();
        assert_eq!(wcs["origin_at"], json!({"at": "picks", "picks": picks}));
        // In words, with the fixture's and the place's own names.
        let vise = ZeroFixture { id: "vise".into(), name: "6 in vise".into(), datums: vec![("fixed-jaw".into(), "Fixed jaw face".into(), false)] };
        let words: Vec<String> = picks.iter().map(|p| zero_pick_words(p, std::slice::from_ref(&vise))).collect();
        assert_eq!(words[0], tr!("ui.cam.zero_what_face", body = "Clamp").to_string());
        assert_eq!(words[1], tr!("ui.cam.zero_what_datum", fixture = "6 in vise", datum = "Fixed jaw face").to_string());
        assert_eq!(words[2], tr!("ui.cam.zero_stock_mid_z").to_string());
        assert_eq!(zero_pick_words(&part, &[]), tr!("ui.cam.zero_what_face", body = "Part").to_string());
        // No picks is said at Save, and the list holds no more than the model takes.
        f.origin = Origin::Picks(Vec::new());
        assert!(f.params(&Document::default(), &mut Map::new(), &mut Map::new()).is_err());
        for i in 0..MAX_ZERO_PICKS {
            f.toggle_zero_pick(datum_pick("vise", &format!("d{i}"))).unwrap();
        }
        assert!(f.toggle_zero_pick(datum_pick("vise", "one-more")).is_err());
        // A setup zeroed from picks opens knowing them, and starts the list from them.
        let setup = json!({"part_bodies": ["Part"], "zero_from": [part], "wcs": {"z_axis": [0.0, 0.0, 1.0], "x_axis": [1.0, 0.0, 0.0]}});
        let f = Placement::edit(vec!["Part".into()], &setup);
        assert_eq!((f.origin.clone(), f.zero_was.as_ref().map(Vec::len)), (Origin::AsSet, Some(1)));
    }

    /// George, 2026-12-21: "click somewhere for x and y to be and then set z to bottom of stock or
    /// model", and "same origin as previous setup".
    #[test]
    fn zero_is_set_axis_by_axis_from_a_clicked_spot_box_sides_and_an_earlier_setup() {
        use solidcraft_engine::cmd::manufacture_pick::{Clicked, direction};
        use solidcraft_kernel::api::Vec3;
        let mut s = solidcraft_engine::Session::default();
        s.execute("solid.box", &json!({"length": 40, "width": 30, "height": 20, "body_name": "Part"})).unwrap();
        let st = s.world_state().unwrap();
        let b = st.body("Part").unwrap();
        let top = (0..b.body.face_count())
            .find(|i| matches!(solidcraft_kernel::face_surface(&b.body, *i), Some(solidcraft_kernel::FaceSurface::Plane { normal, .. }) if normal.vec().z > 0.5))
            .unwrap();
        let mut f = Placement::new(vec!["Part".into()], |_| true);
        f.earlier = vec![("s1".into(), "OP 10".into())];
        assert_eq!(f.spot_axes, [true, true, false], "a click sets X and Y at first");
        // A spot on the top face sets X and Y; Z keeps the stock's top.
        f.pick = Some(PickFor::Spot);
        f.take_click(&st, &Sel::Face { body: "Part".into(), index: top, point: Vec3::new(5.0, 6.0, 20.0) }).unwrap();
        let Origin::Axes(rows) = &f.origin else { panic!("{:?}", f.origin) };
        let spot = match &rows[0] {
            AxisFrom::Spot(Some(p)) => p.clone(),
            other => panic!("{other:?}"),
        };
        assert_eq!(spot["on"], "part");
        assert_eq!(spot["geometry"]["kind"], "on_face");
        assert_eq!(spot["geometry"]["at"], json!([5.0, 6.0, 20.0]));
        assert_eq!(rows[1], rows[0]);
        assert_eq!(rows[2], AxisFrom::Side { part: false, side: 2 });
        assert_eq!(f.pick, Some(PickFor::Spot), "it keeps taking clicks");
        // Z from the bottom of the stock.
        let mut rows = rows.clone();
        rows[2] = AxisFrom::Side { part: false, side: 0 };
        f.origin = Origin::Axes(rows.clone());
        let picks = axes_picks(&rows, [0.0; 3]).unwrap();
        assert_eq!(
            picks,
            vec![json!({"on": "side", "of": "stock", "axis": "z", "side": "min"}), json!({"on": "axes", "axes": ["x", "y"], "pick": spot})]
        );
        assert_eq!(axes_rows(&picks), Some((rows.clone(), [0.0; 3])), "saved picks open as the same rows");
        let (mut wcs, mut p) = (Map::new(), Map::new());
        f.params(&Document::default(), &mut wcs, &mut p).unwrap();
        assert_eq!(wcs["origin_at"], json!({"at": "picks", "picks": picks}));
        assert_eq!(f.zero_picks(&Document::default()), Some(picks));
        // A ticked axis takes the next spot in place of its row: an upright edge clicked near its
        // top gives that corner, for Z alone.
        let upright = (0..b.body.edge_count())
            .find(|i| direction(&st, Clicked::Edge { body: "Part", index: *i, near: [0.0; 3] }).is_ok_and(|d| d[2].abs() > 0.99))
            .unwrap();
        f.spot_axes = [false, false, true];
        f.take_click(&st, &Sel::Edge { body: "Part".into(), index: upright, point: Vec3::new(0.0, 0.0, 19.0) }).unwrap();
        let Origin::Axes(after) = &f.origin else { panic!() };
        assert!(matches!(&after[2], AxisFrom::Spot(Some(p)) if p["geometry"]["kind"] == "point"), "{:?}", after[2]);
        assert_eq!(after[..2], rows[..2]);
        f.spot_axes = [false; 3];
        assert!(f.take_click(&st, &Sel::Face { body: "Part".into(), index: top, point: Vec3::new(1.0, 1.0, 20.0) }).is_err());
        // Every axis the same as an earlier setup's zero: one pick, named in words.
        let same = [AxisFrom::Setup("s1".into()), AxisFrom::Setup("s1".into()), AxisFrom::Setup("s1".into())];
        assert_eq!(axes_picks(&same, [0.0; 3]).unwrap(), vec![json!({"on": "setup", "setup": "s1"})]);
        assert_eq!(axes_rows(&axes_picks(&same, [0.0; 3]).unwrap()), Some((same.clone(), [0.0; 3])));
        f.origin = Origin::Axes(same);
        let same_words = tr!("ui.cam.axis_same_as", setup = "OP 10").to_string();
        assert_eq!(origin_words(&f, None).unwrap(), tr!("ui.cam.origin_axes_words", x = &same_words, y = &same_words, z = &same_words).to_string());
        // The plain origin click takes a construction point for all three axes (George,
        // 2026-12-22), a corner too, and its rows open again as they were saved.
        f.pick = Some(PickFor::Origin);
        let point = json!({"a": "XY", "b": "XZ", "c": "YZ", "name": "Peg"});
        let feature = s.execute("construct.point.three_planes", &point).unwrap()["feature"].as_u64().unwrap();
        f.take_pick(&s, &Sel::ConstructionPoint { name: "Peg".into(), feature: Some(feature) }).unwrap();
        let peg = json!({"on": "construction", "feature": feature, "name": "Peg"});
        assert_eq!(f.zero_picks(&Document::default()), Some(vec![peg.clone()]));
        assert_eq!((f.pick, f.spot_axes), (None, [false; 3]), "the ticks are left as they were");
        assert_eq!(zero_pick_words(&peg, &[]), tr!("ui.cam.zero_what_construction", name = "Peg").to_string());
        let Origin::Axes(rows) = f.origin.clone() else { panic!("{:?}", f.origin) };
        assert_eq!(axes_rows(&[peg]), Some((rows, [0.0; 3])));
        f.pick = Some(PickFor::Origin);
        f.take_click(&st, &Sel::Vertex { body: "Part".into(), point: b.body.vertex_point(0).unwrap() }).unwrap();
        assert!(f.zero_picks(&Document::default()).is_some_and(|p| p.len() == 1 && p[0]["geometry"]["kind"] == "point"), "{:?}", f.origin);
        // A spot row not clicked yet is said at Save, and other pick lists stay as picks.
        let waiting = [AxisFrom::Spot(None), AxisFrom::Side { part: true, side: 1 }, AxisFrom::Side { part: true, side: 2 }];
        f.origin = Origin::Axes(waiting);
        assert!(f.params(&Document::default(), &mut Map::new(), &mut Map::new()).is_err());
        assert_eq!(axes_rows(&[json!({"on": "stock", "geometry": {"kind": "face", "name": "+z"}})]), None);
        assert_eq!(axes_rows(&[json!({"on": "side", "of": "part", "axis": "x", "side": "min"})]), None, "every axis must be set");
    }

    /// George, 2026-12-24: zero Z off the vise's bed, by its button or a click on the
    /// vise, a typed distance from it, and a click that sets nothing saying why.
    #[test]
    fn z_goes_on_the_vise_bed_and_a_typed_distance_off_it() {
        crate::i18n::install();
        let doc = Document::default();
        let vise = ZeroFixture {
            id: "v1".into(),
            name: "6 in vise".into(),
            datums: vec![(BED.into(), "Bed".into(), false), ("vise:fixed_jaw".into(), "Fixed jaw".into(), false)],
        };
        let (bed, jaw) = (datum_pick("v1", BED), datum_pick("v1", "vise:fixed_jaw"));
        let mut f = Placement {
            fixtures: vec![vise],
            square: [vec![], vec![jaw.clone()], vec![bed.clone()]],
            origin: Origin::Stock([1, 0, 2]),
            ..Placement::new(vec!["Part".into()], |_| true)
        };
        assert_eq!(f.bed(), Some(bed.clone()));
        // A distance off the stock's top alone: the same sides, Z moved.
        f.away[2] = "-0.5 in".into();
        let picks = f.zero_picks(&doc).unwrap();
        let z = json!({"on": "side", "of": "stock", "axis": "z", "side": "max"});
        assert!(picks.contains(&json!({"on": "away", "axis": "z", "by": -12.7, "pick": z})), "{picks:?}");
        // The bed takes Z only, right on it.
        f.set_axis(2, bed.clone());
        let side = |side: usize| AxisFrom::Side { part: false, side };
        assert_eq!(f.origin, Origin::Axes([side(1), side(0), AxisFrom::Spot(Some(bed.clone()))]));
        assert!(f.z_is_on(&bed) && f.away[2] == "0");
        assert!(axis_words(2, &AxisFrom::Spot(Some(bed.clone())), f.names()).contains("Bed"));
        f.away[2] = "1 in".into();
        let picks = f.zero_picks(&doc).unwrap();
        assert!(origin_words(&f, None).unwrap().contains("Bed +1 in"), "{:?}", origin_words(&f, None));
        assert!(picks.contains(&json!({"on": "away", "axis": "z", "by": 25.4, "pick": bed})), "{picks:?}");
        let Origin::Axes(rows) = f.origin.clone() else { panic!() };
        assert_eq!(axes_rows(&picks), Some((rows, [0.0, 0.0, 25.4])), "opens again as it was saved");
        // A click on the fixed jaw sets Y, whichever axes are ticked; one elsewhere says so.
        (f.pick, f.spot_axes) = (Some(PickFor::Spot), [true, false, false]);
        f.take_fixture("v1", Some(jaw.clone()), &[]);
        assert!(matches!(&f.origin, Origin::Axes(rows) if rows[1] == AxisFrom::Spot(Some(jaw.clone())) && rows[0] == side(1)), "{:?}", f.origin);
        assert_eq!(f.missed, None);
        let was = f.origin.clone();
        f.take_fixture("v1", None, &[]);
        assert!(f.missed.as_ref().is_some_and(|w| w.contains("6 in vise") && w.contains("Fixed jaw")), "{:?}", f.missed);
        assert_eq!(f.origin, was);
        // A hole in it that is no named place sets X and Y together, by the vise's name in words.
        let hole = json!({"on": "fixture", "fixture": "v1", "body": "Base", "geometry": {"kind": "axis", "name": "Base:face:4"}});
        f.take_fixture("v1", Some(hole.clone()), &[0, 1]);
        let spot = AxisFrom::Spot(Some(hole));
        assert!(matches!(&f.origin, Origin::Axes(rows) if rows[0] == spot && rows[1] == spot), "{:?}", f.origin);
        assert!(axis_words(0, &spot, f.names()).contains("6 in vise"));
        let picks = f.zero_picks(&doc).unwrap();
        assert!(axes_rows(&picks).is_some_and(|(rows, _)| rows[0] == spot && rows[1] == spot), "opens again as it was saved: {picks:?}");
        f.origin = was;
        // A distance that can't be read is said, not left out.
        f.away[0] = "abc".into();
        assert!(f.params(&doc, &mut Map::new(), &mut Map::new()).is_err());
        // A saved zero on no side of the stock is not moved without a word: X and Y wait for a click.
        let mut f = Placement {
            sides_now: [None, Some((false, 0)), Some((true, 2))],
            ..Placement::edit(vec!["Part".into()], &json!({"part_bodies": ["Part"]}))
        };
        f.set_axis(2, bed.clone());
        assert_eq!(f.origin, Origin::Axes([AxisFrom::Spot(None), side(0), AxisFrom::Spot(Some(bed.clone()))]));
        assert_eq!((f.pick, f.spot_axes), (Some(PickFor::Spot), [true, false, false]));
        // A second setup's (George's OP60) reads on the part's sides, which stay put.
        let mut f = Placement {
            sides_now: [Some((true, 0)), Some((true, 1)), Some((true, 2))],
            ..Placement::edit(vec!["Part".into()], &json!({"part_bodies": ["Part"]}))
        };
        f.set_axis(2, bed.clone());
        let part = |side: usize| AxisFrom::Side { part: true, side };
        assert_eq!(f.origin, Origin::Axes([part(0), part(1), AxisFrom::Spot(Some(bed))]));
    }

    /// 2026-12-24: under Other, a click on a bore's wall gave the spot clicked.
    #[test]
    fn a_spot_clicked_on_a_bores_wall_is_its_center() {
        crate::i18n::install();
        let mut s = solidcraft_engine::Session::default();
        s.execute("solid.box", &json!({"length": 60, "width": 40, "height": 20, "body_name": "Part"})).unwrap();
        s.execute("solid.cylinder", &json!({"radius": 5, "height": 40, "base": [20, 15, -10], "operation": "cut"})).unwrap();
        let st = s.world_state().unwrap();
        let body = &st.body("Part").unwrap().body;
        let round = |f: &usize| matches!(solidcraft_kernel::face_surface(body, *f), Some(solidcraft_kernel::FaceSurface::Cylinder { .. }));
        let wall = (0..body.face_count()).find(round).unwrap();
        let click = Sel::Face { body: "Part".into(), index: wall, point: solidcraft_kernel::api::Vec3::new(25.0, 15.0, 10.0) };
        let mut f = Placement { pick: Some(PickFor::Spot), ..Placement::new(vec!["Part".into()], |_| true) };
        let top = AxisFrom::Side { part: false, side: 2 };
        // X, Y and Z ticked: the center sets the two it can, Z stays on the stock's top.
        for ticks in [[true, true, false], [true, true, true]] {
            (f.origin, f.spot_axes) = (NEW_ORIGIN, ticks);
            f.take_click(&st, &click).unwrap();
            let Origin::Axes([x, y, z]) = &f.origin else { panic!("{:?}", f.origin) };
            assert!(matches!(x, AxisFrom::Spot(Some(p)) if p["geometry"]["kind"] == "axis") && x == y && *z == top, "{:?}", f.origin);
            assert_eq!(f.spot_axes, ticks);
        }
        // Z alone is the height clicked.
        f.spot_axes = [false, false, true];
        f.take_click(&st, &click).unwrap();
        let Origin::Axes([_, _, z]) = &f.origin else { panic!("{:?}", f.origin) };
        assert!(matches!(z, AxisFrom::Spot(Some(p)) if p["geometry"]["kind"] == "on_face"), "{z:?}");
    }

    /// The spot's X, Y and Z ticks are all inside a form as narrow as the docked one (a hands-on
    /// try, 2026-12-22: they were off its right edge).
    #[test]
    fn the_spots_axis_ticks_are_inside_a_narrow_form() {
        crate::i18n::install();
        let mut f = Placement { origin: Origin::Axes(new_axes(&NEW_ORIGIN, false)), ..Placement::new(vec!["Part".into()], |_| true) };
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(300.0, 600.0));
        let input = egui::RawInput { screen_rect: Some(screen), ..Default::default() };
        let mut out = ctx.run_ui(input, |ui| show_axes(ui, &mut f, None));
        out.textures_delta.clear();
        let nodes = out.platform_output.accesskit_update.unwrap().nodes;
        let ticks: Vec<_> = nodes.iter().filter(|(_, n)| n.role() == egui::accesskit::Role::CheckBox).map(|(_, n)| n.bounds().unwrap()).collect();
        assert_eq!(ticks.len(), 3);
        assert!(ticks.iter().all(|b| b.x0 >= 0.0 && b.x1 <= 300.0), "{ticks:?}");
    }

    /// The three rows stay inside the form once a spot is clicked, however long its words are (a
    /// hands-on try, 2026-12-23: the boxes grew off the right edge).
    #[test]
    fn the_axis_rows_stay_inside_the_form_with_a_long_spot_clicked() {
        crate::i18n::install();
        let spot = AxisFrom::Spot(Some(json!({"on": "part", "body": "Mounting plate for the left bracket", "geometry": {"kind": "point"}})));
        let mut f = Placement { origin: Origin::Axes([spot.clone(), spot.clone(), spot]), ..Placement::new(vec!["Part".into()], |_| true) };
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(300.0, 600.0));
        let input = egui::RawInput { screen_rect: Some(screen), ..Default::default() };
        let mut out = ctx.run_ui(input, |ui| show_axes(ui, &mut f, None));
        out.textures_delta.clear();
        let nodes = out.platform_output.accesskit_update.unwrap().nodes;
        let boxes: Vec<_> = nodes
            .iter()
            .filter(|(_, n)| matches!(n.role(), egui::accesskit::Role::ComboBox | egui::accesskit::Role::CheckBox))
            .map(|(_, n)| n.bounds().unwrap())
            .collect();
        assert_eq!(boxes.len(), 6);
        assert!(boxes.iter().all(|b| b.x0 >= 0.0 && b.x1 <= 300.0), "{boxes:?}");
    }

    /// Zero picked on a vise keeps Remove and every place's button inside the docked form (a
    /// hands-on try, 2026-12-25: the long names pushed them off its right edge).
    #[test]
    fn zero_picks_on_a_vise_stay_inside_the_docked_form() {
        crate::i18n::install();
        let places = ["Vise bed", "Middle of the jaw width", "Middle between the jaws", "Top of the jaws"];
        let vise = ZeroFixture {
            id: "vise".into(),
            name: "Big blue vise with a long name".into(),
            datums: places.iter().map(|p| (format!("vise:{p}"), (*p).to_string(), false)).collect(),
        };
        let picks = vise.datums.iter().take(3).map(|d| datum_pick(&vise.id, &d.0)).collect();
        let mut f = Placement { origin: Origin::Picks(picks), ..Placement::new(vec!["Part".into()], |_| true) };
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(232.0, 900.0));
        let input = egui::RawInput { screen_rect: Some(screen), ..Default::default() };
        let mut out = ctx.run_ui(input, |ui| show_zero_picks(ui, &mut f, std::slice::from_ref(&vise), None));
        out.textures_delta.clear();
        let nodes = out.platform_output.accesskit_update.unwrap().nodes;
        let buttons: Vec<_> = nodes.iter().filter(|(_, n)| n.role() == egui::accesskit::Role::Button).map(|(_, n)| n.bounds().unwrap()).collect();
        assert!(buttons.len() >= 3 + places.len(), "{buttons:?}");
        assert!(buttons.iter().all(|b| b.x0 >= 0.0 && b.x1 <= 232.0), "{buttons:?}");
    }

    /// Axis by axis starts on the sides zero was on, and on the part's when the stock is carried
    /// over from an earlier setup and has no box to take a side of (a hands-on try, 2026-12-22).
    #[test]
    fn axis_by_axis_starts_where_zero_was_and_never_on_a_stock_with_no_box() {
        let side = |part: bool, sides: [usize; 3]| sides.map(|side| AxisFrom::Side { part, side });
        assert_eq!(new_axes(&NEW_ORIGIN, false), side(false, [0, 0, 2]));
        assert_eq!(new_axes(&Origin::Model([1, 1, 0]), false), side(true, [1, 1, 0]));
        assert_eq!(new_axes(&Origin::Stock([1, 1, 2]), true), side(true, [1, 1, 2]));
        assert_eq!(new_axes(&Origin::AsSet, true), side(true, [0, 0, 2]));
    }

    /// A saved zero is told by how it was set, never "1 picks".
    #[test]
    fn a_saved_zero_is_told_by_how_it_was_set() {
        crate::i18n::install();
        let one = json!({"on": "stock", "geometry": {"kind": "face", "name": "+z"}});
        assert_eq!(saved_zero_words(&[json!({"on": "setup", "setup": "s1"})]), tr!("ui.cam.zero_from_axes_saved").to_string());
        assert_eq!(saved_zero_words(std::slice::from_ref(&one)), tr!("ui.cam.zero_from_one_pick_saved").to_string());
        assert_eq!(saved_zero_words(&[one.clone(), one]), tr!("ui.cam.zero_from_picks_saved", n = "2").to_string());
    }

    /// A click for zero is taken only for the axes it can set (Verify Vera on #685): a rounded
    /// edge along X keeps the spot clicked, a bore's wall gives its center for X and Y and the
    /// spot for Z, and a cross hole, or a construction axis or plane lying the wrong way, is
    /// refused with the origin left as it was.
    #[test]
    fn a_zero_click_sets_only_the_axes_it_can() {
        use solidcraft_kernel::{FaceSurface, api::Vec3};
        let mut s = solidcraft_engine::Session::default();
        // An inch design: bare lengths are inches, points are mm. A 2 x 1.5 x 1 in block with a
        // 1/2 in bore, a 1/4 in cross hole along X and a 1/8 in round on a top edge along X.
        s.execute("document.units", &json!({"units": "in"})).unwrap();
        s.execute("solid.box", &json!({"length": 2.0, "width": 1.5, "height": 1.0, "body_name": "Part"})).unwrap();
        let bore = json!({"radius": 0.25, "height": 2.0, "base": [25.4, 25.4, -5.0], "operation": "cut"});
        s.execute("solid.cylinder", &bore).unwrap();
        let cross = json!({"radius": 0.125, "height": 3.0, "base": [-5.0, 8.0, 12.7], "axis": [1, 0, 0], "operation": "cut"});
        s.execute("solid.cylinder", &cross).unwrap();
        s.execute("solid.fillet", &json!({"edges": [[25.4, 38.1, 25.4]], "radius": 0.125})).unwrap();
        let mut construct = |command: &str, p: Value| s.execute(command, &p).unwrap()["feature"].as_u64().unwrap();
        let spine = construct("construct.axis.two_planes", json!({"a": "XZ", "b": "YZ", "name": "Spine"}));
        let along = construct("construct.axis.two_planes", json!({"a": "XY", "b": "XZ", "name": "Along"}));
        let level = construct("construct.plane.offset", json!({"base": "XY", "offset": 2.0, "name": "Level"}));
        let upright = construct("construct.plane.offset", json!({"base": "XZ", "offset": 2.0, "name": "Upright"}));
        let st = s.world_state().unwrap();
        let b = st.body("Part").unwrap();
        let wall = |radius: f64, x: bool, at: [f64; 3]| {
            let round = |i: &usize| {
                matches!(solidcraft_kernel::face_surface(&b.body, *i), Some(FaceSurface::Cylinder { axis, radius: r, origin })
                    if (r - radius).abs() < 1e-6 && (axis.vec().x.abs() > 0.5) == x && (!x || (origin.y - at[1]).abs() < 4.0))
            };
            let index = (0..b.body.face_count()).find(round).unwrap_or_else(|| panic!("no wall {radius} {x}"));
            Sel::Face { body: "Part".into(), index, point: Vec3::new(at[0], at[1], at[2]) }
        };
        let c = 38.1 - 3.175 * (1.0 - std::f64::consts::FRAC_1_SQRT_2);
        let round = wall(3.175, true, [20.0, c, c - 12.7]);
        let (bore, cross) = (wall(6.35, false, [31.75, 25.4, 10.0]), wall(3.175, true, [2.0, 8.0, 15.875]));
        let mut f = Placement::new(vec!["Part".into()], |_| true);
        let kinds = |f: &Placement| {
            let Origin::Axes(rows) = &f.origin else { panic!("{:?}", f.origin) };
            rows.clone()
                .map(|r| if let AxisFrom::Spot(Some(p)) = r { p["geometry"]["kind"].as_str().unwrap_or("design").to_owned() } else { String::new() })
        };
        // Spots, on the ticked axes.
        f.pick = Some(PickFor::Spot);
        f.take_pick(&s, &round).unwrap();
        assert_eq!(kinds(&f), ["on_face", "on_face", ""]);
        f.take_pick(&s, &bore).unwrap();
        assert_eq!(kinds(&f), ["axis", "axis", ""]);
        f.spot_axes = [false, false, true];
        f.take_pick(&s, &bore).unwrap();
        assert_eq!(kinds(&f), ["axis", "axis", "on_face"]);
        let axis = |feature: u64| Sel::Axis { name: "A".into(), feature: Some(feature) };
        let plane = |feature: u64| Sel::Plane { name: "P".into(), feature: Some(feature) };
        let was = f.origin.clone();
        assert!(f.take_pick(&s, &axis(spine)).is_err(), "an axis along Z has no height");
        assert!(f.take_pick(&s, &plane(upright)).is_err());
        assert_eq!(f.origin, was);
        f.take_pick(&s, &plane(level)).unwrap();
        assert_eq!(kinds(&f), ["axis", "axis", "design"]);
        // The plain origin click.
        let was = f.origin.clone();
        for wrong in [&cross, &round, &axis(along), &plane(upright)] {
            f.pick = Some(PickFor::Origin);
            assert!(f.take_pick(&s, wrong).is_err(), "{wrong:?}");
            assert_eq!((&f.origin, f.pick), (&was, Some(PickFor::Origin)), "{wrong:?}");
        }
        f.origin = Origin::Axes(new_axes(&NEW_ORIGIN, false));
        f.take_pick(&s, &bore).unwrap();
        assert_eq!((kinds(&f), f.pick), (["axis", "axis", ""].map(String::from), None));
        f.pick = Some(PickFor::Origin);
        f.take_pick(&s, &plane(level)).unwrap();
        assert_eq!(kinds(&f), ["axis", "axis", "design"], "a level plane sets Z alone");
        f.pick = Some(PickFor::Origin);
        f.take_pick(&s, &axis(spine)).unwrap();
        assert_eq!(kinds(&f), ["design", "design", "design"]);
    }
}
