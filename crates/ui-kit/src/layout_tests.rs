use crate::test_support::*;
use crate::*;

use egui::Ui;
use solidcraft_theme::Tokens;
use solidcraft_ui_registry as registry;

#[test]
fn theme_browser_has_equal_end_padding_and_screenful_arrows_without_selecting() {
    let ctx = crate::test_support::context();
    let clicked = std::cell::Cell::new(false);
    let draw = |ui: &mut Ui| {
        theme_browser(ui, "padding_browser", 10, false, None, &PageLabels { previous: "Previous themes", next: "Next themes" }, |ui, i, width| {
            let card = theme_card(
                ui,
                &ThemeCard {
                    name: "Example",
                    note: "Built in",
                    options: None,
                    sample: ThemeSample::from_tokens(&Tokens::light()),
                    selected: i == 0,
                    dark: false,
                    high: false,
                    day: false,
                    night: false,
                },
                width,
            );
            clicked.set(clicked.get() || card.clicked());
            registry::publish_rect(&format!("test:theme_card:{i}"), card.rect);
        });
    };
    for _ in 0..3 {
        frame(&ctx, vec![], draw);
    }
    let viewport = registry::rect_of("prefs:theme_viewport").unwrap();
    let first = registry::rect_of("test:theme_card:0").unwrap();
    for gap in [first.left() - viewport.left(), first.top() - viewport.top(), viewport.bottom() - first.bottom()] {
        assert!((gap - Tokens::get().space_10).abs() < 0.1, "same padding on every resting side: {gap}");
    }
    assert!(registry::handle_at("prefs:theme_previous").is_none());
    let advance = || {
        let at = registry::handle_at("prefs:theme_next").unwrap();
        frame(&ctx, pointer(at, true), draw);
        frame(&ctx, pointer(at, false), draw);
        frame(&ctx, vec![], draw);
    };
    let stride = registry::rect_of("test:theme_card:1").unwrap().left() - first.left();
    let page = ((viewport.width() / stride).floor() as usize).max(1);
    advance();
    let moved = registry::rect_of(&format!("test:theme_card:{page}")).unwrap();
    assert!((moved.left() - first.left()).abs() < 0.1, "arrow moves a screenful of {page} cards");
    assert!(registry::handle_at("prefs:theme_previous").is_some());
    assert!(registry::handle_at("prefs:theme_next").is_some());
    for _ in 0..10 {
        if registry::handle_at("prefs:theme_next").is_none() {
            break;
        }
        advance();
    }
    let viewport = registry::rect_of("prefs:theme_viewport").unwrap();
    let last = registry::rect_of("test:theme_card:9").unwrap();
    assert!((viewport.right() - last.right() - Tokens::get().space_10).abs() < 0.1);
    assert!(registry::handle_at("prefs:theme_next").is_none());
    assert!(!clicked.get(), "floating arrows never select the card under them");
}

#[test]
fn axis_gain_invert_and_source_fit_the_table_without_horizontal_scrolling() {
    let previous = solidcraft_theme::is_dark();
    for dark in [false, true] {
        solidcraft_theme::set_dark(dark);
        for width in [280.0, 420.0, 646.0] {
            let ctx = crate::test_support::context();
            let mut reverse = false;
            let mut gain = 1.0;
            let mut source = 0;
            let (mut inverted, mut speed, mut motion) = (egui::Rect::NOTHING, egui::Rect::NOTHING, egui::Rect::NOTHING);
            let (mut invert_cell, mut speed_cell, mut source_cell) = (egui::Rect::NOTHING, egui::Rect::NOTHING, egui::Rect::NOTHING);
            let output = crate::test_support::raw_frame(
                &ctx,
                egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 1200.0))), ..Default::default() },
                |ui| {
                    scope(ui, |ui| {
                        ui.set_width(width);
                        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Wrap);
                        let columns = [
                            Column::new("Axis", 1.5).flex(),
                            Column::new("Live", 1.0).flex(),
                            Column::new("Invert", 0.5).flex(),
                            Column::new("Speed", 0.0).min_content_width(64.0),
                            Column::new("Source", 2.0).flex(),
                        ];
                        table_fitted(ui, "axes", &columns, "", |ui, table| {
                            table.headers(ui, |_, _| false);
                            table.row(ui, "pan_x", false, |row| {
                                row.cell(|ui| text(ui, "Pan X", Text::Cell));
                                row.cell(|ui| {
                                    let (rect, _) =
                                        ui.allocate_exact_size(egui::vec2(ui.available_width(), Tokens::get().space_14), egui::Sense::hover());
                                    live_axis_bar_in(ui, rect, 0.5, [0.2, 0.3]);
                                });
                                row.cell(|ui| {
                                    inverted = checkbox(ui, "", &mut reverse).rect;
                                    invert_cell = ui.max_rect();
                                });
                                row.cell(|ui| {
                                    speed = settings_axis_gain(ui, &mut gain).rect;
                                    speed_cell = ui.max_rect();
                                });
                                row.cell(|ui| {
                                    motion = dropdown(ui, "axis_containment", &mut source, &["Translation X", "Translation Y"]).rect;
                                    source_cell = ui.max_rect();
                                });
                            });
                        });
                    });
                },
            );
            let row = registry::rect_of("dialog:table:axes:pan_x").unwrap();
            let controls = [inverted, speed, motion];
            assert!(controls.into_iter().all(|control| row.expand(0.5).contains_rect(control)), "{width}: {controls:?} in {row:?}");
            for (control, cell) in controls.into_iter().zip([invert_cell, speed_cell, source_cell]) {
                assert!(cell.expand(0.5).contains_rect(control), "{width}: control {control:?} escapes its cell {cell:?}");
            }
            let viewport = registry::rect_of("dialog:table:axes:viewport").unwrap();
            assert!(viewport.width() <= width);
            assert!(row.width() <= viewport.width(), "axis columns fit the viewport at {width}");
            assert!(registry::count_of("dialog:table:axes:content_width").unwrap() <= f64::from(viewport.width()) + 0.5);
            let mut bars = 0;
            for clipped in &output.shapes {
                crate::test_support::each_shape(&clipped.shape, &mut |shape| match shape {
                    egui::Shape::Rect(rect)
                        if rect.fill == Tokens::get().dialog_rule && (rect.rect.height() - Tokens::get().space_14).abs() < 0.5 =>
                    {
                        bars += 1;
                        assert!(clipped.clip_rect.contains_rect(rect.rect), "{width}: live bar must be fully painted");
                    }
                    _ => {}
                });
            }
            assert_eq!(bars, 1, "inspect the actual live-meter background");
            assert!(crate::test_support::text_shapes(&output).any(|text| text.galley.text() == "Pan X" && !text.galley.elided));
            assert_eq!((reverse, gain, source), (false, 1.0, 0));
        }
    }
    solidcraft_theme::set_dark(previous);
}

#[test]
fn mouse_mapping_chords_and_actions_wrap_without_overpainting_each_other() {
    let previous = solidcraft_theme::is_dark();
    for dark in [false, true] {
        solidcraft_theme::set_dark(dark);
        for width in [160.0, 280.0, 528.0] {
            let ctx = crate::test_support::context();
            let mut bounds = egui::Rect::NOTHING;
            let output = crate::test_support::raw_frame(
                &ctx,
                egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 1600.0))), ..Default::default() },
                |ui| {
                    ui.set_width(width);
                    let group = ui.vertical(|ui| {
                        settings_bindings(
                            ui,
                            &[
                                (&["Ctrl/Cmd", "Shift", "Middle drag"], "Zoom toward the cursor"),
                                (&["Alt/Option"], "Orbit"),
                                (&["Right drag"], "Orbit"),
                                (&["Wheel"], "Zoom"),
                                (&["Left click"], "Select"),
                                (&["Right click"], "Menu"),
                                (&["Click"], "Select one"),
                                (&["Shift", "Click"], "Add"),
                                (&["Ctrl/Cmd", "Click"], "Toggle"),
                            ],
                        )
                    });
                    bounds = group.response.rect;
                },
            );
            for label in ["Ctrl/Cmd", "Shift", "Middle drag", "Alt/Option", "Right drag", "Wheel", "Left click", "Right click", "Click"] {
                let caps: Vec<_> = crate::test_support::text_shapes(&output).filter(|text| text.galley.text() == label).collect();
                assert!(!caps.is_empty(), "{width}: the {label} keycap must be painted");
                assert!(caps.iter().all(|text| !text.galley.elided), "{width}: {label} must be complete");
            }
            for clipped in &output.shapes {
                crate::test_support::each_shape(&clipped.shape, &mut |shape| {
                    if let egui::Shape::Text(text) = shape {
                        assert!(
                            clipped.clip_rect.expand(1.0).contains_rect(text.galley.rect.translate(text.pos.to_vec2())),
                            "{width}: text must fit its real paint clip"
                        );
                    }
                });
            }
            let text: Vec<_> = crate::test_support::text_shapes(&output).map(|text| text.galley.rect.translate(text.pos.to_vec2())).collect();
            assert!(text.iter().all(|rect| bounds.expand(1.0).contains_rect(*rect)), "{width}: {text:?} outside {bounds:?}");
            for (index, rect) in text.iter().enumerate() {
                assert!(text.iter().skip(index + 1).all(|other| !rect.intersects(*other)), "{width}: binding text must not overlap");
            }
        }
    }
    solidcraft_theme::set_dark(previous);
}

