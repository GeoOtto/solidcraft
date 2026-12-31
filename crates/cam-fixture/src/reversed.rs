//! Jaws turned end for end: taken off, turned half round on their own bolts and put back, for a
//! part wider than the vise opens (George, 2026-12-24). Both jaws or either one. On a vise whose
//! jaws are bolted on from the side, as a Kurt's are, a jaw goes to the outside of what it is
//! bolted to instead (George, 2026-12-30): also a half turn, about the middle of that.
//!
//! [`turn_of`] reads off one jaw's flat faces and holes how it turns: the line in the middle of its
//! bolts and pins, its old back that now faces the stock, and how high that is.
//! [`as_turned`] then gives the fixture as it stands with its jaws turned: its seat, and an
//! opening counted between the faces that hold now, so every reader goes on as before.

use std::borrow::Cow;

use solidcraft_cam_model::{DatumKind, FixtureDatum, FixtureDef, FixtureUse, JawSet, JawTurn, PartRole, QuarterTurn, Seat, SetupFinding, Slide};
use solidcraft_math::{Rigid3, Vec3, Vec3Geom};

use crate::edit::{FlatFace, HoleAxis, SQUARE_TOL_DEG};
use crate::place::rigid;

/// How near its partner each bolt and pin hole must come after the half turn, mm: well under the
/// play of a bolt in its hole.
pub const HOLE_TOL: f64 = 0.1;
/// How far under the top of the jaws a face must reach to be one that grips, mm.
const REACH: f64 = 0.1;
/// How far from a flat face a bolt hole may start and still come out at it, mm: a broken edge.
const MOUTH: f64 = 2.0;
/// Two faces whose tops are this near are equally high, mm.
const LEVEL: f64 = 0.05;

/// A round upright hole or stud of a jaw: its axis and the corners of its face.
#[derive(Clone, Debug)]
pub struct JawHole {
    pub axis: HoleAxis,
    pub corners: Vec<[f64; 3]>,
}

/// One body of a jaw as the kernel read it, in the fixture model's frame.
#[derive(Clone, Debug)]
pub struct JawBody {
    pub name: String,
    pub flats: Vec<FlatFace>,
    /// Its holes and studs, whichever way they run.
    pub holes: Vec<JawHole>,
}

fn v(a: [f64; 3]) -> Vec3 {
    Vec3::new(a[0], a[1], a[2])
}

/// The least and most of `points` along `d`.
fn span(points: &[[f64; 3]], d: Vec3) -> Option<(f64, f64)> {
    points.iter().map(|p| v(*p).dot(d)).fold(None, |s, x| Some(s.map_or((x, x), |(a, b): (f64, f64)| (a.min(x), b.max(x)))))
}

/// A face that can grip: how far along the way it faces it stands, and from where to where up.
#[derive(Clone, Copy)]
struct Wall {
    at: f64,
    low: f64,
    high: f64,
    long: f64,
}

/// The highest wall of `body` that faces `out` and reaches in between `from` and `to` up along
/// `up`; of walls as high as each other, the largest.
fn wall(body: &JawBody, out: Vec3, up: Vec3, (from, to): (f64, f64)) -> Option<Wall> {
    let near_one = 1.0 - (SQUARE_TOL_DEG / 90.0) * (SQUARE_TOL_DEG / 90.0);
    let along = out.cross(up);
    let walls = body.flats.iter().filter(|f| v(f.normal).dot(out) >= near_one).filter_map(|f| {
        let (low, high) = span(&f.corners, up)?;
        let (a, b) = span(&f.corners, along)?;
        (low < to - REACH && high > from + REACH).then_some(Wall { at: v(f.point).dot(out), low, high, long: b - a })
    });
    let walls: Vec<Wall> = walls.collect();
    let top = walls.iter().map(|w| w.high.min(to)).fold(f64::NEG_INFINITY, f64::max);
    let area = |w: &Wall| w.long * (w.high - w.low);
    walls.into_iter().filter(|w| w.high.min(to) >= top - LEVEL).max_by(|a, b| area(a).total_cmp(&area(b)))
}

