//! Operations: what a programmer asks for. A strategy crate turns one into a `Toolpath`.

use serde::{Deserialize, Serialize};

use crate::Vec3;

/// One machining operation in a setup.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Operation {
    pub id: String,
    pub name: String,
    /// Id of the tool in the document's tool list.
    pub tool: String,
    /// Index into the tool's presets, or None for the values below.
    pub preset: Option<usize>,
    pub spindle_rpm: f64,
    pub cutting_feed: f64,
    pub plunge_feed: f64,
    pub coolant: crate::Coolant,
    /// Where cutter radius compensation is done; most strategies use `Computer`.
    #[serde(default)]
    pub compensation: Compensation,
    pub kind: OperationKind,
    pub suppressed: bool,
    /// How far this toolpath keeps off the setup's fixtures, when it differs from the setup's
    /// (`None`: the setup's). Readers read [`crate::FixtureAvoid::of`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fixture_avoid: Option<crate::FixtureAvoid>,
    /// The setup's fixtures this toolpath treats as not there (Fusion's Ignore: a clamp or screw
    /// gone by this operation), by the `FixtureUse` id or fixture body name. Each one is said in a
    /// note, never silent.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fixtures_ignored: Vec<String>,
    /// The bodies this toolpath machines, when they aren't the setup's part (`None`: the part).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<OwnModel>,
    /// 2D and 3D Adaptive: a cut lighter than the side load asked runs faster than the typed
    /// feed, up to 1.5 times it, so the chip keeps its thickness (George, 2026-12-16: vary the
    /// feed with the load). Off: nothing cuts faster than the typed feed. A heavier cut slows
    /// down either way.
    #[serde(default = "yes", skip_serializing_if = "is_yes")]
    pub speed_up_light_cuts: bool,
    /// 2D and 3D Adaptive: open passes are cut climb and conventional in turn instead of going
    /// back to climb every one (George, 2026-12-23: "sometimes i will run them both ways"). A pass
    /// along a wall still climbs. The load and feed are the climb ones.
    /// 2D Contour along an open edge: every other roughing pass comes back along the edge, over the
    /// steps in and the depths alike, and the finishing passes all climb. A closed loop ends where it
    /// starts, so it is cut one way.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub both_ways: bool,
    /// 2D and 3D Adaptive: the feed while the tool cuts nothing, mm/min, as typed: slower than the
    /// cut too. `None`: worked out from the cutting feed, so it follows a change of that feed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub free_feed: Option<f64>,
    /// What the programmer wants the person at the machine to know about this toolpath, as typed.
    /// Written in the program over its moves and on the setup sheet; it changes no move. Empty:
    /// none, as in every older design.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub note: String,
    /// The math typed for this operation's numbers ([`crate::FieldFormula`]); the numbers it came to
    /// are the ones every reader reads. Empty: plain numbers, as in every older design.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub formulas: Vec<crate::FieldFormula>,
    /// The numbers nobody typed, by the names of [`crate::formula::FIELDS`] and
    /// [`crate::auto::ROUGH_PASSES`]: each follows what it was worked out from. A number that isn't
    /// named was typed. Empty in every older design, whose numbers stay as they are.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub auto: Vec<String>,
    /// Holes picked by size: every hole of these diameters is taken. The picks themselves are in
    /// `kind`, as for any toolpath, so this changes no cut. `None`: only what was clicked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub same_size: Option<SameSize>,
    /// Hand edits of the generated toolpath, applied in order after every generation
    /// ([`crate::edit`]). Empty: the toolpath is the strategy's own.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub edits: Vec<crate::edit::ToolpathEdit>,
    /// Where the speeds and feeds came from, so the post check and the setup sheet can say
    /// "calculated, no shop preset". Kept in step with `preset`: `Preset` exactly when `preset`
    /// is set. Older designs read `Typed`.
    #[serde(default)]
    pub feeds_source: FeedsSource,
    /// The speeds, feeds and steps the shop's speeds-and-feeds table filled in, and where each
    /// came from. A field not listed was typed (or came from a preset) and is never filled again;
    /// a field listed is filled afresh when the tool or the setup's material changes, and leaves
    /// the list once a person types it. Empty for an operation never filled, and older designs.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub feeds_filled: Vec<FilledFeed>,
    /// Set when the operation was rebuilt from another CAM program's job (plan
    /// `cam-plan/Plan - Rebuilt SurfCAM operations (2026-12-09).md`): where it came from, the
    /// source's own toolpath kept beside it, and what did not carry over. `None` for an operation
    /// made here. Every rebuilt operation's toolpath carries red findings until it is compared with
    /// the source's; it still posts (George's go-through rule, 2026-12-08).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub imported: Option<ImportedFrom>,
    /// The id of the operation this one was copied from with its setup ([`crate::Setup::copy_of`]),
    /// so the two can be compared. A copy of a copy names the first one. `None`: not such a copy.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub copy_of: Option<String>,
    /// What a paste left to look at ([`crate::Pasted`]); saving the toolpath's form clears it. `None`:
    /// nothing, and every older file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pasted: Option<crate::Pasted>,
}

/// Bodies a toolpath machines besides, or in place of, its setup's part: a fillet body at the foot
/// of a boss, a copy with its holes filled so the tool rides over them. Only what the cutter does at
/// feed goes by them; the part check always reads the setup's part.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OwnModel {
    /// Design bodies, by name; at least one.
    pub bodies: Vec<String>,
    /// The bodies stand in place of the setup's part, not beside it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub in_place: bool,
}

/// Every hole of some diameters, but for those a person took out ([`Operation::same_size`]).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SameSize {
    /// The diameters, mm.
    pub sizes: Vec<f64>,
    /// Holes of those diameters taken out by hand, as picks are named.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub left_out: Vec<String>,
}

impl SameSize {
    /// How close two diameters are to count as one size, mm.
    pub const WITHIN: f64 = 0.001;

    /// Whether a hole `diameter` across is of one of the sizes.
    pub fn has(&self, diameter: f64) -> bool {
        self.sizes.iter().any(|s| (s - diameter).abs() <= Self::WITHIN)
    }

    /// Without the sizes no hole can have, and each only once; `None` when no size is left.
    pub fn usable(self) -> Option<Self> {
        let mut kept = Self { sizes: Vec::new(), left_out: self.left_out };
        for size in self.sizes {
            if size.is_finite() && size > 0.0 && !kept.has(size) {
                kept.sizes.push(size);
            }
        }
        (!kept.sizes.is_empty()).then_some(kept)
    }
}

impl Operation {
    /// Longest [`Operation::note`], in characters.
    pub const MAX_NOTE_CHARS: usize = 300;

    /// This operation without its note, for a key of what it cuts.
    pub fn without_note(&self) -> std::borrow::Cow<'_, Self> {
        if self.note.is_empty() { std::borrow::Cow::Borrowed(self) } else { std::borrow::Cow::Owned(Self { note: String::new(), ..self.clone() }) }
    }
}

/// Where a rebuilt operation came from. Shown and turned into findings, never parsed: no decision
/// reads the source program's name or words.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ImportedFrom {
    /// The exporter's words for the source operation ("SurfCAM 2014: 2D Pocket, op 3").
    pub source: String,
    /// The id of the suppressed operation in the same setup holding the source's own moves as a
    /// [`Strategy::Locked`] toolpath, kept to compare with and deleted by the programmer once
    /// happy. `None`: no original was kept, or it was deleted. Both unsuppressed is a finding (both
    /// would cut).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub original: Option<String>,
    /// What did not carry over, one line each in shop words ("2 of 5 picked edges are not on this
    /// model", "SurfCAM's cusp height has no Millmold setting; step-over used"). Each is a red
    /// finding on the toolpath.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub gaps: Vec<String>,
    /// The last comparison of this operation's cut with its original's, when one was made. It
    /// counts only while its `key` is the key of the operation's toolpath, original, tool and
    /// stock as they are now; otherwise the operation is "not yet compared" again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compared: Option<ImportCompare>,
    /// It came in switched off with its original on, because its picks alone can't show that the
    /// two cut the same: a compare that finds them within tolerance switches them round, once. A
    /// person may switch it on at any time.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub waits: bool,
}

impl ImportedFrom {
    /// The gap line of an operation whose toolpath in the other program was out of date: none came
    /// over, and what is cut was made here from the settings alone
    /// ([`crate::made_without_original`]).
    pub const OUT_OF_DATE: &str = "its toolpath was out of date in the other program, so there is nothing to compare it with";
    /// At most this many gap lines are kept.
    pub const MAX_GAPS: usize = 200;
    /// Longest `source` or gap line, in characters.
    pub const MAX_TEXT_CHARS: usize = 2000;
    /// How far a rebuilt cut may differ from its original's before it is red, mm (0.002 in,
    /// George's plan default).
    pub const COMPARE_TOLERANCE: f64 = 0.0508;
}

/// How a rebuilt operation's cut differs from its original's: both run through the same stock on
/// a dexel grid of `cell` mm, and the material left compared column by column, both ways. The
/// heights are exact along the tool axis; across, a difference smaller than `cell` may not show,
/// so a `cell` coarser than [`ImportedFrom::COMPARE_TOLERANCE`] is said (Verify Vera, #338).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ImportCompare {
    /// SHA-256 hex of what was compared: the rebuilt toolpath's moves, the original's moves hash,
    /// both tools and the stock.
    pub key: String,
    /// The grid, mm.
    pub cell: f64,
    /// Most the rebuilt operation cuts deeper or wider than the original, mm (0 when nowhere),
    /// and where, in the operation's frame.
    pub deeper: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deeper_at: Option<crate::Vec3>,
    /// `deeper` came from how far across the original reaches as deep, so the real difference is
    /// at least that (Verify Vera, #350).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub deeper_at_least: bool,
    /// Most it leaves above what the original left, mm (0 when nowhere), and where.
    pub leaves: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub leaves_at: Option<crate::Vec3>,
    /// The same for `leaves`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub leaves_at_least: bool,
    /// Where the two cuts differ only in air: above the Conservative in-process stock the
    /// operations before it leave, grown by [`ImportedFrom::COMPARE_TOLERANCE`], or beside it
    /// (leads, links and overruns that differ, Verify Vera on #570 and 2026-12-24).
    /// Not counted in `deeper` or `leaves`; shown as a note, never as a match by itself. `None`
    /// when they differ nowhere in air, or when air was not told apart (`air_not_known`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub in_air: Option<ImportInAir>,
    /// Why air could not be told apart (the stock before the operation could not be made): every
    /// difference was then counted in `deeper` and `leaves`, air or not.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub air_not_known: Option<String>,
    /// SHA-256 hex of the stock air was read from: each setup its stock comes from (id, stock,
    /// zero) and each operation before it (id, tool, moves). The compare reads "not yet compared"
    /// once that stock is made differently. `None` when air was not told apart.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stock_key: Option<String>,
}

