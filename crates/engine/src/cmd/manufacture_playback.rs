//! Simulation playback for the view: one setup's operations as motion in time, the tool where it
//! is at a moment and the stock as cut up to it (George, 2026-12-07: he expects "simulation" to
//! show the tool moving and the stock being cut). cam-sim's `playback` does the cutting; this
//! gathers the setup's toolpaths and tools from the session and turns the answers into things to
//! draw.
//!
//! A picture only: the closest stock (cam-sim's `Centre` model), never used to decide anything,
//! and a playback with nothing odd in it is not a passed check (Simulate's report is). Building
//! the [`Player`] and asking it for a stock are slow, so the window does both on a thread of
//! its own; the pose and the tool's outline are cheap.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};

use cad_geom::det::DetMath;

use solidcraft_cam_sim::machine::{MachineAt, machine_at, nominal_offset, tool_lengths};
use solidcraft_cam_sim::process::{ProcessOptions, wcs_frame};
use solidcraft_cam_sim::{Piece, Playback, PlaybackOptions, PlayedPose, SimError, ToolPart};
use solidcraft_doc::manufacture::model::{Machine, Toolpath, Vec3};
use solidcraft_math::Rigid3;

use super::manufacture_part_check::{Runs, post_visit};
use super::manufacture_stock_view::{STOPPED, ShownStock, Toolpaths, gather, joined, moved_stock, shown};
use super::manufacture_toolpath::{Frame, ShownRole, piece_role};
use crate::Session;

/// The most triangles a played stock is drawn with: fewer than a still stock's, because it is
/// made again many times a second.
pub const MAX_PLAYED_TRIANGLES: usize = 120_000;

/// About the most triangles one column of a played stock's mesh takes: a top of its own height
/// and its share of the walls to its neighbours.
const TRIANGLES_PER_COLUMN: f64 = 6.0;

/// The speed rapids are played at when the setup's machine gives none, mm/min (about 800 ipm).
const RAPID_RATE: f64 = 20_000.0;

/// How many straight pieces stand for a ball's quarter circle in the tool's outline.
const BALL_STEPS: usize = 8;

/// One operation of the played setup.
#[derive(Clone, Debug, PartialEq)]
pub struct PlayerOp {
    /// The operation's id and its name as the list shows it.
    pub id: String,
    pub name: String,
    /// The tool's number and description.
    pub tool: String,
    /// When it starts and ends, seconds from the setup's start.
    pub start: f64,
    pub end: f64,
}

/// A live operation of the setup that is not played (no toolpath, no tool, or one that could
/// not be followed), and where on the setup's clock it would have come.
#[derive(Clone, Debug, PartialEq)]
pub struct SkippedOp {
    /// The operation's id and its name as the list shows it.
    pub id: String,
    pub name: String,
    /// The end of the last played operation before it, seconds; 0 when none is.
    pub at: f64,
}

/// A tool's shape to draw: for each part, its profile as (height above the tip, radius) points,
/// tip first, mm. Turned about the tool's axis it is the tool.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ToolOutline {
    pub flutes: Vec<[f64; 2]>,
    pub shank: Vec<[f64; 2]>,
    pub holder: Vec<[f64; 2]>,
}

/// Moves of one kind just behind the tool ([`Player::tail`]), in design coordinates.
#[derive(Clone, Debug, PartialEq)]
pub struct TailPiece {
    /// The kind they are drawn as, the same as the whole toolpath draws them.
    pub role: ShownRole,
    /// Drawn dashed.
    pub rapid: bool,
    /// mm/min; 0 for a rapid.
    pub feed: f64,
    pub points: Vec<Vec3>,
}

/// Getting a setup ready to play, on any thread.
pub struct PlaybackJob {
    session: Session,
    setup: String,
}

/// Starts the playback of `setup`: refused at once when there is no such setup or it has no
/// operation to play.
///
/// # Errors
/// A setup that is not in the program, or one whose operations are all suppressed or missing.
pub fn begin_playback(s: &Session, setup: &str) -> Result<PlaybackJob, String> {
    let found = s.doc.manufacture.setups.iter().find(|x| x.id == setup).ok_or_else(|| format!("no setup {setup:?}"))?;
    if !found.operations.iter().any(|o| !o.suppressed) {
        return Err("this setup has no toolpath to play".into());
    }
    Ok(PlaybackJob { session: s.scratch(), setup: setup.to_string() })
}

impl PlaybackJob {
    /// The setup it is for.
    pub fn setup(&self) -> &str {
        &self.setup
    }

