//! The shortest each toolpath's tool can stick out of its holder and still clear: the stock as it
//! is cut (the simulation says it, `cam_sim::SimReport::stick_out`) and the fixtures (found here,
//! by asking the part check's own questions again at other stick-outs).

use solidcraft_cam_sim::reach::STEP;
use solidcraft_doc::manufacture::model::{Move, MoveKind, Tool, Toolpath};
use solidcraft_math::Vec3;

use crate::schema::manufacture_output::ShortestStickOut;

/// How far the holder is kept off the stock, the part and the fixtures, mm: as Generate keeps it.
pub(crate) const CLEARANCE: f64 = solidcraft_cam_toolpath::rough3d::HOLDER_CLEARANCE;

/// The longest looked at, in [`STEP`]s (20 in), as the stock's.
const MOST: u32 = 2000;

/// What one check says of a toolpath's stick-out.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Found {
    /// The shortest that clears, mm; `None` where it couldn't be told or nothing tried clears.
    pub(crate) shortest: Option<f64>,
    /// The holder or the spindle met something as the tool sticks out now.
    pub(crate) hits: bool,
}

/// What the part check says of a toolpath's stick-out.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Around {
    /// The holder or the spindle met the part as the tool sticks out now.
    pub(crate) part: bool,
    /// They met a fixture.
    pub(crate) hits: bool,
    /// The setup has fixtures, and they were asked.
    pub(crate) fixtures: bool,
    /// The shortest that clears the fixtures, from the stock's answer up, mm; `None` where it
    /// couldn't be told or nothing tried clears.
    pub(crate) shortest: Option<f64>,
}

/// `tool` sticking out `stick`, its holder wider and lower by [`CLEARANCE`].
fn at(tool: &Tool, stick: f64) -> Tool {
    // The flutes no longer than that: only what the holder meets is asked, and it can't start lower.
    let low = (stick - CLEARANCE).max(0.0);
    let mut out = Tool { body_length: low, flute_length: tool.flute_length.min(low), shoulder_length: tool.shoulder_length.min(low), ..tool.clone() };
    for s in out.holder.iter_mut().flat_map(|h| &mut h.segments) {
        s.lower_diameter += 2.0 * CLEARANCE;
        s.upper_diameter += 2.0 * CLEARANCE;
    }
    out
}

/// Whether a holder starting `stick` over the tip comes down into the box `stands` on any move,
/// going by the height alone. A leaning tool counts as reaching it.
fn comes_down_to(t: &Toolpath, stick: f64, (_, top): (Vec3, Vec3)) -> bool {
    let upright = |a: [f64; 3]| a[0].abs() < 1e-9 && a[1].abs() < 1e-9 && a[2] > 0.0;
    let low = |m: &Move| match &m.kind {
        MoveKind::Cycle { depth, .. } | MoveKind::TextEngrave { depth, .. } => m.to[2] - depth.abs(),
        _ => m.to[2],
    };
    t.moves.iter().any(|m| !upright(m.axis) || low(m) + stick - CLEARANCE < top.z)
}

/// The shortest stick-out from `from` (the stock's answer) up at which the holder clears the
/// fixtures on all of `t`. `hits` says it met one as the tool sticks out now; where it didn't,
/// nothing longer than that is looked at. `meets` says whether the holder of a tool meets one; it is
/// not to look where the box it asks about isn't reached.
///
/// # Errors
/// As `meets`.
pub(crate) fn over_fixtures(
    t: &Toolpath,
    tool: &Tool,
    from: f64,
    hits: bool,
    meets: &dyn Fn(&Tool, &dyn Fn((Vec3, Vec3)) -> bool) -> Result<bool, String>,
) -> Result<Option<f64>, String> {
    let now = now(tool);
    // Clear as it sticks out now, and the stock needs as much: nothing to ask.
    if !hits && from >= now {
        return Ok(Some(from));
    }
    let rung = |stick: f64| (stick / STEP - 1e-6).ceil();
    let (first, last) = (rung(from), rung(now));
    if !(first >= 0.0 && first < f64::from(MOST) && last >= 0.0 && last < f64::from(MOST)) {
        return Ok(None);
    }
    let (first, last) = (first as u32, last as u32);
    let length = |rung: u32| f64::from(rung) * STEP;
    let clears = |rung: u32| meets(&at(tool, length(rung)), &|stands| comes_down_to(t, length(rung), stands)).map(|m| !m);
    // It meets one now, so no shorter one is asked about.
    let first = if hits { first.max(last) } else { first };
    if clears(first)? {
        return Ok(Some(length(first)));
    }
    let mut met = first;
    let mut clear = if hits {
        // Twice as far up each time, then halved back.
        let mut up = 16;
        loop {
            let next = (first + up).min(MOST);
            if clears(next)? {
                break next;
            }
            if next == MOST {
                return Ok(None);
            }
            met = next;
            up *= 2;
        }
    } else {
        last.max(first)
    };
    while clear - met > 1 {
        let mid = met + (clear - met) / 2;
        if clears(mid)? {
            clear = mid;
        } else {
            met = mid;
        }
    }
    Ok(Some(length(clear)))
}

/// What `tool` sticks out now, mm.
fn now(tool: &Tool) -> f64 {
    tool.body_length.max(tool.flute_length)
}

/// What is shown for one toolpath: the longer of what the stock and the fixtures need. As it
/// sticks out now it was looked at itself, so where nothing was met the answer is never longer than
/// that (the look for the shortest keeps a clearance, which a toolpath made right at it may lack by
/// a hair).
///
/// Where something was met, a length is only given when what was met says it needs a longer one. Of
/// the part only the stock round it says that: where the holder meets the part and not the stock,
/// the part stands outside it and no length is known to clear.
///
/// A longer tool clears whatever stands beside an upright one. Over a leaning one a wall can lean
/// too, so what Simulate says at the new length is the last word.
pub(crate) fn shown(operation: &str, tool: &Tool, stock: Found, around: Around) -> ShortestStickOut {
    let now = now(tool);
    let too_short = stock.hits || around.hits || around.part;
    let longer = |s: Option<f64>| s.is_some_and(|s| s > now);
    let known = (!stock.hits || longer(stock.shortest)) && (!around.hits || longer(around.shortest)) && (!around.part || stock.hits);
    let shortest = if around.fixtures { stock.shortest.zip(around.shortest).map(|(a, b)| a.max(b)) } else { stock.shortest };
    let shortest = shortest.filter(|_| known).map(|s| if too_short { s } else { s.min(now) });
    ShortestStickOut { operation: operation.to_string(), tool: tool.id.clone(), now, shortest, too_short }
}
