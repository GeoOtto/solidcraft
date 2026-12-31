//! Soft jaws cut to the part, in the setup (George, 2026-12-22: "soft jaws in that we can use and
//! boolean from the setup", with "no clearance").
//!
//! The blank jaws stay as the library has them. A fixture told to cut them ([`JawCut`]) gets each
//! jaw less what it holds, by the kernel's exact boolean, worked out from the part as it is now:
//! change the part, or how it is held, and the jaws change with it. The pocket goes straight up to
//! the jaws' top, as a cutter makes it: the held shape is carried up through the jaw, so an
//! undercut, chamfer or radius under its widest place never leaves metal over the part.

use std::sync::Mutex;

use solidcraft_doc::ModelState;
use solidcraft_doc::manufacture::model::{FixtureUse, HeldShape, JawCut, PartRole, Setup, SetupFinding, SoftJawNote, Stock, Wcs, holding_use};
use solidcraft_geom::Aabb3;
use solidcraft_kernel::{Body, BoolOp};
use solidcraft_math::Vec3;

use super::manufacture_fixture_piece::PieceNow;
use super::manufacture_fixture_solids::{
    FixtureSolid, FixtureSolids, PART_IN_WORKHOLDING_VOLUME, Unchecked, copy_vises, design_to_wcs, frame_matrix,
};
use super::manufacture_same_part::same_part;
use crate::Session;

/// Metal behind a pocket thinner than this is said, mm (1/8 in).
const THIN: f64 = 3.175;

/// What a setup's jaws hold, in design coordinates.
#[derive(Clone, Default)]
pub struct Held {
    /// By name: the setup's stock when that is bodies of the design, else its part bodies.
    pub bodies: Vec<(String, Body)>,
    /// `bodies` are the finished part, not the stock as it is in this setup.
    pub finished: bool,
}

/// The setup's part bodies, by name, in design coordinates.
pub fn part_bodies(setup: &Setup, st: &ModelState) -> Vec<(String, Body)> {
    setup.part_bodies.iter().filter_map(|n| st.body(n).map(|b| (n.clone(), b.body.clone()))).collect()
}

/// What the setup's jaws hold ([`Held`]).
pub fn held(setup: &Setup, st: &ModelState) -> Held {
    // A typed stock changed in Design is cut for as the typed one is: to the finished part.
    if setup.stock_typed.is_none()
        && let Stock::Body { body, also, .. } = &setup.stock
    {
        let stock: Option<Vec<_>> = std::iter::once(body).chain(also).map(|n| st.body(n).map(|b| (n.clone(), b.body.clone()))).collect();
        if let Some(bodies) = stock {
            return Held { bodies, finished: false };
        }
    }
    Held { bodies: part_bodies(setup, st), finished: true }
}

/// Whether any fixture of the setup has jaws to cut.
#[must_use]
pub fn wanted(workholding: &[FixtureUse]) -> bool {
    workholding.iter().any(|u| u.config.cut.is_some())
}

/// `held` in the WCS.
fn in_wcs(setup: &Setup, held: &Held) -> Result<Vec<Body>, String> {
    let to_wcs = design_to_wcs(&setup.wcs);
    held.bodies.iter().map(|(name, b)| solidcraft_kernel::transform_matrix(b, to_wcs).map_err(|e| format!("part {name:?}: {e}"))).collect()
}

/// The numbers a held shape is known again by; `None` when the kernel can't measure it.
fn shape_of(bodies: &[Body]) -> Option<HeldShape> {
    let mut all: Option<Aabb3> = None;
    let (mut volume, mut faces) = (0.0, 0_u32);
    for b in bodies {
        let bounds = b.exact_bounds().ok()?;
        all = Some(all.map_or(bounds, |a| a.union(&bounds)));
        volume += b.volume_at(0.0)?;
        faces = faces.saturating_add(u32::try_from(b.face_count()).ok()?);
    }
    let size = all.map(|a| a.max - a.min)?;
    Some(HeldShape { volume, size: [size.x, size.y, size.z], faces })
}

/// Notes in the setup what its soft jaws were set to, for [`SoftJawNote::PartChanged`]. A model that
/// can't be worked out now leaves them without it.
pub(crate) fn remember(setup: &mut Setup, s: &Session) {
    if !wanted(&setup.workholding) {
        return;
    }
    let now = s.world_state().ok().and_then(|st| shape_of(&in_wcs(setup, &held(setup, &st)).ok()?));
    for u in &mut setup.workholding {
        // Jaws a person changed are not cut again, so what they were cut to stays.
        let theirs = u.jaws.as_ref().is_some_and(|j| super::manufacture_fixture_piece::piece_now(s, j) != PieceNow::AsInLibrary);
        if let Some(cut) = u.config.cut.as_mut().filter(|c| !theirs || c.to.is_none()) {
            cut.to = now;
        }
    }
}

