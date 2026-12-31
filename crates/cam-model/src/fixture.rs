//! Workholding: fixtures (vises, base plates, dovetail fixtures, fixtures made for one part) from a
//! shop's fixture library, and how a setup uses them.
//!
//! A fixture's definition names its model file (a STEP file or a SolidCraft design in the fixture
//! library folder) and says which of its bodies move together, how the moving jaw slides, where the
//! stock sits and what the fixture can grip. A setup holds a copy of the definition with the
//! configuration it is used in. **The copy holds no geometry**: only the model's path and hash. On a
//! computer without the library, the setup still opens, and every check that needed the fixture's
//! geometry says the fixtures were not checked; nothing treats a missing fixture as absent.
//!
//! **What stays fixed.** The design, the part, the stock and the WCS never move because of
//! workholding. The fixture is solved around the stock: the seat under the stock's bottom (the
//! tenon's, for dovetail stock), the fixed jaw against its face, the moving jaw at the opening, then
//! the fixture's body, a plate's station and the table follow. A new grip, opening, jaw set or turn
//! changes only the fixture's parts.
//!
//! Lengths are mm and angles radians, as everywhere in this crate. Every frame is right-handed with
//! unit, perpendicular axes and `y = z × x`, as [`crate::Wcs`].

use cad_geom::det::DetMath;
use serde::{Deserialize, Serialize};

use crate::Vec3;

/// A right-handed frame: an origin and unit, perpendicular X and Z axes (`y = z × x`).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Frame {
    pub origin: Vec3,
    pub x_axis: Vec3,
    pub z_axis: Vec3,
}

impl Frame {
    /// The frame with the given origin and the axes of the frame it is given in.
    pub const IDENTITY: Frame = Frame { origin: [0.0; 3], x_axis: [1.0, 0.0, 0.0], z_axis: [0.0, 0.0, 1.0] };

    /// This frame moved to `origin` and turned `turn` about its own Z (counter-clockwise seen
    /// from +Z). The axes are taken as they are; a frame that is not square stays so.
    #[must_use]
    pub fn turned(&self, origin: Vec3, turn: QuarterTurn) -> Frame {
        let (x, z) = (self.x_axis, self.z_axis);
        // Z × X: X turned a quarter about Z.
        let quarter = [z[1] * x[2] - z[2] * x[1], z[2] * x[0] - z[0] * x[2], z[0] * x[1] - z[1] * x[0]];
        let x_axis = match turn {
            QuarterTurn::R0 => x,
            QuarterTurn::R90 => quarter,
            QuarterTurn::R180 => [-x[0], -x[1], -x[2]],
            QuarterTurn::R270 => [-quarter[0], -quarter[1], -quarter[2]],
        };
        Frame { origin, x_axis, z_axis: z }
    }
}

/// A fixture library: the fixtures a shop has. Saved as JSON in the fixture library folder beside
/// the model files it names.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct FixtureLibrary {
    pub name: String,
    pub fixtures: Vec<FixtureDef>,
    /// The fixture a new setup starts with, by id (the shop's: a 6" Kurt vise); `None` for none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_fixture: Option<String>,
}

/// One fixture. Everything in it is in the fixture's own frame, the frame of its model file.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FixtureDef {
    /// Unique in its library; a re-read of the library matches setups' copies by it.
    pub id: String,
    pub name: String,
    pub kind: FixtureKind,
    /// Where the fixture's numbers come from: the maker's catalogue page, a measurement, or the
    /// shop's word, with a date.
    pub source: String,
    pub model: ModelRef,
    /// The model's bodies, grouped into the pieces that move together.
    pub parts: Vec<FixturePart>,
    /// How the moving jaw slides; `None` for a fixture with no moving jaw (a plate, most fixtures
    /// made for one part).
    #[serde(default)]
    pub slide: Option<Slide>,
    /// The jaw plates that can be fitted, swapped as one set each. Empty when the jaws are part of
    /// the fixture's own bodies.
    #[serde(default)]
    pub jaw_sets: Vec<JawSet>,
    /// Where the stock sits; `None` for a fixture that holds no stock itself (a base plate).
    #[serde(default)]
    pub seat: Option<Seat>,
    /// Where the fixture is fastened to what it stands on: its frame meets the table's or a plate
    /// station's frame. The first is the default.
    #[serde(default)]
    pub mounts: Vec<Frame>,
    /// Where other fixtures can be fastened to this one (a base plate's stations), numbered from 1
    /// in this order.
    #[serde(default)]
    pub stations: Vec<Frame>,
    /// The least grip the shop accepts, mm: how far the stock must sit in the jaws.
    #[serde(default)]
    pub min_grip: Option<f64>,
    /// The tenon a dovetail fixture grips.
    #[serde(default)]
    pub dovetail: Option<DovetailRule>,
    /// Ways the shop sets this fixture up, saved under names.
    #[serde(default)]
    pub configs: Vec<FixtureConfig>,
    /// The fixture's record page in ProShop (`https://` only), shown beside it in the setup form
    /// and on the setup sheet. Nothing else reads it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proshop: Option<String>,
    /// Named places a setup's zero can be put on with one click (a vise's fixed jaw face, its
    /// bed, the middle of its jaws), in the model's frame.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub datums: Vec<crate::FixtureDatum>,
    /// What the shop calls it (George, 2026-12-24: "I'd like to be able to add nicknames to
    /// fixtures"). Shown first wherever a fixture is shown or picked, with `name`, its part
    /// number, beneath; ProShop and the setup sheet go by `name`. Nothing is worked out from it.
    /// An older app opens a library that has these, and drops one when it saves that fixture.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nickname: Option<String>,
}

impl FixtureDef {
    /// What the shop calls it: its nickname, else its name.
    #[must_use]
    pub fn called(&self) -> &str {
        self.nickname.as_deref().map(str::trim).filter(|n| !n.is_empty()).unwrap_or(&self.name)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FixtureKind {
    Vise,
    Plate,
    Dovetail,
    /// A fixture made for one part, or anything else placed by its seat alone.
    Custom,
}

/// A model file in the fixture library folder.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ModelRef {
    /// Relative to the fixture library folder, with `/` between folders.
    pub path: String,
    /// SHA-256 of the file's bytes, lower-case hex: tells a changed file from the one a setup was
    /// made with.
    pub sha256: String,
}

/// Bodies of the model that move as one.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FixturePart {
    pub name: String,
    pub bodies: Vec<String>,
    pub role: PartRole,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PartRole {
    /// Fixed to the fixture's frame.
    Base,
    /// The fixed jaw, fixed to the fixture's frame.
    FixedJaw,
    /// Moves along the slide.
    MovingJaw,
}

/// The moving jaw's travel. At `closed` the jaws touch; the opening is the gap between the jaw
/// faces, from `closed` (0 for most vises) to `open_max`.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Slide {
    /// Unit direction the moving jaw opens in.
    pub axis: Vec3,
    /// The opening at which the model's moving jaw is drawn, mm.
    pub model_opening: f64,
    pub open_max: f64,
    /// A centering vise: both jaws move, half the change in opening each, symmetric about the
    /// middle between them. The `FixedJaw` bodies (and a jaw set's `fixed_bodies`) then move
    /// against `axis`, and the seat's origin is on the middle line between the jaw faces, so the
    /// stock is centered across the jaws. Older files: `false`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub centering: bool,
}

/// How two different jaws on one vise differ ([`SetupFinding::JawsMixed`]).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum JawMix {
    /// A gripper's lip on one side, a flat jaw on the other.
    LipOnOneSide,
    /// Their floors are `by` apart, mm: the stock sits on the higher one.
    Floors { by: f64 },
    /// A dovetail jaw on one side only.
    DovetailOnOneSide,
    /// Dovetail jaws of two different angles or heights.
    DovetailsDiffer,
    /// The one's floor is at or above the other's top: they can't hold one stock between them.
    NoneHeld,
}

