use super::*;

/// A 40 mm cube, wound outward.
fn cube() -> ShownStock {
    let positions: Vec<[f64; 3]> =
        (0..8).map(|i| [f64::from(i & 1) * 40.0, f64::from((i >> 1) & 1) * 40.0, f64::from((i >> 2) & 1) * 40.0]).collect();
    let triangles: Vec<[u32; 3]> = vec![
        [0, 2, 3], [0, 3, 1], // -Z
        [4, 5, 7], [4, 7, 6], // +Z
        [0, 1, 5], [0, 5, 4], // -Y
        [2, 6, 7], [2, 7, 3], // +Y
        [0, 4, 6], [0, 6, 2], // -X
        [1, 3, 7], [1, 7, 5], // +X
    ];
    ShownStock {
        operation: "op-1".to_string(),
        positions: positions.into(),
        triangles: triangles.into(),
        edges: Vec::new().into(),
        cell: 0.5,
        notes: Vec::new(),
    }
}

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

#[test]
fn the_stock_follows_the_operation_it_is_told_not_the_pick() {
    // With no operation picked the window still names one (the last of the setup or program):
    // the stock is for that one, and says so while it waits.
    let ctx = egui::Context::default();
    assert_eq!(target(&ctx), None);
    ctx.data_mut(|d| d.insert_temp(target_id(), Some("op-9".to_string())));
    assert_eq!(target(&ctx).as_deref(), Some("op-9"));
    let shared = state(&ctx);
    if let Ok(mut st) = shared.lock() {
        st.settling = Some(((1, 1, "op-9".to_string(), 1), 0.0));
    }
    assert_eq!(status(&ctx), Some(tr!("ui.cam.stock_working").to_string()));
    assert_eq!(crate::manufacture_toolpath_view::picked(&ctx), None);
}

#[test]
fn only_the_stock_faces_toward_the_eye_are_drawn_so_toolpaths_read_through_one_layer() {
    // From any view at most three of a cube's six sides face the eye; drawing all twelve
    // triangles stacked two see-through layers over everything behind it.
    let stock = cube();
    let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0));
    let cam = solidcraft_viewport::Camera { target: solidcraft_kernel::api::Vec3::new(20.0, 20.0, 20.0), ..Default::default() };
    let proj = Proj { cam, vp: cam.view_proj(4.0 / 3.0, 200.0), rect, bounds: None };
    let (_, eye) = proj.ray(rect.center());
    let mut drawn = Drawn::default();
    let mesh = faces_mesh(&mut drawn, &stock, &proj, eye, Color32::from_rgb(222, 172, 0));
    let triangles = mesh.vertices.len() / 3;
    assert!((2..=6).contains(&triangles), "{triangles} triangles drawn, want the three sides toward the eye at most");
    assert!(mesh.vertices.iter().all(|v| v.color.a() == FACE_ALPHA), "every face is the one light see-through layer");
}

#[test]
fn the_stock_goes_to_the_graphics_card_whole_and_see_through() {
    // Whole, whatever the view: turning it makes nothing again.
    let mut stock = cube();
    stock.edges = vec![[[0.0; 3], [40.0, 0.0, 0.0]]].into();
    let mut sc = crate::gpu::GpuScene::default();
    scene_stock(&mut sc, &stock, Color32::from_rgb(222, 172, 0), 2.4);
    assert_eq!(sc.skin.len(), 12 * 3 * solidcraft_viewport_gpu::view::TRI_SIZE);
    assert_eq!(sc.overlay.len(), solidcraft_viewport_gpu::view::LINE_SIZE);
    assert!(sc.tris.is_empty() && sc.glass.is_empty() && sc.lines.is_empty());
}

#[test]
fn every_stock_the_scene_draws_has_a_number_of_its_own() {
    // Three in a row, as while the playback cuts: the third may sit where the first did, and
    // still must not pass for it.
    let plan = |stock: &Arc<ShownStock>| {
        let number = stock_number(stock);
        SCENE_PLAN.set(Some(ScenePlan { document: String::new(), key: number, stock: stock.clone(), number, colour: Color32::WHITE, ppp: 1.0 }));
        number
    };
    let first = Arc::new(cube());
    let a = plan(&first);
    assert_eq!(plan(&first), a, "the same stock again is nothing new to draw");
    drop(first);
    let b = plan(&Arc::new(cube()));
    let c = plan(&Arc::new(cube()));
    assert!(a < b && b < c, "{a} {b} {c}");
}
