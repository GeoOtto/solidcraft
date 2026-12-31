//! Picking a vise's jaws. Every vise shows the same three picture buttons (George, 2026-12-31: "i want
//! the automatic gripper and softjaw options for all vises"), then its own jaws and the ones the library
//! has for it. With "Different jaw on each side" ticked, a box for each jaw (George, 2026-12-30: "you
//! put in the vice, and then you can pick the 2 vice jaws") lists the jaws it can have.

use serde_json::json;
use solidcraft_engine::cmd::manufacture_jaw_versions::{
    NotCut, STEP, blank_set, blanks_of, dovetail_of, fit, fit_blanks, fit_step, gripper_step, own_jaws_can_be_cut, sides_of, step_of,
};
use solidcraft_engine::doc::Document;
use solidcraft_engine::doc::expr::Kind;
use solidcraft_engine::doc::manufacture::model::{FixtureDef, FixtureUse, JawBlank, JawGrip, JawSet};

use crate::SolveApp;
use crate::length_input;
use crate::manufacture_fixture_hover::What;
use crate::manufacture_fixture_rows::{self as fixture_rows, Asked, Fixture};
use crate::manufacture_page as page;
use crate::manufacture_setup_art as art;
use crate::manufacture_workholding::{CUT_INTO, TURNS, UseFields, WorkholdingFields, follow, read_library};
use crate::ui_kit::{self, BackingTooltipExt as _};

/// The boxes for the two soft jaws' sizes, the fixed one's and the moving one's: thickness, height
/// and width, each as typed and as last shown ([`follow`]).
pub(crate) type SizeBoxes = [[(String, String); 3]; 2];

/// The vise with "Different jaw on each side" ticked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Open {
    /// The vise, by its use id.
    pub id: String,
    /// The jaw whose list is open: true for the moving one.
    pub list: Option<bool>,
    /// The last two picked can't go on together.
    pub wrong: bool,
    /// The list still has to be scrolled into view: it opens under the boxes, often past the
    /// form's lower edge.
    pub reveal: bool,
}

/// What a picture button or the list offers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Offer<'a> {
    /// Dovetail jaws when the stock needs them.
    Automatic,
    /// The library's gripper jaws, or a gripper step cut in the vise's own.
    Gripper,
    /// Jaws cut to the part.
    Soft,
    /// The jaws the model shows.
    Own,
    Set(&'a str),
}

/// Whether `def` closes two jaws on the stock.
pub(crate) fn is_vise(def: &FixtureDef) -> bool {
    def.slide.is_some() && def.seat.is_some()
}

/// Whether `def` can be left to pick its jaws by the stock.
fn can_pick(def: &FixtureDef) -> bool {
    is_vise(def) || def.jaw_sets.iter().any(|j| !j.grips.is_plain())
}

/// The jaws the library lists for `def`.
fn listed(def: &FixtureDef) -> impl Iterator<Item = &JawSet> {
    def.jaw_sets.iter().filter(|j| j.pair.is_none())
}

/// The library's gripper jaws: its first ones that say where stock sits.
fn gripper(def: &FixtureDef) -> Option<&JawSet> {
    listed(def).find(|j| j.grips == JawGrip::Gripper && j.seat.is_some())
}

/// The jaw set on `u` now, if one is picked.
fn set_on(u: &UseFields) -> Option<&JawSet> {
    u.jaw_set.checked_sub(1).and_then(|k| u.def.jaw_sets.get(k))
}

/// Whether `set` is what the Gripper button stands for: dovetail stock is held in the same jaws.
fn is_gripper(def: &FixtureDef, set: &JawSet) -> bool {
    step_of(set).is_some() || gripper(def).is_some_and(|g| g.name == set.name || dovetail_of(def, g).is_some_and(|d| d.name == set.name))
}

/// The library jaws on `u` now, the fixed one and the moving one; `None` for the vise's own.
fn jaws_on(u: &UseFields) -> [Option<&str>; 2] {
    set_on(u).map_or([None; 2], |set| sides_of(&u.def, Some(&set.name)))
}

