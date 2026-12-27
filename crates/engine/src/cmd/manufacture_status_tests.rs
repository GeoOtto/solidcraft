//! The statuses against the walks they took the place of, and what they add.

use solidcraft_derive::json;

use super::super::tests::{add_op, end_mill, floor_face, front_bottom_edge, passes, plate, run};
use super::*;

// The five walks of the store as they were before (cam 48afde31db), to hold the one walk against.

fn old_setup_toolpaths_key(s: &Session, setup: &str) -> Option<u64> {
    let su = s.doc.manufacture.setup(setup)?;
    let st = s.world_state().ok();
    let files = Files::now(s);
    let mut kept = store();
    let mut h = DefaultHasher::new();
    setup.hash(&mut h);
    for op in su.operations.iter().filter(|o| !o.suppressed) {
        let made = kept
            .iter_mut()
            .filter(|e| e.session == s.uid && e.operation == op.id)
            .find_map(|e| current(s, st.as_deref(), e, &files).then_some(e.made))?;
        op.id.hash(&mut h);
        made.hash(&mut h);
    }
    Some(h.finish())
}

fn old_shown_toolpaths(s: &Session) -> Vec<ShownToolpath> {
    if !has_toolpaths(s) {
        return Vec::new();
    }
    let st = s.world_state().ok();
    let files = Files::held(s);
    let mut kept = store();
    let mut out: Vec<(usize, ShownToolpath)> = Vec::new();
    let order: Vec<String> =
        s.doc.manufacture.setups.iter().flat_map(|su| su.operations.iter().filter(|o| !o.suppressed).map(|o| o.id.clone())).collect();
    for e in kept.iter_mut().filter(|e| e.session == s.uid) {
        let Some(at) = order.iter().position(|id| *id == e.operation) else { continue };
        if out.iter().any(|(i, _)| *i == at) || !current(s, st.as_deref(), e, &files) {
            continue;
        }
        out.push((at, shown_of(s, e)));
    }
    out.sort_by_key(|(i, _)| *i);
    out.into_iter().map(|(_, t)| t).collect()
}

fn old_out_of_date_operations(s: &Session) -> Vec<String> {
    let st = s.world_state().ok();
    let files = Files::held(s);
    let mut kept = store();
    let mut out = Vec::new();
    for op in s.doc.manufacture.setups.iter().flat_map(|su| su.operations.iter().filter(|o| !o.suppressed)) {
        let mut made_once = false;
        let mut now = false;
        for e in kept.iter_mut().filter(|e| e.session == s.uid && e.operation == op.id) {
            made_once = true;
            if current(s, st.as_deref(), e, &files) {
                now = true;
                break;
            }
        }
        if made_once && !now {
            out.push(op.id.clone());
        }
    }
    out
}

fn old_out_of_date_toolpaths(s: &Session) -> Vec<ShownToolpath> {
    if !has_toolpaths(s) {
        return Vec::new();
    }
    let st = s.world_state().ok();
    let files = Files::held(s);
    let mut kept = store();
    let mut out = Vec::new();
    for op in s.doc.manufacture.setups.iter().flat_map(|su| su.operations.iter().filter(|o| !o.suppressed)) {
        let mut last: Option<(usize, u64)> = None;
        let mut now = false;
        for i in 0..kept.len() {
            let Some(e) = kept.get_mut(i) else { continue };
            if e.session != s.uid || e.operation != op.id {
                continue;
            }
            if current(s, st.as_deref(), e, &files) {
                now = true;
                break;
            }
            if !e.draft && last.is_none_or(|(_, made)| made < e.made) {
                last = Some((i, e.made));
            }
        }
        if now {
            continue;
        }
        if let Some(e) = last.and_then(|(l, _)| kept.get(l)) {
            out.push(shown_of(s, e));
        }
    }
    out
}

fn old_operations_without_toolpath(s: &Session) -> Vec<String> {
    let st = s.world_state().ok();
    let files = Files::held(s);
    let mut kept = store();
    let mut out = Vec::new();
    for op in s.doc.manufacture.setups.iter().flat_map(|su| su.operations.iter().filter(|o| !o.suppressed)) {
        let now = kept.iter_mut().filter(|e| e.session == s.uid && e.operation == op.id).any(|e| current(s, st.as_deref(), e, &files));
        if !now {
            out.push(op.id.clone());
        }
    }
    out
}

