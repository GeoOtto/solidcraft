//! What is being done about each toolpath: asked for, waiting, being made, stopped or failed, and
//! what was asked to happen after. One of these for each open design, kept beside the Manufacture
//! window and not in it, since the panel takes that window out of the app while it draws.
//!
//! Every change comes in through [`Work::step`], which gives back what to do about it. It has no
//! window, no thread and no clock in it, so each pair of state and event is tested by itself.
//!
//! `K` is what a toolpath is made from: a stop or a reason holds for the values it was given for
//! and never shows on new ones.

use std::collections::BTreeMap;

/// Who asked for toolpaths. A person's ask goes ahead of what live updates make by themselves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Who {
    Person,
    Live,
}

/// Which job a report is of: a late one, from a job let go of after a Stop, names an old number and
/// touches nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Number(u64);

/// What a toolpath waits for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum WaitsFor {
    /// Its turn.
    Turn,
    /// Work stopped before it to end.
    StoppedWork,
}

/// What is being done about one toolpath.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Doing<K> {
    Waiting(WaitsFor),
    /// How far along it is, 0 to 1.
    Making(f64),
    /// A person stopped it: nothing makes it by itself while its own values are those `of` it then.
    Stopped {
        of: K,
    },
    /// It could not be made of these values, and why.
    Failed {
        of: K,
        why: String,
    },
}

/// How the making of one toolpath ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Ended {
    /// It is in the design's own toolpaths now, one that nothing could be cut for included.
    Made,
    Stopped,
    Failed(String),
}

/// A Simulate asked for while toolpaths of its setup were not made yet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Then {
    pub setup: String,
    /// The operation it starts at.
    pub from: Option<String>,
    /// Those it waits for.
    pub toolpaths: Vec<String>,
}

#[derive(Clone, Debug)]
pub(crate) enum Event<K> {
    /// These toolpaths are wanted, `first` before the others.
    Asked { who: Who, toolpaths: Vec<(String, K)>, first: Option<String> },
    /// The job could not start.
    Refused { job: Number, why: String },
    /// It waits for work stopped before it to end, or doesn't any more.
    Held { job: Number, held: bool },
    /// One of its toolpaths is this far along; the first says it has started.
    Progress { job: Number, operation: String, fraction: f64 },
    /// One of its toolpaths is done with.
    Ended { job: Number, operation: String, how: Ended },
    /// Nothing more comes from the job. What it said nothing of was lost with it: `why`.
    Over { job: Number, why: String },
    /// A person pressed Stop.
    StopPressed,
    /// Nothing may be made by itself now (the fixture folder can't be reached).
    LiveOff,
    /// The design as it is now: every toolpath in it, and its values.
    Design { now: Vec<(String, K)> },
    /// The open form makes `operation` itself, from newer values than a job has.
    TakenOver { operation: String },
    /// The form was saved while its toolpath was being made: that goes on as `operation`'s own.
    HandedOver { operation: String, of: K },
    /// Simulate was pressed.
    Simulate(Then),
}

/// What to do about an [`Event`].
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Do {
    /// Start making these, in this order of the program, `first` before the others.
    Start { job: Number, who: Who, toolpaths: Vec<String>, first: Option<String> },
    /// Tell the job to stop: what it finishes is kept, the rest is not waited for.
    Stop { job: Number },
    /// Tell the job to stop making one of its toolpaths and go on with the others.
    StopOne { job: Number, operation: String },
    /// The open form's own work goes on under this number, beside any other.
    TakeOver { job: Number, operation: String },
    /// Play this now.
    Simulate(Then),
    /// The Simulate that waited is off: this toolpath was stopped.
    SimulateOff { setup: String, because: String },
}

#[derive(Clone, Debug)]
struct Ask<K> {
    who: Who,
    toolpaths: Vec<(String, K)>,
    first: Option<String>,
}

/// A job in hand.
#[derive(Clone, Debug)]
struct Job<K> {
    number: Number,
    who: Who,
    /// It began in the open form, so it may go on beside another.
    from_form: bool,
    /// Those not done with yet.
    left: Vec<(String, K)>,
}

/// What is being done about the toolpaths of one design.
#[derive(Clone, Debug)]
pub(crate) struct Work<K> {
    doing: BTreeMap<String, Doing<K>>,
    /// Asked for and not started, in turn.
    asks: Vec<Ask<K>>,
    /// One started here, and beside it those begun in a form.
    jobs: Vec<Job<K>>,
    then: Option<Then>,
    next: u64,
}