/// The buttons that are lit on `u`: soft jaws can be cut from jaws of the library.
fn lit(u: &UseFields) -> [Option<Offer<'_>>; 2] {
    let blank = match (set_on(u), jaws_on(u)) {
        (Some(set), _) if is_gripper(&u.def, set) => Some(Offer::Gripper),
        (Some(_), [Some(a), Some(b)]) if a == b => Some(Offer::Set(a)),
        (Some(_), _) => None,
        (None, _) if u.gripper && !u.plain_jaws && gripper(&u.def).is_some() => Some(Offer::Gripper),
        (None, _) if can_pick(&u.def) && !u.plain_jaws => Some(Offer::Automatic),
        (None, _) => Some(Offer::Own),
    };
    if u.cut { [Some(Offer::Soft), blank.filter(|b| matches!(b, Offer::Set(_)))] } else { [blank, None] }
}

/// Puts jaw sets `jaws` on the fixed and the moving jaw (`None`: the jaw the model shows). False,
/// with the jaws as they were, when the two can't go on together.
pub(crate) fn put_on(u: &mut UseFields, [fixed, moving]: [Option<&str>; 2]) -> bool {
    let Some(name) = fit(&mut u.def, fixed, moving) else { return false };
    wear(u, name.as_deref());
    true
}

/// `u` holds with jaw set `name` of its own; `None`: the jaws the model shows.
fn wear(u: &mut UseFields, name: Option<&str>) {
    u.jaw_set = name.and_then(|n| u.def.jaw_sets.iter().position(|j| j.name == n)).map_or(0, |k| k + 1);
    u.plain_jaws = u.jaw_set == 0 && can_pick(&u.def);
    u.gripper = false;
}

/// Cuts the gripper step in the own jaws of `u`. False when they can't have one.
pub(crate) fn put_step(u: &mut UseFields) -> bool {
    let Ok(name) = fit_step(&mut u.def) else { return false };
    wear(u, Some(&name));
    true
}

/// The soft jaws of a size of their own on `u`, the fixed one and the moving one.
pub(crate) fn blanks_on(u: &UseFields) -> Option<&[JawBlank; 2]> {
    set_on(u).and_then(blanks_of)
}

/// Puts soft jaws of sizes `blanks` on `u` in place of its own; a size of 0 is the usual one. False,
/// with `u` as it was, when they can't go on.
pub(crate) fn put_blanks(u: &mut UseFields, blanks: &[JawBlank; 2]) -> bool {
    let Ok(name) = fit_blanks(&mut u.def, blanks) else { return false };
    wear(u, Some(&name));
    true
}

/// Takes from the setup as drawn the hard jaws the soft ones of `u` go in place of, and with them the
/// sizes nobody typed.
pub(crate) fn take_blanks(u: &mut UseFields, drawn: &FixtureUse) {
    let made = drawn.def.jaw_sets.iter().find(|j| Some(&j.name) == drawn.config.jaw_set.as_ref()).and_then(blanks_of);
    let (Some(made), Some(now)) = (made, blanks_on(u)) else { return };
    if made != now {
        put_blanks(u, &made.clone());
    }
}

/// Three sizes of a soft jaw: its thickness, height and width.
fn sizes(b: &JawBlank) -> [f64; 3] {
    [b.thickness, b.height, b.width]
}

/// The boxes left alone show the sizes the soft jaws of `u` have.
fn follow_sizes(doc: &Document, u: &mut UseFields) {
    let Some(now) = blanks_on(u).map(|b| [sizes(&b[0]), sizes(&b[1])]) else { return };
    for ((typed, shown), mm) in u.blank.as_flattened_mut().iter_mut().zip(now.as_flattened()) {
        // Not known before the setup is first drawn.
        follow(typed, shown, (*mm > 0.0).then(|| length_input::shown(doc, *mm)));
    }
}

