//! The customer prints whose callouts were put on the model (`print.to_model`), saved beside the
//! machining program as `manufacture.prints`: for each print its key (part, revision, the file's
//! SHA-256), the annotation plane holding its notes, and per balloon number the note that stands
//! for an unaccepted row, the annotation an accepted one became, and where its tolerance came from
//! (cam-plan "Print callouts onto the model"; Vera's rules on #555).
//!
//! Notes and annotations are named by id only. An id the design no longer has (deleted by hand,
//! undone) means "not on the model": readers never fail on it. Nothing in CAM reads these notes.
use serde::{Deserialize, Serialize};
use solidcraft_cam_sheet::features::{Feature, PrintUnits};

/// Most prints one design keeps, and most rows one print keeps (bounds hostile input).
pub const MAX_PRINTS: usize = 64;
pub const MAX_PRINT_ROWS: usize = 2000;
/// Longest part, revision, file or SHA-256 text kept.
pub const MAX_PRINT_TEXT: usize = 200;
/// Most datums a kept GD&T row names.
pub const MAX_GDT_DATUMS: usize = 8;

/// One print put on the model.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PrintRecord {
    /// The part number the print is of.
    pub part: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<String>,
    /// The print file's name as read (no folder), and its SHA-256 when known: a different
    /// SHA-256 for the same part and revision is a changed print, with a plane of its own.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub file: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    /// The annotation plane holding its notes (and, once accepted, its annotations).
    pub plane: u64,
    /// Planes made for accepted sizes the print plane does not see (a hole seen from the top).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub views: Vec<PrintView>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rows: Vec<PrintRow>,
    /// The print's own units, which the rows' `listed` numbers are in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub units: Option<PrintUnits>,
    /// The print's views laid over the model (`print.lay_views`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub laid: Vec<LaidView>,
    /// Those views show all of the print's lines, as flat pictures. Off, each matched callout is
    /// drawn on the face it is for, and only what the match does not cover is shown of the picture.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub print_lines: bool,
    /// How those units were told.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub units_from: Option<UnitsFrom>,
    /// The rows of ordinate dimensions read on the print, each counted from a printed 0. None: the
    /// print has no zero (or was read before these were kept).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ordinates: Vec<PrintOrdinates>,
    /// The print's words that call out nothing on the part, kept to be found: no balloon, no note
    /// on the model and no line on the feature list.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub aside: Vec<PrintAside>,
    /// Those of them a person said are dimensions of the part (`print.count_in`): the print read
    /// again gives each a balloon.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub counted_in: Vec<PrintAside>,
}

/// A text of the print that is no callout.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PrintAside {
    pub text: String,
    #[serde(default)]
    pub from: AsideFrom,
    /// The print's page, from 1, and its box there as page fractions from the top-left.
    pub page: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub area: Option<[f64; 4]>,
}

/// What a text of the print that is no callout belongs to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AsideFrom {
    TitleBlock,
    /// A table on the sheet: weld sizes, a parts list.
    Table,
    /// A revision's flag beside what it changed.
    Revision,
    /// The number of a part or a piece beside its view, or a mark with no letter or number.
    Label,
    /// A word a newer build saved.
    #[default]
    #[serde(other)]
    Unknown,
}

/// Most such texts one print keeps.
pub const MAX_ASIDE: usize = 300;

/// One row of ordinate dimensions: the balloons on either side of its printed 0, nearest first.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PrintOrdinates {
    /// Left of the 0 on the page, or below it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub before: Vec<u32>,
    /// Right of the 0 on the page, or above it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub after: Vec<u32>,
}

/// Most rows of ordinate dimensions one print keeps.
pub const MAX_ORDINATES: usize = 64;

/// How a print's units were told.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UnitsFrom {
    /// A person said.
    Given,
    /// Its values carry the other unit in brackets.
    Bracketed,
    /// Its notes name the unit.
    Note,
    /// It doesn't say, and the model's sizes fit in mm.
    Model,
    /// It doesn't say: inches.
    Default,
    /// A word a newer build saved: as when nothing was kept.
    #[serde(other)]
    Unknown,
}

/// One view of the print laid over the side of the model it shows, as a canvas: the piece of the
/// sheet it was cut from, so a row's place on the print has a place on the model. The canvas
/// holds the size and place; one the design no longer has means the view was taken off.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LaidView {
    pub canvas: u64,
    /// `front`, `back`, `top`, `bottom`, `right` or `left`.
    pub side: String,
    /// The print's page, from 1.
    pub page: u32,
    /// The piece cut from it, as page fractions from the top-left (as [`PrintRow::area`] is).
    pub area: [f64; 4],
    /// The texts on it and their leaders, so the picture can show some of them without the rest of
    /// the view's lines. None: laid before these were kept, and shown whole.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub texts: Option<Vec<LaidText>>,
}

/// Most views of one print laid over the model.
pub const MAX_LAID: usize = 24;

/// A text on a laid view, with its leader and frame.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LaidText {
    /// The balloon it belongs to; none for a word that is no callout.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub number: Option<u32>,
    /// The strips of the picture it covers: `[x0, y0, x1, y1, reach]`, the ends as fractions of the
    /// picture from its top-left and the reach to each side as one of its width.
    pub strips: Vec<[f64; 5]>,
}

