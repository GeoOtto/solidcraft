//! What is being made in the open designs: each one's work list ([`Work`]) with the workers that do
//! it. It is on the app beside the Manufacture window and not in it, since the panel takes that
//! window out of the app while it draws; and it is kept by design, so going to another tab and back
//! loses nothing.

use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;

use serde_json::Value;
use solidcraft_engine::cmd::manufacture_toolpath::{MadeFrom, MadeFromAll, made_from, operations_to_generate};

use crate::SolveApp;
use crate::manufacture_generate::{Generating, Now};
use crate::manufacture_work::{Do, Doing, Ended, Event, Number, Then, WaitsFor, Who, Work};

impl crate::manufacture_work::Made for MadeFrom {
    fn same_values(&self, other: &Self) -> bool {
        MadeFrom::same_values(self, other)
    }
}

/// The work of every open design, by its session.
#[derive(Default)]
pub(crate) struct Making {
    designs: BTreeMap<u64, Design>,
    /// Whether the open form's toolpath was being made when the panel last took its window out
    /// ([`take_window`]).
    draft: bool,
    /// The designs open at the last look.
    open: Vec<u64>,
}

#[derive(Default)]
struct Design {
    work: Work<MadeFrom>,
    jobs: Vec<InHand>,
    /// What the toolpaths are made from, as the list was last told.
    told: Option<Arc<MadeFromAll>>,
}

/// A job of the work list and the worker doing it.
struct InHand {
    number: Number,
    /// Asked for by a person, who is told when it is refused.
    person: bool,
    /// It began in the open form, from values not saved then.
    from_form: bool,
    work: Generating,
}

fn design(app: &SolveApp) -> Option<&Design> {
    app.manufacture_actions.making.designs.get(&app.session.uid)
}

fn design_mut(app: &mut SolveApp) -> &mut Design {
    app.manufacture_actions.making.designs.entry(app.session.uid).or_default()
}

/// Whether `operation`'s toolpath is being made, or will be in its turn: Simulate and Post leave its
/// setup alone meanwhile, rather than making the same toolpath again on the window's thread.
pub(crate) fn making(app: &SolveApp, operation: &str) -> bool {
    design(app).is_some_and(|d| d.work.on_its_way(operation))
}

/// Whether any toolpath of `setup` is: Simulate waits for it, Post and the background check don't
/// start meanwhile.
pub(crate) fn making_setup(app: &SolveApp, setup: &str) -> bool {
    app.session.doc.manufacture.setup(setup).is_some_and(|s| s.operations.iter().any(|o| making(app, &o.id)))
}

/// Whether any saved toolpath is.
pub(crate) fn busy(app: &SolveApp) -> bool {
    design(app).is_some_and(|d| d.work.busy())
}

/// Whether the open form's toolpath is being made.
fn drafting(app: &SolveApp) -> bool {
    app.manufacture.as_ref().map_or(app.manufacture_actions.making.draft, |w| w.live.generating())
}

/// Whether any toolpath is being made now, the open form's included.
pub(crate) fn making_any(app: &SolveApp) -> bool {
    busy(app) || drafting(app)
}

/// Takes the Manufacture window out to draw it or move its work on. Whether its form's toolpath is
/// being made is noted first: what asks while the window is out still hears of it.
pub(crate) fn take_window(app: &mut SolveApp) -> Option<crate::manufacture_window::ManufactureWindow> {
    let w = app.manufacture.take()?;
    app.manufacture_actions.making.draft = w.live.generating();
    Some(w)
}

/// The Manufacture window was closed, its open form's work with it.
pub(crate) fn window_closed(app: &mut SolveApp) {
    app.manufacture_actions.making.draft = false;
}

/// For a toolpath's row: how far it has got while it is being made, `Some(None)` while it waits,
/// `None` when it is not on its way.
pub(crate) fn row(app: &SolveApp, operation: &str) -> Option<Option<f64>> {
    match design(app)?.work.of(operation)? {
        Doing::Waiting(_) => Some(None),
        Doing::Making(f) => Some(Some(*f)),
        Doing::Stopped { .. } | Doing::Failed { .. } => None,
    }
}

/// How long `operation`'s toolpath has been made for, s; none until it starts.
pub(crate) fn seconds(app: &SolveApp, operation: &str) -> Option<f64> {
    design(app)?.jobs.iter().find_map(|j| j.work.seconds(operation))
}

/// Whether a person stopped `operation`'s toolpath and nothing has been asked of it since.
pub(crate) fn stopped(app: &SolveApp, operation: &str) -> bool {
    design(app).is_some_and(|d| matches!(d.work.of(operation), Some(Doing::Stopped { .. })))
}

