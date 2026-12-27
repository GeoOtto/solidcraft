//! Reading a program this post wrote back into motions (plan "Machine simulation from the posted
//! program", step 1), so the simulation and the playback can run on the program the machine
//! will run, not only on the toolpath it was posted from.
//!
//! It reads this post's own Haas NGC dialect ([`crate::haas`]'s module doc lists it) and the
//! typed lines of a Manual NC entry, block by block, keeping the modal state as the control does
//! (Haas NGC mill operator's manual, G-code and M-code chapters):
//! - units `G20`/`G21`, `G90`/`G91`, the arc plane `G17`/`G18`/`G19`, the motion group (`G00`
//!   `G01` `G02` `G03` and the canned cycles, cancelled by `G80`), `G98`/`G99`, the feed `F` and
//!   the spindle `S` with `M03`/`M05`;
//! - the work offset (`G54`-`G59`; `G110`-`G129`, which Haas also calls `G154 P1`-`P20`; `G154
//!   Pn`), `G53` for one block, `G254` until `G255`, `G234 H` until `G49`, `G43 H`;
//! - arcs from incremental `I J K` about the plane's normal, helical when the third axis moves;
//! - canned cycles expanded into their moves at every hole, with `R` the absolute R plane and
//!   `G98` returning to the level the cycle started at (the "initial point"), `G99` to R;
//!   `G83`/`G73` pecks by `Q`, the clearance between pecks Haas Setting 22 (Can Cycle Delta Z),
//!   taken at its default [`CYCLE_DELTA_Z_IN`];
//! - under TCPC a `G01` at the machine's top feed is read as a rapid: that is how the post writes
//!   one there, since Haas allows no rapid with G234 on.
//!
//! - cutter compensation (`G41`/`G42 D` until `G40`): an operation posted with Wear or Inverse wear
//!   writes the tool's centre at nominal size, so its moves are read as written, which is where the
//!   tool goes while its wear offset is 0. [`read_back_posted`] is told which operations those are.
//!
//! Not followed move by move, and said so in a finding: engraved text (`G47`, the control's own
//! letters), the Renishaw probing cycles (`G65 P9811`..`P9816` and the angle cycle `P9843`,
//! which end where they started; the protected move `P9810` is read as a feed move), the checks
//! the control makes at the machine (`IF[...]#3000=n`, read as passing), and a turn by `G68 R#v`
//! after a check on `#v` (read as no turn until `G69`: the post turns by the angle probed at the
//! machine, within the check's tolerance; [`read_back_probed`] turns them by a value given for
//! that angle). Any other `G68` (a typed angle, or a variable with no
//! check) is unread and X and Y are unknown until `G69`; an `IF` that is not a `#3000` alarm is
//! unread. A block the reader does not know is a
//! finding with its line, never skipped silently; the blocks after it are still read. A `G41`/`G42`
//! in any other operation writes the part's edge, and the control moves the tool off it by an offset
//! the program doesn't hold: X and Y are unknown until `G40`.
//!
//! What a typed Manual NC line can hold that this post never writes, and the reader will not guess
//! at, is a finding too: an incremental (`G91`) move on an axis whose place is not known (that axis
//! becomes unknown), a canned cycle under `G91` (Haas then counts R from the initial point and Z
//! from R), a length, feed, dwell or peck word with no decimal point (the control may read `X1` as
//! 0.0001 in and `G04 P500` as milliseconds), `M04` and `M19` (not read), and a motion before any
//! `G20`/`G21` (read as inch, said once, since the control's Setting 9 may not be).

use solidcraft_cam_model::manual::{Word, words};
use solidcraft_cam_model::{Compensation, Machine, NcAxes, NcFinding, NcMode, NcMotion, NcMotionKind, NcReadBack, NcSection, WorkOffset};

use crate::format::{COMMENT_WIDTH, comment_text};
use crate::haas::MM_PER_INCH;

/// The control's length step (Haas: 4 places in inch, 3 in mm), in mm: a posted arc's ends sit on
/// its circle only to within this rounding (`NcReadBack::resolution`).
const INCH_STEP_MM: f64 = 0.00254;
const MM_STEP_MM: f64 = 0.001;

/// Haas Setting 22, Can Cycle Delta Z, at its default (inches): how far `G73` backs off after a
/// peck, and how far above the last peck's depth `G83` comes back down at rapid
/// (<https://www.haascnc.com/service/codes-settings.type=setting.machine=mill.value=S22.html>).
/// A shop setting other than this moves only those short strokes, inside the hole already cut.
pub const CYCLE_DELTA_Z_IN: f64 = 0.05;

/// Two feeds closer than this (mm/min) are the same posted feed: a feed word keeps two decimals
/// of an inch per minute.
const FEED_SAME: f64 = 0.5;

/// The most pecks one hole is expanded into; a hole needing more is not read (a peck far too
/// small for its depth is a broken program, and would make the reading endless).
const MAX_PECKS: f64 = 10_000.0;

/// Reads `text`, a program this post wrote for `machine`, back into motions. `operations` are the
/// names of the operations posted in it: a comment with one of their names (as the post writes
/// it) starts that operation's moves.
pub fn read_back(text: &str, machine: &Machine, operations: &[&str]) -> NcReadBack {
    read_back_probed(text, machine, operations, &[])
}

/// An operation's name as its comment in the program (in several vises the work offset is written
/// after it), and as [`NcMotion::section`] gives it.
#[must_use]
pub fn operation_comment(name: &str) -> String {
    comment_text(name)
}

/// [`read_back`], told each operation's cutter compensation, so the moves under `G41`/`G42` in one
/// posted with Wear or Inverse wear are followed. Two operations of one name read as one: they are
/// followed only when both write the tool's centre, and so are two of
/// [`one_name_in_vises`].
pub fn read_back_posted(text: &str, machine: &Machine, operations: &[(&str, Compensation)]) -> NcReadBack {
    let names: Vec<&str> = operations.iter().map(|(name, _)| *name).collect();
    let mut r = Reader::new(machine, &names);
    let centre = |name: &String| {
        // Not Computer: its post writes no G41, so one there was typed (Manual NC).
        let mut same = operations.iter().filter(|(o, _)| one_name_in_vises(&comment_text(o), name)).peekable();
        same.peek().is_some() && same.all(|(_, comp)| matches!(comp, Compensation::Wear | Compensation::InverseWear))
    };
    r.centre_comp = r.sections.iter().filter(|name| centre(name)).cloned().collect();
    r.read(text);
    r.out
}

