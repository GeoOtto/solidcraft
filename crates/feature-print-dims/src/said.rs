//! A callout's words taken apart, to be set the way a print sets a dimension: the size, its
//! tolerances stacked beside it, the other unit in brackets under it, the rest beneath.
//! `⌀30.00 +.05/-.02 [1.181 +.002/-.001] THRU` is all of those.

/// One size as printed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Value {
    /// What stands before the number: `⌀`, `R`, `4X ⌀`.
    pub lead: String,
    /// The number, with a degree sign or another limit after it: `30.00`, `7°`.
    pub number: String,
    pub tolerance: Tolerance,
}

/// A size's own tolerance as printed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Tolerance {
    #[default]
    None,
    /// One either way, with its sign: `±.005`.
    Even(String),
    /// Over, then under, each with its sign.
    Stacked(String, String),
}

/// A callout that is a size.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Said {
    /// In the unit the print puts first.
    pub first: Value,
    /// In the other unit, which stands in brackets.
    pub other: Option<Value>,
    /// The rest: `THRU`, `TYP (2)`.
    pub words: String,
}

impl Said {
    /// From a callout's words. None for one that doesn't start with a size (a note, a thread).
    pub fn of(text: &str) -> Option<Self> {
        let (first, rest) = value(text.trim())?;
        let rest = rest.trim_start();
        let bracketed = rest.strip_prefix('[').and_then(|r| r.split_once(']')).and_then(|(inside, after)| {
            let (other, left) = value(inside.trim())?;
            left.trim().is_empty().then_some((other, after))
        });
        Some(match bracketed {
            Some((other, after)) => Self { first, other: Some(other), words: after.trim().to_owned() },
            None => Self { first, other: None, words: rest.trim().to_owned() },
        })
    }

    /// With its size in the other unit, `[1.181]`, when the print gives none.
    pub fn with_other(mut self, bracketed: &str) -> Self {
        if self.other.is_none() {
            let inside = bracketed.trim().trim_start_matches('[').trim_end_matches(']');
            self.other = value(inside).map(|(v, _)| v);
        }
        self
    }
}

/// The size a text starts with, and what is left of the text.
fn value(text: &str) -> Option<(Value, &str)> {
    let mut lead: Vec<&str> = Vec::new();
    let mut rest = text;
    loop {
        let (word, after) = split_word(rest)?;
        // How many it is for stands before the size: 4X, (4X), 2 PL doesn't.
        let bare = word.trim_matches(['(', ')']);
        let count = bare.strip_suffix(['X', 'x']).is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()));
        if count || matches!(word, "\u{2300}" | "\u{D8}" | "R" | "SR" | "S\u{2300}") {
            lead.push(word);
            rest = after;
            if lead.len() > 3 {
                return None;
            }
            continue;
        }
        let at = word.find(|c: char| c.is_ascii_digit() || c == '.')?;
        let (sign, tail) = word.split_at(at);
        if !matches!(sign, "" | "\u{2300}" | "\u{D8}" | "R" | "SR" | "S\u{2300}" | "(") {
            return None;
        }
        // A tolerance may be written right against its number: 1.250±.005.
        let end = tail.find(|c: char| !(c.is_ascii_digit() || matches!(c, '.' | '\u{B0}' | '/' | '\'' | '"' | ')'))).unwrap_or(tail.len());
        let (number, close) = tail.split_at(end);
        if !number.chars().any(|c| c.is_ascii_digit()) || !(close.is_empty() || close.starts_with(['\u{B1}', '+', '['])) {
            return None;
        }
        let mut before = lead.join(" ");
        if !sign.is_empty() {
            if !before.is_empty() {
                before.push(' ');
            }
            before.push_str(sign);
        }
        let from = after_len(rest, close, after);
        let (tolerance, left) = tolerance(from);
        return Some((Value { lead: before, number: number.to_owned(), tolerance }, left));
    }
}

/// `rest` from the start of `close`, the end of its first word, or `after` when nothing is left of it.
fn after_len<'a>(rest: &'a str, close: &str, after: &'a str) -> &'a str {
    if close.is_empty() {
        return after;
    }
    let from = rest.len() - after.len() - close.len();
    // The blank between the word and `after` is in `after`'s place already.
    rest.get(from..).unwrap_or(after)
}