#[test]
fn mouse_mapping_paints_a_headerless_card_and_keycaps_beside_the_figure() {
    for dark in [false, true] {
        let t = Tokens::themed(dark, solidcraft_theme::ColorVision::default());
        let _tokens = solidcraft_theme::scoped_tokens(t);
        let ctx = crate::test_support::context();
        let output = crate::test_support::raw_frame(&ctx, egui::RawInput::default(), |ui| {
            scope(ui, |ui| {
                ui.set_width(646.0);
                settings_mouse_mapping(
                    ui,
                    &[
                        (vec!["Shift".into(), "Middle drag".into()], "Orbit".into()),
                        (vec!["Wheel".into()], "Zoom toward the cursor".into()),
                        (vec!["Left click".into()], "Select".into()),
                    ],
                    |_| {},
                );
            });
        });
        let viewport = registry::rect_of("dialog:table:mouse_mapping:viewport").unwrap();
        let card = output
            .shapes
            .iter()
            .find(|shape| {
                matches!(&shape.shape, egui::Shape::Rect(rect)
            if rect.fill == t.card_fill && rect.rect.contains_rect(viewport))
            })
            .expect("the mapping table paints its card");
        assert!(card.clip_rect.contains_rect(viewport), "the card is visible beside the picture: {card:?}");
        assert!(
            !output.shapes.iter().any(|shape| matches!(&shape.shape, egui::Shape::Rect(rect)
            if rect.fill == t.card_fill.lerp_to_gamma(t.form_primary, 0.06) && rect.rect.intersects(viewport))),
            "no header band"
        );
        let first = registry::rect_of("dialog:table:mouse_mapping:0").unwrap();
        assert!((first.top() - viewport.top()).abs() <= 0.5, "no space reserved for a header");
        for index in 0..2 {
            let row = registry::rect_of(&format!("dialog:table:mouse_mapping:{index}")).unwrap();
            assert!(
                output.shapes.iter().any(|shape| matches!(&shape.shape, egui::Shape::LineSegment {points, ..}
                if (points[0].y - row.bottom()).abs() <= 0.5 && (points[1].y - row.bottom()).abs() <= 0.5
                    && points[0].x <= row.left() + 0.5 && points[1].x >= row.right() - 0.5)),
                "shared separator after row {index}"
            );
        }
        let input = registry::rect_of("dialog:table:mouse_mapping:0:cell:input").unwrap();
        for key in ["Shift", "Middle drag"] {
            let text = crate::test_support::text_shapes(&output).find(|text| text.galley.text() == key).expect("individual keycap text");
            let painted = text.galley.rect.translate(text.pos.to_vec2());
            assert!(input.contains_rect(painted), "{key} stays inside the Input cell");
            assert!(
                output.shapes.iter().any(|shape| matches!(&shape.shape, egui::Shape::Rect(rect)
                if rect.fill == t.dialog_footer && rect.rect.contains_rect(painted) && input.contains_rect(rect.rect))),
                "{key} has a keycap"
            );
        }
        let text: Vec<_> = crate::test_support::text_shapes(&output).map(|text| text.galley.text()).collect();
        assert!(!text.contains(&"Input") && !text.contains(&"Action"));
    }
}

#[test]
fn mouse_mapping_search_keeps_main_gesture_chords_and_actions() {
    for query in ["Middle drag", "Zoom toward the cursor"] {
        let ctx = crate::test_support::context();
        let output = crate::test_support::raw_frame(&ctx, egui::RawInput::default(), |ui| {
            scope(ui, |ui| {
                ui.set_width(280.0);
                let _search = crate::settings_search::begin(ui, query, "prefs");
                settings_mouse_mapping(
                    ui,
                    &[(vec!["Ctrl/Cmd".into(), "Middle drag".into()], "Zoom toward the cursor".into()), (vec!["Alt/Option".into()], "Orbit".into())],
                    |_| {},
                );
            });
        });
        let text: Vec<_> = crate::test_support::text_shapes(&output).map(|text| text.galley.text()).collect();
        assert!(text.contains(&"Ctrl/Cmd") && text.contains(&"Middle drag") && text.contains(&"Zoom toward the cursor"));
        assert!(!text.contains(&"Alt/Option") && !text.contains(&"Orbit"), "unmatched gestures stay hidden");
    }
}

#[test]
fn status_lines_wrap_at_form_width_and_leave_room_for_the_next_row() {
    let previous_dark = solidcraft_theme::is_dark();
    for dark in [false, true] {
        solidcraft_theme::set_dark(dark);
        let base = Tokens::get();
        for width in [160.0, 280.0] {
            for font_label in [base.font_label, base.font_label * 1.8] {
                let _theme = solidcraft_theme::scoped_tokens(Tokens { font_label, ..base });
                for (tone, ink) in [(StatusTone::Dim, base.text_dim), (StatusTone::Warning, base.warning), (StatusTone::Error, base.error)] {
                    let ctx = crate::test_support::context();
                    let message = "needs a joint that turns and one that slides";
                    let mut message_rect = egui::Rect::NOTHING;
                    let output = crate::test_support::raw_frame(
                        &ctx,
                        egui::RawInput {
                            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(400.0, 600.0))),
                            ..Default::default()
                        },
                        |ui| {
                            ui.set_width(width);
                            scope(ui, |ui| {
                                message_rect = status_line(ui, message, tone).rect;
                                assert_eq!(ui.style().wrap_mode, Some(egui::TextWrapMode::Truncate), "ordinary controls keep their style");
                                row(ui, "Radius", |ui| {
                                    ui.label("10 mm");
                                });
                            });
                        },
                    );
                    let text = crate::test_support::text_shapes(&output).find(|text| text.galley.text() == message).unwrap();
                    assert!(!text.galley.elided, "width={width}, font={font_label}");
                    if width == 160.0 {
                        assert!(text.galley.rows.len() > 1, "a narrow form must wrap");
                    }
                    assert!(text.galley.job.sections.iter().all(|section| section.format.color == ink));
                    assert!(message_rect.width() <= width + 0.5);
                    let next = registry::rect_of("dialog:row:Radius").unwrap();
                    assert!((message_rect.left() - next.left()).abs() < 0.5, "use both form columns");
                    assert!(next.top() >= message_rect.bottom(), "the next row must follow all lines");
                    let painted = text.galley.rect.translate(text.pos.to_vec2());
                    assert!(message_rect.expand(0.5).contains_rect(painted), "reserve the painted height");
                    let clip = output
                        .shapes
                        .iter()
                        .find(|shape| matches!(&shape.shape, egui::Shape::Text(t) if t.galley.text() == message))
                        .unwrap()
                        .clip_rect;
                    assert!(clip.contains_rect(painted), "every line is visible");
                }
            }
        }
    }
    solidcraft_theme::set_dark(previous_dark);
}

#[test]
fn shared_picture_choices_wrap_inside_the_row_and_reserve_their_height() {
    let choices = [
        PictureChoice { key: "first", label: "First", figure: |_, _| {} },
        PictureChoice { key: "second", label: "Second", figure: |_, _| {} },
        PictureChoice { key: "third", label: "Third", figure: |_, _| {} },
    ];
    for dark in [false, true] {
        let _theme = solidcraft_theme::scoped_tokens(if dark { Tokens::dark() } else { Tokens::light() });
        for width in [120.0, 260.0, 600.0] {
            for sized in [false, true] {
                let ctx = crate::test_support::context();
                crate::test_support::raw_frame(
                    &ctx,
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 1000.0))),
                        ..Default::default()
                    },
                    |ui| {
                        ui.set_width(width);
                        scope(ui, |ui| {
                            let picked = if sized {
                                settings_picture_choices_sized(
                                    ui,
                                    "shared",
                                    "Choices",
                                    &choices,
                                    usize::MAX,
                                    true,
                                    PictureChoiceSize { width: 110.0, aspect: 1.0, caption: false },
                                )
                            } else {
                                settings_picture_choices(ui, "shared", "Choices", &choices, usize::MAX, true)
                            };
                            assert_eq!(picked, None, "drawing does not change an unknown selection");
                            let row_rect = registry::rect_of("dialog:row:Choices").unwrap();
                            for choice in &choices {
                                let rect = registry::rect_of(&format!("prefs:shared:{}", choice.key)).unwrap();
                                assert!(row_rect.expand(0.5).contains_rect(rect), "width={width}, sized={sized}: {rect:?} outside {row_rect:?}");
                            }
                            let first = registry::rect_of("prefs:shared:first").unwrap();
                            let last = registry::rect_of("prefs:shared:third").unwrap();
                            assert_eq!(last.top() > first.top(), width < 600.0);
                            let next = ui.label("Next").rect;
                            assert!(next.top() >= last.bottom());
                        });
                    },
                );
            }
        }
    }
}

