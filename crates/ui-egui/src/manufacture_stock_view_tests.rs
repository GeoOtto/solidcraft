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
        finer: None,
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
    assert_eq!(sc.skin_lines.len(), solidcraft_viewport_gpu::view::LINE_SIZE);
    assert!(sc.tris.is_empty() && sc.glass.is_empty() && sc.lines.is_empty() && sc.overlay.is_empty());
}

/// George, 2026-12-29: the stock's opacity can be set, up to a solid that hides what is behind it.
#[test]
fn a_stock_set_solid_goes_to_the_card_as_a_solid_with_its_lines_at_their_own_depth() {
    let mut stock = cube();
    stock.edges = vec![[[0.0; 3], [40.0, 0.0, 0.0]]].into();
    stock.struck = (0..12).map(|k| if k == 3 { Struck::Hit } else { Struck::No }).collect();
    let (yellow, t) = (Color32::from_rgb(222, 172, 0), Tokens::get());
    let mut sc = crate::gpu::GpuScene::default();
    scene_stock(&mut sc, &stock, (yellow, 100), 2.4);
    assert!(sc.skin_solid && sc.overlay.is_empty());
    assert_eq!(sc.skin_lines.len(), solidcraft_viewport_gpu::view::LINE_SIZE);
    assert_eq!(face_color(&stock, 0, yellow, &t, face_alpha(100)), [222, 172, 0, 255]);
    assert_eq!(face_color(&stock, 3, yellow, &t, face_alpha(100))[3], 255, "what was run into is never fainter than the rest");
    // A tint still lets the toolpath and the edges under it through.
    let mut sc = crate::gpu::GpuScene::default();
    scene_stock(&mut sc, &stock, (yellow, TINT_MOST), 2.4);
    assert!(!sc.skin_solid && !sc.skin.is_empty());
}

