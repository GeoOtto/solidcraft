//! The stock of a setup, kept in the design as a component of its own (George, 2026-12-27: "Put
//! every vise in the design" "And the stock"). A box, a round, a tube or a dovetail blank typed or
//! sized in the setup gets one when the setup is saved. A stock picked from the design is there
//! already, and what an earlier setup left is worked out, so neither gets a second.
//!
//! It is as the setup has it until a person changes it in Design: each save of the setup writes it
//! again. Changed there, it is the setup's stock from then on ([`follow`]), with what was typed kept
//! beside it ([`Setup::stock_typed`]). The setup draws the stock, so the component's eye is off, and it is workholding to all
//! that is made of the part ([`super::manufacture_fixture_left_out`]): in no export, mass or drawing.

use solidcraft_doc::ModelState;
use solidcraft_doc::manufacture::check_wcs;
use solidcraft_doc::manufacture::model::zero::{ZERO_AGREE_TOL, ZERO_MOVED_TOL};
use solidcraft_doc::manufacture::model::{DesignPiece, Frame, Setup, SetupFinding, Stock, StockAxis, StockChange, Tenon, TypedStock, copies};
use solidcraft_kernel::{Body, BoolOp};
use solidcraft_kernel_api::Vec3;

use super::manufacture::{body_box_in_wcs, move_zero, solve_picks, to_wcs};
use super::manufacture_fixture_piece::{PieceNow, in_the_design_itself, or_as_it_was, piece_bodies, piece_now, rolled_back, stand, worked_on};
use super::manufacture_fixture_solids::{design_to_wcs, frame_matrix, sha256_hex, stock_metal};
use super::manufacture_same_part::same_part;
use super::manufacture_soft_jaw_piece::{bodies_in, bring_in, import_of, text_of, write};
use crate::Session;

/// What the stock's body is called, in the design and in its text.
const BODY: &str = "Stock";

/// What the component of setup `name`'s stock is called.
fn called(name: &str) -> String {
    format!("Stock, {name}")
}

/// Gives setup `setup_id` its stock as a component, writes it again where nobody changed it, or
/// takes it out where the setup has no stock of its own any more. `before`: the setup as it was, or
/// `None` for a new one; an older setup whose stock this step leaves alone gets none. Part of the
/// setup's own undo step, which is never refused over it: what can't be made is tried again at the
/// next save.
pub(super) fn settle(s: &mut Session, setup_id: &str, before: Option<&Setup>) {
    // Rolled back, the design takes no new component at its end.
    if rolled_back(s) {
        return;
    }
    one_each(s, setup_id);
    let Some(setup) = s.doc.manufacture.setup(setup_id).cloned() else { return };
    // Changed in Design it is a person's own, and the setup's stock.
    if setup.stock_typed.is_some() {
        if let Some(piece) = &setup.stock_piece {
            rename(s, piece.component, before.map(|b| called(&b.name)), &called(&setup.name));
        }
        return;
    }
    if !setup.stock.is_typed() {
        if let Some(piece) = &setup.stock_piece {
            have(s, setup_id, None);
            take_out(s, piece);
        }
        return;
    }
    let picked = before.is_none_or(|b| b.stock != setup.stock);
    match &setup.stock_piece {
        // One that was deleted is made again.
        Some(p) if is_gone(s, p) => {}
        // One that can't be read now, or that a person changed without anybody following it yet.
        Some(p) if piece_now(s, p) != PieceNow::AsInLibrary => return,
        None if !picked => return,
        _ => {}
    }
    let Some(text) = stock_text(&setup) else { return };
    let at = frame_matrix(&Frame { origin: setup.wcs.origin, x_axis: setup.wcs.x_axis, z_axis: setup.wcs.z_axis });
    let name = called(&setup.name);
    if let Some(piece) = &setup.stock_piece {
        stand(s, piece.component, at);
        rename(s, piece.component, before.map(|b| called(&b.name)), &name);
        if import_of(s, piece.component).is_some_and(|(_, was)| *was == *text) {
            return;
        }
    }
    let made = or_as_it_was(s, |s| {
        let component = match setup.stock_piece.as_ref().and_then(|p| Some((p.component, import_of(s, p.component)?.0))) {
            Some((component, feature)) if bodies_in(s, feature) == 1 => {
                write(s, feature, &text);
                component
            }
            _ => in_the_design_itself(s, |s| bring_in(s, (&name, BODY), 1, &text, at)).ok()?,
        };
        let made = sha256_hex(text.as_bytes());
        Some(DesignPiece { component, made, names: vec![BODY.to_string()], moving: Vec::new(), opening: None, read: None })
    });
    if let Some(piece) = made {
        have(s, setup_id, Some(piece));
    }
}

