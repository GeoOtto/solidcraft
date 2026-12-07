use super::*;

#[test]
fn the_stock_is_shown_until_unticked() {
    let ctx = egui::Context::default();
    assert!(shown(&ctx));
    set_shown(&ctx, false);
    assert!(!shown(&ctx));
    assert_eq!(status(&ctx), None);
    set_shown(&ctx, true);
    assert!(shown(&ctx));
    // Nothing picked: nothing to draw and nothing to say.
    assert!(current(&ctx).is_none());
    assert_eq!(status(&ctx), None);
}
