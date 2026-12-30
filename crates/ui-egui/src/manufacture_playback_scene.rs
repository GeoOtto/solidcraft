//! The playback on the graphics card: the tool, the machine and the stock as cut so far, drawn at
//! their own depth beside the model, so the part and the fixtures hide the tool and the
//! see-through stock tints it only where it is in front (George, 2026-12-23: "in the simulation
//! the tool draws infront of everything").
//!
//! They are scenes of their own ([`PlayLayer`]): a frame of the playback uploads the tool, a new
//! stock comes ten times a second at most, and neither builds the model's scene again.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use cad_geom::det::DetMath;
use egui::Color32;
use solidcraft_engine::cmd::manufacture_playback::{MachineAt, ToolOutline};
use solidcraft_engine::cmd::manufacture_stock_view::ShownStock;
use solidcraft_kernel::api::Vec3;
use solidcraft_theme::Tokens;

use super::{TOOL_SIDES, across, machine_faces};
use crate::gpu::{Behind, GpuScene, PlayLayer, SceneSlot};
use crate::viewport::c4;

/// How solid the machine is drawn: the part, the stock and the tool read through it.
pub(super) const MACHINE_ALPHA: u8 = 70;

/// What the playback shows now.
pub(crate) struct Shown {
    pub tool: Option<Tool>,
    pub machine: Option<Arc<MachineAt>>,
    pub stock: Option<Arc<ShownStock>>,
    pub tail: Vec<Line>,
}

/// A line of the toolpath just behind the tool.
#[derive(Clone, PartialEq)]
pub(crate) struct Line {
    pub points: Vec<Vec3>,
    pub colour: Color32,
    pub dashed: bool,
}

/// How wide the tail is drawn, egui points.
pub(super) const TAIL_WIDTH: f32 = 2.0;

/// The tool where it is now.
#[derive(Clone, PartialEq)]
pub(crate) struct Tool {
    pub tip: Vec3,
    pub axis: Vec3,
    pub outline: ToolOutline,
}

/// Everything the tool's scene is made from; the machine is held, so no other takes its address.
#[derive(Clone)]
struct ToolOf {
    tool: Option<Tool>,
    machine: Option<Arc<MachineAt>>,
    /// Flutes, shank, holder, machine.
    colours: [Color32; 4],
    tail: Vec<Line>,
    /// How the tail is drawn behind something solid.
    behind: Behind,
    /// Physical pixels per egui point (the card's line widths are in pixels).
    ppp: f32,
}

impl PartialEq for ToolOf {
    fn eq(&self, o: &ToolOf) -> bool {
        self.tool == o.tool
            && self.colours == o.colours
            && self.tail == o.tail
            && self.behind == o.behind
            && self.ppp == o.ppp
            && same(self.machine.as_ref(), o.machine.as_ref())
    }
}

#[derive(Clone)]
struct StockOf {
    stock: Option<Arc<ShownStock>>,
    colour: Color32,
    /// How solid it is, percent.
    opacity: u8,
    /// What ran into the stock is drawn in.
    red: Color32,
    /// How its lines are drawn behind something solid.
    behind: Behind,
    /// Physical pixels per egui point (the card's line widths are in pixels).
    ppp: f32,
}

impl PartialEq for StockOf {
    fn eq(&self, o: &StockOf) -> bool {
        (self.colour, self.opacity) == (o.colour, o.opacity)
            && self.red == o.red
            && self.behind == o.behind
            && self.ppp == o.ppp
            && same(self.stock.as_ref(), o.stock.as_ref())
    }
}

fn same<T>(a: Option<&Arc<T>>, b: Option<&Arc<T>>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => Arc::ptr_eq(a, b),
        (None, None) => true,
        _ => false,
    }
}

/// One scene handed to the card: what it was made from and its number, never used before.
struct Sent<T> {
    of: Option<T>,
    key: u64,
    slot: SceneSlot,
}

impl<T> Default for Sent<T> {
    fn default() -> Sent<T> {
        Sent { of: None, key: 0, slot: SceneSlot::default() }
    }
}

impl<T: PartialEq> Sent<T> {
    fn show(&mut self, of: T, make: impl FnOnce(&T) -> GpuScene) {
        static LAST: AtomicU64 = AtomicU64::new(0);
        if self.of.as_ref() == Some(&of) {
            return;
        }
        if let Ok(mut slot) = self.slot.lock() {
            *slot = Some(make(&of));
            self.key = LAST.fetch_add(1, Ordering::Relaxed) + 1;
            self.of = Some(of);
        }
    }
}

/// One view's playback scenes, kept while the playback is open.
#[derive(Default)]
pub(crate) struct PlayScenes {
    tool: Sent<ToolOf>,
    stock: Sent<StockOf>,
}

