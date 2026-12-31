//! Contract and reply types for `print.features` in `cmd/print_features.rs`: the print's
//! numbered feature list (`solidcraft-feature-list` v1, cam-plan piece E5), made from the callouts
//! read from it and matched to the model.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use solidcraft_cam_sheet::features::PrintUnits;
use solidcraft_doc::manufacture_print::{AsideFrom, UnitsFrom};

/// `print.features`: the callouts a print gave (as `solidcraft-cli print-callouts` reads them),
/// matched to the model as `print.match` does, written as the numbered feature list.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct PrintFeaturesParams {
    /// The callouts as the print reader gives them, with their `page` and `box_mm`.
    pub callouts: Vec<Value>,
    /// The print's pages, as the print reader gives them: `number`, `width_mm`, `height_mm`.
    /// Without a page's size, its callouts carry no box.
    #[serde(default)]
    pub pages: Vec<PageIn>,
    /// The part the print is of.
    pub part: PartIn,
    /// The print file that was read.
    pub print: PrintIn,
    /// The bodies the print is of (default: every solid body).
    #[serde(default)]
    pub bodies: Option<Vec<String>>,
    /// `in` or `mm` (default: read from the print, else inch).
    #[serde(default)]
    pub units: Option<String>,
    /// When the list is written, UTC (RFC 3339).
    #[serde(default)]
    pub created: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct PageIn {
    pub number: u32,
    pub width_mm: f64,
    pub height_mm: f64,
    /// The page is a picture with no text (a scan): its callouts are not read.
    #[serde(default)]
    pub scan: bool,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct PartIn {
    pub number: String,
    #[serde(default)]
    pub revision: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct PrintIn {
    /// The print's file name (no folder).
    pub file: String,
    #[serde(default)]
    pub sha256: Option<String>,
}

/// `print.features`' reply.
#[derive(Debug, Serialize, JsonSchema)]
pub struct PrintFeatures {
    /// The name to save the list under: `<part #>_REV<rev>.features.json`.
    pub file_name: String,
    /// The list (`solidcraft-feature-list` v1, see `crates/cam-sheet/FEATURE-LIST.md`).
    pub list: Value,
    /// How many rows, and how many need a person.
    pub rows: usize,
    pub needs_review: usize,
    pub unmatched: usize,
}

/// What `print.to_model` did: the print's rows put on the model as notes on its own annotation
/// plane, each read "not OK'd" (cam-plan "Print callouts onto the model", piece 1).
#[derive(Debug, Serialize, JsonSchema)]
pub struct PrintToModel {
    /// The annotation plane that holds the print's notes, and its name (`Print <part> Rev <rev>`).
    pub plane: u64,
    pub plane_name: String,
    /// The notes put on, one a row, in balloon order: `{number, note}`.
    pub notes: Vec<PrintNote>,
    /// Notes taken off first: the plane's notes from an earlier run on the same print.
    pub replaced: usize,
    /// Rows not put on the model, with why (nothing on the model matched, or a note or GD&T
    /// frame not tied to a face): they stay in the feature list.
    pub left_off: Vec<PrintLeftOff>,
    /// The design already has this part and revision from a print with another SHA-256: this is
    /// a changed print, on a plane of its own (its name ends with the new SHA-256's first 8).
    pub changed_print: bool,
    /// What a person should know: a note pointed at a face that is gone went back to where it
    /// would go unpointed (naming the row and the face).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
}

/// One row's note.
#[derive(Debug, Serialize, JsonSchema)]
pub struct PrintNote {
    /// The balloon number (`F<n>`).
    pub number: u32,
    pub note: u64,
    pub text: String,
}

/// A row left off the model.
#[derive(Debug, Serialize, JsonSchema)]
pub struct PrintLeftOff {
    pub number: u32,
    pub why: String,
}

/// `print.accept`: rows of a print put on the model (`print.to_model`) that a person OK'd, each
/// turned from its note into a driven, toleranced dimension on an annotation plane (cam-plan
/// "Print callouts onto the model", piece 2).
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(deny_unknown_fields)]
pub struct PrintAcceptParams {
    /// The print's annotation plane, as `print.to_model` named it.
    pub plane: u64,
    /// The rows to accept, each by its balloon number.
    #[serde(default)]
    pub rows: Vec<AcceptRow>,
    /// Also every row the match confirmed (one size fits, inside its limits, with a tolerance):
    /// "Accept all". Rows outside their limits, with more than one fitting size, or with no
    /// tolerance are never taken this way.
    #[serde(default)]
    pub confirmed: bool,
}

/// One row a person accepts.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(deny_unknown_fields)]
pub struct AcceptRow {
    /// The balloon number (`F<n>`).
    pub number: u32,
    /// Which of the row's fitting sizes (0 = the best), when more than one fits.
    #[serde(default)]
    pub pick: Option<usize>,
    /// The person saw that the model is outside the print's limits and keeps the row anyway.
    #[serde(default)]
    pub outside_ok: bool,
    /// A tolerance typed by the person, model mm: `+plus_mm / -minus_mm` (minus as a size,
    /// 0.1 for -0.1). Replaces the print's and the title block's.
    #[serde(default)]
    pub plus_mm: Option<f64>,
    #[serde(default)]
    pub minus_mm: Option<f64>,
}

/// What `print.accept` did.
#[derive(Debug, Serialize, JsonSchema)]
pub struct PrintAccepted {
    /// The rows now on the model as dimensions.
    pub accepted: Vec<AcceptedRow>,
    /// The rows asked for that were not accepted, with why (they keep their note).
    pub left: Vec<PrintLeftOff>,
}

/// One accepted row.
#[derive(Debug, Serialize, JsonSchema)]
pub struct AcceptedRow {
    pub number: u32,
    /// The annotation plane its dimension is on (the print's, or one made facing the top or the
    /// right for a size the print's plane sees edge-on).
    pub plane: u64,
    /// The dimension's constraint id on that plane.
    pub dimension: String,
    /// `print`, `title_block` or `typed`.
    pub tolerance_from: String,
    /// The model's value and the print's, model mm: an outside row is accepted only alone, and
    /// shows both.
    pub model_mm: f64,
    pub print_mm: Option<f64>,
    /// Set when this many places on the part have the size and nothing said which is meant, so it
    /// went on one of them: lay the print on the part, or measure the row on its faces.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub one_of: Option<u32>,
    /// Set when the row was kept as an OK'd note instead of a dimension: why, in shop words
    /// (`dimension` is then empty, and `model_mm` 0 when the model had no size for it).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kept_as_note: Option<String>,
}

/// `print.rows`: the prints put on the model and every balloon of each, as the list a person
/// goes down to accept or leave off rows.
#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(deny_unknown_fields)]
pub struct PrintRowsParams {
    /// Only the print on this annotation plane.
    #[serde(default)]
    pub plane: Option<u64>,
}

/// What `print.rows` lists.
#[derive(Debug, Serialize, JsonSchema)]
pub struct PrintRows {
    pub prints: Vec<PrintListed>,
}

/// One print put on the model.
#[derive(Debug, Serialize, JsonSchema)]
pub struct PrintListed {
    /// Its annotation plane (what `print.accept` and `print.leave_off` take) and that plane's name.
    pub plane: u64,
    pub name: String,
    pub part: String,
    pub revision: Option<String>,
    pub file: String,
    /// The PDF's SHA-256 as it was read, so a screen showing a scan row's crop checks it has
    /// the same file.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    /// The units it was read in, `in` or `mm`, and how they were told: `given`, `bracketed`,
    /// `note`, `model` or `default` (as `print.match`). Absent on a print read before they were kept.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(with = "Option<String>")]
    pub units: Option<PrintUnits>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(with = "Option<String>")]
    pub units_from: Option<UnitsFrom>,
    pub rows: Vec<PrintRowListed>,
    /// The print's words that call out nothing on the part: its title block and tables, revision
    /// flags, part labels. They have no balloon.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub aside: Vec<PrintAsideListed>,
    /// How many rows "Accept all" would take now.
    pub confirmed: usize,
    /// The print's zero, when it prints a 0 and two or more of the dimensions counted from it (three from a hole) agree
    /// on one place on the part (on any axis).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub zero: Option<PrintZeroListed>,
}

