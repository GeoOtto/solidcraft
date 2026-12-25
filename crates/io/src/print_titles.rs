//! The titles printed under a print's views, told from its sizes. Kept apart from the print reader,
//! which the web build leaves out: the feature list asks it there too.

/// A view's title or its scale: `SECTION B-B`, `DETAIL C (2 : 1)`, `VIEW A-A SCALE 1/2`,
/// `SCALE 1 : 1`. It names what is drawn over it: nothing in it is a size. A size printed after
/// one (`DETAIL C SCALE 2:1 .250 THRU`) makes it none: `print_callouts` reads the two apart.
#[must_use]
pub fn is_view_title(line: &str) -> bool {
    title_end(line).is_some_and(|end| !holds_size(line.get(end..).unwrap_or_default()))
}

/// Where a line's view title ends: its name, then its scale or its turn, word by word. None for a
/// line that doesn't start with one.
pub(crate) fn title_end(line: &str) -> Option<usize> {
    const APART: [char; 6] = ['(', ')', '[', ']', ',', '='];
    // Each word with where it ends.
    let mut words: Vec<(String, usize)> = Vec::new();
    let mut start = None;
    for (i, c) in line.char_indices().chain([(line.len(), ' ')]) {
        match (start, c.is_whitespace() || APART.contains(&c)) {
            (None, false) => start = Some(i),
            (Some(from), true) => {
                words.push((line.get(from..i)?.to_uppercase(), i));
                start = None;
            }
            _ => {}
        }
    }
    let word = |k: usize| words.get(k).map(|(w, _)| w.as_str());
    let end = |k: usize| k.checked_sub(1).and_then(|k| words.get(k)).map(|(_, end)| *end);
    let letters =
        |w: &str| (1..=2).contains(&w.len()) && w.starts_with(|c: char| c.is_ascii_alphabetic()) && w.chars().all(|c| c.is_ascii_alphanumeric());
    let twice = |w: &str| w.split_once(['-', '\u{2013}']).is_some_and(|(a, b)| a == b && letters(a));
    let named = word(0).is_some_and(|w| matches!(w.trim_end_matches('.'), "SECTION" | "SECT" | "DETAIL" | "VIEW"));
    let mut lettered = false;
    let mut at = usize::from(named);
    match word(at) {
        Some(w) if twice(w.trim_end_matches(':')) => (lettered, at) = (true, at + 1),
        // "B - B".
        Some(w) if letters(w) && matches!(word(at + 1), Some("-" | "\u{2013}")) && word(at + 2) == Some(w) => (lettered, at) = (true, at + 3),
        Some(w) if named && letters(w.trim_end_matches(':')) => (lettered, at) = (true, at + 1),
        _ => {}
    }
    if at >= words.len() {
        return if lettered { end(at) } else { None };
    }
    let turned = lettered && word(at).is_some_and(|w| w.starts_with("ROTATED"));
    if turned {
        at += 1;
        let of_turn = |w: &str| {
            matches!(w, "CW" | "CCW" | "DEG" | "DEG." | "DEGREES")
                || w.trim_end_matches('\u{00B0}').parse::<u16>().is_ok()
                || (w.ends_with('\u{00B0}') && !w.contains('X'))
        };
        while word(at).is_some_and(of_turn) {
            at += 1;
        }
    }
    // "SCALE", "SCALE:" and "SCALE:2:1", then the scale itself.
    let after = word(at).and_then(|w| w.strip_prefix("SCALE")).filter(|r| r.is_empty() || r.starts_with([':', '.']));
    if after.is_none() && !(named || lettered) {
        return None;
    }
    let figure = |t: &str| t.parse::<f64>().is_ok_and(|v| v > 0.0);
    let ratio = |t: &str| t.trim_start_matches(':').split_once([':', '/']).is_some_and(|(a, b)| figure(a) && figure(b));
    // The ratio may be printed as one word or as up to four (":", "1", ":", "1"): it ends with the
    // first word that makes it whole, so a figure printed after it is not its.
    let first = after.map_or_else(|| word(at).unwrap_or_default(), |r| r.trim_start_matches([':', '.']));
    let mut said = first.to_owned();
    for k in at + 1..=at + 5 {
        if ratio(&said) {
            return end(k);
        }
        let Some(next) = word(k) else { break };
        said.push_str(next);
    }
    if after.is_none() {
        return if turned { end(at) } else { None };
    }
    let one = |w: &str| figure(w.trim_end_matches('X')) || matches!(w, "FULL" | "NONE" | "NTS" | "N.T.S.");
    if one(first) || (first.is_empty() && at + 1 >= words.len()) {
        return end(at + 1);
    }
    if first.is_empty() && word(at + 1).is_some_and(|w| one(w.trim_start_matches(':'))) {
        return end(at + 2);
    }
    // "SCALE FREE SURFACE" is a note.
    if named || lettered { end(at + 1) } else { None }
}

/// Whether a text has a size in it: a decimal, a fraction, a diameter or \u{00B1} sign, an inch mark, or
/// an R or M with its figure. A scale ("2:1", "(2 PLACES)", "ROTATED 90\u{00B0}") has none.
pub(crate) fn holds_size(text: &str) -> bool {
    text.split_whitespace().any(|w| {
        let w = w.trim_matches(['(', ')', '[', ']']);
        let chars: Vec<char> = w.chars().collect();
        let digit = |k: usize| chars.get(k).is_some_and(char::is_ascii_digit);
        let parted = chars.iter().enumerate().any(|(k, c)| match c {
            '.' => digit(k + 1),
            ',' | '/' => k > 0 && digit(k - 1) && digit(k + 1),
            _ => false,
        });
        parted || w.contains(['\u{2300}', '\u{00D8}', '\u{00F8}', '\u{00B1}', '"', '\u{201D}']) || (w.starts_with(['R', 'M']) && digit(1))
    })
}
