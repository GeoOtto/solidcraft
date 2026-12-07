//! Key tips: tap Alt (press and release it alone, with no click or other key in between) and every
//! ribbon tab shows a letter; type one to open that tab, and its buttons show theirs; type a
//! button's letters to run it. Esc steps back a level, and a click or another Alt tap leaves.
//! Holding Alt shows nothing, so Alt with a click (a single-edge pick) or with a key (a shortcut)
//! is untouched. Every workspace's ribbon gets them, Manufacture's included.
//!
//! The letters are worked out from what the ribbon drew last frame (its published tab and button
//! rects), so nothing in the ribbon itself changes.

use egui::{Context, Event, Id, Key, Rect};

use crate::SolveApp;
use solidcraft_theme::Tokens;

/// Where the tips are.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Level {
    #[default]
    Off,
    /// The tabs show their letters.
    Tabs,
    /// The open tab's buttons show theirs.
    Buttons,
}

/// What a tip leads to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Target {
    Tab(String),
    Command(String),
}

#[derive(Clone, Debug, Default)]
struct State {
    level: Level,
    /// Alt went down alone and nothing else has happened since.
    armed: bool,
    /// The letters typed so far at this level.
    typed: String,
    /// Last frame's tips: their letters, what they lead to and where they were drawn.
    tips: Vec<(String, Target, Rect)>,
}

fn id() -> Id {
    Id::unique("sc_key_tips")
}

fn state(ctx: &Context) -> State {
    ctx.data(|d| d.get_temp::<State>(id())).unwrap_or_default()
}

fn store(ctx: &Context, s: State) {
    ctx.data_mut(|d| d.insert_temp(id(), s));
}

/// The current level, for tests and the status of the ribbon.
#[cfg(test)]
pub(crate) fn level(ctx: &Context) -> Level {
    state(ctx).level
}

/// Letters for `labels`, in order: one letter each while there are few enough, the first unused
/// letter of the label where it has one, else the first unused letter; two letters each when
/// there are more than 26, so no tip's letters start another's.
pub(crate) fn codes(labels: &[String]) -> Vec<String> {
    let letters = |l: &str| l.chars().filter(char::is_ascii_alphabetic).map(|c| c.to_ascii_uppercase()).collect::<Vec<char>>();
    let alphabet: Vec<char> = ('A'..='Z').collect();
    let mut used: Vec<String> = Vec::new();
    if labels.len() <= alphabet.len() {
        for label in labels {
            let pick = letters(label).into_iter().chain(alphabet.iter().copied()).map(String::from).find(|c| !used.contains(c));
            used.push(pick.unwrap_or_default());
        }
        return used;
    }
    for label in labels {
        let own = letters(label);
        let first = own.first().copied().unwrap_or('A');
        let own_pairs = own.iter().skip(1).map(move |second| format!("{first}{second}"));
        let any_pairs = alphabet.iter().flat_map(|a| alphabet.iter().map(move |b| format!("{a}{b}")));
        let pick = own_pairs.chain(any_pairs).find(|c| !used.contains(c));
        used.push(pick.unwrap_or_default());
    }
    used
}

/// The letter a key types, for a tip.
fn letter(key: Key) -> Option<char> {
    let name = key.name();
    let mut chars = name.chars();
    match (chars.next(), chars.next()) {
        (Some(c), None) if c.is_ascii_alphabetic() => Some(c.to_ascii_uppercase()),
        _ => None,
    }
}

