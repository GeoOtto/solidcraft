//! Linked speeds and feeds rows, shared by the tool form and the operation form: spindle speed
//! beside surface speed, and the cutting feed beside feed per tooth (milling tools) or feed per
//! revolution (drills, taps and other hole tools). Typing any one works out the others
//! (`cam_library::linked`), so a programmer can work in SFM and chip load as they do in Fusion
//! (George, 2026-12-06). Shown in the design's unit: SFM, IPM, IPT and IPR in an inch design.

use solidcraft_cam_library::linked::{Edited, Linked, relink};
use solidcraft_engine::doc::Document;

use crate::length_input;
use crate::ui_kit;

/// The texts of the linked boxes. `rpm` and `feed` are what is saved; the others are worked out.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FeedTexts {
    pub rpm: String,
    pub surface_speed: String,
    pub feed: String,
    pub feed_per_tooth: String,
    pub feed_per_rev: String,
}

/// What the boxes held and the tool's size when they were last linked, to tell which box the
/// person changed and when a new diameter or flute count needs the loads worked out again.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Seen {
    texts: FeedTexts,
    diameter: f64,
    flutes: u32,
    started: bool,
}

/// The design's units: mm per shown length unit, and m/min per shown surface speed unit.
fn scales(doc: &Document) -> (f64, f64) {
    if length_input::unit(doc) == "in" { (25.4, 0.3048) } else { (1.0, 1.0) }
}

fn parse(text: &str) -> Option<f64> {
    let t = text.trim();
    if t.is_empty() {
        return None;
    }
    t.parse::<f64>().ok().filter(|v| v.is_finite() && *v >= 0.0)
}

/// A number as a box shows it: `places` decimals, trailing zeros dropped.
fn show(v: Option<f64>, places: usize) -> String {
    match v {
        Some(v) if v.is_finite() => {
            let s = format!("{v:.places$}");
            if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.').to_string() } else { s }
        }
        _ => String::new(),
    }
}

/// Link the boxes after a frame: the box that changed leads, the others are written from it.
/// The first call, or a new `diameter` (mm) or `flutes`, works the others out from rpm and feed,
/// which are never rewritten then.
pub fn sync(doc: &Document, texts: &mut FeedTexts, seen: &mut Seen, diameter: f64, flutes: u32) {
    let (len, surf) = scales(doc);
    let changed = |a: &str, b: &str| a.trim() != b.trim();
    let edited = if !seen.started || seen.diameter != diameter || seen.flutes != flutes {
        Some(Edited::Feed)
    } else if changed(&texts.rpm, &seen.texts.rpm) {
        Some(Edited::Rpm)
    } else if changed(&texts.surface_speed, &seen.texts.surface_speed) {
        Some(Edited::SurfaceSpeed)
    } else if changed(&texts.feed, &seen.texts.feed) {
        Some(Edited::Feed)
    } else if changed(&texts.feed_per_tooth, &seen.texts.feed_per_tooth) {
        Some(Edited::FeedPerTooth)
    } else if changed(&texts.feed_per_rev, &seen.texts.feed_per_rev) {
        Some(Edited::FeedPerRev)
    } else {
        None
    };
    if let Some(edited) = edited {
        let values = Linked {
            rpm: parse(&texts.rpm),
            surface_speed: parse(&texts.surface_speed).map(|v| v * surf),
            feed: parse(&texts.feed).map(|v| v * len),
            feed_per_tooth: parse(&texts.feed_per_tooth).map(|v| v * len),
            feed_per_rev: parse(&texts.feed_per_rev).map(|v| v * len),
        };
        let v = relink(values, edited, diameter, flutes);
        let load_places = if len > 1.0 { 4 } else { 3 };
        // The box being typed in is left as typed; a blank or unreadable one leaves the others.
        let lead_ok = match edited {
            Edited::Rpm => values.rpm.is_some(),
            Edited::SurfaceSpeed => values.surface_speed.is_some(),
            Edited::Feed => true,
            Edited::FeedPerTooth => values.feed_per_tooth.is_some(),
            Edited::FeedPerRev => values.feed_per_rev.is_some(),
        };
        if lead_ok {
            if edited != Edited::Rpm {
                texts.rpm = show(v.rpm, 0);
            }
            if edited != Edited::SurfaceSpeed {
                texts.surface_speed = show(v.surface_speed.map(|s| s / surf), 1);
            }
            if edited != Edited::Feed {
                texts.feed = show(v.feed.map(|f| f / len), 2);
            }
            if edited != Edited::FeedPerTooth {
                texts.feed_per_tooth = show(v.feed_per_tooth.map(|f| f / len), load_places);
            }
            if edited != Edited::FeedPerRev {
                texts.feed_per_rev = show(v.feed_per_rev.map(|f| f / len), load_places);
            }
        }
    }
    *seen = Seen { texts: texts.clone(), diameter, flutes, started: true };
}

/// Draw the linked rows, then link them. `per_rev` shows feed per revolution in place of feed per
/// tooth (drills, taps and other hole tools: `cam_library::linked::per_rev_kind`).
pub fn rows(ui: &mut egui::Ui, doc: &Document, texts: &mut FeedTexts, seen: &mut Seen, diameter: f64, flutes: u32, per_rev: bool) {
    let inch = length_input::unit(doc) == "in";
    let (surface, feed, tooth, rev) = if inch {
        (tr!("ui.cam_feeds_sfm"), tr!("ui.cam_feeds_ipm"), tr!("ui.cam_feeds_ipt"), tr!("ui.cam_feeds_ipr"))
    } else {
        (tr!("ui.cam_feeds_m_min"), tr!("ui.cam_feeds_mm_min"), tr!("ui.cam_feeds_mm_tooth"), tr!("ui.cam_feeds_mm_rev"))
    };
    ui_kit::text_row(ui, tr!("ui.cam_op_spindle"), &mut texts.rpm, "");
    ui_kit::text_row(ui, surface, &mut texts.surface_speed, "");
    ui_kit::text_row(ui, feed, &mut texts.feed, "");
    if per_rev {
        ui_kit::text_row(ui, rev, &mut texts.feed_per_rev, "");
    } else {
        ui_kit::text_row(ui, tooth, &mut texts.feed_per_tooth, "");
    }
    sync(doc, texts, seen, diameter, flutes);
}

#[cfg(test)]
#[path = "manufacture_feeds_tests.rs"]
mod tests;
