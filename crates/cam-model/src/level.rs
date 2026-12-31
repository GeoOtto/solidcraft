//! How loud a finding is shown. Red and yellow only stand out while there are few of them, so what
//! is normal for a toolpath is kept, but quiet: listed for whoever looks, with no color and no count.

use crate::toolpath::{FindingKind, LOCKED_WHY};

/// How loud a finding is shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    /// Something asked for was not done or not checked, or something is hit.
    Red,
    /// Worth a look before it is cut.
    Yellow,
    /// Normal, or taken care of already: found by whoever looks for it.
    Quiet,
}

/// The least share of the cutting feed a heavy bite is slowed to (the adaptive strategies read it here).
pub const LEAST_FEED: f64 = 0.2;

/// A strategy's sentence that is quiet.
#[derive(Clone, Copy, Debug)]
pub struct QuietNote {
    /// The sentence as the strategy writes it (its lengths as `{}`), with a `*` where it puts in
    /// a count, a name or a reason.
    pub text: &'static str,
    /// Quiet only while the length at this place in the finding is no more than this, mm.
    pub up_to: Option<(usize, f64)>,
}

const fn quiet(text: &'static str) -> QuietNote {
    QuietNote { text, up_to: None }
}

const fn small(text: &'static str, most: f64) -> QuietNote {
    QuietNote { text, up_to: Some((0, most)) }
}

/// Every sentence that is quiet. One that is not here is yellow: a new one, or one saved by another
/// build. Where a number or a pick the person typed was not used, a sentence does not belong here.
pub const QUIET_NOTES: &[QuietNote] = &[
    // How the tool goes in and round.
    quiet("Entry helix made smaller to fit here: it cuts a {} hole, not the {} set"),
    quiet("Entered by helix, not from outside the stock: *"),
    quiet("Cut in growing passes, not blended passes, here: *"),
    quiet("Faced in rings round what stands in the way instead of rows: a fixture or another part body is where the rows would run"),
    quiet("The finish goes round in * depths of {}: the tool has {} of flute"),
    quiet("Flat end mill: the edge is cut in * stair steps"),
    quiet("The picked edges close a whole loop, so it is cut all the way round as a closed contour"),
    quiet("The picked edges close a whole loop, so it is cut all the way round, inside it where the air is"),
    quiet("The tool's center feeds at {} a minute, so its cutting edge feeds at {} a minute"),
    quiet("The tool's cutting edge feeds at {} a minute: the {} a minute asked for is at its center"),
    quiet("Retract raised to {}, over the stock left"),
    quiet("Retract raised to {}, over the raw stock's top"),
    quiet("No lead arc on a roughing pass here: it would meet the part"),
    // Holes near a fixture, with more than half of what is kept off it.
    quiet("The tool passes * with over half of the {} kept off fixtures, and does not touch it"),
    quiet("At * holes the tool passes * with over half of the {} kept off fixtures, without touching it"),
    // Stock a roughing leaves for a later tool. Only roughing writes these.
    quiet("This area is very big, so its walls may keep up to {} more stock than asked, and slots less than {} wider than the tool are left"),
    small("Walls and floors an earlier tool already cut are not gone over again: up to {} may be left beside them", 0.508),
    quiet("Up to {} of stock is left above the lowest level, at height {}: the tool could not clear it"),
    quiet("Up to {} of stock is left at height {}, past what was asked: the tool has no room to get in there"),
    quiet("From height {} down, only stock near the lower part is cut, since the part ends higher on another side. Wider stock stays standing"),
    quiet("* is in the way of all there is to cut from height {} to {}"),
    quiet("* is in the way of all there is to cut at height {}"),
    quiet("* keeps the tool off some of the stock, which is left there from height {} to {}"),
    quiet("* keeps the tool off some of the stock, which is left there at height {}"),
    quiet("No room to come down in this spot, which takes {} across: its stock is left for a smaller tool"),
    quiet("The tool doesn't reach this spot: its stock is left for a smaller tool"),
    quiet("This spot is too narrow for the tool, which needs {}: its stock is left for a smaller tool"),
    quiet("Up to {} of stock is left on the flat floor at height {}"),
    quiet("The tool doesn't fit down to the flat floor at height {}, so the stock over it stays. A smaller tool has to rough it"),
    quiet("The tool doesn't fit down to * flat floors, the widest at height {}, so the stock over them stays. A smaller tool has to rough them"),
    quiet("Find flats is off: up to {} of stock stays on the flat face at height {}, between two levels. Turn Find flats on, or set a level there"),
    quiet("Up to {} of stock is left on a pocket's floor under height {}: another full stepdown has no room there. A fine stepdown cuts it"),
    // How a roughing goes about it.
    quiet("Cuts a lane {} wide past the boundary, to come in from the stock's edge"),
    quiet("The new Adaptive passes don't cut both ways yet: today's passes are used here"),
    quiet("The new Adaptive passes can't cut every level of this toolpath: from height {}, today's passes are used where they can't"),
    quiet("The tool runs full width down a narrow gap here, with the feed slowed to as little as *%"),
    // Holes: a roughing's. A finish that rides over one says to drill it first, and stays yellow.
    quiet("1 hole was passed over ({} wide): with Rest off it is taken as not drilled yet"),
    quiet("* holes were passed over (the widest {}): with Rest off they are taken as not drilled yet"),
    quiet("1 hole not drilled yet was passed over ({} wide)"),
    quiet("* holes not drilled yet were passed over (the widest {})"),
    quiet("Rode over * opening(s) up to {} wide instead of dropping in"),
    // 3D passes and how the part was read.
    quiet("Each picked face gets passes of its own: where faces meet, their passes may not line up"),
    small("Two of the faces picked for Blend don't quite meet here (a gap of {}): the passes follow it as an edge", 0.0254),
    quiet("* face(s) of the part got no facets and were read the slower exact way (*); the rest (* facets) ran fast"),
    quiet("The part could not be turned into facets (*): the slower exact method was used for this toolpath"),
    // Toolpaths brought in from another program.
    quiet("Matches its original imported toolpath within {}, compared on a {} grid"),
    quiet("Differences in air were counted too: *"),
];