/// The differences of an [`ImportCompare`] that lie only in air, in the operation's frame.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ImportInAir {
    /// Most the two cuts' heights differ there, mm, and where.
    pub most: f64,
    pub at: crate::Vec3,
    /// The XY box holding every such difference, mm.
    pub lo: [f64; 2],
    pub hi: [f64; 2],
}

fn is_yes(v: &bool) -> bool {
    *v
}

/// One value the shop's speeds-and-feeds table filled in on an operation.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FilledFeed {
    pub field: FeedField,
    pub from: FeedFrom,
}

/// The operation values the speeds-and-feeds table fills.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FeedField {
    SpindleRpm,
    CuttingFeed,
    PlungeFeed,
    /// `Passes::stepover`.
    Stepover,
    /// `Passes::stepdown`.
    Stepdown,
}

impl FeedField {
    /// A speed or a feed, which goes with the tool; a step goes with the cut.
    pub fn is_speed(self) -> bool {
        match self {
            Self::SpindleRpm | Self::CuttingFeed | Self::PlungeFeed => true,
            Self::Stepover | Self::Stepdown => false,
        }
    }
}

/// Where a filled value came from, said in words on the form and the setup sheet.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum FeedFrom {
    /// A row of the shop's table for this material, tool, cut and size. `row` is the row's own
    /// words ("Aluminum · as supplied · end mill · adaptive · 1/4\"").
    ShopRow { row: String },
    /// The shop's row for the nearest tool size the table has (`row_diameter`, mm); a chip load
    /// is scaled to this tool's size.
    NearestDiameter { row: String, row_diameter: f64 },
    /// The tool's own preset, used before a built-in value when the table has no row.
    ToolPreset { name: String },
    /// Worked out from the shop's materials file for `material` and what the tool is made of, when
    /// the table has no row and the tool no preset for it.
    MaterialsFile { material: String },
    /// Built-in starting values: the table has no row for this material, tool or cut.
    BuiltIn { why: String },
}

/// Where an operation's speeds and feeds came from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FeedsSource {
    /// Typed by the programmer (or from a design saved before this was kept).
    #[default]
    Typed,
    /// The tool's preset named by `Operation::preset`.
    Preset,
    /// Worked out for the setup's material: from the shop's speeds-and-feeds table
    /// ([`Operation::feeds_filled`] says which row) or the materials file.
    Calculated,
}

/// How the tool is oriented for the whole operation.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum OperationKind {
    /// 3-axis, tool along the WCS Z axis.
    ThreeAxis(Strategy),
    /// 3+2: the strategy runs in a tilted work plane (origin, X and Z axes in WCS coordinates).
    Positional { origin: Vec3, x_axis: Vec3, z_axis: Vec3, strategy: Strategy },
    /// Simultaneous multi-axis.
    MultiAxis(MultiAxisStrategy),
}

impl OperationKind {
    /// The strategy a 3-axis or 3+2 operation runs; `None` for simultaneous multi-axis.
    pub fn strategy(&self) -> Option<&Strategy> {
        match self {
            OperationKind::ThreeAxis(strategy) | OperationKind::Positional { strategy, .. } => Some(strategy),
            OperationKind::MultiAxis(_) => None,
        }
    }
}

