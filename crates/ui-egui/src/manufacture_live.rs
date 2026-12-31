//! Toolpaths made while an operation's form is open (George, 2026-12-09: "If the toolpath
//! generation is fast enough, it should generate while you have the operation open. Not when
//! saved."). A short pause after the last change to the form, its unsaved operation is made off
//! the window's thread and drawn in place of the saved one; a new change that the toolpath is made
//! from stops that work and starts again from the form's newest values. Nothing is written to the design: OK saves the
//! operation as usual, and the toolpath made for it is then already its own. The form never
//! waits: a slow operation keeps its last toolpath drawn, faded, with how far the new one has got.

use solidcraft_engine::cmd::manufacture_toolpath::{CutTime, DraftFrom, ShownToolpath};
use solidcraft_engine::doc::Document;
use solidcraft_engine::doc::manufacture::model::Operation;

use crate::SolveApp;
use crate::manufacture_generate::Generating;
use crate::manufacture_operation_form::StrategyChoice;
use crate::manufacture_warnings::Line;
use crate::manufacture_window::{Checks, CutTimeNow, Then};
use crate::manufacture_work::Ended;
use crate::ui_kit;

/// How long the form must stay unchanged before its toolpath is made, s: typing "0.25" starts
/// one, not three.
pub(crate) const PAUSE_S: f64 = 0.3;

/// The open form's toolpath: what it was made from, the one drawn, and the one being made.
#[derive(Default)]
pub(crate) struct Live {
    /// The form's operation as last seen (with the design's revision, as text, to compare), its
    /// setup and itself, and when it last changed (egui's clock, s).
    seen: Option<(String, String, Operation, f64)>,
    /// The toolpath drawn for the form, and whether it was made from the form as it is now.
    shown: Option<(ShownToolpath, bool)>,
    /// Being made, for the `seen` text it was started on.
    job: Option<DraftJob>,
    /// How the making of the form as it is now ended without a toolpath (its `seen` text, and how):
    /// not tried again until the form or the design changes.
    ended: Option<(String, Ended)>,
    /// The `seen` text a toolpath made already was last looked for, how many had been made then,
    /// whether a Generate was running, and how often the fixture files had changed: looked for again
    /// only when one of those does.
    looked: Option<(String, u64, bool, u64)>,
    /// How often the fixture files had changed as last seen.
    files: u64,
    /// Why nothing is made for now: the fixture folder can't be reached, or a file in it is gone.
    away: Option<String>,
    /// The toolpaths this form and those waiting beside it stopped a Generate's work on: closed without saving, or with live
    /// updates switched off, those toolpaths are due again.
    pub(crate) took_over: Vec<String>,
    /// How much longer the form waits for its heights: nothing is made before.
    pub(crate) wait: Option<std::time::Duration>,
    /// The type picked in the form.
    choice: Option<StrategyChoice>,
    /// The saved operation the form edits, while the form has it as another type.
    other_type: Option<String>,
}

#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
struct DraftJob {
    for_seen: String,
    /// What it is made from.
    from: Option<DraftFrom>,
    /// The worker making it; dropped, it stops.
    work: Generating,
}

impl Live {
    /// The toolpath to draw for the open form's operation, and whether it matches the form now
    /// (drawn faded when not).
    pub(crate) fn shown(&self) -> Option<(&ShownToolpath, bool)> {
        self.shown.as_ref().map(|(t, current)| (t, *current))
    }

    /// The saved operation whose toolpath is of a type the open form has changed: not drawn.
    pub(crate) fn other_type(&self) -> Option<&str> {
        self.other_type.as_deref()
    }

    /// The form's type now, and the operation it edits. A toolpath of the type it had before says
    /// nothing about the new one, so it is no longer drawn, not even faded, nor made. Nor is one
    /// whose picks were all taken out (`nothing_picked`).
    pub(crate) fn type_is(&mut self, doc: &Document, editing: Option<&str>, choice: StrategyChoice, nothing_picked: bool) {
        if self.choice.replace(choice).is_some_and(|was| was != choice) || nothing_picked {
            self.shown = None;
            self.job = None;
        }
        let saved = editing.and_then(|id| {
            let (si, oi) = doc.manufacture.find_operation(id)?;
            StrategyChoice::of_kind(&doc.manufacture.setups.get(si)?.operations.get(oi)?.kind)
        });
        self.other_type = editing.filter(|_| nothing_picked || saved.is_some_and(|s| s != choice)).map(str::to_string);
    }

