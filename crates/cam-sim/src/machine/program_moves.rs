//! The posted program as moves the stock cut can run (plan "Simulate plays the posted program",
//! piece 1): what [`NcReadBack`] says the machine does, turned back into the moves of a toolpath,
//! each with the program line it comes from. Cutting these instead of the toolpath shows what the
//! program does: drilling cycles peck by peck, rapids the way the control runs them, and every
//! position as it was rounded in the program.
//!
//! Blocks in a work offset with no rotary turned are followed (a vertical, or a five-axis at B0
//! C0): the words are then the tool's tip in the setup's own coordinates, which are those of a
//! three-axis toolpath. So are blocks under `G254` with the table at rest ([`program_moves_on`],
//! which knows the machine): the origin has turned with the table and the words stay square to the
//! machine, so they are the tip in a work plane through the setup's zero ([`ProgramRun::plane`]).
//! Under `G234` the words are the tip in the setup's own coordinates, and each move's tool axis is
//! the machine's Z with the table turned back. A block that cuts with a rotary turned and neither
//! on is not followed yet.
//!
//! The moves come in stretches ([`ProgramRun`]). Where the tool's place stops being known (a `G53`
//! or `G28` move, engraved text, a block the reader could not read) a stretch ends, and nothing is
//! drawn or cut across the break: the machine made moves there that are not known. A tool change,
//! another length or work offset, and an operation's comment end one too. A probing cycle ends
//! where it started, so it is listed and the stretch goes on.
//! Every line that cuts or feeds and is not in a stretch is in [`ProgramMoves::not_followed`], with
//! why, never left out quietly. Going to and coming from a machine position (`G53 Z0`, `G28`) is
//! not listed: the machine's travel check reads those.

use std::collections::BTreeMap;

use solidcraft_cam_model::{Machine, Move, MoveKind, MoveRole, NcFinding, NcMode, NcMotion, NcMotionKind, NcReadBack, RapidMode, Vec3, WorkOffset};
use solidcraft_math::Vec3Geom;

use super::replay::{Axes, NotChecked, axes};

/// Moves run one after the other with one tool, in one work offset.
#[derive(Clone, Debug, PartialEq)]
pub struct ProgramRun {
    /// The operation they belong to, by its place among [`NcReadBack::sections`] (two operations of
    /// one name are two); `None` before the first operation's comment.
    pub section: Option<usize>,
    /// The tool in the spindle, by its number.
    pub tool: u32,
    pub offset: WorkOffset,
    /// The length offset in force.
    pub h: u32,
    /// The work plane the moves are written in, as a toolpath has one (its origin, X and Z in the
    /// setup's coordinates); `None` for the setup's own.
    pub plane: Option<(Vec3, Vec3, Vec3)>,
    /// The tip in the setup's coordinates, or in `plane` (mm). The first is where the stretch
    /// starts: how the tool got there is not known.
    pub moves: Vec<Move>,
    /// The program line each move comes from, one for one with `moves`.
    pub lines: Vec<usize>,
}

/// A program as moves.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ProgramMoves {
    pub runs: Vec<ProgramRun>,
    /// The lines not followed, with why, merged where one reason runs on.
    pub not_followed: Vec<NotChecked>,
    /// Lines that are followed, with something to know about them (units not stated, a check the
    /// control makes at the machine, a turn by a probed angle read as none).
    pub remarks: Vec<NotChecked>,
}

/// What a stretch holds the same from its first move to its last.
type Held = (Option<usize>, u32, WorkOffset, u32, Option<Plane>);

/// The tool's axis with nothing turned.
const UP: Vec3 = [0.0, 0.0, 1.0];

/// The X and Z of a work plane through the setup's zero.
type Plane = (Vec3, Vec3);

/// The moves `program` makes, with its rapids run as `rapid` says; nothing cut with the table
/// turned is followed ([`program_moves_on`]).
#[must_use]
pub fn program_moves(program: &NcReadBack, rapid: RapidMode) -> ProgramMoves {
    moves_of(program, rapid, None)
}

