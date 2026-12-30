//! Picking a vise's two jaws (George, 2026-12-30: "you put in the vice, and then you can pick the
//! 2 vice jaws"): a box for each jaw on the vise's card, and a press on one lists the jaws the
//! vise has, each by its picture. A pick goes on both jaws, or with that unticked on the one.

use solidcraft_engine::cmd::manufacture_jaw_versions::{fit, sides_of};
use solidcraft_engine::doc::manufacture::model::{FixtureDef, JawGrip};

use crate::manufacture_fixture_hover::What;
use crate::manufacture_fixture_rows::{self as fixture_rows, Asked, Fixture};
use crate::manufacture_page as page;
use crate::manufacture_setup_art as art;
use crate::manufacture_workholding::{TURNS, UseFields};
use crate::ui_kit;

/// The jaw whose list is open.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Open {
    /// The vise, by its use id.
    pub id: String,
    pub moving: bool,
    /// What is picked goes on both jaws.
    pub both: bool,
    /// The last two picked can't go on together.
    pub wrong: bool,
    /// The list still has to be scrolled into view: it opens under the boxes, often past the
    /// form's lower edge.
    pub reveal: bool,
}

/// What the list offers.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Offer<'a> {
    /// Gripper or dovetail jaws when the stock needs them.
    Automatic,
    /// The jaws the model shows.
    Own,
    Set(&'a str),
}

/// Whether the stock can pick the jaws of `def`.
fn can_pick(def: &FixtureDef) -> bool {
    def.jaw_sets.iter().any(|j| !j.grips.is_plain())
}

/// The jaws on `u` now, the fixed one and the moving one.
fn on_now(u: &UseFields) -> [Offer<'_>; 2] {
    match u.jaw_set.checked_sub(1).and_then(|k| u.def.jaw_sets.get(k)) {
        Some(set) => sides_of(&u.def, Some(&set.name)).map(|n| n.map_or(Offer::Own, Offer::Set)),
        None if can_pick(&u.def) && !u.plain_jaws => [Offer::Automatic; 2],
        None => [Offer::Own; 2],
    }
}

/// Puts jaw sets `jaws` on the fixed and the moving jaw (`None`: the jaw the model shows). False,
/// with the jaws as they were, when the two can't go on together.
pub(crate) fn put_on(u: &mut UseFields, [fixed, moving]: [Option<&str>; 2]) -> bool {
    let Some(name) = fit(&mut u.def, fixed, moving) else { return false };
    u.jaw_set = name.and_then(|n| u.def.jaw_sets.iter().position(|j| j.name == n)).map_or(0, |k| k + 1);
    u.plain_jaws = u.jaw_set == 0 && can_pick(&u.def);
    true
}

/// Puts `offer` on one jaw of `u`, or on `both`.
fn pick(u: &mut UseFields, offer: Offer<'_>, moving: bool, both: bool) -> bool {
    let set = match offer {
        Offer::Automatic => {
            put_on(u, [None, None]);
            u.plain_jaws = false;
            return true;
        }
        Offer::Own => None,
        Offer::Set(name) => Some(name),
    };
    let mut jaws = on_now(u).map(|o| if let Offer::Set(n) = o { Some(n.to_string()) } else { None });
    if both {
        jaws = [set, set].map(|n| n.map(str::to_string));
    } else {
        jaws[usize::from(moving)] = set.map(str::to_string);
    }
    put_on(u, [jaws[0].as_deref(), jaws[1].as_deref()])
}

fn drawn(def: &FixtureDef, offer: Offer<'_>) -> fn(&egui::Painter, egui::Rect) {
    let Offer::Set(name) = offer else { return art::jaws_plain };
    match def.jaw_sets.iter().find(|j| j.name == name).map(|j| j.grips) {
        Some(JawGrip::Gripper) => art::jaws_gripper,
        Some(JawGrip::Dovetail { .. }) => art::jaws_dovetail,
        _ => art::jaws_plain,
    }
}

fn called(offer: Offer<'_>) -> &str {
    match offer {
        Offer::Automatic => tr!("ui.cam.fix_jaws_auto_short"),
        Offer::Own => tr!("ui.cam.fix_jaws_own"),
        Offer::Set(name) => name,
    }
}

