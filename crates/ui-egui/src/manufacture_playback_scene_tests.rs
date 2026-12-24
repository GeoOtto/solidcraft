use super::*;
use solidcraft_viewport_gpu::view::TRI_SIZE;

fn tool(tip: Vec3) -> Tool {
    let outline = ToolOutline { flutes: vec![[0.0, 0.0], [0.0, 3.0], [20.0, 3.0]], shank: vec![[20.0, 4.0], [40.0, 4.0]], holder: Vec::new() };
    Tool { tip, axis: Vec3::new(0.0, 0.0, 1.0), outline }
}

fn shown(tip: Vec3, stock: &Arc<ShownStock>) -> Shown {
    Shown { tool: Some(tool(tip)), machine: None, stock: Some(stock.clone()) }
}

#[test]
fn a_frame_of_the_playback_makes_only_what_changed() {
    let stock = Arc::new(ShownStock::default());
    let mut scenes = PlayScenes::default();
    let mut layer = |x: f64, stock: &Arc<ShownStock>| {
        let l = scenes.layer(shown(Vec3::new(x, 0.0, 0.0), stock), Color32::YELLOW, 1.0);
        let made = |slot: &SceneSlot| slot.lock().unwrap().take().is_some();
        ((l.tool_key, made(&l.tool_slot)), (l.stock_key, made(&l.stock_slot)))
    };
    let first = layer(0.0, &stock);
    assert!(first.0.1 && first.1.1 && first.0.0 != 0 && first.1.0 != 0, "{first:?}");
    let still = layer(0.0, &stock);
    assert_eq!(still, ((first.0.0, false), (first.1.0, false)), "a paused playback uploads nothing");
    let moved = layer(1.0, &stock);
    assert!(moved.0.1 && moved.0.0 != first.0.0, "the tool moved: {moved:?}");
    assert_eq!(moved.1, (first.1.0, false), "the stock did not");
    let cut = layer(1.0, &Arc::new(ShownStock::default()));
    assert_eq!(cut.0, (moved.0.0, false));
    assert!(cut.1.1 && cut.1.0 != first.1.0, "a new stock, wherever it sits: {cut:?}");
}

#[test]
fn the_tool_is_solid_and_closed_at_its_top() {
    let sc =
        tool_scene(&ToolOf { tool: Some(tool(Vec3::ZERO)), machine: None, colours: [Color32::RED, Color32::WHITE, Color32::GRAY, Color32::GRAY] });
    // The flutes: the flat end, the side and the top; the shank: its side and its top.
    assert_eq!(sc.tris.len(), TRI_SIZE * 6 * TOOL_SIDES * 5);
    assert!(sc.trans.is_empty() && sc.skin.is_empty() && sc.overlay.is_empty());
}