/// A set of jaw plates fitted to the jaws as one.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct JawSet {
    pub name: String,
    /// Bodies of the model on the fixed jaw and on the moving jaw.
    pub fixed_bodies: Vec<String>,
    pub moving_bodies: Vec<String>,
    /// This set's seat when it carries one (a step jaw); else the fixture's seat.
    #[serde(default)]
    pub seat: Option<Seat>,
    /// What the set grips: plain stock, square stock in gripper jaws, or a dovetail tenon. A
    /// gripper or dovetail set is used only with its own `seat` (the bite is never guessed).
    #[serde(default, skip_serializing_if = "JawGrip::is_plain")]
    pub grips: JawGrip,
    /// The jaw plates' own model file, when this version is not part of the fixture's model (a
    /// soft-jaw or dovetail-jaw design of its own). Then `fixed_bodies` and `moving_bodies` name
    /// bodies of this file. `None`: they are bodies of the fixture's model, as before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<ModelRef>,
    /// Where this set's own `model` sits in the fixture model's frame, with the fixture at its
    /// model opening. `None`: the files share their frame. Unused without `model`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frame: Option<Frame>,
    /// Bodies of the fixture's model this set takes the place of (its plain jaw plates): left out
    /// of solids, the view, keep-outs and checks while the set is fitted. Required when `model` is
    /// set and the fixture has jaw parts.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub replaces: Vec<String>,
    /// How far each jaw's grip face in this set stands back from the jaw face the slide's opening
    /// is measured at, mm: gripper lips cut into the jaws. The lips close on the stock, so the jaw
    /// faces stand this far inside it. Below 0, the set's grip faces stand forward of the jaw faces
    /// (stepped soft jaws thicker than the plain plates), so the jaw faces stand clear of the
    /// stock. `None`: the set grips at the jaw faces.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grip_inset: Option<f64>,
    /// A setup's own pick of two different jaws (George, 2026-12-30: "you can pick the 2 vice
    /// jaws"): which jaw set each side is from. Only in a setup's copy of a fixture, worked out
    /// from its other jaw sets (`cam_fixture::pair`), never in a library.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pair: Option<JawPair>,
}

/// Two different jaws on one vise. The fixed jaw's own file, if it has one, is the set's `model`
/// and `frame`; the moving jaw's is here.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct JawPair {
    /// The jaw set the fixed jaw is from; `None` for the jaw the fixture's model shows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fixed: Option<String>,
    /// The jaw set the moving jaw is from; `None` for the jaw the fixture's model shows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub moving: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub moving_model: Option<ModelRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub moving_frame: Option<Frame>,
    /// Both are the vise's own jaws with a gripper step cut in them, for a vise whose library lists
    /// no gripper jaws (`cam_fixture::pair::gripper_step`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step: Option<JawStep>,
    /// Both are blanks of a size of their own in place of the vise's hard jaws, the fixed side's and
    /// the moving side's (`cam_fixture::soft_blank`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blank: Option<Box<[JawBlank; 2]>>,
}

/// A soft jaw before anything is cut in it: a plain block. mm; a size of 0 is one nobody typed yet,
/// filled in from the vise's own jaw.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct JawBlank {
    /// From its back, which bolts on, to the face the stock meets.
    #[serde(default)]
    pub thickness: f64,
    #[serde(default)]
    pub height: f64,
    /// Along the jaw.
    #[serde(default)]
    pub width: f64,
    /// The hard jaw it goes in place of, as read off the vise's model.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub own: Option<OwnJaw>,
}

/// A vise's own hard jaw, by the face that grips and the vise's floor. mm.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct OwnJaw {
    /// How far its back is behind its face.
    pub back: f64,
    /// Where its bottom is, up from the vise's floor (below 0: under it).
    pub bottom: f64,
    pub height: f64,
    pub width: f64,
    /// Where its middle is along the jaw, from the seat.
    pub middle: f64,
    /// The bodies of the vise's model that come off with it: itself first, then its screws.
    pub takes: Vec<String>,
}

/// A step cut along the top inner edge of a jaw: the stock stands on its floor and is held by the
/// edge at its top, which undercuts at 45 degrees. mm.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct JawStep {
    /// Its floor under the jaw's top.
    pub deep: f64,
    /// The edge behind the jaw's face.
    pub back: f64,
}

impl JawSet {
    /// The file the fixed (`false`) or moving jaw is drawn in, and where that sits in the fixture
    /// model's frame; no file for one in the fixture's own model.
    #[must_use]
    pub fn drawn_in(&self, moving: bool) -> (Option<&ModelRef>, Option<&Frame>) {
        match &self.pair {
            Some(p) if moving => (p.moving_model.as_ref(), p.moving_frame.as_ref()),
            _ => (self.model.as_ref(), self.frame.as_ref()),
        }
    }

    /// Which jaw body `name` of file `model` is on: `Some(true)` for the moving one, `None` when
    /// it is not of this set.
    #[must_use]
    pub fn side_of(&self, name: &str, model: Option<&ModelRef>) -> Option<bool> {
        let on = |moving: bool| {
            let bodies = if moving { &self.moving_bodies } else { &self.fixed_bodies };
            self.drawn_in(moving).0 == model && bodies.iter().any(|b| b == name)
        };
        [false, true].into_iter().find(|m| on(*m))
    }
}

/// What a jaw set grips, for picking it by itself: square stock in gripper jaws (the vise set to
/// gripper), or a dovetail tenon (a stock with a tenon).
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum JawGrip {
    #[default]
    Plain,
    Gripper,
    Dovetail {
        rule: DovetailRule,
    },
}

impl JawGrip {
    pub fn is_plain(&self) -> bool {
        *self == JawGrip::Plain
    }
}

/// Where the stock sits. The frame's origin is on the fixed jaw's face, at the floor of the jaws (or
/// a dovetail's floor) and the middle of the jaw's width; its Z points up out of the seat, its X
/// along the jaw face, so the slide axis is its +Y or -Y. The stock lies centred on the origin
/// along X, its side against the fixed jaw face (the plane through the origin normal to the slide
/// axis), and its bottom on a plane parallel to the XY plane, `jaw_height - grip` above it
/// (parallels under the stock), or on the XY plane at full grip. A dovetail fixture grips the
/// tenon's flanks: the fixed jaw face meets the tenon at its top, where it is `width` wide.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Seat {
    pub frame: Frame,
    /// Height of the jaw faces above the seat, mm: the most grip the seat gives.
    pub jaw_height: f64,
    /// Width of the jaws along the seat's X, centred on its origin, mm: how long parallels under
    /// the stock run unless a length is given. `None` when not measured.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jaw_width: Option<f64>,
}

/// The tenon a dovetail fixture grips: its width at the grip line, its height and the flanks' angle
/// from vertical. A tenon fits when its width is within the range and its height and angle match.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct DovetailRule {
    pub angle: f64,
    pub height: f64,
    pub width_min: f64,
    pub width_max: f64,
}