/// The moves `program` makes on `machine`, those under `G254` in the plane the table is turned to,
/// those under `G234` each with its own tool axis.
#[must_use]
pub fn program_moves_on(program: &NcReadBack, machine: &Machine) -> ProgramMoves {
    // (A machine whose axes can't be worked with is one whose turned table isn't followed.)
    moves_of(program, machine.rapid, axes(machine).ok().as_ref())
}

fn moves_of(program: &NcReadBack, rapid: RapidMode, table: Option<&Axes>) -> ProgramMoves {
    let mut out = ProgramMoves::default();
    // The stretch being added to is the last of `out.runs` while this is set.
    let mut open: Option<Held> = None;
    // Lines the reader could not read: what the machine did there is not known.
    let mut unread: Vec<usize> = Vec::new();
    // What the reader says about each line it did read, until the line's moves are looked at.
    let mut said: BTreeMap<usize, Vec<String>> = BTreeMap::new();
    for f in &program.findings {
        match f {
            NcFinding::Unread { line, text, why } => {
                unread.push(*line);
                out.not_followed.push(NotChecked { from: *line, to: *line, why: format!("could not be read ({text}): {why}") });
            }
            NcFinding::NotFollowed { line, what } => said.entry(*line).or_default().push(what.clone()),
        }
    }
    unread.sort_unstable();
    let mut unread = unread.into_iter().peekable();
    let mut sections = program.sections.iter().map(|s| s.line).enumerate().peekable();
    let mut now = Now::default();
    // A line only read in part: the stretch ends after it too.
    let mut half_read: Option<usize> = None;
    // The last line in the list of those not followed.
    let mut listed = 0;
    for m in &program.motions {
        // (Line by line with the motions, which come in the program's order.)
        if half_read.is_some_and(|line| line < m.line) {
            open = None;
            half_read = None;
        }
        while let Some(line) = unread.next_if(|u| *u <= m.line) {
            open = None;
            if line == m.line {
                (half_read, listed) = (Some(line), line);
            }
        }
        while let Some((k, _)) = sections.next_if(|(_, line)| *line <= m.line) {
            now.section = Some(k);
        }
        now.rotaries(m);
        let did = step(&now, m, open.as_ref(), table);
        (now.words, now.turn) = (m.target.xyz(), [m.target.b, m.target.c]);
        match did {
            Step::Stays => {}
            Step::Breaks => open = None,
            Step::Skipped { why, stays } => {
                if !stays {
                    open = None;
                }
                // In the reader's own words where it has said something of the line.
                match said.remove(&m.line) {
                    Some(own) => own.into_iter().for_each(|why| not_followed(&mut out.not_followed, m.line, why)),
                    None if listed == m.line => {}
                    None => not_followed(&mut out.not_followed, m.line, why),
                }
                listed = m.line;
            }
            Step::Moves(held, to, kind, axis) => {
                let held = *held;
                if open.as_ref() != Some(&held) {
                    let (section, tool, offset, h, plane) = held;
                    // The next operation with the same tool goes on from where the last one ended.
                    let on = open.filter(|o| (o.1, o.2, o.3, o.4) == (tool, offset, h, plane)).and_then(|_| run_end(&out.runs));
                    if on.is_none() && !matches!(kind, MoveKind::Rapid) {
                        not_followed(&mut out.not_followed, m.line, "a cut that starts at a place that is not known: only its end is".into());
                    }
                    out.runs.push(ProgramRun {
                        section,
                        tool,
                        offset,
                        h,
                        plane: plane.map(|(x, z)| ([0.0; 3], x, z)),
                        moves: Vec::new(),
                        lines: Vec::new(),
                    });
                    if let (Some(at), Some(run)) = (on, out.runs.last_mut()) {
                        run.put(MoveKind::Rapid, at, axis, 0.0, m.line);
                    }
                }
                // (Under G234 every axis arrives together.)
                let rapid = if matches!(m.mode, NcMode::Tcpc { .. }) { RapidMode::Linear } else { rapid };
                open = Some(held);
                if let Some(run) = out.runs.last_mut() {
                    if let Some(end) = run.end_on_circle(&kind, to, program.resolution) {
                        run.add(m, end, kind, axis, rapid);
                        run.add(m, to, MoveKind::Linear, axis, rapid);
                    } else {
                        run.add(m, to, kind, axis, rapid);
                    }
                }
            }
        }
    }
    out.remarks = said.into_iter().flat_map(|(line, all)| all.into_iter().map(move |why| NotChecked { from: line, to: line, why })).collect();
    out.not_followed.sort_by_key(|n| n.from);
    out
}

