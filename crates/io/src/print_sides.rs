//! Which side of the part a print's callout is for, from its words. Apart from the print reader,
//! which the browser build doesn't have, because the engine matches kept callouts there too.

/// Whether a callout says it is for the near side, and for the far one: "FARSIDE", "NEAR SIDE",
/// "NEAR & FAR SIDE".
pub fn sides_said(text: &str) -> (bool, bool) {
    let words: Vec<String> = text.split(|c: char| !c.is_alphanumeric()).map(str::to_uppercase).collect();
    let says = |side: &str| {
        let with_side = format!("{side}SIDE");
        words.iter().any(|w| *w == with_side || w == side)
    };
    let side = words.iter().any(|w| w.starts_with("SIDE") || w.ends_with("SIDE") || w.ends_with("SIDES"));
    (side && says("NEAR"), side && says("FAR"))
}