/// How a fixture is set up.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FixtureConfig {
    /// The name it is saved under; empty for a setup's own unsaved choice.
    #[serde(default)]
    pub name: String,
    /// A `JawSet` by name; `None` (and not `plain_jaws`) picks by itself: the fixture's dovetail set for a stock with a
    /// tenon, its gripper set when `gripper` is on, else the jaws the model shows.
    #[serde(default)]
    pub jaw_set: Option<String>,
    /// The jaws the model shows, on purpose: no set is fitted and none is picked by itself, even
    /// for a stock with a tenon or with `gripper` on. Never with `jaw_set`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub plain_jaws: bool,
    /// Square stock held in the gripper jaws (the fixture's `JawGrip::Gripper` set).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub gripper: bool,
    #[serde(default)]
    pub opening: Opening,
    /// How far the stock sits in the jaws, mm (by parallels under it); `None` for the seat's full
    /// jaw height.
    #[serde(default)]
    pub grip: Option<f64>,
    /// Turned about the seat frame's Z through the seat's origin, so the stock stays put and the
    /// fixture turns under it.
    #[serde(default)]
    pub turn: QuarterTurn,
    /// What it stands on: a station of another fixture in the same setup, else the table.
    #[serde(default)]
    pub on: Option<Mount>,
    /// Parallels under the stock, asked each time (a shop keeps all sorts). With them the grip is
    /// the jaw height less their height, so `grip` is left `None`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parallels: Option<Parallels>,
    /// The part's shape cut into the jaws fitted (soft jaws; George, 2026-12-22): the jaws are the
    /// blank ones less the part where it sits, worked out again whenever either changes. `None`:
    /// the jaws as they are drawn.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cut: Option<JawCut>,
    /// Jaws taken off, turned end for end on their own bolts or moved to the outside of what they
    /// are bolted to, for a part wider than the vise opens (George, 2026-12-24 and 2026-12-30).
    /// `None`: both as they are drawn.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reversed: Option<ReversedJaws>,
}

/// Which jaws are turned end for end, and what that does to them, measured off the fixture's model.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ReversedJaws {
    #[serde(default)]
    pub fixed: bool,
    #[serde(default)]
    pub moving: bool,
    /// For each jaw version of the fixture whose jaws can be turned. Read off the model each time
    /// the setup is saved; a version that is not here stands as it is drawn, and is said to
    /// ([`SetupFinding::JawsNotReversed`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub turns: Vec<JawsTurned>,
}

/// The jaws of one version turned round: `None` for one that can't be.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct JawsTurned {
    /// The jaw set's name; `None` for the jaws the model shows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub set: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fixed: Option<JawTurn>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub moving: Option<JawTurn>,
}

/// One jaw turned half round about an upright line: the one in the middle of its bolts, so it goes
/// back on the same bolts, or, on a vise whose jaws are bolted on from the side, the middle of what
/// it is bolted to, so it goes on the outside of that. mm, in the fixture model's frame.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct JawTurn {
    /// The bodies that turn: the jaw, and the screws that hold it from the side; not the nut it is
    /// bolted to.
    pub bodies: Vec<String>,
    /// A point on the line it turns about, which runs along the seat's Z.
    pub about: Vec3,
    /// How far its grip face moves away from the stock; below 0, toward it.
    pub back: f64,
    /// How much higher the stock has to sit in it than in the jaw as drawn, 0 and up.
    pub rise: f64,
    /// For a jaw moved to the outside: how thick it is. It is out of the way between what the jaws
    /// are bolted to, so they close that much nearer than `back` says. `None`: turned end for end.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outside: Option<f64>,
}

impl ReversedJaws {
    /// What turning does to the fixed jaw and the moving jaw of version `set`: `None` for a jaw
    /// that is not turned.
    #[must_use]
    pub fn of(&self, set: Option<&str>) -> [Option<&JawTurn>; 2] {
        let turns = self.turns.iter().find(|t| t.set.as_deref() == set);
        [turns.filter(|_| self.fixed).and_then(|t| t.fixed.as_ref()), turns.filter(|_| self.moving).and_then(|t| t.moving.as_ref())]
    }
}

/// Soft jaws cut to the part they hold. mm.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct JawCut {
    /// How far the stock's side goes into each jaw past its grip face, 0 and up; a jaw set's own
    /// [`JawSet::grip_inset`] counts beside it.
    pub into: f64,
    /// Room left all round the part, 0 and up. 0 is an exact cut.
    #[serde(default)]
    pub clearance: f64,
    /// What was held when the setup was last saved: the jaws on the shelf were cut to that, so a
    /// part changed since is said ([`SoftJawNote::PartChanged`]). `None` before the first save.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<HeldShape>,
}

/// Enough of a held shape to tell it has changed: volume (mm³), size along the WCS's axes (mm) and
/// how many faces it has. Not where it is: moving the zero moves the part and the jaws together.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct HeldShape {
    pub volume: f64,
    pub size: [f64; 3],
    pub faces: u32,
}

impl HeldShape {
    /// Whether `other` is the same shape, as far as these numbers tell: sizes within 0.001 mm,
    /// volumes within a millionth, the same number of faces.
    #[must_use]
    pub fn same(&self, other: &HeldShape) -> bool {
        let near = |a: [f64; 3], b: [f64; 3]| a.iter().zip(b).all(|(a, b)| (a - b).abs() <= 1e-3);
        self.faces == other.faces && near(self.size, other.size) && (self.volume - other.volume).abs() <= 1e-6 * self.volume.abs().max(1.0)
    }
}

/// What a person should know about soft jaws cut to the part. mm.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "note", rename_all = "snake_case")]
pub enum SoftJawNote {
    /// The pocket is the finished part's shape: the setup's stock is not a solid, so material
    /// still on the part here is not in it.
    FinishedPart,
    /// The pocket could not be carried straight up to the jaws' top (`why`): it is the part's own
    /// shape, and where the part is undercut a cutter can't reach it from above.
    NotStraightDown { why: String },
    /// The part is not the one these jaws were saved with.
    PartChanged,
    /// A person changed these jaws in the design: they are taken as they are there, and not cut
    /// again.
    ChangedInDesign,
    /// The fixture holds no stock in this setup, so its jaws are left as they are drawn.
    HoldsNothing,
    /// Only `left` of `jaw` is behind the pocket.
    ThinBehind { jaw: String, left: f64 },
    /// The part goes `into` each jaw, half of its `width` or more: the jaws meet.
    TooFarIn { into: f64, width: f64 },
    /// The part does not reach `jaw`, so nothing is cut out of it.
    NotReached { jaw: String },
}

/// A pair of parallels in a vise: one against each jaw, standing on the jaw floor, the stock on
/// both. One height; each its own thickness (across the jaws), since a pair can differ. They run
/// the jaws' length, so they stick out past a short stock. mm.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Parallels {
    pub height: f64,
    /// The one against the fixed jaw.
    pub fixed_thickness: f64,
    /// The one against the moving jaw.
    pub moving_thickness: f64,
    /// Their length along the jaws, centred on them; `None` for the jaws' width (`Seat::jaw_width`),
    /// else the stock's length there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub length: Option<f64>,
}

/// The jaw opening.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(from = "SavedOpening", into = "SavedOpening")]
pub enum Opening {
    /// Closed on the stock: the stock's width along the slide, after the turn.
    #[default]
    ToStock,
    /// Closed on the part, for a stock an earlier setup left ([`crate::Stock::FromSetup`]) whose
    /// sides that setup cut to size: only the box of the bar is known, and the part stands loose
    /// in it (2026-12-24). As [`Opening::ToStock`] for any other stock.
    ToPart,
    /// Closed on what an earlier setup left of the bar, where its toolpaths took some off but not
    /// all: how far the stock still stands past the part, mm, on its -X, -Y, +X and +Y sides in the
    /// setup's WCS, as measured when the setup was saved. As [`Opening::ToStock`] for any other
    /// stock.
    ToLeft { past: [f64; 4] },
    /// A typed opening, mm. On a centering vise (`Slide::centering`) it may go below 0: the jaws
    /// past closed, which is how the shop draws jaws flipped 180° to grip small stock (George,
    /// 2026-12-09); their grip on the stock is then the programmer's, not checked. Decided
    /// 2026-12-09 (fixtures thread, with Verify Vera).
    Value { mm: f64 },
    /// A typed opening, mm, round the part in what an earlier setup left, as [`Opening::ToPart`]
    /// is. One typed before there was such a thing stays on the bar, where it was saved.
    ValueOnPart { mm: f64 },
}