/// What holds where the program is being read.
#[derive(Default)]
struct Now {
    section: Option<usize>,
    /// B and C: last moved in machine coordinates (`G53`), so where they are in the work offset's
    /// is not known.
    in_machine: [bool; 2],
    /// X Y Z as the block before had them.
    words: Option<Vec3>,
    /// B and C as the block before left them.
    turn: [Option<f64>; 2],
}

impl Now {
    /// A rotary written in the work offset's coordinates, or sent home, is known again.
    fn rotaries(&mut self, m: &NcMotion) {
        let home = matches!(m.kind, NcMotionKind::Home { .. });
        for (lost, at) in self.in_machine.iter_mut().zip([m.target.b, m.target.c]) {
            if at.is_some() {
                *lost = matches!(m.mode, NcMode::Machine) && !home;
            }
        }
    }
}

/// What one motion does to the stretch.
enum Step {
    /// The tool stays where it is.
    Stays,
    /// It goes where these coordinates don't say; nothing was cut.
    Breaks,
    /// A line that should be played and can't be. `stays` when the tool is back where it was after
    /// it, so the stretch goes on.
    Skipped { why: String, stays: bool },
    /// (To where, how, and the tool's axis there.)
    Moves(Box<Held>, Vec3, MoveKind, Vec3),
}

impl Step {
    fn skipped(why: impl Into<String>) -> Step {
        Step::Skipped { why: why.into(), stays: false }
    }
}

fn step(now: &Now, m: &NcMotion, open: Option<&Held>, table: Option<&Axes>) -> Step {
    let kind = match &m.kind {
        NcMotionKind::Rapid => MoveKind::Rapid,
        NcMotionKind::Linear => MoveKind::Linear,
        NcMotionKind::Arc { center, normal, ccw } => MoveKind::Arc { center: *center, normal: *normal, ccw: *ccw },
        NcMotionKind::Dwell { .. } | NcMotionKind::Stop { .. } | NcMotionKind::SpindleStop => return Step::Stays,
        NcMotionKind::Home { .. } | NcMotionKind::ToolChange { .. } | NcMotionKind::ProgramEnd => return Step::Breaks,
        NcMotionKind::Engrave { .. } => return Step::skipped("engraved text: the control draws the letters itself"),
        NcMotionKind::Probe { program } => {
            return Step::Skipped { why: format!("a probing cycle (P{program}): the probe finds its own way"), stays: true };
        }
    };
    let offset = match m.mode {
        NcMode::Work { offset } | NcMode::Dwo { offset } | NcMode::Tcpc { offset } => offset,
        NcMode::Machine => return Step::Breaks,
    };
    if now.in_machine != [false; 2] || m.unknown.iter().any(|a| matches!(a, 'B' | 'C')) {
        return Step::skipped("how a rotary is turned is not known: it last moved in machine coordinates (G53) or on a line that was not read");
    }
    let feeds = !matches!(kind, MoveKind::Rapid);
    let turned = [m.target.b, m.target.c].into_iter().flatten().any(|a| a.abs() > 1e-9);
    let turns = now.turn != [m.target.b, m.target.c];
    let mut axis = UP;
    let plane = match m.mode {
        NcMode::Tcpc { .. } if turns && matches!(kind, MoveKind::Arc { .. }) => {
            return Step::skipped("an arc with the table turning (G234): not played from the program yet");
        }
        NcMode::Tcpc { .. } if turned => match table.and_then(|t| turned_to(t, m)) {
            Some((_, z)) => {
                axis = z;
                None
            }
            None => return Step::skipped("the table is turned (G234), and how this machine's turns is not known"),
        },
        NcMode::Tcpc { .. } => None,
        _ if feeds && turns => return Step::skipped("the table turns as it cuts: not played from the program yet"),
        _ if !turned => None,
        NcMode::Dwo { .. } => match table.and_then(|t| turned_to(t, m)) {
            Some(plane) => Some(plane),
            None => return Step::skipped("the table is turned (G254), and how this machine's turns is not known"),
        },
        // The table going round to where it is wanted, before G254: X Y Z stay where they were.
        _ if !feeds && now.words == m.target.xyz() => return Step::Breaks,
        _ => return Step::skipped("a rotary is turned with no G254: not played from the program yet"),
    };
    let known = m.unknown.iter().all(|a| !matches!(a, 'X' | 'Y' | 'Z'));
    match (m.target.xyz().filter(|_| known), m.tool, m.h) {
        (Some(to), Some(tool), Some(h)) if to.iter().all(|v| v.is_finite()) => {
            // An arc needs where it starts.
            if matches!(kind, MoveKind::Arc { .. }) && open.is_none() {
                return Step::skipped("an arc from a place that is not known");
            }
            Step::Moves(Box::new((now.section, tool, offset, h, plane)), to, kind, axis)
        }
        // A rapid on the way there (X and Y with Z still home, before the tool's length is on).
        _ if !feeds => Step::Breaks,
        (None, ..) => Step::skipped("where the tool is is not known here"),
        (_, None, _) => Step::skipped("no tool is in the spindle yet"),
        _ => Step::skipped("no tool length is on (G43), so how low the tool is is not known"),
    }
}