/// Whether `text` is `pattern` with something in place of each `*`.
fn fits(pattern: &str, text: &str) -> bool {
    let Some((first, rest)) = pattern.split_once('*') else { return pattern == text };
    let Some(mut left) = text.strip_prefix(first) else { return false };
    let mut rest = rest;
    while let Some((piece, after)) = rest.split_once('*') {
        let Some((_, on)) = left.split_once(piece) else { return false };
        (left, rest) = (on, after);
    }
    left.ends_with(rest)
}

/// Whether the note `text` with `lengths` is one of [`QUIET_NOTES`], its length within the limit.
fn quiet_note(text: &str, lengths: &[f64]) -> bool {
    text.starts_with(LOCKED_WHY)
        || QUIET_NOTES.iter().any(|q| q.up_to.is_none_or(|(at, most)| lengths.get(at).is_some_and(|l| *l <= most + 1e-9)) && fits(q.text, text))
}

/// The widest grid (mm, .020 in) a rebuilt toolpath's comparison is still a comparison on.
const COARSE_GRID: f64 = 0.508;

impl FindingKind {
    /// How loud this finding is shown. The numbers decide, never the words made from them.
    ///
    /// Every kind is listed without a catch-all, so a new kind must choose here.
    #[must_use]
    pub fn level(&self) -> Level {
        match self {
            Self::FixtureUnchecked { .. }
            | Self::HeightUnresolved { .. }
            | Self::EditSkipped { .. }
            // Rebuilt from another program's job: red until compared with the source's toolpath
            // and every gap is seen. Under George's rule (2026-12-08) they still post.
            | Self::ImportGap { .. }
            | Self::ImportNotCompared
            | Self::Pasted { .. }
            | Self::ImportOriginalActive { .. }
            | Self::ImportCutsDeeper { .. }
            | Self::ImportLeavesMore { .. }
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
            | Self::RapidsIntoStock { .. }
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
            | Self::Other => Level::Red,
            Self::ManualPassThrough { .. }
            | Self::NoEntry { .. }
            | Self::Unreached
            | Self::TooNarrow { .. }
            | Self::FixtureBlocked { .. }
            | Self::HolderLimited { .. } => Level::Yellow,
            // The feed comes down with the bite, though never under `LEAST_FEED`: a bite that asks
            // for less than that is heavier than the slowed feed makes up for. With no `mean` or no
            // `load` the feed is not slowed at all.
            Self::EngagementOverLimit { angle, limit, mean: Some(_), load: Some(_), .. } if *limit > 0.0 && limit / angle >= LEAST_FEED => {
                Level::Quiet
            }
            Self::ImportCompareCoarse { cell } => {
                if *cell <= COARSE_GRID { Level::Yellow } else { Level::Red }
            }
            Self::CornerEngagement { angle, limit: Some(limit), .. } if *limit > 0.0 && limit / angle >= LEAST_FEED => Level::Quiet,
            Self::EngagementOverLimit { .. } | Self::CornerEngagement { .. } => Level::Yellow,
            // The person trimmed it, or more stock is counted than there is: never less.
            Self::EditLeftUncut { .. } | Self::RestSkipped { .. } => Level::Quiet,
            Self::Note { text, lengths } if quiet_note(text, lengths) => Level::Quiet,
            Self::Note { .. } => Level::Yellow,
        }
    }
}