impl Opening {
    /// The opening typed, mm, when one is.
    #[must_use]
    pub fn typed(self) -> Option<f64> {
        match self {
            Opening::Value { mm } | Opening::ValueOnPart { mm } => Some(mm),
            Opening::ToStock | Opening::ToPart | Opening::ToLeft { .. } => None,
        }
    }

    /// Whether the jaws go to the part in what an earlier setup left, or to the stock measured on
    /// it, not to the box of the bar.
    #[must_use]
    pub fn on_part(self) -> bool {
        matches!(self, Opening::ToPart | Opening::ToLeft { .. } | Opening::ValueOnPart { .. })
    }

    /// How far past the part's -X, -Y, +X and +Y sides the stock the jaws close on stands, mm: 0
    /// but for [`Opening::ToLeft`], and never less.
    #[must_use]
    pub fn past_part(self) -> [f64; 4] {
        match self {
            Opening::ToLeft { past } => past.map(|by| by.max(0.0)),
            _ => [0.0; 4],
        }
    }
}

/// [`Opening`] as it is saved. What is on the part has a key an older
/// build passes over, so that it still opens the design.
#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum SavedOpening {
    ToStock {
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        on_part: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        past: Option<[f64; 4]>,
    },
    Value {
        mm: f64,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        on_part: bool,
    },
}

impl From<SavedOpening> for Opening {
    fn from(saved: SavedOpening) -> Self {
        match saved {
            SavedOpening::ToStock { on_part: false, .. } => Opening::ToStock,
            SavedOpening::ToStock { on_part: true, past: None } => Opening::ToPart,
            SavedOpening::ToStock { on_part: true, past: Some(past) } => Opening::ToLeft { past },
            SavedOpening::Value { mm, on_part: false } => Opening::Value { mm },
            SavedOpening::Value { mm, on_part: true } => Opening::ValueOnPart { mm },
        }
    }
}

impl From<Opening> for SavedOpening {
    fn from(opening: Opening) -> Self {
        match opening {
            Opening::ToStock => SavedOpening::ToStock { on_part: false, past: None },
            Opening::ToPart => SavedOpening::ToStock { on_part: true, past: None },
            Opening::ToLeft { past } => SavedOpening::ToStock { on_part: true, past: Some(past) },
            Opening::Value { mm } => SavedOpening::Value { mm, on_part: false },
            Opening::ValueOnPart { mm } => SavedOpening::Value { mm, on_part: true },
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QuarterTurn {
    #[default]
    R0,
    R90,
    R180,
    R270,
}

/// A station of another fixture in the setup's workholding.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Mount {
    /// The other fixture's [`FixtureUse::use_id`]: its own id in the setup, or its definition's
    /// id where it has none. A use id is used once in a setup's workholding, so this names one
    /// fixture even when the same library fixture stands in the setup several times.
    pub fixture: String,
    /// Its station, from 1.
    pub station: u32,
    /// The turn of this fixture on the station, about the station's Z through its origin.
    #[serde(default)]
    pub turn: QuarterTurn,
    /// A free place on the other fixture, in its model's frame (a clamp set down anywhere on a
    /// riser's top): used in place of the station, whose number then says nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<Frame>,
}

/// The built fixture ([`FixtureUse::group`]) a use came in with. Only names it: the use is placed,
/// drawn and checked like any other.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FixtureGroup {
    /// This pick's own id in the setup, the same on every use that came with it, so one built
    /// fixture can stand in a setup twice.
    pub id: String,
    /// The built fixture's id in the library.
    pub assembly: String,
    pub name: String,
    /// Its record page in ProShop, as [`FixtureDef::proshop`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proshop: Option<String>,
}

/// A fixture in a setup: a copy of its definition and how it is set up.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FixtureUse {
    /// This use's own name within its setup, so that the same library fixture can stand in a
    /// setup more than once (three of one vise on a table, one per work offset). It never
    /// changes once given and does not depend on the fixture's place in the list. Left empty by
    /// files and callers from before it existed: such a use is known by its definition's id, so
    /// always read it through [`FixtureUse::use_id`]. Two uses in one setup never share one.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub id: String,
    pub def: FixtureDef,
    pub config: FixtureConfig,
    /// Where its mount is on the table, in the setup's WCS. For a fixture with no seat (a base
    /// plate) that is how it is placed. A fixture with a seat is placed by the stock it holds
    /// when this is `None`; with a place it stands there idle: it grips nothing, and is drawn and
    /// checked as an obstacle. At most one fixture with a seat and no place holds a stock.
    #[serde(default)]
    pub at: Option<Frame>,
    /// The work offset the parts in this fixture run in (a VF-2SS table with three vises: G54,
    /// G55, G56, one per vise; George, 2026-12-07). Left out when the fixture has none. When the
    /// fixture holding the stock ([`holding_use`]) has one, the setup runs in it: its
    /// `wcs.offset` follows ([`crate::Setup::follow_holding_offset`], said in the reply of the
    /// command that changed it), and a setup whose offset was typed otherwise is told so in red
    /// ([`SetupFinding::OffsetDiffersFromFixture`]). Post writes the setup's `wcs.offset`, and a
    /// probing operation in the setup updates that same register.
    /// Two fixtures in one setup never share one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offset: Option<crate::WorkOffset>,
    /// It holds no stock, and stands on what [`FixtureConfig::on`] names: the second vise on a
    /// riser. A fixture with a place of its own (`at`) holds none either way.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub idle: bool,
    /// The built fixture it came in with, when it did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<FixtureGroup>,
    /// Joined to a point on the part or stock (George, 2026-12-23: "we should be able to joint it
    /// to wherever we want if I need more control over the location, but automatically work how it
    /// currently does"). `None`: placed by itself, the stock's middle in the middle of the jaws.
    /// Only for a fixture that holds the stock. Several may be joined to one stock.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub joined: Option<StockJoint>,
    /// Joined by a point of its own to a point on the part, the stock or another fixture (George,
    /// 2026-12-30: "I need to be able to joint the fixtures to the stock or to the model or to other
    /// fixture components"). Its place is worked out from this and written where it always was, in
    /// `at` or in [`Mount::at`], so everything that places fixtures reads it as before. A fixture
    /// that holds the stock is joined to it by its jaws, with `joined`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub joint: Option<PieceJoint>,
    /// The component of the design it is, for a fixture made while setting up (George, 2026-12-24:
    /// "i want the pieces I make in the setup to be components, not bodies"). `None`: drawn from
    /// the library.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub piece: Option<DesignPiece>,
    /// The component of the design its soft jaws are, as cut to the part ([`FixtureConfig::cut`]).
    /// Cut again from the blank ones whenever the setup is saved, until a person changes them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jaws: Option<DesignPiece>,
}