/// Most texts kept of one laid view, and strips of one text.
pub const MAX_LAID_TEXTS: usize = 1_000;
pub const MAX_TEXT_STRIPS: usize = 48;

/// One balloon of a print, as it stands on the model.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PrintRow {
    /// The feature list's balloon number (`F<n>`).
    pub number: u32,
    /// The note standing for it while not accepted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<u64>,
    /// What it became once accepted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub annotation: Option<PrintAnnotation>,
    /// Where its tolerance comes from, when it has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tolerance_from: Option<ToleranceFrom>,
    /// A person accepted it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub accepted: bool,
    /// What the match found on the model for it, kept so it can be accepted later.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<PrintSize>,
    /// The callout as printed (`2X Ø.394 THRU`), for the list a person goes down.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub text: String,
    /// A person chose to leave it off the model ("Leave off"): no note, and a rerun leaves it off.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub left_off: bool,
    /// Why it is not on the model at all, when it never was (a note on the print, nothing matched).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
    /// Read from a scan's picture, not the print's text: never in "Accept all", and accepted only
    /// with its crop of the print to look at.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub scan: bool,
    /// Where it sits on the print: its page (from 1) and box as page fractions from the top-left.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub area: Option<[f64; 4]>,
    /// A scan row's crop: the picture on its page it was read off and the pixels to show. The
    /// picture itself is never kept: it is cut again from the print when shown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub crop: Option<PrintCrop>,
    /// Why a scan row has no crop.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub no_crop: Option<String>,
    /// The op a person picked to check it on the feature list (`print.check_op`). A pick always
    /// wins over the suggested op; a setup id the design no longer has reads as no pick, with a
    /// warning naming it, never an error.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub check_op: Option<CheckOp>,
    /// The face a person pointed the row's note at ("Point at face", `print.note_face`): its note
    /// sits on that face, and a rerun of `print.to_model` keeps it there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pointed: Option<PrintFace>,
    /// The row as the feature list wrote it when the print was read (`solidcraft-feature-list`
    /// v1, numbers in the record's `units`), kept so the list can be written again from the model
    /// with what a person decided since. Only what was read: acceptance, the op and the model's
    /// value are filled in when the list is saved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub listed: Option<Box<Feature>>,
    /// The units `listed` is in when they are not the record's: a row accepted or left off before
    /// the print was read again in the other unit (Verify Vera, 2026-12-23).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub listed_units: Option<PrintUnits>,
    /// Whether the print shows a diameter sign on it (a hole callout counts as one). `false`: a plain
    /// number taken for a diameter because a round size is what it is nearest, so it may be a
    /// distance. None on a row read before it was kept.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diameter_sign: Option<bool>,
    /// How many places a person said it covers, where the print says TYP and gives no number.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub count_said: Option<u32>,
    /// The places on the model of a callout that covers several: 24.1 to 24.4 for the four of a
    /// 4X balloon 24 (George, 2026-12-24). Empty while how many is not known, and when the model
    /// has more or fewer than the print calls out.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub places: Vec<PrintPlace>,
    /// How many places have its size, when neither the print nor a person said which is meant: an
    /// accepted dimension went on one of them, and Accept all left one not accepted for that.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub one_of: Option<u32>,
    /// Where a person dragged the middle of its words to, model mm. None where the app puts them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub words_at: Option<[f64; 3]>,
}

/// One place of a callout that covers several.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PrintPlace {
    /// Its sub-number, from 1: 3 is 24.3. A place keeps it for good; 0 on a size's own places,
    /// which are not numbered yet.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub sub: u32,
    /// A point on the feature for its tag (a hole's centre at its open end), model mm.
    pub at: [f64; 3],
    /// The way that point faces: a unit direction out of the material, or out of the hole.
    pub out: [f64; 3],
    /// Its faces.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub faces: Vec<PrintFace>,
}

/// Whether a callout says TYP or TYPICAL.
pub fn says_typical(text: &str) -> bool {
    text.split(|c: char| !c.is_alphanumeric()).any(|w| w.eq_ignore_ascii_case("TYP") || w.eq_ignore_ascii_case("TYPICAL"))
}

const MM_PER_INCH: f64 = 25.4;
/// The most decimal places a tolerance is written out to.
const MOST_PLACES: usize = 5;