/// The sizes typed on `u`, for the soft jaws on it.
///
/// # Errors
/// A box that doesn't read as a length above 0, or jaws too short to hold anything.
pub(crate) fn typed_sizes(doc: &Document, u: &UseFields) -> Result<Option<[JawBlank; 2]>, String> {
    let Some(mut out) = blanks_on(u).cloned() else { return Ok(None) };
    for (b, boxes) in out.iter_mut().zip(&u.blank) {
        for (size, (typed, shown)) in [&mut b.thickness, &mut b.height, &mut b.width].into_iter().zip(boxes) {
            if typed != shown {
                *size = if typed.trim().is_empty() { 0.0 } else { length_input::eval(doc, typed, Kind::Length).map_err(|e| e.to_string())? };
                // An empty box is the usual size; a 0 in it is no size.
                if !typed.trim().is_empty() && *size <= 0.0 {
                    return Err(tr!("ui.cam.fix_soft_no_size", typed = typed.trim()));
                }
            }
        }
    }
    match blank_set(&u.def, &out) {
        Err(why @ NotCut::UnderFloor) => Err(why_not(why).to_string()),
        _ => Ok(Some(out)),
    }
}

/// The size boxes of the soft jaws on `u`: one line for both, or with `each` one for each jaw.
fn size_rows(ui: &mut egui::Ui, doc: &Document, u: &mut UseFields, each: bool) {
    follow_sizes(doc, u);
    let names = sides(u);
    let id = u.use_id().to_string();
    for k in 0..if each { 2 } else { 1 } {
        if each {
            ui_kit::text(ui, &names[k], ui_kit::Text::Note(if k == 0 { "cam_fix_size_fixed" } else { "cam_fix_size_moving" }));
        }
        page::in_line::<3>(ui, |ui, i| {
            let (label, tip, called) = [
                (tr!("ui.cam.fix_soft_thickness"), tr!("ui.cam.fix_soft_thickness_tip"), "thickness"),
                (tr!("ui.cam.fix_soft_height"), tr!("ui.cam.fix_soft_height_tip"), "height"),
                (tr!("ui.cam.fix_soft_width"), tr!("ui.cam.fix_soft_width_tip"), "width"),
            ][i];
            let (typed, shown) = &mut u.blank[k][i];
            let row = ui.scope(|ui| page::typed_in(ui, |ui| ui_kit::with_row_label_tooltip(ui, tip, |ui| ui_kit::expr_row(ui, label, typed))));
            crate::scenario::publish_target(&format!("cam:fix-soft:{id}:{}:{called}", if k == 0 { "fixed" } else { "moving" }), row.response.rect);
            // Nothing is left blank: a cleared box goes back to the usual size.
            if !row.inner && typed.trim().is_empty() {
                typed.clone_from(shown);
            }
        });
    }
    let Ok(Some(mut now)) = typed_sizes(doc, u) else { return };
    if !each {
        let [fixed, moving] = &mut now;
        (moving.thickness, moving.height, moving.width) = (fixed.thickness, fixed.height, fixed.width);
    }
    if blanks_on(u) != Some(&now) {
        put_blanks(u, &now);
    }
}

/// The name for the soft jaws on `u` and the button that saves them with the vise: whether it was
/// pressed.
pub(crate) fn save_rows(ui: &mut egui::Ui, u: &mut UseFields) -> bool {
    if blanks_on(u).is_none() {
        return false;
    }
    ui_kit::text_row(ui, tr!("ui.cam.fix_soft_name"), &mut u.jaws_name, tr!("ui.cam.fix_soft_name_hint"));
    let button = ui_kit::icon_label_button(ui, tr!("ui.cam.fix_soft_save"), "save", true, false);
    crate::scenario::publish_target(&format!("cam:fix-soft-save:{}", u.use_id()), button.rect);
    button.backing_on_hover_text(tr!("ui.cam.fix_soft_save_tip")).clicked()
}

