//! Where an NC program goes: the folder its machine reads programs from, the part's own, or both
//! (George, 2026-12-27: "post directly to the machine folder" for a try, the part's folder "when
//! it's a final proven program", and for that one the machine's too "should be a choice the
//! programmer makes"). A program in a machine's folder may be running, so none is written over
//! unless a person says so. A machine's folder is picked once and kept on this computer.

use std::path::{Path, PathBuf};

use egui::{Rect, pos2, vec2};
use solidcraft_engine::cmd::manufacture_machine_folder::{NOT_REACHED, NOT_WRITTEN};
use solidcraft_engine::cmd::manufacture_try_files::try_letter;
use solidcraft_engine::doc::manufacture_program::{NcProgram, PostTo};
use solidcraft_theme::Tokens;

use crate::manufacture_actions::post_program_as;
use crate::{SolveApp, manufacture_post_as as post_as, tr, ui_kit};

/// The ticks of the form's two folder rows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Ticks {
    pub machine: bool,
    pub part: bool,
}

impl From<PostTo> for Ticks {
    fn from(to: PostTo) -> Self {
        Ticks { machine: to.machine(), part: to.part() }
    }
}

impl Ticks {
    /// As a program saves it; `None` with neither ticked.
    pub(crate) fn saved(self) -> Option<PostTo> {
        match (self.machine, self.part) {
            (true, true) => Some(PostTo::Both),
            (true, false) => Some(PostTo::Machine),
            (false, true) => Some(PostTo::Part),
            (false, false) => None,
        }
    }
}

/// Whether `cam.post`'s `choice` posts a program as final: proven, or a new revision.
pub(crate) fn is_final(choice: &str) -> bool {
    matches!(choice, "proven" | "next_revision")
}

/// The machine (id and name) that `setup`'s program posts for: its `own`, else the setup's.
pub(crate) fn machine_of(app: &SolveApp, setup: &str, own: Option<&str>) -> Option<(String, String)> {
    let m = &app.session.doc.manufacture;
    let id = own.filter(|id| !id.is_empty()).or_else(|| m.setup(setup)?.machine.as_deref())?;
    let name = m.machines.iter().find(|x| x.id == id).map_or(id, |x| x.name.as_str());
    Some((id.to_string(), solidcraft_engine::cmd::machine_shown_name(id, name).to_string()))
}

/// The folder machine `id` reads its programs from, once one was picked.
pub(crate) fn folder_of(app: &SolveApp, id: &str) -> Option<String> {
    app.preferences.cam_machine_folders.get(id).filter(|f| !f.trim().is_empty()).cloned()
}

/// Whether a post of `program` as `choice` goes to its machine's folder. A job with no folder of
/// its own asks where to save, as ever.
pub(crate) fn to_machine(app: &SolveApp, program: &NcProgram, choice: &str) -> bool {
    let has_folder = app.session.cam_job.sheet_folder.is_some() || program.folder.is_some();
    has_folder && program.goes_to(is_final(choice)).machine()
}

/// What to say before `program` can be posted as `choice`: its machine's folder was never picked.
pub(crate) fn no_folder(app: &SolveApp, program: &NcProgram, choice: &str) -> Option<String> {
    let (id, name) = machine_of(app, &program.setup, program.machine.as_deref())?;
    (to_machine(app, program, choice) && folder_of(app, &id).is_none()).then(|| tr!("ui.cam.nc.pick_folder", machine = &name).to_string())
}

/// The end of `path`, as the form shows a folder: `CNC › VF-2SS`.
pub(crate) fn short_path(path: &str) -> String {
    let parts: Vec<&str> = path.split(['/', '\\']).filter(|p| !p.is_empty()).collect();
    parts[parts.len().saturating_sub(2)..].join(" › ")
}

