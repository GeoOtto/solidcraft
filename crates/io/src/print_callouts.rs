//! A print's spans grouped into callouts: the second step of reading a customer's print
//! (cam-plan "Plan - Imported curves, scribing, PMI and found threads", piece E2).
//!
//! The text layer gives pieces, not callouts: a CAD program sets "4X" apart from the value beside
//! it, a hole note over two lines, a stacked tolerance as one piece per value and sign. Grouping is
//! by place alone, in each callout's own reading direction:
//!
//! - **Stacked tolerances:** smaller pieces just past a value's end, above and below its baseline,
//!   join that value as its upper and lower deviations.
//! - **Lines:** pieces on one baseline with less than [`LINE_GAP_EMS`] between them are one line.
//! - **Notes over several lines:** a line just under another joins it when it carries words or
//!   symbols (THRU, X 90°, (2) HOLES, TYP.), never when it is a value alone, so stacked values
//!   that are separate dimensions stay apart.
//!
//! Each callout is then read: its count, values, deviations, diameter sign, THRU or depth,
//! thread, radius, chamfer, angle, drafting symbols. What is read is only read: a callout is never
//! a measurement until it is matched to the model and a person accepts it. Some programs draw
//! their diameter, plus-minus and countersink signs as lines (measured on the shop's prints), so a
//! missing sign is never taken as "not a diameter".

use serde::Serialize;

use crate::print_read::{PrintPage, TextSpan};
use crate::print_titles::{holds_size, is_view_title, title_end};

/// Pieces on one baseline closer than this many ems join into one line.
const LINE_GAP_EMS: f64 = 1.5;
/// A line this many ems or less under another (baseline to baseline) may continue it.
const NEXT_LINE_EMS: f64 = 2.2;
/// Two lines whose right ends (or centres) are this many ems apart or less are set as one.
const ALIGNED_EMS: f64 = 1.0;
/// A title block's tolerance line joins its value across this many ems (a drawn ± leaves room).
const TOLERANCE_GAP_EMS: f64 = 12.0;
/// Two values one over the other differ by at most this share to be a limit dimension.
const LIMIT_SHARE: f64 = 0.05;
/// A piece no bigger than this share of a value, off its baseline, may be its stacked tolerance.
const STACK_SIZE_SHARE: f64 = 1.05;

/// What a callout says, as far as its text shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CalloutKind {
    /// A drafting-symbol frame (position, flatness...).
    Gdt,
    /// A thread: a designation such as M6x1, 1/4-20 UNC-2B or #10-32.
    Thread,
    /// A hole note: THRU or a depth, often a count and a diameter.
    Hole,
    Chamfer,
    Radius,
    Angle,
    /// A length or diameter with no hole words.
    Dimension,
    /// The title block's default tolerances.
    ToleranceNote,
    /// Words with no value read from them.
    Note,
}

/// One callout read from a print.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Callout {
    /// The callout's number on the print: pages in order, then top to bottom, left to right.
    pub number: usize,
    pub page: u32,
    pub kind: CalloutKind,
    /// The callout's lines as read, top first.
    pub lines: Vec<String>,
    /// The box the callout's text covers on the sheet, millimetres: lower-left and upper-right.
    pub box_mm: [[f64; 2]; 2],
    /// The direction it reads along, degrees.
    pub angle: f64,
    /// How many like features it calls out ("4X", "(2) HOLES").
    pub count: Option<u32>,
    /// The first value, as written (inch or millimetre, as the print is).
    pub value: Option<f64>,
    /// How many decimal places the value was written with (none for a fraction): the title
    /// block's default tolerance is chosen by it.
    pub places: Option<u8>,
    /// The value was written as a fraction (1/8, 1-1/2).
    pub fraction: bool,
    /// A value in brackets after it: the same size in the print's other unit.
    pub bracketed: Option<f64>,
    /// Deviations from the value as written: upper, then lower (signed).
    pub deviations: Option<[f64; 2]>,
    /// Tolerances written in the callout that `deviations` does not hold, as printed: a depth's, an
    /// angle's or a counterbore's own (`.50 ±.01 DEEP`), or half of a pair (`+.005` alone).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tolerances_left: Vec<String>,
    /// A limit dimension's two values as written, low then high (".130 over .125").
    pub limits: Option<[f64; 2]>,
    /// A hole note's counterbore: its diameter and depth as written.
    pub counterbore: Option<[Option<f64>; 2]>,
    /// A hole note's countersink: its diameter and included angle as written.
    pub countersink: Option<[Option<f64>; 2]>,
    /// Where on the sheet it is: in the drawing, the title block or a table beside it, or the
    /// border's zone marks. Only a callout in the drawing calls out a size.
    pub place: Place,
    /// The diameter sign was read (it may also be drawn as lines and missing here).
    pub diameter_sign: bool,
    pub thru: bool,
    pub depth: Option<f64>,
    pub thread: Option<String>,
    pub radius: Option<f64>,
    /// An angle read from it, degrees.
    pub degrees: Option<f64>,
    /// REF, TYP, BASIC, MAX or MIN, as written.
    pub qualifiers: Vec<String>,
    /// The title block's default tolerances, for a [`CalloutKind::ToleranceNote`].
    pub defaults: Vec<DefaultTolerance>,
    /// Read off a picture of the print (a scan), not its text: never a dimension until a person
    /// accepts it.
    pub scan: bool,
}

/// Where on the sheet a callout sits.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Place {
    Drawing,
    /// The title block, or a revision or parts table: the words that name such blocks found
    /// together in one corner of the sheet.
    TitleBlock,
    /// The border's zone marks: one or two characters next to the sheet's edge.
    Border,
    /// A ruled table on the sheet (weld sizes, a parts list), wherever it stands.
    Table,
    /// A revision's flag beside what it changed: a letter or number of the print's revision table.
    Revision,
}

/// One default tolerance from a title block: "THREE PLACE DECIMAL: ± .005".
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct DefaultTolerance {
    /// Decimal places it applies to; 0 for fractions, none for angles.
    pub places: Option<u8>,
    pub angular: bool,
    pub fractional: bool,
    /// The tolerance, plus or minus, as written.
    pub tolerance: f64,
}

/// A piece in its own reading frame: `u` along the reading direction, `v` up from it.
#[derive(Clone, Debug)]
struct Piece {
    text: String,
    u0: f64,
    u1: f64,
    v: f64,
    size: f64,
    lo: [f64; 2],
    hi: [f64; 2],
}

struct Line {
    pieces: Vec<Piece>,
    upper: Vec<Piece>,
    lower: Vec<Piece>,
    /// The deviations stacked beside each value of the line, in reading order of the values.
    tols: Vec<(f64, [f64; 2])>,
    /// Each stack as one piece on the line, `+.001/-.000`, where it stands: for [`Line::said`].
    stacks: Vec<Piece>,
}

impl Callout {
    /// Words alone, that call out no size.
    pub(crate) fn note(page: u32, angle: f64, lines: Vec<String>, box_mm: [[f64; 2]; 2]) -> Self {
        Self {
            number: 0,
            page,
            kind: CalloutKind::Note,
            lines,
            box_mm,
            angle,
            count: None,
            value: None,
            places: None,
            fraction: false,
            bracketed: None,
            deviations: None,
            tolerances_left: Vec::new(),
            limits: None,
            counterbore: None,
            countersink: None,
            place: Place::Drawing,
            diameter_sign: false,
            thru: false,
            depth: None,
            thread: None,
            radius: None,
            degrees: None,
            qualifiers: Vec::new(),
            defaults: Vec::new(),
            scan: false,
        }
    }
}