/// The 2.5D and 3D strategies. Geometry is named by design face and edge ids, resolved through
/// `kernel-api` by the strategy crate. `Engrave` is text cut on a flat face ([`Engrave`]).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "strategy", rename_all = "snake_case")]
pub enum Strategy {
    /// `ends`: how far each pass runs past the stock and the arcs down onto it and up off it.
    /// `None` (older files, or not chosen) is [`FaceEnds::for_tool`].
    /// `finish_depth` (mm): a last pass over the whole face this deep, the depths above it as even as
    /// ever. 0 (older files and the default, left out of the file): none.
    /// `direction`: which way the passes run. Older files have none and run along X.
    /// `outline`: faces or edges of the part that say what is faced: each pass runs on past them until the
    /// tool is clear of them. Empty (older files and the default, left out of the file): the whole stock.
    /// `boundary`: a [`Boundary3d::Box`], `Circle`, `Chain` or `Sketch` that says it instead; the area in it
    /// is what is faced, not where the tool's center stays. `None` (older files and the default, left out).
    Face {
        passes: Passes,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ends: Option<FaceEnds>,
        #[serde(default, skip_serializing_if = "crate::probe::is_zero")]
        finish_depth: f64,
        #[serde(default, skip_serializing_if = "FaceDirection::is_along_x")]
        direction: FaceDirection,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        outline: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        boundary: Option<Boundary3d>,
    },
    /// `stepovers`, `finish_passes` and `finish_stepover` decided 2026-12-06 (integrator;
    /// plate match): `stepovers` roughing passes `passes.stepover` apart, working in toward
    /// the edge, then `finish_passes` passes `finish_stepover` (mm) apart, the last on the edge
    /// (less any radial stock), at the final depth only, or at as few even depths as the tool's
    /// flutes reach. Older files read 1, 0 and 0: one pass on the edge at every depth, as before.
    /// A `passes.stepdown` of 0 is one pass at full depth, or as few even ones as the flutes reach
    /// (George, 2026-12-23).
    /// `entry`: where each loop starts, picked on the part (George, 2026-12-07: "we even have a
    /// button to select the position"): a point in design coordinates, mm, so it stays put when
    /// the WCS or a 3+2 plane moves; each loop starts at its point nearest the pick, on a 3+2
    /// operation after projecting the pick along the tool axis. `None` (older files and the
    /// default): the strategy picks a corner where a lead fits. Decided 2026-12-07 (integrator).
    Contour2d {
        edges: Vec<String>,
        passes: Passes,
        side: Side,
        #[serde(default = "one")]
        stepovers: u32,
        #[serde(default)]
        finish_passes: u32,
        #[serde(default)]
        finish_stepover: f64,
        /// Holding tabs left standing on each closed loop, `None` for none. Decided 2026-12-06
        /// (George: every tab setting is the programmer's choice per job; integrator).
        #[serde(default)]
        tabs: Option<Tabs>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        entry: Option<Vec3>,
        /// Cut only the picked edges, as open chains, instead of the whole face loop each lies
        /// on (Verify Vera, 2026-12-20). `side` then reads per chain: `Outside` the air side,
        /// `Inside` the metal side, `On` the tool centre on the edge. Picks that close a loop
        /// cut that loop as a closed contour with a note; separate runs cut as their own chains;
        /// a fork or a gap leaves that run out with a red finding. False (older files and the
        /// default): one picked edge means its whole loop, as before. Left out of the file when
        /// false.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        open_chain: bool,
        /// The loops (with `open_chain`, the runs of edges) cut on another side than `side`, each by
        /// one of the picks on it (George, 2026-12-26: "The side selection should be per loop").
        /// All picks on one loop share its side; one whose edge is not in `edges` is not read.
        /// Older files and the default: none, every loop on `side`. Left out of the file when empty.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        sides: Vec<LoopSide>,
        /// The last finishing pass is run a second time at the same size (with no finishing pass,
        /// the one on the edge). Left out of the file when false, as in older files.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        spring_pass: bool,
        /// Every roughing pass runs its whole length, over stock and air alike. False (older
        /// files and the default): with two or more, each is cut only where stock stands. Left
        /// out of the file when false.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        full_passes: bool,
        /// Go round the outline of these as seen along the tool, all heights together, in place of
        /// picked edges: `edges` is then empty and `side` `Outside`. Holes through them are not
        /// part of it. `None` (older files and the default): the picked edges. Left out of the file
        /// when `None`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        silhouette: Option<BoundaryAround>,
    },
    Pocket2d {
        faces: Vec<String>,
        passes: Passes,
        /// Rest machining: clear, at each depth, only where the operations before this one
        /// left material (read from the conservative in-process stock). Off in a file without
        /// it.
        #[serde(default)]
        rest: bool,
    },
    /// `from_outside`: enter from outside the stock (the setup's `Stock`) at full depth where the
    /// tool fits there, instead of helixing down inside the part. Decided 2026-12-05 (integrator).
    ///
    /// `heavy_bite`: what to do where the path's engagement would exceed the limit (mostly near
    /// walls and in corners). Decided 2026-12-06 (integrator, George's choice per operation).
    Adaptive2d {
        faces: Vec<String>,
        passes: Passes,
        optimal_load: f64,
        #[serde(default)]
        from_outside: bool,
        #[serde(default)]
        heavy_bite: HeavyBite,
        /// Rest machining: clear, at each depth, only where the operations before this one
        /// left material (read from the conservative in-process stock). Off in a file without
        /// it.
        #[serde(default)]
        rest: bool,
        /// The trial switch, as 3D Adaptive's: the passes are steered by the stock left standing. Off,
        /// and not written, unless ticked.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        new_passes: bool,
        /// As 3D Adaptive's: the radius left where a wall meets the floor and the part is drawn sharp
        /// (mm). `None` (saved files): the tool's own corner radius.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        corner_to_leave: Option<f64>,
    },
    Slot {
        edges: Vec<String>,
        passes: Passes,
    },
    /// A chamfer mill's flank on the picked `edges`, `width` wide (mm), the tip `tip_offset`
    /// below the chamfer's lower edge. Depth is measured from the operation's top.
    ///
    /// The wall-side edge of a chamfer already modelled in the part: the engine passes the sharp edge the
    /// chamfer replaced (the wall-side edge carried up to the top face's plane) and the modelled
    /// chamfer's width; with `past_model` the strategy cuts `width` past the model's chamfer.
    Chamfer2d {
        edges: Vec<String>,
        /// The chamfer's leg (45°), or the edge radius when `profile` is [`EdgeProfile::Radius`].
        width: f64,
        /// How far below the chamfer's wall leg a pointed tool's tip runs. Read only for a
        /// pointed tool cutting a [`EdgeProfile::Chamfer`] in one pass; a stepped cut ignores it.
        tip_offset: f64,
        /// Chamfer or round (George, 2026-12-21). Older files read as a chamfer.
        #[serde(default, skip_serializing_if = "EdgeProfile::is_chamfer")]
        profile: EdgeProfile,
        /// The largest ridge (mm) left between steps when the edge is cut in steps (any tool but a
        /// pointed one on a chamfer). `0 < cusp < width`. Radial and axial stock to leave, when
        /// the operation has them, are taken along the profile's normal.
        #[serde(default = "default_chamfer_cusp")]
        cusp: f64,
        /// Arc on and arc off at each loop's start (George, 2026-12-07). `None` (older files)
        /// goes straight down beside the edge as before; new operations start with
        /// [`Leads::for_tool`].
        #[serde(default, skip_serializing_if = "Option::is_none")]
        leads: Option<Leads>,
        /// `width` is the extra cut past a chamfer already modelled on a picked edge (George,
        /// 2026-12-22: "extra like Fusion"; 0 cuts it as modelled). `false` in a file saved before
        /// that (a command that leaves it out means `true`): `width` is then the whole chamfer from the
        /// sharp edge, as it was, and a modelled pick is shown red
        /// ([`crate::toolpath::FindingKind::ChamferWidthUnconfirmed`]) until the operation is
        /// saved again. The form always writes `true`. Sharp edges cut `width` either way.
        #[serde(default)]
        past_model: bool,
        /// Chamfer only the picked edges, as open chains, each from its air side, instead of the
        /// whole loop each lies on (as `Contour2d.open_chain`). Picks that close a loop are cut
        /// all the way round. False (older files and the default): one picked edge means its
        /// whole loop. Left out of the file when false.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        open_chain: bool,
    },
    /// `tip_through` and `break_through` decided 2026-12-06 (integrator; plate match):
    /// the cycle goes deeper than the hole's depth by the tool's point length
    /// (`(diameter / 2) / tan(tip_angle / 2)`) when `tip_through`, plus `break_through` (mm), so
    /// a through hole is drilled to its full diameter. Taps ignore `tip_through` (a tap's depth
    /// is the thread's); `break_through` applies to every cycle. Older files read off and 0.
    Drill {
        holes: Vec<String>,
        cycle: DrillCycle,
        /// Chamfer each hole's top edge with a pointed tool (chamfer mill, spot drill,
        /// countersink) plunged in `cycle` (George, 2026-12-07): the depth is worked out from the
        /// tool's tip angle and tip diameter so the chamfer comes out the size asked. `None`: an
        /// ordinary drilling op, each hole to its own depth. Serde default, so older files read.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        chamfer: Option<HoleChamfer>,
        #[serde(default)]
        tip_through: bool,
        #[serde(default)]
        break_through: f64,
        /// The point and `break_through` go only past the holes that are open below, and no farther
        /// than they are open; blind ones beside them keep their own depth. Not with a `bottom_face`,
        /// which every hole is drilled past. Left out of the file when off: older files go past every hole.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        through_only: bool,
        /// A hole that runs through the part is drilled on to the bottom of the stock (then the
        /// point and `break_through` past it), so the stock left under the part is cut too. A
        /// blind hole keeps its own depth. Left out of the file when off.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        to_stock_bottom: bool,
        /// A flat face square to the tool that every hole is drilled down to (then the point and
        /// `break_through` past it), whatever the hole's own depth: the far lug of a hole through
        /// two. It goes before `to_stock_bottom`; a hole that starts under it keeps its own depth.
        /// Left out of the file when not picked.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        bottom_face: Option<String>,
        /// Feed height (mm above each hole's top): the cycle's R plane, where it starts feeding.
        /// `None` (older files) is [`DEFAULT_DRILL_FEED_HEIGHT`]. Above 0.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        feed_height: Option<f64>,
        /// Where every hole is started from, typed or picked. `None` (older files): each from its own
        /// top, or over the stock still standing on it. Left out of the file then.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        top: Option<DrillTop>,
    },
    /// Helical thread milling, internal or external. Fields after `pitch` decided 2026-12-06
    /// (integrator; `cam-plan/Plan - Thread milling (2026-12-06).md` section 3). Every one has a
    /// serde default, so files saved before read; a `None` length is taken from the hole (or the
    /// named thread) when the toolpath is made.
    ThreadMill {
        holes: Vec<String>,
        internal: bool,
        /// Thread pitch, mm (crest to crest, not the lead).
        pitch: f64,
        /// The thread as named on the drawing or the hole (`1/2-13 UNC-2B`, `M8x1.25-6H`), read
        /// through the app's thread service; `None` when the fields below are typed alone.
        #[serde(default)]
        thread: Option<String>,
        #[serde(default)]
        hand: ThreadHand,
        /// Number of starts; the lead is `starts * pitch`.
        #[serde(default = "one")]
        starts: u32,
        /// Major diameter, mm (internal: the groove root; external: the stock diameter).
        #[serde(default)]
        major_diameter: Option<f64>,
        /// Radial depth of the profile, mm; `None` for the named thread's or the 60° default.
        #[serde(default)]
        thread_depth: Option<f64>,
        /// Thread start and end heights, mm in the setup's WCS (or the work plane).
        #[serde(default)]
        top: Option<f64>,
        #[serde(default)]
        bottom: Option<f64>,
        /// How many of a multi-tooth mill's teeth each axial step uses; `None` uses as many as
        /// fit (one step where the teeth cover the thread).
        #[serde(default)]
        teeth_per_step: Option<u32>,
        /// Radial passes to full depth, equal chip area per pass.
        #[serde(default = "one")]
        radial_passes: u32,
        /// Repeat the last pass at full depth.
        #[serde(default)]
        spring_pass: bool,
        #[serde(default)]
        direction: ThreadDirection,
        /// Where the cutting feed is measured. Left out of the file at the default, the cutting
        /// edge, which is how every older file reads (George's card, 2026-12-22).
        #[serde(default, skip_serializing_if = "ThreadFeed::is_default")]
        feed_at: ThreadFeed,
    },
    /// Helical boring of round holes (`internal`) or bosses, picked by their round wall face as
    /// for `Drill`: down on a helix at `pitch` per turn (mm; None = 10% of the tool's diameter),
    /// then a flat circle at `passes.bottom`, in radial rings `passes.stepover` apart from the
    /// drilled hole (or from solid) out to the wall less `passes.radial_stock_to_leave`.
    /// `finishing_passes` more turns at the full radius, `spring_pass` one repeat there.
    /// `radial_passes` cuts only that many rings inside a round hole, counted in from the wall
    /// `passes.stepover` apart (at least 1; None = as many as clear everything from the hole
    /// already there); a middle left standing is named (`FindingKind::CoreLeft`). Decided
    /// 2026-12-23 (integrator, comparison part 7).
    /// `break_through` is how far past the end of a hole that is open below it goes (mm), so the
    /// tool's corner radius leaves no tight ring there: None = [`crate::Tool::bore_break_through`]. Each hole
    /// is judged on its own; a blind one, a cone and a boss stop at their own end, and a typed bottom
    /// (`HeightRef::follows` off) wins. Decided 2026-12-25 (integrator).
    /// `direction` is Climb or Conventional (Both is refused). Plan
    /// `cam-plan/Plan - Bore and Trace (2026-12-06).md`; decided 2026-12-06 (integrator).
    Bore {
        holes: Vec<String>,
        #[serde(default = "yes")]
        internal: bool,
        passes: Passes,
        #[serde(default)]
        pitch: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        radial_passes: Option<u32>,
        #[serde(default = "one_pass")]
        finishing_passes: u32,
        #[serde(default)]
        spring_pass: bool,
        #[serde(default)]
        direction: CutDirection,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        break_through: Option<f64>,
    },
    /// The tool's centre along picked edges and curves (`<owner>::<name>` refs, as Scribe), joined
    /// into chains, at each depth from `passes.top` to `passes.bottom` by `passes.stepdown`.
    /// `axial_offset` lowers the tip further (mm; negative raises it). `chamfer` puts a chamfer
    /// mill's flank on the curve at `width`, the tip `tip_offset` below it, as `Chamfer2d`.
    /// Same plan. `sketch_curves` are the sketch lines and texts it follows beside them (left out
    /// of the file when empty; older files have none).
    Trace {
        #[serde(default)]
        curves: Vec<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        sketch_curves: Vec<SketchCurves>,
        passes: Passes,
        #[serde(default)]
        axial_offset: f64,
        #[serde(default)]
        chamfer: Option<TraceChamfer>,
    },
    /// 3D strategies (made by cam-surface; `cam-plan/Plan - 3D milling toolpaths (2026-12-05).md`).
    /// For each: `faces` are the faces to machine, and empty means every face of the setup's part
    /// bodies; every other part face is still avoided, never cut into. `passes` gives the heights
    /// (`top`, `bottom`), the stock to leave, the linking heights and the entry, and its
    /// `stepover` and `stepdown` where the strategy steps. `tolerance` is how far the path may
    /// stand from the exact one, never into the part (mm). Decided 2026-12-05 (integrator): no
    /// saved file held a 3D operation before, so `passes` is required. `surfaces` sets faces apart
    /// to cut with their own stock, to stay clear of, or to ride on ([`SurfaceGroup`]).
    ///
    /// 3D adaptive roughing: level by level from `passes.top` down to `passes.bottom` every
    /// `passes.stepdown`, each level cleared like `Adaptive2d` at `passes.stepover` radial width.
    /// `rest`: cut only where the operations before this one left material (the simulation's
    /// conservative stock, which never shows less than is there); off clears everything inside
    /// the boundary. Saved files read off; a new operation starts with it on (the shop's
    /// roughing is rest roughing on almost every job). First in its setup, it reads the setup's
    /// stock, which is ordinary roughing.
    Adaptive3d {
        faces: Vec<String>,
        passes: Passes,
        optimal_load: f64,
        #[serde(default = "rough_tolerance")]
        tolerance: f64,
        #[serde(default)]
        boundary: Boundary3d,
        #[serde(default)]
        surfaces: Vec<SurfaceGroup>,
        #[serde(default)]
        rest: bool,
        /// Step up (George, 2026-12-10: "Our 3d adaptive lacks the step up"): after the levels,
        /// each space between two levels is cut again from the bottom up in steps of at most this
        /// (mm), only where the part's slope left steps. `None` (saved files): off.
        #[serde(default)]
        fine_stepdown: Option<f64>,
        /// Flats (George, 2026-12-10: "I also want it to detect where flats are"): a level is added
        /// just above every flat face facing up, so each flat is cleared to its stock to leave.
        /// Saved files read off.
        #[serde(default)]
        flats: bool,
        /// The trial switch of 3D Adaptive (George, 2026-12-25: "Let's do all three"): the passes
        /// are steered by the stock left standing. Off, and not written, unless ticked.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        new_passes: bool,
        /// How the tool goes from one pass to the next at a depth. Saved files without it stay down.
        #[serde(default, skip_serializing_if = "BetweenPasses::stays_down")]
        between_passes: BetweenPasses,
        /// The radius left where a wall meets a flat floor and the part is drawn sharp (mm). A corner
        /// drawn with a radius keeps that one. `None` (saved files): the tool's own corner radius.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        corner_to_leave: Option<f64>,
        /// How far (mm) the tool's tip goes past the part's own lower edge at each place, never lower
        /// than `passes.bottom`. `None` (saved files) goes down to `passes.bottom` everywhere.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        past_part: Option<f64>,
        /// Closed openings in the part's top no wider than this (mm) are ridden over, not roughed.
        /// `None` (saved files) goes down into every one the tool fits.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cap_openings: Option<f64>,
        /// Round holes the stock before the operation still fills are passed over until they are
        /// drilled. Saved files read off; a new operation starts with it on.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        cover_undrilled: bool,
    },
    /// Parallel finishing: lines `passes.stepover` apart (measured flat) at `angle` (radians,
    /// counter-clockwise from +X seen from +Z), followed over the faces.
    Parallel3d {
        faces: Vec<String>,
        passes: Passes,
        angle: f64,
        #[serde(default = "finish_tolerance")]
        tolerance: f64,
        #[serde(default)]
        boundary: Boundary3d,
        /// What a drawn boundary holds: the tool's center, or where it touches the part. Saved files
        /// without it hold the center.
        #[serde(default, skip_serializing_if = "BoundaryBy::is_center")]
        boundary_by: BoundaryBy,
        /// Only faces at least this steep are finished (radians from flat), judged where the tool
        /// touches. Saved files without it start at flat.
        #[serde(default, skip_serializing_if = "is_flat")]
        slope_from: f64,
        /// Only faces no steeper than this are finished (radians from flat), an upright wall being a
        /// right angle. Saved files without it go to upright.
        #[serde(default = "upright", skip_serializing_if = "is_upright")]
        slope_to: f64,
        #[serde(default)]
        surfaces: Vec<SurfaceGroup>,
        #[serde(default)]
        direction: CutDirection,
        /// Ride over every closed opening in the part's top (a hole's or a pocket's mouth,
        /// whatever faces its rim runs over) no wider than this (mm), on a cap that follows the
        /// surface round it, instead of dropping in (George, 2026-12-09: "avoid holes if i
        /// want", "stitch weird holes and go over those"). `None` drops into them.
        #[serde(default)]
        cap_openings: Option<f64>,
        /// Pass over a hole the stock before this toolpath still fills, and cut it as the part shows
        /// once it is drilled (part 7312-07, 2026-12-23). Saved files read off; new toolpaths and
        /// commands that leave it out are on.
        #[serde(default)]
        cover_undrilled: bool,
    },
    /// Flow finishing (aka Flowline): passes that follow the picked faces' own lines, one way or
    /// the other (`along`), no more than `passes.stepover` apart measured on the face, each
    /// dropped onto the whole part so nothing else is cut into. The faces are the boundary.
    Flow3d {
        faces: Vec<String>,
        passes: Passes,
        #[serde(default)]
        along: FlowLines,
        /// The scallop height to leave (mm). Set, a round-ended tool's passes are spaced by it
        /// and the face's own curve, in place of `passes.stepover`; a flat end mill keeps the
        /// stepover and the toolpath says so. `None` uses `passes.stepover`.
        #[serde(default)]
        cusp: Option<f64>,
        /// How far past the faces' edges each pass carries on, straight on in line with the face
        /// (mm; George, 2026-12-25). 0 stops at the edges.
        #[serde(default)]
        extension: f64,
        #[serde(default = "finish_tolerance")]
        tolerance: f64,
        #[serde(default)]
        surfaces: Vec<SurfaceGroup>,
        #[serde(default)]
        direction: CutDirection,
    },
    /// Blend finishing (Fusion's 3D Blend between two curves; not the Blend band inside Steep and
    /// Shallow): passes that run along one edge of the picked faces and turn evenly into the shape
    /// of the edge on the other side (George, 2026-12-25: "i want one edge to the next"), no more
    /// than `passes.stepover` apart measured on the faces, each dropped onto the
    /// whole part so nothing else is cut into. The faces are the boundary.
    Blend3d {
        faces: Vec<String>,
        passes: Passes,
        /// How far past the faces' outline the passes carry on, straight on in line with the faces
        /// (mm; George, 2026-12-22: "adding the tanget extension in there on blend would be
        /// fantastic"). 0 stops at the outline.
        #[serde(default)]
        extension: f64,
        /// Two curves along the picked faces' edges for the passes to run between, from `start` to
        /// `end`. `None`: Blend finds two opposite edges of the faces itself.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        curves: Option<BlendCurves>,
        #[serde(default)]
        order: BlendOrder,
        /// Without `curves`: between the other two edges instead of the two Blend finds.
        #[serde(default)]
        turned: bool,
        /// The scallop height to leave (mm), as Flow's: `None` uses `passes.stepover`.
        #[serde(default)]
        cusp: Option<f64>,
        #[serde(default = "finish_tolerance")]
        tolerance: f64,
        #[serde(default)]
        surfaces: Vec<SurfaceGroup>,
        #[serde(default)]
        direction: CutDirection,
    },
    /// Scallop finishing: passes `passes.stepover` apart measured along the surface.
    Scallop3d {
        faces: Vec<String>,
        passes: Passes,
        #[serde(default = "finish_tolerance")]
        tolerance: f64,
        #[serde(default)]
        boundary: Boundary3d,
        #[serde(default)]
        surfaces: Vec<SurfaceGroup>,
        #[serde(default)]
        direction: CutDirection,
    },
    /// Pencil: along the inside corners where the tool touches two faces at once.
    Pencil3d {
        faces: Vec<String>,
        passes: Passes,
        #[serde(default = "finish_tolerance")]
        tolerance: f64,
        #[serde(default)]
        boundary: Boundary3d,
        #[serde(default)]
        surfaces: Vec<SurfaceGroup>,
    },
    /// Contour (waterline) finishing: closed passes at heights `passes.stepdown` apart.
    Contour3d {
        faces: Vec<String>,
        passes: Passes,
        #[serde(default = "finish_tolerance")]
        tolerance: f64,
        #[serde(default)]
        boundary: Boundary3d,
        /// What a drawn boundary holds: the tool's center, or where it touches the part. Saved files
        /// without it hold the center.
        #[serde(default, skip_serializing_if = "BoundaryBy::is_center")]
        boundary_by: BoundaryBy,
        /// Only faces no steeper than this are finished (radians from flat), an upright wall being a
        /// right angle. Saved files without it go to upright.
        #[serde(default = "upright", skip_serializing_if = "is_upright")]
        slope_to: f64,
        #[serde(default)]
        surfaces: Vec<SurfaceGroup>,
        #[serde(default)]
        direction: CutDirection,
        /// Only walls steeper than this (radians from flat) are contoured; flatter areas are left
        /// for another finish. Defaults to 30° from flat, as Steep and shallow.
        #[serde(default = "steep_slope")]
        slope: f64,
        /// The scallop height to leave (mm): set, the stepdown is worked out from it at the
        /// wall's slope for a round-ended tool, in place of `passes.stepdown`, as Steep and
        /// shallow does. `None` uses `passes.stepdown`.
        #[serde(default)]
        cusp: Option<f64>,
        /// Go down each wall in one spiral instead of level by level where the levels close
        /// round it, as Steep and shallow's `spiral`.
        #[serde(default)]
        spiral: bool,
        /// How far (mm) the tool's tip goes past the part's own lower edge at each place, never lower
        /// than `passes.bottom`. `None` (saved files) goes down to `passes.bottom` everywhere.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        past_part: Option<f64>,
    },
    /// Steep and shallow finishing: contour passes `passes.stepdown` apart where the surface is
    /// steeper than `slope` (radians from flat), and passes `passes.stepover` apart on the rest.
    /// `slope` defaults to 30° from flat, the shop's usual (George, 2026-12-06).
    SteepShallow3d {
        faces: Vec<String>,
        passes: Passes,
        #[serde(default = "steep_slope")]
        slope: f64,
        #[serde(default = "finish_tolerance")]
        tolerance: f64,
        #[serde(default)]
        boundary: Boundary3d,
        /// What a drawn boundary holds: the tool's center, or where it touches the part. Saved files
        /// without it hold the center.
        #[serde(default, skip_serializing_if = "BoundaryBy::is_center")]
        boundary_by: BoundaryBy,
        /// Only faces at least this steep are finished (radians from flat), judged where the tool
        /// touches. Saved files without it start at flat.
        #[serde(default, skip_serializing_if = "is_flat")]
        slope_from: f64,
        /// Only faces no steeper than this are finished (radians from flat), an upright wall being a
        /// right angle. Saved files without it go to upright.
        #[serde(default = "upright", skip_serializing_if = "is_upright")]
        slope_to: f64,
        /// How the shallow passes run: straight across, or in from the edge. Saved files without it
        /// run straight.
        #[serde(default, skip_serializing_if = "ShallowPasses::is_straight")]
        shallow_passes: ShallowPasses,
        #[serde(default)]
        surfaces: Vec<SurfaceGroup>,
        #[serde(default)]
        direction: CutDirection,
        /// The scallop height to leave (mm). Set, the passes are spaced so a ball or bull nose
        /// leaves no taller ridge at the surface's own slope, in place of `passes.stepdown` and
        /// `passes.stepover`; a flat end mill leaves no defined ridge, so it keeps those and the
        /// toolpath says so. `None` uses `passes`.
        #[serde(default)]
        cusp: Option<f64>,
        /// How far each kind of pass reaches into the other's part (mm). `None` is half the
        /// stepover.
        #[serde(default)]
        overlap: Option<f64>,
        /// The shallow passes' direction (radians, counter-clockwise from +X seen from +Z).
        /// `None` runs them along X.
        #[serde(default)]
        shallow_angle: Option<f64>,
        /// How wide a band along the edge of each shallow area is finished by passes that follow
        /// the edge, wrapping round fillets and corners, before parallel passes finish the
        /// middle, as a share of the tool's diameter (0.3 = 30%). George, 2026-12-06: parallel
        /// leaves step marks where the tool is a little too big for a radius, and the band
        /// should follow the tool size and stepover, not a set number of passes. 0 is parallel
        /// only. At most [`MAX_EDGE_BAND`].
        #[serde(default)]
        edge_band: f64,
        /// Ride over every closed opening in the part's top (a hole's or a pocket's mouth,
        /// whatever faces its rim runs over) no wider than this (mm), on a cap that follows the
        /// surface round it, instead of dropping in (George, 2026-12-09: "avoid holes if i
        /// want", "stitch weird holes and go over those"). `None` drops into them.
        #[serde(default)]
        cap_openings: Option<f64>,
        /// Pass over a hole the stock before this toolpath still fills, and cut it as the part shows
        /// once it is drilled (part 7312-07, 2026-12-23). Saved files read off; new toolpaths and
        /// commands that leave it out are on.
        #[serde(default)]
        cover_undrilled: bool,
        /// Spiral the steep contours (George, 2026-12-09: a spiral option for steep walls, for
        /// steel): where one closed contour has one below it, the tool goes down to it over one
        /// lap instead of stepping down; one way round. Saved files read off.
        #[serde(default)]
        spiral: bool,
        /// How far (mm) the tool's tip goes past the part's own lower edge at each place, never lower
        /// than `passes.bottom`. `None` (saved files) goes down to `passes.bottom` everywhere.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        past_part: Option<f64>,
    },
    Engrave(Engrave),
    /// Measure the part with a spindle probe and update the setup's own work offset (shop rule:
    /// always its own). Its toolpath holds `ProbeMove` and `Probe` moves only, with no spindle
    /// speed and no coolant.
    Probe(crate::probe::Probe),
    /// Follow curves an imported file gives on their own (scribe lines) with the tool tip, on
    /// the part's surface under them, at a fixed tool axis. `curves` are imported-curve
    /// references (`<Import feature id>::<curve name>`, INTERFACES.md); at least one. `depth`
    /// (mm, zero or more) is how far below the surface point the tip runs, along the tool axis.
    /// From `passes` only `clearance_height` and `retract_height` are read, as distances above
    /// the top of the stock and part in the operation's frame (so a rapid between cuts is above
    /// everything, however tall the part is elsewhere); its top, bottom, steps and stock to
    /// leave are not. Made by `solidcraft-cam-scribe`. Decided 2026-12-06 (integrator).
    Scribe {
        curves: Vec<String>,
        depth: f64,
        passes: Passes,
    },
    /// The two flanks of a dovetail tenon, cut with a [`crate::ToolKind::DovetailMill`] in the
    /// pre-op that makes the tenon (OP 40, tenon up). Decided 2026-12-09 (Verify Vera, plan
    /// "Dovetail pre-op OP 40"); the rules a toolpath follows:
    ///
    /// - `tenon` is the op's own copy, in this setup's frame (tenon pointing up, +Z), running along
    ///   `tenon.along`; `at` is the middle of its root (where it meets the stock, `width` wide) on
    ///   the step floor, in WCS coordinates, so the far face is `tenon.height` above it. The button
    ///   puts `at` under the WCS on the stock's middle line. It is never read from another
    ///   setup's stock; a tenon that differs from the held setup's is a finding, never a refusal.
    /// - Angles: `tenon.angle` is from vertical (the tool axis), the same convention as the
    ///   tool's `taper_angle` (half angle from the axis), so a 45° tenon wants a 45° cutter. More
    ///   than 0.1° apart is a finding; the cut follows the cutter.
    /// - The tip, at the tool's `diameter`, runs on the step floor plus `axial_stock`, its centre
    ///   `width / 2 + diameter / 2 + radial_stock` from the tenon's middle line (a corner radius
    ///   leaves its fillet at the root). The whole height is cut at one depth.
    /// - `radial_passes` come in from outside, `stepover` apart (read when more than one); each
    ///   flank is its own run, cut in `direction` (climb or conventional; both-ways is refused).
    /// - Entry and exit run along the tenon from beyond the stock's ends, with no plunge and no
    ///   lift while the tool is under the overhang; links between runs go the same way.
    /// - From `passes` only `clearance_height` and `retract_height` are read (as Scribe).
    /// - A tool that is not a dovetail mill gives an empty toolpath with a finding; reach shorter
    ///   than the tenon or a neck that would touch the far edge are findings (that flank left
    ///   out), never a refusal. Computer compensation only.
    DovetailFlanks {
        tenon: crate::Tenon,
        at: Vec3,
        #[serde(default)]
        radial_stock: f64,
        #[serde(default)]
        axial_stock: f64,
        #[serde(default = "one_pass")]
        radial_passes: u32,
        #[serde(default)]
        stepover: f64,
        #[serde(default)]
        direction: CutDirection,
        passes: Passes,
    },
    /// A toolpath brought in from another program and never regenerated ([`LockedToolpath`]).
    /// Decided 2026-12-07 (integrator, Verify Vera; plan "Imported jobs and locked toolpaths").
    Locked(LockedToolpath),
    /// A Manual NC entry between two operations: a comment, a stop, an optional stop, a dwell or
    /// typed lines ([`crate::manual`]). No tool and no cut; only as `OperationKind::ThreeAxis`.
    /// Its toolpath is [`crate::ManualNc::toolpath`]'s, not a strategy crate's. Decided
    /// 2026-12-08 (plan "Manual NC", Verify Vera).
    ManualNc(crate::manual::ManualNc),
}

