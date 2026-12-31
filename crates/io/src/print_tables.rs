//! The ruled tables on a print's page (weld sizes, a parts list, revisions), found by their lines
//! and the words in their cells, wherever on the sheet they stand. What a table says is no size of
//! the part, though it is full of numbers. Nor is a revision's flag beside the thing it changed.

use crate::print_callouts::{Callout, CalloutKind, Place, after_bullet, drawing_note, is_sheet_list, text_size};
use crate::print_lines::PageLines;
use crate::print_read::{PrintPage, TextSpan};

/// A box on the sheet, mm: lower-left and upper-right.
type Box2 = [[f64; 2]; 2];

/// How far a line may be off square, and its ends short of the line they meet, mm.
const SLACK_MM: f64 = 0.6;
/// The shortest line that rules a table, mm.
const LEAST_RULE_MM: f64 = 2.5;
/// The largest cell, as a share of the sheet: a border's own box is no cell.
const MOST_OF_SHEET: f64 = 0.6;
/// The fewest cells with words in them that make a table, and the fewest rows and columns of them.
/// A tolerance frame has one row, and a composite one two.
const LEAST_CELLS: usize = 6;
const LEAST_ROWS: usize = 3;
const LEAST_COLUMNS: usize = 2;
/// The most pieces of text and rules looked at, so a hostile page stays quick.
const MAX_TEXTS: usize = 4_000;
const MAX_RULES: usize = 20_000;

/// A straight line along the sheet: where it is across, and from and to along.
type Rule = (f64, f64, f64);

/// The page's tables, each the box round its cells.
pub fn tables(page: &PageLines, spans: &[TextSpan]) -> Vec<Box2> {
    let sheet = [page.width_mm, page.height_mm];
    let across = rules(page, 1);
    let up = rules(page, 0);
    let mut cells: Vec<Box2> = Vec::new();
    for s in spans.iter().take(MAX_TEXTS).filter(|s| s.text.chars().any(char::is_alphanumeric)) {
        let at = [0, 1].map(|k| s.corners.iter().map(|p| p[k]).sum::<f64>() / 4.0);
        let Some(cell) = cell_round(at, &across, &up) else { continue };
        let small = (0..2).all(|k| cell[1][k] - cell[0][k] <= MOST_OF_SHEET * sheet[k]);
        if small && !cells.iter().any(|c| same(c, &cell)) {
            cells.push(cell);
        }
    }
    let mut out = Vec::new();
    while let Some(first) = cells.pop() {
        // Every cell that shares a side with one already in the group.
        let mut group = vec![first];
        let mut next = 0;
        while let Some(of) = group.get(next).copied() {
            next += 1;
            let mut k = 0;
            while let Some(c) = cells.get(k) {
                if beside(&of, c) { group.push(cells.swap_remove(k)) } else { k += 1 }
            }
        }
        let steps = |k: usize| {
            let mut at: Vec<f64> = group.iter().map(|c| c[0][k]).collect();
            at.sort_by(f64::total_cmp);
            at.dedup_by(|a, b| (*a - *b).abs() <= SLACK_MM);
            at.len()
        };
        if group.len() >= LEAST_CELLS && steps(1) >= LEAST_ROWS && steps(0) >= LEAST_COLUMNS {
            let mut all = first;
            for c in &group {
                for k in 0..2 {
                    all[0][k] = all[0][k].min(c[0][k]);
                    all[1][k] = all[1][k].max(c[1][k]);
                }
            }
            out.push(all);
        }
    }
    out
}

/// The lines that run along sheet axis `1 - k`, lying at one place of axis `k`, those end to end as one.
fn rules(page: &PageLines, k: usize) -> Vec<Rule> {
    let mut out: Vec<Rule> = page
        .lines
        .iter()
        .filter(|[a, b]| (a[k] - b[k]).abs() <= 0.05 && (a[1 - k] - b[1 - k]).abs() >= LEAST_RULE_MM)
        .take(MAX_RULES)
        .map(|[a, b]| ((a[k] + b[k]) / 2.0, a[1 - k].min(b[1 - k]), a[1 - k].max(b[1 - k])))
        .collect();
    out.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
    out.dedup_by(|next, kept| {
        let on = (next.0 - kept.0).abs() <= 0.05 && next.1 <= kept.2 + 0.1;
        if on {
            kept.2 = kept.2.max(next.2);
        }
        on
    });
    out
}

