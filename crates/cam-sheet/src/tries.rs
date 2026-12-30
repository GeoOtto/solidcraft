//! Try posts while a program is being proven, and the short names a control with a limit takes.
//!
//! George, 2026-12-23: "do we have a way to do try posts when proving a program?" and "it takes
//! into account when we are on a machine that can't have a long name like the mazak". The marks are
//! the shop's program-name standard (rev F): `OP50-1AR3` is the third rough try for revision A, and
//! the proven program is `OP50-1A`. Plain rules with no file system: the caller lists the folders
//! and moves the files named here.

use crate::filing::{ProgramName, Spelled, parse_program_name};

/// What a post is for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PostAs {
    /// The setup's program, at the revision it is at now.
    #[default]
    Program,
    /// A try: what is being tried ([`TRY_LETTERS`]) and its number, or the next one.
    Try { letter: char, number: Option<u32> },
    /// The tries are done: the program takes its revision, and the tries go to the archive.
    Proven,
    /// The next revision of a program already proven.
    NextRevision,
}

/// The standard's try letters: rough, semi-finish, finish, drill, anything else.
pub const TRY_LETTERS: [char; 5] = ['R', 'S', 'F', 'D', 'T'];

/// A try in the op's folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tried {
    pub file: String,
    /// The name it carries, the whole part number in it.
    pub name: ProgramName,
    /// `None` for the post's first program, else the mark of a further one (a hand-loaded tool's):
    /// they are in the post's order.
    pub piece: Option<u32>,
}

/// What the design knows of the files in the op's folder, by name.
#[derive(Clone, Copy, Debug, Default)]
pub struct Filed<'a> {
    /// The ones this program's last post wrote, when it still holds the same toolpaths: only those may
    /// a new try send to the archive. Any other try in the folder holds something else and may be
    /// running (George, 2026-12-27: a rough is posted and run while the rest is programmed).
    pub same_toolpaths: &'a [String],
    /// The tries that each hold a part of the setup.
    pub parts: &'a [String],
    /// The setup's own program, when it was posted and never as proven: a try of a part of it is for
    /// the same revision still.
    pub unproven: &'a [String],
    /// The setup's programs in a machine's own folder: a number used there isn't used again, and
    /// what is proven has the revision that was tried there.
    pub at_machine: &'a [String],
}

impl Filed<'_> {
    fn has(files: &[String], t: &Tried) -> bool {
        files.iter().any(|f| f.eq_ignore_ascii_case(&t.file))
    }
}

/// A post's name and what it does to the programs already in the op's folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Named {
    pub name: ProgramName,
    /// The files of the op's folder that go to the archive once this one is written.
    pub archive: Vec<String>,
    /// Of those, the tries this program is proven from.
    pub tries: Vec<Tried>,
    pub notes: Vec<String>,
    /// What has to be seen, said in red once a program is written.
    pub alerts: Vec<String>,
}

/// A revision's place in the order: one letter before two.
fn rank(rev: &str) -> (usize, &str) {
    (rev.len(), rev)
}

/// The revision after `rev`: A, B, ... S, U (T is skipped), ... Z, AA, AB. `None` after `ZZ`.
pub fn next_revision(rev: &str) -> Option<String> {
    let after = |c: char| ('A'..='Z').find(|x| *x > c && *x != 'T');
    let mut letters = rev.chars();
    match (letters.next(), letters.next()) {
        (None, _) => Some("A".into()),
        (Some(a), None) => Some(after(a).map_or_else(|| "AA".into(), String::from)),
        (Some(a), Some(b)) => match after(b) {
            Some(b) => Some(format!("{a}{b}")),
            None => after(a).map(|a| format!("{a}A")),
        },
    }
}

