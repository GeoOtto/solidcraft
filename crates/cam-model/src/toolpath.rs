//! The toolpath: the machine-independent list of moves a strategy produces and a post turns into
//! G-code. Simulation, the setup sheet and the post all read this and nothing else.

use serde::{Deserialize, Serialize};

use crate::Vec3;

/// The moves for one operation, in its setup's WCS.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Toolpath {
    pub operation: String,
    pub tool: String,
    pub spindle_rpm: f64,
    pub coolant: Coolant,
    /// For a 3+2 operation: the tilted plane (origin, X, Z in WCS). Moves are then in that plane.
    pub work_plane: Option<(Vec3, Vec3, Vec3)>,
    pub moves: Vec<Move>,
    /// What the strategy found while planning that a person should see: places it could not hold
    /// a limit it was given, or left uncut. Empty when there is nothing to say. A reader that
    /// shows the toolpath shows these with it (the workspace, the setup sheet). A reader that does
    /// not know a finding's kind shows it as it is (its kind and point) rather than dropping it.
    #[serde(default)]
    pub findings: Vec<Finding>,
    /// Only for an operation whose compensation is Control (cam-plan "Plan - Cutter
    /// compensation"): the moves the post writes, one for one with `moves` (same count, kinds and
    /// markers), with the compensated stretch on the part profile plus stock rather than the tool
    /// centre. `moves` stays the nominal tool-centre path, so every check reads the path the
    /// control will cut (George: "it should check as if it is using computer"). `None` otherwise.
    /// Only the post reads it, after [`check_control_profile`].
    #[serde(default)]
    pub control_profile: Option<Vec<Move>>,
}

impl Toolpath {
    /// How far below the tops of the webs and bosses it measures a probing toolpath's tip goes, mm,
    /// the least where they differ: what a typed depth starts at. `None` where it measures none:
    /// the moves on one wall don't say where its top is.
    #[must_use]
    pub fn probe_depth(&self) -> Option<f64> {
        // The window asks each frame: a toolpath that cuts is passed over at its first cut.
        let probing = self.moves.iter().take_while(|m| matches!(m.kind, MoveKind::Rapid | MoveKind::ProbeMove | MoveKind::Probe { .. }));
        let depths = probing.filter_map(|m| match &m.kind {
            MoveKind::Probe { cycle: crate::ProbeCycle::Web { z, .. } | crate::ProbeCycle::Boss { z, .. }, clearance, .. } => Some(m.to[2] - clearance - z),
            _ => None,
        });
        depths.filter(|d| d.is_finite() && *d > 0.0).reduce(f64::min)
    }
}

/// Whether `profile` can stand beside `moves` as a Control toolpath's posted moves: the same
/// count, the same kind of move at each place (markers with the same side), and both lists'
/// markers well placed ([`compensation_spans`]). Where the points sit is the post's to prove,
/// since it knows the tool radius.
pub fn check_control_profile(moves: &[Move], profile: &[Move]) -> Result<(), String> {
    if moves.len() != profile.len() {
        return Err(format!("the control profile has {} moves, the toolpath {}", profile.len(), moves.len()));
    }
    for (i, (a, b)) in moves.iter().zip(profile).enumerate() {
        let same = match (&a.kind, &b.kind) {
            (MoveKind::Compensation { side: x }, MoveKind::Compensation { side: y }) => x == y,
            (MoveKind::Arc { ccw: x, .. }, MoveKind::Arc { ccw: y, .. }) => x == y,
            (x, y) => std::mem::discriminant(x) == std::mem::discriminant(y),
        };
        if !same {
            return Err(format!("move {}: the control profile's move is not the same kind as the toolpath's", i + 1));
        }
    }
    compensation_spans(moves)?;
    compensation_spans(profile)?;
    Ok(())
}

/// Something a strategy reports about its own toolpath, at a point in the toolpath's frame.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Finding {
    pub at: Vec3,
    #[serde(flatten)]
    pub kind: FindingKind,
}

