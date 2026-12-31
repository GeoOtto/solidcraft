//! `print.features`: the print's numbered feature list (`solidcraft-feature-list` v1, cam-plan
//! piece E5). The callouts read from the customer's print are matched to the model as
//! `print.match` does, then written one row a balloon, numbered 1, 2, 3 in the print's reading
//! order: what it is, the nominal and its limits in the print's own unit, where it sits on the
//! sheet, the model's measured value and whether that is within the limits.
//!
//! Only the drawing's callouts become rows: the title block's default tolerances, border text and
//! hole-table tags do not. Every row is read from the print's text (`source: text`), or off a
//! picture of a scanned page (`source: scan`, which `checked` keeps `needs_review` with no in or out
//! of tolerance until a person accepts it), and waits for a person to accept it
//! (`accepted_by_person: false`); a row the model agrees with exactly is
//! `confirmed`, a near miss or a choice `needs_review`, and a callout with no size near it
//! `unmatched`. Nothing is written to disk here: the caller saves the list.

use serde::Deserialize;
use serde_json::{Value, json};
use solidcraft_cam_sheet::features::{
    self as fl, Feature, FeatureKind, FeatureList, FeatureSource, FeatureStatus, PartId, PrintFile, PrintPlace, PrintUnits,
};
use solidcraft_doc::manufacture_print::{AsideFrom, MAX_ASIDE, MAX_ORDINATES, PrintAside, PrintOrdinates, UnitsFrom, says_typical};

use super::CommandSpec;
use super::print_match::{ALSO_POSITION, ALSO_ROUND, MM_PER_INCH, TOLERANCE_LEFT, callout_scale, print_match};
use crate::params::bad;
use crate::schema::print_features::{PageIn, PrintFeatures, PrintFeaturesParams};
use crate::schema::print_match::CalloutIn;
use crate::schema::{TypedContract, output_schema_for};
use crate::{Result, Session};

const CONTRACT: TypedContract<PrintFeaturesParams> = TypedContract::new();

pub static COMMANDS: &[CommandSpec] = &[CommandSpec::new("print.features", "Print Feature List", crate::checked!("print.features", print_features))
    .icon("measure")
    .noundo()
    .read_only()
    .contract(&CONTRACT)
    .output(output_schema_for::<PrintFeatures>)
    .params(
        "callouts: [callout as `solidcraft-cli print-callouts` reads it], pages?: [{number, width_mm, height_mm, scan?}], part: {number, revision?, \
         name?}, print: {file, sha256?}, bodies?: [body names], units?: in|mm, created?: RFC 3339 → file_name, list (solidcraft-feature-list v1), \
         rows, needs_review, unmatched",
    )];

/// The place of a callout and the words the list needs, beside what `print.match` reads.
#[derive(Debug, Default, Deserialize)]
struct Placed {
    #[serde(default)]
    page: u32,
    #[serde(default)]
    box_mm: Option<[[f64; 2]; 2]>,
}

/// A match row as `print.match` gives it, only what the list reads.
#[derive(Debug, Default, Deserialize)]
struct Row {
    #[serde(default)]
    status: String,
    #[serde(default)]
    value_mm: Option<f64>,
    #[serde(default)]
    limits_mm: Option<[f64; 2]>,
    #[serde(default)]
    limits_from: Option<String>,
    #[serde(default)]
    candidates: Vec<Cand>,
    #[serde(default)]
    notes: Vec<String>,
}

#[derive(Debug, Default, Clone, Deserialize)]
pub(super) struct Cand {
    pub(super) what: String,
    pub(super) size: f64,
    pub(super) within: bool,
    /// The model faces it was measured on, `{body, index, name?}`.
    #[serde(default)]
    pub(super) faces: Vec<Value>,
    /// Where a position or a length starts, model mm.
    #[serde(default)]
    pub(super) at: Vec<[f64; 3]>,
}

/// Most candidates a matched row keeps for a person to pick from.
pub(super) const MAX_KEPT_CANDIDATES: usize = 8;

/// A row the match found on the model: its status (`matched`, `several`, `outside`), the sizes it
/// could be (best first), and the print's value and limits in model mm (degrees for an angle).
#[derive(Debug, Clone)]
pub(super) struct Matched {
    pub(super) status: String,
    pub(super) candidates: Vec<Cand>,
    pub(super) value_mm: Option<f64>,
    pub(super) limits_mm: Option<[f64; 2]>,
}