/// Saves the soft jaws of fixture `i` with its vise in the library, uncut, and puts the saved ones on
/// in their place.
///
/// # Errors
/// Why they weren't saved, in shop words.
pub(crate) fn save_blanks(app: &mut SolveApp, f: &mut WorkholdingFields, i: usize) -> Result<(), String> {
    let Some(u) = f.uses.get(i) else { return Ok(()) };
    let Some([fixed, moving]) = typed_sizes(&app.session.doc, u)? else { return Ok(()) };
    let name = u.jaws_name.trim().to_string();
    if name.is_empty() {
        return Err(tr!("ui.cam.fix_soft_needs_name").to_string());
    }
    let size = |b: &JawBlank| json!({"thickness": b.thickness, "height": b.height, "width": b.width});
    let p = json!({"folder": f.folder, "fixture": u.def.id, "name": name, "fixed": size(&fixed), "moving": size(&moving)});
    let shop_error = |e: String| crate::manufacture_window::shop_error(&e).to_string();
    let answer = app.session.execute("cam.fixtures.soft_jaws.save", &p).map_err(|e| shop_error(e.to_string()))?;
    let def: FixtureDef = serde_json::from_value(answer["fixture"].clone()).map_err(|e| e.to_string())?;
    if let (Some(u), Some(set)) = (f.uses.get_mut(i), def.jaw_sets.into_iter().find(|j| j.name == name)) {
        wear_saved(u, set);
    }
    let folder = f.folder.clone();
    read_library(app, f, &folder);
    Ok(())
}

/// `u` holds with the library's jaws `set` instead of its own of the same size, cut as they were.
fn wear_saved(u: &mut UseFields, set: JawSet) {
    let name = set.name.clone();
    u.def.jaw_sets.retain(|j| j.name != name);
    u.def.jaw_sets.push(set);
    if put_on(u, [Some(&name); 2]) {
        u.jaws_name.clear();
        u.blank_was = None;
    }
}

/// The jaws of the library soft jaws are cut from on `u`: the plain ones on it, else the vise's own
/// (`None`), else the first plain ones.
fn blank(u: &UseFields) -> Result<Option<String>, NotCut> {
    let plain = |j: &&JawSet| j.pair.is_none() && j.grips.is_plain() && j.seat.is_some();
    if let Some(on) = set_on(u).filter(plain) {
        return Ok(Some(on.name.clone()));
    }
    match own_jaws_can_be_cut(&u.def) {
        Ok(()) => Ok(None),
        Err(why) => listed(&u.def).find(plain).map(|j| Some(j.name.clone())).ok_or(why),
    }
}

/// Puts `offer` on both jaws of `u`. False, with `u` as it was, for one it can't have.
pub(crate) fn pick(doc: &Document, u: &mut UseFields, offer: Offer<'_>) -> bool {
    let mut cut = false;
    if let Some(on) = blanks_on(u).cloned() {
        u.blank_was = Some(on);
    }
    let done = match offer {
        Offer::Automatic => {
            let done = put_on(u, [None, None]);
            u.plain_jaws = false;
            done
        }
        Offer::Own => put_on(u, [None, None]),
        Offer::Gripper => match gripper(&u.def).map(|g| g.name.clone()) {
            Some(name) => put_on(u, [Some(&name); 2]),
            None => put_step(u),
        },
        Offer::Soft => {
            cut = true;
            match blank(u) {
                Ok(Some(name)) => put_on(u, [Some(&name); 2]),
                // In place of the vise's own, of the size they last had here, else the usual one.
                Ok(None) => {
                    let sizes = u.blank_was.clone().unwrap_or_default();
                    put_blanks(u, &sizes)
                }
                Err(_) => false,
            }
        }
        Offer::Set(name) => {
            // Plain jaws picked while soft jaws are on are the ones to cut; a second press leaves them whole.
            let plain = u.def.jaw_sets.iter().any(|j| j.name == name && j.grips.is_plain());
            cut = u.cut && plain && jaws_on(u) != [Some(name); 2];
            put_on(u, [Some(name); 2])
        }
    };
    if done {
        set_cut(doc, u, cut);
    }
    done
}

