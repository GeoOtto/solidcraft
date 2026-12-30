//! Simulate playing the posted program instead of the toolpaths: the setup's program is posted
//! in memory with its machine's own post, read back, and each operation's moves in it take the
//! place of its toolpath's. Nothing is written to disk.
//!
//! An operation is played from the program whole or not at all. One with a line that can't be
//! followed (an arc cut as the table turns, compensation in the control, a probing cycle, engraved text) is
//! played from its toolpath, and said: with only some of its moves the stock after it would be
//! wrong.

use solidcraft_cam_sim::machine::{NotChecked, ProgramMoves, ProgramRun, program_moves_on};
use solidcraft_doc::manufacture::model::{Machine, Move, Operation, Setup, Toolpath, Vec3};

use super::manufacture_stock_view::STOPPED;
use crate::Session;

/// A line of the program being played: which of the setup's programs
/// ([`Player::programs`](super::manufacture_playback::Player::programs)), and its line, from 1.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProgramLine {
    pub program: usize,
    pub line: usize,
}

/// A posted program as it is played.
#[derive(Clone, Debug, PartialEq)]
pub struct PlayedText {
    /// Its O number.
    pub number: u32,
    pub text: String,
    /// Where each line starts in `text`, so a line of a long program is found at once.
    starts: Vec<usize>,
}

impl PlayedText {
    #[must_use]
    pub fn new(number: u32, text: String) -> PlayedText {
        let mut starts = vec![0];
        starts.extend(text.match_indices('\n').map(|(at, _)| at + 1));
        PlayedText { number, text, starts }
    }

    /// Line `line` of it, from 1. Cheap.
    #[must_use]
    pub fn row(&self, line: usize) -> Option<&str> {
        let from = *self.starts.get(line.checked_sub(1)?)?;
        self.text.get(from..)?.lines().next()
    }
}

/// How far apart a toolpath's place and the program's may be to be the same place, mm: a little
/// over a word's rounding in inches.
const SAME_PLACE: f64 = 0.005;

/// How many of the program's moves are looked through for the end of one toolpath move: one hole's
/// pecks and more.
const LOOK_AHEAD: usize = 2_000;

/// One operation's moves in the program.
struct ProgramOp {
    id: String,
    toolpath: Toolpath,
    program: usize,
    /// The program line of each move.
    lines: Vec<usize>,
    /// Where each move of the operation's own toolpath comes among the program's.
    moves: Vec<usize>,
}

/// The programs of a setup and the operations played from them.
#[derive(Default)]
pub(super) struct ProgramRuns {
    pub(super) texts: Vec<PlayedText>,
    ops: Vec<ProgramOp>,
}

/// Whether the programs `machine` runs can be read back and played: only a Haas's so far.
pub(super) fn reads_back(machine: &Machine) -> bool {
    machine.post == "haas-ngc"
}

