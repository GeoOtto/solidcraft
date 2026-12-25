//! How long the posted program takes, from the program itself read back ([`NcReadBack`]), so the
//! time counts what the machine is told to do and not only the toolpath: canned cycles expanded
//! with their pecks, tool changes, dwells, homes and table turns.
//!
//! - A move at feed takes its length over its feed (never above the machine's top feed), and no
//!   less than the control's time for one block, so a run of very short moves is slowed.
//! - A rapid runs every linear axis at the machine's rapid rate at once: the longest way sets the
//!   time, on a dogleg and on a straight line alike. Under `G234` it is a move at the top feed.
//! - A move that turns the table takes as long as the slower of the turn and the travel, at rapid
//!   and under `G234`. Any other cut that turns it runs at a feed the program gives for the turn
//!   and the travel together: its travel is counted and the turn is named as not timed.
//! - A tool change takes the machine's tool-to-tool time; the way up to it and back is timed as
//!   the moves the program makes.
//!
//! What has no known time is counted in [`NcTime::not_timed`], never guessed.

use std::collections::BTreeMap;

use solidcraft_cam_model::{
    Machine, MachineTiming, NcFinding, NcMode, NcMotion, NcMotionKind, NcReadBack, NcTime, NcTimeParts, NcTimeSection, NotTimed, NotTimedKind, Vec3,
    WorkOffset,
};

/// What the time needs that the program does not say.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TimeOptions {
    /// The machine's own times (its own, or the published ones for its model).
    pub timing: MachineTiming,
    /// `timing`'s tool change is the maker's figure for the model it sells today, not this
    /// machine's own: said with the time, since an older machine may be slower.
    pub published_tool_change: bool,
    /// Each work offset's origin in machine coordinates (mm), where known: without it the way
    /// between machine home and the part is not timed.
    pub offsets: Vec<(WorkOffset, Vec3)>,
    /// Each length offset's tool length, mm.
    pub tool_lengths: Vec<(u32, f64)>,
}

const LINEAR: [char; 3] = ['X', 'Y', 'Z'];
const ROTARY: [char; 2] = ['B', 'C'];

/// What a linear axis's word is counted from. Two places on one axis are a known way apart when
/// they are counted from the same origin, or when both origins are known in the machine.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Origin {
    Machine,
    Offset(WorkOffset),
    /// `G254`: the origin turns with the table, so it is the same only at the same table angles.
    Turned(WorkOffset, [Option<f64>; 2]),
    /// `G234`: the word is the tip in the part, whatever the table does.
    Part(WorkOffset),
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Place {
    origin: Origin,
    word: f64,
    /// The length offset in force, on Z.
    h: Option<u32>,
}

/// A finite number above zero.
fn usable(v: Option<f64>) -> Option<f64> {
    v.filter(|v| v.is_finite() && *v > 0.0)
}

struct Clock<'a> {
    o: &'a TimeOptions,
    axes: Option<super::replay::Axes>,
    /// mm/s.
    rapid: Option<f64>,
    max_feed: Option<f64>,
    at: [Option<Place>; 3],
    table: [Option<f64>; 2],
    tool: Option<u32>,
    spindle_on: bool,
    resolution: f64,
    parts: NcTimeParts,
    tool_changes: usize,
    left_out: BTreeMap<NotTimedKind, usize>,
}