#[test]
fn shared_picture_choices_return_clicks_and_respect_both_disabled_states() {
    use std::cell::Cell;
    let choices =
        [PictureChoice { key: "first", label: "First", figure: |_, _| {} }, PictureChoice { key: "second", label: "Second", figure: |_, _| {} }];
    for (enabled, parent_enabled) in [(true, true), (false, true), (true, false)] {
        let ctx = crate::test_support::context();
        ctx.enable_accesskit();
        let picked = Cell::new(None);
        let draw = |ui: &mut Ui| {
            ui.add_enabled_ui(parent_enabled, |ui| {
                picked.set(settings_picture_choices(ui, "shared", "Choices", &choices, 0, enabled));
            });
        };
        frame(&ctx, vec![], draw);
        let at = registry::handle_at("prefs:shared:second").unwrap();
        frame(&ctx, pointer(at, true), draw);
        frame(&ctx, pointer(at, false), draw);
        assert_eq!(picked.get(), (enabled && parent_enabled).then_some(1));
        picked.set(None);
        frame(&ctx, key(egui::Key::Tab), draw);
        frame(&ctx, key(egui::Key::Space), draw);
        if !enabled || !parent_enabled {
            assert_eq!(picked.get(), None);
        }
    }
}

/// #11434: an arrow moves by the cards that fit, not by one, and the last page ends on the last card.
#[test]
fn layout_picture_choices_wrap_inside_the_indexed_row_and_keep_real_targets() {
    let previous = solidcraft_theme::is_dark();
    for dark in [false, true] {
        solidcraft_theme::set_dark(dark);
        for width in [140.0, 280.0, 646.0] {
            let ctx = crate::test_support::context();
            let options = [
                PictureChoice { key: "origin", label: "Origin", figure: |p, r| crate::preferences_figures::paint_orbit(p, r, 0) },
                PictureChoice { key: "centre", label: "Centre", figure: |p, r| crate::preferences_figures::paint_orbit(p, r, 1) },
                PictureChoice { key: "cursor", label: "Cursor", figure: |p, r| crate::preferences_figures::paint_orbit(p, r, 2) },
                PictureChoice { key: "z_up", label: "Z up", figure: |p, r| crate::preferences_figures::paint_orientation(p, r, false) },
            ];
            frame(&ctx, vec![], |ui| {
                ui.set_width(width);
                settings_picture_choices(ui, "geometry_cards", "Example", &options, 2, true);
            });
            let row = registry::rect_of("dialog:row:Example").unwrap();
            for option in &options {
                let rect = registry::rect_of(&format!("prefs:geometry_cards:{}", option.key)).unwrap();
                assert!(row.expand(0.5).contains_rect(rect), "{width}: {rect:?} outside {row:?}");
                assert!(rect.contains(registry::handle_at(&format!("dialog:Example:{}", option.label)).unwrap()));
            }
            let at = registry::handle_at("prefs:geometry_cards:centre").unwrap();
            for down in [true, false] {
                frame(&ctx, pointer(at, down), |ui| {
                    ui.set_width(width);
                    let picked = settings_picture_choices(ui, "geometry_cards", "Example", &options, 2, true);
                    if !down {
                        assert_eq!(picked, Some(1), "the real card selects its option");
                    }
                });
            }
        }
    }
    solidcraft_theme::set_dark(previous);
}

#[test]
fn a_narrow_tree_row_keeps_the_instance_number_of_a_long_part_name() {
    let ctx = context();
    let shown = |width, keep_name_end: Option<(&str, &str)>, label: &str| {
        let out = frame_output(&ctx, vec![], |ui| {
            ui.set_width(width);
            let row = Row {
                depth: 1,
                fold: Some(false),
                eye: Some(true),
                radio: Some(false),
                icon: "component",
                name: true,
                label,
                keep_name_end,
                ..Default::default()
            };
            tree_row(ui, ui.scope_id().with("placement"), &row);
        });
        // The galley keeps the whole label even when its painted row ends in an ellipsis.
        text_shapes(&out).find_map(|t| t.galley.rows.first().map(|row| row.text())).unwrap()
    };
    for number in [1, 2, 12] {
        let end = format!("1/2-13 UNC x 2:{number}");
        let name = format!("Hex Cap Screw {end}");
        let label = format!("{name} [1/2-13 UNC×2 in]");
        let narrow = shown(210.0, Some((&name, &end)), &label);
        assert!(narrow.ends_with(&format!(":{number}")), "{narrow}");
        assert!(shown(210.0, None, &label).ends_with('…'));
    }
    for length in [20, 30, 35] {
        let end = format!("M6x{length}:1");
        let name = format!("SHCS {end}");
        let label = format!("{name} [M6×{length}]");
        let keep = Some((name.as_str(), end.as_str()));
        let narrow = shown(173.0, keep, &label);
        assert!(narrow.ends_with(&end), "{narrow}");
        assert_eq!(shown(280.0, keep, &label), label);
        // When just the bracketed size is clipped, keep the same text as any other row.
        assert_eq!(shown(225.0, keep, &label), shown(225.0, None, &label));
    }
}

#[test]
fn row_label_tooltips_override_full_label_text_only_inside_their_scope() {
    let label = "A long parameter label that must elide";
    let tip = "What this parameter controls";
    let ctx = crate::test_support::context();
    ctx.global_style_mut(|style| style.interaction.tooltip_delay = 0.0);
    let draw = |ui: &mut Ui| {
        with_row_label_tooltip(ui, tip, |ui| row(ui, label, |ui| ui.label("Value")));
        row(ui, "Radius", |ui| ui.label("Value"));
    };
    let paint = |events| {
        raw_frame(
            &ctx,
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(320.0, 400.0))),
                time: Some(ctx.cumulative_frame_nr() as f64 / 15.0),
                focused: true,
                events,
                ..Default::default()
            },
            |ui| {
                ui.set_width(280.0);
                scope(ui, draw);
            },
        )
    };
    for _ in 0..3 {
        paint(vec![]);
    }
    for (name, expected) in [(label, tip), ("Radius", "Radius")] {
        let output = paint(vec![egui::Event::PointerGone]);
        let text = text_shapes(&output).find(|text| text.galley.text() == name).expect("painted row label");
        let at = text.pos + text.galley.size() / 2.0;
        paint(vec![egui::Event::PointerMoved(at)]);
        for _ in 0..3 {
            paint(vec![]);
        }
        let output = paint(vec![]);
        let count = text_shapes(&output).filter(|text| text.galley.text() == expected).count();
        assert_eq!(count, if name == "Radius" { 2 } else { 1 }, "{name}: only the intended tooltip is painted");
    }
}

/// 2026-12-23: a label that drags its value covers the words under it, so no hover explanation
/// showed on any number box's row, and boxes and check boxes had none at all.
#[test]
fn a_row_tooltip_shows_over_its_label_picture_box_and_check_box() {
    let tip = "What this value controls";
    let own = "Put the shop's value back";
    let ctx = crate::test_support::context();
    ctx.global_style_mut(|style| style.interaction.tooltip_delay = 0.0);
    let (mut value, mut marked, mut on) = ("20 mm".to_owned(), "5 mm".to_owned(), false);
    let mut paint = |events| {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(320.0, 400.0))),
            time: Some(ctx.cumulative_frame_nr() as f64 / 15.0),
            focused: true,
            events,
            ..Default::default()
        };
        raw_frame(&ctx, input, |ui| {
            ui.set_width(280.0);
            scope(ui, |ui| {
                with_label_icons(
                    ui,
                    |_| Some("delete"),
                    |ui| {
                        with_row_label_tooltip(ui, tip, |ui| expr_row(ui, "Radius", &mut value));
                        with_row_label_tooltip(ui, tip, |ui| checkbox(ui, "Ramp", &mut on));
                        let mark = RowMark { icon: "delete", tip: own, button: true };
                        with_row_label_tooltip(ui, tip, |ui| marked_expr_row(ui, "Depth", &mut marked, "", Some(mark)));
                    },
                );
            });
        })
    };
    for _ in 0..3 {
        paint(vec![]);
    }
    let rect = |name: &str| registry::rect_of(name).unwrap_or_else(|| panic!("{name}"));
    let label = rect("dialog:label:Radius");
    let field = rect("dialog:control:Radius").center();
    let check = registry::rects("dialog:widget:").into_iter().map(|(_, r)| r).find(|r| r.top() > label.bottom()).expect("check box");
    let places = [
        ("label", label.center(), tip),
        ("picture", label.left_center() + egui::vec2(4.0, 0.0), tip),
        ("box", field, tip),
        ("check box", check.center(), tip),
        ("a scrubbed label beside a mark", rect("dialog:label:Depth").center(), tip),
        ("the mark's own", rect("dialog:mark:Depth").center(), own),
    ];
    let mut shown = |at: egui::Pos2| {
        paint(vec![egui::Event::PointerGone]);
        paint(vec![egui::Event::PointerMoved(at)]);
        for _ in 0..4 {
            paint(vec![]);
        }
        let output = paint(vec![]);
        text_shapes(&output).map(|text| text.galley.text().to_owned()).filter(|text| text == tip || text == own).collect::<Vec<_>>()
    };
    for (name, at, expected) in places {
        assert_eq!(shown(at), [expected], "over the {name}");
    }
    // Typing in the box: nothing over what is typed.
    let button = |pressed| egui::Event::PointerButton { pos: field, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
    paint(vec![egui::Event::PointerMoved(field), button(true)]);
    paint(vec![button(false)]);
    for step in 0..6 {
        let output = paint(vec![egui::Event::PointerMoved(field + egui::vec2((step % 2) as f32, 0.0))]);
        assert!(!text_shapes(&output).any(|text| text.galley.text() == tip), "over the box being typed in");
    }
    for _ in 0..4 {
        paint(vec![]);
    }
    assert!(!text_shapes(&paint(vec![])).any(|text| text.galley.text() == tip), "over the box being typed in, the pointer still");
}