/// The middle of `body`'s bolt and pin holes, seen from above: the upright ones that come out at
/// its underside. `None` when a half turn about it does not bring every hole onto another.
fn bolt_middle(body: &JawBody, up: Vec3) -> Option<Vec3> {
    let flat = |p: Vec3| p - up * p.dot(up);
    let corners: Vec<[f64; 3]> = body.flats.iter().flat_map(|f| f.corners.iter().copied()).collect();
    let (under, _) = span(&corners, up)?;
    let mut holes: Vec<Vec3> = Vec::new();
    for h in &body.holes {
        let axis = v(h.axis.axis);
        let upright = axis.cross(up).len() <= axis.len() * SQUARE_TOL_DEG / 90.0;
        let Some((low, _)) = span(&h.corners, up).filter(|_| upright) else { continue };
        let at = flat(v(h.axis.origin));
        if low <= under + REACH && !holes.iter().any(|o| (*o - at).len() <= HOLE_TOL) {
            holes.push(at);
        }
    }
    // One hole holds no direction: a jaw on one bolt turns any way, and has no back.
    if holes.len() < 2 {
        return None;
    }
    let middle = holes.iter().fold(Vec3::ZERO, |sum, h| sum + *h) / holes.len() as f64;
    let partner = |h: &Vec3| holes.iter().any(|o| (middle * 2.0 - *h - *o).len() <= HOLE_TOL);
    holes.iter().all(partner).then_some(middle)
}

/// How a jaw of `bodies` (the jaw, its nut, whatever moves with it) turns end for end, or goes to
/// the outside of what it is bolted to: another of `bodies`, or for a jaw version of its own one of
/// `on`, the fixture's. `seat` is where the stock sits in this jaw version, `out` the way the jaw
/// faces the stock, along the slide.
///
/// # Errors
/// The model doesn't show it: no flat face grips the stock, the jaw has no bolts from below or they
/// don't line up after a half turn, there are no bolt holes on the outside for it either, or
/// nothing flat on its back would grip.
pub fn turn_of(bodies: &[JawBody], on: &[JawBody], seat: &Seat, out: [f64; 3]) -> Result<JawTurn, String> {
    let frame = rigid(&seat.frame, "seat").map_err(|e| e.0)?;
    let (up, out) = (frame.z, v(out));
    if (out.len() - 1.0).abs() > crate::place::FRAME_TOL || out.dot(up).abs() > crate::place::FRAME_TOL {
        return Err("the slide does not run square to the seat".into());
    }
    let floor = frame.shift.dot(up);
    let band = (floor, floor + seat.jaw_height);
    let front: Vec<(&JawBody, Wall)> = bodies.iter().filter_map(|b| Some((b, wall(b, out, up, band)?))).collect();
    let top = front.iter().map(|(_, w)| w.high.min(band.1)).fold(f64::NEG_INFINITY, f64::max);
    let foremost = front.into_iter().filter(|(_, w)| w.high.min(band.1) >= top - LEVEL).max_by(|a, b| a.1.at.total_cmp(&b.1.at));
    let (jaw, grip) = foremost.ok_or("no flat face of the jaw grips the stock")?;
    let Some(about) = bolt_middle(jaw, up) else {
        let others: Vec<&JawBody> = bodies.iter().filter(|b| !std::ptr::eq(*b, jaw)).chain(on).collect();
        return to_outside(jaw, &grip, &others, up, out, band);
    };
    let back = wall(jaw, -out, up, band).ok_or_else(|| format!("the back of {:?} has no flat face to grip with", jaw.name))?;
    let line = about.dot(out);
    // The back stands `back.at` along the other way: turned, that far along `out` from the line.
    let turned = line + (back.at + line);
    // The stock's square corner goes down to where the wall starts, never into what is under it.
    let rise = if back.low > grip.low + REACH { (back.low - floor).max(0.0) } else { 0.0 };
    Ok(JawTurn { bodies: vec![jaw.name.clone()], about: [about.x, about.y, about.z], back: grip.at - turned, rise, outside: None })
}

