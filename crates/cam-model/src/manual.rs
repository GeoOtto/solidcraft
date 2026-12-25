//! Manual NC entries: a line the CAM does not write by itself, put between two operations (plan
//! `cam-plan/Plan - Manual NC (2026-12-08).md`, Verify Vera's rulings written in).
//!
//! A Manual NC operation ([`crate::Strategy::ManualNc`]) has no tool and makes no cut. Its
//! toolpath ([`ManualNc::toolpath`]) holds one [`crate::MoveKind::Manual`] move whose `to`, `axis`
//! and `feed` are not read. The post finishes the operation before it, writes the action and
//! starts the next operation from nothing (Haas Mill Programming Workbook: `M00`/`M01` p. 19,
//! `G04` p. 48, comments p. 23).
//!
//! Typed lines (pass-through) are the programmer's own code: they are refused only for what would
//! end or break the program (`%`, a program number, `M02`/`M30`/`M99`, unbalanced brackets), and
//! [`moves`] says whether any of them can move the machine or change the tool, which the
//! warning says (typed lines never hold Post: George's card 2026-12-08) ([`crate::FindingKind::ManualPassThrough`]). Words are found
//! by [`words`], never by searching the text.

use serde::{Deserialize, Serialize};

use crate::{Coolant, Finding, FindingKind, Move, MoveKind, Operation, OperationKind, Strategy, Toolpath};

/// Most characters in a comment or a stop's note: the posts write a comment of at most 60.
pub const MANUAL_TEXT_MAX: usize = 60;
/// Most typed lines in one pass-through entry.
pub const MANUAL_LINES_MAX: usize = 50;
/// Most characters in one typed line.
pub const MANUAL_LINE_MAX: usize = 120;
/// The shortest dwell, seconds (Haas `P.001`, workbook p. 48).
pub const DWELL_MIN: f64 = 0.001;
/// The longest dwell, seconds (Haas `P1000.0`, workbook p. 48).
pub const DWELL_MAX: f64 = 1000.0;
/// The largest tool break check tolerance, mm: a tool shorter than its offset by more than this
/// is broken whatever was typed (plan "Manual NC finish").
pub const BREAK_TOLERANCE_MAX: f64 = 5.0;

/// What a Manual NC entry does. Saved tagged `action`, snake_case.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum ManualAction {
    /// A note for the operator in the program, `(TEXT)`. Changes nothing on the control.
    Comment { text: String },
    /// Program stop (`M00`): spindle and coolant off, wait for Cycle Start. `text` (may be empty)
    /// is written as a comment just before it, saying what to do.
    Stop {
        #[serde(default)]
        text: String,
    },
    /// Optional stop (`M01`): a stop only while the operator has Optional Stop on.
    OptionalStop,
    /// A pause with the axes still (`G04 P<seconds>`), seconds.
    Dwell { seconds: f64 },
    /// Lines of G-code typed by hand, posted as typed.
    PassThrough { lines: Vec<String> },
    /// A tool break check: the tool is measured on the machine's tool setter and the program
    /// stops with an alarm when it reads shorter than its length offset by more than
    /// `tolerance` (mm). `tool` is a tool id; `None` (the usual case) checks the tool of the
    /// nearest operation before this entry in its setup, found when the toolpath is made
    /// ([`ManualNc::with_tool_before`]), so moving the entry follows the tool before it (plan
    /// "Manual NC finish", 2026-12-21).
    BreakCheck {
        #[serde(default)]
        tool: Option<String>,
        tolerance: f64,
    },
}

/// A Manual NC operation's settings ([`crate::Strategy::ManualNc`]).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ManualNc {
    #[serde(flatten)]
    pub action: ManualAction,
}

/// One word of a typed line: its letter (upper case) and its number, `None` when the letter is
/// followed by something other than a plain number (a macro variable `#1`, an expression).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Word {
    pub letter: char,
    pub number: Option<f64>,
}