impl Line {
    fn u0(&self) -> f64 {
        self.pieces.iter().map(|p| p.u0).fold(f64::INFINITY, f64::min)
    }
    fn u1(&self) -> f64 {
        self.pieces.iter().chain(&self.upper).chain(&self.lower).map(|p| p.u1).fold(f64::NEG_INFINITY, f64::max)
    }
    fn v(&self) -> f64 {
        self.pieces.first().map_or(0.0, |p| p.v)
    }
    fn size(&self) -> f64 {
        self.pieces.iter().map(|p| p.size).fold(0.0, f64::max)
    }
    fn text(&self) -> String {
        join(&self.pieces)
    }
    /// The line with its stacked tolerances in it, as a person reads it.
    fn said(&self) -> String {
        join(self.pieces.iter().chain(&self.stacks))
    }
}

/// The stack beside `value` as one piece on its line.
fn stack_said(value: &Piece, upper: &[Piece], lower: &[Piece]) -> Option<Piece> {
    let all = || upper.iter().chain(lower);
    let first = all().next()?;
    let bare = |pieces: &[Piece]| join(pieces).split_whitespace().collect::<String>();
    let said: Vec<String> = [bare(upper), bare(lower)].into_iter().filter(|t| !t.is_empty()).collect();
    Some(Piece {
        text: said.join("/"),
        // Always a space after its value, however close it is drawn.
        u0: all().map(|p| p.u0).fold(f64::INFINITY, f64::min).max(value.u1 + 0.2 * value.size),
        u1: all().map(|p| p.u1).fold(f64::NEG_INFINITY, f64::max),
        size: value.size,
        ..first.clone()
    })
}

fn join<'a>(pieces: impl IntoIterator<Item = &'a Piece>) -> String {
    let mut sorted: Vec<&Piece> = pieces.into_iter().collect();
    sorted.sort_by(|a, b| a.u0.total_cmp(&b.u0));
    let mut out = String::new();
    let mut end = f64::NEG_INFINITY;
    for p in sorted {
        if !out.is_empty() && p.u0 - end > 0.15 * p.size && !out.ends_with(' ') {
            out.push(' ');
        }
        out.push_str(p.text.trim());
        end = p.u1;
    }
    out
}

/// Group a page's spans into callouts, numbered from `first`.
pub fn callouts(page: &PrintPage, first: usize) -> Vec<Callout> {
    // Spans by reading direction, in whole degrees, and by the callout a scan's reader put them
    // in: a numbered group is one callout, whatever lies near it.
    let mut directions: Vec<((i64, Option<u32>), Vec<&TextSpan>)> = Vec::new();
    let spans = apart_from_title(&page.spans);
    for s in &spans {
        let key = (s.angle.round() as i64, s.group);
        match directions.iter_mut().find(|(k, _)| *k == key) {
            Some((_, list)) => list.push(s),
            None => directions.push((key, vec![s])),
        }
    }
    let mut found = Vec::new();
    for ((key, group), spans) in directions {
        let (s, c) = cad_geom::det::sin_cos((key as f64).to_radians());
        let pieces: Vec<Piece> = spans
            .iter()
            .map(|t| {
                let u0 = t.at[0] * c + t.at[1] * s;
                let v = -t.at[0] * s + t.at[1] * c;
                let xs = t.corners.iter().map(|p| p[0]);
                let ys = t.corners.iter().map(|p| p[1]);
                Piece {
                    text: t.text.clone(),
                    u0,
                    u1: u0 + t.length,
                    v,
                    size: t.size,
                    lo: [xs.clone().fold(f64::INFINITY, f64::min), ys.clone().fold(f64::INFINITY, f64::min)],
                    hi: [xs.fold(f64::NEG_INFINITY, f64::max), ys.fold(f64::NEG_INFINITY, f64::max)],
                }
            })
            .collect();
        let lines = lines_of(stacked(pieces));
        if group.is_some() {
            if !lines.is_empty() {
                found.push(read_block(page.number, key as f64, &lines));
            }
            continue;
        }
        for lines in blocks(lines) {
            found.push(read_block(page.number, key as f64, &lines));
        }
    }
    read_tolerance_table(page, &mut found);
    place_callouts(page, &mut found);
    mark_zone_marks(page, &mut found);
    // Top to bottom in bands of 5 mm, then left to right.
    found.sort_by(|a, b| {
        let band = |c: &Callout| (-(c.box_mm[1][1] / 5.0).floor()) as i64;
        band(a).cmp(&band(b)).then(a.box_mm[0][0].total_cmp(&b.box_mm[0][0]))
    });
    for (i, c) in found.iter_mut().enumerate() {
        c.number = first + i;
    }
    found
}

/// The decimal places a title block's tolerance table names by a pattern: `X.X`, `.XX`, `X.XXX`.
fn places_pattern(text: &str) -> Option<u8> {
    let t = text.trim().trim_end_matches(['=', ':', ' ']).to_ascii_uppercase();
    let (whole, places) = t.split_once('.')?;
    let all_x = |p: &str| p.chars().all(|c| c == 'X');
    (whole.len() <= 1 && all_x(whole) && all_x(places) && (1..=4).contains(&places.len())).then_some(places.len() as u8)
}

/// A tolerance table's value: `±0.13`, `+/-.005`, or `.005` where the sign is drawn as lines. A bare
/// whole number is a sheet number, a scale or a revision, never a tolerance.
fn table_tolerance(text: &str) -> Option<f64> {
    let t = text.trim().trim_start_matches(['=', ':', ' ']);
    let signed = t.strip_prefix('\u{00B1}').or_else(|| t.strip_prefix("+/-"));
    let t = signed.unwrap_or(t).trim();
    if !t.chars().all(|c| c.is_ascii_digit() || c == '.') || (signed.is_none() && !t.contains('.')) {
        return None;
    }
    number(t).filter(|v| *v > 0.0 && *v <= MAX_TABLE_TOLERANCE)
}

/// Reads a tolerance table written as patterns (`X.X ±0.3`, `X.XX ±0.13`) as the print's default
/// tolerances: the value right of its pattern on one line, else right under it. One pattern alone
/// is not a table.
fn read_tolerance_table(page: &PrintPage, found: &mut [Callout]) {
    let mut rows: Vec<(u8, f64, [&TextSpan; 2])> = Vec::new();
    for s in &page.spans {
        if let Some((pattern, value)) = s.text.trim().split_once(char::is_whitespace) {
            if let (Some(places), Some(tolerance)) = (places_pattern(pattern), table_tolerance(value)) {
                rows.push((places, tolerance, [s, s]));
            }
            continue;
        }
        let Some(places) = places_pattern(&s.text) else { continue };
        let (sin, cos) = cad_geom::det::sin_cos(s.angle.to_radians());
        // Each value's place seen from the pattern: along its line, and down from it.
        let seen = |t: &TextSpan| {
            let (dx, dy) = (t.at[0] - s.at[0], t.at[1] - s.at[1]);
            (dx * cos + dy * sin, dx * sin - dy * cos)
        };
        let values = || {
            let turned = |t: &&TextSpan| (t.angle - s.angle).abs() < 0.5;
            page.spans.iter().filter(turned).filter_map(|t| Some((t, table_tolerance(&t.text)?, seen(t))))
        };
        let beside = values()
            .filter(|(_, _, (along, down))| *along > 0.0 && *along <= s.length + TABLE_VALUE_EMS * s.size && down.abs() <= 0.6 * s.size)
            .min_by(|a, b| a.2.0.total_cmp(&b.2.0));
        let under = || {
            values()
                .filter(|(t, _, (along, down))| {
                    *down > 0.6 * s.size && *down <= 2.5 * s.size && *along < s.length + s.size && *along + t.length > -s.size
                })
                .min_by(|a, b| a.2.1.total_cmp(&b.2.1))
        };
        if let Some((t, tolerance, _)) = beside.or_else(under) {
            rows.push((places, tolerance, [s, t]));
        }
    }
    if rows.iter().all(|r| rows.first().is_some_and(|f| f.0 == r.0)) {
        return;
    }
    for (places, tolerance, spans) in rows {
        for (i, s) in spans.into_iter().enumerate() {
            let holds = |c: &&mut Callout| {
                (0..2).all(|k| s.at[k] >= c.box_mm[0][k] - 0.5 && s.at[k] <= c.box_mm[1][k] + 0.5)
                    && c.lines.iter().any(|l| l.contains(s.text.trim()))
            };
            let Some(c) = found.iter_mut().find(holds) else { continue };
            c.kind = CalloutKind::ToleranceNote;
            if i == 0 {
                c.defaults.push(DefaultTolerance { places: Some(places), angular: false, fractional: false, tolerance });
            }
        }
    }
}