/// The machine's X and Z in the part, with the table turned as `m` leaves it: the way the part has
/// turned under them, back. `None` for a rotary the machine doesn't have, or one not said.
fn turned_to(table: &Axes, m: &NcMotion) -> Option<Plane> {
    let has = |l: char| table.rotary.iter().any(|(_, a, ..)| *a == l);
    if (m.target.b.is_some_and(|b| b != 0.0) && !has('B')) || (m.target.c.is_some_and(|c| c != 0.0) && !has('C')) {
        return None;
    }
    let angles: Vec<f64> = table.rotary.iter().map(|(_, l, ..)| if *l == 'B' { m.target.b } else { m.target.c }).collect::<Option<_>>()?;
    Some((table.way_in_part([1.0, 0.0, 0.0], &angles), table.way_in_part([0.0, 0.0, 1.0], &angles)))
}

/// Where the last of `runs` ends.
fn run_end(runs: &[ProgramRun]) -> Option<Vec3> {
    runs.last()?.moves.last().map(|m| m.to)
}

/// Adds `line` to `list`, on to the entry before when it is the next line with the same `why`.
fn not_followed(list: &mut Vec<NotChecked>, line: usize, why: String) {
    if let Some(last) = list.last_mut()
        && last.why == why
        && (last.from..=last.to + 1).contains(&line)
    {
        last.to = last.to.max(line);
        return;
    }
    list.push(NotChecked { from: line, to: line, why });
}

impl ProgramRun {
    fn put(&mut self, kind: MoveKind, to: Vec3, axis: Vec3, feed: f64, line: usize) {
        self.moves.push(Move { kind, to, axis, feed, role: MoveRole::Auto });
        self.lines.push(line);
    }

    /// `kind` to `to` at the end; a rapid as the control runs it, with a move to where each axis
    /// arrives first when every axis runs at its own rate.
    fn add(&mut self, m: &NcMotion, to: Vec3, kind: MoveKind, axis: Vec3, rapid: RapidMode) {
        let feed = if matches!(kind, MoveKind::Rapid) { 0.0 } else { m.feed };
        if let (Some(from), MoveKind::Rapid, RapidMode::PerAxis) = (self.moves.last().map(|m| m.to), &kind, rapid) {
            // Every axis at the same rapid rate: after a way `d` each has gone `min(d, its whole way)`.
            let mut ways: Vec<f64> = (0..3).map(|i| (to[i] - from[i]).abs()).filter(|w| *w > 1e-9).collect();
            ways.sort_by(f64::total_cmp);
            ways.dedup_by(|a, b| (*a - *b).abs() <= 1e-9);
            ways.pop();
            for d in ways {
                let at = std::array::from_fn(|i| from[i] + (to[i] - from[i]).signum() * d.min((to[i] - from[i]).abs()));
                self.put(MoveKind::Rapid, at, axis, 0.0, m.line);
            }
        }
        self.put(kind, to, axis, feed, m.line);
    }

