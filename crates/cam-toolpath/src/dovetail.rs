//! The two flanks of a dovetail tenon, cut with a dovetail mill in the pre-op that makes the
//! tenon (OP 40, tenon up). The rules are `Strategy::DovetailFlanks`'s (plan "Dovetail pre-op
//! OP 40", Verify Vera's rulings):
//!
//! - The tip, at the tool's diameter, runs on the step floor plus the axial stock, its centre
//!   `width / 2 + D / 2 + radial stock` out from the tenon's middle line, so the cone lies on the
//!   flank when the cutter's side angle is the tenon's. The whole height is cut at one depth.
//! - Radial passes come in from outside, `stepover` apart. Each flank is its own run, cut climb
//!   or conventional.
//! - Every run starts and ends beyond the stock's ends, along the tenon: the tool goes down and
//!   comes up only there, never under the overhang. Links go back over the stock at the retract
//!   height.
//! - Problems are findings. A tool that isn't a dovetail mill, or control compensation, give
//!   an empty toolpath and a red finding. Everything else is cut, with a finding: an angle off
//!   the tenon's, a tenon that doesn't sit on the stock, the cutter's fluted flare breaking the
//!   tenon's top edge (a note with its size), a flank left short of the tenon's line, and the
//!   body above the flutes rubbing the tenon ([`FindingKind::NeckRubsTenon`], red past
//!   [`solidcraft_cam_model::NECK_RUB_HOLD`]). Verify Vera, 2026-12-09: everything below
//!   `flute_length` cuts, cone, neck and flare alike; above it is shank.

use cad_values::Vec2;
use solidcraft_cam_model::{Compensation, Finding, FindingKind, Move, Stock, StockAxis, Tenon, Tool, ToolKind, Vec3};

use crate::Feeds;
use crate::build::{Path, v3};

/// How far past the stock's ends a run starts and stops, beyond the tool's edge, mm.
pub const RUN_OUT: f64 = 2.0;

/// The largest difference between the cutter's side angle and the tenon's that is taken as the
/// same, radians (0.1°, the contract's).
pub const ANGLE_MATCH: f64 = 0.1 * std::f64::consts::PI / 180.0;

/// How near a tenon's top must be to the stock's top, and its sides inside the stock, to sit on
/// it, mm.
pub const ON_STOCK: f64 = 1e-3;

/// What a dovetail flanks operation asks for, read from `Strategy::DovetailFlanks`.
#[derive(Clone, Copy, Debug)]
pub struct Flanks {
    pub tenon: Tenon,
    /// The middle of the tenon's root on the step floor, in the toolpath's frame (WCS).
    pub at: Vec3,
    pub radial_stock: f64,
    pub axial_stock: f64,
    pub radial_passes: u32,
    pub stepover: f64,
    /// Climb (true) or conventional.
    pub climb: bool,
    pub clearance: f64,
    pub retract: f64,
    pub compensation: Compensation,
}

/// The tenon's directions in the toolpath's frame: `across` (out to the flank cut first) and
/// `along` the tenon, with `across` × `along` = +Z.
fn axes(along: StockAxis) -> (Vec2, Vec2) {
    match along {
        StockAxis::X => (Vec2::new(0.0, -1.0), Vec2::new(1.0, 0.0)),
        StockAxis::Y => (Vec2::new(1.0, 0.0), Vec2::new(0.0, 1.0)),
    }
}

/// The dovetail cutter's side, from its tip up: pieces `(h0, h1, r0, r1)` (heights above the tip
/// and radii at them, straight between), the cone first, then the neck, the tool's `shaft`
/// segments and the shank; and the height up to which it cuts (`flute_length`).
#[derive(Clone, Debug)]
struct Cutter {
    radius: f64,
    angle: f64,
    side: Vec<(f64, f64, f64, f64)>,
    flutes: f64,
}

/// Above every tenon: where the shank's last piece ends, mm.
const SHANK_TOP: f64 = 1e4;