impl ProgramRuns {
    /// Posts `setup` (as readers take it) in memory and reads it back. What is played from its
    /// toolpath all the same is said in `notes`.
    ///
    /// # Errors
    /// Why no operation can be played from the program: no machine, a control whose programs
    /// can't be read back, or nothing the post can write; [`STOPPED`] when `cancel` says so.
    pub(super) fn of(
        s: &Session,
        st: &solidcraft_doc::ModelState,
        setup: &Setup,
        cancel: &dyn Fn() -> bool,
        notes: &mut Vec<String>,
    ) -> Result<ProgramRuns, String> {
        let mfg = &s.doc.manufacture;
        let machine = setup.machine.as_deref().and_then(|id| mfg.machines.iter().find(|m| m.id == id)).ok_or("the setup has no machine")?;
        if !reads_back(machine) {
            return Err(format!("the {}'s programs can't be read back yet, only a Haas's", machine.name));
        }
        let live: Vec<&Operation> = setup.operations.iter().filter(|o| !o.suppressed).collect();
        let mut toolpaths: Vec<Toolpath> = Vec::new();
        for o in &live {
            if cancel() {
                return Err(STOPPED.into());
            }
            if let Ok((t, _, _)) = super::manufacture_toolpath::toolpath_of(s, st, &o.id) {
                toolpaths.push(Toolpath::clone(&t));
            }
        }
        let names = super::manufacture_program_names::program_names(s, setup, None, None)?;
        let comment = names.name.as_ref().map_or_else(|| setup.name.clone(), ToString::to_string);
        let (programs, refused) = super::manufacture_output::post_what_can_be(mfg, setup, &names.numbers, &names.others, &comment, &toolpaths, None)?;
        if cancel() {
            return Err(STOPPED.into());
        }
        let refusal = |id: &str| refused.iter().find(|(r, _)| r == id).map(|(_, why)| why);
        let compensated: Vec<_> = live.iter().map(|o| (o.name.as_str(), o.compensation)).collect();
        // The operations by the comment each has in the program, in the order they are posted.
        // (One the post refuses has none.)
        let posted: Vec<(&str, String)> = toolpaths
            .iter()
            .filter(|t| refusal(&t.operation).is_none())
            .filter_map(|t| live.iter().find(|o| o.id == t.operation))
            .map(|o| (o.id.as_str(), solidcraft_cam_post::haas::operation_comment(&o.name)))
            .collect();
        let mut out = ProgramRuns::default();
        let mut names = Vec::new();
        let mut moves = Vec::new();
        for p in programs {
            if cancel() {
                return Err(STOPPED.into());
            }
            let back = solidcraft_cam_post::haas::read_back_posted(&p.text, machine, &compensated);
            moves.push(program_moves_on(&back, machine));
            names.push(back.sections.into_iter().map(|s| (s.line, s.name)).collect::<Vec<_>>());
            out.texts.push(PlayedText::new(p.number, p.text));
        }
        let read: Vec<_> = section_operations(&names, &posted, setup.runs().len() <= 1).into_iter().zip(moves).collect();
        for t in &toolpaths {
            let Some(op) = live.iter().find(|o| o.id == t.operation) else { continue };
            // The probe cuts nothing and is not shown, from the toolpath or the program: its moves
            // must never reach the stock.
            if super::manufacture_toolpath::is_probing(op) {
                continue;
            }
            if let Some(why) = refusal(&op.id) {
                notes.push(format!("'{}' is played from its toolpath: {why}", op.name));
                continue;
            }
            match operation_run(&read, &op.id, setup) {
                Ok((program, run)) => out.ops.push(ProgramOp::of(t, program, run)),
                Err(why) => notes.push(format!("'{}' is played from its toolpath, not the program: {why}", op.name)),
            }
        }
        if out.ops.is_empty() {
            return Err("none of its toolpaths can be followed in the program".into());
        }
        Ok(out)
    }

    /// The moves to play for `operation`: the program's, when it is played from it.
    pub(super) fn toolpath(&self, operation: &str) -> Option<&Toolpath> {
        self.op(operation).map(|o| &o.toolpath)
    }

    /// The program line of played move `move_index` of `operation`.
    pub(super) fn line(&self, operation: &str, move_index: usize) -> Option<ProgramLine> {
        let op = self.op(operation)?;
        Some(ProgramLine { program: op.program, line: *op.lines.get(move_index)? })
    }

    /// Where move `move_index` of `operation`'s own toolpath comes among the moves played.
    pub(super) fn played_move(&self, operation: &str, move_index: usize) -> usize {
        self.op(operation).and_then(|o| o.moves.get(move_index)).copied().unwrap_or(move_index)
    }

    /// For each move played of `operation`, the move of its own toolpath it is part of: the first
    /// that ends there or later.
    pub(super) fn own_moves(&self, operation: &str) -> Vec<usize> {
        let Some(op) = self.op(operation) else { return Vec::new() };
        (0..op.toolpath.moves.len()).map(|played| op.moves.partition_point(|at| *at < played)).collect()
    }

    fn op(&self, id: &str) -> Option<&ProgramOp> {
        self.ops.iter().find(|o| o.id == id)
    }
}

/// A program's section: its first line, and what it is of.
type Section = (usize, SectionOf);

#[derive(Clone, Debug, PartialEq)]
enum SectionOf {
    Operation(String),
    /// One of these, of one name, with nothing to tell which.
    OneOf(Vec<String>),
    /// None that was posted.
    Unknown,
}

/// What each section of `programs` (its first line and its comment) is of, by its comment.
/// `posted` is the operations in the order they were posted, each with its comment.
///
/// Those of one name are told apart by which comes first only where that is certain: the setup is
/// cut in one place (in several vises the order runs back and forth), their sections are all in
/// one program, and none is missing. Else a toolpath would be played with another one's moves.
fn section_operations(programs: &[Vec<(usize, String)>], posted: &[(&str, String)], one_run: bool) -> Vec<Vec<Section>> {
    // (In several vises a comment has the vise's offset after the name, so `FACE - G55` is one name
    // with `FACE`.)
    let one_name = |a: &str, b: &str| if one_run { a == b } else { solidcraft_cam_post::haas::one_name_in_vises(a, b) };
    let ids = |name: &str| -> Vec<String> { posted.iter().filter(|(_, c)| one_name(c, name)).map(|(id, _)| (*id).to_string()).collect() };
    programs
        .iter()
        .map(|sections| {
            let same = |name: &str, until: usize| sections.iter().take(until).filter(|(_, n)| n == name).count();
            let of = |(k, (line, name)): (usize, &(usize, String))| {
                let mut ids = ids(name);
                let of = match ids.len() {
                    0 => SectionOf::Unknown,
                    1 => SectionOf::Operation(ids.remove(0)),
                    n if one_run && same(name, sections.len()) == n => match ids.into_iter().nth(same(name, k)) {
                        Some(id) => SectionOf::Operation(id),
                        None => SectionOf::Unknown,
                    },
                    _ => SectionOf::OneOf(ids),
                };
                (*line, of)
            };
            sections.iter().enumerate().map(of).collect()
        })
        .collect()
}