/// Why `operation`'s toolpath could not be made of its values as they are.
pub(crate) fn failed<'a>(app: &'a SolveApp, operation: &str) -> Option<&'a str> {
    match design(app)?.work.of(operation)? {
        Doing::Failed { why, .. } => Some(why),
        _ => None,
    }
}

/// The toolpaths a Stop left unmade (its worker may still have finished one).
pub(crate) fn left_unmade(app: &SolveApp) -> Vec<String> {
    let Some(d) = design(app) else { return Vec::new() };
    let mut left = d.work.stopped().peekable();
    if left.peek().is_none() {
        return Vec::new();
    }
    let has = solidcraft_engine::cmd::manufacture_toolpath::statuses(&app.session);
    left.filter(|op| has.of(op).is_some_and(|h| h.made().is_none())).map(str::to_string).collect()
}

/// Whether a Simulate of `setup` waits for toolpaths being made.
pub(crate) fn simulate_waits(app: &SolveApp, setup: &str) -> bool {
    design(app).and_then(|d| d.work.then()).is_some_and(|t| t.setup == setup)
}

/// Where the work in hand is, and whether it hasn't begun because work stopped before it is still
/// ending. `None` with nothing in hand: a worker whose toolpaths are all in may still be ending.
pub(crate) fn progress(app: &SolveApp) -> Option<(Now<'_>, bool)> {
    let d = design(app)?;
    let job = d.jobs.iter().find(|j| d.work.has_job(j.number))?;
    Some((job.work.now(), job.work.held()))
}

/// Generate, asked for by a person with `cam.operation.generate`'s `params`; `first` (the picked
/// toolpath) is made before the others. It waits its turn behind another. Refused, like the command,
/// when it asks for none.
pub(crate) fn ask(app: &mut SolveApp, ctx: &egui::Context, params: &Value, first: Option<String>) -> Result<(), String> {
    let ops = operations_to_generate(&app.session, params).map_err(|e| e.to_string())?;
    ask_for(app, ctx, Who::Person, &ops, first);
    Ok(())
}

/// Live updates want `ops` made. In the browser nothing is made by itself: it would hold the page.
pub(crate) fn ask_live(app: &mut SolveApp, ctx: &egui::Context, ops: &[String], first: Option<String>) {
    if cfg!(not(target_arch = "wasm32")) {
        ask_for(app, ctx, Who::Live, ops, first);
    }
}

fn ask_for(app: &mut SolveApp, ctx: &egui::Context, who: Who, ops: &[String], first: Option<String>) {
    look(app, ctx);
    let now = made_from(&app.session);
    let toolpaths = ops.iter().filter_map(|op| now.iter().find(|(o, _)| o == op).cloned()).collect();
    tell(app, ctx, Event::Asked { who, toolpaths, first });
}

/// Stop, pressed by a person: for all that is on its way.
pub(crate) fn stop(app: &mut SolveApp, ctx: &egui::Context) {
    for job in &design_mut(app).jobs {
        job.work.asked_by("Stop pressed");
    }
    tell(app, ctx, Event::StopPressed);
}

/// Nothing may be made by itself now: what live updates began stops.
pub(crate) fn live_off(app: &mut SolveApp, ctx: &egui::Context) {
    if design(app).is_some_and(|d| d.work.live()) {
        tell(app, ctx, Event::LiveOff);
    }
}

/// The open form makes `operation` itself, from newer values.
pub(crate) fn taken_over(app: &mut SolveApp, ctx: &egui::Context, operation: &str) {
    tell(app, ctx, Event::TakenOver { operation: operation.to_string() });
}

/// A form saved while its toolpath was being made: `work` goes on as the saved toolpath's.
pub(crate) fn hand_over(app: &mut SolveApp, ctx: &egui::Context, work: Generating) {
    look(app, ctx);
    let now = made_from(&app.session);
    let Some((operation, of)) = work.operation().and_then(|op| now.iter().find(|(o, _)| o == op)).cloned() else { return };
    let d = design_mut(app);
    for what in d.work.step(Event::HandedOver { operation, of }) {
        match what {
            // Its number is all it lacks: the worker has been at it since the form changed.
            Do::TakeOver { job, .. } => {
                d.jobs.push(InHand { number: job, person: false, from_form: true, work });
                return look(app, ctx);
            }
            Do::StopOne { job, operation } => d.stop_one(job, &operation),
            _ => {}
        }
    }
}

/// Simulate pressed on `setup` (to start at `from`) while toolpaths of it are on their way: it plays
/// once they are made. Whether it waits.
pub(crate) fn simulate_after(app: &mut SolveApp, setup: &str, from: Option<&str>) -> bool {
    if !making_setup(app, setup) {
        return false;
    }
    let toolpaths = app.session.doc.manufacture.setup(setup).map(|s| s.operations.iter().map(|o| o.id.clone()).collect()).unwrap_or_default();
    let then = Then { setup: setup.to_string(), from: from.map(str::to_string), toolpaths };
    // With one of them on its way there is nothing to do yet.
    let _ = design_mut(app).work.step(Event::Simulate(then));
    true
}