/// What the view tells two drawn toolpaths apart by.
fn drawn(t: &[ShownToolpath]) -> Vec<(String, String, usize, CutTime)> {
    t.iter().map(|t| (t.operation.clone(), t.setup.clone(), Arc::as_ptr(&t.paths) as usize, t.cut_time)).collect()
}

/// Every answer read from the statuses is the one the old walks give. The statuses are asked first
/// and last, so one kept too long would show.
fn agrees(s: &Session, after: &str) {
    for _ in 0..2 {
        assert_eq!(drawn(&shown_toolpaths(s)), drawn(&old_shown_toolpaths(s)), "drawn, after {after}");
        assert_eq!(drawn(&out_of_date_toolpaths(s)), drawn(&old_out_of_date_toolpaths(s)), "faded, after {after}");
        assert_eq!(operations_without_toolpath(s), old_operations_without_toolpath(s), "to make, after {after}");
        let old: Vec<String> = old_out_of_date_operations(s);
        let now = statuses(s);
        let stale: Vec<String> = now.iter().filter(|o| matches!(o.has, Has::OutOfDate { .. })).map(|o| o.operation.clone()).collect();
        assert_eq!(stale, old, "out of date, after {after}");
        for su in &s.doc.manufacture.setups {
            // Equal, or none for both: the number itself is only ever compared.
            assert_eq!(setup_toolpaths_key(s, &su.id), old_setup_toolpaths_key(s, &su.id), "the setup's key, after {after}");
        }
        let all: Vec<String> = s.doc.manufacture.setups.iter().flat_map(|su| su.operations.iter().map(|o| o.id.clone())).collect();
        assert_eq!(now.iter().map(|o| o.operation.clone()).collect::<Vec<_>>(), all, "one each, in order, after {after}");
    }
}

#[test]
fn one_walk_gives_what_the_five_did_after_every_edit() {
    let (mut s, setup) = plate();
    agrees(&s, "no toolpath");
    let floor = floor_face(&s);
    let face = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "face", "passes": passes(21.0, 20.0)}));
    let pocket = |bottom: f64| json!({"kind": "three_axis", "strategy": "pocket2d", "faces": [floor], "passes": passes(20.0, bottom)});
    let deep = add_op(&mut s, &setup, pocket(15.0));
    let bad = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "pocket2d", "faces": ["Part::nope"], "passes": passes(20.0, 15.0)}));
    agrees(&s, "three made");
    let edits: Vec<(&str, &str, Value)> = vec![
        ("one generated", "cam.operation.generate", json!({"operation": deep})),
        ("the setup generated", "cam.operation.generate", json!({"setup": setup})),
        ("a depth changed", "cam.operation.update", json!({"operation": deep, "kind": pocket(16.0)})),
        ("that one generated", "cam.operation.generate", json!({"operation": deep})),
        ("the depth back", "cam.operation.update", json!({"operation": deep, "kind": pocket(15.0)})),
        ("a name changed", "cam.operation.update", json!({"operation": face, "name": "Top"})),
        ("one suppressed", "cam.operation.update", json!({"operation": face, "suppressed": true})),
        ("and back", "cam.operation.update", json!({"operation": face, "suppressed": false})),
        ("a body added", "solid.box", json!({"length": 5, "width": 5, "height": 5, "corner": [200, 0, 0], "operation": "new", "body_name": "Other"})),
        ("the part cut", "solid.box", json!({"length": 5, "width": 5, "height": 5, "corner": [55, 0, 15], "operation": "cut", "targets": ["Part"]})),
        ("the setup generated again", "cam.operation.generate", json!({"setup": setup})),
        ("the stock changed", "cam.setup.update", json!({"setup": setup, "stock_around": {"side": 4.0, "top": 1.0, "bottom": 0.0}})),
        ("the part's cut undone, and the stock", "edit.undo", json!({})),
        ("undone again", "edit.undo", json!({})),
        ("one deleted", "cam.operation.delete", json!({"operation": bad})),
    ];
    for (after, command, params) in edits {
        run(&mut s, command, params);
        agrees(&s, after);
    }
}

