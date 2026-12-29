//! The names a toolpath's typed values may use for its own tool's sizes: a bottom height typed
//! `-flute`, `-flute length` or `-flute + .02` goes by the tool on the toolpath. A size the tool does
//! not have is `None`, never 0; a corner radius of 0 is a square end's own size, though not one a
//! form lists.
//!
//! Each has a name with no spaces, which a list puts in the box, the ways a machinist writes it, and
//! the `tool_...` spelling programmers bring from other CAM systems.

use std::borrow::Cow;

use solidcraft_cam_model::Tool;

/// What a name stands for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Size {
    /// mm.
    Length(f64),
    /// Radians.
    Angle(f64),
    Number(f64),
}

impl Size {
    fn of(self) -> f64 {
        match self {
            Size::Length(v) | Size::Angle(v) | Size::Number(v) => v,
        }
    }
}

/// One size of a tool, with every name that reads as it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Word {
    /// The name a list offers.
    pub name: &'static str,
    /// Other names without spaces.
    others: &'static [&'static str],
    /// Ways it is written in more than one word, in small letters, words one space apart.
    said: &'static [&'static str],
    /// The spelling other CAM systems use: always the tool's, whatever the design has.
    pub long: &'static str,
}

const fn word(name: &'static str, others: &'static [&'static str], said: &'static [&'static str], long: &'static str) -> Word {
    Word { name, others, said, long }
}

/// Every word, in the order a form lists them: lengths before what few boxes take.
pub const WORDS: [Word; 9] = [
    word("diameter", &["dia"], &["tool diameter"], "tool_diameter"),
    word("corner_radius", &["radius"], &["corner radius"], "tool_cornerRadius"),
    word("flute_length", &["flute"], &["flute length"], "tool_fluteLength"),
    word("stickout", &["stick_out"], &["stick-out", "stick out"], "tool_bodyLength"),
    word("shoulder", &["shoulder_length"], &["shoulder length"], "tool_shoulderLength"),
    word("shank", &["shank_diameter"], &["shank diameter"], "tool_shaftDiameter"),
    word("pitch", &["thread_pitch"], &["thread pitch"], "tool_threadPitch"),
    word("flutes", &[], &["number of flutes"], "tool_numberOfFlutes"),
    word("tip_angle", &[], &["tip angle"], "tool_tipAngle"),
];

impl Word {
    /// `tool`'s size, when it has one.
    pub fn size(self, tool: &Tool) -> Option<Size> {
        let v = match self.name {
            "diameter" => Size::Length(tool.diameter),
            "corner_radius" => Size::Length(tool.corner_radius),
            "flute_length" => Size::Length(tool.flute_length),
            "stickout" => Size::Length(tool.body_length),
            "flutes" => Size::Number(f64::from(tool.flutes)),
            "shoulder" => Size::Length(tool.shoulder_length),
            "shank" => Size::Length(tool.shaft_diameter),
            "tip_angle" => Size::Angle(tool.tip_angle?),
            _ => Size::Length(tool.thread_pitch?),
        };
        let square = self.name == "corner_radius" && v.of() == 0.0;
        (v.of().is_finite() && (v.of() > 0.0 || square)).then_some(v)
    }

    /// Whether `typed`, the start of a name, or of one of its words,
    /// is on its way to this one. The long spelling counts once
    /// its `tool` is there: every word would answer to a `t` otherwise.
    pub fn starts_with(self, typed: &str) -> bool {
        let typed = typed.to_lowercase();
        if typed.starts_with("tool") && self.long.to_lowercase().starts_with(&typed) {
            return true;
        }
        self.name.split('_').chain(self.others.iter().copied()).chain(self.said.iter().copied()).chain([self.name]).any(|n| n.starts_with(&typed))
    }
}

/// The words `tool` has a size for, each with it.
pub fn of(tool: &Tool) -> Vec<(Word, Size)> {
    WORDS.into_iter().filter_map(|w| Some((w, w.size(tool).filter(|v| v.of() > 0.0)?))).collect()
}

/// The word `name` is, however its letters are cased, and whether it is the spelling that is always
/// the tool's.
pub fn find(name: &str) -> Option<(Word, bool)> {
    let is = |n: &&str| n.eq_ignore_ascii_case(name);
    WORDS.into_iter().find_map(|w| {
        if is(&w.long) {
            return Some((w, true));
        }
        std::iter::once(&w.name).chain(w.others).any(is).then_some((w, false))
    })
}

fn in_name(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '.'
}

/// The names in more than one word at `text`'s start: the word, and how many bytes it takes. One
/// with a dash is a subtraction where `is_own` knows both its sides.
fn said_at(text: &str, is_own: &dyn Fn(&str) -> bool) -> Option<(Word, usize)> {
    let subtraction = |said: &str| said.split_once('-').is_some_and(|(a, b)| is_own(a) && is_own(b));
    let names = WORDS.into_iter().flat_map(|w| w.said.iter().map(move |said| (w, *said)));
    names.filter(|(_, said)| !subtraction(said)).find_map(|(w, said)| {
        let mut rest = text;
        for (i, part) in said.split(' ').enumerate() {
            if i > 0 {
                let after = rest.trim_start_matches(' ');
                if after.len() == rest.len() {
                    return None;
                }
                rest = after;
            }
            let head = rest.get(..part.len()).filter(|head| head.eq_ignore_ascii_case(part))?;
            rest = rest.get(head.len()..)?;
        }
        (!rest.starts_with(in_name)).then(|| (w, text.len() - rest.len()))
    })
}

/// The start of a name in more than one word that ends `text` ("flute l" in `-flute l`), from the
/// byte it starts at; `None` when what is typed last is one word.
pub fn being_said(text: &str) -> Option<&str> {
    if !text.ends_with(in_name) {
        return None;
    }
    let small = text.to_lowercase();
    if small.len() != text.len() {
        return None;
    }
    WORDS
        .into_iter()
        .flat_map(|w| w.said)
        .flat_map(|said| said.char_indices().map(move |(at, c)| said.get(..at + c.len_utf8()).unwrap_or(said)))
        .filter(|part| part.contains([' ', '-']) && small.ends_with(*part))
        .filter_map(|part| text.split_at_checked(text.len() - part.len()))
        .filter(|(before, _)| !before.ends_with(in_name))
        .map(|(_, part)| part)
        .max_by_key(|part| part.len())
}

/// `text` with each name written in more than one word ("flute length", "stick-out") in the
/// spelling that is always the tool's: no name of a design has a space or a dash in it. `is_own`
/// says which names the design has: with its own `stick` and `out`, `stick-out` is one less the other.
pub fn one_word<'a>(text: &'a str, is_own: &dyn Fn(&str) -> bool) -> Cow<'a, str> {
    let mut out = String::new();
    let mut taken = 0;
    let mut before = ' ';
    for (at, c) in text.char_indices() {
        if at >= taken
            && !in_name(before)
            && let Some((w, len)) = text.get(at..).and_then(|rest| said_at(rest, is_own))
        {
            out.push_str(text.get(taken..at).unwrap_or_default());
            out.push_str(w.long);
            taken = at + len;
        }
        before = c;
    }
    if taken == 0 {
        return Cow::Borrowed(text);
    }
    out.push_str(text.get(taken..).unwrap_or_default());
    Cow::Owned(out)
}

