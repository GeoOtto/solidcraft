//! Two different jaws on one vise, picked one by one (George, 2026-12-30: "you put in the vice,
//! and then you can pick the 2 vice jaws").
//!
//! A pick is one more [`JawSet`] of the setup's own copy of the fixture ([`JawSet::pair`]), made
//! of the jaw sets it already has: everything that places, draws and checks reads it by its name
//! like any other. The library never holds one.

use std::borrow::Cow;

use solidcraft_cam_model::{DovetailRule, FixtureDef, FixtureUse, Frame, JawGrip, JawMix, JawPair, JawSet, PartRole, Seat};
use solidcraft_math::{Rigid3, Vec3, Vec3Geom};

use crate::place::{FRAME_TOL, TENON_ANGLE_TOL, TENON_HEIGHT_TOL, rigid};

/// Floors this near each other are one floor, mm.
const LEVEL: f64 = 0.01;

/// One jaw of the pick: the set it is from (`None`: the jaw the model shows) and where stock sits
/// in that set.
struct Side<'a> {
    set: Option<&'a JawSet>,
    seat: Seat,
    at: Rigid3,
}

impl<'a> Side<'a> {
    fn of(def: &'a FixtureDef, name: Option<&str>) -> Option<Side<'a>> {
        let set = match name {
            None => None,
            Some(n) => Some(def.jaw_sets.iter().find(|j| j.pair.is_none() && j.name == n)?),
        };
        let seat = set.and_then(|s| s.seat).or(def.seat)?;
        Some(Side { set, seat, at: rigid(&seat.frame, "seat").ok()? })
    }

    fn grips(&self) -> JawGrip {
        self.set.map(|s| s.grips).unwrap_or_default()
    }

    fn inset(&self) -> f64 {
        self.set.and_then(|s| s.grip_inset).unwrap_or(0.0)
    }

    /// From its floor to its top, along `up`.
    fn band(&self, up: Vec3) -> (f64, f64) {
        let floor = self.at.shift.dot(up);
        (floor, floor + self.seat.jaw_height)
    }
}

/// What a pick of these two is called, as the setup sheet says it.
fn called(fixed: Option<&str>, moving: Option<&str>) -> String {
    let one = |n: Option<&str>| n.unwrap_or("Own jaw").to_string();
    format!("{} / {}", one(fixed), one(moving))
}

fn same_dovetail(a: &DovetailRule, b: &DovetailRule) -> bool {
    (a.angle - b.angle).abs() <= TENON_ANGLE_TOL && (a.height - b.height).abs() <= TENON_HEIGHT_TOL
}

/// The bodies of `def` that `set` takes the place of on its fixed or its moving side; one on
/// neither jaw counts for both.
fn replaced(def: &FixtureDef, set: Option<&JawSet>, moving: bool) -> Vec<String> {
    let other = if moving { PartRole::FixedJaw } else { PartRole::MovingJaw };
    let across = |b: &String| def.parts.iter().any(|p| p.role == other && p.bodies.contains(b));
    set.map(|s| s.replaces.iter().filter(|b| !across(b)).cloned().collect()).unwrap_or_default()
}

/// The fixed jaw of jaw set `fixed` and the moving jaw of jaw set `moving` on `def`, as one set
/// (`None`: the jaw its model shows). `None` when they are the same set, when `def` has no such
/// set or no moving jaw, or when the two sets' seats don't stand the same way round.
///
/// The set's inset is the middle of the two jaws' own, and its seat stands half the difference
/// along the slide: each jaw then meets the stock with its own face, and every reader goes on
/// counting one inset a side.
#[must_use]
pub fn pair(def: &FixtureDef, fixed: Option<&str>, moving: Option<&str>) -> Option<JawSet> {
    let slide = def.slide?;
    if fixed == moving {
        return None;
    }
    let (f, m) = (Side::of(def, fixed)?, Side::of(def, moving)?);
    let near = |a: Vec3, b: Vec3| (a - b).len() <= FRAME_TOL;
    if !(near(f.at.x, m.at.x) && near(f.at.z, m.at.z)) {
        return None;
    }
    let up = f.at.z;
    let ((f_floor, f_top), (m_floor, m_top)) = (f.band(up), m.band(up));
    let floor = f_floor.max(m_floor);
    // Nothing between them to hold by: as high as the one that is there, and said ([`mixes`]).
    let top = if f_top.min(m_top) - floor > LEVEL { f_top.min(m_top) } else { f_top.max(m_top) };
    let along = Vec3::new(slide.axis[0], slide.axis[1], slide.axis[2]) * ((m.inset() - f.inset()) / 2.0);
    let at = f.at.shift + up * (floor - f_floor) + along;
    let widths = [f.seat.jaw_width, m.seat.jaw_width].into_iter().flatten().reduce(f64::min);
    let grips = match (f.grips(), m.grips()) {
        (JawGrip::Gripper, JawGrip::Gripper) => JawGrip::Gripper,
        (JawGrip::Dovetail { rule }, JawGrip::Dovetail { rule: other }) if same_dovetail(&rule, &other) => JawGrip::Dovetail { rule },
        _ => JawGrip::Plain,
    };
    let of_model = |role: PartRole| def.parts.iter().filter(move |p| p.role == role).flat_map(|p| p.bodies.iter().cloned()).collect::<Vec<_>>();
    // The jaw the model shows stays one of the fixture's own parts: it is not named here.
    let mut replaces = replaced(def, f.set, false);
    replaces.extend(replaced(def, m.set, true).into_iter().filter(|b| !replaces.contains(b)).collect::<Vec<_>>());
    // Of the bodies on neither jaw, those the other side's own jaw still stands on stay.
    let kept: Vec<String> = [(f.set, PartRole::FixedJaw), (m.set, PartRole::MovingJaw)]
        .into_iter()
        .filter(|(s, _)| s.is_none())
        .flat_map(|(_, role)| of_model(role))
        .collect();
    replaces.retain(|b| !kept.contains(b));
    let inset = (f.inset() + m.inset()) / 2.0;
    Some(JawSet {
        name: called(fixed, moving),
        fixed_bodies: f.set.map(|s| s.fixed_bodies.clone()).unwrap_or_default(),
        moving_bodies: m.set.map(|s| s.moving_bodies.clone()).unwrap_or_default(),
        seat: Some(Seat { frame: Frame { origin: [at.x, at.y, at.z], ..f.seat.frame }, jaw_height: top - floor, jaw_width: widths }),
        grips,
        model: f.set.and_then(|s| s.model.clone()),
        frame: f.set.and_then(|s| s.frame),
        replaces,
        grip_inset: (inset != 0.0).then_some(inset),
        pair: Some(JawPair {
            fixed: fixed.map(str::to_string),
            moving: moving.map(str::to_string),
            moving_model: m.set.and_then(|s| s.model.clone()),
            moving_frame: m.set.and_then(|s| s.frame),
        }),
    })
}

/// What to say of the two jaws of `set` on `def`; nothing for a set that is no pick of two.
#[must_use]
pub fn mixes(def: &FixtureDef, set: &JawSet) -> Vec<JawMix> {
    let Some(p) = &set.pair else { return Vec::new() };
    let (Some(f), Some(m)) = (Side::of(def, p.fixed.as_deref()), Side::of(def, p.moving.as_deref())) else { return Vec::new() };
    let mut out = Vec::new();
    match (f.grips(), m.grips()) {
        (JawGrip::Dovetail { rule }, JawGrip::Dovetail { rule: other }) => {
            if !same_dovetail(&rule, &other) {
                out.push(JawMix::DovetailsDiffer);
            }
        }
        (JawGrip::Dovetail { .. }, _) | (_, JawGrip::Dovetail { .. }) => out.push(JawMix::DovetailOnOneSide),
        (JawGrip::Gripper, JawGrip::Plain) | (JawGrip::Plain, JawGrip::Gripper) => out.push(JawMix::LipOnOneSide),
        _ => {}
    }
    let ((f_floor, f_top), (m_floor, m_top)) = (f.band(f.at.z), m.band(f.at.z));
    let lip = out.contains(&JawMix::LipOnOneSide);
    if f_top.min(m_top) - f_floor.max(m_floor) <= LEVEL {
        out.push(JawMix::NoneHeld);
    } else if !lip && (f_floor - m_floor).abs() > LEVEL {
        out.push(JawMix::Floors { by: (f_floor - m_floor).abs() });
    }
    out
}

/// `set` as sets each drawn in one file: itself, or a pick of two as its fixed side and its moving
/// side, each with what it takes the place of. A side that is the model's own jaw is left out.
#[must_use]
pub fn halves(def: &FixtureDef, set: &JawSet) -> Vec<JawSet> {
    let Some(p) = &set.pair else { return vec![set.clone()] };
    let half = |moving: bool| {
        let (from, (model, frame)) = (if moving { &p.moving } else { &p.fixed }, set.drawn_in(moving));
        let own = def.jaw_sets.iter().find(|j| j.pair.is_none() && Some(&j.name) == from.as_ref());
        JawSet {
            name: from.clone().unwrap_or_default(),
            fixed_bodies: if moving { Vec::new() } else { set.fixed_bodies.clone() },
            moving_bodies: if moving { set.moving_bodies.clone() } else { Vec::new() },
            model: model.cloned(),
            frame: frame.copied(),
            replaces: replaced(def, own, moving),
            pair: None,
            ..own.unwrap_or(set).clone()
        }
    };
    let mut out = Vec::new();
    for (from, moving) in [(&p.fixed, false), (&p.moving, true)] {
        if from.is_some() {
            out.push(half(moving));
        }
    }
    out
}

/// `def` as a library holds it: without a setup's own picks of two jaws.
#[must_use]
pub fn without_picks(def: &FixtureDef) -> Cow<'_, FixtureDef> {
    if def.jaw_sets.iter().all(|j| j.pair.is_none()) {
        return Cow::Borrowed(def);
    }
    let jaw_sets = def.jaw_sets.iter().filter(|j| j.pair.is_none()).cloned().collect();
    Cow::Owned(FixtureDef { jaw_sets, ..def.clone() })
}

