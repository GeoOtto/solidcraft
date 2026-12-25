//! The places on a vise a setup's zero goes on, worked out from the vise itself (George,
//! 2026-12-07: a fixed jaw face, the vise's surface and its center). A library need not name them:
//! where they are is in its seat, its slide and the jaws fitted. A pick names one by its id
//! ([`VisePlace::id`]) where it would name one of the library's own datums.

use solidcraft_cam_model::{FixtureDef, FixtureUse};
use solidcraft_math::Vec3Geom;

use crate::place::{Placement, rigid, seat_now};

/// A place on a vise, each a plane.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VisePlace {
    /// The floor of the jaws, whatever jaws are fitted.
    Bed,
    /// The face of the fixed jaw the stock is against.
    FixedJaw,
    /// The middle of the jaws' width.
    Width,
    /// Self-centering jaws: the middle between them.
    Between,
    /// The top of the jaws.
    JawTop,
}

/// Where a place is, in the setup's WCS.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlaneAt {
    /// The middle of the jaws' width, in the plane.
    pub point: [f64; 3],
    /// Unit. Up for the bed and the jaw top, along the jaws for the width, across them for the
    /// others.
    pub normal: [f64; 3],
}

impl VisePlace {
    pub const ALL: [Self; 5] = [Self::Bed, Self::FixedJaw, Self::Width, Self::Between, Self::JawTop];

    /// What a zero pick knows it by. No library datum is meant by one of these.
    #[must_use]
    pub fn id(self) -> &'static str {
        match self {
            Self::Bed => "vise:bed",
            Self::FixedJaw => "vise:fixed_jaw",
            Self::Width => "vise:width",
            Self::Between => "vise:between",
            Self::JawTop => "vise:jaw_top",
        }
    }

    #[must_use]
    pub fn of_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.id() == id)
    }

    /// Whether `def` has it.
    #[must_use]
    pub fn is_on(self, def: &FixtureDef) -> bool {
        let seated = def.seat.is_some() || def.jaw_sets.iter().any(|s| s.seat.is_some());
        let centering = |c: bool| def.slide.is_some_and(|s| s.centering == c);
        seated
            && match self {
                Self::FixedJaw => centering(false),
                Self::Between => centering(true),
                Self::Bed | Self::Width | Self::JawTop => def.slide.is_some(),
            }
    }

    /// Whether it makes up the vise's zero with the others that do: one place for each axis.
    #[must_use]
    pub fn sets_zero(self) -> bool {
        self != Self::JawTop
    }
}

/// The places `def` has.
#[must_use]
pub fn places_of(def: &FixtureDef) -> Vec<VisePlace> {
    VisePlace::ALL.into_iter().filter(|p| p.is_on(def)).collect()
}

/// Where `place` of fixture `use_id` is in `placement`, made from `workholding`. `None` for a
/// fixture that doesn't have it or isn't there.
#[must_use]
pub fn at(workholding: &[FixtureUse], placement: &Placement, use_id: &str, place: VisePlace) -> Option<PlaneAt> {
    let u = workholding.iter().find(|u| u.use_id() == use_id)?;
    let placed = placement.fixtures.iter().find(|f| f.id == use_id)?;
    if !place.is_on(&u.def) {
        return None;
    }
    let (seat, now) = seat_now(workholding, placement, use_id)?;
    let axis = u.def.slide?.axis;
    let (point, normal) = match place {
        // The vise's own floor: a jaw set's seat is where that set holds the stock.
        VisePlace::Bed => {
            let floor = u.def.seat.unwrap_or(seat);
            let floor = rigid(&floor.frame, "seat").ok()?.then(&rigid(&placed.frame, "place").ok()?);
            (floor.shift, floor.z)
        }
        VisePlace::JawTop => (now.shift + now.z * seat.jaw_height, now.z),
        VisePlace::Width => (now.shift, now.x),
        VisePlace::Between => (now.shift, now.y),
        VisePlace::FixedJaw => {
            let set = placed.jaw_set.as_ref().and_then(|n| u.def.jaw_sets.iter().find(|s| &s.name == n));
            let opens = rigid(&placed.frame, "place").ok()?.vector(solidcraft_math::Vec3::new(axis[0], axis[1], axis[2]));
            // The set's grip faces stand back from the jaw faces the seat is on.
            let back = set.and_then(|s| s.grip_inset).unwrap_or(0.0);
            (now.shift - opens * back, now.y)
        }
    };
    (point.is_finite() && normal.is_finite()).then(|| PlaneAt { point: [point.x, point.y, point.z], normal: [normal.x, normal.y, normal.z] })
}