/// Opens the folder picker for machine `id`.
fn pick_for(app: &mut SolveApp, id: &str) {
    let (now, id) = (folder_of(app, id).unwrap_or_default(), id.to_string());
    app.pick_folder(&now, move |app, path| {
        if let Some(path) = path {
            app.preferences.cam_machine_folders.insert(id, path);
        }
    });
}

/// One folder of the form: its tick, the end of its path, and the button that picks another.
/// Whether that was pressed.
fn folder_row(ui: &mut egui::Ui, label: &str, tip: &str, target: &str, path: &str, on: &mut bool, can_pick: bool) -> bool {
    let drawn = |ui: &mut egui::Ui| {
        ui_kit::row(ui, label, |ui| {
            let (all, t) = (ui.max_rect(), Tokens::get());
            let side = (all.height() * 0.6).round();
            let square = Rect::from_min_size(pos2(all.left(), all.center().y - side / 2.0), vec2(side, side));
            let tick = ui_kit::checkbox_at(ui, square, label, on);
            crate::scenario::publish_target(&format!("cam:nc-to:{target}"), tick.rect);
            let button = Rect::from_min_max(pos2(all.right() - all.height(), all.top()), all.max);
            let pressed = can_pick && {
                let pick = ui_kit::icon_button_at(ui, button, "folder", tr!("ui.cam.nc.browse"));
                crate::scenario::publish_target(&format!("cam:nc-pick:{target}"), pick.rect);
                pick.clicked()
            };
            let start = square.right() + t.space_6;
            let ink = if *on { t.form_ink } else { t.form_dim };
            let room = button.left() - t.space_4 - start;
            let words = crate::manufacture_rows::words(ui, &short_path(path), egui::FontId::proportional(t.font_label), ink, room);
            ui.painter().galley(pos2(start, all.center().y - words.size().y / 2.0), words, ink);
            pressed
        })
    };
    let tip = if path.is_empty() { tip.to_string() } else { format!("{path}\n{tip}") };
    ui_kit::with_row_label_tooltip(ui, &tip, drawn)
}

/// The machine's row of the form. While it has no folder yet, a button to pick one is under it.
pub(crate) fn machine_row(app: &mut SolveApp, ui: &mut egui::Ui, machine: &(String, String), on: &mut bool) {
    let folder = folder_of(app, &machine.0);
    let can_pick = app.services.pick_folder.is_some();
    let (label, tip) = (tr!("ui.cam.nc.machine_folder"), tr!("ui.cam.nc.machine_folder_tip"));
    let mut pick = folder_row(ui, label, tip, "machine", folder.as_deref().unwrap_or_default(), on, can_pick);
    if folder.is_none() && *on {
        boxed(ui, Tokens::get().warning, |ui| {
            let button =
                ui.add_enabled_ui(can_pick, |ui| ui_kit::button(ui, tr!("ui.cam.nc.pick_folder", machine = &machine.1), ui_kit::Button::Small));
            crate::scenario::publish_target("cam:nc-first-folder", button.inner.rect);
            pick |= button.inner.clicked();
        });
    }
    if pick {
        pick_for(app, &machine.0);
    }
}

/// The part's row of the form; whether another folder is to be picked.
pub(crate) fn part_row(app: &SolveApp, ui: &mut egui::Ui, folder: &str, on: &mut bool) -> bool {
    folder_row(ui, tr!("ui.cam.nc.part_folder"), tr!("ui.cam.nc.folder_tip"), "part", folder, on, app.services.pick_folder.is_some())
}

/// `add` in a thin box of `ink`.
fn boxed(ui: &mut egui::Ui, ink: egui::Color32, add: impl FnOnce(&mut egui::Ui)) {
    let t = Tokens::get();
    let frame =
        egui::Frame::NONE.fill(ink.gamma_multiply(0.12)).stroke(egui::Stroke::new(1.0, ink)).corner_radius(t.radius_sm).inner_margin(t.space_6);
    frame.show(ui, |ui| {
        ui.set_width(ui.available_width());
        add(ui);
    });
}

