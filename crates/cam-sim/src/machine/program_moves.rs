//! The posted program as moves the stock cut can run (plan "Simulate plays the posted program",
//! piece 1): what [`NcReadBack`] says the machine does, turned back into the moves of a toolpath,
//! each with the program line it comes from. Cutting these instead of the toolpath shows what the
//! program does: drilling cycles peck by peck, rapids the way the control runs them, and every
//! position as it was rounded in the program.
//!
//! Only blocks in a work offset are followed, with no rotary turned (a vertical, or a five-axis at
//! B0 C0): the words are then the tool's tip in the setup's own coordinates, which are those of a
//! three-axis toolpath. A block under `G254`/`G234`, or with a rotary turned, is not followed yet.
//!
//! The moves come in stretches ([`ProgramRun`]). Where the tool's place stops being known (a `G53`
//! or `G28` move, engraved text, a probing cycle, a block the reader could not read) a stretch
//! ends, and nothing is drawn or cut across the break: the machine made moves there that are not
//! known. A tool change, another length or work offset, and an operation's comment end one too.
//! Every line that cuts or feeds and is not in a stretch is in [`ProgramMoves::not_followed`], with
//! why, never left out quietly. Going to and coming from a machine position (`G53 Z0`, `G28`) is
//! not listed: the machine's travel check reads those.

use solidcraft_cam_model::{Move, MoveKind, MoveRole, NcFinding, NcMode, NcMotion, NcMotionKind, NcReadBack, RapidMode, Vec3, WorkOffset};

use super::replay::NotChecked;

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
    /// The tip in the setup's coordinates (mm). The first is where the stretch starts: how the tool
    /// got there is not known.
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
}

/// What a stretch holds the same from its first move to its last.
type Held = (Option<usize>, u32, WorkOffset, u32);

/// The moves `program` makes, with its rapids run as `rapid` says.
#[must_use]
pub fn program_moves(program: &NcReadBack, rapid: RapidMode) -> ProgramMoves {
    let mut out = ProgramMoves::default();
    // The stretch being added to is the last of `out.runs` while this is set.
    let mut open: Option<Held> = None;
    // Lines the reader could not read: what the machine did there is not known.
    let mut unread: Vec<usize> = Vec::new();
    for f in &program.findings {
        let why = match f {
            NcFinding::Unread { line, text, why } => {
                unread.push(*line);
                format!("could not be read ({text}): {why}")
            }
            NcFinding::NotFollowed { what, .. } => what.clone(),
        };
        out.not_followed.push(NotChecked { from: f.line(), to: f.line(), why });
    }
    unread.sort_unstable();
    let mut last_line = 0;
    for m in &program.motions {
        if unread.iter().any(|&u| u > last_line && u <= m.line) {
            open = None;
        }
        last_line = m.line;
        match step(program, m, open.as_ref()) {
            Step::Stays => {}
            Step::Breaks => open = None,
            Step::Skipped(why) => {
                open = None;
                // (The reader has often said it already, in words of its own.)
                if program.findings.iter().all(|f| f.line() != m.line) {
                    not_followed(&mut out.not_followed, m.line, why);
                }
            }
            Step::Moves(held, to, kind) => {
                if open.as_ref() != Some(&held) {
                    let (section, tool, offset, h) = held;
                    // The next operation with the same tool goes on from where the last one ended.
                    let on = open.filter(|o| (o.1, o.2, o.3) == (tool, offset, h)).and_then(|_| run_end(&out.runs));
                    if on.is_none() && !matches!(kind, MoveKind::Rapid) {
                        not_followed(&mut out.not_followed, m.line, "a cut that starts at a place that is not known: only its end is".into());
                    }
                    out.runs.push(ProgramRun { section, tool, offset, h, moves: Vec::new(), lines: Vec::new() });
                    if let (Some(at), Some(run)) = (on, out.runs.last_mut()) {
                        run.put(MoveKind::Rapid, at, 0.0, m.line);
                    }
                }
                open = Some(held);
                if let Some(run) = out.runs.last_mut() {
                    run.add(m, to, kind, rapid);
                }
            }
        }
    }
    out.not_followed.sort_by_key(|n| n.from);
    out
}

/// What one motion does to the stretch.
enum Step {
    /// The tool stays where it is.
    Stays,
    /// It goes where these coordinates don't say; nothing was cut.
    Breaks,
    /// A line that should be played and can't be.
    Skipped(String),
    Moves(Held, Vec3, MoveKind),
}