/// [`read_back`], with the values the program's probed variables are taken to hold at the
/// machine (`(520, 0.3)`: `#520` holds 0.3), for a "what if the part sits turned" reading.
///
/// A `G68 X Y R#v` after its check (`IF[ABS[#v]GT<B>]#3000=...`) whose variable is given here,
/// within `B`, is followed: every move after it until `G69` is turned about X Y by the value,
/// counter-clockwise for a positive angle seen from +Z (Haas G68, G17 plane), as the control
/// turns it. The targets then are where the tool goes in the work offset's coordinates. A value
/// past `B` is a program the control stops at its check (the `#3000` alarm): the turn is read as
/// unknown, and said so. A variable not given is read unturned, as [`read_back`] does.
pub fn read_back_probed(text: &str, machine: &Machine, operations: &[&str], probed: &[(u32, f64)]) -> NcReadBack {
    let mut r = Reader::new(machine, operations);
    r.probed = probed.to_vec();
    r.read(text);
    r.out
}

/// The axes a program writes.
const AXES: [char; 5] = ['X', 'Y', 'Z', 'B', 'C'];

#[derive(Clone, Copy, PartialEq)]
enum Motion {
    Rapid,
    Linear,
    Cw,
    Ccw,
    Cycle(u32),
}

/// A canned cycle in force: its code and words, and the level it returns to with G98.
#[derive(Clone, Copy)]
struct Cycle {
    code: u32,
    z: f64,
    r: f64,
    q: Option<f64>,
    p: Option<f64>,
    initial: f64,
}

struct Reader {
    out: NcReadBack,
    line: usize,
    sections: Vec<String>,
    section: Option<String>,
    /// The axes the machine has: X Y Z and its rotaries.
    axes: Vec<char>,
    /// The machine's top feed, mm/min (0 when it has none).
    top_feed: f64,
    inch: bool,
    absolute: bool,
    /// The arc plane: 17, 18 or 19.
    plane: u32,
    motion: Option<Motion>,
    cycle: Option<Cycle>,
    return_initial: bool,
    offset: WorkOffset,
    dwo: bool,
    tcpc: bool,
    h: Option<u32>,
    feed: f64,
    spindle: f64,
    spindle_on: bool,
    tool: Option<u32>,
    staged: Option<u32>,
    /// Where each axis is, in the work offset's coordinates (with G254/G234 as in force).
    at: NcAxes,
    unknown: Vec<char>,
    /// The line being read, for a finding raised mid-block.
    text: String,
    /// Whether `G20` or `G21` has been read, and whether a motion before it was named.
    units_stated: bool,
    units_named: bool,
    /// The largest angle (degrees) each variable may hold, from the checks read so far
    /// (`IF[ABS[#520]GT<B>]#3000=...` gives `(520, B)`), for a `G68 R#520` after them.
    guards: Vec<(u32, f64)>,
    /// The value the line just before checked the same way, as written (`IF[ABS[#189-90.]GT0.5]`
    /// gives `[#189-90.]`), and the most it may be: the variable this line sets to it holds that.
    just_checked: Option<(String, f64)>,
    /// A `G68` the reader can't follow is in force: X and Y stay unknown until `G69`, so the
    /// moves under it are left out of the check rather than checked unturned.
    turned_unknown: bool,
    /// The codes in force that move the coordinates in a way the reader doesn't follow
    /// ([`Reader::shift`]): X Y Z stay unknown under them.
    shifts: Vec<u32>,
    /// The axes a `G52` has shifted and none has put back to zero yet: as [`Reader::shifts`].
    shifted: Vec<char>,
    /// The operations whose `G41`/`G42` moves are the tool's centre ([`read_back_posted`]).
    centre_comp: Vec<String>,
    /// `G41`/`G42` is in force on a part edge: X and Y stay unknown until `G40`.
    comp_edge: bool,
    /// The values the probed variables are taken to hold ([`read_back_probed`]).
    probed: Vec<(u32, f64)>,
    /// A `G68` followed by a probed value: the centre X Y (mm, in the work offset) and the angle
    /// (radians, counter-clockwise seen from +Z), until `G69`.
    turn: Option<([f64; 2], f64)>,
}

/// The words of one block, sorted out.
#[derive(Default)]
struct Block {
    g: Vec<u32>,
    m: Vec<u32>,
    /// Every other word, by letter.
    v: Vec<(char, f64)>,
}

impl Block {
    fn get(&self, letter: char) -> Option<f64> {
        self.v.iter().find(|(l, _)| *l == letter).map(|(_, v)| *v)
    }

    fn has(&self, letter: char) -> bool {
        self.get(letter).is_some()
    }
}

/// A G or M code's number, when it is a whole number (`G154`, not `G154.1`).
fn whole(v: f64) -> Option<u32> {
    (v >= 0.0 && v.fract() == 0.0 && v < 10_000.0).then_some(v as u32)
}

/// The one of `names` a comment starts: the name itself, or [`in_a_vise`].
fn section_of<'n>(names: &'n [String], text: &str) -> Option<&'n String> {
    names.iter().find(|name| *name == text).or_else(|| names.iter().filter(|name| in_a_vise(text, name)).max_by_key(|name| name.len()))
}

/// Whether `text` is `name` as a setup cut in several vises writes it: with the vise's work offset
/// after it (`FACE - G55`), as much of it as the line keeps.
fn in_a_vise(text: &str, name: &str) -> bool {
    let Some(rest) = text.strip_prefix(name) else { return false };
    // (A cut comment may have lost a space at its end too.)
    let full = text.len() + 1 >= COMMENT_WIDTH;
    if full && " - G".starts_with(rest) {
        return true;
    }
    rest.strip_prefix(" - G").is_some_and(|offset| {
        let (number, p) = offset.split_once(" P").map_or((offset, None), |(n, p)| (n, Some(p)));
        let digits = |d: &str| d.bytes().all(|b| b.is_ascii_digit());
        !number.is_empty() && digits(number) && p.is_none_or(|p| digits(p) && (full || !p.is_empty()))
    })
}

/// Whether the comments of two operations ([`operation_comment`]) can't be told apart in a setup
/// cut in several vises: the same name, or one written as the other is in a vise (`FACE - G55`
/// beside `FACE`).
#[must_use]
pub fn one_name_in_vises(a: &str, b: &str) -> bool {
    a == b || in_a_vise(a, b) || in_a_vise(b, a)
}

impl Reader {
    fn new(machine: &Machine, operations: &[&str]) -> Self {
        let top = if machine.max_feed.is_finite() && machine.max_feed > 0.0 { machine.max_feed } else { machine.rapid_feed };
        Self {
            // Read as inch until G21 says otherwise (see `inch`).
            out: NcReadBack { resolution: INCH_STEP_MM, ..NcReadBack::default() },
            line: 0,
            sections: operations.iter().map(|o| comment_text(o)).collect(),
            section: None,
            axes: AXES
                .into_iter()
                .filter(|l| !matches!(l, 'B' | 'C') || machine.head_axes.iter().chain(&machine.table_axes).any(|a| a.address == *l))
                .collect(),
            top_feed: if top.is_finite() && top > 0.0 { top } else { 0.0 },
            inch: true,
            absolute: true,
            plane: 17,
            motion: None,
            cycle: None,
            return_initial: true,
            offset: WorkOffset::Standard { number: 54 },
            dwo: false,
            tcpc: false,
            h: None,
            feed: 0.0,
            spindle: 0.0,
            spindle_on: false,
            tool: None,
            staged: None,
            at: NcAxes::default(),
            unknown: Vec::new(),
            text: String::new(),
            units_stated: false,
            units_named: false,
            guards: Vec::new(),
            just_checked: None,
            turned_unknown: false,
            shifts: Vec::new(),
            shifted: Vec::new(),
            centre_comp: Vec::new(),
            comp_edge: false,
            probed: Vec::new(),
            turn: None,
        }
    }