/// A note whose every word is a tag ("A1", "X0 Y0") names a place; it is not a balloon.
fn only_tags(lines: &[String]) -> bool {
    let tag = |w: &str| {
        let letters = w.chars().take_while(char::is_ascii_alphabetic).count();
        let digits = w.chars().skip(letters).count();
        (1..=2).contains(&letters) && (1..=3).contains(&digits) && w.chars().skip(letters).all(|c| c.is_ascii_digit())
    };
    let words: Vec<&str> = lines.iter().flat_map(|l| l.split_whitespace()).collect();
    !words.is_empty() && words.iter().all(|w| *w == "+" || tag(w))
}

/// A note that is not a balloon: a revision table's letters ("A+ B+") or a date, a view's label
/// or scale ("SECTION A-A", "SCALE 1 : 1") or the letter of a section arrow named in one, or a stacked tolerance's
/// leftover piece ("-.000").
fn sheet_text(lines: &[String], view_letters: &[String]) -> bool {
    if lines.iter().all(|l| solidcraft_io::print_titles::is_view_title(l)) {
        return true;
    }
    let text = lines.join(" ");
    let words: Vec<&str> = text.split_whitespace().collect();
    let Some(first) = words.first() else { return true };
    let upper = first.to_ascii_uppercase();
    let rev_letters = words.iter().all(|w| w.len() <= 3 && w.ends_with('+') && w.chars().next().is_some_and(|c| c.is_ascii_alphabetic()));
    let date = words.iter().any(|w| {
        let parts: Vec<&str> = w.split(['/', '-']).collect();
        parts.len() == 3 && parts.iter().all(|p| (1..=4).contains(&p.len()) && p.chars().all(|c| c.is_ascii_digit()))
    });
    let view = matches!(upper.as_str(), "SECTION" | "DETAIL" | "VIEW") && words.len() <= 3;
    let letter = words.len() == 1 && first.len() == 1 && view_letters.iter().any(|l| l.eq_ignore_ascii_case(first));
    let fragment = words.len() == 1 && first.starts_with(['+', '-']) && first[1..].parse::<f64>().is_ok();
    rev_letters || (date && words.len() <= 2) || view || letter || fragment
}

/// The letters a view label names: "A" for "SECTION A-A".
fn view_letters(callouts: &[Value]) -> Vec<String> {
    let mut out = Vec::new();
    for c in callouts {
        let text = c["lines"].as_array().into_iter().flatten().filter_map(Value::as_str).collect::<Vec<_>>().join(" ");
        let mut words = text.split_whitespace();
        if let (Some(first), Some(name)) = (words.next(), words.next())
            && matches!(first.to_ascii_uppercase().as_str(), "SECTION" | "DETAIL" | "VIEW")
        {
            out.extend(name.split('-').filter(|l| l.len() == 1).map(str::to_owned));
        }
    }
    out
}

/// What a callout that calls out nothing on the part belongs to: where it stands on the sheet, or
/// the number of the part or of a piece of it (`PART`, `PARTB`, `PART-2`) written beside its view.
fn aside_from(c: &CalloutIn, part: &str) -> Option<AsideFrom> {
    match c.place.as_str() {
        "title_block" => return Some(AsideFrom::TitleBlock),
        "table" => return Some(AsideFrom::Table),
        "revision" => return Some(AsideFrom::Revision),
        "drawing" => {}
        _ => return None,
    }
    let said = c.lines.join(" ");
    let said = said.trim();
    let marks_only = !said.is_empty() && !said.chars().any(char::is_alphanumeric);
    let piece = said.get(..part.len()).filter(|head| part.len() >= LEAST_PART_NUMBER && head.eq_ignore_ascii_case(part)).and(said.get(part.len()..));
    let of_part = piece.is_some_and(|rest| rest.chars().count() <= 3 && !rest.contains(char::is_whitespace));
    (c.kind == "note" && marks_only || of_part && c.kind != "gdt").then_some(AsideFrom::Label)
}

/// A part number shorter than this could be a size.
const LEAST_PART_NUMBER: usize = 5;

/// Round to 6 places, so a value in the print's unit reads as it was written (.5 not .49999999).
pub(super) fn tidy(v: f64) -> f64 {
    (v * 1e6).round() / 1e6
}