/// Fits jaw `fixed` on the fixed side and `moving` on the moving side of `def` (`None`: the jaw the
/// model shows): the jaw set to name for it, itself `None` for the model's own jaws on both. `None`,
/// with `def` as it was, when they can't go on together.
pub fn fit(def: &mut FixtureDef, fixed: Option<&str>, moving: Option<&str>) -> Option<Option<String>> {
    let name = match fixed {
        Some(n) if fixed == moving => Some(def.jaw_sets.iter().find(|j| j.pair.is_none() && j.name == n)?.name.clone()),
        None if moving.is_none() => None,
        _ => {
            let set = pair(def, fixed, moving)?;
            let name = set.name.clone();
            def.jaw_sets.retain(|j| j.pair.is_none());
            def.jaw_sets.push(set);
            return Some(Some(name));
        }
    };
    def.jaw_sets.retain(|j| j.pair.is_none());
    Some(name)
}

/// The fixed and the moving jaw that jaw set `name` of `def` puts on.
#[must_use]
pub fn sides_of<'a>(def: &'a FixtureDef, name: Option<&'a str>) -> [Option<&'a str>; 2] {
    let set = name.and_then(|n| def.jaw_sets.iter().find(|j| j.name == n));
    set.and_then(|s| s.pair.as_ref()).map_or([name; 2], |p| [p.fixed.as_deref(), p.moving.as_deref()])
}