    /// Reads the setup for playing; `stop` is asked between operations and while cutting.
    ///
    /// # Errors
    /// Stopped ([`STOPPED`]), a stock that cannot be made, or a setup none of whose operations
    /// has a toolpath (it says which).
    pub fn build(self, stop: &AtomicBool) -> Result<Player, String> {
        let cancel = || stop.load(Ordering::Relaxed);
        let s = &self.session;
        let st = s.world_state().map_err(|e| e.to_string())?;
        let mfg = &s.doc.manufacture;
        let si = mfg.setups.iter().position(|x| x.id == self.setup).ok_or_else(|| format!("no setup {:?}", self.setup))?;
        let gathered = gather(s, &st, si, None, Toolpaths::Made, &cancel)?;
        let (runs, bodies) = (gathered.runs(), gathered.bodies());
        let mut notes = gathered.notes.clone();
        if runs.last().is_none_or(|r| r.operations.is_empty()) {
            return Err(match notes.first() {
                Some(first) => format!("nothing to play: {first}"),
                None => "nothing to play: no toolpath in this setup is generated".into(),
            });
        }
        // At the machine's own rapid rate the timeline reads what the toolpaths' rows say.
        let rapid_rate = super::manufacture_toolpath::rapid_rate(mfg, &self.setup).unwrap_or(RAPID_RATE);
        let mut cell = None;
        // A stock too fine to draw many times a second is read again on a grid twice as coarse,
        // twice at most; the grid then stays the same for the whole playback.
        for _ in 0..3 {
            let options = PlaybackOptions { process: ProcessOptions { cell, ..ProcessOptions::default() }, rapid_rate, ..PlaybackOptions::default() };
            let Some(playback) = Playback::build(&runs, &bodies, &options, &cancel).map_err(|e| e.to_string())? else {
                return Err(STOPPED.into());
            };
            let Some(end) = playback.stock_at(playback.duration(), &cancel) else { return Err(STOPPED.into()) };
            let used = end.dexels.cell();
            match end.solid_mesh(MAX_PLAYED_TRIANGLES) {
                Ok(_) => {}
                Err(SimError::TooMuchWork(_)) => {
                    // Straight to a grid the mesh fits whatever was cut (a 3D-finished top gives
                    // each column about six triangles: its top and its share of the walls), so
                    // the setup is cut at most once more instead of twice (George, 2026-12-09:
                    // "why does the simulation take so long").
                    let (nx, ny) = end.dexels.dims();
                    let fits = used * (TRIANGLES_PER_COLUMN * (nx * ny) as f64 / MAX_PLAYED_TRIANGLES as f64).sqrt();
                    cell = Some((used * 2.0).max(fits));
                    continue;
                }
                Err(e) => return Err(e.to_string()),
            }
            notes.extend(playback.notes().iter().map(|n| name_in(n, mfg)));
            let ops: Vec<PlayerOp> = playback
                .operations()
                .iter()
                .map(|o| {
                    let found = mfg.find_operation(&o.operation).and_then(|(a, b)| mfg.setups.get(a)?.operations.get(b));
                    let tool = found
                        .and_then(|x| mfg.tool(&x.tool))
                        .map_or(String::new(), |t| format!("T{} {}", t.number, t.description).trim().to_string());
                    PlayerOp {
                        id: o.operation.clone(),
                        name: found.map_or(o.operation.clone(), |x| x.name.clone()),
                        tool,
                        start: o.start,
                        end: o.end,
                    }
                })
                .collect();
            let Some(setup) = mfg.setups.get(si) else { return Err(format!("no setup {:?}", self.setup)) };
            // Several parts per run (plan #608): every vise's copy, in the order the post cuts them.
            let setup = &solidcraft_doc::manufacture::setup_for_readers(&mfg.setups, setup);
            let copies = Copies::of(s, &st, setup, &playback, &ops, &mut notes);
            let ops = match &copies {
                Some(c) => c.operations(&ops),
                None => ops,
            };
            let skipped = skipped(&setup.operations, &ops);
            let machine = played_machine(mfg, setup, &ops, copies.as_ref(), &mut notes);
            let roles = runs.last().map_or(&[][..], |r| &r.operations).iter().map(|o| (o.toolpath.operation.clone(), roles_of(o.toolpath))).collect();
            return Ok(Player { playback, ops, skipped, notes, cell: used, machine, copies, roles });
        }
        Err("the stock has too much detail to play".into())
    }
}

/// What each move of each played toolpath is for, by the operation's id.
type Roles = HashMap<String, Vec<ShownRole>>;

/// What each move of `t` is for, as the drawn toolpath has it.
fn roles_of(t: &Toolpath) -> Vec<ShownRole> {
    let from = t.moves.first().into_iter().chain(&t.moves);
    t.moves.iter().zip(from).map(|(m, before)| piece_role(m, false, before.to)).collect()
}

/// What it takes to draw the setup's machine moving: the machine, the setup's WCS in the design,
/// where its work offset sits on the machine, and each played operation's tool length.
struct PlayedMachine {
    machine: Machine,
    /// Per run (one when the setup is cut in one place): its WCS in the design and where its
    /// work offset sits on the machine.
    places: Vec<(Rigid3, Vec3)>,
    /// Per played operation, gauge line to tip, mm (0 when the tool's length is not known).
    lengths: Vec<f64>,
}