    /// What to check on the form's toolpath, for the pop-up: why the form as it is now could not be
    /// made, or the warnings of the toolpath last drawn, which stay listed while a new one is made.
    pub(crate) fn lines(&self, doc: &Document) -> Vec<Line> {
        match self.ended_now() {
            Some(Ended::Failed(why)) => return vec![Line::words(why, true)],
            Some(Ended::Stopped | Ended::Made) => return Vec::new(),
            None => {}
        }
        let findings = self.shown.as_ref().map_or(&[][..], |(path, _)| &path.findings[..]);
        crate::manufacture_warnings::finding_lines(findings, crate::length_input::unit(doc))
    }

    /// How the making of the form as it is now ended without a toolpath.
    fn ended_now(&self) -> Option<&Ended> {
        self.ended.as_ref().filter(|(seen, _)| self.seen.as_ref().map(|s| &s.0) == Some(seen)).map(|(_, how)| how)
    }

    /// The line over the form's buttons, with `lines` as [`Self::lines`] gives them: how far the
    /// toolpath has got while it is made, why it could not be, how many things to check on it, or
    /// how long it took. `None` while there is nothing to say.
    pub(crate) fn checks(&self, ctx: &egui::Context, lines: &[Line], unit: &str) -> Option<Checks> {
        if let Some(job) = &self.job {
            let line = crate::manufacture_generate::generating_words(ctx, job.work.now().fraction, Some(job.work.elapsed()));
            let line = crate::manufacture_generate::with_memory(line, solidcraft_engine::cmd::manufacture_memory::slowed());
            return Some(Checks { line, then: Then::Stop, tone: ui_kit::StatusTone::Dim, cut_time: None });
        }
        if let Some(how) = self.ended_now() {
            return Some(match how {
                Ended::Failed(_) => {
                    Checks { line: tr!("ui.cam_op_no_toolpath").to_string(), then: Then::Show, tone: ui_kit::StatusTone::Error, cut_time: None }
                }
                Ended::Stopped | Ended::Made => {
                    Checks { line: tr!("ui.cam.draft_stopped").to_string(), then: Then::Nothing, tone: ui_kit::StatusTone::Dim, cut_time: None }
                }
            });
        }
        if let Some(line) = &self.away
            && !self.shown.as_ref().is_some_and(|(_, current)| *current)
        {
            return Some(Checks { line: line.clone(), then: Then::Nothing, tone: ui_kit::StatusTone::Warning, cut_time: None });
        }
        let (path, _) = self.shown.as_ref().filter(|(_, current)| *current)?;
        // An empty toolpath says why right here, not only how many things to check.
        if let Some(line) = crate::manufacture_warnings::why_empty(&path.findings, unit) {
            return Some(Checks { line, then: Then::Show, tone: ui_kit::StatusTone::Error, cut_time: None });
        }
        let counts = crate::manufacture_warnings::Counts::of_lines(lines);
        Some(match crate::manufacture_warnings::summary(counts) {
            Some((line, red)) => {
                Checks { line, then: Then::Show, tone: if red { ui_kit::StatusTone::Error } else { ui_kit::StatusTone::Warning }, cut_time: None }
            }
            None => Checks {
                line: tr!("ui.cam.generated_in", time = &crate::manufacture_toolpath_view::time_text(path.generate_time_s)).to_string(),
                // What is normal for it is behind the button, with nothing said of it here.
                then: if counts.quiet > 0 { Then::Show } else { Then::Nothing },
                tone: ui_kit::StatusTone::Dim,
                cut_time: None,
            },
        })
    }

    /// How long the form's toolpath cuts for, for the line over [`Self::checks`]. The last one's
    /// time stays, greyed, until the one for the form as it is now is made (`saved`: the saved
    /// toolpath's, while live updates are off); a plain word before there is any.
    pub(crate) fn cut_time(&self, saved: Option<CutTime>) -> CutTimeNow {
        let current = self.job.is_none() && self.shown.as_ref().is_some_and(|(_, current)| *current);
        match self.shown.as_ref().map(|(path, _)| path.cut_time).or(saved) {
            Some(time) => {
                let (time, words) = crate::manufacture_toolpath_view::cut_time_words(&time);
                let hint = if current { words } else { tr!("ui.cam.cut_time_last").to_string() };
                CutTimeNow { time, hint, old: !current }
            }
            None => CutTimeNow { time: tr!("ui.cam.cut_time_none").to_string(), hint: tr!("ui.cam.cut_time_not_yet").to_string(), old: true },
        }
    }

