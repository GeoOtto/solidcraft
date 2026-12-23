//! The ProShop number of a fixture saved from its pieces (George, 2026-12-22: "save that as a
//! fixture number in proshop"): the rows under Save as one fixture. The save leaves the ask in the
//! library, the shop's ProShop tools answer it, and the answer is read back here off the window's
//! thread. Nothing here writes to ProShop. Not offered while the engine says ProShop can't read
//! the asks yet.

#![cfg_attr(target_arch = "wasm32", allow(dead_code))]

use serde_json::{Value, json};
use solidcraft_engine::cmd::manufacture_built_fixtures::{PROSHOP_READS_BUILT, numbers_in};

use crate::ui_kit;

/// Seconds between two looks for an answer while a saved fixture waits for one.
const LOOK_EVERY: f64 = 30.0;

/// A saved fixture that asked for a number.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Asked {
    id: String,
    number: Option<String>,
    problem: Option<String>,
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
    }

    /// Takes the engine's answer about `folder`.
    fn take(&mut self, answer: &Value) {
        let text = |v: &Value, k: &str| v[k].as_str().map(str::to_string);
        self.asked = answer["fixtures"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|v| Asked { id: text(v, "id").unwrap_or_default(), number: text(v, "number"), problem: text(v, "problem") })
            .collect();
    }

    /// Whether to look again at `now` seconds: a new folder, just after a save, or while one waits.
    fn due(&self, folder: &str, now: f64) -> bool {
        match &self.looked {
            Some((f, at)) if f == folder => now - at >= LOOK_EVERY && self.asked.iter().any(|a| a.number.is_none()),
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
        n.looked = Some((folder.to_string(), now));
    }
    if n.asked.iter().any(|a| a.number.is_none()) {
        ctx.request_repaint_after(std::time::Duration::from_secs_f64(LOOK_EVERY));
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
        match (&a.number, &a.problem) {
            (Some(number), _) => {
                ui_kit::text(ui, &tr!("ui.cam.fix_number_is", number = number.as_str()), ui_kit::Text::Note("cam_fix_number"));
                return;
            }
            (None, Some(why)) => {
                ui_kit::text(ui, &tr!("ui.cam.fix_number_problem", why = why.as_str()), ui_kit::Text::Error("cam_fix_number"));
            }
            (None, None) => {
                ui_kit::text(ui, tr!("ui.cam.fix_number_waits"), ui_kit::Text::Note("cam_fix_number"));
                return;
            }
        }
    }
    ui_kit::checkbox(ui, tr!("ui.cam.fix_number_ask"), &mut n.ask).on_hover_text(tr!("ui.cam.fix_number_ask_tip"));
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
        n.looked = Some(("K".into(), 0.0));
        n.take(&json!({"fixtures": [{"id": "two", "name": "Two"}], "problems": []}));
        assert!(!n.due("K", 10.0) && n.due("K", 30.0) && n.due("L", 10.0));
        n.take(&json!({"fixtures": [{"id": "two", "name": "Two", "number": "0123"}], "problems": []}));
        assert!(!n.due("K", 90.0));
        n.saved();
        assert!(n.due("K", 90.0));
    }

    #[test]
    fn nothing_is_asked_until_proshop_reads_the_asks() {
        let n = Number { ask: true, typed: " 0123 ".into(), ..Number::default() };
        let want = PROSHOP_READS_BUILT.then(|| json!({"ask": "existing", "fixture_number": "0123"}));
        assert_eq!(n.param(), want);
        assert_eq!(Number::default().param(), None);
    }
}