    /// Every line of the program, in order.
    fn read(&mut self, text: &str) {
        for (i, raw) in text.lines().enumerate() {
            self.line = i + 1;
            self.read_line(raw.trim());
        }
    }

    /// A line that is not read. The axes the machine may have moved on it ([`moved_axes`]) are not
    /// known until the program writes them again.
    fn unread(&mut self, text: &str, why: impl Into<String>) {
        // (Not a rotary the machine doesn't have: a three-axis program would never write it again.)
        let moved: Vec<char> = moved_axes(text).into_iter().filter(|l| self.axes.contains(l)).collect();
        self.lose(&moved);
        self.shift(text);
        self.out.findings.push(NcFinding::Unread { line: self.line, text: text.to_string(), why: why.into() });
    }

    /// A line not read that shifts, scales, mirrors or turns the coordinates of the moves after it:
    /// X Y Z written after it are not where they say, so they stay not known until it is taken off
    /// (`G52` at zero in every axis it shifted, `G50`, `G100`, `G15`). A `G10` or `G92` holds to the end of the program.
    fn shift(&mut self, text: &str) {
        let Ok(ws) = words(text) else { return };
        for g in ws.iter().filter(|w| w.letter == 'G').filter_map(|w| w.number.and_then(whole)) {
            let (on, off) = match g {
                52 => {
                    for w in ws.iter().filter(|w| AXES.contains(&w.letter)) {
                        self.shifted.retain(|l| *l != w.letter);
                        self.shifted.extend((w.number != Some(0.0)).then_some(w.letter));
                    }
                    continue;
                }
                10 | 92 | 51 | 101 | 16 => (Some(g), None),
                50 => (None, Some(51)),
                100 => (None, Some(101)),
                15 => (None, Some(16)),
                _ => continue,
            };
            self.shifts.retain(|s| Some(*s) != off);
            self.shifts.extend(on);
        }
    }

    /// `axes` are somewhere the reader can't know until the program writes them again.
    fn lose(&mut self, axes: &[char]) {
        for &l in axes {
            self.at.set(l, None);
            if !self.unknown.contains(&l) {
                self.unknown.push(l);
            }
        }
    }

    /// The program goes on in other coordinates where these differ from the ones in force: the
    /// places written so far say nothing about where the axes are in them.
    fn in_coordinates(&mut self, offset: WorkOffset, dwo: bool, tcpc: bool) {
        if (offset, dwo, tcpc) != (self.offset, self.dwo, self.tcpc) {
            (self.at.x, self.at.y, self.at.z) = (None, None, None);
        }
        (self.offset, self.dwo, self.tcpc) = (offset, dwo, tcpc);
    }

    /// Another length offset (or none): the tip is at another Z with the machine where it was.
    fn length_offset(&mut self, h: Option<u32>) {
        if h != self.h {
            self.at.z = None;
        }
        self.h = h;
    }

    fn mode(&self) -> NcMode {
        let offset = self.offset;
        if self.tcpc {
            NcMode::Tcpc { offset }
        } else if self.dwo {
            NcMode::Dwo { offset }
        } else {
            NcMode::Work { offset }
        }
    }

    fn push(&mut self, kind: NcMotionKind, target: NcAxes, mode: NcMode) {
        let (kind, target) = match (self.turn, mode) {
            (Some(t), NcMode::Work { .. } | NcMode::Dwo { .. } | NcMode::Tcpc { .. }) => turned(t, kind, target),
            _ => (kind, target),
        };
        self.out.motions.push(NcMotion {
            line: self.line,
            section: self.section.clone(),
            kind,
            target,
            mode,
            h: self.h,
            feed: self.feed,
            spindle: self.spindle,
            spindle_on: self.spindle_on,
            tool: self.tool,
            unknown: self.unknown.clone(),
        });
    }

    /// A motion at the current place, in the current mode.
    fn push_here(&mut self, kind: NcMotionKind) {
        let (at, mode) = (self.at, self.mode());
        self.push(kind, at, mode);
    }

    /// A move to `to` in the current mode.
    fn move_to(&mut self, kind: NcMotionKind, mut to: NcAxes) {
        if !self.units_stated && !self.units_named {
            self.units_named = true;
            self.out.findings.push(NcFinding::NotFollowed {
                line: self.line,
                what: "units not stated (no G20 or G21 before the first move): read as inch, which the control's Setting 9 may not be".into(),
            });
        }
        for l in AXES {
            if to.get(l).is_some() {
                self.unknown.retain(|u| *u != l);
            }
        }
        if self.turned_unknown || self.comp_edge {
            self.lose_xy(&mut to);
        }
        if !self.shifts.is_empty() || !self.shifted.is_empty() {
            self.lose_xy(&mut to);
            to.z = None;
            self.lose(&['Z']);
        }
        self.at = to;
        let mode = self.mode();
        self.push(kind, to, mode);
    }

    fn length(&self, v: f64) -> f64 {
        if self.inch { v * MM_PER_INCH } else { v }
    }

    fn comments(&mut self, raw: &str) {
        let mut rest = raw;
        while let Some(open) = rest.find('(') {
            let Some(close) = rest[open..].find(')') else { break };
            let text = rest[open + 1..open + close].trim().to_string();
            rest = &rest[open + close + 1..];
            if let Some(name) = section_of(&self.sections, &text) {
                self.out.sections.push(NcSection { line: self.line, name: name.clone() });
                self.section = Some(name.clone());
            } else if let Some(n) = by_hand(&text).filter(|_| !text.starts_with(crate::NOTE)) {
                self.tool = Some(n);
                self.staged = None;
                self.push_here(NcMotionKind::ToolChange { tool: n, by_hand: true });
            }
        }
    }