/// How a post into a machine's folder was asked for, so that it can be pressed again.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Asked {
    pub setup: String,
    pub program: String,
    pub only_now: Option<&'static str>,
    pub to: ToMachine,
}

/// The machine's folder a post writes into.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct ToMachine {
    pub machine: String,
    pub folder: String,
    /// The number the try takes in place of the next one.
    pub number: Option<u32>,
    /// A person said that the program there may be written over.
    pub replace: bool,
}

/// Why a post into a machine's folder wrote nothing.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Why {
    /// A program of that name is there; the next try's name and number, for one that is a try.
    There {
        name: String,
        next: Option<(String, u32)>,
    },
    /// The file picked in Save As is a program this job posted before.
    Posted {
        name: String,
        path: String,
    },
    NotReached,
    /// It is there and didn't take the file: the reason.
    Other(String),
}

/// `answer` to the post `asked`, when it wrote nothing for a reason a person settles.
pub(crate) fn blocked(answer: &Result<serde_json::Value, String>) -> Option<Why> {
    match answer {
        Ok(v) => {
            let there = v.get("in_the_way").filter(|x| !x.is_null())?;
            let next = there["next"].as_str().map(str::to_string).zip(there["next_number"].as_u64().and_then(|n| u32::try_from(n).ok()));
            Some(Why::There { name: there["name"].as_str().unwrap_or_default().to_string(), next })
        }
        Err(e) if e.contains(NOT_REACHED) => Some(Why::NotReached),
        Err(e) => e.contains(NOT_WRITTEN).then(|| Why::Other(e.clone())),
    }
}

/// What a person can do about it.
#[derive(Clone, Copy, PartialEq)]
enum Do {
    Next(u32),
    Replace,
    Again,
    Elsewhere,
}

/// Whether `button`, known as `name`, was pressed: clicked, or pressed and let go where it was
/// pressed though the button has moved from there since. The lines beside these come and go with the
/// check, so the button could stand a line higher at the release, and the press was lost.
///
/// Only a press that began on it and was seen here in every frame up to its release counts: one of
/// these writes over a file, so a press left open when the button went away must never end on it.
fn pressed_on(ui: &egui::Ui, button: &egui::Response, name: &str) -> bool {
    let (down, name, now) = (egui::Id::unique("cam_nc_pressed_on"), egui::Id::unique(name), ui.ctx().cumulative_pass_nr());
    let (began, held, ended) = ui.input(|i| (i.pointer.primary_pressed(), i.pointer.primary_down(), i.pointer.primary_released()));
    let mine = if began {
        button.is_pointer_button_down_on()
    } else {
        ui.data(|d| d.get_temp::<(egui::Id, u64)>(down)).is_some_and(|(of, seen)| of == name && seen + 1 == now)
    };
    if mine && held {
        ui.data_mut(|d| d.insert_temp(down, (name, now)));
    }
    // Neither dragged off nor held.
    button.clicked() || (mine && ended && button.enabled() && ui.input(|i| i.pointer.could_any_button_be_click()))
}