/// What a toolpath is made from.
pub(crate) trait Made: Clone + PartialEq {
    /// Whether the toolpath's own values are the same in both, whatever it reads of others. A Stop
    /// holds for these: another toolpath's edit doesn't start one a person stopped.
    fn same_values(&self, other: &Self) -> bool;
}

impl<K> Default for Work<K> {
    fn default() -> Self {
        Work { doing: BTreeMap::new(), asks: Vec::new(), jobs: Vec::new(), then: None, next: 0 }
    }
}

impl<K: Made> Work<K> {
    /// What is being done about `operation`'s toolpath; `None`: nothing.
    pub(crate) fn of(&self, operation: &str) -> Option<&Doing<K>> {
        self.doing.get(operation)
    }

    /// Whether `operation`'s toolpath is on its way: waiting its turn or being made.
    pub(crate) fn on_its_way(&self, operation: &str) -> bool {
        matches!(self.doing.get(operation), Some(Doing::Waiting(_) | Doing::Making(_)))
    }

    /// Whether anything is.
    pub(crate) fn busy(&self) -> bool {
        !self.jobs.is_empty() || !self.asks.is_empty()
    }

    /// Whether it holds anything an edit to the design may change.
    pub(crate) fn idle(&self) -> bool {
        self.doing.is_empty() && self.then.is_none()
    }

    /// Whether live updates' own work is on its way.
    pub(crate) fn live(&self) -> bool {
        self.jobs.iter().any(|j| j.who == Who::Live && !j.from_form) || self.asks.iter().any(|a| a.who == Who::Live)
    }

    /// Whether `job` has anything left to make.
    pub(crate) fn has_job(&self, job: Number) -> bool {
        self.jobs.iter().any(|j| j.number == job)
    }

    /// Whether `operation` made from `of` is what is on its way.
    pub(crate) fn wants(&self, operation: &str, of: &K) -> bool {
        self.in_hand().chain(self.asks.iter().flat_map(|a| &a.toolpaths)).any(|(o, k)| o == operation && k == of)
    }

    /// The Simulate that waits, if one does.
    pub(crate) fn then(&self) -> Option<&Then> {
        self.then.as_ref()
    }

    /// Those a person's Stop left unmade.
    pub(crate) fn stopped(&self) -> impl Iterator<Item = &str> {
        self.doing.iter().filter(|(_, d)| matches!(d, Doing::Stopped { .. })).map(|(o, _)| o.as_str())
    }

    /// Takes `event` in, and says what to do about it.
    #[must_use]
    pub(crate) fn step(&mut self, event: Event<K>) -> Vec<Do> {
        let mut out = Vec::new();
        match event {
            Event::Asked { who, toolpaths, first } => self.asked(who, toolpaths, first, &mut out),
            Event::Refused { job, why } | Event::Over { job, why } => {
                if let Some(at) = self.jobs.iter().position(|j| j.number == job) {
                    let over = self.jobs.remove(at);
                    for (operation, of) in over.left {
                        self.doing.insert(operation, Doing::Failed { of, why: why.clone() });
                    }
                }
            }
            Event::Held { job, held } => {
                if let Some(j) = self.jobs.iter().find(|j| j.number == job) {
                    let (was, is) = if held { (WaitsFor::Turn, WaitsFor::StoppedWork) } else { (WaitsFor::StoppedWork, WaitsFor::Turn) };
                    for (operation, _) in &j.left {
                        if let Some(d) = self.doing.get_mut(operation).filter(|d| **d == Doing::Waiting(was.clone())) {
                            *d = Doing::Waiting(is.clone());
                        }
                    }
                }
            }
            Event::Progress { job, operation, fraction } => {
                if self.has(job, &operation) {
                    // Never back: a piece reported late from another thread can't undo progress.
                    let was = if let Some(Doing::Making(f)) = self.doing.get(&operation) { *f } else { 0.0 };
                    self.doing.insert(operation, Doing::Making(was.max(fraction.clamp(0.0, 1.0))));
                }
            }
            Event::Ended { job, operation, how } => self.ended(job, &operation, how),
            Event::StopPressed => self.stop_pressed(&mut out),
            Event::LiveOff => {
                self.stop_live(&mut out);
                self.drop_live_asks();
            }
            Event::Design { now } => self.design(&now, &mut out),
            Event::TakenOver { operation } => {
                if let Some(job) = self.drop_from_job(&operation) {
                    out.push(Do::StopOne { job, operation: operation.clone() });
                }
                for ask in &mut self.asks {
                    ask.toolpaths.retain(|(o, _)| *o != operation);
                }
                self.doing.remove(&operation);
            }
            Event::HandedOver { operation, of } => {
                // Whoever else was at it, or asked for it: this is the one wanted.
                if let Some(job) = self.drop_from_job(&operation) {
                    out.push(Do::StopOne { job, operation: operation.clone() });
                }
                for ask in &mut self.asks {
                    ask.toolpaths.retain(|(o, _)| *o != operation);
                }
                self.next += 1;
                let number = Number(self.next);
                self.doing.insert(operation.clone(), Doing::Making(0.0));
                out.push(Do::TakeOver { job: number, operation: operation.clone() });
                self.jobs.push(Job { number, who: Who::Live, from_form: true, left: vec![(operation, of)] });
            }
            Event::Simulate(mut then) => {
                // One stopped before this press is left out of what plays, and not waited for.
                then.toolpaths.retain(|o| self.on_its_way(o));
                self.then = Some(then);
            }
        }
        self.go_on(&mut out);
        out
    }