/// The bolts through `jaw` that run along `out` and come out at its back, at `back` along `out`:
/// where each is as the stock sees it, and how far its widest round reaches from there.
fn side_bolts(jaw: &JawBody, out: Vec3, back: f64) -> Vec<(Vec3, f64)> {
    let mut bolts: Vec<(Vec3, f64, bool)> = Vec::new();
    for h in &jaw.holes {
        let (Some(at), Some((low, _))) = (seen_along(h, out), span(&h.corners, out)) else { continue };
        let wide = h.corners.iter().map(|c| (across(v(*c), out) - at).len()).fold(0.0, f64::max);
        let through = low <= back + MOUTH;
        match bolts.iter_mut().find(|(b, ..)| (*b - at).len() <= HOLE_TOL) {
            Some(b) => (b.1, b.2) = (b.1.max(wide), b.2 || through),
            None => bolts.push((at, wide, through)),
        }
    }
    bolts.into_iter().filter(|(.., through)| *through).map(|(at, wide, _)| (at, wide)).collect()
}

/// `p` less what it is along `out`.
fn across(p: Vec3, out: Vec3) -> Vec3 {
    p - out * p.dot(out)
}

/// Where the hole `h` is, looking along `out`; `None` when it runs another way.
fn seen_along(h: &JawHole, out: Vec3) -> Option<Vec3> {
    let axis = v(h.axis.axis);
    (axis.cross(out).len() <= axis.len() * SQUARE_TOL_DEG / 90.0).then(|| across(v(h.axis.origin), out))
}

/// How `jaw`, gripping with `grip`, goes from the inside to the outside of the one of `others` it is
/// bolted to from the side: its back stays against it, on the same bolts' holes over there, and
/// holds the stock by what stands above it. The stock then sits on top of that body.
fn to_outside(jaw: &JawBody, grip: &Wall, others: &[&JawBody], up: Vec3, out: Vec3, band: (f64, f64)) -> Result<JawTurn, String> {
    let none = || format!("{:?} has no bolt holes that line up again after a half turn, nor any on the outside of what it is bolted to", jaw.name);
    let back = wall(jaw, -out, up, band).ok_or_else(none)?;
    let inside = -back.at;
    let bolts = side_bolts(jaw, out, inside);
    if bolts.len() < 2 {
        return Err(none());
    }
    // Turned to face back, the jaw's holes must meet the same bolts.
    let middle = bolts.iter().fold(Vec3::ZERO, |sum, (b, _)| sum + *b) / bolts.len() as f64;
    let mirrored = |b: Vec3| b - (across(b - middle, up)) * 2.0;
    if !bolts.iter().all(|(b, _)| bolts.iter().any(|(o, _)| (mirrored(*b) - *o).len() <= HOLE_TOL)) {
        return Err(none());
    }
    let near_one = 1.0 - (SQUARE_TOL_DEG / 90.0) * (SQUARE_TOL_DEG / 90.0);
    let faces =
        |b: &JawBody, way: Vec3| -> Vec<f64> { b.flats.iter().filter(|f| v(f.normal).dot(way) >= near_one).map(|f| v(f.point).dot(out)).collect() };
    let comes_out = |b: &JawBody, at: f64| {
        bolts.iter().all(|(bolt, _)| {
            b.holes.iter().any(|h| {
                seen_along(h, out).is_some_and(|p| (p - *bolt).len() <= HOLE_TOL)
                    && span(&h.corners, out).is_some_and(|(low, _)| low >= at - REACH && low <= at + MOUTH)
            })
        })
    };
    let holder = others.iter().find_map(|b| {
        let holds = faces(b, out).iter().any(|at| (at - inside).abs() <= HOLE_TOL);
        let outer = faces(b, -out).into_iter().filter(|at| *at < inside - REACH && comes_out(b, *at)).fold(f64::INFINITY, f64::min);
        (holds && outer.is_finite()).then_some((*b, outer))
    });
    let (holder, outer) = holder.ok_or_else(none)?;
    let corners: Vec<[f64; 3]> = holder.flats.iter().flat_map(|f| f.corners.iter().copied()).collect();
    let (_, top) = span(&corners, up).ok_or_else(none)?;
    if back.high.min(band.1) <= top.max(back.low) + REACH {
        return Err(format!("{:?} doesn't stand above what it is bolted to, so on the outside it holds nothing", jaw.name));
    }
    // Its screws go with it: they lie in its bolt holes and reach into it.
    let screw = |b: &&&JawBody| {
        let corners: Vec<[f64; 3]> = b.flats.iter().flat_map(|f| f.corners.iter().copied()).collect();
        let reaches = span(&corners, out).is_some_and(|(low, high)| high > inside + REACH && low < grip.at);
        reaches && bolts.iter().any(|(at, wide)| corners.iter().all(|c| (across(v(*c), out) - *at).len() <= wide + REACH))
    };
    let screws = others.iter().filter(screw).map(|b| b.name.clone());
    let about = across(middle, up) + out * ((inside + outer) / 2.0);
    Ok(JawTurn {
        bodies: std::iter::once(jaw.name.clone()).chain(screws).collect(),
        about: [about.x, about.y, about.z],
        back: grip.at - outer,
        rise: (top.max(back.low) - band.0).max(0.0),
        outside: Some(grip.at - inside),
    })
}