/// The setup's machine for drawing, when it names one whose bodies can be placed. A setup that
/// does not say where its offset sits is drawn with the offset at a made-up place, and a note
/// says so; a tool whose length is not known is drawn at 0 and named.
fn played_machine(
    mfg: &solidcraft_doc::manufacture::Manufacture,
    setup: &solidcraft_doc::manufacture::model::Setup,
    ops: &[PlayerOp],
    copies: Option<&Copies>,
    notes: &mut Vec<String>,
) -> Option<PlayedMachine> {
    let id = setup.machine.as_deref()?;
    let Some(machine) = mfg.machines.iter().find(|m| m.id == id) else {
        notes.push(format!("The machine is not drawn: the setup's machine ({id}) is not in this job"));
        return None;
    };
    if machine.models.is_empty() {
        notes.push(format!("The {} is not drawn: it has no shapes yet", machine.name));
        return None;
    }
    let Ok(wcs) = wcs_frame(&setup.wcs) else {
        notes.push(format!("The {} is not drawn: the setup's X and Z directions are not square to each other", machine.name));
        return None;
    };
    let offset = match &setup.offset_place {
        Some(p) => p.at,
        None => {
            notes.push(format!(
                "The {} is drawn with the work offset at a made-up place: type where it sits in the setup to see the machine where it will be",
                machine.name
            ));
            nominal_offset(machine)
        }
    };
    // Each copy runs the same program in its own offset: its WCS is the holder's moved by its
    // motion, and its offset sits where the setup says, else the holder's moved the same way
    // (the WCS axes taken as the machine's, as on a vertical), said as made up.
    let mut places = vec![(wcs, offset)];
    if let Some(c) = copies {
        places.clear();
        for run in &c.runs {
            let moved =
                solidcraft_doc::manufacture::model::Wcs { origin: run.wcs.origin, x_axis: run.wcs.x, z_axis: run.wcs.z, offset: setup.wcs.offset };
            let Ok(at) = wcs_frame(&moved) else { continue };
            let place = match setup.run_on.iter().find(|r| r.use_id == run.id && !run.id.is_empty()).and_then(|r| r.offset_place.as_ref()) {
                Some(p) => p.at,
                None if places.is_empty() => offset,
                None => {
                    let d = run.motion.origin;
                    notes.push(format!(
                        "The {} is drawn with the work offset of the copy in {} at a made-up place: type where it sits to see the machine where it will be",
                        machine.name, run.name
                    ));
                    [offset[0] + d[0], offset[1] + d[1], offset[2] + d[2]]
                }
            };
            places.push((at, place));
        }
    }
    let (known, _) = tool_lengths(&mfg.tools);
    let mut lengths = Vec::with_capacity(ops.len());
    for o in ops {
        let number =
            mfg.find_operation(&o.id).and_then(|(a, b)| mfg.setups.get(a)?.operations.get(b)).and_then(|x| mfg.tool(&x.tool)).map(|t| t.number);
        let length = number.and_then(|n| known.iter().find(|(h, _)| *h == n)).map(|(_, l)| *l);
        if length.is_none() {
            notes.push(format!("'{}': the tool's length is not known, so the machine is drawn as if it were 0", o.name));
        }
        lengths.push(length.unwrap_or(0.0));
    }
    Some(PlayedMachine { machine: machine.clone(), places, lengths })
}

/// The live operations of a setup that are not among the played ones, each at the end of the
/// last played operation before it in the setup's order.
fn skipped(all: &[solidcraft_doc::manufacture::model::Operation], played: &[PlayerOp]) -> Vec<SkippedOp> {
    let mut at = 0.0;
    let mut out = Vec::new();
    for o in all.iter().filter(|o| !o.suppressed) {
        // Its last visit, when it is played in several vises.
        match played.iter().rev().find(|p| p.id == o.id) {
            Some(p) => at = p.end,
            None => out.push(SkippedOp { id: o.id.clone(), name: o.name.clone(), at }),
        }
    }
    out
}

/// A cam-sim note, which starts with an operation's id, with the operation's name instead.
fn name_in(note: &str, mfg: &solidcraft_doc::manufacture::Manufacture) -> String {
    let Some((id, rest)) = note.split_once(": ") else { return note.to_string() };
    match mfg.find_operation(id).and_then(|(a, b)| mfg.setups.get(a)?.operations.get(b)) {
        Some(op) if super::manufacture_toolpath::is_probing(op) => format!("'{}': the probe's moves are not shown, and they cut nothing", op.name),
        Some(op) => format!("'{}': {rest}", op.name),
        None => note.to_string(),
    }
}

/// A setup ready to play. Owns all it needs, so it can be handed between threads.
pub struct Player {
    playback: Playback,
    ops: Vec<PlayerOp>,
    skipped: Vec<SkippedOp>,
    notes: Vec<String>,
    cell: f64,
    machine: Option<PlayedMachine>,
    roles: Roles,
    /// Every vise's copy, when the setup is cut in more than one (plan #608).
    copies: Option<Copies>,
}

impl Player {
    /// The setup's length on the display clock, seconds.
    #[must_use]
    pub fn duration(&self) -> f64 {
        self.copies.as_ref().map_or_else(|| self.playback.duration(), |c| c.duration)
    }

    /// The operations played, in order.
    #[must_use]
    pub fn operations(&self) -> &[PlayerOp] {
        &self.ops
    }