/// The largest tolerance a title block's table gives, in the print's unit: a bigger number beside
/// a pattern is something else.
const MAX_TABLE_TOLERANCE: f64 = 5.0;
/// A tolerance stands within this many of its ems of the pattern it goes with.
const TABLE_VALUE_EMS: f64 = 12.0;
/// Zone marks inside a wide border sit within this of the sheet's edge, mm.
const WIDE_BORDER_MM: f64 = 25.0;

/// Marks the border's zone letters and numbers a wide border carries further in: one character
/// with its twin across the sheet, both beside the edge.
fn mark_zone_marks(page: &PrintPage, found: &mut [Callout]) {
    let size = [page.width_mm, page.height_mm];
    let marks: Vec<(usize, String, [f64; 2])> = found
        .iter()
        .enumerate()
        .filter_map(|(i, c)| {
            let text: String = c.lines.concat().chars().filter(|ch| !ch.is_whitespace()).collect();
            let alone = text.chars().count() == 1 && text.chars().all(char::is_alphanumeric);
            alone.then(|| (i, text, [0, 1].map(|k| (c.box_mm[0][k] + c.box_mm[1][k]) / 2.0)))
        })
        .collect();
    for (i, text, at) in &marks {
        let twin = |k: usize| {
            let across = |a: f64, b: f64| a <= WIDE_BORDER_MM && b >= size[k] - WIDE_BORDER_MM;
            marks.iter().any(|(j, other, to)| {
                j != i && other == text && (at[1 - k] - to[1 - k]).abs() <= 3.0 && (across(at[k], to[k]) || across(to[k], at[k]))
            })
        };
        if twin(0) || twin(1) {
            found[*i].place = Place::Border;
            found[*i].kind = CalloutKind::Note;
        }
    }
}

/// Words that name a title block, a revision table or a parts list.
const BLOCK_WORDS: &[&str] = &[
    "TITLE",
    "DWG",
    "DRAWING",
    "SCALE",
    "SHEET",
    "REV",
    "REVISION",
    "DRAWN",
    "CHECKED",
    "APPROVED",
    "MATERIAL",
    "FINISH",
    "WEIGHT",
    "SIZE",
    "DATE",
    "UNLESS",
    "OTHERWISE",
    "SPECIFIED",
    "TOLERANCES",
    "DESCRIPTION",
    "ECO",
    "ZONE",
    "QTY",
    "ITEM",
    "CONTRACT",
    "ENG",
    "MFG",
    "Q.A.",
    "PROPRIETARY",
    "CONFIDENTIAL",
    "THIRD",
    "PROJECTION",
    "NAME",
    "SIGNATURE",
    "COMMENTS",
    "ECN",
    "NEXT",
    "ASSY",
    "USED",
    "APPLICATION",
];
/// How many block words one corner needs before its block is taken as found.
const BLOCK_WORDS_NEEDED: usize = 4;
/// How far from its corner a block reaches at most, as a share of the sheet's width and height.
const BLOCK_REACH: [f64; 2] = [0.5, 0.4];
/// Margin round a found block, mm.
const BLOCK_MARGIN_MM: f64 = 5.0;
/// Border zone marks sit within this of the sheet's edge, mm.
const BORDER_MM: f64 = 12.0;

/// Marks the callouts in a title block, a revision table or the border's zone marks: they are
/// not sizes of the part. A block is found from its words gathered in one corner of the sheet.
fn place_callouts(page: &PrintPage, found: &mut [Callout]) {
    let (w, h) = (page.width_mm, page.height_mm);
    // Per corner (left/right, bottom/top): the box of block words near it.
    let mut corners: [(usize, [[f64; 2]; 2], f64); 4] = [(0, [[f64::INFINITY; 2], [f64::NEG_INFINITY; 2]], 0.0); 4];
    for s in &page.spans {
        let words = s.text.to_uppercase();
        let hits = words.split(|c: char| !c.is_alphanumeric() && c != '.').filter(|t| BLOCK_WORDS.contains(&t.trim_end_matches('.'))).count();
        if hits == 0 {
            continue;
        }
        let xs = s.corners.iter().map(|p| p[0]);
        let ys = s.corners.iter().map(|p| p[1]);
        let lo = [xs.clone().fold(f64::INFINITY, f64::min), ys.clone().fold(f64::INFINITY, f64::min)];
        let hi = [xs.fold(f64::NEG_INFINITY, f64::max), ys.fold(f64::NEG_INFINITY, f64::max)];
        let right = (lo[0] + hi[0]) > w;
        let top = (lo[1] + hi[1]) > h;
        let reach_x = if right { w - lo[0] } else { hi[0] };
        let reach_y = if top { h - lo[1] } else { hi[1] };
        if reach_x > BLOCK_REACH[0] * w || reach_y > BLOCK_REACH[1] * h {
            continue;
        }
        let corner = &mut corners[usize::from(right) + 2 * usize::from(top)];
        corner.0 += hits;
        corner.2 = corner.2.max(s.size);
        for k in 0..2 {
            corner.1[0][k] = corner.1[0][k].min(lo[k]);
            corner.1[1][k] = corner.1[1][k].max(hi[k]);
        }
    }
    let mut blocks: Vec<([[f64; 2]; 2], bool)> = corners
        .iter()
        .enumerate()
        .filter(|(_, (hits, _, _))| *hits >= BLOCK_WORDS_NEEDED)
        .map(|(i, (_, b, _))| {
            let (right, top) = (i % 2 == 1, i >= 2);
            // The block runs out to the sheet's edges at its corner.
            (
                [
                    [if right { b[0][0] - BLOCK_MARGIN_MM } else { 0.0 }, if top { b[0][1] - BLOCK_MARGIN_MM } else { 0.0 }],
                    [if right { w } else { b[1][0] + BLOCK_MARGIN_MM }, if top { h } else { b[1][1] + BLOCK_MARGIN_MM }],
                ],
                top,
            )
        })
        .collect();
    // A table at a top corner grows down row by row (a revision table's rows under its header):
    // text no bigger than the block's own, across its width, starting within a row of its bottom.
    // A bottom corner's block (the title block) does not grow: drawing text may sit right above.
    let sizes: Vec<f64> = found.iter().map(|c| text_size(page, c)).collect();
    // The blocks as found, before any table grows: a drawing's note is judged by these, since a
    // table grown down a column (a revision table over a routing list) passes beside the views.
    let found_blocks: Vec<[[f64; 2]; 2]> = blocks.iter().map(|(b, _)| *b).collect();
    for (i, (b, top)) in blocks.iter_mut().enumerate() {
        let block_size = corners.iter().filter(|(hits, _, _)| *hits >= BLOCK_WORDS_NEEDED).nth(i).map_or(0.0, |(_, _, size)| *size);
        if !*top || block_size <= 0.0 {
            continue;
        }
        for _ in 0..MAX_TABLE_ROWS {
            let mut grew = false;
            for (c, size) in found.iter().zip(&sizes) {
                let across = c.box_mm[0][0] >= b[0][0] - BLOCK_MARGIN_MM && c.box_mm[1][0] <= b[1][0] + BLOCK_MARGIN_MM;
                let small = *size > 0.0 && *size <= TABLE_SIZE_SHARE * block_size;
                let gap = TABLE_ROW_EMS * block_size;
                // It reaches below the block and starts within a row of it.
                let next = c.box_mm[0][1] < b[0][1] && c.box_mm[1][1] >= b[0][1] - gap;
                if across && small && next && !drawing_note(c.kind) {
                    b[0][1] = c.box_mm[0][1] - 1.0;
                    grew = true;
                }
            }
            if !grew {
                break;
            }
        }
    }
    let blocks: Vec<[[f64; 2]; 2]> = blocks.into_iter().map(|(b, _)| b).collect();
    for c in found.iter_mut() {
        let centre = [(c.box_mm[0][0] + c.box_mm[1][0]) / 2.0, (c.box_mm[0][1] + c.box_mm[1][1]) / 2.0];
        let text: String = c.lines.concat().chars().filter(|ch| !ch.is_whitespace()).collect();
        let near_edge = c.box_mm[0][0] < BORDER_MM || c.box_mm[0][1] < BORDER_MM || c.box_mm[1][0] > w - BORDER_MM || c.box_mm[1][1] > h - BORDER_MM;
        if near_edge && text.chars().count() <= 2 {
            c.place = Place::Border;
        } else if (is_sheet_list(&c.lines) && !drawing_note(c.kind))
            || (if drawing_note(c.kind) { &found_blocks } else { &blocks })
                .iter()
                .any(|b| centre[0] >= b[0][0] && centre[0] <= b[1][0] && centre[1] >= b[0][1] && centre[1] <= b[1][1])
        {
            c.place = Place::TitleBlock;
        } else {
            continue;
        }
        if c.kind != CalloutKind::ToleranceNote {
            c.kind = CalloutKind::Note;
        }
    }
}

