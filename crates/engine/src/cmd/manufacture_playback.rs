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
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError, RwLock};

pub use solidcraft_cam_sim::machine::{MachineAt, PlacedBody};
use solidcraft_cam_sim::machine::{machine_at, nominal_offset, tool_lengths};
use solidcraft_cam_sim::process::{ProcessOptions, wcs_frame};
use solidcraft_cam_sim::{Cutter, Piece, Playback, PlaybackOptions, PlayedPose, SimError, ToolPart};
use solidcraft_doc::manufacture::model::{BodyMount, BodyRole, BodyShape, Machine, MachineBody, Primitive, TableTop, Tool, Toolpath, Vec3};
use solidcraft_math::Rigid3;

use super::manufacture_play_program::{PlayedText, ProgramLine, ProgramRuns};
use super::manufacture_stock_view::{DrawnTenon, STOPPED, ShownStock, Toolpaths, drawn, gather, shown};
use super::manufacture_toolpath::{ShownRole, piece_role};
use crate::Session;

/// The most triangles a played stock is drawn with: fewer than a still stock's, because it is
/// made again many times a second.
pub const MAX_PLAYED_TRIANGLES: usize = 120_000;

/// How many times its triangles a stock is given room for when its grid is worked out from a
/// coarser drawing of it.
const ROOM_TO_SPARE: f64 = 1.2;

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