    /// The setup's live operations that are not played, in the setup's order. Each is also
    /// explained in [`Player::notes`].
    #[must_use]
    pub fn skipped(&self) -> &[SkippedOp] {
        &self.skipped
    }

    /// What is left out of the playback, in shop words.
    #[must_use]
    pub fn notes(&self) -> &[String] {
        &self.notes
    }

    /// When move `move_index` of operation `operation` starts, seconds (where a problem found at
    /// that move is marked); `None` when the operation is not played. See [`Playback::time_of`].
    #[must_use]
    pub fn time_of(&self, operation: &str, move_index: usize) -> Option<f64> {
        let t = self.playback.time_of(operation, move_index)?;
        match &self.copies {
            Some(c) => c.time_of(&self.playback, operation, t),
            None => Some(t),
        }
    }

    /// One toolpath move on (`forward`) or back from `t`: the time to show next. See
    /// [`Playback::step`].
    #[must_use]
    pub fn step(&self, t: f64, forward: bool) -> f64 {
        match &self.copies {
            Some(c) => c.step(&self.playback, t, forward),
            None => self.playback.step(t, forward),
        }
    }

    /// Where the tool is at `t` seconds (any number: it is brought into the playback), in design
    /// coordinates. Cheap.
    #[must_use]
    pub fn pose(&self, t: f64) -> Option<PlayedPose> {
        let Some(c) = &self.copies else { return self.playback.pose_at(t) };
        let (v, local) = c.at(t)?;
        let visit = c.visits.get(v)?;
        let run = c.runs.get(visit.run)?;
        let played = self.playback.pose_at(local)?;
        let mut tip = c.moved(run, [played.pose.tip.x, played.pose.tip.y, played.pose.tip.z]);
        // On the way into the vise: along the move, at the rapid rate.
        let moving = c.moving(t);
        if let Some(at) = moving.and_then(|(v, f)| c.along(v, f)) {
            tip = at;
        }
        let axis = run.wcs.dir_out(c.wcs.dir_in([played.pose.axis.x, played.pose.axis.y, played.pose.axis.z]));
        let pose = solidcraft_cam_sim::Pose {
            tip: solidcraft_math::Vec3::new(tip[0], tip[1], tip[2]),
            axis: solidcraft_math::Vec3::new(axis[0], axis[1], axis[2]),
            ..played.pose
        };
        match moving {
            Some(_) => Some(PlayedPose { operation: v, pose: solidcraft_cam_sim::Pose { rapid: true, ..pose }, feed: 0.0 }),
            None => Some(PlayedPose { operation: v, pose, ..played }),
        }
    }

    /// The toolpath just behind the tool at `t`, oldest first, ending at the tip: `seconds` of the
    /// clock, but at least `least` and at most `most` mm of travel, and only of the operation being
    /// run. Cheap.
    #[must_use]
    pub fn tail(&self, t: f64, seconds: f64, least: f64, most: f64) -> Vec<TailPiece> {
        // In the vise the tool is in; on the way into one, the move there.
        let copy = self.copies.as_ref().and_then(|c| c.at(t).map(|(v, local)| (c, v, local)));
        if let Some(c) = &self.copies
            && let Some((v, f)) = c.moving(t)
        {
            let far = (seconds * RAPID_RATE / 60.0).max(least).min(most);
            let points = c.behind(v, f, far);
            return if points.len() < 2 { Vec::new() } else { vec![TailPiece { role: ShownRole::Rapid, rapid: true, feed: 0.0, points }] };
        }
        let spans = self.playback.tail_at(copy.map_or(t, |(_, _, local)| local), seconds, least, most);
        let run = copy.and_then(|(c, v, _)| c.visits.get(v).and_then(|x| c.runs.get(x.run)).map(|r| (c, r)));
        let placed = |p: solidcraft_math::Vec3| -> Vec3 {
            match run {
                Some((c, r)) => c.moved(r, [p.x, p.y, p.z]),
                None => p.into(),
            }
        };
        let roles = self.operation(t).and_then(|o| self.roles.get(&o.id));
        let mut out: Vec<TailPiece> = Vec::new();
        for s in &spans {
            let role = match roles.and_then(|r| r.get(s.move_index)) {
                // A cycle's moves to and from its R plane stay the cycle's.
                Some(r) if !s.rapid || matches!(r, ShownRole::Cycle | ShownRole::Probe) => *r,
                None if !s.rapid => ShownRole::Cut,
                _ => ShownRole::Rapid,
            };
            match out.last_mut() {
                Some(p) if (p.role, p.rapid, p.feed) == (role, s.rapid, s.feed) => p.points.push(placed(s.to)),
                _ => out.push(TailPiece { role, rapid: s.rapid, feed: s.feed, points: vec![placed(s.from), placed(s.to)] }),
            }
        }
        out
    }

    /// The operation being run at `t`.
    #[must_use]
    pub fn operation(&self, t: f64) -> Option<&PlayerOp> {
        self.ops.get(self.pose(t)?.operation)
    }