/// The kinds of finding. A strategy cuts everything it safely can and names each place it could
/// not as a finding, rather than refusing the whole toolpath (George, 2026-12-05); it refuses
/// only when nothing at all can be made. More kinds will come; a reader keeps and shows a kind it
/// does not know.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum FindingKind {
    /// At a sharp inside corner, the cutter's engagement is above the operation's limit, and the
    /// toolpath cuts it anyway. No toolpath can avoid it there (a corner of angle `a` engages any
    /// tool that fills it by at least `pi - a`), so the strategy also reports the uncut area: `at`
    /// is the corner as the tool's centre reaches it, `angle` the worst engagement near it
    /// (radians), `area` the uncut floor inside the tool's disc at that spot before that pass
    /// (mm²), and `bound_area` the area a straight side cut at the limit has in the disc
    /// (`r² acos(1 - ae/r) - (r - ae) sqrt(2 r ae - ae²)`).
    CornerEngagement { angle: f64, area: f64, bound_area: f64 },
    /// Away from any corner (mostly where a front meets a wall at a shallow angle), the engagement
    /// is above the operation's limit along a stretch of the path, and the toolpath cuts it
    /// anyway: `at` is the worst point, `angle` its engagement and `limit` the limit (radians),
    /// `length` the stretch's length along the path (mm, to the nearest sample). `mean` is the
    /// engagement along the stretch on average, where the feed is slowed for it (none: `angle` is
    /// held all along it): the worst can be one spot of many inches (2026-12-23, a 2 in tool at
    /// 136° beside a block, 180° at its corner, read as a slot 250 in long).
    EngagementOverLimit {
        angle: f64,
        limit: f64,
        length: f64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mean: Option<f64>,
        /// The load typed (mm), so the warning can say how wide in inches (none: angles only).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        load: Option<f64>,
        /// One finding may stand for several short stretches folded together (a pass ends where it
        /// meets a wall, a level after level): how many, `length` being their total (1, left out of
        /// the file, for one stretch).
        #[serde(default = "one_spot", skip_serializing_if = "is_one_spot")]
        spots: u32,
        /// The longest of several `spots` (mm; 0 for one stretch).
        #[serde(default, skip_serializing_if = "is_nothing")]
        longest: f64,
    },
    /// A separate pocket (or piece of one) with no room for the entry helix: it is left uncut.
    /// `helix_diameter` is the hole the smallest helix tried would cut (mm).
    NoEntry { helix_diameter: f64 },
    /// Floor near `at` that the clearing could not reach: it is left uncut.
    Unreached,
    /// A hole or notch narrower than `needs` (mm, the room the tool's centre needs there): its
    /// edge is left uncut.
    TooNarrow { needs: f64 },
    /// A bore's passes, counted in from the wall, stop short of the middle: a core `diameter`
    /// across (mm) is left standing at `at`, cut round in solid. `loose`: nothing of the part
    /// holds it from below (a through hole), so it can come loose. Red. Decided 2026-12-23
    /// (integrator, Verify Vera).
    CoreLeft { diameter: f64, loose: bool },
    /// A probing of the fixture alone comes down where the stock sits when it is loaded: it is
    /// made for the empty fixture, and run with the stock in the probe comes down on the stock. Red.
    /// Decided 2026-12-23 (Verify Vera).
    ProbeEmptyFixture,
    /// A probing's picked face is on a vise jaw (`jaw`, the fixture and its body) that the setup
    /// turns end for end, and looks away from the stock now: another face holds it. The probing is
    /// made on the picked face where it stands. Decided 2026-12-24 (Verify Vera).
    ProbeTurnedJaw { jaw: String },
    /// A probe's tip passes `gap` mm over a fixture (`fixture`, the body) while it measures: less
    /// than it keeps on its own. A bar held a hair higher puts it on the jaw. Red. Decided
    /// 2026-12-25 (George's trial part: .003 in over the jaws, with nothing said).
    ProbeNearFixture { fixture: String, gap: f64 },
    /// The probe may come down on metal, or the zero it sets may be off, for what the toolpaths
    /// before it cut or left: `why` one plain sentence written like a [`FindingKind::Note`]'s, its
    /// lengths in `lengths` (mm). Red, so that Simulate and Post say it too. Decided 2026-12-25
    /// (Verify Vera: a posted program probed a covered bore with no word).
    ProbeWarning {
        why: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        lengths: Vec<f64>,
    },
    /// The tool's shank or holder, not its flutes, set the height here, so the floor is left up
    /// to `lift` mm above where the flutes alone would reach (`at` is where the lift is greatest
    /// along that stretch). Material is left; the part is never cut into. Decided 2026-12-05
    /// (integrator).
    HolderLimited { lift: f64 },
    /// A hand edit of the toolpath (`Operation.edits`) that could not be applied to this toolpath
    /// and was skipped; the rest of the edits and the toolpath still stand. `at` is the pass it
    /// named (its start) or the middle of its boundary; `edit` is the edit's id.
    EditSkipped { edit: String, why: crate::edit::SkipReason },
    /// A hand edit (a trim or a delete) removed cutting here, so material the strategy meant to
    /// cut is left: later passes and later operations meet it. `at` is the middle of the stretch
    /// removed, `length` its length at feed (mm).
    EditLeftUncut { edit: String, length: f64 },
    /// A probe cycle the strategy left out of the toolpath (George's rule: a finding, never a
    /// refusal). Later operations trust the offset the probe sets, so a reader that shows the
    /// toolpath must show this one loudly, and the setup sheet prints it on its own line: "probe
    /// cycle not posted: <cycle> at <feature>". `at` is the cycle's nominal point; `feature` the
    /// picked geometry it was for.
    ProbeCycleLeftOut { cycle: crate::probe::ProbeKind, feature: String, why: crate::probe::ProbeLeftOut },
    /// A scribe line the operation names was left out of its toolpath (George's go-through rule: a
    /// finding, never a refusal), so it is not marked on the part. `line` is its reference as the
    /// operation stores it (`<owner>::<name>`), empty when nothing at all was scribed; `why` one plain
    /// sentence. `at` is where the line starts when that is known, else the frame's origin. Decided
    /// 2026-12-08 (Verify Vera on #322): work not done ranks red, never as a plain `Note`.
    ScribeLineLeftOut { line: String, why: String },
    /// A warning a strategy states in words because no named kind fits it yet (a blind hole drilled
    /// deeper, stock left standing past a contour, a pass dropped, nothing to face...). `text` is
    /// one plain sentence for the machinist, saying what is wrong and what was cut or left. A
    /// length is never written into the words: it goes in `lengths` (mm) and the text holds `{}`
    /// where it is read, one `{}` per length in order ("Drilled {} past the floor of a blind
    /// hole", `[3.81]`), so each reader writes it in the design's units (the shop works in inch).
    /// Build one with [`FindingKind::note`]; read one with [`note_text`]. A case that recurs gets
    /// its own named kind later. Decided 2026-12-06 (integrator), after Bench Ben found seven
    /// meanings behind `Other`. Strategies must not emit `Other`: it is only what an unknown kind
    /// reads as.
    Note {
        text: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        lengths: Vec<f64>,
    },
    /// The whole operation cut nothing: whatever stopped its strategy (a value it can't use,
    /// nothing picked, a tool that can't do it, a piece not built yet...) became this finding on
    /// an empty toolpath instead of a refusal (George's go-through rule, 2026-12-08). `why` is one
    /// plain sentence for the machinist, written like a [`FindingKind::Note`]'s: each length is in
    /// `lengths` (mm) and read where `why` holds `{}`; read it with [`note_text`]. `at` is the
    /// first point of the picked geometry, or the frame's origin. Work not done ranks red, never
    /// as a plain `Note` (Verify Vera on #324): Post holds it. The one kind for an operation that
    /// cuts nothing, whatever stopped it (a pick that is gone, a tool not in the program, a
    /// strategy not written yet); files saved with the older `not_generated` read as this.
    #[serde(alias = "not_generated")]
    NotMade {
        why: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        lengths: Vec<f64>,
    },
    /// One of the operation's picks (a face, edge or hole it names) could not be read, so it was
    /// left out and the rest was cut (George's go-through rule, 2026-12-08). `pick` is the
    /// reference as the operation stores it; `why` one plain sentence saying what is wrong with
    /// it, naming the pick. `at` is the frame's origin: a pick that can't be read has no place. Work not done ranks
    /// red (Verify Vera on #283): Post holds it.
    PickLeftOut { pick: String, why: String },
    /// Part of what was asked for is not cut, and the rest is: where the cut stops and what would
    /// finish it, `why` written like a [`FindingKind::Note`]'s, its lengths in `lengths` (mm). `at`
    /// is a place that is left. Red: work not done.
    LeftUncut {
        why: String,
        #[serde(default)]
        lengths: Vec<f64>,
    },
    /// A 2D chamfer saved before its Width meant the extra cut past a chamfer already modelled
    /// in the part (George, 2026-12-22): it is cut as it was, `width` (mm) from the sharp edge,
    /// over the model's own `modelled` (mm), never twice as wide. Red until the operation is
    /// opened, its Width checked and saved; it still posts.
    ChamferWidthUnconfirmed { width: f64, modelled: f64 },
    /// A thread mill comes down in a hole nothing before it has opened: `stands` (mm) of
    /// material may still stand where it comes down, which it feeds through and can't cut. `at`
    /// is the hole, at the material's top.
    HoleNotOpen { stands: f64 },
    /// The step-down typed (or saved) cuts `cut` (mm) deep at a time, and the tool has only
    /// `flutes` (mm) of flute: the shank meets the material above them. It is cut as typed. `at`
    /// is where the operation starts cutting (George, 2026-12-23).
    DeeperThanFlutes { cut: f64, flutes: f64 },
    /// A finishing operation cuts stock no roughing took, deep enough and long enough to
    /// break the tool: at its deepest place (`at`) the stock stands `depth` over the tip, and the
    /// tool stays in such stock for `length` without a break (mm). Named once an operation. The
    /// cut is made all the same, so it is red.
    StockNotRoughed { depth: f64, length: f64 },
    /// A roughing's tool comes straight down into stock nothing has cut, `depth` (mm) of it: the
    /// worst such place of the operation. `no_ramp`: no ramp is set, so it goes straight down where
    /// it finds no place clear of the stock; else it was to ramp in. It is cut all the same, so it is red.
    StraightIntoStock {
        depth: f64,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        no_ramp: bool,
    },
    /// The operation was cut without keeping off the part body `body`: its shape could not be
    /// read where the strategy needed it (a mesh body, a body the kernel could not section), so
    /// the cut may reach into it. `why` is one plain sentence naming the body; `at` the frame's
    /// origin. Red, and it holds Post: Simulate does not re-check the part for our own
    /// operations (George, 2026-12-10), so nothing else would catch it (Verify Vera on #539).
    PartNotKept { body: String, why: String },
    /// The toolpath names bodies of its own to machine (`Operation::model`) and `body` of them can't
    /// be used, or, `body` empty, none is read for its kind yet. `why` says what it is made from
    /// instead; `at` is the frame's origin. Red: it is not made from what was asked.
    ModelBodyLeftOut { body: String, why: String },
    /// Cutting near `at` was left out because the tool (flutes, shank or holder, each over its
    /// own heights) would reach the setup's fixture `fixture` (its `FixtureUse::use_id`, so one of several
    /// like fixtures is told from the others). `length` is the path left
    /// out at feed (mm), or 0 for a skipped hole or a floor piece. Decided 2026-12-06
    /// (integrator; plan "Fixture keep-out for 2.5D toolpaths").
    FixtureBlocked { fixture: String, length: f64 },
    /// A hole is drilled although the tool goes `depth` (mm) into the setup's fixture (or other
    /// part body) `fixture` on the way to its bottom: a parallel or a jaw under it, most often
    /// (George, 2026-12-24: a drill through the part in a vise made no toolpath at all). `at` is
    /// the hole's middle where the tool first touches it. Red.
    DrillsIntoFixture { fixture: String, depth: f64 },
    /// As [`FindingKind::DrillsIntoFixture`], into `body`, another part body of the setup than the
    /// one the hole is in. Red.
    DrillsIntoPart { body: String, depth: f64 },
    /// A hole of diameter `hole` drilled with a tool of diameter `tool` (mm), far too big for it.
    /// `drill`: whether it is a drill at all. `cut` is false where the hole is left out because that
    /// tool can't get to it past another part body. Red.
    WiderThanHole { tool: f64, hole: f64, drill: bool, cut: bool },
    /// Cutting near `at` was left out because the tool would cut into `body`, another part body
    /// of the setup than the ones the operation's picks are on (George's comparison part 3,
    /// 2026-12-22: a contour round a plate ran through the corner bodies beside it). `length` is
    /// the path left out at feed (mm), or 0 for a skipped hole or a floor piece. Red.
    PartBlocked { body: String, length: f64 },
    /// The setup's fixture `fixture` (its `FixtureUse::use_id`) could not be checked (`reason`: its model is missing, has
    /// changed, or was not read), so this toolpath was made as if it were absent. Post holds a
    /// program with one until it is checked. With a `reason` of [`kept_off_as_drawn`] the toolpath
    /// does keep off it, and only where it stands is in doubt.
    FixtureUnchecked { fixture: String, reason: String },
    /// Rest roughing starts from what the operations before it leave, but `operation` (its name)
    /// could not be made (`why`): its cut is counted as nothing, so this toolpath assumes more
    /// material than may be there and can cut air; it never assumes less. `at` is the
    /// toolpath's first point.
    RestSkipped { operation: String, why: String },
    /// One of the operation's heights given as a reference (`Passes.height_refs`) could not be
    /// worked out now (`height`: `top`, `bottom`, `clearance` or `retract`; `why`: one plain
    /// sentence, such as a picked face no longer on the part), so the toolpath was made from the
    /// operation's last absolute heights. `at` is the toolpath's first point. Post holds a
    /// program with one until the reference is fixed.
    HeightUnresolved { height: String, why: String },
    /// An engraving's text had characters the engraving cycle can't cut (a pasted `\`, a `(`,
    /// a `°`): they were left out and the rest is cut, so the part will read `cut`, not what was
    /// typed. `left_out` names each character and its place in the typed text; `at` is the point
    /// on the face where the first would have been. A changed mark is a wrong part, so Post holds
    /// the program (George's card, 2026-12-07: "Hold at Post"). Read it with
    /// [`engrave_left_out_text`].
    EngraveCharsLeftOut { cut: String, left_out: Vec<LeftOutChar> },
    /// The setup's zero was set from picks (`Setup.zero_from`), and the picked faces, edges or
    /// fixture places no longer give the zero the setup stores: the part, the stock or the
    /// fixture changed after the zero was set. `by` is how far the picks' point now is from the
    /// stored zero (mm), or 0 when the picks can no longer be read at all, and then `why` says
    /// what is missing in plain words (empty otherwise). The stored zero is still what every
    /// toolpath and the program use; nothing moves by itself. Post holds a program with one
    /// until the zero is set again or the picks are dropped (Verify Vera, 2026-12-07; plan "Zero
    /// from picks on part, stock and fixture"). `at` is the origin of the toolpath that carries it.
    ZeroPicksMoved { by: f64, why: String },
    /// The stock of setup `setup` (its name) is a copy of the part changed to match a casting or
    /// weldment, and one of those changes (`change`, as the setup form lists it) no longer works
    /// since the part changed: a hole that was filled is open again, a face is back where the part
    /// has it. The stock may be smaller than the real casting, so a rapid can meet metal the
    /// checks take for air. `setup` is the toolpath's own, or an earlier one its stock comes from.
    /// Red on every operation of it; it still posts (Verify Vera, 2026-12-23). `at` is the
    /// toolpath's first point.
    StockChangeBroken { setup: String, change: String },
    /// An imported (locked) toolpath that has not passed the part check under its current key
    /// ([`crate::LockedCheckKey`]): never checked, or the moves, model, tool, WCS, stock or
    /// fixtures changed since. Shown red; it still posts (George, 2026-12-08: the programmer takes
    /// the responsibility).
    LockedNotChecked,
    /// The imported model `import` changed after the locked toolpath was imported (its stored
    /// file's hash differs): the moves were made for another model. Shown red; it still posts.
    LockedModelChanged { import: String },
    /// The locked toolpath's stored moves are missing or don't match the operation's hash, count
    /// or bounds; the operation has no moves, so it posts nothing. Shown red.
    LockedMovesMissing,
    /// The tool's holder is unknown, or the shop library's stick-out differs from the source's,
    /// so the part check can't prove the holder clear. `reason` says which, in plain words.
    /// Shown red; it still posts.
    LockedHolderUnproved { reason: String },
    /// A Manual NC entry posts `lines` typed lines as typed: nothing checks or simulates them.
    /// `moves` is true when one can move the machine or change the tool ([`crate::manual::moves`]);
    /// the warning then says so. It never holds Post (George's card 2026-12-08, "Never hold typed
    /// lines"): it is listed on the setup sheet and the Post summary.
    ManualPassThrough { lines: u32, moves: bool },
    /// A rebuilt operation's line of what did not carry over from the source job
    /// ([`crate::ImportedFrom::gaps`]), in shop words. Shown red; it still posts.
    ImportGap { text: String },
    /// A rebuilt operation not yet compared with the source program's own toolpath: until it is,
    /// nothing says it cuts what the source cut. Shown red; it still posts.
    ImportNotCompared,
    /// A rebuilt operation and the source's original toolpath (`original`, its name) are both
    /// unsuppressed in one setup, so both would cut. Shown red; it still posts.
    ImportOriginalActive { original: String },
    /// A rebuilt operation cuts deeper or wider than its original did, by up to `by` mm (at this
    /// finding's point), compared on a grid of `cell` mm; by at least `by` when `at_least` (the
    /// number is how far across the original reaches as deep, a lower bound). Shown red, first; it
    /// still posts.
    ImportCutsDeeper {
        by: f64,
        cell: f64,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        at_least: bool,
    },
    /// A rebuilt operation leaves up to `by` mm more than its original did (at least `by` when
    /// `at_least`), on a grid of `cell` mm. Shown red; it still posts.
    ImportLeavesMore {
        by: f64,
        cell: f64,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        at_least: bool,
    },
    /// A rebuilt operation matches its original within the tolerance, but only on a grid of
    /// `cell` mm, coarser than the tolerance: a smaller difference across may not show. Shown red;
    /// it still posts.
    ImportCompareCoarse { cell: f64 },
    /// Stock no operation before has cut (`over` mm of it) stands over this one's top, so its first
    /// pass takes that and its own depth in one bite, `depth` mm. Shown red; it still posts.
    DeepFirstCut { over: f64, depth: f64 },
    /// An angle probe that is not the first operation its setup runs: `before` names the one that
    /// runs before it ([`crate::angle_probe_not_first`]). The angle must be measured, and the
    /// part's turn corrected, before any other probe sets the zero and before anything cuts
    /// (Verify Vera on #330), so what runs before it measures or cuts the part unturned. `at` is
    /// the toolpath's first point. Shown red; it still posts (George, 2026-12-08).
    AngleProbeNotFirst { before: String },
    /// A kind this build does not know, read from a newer file: kept, with its point, so that
    /// it is shown rather than the whole toolpath failing to read.
    #[serde(other)]
    Other,
}

