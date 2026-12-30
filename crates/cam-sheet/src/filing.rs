//! Where a posted program and its setup sheet go on K:, and under what names: the shop's
//! program-name standard (*CNC program names*, rev F, 2026-12-02), George's O-number rule, and
//! the replace-and-archive rule ProShop's own G-code filer uses (5176 `file_posted_program`,
//! George's card 2026-12-04). Plain rules with no file system: the post command carries out a
//! [`FilingPlan`]. Plan: `cam-plan/Plan - Filing posted programs on K (2026-12-06).md`.

use std::collections::BTreeSet;
use std::fmt;

use crate::windows_reserved;

/// The folder inside the job's G-Code folder that replaced programs move to (found in any
/// letter case).
pub const ARCHIVE_FOLDER: &str = "Archive G-code";

/// The longest program name kept, in characters (a Windows path stays well under its limit).
pub const MAX_NAME_LEN: usize = 120;

/// A program name read by the shop standard: `<part>_OP<op><stage><rev><try>`, for example
/// `1234-501.a_OP50-2B` or `00STD-4800-0004_OP50R3`. Stage 1 and revision A are implied where a name
/// doesn't say them (George, 2026-12-27): `OP50` and `OP50-1A` are one program ([`Self::is`]).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProgramName {
    /// The customer's part number as they write it, with their subitem style; a fixture
    /// program's `-FX50` mark stays part of it.
    pub part: String,
    /// The op number as written after `OP`, without leading zeros (`50`, `40.B`).
    pub op: String,
    /// `-1`, `-2` ... steps in one machine setup; `-0` is only the probe / work-offset program.
    pub stage: Option<u32>,
    /// The revision: one or two letters, never T (`A`, `B`, `AA`), or empty before the first
    /// proven program.
    pub rev: String,
    /// A try's mark: what is being tried (R rough, S semi-finish, F finish, D drill, T other) and
    /// its number. A try must not run production.
    pub try_mark: Option<(char, u32)>,
    /// What the name spells out though it is implied.
    pub spelled: Spelled,
}

/// Which of the implied `-1` and `A` a name was written with: a file keeps the name it has.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Spelled {
    pub stage: bool,
    pub rev: bool,
}

impl ProgramName {
    /// The stage it is, said or implied.
    pub fn stage_number(&self) -> u32 {
        self.stage.unwrap_or(1)
    }

    /// The revision it is, said or implied.
    pub fn revision(&self) -> &str {
        if self.rev.is_empty() { "A" } else { &self.rev }
    }

    /// Whether both name one program, whichever way each is written.
    pub fn is(&self, other: &Self) -> bool {
        self.part.eq_ignore_ascii_case(&other.part)
            && self.op == other.op
            && self.stage_number() == other.stage_number()
            && self.revision() == other.revision()
            && self.try_mark == other.try_mark
    }
}

impl fmt::Display for ProgramName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if !self.part.is_empty() {
            write!(f, "{}_", self.part)?;
        }
        write!(f, "OP{}", self.op)?;
        // After an op with a letter (`40.B`) the ending would read as more of it.
        let ending = self.revision() != "A" || self.spelled.rev || self.try_mark.is_some();
        let (stage, spelled) = (self.stage_number(), self.spelled.stage || self.op.contains('.') && ending);
        if stage != 1 || spelled {
            write!(f, "-{stage}")?;
        }
        if self.revision() != "A" || self.spelled.rev {
            write!(f, "{}", self.revision())?;
        }
        if let Some((c, n)) = self.try_mark {
            write!(f, "{c}{n}")?;
        }
        Ok(())
    }
}

/// What reading a name found: the name by the standard when it reads as one, and what is wrong
/// or worth saying in plain words. A typed name is always kept as typed; this only reads it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedName {
    pub name: Option<ProgramName>,
    pub warnings: Vec<String>,
}