fn print_features(s: &mut Session, p: &Value) -> Result<Value> {
    let mut list = feature_list(s, p, "print.features")?.list;
    // TYP with no number: how many places is not known, and one is wrong (as the saved list does).
    for f in list.features.iter_mut().filter(|f| f.count == 1 && says_typical(&f.nominal_text)) {
        f.count = 0;
    }
    let part = list.part.clone();
    let count = |st: FeatureStatus| list.features.iter().filter(|f| f.status == st).count();
    let reply = PrintFeatures {
        file_name: fl::file_name(&part),
        rows: list.features.len(),
        needs_review: count(FeatureStatus::NeedsReview),
        unmatched: count(FeatureStatus::Unmatched),
        list: serde_json::to_value(&list).map_err(|e| crate::EngineError::Other(e.to_string()))?,
    };
    serde_json::to_value(reply).map_err(|e| crate::EngineError::Other(e.to_string()))
}

/// The numbered feature list from `print.features`' parameters, and beside each row the
/// model size it was matched to (the first candidate of a matched, several or outside row).
pub(super) struct Listed {
    pub(super) list: FeatureList,
    pub(super) sizes: Vec<Option<Matched>>,
    /// Whether each row's callout shows a diameter sign, or is a hole's.
    pub(super) signs: Vec<bool>,
    /// How the print's units were told.
    pub(super) units_from: Option<UnitsFrom>,
    /// The rows of ordinate dimensions counted from a printed 0.
    pub(super) ordinates: Vec<PrintOrdinates>,
    /// The print's words that call out nothing on the part.
    pub(super) aside: Vec<PrintAside>,
}

/// A match made ahead on a worker ([`match_ahead`]): the design and revision it was made on, what
/// was asked, and the match.
struct MatchAhead {
    document: String,
    doc: std::sync::Weak<solidcraft_doc::Document>,
    revision: u64,
    asked: Value,
    matched: Value,
}

static MATCH_AHEAD: std::sync::Mutex<Option<MatchAhead>> = std::sync::Mutex::new(None);

/// Matches a print to the model on `copy`, a scratch copy of the session on a worker thread, and
/// keeps the match for the same request on the unchanged design: a big part can take seconds to
/// match, and the window must keep drawing.
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn match_ahead(copy: &mut Session, p: &Value) -> Result<()> {
    if let Ok(mut last) = MATCH_AHEAD.lock() {
        *last = None;
    }
    let (document, doc, revision) = (copy.document_id.clone(), std::sync::Arc::downgrade(&copy.doc), copy.revision);
    let mut params: PrintFeaturesParams = serde_json::from_value(p.clone()).map_err(|e| bad("print.match", e.to_string()))?;
    count_in(copy, &mut params);
    let asked = match_params(&params);
    let matched = print_match(copy, &asked)?;
    if let Ok(mut last) = MATCH_AHEAD.lock() {
        *last = Some(MatchAhead { document, doc, revision, asked, matched });
    }
    Ok(())
}

/// The match made ahead for `asked`, when the design is the one it was made on, unchanged.
fn matched_ahead(s: &Session, asked: &Value) -> Option<Value> {
    let mut last = MATCH_AHEAD.lock().ok()?;
    let same = |ahead: &mut MatchAhead| {
        ahead.document == s.document_id
            && ahead.revision == s.revision
            && std::ptr::eq(ahead.doc.as_ptr(), std::sync::Arc::as_ptr(&s.doc))
            && ahead.asked == *asked
    };
    last.take_if(same).map(|ahead| ahead.matched)
}

/// Puts the texts a person said are dimensions (`print.count_in`) among the callouts on the
/// drawing, wherever on the sheet they stand; returns which those are.
fn count_in(s: &Session, params: &mut PrintFeaturesParams) -> Vec<usize> {
    let key = super::print_to_model::PrintKey::new(
        &params.part.number,
        params.part.revision.as_deref(),
        &params.print.file,
        params.print.sha256.as_deref(),
    );
    let records = &s.doc.manufacture.prints;
    let Some(said) = key.record(records).map(|i| &records[i].counted_in).filter(|said| !said.is_empty()) else { return Vec::new() };
    let mut counted = Vec::new();
    for (n, raw) in params.callouts.iter_mut().enumerate() {
        let c: CalloutIn = serde_json::from_value(raw.clone()).unwrap_or_default();
        let placed: Placed = serde_json::from_value(raw.clone()).unwrap_or_default();
        let (text, area) = (spec_text(&c.lines), area_of(&placed, &params.pages));
        if said.iter().any(|a| a.text == text && a.page == placed.page && a.area == area) {
            raw["place"] = json!("drawing");
            counted.push(n);
        }
    }
    counted
}

