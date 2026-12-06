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
    let ends = [
        End::Square { corners: false },
        End::Square { corners: true },
        End::Ball,
        End::Cone { flat: true },
        End::Cone { flat: false },
        End::DrillPoint,
        End::Thread,
    ];
    let _ = ctx.run(egui::RawInput::default(), |ctx| {
        egui::CentralPanel::default().show(ctx, |ui| {
            for size in [vec2(140.0, 220.0), vec2(2.0, 2.0), vec2(0.0, 0.0)] {
                let pic = Rect::from_min_size(pos2(10.0, 10.0), size);
                for end in ends {
                    for hot in [None, Some(0), Some(3), Some(7)] {
                        let slots: Vec<_> = dims
                            .iter()
                            .enumerate()
                            .map(|(i, d)| (*d, Rect::from_min_size(pos2(200.0, 20.0 * i as f32), vec2(80.0, 18.0)), hot == Some(i)))
                            .collect();
                        paint(ui.painter(), pic, end, &slots);
                        paint(ui.painter(), pic, end, &[]);
                    }
                }
            }
        });
    });
}