impl Cutter {
    fn of(tool: &Tool) -> Result<Cutter, String> {
        if tool.kind != ToolKind::DovetailMill {
            return Err(format!("tool {} ({}) is not a dovetail cutter: dovetail flanks are cut with a dovetail mill", tool.number, tool.id));
        }
        let radius = tool.diameter / 2.0;
        if !(radius.is_finite() && radius > 0.0) {
            return Err(format!("tool {} ({}) has no diameter", tool.number, tool.id));
        }
        let angle = tool.taper_angle.unwrap_or(0.0);
        if !(angle.is_finite() && angle > 0.0 && angle < std::f64::consts::FRAC_PI_2) {
            return Err(format!("tool {} ({}) has no side angle", tool.number, tool.id));
        }
        let usable = |x: f64| x.is_finite() && x > 0.0;
        let flutes = if usable(tool.flute_length) { tool.flute_length } else { 0.0 };
        let neck = tool.neck_diameter.filter(|d| usable(*d) && *d / 2.0 < radius).map(|d| d / 2.0);
        // The cone narrows from the tip to the neck; with no neck, over the flutes (or, with no
        // flute length either, up to the shoulder).
        let cone = match neck {
            Some(n) => (radius - n) / angle.tan(),
            None if flutes > 0.0 => flutes,
            None => tool.shoulder_length.max(0.0),
        }
        .min(radius / angle.tan());
        let top_r = radius - cone * angle.tan();
        let mut side = vec![(0.0, cone, radius, top_r)];
        let mut h = cone;
        let mut r = top_r;
        // The neck (or the cone's top width) up to the shoulder, where the shaft segments start.
        let shoulder = if usable(tool.shoulder_length) { tool.shoulder_length } else { h };
        if shoulder > h {
            side.push((h, shoulder, r, r));
            h = shoulder;
        }
        for seg in &tool.shaft {
            if !(usable(seg.height) && seg.lower_diameter.is_finite() && seg.upper_diameter.is_finite()) {
                continue;
            }
            let (r0, r1) = (seg.lower_diameter.max(0.0) / 2.0, seg.upper_diameter.max(0.0) / 2.0);
            side.push((h, h + seg.height, r0, r1));
            h += seg.height;
            r = r1;
        }
        let shank = if usable(tool.shaft_diameter) { tool.shaft_diameter / 2.0 } else { r };
        side.push((h, h.max(SHANK_TOP), shank, shank));
        Ok(Cutter { radius, angle, side, flutes })
    }
}

/// What the cutter's side does to a flank over the tenon's height, beside the cone's line (the
/// flank the op asks for): each `(width, height)`, mm, or `None`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Shape {
    /// The fluted part wider than the cone's line, cutting into the tenon: the top edge broken.
    broken: Option<(f64, f64)>,
    /// The body above the flutes reaching into the stock beside the flank: it rubs, it can't cut.
    rub: Option<(f64, f64)>,
    /// The cutter narrower than the cone's line where there is stock: the flank left short.
    short: Option<(f64, f64)>,
}

/// Sizes below this are not reported, mm.
const SHAPE_EPS: f64 = 1e-4;

/// The cutter's side against the flank, exactly (every piece of the side is straight, so each
/// measure is straight between the pieces' ends and the flute line). `height` is the tenon's top
/// above the tip; `far_gap` how far the stock beside the flank (out to the far face's edge, where
/// the roughing stopped) reaches past the cone's line at the tip, which grows by `-tan(angle)`
/// per mm up.
fn shape(c: &Cutter, height: f64, far_gap: f64) -> Shape {
    let t = c.angle.tan();
    // Across the tenon, measured inward from the cone's line at height h: how far in the cutter's
    // edge is (positive: into the tenon) and how far in the stock beside the flank reaches.
    let into = |r: f64, h: f64| r - (c.radius - h * t);
    let stock = |h: f64| far_gap - h * t;
    let mut out = Shape::default();
    let grow = |slot: &mut Option<(f64, f64)>, w: f64, low: f64| {
        let (w0, l0) = slot.unwrap_or((0.0, f64::INFINITY));
        *slot = Some((w0.max(w), l0.min(low)));
    };
    let mut low = [f64::INFINITY; 3];
    for &(h0, h1, r0, r1) in &c.side {
        // The piece cut at the flute line and at the tenon's top.
        let mut cuts = vec![h0.max(0.0), h1.min(height)];
        if c.flutes > cuts[0] && c.flutes < cuts[1] {
            cuts.insert(1, c.flutes);
        }
        for w in cuts.windows(2) {
            let (a, b) = (w[0], w[1]);
            if b <= a {
                continue;
            }
            let r_at = |h: f64| if h1 > h0 { r0 + (r1 - r0) * (h - h0) / (h1 - h0) } else { r0 };
            let fluted = b <= c.flutes + 1e-12;
            // Each measure is straight over [a, b]; its largest value is at an end, and where it
            // first goes above zero is found on the line.
            let measures: [(usize, Box<dyn Fn(f64) -> f64>); 3] = [
                (0, Box::new(|h: f64| if fluted { into(r_at(h), h) } else { f64::NEG_INFINITY })),
                (1, Box::new(|h: f64| if fluted { f64::NEG_INFINITY } else { into(r_at(h), h) + stock(h) })),
                (2, Box::new(|h: f64| (-into(r_at(h), h)).min(stock(h)))),
            ];
            for (k, m) in &measures {
                // The third is the smaller of two lines: check where they cross too.
                let mut hs = vec![a, b];
                if *k == 2 {
                    let (da, db) = (-into(r_at(a), a) - stock(a), -into(r_at(b), b) - stock(b));
                    if da * db < 0.0 {
                        hs.insert(1, a + (b - a) * da / (da - db));
                    }
                }
                for pair in hs.windows(2) {
                    let (p, q) = (pair[0], pair[1]);
                    let (mp, mq) = (m(p), m(q));
                    if !(mp > SHAPE_EPS || mq > SHAPE_EPS) {
                        continue;
                    }
                    let first = if mp > 0.0 { p } else { p + (q - p) * (0.0 - mp) / (mq - mp) };
                    low[*k] = low[*k].min(first);
                    let slot = match k {
                        0 => &mut out.broken,
                        1 => &mut out.rub,
                        _ => &mut out.short,
                    };
                    grow(slot, mp.max(mq), first);
                }
            }
        }
    }
    // Heights are from where each starts up to the tenon's top.
    for (slot, l) in [(&mut out.broken, low[0]), (&mut out.rub, low[1]), (&mut out.short, low[2])] {
        if let Some((w, _)) = *slot {
            *slot = Some((w, height - l));
        }
    }
    out
}