fn step(program: &NcReadBack, m: &NcMotion, open: Option<&Held>) -> Step {
    let kind = match &m.kind {
        NcMotionKind::Rapid => MoveKind::Rapid,
        NcMotionKind::Linear => MoveKind::Linear,
        NcMotionKind::Arc { center, normal, ccw } => MoveKind::Arc { center: *center, normal: *normal, ccw: *ccw },
        NcMotionKind::Dwell { .. } | NcMotionKind::Stop { .. } | NcMotionKind::SpindleStop => return Step::Stays,
        NcMotionKind::Home { .. } | NcMotionKind::ToolChange { .. } | NcMotionKind::ProgramEnd => return Step::Breaks,
        NcMotionKind::Engrave { .. } => return Step::Skipped("engraved text: the control draws the letters itself".into()),
        NcMotionKind::Probe { program } => return Step::Skipped(format!("a probing cycle (P{program}): the probe finds its own way")),
    };
    let offset = match m.mode {
        NcMode::Work { offset } => offset,
        NcMode::Machine => return Step::Breaks,
        NcMode::Dwo { .. } | NcMode::Tcpc { .. } => {
            return Step::Skipped("the table is turned (G254 or G234): not played from the program yet".into());
        }
    };
    if [m.target.b, m.target.c].into_iter().flatten().any(|a| a.abs() > 1e-9) {
        return Step::Skipped("a rotary is turned: not played from the program yet".into());
    }
    let feeds = !matches!(kind, MoveKind::Rapid);
    let known = m.unknown.iter().all(|a| !matches!(a, 'X' | 'Y' | 'Z'));
    match (m.target.xyz().filter(|_| known), m.tool, m.h) {
        (Some(to), Some(tool), Some(h)) if to.iter().all(|v| v.is_finite()) => {
            // An arc needs where it starts.
            if matches!(kind, MoveKind::Arc { .. }) && open.is_none() {
                return Step::Skipped("an arc from a place that is not known".into());
            }
            let section = program.sections.iter().rposition(|s| s.line <= m.line);
            Step::Moves((section, tool, offset, h), to, kind)
        }
        // A rapid on the way there (X and Y with Z still home, before the tool's length is on).
        _ if !feeds => Step::Breaks,
        (None, ..) => Step::Skipped("where the tool is is not known here".into()),
        (_, None, _) => Step::Skipped("no tool is in the spindle yet".into()),
        _ => Step::Skipped("no tool length is on (G43), so how low the tool is is not known".into()),
    }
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
    fn put(&mut self, kind: MoveKind, to: Vec3, feed: f64, line: usize) {
        self.moves.push(Move { kind, to, axis: [0.0, 0.0, 1.0], feed, role: MoveRole::Auto });
        self.lines.push(line);
    }

    /// `kind` to `to` at the end; a rapid as the control runs it, with a move to where each axis
    /// arrives first when every axis runs at its own rate.
    fn add(&mut self, m: &NcMotion, to: Vec3, kind: MoveKind, rapid: RapidMode) {
        let feed = if matches!(kind, MoveKind::Rapid) { 0.0 } else { m.feed };
        if let (Some(from), MoveKind::Rapid, RapidMode::PerAxis) = (self.moves.last().map(|m| m.to), &kind, rapid) {
            // Every axis at the same rapid rate: after a way `d` each has gone `min(d, its whole way)`.
            let mut ways: Vec<f64> = (0..3).map(|i| (to[i] - from[i]).abs()).filter(|w| *w > 1e-9).collect();
            ways.sort_by(f64::total_cmp);
            ways.dedup_by(|a, b| (*a - *b).abs() <= 1e-9);
            ways.pop();
            for d in ways {
                let at = std::array::from_fn(|i| from[i] + (to[i] - from[i]).signum() * d.min((to[i] - from[i]).abs()));
                self.put(MoveKind::Rapid, at, 0.0, m.line);
            }
        }
        self.put(kind, to, feed, m.line);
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
    fn nothing_is_drawn_across_a_place_that_is_not_known() {
        use NcMotionKind::{Linear, Rapid};
        let mut home = at(10, Rapid, Some(5.0), Some(0.0), None);
        home.mode = NcMode::Machine;
        let mut probe = to(14, NcMotionKind::Probe { program: 9811 }, [0.0; 3]);
        probe.unknown = vec!['Z'];
        let mut after = to(15, Linear, [2.0, 0.0, 1.0]);
        after.unknown = vec!['Z'];
        let p = read(vec![
            to(8, Rapid, [0.0, 0.0, 5.0]),
            to(9, Linear, [5.0, 0.0, 0.0]),
            home,
            at(11, Rapid, Some(50.0), Some(0.0), None),
            to(12, Rapid, [50.0, 0.0, 5.0]),
            probe,
            after,
            to(16, Linear, [3.0, 0.0, 1.0]),
        ]);
        let m = program_moves(&p, RapidMode::PerAxis);
        assert_eq!(
            m.runs.iter().map(ends).collect::<Vec<_>>(),
            [vec![[0.0, 0.0, 5.0], [5.0, 0.0, 0.0]], vec![[50.0, 0.0, 5.0]], vec![[3.0, 0.0, 1.0]]]
        );
        // Going home and coming back is no line left out; the probe, the cut after it with Z not
        // known, and the cut that starts nowhere are.
        assert_eq!(m.not_followed.iter().map(|n| (n.from, n.to)).collect::<Vec<_>>(), [(14, 14), (15, 15), (16, 16)], "{m:?}");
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
        turned.mode = NcMode::Dwo { offset: G54 };
        let mut tipped = to(13, Linear, [2.0, 0.0, 0.0]);
        tipped.target.b = Some(0.5);
        let mut p = read(vec![to(8, Rapid, [0.0, 0.0, 5.0]), to(10, Rapid, [5.0, 0.0, 5.0]), turned, tipped]);
        p.findings = vec![NcFinding::Unread { line: 9, text: "G187 P9".into(), why: "no such code".into() }];
        let m = program_moves(&p, RapidMode::PerAxis);
        assert_eq!(m.runs.iter().map(ends).collect::<Vec<_>>(), [vec![[0.0, 0.0, 5.0]], vec![[5.0, 0.0, 5.0]]]);
        assert_eq!(m.not_followed.iter().map(|n| n.from).collect::<Vec<_>>(), [9, 12, 13], "{m:?}");
        assert!(m.not_followed[0].why.contains("G187 P9"));
    }
}