/// The words of one typed line, in order. Text in `( )` is a comment and skipped; text in `[ ]`
/// is an expression and skipped (its function names are not words); spaces between a letter and
/// its number are allowed (`M 30` is `M30`), and a number is read as a number (`M030` is `M30`,
/// `M300` is not). Anything that is neither a letter nor a comment nor an expression (`#`, `=`,
/// `*`, digits after a macro variable...) is skipped.
///
/// # Errors
/// An unclosed or unopened `(` or `[`, a `(` inside a comment, in words.
pub fn words(line: &str) -> Result<Vec<Word>, String> {
    let chars: Vec<char> = line.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        match c {
            '(' => {
                let Some(end) = chars[i + 1..].iter().position(|&d| d == ')' || d == '(') else {
                    return Err("a comment `(` is not closed with `)`".into());
                };
                if chars[i + 1 + end] == '(' {
                    return Err("a `(` inside a comment".into());
                }
                i += end + 2;
            }
            ')' => return Err("a `)` with no `(` before it".into()),
            '[' => {
                let mut depth = 0usize;
                let mut j = i;
                loop {
                    match chars.get(j) {
                        None => return Err("an expression `[` is not closed with `]`".into()),
                        Some('[') => depth += 1,
                        Some(']') => {
                            depth -= 1;
                            if depth == 0 {
                                break;
                            }
                        }
                        Some('(') => return Err("a `(` inside an expression".into()),
                        Some(_) => {}
                    }
                    j += 1;
                }
                i = j + 1;
            }
            ']' => return Err("a `]` with no `[` before it".into()),
            '#' => {
                // A macro variable: `#` and its number are not a word.
                i += 1;
                while i < chars.len() && (chars[i].is_ascii_digit() || chars[i] == '.' || chars[i] == ' ') {
                    i += 1;
                }
            }
            c if c.is_ascii_alphabetic() => {
                let letter = c.to_ascii_uppercase();
                let mut j = i + 1;
                while j < chars.len() && chars[j] == ' ' {
                    j += 1;
                }
                let start = j;
                if j < chars.len() && (chars[j] == '+' || chars[j] == '-') {
                    j += 1;
                }
                while j < chars.len() && (chars[j].is_ascii_digit() || chars[j] == '.') {
                    j += 1;
                }
                let text: String = chars[start..j].iter().collect();
                let number = if text.chars().any(|d| d.is_ascii_digit()) { text.parse::<f64>().ok() } else { None };
                out.push(Word { letter, number });
                i = if number.is_some() { j } else { i + 1 };
            }
            _ => i += 1,
        }
    }
    Ok(out)
}

fn is(w: &Word, letter: char, numbers: &[f64]) -> bool {
    w.letter == letter && w.number.is_some_and(|n| numbers.contains(&n))
}

/// Whether any of `lines` can move the machine, change the tool, or change where zero is or how
/// numbers read (so the warning says to run them single block first): an axis word (`X Y Z A B C
/// U V W`), `G28`, `G30` or `G53`, a `T` word or `M06`, a call whose moves are unseen (`G65`,
/// `M97`, `M98`), or `G10`, `G20`/`G21`, `G51`, `G52`, `G68`, `G92`, `G93` (Verify Vera on #312). A line that does not read (unbalanced brackets) counts as moving: it is refused
/// by [`ManualNc::check`] anyway.
#[must_use]
pub fn moves(lines: &[String]) -> bool {
    lines.iter().any(|l| match words(l) {
        Err(_) => true,
        Ok(ws) => ws.iter().any(|w| {
            matches!(w.letter, 'X' | 'Y' | 'Z' | 'A' | 'B' | 'C' | 'U' | 'V' | 'W' | 'T')
                || is(w, 'G', &[10.0, 20.0, 21.0, 28.0, 30.0, 51.0, 52.0, 53.0, 65.0, 68.0, 92.0, 93.0])
                || is(w, 'M', &[6.0, 97.0, 98.0])
        }),
    })
}

