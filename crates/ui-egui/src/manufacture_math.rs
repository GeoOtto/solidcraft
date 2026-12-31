//! Math in a Manufacture form's boxes, forgiven and explained: a unit left on a number that a size
//! is multiplied by comes off, and what still can't be read is said in shop words.

use solidcraft_engine::doc::expr::{Kind, unit_info};
use solidcraft_engine::doc::{DocError, Document, Result};

use crate::length_input;

#[derive(Clone, Copy, PartialEq)]
enum Part {
    Number,
    Word,
    Sign(char),
}

/// `text` in numbers, words and signs, each with where it is.
fn parts(text: &str) -> Vec<(Part, std::ops::Range<usize>)> {
    let mut out: Vec<(Part, std::ops::Range<usize>)> = Vec::new();
    for (at, c) in text.char_indices() {
        let end = at + c.len_utf8();
        if c.is_whitespace() {
            continue;
        }
        if let Some((last, range)) = out.last_mut().filter(|(_, r)| r.end == at) {
            let goes_on = match last {
                Part::Number => c.is_ascii_digit() || c == '.',
                Part::Word => c.is_alphanumeric() || c == '_' || c == '.',
                Part::Sign(_) => false,
            };
            if goes_on {
                range.end = end;
                continue;
            }
        }
        let part = match c {
            '0'..='9' | '.' => Part::Number,
            c if c.is_alphabetic() || c == '_' => Part::Word,
            c => Part::Sign(c),
        };
        out.push((part, at..end));
    }
    out
}

/// `text` without `unit` behind each number that is multiplied by a name or by something in
/// parentheses: `flute_length*0.9 in` is `flute_length*0.9`. `None` where there is none, or where two
/// would come off one product. It only
/// looks at the text: whether it then comes to a length is for the caller to see.
fn bare_factors(text: &str, unit: &str) -> Option<String> {
    let same = |word: &str| word == "\"" && unit == "in" || unit_info(word).is_some() && unit_info(word) == unit_info(unit);
    let all = parts(text);
    let part = |i: Option<usize>| i.and_then(|i| all.get(i)).map(|(p, _)| *p);
    let word = |i: usize| all.get(i).and_then(|(_, r)| text.get(r.clone())).unwrap_or_default();
    // A unit is a word right after a number; any other word is a name.
    let is_unit = |i: usize| part(i.checked_sub(1)) == Some(Part::Number) && matches!(part(Some(i)), Some(Part::Word | Part::Sign('"')));
    let sized = |i: Option<usize>, open: char| match part(i) {
        Some(Part::Word) => i.is_some_and(|i| !is_unit(i)),
        Some(Part::Sign(c)) => c == open,
        _ => false,
    };
    let mut off = Vec::new();
    for (i, (_, range)) in all.iter().enumerate().filter(|(i, _)| is_unit(*i) && same(word(*i))) {
        let times = |at: Option<usize>| part(at) == Some(Part::Sign('*'));
        let after = times(i.checked_sub(2)) && sized(i.checked_sub(3), ')');
        let before = times(i.checked_add(1)) && sized(i.checked_add(2), '(');
        let raised = part(i.checked_add(1)) == Some(Part::Sign('^'));
        if (after || before) && !raised {
            // The gap between the number and its unit goes with it.
            let from = i.checked_sub(1).and_then(|n| all.get(n)).map_or(range.start, |(_, number)| number.end);
            off.push((i, from..range.end));
        }
    }
    // Two units in one product were both meant: that is no slip.
    // A plus or minus tells two products apart only outside the parentheses between them.
    let one_product = |a: usize, b: usize| {
        let (mut depth, mut lowest, mut apart) = (0i32, 0i32, false);
        for i in a..b {
            match part(Some(i)) {
                Some(Part::Sign('(')) => depth = depth.saturating_add(1),
                Some(Part::Sign(')')) => depth = depth.saturating_sub(1),
                Some(Part::Sign('+' | '-')) if depth <= lowest => apart = true,
                _ => {}
            }
            if depth < lowest {
                (lowest, apart) = (depth, false);
            }
        }
        !apart
    };
    if off.is_empty() || off.windows(2).any(|w| matches!(w, [(a, _), (b, _)] if one_product(*a, *b))) {
        return None;
    }
    let mut out = text.to_owned();
    for (_, range) in off.into_iter().rev() {
        out.replace_range(range, "");
    }
    Some(out)
}

/// `text` as it is to be read where it can't be read as typed and only a unit on a multiplied
/// number is in the way; `None` where it is fine as it is, or nothing helps.
pub(crate) fn mended(doc: &Document, text: &str, kind: Kind, read: &dyn Fn(&str) -> Result<f64>) -> Option<String> {
    if kind != Kind::Length {
        return None;
    }
    let bare = bare_factors(text, length_input::unit(doc))?;
    (read(text).is_err() && read(&bare).is_ok()).then_some(bare)
}

/// `read` of `text`, with a unit in the way taken off, and a refusal in shop words. `tool`: the
/// box knows the tool's sizes.
pub(crate) fn eval(doc: &Document, text: &str, kind: Kind, tool: bool, read: &dyn Fn(&str) -> Result<f64>) -> Result<f64> {
    let error = match read(text) {
        Ok(v) => return Ok(v),
        Err(e) => e,
    };
    if let Some(bare) = mended(doc, text, kind, read) {
        return read(&bare);
    }
    Err(DocError::Invalid(plain(&error.to_string(), kind, tool)))
}

/// Why math can't be worked out, without the expression reader's own words for it: what is wrong,
/// and something that works.
pub(crate) fn plain(error: &str, kind: Kind, tool: bool) -> String {
    let error = error.strip_prefix("expression: ").unwrap_or(error);
    let named = |start: &str| error.strip_prefix(start).and_then(|rest| rest.split_once('`')).map(|(name, _)| name.to_owned());
    let example = match (kind, tool) {
        (Kind::Angle, _) => "45/2",
        (_, true) => "flute_length*0.9",
        (_, false) => "1.25*0.5",
    };
    if error.starts_with("this tool has no") {
        return error.to_owned();
    }
    if let Some(name) = named("unknown parameter `").or_else(|| named("unknown function `")) {
        return if tool { tr!("ui.cam_math_name_tool", name = &name).to_string() } else { tr!("ui.cam_math_name", name = &name).to_string() };
    }
    if error.starts_with("division by zero") {
        return tr!("ui.cam_math_zero").to_string();
    }
    let wants_length = kind == Kind::Length;
    if wants_length && error.starts_with("expected a length, got an angle") {
        return tr!("ui.cam_math_angle").to_string();
    }
    if wants_length && error.starts_with("expected a length, got") {
        return tr!("ui.cam_math_two_sizes", example = example).to_string();
    }
    tr!("ui.cam_math_unread", example = example).to_string()
}

#[cfg(test)]
#[path = "manufacture_math_tests.rs"]
mod tests;
