//! What holds the stock, for choosing values: how high the jaw tops are, which two sides the jaws
//! press on and which two are open, how deep the bite is.
//!
//! It helps choose values and is never the check: a toolpath keeps off the fixtures' own bodies,
//! and a step, a stop or a tall jaw plate can stand higher than the jaw faces named here. No
//! answer never means "free all round" ([`StockHolding::none`] says why there is none).
//!
//! One long part held in two or three vises is held by all of them: every fixture whose jaws are
//! closed on the stock's sides is in [`StockHolding::holds`], the ones standing on a place of their
//! own as well as the one the stock places.

use solidcraft_cam_model::{FixtureUse, Frame, JawGrip, Opening, QuarterTurn, SetupFinding, Stock, StockAxis, holding_use};
use solidcraft_math::{Rigid3, Vec3, Vec3Geom};

use crate::place::{CLAMP_MARGIN, FRAME_TOL, Placement, StockBox, extent, frame_of, inch, rigid, stock_bounds};

/// How far the jaws' real top may be from the library's typed jaw height, and two vises' jaw tops
/// from each other, before it is said: 0.1 mm (.004 in).
pub const JAW_TOP_TOL: f64 = 0.1;

/// The least bar under the part that is there to hold it by, mm (.060 in, a gripper's bite): less
/// is what the first side leaves to face off, and the jaws hold the part itself.
pub const BAR_TO_HOLD: f64 = 1.524;

/// The bar left under the part to hold it by, mm: from the bottom of `stock` up to the bottom of
/// `part`, both boxes in the setup's WCS. `None` when it is less than [`BAR_TO_HOLD`].
#[must_use]
pub fn bar_under(stock: &StockBox, part: &StockBox) -> Option<f64> {
    let bar = part.0[2] - stock.0[2];
    (bar.is_finite() && bar >= BAR_TO_HOLD - FRAME_TOL).then_some(bar)
}

/// The box the vises of `workholding` close on, for a stock an earlier setup left, of which only
/// the box round all of it (`bar`) is known: the `part`'s sides and bottom in it when the vise that
/// holds it closes on the part ([`Opening::ToPart`]), or is opened by a typed length less than the
/// bar is wide, which can only be meant for the part. Both boxes in the setup's WCS.
#[must_use]
pub fn on_the_part(workholding: &[FixtureUse], bar: StockBox, part: &StockBox) -> StockBox {
    let Some(u) = holding_use(workholding) else { return bar };
    // The jaws close along Y, a quarter turned along X.
    let k = usize::from(matches!(u.config.turn, QuarterTurn::R0 | QuarterTurn::R180));
    let on_part = match u.config.opening {
        Opening::ToPart => true,
        Opening::ToStock => false,
        Opening::Value { mm } => mm >= 0.0 && mm < bar.1[k] - bar.0[k] - JAW_TOP_TOL,
    };
    if !on_part {
        return bar;
    }
    let (min, max) = bar;
    let held = (
        std::array::from_fn(|i| min[i].max(part.0[i])),
        [max[0].min(part.1[0]), max[1].min(part.1[1]), max[2]],
    );
    // A part outside the bar, or one that can't be measured, holds nothing.
    if (0..3).all(|i| held.1[i] - held.0[i] > FRAME_TOL) { held } else { bar }
}