#[test]
fn row_height_and_label_column_are_fixed_for_long_labels_and_expressions() {
    let ctx = crate::test_support::context();
    let mut value = "width / 2 + 10 mm".to_string();
    for _ in 0..3 {
        frame(&ctx, vec![], |ui| {
            row(ui, "A long parameter label that must elide", |ui| {
                field(ui, &mut value);
            });
            row(ui, "Radius", |ui| {
                field(ui, &mut value);
            });
        });
    }
    let first = registry::rect_of("dialog:row:A long parameter label that must elide").unwrap();
    let second = registry::rect_of("dialog:row:Radius").unwrap();
    let label = registry::rect_of("dialog:label:Radius").unwrap();
    let control = registry::rect_of("dialog:control:Radius").unwrap();
    assert_eq!(first.height(), Tokens::get().control_height);
    assert_eq!(second.height(), Tokens::get().control_height);
    // The design's grid: 28 pt controls with a 5 pt row gap and a 70 pt label column (wider only for long labels).
    assert!(
        (second.top() - first.bottom() - Tokens::get().form_gap_y).abs() < 0.01,
        "Plex Mono fields must retain the row gap: {first:?}, {second:?}"
    );
    // The long label widens the column for every row, up to 1.6 times the design's width.
    assert_eq!(label.width(), Tokens::get().form_label_width * 1.6);
    assert_eq!(registry::rect_of("dialog:label:A long parameter label that must elide").unwrap().width(), label.width());
    assert!(control.left() > label.right());
    assert!(second.contains_rect(control));
    assert_eq!(value, "width / 2 + 10 mm");
}

/// A read-only value too long for one line wraps and its row grows to hold every line, instead
/// of the fixed 28 pt row clipping the lines below the first (Redefine Sketch Plane's "Current
/// plane"); a short value keeps the ordinary row height.
#[test]
fn value_row_wraps_a_long_value_and_grows_to_hold_it() {
    let ctx = crate::test_support::context();
    let long = "A construction plane with a long name, offset from the XY plane and seen from its other side";
    for _ in 0..3 {
        frame(&ctx, vec![], |ui| {
            value_row(ui, "Current plane", long);
            value_row(ui, "Short", "XY");
        });
    }
    let t = Tokens::get();
    let grown = registry::rect_of("dialog:row:Current plane").unwrap();
    let control = registry::rect_of("dialog:control:Current plane").unwrap();
    let short = registry::rect_of("dialog:row:Short").unwrap();
    assert_eq!(short.height(), t.control_height);
    assert!(grown.height() > t.control_height, "the long value's row grows: {grown:?}");
    let lines = ctx.fonts_mut(|f| f.layout(long.to_owned(), egui::FontId::proportional(t.font_label), t.form_ink, control.width())).size().y;
    assert!(lines > t.font_label * 1.5, "the value takes several lines: {lines}");
    assert!(control.height() >= lines, "every line fits the control column: {control:?}, {lines}");
    assert!(short.top() >= grown.bottom(), "the next row starts below the grown one: {grown:?}, {short:?}");
}

#[test]
fn section_toggles_persist_per_dialog() {
    let ctx = crate::test_support::context();
    let mut a = 0;
    let mut b = 0;
    let mut draw = |ui: &mut Ui| {
        ui.push_id("fillet", |ui| {
            section(ui, "opts", "Options", false, |_| a += 1);
        });
        ui.push_id("hole", |ui| {
            section(ui, "opts", "Hole options", false, |_| b += 1);
        });
    };
    frame(&ctx, vec![], &mut draw);
    let pos = registry::handle_at("dialog:section:Options").unwrap();
    frame(&ctx, pointer(pos, true), &mut draw);
    frame(&ctx, pointer(pos, false), &mut draw);
    frame(&ctx, vec![], &mut draw);
    assert!(a >= 2);
    assert_eq!(b, 0);
    let before = a;
    frame(&ctx, pointer(pos, true), |ui| {
        ui.push_id("fillet", |ui| {
            section(ui, "opts", "Options", false, |_| a += 1);
        });
    });
    frame(&ctx, pointer(pos, false), |ui| {
        ui.push_id("fillet", |ui| {
            section(ui, "opts", "Options", false, |_| a += 1);
        });
    });
    assert_eq!(a, before + 1);
}

#[test]
fn short_labels_keep_the_designs_label_column_and_long_ones_widen_it_for_every_row() {
    fn widths(labels: [&str; 2]) -> (f32, f32) {
        let ctx = crate::test_support::context();
        let mut value = String::new();
        for _ in 0..3 {
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                ui.set_width(300.0);
                scope(ui, |ui| {
                    for label in labels {
                        row(ui, label, |ui| {
                            field(ui, &mut value);
                        });
                    }
                });
            });
            output.textures_delta.clear();
        }
        (
            registry::rect_of(&format!("dialog:label:{}", labels[0])).unwrap().width(),
            registry::rect_of(&format!("dialog:label:{}", labels[1])).unwrap().width(),
        )
    }
    let t = Tokens::get();
    let (a, b) = widths(["Edges", "Radius"]);
    assert_eq!((a, b), (t.form_label_width, t.form_label_width));
    let (a, b) = widths(["Edges", "Counterbore depth"]);
    assert_eq!(a, b, "one column per form");
    assert!(a > t.form_label_width && a <= t.form_label_width * 1.6, "{a}");
}

/// #32529: a form whose widest label comes below shorter ones (Move's X Distance under Object,
/// Selection and Move Type, in a wide font) lines its rows up on the very frame it opens. The
/// rows above the long label were laid out with the narrower column and drawn so for a frame,
/// their boxes wider than the rest. A settled form takes one pass a frame again.
#[test]
fn a_new_form_lines_its_rows_up_on_its_first_frame() {
    let ctx = crate::test_support::context();
    let labels = ["Object", "Selection", "Counterbore depth", "Radius"];
    let mut value = String::new();
    let mut frame_once = || {
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            ui.set_width(300.0);
            scope(ui, |ui| {
                for label in labels {
                    row(ui, label, |ui| {
                        field(ui, &mut value);
                    });
                }
            });
        });
        output.textures_delta.clear();
    };
    frame_once();
    let column = |label: &str| registry::rect_of(&format!("dialog:label:{label}")).unwrap().width();
    let control = |label: &str| registry::rect_of(&format!("dialog:control:{label}")).unwrap().left();
    let t = Tokens::get();
    assert!(column("Counterbore depth") > t.form_label_width, "the long label widens the column: {}", column("Counterbore depth"));
    for label in labels {
        assert_eq!(column(label), column("Counterbore depth"), "{label}: one column on the first frame");
        assert_eq!(control(label), control("Counterbore depth"), "{label}: its box starts where the others do");
    }
    let before = ctx.cumulative_pass_nr();
    frame_once();
    assert_eq!(ctx.cumulative_pass_nr() - before, 1, "a settled form is not laid out twice");
}

