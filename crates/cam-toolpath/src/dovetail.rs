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
//! - Problems are findings. A tool that isn't a dovetail mill, control compensation, or a neck
//!   that would touch the tenon's far edge give an empty toolpath and a red finding. An angle
//!   off the tenon's, a cone shorter than the tenon, or a tenon that doesn't sit on the stock are
//!   warnings, and the flanks are still cut.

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

/// The dovetail cutter's shape: tip radius, side angle from the axis, cone height (`None` when
/// the tool doesn't say) and the neck's radius above the cone.
#[derive(Clone, Copy, Debug)]
struct Cutter {
    radius: f64,
    angle: f64,
    cone: Option<f64>,
    neck: Option<f64>,
}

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
        let neck_given = tool.neck_diameter.filter(|d| d.is_finite() && *d > 0.0).map(|d| d / 2.0);
        let cone = if tool.flute_length.is_finite() && tool.flute_length > 0.0 {
            Some(tool.flute_length)
        } else {
            neck_given.map(|n| (radius - n) / angle.tan()).filter(|l| *l > 0.0)
        };
        let neck = neck_given.or_else(|| cone.map(|l| radius - l * angle.tan()));
        Ok(Cutter { radius, angle, cone, neck })
    }
}

/// The flanks' moves and findings, in the toolpath's frame. `stock` is the setup's stock in that
/// frame: its ends along the tenon are where the runs start and stop. Never refuses: what stops
/// the cut is a red [`FindingKind::NotGenerated`] with no moves.
pub fn flanks(spec: &Flanks, stock: &Stock, tool: &Tool, feeds: &Feeds) -> (Vec<Move>, Vec<Finding>) {
    let at = spec.at;
    let not_made = |why: String| (Vec::new(), vec![Finding { at, kind: FindingKind::NotGenerated { why } }]);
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
    let centre = t.width / 2.0 + cutter.radius + spec.radial_stock;
    let far = t.far_width() / 2.0;
    match (cutter.cone, cutter.neck) {
        (Some(cone), Some(neck)) => {
            // Above the cone the neck passes the wedge the cone cuts away, which reaches out
            // to the far face's edge at every height: it must stay clear of that edge.
            if tip + cone < top - 1e-9 {
                if centre - neck < far - 1e-6 {
                    return (
                        Vec::new(),
                        vec![
                            Finding {
                                at,
                                kind: FindingKind::NotGenerated {
                                    why: "the cutter's cone is shorter than the tenon and its neck would hit the tenon's top edge: use a dovetail cutter that reaches the whole flank".into(),
                                },
                            },
                            note("Cone {} long, tenon {} tall above the tip", &[cone, top - tip]),
                        ],
                    );
                }
                findings.push(note(
                    "The cutter's cone reaches {} of the tenon's {}: the top {} of each flank is left uncut",
                    &[cone, top - tip, top - tip - cone],
                ));
            }
        }
        _ => findings.push(note("The cutter's cone length is not given: whether its neck clears the tenon was not checked", &[])),
    }

    // The runs, from outside in on each flank, each beyond the stock at both ends.
    let ends = |p: Vec2| p.x * along.x + p.y * along.y;
    let (s_lo, s_hi) = {
        let corners = [Vec2::new(lo[0], lo[1]), Vec2::new(hi[0], lo[1]), Vec2::new(lo[0], hi[1]), Vec2::new(hi[0], hi[1])];
        let d: Vec<f64> = corners.iter().map(|c| ends(*c) - ends(middle)).collect();
        (d.iter().copied().fold(f64::INFINITY, f64::min), d.iter().copied().fold(f64::NEG_INFINITY, f64::max))
    };
    let (start, end) = (s_lo - cutter.radius - RUN_OUT, s_hi + cutter.radius + RUN_OUT);
    // Links go back over the stock: at the retract height when it is over the stock's top.
    let link = if spec.retract >= hi[2] {
        spec.retract
    } else {
        findings.push(note("The retract height is below the stock's top: the links go back over the stock at the clearance height", &[]));
        spec.clearance.max(hi[2] + crate::drill::DEFAULT_RETRACT_ABOVE)
    };
    let clearance = spec.clearance.max(link);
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