    /// Whether the form's toolpath is being made now.
    pub(crate) fn generating(&self) -> bool {
        self.job.is_some()
    }

    /// Stops the form's toolpath being made: not started again until a value changes.
    pub(crate) fn stop(&mut self) {
        if let Some(job) = self.job.take() {
            self.ended = Some((job.for_seen.clone(), Ended::Stopped));
        }
    }

    /// As while the form's toolpath is being made (or not), without making one.
    #[cfg(test)]
    pub(crate) fn pretend_generating(&mut self, on: bool) {
        self.job = on.then(|| DraftJob { for_seen: String::new(), from: None, work: Generating::pretend(&["draft"], 0.0).1 });
    }

    /// Whether the form has a toolpath made or being made, to keep when it is saved.
    pub(crate) fn has_work(&self) -> bool {
        self.job.is_some() || self.shown.is_some()
    }

    /// The form closed: what it was making goes on as the operation it was saved as, never
    /// started over (George's laptop, 2026-12-23: Save threw the work away and made it all
    /// again). `None` when nothing was being made or it was not saved as it stood; the work stops.
    pub(crate) fn hand_over(&mut self, app: &SolveApp) -> Option<Generating> {
        let (_, setup, op, _) = self.seen.as_ref()?;
        let saved = solidcraft_engine::cmd::manufacture_toolpath::saved_as(&app.session, setup, op)?;
        // Finished before the form closed: taken as it is.
        if saved != op.id {
            solidcraft_engine::cmd::manufacture_toolpath::adopt_draft(&app.session, &saved);
        }
        let job = self.job.take()?;
        let seen = self.seen.as_ref().map(|s| &s.0);
        let wanted = solidcraft_engine::cmd::manufacture_toolpath::operations_without_toolpath(&app.session).contains(&saved);
        (wanted && seen == Some(&job.for_seen)).then(|| job.work.saved_as(&saved))
    }

    /// Forgets the form (closed, or live toolpaths switched off), stopping any work on it.
    pub(crate) fn clear(&mut self) {
        *self = Live::default();
    }
}