/// Whether the component of `piece` was deleted, or what it was made of. One that is only away for
/// now (suppressed, failing, the history rolled back) is not.
fn is_gone(s: &Session, piece: &DesignPiece) -> bool {
    !s.doc.components.iter().any(|c| c.id == piece.component)
        || (!rolled_back(s) && import_of(s, piece.component).is_none() && piece_bodies(s, piece).is_empty())
}

/// A setup whose own stock was changed in Design ([`follow`]).
pub(super) struct Followed {
    /// The setup with that stock.
    pub next: Setup,
    /// As it was and as it is, with the box round each stock for it: what a setup that starts from
    /// what this one leaves is held against.
    pub was: Setup,
    pub now: Setup,
}

/// `setup` with its own stock as it stands in the design (`now`; `before`: the design before the
/// change that is followed, where that is known), or `None` where nothing is to change:
/// - changed there, it is the setup's stock, and what was typed is kept beside it;
/// - put back as it was, or deleted, the setup has its typed stock again, and a deleted one is said;
/// - one that is only away for now changes nothing: the setup then names a body that isn't there.
///
/// Its heights go along with the stock's top and bottom, and so does a zero picked on it, which is
/// said with how far. A cut that leaves the box round it as it was moves neither.
pub(super) fn follow(s: &Session, (now, before): (&ModelState, Option<&ModelState>), setup: &Setup) -> Option<Followed> {
    let piece = &piece_of(s, setup)?;
    if setup.stock_typed.is_none() && !setup.stock.is_typed() {
        return None;
    }
    let change = if is_gone(s, piece) {
        setup.stock_typed.as_ref().map(|_| StockChange::AsTyped)?
    } else {
        let bodies = piece_bodies(s, piece);
        let known = setup.stock_typed.is_some() && setup.stock.bodies() == bodies;
        let unchanged = |n: &String| before.is_some_and(|b| matches!((b.body(n), now.body(n)), (Some(a), Some(b)) if same_part(&a.body, &b.body)));
        let sized = s.doc.manufacture.setup(&setup.id).is_some_and(|x| x.typed_stock() != setup.typed_stock());
        if known && !sized && bodies.iter().all(unchanged) {
            return None;
        }
        match piece_now(s, piece) {
            PieceNow::Lost(_) => return None,
            PieceNow::AsInLibrary if setup.stock_typed.is_none() => return None,
            // A step that does nothing now is a person's all the same.
            PieceNow::AsInLibrary if !worked_on(s, piece.component) => StockChange::AsTyped,
            _ => {
                let (added, tenon) = against_typed(now, setup, &bodies);
                StockChange::InDesign { bodies, tenon, added }
            }
        }
    };
    let gone = matches!(change, StockChange::AsTyped) && is_gone(s, piece);
    changed(s, (now, before), setup, change, gone)
}

/// The component `setup` has its stock from: its own, or, where that was changed in Design, the one
/// of the same op's version for another machine, since both are cut from that one piece.
fn piece_of(s: &Session, setup: &Setup) -> Option<DesignPiece> {
    let shared = || {
        setup.stock_typed.as_ref()?;
        copies::versions(&s.doc.manufacture.setups, setup)
            .find(|x| x.stock.bodies() == setup.stock.bodies() && x.stock_piece.is_some())?
            .stock_piece
            .clone()
    };
    setup.stock_piece.clone().or_else(shared)
}