/// Jaws closed on the stock.
#[derive(Clone, Debug, PartialEq)]
pub struct JawHold {
    /// The fixture, by its use's id.
    pub fixture: String,
    /// The jaw set fitted; `None` for the jaws the model shows.
    pub jaw_set: Option<String>,
    /// What the jaws grip: plain stock, square stock in gripper lips, or a dovetail tenon.
    pub grips: JawGrip,
    /// Soft jaws cut to the part.
    pub cut_to_part: bool,
    /// Middle between the two gripping faces, at the top of the jaw faces by the library's jaw
    /// height. X along the jaws, Y from the fixed jaw to the moving one, Z up out of the vise.
    pub frame: Frame,
    /// How much higher than `frame`'s origin the jaws of the model really stand, mm; 0 when they
    /// don't, or when the model wasn't read.
    pub rise: f64,
    /// Between the two faces that touch the stock, along Y, mm.
    pub width: f64,
    /// Between the two jaw faces, mm: less than `width` when gripper lips or soft jaws bite in.
    pub between: f64,
    /// Along X, centered, mm. `None`: never measured, so the jaws may stick out past the stock.
    pub jaw_width: Option<f64>,
    /// How far the stock's bottom is below the jaw tops, mm.
    pub grip: f64,
    /// From the jaw tops down to the vise's bed, mm.
    pub to_bed: f64,
}

/// Something to say about the answer, or why there is none. Its text is short enough to stand
/// under a box as it is.
#[derive(Clone, Debug, PartialEq)]
pub enum HoldNote {
    /// The setup has no fixture.
    NothingModelled,
    /// It has fixtures, and none with jaws on the stock (clamps, a plate, a modelled fixture).
    NoJaws,
    /// The fixtures can't be placed.
    NotPlaced(String),
    /// The jaws are not closed on the stock's sides, or the stock lies under the jaws' bed.
    NotTouching { fixture: String },
    /// The stock's bottom is at the jaw tops or above them.
    NoBite { fixture: String },
    /// Placed by the stock another one holds already, so it stands where it really is not.
    SamePlace { fixture: String, first: String },
    /// The vises don't hold the same two sides.
    SidesDiffer,
    /// The vises' jaw tops are at different heights; the highest is given.
    TopsDiffer,
    /// The jaws stand `by` higher in the model than the library's jaw height; the model's is given.
    ModelHigher { fixture: String, by: f64 },
    /// The library's jaw height is `by` higher than the jaws in the model; the library's is given.
    TypedHigher { fixture: String, by: f64 },
    /// The jaws' model couldn't be measured: the library's jaw height alone.
    TypedOnly { fixture: String, why: String },
    /// The jaws are flipped past closed: where they touch is taken from the stock.
    Flipped { fixture: String },
}

impl std::fmt::Display for HoldNote {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NothingModelled => f.write_str("No fixture in this setup"),
            Self::NoJaws => f.write_str("No jaws hold the stock"),
            Self::NotPlaced(why) => write!(f, "The fixtures could not be placed: {why}"),
            Self::NotTouching { fixture } => write!(f, "{fixture} is not closed on the stock"),
            Self::NoBite { fixture } => write!(f, "The stock sits above the jaws of {fixture}"),
            Self::SamePlace { fixture, first } => write!(f, "{fixture} and {first} claim this stock at the same spot: give {fixture} its own place"),
            Self::SidesDiffer => f.write_str("The vises hold different sides"),
            Self::TopsDiffer => f.write_str("Jaw tops at different heights: the highest is used"),
            Self::ModelHigher { fixture, by } => write!(f, "{fixture}: jaws {} taller in the model than in the library, model used", inch(*by)),
            Self::TypedHigher { fixture, by } => write!(f, "{fixture}: jaws {} taller in the library than in the model, library used", inch(*by)),
            Self::TypedOnly { fixture, why } => write!(f, "{fixture}: jaw height from the library only, {why}"),
            Self::Flipped { fixture } => write!(f, "{fixture}: jaws flipped past closed"),
        }
    }
}

/// What a vise's jaws stand above.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JawsOver {
    Stock,
    Part,
    /// The part's bottom, with bar under it to hold by and stock to cut off its sides: the tool
    /// meets the jaws before the outside is done.
    PartBottom,
    /// The part's bottom, with next to no bar under it and stock still to cut off its sides: the
    /// jaws hold the part itself, and what they cover is left for another setup.
    PartSides,
}

/// A vise whose jaw tops stand higher than what it holds, or than the bottom of a part it should
/// be holding by the bar under it.
#[derive(Clone, Debug, PartialEq)]
pub struct JawsAbove {
    /// The fixture, by its use's id.
    pub fixture: String,
    pub over: JawsOver,
    /// How much higher, mm.
    pub by: f64,
}