/// The widest edge band a steep and shallow operation may ask for, as a share of the tool's
/// diameter.
pub const MAX_EDGE_BAND: f64 = 2.0;

/// Default 3D roughing tolerance: 0.004 in (George's pick, 2026-12-05).
pub fn rough_tolerance() -> f64 {
    0.1016
}

/// Default steep/shallow threshold: 30° from flat, in radians (George, 2026-12-06).
pub fn steep_slope() -> f64 {
    std::f64::consts::FRAC_PI_6
}

/// Default 3D finishing tolerance: 0.0004 in (George's pick, 2026-12-05).
pub fn finish_tolerance() -> f64 {
    0.01016
}

/// Where a 3D strategy may put the tool's centre, seen along the tool axis. Decided 2026-12-05
/// (integrator).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(tag = "boundary", rename_all = "snake_case")]
pub enum Boundary3d {
    /// Within the setup's stock outline; for 3D Adaptive the tool's edge reaches it from outside
    /// (its center a radius past it), so all the stock can be cut. What a saved operation without
    /// a boundary reads (it meant the stock when saved), and what a new 3D Adaptive starts with; a
    /// new finish starts with `Part`.
    #[default]
    Stock,
    /// Within the outline of the part seen along the tool axis, grown by the tool's diameter
    /// and the radial stock to leave, so the tool reaches round the outside walls (George, 2026-12-08:
    /// "the default should not be for it to cut the entire stock profile. It should just be the
    /// profile of the part").
    Part,
    /// All the way round the part and the stock (George, 2026-12-09: "id like this to be able to
    /// go all the way around the part if we want to"): within the box round the stock and the
    /// part's outline, grown so the tool's edge passes outside both; every side is cleared down
    /// to the bottom height.
    Around,
    /// Within the silhouette of these design faces.
    Faces { faces: Vec<String> },
    /// Within these closed loops, exact as given (straight lines, no arcs: a screen that draws
    /// curves splits them within the operation's tolerance), in the WCS's XY, or the work plane's
    /// XY under `Positional`, in mm. Outer loops counter-clockwise, holes clockwise; the first
    /// point is not repeated.
    Region { loops: Vec<Vec<[f64; 2]>> },
    /// Within the box, seen along the tool axis, round what is picked, each side moved out by its own
    /// offset (mm; less than 0: in): X-, X+, Y- and Y+ of the frame `Region` is drawn in. Worked out
    /// each time the toolpath is made, so it follows the design.
    Box { around: BoundaryAround, offsets: [f64; 4] },
    /// Within the smallest circle, seen along the tool axis, round what is picked, its radius grown by
    /// `offset` (mm; less than 0: smaller). Worked out each time, as `Box`.
    Circle { around: BoundaryAround, offset: f64 },
    /// Within closed chains of design edges seen along the tool axis, moved out by `offset` (mm; less
    /// than 0: in). A loop in another is an island, which more offset makes smaller: more is cut.
    Chain { edges: Vec<String>, offset: f64 },
    /// Within closed loops of sketch lines, seen and moved as `Chain`'s.
    Sketch { sketch_curves: Vec<SketchCurves>, offset: f64 },
}

