//! Simulate playing the posted program instead of the toolpaths (George, 2026-12-24: "Does our
//! simulation simulate the gcode itself? ... It's more accurate"): the setup's program is posted
//! in memory with its machine's own post, read back, and each operation's moves in it take the
//! place of its toolpath's. Nothing is written to disk.
//!
//! An operation is played from the program whole or not at all. One with a line that can't be
//! followed (a table turned, compensation in the control, a probing cycle, engraved text) is
//! played from its toolpath, and said: with only some of its moves the stock after it would be
//! wrong.

use std::sync::Arc;

use solidcraft_cam_sim::machine::{NotChecked, ProgramMoves, ProgramRun, program_moves};
use solidcraft_doc::manufacture::model::{Move, Operation, Setup, Toolpath, Vec3};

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

impl ProgramRuns {
    /// Posts `setup` (as readers take it) in memory and reads it back. What is played from its
    /// toolpath all the same is said in `notes`.
    ///
    /// # Errors
    /// Why no operation can be played from the program: no machine, a control whose programs
    /// can't be read back, or nothing the post can write.
    pub(super) fn of(s: &Session, st: &solidcraft_doc::ModelState, setup: &Setup, notes: &mut Vec<String>) -> Result<ProgramRuns, String> {
        let mfg = &s.doc.manufacture;
        let machine = setup.machine.as_deref().and_then(|id| mfg.machines.iter().find(|m| m.id == id)).ok_or("the setup has no machine")?;
        if machine.post != "haas-ngc" {
            return Err(format!("the {}'s programs can't be read back yet, only a Haas's", machine.name));
        }
        let live: Vec<&Operation> = setup.operations.iter().filter(|o| !o.suppressed).collect();
        let toolpaths: Vec<Toolpath> = live
            .iter()
            .filter_map(|o| super::manufacture_toolpath::toolpath_of(s, st, &o.id).ok())
            .map(|(t, _, _): (Arc<Toolpath>, _, _)| Toolpath::clone(&t))
            .collect();
        let names = super::manufacture_program_names::program_names(s, setup, None)?;
        let comment = names.name.as_ref().map_or_else(|| setup.name.clone(), ToString::to_string);
        let (programs, _) = super::manufacture_output::post_what_can_be(mfg, setup, &names.numbers, &names.others, &comment, &toolpaths)?;
        let compensated: Vec<_> = live.iter().map(|o| (o.name.as_str(), o.compensation)).collect();
        // The operations by the comment each has in the program, in the order they are posted.
        let posted: Vec<(&str, String)> = toolpaths
            .iter()
            .filter_map(|t| live.iter().find(|o| o.id == t.operation))
            .map(|o| (o.id.as_str(), solidcraft_cam_post::haas::operation_comment(&o.name)))
            .collect();
        let mut out = ProgramRuns::default();
        let mut read = Vec::new();
        for p in &programs {
            let back = solidcraft_cam_post::haas::read_back_posted(&p.text, machine, &compensated);
            read.push((section_operations(back.sections.iter().map(|s| (s.line, s.name.as_str())), &posted), program_moves(&back, machine.rapid)));
            out.texts.push(PlayedText { number: p.number, text: p.text.clone() });
        }
        for t in &toolpaths {
            let Some(op) = live.iter().find(|o| o.id == t.operation) else { continue };
            // The probe cuts nothing and is not shown, from the toolpath or the program: its moves
            // must never reach the stock.
            if super::manufacture_toolpath::is_probing(op) {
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

    fn op(&self, id: &str) -> Option<&ProgramOp> {
        self.ops.iter().find(|o| o.id == id)
    }
}

/// A program's section: its first line, and the operation it is of (`None` when it isn't known).
type Section = (usize, Option<String>);

/// The operation of each section of a program, by its comment: `posted` in the order they were
/// posted, so two of one name are told apart by which comes first (as
/// [`NcTime::name_operations`](solidcraft_doc::manufacture::model::NcTime) does).
fn section_operations<'a>(sections: impl Iterator<Item = (usize, &'a str)>, posted: &[(&str, String)]) -> Vec<Section> {
    let mut next = 0;
    sections
        .map(|(line, name)| {
            let at = (next..posted.len()).chain(0..next.min(posted.len())).find(|i| posted.get(*i).is_some_and(|(_, c)| c == name));
            next = at.map_or(next, |i| i + 1);
            (line, at.and_then(|i| posted.get(i)).map(|(id, _)| (*id).to_string()))
        })
        .collect()
}

/// The one stretch of the programs that is `operation` in the setup's own work offset, or why it
/// can't be played from them.
fn operation_run<'a>(read: &'a [(Vec<Section>, ProgramMoves)], operation: &str, setup: &Setup) -> Result<(usize, &'a ProgramRun), String> {
    let mut found = None;
    for (program, (sections, moves)) in read.iter().enumerate() {
        for (k, (from, id)) in sections.iter().enumerate() {
            if id.as_deref() != Some(operation) {
                continue;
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
            moves: matched(&own.moves, &run.moves),
            toolpath: Toolpath {
                operation: own.operation.clone(),
                tool: own.tool.clone(),
                spindle_rpm: own.spindle_rpm,
                coolant: own.coolant,
                work_plane: None,
                moves: run.moves.clone(),
                findings: Vec::new(),
                control_profile: None,
            },
        }
    }
}

/// For each move of a toolpath, the program's move that ends where it does, going forward only. A
/// move with none (left out as too short, or a cycle the control runs in strokes) is where the one
/// before it was.
fn matched(own: &[Move], program: &[Move]) -> Vec<usize> {
    let same = |a: Vec3, b: Vec3| a.iter().zip(b).all(|(a, b)| (a - b).abs() <= SAME_PLACE);
    let mut at = 0;
    own.iter()
        .map(|m| {
            if let Some(k) = program.iter().skip(at).take(LOOK_AHEAD).position(|p| same(p.to, m.to)) {
                at += k;
            }
            at
        })
        .collect()
}