/// What holds the stock.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StockHolding {
    /// The jaws closed on the stock, in the order of the setup's workholding.
    pub holds: Vec<JawHold>,
    /// Why there is no answer: set exactly when `holds` is empty. Never "free all round".
    pub none: Option<HoldNote>,
    /// The answer stands, but these are to be said beside it.
    pub cautions: Vec<HoldNote>,
}

/// What holds the stock in `placement` (made by [`crate::place()`] from the same `workholding`,
/// `stock` and `stock_box`), in the setup's WCS, the jaw tops by the library's jaw heights.
#[must_use]
pub fn stock_holding(workholding: &[FixtureUse], stock: &Stock, stock_box: Option<StockBox>, placement: &Placement) -> StockHolding {
    let mut out = StockHolding::default();
    if workholding.is_empty() {
        out.none = Some(HoldNote::NothingModelled);
        return out;
    }
    let bounds = match stock_bounds(stock, stock_box) {
        Ok(b) => b,
        Err(e) => {
            out.none = Some(HoldNote::NotPlaced(e.to_string()));
            return out;
        }
    };
    let mut missed = Vec::new();
    for u in workholding {
        let id = u.use_id();
        let same = placement.findings.iter().find_map(|f| match f {
            SetupFinding::StockHeldTwice { fixture, first } if fixture == id => Some(first.clone()),
            _ => None,
        });
        if let Some(first) = same {
            missed.push(HoldNote::SamePlace { fixture: id.to_string(), first });
            continue;
        }
        match jaws_on(u, stock, &bounds, placement) {
            Some(Ok(hold)) => {
                if matches!(u.config.opening, Opening::Value { mm } if mm < 0.0) {
                    out.cautions.push(HoldNote::Flipped { fixture: id.to_string() });
                }
                out.holds.push(hold);
            }
            Some(Err(note)) => missed.push(note),
            None => {}
        }
    }
    if out.holds.is_empty() {
        out.none = Some(missed.into_iter().next().unwrap_or(HoldNote::NoJaws));
        return out;
    }
    out.cautions.append(&mut missed);
    let first = out.holds.first().map_or(Vec3::Y, |h| axes(&h.frame).1);
    if out.holds.iter().any(|h| !along(axes(&h.frame).1, first)) {
        out.cautions.push(HoldNote::SidesDiffer);
    }
    out
}