#[test]
fn each_toolpath_says_what_the_design_has_for_it() {
    let (mut s, setup) = plate();
    let floor = floor_face(&s);
    let pocket = |bottom: f64| json!({"kind": "three_axis", "strategy": "pocket2d", "faces": [floor], "passes": passes(20.0, bottom)});
    let cut = add_op(&mut s, &setup, pocket(15.0));
    let bad = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "pocket2d", "faces": ["Part::nope"], "passes": passes(20.0, 15.0)}));
    let stop = json!({"kind": "three_axis", "strategy": "manual_nc", "action": "stop"});
    let entry = run(&mut s, "cam.operation.create", json!({"setup": setup, "kind": stop}))["operation"].as_str().unwrap().to_string();
    let has = |s: &Session, op: &str| statuses(s).of(op).cloned();
    assert_eq!((has(&s, &cut), has(&s, &entry)), (Some(Has::None), Some(Has::Entry { made: None })));
    assert_eq!(has(&s, "nope"), None);
    run(&mut s, "cam.operation.generate", json!({"setup": setup}));
    let Some(Has::Current { made }) = has(&s, &cut) else { panic!("{:?}", has(&s, &cut)) };
    // One that cuts nothing never reads as made, and says why; a Manual NC entry doesn't hold the
    // setup up.
    assert!(matches!(has(&s, &bad), Some(Has::Nothing { why, .. }) if matches!(&*why, FindingKind::NotMade { .. })));
    assert!(matches!(has(&s, &entry), Some(Has::Entry { made: Some(_) })));
    assert!(statuses(&s).iter().all(|o| !o.has.due()), "nothing left to make");
    run(&mut s, "cam.operation.update", json!({"operation": cut, "kind": pocket(16.0)}));
    assert_eq!(has(&s, &cut), Some(Has::OutOfDate { last: Some(made) }));
    run(&mut s, "cam.operation.update", json!({"operation": cut, "suppressed": true}));
    assert_eq!(has(&s, &cut), Some(Has::Off));
}

/// Asked in every frame: with nothing changed it is the same answer, no key worked out again.
#[test]
fn asking_again_with_nothing_changed_walks_nothing() {
    let (mut s, setup) = plate();
    let floor = floor_face(&s);
    for bottom in [15.0, 16.0, 17.0] {
        add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "pocket2d", "faces": [floor], "passes": passes(20.0, bottom)}));
    }
    run(&mut s, "cam.operation.generate", json!({"setup": setup}));
    let first = statuses(&s);
    let keys = KEYS_WORKED_OUT.with(std::cell::Cell::get);
    // Another test's toolpath joining the store has it walked again, by the same keys.
    assert!((0..200).any(|_| Arc::ptr_eq(&statuses(&s), &statuses(&s))), "walked each time");
    assert_eq!(KEYS_WORKED_OUT.with(std::cell::Cell::get), keys);
    assert_eq!(drawn(statuses(&s).current()), drawn(first.current()));
}

/// Too many to keep: an older one of an operation that has a newer goes before any operation's
/// only one. One let go of says so, is no reason to make it again by itself, and is out of date
/// once what it was made from changes.
#[test]
fn a_toolpath_let_go_of_to_make_room_is_not_made_again_by_itself() {
    let (mut s, setup) = plate();
    let floor = floor_face(&s);
    let pocket = |bottom: f64| json!({"kind": "three_axis", "strategy": "pocket2d", "faces": [floor], "passes": passes(20.0, bottom)});
    let a = add_op(&mut s, &setup, pocket(15.0));
    let b = add_op(&mut s, &setup, pocket(16.0));
    run(&mut s, "cam.operation.generate", json!({"setup": setup}));
    run(&mut s, "cam.operation.update", json!({"operation": b, "kind": pocket(17.0)}));
    run(&mut s, "cam.operation.generate", json!({"operation": b}));
    // This design's three, taken out of the store the other tests share, and room made for a fourth.
    let room = |s: &Session, most: usize| {
        let mut all = store();
        let (mut mine, rest): (Vec<Entry>, Vec<Entry>) = all.drain(..).partition(|e| e.session == s.uid);
        make_room(&mut mine, s.uid, "another", false, most);
        *all = rest;
        let left = mine.iter().map(|e| e.operation.clone()).collect::<Vec<_>>();
        all.extend(mine);
        STORE_CHANGES.fetch_add(1, Ordering::Release);
        left
    };
    assert_eq!(room(&s, 3), [a.clone(), b.clone()], "the older of the second one's two went");
    assert!(operations_without_toolpath(&s).is_empty() && shown_toolpaths(&s).len() == 2);
    assert_eq!(room(&s, 2), std::slice::from_ref(&b));
    assert_eq!(statuses(&s).of(&a), Some(&Has::LetGo));
    assert!(operations_without_toolpath(&s).is_empty(), "nothing to make by itself");
    assert_eq!(shown_toolpaths(&s).len(), 1);
    // What it was made from changed: due like any other, and made it is as before. The second one
    // goes straight down into the same pocket, so what the first leaves there makes it due too.
    run(&mut s, "cam.operation.update", json!({"operation": a, "kind": pocket(14.0)}));
    assert_eq!(statuses(&s).of(&a), Some(&Has::OutOfDate { last: None }));
    assert_eq!(operations_without_toolpath(&s), [a.clone(), b]);
    run(&mut s, "cam.operation.generate", json!({"operation": a}));
    assert!(matches!(statuses(&s).of(&a), Some(Has::Current { .. })));
}