impl FindingKind {
    /// A [`FindingKind::Note`]: `text` with one `{}` for each of `lengths` (mm).
    #[must_use]
    pub fn note(text: impl Into<String>, lengths: &[f64]) -> Self {
        Self::Note { text: text.into(), lengths: lengths.to_vec() }
    }

    /// Whether a program carrying this finding is held at Post (posted only by "Post anyway")
    /// instead of posted with it as a warning. A kind holds when the toolpath was made without
    /// something being checked or done as asked, so cutting may happen where it was not meant to:
    /// a fixture not checked, a hand edit skipped (the trim or delete the person asked for was not
    /// made), a zero whose picks no longer give it (the program would cut from a zero nobody
    /// confirmed), or a kind this build does not know (`Other`: nothing says it is safe). Kinds where
    /// cutting is only slowed, warned of or left out post with their warning (George's rule:
    /// toolpaths default to a toolpath).
    ///
    /// Every kind is listed without a catch-all, so a new kind must choose here (Verify Vera,
    /// 2026-12-07).
    #[must_use]
    pub fn holds_post(&self) -> bool {
        match self {
            Self::FixtureUnchecked { .. }
            | Self::HeightUnresolved { .. }
            | Self::EditSkipped { .. }
            // Rebuilt from another program's job: red until compared with the source's toolpath
            // and every gap is seen. Under George's rule (2026-12-08) they still post.
            | Self::ImportGap { .. }
            | Self::ImportNotCompared
            | Self::ImportOriginalActive { .. }
            | Self::ImportCutsDeeper { .. }
            | Self::ImportLeavesMore { .. }
            | Self::ImportCompareCoarse { .. }
            | Self::ProbeCycleLeftOut { .. }
            | Self::ProbeEmptyFixture
            | Self::ProbeTurnedJaw { .. }
            | Self::ProbeNearFixture { .. }
            | Self::ProbeWarning { .. }
            | Self::ScribeLineLeftOut { .. }
            | Self::EngraveCharsLeftOut { .. }
            | Self::ZeroPicksMoved { .. }
            | Self::StockChangeBroken { .. }
            // Imported toolpaths: shown red at the top until checked as the design is now. Under
            // George's rule (2026-12-08) they still post; the programmer takes the responsibility.
            | Self::LockedNotChecked
            | Self::LockedModelChanged { .. }
            | Self::LockedMovesMissing
            | Self::LockedHolderUnproved { .. }
            | Self::NotMade { .. }
            | Self::PickLeftOut { .. }
            | Self::LeftUncut { .. }
            | Self::CoreLeft { .. }
            | Self::ChamferWidthUnconfirmed { .. }
            | Self::HoleNotOpen { .. }
            | Self::DeeperThanFlutes { .. }
            | Self::StockNotRoughed { .. }
            | Self::StraightIntoStock { .. }
            | Self::PartNotKept { .. }
            | Self::ModelBodyLeftOut { .. }
            | Self::PartBlocked { .. }
            | Self::DrillsIntoFixture { .. }
            | Self::DrillsIntoPart { .. }
            | Self::WiderThanHole { .. }
            | Self::DeepFirstCut { .. }
            | Self::AngleProbeNotFirst { .. }
            | Self::Other => true,
            Self::ManualPassThrough { .. }
            | Self::CornerEngagement { .. }
            | Self::EngagementOverLimit { .. }
            | Self::NoEntry { .. }
            | Self::Unreached
            | Self::TooNarrow { .. }
            | Self::EditLeftUncut { .. }
            | Self::Note { .. }
            | Self::FixtureBlocked { .. }
            | Self::HolderLimited { .. }
            | Self::RestSkipped { .. } => false,
        }
    }
}

