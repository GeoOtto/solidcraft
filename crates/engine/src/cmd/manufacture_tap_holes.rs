//! Which holes of a part a tap is for: those of its tap drill's size, or marked as its thread. A
//! tap's own diameter is its thread's outside, a size no hole for it has (home PC, 2026-12-26: an M6
//! tap picked 15 clearance holes and neither of the two M6 holes).

use solidcraft_doc::ModelState;
use solidcraft_doc::manufacture::model::{Tool, ToolKind};
use solidcraft_geom::Vec3Geom;
use solidcraft_kernel::FaceSurface;

use super::manufacture_toolpath::parse_geometry_ref;
use super::manufacture_true_shape::face_surface;

/// A thread's inside diameter is this many pitches under its major (ISO 68-1 and ASME B1.1:
/// 2 x 5/8 of the 60 degree triangle, `1.25 cos 30`).
const MINOR_UNDER_MAJOR: f64 = 1.082_531_754_730_548;

/// The widest drill the usual charts give is this many pitches under the major: .88 to .92 for #2
/// to #8 screws, 1 for the metric ones. A form tap's (about .45) is a clearance hole's size for the
/// next smaller screw, so those are picked by hand. Size alone can still take a clearance hole: a
/// #6 screw's free fit is a #10-24's tap drill.
const WIDEST_UNDER_MAJOR: f64 = 0.88;

/// Models round a hole's size to about this, mm.
const ROUNDED: f64 = 0.01;

/// Two axes this near (mm, and in the cosine of their angle) are one hole's.
const SAME_AXIS: f64 = 1e-3;

/// The diameters (mm) a hole drilled for `tool` has, least and most: from the thread's inside
/// diameter to the widest tap drill in use. `None` where `tool` is no tap or gives no pitch.
pub fn tap_drill_range(tool: &Tool) -> Option<(f64, f64)> {
    let pitch = tool.thread_pitch.filter(|p| tool.kind == ToolKind::Tap && p.is_finite() && *p > 0.0)?;
    let least = tool.diameter - MINOR_UNDER_MAJOR * pitch - ROUNDED;
    let most = tool.diameter - WIDEST_UNDER_MAJOR * pitch + ROUNDED;
    (least > 0.0 && most.is_finite()).then_some((least, most))
}

/// Whether the hole wall `geometry` ("<body>::<face>") is marked in the design as `tool`'s thread;
/// `None` for one marked as no thread.
pub fn marked_for(st: &ModelState, geometry: &str, tool: &Tool) -> Option<bool> {
    let its = marks(st, geometry)?.map(|t| same(t.major_diameter, tool.diameter) && tool.thread_pitch.is_some_and(|p| same(t.pitch, p)));
    its.reduce(|a, b| a || b)
}

/// Whether the hole wall `geometry` of `diameter` mm is drilled at that size: no thread marked on it
/// in the design is drawn wider than its tap drill, as one drawn at the screw's size is.
pub fn drawn_as_drilled(st: &ModelState, geometry: &str, diameter: f64) -> bool {
    marks(st, geometry).is_none_or(|mut its| its.all(|t| diameter <= t.major_diameter - WIDEST_UNDER_MAJOR * t.pitch + ROUNDED))
}

fn same(a: f64, b: f64) -> bool {
    (a - b).abs() <= SAME_AXIS
}

/// The threads marked in the design on the hole wall `geometry`.
fn marks<'a>(st: &'a ModelState, geometry: &'a str) -> Option<impl Iterator<Item = &'a solidcraft_doc::ThreadInfo>> {
    let (Some(name), face) = parse_geometry_ref(geometry) else { return None };
    let body = st.body(name)?;
    let face = solidcraft_doc::naming::face_names(body).iter().position(|n| n == face)?;
    let FaceSurface::Cylinder { origin, axis, radius } = face_surface(&body.body, face)? else { return None };
    Some(st.threads.iter().filter(move |t| t.internal && t.body == name && same(t.radius, radius)).filter(move |t| {
        let (along, off) = (axis.vec(), t.axis_point - origin);
        t.axis.vec().dot(along).abs() >= 1.0 - SAME_AXIS * SAME_AXIS && off.cross(along).len() <= SAME_AXIS
    }))
}

/// Whether `tool`, a tap, is for the hole wall `geometry` of `diameter` mm.
pub fn is_for(st: &ModelState, geometry: &str, diameter: f64, tool: &Tool) -> bool {
    marked_for(st, geometry, tool).unwrap_or_else(|| tap_drill_range(tool).is_some_and(|(least, most)| (least..=most).contains(&diameter)))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every usual thread's tap drill, as the thread service gives it, and its inside diameter are in
    /// the range; the screw's own clearance holes are not, nor an M5's for an M6 tap.
    #[test]
    fn a_tap_drill_is_in_its_taps_range_and_a_clearance_hole_is_not() {
        let mut tap: Tool = serde_json::from_value(super::super::manufacture_toolpath::tests::end_mill("tap")).unwrap();
        tap.kind = ToolKind::Tap;
        assert_eq!(tap_drill_range(&tap), None, "no pitch");
        let names = [
            "#2-56 UNC",
            "#4-40 UNC",
            "#6-32 UNC",
            "#8-32 UNC",
            "#10-24 UNC",
            "#10-32 UNF",
            "1/4-20 UNC",
            "1/4-28 UNF",
            "5/16-18 UNC",
            "3/8-16 UNC",
            "3/8-24 UNF",
            "1/2-13 UNC",
            "5/8-11 UNC",
            "3/4-10 UNC",
            "M3",
            "M4",
            "M5",
            "M6",
            "M8",
            "M10",
            "M12",
            "M16",
            "M20",
        ];
        for name in names {
            let t = solidcraft_doc::read_thread(name).unwrap();
            (tap.diameter, tap.thread_pitch) = (t.major_diameter, Some(t.pitch));
            let (least, most) = tap_drill_range(&tap).unwrap();
            for d in [t.tap_drill().unwrap(), t.minor_diameter().unwrap()] {
                assert!((least..=most).contains(&d), "{name}: {d} in {least} to {most}");
            }
            assert!(most < t.major_diameter - 0.8 * t.pitch, "{name}");
        }
        (tap.diameter, tap.thread_pitch) = (6.0, Some(1.0));
        let (_, most) = tap_drill_range(&tap).unwrap();
        assert!(most < 5.2, "an M5 screw's close clearance hole is 5.3");
    }
}