/// The part of `file` that is a program's name: no extension, no archive dressing
/// (`OP50 <name> (replaced ...)`), and the mark of a further program for a hand-loaded tool
/// (`<name> O5002`, `<name>.2`) given apart.
fn stem_of(file: &str) -> (&str, Option<u32>) {
    let stem = file.rsplit_once('.').map_or(file, |(s, _)| s);
    let stem = match stem.split_once(" (replaced ") {
        Some((s, _)) if s.starts_with("OP") => s.split_once(' ').map_or(s, |(_, s)| s),
        _ => stem,
    };
    let marked = |at: &str| {
        let (s, n) = stem.rsplit_once(at)?;
        let n = n.chars().all(|c| c.is_ascii_digit()).then(|| n.parse().ok())??;
        Some((s, Some(n)))
    };
    marked(" O")
        .or_else(|| marked(".").filter(|(s, _)| parse_program_name(s).name.is_some_and(|p| p.spelled != Spelled::default() || p.try_mark.is_some())))
        .unwrap_or((stem, None))
}

/// `file` read as a program of the same part, op and stage as `like`, under its full name or a
/// short one `control` gets (with the part name typed for it, or before one was typed), and which
/// of its post's programs it is.
fn same_program(file: &str, like: &ProgramName, control: Option<Control<'_>>) -> Option<Tried> {
    let ext = file.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase())?;
    if !["nc", "eia", "ncc", "tap", "gcode"].contains(&ext.as_str()) {
        return None;
    }
    let (stem, piece) = stem_of(file);
    let read = parse_program_name(stem).name?;
    if read.op != like.op || read.stage_number() != like.stage_number() {
        return None;
    }
    let named = ProgramName { part: like.part.clone(), stage: like.stage, ..read.clone() };
    // A further program's part name is cut shorter to fit its mark, so it is made with it here too.
    let nth = piece.and_then(|n| usize::try_from(n).ok());
    let filed = nth.map_or_else(|| stem.to_string(), |n| format!("{stem}.{n}"));
    let short =
        control.is_some_and(|c| [c, Control { short_part: None, ..c }].iter().any(|c| control_name(&named, *c, nth).eq_ignore_ascii_case(&filed)));
    (read.part.eq_ignore_ascii_case(&like.part) || short).then(|| Tried {
        file: file.to_string(),
        name: ProgramName { rev: read.revision().into(), ..named },
        piece,
    })
}

