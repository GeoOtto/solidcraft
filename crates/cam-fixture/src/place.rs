//! Placing a setup's workholding around its stock.
//!
//! The stock and the WCS are fixed (`cam-plan/INTERFACES.md`, workholding): a fixture with a seat
//! is put under and beside the stock, and what it stands on follows from it, station by station,
//! down to the table. A fixture that nothing places (a plate with nothing on it) stands where its
//! `at` says; with none, while no fixture holds the stock yet, the stock sits on it (the riser
//! picked first, before the vise that goes on it). So does a fixture with a seat that is given an `at`: it stands idle on the table
//! there and holds nothing (the second and third vise beside the one the job sits in), yet it is
//! placed, drawn and checked like any other. Everything comes out in the setup's WCS.
//!
//! A fixture is known in its setup by its use's id ([`FixtureUse::use_id`]), so one library
//! fixture can be there several times.
//!
//! The jaws: a jaw set named in the config is used. With none named, a fixture that holds the
//! stock picks its dovetail set for a stock with a tenon, its gripper set when the config says
//! gripper, else its plain jaws; a set picked so is named in a finding, and a set wanted but
//! missing (or without its own seat) leaves the plain jaws and a finding. A centering vise
//! (`Slide::centering`) moves both jaws, half the change in opening each, and holds the stock on
//! the middle line between them.

use solidcraft_cam_model::{
    DovetailRule, FixtureDef, FixtureKind, FixtureUse, Frame, JawGrip, JawMix, JawPoint, JawSet, JointMiss, ModelRef, PartRole, QuarterTurn, Seat,
    SetupFinding, SoftJawNote, Stock, StockAxis, StockJoint, Tenon,
};
use solidcraft_math::{Rigid3, Vec3, Vec3Geom};

use crate::reversed;

/// How far a frame's axes may be from unit length and square to each other.
pub const FRAME_TOL: f64 = 1e-6;
/// Half of 0.0001 in, mm: how far a typed grip can be off by its rounding.
const HALF_TENTH: f64 = 0.00127 + FRAME_TOL;
/// How far a tenon's height may differ from the dovetail fixture's, mm.
pub const TENON_HEIGHT_TOL: f64 = 0.01;
/// How far a tenon's flank angle may differ from the dovetail fixture's, radians (about 0.06°).
pub const TENON_ANGLE_TOL: f64 = 1e-3;
/// How much wider than the stock a typed opening may be and still be taken as holding it, mm
/// (a few thousandths of an inch of typing).
pub const CLAMP_MARGIN: f64 = 0.1;
/// Two placements of one fixture (from two fixtures standing on it) agree within this, mm and
/// radians.
pub const AGREE_TOL: f64 = 1e-6;

/// Why the workholding can't be placed: a value or a reference that is wrong, named for the
/// person who set it.
#[derive(Clone, Debug, PartialEq)]
pub struct PlaceError(pub String);

impl std::fmt::Display for PlaceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for PlaceError {}

fn bad<T>(msg: impl Into<String>) -> Result<T, PlaceError> {
    Err(PlaceError(msg.into()))
}

/// One body of a fixture's model where it goes.
#[derive(Clone, Debug, PartialEq)]
pub struct PlacedBody {
    /// The fixture's id.
    pub fixture: String,
    /// The body's name in the fixture's model.
    pub body: String,
    /// The model's frame in the setup's WCS: the motion that takes the model's coordinates to the
    /// WCS for this body.
    pub frame: Frame,
    /// The file the body is in: `None` for the fixture's own model, else a fitted jaw set's own
    /// model (`JawSet::model`).
    pub model: Option<ModelRef>,
}

/// One fixture placed.
#[derive(Clone, Debug, PartialEq)]
pub struct PlacedFixture {
    pub id: String,
    /// The fixture's model frame in the WCS (for its base and fixed jaw).
    pub frame: Frame,
    /// The jaw opening used, mm (never limited to the listed most); `None` without a slide.
    pub opening: Option<f64>,
    /// The grip used, mm; `None` without a seat.
    pub grip: Option<f64>,
    /// The jaw set fitted (named in the config, or picked for the stock); `None` for the jaws the
    /// model shows.
    pub jaw_set: Option<String>,
}

/// A parallel where it goes: a box in the WCS, centred on the jaws, as long as the parallels'
/// length, else the jaws' width, else the stock along the jaws.
#[derive(Clone, Debug, PartialEq)]
pub struct PlacedParallel {
    /// The vise's id.
    pub fixture: String,
    pub min: [f64; 3],
    pub max: [f64; 3],
}

/// The workholding placed.
#[derive(Clone, Debug, PartialEq)]
pub struct Placement {
    /// In the order of the setup's workholding.
    pub fixtures: Vec<PlacedFixture>,
    /// Every body to draw and check: each fixture's parts and the fitted jaw set's bodies.
    pub bodies: Vec<PlacedBody>,
    /// Parallels under the stock, fixed-jaw one first, fixture by fixture.
    pub parallels: Vec<PlacedParallel>,
    pub findings: Vec<SetupFinding>,
    /// The other vises the setup runs in (several parts per run, [`place_runs`]), each holding
    /// its own copy of the stock and part; empty from [`place`].
    pub runs: Vec<PlacedRun>,
}

/// A vise that cuts its own copy of the setup's stock and part (several parts per run): set up
/// as the vise holding the stock is, where it stands on the table.
#[derive(Clone, Debug, PartialEq)]
pub struct PlacedRun {
    /// The vise's use id.
    pub fixture: String,
    /// The motion, in the WCS, that takes the stock and part held in the holding vise to the
    /// copy this vise holds.
    pub motion: Frame,
}

/// The stock's box in the WCS: min and max corners.
pub type StockBox = ([f64; 3], [f64; 3]);