/// The time of `program` on `machine`. `cancel` is asked now and then; once it answers true the
/// answer is `None`.
#[must_use]
pub fn program_time(program: &NcReadBack, machine: &Machine, options: &TimeOptions, cancel: &dyn Fn() -> bool) -> Option<NcTime> {
    let mut c = Clock {
        o: options,
        axes: super::replay::axes(machine).ok(),
        rapid: usable(Some(machine.rapid_feed / 60.0)),
        max_feed: usable(Some(machine.max_feed / 60.0)),
        at: [None; 3],
        table: [None; 2],
        tool: None,
        spindle_on: false,
        resolution: if program.resolution.is_finite() { program.resolution.max(0.0) } else { 0.0 },
        parts: NcTimeParts::default(),
        tool_changes: 0,
        left_out: BTreeMap::new(),
    };
    let mut out = NcTime::default();
    let mut starts = program.sections.iter().peekable();
    for (i, m) in program.motions.iter().enumerate() {
        if i % 4096 == 0 && cancel() {
            return None;
        }
        c.parts = NcTimeParts::default();
        c.motion(m);
        out.total.add(&c.parts);
        // Each operation from its own comment on, so two of one name stay two.
        while let Some(s) = starts.next_if(|s| s.line <= m.line) {
            out.sections.push(NcTimeSection { name: Some(s.name.clone()), operation: None, parts: NcTimeParts::default() });
        }
        match out.sections.last_mut().filter(|s| s.name == m.section) {
            Some(s) => s.parts.add(&c.parts),
            None => out.sections.push(NcTimeSection { name: m.section.clone(), operation: None, parts: c.parts }),
        }
    }
    out.sections.extend(starts.map(|s| NcTimeSection { name: Some(s.name.clone()), operation: None, parts: NcTimeParts::default() }));
    for f in &program.findings {
        if let NcFinding::Unread { .. } = f {
            c.leave_out(NotTimedKind::Unread);
        }
    }
    if !program.motions.is_empty() {
        c.left_out.insert(NotTimedKind::Acceleration, 0);
    }
    out.tool_changes = c.tool_changes;
    out.not_timed = c.left_out.into_iter().map(|(kind, count)| NotTimed { kind, count }).collect();
    Some(out)
}