/// The flanks' moves and findings, in the toolpath's frame. `stock` is the setup's stock in that
/// frame: its ends along the tenon are where the runs start and stop. Never refuses: what stops
/// the cut is a red [`FindingKind::NotMade`] with no moves.
pub fn flanks(spec: &Flanks, stock: &Stock, tool: &Tool, feeds: &Feeds) -> (Vec<Move>, Vec<Finding>) {
    let at = spec.at;
    let not_made = |why: String| (Vec::new(), vec![Finding { at, kind: FindingKind::NotMade { why, lengths: Vec::new() } }]);
    if spec.compensation != Compensation::Computer {
        return not_made("dovetail flanks are cut with computer compensation only: set the compensation to Computer".into());
    }
    let cutter = match Cutter::of(tool) {
        Ok(c) => c,
        Err(why) => return not_made(why),
    };
    let t = spec.tenon;
    let finite = [t.width, t.height, t.angle, at[0], at[1], at[2], spec.radial_stock, spec.axial_stock, spec.clearance, spec.retract];
    if finite.iter().any(|v| !v.is_finite()) || t.width <= 0.0 || t.height <= 0.0 || !(0.0..std::f64::consts::FRAC_PI_2).contains(&t.angle) {
        return not_made("the tenon's sizes or the operation's values are not usable numbers".into());
    }
    let passes = spec.radial_passes.max(1);
    let stepover = if passes > 1 { spec.stepover } else { 0.0 };
    if passes > 1 && !(stepover.is_finite() && stepover > 0.0) {
        return not_made("more than one pass needs a stepover above 0".into());
    }
    let (across, along) = axes(t.along);
    let middle = Vec2::new(at[0], at[1]);
    let Some((lo, hi)) = stock_box(stock) else {
        return not_made("the stock's ends are not known (dovetail flanks need a box stock in the setup)".into());
    };
    let mut findings = Vec::new();
    let note = |text: &str, lengths: &[f64]| Finding { at, kind: FindingKind::note(text, lengths) };
    findings.extend(on_stock(spec, lo, hi).into_iter().map(|(text, lengths)| note(&text, &lengths)));

    // The cutter against the tenon.
    let floor = at[2];
    let tip = floor + spec.axial_stock;
    let top = floor + t.height;
    if (cutter.angle - t.angle).abs() > ANGLE_MATCH {
        let (a, b) = (cutter.angle.to_degrees(), t.angle.to_degrees());
        findings.push(note(&format!("The cutter's side angle ({a:.2}°) is not the tenon's ({b:.2}°): the flanks follow the cutter"), &[]));
    }
    // The tip runs `axial_stock` up, so the centre goes out by the cone's rise over it as well:
    // the cone's line then passes `radial_stock` off the flank (across) at every height.
    let centre = t.width / 2.0 + cutter.radius + spec.radial_stock + spec.axial_stock * cutter.angle.tan();
    // The stock beside the flank reaches out to the far face's edge (the roughing stops outside
    // it): at the tip that is this far past the cone's line on the last pass.
    let far_gap = t.far_width() / 2.0 - (centre - cutter.radius);
    let sh = shape(&cutter, top - tip, far_gap);
    if let Some((w, h)) = sh.broken {
        findings.push(note("The cutter's fluted flare breaks the tenon's top edge {} across by {} down", &[w, h]));
    }
    if let Some((w, h)) = sh.short {
        findings.push(note("The cutter does not reach the tenon's line over the top {} of each flank: up to {} is left on", &[h, w]));
    }
    let rub = sh.rub;
    // The runs, from outside in on each flank, each beyond the stock at both ends.
    let ends = |p: Vec2| p.x * along.x + p.y * along.y;
    let (s_lo, s_hi) = {
        let corners = [Vec2::new(lo[0], lo[1]), Vec2::new(hi[0], lo[1]), Vec2::new(lo[0], hi[1]), Vec2::new(hi[0], hi[1])];
        let d: Vec<f64> = corners.iter().map(|c| ends(*c) - ends(middle)).collect();
        (d.iter().copied().fold(f64::INFINITY, f64::min), d.iter().copied().fold(f64::NEG_INFINITY, f64::max))
    };
    let (start, end) = (s_lo - cutter.radius - RUN_OUT, s_hi + cutter.radius + RUN_OUT);
    // Links go back over the stock: at the retract height when it is over the stock's top.
    // Strictly above the stock's top: a link at the top itself would drag the cutter's widest
    // point over the stock and the tenon.
    let link = if spec.retract > hi[2] + crate::geom2::TOL {
        spec.retract
    } else {
        findings.push(note("The retract height is not above the stock's top: the links go back over the stock higher up", &[]));
        spec.clearance.max(hi[2] + crate::drill::DEFAULT_RETRACT_ABOVE)
    };
    let clearance = spec.clearance.max(link);
    if let Some((width, height)) = rub {
        findings.push(Finding { at, kind: FindingKind::NeckRubsTenon { width, height, length: s_hi - s_lo } });
    }
    let mut path = Path::new(*feeds);
    for side in [1.0, -1.0] {
        // With the spindle turning clockwise, climb keeps the flank on the tool's right: the
        // flank out along `across` is cut going back along the tenon.
        let forward = (side < 0.0) == spec.climb;
        for k in 0..passes {
            let off = side * (centre + f64::from(passes - 1 - k) * stepover);
            let (a, b) = if forward { (start, end) } else { (end, start) };
            let p = |s: f64| middle + across * off + along * s;
            path.retract_and_enter(p(a), tip, link, clearance);
            path.line(v3(p(b), tip), feeds.cutting);
        }
    }
    (path.finish(clearance), findings)
}