/// An action row is a button across the control column, lined up with the field rows above it,
/// and says when it is clicked; only then.
#[test]
fn an_action_row_is_a_button_in_the_control_column_that_says_when_it_is_clicked() {
    let ctx = crate::test_support::context();
    let mut width = "20 mm".to_string();
    let mut clicks = Vec::new();
    let mut draw = |ui: &mut Ui| {
        scope(ui, |ui| {
            expr_row(ui, "Width", &mut width);
            clicks.push(action_row(ui, "fit", "Fit to box"));
        });
    };
    frame(&ctx, vec![], &mut draw);
    let field = registry::rect_of("dialog:control:Width").unwrap();
    let action = registry::rect_of("dialog:action:fit").unwrap();
    assert!((action.left() - field.left()).abs() < 0.5, "{action:?} under {field:?}");
    assert!((action.right() - field.right()).abs() < 0.5, "{action:?} under {field:?}");
    assert!((action.height() - row_height()).abs() < 0.5, "{action:?}");
    assert!(action.top() >= field.bottom(), "{action:?} below {field:?}");
    let at = registry::handle_at("dialog:action:fit").unwrap();
    frame(&ctx, pointer(at, true), &mut draw);
    frame(&ctx, pointer(at, false), &mut draw);
    frame(&ctx, vec![], &mut draw);
    assert_eq!(clicks, [false, false, true, false]);
}

/// In a narrow panel an action's words are all there: the button starts nearer to the left, over the
/// empty label column. Short ones stay lined up with the boxes.
#[test]
fn a_long_action_in_a_narrow_panel_keeps_all_its_words() {
    let ctx = crate::test_support::context();
    let mut width = "20 mm".to_string();
    let mut cut = |label: &str| {
        let mut draw = |ui: &mut Ui| {
            ui.set_width(200.0);
            scope(ui, |ui| {
                expr_row(ui, "Break through", &mut width);
                action_row(ui, "fit", label);
            });
        };
        for _ in 0..3 {
            frame(&ctx, vec![], &mut draw);
        }
        let output = crate::test_support::frame_output(&ctx, vec![], &mut draw);
        let text = text_shapes(&output).find(|text| text.galley.text() == label).unwrap_or_else(|| panic!("{label}"));
        let (field, action) = (registry::rect_of("dialog:control:Break through").unwrap(), registry::rect_of("dialog:action:fit").unwrap());
        assert!((action.right() - field.right()).abs() < 0.5 && action.left() >= -0.5, "{action:?} under {field:?}");
        (text.galley.elided, field.left() - action.left())
    };
    assert_eq!(cut("Fit"), (false, 0.0));
    let (elided, further) = cut("Set the cycle to Tap");
    assert!(!elided && further > 10.0, "{elided} {further}");
}

/// A value that can't be typed, beside a box: its unit is there as the boxes have theirs, in line
/// with them, and goes only where it would touch the value.
#[test]
fn a_value_beside_a_box_has_its_unit() {
    let ctx = crate::test_support::context();
    let shown = |width: f32, value: &str| {
        let (mut minute, value) = ("10".to_string(), value.to_owned());
        let mut draw = |ui: &mut Ui| {
            ui.set_width(width);
            scope(ui, |ui| {
                boxes_row(ui, "Feed", &["IPM", "IPR"], |ui, i| match i {
                    0 => drop(expr_row(ui, "Feed a minute", &mut minute)),
                    _ => drop(value_row(ui, "Feed a turn", &value)),
                });
            });
        };
        for _ in 0..3 {
            frame(&ctx, vec![], &mut draw);
        }
        let output = crate::test_support::frame_output(&ctx, vec![], &mut draw);
        let at = |words: &str| {
            let text = text_shapes(&output).find(|text| text.galley.text() == words)?;
            Some(egui::Rect::from_min_size(text.pos, text.galley.size()))
        };
        (at("IPM"), at(&value).expect("the value"), at("IPR"))
    };
    for width in [220.0, 250.0, 300.0, 400.0] {
        let (minute, value, turn) = shown(width, "0.07692");
        let (minute, turn) = (minute.expect("a box's unit"), turn.expect("the value's unit"));
        assert!(turn.left() - value.right() >= 1.9, "{width}: {value:?} {turn:?}");
        assert!((minute.center().y - turn.center().y).abs() < 0.5, "{width}: {minute:?} {turn:?}");
    }
    assert_eq!(shown(220.0, "0.07692307692307").2, None);
}

/// Scrubbing a row's label is pointer-only: a single Tab moves directly from one expression
/// field to the next without stopping on the scrub drag region, and Shift+Tab moves directly back.
#[test]
fn tab_moves_directly_between_adjacent_expr_rows() {
    let ctx = crate::test_support::context();
    let mut distance = "10 mm".to_string();
    let mut distance2 = "20 mm".to_string();
    let ids = std::cell::Cell::new((None, None));
    let mut draw = |ui: &mut Ui| {
        let egui_ctx = ui.ctx().clone();
        scope(ui, |ui| {
            let (_, fields) = value_fields(&egui_ctx, || {
                expr_row(ui, "Distance", &mut distance);
                expr_row(ui, "Distance 2", &mut distance2);
                false
            });
            if fields.len() == 2 {
                ids.set((Some(fields[0].0), Some(fields[1].0)));
            }
        });
    };
    frame(&ctx, vec![], &mut draw);
    let (first, second) = (ids.get().0.expect("first editor id"), ids.get().1.expect("second editor id"));
    ctx.memory_mut(|m| m.request_focus(first));
    frame(&ctx, vec![], &mut draw);
    assert_eq!(ctx.memory(|m| m.focused()), Some(first));

    // One Tab lands directly on Distance 2, never on its scrub label.
    frame(&ctx, key(egui::Key::Tab), &mut draw);
    assert_eq!(ctx.memory(|m| m.focused()), Some(second), "Tab should move directly to Distance 2");

    // One Shift+Tab moves directly back to Distance (egui applies FocusDirection::Previous on the next pass).
    let shift_tab =
        vec![egui::Event::Key { key: egui::Key::Tab, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::SHIFT }];
    frame(&ctx, shift_tab, &mut draw);
    frame(&ctx, vec![], &mut draw);
    assert_eq!(ctx.memory(|m| m.focused()), Some(first), "Shift+Tab should move directly back to Distance");
}

#[test]
fn elided_list_row_shows_full_text_on_hover() {
    let ctx = crate::test_support::context();
    let label = "OuterHousingAssemblyBracket · face 14";
    let input = |time: f64, events: Vec<egui::Event>| egui::RawInput {
        time: Some(time),
        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(600.0, 400.0))),
        events,
        ..Default::default()
    };
    let draw = |ui: &mut Ui| {
        ui.set_max_width(140.0);
        let _ = list_row(ui, "Component 1:0", label);
    };
    let initial = crate::test_support::raw_frame(&ctx, input(0.0, vec![]), draw);
    assert!(
        crate::test_support::text_shapes(&initial).any(|t| t.galley.text() == label && t.galley.elided),
        "long picked-item row should be elided at 140 pt"
    );
    let rect = registry::rect_of("dialog:list:Component 1:0").expect("list row rect");
    let hover = egui::pos2(rect.left() + 16.0, rect.center().y);
    let mut output = crate::test_support::raw_frame(&ctx, input(0.1, vec![egui::Event::PointerMoved(hover)]), draw);
    for step in 1..=4 {
        output = crate::test_support::raw_frame(&ctx, input(0.1 + step as f64 * 0.25, vec![]), draw);
    }
    assert!(
        crate::test_support::text_shapes(&output).any(|t| t.galley.text() == label && !t.galley.elided),
        "hovering an elided list row must show its full untruncated label"
    );
}

/// #9083: a theme name too long for its card (an imported theme can be named anything) is cut
/// with an ellipsis on the card, and hovering the card shows the whole name.
#[test]
fn a_theme_name_cut_on_its_card_shows_whole_on_hover() {
    let ctx = crate::test_support::context();
    ctx.global_style_mut(|style| style.interaction.tooltip_delay = 0.0);
    let name = "Gruvbox Dark Hard with Extra Contrast";
    let mut card = egui::Rect::NOTHING;
    let (mut on_card, mut on_hover) = (None, false);
    for frame in 0..6 {
        let mut input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0))),
            time: Some(frame as f64),
            ..Default::default()
        };
        if frame > 1 {
            input.events.push(egui::Event::PointerMoved(card.center()));
        }
        let output = raw_frame(&ctx, input, |ui| {
            card = theme_card(
                ui,
                &ThemeCard {
                    name,
                    note: "Imported file",
                    options: None,
                    sample: ThemeSample::from_tokens(&Tokens::light()),
                    selected: false,
                    dark: false,
                    high: false,
                    day: false,
                    night: false,
                },
                Tokens::get().space_24 * 5.0 - Tokens::get().space_2,
            )
            .rect;
        });
        for text in text_shapes(&output).filter(|text| text.galley.job.text == name) {
            let rows: Vec<_> = text.galley.rows.iter().map(|row| row.text()).collect();
            if card.contains(text.pos) {
                on_card = Some(rows);
            } else if rows.concat().replace(char::is_whitespace, "") == name.replace(char::is_whitespace, "") {
                on_hover = true;
            }
        }
    }
    let on_card = on_card.expect("the name is painted on the card");
    assert!(on_card.len() == 1 && on_card[0].ends_with('…'), "cut on the card: {on_card:?}");
    assert!(on_hover, "the whole name shows on hover");
}