/// A fixture kept in the design as a component: the library's until a person changes it there, and
/// from then on as it is in the design (George, 2026-12-21).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DesignPiece {
    /// The component's id in the design.
    pub component: u64,
    /// What its bodies were when they came from the library, as a digest of their shapes. Other
    /// shapes now: a person changed it.
    pub made: String,
    /// How far the vise was open when its soft jaws were cut, mm: changed ones fit no other
    /// opening.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opening: Option<f64>,
    /// The bodies of the library's model that stand in the component itself, by their names there: a
    /// vise's base, or a whole riser. Then `made` is the hash of the model's file, each body is
    /// known by its place in it, and what moves is in `moving`. Empty for a plate made in the design
    /// and for cut jaws, whose `made` is of their shapes.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub names: Vec<String>,
    /// The parts that don't stand still with it, each a component inside it: the jaws, and the plates
    /// of the jaw set fitted. Where each stands is written from the setup and read by nothing.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub moving: Vec<PieceChild>,
    /// The component as it is now. Never stored: whoever checks or draws the fixture reads it, and
    /// a fixture whose component was not read is not checked.
    #[serde(skip)]
    pub read: Option<PieceRead>,
}

impl DesignPiece {
    /// A component of bodies known by their shapes: a plate made in the design, or cut jaws.
    #[must_use]
    pub fn of_shapes(component: u64, made: String, opening: Option<f64>) -> DesignPiece {
        DesignPiece { component, made, opening, names: Vec::new(), moving: Vec::new(), read: None }
    }

    /// Whether it is a library fixture brought in as its file has it (see [`DesignPiece::names`]).
    #[must_use]
    pub fn is_from_file(&self) -> bool {
        !self.names.is_empty() || !self.moving.is_empty()
    }

    /// Its component and those of its moving parts.
    pub fn components(&self) -> impl Iterator<Item = u64> + '_ {
        std::iter::once(self.component).chain(self.moving.iter().map(|m| m.component))
    }
}

/// A part of a [`DesignPiece`] that moves by itself.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PieceChild {
    pub component: u64,
    /// The hash of the file its bodies came from: the fixture's model, or a jaw set's own.
    pub made: String,
    /// Its bodies' names in that file.
    pub names: Vec<String>,
    /// On the moving jaw's side; else the fixed one's.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub moves: bool,
    /// The jaw set whose plates these are. `None`: the vise's own jaw.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub set: Option<String>,
}

/// A group of a library fixture's bodies as a person changed it in the design.
#[derive(Clone, Debug, PartialEq)]
pub struct ChangedPart {
    /// The library's bodies it stands for, by their names in the file.
    pub names: Vec<String>,
    /// The file those are of.
    pub made: String,
    /// The jaw set whose plates these are.
    pub set: Option<String>,
    /// Its bodies as they are now; `None`: they can't be read.
    pub model: Option<ModelRef>,
    /// What each body of `model` is called in the setup: the library's name for one that is still
    /// that body.
    pub bodies: Vec<String>,
    /// Why it can't be checked as it is, in words.
    pub doubt: Option<String>,
}

/// What reading a [`DesignPiece`]'s component gave.
#[derive(Clone, Debug, PartialEq)]
pub enum PieceRead {
    /// Its bodies stand in the use's definition for the library's, whose `model` and `parts` are
    /// kept here. `edited`: they are not what came from the library.
    Read { edited: bool, model: ModelRef, parts: Vec<FixturePart> },
    /// A vise's soft jaws. `edited`: they are not as they were cut, and `model` holds them as they
    /// are.
    Jaws { edited: bool, model: ModelRef },
    /// A library fixture brought in as its file has it: the use's definition stays the library's, and
    /// these parts of it stand for the library's bodies. None: nobody changed it.
    FromFile { changed: Vec<ChangedPart> },
    /// It can't be read, in words.
    Lost { why: String },
}

/// Where a fixture holding the stock is joined to it: `point` of the jaws lines up with `to`, along
/// the jaws and in height. Across them the jaws close on the stock's sides unless `across` says where.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StockJoint {
    pub point: JawPoint,
    /// What it is joined to: a point of the part or the stock.
    pub to: crate::ZeroPick,
    /// Where `to` was when it was last read, in the setup's WCS, mm: used while it can't be read.
    pub at: [f64; 3],
    /// Where the click was, in design coordinates: how high on a hole's middle line it is joined. It
    /// holds whatever zero the setup has, as `at` doesn't.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub near: Option<[f64; 3]>,
    /// From `to` to `point`, mm: along the jaws (the seat's X) and up.
    #[serde(default)]
    pub offset: [f64; 2],
    /// Only the place along the jaws comes from the joint: the height from the grip or parallels,
    /// as without one.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub keep_grip: bool,
    /// Where the vise stands across its jaws too, mm from `to` away from the fixed jaw: the face the
    /// fixed jaw grips with, or the middle line between self-centering jaws. `None`: the jaws close
    /// on the stock's sides.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub across: Option<f64>,
}

/// A joint between a point of a fixture and one of the part, the stock or another fixture: the two
/// meet, their directions facing each other.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PieceJoint {
    /// The point on this fixture, in its model's frame; Z out of it.
    pub own: Frame,
    /// The place on the part or stock. `None`: a point of the fixture [`FixtureConfig::on`] names.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<PartPoint>,
    /// Where the other point is, Z out of what it is on: in the other fixture's model, or for `to` in
    /// the setup's WCS as it was last read, which is used while it can't be.
    pub target: Frame,
    /// From the other point to this one, mm: along its X, its Y, and away from it.
    #[serde(default)]
    pub offset: [f64; 3],
    /// The turn about the other point's Z, degrees.
    #[serde(default)]
    pub angle: f64,
    /// Turned over: the two directions run the same way.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub flip: bool,
}

/// A place on the part or stock with a direction.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PartPoint {
    /// The point.
    pub to: crate::ZeroPick,
    /// The flat face it looks out of, or the round one whose middle line it looks along. It is read
    /// again each time, as the point is.
    pub facing: crate::ZeroPick,
    /// Where the click was, in design coordinates, as [`StockJoint::near`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub near: Option<[f64; 3]>,
    /// What the turn is counted from: a direction laid on the face. In the design, so that a new
    /// zero does not turn the fixture; in the WCS on a typed stock, which goes with that.
    pub along: [f64; 3],
    /// The way it looked when last read, in the same axes as `along`: tells the two ends of a middle
    /// line apart.
    pub out: [f64; 3],
}

/// A point on a vise's jaws to join by.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct JawPoint {
    /// Along the jaws: -1 and 1 their ends (against and along the seat's X), 0 their middle. The
    /// middle too for a seat with no jaw width.
    #[serde(default)]
    pub end: i8,
    /// On the floor the stock or parallels sit on, not at the jaws' top.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub floor: bool,
}

/// The fixture that holds the setup's stock: the first with a seat, no place on the table and not
/// idle (a second holds it too only when it is joined to it, [`FixtureUse::joined`]; else it is
/// [`SetupFinding::StockHeldTwice`]). `None` when none does
/// (a base plate alone, or every vise standing idle).
#[must_use]
pub fn holding_use(workholding: &[FixtureUse]) -> Option<&FixtureUse> {
    let holds = |u: &&FixtureUse| u.def.seat.is_some() && u.at.is_none() && !u.idle;
    // The one placed by itself first: one joined beside it doesn't take the work offset from it by
    // standing above it in the list.
    workholding.iter().filter(holds).find(|u| u.joined.is_none()).or_else(|| workholding.iter().find(holds))
}

impl FixtureUse {
    /// Whether it stands where a joint on the part or stock puts it, so not on the table.
    #[must_use]
    pub fn is_on_part(&self) -> bool {
        self.joint.as_ref().is_some_and(|j| j.to.is_some())
    }

