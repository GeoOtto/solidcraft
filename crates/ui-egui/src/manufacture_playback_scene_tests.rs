use super::*;
use solidcraft_viewport_gpu::view::TRI_SIZE;

fn tool(tip: Vec3) -> Tool {
    let outline = ToolOutline { flutes: vec![[0.0, 0.0], [0.0, 3.0], [20.0, 3.0]], shank: vec![[20.0, 4.0], [40.0, 4.0]], holder: vec![[40.0, 12.0], [60.0, 12.0]] };
    Tool { tip, axis: Vec3::new(0.0, 0.0, 1.0), outline }
}

fn shown(tip: Vec3, stock: &Arc<ShownStock>) -> Shown {
    Shown { tool: Some(tool(tip)), machine: None, stock: Some(stock.clone()), tail: Vec::new() }
}

#[test]
fn a_frame_of_the_playback_makes_only_what_changed() {
    let stock = Arc::new(ShownStock::default());
    let mut scenes = PlayScenes::default();
    let mut layer = |x: f64, stock: &Arc<ShownStock>| {
        let l = scenes.layer(shown(Vec3::new(x, 0.0, 0.0), stock), (Color32::YELLOW, 20), crate::gpu::Behind::Shown, 1.0);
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
fn the_tool_is_solid_and_closed_at_both_ends() {
    let of = ToolOf {
        tool: Some(tool(Vec3::ZERO)),
        machine: None,
        colours: [Color32::RED, Color32::WHITE, Color32::GRAY, Color32::GRAY],
        tail: Vec::new(),
        behind: Behind::default(),
        ppp: 1.0,
    };
    let sc = tool_scene(&of);
    // The flutes: the flat end, the side and the top; the shank and the holder: the same three, the
    // holder's end a whole flat (George, 2026-12-31: "the end of the holder is not modeled").
    assert_eq!(sc.tris.len(), TRI_SIZE * 6 * TOOL_SIDES * 9);
    assert!(sc.trans.is_empty() && sc.skin.is_empty() && sc.overlay.is_empty());
    // Its tail goes with it: a line a piece, the rapids dashed.
    let p = |x: f64| Vec3::new(x, 0.0, 0.0);
    let line = |points, dashed| Line { points, colour: Color32::BLUE, dashed };
    let sc = tool_scene(&ToolOf { tail: vec![line(vec![p(0.0), p(1.0)], true), line(vec![p(1.0), p(2.0), p(3.0)], false)], ..of });
    assert!(!sc.dashed.is_empty() && sc.overlay.len() == 2 * sc.dashed.len());
}

#[test]
fn the_view_is_drawn_quickly_while_the_tool_moves_and_finely_once_it_stops() {
    let mut app = crate::SolveApp::new(solidcraft_engine::Session::default(), crate::Services::default());
    app.preferences.supersampling_adaptive = true;
    app.preferences.supersampling = 1.5;
    app.ui.visual_style = 1;
    let ctx = egui::Context::default();
    // Paused all along, as while the slider is dragged.
    let mut draw = |time: f64, at: f64| {
        let shared = crate::manufacture_playback_view::state(&ctx);
        let mut st = shared.lock().unwrap();
        (st.on, st.at) = (true, at);
        drop(st);
        let mut scale = 0.0;
        ctx.run_ui(egui::RawInput { time: Some(time), ..Default::default() }, |ui| {
            scale = crate::viewport::supersampling(&mut app, ui.ctx(), [[0.0; 4]; 4], [800.0, 600.0]);
        })
        .textures_delta
        .clear();
        scale
    };
    draw(1.0, 0.0);
    assert_eq!(draw(2.0, 0.0), 1.5, "still");
    assert_eq!(draw(2.1, 0.5), 1.0, "dragged");
    assert_eq!(draw(2.2, 0.9), 1.0, "still dragged");
    assert_eq!(draw(2.6, 0.9), 1.5, "let go");
}
