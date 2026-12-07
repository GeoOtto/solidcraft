//! SolidCraft CAM: engraved text.
//!
//! An [`Engrave`] operation cuts text into a flat face. Its toolpath is one
//! [`MoveKind::TextEngrave`] move, which a post turns into the control's own engraving cycle where
//! there is one (Haas NGC: G47, which cuts the text in the control's own font, counts serial
//! numbers), and otherwise into the plain moves the move carries in
//! `strokes`: the same text in SolidCraft's single-line font ([`font`]).
//!
//! What a Haas G47 line takes, and so what this crate checks, is from Haas's mill programming
//! documentation, G-code reference "G47 Text Engraving (Group 00)" (haascnc.com, Service, Codes
//! and Settings, mill G47; read from the copy in Haas's Mill Operator's Manual, G-codes chapter):
//! - P0 engraves the text of the comment on the same line as written; P1 a serial number that
//!   counts up one each part, its digit count set by one `#` per digit in the comment, the next
//!   number kept in macro variable #599;
//! - X, Y the start of the text; I the angle of rotation, -360 to +360 degrees (default 0); J the
//!   height of the text, in inches, at least 0.001; Z the depth of cut; R the return plane; F the
//!   engraving feed; E the plunge feed;
//! - the characters: letters, digits and a set of punctuation the keypad offers
//!   ([`NATIVE_PUNCTUATION`]).
//!
//! Two limits are the shop's own rules, not Haas's: at most 60 characters and at most 9 serial
//! digits (George's Fusion add-in, Engrave Text (G47), ProShop project readme, 2026-12-04). A date
//! mode is not offered until a Haas page for it is cited.
//!
//! Independence (AGENTS.md ground rules): the font is drawn for SolidCraft; no other font, CAM
//! product or posted program is used for it or for any test value.
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]
#![forbid(unsafe_code)]

pub mod font;

use solidcraft_cam_model::{Engrave, EngraveContent, Finding, FindingKind, Move, MoveKind, Operation, OperationKind, Strategy, Toolpath};

/// The punctuation a Haas G47 line engraves from its comment, besides letters and digits. Left
/// out though G47 takes them: `,` `;` `%` `\` `(` `)` `"` `'`, which end, split or escape a
/// program line or its comment.
pub const NATIVE_PUNCTUATION: &str = " `~!@#$^&*-_=+[]{}|:./<>?";
/// Longest text taken: the shop's rule (George's Fusion add-in, 2026-12-04), not Haas's.
pub const MAX_TEXT_CHARS: usize = 60;
/// Smallest letter height Haas G47 takes (J, 0.001 in), mm.
pub const MIN_HEIGHT: f64 = 0.0254;
/// Most digits a serial number may have (one `#` each): the shop's rule (George's Fusion add-in,
/// 2026-12-04), not Haas's.
pub const MAX_SERIAL_DIGITS: u8 = 9;
/// Largest baseline turn Haas G47 takes (I, 360 degrees), radians.
pub const MAX_ANGLE: f64 = std::f64::consts::TAU;

/// Why an engraving cannot be made. Every message says what to change.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum EngraveError {
    #[error("type the text to engrave")]
    EmptyText,
    #[error("keep the text to {MAX_TEXT_CHARS} characters (it has {0})")]
    TooLong(usize),
    #[error("the engraving cycle can't cut {0}: use letters, numbers, spaces and ` ~ ! @ # $ ^ & * - _ = + [ ] {{ }} | : . / < > ?")]
    Characters(String),
    #[error("a serial number needs 1 to {MAX_SERIAL_DIGITS} digits, not {0}")]
    SerialDigits(u8),
    #[error("{name} must be {rule} (it is {value})")]
    Parameter { name: &'static str, rule: &'static str, value: f64 },
    #[error("operation `{0}` is not an engraving")]
    NotEngraving(String),
    #[error("operation `{0}` engraves while the tool tilts; engrave in a 3-axis or 3+2 operation")]
    MultiAxis(String),
}