/// The most rows a table grows by from its corner.
const MAX_TABLE_ROWS: usize = 40;
/// A table's row is at most this share of the table's own text size.
const TABLE_SIZE_SHARE: f64 = 1.15;
/// A table's next row starts within this many of its ems of the last.
const TABLE_ROW_EMS: f64 = 3.0;
/// A list on the sheet has at least this many lines.
const SHEET_LIST_LINES: usize = 5;

/// A hole, thread, frame or chamfer note is the drawing's, even right below a table or beside a list.
pub(crate) fn drawing_note(kind: CalloutKind) -> bool {
    matches!(kind, CalloutKind::Hole | CalloutKind::Thread | CalloutKind::Gdt | CalloutKind::Chamfer)
}

/// The biggest text in a callout's box.
pub(crate) fn text_size(page: &PrintPage, c: &Callout) -> f64 {
    page.spans
        .iter()
        .filter(|s| {
            s.at[0] >= c.box_mm[0][0] - 0.5 && s.at[0] <= c.box_mm[1][0] + 0.5 && s.at[1] >= c.box_mm[0][1] - 0.5 && s.at[1] <= c.box_mm[1][1] + 0.5
        })
        .map(|s| s.size)
        .fold(0.0, f64::max)
}

/// A stock list, a parts list or a routing list on the sheet: a block headed as one, or a column
/// of short word-only lines (REC, SAW, WELD...).
pub(crate) fn is_sheet_list(lines: &[String]) -> bool {
    let first = lines.first().map(|l| l.to_uppercase()).unwrap_or_default();
    let headed = ["STOCK LIST", "PARTS LIST", "BILL OF MATERIAL", "ROUTING"].iter().any(|h| first.contains(h));
    let column = lines.len() >= SHEET_LIST_LINES
        && lines.iter().all(|l| l.split_whitespace().count() <= 2 && !l.chars().any(|c| c.is_ascii_digit()) && l.chars().any(char::is_alphabetic));
    headed || column
}

/// Every page's callouts, numbered through the print.
pub fn print_callouts(pages: &[PrintPage]) -> Vec<Callout> {
    let mut out = Vec::new();
    for page in pages {
        let next = out.len() + 1;
        out.extend(callouts(page, next));
    }
    out
}

fn is_signed_or_bare_number(text: &str) -> bool {
    let t: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    let body = t.trim_start_matches(['+', '-', '\u{00B1}']);
    t == "+" || t == "-" || (!body.is_empty() && body.chars().all(|c| c.is_ascii_digit() || c == '.') && body.chars().any(|c| c.is_ascii_digit()))
}

/// Pieces stacked beside a value become its deviations; the rest are returned as lines of one.
fn stacked(mut pieces: Vec<Piece>) -> Vec<Line> {
    // Biggest first, by size steps of about 3% (a stacked piece can read a hair bigger than its
    // value), and within a step a value before a sign or a signed piece, so a value gathers its
    // tolerance before the tolerance's own pieces are taken as lines.
    let step = |p: &Piece| if p.size > 0.0 && p.size.is_finite() { -(cad_geom::det::ln(p.size) / 0.03).round() as i64 } else { 0 };
    let signed = |p: &Piece| p.text.trim_start().starts_with(['+', '-', '\u{00B1}']);
    pieces.sort_by(|a, b| step(a).cmp(&step(b)).then(signed(a).cmp(&signed(b))).then(a.u0.total_cmp(&b.u0)));
    let mut taken = vec![false; pieces.len()];
    let mut lines = Vec::new();
    for i in 0..pieces.len() {
        if taken[i] {
            continue;
        }
        taken[i] = true;
        let main = pieces[i].clone();
        let mut line = Line { pieces: vec![main.clone()], upper: Vec::new(), lower: Vec::new(), tols: Vec::new(), stacks: Vec::new() };
        let (mut upper, mut lower): (Vec<Piece>, Vec<Piece>) = (Vec::new(), Vec::new());
        if main.text.chars().any(|c| c.is_ascii_digit()) {
            let mut end = main.u1;
            loop {
                let mut grew = false;
                for j in 0..pieces.len() {
                    let p = &pieces[j];
                    if taken[j] || !is_signed_or_bare_number(&p.text) || p.size > STACK_SIZE_SHARE * main.size {
                        continue;
                    }
                    let near_end = p.u0 >= main.u1 - 0.3 * main.size && p.u0 <= end + 1.0 * main.size;
                    let dv = p.v - main.v;
                    // Stacked: off the value's baseline, above or below; a piece much smaller than
                    // the value may sit only a little off it (a stack set mostly above the line).
                    let small = p.size <= 0.8 * main.size;
                    let off = dv.abs() >= 0.2 * main.size || (small && dv.abs() >= 0.1 * main.size);
                    if near_end && off && dv > -0.8 * main.size && dv < 1.2 * main.size {
                        taken[j] = true;
                        end = end.max(p.u1);
                        if dv > 0.25 * main.size {
                            upper.push(p.clone())
                        } else {
                            lower.push(p.clone())
                        }
                        grew = true;
                    }
                }
                if !grew {
                    break;
                }
            }
        }
        if let (Some(up), Some(low)) = (deviation(&upper), deviation(&lower)) {
            let low_text: String = join(&lower);
            let low = if low > 0.0 && !low_text.contains('+') { -low } else { low };
            line.tols.push((main.u0, [up, low]));
        }
        line.stacks.extend(stack_said(&main, &upper, &lower));
        line.upper = upper;
        line.lower = lower;
        lines.push(line);
    }
    lines
}

/// Lines of one piece on one baseline, close along it, join.
fn lines_of(mut singles: Vec<Line>) -> Vec<Line> {
    singles.sort_by(|a, b| b.v().total_cmp(&a.v()).then(a.u0().total_cmp(&b.u0())));
    let mut out: Vec<Line> = Vec::new();
    for line in singles {
        let size = line.size();
        let line_text = line.text();
        let joined = out.iter_mut().rev().take(64).find(|l| {
            let s = l.size().max(size);
            // A title block's tolerance line keeps its value across the room a drawn sign leaves.
            let gap = if is_tolerance_note(&l.text()) || is_tolerance_note(&line_text) { TOLERANCE_GAP_EMS } else { LINE_GAP_EMS };
            let near = (l.v() - line.v()).abs() <= 0.3 * s && line.u0() - l.u1() <= gap * s && l.u0() - line.u1() <= gap * s;
            // A size beside a view's title is not the title's.
            let of_title = |title: &str, other: &str| title_end(title).is_some() && holds_size(other);
            near && (!(of_title(&l.text(), &line_text) || of_title(&line_text, &l.text()))
                || is_view_title(&join(l.pieces.iter().chain(&line.pieces))))
        });
        match joined {
            Some(l) => {
                l.pieces.extend(line.pieces);
                l.upper.extend(line.upper);
                l.lower.extend(line.lower);
                l.tols.extend(line.tols);
                l.stacks.extend(line.stacks);
                l.tols.sort_by(|a, b| a.0.total_cmp(&b.0));
            }
            None => out.push(line),
        }
    }
    out
}