impl Clock<'_> {
    fn leave_out(&mut self, kind: NotTimedKind) {
        *self.left_out.entry(kind).or_default() += 1;
    }

    fn motion(&mut self, m: &NcMotion) {
        if m.spindle_on && !self.spindle_on {
            self.leave_out(NotTimedKind::SpindleStart);
        }
        self.spindle_on = m.spindle_on;
        match &m.kind {
            NcMotionKind::Rapid | NcMotionKind::Linear | NcMotionKind::Arc { .. } => self.travel(m),
            NcMotionKind::Home { axes } => self.home(axes),
            NcMotionKind::ToolChange { tool, by_hand } => {
                if *by_hand {
                    self.leave_out(NotTimedKind::HandToolChange);
                } else {
                    // The change is made at Z home: the way up, when the program did not go there.
                    self.home(&['Z']);
                    if self.tool != Some(*tool) {
                        self.tool_changes += 1;
                        match usable(self.o.timing.tool_change_s) {
                            Some(s) => {
                                self.parts.tool_change_s += s;
                                if self.o.published_tool_change {
                                    self.leave_out(NotTimedKind::OlderToolChange);
                                }
                            }
                            None => self.leave_out(NotTimedKind::ToolChange),
                        }
                    }
                }
                self.tool = Some(*tool);
            }
            NcMotionKind::Dwell { seconds } => {
                if let Some(s) = usable(Some(*seconds)) {
                    self.parts.dwell_s += s;
                }
            }
            NcMotionKind::Stop { .. } => self.leave_out(NotTimedKind::Stop),
            NcMotionKind::Probe { .. } => self.leave_out(NotTimedKind::Probing),
            NcMotionKind::Engrave { .. } => self.leave_out(NotTimedKind::Engraving),
            NcMotionKind::SpindleStop | NcMotionKind::ProgramEnd => {}
        }
        for l in &m.unknown {
            if let Some(i) = LINEAR.iter().position(|a| a == l) {
                self.at[i] = None;
            } else if let Some(i) = ROTARY.iter().position(|a| a == l) {
                self.table[i] = None;
            }
        }
    }

    /// The named axes to machine zero; a rotary the short way (Haas Setting 108).
    fn home(&mut self, axes: &[char]) {
        let mut ways = [Some(0.0); 3];
        let mut turn: f64 = 0.0;
        for l in axes {
            if let Some(i) = LINEAR.iter().position(|a| a == l) {
                let to = Place { origin: Origin::Machine, word: 0.0, h: None };
                ways[i] = self.way(i, self.at[i], to);
                self.at[i] = Some(to);
            } else if let Some(i) = ROTARY.iter().position(|a| a == l) {
                match self.table[i] {
                    Some(now) => turn = turn.max((now - (now / std::f64::consts::TAU).round() * std::f64::consts::TAU).abs()),
                    None => self.leave_out(NotTimedKind::Travel),
                }
                self.table[i] = Some(0.0);
            }
        }
        let s = self.rapid_seconds(ways);
        self.count_move(s, turn, true);
    }

    fn travel(&mut self, m: &NcMotion) {
        let was = self.table;
        for (i, l) in ROTARY.iter().enumerate() {
            if let Some(v) = m.target.get(*l) {
                self.table[i] = Some(v);
            }
        }
        // From an angle not known, the first turn is not timed any more than the first travel is.
        let mut turn: f64 = 0.0;
        for (a, b) in was.into_iter().zip(self.table) {
            match (a, b) {
                (Some(a), Some(b)) => turn = turn.max((b - a).abs()),
                (None, Some(_)) => self.leave_out(NotTimedKind::Travel),
                _ => {}
            }
        }
        let origin = match m.mode {
            NcMode::Machine => Origin::Machine,
            NcMode::Work { offset } => Origin::Offset(offset),
            NcMode::Dwo { offset } => Origin::Turned(offset, self.table),
            NcMode::Tcpc { offset } => Origin::Part(offset),
        };
        let before = self.at;
        let mut ways = [Some(0.0); 3];
        for (i, l) in LINEAR.iter().enumerate() {
            if let Some(word) = m.target.get(*l) {
                let h = if *l == 'Z' && origin != Origin::Machine { m.h } else { None };
                let to = Place { origin, word, h };
                ways[i] = self.way(i, before[i], to);
                self.at[i] = Some(to);
            }
        }
        let rapid = matches!(m.kind, NcMotionKind::Rapid);
        if rapid && !matches!(m.mode, NcMode::Tcpc { .. }) {
            let s = self.rapid_seconds(ways);
            return self.count_move(s, turn, true);
        }
        let straight = || ways.iter().copied().collect::<Option<Vec<f64>>>().map(|w| w.iter().map(|v| v * v).sum::<f64>().sqrt());
        let length = match &m.kind {
            NcMotionKind::Arc { .. } => self.arc_length(m, &before).or_else(straight),
            _ => straight(),
        };
        let seconds = match length {
            None => {
                self.leave_out(NotTimedKind::Travel);
                0.0
            }
            Some(l) if l <= 0.0 => 0.0,
            Some(l) => match usable(Some(m.feed / 60.0)) {
                Some(f) => {
                    let f = self.max_feed.map_or(f, |top| f.min(top));
                    (l / f).max(usable(self.o.timing.block_s).unwrap_or(0.0))
                }
                None => {
                    self.leave_out(NotTimedKind::NoFeed);
                    0.0
                }
            },
        };
        if turn > 1e-9 && !matches!(m.mode, NcMode::Tcpc { .. }) {
            self.leave_out(NotTimedKind::TurningCut);
            turn = 0.0;
        }
        self.count_move(seconds, turn, rapid);
    }

    /// An arc's length when it starts and ends in the same coordinates.
    fn arc_length(&self, m: &NcMotion, before: &[Option<Place>; 3]) -> Option<f64> {
        let now = m.target.xyz()?;
        let mut from = [0.0; 3];
        for i in 0..3 {
            let (a, b) = (before[i]?, self.at[i]?);
            if a.origin != b.origin || a.h != b.h {
                return None;
            }
            from[i] = a.word;
        }
        super::replay::Path::new(&m.kind, from, now, self.resolution).ok().map(|p| p.length())
    }

    /// The slowest linear axis's time at rapid; a way not known is left out by name.
    fn rapid_seconds(&mut self, ways: [Option<f64>; 3]) -> f64 {
        if ways.iter().any(Option::is_none) {
            self.leave_out(NotTimedKind::Travel);
        }
        let longest = ways.iter().flatten().copied().fold(0.0, f64::max);
        match self.rapid {
            Some(r) => longest / r,
            None if longest > 0.0 => {
                self.leave_out(NotTimedKind::Travel);
                0.0
            }
            None => 0.0,
        }
    }

    /// Counts a move of `seconds` that also turns the table by `turn` radians.
    fn count_move(&mut self, seconds: f64, turn: f64, rapid: bool) {
        if turn > 1e-9 {
            match usable(self.o.timing.rotary_rate) {
                Some(r) if turn / r > seconds => {
                    self.parts.rotary_s += turn / r;
                    return;
                }
                Some(_) => {}
                None => self.leave_out(NotTimedKind::Rotary),
            }
        }
        if rapid {
            self.parts.rapid_s += seconds;
        } else {
            self.parts.feed_s += seconds;
        }
    }

    /// How far axis `i` goes from `a` to `b`, where that is known.
    fn way(&self, i: usize, a: Option<Place>, b: Place) -> Option<f64> {
        let a = a?;
        let origins = if a.origin == b.origin { 0.0 } else { self.origin(i, b.origin)? - self.origin(i, a.origin)? };
        let lengths = if a.h == b.h { 0.0 } else { self.length(b.h)? - self.length(a.h)? };
        Some((origins + lengths + b.word - a.word).abs()).filter(|v| v.is_finite())
    }

    /// Where an origin sits on machine axis `i`. Under `G234` it depends on the whole move: going
    /// in and out of it is named as not timed.
    fn origin(&self, i: usize, o: Origin) -> Option<f64> {
        match o {
            Origin::Machine => Some(0.0),
            Origin::Offset(w) => self.o.offsets.iter().find(|(x, _)| *x == w).map(|(_, p)| p[i]),
            Origin::Turned(w, t) => {
                let axes = self.axes.as_ref()?;
                let at = self.o.offsets.iter().find(|(x, _)| *x == w).map(|(_, p)| *p)?;
                let angles: Option<Vec<f64>> = axes.rotary.iter().map(|(_, l, ..)| t[ROTARY.iter().position(|r| r == l)?]).collect();
                Some(axes.table(at, &angles?)[i])
            }
            Origin::Part(_) => None,
        }
    }

    fn length(&self, h: Option<u32>) -> Option<f64> {
        match h {
            None => Some(0.0),
            Some(h) => self.o.tool_lengths.iter().find(|(n, _)| *n == h).map(|(_, l)| *l),
        }
    }
}