/// What is so of the setup's soft jaws whether or not they can be cut now: the part changed since
/// they were set, or the fixture holds nothing here. `bodies`: what is held, in the WCS.
fn standing_notes(setup: &Setup, bodies: Option<&[Body]>) -> Vec<SetupFinding> {
    let now = bodies.and_then(shape_of);
    let copies = copy_vises(setup);
    let of = |u: &FixtureUse| {
        let cut = u.config.cut?;
        let what = if u.idle || u.at.is_some() {
            // It holds a copy of the part, in jaws cut as the holding vise's are.
            if copies.iter().any(|c| c == u.use_id()) {
                return None;
            }
            SoftJawNote::HoldsNothing
        } else if super::manufacture_soft_jaw_piece::changed(u) && cut.to.zip(now).is_none_or(|(was, now)| now.same(&was)) {
            SoftJawNote::ChangedInDesign
        } else if cut.to.zip(now).is_some_and(|(was, now)| !now.same(&was)) {
            SoftJawNote::PartChanged
        } else {
            return None;
        };
        Some(SetupFinding::SoftJaws { fixture: u.use_id().to_string(), what })
    };
    setup.workholding.iter().filter_map(of).collect()
}

/// `setup` with what is so of its soft jaws now ([`standing_notes`]) among its findings, for Post,
/// Simulate and the setup sheet: the jaws on the shelf were cut to the part as it was. Read-only
/// copy, never stored.
pub(crate) fn with_findings(mut setup: Setup, s: &Session) -> Setup {
    if wanted(&setup.workholding) {
        let bodies = s.world_state().ok().and_then(|st| in_wcs(&setup, &held(&setup, &st)).ok());
        let notes = standing_notes(&setup, bodies.as_deref());
        setup.findings.extend(notes);
    }
    setup
}

/// Carries what the soft jaws of `before` were set to into the same fixtures in `now`, which come
/// from a form that doesn't know it.
pub(crate) fn keep_set_to(now: &mut [FixtureUse], before: &[FixtureUse]) {
    for u in now {
        let was = before.iter().find(|b| b.use_id() == u.use_id()).and_then(|b| b.config.cut).and_then(|c| c.to);
        if let Some(cut) = u.config.cut.as_mut() {
            cut.to = cut.to.or(was);
        }
    }
}

/// The jaw bodies of `u` with `fitted` in it (a jaw version by name, else the fixture's own jaws).
pub(super) fn jaws_of<'a>(u: &'a FixtureUse, fitted: Option<&str>) -> Vec<&'a str> {
    match fitted.and_then(|n| u.def.jaw_sets.iter().find(|s| s.name == n)) {
        Some(set) => {
            // A jaw the model shows, left on beside a picked one, is a jaw all the same.
            let left = set.pair.iter().flat_map(|p| [(&p.fixed, PartRole::FixedJaw), (&p.moving, PartRole::MovingJaw)]);
            let left: Vec<PartRole> = left.filter(|(from, _)| from.is_none()).map(|(_, role)| role).collect();
            let own = u.def.parts.iter().filter(|p| left.contains(&p.role)).flat_map(|p| &p.bodies);
            set.fixed_bodies.iter().chain(&set.moving_bodies).chain(own).map(String::as_str).collect()
        }
        None => {
            let jaws = u.def.parts.iter().filter(|p| matches!(p.role, PartRole::FixedJaw | PartRole::MovingJaw));
            jaws.flat_map(|p| p.bodies.iter().map(String::as_str)).collect()
        }
    }
}

/// Whether `body` of `u`, with `fitted` in it, is a jaw [`cut_to_part`] cuts: its faces are not the
/// library model's any more.
pub(super) fn is_cut(u: &FixtureUse, fitted: Option<&str>, body: &str) -> bool {
    u.config.cut.is_some() && !u.idle && u.at.is_none() && jaws_of(u, fitted).contains(&body)
}