/// Cuts the jaws of `u` to the part, or leaves them whole.
fn set_cut(doc: &Document, u: &mut UseFields, cut: bool) {
    if cut && !u.cut {
        if u.cut_into.trim().is_empty() {
            (u.cut_into, u.cut_clearance) = (length_input::shown(doc, CUT_INTO), length_input::shown(doc, 0.0));
        }
        // Jaws cut to the part carry it on their own floor.
        u.parallels = false;
    }
    u.cut = cut;
}

/// Puts library jaws `set` (`None`: the vise's own) on one jaw of `u`.
fn pick_side(u: &mut UseFields, set: Option<&str>, moving: bool) -> bool {
    let mut jaws = jaws_on(u).map(|n| n.map(str::to_string));
    jaws[usize::from(moving)] = set.map(str::to_string);
    put_on(u, [jaws[0].as_deref(), jaws[1].as_deref()])
}

/// Why a button is gray.
fn why_not(why: NotCut) -> &'static str {
    match why {
        NotCut::OnePiece => tr!("ui.cam.fix_jaws_one_piece"),
        NotCut::NoSeat => tr!("ui.cam.fix_jaws_no_seat"),
        NotCut::TooLow => tr!("ui.cam.fix_jaws_too_low"),
        NotCut::UnderFloor => tr!("ui.cam.fix_soft_under_floor"),
    }
}

fn drawn(def: &FixtureDef, offer: Offer<'_>) -> fn(&egui::Painter, egui::Rect) {
    match offer {
        Offer::Automatic => art::jaws_auto,
        Offer::Gripper => art::jaws_gripper,
        Offer::Soft => art::jaws_soft,
        Offer::Own => art::jaws_plain,
        Offer::Set(name) => match def.jaw_sets.iter().find(|j| j.name == name).map(|j| j.grips) {
            Some(JawGrip::Gripper) => art::jaws_gripper,
            Some(JawGrip::Dovetail { .. }) => art::jaws_dovetail,
            _ => art::jaws_plain,
        },
    }
}

fn called(offer: Offer<'_>) -> &str {
    match offer {
        Offer::Automatic => tr!("ui.cam.fix_jaws_auto_short"),
        Offer::Gripper => tr!("ui.cam.fix_jaws_gripper"),
        Offer::Soft => tr!("ui.cam.fix_jaws_soft"),
        Offer::Own => tr!("ui.cam.fix_jaws_own"),
        Offer::Set(name) => name,
    }
}

/// What a button's hover says of `offer` on `u`, or why it is gray. `holds`: the vise holds the stock.
fn about(doc: &Document, u: &UseFields, offer: Offer<'_>, holds: bool) -> Result<String, &'static str> {
    Ok(match offer {
        Offer::Automatic => tr!("ui.cam.fix_jaws_auto_tip").to_string(),
        Offer::Gripper => match gripper(&u.def) {
            Some(set) => tr!("ui.cam.fix_jaws_gripper_tip", jaws = set.name.as_str()),
            None => {
                gripper_step(&u.def).map_err(why_not)?;
                let [deep, back] = [STEP.deep, STEP.back].map(|mm| length_input::shown(doc, mm));
                tr!("ui.cam.fix_jaws_step_tip", deep = deep.as_str(), back = back.as_str())
            }
        },
        Offer::Soft => {
            if !holds {
                return Err(tr!("ui.cam.fix_jaws_not_holding"));
            }
            blank(u).map_err(why_not)?;
            tr!("ui.cam.fix_cut_tip").to_string()
        }
        Offer::Own => tr!("ui.cam.fix_jaws_own_tip").to_string(),
        Offer::Set(name) => tr!("ui.cam.fix_jaws_set_tip", jaws = name),
    })
}

/// The buttons `u` shows, in their order: the three every vise has, then its own jaws and the
/// library's, without the ones the Gripper button stands for.
fn offers(def: &FixtureDef) -> Vec<Offer<'_>> {
    let mut out = Vec::new();
    if can_pick(def) {
        out.push(Offer::Automatic);
    }
    let vise = is_vise(def);
    if vise {
        out.extend([Offer::Gripper, Offer::Soft]);
    }
    out.push(Offer::Own);
    out.extend(listed(def).filter(|j| !(vise && is_gripper(def, j))).map(|j| Offer::Set(&j.name)));
    out
}

