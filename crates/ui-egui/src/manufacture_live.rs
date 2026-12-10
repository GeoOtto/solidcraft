//! Live toolpath updates (George, 2026-12-07: toolpaths generate on their own after an edit).
//! A short pause after the last change to the design, the operations generated before whose
//! toolpaths the change made out of date are made again off the window's thread; a newer change
//! stops that work and starts it over from the newest design. Nothing is written to the design.

/// How long the design must stay unchanged before toolpaths are made again, s: typing "0.25"
/// starts one generate, not three.
pub(crate) const PAUSE_S: f64 = 0.3;

/// Live updates of the saved operations: after an edit to the design (and the pause), the
/// operations generated before whose toolpaths it made out of date are made again.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Saved {
    /// The design's revision as last seen, and when it was first seen (egui's clock, s).
    seen: Option<(u64, f64)>,
    /// The revision last made again for: not again until the design changes.
    tried: Option<u64>,
}

impl Saved {
    /// Whether the design changed since `revision` was seen: work started for an older revision is
    /// stopped and started again from the newest.
    pub(crate) fn changed_since_tried(&self, revision: u64) -> bool {
        self.tried.is_some_and(|t| t != revision)
    }
}

/// Whether the saved operations' toolpaths are due to be made again now: the design at
/// `revision` has stayed unchanged for the pause and was not made for yet. Asks for a repaint
/// when the pause ends.
pub(crate) fn saved_due(ctx: &egui::Context, saved: &mut Saved, revision: u64, now: f64) -> bool {
    if saved.tried == Some(revision) {
        return false;
    }
    match saved.seen {
        Some((r, since)) if r == revision => {
            let wait = PAUSE_S - (now - since);
            if wait > 0.0 {
                ctx.request_repaint_after(std::time::Duration::from_secs_f64(wait));
                false
            } else {
                saved.tried = Some(revision);
                true
            }
        }
        _ => {
            saved.seen = Some((revision, now));
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(PAUSE_S));
            false
        }
    }
}

#[cfg(test)]
#[path = "manufacture_live_tests.rs"]
mod tests;