/// Whether `solid` of `solids` is a soft jaw of `setup`, cut to the part or changed in the design.
pub(super) fn is_cut_jaw(setup: &Setup, solids: &FixtureSolids, solid: &FixtureSolid) -> bool {
    let fitted = solids.fitted.iter().find(|(f, _)| *f == solid.fixture).map(|(_, j)| j.as_str());
    // A vise holding a copy of the part has the holding vise's jaws.
    let copied = solids.copies.iter().any(|(f, _)| *f == solid.fixture);
    let own = || setup.workholding.iter().find(|u| u.use_id() == solid.fixture);
    let Some(u) = holding_use(&setup.workholding).filter(|_| copied).or_else(own) else { return false };
    if super::manufacture_soft_jaw_piece::changed(u) {
        super::manufacture_soft_jaw_piece::is_changed_jaw(&solid.body)
    } else {
        is_cut(u, fitted, &solid.body)
    }
}

/// A cut that failed or left nothing leaves its fixture out of the check and the drawing, with why:
/// jaws drawn uncut would read as ready.
fn leave_out(solids: &mut FixtureSolids, fixture: &str, reason: String) {
    solids.solids.retain(|s| s.fixture != fixture);
    solids.unchecked.push(Unchecked { fixture: fixture.to_string(), reason });
}

/// What [`cut_to_part`] did.
#[derive(Default)]
pub struct Cut {
    /// The fixtures whose jaws are cut.
    pub done: Vec<String>,
    /// What to know about them.
    pub findings: Vec<SetupFinding>,
}

/// What of `tool` is in the jaw's reach, carried up out of its top; `None` when none is. With why it
/// is `tool`'s own shape when it can't be carried up.
fn pocket(tool: &Body, jaw: &Aabb3) -> Result<Option<(Body, Option<String>)>, String> {
    let up = jaw.max.z - jaw.min.z + 1.0;
    let reach = solidcraft_kernel::box_solid(jaw.min - Vec3::new(1.0, 1.0, 1.0), jaw.max + Vec3::new(1.0, 1.0, 1.0)).map_err(|e| e.to_string())?;
    let Some(near) = solidcraft_kernel::boolean(tool, &reach, BoolOp::Intersect).map_err(|e| e.to_string())? else { return Ok(None) };
    let slide = solidcraft_kernel_api::sweep::SolidMotion::Slide { by: Vec3::new(0.0, 0.0, up) };
    Ok(Some(match solidcraft_kernel::swept_volume(&near, &slide) {
        Ok(b) => (b, None),
        Err(e) => (near, Some(e.to_string())),
    }))
}

/// Cuts what the setup holds out of the jaws of every fixture in `solids` told to.
///
/// `cancel` is asked before each jaw.
pub fn cut_to_part(solids: &mut FixtureSolids, setup: &Setup, held: &Held, cancel: &dyn Fn() -> bool) -> Cut {
    let mut out = Cut::default();
    if !wanted(&setup.workholding) {
        return out;
    }
    let bodies = in_wcs(setup, held);
    out.findings = standing_notes(setup, bodies.as_deref().ok());
    for u in &setup.workholding {
        let Some(cut) = u.config.cut else { continue };
        let id = u.use_id();
        // One that is not read, or holds no stock, has nothing to cut to.
        if u.idle || u.at.is_some() || !solids.solids.iter().any(|s| s.fixture == id) {
            continue;
        }
        let bodies = match &bodies {
            Ok(b) if !b.is_empty() => b,
            Ok(_) => {
                leave_out(solids, id, "the setup has no part to cut the jaws to".into());
                continue;
            }
            Err(why) => {
                leave_out(solids, id, why.clone());
                continue;
            }
        };
        // Changed in the design: they are as they are ([`super::manufacture_soft_jaw_piece`]).
        if super::manufacture_soft_jaw_piece::changed(u) {
            out.done.push(id.to_string());
            continue;
        }
        let fitted = solids.fitted.iter().find(|(f, _)| f == id).map(|(_, j)| j.as_str());
        let jaws = jaws_of(u, fitted);
        // With blanks on, the rest of a jaw is what carries them: nobody means to cut that.
        let blanks = fitted.and_then(|n| u.def.jaw_sets.iter().find(|s| s.name == n)).and_then(solidcraft_cam_fixture::soft_blank::blanks_of);
        let blanks = blanks.map(|b| b.iter().filter_map(|b| b.own.as_ref()?.takes.first().map(String::as_str)).collect::<Vec<_>>());
        let mut notes = Vec::new();
        if held.finished {
            notes.push(SoftJawNote::FinishedPart);
        }
        let asked = Asked::new(solids, setup, u, held);
        let done = match asked.as_ref().and_then(Asked::kept) {
            Some((cut, said)) => {
                notes = said;
                Ok(cut)
            }
            None => cut_jaws(solids, id, (&jaws, blanks.as_deref()), bodies, cut, &mut notes, cancel).inspect(|cut| {
                if let Some(asked) = asked {
                    asked.keep(cut, &notes);
                }
            }),
        };
        match done {
            Ok(cut) => {
                for (k, jaw) in cut {
                    if let Some(s) = solids.solids.get_mut(k) {
                        let color = s.solid.color();
                        s.solid = jaw.with_color(color);
                    }
                }
                out.done.push(id.to_string());
                out.findings.extend(notes.into_iter().map(|what| SetupFinding::SoftJaws { fixture: id.to_string(), what }));
            }
            Err(why) => leave_out(solids, id, why),
        }
    }
    copy_cut(solids, setup, &mut out);
    out
}