/// Whether `text` can go in an engraving: not blank, not too long, and only characters both the
/// Haas cycle and SolidCraft's font take.
pub fn check_text(text: &str) -> Result<(), EngraveError> {
    if text.trim().is_empty() {
        return Err(EngraveError::EmptyText);
    }
    let n = text.chars().count();
    if n > MAX_TEXT_CHARS {
        return Err(EngraveError::TooLong(n));
    }
    let mut bad: Vec<char> = text.chars().filter(|c| !allowed(*c)).collect();
    bad.sort_unstable();
    bad.dedup();
    if !bad.is_empty() {
        let shown: Vec<String> = bad.iter().map(|c| if c.is_whitespace() { format!("{c:?}") } else { c.to_string() }).collect();
        return Err(EngraveError::Characters(shown.join(" ")));
    }
    Ok(())
}

/// Whether one character can be engraved.
pub fn allowed(c: char) -> bool {
    c.is_ascii_alphanumeric() || NATIVE_PUNCTUATION.contains(c)
}

/// Most left-out characters a toolpath's finding lists one by one; the rest are counted.
const LISTED_LEFT_OUT: usize = 10;

/// What an engraving can cut of `content`, and what it leaves out. A text keeps, in order, each
/// character the cycle and the font take; every other one is listed with its place in the text
/// (counted from 1). A serial number is kept whole.
#[must_use]
pub fn cuttable(content: &EngraveContent) -> (EngraveContent, Vec<(usize, char)>) {
    match content {
        EngraveContent::Text { text } => {
            let mut kept = String::with_capacity(text.len());
            let mut left_out = Vec::new();
            for (i, c) in text.chars().enumerate() {
                if allowed(c) {
                    kept.push(c);
                } else {
                    left_out.push((i + 1, c));
                }
            }
            (EngraveContent::Text { text: kept }, left_out)
        }
        EngraveContent::SerialNumber { .. } => (content.clone(), Vec::new()),
    }
}

/// A character as a person reads it in a message: itself, or quoted and escaped when it is a
/// space other than ` ` (a tab, a line end) or a control character.
fn shown_char(c: char) -> String {
    if (c.is_whitespace() && c != ' ') || c.is_control() { format!("{c:?}") } else { c.to_string() }
}

/// The warning for characters left out of an engraving: the text exactly as it will be cut (a
/// changed mark is a wrong part, so the operator reads what the machine writes), then which
/// characters were left out and where (each with its place in the original text).
///
/// A finding's note turns each `{}` into a length, so a `{}` in the kept text is written with an
/// invisible word joiner between its braces: it reads the same and stays as typed.
fn left_out_note(kept: &str, left_out: &[(usize, char)]) -> String {
    let quoted: String = kept.chars().map(shown_char).collect::<String>().replace("{}", "{\u{2060}}");
    let mut named: Vec<String> = left_out.iter().take(LISTED_LEFT_OUT).map(|(at, c)| format!("{} (character {at})", shown_char(*c))).collect();
    if left_out.len() > LISTED_LEFT_OUT {
        named.push(format!("and {} more", left_out.len() - LISTED_LEFT_OUT));
    }
    let them = if left_out.len() == 1 { "it" } else { "them" };
    format!("Engraving \"{quoted}\" (left out: {}; the engraving cycle can't cut {them}).", named.join(", "))
}

/// Check `content` as a G47 line would.
pub fn check_content(content: &EngraveContent) -> Result<(), EngraveError> {
    match content {
        EngraveContent::Text { text } => check_text(text),
        EngraveContent::SerialNumber { digits } if (1..=MAX_SERIAL_DIGITS).contains(digits) => Ok(()),
        EngraveContent::SerialNumber { digits } => Err(EngraveError::SerialDigits(*digits)),
    }
}