/// Reads `text` by the standard. The op is the last `OP<n>` not inside a word; the ending runs
/// from it to a space or underscore and is read whatever its case. An ending the standard can't
/// read (`-1AX2`, `-1ABCD`, a T in the revision) gives no name and a warning naming it, so it is
/// never cut back to something else.
pub fn parse_program_name(text: &str) -> ParsedName {
    let mut warnings = Vec::new();
    let chars: Vec<char> = text.trim().chars().collect();
    let Some((start, digits_end)) = find_op(&chars) else {
        warnings.push(format!("\"{}\" has no OP number, so it can't be filed by op", text.trim()));
        return ParsedName { name: None, warnings };
    };
    let part: String = chars[..start].iter().collect::<String>().trim_end_matches(['_', ' ', '-']).to_string();
    let op_text: String = chars[start + 2..digits_end].iter().collect::<String>().trim_start_matches([' ', '_', '-']).to_string();
    let op = strip_zeros(&op_text);
    let tail: String = chars[digits_end..].iter().take_while(|c| !matches!(c, ' ' | '_')).collect();
    let Some((stage, rev, try_mark)) = read_ending(&tail) else {
        warnings.push(format!("the ending \"{tail}\" after OP{op} is not in the shop's naming standard; the name is kept as typed"));
        return ParsedName { name: None, warnings };
    };
    if part.is_empty() {
        warnings.push(format!("OP{op} has no part number in front of it"));
    }
    if let Some((c, n)) = try_mark {
        warnings.push(format!("this is a try ({c}{n}): it must not run production"));
    }
    let spelled = Spelled { stage: stage.is_some(), rev: !rev.is_empty() };
    ParsedName { name: Some(ProgramName { part, op, stage, rev, try_mark, spelled }), warnings }
}

/// `text` with `-stage` put after its op number (`OP50 rough` is `OP50-1 rough`, `P_OP50B` is
/// `P_OP50-1B`), and everything else as it was typed. `None` when it has no op number, has a stage
/// already, or ends in something the standard can't read.
pub fn with_stage(text: &str, stage: u32) -> Option<String> {
    let name = parse_program_name(text).name?;
    if name.stage.is_some() {
        return None;
    }
    let chars: Vec<char> = text.trim().chars().collect();
    let (_, end) = find_op(&chars)?;
    let (head, tail) = chars.split_at_checked(end)?;
    Some(format!("{}-{stage}{}", head.iter().collect::<String>(), tail.iter().collect::<String>()))
}

/// `text` up to the end of its op number (`P_OP50 rough` is `P_OP50`); `None` when it has none.
pub fn up_to_op(text: &str) -> Option<String> {
    let chars: Vec<char> = text.trim().chars().collect();
    let (_, end) = find_op(&chars)?;
    Some(chars.into_iter().take(end).collect())
}

/// The last `OP` (any case) not preceded by a letter or digit and followed, after at most one
/// space, `_` or `-`, by a digit: its index and the end of its op number (digits, then `.` and
/// letters or digits).
fn find_op(chars: &[char]) -> Option<(usize, usize)> {
    let mut found = None;
    let mut i = 0;
    while i + 2 < chars.len() {
        let is_op = chars[i].eq_ignore_ascii_case(&'o') && chars[i + 1].eq_ignore_ascii_case(&'p');
        let before_ok = i == 0 || !chars[i - 1].is_ascii_alphanumeric();
        if is_op && before_ok {
            let mut j = i + 2;
            if chars.get(j).is_some_and(|c| matches!(c, ' ' | '_' | '-')) && chars.get(j + 1).is_some_and(char::is_ascii_digit) {
                j += 1;
            }
            if chars.get(j).is_some_and(char::is_ascii_digit) {
                while chars.get(j).is_some_and(char::is_ascii_digit) {
                    j += 1;
                }
                if chars.get(j) == Some(&'.') && chars.get(j + 1).is_some_and(char::is_ascii_alphanumeric) {
                    j += 1;
                    while chars.get(j).is_some_and(char::is_ascii_alphanumeric) {
                        j += 1;
                    }
                }
                found = Some((i, j));
            }
        }
        i += 1;
    }
    found
}

fn strip_zeros(op: &str) -> String {
    let (whole, rest) = op.split_once('.').map_or((op, None), |(w, r)| (w, Some(r)));
    let whole = whole.trim_start_matches('0');
    let whole = if whole.is_empty() { "0" } else { whole };
    match rest {
        Some(r) => format!("{whole}.{}", r.to_ascii_uppercase()),
        None => whole.to_string(),
    }
}

