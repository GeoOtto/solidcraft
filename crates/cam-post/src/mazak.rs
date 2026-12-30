//! The Mazak post for MAZATROL Smooth controls running EIA/ISO programs (`mazak-smooth`), first
//! for the shop's VC-Ez 16X (SmoothEz, B tilt and C rotary table, inch EIA programs only).
//!
//! Sources. Mazak's own "Programming Manual (Programming Data for Post Processors)", manual
//! HA12PB0013E, written for people who write posts: its G-code and M-code lists (section 3-2:
//! `G53` machine coordinates, `G68.2` inclined-plane machining with Eulerian angles when no `P`
//! is given, `G53.1`, `G69`, `M08`/`M09`, `M51` spindle-through coolant), its program rules (3-1:
//! `O` 1 to 99999999, `N` 1 to 99999, at most 248 characters a block, a comment between `(` and
//! `)`, a program ends at `M02`/`M30`/`%`), its tool change form (`T<tool> T<next tool> M06`) and
//! its inclined-plane hole-machining sample (4-4-2): `G49` in the safe line, `G68.2 ... X Y Z I J
//! K`, `G53.1`, `G43 ... H`, the cycle, `G80`, a retract, `G69`. Mazak's VC-Ez X brochure for
//! the machine's numbers. And the shop's own account, in words and counts, of what its Mazak
//! runs today (GeoOtto/proshop-project issues #7 and #25): EIA only, inch; one `O` line and no
//! `%`; Z home by `G53 Z0`; `G68.2` with no `P` (Eulerian angles, a turn about Z alone written
//! in `K`), `G53.1` on the next line, `G69` after Z home; the table square before a tool change;
//! `G43 H` after the first XY move; flood `M08`, through-spindle `M51`, `M09` off; taps as a
//! plain `G84` whose `F` is the thread's pitch. Where the manual gives a choice, the post writes
//! the form the machine already runs. Nothing here comes from another CAM product's post, and
//! no posted program was read: every test value is worked by hand.
//!
//! What it writes, toolpath by toolpath:
//! - 3-axis: `G00 G53 Z0.` retract, the work offset (`G54`-`G59`, `G54.1 P`), spindle,
//!   `G43 H` with coolant, then the moves (`G00`/`G01`/`G02`/`G03`, arcs with incremental
//!   `I J K` in `G17`/`G18`/`G19`) and canned cycles (`G81`/`G83`/`G73`/`G84`/`G85`, with `G98`).
//!   A tap is `G84` with `F` as the pitch (inches or millimetres a turn), rigid or floating.
//! - 3+2: inclined-plane machining. `G68.2 X Y Z I J K` names the work plane (the "feature
//!   coordinate system"): its origin in the active work offset, and its Eulerian angles in
//!   degrees: `I` about Z, then `J` about the turned X, then `K` about the turned Z. `G53.1`
//!   then turns B and C so the tool stands along the plane's Z; the control works the angles
//!   out, and a comment before it (`(EXPECT B.. C..)`, from the machine's kinematics, which a
//!   tilted plane therefore needs) tells the operator what the table should do. `G49` comes
//!   before `G68.2` and `G43 H` after `G53.1`, as in Mazak's sample. Every position after it is
//!   posted in the plane's own coordinates, exactly as the toolpath holds them, so arcs stay
//!   arcs and cycles stay cycles. After the toolpath Z goes home and `G69` cancels the plane.
//! - Before a tool change the rotary axes go to zero, so the table is square under the changer.
//! - The clearance move: where the machine has a `tool_change_position`, X goes there in machine
//!   coordinates (`G00 G53 X-27.` on the shop's VC-Ez, as its programs do today) once Z is home,
//!   before each tool change and before the table turns to or from a tilted plane. Only X moves.
//!   `PostOptions.clearance_park` (on by default) turns it off to save the travel.
//! - Rapids that move Z and XY go in two blocks, Z first going up and XY first going down.
//! - Engraved text as the strokes of SolidCraft's own single-line font; a serial number is
//!   refused (only a control's own cycle can count one).
//!
//! Settled since from Mazak's manuals for this machine, as the shop's ProShop project reported
//! them with section numbers (GeoOtto/proshop-project #25, 2026-12-07; SmoothEz5 EIA/ISO
//! programming manual HT14PB0100E and VC-Ez 16X/20X operating manual CD55SG0011E):
//! - `G68.2` with no `P` takes Eulerian angles about Z, the turned X, then the turned Z, each
//!   positive counter-clockwise seen from the axis's positive end (24-1, 2-1): R = Rz(I) Rx(J)
//!   Rz(K), as this post writes them. The `(EXPECT ...)` comment stays as the operator's check.
//! - A dwell's `P` is whole thousandths of a second with no decimal point (G04, 8-1; G82,
//!   13-2-13), so a drilling dwell posts `G82 ... P<ms>`.
//! - Coolant codes from the operating manual's M-code list: `M132` through-spindle air on,
//!   `M50` air blast, `M07` mist; `M09` turns all off. Each is an option that works while its
//!   AUTO item on the coolant menu is on.
//! - B and C clamp by themselves after each move (5-7), so 3+2 needs no clamp codes.
//! - Additional work offsets run `G54.1 P1` to `P300` (14-10); the setup's own limit is lower.
//!
//! Taken on trust: `G49` at Z home, before `G68.2`, is taken not to move Z (the manual
//! recommends that setting).
//!
//! Smoothing. With [`PostOptions::smoothing`] set, a finishing section (`MoveKind::Section {
//! finishing: true }`) is cut in the control's geometry compensation mode: `G61.1` before it and
//! `G64` (cutting mode) after it, in pairs, as the shop's own programs do (EIA manual 7-12-1;
//! GeoOtto/proshop-project #25: `G61.1` and `G64` 49 times each in the saved programs, the `G05`
//! high-speed mode never). Roughing sections stay in `G64`. The option's levels are Haas G187
//! numbers and are not read here; a corner tolerance has no word on this control and is refused.
//!
//! Nothing holds the program (George's rule, 2026-12-08: "the programmer takes all
//! responsibility for what gets sent out"). What used to be refused is now one of two things,
//! each listed in the program's warnings ([`crate::PostWarning`]):
//! - Posted with a warning: spindle speed over the machine's, two tools with one T number, a
//!   tool on another tool's length offset (T9 with H5), a setup named for another machine, a drilling R plane below the hole's top, a tilted plane the kinematics
//!   cannot solve or with no kinematics given (posted without the `EXPECT` comment; the control
//!   solves B and C itself and alarms if it cannot), and the options this control has no code for
//!   (a smoothing corner tolerance, `park_at_end` other than stay, `home_xy_before_index`,
//!   `rotary_clamps` and `fast_tool_change`, which are Haas M-code rules), which are not used. `sequence_start`, `spaces_between_words` and `write_machine_name` apply as on Haas.
//! - Left out, with the reason written in the program where the toolpath would have been and
//!   everything else posted: what the control has no correct code for here. A toolpath whose tool
//!   axis changes (tool tip point control, `G43.4`, is installed on the shop's machine but its
//!   frame is not proved), boring with a dwell (`G89` not confirmed), probing, a serial number to
//!   engrave, cutter compensation other than Computer (no `G41`/`G42` here, and the toolpath is the
//!   part's nominal path, so posting it would cut one tool radius into the part), a value that is not a number, H0 or T0, a work offset the control does not have, and
//!   a block longer than 248 characters. The post's state goes back to how it stood before that
//!   toolpath, so no half of it is left in the program.

