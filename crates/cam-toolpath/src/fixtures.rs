//! Keeping 2.5D toolpaths out of the setup's fixtures (cam-plan "Plan - Fixture keep-out for 2.5D
//! toolpaths (2026-12-06)").
//!
//! The engine hands a strategy the vise jaws, clamps, plates, parallels and the design's own
//! fixture bodies through [`Fixtures`]: a superset of each fixture's material in a band of
//! heights, named by fixture. The tool is a column of bands over its tip (the flutes, then the
//! shank, then each holder segment), each with its own radius; at depth `z` its centre must stay
//! out of
//!
//! `K(z) = ⋃ᵢ section(z + aᵢ, R + bᵢ) ⊕ (ρᵢ + radial)`
//!
//! where `R` is the retract height, and the band at the tip starts `axial` below it, so a fixture
//! just under a floor is kept off too. `radial` and `axial` are the operation's fixture avoid
//! distances ([`Fixtures::avoid`]: the operation's, else the setup's, else the shop's .100"). The band reaches up to `R`, not only to `z`: a point outside
//! `K(z)` is clear for the cutting at `z` and for every height the tool passes coming down to it
//! from the retract height (Verify Vera: every descent checked down the whole column). The
//! retract and clearance heights are raised above the tallest fixture plus the clearance
//! ([`KeepOut::lift`]), so every link and rapid at those heights passes over all of them.
//!
//! Area clearing (the pocket, the 2D adaptive, rest or not, and the face) and holes (drilling
//! and thread milling: a hole whose tool centres meet `K` at any depth is skipped whole, never
//! cut partway) keep out. Path following comes in the next step of the plan; until then those
//! strategies cut as before and name each fixture as [`FindingKind::FixtureUnchecked`], so Post
//! holds the program for its own check.

use std::collections::BTreeSet;

use cad_values::Region2;
use solidcraft_cam_model::{Finding, FindingKind, FixtureAvoid, Passes, Tool};
use solidcraft_kernel_api::BoolOp;
use solidcraft_kernel_api::regions::Regions;

use solidcraft_math::prelude::*;

use crate::ToolpathError;
use crate::offset::{BOOLEAN_TOLERANCE, offset_regions};

/// How far the tool is kept from a fixture's material when nothing sets it (mm): the shop's
/// default, .100" both ways ([`FixtureAvoid::DEFAULT`]; George, 2026-12-16: "Let's default to
/// .1in"). It was a fixed 1.0 mm before the setting.
pub const FIXTURE_CLEARANCE: f64 = FixtureAvoid::DEFAULT.radial;

/// How much wider than the true fixture material a section may be read (mm).
pub const FIXTURE_SECTION_TOL: f64 = 0.05;

/// The setup's fixtures in the operation's frame (the WCS, or the work plane for 3+2).
pub trait Fixtures {
    /// The fixture material anywhere in the band of heights `low..=high`, seen along the frame's
    /// Z: regions in the frame's XY plane, each with the fixture it came from, holding every
    /// point of that fixture's material in the band, widened by `tol` (a superset).
    ///
    /// # Errors
    /// A fixture that cannot be read, in words.
    fn section(&self, low: f64, high: f64, tol: f64) -> Result<Vec<(String, Region2)>, String>;
    /// A height at or above the highest fixture point, if there is any fixture.
    fn top(&self) -> Option<f64>;
    /// The fixtures the engine could not check (a model missing, changed or not read), each with
    /// the reason. They count as unknown, never as clear.
    fn unchecked(&self) -> Vec<(String, String)>;
    /// Every checked fixture's name.
    fn names(&self) -> Vec<String>;
    /// How far the operation keeps off these fixtures: sideways from each tool band (`radial`)
    /// and under the tool's tip and over the tallest fixture (`axial`). The engine gives
    /// [`FixtureAvoid::of`] the setup's and the operation's; fixtures the operation ignores are
    /// left out of [`Fixtures::section`] and [`Fixtures::names`] altogether.
    fn avoid(&self) -> FixtureAvoid {
        FixtureAvoid::DEFAULT
    }
}

