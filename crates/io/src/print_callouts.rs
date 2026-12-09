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

/// Pieces on one baseline closer than this many ems join into one line.
const LINE_GAP_EMS: f64 = 1.5;
/// A line this many ems or less under another (baseline to baseline) may continue it.
const NEXT_LINE_EMS: f64 = 1.9;
/// A piece this much smaller than a value may be its stacked tolerance.
const STACK_SIZE_SHARE: f64 = 0.9;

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
    /// A value in brackets after it: the same size in the print's other unit.
    pub bracketed: Option<f64>,
    /// Deviations from the value as written: upper, then lower (signed).
    pub deviations: Option<[f64; 2]>,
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
}

fn join(pieces: &[Piece]) -> String {
    let mut sorted: Vec<&Piece> = pieces.iter().collect();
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
    // Spans by reading direction, in whole degrees.
    let mut directions: Vec<(i64, Vec<&TextSpan>)> = Vec::new();
    for s in &page.spans {
        let key = s.angle.round() as i64;
        match directions.iter_mut().find(|(k, _)| *k == key) {
            Some((_, list)) => list.push(s),
            None => directions.push((key, vec![s])),
        }
    }
    let mut found = Vec::new();
    for (key, spans) in directions {
        let (c, s) = ((key as f64).to_radians().cos(), (key as f64).to_radians().sin());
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
        for lines in blocks(lines_of(stacked(pieces))) {
            found.push(read_block(page.number, key as f64, &lines));
        }
    }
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
    pieces.sort_by(|a, b| b.size.total_cmp(&a.size).then(a.u0.total_cmp(&b.u0)));
    let mut taken = vec![false; pieces.len()];
    let mut lines = Vec::new();
    for i in 0..pieces.len() {
        if taken[i] {
            continue;
        }
        taken[i] = true;
        let main = pieces[i].clone();
        let mut line = Line { pieces: vec![main.clone()], upper: Vec::new(), lower: Vec::new() };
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
                    if near_end && dv > -0.7 * main.size && dv < 1.2 * main.size {
                        taken[j] = true;
                        end = end.max(p.u1);
                        if dv > 0.25 * main.size { line.upper.push(p.clone()) } else { line.lower.push(p.clone()) }
                        grew = true;
                    }
                }
                if !grew {
                    break;
                }
            }
        }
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
        let joined = out.iter_mut().rev().take(64).find(|l| {
            let s = l.size().max(size);
            (l.v() - line.v()).abs() <= 0.3 * s && line.u0() - l.u1() <= LINE_GAP_EMS * s && l.u0() - line.u1() <= LINE_GAP_EMS * s
        });
        match joined {
            Some(l) => {
                l.pieces.extend(line.pieces);
                l.upper.extend(line.upper);
                l.lower.extend(line.lower);
            }
            None => out.push(line),
        }
    }
    out
}

fn has_words(text: &str) -> bool {
    let letters = text.chars().filter(|c| c.is_alphabetic()).count();
    let symbols = text.chars().any(|c| matches!(c, '\u{00B0}' | '\u{2300}' | '\u{00D8}' | '\u{2334}' | '\u{2335}' | '\u{21A7}' | '(' | '['));
    letters >= 1 || symbols
}

/// A line just under another continues it when it carries words.
fn blocks(mut lines: Vec<Line>) -> Vec<Vec<Line>> {
    lines.sort_by(|a, b| b.v().total_cmp(&a.v()).then(a.u0().total_cmp(&b.u0())));
    let mut out: Vec<Vec<Line>> = Vec::new();
    for line in lines {
        let text = line.text();
        let fits = out.iter_mut().rev().take(64).find(|block| {
            let Some(last) = block.last() else { return false };
            let s = last.size().max(line.size());
            let drop = last.v() - line.v();
            let overlap = line.u0() <= last.u1() + 0.5 * s && line.u1() >= last.u0() - 0.5 * s;
            let near_left = (line.u0() - last.u0()).abs() <= 3.0 * s;
            drop > 0.5 * s && drop <= NEXT_LINE_EMS * s && overlap && near_left && has_words(&text) && !is_tolerance_note(&last.text())
        });
        match fits {
            Some(block) => block.push(line),
            None => out.push(vec![line]),
        }
    }
    out
}

fn is_tolerance_note(text: &str) -> bool {
    let t = text.to_ascii_uppercase();
    ["DECIMAL", "PL. DEC", "PL DEC", "PLACE", "FRACTIONAL", "ANGULAR", "TOLERANCES"].iter().any(|k| t.contains(k))
}

/// A number as written: ".177", "1.500", "69", "1/8", "1-1/2".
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
    let fraction_pitch = t.contains('/') && t.contains('-') && t.split('-').nth(1).is_some_and(|p| p.chars().take_while(char::is_ascii_digit).count() >= 2);
    metric || numbered || unified || fraction_pitch
}