#[cfg(test)]
mod tests {
    use solidcraft_cam_model::{Axis, AxisKind, NcAxes, NcSection, PostOptions, RotaryLimits};

    use super::*;

    const IN: f64 = 25.4;
    const G54: WorkOffset = WorkOffset::Standard { number: 54 };
    const G55: WorkOffset = WorkOffset::Standard { number: 55 };

    /// 1,200 ipm rapids (20 in/s), 600 ipm top feed (10 in/s).
    fn mill(trunnion: bool) -> Machine {
        let ax = |address, kind, direction: Vec3, pivot: Vec3| Axis {
            address,
            kind,
            direction,
            pivot,
            limits: RotaryLimits { min: None, max: None },
            model: None,
            near_limit: None,
        };
        let lin = |l, d| ax(l, AxisKind::Linear, d, [0.0; 3]);
        let pivot = [-10.0 * IN, -8.0 * IN, -17.0 * IN];
        Machine {
            id: "mill".into(),
            name: "test mill".into(),
            post: "haas-ngc".into(),
            head_axes: vec![lin('Z', [0.0, 0.0, 1.0]), lin('Y', [0.0, 1.0, 0.0]), lin('X', [1.0, 0.0, 0.0])],
            table_axes: if trunnion {
                vec![ax('B', AxisKind::Rotary, [0.0, -1.0, 0.0], pivot), ax('C', AxisKind::Rotary, [0.0, 0.0, -1.0], pivot)]
            } else {
                Vec::new()
            },
            max_spindle_rpm: 10_000.0,
            max_feed: 600.0 * IN,
            rapid_feed: 1200.0 * IN,
            tool_change_position: None,
            tcpc: trunnion,
            dynamic_work_offset: trunnion,
            models: Vec::new(),
            rapid: Default::default(),
            spindle_gauge: [0.0; 3],
            pivot_measured: false,
            post_defaults: PostOptions::default(),
            home_centre: None,
            proshop_resources: Vec::new(),
            tool_library: None,
            tool_setter: None,
            timing: Default::default(),
            table: None,
        }
    }