/// How the reason of a [`FindingKind::FixtureUnchecked`] begins for a fixture the toolpath does keep
/// off, where it is drawn: only its place is in doubt.
pub const STOCK_STANDS_IN: &str = "the stock stands inside its ";

/// As [`STOCK_STANDS_IN`], for a fixture kept off with the numbers the setup has.
pub const LIBRARY_NEWER: &str = "the fixture library has newer numbers for it";

/// As [`LIBRARY_NEWER`], for a fixture taken out of the library.
pub const LIBRARY_GONE: &str = "it is no longer in the fixture library";

/// As [`LIBRARY_NEWER`], for a jaw version that does not go on its vise as the library has it.
pub const JAWS_IN_DOUBT: &str = "its jaws may not sit where they are drawn";

/// Whether a [`FindingKind::FixtureUnchecked`] of this `reason` is for a fixture the toolpath keeps
/// off all the same ([`STOCK_STANDS_IN`], [`LIBRARY_NEWER`], [`LIBRARY_GONE`], [`JAWS_IN_DOUBT`]).
#[must_use]
pub fn kept_off_as_drawn(reason: &str) -> bool {
    [STOCK_STANDS_IN, LIBRARY_NEWER, LIBRARY_GONE, JAWS_IN_DOUBT].iter().any(|start| reason.starts_with(start))
}

