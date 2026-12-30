//! What a posted program and a saved design are called, and the folders beside them, for a design
//! opened for a ProShop job. The names themselves are the shop's program-name standard, read and
//! numbered in [`crate::filing`]; this picks the part, op and ending for one setup.

use crate::filing::{ProgramName, Spelled, file_stem, is_fixture_program, parse_program_name};
use crate::job::JobContext;
use crate::job_file::JobOp;

/// The folder, inside a posted op's `OP<n>` folder, the setup sheet and its pictures go in, so the
/// program sits on its own (George, 2026-12-22: "id like the nc files on their own here maybe we
/// put everything else in a folder").
pub const SHEET_SUBFOLDER: &str = "Setup sheet";

/// The standard name of the program a setup posts, `<part>_OP<op><stage><rev><try>`, and what is
/// worth saying about it. The stage, revision and try are the setup name's own; without them the
/// stage is `-1` (`-0` when the setup only probes, `probe_only`) and the revision `A`, neither
/// of them written out (George, 2026-12-27: "the 1 and the A are implied if they are not there"). A fixture program's setup
/// (`1234-501.a-FX50_OP10`) keeps the part its own name gives.
pub fn setup_program(part: &str, op: u32, setup_name: &str, probe_only: bool) -> (ProgramName, Vec<String>) {
    let mut notes = Vec::new();
    let read = parse_program_name(setup_name);
    if read.name.is_none() && crate::op_number_in(setup_name).is_some() {
        notes.push(format!(
            "the ending of \"{}\" is not in the shop's naming standard, so the program takes the usual one: check it",
            setup_name.trim()
        ));
    }
    let own = read.name.as_ref();
    let part = own.map(|n| n.part.trim()).filter(|p| !p.is_empty() && is_fixture_program(setup_name)).unwrap_or(part.trim());
    let name = ProgramName {
        part: part.to_string(),
        op: op.to_string(),
        stage: own.and_then(|n| n.stage).or(Some(u32::from(!probe_only))),
        rev: own.map(|n| n.rev.clone()).filter(|r| !r.is_empty()).unwrap_or_else(|| "A".into()),
        try_mark: own.and_then(|n| n.try_mark),
        spelled: Spelled::default(),
    };
    (name, notes)
}

/// The part slot of a program name, the part as the customer writes it: the K: part folder's name
/// when the job's sheet folder is that part's `G-Code` folder (as ProShop's Open in SolidCraft
/// passes it), else the job's part number. Folders split at `\` or `/`, whatever system reads it.
pub fn part_for_name(sheet_folder: Option<&str>, part_number: Option<&str>) -> Option<String> {
    let from_folder = sheet_folder.and_then(part_folder).and_then(|(folder, _)| folder.rsplit(['\\', '/']).next()).map(str::trim);
    from_folder.or(part_number.map(str::trim)).filter(|p| !p.is_empty()).map(str::to_string)
}

/// `part` with an op's letter on it. A lettered op (`50.a`) is a separate piece of the part, so its
/// letter goes on the part, in lower case, and the op stays a whole number: ProShop's `50.A` on
/// `7501-201` is `7501-201.a_OP50-1A` (George, 2026-12-24, proshop-project #27). `None` when the
/// part number already ends in a piece's letter: that name is left to the person.
pub fn part_with_letter(part: &str, letter: &str) -> Option<String> {
    let part = part.trim();
    let piece = part.rsplit_once('.').map(|(_, end)| end);
    let has_letter = piece.is_some_and(|p| (1..=crate::job_file::MAX_OP_LETTERS).contains(&p.len()) && p.bytes().all(|c| c.is_ascii_alphabetic()));
    (!part.is_empty() && !has_letter).then(|| format!("{part}.{}", letter.to_ascii_lowercase()))
}

/// The Work Order's lettered op a setup is for, read from its name: the letter on the job's part
/// (`7501-201.a_OP50-1A`) or on the op (`OP50.a`). `op` is the setup's op number when it has one
/// set. `None` for a setup of a plain op, and for every setup of a job with no lettered ops.
pub fn lettered_op<'a>(job: &'a JobContext, setup_name: &str, op: Option<u32>) -> Option<&'a JobOp> {
    if is_fixture_program(setup_name) {
        return None;
    }
    let name = parse_program_name(setup_name).name?;
    let parts = [job.part_number.clone(), part_for_name(job.sheet_folder.as_deref(), job.part_number.as_deref())];
    job.ops.iter().filter(|o| op.is_none_or(|n| n == o.op)).find(|o| {
        let Some(letter) = o.letter.as_deref() else { return false };
        let on_part = |p: &String| part_with_letter(p, letter).is_some_and(|p| p.eq_ignore_ascii_case(&name.part));
        name.op.eq_ignore_ascii_case(&o.number()) || (name.op == o.op.to_string() && parts.iter().flatten().any(on_part))
    })
}