/// `u`'s jaws against the stock: `None` for a fixture without jaws, and for a vise that stands
/// clear of the stock; an error for one that is on or round the stock and does not hold it.
fn jaws_on(u: &FixtureUse, stock: &Stock, b: &StockBox, placement: &Placement) -> Option<Result<JawHold, HoldNote>> {
    let id = u.use_id();
    let placed = placement.fixtures.iter().find(|f| f.id == id)?;
    let find = |u: &FixtureUse| placed.jaw_set.as_ref().and_then(|n| u.def.jaw_sets.iter().position(|s| &s.name == n));
    let made = find(u).and_then(|k| u.def.jaw_sets.get(k));
    let (turned, rise) = (crate::reversed::as_turned(u, made), crate::reversed::rise(u, made));
    let u = &*turned;
    let set = find(u).and_then(|k| u.def.jaw_sets.get(k));
    let seat = set.and_then(|s| s.seat).or(u.def.seat)?;
    let fixture = rigid(&placed.frame, "place").ok()?;
    let at = rigid(&seat.frame, "seat").ok()?.then(&fixture);
    // Whether the stock is what places it: then it is said when it doesn't hold.
    let holder = u.at.is_none() && !u.idle;
    let not_touching = || Err(HoldNote::NotTouching { fixture: id.to_string() });
    let y = u.def.slide.map_or(at.y, |s| fixture.vector(Vec3::new(s.axis[0], s.axis[1], s.axis[2])));
    let x = y.cross(at.z);
    // Only jaws square to the stock are closed on its sides (its box says nothing of the others).
    let square = along(at.z, Vec3::Z) && at.z.z > 0.0 && (along(y, Vec3::X) || along(y, Vec3::Y));
    if !square {
        return holder.then(not_touching);
    }

    let (x_lo, x_hi) = extent(b, x);
    let x_at = x.dot(at.shift);
    let half = seat.jaw_width.map_or(0.0, |w| w / 2.0);
    let beside = x_at + half <= x_lo || x_at - half >= x_hi;
    let (y_lo, y_hi) = extent(b, y);
    let y_at = y.dot(at.shift);
    let inset = crate::place::inset_of(u, set);
    let centering = u.def.slide.is_some_and(|s| s.centering);
    // The two faces that touch the stock, along Y. Without a slide, or with the jaws flipped past
    // closed, the opening says nothing: they are where the stock is.
    let sides = held_sides_of(stock, b, y);
    let (lo, hi) = match placed.opening.filter(|o| *o >= 0.0) {
        Some(open) if centering => (y_at - open / 2.0 - inset, y_at + open / 2.0 + inset),
        Some(open) => (y_at - inset, y_at + open + inset),
        None if holder => sides.first().copied().unwrap_or((y_lo, y_hi)),
        None => return None,
    };
    let top = at.shift.z + seat.jaw_height;
    let grip = top - b.0[2];
    if !holder && (beside || lo >= y_hi || hi <= y_lo || grip <= FRAME_TOL) {
        return None;
    }
    let near = |a: f64, b: f64| (a - b).abs() <= CLAMP_MARGIN + FRAME_TOL;
    if beside || !sides.iter().any(|s| near(s.0, lo) && near(s.1, hi)) || grip > seat.jaw_height + CLAMP_MARGIN {
        return Some(not_touching());
    }
    if grip <= FRAME_TOL {
        return Some(Err(HoldNote::NoBite { fixture: id.to_string() }));
    }
    let origin = x * x_at + y * ((lo + hi) / 2.0) + Vec3::Z * top;
    let width = hi - lo;
    Some(Ok(JawHold {
        fixture: id.to_string(),
        jaw_set: placed.jaw_set.clone(),
        grips: set.map_or(JawGrip::Plain, |s| s.grips),
        cut_to_part: u.config.cut.is_some(),
        frame: frame_of(&Rigid3 { x, y, z: Vec3::Z, shift: origin }),
        rise: 0.0,
        width,
        between: (width - 2.0 * crate::place::inside_of(u, set)).max(0.0),
        jaw_width: seat.jaw_width,
        grip,
        to_bed: seat.jaw_height + rise,
    }))
}

/// Where jaws closing along `y` can meet the stock: its two sides, or for a tenon that runs along
/// the jaws the tenon's own, at its top (dovetail jaws) and at its far, widest face (plain jaws).
fn held_sides_of(stock: &Stock, b: &StockBox, y: Vec3) -> Vec<(f64, f64)> {
    let (lo, hi) = extent(b, y);
    let Stock::Box { tenon: Some(t), .. } = stock else { return vec![(lo, hi)] };
    let across = match t.along {
        StockAxis::X => Vec3::Y,
        StockAxis::Y => Vec3::X,
    };
    if !along(across, y) {
        return vec![(lo, hi)];
    }
    let c = (lo + hi) / 2.0;
    [t.width, t.far_width()].map(|w| (c - w / 2.0, c + w / 2.0)).to_vec()
}

/// Two unit directions on one line, either way round.
fn along(a: Vec3, b: Vec3) -> bool {
    (a.dot(b).abs() - 1.0).abs() <= FRAME_TOL
}

/// A frame's axes.
fn axes(f: &Frame) -> (Vec3, Vec3, Vec3) {
    let v = |a: [f64; 3]| Vec3::new(a[0], a[1], a[2]);
    let (x, z) = (v(f.x_axis), v(f.z_axis));
    (x, z.cross(x), z)
}

