//! Soft jaws as blanks of their own size, in place of a vise's hard jaws (George, 2026-12-31: "they
//! are usually thicker, and we should be able to change the size of them").
//!
//! A pair of blanks is one more [`JawSet`] of the setup's own copy of the fixture
//! ([`JawPair::blank`]), like a gripper step. Each blank bolts on where the vise's own jaw does: its
//! back and its bottom stand where that jaw's do. The set's inset and seat carry the size, so
//! everything that places and checks a jaw set reads it like any other.

use solidcraft_cam_model::{FixtureDef, Frame, JawBlank, JawGrip, JawPair, JawSet, OwnJaw, Seat};
use solidcraft_math::{Vec3, Vec3Geom};

use crate::pair::{NotCut, jaw_at, own_jaws_can_be_cut};
use crate::place::rigid;

/// A soft jaw's usual thickness, 1 in (George: "usually kind of 1 by 2"); the own jaw's when that is
/// thicker.
const THICK: f64 = 25.4;
/// Its height is the own jaw's, up to the next half inch of bar.
const HALF_INCH: f64 = 12.7;
/// How much of a jaw must reach in between the floor and the top for it to be one that grips, and
/// how near two faces are one, mm.
const REACH: f64 = 0.1;
const NAME: &str = "Soft blank";

/// A body of a jaw: its name, and from where to where it runs into the jaw from the jaw's face, up
/// from the vise's floor, and along the jaw from the seat.
pub type JawExtent = (String, [[f64; 2]; 3]);

/// The set of blanks on `def`, if it wears one by `set`.
#[must_use]
pub fn blanks_of(set: &JawSet) -> Option<&[JawBlank; 2]> {
    set.pair.as_ref().and_then(|p| p.blank.as_deref())
}

/// The hard jaw among `bodies`, all of one side: the largest that reaches the face stock is gripped
/// by (`grip`: how high the jaws are over the floor), with the screws in it. `None` when no body
/// stands there.
#[must_use]
pub fn own_jaw(bodies: &[JawExtent], grip: f64) -> Option<OwnJaw> {
    let area = |e: &[[f64; 2]; 3]| (e[1][1] - e[1][0]) * (e[2][1] - e[2][0]);
    let grips = |e: &[[f64; 2]; 3]| e[0][0] <= REACH && e[0][1] > REACH && e[1][0] < grip - REACH && e[1][1] > REACH;
    let (name, jaw) = bodies.iter().filter(|(_, e)| grips(e)).max_by(|a, b| area(&a.1).total_cmp(&area(&b.1)))?;
    let [[_, back], [bottom, top], [from, to]] = *jaw;
    let inside = |[lo, hi]: [f64; 2], [least, most]: [f64; 2]| lo >= least - REACH && hi <= most + REACH;
    // A screw goes through the jaw into what is behind it, which itself starts at the jaw's back.
    let screw = |(n, e): &&JawExtent| n != name && e[0][0] < back - REACH && inside(e[1], jaw[1]) && inside(e[2], jaw[2]);
    let mut takes = vec![name.clone()];
    takes.extend(bodies.iter().filter(screw).map(|(n, _)| n.clone()));
    Some(OwnJaw { back, bottom, height: top - bottom, width: to - from, middle: f64::midpoint(from, to), takes })
}

/// `blank` with what nobody typed filled in by the usual size for the jaw it goes in place of.
fn sized(blank: &JawBlank) -> JawBlank {
    let mut out = blank.clone();
    let Some(own) = &blank.own else { return out };
    let or = |typed: f64, usual: f64| if typed > 0.0 { typed } else { usual };
    out.thickness = or(blank.thickness, own.back.max(THICK));
    out.height = or(blank.height, ((own.height - REACH) / HALF_INCH).ceil() * HALF_INCH);
    out.width = or(blank.width, own.width);
    out
}