/// The half turn about the line along `up` through `about`.
fn half_turn(about: Vec3, up: Vec3) -> Rigid3 {
    let turned = |d: Vec3| up * (2.0 * up.dot(d)) - d;
    let r = Rigid3 { x: turned(Vec3::X), y: turned(Vec3::Y), z: turned(Vec3::Z), shift: Vec3::ZERO };
    Rigid3 { shift: about - r.vector(about), ..r }
}

/// The turns of `u`'s fixed and moving jaws with `set` fitted (`None`: the jaws its model shows).
fn turns<'a>(u: &'a FixtureUse, set: Option<&JawSet>) -> [Option<&'a JawTurn>; 2] {
    u.config.reversed.as_ref().map_or([None, None], |r| r.of(set.map(|s| s.name.as_str())))
}

/// Whether the numbers of a turn can be used.
pub(crate) fn usable(t: &JawTurn) -> bool {
    let lengths = [t.back, t.rise, t.outside.unwrap_or(0.0)];
    t.about.iter().chain(&lengths).all(|x| x.is_finite() && x.abs() <= crate::MAX_LENGTH) && t.rise >= 0.0
}

/// How much higher than on the seat as made the stock sits with `u`'s jaws turned, `set` fitted.
#[must_use]
pub fn rise(u: &FixtureUse, set: Option<&JawSet>) -> f64 {
    moved(u, set).map_or(0.0, |(seat, _)| set.and_then(|s| s.seat).or(u.def.seat).map_or(0.0, |was| was.jaw_height - seat.jaw_height))
}

/// The seat and slide of `u` with `set` fitted and its jaws turned as its setup says; `None` when
/// none of them is.
fn moved(u: &FixtureUse, set: Option<&JawSet>) -> Option<(Seat, Slide)> {
    let [fixed, moving] = turns(u, set).map(|t| t.filter(|t| usable(t)));
    let (seat, slide) = (set.and_then(|s| s.seat).or(u.def.seat)?, u.def.slide?);
    if fixed.is_none() && moving.is_none() {
        return None;
    }
    let back = |t: Option<&JawTurn>| t.map_or(0.0, |t| t.back);
    let (f, m) = (back(fixed), back(moving));
    let rise = [fixed, moving].into_iter().flatten().fold(0.0_f64, |r, t| r.max(t.rise));
    let frame = rigid(&seat.frame, "seat").ok()?;
    // The seat is on the middle line between the faces that hold now, or on the fixed jaw's.
    let along = if slide.centering { (m - f) / 2.0 } else { -f };
    let at = frame.shift + v(slide.axis) * along + frame.z * rise;
    let height = seat.jaw_height - rise;
    let model_opening = slide.model_opening + f + m;
    // Turned so far that nothing is left to hold with: as drawn, and said ([`not_turned`]).
    if height <= 0.0 || model_opening < 0.0 {
        return None;
    }
    let seat = Seat { frame: solidcraft_cam_model::Frame { origin: [at.x, at.y, at.z], ..seat.frame }, jaw_height: height, ..seat };
    Some((seat, Slide { model_opening, open_max: slide.open_max + f + m, ..slide }))
}