    /// Where an arc to `to` ends on the circle it starts on, when `to` is off that circle by more
    /// than the stock cut takes ([`crate::motion`]) and no more than the program's own rounding:
    /// start, end and centre are each written to the last place, which on a small arc leaves the
    /// two radii up to two `step`s apart (as in [`super::replay`]). The control runs such an arc.
    fn end_on_circle(&self, kind: &MoveKind, to: Vec3, step: f64) -> Option<Vec3> {
        let MoveKind::Arc { center, normal, .. } = kind else { return None };
        let [from, to, center, normal] = [self.moves.last()?.to, to, *center, *normal].map(|p| solidcraft_math::Vec3::new(p[0], p[1], p[2]));
        let normal = normal.normalized()?;
        let out = |p: solidcraft_math::Vec3| (p - center) - normal * (p - center).dot(normal);
        let (radius, end) = (out(from).len(), out(to));
        let off = (end.len() - radius).abs();
        let cut_takes = 1e-3 * radius.max(1.0);
        let end = to - end + end * (radius / end.len());
        (off > cut_takes && off <= cut_takes + 2.0 * step).then_some([end.x, end.y, end.z])
    }
}

#[cfg(test)]
mod tests {
    use solidcraft_cam_model::{NcAxes, NcSection};

    use super::*;

    const G54: WorkOffset = WorkOffset::Standard { number: 54 };

    fn at(line: usize, kind: NcMotionKind, x: Option<f64>, y: Option<f64>, z: Option<f64>) -> NcMotion {
        NcMotion {
            line,
            section: None,
            kind,
            target: NcAxes { x, y, z, b: None, c: None },
            mode: NcMode::Work { offset: G54 },
            h: Some(1),
            feed: 500.0,
            spindle: 8000.0,
            spindle_on: true,
            tool: Some(1),
            unknown: Vec::new(),
        }
    }

    fn to(line: usize, kind: NcMotionKind, [x, y, z]: Vec3) -> NcMotion {
        at(line, kind, Some(x), Some(y), Some(z))
    }

    fn read(motions: Vec<NcMotion>) -> NcReadBack {
        let sections = vec![NcSection { line: 2, name: "FACE".into() }, NcSection { line: 20, name: "FACE".into() }];
        NcReadBack { motions, sections, ..NcReadBack::default() }
    }

    fn ends(r: &ProgramRun) -> Vec<Vec3> {
        r.moves.iter().map(|m| m.to).collect()
    }

    #[test]
    fn a_rapid_doglegs_and_every_move_has_its_line() {
        use NcMotionKind::{Linear, Rapid};
        let p = read(vec![to(5, Rapid, [0.0, 0.0, 25.0]), to(6, Rapid, [30.0, -10.0, 25.0]), to(7, Linear, [30.0, -10.0, -1.0])]);
        let m = program_moves(&p, RapidMode::PerAxis);
        assert!(m.not_followed.is_empty() && m.runs.len() == 1, "{m:?}");
        assert_eq!(ends(&m.runs[0]), [[0.0, 0.0, 25.0], [10.0, -10.0, 25.0], [30.0, -10.0, 25.0], [30.0, -10.0, -1.0]]);
        assert_eq!(m.runs[0].lines, [5, 6, 6, 7]);
        assert_eq!((m.runs[0].section, m.runs[0].tool, m.runs[0].offset), (Some(0), 1, G54));
        assert_eq!(m.runs[0].moves[3].feed, 500.0);
        assert_eq!(ends(&program_moves(&p, RapidMode::Linear).runs[0]).len(), 3);
    }

