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

/// The tool the boxes are for: its cutting diameter (mm, 0 not known), flute count (0 not
/// known), and for a tap its pitch (mm), which is its feed per revolution.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FeedTool {
    pub diameter: f64,
    pub flutes: u32,
    pub tap_pitch: Option<f64>,
}

/// What the boxes held and the tool when they were last linked, to tell which box the person
/// changed and when a new diameter, flute count or pitch needs the others worked out again.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Seen {
    texts: FeedTexts,
    /// The linked numbers at full precision (SI). Every box but the one being typed in is
    /// linked from these, never read back from its rounded text.
    values: Linked,
    tool: FeedTool,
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
/// The others are linked from the numbers worked out last time, at full precision, not from
/// their rounded text. The first call, or a new diameter, flute count or tap pitch, works the
/// worked-out boxes out again and leaves rpm and feed as they are. The saved boxes (rpm and feed)
/// are never blanked by a value that can't be worked out (no diameter, no flutes). A tap's feed
/// per rev is its pitch, and its feed is rpm x pitch, whatever is typed.
pub fn sync(doc: &Document, texts: &mut FeedTexts, seen: &mut Seen, tool: FeedTool) {
    let (len, surf) = scales(doc);
    let FeedTool { diameter, flutes, tap_pitch } = tool;
    let changed = |a: &str, b: &str| a.trim() != b.trim();
    let pitch = tap_pitch.filter(|p| p.is_finite() && *p > 0.0);
    let fresh = !seen.started || seen.tool != tool;
    // The numbers to link from: last time's, with any saved box the person changed read afresh.
    let mut values = if seen.started { seen.values } else { Linked::default() };
    if !seen.started || changed(&texts.rpm, &seen.texts.rpm) {
        values.rpm = parse(&texts.rpm);
    }
    if !seen.started || changed(&texts.feed, &seen.texts.feed) {
        values.feed = parse(&texts.feed).map(|v| v * len);
    }
    let edited = if fresh {
        Some(Edited::Feed)
    } else if changed(&texts.rpm, &seen.texts.rpm) {
        Some(Edited::Rpm)
    } else if changed(&texts.surface_speed, &seen.texts.surface_speed) {
        values.surface_speed = parse(&texts.surface_speed).map(|v| v * surf);
        Some(Edited::SurfaceSpeed)
    } else if changed(&texts.feed, &seen.texts.feed) {
        Some(Edited::Feed)
    } else if changed(&texts.feed_per_tooth, &seen.texts.feed_per_tooth) {
        values.feed_per_tooth = parse(&texts.feed_per_tooth).map(|v| v * len);
        Some(Edited::FeedPerTooth)
    } else if changed(&texts.feed_per_rev, &seen.texts.feed_per_rev) {
        values.feed_per_rev = parse(&texts.feed_per_rev).map(|v| v * len);
        Some(Edited::FeedPerRev)
    } else {
        None
    };
    if let Some(mut edited) = edited {
        if let Some(p) = pitch {
            // A tap: only the speed is free; the feed follows rpm x pitch.
            values.feed_per_rev = Some(p);
            if !matches!(edited, Edited::Rpm | Edited::SurfaceSpeed) {
                edited = Edited::FeedPerRev;
            }
        }
        // The box being typed in is left as typed; a blank or unreadable one leaves the others.
        let lead_ok = match edited {
            Edited::Rpm => values.rpm.is_some(),
            Edited::SurfaceSpeed => values.surface_speed.is_some(),
            Edited::Feed => true,
            Edited::FeedPerTooth => values.feed_per_tooth.is_some(),
            Edited::FeedPerRev => values.feed_per_rev.is_some(),
        };
        if lead_ok {
            let mut v = relink(values, edited, diameter, flutes);
            // Saved values are never lost to one that can't be worked out.
            v.rpm = v.rpm.or(values.rpm);
            v.feed = v.feed.or(values.feed);
            let load_places = if len > 1.0 { 5 } else { 4 };
            // rpm and feed keep the text they were opened or typed with when the tool changes.
            if !fresh && edited != Edited::Rpm && v.rpm != values.rpm {
                texts.rpm = show(v.rpm, 0);
            }
            if (!fresh || pitch.is_some()) && (edited != Edited::Feed || pitch.is_some()) && v.feed != values.feed {
                texts.feed = show(v.feed.map(|f| f / len), 2);
            }
            if edited != Edited::SurfaceSpeed {
                texts.surface_speed = show(v.surface_speed.map(|s| s / surf), 1);
            }
            if edited != Edited::FeedPerTooth || pitch.is_some() {
                texts.feed_per_tooth = show(v.feed_per_tooth.map(|f| f / len), load_places);
            }
            if edited != Edited::FeedPerRev || pitch.is_some() {
                texts.feed_per_rev = show(v.feed_per_rev.map(|f| f / len), load_places);
            }
            values = v;
        }
    }
    *seen = Seen { texts: texts.clone(), values, tool, started: true };
}

/// A box whose name ends in its unit: in a narrow panel the box gives way to the name, so the unit
/// is still read.
fn named_with_unit(ui: &mut egui::Ui, name: &str, text: &mut String) {
    ui_kit::boxes_row(ui, name, &[""], |ui, _| {
        ui_kit::text_row(ui, name, text, "");
    });
}

/// Draw the linked rows, then link them. `per_rev` shows feed per revolution in place of feed per
/// tooth (drills, taps and other hole tools: `cam_library::linked::per_rev_kind`). A box that
/// can't be worked out for this tool (surface speed with no diameter, feed per tooth with no
/// flute count) is shown as not available; a tap's feed and feed per rev are shown, not typed.
pub fn rows(ui: &mut egui::Ui, doc: &Document, texts: &mut FeedTexts, seen: &mut Seen, tool: FeedTool, per_rev: bool) {
    let inch = length_input::unit(doc) == "in";
    let (surface, feed, tooth, rev) = if inch {
        (tr!("ui.cam_feeds_sfm"), tr!("ui.cam_feeds_ipm"), tr!("ui.cam_feeds_ipt"), tr!("ui.cam_feeds_ipr"))
    } else {
        (tr!("ui.cam_feeds_m_min"), tr!("ui.cam_feeds_mm_min"), tr!("ui.cam_feeds_mm_tooth"), tr!("ui.cam_feeds_mm_rev"))
    };
    let unavailable = tr!("ui.cam_feeds_unavailable");
    let tap = tool.tap_pitch.is_some_and(|p| p.is_finite() && p > 0.0);
    ui_kit::text_row(ui, tr!("ui.cam_op_spindle"), &mut texts.rpm, "");
    if tool.diameter > 0.0 {
        named_with_unit(ui, surface, &mut texts.surface_speed);
    } else {
        ui_kit::value_row(ui, surface, unavailable);
    }
    if tap {
        ui_kit::value_row(ui, feed, &texts.feed);
        ui_kit::value_row(ui, rev, &texts.feed_per_rev);
    } else {
        named_with_unit(ui, feed, &mut texts.feed);
        if per_rev {
            named_with_unit(ui, rev, &mut texts.feed_per_rev);
        } else if tool.flutes > 0 {
            named_with_unit(ui, tooth, &mut texts.feed_per_tooth);
        } else {
            ui_kit::value_row(ui, tooth, unavailable);
        }
    }
    sync(doc, texts, seen, tool);
}

#[cfg(test)]
#[path = "manufacture_feeds_tests.rs"]
mod tests;