/// The jaws of each vise that holds a copy of the part, cut as the holding vise's are.
fn copy_cut(solids: &mut FixtureSolids, setup: &Setup, out: &mut Cut) {
    let Some(holder) = holding_use(&setup.workholding).filter(|u| u.config.cut.is_some()).map(FixtureUse::use_id) else { return };
    let why = solids.unchecked.iter().find(|u| u.fixture == holder).map(|u| u.reason.clone());
    if why.is_none() && !out.done.iter().any(|f| f == holder) {
        return;
    }
    for (id, motion) in solids.copies.clone() {
        if !solids.solids.iter().any(|s| s.fixture == id) {
            continue;
        }
        if let Some(why) = &why {
            leave_out(solids, &id, why.clone());
            continue;
        }
        let moved = |s: &FixtureSolid| {
            let solid = solidcraft_kernel::transform_matrix(&s.solid, frame_matrix(&motion)).ok()?;
            Some(FixtureSolid { fixture: id.clone(), body: s.body.clone(), solid: solid.with_color(s.solid.color()) })
        };
        let cut: Option<Vec<_>> = solids.solids.iter().filter(|s| s.fixture == holder).map(moved).collect();
        match cut {
            Some(cut) => {
                solids.solids.retain(|s| s.fixture != id);
                solids.solids.extend(cut);
                out.done.push(id);
            }
            None => leave_out(solids, &id, format!("the cut jaws of {holder} can't be moved into it")),
        }
    }
}

/// Everything a fixture's cut jaws depend on. The picture cuts them on its own thread as the setup
/// is typed, so saving it finds them done, and so do Simulate and Post.
struct Asked {
    /// The whole workholding: what stands on what turns and moves a vise.
    uses: Vec<FixtureUse>,
    fixture: String,
    stock: Stock,
    wcs: Wcs,
    held: Held,
    /// Each body of the fixture where it stands, blank, by its place in the solids.
    blank: Vec<(usize, String, [f64; 6])>,
}

/// A [`cut_jaws`] answer: each cut jaw by its place in the solids, and what to know.
type CutJaws = (Vec<(usize, Body)>, Vec<SoftJawNote>);

/// How many vises' cut jaws are kept.
const KEPT_CUTS: usize = 8;
static CUTS: Mutex<Vec<(Asked, CutJaws)>> = Mutex::new(Vec::new());

impl Asked {
    /// `None` when a jaw can't be measured, so nothing is kept.
    fn new(solids: &FixtureSolids, setup: &Setup, u: &FixtureUse, held: &Held) -> Option<Asked> {
        let mut uses = setup.workholding.clone();
        for u in &mut uses {
            // Not what the blank jaws or the cut hang on.
            u.jaws = None;
            if let Some(cut) = u.config.cut.as_mut() {
                cut.to = None;
            }
        }
        let fixture = u.use_id().to_string();
        let mut blank = Vec::new();
        for (k, s) in solids.solids.iter().enumerate().filter(|(_, s)| s.fixture == fixture) {
            let b = s.solid.exact_bounds().ok()?;
            blank.push((k, s.body.clone(), [b.min.x, b.min.y, b.min.z, b.max.x, b.max.y, b.max.z]));
        }
        Some(Asked { uses, fixture, stock: setup.stock.clone(), wcs: setup.wcs.clone(), held: held.clone(), blank })
    }

    fn same(&self, o: &Asked) -> bool {
        let bodies = |a: &Held, b: &Held| a.bodies.len() == b.bodies.len() && a.bodies.iter().zip(&b.bodies).all(|((_, a), (_, b))| same_part(a, b));
        self.fixture == o.fixture
            && self.blank == o.blank
            && self.stock == o.stock
            && self.wcs == o.wcs
            && self.uses == o.uses
            && self.held.finished == o.held.finished
            && bodies(&self.held, &o.held)
    }