    /// The name this use is known by in its setup: its own [`FixtureUse::id`], or its
    /// definition's id where it has none (a file from before uses had ids). Zero picks
    /// ([`crate::ZeroPick`]) name a fixture by this, never by its place in the list.
    #[must_use]
    pub fn use_id(&self) -> &str {
        if self.id.is_empty() { &self.def.id } else { &self.id }
    }
    /// The id for one more use of fixture `def_id` in a setup where `taken` are the ids in use or used
    /// before: the fixture's own id for the first, then `<id>-2`, `<id>-3`, the first number past
    /// every one already given, so an id that was taken out is not handed to another fixture.
    #[must_use]
    pub fn next_id(def_id: &str, taken: &[&str]) -> String {
        let number = |id: &str| -> Option<u32> {
            if id == def_id || id.is_empty() {
                return Some(1);
            }
            id.strip_prefix(def_id)?.strip_prefix('-')?.parse().ok().filter(|n| *n >= 2)
        };
        match taken.iter().filter_map(|t| number(t)).max() {
            None => def_id.to_string(),
            Some(n) => format!("{def_id}-{}", n.saturating_add(1)),
        }
    }
}

/// A dovetail tenon on the bottom of box stock, in the stock's frame (the setup's WCS, the frame of
/// `Stock::Box`'s `min` and `max`). The bottom `height` of the box narrows to `width` at the top of
/// the tenon, with flanks at `angle` from vertical widening downward, so the two wedges beside it
/// along `across` are not material.
///
/// A reader may ignore a tenon only where that is conservative: ignoring it only adds material
/// (simulated stock, holder clearance). Anything that relies on material being absent beside the
/// tenon must honour it or refuse the stock.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Tenon {
    /// Width at the root, where the tenon meets the stock (its narrowest), mm. Held tenon-down
    /// this is the tenon's top; in the pre-op that cuts it (tenon up) it is at the step floor.
    /// The far face, away from the stock, is [`Tenon::far_width`] wide.
    pub width: f64,
    pub height: f64,
    /// The flank angle from vertical, radians, at least 0 and below pi/2.
    pub angle: f64,
    /// The axis the tenon runs along; the width is across it.
    pub along: StockAxis,
}