/// The name `post_as` posts under, from the setup's own name `own`, the files in the op's folder
/// and the ones in the archive. `control` is the one it runs on, when that limits a name.
///
/// The revision is the setup's, or the newest one in the folder when that is later. A try is for
/// the revision not proven yet: the next one when this one's program is there already. Its number
/// is one more than the highest used for that letter, archived tries included, so no two different
/// tries ever share a name.
///
/// A program that is in the folder already keeps the name its file has, `OP50` or `OP50-1A`.
pub fn name_post(
    post_as: PostAs,
    own: &ProgramName,
    folder: &[String],
    archived: &[String],
    control: Option<Control<'_>>,
    filed: Filed<'_>,
) -> Result<Named, String> {
    let read = |files: &[String]| -> Vec<Tried> { files.iter().filter_map(|f| same_program(f, own, control)).collect() };
    let there = read(folder);
    let before = read(archived);
    let at_machine = read(filed.at_machine);
    let newest =
        |tries: bool| there.iter().map(|t| &t.name).filter(|n| n.try_mark.is_some() == tries).map(|n| n.rev.as_str()).max_by_key(|r| rank(r));
    let (mut notes, mut alerts) = (Vec::new(), Vec::new());
    let mut name = ProgramName { rev: own.revision().into(), ..own.clone() };
    // A try mark typed in the setup's name is that program's own: posted as typed.
    if post_as == PostAs::Program && own.try_mark.is_some() {
        let archive = spell_as_filed(&mut name, own.spelled, &there);
        return Ok(Named { name, archive, tries: Vec::new(), notes, alerts });
    }
    name.try_mark = None;
    let released = newest(false);
    if let Some(r) = released.filter(|r| rank(r) > rank(own.revision())) {
        notes.push(format!("the newest program in the folder is revision {r}, so this one is too (the setup's name says {})", own.revision()));
        name.rev = r.to_string();
    }
    let has_program = there.iter().any(|t| t.name.try_mark.is_none() && t.name.rev == name.rev && !Filed::has(filed.unproven, t));
    let next = |rev: &str| next_revision(rev).ok_or_else(|| format!("there is no revision after {rev} in the shop's naming standard"));
    let older_programs =
        |rev: &str| there.iter().filter(|t| t.name.try_mark.is_none() && rank(&t.name.rev) < rank(rev)).map(|t| t.file.clone()).collect::<Vec<_>>();
    // Filed under a proven program's name while another is being tried: what is in it may be the
    // changes still being proven (Verify Vera, #719).
    let being_tried = |name: &ProgramName| {
        let whole = there.iter().filter(|t| t.name.try_mark.is_some() && !Filed::has(filed.parts, t));
        whole.map(|t| t.name.rev.as_str()).max_by_key(|r| rank(r)).map(|rev| {
            format!("tries for revision {rev} are still in the folder, but this is filed as {name}, the name of a proven program. While it is being proven, post it as a try; when it is, post as Proven")
        })
    };
    let mut tries = Vec::new();
    let mut archive: Vec<String> = match post_as {
        PostAs::Program => {
            alerts.extend(being_tried(&name));
            Vec::new()
        }
        PostAs::Try { letter, number } => {
            let letter = letter.to_ascii_uppercase();
            if !TRY_LETTERS.contains(&letter) {
                return Err(format!("\"{letter}\" is not a try letter: R rough, S semi-finish, F finish, D drill, T anything else"));
            }
            if has_program {
                let rev = next(&name.rev)?;
                notes.push(format!("revision {} is already in the folder, so this is a try for revision {rev}", name.rev));
                name.rev = rev;
            }
            let of_letter = |n: &ProgramName| n.try_mark.filter(|(c, _)| *c == letter && n.rev == name.rev).map(|(_, n)| n);
            let used = there.iter().chain(&before).chain(&at_machine).filter_map(|t| of_letter(&t.name)).max().unwrap_or(0);
            let number = match number {
                Some(0) => return Err("a try's number starts at 1".into()),
                Some(n) => n,
                None => used.saturating_add(1),
            };
            // An earlier try of the same toolpaths goes, so nobody runs the old one.
            let its = |t: &&Tried| Filed::has(filed.same_toolpaths, t);
            let earlier = there.iter().filter(its).filter(|t| of_letter(&t.name).is_some_and(|n| n != number)).map(|t| t.file.clone()).collect();
            name.try_mark = Some((letter, number));
            earlier
        }
        PostAs::Proven => {
            let tried = at_machine.iter().map(|t| &t.name).filter(|n| n.try_mark.is_some()).map(|n| n.rev.as_str());
            match tried.chain(newest(true)).max_by_key(|r| rank(r)) {
                Some(rev) if rank(rev) >= rank(&name.rev) => name.rev = rev.to_string(),
                _ => notes.push(format!("no try for revision {} was in the folder", name.rev)),
            }
            tries = there.iter().filter(|t| t.name.try_mark.is_some()).cloned().collect();
            tries.iter().map(|t: &Tried| t.file.clone()).chain(older_programs(&name.rev)).collect()
        }
        PostAs::NextRevision => {
            if has_program {
                name.rev = next(&name.rev)?;
            } else {
                notes.push(format!("no program was in the folder yet, so this one is revision {}", name.rev));
            }
            alerts.extend(being_tried(&name));
            older_programs(&name.rev)
        }
    };
    for file in spell_as_filed(&mut name, own.spelled, &there) {
        if !archive.contains(&file) {
            archive.push(file);
        }
    }
    Ok(Named { name, archive, tries, notes, alerts })
}

/// Writes `name` out as its file in the folder does, unless the person `typed` it one way: the same
/// program is never put beside itself under another spelling. Returns its files that are spelled
/// another way still, which go to the archive.
fn spell_as_filed(name: &mut ProgramName, typed: Spelled, there: &[Tried]) -> Vec<String> {
    let same: Vec<&Tried> = there.iter().filter(|t| t.name.is(name)).collect();
    // The mark of a further program needs a written stage, so the first program's file is asked.
    let filed = same.iter().filter(|t| t.piece.is_none()).map(|t| t.name.spelled);
    name.spelled = if typed == Spelled::default() { filed.min_by_key(|s| s.stage || s.rev).unwrap_or(typed) } else { typed };
    same.iter().filter(|t| t.piece.is_none() && t.name.spelled != name.spelled).map(|t| t.file.clone()).collect()
}