/// Place `workholding` around `stock`. `stock_box` is the stock's box in the WCS when the stock is
/// a body or an earlier setup's result (the caller measures it); a box or cylinder stock gives its
/// own.
///
/// # Errors
/// [`PlaceError`] for a value that is not finite or out of its range, a frame that is not unit and
/// square, a reference to a jaw set, fixture or station that does not exist, a fixture nothing
/// places, or one placed two different ways.
pub fn place(workholding: &[FixtureUse], stock: &Stock, stock_box: Option<StockBox>) -> Result<Placement, PlaceError> {
    // Vises with jaws turned end for end, by the seat and opening they have so; `made` as drawn.
    let made = workholding;
    let turned = turned_jaws(workholding, stock)?;
    let workholding = turned.as_deref().unwrap_or(workholding);
    let mut placed: Vec<Option<Rigid3>> = vec![None; workholding.len()];
    let mut moving: Vec<Option<Rigid3>> = vec![None; workholding.len()];
    // Where the fixed jaw's bodies go when it moves too (a centering vise).
    let mut fixed_jaw: Vec<Option<Rigid3>> = vec![None; workholding.len()];
    let mut sets: Vec<Option<&JawSet>> = Vec::with_capacity(workholding.len());
    for u in workholding {
        sets.push(jaw_set(u)?);
    }
    let mut info: Vec<(Option<f64>, Option<f64>)> = vec![(None, None); workholding.len()];
    let mut findings = Vec::new();
    let mut parallels = Vec::new();
    for (i, u) in workholding.iter().enumerate() {
        if workholding[..i].iter().any(|o| o.use_id() == u.use_id()) {
            return bad(format!("fixture `{}` is in the workholding twice (two uses of one fixture need an id each)", u.use_id()));
        }
    }

    // 1. Fixtures with a seat and no place of their own: placed by the stock. One holds the
    //    stock; a second that would is still placed there, and named in a finding.
    let mut holder: Option<&str> = None;
    for (i, u) in workholding.iter().enumerate() {
        let Some(seat) = seat_of(u)? else { continue };
        if u.at.is_some() || u.idle {
            continue;
        }
        let b = stock_bounds(stock, stock_box)?;
        let (set, picked) = pick_jaws(u, stock, &mut findings)?;
        sets[i] = set;
        findings.extend(
            set.iter().flat_map(|s| crate::pair::mixes(&u.def, s)).map(|what| SetupFinding::JawsMixed { fixture: u.use_id().to_string(), what }),
        );
        let seat = set.and_then(|s| s.seat).unwrap_or(seat);
        // A set picked for the stock holds it at its own seat, its whole bite: the grip and
        // parallels typed are for the plain jaws.
        let plain_config;
        let held = if picked {
            plain_config =
                FixtureUse { config: solidcraft_cam_model::FixtureConfig { grip: None, parallels: None, ..u.config.clone() }, ..u.clone() };
            &plain_config
        } else {
            u
        };
        let s = by_stock(held, &seat, set, stock, &b, &mut findings)?;
        if u.config.parallels.is_some() && stock.tenon().is_some() {
            findings.push(SetupFinding::ParallelsLeftOut { fixture: u.use_id().to_string() });
        }
        placed[i] = Some(s.fixture);
        moving[i] = s.moving;
        fixed_jaw[i] = s.fixed_jaw;
        info[i] = (s.opening, Some(s.grip));
        parallels.extend(s.parallels.into_iter().map(|(min, max)| PlacedParallel { fixture: u.use_id().to_string(), min, max }));
        match holder {
            // Joined to a place of its own on the stock, it holds it beside the others.
            _ if u.joined.is_some() => {}
            None => holder = Some(u.use_id()),
            Some(first) => findings.push(SetupFinding::StockHeldTwice { fixture: u.use_id().to_string(), first: first.to_string() }),
        }
    }

    // 1b. Fixtures with a seat and a place of their own stand idle there: on the table at `at`,
    //     gripping nothing, their jaws at the opening given (else as the model is drawn). What
    //     they stand on follows from them in 2, as for one that holds the stock. An idle one
    //     with no place of its own is placed in 2 or 4 by what it stands on.
    for (i, u) in workholding.iter().enumerate() {
        let (Some(_), Some(at)) = (seat_of(u)?, u.at.as_ref()) else { continue };
        let m = rigid(first_mount(&u.def), "mount")?;
        let fixture = m.inverse().then(&rigid(at, "place")?);
        placed[i] = Some(fixture);
    }

    // 2. What they stand on, and what that stands on, until nothing more is placed.
    loop {
        let mut progress = false;
        for i in 0..workholding.len() {
            let (Some(child), Some(mount)) = (placed[i], workholding[i].config.on.as_ref()) else { continue };
            let Some(p) = workholding.iter().position(|o| o.use_id() == mount.fixture) else {
                return bad(format!("fixture `{}` stands on `{}`, which is not in the workholding", workholding[i].use_id(), mount.fixture));
            };
            if p == i {
                return bad(format!("fixture `{}` stands on itself", mount.fixture));
            }
            let parent = &workholding[p].def;
            let parent_id = workholding[p].use_id();
            let station = station_of(workholding[i].use_id(), mount, parent, parent_id)?;
            let child_mount = rigid(first_mount(&workholding[i].def), "mount")?;
            let want = station.inverse().then(&child_mount.then(&child));
            match placed[p] {
                None => {
                    placed[p] = Some(want);
                    progress = true;
                }
                Some(have) => {
                    if agree(&have, &want) {
                        continue;
                    }
                    if workholding[i].joined.is_some() {
                        // The joint is what the person asked for: it stays, and is said.
                        let spot = child_mount.inverse().then(&station.then(&have));
                        findings.push(SetupFinding::JointOffStation {
                            fixture: workholding[i].use_id().to_string(),
                            on: parent_id.to_string(),
                            by: (spot.shift - child.shift).len(),
                        });
                    } else {
                        return bad(format!("`{parent_id}` would be placed two different ways by what stands on it"));
                    }
                }
            }
        }
        if !progress {
            break;
        }
    }

    // 3. Anything still unplaced with a place of its own stands there.
    for (i, u) in workholding.iter().enumerate() {
        if let (None, Some(at)) = (placed[i], u.at.as_ref()) {
            let m = rigid(first_mount(&u.def), "mount")?;
            placed[i] = Some(m.inverse().then(&rigid(at, "place")?));
        }
    }

    // 3b. A plate or riser with no place that nothing on it gives one (it is bare, or carries only
    //     clamps, plates and what holds no stock): drawn where the stock would sit on it
    //     (`stock_joint` at the middle of the stock's bottom) while nothing holds the stock, and
    //     beside the last one when there is one already. That place is a guess, and said to be
    //     one; it moves under the vise put on it next. Only one under what holds the stock, or
    //     earlier in the list, is stood beside: a plate added later on a place of its own does
    //     not move the ones before it. What stands on it follows in 4.
    let stands_alone = |i: usize| workholding[i].config.on.is_none() && is_bare_kind(&workholding[i]) && !workholding[i].is_on_part();
    let mut last = (0..workholding.len()).rev().find(|&i| placed[i].is_some() && stands_alone(i) && workholding[i].at.is_none());
    for (i, u) in workholding.iter().enumerate() {
        if placed[i].is_some() && u.at.is_some() && !u.idle && stands_alone(i) {
            last = Some(i);
        }
        if placed[i].is_some() || u.idle || u.config.on.is_some() || !is_bare_kind(u) {
            continue;
        }
        placed[i] = Some(match last.and_then(|p| Some((&workholding[p].def, placed[p]?))) {
            Some((beside, frame)) => beside_it(&u.def, beside).then(&frame),
            None => {
                let (min, max) = stock_bounds(stock, stock_box)?;
                let under = Frame { origin: [(min[0] + max[0]) / 2.0, (min[1] + max[1]) / 2.0, min[2]], ..Frame::IDENTITY };
                let joint = stock_joint(workholding, i)?;
                joint.inverse().then(&rigid(&under, "place")?)
            }
        });
        last = Some(i);
        findings.push(SetupFinding::PlaceGuessed { fixture: u.use_id().to_string() });
    }

    // 4. The rest stand on something placed: the second vise on a riser, a clamp on its top,
    //    and what stands on those, until nothing more is placed.
    loop {
        let mut progress = false;
        for i in 0..workholding.len() {
            let (None, Some(mount)) = (placed[i], workholding[i].config.on.as_ref()) else { continue };
            let id = workholding[i].use_id();
            let Some(p) = workholding.iter().position(|o| o.use_id() == mount.fixture) else {
                return bad(format!("fixture `{id}` stands on `{}`, which is not in the workholding", mount.fixture));
            };
            if p == i {
                return bad(format!("fixture `{id}` stands on itself"));
            }
            let Some(parent) = placed[p] else { continue };
            let station = station_of(id, mount, &workholding[p].def, workholding[p].use_id())?;
            let child_mount = rigid(first_mount(&workholding[i].def), "mount")?;
            placed[i] = Some(child_mount.inverse().then(&station.then(&parent)));
            progress = true;
        }
        if !progress {
            break;
        }
    }
    for (i, u) in workholding.iter().enumerate() {
        if placed[i].is_none() {
            let what = if u.idle { "holds no stock" } else { "has no seat" };
            return bad(format!("`{}` {what}, nothing placed stands on it or under it, and no place on the table is given", u.use_id()));
        }
    }

    // The jaws of every fixture with a seat that holds no stock: at the opening given, else as
    // the model is drawn.
    for (i, u) in workholding.iter().enumerate() {
        let (Some(_), true, Some(fixture)) = (seat_of(u)?, u.at.is_some() || u.idle, placed[i]) else { continue };
        if let Some(sl) = u.def.slide {
            check_slide(u, &sl)?;
            let used = match u.config.opening.typed() {
                None => sl.model_opening,
                Some(mm) => typed_opening(u.use_id(), &sl, mm)?,
            };
            let (mv, fx) = jaw_moves(&sl, used, &fixture)?;
            moving[i] = Some(mv);
            fixed_jaw[i] = fx;
            info[i] = (Some(used), None);
        }
    }

    // Placed fixtures that stand on an unplaced one were all handled in 2; now the bodies.
    let mut fixtures = Vec::with_capacity(workholding.len());
    let mut bodies = Vec::new();
    for (i, u) in workholding.iter().enumerate() {
        let Some(f) = placed[i] else { return bad(format!("`{}` could not be placed", u.use_id())) };
        let mv = moving[i].unwrap_or(f);
        let fx = fixed_jaw[i].unwrap_or(f);
        // A jaw turned end for end turns where it is drawn, then slides.
        let drawn = made.get(i).unwrap_or(u);
        let fitted = sets[i].and_then(|s| drawn.def.jaw_sets.iter().find(|j| j.name == s.name));
        findings.extend(reversed::not_turned(drawn, fitted));
        // Turned jaws meet by the backs of their nuts before their grip faces do.
        let least = reversed::least_opening(drawn, fitted);
        if let (Some(needed), Some(_)) = info[i]
            && least > 0.0
            && needed < least - FRAME_TOL
        {
            findings.push(SetupFinding::OpeningTooSmall { fixture: u.use_id().to_string(), needed, least });
        }
        let turn = |moving: bool, body: &str, at: Rigid3| reversed::body_turn(drawn, fitted, moving, body).map_or(at, |t| t.then(&at));
        for part in &u.def.parts {
            let at = |b: &str| match part.role {
                PartRole::MovingJaw => turn(true, b, mv),
                PartRole::FixedJaw => turn(false, b, fx),
                PartRole::Base => f,
            };
            // A fitted set from its own file stands in for the bodies it replaces.
            let replaced = |b: &String| sets[i].is_some_and(|s| s.replaces.contains(b));
            bodies.extend(part.bodies.iter().filter(|b| !replaced(b)).map(|b| PlacedBody {
                fixture: u.use_id().to_string(),
                body: b.clone(),
                frame: frame_of(&at(b)),
                model: None,
            }));
        }
        if let Some(set) = sets[i] {
            // A set's own file sits at its frame in the fixture model's frame.
            let own = |moving: bool| match set.drawn_in(moving) {
                (Some(_), Some(sf)) => rigid(sf, "jaw set frame").map(Some),
                _ => Ok(None),
            };
            let own = [own(false)?, own(true)?];
            let at = |jaw: &Rigid3, moving: bool| own[usize::from(moving)].map_or(*jaw, |o| o.then(jaw));
            let body = |b: &String, moving: bool| PlacedBody {
                fixture: u.use_id().to_string(),
                body: b.clone(),
                frame: frame_of(&at(&turn(moving, b, if moving { mv } else { fx }), moving)),
                model: set.drawn_in(moving).0.cloned(),
            };
            bodies.extend(set.fixed_bodies.iter().map(|b| body(b, false)));
            bodies.extend(set.moving_bodies.iter().map(|b| body(b, true)));
        }
        fixtures.push(PlacedFixture {
            id: u.use_id().to_string(),
            frame: frame_of(&f),
            opening: info[i].0,
            grip: info[i].1,
            jaw_set: sets[i].map(|s| s.name.clone()),
        });
    }
    let mut placement = Placement { fixtures, bodies, parallels, findings, runs: Vec::new() };
    if let Some(fixture) = crate::joint::tilts_table(made, &placement) {
        placement.findings.push(SetupFinding::JointTiltsTable { fixture });
    }
    Ok(placement)
}