/// George, 2026-12-24: where the machine's spindle goes through the stock is seen in the simulation.
#[test]
fn the_faces_something_ran_into_are_red_and_the_others_the_stocks_color() {
    let mut stock = cube();
    stock.struck = (0..12).map(|k| if k == 3 { Struck::Hit } else { Struck::No }).collect();
    let (yellow, t) = (Color32::from_rgb(222, 172, 0), Tokens::get());
    assert_eq!(face_color(&stock, 3, yellow, &t, face_alpha(DEFAULT_OPACITY)), [t.error.r(), t.error.g(), t.error.b(), STRUCK_ALPHA]);
    for k in [0, 2, 4, 11] {
        assert_eq!(face_color(&stock, k, yellow, &t, face_alpha(DEFAULT_OPACITY)), [222, 172, 0, face_alpha(DEFAULT_OPACITY)]);
    }
    assert_eq!(
        face_color(&cube(), 3, yellow, &t, face_alpha(DEFAULT_OPACITY)),
        [222, 172, 0, face_alpha(DEFAULT_OPACITY)],
        "with nothing hit there is no list"
    );
    // A shank that rubs is no crash (George, 2026-12-31: "Maybe like orange").
    stock.struck = (0..12).map(|k| if k == 3 { Struck::Rubbed } else { Struck::No }).collect();
    assert_eq!(face_color(&stock, 3, yellow, &t, face_alpha(DEFAULT_OPACITY)), [t.cam_stock_rubbed.r(), t.cam_stock_rubbed.g(), t.cam_stock_rubbed.b(), STRUCK_ALPHA]);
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
    let done = Done::new(key("op-1"), StockToolpaths::default(), Ok(Arc::new(cube())));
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

/// George, 2026-12-31: "When I edited this toolpath, all of the in-process stock went away." The stock
/// left by the toolpaths above it is there in every frame until its own is cut again, never the old
/// one, though only the edited toolpath was ever picked; a toolpath picked again has its stock at once.
#[test]
fn an_edited_toolpath_shows_the_stock_before_it_until_its_own_is_there() {
    use crate::manufacture_window::{Pick, tests::wait_for};
    let mut h = crate::manufacture_window::tests::two_faces();
    let ids: Vec<String> = h.app.session.doc.manufacture.setups[0].operations.iter().map(|o| o.id.clone()).collect();
    let of = |h: &Harness| still(&h.app, &h.ctx).map(|s| s.operation.clone());
    let top = |h: &Harness| still(&h.app, &h.ctx).unwrap().positions.iter().map(|p| p[2]).fold(f64::MIN, f64::max);
    let pick = |h: &mut Harness, id: &str| h.app.manufacture.as_mut().unwrap().pick = Some(Pick::Operation(id.to_string()));
    pick(&mut h, &ids[1]);
    let made = |h: &Harness| {
        solidcraft_engine::cmd::manufacture_toolpath::operations_without_toolpath(&h.app.session).is_empty()
            && !crate::manufacture_making::busy(&h.app)
    };
    wait_for(&mut h, "the toolpaths", &made);
    wait_for(&mut h, "the second toolpath's stock", &|h| of(h).as_ref() == Some(&ids[1]) && (top(h) - 20.0).abs() < 1e-6);

    // Half a millimeter deeper.
    let deeper = serde_json::json!({"top": 21.0, "bottom": 19.5, "stepdown": 0.5, "stepover": 7.0, "radial_stock_to_leave": 0.0,
        "axial_stock_to_leave": 0.0, "clearance_height": 35.0, "retract_height": 25.0, "ramp_angle": null, "lead_radius": 0.0});
    let kind = serde_json::json!({"kind": "three_axis", "strategy": "face", "passes": deeper});
    h.app.run("cam.operation.update", serde_json::json!({"operation": ids[1], "kind": kind})).unwrap();
    let mut before = 0;
    let mut frames = 0;
    while before == 0 || of(&h).as_ref() != Some(&ids[1]) {
        h.frames(1);
        let at = of(&h).expect("no stock is drawn");
        if at == ids[0] {
            before += 1;
            assert!((top(&h) - 20.5).abs() < 1e-6, "the stock the first toolpath left");
        } else {
            assert!((top(&h) - 19.5).abs() < 1e-6, "the old stock is drawn: {}", top(&h));
        }
        frames += 1;
        assert!(frames < 6000, "its own stock never came");
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    wait_for(&mut h, "the new toolpath", &made);

    // From one to the other and back with nothing changed: there at the first frame.
    pick(&mut h, &ids[0]);
    wait_for(&mut h, "the first toolpath's stock", &|h| of(h).as_ref() == Some(&ids[0]));
    for id in [&ids[1], &ids[0], &ids[1]] {
        pick(&mut h, id);
        h.frames(1);
        assert_eq!(of(&h).as_ref(), Some(id), "waited for");
    }

    // A name and a note leave it on screen as it is, with nothing worked out.
    let shown = still(&h.app, &h.ctx).unwrap();
    for change in [serde_json::json!({"name": "Top"}), serde_json::json!({"note": "Check the jaws"})] {
        let mut params = change.clone();
        params["operation"] = ids[1].clone().into();
        h.app.run("cam.operation.update", params).unwrap();
        for _ in 0..3 {
            h.frames(1);
            assert!(Arc::ptr_eq(&shown.triangles, &still(&h.app, &h.ctx).unwrap().triangles), "{change}");
            assert_eq!(status(&h.ctx), None, "{change}");
        }
    }

    let from = |key: u64| {
        let mut from = StockToolpaths::default();
        from.key = key;
        from
    };
    let many = |k: u64, n: usize| Kept { at: (1, 1), from: from(k), whole: true, stock: Arc::new(ShownStock { triangles: vec![[0; 3]; n].into(), ..cube() }) };
    let mut st = State::default();
    for k in 0..6 {
        st.keep(many(k, MOST_KEPT_TRIANGLES / 3));
    }
    assert_eq!(st.kept.iter().map(|k| k.from.key).collect::<Vec<_>>(), [3, 4, 5], "the oldest go first");
    st.keep(many(6, MOST_KEPT_TRIANGLES * 2));
    assert_eq!(st.kept.len(), 2, "the newest and the one before it always stay");
}

/// George, 2026-12-31: "it didn't generate the last one until I selected it, when it could have just
/// generated everything at once". With the first toolpath picked the stocks below it are worked out too.
#[test]
fn an_edit_above_works_out_the_stocks_below_the_picked_toolpath_too() {
    use crate::manufacture_window::{Pick, tests::wait_for};
    let mut h = crate::manufacture_window::tests::two_faces();
    let setup = h.app.session.doc.manufacture.setups[0].id.clone();
    crate::manufacture_window::tests::add_face(&mut h, &setup, 19.5);
    let ids: Vec<String> = h.app.session.doc.manufacture.setups[0].operations.iter().map(|o| o.id.clone()).collect();
    let of = |h: &Harness| still(&h.app, &h.ctx).map(|s| s.operation.clone());
    let pick = |h: &mut Harness, id: &str| h.app.manufacture.as_mut().unwrap().pick = Some(Pick::Operation(id.to_string()));
    let all_there = |h: &Harness| {
        let (at, shared) = ((h.app.session.uid, h.app.session.work_revision()), state(&h.ctx));
        let all = stock_toolpaths(&h.app.session, &setup);
        let st = shared.lock().unwrap();
        !all.missing && ids.iter().all(|id| all.after(id).is_some_and(|from| st.kept.iter().any(|k| k.is(at, &from))))
    };
    pick(&mut h, &ids[0]);
    wait_for(&mut h, "every toolpath's stock", &all_there);
    let passes = serde_json::json!({"top": 21.0, "bottom": 20.2, "stepdown": 0.5, "stepover": 7.0, "radial_stock_to_leave": 0.0,
        "axial_stock_to_leave": 0.0, "clearance_height": 35.0, "retract_height": 25.0, "ramp_angle": null, "lead_radius": 0.0});
    let kind = serde_json::json!({"kind": "three_axis", "strategy": "face", "passes": passes});
    h.app.run("cam.operation.update", serde_json::json!({"operation": ids[0], "kind": kind})).unwrap();
    h.frames(1);
    assert!(!all_there(&h));
    wait_for(&mut h, "every toolpath's stock after the edit", &all_there);
    assert_eq!(of(&h).as_ref(), Some(&ids[0]), "the picked one's stays on screen");
    for id in [&ids[2], &ids[1]] {
        pick(&mut h, id);
        h.frames(1);
        assert_eq!(of(&h).as_ref(), Some(id), "waited for");
    }
    // With no more room it stops where it is.
    let shared = state(&h.ctx);
    let mut st = shared.lock().unwrap();
    assert!(st.has_room());
    let at = (h.app.session.uid, 0);
    st.keep(Kept { at, from: StockToolpaths::default(), whole: false, stock: Arc::new(ShownStock { triangles: vec![[0; 3]; MOST_KEPT_TRIANGLES * 2 / 3].into(), ..cube() }) });
    assert!(!st.has_room());
}

/// George, 2026-12-31: "I want it to show on the in-process stock, and I want where it's cut out to be
/// red." A drill's holder sunk in the block, once the check has found it, on the first picture and on
/// the finer one, and gone with the toolpath it was found on.
#[test]
fn a_holder_the_check_finds_in_the_stock_leaves_a_red_bite_in_it() {
    use serde_json::json;
    use solidcraft_kernel::FaceSurface;
    let mut h = Harness::new();
    h.app.home.open = false;
    h.app.run("solid.box", json!({"length": 40, "width": 30, "height": 20, "corner": [0, 0, 0], "body_name": "Part"})).unwrap();
    h.app
        .run("solid.cylinder", json!({"radius": 3, "height": 16, "base": [20, 15, 20], "axis": [0, 0, -1], "operation": "cut", "targets": ["Part"]}))
        .unwrap();
    h.app.ui.tab = crate::manufacture_window::TAB.into();
    h.frames(2);
    let setup = h.app.run("cam.setup.create", json!({"part_bodies": ["Part"], "stock_around": {"side": 2.0, "top": 1.0}})).unwrap()["setup"].clone();
    // 8 of it out of a holder 24 wide, for a hole 16 deep.
    let holder = json!({"description": "h", "product_id": null, "segments": [{"height": 30.0, "lower_diameter": 24.0, "upper_diameter": 24.0}]});
    let tool = json!({"id": "dr6", "number": 3, "length_offset": 3, "diameter_offset": 3, "kind": "drill", "description": "",
        "vendor": null, "product_id": null, "diameter": 6.0, "corner_radius": 0.0, "tip_angle": 2.0, "flute_length": 7.0,
        "shoulder_length": 7.0, "body_length": 8.0, "overall_length": 60.0, "shaft_diameter": 6.0, "flutes": 2,
        "thread_pitch": null, "material": "carbide", "coolant": "flood", "holder": holder, "presets": []});
    h.app.run("cam.tools.add", json!({"tools": [tool]})).unwrap();
    let st = h.app.session.world_state().unwrap();
    let part = st.body("Part").unwrap();
    let names = solidcraft_engine::doc::naming::face_names(part);
    let wall = |i: &usize| matches!(solidcraft_kernel::face_surface(&part.body, *i), Some(FaceSurface::Cylinder { .. }));
    let hole = format!("Part::{}", names[(0..names.len()).find(wall).unwrap()]);
    let kind = json!({"kind": "three_axis", "strategy": "drill", "holes": [hole], "cycle": {"cycle": "drill", "dwell_s": 0.0}});
    let made = h.app.run("cam.operation.create", json!({"setup": setup, "tool": "dr6", "kind": kind, "spindle_rpm": 2000.0, "cutting_feed": 200.0, "plunge_feed": 200.0}));
    let op = made.unwrap()["operation"].as_str().unwrap().to_string();
    h.app.manufacture.as_mut().unwrap().pick = Some(crate::manufacture_window::Pick::Operation(op.clone()));
    h.app.manufacture_actions.check.off = true;
    let kinds = |h: &Harness| still(&h.app, &h.ctx).map_or((0, 0), |s| (s.struck.iter().filter(|k| **k == Struck::Hit).count(), s.triangles.len()));
    crate::manufacture_window::tests::wait_for(&mut h, "the stock", &|h| kinds(h).1 > 12);
    assert_eq!(kinds(&h).0, 0, "nothing is checked yet");

    let ctx = h.ctx.clone();
    crate::manufacture_actions::check_here(&mut h.app, &ctx, setup.as_str().unwrap());
    assert!(!crate::manufacture_actions::bites(&h.app, [op.as_str()].into_iter()).is_empty(), "the check finds the holder");
    crate::manufacture_window::tests::wait_for(&mut h, "the bite", &|h| kinds(h).0 > 0);
    // On every frame from there on, whatever finer picture comes.
    for _ in 0..200 {
        h.frames(1);
        assert!(kinds(&h).0 > 0);
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let shown = still(&h.app, &h.ctx).unwrap();
    let floor = |k: usize| shown.triangles[k].iter().map(|c| shown.positions[*c as usize][2]).fold(f64::MIN, f64::max);
    let lowest = (0..shown.triangles.len()).filter(|k| shown.struck[*k] == Struck::Hit).map(floor).fold(f64::MAX, f64::min);
    assert!((9.0..15.0).contains(&lowest), "the holder's floor is red: {lowest}");

    // A shallower hole: what was found is of the old one.
    h.app.run("cam.operation.update", json!({"operation": op, "tool": "dr6", "kind": {"kind": "three_axis", "strategy": "drill", "holes": [hole], "cycle": {"cycle": "peck", "peck": 2.0}}})).unwrap();
    h.frames(1);
    assert_eq!(kinds(&h).0, 0, "of the toolpath before the edit");
}

/// Seen on the home PC, 2026-12-30: a stock drawn in the design stayed solid over the part after
/// Save, so its edges couldn't be seen or picked. Once its setup is saved it is drawn like every
/// other stock and takes no click; the body is back while its setup's form or the design is open.
#[test]
fn a_body_that_is_a_saved_setups_stock_is_drawn_as_stock_and_takes_no_click() {
    use crate::manufacture_window::{TAB, tests::add_face, tests::wait_for};
    use serde_json::json;
    let mut h = Harness::new();
    h.app.home.open = false;
    h.app.run("solid.box", json!({"length": 40, "width": 30, "height": 20, "body_name": "Part"})).unwrap();
    // In a component of its own, as Draw the Stock makes it.
    h.app.run("component.create", json!({"name": "Stock"})).unwrap();
    h.app.run("solid.box", json!({"length": 60, "width": 50, "height": 30, "body_name": "Bar"})).unwrap();
    h.app.run("component.activate", json!({"component": 0})).unwrap();
    let bodies = crate::manufacture_window::design_bodies(&h.app);
    let bar = bodies.iter().find(|b| *b != "Part").unwrap().clone();
    let bar = bar.as_str();
    h.app.ui.tab = TAB.into();
    h.frames(2);
    let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0));
    let cam = solidcraft_viewport::Camera { target: Vec3::new(20.0, 15.0, 20.0), ..Default::default() };
    let proj = Proj { cam, vp: cam.view_proj(4.0 / 3.0, 400.0), rect, bounds: None };
    let on_top = proj.to_screen(Vec3::new(20.0, 15.0, 20.0)).unwrap();
    let clicked = |h: &Harness| match crate::viewport::pick_3d(&h.app, &proj, on_top).into_iter().next() {
        Some(crate::viewport::Hit::Face { body, .. }) => body,
        other => panic!("{other:?}"),
    };
    assert_eq!(clicked(&h), bar, "with no setup it is a body like any other");

    let made = h.app.run("cam.setup.create", json!({"part_bodies": ["Part"], "stock": {"kind": "body", "body": bar}})).unwrap();
    let setup = made["setup"].as_str().unwrap().to_string();
    h.frames(3);
    assert!(!h.app.body_drawn(bar) && h.app.body_drawn("Part"));
    assert!(h.app.session.body_visible(bar), "the design's own eye is left alone");
    assert_eq!(clicked(&h), "Part");
    // No toolpath yet: its uncut stock is the body itself, see-through, and goes with the tick box.
    let stock = still(&h.app, &h.ctx).expect("the stock is drawn");
    let top = stock.positions.iter().map(|p| p[2]).fold(f64::MIN, f64::max);
    assert!((top - 30.0).abs() < 1e-6 && stock.edges.len() >= 12 && stock.triangles.len() == stock.normals.len());
    assert!(Arc::ptr_eq(&stock, &still(&h.app, &h.ctx).unwrap()), "made once, not in every frame");
    set_shown(&h.ctx, false);
    assert!(still(&h.app, &h.ctx).is_none() && !h.app.body_drawn(bar));
    set_shown(&h.ctx, true);

    // Another setup's form, or a toolpath's, leaves it so; its own brings the body back to be picked.
    h.app.start("cam.setup.create");
    h.frames(2);
    let stock_type = |h: &Harness| match h.app.manufacture.as_ref().and_then(|w| w.form.as_ref()) {
        Some(crate::manufacture_window::Form::Setup(f)) => (f.stock.stock_type(), f.place.part.clone()),
        _ => panic!("no setup form"),
    };
    let (kind, part) = stock_type(&h);
    assert_ne!(kind, crate::manufacture_stock::StockType::Body);
    assert_eq!(part, ["Part"], "the stock is not taken for the next setup's part");
    assert!(!h.app.body_drawn(bar));
    // Its Part box waiting for a body can take it.
    let waits_for = |h: &mut Harness, pick| match h.app.manufacture.as_mut().and_then(|w| w.form.as_mut()) {
        Some(crate::manufacture_window::Form::Setup(f)) => f.place.pick = pick,
        _ => panic!("no setup form"),
    };
    waits_for(&mut h, Some(crate::manufacture_setup::PickFor::Part));
    assert!(h.app.body_drawn(bar) && clicked(&h) == bar);
    waits_for(&mut h, None);
    assert!(!h.app.body_drawn(bar));
    let program = crate::manufacture_window::program(&mut h.app);
    let editing = crate::manufacture_window::edit_setup(&mut h.app, &program, &setup);
    if let Some(w) = h.app.manufacture.as_mut() {
        w.form = editing;
    }
    h.frames(2);
    assert_eq!(stock_type(&h).0, crate::manufacture_stock::StockType::Body);
    assert!(h.app.body_drawn(bar), "editing the stock brings it back");
    if let Some(w) = h.app.manufacture.as_mut() {
        w.form = None;
    }
    h.app.ui.tab = "MODEL".into();
    assert!(h.app.body_drawn(bar), "the design's tab shows it");
    h.app.ui.tab = TAB.into();

    // With a toolpath it is the stock left after it, as for a box.
    let tool = json!({"id": "em10", "number": 3, "length_offset": 3, "diameter_offset": 3, "kind": "flat_end_mill", "description": "",
        "vendor": null, "product_id": null, "diameter": 10.0, "corner_radius": 0.0, "tip_angle": null, "flute_length": 22.0,
        "shoulder_length": 25.0, "body_length": 40.0, "overall_length": 75.0, "shaft_diameter": 10.0, "flutes": 3,
        "thread_pitch": null, "material": "carbide", "coolant": "flood", "holder": null, "presets": []});
    h.app.run("cam.tools.add", json!({"tools": [tool]})).unwrap();
    add_face(&mut h, &setup, 20.5);
    let op = h.app.session.doc.manufacture.setups[0].operations[0].id.clone();
    wait_for(&mut h, "the toolpath's stock", &|h| still(&h.app, &h.ctx).is_some_and(|s| s.operation == op));
    assert!(!h.app.body_drawn(bar));
    assert_eq!(clicked(&h), "Part");

    // The form of a toolpath that has the stock for its own model shows it, and only that form.
    let has = |h: &mut Harness, model| {
        let doc = std::sync::Arc::make_mut(&mut h.app.session.doc_mut().manufacture);
        doc.setups[0].operations[0].model = model;
    };
    has(&mut h, Some(solidcraft_engine::doc::manufacture::model::OwnModel { bodies: vec![bar.to_string()], in_place: true }));
    assert!(!h.app.body_drawn(bar));
    let program = crate::manufacture_window::program(&mut h.app);
    let form = crate::manufacture_operation_form::OperationForm::edit(&h.app.session.doc, &program, &op).unwrap();
    if let Some(w) = h.app.manufacture.as_mut() {
        w.form = Some(crate::manufacture_window::Form::Operation(Box::new(form)));
    }
    assert!(h.app.body_drawn(bar), "the toolpath cuts it");
    has(&mut h, None);
    assert!(!h.app.body_drawn(bar));

    // So does one whose boundary goes by the stock, or waits for a body.
    let around = |h: &mut Harness, change: &dyn Fn(&mut crate::manufacture_operation_form::OperationForm)| {
        match h.app.manufacture.as_mut().and_then(|w| w.form.as_mut()) {
            Some(crate::manufacture_window::Form::Operation(f)) => change(f),
            _ => panic!("no toolpath form"),
        }
    };
    around(&mut h, &|f| crate::manufacture_boundary_form::go_by_bodies(f, &[bar]));
    assert!(h.app.body_drawn(bar));
    around(&mut h, &|f| crate::manufacture_boundary_form::go_by_bodies(f, &["Part"]));
    assert!(!h.app.body_drawn(bar));
    around(&mut h, &|f| f.pick_into = crate::manufacture_operation_form::PickInto::Limit);
    assert!(h.app.body_drawn(bar) && clicked(&h) == bar);
}

/// Every setup shows its stock as soon as it is saved, with no toolpath in it: a box around the
/// part, and what the setup before it leaves. It takes no click meant for the part.
#[test]
fn a_setup_just_saved_shows_its_stock_with_no_toolpath_in_it() {
    use crate::manufacture_window::{Pick, tests::wait_for};
    use serde_json::json;
    let mut h = Harness::new();
    h.app.home.open = false;
    h.app.run("solid.box", json!({"length": 40, "width": 30, "height": 20, "body_name": "Part"})).unwrap();
    h.app.ui.tab = crate::manufacture_window::TAB.into();
    h.frames(2);
    assert!(still(&h.app, &h.ctx).is_none(), "no setup, no stock");
    let make = |h: &mut Harness, params: serde_json::Value| h.app.run("cam.setup.create", params).unwrap()["setup"].as_str().unwrap().to_string();
    let of = |h: &Harness| still(&h.app, &h.ctx).map(|s| s.operation.clone());
    let across = |h: &Harness| {
        let x = still(&h.app, &h.ctx).map(|s| s.positions.iter().map(|p| p[0]).collect::<Vec<_>>()).unwrap_or_default();
        x.iter().copied().fold(f64::MIN, f64::max) - x.iter().copied().fold(f64::MAX, f64::min)
    };
    let first = make(&mut h, json!({"part_bodies": ["Part"], "stock_around": {"side": 5.0, "top": 1.0}}));
    wait_for(&mut h, "the first setup's stock", &|h| of(h).as_ref() == Some(&first));
    assert!((across(&h) - 50.0).abs() < 1.0, "{}", across(&h));
    assert!(status(&h.ctx).is_none(), "{:?}", status(&h.ctx));

    // The next setup takes over what it leaves, and one with its own blank shows that.
    let second = make(&mut h, json!({"part_bodies": ["Part"], "stock": {"kind": "from_setup", "setup": first}}));
    wait_for(&mut h, "the second setup's stock", &|h| of(h).as_ref() == Some(&second));
    assert!((across(&h) - 50.0).abs() < 1.0, "{}", across(&h));
    let third = make(&mut h, json!({"part_bodies": ["Part"], "stock_around": {"side": 10.0, "top": 1.0}}));
    wait_for(&mut h, "the third setup's stock", &|h| of(h).as_ref() == Some(&third));
    assert!((across(&h) - 60.0).abs() < 1.0, "{}", across(&h));
    h.app.manufacture.as_mut().unwrap().pick = Some(Pick::Setup(first.clone()));
    wait_for(&mut h, "the picked setup's stock", &|h| of(h).as_ref() == Some(&first));

    // It is drawn, not a body: a click over the part goes to the part.
    let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0));
    let cam = solidcraft_viewport::Camera { target: Vec3::new(20.0, 15.0, 20.0), ..Default::default() };
    let proj = Proj { cam, vp: cam.view_proj(4.0 / 3.0, 400.0), rect, bounds: None };
    let on_top = proj.to_screen(Vec3::new(20.0, 15.0, 20.0)).unwrap();
    let hit = crate::viewport::pick_3d(&h.app, &proj, on_top).into_iter().next();
    assert!(matches!(&hit, Some(crate::viewport::Hit::Face { body, .. }) if body == "Part"), "{hit:?}");
    set_shown(&h.ctx, false);
    assert!(still(&h.app, &h.ctx).is_none());
}