/// A callout's words without the side of the paper it is for: `FARSIDE`, `FROM NEAR SIDE`. Words for
/// both sides stay, since they say how many places there are.
fn without_side(text: &str) -> String {
    let words: Vec<&str> = text.split_whitespace().collect();
    let bare = |w: &str| w.trim_matches(|c: char| !c.is_alphanumeric()).to_uppercase();
    let says = |w: &str| words.iter().any(|x| bare(x).starts_with(w));
    if says("BOTH") || says("EACH") || (says("NEAR") && says("FAR")) {
        return text.to_owned();
    }
    let mut kept: Vec<&str> = Vec::new();
    let mut k = 0;
    while let Some(word) = words.get(k) {
        let own = bare(word);
        let next = words.get(k + 1).map(|w| bare(w)).unwrap_or_default();
        let which = own.strip_suffix("SIDE").map(|w| w.trim_end_matches('-').to_owned()).filter(|w| !w.is_empty());
        let (which, used) = match which {
            Some(w) => (w, 1),
            None if next == "SIDE" => (own, 2),
            None => (String::new(), 0),
        };
        if used > 0 && matches!(which.as_str(), "FAR" | "NEAR" | "OPP" | "OPPOSITE" | "OTHER" | "THIS") {
            while kept.last().is_some_and(|w| matches!(bare(w).as_str(), "" | "FROM" | "ON") && !w.contains(['\u{00B1}', '+', '[', ']'])) {
                kept.pop();
            }
            k += used;
        } else {
            kept.push(word);
            k += 1;
        }
    }
    let kept = kept.join(" ");
    if kept.is_empty() { text.to_owned() } else { kept.trim_end_matches([',', ' ']).to_owned() }
}

/// The words with the callout's own tolerance after its value, and after the other unit's in
/// brackets, when they don't have it. `other` is one of the print's units in the other.
fn with_tolerance(text: &str, value: f64, [upper, lower]: [f64; 2], other: f64) -> String {
    if text.contains(['\u{00B1}', '+']) || text.contains("/-") || (upper == 0.0 && lower == 0.0) {
        return text.to_owned();
    }
    // A number of the words: where it ends, what it is and its decimal places.
    let number = |from: usize| -> Option<(usize, f64, usize)> {
        let rest = text.get(from..)?;
        let start = from + rest.find(|c: char| c.is_ascii_digit() || c == '.')?;
        let digits: &str = text.get(start..)?.split(|c: char| !(c.is_ascii_digit() || c == '.')).next()?;
        let places = digits.split_once('.').map_or(0, |(_, d)| d.len());
        Some((start + digits.len(), digits.parse().ok()?, places))
    };
    let said = |scale: f64, places: usize| {
        // In as many places as the value, or as many more as it takes to say it: a 1.25 holds +.005.
        // The print's own unit says it exactly, the other one near enough.
        let near = if (scale - 1.0).abs() < 1e-9 { 1e-6 } else { 0.05 };
        let says = |v: f64, at: usize| {
            let (full, power) = ((v * scale).abs(), f64::from(10_u32.pow(u32::try_from(at).unwrap_or(0))));
            ((full * power).round() / power - full).abs() <= near * full
        };
        let places = (places..MOST_PLACES).find(|at| says(upper, *at) && says(lower, *at)).unwrap_or(places.max(MOST_PLACES));
        let of = |v: f64| {
            let n = format!("{:.places$}", (v * scale).abs());
            n.strip_prefix('0').filter(|r| r.starts_with('.')).unwrap_or(&n).to_owned()
        };
        if (upper + lower).abs() <= 1e-9 {
            return format!(" \u{00B1}{}", of(upper.abs()));
        }
        let sign = |v: f64, zero: char| {
            if v > 0.0 {
                '+'
            } else if v < 0.0 {
                '-'
            } else {
                zero
            }
        };
        format!(" {}{}/{}{}", sign(upper, '+'), of(upper), sign(lower, '-'), of(lower))
    };
    // Where the value stands: the first number that is it (a count may come before).
    let mut from = 0;
    let (end, places) = loop {
        let Some((end, found, places)) = number(from) else { return text.to_owned() };
        if (found - value).abs() <= 1e-6 {
            break (end, places);
        }
        from = end;
    };
    let (head, tail) = text.split_at(end);
    let mut out = format!("{head}{}", said(1.0, places));
    let bracket = tail.trim_start().starts_with('[').then(|| tail.find('[')).flatten();
    match bracket.and_then(|b| number(end + b)).filter(|(_, v, _)| (v - value * other).abs() <= 0.02 * v.abs()) {
        Some((inner, _, places)) => {
            out.push_str(text.get(end..inner).unwrap_or_default());
            out.push_str(&said(other, places));
            out.push_str(text.get(inner..).unwrap_or_default());
        }
        None => out.push_str(tail),
    }
    out
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

/// Most places one callout keeps, and most faces each of them does.
pub const MAX_PLACES: usize = 64;
pub const MAX_PLACE_FACES: usize = 16;

impl PrintRow {
    /// Its words as a person is shown them: what the print says, its own tolerance always there,
    /// and no FARSIDE: a side of the paper says nothing once the callout is on the part. `units`:
    /// the print's. [`Self::text`] keeps the print's own words, for the match and the feature list.
    pub fn shown(&self, units: Option<PrintUnits>) -> String {
        use solidcraft_cam_sheet::features::FeatureKind as K;
        let listed = self.listed.as_deref();
        if listed.is_some_and(|f| matches!(f.kind, K::Note | K::Other)) {
            return self.text.clone();
        }
        let mut text = without_side(&self.text);
        // A row read before the words had it keeps it apart from them.
        if let Some(f) = listed.filter(|f| matches!(f.kind, K::Linear | K::Diameter | K::Radius))
            && let (Some(value), Some(upper), Some(lower)) = (f.nominal, f.upper, f.lower)
        {
            let inch = self.listed_units.or(units).unwrap_or(PrintUnits::Inches) == PrintUnits::Inches;
            text = with_tolerance(&text, value, [upper, lower], if inch { MM_PER_INCH } else { 1.0 / MM_PER_INCH });
        }
        text
    }

    /// A sentence of the print (a weld or paint note), not words beside something on the part.
    pub fn general_note(&self) -> bool {
        let note = self.listed.as_ref().is_some_and(|f| f.kind == solidcraft_cam_sheet::features::FeatureKind::Note);
        let word = |w: &&str| w.chars().filter(|c| c.is_alphabetic()).count() >= 3;
        note && self.pointed.is_none() && self.text.split_whitespace().filter(word).count() >= 4
    }

    /// It can't be accepted until a person says how many places it covers.
    pub fn asks_count(&self) -> bool {
        !self.accepted && self.count_unknown()
    }

    /// A tolerance the print gives it that its limits don't hold (a frame, a second ±), as printed: a
    /// person checks it.
    pub fn tolerance_left(&self) -> Option<&str> {
        self.listed.as_ref()?.tolerance_left.as_deref()
    }

    /// The print says TYP and gives no number of places, and nobody has said it.
    pub fn count_unknown(&self) -> bool {
        let one = self.listed.as_ref().map_or(1, |f| f.count).max(self.size.as_ref().map_or(1, |z| z.count)) <= 1;
        self.count_said.is_none() && one && !self.never_looked_for() && says_typical(&self.text)
    }

    /// A place's number as it is shown everywhere: 24.3, and in two digits from ten places on
    /// (24.03 to 24.16), so a list sorted by number keeps them in order (ProShop's does).
    pub fn place_label(&self, sub: u32) -> String {
        let two = self.places.len() >= 10 || self.places.iter().any(|p| p.sub >= 10);
        if two { format!("{}.{sub:02}", self.number) } else { format!("{}.{sub}", self.number) }
    }

    /// Nothing was found for it because nothing on the model is ever looked for: a note, a GD&T
    /// frame, a finish or a kind this build does not know. A size that was looked for and not
    /// found is not one of these.
    pub fn never_looked_for(&self) -> bool {
        use solidcraft_cam_sheet::features::FeatureKind;
        self.size.is_none()
            && self.listed.as_ref().is_some_and(|f| matches!(f.kind, FeatureKind::Note | FeatureKind::Gdt | FeatureKind::Finish | FeatureKind::Other))
    }
}

/// The op that checks a print row: a setup (a ProShop op) or final inspection.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CheckOp {
    Setup {
        id: String,
    },
    FinalInspection,
    /// A pick a newer build saved: read as no pick, with a warning on the feature list (Vera).
    #[serde(other)]
    Unknown,
}