    #[test]
    fn a_small_arc_rounded_off_its_circle_is_run_on_it_and_stepped_to_its_end() {
        // A quarter turn of radius 1/16 in whose end was rounded .0001 in out.
        let (radius, step) = (0.0625 * 25.4, 0.0001 * 25.4);
        let arc = |out: f64| {
            let kind = NcMotionKind::Arc { center: [0.0; 3], normal: [0.0, 0.0, 1.0], ccw: true };
            let mut p = read(vec![to(5, NcMotionKind::Rapid, [radius, 0.0, 0.5]), to(6, kind, [0.0, radius + out, 0.25])]);
            p.resolution = step;
            program_moves(&p, RapidMode::PerAxis).runs.remove(0)
        };
        let run = arc(step);
        assert_eq!(run.lines, [5, 6, 6]);
        assert!(matches!(run.moves[1].kind, MoveKind::Arc { .. }) && matches!(run.moves[2].kind, MoveKind::Linear), "{run:?}");
        let on = run.moves[1].to;
        assert!(on[0].abs() < 1e-12 && (on[1] - radius).abs() < 1e-12 && on[2] == 0.25, "{on:?}");
        assert_eq!(run.moves[2].to, [0.0, radius + step, 0.25]);
        // As good as on it, and further off than rounding makes it (the cut then says so): as written.
        for out in [0.0005, 4.0 * step] {
            assert_eq!(arc(out).moves.len(), 2);
        }
    }

    #[test]
    fn nothing_is_drawn_across_a_place_that_is_not_known() {
        use NcMotionKind::{Linear, Rapid};
        let mut home = at(10, Rapid, Some(5.0), Some(0.0), None);
        home.mode = NcMode::Machine;
        let mut probe = to(14, NcMotionKind::Probe { program: 9811 }, [0.0; 3]);
        probe.unknown = vec!['Z'];
        // The protected move after a cycle goes on from where the cycle started.
        let touched = to(15, Linear, [50.0, 9.0, 5.0]);
        let mut after = to(16, Linear, [2.0, 0.0, 1.0]);
        after.unknown = vec!['Z'];
        let p = read(vec![
            to(8, Rapid, [0.0, 0.0, 5.0]),
            to(9, Linear, [5.0, 0.0, 0.0]),
            home,
            at(11, Rapid, Some(50.0), Some(0.0), None),
            to(12, Rapid, [50.0, 0.0, 5.0]),
            probe,
            touched,
            after,
            to(17, Linear, [3.0, 0.0, 1.0]),
        ]);
        let m = program_moves(&p, RapidMode::PerAxis);
        assert_eq!(
            m.runs.iter().map(ends).collect::<Vec<_>>(),
            [vec![[0.0, 0.0, 5.0], [5.0, 0.0, 0.0]], vec![[50.0, 0.0, 5.0], [50.0, 9.0, 5.0]], vec![[3.0, 0.0, 1.0]]]
        );
        // Going home and coming back is no line left out; the probe, the cut after it with Z not
        // known, and the cut that starts nowhere are.
        assert_eq!(m.not_followed.iter().map(|n| (n.from, n.to)).collect::<Vec<_>>(), [(14, 14), (16, 16), (17, 17)], "{m:?}");
    }

    #[test]
    fn the_next_operation_goes_on_from_the_last_and_another_tool_does_not() {
        use NcMotionKind::{Linear, Rapid};
        let mut other = to(30, Rapid, [9.0, 0.0, 5.0]);
        (other.tool, other.h) = (Some(2), Some(2));
        let p = read(vec![to(8, Rapid, [0.0, 0.0, 5.0]), to(9, Linear, [5.0, 0.0, 0.0]), to(21, Rapid, [5.0, 0.0, 5.0]), other]);
        let m = program_moves(&p, RapidMode::PerAxis);
        assert_eq!(m.runs.iter().map(|r| (r.section, r.tool)).collect::<Vec<_>>(), [(Some(0), 1), (Some(1), 1), (Some(1), 2)]);
        assert_eq!(ends(&m.runs[1]), [[5.0, 0.0, 0.0], [5.0, 0.0, 5.0]]);
        assert_eq!(ends(&m.runs[2]), [[9.0, 0.0, 5.0]]);
        assert!(m.not_followed.is_empty(), "{m:?}");
    }