/// A [`FindingKind::StockChangeBroken`] in one sentence, the same on Generate, the setup sheet,
/// Simulate and Post.
#[must_use]
pub fn stock_change_broken_text(setup: &str, change: &str) -> String {
    format!("{setup}'s stock: \"{change}\" no longer works, so the stock may be smaller than the casting. Open {setup}, remove that change and make it again")
}

/// One character an engraving left out: `character`, at `place` in the text as typed (counted
/// from 1).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LeftOutChar {
    pub place: usize,
    pub character: char,
}

/// Most left-out characters [`engrave_left_out_text`] names one by one; the rest are counted.
pub const LISTED_LEFT_OUT: usize = 10;

/// A character as a person reads it in a message: itself, or quoted and escaped when it is a
/// space other than ` ` (a tab, a line end) or a control character.
fn shown_char(c: char) -> String {
    if (c.is_whitespace() && c != ' ') || c.is_control() { format!("{c:?}") } else { c.to_string() }
}

/// The words for a [`FindingKind::EngraveCharsLeftOut`]: the text exactly as it will be cut (so
/// the operator reads what the machine writes), then each character left out and its place in
/// the typed text, up to [`LISTED_LEFT_OUT`] of them, the rest counted. One sentence, read the
/// same on the setup sheet, in the toolpath view and at Post.
#[must_use]
pub fn engrave_left_out_text(cut: &str, left_out: &[LeftOutChar]) -> String {
    let quoted: String = cut.chars().map(shown_char).collect();
    let mut named: Vec<String> =
        left_out.iter().take(LISTED_LEFT_OUT).map(|l| format!("{} (character {})", shown_char(l.character), l.place)).collect();
    if left_out.len() > LISTED_LEFT_OUT {
        named.push(format!("and {} more", left_out.len() - LISTED_LEFT_OUT));
    }
    let them = if left_out.len() == 1 { "it" } else { "them" };
    format!("Engraving \"{quoted}\" (left out: {}; the engraving cycle can't cut {them}).", named.join(", "))
}