/// `(-n)? letters (R|S|F|D|T digits)?`: a trailing number makes the letter before it the try's,
/// and the letters before that are the revision (`-1DR2` is revision D, rough try 2).
fn read_ending(tail: &str) -> Option<(Option<u32>, String, Option<(char, u32)>)> {
    let t: Vec<char> = tail.chars().collect();
    let mut i = 0;
    let mut stage = None;
    if t.first() == Some(&'-') {
        let digits: String = t[1..].iter().take_while(|c| c.is_ascii_digit()).collect();
        if digits.is_empty() {
            return None;
        }
        stage = Some(digits.parse::<u32>().ok()?);
        i = 1 + digits.len();
    }
    let rest: Vec<char> = t[i..].to_vec();
    if !rest.iter().all(char::is_ascii_alphanumeric) {
        return None;
    }
    let digits_at = rest.iter().rposition(|c| !c.is_ascii_digit()).map_or(0, |p| p + 1);
    let (letters, number) = rest.split_at(digits_at);
    if letters.iter().any(char::is_ascii_digit) {
        return None;
    }
    let (rev, try_mark): (Vec<char>, Option<(char, u32)>) = if number.is_empty() {
        (letters.to_vec(), None)
    } else {
        let (&mark, rev) = letters.split_last()?;
        let mark = mark.to_ascii_uppercase();
        if !matches!(mark, 'R' | 'S' | 'F' | 'D' | 'T') {
            return None;
        }
        let n: u32 = number.iter().collect::<String>().parse().ok()?;
        (rev.to_vec(), Some((mark, n)))
    };
    let rev: String = rev.iter().collect::<String>().to_ascii_uppercase();
    if rev.len() > 2 || rev.contains('T') {
        return None;
    }
    Some((stage, rev, try_mark))
}

/// Program numbers no program of ours is ever given: Haas locks the 9000s (Setting 23) and the
/// shop's probing macros live there.
pub const MACRO_NUMBERS: std::ops::RangeInclusive<u32> = 9000..=9999;

/// George's program number: O + op x 100 + stage, written as five digits; no stage counts as 1.
/// Ops 90 to 99 would land in [`MACRO_NUMBERS`], so they are 8000 + op x 10 + stage instead
/// (George, 2026-12-22: OP98-1 is O08981), which has room for stages 0 to 9.
/// Revisions and tries don't change it. An op that is not a whole number or is 1000 or more has
/// no number by the rule: `Err` is the warning to show (ProShop issue #14: flag it, never guess
/// or cut it short). The program is still filed; only its O-number is left for a person.
pub fn o_number(op: &str, stage: Option<u32>) -> Result<u32, String> {
    let op_n: u32 =
        op.parse().map_err(|_| format!("OP{op} is not a whole op number, so it has no program number by the shop's rule; set it by hand"))?;
    let stage = stage.unwrap_or(1);
    if op_n >= 1000 {
        return Err(format!("OP{op} is 1000 or more: its program number would not fit in five digits, so set it by hand"));
    }
    if (90..100).contains(&op_n) {
        if stage >= 10 {
            return Err(format!("OP{op}-{stage} has no program number by the shop's rule: ops 90 to 99 have room for stages 0 to 9"));
        }
        return Ok(8000 + op_n * 10 + stage);
    }
    if stage >= 100 {
        return Err(format!("stage -{stage} is 100 or more: it would run into the next op's program numbers, so set it by hand"));
    }
    Ok(op_n * 100 + stage)
}

/// The next number after `after` that isn't in `taken`: below 9000 for a number below it (going
/// down from `after` when there is none above), never in [`MACRO_NUMBERS`].
pub fn next_free_number(after: u32, taken: &BTreeSet<u32>) -> Option<u32> {
    let (low, high) = if after < 10_000 { (1, 8999) } else { (10_000, 99_999) };
    (after.saturating_add(1)..=high).chain((low..after.min(high + 1)).rev()).find(|n| !taken.contains(n))
}