/// Whether a new op folder is named with the part first, like the program in it. Off while the
/// shop's system lists only folders that start with `OP`.
const PART_ON_NEW_FOLDERS: bool = false;

/// The two names the folder of a setup's programs can have inside the job's `G-Code` folder: first
/// the one a new folder gets, then the one it may have already. They are `OP50` (`OP50.a` for a
/// lettered op, spelled as the shop's system has it) and the program's own part and op,
/// `7501-201_OP50` (`7501-201.a_OP50`), without its revision or try, which change while the folder
/// stays. Both are the plain one when the job has no part.
pub fn op_folder_names(job: &JobContext, op: u32, setup_name: &str) -> [String; 2] {
    folder_names(job, op, setup_name, PART_ON_NEW_FOLDERS)
}

fn folder_names(job: &JobContext, op: u32, setup_name: &str, part_first: bool) -> [String; 2] {
    let lettered = lettered_op(job, setup_name, Some(op));
    let number = lettered.map_or_else(|| op.to_string(), JobOp::number);
    let plain = format!("OP{number}");
    let part = part_for_name(job.sheet_folder.as_deref(), job.part_number.as_deref());
    let with_part = part.and_then(|part| {
        // A part that already ends in a piece's letter keeps the op's letter on the op.
        let own = match lettered.and_then(|o| o.letter.as_deref()) {
            Some(letter) => part_with_letter(&part, letter).map_or_else(|| format!("{part}_{plain}"), |p| format!("{p}_OP{op}")),
            None => format!("{}_{plain}", setup_program(&part, op, setup_name, false).0.part),
        };
        file_stem(&own)
    });
    let with_part = with_part.unwrap_or_else(|| plain.clone());
    if part_first { [with_part, plain] } else { [plain, with_part] }
}

/// What stands between the part and its revision in a design's name, as the shop's system writes it
/// on the part's own print (`7501-201_Rev_B.pdf`).
const REV_MARK: &str = "_Rev_";

/// The name a part's design is saved under: the part, and its revision when that is known (George,
/// 2026-12-27: "we need the part rev to be added to the file name when saving the millmold file"),
/// `7501-201_Rev_B`. This is the customer's revision of the part, not the one in a program's name.
pub fn design_name(part: &str, rev: Option<&str>) -> String {
    match rev.and_then(plain_rev) {
        Some(rev) => format!("{part}{REV_MARK}{rev}"),
        None => part.to_string(),
    }
}

/// `rev` as it goes in a file's name: without a "Rev" of its own (`Rev. B` is `B`), and with `-`
/// for what a file name can't hold.
fn plain_rev(rev: &str) -> Option<String> {
    let rev = rev.trim();
    let own = rev.get(..3).filter(|w| w.eq_ignore_ascii_case("rev")).and_then(|_| rev.get(3..));
    let bare = own.filter(|r| r.starts_with([' ', '.', '_', ':'])).map_or(rev, |r| r.trim_start_matches([' ', '.', '_', ':']));
    file_stem(if bare.is_empty() { rev } else { bare })
}

/// Whether a design's file name (without its ending) says it is `part` at another revision than
/// `rev`. A name with no revision in it, as designs were saved before, says nothing.
pub fn names_another_rev(stem: &str, part: &str, rev: Option<&str>) -> bool {
    let Some(rev) = rev.and_then(plain_rev) else { return false };
    let Some((own, rest)) = stem.split_at_checked(part.len()) else { return false };
    let Some((mark, named)) = rest.split_at_checked(REV_MARK.len()) else { return false };
    let named = named.trim();
    // `B (2)` is a second file of revision B.
    let same = named.split_at_checked(rev.len()).is_some_and(|(r, after)| r.eq_ignore_ascii_case(&rev) && (after.is_empty() || after.starts_with(' ')));
    own.eq_ignore_ascii_case(part) && mark.eq_ignore_ascii_case(REV_MARK) && !named.is_empty() && !same
}

/// The part's design folder, `<part>\CAM_Data`, beside the job's `G-Code` sheet folder, written
/// with the sheet folder's own separator; `None` when the sheet folder is not a part's `G-Code`.
pub fn cam_data_folder(sheet_folder: &str) -> Option<String> {
    part_folder(sheet_folder).map(|(folder, sep)| format!("{folder}{sep}CAM_Data"))
}

/// The folder a `G-Code` folder is in and the separator between them; `None` for any other
/// folder and for one straight under a drive.
fn part_folder(sheet_folder: &str) -> Option<(&str, char)> {
    let (parent, last) = sheet_folder.trim().trim_end_matches(['\\', '/']).rsplit_once(['\\', '/'])?;
    let sep = if sheet_folder.trim().get(parent.len()..)?.starts_with('/') { '/' } else { '\\' };
    let parent = parent.trim_end_matches(['\\', '/']);
    (last.trim().eq_ignore_ascii_case("G-Code") && !parent.is_empty() && !parent.ends_with(':')).then_some((parent, sep))
}

#[cfg(test)]
#[path = "naming_tests.rs"]
mod tests;
