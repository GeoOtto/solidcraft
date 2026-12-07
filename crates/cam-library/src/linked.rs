//! Linked speeds and feeds: a form shows spindle speed beside surface speed, and the feed beside
//! feed per tooth and feed per revolution. Typing any one works out the others, the way a
//! programmer thinks about them (George, 2026-12-06: SFM and inch per tooth for end mills, inch
//! per rev for drills, and "when you change one ... the math just automatically fixes
//! everything").
//!
//! Values are SI, as stored: rpm, m/min, mm/min, mm per tooth, mm per revolution. A form converts
//! to and from the shop's units (SFM, IPM, IPT, IPR) at the edge.

use std::f64::consts::PI;

/// A preset's linked numbers. `None` is a value that can't be worked out yet (no rpm, no
/// diameter, no flutes).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Linked {
    pub rpm: Option<f64>,
    /// Surface speed, m/min.
    pub surface_speed: Option<f64>,
    /// Cutting feed, mm/min.
    pub feed: Option<f64>,
    /// Feed per tooth (chip load), mm.
    pub feed_per_tooth: Option<f64>,
    /// Feed per revolution, mm.
    pub feed_per_rev: Option<f64>,
}

/// The value the person typed last; the others follow it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edited {
    Rpm,
    SurfaceSpeed,
    Feed,
    FeedPerTooth,
    FeedPerRev,
}

/// Which feed a tool kind is usually typed as: per tooth for milling tools, per revolution for
/// tools that feed straight down (drills, taps, reamers and the like).
pub fn per_rev_kind(kind: solidcraft_cam_model::ToolKind) -> bool {
    use solidcraft_cam_model::ToolKind as K;
    matches!(kind, K::Drill | K::SpotDrill | K::CenterDrill | K::Reamer | K::CounterSink | K::CounterBore | K::Tap | K::BoringBar)
}

fn usable(v: Option<f64>) -> Option<f64> {
    v.filter(|v| v.is_finite() && *v >= 0.0)
}

/// Work out the rest from `values` after `edited` changed, for a tool `diameter` (mm) across
/// with `flutes` teeth. Speed: rpm and surface speed follow each other by the diameter. Feed:
/// the edited feed value sets the others; when the speed changes, the chip load (per
/// revolution, so per tooth too) is kept and the feed follows, as when a programmer raises the
/// rpm on a tool that is cutting well. Nothing is worked out from a value that is missing,
/// negative or not a number; a value that can't be worked out is `None`.
pub fn relink(values: Linked, edited: Edited, diameter: f64, flutes: u32) -> Linked {
    let mut v = Linked {
        rpm: usable(values.rpm),
        surface_speed: usable(values.surface_speed),
        feed: usable(values.feed),
        feed_per_tooth: usable(values.feed_per_tooth),
        feed_per_rev: usable(values.feed_per_rev),
    };
    let circumference = (diameter.is_finite() && diameter > 0.0).then(|| PI * diameter / 1000.0);
    let teeth = (flutes > 0).then_some(f64::from(flutes));

    // Speed first.
    match edited {
        Edited::SurfaceSpeed => v.rpm = v.surface_speed.zip(circumference).map(|(s, c)| s / c),
        _ => v.surface_speed = v.rpm.zip(circumference).map(|(n, c)| n * c),
    }
    if edited == Edited::SurfaceSpeed && v.surface_speed.is_none() {
        v.rpm = None;
    }

    // Then the feed, from the value that leads it.
    let per_rev = match edited {
        Edited::Feed => v.feed.zip(v.rpm.filter(|n| *n > 0.0)).map(|(f, n)| f / n),
        Edited::FeedPerTooth => v.feed_per_tooth.zip(teeth).map(|(t, z)| t * z),
        // A speed change or a per-rev edit: the chip load per revolution leads.
        _ => v.feed_per_rev.or_else(|| v.feed_per_tooth.zip(teeth).map(|(t, z)| t * z)),
    };
    match edited {
        Edited::Feed => {
            v.feed_per_rev = per_rev;
            v.feed_per_tooth = per_rev.zip(teeth).map(|(r, z)| r / z);
        }
        Edited::FeedPerTooth => {
            v.feed_per_rev = per_rev;
            v.feed = per_rev.zip(v.rpm).map(|(r, n)| r * n);
        }
        _ => {
            if per_rev.is_some() {
                v.feed_per_rev = per_rev;
                v.feed_per_tooth = per_rev.zip(teeth).map(|(r, z)| r / z);
                v.feed = per_rev.zip(v.rpm).map(|(r, n)| r * n);
            } else {
                // No chip load to keep: the feed stays and the loads follow it.
                v.feed_per_rev = v.feed.zip(v.rpm.filter(|n| *n > 0.0)).map(|(f, n)| f / n);
                v.feed_per_tooth = v.feed_per_rev.zip(teeth).map(|(r, z)| r / z);
            }
        }
    }
    v
}

/// The linked numbers for stored values (rpm and feed), as a form first shows them.
pub fn from_stored(rpm: Option<f64>, feed: Option<f64>, diameter: f64, flutes: u32) -> Linked {
    relink(Linked { rpm, feed, ..Linked::default() }, Edited::Feed, diameter, flutes)
}

#[cfg(test)]
#[path = "linked_tests.rs"]
mod tests;