/// Why cutter compensation asked for was not placed on a loop, a pass or a whole operation: each
/// is the text of a [`FindingKind::Note`] the strategy leaves where it cut as Computer instead.
/// The post reads them ([`comp_left_off`]): a path with no compensation is the tool centre's own,
/// right for the tool's own size, so it can be posted without G41/G42.
pub mod comp_notes {
    pub const NO_ROOM: &str = "No room for the cutter comp lead: this loop is cut without comp (no G41/G42), as Computer";
    pub const ON_EDGE: &str = "A contour on the edge has no side for cutter comp: it is cut without comp (no G41/G42), as Computer";
    pub const LIFTED: &str = "Cutter comp is off on passes that lift over tabs or round fixtures: they are cut as Computer";
    pub const NOT_BUILT: &str = "Cutter comp at the control isn't built for this toolpath yet: it is cut as Computer (no G41/G42)";
    pub const CHAMFER_CONTROL: &str = "Control comp isn't offered on a chamfer (the chamfer tool runs closer to the edge than its radius): it is cut as Computer (no G41/G42). Use Wear to adjust it at the machine";
    pub const TIGHT_CORNER: &str = "This loop can't be offset by the tool radius for Control comp (a corner tighter than the tool): it is cut without comp (no G41/G42), as Computer";
    pub const OPEN_CHAIN: &str =
        "Cutter comp isn't built for edges cut from end to end (Open chain) yet: they are cut without comp (no G41/G42), as Computer";
    pub const CONE: &str = "Cutter comp at the control can't size a cone: this one is cut without comp (no G41/G42), as Computer";
    /// Not one of the reasons above: the wear a compensated thread has room for.
    pub const WEAR_ROOM: &str = "Keep this tool's wear under {}: that is all the room the tool has going on to the tightest thread here";
    pub(super) const ALL: [&str; 8] = [NO_ROOM, ON_EDGE, LIFTED, NOT_BUILT, CHAMFER_CONTROL, TIGHT_CORNER, OPEN_CHAIN, CONE];
}

/// Whether the strategy says it left cutter compensation off somewhere in this toolpath
/// ([`comp_notes`]). A toolpath with neither markers nor such a note says nothing: it may be old
/// or imported, its moves perhaps on the part's edge.
#[must_use]
pub fn comp_left_off(findings: &[Finding]) -> bool {
    findings.iter().any(|f| matches!(&f.kind, FindingKind::Note { text, .. } if comp_notes::ALL.contains(&text.as_str())))
}

/// Whether this toolpath was made here because the other program's own was out of date and did not
/// come over ([`crate::ImportedFrom::OUT_OF_DATE`]): nobody has seen these moves in that program.
#[must_use]
pub fn made_without_original(findings: &[Finding]) -> bool {
    findings.iter().any(|f| matches!(&f.kind, FindingKind::ImportGap { text } if text == crate::ImportedFrom::OUT_OF_DATE))
}

/// How the note begins that says why an imported toolpath can't be edited ([`says_why_locked`]).
pub const LOCKED_WHY: &str = "Can't be edited here, it came in as moves only: ";

/// Whether this finding only says why an imported toolpath can't be edited. That is for the person at
/// the screen: nothing about it changes what the machine does, so the setup sheet leaves it out.
#[must_use]
pub fn says_why_locked(finding: &Finding) -> bool {
    matches!(&finding.kind, FindingKind::Note { text, .. } if text.starts_with(LOCKED_WHY))
}

/// How the note begins that says a toolpath goes further than its machine travels
/// ([`says_too_long`]).
pub const TOO_LONG: &str = "Too long for the ";

/// Whether this finding says the toolpath goes further than its machine travels. That is about the
/// whole setup, so its row says it too.
#[must_use]
pub fn says_too_long(kind: &FindingKind) -> bool {
    matches!(kind, FindingKind::Note { text, .. } if text.starts_with(TOO_LONG))
}

/// A note's sentence with each `{}` replaced, in order, by its length written by `length` (which
/// takes mm and gives the reader's units, with the unit). A `{}` with no length left reads "?",
/// and lengths with no `{}` left are added at the end in brackets, so nothing is dropped.
#[must_use]
pub fn note_text(text: &str, lengths: &[f64], length: impl Fn(f64) -> String) -> String {
    let mut out = String::with_capacity(text.len() + 8 * lengths.len());
    let mut values = lengths.iter();
    let mut rest = text;
    while let Some(i) = rest.find("{}") {
        out.push_str(&rest[..i]);
        out.push_str(&values.next().map_or_else(|| "?".to_string(), |v| length(*v)));
        rest = &rest[i + 2..];
    }
    out.push_str(rest);
    let left: Vec<String> = values.map(|v| length(*v)).collect();
    if !left.is_empty() {
        out.push_str(&format!(" ({})", left.join(", ")));
    }
    out
}

/// One move of the tool tip. `axis` is the unit tool axis (tip to shank) in the toolpath's frame;
/// it stays +Z except in simultaneous multi-axis toolpaths.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Move {
    pub kind: MoveKind,
    pub to: Vec3,
    pub axis: Vec3,
    /// mm/min; ignored for rapids.
    pub feed: f64,
    /// What the move is for, where the strategy that made it knows (George 2026-12-11: every
    /// kind of move its own color, only real cutting blue). Readers go through
    /// [`Move::shown_role`]. The post ignores it. Left out of the file when [`MoveRole::Auto`],
    /// so files from before it load and save the same.
    #[serde(default, skip_serializing_if = "MoveRole::is_auto")]
    pub role: MoveRole,
}

/// What a feed move is for, as the strategy that made it tags it. `Auto` (every move from before
/// the tags, and any a strategy leaves untagged) is worked out from the move by
/// [`Move::shown_role`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MoveRole {
    #[default]
    Auto,
    /// Removing material.
    Cut,
    /// Staying down between two cuts, through floor already cut.
    Link,
    /// Onto the cut (arc or straight).
    LeadIn,
    /// Off the cut (arc or straight).
    LeadOut,
    /// Going down on a slope (ramp or helix).
    Ramp,
    /// Going straight down the tool axis at feed.
    Plunge,
    /// Going straight up the tool axis at feed.
    Retract,
}

impl MoveRole {
    /// Whether it is [`MoveRole::Auto`] (left out of the file).
    #[must_use]
    pub fn is_auto(&self) -> bool {
        *self == MoveRole::Auto
    }
}

/// What a move is shown as: one of these per color (the view, the setup sheet and the playback
/// all read it from [`Move::shown_role`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ShownMove {
    Rapid,
    /// A drilling cycle (or engraving cycle).
    Drill,
    /// A probe move or cycle.
    Probe,
    Cut,
    Link,
    LeadIn,
    LeadOut,
    Ramp,
    Plunge,
    Retract,
    /// A Manual NC entry, a section marker or a compensation marker: nothing to draw.
    None,
}