    fn kept(&self) -> Option<CutJaws> {
        CUTS.lock().ok()?.iter().find(|(asked, _)| asked.same(self)).map(|(_, cut)| cut.clone())
    }

    fn keep(self, cut: &[(usize, Body)], notes: &[SoftJawNote]) {
        if let Ok(mut kept) = CUTS.lock() {
            kept.push((self, (cut.to_vec(), notes.to_vec())));
            if kept.len() > KEPT_CUTS {
                kept.remove(0);
            }
        }
    }
}

/// What is held as the jaws are cut to it: `held` with the clearance round it.
fn cutters(held: &[Body], cut: JawCut) -> Result<Vec<Body>, String> {
    let grown = |b: &Body| {
        solidcraft_kernel::offset_tool(b, None, cut.clearance, None)
            .map_err(|e| format!("the clearance round the part can't be made ({e}); set it to 0"))
    };
    held.iter().map(|b| if cut.clearance > 0.0 { grown(b) } else { Ok(b.clone()) }).collect()
}

/// The pockets in one jaw, in the setup's WCS: each goes straight up through the jaw's top, so it
/// is never narrower higher up.
pub(super) struct Pockets {
    pub fixture: String,
    /// The jaw, as the library's model names it.
    pub jaw: String,
    pub bodies: Vec<Body>,
}

/// The pockets [`cut_to_part`] cuts in the jaws of `solids`, for a check that reads the jaws as
/// boxes. A jaw whose pocket can't be made, or can't go straight up, is left out: it is then the
/// whole blank, which is more metal than there is and never less.
pub(super) fn pockets(solids: &FixtureSolids, setup: &Setup, held: &Held, cancel: &dyn Fn() -> bool) -> Vec<Pockets> {
    let mut out = Vec::new();
    let Ok(bodies) = in_wcs(setup, held) else { return out };
    for u in &setup.workholding {
        let id = u.use_id();
        let Some(Ok(tools)) = u.config.cut.map(|cut| cutters(&bodies, cut)) else { continue };
        let changed = super::manufacture_soft_jaw_piece::changed(u);
        for s in solids.solids.iter().filter(|s| s.fixture == id && is_cut_jaw(setup, solids, s)) {
            if cancel() {
                return out;
            }
            let Ok(bounds) = s.solid.exact_bounds() else { continue };
            let cut: Result<Vec<_>, String> = tools.iter().filter_map(|t| pocket(t, &bounds).transpose()).collect();
            let Ok(cut) = cut else { continue };
            // A person who changed them may have left metal there, and then it is no pocket.
            let open = |p: &Body| matches!(metal_shared(&s.solid, p), Some(v) if v <= PART_IN_WORKHOLDING_VOLUME);
            if !cut.is_empty() && cut.iter().all(|(p, why)| why.is_none() && (!changed || open(p))) {
                out.push(Pockets { fixture: id.to_string(), jaw: s.body.clone(), bodies: cut.into_iter().map(|(b, _)| b).collect() });
            }
        }
    }
    out
}

/// How much metal `a` and `b` share, mm3; `None` when the kernel can't tell.
fn metal_shared(a: &Body, b: &Body) -> Option<f64> {
    solidcraft_kernel::boolean(a, b, BoolOp::Intersect).ok()?.map_or(Some(0.0), |both| both.volume_at(0.0))
}