fn has_words(text: &str) -> bool {
    let letters = text.chars().filter(|c| c.is_alphabetic()).count();
    let symbols = text.chars().any(|c| matches!(c, '\u{00B0}' | '\u{2300}' | '\u{00D8}' | '\u{2334}' | '\u{2335}' | '\u{21A7}' | '('));
    letters >= 1 || symbols
}

/// A line that only counts or qualifies the callout over it, and so may sit right-aligned or
/// centred under it: every word a count (`(3)`, `4X`, `4`) or one of [`COUNT_WORDS`] (Vera:
/// never a free note such as "BREAK ALL EDGES").
fn no_value(text: &str) -> bool {
    let mut words = text.split_whitespace().peekable();
    words.peek().is_some()
        && words.all(|w| {
            let up = w.to_ascii_uppercase();
            let count = up.strip_prefix('(').and_then(|r| r.strip_suffix(')')).or_else(|| up.strip_suffix('X')).unwrap_or(&up);
            (!count.is_empty() && count.chars().all(|c| c.is_ascii_digit())) || COUNT_WORDS.contains(&up.trim_end_matches('.'))
        })
}

/// The words a count line under a callout may carry besides its number.
const COUNT_WORDS: [&str; 8] = ["HOLES", "HOLE", "PLACES", "PLCS", "PL", "TYP", "TYPICAL", "THRU"];

/// A span that holds a view's title and then a size ("SCALE 1 : 1 2.000") as two, each where its
/// words are: the size was lost with the title (Vera, 2026-12-24).
fn apart_from_title(spans: &[TextSpan]) -> Vec<TextSpan> {
    let mut out = Vec::with_capacity(spans.len());
    for s in spans {
        let cut = title_end(&s.text).filter(|end| holds_size(s.text.get(*end..).unwrap_or_default()));
        let Some((title, size)) = cut.and_then(|end| s.text.split_at_checked(end)) else {
            out.push(s.clone());
            continue;
        };
        let size = size.trim_start_matches(|c: char| c.is_whitespace() || matches!(c, ')' | ']' | ','));
        let all = s.text.chars().count().max(1) as f64;
        let ends = s.length * title.chars().count() as f64 / all;
        let starts = s.length * (all - size.chars().count() as f64) / all;
        let (sin, cos) = cad_geom::det::sin_cos(s.angle.to_radians());
        let part = |text: &str, from: f64, to: f64| {
            let mut part = TextSpan { text: text.to_owned(), at: [s.at[0] + cos * from, s.at[1] + sin * from], length: to - from, ..s.clone() };
            for p in &mut part.corners {
                let run = (p[0] - s.at[0]) * cos + (p[1] - s.at[1]) * sin;
                let by = run.clamp(from, to) - run;
                *p = [p[0] + cos * by, p[1] + sin * by];
            }
            part
        };
        out.push(part(title, 0.0, ends));
        out.push(part(size, starts, s.length));
    }
    out
}

/// A line just under another continues it when it carries words.
fn blocks(mut lines: Vec<Line>) -> Vec<Vec<Line>> {
    lines.sort_by(|a, b| b.v().total_cmp(&a.v()).then(a.u0().total_cmp(&b.u0())));
    let mut out: Vec<Vec<Line>> = Vec::new();
    for line in lines {
        let text = line.text();
        let title = is_view_title(&text);
        let fits = out.iter_mut().rev().take(64).find(|block| {
            let Some(last) = block.last() else { return false };
            let s = last.size().max(line.size());
            let drop = last.v() - line.v();
            let overlap = line.u0() <= last.u1() + 0.5 * s && line.u1() >= last.u0() - 0.5 * s;
            // Lined up on the left, on the right or on the centre: a note set right-aligned
            // ("⌀ 11.0 DRILL THRU" over "(3) HOLES") starts its short
            // line well right of the long one's start.
            // Only a line with no value of its own, so stacked dimensions stay apart.
            let aligned = || {
                (line.u1() - last.u1()).abs() <= ALIGNED_EMS * s || ((line.u0() + line.u1()) - (last.u0() + last.u1())).abs() <= 2.0 * ALIGNED_EMS * s
            };
            // A view's title and its scale go together, and with nothing else.
            if title != is_view_title(&last.text()) || keyway_of_its_own(&last.text(), &text) {
                return false;
            }
            let near_left = (title && aligned()) || (line.u0() - last.u0()).abs() <= 4.0 * s || (no_value(&text) && aligned());
            let continues =
                drop > 0.5 * s && drop <= NEXT_LINE_EMS * s && overlap && near_left && has_words(&text) && !is_tolerance_note(&last.text());
            continues || (block.len() == 1 && limit_pair(last, &line))
        });
        match fits {
            Some(block) => block.push(line),
            None => out.push(vec![line]),
        }
    }
    out
}

/// A keyway's size right under a plain one: two dimensions, though the second has a word. Read as
/// one, the keyway's width had no row and the size over it had a keyway's name (12-26).
fn keyway_of_its_own(upper: &str, lower: &str) -> bool {
    let size = |t: &str| t.split_whitespace().next().and_then(number);
    let (Some(x), Some(y)) = (size(upper), size(lower)) else { return false };
    let named = lower.to_ascii_uppercase().replace('\u{2019}', "'");
    // The two limits of one width stay together.
    (x - y).abs() > LIMIT_SHARE * x.max(y)
        && !upper.chars().any(char::is_alphabetic)
        && ["K'WAY", "KEYWAY", "KEY WAY", "KEYSEAT"].iter().any(|word| named.contains(word))
}

/// A limit dimension: a value right over another of the same places, nearly equal.
fn limit_pair(upper: &Line, lower: &Line) -> bool {
    let s = upper.size().max(lower.size());
    let (a, b) = (upper.text(), lower.text());
    let bare = |t: &str| t.chars().all(|c| c.is_ascii_digit() || c == '.') && t.chars().any(|c| c.is_ascii_digit());
    let (Some(x), Some(y)) = (number(&a), number(&b)) else { return false };
    let drop = upper.v() - lower.v();
    bare(&a)
        && bare(&b)
        && decimal_places(&a) == decimal_places(&b)
        && drop > 0.5 * s
        && drop <= 1.6 * s
        && (upper.u0() - lower.u0()).abs() <= 0.6 * s
        && x != y
        && (x - y).abs() <= LIMIT_SHARE * x.max(y)
}

fn is_tolerance_note(text: &str) -> bool {
    let t = text.to_ascii_uppercase();
    ["DECIMAL", "PL. DEC", "PL DEC", "PLACE", "FRACTIONAL", "ANGULAR", "TOLERANCES", "DWL POSITION"].iter().any(|k| t.contains(k))
}

/// A number as written: ".182", "1.500", "72", "1/8", "1-1/2".
fn number(token: &str) -> Option<f64> {
    let t = token.trim_matches(|c: char| !(c.is_ascii_digit() || c == '.' || c == '/' || c == '-'));
    let t = t.trim_end_matches('.');
    if t.is_empty() {
        return None;
    }
    if let Some((whole, frac)) = t.split_once('-').filter(|(w, f)| !w.is_empty() && f.contains('/')) {
        return Some(number(whole)? + number(frac)?);
    }
    if let Some((a, b)) = t.split_once('/') {
        let (a, b) = (a.parse::<f64>().ok()?, b.parse::<f64>().ok()?);
        return (b > 0.0).then(|| a / b);
    }
    if !t.chars().all(|c| c.is_ascii_digit() || c == '.') || t.matches('.').count() > 1 {
        return None;
    }
    t.parse::<f64>().ok().filter(|v| v.is_finite())
}