/// The Key Tips command (`ui.key_tips`, F7 by default) asked for the tips this frame. A desktop
/// that keeps Alt for itself (George's shop PCs' window manager does) never lets the Alt tap
/// through, so the command is the other way in; it can be bound to any key.
static REQUESTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Turn the tips on (or off, when they show), as an Alt tap does.
pub(crate) fn toggle() {
    REQUESTED.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// Read this frame's keys before the shortcuts do: an Alt tap turns the tips on or off, and while
/// they show, letters and Esc are theirs.
pub(crate) fn input(app: &mut SolveApp, ctx: &Context) {
    let mut s = state(ctx);
    if REQUESTED.swap(false, std::sync::atomic::Ordering::Relaxed) {
        s.level = if s.level == Level::Off { Level::Tabs } else { Level::Off };
        s.typed.clear();
        s.armed = false;
    }
    let typing = ctx.egui_wants_keyboard_input();
    let mut picked: Option<Target> = None;
    ctx.input_mut(|i| {
        let mut kept = Vec::with_capacity(i.events.len());
        for event in std::mem::take(&mut i.events) {
            let mut take = false;
            match &event {
                Event::Key { key: Key::AltLeft | Key::AltRight, pressed, repeat, .. } => {
                    if *pressed && !*repeat {
                        s.armed = !typing;
                    } else if !*pressed && s.armed {
                        s.armed = false;
                        s.level = if s.level == Level::Off { Level::Tabs } else { Level::Off };
                        s.typed.clear();
                    }
                }
                Event::Key { key, pressed: true, .. } => {
                    s.armed = false;
                    if s.level != Level::Off {
                        take = true;
                        if *key == Key::Escape {
                            s.level = if s.level == Level::Buttons { Level::Tabs } else { Level::Off };
                            s.typed.clear();
                        } else if let Some(c) = letter(*key) {
                            s.typed.push(c);
                            let mut found = s.tips.iter().filter(|(code, _, _)| code.starts_with(&s.typed));
                            match (found.next(), found.next()) {
                                (Some((code, target, _)), None) if *code == s.typed => picked = Some(target.clone()),
                                (None, _) => s.typed.clear(),
                                _ => {}
                            }
                        }
                    }
                }
                // The letter's text goes with its key.
                Event::Text(_) if s.level != Level::Off => take = true,
                Event::PointerButton { pressed: true, .. } => {
                    s.armed = false;
                    s.level = Level::Off;
                    s.typed.clear();
                }
                _ => {}
            }
            if !take {
                kept.push(event);
            }
        }
        i.events = kept;
    });
    match picked {
        Some(Target::Tab(tab)) => {
            app.ui.tab = tab;
            if crate::toolbar::tabs_only(app) {
                app.ui.ribbon_open = true;
            }
            s.level = Level::Buttons;
            s.typed.clear();
            ctx.request_repaint();
        }
        Some(Target::Command(command)) => {
            s.level = Level::Off;
            s.typed.clear();
            app.start(&command);
        }
        None => {}
    }
    store(ctx, s);
}

/// Work out and draw the tips from what the ribbon drew this frame. Called after the ribbon.
pub(crate) fn paint(app: &SolveApp, ctx: &Context) {
    let mut s = state(ctx);
    if s.level == Level::Off {
        if !s.tips.is_empty() {
            s.tips.clear();
            store(ctx, s);
        }
        return;
    }
    let found: Vec<(String, Target, Rect)> = match s.level {
        Level::Off => Vec::new(),
        Level::Tabs => solidcraft_ui_registry::rects("toolbar_tab:")
            .into_iter()
            .filter_map(|(name, rect)| {
                let tab = name.strip_prefix("toolbar_tab:")?.to_string();
                Some((crate::toolbar::ribbon_label(app, &tab), Target::Tab(tab), rect))
            })
            .collect(),
        Level::Buttons => {
            let mut seen = Vec::new();
            solidcraft_ui_registry::rects("button:")
                .into_iter()
                .filter_map(|(name, rect)| {
                    let id = name.strip_prefix("button:")?;
                    let command = solidcraft_engine::find_command(id)?;
                    if seen.contains(&command.id) {
                        return None;
                    }
                    seen.push(command.id);
                    let label = app.tr_command(command.id, crate::workspace::ribbon_button_label(command)).to_string();
                    Some((label, Target::Command(command.id.to_string()), rect))
                })
                .collect()
        }
    };
    let mut found = found;
    // Left to right, then top to bottom, so the letters read in order.
    found.sort_by(|a, b| a.2.left().total_cmp(&b.2.left()).then(a.2.top().total_cmp(&b.2.top())));
    let labels: Vec<String> = found.iter().map(|(label, _, _)| label.clone()).collect();
    s.tips = codes(&labels).into_iter().zip(found).map(|(code, (_, target, rect))| (code, target, rect)).collect();
    let t = Tokens::get();
    let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Tooltip, id()));
    let font = egui::FontId::proportional(t.font_small);
    for (code, _, rect) in &s.tips {
        if !code.starts_with(&s.typed) {
            continue;
        }
        let galley = painter.layout_no_wrap(code.clone(), font.clone(), t.on_accent);
        let size = galley.size() + egui::vec2(t.space_6, t.space_4);
        let at = egui::Rect::from_center_size(egui::pos2(rect.center().x, rect.bottom() - size.y * 0.5), size);
        painter.rect_filled(at, t.radius_sm, t.accent);
        painter.galley(at.center() - galley.size() * 0.5, galley, t.on_accent);
    }
    store(ctx, s);
    ctx.request_repaint();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_tip_gets_its_own_letters_from_its_label_where_it_can() {
        let labels: Vec<String> = ["Model", "Sketch", "Surface", "Manufacture", "日本"].iter().map(|s| s.to_string()).collect();
        assert_eq!(codes(&labels), ["M", "S", "U", "A", "B"]);
        // More than 26: two letters each, so none starts another.
        let many: Vec<String> = (0..40).map(|n| format!("Tool {n}")).collect();
        let c = codes(&many);
        assert!(c.iter().all(|code| code.len() == 2));
        let mut unique = c.clone();
        unique.sort();
        unique.dedup();
        assert_eq!(unique.len(), c.len());
        assert_eq!(&c[..2], ["TO", "TL"]);
    }

    #[test]
    fn letters_come_from_letter_keys_only() {
        assert_eq!(letter(Key::A), Some('A'));
        assert_eq!(letter(Key::Num1), None);
        assert_eq!(letter(Key::Escape), None);
    }
}