    /// A program written block by block in inches, the way the reader hands it over: each block
    /// carries every axis placed so far in its own coordinates.
    struct Prog {
        motions: Vec<NcMotion>,
        at: NcAxes,
        mode: NcMode,
        h: Option<u32>,
        section: Option<String>,
        sections: Vec<NcSection>,
    }

    impl Prog {
        fn new() -> Prog {
            Prog { motions: Vec::new(), at: NcAxes::default(), mode: NcMode::Work { offset: G54 }, h: Some(1), section: None, sections: Vec::new() }
        }
        fn push(&mut self, kind: NcMotionKind, target: NcAxes, mode: NcMode, ipm: f64) -> &mut Self {
            let line = self.motions.len() + 1;
            self.motions.push(NcMotion {
                line,
                section: self.section.clone(),
                kind,
                target,
                mode,
                h: self.h,
                feed: ipm * IN,
                spindle: 0.0,
                spindle_on: false,
                tool: None,
                unknown: Vec::new(),
            });
            self
        }
        fn go(&mut self, kind: NcMotionKind, words: &[(char, f64)], ipm: f64) -> &mut Self {
            for (l, v) in words {
                self.at.set(*l, Some(if matches!(l, 'B' | 'C') { v.to_radians() } else { v * IN }));
            }
            let (at, mode) = (self.at, self.mode);
            self.push(kind, at, mode, ipm)
        }
        fn rapid(&mut self, words: &[(char, f64)]) -> &mut Self {
            self.go(NcMotionKind::Rapid, words, 0.0)
        }
        fn feed(&mut self, words: &[(char, f64)], ipm: f64) -> &mut Self {
            self.go(NcMotionKind::Linear, words, ipm)
        }
        /// An operation's comment, on a line of its own as the post writes it.
        fn operation(&mut self, name: &str) -> &mut Self {
            self.section = Some(name.into());
            self.sections.push(NcSection { line: self.motions.len() + 1, name: name.into() });
            self
        }
        /// `G53 Z0.`
        fn z_home(&mut self) -> &mut Self {
            self.at.z = None;
            self.push(NcMotionKind::Rapid, NcAxes { z: Some(0.0), ..NcAxes::default() }, NcMode::Machine, 0.0)
        }
        fn here(&mut self, kind: NcMotionKind) -> &mut Self {
            let (at, mode) = (self.at, self.mode);
            self.push(kind, at, mode, 0.0)
        }
        fn tool(&mut self, tool: u32) -> &mut Self {
            self.here(NcMotionKind::ToolChange { tool, by_hand: false })
        }
        fn time(&self, m: &Machine, o: &TimeOptions) -> NcTime {
            program_time(
                &NcReadBack { motions: self.motions.clone(), findings: Vec::new(), resolution: 0.00254, sections: self.sections.clone() },
                m,
                o,
                &|| false,
            )
            .unwrap()
        }
    }

    fn known() -> TimeOptions {
        TimeOptions {
            timing: MachineTiming { tool_change_s: Some(2.8), rotary_rate: Some(50.0_f64.to_radians()), block_s: Some(0.001) },
            published_tool_change: true,
            offsets: vec![(G54, [-15.0 * IN, -8.0 * IN, -16.0 * IN])],
            tool_lengths: vec![(1, 4.0 * IN), (2, 6.0 * IN)],
        }
    }

    fn near(a: f64, b: f64) {
        assert!((a - b).abs() < 1e-9, "{a} is not {b}");
    }
    fn count(t: &NcTime, kind: NotTimedKind) -> Option<usize> {
        t.not_timed.iter().find(|n| n.kind == kind).map(|n| n.count)
    }