#[test]
fn list_row_with_detail_wraps_narrow_and_stays_single_line_when_wide() {
    let ctx = crate::test_support::context();
    let t = Tokens::get();
    let input = |time: f64, events: Vec<egui::Event>| egui::RawInput {
        time: Some(time),
        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(600.0, 400.0))),
        events,
        ..Default::default()
    };

    // Wide enough: renders "Pattern 1 · Feature (3 bodies)" on a single standard row.
    let wide = crate::test_support::raw_frame(&ctx, input(0.0, vec![]), |ui| {
        ui.set_max_width(320.0);
        let _ = list_row_with_detail(ui, "WideRow:0", "Pattern 1", "Feature (3 bodies)", t.form_ink);
    });
    let wide_rect = registry::rect_of("dialog:list:WideRow:0").expect("wide row rect");
    assert!((wide_rect.height() - row_height()).abs() < 1e-3, "wide row should stay single-line: {wide_rect:?}");
    assert!(
        crate::test_support::text_shapes(&wide).any(|s| s.galley.text() == "Pattern 1 · Feature (3 bodies)" && !s.galley.elided),
        "wide row should paint combined text on one line"
    );

    // Narrow: breaks detail onto an indented continuation line and shows the full text on hover.
    let draw_narrow = |ui: &mut Ui| {
        ui.set_max_width(140.0);
        let _ = list_row_with_detail(ui, "NarrowRow:0", "Pattern 1", "Feature (3 bodies)", t.warning);
    };
    let narrow = crate::test_support::raw_frame(&ctx, input(0.0, vec![]), draw_narrow);
    let narrow_rect = registry::rect_of("dialog:list:NarrowRow:0").expect("narrow row rect");
    assert!(narrow_rect.height() > row_height(), "narrow detail row should wrap onto two lines: {narrow_rect:?}");
    assert!(crate::test_support::text_shapes(&narrow).any(|s| s.galley.text() == "Pattern 1"));
    assert!(crate::test_support::text_shapes(&narrow).any(|s| s.galley.text() == "Feature (3 bodies)"));

    let hover = egui::pos2(narrow_rect.left() + 16.0, narrow_rect.center().y);
    let mut hovered = crate::test_support::raw_frame(&ctx, input(0.1, vec![egui::Event::PointerMoved(hover)]), draw_narrow);
    for step in 1..=4 {
        hovered = crate::test_support::raw_frame(&ctx, input(0.1 + step as f64 * 0.25, vec![]), draw_narrow);
    }
    assert!(
        crate::test_support::text_shapes(&hovered).any(|s| s.galley.text() == "Pattern 1 · Feature (3 bodies)"),
        "hovering wrapped detail row should show full combined text"
    );

    // Plain `list_row_inked` does not sniff text and always keeps a single elided row.
    let plain = crate::test_support::raw_frame(&ctx, input(2.0, vec![]), |ui| {
        ui.set_max_width(140.0);
        let _ = list_row_inked(ui, "PlainRow:0", "Pattern 1 · Feature (3 bodies)", t.form_ink);
    });
    let plain_rect = registry::rect_of("dialog:list:PlainRow:0").expect("plain row rect");
    assert!((plain_rect.height() - row_height()).abs() < 1e-3, "list_row_inked must remain single-line");
    assert!(
        crate::test_support::text_shapes(&plain).any(|s| s.galley.text() == "Pattern 1 · Feature (3 bodies)" && s.galley.elided),
        "list_row_inked must elide without string-sniffing"
    );
}

/// A box keeps the cursor and what is typed while lines come and go above it, also when another
/// row has its label.
#[test]
fn a_steady_rows_box_keeps_the_cursor_when_a_line_above_it_comes_and_goes() {
    let ctx = crate::test_support::context();
    let mut typed = [String::from("a"), String::from("b"), String::from("c")];
    let mut name = String::from("OP10");
    let mut frame = |lines: usize, events: Vec<egui::Event>| {
        let mut ids = Vec::new();
        crate::test_support::raw_frame(&ctx, egui::RawInput { events, ..Default::default() }, |ui| {
            ids.clear();
            with_steady_rows(ui, |ui| {
                for _ in 0..lines {
                    text(ui, "Generating: 38%", Text::Note("steady_line"));
                }
                for (label, value) in ["Stepover", "Stock", "Stock"].into_iter().zip(typed.iter_mut()) {
                    ids.push(row(ui, label, |ui| ui.add(egui::TextEdit::singleline(value)).id));
                }
                // A box with no label beside it, as a form's name.
                ids.push(named_control(ui, "Name", |ui| ui.add(egui::TextEdit::singleline(&mut name)).id));
            });
        });
        (ids, typed.clone())
    };
    let (ids, _) = frame(0, vec![]);
    assert!(ids[0] != ids[1] && ids[1] != ids[2], "{ids:?}");
    ctx.memory_mut(|m| m.request_focus(ids[2]));
    frame(0, vec![]);
    for lines in [1, 0, 3, 1] {
        let (now, _) = frame(lines, vec![egui::Event::Text("5".into())]);
        assert_eq!(now, ids, "with {lines} lines above");
        assert_eq!(ctx.memory(|m| m.focused()), Some(ids[2]), "with {lines} lines above");
    }
    let (_, typed) = frame(0, vec![]);
    assert_eq!(typed[2].matches('5').count(), 4, "{typed:?}");
    assert_eq!(&typed[..2], ["a", "b"]);
}

/// Measured rows moved from under a form's picture to beside it, and back, keep the cursor in the
/// box being typed in.
#[test]
fn measured_rows_keep_the_cursor_when_the_picture_moves() {
    let ctx = crate::test_support::context();
    let mut typed = [String::from("a"), String::from("b")];
    let mut frame = |beside: bool, events: Vec<egui::Event>| {
        crate::test_support::raw_frame(&ctx, egui::RawInput { events, ..Default::default() }, |ui| {
            with_steady_rows(ui, |ui| {
                let key = ui.scope_id().with("rows");
                let mut rows = |ui: &mut egui::Ui| {
                    with_rows_measured(ui, key, |ui| {
                        for (label, value) in ["Passes", "Pitch"].into_iter().zip(typed.iter_mut()) {
                            row(ui, label, |ui| field(ui, value));
                        }
                    })
                };
                if beside {
                    let area = ui.available_rect_before_wrap().with_min_x(120.0);
                    ui.scope_builder(egui::UiBuilder::new().max_rect(area), rows);
                } else {
                    ui.allocate_exact_size(egui::vec2(120.0, 80.0), egui::Sense::hover());
                    rows(ui);
                }
            });
        });
        typed.clone()
    };
    let tab = |pressed| egui::Event::Key { key: egui::Key::Tab, physical_key: None, pressed, repeat: false, modifiers: egui::Modifiers::NONE };
    frame(true, vec![]);
    frame(true, vec![tab(true), tab(false)]);
    frame(true, vec![]);
    let at = ctx.memory(|m| m.focused()).expect("a box has the cursor");
    for beside in [false, true, true, false] {
        frame(beside, vec![egui::Event::Text("5".into())]);
        assert_eq!(ctx.memory(|m| m.focused()), Some(at), "picture beside the rows: {beside}");
    }
    let typed = frame(true, vec![]);
    assert_eq!(typed.concat().matches('5').count(), 4, "{typed:?}");
}

/// A mark that arrives beside a box while it is typed in leaves the cursor in the box.
#[test]
fn a_box_keeps_the_cursor_when_its_mark_arrives() {
    let ctx = crate::test_support::context();
    let mut value = String::from("1200");
    let mut frame = |mark: Option<bool>, events: Vec<egui::Event>| {
        crate::test_support::raw_frame(&ctx, egui::RawInput { events, ..Default::default() }, |ui| {
            let mark = mark.map(|button| RowMark { icon: "library", tip: "From the table", button });
            marked_expr_row(ui, "Spindle", &mut value, "", mark);
        });
        value.clone()
    };
    frame(None, vec![]);
    let tab = |pressed| egui::Event::Key { key: egui::Key::Tab, physical_key: None, pressed, repeat: false, modifiers: egui::Modifiers::NONE };
    frame(None, vec![tab(true), tab(false)]);
    frame(None, vec![]);
    let at = ctx.memory(|m| m.focused()).expect("the box has the cursor");
    for mark in [Some(false), Some(true), None, Some(true)] {
        let now = frame(mark, vec![egui::Event::Text("5".into())]);
        assert_eq!(ctx.memory(|m| m.focused()), Some(at), "{now}");
    }
    assert_eq!(frame(None, vec![]).matches('5').count(), 4);
}