/// A feed move whose sideways travel is below this share of its travel along the tool axis is
/// shown as straight down or up ([`Move::shown_role`]).
const ALONG_AXIS: f64 = 1e-6;

impl Move {
    /// A rapid to `to` along +Z.
    #[must_use]
    pub fn rapid(to: Vec3) -> Move {
        Move { kind: MoveKind::Rapid, to, axis: [0.0, 0.0, 1.0], feed: 0.0, role: MoveRole::Auto }
    }

    /// A straight feed move to `to` along +Z, tagged `role`.
    #[must_use]
    pub fn linear(to: Vec3, feed: f64, role: MoveRole) -> Move {
        Move { kind: MoveKind::Linear, to, axis: [0.0, 0.0, 1.0], feed, role }
    }

    /// A feed arc to `to` about `center` in the plane normal to `normal` (`ccw` seen from it),
    /// along +Z, tagged `role`.
    #[must_use]
    pub fn arc(to: Vec3, center: Vec3, normal: Vec3, ccw: bool, feed: f64, role: MoveRole) -> Move {
        Move { kind: MoveKind::Arc { center, normal, ccw }, to, axis: [0.0, 0.0, 1.0], feed, role }
    }

    /// This move tagged `role` (keeps everything else).
    #[must_use]
    pub fn with_role(mut self, role: MoveRole) -> Move {
        self.role = role;
        self
    }

    /// What this move is shown as, coming from `from` (where the move before left the tip). The
    /// one place [`MoveRole::Auto`] is worked out: a rapid is a rapid whatever its role, a cycle a
    /// drill, a probe move a probe; otherwise an explicit role wins; an untagged feed move
    /// straight down the tool axis is a plunge, straight up a retract, anything else a cut.
    #[must_use]
    pub fn shown_role(&self, from: Vec3) -> ShownMove {
        match &self.kind {
            MoveKind::Rapid => return ShownMove::Rapid,
            MoveKind::Cycle { .. } | MoveKind::TextEngrave { .. } => return ShownMove::Drill,
            MoveKind::Probe { .. } | MoveKind::ProbeMove => return ShownMove::Probe,
            MoveKind::Manual { .. } | MoveKind::Section { .. } | MoveKind::Compensation { .. } => return ShownMove::None,
            MoveKind::Linear | MoveKind::Arc { .. } => {}
        }
        match self.role {
            MoveRole::Cut => ShownMove::Cut,
            MoveRole::Link => ShownMove::Link,
            MoveRole::LeadIn => ShownMove::LeadIn,
            MoveRole::LeadOut => ShownMove::LeadOut,
            MoveRole::Ramp => ShownMove::Ramp,
            MoveRole::Plunge => ShownMove::Plunge,
            MoveRole::Retract => ShownMove::Retract,
            MoveRole::Auto => {
                if !matches!(self.kind, MoveKind::Linear) {
                    return ShownMove::Cut;
                }
                let d = [self.to[0] - from[0], self.to[1] - from[1], self.to[2] - from[2]];
                let along = d[0] * self.axis[0] + d[1] * self.axis[1] + d[2] * self.axis[2];
                let length = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
                let side = (length * length - along * along).max(0.0).sqrt();
                if !(length > 0.0) || !along.is_finite() || side > ALONG_AXIS * along.abs() {
                    ShownMove::Cut
                } else if along < 0.0 {
                    ShownMove::Plunge
                } else {
                    ShownMove::Retract
                }
            }
        }
    }