use cad_values::Vec3;
use solidcraft_cam_model::{AxisKind, Compensation, Coolant, DrillCycle, EngraveContent, Machine, Move, MoveKind, Tool, Toolpath, WorkOffset};
use solidcraft_math::Vec3Geom;

use crate::arc::Arc;
use crate::format::{comment_text, int, num};
use crate::haas::{MM_PER_INCH, find_tool, orthonormal, principal_plane, refuse_control_comp, runs, same_dir, validate};
use crate::writer::Writer;
use crate::{PostError, PostJob, PostWarning, Units};

/// The most additional work offsets (`G54.1 P`) the control has (HT14PB0100E 14-10).
const MAX_ADDITIONAL_OFFSET: u16 = 300;
/// The longest dwell word: `P` is 1 to 99999999 thousandths of a second (HT14PB0100E 8-1).
const MAX_DWELL_MS: f64 = 99_999_999.0;
/// The largest block the control reads, characters (HA12PB0013E 3-1).
const MAX_BLOCK: usize = 248;
/// Why a Manual NC tool break check is left out here (plan "Manual NC finish": not guessed).
const BREAK_CHECK_NOT_YET: &str = "the Mazak post does not write a tool break check yet";

/// Post `job` for a Mazak Smooth control as one program. A job with a hand-loaded tool makes
/// several programs and is refused here: use [`post_programs`].
pub fn post(job: &PostJob<'_>) -> Result<String, PostError> {
    post_with_warnings(job).map(|(text, _)| text)
}

/// [`post`], with the program's warnings ([`crate::PostWarning`]).
pub fn post_with_warnings(job: &PostJob<'_>) -> Result<(String, Vec<crate::PostWarning>), PostError> {
    let runs = runs(job)?;
    if runs.len() > 1 {
        return Err(PostError::SeveralPrograms(runs.len()));
    }
    post_one(job, None, &crate::haas::Carry::default())
}

/// Post `job` for a Mazak Smooth control as one or more programs, split like the Haas post's:
/// a tool marked `manual_tool_change` gets a program of its own with no tool change in it.
pub fn post_programs(job: &PostJob<'_>) -> Result<Vec<crate::Program>, PostError> {
    crate::haas::post_programs_with(job, post_one)
}

fn post_one(job: &PostJob<'_>, handover: Option<Option<u32>>, _carry: &crate::haas::Carry) -> Result<(String, Vec<crate::PostWarning>), PostError> {
    if !(1..=99_999).contains(&job.program_number) {
        return Err(PostError::ProgramNumber(job.program_number));
    }
    let mut p = Mazak::new(job);
    // Options this control has no code for are left unused, and the programmer is told.
    if job.options.smoothing.is_some_and(|s| s.tolerance.is_some()) {
        p.warn(None, "the smoothing corner tolerance is a Haas G187 word (E) that a Mazak control does not have; it is not used");
    }
    if job.options.park_at_end != solidcraft_cam_model::ParkAtEnd::Stay {
        p.warn(None, "parking the table at the end is a Haas move; this program does not make it");
    }
    if job.options.rotary_clamps {
        p.warn(None, "the rotary brake codes (M10 to M13) are Haas codes; this program writes none");
    }
    if job.options.fast_tool_change {
        p.warn(None, "a fast tool change rests on how a Haas M06 moves Z; this program sends Z home before every tool change");
    }
    if job.options.home_xy_before_index {
        p.warn(None, "sending X and Y home before the table turns is a Haas move; this program does not make it");
    }
    p.handover = handover.flatten();
    p.program()?;
    let warnings = std::mem::take(&mut p.warnings);
    let text = p.w.finish();
    // Only the opening lines can still be too long here (each toolpath is checked as it is
    // written): the O line's name or a tool's description.
    if let Some(long) = text.lines().find(|l| l.chars().count() > MAX_BLOCK) {
        let start: String = long.chars().take(40).collect();
        return Err(PostError::Options(format!("a block is longer than the {MAX_BLOCK} characters the control reads: `{start}...`")));
    }
    Ok((text, warnings))
}

/// How a toolpath's own coordinates become the words posted.
#[derive(Clone, Debug)]
enum Frame {
    /// The setup's WCS as is.
    Wcs,
    /// A work plane whose Z is the spindle's already: the post moves the points itself.
    Flat { origin: Vec3, x: Vec3, y: Vec3, z: Vec3 },
    /// A tilted work plane under `G68.2`: points are posted in the plane's own coordinates.
    /// `euler` is its Eulerian angles in degrees; `expect` the rotary angles (radians, one per
    /// rotary axis) the machine's kinematics gives for it, written as a comment for the operator;
    /// `None` when the kinematics could not give them (the program then says so in a warning).
    Tilted { origin: Vec3, euler: [f64; 3], expect: Option<Vec<f64>> },
}

#[derive(Clone)]
struct Mazak<'a> {
    job: &'a PostJob<'a>,
    /// What the programmer is told beside the program (George's go-through rule: nothing holds).
    warnings: Vec<PostWarning>,
    w: Writer,
    units: Units,
    rotaries: Vec<char>,
    motion: Option<&'static str>,
    plane_code: &'static str,
    lin: [Option<String>; 3],
    feed: Option<String>,
    cycle: Option<String>,
    tool: Option<u32>,
    /// A tool has run in this program, one typed lines called included.
    tools_seen: bool,
    coolant: Coolant,
    /// `G68.2` is active.
    inclined: bool,
    /// `G61.1` (geometry compensation) is active.
    shape: bool,
    /// The rotary angles last worked out for a plane, to pick the next solution near them.
    angles: Option<Vec<f64>>,
    /// The tool tip, in the current toolpath's own frame, when known.
    pos: Option<Vec3>,
    rpm: f64,
    /// Z is at machine home and nothing has moved it since.
    retracted: bool,
    /// X is at the clearance position and nothing has moved X or Y since.
    parked: bool,
    /// The table is known to be square (every rotary axis at zero).
    square: bool,
    clamp_noted: bool,
    handover: Option<u32>,
    hand_loaded: Option<u32>,
}

impl<'a> Mazak<'a> {
    fn new(job: &'a PostJob<'a>) -> Self {
        let rotaries: Vec<char> = job
            .machine
            .head_axes
            .iter()
            .chain(job.machine.table_axes.iter())
            .filter(|a| a.kind == AxisKind::Rotary)
            .map(|a| a.address.to_ascii_uppercase())
            .collect();
        Self {
            job,
            warnings: Vec::new(),
            w: Writer::new(job.options.sequence_numbers, job.options.sequence_start, job.options.spaces_between_words),
            units: job.options.units,
            rotaries,
            motion: None,
            plane_code: "G17",
            lin: [None, None, None],
            feed: None,
            cycle: None,
            tool: None,
            tools_seen: false,
            coolant: Coolant::Off,
            inclined: false,
            shape: false,
            angles: None,
            pos: None,
            rpm: 0.0,
            retracted: false,
            parked: false,
            square: false,
            clamp_noted: false,
            handover: None,
            hand_loaded: None,
        }
    }