impl StockHolding {
    /// The same answer in another frame: `to_frame` takes the setup's WCS to an operation's.
    #[must_use]
    pub fn in_frame(&self, to_frame: &Rigid3) -> Self {
        let mut out = self.clone();
        for h in &mut out.holds {
            let (x, y, z) = axes(&h.frame);
            let o = h.frame.origin;
            h.frame = frame_of(&Rigid3 { x, y, z, shift: Vec3::new(o[0], o[1], o[2]) }.then(to_frame));
        }
        out
    }

    /// Takes the measured height of a fixture's real jaws: `top` is the highest point of the jaws
    /// it has fitted, in the setup's WCS (this answer's own frame); an error is why it has none.
    pub fn measured(&mut self, fixture: &str, top: Result<f64, String>) {
        let Some(h) = self.holds.iter_mut().find(|h| h.fixture == fixture) else { return };
        let fixture = fixture.to_string();
        let by = match top {
            Ok(top) if top.is_finite() => top - h.frame.origin[2],
            Ok(_) => return self.cautions.push(HoldNote::TypedOnly { fixture, why: "its jaws can't be measured".into() }),
            Err(why) => return self.cautions.push(HoldNote::TypedOnly { fixture, why }),
        };
        h.rise = by.max(0.0);
        if by > JAW_TOP_TOL {
            self.cautions.push(HoldNote::ModelHigher { fixture, by });
        } else if by < -JAW_TOP_TOL {
            self.cautions.push(HoldNote::TypedHigher { fixture, by: -by });
        }
    }

    /// Says it when the vises' jaw tops differ; once they are all measured.
    pub fn compare_tops(&mut self) {
        let tops = || self.holds.iter().map(|h| h.frame.origin[2] + h.rise);
        if let (Some(lo), Some(hi)) = (tops().reduce(f64::min), tops().reduce(f64::max))
            && hi - lo > JAW_TOP_TOL
        {
            self.cautions.push(HoldNote::TopsDiffer);
        }
    }

    /// The vises whose jaw tops stand above the top of `stock`; else above the top of `part`; else
    /// above its bottom, when there is bar under it to hold by ([`bar_under`]) and stock past it on
    /// a side the jaws press on. By more than [`JAW_TOP_TOL`], one answer a vise. The boxes are in
    /// the setup's WCS, this answer's own frame.
    #[must_use]
    pub fn jaws_above(&self, stock: &StockBox, part: Option<&StockBox>) -> Vec<JawsAbove> {
        let above = |h: &JawHold, over, top: f64| {
            let by = h.frame.origin[2] + h.rise - top;
            (by > JAW_TOP_TOL).then(|| JawsAbove { fixture: h.fixture.clone(), over, by })
        };
        let sides_cut = |h: &JawHold, part: &StockBox| {
            let across = axes(&h.frame).1;
            let ((lo, hi), (from, to)) = (extent(stock, across), extent(part, across));
            from - lo > JAW_TOP_TOL || hi - to > JAW_TOP_TOL
        };
        let over_part = |h: &JawHold| {
            let part = part?;
            let sides = || {
                let over = if bar_under(stock, part).is_some() { JawsOver::PartBottom } else { JawsOver::PartSides };
                (!h.cut_to_part && sides_cut(h, part)).then(|| above(h, over, part.0[2])).flatten()
            };
            above(h, JawsOver::Part, part.1[2]).or_else(sides)
        };
        self.holds.iter().filter_map(|h| above(h, JawsOver::Stock, stock.1[2]).or_else(|| over_part(h))).collect()
    }