/// A text of the print that is no callout: its words, what it belongs to (`title_block`, `table`,
/// `revision`, `label`), its page from 1 and its box there as page fractions from the top-left.
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct PrintAsideListed {
    pub text: String,
    #[schemars(with = "String")]
    pub from: AsideFrom,
    pub page: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub area: Option<[f64; 4]>,
    /// A person said it is a dimension (`print.count_in`): it gets its balloon when the print is
    /// read again.
    pub counted_in: bool,
}

/// `print.count_in`: a text of the print's title block, tables or labels that is a dimension.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(deny_unknown_fields)]
pub struct PrintCountInParams {
    /// The print's annotation plane.
    pub plane: u64,
    /// Its place in the print's `aside` list of `print.rows`, from 0.
    pub index: usize,
    /// Its words there, so a list read before the print changed can't name another.
    pub text: String,
}

/// What `print.count_in` did.
#[derive(Debug, Serialize, JsonSchema)]
pub struct PrintCountedIn {
    /// The texts of this print that get a balloon when it is read again.
    pub counted_in: Vec<String>,
}

/// Where a print's zero is on the model: on each model axis the face or the hole's center its ordinates are
/// measured from (null where none is found), and how far the part moves to put it on the origin.
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct PrintZeroListed {
    pub zero_mm: [Option<f64>; 3],
    /// The diameter each zero is the center of; null at a flat face.
    pub round_mm: [Option<f64>; 3],
    /// Two places two of the print's rows count from, where they differ: no zero there then.
    pub differ_mm: [Option<[f64; 2]>; 3],
    pub move_mm: [f64; 3],
    /// The model's origin is already the print's zero.
    pub at_origin: bool,
}