    fn read_line(&mut self, raw: &str) {
        if raw.is_empty() || raw == "%" {
            return;
        }
        // The program number line, `O01001 (NAME)`.
        if raw.starts_with('O') && raw[1..].chars().next().is_some_and(|c| c.is_ascii_digit()) {
            return;
        }
        let just_checked = self.just_checked.take();
        // A check the control makes at the machine, `IF[...]#3000=n(MESSAGE)`: the post writes
        // these before a turn by a probed angle. No motion; read as passing.
        if without_sequence(raw).starts_with("IF[") {
            return self.check(raw);
        }
        // A variable set (`#520=45.`): a check read before it no longer holds for that variable.
        if let Some(v) = assigned_variable(without_sequence(raw)) {
            self.guards.retain(|(g, _)| *g != v);
            let value = without_sequence(raw).split_once('=').map(|(_, value)| value.trim());
            self.guards.extend(just_checked.filter(|(checked, _)| value == Some(checked.as_str())).map(|(_, most)| (v, most)));
        }
        let ws = match words(raw) {
            Ok(w) => w,
            Err(e) => return self.unread(raw, e),
        };
        if ws.iter().any(|w| w.letter == 'G' && w.number == Some(68.0)) {
            return self.turn(raw, &ws);
        }
        if ws.iter().any(|w| w.letter == 'G' && w.number == Some(10.0)) {
            return self.offset_c(raw, &ws);
        }
        self.text = raw.to_string();
        // P is a number, not a length or time, on these: `G154 P7`, `G65 P9810`, `G47 P0`, `G187 P3`.
        let p_counts = !ws.iter().any(|w| w.letter == 'G' && matches!(w.number, Some(n) if [154.0, 65.0, 47.0, 187.0].contains(&n)));
        if let Some(l) = pointless(raw, if p_counts { "XYZIJKRQPF" } else { "XYZIJKRQF" }) {
            return self.unread(
                raw,
                format!("the {l} word has no decimal point: write it with one (the control may read it in ten-thousandths or milliseconds)"),
            );
        }
        // A G47 block carries its text as a comment in its middle: never a section name.
        if !ws.iter().any(|w| w.letter == 'G' && w.number == Some(47.0)) {
            self.comments(raw);
        }
        if ws.is_empty() {
            return;
        }
        let mut b = Block::default();
        for Word { letter, number } in ws {
            let Some(v) = number else {
                return self.unread(raw, format!("the {letter} word holds no plain number"));
            };
            match letter {
                'N' => {}
                'G' => match whole(v) {
                    Some(g) => b.g.push(g),
                    None => return self.unread(raw, format!("G{v} is not a code this reader knows")),
                },
                'M' => match whole(v) {
                    Some(m) => b.m.push(m),
                    None => return self.unread(raw, format!("M{v} is not a code this reader knows")),
                },
                l if b.has(l) => return self.unread(raw, format!("two {l} words in one block")),
                l => b.v.push((l, v)),
            }
        }
        if let Err(why) = self.block(&b) {
            self.unread(raw, why);
        }
    }

    /// Names `what` when it runs outside the XY plane: the post always writes `G17` before it, and
    /// it is read as if it had.
    fn needs_g17(&mut self, what: &str) {
        if self.plane != 17 {
            let what = format!("{what} with G{} in force: it needs G17, and is read as if it had it", self.plane);
            self.out.findings.push(NcFinding::NotFollowed { line: self.line, what });
        }
    }

    /// One block: its modal codes, then its motion. An error leaves the modal state as the codes
    /// before the error set it.
    fn block(&mut self, b: &Block) -> Result<(), String> {
        if b.g.contains(&65) {
            self.needs_g17("a macro call");
            return self.macro_call(b);
        }
        let mut machine = false;
        let mut home = false;
        let mut motion = None;
        let mut engrave = false;
        let mut dwell = false;
        let mut comp = None;
        for &g in &b.g {
            match g {
                0 => motion = Some(Motion::Rapid),
                1 => motion = Some(Motion::Linear),
                2 => motion = Some(Motion::Cw),
                3 => motion = Some(Motion::Ccw),
                4 => dwell = true,
                17..=19 => self.plane = g,
                20 => {
                    self.inch = true;
                    self.units_stated = true;
                }
                21 => {
                    self.inch = false;
                    self.units_stated = true;
                    self.out.resolution = self.out.resolution.min(MM_STEP_MM);
                }
                28 => home = true,
                // G69 ends a G68 turn (see `turn`). After one the reader couldn't follow, X and
                // Y stay unknown until a move names them again.
                69 => {
                    self.turned_unknown = false;
                    self.turn = None;
                }
                40 => self.comp_edge = false,
                41 | 42 => comp = Some(g),
                94 => {}
                43 => {
                    let h = b.get('H').and_then(whole).ok_or("G43 has no H word")?;
                    self.length_offset(Some(h));
                }
                47 => engrave = true,
                49 => {
                    self.length_offset(None);
                    self.in_coordinates(self.offset, self.dwo, false);
                }
                53 => machine = true,
                54..=59 => self.in_coordinates(WorkOffset::Standard { number: g as u8 }, self.dwo, self.tcpc),
                110..=129 => self.in_coordinates(WorkOffset::Extended { p: (g - 109) as u8 }, self.dwo, self.tcpc),
                154 => {
                    let p = b.get('P').and_then(whole).filter(|p| (1..=99).contains(p)).ok_or("G154 needs P1 to P99")?;
                    self.in_coordinates(WorkOffset::Extended { p: p as u8 }, self.dwo, self.tcpc);
                }
                80 => {
                    self.cycle = None;
                    self.motion = None;
                }
                81 | 82 | 83 | 73 | 84 | 85 | 89 => motion = Some(Motion::Cycle(g)),
                90 => self.absolute = true,
                91 => self.absolute = false,
                98 => self.return_initial = true,
                99 => self.return_initial = false,
                187 => {}
                234 => {
                    let h = b.get('H').and_then(whole).ok_or("G234 has no H word")?;
                    self.length_offset(Some(h));
                    self.in_coordinates(self.offset, self.dwo, true);
                }
                254 => self.in_coordinates(self.offset, true, self.tcpc),
                255 => self.in_coordinates(self.offset, false, self.tcpc),
                93 => return Err("inverse time feed (G93) is not read yet".into()),
                g => return Err(format!("G{g} is not a code this reader knows")),
            }
        }
        if let Some(g) = comp {
            self.compensation(g, b, motion.or(self.motion))?;
        }
        if let Some(f) = b.get('F') {
            self.feed = self.length(f);
        }
        if let Some(s) = b.get('S') {
            self.spindle = s;
        }
        if let Some(t) = b.get('T').and_then(whole) {
            self.staged = Some(t);
        }
        for &m in &b.m {
            match m {
                3 => self.spindle_on = true,
                6 => {
                    let t = self.staged.ok_or("M06 with no tool called")?;
                    self.tool = Some(t);
                    self.push_here(NcMotionKind::ToolChange { tool: t, by_hand: false });
                }
                // Coolant on and off (flood, through the tool, air, air through the tool), the
                // rotary brakes: no motion.
                8 | 9 | 10 | 11 | 12 | 13 | 73 | 74 | 83 | 84 | 88 | 89 => {}
                _ => {}
            }
        }
        // Stops and the spindle stop come after the block's motion; checked below.
        if engrave || matches!(motion, Some(Motion::Cycle(_))) {
            self.needs_g17(if engrave { "G47" } else { "a canned cycle" });
        }
        if engrave {
            self.engrave(b)?;
        } else if dwell {
            let p = b.get('P').ok_or("G04 has no P word")?;
            self.push_here(NcMotionKind::Dwell { seconds: p });
        } else if home {
            self.home(b)?;
        } else if machine {
            self.machine_move(b, motion)?;
        } else {
            if let Some(m) = motion {
                self.motion = Some(m);
            }
            self.motion(b)?;
        }
        for &m in &b.m {
            match m {
                0 => self.push_here(NcMotionKind::Stop { optional: false }),
                1 => self.push_here(NcMotionKind::Stop { optional: true }),
                5 => {
                    self.spindle_on = false;
                    self.push_here(NcMotionKind::SpindleStop);
                }
                30 => self.push_here(NcMotionKind::ProgramEnd),
                3 | 6 | 8 | 9 | 10 | 11 | 12 | 13 | 73 | 74 | 83 | 84 | 88 | 89 => {}
                m => return Err(format!("M{m} is not a code this reader knows")),
            }
        }
        Ok(())
    }