    /// The shape of the tool in the spindle at `t`. Cheap.
    #[must_use]
    pub fn tool(&self, t: f64) -> Option<ToolOutline> {
        let local = match &self.copies {
            Some(c) => c.at(t)?.1,
            None => t,
        };
        let cutter = self.playback.tool_at(local)?;
        let mut out = ToolOutline::default();
        for (part, piece) in cutter.pieces() {
            let into = match part {
                ToolPart::Flutes => &mut out.flutes,
                ToolPart::Shank => &mut out.shank,
                ToolPart::Holder => &mut out.holder,
            };
            let (h0, h1) = piece.h_range();
            let steps = if matches!(piece, Piece::Sphere { .. }) { BALL_STEPS } else { 1 };
            for k in 0..=steps {
                let h = h0 + (h1 - h0) * k as f64 / steps as f64;
                let p = [h, piece.radius_at(h)];
                if into.last() != Some(&p) {
                    into.push(p);
                }
            }
        }
        Some(out)
    }

    /// The setup's machine around the part at `t` (design coordinates), placed the way the
    /// control would place it under TCPC; `previous` is the joints of the moment drawn before,
    /// so the table keeps its turn and C keeps counting. `None` when the setup names no machine
    /// with bodies. Cheap.
    ///
    /// # Errors
    /// A pose the machine cannot take (a tilted tool on a 3-axis machine), said in words.
    pub fn machine(&self, t: f64, previous: Option<&[f64]>) -> Option<Result<MachineAt, String>> {
        let m = self.machine.as_ref()?;
        let pose = self.pose(t)?;
        let length = m.lengths.get(pose.operation).copied().unwrap_or(0.0);
        let run = self.copies.as_ref().and_then(|c| c.visits.get(pose.operation)).map_or(0, |v| v.run);
        let (wcs, offset) = m.places.get(run).or(m.places.first())?;
        Some(machine_at(&m.machine, wcs, *offset, length, pose.pose.tip, pose.pose.axis, previous))
    }

    /// The stock as cut up to `t`, ready to draw; `stop` is asked while
    /// cutting. Slow: for a thread of its own.
    ///
    /// # Errors
    /// Stopped ([`STOPPED`]), or a stock that at this moment has too much detail to draw.
    pub fn stock(&self, t: f64, stop: &AtomicBool) -> Result<ShownStock, String> {
        let cancel = || stop.load(Ordering::Relaxed);
        let operation = self.operation(t).map_or(String::new(), |o| o.id.clone());
        let Some(c) = &self.copies else {
            let Some(stock) = self.playback.stock_at(t, &cancel) else { return Err(STOPPED.into()) };
            // Half cut, a stock can have more faces than at its end: it is given twice the room.
            let picture = stock.picture(MAX_PLAYED_TRIANGLES * 2).map_err(|e| e.to_string())?;
            return Ok(shown(&operation, picture, self.cell, Vec::new()));
        };
        // Each copy as far as the program has cut it at `t`: the holding vise's stock at that
        // point of its own program, moved into the copy's vise. Copies as far along share one cut.
        let progress = c.progress(t);
        let mut out: Option<ShownStock> = None;
        let mut cut: Vec<(f64, ShownStock)> = Vec::new();
        for (r, run) in c.runs.iter().enumerate() {
            let at = progress.get(r).copied().unwrap_or(0.0);
            if !cut.iter().any(|(p, _)| *p == at) {
                let Some(stock) = self.playback.stock_at(at, &cancel) else { return Err(STOPPED.into()) };
                let picture = stock.picture(MAX_PLAYED_TRIANGLES * 2).map_err(|e| e.to_string())?;
                cut.push((at, shown(&operation, picture, self.cell, Vec::new())));
            }
            let Some((_, one)) = cut.iter().find(|(p, _)| *p == at) else { continue };
            let moved = c.moved_stock(run, one);
            out = Some(match out {
                None => moved,
                Some(all) => joined(all, &moved),
            });
        }
        out.ok_or_else(|| "nothing to show".to_string())
    }
}

/// One vise's copy in a setup cut in several (plan #608).
struct CopyRun {
    /// Its shop name ("vise-2 (G55)") and its vise's use id.
    name: String,
    id: String,
    /// Its motion from the holding vise's copy, in the WCS, and the WCS it runs in, in the design.
    motion: Frame,
    wcs: Frame,
}

/// One visit of the posted order: a played operation in one run, on two clocks.
struct CopyVisit {
    /// The played operation (an index into [`Playback::operations`]) and the run.
    op: usize,
    run: usize,
    /// Its stretch of the holding vise's playback (from the end of the operation before, so the
    /// tool change comes with it), and when it starts on the whole clock, seconds.
    from: f64,
    to: f64,
    at: f64,
    /// The move into this run's vise from the visit before, when that was in another vise:
    /// straight up, across and down over the top of every copy (design coordinates), and how
    /// long it takes at the rapid rate, seconds. It comes first, from `at`.
    path: [[f64; 3]; 4],
    link: f64,
}

impl CopyVisit {
    /// When its cutting stretch starts on the whole clock, after the move into its vise.
    fn start(&self) -> f64 {
        self.at + self.link
    }
}

