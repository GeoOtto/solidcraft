//! Stage times for speed work (Iggy 2026-12-17): with `MILLMOLD_STAGE_TIMES` set in the
//! environment, the 3D finishing strategies print how long each stage took (wall time) on the
//! error output, one line per stage, `[stage] <what>: <seconds> s`. Off, nothing is timed.

use std::sync::OnceLock;
use std::time::Instant;

/// Whether stage times are printed (`MILLMOLD_STAGE_TIMES` set).
pub fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("MILLMOLD_STAGE_TIMES").is_some())
}

/// Prints one stage's time on the error output: a switch for speed runs, off unless asked for.
#[allow(clippy::print_stderr)]
pub fn print(what: &str, seconds: f64) {
    if on() {
        eprintln!("[stage] {what}: {seconds:.3} s");
    }
}

/// Wall time summed by stage: [`Clock::lap`] adds the time since the last lap to a stage,
/// [`Clock::report`] prints the sums in the order the stages were first met.
pub struct Clock {
    name: &'static str,
    last: Option<Instant>,
    sums: Vec<(&'static str, f64)>,
}

impl Clock {
    pub fn new(name: &'static str) -> Clock {
        Clock { name, last: on().then(Instant::now), sums: Vec::new() }
    }

    pub fn lap(&mut self, stage: &'static str) {
        let Some(t) = self.last else { return };
        let now = Instant::now();
        let d = now.duration_since(t).as_secs_f64();
        match self.sums.iter_mut().find(|(n, _)| *n == stage) {
            Some(s) => s.1 += d,
            None => self.sums.push((stage, d)),
        }
        self.last = Some(now);
    }

    pub fn report(&self) {
        for (stage, d) in &self.sums {
            print(&format!("{}: {stage}", self.name), *d);
        }
    }
}