/// Fits the jaws on `u`, as [`fit`]; false when they can't go on together.
pub fn put_on(u: &mut FixtureUse, fixed: Option<&str>, moving: Option<&str>) -> bool {
    let Some(name) = fit(&mut u.def, fixed, moving) else { return false };
    u.config.plain_jaws = name.is_none();
    u.config.jaw_set = name;
    true
}

/// The jaws the setup of `u` names, the fixed one and the moving one; `None` when it leaves the
/// pick to the stock.
#[must_use]
pub fn picked(u: &FixtureUse) -> Option<[Option<&str>; 2]> {
    (u.config.plain_jaws || u.config.jaw_set.is_some()).then(|| sides_of(&u.def, u.config.jaw_set.as_deref()))
}

/// Which jaw goes on which side, for the setup sheet: "-Y jaw: Gripper, +Y jaw: its own". `None` for
/// a set that is no pick of two.
#[must_use]
pub fn words(u: &FixtureUse, set: &JawSet) -> Option<String> {
    let p = set.pair.as_ref()?;
    let [a, b] = crate::reversed::sides(&u.def, u.config.turn)?;
    let name = |n: &Option<String>| n.clone().unwrap_or_else(|| "its own".into());
    Some(format!("{a} jaw: {}, {b} jaw: {}", name(&p.fixed), name(&p.moving)))
}