/// What a boundary worked out from the design, such as [`Boundary3d::Box`], goes round.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(tag = "what", rename_all = "snake_case")]
pub enum BoundaryAround {
    /// The bodies the operation machines.
    #[default]
    Part,
    /// These design faces.
    Faces { faces: Vec<String> },
    /// These bodies of the design, by name.
    Bodies { bodies: Vec<String> },
}

/// How an Adaptive goes from one pass to the next at the same depth.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BetweenPasses {
    /// Down at depth over the floor already cut, round what is left standing.
    #[default]
    StayDown,
    /// Up, across at a rapid and down again where that takes less time.
    Quicker,
}

impl BetweenPasses {
    pub fn stays_down(&self) -> bool {
        *self == BetweenPasses::StayDown
    }
}

/// How Steep and shallow's passes run over the shallow areas.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShallowPasses {
    /// Straight rows, after the band along the edge where one is asked for.
    #[default]
    Straight,
    /// Each a step in from the one before, starting at the area's steep edge: they follow the curve
    /// of a pocket's floor.
    FollowEdge,
}

impl ShallowPasses {
    /// Whether it is the straight rows a file need not name.
    #[must_use]
    pub fn is_straight(&self) -> bool {
        *self == Self::Straight
    }
}

fn is_flat(slope: &f64) -> bool {
    *slope == 0.0
}

fn upright() -> f64 {
    std::f64::consts::FRAC_PI_2
}

fn is_upright(slope: &f64) -> bool {
    *slope == upright()
}

/// What a drawn boundary ([`Boundary3d::Region`]) holds.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BoundaryBy {
    /// The tool's center stays inside it.
    #[default]
    Center,
    /// The tool cuts where it touches the part inside it; its center may go past the line.
    Contact,
}

impl BoundaryBy {
    pub fn is_center(&self) -> bool {
        *self == BoundaryBy::Center
    }
}

/// Faces a 3D strategy treats their own way, instead of as `faces` and `passes` say (George,
/// 2026-12-06: he keeps the tool off some surfaces and adds helper surfaces, such as caps over
/// holes, for it to ride over). A face is in at most one group. Every part face not in a group
/// is still avoided as `faces` says. `Avoid` and `Ride` groups can only lift the tool; a `Cut`
/// group with less stock than the operation's lets the tool lower onto its own faces only, never
/// onto any other face.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SurfaceGroup {
    /// Design faces (`<body>::<face>`), from the part bodies or, for `Ride`, any body.
    pub faces: Vec<String>,
    pub role: SurfaceRole,
}