/// What the two jaws are called: by the side they are on where both of them move.
fn sides(u: &UseFields) -> [String; 2] {
    let turn = TURNS.get(u.turn).copied().unwrap_or_default();
    match solidcraft_engine::cmd::manufacture_reversed_jaws::sides(&u.def, turn) {
        Some(sides) if u.def.slide.is_some_and(|s| s.centering) => sides.map(|side| tr!("ui.cam.fix_jaw_side", side = side)),
        _ => [tr!("ui.cam.fix_jaw_fixed").to_string(), tr!("ui.cam.fix_jaw_moving").to_string()],
    }
}

/// The jaws of `u`. `holds`: the vise holds the stock.
pub(crate) fn show(ui: &mut egui::Ui, doc: &Document, u: &mut UseFields, open: &mut Option<Open>, folder: &str, holds: bool) {
    let id = u.use_id().to_string();
    let [fixed, moving] = jaws_on(u);
    let blanks = blanks_on(u).map(|b| [sizes(&b[0]), sizes(&b[1])]);
    let differ = fixed != moving || blanks.is_some_and(|[a, b]| a != b);
    let mut each = differ || open.as_ref().is_some_and(|o| o.id == id);
    if each && blanks.is_none() {
        one_each(ui, u, open, folder);
    } else {
        let def = u.def.clone();
        let offers = offers(&def);
        let lit = lit(u);
        let on: Vec<bool> = offers.iter().map(|o| lit.contains(&Some(*o))).collect();
        let about: Vec<Result<String, &str>> = offers.iter().map(|o| about(doc, u, *o, holds)).collect();
        // One that is on is never gray: it still shows what the vise has.
        let off: Vec<usize> = (0..offers.len()).filter(|&k| about[k].is_err() && !on[k]).collect();
        let tiles: Vec<page::Tile<'_>> = offers
            .iter()
            .enumerate()
            .map(|(k, offer)| page::Tile {
                art: page::Art::Drawn(drawn(&def, *offer)),
                label: called(*offer),
                about: match &about[k] {
                    Ok(tip) => tip,
                    Err(why) => why,
                },
                on: on[k],
                target: format!("cam:fix-jaws:{id}:{}", target(*offer)),
            })
            .collect();
        if let Some(offer) = page::tile_lines(ui, "cam_fix_jaws", 3, &tiles, &off).and_then(|k| offers.get(k)) {
            pick(doc, u, *offer);
        }
    }
    let soft = blanks_on(u).is_some();
    // With no jaws of the library there is nothing to put on one side only.
    if u.def.slide.is_none() || (!soft && listed(&u.def).next().is_none()) {
        return;
    }
    if ui_kit::checkbox_row_with_help(ui, "cam_fix_jaw_each", tr!("ui.cam.fix_jaw_each"), each, tr!("ui.cam.fix_jaw_each_tip")) {
        if each {
            // The fixed jaw's goes on both.
            if soft {
                u.blank[1] = Default::default();
            } else if differ {
                let fixed = jaws_on(u)[0].map(str::to_string);
                put_on(u, [fixed.as_deref(); 2]);
            }
            *open = None;
        } else {
            *open = Some(Open { id, list: None, wrong: false, reveal: false });
        }
        each = !each;
    }
    if soft {
        size_rows(ui, doc, u, each);
    }
}