/// `print.zero_move`: the part moved so the print's zero is the model's origin.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(deny_unknown_fields)]
pub struct PrintZeroParams {
    /// The print's annotation plane.
    pub plane: u64,
}

/// What `print.zero_move` did.
#[derive(Debug, Serialize, JsonSchema)]
pub struct PrintZeroMoved {
    /// How far the part moved, mm.
    pub moved_mm: [f64; 3],
    /// The same, inches.
    pub moved_in: [f64; 3],
    /// The diameter the print's zero was the center of, on each axis; null at a flat face.
    pub round_mm: [Option<f64>; 3],
    /// The bodies moved.
    pub bodies: Vec<String>,
    /// The model's other bodies, left where they were.
    pub left_in_place: Vec<String>,
    /// The setups carried with the part: their zero, stock and fixtures moved, their toolpaths out
    /// of date until generated again.
    pub setups: Vec<String>,
    /// The setups on other parts, left exactly as they were.
    pub setups_left: Vec<String>,
    /// Bodies a carried setup and a setup left in place both name (a shared fixture): not moved.
    pub shared: Vec<String>,
}

/// One balloon.
#[derive(Debug, Serialize, JsonSchema)]
pub struct PrintRowListed {
    pub number: u32,
    /// The callout as printed.
    pub text: String,
    /// The unit it was read in, `in` or `mm`, when not the print's: accepted or left off before
    /// the print was read again in the other unit.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(with = "Option<String>")]
    pub read_in: Option<PrintUnits>,
    /// `waiting` (a note on the model), `accepted`, `left_off` (a person's choice) or
    /// `not_on_model` (with `why`).
    pub state: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
    /// The feature list's kind and the match's word (`matched`, `several`, `outside`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    /// The print's value and limits (signed deviations), model mm (degrees for an angle).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub print_mm: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub upper_mm: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lower_mm: Option<f64>,
    /// Whether the model was searched for it: `found` (see `sizes`), `not_found`, `not_looked_for`
    /// (a note, a GD&T frame or a finish, which are never matched) or `read_again` (a chamfer read
    /// by a build that didn't look for them). None for a row kept by an older build.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub looked: Option<String>,
    /// The print shows no diameter sign on a size taken for a diameter: it may be a distance.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub no_sign: bool,
    /// What accepting it with a tolerance makes: a dimension on the model, else its OK'd note.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub makes_dimension: bool,
    /// How many places the print calls out (1 when it gives no number).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub count: Option<u32>,
    /// How many places of the model have the first of `sizes`: holes and chamfers only.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub places: Option<u32>,
    /// The print says TYP and gives no number: a person has to say how many (`print.places`) before
    /// it can be accepted.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub asks_count: bool,
    /// Each place of a callout that covers several, once how many is known and the model has as
    /// many: 24.1 to 24.4.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub places_listed: Vec<PrintPlaceListed>,
    /// `print`, `title_block` or `typed`, when it has a tolerance.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tolerance_from: Option<String>,
    /// A tolerance the print gives it that its limits don't hold, as printed: "Accept all" leaves it
    /// for a person to check.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tolerance_left: Option<String>,
    /// The sizes of the model it could be, best first: `{what, model_mm, faces: [{body, index}]}`.
    pub sizes: Vec<PrintSizeListed>,
    /// Whether "Accept all" takes it.
    pub confirmed: bool,
    /// Read from a scan's picture: accepted one at a time, looking at `crop`.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub scan: bool,
    /// Its page on the print, from 1.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub page: Option<u32>,
    /// Its box on that page, shares of the sheet as viewed from the top left: `[left, top,
    /// right, bottom]` (where its tag goes on the print).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub area: Option<[f64; 4]>,
    /// A scan row's crop: the picture on its page and the pixels `[x0, y0, x1, y1]`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub crop: Option<PrintCropListed>,
    /// Why a scan row has no crop (it can't be accepted then).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub no_crop: Option<String>,
    /// The op the feature list writes for it (a person's pick, else the suggestion).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub suggested_op: Option<PrintOpListed>,
    /// A person's pick: a setup id or `final`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub check_op: Option<String>,
    /// Checked at final inspection (picked).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub final_inspection: bool,
    /// Accepted as an OK'd note, not a dimension: it has no model value and no in/out verdict.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub kept_as_note: bool,
    /// An accepted dimension on one of this many places with its size, when nothing said which.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub one_of: Option<u32>,
    /// With the print laid on the part: whether one of the views laid there shows its callout.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub on_view: Option<bool>,
    /// A sentence of the print on no view laid on the part (a weld or paint note): nothing on the part
    /// is asked of it.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub general_note: bool,
    /// Where a person dragged its words to on the part, model mm.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub words_at: Option<[f64; 3]>,
    /// The face a person pointed its note at ("Point at face").
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pointed: Option<PrintFaceListed>,
}

