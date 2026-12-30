use super::*;
use crate::scenario::Harness;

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
    let sides = [[0.0, 0.0, -1.0], [0.0, 0.0, 1.0], [0.0, -1.0, 0.0], [0.0, 1.0, 0.0], [-1.0, 0.0, 0.0], [1.0, 0.0, 0.0]];
    ShownStock {
        operation: "op-1".to_string(),
        normals: (0..12).map(|k| [sides[k / 2]; 3]).collect(),
        positions: positions.into(),
        triangles: triangles.into(),
        struck: Arc::default(),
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
    let mesh = faces_mesh(&mut drawn, &stock, &proj, eye, Color32::from_rgb(222, 172, 0), face_alpha(DEFAULT_OPACITY));
    let triangles = mesh.vertices.len() / 3;
    assert!((2..=6).contains(&triangles), "{triangles} triangles drawn, want the three sides toward the eye at most");
    assert!(mesh.vertices.iter().all(|v| v.color.a() == face_alpha(DEFAULT_OPACITY)), "every face is the one light see-through layer");
}

#[test]
fn the_stock_goes_to_the_graphics_card_whole_and_see_through() {
    // Whole, whatever the view: turning it makes nothing again.
    let mut stock = cube();
    stock.edges = vec![[[0.0; 3], [40.0, 0.0, 0.0]]].into();
    let mut sc = crate::gpu::GpuScene::default();
    scene_stock(&mut sc, &stock, (Color32::from_rgb(222, 172, 0), DEFAULT_OPACITY), 2.4);
    assert_eq!(sc.skin.len(), 12 * 3 * solidcraft_viewport_gpu::view::TRI_SIZE);
    assert_eq!(sc.overlay.len(), solidcraft_viewport_gpu::view::LINE_SIZE);
    assert!(sc.tris.is_empty() && sc.glass.is_empty() && sc.lines.is_empty());
}

/// George, 2026-12-29: the stock's opacity can be set, up to a solid that hides what is behind it.
#[test]
fn a_stock_set_solid_goes_to_the_card_as_a_solid_with_its_lines_at_their_own_depth() {
    let mut stock = cube();
    stock.edges = vec![[[0.0; 3], [40.0, 0.0, 0.0]]].into();
    stock.struck = (0..12).map(|k| k == 3).collect();
    let (yellow, red) = (Color32::from_rgb(222, 172, 0), Tokens::get().error);
    let mut sc = crate::gpu::GpuScene::default();
    scene_stock(&mut sc, &stock, (yellow, 100), 2.4);
    assert!(sc.skin_solid && sc.overlay.is_empty());
    assert_eq!(sc.skin_lines.len(), solidcraft_viewport_gpu::view::LINE_SIZE);
    assert_eq!(face_color(&stock, 0, yellow, red, face_alpha(100)), [222, 172, 0, 255]);
    assert_eq!(face_color(&stock, 3, yellow, red, face_alpha(100))[3], 255, "what was run into is never fainter than the rest");
    // A tint still lets the toolpath and the edges under it through.
    let mut sc = crate::gpu::GpuScene::default();
    scene_stock(&mut sc, &stock, (yellow, TINT_MOST), 2.4);
    assert!(!sc.skin_solid && sc.skin_lines.is_empty() && !sc.overlay.is_empty());
}

/// George, 2026-12-24: where the machine's spindle goes through the stock is seen in the simulation.
#[test]
fn the_faces_something_ran_into_are_red_and_the_others_the_stocks_color() {
    let mut stock = cube();
    stock.struck = (0..12).map(|k| k == 3).collect();
    let (yellow, red) = (Color32::from_rgb(222, 172, 0), Tokens::get().error);
    assert_eq!(face_color(&stock, 3, yellow, red, face_alpha(DEFAULT_OPACITY)), [red.r(), red.g(), red.b(), STRUCK_ALPHA]);
    for k in [0, 2, 4, 11] {
        assert_eq!(face_color(&stock, k, yellow, red, face_alpha(DEFAULT_OPACITY)), [222, 172, 0, face_alpha(DEFAULT_OPACITY)]);
    }
    assert_eq!(
        face_color(&cube(), 3, yellow, red, face_alpha(DEFAULT_OPACITY)),
        [222, 172, 0, face_alpha(DEFAULT_OPACITY)],
        "with nothing hit there is no list"
    );
}

