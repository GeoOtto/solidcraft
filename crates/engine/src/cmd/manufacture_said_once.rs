//! What several toolpaths, or the stock check and the part check, would each say of one cause: said
//! once, naming the toolpaths. Each toolpath's own mark stays as it is.

use solidcraft_doc::manufacture::Manufacture;
use solidcraft_doc::manufacture::model::{Setup, Tool};

/// A tool with no holder, after its toolpath's name, as the stock check says it.
pub(crate) const BARE_STOCK: &str =
    ": its tool has no holder, so how low the machine's spindle comes is not known, and it is not checked against the stock";
/// The same, as the part check ends its line about the fixtures.
pub(crate) const BARE_WHY: &str = "its tool has no holder, so how low the spindle comes is not known";
/// The same, as a toolpath made with it says it.
pub(crate) const BARE_MADE: &str =
    "The spindle was not checked: the tool has no holder to say how far up the spindle is. Add its holder, or watch for it in Simulate";
/// A machine with no spindle shape: what follows the reason, before the toolpaths' names.
pub(crate) const LOW_IN_STOCK: &str = ", and it comes lower than the top of the stock in ";
pub(crate) const LOW_BY_FIXTURE: &str = ", and a fixture near the tool stands higher than it comes in ";

/// What `line` says of a tool with no holder in the toolpath `name`: that its spindle is not checked
/// against the stock, and against the fixtures. `None` for a line of anything else.
fn bare(line: &str, name: &str) -> Option<[bool; 2]> {
    let rest = line.strip_prefix(name)?;
    let made = rest.strip_prefix(": ") == Some(BARE_MADE);
    let fixtures = rest.starts_with(" is not fully checked: ") && rest.ends_with(BARE_WHY);
    (rest == BARE_STOCK || fixtures || made).then_some([rest == BARE_STOCK, fixtures])
}

fn called(tool: &Tool) -> String {
    format!("T{} {}", tool.number, tool.description).trim().to_string()
}

/// `lines` with those of tools with no holder put together, one for each tool, where the first of
/// them was.
pub(crate) fn tools_without_holders(m: &Manufacture, setup: &Setup, lines: &mut Vec<String>) {
    struct Said<'a> {
        tool: &'a str,
        at: usize,
        against: [bool; 2],
        names: Vec<&'a str>,
    }
    let mut said: Vec<Said<'_>> = Vec::new();
    let mut at = 0;
    lines.retain(|line| {
        let of = setup.operations.iter().find_map(|o| bare(line, &o.name).map(|against| (o, against)));
        let Some((op, against)) = of else {
            at += 1;
            return true;
        };
        let i = said.iter().position(|s| s.tool == op.tool).unwrap_or_else(|| {
            said.push(Said { tool: &op.tool, at, against: [false; 2], names: Vec::new() });
            said.len() - 1
        });
        let s = &mut said[i];
        s.against = [s.against[0] || against[0], s.against[1] || against[1]];
        if !s.names.contains(&op.name.as_str()) {
            s.names.push(&op.name);
        }
        false
    });
    // From the last, so the places of those before it stay right.
    for s in said.iter().rev() {
        let tool = m.tool(s.tool).map_or_else(|| s.tool.to_string(), called);
        let against = match s.against {
            [true, true] => " against the stock or the fixtures",
            [true, false] => " against the stock",
            [false, true] => " against the fixtures",
            [false, false] => "",
        };
        let line = format!(
            "{tool} has no holder, so how low the machine's spindle comes is not known, and it is not checked{against} in {}. Add its holder, or watch for it in Simulate",
            s.names.join(", ")
        );
        lines.insert(s.at.min(lines.len()), line);
    }
}

/// The stock check's and the part check's notes of a machine with no spindle shape, as one.
pub(crate) fn no_spindle_shape(notes: &mut Vec<String>) {
    let halves = |line: &str, between: &str| line.split_once(between).map(|(why, names)| (why.to_string(), names.to_string()));
    let Some((i, (why, stock))) = notes.iter().enumerate().find_map(|(i, n)| Some((i, halves(n, LOW_IN_STOCK)?))) else { return };
    let fixture = notes.iter().enumerate().find_map(|(j, n)| Some((j, halves(n, LOW_BY_FIXTURE).filter(|(w, _)| *w == why)?.1)));
    let Some((j, beside)) = fixture else { return };
    notes[i] = format!("{why}{LOW_IN_STOCK}{stock}, and than a fixture near the tool in {beside}");
    notes.remove(j);
}

#[cfg(test)]
#[path = "manufacture_said_once_tests.rs"]
mod tests;