/// The text the strokes draw. For a serial number, which the control counts as the program runs,
/// a stand-in with as many digits: zeros ending in 1.
pub fn shown_text(content: &EngraveContent) -> String {
    match content {
        EngraveContent::Text { text } => text.clone(),
        EngraveContent::SerialNumber { digits } => {
            let n = usize::from((*digits).clamp(1, MAX_SERIAL_DIGITS));
            format!("{}1", "0".repeat(n - 1))
        }
    }
}

/// The text laid out in its own frame: baseline along +X from the origin, capitals `height` tall
/// (mm), each stroke a polyline. Characters the font lacks are skipped (check the text first).
pub fn layout(text: &str, height: f64) -> Vec<Vec<[f64; 2]>> {
    let scale = height / font::CAP_UNITS;
    let mut x = 0.0;
    let mut out = Vec::new();
    for c in text.chars() {
        let Some(g) = font::glyph(c) else { continue };
        for s in &g.strokes {
            out.push(s.iter().map(|p| [x + p[0] * scale, p[1] * scale]).collect());
        }
        x += (g.width + font::GAP_UNITS) * scale;
    }
    out
}

/// Length of the text along its baseline (mm), from the first letter's left to the last
/// letter's right, for the box a person drags.
pub fn text_length(text: &str, height: f64) -> f64 {
    let scale = height / font::CAP_UNITS;
    let units: f64 = text.chars().filter_map(font::glyph).map(|g| g.width + font::GAP_UNITS).sum();
    ((units - font::GAP_UNITS) * scale).max(0.0)
}

/// The four corners of the text's box (length along the baseline by `height`), counter-clockwise
/// from `start`, turned by `angle`.
pub fn text_box(content: &EngraveContent, start: [f64; 2], height: f64, angle: f64) -> [[f64; 2]; 4] {
    let len = text_length(&shown_text(content), height);
    [[0.0, 0.0], [len, 0.0], [len, height], [0.0, height]].map(|p| place(p, start, angle))
}

/// A point of the text's own frame placed at `start`, turned by `angle`.
pub fn place(p: [f64; 2], start: [f64; 2], angle: f64) -> [f64; 2] {
    let (s, c) = angle.sin_cos();
    [start[0] + p[0] * c - p[1] * s, start[1] + p[0] * s + p[1] * c]
}

fn positive(name: &'static str, value: f64) -> Result<(), EngraveError> {
    if value.is_finite() && value > 0.0 { Ok(()) } else { Err(EngraveError::Parameter { name, rule: "more than 0", value }) }
}

fn finite(name: &'static str, value: f64) -> Result<(), EngraveError> {
    if value.is_finite() { Ok(()) } else { Err(EngraveError::Parameter { name, rule: "a number", value }) }
}

