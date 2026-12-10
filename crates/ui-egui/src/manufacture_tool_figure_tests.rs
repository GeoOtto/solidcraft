use super::*;

#[test]
fn each_kind_gets_the_end_of_its_cutting_shape() {
    assert_eq!(end_of(ToolKind::FlatEndMill), End::Square { corners: false });
    assert_eq!(end_of(ToolKind::BullNoseEndMill), End::Square { corners: true });
    assert_eq!(end_of(ToolKind::BallEndMill), End::Ball);
    assert_eq!(end_of(ToolKind::ChamferMill), End::Cone { flat: true });
    assert_eq!(end_of(ToolKind::SpotDrill), End::Cone { flat: false });
    assert_eq!(end_of(ToolKind::Drill), End::DrillPoint);
    assert_eq!(end_of(ToolKind::Tap), End::Thread);
}

#[test]
fn every_end_paints_with_every_dimension_hot_or_not_in_any_size() {
    let ctx = egui::Context::default();
    let dims = [
        ToolDim::Diameter,
        ToolDim::CornerRadius,
        ToolDim::TipAngle,
        ToolDim::TipDiameter,
        ToolDim::ThreadPitch,
        ToolDim::FluteLength,
        ToolDim::StickOut,
        ToolDim::ShankDiameter,
    ];
    let sizes = [
        ToolSize::default(),
        // A 1/2 inch 2 inch reach bull nose, as typed.
        ToolSize {
            diameter: 12.7,
            corner_radius: 0.762,
            tip_angle: std::f64::consts::FRAC_PI_2,
            tip_diameter: 0.5,
            flute_length: 25.4,
            stick_out: 50.8,
            shank_diameter: 12.7,
        },
        // Odd and hostile sizes: a radius past the diameter, a flute longer than the reach, a flat angle.
        ToolSize { diameter: 1.0, corner_radius: 9.0, tip_angle: 3.2, tip_diameter: 5.0, flute_length: 900.0, stick_out: 0.1, shank_diameter: 40.0 },
        ToolSize {
            diameter: f64::NAN,
            corner_radius: -1.0,
            tip_angle: f64::INFINITY,
            tip_diameter: -2.0,
            flute_length: f64::NAN,
            stick_out: -5.0,
            shank_diameter: 0.0,
        },
    ];
    let ends = [
        End::Square { corners: false },
        End::Square { corners: true },
        End::Ball,
        End::Cone { flat: true },
        End::Cone { flat: false },
        End::DrillPoint,
        End::Thread,
    ];
    let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
        for size in [vec2(140.0, 220.0), vec2(2.0, 2.0), vec2(0.0, 0.0)] {
            let pic = Rect::from_min_size(pos2(10.0, 10.0), size);
            for end in ends {
                for hot in [None, Some(0), Some(3), Some(7)] {
                    let slots: Vec<_> = dims
                        .iter()
                        .enumerate()
                        .map(|(i, d)| (*d, Rect::from_min_size(pos2(200.0, 20.0 * i as f32), vec2(80.0, 18.0)), hot == Some(i)))
                        .collect();
                    for size in sizes {
                        paint(ui.painter(), pic, end, &size, &slots);
                    }
                    paint(ui.painter(), pic, end, &ToolSize::default(), &[]);
                }
            }
        }
    });
    out.textures_delta.clear();
    assert!(!out.shapes.is_empty());
}
