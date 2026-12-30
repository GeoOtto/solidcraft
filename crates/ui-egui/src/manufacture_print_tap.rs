//! The tap drill of a tapped hole's callout (`3X M10X1.5 TAP THRU`), in inches and mm.

use solidcraft_cam_sheet::features::FeatureKind;
use solidcraft_engine::doc::manufacture_print::PrintRow;
use solidcraft_engine::doc::thread_forms::{ScrewThread, read_shop_thread};

use crate::tr;

/// A hole this near a thread's usual tap drill is drilled to it, mm: a size typed to three places in
/// inches.
const SAME: f64 = 0.0254;

/// What is written under a tapped hole's callout: its tap drill. The hole in the model says it where
/// it is the thread's usual drill; where the two differ both are given, each by its name. `None` for
/// any other callout, or with neither known.
pub(crate) fn line(row: &PrintRow) -> Option<String> {
    // A callout read as a thread is one however it is written; `2.500-12` on its own is no thread.
    let read = row.size.as_ref().is_some_and(|z| z.kind == "thread") || row.listed.as_ref().is_some_and(|f| f.kind == FeatureKind::Thread);
    let thread = thread_in(&row.text, read)?;
    let usual =
        (!for_insert(&row.text) && thread.drill_is_tabulated()).then(|| thread.tap_drill().ok()).flatten().filter(|d| d.is_finite() && *d > 0.0);
    // Holes of several sizes could be meant: which one is not known yet.
    let size = row.size.as_ref().filter(|z| z.picked || z.by_hand || z.status == "matched");
    let modeled = size.and_then(|z| z.candidates.first()).filter(|c| c.what == "hole").map(|c| c.size).filter(|d| d.is_finite() && *d > 0.0);
    Some(match (modeled, usual) {
        (Some(hole), Some(usual)) if (hole - usual).abs() <= SAME => tr!("ui.print_on_part.tap_drill", size = &both(hole)).to_string(),
        (Some(hole), Some(usual)) => tr!("ui.print_on_part.tap_drill_differs", hole = &both(hole), usual = &both(usual)).to_string(),
        (Some(hole), None) => tr!("ui.print_on_part.tap_hole", hole = &both(hole)).to_string(),
        (None, Some(usual)) => tr!("ui.print_on_part.tap_drill_usual", size = &both(usual)).to_string(),
        (None, None) => return None,
    })
}

/// Whether the thread is an insert's: its hole is drilled bigger than the plain thread's, by the
/// insert's own table.
fn for_insert(text: &str) -> bool {
    let text = text.to_uppercase();
    let mut words = text.split(|c: char| !c.is_ascii_alphanumeric());
    ["SERT", "COIL"].iter().any(|w| text.contains(w)) || words.any(|w| w == "STI")
}

/// `.3346 [8.50 mm]`.
fn both(mm: f64) -> String {
    let inches = format!("{:.4}", mm / 25.4);
    format!("{} [{mm:.2} mm]", inches.strip_prefix('0').unwrap_or(&inches))
}

/// The thread a callout names: an inch one only where it was `read` as a thread or says so.
fn thread_in(text: &str, read: bool) -> Option<ScrewThread> {
    let text = text.to_uppercase();
    let words: Vec<&str> = text.split_whitespace().map(|w| w.trim_matches([',', ';', ':', '(', ')'])).collect();
    let read = read || words.iter().any(|w| ["TAP", "TAPPED", "THD", "UN", "UNC", "UNF", "UNEF", "UNS"].contains(&w.split('-').next().unwrap_or(w)));
    words.iter().enumerate().find_map(|(i, word)| {
        let metric = word.strip_prefix('M').is_some_and(|w| w.starts_with(|c: char| c.is_ascii_digit()));
        let inch = read && word.starts_with(|c: char| c.is_ascii_digit() || matches!(c, '#' | '.')) && word.contains('-');
        // `M10 X 1.5`, and a `1 1/4-7`, whose fraction alone is another size.
        let pitch = match (words.get(i + 1), words.get(i + 2)) {
            (Some(&"X"), Some(pitch)) if metric && !word.contains('X') => format!("X{pitch}"),
            _ => String::new(),
        };
        let whole = i.checked_sub(1).and_then(|b| words.get(b)).filter(|w| inch && word.contains('/') && w.chars().all(|c| c.is_ascii_digit()));
        let named = whole.map_or_else(|| format!("{word}{pitch}"), |w| format!("{w} {word}"));
        if !(metric || inch) {
            return None;
        }
        let named = named.replace('X', "x");
        // An inch size alone names no thread: its series is the word after it, or the one that has it.
        let series = words.get(i + 1).and_then(|w| w.split('-').next()).filter(|w| w.starts_with("UN"));
        let of = |series: &&str| read_shop_thread(&format!("{named} {series}")).ok();
        match series {
            Some(series) if inch => of(&series),
            _ => read_shop_thread(&named).ok().or_else(|| if inch { ["UNC", "UNF", "UNEF"].iter().find_map(of) } else { None }),
        }
    })
}

#[cfg(test)]
#[path = "manufacture_print_tap_tests.rs"]
mod tests;