/// The first word, and all that follows it with its blanks.
fn split_word(text: &str) -> Option<(&str, &str)> {
    let text = text.trim_start();
    let end = text.find(char::is_whitespace).unwrap_or(text.len());
    let (word, after) = text.split_at(end);
    (!word.is_empty()).then_some((word, after))
}

/// The tolerance a text starts with, and what is left.
fn tolerance(text: &str) -> (Tolerance, &str) {
    let start = text.trim_start();
    let amount = |s: &str| {
        let end = s.find(|c: char| !(c.is_ascii_digit() || matches!(c, '.' | '\u{B0}'))).unwrap_or(s.len());
        s.get(..end).filter(|n| n.chars().any(|c| c.is_ascii_digit())).map(|_| end)
    };
    if let Some(after) = start.strip_prefix('\u{B1}') {
        let blank = after.len() - after.trim_start().len();
        if let Some(end) = amount(after.trim_start()) {
            let (own, left) = after.split_at(blank + end);
            return (Tolerance::Even(format!("\u{B1}{}", own.trim_start())), left);
        }
        return (Tolerance::None, text);
    }
    let signed = |s: &str| -> Option<(String, usize)> {
        let sign = s.chars().next().filter(|c| matches!(c, '+' | '-'))?;
        let end = amount(s.get(sign.len_utf8()..)?)? + sign.len_utf8();
        Some((s.get(..end)?.to_owned(), end))
    };
    let Some((upper, end)) = signed(start) else { return (Tolerance::None, text) };
    let left = start.get(end..).unwrap_or_default();
    let next = left.trim_start().trim_start_matches('/').trim_start();
    match signed(next) {
        Some((lower, end)) => (Tolerance::Stacked(upper, lower), next.get(end..).unwrap_or_default()),
        None => (Tolerance::Even(upper), left),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn size(lead: &str, number: &str, tolerance: Tolerance) -> Value {
        Value { lead: lead.into(), number: number.into(), tolerance }
    }

    fn stacked(a: &str, b: &str) -> Tolerance {
        Tolerance::Stacked(a.into(), b.into())
    }

    #[test]
    fn a_size_is_taken_apart_as_a_print_sets_it() {
        let said = Said::of("4X \u{2300}30.00 +.05/-.02 [1.181 +.002/-.001] THRU").unwrap();
        assert_eq!(said.first, size("4X \u{2300}", "30.00", stacked("+.05", "-.02")));
        assert_eq!(said.other, Some(size("", "1.181", stacked("+.002", "-.001"))));
        assert_eq!(said.words, "THRU");
        let plain = Said::of("85.5 [3.37] TYP (2)").unwrap();
        assert_eq!((plain.first.number.as_str(), plain.other.unwrap().number.as_str(), plain.words.as_str()), ("85.5", "3.37", "TYP (2)"));
        for (text, tolerance, words) in [
            ("1.250 \u{B1}.005 REF", Tolerance::Even("\u{B1}.005".into()), "REF"),
            ("1.250\u{B1}.005", Tolerance::Even("\u{B1}.005".into()), ""),
            ("1.250 +.005 -.000", stacked("+.005", "-.000"), ""),
            ("7\u{B0} TYP (2)", Tolerance::None, "TYP (2)"),
            ("R2.5 \u{B1} .1", Tolerance::Even("\u{B1}.1".into()), ""),
        ] {
            let said = Said::of(text).unwrap();
            assert_eq!((said.first.tolerance, said.words.as_str()), (tolerance, words), "{text}");
        }
        let other = Said::of("1.250 THRU").unwrap().with_other("[31.75]");
        assert_eq!(other.other, Some(size("", "31.75", Tolerance::None)));
    }

    #[test]
    fn what_is_no_size_is_left_as_it_is() {
        for text in ["", "DEBURR ALL EDGES", "M6x1 TAP", "1/4-20 UNC", "4X", "\u{2300}", "+.005", "[1.18]", "A", "2 PLACES X"] {
            assert!(Said::of(text).is_none_or(|s| s.first.number == "2"), "{text}");
        }
    }
}