impl PlayScenes {
    /// The layer that draws `shown`, its scenes made again only where they changed.
    pub(crate) fn layer(&mut self, shown: Shown, (colour, opacity): (Color32, u8), behind: Behind, ppp: f32) -> PlayLayer {
        let t = Tokens::get();
        let of =
            ToolOf { tool: shown.tool, machine: shown.machine, colours: [t.warning, t.text, t.border, t.text_dim], tail: shown.tail, behind, ppp };
        self.tool.show(of, tool_scene);
        self.stock.show(StockOf { stock: shown.stock, colour, opacity, red: t.error, behind, ppp }, |of| {
            let mut sc = GpuScene::default();
            if let Some(stock) = &of.stock {
                crate::manufacture_stock_view::scene_stock(
                    &mut sc,
                    stock,
                    (of.colour, of.opacity),
                    of.behind,
                    crate::manufacture_stock_view::EDGE_WIDTH * of.ppp,
                );
            }
            sc
        });
        PlayLayer { tool_key: self.tool.key, tool_slot: self.tool.slot.clone(), stock_key: self.stock.key, stock_slot: self.stock.slot.clone() }
    }
}

/// The colours of a tool's flutes, shank and holder.
pub(crate) fn tool_colours() -> [Color32; 3] {
    let t = Tokens::get();
    [t.warning, t.text, t.border]
}

/// A tool into a scene, in its flutes', shank's and holder's `colours`.
pub(crate) fn tool_into(sc: &mut GpuScene, tool: &Tool, [flutes, shank, holder]: [Color32; 3]) {
    for (profile, colour) in [(&tool.outline.flutes, flutes), (&tool.outline.shank, shank), (&tool.outline.holder, holder)] {
        turned(sc, tool, profile, colour);
    }
}

fn tool_scene(of: &ToolOf) -> GpuScene {
    let mut sc = GpuScene { behind: of.behind, ..Default::default() };
    let [flutes, shank, holder, machine] = of.colours;
    if let Some(tool) = &of.tool {
        tool_into(&mut sc, tool, [flutes, shank, holder]);
    }
    for line in &of.tail {
        let colour = sc.color(c4(line.colour));
        for w in line.points.windows(2) {
            let (a, b, width) = (w[0].to_f32(), w[1].to_f32(), TAIL_WIDTH * of.ppp);
            if line.dashed {
                sc.dashed_line(a, b, colour, width, crate::manufacture_toolpath_view::RAPID_DASH.map(|l| l * of.ppp));
            } else {
                sc.line(a, b, colour, width, true);
            }
        }
    }
    if let Some(at) = &of.machine {
        let [r, g, b, _] = c4(machine);
        let colour = sc.color([r, g, b, MACHINE_ALPHA]);
        for (quad, normal) in machine_faces(at) {
            let n = normal.to_f32();
            for k in [0, 1, 2, 0, 2, 3] {
                sc.trans_tri(quad[k].to_f32(), n, colour);
            }
        }
    }
    sc
}

/// One part of the tool: its profile turned about the axis, round to the eye, and closed at its top.
fn turned(sc: &mut GpuScene, tool: &Tool, profile: &[[f64; 2]], colour: Color32) {
    let colour = sc.color(c4(colour));
    let (u, w) = across(tool.axis);
    let out: Vec<Vec3> = (0..=TOOL_SIDES)
        .map(|k| {
            let a = std::f64::consts::TAU * k as f64 / TOOL_SIDES as f64;
            u * a.det_cos() + w * a.det_sin()
        })
        .collect();
    let close = profile.last().filter(|p| p[1] > 0.0).map(|p| [*p, [p[0], 0.0]]);
    for pair in profile.windows(2).chain(close.as_ref().map(|c| c.as_slice())) {
        let &[p, q] = pair else { continue };
        let (up, wider) = (q[0] - p[0], q[1] - p[1]);
        let l = (up * up + wider * wider).sqrt();
        if !(l > 0.0) {
            continue;
        }
        let normal = |k: usize| ((out[k] * up - tool.axis * wider) * (1.0 / l)).to_f32();
        let at = |[h, r]: [f64; 2], k: usize| (tool.tip + tool.axis * h + out[k] * r).to_f32();
        for k in 0..TOOL_SIDES {
            for (end, k) in [(p, k), (p, k + 1), (q, k + 1), (p, k), (q, k + 1), (q, k)] {
                sc.tri(at(end, k), normal(k), colour);
            }
        }
    }
}

#[cfg(test)]
#[path = "manufacture_playback_scene_tests.rs"]
mod tests;