/// The avoid distances of `fixtures`, each finite and at least zero (a bad value reads as the
/// shop's default, never as no clearance).
pub(crate) fn avoid_of(fixtures: &dyn Fixtures) -> FixtureAvoid {
    let a = fixtures.avoid();
    if a.is_valid() { a } else { FixtureAvoid::DEFAULT }
}

/// One band of the tool column: heights `low..high` above the tip, radius `radius`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Band {
    pub low: f64,
    pub high: f64,
    pub radius: f64,
}

/// The tool as bands over its tip, each a cylinder holding that part (a superset of the tool).
#[derive(Clone, Debug, PartialEq)]
pub struct Column {
    pub bands: Vec<Band>,
    /// Whether the tool has a holder; without one only the flutes and shank are kept out.
    pub holder: bool,
}

impl Column {
    /// The flutes (the tool's radius up to the flute length), the shank (its radius up to the
    /// stick-out, the body length) and each holder segment (the larger of its two radii),
    /// stacked as the simulation stacks them. A size that is not a usable length falls back to
    /// the cutting radius, so the column is never thinner than the flutes.
    pub fn of(tool: &Tool) -> Column {
        let ok = |v: f64| v.is_finite() && v > 0.0;
        let r = if ok(tool.diameter) { tool.diameter / 2.0 } else { 0.0 };
        let flute = if ok(tool.flute_length) { tool.flute_length } else { 0.0 };
        let stick = if ok(tool.body_length) && tool.body_length > flute { tool.body_length } else { flute };
        let shank = if ok(tool.shaft_diameter) { (tool.shaft_diameter / 2.0).max(r) } else { r };
        let mut bands = vec![Band { low: 0.0, high: flute, radius: r }];
        if stick > flute {
            bands.push(Band { low: flute, high: stick, radius: shank });
        }
        let mut h = stick;
        if let Some(holder) = &tool.holder {
            for s in &holder.segments {
                if !(ok(s.height) && s.lower_diameter.is_finite() && s.upper_diameter.is_finite()) {
                    continue;
                }
                bands.push(Band { low: h, high: h + s.height, radius: (s.lower_diameter.max(s.upper_diameter) / 2.0).max(shank) });
                h += s.height;
            }
        }
        Column { bands, holder: tool.holder.as_ref().is_some_and(|h| !h.segments.is_empty()) }
    }
}

/// The fixture a red [`FindingKind::FixtureUnchecked`] names when there was none to check an
/// entry from outside the stock against (George's card, 2026-12-09: "Yes, with a red warning").
pub const NO_WORKHOLDING: &str = "workholding";

/// The keep-out of one operation: its fixtures, its tool column and its retract height.
pub struct KeepOut<'a> {
    fixtures: &'a dyn Fixtures,
    column: Column,
    retract: f64,
    /// How far past each band's radius the keep-out reaches: the radial avoid distance, or the
    /// radial stock where that is more ([`KeepOut::with_stock`]).
    margin: f64,
    /// How far under the tool's tip the keep-out reads: the axial avoid distance.
    axial: f64,
    /// Fixtures already named in a [`FindingKind::FixtureBlocked`] finding (one per fixture).
    named: BTreeSet<String>,
}

