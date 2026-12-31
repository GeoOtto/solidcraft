//! The ProShop number of a fixture saved from its pieces (George, 2026-12-22: "save that as a
//! fixture number in proshop"): the rows under Save as one fixture. The save leaves the ask in the
//! library, the shop's ProShop tools answer it, and the answer is read back here off the window's
//! thread. Nothing here writes to ProShop. Not offered while the engine says ProShop can't read
//! the asks yet.

#![cfg_attr(target_arch = "wasm32", allow(dead_code))]

use serde_json::{Value, json};
use solidcraft_engine::cmd::manufacture_built_fixtures::{PROSHOP_READS_BUILT, numbers_in};

use crate::ui_kit::{self, BackingTooltipExt as _};

/// Seconds between the first two looks for an answer while a saved fixture waits for one. Each
/// wait after that is twice as long, up to [`LOOK_SLOWEST`].
const LOOK_FIRST: f64 = 30.0;
const LOOK_SLOWEST: f64 = 960.0;

/// A saved fixture that asked for a number.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Asked {
    id: String,
    number: Option<String>,
    waits: bool,
    problem: Option<String>,
}

impl Asked {
    /// An answer can still come by itself. After a problem, a person asks again.
    fn waiting(&self) -> bool {
        self.waits && self.problem.is_none()
    }
}

/// The number rows.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Number {
    /// Ticked: the save asks for a number.
    pub ask: bool,
    /// The number of a fixture ProShop has already; empty asks for the next one.
    pub typed: String,
    asked: Vec<Asked>,
    /// The library folder last looked in, and when; `None` looks at once.
    looked: Option<(String, f64)>,
    /// How many looks this wait has had.
    looks: i32,
}

impl Number {
    /// What the save is given; `None` asks for nothing.
    pub(crate) fn param(&self) -> Option<Value> {
        if !PROSHOP_READS_BUILT || !self.ask {
            return None;
        }
        let typed = self.typed.trim();
        Some(if typed.is_empty() { json!({"ask": "new"}) } else { json!({"ask": "existing", "fixture_number": typed}) })
    }

    /// After a save: the ask is in, and the next look is due.
    pub(crate) fn saved(&mut self) {
        self.ask = false;
        self.typed.clear();
        self.looked = None;
        self.looks = 0;
    }

    /// Seconds from the last look to the next.
    fn every(&self) -> f64 {
        (1..self.looks).fold(LOOK_FIRST, |s, _| (s * 2.0).min(LOOK_SLOWEST))
    }

    /// A look at `folder` begins at `now`.
    fn look_begins(&mut self, folder: &str, now: f64) {
        let same = self.looked.as_ref().is_some_and(|(f, _)| f == folder);
        self.looks = if same { self.looks.saturating_add(1).min(100) } else { 1 };
        self.looked = Some((folder.to_string(), now));
    }

    /// Takes the engine's answer about `folder`.
    fn take(&mut self, answer: &Value) {
        let text = |v: &Value, k: &str| v[k].as_str().map(str::to_string);
        self.asked = answer["fixtures"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|v| Asked {
                id: text(v, "id").unwrap_or_default(),
                number: text(v, "number"),
                waits: v["waits"] == true,
                problem: text(v, "problem"),
            })
            .collect();
    }