/// Once a frame: takes up what the workers have done, and stops what an edit made of no use. What a
/// person's Generate was refused with.
pub(crate) fn tick(app: &mut SolveApp, ctx: &egui::Context) -> Option<String> {
    let mut making = std::mem::take(&mut app.manufacture_actions.making);
    making.designs.retain(|uid, _| crate::documents::render_owner(app, *uid).is_some());
    for uid in making.open.iter().filter(|uid| crate::documents::render_owner(app, **uid).is_none()) {
        solidcraft_engine::cmd::manufacture_toolpath::design_closed(*uid);
    }
    making.open = crate::documents::open_designs(app).collect();
    app.manufacture_actions.making = making;
    look(app, ctx);
    let (events, refused) = news(app);
    for event in events {
        tell(app, ctx, event);
    }
    refused
}

/// Tells the work list when what the toolpaths are made from has changed.
fn look(app: &mut SolveApp, ctx: &egui::Context) {
    if design(app).is_none_or(|d| d.work.idle()) {
        return;
    }
    let all = made_from(&app.session);
    let d = design_mut(app);
    if d.told.as_ref().is_some_and(|t| Arc::ptr_eq(t, &all)) {
        return;
    }
    d.told = Some(all.clone());
    // One suppressed is out of the program, unless it was asked for as it is.
    let now = all.iter().filter(|(o, k)| !k.off() || d.work.wants(o, k)).cloned().collect();
    tell(app, ctx, Event::Design { now });
}

/// What the workers have done since the last look, and what a person's Generate was refused with.
fn news(app: &mut SolveApp) -> (Vec<Event<MadeFrom>>, Option<String>) {
    let (mut events, mut refused) = (Vec::new(), None);
    let Some(d) = app.manufacture_actions.making.designs.get_mut(&app.session.uid) else { return (events, refused) };
    let mut at = 0;
    while let Some(job) = d.jobs.get(at) {
        let number = job.number;
        let Some(done) = job.work.finished() else {
            events.push(Event::Held { job: number, held: job.work.held() });
            let statuses = std::cell::OnceCell::new();
            for (operation, fraction) in job.work.so_far() {
                // Done with it, and it is there: Simulate need not wait for the rest. One that is not
                // there is in the worker's answer, with why.
                let there = || {
                    let all = statuses.get_or_init(|| solidcraft_engine::cmd::manufacture_toolpath::statuses(&app.session));
                    all.of(&operation).and_then(|has| has.made()).is_some()
                };
                if fraction >= 1.0 && !job.from_form && d.work.on_its_way(&operation) && there() {
                    events.push(Event::Ended { job: number, operation, how: Ended::Made });
                } else if !matches!(d.work.of(&operation), Some(Doing::Making(f)) if *f >= fraction) {
                    events.push(Event::Progress { job: number, operation, fraction });
                }
            }
            at += 1;
            continue;
        };
        let job = d.jobs.remove(at);
        let operations = job.work.operations().to_vec();
        let answer = match done {
            Some(done) => done.answer.map(|v| (v, done.stopped)).map_err(|e| e.to_string()),
            None => Err(tr!("ui.cam.generate_lost").to_string()),
        };
        match answer {
            Ok((answer, stopped)) => {
                for operation in operations {
                    if job.from_form {
                        solidcraft_engine::cmd::manufacture_toolpath::adopt_draft(&app.session, &operation);
                    }
                    let how = match why_not(&answer, &operation) {
                        Some(why) => Ended::Failed(why),
                        None if stopped.contains(&operation) => Ended::Stopped,
                        None => Ended::Made,
                    };
                    events.push(Event::Ended { job: number, operation, how });
                }
            }
            Err(why) => {
                if job.person {
                    refused = Some(why.clone());
                }
                events.push(Event::Over { job: number, why });
            }
        }
    }
    (events, refused)
}

/// Why a Generate's `answer` says `operation` could not be made; `None`: it doesn't.
fn why_not(answer: &Value, operation: &str) -> Option<String> {
    answer["failed"].as_array()?.iter().find(|f| f["operation"] == operation)?["error"].as_str().map(str::to_string)
}

/// Gives `event` to the design's work list and does what it answers.
fn tell(app: &mut SolveApp, ctx: &egui::Context, event: Event<MadeFrom>) {
    let mut to_do: VecDeque<Do> = design_mut(app).work.step(event).into();
    while let Some(what) = to_do.pop_front() {
        for event in carry_out(app, ctx, what) {
            to_do.extend(design_mut(app).work.step(event));
        }
    }
}