/// Gives the changed stock `piece` of setup `from`, which no longer has it, to another version of
/// its op that is cut from it too. Whether there was one.
pub(super) fn hand_over(s: &mut Session, from: &Setup, piece: &DesignPiece) -> bool {
    if from.stock_typed.is_none() {
        return false;
    }
    let its = |x: &&Setup| x.id != from.id && x.stock_piece.is_none() && x.stock_typed.is_some() && x.stock.bodies() == from.stock.bodies();
    let Some(id) = copies::versions(&s.doc.manufacture.setups, from).find(its).map(|x| x.id.clone()) else { return false };
    have(s, &id, Some(piece.clone()));
    true
}

/// [`follow`] once it is known what `change` it is; `gone`: the changed one was deleted.
fn changed(s: &Session, (now, before): (&ModelState, Option<&ModelState>), setup: &Setup, change: StockChange, gone: bool) -> Option<Followed> {
    const CMD: &str = "cam.setup.update";
    let mut next = setup.clone();
    let again = matches!(change, StockChange::InDesign { .. });
    next.change_stock(change);
    // One changed there before has the same bodies: its box says what is to go along.
    if next == *setup && !again {
        return None;
    }
    next.findings.retain(|f| !matches!(f, SetupFinding::ChangedStockGone));
    if gone {
        next.findings.push(SetupFinding::ChangedStockGone);
    }
    let boxed = |st: &ModelState, x: &Setup| Some(Setup { stock: box_round(st, x)?, ..x.clone() });
    // Changed for the first time the old one is as typed, in no need of the design.
    let was = boxed(before.unwrap_or(now), setup).unwrap_or_else(|| setup.clone());
    let left = super::manufacture_heights::follow_stock(now, before, &was, &mut next);
    next.note_not_followed(left, "the stock was changed in Design and is now over a height they were given".into());
    zero_goes_along(CMD, s, &was, &mut next);
    super::manufacture_on_machine::settle(s, &mut next, None);
    let is = boxed(now, &next).unwrap_or_else(|| next.clone());
    if next == *setup && was.stock == is.stock {
        return None;
    }
    Some(Followed { next, was, now: is })
}

/// Puts the stock of setup `i`, changed in Design, back to its typed size: the changed component is
/// taken out and the typed one made in its place. Whether there was one to put back.
pub(super) fn as_typed(s: &mut Session, i: usize) -> crate::Result<bool> {
    let Some(setup) = s.doc.manufacture.setups.get(i).filter(|x| x.stock_typed.is_some()).cloned() else { return Ok(false) };
    let now = s.world_state()?;
    let Some(done) = changed(s, (&now, None), &setup, StockChange::AsTyped, false) else { return Ok(false) };
    super::manufacture_stock_follow::put(s, &now, Vec::new(), vec![(i, done)]);
    have(s, &setup.id, None);
    let piece = setup.stock_piece.as_ref().filter(|p| !hand_over(s, &setup, p)).map(|p| p.component);
    if let Some(component) = piece {
        // One something else in the design needs stays there, and is still not the part.
        drop(s.execute("component.delete", &serde_json::json!({ "component": component })));
        super::manufacture_fixture_piece::unused(s, component);
    }
    settle(s, &setup.id, Some(&setup));
    Ok(true)
}