/// Values tried in an open form make room for each other, not for the saved toolpath they are held
/// against: Cancel still finds it.
#[test]
fn a_forms_toolpaths_make_room_for_each_other_before_the_saved_one_goes() {
    let (mut s, setup) = plate();
    let floor = floor_face(&s);
    let op = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "pocket2d", "faces": [floor], "passes": passes(20.0, 15.0)}));
    run(&mut s, "cam.operation.generate", json!({"operation": op}));
    let saved = s.doc.manufacture.find_operation(&op).map(|(si, oi)| s.doc.manufacture.setups[si].operations[oi].clone()).unwrap();
    for feed in [1100.0, 1150.0] {
        let draft = Operation { cutting_feed: feed, ..saved.clone() };
        assert!(begin_generate_draft(&s, &setup, &draft).unwrap().run(&AtomicBool::new(false), &|_, _| {}).answer.is_ok());
    }
    let mut all = store();
    let (mut mine, rest): (Vec<Entry>, Vec<Entry>) = all.drain(..).partition(|e| e.session == s.uid);
    *all = rest;
    drop(all);
    let drafts = |mine: &[Entry]| mine.iter().map(|e| e.draft).collect::<Vec<_>>();
    assert_eq!(drafts(&mine), [false, true, true]);
    make_room(&mut mine, s.uid, "another", false, 3);
    assert_eq!(drafts(&mine), [false, true], "the first one tried went");
    make_room(&mut mine, s.uid, &op, true, 2);
    assert_eq!(drafts(&mine), [false], "a third one tried takes the second's place");
}

/// What a Stop, or a reason a toolpath couldn't be made, is held against: another only for what an
/// edit touches, and for every toolpath once a body is another shape.
#[test]
fn what_a_toolpath_is_made_from_changes_with_its_own_values_and_the_model() {
    let (mut s, setup) = plate();
    let floor = floor_face(&s);
    let pocket = |bottom: f64| json!({"kind": "three_axis", "strategy": "pocket2d", "faces": [floor], "passes": passes(20.0, bottom)});
    let a = add_op(&mut s, &setup, pocket(15.0));
    let b = add_op(&mut s, &setup, pocket(16.0));
    let of = |s: &Session, op: &str| made_from(s).iter().find(|(o, _)| o == op).map(|(_, m)| m.clone());
    let (was_a, was_b) = (of(&s, &a), of(&s, &b));
    assert!(was_a.is_some() && was_b.is_some() && was_a != was_b);
    // Making them, or an edit undone, changes nothing.
    run(&mut s, "cam.operation.generate", json!({"setup": setup}));
    run(&mut s, "cam.operation.update", json!({"operation": b, "kind": pocket(17.0)}));
    assert!(of(&s, &a) == was_a && of(&s, &b) != was_b);
    run(&mut s, "cam.operation.update", json!({"operation": b, "kind": pocket(16.0)}));
    assert_eq!(of(&s, &b), was_b);
    // One that cuts what the ones before it left is another once they change, and its own values
    // are what they were: a Stop on it holds.
    let kind = |load: f64| json!({"kind": "three_axis", "strategy": "adaptive3d", "faces": [], "passes": passes(20.0, 15.0), "optimal_load": load, "rest": true});
    let rest = add_op(&mut s, &setup, kind(3.0));
    let was = of(&s, &rest).unwrap();
    run(&mut s, "cam.operation.update", json!({"operation": b, "kind": pocket(17.0)}));
    let now = of(&s, &rest).unwrap();
    assert!(now != was && now.same_values(&was));
    run(&mut s, "cam.operation.update", json!({"operation": b, "kind": pocket(16.0)}));
    run(&mut s, "cam.operation.update", json!({"operation": rest, "kind": kind(4.0)}));
    assert!(!of(&s, &rest).unwrap().same_values(&was));
    run(&mut s, "cam.operation.delete", json!({"operation": rest}));
    // A body more in the design.
    run(&mut s, "solid.box", json!({"length": 5, "width": 5, "height": 5}));
    let with = of(&s, &a);
    assert!(with.is_some() && with != was_a);
    run(&mut s, "cam.operation.update", json!({"operation": b, "suppressed": true}));
    assert!(of(&s, &b).is_some_and(|m| m.off()) && of(&s, &a) == with);
    assert!(Arc::ptr_eq(&made_from(&s), &made_from(&s)), "worked out once");
}