/// A view turned or moved with the left or middle button held asks no row for its entries: only
/// the right button does, held and let go.
#[test]
fn only_the_right_button_asks_a_row_for_its_entries() {
    use egui::{Event, Modifiers, PointerButton};
    for (button, wanted) in [(PointerButton::Primary, false), (PointerButton::Middle, false), (PointerButton::Secondary, true)] {
        let ctx = egui::Context::default();
        let frame = |events: Vec<Event>| {
            let mut asked = false;
            let mut out = ctx.run_ui(egui::RawInput { events, ..Default::default() }, |ui| asked = crate::row_menu_wanted(ui.ctx()));
            out.textures_delta.clear();
            asked
        };
        let pos = egui::pos2(50.0, 50.0);
        let press = |pressed| Event::PointerButton { pos, button, pressed, modifiers: Modifiers::NONE };
        assert!(!frame(vec![Event::PointerMoved(pos)]));
        assert_eq!(frame(vec![press(true)]), wanted, "{button:?} down");
        assert_eq!(frame(vec![Event::PointerMoved(pos + egui::vec2(30.0, 0.0))]), wanted, "{button:?} held");
        assert_eq!(frame(vec![press(false)]), wanted, "{button:?} let go");
        assert!(!frame(vec![]));
    }
}

/// A right-click opens a form row's own entries on its name as well as in its box, whether the
/// name is beside the box or over it, and picking one says so.
#[test]
fn a_right_click_on_a_rows_name_or_box_opens_its_menu() {
    use egui::{Event, Modifiers, PointerButton};
    for above in [false, true] {
        for on_name in [true, false] {
            let ctx = egui::Context::default();
            let mut text = "0.5".to_string();
            let mut time = 0.0;
            let mut frame = |events: Vec<Event>| {
                time += 0.05;
                let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(420.0, 400.0));
                let input = egui::RawInput { screen_rect: Some(screen), time: Some(time), events, ..Default::default() };
                let mut out = None;
                ctx.run_ui(input, |ui| {
                    // Made only when wanted, as the forms do.
                    let items = if crate::row_menu_wanted(ui.ctx()) { vec![crate::Item::action("mine", "Mine", "star")] } else { Vec::new() };
                    let row = |ui: &mut egui::Ui| {
                        crate::with_row_menu(ui, egui::Id::unique("row_under_test"), items, |ui| expr_row(ui, "Stock", &mut text))
                    };
                    out = Some(if above { with_labels_above(ui, row) } else { row(ui) });
                })
                .textures_delta
                .clear();
                let row = out.expect("the row");
                (row.rect, row.text_box.expect("its box"), row.picked.map(|i| i.id), crate::Menu::any_open(&ctx))
            };
            let (row, text_box, ..) = frame(vec![]);
            frame(vec![]);
            let name = if above { egui::pos2(row.left() + 20.0, row.top() + 6.0) } else { egui::pos2(row.left() + 20.0, row.center().y) };
            let at = if on_name { name } else { text_box.center() };
            assert_eq!(text_box.contains(at), !on_name);
            let press = |pressed| Event::PointerButton { pos: at, button: PointerButton::Secondary, pressed, modifiers: Modifiers::NONE };
            frame(vec![Event::PointerMoved(at)]);
            frame(vec![press(true)]);
            frame(vec![press(false)]);
            frame(vec![]);
            assert!(frame(vec![]).3, "the menu stays open: name over the box {above}, on the name {on_name}");
            let key = |key, pressed| Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: Modifiers::NONE };
            let mut picked = frame(vec![key(egui::Key::ArrowDown, true), key(egui::Key::ArrowDown, false)]).2;
            picked = picked.or(frame(vec![key(egui::Key::Enter, true), key(egui::Key::Enter, false)]).2);
            picked = picked.or(frame(vec![]).2);
            assert_eq!(picked.as_deref(), Some("mine"), "name over the box {above}, on the name {on_name}");
        }
    }
}

/// On a touch screen a finger held still on a row's name opens the row's entries, with the finger
/// down and after it lifts. A tap or a finger that moves away opens nothing.
#[test]
fn a_held_touch_on_a_rows_name_opens_its_menu() {
    use egui::{Event, Modifiers, PointerButton, TouchPhase};
    // (seconds held, how far the finger moves, whether the menu opens)
    for (held, dx, opens) in [(1.2, 0.0, true), (1.2, 3.0, true), (0.3, 0.0, false), (1.2, 40.0, false)] {
        let ctx = egui::Context::default();
        let mut text = "0.5".to_string();
        let mut time = 0.0;
        let mut frame = |events: Vec<Event>| {
            time += 0.05;
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(420.0, 400.0));
            let mut row = None;
            ctx.run_ui(egui::RawInput { screen_rect: Some(screen), time: Some(time), events, ..Default::default() }, |ui| {
                let items = if crate::row_menu_wanted(ui.ctx()) { vec![crate::Item::action("mine", "Mine", "star")] } else { Vec::new() };
                row = Some(crate::with_row_menu(ui, egui::Id::unique("row_under_test"), items, |ui| expr_row(ui, "Stock", &mut text)).rect);
            })
            .textures_delta
            .clear();
            (row.expect("the row"), crate::Menu::any_open(&ctx))
        };
        let (row, _) = frame(vec![]);
        frame(vec![]);
        let from = egui::pos2(row.left() + 20.0, row.center().y);
        let to = from + egui::vec2(dx, 0.0);
        let touch = |phase, pos| Event::Touch { device_id: egui::TouchDeviceId(1), id: egui::TouchId(1), phase, pos, force: None };
        let press = |pos, pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
        frame(vec![touch(TouchPhase::Start, from), Event::PointerMoved(from), press(from, true)]);
        frame(vec![touch(TouchPhase::Move, to), Event::PointerMoved(to)]);
        let mut open = false;
        for _ in 0..(held / 0.05) as usize {
            open = frame(vec![]).1;
        }
        assert_eq!(open, opens, "held {held} s, moved {dx}: finger down");
        frame(vec![touch(TouchPhase::End, to), press(to, false), Event::PointerGone]);
        frame(vec![]);
        assert_eq!(frame(vec![]).1, opens, "held {held} s, moved {dx}: finger up");
    }
}

/// A long line in a strip of one row stays on that row.
#[test]
fn a_short_status_line_takes_one_row() {
    let ctx = context();
    let height = |line: fn(&mut egui::Ui, &str, StatusTone) -> egui::Response| {
        let mut tall = 0.0;
        raw_frame(&ctx, egui::RawInput::default(), |ui| {
            scope(ui, |ui| {
                ui.set_width(150.0);
                tall = line(ui, "Nothing on the riser holds the stock yet. Its place is a guess.", StatusTone::Warning).rect.height();
            })
        });
        tall
    };
    assert!(height(status_line) > height(status_line_short) * 1.8);
}

/// Rows inside `with_labels_above` stack the label over a control as wide as the row, so two fit
/// side by side; outside it nothing changes.
#[test]
fn labels_above_give_the_control_the_rows_whole_width() {
    let ctx = context();
    let control = |above: bool| {
        let (mut width, mut top) = (0.0, 0.0);
        raw_frame(&ctx, egui::RawInput::default(), |ui| {
            scope(ui, |ui| {
                ui.set_width(150.0);
                let start = ui.next_widget_position().y;
                let mut add = |ui: &mut egui::Ui| {
                    row(ui, "Spindle (rpm)", |ui| {
                        (width, top) = (ui.max_rect().width(), ui.max_rect().top() - start);
                    })
                };
                if above { with_labels_above(ui, add) } else { add(ui) }
            })
        });
        (width, top)
    };
    let (beside, over) = (control(false), control(true));
    assert!(over.0 > beside.0 + 20.0 && over.0 >= 149.0, "{beside:?} {over:?}");
    assert!(beside.1.abs() < 0.5 && over.1 > 10.0, "{beside:?} {over:?}");
}