    /// For a `Probe` move: the tip's moves for the whole cycle (`ProbeCycle::expanded` from this
    /// move's `to`, at its feed), or why its values cannot make one. `None` for any other move.
    /// Every checker (strategy, simulation, the program reader) walks these instead of the move.
    pub fn probe_path(&self) -> Option<Result<Vec<Move>, String>> {
        match &self.kind {
            MoveKind::Probe { cycle, overtravel, clearance, stylus_radius, .. } => {
                Some(cycle.expanded(self.to, *stylus_radius, *overtravel, *clearance, self.feed))
            }
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum MoveKind {
    Rapid,
    Linear,
    /// A circular arc in the plane normal to `normal`, about `center`; `ccw` seen from +normal.
    Arc {
        center: Vec3,
        normal: Vec3,
        ccw: bool,
    },
    /// A canned cycle for one hole; the post emits it as the control's cycle or expands it.
    /// `to` is the hole's top on its axis. `depth` is how far the tip goes below `to` along the
    /// tool axis (mm, positive). `retract` is the absolute Z of the R plane in the toolpath's
    /// frame (mm, at or above `to`): the cycle starts there and returns there between holes.
    /// Decided 2026-12-05 (integrator, with Verify Vera); the clearance height is the move before.
    Cycle {
        cycle: crate::operation::DrillCycle,
        depth: f64,
        retract: f64,
    },
    /// Engraved text at `to` (the lower left of the first letter, on the baseline, at the face's
    /// Z); `feed` is the engraving feed. A post whose control has an engraving cycle emits that
    /// cycle (Haas G47) and ignores `strokes`; any other post posts `strokes`, which hold the
    /// same text in SolidCraft's single-line font as plain rapid and linear moves, and refuses a
    /// serial number, which only a control can count. Simulation and previews show
    /// `strokes`, which are close to, not the same as, a control's own font. `strokes` holds only
    /// `Rapid` and `Linear` moves (never another `TextEngrave` or a `Cycle`; a reader may reject
    /// anything else), in the same frame as this move.
    TextEngrave {
        content: crate::operation::EngraveContent,
        /// Capital letter height (mm) and baseline angle from +X (radians, counter-clockwise).
        height: f64,
        angle: f64,
        /// Depth below `to`'s Z (positive) and the absolute Z of the retract (R) plane.
        depth: f64,
        retract: f64,
        /// Feed going down into each stroke, mm/min.
        plunge_feed: f64,
        sharp_corners: bool,
        strokes: Vec<Move>,
    },
    /// A protected positioning move of a spindle probe (Renishaw P9810, manual p. 5-2): a straight
    /// line at `feed` that the control stops, with an alarm, if the stylus touches anything on
    /// the way. A checker treats it as a feed move with the stylus ball.
    ProbeMove,
    /// One probe measuring cycle, starting at `to` (where the probe move before it left the
    /// tip). `overtravel` (Q), `clearance` (R) and `stylus_radius` (half the probe tool's ball)
    /// are mm. What the stylus really sweeps is `Move::probe_path`, and that, not the nominal
    /// touch, is what every checker checks. The result updates the setup's work offset, or the
    /// tool offset `update` names (left out of the file when it is the work offset).
    Probe {
        cycle: crate::probe::ProbeCycle,
        overtravel: f64,
        clearance: f64,
        stylus_radius: f64,
        #[serde(default, skip_serializing_if = "crate::probe::ProbeUpdate::is_work_offset")]
        update: crate::probe::ProbeUpdate,
    },
    /// A Manual NC entry ([`crate::ManualNc`]), the only move of its toolpath; `to`, `axis` and
    /// `feed` are not read. Before it (all but a comment) the post finishes the operation before
    /// as before a tool change (spindle and coolant off, Z to machine home); after it the next
    /// operation starts from nothing. A simulation leaves the tool at machine Z home and removes
    /// nothing; a dwell adds its seconds to the time.
    Manual {
        action: crate::manual::ManualAction,
    },
    /// A named section for the post's comments and the setup sheet (lead-in, finish pass, ...).
    Section {
        name: String,
        finishing: bool,
    },
    /// A cutter compensation marker (cam-plan "Plan - Cutter compensation"), like `Section` a
    /// mark between moves whose `to`, `axis` and `feed` mean nothing. `Some(side)`: the next move
    /// is the straight `Linear` lead-in on which the control turns compensation on (Haas G41 for
    /// `Left`, G42 for `Right`). `None`: the next move is the straight `Linear` lead-out on which
    /// it turns it off (G40). Placed only when the operation's compensation is not `Computer`;
    /// [`compensation_spans`] is the one check of how markers may sit.
    Compensation {
        side: Option<CompSide>,
    },
}

impl MoveKind {
    /// A mark between moves rather than a move (`Section`, `Compensation`): its `to`, `axis` and
    /// `feed` mean nothing, and a reader that follows the tool skips it.
    pub fn is_marker(&self) -> bool {
        matches!(self, MoveKind::Section { .. } | MoveKind::Compensation { .. })
    }
}

/// Which side of the motion the tool sits on while the control compensates, seen along the
/// motion from above the tool. With the spindle turning clockwise (M03), `Left` is climb
/// milling, on an outside contour and on an inside wall alike.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CompSide {
    Left,
    Right,
}

/// One compensated stretch of a toolpath's moves, by index into `moves`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CompSpan {
    pub side: CompSide,
    /// The lead-in move, right after the `Some(side)` marker.
    pub lead_in: usize,
    /// The lead-out move, right after the `None` marker.
    pub lead_out: usize,
}

/// The compensated stretches of `moves`, or why the markers are not where they may be: every
/// `Some` marker is followed by a `Linear` lead-in and later by a `None` marker and a `Linear`
/// lead-out; between them only `Linear`, `Arc` and `Section` moves; no marker outside a pair.
/// Every reader of a toolpath (post, simulation, setup sheet) calls this before trusting one, so
/// a hand-edited toolpath cannot carry a stretch the post would not have accepted. Lengths and
/// planes are the post's to check.
pub fn compensation_spans(moves: &[Move]) -> Result<Vec<CompSpan>, String> {
    let mut spans = Vec::new();
    let mut open: Option<(CompSide, usize)> = None;
    let mut i = 0;
    while i < moves.len() {
        let Some(m) = moves.get(i) else { break };
        let n = i + 1;
        match (&m.kind, open) {
            (MoveKind::Compensation { side: Some(side) }, None) => {
                if !matches!(moves.get(n).map(|m| &m.kind), Some(MoveKind::Linear)) {
                    return Err(format!("move {n}: compensation must turn on on a straight lead-in (a linear move)"));
                }
                open = Some((*side, n));
                i = n + 1;
                continue;
            }
            (MoveKind::Compensation { side: Some(_) }, Some(_)) => {
                return Err(format!("move {n}: compensation is turned on again before it was turned off"));
            }
            (MoveKind::Compensation { side: None }, Some((side, lead_in))) => {
                if !matches!(moves.get(n).map(|m| &m.kind), Some(MoveKind::Linear)) {
                    return Err(format!("move {n}: compensation must turn off on a straight lead-out (a linear move)"));
                }
                spans.push(CompSpan { side, lead_in, lead_out: n });
                open = None;
                i = n + 1;
                continue;
            }
            (MoveKind::Compensation { side: None }, None) => {
                return Err(format!("move {n}: compensation is turned off where it was not on"));
            }
            (MoveKind::Linear | MoveKind::Arc { .. } | MoveKind::Section { .. }, Some(_)) => {}
            (MoveKind::Rapid, Some(_)) => return Err(format!("move {n}: a rapid move while compensation is on")),
            (MoveKind::Cycle { .. }, Some(_)) => return Err(format!("move {n}: a drilling cycle while compensation is on")),
            (MoveKind::TextEngrave { .. }, Some(_)) => return Err(format!("move {n}: engraving while compensation is on")),
            (MoveKind::ProbeMove | MoveKind::Probe { .. }, Some(_)) => return Err(format!("move {n}: probing while compensation is on")),
            (MoveKind::Manual { .. }, Some(_)) => return Err(format!("move {n}: a Manual NC entry while compensation is on")),
            (_, None) => {}
        }
        i = n;
    }
    if open.is_some() {
        return Err("the toolpath ends with compensation still on".into());
    }
    Ok(spans)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Coolant {
    #[default]
    Off,
    Flood,
    Mist,
    ThroughTool,
    Air,
    /// Air blown through the spindle and out of the tool (Haas Through-Tool Air Blast). Saved as
    /// `air_through_tool`.
    AirThroughTool,
}

/// The `spots` of a [`FindingKind::EngagementOverLimit`] read from a file without one.
fn one_spot() -> u32 {
    1
}

#[allow(clippy::trivially_copy_pass_by_ref)] // serde's `skip_serializing_if` passes a reference
fn is_one_spot(n: &u32) -> bool {
    *n == 1
}

#[allow(clippy::trivially_copy_pass_by_ref)] // serde's `skip_serializing_if` passes a reference
fn is_nothing(v: &f64) -> bool {
    *v == 0.0
}