/// What `print.match` is asked for a feature list.
fn match_params(params: &PrintFeaturesParams) -> Value {
    let mut mp = json!({"callouts": params.callouts});
    if let Some(u) = &params.units {
        mp["units"] = json!(u);
    }
    if let Some(b) = &params.bodies {
        mp["bodies"] = json!(b);
    }
    mp
}

/// [`Listed`] for `print.features`' parameters.
pub(super) fn feature_list(s: &mut Session, p: &Value, cmd: &str) -> Result<Listed> {
    let mut params: PrintFeaturesParams = serde_json::from_value(p.clone()).map_err(|e| bad(cmd, e.to_string()))?;
    if params.part.number.trim().is_empty() {
        return Err(bad(cmd, "`part.number` is empty"));
    }
    let counted_in = count_in(s, &mut params);
    let mp = match_params(&params);
    let matched = match matched_ahead(s, &mp) {
        Some(matched) => matched,
        None => print_match(s, &mp)?,
    };
    let units = if matched["units"] == "mm" { PrintUnits::Millimetres } else { PrintUnits::Inches };
    let units_from = serde_json::from_value(matched["units_from"].clone()).ok();
    let scale = if units == PrintUnits::Inches { MM_PER_INCH } else { 1.0 };
    let rows: Vec<Row> = matched["rows"].as_array().into_iter().flatten().map(|r| serde_json::from_value(r.clone()).unwrap_or_default()).collect();

    let pages: u32 = params.pages.iter().map(|pg| pg.number).max().unwrap_or(0);
    let print = PrintFile { file: params.print.file.clone(), sha256: params.print.sha256.clone(), pages: (pages > 0).then_some(pages) };
    let part = PartId { number: params.part.number.trim().to_owned(), revision: params.part.revision.clone(), name: params.part.name.clone() };
    let mut list = FeatureList::new(&format!("SolidCraft {}", env!("CARGO_PKG_VERSION")), units, part.clone(), print);
    list.created = params.created.clone();
    for pg in params.pages.iter().filter(|pg| pg.scan) {
        list.warnings.push(format!("page {} is a picture of the print with no text: its callouts are not in this list yet", pg.number));
    }
    for l in matched["left_out"].as_array().into_iter().flatten().filter_map(Value::as_str) {
        list.warnings.push(format!("model: {l}"));
    }

    if rows.len() != params.callouts.len() {
        list.warnings.push(format!("the match gave {} rows for {} callouts: the list may be short", rows.len(), params.callouts.len()));
    }
    let letters = view_letters(&params.callouts);
    let mut number = 0u32;
    let mut chosen_sizes = Vec::new();
    let mut signs = Vec::new();
    let mut dims = Vec::new();
    let mut aside = Vec::new();
    for (n, (raw, row)) in params.callouts.iter().zip(&rows).enumerate() {
        let c: CalloutIn = serde_json::from_value(raw.clone()).unwrap_or_default();
        let placed: Placed = serde_json::from_value(raw.clone()).unwrap_or_default();
        if let Some(from) = aside_from(&c, &part.number).filter(|_| !counted_in.contains(&n)) {
            let text = spec_text(&c.lines);
            if aside.len() < MAX_ASIDE && !text.is_empty() {
                aside.push(PrintAside { text, from, page: placed.page, area: area_of(&placed, &params.pages) });
            }
            continue;
        }
        if c.place != "drawing" || c.kind == "tolerance_note" || (c.kind == "note" && (only_tags(&c.lines) || sheet_text(&c.lines, &letters))) {
            continue;
        }
        let kind = match c.kind.as_str() {
            "gdt" => FeatureKind::Gdt,
            "thread" => FeatureKind::Thread,
            "hole" => FeatureKind::Diameter,
            "radius" => FeatureKind::Radius,
            "angle" => FeatureKind::Angle,
            "chamfer" => FeatureKind::Chamfer,
            "dimension" if c.diameter_sign => FeatureKind::Diameter,
            // A diameter sign drawn as lines leaves no text: the round size it is nearest tells.
            // Not when a hole position fits too: then nothing says it is a diameter.
            "dimension"
                if matches!(row.status.as_str(), "matched" | "several" | "outside")
                    && !row.notes.iter().any(|n| n.starts_with(ALSO_POSITION))
                    && row.candidates.first().is_some_and(|k| matches!(k.what.as_str(), "diameter" | "hole" | "counterbore" | "countersink")) =>
            {
                FeatureKind::Diameter
            }
            "dimension" => FeatureKind::Linear,
            "note" => FeatureKind::Note,
            _ => FeatureKind::Other,
        };
        let angle = kind == FeatureKind::Angle;
        // A callout in the other unit ("Ø6.0 MM" on an inch print) is written in the print's.
        let to_print = if angle { 1.0 } else { callout_scale(&c, scale) / scale };
        // A thread's size is its designation's (M6x1: 6), never the depth read beside it
        // ("M6x1 TAP DEPTH 12.0").
        let value = if angle {
            c.degrees.or(c.value)
        } else if c.kind == "thread" {
            row.value_mm.map(|mm| mm / scale)
        } else {
            c.value.or(c.radius)
        };
        let plain = c.kind == "dimension" && !c.diameter_sign && !angle;
        if let (true, Some(value), Some(at)) = (plain, value, placed.box_mm) {
            let zero = value == 0.0 && c.deviations.is_none();
            dims.push(OnPage { page: placed.page, at, value, number: (!zero).then_some(number + 1) });
        }
        // A zero ordinate is the origin of the others, not a size to inspect.
        if kind == FeatureKind::Linear && c.kind == "dimension" && value == Some(0.0) && c.deviations.is_none() {
            continue;
        }
        let limits = c.limits;
        let nominal = value.or_else(|| limits.map(|[lo, hi]| (lo + hi) / 2.0));
        let (upper, lower) = match (c.deviations, limits, nominal) {
            (Some([u, l]), _, _) => (Some(u), Some(l)),
            (None, Some([lo, hi]), Some(n)) => (Some(hi - n), Some(lo - n)),
            _ => (None, None),
        };
        number += 1;
        let text = spec_text(&c.lines);
        let chosen = row.candidates.first();
        let model_value = chosen
            .filter(|_| matches!(row.status.as_str(), "matched" | "several" | "outside"))
            .map(|cand| if cand.what == "angle" { tidy(cand.size) } else { tidy(cand.size / scale) });
        // A size won and a hole position fits too, or the other way: a person says which the print
        // means. The same for a printed tolerance the limits do not hold.
        let also = [ALSO_POSITION, ALSO_ROUND, TOLERANCE_LEFT];
        let for_a_person = row.notes.iter().any(|n| also.iter().any(|a| n.starts_with(a)));
        let (status, in_tolerance) = match row.status.as_str() {
            "matched" if for_a_person => (FeatureStatus::NeedsReview, Some(true)),
            "matched" => (FeatureStatus::Confirmed, Some(true)),
            "several" => (FeatureStatus::NeedsReview, chosen.map(|c| c.within)),
            "outside" => (FeatureStatus::NeedsReview, Some(false)),
            "unmatched" => (FeatureStatus::Unmatched, None),
            "not_a_size" => (FeatureStatus::Confirmed, None),
            _ => (FeatureStatus::NeedsReview, None),
        };
        let area = area_of(&placed, &params.pages);
        // The title block's limits as deviations in the print's unit (degrees for an angle).
        let default_applied = row.limits_from.as_deref() == Some("title_block");
        let per = if angle { 1.0 } else { scale };
        let default_limits = match (default_applied, row.value_mm, row.limits_mm) {
            (true, Some(v), Some([lo, hi])) => Some([tidy((lo - v) / per), tidy((hi - v) / per)]),
            _ => None,
        };
        if c.scan && default_applied {
            list.warnings.push(format!("F{number}: its limits are the title block's defaults, read from a scan"));
        }
        for n in &row.notes {
            list.warnings.push(format!("F{number}: {n}"));
        }
        if row.status == "several" {
            list.warnings.push(format!("F{number}: more than one size of the model fits; a person picks which"));
        }
        list.features.push(Feature {
            number,
            kind,
            count: c.count.unwrap_or(1).max(1),
            places_list: Vec::new(),
            nominal_text: text.clone(),
            tolerance_text: None,
            tolerance_left: (!c.tolerances_left.is_empty()).then(|| c.tolerances_left.join(", ")),
            nominal: nominal.map(|v| tidy(v * to_print)),
            places: c.places.map(u32::from),
            upper: upper.map(|v| tidy(v * to_print)),
            lower: lower.map(|v| tidy(v * to_print)),
            default_applied,
            default_upper: default_limits.map(|[_, u]| u),
            default_lower: default_limits.map(|[l, _]| l),
            angle: if kind == FeatureKind::Chamfer { c.degrees } else { None },
            angle_upper: None,
            angle_lower: None,
            gdt: None,
            thread: c.thread.clone(),
            drawing_spec: text,
            print: (placed.page > 0).then_some(PrintPlace { page: placed.page, zone: None, area }),
            model_value,
            in_tolerance,
            status,
            source: if c.scan { FeatureSource::Scan } else { FeatureSource::Text },
            accepted_by_person: false,
            operation: None,
            final_inspection: false,
            picture: None,
        });
        signs.push(c.kind != "dimension" || c.diameter_sign);
        chosen_sizes.push(matches!(row.status.as_str(), "matched" | "several" | "outside").then(|| Matched {
            status: row.status.clone(),
            candidates: row.candidates.iter().take(MAX_KEPT_CANDIDATES).cloned().collect(),
            value_mm: row.value_mm,
            limits_mm: row.limits_mm,
        }));
    }
    Ok(Listed { list: fl::checked(list), sizes: chosen_sizes, signs, units_from, ordinates: ordinates(&dims), aside })
}