/// The numbers of the tools `lines` put in the spindle, in order: each `M06` with the `T` before
/// it (on its line or an earlier one). A `T` in a macro call (`G65`, `G66`) is that macro's own
/// and is passed over, as is an `M06` with no `T` typed before it and a line that does not read.
#[must_use]
pub fn tools_called(lines: &[String]) -> Vec<u32> {
    let mut out: Vec<u32> = Vec::new();
    let mut next = None;
    for ws in lines.iter().filter_map(|l| words(l).ok()) {
        if ws.iter().any(|w| is(w, 'G', &[65.0, 66.0])) {
            continue;
        }
        // The first `T` of a line is the tool to load; a Mazak's second is the one to make ready.
        let whole = |w: &Word| w.number.filter(|n| *n >= 1.0 && *n <= f64::from(u32::MAX) && n.fract() == 0.0).map(|n| n as u32);
        if let Some(t) = ws.iter().find(|w| w.letter == 'T') {
            next = whole(t);
        }
        if ws.iter().any(|w| is(w, 'M', &[6.0]))
            && let Some(t) = next.take()
        {
            out.push(t);
        }
    }
    out
}

fn check_text(name: &str, text: &str, may_be_empty: bool) -> Result<(), String> {
    if !may_be_empty && text.trim().is_empty() {
        return Err(format!("`{name}` must say something"));
    }
    if text.chars().count() > MANUAL_TEXT_MAX {
        return Err(format!("`{name}` must be at most {MANUAL_TEXT_MAX} characters"));
    }
    if let Some(bad) = text.chars().find(|c| !(c.is_ascii_alphanumeric() || " .,-+/:=#_'\"".contains(*c))) {
        return Err(format!("`{name}` can't hold {bad:?}: a control comment takes letters, digits, spaces and . , - + / : = # _ ' \""));
    }
    Ok(())
}

impl ManualNc {
    /// The numbers of the tools the entry's typed lines put in the spindle ([`tools_called`]);
    /// none for any other entry.
    #[must_use]
    pub fn tools_called(&self) -> Vec<u32> {
        match &self.action {
            ManualAction::PassThrough { lines } => tools_called(lines),
            _ => Vec::new(),
        }
    }

    /// Checks the entry, saying the first thing wrong in words.
    ///
    /// # Errors
    /// Empty or too-long text, a character a control comment can't hold, a dwell outside
    /// `P.001`..`P1000.0`, a break check with a blank tool or a tolerance not above 0 and at most
    /// [`BREAK_TOLERANCE_MAX`], or typed lines that are empty, too many or too long, not printable
    /// ASCII, unbalanced, or that hold `%`, a program number (`O` first) or `M02`/`M30`/`M99`.
    pub fn check(&self) -> Result<(), String> {
        match &self.action {
            ManualAction::Comment { text } => check_text("text", text, false),
            ManualAction::Stop { text } => check_text("text", text, true),
            ManualAction::OptionalStop => Ok(()),
            ManualAction::Dwell { seconds } => {
                if seconds.is_finite() && (DWELL_MIN..=DWELL_MAX).contains(seconds) {
                    Ok(())
                } else {
                    Err(format!("`seconds` of a dwell must be from {DWELL_MIN} to {DWELL_MAX}"))
                }
            }
            ManualAction::BreakCheck { tool, tolerance } => {
                if tool.as_deref().is_some_and(|t| t.trim().is_empty()) {
                    return Err("`tool` of a break check must name a tool, or be left out for the tool before it".into());
                }
                if tolerance.is_finite() && *tolerance > 0.0 && *tolerance <= BREAK_TOLERANCE_MAX {
                    Ok(())
                } else {
                    Err(format!("`tolerance` of a break check must be above 0 and at most {BREAK_TOLERANCE_MAX} mm"))
                }
            }
            ManualAction::PassThrough { lines } => {
                if lines.is_empty() || lines.len() > MANUAL_LINES_MAX {
                    return Err(format!("typed lines: 1 to {MANUAL_LINES_MAX}"));
                }
                for (n, raw) in lines.iter().enumerate() {
                    let line = raw.trim();
                    let at = n + 1;
                    if line.is_empty() {
                        return Err(format!("typed line {at} is empty"));
                    }
                    if line.chars().count() > MANUAL_LINE_MAX {
                        return Err(format!("typed line {at} is over {MANUAL_LINE_MAX} characters"));
                    }
                    if !line.chars().all(|c| (' '..='~').contains(&c)) {
                        return Err(format!("typed line {at} holds a character a control can't read"));
                    }
                    if line.contains('%') {
                        return Err(format!("typed line {at} holds `%`, which ends the program file on the control"));
                    }
                    let ws = words(line).map_err(|e| format!("typed line {at}: {e}"))?;
                    if ws.first().is_some_and(|w| w.letter == 'O' && w.number.is_some()) {
                        return Err(format!("typed line {at} starts with a program number; the post writes its own"));
                    }
                    if let Some(w) = ws.iter().find(|w| is(w, 'M', &[2.0, 30.0, 99.0])) {
                        let m = w.number.unwrap_or_default();
                        return Err(format!("typed line {at} holds M{m:02}, which ends the program; the post writes its own end"));
                    }
                }
                Ok(())
            }
        }
    }