/// The box of rules round a point: the nearest on each side that passes it, when they close.
fn cell_round(at: [f64; 2], across: &[Rule], up: &[Rule]) -> Option<Box2> {
    let sides = |rules: &[Rule], k: usize| -> Option<(Rule, Rule)> {
        let passes = |r: &&Rule| r.1 <= at[1 - k] && r.2 >= at[1 - k];
        let below = rules.iter().filter(passes).filter(|r| r.0 < at[k]).max_by(|a, b| a.0.total_cmp(&b.0))?;
        let above = rules.iter().filter(passes).filter(|r| r.0 >= at[k]).min_by(|a, b| a.0.total_cmp(&b.0))?;
        Some((*below, *above))
    };
    let (bottom, top) = sides(across, 1)?;
    let (left, right) = sides(up, 0)?;
    let spans = |r: &Rule, from: f64, to: f64| r.1 <= from + SLACK_MM && r.2 >= to - SLACK_MM;
    let closed = [bottom, top].iter().all(|r| spans(r, left.0, right.0)) && [left, right].iter().all(|r| spans(r, bottom.0, top.0));
    closed.then_some([[left.0, bottom.0], [right.0, top.0]])
}

/// Marks the callouts of a page that stand in its tables or flag a revision, and makes each table,
/// and each list of general notes, one note, numbering what is left afresh. `lines`: the page's line
/// work, when it could be read; without it only what the words tell is marked.
pub fn mark_sheet_text(page: &PrintPage, lines: Option<&PageLines>, found: &mut Vec<Callout>) {
    let ruled = lines.map(|l| tables(l, &page.spans)).unwrap_or_default();
    mark(page, found, |c| ruled.iter().any(|b| holds(b, middle(&c.box_mm))));
    // A table ruled in a way not read: its columns are callouts side by side, one of them a list.
    let lists: Vec<(Box2, f64)> = found
        .iter()
        .filter(|c| c.page == page.number && c.angle == 0.0)
        .filter_map(|c| {
            let reach = if is_condition_list(&c.lines) { CONDITION_REACH_EMS } else { LIST_REACH_EMS };
            (is_condition_list(&c.lines) || is_sheet_list(&c.lines)).then(|| (c.box_mm, reach * text_size(page, c)))
        })
        .collect();
    mark(page, found, |c| {
        let said = c.lines.join(" ");
        let bare = !said.contains('[') && c.deviations.is_none() && c.limits.is_none() && !c.diameter_sign && c.qualifiers.is_empty();
        let plain = c.angle == 0.0 && bare && (c.fraction || c.places == Some(0) || !said.contains(|ch: char| ch.is_ascii_digit()));
        is_condition_list(&c.lines) || plain && lists.iter().any(|(b, reach)| in_rows_of(b, *reach, c))
    });
    mark_revisions(page, lines, found);
    for b in &ruled {
        join(page, found, |c| c.place == Place::Table && holds(b, middle(&c.box_mm)));
    }
    for (b, reach) in &lists {
        join(page, found, |c| matches!(c.place, Place::Table | Place::TitleBlock) && c.kind == CalloutKind::Note && in_rows_of(b, *reach, c));
    }
    for b in note_lists(page, found) {
        let size = found.iter().filter(|c| c.page == page.number && holds(&b, middle(&c.box_mm))).map(|c| text_size(page, c)).fold(0.0, f64::max);
        join(page, found, |c| match c.place {
            // The print's default tolerances stay a callout of their own: sizes take theirs from it.
            Place::Drawing => !drawing_note(c.kind) && c.kind != CalloutKind::ToleranceNote && holds(&b, middle(&c.box_mm)),
            // A table right under its notes goes with them.
            Place::Table => {
                let top = ruled.iter().find(|r| holds(r, middle(&c.box_mm))).map_or(c.box_mm[1][1], |r| r[1][1]);
                (-size..=TABLE_GAP_EMS * size).contains(&(b[0][1] - top)) && c.box_mm[0][0] < b[1][0] && c.box_mm[1][0] > b[0][0]
            }
            _ => false,
        });
    }
    for (i, c) in found.iter_mut().enumerate() {
        c.number = i + 1;
    }
}