/// `workholding` with every vise whose jaws are turned end for end as it stands so
/// ([`reversed::as_turned`]), for the jaws fitted to `stock`; `None` when no vise has any.
fn turned_jaws(workholding: &[FixtureUse], stock: &Stock) -> Result<Option<Vec<FixtureUse>>, PlaceError> {
    if workholding.iter().all(|u| u.config.reversed.is_none()) {
        return Ok(None);
    }
    let one = |u: &FixtureUse| {
        let holds = seat_of(u)?.is_some() && u.at.is_none() && !u.idle;
        let set = if holds { pick_jaws(u, stock, &mut Vec::new())?.0 } else { jaw_set(u)? };
        Ok(reversed::as_turned(u, set).into_owned())
    };
    workholding.iter().map(one).collect::<Result<_, _>>().map(Some)
}

/// How far past a plate's outer joint points another is stood clear of it, mm (5 in on each): the
/// pure placement knows no model sizes, and the shop's risers end 4 in past theirs.
const BESIDE: f64 = 127.0;

/// Whether `u` is a plate or riser: nothing in it grips the stock.
fn is_bare_kind(u: &FixtureUse) -> bool {
    u.def.seat.is_none() && u.def.jaw_sets.iter().all(|s| s.seat.is_none())
}

/// Where the stock would sit on fixture `i` while nothing holds it, in that fixture's model frame:
/// its first joint point, else its own origin; of plates standing on each other, the top one's.
fn stock_joint(workholding: &[FixtureUse], i: usize) -> Result<Rigid3, PlaceError> {
    let (mut top, mut at) = (i, Rigid3::IDENTITY);
    // Each step goes one plate up, so there are never more steps than fixtures.
    for _ in 0..workholding.len() {
        let on_top = |u: &FixtureUse| !u.idle && is_bare_kind(u) && !u.def.stations.is_empty();
        let parent = &workholding[top];
        let above = workholding.iter().enumerate().find_map(|(k, u)| {
            let mount = u.config.on.as_ref().filter(|m| m.fixture == parent.use_id())?;
            on_top(u).then_some((k, u, mount))
        });
        let Some((k, u, mount)) = above else { break };
        let station = station_of(u.use_id(), mount, &parent.def, parent.use_id())?;
        at = rigid(first_mount(&u.def), "mount")?.inverse().then(&station).then(&at);
        top = k;
    }
    Ok(rigid(workholding[top].def.stations.first().unwrap_or(&Frame::IDENTITY), "joint point")?.then(&at))
}

/// Where `def` stands in `beside`'s own frame to be clear of it along X, their first joint points
/// at one height and in one line.
fn beside_it(def: &FixtureDef, beside: &FixtureDef) -> Rigid3 {
    let first = |d: &FixtureDef| d.stations.first().map_or([0.0; 3], |s| s.origin);
    let ends = |d: &FixtureDef| {
        d.stations
            .iter()
            .map(|s| s.origin[0])
            .fold(None, |e: Option<(f64, f64)>, x| Some(e.map_or((x, x), |(a, b)| (a.min(x), b.max(x)))))
            .unwrap_or_default()
    };
    let (a, b) = (first(beside), first(def));
    Rigid3 { shift: v3([ends(beside).1 + 2.0 * BESIDE - ends(def).0, a[1] - b[1], a[2] - b[2]]), ..Rigid3::IDENTITY }
}

/// Where `mount` puts a fixture's own mount, in its parent's model frame: the parent's station,
/// or the free place given, turned about its Z.
fn station_of(id: &str, mount: &solidcraft_cam_model::Mount, parent: &FixtureDef, parent_id: &str) -> Result<Rigid3, PlaceError> {
    let frame = match &mount.at {
        Some(at) => rigid(at, "place on the fixture")?,
        None => {
            let Some(station) = (mount.station as usize).checked_sub(1).and_then(|k| parent.stations.get(k)) else {
                return bad(format!("the joint point `{id}` stands on is not on `{parent_id}`"));
            };
            rigid(station, "station")?
        }
    };
    Ok(turn_about_z(mount.turn).then(&frame))
}

struct ByStock {
    fixture: Rigid3,
    moving: Option<Rigid3>,
    fixed_jaw: Option<Rigid3>,
    opening: Option<f64>,
    grip: f64,
    parallels: Vec<StockBox>,
}