    /// The toolpath of a Manual NC operation: no tool, no speed, no coolant, one
    /// [`MoveKind::Manual`] move. A pass-through carries a
    /// [`FindingKind::ManualPassThrough`] (a warning; it never holds Post).
    ///
    /// # Errors
    /// An operation that is not a 3-axis Manual NC one (a tilted plane means nothing to it), or
    /// an entry [`ManualNc::check`] refuses.
    pub fn toolpath(op: &Operation) -> Result<Toolpath, String> {
        let manual = match &op.kind {
            OperationKind::ThreeAxis(Strategy::ManualNc(m)) => m,
            OperationKind::Positional { strategy: Strategy::ManualNc(_), .. } => {
                return Err(format!("operation {:?}: a Manual NC entry has no work plane", op.id));
            }
            _ => return Err(format!("operation {:?} is not a Manual NC entry", op.id)),
        };
        manual.check().map_err(|e| format!("operation {:?}: {e}", op.id))?;
        let findings = match &manual.action {
            ManualAction::PassThrough { lines } => vec![Finding {
                at: [0.0; 3],
                kind: FindingKind::ManualPassThrough { lines: u32::try_from(lines.len()).unwrap_or(u32::MAX), moves: moves(lines) },
            }],
            _ => Vec::new(),
        };
        Ok(Toolpath {
            operation: op.id.clone(),
            tool: String::new(),
            spindle_rpm: 0.0,
            coolant: Coolant::Off,
            work_plane: None,
            moves: vec![Move {
                role: crate::MoveRole::Auto,
                kind: MoveKind::Manual { action: manual.action.clone() },
                to: [0.0; 3],
                axis: [0.0, 0.0, 1.0],
                feed: 0.0,
            }],
            findings,
            control_profile: None,
        })
    }

    /// Gives a break check that names no tool the tool it checks: `before`, the tool id of the
    /// nearest operation before the entry in its setup that has a tool. With none before it the
    /// toolpath gets a [`FindingKind::NotMade`] ("no tool before it to check"), so Post leaves
    /// the entry out with that warning and posts the rest (George's go-through rule). Any other
    /// toolpath is left as it is.
    pub fn with_tool_before(tp: &mut Toolpath, before: Option<&str>) {
        let mut missing = false;
        for m in &mut tp.moves {
            if let MoveKind::Manual { action: ManualAction::BreakCheck { tool, .. } } = &mut m.kind
                && tool.is_none()
            {
                match before {
                    Some(t) => *tool = Some(t.to_string()),
                    None => missing = true,
                }
            }
        }
        if missing {
            tp.findings.push(Finding {
                at: [0.0; 3],
                kind: FindingKind::NotMade { why: "The tool break check has no tool before it to check".into(), lengths: Vec::new() },
            });
        }
    }
}