/// Under Post: why the last one into a machine's folder wrote nothing, and what can be done.
pub(crate) fn show_blocked(app: &mut SolveApp, ui: &mut egui::Ui, setup: &str) {
    let Some((asked, why)) = app.manufacture_actions.blocked.as_ref().filter(|(a, _)| a.setup == setup).cloned() else { return };
    // Its row was deleted, or this is another design with the same ids.
    if crate::manufacture_nc_program::find(app, &asked.program).is_none() || app.manufacture_actions.last_in != app.session.uid {
        app.manufacture_actions.blocked = None;
        return;
    }
    let t = Tokens::get();
    let ready = crate::manufacture_actions::can_post(app, setup);
    let short = solidcraft_engine::cmd::manufacture_try_files::short_name;
    let mut pressed = None;
    let mut buttons = |ui: &mut egui::Ui, all: &[(String, &str, Do)]| {
        ui.horizontal_wrapped(|ui| {
            for (words, target, does) in all {
                let button = ui.add_enabled_ui(ready, |ui| ui_kit::button(ui, words, ui_kit::Button::Small)).inner;
                crate::scenario::publish_target(target, button.rect);
                if pressed_on(ui, &button, target) {
                    pressed = Some(*does);
                }
            }
        });
    };
    let again = [
        (tr!("ui.cam.nc.try_again").to_string(), "cam:nc-again", Do::Again),
        (tr!("ui.cam.nc.elsewhere").to_string(), "cam:nc-elsewhere", Do::Elsewhere),
    ];
    match &why {
        Why::There { name, next } => boxed(ui, t.warning, |ui| {
            ui_kit::status_line(ui, &tr!("ui.cam.nc.already_there", name = &short(name)), ui_kit::StatusTone::Warning);
            let mut all = Vec::new();
            if let Some((name, number)) = next {
                all.push((tr!("ui.cam.nc.post_next", name = &short(name)).to_string(), "cam:nc-next", Do::Next(*number)));
            }
            all.push((tr!("ui.cam.nc.replace").to_string(), "cam:nc-replace", Do::Replace));
            buttons(ui, &all);
        }),
        Why::Posted { name, .. } => boxed(ui, t.warning, |ui| {
            ui_kit::status_line(ui, &tr!("ui.cam.nc.posted_there", name = name), ui_kit::StatusTone::Warning);
            let elsewhere = (tr!("ui.cam.nc.elsewhere").to_string(), "cam:nc-elsewhere", Do::Elsewhere);
            buttons(ui, &[elsewhere, (tr!("ui.cam.nc.replace").to_string(), "cam:nc-replace", Do::Replace)]);
        }),
        Why::NotReached => boxed(ui, t.error, |ui| {
            ui_kit::status_line(ui, &tr!("ui.cam.nc.not_reached", machine = &asked.to.machine), ui_kit::StatusTone::Error);
            buttons(ui, &again);
        }),
        Why::Other(why) => boxed(ui, t.error, |ui| {
            ui_kit::status_line(ui, why, ui_kit::StatusTone::Error);
            buttons(ui, &again);
        }),
    }
    if let (Why::Posted { path, .. }, Some(does)) = (&why, pressed) {
        app.manufacture_actions.blocked = None;
        match does {
            Do::Replace => crate::manufacture_actions::post_over(app, &asked.program, path.clone()),
            _ => crate::manufacture_actions::post_program(app, &asked.program, asked.only_now),
        }
        return;
    }
    let post = |app: &mut SolveApp, to: ToMachine| post_program_as(app, &asked.program, asked.only_now, Some(to));
    match pressed {
        Some(Do::Next(number)) => post(app, ToMachine { number: Some(number), replace: false, ..asked.to.clone() }),
        Some(Do::Replace) => post(app, ToMachine { replace: true, ..asked.to.clone() }),
        Some(Do::Again) => post(app, ToMachine { replace: false, ..asked.to.clone() }),
        // This once: the machine keeps its own folder.
        Some(Do::Elsewhere) => {
            let (program, only_now, to) = (asked.program.clone(), asked.only_now, asked.to.clone());
            app.pick_folder("", move |app, path| {
                if let Some(folder) = path {
                    post_program_as(app, &program, only_now, Some(ToMachine { folder, replace: false, ..to }));
                }
            });
        }
        None => {}
    }
}

/// The programs this job posted: which program each file is, as it was last written.
fn posted_files(app: &SolveApp) -> impl Iterator<Item = (&NcProgram, &String)> {
    let programs = app.session.doc.manufacture.nc_programs.iter();
    programs.flat_map(|p| p.last_post.iter().flat_map(move |l| l.files.iter().map(move |f| (p, f))))
}