    fn machine(&self) -> &'a Machine {
        self.job.machine
    }

    // ----- words -------------------------------------------------------------------------------

    fn len(&self, mm: f64) -> String {
        match self.units {
            Units::Inch => num(mm / MM_PER_INCH, 4),
            Units::Millimetre => num(mm, 3),
        }
    }

    fn feed_value(&self, mm_per_min: f64) -> String {
        let max = self.machine().max_feed;
        let f = if max.is_finite() && max > 0.0 { mm_per_min.min(max) } else { mm_per_min };
        match self.units {
            Units::Inch => num(f / MM_PER_INCH, 2),
            Units::Millimetre => num(f, 1),
        }
    }

    fn motion_word(&mut self, g: &'static str) -> String {
        if self.motion == Some(g) {
            String::new()
        } else {
            self.motion = Some(g);
            g.to_string()
        }
    }

    fn force_motion(&mut self, g: &'static str) -> String {
        self.motion = Some(g);
        g.to_string()
    }

    /// Says once per toolpath, in a comment, that a feed was cut to the machine's maximum.
    fn note_clamp(&mut self, mm_per_min: f64) {
        let max = self.machine().max_feed;
        if !self.clamp_noted && max.is_finite() && max > 0.0 && mm_per_min > max {
            let note = format!("FEED LIMITED TO MACHINE MAXIMUM F{}", self.feed_value(max));
            self.w.comment(&note);
            self.clamp_noted = true;
        }
    }

    fn feed_word(&mut self, mm_per_min: f64) -> String {
        self.note_clamp(mm_per_min);
        let f = self.feed_value(mm_per_min);
        if self.feed.as_deref() == Some(f.as_str()) {
            String::new()
        } else {
            self.feed = Some(f.clone());
            format!("F{f}")
        }
    }

    fn axis_words(&mut self, p: Vec3, include: [bool; 3], force: [bool; 3]) -> Vec<String> {
        let mut out = Vec::new();
        for (i, (letter, v)) in [('X', p.x), ('Y', p.y), ('Z', p.z)].into_iter().enumerate() {
            if !include.get(i).copied().unwrap_or(false) {
                continue;
            }
            let s = self.len(v);
            if let Some(slot) = self.lin.get_mut(i)
                && (force.get(i).copied().unwrap_or(false) || slot.as_deref() != Some(s.as_str()))
            {
                out.push(format!("{letter}{s}"));
                *slot = Some(s);
                if letter == 'Z' {
                    self.retracted = false;
                } else {
                    self.parked = false;
                }
            }
        }
        out
    }

    fn lin_words(&mut self, p: Vec3, force: [bool; 3]) -> Vec<String> {
        self.axis_words(p, [true; 3], force)
    }

    fn xy_words(&mut self, p: Vec3) -> Vec<String> {
        self.axis_words(p, [true, true, false], [true, true, false])
    }

    /// Ends inclined-plane machining. It moves nothing; the tool stays where it is.
    fn cancel_inclined(&mut self) {
        if self.inclined {
            self.w.block(&["G69"]);
            self.inclined = false;
            self.lin = [None, None, None];
        }
    }

    /// Z to machine home (`G00 G53 Z0.`) unless it is there already, then any inclined plane is
    /// cancelled, in the order the shop's Mazak runs today. On a tilted plane the tool axis is
    /// the machine's Z, so the move draws the tool straight out along itself. Every later
    /// position is posted in full.
    fn retract_z(&mut self) {
        if !self.retracted {
            self.w.block(&["G00", "G53", "Z0."]);
        }
        self.cancel_inclined();
        self.retracted = true;
        self.motion = Some("G00");
        self.lin = [None, None, None];
    }

    /// Geometry compensation for a finishing section: `G61.1` on, `G64` (cutting mode) back off.
    /// Written only when the programmer asked for smoothing and only when the mode changes.
    fn shape_mode(&mut self, finishing: bool) {
        let on = finishing && self.job.options.smoothing.is_some();
        if on != self.shape {
            self.w.block(&[if on { "G61.1" } else { "G64" }]);
            self.shape = on;
        }
    }

    /// The clearance move: X to the machine's tool change position, in machine coordinates, so the
    /// spindle is clear of the table before a tool change or before the table turns. Z is at home
    /// and no inclined plane is active (`retract_z` comes first). Nothing is written when the
    /// programmer turned `clearance_park` off, when the machine names no position, or when X is
    /// there already.
    fn park(&mut self) {
        if !self.job.options.clearance_park || self.parked {
            return;
        }
        if let Some(p) = self.machine().tool_change_position {
            let x = self.len(p[0]);
            self.w.block(&["G00".to_string(), "G53".to_string(), format!("X{x}")]);
            self.motion = Some("G00");
            self.lin = [None, None, None];
            self.parked = true;
        }
    }

    /// The rotary axes to zero, so the table is square. Z is at home.
    fn square_table(&mut self) {
        if !self.rotaries.is_empty() {
            self.square = true;
            let mut words = vec![self.force_motion("G00"), "G90".to_string()];
            words.extend(self.rotaries.iter().map(|r| format!("{r}0.")));
            self.w.block(&words);
            self.angles = None;
        }
    }

    // ----- program -----------------------------------------------------------------------------

    fn program(&mut self) -> Result<(), PostError> {
        let job = self.job;
        // The tool of each toolpath, in order; `None` where the toolpath names no tool in the job.
        let mut order: Vec<Option<&Tool>> = Vec::new();
        for s in &job.setups {
            if let Some(m) = &s.setup.machine
                && m != &job.machine.id
            {
                self.warn(Some(&s.setup.name), &format!("the setup is for machine `{m}`, not `{}`; posted for this machine anyway", job.machine.id));
            }
            for tp in s.toolpaths {
                // A toolpath with no moves takes no tool: it is left out below.
                let tool = if crate::haas::has_no_moves(tp) { None } else { find_tool(job.tools, tp).ok() };
                if let Some(tool) = tool
                    && let Some(other) = order.iter().flatten().find(|t| t.number == tool.number && t.id != tool.id)
                {
                    let text = format!(
                        "tools `{}` and `{}` are both T{} in this program; the machine will load whichever sits in pocket {}",
                        other.id, tool.id, tool.number, tool.number
                    );
                    self.warn(Some(&tp.operation), &text);
                }
                order.push(tool);
            }
        }
        let tools: Vec<&Tool> = order.iter().flatten().copied().collect();

        // One O line opens the program, with no % line before it, as on the shop's machine.
        let name = comment_text(&job.comment);
        if name.is_empty() {
            self.w.raw(format!("O{:05}", job.program_number));
        } else {
            self.w.raw(format!("O{:05} ({name})", job.program_number));
        }
        if job.options.write_machine_name {
            self.w.comment(&job.machine.name);
        }
        for line in crate::part_file_lines(job) {
            self.w.long_comment(&line);
        }
        // Before the tool list, where the operator reads first: a tool on another tool's length
        // offset. This post writes no D word, so the diameter offset is not judged.
        for w in tools.iter().filter_map(|t| crate::offset_warning(t, false)) {
            if !self.warnings.contains(&w) {
                self.w.long_comment(&format!("WARNING: {}", w.text));
                self.warnings.push(w);
            }
        }
        let mut listed: Vec<u32> = Vec::new();
        for t in &tools {
            if !listed.contains(&t.number) {
                listed.push(t.number);
                let line = format!("T{} D={} CR={} - {}", t.number, self.len(t.diameter), self.len(t.corner_radius), t.description);
                self.w.comment(&line);
            }
        }
        // And the tools typed lines call, so the operator loads them too.
        for n in job.setups.iter().flat_map(|s| s.toolpaths).flat_map(crate::haas::typed_tools) {
            if !listed.contains(&n) {
                listed.push(n);
                let line = job.tools.iter().find(|t| t.number == n).map_or_else(
                    || format!("T{n} - CALLED BY TYPED LINES, NOT IN THE TOOL LIST"),
                    |t| format!("T{n} D={} CR={} - {}", self.len(t.diameter), self.len(t.corner_radius), t.description),
                );
                self.w.comment(&line);
            }
        }
        self.w.block(&[match self.units {
            Units::Inch => "G20",
            Units::Millimetre => "G21",
        }]);
        self.w.block(&["G00", "G17", "G40", "G49", "G64", "G69", "G80", "G90", "G94", "G98"]);
        self.motion = Some("G00");

        let mut index = 0usize;
        for s in &job.setups {
            let op = match s.setup.op_number {
                Some(n) => format!("OP{n} - {}", s.setup.name),
                None => s.setup.name.clone(),
            };
            if index > 0 {
                self.w.gap();
            }
            self.w.comment(&op);
            // Several parts per run is posted by the Haas post only so far: this program cuts the
            // setup's own vise, and says so (go-through: never silent).
            if s.setup.runs().len() > 1 {
                self.warn(None, &format!("{op} also runs in other vises, which this post does not write yet: only its own vise is cut"));
            }
            let offset = work_offset(s.setup.wcs.offset);
            for tp in s.toolpaths {
                let tool = order.get(index).copied().flatten();
                let next = order
                    .iter()
                    .skip(index + 1)
                    .flatten()
                    .find(|t| tool.is_none_or(|tool| t.number != tool.number))
                    .filter(|t| !t.manual_tool_change)
                    .map(|t| t.number);
                index += 1;
                let comp = s.setup.operations.iter().find(|o| o.id == tp.operation).map(|o| o.compensation);
                let posted = match (tool, &offset) {
                    _ if crate::haas::has_no_moves(tp) => Err(crate::haas::no_moves_why(crate::op_name(&job.setups, &tp.operation))),
                    // A Manual NC entry has no tool (plan "Manual NC finish").
                    _ if crate::haas::is_manual(tp) => self.manual_or_leave_out(tp).map_err(|why| crate::haas::left_out_why(tp, &why)),
                    (None, _) => Err(format!("its tool `{}` is not in the job's tool list", tp.tool)),
                    (_, Err(why)) => Err(why.clone()),
                    _ if comp.is_some_and(|c| c != Compensation::Computer) => Err(format!(
                        "{:?} cutter compensation needs G41/G42, which this post does not write; the toolpath is the part's nominal path, so posting it would cut one tool radius into the part",
                        comp.unwrap_or(Compensation::Computer)
                    )),
                    (Some(tool), Ok(offset)) => self.toolpath_or_leave_out(tp, tool, next, offset),
                };
                if let Err(why) = posted {
                    let w = PostWarning::left_out(&tp.operation, why);
                    let shown = PostWarning { operation: Some(crate::op_name(&job.setups, &tp.operation).to_string()), ..w.clone() };
                    self.w.gap();
                    self.w.long_comment(&shown.comment());
                    self.warnings.push(w);
                }
            }
        }
        self.end();
        Ok(())
    }

    /// Writes one toolpath, or, when the control has no correct code for it, nothing at all:
    /// the program and the post's state go back to how they stood before it, so the rest of the
    /// program is posted as if it were not there. The caller writes the comment that says so.
    fn toolpath_or_leave_out(&mut self, tp: &Toolpath, tool: &Tool, next: Option<u32>, offset: &[String]) -> Result<(), String> {
        let before = self.clone();
        let from = self.w.line_count();
        let result = match self.toolpath(tp, tool, next, offset) {
            Err(e) => Err(left_out_reason(e)),
            Ok(()) => match self.w.lines_from(from).iter().find(|l| l.chars().count() > MAX_BLOCK) {
                Some(long) => {
                    let start: String = long.chars().take(40).collect();
                    Err(format!("a block is longer than the {MAX_BLOCK} characters the control reads (`{start}...`)"))
                }
                None => Ok(()),
            },
        };
        if result.is_err() {
            let warnings = std::mem::take(&mut self.warnings);
            *self = before;
            // Warnings about a left-out toolpath go with it; the others stay.
            self.warnings = warnings.into_iter().filter(|w| w.operation.as_deref() != Some(tp.operation.as_str())).collect();
        }
        result
    }

    /// A Manual NC entry between two operations (plan "Manual NC finish"), or nothing, with why,
    /// when it is a tool break check (not cited for this control yet) or doesn't check.
    ///
    /// A comment is written where it stands and changes nothing. Every other entry first finishes
    /// the operation before it (cycle off, coolant off, `M05`, Z to machine home, `G69`), writes
    /// itself, then forgets the modal state: the next operation writes its whole start again from
    /// Z home (work offset, table, `S M03`, `G43 H`, coolant), since the operator may jog or
    /// change things at a stop. After typed lines the tool in the spindle is forgotten too (a
    /// typed `M06` may have changed it), the table is no longer known to be square, and the safe
    /// line goes again. Codes: `M00`/`M01` from HA12PB0013E 3-2's M-code list (this post's `M01`
    /// before a tool change already is), `G04 P<whole thousandths>` (HT14PB0100E 8-1, as `G82`).
    fn manual_or_leave_out(&mut self, tp: &Toolpath) -> Result<(), String> {
        use solidcraft_cam_model::ManualAction;
        validate(tp)?;
        let Some(action) = tp.moves.iter().find_map(|m| match &m.kind {
            MoveKind::Manual { action } => Some(action),
            _ => None,
        }) else {
            return Err("a Manual NC entry with no entry in it".into());
        };
        solidcraft_cam_model::ManualNc { action: action.clone() }.check()?;
        let dwell_ms = match action {
            ManualAction::Comment { text } => {
                self.w.gap();
                self.w.comment(text);
                return Ok(());
            }
            ManualAction::BreakCheck { .. } => return Err(BREAK_CHECK_NOT_YET.into()),
            ManualAction::Dwell { seconds } => {
                let ms = (seconds * 1000.0).round().max(1.0);
                if !(ms.is_finite() && ms <= MAX_DWELL_MS) {
                    return Err(format!("a dwell of {seconds} s is longer than the control's dwell word holds"));
                }
                ms
            }
            _ => 0.0,
        };
        self.cancel_cycle();
        self.coolant_off();
        self.w.block(&["M05"]);
        self.shape_mode(false);
        self.retract_z();
        self.w.gap();
        let typed = matches!(action, ManualAction::PassThrough { .. });
        match action {
            ManualAction::Stop { text } => {
                self.w.comment(text);
                self.w.block(&["M00"]);
            }
            ManualAction::OptionalStop => self.w.block(&["M01"]),
            ManualAction::Dwell { .. } => self.w.block(&["G04".to_string(), format!("P{dwell_ms:.0}")]),
            ManualAction::PassThrough { lines } => {
                self.flat_plane();
                self.w.comment(&format!("MANUAL NC - {} LINES AS TYPED", lines.len()));
                for line in lines {
                    self.w.typed(line.trim());
                }
                self.tool = None;
                self.tools_seen |= !solidcraft_cam_model::manual::tools_called(lines).is_empty();
                self.square = false;
                self.angles = None;
            }
            ManualAction::Comment { .. } | ManualAction::BreakCheck { .. } => {}
        }
        if typed {
            // The typed lines may have changed the plane; this puts it back.
            self.plane_code = "G17";
            self.w.block(&["G00", "G17", "G40", "G49", "G64", "G69", "G80", "G90", "G94", "G98"]);
            self.inclined = false;
        }
        // Forget the modal state: the next operation states it all again.
        self.motion = if typed { Some("G00") } else { None };
        self.lin = [None, None, None];
        self.feed = None;
        self.cycle = None;
        self.coolant = Coolant::Off;
        self.pos = None;
        self.parked = false;
        // The operator may jog Z during a stop, and typed lines may move it: Z home is written
        // again before the next operation. A dwell moves nothing.
        self.retracted = matches!(action, ManualAction::Dwell { .. });
        Ok(())
    }

    /// One warning, listed once however many times it comes up.
    fn warn(&mut self, operation: Option<&str>, text: &str) {
        let w = PostWarning { operation: operation.map(str::to_string), text: text.to_string(), left_out: false };
        if !self.warnings.contains(&w) {
            self.warnings.push(w);
        }
    }

    /// Back to `G17` when an upright arc left `G18` or `G19` on. Every operation starts in it, and
    /// canned cycles, `G68.2` and typed lines are never run in another plane.
    fn flat_plane(&mut self) {
        if self.plane_code != "G17" {
            self.w.block(&["G17"]);
            self.plane_code = "G17";
        }
    }

    fn end(&mut self) {
        self.w.gap();
        self.cancel_cycle();
        self.coolant_off();
        self.w.block(&["M05"]);
        self.retract_z();
        // A program that ends on a tilted plane turns the table back: clear of it first.
        if !self.rotaries.is_empty() && !self.square {
            self.park();
        }
        self.square_table();
        if let Some(t) = self.hand_loaded {
            self.w.comment(&format!("REMOVE T{t} FROM THE SPINDLE"));
            if let Some(n) = self.handover {
                self.w.comment(&format!("PUT T{n} BACK BEFORE THE NEXT PROGRAM"));
            }
        }
        self.flat_plane();
        self.w.block(&["M30"]);
    }

    // ----- one toolpath ------------------------------------------------------------------------

    fn toolpath(&mut self, tp: &Toolpath, tool: &Tool, next: Option<u32>, offset: &[String]) -> Result<(), PostError> {
        let err = |m: String| PostError::Toolpath(tp.operation.clone(), m);
        // Cutter compensation (G41/G42) is not written for the Mazak yet: refused by name.
        validate(tp).and_then(|()| refuse_control_comp(tp)).map_err(err)?;
        // The Renishaw macro calls are written by the Haas post only; probing on this control
        // waits on its own sources (the Mazak's probe cycles are not cited yet).
        if let Some(i) = tp.moves.iter().position(|m| matches!(m.kind, MoveKind::ProbeMove | MoveKind::Probe { .. })) {
            return Err(err(format!("move {} is a probe move; this post does not write probing yet", i + 1)));
        }
        let rpm = tp.spindle_rpm;
        let max_rpm = self.machine().max_spindle_rpm;
        if !(rpm.is_finite() && rpm > 0.0) {
            return Err(err(format!("spindle speed {rpm} rpm is not a positive number")));
        }
        if max_rpm.is_finite() && max_rpm > 0.0 && rpm > max_rpm + 0.5 {
            self.warn(
                Some(&tp.operation),
                &format!("spindle speed {rpm:.0} rpm is above the machine's {max_rpm:.0} rpm; posted as programmed, the control decides"),
            );
        }
        if tool.length_offset == 0 {
            return Err(err(format!("tool T{} has length offset H0, which takes no tool length", tool.number)));
        }
        if tool.number == 0 {
            return Err(err("tool number 0 cannot be called with M06".into()));
        }
        coolant_codes(tp.coolant).map_err(err)?;
        let Some(first) = tp.moves.iter().position(|m| !m.kind.is_marker()) else {
            self.w.comment(&format!("{} - NO MOVES", crate::op_name(&self.job.setups, &tp.operation)));
            return Ok(());
        };
        let frame = self.classify(tp)?;
        self.rpm = rpm;
        self.clamp_noted = false;

        if self.tool != Some(tool.number) {
            self.tool_change(tool, next, tp);
        } else {
            self.w.header(&crate::header_of(&self.job.setups, tp));
        }
        let first_move = tp.moves.get(first).ok_or_else(|| err("no first move".into()))?;
        self.flat_plane();
        self.approach(tp, tool, &frame, first_move, offset)?;
        // A section named before the first move still decides how that move is cut.
        let lead = tp.moves.iter().take(first).rev().find_map(|m| match &m.kind {
            MoveKind::Section { finishing, .. } => Some(*finishing),
            _ => None,
        });
        if let Some(finishing) = lead {
            self.shape_mode(finishing);
        }
        for m in tp.moves.iter().skip(first) {
            self.one_move(tp, tool, m, &frame)?;
        }
        self.cancel_cycle();
        // G61.1 and G64 come in pairs: no toolpath leaves the mode on for the next.
        self.shape_mode(false);
        Ok(())
    }

    /// 3-axis, a flat work plane, or a tilted one (3+2).
    fn classify(&mut self, tp: &Toolpath) -> Result<Frame, PostError> {
        let err = |m: String| PostError::Toolpath(tp.operation.clone(), m);
        let up = Vec3::new(0.0, 0.0, 1.0);
        let tilted = tp.moves.iter().filter(|m| !m.kind.is_marker()).any(|m| Vec3::from(m.axis).normalized().is_some_and(|a| !same_dir(a, up)));
        if tilted {
            return Err(err(format!(
                "the tool axis changes within the toolpath. That needs tool tip point control (G43.4), which is not confirmed on machine `{}`; \
                 this post writes 3-axis and 3+2 work only",
                self.machine().id
            )));
        }
        let Some((o, x, z)) = &tp.work_plane else { return Ok(Frame::Wcs) };
        let (origin, x, y, z) = orthonormal(*o, *x, *z).map_err(err)?;
        if same_dir(z, up) {
            return Ok(Frame::Flat { origin, x, y, z });
        }
        if self.rotaries.len() < 2 {
            return Err(err(format!("the work plane tilts the tool, and machine `{}` has no two rotary axes to turn to it", self.machine().id)));
        }
        // The control works out B and C itself at G53.1, so no angle is posted as a word. The
        // machine's kinematics is still required: it refuses a plane past a limit here and not as
        // an alarm at the machine, it gives the angles the operator is told to expect before the
        // table moves, and the machine simulation of the posted program reads those same angles.
        // Without them the plane is still posted: the control solves B and C at G53.1 and alarms if
        // it cannot reach. The programmer is told, and the program carries no EXPECT comment.
        let euler = euler_angles(x, y, z).map_err(err)?;
        let solved = match self.job.kinematics {
            None => Err(format!(
                "no rotary kinematics was given for machine `{}`, so the post could not check the table reaches this work plane or say which B and C to expect",
                self.machine().id
            )),
            Some(kin) => match kin.solve(z.into(), self.angles.as_deref()) {
                Err(e) => Err(format!("the table may not reach this work plane ({e}); the control will alarm at G53.1 if it cannot")),
                Ok(a) if a.len() != self.rotaries.len() || a.iter().any(|v| !v.is_finite()) => Err(format!(
                    "the kinematics gave {} angles for {} rotary axes, so no B and C to expect are written",
                    a.len(),
                    self.rotaries.len()
                )),
                Ok(a) => Ok(a),
            },
        };
        let expect = match solved {
            Ok(a) => {
                self.angles = Some(a.clone());
                Some(a)
            }
            Err(why) => {
                self.warn(Some(&tp.operation), &why);
                None
            }
        };
        Ok(Frame::Tilted { origin, euler, expect })
    }

    fn map(&self, frame: &Frame, p: Vec3, is_point: bool) -> Vec3 {
        match frame {
            Frame::Wcs | Frame::Tilted { .. } => p,
            Frame::Flat { origin, x, y, z } => {
                let v = *x * p.x + *y * p.y + *z * p.z;
                if is_point { *origin + v } else { v }
            }
        }
    }

    fn map_point(&self, frame: &Frame, p: Vec3) -> Vec3 {
        self.map(frame, p, true)
    }

    // ----- tool change and approach ------------------------------------------------------------

    fn coolant_off(&mut self) {
        if let Ok((_, off)) = coolant_codes(self.coolant)
            && !off.is_empty()
        {
            self.w.block(&[off]);
        }
        self.coolant = Coolant::Off;
    }

    fn tool_change(&mut self, tool: &Tool, next: Option<u32>, tp: &Toolpath) {
        self.cancel_cycle();
        self.coolant_off();
        self.retract_z();
        self.park();
        self.square_table();
        self.w.header(&crate::header_of(&self.job.setups, tp));
        if self.job.options.optional_stop && self.tools_seen {
            self.w.block(&["M01"]);
        }
        self.tool = Some(tool.number);
        self.tools_seen = true;
        self.pos = None;
        if tool.manual_tool_change {
            match self.handover {
                Some(n) => self.w.comment(&format!("PUT T{n} AWAY, LOAD T{} BY HAND", tool.number)),
                None => self.w.comment(&format!("LOAD T{} BY HAND", tool.number)),
            }
            self.w.comment(&format!("T{} IN THE SPINDLE - {}", tool.number, tool.description));
            self.hand_loaded = Some(tool.number);
            return;
        }
        // Mazak's form: the tool to load, then the tool to make ready (T0: none), then M06.
        let ready = if self.job.options.prestage_next_tool { next.unwrap_or(0) } else { 0 };
        self.w.block(&[format!("T{}", tool.number), format!("T{ready}"), "M06".to_string()]);
        self.w.comment(&tool.description);
    }

    fn approach(&mut self, tp: &Toolpath, tool: &Tool, frame: &Frame, first: &Move, offset: &[String]) -> Result<(), PostError> {
        let err = |m: String| PostError::Toolpath(tp.operation.clone(), m);
        let start = match &first.kind {
            MoveKind::Rapid => Vec3::from(first.to),
            MoveKind::Cycle { retract, .. } => Vec3::new(first.to[0], first.to[1], *retract),
            _ => return Err(err("a toolpath must start with a rapid move (or a drilling cycle)".into())),
        };
        // Its feed too: started at its tool change, the control would cut at whatever ran last.
        self.feed = None;
        self.cancel_cycle();
        self.retract_z();
        let (on, _) = coolant_codes(tp.coolant).map_err(err)?;
        if self.coolant != tp.coolant {
            self.coolant_off();
        }

        let mut head: Vec<String> = vec![self.force_motion("G00"), "G90".into()];
        head.extend(offset.iter().cloned());
        match frame {
            Frame::Tilted { origin, euler, expect } => {
                self.park();
                self.w.block(&head);
                head.clear();
                // Mazak's sample cancels tool length before G68.2 and calls G43 again after G53.1.
                // Z is at home here.
                self.w.block(&["G49"]);
                let [i, j, k] = euler.map(|a| num(a, 3));
                self.w.block(&[
                    "G68.2".to_string(),
                    format!("X{}", self.len(origin.x)),
                    format!("Y{}", self.len(origin.y)),
                    format!("Z{}", self.len(origin.z)),
                    format!("I{i}"),
                    format!("J{j}"),
                    format!("K{k}"),
                ]);
                // What the table should do at the next block, for the operator to check in single
                // block before anything cuts: a different turn means the control reads the plane's
                // angles another way than this post writes them.
                if let Some(expect) = expect {
                    let turn: Vec<String> = self.rotaries.iter().zip(expect.iter()).map(|(r, a)| format!("{r}{}", num(a.to_degrees(), 3))).collect();
                    self.w.comment(&format!("EXPECT {}", turn.join(" ")));
                }
                // Turns B and C until the tool stands along the plane's Z. Z is at home.
                self.w.block(&["G53.1"]);
                self.inclined = true;
                self.square = false;
            }
            Frame::Wcs | Frame::Flat { .. } => {
                // Rotary axes square to the spindle for 3-axis work, before anything else moves.
                if !self.rotaries.is_empty() {
                    // Coming back from a tilted plane the table turns here: clear of it first.
                    if !self.square {
                        self.park();
                    }
                    head.extend(self.rotaries.iter().map(|r| format!("{r}0.")));
                    self.w.block(&head);
                    head.clear();
                    self.square = true;
                }
                self.angles = None;
            }
        }
        let p = self.map_point(frame, start);
        let mut xy = if matches!(frame, Frame::Tilted { .. }) || head.is_empty() { vec![self.force_motion("G00")] } else { head };
        xy.extend(self.xy_words(p));
        xy.push(format!("S{}", int(tp.spindle_rpm)));
        xy.push("M03".into());
        self.w.block(&xy);
        let mut z = vec!["G43".to_string(), format!("H{}", tool.length_offset)];
        z.extend(self.axis_words(p, [false, false, true], [false, false, true]));
        if !on.is_empty() {
            z.push(on.to_string());
        }
        self.w.block(&z);
        self.coolant = tp.coolant;
        self.pos = Some(start);
        Ok(())
    }

    fn cancel_cycle(&mut self) {
        if self.cycle.take().is_some() {
            self.w.block(&["G80"]);
            self.motion = None;
        }
    }

    // ----- moves -------------------------------------------------------------------------------

    #[allow(clippy::too_many_lines)]
    fn one_move(&mut self, tp: &Toolpath, tool: &Tool, m: &Move, frame: &Frame) -> Result<(), PostError> {
        let err = |s: String| PostError::Toolpath(tp.operation.clone(), s);
        let to = Vec3::from(m.to);
        match &m.kind {
            // Refused for the whole toolpath before any move is written (`toolpath`).
            MoveKind::Compensation { .. } => {
                return Err(err("cutter compensation (G41/G42) is not written for this machine yet; set its compensation to Computer".into()));
            }
            // Refused by `validate` before any line is written: the Mazak post does not write probing.
            MoveKind::ProbeMove | MoveKind::Probe { .. } => {
                return Err(err("this post does not write probing yet".into()));
            }
            // Refused by `post_one` before any line is written.
            MoveKind::Manual { .. } => return Err(err("a Manual NC entry must be its toolpath's only move".into())),
            MoveKind::Section { name, finishing } => {
                self.w.comment(name);
                self.shape_mode(*finishing);
            }
            MoveKind::TextEngrave { content, strokes, .. } => {
                self.cancel_cycle();
                if let EngraveContent::SerialNumber { .. } = content {
                    return Err(err(
                        "a serial number needs the control's own engraving cycle to count it, which this post does not write; engrave fixed text here".into(),
                    ));
                }
                for s in strokes {
                    let end = Vec3::from(s.to);
                    if !(s.to.iter().all(|c| c.is_finite())) {
                        return Err(err("an engraving stroke has a coordinate that is not a number".into()));
                    }
                    match s.kind {
                        MoveKind::Rapid => {
                            let p = self.map_point(frame, end);
                            self.rapid(p);
                        }
                        MoveKind::Linear if s.feed.is_finite() && s.feed > 0.0 => {
                            let p = self.map_point(frame, end);
                            self.linear(p, s.feed);
                        }
                        _ => return Err(err("engraving strokes must be rapid moves and lines with a feed".into())),
                    }
                    self.pos = Some(end);
                }
            }
            MoveKind::Rapid => {
                self.cancel_cycle();
                let p = self.map_point(frame, to);
                self.rapid(p);
                self.pos = Some(to);
            }
            MoveKind::Linear => {
                self.cancel_cycle();
                let p = self.map_point(frame, to);
                self.linear(p, m.feed);
                self.pos = Some(to);
            }
            MoveKind::Arc { center, normal, ccw } => {
                self.cancel_cycle();
                let start = self.pos.ok_or_else(|| err("an arc follows a drilling cycle or nothing; its start is unknown".into()))?;
                let arc = Arc::new(start, to, Vec3::from(*center), Vec3::from(*normal), *ccw).map_err(err)?;
                let n_out = self.map(frame, arc.normal, false);
                match principal_plane(n_out) {
                    Some((code, sign)) => {
                        let pieces = match self.job.options.max_arc_sweep {
                            Some(max) if max.is_finite() && max > 1.0e-3 => {
                                ((arc.sweep.abs() / max).ceil() as usize).clamp(1, crate::arc::MAX_SEGMENTS)
                            }
                            _ => 1,
                        };
                        let mut from = start;
                        let center_out = self.map_point(frame, arc.center);
                        for end in arc.ends(pieces) {
                            let s_out = self.map_point(frame, from);
                            let e_out = self.map_point(frame, end);
                            let g = if (arc.sweep > 0.0) == (sign > 0.0) { "G03" } else { "G02" };
                            let ijk = center_out - s_out;
                            let mut b = Vec::new();
                            if self.plane_code != code {
                                b.push(code.to_string());
                                self.plane_code = code;
                            }
                            b.push(self.motion_word(g));
                            b.extend(self.lin_words(e_out, [false; 3]));
                            let (l1, v1, l2, v2) = match code {
                                "G18" => ('I', ijk.x, 'K', ijk.z),
                                "G19" => ('J', ijk.y, 'K', ijk.z),
                                _ => ('I', ijk.x, 'J', ijk.y),
                            };
                            b.push(format!("{l1}{}", self.len(v1)));
                            b.push(format!("{l2}{}", self.len(v2)));
                            b.push(self.feed_word(m.feed));
                            self.w.block(&b);
                            // A G02/G03 block always carries its motion word.
                            self.motion = None;
                            from = end;
                        }
                    }
                    None => {
                        let n = arc.segments(self.job.options.chord_tolerance).map_err(err)?;
                        for end in arc.ends(n) {
                            let p = self.map_point(frame, end);
                            self.linear(p, m.feed);
                        }
                    }
                }
                self.pos = Some(to);
            }
            MoveKind::Cycle { cycle, depth, retract } => {
                if !(depth.is_finite() && *depth > 0.0) {
                    return Err(err(format!("a drilling cycle's depth {depth} is not a positive number")));
                }
                // The cycle reaches R at rapid, so an R below the hole's top would rapid the tool
                // into the part.
                if !retract.is_finite() {
                    return Err(err("a drilling cycle's R plane is not a number".into()));
                }
                if *retract < to.z - 1.0e-6 {
                    self.warn(
                        Some(&tp.operation),
                        &format!(
                            "a drilling cycle's R plane ({}) is below the hole's top ({}): the cycle rapids into the part there",
                            self.len(*retract),
                            self.len(to.z)
                        ),
                    );
                }
                self.flat_plane();
                let top = self.map_point(frame, to);
                let bottom = self.map_point(frame, to - Vec3::new(0.0, 0.0, *depth));
                let r = self.map_point(frame, Vec3::new(to.x, to.y, *retract));
                let (code, extra, feed) = match cycle {
                    DrillCycle::Bore { dwell_s } if *dwell_s > 0.0 => {
                        return Err(err("boring with a dwell (G89) is not confirmed on this control yet; set the dwell to 0".into()));
                    }
                    // G82: the dwell at the bottom in whole thousandths of a second, no decimal
                    // point (a decimal point alarms). A dwell under half a thousandth is none.
                    DrillCycle::Drill { dwell_s } if *dwell_s > 0.0 => {
                        let ms = (*dwell_s * 1000.0).round();
                        if !(ms.is_finite() && ms <= MAX_DWELL_MS) {
                            return Err(err(format!("a dwell of {dwell_s} s is longer than the control's dwell word holds")));
                        }
                        if ms < 1.0 { ("G81", String::new(), m.feed) } else { ("G82", format!("P{ms:.0}"), m.feed) }
                    }
                    DrillCycle::Drill { .. } => ("G81", String::new(), m.feed),
                    DrillCycle::Peck { peck } => ("G83", self.peck_word(tp, *peck)?, m.feed),
                    DrillCycle::ChipBreak { peck } => ("G73", self.peck_word(tp, *peck)?, m.feed),
                    DrillCycle::Tap { .. } => {
                        // The F word of G84 on this machine is the thread's pitch, the distance a
                        // turn: the tool's own pitch, or the move's feed over the spindle speed.
                        let pitch = match tool.thread_pitch {
                            Some(pitch) if pitch.is_finite() && pitch > 0.0 => pitch,
                            _ => m.feed / self.rpm,
                        };
                        ("G84", String::new(), pitch)
                    }
                    DrillCycle::Bore { .. } => ("G85", String::new(), m.feed),
                };
                if !(feed.is_finite() && feed > 0.0) {
                    return Err(err("a drilling cycle has no feed".into()));
                }
                // A tap's F is its pitch, never a feed to clamp to the machine's top feed.
                let f = if code == "G84" {
                    match self.units {
                        Units::Inch => num(feed / MM_PER_INCH, 4),
                        Units::Millimetre => num(feed, 4),
                    }
                } else {
                    self.note_clamp(feed);
                    self.feed_value(feed)
                };
                let signature = format!("{code} Z{} R{} {extra} F{f}", self.len(bottom.z), self.len(r.z));
                let mut b = Vec::new();
                if self.cycle.as_deref() == Some(signature.as_str()) {
                    b.extend(self.xy_words(top));
                } else {
                    b.push("G98".to_string());
                    b.push(code.to_string());
                    b.extend(self.xy_words(top));
                    b.push(format!("Z{}", self.len(bottom.z)));
                    self.retracted = false;
                    b.push(format!("R{}", self.len(r.z)));
                    b.push(extra);
                    b.push(format!("F{f}"));
                    self.feed = Some(f);
                    self.cycle = Some(signature);
                    self.motion = Some(code);
                }
                self.w.block(&b);
                self.pos = None;
            }
        }
        Ok(())
    }

    /// A rapid to `p` (posted frame). One that moves Z and XY is posted as two blocks, Z first
    /// when it rises and XY first when it falls, so the tool never crosses the part low however
    /// the control runs G00.
    fn rapid(&mut self, p: Vec3) {
        let xy = [self.len(p.x), self.len(p.y)];
        let z = self.len(p.z);
        let xy_moves = xy.iter().zip(self.lin.iter()).any(|(v, cur)| cur.as_deref() != Some(v.as_str()));
        let z_moves = self.lin[2].as_deref() != Some(z.as_str());
        let mut blocks: Vec<[bool; 3]> = Vec::new();
        if xy_moves && z_moves {
            let cur = self.lin[2].as_deref().and_then(|s| s.parse::<f64>().ok());
            // An unknown Z follows only a Z home move, the highest the tool can be: across first.
            let rising = match (cur, z.parse::<f64>().ok()) {
                (Some(c), Some(n)) => n > c,
                _ => false,
            };
            if rising {
                blocks.push([false, false, true]);
                blocks.push([true, true, false]);
            } else {
                blocks.push([true, true, false]);
                blocks.push([false, false, true]);
            }
        } else {
            blocks.push([true; 3]);
        }
        for include in blocks {
            let words = self.axis_words(p, include, [false; 3]);
            if !words.is_empty() {
                let mut b = vec![self.motion_word("G00")];
                b.extend(words);
                self.w.block(&b);
            }
        }
    }

    fn peck_word(&self, tp: &Toolpath, peck: f64) -> Result<String, PostError> {
        if !(peck.is_finite() && peck > 0.0) {
            return Err(PostError::Toolpath(tp.operation.clone(), format!("a peck depth {peck} is not a positive number")));
        }
        Ok(format!("Q{}", self.len(peck)))
    }

    fn linear(&mut self, p: Vec3, feed: f64) {
        let words = self.lin_words(p, [false; 3]);
        if words.is_empty() {
            return;
        }
        let mut b = vec![self.motion_word("G01")];
        b.extend(words);
        b.push(self.feed_word(feed));
        self.w.block(&b);
    }
}