/// Whether a callout stands beside a list, at the height of its rows.
fn in_rows_of(list: &Box2, reach: f64, c: &Callout) -> bool {
    let gap = (list[0][0] - c.box_mm[1][0]).max(c.box_mm[0][0] - list[1][0]);
    (list[0][1]..=list[1][1]).contains(&middle(&c.box_mm)[1]) && gap <= reach
}

/// Makes one note of the callouts `take` says, in the first one's place, its lines as they read
/// across the sheet.
fn join(page: &PrintPage, found: &mut Vec<Callout>, take: impl Fn(&Callout) -> bool) {
    let taken: Vec<usize> = found.iter().enumerate().filter(|(_, c)| c.page == page.number && c.angle == 0.0 && take(c)).map(|(i, _)| i).collect();
    let boxes: Vec<Box2> = taken.iter().filter_map(|i| found.get(*i)).map(|c| c.box_mm).collect();
    let (Some(&first), [one, _, ..]) = (taken.first(), boxes.as_slice()) else { return };
    let all = boxes.iter().fold(*one, |all, b| around(&all, b));
    let mut spans: Vec<&TextSpan> = page
        .spans
        .iter()
        .take(MAX_TEXTS)
        .filter(|s| {
            let at = [0, 1].map(|k| s.corners.iter().map(|p| p[k]).sum::<f64>() / 4.0);
            boxes.iter().any(|b| holds(b, at))
        })
        .collect();
    spans.sort_by(|a, b| b.at[1].total_cmp(&a.at[1]));
    let mut rows: Vec<Vec<&TextSpan>> = Vec::new();
    for s in spans {
        match rows.last_mut() {
            Some(row) if row.first().is_some_and(|r| r.at[1] - s.at[1] <= 0.5 * r.size.max(s.size)) => row.push(s),
            _ => rows.push(vec![s]),
        }
    }
    let lines = rows
        .into_iter()
        .map(|mut row| {
            row.sort_by(|a, b| a.at[0].total_cmp(&b.at[0]));
            row.iter().map(|s| s.text.trim()).collect::<Vec<_>>().join(" ")
        })
        .collect();
    let place = found.get(first).map_or(Place::Drawing, |c| c.place);
    if let Some(at) = found.get_mut(first) {
        *at = Callout { place, ..Callout::note(page.number, 0.0, lines, all) };
    }
    let mut i = 0;
    found.retain(|_| {
        i += 1;
        i - 1 == first || taken.binary_search(&(i - 1)).is_err()
    });
}

fn around(a: &Box2, b: &Box2) -> Box2 {
    [[a[0][0].min(b[0][0]), a[0][1].min(b[0][1])], [a[1][0].max(b[1][0]), a[1][1].max(b[1][1])]]
}