    #[test]
    fn a_rapid_takes_its_longest_axis_and_a_feed_its_length() {
        let mut p = Prog::new();
        p.rapid(&[('X', 0.0), ('Y', 0.0), ('Z', 1.0)]);
        // 6 in on X, 2 in on Y: X sets it, 6 / 20 = .3 s (the straight line would be .316 s).
        p.rapid(&[('X', 6.0), ('Y', 2.0)]);
        // 3-4-5: 5 in at 30 ipm is 10 s.
        p.feed(&[('X', 9.0), ('Y', 6.0)], 30.0);
        // 10 in at 900 ipm runs at the machine's top 600: 1 s.
        p.feed(&[('X', 19.0)], 900.0);
        let t = p.time(&mill(false), &known());
        near(t.total.rapid_s, 0.3);
        near(t.total.feed_s, 11.0);
        // The first move comes from a place the program does not give.
        assert_eq!(count(&t, NotTimedKind::Travel), Some(1));
        assert_eq!(count(&t, NotTimedKind::Acceleration), Some(0));
    }

    #[test]
    fn an_arc_is_timed_along_its_curve() {
        let mut p = Prog::new();
        p.rapid(&[('X', 1.0), ('Y', 0.0), ('Z', 0.0)]);
        // A full 1.000 radius circle going down .1: a helix sqrt((2 pi)^2 + .1^2) long, at 60 ipm.
        p.go(NcMotionKind::Arc { center: [0.0; 3], normal: [0.0, 0.0, 1.0], ccw: true }, &[('Z', -0.1)], 60.0);
        near(p.time(&mill(false), &known()).total.feed_s, cad_geom::det::hypot(std::f64::consts::TAU, 0.1));
    }

    #[test]
    fn a_run_of_very_short_moves_is_slowed_to_the_controls_block_time() {
        let mut p = Prog::new();
        p.rapid(&[('X', 0.0), ('Y', 0.0), ('Z', 0.0)]);
        // 1,000 moves of .001 in at 300 ipm (5 in/s) ask for .0002 s each; at .001 s a block they
        // take 1 s, not .2.
        for i in 1..=1000 {
            p.feed(&[('X', f64::from(i) * 0.001)], 300.0);
        }
        let m = mill(false);
        assert!((p.time(&m, &known()).total.feed_s - 1.0).abs() < 1e-6);
        let mut o = known();
        o.timing.block_s = None;
        assert!((p.time(&m, &o).total.feed_s - 0.2).abs() < 1e-6);
    }

    #[test]
    fn a_tool_change_counts_the_way_up_the_change_and_the_way_back_down() {
        let mut p = Prog::new();
        p.section = Some("FACE".into());
        // G54 Z0 is 16 in under home and the tools are 4 and 6 in long: T1's tip at Z1. has the
        // spindle at -11, T2's at -9.
        p.z_home().tool(1).rapid(&[('X', 0.0), ('Y', 0.0)]).rapid(&[('Z', 1.0)]).z_home().tool(2);
        p.section = Some("DRILL".into());
        p.h = Some(2);
        p.rapid(&[('Z', 1.0)]);
        let t = p.time(&mill(false), &known());
        assert_eq!(t.tool_changes, 2);
        near(t.total.tool_change_s, 5.6);
        // The 2.8 s is today's model's: said, for an older machine, and not with a time of its own.
        assert_eq!(count(&t, NotTimedKind::OlderToolChange), Some(2));
        let own = p.time(&mill(false), &TimeOptions { published_tool_change: false, ..known() });
        assert_eq!(count(&own, NotTimedKind::OlderToolChange), None);
        near(t.total.rapid_s, (11.0 + 11.0 + 9.0) / 20.0);
        assert_eq!(t.sections.iter().map(|s| s.name.as_deref()).collect::<Vec<_>>(), [Some("FACE"), Some("DRILL")]);
        near(t.sections[1].parts.total_s(), 9.0 / 20.0);
        near(t.sections.iter().map(|s| s.parts.total_s()).sum(), t.total.total_s());
    }

