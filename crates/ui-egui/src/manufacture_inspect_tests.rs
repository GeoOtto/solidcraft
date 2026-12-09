//! The Min Radius card and the Accessibility button, run through the app as the ribbon runs them.

use serde_json::json;

use super::*;

/// A 40 x 30 x 20 plate with a pocket whose four corners are R5, and no setup.
fn pocket(h: &mut crate::scenario::Harness) {
    h.app.run("solid.box", json!({"length": 40, "width": 30, "height": 20, "body_name": "Plate"})).unwrap();
    h.app.run("solid.box", json!({"length": 20, "width": 14, "height": 100, "corner": [10, 8, 5], "operation": "cut"})).unwrap();
    let edges = json!([[10, 8, 12], [30, 8, 12], [30, 22, 12], [10, 22, 12]]);
    h.app.run("solid.fillet", json!({"edges": edges, "radius": 5})).unwrap();
}

/// Wait for the card's read beside the window to answer.
fn settle() {
    CARD.with(|c| {
        if let Some(k) = c.borrow_mut().as_mut() {
            poll(k, true);
        }
    });
}

#[test]
fn min_radius_opens_a_card_with_the_number_and_lights_faces_only_when_asked() {
    let mut h = crate::scenario::Harness::new();
    h.app.home.open = false;
    pocket(&mut h);
    let before = h.app.session.selection.clone();
    start(&mut h.app, MIN_RADIUS);
    assert!(open(&h.app) && pressed(&h.app, MIN_RADIUS));
    h.frames(1);
    settle();
    let minimum = CARD.with(|c| c.borrow().as_ref().and_then(|k| k.reply.as_ref().ok()).map(|r| r["minimum"]["radius_mm"].clone()));
    assert!(minimum.and_then(|v| v.as_f64()).is_some_and(|r| (r - 5.0).abs() < 1e-6));
    // Nothing lit until a row is shown; the selection is never touched.
    assert!(highlighted(&h.app).is_empty() && !lights(&h.app));
    let unlit = crate::viewport::highlight_key(&h.app);
    CARD.with(|c| {
        if let Some(k) = c.borrow_mut().as_mut() {
            k.lit = Some(Row::Size(0));
        }
    });
    let lit = highlighted(&h.app);
    assert_eq!(lit.len(), 4, "{lit:?}");
    assert!(lit.iter().all(|s| matches!(s, Sel::Face { body, .. } if body == "Plate")));
    assert!(h.app.highlighted().len() >= 4, "the app lights them too");
    assert!(lights(&h.app));
    assert_ne!(crate::viewport::highlight_key(&h.app), unlit, "the view draws them lit");
    assert_eq!(h.app.session.selection, before);
    // The button again closes it.
    start(&mut h.app, MIN_RADIUS);
    assert!(!open(&h.app) && highlighted(&h.app).is_empty());
}

#[test]
fn accessibility_turns_the_analysis_on_and_off() {
    let mut h = crate::scenario::Harness::new();
    h.app.home.open = false;
    pocket(&mut h);
    start(&mut h.app, ACCESSIBILITY);
    assert_eq!(h.app.session.active_analysis(), Some("inspect.accessibility"));
    assert!(pressed(&h.app, ACCESSIBILITY) && crate::toolbar::shows_pressed(&h.app, ACCESSIBILITY));
    h.frames(2);
    start(&mut h.app, ACCESSIBILITY);
    assert_eq!(h.app.session.active_analysis(), None);
}