/// The stock is one color from the setup form to the last cut: the form's live stock is drawn in
/// the in-process stock's yellow, and in the color Preferences sets for it (George, 2026-12-23).
#[test]
fn the_setup_forms_stock_is_drawn_in_the_in_process_stocks_color() {
    let mut h = crate::scenario::Harness::new();
    h.app.home.open = false;
    h.app.run("solid.box", serde_json::json!({"length": 40, "width": 30, "height": 20, "body_name": "Part"})).unwrap();
    h.app.ui.tab = crate::manufacture_window::TAB.into();
    h.app.start("cam.setup.create");
    h.frames(3);
    let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0));
    let cam = solidcraft_viewport::Camera { target: Vec3::new(20.0, 15.0, 10.0), ..Default::default() };
    let proj = Proj { cam, vp: cam.view_proj(4.0 / 3.0, 200.0), rect, bounds: None };
    let lines = |h: &crate::scenario::Harness| {
        let mut out = h.ctx.run_ui(egui::RawInput { screen_rect: Some(rect), ..Default::default() }, |ui| {
            crate::manufacture_setup::paint(&h.app, &ui.painter().clone(), &proj);
        });
        out.textures_delta.clear();
        let line = |s: &egui::epaint::ClippedShape| match &s.shape {
            egui::Shape::LineSegment { stroke, .. } if stroke.width == 1.5 => Some(stroke.color),
            _ => None,
        };
        out.shapes.iter().filter_map(line).collect::<Vec<_>>()
    };
    let yellow = lines(&h);
    assert!(yellow.len() >= 12, "the box's edges: {yellow:?}");
    assert!(yellow.iter().all(|c| *c == solidcraft_theme::Tokens::view().cam_stock), "{yellow:?}");
    h.app.preferences.cam_stock_colour = Some([18, 52, 86]);
    assert!(lines(&h).iter().all(|c| *c == Color32::from_rgb(18, 52, 86)));
}

/// Until the picked toolpath's stock is worked out the one before it stays drawn; one that an edit
/// has put out of date never does, nor one that nothing is coming after.
#[test]
fn the_last_stock_stays_until_the_picked_toolpaths_own_is_there() {
    let key = |op: &str| (1, 1, op.to_string(), 1);
    let done = Done { key: key("op-1"), from: StockToolpaths::default(), answer: Ok(Arc::new(cube())) };
    let mut st = State { done: Some(done), settling: Some((key("op-2"), 0.0)), earlier: Some((key("op-1"), true)), ..State::default() };
    assert!(st.until_ready("op-2").is_some());
    assert!(st.until_ready("op-3").is_none());
    st.earlier = Some((key("op-1"), false));
    assert!(st.until_ready("op-2").is_none(), "out of date");
    (st.earlier, st.settling) = (Some((key("op-1"), true)), None);
    assert!(st.until_ready("op-2").is_none(), "nothing is coming");
}

/// George, 2026-12-29: "The stock disappeared entirely". From one pick to the next and into Simulate
/// there is a stock in the view in every frame, and the tool stands at the start of the picked
/// toolpath until its first cut stock is there.
#[test]
fn a_stock_is_drawn_in_every_frame_of_a_pick_and_of_simulates_start() {
    use crate::manufacture_playback_view as playback;
    use crate::manufacture_window::{Pick, tests::wait_for};
    let mut h = crate::manufacture_window::tests::two_faces();
    let setup = h.app.session.doc.manufacture.setups[0].id.clone();
    let ids: Vec<String> = h.app.session.doc.manufacture.setups[0].operations.iter().map(|o| o.id.clone()).collect();
    let of = |h: &Harness| still(&h.app, &h.ctx).map(|s| s.operation.clone());
    let pick = |h: &mut Harness, id: &str| h.app.manufacture.as_mut().unwrap().pick = Some(Pick::Operation(id.to_string()));
    wait_for(&mut h, "the toolpaths", &|h| {
        solidcraft_engine::cmd::manufacture_toolpath::operations_without_toolpath(&h.app.session).is_empty()
            && !crate::manufacture_making::busy(&h.app)
    });
    pick(&mut h, &ids[0]);
    wait_for(&mut h, "the first toolpath's stock", &|h| of(h).as_ref() == Some(&ids[0]));
    pick(&mut h, &ids[1]);
    wait_for(&mut h, "the second toolpath's stock", &|h| {
        assert!(of(h).is_some(), "no stock is drawn");
        of(h).as_ref() == Some(&ids[1])
    });
    playback::start(&h.ctx, &setup, Some(&ids[1]));
    let mut from = None;
    for _ in 0..2000 {
        h.frames(1);
        let played = playback::draws_stock(&h.ctx);
        assert!(played || of(&h).is_some(), "no stock is drawn");
        if played {
            break;
        }
        if playback::cutting(&h.ctx).is_some() {
            let at = playback::at(&h.ctx);
            assert_eq!(*from.get_or_insert(at), at, "the tool went on with no stock");
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(playback::draws_stock(&h.ctx) && of(&h).is_none());
}