    /// `G41`/`G42 D`: nothing to follow where the program's X and Y are the tool's centre; else they
    /// are lost until `G40`.
    fn compensation(&mut self, g: u32, b: &Block, motion: Option<Motion>) -> Result<(), String> {
        if !self.section.as_ref().is_some_and(|name| self.centre_comp.contains(name)) {
            self.comp_edge = true;
            let what = format!("G{g}: the control moves the tool off the programmed line by its offset, which the program doesn't hold");
            self.out.findings.push(NcFinding::NotFollowed { line: self.line, what });
        }
        self.needs_g17("cutter compensation");
        if b.get('D').and_then(whole).is_none() {
            return Err(format!("G{g} has no D word"));
        }
        if !matches!(motion, Some(Motion::Rapid | Motion::Linear)) {
            return Err(format!("G{g} comes on over a straight move, not on an arc or in a cycle"));
        }
        Ok(())
    }

    /// The axes a block's words put the machine at, in the current coordinates. An incremental
    /// word on an axis whose place is not known moves the machine somewhere nobody knows: that
    /// axis becomes unknown, and the line is named.
    fn target(&mut self, b: &Block) -> NcAxes {
        let mut to = self.at;
        let mut lost = Vec::new();
        for l in AXES {
            let Some(v) = b.get(l) else { continue };
            let v = if matches!(l, 'B' | 'C') { v.to_radians() } else { self.length(v) };
            let now = if self.absolute { Some(v) } else { self.at.get(l).map(|a| a + v) };
            if now.is_none() {
                lost.push(l);
            }
            to.set(l, now);
        }
        if !lost.is_empty() {
            let names: String = lost.iter().collect();
            let text = self.text.clone();
            self.unread(&text, format!("an incremental (G91) move on {names} from a place not known: {names} not known after it"));
        }
        to
    }

    fn has_axes(b: &Block) -> bool {
        AXES.iter().any(|&l| b.has(l))
    }

    fn motion(&mut self, b: &Block) -> Result<(), String> {
        if !Self::has_axes(b) {
            // A cycle with only its words changed and no hole, or a modal-only block.
            if let Some(Motion::Cycle(code)) = self.motion
                && b.g.contains(&code)
            {
                return Err(format!("G{code} has no hole position"));
            }
            return Ok(());
        }
        let Some(m) = self.motion else {
            return Err("axis words with no motion code in force".into());
        };
        let to = self.target(b);
        match m {
            Motion::Rapid => self.move_to(NcMotionKind::Rapid, to),
            Motion::Linear => {
                let rapid = self.tcpc && self.top_feed > 0.0 && (self.feed - self.top_feed).abs() < FEED_SAME;
                self.move_to(if rapid { NcMotionKind::Rapid } else { NcMotionKind::Linear }, to);
            }
            // Off the arc by an offset nobody knows here: only where Z ends is known.
            Motion::Cw | Motion::Ccw if self.comp_edge => self.move_to(NcMotionKind::Linear, to),
            Motion::Cw | Motion::Ccw => {
                let start = self.at.xyz().ok_or("an arc whose start is not known")?;
                // The plane's two offset words, which axes they are, and its normal.
                let (a, c, n) = match self.plane {
                    18 => (['I', 'K'], [0, 2], [0.0, 1.0, 0.0]),
                    19 => (['J', 'K'], [1, 2], [1.0, 0.0, 0.0]),
                    _ => (['I', 'J'], [0, 1], [0.0, 0.0, 1.0]),
                };
                if b.has('R') {
                    return Err("an arc by R is not read; this post writes I J K".into());
                }
                let mut center = start;
                for (l, k) in a.iter().zip(c) {
                    center[k] += self.length(b.get(*l).unwrap_or(0.0));
                }
                self.move_to(NcMotionKind::Arc { center, normal: n, ccw: m == Motion::Ccw }, to);
            }
            Motion::Cycle(code) => self.cycle_hole(code, b, to)?,
        }
        Ok(())
    }