    #[test]
    fn what_is_not_known_is_named_and_never_guessed() {
        let mut p = Prog::new();
        p.z_home().tool(1).rapid(&[('X', 0.0), ('Y', 0.0)]).rapid(&[('Z', 1.0)]).z_home().tool(2);
        p.here(NcMotionKind::Probe { program: 9811 }).here(NcMotionKind::Stop { optional: true }).feed(&[('X', 1.0)], 0.0);
        let t = p.time(&mill(false), &TimeOptions::default());
        near(t.total.total_s(), 0.0);
        assert_eq!(t.tool_changes, 2);
        assert_eq!(count(&t, NotTimedKind::ToolChange), Some(2));
        assert_eq!(count(&t, NotTimedKind::OlderToolChange), None);
        // The first Z home and X Y (from nowhere known), down to the part, back up.
        assert_eq!(count(&t, NotTimedKind::Travel), Some(4));
        assert_eq!(count(&t, NotTimedKind::Probing), Some(1));
        assert_eq!(count(&t, NotTimedKind::Stop), Some(1));
        assert_eq!(count(&t, NotTimedKind::NoFeed), Some(1));
        assert!(t.not_timed.iter().all(|n| !n.words().is_empty()));
    }

    #[test]
    fn dwells_count_and_a_place_in_another_offset_needs_both_offsets() {
        let mut p = Prog::new();
        p.rapid(&[('X', 0.0), ('Y', 0.0), ('Z', 1.0)]).here(NcMotionKind::Dwell { seconds: 1.5 });
        p.mode = NcMode::Work { offset: G55 };
        p.rapid(&[]);
        let m = mill(false);
        let mut o = known();
        let t = p.time(&m, &o);
        near(t.total.dwell_s, 1.5);
        assert_eq!(count(&t, NotTimedKind::Travel), Some(2));
        // The same words in G55, 10 in along X: .5 s.
        o.offsets.push((G55, [-5.0 * IN, -8.0 * IN, -16.0 * IN]));
        let t = p.time(&m, &o);
        near(t.total.rapid_s, 0.5);
        assert_eq!(count(&t, NotTimedKind::Travel), Some(1));
    }

    #[test]
    fn a_table_turn_takes_its_own_time_when_it_is_the_slower() {
        let m = mill(true);
        let mut p = Prog::new();
        p.rapid(&[('X', 0.0), ('Y', 0.0), ('Z', 1.0), ('B', 0.0), ('C', 0.0)]);
        // B90 C-45 while Z goes up 2 in: 90 degrees at 50 a second, 1.8 s, against .1 s.
        p.rapid(&[('Z', 3.0), ('B', 90.0), ('C', -45.0)]);
        // C5 round while cutting 10 in at 60 ipm: 10 s of cutting, the turn named.
        p.feed(&[('X', 10.0), ('C', 5.0)], 60.0);
        // C home from C5 the short way: .1 s.
        p.push(NcMotionKind::Home { axes: vec!['C'] }, NcAxes { c: Some(0.0), ..NcAxes::default() }, NcMode::Machine, 0.0);
        let t = p.time(&m, &known());
        near(t.total.rotary_s, 1.8 + 0.1);
        near(t.total.feed_s, 10.0);
        assert_eq!(count(&t, NotTimedKind::TurningCut), Some(1));
        let mut o = known();
        o.timing.rotary_rate = None;
        let t = p.time(&m, &o);
        near(t.total.rotary_s, 0.0);
        assert_eq!(count(&t, NotTimedKind::Rotary), Some(2));
    }

    #[test]
    fn a_cut_that_only_turns_the_table_is_named_and_not_timed_as_a_rapid_turn() {
        let m = mill(true);
        let start = [('X', 0.0), ('Y', 0.0), ('Z', 1.0), ('B', 0.0), ('C', 0.0)];
        let mut p = Prog::new();
        // Once round C at feed with X Y Z standing still: at 50 degrees a second it would be 7.2 s.
        p.rapid(&start).feed(&[('C', 360.0)], 60.0);
        let t = p.time(&m, &known());
        near(t.total.total_s(), 0.0);
        assert_eq!(count(&t, NotTimedKind::TurningCut), Some(1));
        // Mostly turn: 1 in of travel at 60 ipm is counted, the turn named.
        p.feed(&[('X', 1.0), ('C', 0.0)], 60.0);
        let t = p.time(&m, &known());
        near(t.total.total_s(), 1.0);
        near(t.total.feed_s, 1.0);
        assert_eq!(count(&t, NotTimedKind::TurningCut), Some(2));
        // Under G234 the feed is the tip's in the part: the slower of the two is the time.
        let mut p = Prog::new();
        p.mode = NcMode::Tcpc { offset: G54 };
        p.rapid(&start).feed(&[('X', 1.0), ('C', 90.0)], 60.0);
        let t = p.time(&m, &known());
        near(t.total.rotary_s, 1.8);
        assert_eq!(count(&t, NotTimedKind::TurningCut), None);
    }