fn outline(cutter: &Cutter) -> ToolOutline {
    let mut out = ToolOutline::default();
    for (part, piece) in cutter.pieces() {
        let into = match part {
            ToolPart::Flutes => &mut out.flutes,
            ToolPart::Shank => &mut out.shank,
            ToolPart::Holder => &mut out.holder,
            // No part of the tool: the machine around it is drawn by itself.
            ToolPart::Spindle => continue,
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
    out
}

/// The shape of a tool to draw, on its own; `None` for one no shape can be made of (sizes missing).
#[must_use]
pub fn tool_outline(tool: &Tool) -> Option<ToolOutline> {
    Cutter::from_tool(tool).ok().map(|c| outline(&c))
}

/// Where a tool can be shown over `setup`'s work while it has no toolpath: its tip `gap` mm over the
/// middle of the stock, and its axis, in design coordinates. `None` when the stock has no size yet.
#[must_use]
pub fn over_the_work(s: &Session, setup: &str, gap: f64) -> Option<(Vec3, Vec3)> {
    let setup = s.doc.manufacture.setup(setup)?;
    let (min, max) = super::manufacture::stock_box("cam.simulate", s, &setup.wcs, &setup.stock, 0).ok()?;
    let at = super::manufacture::from_wcs(&setup.wcs, [(min[0] + max[0]) / 2.0, (min[1] + max[1]) / 2.0, max[2] + gap]);
    at.iter().all(|v| v.is_finite()).then_some((at, setup.wcs.z_axis))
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
    /// Whether to play the posted program.
    program: bool,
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
    Ok(PlaybackJob { session: s.scratch(), setup: setup.to_string(), program: false })
}

impl PlaybackJob {
    /// Plays the program the setup posts, not its toolpaths, as far as it can be read back
    /// ([`super::manufacture_play_program`]).
    #[must_use]
    pub fn from_program(self) -> PlaybackJob {
        PlaybackJob { program: true, ..self }
    }

    /// Whether the setup has a machine whose programs can be read back, so that its G-code can be
    /// played. With none, or another make's, only its toolpaths can.
    pub fn has_program(&self) -> bool {
        let mfg = &self.session.doc.manufacture;
        let id = mfg.setup(&self.setup).and_then(|s| s.machine.as_deref());
        mfg.machines.iter().any(|m| Some(m.id.as_str()) == id && super::manufacture_play_program::reads_back(m))
    }

    /// The setup it is for.
    pub fn setup(&self) -> &str {
        &self.setup
    }

    /// Reads the setup for playing and cuts it once through ([`PlaybackJob::open`], then
    /// [`Player::prepare`]); `stop` is asked between operations and while cutting.
    ///
    /// # Errors
    /// Stopped ([`STOPPED`]), a stock that cannot be made, or a setup none of whose operations
    /// has a toolpath (it says which).
    pub fn build(self, stop: &AtomicBool) -> Result<Player, String> {
        let player = self.open(stop)?;
        player.prepare(stop)?;
        Ok(player)
    }

    /// Reads the setup for playing without cutting it: ready to play at once, its stock cut from
    /// the start at every moment asked for until [`Player::prepare`] (on another thread, while it
    /// plays) has kept copies of it on the way. `stop` is asked between operations.
    ///
    /// # Errors
    /// As [`PlaybackJob::build`].
    pub fn open(self, stop: &AtomicBool) -> Result<Player, String> {
        let mut said = Vec::new();
        let program = if self.program { self.posted(stop, &mut said)? } else { None };
        let (playback, mut notes, tenon, roles) = self.plan(None, program.as_deref(), stop)?;
        notes.extend(said);
        let s = &self.session;
        let mfg = &s.doc.manufacture;
        let si = mfg.setups.iter().position(|x| x.id == self.setup).ok_or_else(|| format!("no setup {:?}", self.setup))?;
        notes.extend(playback.notes().iter().map(|n| name_in(n, mfg)));
        let ops: Vec<PlayerOp> = playback
            .operations()
            .iter()
            .map(|o| {
                let found = mfg.find_operation(&o.operation).and_then(|(a, b)| mfg.setups.get(a)?.operations.get(b));
                let tool =
                    found.and_then(|x| mfg.tool(&x.tool)).map_or(String::new(), |t| format!("T{} {}", t.number, t.description).trim().to_string());
                PlayerOp { id: o.operation.clone(), name: found.map_or(o.operation.clone(), |x| x.name.clone()), tool, start: o.start, end: o.end }
            })
            .collect();
        let skipped = skipped(mfg.setups.get(si).map_or(&[], |x| &x.operations[..]), &ops);
        let machine = mfg.setups.get(si).and_then(|setup| {
            let (placed, dropped) = super::manufacture_on_machine::as_it_stands(s, setup);
            notes.extend(dropped.map(|why| format!("Where the work offset sits on the machine was not used: {why}")));
            played_machine(s, &placed, &ops, &mut notes)
        });
        Ok(Player {
            current: RwLock::new(Arc::new(playback)),
            job: Mutex::new(self),
            ops,
            skipped,
            notes,
            tenon,
            machine,
            roles,
            program,
            thin: AtomicUsize::new(1),
        })
    }

    /// The setup's program, posted in memory and read back; `None`, and why in `notes`, when none
    /// of it can be played.
    fn posted(&self, stop: &AtomicBool, notes: &mut Vec<String>) -> Result<Option<Arc<ProgramRuns>>, String> {
        let cancel = || stop.load(Ordering::Relaxed);
        let s = &self.session;
        let st = s.world_state().map_err(|e| e.to_string())?;
        let setup = s.doc.manufacture.setup(&self.setup).ok_or_else(|| format!("no setup {:?}", self.setup))?;
        match ProgramRuns::of(s, &st, setup, &cancel, notes) {
            _ if cancel() => Err(STOPPED.into()),
            Ok(program) => Ok(Some(Arc::new(program))),
            Err(why) => {
                notes.push(format!("The toolpaths are played, not the program: {why}"));
                Ok(None)
            }
        }
    }

    /// The setup's playback on a grid of `cell` (`None`: cam-sim's own pick), not yet cut, with
    /// the notes of reading the setup, its blank's tenon and each played toolpath's moves' roles.
    /// The operations read from `program` play its moves.
    fn plan(
        &self,
        cell: Option<f64>,
        program: Option<&ProgramRuns>,
        stop: &AtomicBool,
    ) -> Result<(Playback, Vec<String>, Option<DrawnTenon>, Roles), String> {
        let cancel = || stop.load(Ordering::Relaxed);
        let s = &self.session;
        let st = s.world_state().map_err(|e| e.to_string())?;
        let mfg = &s.doc.manufacture;
        let si = mfg.setups.iter().position(|x| x.id == self.setup).ok_or_else(|| format!("no setup {:?}", self.setup))?;
        let gathered = gather(s, &st, si, None, Toolpaths::Made(stop), &cancel)?;
        let (mut runs, bodies) = (gathered.runs(), gathered.bodies());
        let notes = gathered.notes.clone();
        if runs.last().is_none_or(|r| r.operations.is_empty()) {
            return Err(match notes.first() {
                Some(first) => format!("nothing to play: {first}"),
                None => "nothing to play: no toolpath in this setup is generated".into(),
            });
        }
        let mut roles: Roles =
            runs.last().map_or(&[][..], |r| &r.operations).iter().map(|o| (o.toolpath.operation.clone(), roles_of(o.toolpath))).collect();
        if let (Some(p), Some(played)) = (program, runs.last_mut()) {
            for op in &mut played.operations {
                let Some(posted) = p.toolpath(&op.toolpath.operation) else { continue };
                // The tail is drawn in the kinds of the toolpath's own moves, which the program
                // doesn't say.
                if let Some(own) = roles.get_mut(&op.toolpath.operation) {
                    *own = p.own_moves(&op.toolpath.operation).into_iter().map(|m| own.get(m).copied().unwrap_or(ShownRole::Cut)).collect();
                }
                op.toolpath = posted;
            }
        }
        // At the machine's own rapid rate the timeline reads what the toolpaths' rows say.
        let rapid_rate = super::manufacture_toolpath::rapid_rate(mfg, &self.setup).unwrap_or(RAPID_RATE);
        let spindles = super::manufacture_stock_check::spindles(mfg, &[si]);
        let process = ProcessOptions { cell, spindles, ..ProcessOptions::default() };
        let options = PlaybackOptions { process, rapid_rate, ..PlaybackOptions::default() };
        let Some(playback) = Playback::plan(&runs, &bodies, &options, &cancel).map_err(|e| e.to_string())? else {
            return Err(STOPPED.into());
        };
        Ok((playback, notes, gathered.tenon(), roles))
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
    wcs: Rigid3,
    offset: Vec3,
    /// Per played operation, gauge line to tip, mm (0 when the tool's length is not known).
    lengths: Vec<f64>,
}

/// How thick a table is drawn, mm: no maker says.
const TABLE_THICKNESS: f64 = 60.0;

/// The top of `table` as a body of the machine, for the drawing alone: the machine check goes by
/// the machine's own bodies. It goes with the innermost of the axes that move the table, so what
/// stands on it stays where it is on it.
fn table_body(table: &TableTop, machine: &Machine) -> MachineBody {
    let ([x, y, z], [w, d]) = (table.middle, table.size);
    let shape = if table.round {
        Primitive::Cylinder { base: [x, y, z - TABLE_THICKNESS], axis: [0.0, 0.0, 1.0], radius: w / 2.0, height: TABLE_THICKNESS }
    } else {
        Primitive::Box { min: [x - w / 2.0, y - d / 2.0, z - TABLE_THICKNESS], max: [x + w / 2.0, y + d / 2.0, z] }
    };
    MachineBody {
        id: "table".into(),
        name: "Table".into(),
        source: table.source.clone(),
        on: machine.table_axes.last().map_or(BodyMount::Frame, |a| BodyMount::Axis { address: a.address }),
        role: BodyRole::Table,
        shape: BodyShape::Primitives { shapes: vec![shape] },
        envelope: Vec::new(),
    }
}

/// The setup's machine for drawing, when it names one whose bodies can be placed, with its table
/// where its size is known and the machine has none of its own. A setup that does not say where
/// its offset sits is drawn with what stands on the table in the middle of it, and a note says so;
/// a tool whose length is not known is drawn at 0 and named.
fn played_machine(
    s: &Session,
    setup: &solidcraft_doc::manufacture::model::Setup,
    ops: &[PlayerOp],
    notes: &mut Vec<String>,
) -> Option<PlayedMachine> {
    let mfg = &s.doc.manufacture;
    let id = setup.machine.as_deref()?;
    let Some(machine) = mfg.machines.iter().find(|m| m.id == id) else {
        notes.push(format!("The machine is not drawn: the setup's machine ({id}) is not in this job"));
        return None;
    };
    let Ok(wcs) = wcs_frame(&setup.wcs) else {
        notes.push(format!("The {} is not drawn: the setup's X and Z directions are not square to each other", machine.name));
        return None;
    };
    let table = super::manufacture_on_machine::table(mfg, id);
    if machine.models.is_empty() && table.is_none() {
        notes.push(format!("The {} is not drawn: it has no shapes yet", machine.name));
        return None;
    }
    let offset = match &setup.offset_place {
        Some(p) => p.at,
        None => {
            notes.push(format!(
                "The {} is drawn with the work offset at a made-up place: type where it sits in the setup to see the machine where it will be",
                machine.name
            ));
            let middle = table.as_ref().and_then(|t| super::manufacture_on_machine::in_the_middle(s, setup, t));
            middle.unwrap_or_else(|| nominal_offset(machine))
        }
    };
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
    let mut machine = machine.clone();
    if !machine.models.iter().any(|b| matches!(b.role, BodyRole::Table | BodyRole::Platter)) {
        let body = table.as_ref().map(|t| table_body(t, &machine));
        machine.models.extend(body);
    }
    Some(PlayedMachine { machine, wcs, offset, lengths })
}

/// The live operations of a setup that are not among the played ones, each at the end of the
/// last played operation before it in the setup's order.
fn skipped(all: &[solidcraft_doc::manufacture::model::Operation], played: &[PlayerOp]) -> Vec<SkippedOp> {
    let mut at = 0.0;
    let mut out = Vec::new();
    for o in all.iter().filter(|o| !o.suppressed) {
        match played.iter().find(|p| p.id == o.id) {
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
    /// The playback: replaced by one on a coarser grid when [`Player::prepare`] finds the stock
    /// too fine to draw many times a second.
    current: RwLock<Arc<Playback>>,
    /// What the playback was read from, to read it again on a coarser grid.
    job: Mutex<PlaybackJob>,
    ops: Vec<PlayerOp>,
    skipped: Vec<SkippedOp>,
    notes: Vec<String>,
    /// The blank's dovetail tenon, shown on the drawn stock only.
    tenon: Option<DrawnTenon>,
    machine: Option<PlayedMachine>,
    roles: Roles,
    /// The posted program, when it is what is played.
    program: Option<Arc<ProgramRuns>>,
    /// How many of the playback's cells one of the drawn stock takes, once a moment had too much
    /// detail: the moments after it are drawn alike.
    thin: AtomicUsize,
}

/// The most cells of the playback one of the drawn stock takes.
const MOST_THIN: usize = 27;

impl Player {
    fn playback(&self) -> Arc<Playback> {
        self.current.read().unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// Cuts the setup once through, keeping copies of the stock that every later moment is cut
    /// from (see [`Playback::prepare`]); `stop` is asked while cutting. A stock too fine to draw
    /// many times a second is read again on a coarser grid, worked out from that stock, and once
    /// more on one seen to fit if that is still too fine; it plays on that grid from then on. Slow:
    /// for a thread of its own, while the setup plays.
    ///
    /// # Errors
    /// Stopped ([`STOPPED`]), or a stock that still has too much detail to play.
    pub fn prepare(&self, stop: &AtomicBool) -> Result<(), String> {
        let cancel = || stop.load(Ordering::Relaxed);
        for tried in 0..3 {
            let playback = self.playback();
            let Some(end) = playback.prepare(&cancel) else { return Err(STOPPED.into()) };
            let used = end.dexels.cell();
            match drawn(self.tenon, &end).solid_mesh(MAX_PLAYED_TRIANGLES) {
                Ok(_) => return Ok(()),
                Err(SimError::TooMuchWork(_)) => {
                    // Straight to the finest grid the mesh fits, so the setup is cut at most once
                    // more instead of twice (George, 2026-12-09: "why does the simulation take so
                    // long"). How many triangles it takes there is told by the stock itself, drawn
                    // from a third of its columns each way: they go down with the square.
                    let whole = drawn(self.tenon, &end);
                    let fits = [3, 9, 27].into_iter().find_map(|by| {
                        let mesh = whole.dexels.thinned(by).solid_mesh(MAX_PLAYED_TRIANGLES).ok()?;
                        // Judged too fine once, it takes the grid just seen to fit.
                        if tried > 0 {
                            return Some(used * by as f64);
                        }
                        Some(used * by as f64 * (ROOM_TO_SPARE * mesh.drawn_size() as f64 / MAX_PLAYED_TRIANGLES as f64).sqrt())
                    });
                    let cell = fits.unwrap_or(used * 27.0).max(used * 1.2);
                    let (coarser, ..) = self.job.lock().unwrap_or_else(PoisonError::into_inner).plan(Some(cell), self.program.as_deref(), stop)?;
                    let mut current = self.current.write().unwrap_or_else(PoisonError::into_inner);
                    *current = Arc::new(coarser);
                    // How much coarser the finer one was drawn says nothing of this one: kept, a
                    // stock cut on a slope would be drawn three times as coarse as it has to be.
                    self.thin.store(1, Ordering::Relaxed);
                }
                Err(e) => return Err(e.to_string()),
            }
        }
        Err("the in-process stock has too much detail to play".into())
    }

    /// How coarse the stock is drawn, mm, when its detail was too much to draw as it is worked out.
    #[must_use]
    pub fn drawn_coarser(&self) -> Option<f64> {
        let by = self.thin.load(Ordering::Relaxed);
        (by > 1).then(|| self.playback().cell() * by as f64)
    }

    /// The setup's length on the display clock, seconds.
    #[must_use]
    pub fn duration(&self) -> f64 {
        self.playback().duration()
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
        let played = self.program.as_ref().map_or(move_index, |p| p.played_move(operation, move_index));
        self.playback().time_of(operation, played)
    }

    /// One toolpath move on (`forward`) or back from `t`: the time to show next. See
    /// [`Playback::step`].
    #[must_use]
    pub fn step(&self, t: f64, forward: bool) -> f64 {
        self.playback().step(t, forward)
    }

    /// Where the tool is at `t` seconds (any number: it is brought into the playback), in design
    /// coordinates. Cheap.
    #[must_use]
    pub fn pose(&self, t: f64) -> Option<PlayedPose> {
        self.playback().pose_at(t)
    }

    /// The toolpath just behind the tool at `t`, oldest first, ending at the tip: `seconds` of the
    /// clock, but at least `least` and at most `most` mm of travel, and only of the operation being
    /// run. Cheap.
    #[must_use]
    pub fn tail(&self, t: f64, seconds: f64, least: f64, most: f64) -> Vec<TailPiece> {
        let spans = self.playback().tail_at(t, seconds, least, most);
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
                Some(p) if (p.role, p.rapid, p.feed) == (role, s.rapid, s.feed) => p.points.push(s.to.into()),
                _ => out.push(TailPiece { role, rapid: s.rapid, feed: s.feed, points: vec![s.from.into(), s.to.into()] }),
            }
        }
        out
    }

    /// The programs played, in the order they run; empty when the toolpaths are.
    #[must_use]
    pub fn programs(&self) -> &[PlayedText] {
        self.program.as_ref().map_or(&[], |p| &p.texts)
    }

    /// The program line being run at `t`. `None` when the toolpaths are played, in an operation
    /// that is played from its toolpath. Cheap.
    #[must_use]
    pub fn line(&self, t: f64) -> Option<ProgramLine> {
        let program = self.program.as_ref()?;
        let pose = self.pose(t)?;
        program.line(&self.ops.get(pose.operation)?.id, pose.pose.move_index)
    }

    /// The operation being run at `t`.
    #[must_use]
    pub fn operation(&self, t: f64) -> Option<&PlayerOp> {
        self.ops.get(self.pose(t)?.operation)
    }

    /// The shape of the tool in the spindle at `t`. Cheap.
    #[must_use]
    pub fn tool(&self, t: f64) -> Option<ToolOutline> {
        let playback = self.playback();
        let cutter = playback.tool_at(t)?;
        Some(outline(cutter))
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
        Some(machine_at(&m.machine, &m.wcs, m.offset, length, pose.pose.tip, pose.pose.axis, previous))
    }

    /// The stock as cut up to `t`, ready to draw; `stop` is asked while cutting. One with too much
    /// detail to draw is drawn coarser ([`ShownStock::cell`] says how), and so is what is asked for
    /// after it. Slow: for a thread of its own.
    ///
    /// # Errors
    /// Stopped ([`STOPPED`]), or a stock that at this moment has too much detail to draw.
    pub fn stock(&self, t: f64, stop: &AtomicBool) -> Result<ShownStock, String> {
        let cancel = || stop.load(Ordering::Relaxed);
        let playback = self.playback();
        let Some(played) = playback.played_stock(t, &cancel) else { return Err(STOPPED.into()) };
        let stock = played.stock;
        // Half cut, a stock can have more faces than at its end: it is given twice the room.
        let drawn = drawn(self.tenon, &stock);
        let mut by = self.thin.load(Ordering::Relaxed);
        let picture = loop {
            let made =
                if by > 1 { drawn.dexels.thinned(by).picture(MAX_PLAYED_TRIANGLES * 2) } else { drawn.dexels.picture(MAX_PLAYED_TRIANGLES * 2) };
            match made {
                Err(SimError::TooMuchWork(_)) if by < MOST_THIN => {
                    by *= 3;
                    let current = self.current.read().unwrap_or_else(PoisonError::into_inner);
                    if Arc::ptr_eq(&current, &playback) {
                        self.thin.fetch_max(by, Ordering::Relaxed);
                    }
                }
                made => break made.map_err(|e| e.to_string())?,
            }
        };
        let struck = played
            .untouched
            .map(|u| match by {
                1 => picture.facing(&stock.dexels, &u),
                by => picture.facing(&stock.dexels.thinned(by), &u.thinned(by)),
            })
            .unwrap_or_default();
        let picture = picture.moved(&drawn.frame);
        let operation = self.operation(t).map_or(String::new(), |o| o.id.clone());
        Ok(ShownStock { struck: struck.into(), ..shown(&operation, picture, playback.cell() * by as f64, Vec::new()) })
    }
}

#[cfg(test)]
#[path = "manufacture_playback_tests.rs"]
mod tests;