/// The jaw set that puts `blanks` (the fixed side's, the moving side's) on `def`.
///
/// # Errors
/// Why `def` can't have soft blanks.
pub fn blank_set(def: &FixtureDef, blanks: &[JawBlank; 2]) -> Result<JawSet, NotCut> {
    own_jaws_can_be_cut(def)?;
    let (seat, slide) = (def.seat.ok_or(NotCut::NoSeat)?, def.slide.ok_or(NotCut::NoSeat)?);
    let at = rigid(&seat.frame, "seat").map_err(|_| NotCut::NoSeat)?;
    let blanks = [sized(&blanks[0]), sized(&blanks[1])];
    let mut set = JawSet {
        name: std::iter::once(NAME.to_string())
            .chain((2..).map(|k| format!("{NAME} {k}")))
            .find(|n| !def.jaw_sets.iter().any(|j| j.pair.is_none() && &j.name == n))
            .unwrap_or_default(),
        fixed_bodies: Vec::new(),
        moving_bodies: Vec::new(),
        seat: Some(seat),
        grips: JawGrip::Plain,
        model: None,
        frame: None,
        replaces: Vec::new(),
        grip_inset: None,
        pair: None,
    };
    if let [JawBlank { own: Some(a), .. }, JawBlank { own: Some(b), .. }] = &blanks {
        // How far each blank's face stands in front of the own jaw's, and its top over the floor.
        let ahead = [blanks[0].thickness - a.back, blanks[1].thickness - b.back];
        let tops = [blanks[0].height + a.bottom, blanks[1].height + b.bottom];
        let axis = Vec3::new(slide.axis[0], slide.axis[1], slide.axis[2]);
        // As a pick of two different jaws: the middle inset, the seat half the difference along.
        let o = at.shift + axis * ((ahead[0] - ahead[1]) / 2.0);
        let (jaw_height, inset) = (tops[0].min(tops[1]), -f64::midpoint(ahead[0], ahead[1]));
        if jaw_height <= REACH {
            return Err(NotCut::UnderFloor);
        }
        set.seat =
            Some(Seat { frame: Frame { origin: [o.x, o.y, o.z], ..seat.frame }, jaw_height, jaw_width: Some(blanks[0].width.min(blanks[1].width)) });
        set.grip_inset = (inset != 0.0).then_some(inset);
    }
    set.pair = Some(JawPair { blank: Some(Box::new(blanks)), ..JawPair::default() });
    Ok(set)
}

/// Puts `blanks` on `def` in place of any pick it had: the jaw set to name for them.
///
/// # Errors
/// Why `def` can't have soft blanks; it is as it was.
pub fn fit_blanks(def: &mut FixtureDef, blanks: &[JawBlank; 2]) -> Result<String, NotCut> {
    let set = blank_set(def, blanks)?;
    let name = set.name.clone();
    def.jaw_sets.retain(|j| j.pair.is_none());
    def.jaw_sets.push(set);
    Ok(name)
}

/// The way into the fixed or the `moving` jaw of `def` from the stock, up, and along the jaw; and
/// the point on the jaw's face over the seat, all in the fixture's model as it is drawn.
#[must_use]
pub fn face_of(def: &FixtureDef, moving: bool) -> Option<(Vec3, [Vec3; 3])> {
    let (seat, slide) = (rigid(&def.seat?.frame, "seat").ok()?, def.slide?);
    let axis = Vec3::new(slide.axis[0], slide.axis[1], slide.axis[2]);
    let into = if moving { axis } else { -axis };
    Some((seat.shift + axis * jaw_at(&slide, moving), [into, seat.z, into.cross(seat.z)]))
}

/// The block that stands for the fixed or the `moving` jaw of `def` with `set` on: its corner, and
/// its three edges as vectors, square to each other; in the fixture's model as it is drawn.
#[must_use]
pub fn block(def: &FixtureDef, set: &JawSet, moving: bool) -> Option<(Vec3, [Vec3; 3])> {
    let blank = &blanks_of(set)?[usize::from(moving)];
    let own = blank.own.as_ref()?;
    let (face, [into, up, along]) = face_of(def, moving)?;
    let corner = face + into * (own.back - blank.thickness) + up * own.bottom + along * (own.middle - blank.width / 2.0);
    let solid = [blank.thickness, blank.height, blank.width].iter().all(|v| v.is_finite() && *v > 0.0);
    solid.then_some((corner, [into * blank.thickness, up * blank.height, along * blank.width]))
}

/// What is left off the front lower corner of the fixed or the `moving` blank of `set`: how far back
/// from its face, and how high. A hard jaw can stand down in a slot of the vise's bed; what of the
/// blank reaches out in front of that jaw stands on the bed.
#[must_use]
pub fn off_the_bed(set: &JawSet, moving: bool) -> Option<[f64; 2]> {
    let blank = &blanks_of(set)?[usize::from(moving)];
    let own = blank.own.as_ref()?;
    let (ahead, down) = (blank.thickness - own.back, -own.bottom);
    (ahead > 0.0 && down > 0.0).then_some([ahead, down])
}

/// The blanks of `set` for the setup sheet, both units.
#[must_use]
pub fn blank_words(set: &JawSet) -> Option<String> {
    let [a, b] = blanks_of(set)?;
    let one = |j: &JawBlank| {
        let both = |mm: f64| format!("{:.3}\" [{mm:.2}]", mm / 25.4);
        format!("{} thick x {} tall x {} wide", both(j.thickness), both(j.height), both(j.width))
    };
    let (a, b) = (one(a), one(b));
    Some(if a == b { format!("soft blanks {a}") } else { format!("soft blanks: fixed jaw {a}, moving jaw {b}") })
}