/// The lists of general notes on a page: two or more bulleted or numbered sentences one under the
/// other at one left edge, with the lines they run on to.
fn note_lists(page: &PrintPage, found: &[Callout]) -> Vec<Box2> {
    let marked = |line: &String| {
        let words: Vec<&str> = line.split_whitespace().collect();
        let rest = after_bullet(&words);
        let cut = rest.len() < words.len() || rest.first() != words.first();
        cut && rest.iter().filter(|w| w.len() >= 3 && w.chars().all(|c| c.is_alphabetic() || matches!(c, ',' | '.' | '&'))).count() >= 2
    };
    let here = || found.iter().filter(|c| c.page == page.number && c.angle == 0.0 && c.place == Place::Drawing && c.kind == CalloutKind::Note);
    // Each block of words with how many of its lines are marked, joined to the one above it.
    let mut lists: Vec<(Box2, usize, f64)> = Vec::new();
    let mut blocks: Vec<&Callout> = here().collect();
    blocks.sort_by(|a, b| b.box_mm[1][1].total_cmp(&a.box_mm[1][1]));
    for c in blocks {
        let (marks, size) = (c.lines.iter().filter(|l| marked(l)).count(), text_size(page, c));
        let above = lists.iter_mut().find(|(b, _, s)| {
            let em = s.max(size);
            let gap = b[0][1] - c.box_mm[1][1];
            (-em..=NOTE_GAP_EMS * em).contains(&gap) && (b[0][0] - c.box_mm[0][0]).abs() <= NOTE_EDGE_EMS * em
        });
        match above {
            Some((b, n, _)) => (*b, *n) = (around(b, &c.box_mm), *n + marks),
            None if marks > 0 => lists.push((c.box_mm, marks, size)),
            None => {}
        }
    }
    lists.into_iter().filter(|(_, n, _)| *n >= 2).map(|(b, ..)| b).collect()
}

/// How far under a note the next one of its list may start, and how far off its left edge, in ems.
const NOTE_GAP_EMS: f64 = 2.0;
const NOTE_EDGE_EMS: f64 = 1.5;
/// How far under its notes a table's top may stand, in ems.
const TABLE_GAP_EMS: f64 = 3.0;

/// How far a table's other columns may stand from a list in it, in ems of its text.
const LIST_REACH_EMS: f64 = 5.0;
const CONDITION_REACH_EMS: f64 = 15.0;

/// A column of conditions (`T < 1/4`, `1/4 < T < 1/2`), as a weld size table has.
fn is_condition_list(lines: &[String]) -> bool {
    lines.iter().filter(|l| l.contains(['<', '>', '\u{2264}', '\u{2265}'])).count() >= 2
}

/// A hole, thread or chamfer note stays the drawing's: a hole table's rows are sizes of the part.
fn mark(page: &PrintPage, found: &mut [Callout], in_table: impl Fn(&Callout) -> bool) {
    for c in found.iter_mut().filter(|c| c.page == page.number && c.place == Place::Drawing) {
        if !drawing_note(c.kind) && c.kind != CalloutKind::ToleranceNote && in_table(c) {
            c.place = Place::Table;
            c.kind = CalloutKind::Note;
        }
    }
}

/// A lone letter or number the print's revision table has a row for flags what that revision
/// changed. A letter in a box is a datum, and a number needs its circle or triangle.
fn mark_revisions(page: &PrintPage, lines: Option<&PageLines>, found: &mut [Callout]) {
    let Some(lines) = lines else { return };
    let words = |c: &Callout| c.lines.iter().flat_map(|l| l.split_whitespace()).map(str::to_uppercase).collect::<Vec<_>>();
    let sheet = || found.iter().filter(|c| c.page == page.number);
    let heads =
        |w: &str| matches!(w.trim().trim_end_matches(['.', ':']).to_uppercase().as_str(), "REV" | "REVS" | "REVISION" | "REVISIONS" | "ECN" | "ECO");
    // The table: what stands within a few rows of its heading, a line of its own or a word in a block.
    let in_block = |c: &Callout| matches!(c.place, Place::TitleBlock | Place::Table);
    let headed: Vec<Box2> =
        sheet().filter(|c| c.lines.iter().any(|l| heads(l)) || in_block(c) && words(c).iter().any(|w| heads(w))).map(|c| c.box_mm).collect();
    let mut rows: Vec<String> = Vec::new();
    for c in sheet() {
        let size = text_size(page, c);
        let near = headed.iter().any(|h| {
            let gap = |k: usize| (h[0][k] - c.box_mm[1][k]).max(c.box_mm[0][k] - h[1][k]);
            gap(0) <= REVISION_REACH_EMS[0] * size && gap(1) <= REVISION_REACH_EMS[1] * size
        });
        if near {
            let first = c.lines.iter().filter_map(|l| l.split_whitespace().next()).map(|w| w.trim_end_matches(['+', '.']).to_uppercase());
            rows.extend(first.filter(|w| is_mark(w)));
        }
    }
    let boxes = [rules(lines, 1), rules(lines, 0)];
    for c in found.iter_mut().filter(|c| c.page == page.number && c.place == Place::Drawing) {
        let [mark] = words(c).try_into().unwrap_or_else(|_| [String::new()]);
        if !is_mark(&mark) || !rows.contains(&mark) {
            continue;
        }
        let (at, size) = (middle(&c.box_mm), text_size_or(page, c));
        let boxed = cell_round(at, &boxes[0], &boxes[1]).is_some_and(|b| (0..2).all(|k| b[1][k] - b[0][k] <= FLAG_EMS * size));
        if ringed(lines, at, size) || !boxed && mark.chars().all(|ch| ch.is_ascii_alphabetic()) {
            c.place = Place::Revision;
            c.kind = CalloutKind::Note;
        }
    }
}

