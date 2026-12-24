//! The words on the picture of the cut never cover one another or run out of it.

use super::*;

const DIMS: [CutDim; 9] = [
    CutDim::Top,
    CutDim::Bottom,
    CutDim::Stepdown,
    CutDim::Stepover,
    CutDim::WallStock,
    CutDim::FloorStock,
    CutDim::FeedHeight,
    CutDim::Peck,
    CutDim::Through,
];

/// What is written on a picture `size` big, and where.
fn written(size: egui::Vec2, draw: impl Fn(&Painter, Rect)) -> Vec<(String, Rect)> {
    let ctx = egui::Context::default();
    let pic = Rect::from_min_size(pos2(10.0, 10.0), size);
    let mut out = ctx.run_ui(egui::RawInput::default(), |ui| draw(ui.painter(), pic));
    out.textures_delta.clear();
    out.shapes
        .iter()
        .filter_map(|s| {
            if let Shape::Text(t) = &s.shape { Some((t.galley.text().to_string(), Rect::from_min_size(t.pos, t.galley.size()))) } else { None }
        })
        .collect()
}

/// George, 2026-12-24: "text is overlapping here when the view is squished": a drill's ".050"
/// break through over the word "bottom". Every scene, with each box lit, in pictures from the
/// widest to one beside the rows of the narrowest panel.
#[test]
fn no_words_on_the_cut_picture_overlap_at_any_width() {
    let mut wrong = Vec::new();
    for scene in [Scene::Face, Scene::Wall, Scene::Pocket, Scene::Surface, Scene::Hole] {
        for hot in std::iter::once(None).chain(DIMS.map(Some)) {
            for value in [".050", "-1.2500", "1.25 + .0625"] {
                for size in [vec2(190.0, 230.0), vec2(125.0, 150.0), vec2(112.0, 112.0), vec2(300.0, 112.0), vec2(200.0, 112.0)] {
                    let text = |_: CutDim| value.to_string();
                    let cut = Cut { scene, ball: scene == Scene::Surface, levels: 4, text: &text, top_word: "top", bottom_word: "bottom" };
                    let pic = Rect::from_min_size(pos2(10.0, 10.0), size);
                    let words = written(size, |p, pic| paint(p, pic, &cut, hot));
                    let what = format!("{scene:?} {hot:?} {value} {size:?}: {words:?}");
                    for (i, (a, at)) in words.iter().enumerate() {
                        if !pic.expand(1.0).contains_rect(*at) {
                            wrong.push(format!("{a} runs out: {what}"));
                        }
                        if words[i + 1..].iter().any(|(_, b)| b.shrink(0.6).intersects(*at)) {
                            wrong.push(format!("{a} is covered: {what}"));
                        }
                    }
                    let arrow = matches!(
                        (hot, scene),
                        (Some(CutDim::Through | CutDim::Peck | CutDim::FeedHeight), Scene::Hole)
                            | (Some(CutDim::Stepdown), Scene::Wall | Scene::Pocket)
                    );
                    if arrow && !words.iter().any(|(t, _)| t == value) {
                        wrong.push(format!("the lit value is left out: {what}"));
                    }
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{} wrong:\n{}", wrong.len(), wrong[..wrong.len().min(12)].join("\n"));
}

/// The picture as George had it, 125 wide: both words stay beside the lit break through.
#[test]
fn a_drills_break_through_leaves_room_for_the_word_bottom() {
    let text = |d: CutDim| if d == CutDim::Through { ".050".to_string() } else { String::new() };
    let cut = Cut { scene: Scene::Hole, ball: false, levels: 1, text: &text, top_word: "top", bottom_word: "bottom" };
    let words = written(vec2(125.0, 150.0), |p, pic| paint(p, pic, &cut, Some(CutDim::Through)));
    let mut said: Vec<_> = words.into_iter().map(|(t, _)| t).collect();
    said.sort();
    assert_eq!(said, [".050", "bottom", "top"]);
}

/// The setup form's stock picture is held to the same.
#[test]
fn no_words_on_the_stock_picture_overlap_at_any_width() {
    use crate::manufacture_setup_figure::{Shown, StockDim, paint_stock};
    use crate::manufacture_stock::StockType;
    let hots = [StockDim::Side, StockDim::Top, StockDim::Bottom, StockDim::Across, StockDim::Depth, StockDim::Height, StockDim::Inner];
    for kind in [StockType::RelativeBox, StockType::RelativeTube, StockType::FixedBox, StockType::FixedTube] {
        for hot in std::iter::once(None).chain(hots.map(Some)) {
            for size in [vec2(190.0, 230.0), vec2(112.0, 112.0), vec2(300.0, 112.0), vec2(200.0, 112.0)] {
                let text = |_: StockDim| "12.625".to_string();
                let shown = Shown { kind, text: &text, part_word: "part", stock_word: "stock" };
                let words = written(size, |p, pic| paint_stock(p, pic, &shown, hot));
                for (i, (a, at)) in words.iter().enumerate() {
                    let covered = words[i + 1..].iter().any(|(_, b)| b.shrink(0.6).intersects(*at));
                    assert!(!covered, "{a} is covered: {kind:?} {hot:?} {size:?} {words:?}");
                }
            }
        }
    }
}