/// Moves `next`'s zero to where its picks put it on its stock now, when they put it where it is on
/// the stock before (`was`, by its box). One that can't be moved stays, and is said by its check.
fn zero_goes_along(cmd: &str, s: &Session, was: &Setup, next: &mut Setup) {
    let Some(picks) = next.zero_from.clone() else { return };
    let off = |x: &Setup| Some(to_wcs(&x.wcs, solve_picks(cmd, s, x, &picks).ok()?));
    // One changed before was the typed kind with that box's reach, which is what its names go by.
    let reach = |t: &TypedStock| if let Stock::Box { min, max, .. } = &was.stock { t.reaching((*min, *max)) } else { None };
    let named = was.stock_typed.as_ref().map(|t| Setup { stock: reach(t).unwrap_or_else(|| was.stock.clone()), stock_typed: None, ..was.clone() });
    let was = named.as_ref().unwrap_or(was);
    let near = |p: [f64; 3], by: f64| p.iter().all(|v| v.abs() <= by);
    if !off(was).is_some_and(|p| near(p, ZERO_AGREE_TOL)) {
        return;
    }
    let Some(by) = off(next).filter(|p| !near(*p, ZERO_MOVED_TOL)) else { return };
    let mut moved = next.clone();
    move_zero(&mut moved, by);
    if check_wcs(&mut moved.wcs).and_then(|()| moved.follow_moved_zero(&next.wcs)).is_err() {
        return;
    }
    moved.findings.retain(|f| !matches!(f, SetupFinding::ZeroWentWithStock { .. }));
    moved.findings.push(SetupFinding::ZeroWentWithStock { by });
    *next = moved;
}

/// The box round `setup`'s stock in its own axes, with the tenon that stands on it.
fn box_round(st: &ModelState, setup: &Setup) -> Option<Stock> {
    let bodies = setup.stock.bodies();
    if bodies.is_empty() {
        return setup.stock.is_typed().then(|| setup.stock.clone());
    }
    let mut all: Option<([f64; 3], [f64; 3])> = None;
    for name in &bodies {
        let (lo, hi) = body_box_in_wcs(&st.body(name)?.body, &setup.wcs).ok()?;
        all = Some(all.map_or((lo, hi), |(a, b)| (std::array::from_fn(|k| a[k].min(lo[k])), std::array::from_fn(|k| b[k].max(hi[k])))));
    }
    all.map(|(min, max)| Stock::Box { min, max, tenon: setup.stock.tenon().copied() })
}

/// What a person made of `setup`'s typed stock, now the `bodies` of `st`: whether it has metal the
/// typed one doesn't, and the typed one's tenon where that is as it was. What can't be cut counts
/// as metal added, and as a tenon that was changed.
fn against_typed(st: &ModelState, setup: &Setup, bodies: &[String]) -> (bool, Option<Tenon>) {
    let as_typed = Setup { stock: setup.typed_stock().clone(), stock_typed: None, ..setup.clone() };
    let typed = stock_metal(&as_typed, &[]);
    let to_wcs = design_to_wcs(&setup.wcs);
    let is: Option<Vec<Body>> = bodies.iter().map(|n| solidcraft_kernel::transform_matrix(&st.body(n)?.body, to_wcs).ok()).collect();
    let ([typed], Some(is)) = (typed.as_slice(), is) else { return (true, None) };
    let added = is.iter().any(|b| !inside(b, typed));
    let Stock::Box { min, max, tenon: Some(tenon) } = as_typed.stock else { return (added, None) };
    // The tenon stands in the middle of the box, so the box may only have lost its ends.
    let k = if tenon.along == StockAxis::X { 1 } else { 0 };
    let Some((body, also)) = bodies.split_first() else { return (added, None) };
    let changed = Stock::Body { body: body.clone(), also: also.to_vec(), tenon: None };
    let Some(Stock::Box { min: lo, max: hi, .. }) = box_round(st, &Setup { stock: changed, ..as_typed.clone() }) else { return (added, None) };
    let same = |a: f64, b: f64| (a - b).abs() <= SAME_PLACE;
    let stands = same(lo[k] + hi[k], min[k] + max[k]) && same(lo[2], min[2]) && same_below(typed, &is, min[2] + tenon.height);
    (added, stands.then_some(tenon))
}