/// What a [`SurfaceGroup`] is for (mm, never negative).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "role", rename_all = "snake_case")]
pub enum SurfaceRole {
    /// Machine these faces, leaving this stock on them instead of the operation's.
    Cut { radial_stock_to_leave: f64, axial_stock_to_leave: f64 },
    /// Do not machine these faces: the tool, holder included, stays at least `clearance` off them.
    Avoid { clearance: f64 },
    /// Helper faces, not part of the part: the tool rides on them as if they were solid, `offset`
    /// above them (a cap over a hole keeps the tool from dropping in). Never cut.
    Ride { offset: f64 },
}

fn one() -> u32 {
    1
}

/// A thread's hand.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThreadHand {
    #[default]
    Right,
    Left,
}

/// Which way a thread mill cuts. Climb on an internal thread orbits counter-clockwise (G03)
/// with M03; conventional reverses the orbit and the Z direction, so the groove keeps its hand.
/// Kept apart from the 3D strategies' cut direction, which has a both-ways choice a thread has not.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThreadDirection {
    #[default]
    Climb,
    Conventional,
}

/// Which of a picked face's own lines Flow follows (George, 2026-12-22: "We just need a flow
/// toolpath"): the ones that run longer across the face, or the one or the other way.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FlowLines {
    /// The lines that are longer (measured on the face), so the tool turns round least.
    #[default]
    Longer,
    U,
    V,
}

/// The two curves Blend's passes run between: edges of the picked faces, by name.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BlendCurves {
    pub start: Vec<String>,
    pub end: Vec<String>,
}

/// Which of Blend's two picked curves is cut first. The names are from when Blend stepped in from
/// the faces' outline too (until 2026-12-25); without picked curves this is not looked at.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BlendOrder {
    /// From the start curve to the end curve.
    #[default]
    OutsideIn,
    /// From the end curve to the start curve.
    InsideOut,
}

/// Where a thread mill's cutting feed is measured. The tool orbits a circle smaller than the
/// thread it cuts inside a hole (larger round a boss), so its center and its cutting edge move at
/// different speeds.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThreadFeed {
    /// The edge moves at the cutting feed: inside a hole the program's feed, the center's, is
    /// slower.
    #[default]
    CuttingEdge,
    /// The program's feed is the cutting feed as given: inside a hole the edge moves faster.
    ToolCenter,
}

impl ThreadFeed {
    /// Whether it is the default, which files leave out.
    #[must_use]
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

/// Which way a pass cuts. Decided 2026-12-05 (integrator, with the 3D settings); the bore reads
/// Climb or Conventional, the 3D finishing passes all three.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CutDirection {
    #[default]
    Climb,
    Conventional,
    /// Both ways, the tool staying down between passes where it can.
    Both,
}

/// The curves a trace follows, or a boundary is drawn by, in one sketch of the design.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SketchCurves {
    /// The sketch, by its feature id.
    pub sketch: u64,
    /// The ids in it of the curves and of whole texts (a text by the id of its link, so it is
    /// followed when its words change). Empty: every line drawn in the sketch but construction.
    #[serde(default)]
    pub curves: Vec<String>,
}

/// A trace's chamfer: the chamfer's width on the curve and how far the tool's tip goes below
/// the chamfer (mm), as `Strategy::Chamfer2d`.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct TraceChamfer {
    pub width: f64,
    pub tip_offset: f64,
}

fn yes() -> bool {
    true
}

fn one_pass() -> u32 {
    1
}

/// Text engraved on a flat face. A control with its own engraving cycle (Haas G47) cuts it in its
/// own font; any other control gets the same text as plain moves in SolidCraft's single-line
/// font. Lengths are in the setup's WCS (or the work plane for 3+2).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Engrave {
    pub content: EngraveContent,
    /// Lower left of the first letter, on the text's baseline, in the plane's X and Y.
    pub start: [f64; 2],
    /// Z of the face the text is cut into.
    pub top: f64,
    /// The design face picked, when there is one, so the face's Z can be read again.
    pub face: Option<String>,
    /// Capital letter height.
    pub height: f64,
    /// How deep the letters are cut below `top` (positive).
    pub depth: f64,
    /// Turn of the baseline from the plane's +X, counter-clockwise seen from +Z, radians.
    pub angle: f64,
    /// Height of the retract plane RELATIVE to `top` (a distance above the face, positive), as
    /// in `Passes`; the toolpath's `TextEngrave::retract` is the absolute Z it gives. The tool
    /// lifts there between strokes.
    pub clearance: f64,
    /// Ask the control for a tight corner tolerance while engraving (Haas: G187 E), so small
    /// letters keep their corners.
    pub sharp_corners: bool,
}

/// What an engraving cuts, as Haas documents its G47 text engraving cycle (Haas mill programming
/// manual, G-codes, "G47 Text Engraving (Group 00)"): P0 engraves the comment's text as written,
/// P1 a serial number that counts up by one each part, its digit count set by one `#` per digit
/// and the next number kept in macro variable #599. Other modes (for example a date) join here
/// once a Haas manual page for them is cited.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "content", rename_all = "snake_case")]
pub enum EngraveContent {
    /// The text as typed (Haas G47 P0).
    Text { text: String },
    /// A serial number the control counts up by one each part, with this many digits (Haas G47
    /// P1; the next number is kept on the control). Only a control with an engraving cycle can
    /// cut it.
    SerialNumber { digits: u8 },
}

/// Simultaneous 5-axis strategies (Stage 5).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "strategy", rename_all = "snake_case")]
pub enum MultiAxisStrategy {
    Swarf {
        faces: Vec<String>,
        passes: Passes,
    },
    MultiAxisContour {
        edges: Vec<String>,
    },
    Flow {
        faces: Vec<String>,
        stepover: f64,
    },
    /// Imported moves whose tool axis changes along the path. The rotary solution (which B and C
    /// reach each axis) is always worked out by our kinematics, never taken from the source.
    Locked(LockedToolpath),
}

/// An imported toolpath (plan "Imported jobs and locked toolpaths (2026-12-07)"). The moves were
/// made by another program and reach a real machine, so nothing here is trusted:
///
/// - The moves are never regenerated. Generate returns the stored moves with findings.
/// - The moves are the tool **tip** (bottom centre), millimetres, in the operation's frame, like
///   every toolpath. An importer converts a source that gives the ball's centre, and units, once.
/// - The operation carries the warning [`crate::FindingKind::LockedNotChecked`] until the part
///   check (gouge, fixtures, conservative stock) has passed for exactly the key in `checked`. It
///   posts with the warning (George, 2026-12-08: the programmer takes the responsibility).
/// - The moves live outside the design's main JSON, as a stored item named by `moves`, checked
///   against `moves_hash`, `move_count` and `bounds` when read; any mismatch refuses the load.
/// - Every edit (`Operation::edits`) that changes the moves makes a new item and a new hash, so
///   it is unchecked again; nothing touches another operation's item.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LockedToolpath {
    /// Key of the stored move list in the design's CAM store.
    pub moves: String,
    /// SHA-256 (lower-case hex) of the stored item's uncompressed bytes.
    pub moves_hash: String,
    /// How many moves the item holds; at most `doc::manufacture::MAX_LOCKED_MOVES`.
    pub move_count: u32,
    /// Lowest and highest corner of every move's `to` (mm, the operation's frame).
    pub bounds: [Vec3; 2],
    /// The imported model the moves were made against: the import feature and its stored file's
    /// hash. `None` when the source gave no model (then the part check can't pass).
    #[serde(default)]
    pub model: Option<LockedModel>,
    /// The side the control offsets to under `Compensation::Control`, `Wear` or `InverseWear`
    /// (the moves are then a nominal path). Must be `Outside` or `Inside` for those, `None` for
    /// `Computer`.
    #[serde(default)]
    pub comp_side: Option<Side>,
    /// Spindle turns counter-clockwise (M04), as the source stated (left-hand tools).
    #[serde(default)]
    pub spindle_ccw: bool,
    /// The key the part check last passed under; `None` = never checked. Cleared by any change
    /// to what the key holds ([`LockedCheckKey`]). It only drives the "not checked" display:
    /// a saved file can carry a forged key, so Post runs the part check on every locked operation
    /// every time and never skips it for this. Only the engine writes it, after a pass in the same
    /// session; an importer never writes one and refuses or clears any it meets.
    #[serde(default)]
    pub checked: Option<LockedCheckKey>,
    /// Free text from the exporter, shown in the tree and on the setup sheet ("SurfCAM 2014
    /// Z Rough, OP50"). Never parsed and never decides anything.
    #[serde(default)]
    pub source: String,
    /// Why it came in as moves only and not as a toolpath that can be edited, in shop words: the
    /// exporter's reason, or what this program found when it tried. Shown as a note on the
    /// toolpath, never parsed. Empty when nobody said.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub why: String,
}

/// The imported model a locked toolpath belongs to.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LockedModel {
    /// The import feature's id.
    pub import: String,
    /// SHA-256 (lower-case hex) of the import's stored file when the job was imported.
    pub hash: String,
}

/// What a locked toolpath's part check passed under. Each field is a SHA-256 (lower-case hex) of
/// that thing's saved JSON (or bytes), worked out by the engine the same way at check and at Post.
/// Any field differing from the current value means not checked.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LockedCheckKey {
    /// The moves item (equals `LockedToolpath::moves_hash`).
    pub moves: String,
    /// The model's stored file.
    pub model: String,
    /// The tool as used: geometry, holder and stick-out (the stick-out the setup sheet prints).
    pub tool: String,
    /// The setup's WCS and work offset.
    pub wcs: String,
    /// The setup's stock (and saw cuts).
    pub stock: String,
    /// The setup's fixtures as placed.
    pub fixtures: String,
}