/// A scan row's crop.
#[derive(Debug, Serialize, JsonSchema)]
pub struct PrintCropListed {
    pub picture: u32,
    pub rect_px: [f64; 4],
}

/// One size of the model a row could be.
#[derive(Debug, Serialize, JsonSchema)]
pub struct PrintSizeListed {
    pub what: String,
    pub model_mm: f64,
    /// Which way a distance between two round faces was measured: `straight` between their centers,
    /// or `x`, `y` or `z` along that model axis. None where the ways give one size.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub how: Option<String>,
    /// Another way to read the same faces that is inside the print's limits too.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub also: Option<PrintAlsoFits>,
    pub faces: Vec<PrintFaceListed>,
}

/// Another size of the same faces inside the print's limits: a person says which the print means.
#[derive(Debug, Serialize, JsonSchema)]
pub struct PrintAlsoFits {
    /// `straight`, `x`, `y` or `z`, or `leg` for a chamfer's other leg.
    pub how: String,
    pub model_mm: f64,
}

/// A face by body name and index.
#[derive(Debug, Serialize, JsonSchema)]
pub struct PrintFaceListed {
    pub body: String,
    pub index: usize,
}

/// `print.measure_faces`: a row's size taken off the faces a person picks.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(deny_unknown_fields)]
pub struct PrintMeasureFacesParams {
    /// The print's annotation plane.
    pub plane: u64,
    /// The balloon number.
    pub row: u32,
    /// The two faces it is measured between, or the one round or chamfer face it is the size of.
    #[serde(default)]
    pub faces: Vec<PrintFacePick>,
    /// The edges a distance is measured to, in place of a face.
    #[serde(default)]
    pub edges: Vec<PrintFacePick>,
}

/// What `print.measure_faces` found.
#[derive(Debug, Serialize, JsonSchema)]
pub struct PrintMeasuredFaces {
    pub number: u32,
    /// `distance`, `hole_to_face`, `hole_spacing`, `outline` (to an edge or a round end's outermost point), `diameter`, `radius`, `angle` or `chamfer`.
    pub what: String,
    /// The model's size, mm (degrees for an angle), and the print's.
    pub model_mm: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub print_mm: Option<f64>,
    /// `matched` (inside the print's limits, or it gives none) or `outside`.
    pub status: String,
    /// Whether accepting it makes a dimension, else its OK'd note.
    pub makes_dimension: bool,
    /// As on a row's sizes: which way two round faces were measured, and another way inside the
    /// print's limits too.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub how: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub also: Option<PrintAlsoFits>,
}