// ----- helpers -------------------------------------------------------------------------------------

/// What a toolpath's error says, as the reason it was left out of the program.
fn left_out_reason(e: PostError) -> String {
    match e {
        PostError::Toolpath(_, why) | PostError::Unreachable(_, why) => why,
        other => other.to_string(),
    }
}

/// The words that select a work offset: `G54`-`G59`, or `G54.1 P` for the additional ones.
fn work_offset(offset: WorkOffset) -> Result<Vec<String>, String> {
    if !offset.is_valid() {
        return Err(format!("work offset {offset:?} does not exist on the control"));
    }
    match offset {
        WorkOffset::Standard { number } => Ok(vec![format!("G{number}")]),
        WorkOffset::Extended { p } if u16::from(p) <= MAX_ADDITIONAL_OFFSET => Ok(vec!["G54.1".into(), format!("P{p}")]),
        WorkOffset::Extended { p } => Err(format!(
            "additional work offset P{p} is past the P1 to P{MAX_ADDITIONAL_OFFSET} (G54.1) this post writes for a Mazak; use G54 to G59 or a lower P"
        )),
    }
}

/// M-codes to turn a coolant on and off, from the operating manual's M-code list (CD55SG0011E,
/// as reported in GeoOtto/proshop-project #25): M08 flood, M51 through-spindle coolant, M132
/// through-spindle air, M50 air blast, M07 mist; M09 turns all off. The shop's programs use M08,
/// M51 and M132. Each beyond flood is an option, on while its AUTO menu item is on.
fn coolant_codes(c: Coolant) -> Result<(&'static str, &'static str), String> {
    match c {
        Coolant::Off => Ok(("", "")),
        Coolant::Flood => Ok(("M08", "M09")),
        Coolant::ThroughTool => Ok(("M51", "M09")),
        Coolant::AirThroughTool => Ok(("M132", "M09")),
        Coolant::Air => Ok(("M50", "M09")),
        Coolant::Mist => Ok(("M07", "M09")),
    }
}