#[cfg(test)]
mod harness_tests {
    use super::*;
    use crate::scenario::Harness;

    fn key(key: Key, pressed: bool) -> Event {
        Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: egui::Modifiers::default() }
    }

    #[test]
    fn an_alt_tap_shows_the_tabs_letters_and_typing_them_opens_a_tab() {
        let mut h = Harness::new();
        h.app.home.open = false;
        h.frames(2);
        // Alt held with another key, or with a click, is not a tap.
        h.frame_with(vec![key(Key::AltLeft, true), key(Key::A, true), key(Key::AltLeft, false)]);
        assert_eq!(level(&h.ctx), Level::Off);
        h.frame_with(vec![key(Key::AltLeft, true)]);
        h.frame_with(vec![
            Event::PointerButton {
                pos: egui::pos2(400.0, 400.0),
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::ALT,
            },
            key(Key::AltLeft, false),
        ]);
        assert_eq!(level(&h.ctx), Level::Off);
        // A clean tap: the tabs show letters.
        h.frame_with(vec![key(Key::AltLeft, true)]);
        h.frame_with(vec![key(Key::AltLeft, false)]);
        h.frames(1);
        assert_eq!(level(&h.ctx), Level::Tabs);
        let tips = state(&h.ctx).tips;
        let (code, target, _) = tips.iter().find(|(_, t, _)| *t == Target::Tab("MANUFACTURE".into())).expect("the Manufacture tab has a tip").clone();
        assert_eq!(target, Target::Tab("MANUFACTURE".into()));
        // Typing its letter opens the tab and shows its buttons' letters.
        let keys: Vec<Event> = code.chars().map(|c| key(Key::from_name(&c.to_string()).unwrap(), true)).collect();
        h.frame_with(keys);
        h.frames(1);
        assert_eq!(h.app.ui.tab, "MANUFACTURE");
        assert_eq!(level(&h.ctx), Level::Buttons);
        let tips = state(&h.ctx).tips;
        assert!(tips.iter().any(|(_, t, _)| *t == Target::Command("cam.setup.create".into())), "{tips:?}");
        // Esc steps back to the tabs, and again turns the tips off.
        h.frame_with(vec![key(Key::Escape, true)]);
        assert_eq!(level(&h.ctx), Level::Tabs);
        h.frame_with(vec![key(Key::Escape, true)]);
        assert_eq!(level(&h.ctx), Level::Off);
        // Where the desktop keeps Alt, the Key Tips command (F7) does the same.
        h.app.start("ui.key_tips");
        h.frames(1);
        assert_eq!(level(&h.ctx), Level::Tabs);
        h.app.start("ui.key_tips");
        h.frames(1);
        assert_eq!(level(&h.ctx), Level::Off);
    }
}