    /// Whether to look again at `now` seconds: a new folder, just after a save, or while one waits.
    fn due(&self, folder: &str, now: f64) -> bool {
        match &self.looked {
            Some((f, at)) if f == folder => now - at >= self.every() && self.asked.iter().any(Asked::waiting),
            _ => true,
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
type Look = (String, crate::starting::Worker<Option<Value>>);

#[cfg(not(target_arch = "wasm32"))]
thread_local! {
    static LOOK: std::cell::RefCell<Option<Look>> = const { std::cell::RefCell::new(None) };
}

/// Reads ProShop's answers in `folder` when it is time to, on a thread.
#[cfg(not(target_arch = "wasm32"))]
fn look(ctx: &egui::Context, n: &mut Number, folder: &str) {
    use crate::starting::Poll;
    let now = ctx.input(|i| i.time);
    let polled = LOOK.with(|l| l.borrow().as_ref().map(|(f, w)| (f == folder, w.poll())));
    match polled {
        Some((_, Poll::Running)) => return,
        Some((ours, answer)) => {
            LOOK.with(|l| l.borrow_mut().take());
            if let (true, Poll::Done(Some(answer))) = (ours, answer) {
                n.take(&answer);
            }
        }
        None => {}
    }
    if n.due(folder, now) {
        let of = folder.to_string();
        if let Ok(worker) = crate::starting::Worker::spawn("fixture numbers", ctx.clone(), move || numbers_in(&of).ok()) {
            LOOK.with(|l| *l.borrow_mut() = Some((folder.to_string(), worker)));
        }
        n.look_begins(folder, now);
    }
    if n.asked.iter().any(Asked::waiting) {
        ctx.request_repaint_after(std::time::Duration::from_secs_f64(n.every()));
    }
}

/// The rows, for the saved fixture `id` the typed name is, or a new one.
pub(crate) fn show(ui: &mut egui::Ui, n: &mut Number, folder: &str, id: Option<&str>) {
    if !PROSHOP_READS_BUILT {
        return;
    }
    #[cfg(not(target_arch = "wasm32"))]
    look(ui.ctx(), n, folder);
    rows(ui, n, id);
}

fn rows(ui: &mut egui::Ui, n: &mut Number, id: Option<&str>) {
    let asked = id.and_then(|id| n.asked.iter().find(|a| a.id == id));
    if let Some(a) = asked {
        if let Some(number) = &a.number {
            ui_kit::text(ui, &tr!("ui.cam.fix_number_is", number = number.as_str()), ui_kit::Text::Note("cam_fix_number"));
        }
        if a.waiting() {
            ui_kit::text(ui, tr!("ui.cam.fix_number_waits"), ui_kit::Text::Note("cam_fix_number_waits"));
            return;
        }
        let Some(why) = &a.problem else { return };
        ui_kit::text(ui, &tr!("ui.cam.fix_number_problem", why = why.as_str()), ui_kit::Text::Error("cam_fix_number_problem"));
    }
    ui_kit::checkbox(ui, tr!("ui.cam.fix_number_ask"), &mut n.ask).backing_on_hover_text(tr!("ui.cam.fix_number_ask_tip"));
    if n.ask {
        ui_kit::text_row(ui, tr!("ui.cam.fix_number_typed"), &mut n.typed, tr!("ui.cam.fix_number_typed_hint"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_waiting_fixture_is_looked_for_again_and_an_answered_one_is_not() {
        let mut n = Number::default();
        assert!(n.due("K", 0.0));
        n.look_begins("K", 0.0);
        n.take(&json!({"fixtures": [{"id": "two", "name": "Two", "waits": true}], "problems": []}));
        assert!(!n.due("K", 10.0) && n.due("K", 30.0) && n.due("L", 10.0));
        // Each wait is longer than the last, and never more than sixteen minutes.
        n.look_begins("K", 30.0);
        assert!(!n.due("K", 60.0) && n.due("K", 90.0));
        for _ in 0..200 {
            n.look_begins("K", 1000.0);
        }
        assert!(!n.due("K", 1900.0) && n.due("K", 1960.0));
        // One with a number can wait for another. After a problem nobody looks again by itself.
        n.take(&json!({"fixtures": [{"id": "two", "name": "Two", "number": "0123", "waits": true}], "problems": []}));
        assert!(n.due("K", 1960.0));
        n.take(&json!({"fixtures": [{"id": "two", "name": "Two", "waits": true, "problem": "no such fixture"}], "problems": []}));
        assert!(!n.due("K", 9000.0));
        n.take(&json!({"fixtures": [{"id": "two", "name": "Two", "number": "0123", "waits": false}], "problems": []}));
        assert!(!n.due("K", 9000.0));
        n.saved();
        assert!(n.due("K", 9000.0) && n.every() == 30.0);
    }

    #[test]
    fn nothing_is_asked_until_proshop_reads_the_asks() {
        let n = Number { ask: true, typed: " 0123 ".into(), ..Number::default() };
        let want = PROSHOP_READS_BUILT.then(|| json!({"ask": "existing", "fixture_number": "0123"}));
        assert_eq!(n.param(), want);
        assert_eq!(Number::default().param(), None);
    }
}