    fn has(&self, job: Number, operation: &str) -> bool {
        self.jobs.iter().any(|j| j.number == job && j.left.iter().any(|(o, _)| o == operation))
    }

    /// What the jobs in hand have left, with its values.
    fn in_hand(&self) -> impl Iterator<Item = &(String, K)> {
        self.jobs.iter().flat_map(|j| &j.left)
    }

    /// The job that has `operation` is done with it: its number, if one had it.
    fn drop_from_job(&mut self, operation: &str) -> Option<Number> {
        self.jobs.iter_mut().find_map(|job| {
            let at = job.left.iter().position(|(o, _)| o == operation)?;
            job.left.remove(at);
            Some(job.number)
        })
    }

    fn asked(&mut self, who: Who, mut toolpaths: Vec<(String, K)>, first: Option<String>, out: &mut Vec<Do>) {
        // Live updates' own job gives way to a person's ask, unless all it makes is asked for too:
        // then it goes on as theirs, with what it has done so far.
        if who == Who::Person
            && let Some(at) = self.jobs.iter().position(|j| j.who == Who::Live && !j.from_form)
            && let Some(job) = self.jobs.get_mut(at)
        {
            if job.left.iter().all(|t| toolpaths.contains(t)) {
                job.who = Who::Person;
            } else {
                self.stop_live(out);
            }
        }
        // On its way already, as it is wanted.
        toolpaths.retain(|t| !self.in_hand().any(|l| l == t));
        match who {
            Who::Live => {
                // Not what a person stopped, nor what can't be made, while nothing has changed.
                toolpaths.retain(|(o, k)| match self.doing.get(o) {
                    Some(Doing::Stopped { of }) => !of.same_values(k),
                    Some(Doing::Failed { of, .. }) => of != k,
                    _ => true,
                });
                // A person waits for these already.
                toolpaths.retain(|t| !self.asks.iter().any(|a| a.who == Who::Person && a.toolpaths.contains(t)));
                // One list of what live updates want: the newest.
                self.drop_live_asks();
            }
            Who::Person => {
                for ask in &mut self.asks {
                    ask.toolpaths.retain(|(o, _)| !toolpaths.iter().any(|(t, _)| t == o));
                }
            }
        }
        if toolpaths.is_empty() {
            return;
        }
        for (operation, _) in &toolpaths {
            if !self.in_hand().any(|(o, _)| o == operation) {
                self.doing.insert(operation.clone(), Doing::Waiting(WaitsFor::Turn));
            }
        }
        // A person's before live updates', in the order asked.
        let at = if who == Who::Person { self.asks.iter().position(|a| a.who == Who::Live) } else { None };
        self.asks.insert(at.unwrap_or(self.asks.len()), Ask { who, toolpaths, first });
    }

    /// Stops what live updates began, and says nothing of what it left.
    fn stop_live(&mut self, out: &mut Vec<Do>) {
        let Some(at) = self.jobs.iter().position(|j| j.who == Who::Live && !j.from_form) else { return };
        let job = self.jobs.remove(at);
        out.push(Do::Stop { job: job.number });
        for (operation, _) in job.left {
            self.doing.remove(&operation);
        }
    }

