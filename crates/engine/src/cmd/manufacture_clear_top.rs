//! What an operation's clearance and retract must stand over (George, 2026-12-23: as much as
//! possible is set by the stock, the tool and the fixture; plan "Clearance and retract above
//! everything"): the highest point of the part, the stock and the fixtures along its tool, and
//! which of them it is. The clearance goes over all of it, the raw stock and the fixtures the
//! operation ignores too. The retract goes over the part, the fixtures it keeps off, and the stock
//! the operations before it left where that is known (Verify Vera, 2026-12-23).
//!
//! One thing that can't be read never hides the rest: it is named, with why.

use std::sync::atomic::AtomicBool;

use solidcraft_doc::manufacture::model::Setup;
use solidcraft_kernel::Body;

use super::manufacture_ceiling::{part_top, raw_stock_top};
use super::manufacture_fixture_keepout::{FixtureKeepout, Library, SAME_FRAME, fixture_keepout, wcs_to_work_plane};
use super::manufacture_height_levels::{HeightLevelsNow, height_levels};
use super::manufacture_heights::span_of;
use super::manufacture_toolpath::{Frame, fixture_stock_box, stock_left_top, stock_left_with};
use crate::Session;
use crate::schema::manufacture_toolpath::{ClearHeights, Highest, NotRead, StandsHighest, StockRead};

/// Two heights this close (mm) are the same.
const SAME: f64 = 1e-3;

/// A work plane in the setup's WCS: its origin, X and Z.
pub type WorkPlane = ([f64; 3], [f64; 3], [f64; 3]);