/// The one stretch of the programs that is `operation` in the setup's own work offset, or why it
/// can't be played from them.
fn operation_run<'a>(read: &'a [(Vec<Section>, ProgramMoves)], operation: &str, setup: &Setup) -> Result<(usize, &'a ProgramRun), String> {
    let mut found = None;
    for (program, (sections, moves)) in read.iter().enumerate() {
        for (k, (from, id)) in sections.iter().enumerate() {
            match id {
                SectionOf::Operation(id) if id == operation => {}
                SectionOf::OneOf(ids) if ids.iter().any(|id| id == operation) => {
                    return Err(format!("{} toolpaths have this name, and the program doesn't tell which is which", ids.len()));
                }
                _ => continue,
            }
            // (In several vises, once in each vise's offset: only the holding one's is played, and
            // the copies are drawn from it.)
            let mut runs = moves.runs.iter().filter(|r| r.section == Some(k) && r.offset == setup.wcs.offset);
            let run = runs.next();
            let until = sections.get(k + 1).map_or(usize::MAX, |s| s.0);
            let lost: Option<&NotChecked> = moves.not_followed.iter().find(|n| n.to >= *from && n.from < until);
            match (run, lost) {
                (_, Some(n)) => return Err(format!("line {}, {}", n.from.max(*from), n.why)),
                (None, None) => continue,
                (Some(_), None) if runs.next().is_some() => return Err("the tool goes away and comes back in the middle of it".into()),
                (Some(run), None) => {
                    if found.is_some() {
                        return Err("the program cuts it more than once".into());
                    }
                    found = Some((program, run));
                }
            }
        }
    }
    found.ok_or_else(|| "it is not in the program".into())
}

impl ProgramOp {
    fn of(own: &Toolpath, program: usize, run: &ProgramRun) -> ProgramOp {
        ProgramOp {
            id: own.operation.clone(),
            program,
            lines: run.lines.clone(),
            moves: matched(&in_setup(&own.moves, own.work_plane), &in_setup(&run.moves, run.plane)),
            toolpath: Toolpath {
                operation: own.operation.clone(),
                tool: own.tool.clone(),
                spindle_rpm: own.spindle_rpm,
                coolant: own.coolant,
                work_plane: run.plane,
                moves: run.moves.clone(),
                findings: Vec::new(),
                control_profile: None,
            },
        }
    }
}

/// The ends of `moves`, written in `plane` (a toolpath's), in the setup's coordinates.
fn in_setup(moves: &[Move], plane: Option<(Vec3, Vec3, Vec3)>) -> Vec<Vec3> {
    let Some((o, x, z)) = plane else { return moves.iter().map(|m| m.to).collect() };
    let y = [z[1] * x[2] - z[2] * x[1], z[2] * x[0] - z[0] * x[2], z[0] * x[1] - z[1] * x[0]];
    moves.iter().map(|m| std::array::from_fn(|i| o[i] + x[i] * m.to[0] + y[i] * m.to[1] + z[i] * m.to[2])).collect()
}

/// For each move of a toolpath (by its end), the program's move that ends where it does, going forward only. A
/// move with none (left out as too short, or a cycle the control runs in strokes) is where the one
/// before it was, and so is one whose place comes only after the next move's: that is another pass
/// over it, and every move after it would be looked for too late.
fn matched(own: &[Vec3], program: &[Vec3]) -> Vec<usize> {
    let same = |a: Vec3, b: Vec3| a.iter().zip(b).all(|(a, b)| (a - b).abs() <= SAME_PLACE);
    let find = |from: usize, m: &Vec3, within: usize| program.iter().skip(from).take(within).position(|p| same(*p, *m));
    let mut at = 0;
    own.iter()
        .enumerate()
        .map(|(i, m)| {
            if let Some(k) = find(at, m, LOOK_AHEAD)
                && own.get(i + 1).and_then(|next| find(at + 1, next, k.saturating_sub(1))).is_none()
            {
                at += k;
            }
            at
        })
        .collect()
}

#[cfg(test)]
#[path = "manufacture_play_program_tests.rs"]
mod tests;