    #[test]
    fn a_table_sent_home_from_an_angle_not_known_is_named() {
        let mut p = Prog::new();
        p.push(NcMotionKind::Home { axes: vec!['B', 'C'] }, NcAxes { b: Some(0.0), c: Some(0.0), ..NcAxes::default() }, NcMode::Machine, 0.0);
        let t = p.time(&mill(true), &known());
        near(t.total.total_s(), 0.0);
        assert_eq!(count(&t, NotTimedKind::Travel), Some(2));
    }

    #[test]
    fn two_operations_of_one_name_in_a_row_keep_their_own_times() {
        let mut p = Prog::new();
        p.rapid(&[('X', 0.0), ('Y', 0.0), ('Z', 0.1)]);
        // 1 in at 10 ipm, 6 s; then 2 in, 12 s.
        p.operation("DRILL").feed(&[('Z', -0.9)], 10.0);
        p.operation("DRILL").feed(&[('Z', 1.1)], 10.0);
        let mut t = p.time(&mill(false), &known());
        let named = |t: &NcTime| t.sections.iter().filter_map(|s| Some((s.operation.clone()?, s.parts.feed_s))).collect::<Vec<_>>();
        t.name_operations(&[("op-1", "DRILL".into()), ("op-2", "DRILL".into())]);
        let got = named(&t);
        assert_eq!(got.iter().map(|(id, _)| id.as_str()).collect::<Vec<_>>(), ["op-1", "op-2"]);
        near(got[0].1, 6.0);
        near(got[1].1, 12.0);
        // The first left out of the program: the one there is the second's.
        let mut p = Prog::new();
        p.rapid(&[('X', 0.0), ('Y', 0.0), ('Z', 1.1)]).operation("DRILL").feed(&[('Z', -0.9)], 10.0);
        let mut t = p.time(&mill(false), &known());
        t.name_operations(&[("op-2", "DRILL".into())]);
        let got = named(&t);
        assert_eq!((got.len(), got[0].0.as_str()), (1, "op-2"));
        near(got[0].1, 12.0);
    }

    #[test]
    fn under_g254_the_way_to_the_part_follows_the_turned_offset() {
        let m = mill(true);
        let mut p = Prog::new();
        p.rapid(&[('X', 0.0), ('Y', 0.0), ('Z', 1.0), ('B', 0.0), ('C', 0.0)]).z_home();
        // The offset sits 5 in to the left of the pivot and 1 in above it. B90 about (0, -1, 0)
        // carries it to 1 in left and 5 in below, so X goes from -15 to -11: .2 s, inside the
        // turn's 1.8 s.
        p.mode = NcMode::Dwo { offset: G54 };
        p.rapid(&[('B', 90.0)]);
        // Down from home to Z1.: -17 - 5 + 1 + 4 = -17: .85 s.
        p.rapid(&[('Z', 1.0)]);
        let t = p.time(&m, &known());
        near(t.total.rotary_s, 1.8);
        // The way up from G54 Z1. was 11 in.
        near(t.total.rapid_s, (11.0 + 17.0) / 20.0);
    }

    #[test]
    fn under_g234_a_rapid_is_a_move_at_the_top_feed() {
        let mut p = Prog::new();
        p.mode = NcMode::Tcpc { offset: G54 };
        p.rapid(&[('X', 0.0), ('Y', 0.0), ('Z', 1.0), ('B', 0.0), ('C', 0.0)]);
        // 3-4-5 in at 600 ipm: .5 s, counted with the rapids.
        p.go(NcMotionKind::Rapid, &[('X', 3.0), ('Y', 4.0)], 600.0);
        near(p.time(&mill(true), &known()).total.rapid_s, 0.5);
    }
}