/// The decimal places a value is written with: ".182" 3, "1.50" 2, "72" 0.
fn decimal_places(token: &str) -> Option<u8> {
    let digits = token.trim_matches(|c: char| !(c.is_ascii_digit() || c == '.')).trim_end_matches('.');
    let places = match digits.split_once('.') {
        Some((_, after)) => after.chars().take_while(char::is_ascii_digit).count(),
        None => 0,
    };
    u8::try_from(places).ok()
}

fn deviation(pieces: &[Piece]) -> Option<f64> {
    let text: String = join(pieces).chars().filter(|c| !c.is_whitespace()).collect();
    let negative = text.starts_with('-');
    let v = number(text.trim_start_matches(['+', '-']))?;
    Some(if negative { -v } else { v })
}

fn is_thread(token: &str) -> bool {
    let t = token.to_ascii_uppercase();
    let metric = t.starts_with('M') && t[1..].chars().next().is_some_and(|c| c.is_ascii_digit()) && t.contains('X');
    let numbered = t.starts_with('#') && t.contains('-');
    let unified = t.contains("UNC") || t.contains("UNF") || t.contains("UNEF") || t.contains("NPT") || t.contains("UN-");
    let fraction_pitch =
        t.contains('/') && t.contains('-') && t.split('-').nth(1).is_some_and(|p| p.chars().take_while(char::is_ascii_digit).count() >= 2);
    metric || numbered || unified || fraction_pitch
}

/// The text with a value's tolerance set apart from it: `2.362±.005`, `2.362 +/- .005` and
/// `1.575+.005/-.002` read as `2.362 ±.005`, `2.362 ±.005` and `1.575 +.005 -.002`. A minus is
/// only taken for a sign after a plus in the same word, so `1/4-20` and `1-1/2` are left alone.
fn apart_from_tolerance(text: &str) -> String {
    let text = text.replace("+/-", "\u{00B1}");
    let mut out = String::with_capacity(text.len() + 8);
    let mut chars = text.chars().peekable();
    let mut after_plus = false;
    while let Some(ch) = chars.next() {
        let signs_a_number = chars.peek().is_some_and(|n| n.is_ascii_digit() || *n == '.');
        match ch {
            '\u{00B1}' => {
                while chars.next_if(|n| n.is_whitespace()).is_some() {}
                out.push(' ');
            }
            '+' if signs_a_number => {
                after_plus = true;
                out.push(' ');
            }
            '-' if after_plus && signs_a_number => out.push(' '),
            '/' if after_plus && chars.peek() == Some(&'-') => continue,
            '/' if after_plus && chars.peek() == Some(&'.') => {
                out.push(' ');
                continue;
            }
            _ if ch.is_whitespace() => after_plus = false,
            _ => {}
        }
        out.push(ch);
    }
    out
}

/// A signed number of a tolerance: `+.005`, `-.002`.
fn signed(word: &str) -> Option<f64> {
    let bare = word.strip_prefix(['+', '-']).filter(|b| b.chars().all(|c| c.is_ascii_digit() || c == '.'))?;
    number(bare).map(|v| if word.starts_with('-') { -v } else { v })
}

/// Two deviations written straight after a value, on its own line: `+.005 -.002`, or one of them
/// and a zero with no sign (`+.005 .000`).
fn written_deviations(after: &[&str]) -> Option<[f64; 2]> {
    let zero = |w: &str| (w.chars().all(|c| c == '0' || c == '.') && number(w) == Some(0.0)).then_some(0.0);
    let (first, second) = (after.first()?, after.get(1)?);
    let (a, b) = match (signed(first), signed(second)) {
        (Some(a), Some(b)) => (a, b),
        (Some(a), None) => (a, zero(second)?),
        (None, Some(b)) => (zero(first)?, b),
        (None, None) => return None,
    };
    Some([a.max(b), a.min(b)])
}

/// The tolerances written in a callout, as printed, a pair as one: `±.01`, `+.005 -.002`. One in
/// brackets is the other unit's and is left out.
fn written_tolerances(words: &[&str]) -> Vec<String> {
    let mut out = Vec::new();
    let mut in_brackets = false;
    let mut i = 0;
    while let Some(w) = words.get(i) {
        in_brackets |= w.starts_with('[');
        if in_brackets {
            in_brackets = !w.ends_with(']');
        } else if written_deviations(&words[i..]).is_some() {
            out.push(words[i..i + 2].join(" "));
            i += 1;
        } else if w.strip_prefix('\u{00B1}').and_then(number).or_else(|| signed(w)).is_some() {
            out.push((*w).to_owned());
        }
        i += 1;
    }
    out
}

/// A `±.005` that belongs to the value it follows. Only a value in the other unit in brackets, a
/// unit or a word such as TYP may stand between them: after another number or an X the tolerance is
/// that one's, as in `.03 X 45° ±1°` and `Ø.250 .50 ±.01 DEEP`.
fn plus_minus_after(after: &[&str]) -> Option<f64> {
    let mut in_brackets = false;
    for w in after {
        in_brackets |= w.starts_with('[');
        if in_brackets {
            in_brackets = !w.ends_with(']');
            continue;
        }
        if let Some(t) = w.strip_prefix('\u{00B1}') {
            return number(t);
        }
        if !matches!(w.trim_end_matches('.').to_ascii_uppercase().as_str(), "TYP" | "REF" | "BASIC" | "THRU" | "MM" | "IN" | "\u{00B0}") {
            return None;
        }
    }
    None
}

/// The depth before a DEEP: the last word that is neither in brackets nor a tolerance.
fn depth_before(words: &[&str]) -> Option<f64> {
    words.iter().rev().find(|w| !w.starts_with(['[', '\u{00B1}', '+', '-']) && !w.ends_with(']')).and_then(|w| number(w))
}

/// A note's words without what numbers or marks it in its list: `-`, `*`, `1.`, `2)`, `NOTE:`.
pub(crate) fn after_bullet<'a>(words: &[&'a str]) -> Vec<&'a str> {
    let mark = |w: &str| {
        let n = w.trim_end_matches(['.', ')']);
        w.chars().all(|c| matches!(c, '-' | '*' | '\u{2022}'))
            || (n.len() < w.len() && (1..=2).contains(&n.len()) && n.chars().all(|c| c.is_ascii_digit()))
    };
    let mut out: Vec<&str> = words.iter().copied().skip_while(|w| mark(w)).collect();
    if let Some(first) = out.first_mut() {
        *first = first.trim_start_matches(['-', '*', '\u{2022}']);
    }
    out
}