/// A button's name for the control channel.
fn target(offer: Offer<'_>) -> &str {
    match offer {
        Offer::Automatic => "automatic",
        Offer::Gripper => "gripper",
        Offer::Soft => "soft",
        Offer::Own => "own",
        Offer::Set(name) => name,
    }
}

/// A box for each of the two jaws of `u`, and the list of the one pressed.
fn one_each(ui: &mut egui::Ui, u: &mut UseFields, open: &mut Option<Open>, folder: &str) {
    let id = u.use_id().to_string();
    let sides = sides(u);
    let def = u.def.clone();
    let step = set_on(u).is_some_and(|s| step_of(s).is_some());
    let automatic = lit(u)[0] == Some(Offer::Automatic);
    let now = jaws_on(u).map(|n| match n {
        Some(name) => Offer::Set(name),
        None if step => Offer::Gripper,
        None if automatic => Offer::Automatic,
        None => Offer::Own,
    });
    let is_open = |moving: bool| open.as_ref().is_some_and(|o| o.id == id && o.list == Some(moving));
    let labels = [0, 1].map(|k: usize| tr!("ui.cam.fix_jaw_on", side = sides[k].as_str(), jaw = called(now[k])));
    let about = [0, 1].map(|k: usize| format!("{}\n{}", labels[k], tr!("ui.cam.fix_jaw_tip")));
    let tiles = [0, 1].map(|k: usize| page::Tile {
        art: page::Art::Drawn(drawn(&def, now[k])),
        label: &labels[k],
        about: &about[k],
        on: is_open(k == 1),
        target: format!("cam:fix-jaw:{id}:{}", if k == 1 { "moving" } else { "fixed" }),
    });
    if let Some(k) = page::tile_line(ui, "cam_fix_jaw_pair", &tiles) {
        let moving = k == 1;
        let list = (!is_open(moving)).then_some(moving);
        *open = Some(Open { id: id.clone(), list, wrong: false, reveal: list.is_some() });
    }
    let Some((o, moving)) = open.as_mut().filter(|o| o.id == id).and_then(|o| o.list.map(|m| (o, m))) else { return };
    if o.wrong {
        ui_kit::text(ui, tr!("ui.cam.fix_jaw_wrong"), ui_kit::Text::Error("cam_fix_jaw_wrong"));
    }
    // The pictures are drawn from the jaws as the library has them.
    let sets: Vec<Option<&str>> = std::iter::once(None).chain(listed(&def).map(|j| Some(j.name.as_str()))).collect();
    let keys: Vec<String> = (0..sets.len()).map(|k| k.to_string()).collect();
    let list: Vec<Fixture<'_>> = sets
        .iter()
        .zip(&keys)
        .map(|(set, key)| {
            let offer = set.map_or(Offer::Own, Offer::Set);
            Fixture {
                what: set.map_or(What::Library(&def), |name| What::Jaws(&def, name)),
                stand_in: drawn(&def, offer),
                key,
                name: called(offer),
                part: "",
                detail: String::new(),
                starred: false,
                menu: Vec::new(),
            }
        })
        .collect();
    let top = ui.cursor().min;
    let asked = fixture_rows::show(ui, (folder, "cam:fix-jaws"), fixture_rows::Look::SmallPictures, &list, |_, _| {});
    if std::mem::take(&mut o.reveal) {
        ui.scroll_to_rect(egui::Rect::from_min_max(top, egui::pos2(ui.max_rect().right(), ui.cursor().top())), None);
    }
    if let Some(Asked::Open(k)) = asked
        && let Some(set) = sets.get(k)
    {
        o.wrong = !pick_side(u, *set, moving);
        if !o.wrong {
            o.list = None;
        }
    }
}

#[cfg(test)]
#[path = "manufacture_jaw_pick_tests.rs"]
pub(crate) mod tests;