/// A scan row's crop of its page's picture.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct PrintCrop {
    /// The picture's number on the page, from 1 (biggest on the sheet first).
    pub picture: u32,
    /// Pixels `[x0, y0, x1, y1]` from the picture's top-left.
    pub rect_px: [f64; 4],
}

/// An extra annotation plane of a print, facing one view.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PrintView {
    /// `top` or `right` (the print plane itself faces front); with ` step` after it, one of that
    /// view's at a step of the part, for sizes that start there.
    pub view: String,
    pub plane: u64,
}

/// Most extra planes a print keeps.
pub const MAX_PRINT_VIEWS: usize = 16;
/// Most sizes a row keeps for a person to pick from, and most faces or points each keeps.
pub const MAX_ROW_CANDIDATES: usize = 8;
pub const MAX_CANDIDATE_PARTS: usize = 16;

/// What a row's callout is, its match on the model and its limits, in model mm (degrees for an
/// angle). The limits are signed deviations from `nominal`, the print's or the title block's.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PrintSize {
    /// The feature list's kind (`diameter`, `radius`, `linear`, `angle`, `chamfer`, ...).
    pub kind: String,
    /// The match's word: `matched`, `several` or `outside`.
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nominal: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub upper: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lower: Option<f64>,
    /// How many places it applies to (2 for "2X").
    #[serde(default = "one")]
    pub count: u32,
    /// Measured between faces a person picked: reading the print again measures the same faces.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub by_hand: bool,
    /// A person picked this size of those it could be, or ticked the one the row offered: they saw
    /// it, and nothing asks which is meant again.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub picked: bool,
    /// The sizes of the model it could be, best first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub candidates: Vec<PrintCandidate>,
}

fn one() -> u32 {
    1
}

/// A size of the model a row could be: what it measures, its value, the faces it was measured on
/// (body, index, and the face's name to find a renumbered model out) and where it starts.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PrintCandidate {
    pub what: String,
    pub size: f64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub faces: Vec<PrintFace>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub at: Vec<[f64; 3]>,
    /// It is a kind of size that goes on as a dimension, but no view of the model shows this one as
    /// one: accepting it keeps the row's note. Told when the print was read.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub note_only: bool,
    /// The places that have it, where the print calls out more than one or doesn't say how many
    /// ([`PrintRow::places`] numbers them).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub places: Vec<PrintPlace>,
}