/// Depths, stock to leave and linking shared by most strategies (mm).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Passes {
    pub top: f64,
    pub bottom: f64,
    pub stepdown: f64,
    pub stepover: f64,
    pub radial_stock_to_leave: f64,
    pub axial_stock_to_leave: f64,
    pub clearance_height: f64,
    pub retract_height: f64,
    /// Ramp angle, radians; None plunges.
    pub ramp_angle: Option<f64>,
    pub lead_radius: f64,
    /// Diameter of the hole a helical entry cuts (mm): the tool centre's helix diameter plus the
    /// tool diameter, so it must be finite and above the tool diameter. Read only by strategies
    /// that enter on a helix, and only when `ramp_angle` is `Some`. `None` lets the strategy
    /// choose, and it refuses with a reason rather than plunge when nothing fits. Decided
    /// 2026-12-05 (integrator, with Verify Vera).
    #[serde(default)]
    pub helix_diameter: Option<f64>,
    /// Feed height (mm above `top`): the tool rapids down to it, then goes on down at the plunge
    /// feed (plunge, ramp or helix). The rapid stops at the higher of this height and the highest
    /// material under the move plus clearance, read from the stock top or the in-process stock.
    /// `None` is 5.08 mm (0.2 in, what CAM programmers expect when nothing is set). Must be
    /// finite and not negative. Decided 2026-12-06 (integrator, Toolpath Theo).
    #[serde(default)]
    pub feed_height: Option<f64>,
    /// Where each height comes from, when the person chose a reference (George, 2026-12-06:
    /// "selected surface, model top, model bottom, stock top, stock bottom", each with an offset).
    /// `None` (older files, or heights only typed): the absolute values above are the heights.
    /// With refs, the absolute values stay the ones every strategy reads; the engine re-resolves
    /// them from the refs before generating and before the part check, so a changed model or
    /// stock moves them. A ref that can't be resolved (a face gone) is a finding, and the last
    /// absolute values are kept. Decided 2026-12-07 (integrator).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height_refs: Option<Box<HeightRefs>>,
    /// Arc on and arc off at each start and end of a cut along a wall (contour, chamfer, trace,
    /// the wall ring of pocket and adaptive). `Some` wins over `lead_radius`; `None` (older
    /// files) keeps what `lead_radius` alone did. New operations start with
    /// [`Leads::for_tool`]. George, 2026-12-07: "usually not something that you have to touch".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub leads: Option<Leads>,
    /// How far a closed 2D contour pass runs on past where it started before it comes off, so that no
    /// mark is left there: once round at most. 0 (older files) comes off right where it started.
    #[serde(default, skip_serializing_if = "crate::probe::is_zero")]
    pub overlap: f64,
}

/// What a new 2D contour runs past its start (mm, .050 in).
pub const CONTOUR_OVERLAP: f64 = 1.27;

/// How far past the end of a through hole a new drilling goes when nobody typed it (mm, .050 in).
pub const DRILL_BREAK_THROUGH: f64 = 1.27;
/// The point of a drill that gives none, degrees.
pub const DRILL_USUAL_POINT: f64 = 118.0;

/// How a cut along a wall is joined on and off: a straight run, then an arc that turns onto the
/// wall (and the same mirrored at the end when `lead_out`). Lengths in mm, `sweep` in radians.
/// A strategy that finds no room shrinks the arc, then drops it, and says so in a finding; it
/// never drops the straight run under cutter compensation (the control turns comp on there).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Leads {
    /// Radius of the tool centre's arc onto the wall; 0 is no arc (the straight still applies).
    pub radius: f64,
    /// How far the arc turns, radians, above 0 and at most a half turn.
    pub sweep: f64,
    /// Straight run before the arc (and after the arc off), 0 for none.
    pub straight: f64,
    /// Arc off the wall at the end as well as on at the start.
    pub lead_out: bool,
}

impl Leads {
    /// The shop default for a tool of this diameter: arc radius a quarter of the diameter, a
    /// quarter turn, a straight run a tenth of the diameter, arc off on. The form and the engine
    /// both start new operations from this, so they never disagree. A diameter that isn't finite
    /// or above 0 gives zero lengths (no arc, no straight).
    pub fn for_tool(diameter: f64) -> Self {
        let d = if diameter.is_finite() && diameter > 0.0 { diameter } else { 0.0 };
        Self { radius: 0.25 * d, sweep: std::f64::consts::FRAC_PI_2, straight: 0.1 * d, lead_out: true }
    }
}

/// The ends of a facing pass, in mm: how far it runs past the stock and the upright arcs it comes
/// down and goes up on, out in the air past that.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct FaceEnds {
    /// How far the tool's centre runs past the stock (or the picked face) at both ends. Half the
    /// tool's diameter is the edge of the cutter just leaving it.
    pub extension: f64,
    /// Radius of the arc down onto each depth and up off it; 0 goes straight down and up.
    pub arc_radius: f64,
}

/// Which way a face's passes run, in the operation's frame.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FaceDirection {
    #[default]
    AlongX,
    AlongY,
    /// The quicker of the two.
    Automatic,
}

impl FaceDirection {
    fn is_along_x(&self) -> bool {
        *self == FaceDirection::AlongX
    }
}

/// How far past the stock a facing cutter's edge runs, as a share of the tool's diameter.
pub const FACE_RUN_OUT_OF_DIAMETER: f64 = 0.1;

/// The least a facing cutter's edge runs past the stock (mm, .040 in): saw-cut stock is often off
/// by more than a tenth of a small cutter, which feeds down right there (Verify Vera).
pub const FACE_LEAST_RUN_OUT: f64 = 1.016;

/// The stock a new roughing operation leaves on walls and floors, as a share of its tool's
/// diameter: what the shop's Fusion jobs leave (.020 in with a .500 cutter, .010 with a .250,
/// .008 with a .200).
pub const ROUGH_LEAVES_OF_DIAMETER: f64 = 0.04;
/// The most a new roughing operation leaves by itself (mm, .020 in), however big its tool.
pub const ROUGH_LEAVES_MOST: f64 = 0.508;
/// The least (mm, .005 in): more than roughing's tolerance, .004 in.
pub const ROUGH_LEAVES_LEAST: f64 = 0.127;

/// What a new roughing operation leaves on walls and floors for the finishing one, for a tool of
/// this diameter, in mm (George, 2026-12-23: "rgh stratigies should already have stock to leave").
/// The nearest half thousandth of an inch, between [`ROUGH_LEAVES_LEAST`] and
/// [`ROUGH_LEAVES_MOST`]. A diameter that isn't finite or above 0 gives the most.
#[must_use]
pub fn rough_leaves(diameter: f64) -> f64 {
    const STEP: f64 = 0.0127;
    if !(diameter.is_finite() && diameter > 0.0) {
        return ROUGH_LEAVES_MOST;
    }
    ((ROUGH_LEAVES_OF_DIAMETER * diameter / STEP).round() * STEP).clamp(ROUGH_LEAVES_LEAST, ROUGH_LEAVES_MOST)
}

/// A facing pass's arc radius as a share of the tool's diameter when nobody chose.
pub const FACE_ARC_OF_DIAMETER: f64 = 0.1;

impl FaceEnds {
    /// A facing pass's ends for a tool of this diameter, all of them set by it (George
    /// 2026-12-23: "that should be set by the diameter of the cutter", "Not manually"): the
    /// cutter runs clear of the stock by [`FACE_RUN_OUT_OF_DIAMETER`] of it, never less than
    /// [`FACE_LEAST_RUN_OUT`], on arcs [`FACE_ARC_OF_DIAMETER`] of it. A diameter that isn't
    /// finite or above 0 counts as 0.
    #[must_use]
    pub fn for_tool(diameter: f64) -> Self {
        let d = if diameter.is_finite() && diameter > 0.0 { diameter } else { 0.0 };
        Self { extension: 0.5 * d + (FACE_RUN_OUT_OF_DIAMETER * d).max(FACE_LEAST_RUN_OUT), arc_radius: FACE_ARC_OF_DIAMETER * d }
    }

    /// The same shares of the diameter with a tool of diameter `new` in place of `old`: kept as
    /// lengths, a bigger cutter would come down with its edge over the stock. The ends
    /// [`Self::for_tool`] gives `old` become the ones it gives `new`, so its least run-out is not
    /// scaled. Unchanged unless both diameters are finite and above 0.
    #[must_use]
    pub fn for_another_tool(self, old: f64, new: f64) -> Self {
        let sized = |d: f64| d.is_finite() && d > 0.0;
        if !(sized(old) && sized(new)) || old.total_cmp(&new).is_eq() {
            return self;
        }
        let own = Self::for_tool(old);
        if (self.extension - own.extension).abs() < 1e-6 && (self.arc_radius - own.arc_radius).abs() < 1e-6 {
            return Self::for_tool(new);
        }
        Self { extension: self.extension / old * new, arc_radius: self.arc_radius / old * new }
    }
}

impl OperationKind {
    /// What is saved as lengths worked out from the tool follows a tool of diameter `new` in
    /// place of `old`: a facing's [`FaceEnds::for_another_tool`].
    pub fn tool_diameter_changed(&mut self, old: f64, new: f64) {
        let (Self::ThreeAxis(strategy) | Self::Positional { strategy, .. }) = self else { return };
        if let Strategy::Face { ends: Some(ends), .. } = strategy {
            *ends = ends.for_another_tool(old, new);
        }
    }
}

/// The four heights of [`Passes`] as references plus offsets. Every level and offset is measured
/// along the tool axis in the operation's own work plane: on a 3+2 operation, the tilted plane's
/// Z (as `cam.geometry.measure` answers it for that `work_plane`), not the WCS Z.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HeightRefs {
    pub top: HeightRef,
    pub bottom: HeightRef,
    pub clearance: HeightRef,
    pub retract: HeightRef,
}

/// One height: a level to measure from and a signed offset from it (mm, up the tool axis).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HeightRef {
    pub from: HeightFrom,
    pub offset: f64,
    /// The height as the form filled it in: nobody typed it. A bore's bottom: each hole goes to its
    /// own, and `offset` is the deepest. The top and any other bottom: from the picks, the part and the
    /// stock; the clearance or the retract: over the part, the stock and the fixtures. The form fills
    /// them in again when the operation is opened
    /// (George, 2026-12-23: as much as possible is set by the stock, the tool and the fixture).
    /// The height itself is `from` and `offset`. Older files have none: typed.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub follows: bool,
    /// Of a clearance or a retract whose `from` can't be found any more and that went up with the
    /// top: how far over the top it was when it was last known (mm). `None` otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lost_over_top: Option<f64>,
}

/// What a height is measured from.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum HeightFrom {
    /// The work plane's origin: `offset` is the height itself.
    Absolute,
    /// The operation's own top (after it is resolved). Not for `top` itself: a depth below the
    /// top for `bottom`, a distance above it for `clearance` and `retract`.
    Top,
    /// The highest point of the setup's part bodies.
    ModelTop,
    /// The lowest point of the setup's part bodies.
    ModelBottom,
    StockTop,
    StockBottom,
    /// The highest point of everything that holds the part in the setup: its workholding and its
    /// fixture bodies, those the operation ignores too.
    FixtureTop,
    /// A face picked on the part (`"<body>::<persistent name>"`): its highest point for a flat
    /// face, as `cam.geometry.measure` gives `z_max`.
    Face {
        face: String,
    },
    /// A flat face picked on a library fixture of the setup, named as `ZeroPick::Fixture` names
    /// one: the fixture by its `FixtureUse::use_id`, the body in its model and the face's
    /// persistent name. A moving jaw's is where the jaw stands.
    FixtureFace {
        fixture: String,
        body: String,
        face: String,
    },
}