/// `text` with every name of a tool's size in the spelling that is always the tool's, but for those
/// that `is_own` says are the design's own: what it means no longer changes with the design's names.
pub fn always_the_tools(text: &str, is_own: &dyn Fn(&str) -> bool) -> String {
    let text = one_word(text, is_own);
    let mut out = String::new();
    for piece in text.split_inclusive(|c: char| !in_name(c)) {
        let name = piece.trim_end_matches(|c: char| !in_name(c));
        match find(name).filter(|(_, always)| !always && !is_own(name)) {
            Some((w, _)) => {
                out.push_str(w.long);
                out.push_str(piece.get(name.len()..).unwrap_or_default());
            }
            None => out.push_str(piece),
        }
    }
    out
}

/// The other way round of [`always_the_tools`], for a person to read: each size by the name a list
/// offers, but where the design has that name itself.
pub fn as_offered(text: &str, is_own: &dyn Fn(&str) -> bool) -> String {
    let mut out = String::new();
    for piece in text.split_inclusive(|c: char| !in_name(c)) {
        let name = piece.trim_end_matches(|c: char| !in_name(c));
        match find(name).filter(|(w, always)| *always && !is_own(w.name)) {
            Some((w, _)) => {
                out.push_str(w.name);
                out.push_str(piece.get(name.len()..).unwrap_or_default());
            }
            None => out.push_str(piece),
        }
    }
    out
}

/// Whether `text` names one of the tool's sizes (as a whole word, not inside another name).
pub fn names_tool(text: &str) -> bool {
    one_word(text, &|_| false).split(|c: char| !in_name(c)).any(|w| find(w).is_some())
}

#[cfg(test)]
#[path = "tool_words_tests.rs"]
mod tests;
