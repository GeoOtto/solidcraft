//! Step 2 of the machine simulation plan: the posted program replayed as the machine's joint
//! values, for [`super::check_path`] (travel and the machine's bodies) to check.
//!
//! The input is the program read back ([`NcReadBack`], `cam-post`'s reader). Each motion's words
//! become joint values (head axes, then table axes, as the [`Machine`] lists them; mm and radians)
//! the way the control computes them, per mode. `L` is the length of the tool under the active
//! H (gauge line to tip, from [`ReplayOptions::tool_lengths`]; 0 with no H), `Z` the spindle's
//! direction (+Z), `O` the work offset in machine coordinates, probed at B0 C0
//! ([`ReplayOptions::offsets`]), and `T(b, c)` the table's pose: the platter turned by C about
//! its line, then the trunnion by B about its line, each line as the machine model puts it at
//! zero (pivot and direction, right-handed about the direction; on the UMCs B about (0, -1, 0)
//! and C about (0, 0, -1), as George confirmed on the machines).
//! - `G53` (Machine): the named joints take the words; the others stay.
//! - Work (`G54`..): the gauge line at `O + w + L·Z`; the rotaries take their words.
//! - `G254` (Dwo): the origin turns with the table, `O' = T(b, c)·O`, and the words stay
//!   machine-aligned: `O' + w + L·Z` (Haas G254: the offset follows the rotaries; the coordinates
//!   are not rotated).
//! - `G234` (Tcpc): the words are the tip in the part, which turns with the table:
//!   `T(b, c)·(O + w) + L·Z`.
//!
//! Between two samples [`super::check_path`] runs the joints in a straight line. That is exact
//! for a straight move in Work or G53, and for a straight move in G254 or G234 that turns no
//! rotary. An arc, and a move that turns a rotary under G254/G234 (the tip straight in the part
//! while B and C run evenly, Haas G234), are cut into samples close enough that the straight
//! joint steps stay within [`ReplayOptions::chord_tol`] of the true path for a point up to
//! [`ReplayOptions::reach`] from the rotary axes.
//!
//! A rapid on a Haas runs each axis at its own rapid rate unless Setting 335 (Linear Rapid Mode)
//! is on, and it is off by default, so a rapid that moves several axes doglegs: every moving axis
//! runs at the rapid rate until the one with the shortest way to go arrives, then the rest go on.
//! Under [`solidcraft_cam_model::RapidMode::PerAxis`] (the machine's default) the replay puts a
//! sample at each axis's arrival, so the path is exactly straight from sample to sample, and marks
//! the samples [`JointSample::straight`]. The machine model gives one rapid rate for the linear
//! axes; no rotary rapid rate is known, so a rapid that turns a rotary while other axes move is
//! left as one step that [`super::check_path`] checks for every order the axes could run in.
//! Under `RapidMode::Linear` (Setting 335 on) a rapid runs straight. Under `G234` there is no rapid
//! (the post's are `G01` at the top feed), so those moves run as interpolated.
//!
//! The samples come in runs. A line that could not be checked, or a block the reader could not
//! read or follow, breaks the run: the first sample after it is marked
//! [`JointSample::starts_run`], and nothing is swept across the break, since the machine made
//! moves there that are not known.
//!
//! A joint the program has not placed (before the first move that sets it, after engraved text or
//! a G53 move in another coordinate) is not known: the samples start once every joint is, and
//! every line in between is listed in [`Replay::not_checked`] with why, never passed silently.

use solidcraft_cam_model::{AxisKind, Machine, NcAxes, NcFinding, NcMode, NcMotion, NcMotionKind, NcReadBack, Vec3, WorkOffset};

use super::scene::JointSample;

/// What the replay needs that the program does not say.
#[derive(Clone, Debug, PartialEq)]
pub struct ReplayOptions {
    /// Each work offset's origin in machine coordinates (mm), as probed at B0 C0.
    pub offsets: Vec<(WorkOffset, Vec3)>,
    /// Each length offset's tool length (mm, gauge line to tip): nominal from the tool record
    /// until measured lengths are read (plan call 3).
    pub tool_lengths: Vec<(u32, f64)>,
    /// How far a sampled path may stray from the true one (mm).
    pub chord_tol: f64,
    /// The farthest a point that matters is from the rotary axes (mm): the platter's edge and
    /// what stands on it.
    pub reach: f64,
    /// The most samples one move is cut into; a move that would need more is not checked.
    pub max_samples: usize,
}

impl Default for ReplayOptions {
    fn default() -> Self {
        ReplayOptions { offsets: Vec::new(), tool_lengths: Vec::new(), chord_tol: 0.01, reach: 400.0, max_samples: 10_000 }
    }
}

/// A stretch of the program not checked, and why.
#[derive(Clone, Debug, PartialEq)]
pub struct NotChecked {
    /// First and last program line (from 1).
    pub from: usize,
    pub to: usize,
    pub why: String,
}

/// Where a joint's value comes from at a sample.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JointFrom {
    /// A machine position whatever the offsets: a rotary, or a linear axis last set by `G53`, a
    /// `G28` home or a tool change (Z home).
    Machine,
    /// A linear axis last set by a word in this work offset: the offset plus the word (plus the
    /// tool length on Z).
    Offset(WorkOffset),
    /// A linear axis last set under `G254` or `G234` in this work offset, which turns with the
    /// table. The joint keeps it while held through later blocks (`G53 Z0.` after `G255`).
    Turned(WorkOffset),
}

/// The program as joint values.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Replay {
    /// In program order; the first is where every joint first is known.
    pub samples: Vec<JointSample>,
    /// For each sample, where each joint's value comes from (the same order as its joints).
    pub from: Vec<Vec<JointFrom>>,
    /// The lines not checked, merged where one reason runs on, with the reader's own findings
    /// (blocks it could not read or follow) among them.
    pub not_checked: Vec<NotChecked>,
}

impl Replay {
    /// Whether every line was checked: never true for a program with any stretch left out.
    pub fn complete(&self) -> bool {
        self.not_checked.is_empty()
    }
}

/// The machine's axes as the replay uses them.
pub(super) struct Axes {
    /// Whether a rapid runs each axis at its own rate (Haas Setting 335 off).
    pub(super) per_axis: bool,
    /// Linear axes (head, or a vertical's table): joint index, machine direction (a unit
    /// coordinate axis, with its sign).
    pub(super) linear: Vec<(usize, char, Vec3)>,
    /// Table rotary axes, base first: joint index, letter, pivot, unit direction.
    pub(super) rotary: Vec<(usize, char, Vec3, Vec3)>,
    pub(super) count: usize,
}

pub(super) fn axes(m: &Machine) -> Result<Axes, String> {
    let all: Vec<&solidcraft_cam_model::Axis> = m.head_axes.iter().chain(m.table_axes.iter()).collect();
    let heads = m.head_axes.len();
    let rotary_table = m.table_axes.iter().any(|a| a.kind == AxisKind::Rotary);
    let mut linear = Vec::new();
    let mut rotary = Vec::new();
    for (i, a) in all.iter().enumerate() {
        match (a.kind, i < heads) {
            // A linear table axis (a vertical's X and Y) is replayed like a head one: its joint is
            // still the machine coordinate of the tool over the table, and only MachineChain
            // places the table the other way. Not under a rotary table yet: there the rotaries'
            // pivots would move with it.
            (AxisKind::Linear, head) if head || !rotary_table => {
                let d = a.direction;
                let ones = d.iter().filter(|v| (v.abs() - 1.0).abs() < 1e-12).count();
                let zeros = d.iter().filter(|v| v.abs() < 1e-12).count();
                if ones != 1 || zeros != 2 {
                    return Err(format!("{}: linear axis {} is not along a machine axis", m.name, a.address));
                }
                linear.push((i, a.address, d));
            }
            (AxisKind::Rotary, false) => {
                let n = norm(a.direction);
                if !(n > 1e-12 && n.is_finite() && a.pivot.iter().all(|v| v.is_finite())) {
                    return Err(format!("{}: table axis {} has no direction", m.name, a.address));
                }
                rotary.push((i, a.address, a.pivot, scale(a.direction, 1.0 / n)));
            }
            (AxisKind::Linear, _) => {
                return Err(format!("{}: a linear table axis ({}) under a rotary table is not replayed yet", m.name, a.address));
            }
            (AxisKind::Rotary, true) => return Err(format!("{}: a rotary head axis ({}) is not replayed yet", m.name, a.address)),
        }
    }
    let mut seen = std::collections::BTreeSet::new();
    for (_, l, _) in &linear {
        if !matches!(l, 'X' | 'Y' | 'Z') || !seen.insert(*l) {
            return Err(format!("{}: linear axes must be X, Y and Z once each", m.name));
        }
    }
    for (_, l, ..) in &rotary {
        if !matches!(l, 'B' | 'C') || !seen.insert(*l) {
            return Err(format!("{}: table axes must be B and C once each", m.name));
        }
    }
    Ok(Axes { per_axis: m.rapid == solidcraft_cam_model::RapidMode::PerAxis, linear, rotary, count: all.len() })
}