/// How far from its heading a revision table's rows are looked for, in ems of their text, along
/// the sheet and up it.
const REVISION_REACH_EMS: [f64; 2] = [40.0, 12.0];
/// The biggest circle, triangle or box round a flag, in ems of its letter.
const FLAG_EMS: f64 = 5.0;

/// A revision's mark: one or two letters, or a number of one or two digits.
fn is_mark(word: &str) -> bool {
    (1..=2).contains(&word.len()) && (word.chars().all(|c| c.is_ascii_alphabetic()) || word.chars().all(|c| c.is_ascii_digit()))
}

fn text_size_or(page: &PrintPage, c: &Callout) -> f64 {
    let size = text_size(page, c);
    if size > 0.0 { size } else { c.box_mm[1][1] - c.box_mm[0][1] }
}

/// Whether a circle or a triangle of a flag's size is drawn round a point.
fn ringed(lines: &PageLines, at: [f64; 2], size: f64) -> bool {
    let most = FLAG_EMS * size;
    let off = |p: &[f64; 2]| {
        let [x, y] = [p[0] - at[0], p[1] - at[1]];
        (x * x + y * y).sqrt()
    };
    let circle = lines.circles.iter().any(|(c, r)| 2.0 * r <= most && *r >= 0.5 * size && off(c) <= 0.5 * r);
    let sloped = lines.lines.iter().filter(|[a, b]| {
        let flat = (a[0] - b[0]).abs() <= 0.2 || (a[1] - b[1]).abs() <= 0.2;
        !flat && off(a) <= most && off(b) <= most
    });
    circle || (2..=3).contains(&sloped.count())
}

fn middle(b: &Box2) -> [f64; 2] {
    [0, 1].map(|k| (b[0][k] + b[1][k]) / 2.0)
}

fn holds(b: &Box2, at: [f64; 2]) -> bool {
    (0..2).all(|k| at[k] >= b[0][k] && at[k] <= b[1][k])
}

fn same(a: &Box2, b: &Box2) -> bool {
    (0..2).all(|e| (0..2).all(|k| (a[e][k] - b[e][k]).abs() <= SLACK_MM))
}

/// Whether two cells share a side, or part of one.
fn beside(a: &Box2, b: &Box2) -> bool {
    (0..2).any(|k| {
        let touch = (a[1][k] - b[0][k]).abs() <= SLACK_MM || (b[1][k] - a[0][k]).abs() <= SLACK_MM;
        let o = 1 - k;
        touch && a[1][o].min(b[1][o]) - a[0][o].max(b[0][o]) > SLACK_MM
    })
}

#[cfg(test)]
#[path = "print_tables_tests.rs"]
mod tests;