impl Tenon {
    /// The width of the far face, away from the stock: the root `width` widened by both flanks
    /// over the tenon's `height` (`width + 2·height·tan(angle)`), mm. Decided 2026-12-09 (Verify
    /// Vera, plan "Dovetail pre-op OP 40").
    pub fn far_width(&self) -> f64 {
        self.width + 2.0 * self.height * self.angle.det_tan()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StockAxis {
    X,
    Y,
}

/// Something about a setup's workholding a person should see. Like toolpath findings, these warn:
/// the toolpaths are still made.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SetupFinding {
    /// The stock sits `grip` mm in the jaws, less than the fixture's `min`.
    GripTooShallow { fixture: String, grip: f64, min: f64 },
    /// The grip asked for (`grip` mm) is more than the jaws are high (`max`): the stock is held as
    /// deep as they go, its bottom on their floor (George, 2026-12-23).
    GripTooDeep { fixture: String, grip: f64, max: f64 },
    /// The parallels stand `by` mm above the jaws' top: the stock on them is not gripped.
    ParallelsAboveJaws { fixture: String, by: f64 },
    /// The opening needed is more than the jaws' listed most opening: a warning only, the jaws are
    /// still drawn and checked open to what the stock needs.
    OpeningOutOfRange { fixture: String, needed: f64, max: f64 },
    /// The jaws would have to close to `needed` mm on the stock, and with the way they are turned
    /// ([`FixtureConfig::reversed`]) they go down to `least` only.
    OpeningTooSmall { fixture: String, needed: f64, least: f64 },
    /// The setup turns jaws of `fixture` end for end, and its model does not show how the jaws
    /// fitted would go back on: they are drawn and checked as they are made.
    JawsNotReversed { fixture: String },
    /// The stock's tenon does not match the dovetail fixture: its width, height, angle, or the
    /// axis it runs along against the jaws.
    TenonDoesNotFit { fixture: String, reason: String },
    /// The fixture's model file is not in the fixture library folder: its geometry is not checked.
    ModelMissing { fixture: String, path: String },
    /// The model file is gone from the fixture library folder; the fixture is checked with the copy
    /// of it the design holds.
    ModelFromDesign { fixture: String, path: String },
    /// The model file differs from the one the setup was made with.
    ModelChanged { fixture: String, path: String },
    /// A part body reaches into the jaws' grip or the tenon: `volume` mm³ in common.
    PartInWorkholding { fixture: String, body: String, volume: f64 },
    /// A fixture the setup's template names is not in the fixture library: the setup was made
    /// without it, so nothing checks the stock against it.
    FixtureMissing { fixture: String },
    /// A second fixture would hold the same stock as `first` (both have a seat and neither is
    /// given a place on the table): it is placed on the stock too, one inside the other. Give
    /// the one that stands idle its place on the table, or take it out.
    StockHeldTwice { fixture: String, first: String },
    /// Plate or riser `fixture` has no place of its own and nothing on it holds the stock: it is
    /// drawn under the stock, or beside the last one, as a guess. Red (Verify Vera, 2026-12-23):
    /// toolpaths keep clear of the guessed place, so it is said until the place is real.
    PlaceGuessed { fixture: String },
    /// The setup's template named fixture `fixture` (a use id) twice: the setup was made with the
    /// first only. Cleared once the setup no longer holds `fixture`, or holds another use of the
    /// same library fixture beside it.
    FixtureTwiceInTemplate { fixture: String },
    /// The stock wants gripper or dovetail jaws (`wanted`: "gripper" or "dovetail") and the
    /// fixture has no such jaw set, or the set has no seat: it is placed with its plain jaws.
    JawSetMissing {
        fixture: String,
        wanted: String,
        /// Why the set can't be used when the fixture has one (its seat is unusable); empty when
        /// the fixture has no such set.
        #[serde(default, skip_serializing_if = "String::is_empty")]
        why: String,
    },
    /// The jaws are opened to a typed `opening` that does not hold the stock, `stock` wide across
    /// the slide: narrower (the jaws would be inside it) or wider by more than
    /// `cam_fixture::CLAMP_MARGIN` (nothing grips it).
    OpeningNotOnStock { fixture: String, opening: f64, stock: f64 },
    /// The jaw set `set` was picked by itself for this stock (the setup does not name it): the
    /// operator must fit those jaws.
    JawSetPicked { fixture: String, set: String },
    /// The two jaws picked for `fixture` are not alike, in a way that matters to how they hold.
    JawsMixed { fixture: String, what: JawMix },
    /// Parallels were typed for `fixture`, but the stock is a dovetail blank: it sits on its
    /// dovetail step, so no parallels are placed under it.
    ParallelsLeftOut { fixture: String },
    /// Where `fixture` is joined to the part, its jaws do not grip the stock: `miss` says how.
    JointMisses { fixture: String, miss: JointMiss },
    /// What `fixture` is joined to can't be read (`why`): it stays where it last was.
    JointLost { fixture: String, why: String },
    /// `fixture` is a component of the design that a person changed: it is taken as it is there,
    /// not as the library has it.
    PieceEdited { fixture: String },
    /// `fixture` was changed in the design, and `body` of what stands still on it was taken away there.
    PieceBodyGone { fixture: String, body: String },
    /// `fixture` was changed in the design: `body` was added to what stands still on it, so it stays
    /// where it is while the jaws open and close.
    PieceBodyStays { fixture: String, body: String },
    /// The setup was made as the next part of `from`'s op (`cam.setup.next_part`), where a person had
    /// changed `fixture` in Design (its soft jaws, with `jaws`): the setup's own copy, `component`
    /// (`None`: not made yet), came without that change. Settled once that copy is changed too, or
    /// made again.
    PieceNotCopied { fixture: String, jaws: bool, from: String, component: Option<u64> },
    /// `fixture` holds the stock by a dovetail tenon that toolpaths of an earlier setup mill into.
    /// Worked out each time, never stored.
    TenonCut { fixture: String },
    /// The component of `fixture` stands somewhere else in the design than the setup has it: the
    /// setup's place is the one used.
    PieceElsewhere { fixture: String },
    /// The fixture library has other numbers for `fixture` now (its seat, jaws or model) than the
    /// setup took from it: the setup goes on with its own. `by` is the most any of its sizes and
    /// places differ, mm; `None` when more than numbers changed, or it can't be told.
    LibraryDiffers {
        fixture: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        by: Option<f64>,
    },
    /// `fixture` is shown in the design by a component the setup placed ([`crate::FixtureLink`]),
    /// and that component was changed there: the change is not used, only the library's fixture.
    LinkedChangeNotUsed { fixture: String },
    /// `fixture` was changed in the design, and no flat face is left on it at joint point `point`
    /// (from 1; `None`: the face it stands on), which the setup uses.
    PieceFaceGone { fixture: String, point: Option<u32> },
    /// `fixture` was changed in the design where it holds the stock: a jaw's face there, or with
    /// `floor` what the stock sits on, stands `by` mm further from the stock than the setup places
    /// it (below 0: inside it), or is gone (`None`). Worked out by the checks, never stored.
    PieceGripMoved { fixture: String, floor: bool, by: Option<f64> },
    /// `fixture` was changed in the design at `datum`, a named place of it that this setup's zero is
    /// taken from: its face went `by` mm back (below 0: came out), or is gone (`None`). Worked out by
    /// the checks, never stored.
    PieceDatumMoved { fixture: String, datum: String, by: Option<f64> },
    /// `fixture` is joined to the part `by` mm off the spot it stands on on `on`, which another
    /// fixture places.
    JointOffStation { fixture: String, on: String, by: f64 },
    /// A joint under the vise holding the stock leaves `fixture`, at the bottom of what holds it,
    /// tilted or turned an odd angle: where the setup is on the machine can't be worked out from it.
    JointTiltsTable { fixture: String },
    /// `fixture` is joined to the part, and the part also runs in other vises: it stands on the first
    /// part only. Worked out each time, never stored.
    JointOnFirstPart { fixture: String },
    /// The jaw tops of `fixture` stand `by` mm above the top of the stock it holds.
    JawsAboveStock { fixture: String, by: f64 },
    /// The jaw tops of `fixture` stand `by` mm above the finished part's top, under the stock's.
    JawsAbovePart { fixture: String, by: f64 },
    /// The jaw tops of `fixture` stand `by` mm above the finished part's bottom, though there is bar
    /// under the part to hold it by and its sides are still to be cut there.
    JawsAbovePartBottom { fixture: String, by: f64 },
    /// The jaws hold the lowest `by` mm of the part's own sides, with stock still to cut off them
    /// and too little bar under the part to hold it by: that much is left for another setup.
    JawsOnPartSides { fixture: String, by: f64 },
    /// The jaws of `fixture` (its bed, with `on_bed`) are placed on the finished part in what an
    /// earlier setup left, and that setup's toolpaths leave `by` mm of stock on the side there;
    /// `None` when none that is up to date cuts it to size.
    StockLeftWhereHeld { fixture: String, on_bed: bool, by: Option<f64> },
    /// The jaws of `fixture` are closed on another width than the toolpaths of the setups the stock
    /// comes from leave now: on the old bar's, or on what was left when this setup was saved.
    JawsNotOnStockLeft { fixture: String },
    /// The stock sits `by` mm above the bed of `fixture` with no parallels given to carry it.
    StockAboveBed { fixture: String, by: f64 },
    /// The setup's template sets its zero on fixtures' named places, and it could not (`why`: a
    /// place the library's fixture no longer has, or fixtures that could not be placed): the setup
    /// was made with the default zero, which nobody has set for this job. Cleared once the zero is
    /// set (typed, moved or picked).
    ZeroNotFromTemplate { why: String },
    /// The setup's stock is made by another setup (`Setup::made_by`, the dovetail pre-op) that is
    /// not in the design. Worked out each time ([`crate::pre_op_findings`]), never stored.
    PreOpMissing { pre_op: String },
    /// This setup and the one it is linked with by `Setup::made_by` (`other`, by name) do not
    /// agree on the blank or its tenon: `what` names each difference in words. Said on both
    /// setups; worked out each time ([`crate::pre_op_findings`]), never stored.
    PreOpDiffers { other: String, what: String },
    /// The setup was turned, or its zero moved, after these operations (ids) were made, and
    /// they kept numbers they had (George, 2026-12-09: a setup can be changed at any time). `why`
    /// says what was not carried over. A warning only: each operation regenerates, and saving one
    /// again takes it off ([`crate::Setup::operation_checked`]).
    OperationsNotFollowed { operations: Vec<String>, why: String },
    /// The fixture holding the stock (`fixture`, by use id) runs its parts in work offset
    /// `fixture_offset`, but the setup's program uses `setup_offset` (typed by hand). Red (Verify
    /// Vera): the operator zeroes that vise and the program runs in another register, so it is
    /// read before cutting; it still posts, with the setup's offset. Worked out each time
    /// ([`crate::Setup::offset_findings`]), never stored.
    OffsetDiffersFromFixture { fixture: String, fixture_offset: crate::WorkOffset, setup_offset: crate::WorkOffset },
    /// This setup's zero was taken from another setup's (`ZeroPick::Setup`) and followed it when
    /// that zero was moved, by `by` mm (George, 2026-12-21: "i would like it to follow"). `from` is
    /// how a machinist names that setup ("OP 50"). A note, not a warning; saving this setup again
    /// takes it off.
    ZeroFollowed { from: String, by: f64 },
    /// The setup no longer says where its work offset sits on the machine (`why`): it came from a
    /// fixture (`OffsetFrom::Fixture`) and could not be worked out again, or was typed for another
    /// machine. The offset's range is checked instead. A note, not red: nothing is wrong with the setup. Saving the setup again
    /// takes it off.
    OffsetPlaceDropped { why: String },
    /// The soft jaws of `fixture` cut to the part: `what` a person should know. Worked out each
    /// time the jaws are cut, never stored.
    SoftJaws { fixture: String, what: SoftJawNote },
    /// The part reaches `by` mm past the setup's stock: a typed size smaller than the part, or one
    /// the part has outgrown. Worked out each time, never stored.
    PartPastStock { by: f64 },
    /// The stock is an amount added to the part, but it is not that size now: `has` and `wants` are
    /// its sizes (mm; length, width and height, or diameter and length), and `why` says what keeps
    /// it from the new size (the fixtures can't hold it, a feature of the part failed); empty where
    /// nothing does, in a design whose part changed before stock followed it. Worked out each
    /// time, never stored.
    StockBehind { has: Vec<f64>, wants: Vec<f64>, why: String },
    /// The stock had fallen behind the part before this build opened the design, and went from
    /// size `from` to `to` (as in `StockBehind`) with the first change to the part. A note, not
    /// red; saving the setup again takes it off.
    StockCaughtUp { from: Vec<f64>, to: Vec<f64> },
    /// The stock was changed in Design and its picked zero went with it, by `by` in the axes of the
    /// setup (mm). A note, not red; saving the setup again takes it off.
    ZeroWentWithStock { by: crate::Vec3 },
    /// The stock a person had changed in Design was deleted there: the stock is the typed one again.
    /// Red; saving the setup again takes it off.
    ChangedStockGone,
    /// The stock was changed in Design so that its dovetail tenon is another, or no longer under its
    /// middle: the setup no longer holds it by one. Worked out each time, never stored.
    ChangedTenon,
    /// A vise the setup also runs on ([`crate::Setup::run_on`], by use id) is left out of its runs,
    /// `why` in shop words. Red: the part the programmer meant to cut there is not cut. Worked out
    /// each time ([`crate::Setup::run_findings`]), except a vise turned from the holding one,
    /// which the document stores, since it takes the fixtures placed.
    RunLeftOut { fixture: String, why: String },
    /// A kind this build does not know; read so an older build keeps the finding.
    #[serde(other)]
    Other,
}

/// How the jaws of a joined fixture ([`FixtureUse::joined`]) miss the stock.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "how", rename_all = "snake_case")]
pub enum JointMiss {
    /// Past the stock's end along the jaws, `by` mm clear of it.
    PastEnd { by: f64 },
    /// The stock is `by` mm above the jaws' top.
    Above { by: f64 },
    /// The stock's bottom would be `by` mm under the floor of the jaws.
    UnderFloor { by: f64 },
    /// Across the jaws, the stock is `by` mm clear of the fixed jaw or wholly past it.
    OffJaw { by: f64 },
    /// Across the jaws, a jaw stands `by` mm inside solid stock.
    InStock { by: f64 },
}

/// The least grip that is only a note, mm (.040 in): with less in the jaws it is red.
pub const LEAST_GRIP: f64 = 1.0;
/// The guide the shop's vises got in the library before anyone had a maker's figure, mm: ours, a
/// guess. Any other was typed or is the maker's.
const GUESSED_GRIP: f64 = 3.0;

/// How far a fixture may differ from the library's (.010 in) before it is another fixture to the
/// one at the machine, mm.
const LIBRARY_CLOSE: f64 = 0.254;

impl SetupFinding {
    /// Whether the person at the machine must act on it before cutting: said in red on Post and
    /// Simulate. Only a jaw set picked for the stock, which worked, is a plain line (the sheet
    /// still says to fit those jaws). A kind this build does not know is red.
    pub fn is_red(&self) -> bool {
        match self {
            // The library's least grip is a guide, not a limit: a part with little bar under
            // it is held by less (Verify Vera, 2026-12-25: with a floor).
            SetupFinding::GripTooShallow { grip, min, .. } => *grip < LEAST_GRIP || (min - GUESSED_GRIP).abs() > 1e-6,
            SetupFinding::JawsOnPartSides { .. } | SetupFinding::StockLeftWhereHeld { .. } | SetupFinding::JawsNotOnStockLeft { .. } => false,
            SetupFinding::JointOnFirstPart { .. }
            | SetupFinding::JawSetPicked { .. }
            | SetupFinding::ParallelsLeftOut { .. }
            | SetupFinding::StockAboveBed { .. }
            | SetupFinding::PieceEdited { .. }
            | SetupFinding::PieceBodyGone { .. }
            | SetupFinding::PieceBodyStays { .. }
            | SetupFinding::PieceElsewhere { .. }
            | SetupFinding::PreOpMissing { .. }
            // Its toolpaths say themselves that nothing checks against the second.
            | SetupFinding::FixtureTwiceInTemplate { .. }
            | SetupFinding::PreOpDiffers { .. }
            | SetupFinding::ZeroFollowed { .. }
            | SetupFinding::StockCaughtUp { .. }
            | SetupFinding::ZeroWentWithStock { .. }
            | SetupFinding::OffsetPlaceDropped { .. }
            | SetupFinding::ModelFromDesign { .. } => false,
            // The check ran against the setup's vise, not the one in the library.
            SetupFinding::LibraryDiffers { by, .. } => !by.is_some_and(|by| by <= LIBRARY_CLOSE),
            SetupFinding::JawsMixed { what, .. } => !matches!(what, JawMix::LipOnOneSide | JawMix::Floors { .. }),
            SetupFinding::SoftJaws { what, .. } => {
                matches!(
                    what,
                    SoftJawNote::PartChanged | SoftJawNote::ThinBehind { .. } | SoftJawNote::TooFarIn { .. } | SoftJawNote::NotReached { .. }
                )
            }
            SetupFinding::GripTooDeep { .. }
            | SetupFinding::ParallelsAboveJaws { .. }
            | SetupFinding::OpeningOutOfRange { .. }
            | SetupFinding::OpeningTooSmall { .. }
            | SetupFinding::JawsNotReversed { .. }
            | SetupFinding::TenonDoesNotFit { .. }
            | SetupFinding::ModelMissing { .. }
            | SetupFinding::ModelChanged { .. }
            | SetupFinding::PartInWorkholding { .. }
            | SetupFinding::FixtureMissing { .. }
            | SetupFinding::StockHeldTwice { .. }
            | SetupFinding::PlaceGuessed { .. }
            | SetupFinding::JawSetMissing { .. }
            | SetupFinding::OpeningNotOnStock { .. }
            | SetupFinding::OperationsNotFollowed { .. }
            | SetupFinding::JointMisses { .. }
            | SetupFinding::JointLost { .. }
            | SetupFinding::PieceFaceGone { .. }
            | SetupFinding::PieceGripMoved { .. }
            | SetupFinding::PieceDatumMoved { .. }
            | SetupFinding::LinkedChangeNotUsed { .. }
            | SetupFinding::PieceNotCopied { .. }
            | SetupFinding::TenonCut { .. }
            | SetupFinding::JointOffStation { .. }
            | SetupFinding::JointTiltsTable { .. }
            | SetupFinding::JawsAboveStock { .. }
            | SetupFinding::JawsAbovePart { .. }
            | SetupFinding::JawsAbovePartBottom { .. }
            | SetupFinding::OffsetDiffersFromFixture { .. }
            | SetupFinding::ZeroNotFromTemplate { .. }
            | SetupFinding::PartPastStock { .. }
            | SetupFinding::StockBehind { .. }
            | SetupFinding::ChangedStockGone
            | SetupFinding::ChangedTenon
            | SetupFinding::RunLeftOut { .. }
            | SetupFinding::Other => true,
        }
    }
}

/// How far every toolpath keeps off the setup's fixtures (vise jaws, clamps, plates, parallels and
/// the design's fixture bodies), beyond the tool's own radius, holder included (mm, never
/// negative). George, 2026-12-16: fixtures are avoided by default, by distances set in the setup
/// and tuned per toolpath, as Fusion's Surface Manager does (plan "Fixtures avoided by default").
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct FixtureAvoid {
    /// Sideways, from the fixture's sides.
    pub radial: f64,
    /// Below the tool's tip: how far over a fixture's top the tool stays.
    pub axial: f64,
}

impl FixtureAvoid {
    /// The shop's default, .100" both ways (George, 2026-12-16: "Let's default to .1in"; 2.5D
    /// keep-out used a fixed 1.0 mm before it was a setting).
    pub const DEFAULT: FixtureAvoid = FixtureAvoid { radial: 2.54, axial: 2.54 };

    /// The distances an operation keeps: its own when set, else its setup's, else the default.
    #[must_use]
    pub fn of(setup: Option<FixtureAvoid>, operation: Option<FixtureAvoid>) -> FixtureAvoid {
        operation.or(setup).unwrap_or(FixtureAvoid::DEFAULT)
    }

    /// Both distances finite and not negative.
    #[must_use]
    pub fn is_valid(&self) -> bool {
        self.radial.is_finite() && self.radial >= 0.0 && self.axial.is_finite() && self.axial >= 0.0
    }
}