/// A toolpath that goes further than its machine travels says so once it is made, wherever the part
/// sits: tool and all, so a bar just short of the travel says it too. It follows a change of
/// machine with no new toolpath, and holds nothing.
#[test]
fn a_toolpath_longer_than_its_machine_travels_says_so() {
    const IN: f64 = 25.4;
    // A plate `long` x `wide` in contoured round its outside, and what it says on each machine:
    // the axis, how far it goes and the travel, in inches.
    let said = |long: f64, wide: f64, machines: &[&str]| -> Vec<Vec<(char, f64, f64)>> {
        let mut s = Session::default();
        let size = json!({"length": long * IN, "width": wide * IN, "height": 20, "corner": [0, 0, 0], "operation": "new", "body_name": "Part"});
        run(&mut s, "solid.box", size);
        run(&mut s, "cam.tools.add", json!({"tools": [end_mill("T1")]}));
        let setup =
            run(&mut s, "cam.setup.create", json!({"part_bodies": ["Part"], "stock_around": {"side": 2.0}}))["setup"].as_str().unwrap().to_string();
        let edge = front_bottom_edge(&s);
        add_op(
            &mut s,
            &setup,
            json!({"kind": "three_axis", "strategy": "contour2d", "edges": [edge], "passes": passes(20.0, 0.0), "side": "outside"}),
        );
        let mut on = |machine: &str| {
            if !machine.is_empty() {
                run(&mut s, "cam.machine.add", json!({"machine": machine}));
                run(&mut s, "cam.setup.update", json!({"setup": setup, "machine": machine}));
            }
            run(&mut s, "cam.operation.generate", json!({"setup": setup}));
            let shown = shown_toolpaths(&s);
            assert_eq!(shown.len(), 1);
            let long = shown[0].findings.iter().filter(|f| solidcraft_doc::manufacture::model::says_too_long(&f.kind));
            long.map(|f| {
                assert!(!f.kind.holds_post());
                let FindingKind::Note { text, lengths } = &f.kind else { panic!("{:?}", f.kind) };
                let axis = if text.contains("along X") { 'X' } else { 'Y' };
                (axis, lengths[0] / IN, lengths[1] / IN)
            })
            .collect()
        };
        machines.iter().map(|m| on(m)).collect()
    };
    let all = ["", "haas-vf-2ss", "haas-vm-3-2017"];
    let long = said(34.0, 10.0, &all);
    assert!(long[0].is_empty() && long[2].is_empty(), "no machine, and one with room: {long:?}");
    assert!(matches!(long[1][..], [('X', goes, travel)] if goes > 34.0 && goes < 36.0 && (travel - 30.0).abs() < 1e-9), "{long:?}");
    let turned = said(10.0, 34.0, &all);
    assert!(turned[0].is_empty(), "{turned:?}");
    assert!(matches!(turned[2][..], [('Y', _, travel)] if (travel - 26.0).abs() < 1e-9), "{turned:?}");
    // Shorter than the travel, but not with the tool past both ends.
    let just = said(29.9, 10.0, &all);
    assert!(matches!(just[1][..], [('X', goes, _)] if goes > 30.0 && goes < 32.0), "{just:?}");
    assert!(said(27.0, 10.0, &all).iter().all(Vec::is_empty));
}