    fn drop_live_asks(&mut self) {
        let old: Vec<_> = self.asks.extract_if(.., |a| a.who == Who::Live).flat_map(|a| a.toolpaths).collect();
        for (operation, _) in old {
            if !self.in_hand().any(|(o, _)| *o == operation) {
                self.doing.remove(&operation);
            }
        }
    }

    fn ended(&mut self, job: Number, operation: &str, how: Ended) {
        if !self.has(job, operation) {
            return;
        }
        let of = self.in_hand().find(|(o, _)| o == operation).map(|(_, k)| k.clone());
        self.drop_from_job(operation);
        match (how, of) {
            // Stopped with nobody pressing Stop (an edit): nothing to say of it.
            (Ended::Made | Ended::Stopped, _) | (_, None) => {
                self.doing.remove(operation);
            }
            (Ended::Failed(why), Some(of)) => {
                self.doing.insert(operation.to_string(), Doing::Failed { of, why });
            }
        }
    }

    /// Stop is for all that is on its way, not only the job in hand.
    fn stop_pressed(&mut self, out: &mut Vec<Do>) {
        let jobs = std::mem::take(&mut self.jobs);
        out.extend(jobs.iter().map(|j| Do::Stop { job: j.number }));
        let left = jobs.into_iter().flat_map(|j| j.left).chain(self.asks.drain(..).flat_map(|a| a.toolpaths));
        for (operation, of) in left {
            self.doing.insert(operation, Doing::Stopped { of });
        }
    }

    fn design(&mut self, now: &[(String, K)], out: &mut Vec<Do>) {
        let is = |operation: &str| now.iter().find(|(o, _)| o == operation).map(|(_, k)| k);
        // Being made from values that are no longer the design's, or gone from it.
        let old = self.jobs.iter().flat_map(|j| j.left.iter().map(|(o, k)| (o, k, j.who == Who::Person)));
        let old: Vec<(String, bool)> = old.filter(|(o, k, _)| is(o) != Some(k)).map(|(o, _, person)| (o.clone(), person)).collect();
        // Asked by a person, it is still wanted, as it is now.
        for (operation, person) in old {
            if let Some(job) = self.drop_from_job(&operation) {
                out.push(Do::StopOne { job, operation: operation.clone() });
            }
            self.doing.remove(&operation);
            if let Some(k) = is(&operation).filter(|_| person) {
                self.asked(Who::Person, vec![(operation.clone(), k.clone())], None, out);
            }
        }
        for ask in &mut self.asks {
            ask.toolpaths = std::mem::take(&mut ask.toolpaths).into_iter().filter_map(|(o, _)| is(&o).cloned().map(|k| (o, k))).collect();
        }
        self.doing.retain(|operation, d| match (is(operation), d) {
            (None, _) => false,
            (Some(k), Doing::Stopped { of }) => of.same_values(k),
            (Some(k), Doing::Failed { of, .. }) => of == k,
            (Some(_), _) => true,
        });
        if let Some(then) = &mut self.then {
            then.toolpaths.retain(|o| is(o).is_some());
        }
    }

