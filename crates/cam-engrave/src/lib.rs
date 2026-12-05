//! SolidCraft CAM: engraved text.
//!
//! An [`Engrave`] operation cuts text into a flat face. Its toolpath is one
//! [`MoveKind::TextEngrave`] move, which a post turns into the control's own engraving cycle where
//! there is one (Haas NGC: G47, which cuts the text in the control's own font, counts serial
//! numbers and writes the date), and otherwise into the plain moves the move carries in
//! `strokes`: the same text in SolidCraft's single-line font ([`font`]).
//!
//! What a Haas G47 line takes, and so what this crate checks, comes from Haas's mill programming
//! documentation: text, serial number (P1, one `#` per digit) and date and time (P2); X and Y the
//! start of the text, I the angle (-360 to 360 degrees), J the letter height (at least 0.001 in),
//! Z the depth, R the return plane, F the feed and E the plunge feed. The characters allowed are
//! the ones a G47 comment takes, less the ones a program line cannot carry. The rules match the
//! shop's own Fusion add-in (Engrave Text (G47), in the ProShop project), written from the same
//! Haas pages.
//!
//! Independence (AGENTS.md ground rules): the font is drawn for SolidCraft; no other font, CAM
//! product or posted program is used for it or for any test value.
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]
#![forbid(unsafe_code)]

pub mod font;

use solidcraft_cam_model::{Engrave, EngraveContent, Move, MoveKind, Operation, OperationKind, Strategy, Toolpath};

/// The punctuation a Haas G47 line engraves from its comment, besides letters and digits. Left
/// out though G47 takes them: `,` `;` `%` `\` `(` `)` `"` `'`, which end, split or escape a
/// program line or its comment.
pub const NATIVE_PUNCTUATION: &str = " `~!@#$^&*-_=+[]{}|:./<>?";
/// Longest text taken, the shop's rule from its Fusion add-in.
pub const MAX_TEXT_CHARS: usize = 60;
/// Smallest letter height Haas G47 takes (J, 0.001 in), mm.
pub const MIN_HEIGHT: f64 = 0.0254;
/// Most digits a serial number may have (one `#` each).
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

/// Check `content` as a G47 line would.
pub fn check_content(content: &EngraveContent) -> Result<(), EngraveError> {
    match content {
        EngraveContent::Text { text } => check_text(text),
        EngraveContent::SerialNumber { digits } if (1..=MAX_SERIAL_DIGITS).contains(digits) => Ok(()),
        EngraveContent::SerialNumber { digits } => Err(EngraveError::SerialDigits(*digits)),
        EngraveContent::DateTime => Ok(()),
    }
}

/// The text the strokes draw. For a serial number and the date, which the control fills in as
/// the program runs, a stand-in of the same kind: zeros ending in 1 for the serial number, and
/// `00-00-00 00:00` for the date (an assumed length; the control's own format decides).
pub fn shown_text(content: &EngraveContent) -> String {
    match content {
        EngraveContent::Text { text } => text.clone(),
        EngraveContent::SerialNumber { digits } => {
            let n = usize::from((*digits).clamp(1, MAX_SERIAL_DIGITS));
            format!("{}1", "0".repeat(n - 1))
        }
        EngraveContent::DateTime => "00-00-00 00:00".to_string(),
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
/// down to the depth, follow the stroke, rapid back up.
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
pub fn toolpath(op: &Operation) -> Result<Toolpath, EngraveError> {
    let (e, work_plane) = match &op.kind {
        OperationKind::ThreeAxis(Strategy::Engrave(e)) => (e, None),
        OperationKind::Positional { origin, x_axis, z_axis, strategy: Strategy::Engrave(e) } => (e, Some((*origin, *x_axis, *z_axis))),
        OperationKind::MultiAxis(_) => return Err(EngraveError::MultiAxis(op.id.clone())),
        _ => return Err(EngraveError::NotEngraving(op.id.clone())),
    };
    Ok(Toolpath {
        operation: op.id.clone(),
        tool: op.tool.clone(),
        spindle_rpm: op.spindle_rpm,
        coolant: op.coolant,
        work_plane,
        moves: engrave(e, op.cutting_feed, op.plunge_feed)?,
    })
}