/// The Eulerian angles of a work plane with unit axes `x`, `y`, `z`, in degrees: the plane's
/// axes are the work offset's, turned about Z by the first angle, then about the turned X by the
/// second (0 to 180), then about the turned Z by the third (R = Rz(first) Rx(second) Rz(third)).
/// A plane whose Z is the work offset's Z, up or down, has its whole turn in the third angle, as
/// the shop's programs write a turn about Z alone. The answer is turned back into axes and
/// compared with what was asked before it is used.
pub(crate) fn euler_angles(x: Vec3, y: Vec3, z: Vec3) -> Result<[f64; 3], String> {
    let cos_tilt = z.z.clamp(-1.0, 1.0);
    let (first, second, third) = if cos_tilt > 1.0 - 1.0e-12 {
        (0.0, 0.0, x.y.atan2(x.x))
    } else if cos_tilt < -1.0 + 1.0e-12 {
        (0.0, std::f64::consts::PI, (-x.y).atan2(x.x))
    } else {
        (z.x.atan2(-z.y), cos_tilt.acos(), x.z.atan2(y.z))
    };
    let (si, ci) = first.sin_cos();
    let (sj, cj) = second.sin_cos();
    let (sk, ck) = third.sin_cos();
    let back = [
        Vec3::new(ci * ck - si * cj * sk, si * ck + ci * cj * sk, sj * sk),
        Vec3::new(-ci * sk - si * cj * ck, -si * sk + ci * cj * ck, sj * ck),
        Vec3::new(si * sj, -ci * sj, cj),
    ];
    for (asked, got) in [x, y, z].into_iter().zip(back) {
        if !((asked - got).len() < 1.0e-9) {
            return Err("the work plane's axes are not square to each other, so no Eulerian angles describe it".into());
        }
    }
    Ok([first.to_degrees(), second.to_degrees(), third.to_degrees()])
}