/// How far (mm) apart two places may be and still be the same.
const SAME_PLACE: f64 = 1e-6;

/// The most metal (mm³) that is no change: what a kernel's cut of two equal faces can leave.
const NO_METAL: f64 = 1e-3;

/// Whether all of `a` is in `b`. Not where it can't be cut.
fn inside(a: &Body, b: &Body) -> bool {
    match solidcraft_kernel::boolean(a, b, BoolOp::Cut) {
        Ok(None) => true,
        Ok(Some(left)) => left.volume_at(0.0).is_some_and(|v| v <= NO_METAL),
        Err(_) => false,
    }
}

/// Whether `typed` and `is` are the same metal under the height `z`.
fn same_below(typed: &Body, is: &[Body], z: f64) -> bool {
    let bounds: Option<Vec<_>> = is.iter().chain([typed]).map(|b| b.exact_bounds().ok()).collect();
    let Some(all) = bounds.and_then(|b| b.into_iter().reduce(|a, b| a.union(&b))) else { return false };
    let past = Vec3::new(1.0, 1.0, 1.0);
    let (min, max) = (all.min - past, all.max + past);
    let Ok(under) = solidcraft_kernel::box_solid(min, Vec3::new(max.x, max.y, z)) else { return false };
    let part = |b: &Body| solidcraft_kernel::boolean(b, &under, BoolOp::Intersect).ok();
    let Some(Some(typed)) = part(typed) else { return false };
    let parts: Option<Vec<Option<Body>>> = is.iter().map(part).collect();
    let parts: Vec<Body> = parts.into_iter().flatten().flatten().collect();
    let [one] = parts.as_slice() else { return false };
    inside(one, &typed) && inside(&typed, one)
}

/// Takes the stock's component `piece` out of the design where nobody changed it and no setup has it.
pub(super) fn take_out(s: &mut Session, piece: &DesignPiece) {
    let used = s.doc.manufacture.setups.iter().filter_map(|x| x.stock_piece.as_ref()).any(|p| p.component == piece.component);
    if !used && piece_now(s, piece) == PieceNow::AsInLibrary && !worked_on(s, piece.component) {
        // One something else in the design needs stays there.
        drop(s.execute("component.delete", &serde_json::json!({ "component": piece.component })));
    }
    super::manufacture_fixture_piece::unused(s, piece.component);
}

/// The stock of `setup` as the text of a STEP file, in the setup's own axes.
fn stock_text(setup: &Setup) -> Option<String> {
    let metal: Vec<Body> = stock_metal(setup, &[]);
    let [body] = metal.as_slice() else { return None };
    text_of(BODY, &[(BODY.to_string(), body)])
}

fn have(s: &mut Session, setup_id: &str, piece: Option<DesignPiece>) {
    if let Some(setup) = super::manufacture::manufacture(s).setup_mut(setup_id) {
        setup.stock_piece = piece;
    }
}

/// A copied setup names the first one's component: it gets its own.
fn one_each(s: &mut Session, setup_id: &str) {
    let setups = &s.doc.manufacture.setups;
    let Some(mine) = setups.iter().find(|x| x.id == setup_id).and_then(|x| x.stock_piece.as_ref()) else { return };
    if setups.iter().any(|x| x.id != setup_id && x.stock_piece.as_ref().is_some_and(|p| p.component == mine.component)) {
        have(s, setup_id, None);
    }
}

/// Calls the component after its setup again, unless a person gave it a name of their own.
fn rename(s: &mut Session, component: u64, was: Option<String>, name: &str) {
    let its = |c: &solidcraft_doc::Component| c.id == component && c.name != name && was.as_ref().is_some_and(|w| *w == c.name);
    if s.doc.components.iter().any(its)
        && let Some(c) = s.doc_mut().components.iter_mut().find(|c| c.id == component)
    {
        c.name = name.to_string();
    }
}

#[cfg(test)]
#[path = "manufacture_stock_piece_tests.rs"]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests;