impl<'a> KeepOut<'a> {
    /// The keep-out of `tool` among `fixtures`, for `passes` as [`KeepOut::lift`] raises them.
    pub fn new(fixtures: &'a dyn Fixtures, tool: &Tool, passes: &Passes) -> KeepOut<'a> {
        let lifted = Self::lift(fixtures, passes);
        let avoid = avoid_of(fixtures);
        KeepOut {
            fixtures,
            column: Column::of(tool),
            retract: lifted.retract_height,
            margin: avoid.radial,
            axial: avoid.axial,
            named: BTreeSet::new(),
        }
    }

    /// The keep-out of `tool` among `fixtures` for a hole cycle whose links run at `clearance`:
    /// the bands reach up to `clearance` raised above the tallest fixture plus the axial avoid
    /// distance ([`KeepOut::clearance_over`]), so a point outside `K(z)` is clear all the way
    /// down from the links to `z`.
    pub fn for_holes(fixtures: &'a dyn Fixtures, tool: &Tool, clearance: f64) -> KeepOut<'a> {
        let retract = Self::clearance_over(fixtures, clearance);
        let avoid = avoid_of(fixtures);
        KeepOut { fixtures, column: Column::of(tool), retract, margin: avoid.radial, axial: avoid.axial, named: BTreeSet::new() }
    }

    /// `clearance` raised, where needed, above the tallest fixture plus the axial avoid distance.
    pub fn clearance_over(fixtures: &dyn Fixtures, clearance: f64) -> f64 {
        match fixtures.top().filter(|t| t.is_finite()) {
            Some(top) => clearance.max(top + avoid_of(fixtures).axial),
            None => clearance,
        }
    }

    /// The first fixture whose `K(z)` meets the tool centres `area` (on the way down to `z` or
    /// at it), `None` when the area is clear of them all.
    ///
    /// # Errors
    /// As [`KeepOut::at`].
    pub fn blocking<K: Regions>(&self, kernel: &K, area: &[Region2], z: f64) -> Result<Option<String>, ToolpathError> {
        for (name, k) in self.at(kernel, z)? {
            let taken = kernel.region_boolean(area, &k, BoolOp::Intersect, BOOLEAN_TOLERANCE).map_err(ToolpathError::kernel)?;
            if !taken.is_empty() {
                return Ok(Some(name));
            }
        }
        Ok(None)
    }

    /// The keep-out for a path that runs on the tool centres' region closed by the tool radius
    /// plus `stock` (pocket rings: the floor offset in by `d` = r + stock, out again, then in):
    /// each band's region grown by its radius plus the larger of the radial avoid distance and
    /// `stock`. Then the closing (a disc of radius `d` rolled round the outside of the keep-out)
    /// never fills a narrow notch or rounds a corner back into the fixture grown by its band
    /// radius and the clearance: a region grown by at least `d` is unchanged by opening by `d`
    /// (Bench Ben, #209).
    pub fn with_stock(mut self, stock: f64) -> KeepOut<'a> {
        if stock.is_finite() {
            self.margin = avoid_of(self.fixtures).radial.max(stock);
        }
        self
    }

    /// `passes` with the retract and clearance heights raised, where needed, above the tallest
    /// fixture plus the axial avoid distance: the tool's tip is then above every fixture through
    /// every link and rapid. Raising a move is safe and gives no finding.
    pub fn lift(fixtures: &dyn Fixtures, passes: &Passes) -> Passes {
        let mut p = passes.clone();
        if let Some(top) = fixtures.top().filter(|t| t.is_finite()) {
            let above = top + avoid_of(fixtures).axial;
            p.retract_height = p.retract_height.max(above);
            p.clearance_height = p.clearance_height.max(p.retract_height);
        }
        p
    }

    /// Whether the tool has a holder to keep out of the fixtures.
    pub fn has_holder(&self) -> bool {
        self.column.holder
    }

    /// `K(z)` per fixture: where the tool centre must not be at depth `z` (or on the way down to
    /// it), each fixture's region grown by the radius of every tool band that meets it.
    ///
    /// # Errors
    /// A section the fixtures refuse ([`ToolpathError::Fixtures`]), or a kernel refusal.
    pub fn at<K: Regions>(&self, kernel: &K, z: f64) -> Result<Vec<(String, Vec<Region2>)>, ToolpathError> {
        let mut out: Vec<(String, Vec<Region2>)> = Vec::new();
        for band in &self.column.bands {
            // The band at the tip reads down to the clearance below it too: a fixture top just
            // under a floor is kept the same distance off as one beside the tool (Verify Vera,
            // #209).
            let below = if band.low <= 0.0 { self.axial } else { 0.0 };
            let (low, high) = (z + band.low - below, self.retract.max(z) + band.high);
            if !(low.is_finite() && high.is_finite()) {
                return Err(ToolpathError::Parameter { name: "fixture band", value: low });
            }
            let found = self.fixtures.section(low, high, FIXTURE_SECTION_TOL).map_err(ToolpathError::Fixtures)?;
            for (name, region) in found {
                let grown = offset_regions(kernel, &[region], band.radius + self.margin)?;
                if grown.is_empty() {
                    continue;
                }
                match out.iter_mut().find(|(n, _)| *n == name) {
                    Some((_, k)) => {
                        let both = kernel.region_boolean(k, &grown, BoolOp::Union, BOOLEAN_TOLERANCE).map_err(ToolpathError::kernel)?;
                        *k = both;
                    }
                    None => out.push((name, grown)),
                }
            }
        }
        Ok(out)
    }

    /// `area` (tool centres at depth `z`) less `K(z)`. The first time a fixture takes some of an
    /// area away, one [`FindingKind::FixtureBlocked`] finding names it at a point it took (length
    /// 0: an area, not a path).
    ///
    /// # Errors
    /// As [`KeepOut::at`].
    pub fn cut<K: Regions>(&mut self, kernel: &K, area: Vec<Region2>, z: f64, findings: &mut Vec<Finding>) -> Result<Vec<Region2>, ToolpathError> {
        if area.is_empty() {
            return Ok(area);
        }
        let mut area = area;
        for (name, k) in self.at(kernel, z)? {
            let taken = kernel.region_boolean(&area, &k, BoolOp::Intersect, BOOLEAN_TOLERANCE).map_err(ToolpathError::kernel)?;
            if taken.is_empty() {
                continue;
            }
            if !self.named.contains(&name)
                && let Some(p) = taken.first().and_then(|r| r.outer.segs.first()).map(|s| s.start())
            {
                findings.push(Finding { at: [p.x, p.y, z], kind: FindingKind::FixtureBlocked { fixture: name.clone(), length: 0.0 } });
                self.named.insert(name);
            }
            area = kernel.region_boolean(&area, &k, BoolOp::Cut, BOOLEAN_TOLERANCE).map_err(ToolpathError::kernel)?;
            if area.is_empty() {
                break;
            }
        }
        Ok(area)
    }

    /// Whether any fixture reaches the tool centres `area` at any of `levels`.
    ///
    /// # Errors
    /// As [`KeepOut::at`].
    pub fn reaches<K: Regions>(&self, kernel: &K, area: &[Region2], levels: &[f64]) -> Result<bool, ToolpathError> {
        if area.is_empty() {
            return Ok(false);
        }
        for &z in levels {
            for (_, k) in self.at(kernel, z)? {
                let taken = kernel.region_boolean(area, &k, BoolOp::Intersect, BOOLEAN_TOLERANCE).map_err(ToolpathError::kernel)?;
                if !taken.is_empty() {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }
}

/// The findings every operation of a setup with `fixtures` carries: one
/// [`FindingKind::FixtureUnchecked`] per fixture the engine could not check (unknown, never
/// clear), at `at`.
pub fn unchecked_findings(fixtures: &dyn Fixtures, at: [f64; 3]) -> Vec<Finding> {
    fixtures.unchecked().into_iter().map(|(fixture, reason)| Finding { at, kind: FindingKind::FixtureUnchecked { fixture, reason } }).collect()
}

/// For a strategy that does not keep out of fixtures yet: one [`FindingKind::FixtureUnchecked`]
/// per checked fixture, so Post holds the program for its own check.
pub fn not_checked_by(fixtures: &dyn Fixtures, strategy: &str, at: [f64; 3]) -> Vec<Finding> {
    fixtures
        .names()
        .into_iter()
        .map(|fixture| Finding {
            at,
            kind: FindingKind::FixtureUnchecked { fixture, reason: format!("the {strategy} toolpath does not keep out of fixtures yet") },
        })
        .collect()
}