/// A model face by body name and index, with its name when it had one.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PrintFace {
    pub body: String,
    pub index: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

/// Where a row's tolerance comes from: printed beside the value, the title block's default for
/// the value's decimal places as printed, or typed by the person who accepted it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToleranceFrom {
    Print,
    TitleBlock,
    Typed,
}

/// The annotation an accepted row became: a plane's driven dimension (its constraint id), a
/// feature control frame or a datum feature (their ids), or its own note reworded as OK'd (a row
/// that can't be put on as a dimension yet, or a note on the print: never semantic PMI).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PrintAnnotation {
    Dimension {
        plane: u64,
        constraint: String,
    },
    Frame {
        id: u64,
    },
    Datum {
        id: u64,
    },
    Note {
        id: u64,
    },
    /// A kind a newer build saved: read as nothing standing on the model, so the row asks to be
    /// accepted again (Vera: a design from a newer build still opens).
    #[serde(other)]
    Unknown,
}

/// Keeps what a design read from elsewhere may hold within bounds: past [`MAX_PRINTS`] prints or
/// [`MAX_PRINT_ROWS`] rows a print are dropped, over-long text is cut, and a SHA-256 that is not
/// 64 hex digits is cleared. Returns what was changed, in words.
pub fn tidy_prints(prints: &mut Vec<PrintRecord>) -> Vec<String> {
    let mut changed = Vec::new();
    if prints.len() > MAX_PRINTS {
        changed.push(format!("{} prints past the first {MAX_PRINTS} dropped", prints.len() - MAX_PRINTS));
        prints.truncate(MAX_PRINTS);
    }
    for p in prints.iter_mut() {
        for text in [&mut p.part, &mut p.file] {
            cut(text, &mut changed);
        }
        if let Some(rev) = p.revision.as_mut() {
            cut(rev, &mut changed);
        }
        if p.sha256.as_deref().is_some_and(|h| !is_sha256(h)) {
            p.sha256 = None;
            changed.push(format!("print {}: its SHA-256 was not one, cleared", p.part));
        }
        if p.rows.len() > MAX_PRINT_ROWS {
            changed.push(format!("print {}: rows past the first {MAX_PRINT_ROWS} dropped", p.part));
            p.rows.truncate(MAX_PRINT_ROWS);
        }
        p.views.truncate(MAX_PRINT_VIEWS);
        p.laid.truncate(MAX_LAID);
        p.laid.retain(|v| v.area.iter().all(|a| (0.0..=1.0).contains(a)) && v.area[2] > v.area[0] && v.area[3] > v.area[1]);
        for v in &mut p.laid {
            cut(&mut v.side, &mut changed);
            for t in v.texts.iter_mut().flat_map(|t| {
                t.truncate(MAX_LAID_TEXTS);
                t
            }) {
                t.strips.truncate(MAX_TEXT_STRIPS);
                t.strips.retain(|s| s.iter().all(|x| (-1.0..=2.0).contains(x)));
            }
        }
        p.aside.truncate(MAX_ASIDE);
        p.counted_in.truncate(MAX_ASIDE);
        for a in p.aside.iter_mut().chain(&mut p.counted_in) {
            cut(&mut a.text, &mut changed);
            a.area = a.area.filter(|a| a.iter().all(|v| (0.0..=1.0).contains(v)));
        }
        p.ordinates.truncate(MAX_ORDINATES);
        for line in &mut p.ordinates {
            line.before.truncate(MAX_PRINT_ROWS);
            line.after.truncate(MAX_PRINT_ROWS);
        }
        for row in &mut p.rows {
            cut(&mut row.text, &mut changed);
            if let Some(why) = row.why.as_mut() {
                cut(why, &mut changed);
            }
            if let Some(why) = row.no_crop.as_mut() {
                cut(why, &mut changed);
            }
            if let Some(CheckOp::Setup { id }) = row.check_op.as_mut() {
                cut(id, &mut changed);
            }
            if row.listed.as_ref().is_some_and(|f| f.number != row.number) {
                row.listed = None;
                changed.push(format!("print {}: F{}'s print reading was for another balloon, cleared", p.part, row.number));
            }
            if let Some(f) = row.listed.as_deref_mut() {
                for text in [&mut f.nominal_text, &mut f.drawing_spec] {
                    cut(text, &mut changed);
                }
                for text in [f.tolerance_text.as_mut(), f.tolerance_left.as_mut(), f.thread.as_mut(), f.picture.as_mut()].into_iter().flatten() {
                    cut(text, &mut changed);
                }
                if let Some(g) = f.gdt.as_mut() {
                    cut(&mut g.characteristic, &mut changed);
                    g.datums.truncate(MAX_GDT_DATUMS);
                    g.datums.iter_mut().for_each(|d| cut(d, &mut changed));
                    if let Some(m) = g.modifier.as_mut() {
                        cut(m, &mut changed);
                    }
                }
                if let Some(z) = f.print.as_mut().and_then(|pl| pl.zone.as_mut()) {
                    cut(z, &mut changed);
                }
                if let Some(op) = f.operation.as_mut() {
                    cut(&mut op.setup_id, &mut changed);
                }
            }
            if row.area.is_some_and(|a| a.iter().any(|v| !(0.0..=1.0).contains(v))) {
                row.area = None;
                changed.push(format!("print {}: F{}'s place on the print was not on a page, cleared", p.part, row.number));
            }
            if row.crop.is_some_and(|c| c.rect_px.iter().any(|v| !v.is_finite())) {
                row.crop = None;
                changed.push(format!("print {}: F{}'s crop was not a box, cleared", p.part, row.number));
            }
            if let Some(f) = row.pointed.as_mut() {
                cut(&mut f.body, &mut changed);
                if let Some(n) = f.name.as_mut() {
                    cut(n, &mut changed);
                }
            }
            if let Some(PrintAnnotation::Dimension { constraint, .. }) = row.annotation.as_mut() {
                cut(constraint, &mut changed);
            }
            tidy_places(&mut row.places, &mut changed);
            if let Some(size) = row.size.as_mut() {
                cut(&mut size.kind, &mut changed);
                cut(&mut size.status, &mut changed);
                if size.candidates.len() > MAX_ROW_CANDIDATES {
                    size.candidates.truncate(MAX_ROW_CANDIDATES);
                    changed.push(format!("print {}: a row's sizes past the first {MAX_ROW_CANDIDATES} dropped", p.part));
                }
                for c in &mut size.candidates {
                    cut(&mut c.what, &mut changed);
                    c.faces.truncate(MAX_CANDIDATE_PARTS);
                    c.at.truncate(MAX_CANDIDATE_PARTS);
                    tidy_places(&mut c.places, &mut changed);
                    for f in &mut c.faces {
                        cut(&mut f.body, &mut changed);
                        if let Some(n) = f.name.as_mut() {
                            cut(n, &mut changed);
                        }
                    }
                }
            }
        }
    }
    changed
}

