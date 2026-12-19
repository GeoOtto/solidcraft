use super::*;

#[test]
fn the_stock_is_shown_once_ticked() {
    let ctx = egui::Context::default();
    assert!(!shown(&ctx), "off until ticked: it would cover the toolpaths");
    set_shown(&ctx, true);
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

#[test]
fn the_stock_follows_the_operation_it_is_told_not_the_pick() {
    // With no operation picked the window still names one (the last of the setup or program):
    // the stock is for that one, and says so while it waits.
    let ctx = egui::Context::default();
    set_shown(&ctx, true);
    assert_eq!(target(&ctx), None);
    ctx.data_mut(|d| d.insert_temp(target_id(), Some("op-9".to_string())));
    assert_eq!(target(&ctx).as_deref(), Some("op-9"));
    let shared = state(&ctx);
    if let Ok(mut st) = shared.lock() {
        st.settling = Some(((1, 1, "op-9".to_string()), 0.0));
    }
    assert_eq!(status(&ctx), Some(tr!("ui.cam.stock_working").to_string()));
    assert_eq!(crate::manufacture_toolpath_view::picked(&ctx), None);
}