/// The levels a [`HeightRefs`] is resolved against, measured in the operation's work plane.
/// `None`: not known (a stock with no top, a face not found).
pub struct HeightLevels<'a> {
    pub model_top: Option<f64>,
    pub model_bottom: Option<f64>,
    pub stock_top: Option<f64>,
    pub stock_bottom: Option<f64>,
    /// The level of [`HeightFrom::FixtureTop`] or of a [`HeightFrom::FixtureFace`].
    pub fixture: &'a dyn Fn(&HeightFrom) -> Option<f64>,
    /// A picked face's level, by its reference.
    pub face: &'a dyn Fn(&str) -> Option<f64>,
}

/// The four heights a [`HeightRefs`] gives, mm: top, bottom, clearance, retract.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ResolvedHeights {
    pub top: f64,
    pub bottom: f64,
    pub clearance: f64,
    pub retract: f64,
}

/// Which height could not be resolved, and why.
#[derive(Clone, Debug, PartialEq)]
pub struct UnresolvedHeight {
    /// `top`, `bottom`, `clearance` or `retract`.
    pub height: &'static str,
    pub from: HeightFrom,
}

impl HeightRefs {
    /// The four heights against `levels`: the top first, since the others may be measured from
    /// it. One that can't be resolved keeps its number in `last` and is named beside them; the
    /// others go on.
    pub fn resolve(&self, levels: &HeightLevels<'_>, last: ResolvedHeights) -> (ResolvedHeights, Vec<UnresolvedHeight>) {
        let mut lost = Vec::new();
        let mut level = |name: &'static str, r: &HeightRef, top: Option<f64>, last: f64| -> f64 {
            let base = match &r.from {
                HeightFrom::Absolute => Some(0.0),
                HeightFrom::Top => top,
                HeightFrom::ModelTop => levels.model_top,
                HeightFrom::ModelBottom => levels.model_bottom,
                HeightFrom::StockTop => levels.stock_top,
                HeightFrom::StockBottom => levels.stock_bottom,
                from @ (HeightFrom::FixtureTop | HeightFrom::FixtureFace { .. }) => (levels.fixture)(from),
                HeightFrom::Face { face } => (levels.face)(face),
            };
            match base {
                Some(z) if z.is_finite() && r.offset.is_finite() => z + r.offset,
                _ => {
                    lost.push(UnresolvedHeight { height: name, from: r.from.clone() });
                    last
                }
            }
        };
        let top = level("top", &self.top, None, last.top);
        let heights = ResolvedHeights {
            top,
            bottom: level("bottom", &self.bottom, Some(top), last.bottom),
            clearance: level("clearance", &self.clearance, Some(top), last.clearance),
            retract: level("retract", &self.retract, Some(top), last.retract),
        };
        (heights, lost)
    }
}

/// Holding tabs on a 2D contour: short stretches of each closed loop where the passes below
/// `height` above the operation's bottom step up and over, so the part stays joined to the stock.
/// Open chains get no tabs (a strategy names that with a note).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Tabs {
    #[serde(default)]
    pub placement: TabPlacement,
    /// The tab's width along the path (mm), measured at the tool's edge: the uncut tab is
    /// exactly this wide. Above 0.
    pub width: f64,
    /// How tall the tab stands above the operation's bottom (mm). Above 0.
    pub height: f64,
    /// Ramp up and over each tab at 45° (at feed, up and back down) instead of a straight lift
    /// and drop; a straight drop needs a centre-cutting tool.
    #[serde(default = "yes")]
    pub ramp: bool,
}

/// Where the tabs go on each closed loop.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TabPlacement {
    /// `count` tabs spaced evenly along each closed loop (1 to `MAX_TABS`).
    Even { count: u32 },
    /// One tab at the point of each loop nearest each picked point (design coordinates, mm: a
    /// picked spot stays on the part when the WCS or a 3+2 plane moves; the caller maps them
    /// into the operation's frame).
    At { points: Vec<[f64; 3]> },
}

impl Default for TabPlacement {
    fn default() -> Self {
        TabPlacement::Even { count: 4 }
    }
}

/// Most tabs on one loop.
pub const MAX_TABS: u32 = 100;

impl Tabs {
    /// The tabs a contour starts with, for a part `plate` thick and an outline `outline` long (mm):
    /// 10% of the plate tall and one about every 6 in, .250 in wide, ramped over. Never over .125 in
    /// tall (they are cleaned off by hand), and never fewer or smaller than 4 of .250 x .040 in
    /// (George, 2026-12-06), which is also what a length that is no number gives.
    pub fn starting(plate: f64, outline: f64) -> Tabs {
        const IN: f64 = 25.4;
        let height = if plate.is_finite() { (plate * 0.1).clamp(0.04 * IN, 0.125 * IN) } else { 0.04 * IN };
        let along = if outline.is_finite() { (outline / (6.0 * IN)).round().clamp(4.0, f64::from(MAX_TABS)) } else { 4.0 };
        Tabs { placement: TabPlacement::Even { count: along as u32 }, width: 0.25 * IN, height, ramp: true }
    }
}

/// How 2D adaptive handles spots where the engagement would exceed its limit. `SlowFeed` (the
/// default) keeps the fast path and lowers the feed over those spans; `EvenBite` reshapes the path
/// so the limit holds, at a longer cycle time (and still slows any span left over the limit).
/// Either way each spot is named as a finding.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HeavyBite {
    #[default]
    SlowFeed,
    EvenBite,
}

/// Cutter radius compensation, as CAM programmers name the choices. `Computer`: the path is
/// already offset and no G41/G42 is posted. `Control`: the path is the part edge and the control
/// offsets it by the full radius from its D register. `Wear`: the path is offset and G41/G42 is
/// posted so the operator can adjust a small wear value. `InverseWear`: as `Wear` with the
/// opposite side code. Decided 2026-12-05 (integrator).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Compensation {
    #[default]
    Computer,
    Control,
    Wear,
    InverseWear,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Side {
    Outside,
    Inside,
    On,
}

/// The side one loop of a [`Strategy::Contour2d`] is cut on.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoopSide {
    /// One of the operation's `edges`, on that loop.
    pub edge: String,
    pub side: Side,
}

/// The built-in cusp for a stepped 2D chamfer or edge radius: 0.001 in (George, 2026-12-21;
/// the shop sets its own in shop defaults).
pub const DEFAULT_CHAMFER_CUSP: f64 = 0.0254;

/// The whole chamfer a [`Strategy::Chamfer2d`] cuts on one picked edge, measured from the sharp
/// edge (mm): with `past_model` the operation's `width` past the model's own `modelled` chamfer
/// (0 on a sharp edge), else `width` alone, as files saved before 2026-12-22 meant it. The one
/// rule the strategy, the part check and the sheet read.
#[must_use]
pub fn chamfer_whole_width(width: f64, modelled: f64, past_model: bool) -> f64 {
    if past_model { width + modelled.max(0.0) } else { width }
}

fn default_chamfer_cusp() -> f64 {
    DEFAULT_CHAMFER_CUSP
}

/// The shape a [`Strategy::Chamfer2d`] cuts on its edges.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EdgeProfile {
    /// A 45° chamfer, `width` along each leg.
    #[default]
    Chamfer,
    /// A round of radius `width`, tangent to the top face and the wall.
    Radius,
}

impl EdgeProfile {
    pub fn is_chamfer(&self) -> bool {
        *self == EdgeProfile::Chamfer
    }
}

/// A drilling cycle's R plane above each hole's top when the operation names none, mm.
pub const DEFAULT_DRILL_FEED_HEIGHT: f64 = 2.5;

impl Strategy {
    /// A 2D contour's cut of only `picks`, all on `on`; `None` for any other strategy. On the line
    /// there is one pass with no stock to leave, nothing to step toward and no wall; it repeats as the others do.
    #[must_use]
    pub fn contour_on(&self, on: Side, picks: Vec<String>) -> Option<Strategy> {
        let mut one = self.clone();
        let Strategy::Contour2d { edges, passes, side, stepovers, finish_passes, sides, .. } = &mut one else { return None };
        *edges = picks;
        *side = on;
        sides.clear();
        if on == Side::On {
            passes.radial_stock_to_leave = 0.0;
            *stepovers = 1;
            *finish_passes = 0;
        }
        Some(one)
    }

    /// For a strategy that cuts walls to size with the tool's side: what it leaves on them (mm,
    /// the finished wall 0) and the geometry it was picked by. `None` for every other (a drill, a
    /// chamfer, a face): a size probed later isn't theirs. Read by Probe Geometry, which measures
    /// what the last such cut left and corrects its tool.
    pub fn wall_cut(&self) -> Option<(f64, &[String])> {
        let (passes, picked) = match self {
            Strategy::Contour2d { passes, edges, .. } | Strategy::Slot { passes, edges, .. } => (passes, edges),
            Strategy::Pocket2d { passes, faces, .. } | Strategy::Adaptive2d { passes, faces, .. } => (passes, faces),
            Strategy::Bore { passes, holes, .. } => (passes, holes),
            _ => return None,
        };
        Some((passes.radial_stock_to_leave, picked))
    }
}

/// How big a chamfer a [`Strategy::Drill`] makes on each hole's top edge.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "by", rename_all = "snake_case")]
pub enum HoleChamfer {
    /// The chamfer's width across the top face, measured out from the hole's edge (mm; a
    /// 0.5 mm chamfer on a 6 mm hole is 7 mm across at the top).
    Width { width: f64 },
    /// The chamfer's diameter where it meets the top face (mm).
    TopDiameter { diameter: f64 },
}

/// Where a drill starts, as a person set it: the level its feed height is measured up from. A hole
/// whose own top is higher starts from that.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DrillTop {
    /// The level in the operation's work plane (mm).
    pub z: f64,
    /// What it is measured from; `None`: a plain height.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<Box<HeightRef>>,
}

/// Canned drilling cycles; the post maps each to the control's own code (G81, G83, G84, ...).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "cycle", rename_all = "snake_case")]
pub enum DrillCycle {
    Drill { dwell_s: f64 },
    Peck { peck: f64 },
    ChipBreak { peck: f64 },
    Tap { rigid: bool },
    Bore { dwell_s: f64 },
}