/// One place of a callout that covers several.
#[derive(Debug, Serialize, JsonSchema)]
pub struct PrintPlaceListed {
    /// Its number on the model, `24.3`: the balloon's, then its own, which never changes.
    pub label: String,
    pub sub: u32,
    /// A point on it for its tag, model mm, and the way that point faces.
    pub at: [f64; 3],
    pub out: [f64; 3],
    pub faces: Vec<PrintFaceListed>,
}

/// `print.places`: how many places a callout covers, where the print says TYP and gives no number.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(deny_unknown_fields)]
pub struct PrintPlacesParams {
    /// The print's annotation plane.
    pub plane: u64,
    /// The balloon number.
    pub row: u32,
    /// How many places, from 1.
    pub count: u32,
}

/// What `print.places` did.
#[derive(Debug, Serialize, JsonSchema)]
pub struct PrintPlacesSet {
    pub number: u32,
    pub count: u32,
    /// How many places have a sub-number now: `count`, or 0 when it is one or the model has a
    /// different number of its size.
    pub places: usize,
    /// How many places of the model have its size, when it is on one feature each.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub on_model: Option<usize>,
}

/// `print.leave_off`: rows a person leaves off the model ("Leave off").
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(deny_unknown_fields)]
pub struct PrintLeaveOffParams {
    /// The print's annotation plane.
    pub plane: u64,
    /// The balloon numbers.
    pub rows: Vec<u32>,
}

/// `print.note_face`: a row's note pointed at a face a person picked ("Point at face").
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(deny_unknown_fields)]
pub struct PrintNoteFaceParams {
    /// The print's annotation plane.
    pub plane: u64,
    /// The balloon number.
    pub row: u32,
    /// The face: its body and index.
    pub face: PrintFacePick,
}

/// A face a person picked.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(deny_unknown_fields)]
pub struct PrintFacePick {
    pub body: String,
    pub index: usize,
}

/// What `print.note_face` did: the row's note and where it now sits, model mm.
#[derive(Debug, Serialize, JsonSchema)]
pub struct PrintNoteFaced {
    pub number: u32,
    pub note: u64,
    pub anchor: [f64; 3],
}

/// `print.move_words`: a callout's words put where a person dragged them.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(deny_unknown_fields)]
pub struct PrintMoveWordsParams {
    /// The print's annotation plane.
    pub plane: u64,
    /// The balloon numbers (default: every row, to put them all back).
    #[serde(default)]
    pub rows: Vec<u32>,
    /// The middle of the words, model mm (one row only); left out, they go back to where the app
    /// puts them.
    #[serde(default)]
    pub at: Option<[f64; 3]>,
}

/// What `print.move_words` did.
#[derive(Debug, Serialize, JsonSchema)]
pub struct PrintMovedWords {
    /// The rows whose words stand somewhere else now.
    pub moved: Vec<u32>,
}

/// What `print.leave_off` did.
#[derive(Debug, Serialize, JsonSchema)]
pub struct PrintLeftOffRows {
    /// The rows now left off (their notes taken away).
    pub left_off: Vec<u32>,
    /// Rows not changed, with why (already accepted, not a row).
    pub left: Vec<PrintLeftOff>,
}

/// `print.read`: the print PDF read in the app and put on the model.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(deny_unknown_fields)]
pub struct PrintReadParams {
    /// The print PDF (read only).
    pub path: String,
    /// The part number (default: from the file name `<part>_Rev_<rev>.pdf`).
    #[serde(default)]
    pub part: Option<String>,
    /// The revision (default: from the file name).
    #[serde(default)]
    pub revision: Option<String>,
    /// The part's name.
    #[serde(default)]
    pub name: Option<String>,
    /// `in` or `mm` (default: read from the print, else inch).
    #[serde(default)]
    pub units: Option<String>,
    /// The bodies the print is of (default: every solid body).
    #[serde(default)]
    pub bodies: Option<Vec<String>>,
    /// A spans file for the print's scanned pages (`{"spans": [{page, picture?, text, box_px,
    /// turned?, callout?}]}`, as `solidcraft-cli print-callouts --scan-spans` reads): the text read
    /// off each scanned page's picture. Rows from it are marked as read from a scan.
    #[serde(default)]
    pub scan_spans: Option<String>,
}