fn read_block(page: u32, angle: f64, lines: &[Line]) -> Callout {
    let texts: Vec<String> = lines.iter().map(Line::text).collect();
    let all: Vec<&Piece> = lines.iter().flat_map(|l| l.pieces.iter().chain(&l.upper).chain(&l.lower)).collect();
    let lo = [all.iter().map(|p| p.lo[0]).fold(f64::INFINITY, f64::min), all.iter().map(|p| p.lo[1]).fold(f64::INFINITY, f64::min)];
    let hi = [all.iter().map(|p| p.hi[0]).fold(f64::NEG_INFINITY, f64::max), all.iter().map(|p| p.hi[1]).fold(f64::NEG_INFINITY, f64::max)];
    let joined = texts.join(" ");
    let upper = joined.to_uppercase();
    let all_words: Vec<&str> = joined.split_whitespace().collect();
    // A hole note's counterbore and countersink lines are read apart from the hole's own.
    let cbore_line = |t: &str| t.contains('\u{2334}') || t.to_uppercase().contains("CBORE") || t.to_uppercase().contains("C'BORE");
    let csk_line = |i: usize, t: &str| {
        let up = t.to_uppercase();
        t.contains('\u{2335}')
            || up.contains("CSK")
            || up.contains("C'SINK")
            || (i > 0 && up.contains(" X ") && t.contains('\u{00B0}') && !up.contains("CHAMFER"))
    };
    let main_text: Vec<&str> = texts.iter().enumerate().filter(|(i, t)| !cbore_line(t) && !csk_line(*i, t)).map(|(_, t)| t.as_str()).collect();
    let main_joined = apart_from_tolerance(&main_text.join(" "));
    let words: Vec<&str> = main_joined.split_whitespace().collect();
    let mut c = Callout {
        diameter_sign: joined.contains(['\u{2300}', '\u{00D8}', '\u{00F8}']),
        thru: upper.contains("THRU"),
        ..Callout::note(page, angle, lines.iter().map(Line::said).collect(), [lo, hi])
    };
    if texts.iter().all(|t| is_view_title(t)) {
        // Its scale is no size (George, 2026-12-24: "SCALE 1 : 1" was read as a 1 mm dimension).
        return c;
    }
    if is_tolerance_note(&joined) {
        c.kind = CalloutKind::ToleranceNote;
        c.defaults = texts.iter().flat_map(|t| default_tolerances(t)).collect();
        return c;
    }
    // A sentence (a general note) reads as a note whatever numbers are in it.
    let plain_words = all_words.iter().filter(|w| w.len() >= 3 && w.chars().all(|c| c.is_alphabetic() || matches!(c, ',' | '.' | ':' | '&'))).count();
    let after_bullet = after_bullet(&all_words);
    if after_bullet
        .first()
        .is_some_and(|w| w.chars().next().is_some_and(char::is_alphabetic) && w.chars().all(|c| c.is_alphabetic() || matches!(c, '.' | ':' | ',')))
        && plain_words >= 4
        && !after_bullet.first().is_some_and(|w| is_thread(w))
    {
        return c;
    }
    // The count: "4X", "4 X", "(4)" or "4 PL"; "(2) NEARSIDE" and "(2) OPP. SIDE" on lines of
    // their own add up.
    let in_brackets: Vec<u32> =
        texts.iter().filter_map(|t| t.split_whitespace().next().and_then(|w| w.strip_prefix('(')?.strip_suffix(')')?.parse::<u32>().ok())).collect();
    let words_for_count = all_words.clone();
    for (i, w) in words_for_count.iter().enumerate() {
        let up = w.to_ascii_uppercase();
        let n = if let Some(n) = up.strip_suffix('X').filter(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit())) {
            n.parse().ok()
        } else if up.starts_with('(') && up.ends_with(')') {
            up[1..up.len() - 1].parse().ok()
        } else if up.chars().all(|c| c.is_ascii_digit())
            && words_for_count.get(i + 1).is_some_and(|n| matches!(n.to_ascii_uppercase().as_str(), "X" | "PL" | "PL." | "PLACES" | "HOLES"))
        {
            up.parse().ok()
        } else {
            None
        };
        if n.is_some() {
            c.count = n;
            break;
        }
    }
    if in_brackets.len() > 1
        && !words_for_count
            .iter()
            .any(|w| w.len() > 1 && w.to_ascii_uppercase().ends_with('X') && w[..w.len() - 1].chars().all(|c| c.is_ascii_digit()))
    {
        c.count = Some(in_brackets.iter().sum());
    }
    // One on each side, when it gives no number. A hole THRU is one: its chamfer or sink is on both.
    let thru = joined.to_ascii_uppercase().contains("THRU");
    if c.count.is_none() && !thru && crate::print_sides::sides_said(&joined) == (true, true) {
        c.count = Some(2);
    }
    for w in &words {
        let up = w.trim_end_matches('.').to_ascii_uppercase();
        if matches!(up.as_str(), "REF" | "TYP" | "BASIC" | "MAX" | "MIN") && !c.qualifiers.contains(&up) {
            c.qualifiers.push(up);
        }
    }
    c.thread = words.iter().find(|w| is_thread(w)).map(|w| {
        // A class or series in the next word belongs to it: "1/4-20 UNC-2B".
        let at = words.iter().position(|x| *x == *w).unwrap_or(0);
        match words.get(at + 1) {
            Some(n) if n.to_ascii_uppercase().starts_with("UN") => format!("{w} {n}"),
            _ => (*w).to_owned(),
        }
    });
    // The first value: skip the count, a thread and words.
    let value_word = words.iter().position(|w| {
        let up = w.to_ascii_uppercase();
        let is_count = up.ends_with('X') && up.len() > 1 && up[..up.len() - 1].chars().all(|c| c.is_ascii_digit()) || up.starts_with('(');
        !is_count && !is_thread(w) && !w.starts_with('[') && number(w.trim_start_matches(['\u{2300}', '\u{00D8}', 'R', 'C', 'r'])).is_some()
    });
    let mut value_end = value_word.map_or(words.len(), |i| i + 1);
    if let Some(i) = value_word {
        let w = words[i];
        let body = w.trim_start_matches(['\u{2300}', '\u{00D8}']);
        c.value = number(body.trim_start_matches(['R', 'C']));
        c.fraction = body.contains('/');
        // A mixed fraction written with a space: "1 3/4".
        if !c.fraction
            && body.chars().all(|ch| ch.is_ascii_digit())
            && let Some(frac) = words.get(i + 1).filter(|n| n.contains('/') && !n.contains('-')).and_then(|n| number(n))
            && frac < 1.0
        {
            c.value = c.value.map(|whole| whole + frac);
            value_end = i + 2;
            c.fraction = true;
        }
        c.places = (!c.fraction).then(|| decimal_places(body)).flatten();
        if body.starts_with('R') {
            c.radius = c.value;
        }
        if w.ends_with('\u{00B0}') {
            c.degrees = c.value;
        }
    }
    if let Some(b) = words.iter().position(|w| w.starts_with('[')) {
        let inside: String = words[b..].join(" ");
        let inside = inside.trim_start_matches('[').split(']').next().unwrap_or("");
        c.bracketed = inside.split_whitespace().find_map(|w| number(w.trim_start_matches(['\u{2300}', '\u{00D8}', 'R'])));
    }
    if c.degrees.is_none() {
        c.degrees = words.iter().filter(|w| w.ends_with('\u{00B0}')).find_map(|w| number(w.trim_end_matches('\u{00B0}')));
    }
    // Depth: "DEEP" after a value, or a depth sign before one.
    if let Some(i) = words.iter().position(|w| w.eq_ignore_ascii_case("DEEP")) {
        c.depth = depth_before(&words[..i]);
    }
    if let Some(i) = words.iter().position(|w| w.starts_with('\u{21A7}')) {
        c.depth = number(words[i].trim_start_matches('\u{21A7}')).or_else(|| words.get(i + 1).and_then(|w| number(w)));
    }
    // The value's own stacked deviations (a bracketed value's come after and are not its).
    let stacked = lines.iter().find_map(|l| l.tols.first().map(|(_, d)| *d));
    let on_line = written_deviations(&words[value_end..]).or_else(|| plus_minus_after(&words[value_end..]).map(|t| [t, -t]));
    c.deviations = stacked.or(on_line);
    // What else is written: said on the row, never lost without a word.
    let apart = apart_from_tolerance(&joined);
    c.tolerances_left = written_tolerances(&apart.split_whitespace().collect::<Vec<_>>());
    if stacked.is_none() && on_line.is_some() {
        let used = written_tolerances(&words[value_end..]).into_iter().next();
        if let Some(i) = c.tolerances_left.iter().position(|t| Some(t) == used.as_ref()) {
            c.tolerances_left.remove(i);
        }
    }
    // A limit dimension: two values one over the other.
    if lines.len() >= 2
        && let (Some(a), Some(b)) = (number(&texts[0]), number(&texts[1]))
        && texts[0].chars().all(|ch| ch.is_ascii_digit() || ch == '.')
        && texts[1].split_whitespace().next().is_some_and(|w| number(w) == Some(b))
    {
        c.limits = Some([a.min(b), a.max(b)]);
    }
    for (i, t) in texts.iter().enumerate() {
        let apart = apart_from_tolerance(t);
        let ws: Vec<&str> = apart.split_whitespace().collect();
        let first_value = ws.iter().find_map(|w| number(w.trim_start_matches(['\u{2334}', '\u{2335}', '\u{2300}', '\u{00D8}'])));
        if cbore_line(t) {
            let depth = ws
                .iter()
                .position(|w| w.starts_with('\u{21A7}'))
                .and_then(|k| number(ws[k].trim_start_matches('\u{21A7}')).or_else(|| ws.get(k + 1).and_then(|w| number(w))));
            let depth = depth.or_else(|| ws.iter().position(|w| w.eq_ignore_ascii_case("DEEP")).and_then(|k| depth_before(&ws[..k])));
            c.counterbore = Some([first_value, depth]);
        } else if csk_line(i, t) {
            let degrees = ws.iter().filter(|w| w.ends_with('\u{00B0}')).find_map(|w| number(w.trim_end_matches('\u{00B0}')));
            c.countersink = Some([first_value, degrees]);
        }
    }
    // A frame under a hole's or a round's own size is one more thing asked of it: the size is what
    // is looked for on the model, and the frame is said beside it.
    let frame_at = joined.find(is_frame_symbol);
    let gdt = frame_at.is_some_and(|at| !gives_round_size(joined.get(..at).unwrap_or_default()));
    let hole_words = c.thru
        || c.depth.is_some()
        || c.counterbore.is_some()
        || c.countersink.is_some()
        || upper.contains("TAP")
        || upper.contains("CBORE")
        || upper.contains("CSK")
        || upper.contains("HOLE")
        || joined.contains(['\u{2334}', '\u{2335}']);
    let chamfer = words.iter().any(|w| w.to_ascii_uppercase().starts_with('C') && number(&w[1..]).is_some())
        || (upper.contains(" X ") && c.degrees.is_some_and(|d| (d - 45.0).abs() < 1e-9))
        || upper.contains("CHAMFER");
    // Tags such as a hole table's "A1" or an origin mark's "X0 Y0" are names, not sizes.
    let tag = |w: &str| {
        let letters = w.chars().take_while(char::is_ascii_alphabetic).count();
        let digits = w.chars().skip(letters).count();
        (1..=2).contains(&letters) && (1..=3).contains(&digits) && w.chars().skip(letters).all(|c| c.is_ascii_digit())
    };
    let all_words: Vec<&str> = texts.iter().flat_map(|t| t.split_whitespace()).collect();
    if all_words.iter().all(|w| *w == "+" || tag(w)) && all_words.iter().any(|w| tag(w)) {
        c.value = None;
        c.places = None;
    }
    c.kind = if gdt {
        CalloutKind::Gdt
    } else if c.thread.is_some() {
        CalloutKind::Thread
    } else if hole_words {
        CalloutKind::Hole
    } else if chamfer {
        CalloutKind::Chamfer
    } else if c.radius.is_some() {
        CalloutKind::Radius
    } else if c.degrees.is_some() && c.value == c.degrees {
        CalloutKind::Angle
    } else if c.value.is_some() {
        CalloutKind::Dimension
    } else {
        CalloutKind::Note
    };
    if matches!(c.kind, CalloutKind::Hole | CalloutKind::Thread | CalloutKind::Dimension) {
        c.tolerances_left.extend(within_said(joined.get(..frame_at.unwrap_or(joined.len())).unwrap_or_default()));
        // The frame may run on to more lines; a counterbore or countersink under it is the hole's.
        if let Some(first) = texts.iter().position(|t| t.contains(is_frame_symbol)) {
            let on = texts.iter().enumerate().skip(first).filter(|(i, t)| t.contains(is_frame_symbol) || !cbore_line(t) && !csk_line(*i, t));
            let frame = on.map(|(_, t)| t.as_str()).collect::<Vec<_>>().join(" ");
            let from = frame.find(is_frame_symbol).unwrap_or_default();
            c.tolerances_left.extend(frame.get(from..).map(|f| f.trim().to_owned()));
        }
    }
    c
}