    #[test]
    fn a_line_not_read_and_a_turned_table_are_said() {
        use NcMotionKind::{Linear, Rapid};
        let mut turned = to(12, Linear, [1.0, 0.0, 0.0]);
        (turned.mode, turned.target.b) = (NcMode::Dwo { offset: G54 }, Some(0.5));
        let mut tipped = to(13, Linear, [2.0, 0.0, 0.0]);
        tipped.target.b = Some(0.5);
        let mut p = read(vec![to(8, Rapid, [0.0, 0.0, 5.0]), to(10, Rapid, [5.0, 0.0, 5.0]), turned, tipped]);
        p.findings = vec![NcFinding::Unread { line: 9, text: "G187 P9".into(), why: "no such code".into() }];
        let m = program_moves(&p, RapidMode::PerAxis);
        assert_eq!(m.runs.iter().map(ends).collect::<Vec<_>>(), [vec![[0.0, 0.0, 5.0]], vec![[5.0, 0.0, 5.0]]]);
        assert_eq!(m.not_followed.iter().map(|n| n.from).collect::<Vec<_>>(), [9, 12, 13], "{m:?}");
        assert!(m.not_followed[0].why.contains("G187 P9"));
        // A line read in part (its move, then a code that is not known) ends the stretch after it.
        p.findings = vec![NcFinding::Unread { line: 8, text: "G00 X0. M77".into(), why: "no such code".into() }];
        let m = program_moves(&p, RapidMode::PerAxis);
        assert_eq!(m.runs.iter().map(ends).collect::<Vec<_>>(), [vec![[0.0, 0.0, 5.0]], vec![[5.0, 0.0, 5.0]]]);
    }

    #[test]
    fn a_rotary_moved_in_machine_coordinates_is_not_taken_as_not_turned() {
        use NcMotionKind::{Linear, Rapid};
        let tilt = |line: usize, b: f64| {
            let mut m = at(line, Rapid, None, None, None);
            (m.mode, m.target.b) = (NcMode::Machine, Some(b));
            m
        };
        let mut home = at(12, NcMotionKind::Home { axes: vec!['B'] }, None, None, None);
        (home.mode, home.target.b) = (NcMode::Machine, Some(0.0));
        let mut written = to(16, Rapid, [4.0, 0.0, 5.0]);
        written.target.b = Some(0.0);
        let p = read(vec![
            to(8, Rapid, [0.0, 0.0, 5.0]),
            tilt(9, 0.5),
            to(10, Rapid, [1.0, 0.0, 5.0]),
            to(11, Linear, [1.0, 0.0, 0.0]),
            home,
            to(13, Rapid, [2.0, 0.0, 5.0]),
            tilt(14, 0.0),
            to(15, Linear, [3.0, 0.0, 5.0]),
            written,
        ]);
        let m = program_moves(&p, RapidMode::PerAxis);
        assert_eq!(m.runs.iter().map(ends).collect::<Vec<_>>(), [vec![[0.0, 0.0, 5.0]], vec![[2.0, 0.0, 5.0]], vec![[4.0, 0.0, 5.0]]]);
        assert_eq!(m.not_followed.iter().map(|n| (n.from, n.to)).collect::<Vec<_>>(), [(10, 11), (15, 15)], "{m:?}");
        assert!(m.not_followed[0].why.contains("G53"), "{m:?}");
    }

    #[test]
    fn a_line_followed_with_a_remark_is_not_listed_as_left_out() {
        use NcMotionKind::{Linear, Rapid};
        let mut lost = to(9, Linear, [1.0, 0.0, 0.0]);
        lost.unknown = vec!['X', 'Y'];
        let mut p = read(vec![to(8, Rapid, [0.0, 0.0, 5.0]), lost]);
        let says = |line: usize, what: &str| NcFinding::NotFollowed { line, what: what.into() };
        p.findings = vec![says(7, "a check"), says(8, "units not stated"), says(9, "off the line")];
        let m = program_moves(&p, RapidMode::PerAxis);
        let list = |l: &[NotChecked]| l.iter().map(|n| (n.from, n.why.clone())).collect::<Vec<_>>();
        assert_eq!(list(&m.remarks), [(7, "a check".to_string()), (8, "units not stated".to_string())]);
        assert_eq!(list(&m.not_followed), [(9, "off the line".to_string())]);
    }
}