/// What the two jaws are called: by the side they are on where both of them move.
fn sides(u: &UseFields) -> [String; 2] {
    let turn = TURNS.get(u.turn).copied().unwrap_or_default();
    match solidcraft_engine::cmd::manufacture_reversed_jaws::sides(&u.def, turn) {
        Some(sides) if u.def.slide.is_some_and(|s| s.centering) => sides.map(|side| tr!("ui.cam.fix_jaw_side", side = side)),
        _ => [tr!("ui.cam.fix_jaw_fixed").to_string(), tr!("ui.cam.fix_jaw_moving").to_string()],
    }
}

/// The boxes of the two jaws of `u`, and the list of the one pressed.
pub(crate) fn show(ui: &mut egui::Ui, u: &mut UseFields, open: &mut Option<Open>, folder: &str) {
    let now = on_now(u);
    let sides = sides(u);
    let id = u.use_id().to_string();
    let is_open = |moving: bool| open.as_ref().is_some_and(|o| o.id == id && o.moving == moving);
    let labels = [0, 1].map(|k: usize| tr!("ui.cam.fix_jaw_on", side = sides[k].as_str(), jaw = called(now[k])));
    let about = [0, 1].map(|k: usize| format!("{}\n{}", labels[k], tr!("ui.cam.fix_jaw_tip")));
    let tiles = [0, 1].map(|k: usize| page::Tile {
        art: page::Art::Drawn(drawn(&u.def, now[k])),
        label: &labels[k],
        about: &about[k],
        on: is_open(k == 1),
        target: format!("cam:fix-jaw:{id}:{}", if k == 1 { "moving" } else { "fixed" }),
    });
    if let Some(k) = page::tile_line(ui, "cam_fix_jaw_pair", &tiles) {
        let moving = k == 1;
        *open = (!is_open(moving)).then(|| Open { id: id.clone(), moving, both: now[0] == now[1], wrong: false, reveal: true });
    }
    let Some(o) = open.as_mut().filter(|o| o.id == id) else { return };
    // A vise with no slide has one place for jaws: they go on together.
    if u.def.slide.is_some() {
        if ui_kit::checkbox_row_with_help(ui, "cam_fix_jaw_both", tr!("ui.cam.fix_jaw_both"), o.both, tr!("ui.cam.fix_jaw_both_tip")) {
            o.both = !o.both;
        }
    } else {
        o.both = true;
    }
    if o.wrong {
        ui_kit::text(ui, tr!("ui.cam.fix_jaw_wrong"), ui_kit::Text::Error("cam_fix_jaw_wrong"));
    }
    // The pictures are drawn from the jaws as the library has them.
    let def = u.def.clone();
    let mut offers = Vec::new();
    if can_pick(&def) {
        offers.push(Offer::Automatic);
    }
    offers.push(Offer::Own);
    offers.extend(def.jaw_sets.iter().filter(|j| j.pair.is_none()).map(|j| Offer::Set(&j.name)));
    let keys: Vec<String> = (0..offers.len()).map(|k| k.to_string()).collect();
    let list: Vec<Fixture<'_>> = offers
        .iter()
        .zip(&keys)
        .map(|(offer, key)| Fixture {
            what: if let Offer::Set(name) = offer { What::Jaws(&def, name) } else { What::Library(&def) },
            stand_in: drawn(&def, *offer),
            key,
            name: called(*offer),
            part: "",
            detail: String::new(),
            starred: false,
            menu: Vec::new(),
        })
        .collect();
    let top = ui.cursor().min;
    let asked = fixture_rows::show(ui, (folder, "cam:fix-jaws"), fixture_rows::Look::SmallPictures, &list, |_, _| {});
    if std::mem::take(&mut o.reveal) {
        ui.scroll_to_rect(egui::Rect::from_min_max(top, egui::pos2(ui.max_rect().right(), ui.cursor().top())), None);
    }
    if let Some(Asked::Open(k)) = asked
        && let Some(offer) = offers.get(k)
    {
        if pick(u, *offer, o.moving, o.both) {
            *open = None;
        } else {
            o.wrong = true;
        }
    }
}

#[cfg(test)]
#[path = "manufacture_jaw_pick_tests.rs"]
mod tests;