/// `u` as it stands with `set` fitted and its jaws turned: its seat where the stock sits now, and
/// its opening between the faces that hold now. The jaws themselves turn by [`body_turn`].
#[must_use]
pub fn as_turned<'a>(u: &'a FixtureUse, set: Option<&JawSet>) -> Cow<'a, FixtureUse> {
    let Some((seat, slide)) = moved(u, set) else { return Cow::Borrowed(u) };
    let mut now = u.clone();
    now.def.slide = Some(slide);
    let own = set.filter(|s| s.seat.is_some()).and_then(|s| now.def.jaw_sets.iter_mut().find(|j| j.name == s.name));
    match own {
        Some(j) => j.seat = Some(seat),
        None => now.def.seat = Some(seat),
    }
    Cow::Owned(now)
}

/// The turn of body `name` of `u`'s fixed (`false`) or moving jaw, in the fixture model's frame
/// before the jaw slides: `None` for a body that stays as it is drawn.
#[must_use]
pub fn body_turn(u: &FixtureUse, set: Option<&JawSet>, moving: bool, name: &str) -> Option<Rigid3> {
    let turn = turns(u, set)[usize::from(moving)].filter(|t| t.bodies.iter().any(|b| b == name))?;
    moved(u, set)?;
    let up = rigid(&set.and_then(|s| s.seat).or(u.def.seat)?.frame, "seat").ok()?.z;
    Some(half_turn(v(turn.about), up))
}

/// What to say when `u`'s setup turns a jaw that can't be: it is drawn as it is made.
#[must_use]
pub fn not_turned(u: &FixtureUse, set: Option<&JawSet>) -> Option<SetupFinding> {
    let r = u.config.reversed.as_ref()?;
    let [fixed, moving] = turns(u, set);
    let missing = (r.fixed && fixed.is_none()) || (r.moving && moving.is_none()) || ((r.fixed || r.moving) && moved(u, set).is_none());
    missing.then(|| SetupFinding::JawsNotReversed { fixture: u.use_id().to_string() })
}

/// Which jaw ("fixed", "moving") of `u` carries `datum` off when it is turned end for end: the face
/// it names is at the back now, or at the jaw's other end, and another face holds the stock. `None`
/// for one that is still where its name says: on a jaw as made, on the vise itself, or on top of a
/// jaw.
#[must_use]
pub fn turned_away(u: &FixtureUse, datum: &FixtureDatum) -> Option<&'static str> {
    let (r, slide) = (u.config.reversed.as_ref()?, u.def.slide?);
    let fixed = r.fixed && r.turns.iter().any(|t| t.fixed.is_some());
    let moving = r.moving && r.turns.iter().any(|t| t.moving.is_some());
    let own = rigid(&datum.frame, "datum").ok()?;
    let mut seats = u.def.seat.iter().chain(u.def.jaw_sets.iter().filter_map(|s| s.seat.as_ref())).filter_map(|s| rigid(&s.frame, "seat").ok());
    let square = 1.0 - (SQUARE_TOL_DEG / 90.0) * (SQUARE_TOL_DEG / 90.0);
    let along = |d: Vec3| own.z.dot(d).abs() >= square;
    if datum.moves_with_jaw || datum.on_fixed_jaw {
        let top = datum.kind == DatumKind::Plane && seats.next().is_some_and(|s| along(s.z));
        let (turned, which) = if datum.moves_with_jaw { (moving, "moving") } else { (fixed, "fixed") };
        return (turned && !top).then_some(which);
    }
    // Named with the vise, on the face of a fixed jaw that stands still: only what it says along
    // the slide goes with the jaw. On a centering vise the middle stays the middle.
    let axis = v(slide.axis);
    let says = match datum.kind {
        DatumKind::Plane => own.z.dot(axis).abs() > 1.0 - square,
        DatumKind::Axis => !along(axis),
        DatumKind::Point => true,
    };
    let on_face = seats.any(|s| (own.shift - s.shift).dot(axis).abs() <= HOLE_TOL);
    (fixed && !slide.centering && says && on_face).then_some("fixed")
}