fn read_block(page: u32, angle: f64, lines: &[Line]) -> Callout {
    let texts: Vec<String> = lines.iter().map(Line::text).collect();
    let all: Vec<&Piece> = lines.iter().flat_map(|l| l.pieces.iter().chain(&l.upper).chain(&l.lower)).collect();
    let lo = [all.iter().map(|p| p.lo[0]).fold(f64::INFINITY, f64::min), all.iter().map(|p| p.lo[1]).fold(f64::INFINITY, f64::min)];
    let hi = [all.iter().map(|p| p.hi[0]).fold(f64::NEG_INFINITY, f64::max), all.iter().map(|p| p.hi[1]).fold(f64::NEG_INFINITY, f64::max)];
    let joined = texts.join(" ");
    let upper = joined.to_uppercase();
    let words: Vec<&str> = joined.split_whitespace().collect();
    let mut c = Callout {
        number: 0,
        page,
        kind: CalloutKind::Note,
        lines: texts.clone(),
        box_mm: [lo, hi],
        angle,
        count: None,
        value: None,
        bracketed: None,
        deviations: None,
        diameter_sign: joined.contains(['\u{2300}', '\u{00D8}', '\u{00F8}']),
        thru: upper.contains("THRU"),
        depth: None,
        thread: None,
        radius: None,
        degrees: None,
        qualifiers: Vec::new(),
        defaults: Vec::new(),
    };
    if is_tolerance_note(&joined) {
        c.kind = CalloutKind::ToleranceNote;
        c.defaults = texts.iter().filter_map(|t| default_tolerance(t)).collect();
        return c;
    }
    // The count: "4X", "4 X", "(4)" or "4 PL".
    for (i, w) in words.iter().enumerate() {
        let up = w.to_ascii_uppercase();
        let n = if let Some(n) = up.strip_suffix('X').filter(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit())) {
            n.parse().ok()
        } else if up.starts_with('(') && up.ends_with(')') {
            up[1..up.len() - 1].parse().ok()
        } else if up.chars().all(|c| c.is_ascii_digit()) && words.get(i + 1).is_some_and(|n| matches!(n.to_ascii_uppercase().as_str(), "X" | "PL" | "PL." | "PLACES" | "HOLES")) {
            up.parse().ok()
        } else {
            None
        };
        if n.is_some() {
            c.count = n;
            break;
        }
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
    if let Some(i) = value_word {
        let w = words[i];
        let body = w.trim_start_matches(['\u{2300}', '\u{00D8}']);
        c.value = number(body.trim_start_matches(['R', 'C']));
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
        // The value before it, past a bracketed value in the other unit.
        c.depth = words[..i].iter().rev().find(|w| !w.starts_with('[') && !w.ends_with(']')).and_then(|w| number(w));
    }
    if let Some(i) = words.iter().position(|w| w.starts_with('\u{21A7}')) {
        c.depth = number(words[i].trim_start_matches('\u{21A7}')).or_else(|| words.get(i + 1).and_then(|w| number(w)));
    }
    let upper_dev = lines.iter().find(|l| !l.upper.is_empty()).and_then(|l| deviation(&l.upper));
    let lower_dev = lines.iter().find(|l| !l.lower.is_empty()).and_then(|l| deviation(&l.lower));
    c.deviations = match (upper_dev, lower_dev) {
        (Some(u), Some(l)) => Some([u, if l > 0.0 && !join(&lines.iter().flat_map(|l| l.lower.clone()).collect::<Vec<_>>()).contains('+') { -l } else { l }]),
        _ => words.iter().find_map(|w| w.strip_prefix('\u{00B1}').and_then(number)).map(|t| [t, -t]),
    };
    let gdt = joined.chars().any(|c| matches!(c, '\u{2316}' | '\u{23E5}' | '\u{2225}' | '\u{27C2}' | '\u{2220}' | '\u{25CB}' | '\u{232D}' | '\u{23E4}' | '\u{2313}' | '\u{2312}' | '\u{25CE}' | '\u{232F}' | '\u{2197}' | '\u{2330}'));
    let hole_words = c.thru || c.depth.is_some() || upper.contains("TAP") || upper.contains("CBORE") || upper.contains("CSK") || upper.contains("HOLE") || joined.contains(['\u{2334}', '\u{2335}']);
    let chamfer = words.iter().any(|w| w.to_ascii_uppercase().starts_with('C') && number(&w[1..]).is_some()) || (upper.contains(" X ") && c.degrees.is_some_and(|d| (d - 45.0).abs() < 1e-9)) || upper.contains("CHAMFER");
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
    c
}

/// "THREE PLACE DECIMAL: .005", "TWO PL. DEC. ± .010", "FRACTIONAL ± 1/16", "ANGULAR ± .5°".
fn default_tolerance(line: &str) -> Option<DefaultTolerance> {
    let up = line.to_ascii_uppercase();
    let places = [("ONE", 1u8), ("TWO", 2), ("THREE", 3), ("FOUR", 4)].iter().find(|(w, _)| up.contains(w)).map(|(_, n)| *n);
    let angular = up.contains("ANGULAR");
    let fractional = up.contains("FRACTIONAL");
    if places.is_none() && !angular && !fractional {
        return None;
    }
    let tolerance = line.split([':', ' ', '\u{00B1}']).filter_map(|w| number(w.trim_end_matches('\u{00B0}'))).next_back()?;
    Some(DefaultTolerance { places: if fractional { Some(0) } else { places }, angular, fractional, tolerance })
}

#[cfg(test)]
#[path = "print_callouts_tests.rs"]
mod tests;