/// A fixture with a seat placed by the stock.
fn by_stock(
    u: &FixtureUse,
    seat: &Seat,
    set: Option<&JawSet>,
    stock: &Stock,
    b: &StockBox,
    findings: &mut Vec<SetupFinding>,
) -> Result<ByStock, PlaceError> {
    let def = &u.def;
    let id = u.use_id();
    let s_local = rigid(&seat.frame, "seat")?;
    if !(seat.jaw_height.is_finite() && seat.jaw_height > 0.0) {
        return bad(format!("`{}`: the seat's jaw height must be a length above 0", id));
    }
    // Dovetail stock sits on its step (below): a grip or parallels typed are left out, never
    // checked, so they never stop the placement (go-through; `ParallelsLeftOut` says so).
    let dovetail_stock = stock.tenon().is_some();
    let grip = match (u.config.grip, &u.config.parallels) {
        _ if dovetail_stock => seat.jaw_height,
        (None, Some(p)) => {
            crate::check_parallels(p, None).map_err(|e| PlaceError(format!("`{}`: {e}", id)))?;
            seat.jaw_height - p.height
        }
        (Some(_), Some(_)) => return bad(format!("`{}`: give the parallels or the grip, not both: the parallels' height sets the grip", id)),
        (None, None) => seat.jaw_height,
        // Deeper than the jaws go: held as deep as they do, and said below.
        (Some(g), None) if g.is_finite() && g > 0.0 => g.min(seat.jaw_height),
        (Some(_), None) => return bad(format!("`{id}`: the grip must be above 0")),
    };

    // The seat's frame in the WCS: turned about Z, its Y along the slide.
    let turn = turn_about_z(u.config.turn);
    let (x_t, y_t, z_t) = (turn.vector(Vec3::X), turn.vector(Vec3::Y), Vec3::Z);
    // The slide in the seat's own axes: +Y or -Y.
    let sigma = match def.slide {
        Some(sl) => {
            let axis = unit3(sl.axis, &format!("`{}`'s slide axis", id))?;
            let along = s_local.inverse().vector(axis);
            if (along.y.abs() - 1.0).abs() > FRAME_TOL {
                return bad(format!("`{}`: the slide axis must be along the seat's Y (square to the jaw face's X and to Z)", id));
            }
            along.y.signum()
        }
        None => 1.0,
    };
    let s_dir = y_t * sigma;

    // The stock's side against the fixed jaw (`lo`, along the slide) and its width there.
    // The dovetail rule the jaws grip by: a dovetail jaw set's, else a dovetail fixture's own.
    let dovetail = match set.map(|s| s.grips) {
        Some(JawGrip::Dovetail { rule }) => Some(Some(rule)),
        _ if def.kind == FixtureKind::Dovetail => Some(def.dovetail),
        _ => None,
    };
    // Set for dovetail stock: the tenon's height, so the stock's step (the tenon's root) sits on
    // the jaws' top (George, 2026-12-09: "if we have dt stock selected ... that dt step is
    // what we want it sitting on").
    // Plain jaws on dovetail stock too (the vise's dovetail jaws not in the library: a finding
    // says so): only the tenon is between them.
    let on_step = stock.tenon().map(|t| t.height);
    let (lo, hi) = match (dovetail, stock.tenon()) {
        (Some(Some(rule)), Some(tenon)) => {
            if tenon_fit(id, tenon, &rule, s_dir, findings)? {
                // The tenon runs along the jaws, centred across the box: the jaws meet it at its
                // top, `width` wide. `s_dir` is then ±1 along the axis across the tenon.
                let across = match tenon.along {
                    StockAxis::X => 1,
                    StockAxis::Y => 0,
                };
                let c = s_dir.dot(axis_vec(across)) * (b.0[across] + b.1[across]) / 2.0;
                (c - tenon.width / 2.0, c + tenon.width / 2.0)
            } else {
                extent(b, s_dir)
            }
        }
        (Some(_), _) => {
            findings.push(SetupFinding::TenonDoesNotFit { fixture: id.to_string(), reason: "the stock has no dovetail tenon".into() });
            extent(b, s_dir)
        }
        // Plain jaws on a tenon that runs along them close on the tenon's far face, its widest.
        (None, Some(tenon)) => {
            let across = match tenon.along {
                StockAxis::X => 1,
                StockAxis::Y => 0,
            };
            let along_jaws = (s_dir.dot(axis_vec(across)).abs() - 1.0).abs() < FRAME_TOL;
            if along_jaws {
                let c = s_dir.dot(axis_vec(across)) * (b.0[across] + b.1[across]) / 2.0;
                let w = tenon.far_width();
                (c - w / 2.0, c + w / 2.0)
            } else {
                extent(b, s_dir)
            }
        }
        (None, _) => extent(b, s_dir),
    };
    // A centering vise holds the stock on the middle line between its jaws, where its seat's
    // origin is; else the stock is against the fixed jaw's face.
    let centering = def.slide.is_some_and(|sl| sl.centering);
    let across = match &u.joined {
        Some(j) => {
            check_joint(id, j)?;
            j.across.map(|d| s_dir.dot(v3(j.at)) + d)
        }
        None => None,
    };
    // A box is solid all the way across, so a jaw inside its sides is in it; a body can be
    // narrower where the jaws are, which only the check of the models can tell.
    let solid = matches!(stock, Stock::Box { .. });
    let (lo, hi) = match across {
        Some(line) => {
            let (held, miss) = held_across(line, (lo, hi), centering, solid);
            // A typed opening on a body says where self-centering jaws close, on what is there.
            let typed = centering && !solid && u.config.opening.typed().is_some();
            findings.extend(miss.filter(|_| !typed).map(|miss| SetupFinding::JointMisses { fixture: id.to_string(), miss }));
            held
        }
        None => (lo, hi),
    };
    let mid = (lo + hi) / 2.0;
    // A set whose grip faces stand back from the jaw faces (gripper lips cut into the jaws): the
    // lips close on the stock, so each jaw face is `inset` inside the stock's side and the
    // opening (measured at the jaw faces) is the stock less both insets. Below 0 the set's faces
    // stand forward of the jaw faces (stepped soft jaws), so the jaw faces stand clear of the stock.
    // Soft jaws cut to the part stand as far inside it as they were told to.
    if let Some(cut) = &u.config.cut {
        crate::check_cut(cut).map_err(|e| PlaceError(format!("`{id}`: {e}")))?;
    }
    let inset = inset_of(u, set);
    if u.config.cut.is_some() && 2.0 * inside_of(u, set) >= hi - lo {
        let what = SoftJawNote::TooFarIn { into: inside_of(u, set), width: hi - lo };
        findings.push(SetupFinding::SoftJaws { fixture: id.to_string(), what });
    }

    let (mx_lo, mx_hi) = extent(b, x_t);
    // Its middle along the jaws: where it is joined to the stock, else the stock's own.
    let mx = match &u.joined {
        Some(j) => {
            let half = seat.jaw_width.filter(|w| w.is_finite() && *w > 0.0).unwrap_or(0.0) / 2.0;
            let mx = x_t.dot(v3(j.at)) + j.offset[0] - f64::from(j.point.end) * half;
            let clear = (mx - half - mx_hi).max(mx_lo - mx - half);
            if clear >= 0.0 {
                findings.push(SetupFinding::JointMisses { fixture: id.to_string(), miss: JointMiss::PastEnd { by: clear } });
            }
            mx
        }
        None => (mx_lo + mx_hi) / 2.0,
    };
    // Dovetail stock is held by its step, whatever grip or parallels were typed, and when the
    // tenon is shorter than the jaws: the step on the jaws' top, the tenon down between them. A
    // taller tenon stands on the jaws' floor. Else the stock's bottom `grip` below the jaws' top.
    let (oz, grip) = match on_step {
        Some(h) if h > seat.jaw_height => {
            // A tenon taller than the jaws bottoms out on their floor: the step stands above them.
            findings.push(SetupFinding::TenonDoesNotFit {
                fixture: id.to_string(),
                reason: format!(
                    "the tenon is {} high, taller than the jaws ({}): it stands on their floor and the step is {} above them",
                    inch(h),
                    inch(seat.jaw_height),
                    inch(h - seat.jaw_height)
                ),
            });
            (b.0[2], seat.jaw_height)
        }
        Some(h) => (b.0[2] + h - seat.jaw_height, h),
        // Joined in height too: the grip is what comes out of it. Parallels say the height
        // themselves.
        None => match u.joined.as_ref().filter(|j| !j.keep_grip && u.config.parallels.is_none()) {
            Some(j) => {
                let up = if j.point.floor { 0.0 } else { seat.jaw_height };
                let oz = j.at[2] + j.offset[1] - up;
                let grip = oz + seat.jaw_height - b.0[2];
                let miss = if grip <= 0.0 {
                    Some(JointMiss::Above { by: -grip })
                } else if grip > seat.jaw_height + FRAME_TOL {
                    Some(JointMiss::UnderFloor { by: grip - seat.jaw_height })
                } else {
                    None
                };
                findings.extend(miss.map(|miss| SetupFinding::JointMisses { fixture: id.to_string(), miss }));
                (oz, grip)
            }
            None => {
                match (u.config.grip, &u.config.parallels) {
                    // Held as deep as the jaws go above; a grip rounded to the shop's tenth is that deep.
                    (Some(asked), _) if asked > seat.jaw_height + HALF_TENTH => {
                        findings.push(SetupFinding::GripTooDeep { fixture: id.to_string(), grip: asked, max: seat.jaw_height });
                    }
                    (_, Some(p)) if grip <= 0.0 => {
                        findings.push(SetupFinding::ParallelsAboveJaws { fixture: id.to_string(), by: p.height - seat.jaw_height });
                    }
                    _ => {}
                }
                (b.0[2] - (seat.jaw_height - grip), grip)
            }
        },
    };
    // A gripper or dovetail set's own seat is the bite it was made for (a gripper's lip is
    // shallow on purpose): the fixture's least grip is for its plain jaws.
    let own_bite = set.is_some_and(|s| s.seat.is_some() && !s.grips.is_plain());
    if let Some(min) = def.min_grip.filter(|_| !own_bite) {
        if !(min.is_finite() && min >= 0.0) {
            return bad(format!("`{}`: the least grip must be a length of at least 0", id));
        }
        if grip > 0.0 && grip < min {
            findings.push(SetupFinding::GripTooShallow { fixture: id.to_string(), grip, min });
        }
    }
    // The seat's origin along the turned axes: x the stock's middle, y the fixed jaw side (`lo` is
    // along the slide, `sigma` times y; the middle line on a centering vise), z the floor of the
    // jaws.
    let origin = x_t * mx + y_t * (sigma * if centering { mid } else { lo + inset }) + z_t * oz;
    let target = Rigid3 { x: x_t, y: y_t, z: z_t, shift: origin };
    let fixture = s_local.inverse().then(&target);

    let (moving, fixed_jaw, opening) = match def.slide {
        None => (None, None, None),
        Some(sl) => {
            check_slide(u, &sl)?;
            let needed = match u.config.opening.typed() {
                None => hi - lo - 2.0 * inset,
                Some(mm) => typed_opening(id, &sl, mm)?,
            };
            // A typed opening must hold the stock: never narrower (the jaws inside it), never
            // wider by more than the clamp margin (nothing grips it). Below 0 the jaws are flipped
            // past closed: their grip is the programmer's, so nothing is said.
            if let Some(mm) = u.config.opening.typed()
                && mm >= 0.0
            {
                let width = hi - lo - 2.0 * inset;
                let too_narrow = mm < width - FRAME_TOL && (across.is_none() || solid);
                if too_narrow || mm > width + CLAMP_MARGIN {
                    findings.push(SetupFinding::OpeningNotOnStock { fixture: id.to_string(), opening: mm, stock: width });
                }
            }
            // Never limited (George, 2026-12-07: "lets not limit the vise opening"): the jaws open
            // as far as the stock needs; past the listed most it is a warning only.
            if needed > sl.open_max {
                findings.push(SetupFinding::OpeningOutOfRange { fixture: id.to_string(), needed, max: sl.open_max });
            }
            let used = needed;
            let (mv, fx) = jaw_moves(&sl, used, &fixture)?;
            (Some(mv), fx, Some(used))
        }
    };
    // Parallels: on the jaw floor, one against each jaw, as long as the stock along the jaws.
    let mut parallels = Vec::new();
    if let (None, Some(p)) = (on_step, &u.config.parallels) {
        // Flipped jaws (an opening below 0) leave the stock's own width between the parallels.
        let gap = opening.filter(|o| *o >= 0.0).unwrap_or(hi - lo - 2.0 * inset);
        // The fixed jaw's face along the slide.
        let face = if centering { mid - gap / 2.0 } else { lo + inset };
        if p.fixed_thickness + p.moving_thickness > gap {
            return bad(format!(
                "`{}`: the parallels ({} + {} mm thick) don't fit in the {gap} mm between the jaws",
                id, p.fixed_thickness, p.moving_thickness
            ));
        }
        // Along the jaws: the length given, else the jaws' width, else the stock's; centred on
        // the jaws (the seat's origin, at the stock's middle).
        let long = match (p.length, seat.jaw_width) {
            (Some(l), _) => l,
            (None, Some(w)) if w.is_finite() && w > 0.0 => w,
            (None, Some(_)) => return bad(format!("`{}`: the seat's jaw width must be a length above 0", id)),
            (None, None) => mx_hi - mx_lo,
        };
        let corner = |x: f64, s: f64, z: f64| x_t * x + s_dir * s + z_t * z;
        for (s0, s1) in [(face, face + p.fixed_thickness), (face + gap - p.moving_thickness, face + gap)] {
            let (a, c) = (corner(mx - long / 2.0, s0, oz), corner(mx + long / 2.0, s1, oz + p.height));
            parallels.push(([a.x.min(c.x), a.y.min(c.y), a.z.min(c.z)], [a.x.max(c.x), a.y.max(c.y), a.z.max(c.z)]));
        }
    }
    Ok(ByStock { fixture, moving, fixed_jaw, opening, grip, parallels })
}