/// The bodies of the jaw across from `body`, when `body` is on a jaw of `u` that is turned end for
/// end with `set` fitted; `None` for any other body.
#[must_use]
pub fn across_from<'a>(u: &'a FixtureUse, set: Option<&'a JawSet>, body: &str) -> Option<Vec<&'a str>> {
    let moving = [false, true].into_iter().find(|m| body_turn(u, set, *m, body).is_some())?;
    let role = if moving { PartRole::FixedJaw } else { PartRole::MovingJaw };
    let own = u.def.parts.iter().filter(|p| p.role == role).flat_map(|p| &p.bodies);
    let fitted = set.map(|s| if moving { &s.fixed_bodies } else { &s.moving_bodies });
    Some(own.chain(fitted.into_iter().flatten()).map(String::as_str).collect())
}

/// Whether a wall facing `outward` on a jaw in the middle at `here` looks away from the jaw across
/// from it, in the middle at `across`: the stock is not on that side. A wall on the jaw's end does
/// not.
#[must_use]
pub fn looks_away(outward: [f64; 3], here: [f64; 3], across: [f64; 3]) -> bool {
    let (out, way) = (v(outward), v(across) - v(here));
    out.dot(way) < -0.5 * out.length() * way.length()
}

/// The least the jaws close to: 0 as they are made, more once turned. A jaw on the outside leaves
/// its own thickness free on the inside.
#[must_use]
pub fn least_opening(u: &FixtureUse, set: Option<&JawSet>) -> f64 {
    let back = turns(u, set).into_iter().flatten().filter(|t| usable(t)).map(|t| t.back - t.outside.unwrap_or(0.0)).sum::<f64>();
    if moved(u, set).is_some() { back.max(0.0) } else { 0.0 }
}

/// Which way each jaw of a vise turned `turn` in its setup stands from the stock, as the axes name
/// it: the fixed jaw's side and the moving jaw's ("-Y" and "+Y").
#[must_use]
pub fn sides(def: &FixtureDef, turn: QuarterTurn) -> Option<[&'static str; 2]> {
    let (seat, slide) = (def.seat.or_else(|| def.jaw_sets.iter().find_map(|s| s.seat))?, def.slide?);
    let local = rigid(&seat.frame, "seat").ok()?.inverse().vector(v(slide.axis));
    let d = crate::place::turn_about_z(turn).vector(local);
    let names = if d.x.abs() > d.y.abs() { ["-X", "+X"] } else { ["-Y", "+Y"] };
    Some(if d.x + d.y > 0.0 { names } else { [names[1], names[0]] })
}

/// Which jaws of `u` are turned end for end, for the setup sheet: "both jaws reversed" or "-Y jaw
/// reversed", or of a vise whose jaws go to the outside "both jaws on the outside". `None` when they
/// are all as made.
#[must_use]
pub fn words(u: &FixtureUse, set: Option<&JawSet>) -> Option<String> {
    let [fixed, moving] = turns(u, set);
    moved(u, set)?;
    let how = |t: Option<&JawTurn>| if t.is_some_and(|t| t.outside.is_some()) { "on the outside" } else { "reversed" };
    let [a, b] = sides(&u.def, u.config.turn)?;
    Some(match (fixed, moving) {
        (Some(_), Some(_)) if how(fixed) == how(moving) => format!("both jaws {}", how(fixed)),
        (Some(_), Some(_)) => format!("{a} jaw {}, {b} jaw {}", how(fixed), how(moving)),
        (Some(_), None) => format!("{a} jaw {}", how(fixed)),
        _ => format!("{b} jaw {}", how(moving)),
    })
}