#[cfg(test)]
thread_local! {
    /// How often a toolpath made already was looked for (tests).
    static LOOKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// One frame of the open form's toolpath: `draft` is the form's unsaved operation and its setup
/// (`None` while a value doesn't read), `now` egui's clock. Starts, stops and takes up the work,
/// and asks for a repaint when the pause ends.
pub(crate) fn tick(app: &SolveApp, ctx: &egui::Context, live: &mut Live, draft: Option<(String, Operation)>, now: f64) {
    // Take up finished work first: a finished draft is shown at once if the form still matches.
    if let Some(job) = &live.job
        && let Some(done) = job.work.finished()
    {
        let for_seen = job.for_seen.clone();
        live.job = None;
        live.looked = None;
        match done {
            Some(done) if done.stopped.is_empty() => {
                if let Err(e) = done.answer {
                    live.ended = Some((for_seen, failed(&e.to_string())));
                }
            }
            Some(_) => {}
            None => live.ended = Some((for_seen, Ended::Failed(tr!("ui.cam.generate_lost").to_string()))),
        }
    }
    // A value that doesn't read keeps the last toolpath, faded.
    let Some((setup, op)) = draft else {
        // Typed back as it was, its toolpath is looked for again (Verify Vera).
        live.looked = None;
        if let Some((_, current)) = &mut live.shown {
            *current = false;
        }
        return;
    };
    let text = serde_json::to_string(&(&setup, &op, app.session.work_revision())).unwrap_or_default();
    if live.seen.as_ref().map(|s| &s.0) != Some(&text) {
        if let Some((_, current)) = &mut live.shown {
            *current = false;
        }
        // Work on older values is of no use now, but for a change that cuts nothing: a name, or a
        // sketch started in the design, started a long toolpath over (George's OP60, 2026-12-31).
        if let Some(job) = live.job.as_mut().filter(|j| j.for_seen != text) {
            let from = DraftFrom::of(&app.session, &setup, &op);
            if job.from.as_ref().zip(from.as_ref()).is_some_and(|(was, now)| was.same(now)) {
                job.for_seen.clone_from(&text);
            } else {
                live.job = None;
            }
        }
        live.seen = Some((text.clone(), setup, op, now));
    }
    // A vise's model file changed: the toolpath shown was made round the old one.
    let files = solidcraft_engine::cmd::manufacture_fixture_files::fixture_files_changed();
    if std::mem::replace(&mut live.files, files) != files
        && let Some((_, current)) = &mut live.shown
    {
        *current = false;
    }
    let Some((seen, setup, op, since)) = live.seen.clone() else { return };
    if live.shown.as_ref().is_some_and(|(_, current)| *current) || live.job.is_some() {
        return;
    }
    let wait = PAUSE_S - (now - since);
    if wait > 0.0 {
        ctx.request_repaint_after(std::time::Duration::from_secs_f64(wait));
        return;
    }
    // Not tried again until something changes (looked for before the store, which every repaint
    // would otherwise copy the program to search).
    if live.ended.as_ref().is_some_and(|(f, _)| *f == seen) {
        return;
    }
    // Made already (or saved unchanged): shown without making it again. Looked for once, and
    // again when another toolpath has been made: a form open on the operation a Generate is at
    // waits here for minutes, on every repaint.
    let look = (seen.clone(), solidcraft_engine::cmd::manufacture_toolpath::toolpaths_made(), crate::manufacture_making::busy(app), files);
    if live.looked.as_ref() != Some(&look) {
        #[cfg(test)]
        LOOKS.with(|n| n.set(n.get() + 1));
        live.looked = Some(look);
        if let Some(t) = solidcraft_engine::cmd::manufacture_toolpath::shown_draft(&app.session, &setup, &op) {
            live.shown = Some((t, true));
            live.ended = None;
            return;
        }
    }
    // Its heights are on their way: made now, it would be made again when they are in.
    if let Some(left) = live.wait {
        ctx.request_repaint_after(left);
        return;
    }
    // With the fixture folder out of reach, or not read yet, it would be made round no vise.
    live.away = crate::manufacture_fixture_read::away_line(&app.session);
    if !solidcraft_engine::cmd::manufacture_fixture_files::fixture_files_ready(&app.session) {
        return;
    }
    // The toolpath being edited never waits for the others a Generate is making (George,
    // 2026-12-23): it is made beside them, and the Generate's own work on it, from its values
    // before this edit, stops ([`Live::took_over`]). Opened and not changed, the one being made is the
    // one wanted.
    if crate::manufacture_making::making(app, &op.id) {
        let mfg = &app.session.doc.manufacture;
        let saved = mfg.find_operation(&op.id).and_then(|(si, oi)| mfg.setups.get(si)?.operations.get(oi));
        if saved == Some(&op) {
            return;
        }
        if !live.took_over.contains(&op.id) {
            live.took_over.push(op.id.clone());
        }
    }
    match start(app, ctx, &setup, &op, seen.clone(), crate::manufacture_making::busy(app)) {
        Ok(job) => (live.job, live.ended) = (job, None),
        // Said on the form's line, and not tried again on every frame.
        Err(why) => live.ended = Some((seen, failed(&why))),
    }
}

/// `why` in shop words.
fn failed(why: &str) -> Ended {
    Ended::Failed(crate::manufacture_window::shop_error(why).to_string())
}

/// Makes `op` (in `setup`) on a worker thread, or says why it can't. `None` in the browser: the form
/// then waits for OK and Generate.
fn start(app: &SolveApp, ctx: &egui::Context, setup: &str, op: &Operation, for_seen: String, beside: bool) -> Result<Option<DraftJob>, String> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        let job =
            solidcraft_engine::cmd::manufacture_toolpath::begin_generate_draft(&app.session, setup, op).map_err(|e| e.to_string())?.beside(beside);
        let work = crate::manufacture_generate::spawn(app, job, ctx);
        let work = work.ok_or_else(|| tr!("ui.cam.generate_lost").to_string())?;
        Ok(Some(DraftJob { for_seen, from: DraftFrom::of(&app.session, setup, op), work }))
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = (app, ctx, setup, op, for_seen, beside);
        Ok(None)
    }
}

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
    /// Nothing is made by itself for `revision`: a person pressed Stop.
    pub(crate) fn held(revision: u64) -> Self {
        Saved { seen: None, tried: Some(revision) }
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