/// The moves for `e`, cut at `feed` and entered at `plunge_feed` (mm/min): a rapid to the start
/// at the retract plane, then one [`MoveKind::TextEngrave`] whose `to` is the start on the face.
/// Its `strokes` go stroke by stroke: rapid over the stroke's start at the retract plane, feed
/// down to the depth, follow the stroke, rapid back up. A dot (`.`, `!`, `:`) is a stroke of one
/// point: a feed straight down and a rapid back up, which is what a V-bit engraver needs.
pub fn engrave(e: &Engrave, feed: f64, plunge_feed: f64) -> Result<Vec<Move>, EngraveError> {
    check_content(&e.content)?;
    finite("the start X", e.start[0])?;
    finite("the start Y", e.start[1])?;
    finite("the face's Z", e.top)?;
    if !(e.height.is_finite() && e.height >= MIN_HEIGHT) {
        return Err(EngraveError::Parameter { name: "the letter height", rule: "at least 0.0254 mm (0.001 in)", value: e.height });
    }
    positive("the depth", e.depth)?;
    positive("the clearance", e.clearance)?;
    if !(e.angle.is_finite() && e.angle.abs() <= MAX_ANGLE) {
        return Err(EngraveError::Parameter { name: "the angle", rule: "within -360 to 360 degrees", value: e.angle });
    }
    positive("the feed", feed)?;
    positive("the plunge feed", plunge_feed)?;

    let axis = [0.0, 0.0, 1.0];
    let retract = e.top + e.clearance;
    let bottom = e.top - e.depth;
    let mut strokes = Vec::new();
    for stroke in layout(&shown_text(&e.content), e.height) {
        let pts: Vec<[f64; 2]> = stroke.iter().map(|p| place(*p, e.start, e.angle)).collect();
        let (Some(first), Some(last)) = (pts.first(), pts.last()) else { continue };
        strokes.push(Move { kind: MoveKind::Rapid, to: [first[0], first[1], retract], axis, feed: 0.0 });
        strokes.push(Move { kind: MoveKind::Linear, to: [first[0], first[1], bottom], axis, feed: plunge_feed });
        for p in pts.iter().skip(1) {
            strokes.push(Move { kind: MoveKind::Linear, to: [p[0], p[1], bottom], axis, feed });
        }
        strokes.push(Move { kind: MoveKind::Rapid, to: [last[0], last[1], retract], axis, feed: 0.0 });
    }
    Ok(vec![
        Move { kind: MoveKind::Rapid, to: [e.start[0], e.start[1], retract], axis, feed: 0.0 },
        Move {
            kind: MoveKind::TextEngrave {
                content: e.content.clone(),
                height: e.height,
                angle: e.angle,
                depth: e.depth,
                retract,
                plunge_feed,
                sharp_corners: e.sharp_corners,
                strokes,
            },
            to: [e.start[0], e.start[1], e.top],
            axis,
            feed,
        },
    ])
}

/// The toolpath for an engraving operation, with the operation's own feeds, speed and coolant.
/// A 3+2 operation's moves are in its work plane, as for every strategy.
///
/// Characters the cycle can't cut (a pasted `\`, a `(`) are left out and the rest is cut, with a
/// finding naming each one and its place in the text, at the point on the face where the first
/// would have been (George's rule: toolpaths default to a toolpath). The text is refused only
/// when nothing cuttable is left.
pub fn toolpath(op: &Operation) -> Result<Toolpath, EngraveError> {
    let (e, work_plane) = match &op.kind {
        OperationKind::ThreeAxis(Strategy::Engrave(e)) => (e, None),
        OperationKind::Positional { origin, x_axis, z_axis, strategy: Strategy::Engrave(e) } => (e, Some((*origin, *x_axis, *z_axis))),
        OperationKind::MultiAxis(_) | OperationKind::RotaryIndexed { .. } | OperationKind::Wrapped { .. } => {
            return Err(EngraveError::MultiAxis(op.id.clone()));
        }
        _ => return Err(EngraveError::NotEngraving(op.id.clone())),
    };
    let (content, left_out) = cuttable(&e.content);
    let mut findings = Vec::new();
    let kept_engrave;
    let e = if let (Some(&(first, _)), EngraveContent::Text { text }) = (left_out.first(), &content) {
        if text.trim().is_empty() {
            // Nothing cuttable is left: refuse, naming the characters, as the text would be.
            check_content(&e.content)?;
            return Err(EngraveError::EmptyText);
        }
        let before: String = text.chars().take(first - 1).collect();
        let along = if before.is_empty() { 0.0 } else { text_length(&before, e.height) };
        let p = place([along, 0.0], e.start, e.angle);
        findings.push(Finding { at: [p[0], p[1], e.top], kind: FindingKind::note(left_out_note(text, &left_out), &[]) });
        kept_engrave = Engrave { content, ..e.clone() };
        &kept_engrave
    } else {
        e
    };
    Ok(Toolpath {
        operation: op.id.clone(),
        tool: op.tool.clone(),
        spindle_rpm: op.spindle_rpm,
        coolant: op.coolant,
        work_plane,
        moves: engrave(e, op.cutting_feed, op.plunge_feed)?,
        findings,
        rotary_lock: None,
    })
}
