//! How long a posted program takes on its machine, and what that time leaves out. Worked out by
//! `cam-sim` (`machine::program_time`) from the program read back ([`crate::NcReadBack`]); shown
//! by the setup sheet, Simulate and Post. Seconds throughout.

use serde::{Deserialize, Serialize};

/// Seconds by what the machine is doing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct NcTimeParts {
    /// Moves at a feed.
    pub feed_s: f64,
    /// Rapids, homes and the moves to and from a tool change.
    pub rapid_s: f64,
    /// Moves whose time is set by a rotary axis turning.
    pub rotary_s: f64,
    pub tool_change_s: f64,
    pub dwell_s: f64,
}

impl NcTimeParts {
    #[must_use]
    pub fn total_s(&self) -> f64 {
        self.feed_s + self.rapid_s + self.rotary_s + self.tool_change_s + self.dwell_s
    }

    pub fn add(&mut self, o: &NcTimeParts) {
        self.feed_s += o.feed_s;
        self.rapid_s += o.rapid_s;
        self.rotary_s += o.rotary_s;
        self.tool_change_s += o.tool_change_s;
        self.dwell_s += o.dwell_s;
    }
}

/// One operation's time, in program order.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct NcTimeSection {
    /// The post's operation comment; `None` before the first.
    pub name: Option<String>,
    /// The operation's id, when the caller has matched the comment to one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operation: Option<String>,
    pub parts: NcTimeParts,
}

/// Something the machine takes time over that the time does not count.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NotTimedKind {
    /// Speeding up and slowing down, at every move and corner. Always left out: no published
    /// number was found.
    Acceleration,
    /// The spindle coming up to speed.
    SpindleStart,
    /// Tool changes, on a machine whose tool change time is not known.
    ToolChange,
    /// What each timed tool change takes over the time used for it, which is the maker's figure
    /// for the model it sells today: an older machine may be slower.
    OlderToolChange,
    /// A tool loaded by hand.
    HandToolChange,
    /// Moves that turn a rotary axis, on a machine whose rotary speed is not known.
    Rotary,
    /// The table's turn in a cut outside `G234`: how the control splits the feed over it is not known.
    TurningCut,
    /// Moves to or from a place the program does not give (machine home to the part, when the
    /// work offset's place on the machine is not known).
    Travel,
    /// Probing cycles: the touches are the probing macro's own moves.
    Probing,
    /// Text the control engraves itself.
    Engraving,
    /// Program stops: as long as the operator takes.
    Stop,
    /// Lines of the program that could not be read.
    Unread,
    /// Moves at feed with no feed given.
    NoFeed,
}

/// What was not timed, and how many times it comes up in the program (0: all through it).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NotTimed {
    pub kind: NotTimedKind,
    pub count: usize,
}

impl NotTimed {
    /// In plain words, to follow "Does not count".
    #[must_use]
    pub fn words(&self) -> String {
        let n = self.count;
        let count = |one: &str, many: &str| if n == 1 { format!("1 {one}") } else { format!("{n} {many}") };
        match self.kind {
            NotTimedKind::Acceleration => "speeding up and slowing down".into(),
            NotTimedKind::SpindleStart => count("spindle start", "spindle starts"),
            NotTimedKind::ToolChange => count("tool change (time not known for this machine)", "tool changes (time not known for this machine)"),
            NotTimedKind::OlderToolChange => {
                format!("anything over today's model's time on {} (an older machine may be slower)", count("tool change", "tool changes"))
            }
            NotTimedKind::HandToolChange => count("tool loaded by hand", "tools loaded by hand"),
            NotTimedKind::Rotary => count("table turn (speed not known for this machine)", "table turns (speed not known for this machine)"),
            NotTimedKind::TurningCut => count("cut that turns the table (its turn)", "cuts that turn the table (their turns)"),
            NotTimedKind::Travel => count("move between home and the part", "moves between home and the part"),
            NotTimedKind::Probing => count("probing cycle", "probing cycles"),
            NotTimedKind::Engraving => count("line of engraved text", "lines of engraved text"),
            NotTimedKind::Stop => count("program stop", "program stops"),
            NotTimedKind::Unread => count("program line that could not be read", "program lines that could not be read"),
            NotTimedKind::NoFeed => count("move with no feed", "moves with no feed"),
        }
    }
}

/// A program's time.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct NcTime {
    pub total: NcTimeParts,
    pub sections: Vec<NcTimeSection>,
    /// Tool changes the machine makes itself, whether or not their time is known.
    pub tool_changes: usize,
    /// Never empty for a program that moves: the time is never shown as the whole time.
    pub not_timed: Vec<NotTimed>,
}

impl NcTime {
    /// Gives each section its operation's id. The program carries only the operation's comment, so
    /// sections are matched in order to `posted` (id and comment of each operation in the program,
    /// in the order posted), and a name used twice goes to the next operation of that name.
    pub fn name_operations(&mut self, posted: &[(&str, String)]) {
        let mut next = 0;
        for s in &mut self.sections {
            let Some(name) = &s.name else { continue };
            // From after the last one found, else (a hand-loaded tool's own program) from the start.
            let at = (next..posted.len()).chain(0..next.min(posted.len())).find(|i| posted.get(*i).is_some_and(|(_, c)| c == name));
            if let Some((id, _)) = at.and_then(|i| posted.get(i)) {
                s.operation = Some((*id).to_string());
                next = at.map_or(next, |i| i + 1);
            }
        }
    }

    /// Adds another program's time after this one's (a hand-loaded tool's own program).
    pub fn join(&mut self, o: NcTime) {
        self.total.add(&o.total);
        self.sections.extend(o.sections);
        self.tool_changes += o.tool_changes;
        for n in o.not_timed {
            match self.not_timed.iter_mut().find(|m| m.kind == n.kind) {
                Some(m) => m.count += n.count,
                None => self.not_timed.push(n),
            }
        }
        self.not_timed.sort_by_key(|n| n.kind);
    }
}