/// Does `what`, and gives what came of it at once.
fn carry_out(app: &mut SolveApp, ctx: &egui::Context, what: Do) -> Vec<Event<MadeFrom>> {
    match what {
        Do::Start { job, who, toolpaths, first } => return start(app, ctx, job, who, &toolpaths, first.as_deref()),
        // Dropped, its worker is told to stop and followed to its end.
        Do::Stop { job } => design_mut(app).jobs.retain(|j| j.number != job),
        Do::StopOne { job, operation } => design_mut(app).stop_one(job, &operation),
        // Only a form's hand-over is answered with this, and takes it up itself.
        Do::TakeOver { .. } => {}
        Do::Simulate(then) => crate::manufacture_actions::play_from(app, ctx, &then.setup, then.from.as_deref()),
        Do::SimulateOff { setup, because } => app.manufacture_actions.simulate_off = Some((setup, because)),
    }
    ctx.request_repaint();
    Vec::new()
}

impl Design {
    fn stop_one(&mut self, number: Number, operation: &str) {
        let Some(at) = self.jobs.iter().position(|j| j.number == number) else { return };
        if let Some(job) = self.jobs.get(at) {
            job.work.drop_operation(operation);
        }
        // Its last one: nothing more is waited for.
        if !self.work.has_job(number) {
            self.jobs.remove(at);
        }
    }
}

/// Starts making `toolpaths` on a worker; in the browser, or when no thread can start, they are made
/// at once.
fn start(app: &mut SolveApp, ctx: &egui::Context, job: Number, who: Who, toolpaths: &[String], first: Option<&str>) -> Vec<Event<MadeFrom>> {
    if who == Who::Live {
        log::info!(
            "Generate started by itself (live updates, design revision {}, not made yet or out of date): {}",
            app.session.work_revision(),
            crate::manufacture_generate::names(app, toolpaths)
        );
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let begun = solidcraft_engine::cmd::manufacture_toolpath::begin_generate_operations(&app.session, toolpaths);
        match begun {
            Ok(begun) => {
                if let Some(work) = crate::manufacture_generate::spawn(app, begun.first(first).beside(drafting(app)), ctx) {
                    design_mut(app).jobs.push(InHand { number: job, person: who == Who::Person, from_form: false, work });
                    return Vec::new();
                }
            }
            Err(e) => return vec![Event::Refused { job, why: e.to_string() }],
        }
    }
    let _ = first;
    let Some((one, also)) = toolpaths.split_first() else { return Vec::new() };
    let params = serde_json::json!({ "operation": one, "also": also });
    match app.run(crate::manufacture_toolpath_view::GENERATE_COMMAND, params) {
        Ok(v) => {
            let how = |o: &String| why_not(&v, o).map_or(Ended::Made, Ended::Failed);
            toolpaths.iter().map(|o| Event::Ended { job, operation: o.clone(), how: how(o) }).collect()
        }
        Err(why) => vec![Event::Refused { job, why }],
    }
}

/// Whether `operation` waits for work stopped before it to end.
pub(crate) fn held(app: &SolveApp, operation: &str) -> bool {
    design(app).is_some_and(|d| d.work.of(operation) == Some(&Doing::Waiting(WaitsFor::StoppedWork)))
}

/// As while a person's Generate makes `operations`, each `at` of the way, without making them: it
/// ends when the sender is dropped.
#[cfg(test)]
pub(crate) fn pretend(
    app: &mut SolveApp,
    operations: &[&str],
    at: f64,
) -> std::sync::mpsc::Sender<solidcraft_engine::cmd::manufacture_toolpath::GenerateDone> {
    let now = made_from(&app.session);
    let of = |op: &str| now.iter().find(|(o, _)| o == op).cloned();
    let toolpaths = operations.iter().filter_map(|op| of(op)).collect();
    let (tx, work) = Generating::pretend(operations, at);
    let d = design_mut(app);
    for what in d.work.step(Event::Asked { who: Who::Person, toolpaths, first: None }) {
        if let Do::Start { job, .. } = what {
            d.jobs.push(InHand { number: job, person: true, from_form: false, work });
            break;
        }
    }
    tx
}

/// The stop flag of each job in hand, to look at after it is let go.
#[cfg(test)]
pub(crate) fn stop_flags(app: &SolveApp) -> Vec<Arc<std::sync::atomic::AtomicBool>> {
    design(app).map(|d| d.jobs.iter().map(|j| j.work.stop_flag()).collect()).unwrap_or_default()
}

/// The toolpaths the workers in hand were told to stop.
#[cfg(test)]
pub(crate) fn told_to_stop(app: &SolveApp) -> Vec<String> {
    design(app).map(|d| d.jobs.iter().flat_map(|j| j.work.told_to_stop()).collect()).unwrap_or_default()
}