/// What `print.read` did.
#[derive(Debug, Serialize, JsonSchema)]
pub struct PrintRead {
    /// The print's file name (no folder), part number and revision.
    pub file: String,
    pub part: String,
    pub revision: Option<String>,
    /// How many callouts were read off the print.
    pub callouts_read: usize,
    /// Pages that are scanned pictures with no text: not read here.
    pub scan_pages: Vec<u32>,
    /// The print's annotation plane and its name, as `print.to_model` gives them.
    pub plane: u64,
    pub plane_name: String,
    /// Rows put on the model as notes waiting for a person, and rows that could not be.
    pub notes: usize,
    pub left_off: usize,
    /// The design had this part and revision from another print file.
    pub changed_print: bool,
}

/// `print.find`: where ProShop keeps the part's approved print.
#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(deny_unknown_fields)]
pub struct PrintFindParams {
    /// The part number (default: the job's, else the part folder the design is saved in).
    #[serde(default)]
    pub part: Option<String>,
    /// The revision wanted (default: the job's).
    #[serde(default)]
    pub revision: Option<String>,
    /// The folder holding the customers' part folders (the shop's, from Preferences); none: only
    /// the job's and the design's folders are looked in.
    #[serde(default)]
    pub customers_folder: Option<String>,
}

/// What `print.find` found.
#[derive(Debug, Clone, Default, Serialize, JsonSchema)]
pub struct PrintFound {
    /// The print to read, when one was settled on.
    pub path: Option<String>,
    /// How: `revision` (the job's), `newest` (the newest revision) or `only` (the only PDF).
    pub how: Option<String>,
    pub part: Option<String>,
    pub revision: Option<String>,
    /// The part's approved prints folder, when found.
    pub folder: Option<String>,
    /// The prints a person picks from when none was settled on.
    pub choices: Vec<String>,
    /// Why none was found, why the job's revision was not taken, or that a newer print than the
    /// one picked may be in a folder that wasn't seen.
    pub why: Option<String>,
    /// The folders that didn't answer: a print in one of them would not have been seen.
    pub unread: Vec<String>,
}

/// `print.features.save`: the print's feature list written as a file for ProShop.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(deny_unknown_fields)]
pub struct PrintFeaturesSaveParams {
    /// The print's annotation plane.
    pub plane: u64,
    /// The folder to write in (default: the job's sheet folder, else the design's folder).
    #[serde(default)]
    pub folder: Option<String>,
    /// Replace a list already there.
    #[serde(default)]
    pub overwrite: bool,
}

/// What `print.features.save` wrote.
#[derive(Debug, Serialize, JsonSchema)]
pub struct PrintFeaturesSaved {
    /// The file written.
    pub path: String,
    /// When, UTC (the file's `created`).
    pub saved_at: Option<String>,
    /// The print's balloons.
    pub rows: usize,
    /// The rows written (all but those left off, and any read before the list was kept).
    pub written: usize,
    /// Rows left off on the print card, not written.
    pub left_off: usize,
    /// Rows written with no op that checks them.
    pub without_op: usize,
    /// The list's warnings, as written in it.
    pub warnings: Vec<String>,
    /// The design's file name, when it has been saved.
    pub design: Option<String>,
    /// When the design file was last saved, UTC.
    pub design_saved_at: Option<String>,
}

/// `print.check_op`: the op a person picks to check a row.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(deny_unknown_fields)]
pub struct PrintCheckOpParams {
    /// The print's annotation plane.
    pub plane: u64,
    /// The row's balloon number.
    pub row: u32,
    /// A setup id, `final` (final inspection), or null to go back to the suggestion.
    #[serde(default)]
    pub op: Option<String>,
}

/// What `print.check_op` stored, and the op the list now writes for the row.
#[derive(Debug, Serialize, JsonSchema)]
pub struct PrintCheckOpSet {
    pub row: u32,
    /// The pick stored: a setup id, `final`, or null.
    pub check_op: Option<String>,
    /// The op the feature list writes for it.
    pub op: Option<PrintOpListed>,
    /// Checked at final inspection.
    pub final_inspection: bool,
}

/// An op that checks a print row.
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct PrintOpListed {
    /// The setup's id.
    pub setup: String,
    /// The ProShop op number, as the setup sheet takes it.
    pub op_number: Option<u32>,
    /// How it is said: `OP50`, else the setup's name.
    pub words: String,
    /// How it was found: `picked`, `cut` (the last setup whose operations cut the row's faces) or
    /// `holds` (the only setup holding the part).
    pub how: String,
}