    /// One hole of a canned cycle, expanded (Haas mill G-codes, G73-G89).
    fn cycle_hole(&mut self, code: u32, b: &Block, to: NcAxes) -> Result<(), String> {
        if !self.absolute {
            return Err(format!("G{code} under G91 (R counted from the initial point, Z from R) is not read; this post writes cycles in G90"));
        }
        let fresh = b.g.contains(&code) || self.cycle.is_none_or(|c| c.code != code);
        let cyc = if fresh {
            let z = b.get('Z').map(|v| self.length(v)).or(self.cycle.map(|c| c.z)).ok_or("a canned cycle with no Z")?;
            let r = b.get('R').map(|v| self.length(v)).or(self.cycle.map(|c| c.r)).ok_or("a canned cycle with no R")?;
            let initial = match self.cycle {
                Some(c) => c.initial,
                None => self.at.z.ok_or("a canned cycle whose starting height is not known")?,
            };
            let q = b.get('Q').map(|v| self.length(v)).or(self.cycle.and_then(|c| c.q));
            let p = b.get('P').or(self.cycle.and_then(|c| c.p));
            Cycle { code, z, r, q, p, initial }
        } else {
            let mut c = self.cycle.ok_or("a hole with no cycle in force")?;
            if let Some(v) = b.get('Z') {
                c.z = self.length(v);
            }
            if let Some(v) = b.get('R') {
                c.r = self.length(v);
            }
            c
        };
        self.cycle = Some(cyc);
        if !matches!(code, 81 | 82 | 85 | 89 | 84) && cyc.q.is_none_or(|q| q <= 0.0) {
            return Err(format!("G{code} needs a peck Q above zero"));
        }
        if let Some(n) = cyc.q.filter(|_| matches!(code, 83 | 73)).map(|q| (cyc.r - cyc.z) / q)
            && (n.is_nan() || n > MAX_PECKS)
        {
            return Err(format!("G{code} would take more than {MAX_PECKS} pecks"));
        }
        if !(cyc.z.is_finite() && cyc.r.is_finite()) || cyc.z > cyc.r {
            return Err("the hole's bottom Z is above its R plane".into());
        }
        let (x, y) = (to.x.ok_or("a hole whose X is not known")?, to.y.ok_or("a hole whose Y is not known")?);
        let here = self.at.z.ok_or("a hole whose starting height is not known")?;
        let at = |z: f64| NcAxes { x: Some(x), y: Some(y), z: Some(z), ..to };
        self.move_to(NcMotionKind::Rapid, at(here));
        self.move_to(NcMotionKind::Rapid, at(cyc.r));
        let back = if self.return_initial { cyc.initial.max(cyc.r) } else { cyc.r };
        let delta = self.length_in(CYCLE_DELTA_Z_IN);
        let dwell = |r: &mut Self| {
            if let Some(p) = cyc.p.filter(|p| *p > 0.0) {
                r.push_here(NcMotionKind::Dwell { seconds: p });
            }
        };
        match code {
            81 | 82 => {
                self.move_to(NcMotionKind::Linear, at(cyc.z));
                if code == 82 {
                    dwell(self);
                }
                self.move_to(NcMotionKind::Rapid, at(back));
            }
            83 | 73 => {
                let q = cyc.q.unwrap_or(1.0);
                let mut depth = cyc.r;
                while depth > cyc.z + 1.0e-9 {
                    let next = (depth - q).max(cyc.z);
                    if code == 83 && depth < cyc.r {
                        // Out to R to clear the chips, then back down to just above the last depth.
                        self.move_to(NcMotionKind::Rapid, at(cyc.r));
                        self.move_to(NcMotionKind::Rapid, at((depth + delta).min(cyc.r)));
                    }
                    self.move_to(NcMotionKind::Linear, at(next));
                    if code == 73 && next > cyc.z + 1.0e-9 {
                        // Backs off a little to break the chip, then feeds on.
                        self.move_to(NcMotionKind::Rapid, at((next + delta).min(cyc.r)));
                    }
                    depth = next;
                }
                self.move_to(NcMotionKind::Rapid, at(back));
            }
            84 | 85 | 89 => {
                self.move_to(NcMotionKind::Linear, at(cyc.z));
                if code == 89 {
                    dwell(self);
                }
                // Tapping reverses the spindle and feeds out at the pitch; boring feeds out.
                self.move_to(NcMotionKind::Linear, at(cyc.r));
                if back > cyc.r {
                    self.move_to(NcMotionKind::Rapid, at(back));
                }
            }
            _ => return Err(format!("G{code} is not a cycle this reader knows")),
        }
        Ok(())
    }

    fn length_in(&self, inches: f64) -> f64 {
        inches * MM_PER_INCH
    }

    /// `G53`: the named axes to a machine position, this block only. Afterwards those axes are
    /// not known in work coordinates.
    fn machine_move(&mut self, b: &Block, motion: Option<Motion>) -> Result<(), String> {
        if !matches!(motion.or(self.motion), Some(Motion::Rapid | Motion::Linear)) {
            return Err("G53 with no G00 or G01".into());
        }
        if !self.absolute {
            return Err("G53 in incremental (G91)".into());
        }
        if let Some(m) = motion {
            self.motion = Some(m);
        }
        let mut words = NcAxes::default();
        for l in AXES {
            if let Some(v) = b.get(l) {
                words.set(l, Some(if matches!(l, 'B' | 'C') { v.to_radians() } else { self.length(v) }));
                self.at.set(l, None);
                self.unknown.retain(|u| *u != l);
            }
        }
        let kind = if matches!(motion.or(self.motion), Some(Motion::Linear)) { NcMotionKind::Linear } else { NcMotionKind::Rapid };
        self.push(kind, words, NcMode::Machine);
        Ok(())
    }

    /// `G91 G28 <axes>`: the named axes go home (machine zero; a rotary the short way with
    /// Setting 108 on, the way the post rewinds a wound C).
    fn home(&mut self, b: &Block) -> Result<(), String> {
        if self.absolute {
            return Err("G28 in absolute (G90) moves through a work position first; this post writes G91 G28".into());
        }
        let axes: Vec<char> = AXES.into_iter().filter(|&l| b.has(l)).collect();
        if axes.is_empty() {
            return Err("G28 names no axis".into());
        }
        let mut words = NcAxes::default();
        for &l in &axes {
            words.set(l, Some(0.0));
            // Home is machine zero: a rotary's work zero under the UMC's offsets is machine zero
            // in C (the post's rewinds) but X Y Z are not known in work coordinates.
            self.at.set(l, if matches!(l, 'B' | 'C') { Some(0.0) } else { None });
            self.unknown.retain(|u| *u != l);
        }
        self.push(NcMotionKind::Home { axes }, words, NcMode::Machine);
        Ok(())
    }

    /// `G47`: engraved text, not followed. The tool ends at the R plane over the last letter.
    fn engrave(&mut self, b: &Block) -> Result<(), String> {
        let x = b.get('X').map(|v| self.length(v)).or(self.at.x).ok_or("G47 with no X")?;
        let y = b.get('Y').map(|v| self.length(v)).or(self.at.y).ok_or("G47 with no Y")?;
        let r = b.get('R').map(|v| self.length(v)).ok_or("G47 with no R")?;
        let z = b.get('Z').map(|v| self.length(v)).ok_or("G47 with no Z")?;
        let start = NcAxes { x: Some(x), y: Some(y), z: Some(r), ..self.at };
        self.move_to(NcMotionKind::Rapid, start);
        self.at.z = Some(r);
        self.lose(&['X', 'Y']);
        self.push_here(NcMotionKind::Engrave { start: [x, y, r], depth: z, retract: r });
        self.out.findings.push(NcFinding::NotFollowed {
            line: self.line,
            what: "engraved text (G47): the control's own letters, checked from the toolpath".into(),
        });
        // The post cancels it with G80 on the next line.
        self.motion = None;
        Ok(())
    }

    /// `G65 P<n>`: a Renishaw probing macro.
    /// `IF[<condition>]#3000=n(MESSAGE)`: an alarm the control raises at the machine when the
    /// condition holds. Read as not raised, and said so. The post's guard before a turn,
    /// `IF[ABS[#520]GT<B>]`, also gives the largest angle `#520` can hold. Any other `IF`
    /// (a `GOTO`, a variable set) is a branch the reader can't follow: unread.
    fn check(&mut self, raw: &str) {
        self.text = raw.to_string();
        let Some((condition, then)) = if_parts(without_sequence(raw)) else {
            return self.unread(raw, "an IF the reader can't take apart");
        };
        // #3006 is the control's message stop: the program waits and goes on at Cycle Start.
        if !["#3000=", "#3006="].iter().any(|stop| then.trim_start().starts_with(stop)) {
            return self.unread(raw, "an IF that does more than raise an alarm or a stop (#3000, #3006): the reader can't follow it");
        }
        if let Some(guard) = guard(condition) {
            self.guards.retain(|(v, _)| *v != guard.0);
            self.guards.push(guard);
        }
        self.just_checked = checked_value(condition);
        self.out.findings.push(NcFinding::NotFollowed {
            line: self.line,
            what: "a check the control makes at the machine (IF ... #3000 alarm or #3006 stop): read as passing".into(),
        });
    }