/// The program numbers of every setup of a job, so no two of its programs share one: each entry of
/// `setups` is the number its name gives and how many programs it posts (more than one when a tool
/// is loaded by hand). The first setup to want a number has it; a later one takes the next free
/// one, and the further programs take free numbers after their setup's own, never one that another
/// setup's name gives.
pub fn job_numbers(setups: &[(u32, usize)]) -> Vec<Vec<u32>> {
    let mut taken: BTreeSet<u32> = setups.iter().map(|(n, _)| *n).collect();
    let mut given = BTreeSet::new();
    let mut out: Vec<Vec<u32>> = Vec::with_capacity(setups.len());
    for (wanted, _) in setups {
        let number = if given.insert(*wanted) && !MACRO_NUMBERS.contains(wanted) { Some(*wanted) } else { next_free_number(*wanted, &taken) };
        taken.extend(number);
        out.push(number.into_iter().collect());
    }
    for ((_, programs), numbers) in setups.iter().zip(&mut out) {
        while numbers.len() < *programs
            && let Some(next) = numbers.last().and_then(|last| next_free_number(*last, &taken))
        {
            taken.insert(next);
            numbers.push(next);
        }
    }
    out
}

/// The program number as the control shows it: `O05001`.
pub fn o_word(number: u32) -> String {
    format!("O{number:05}")
}

/// A fixture's program (`1234-501.a-FX50_OP10-1A`, `FX-0123_OP10A`, or a name with "fixture" in
/// it): never filed under the part's op. The same rule as ProShop's G-code drop box.
pub fn is_fixture_program(name: &str) -> bool {
    if name.to_ascii_lowercase().contains("fixture") {
        return true;
    }
    let chars: Vec<char> = name.chars().collect();
    let before = find_first_op(&chars).unwrap_or(chars.len());
    let head: Vec<char> = chars[..before].iter().map(char::to_ascii_lowercase).collect();
    head.windows(2)
        .enumerate()
        .any(|(i, w)| w == ['f', 'x'] && (i == 0 || !head[i - 1].is_ascii_alphanumeric()) && !head.get(i + 2).is_some_and(char::is_ascii_alphabetic))
}

fn find_first_op(chars: &[char]) -> Option<usize> {
    (0..chars.len().saturating_sub(2)).find(|&i| {
        chars[i].eq_ignore_ascii_case(&'o')
            && chars[i + 1].eq_ignore_ascii_case(&'p')
            && (i == 0 || !chars[i - 1].is_ascii_alphanumeric())
            && chars[i + 2..].iter().find(|c| !matches!(c, ' ' | '_' | '-')).is_some_and(char::is_ascii_digit)
    })
}

/// A name made safe as a Windows file name: characters Windows refuses become `-`, trailing dots
/// and spaces go, it is cut to [`MAX_NAME_LEN`], and a device name (`CON`, `COM1`) gets
/// `program ` in front. `None` for a name with nothing left.
pub fn file_stem(name: &str) -> Option<String> {
    let stem: String = name.chars().map(|c| if c.is_control() || r#"<>:"/\|?*"#.contains(c) { '-' } else { c }).collect();
    let stem: String = stem.trim().chars().take(MAX_NAME_LEN).collect();
    let stem = stem.trim_end_matches(['.', ' ']).to_string();
    if stem.is_empty() || stem == "." || stem == ".." {
        return None;
    }
    Some(if windows_reserved(&stem) { format!("program {stem}") } else { stem })
}

/// When a file was replaced, local time, for its archive name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stamp {
    pub year: u32,
    pub month: u32,
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
}

impl fmt::Display for Stamp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:04}-{:02}-{:02} {:02}{:02}", self.year, self.month, self.day, self.hour, self.minute)
    }
}

/// A replaced file's name in [`ARCHIVE_FOLDER`]: `OP50 <its stem> (replaced 2026-12-06 1530).nc`,
/// then ` (2)`, ` (3)` ... before the extension when that name is taken (ignoring case).
pub fn archive_name(op: &str, file: &str, when: Stamp, taken: &[String]) -> String {
    let (stem, ext) = split_ext(file);
    free_name(&format!("OP{op} {stem} (replaced {when})"), ext, taken)
}

/// The name a new file is written under first, beside the old one: `<stem>.new.nc`, or
/// `<stem>.new (2).nc` when that is taken.
pub fn staged_name(file: &str, taken: &[String]) -> String {
    let (stem, ext) = split_ext(file);
    free_name(&format!("{stem}.new"), ext, taken)
}

fn split_ext(file: &str) -> (&str, &str) {
    match file.rfind('.') {
        Some(i) if i > 0 => (&file[..i], &file[i..]),
        _ => (file, ""),
    }
}