/// Every copy of a setup cut in several vises, played in the order the post cuts them (cam-model
/// `run_visits`, by tool in snake order or by part): the holding vise's playback, each operation
/// played again in each run with the tool moved by the run's motion, and each copy's stock as far
/// as its own program has come. A Manual NC entry is never played, so it moves nothing (Verify
/// Vera on #628). A vise left out of the runs is never played or drawn.
struct Copies {
    wcs: Frame,
    runs: Vec<CopyRun>,
    visits: Vec<CopyVisit>,
    duration: f64,
}

impl Copies {
    /// The copies of `setup` (as readers take it), `None` when it is cut in one place.
    fn of(
        s: &Session,
        st: &solidcraft_doc::ModelState,
        setup: &solidcraft_doc::manufacture::model::Setup,
        playback: &Playback,
        played: &[PlayerOp],
        notes: &mut Vec<String>,
    ) -> Option<Copies> {
        use solidcraft_doc::manufacture::model::Visit;
        if setup.runs().len() < 2 {
            return None;
        }
        let wcs = Frame::of_wcs(&setup.wcs).ok()?;
        let placed = Runs::of(s, setup, &mut Vec::new());
        // A copy whose vise could not be placed is not played: said, never quietly dropped.
        notes.extend(placed.unplaced().iter().map(|n| format!("The copy in {n} is not played: its vise could not be placed")));
        let runs: Vec<CopyRun> = placed
            .placed()
            .map(|(name, id, m)| CopyRun {
                name: name.to_string(),
                id: id.to_string(),
                motion: *m,
                wcs: Frame { origin: wcs.point_out(m.origin), x: wcs.dir_out(m.x), y: wcs.dir_out(m.y), z: wcs.dir_out(m.z) },
            })
            .collect();
        if runs.len() < 2 {
            return None;
        }
        // How high the moves between vises go, WCS Z: over every pass in every copy and every
        // copy's stock, as Simulate's check takes them (`Runs::link_height`).
        let tips: Vec<[f64; 3]> = playback.tip_path().iter().map(|p| wcs.point_in([p.x, p.y, p.z])).collect();
        let top = placed.link_height(tips.iter().copied());
        let ops = playback.operations();
        // The post goes up to machine Z home (G53 Z0.) between vises (Paul on #624): where the
        // holding offset's place and the tool's length are known, played there, the WCS Z
        // taken as the machine's (a vertical); else over the top as the check takes it, said
        // (Verify Vera on #640).
        let mfg = &s.doc.manufacture;
        let home = |op: usize| -> Option<f64> {
            let place = setup.offset_place.as_ref()?.at[2];
            let length = tool_length(mfg, &ops.get(op)?.operation)?;
            Some(-(place + length))
        };
        let mut at_home = true;
        // The post's own order (one rule with the post and the check, Verify Vera on #636): every
        // live operation as the post takes it, a cutting one played where it was played.
        let slots: Vec<(Visit, Option<usize>)> = setup
            .operations
            .iter()
            .filter(|o| !o.suppressed)
            .map(|o| {
                let t = super::manufacture_toolpath::toolpath_of(s, st, &o.id).ok().map(|(t, _, _)| t);
                match (post_visit(mfg, t.as_deref()), ops.iter().position(|p| p.operation == o.id)) {
                    (Visit::Cuts, Some(i)) => (Visit::Cuts, Some(i)),
                    (Visit::Cuts, None) => (Visit::LeftOut, None),
                    (kind, _) => (kind, None),
                }
            })
            .collect();
        let kinds: Vec<Visit> = slots.iter().map(|(k, _)| *k).collect();
        // Over every run the post cuts (an unplaced copy still turns the snake), then only the
        // copies placed, each marked when the cutting visit before it was to an unplaced copy:
        // no move is drawn into it then, since the program never goes straight past that copy
        // (Verify Vera on #631 and #641).
        let (order, after_gap) = played_order(&placed.visits(&kinds, setup.run_order), &slots);
        let tool = |op: usize| played.get(op).map(|p| p.tool.as_str());
        let mut visits: Vec<CopyVisit> = Vec::new();
        let mut at = 0.0;
        for (k, &(op, run)) in order.iter().enumerate() {
            let Some(o) = ops.get(op) else { continue };
            // The stretch before the operation (its tool change) only where the program changes
            // tools: under by tool the next vise goes on with the same one (Verify Vera on #636).
            let from = match k.checked_sub(1).and_then(|p| order.get(p)) {
                None => 0.0,
                Some(&(before, _)) if tool(before) == tool(op) => o.start,
                Some(_) => op.checked_sub(1).and_then(|p| ops.get(p)).map_or(0.0, |p| p.end),
            };
            let last = k + 1 == order.len() && op + 1 == ops.len();
            let to = if last { playback.duration() } else { o.end };
            // Into another vise: up to the height Simulate's check went over at, across, down.
            let (path, link) = match visits.last() {
                Some(prev) if prev.run != run && !after_gap.get(k).copied().unwrap_or(false) => {
                    let tip = |local: f64, r: usize| -> Option<[f64; 3]> {
                        let p = playback.pose_at(local)?.pose.tip;
                        Some(runs.get(r)?.wcs.point_out(wcs.point_in([p.x, p.y, p.z])))
                    };
                    let (up, down) = match (home(prev.op), home(op)) {
                        (Some(u), Some(d)) => (u, d),
                        _ => {
                            at_home = false;
                            (top, top)
                        }
                    };
                    match (tip(prev.to, prev.run), tip(from, run)) {
                        (Some(a), Some(b)) => link_path(&wcs, a, b, up, down),
                        _ => ([[0.0; 3]; 4], 0.0),
                    }
                }
                _ => ([[0.0; 3]; 4], 0.0),
            };
            visits.push(CopyVisit { op, run, from, to, at, path, link });
            at += link + (to - from).max(0.0);
        }
        if visits.is_empty() {
            return None;
        }
        if !at_home {
            let place =
                if setup.offset_place.is_none() { "the holding vise's work offset place is not typed" } else { "a tool's length is not known" };
            notes.push(format!(
                "The moves between vises are played going over at {} on the work Z, just over every stock and pass: {place}, and the program goes higher, to machine Z home (G53 Z0.)",
                super::manufacture_output::length_words(top, super::manufacture_output::display_units(s))
            ));
        }
        Some(Copies { wcs, runs, visits, duration: at })
    }