/// A geometric tolerance's own symbol, which starts its frame: position, flatness, perpendicularity.
fn is_frame_symbol(c: char) -> bool {
    matches!(
        c,
        '\u{2316}'
            | '\u{23E5}'
            | '\u{2225}'
            | '\u{27C2}'
            | '\u{2220}'
            | '\u{25CB}'
            | '\u{232D}'
            | '\u{23E4}'
            | '\u{2313}'
            | '\u{2312}'
            | '\u{25CE}'
            | '\u{232F}'
            | '\u{2197}'
            | '\u{2330}'
    )
}

/// Whether what stands before a frame is a round's size: a number with a diameter sign, a thread, or
/// a number with the words of a hole.
fn gives_round_size(own: &str) -> bool {
    let upper = own.to_uppercase();
    let words = || own.split_whitespace();
    let is_count = |w: &str| w.starts_with('(') || w.to_ascii_uppercase().strip_suffix('X').is_some_and(|n| n.chars().all(|c| c.is_ascii_digit()));
    let sized = words().any(|w| !is_count(w) && number(w.trim_start_matches(['\u{2300}', '\u{00D8}', '\u{00F8}'])).is_some());
    let round = own.contains(['\u{2300}', '\u{00D8}', '\u{00F8}']) || ["HOLE", "THRU", "DEEP", "DIA"].iter().any(|w| upper.contains(w));
    (sized && round) || words().any(is_thread)
}

/// A tolerance given in words: "INLINE W/IN .002 [.05]", with the word before that says of what.
fn within_said(own: &str) -> Option<String> {
    let words: Vec<&str> = own.split_whitespace().collect();
    let at = words.iter().position(|w| matches!(w.to_ascii_uppercase().as_str(), "W/IN" | "WITHIN"))?;
    let value = at + 1;
    number(words.get(value)?)?;
    let from = at.saturating_sub(usize::from(at > 0 && words.get(at - 1).is_some_and(|w| w.chars().all(char::is_alphabetic))));
    let to = value + usize::from(words.get(value + 1).is_some_and(|w| w.starts_with('[')));
    Some(words.get(from..=to)?.join(" "))
}

/// "THREE PLACE DECIMAL: .005", "TWO PL. DEC. ± .010", "FRACTIONAL ± 1/16", "ANGULAR ± .5°". A
/// title block's inch and metric columns can stand on one line ("THREE PL. DEC. ± .005 THREE PL.
/// DEC. ± .025"): each starts where its own words start, and takes the first value after them.
fn default_tolerances(line: &str) -> Vec<DefaultTolerance> {
    const STARTS: [&str; 7] = ["ONE", "TWO", "THREE", "FOUR", "FRACTIONAL", "ANGULAR", "DWL"];
    let key = |w: &str| w.trim_matches(|c: char| !c.is_ascii_alphabetic()).to_ascii_uppercase();
    let mut segments: Vec<Vec<&str>> = Vec::new();
    for w in line.split_whitespace() {
        match segments.last_mut() {
            Some(seg) if !STARTS.contains(&key(w).as_str()) => seg.push(w),
            _ if STARTS.contains(&key(w).as_str()) => segments.push(vec![w]),
            _ => {}
        }
    }
    let mut out = Vec::new();
    for seg in segments {
        let head = key(seg[0]);
        let (places, angular, fractional) = match head.as_str() {
            "ONE" => (Some(1), false, false),
            "TWO" => (Some(2), false, false),
            "THREE" => (Some(3), false, false),
            "FOUR" => (Some(4), false, false),
            "FRACTIONAL" => (Some(0), false, true),
            "ANGULAR" => (None, true, false),
            // A dowel position tolerance is not a default for sizes.
            _ => continue,
        };
        let value = seg[1..].iter().flat_map(|w| w.split([':', '\u{00B1}'])).filter_map(|w| number(w.trim_end_matches('\u{00B0}'))).next();
        if let Some(tolerance) = value {
            out.push(DefaultTolerance { places, angular, fractional, tolerance });
        }
    }
    out
}

#[cfg(test)]
#[path = "print_callouts_tests.rs"]
mod tests;