/// `print.tagged_copy`'s input.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(deny_unknown_fields)]
pub struct PrintTaggedCopyParams {
    /// The print's annotation plane.
    pub plane: u64,
    /// The print PDF the list was read from (it must be the same bytes).
    pub pdf: String,
    /// The new file to write; never an existing file, never in an `Approved_Prints` folder.
    pub out: String,
}

/// What `print.tagged_copy` wrote.
#[derive(Debug, Serialize, JsonSchema)]
pub struct PrintTaggedCopy {
    /// The file written.
    pub file: String,
    /// How many tags were drawn.
    pub drawn: usize,
    /// Why a row has no tag, one line each.
    pub skipped: Vec<String>,
}

/// `print.lay_views`'s input.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(deny_unknown_fields)]
pub struct PrintLayViewsParams {
    /// The print's annotation plane.
    pub plane: u64,
    /// The print PDF the list was read from (it must be the same bytes).
    pub pdf: String,
    /// How far off the part the views stand, mm: 0 lays them right on it. The default is where the
    /// print's views stand now, else 0.
    #[serde(default)]
    pub stand_off_mm: Option<f64>,
    /// The bodies the print is of (default: every solid shown).
    #[serde(default)]
    pub bodies: Option<Vec<String>>,
}

/// What `print.lay_views` laid on the part.
#[derive(Debug, Serialize, JsonSchema)]
pub struct PrintViewsLaid {
    pub views: Vec<PrintLaidView>,
    /// Why a page or a view stays on the sheet, one line each.
    pub left: Vec<String>,
    /// How many views laid before came off.
    pub replaced: usize,
    /// Another print's views (an older revision's) on the same sides, now switched off: the side
    /// and the print, one line each.
    pub switched_off: Vec<String>,
}

/// A view of the print on a side of the part.
#[derive(Debug, Serialize, JsonSchema)]
pub struct PrintLaidView {
    /// The canvas showing it.
    pub canvas: u64,
    pub name: String,
    /// `front`, `back`, `top`, `bottom`, `right` or `left`.
    pub side: String,
    /// The print's page, from 1.
    pub page: u32,
    /// Its scale on the print: 0.5 for 1:2.
    pub scale: f64,
    /// The share of the part's visible lines from that side the print draws there, 0 to 1.
    pub fit: f64,
    /// Whether it shows (a side shown by an earlier page is laid, but off).
    pub shown: bool,
}

/// `print.edit_views`'s input.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(deny_unknown_fields)]
pub struct PrintEditViewsParams {
    /// The print's annotation plane.
    pub plane: u64,
    /// The views to change, by canvas (default: all of the print's).
    #[serde(default)]
    pub canvases: Option<Vec<u64>>,
    /// How far off the part they stand, mm: 0 is right on it.
    #[serde(default)]
    pub stand_off_mm: Option<f64>,
    #[serde(default)]
    pub visible: Option<bool>,
    /// Take them off the part.
    #[serde(default)]
    pub remove: Option<bool>,
    /// Show all of the print's lines (true), or only what the model doesn't show itself, each
    /// matched callout on the face it is for (false, how they are laid). For the whole print.
    #[serde(default)]
    pub print_lines: Option<bool>,
}

/// What `print.edit_views` changed.
#[derive(Debug, Serialize, JsonSchema)]
pub struct PrintViewsEdited {
    /// How many views were changed.
    pub views: usize,
    /// How many came off.
    pub removed: usize,
}

/// `print.laid_rows`'s input.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(deny_unknown_fields)]
pub struct PrintLaidRowsParams {
    /// The print's annotation plane.
    pub plane: u64,
}

/// Each dimension of a print by today's matching and settled together with its view's others.
#[derive(Debug, Serialize, JsonSchema)]
pub struct PrintSettled {
    pub rows: Vec<PrintSettledRow>,
    /// How many rows today's matching puts somewhere, and how many settling them together does.
    pub today: usize,
    pub together: usize,
    /// How many rows there are for each `why`.
    pub reasons: std::collections::BTreeMap<String, usize>,
    /// Rows of different sizes that settling together puts at one place of one view.
    pub sharing: Vec<Vec<u32>>,
    /// The places the rows name.
    pub places: Vec<PrintPlaceSaid>,
}