    /// `G68 X Y R`: the control turns the moves after it about X Y by R until `G69`. The post
    /// writes `R#520`, the angle probed at the machine, after a check that alarms when `#520` is
    /// over the tolerance: the moves are read unturned, and said so with how far the turn may
    /// be. Any other `G68` (a typed angle, a variable with no check on it) is unread, and the
    /// moves under it are left out of the check (X and Y unknown) until `G69`.
    fn turn(&mut self, raw: &str, ws: &[Word]) {
        self.text = raw.to_string();
        if let Some(w) = ws.iter().find(|w| !(matches!(w.letter, 'N' | 'X' | 'Y' | 'R') || (w.letter == 'G' && w.number == Some(68.0)))) {
            return self.leave_turned(raw, format!("a G68 block with {} in it is not a code this reader knows", w.letter));
        }
        if let Some(r) = ws.iter().find(|w| w.letter == 'R').and_then(|w| w.number) {
            return self.leave_turned(raw, format!("G68 turns the moves after it by {r} degrees, which this reader doesn't do"));
        }
        let limit = r_variable(raw).and_then(|v| self.guards.iter().find(|(g, _)| *g == v).map(|(_, b)| *b));
        let Some(b) = limit else {
            return self.leave_turned(raw, "G68 turns the moves after it by an angle with no check on it before (IF[ABS[#n]GT...]#3000)");
        };
        let value = r_variable(raw).and_then(|v| self.probed.iter().find(|(p, _)| *p == v).map(|(_, a)| *a));
        if let Some(a) = value {
            if !a.is_finite() || a.abs() > b {
                return self.leave_turned(
                    raw,
                    format!("the check before it stops the program here (#3000 alarm): the angle taken, {a} degrees, is past its {b} degrees"),
                );
            }
            let at = |l: char| ws.iter().find(|w| w.letter == l).and_then(|w| w.number);
            let (Some(x), Some(y)) = (at('X'), at('Y')) else {
                return self.leave_turned(raw, "G68 with no X or Y: the centre of the turn is not written");
            };
            if self.plane != 17 {
                return self.leave_turned(raw, "G68 outside the XY plane (G17)");
            }
            self.turn = Some(([self.length(x), self.length(y)], a.to_radians()));
            self.out.findings.push(NcFinding::NotFollowed {
                line: self.line,
                what: format!("G68 turns the moves after it by the angle probed at the machine, taken here as {a} degrees (up to {b}, the check before it), until G69"),
            });
            return;
        }
        self.out.findings.push(NcFinding::NotFollowed {
            line: self.line,
            what: format!("G68 turns the moves after it by the angle probed at the machine, up to {b} degrees (the check before it) until G69: they are read unturned"),
        });
    }

    /// `G10 L2|L20 P<n> G91 C#v`: the post adds the angle probed at the machine to the work
    /// offset's C, after a check that alarms when `#v` is over the tolerance (angle plan step 6).
    /// The moves after it are read with C as written, not turned by that angle, and said so with
    /// how far it may be. `G10 ... G91 C-#v` takes it back off after the setup's last operation.
    /// `G91` stays in force, as at the control (the post writes `G90` next). Any other `G10`
    /// changes an offset the reader doesn't follow: unread.
    fn offset_c(&mut self, raw: &str, ws: &[Word]) {
        self.text = raw.to_string();
        let is = |w: &Word, l: char, n: f64| w.letter == l && w.number == Some(n);
        let known = ws.iter().all(|w| {
            w.letter == 'N' || w.letter == 'P' || w.letter == 'C' || is(w, 'G', 10.0) || is(w, 'G', 91.0) || is(w, 'L', 2.0) || is(w, 'L', 20.0)
        });
        let limit = c_variable(raw).and_then(|v| self.guards.iter().find(|(g, _)| *g == v).map(|(_, b)| *b));
        let incremental = ws.iter().any(|w| is(w, 'G', 91.0));
        // `C-#v`: the post taking the angle back off after the setup's last operation.
        let back_off = raw.contains("C-#") && c_variable(raw).is_some();
        match (known && incremental, limit) {
            (true, _) if back_off => {
                self.absolute = false;
                self.out.findings.push(NcFinding::NotFollowed {
                    line: self.line,
                    what: "G10 takes the angle probed at the machine back off the work offset's C".into(),
                });
            }
            (true, Some(b)) => {
                self.absolute = false;
                self.out.findings.push(NcFinding::NotFollowed {
                    line: self.line,
                    what: format!(
                        "G10 adds the angle probed at the machine, up to {b} degrees (the check before it), to the work offset's C: the moves after it are read with C as written"
                    ),
                });
            }
            _ => self.unread(raw, "G10 changes a work offset by a value this reader doesn't follow"),
        }
    }

    /// A `G68` the reader can't follow: unread, and X and Y unknown until `G69`.
    fn leave_turned(&mut self, raw: &str, why: impl Into<String>) {
        self.unread(raw, format!("{}: the moves until G69 are not checked", why.into()));
        self.turned_unknown = true;
        let mut at = self.at;
        self.lose_xy(&mut at);
        self.at = at;
    }

    /// X and Y not known in `to` (under a turn the reader can't follow).
    fn lose_xy(&mut self, to: &mut NcAxes) {
        for l in ['X', 'Y'] {
            to.set(l, None);
            if !self.unknown.contains(&l) {
                self.unknown.push(l);
            }
        }
    }

    fn macro_call(&mut self, b: &Block) -> Result<(), String> {
        let p = b.get('P').and_then(whole).ok_or("G65 with no program number")?;
        match p {
            // Probe on and off: no motion.
            9832 | 9833 => {}
            9810 => {
                let to = self.target(b);
                if let Some(f) = b.get('F') {
                    self.feed = self.length(f);
                }
                self.move_to(NcMotionKind::Linear, to);
            }
            9811..=9816 | 9843 => {
                self.push_here(NcMotionKind::Probe { program: p });
                self.out.findings.push(NcFinding::NotFollowed {
                    line: self.line,
                    what: format!("probing cycle P{p}: its touch moves are the macro's own; it ends where it started"),
                });
            }
            _ => return Err(format!("G65 P{p} is not a macro this reader knows")),
        }
        Ok(())
    }
}