/// A body that is another setup's part is a part: it stays in the view.
#[test]
fn a_stock_that_is_also_a_part_stays_in_the_view() {
    use serde_json::json;
    let mut h = Harness::new();
    h.app.home.open = false;
    h.app.run("solid.box", json!({"length": 40, "width": 30, "height": 20, "body_name": "Part"})).unwrap();
    h.app.run("solid.box", json!({"length": 60, "width": 50, "height": 30, "body_name": "Blank"})).unwrap();
    h.app.ui.tab = crate::manufacture_window::TAB.into();
    h.app.run("cam.setup.create", json!({"part_bodies": ["Blank"], "stock_around": {"side": 2.0, "top": 1.0}})).unwrap();
    h.app.run("cam.setup.create", json!({"part_bodies": ["Part"], "stock": {"kind": "body", "body": "Blank"}})).unwrap();
    h.frames(3);
    assert!(h.app.body_drawn("Blank") && h.app.body_drawn("Part"));
}

/// Beside a new setup, which has no stock yet, the stock stays the picked setup's, not the last one's.
#[test]
fn a_new_setup_leaves_the_stock_of_the_setup_picked_before_it() {
    use crate::manufacture_window::TAB;
    use serde_json::json;
    let mut h = Harness::new();
    h.app.home.open = false;
    h.app.run("solid.box", json!({"length": 20, "width": 20, "height": 10, "corner": [0, 0, 0], "body_name": "Part"})).unwrap();
    for (name, x) in [("One", 100.0), ("Two", 200.0)] {
        h.app.run("solid.box", json!({"length": 30, "width": 30, "height": 12, "corner": [x, 0, 0], "body_name": name})).unwrap();
    }
    h.app.ui.tab = TAB.into();
    h.frames(2);
    let mut setup = |body: &str| {
        let made = h.app.run("cam.setup.create", json!({"part_bodies": ["Part"], "stock": {"kind": "body", "body": body}})).unwrap();
        made["setup"].as_str().unwrap().to_string()
    };
    let (first, _) = (setup("One"), setup("Two"));
    h.frames(3);
    let left = |h: &Harness| still(&h.app, &h.ctx).expect("a stock").positions.iter().map(|p| p[0]).fold(f64::MAX, f64::min);
    h.app.manufacture.as_mut().unwrap().pick = Some(crate::manufacture_window::Pick::Setup(first));
    h.frames(2);
    let picked = left(&h);
    assert!(picked < 150.0, "{picked}");
    h.app.start("cam.setup.create");
    h.frames(3);
    // Until the new one's own stock is there, or while it can't be made.
    match h.app.manufacture.as_mut().and_then(|w| w.form.as_mut()) {
        Some(crate::manufacture_window::Form::Setup(f)) => f.preview = None,
        _ => panic!("no setup form"),
    }
    assert!((left(&h) - picked).abs() < 1e-6, "still the first one's");
}