/// The stock's box in the toolpath's frame (lowest and highest corner), or `None` for a stock
/// that is not a box.
fn stock_box(stock: &Stock) -> Option<(Vec3, Vec3)> {
    match *stock {
        Stock::Box { min, max, .. } => Some((min, max)),
        _ => None,
    }
}

/// Vera's check of the op's own tenon against its setup's stock (plan "Dovetail pre-op OP 40"):
/// its far face at the stock's top and the whole tenon inside the box. Each miss is a warning
/// (text and lengths); the flanks are still cut.
fn on_stock(spec: &Flanks, lo: Vec3, hi: Vec3) -> Vec<(String, Vec<f64>)> {
    let t = spec.tenon;
    let at = spec.at;
    let mut out = Vec::new();
    let top = at[2] + t.height;
    if (top - hi[2]).abs() > ON_STOCK {
        out.push(("The tenon's top is {} from the stock's top".to_owned(), vec![top - hi[2]]));
    }
    let (across, _) = axes(t.along);
    let half = t.far_width() / 2.0;
    let k = if across.x.abs() > 0.5 { 0 } else { 1 };
    if at[k] - half < lo[k] - ON_STOCK || at[k] + half > hi[k] + ON_STOCK || at[2] < lo[2] - ON_STOCK {
        out.push(("The tenon is not inside the stock: it is {} wide at its top, the stock {} across".to_owned(), vec![t.far_width(), hi[k] - lo[k]]));
    }
    out
}