fn norm(v: Vec3) -> f64 {
    (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt()
}
fn scale(v: Vec3, s: f64) -> Vec3 {
    [v[0] * s, v[1] * s, v[2] * s]
}
fn add(a: Vec3, b: Vec3) -> Vec3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
fn sub(a: Vec3, b: Vec3) -> Vec3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn dot(a: Vec3, b: Vec3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn cross(a: Vec3, b: Vec3) -> Vec3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

/// `p` turned by `angle` about the line through `pivot` along unit `k` (right-handed).
fn turn(p: Vec3, pivot: Vec3, k: Vec3, angle: f64) -> Vec3 {
    let v = sub(p, pivot);
    let (s, c) = angle.sin_cos();
    let r = add(add(scale(v, c), scale(cross(k, v), s)), scale(k, dot(k, v) * (1.0 - c)));
    add(r, pivot)
}

impl Axes {
    /// `p` on the platter, carried by the table at the rotary joints `angles` (table axes order):
    /// the axis farthest from the base first.
    pub(super) fn table(&self, p: Vec3, angles: &[f64]) -> Vec3 {
        self.rotary.iter().zip(angles).rev().fold(p, |q, ((_, _, pivot, k), a)| turn(q, *pivot, *k, *a))
    }

    /// The direction `d` of the machine as the part has it with the table at `angles`: turned back
    /// by each, the axis nearest the base first.
    pub(super) fn way_in_part(&self, d: Vec3, angles: &[f64]) -> Vec3 {
        self.rotary.iter().zip(angles).fold(d, |q, ((_, _, _, k), a)| turn(q, [0.0; 3], *k, -a))
    }

    fn letter_joint(&self, l: char) -> Option<usize> {
        self.linear.iter().find(|(_, a, _)| *a == l).map(|(i, ..)| *i).or_else(|| self.rotary.iter().find(|(_, a, ..)| *a == l).map(|(i, ..)| *i))
    }
}

/// What the replay knows at a point of the program.
struct State {
    joints: Vec<Option<f64>>,
    /// Whole turns taken off C by a `G28` the short way (radians), added to later C words.
    turns: f64,
    /// Whether something since the last sample was not checked: the next sample starts a run.
    broken: bool,
    /// The lines of the reader's findings, in order: a sample past one starts a run.
    findings: Vec<usize>,
    from: Vec<JointFrom>,
    /// The program's length step, mm (`NcReadBack::resolution`): how far an arc's ends may sit
    /// off one circle.
    resolution: f64,
}

/// How the move arriving at a sample runs.
#[derive(Clone, Copy, PartialEq)]
enum Arrive {
    Feed,
    /// A rapid: each axis at its own rate, unless the machine runs rapids straight.
    Rapid,
    /// A rapid sampled as interpolated (under G234), straight from sample to sample.
    Interpolated,
}

/// Replays `program` on `machine`: the joint values along it, and every stretch it could not.
///
/// # Errors
/// A machine the replay cannot model (a rotary head, a linear axis not along X, Y or Z, a linear
/// table axis under a rotary table), or bad options. `cancel` is asked before each motion; a cancelled replay returns
/// what it has, with the rest of the program listed as not checked.
pub fn replay(program: &NcReadBack, machine: &Machine, options: &ReplayOptions, cancel: &dyn Fn() -> bool) -> Result<Replay, String> {
    let ax = axes(machine)?;
    if !(options.chord_tol.is_finite() && options.chord_tol > 0.0 && options.reach.is_finite() && options.reach >= 0.0 && options.max_samples > 0) {
        return Err("a chord tolerance, reach or sample limit that is not usable".into());
    }
    let mut r = Replay::default();
    for f in &program.findings {
        let why = match f {
            NcFinding::Unread { text, why, .. } => format!("not read ({why}): {text}"),
            NcFinding::NotFollowed { what, .. } => format!("not followed: {what}"),
        };
        r.not_checked.push(NotChecked { from: f.line(), to: f.line(), why });
    }
    let mut findings: Vec<usize> = program.findings.iter().map(NcFinding::line).collect();
    findings.sort_unstable();
    let resolution = if program.resolution.is_finite() { program.resolution.max(0.0) } else { 0.0 };
    let mut st = State { joints: vec![None; ax.count], turns: 0.0, broken: false, findings, from: vec![JointFrom::Machine; ax.count], resolution };
    let mut stopped = false;
    for m in &program.motions {
        if !stopped && cancel() {
            stopped = true;
        }
        if stopped {
            gap(&mut r, m.line, "the check was stopped");
            continue;
        }
        if let Err(why) = step(&ax, options, &mut st, m, &mut r) {
            gap(&mut r, m.line, &why);
            st.broken = true;
        }
    }
    r.not_checked.sort_by_key(|n| (n.from, n.to));
    Ok(r)
}

/// Lists `line` as not checked for `why`, joined to the last stretch when it runs on.
fn gap(r: &mut Replay, line: usize, why: &str) {
    if let Some(last) = r.not_checked.last_mut()
        && last.why == why
        && line <= last.to + 1
        && line >= last.from
    {
        last.to = last.to.max(line);
        return;
    }
    r.not_checked.push(NotChecked { from: line, to: line, why: why.to_owned() });
}

fn offset_of(options: &ReplayOptions, o: WorkOffset) -> Result<Vec3, String> {
    options.offsets.iter().find(|(w, _)| *w == o).map(|(_, v)| *v).ok_or_else(|| format!("work offset {} is not given", name(o)))
}

fn name(o: WorkOffset) -> String {
    match o {
        WorkOffset::Standard { number } => format!("G{number}"),
        WorkOffset::Extended { p } => format!("G154 P{p}"),
    }
}

fn length_of(options: &ReplayOptions, h: Option<u32>) -> Result<f64, String> {
    match h {
        None => Ok(0.0),
        Some(h) => options
            .tool_lengths
            .iter()
            .find(|(n, _)| *n == h)
            .map(|(_, l)| *l)
            .filter(|l| l.is_finite())
            .ok_or_else(|| format!("length offset H{h} has no tool length")),
    }
}

/// The rotary joints a motion ends at (table axes order), from its words and the state.
fn angles_at(ax: &Axes, st: &State, target: &NcAxes) -> Vec<Option<f64>> {
    ax.rotary
        .iter()
        .map(|(i, l, ..)| match target.get(*l) {
            Some(v) => Some(v + if *l == 'C' { st.turns } else { 0.0 }),
            None => st.joints[*i],
        })
        .collect()
}

/// The joints for `words` in `mode` with the table at `angles`, where known; `None` where a word
/// or angle it needs is not known.
fn joints_for(ax: &Axes, st: &State, mode: NcMode, words: &NcAxes, angles: &[Option<f64>], o: Vec3, l: f64) -> Vec<Option<f64>> {
    let mut j = st.joints.clone();
    for ((i, ..), a) in ax.rotary.iter().zip(angles) {
        j[*i] = *a;
    }
    let all_angles: Option<Vec<f64>> = angles.iter().copied().collect();
    let gauge: Vec3 = [0.0, 0.0, l];
    match mode {
        // G53 is handled before this: its words are the joints.
        NcMode::Machine => {}
        NcMode::Work { .. } | NcMode::Dwo { .. } => {
            // Per machine axis: the origin (turned with the table under G254), the word, the
            // length. An axis the block leaves out keeps its joint.
            let origin = match mode {
                NcMode::Dwo { .. } => all_angles.as_ref().map(|a| ax.table(o, a)),
                _ => Some(o),
            };
            for (i, letter, d, k) in ax.linear.iter().map(|(i, l, d)| (i, l, d, coordinate(*d))) {
                if let Some(w) = words.get(*letter) {
                    j[*i] = origin.map(|org| (org[k] + w + gauge[k]) * d[k]);
                }
            }
        }
        NcMode::Tcpc { .. } => {
            let tip = match (words.xyz(), all_angles.as_ref()) {
                (Some(w), Some(a)) => Some(add(ax.table(add(o, w), a), gauge)),
                _ => None,
            };
            for (i, _, d) in &ax.linear {
                j[*i] = tip.map(|p| dot(p, *d));
            }
        }
    }
    j
}

/// Which machine coordinate a unit axis direction runs along.
fn coordinate(d: Vec3) -> usize {
    d.iter().position(|v| v.abs() > 0.5).unwrap_or(2)
}

/// One motion: its samples, or why it has none.
fn step(ax: &Axes, options: &ReplayOptions, st: &mut State, m: &NcMotion, r: &mut Replay) -> Result<(), String> {
    let rapid = matches!(m.kind, NcMotionKind::Rapid | NcMotionKind::Home { .. });
    let arrive = if rapid { Arrive::Rapid } else { Arrive::Feed };
    let moving = matches!(m.kind, NcMotionKind::Rapid | NcMotionKind::Linear | NcMotionKind::Arc { .. } | NcMotionKind::Home { .. });
    // Axes the reader cannot place after this block: their joints are not known.
    let forget = |st: &mut State| {
        for l in &m.unknown {
            if let Some(i) = ax.letter_joint(*l) {
                st.joints[i] = None;
            }
        }
    };
    if let NcMotionKind::ToolChange { .. } = m.kind {
        // A Haas changes tools at Z home, X and Y where they are.
        if let Some(i) = ax.letter_joint('Z') {
            st.joints[i] = Some(0.0);
            st.from[i] = JointFrom::Machine;
        }
        forget(st);
        if z_home_unplaced(ax, st) {
            return Ok(());
        }
        return push(r, ax, st, m.line, Arrive::Rapid);
    }
    if !moving {
        forget(st);
        return Ok(());
    }
    if let NcMotionKind::Home { axes } = &m.kind {
        // G28 in G91: a rotary home the short way (Setting 108), a linear axis to machine zero.
        for l in axes {
            let Some(i) = ax.letter_joint(*l) else { return Err(format!("G28 names axis {l}, which the machine does not have")) };
            match ax.rotary.iter().find(|(j, ..)| *j == i) {
                Some(_) => {
                    let now = st.joints[i].ok_or("a rotary sent home from a place not known")?;
                    let near = (now / std::f64::consts::TAU).round() * std::f64::consts::TAU;
                    st.joints[i] = Some(near);
                    if *l == 'C' {
                        st.turns = near;
                    }
                }
                None => st.joints[i] = Some(0.0),
            }
            st.from[i] = JointFrom::Machine;
        }
        if axes.iter().all(|l| *l == 'Z') && z_home_unplaced(ax, st) {
            return Ok(());
        }
        return push(r, ax, st, m.line, arrive);
    }
    if m.mode == NcMode::Machine {
        for l in ['X', 'Y', 'Z', 'B', 'C'] {
            if let Some(v) = m.target.get(l) {
                let i = ax.letter_joint(l).ok_or_else(|| format!("G53 moves axis {l}, which the machine does not have"))?;
                st.joints[i] = Some(v);
                st.from[i] = JointFrom::Machine;
            }
        }
        forget(st);
        let only_z = ['X', 'Y', 'B', 'C'].iter().all(|l| m.target.get(*l).is_none());
        if only_z && m.target.get('Z').is_some_and(|z| z.abs() <= 1e-9) && z_home_unplaced(ax, st) {
            return Ok(());
        }
        return push(r, ax, st, m.line, arrive);
    }
    let offset = match m.mode {
        NcMode::Work { offset } | NcMode::Dwo { offset } | NcMode::Tcpc { offset } => offset,
        NcMode::Machine => return Ok(()),
    };
    // The linear joints this block's words set (under G234 the tip sets every one), marked as the
    // joints take their new values.
    let mark = |st: &mut State| {
        for (i, l, _) in &ax.linear {
            if matches!(m.mode, NcMode::Tcpc { .. }) || m.target.get(*l).is_some() {
                st.from[*i] = if let NcMode::Work { .. } = m.mode { JointFrom::Offset(offset) } else { JointFrom::Turned(offset) };
            }
        }
    };
    let o = offset_of(options, offset)?;
    let l = length_of(options, m.h)?;
    let end_angles = angles_at(ax, st, &m.target);
    let start_angles: Vec<Option<f64>> = ax.rotary.iter().map(|(i, ..)| st.joints[*i]).collect();
    let end = joints_for(ax, st, m.mode, &m.target, &end_angles, o, l);
    // From a table pose not yet known there is no path to follow, only the end.
    let turns_rotary = start_angles.iter().all(Option::is_some) && start_angles.iter().zip(&end_angles).any(|(a, b)| a != b);
    let arc = matches!(m.kind, NcMotionKind::Arc { .. });
    // Under G234 every move is interpolated with the tip straight in the part (Haas allows no
    // G00 there; the post's rapids are G01 at the top feed).
    let curved = arc || (turns_rotary && matches!(m.mode, NcMode::Tcpc { .. }));
    let dwo_feed_turn = turns_rotary && !rapid && matches!(m.mode, NcMode::Dwo { .. });
    if curved {
        // Words along the move, from where it starts: for an arc round its centre, else straight;
        // the rotaries run evenly from start to end.
        let start_words = words_now(ax, st, m.mode, o, l);
        let (Some(a), Some(b)) = (start_words, m.target.xyz()) else {
            return Err("a move whose start or end is not known".into());
        };
        let path = Path::new(&m.kind, a, b, st.resolution)?;
        let (Some(a0), Some(a1)) =
            (start_angles.iter().copied().collect::<Option<Vec<f64>>>(), end_angles.iter().copied().collect::<Option<Vec<f64>>>())
        else {
            return Err("a move whose table angles are not known".into());
        };
        let turn_by = a0.iter().zip(&a1).map(|(x, y)| (y - x).abs()).fold(0.0, f64::max);
        let n = samples(&path, turn_by, options)?;
        mark(st);
        for k in 1..=n {
            let t = k as f64 / n as f64;
            // The control ends the arc at its programmed end, which may sit off the start's
            // circle by the program's rounding: the last step goes there, so the next move starts
            // where the machine is, and a chain of arcs (a helix down) never drifts.
            let w = if k == n { b } else { path.at(t) };
            let ang: Vec<Option<f64>> = a0.iter().zip(&a1).map(|(x, y)| Some(x + (y - x) * t)).collect();
            let words = NcAxes { x: Some(w[0]), y: Some(w[1]), z: Some(w[2]), ..m.target };
            let j = joints_for(ax, st, m.mode, &words, &ang, o, l);
            st.joints = j;
            push(r, ax, st, m.line, if rapid { Arrive::Interpolated } else { Arrive::Feed })?;
        }
        forget(st);
        return Ok(());
    }
    st.joints = end;
    mark(st);
    forget(st);
    push(r, ax, st, m.line, arrive)?;
    if dwo_feed_turn {
        // Where the control takes the tip between the ends is not known: the end is checked and
        // the joints run straight to it, the path in between is named.
        gap(r, m.line, "a feed move that turns the table under G254 (checked as the axes moving evenly)");
    }
    Ok(())
}

/// Where the tool is now, as words in `mode`: the inverse of [`joints_for`], for an arc's or a
/// turning move's start.
fn words_now(ax: &Axes, st: &State, mode: NcMode, o: Vec3, l: f64) -> Option<Vec3> {
    let mut p = [0.0; 3];
    for (i, _, d) in &ax.linear {
        let k = coordinate(*d);
        p[k] = st.joints[*i]? * d[k];
    }
    let gauge_down = sub(p, [0.0, 0.0, l]);
    let angles: Vec<f64> = ax.rotary.iter().map(|(i, ..)| st.joints[*i]).collect::<Option<Vec<f64>>>()?;
    match mode {
        NcMode::Work { .. } => Some(sub(gauge_down, o)),
        NcMode::Dwo { .. } => Some(sub(gauge_down, ax.table(o, &angles))),
        NcMode::Tcpc { .. } => {
            // Undo the table: turn back by each angle, the base axis first.
            let back = ax.rotary.iter().zip(&angles).fold(gauge_down, |q, ((_, _, pivot, k), a)| turn(q, *pivot, *k, -a));
            Some(sub(back, o))
        }
        NcMode::Machine => None,
    }
}

/// A move's words from start to end: straight, or round an arc (helical along its normal).
pub(super) enum Path {
    Line(Vec3, Vec3),
    Arc { center: Vec3, normal: Vec3, u: Vec3, sweep: f64, radius: f64, rise: f64 },
}

impl Path {
    pub(super) fn new(kind: &NcMotionKind, a: Vec3, b: Vec3, resolution: f64) -> Result<Path, String> {
        let NcMotionKind::Arc { center, normal, ccw } = kind else { return Ok(Path::Line(a, b)) };
        let n = scale(*normal, 1.0 / norm(*normal).max(1e-300));
        let flat = |p: Vec3| {
            let v = sub(p, *center);
            sub(v, scale(n, dot(v, n)))
        };
        let (u, v) = (flat(a), flat(b));
        let radius = norm(u);
        // The ends may sit off one circle by the program's own rounding: the start, the end and
        // the centre are each written to the control's last place, so the two radii can differ
        // by up to about two steps (half a step on each of six words); 1.44 steps was the worst
        // on a posted UMC job (2026-12-19). Two steps are allowed on top of the size allowance.
        if !(radius > 1e-9 && radius.is_finite()) || (norm(v) - radius).abs() > 1e-3 * radius.max(1.0) + 2.0 * resolution {
            return Err("an arc whose ends are not on one circle".into());
        }
        let mut sweep = dot(n, cross(u, v)).atan2(dot(u, v));
        if *ccw && sweep <= 1e-12 {
            sweep += std::f64::consts::TAU;
        } else if !*ccw && sweep >= -1e-12 {
            sweep -= std::f64::consts::TAU;
        }
        let rise = dot(sub(b, a), n);
        // The centre moved into the start's plane, so the helix rises from there.
        Ok(Path::Arc { center: add(*center, scale(n, dot(sub(a, *center), n))), normal: n, u, sweep, radius, rise })
    }

    /// How far the tool goes along it, mm.
    pub(super) fn length(&self) -> f64 {
        match self {
            Path::Line(a, b) => norm(sub(*b, *a)),
            Path::Arc { sweep, radius, rise, .. } => (sweep * radius).hypot(*rise),
        }
    }

    fn at(&self, t: f64) -> Vec3 {
        match self {
            Path::Line(a, b) => add(*a, scale(sub(*b, *a), t)),
            Path::Arc { center, normal, u, sweep, rise, .. } => {
                let p = turn(add(*center, *u), *center, *normal, sweep * t);
                add(p, scale(*normal, rise * t))
            }
        }
    }
}

/// How many straight steps keep within the chord tolerance: for an arc, the sag of each step on
/// its radius; for a turning table, the sag of a point at `reach` turned by each step's angle.
fn samples(path: &Path, turn_by: f64, options: &ReplayOptions) -> Result<usize, String> {
    let tol = options.chord_tol;
    // A sweep θ on radius R in n steps sags R(1 - cos(θ/2n)), within tol once n ≥ θ / (2 acos(1 - tol/R)).
    let steps = |angle: f64, radius: f64| -> f64 {
        if angle <= 0.0 || radius <= tol {
            return 1.0;
        }
        (angle / (2.0 * (1.0 - tol / radius).acos())).ceil()
    };
    let mut n = steps(turn_by, options.reach);
    if let Path::Arc { sweep, radius, .. } = path {
        n = n.max(steps(sweep.abs(), *radius));
    }
    if !(n.is_finite() && n <= options.max_samples as f64) {
        return Err(format!("a move that needs more than {} samples", options.max_samples));
    }
    Ok((n as usize).max(1))
}

/// Whether Z has just gone to machine home (the top of its travel) while another joint is not
/// placed yet: the program's safe start (`G53 Z0.`, then the tool change, before the first
/// X Y move; or a retract after a move the reader could not follow). The tool only climbs to the
/// top of its travel, which nothing the program put there can be above, and where X and Y are
/// is not the program's to check (Paul's look-alike of a shop part, 2026-12-19: "Line 11 not checked
/// on the machine: not every axis has been placed yet" on every program). Nothing is sampled, so
/// nothing is swept across it: the next sample starts a run.
fn z_home_unplaced(ax: &Axes, st: &mut State) -> bool {
    let z_home = ax.letter_joint('Z').and_then(|i| st.joints.get(i).copied().flatten()).is_some_and(|z| z.abs() <= 1e-9);
    let unplaced = st.joints.iter().any(Option::is_none);
    if z_home && unplaced {
        st.broken = true;
    }
    z_home && unplaced
}

/// A sample at the joints now, when all are known; else the line is not checked. A rapid that
/// runs each axis at its own rate gets a sample where each axis arrives first.
fn push(r: &mut Replay, ax: &Axes, st: &mut State, line: usize, arrive: Arrive) -> Result<(), String> {
    let joints = match st.joints.iter().copied().collect::<Option<Vec<f64>>>() {
        Some(j) if j.iter().all(|v| v.is_finite()) => j,
        Some(_) => return Err("a joint value that is not a number".into()),
        None => return Err("not every axis has been placed yet".into()),
    };
    let prev = r.samples.last();
    let starts_run = st.broken || prev.is_none_or(|p| st.findings.iter().any(|f| *f > p.line && *f < line));
    st.broken = false;
    let rapid = arrive != Arrive::Feed;
    let mut straight = arrive != Arrive::Rapid || !ax.per_axis;
    if let (Some(p), Arrive::Rapid, true, false) = (prev, arrive, ax.per_axis, starts_run) {
        let from = p.joints.clone();
        let moving: Vec<usize> = (0..joints.len()).filter(|&i| (joints[i] - from[i]).abs() > 1e-12).collect();
        let turns = moving.iter().any(|i| ax.rotary.iter().any(|(j, ..)| j == i));
        if !turns || moving.len() <= 1 {
            straight = true;
            // Every linear axis at the same rapid rate: after a way `d`, each moving axis has gone
            // `min(d, its whole way)`. A sample where each axis but the last arrives.
            let mut ways: Vec<f64> = moving.iter().map(|&i| (joints[i] - from[i]).abs()).collect();
            ways.sort_by(f64::total_cmp);
            ways.dedup_by(|a, b| (*a - *b).abs() <= 1e-9);
            ways.pop();
            for d in ways {
                let at: Vec<f64> = from.iter().zip(&joints).map(|(a, b)| a + (b - a).signum() * d.min((b - a).abs())).collect();
                r.samples.push(JointSample { joints: at, line, rapid, straight: true, starts_run: false });
                r.from.push(st.from.clone());
            }
        }
    }
    r.samples.push(JointSample { joints, line, rapid, straight, starts_run });
    r.from.push(st.from.clone());
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::f64::consts::{FRAC_PI_2, PI, TAU};

    use solidcraft_cam_model::{Axis, RotaryLimits};

    use super::*;
    use crate::kinematics::{KinematicsError, MachineKinematics, RigidPose};
    use crate::machine::{MachineFinding, SceneOptions, check_path};

    const G54: WorkOffset = WorkOffset::Standard { number: 54 };
    const G55: WorkOffset = WorkOffset::Standard { number: 55 };
    /// The table's pivot (where B and C meet), machine coordinates of the gauge line.
    const P: Vec3 = [-300.0, -250.0, -450.0];

    fn axis(address: char, kind: AxisKind, direction: Vec3, pivot: Vec3, min: Option<f64>, max: Option<f64>) -> Axis {
        Axis { address, kind, direction, pivot, limits: RotaryLimits { min, max }, model: None, near_limit: None }
    }

    /// A Haas-style vertical: head Z, Y, X, each travelling from its home (0) down to −travel.
    fn vertical() -> Machine {
        let lin = |l, d, t: f64| axis(l, AxisKind::Linear, d, [0.0; 3], Some(-t), Some(0.0));
        Machine {
            id: "v".into(),
            name: "vertical".into(),
            post: "haas-ngc".into(),
            head_axes: vec![lin('Z', [0.0, 0.0, 1.0], 508.0), lin('Y', [0.0, 1.0, 0.0], 508.0), lin('X', [1.0, 0.0, 0.0], 762.0)],
            table_axes: Vec::new(),
            max_spindle_rpm: 8100.0,
            max_feed: 16510.0,
            rapid_feed: 25400.0,
            tool_change_position: None,
            tcpc: false,
            dynamic_work_offset: false,
            models: Vec::new(),
            rapid: Default::default(),
            spindle_gauge: [0.0; 3],
            pivot_measured: false,
            post_defaults: solidcraft_cam_model::PostOptions::default(),
            home_centre: None,
            proshop_resources: Vec::new(),
            tool_library: None,
            tool_setter: None,
            timing: Default::default(),
            table: None,
        }
    }

    /// The vertical with a UMC's trunnion: B about (0, −1, 0), C about (0, 0, −1), both through
    /// [`P`] (B+90 turns the platter to face −X, C+ turns it clockwise seen from above).
    fn umc() -> Machine {
        let mut m = vertical();
        m.table_axes = vec![
            axis('B', AxisKind::Rotary, [0.0, -1.0, 0.0], P, Some(-35f64.to_radians()), Some(120f64.to_radians())),
            axis('C', AxisKind::Rotary, [0.0, 0.0, -1.0], P, None, None),
        ];
        m.tcpc = true;
        m.dynamic_work_offset = true;
        m
    }

    fn xyz(x: f64, y: f64, z: f64) -> NcAxes {
        NcAxes { x: Some(x), y: Some(y), z: Some(z), ..NcAxes::default() }
    }

    fn with_bc(a: NcAxes, b: f64, c: f64) -> NcAxes {
        NcAxes { b: Some(b), c: Some(c), ..a }
    }

    fn mv(line: usize, kind: NcMotionKind, mode: NcMode, target: NcAxes, h: Option<u32>) -> NcMotion {
        NcMotion { line, section: None, kind, target, mode, h, feed: 500.0, spindle: 5000.0, spindle_on: true, tool: Some(1), unknown: Vec::new() }
    }

    fn work(o: WorkOffset) -> NcMode {
        NcMode::Work { offset: o }
    }

    fn program(motions: Vec<NcMotion>) -> NcReadBack {
        NcReadBack { motions, findings: Vec::new(), resolution: 0.0, sections: Vec::new() }
    }

    fn opts(offsets: Vec<(WorkOffset, Vec3)>, length: f64) -> ReplayOptions {
        ReplayOptions { offsets, tool_lengths: vec![(1, length)], ..ReplayOptions::default() }
    }

    fn run(p: &NcReadBack, m: &Machine, o: &ReplayOptions) -> Replay {
        replay(p, m, o, &|| false).unwrap()
    }

    fn close(a: &[f64], b: &[f64]) -> bool {
        a.len() == b.len() && a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-9)
    }

    /// The tip in the part under G234 at sample `j` (head Z, Y, X, then B, C): the table turned
    /// back, the origin taken off.
    fn tip_in_part(j: &[f64], o: Vec3, l: f64) -> Vec3 {
        let ax = axes(&umc()).unwrap();
        let st = State {
            joints: j.iter().map(|v| Some(*v)).collect(),
            turns: 0.0,
            broken: false,
            findings: Vec::new(),
            from: Vec::new(),
            resolution: 0.0,
        };
        words_now(&ax, &st, NcMode::Tcpc { offset: G54 }, o, l).unwrap()
    }

    #[test]
    fn on_a_vertical_each_joint_is_the_offset_plus_the_word_plus_the_tool_length_on_z() {
        // G54 at X−400 Y−200 Z−500; H1 is a 100 mm tool. Line 1 places Z only, so X and Y are not
        // known yet and nothing can be checked until line 2.
        let p = program(vec![
            mv(1, NcMotionKind::Rapid, work(G54), NcAxes { z: Some(30.0), ..NcAxes::default() }, Some(1)),
            mv(2, NcMotionKind::Rapid, work(G54), xyz(10.0, 20.0, 30.0), Some(1)),
        ]);
        let r = run(&p, &vertical(), &opts(vec![(G54, [-400.0, -200.0, -500.0])], 100.0));
        assert_eq!(r.samples.len(), 1);
        // Joints are head Z, Y, X: Z −500 + 30 + 100, Y −200 + 20, X −400 + 10.
        assert!(close(&r.samples[0].joints, &[-370.0, -180.0, -390.0]), "{:?}", r.samples);
        assert!(r.samples[0].rapid && r.samples[0].line == 2);
        assert_eq!(r.not_checked, vec![NotChecked { from: 1, to: 1, why: "not every axis has been placed yet".into() }]);
        assert!(!r.complete());
        // A Haas vertical as built: Z on the head, the saddle Y and the table X on the table. The
        // joints are the same machine coordinates, in the same order.
        let mut table_xy = vertical();
        let x = table_xy.head_axes.pop().unwrap();
        let y = table_xy.head_axes.pop().unwrap();
        table_xy.table_axes = vec![y, x];
        let t = run(&p, &table_xy, &opts(vec![(G54, [-400.0, -200.0, -500.0])], 100.0));
        assert_eq!(t.samples, r.samples);
        assert_eq!(t.not_checked, r.not_checked);
    }

    #[test]
    fn g53_puts_the_named_axes_at_their_words_and_leaves_the_rest() {
        let p = program(vec![
            mv(1, NcMotionKind::Rapid, work(G54), xyz(10.0, 20.0, 30.0), Some(1)),
            mv(2, NcMotionKind::Rapid, NcMode::Machine, NcAxes { z: Some(0.0), ..NcAxes::default() }, Some(1)),
        ]);
        let r = run(&p, &vertical(), &opts(vec![(G54, [-400.0, -200.0, -500.0])], 100.0));
        assert!(close(&r.samples[1].joints, &[0.0, -180.0, -390.0]), "{:?}", r.samples);
        assert!(r.complete());
    }

    #[test]
    fn the_programs_safe_start_at_z_home_is_not_listed_as_not_checked() {
        // Every posted program starts `G53 Z0.`, then the tool change, before its first X Y move
        // (Paul's look-alike of a shop part: "not every axis has been placed yet" on each program). Z
        // only climbs to the top of its travel there: nothing to check, nothing listed, and the
        // first sample starts a run, so nothing is swept from a place not known.
        let home = NcAxes { z: Some(0.0), ..NcAxes::default() };
        let p = program(vec![
            mv(1, NcMotionKind::Rapid, NcMode::Machine, home, None),
            mv(2, NcMotionKind::ToolChange { tool: 24, by_hand: false }, work(G54), NcAxes::default(), None),
            mv(3, NcMotionKind::Rapid, work(G54), xyz(10.0, 20.0, 30.0), Some(1)),
        ]);
        let r = run(&p, &vertical(), &opts(vec![(G54, [-400.0, -200.0, -500.0])], 100.0));
        assert!(r.complete(), "{:?}", r.not_checked);
        assert_eq!(r.samples.len(), 1);
        assert!(r.samples[0].line == 3 && r.samples[0].starts_run, "{:?}", r.samples);
        // A G28 of Z alone is the same start.
        let p = program(vec![
            mv(1, NcMotionKind::Home { axes: vec!['Z'] }, NcMode::Machine, NcAxes::default(), None),
            mv(2, NcMotionKind::Rapid, work(G54), xyz(10.0, 20.0, 30.0), Some(1)),
        ]);
        assert!(run(&p, &vertical(), &opts(vec![(G54, [-400.0, -200.0, -500.0])], 100.0)).complete());
        // Z sent anywhere but home, or X with it, while X and Y are not known: still listed.
        for (line1, why) in
            [(NcAxes { z: Some(-10.0), ..NcAxes::default() }, "below home"), (NcAxes { x: Some(-5.0), z: Some(0.0), ..NcAxes::default() }, "X too")]
        {
            let p = program(vec![
                mv(1, NcMotionKind::Rapid, NcMode::Machine, line1, None),
                mv(2, NcMotionKind::Rapid, work(G54), xyz(10.0, 20.0, 30.0), Some(1)),
            ]);
            let r = run(&p, &vertical(), &opts(vec![(G54, [-400.0, -200.0, -500.0])], 100.0));
            assert_eq!(r.not_checked, vec![NotChecked { from: 1, to: 1, why: "not every axis has been placed yet".into() }], "{why}");
        }
    }

    #[test]
    fn a_tool_change_takes_z_home_and_keeps_x_and_y() {
        let p = program(vec![
            mv(1, NcMotionKind::Rapid, work(G54), xyz(10.0, 20.0, 30.0), Some(1)),
            mv(2, NcMotionKind::ToolChange { tool: 2, by_hand: false }, work(G54), xyz(10.0, 20.0, 30.0), Some(1)),
        ]);
        let r = run(&p, &vertical(), &opts(vec![(G54, [-400.0, -200.0, -500.0])], 100.0));
        assert!(close(&r.samples[1].joints, &[0.0, -180.0, -390.0]), "{:?}", r.samples);
    }

    #[test]
    fn the_table_turns_as_george_saw_it_b90_faces_left_and_c_plus_runs_clockwise() {
        // Under G254 the origin turns with the table. Put G54 100 mm along +X from the pivot and
        // 50 mm up. C+90 alone (clockwise from above) takes +X to −Y: the origin to P + (0, −100, 50).
        let o = [P[0] + 100.0, P[1], P[2] + 50.0];
        let dwo = NcMode::Dwo { offset: G54 };
        let at = |b: f64, c: f64| {
            let p = program(vec![mv(1, NcMotionKind::Rapid, dwo, with_bc(xyz(0.0, 0.0, 0.0), b, c), Some(1))]);
            run(&p, &umc(), &opts(vec![(G54, o)], 0.0)).samples[0].joints.clone()
        };
        assert!(close(&at(0.0, FRAC_PI_2), &[P[2] + 50.0, P[1] - 100.0, P[0], 0.0, FRAC_PI_2]), "{:?}", at(0.0, FRAC_PI_2));
        // B+90 alone tips the platter's top to face −X: up (+50) goes to −X, +X goes up.
        assert!(close(&at(FRAC_PI_2, 0.0), &[P[2] + 100.0, P[1], P[0] - 50.0, FRAC_PI_2, 0.0]), "{:?}", at(FRAC_PI_2, 0.0));
        // Both: C first (+X to −Y, out of B's way), then B (up to −X): P + (−50, −100, 0).
        assert!(close(&at(FRAC_PI_2, FRAC_PI_2), &[P[2], P[1] - 100.0, P[0] - 50.0, FRAC_PI_2, FRAC_PI_2]), "{:?}", at(FRAC_PI_2, FRAC_PI_2));
    }

    #[test]
    fn under_g254_the_words_stay_square_to_the_machine_and_the_length_is_on_z() {
        // 3+2 at B90 C90: the turned origin is P + (−50, −100, 0); X10 Y0 Z5 with a 100 mm tool.
        let o = [P[0] + 100.0, P[1], P[2] + 50.0];
        let p = program(vec![mv(1, NcMotionKind::Linear, NcMode::Dwo { offset: G54 }, with_bc(xyz(10.0, 0.0, 5.0), FRAC_PI_2, FRAC_PI_2), Some(1))]);
        let r = run(&p, &umc(), &opts(vec![(G54, o)], 100.0));
        assert!(close(&r.samples[0].joints, &[P[2] + 5.0 + 100.0, P[1] - 100.0, P[0] - 40.0, FRAC_PI_2, FRAC_PI_2]), "{:?}", r.samples);
    }

    #[test]
    fn under_g234_the_words_are_the_tip_in_the_part_and_turn_with_it() {
        // O + w = P + (110, 0, 50); C90 takes it to P + (0, −110, 50), B90 to P + (−50, −110, 0).
        let o = [P[0] + 100.0, P[1], P[2] + 50.0];
        let tcpc = NcMode::Tcpc { offset: G54 };
        let p = program(vec![mv(1, NcMotionKind::Rapid, tcpc, with_bc(xyz(10.0, 0.0, 0.0), FRAC_PI_2, FRAC_PI_2), Some(1))]);
        let r = run(&p, &umc(), &opts(vec![(G54, o)], 100.0));
        assert!(close(&r.samples[0].joints, &[P[2] + 100.0, P[1] - 110.0, P[0] - 50.0, FRAC_PI_2, FRAC_PI_2]), "{:?}", r.samples);
    }

    #[test]
    fn a_g234_move_that_turns_the_table_keeps_the_tip_still_in_the_part_in_enough_steps() {
        // The tip at G54 (100 mm out from the C line) while C turns 90 degrees.
        let o = [P[0] + 100.0, P[1], P[2]];
        let tcpc = NcMode::Tcpc { offset: G54 };
        let p = program(vec![
            mv(1, NcMotionKind::Linear, tcpc, with_bc(xyz(0.0, 0.0, 0.0), 0.0, 0.0), Some(1)),
            mv(2, NcMotionKind::Linear, tcpc, with_bc(xyz(0.0, 0.0, 0.0), 0.0, FRAC_PI_2), Some(1)),
        ]);
        let options = opts(vec![(G54, o)], 100.0);
        let r = run(&p, &umc(), &options);
        // A point 400 mm out turned 90 degrees in n steps sags 400(1 − cos(θ/2n)) ≤ 0.01 mm:
        // n ≥ (π/2) / (2 acos(1 − 0.01/400)) = 111.07, so 112.
        assert_eq!(r.samples.len(), 1 + 112);
        for s in &r.samples {
            let tip = tip_in_part(&s.joints, o, 100.0);
            assert!(tip.iter().all(|v| v.abs() < 1e-9), "{tip:?} at {:?}", s.joints);
            // And the machine moves the head round the C line, 100 mm out.
            let r_xy = ((s.joints[2] - P[0]).powi(2) + (s.joints[1] - P[1]).powi(2)).sqrt();
            assert!((r_xy - 100.0).abs() < 1e-9);
        }
        // Each step's straight joints stray from the true circle by no more than the tolerance.
        for w in r.samples[1..].windows(2) {
            let mid = |k: usize| (w[0].joints[k] + w[1].joints[k]) / 2.0;
            let r_mid = ((mid(2) - P[0]).powi(2) + (mid(1) - P[1]).powi(2)).sqrt();
            assert!(100.0 - r_mid <= options.chord_tol, "{r_mid}");
        }
        assert_eq!(r.samples.last().map(|s| s.joints[4]), Some(FRAC_PI_2));
    }

    #[test]
    fn under_g54_a_turning_move_is_one_step_left_to_the_joints() {
        let p = program(vec![
            mv(1, NcMotionKind::Rapid, work(G54), with_bc(xyz(0.0, 0.0, 0.0), 0.0, 0.0), Some(1)),
            mv(2, NcMotionKind::Rapid, work(G54), with_bc(xyz(0.0, 0.0, 0.0), 0.0, FRAC_PI_2), Some(1)),
        ]);
        let r = run(&p, &umc(), &opts(vec![(G54, [-300.0, -200.0, -400.0])], 100.0));
        assert_eq!(r.samples.len(), 2);
        assert!(r.complete());
    }

    #[test]
    fn a_g254_feed_move_that_turns_the_table_is_named() {
        let dwo = NcMode::Dwo { offset: G54 };
        let p = program(vec![
            mv(1, NcMotionKind::Rapid, dwo, with_bc(xyz(0.0, 0.0, 0.0), 0.0, 0.0), Some(1)),
            mv(2, NcMotionKind::Linear, dwo, with_bc(xyz(0.0, 0.0, 0.0), 0.0, 0.1), Some(1)),
        ]);
        let r = run(&p, &umc(), &opts(vec![(G54, [-300.0, -200.0, -400.0])], 100.0));
        assert_eq!(r.samples.len(), 2);
        assert_eq!(r.not_checked.len(), 1);
        assert!(r.not_checked[0].from == 2 && r.not_checked[0].why.contains("G254"), "{:?}", r.not_checked);
    }

    fn arc(ccw: bool) -> NcMotionKind {
        NcMotionKind::Arc { center: [0.0, 0.0, 0.0], normal: [0.0, 0.0, 1.0], ccw }
    }

    #[test]
    fn an_arc_is_cut_into_steps_within_the_chord_tolerance_and_a_helix_rises_evenly() {
        // A 10 mm radius quarter, counter-clockwise, rising 5 mm. A sweep θ in n steps on R sags
        // R(1 − cos(θ/2n)) ≤ 0.01 once n ≥ (π/2) / (2 acos(0.999)) = 17.56: 18 steps.
        let p =
            program(vec![mv(1, NcMotionKind::Linear, work(G54), xyz(10.0, 0.0, 0.0), None), mv(2, arc(true), work(G54), xyz(0.0, 10.0, 5.0), None)]);
        let r = run(&p, &vertical(), &opts(vec![(G54, [-400.0, -200.0, -300.0])], 0.0));
        assert_eq!(r.samples.len(), 1 + 18);
        let word = |s: &JointSample| [s.joints[2] + 400.0, s.joints[1] + 200.0, s.joints[0] + 300.0];
        for (k, s) in r.samples[1..].iter().enumerate() {
            let w = word(s);
            let t = (k + 1) as f64 / 18.0;
            assert!(((w[0] * w[0] + w[1] * w[1]).sqrt() - 10.0).abs() < 1e-9);
            assert!((w[1].atan2(w[0]) - FRAC_PI_2 * t).abs() < 1e-9 && (w[2] - 5.0 * t).abs() < 1e-9, "{w:?}");
        }
        // Clockwise from the same ends is the long way round, three quarters: 3π/2 over the same
        // step angle is 52.7, so 53.
        let p =
            program(vec![mv(1, NcMotionKind::Linear, work(G54), xyz(10.0, 0.0, 0.0), None), mv(2, arc(false), work(G54), xyz(0.0, 10.0, 0.0), None)]);
        let r = run(&p, &vertical(), &opts(vec![(G54, [-400.0, -200.0, -300.0])], 0.0));
        assert_eq!(r.samples.len(), 1 + 53);
        // Step 10 of 53 is 3π/2 · 10/53 = 51 degrees clockwise from +X: below the X axis.
        let w = word(&r.samples[10]);
        assert!(w[0] > 0.0 && w[1] < 0.0, "the clockwise arc turns through −Y: {w:?}");
        // An arc whose ends are not on one circle is named, not guessed.
        let p =
            program(vec![mv(1, NcMotionKind::Linear, work(G54), xyz(10.0, 0.0, 0.0), None), mv(2, arc(true), work(G54), xyz(0.0, 12.0, 0.0), None)]);
        let r = run(&p, &vertical(), &opts(vec![(G54, [-400.0, -200.0, -300.0])], 0.0));
        assert_eq!(r.samples.len(), 1);
        assert_eq!(r.not_checked[0].why, "an arc whose ends are not on one circle");
    }

    /// A posted inch arc's ends sit on its circle only to the program's last place: this one, from
    /// a posted UMC-750 job (2026-12-19, `G02 X2.5172 Y-1.6287 I-0.1023 J-0.0591` from X2.5605
    /// Y-1.4674, radius 0.118 in), is 0.0035 mm off, past the 0.003 mm allowed on its size
    /// alone. With the program's 4-place inch step it is followed; with no step known, and with
    /// its end half a thousandth out along the radius, it is named, not guessed.
    #[test]
    fn a_posted_inch_arc_is_followed_within_the_programs_own_rounding() {
        let inch = |v: f64| v * 25.4;
        let (sx, sy) = (2.5605, -1.4674);
        let center = [inch(sx - 0.1023), inch(sy - 0.0591), 0.0];
        let posted = |end: [f64; 2], resolution: f64| {
            let mut p = program(vec![
                mv(1, NcMotionKind::Linear, work(G54), xyz(inch(sx), inch(sy), 0.0), None),
                mv(2, NcMotionKind::Arc { center, normal: [0.0, 0.0, 1.0], ccw: false }, work(G54), xyz(inch(end[0]), inch(end[1]), 0.0), None),
            ]);
            p.resolution = resolution;
            run(&p, &vertical(), &opts(vec![(G54, [-400.0, -200.0, -300.0])], 0.0))
        };
        let step = inch(0.0001);
        let r = posted([2.5172, -1.6287], step);
        assert!(r.not_checked.is_empty() && r.samples.len() > 2, "{:?}", r.not_checked);
        let r = posted([2.5172, -1.6287], 0.0);
        assert_eq!(r.not_checked.first().map(|n| n.why.as_str()), Some("an arc whose ends are not on one circle"));
        let r = posted([2.5172 + 0.00025, -1.6287 - 0.00043], step);
        assert_eq!(r.not_checked.first().map(|n| n.why.as_str()), Some("an arc whose ends are not on one circle"));
    }

    /// A helix down in half turns, each posted to 4 places in inch: every end is off the start's
    /// circle by the rounding alone. Each arc ends where it was posted, so the next starts there,
    /// and the rounding never adds up into an arc that is "not on one circle" (a thin plate,
    /// 3D Adaptive entry helix, 2026-12-21).
    #[test]
    fn a_long_posted_inch_helix_is_followed_to_the_end() {
        let inch = |v: f64| v * 25.4;
        let (x0, x1, y, i) = (-1.6887, -1.8762, -1.1005, 0.0938);
        let mut motions = vec![mv(1, NcMotionKind::Linear, work(G54), xyz(inch(x0), inch(y), inch(0.02)), None)];
        let mut z = 0.02;
        for k in 0..400 {
            let (from, to) = if k % 2 == 0 { (x0, x1) } else { (x1, x0) };
            let c = if k % 2 == 0 { from - i } else { from + i };
            z -= 0.0103;
            motions.push(mv(
                k + 2,
                NcMotionKind::Arc { center: [inch(c), inch(y), inch(z + 0.0103)], normal: [0.0, 0.0, 1.0], ccw: true },
                work(G54),
                xyz(inch(to), inch(y), inch((z * 1e4).round() / 1e4)),
                None,
            ));
        }
        let mut p = program(motions);
        p.resolution = inch(0.0001);
        let r = run(&p, &vertical(), &opts(vec![(G54, [-400.0, -200.0, -300.0])], 0.0));
        assert!(r.not_checked.is_empty(), "{:?}", r.not_checked.first());
        let word = |s: &JointSample| [s.joints[2] + 400.0, s.joints[1] + 200.0];
        let last = word(r.samples.last().unwrap_or_else(|| panic!("no samples")));
        assert!((last[0] - inch(x0)).abs() < 1e-6 && (last[1] - inch(y)).abs() < 1e-6, "{last:?}");
    }

    #[test]
    fn a_missing_offset_or_tool_length_is_named_and_the_rest_runs_on() {
        let p = program(vec![
            mv(1, NcMotionKind::Rapid, work(G54), xyz(0.0, 0.0, 10.0), Some(1)),
            mv(2, NcMotionKind::Rapid, work(G55), xyz(0.0, 0.0, 10.0), Some(1)),
            mv(3, NcMotionKind::Rapid, work(G55), xyz(5.0, 0.0, 10.0), Some(1)),
            mv(4, NcMotionKind::Rapid, work(G54), xyz(0.0, 0.0, 10.0), Some(7)),
            mv(5, NcMotionKind::Rapid, work(G54), xyz(1.0, 0.0, 10.0), Some(1)),
        ]);
        let r = run(&p, &vertical(), &opts(vec![(G54, [-400.0, -200.0, -300.0])], 100.0));
        assert_eq!(r.samples.iter().map(|s| s.line).collect::<Vec<_>>(), vec![1, 5]);
        assert_eq!(
            r.not_checked,
            vec![
                NotChecked { from: 2, to: 3, why: "work offset G55 is not given".into() },
                NotChecked { from: 4, to: 4, why: "length offset H7 has no tool length".into() },
            ]
        );
    }

    #[test]
    fn after_engraved_text_x_and_y_are_not_known_until_the_program_writes_them() {
        let mut engrave = mv(
            2,
            NcMotionKind::Engrave { start: [0.0, 0.0, 2.0], depth: -0.1, retract: 2.0 },
            work(G54),
            NcAxes { z: Some(2.0), ..NcAxes::default() },
            Some(1),
        );
        engrave.unknown = vec!['X', 'Y'];
        let mut after = mv(3, NcMotionKind::Rapid, work(G54), NcAxes { z: Some(10.0), ..NcAxes::default() }, Some(1));
        after.unknown = vec!['X', 'Y'];
        let p = NcReadBack {
            motions: vec![
                mv(1, NcMotionKind::Rapid, work(G54), xyz(0.0, 0.0, 2.0), Some(1)),
                engrave,
                after,
                mv(4, NcMotionKind::Rapid, work(G54), xyz(5.0, 5.0, 10.0), Some(1)),
            ],
            findings: vec![NcFinding::NotFollowed { line: 2, what: "G47 engraving".into() }],
            resolution: 0.0,
            sections: Vec::new(),
        };
        let r = run(&p, &vertical(), &opts(vec![(G54, [-400.0, -200.0, -300.0])], 100.0));
        assert_eq!(r.samples.iter().map(|s| s.line).collect::<Vec<_>>(), vec![1, 4]);
        assert_eq!(
            r.not_checked,
            vec![
                NotChecked { from: 2, to: 2, why: "not followed: G47 engraving".into() },
                NotChecked { from: 3, to: 3, why: "not every axis has been placed yet".into() },
            ]
        );
    }

    #[test]
    fn g28_takes_c_home_the_short_way_and_later_c_words_count_from_there() {
        let c_far = 3.5 * PI + 0.1;
        let home = NcMotionKind::Home { axes: vec!['C'] };
        let p = program(vec![
            mv(1, NcMotionKind::Rapid, work(G54), with_bc(xyz(0.0, 0.0, 0.0), 0.0, c_far), Some(1)),
            mv(2, home, NcMode::Machine, NcAxes { c: Some(0.0), ..NcAxes::default() }, Some(1)),
            mv(3, NcMotionKind::Rapid, work(G54), with_bc(xyz(0.0, 0.0, 0.0), 0.0, FRAC_PI_2), Some(1)),
        ]);
        let r = run(&p, &umc(), &opts(vec![(G54, [-300.0, -200.0, -400.0])], 100.0));
        let c: Vec<f64> = r.samples.iter().map(|s| s.joints[4]).collect();
        // 3.5π + 0.1 is nearer 4π than 2π: home is 4π (two whole turns on), then C90 is 4π + π/2.
        assert!(close(&c, &[c_far, 2.0 * TAU, 2.0 * TAU + FRAC_PI_2]), "{c:?}");
    }

    #[test]
    fn a_stop_lists_the_rest_as_not_checked() {
        let p = program((1..=5).map(|l| mv(l, NcMotionKind::Rapid, work(G54), xyz(l as f64, 0.0, 10.0), Some(1))).collect());
        let asked = std::cell::Cell::new(0);
        let cancel = || {
            asked.set(asked.get() + 1);
            asked.get() > 2
        };
        let r = replay(&p, &vertical(), &opts(vec![(G54, [-400.0, -200.0, -300.0])], 100.0), &cancel).unwrap();
        assert_eq!(r.samples.len(), 2);
        assert_eq!(r.not_checked, vec![NotChecked { from: 3, to: 5, why: "the check was stopped".into() }]);
    }

    #[test]
    fn a_machine_or_options_it_cannot_model_are_refused() {
        let mut m = umc();
        m.head_axes[0].kind = AxisKind::Rotary;
        assert!(replay(&program(Vec::new()), &m, &ReplayOptions::default(), &|| false).is_err());
        let mut m = vertical();
        m.head_axes[1].direction = [0.6, 0.8, 0.0];
        assert!(replay(&program(Vec::new()), &m, &ReplayOptions::default(), &|| false).is_err());
        // A linear table axis under a rotary table: its pivots would move with it.
        let mut m = umc();
        let x = m.head_axes.pop().unwrap();
        m.table_axes.insert(0, x);
        assert!(replay(&program(Vec::new()), &m, &ReplayOptions::default(), &|| false).unwrap_err().contains("under a rotary table"));
        let bad = ReplayOptions { chord_tol: 0.0, ..ReplayOptions::default() };
        assert!(replay(&program(Vec::new()), &vertical(), &bad, &|| false).is_err());
        // Hostile words never panic: they are named.
        let p = program(vec![mv(1, NcMotionKind::Rapid, work(G54), xyz(f64::NAN, 0.0, f64::INFINITY), Some(1))]);
        let r = run(&p, &vertical(), &opts(vec![(G54, [0.0; 3])], 100.0));
        assert!(r.samples.is_empty() && !r.complete());
    }

    /// Joints only: no bodies, so the machine check is travel alone.
    struct Bare;
    impl MachineKinematics for Bare {
        fn joints(&self, _: [f64; 3], _: [f64; 3], _: Option<&[f64]>) -> Result<Vec<f64>, KinematicsError> {
            Err(KinematicsError::Unreachable("not used".into()))
        }
        fn body_transforms(&self, j: &[f64]) -> Result<Vec<RigidPose>, KinematicsError> {
            Ok(vec![RigidPose::IDENTITY; j.len()])
        }
    }

    #[test]
    fn a_posted_move_past_the_travel_is_found_on_its_line() {
        // G54 at X−700 on a 762 mm (30 in) X: X−50 is at −750, in travel; X−100 is at −800, past it.
        let p = program(vec![
            mv(1, NcMotionKind::Rapid, work(G54), xyz(-50.0, 0.0, 10.0), Some(1)),
            mv(2, NcMotionKind::Rapid, work(G54), xyz(-100.0, 0.0, 10.0), Some(1)),
        ]);
        let m = vertical();
        let r = run(&p, &m, &opts(vec![(G54, [-700.0, -200.0, -300.0])], 100.0));
        let c = check_path(&m, &Bare, &r.samples, None, SceneOptions::default(), &|| false).unwrap();
        let past: Vec<(char, usize)> = c
            .findings
            .iter()
            .filter_map(|f| match f {
                MachineFinding::OutOfTravel { axis, line, .. } => Some((*axis, *line)),
                _ => None,
            })
            .collect();
        assert_eq!(past, vec![('X', 2)]);
    }

    fn lines_and_runs(r: &Replay) -> Vec<(usize, bool)> {
        r.samples.iter().map(|s| (s.line, s.starts_run)).collect()
    }

    #[test]
    fn a_haas_rapid_doglegs_unless_linear_rapids_is_on() {
        // G00 X100 Y20 from X0 Y0 at Z10, every axis at the same rate: X and Y run together until Y
        // has gone its 20 mm, at X20 Y20; then X alone. Joints are Z, Y, X with G54 at 0.
        let p = program(vec![
            mv(1, NcMotionKind::Rapid, work(G54), xyz(0.0, 0.0, 10.0), None),
            mv(2, NcMotionKind::Rapid, work(G54), xyz(100.0, 20.0, 10.0), None),
        ]);
        let o = opts(vec![(G54, [0.0; 3])], 0.0);
        let r = run(&p, &vertical(), &o);
        let j: Vec<Vec<f64>> = r.samples.iter().map(|s| s.joints.clone()).collect();
        assert!(close(&j[1], &[10.0, 20.0, 20.0]) && close(&j[2], &[10.0, 20.0, 100.0]), "{j:?}");
        assert!(r.samples[1..].iter().all(|s| s.rapid && s.straight && s.line == 2));
        // Setting 335 on: straight from end to end.
        let mut m = vertical();
        m.rapid = solidcraft_cam_model::RapidMode::Linear;
        let r = run(&p, &m, &o);
        assert_eq!(r.samples.len(), 2);
        assert!(close(&r.samples[1].joints, &[10.0, 20.0, 100.0]));
        // Three axes, three ways (5, 20, 100): a bend at 5 and at 20, and a feed never bends.
        let p3 = program(vec![
            mv(1, NcMotionKind::Rapid, work(G54), xyz(0.0, 0.0, 10.0), None),
            mv(2, NcMotionKind::Rapid, work(G54), xyz(100.0, -20.0, 5.0), None),
        ]);
        let j: Vec<Vec<f64>> = run(&p3, &vertical(), &o).samples.iter().map(|s| s.joints.clone()).collect();
        assert!(close(&j[1], &[5.0, -5.0, 5.0]) && close(&j[2], &[5.0, -20.0, 20.0]) && close(&j[3], &[5.0, -20.0, 100.0]), "{j:?}");
        let feed = program(vec![
            mv(1, NcMotionKind::Rapid, work(G54), xyz(0.0, 0.0, 10.0), None),
            mv(2, NcMotionKind::Linear, work(G54), xyz(100.0, 20.0, 10.0), None),
        ]);
        assert_eq!(run(&feed, &vertical(), &o).samples.len(), 2);
    }

    #[test]
    fn a_rapid_that_turns_the_table_with_other_axes_is_left_for_every_order() {
        // No rotary rapid rate is known: one step, checked for every order the axes could run in.
        let p = program(vec![
            mv(1, NcMotionKind::Rapid, work(G54), with_bc(xyz(0.0, 0.0, 10.0), 0.0, 0.0), None),
            mv(2, NcMotionKind::Rapid, work(G54), with_bc(xyz(50.0, 0.0, 10.0), 0.0, FRAC_PI_2), None),
            mv(3, NcMotionKind::Rapid, work(G54), with_bc(xyz(50.0, 0.0, 10.0), 0.0, PI), None),
        ]);
        let r = run(&p, &umc(), &opts(vec![(G54, [-300.0, -200.0, -400.0])], 0.0));
        assert_eq!(r.samples.len(), 3);
        assert!(!r.samples[1].straight && r.samples[2].straight, "C alone runs straight");
    }

    #[test]
    fn a_stretch_not_checked_breaks_the_run_so_nothing_is_swept_across_it() {
        // Engraved text between two far-apart points: the sample after it starts a new run.
        let mut engrave = mv(
            2,
            NcMotionKind::Engrave { start: [0.0, 0.0, 2.0], depth: -0.1, retract: 2.0 },
            work(G54),
            NcAxes { z: Some(2.0), ..NcAxes::default() },
            Some(1),
        );
        engrave.unknown = vec!['X', 'Y'];
        let p = NcReadBack {
            motions: vec![
                mv(1, NcMotionKind::Linear, work(G54), xyz(0.0, 0.0, 2.0), Some(1)),
                engrave,
                mv(3, NcMotionKind::Linear, work(G54), xyz(300.0, 200.0, 2.0), Some(1)),
            ],
            findings: vec![NcFinding::NotFollowed { line: 2, what: "G47 engraving".into() }],
            resolution: 0.0,
            sections: Vec::new(),
        };
        let r = run(&p, &vertical(), &opts(vec![(G54, [-400.0, -300.0, -300.0])], 100.0));
        assert_eq!(lines_and_runs(&r), vec![(1, true), (3, true)]);
        assert!(r.not_checked.iter().any(|n| n.from == 2));
        // A typed line the reader could not read, between two moves, breaks it too; a missing
        // offset on a line between does as well.
        let p = NcReadBack {
            motions: vec![
                mv(1, NcMotionKind::Linear, work(G54), xyz(0.0, 0.0, 2.0), Some(1)),
                mv(3, NcMotionKind::Linear, work(G54), xyz(5.0, 0.0, 2.0), Some(1)),
            ],
            findings: vec![NcFinding::Unread { line: 2, text: "G12 I0.5 D1".into(), why: "not known".into() }],
            resolution: 0.0,
            sections: Vec::new(),
        };
        assert_eq!(lines_and_runs(&run(&p, &vertical(), &opts(vec![(G54, [-400.0, -300.0, -300.0])], 100.0))), vec![(1, true), (3, true)]);
        let p = program(vec![
            mv(1, NcMotionKind::Linear, work(G54), xyz(0.0, 0.0, 2.0), Some(1)),
            mv(2, NcMotionKind::Linear, work(G55), xyz(0.0, 0.0, 2.0), Some(1)),
            mv(3, NcMotionKind::Linear, work(G54), xyz(5.0, 0.0, 2.0), Some(1)),
            mv(4, NcMotionKind::Linear, work(G54), xyz(6.0, 0.0, 2.0), Some(1)),
        ]);
        assert_eq!(
            lines_and_runs(&run(&p, &vertical(), &opts(vec![(G54, [-400.0, -300.0, -300.0])], 100.0))),
            vec![(1, true), (3, true), (4, false)]
        );
        // check_path never sweeps into a sample that starts a run (scene's own test).
    }
}