/// What stands highest over operation `before` of setup `setup_id` (`None`: one after all of its
/// operations), cut in `work_plane` or the WCS, that ignores the fixtures `ignored`. Reads the
/// fixture library and may simulate the operations before it, so a window asks it on a thread of
/// its own. `picks` are the faces and edges it cuts inside of (`ClearHeights::picked_top`), or with
/// `bored` the walls it bores, that far (mm) outside of them: 0 in a hole, the tool round a boss. It makes no toolpath: while an operation before it has no current one the raw stock
/// stands for what is left (`StockRead::RawForNow`); ask again when
/// [`super::manufacture_toolpath::toolpaths_made`] moves.
///
/// # Errors
/// The setup, the operation or the work plane can't be read, or `stop` was set.
pub fn clear_heights(
    s: &Session,
    setup_id: &str,
    before: Option<&str>,
    work_plane: Option<WorkPlane>,
    ignored: &[String],
    picks: &[String],
    bored: Option<f64>,
    stop: Option<&AtomicBool>,
) -> Result<ClearHeights, String> {
    let stopped = || stop.is_some_and(|f| f.load(std::sync::atomic::Ordering::Relaxed));
    let mfg = &s.doc.manufacture;
    let si = mfg.setups.iter().position(|x| x.id == setup_id).ok_or_else(|| format!("no setup {setup_id:?}"))?;
    // A joined vise is where its point is now, as the toolpath and the part check have it.
    let setup = &*super::manufacture_stock_joint::follow(s, &mfg.setups[si]);
    let oi = match before {
        Some(id) => setup.operations.iter().position(|o| o.id == id).ok_or_else(|| format!("no operation {id:?} in this setup"))?,
        None => setup.operations.len(),
    };
    let wcs = Frame::of_wcs(&setup.wcs)?;
    let frame = match work_plane {
        Some((origin, x, z)) => Frame::new(wcs.point_out(origin), wcs.dir_out(x), wcs.dir_out(z))?,
        None => wcs,
    };
    let to_frame = match work_plane {
        Some((origin, x, z)) => wcs_to_work_plane(origin, x, z).ok_or("the work plane could not be read")?,
        None => SAME_FRAME,
    };
    let st = s.world_state().map_err(|e| e.to_string())?;

    let (part, unread_bodies) = part_top(&st, setup, &frame);
    let mut unread: Vec<NotRead> = unread_bodies.into_iter().map(|(name, why)| NotRead { name, why }).collect();
    let raw = match raw_stock_top(&st, &mfg.setups, setup, &frame) {
        Ok((top, _)) => top,
        Err(why) => {
            unread.push(NotRead { name: "stock".into(), why });
            None
        }
    };

    let design: Vec<(String, Body)> = setup.fixture_bodies.iter().filter_map(|n| st.body(n).map(|b| (n.clone(), b.body.clone()))).collect();
    let files = super::manufacture_fixture_files::stamps_now(s);
    let folder = super::manufacture_fixture_files::folder_of(s, files.as_deref());
    let all = fixture_keepout(setup, &design, Library::read(folder, files.as_deref()), fixture_stock_box(s, setup), &to_frame, &stopped);
    if stopped() {
        return Err("stopped".into());
    }
    unread.extend(all.unchecked.iter().map(|(name, why)| NotRead { name: name.clone(), why: why.clone() }));
    let guessed = all.doubted.iter().map(|(name, why)| NotRead { name: name.clone(), why: why.clone() }).collect();
    for name in setup.fixture_bodies.iter().filter(|n| st.body(n).is_none()) {
        if !unread.iter().any(|u| u.name == *name) {
            unread.push(NotRead { name: name.clone(), why: format!("the body {name:?} is not in the design") });
        }
    }
    let every = highest_fixture(setup, &all);
    let avoid = solidcraft_doc::manufacture::model::FixtureAvoid::of(setup.fixture_avoid, None);
    let (kept, _) = all.ignoring(avoid, ignored);
    let kept_off = highest_fixture(setup, &kept);

    // What the operations before it left matters only where the raw stock is what stands highest.
    let first = oi == 0 && !matches!(setup.stock, solidcraft_doc::manufacture::model::Stock::FromSetup { .. });
    let under = part.into_iter().chain(kept_off.as_ref().map(|f| f.top)).reduce(f64::max);
    let mut stock_top = raw;
    let (left, stock) = match raw {
        None => (None, StockRead::Unread),
        Some(z) if first || under.is_some_and(|u| z <= u + SAME) => (Some(z), if first { StockRead::Raw } else { StockRead::Left }),
        Some(z) => match stock_left_top(s, &st, si, oi, work_plane, stop) {
            // The conservative copy never reads low: over a faced part it shows its own skin, which
            // is no stock to go over. Never higher than the raw stock.
            Ok(Some(top)) => {
                let over_part = top.filter(|(t, skin)| part.is_none_or(|p| t - skin > p + SAME));
                stock_top = over_part.map(|(t, _)| t.min(z)).or(part);
                let standing = top.filter(|(t, skin)| under.is_none_or(|u| t - skin > u + SAME));
                (standing.map(|(t, _)| t.min(z)), StockRead::Left)
            }
            Ok(None) => (Some(z), StockRead::RawForNow),
            Err(_) if stopped() => return Err("stopped".into()),
            Err(why) => {
                unread.push(NotRead { name: "stock".into(), why });
                (Some(z), StockRead::RawForNow)
            }
        },
    };

    let walls = bored.map_or_else(Vec::new, |_| super::manufacture_picked_top::bored_walls(&st, setup, &frame, picks));
    let own_top = walls.iter().map(|w| w.top).reduce(f64::max);
    let loops = if first || bored.is_some() { Vec::new() } else { super::manufacture_picked_top::loops(&st, setup, &frame, picks) };
    let picked_top = if loops.is_empty() && (first || walls.is_empty()) {
        None
    } else {
        let read = |left: &super::manufacture_surface::StockLeft<'_>| match bored {
            Some(outside) => super::manufacture_picked_top::top_over(left, &walls, outside),
            None => Some(super::manufacture_picked_top::top_inside(left, &loops, &stopped)),
        };
        stock_left_with(s, &st, si, oi, work_plane, stop, read).ok().flatten().flatten()
    };
    if stopped() {
        return Err("stopped".into());
    }
    let level = |(top, skin): (f64, f64)| super::manufacture_picked_top::level_near(&st, setup, &frame, top, skin);
    let picked_top = match own_top {
        // Nothing left over the holes: their own top. Not known what is: under the raw stock's.
        Some(own) => Some(picked_top.map_or(raw, |stands| stands.map(level)).map_or(own, |z| z.max(own))),
        None => picked_top.flatten().map(level),
    };

    let thing = |by: StandsHighest, top: Option<f64>| top.map(|top| Highest { top, by, fixture: None, fixture_name: None, at_least: None });
    // The bodies the operation machines in place of the part, or beside it, are gone over as well.
    let machined = span_of(&st, &super::manufacture_own_model::machined_by(&st, setup, before), &frame).map(|(_, hi)| hi);
    let part_or_model = part.into_iter().chain(machined).reduce(f64::max);
    let clearance = highest([thing(StandsHighest::Part, part_or_model), thing(StandsHighest::Stock, raw), every.clone()]);
    let retract = highest([thing(StandsHighest::Part, part_or_model), thing(StandsHighest::Stock, left), kept_off]);
    let over_retract = |f: &Highest| retract.as_ref().is_none_or(|r| f.top > r.top + SAME);
    let ignored = kept.ignored.as_deref().and_then(|k| highest_fixture(setup, k)).filter(over_retract);
    Ok(ClearHeights { clearance, retract, stock, part_top: part, stock_top, picked_top, ignored, unread, guessed })
}

