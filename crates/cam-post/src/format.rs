//! Number words as a Fanuc-style control reads them: always a decimal point (without one, many
//! controls read `X1` as one ten-thousandth of an inch), trailing zeros dropped, no `-0.`.

/// `v` rounded to `decimals` places, written with a decimal point: `1.5`, `2.`, `0.`, `-0.0625`.
pub(crate) fn num(v: f64, decimals: usize) -> String {
    let s = format!("{v:.decimals$}");
    let s = if s.contains('.') { s.trim_end_matches('0').to_string() } else { format!("{s}.") };
    match s.as_str() {
        "-0." | "-." => "0.".to_string(),
        _ => s,
    }
}

/// A whole number word (spindle speed, register numbers).
pub(crate) fn int(v: f64) -> String {
    let r = v.round();
    if r == 0.0 { "0".to_string() } else { format!("{r:.0}") }
}

/// A comment's text as the control accepts it: upper case, no parentheses, one line, at most 60
/// characters.
pub(crate) fn comment_text(s: &str) -> String {
    let cleaned: String = s
        .chars()
        .map(|c| match c {
            '(' | '[' | '{' => '[',
            ')' | ']' | '}' => ']',
            c if c.is_control() => ' ',
            c if c.is_ascii() => c.to_ascii_uppercase(),
            _ => '?',
        })
        .collect();
    let trimmed = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    trimmed.chars().take(COMMENT_WIDTH).collect()
}

/// The most characters one comment line keeps.
pub(crate) const COMMENT_WIDTH: usize = 60;