/// Two boxes on one row in a narrow panel: a typed value of up to six characters stays whole beside
/// its unit, and the button that puts the old one back is beside the label, so it takes nothing off
/// the box (home PC, 2026-12-26: 955 rpm read "95"). With room, the row lines up with the others.
#[test]
fn a_typed_value_in_a_narrow_row_of_two_boxes_keeps_its_unit_and_its_width() {
    let ctx = crate::test_support::context();
    let (mut speed, mut surface, mut wide) = ("12000".to_owned(), "0.0029".to_owned(), "1.5 in".to_owned());
    // How far each unit starts from the end of its value.
    let apart = std::cell::RefCell::new(Vec::new());
    let mut paint = |width: f32, button: bool, events: Vec<egui::Event>| {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(500.0, 300.0))),
            time: Some(ctx.cumulative_frame_nr() as f64 / 15.0),
            focused: true,
            events,
            ..Default::default()
        };
        let mut pressed = false;
        let output = raw_frame(&ctx, input, |ui| {
            ui.set_width(width);
            scope(ui, |ui| {
                with_label_icons(
                    ui,
                    |_| Some("delete"),
                    |ui| {
                        expr_row(ui, "Run past the stock", &mut wide);
                        boxes_row(ui, "Speed", &["rpm", "SFM"], |ui, i| {
                            if i == 0 {
                                let mark = RowMark { icon: "delete", tip: "back", button: true };
                                pressed |= marked_expr_row(ui, "Spindle", &mut speed, "", button.then_some(mark)).1;
                            } else {
                                expr_row(ui, "Surface", &mut surface);
                            }
                        });
                    },
                );
            });
        });
        let words: Vec<String> = text_shapes(&output).map(|text| text.galley.text().to_owned()).collect();
        let at = |word: &str| text_shapes(&output).find(|text| text.galley.text() == word).map(|text| text.visual_bounding_rect());
        let pairs = [(at("12000"), at("rpm")), (at("0.0029"), at("SFM"))];
        *apart.borrow_mut() = pairs.iter().filter_map(|(value, unit)| Some(unit.as_ref()?.left() - value.as_ref()?.right())).collect();
        (words, pressed)
    };
    let rect = |name: &str| registry::rect_of(name).unwrap_or_else(|| panic!("{name}"));
    // The panel opens 250 wide: there the button takes the place of the label's picture.
    for width in [285.0, 232.0] {
        let mut boxes = Vec::new();
        for button in [false, true] {
            (0..3).for_each(|_| drop(paint(width, button, vec![])));
            let (words, _) = paint(width, button, vec![]);
            let whole = ["rpm", "SFM", "12000", "0.0029"].iter().all(|w| words.iter().any(|said| said == w));
            assert!(whole, "{width}: {words:?}");
            boxes.push(rect("dialog:control:Spindle"));
            assert!(rect("dialog:control:Surface").right() <= width + 0.5);
        }
        assert_eq!(boxes[0], boxes[1], "the button takes nothing off the box");
        let (mark, label) = (rect("dialog:mark:Spindle"), rect("dialog:label:Speed"));
        if width > 280.0 {
            assert!(mark.right() <= boxes[1].left() && mark.left() >= label.left() + 40.0, "{mark:?} {label:?}");
        } else {
            assert!((mark.center().x - label.left() - Tokens::get().form_icon_size / 2.0).abs() < 1.0, "{mark:?} {label:?}");
        }
        let button = |pressed| egui::Event::PointerButton {
            pos: mark.center(),
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        paint(width, true, vec![egui::Event::PointerMoved(mark.center())]);
        paint(width, true, vec![button(true)]);
        assert!(paint(width, true, vec![button(false)]).1, "it can be pressed there");
    }
    // As wide as the unit just has room, it still stands off the value.
    for width in 200..=300 {
        (0..3).for_each(|_| drop(paint(width as f32, false, vec![])));
        assert!(apart.borrow().iter().all(|gap| *gap >= 3.5), "{width}: a unit touches its value: {:?}", apart.borrow());
    }
    (0..3).for_each(|_| drop(paint(480.0, true, vec![])));
    assert_eq!(rect("dialog:control:Speed").left(), rect("dialog:control:Run past the stock").left());
}

/// The button beside the label once made the form a gap wider: every row under it ran past the panel's edge. In
/// the place of the label's picture it is wider than the picture, and moved them to the left.
#[test]
fn the_rows_under_one_with_its_button_beside_the_label_keep_their_width() {
    let ctx = crate::test_support::context();
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(600.0, 300.0));
    for (width, units) in [232.0, 285.0, 480.0].into_iter().flat_map(|w| [(w, &["IPM"][..]), (w, &["mm/min", "mm/tooth"][..])]) {
        let (mut plunge, mut chip, mut under, mut ends) = ("11.1".to_owned(), "0.0556".to_owned(), "1".to_owned(), Vec::new());
        for button in [false, true] {
            for _ in 0..3 {
                raw_frame(&ctx, egui::RawInput { screen_rect: Some(screen), ..Default::default() }, |ui| {
                    ui.set_width(width);
                    let mut rows = |ui: &mut egui::Ui| {
                        boxes_row(ui, "Plunge", units, |ui, i| {
                            if i > 0 {
                                expr_row(ui, "Chip", &mut chip);
                                return;
                            }
                            let mark = RowMark { icon: "delete", tip: "back", button: true };
                            marked_expr_row(ui, "Plunge feed", &mut plunge, "", button.then_some(mark));
                        });
                        expr_row(ui, "Under", &mut under);
                    };
                    scope(ui, |ui| with_label_icons(ui, |_| Some("delete"), &mut rows));
                });
            }
            let rect = |name: &str| registry::rect_of(name).unwrap_or_else(|| panic!("{name}"));
            let rows = ["dialog:control:Plunge", "dialog:control:Under", "dialog:label:Under"];
            ends.push(rows.map(|row| rect(row).x_range()));
        }
        assert_eq!(ends[0], ends[1], "{width} {units:?}");
    }
}

/// A box too narrow for a value, its own unit and the box's word, if it has one, gives up the value's unit first, and
/// then what is past its fourth decimal, and then the word: what is left of the value is never cut in its unit ("0.393701 i").
#[test]
fn a_long_value_in_a_narrow_box_drops_its_own_unit_and_then_the_boxs_word() {
    let ctx = crate::test_support::context();
    let said = |width: f32, value: &str, one: bool| {
        let (mut from, mut to) = (value.to_owned(), value.to_owned());
        let mut words = Vec::new();
        for _ in 0..3 {
            let input =
                egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(500.0, 300.0))), ..Default::default() };
            let output = raw_frame(&ctx, input, |ui| {
                ui.set_width(width);
                scope(ui, |ui| {
                    with_own_unit(ui, "in", |ui| {
                        if one {
                            expr_row(ui, "Size", &mut from);
                            return;
                        }
                        boxes_row(ui, "Size", &["from", "to"], |ui, i| {
                            expr_row(ui, ["From", "To"][i], if i == 0 { &mut from } else { &mut to });
                        });
                    });
                });
            });
            words = text_shapes(&output).map(|text| text.galley.text().to_owned()).filter(|word| word != "Size").collect();
        }
        words.sort();
        words
    };
    assert_eq!(said(480.0, "0.393701 in", false), ["0.393701 in", "0.393701 in", "from", "to"]);
    // Past the fourth decimal goes before the word does.
    assert_eq!(said(232.0, "0.393701 in", false), ["0.3937", "0.393701", "from", "to"]);
    assert_eq!(said(232.0, "0.5 in", false), ["0.5 in", "0.5 in", "from", "to"]);
    // One box alone in its row the same: whole, or without the unit.
    assert_eq!(said(232.0, "0.275591 in", true), ["0.275591 in"]);
    assert_eq!(said(140.0, "0.275591 in", true), ["0.275591"]);
}

/// The box of a value that comes from a list, with the arrow of its list and a pick button: in a
/// narrow panel it takes room beside its label, and with room it lines up with the others.
#[test]
fn a_value_with_a_list_and_a_button_keeps_its_unit_in_a_narrow_row() {
    let ctx = crate::test_support::context();
    let (mut top, mut other) = ("0.826772 in".to_owned(), "1".to_owned());
    let mut starts = |width: f32| {
        let mut wide = 0.0;
        for _ in 0..3 {
            let input =
                egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(500.0, 300.0))), ..Default::default() };
            raw_frame(&ctx, input, |ui| {
                ui.set_width(width);
                scope(ui, |ui| {
                    expr_row(ui, "Run past the stock", &mut other);
                    let list = RowList { tip: "What it comes from", says: None, add: &mut |_| {} };
                    listed_signed_row(ui, "Top", &mut top, list, Some(RowMark { icon: "delete", tip: "pick", button: true }));
                    let t = Tokens::get();
                    wide = ui.painter().layout_no_wrap(top.clone(), egui::FontId::monospace(t.font_label), t.form_ink).size().x;
                });
            });
        }
        let rect = |name: &str| registry::rect_of(name).unwrap_or_else(|| panic!("{name}"));
        let (control, arrow) = (rect("dialog:control:Top"), rect("dialog:list:Top"));
        let room = arrow.left() - control.left() - Tokens::get().form_inset;
        (room - wide, control.left() - rect("dialog:control:Run past the stock").left())
    };
    let (narrow, wide) = (starts(240.0), starts(480.0));
    assert!(narrow.0 >= 0.0 && narrow.1 < 0.0, "{narrow:?}");
    assert!(wide.0 >= 0.0 && wide.1 == 0.0, "{wide:?}");
}