/// The sides the jaws close on when a joint puts them at `line` across the jaws (the fixed jaw's
/// grip face, or the middle line of self-centering ones), with the stock from `lo` to `hi`, and
/// how they miss it. Self-centering jaws move together, so they close until the farther side
/// touches; the moving jaw of the others closes on the stock's far side.
fn held_across(line: f64, (lo, hi): (f64, f64), centering: bool, solid: bool) -> ((f64, f64), Option<JointMiss>) {
    if centering {
        let half = (hi - line).max(line - lo);
        let gap = 2.0 * half - (hi - lo);
        return ((line - half, line + half), (gap > CLAMP_MARGIN).then_some(JointMiss::OffJaw { by: gap }));
    }
    let miss = if line >= hi {
        Some(JointMiss::OffJaw { by: line - hi })
    } else if lo - line > CLAMP_MARGIN {
        Some(JointMiss::OffJaw { by: lo - line })
    } else if solid && line - lo > FRAME_TOL {
        Some(JointMiss::InStock { by: line - lo })
    } else {
        None
    };
    // Wholly past the stock: as wide open as the stock, so it is still drawn.
    ((line, if line >= hi { line + (hi - lo) } else { hi }), miss)
}

/// How far each jaw face stands inside the side of the stock it holds: the set's own grip faces'
/// set-back, and how far soft jaws cut to the part go into it.
pub(crate) fn inset_of(u: &FixtureUse, set: Option<&JawSet>) -> f64 {
    set.and_then(|s| s.grip_inset).unwrap_or(0.0) + u.config.cut.map_or(0.0, |c| c.into)
}

/// How far the foremost of each jaw stands inside the side of the stock it holds: as [`inset_of`],
/// but faces standing forward of the jaws' own are up against the stock, not clear of it.
pub(crate) fn inside_of(u: &FixtureUse, set: Option<&JawSet>) -> f64 {
    set.and_then(|s| s.grip_inset).unwrap_or(0.0).max(0.0) + u.config.cut.map_or(0.0, |c| c.into)
}

/// A joint's numbers: a point and offsets that can be used, and an end the jaws have.
fn check_joint(id: &str, j: &StockJoint) -> Result<(), PlaceError> {
    if j.at.iter().chain(&j.offset).chain(&j.across).any(|v| !v.is_finite() || v.abs() > crate::MAX_LENGTH) {
        return bad(format!("`{id}`: the place it is joined at must be lengths of at most {} mm", crate::MAX_LENGTH));
    }
    if !(-1..=1).contains(&j.point.end) {
        return bad(format!("`{id}`: the point it is joined by is -1, 0 or 1 along the jaws"));
    }
    Ok(())
}

/// The seat fixture `use_id` holds the stock in, and where it is in the setup's WCS as placed.
pub(crate) fn seat_now(workholding: &[FixtureUse], placement: &Placement, use_id: &str) -> Option<(solidcraft_cam_model::Seat, Rigid3)> {
    let u = workholding.iter().find(|u| u.use_id() == use_id)?;
    let placed = placement.fixtures.iter().find(|f| f.id == use_id)?;
    let set = |u: &FixtureUse| placed.jaw_set.as_ref().and_then(|n| u.def.jaw_sets.iter().find(|s| &s.name == n)).cloned();
    let u = reversed::as_turned(u, set(u).as_ref());
    let seat = set(&u).and_then(|s| s.seat).or(u.def.seat)?;
    let at = rigid(&seat.frame, "seat").ok()?.then(&rigid(&placed.frame, "place").ok()?);
    Some((seat, at))
}

/// The line fixture `use_id` slides on along its jaws, in the setup's WCS as it is placed: the
/// middle of the jaws' top, and the direction its joint's distance along them counts in.
#[must_use]
pub fn jaw_line(workholding: &[FixtureUse], placement: &Placement, use_id: &str) -> Option<([f64; 3], [f64; 3])> {
    let (seat, at) = seat_now(workholding, placement, use_id)?;
    let p = at.shift + at.z * seat.jaw_height;
    Some(([p.x, p.y, p.z], [at.x.x, at.x.y, at.x.z]))
}

/// A line from inside the stock toward what holds it ([`grip_lines`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GripLine {
    pub from: [f64; 3],
    pub toward: [f64; 3],
    /// Down to what the stock sits on, not across to a jaw.
    pub floor: bool,
}

/// Lines from inside the gripped band of the stock out to the jaws of fixture `use_id`, and down to
/// what the stock sits on beside each jaw, in the setup's WCS: what they meet first is what holds the
/// stock there. Empty for a fixture that holds none.
#[must_use]
pub fn grip_lines(workholding: &[FixtureUse], placement: &Placement, use_id: &str, stock: &StockBox) -> Vec<GripLine> {
    let grip = placement.fixtures.iter().find(|f| f.id == use_id).and_then(|f| f.grip).filter(|g| *g > 0.0);
    let (Some((seat, at)), Some(grip)) = (seat_now(workholding, placement, use_id), grip) else { return Vec::new() };
    let half = v3([(stock.1[0] - stock.0[0]) / 2.0, (stock.1[1] - stock.0[1]) / 2.0, 0.0]);
    let middle = v3([stock.0[0], stock.0[1], stock.0[2]]) + half;
    let reach = |d: Vec3| (d.x * half.x).abs() + (d.y * half.y).abs();
    let (long, deep) = (reach(at.x), reach(at.y));
    // Along the jaws from where they stand, no further than the stock and the jaws both go.
    let off = (at.shift - middle).dot(at.x).clamp(-long, long);
    let wide = seat.jaw_width.filter(|w| w.is_finite() && *w > 0.0).map_or(long, |w| (w / 2.0).min(long));
    let mut out = Vec::new();
    for along in [0.0, -0.7, 0.7] {
        let on = middle + at.x * (off + along * wide).clamp(-0.95 * long, 0.95 * long);
        for side in [1.0, -1.0] {
            let toward = at.y * side;
            let mut line = |from: Vec3, d: Vec3, floor| out.push(GripLine { from: [from.x, from.y, from.z], toward: [d.x, d.y, d.z], floor });
            for up in [0.2, 0.5, 0.8] {
                line(on + at.z * (up * grip), toward, false);
            }
            line(on + toward * (0.95 * deep) + at.z * (0.1 * grip), at.z * -1.0, true);
        }
    }
    out
}

/// A line toward what the numbers of a seat were measured on ([`seat_lines`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SeatLine {
    pub from: [f64; 3],
    pub toward: [f64; 3],
    /// Which bodies it looks at: those of the moving jaw, all but those, or (`None`) every one.
    pub moving: Option<bool>,
}

/// Lines from between the jaws of `seat` to their faces, from the floor to the jaws' top and from end to
/// end, just over their top in the middle, and down to what the stock sits on, in the fixture's own axes with the jaws as its model has
/// them. What they meet first is what the seat's numbers say, so a change of the metal that moves
/// none of it leaves them true. `inset`: how far the jaws' grip faces stand off the faces the opening is
/// measured at ([`JawSet::grip_inset`]).
///
/// # Errors
/// A seat whose frame is no frame.
pub fn seat_lines(seat: &Seat, slide: Option<&solidcraft_cam_model::Slide>, inset: f64) -> Result<Vec<SeatLine>, PlaceError> {
    let at = rigid(&seat.frame, "seat")?;
    let open = slide.map_or(0.0, |s| s.model_opening.max(0.0));
    // Toward the moving jaw, and how far from the seat's origin each jaw's face is that way.
    let across = match slide {
        Some(s) if v3(s.axis).dot(at.y) < 0.0 => at.y * -1.0,
        _ => at.y,
    };
    let fixed = if slide.is_some_and(|s| s.centering) { -open / 2.0 } else { 0.0 };
    let clear = inset.abs() + (open / 2.0).max(1.0);
    let high = seat.jaw_height.max(0.0);
    let ups = (1..STEPS_UP).map(|k| high * f64::from(k) / f64::from(STEPS_UP)).chain([0.01, high - 0.01]).filter(|up| *up > 0.0 && *up < high);
    let ups: Vec<f64> = ups.collect();
    let half = seat.jaw_width.filter(|w| w.is_finite() && *w > 0.0).map(|w| w / 2.0);
    let along: Vec<f64> = half.map_or_else(|| vec![0.0], |h| vec![0.0, -0.5 * h, 0.5 * h, 0.05 - h, h - 0.05]);
    let line = |from: Vec3, d: Vec3, moving| SeatLine { from: [from.x, from.y, from.z], toward: [d.x, d.y, d.z], moving };
    let mut out = Vec::new();
    for x in along {
        let on = at.shift + at.x * x;
        for (moving, face, toward) in [(false, fixed, across * -1.0), (true, fixed + open, across)] {
            // Without a slide both sides are of the fixture itself.
            let of = slide.is_some() && moving;
            let off = |far: f64| on + across * face - toward * far;
            out.extend(ups.iter().map(|up| line(off(clear) + at.z * *up, toward, Some(of))));
            if x == 0.0 && high > 0.0 {
                out.push(line(off(clear) + at.z * (high + 0.01), toward, Some(of)));
            }
            out.push(line(off(inset.abs() + 1.0) + at.z * (0.1 * high).max(1.0), at.z * -1.0, None));
        }
    }
    Ok(out)
}

/// How many steps [`seat_lines`] goes up a jaw in.
const STEPS_UP: u32 = 16;

/// How far along the line through `point` in the unit direction `along` the ray from `origin`
/// toward `direction` passes nearest it, mm. `None` when they run too near the same way to tell.
#[must_use]
pub fn along_line((point, along): ([f64; 3], [f64; 3]), origin: [f64; 3], direction: [f64; 3]) -> Option<f64> {
    let v = |a: [f64; 3]| Vec3::new(a[0], a[1], a[2]);
    let (a, d, w) = (v(along), v(direction), v(origin) - v(point));
    let (dd, ad) = (d.dot(d), a.dot(d));
    // The sine of the angle between them, squared, times `dd`.
    let apart = dd - ad * ad;
    let s = (w.dot(a) * dd - w.dot(d) * ad) / apart;
    (apart > 1e-4 * dd && s.is_finite()).then_some(s)
}