/// A callout's box as page fractions from the page's top-left.
fn area_of(placed: &Placed, pages: &[PageIn]) -> Option<[f64; 4]> {
    let page = pages.iter().find(|pg| pg.number == placed.page && pg.width_mm > 0.0 && pg.height_mm > 0.0)?;
    let [[x0, y0], [x1, y1]] = placed.box_mm?;
    Some([tidy(x0 / page.width_mm), tidy(1.0 - y1 / page.height_mm), tidy(x1 / page.width_mm), tidy(1.0 - y0 / page.height_mm)])
}

/// A plain dimension where it stands on its page (mm), with its balloon; a printed 0 has none.
struct OnPage {
    page: u32,
    at: [[f64; 2]; 2],
    value: f64,
    number: Option<u32>,
}

impl OnPage {
    /// Its least and greatest place along page axis `k`.
    fn span(&self, k: usize) -> [f64; 2] {
        let (a, b) = (self.at[0][k], self.at[1][k]);
        [a.min(b), a.max(b)]
    }

    fn middle(&self, k: usize) -> f64 {
        let [a, b] = self.span(k);
        a + (b - a) / 2.0
    }

    /// Whether the two stand in one row of the page (`k` = 1: the same height) or one column.
    fn in_line(&self, other: &OnPage, k: usize) -> bool {
        let ([a0, a1], [b0, b1]) = (self.span(k), other.span(k));
        a1.min(b1) - a0.max(b0) >= 0.5 * (a1 - a0).min(b1 - b0)
    }
}