/// The cut jaws of fixture `id`, by where they are in `solids`: `jaws` are the bodies of its two
/// jaws, and with soft blanks on, `blanks` the two of them the part is meant to reach.
fn cut_jaws(
    solids: &FixtureSolids,
    id: &str,
    (jaws, blanks): (&[&str], Option<&[&str]>),
    held: &[Body],
    cut: JawCut,
    notes: &mut Vec<SoftJawNote>,
    cancel: &dyn Fn() -> bool,
) -> Result<Vec<(usize, Body)>, String> {
    let tools = cutters(held, cut)?;
    let mut out = Vec::new();
    for (k, s) in solids.solids.iter().enumerate() {
        if s.fixture != id || !jaws.contains(&s.body.as_str()) {
            continue;
        }
        let bounds = s.solid.exact_bounds().map_err(|e| format!("jaw {:?} can't be measured: {e}", s.body))?;
        let whole = s.solid.volume_at(0.0);
        let mut jaw = s.solid.clone();
        let mut deepest: Option<Aabb3> = None;
        for tool in &tools {
            if cancel() {
                return Err("the check was cancelled".into());
            }
            let Some((pocket, why)) = pocket(tool, &bounds).map_err(|e| format!("jaw {:?} can't be cut to the part: {e}", s.body))? else { continue };
            if let Some(why) = why
                && !notes.iter().any(|n| matches!(n, SoftJawNote::NotStraightDown { .. }))
            {
                notes.push(SoftJawNote::NotStraightDown { why });
            }
            jaw = solidcraft_kernel::boolean(&jaw, &pocket, BoolOp::Cut)
                .map_err(|e| format!("jaw {:?} can't be cut to the part: {e}", s.body))?
                .ok_or_else(|| format!("the cut leaves nothing of jaw {:?}", s.body))?;
            let b = pocket.exact_bounds().map_err(|e| e.to_string())?;
            deepest = Some(deepest.map_or(b, |d| d.union(&b)));
        }
        let cuts = whole.zip(jaw.volume_at(0.0)).is_none_or(|(a, b)| a - b > PART_IN_WORKHOLDING_VOLUME);
        match deepest {
            Some(p) if cuts => {
                let left = behind(&bounds, &p);
                if left < THIN {
                    notes.push(SoftJawNote::ThinBehind { jaw: s.body.clone(), left });
                }
            }
            _ if blanks.is_some_and(|b| !b.contains(&s.body.as_str())) => {}
            _ => notes.push(SoftJawNote::NotReached { jaw: s.body.clone() }),
        }
        out.push((k, jaw));
    }
    if out.is_empty() { Err("it has no jaws to cut".into()) } else { Ok(out) }
}

/// The metal left behind a pocket: the part comes in through one side of the jaw, so this is what
/// is left at the side across from it (the least of them when it comes in along both); 0 when it
/// goes right through.
fn behind(jaw: &Aabb3, pocket: &Aabb3) -> f64 {
    let sides = [(pocket.min.x - jaw.min.x, jaw.max.x - pocket.max.x), (pocket.min.y - jaw.min.y, jaw.max.y - pocket.max.y)];
    let mut left: Option<f64> = None;
    for (low, high) in sides {
        // Open at both sides: the pocket runs the jaw's length, which says nothing of its depth.
        if low > 0.0 || high > 0.0 {
            // Closed at both, the thinner wall; open at one, the wall across from it.
            let wall = if low > 0.0 && high > 0.0 { low.min(high) } else { low.max(high) };
            left = Some(left.map_or(wall, |l| l.min(wall)));
        }
    }
    left.unwrap_or(0.0)
}

/// `findings` in shop words, lengths in the design's units.
pub fn lines(findings: &[SetupFinding], doc: &solidcraft_doc::Document) -> Vec<String> {
    use solidcraft_cam_sheet::DisplayUnits;
    let units = if doc.units.trim().eq_ignore_ascii_case("in") { DisplayUnits::Inches } else { DisplayUnits::Millimetres };
    findings.iter().map(|f| solidcraft_cam_sheet::setup_finding(f, units).text).collect()
}

/// What still runs into metal once the jaws of `cut` are cut: a part standing in the vise's base, or
/// under its jaws. Touching is not running into it.
///
/// # Errors
/// A boolean or volume the kernel can't give, in words: the check is then not made, never passed.
pub fn overlaps(solids: &FixtureSolids, setup: &Setup, held: &Held, cut: &[String]) -> Result<Vec<SetupFinding>, String> {
    let mut out = Vec::new();
    if cut.is_empty() {
        return Ok(out);
    }
    let bodies = in_wcs(setup, held)?;
    for id in cut {
        for ((name, _), body) in held.bodies.iter().zip(&bodies) {
            let mut volume = 0.0;
            for s in solids.solids.iter().filter(|s| &s.fixture == id) {
                let what = |e: String| format!("part {name:?} against {:?} of `{id}`: {e}", s.body);
                if let Some(common) = solidcraft_kernel::boolean(&s.solid, body, BoolOp::Intersect).map_err(|e| what(e.to_string()))? {
                    volume += common.volume_at(0.0).ok_or_else(|| what("the common volume can't be measured".into()))?;
                }
            }
            if volume > PART_IN_WORKHOLDING_VOLUME {
                out.push(SetupFinding::PartInWorkholding { fixture: id.clone(), body: name.clone(), volume });
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
#[path = "manufacture_soft_jaws_tests.rs"]
mod tests;