    /// Starts what is next, once nothing is in hand; then plays what waited for it.
    fn go_on(&mut self, out: &mut Vec<Do>) {
        self.jobs.retain(|j| !j.left.is_empty());
        self.asks.retain(|a| !a.toolpaths.is_empty());
        // Asked for again with other values while the job had it: it still waits, whatever became
        // of the old one.
        for (operation, _) in self.asks.iter().flat_map(|a| &a.toolpaths) {
            if !matches!(self.doing.get(operation), Some(Doing::Waiting(_) | Doing::Making(_))) {
                self.doing.insert(operation.clone(), Doing::Waiting(WaitsFor::Turn));
            }
        }
        if self.jobs.is_empty() && !self.asks.is_empty() {
            let Ask { who, toolpaths, first } = self.asks.remove(0);
            self.next += 1;
            let number = Number(self.next);
            out.push(Do::Start { job: number, who, toolpaths: toolpaths.iter().map(|(o, _)| o.clone()).collect(), first });
            self.jobs.push(Job { number, who, from_form: false, left: toolpaths });
        }
        let Some(then) = &self.then else { return };
        let off = then.toolpaths.iter().find(|o| matches!(self.doing.get(*o), Some(Doing::Stopped { .. }))).cloned();
        if let Some(because) = off {
            let setup = then.setup.clone();
            self.then = None;
            out.push(Do::SimulateOff { setup, because });
        } else if !then.toolpaths.iter().any(|o| self.on_its_way(o)) {
            out.extend(self.then.take().map(Do::Simulate));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Its tens are the toolpath's own values, its ones what it reads of others.
    impl Made for u8 {
        fn same_values(&self, other: &Self) -> bool {
            self / 10 == other / 10
        }
    }

    fn list(of: &[(&str, u8)]) -> Vec<(String, u8)> {
        of.iter().map(|(o, k)| (o.to_string(), *k)).collect()
    }

    fn asked(who: Who, of: &[(&str, u8)]) -> Event<u8> {
        Event::Asked { who, toolpaths: list(of), first: None }
    }

    /// The number of the job an answer starts, and what it makes.
    fn started(out: &[Do]) -> (Number, Vec<String>) {
        let found = out.iter().find_map(|d| match d {
            Do::Start { job, toolpaths, .. } => Some((*job, toolpaths.clone())),
            _ => None,
        });
        found.expect("a job starts")
    }

    fn made(job: Number, operation: &str) -> Event<u8> {
        Event::Ended { job, operation: operation.into(), how: Ended::Made }
    }

    #[test]
    fn a_second_generate_waits_its_turn() {
        let mut w = Work::default();
        let (one, _) = started(&w.step(asked(Who::Person, &[("a", 1)])));
        assert_eq!(w.step(asked(Who::Person, &[("a", 1), ("b", 1)])), [], "a is on its way already");
        assert_eq!(w.of("b"), Some(&Doing::Waiting(WaitsFor::Turn)));
        let (two, ops) = started(&w.step(made(one, "a")));
        assert_eq!((ops.as_slice(), w.of("a")), (["b".to_string()].as_slice(), None));
        assert!(w.step(made(two, "b")).is_empty() && !w.busy());
    }

    #[test]
    fn a_stop_holds_until_the_values_change_or_a_person_asks() {
        let mut w = Work::default();
        let (job, _) = started(&w.step(asked(Who::Person, &[("a", 1), ("b", 1)])));
        let _ = w.step(asked(Who::Person, &[("c", 1)]));
        assert_eq!(w.step(Event::StopPressed), [Do::Stop { job }], "and what waited behind it doesn't start");
        assert_eq!(w.stopped().collect::<Vec<_>>(), ["a", "b", "c"]);
        // What the stopped worker says after touches nothing.
        for late in [Event::Progress { job, operation: "a".into(), fraction: 0.5 }, made(job, "a"), Event::Over { job, why: "lost".into() }] {
            assert!(w.step(late).is_empty() && w.of("a") == Some(&Doing::Stopped { of: 1 }));
        }
        assert!(w.step(asked(Who::Live, &[("a", 1), ("b", 1), ("c", 1)])).is_empty(), "not made by itself");
        // b's values change: that one is due again.
        let _ = w.step(Event::Design { now: list(&[("a", 1), ("b", 12), ("c", 1)]) });
        let (_, ops) = started(&w.step(asked(Who::Live, &[("a", 1), ("b", 12), ("c", 1)])));
        assert_eq!(ops, ["b"]);
        let (_, ops) = started(&w.step(asked(Who::Person, &[("a", 1)])));
        assert_eq!(ops, ["a"], "asked for: made");
    }

    /// Bill on small-52: with two toolpaths stopped, an edit to the pocket before them started both.
    #[test]
    fn a_stop_holds_through_an_edit_to_a_toolpath_it_reads() {
        let mut w = Work::default();
        let _ = w.step(asked(Who::Person, &[("b", 1), ("c", 1)]));
        let _ = w.step(Event::StopPressed);
        let now = [("a", 12), ("b", 2), ("c", 2)];
        let _ = w.step(Event::Design { now: list(&now) });
        assert_eq!(w.stopped().collect::<Vec<_>>(), ["b", "c"]);
        assert_eq!(started(&w.step(asked(Who::Live, &now))).1, ["a"], "the one that was edited");
        assert_eq!(started(&w.step(Event::StopPressed).into_iter().chain(w.step(asked(Who::Person, &now))).collect::<Vec<_>>()).1, ["a", "b", "c"]);
    }

    #[test]
    fn live_updates_give_way_to_a_person_and_keep_what_is_wanted_anyway() {
        let mut w = Work::default();
        let (live, _) = started(&w.step(asked(Who::Live, &[("a", 1), ("b", 1)])));
        let out = w.step(asked(Who::Person, &[("b", 1)]));
        assert_eq!((&out[0], started(&out).1), (&Do::Stop { job: live }, vec!["b".to_string()]));
        // All it makes is asked for: it goes on, and the rest comes after.
        let mut w = Work::default();
        let (live, _) = started(&w.step(asked(Who::Live, &[("a", 1)])));
        let _ = w.step(Event::Progress { job: live, operation: "a".into(), fraction: 0.8 });
        assert!(w.step(asked(Who::Person, &[("a", 1), ("b", 1)])).is_empty());
        assert_eq!(w.of("a"), Some(&Doing::Making(0.8)));
        assert_eq!(started(&w.step(made(live, "a"))).1, ["b"]);
    }

    #[test]
    fn a_job_lost_or_refused_says_why_and_the_next_goes_on() {
        let mut w = Work::default();
        let (job, _) = started(&w.step(asked(Who::Person, &[("a", 1), ("b", 1)])));
        let _ = w.step(asked(Who::Person, &[("c", 1)]));
        let _ = w.step(made(job, "a"));
        let (next, ops) = started(&w.step(Event::Over { job, why: "lost".into() }));
        assert_eq!((w.of("a"), w.of("b"), ops.as_slice()), (None, Some(&Doing::Failed { of: 1, why: "lost".into() }), ["c".to_string()].as_slice()));
        assert!(w.step(Event::Refused { job: next, why: "no thread".into() }).is_empty());
        assert_eq!(w.of("c"), Some(&Doing::Failed { of: 1, why: "no thread".into() }));
        let _ = w.step(Event::Design { now: list(&[("b", 2), ("c", 1)]) });
        assert_eq!(w.of("b"), None, "an old reason never shows on new values");
    }

    #[test]
    fn an_edit_stops_only_what_it_changes_and_what_a_person_asked_for_is_made_as_it_is_now() {
        let mut w = Work::default();
        let (job, _) = started(&w.step(asked(Who::Person, &[("a", 1), ("b", 1), ("c", 1)])));
        let out = w.step(Event::Design { now: list(&[("a", 1), ("b", 2)]) });
        assert_eq!(out, [Do::StopOne { job, operation: "b".into() }, Do::StopOne { job, operation: "c".into() }]);
        assert_eq!((w.of("b"), w.of("c")), (Some(&Doing::Waiting(WaitsFor::Turn)), None));
        assert_eq!(started(&w.step(made(job, "a"))).1, ["b"]);
    }

    #[test]
    fn simulate_plays_once_nothing_of_its_setup_is_on_its_way_and_not_after_a_stop() {
        let then = |ops: &[&str]| Then { setup: "s".into(), from: None, toolpaths: ops.iter().map(|o| o.to_string()).collect() };
        let mut w = Work::default();
        assert_eq!(w.step(Event::Simulate(then(&["a"]))), [Do::Simulate(then(&[]))], "nothing to wait for");
        let (job, _) = started(&w.step(asked(Who::Person, &[("a", 1), ("b", 1)])));
        assert!(w.step(Event::Simulate(then(&["a", "b"]))).is_empty() && w.then().is_some());
        assert!(w.step(made(job, "a")).is_empty());
        let _ = w.step(Event::StopPressed);
        assert!(w.then().is_none());
        // Pressed again it plays what there is.
        assert_eq!(w.step(Event::Simulate(then(&["a", "b"]))), [Do::Simulate(then(&[]))]);
    }

    #[test]
    fn one_the_open_form_makes_is_taken_from_the_job() {
        let mut w = Work::default();
        let (job, _) = started(&w.step(asked(Who::Person, &[("a", 1), ("b", 1)])));
        assert_eq!(w.step(Event::TakenOver { operation: "a".into() }), [Do::StopOne { job, operation: "a".into() }]);
        assert!(w.of("a").is_none() && w.on_its_way("b"));
    }

    #[test]
    fn a_form_saved_while_its_toolpath_is_made_keeps_that_work_beside_a_generate() {
        let mut w = Work::default();
        let (job, _) = started(&w.step(asked(Who::Person, &[("a", 1), ("b", 1)])));
        let out = w.step(Event::HandedOver { operation: "a".into(), of: 2 });
        let [Do::StopOne { job: old, .. }, Do::TakeOver { job: own, .. }] = out.as_slice() else { panic!("{out:?}") };
        assert!(*old == job && *own != job);
        assert_eq!(w.step(Event::Design { now: list(&[("a", 2), ("b", 1)]) }), [], "both go on");
        // The Generate's own late word on it touches nothing.
        let _ = w.step(made(job, "a"));
        assert!(w.on_its_way("a"));
        assert!(w.step(made(*own, "a")).is_empty() && w.of("a").is_none() && w.on_its_way("b"));
    }

    /// Every run of four events over two toolpaths and two sets of values, checked at each step.
    #[test]
    fn whatever_comes_in_whatever_order_the_rules_hold() {
        fn events(w: &Work<u8>, job: Number) -> Vec<Event<u8>> {
            let mut out = vec![Event::StopPressed, Event::LiveOff, Event::Over { job, why: "lost".into() }];
            for who in [Who::Person, Who::Live] {
                for of in [&[("a", 1)][..], &[("a", 1), ("b", 1)], &[("a", 2)]] {
                    out.push(asked(who, of));
                }
            }
            for now in [&[("a", 1), ("b", 1)][..], &[("a", 2), ("b", 1)], &[("b", 1)]] {
                out.push(Event::Design { now: list(now) });
            }
            for how in [Ended::Made, Ended::Stopped, Ended::Failed("no".into())] {
                out.push(Event::Ended { job, operation: "a".into(), how });
            }
            out.push(Event::Progress { job, operation: "a".into(), fraction: 0.5 });
            out.push(Event::Held { job, held: !w.busy() });
            out.push(Event::TakenOver { operation: "a".into() });
            out.push(Event::HandedOver { operation: "a".into(), of: 2 });
            out.push(Event::Simulate(Then { setup: "s".into(), from: None, toolpaths: vec!["a".into(), "b".into()] }));
            out
        }
        fn run(w: &Work<u8>, last: Number, left: usize, count: &mut usize) {
            for number in [last, Number(1)] {
                for event in events(w, number) {
                    *count += 1;
                    let mut now = w.clone();
                    let out = now.step(event.clone());
                    // On its way is exactly what the job and the asks hold, each once.
                    let mut held: Vec<&String> = now.in_hand().chain(now.asks.iter().flat_map(|a| &a.toolpaths)).map(|(o, _)| o).collect();
                    held.sort();
                    held.dedup();
                    let shown: Vec<&String> = now.doing.keys().filter(|o| now.on_its_way(o)).collect();
                    assert_eq!(held, shown, "{w:?}\n{event:?}");
                    // Nothing waits with nothing in hand, and a Simulate waits only for what comes.
                    assert!(!now.jobs.is_empty() || now.asks.is_empty(), "{w:?}\n{event:?}");
                    assert!(now.then.is_none() || now.busy(), "{w:?}\n{event:?}");
                    // A stop is undone only by new values, a person, or the form.
                    for (operation, d) in &w.doing {
                        let person = matches!(&event, Event::Asked { who: Who::Person, .. });
                        let live_same = matches!(&event, Event::Asked { who: Who::Live, toolpaths, .. }
                            if !matches!(d, Doing::Stopped { of } if toolpaths.iter().any(|(o, k)| o == operation && k != of)));
                        let other = !matches!(event, Event::Asked { .. } | Event::Design { .. } | Event::TakenOver { .. } | Event::HandedOver { .. });
                        if matches!(d, Doing::Stopped { .. }) && !person && (live_same || other) {
                            assert_eq!(now.doing.get(operation), Some(d), "{w:?}\n{event:?}");
                        }
                    }
                    let ours = now.jobs.iter().filter(|j| !j.from_form).count();
                    assert!(ours <= 1, "{w:?}\n{event:?}");
                    // One job at a time: another starts only when the one before is over or told to stop.
                    let starts: Vec<Number> = out.iter().filter_map(|d| if let Do::Start { job, .. } = d { Some(*job) } else { None }).collect();
                    assert!(starts.len() <= 1);
                    if left > 0 {
                        let latest = now.jobs.last().map_or(last, |j| j.number);
                        run(&now, latest, left - 1, count);
                    }
                }
            }
        }
        let mut count = 0;
        run(&Work::default(), Number(0), 3, &mut count);
        assert!(count > 100_000, "{count}");
    }
}