/// `kind` and `target` turned by a `G68` in force (centre, angle in radians, counter-clockwise
/// seen from +Z): X Y about the centre (both unknown when either is), and an arc's centre and
/// axis, an engraving's start, with them.
fn turned((c, a): ([f64; 2], f64), kind: NcMotionKind, mut target: NcAxes) -> (NcMotionKind, NcAxes) {
    let (s, k) = a.sin_cos();
    let point = |p: [f64; 2]| [c[0] + k * (p[0] - c[0]) - s * (p[1] - c[1]), c[1] + s * (p[0] - c[0]) + k * (p[1] - c[1])];
    let (x, y) = match (target.x, target.y) {
        (Some(x), Some(y)) => {
            let p = point([x, y]);
            (Some(p[0]), Some(p[1]))
        }
        _ => (None, None),
    };
    target.x = x;
    target.y = y;
    let kind = match kind {
        NcMotionKind::Arc { center, normal, ccw } => {
            let p = point([center[0], center[1]]);
            let n = [k * normal[0] - s * normal[1], s * normal[0] + k * normal[1], normal[2]];
            NcMotionKind::Arc { center: [p[0], p[1], center[2]], normal: n, ccw }
        }
        NcMotionKind::Engrave { start, depth, retract } => {
            let p = point([start[0], start[1]]);
            NcMotionKind::Engrave { start: [p[0], p[1], start[2]], depth, retract }
        }
        other => other,
    };
    (kind, target)
}

/// `IF[<condition>]<then>` split at the bracket that closes the condition.
fn if_parts(t: &str) -> Option<(&str, &str)> {
    let rest = t.strip_prefix("IF[")?;
    let mut depth = 1;
    for (i, c) in rest.char_indices() {
        match c {
            '[' => depth += 1,
            ']' => {
                depth -= 1;
                if depth == 0 {
                    return Some((&rest[..i], &rest[i + 1..]));
                }
            }
            _ => {}
        }
    }
    None
}

/// `ABS[#v]GT<b>`: variable `v` may hold at most `b`, either way.
fn guard(condition: &str) -> Option<(u32, f64)> {
    let rest = condition.trim().strip_prefix("ABS[#")?;
    let (v, rest) = rest.split_once(']')?;
    let b = rest.trim().strip_prefix("GT")?.trim().parse::<f64>().ok()?;
    let v = v.trim().parse().ok()?;
    (b.is_finite() && b >= 0.0).then_some((v, b))
}

/// `ABS[<value>]GT<b>`: the value as an assignment writes it, brackets and all, and its most.
fn checked_value(condition: &str) -> Option<(String, f64)> {
    let (value, most) = condition.trim().strip_prefix("ABS")?.rsplit_once("]GT")?;
    let most = most.trim().parse::<f64>().ok()?;
    (most.is_finite() && most >= 0.0).then(|| (format!("{value}]"), most))
}

/// The variable a line sets, `#v=...`.
fn assigned_variable(t: &str) -> Option<u32> {
    let rest = t.strip_prefix('#')?;
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    rest[digits.len()..].trim_start().starts_with('=').then_some(())?;
    digits.parse().ok()
}

/// The variable in a block's `R#v`.
fn r_variable(raw: &str) -> Option<u32> {
    let rest = &raw[raw.find("R#")? + 2..];
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    digits.parse().ok()
}

/// The variable of a `C#v` word.
fn c_variable(raw: &str) -> Option<u32> {
    let at = raw.find("C#").map(|i| i + 2).or_else(|| raw.find("C-#").map(|i| i + 3))?;
    let rest = &raw[at..];
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    digits.parse().ok()
}

/// The axes a line may have moved: those it writes, outside its comments, with a number, a variable
/// or an expression (`X1.`, `Y-.5`, `Z#101`, `B[#1+2.]`). All of them on a line that runs another
/// program (`M96` to `M99`, `G65`) or jumps to another line (`GOTO`, `WHILE`, `DO`, `END`), which
/// leaves them where it likes, or sends home the axes it doesn't name (`G28`, `G29`, `G30`).
fn moved_axes(raw: &str) -> Vec<char> {
    let mut out = Vec::new();
    let text = outside_comments(raw);
    let mut elsewhere = ["GOTO", "WHILE", "DO", "END"].iter().any(|w| text.contains(w));
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            l if AXES.contains(&l) && chars.peek().is_some_and(|n| n.is_ascii_digit() || matches!(n, '.' | '+' | '-' | '#' | '[')) => {
                out.push(l);
            }
            'G' | 'M' => {
                let mut code = String::new();
                while let Some(d) = chars.next_if(char::is_ascii_digit) {
                    code.push(d);
                }
                let code = code.parse::<u32>().ok();
                elsewhere |= if c == 'G' { matches!(code, Some(28..=30 | 65)) } else { matches!(code, Some(96..=99)) };
            }
            _ => {}
        }
    }
    if elsewhere { AXES.to_vec() } else { out }
}

/// `raw` in capitals, without its comments and spaces.
fn outside_comments(raw: &str) -> String {
    let mut depth = 0;
    raw.chars()
        .filter(|c| {
            match c {
                '(' => depth += 1,
                ')' => depth -= 1,
                _ => return depth <= 0 && *c != ' ',
            }
            false
        })
        .map(|c| c.to_ascii_uppercase())
        .collect()
}

/// `raw` without a leading sequence number (`N120 `).
fn without_sequence(raw: &str) -> &str {
    let t = raw.trim_start();
    match t.strip_prefix('N') {
        Some(rest) if rest.starts_with(|c: char| c.is_ascii_digit()) => rest.trim_start_matches(|c: char| c.is_ascii_digit()).trim_start(),
        _ => t,
    }
}

/// The first of `letters` whose number is written with no decimal point, outside comments and
/// expressions (`X1` but not `X1.`, `X.5` or `(X1)`).
fn pointless(raw: &str, letters: &str) -> Option<char> {
    let chars: Vec<char> = raw.chars().collect();
    let mut i = 0;
    let mut depth = (0, 0);
    while i < chars.len() {
        let c = chars[i];
        i += 1;
        match c {
            '(' => depth.0 += 1,
            ')' => depth.0 -= 1,
            '[' => depth.1 += 1,
            ']' => depth.1 -= 1,
            l if depth == (0, 0) && letters.contains(l.to_ascii_uppercase()) => {
                while chars.get(i).is_some_and(|c| *c == ' ') {
                    i += 1;
                }
                let start = i;
                while chars.get(i).is_some_and(|c| c.is_ascii_digit() || matches!(c, '.' | '+' | '-')) {
                    i += 1;
                }
                let number = &chars[start..i];
                if number.iter().any(char::is_ascii_digit) && !number.contains(&'.') {
                    return Some(l.to_ascii_uppercase());
                }
            }
            _ => {}
        }
    }
    None
}

/// `n` from a post comment `LOAD Tn BY HAND` or `PUT Tm AWAY, LOAD Tn BY HAND`.
fn by_hand(text: &str) -> Option<u32> {
    let rest = text.strip_suffix(" BY HAND")?;
    let at = rest.rfind("LOAD T")?;
    rest[at + "LOAD T".len()..].parse().ok()
}