fn free_name(stem: &str, ext: &str, taken: &[String]) -> String {
    let is_taken = |n: &str| taken.iter().any(|t| t.eq_ignore_ascii_case(n));
    let mut name = format!("{stem}{ext}");
    let mut n = 2;
    while is_taken(&name) {
        name = format!("{stem} ({n}){ext}");
        n += 1;
    }
    name
}

/// The archive folder's name as it is in the G-Code folder's listing (any letter case, spaces
/// around ignored), or `None` when it has to be made as [`ARCHIVE_FOLDER`].
pub fn find_archive_folder(gcode_listing: &[String]) -> Option<String> {
    gcode_listing.iter().find(|n| n.trim().eq_ignore_ascii_case(ARCHIVE_FOLDER)).cloned()
}

/// What posting does to one file in the op folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileStep {
    /// No file of that name: write it.
    New { file: String },
    /// A file of that name is there. If its bytes are exactly the new file's, change nothing.
    /// Otherwise (a different post, or the file edited by hand since) write
    /// `staged` beside it, move the old one to the archive as `archived`, then rename `staged` to
    /// `file`; if that last rename fails, move the old one back, so the op folder is never left
    /// without the program.
    Replace { file: String, staged: String, archived: String },
}

/// Everything one post does in `<sheet folder>\OP<n>\`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FilingPlan {
    /// The archive folder's name in the G-Code folder, and whether it has to be made first.
    pub archive_folder: String,
    pub make_archive: bool,
    pub steps: Vec<FileStep>,
    /// A name asked for twice (ignoring case) is planned once; each repeat is named here.
    pub warnings: Vec<String>,
}

/// The plan for writing `files` into op `op`'s folder, given what that folder, the G-Code folder
/// and the archive folder hold now (file names only). Names are matched ignoring case, as
/// Windows does; two replaces in one minute get ` (2)` in the archive. A name given twice is
/// planned once, with a warning, so two writes never race for one file.
pub fn filing_plan(
    op: &str,
    files: &[String],
    op_listing: &[String],
    gcode_listing: &[String],
    archive_listing: &[String],
    when: Stamp,
) -> FilingPlan {
    let found = find_archive_folder(gcode_listing);
    let make_archive = found.is_none();
    let archive_folder = found.unwrap_or_else(|| ARCHIVE_FOLDER.to_string());
    let mut archive_taken: Vec<String> = archive_listing.to_vec();
    let mut op_taken: Vec<String> = op_listing.to_vec();
    let mut steps = Vec::new();
    let mut warnings = Vec::new();
    let mut asked: Vec<&String> = Vec::new();
    for file in files {
        if asked.iter().any(|a| a.eq_ignore_ascii_case(file)) {
            warnings.push(format!("{file} was given twice, so it is filed once"));
            continue;
        }
        asked.push(file);
        let existing = op_listing.iter().find(|n| n.eq_ignore_ascii_case(file));
        match existing {
            None => steps.push(FileStep::New { file: file.clone() }),
            Some(old) => {
                let staged = staged_name(old, &op_taken);
                op_taken.push(staged.clone());
                let archived = archive_name(op, old, when, &archive_taken);
                archive_taken.push(archived.clone());
                steps.push(FileStep::Replace { file: old.clone(), staged, archived });
            }
        }
    }
    FilingPlan { archive_folder, make_archive, steps, warnings }
}

/// The program's file and its setup sheet's, side by side in the op folder, from the program's
/// name (kept as typed) and the post's extension (`nc` for every Haas, `eia` for the Mazak):
/// `1234-501.a_OP50-2B.nc` and `1234-501.a_OP50-2B.sheet.json`. Its pictures take the same stem
/// (`crate::pictures::picture_names`). `None` when nothing is left of the name.
pub fn program_files(name: &str, extension: &str) -> Option<(String, String)> {
    let stem = file_stem(name)?;
    let ext: String = extension.trim_start_matches('.').chars().filter(char::is_ascii_alphanumeric).collect();
    if ext.is_empty() {
        return None;
    }
    Some((format!("{stem}.{ext}"), format!("{stem}{}", crate::SHEET_FILE_SUFFIX)))
}