/// Every point of the jaws of fixture `use_id` it can be joined to the stock by, in the setup's WCS
/// as it is placed: the jaws' top and floor, each at the middle and both ends.
#[must_use]
pub fn jaw_points(workholding: &[FixtureUse], placement: &Placement, use_id: &str) -> Vec<(JawPoint, [f64; 3])> {
    let found = || {
        let (seat, at) = seat_now(workholding, placement, use_id)?;
        let half = seat.jaw_width.filter(|w| w.is_finite() && *w > 0.0).map(|w| w / 2.0);
        let ends: &[i8] = if half.is_some() { &[0, -1, 1] } else { &[0] };
        let mut out = Vec::new();
        for floor in [false, true] {
            for &end in ends {
                let p = at.shift + at.x * (f64::from(end) * half.unwrap_or(0.0)) + at.z * if floor { 0.0 } else { seat.jaw_height };
                out.push((JawPoint { end, floor }, [p.x, p.y, p.z]));
            }
        }
        Some(out)
    };
    found().unwrap_or_default()
}

/// A typed opening on slide `sl`: a length from 0 up, or on a centering vise from below 0 (the
/// jaws flipped past closed, George 2026-12-09) up.
fn typed_opening(id: &str, sl: &solidcraft_cam_model::Slide, mm: f64) -> Result<f64, PlaceError> {
    let least = if sl.centering { -crate::MAX_LENGTH } else { 0.0 };
    if mm.is_finite() && (least..=crate::MAX_LENGTH).contains(&mm) {
        return Ok(mm);
    }
    if sl.centering {
        bad(format!("`{id}`: the opening must be a length of at most {} mm either way", crate::MAX_LENGTH))
    } else {
        bad(format!("`{id}`: the opening must be a length from 0 to {} mm (only a centering vise's jaws go past closed)", crate::MAX_LENGTH))
    }
}

/// Where the moving jaw's bodies go at opening `used` on a fixture placed at `fixture`, and the
/// fixed jaw's when it moves too: on a centering vise each jaw takes half the change, the fixed
/// one against the slide's axis.
fn jaw_moves(sl: &solidcraft_cam_model::Slide, used: f64, fixture: &Rigid3) -> Result<(Rigid3, Option<Rigid3>), PlaceError> {
    let axis = unit3(sl.axis, "slide axis")?;
    let change = used - sl.model_opening;
    if !sl.centering {
        return Ok((Rigid3 { shift: axis * change, ..Rigid3::IDENTITY }.then(fixture), None));
    }
    let half = change / 2.0;
    let mv = Rigid3 { shift: axis * half, ..Rigid3::IDENTITY }.then(fixture);
    let fx = Rigid3 { shift: axis * -half, ..Rigid3::IDENTITY }.then(fixture);
    Ok((mv, Some(fx)))
}

/// The jaw set a fixture that holds the stock uses: the one named in its config; none when the
/// config says plain jaws; else, its dovetail set for a stock with a tenon (a dovetail fixture grips the tenon itself),
/// its gripper set when the config says gripper (a tenon wins over gripper), else none (the jaws
/// the model shows). A set picked so is named in a [`SetupFinding::JawSetPicked`]; one wanted
/// that the fixture lacks, or whose seat is missing or unusable (its bite is never guessed),
/// leaves the plain jaws and a [`SetupFinding::JawSetMissing`]. True with a set picked so.
fn pick_jaws<'a>(u: &'a FixtureUse, stock: &Stock, findings: &mut Vec<SetupFinding>) -> Result<(Option<&'a JawSet>, bool), PlaceError> {
    let tenon = stock.tenon().is_some();
    if u.config.jaw_set.is_some() || u.config.plain_jaws {
        let set = jaw_set(u)?;
        // One pair of jaws can be both gripper and dovetail, listed once for each: picked as the
        // gripper, dovetail stock is still held by its slants, not by its bottom corners.
        if let Some(twin) = set.filter(|_| tenon).and_then(|s| dovetail_of(&u.def, s)) {
            findings.push(SetupFinding::JawSetPicked { fixture: u.use_id().to_string(), set: twin.name.clone() });
            return Ok((Some(twin), true));
        }
        // Else jaws a person picked are never swapped: on dovetail stock what is wrong with them is said.
        let half = |s: &JawSet| crate::pair::mixes(&u.def, s).iter().any(|m| matches!(m, JawMix::DovetailOnOneSide | JawMix::DovetailsDiffer));
        if tenon && u.def.kind != FixtureKind::Dovetail && !set.is_some_and(|s| matches!(s.grips, JawGrip::Dovetail { .. }) || half(s)) {
            findings.push(SetupFinding::TenonDoesNotFit {
                fixture: u.use_id().to_string(),
                reason: "the jaws picked for it are not dovetail jaws".into(),
            });
        }
        return Ok((set, false));
    }
    let wanted = if tenon {
        if u.def.kind == FixtureKind::Dovetail {
            return Ok((None, false));
        }
        "dovetail"
    } else if u.config.gripper {
        "gripper"
    } else {
        return Ok((None, false));
    };
    let fits = |s: &&JawSet| match s.grips {
        JawGrip::Dovetail { .. } => tenon,
        JawGrip::Gripper => !tenon,
        JawGrip::Plain => false,
    };
    let mut why = String::new();
    for set in u.def.jaw_sets.iter().filter(|s| s.pair.is_none()).filter(fits) {
        match set.seat.as_ref().map(seat_in_band) {
            Some(Ok(())) => {
                findings.push(SetupFinding::JawSetPicked { fixture: u.use_id().to_string(), set: set.name.clone() });
                return Ok((Some(set), true));
            }
            Some(Err(e)) if why.is_empty() => why = format!("the {} jaws' {e}", set.name),
            None if why.is_empty() => why = format!("the {} jaws have no seat set", set.name),
            _ => {}
        }
    }
    findings.push(SetupFinding::JawSetMissing { fixture: u.use_id().to_string(), wanted: wanted.to_string(), why });
    Ok((None, false))
}

/// The dovetail entry of the very jaws `gripper` is: the same bodies of the same model.
#[must_use]
pub fn dovetail_of<'a>(def: &'a FixtureDef, gripper: &JawSet) -> Option<&'a JawSet> {
    let step = crate::pair::step_of(gripper);
    // A step cut in the vise's own jaws names no bodies: they are the fixture's own.
    if gripper.grips != JawGrip::Gripper || (step.is_none() && (gripper.pair.is_some() || gripper.fixed_bodies.is_empty())) {
        return None;
    }
    def.jaw_sets.iter().filter(|s| s.pair == gripper.pair && matches!(s.grips, JawGrip::Dovetail { .. })).find(|s| {
        let same = s.model == gripper.model && s.fixed_bodies == gripper.fixed_bodies && s.moving_bodies == gripper.moving_bodies;
        same && s.seat.as_ref().is_some_and(|seat| seat_in_band(seat).is_ok())
    })
}

/// A jaw set's seat can hold the stock: a square frame, and a bite (its jaw height) above 0 and
/// no longer than anything may be, so the stock sits on the jaws' floor and under their top,
/// never floating above them or sunk below.
fn seat_in_band(seat: &Seat) -> Result<(), String> {
    rigid(&seat.frame, "seat").map_err(|e| e.0)?;
    if !(seat.jaw_height.is_finite() && seat.jaw_height > 0.0 && seat.jaw_height <= crate::MAX_LENGTH) {
        return Err("seat's jaw height must be a length above 0".into());
    }
    if seat.jaw_width.is_some_and(|w| !(w.is_finite() && w > 0.0)) {
        return Err("seat's jaw width must be a length above 0".into());
    }
    Ok(())
}

/// Checks a tenon against a dovetail fixture's rule, adding a finding for each mismatch. True when
/// the tenon runs along the jaws, so they can meet it.
/// Checks a tenon against a dovetail fixture's rule, adding a finding for each mismatch.
fn tenon_fit(id: &str, t: &Tenon, rule: &DovetailRule, s_dir: Vec3, findings: &mut Vec<SetupFinding>) -> Result<bool, PlaceError> {
    let vals = [t.width, t.height, t.angle, rule.angle, rule.height, rule.width_min, rule.width_max];
    if !vals.iter().all(|v| v.is_finite()) || t.width <= 0.0 || t.height <= 0.0 || !(0.0..std::f64::consts::FRAC_PI_2).contains(&t.angle) {
        return bad(format!("`{id}`: the tenon's width and height must be above 0 and its angle from 0 up to a right angle"));
    }
    let mut miss = |reason: String| findings.push(SetupFinding::TenonDoesNotFit { fixture: id.to_owned(), reason });
    let along = match t.along {
        StockAxis::X => Vec3::X,
        StockAxis::Y => Vec3::Y,
    };
    let runs_along = along.dot(s_dir).abs() <= FRAME_TOL;
    if !runs_along {
        miss("the tenon runs across the jaws, not along them".into());
    }
    if t.width < rule.width_min || t.width > rule.width_max {
        miss(format!("the tenon is {} wide; the fixture grips {} to {}", inch(t.width), inch(rule.width_min), inch(rule.width_max)));
    }
    if (t.height - rule.height).abs() > TENON_HEIGHT_TOL {
        miss(format!("the tenon is {} high; the fixture's is {}", inch(t.height), inch(rule.height)));
    }
    if (t.angle - rule.angle).abs() > TENON_ANGLE_TOL {
        miss(format!("the tenon's flanks are at {:.2}°; the fixture's at {:.2}°", t.angle.to_degrees(), rule.angle.to_degrees()));
    }
    Ok(runs_along)
}