    /// What to say on the sheet of how high the jaws and the stock stand: the jaws above what they
    /// hold ([`Self::jaws_above`]), and stock held off the bed with no parallels under it in
    /// `workholding`. Jaws cut to the part, gripper lips and dovetail jaws carry it themselves.
    #[must_use]
    pub fn height_findings(&self, workholding: &[FixtureUse], stock: &StockBox, part: Option<&StockBox>) -> Vec<SetupFinding> {
        let above = self.jaws_above(stock, part).into_iter().map(|JawsAbove { fixture, over, by }| match over {
            JawsOver::Stock => SetupFinding::JawsAboveStock { fixture, by },
            JawsOver::Part => SetupFinding::JawsAbovePart { fixture, by },
            JawsOver::PartBottom => SetupFinding::JawsAbovePartBottom { fixture, by },
            JawsOver::PartSides => SetupFinding::JawsOnPartSides { fixture, by },
        });
        let on_parallels = |id: &str| workholding.iter().any(|u| u.use_id() == id && u.config.parallels.is_some());
        let off_bed = self.holds.iter().filter(|h| h.grips.is_plain() && !h.cut_to_part && !on_parallels(&h.fixture)).filter_map(|h| {
            let by = h.to_bed - h.grip;
            (by > JAW_TOP_TOL).then(|| SetupFinding::StockAboveBed { fixture: h.fixture.clone(), by })
        });
        above.chain(off_bed).collect()
    }

    /// Every vise stands square to the tool: no answer below makes sense seen at an angle.
    fn upright(&self) -> bool {
        !self.holds.is_empty() && self.holds.iter().all(|h| along(axes(&h.frame).2, Vec3::Z) && h.frame.z_axis[2] > 0.0)
    }

    /// The height of the highest jaw top along the tool, the library's jaw height or the model's,
    /// whichever is higher. `None` when nothing is known to hold the stock, or the operation is
    /// tilted off the vise.
    #[must_use]
    pub fn jaw_top_z(&self) -> Option<f64> {
        if !self.upright() {
            return None;
        }
        self.holds.iter().map(|h| h.frame.origin[2] + h.rise).reduce(f64::max)
    }

    /// The two sides the jaws press on, as directions out of the stock: the first vise's fixed
    /// jaw's, then its moving jaw's. Directions only: [`Self::beside_jaw`] says it of a point.
    /// `None` as for [`Self::jaw_top_z`], and when the vises don't hold the same two sides.
    #[must_use]
    pub fn held_sides(&self) -> Option<[[f64; 2]; 2]> {
        let y = self.across()?;
        Some([[-y.x, -y.y], [y.x, y.y]])
    }

    /// The two sides no jaw presses on. Open only above the jaw tops: below them, jaws wider than
    /// the stock stick out past it, and so may ones whose width isn't known; and a clamp or
    /// another vise can stand there.
    #[must_use]
    pub fn open_sides(&self) -> Option<[[f64; 2]; 2]> {
        let y = self.across()?;
        Some([[-y.y, y.x], [y.y, -y.x]])
    }

    fn across(&self) -> Option<Vec3> {
        if !self.upright() {
            return None;
        }
        let first = axes(&self.holds.first()?.frame).1;
        self.holds.iter().all(|h| along(axes(&h.frame).1, first)).then_some(first)
    }

    /// Whether `point`, in this answer's frame, is at a jaw: at or below its top, past its face and
    /// within its width. The jaws are taken to go on outward and down without end. `None` when that
    /// hangs on a jaw width that isn't known, and as for [`Self::jaw_top_z`].
    #[must_use]
    pub fn beside_jaw(&self, point: [f64; 3]) -> Option<bool> {
        if !self.upright() {
            return None;
        }
        let mut unknown = false;
        for h in &self.holds {
            let (x, y, z) = axes(&h.frame);
            let o = h.frame.origin;
            let d = Vec3::new(point[0] - o[0], point[1] - o[1], point[2] - o[2]);
            if d.dot(z) > h.rise || d.dot(y).abs() < h.between / 2.0 {
                continue;
            }
            match h.jaw_width {
                Some(w) if d.dot(x).abs() <= w / 2.0 => return Some(true),
                Some(_) => {}
                None => unknown = true,
            }
        }
        (!unknown).then_some(false)
    }
}