/// Places with a point or a direction that is not one are dropped, as are ones past the most kept.
fn tidy_places(places: &mut Vec<PrintPlace>, changed: &mut Vec<String>) {
    let had = places.len();
    places.retain(|p| p.at.iter().chain(&p.out).all(|v| v.is_finite()));
    places.truncate(MAX_PLACES);
    if places.len() < had {
        changed.push(format!("{} of a print callout's places dropped", had - places.len()));
    }
    for f in places.iter_mut().flat_map(|p| {
        p.faces.truncate(MAX_PLACE_FACES);
        p.faces.iter_mut()
    }) {
        cut(&mut f.body, changed);
        if let Some(n) = f.name.as_mut() {
            cut(n, changed);
        }
    }
}

/// Whether `h` is 64 hex digits.
pub fn is_sha256(h: &str) -> bool {
    h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit())
}

fn cut(text: &mut String, changed: &mut Vec<String>) {
    if text.chars().count() > MAX_PRINT_TEXT {
        *text = text.chars().take(MAX_PRINT_TEXT).collect();
        changed.push("a print's text was cut to its longest".to_owned());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rows_check_op_reads_back_and_an_older_row_has_none() {
        let mut row = PrintRow { number: 4, check_op: Some(CheckOp::Setup { id: "s2".into() }), ..PrintRow::default() };
        let text = serde_json::to_string(&row).expect("written");
        assert!(text.contains(r#""check_op":{"kind":"setup","id":"s2"}"#), "{text}");
        assert_eq!(serde_json::from_str::<PrintRow>(&text).expect("read"), row);
        row.check_op = Some(CheckOp::FinalInspection);
        let text = serde_json::to_string(&row).expect("written");
        assert!(text.contains(r#""check_op":{"kind":"final_inspection"}"#), "{text}");
        assert_eq!(serde_json::from_str::<PrintRow>(&text).expect("read"), row);
        let older: PrintRow = serde_json::from_str(r#"{"number":4}"#).expect("read");
        assert_eq!(older.check_op, None);
        let newer: PrintRow = serde_json::from_str(r#"{"number":4,"check_op":{"kind":"cmm"}}"#).expect("read");
        assert_eq!(newer.check_op, Some(CheckOp::Unknown));
        assert!(!serde_json::to_string(&older).expect("written").contains("check_op"));
    }

    #[test]
    fn a_prints_ordinates_read_back_and_an_older_print_has_none() {
        let ordinates = vec![PrintOrdinates { before: vec![4], after: vec![1, 2] }];
        let mut prints = vec![PrintRecord { part: "P".into(), plane: 1, ordinates: ordinates.clone(), ..PrintRecord::default() }];
        let text = serde_json::to_string(&prints[0]).expect("written");
        assert_eq!(serde_json::from_str::<PrintRecord>(&text).expect("read"), prints[0]);
        let older: PrintRecord = serde_json::from_str(r#"{"part":"P","plane":1}"#).expect("read");
        assert!(older.ordinates.is_empty());
        assert!(!serde_json::to_string(&older).expect("written").contains("ordinates"));
        assert!(tidy_prints(&mut prints).is_empty());
        assert_eq!(prints[0].ordinates, ordinates);
        prints[0].ordinates = vec![PrintOrdinates { before: Vec::new(), after: vec![1; MAX_PRINT_ROWS + 1] }; MAX_ORDINATES + 1];
        tidy_prints(&mut prints);
        assert_eq!((prints[0].ordinates.len(), prints[0].ordinates[0].after.len()), (MAX_ORDINATES, MAX_PRINT_ROWS));
    }

    #[test]
    fn a_note_annotation_reads_back_and_a_newer_kind_still_opens() {
        let row = PrintRow { number: 3, accepted: true, annotation: Some(PrintAnnotation::Note { id: 9 }), ..PrintRow::default() };
        let text = serde_json::to_string(&row).expect("written");
        assert!(text.contains(r#""annotation":{"kind":"note","id":9}"#), "{text}");
        assert_eq!(serde_json::from_str::<PrintRow>(&text).expect("read"), row);
        let newer: PrintRow = serde_json::from_str(r#"{"number":3,"accepted":true,"annotation":{"kind":"glued","id":9}}"#).expect("read");
        assert_eq!(newer.annotation, Some(PrintAnnotation::Unknown));
    }

    #[test]
    fn a_rows_print_reading_reads_back_and_is_kept_to_its_balloon() {
        let listed: Feature = serde_json::from_value(serde_json::json!({
            "number": 3, "kind": "diameter", "count": 2, "nominal_text": "2X Ø.394", "nominal": 0.394, "places": 3,
            "drawing_spec": "2X Ø.394 THRU", "status": "confirmed", "source": "text"
        }))
        .expect("a feature");
        let row = PrintRow { number: 3, listed: Some(Box::new(listed.clone())), ..PrintRow::default() };
        let (units, units_from) = (Some(PrintUnits::Inches), Some(UnitsFrom::Default));
        let record = PrintRecord { part: "P".into(), plane: 1, rows: vec![row], units, units_from, ..PrintRecord::default() };
        let text = serde_json::to_string(&record).expect("written");
        assert!(text.contains(r#""units":"in","units_from":"default""#), "{text}");
        let newer: PrintRecord = serde_json::from_str(&text.replace("\"default\"", "\"guessed\"")).expect("a newer build's word opens");
        assert_eq!(newer.units_from, Some(UnitsFrom::Unknown));
        let back: PrintRecord = serde_json::from_str(&text).expect("read");
        assert_eq!(back, record);
        let older: PrintRecord = serde_json::from_str(r#"{"part":"P","plane":1,"rows":[{"number":3}]}"#).expect("read");
        assert_eq!((older.units, older.rows[0].listed.is_none()), (None, true));
        assert_eq!(back.rows[0].tolerance_left(), None, "one saved before the field opens without it");
        // A reading for another balloon is not this row's.
        let mut wrong = vec![back];
        wrong[0].rows[0].number = 4;
        assert!(!tidy_prints(&mut wrong).is_empty());
        assert!(wrong[0].rows[0].listed.is_none());
        // Long text in it is cut, too many datums dropped.
        let mut long = listed;
        long.drawing_spec = "x".repeat(MAX_PRINT_TEXT + 1);
        long.tolerance_left = Some("x".repeat(MAX_PRINT_TEXT + 1));
        long.gdt = Some(serde_json::from_value(serde_json::json!({"characteristic": "position", "datums": vec!["A"; 20]})).expect("gdt"));
        let mut prints = vec![PrintRecord {
            part: "P".into(),
            plane: 1,
            rows: vec![PrintRow { number: 3, listed: Some(Box::new(long)), ..PrintRow::default() }],
            ..PrintRecord::default()
        }];
        tidy_prints(&mut prints);
        let kept = prints[0].rows[0].listed.as_deref().expect("kept");
        assert_eq!(kept.drawing_spec.chars().count(), MAX_PRINT_TEXT);
        assert_eq!(prints[0].rows[0].tolerance_left().map(|t| t.chars().count()), Some(MAX_PRINT_TEXT));
        assert_eq!(kept.gdt.as_ref().map(|g| g.datums.len()), Some(MAX_GDT_DATUMS));
    }

    /// Four places read back; an older row has none, and a place with no real point is dropped.
    #[test]
    fn a_rows_places_read_back() {
        let place = |sub: u32| PrintPlace {
            sub,
            at: [f64::from(sub), 0.0, 5.0],
            out: [0.0, 0.0, 1.0],
            faces: vec![PrintFace { body: "Block".into(), index: 7, name: Some("F2:side".into()) }],
        };
        let row = PrintRow { number: 24, count_said: Some(4), places: (1..=4).map(place).collect(), ..PrintRow::default() };
        let text = serde_json::to_string(&row).expect("written");
        assert_eq!(serde_json::from_str::<PrintRow>(&text).expect("read"), row);
        let older: PrintRow = serde_json::from_str(r#"{"number":24}"#).expect("read");
        assert!(older.places.is_empty() && older.count_said.is_none());
        let mut prints = vec![PrintRecord { part: "P".into(), plane: 1, rows: vec![row], ..PrintRecord::default() }];
        assert!(tidy_prints(&mut prints).is_empty());
        prints[0].rows[0].places[1].at[0] = f64::NAN;
        assert_eq!(tidy_prints(&mut prints).len(), 1);
        assert_eq!(prints[0].rows[0].places.iter().map(|p| p.sub).collect::<Vec<_>>(), [1, 3, 4]);
    }

    #[test]
    fn a_typical_with_no_number_asks_how_many() {
        let row = |text: &str, count: u32| {
            let size = PrintSize { kind: "chamfer".into(), status: "matched".into(), count, ..PrintSize::default() };
            PrintRow { number: 1, text: text.into(), size: Some(size), ..PrintRow::default() }
        };
        assert!(row(".04 X 45\u{00B0} TYP", 1).asks_count() && row(".04 X 45\u{00B0} TYP.", 1).asks_count());
        assert!(!row(".04 X 45\u{00B0} TYP (4)", 4).asks_count() && !row(".04 X 45\u{00B0}", 1).asks_count());
        assert!(!row("TYPE 316 .04", 1).asks_count());
        let mut said = row(".04 X 45\u{00B0} TYP", 1);
        said.count_said = Some(1);
        assert!(!said.asks_count());
    }

    #[test]
    fn a_long_check_op_setup_id_is_cut() {
        let row = PrintRow { number: 1, check_op: Some(CheckOp::Setup { id: "x".repeat(MAX_PRINT_TEXT + 50) }), ..PrintRow::default() };
        let mut prints = vec![PrintRecord { part: "P".into(), plane: 1, rows: vec![row], ..PrintRecord::default() }];
        assert!(!tidy_prints(&mut prints).is_empty());
        let Some(CheckOp::Setup { id }) = &prints[0].rows[0].check_op else { panic!("kept") };
        assert_eq!(id.chars().count(), MAX_PRINT_TEXT);
    }

    fn row(text: &str, kind: solidcraft_cam_sheet::features::FeatureKind, tolerance: Option<[f64; 3]>) -> PrintRow {
        let mut f: Feature = serde_json::from_value(serde_json::json!({
            "number": 1, "kind": "linear", "count": 1, "nominal_text": text, "drawing_spec": text, "status": "confirmed", "source": "text"
        }))
        .unwrap();
        f.kind = kind;
        if let Some([value, upper, lower]) = tolerance {
            (f.nominal, f.upper, f.lower) = (Some(value), Some(upper), Some(lower));
        }
        PrintRow { number: 1, text: text.into(), listed: Some(Box::new(f)), ..PrintRow::default() }
    }

    /// The side of the paper goes, both sides stay, a note keeps every word.
    #[test]
    fn a_callout_is_shown_without_the_side_of_the_paper() {
        use solidcraft_cam_sheet::features::FeatureKind as K;
        for (said, shown) in [
            ("\u{2300}30.00 [1.181] TO DEPTH SHN. FARSIDE", "\u{2300}30.00 [1.181] TO DEPTH SHN."),
            ("M8x1.25 TAP FAR SIDE (4) HOLES", "M8x1.25 TAP (4) HOLES"),
            ("\u{2300}.250 THRU, FROM NEARSIDE", "\u{2300}.250 THRU"),
            (".500 OPP. SIDE", ".500"),
            (".500 NEAR SIDE", ".500"),
            ("\u{2300}.250 NEAR & FAR SIDE", "\u{2300}.250 NEAR & FAR SIDE"),
            ("\u{2300}.250 BOTH SIDES", "\u{2300}.250 BOTH SIDES"),
            ("FARSIDE", "FARSIDE"),
        ] {
            assert_eq!(row(said, K::Diameter, None).shown(None), shown);
        }
        assert_eq!(row("PAINT FARSIDE", K::Note, None).shown(None), "PAINT FARSIDE");
    }

    /// A row read before the words held a stacked tolerance gets it from what was read, once.
    #[test]
    fn a_callouts_own_tolerance_is_in_its_words() {
        use solidcraft_cam_sheet::features::FeatureKind as K;
        let mm = Some(PrintUnits::Millimetres);
        let bore = row("\u{2300}30.00 [1.181] TO DEPTH SHN. FARSIDE", K::Diameter, Some([30.0, 0.05, 0.0]));
        assert_eq!(bore.shown(mm), "\u{2300}30.00 +.05/-.00 [1.181 +.002/-.000] TO DEPTH SHN.");
        let has = "30.00 +.05/-.00 [1.181 +.002/-.000]";
        assert_eq!(row(has, K::Linear, Some([30.0, 0.05, 0.0])).shown(mm), has);
        assert_eq!(row("2X \u{2300}.500 THRU", K::Diameter, Some([0.5, 0.005, -0.005])).shown(None), "2X \u{2300}.500 \u{00B1}.005 THRU");
        // A tolerance finer than its value's own places is never rounded to another one.
        assert_eq!(row("1.25 [31.75]", K::Linear, Some([1.25, 0.005, 0.0])).shown(None), "1.25 +.005/-.000 [31.75 +.13/-.00]");
        assert_eq!(row("30", K::Linear, Some([30.0, 0.05, -0.02])).shown(mm), "30 +.05/-.02");
        // Two limits, or a value its words don't have: as the print says it.
        assert_eq!(row(".130 .125", K::Linear, Some([0.1275, 0.0025, -0.0025])).shown(None), ".130 .125");
    }
}