/// A slide's numbers are usable: finite, with the model's opening between 0 and the most.
fn check_slide(u: &FixtureUse, sl: &solidcraft_cam_model::Slide) -> Result<(), PlaceError> {
    if !(sl.open_max.is_finite() && sl.model_opening.is_finite() && sl.open_max > 0.0 && (0.0..=sl.open_max).contains(&sl.model_opening)) {
        return bad(format!("`{}`: the jaws' range must be finite, with the model's opening between 0 and the most", u.use_id()));
    }
    Ok(())
}

/// The seat a fixture is used with: its jaw set's, else its own.
fn seat_of(u: &FixtureUse) -> Result<Option<Seat>, PlaceError> {
    Ok(jaw_set(u)?.and_then(|s| s.seat).or(u.def.seat))
}

fn jaw_set(u: &FixtureUse) -> Result<Option<&JawSet>, PlaceError> {
    match &u.config.jaw_set {
        None => Ok(None),
        Some(name) => match u.def.jaw_sets.iter().find(|s| &s.name == name) {
            Some(s) => Ok(Some(s)),
            None => bad(format!("`{}` has no jaw set `{name}`", u.use_id())),
        },
    }
}

pub(crate) fn first_mount(def: &FixtureDef) -> &Frame {
    def.mounts.first().unwrap_or(&Frame::IDENTITY)
}

/// One joint point of a placed fixture: where a vise, clamp or riser can stand on it.
#[derive(Clone, Debug, PartialEq)]
pub struct Joint {
    /// The fixture it is on, by what the setup knows it by.
    pub on: String,
    /// Its place in the fixture's list, counted from 1 (`Mount::station`).
    pub station: u32,
    /// Where it is, in the WCS.
    pub frame: Frame,
    /// What stands on it.
    pub holds: Option<String>,
}

/// Every joint point of the fixtures `placement` placed, in `workholding`'s order.
#[must_use]
pub fn joints(workholding: &[FixtureUse], placement: &Placement) -> Vec<Joint> {
    let mut out = Vec::new();
    for u in workholding {
        let Some(at) = placement.fixtures.iter().find(|f| f.id == u.use_id()).and_then(|f| rigid(&f.frame, "place").ok()) else { continue };
        for (station, s) in (1u32..).zip(&u.def.stations) {
            let Ok(local) = rigid(s, "joint point") else { continue };
            let on_it = |o: &&FixtureUse| o.config.on.as_ref().is_some_and(|m| m.at.is_none() && m.fixture == u.use_id() && m.station == station);
            let holds = workholding.iter().find(on_it).map(|o| o.use_id().to_string());
            out.push(Joint { on: u.use_id().to_string(), station, frame: frame_of(&local.then(&at)), holds });
        }
    }
    out
}

/// The least and most of `dir · p` over the box (`dir` a unit vector).
pub(crate) fn extent(b: &StockBox, dir: Vec3) -> (f64, f64) {
    let mut lo = f64::INFINITY;
    let mut hi = f64::NEG_INFINITY;
    for i in 0..8 {
        let p =
            Vec3::new(if i & 1 == 0 { b.0[0] } else { b.1[0] }, if i & 2 == 0 { b.0[1] } else { b.1[1] }, if i & 4 == 0 { b.0[2] } else { b.1[2] });
        let d = dir.dot(p);
        lo = lo.min(d);
        hi = hi.max(d);
    }
    (lo, hi)
}

fn axis_vec(i: usize) -> Vec3 {
    if i == 0 { Vec3::X } else { Vec3::Y }
}

/// The stock's box in the WCS: a round stock's is its outer cylinder's; a body or an earlier
/// setup's result has only the box `given`, and none is an error.
///
/// # Errors
/// No box to be had, or one that is not finite or has no size.
pub fn stock_bounds(stock: &Stock, given: Option<StockBox>) -> Result<StockBox, PlaceError> {
    let b = match stock {
        Stock::Box { min, max, .. } => {
            let lo = [min[0].min(max[0]), min[1].min(max[1]), min[2].min(max[2])];
            let hi = [min[0].max(max[0]), min[1].max(max[1]), min[2].max(max[2])];
            (lo, hi)
        }
        Stock::Cylinder { center, radius, z_min, z_max } => {
            if !(radius.is_finite() && *radius > 0.0) {
                return bad("the stock's radius must be a length above 0");
            }
            ([center[0] - radius, center[1] - radius, z_min.min(*z_max)], [center[0] + radius, center[1] + radius, z_min.max(*z_max)])
        }
        // A tube's outline is its outer cylinder.
        Stock::Tube { center, outer_radius: radius, z_min, z_max, .. } => {
            if !(radius.is_finite() && *radius > 0.0) {
                return bad("the stock's radius must be a length above 0");
            }
            ([center[0] - radius, center[1] - radius, z_min.min(*z_max)], [center[0] + radius, center[1] + radius, z_min.max(*z_max)])
        }
        Stock::Body { .. } | Stock::FromSetup { .. } => match given {
            Some(b) => b,
            None => return bad("the stock is a body or an earlier setup's result: its box is needed to place the workholding"),
        },
    };
    if !b.0.iter().chain(b.1.iter()).all(|v| v.is_finite()) || (0..3).any(|k| b.1[k] - b.0[k] <= 0.0) {
        return bad("the stock's box must be finite and have a size along X, Y and Z");
    }
    Ok(b)
}

fn v3(a: [f64; 3]) -> Vec3 {
    Vec3::new(a[0], a[1], a[2])
}

fn unit3(a: [f64; 3], what: &str) -> Result<Vec3, PlaceError> {
    let v = v3(a);
    let l = v.len();
    if !(l.is_finite() && (l - 1.0).abs() <= FRAME_TOL) {
        return bad(format!("{what} must be a unit direction"));
    }
    Ok(v * (1.0 / l))
}

/// The motion that takes a frame's own coordinates to the frame's parent: refused unless its
/// origin is finite and its axes unit and square, within [`FRAME_TOL`]; then made exactly square.
pub fn rigid(f: &Frame, what: &str) -> Result<Rigid3, PlaceError> {
    let o = v3(f.origin);
    if !o.is_finite() {
        return bad(format!("the {what} frame's origin must be finite"));
    }
    let x = unit3(f.x_axis, &format!("the {what} frame's X axis"))?;
    let z = unit3(f.z_axis, &format!("the {what} frame's Z axis"))?;
    if x.dot(z).abs() > FRAME_TOL {
        return bad(format!("the {what} frame's X and Z axes must be square to each other"));
    }
    let Some(x) = (x - z * x.dot(z)).normalized() else { return bad(format!("the {what} frame's axes must be square")) };
    Ok(Rigid3 { x, y: z.cross(x), z, shift: o })
}

/// [`place`], with each vise of `runs` (use ids; the holding vise and unknown ones are passed
/// over) set up as the vise holding the stock is: its jaws closed on its own copy of the stock,
/// the same jaw set, grip and parallels, all where the vise stands on the table (its `at`). Each
/// is said in [`Placement::runs`] with the motion that takes the stock to its copy. Readers that
/// have a setup call [`place_setup`].
///
/// # Errors
/// As [`place`].
pub fn place_runs(workholding: &[FixtureUse], stock: &Stock, stock_box: Option<StockBox>, runs: &[String]) -> Result<Placement, PlaceError> {
    let mut p = place(workholding, stock, stock_box)?;
    let Some(holder) = solidcraft_cam_model::holding_use(workholding).map(|u| u.use_id().to_string()) else { return Ok(p) };
    let Some(held) = p.fixtures.iter().find(|f| f.id == holder).cloned() else { return Ok(p) };
    let from = rigid(&held.frame, "fixture")?.inverse();
    for id in runs {
        if *id == holder || p.runs.iter().any(|r| r.fixture == *id) {
            continue;
        }
        let Some(copy) = p.fixtures.iter_mut().find(|f| f.id == *id) else { continue };
        // The vise stands at its own place; what it holds is the holder's, moved there.
        let motion = from.then(&rigid(&copy.frame, "fixture")?);
        copy.opening = held.opening;
        copy.grip = held.grip;
        copy.jaw_set.clone_from(&held.jaw_set);
        let mut bodies = Vec::new();
        for b in p.bodies.iter().filter(|b| b.fixture == holder) {
            bodies.push(PlacedBody {
                fixture: id.clone(),
                body: b.body.clone(),
                frame: frame_of(&rigid(&b.frame, "body")?.then(&motion)),
                model: b.model.clone(),
            });
        }
        p.bodies.retain(|b| b.fixture != *id);
        p.bodies.extend(bodies);
        let mut parallels = Vec::new();
        for q in p.parallels.iter().filter(|q| q.fixture == holder) {
            let (min, max) = moved_box(q.min, q.max, &motion);
            parallels.push(PlacedParallel { fixture: id.clone(), min, max });
        }
        p.parallels.retain(|q| q.fixture != *id);
        p.parallels.extend(parallels);
        p.runs.push(PlacedRun { fixture: id.clone(), motion: frame_of(&motion) });
    }
    Ok(p)
}

/// The setup's workholding placed with every vise it runs in ([`place_runs`] for
/// [`solidcraft_cam_model::Setup::runs`]).
///
/// # Errors
/// As [`place`].
pub fn place_setup(setup: &solidcraft_cam_model::Setup, stock_box: Option<StockBox>) -> Result<Placement, PlaceError> {
    let runs: Vec<String> = setup.runs().into_iter().skip(1).map(|r| r.use_id).collect();
    place_runs(&setup.workholding, &setup.stock, stock_box, &runs)
}

