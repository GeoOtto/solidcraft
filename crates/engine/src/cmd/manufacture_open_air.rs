//! The metal a 2D toolpath may come down beside at rapid, as `cam-toolpath`'s
//! [`open_air`](solidcraft_cam_toolpath::open_air) asks for it: one box round the stock and the part
//! together in the toolpath's own frame, and the same box again in every other vise of the table that
//! runs the same program. `None` is not known, and every way down is fed as before.

use solidcraft_cam_toolpath::face::{WorkPlane, stock_extent};
use solidcraft_cam_toolpath::open_air::{BLOCK_ROOM, BODY_ROOM, Metal};
use solidcraft_doc::ModelState;
use solidcraft_doc::manufacture::model::{Setup, Stock, Strategy, holding_use};

use super::manufacture_fixture_keepout::{FixtureKeepout, box_of, then, wcs_to_work_plane};
use super::manufacture_fixture_solids::design_to_wcs;
use super::manufacture_fixture_steps::Corners;

/// Two vises whose boxes lie this near (mm) to one another's, moved over, are the same vise again.
const SAME_VISE: f64 = 0.254;

/// Whether `strategy` asks where it may come down beside the metal.
pub(super) fn asks(strategy: &Strategy) -> bool {
    matches!(
        strategy,
        Strategy::Face { .. } | Strategy::Contour2d { .. } | Strategy::Slot { .. } | Strategy::Pocket2d { .. } | Strategy::Adaptive2d { .. }
    )
}

/// How far (mm) off the metal of `setup` a way down is open. `before`: the setups its stock comes
/// from. A body picked as the stock, here or in any of them, may be drawn neater than it is; so may
/// stock carried from a setup that can't be found.
pub(super) fn room(setup: &Setup, before: &[&Setup]) -> f64 {
    let lost = matches!(setup.stock, Stock::FromSetup { .. }) && before.is_empty();
    let body = before.iter().copied().chain([setup]).any(|s| matches!(s.stock, Stock::Body { .. }));
    if lost || body { BODY_ROOM } else { BLOCK_ROOM }
}

/// The [`Metal`] of `setup` in the frame of `plane`. `stock`: its stock as a box, cylinder or tube
/// that all of it is in. `None` where the stock or a part body can't be measured, a fixture's place
/// is a guess, or another vise with a work offset of its own isn't the same vise moved over, as what
/// it holds isn't known then.
pub(super) fn metal(st: &ModelState, setup: &Setup, stock: &Stock, plane: Option<&WorkPlane>, fixtures: &FixtureKeepout, room: f64) -> Option<Metal> {
    if !fixtures.places_known() {
        return None;
    }
    let mut whole = stock_extent(stock, plane).ok()?;
    let parts = match plane {
        None => vec![super::manufacture::part_bounds_in("cam.operation.generate", st, &setup.wcs, &setup.part_bodies).ok()?],
        Some((o, x, z)) => {
            let to_frame = then(&design_to_wcs(&setup.wcs), &wcs_to_work_plane(*o, *x, *z)?);
            setup.part_bodies.iter().map(|n| box_of(&st.body(n)?.body, &to_frame).ok()).collect::<Option<Vec<_>>>()?
        }
    };
    for (low, high) in parts {
        for i in 0..3 {
            whole.0[i] = whole.0[i].min(low[i]);
            whole.1[i] = whole.1[i].max(high[i]);
        }
    }
    let also_at = other_vises(setup, fixtures)?;
    let moved = |by: &[f64; 3]| -> Corners { (std::array::from_fn(|i| whole.0[i] + by[i]), std::array::from_fn(|i| whole.1[i] + by[i])) };
    let boxes = std::iter::once(whole).chain(also_at.iter().map(moved)).collect();
    Some(Metal { boxes, room, also_at })
}

/// How far each other vise with a work offset stands from the one that holds the stock. `None` where
/// one of them isn't that vise moved over.
fn other_vises(setup: &Setup, fixtures: &FixtureKeepout) -> Option<Vec<[f64; 3]>> {
    let held = holding_use(&setup.workholding);
    let others = setup.workholding.iter().filter(|u| u.offset.is_some() && held.is_none_or(|h| h.use_id() != u.use_id()));
    others.map(|u| moved_over(&fixtures.boxes_of(held?.use_id()), &fixtures.boxes_of(u.use_id()))).collect()
}

/// How far `b`'s boxes stand from `a`'s, where they are `a`'s moved over and nothing else.
fn moved_over(a: &[Corners], b: &[Corners]) -> Option<[f64; 3]> {
    let by: [f64; 3] = std::array::from_fn(|i| b.first().zip(a.first()).map_or(f64::NAN, |(b, a)| b.0[i] - a.0[i]));
    let same = |a: &[f64; 3], b: &[f64; 3]| (0..3).all(|i| (a[i] + by[i] - b[i]).abs() <= SAME_VISE);
    (a.len() == b.len() && !a.is_empty() && a.iter().zip(b).all(|(a, b)| same(&a.0, &b.0) && same(&a.1, &b.1))).then_some(by)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn another_vise_counts_as_the_same_one_only_where_every_piece_is_moved_over_alike() {
        let vise = |x: f64, open: f64| -> Vec<Corners> {
            vec![([x, 0.0, 0.0], [x + 150.0, 40.0, 60.0]), ([x, 40.0 + open, 0.0], [x + 150.0, 80.0 + open, 60.0])]
        };
        assert_eq!(moved_over(&vise(0.0, 50.0), &vise(200.0, 50.0)), Some([200.0, 0.0, 0.0]));
        // Open wider, a piece short, or not read: what it holds isn't known.
        assert_eq!(moved_over(&vise(0.0, 50.0), &vise(200.0, 51.0)), None);
        assert_eq!(moved_over(&vise(0.0, 50.0), &vise(200.0, 50.0)[..1]), None);
        assert_eq!(moved_over(&[], &[]), None);
    }
}