/// The line that marks a try, on its sheet and in the post's answer.
pub fn try_line(mark: (char, u32)) -> String {
    format!("TRY {}{}: this program is being proven. It must not run production", mark.0, mark.1)
}

/// The most characters a Mazak SmoothEz program name takes (operating manual CD55SG0011E, 3-4).
pub const MAZAK_NAME_LEN: usize = 16;

/// A control that takes only so many characters in a program's name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Control<'a> {
    pub max: usize,
    /// The part name the programmer typed for it (George, 2026-12-23: "I type a short part name
    /// per job"); without one the end of the part number stands in.
    pub short_part: Option<&'a str>,
    /// The letter of a lettered op (`50.a`), kept after the typed name (`11D6.a_OP50-1A`), which
    /// stands for every piece of the part.
    pub letter: Option<&'a str>,
}

/// `text` as a name a SmoothEz control takes: letters, digits, `+ - _ .`, not starting with a
/// period or a zero (`P` stands in for a zero).
fn control_text(text: &str) -> String {
    let clean: String = text.chars().map(|c| if c.is_ascii_alphanumeric() || "+-_.".contains(c) { c } else { '-' }).collect();
    let clean = clean.trim_start_matches(['-', '_', '.', '+']);
    clean.strip_prefix('0').map_or_else(|| clean.to_string(), |rest| format!("P{rest}"))
}

/// `name` as `control` takes it. With a short part name typed: that and the whole op, stage,
/// revision and try, which are never cut (`11D6_OP50-1B`). Without one: the whole name when it
/// fits, else the end of the part number (what tells sister parts apart) and the ending:
/// `123456-5007-0010_OP50-1AR1` is `7-0010_OP50-1AR1`. `piece` numbers a further program of the
/// same post, for a tool loaded by hand (`.2`). An ending longer than `max` is given as it is.
pub fn control_name(name: &ProgramName, control: Control<'_>, piece: Option<usize>) -> String {
    let max = control.max;
    let piece = piece.map_or_else(String::new, |n| format!(".{n}"));
    // `OP50.2` would read as op 50.2, so the mark of a further program goes after a written `-1`.
    let mut ending = ProgramName { part: String::new(), ..name.clone() };
    ending.spelled.stage |= !piece.is_empty() && ending.to_string().ends_with(&ending.op);
    let whole = control_text(&ProgramName { part: name.part.clone(), ..ending.clone() }.to_string()) + &piece;
    if control.short_part.is_none() && whole.chars().count() <= max {
        return whole;
    }
    let ending = ending.to_string() + &piece;
    let room = max.saturating_sub(ending.chars().count() + 1);
    let part = match control.short_part {
        Some(typed) => {
            let letter = control.letter.map_or_else(String::new, |l| format!(".{}", l.to_ascii_lowercase()));
            let typed: String = control_text(typed).chars().take(room.saturating_sub(letter.len())).collect();
            typed + &letter
        }
        None => control_text(&name.part.chars().skip(name.part.chars().count().saturating_sub(room)).collect::<String>()),
    };
    if part.is_empty() { ending } else { format!("{part}_{ending}") }
}

/// A name that is not the standard's, cut to what a control takes.
pub fn control_stem(stem: &str, max: usize) -> String {
    let text: String = control_text(stem).chars().take(max).collect();
    if text.is_empty() { "PROGRAM".into() } else { text }
}

/// Whether two programs are the same but for their own names in the comments: `a` is named
/// `a_name`, `b` is `b_name`. Empty lines say nothing, and a note to the operator cuts nothing.
pub fn same_but_name(a: (&str, &str), b: (&str, &str)) -> bool {
    let plain = |(text, name): (&str, &str)| {
        let name = name.to_ascii_uppercase();
        let lines = text.lines().map(str::trim_end).filter(|l| !l.is_empty() && !l.starts_with("(NOTE: "));
        lines.map(|l| l.to_ascii_uppercase().replace(&name, "")).collect::<Vec<_>>()
    };
    plain(a) == plain(b)
}

#[cfg(test)]
#[path = "tries_tests.rs"]
mod tests;
