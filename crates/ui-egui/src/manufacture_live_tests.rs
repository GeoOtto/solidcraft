use super::*;

#[test]
fn saved_operations_are_made_again_once_per_edit_after_the_pause() {
    let ctx = egui::Context::default();
    let mut saved = Saved::default();
    // First seen: wait the pause.
    assert!(!saved_due(&ctx, &mut saved, 7, 0.0));
    assert!(!saved_due(&ctx, &mut saved, 7, PAUSE_S / 2.0));
    assert!(saved_due(&ctx, &mut saved, 7, PAUSE_S + 0.01));
    // Once for that revision only.
    assert!(!saved_due(&ctx, &mut saved, 7, 10.0));
    assert!(!saved.changed_since_tried(7));
    // An edit: work for the older revision is stopped, and made again after a new pause.
    assert!(saved.changed_since_tried(8));
    assert!(!saved_due(&ctx, &mut saved, 8, 10.0));
    assert!(!saved_due(&ctx, &mut saved, 9, 10.1), "typing on restarts the pause");
    assert!(saved_due(&ctx, &mut saved, 9, 10.1 + PAUSE_S + 0.01));
}