/// The box around box `min`..`max` moved by `motion`.
fn moved_box(min: [f64; 3], max: [f64; 3], motion: &Rigid3) -> ([f64; 3], [f64; 3]) {
    let mut lo = [f64::INFINITY; 3];
    let mut hi = [f64::NEG_INFINITY; 3];
    for i in 0..8 {
        let c =
            Vec3::new(if i & 1 == 0 { min[0] } else { max[0] }, if i & 2 == 0 { min[1] } else { max[1] }, if i & 4 == 0 { min[2] } else { max[2] });
        let m = motion.point(c);
        for (k, v) in [m.x, m.y, m.z].into_iter().enumerate() {
            lo[k] = lo[k].min(v);
            hi[k] = hi[k].max(v);
        }
    }
    (lo, hi)
}

/// Where use `use_id`'s mount stands in the WCS in `placement` (made from `workholding`): the
/// `at` that puts a fixture of the same kind standing on the table just where this one is.
/// `None` when it is not in the workholding or not placed.
pub fn mount_place(workholding: &[FixtureUse], placement: &Placement, use_id: &str) -> Option<Frame> {
    let u = workholding.iter().find(|u| u.use_id() == use_id)?;
    let f = placement.fixtures.iter().find(|f| f.id == use_id)?;
    let m = rigid(first_mount(&u.def), "mount").ok()?;
    Some(frame_of(&m.then(&rigid(&f.frame, "fixture").ok()?)))
}

/// The fixture `use_id` stands on in the end: the riser under the plate under the vise, the one on
/// the machine's table. Itself when it stands on nothing; `None` when it is not in the workholding
/// or what it stands on goes round in a circle.
#[must_use]
pub fn bottom_of<'a>(workholding: &'a [FixtureUse], use_id: &str) -> Option<&'a FixtureUse> {
    let find = |id: &str| workholding.iter().find(|u| u.use_id() == id);
    let mut u = find(use_id)?;
    for _ in 0..workholding.len() {
        match &u.config.on {
            Some(on) => u = find(&on.fixture)?,
            None => return Some(u),
        }
    }
    None
}

/// The machine X, Y and Z of the WCS origin when `use_id`'s mount stands at `mount` in machine
/// coordinates (every rotary at zero). The WCS axes run with the machine's there, so only the
/// place is worked out, never a turn. `None` when that fixture is not placed, or a joint leaves it
/// tilted ([`crate::joint::tilts_table`]).
#[must_use]
pub fn offset_on_machine(workholding: &[FixtureUse], placement: &Placement, use_id: &str, mount: [f64; 3]) -> Option<[f64; 3]> {
    if crate::joint::tilts_table(workholding, placement).as_deref() == Some(use_id) {
        return None;
    }
    let at = mount_place(workholding, placement, use_id)?.origin;
    Some([mount[0] - at[0], mount[1] - at[1], mount[2] - at[2]])
}

/// The workholding with the stock moved into `holder` (a fixture with a seat standing idle on the
/// table, by use id), the table left as it stood: the fixture that held the stock stands idle
/// just where it was, and every fixture standing on the table keeps its place against the
/// others. Places are in the WCS, which goes with the stock, so each one is moved by the motion
/// that takes `holder`'s old place to the place the stock puts it. `stand_in` as for [`place`].
///
/// # Errors
/// `holder` is not in the workholding, has no seat or no place on the table, or either
/// workholding can't be placed.
pub fn hold_stock_in(workholding: &[FixtureUse], stock: &Stock, stand_in: Option<StockBox>, holder: &str) -> Result<Vec<FixtureUse>, PlaceError> {
    let bad = PlaceError;
    let new = workholding.iter().find(|u| u.use_id() == holder).ok_or_else(|| bad(format!("fixture {holder:?} is not in this setup")))?;
    if new.def.seat.is_none() {
        return Err(bad(format!("fixture {holder:?} has no seat to hold the stock")));
    }
    if new.at.is_none() && !new.idle {
        return Ok(workholding.to_vec());
    }
    let before = place(workholding, stock, stand_in)?;
    let was_at = mount_place(workholding, &before, holder).ok_or_else(|| bad(format!("fixture {holder:?} is not placed")))?;
    let old = solidcraft_cam_model::holding_use(workholding).map(|u| u.use_id().to_string());
    // Two vises on one riser: the riser stays under both, so the old holder just stands idle on it.
    // On two risers, the old holder's riser is what keeps its place on the table, and the new
    // holder's follows the stock.
    let under_new = root(workholding, holder).to_string();
    let under_old = old.as_deref().map(|o| root(workholding, o).to_string());
    let mut out = workholding.to_vec();
    for u in &mut out {
        let id = u.use_id().to_string();
        if id == under_new {
            // The stock carries it now, so it can't hang on the stock too.
            (u.at, u.joint) = (None, u.joint.take().filter(|j| j.to.is_none()));
        } else if under_old.as_ref() == Some(&id) {
            u.at = Some(mount_place(workholding, &before, &id).ok_or_else(|| bad(format!("fixture {id:?} is not placed")))?);
        }
        if id == holder {
            u.idle = false;
        } else if old.as_ref() == Some(&id) {
            // It holds nothing now, so nothing joins it to the stock.
            u.joined = None;
            u.idle = u.at.is_none() || u.idle;
        }
    }
    // The table keeps its direction under the machine: of the new holder's four turns, the one that
    // moves it without turning it. When none does, the stock stays where it was.
    let motion_of = |uses: &[FixtureUse]| -> Result<Rigid3, PlaceError> {
        let after = place(uses, stock, stand_in)?;
        let now_at = mount_place(uses, &after, holder).ok_or_else(|| bad(format!("fixture {holder:?} is not placed")))?;
        Ok(rigid(&was_at, "place")?.inverse().then(&rigid(&now_at, "place")?))
    };
    let mut motion = motion_of(&out)?;
    let still = Rigid3::IDENTITY;
    if motion.angle_to(&still) > AGREE_TOL {
        let turned = [QuarterTurn::R0, QuarterTurn::R90, QuarterTurn::R180, QuarterTurn::R270].into_iter().find_map(|turn| {
            let mut turned = out.clone();
            for u in turned.iter_mut().filter(|u| u.use_id() == holder) {
                u.config.turn = turn;
            }
            let moved = motion_of(&turned).ok()?;
            (moved.angle_to(&still) <= AGREE_TOL).then_some((turned, moved))
        });
        let Some(turned) = turned else {
            return Err(bad(format!("`{holder}` stands at an angle on the table, so the stock can't go in it without turning the table")));
        };
        (out, motion) = turned;
    }
    // (One joined to the part or stock goes with that.)
    for u in out.iter_mut().filter(|u| !u.is_on_part()) {
        if let Some(at) = &u.at {
            u.at = Some(frame_of(&rigid(at, "place")?.then(&motion)));
        }
    }
    Ok(out)
}

/// What fixture `id` stands on at the bottom of its stack (itself, when it stands on nothing).
fn root<'a>(workholding: &'a [FixtureUse], id: &'a str) -> &'a str {
    let mut at = id;
    // At most one step a fixture, so a loop ends.
    for _ in 0..workholding.len() {
        match workholding.iter().find(|u| u.use_id() == at).and_then(|u| u.config.on.as_ref()) {
            Some(m) => at = &m.fixture,
            None => break,
        }
    }
    at
}

/// A rigid motion as a frame: the image of the origin and the X and Z axes.
pub fn frame_of(r: &Rigid3) -> Frame {
    Frame { origin: [r.shift.x, r.shift.y, r.shift.z], x_axis: [r.x.x, r.x.y, r.x.z], z_axis: [r.z.x, r.z.y, r.z.z] }
}

/// A quarter turn about +Z.
pub fn turn_about_z(t: QuarterTurn) -> Rigid3 {
    let (c, s) = match t {
        QuarterTurn::R0 => (1.0, 0.0),
        QuarterTurn::R90 => (0.0, 1.0),
        QuarterTurn::R180 => (-1.0, 0.0),
        QuarterTurn::R270 => (0.0, -1.0),
    };
    Rigid3 { x: Vec3::new(c, s, 0.0), y: Vec3::new(-s, c, 0.0), z: Vec3::Z, shift: Vec3::ZERO }
}

fn agree(a: &Rigid3, b: &Rigid3) -> bool {
    a.shift.dist(b.shift) <= AGREE_TOL && a.angle_to(b) <= AGREE_TOL
}

/// A length in a finding's words, in inches (the shop works in inches; the finding carries text,
/// not numbers, so it is said once in the shop's unit), e.g. `0.0800"`.
pub(crate) fn inch(mm: f64) -> String {
    format!("{:.4}\"", mm / 25.4)
}

/// How far a flat face may lie from a joint point and still be the one it is on, mm.
const ON_FACE: f64 = 0.01;

/// Whether one of `faces` (a point on each and the way it faces) is flat across `at`: square to its
/// Z and through its origin. How far the face reaches is not looked at.
#[must_use]
pub fn on_a_flat_face(at: &Frame, faces: &[([f64; 3], [f64; 3])]) -> bool {
    let dot = |a: [f64; 3], b: [f64; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    faces.iter().any(|(point, normal)| {
        let to = [point[0] - at.origin[0], point[1] - at.origin[1], point[2] - at.origin[2]];
        dot(*normal, at.z_axis).abs() > 1.0 - 1e-9 && dot(to, at.z_axis).abs() < ON_FACE
    })
}
