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

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError, RwLock};

pub use solidcraft_cam_sim::machine::{MachineAt, PlacedBody};
use solidcraft_cam_sim::machine::{machine_at, nominal_offset, tool_lengths};
use solidcraft_cam_sim::playback::PlayedStock;
use solidcraft_cam_sim::process::{ProcessOptions, wcs_frame};
use solidcraft_cam_sim::{Cutter, DexelStock, Piece, Playback, PlaybackOptions, PlayedPose, RoundWall, SimError, ToolPart};
use solidcraft_doc::manufacture::model::{BodyMount, BodyRole, BodyShape, Machine, MachineBody, Primitive, TableTop, Tool, Toolpath, Vec3};
use solidcraft_math::Rigid3;

use super::manufacture_play_program::{PlayedText, ProgramLine, ProgramRuns};
use super::manufacture_runs::{Runs, post_visit};
use super::manufacture_stock_view::{
    DrawnTenon, Finer, MAX_SHOWN_TRIANGLES, STOPPED, ShownStock, Toolpaths, drawn, gather, in_the_background, joined, moved_stock, shown,
};
use super::manufacture_toolpath::{Frame, ShownRole, piece_role};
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
        let placed = mfg.setups.get(si).map(|setup| {
            let (placed, dropped) = super::manufacture_on_machine::as_it_stands(s, setup);
            notes.extend(dropped.map(|why| format!("Where the work offset sits on the machine was not used: {why}")));
            solidcraft_doc::manufacture::setup_for_readers(&mfg.setups, &placed)
        });
        let st = s.world_state().map_err(|e| e.to_string())?;
        let copies = placed.as_ref().and_then(|setup| Copies::of((s, &st), setup, &playback, &ops, stop, &mut notes));
        if stop.load(Ordering::Relaxed) {
            return Err(STOPPED.into());
        }
        let ops = copies.as_ref().map_or_else(|| ops.clone(), |c| c.operations(&ops));
        let skipped = skipped(mfg.setups.get(si).map_or(&[], |x| &x.operations[..]), &ops);
        let machine = placed.and_then(|setup| played_machine(s, &setup, &ops, copies.as_ref(), &mut notes));
        Ok(Player {
            current: RwLock::new(Arc::new(playback)),
            job: Mutex::new(self),
            ops,
            skipped,
            notes,
            tenon,
            machine,
            copies,
            roles,
            program,
            thin: AtomicUsize::new(1),
            fine: Mutex::default(),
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
/// where its work offset sits on the machine (both for every vise a copy is cut in, the holding
/// one's first), and each played operation's tool length.
struct PlayedMachine {
    machine: Machine,
    places: Vec<(Rigid3, Vec3)>,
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
    copies: Option<&Copies>,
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
    let mut machine = machine.clone();
    if !machine.models.iter().any(|b| matches!(b.role, BodyRole::Table | BodyRole::Platter)) {
        let body = table.as_ref().map(|t| table_body(t, &machine));
        machine.models.extend(body);
    }
    Some(PlayedMachine { machine, places, lengths })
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
    /// Every vise's copy, when the setup is cut in more than one.
    copies: Option<Copies>,
    roles: Roles,
    /// The posted program, when it is what is played.
    program: Option<Arc<ProgramRuns>>,
    /// How many of the playback's cells one of the drawn stock takes, once a moment had too much
    /// detail: the moments after it are drawn alike.
    thin: AtomicUsize,
    /// The setup on the finer grid a moment at rest was last drawn on ([`Player::finer_stock`]), its
    /// grid as asked for.
    fine: Mutex<Option<(f64, Arc<Playback>)>>,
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
            match drawn(self.tenon, &end).dexels.mesh_to_show(MAX_PLAYED_TRIANGLES) {
                Ok(_) => return Ok(()),
                Err(SimError::TooMuchWork(_)) => {
                    // Straight to the finest grid the mesh fits, so the setup is cut at most once
                    // more instead of twice (George, 2026-12-09: "why does the simulation take so
                    // long"). How many triangles it takes there is told by the stock itself, drawn
                    // from a third of its columns each way: they go down with the square.
                    let whole = drawn(self.tenon, &end);
                    let fits = [3, 9, 27].into_iter().find_map(|by| {
                        let mesh = whole.dexels.thinned(by).mesh_to_show(MAX_PLAYED_TRIANGLES).ok()?;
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
        self.copies.as_ref().map_or_else(|| self.playback().duration(), |c| c.duration)
    }

    /// Operation `id` as it is played: in the holding vise, where its red marks are, of a setup cut
    /// in several.
    #[must_use]
    pub fn visit_of(&self, id: &str) -> Option<&PlayerOp> {
        let held = self.copies.as_ref().and_then(|c| self.ops.iter().zip(&c.visits).find(|(o, v)| o.id == id && v.run == 0));
        held.map(|(o, _)| o).or_else(|| self.ops.iter().find(|o| o.id == id))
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
        let playback = self.playback();
        let t = playback.time_of(operation, played)?;
        match &self.copies {
            Some(c) => c.time_of(&playback, operation, t),
            None => Some(t),
        }
    }

    /// One toolpath move on (`forward`) or back from `t`: the time to show next. See
    /// [`Playback::step`].
    #[must_use]
    pub fn step(&self, t: f64, forward: bool) -> f64 {
        match &self.copies {
            Some(c) => c.step(&self.playback(), t, forward),
            None => self.playback().step(t, forward),
        }
    }

    /// Where the tool is at `t` seconds (any number: it is brought into the playback), in design
    /// coordinates. Cheap.
    #[must_use]
    pub fn pose(&self, t: f64) -> Option<PlayedPose> {
        let Some(c) = &self.copies else { return self.playback().pose_at(t) };
        let (v, local) = c.at(t)?;
        let visit = c.visits.get(v)?;
        let run = c.runs.get(visit.run)?;
        let played = self.playback().pose_at(local)?;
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
        // In several vises: the holding one's, moved into the vise being cut. Nothing on the way
        // from one vise to the next.
        let (run, local) = match &self.copies {
            Some(c) if c.moving(t).is_some() => return Vec::new(),
            Some(c) => {
                let Some((v, local)) = c.at(t) else { return Vec::new() };
                (c.visits.get(v).and_then(|v| c.runs.get(v.run)).map(|run| (c, run)), local)
            }
            None => (None, t),
        };
        let at = |p: solidcraft_math::Vec3| run.map_or(p.into(), |(c, run)| c.moved(run, p.into()));
        let spans = self.playback().tail_at(local, seconds, least, most);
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
                Some(p) if (p.role, p.rapid, p.feed) == (role, s.rapid, s.feed) => p.points.push(at(s.to)),
                _ => out.push(TailPiece { role, rapid: s.rapid, feed: s.feed, points: vec![at(s.from), at(s.to)] }),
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
    /// that is played from its toolpath, and in a copy in another vise (it runs lines of its own).
    /// Cheap.
    #[must_use]
    pub fn line(&self, t: f64) -> Option<ProgramLine> {
        let program = self.program.as_ref()?;
        let pose = self.pose(t)?;
        if let Some(c) = &self.copies
            && (c.moving(t).is_some() || c.visits.get(pose.operation)?.run != 0)
        {
            return None;
        }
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
        let local = match &self.copies {
            Some(c) => c.at(t)?.1,
            None => t,
        };
        let cutter = playback.tool_at(local)?;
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
        let run = self.copies.as_ref().and_then(|c| c.visits.get(pose.operation)).map_or(0, |v| v.run);
        let (wcs, offset) = m.places.get(run).or(m.places.first())?;
        Some(machine_at(&m.machine, wcs, *offset, length, pose.pose.tip, pose.pose.axis, previous))
    }

    /// The stock as cut up to `t`, ready to draw; `stop` is asked while cutting. One with too much
    /// detail to draw is drawn coarser ([`ShownStock::cell`] says how), and so is what is asked for
    /// after it. Slow: for a thread of its own.
    ///
    /// # Errors
    /// Stopped ([`STOPPED`]), or a stock that at this moment has too much detail to draw.
    pub fn stock(&self, t: f64, stop: &AtomicBool) -> Result<ShownStock, String> {
        self.in_every_vise(t, stop, |operation, t| self.one_stock(operation, t, stop))
    }

    /// The stock at `t` on the finer grid [`Player::stock`]'s asks for ([`ShownStock::finer`]), for a
    /// playback standing still: it is cut from its start, without the copies that keep the playing
    /// quick. Slow, and on half the cores: the coarser one is on screen meanwhile.
    ///
    /// # Errors
    /// As [`Player::stock`]; with too much detail to draw that fine, the coarser one stays.
    pub fn finer_stock(&self, t: f64, cell: f64, stop: &AtomicBool) -> Result<ShownStock, String> {
        in_the_background(|| {
            // One read for about this grid does: a moment's own differs with what is cut by then.
            let kept = self.fine.lock().unwrap_or_else(PoisonError::into_inner).clone();
            let fine = match kept.filter(|(c, _)| (0.8..=1.25).contains(&(cell / c))) {
                Some((_, fine)) => fine,
                None => {
                    let read = self.job.lock().unwrap_or_else(PoisonError::into_inner).plan(Some(cell), self.program.as_deref(), stop)?.0;
                    let read = Arc::new(read);
                    *self.fine.lock().unwrap_or_else(PoisonError::into_inner) = Some((cell, read.clone()));
                    read
                }
            };
            self.in_every_vise(t, stop, |operation, t| {
                let Some(played) = fine.played_stock(t, &|| stop.load(Ordering::Relaxed)) else { return Err(STOPPED.into()) };
                let one = self.picture(operation, (&played, fine.round_walls()), 1, MAX_SHOWN_TRIANGLES / self.vises()).map_err(|e| e.to_string())?;
                Ok(ShownStock { finer: None, ..one })
            })
        })
    }

    /// Lets go of what [`Player::finer_stock`] keeps for the next moment.
    pub fn drop_finer(&self) {
        *self.fine.lock().unwrap_or_else(PoisonError::into_inner) = None;
    }

    /// The stock at `t` in every vise the setup is cut in, `cut` for each program's own time.
    fn in_every_vise(&self, t: f64, stop: &AtomicBool, cut_to: impl Fn(&str, f64) -> Result<ShownStock, String>) -> Result<ShownStock, String> {
        let operation = self.operation(t).map_or(String::new(), |o| o.id.clone());
        let Some(c) = &self.copies else { return cut_to(&operation, t) };
        // Each copy as far as the program has cut it at `t`: the holding vise's stock at that
        // point of its own program, moved into the copy's vise. Copies as far along share one cut.
        let progress = c.progress(t);
        let mut out: Option<ShownStock> = None;
        let mut cut: Vec<(f64, ShownStock)> = Vec::new();
        for (r, run) in c.runs.iter().enumerate() {
            // Moving and joining the copies is work of its own: a Stop is heard before each one.
            if stop.load(Ordering::Relaxed) {
                return Err(STOPPED.into());
            }
            let at = progress.get(r).copied().unwrap_or(0.0);
            if !cut.iter().any(|(p, _)| *p == at) {
                cut.push((at, cut_to(&operation, at)?));
            }
            let Some((_, one)) = cut.iter().find(|(p, _)| *p == at) else { continue };
            let moved = moved_stock(one, &c.wcs, &run.wcs);
            out = Some(match out {
                None => moved,
                Some(all) => joined(all, &moved),
            });
        }
        out.ok_or_else(|| "nothing to show".to_string())
    }

    /// The holding vise's stock at `t` on its own playback, shown as of `operation`.
    fn one_stock(&self, operation: &str, t: f64, stop: &AtomicBool) -> Result<ShownStock, String> {
        let cancel = || stop.load(Ordering::Relaxed);
        let playback = self.playback();
        let Some(played) = playback.played_stock(t, &cancel) else { return Err(STOPPED.into()) };
        let mut by = self.thin.load(Ordering::Relaxed);
        loop {
            // Half cut, a stock can have more faces than at its end: it is given twice the room.
            match self.picture(operation, (&played, playback.round_walls()), by, MAX_PLAYED_TRIANGLES * 2) {
                Err(SimError::TooMuchWork(_)) if by < MOST_THIN => {
                    by *= 3;
                    let current = self.current.read().unwrap_or_else(PoisonError::into_inner);
                    if Arc::ptr_eq(&current, &playback) {
                        self.thin.fetch_max(by, Ordering::Relaxed);
                    }
                }
                made => return made.map_err(|e| e.to_string()),
            }
        }
    }

    /// A played stock drawn from every `by`th column, in at most `most` triangles.
    fn picture(&self, operation: &str, (played, round): (&PlayedStock, &[RoundWall]), by: usize, most: usize) -> Result<ShownStock, SimError> {
        fn thinned(s: &DexelStock, by: usize) -> Cow<'_, DexelStock> {
            if by > 1 { Cow::Owned(s.thinned(by)) } else { Cow::Borrowed(s) }
        }
        let (stock, drawn) = (&played.stock, drawn(self.tenon, &played.stock));
        let dexels = thinned(&drawn.dexels, by);
        let picture = dexels.round_picture(most, round)?;
        let finer = Finer::of_picture(&dexels, &picture, self.vises(), self.playback().earlier().iter().copied());
        let struck = played.untouched.as_ref().map(|u| picture.facing(&thinned(&stock.dexels, by), &thinned(u, by))).unwrap_or_default();
        let picture = picture.moved(&drawn.frame);
        Ok(ShownStock { struck: struck.into(), finer, ..shown(operation, picture, dexels.cell(), Vec::new()) })
    }

    /// How many vises the setup is cut in.
    fn vises(&self) -> usize {
        self.copies.as_ref().map_or(1, |c| c.runs.len().max(1))
    }
}

/// One vise's copy in a setup cut in several.
struct CopyRun {
    /// Its shop name ("4 in vise (G55)") and its vise's use id.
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
/// `run_visits`, by tool back and forth, or by part): the holding vise's playback, each operation
/// played again in each run with the tool moved by the run's motion, and each copy's stock as far
/// as its own program has come. A Manual NC entry is never played, so it moves nothing.
/// A vise left out of the runs is never played or drawn.
struct Copies {
    wcs: Frame,
    runs: Vec<CopyRun>,
    visits: Vec<CopyVisit>,
    duration: f64,
}

impl Copies {
    /// The copies of `setup` (as readers take it), `None` when it is cut in one place.
    fn of(
        (s, st): (&Session, &solidcraft_doc::ModelState),
        setup: &solidcraft_doc::manufacture::model::Setup,
        playback: &Playback,
        played: &[PlayerOp],
        stop: &AtomicBool,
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
        // The post goes up to machine Z home (G53 Z0.) between vises: where the
        // holding offset's place and the tool's length are known, played there, the WCS Z
        // taken as the machine's (a vertical); else over the top as the check takes it, said
        //.
        let mfg = &s.doc.manufacture;
        let home = |op: usize| -> Option<f64> {
            let place = setup.offset_place.as_ref()?.at[2];
            let length = tool_length(mfg, &ops.get(op)?.operation)?;
            Some(-(place + length))
        };
        let mut at_home = true;
        // The post's own order (one rule with the post and the check): every
        // live operation as the post takes it, a cutting one played where it was played.
        let slots: Vec<(Visit, Option<usize>)> = setup
            .operations
            .iter()
            .filter(|o| !o.suppressed)
            .map(|o| {
                let t = super::manufacture_toolpath::toolpath_until(s, st, &o.id, stop).ok().map(|(t, _, _)| t);
                match (post_visit(mfg, t.as_deref()), ops.iter().position(|p| p.operation == o.id)) {
                    (Visit::Cuts, Some(i)) => (Visit::Cuts, Some(i)),
                    (Visit::Cuts, None) => (Visit::LeftOut, None),
                    (kind, _) => (kind, None),
                }
            })
            .collect();
        let kinds: Vec<Visit> = slots.iter().map(|(k, _)| *k).collect();
        // Over every run the post cuts (an unplaced copy still turns the order round), then only the
        // copies placed, each marked when the cutting visit before it was to an unplaced copy:
        // no move is drawn into it then, since the program never goes straight past that copy
        //.
        let (order, after_gap) = played_order(&placed.visits(&kinds, setup.run_order), &slots);
        let tool = |op: usize| played.get(op).map(|p| p.tool.as_str());
        let mut visits: Vec<CopyVisit> = Vec::new();
        let mut at = 0.0;
        for (k, &(op, run)) in order.iter().enumerate() {
            let Some(o) = ops.get(op) else { continue };
            // The stretch before the operation (its tool change) only where the program changes
            // tools: under by tool the next vise goes on with the same one.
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
        let len = |a: [f64; 3], b: [f64; 3]| (b[0] - a[0]).hypot(b[1] - a[1]).hypot(b[2] - a[2]);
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
    let length = (ha - aw[2]) + (bw[0] - aw[0]).hypot(bw[1] - aw[1]).hypot(hb - ha) + (hb - bw[2]);
    (path, length / RAPID_RATE * 60.0)
}

/// The post's order of cutting visits (`visits`: slot, placed run or `None` for an unplaced
/// copy) as (played operation, placed run), and for each whether the cutting visit before it
/// was to an unplaced copy, so no move is drawn into it.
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