/// Most dimensions looked at for ordinate rows, so a hostile list stays quick.
const MAX_ON_PAGE: usize = 2_000;

/// The rows of ordinate dimensions: from each printed 0, along the page and up it, the dimensions
/// lined up with it whose values grow step by step away from it. The first that doesn't grow ends
/// that side. Two or more make a row; a print with no 0 has none.
fn ordinates(dims: &[OnPage]) -> Vec<PrintOrdinates> {
    let dims = &dims[..dims.len().min(MAX_ON_PAGE)];
    let mut out = Vec::new();
    for zero in dims.iter().filter(|d| d.number.is_none()) {
        for along in 0..2 {
            let from = zero.middle(along);
            let mut line: Vec<(f64, &OnPage)> = dims
                .iter()
                .filter(|d| !std::ptr::eq(*d, zero) && d.page == zero.page && d.in_line(zero, 1 - along))
                .map(|d| (d.middle(along) - from, d))
                .filter(|(away, _)| away.is_finite())
                .collect();
            line.sort_by(|a, b| a.0.abs().total_cmp(&b.0.abs()));
            let side = |after: bool| -> Vec<u32> {
                let mut last = 0.0;
                line.iter()
                    .filter(|(away, _)| if after { *away > 0.0 } else { *away < 0.0 })
                    .map_while(|(_, d)| {
                        let grows = d.value.abs() > last;
                        last = d.value.abs();
                        d.number.filter(|_| grows)
                    })
                    .collect()
            };
            let row = PrintOrdinates { before: side(false), after: side(true) };
            if row.before.len() + row.after.len() >= 2 && out.len() < MAX_ORDINATES {
                out.push(row);
            }
        }
    }
    out
}

/// The callout's lines as one line of print text, spaces tidied inside brackets.
fn spec_text(lines: &[String]) -> String {
    let words = lines.join(" ").split_whitespace().collect::<Vec<_>>().join(" ");
    words.replace("[ ", "[").replace(" ]", "]").replace("( ", "(").replace(" )", ")")
}