/// What [`clear_heights`] is asked.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ClearAsk {
    pub setup: String,
    pub before: Option<String>,
    pub work_plane: Option<WorkPlane>,
    pub fixtures_ignored: Vec<String>,
    /// The faces and edges it cuts inside of, as an operation stores them.
    pub picks: Vec<String>,
    /// The picks are walls to bore, this far (mm) outside of them ([`clear_heights`]).
    pub bored: Option<f64>,
}

/// [`clear_heights`] with its own copy of the design, for a thread beside the window.
pub struct ClearJob {
    session: Session,
    ask: ClearAsk,
}

/// Starts nothing: [`ClearJob::run`] does the work.
#[must_use]
pub fn begin_clear_heights(s: &Session, ask: &ClearAsk) -> ClearJob {
    ClearJob { session: s.scratch(), ask: ask.clone() }
}

impl ClearJob {
    /// The levels its heights can be measured from: quicker than [`Self::run`], which may cut stock.
    #[must_use]
    pub fn levels(&self, stop: &AtomicBool) -> Option<HeightLevelsNow> {
        let cancel = || stop.load(std::sync::atomic::Ordering::Relaxed);
        height_levels(&self.session, &self.ask.setup, self.ask.before.as_deref(), self.ask.work_plane.as_ref(), &cancel)
    }

    /// # Errors
    /// As [`clear_heights`].
    pub fn run(&self, stop: &AtomicBool) -> Result<ClearHeights, String> {
        let a = &self.ask;
        clear_heights(&self.session, &a.setup, a.before.as_deref(), a.work_plane, &a.fixtures_ignored, &a.picks, a.bored, Some(stop))
    }
}

/// The highest of `things`, the first of those as high; the least height over the fixtures is kept
/// from the fixture among them, whichever is highest.
fn highest<const N: usize>(things: [Option<Highest>; N]) -> Option<Highest> {
    let at_least = things.iter().flatten().find_map(|h| h.at_least);
    let top = things.into_iter().flatten().reduce(|a, b| if b.top > a.top + SAME { b } else { a })?;
    Some(Highest { at_least, ..top })
}

/// The highest fixture of `keepout`, by its name in the setup and in the library.
fn highest_fixture(setup: &Setup, keepout: &FixtureKeepout) -> Option<Highest> {
    let b = keepout.boxes.iter().reduce(|a, b| if b.max[2] > a.max[2] + SAME { b } else { a })?;
    let name = setup.workholding.iter().find(|u| u.use_id() == b.fixture).map(|u| u.def.name.clone()).filter(|n| !n.is_empty());
    Some(Highest {
        top: b.max[2],
        by: StandsHighest::Fixture,
        fixture: Some(b.fixture.clone()),
        fixture_name: name,
        at_least: Some(b.max[2] + keepout.avoid.axial),
    })
}

#[cfg(test)]
#[path = "manufacture_clear_top_tests.rs"]
mod tests;