/// One dimension both ways.
#[derive(Debug, Serialize, JsonSchema)]
pub struct PrintSettledRow {
    /// The balloon number.
    pub number: u32,
    pub text: String,
    /// The match's word: `matched`, `several` or `outside`.
    pub status: String,
    /// The places today's matching puts it at; none where it waits for a person.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub today: Vec<u32>,
    /// How many places the print calls out ("4X"), where that is more than one: `together` may have
    /// fewer.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub count: Option<u32>,
    /// The places it has settled together with the others; none where it waits.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub together: Vec<u32>,
    /// Why it is there, or why it waits.
    pub why: String,
    /// What a person checks on it whatever its place is, so Accept all leaves it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub person: Option<String>,
    /// Where it waits: the places it could be for, a likely one first.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub left: Vec<u32>,
    /// The dimensions it clashes with, its own number with them.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub with: Vec<u32>,
    /// Where it waits for its place: its own lines on its view. Here and in `seen` a point is across
    /// and up from the middle of its words, in the height of its letters.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub lines: Vec<[[f64; 2]; 2]>,
    /// Where the places `left` that are lengths are on that view.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub seen: Vec<PrintPlaceSeen>,
}

/// A place a dimension could be for, on the dimension's own view.
#[derive(Debug, Serialize, JsonSchema)]
pub struct PrintPlaceSeen {
    /// Its number in `places`.
    pub place: u32,
    /// Its two ends, the points of them nearest to the dimension's words.
    pub ends: [[f64; 2]; 2],
    /// The view counts its sizes from one of them.
    pub at_zero: bool,
}

/// A place on the part, mm.
#[derive(Debug, Serialize, JsonSchema)]
pub struct PrintPlaceSaid {
    pub number: u32,
    /// `length` or `round`.
    pub what: String,
    /// The length, or the diameter.
    pub size: f64,
    /// The way a length goes, or a round's axis.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub along: Option<[f64; 3]>,
    /// Where a length starts and ends along that way.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub from: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub to: Option<f64>,
    /// The middle of a round.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub center: Option<[f64; 3]>,
}

/// Where the print's callouts landed over the part.
#[derive(Debug, Serialize, JsonSchema)]
pub struct PrintLaidRows {
    pub rows: Vec<PrintLaidRow>,
}

/// One callout over the part.
#[derive(Debug, Serialize, JsonSchema)]
pub struct PrintLaidRow {
    /// The balloon number.
    pub number: u32,
    /// The view (canvas) it is on.
    pub canvas: u64,
    /// Whether that view shows.
    pub shown: bool,
    /// The callout's box in the model, mm: lower left, lower right, upper right, upper left as read.
    pub corners: [[f64; 3]; 4],
    /// Where it goes on the faces it is for, one place a side it can be read from; none when the
    /// view's picture shows it.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub on_faces: Vec<PrintFacePlace>,
    /// The faces of the model it is for, as they are numbered now.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub faces: Vec<PrintFaceListed>,
    /// On a section, the way the distance it gives runs in the model, when every place of that size
    /// says the same.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub runs: Option<[f64; 3]>,
    /// The other ends of its numbered places that have one to be tagged at (holes through).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub far_ends: Vec<PrintFarEnd>,
}

/// The end of a numbered place away from the one it is listed at.
#[derive(Debug, Serialize, JsonSchema)]
pub struct PrintFarEnd {
    /// The place's sub-number, from 1.
    pub sub: u32,
    /// The middle of that end, in the model, mm.
    pub at: [f64; 3],
}

/// A callout on the face it is for, as read from one side. Places are in the model, mm.
#[derive(Debug, Serialize, JsonSchema)]
pub struct PrintFacePlace {
    /// The unit directions the print reads along there.
    pub right: [f64; 3],
    pub up: [f64; 3],
    /// The middle of the callout's box, and its size across and up.
    pub middle: [f64; 3],
    pub wide: f64,
    pub high: f64,
    /// Its leader, extension and dimension lines, and center marks.
    pub lines: Vec<Vec<[f64; 3]>>,
    /// Its arrows: the tip, and a point its line comes from.
    pub arrows: Vec<[[f64; 3]; 2]>,
    /// Points just off each thing it measures. It is in sight when one of each is.
    pub seen: Vec<Vec<[f64; 3]>>,
}
