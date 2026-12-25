//! Whether two bodies are the same part, for what is kept of a toolpath, its check and its stock.
//!
//! A design saved by another version is built again beside the window, and taking that in, like
//! placing a component again, gives a new body with the same geometry. Going by the shared record
//! alone ([`Body::same_shape`]) threw away every toolpath then, and those being made as they were
//! done (George, 2026-12-25). So two records are compared, once for a pair of bodies.

use std::sync::{Mutex, PoisonError};

use solidcraft_kernel::{Body, WeakBodyIdentity};

/// Two bodies compared, and whether they hold the same geometry.
struct Compared {
    a: WeakBodyIdentity,
    b: WeakBodyIdentity,
    same: bool,
}

/// How many pairs are remembered; the oldest go first.
const MAX_COMPARED: usize = 256;

static COMPARED: Mutex<Vec<Compared>> = Mutex::new(Vec::new());

/// Whether `a` and `b` have the same geometry, face for face, whatever their color. Asked on every
/// repaint while the bodies are others than those kept: their records are read the first time only.
pub(super) fn same_part(a: &Body, b: &Body) -> bool {
    if a.same_shape(b) {
        return true;
    }
    // A mesh body's record says nothing of its triangles.
    if a.is_mesh() || b.is_mesh() {
        return false;
    }
    let compared = || COMPARED.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(c) = compared().iter().find(|c| c.a.matches(a) && c.b.matches(b)) {
        return c.same;
    }
    let same = a.same_content(b);
    let mut compared = compared();
    compared.retain(|c| c.a.is_alive() && c.b.is_alive());
    if compared.len() >= MAX_COMPARED {
        compared.remove(0);
    }
    compared.push(Compared { a: a.weak_identity(), b: b.weak_identity(), same });
    same
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use solidcraft_kernel::FaceSurface;

    use super::super::manufacture_toolpath::tests::{add_op, face_named, passes, plate, run};
    use super::super::manufacture_toolpath::{begin_generate, shown_toolpaths};
    use super::*;
    use crate::Session;

    /// The design built again beside the window: the same part, in other bodies.
    fn build_again(s: &mut Session) -> (Body, Body) {
        let part = |s: &Session| s.world_state().unwrap().bodies[0].body.clone();
        let before = part(s);
        s.model = Session::opened((*s.doc).clone(), None).model;
        (before, part(s))
    }

    /// George, 2026-12-25: the toolpaths of a design saved by an earlier Preview were gone once it
    /// was built again beside the window, those made already and the one being made.
    #[test]
    fn a_part_built_again_the_same_keeps_its_toolpaths_and_another_part_does_not() {
        let (mut s, setup) = plate();
        let face = |s: &mut Session| add_op(s, &setup, json!({"kind": "three_axis", "strategy": "face", "passes": passes(21.0, 20.0)}));
        let (made, being_made) = (face(&mut s), face(&mut s));
        run(&mut s, "cam.operation.generate", json!({"operation": made}));
        let job = begin_generate(&s, &json!({"operation": being_made})).unwrap();
        let (before, after) = build_again(&mut s);
        assert!(!before.same_shape(&after) && same_part(&before, &after) && same_part(&before, &after), "other bodies, the same part");
        job.run(&std::sync::atomic::AtomicBool::new(false), &|_, _| {}).answer.unwrap();
        let shown = |s: &Session| shown_toolpaths(s).into_iter().map(|t| t.operation).collect::<Vec<_>>();
        assert_eq!(shown(&s), [made, being_made], "both are kept");

        run(&mut s, "solid.cylinder", json!({"diameter": 8, "height": 40, "base": [0, 0, 0], "operation": "cut", "targets": ["Part"]}));
        let cut = s.world_state().unwrap().bodies[0].body.clone();
        assert!(!same_part(&after, &cut) && !same_part(&after, &cut));
        assert!(shown(&s).is_empty(), "a part that changed keeps none");
    }

    /// The same metal made another way can have a picked face's name on another face: that pick's
    /// toolpath is out of date, for making it again would cut there.
    #[test]
    fn a_picked_hole_whose_name_is_on_an_equal_one_leaves_its_toolpath_out_of_date() {
        // A hole's faces are named after the feature that made it, and features are numbered in
        // order: one more made first, and deleted, moves each name on by a hole.
        let two_holes = |one_deleted_first: bool| {
            let (mut s, setup) = plate();
            let hole = |s: &mut Session, x: f64| {
                let cut = json!({"radius": 3, "height": 10, "base": [x, 34, 20], "axis": [0, 0, -1], "operation": "cut", "targets": ["Part"]});
                run(s, "solid.cylinder", cut)["feature"].clone()
            };
            if one_deleted_first {
                let extra = hole(&mut s, 5.0);
                run(&mut s, "timeline.delete", json!({"feature": extra}));
            }
            hole(&mut s, 40.0);
            hole(&mut s, 52.0);
            (s, setup)
        };
        let (mut s, setup) = two_holes(false);
        let (other, _) = two_holes(true);
        let at = |s: &Session, x: f64| {
            face_named(s, |f| matches!(f, FaceSurface::Cylinder { radius, origin, .. } if (radius - 3.0).abs() < 1e-9 && (origin.x - x).abs() < 1e-9))
        };
        let picked = at(&s, 52.0);
        assert_eq!(picked, at(&other, 40.0), "the name is on the other hole");
        let drill = json!({"kind": "three_axis", "strategy": "drill", "holes": [picked], "cycle": {"cycle": "peck", "peck": 2.0}});
        add_op(&mut s, &setup, drill);
        let no_pick = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "face", "passes": passes(21.0, 20.0)}));
        run(&mut s, "cam.operation.generate", json!({"setup": setup}));
        assert_eq!(shown_toolpaths(&s).len(), 2);
        let before = s.world_state().unwrap().bodies[0].body.clone();
        s.model = other.model;
        assert!(same_part(&before, &s.world_state().unwrap().bodies[0].body), "the same metal");
        let shown: Vec<_> = shown_toolpaths(&s).into_iter().map(|t| t.operation).collect();
        assert_eq!(shown, [no_pick]);
    }
}