/// The name Save As starts with for `program`, which has no folder of its own: its own one, or the
/// setup's, with a try's mark where that is the name of another program posted already. In the
/// folder the setup's posts went to, where one is known.
pub(crate) fn save_as(app: &SolveApp, program: &NcProgram, ext: &str) -> String {
    let m = &app.session.doc.manufacture;
    let setup = m.setup(&program.setup);
    let name = program.name.clone().or_else(|| setup.map(|s| s.name.clone())).unwrap_or_default();
    let name: String = name.chars().map(|c| if c.is_control() || r#"<>:"/\|?*"#.contains(c) { '-' } else { c }).collect();
    let name = if name.trim().is_empty() { "program".to_string() } else { name.trim().to_string() };
    let taken = |name: &str| {
        let stem = |file: &str| Path::new(file.rsplit(['/', '\\']).next().unwrap_or(file)).file_stem().map(|s| s.to_string_lossy().into_owned());
        posted_files(app).any(|(p, f)| p.id != program.id && stem(f).is_some_and(|s| s.eq_ignore_ascii_case(name)))
    };
    let marked = || {
        let its = setup.into_iter().flat_map(|s| &s.operations).filter(|o| !o.suppressed && program.takes(&o.id));
        let letter = program.try_as.unwrap_or_else(|| try_letter(its));
        (1..=u32::MAX).map(|n| format!("{name}{letter}{n}")).find(|n| !taken(n))
    };
    let name = if program.try_as.is_some() || taken(&name) { marked().unwrap_or(name) } else { name };
    let file = format!("{name}.{ext}");
    folder_known(app, program).map_or_else(|| file.clone(), |d| d.join(&file).to_string_lossy().into_owned())
}

/// The folder `program` went to last, else one picked for another program of its setup or where
/// that one went.
pub(crate) fn folder_known(app: &SolveApp, program: &NcProgram) -> Option<PathBuf> {
    let mut of_setup = app.session.doc.manufacture.nc_programs.iter().filter(|p| p.setup == program.setup);
    posted_folder(program).or_else(|| of_setup.find_map(|p| p.folder.as_ref().map(PathBuf::from).or_else(|| posted_folder(p))))
}

/// The folder `program` was last posted in; a machine's own is none of the part's.
pub(crate) fn posted_folder(program: &NcProgram) -> Option<PathBuf> {
    let last = program.last_post.as_ref()?;
    let file = last.files.first().filter(|f| !last.at_machine.contains(f))?;
    Path::new(file).parent().filter(|d| !d.as_os_str().is_empty()).map(Path::to_path_buf)
}

/// What to ask before `program` is written to `path`, picked in Save As: a program this job posted
/// is there, and it may be running. Whether Windows asks too is not known.
pub(crate) fn posted_there(app: &SolveApp, program: &NcProgram, path: &str) -> Option<(Asked, Why)> {
    let plain = |p: &str| p.replace('\\', "/").to_lowercase();
    let picked = plain(path);
    let (_, file) = posted_files(app).find(|(_, f)| plain(f) == picked)?;
    let name = file.rsplit(['/', '\\']).next().unwrap_or(file).to_string();
    let asked = Asked { setup: program.setup.clone(), program: program.id.clone(), only_now: None, to: ToMachine::default() };
    Some((asked, Why::Posted { name, path: path.to_string() }))
}

/// The choice (of [`post_as::CHOICES`]) a post of `program` goes out as: `only_now`, its own letter's
/// try, or what is picked for it.
pub(crate) fn choice_of(app: &SolveApp, program: &NcProgram, only_now: Option<&'static str>) -> &'static str {
    let own = || program.try_as.and_then(|l| post_as::CHOICES.get(post_as::of_letter(l)).copied());
    only_now.or_else(own).unwrap_or_else(|| post_as::choice(&app.manufacture_actions.post_as, &program.id))
}

#[cfg(test)]
#[path = "manufacture_post_where_tests.rs"]
mod tests;