    /// The visit whose move into its vise is under way at `t`, and how far along it is (0 to 1).
    fn moving(&self, t: f64) -> Option<(usize, f64)> {
        let t = if t.is_finite() { t.clamp(0.0, self.duration) } else { 0.0 };
        let v = self.visits.partition_point(|x| x.at <= t).checked_sub(1)?;
        let visit = self.visits.get(v)?;
        (visit.link > 0.0 && t < visit.start()).then(|| (v, ((t - visit.at) / visit.link).clamp(0.0, 1.0)))
    }

    /// Where the tool is a share `f` of the way along visit `v`'s move into its vise.
    fn along(&self, v: usize, f: f64) -> Option<[f64; 3]> {
        let path = self.visits.get(v)?.path;
        let len = |a: [f64; 3], b: [f64; 3]| (b[0] - a[0]).det_hypot(b[1] - a[1]).det_hypot(b[2] - a[2]);
        let total: f64 = path.windows(2).map(|w| len(w[0], w[1])).sum();
        let mut left = f * total;
        for w in path.windows(2) {
            let l = len(w[0], w[1]);
            if left <= l && l > 0.0 {
                let k = left / l;
                return Some([w[0][0] + (w[1][0] - w[0][0]) * k, w[0][1] + (w[1][1] - w[0][1]) * k, w[0][2] + (w[1][2] - w[0][2]) * k]);
            }
            left -= l;
        }
        path.last().copied()
    }

    /// The last `far` mm of visit `v`'s move into its vise up to a share `f` of it, oldest first.
    fn behind(&self, v: usize, f: f64, far: f64) -> Vec<Vec3> {
        let Some(path) = self.visits.get(v).map(|x| x.path) else { return Vec::new() };
        let len = |a: [f64; 3], b: [f64; 3]| (b[0] - a[0]).det_hypot(b[1] - a[1]).det_hypot(b[2] - a[2]);
        let total: f64 = path.windows(2).map(|w| len(w[0], w[1])).sum();
        if !(total > 0.0 && far > 0.0) {
            return Vec::new();
        }
        let (to, from) = (f * total, (f * total - far).max(0.0));
        let mut out: Vec<Vec3> = self.along(v, from / total).into_iter().collect();
        let mut at = 0.0;
        for w in path.windows(2) {
            at += len(w[0], w[1]);
            if at > from && at < to {
                out.push(w[1]);
            }
        }
        out.extend(self.along(v, f));
        out
    }

    /// The played operations, one per visit, named by the run they are cut in.
    fn operations(&self, ops: &[PlayerOp]) -> Vec<PlayerOp> {
        self.visits
            .iter()
            .filter_map(|v| {
                let o = ops.get(v.op)?;
                let run = self.runs.get(v.run)?;
                Some(PlayerOp {
                    name: format!("{} in {}", o.name, run.name),
                    start: v.start() + (o.start - v.from).max(0.0),
                    end: v.start() + (o.end - v.from).max(0.0),
                    ..o.clone()
                })
            })
            .collect()
    }

    /// The visit under way at `t` on the whole clock (any number: brought into it) and the time
    /// on the holding vise's playback it shows.
    fn at(&self, t: f64) -> Option<(usize, f64)> {
        let t = if t.is_finite() { t.clamp(0.0, self.duration) } else { 0.0 };
        let v = self.visits.partition_point(|x| x.at <= t).checked_sub(1)?;
        let visit = self.visits.get(v)?;
        Some((v, (visit.from + (t - visit.start()).max(0.0)).min(visit.to)))
    }

    /// How far each run's own program has come at `t`, on the holding vise's clock: the end of
    /// its last visit done, or where its visit under way is; 0 before its first.
    fn progress(&self, t: f64) -> Vec<f64> {
        let mut out = vec![0.0; self.runs.len()];
        let Some((now, local)) = self.at(t) else { return out };
        for (v, visit) in self.visits.iter().enumerate().take(now + 1) {
            if let Some(p) = out.get_mut(visit.run) {
                *p = if v == now { local } else { visit.to };
            }
        }
        out
    }

    /// A design point of the holding vise's copy where it is in `run`'s.
    fn moved(&self, run: &CopyRun, p: [f64; 3]) -> [f64; 3] {
        run.wcs.point_out(self.wcs.point_in(p))
    }

    /// The holding vise's stock moved into `run`'s vise.
    fn moved_stock(&self, run: &CopyRun, one: &ShownStock) -> ShownStock {
        moved_stock(one, &self.wcs, &run.wcs)
    }

    /// When move `t` (on the holding vise's playback) of `operation` comes in the holding vise's
    /// run, on the whole clock.
    fn time_of(&self, playback: &Playback, operation: &str, t: f64) -> Option<f64> {
        let op = playback.operations().iter().position(|o| o.operation == operation)?;
        let v = self.visits.iter().find(|v| v.op == op && v.run == 0)?;
        Some(v.start() + (t - v.from).clamp(0.0, v.to - v.from))
    }

    /// One move on or back from `t`, on the whole clock: within a visit, the holding vise's
    /// playback's moves; past its end, the next visit's start; before its start, the last move
    /// of the visit before.
    fn step(&self, playback: &Playback, t: f64, forward: bool) -> f64 {
        let same = 1e-9 * self.duration.max(1.0);
        let Some((v, local)) = self.at(t) else { return 0.0 };
        let Some(visit) = self.visits.get(v) else { return 0.0 };
        let asked = if t.is_finite() { t.clamp(0.0, self.duration) } else { 0.0 };
        // On the move into the vise: on, to the cutting's start; back, to the move's start.
        if asked < visit.start() - same {
            if forward {
                return visit.start();
            }
            if asked > visit.at + same {
                return visit.at;
            }
        } else {
            let next = playback.step(local, forward);
            if forward {
                if next < visit.to - same && next > local + same {
                    return visit.start() + (next - visit.from);
                }
                return self.visits.get(v + 1).map_or(self.duration, |x| x.at);
            }
            if next > visit.from + same && next < local - same {
                return visit.start() + (next - visit.from);
            }
            if asked > visit.start() + same {
                return visit.start();
            }
            if visit.link > 0.0 {
                return visit.at;
            }
        }
        match v.checked_sub(1).and_then(|p| self.visits.get(p)) {
            Some(prev) => {
                let back = playback.step(prev.to, false).max(prev.from);
                prev.start() + (back - prev.from)
            }
            None => 0.0,
        }
    }
}

/// The move from `a` to `b` (design coordinates): straight up to WCS Z `up`, across to over `b`
/// at `down` (they differ when the tool changes at Z home, its tip then at another height), and
/// straight down, never lower than either end; and how long it takes at the rapid rate, seconds.
fn link_path(wcs: &Frame, a: [f64; 3], b: [f64; 3], up: f64, down: f64) -> ([[f64; 3]; 4], f64) {
    let (aw, bw) = (wcs.point_in(a), wcs.point_in(b));
    let (ha, hb) = (up.max(aw[2]), down.max(bw[2]));
    let path = [a, wcs.point_out([aw[0], aw[1], ha]), wcs.point_out([bw[0], bw[1], hb]), b];
    let length = (ha - aw[2]) + (bw[0] - aw[0]).det_hypot(bw[1] - aw[1]).det_hypot(hb - ha) + (hb - bw[2]);
    (path, length / RAPID_RATE * 60.0)
}

/// The post's order of cutting visits (`visits`: slot, placed run or `None` for an unplaced
/// copy) as (played operation, placed run), and for each whether the cutting visit before it
/// was to an unplaced copy, so no move is drawn into it (Verify Vera on #641).
fn played_order(
    visits: &[(usize, Option<usize>)],
    slots: &[(solidcraft_doc::manufacture::model::Visit, Option<usize>)],
) -> (Vec<(usize, usize)>, Vec<bool>) {
    let (mut order, mut after_gap, mut gap) = (Vec::new(), Vec::new(), false);
    for &(j, r) in visits {
        let Some(op) = slots.get(j).and_then(|(_, i)| *i) else { continue };
        match r {
            Some(r) => {
                order.push((op, r));
                after_gap.push(gap);
                gap = false;
            }
            None => gap = true,
        }
    }
    (order, after_gap)
}

/// Operation `op`'s tool, gauge line to tip (body and holder), mm; `None` when not known.
fn tool_length(mfg: &solidcraft_doc::manufacture::Manufacture, op: &str) -> Option<f64> {
    let (a, b) = mfg.find_operation(op)?;
    let tool = mfg.tool(&mfg.setups.get(a)?.operations.get(b)?.tool)?;
    let holder: f64 = tool.holder.as_ref().map_or(0.0, |h| h.segments.iter().map(|s| s.height).sum());
    let l = tool.body_length + holder;
    (l.is_finite() && l > 0.0).then_some(l)
}

#[cfg(test)]
#[path = "manufacture_playback_tests.rs"]
mod tests;
