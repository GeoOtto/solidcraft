//! A section through a skin ([`GpuScene::skin`](super::GpuScene::skin), a CAM setup's stock): what
//! the section takes away is not drawn, and where it goes through the stock's material there is a
//! cut face in the stock's own color, as see-through as the stock. Counted in the stencil as the
//! bodies' cut is ([`super::Cut`]), but in seven of its bits: the eighth is a playback's tool
//! ([`super::PLAY_MARK`]).

use super::{Batch, GpuTarget, viewport_pipeline};
use wgpu::{CompareFunction, StencilFaceState, StencilOperation, StencilState};

/// The stencil's bits a skin's crossings are counted in.
pub(super) const COUNT_MASK: u32 = !super::PLAY_MARK & 0xff;

/// Where the count starts: half its range.
const BASE: u32 = 64;

/// The pipelines of a skin under a section. Without a stencil there is no cut face.
pub(super) struct SkinCut {
    /// The count set to [`BASE`] over the whole view.
    pub set: Option<wgpu::RenderPipeline>,
    /// Counts the crossings past where the view ray comes into what the section keeps.
    pub count: Option<wgpu::RenderPipeline>,
    /// The cut face, each pixel once: the count there is then zero, which it is nowhere else.
    pub fill: Option<wgpu::RenderPipeline>,
    /// The same for a solid skin, which hides what is behind its cut face.
    pub fill_solid: Option<wgpu::RenderPipeline>,
    /// What is kept of a tint's faces, where no cut face is in front of them.
    pub tint: wgpu::RenderPipeline,
    /// What is kept of a solid skin: its nearest side's depth, then that side in color.
    pub depth: wgpu::RenderPipeline,
    pub near: wgpu::RenderPipeline,
    /// A tint's lines behind something solid, cut by a section too ([`super::Behind::Faint`]).
    pub faint: wgpu::RenderPipeline,
}

impl SkinCut {
    /// Draws `skin` cut, with its scene's palette bound. The stencil's reference is left changed.
    pub fn draw(
        &self,
        pass: &mut wgpu::RenderPass<'static>,
        skin: &Option<Batch>,
        solid: bool,
        tris: &dyn Fn(&mut wgpu::RenderPass<'static>, &wgpu::RenderPipeline, &Option<Batch>),
    ) {
        let fill = if solid { &self.fill_solid } else { &self.fill };
        if let (Some(set), Some(count), Some(fill)) = (&self.set, &self.count, fill) {
            pass.set_stencil_reference(BASE);
            pass.set_pipeline(set);
            pass.draw(0..3, 0..1);
            tris(pass, count, skin);
            tris(pass, fill, skin);
        }
        if solid {
            tris(pass, &self.depth, skin);
            tris(pass, &self.near, skin);
        } else {
            pass.set_stencil_reference(0);
            tris(pass, &self.tint, skin);
        }
    }
}

fn stencil(compare: CompareFunction, front: StencilOperation, back: StencilOperation, write_mask: u32) -> StencilState {
    let face = |pass_op| StencilFaceState { compare, fail_op: StencilOperation::Keep, depth_fail_op: StencilOperation::Keep, pass_op };
    StencilState { front: face(front), back: face(back), read_mask: COUNT_MASK, write_mask }
}

/// A face left on the view ray counts one up, a face entered one down.
pub(super) fn count() -> StencilState {
    stencil(CompareFunction::Always, StencilOperation::DecrementWrap, StencilOperation::IncrementWrap, COUNT_MASK)
}

/// Where the count is above its start the ray comes in inside the skin; once drawn it is zero.
pub(super) fn inside() -> StencilState {
    stencil(CompareFunction::Less, StencilOperation::Zero, StencilOperation::Zero, COUNT_MASK)
}

/// Where no cut face was drawn (the reference is zero).
pub(super) fn not_filled() -> StencilState {
    stencil(CompareFunction::NotEqual, StencilOperation::Keep, StencilOperation::Keep, 0)
}

pub(super) fn set_pipeline(device: &wgpu::Device, t: GpuTarget) -> Option<wgpu::RenderPipeline> {
    let format = t.depth.filter(wgpu::TextureFormat::has_stencil_aspect)?;
    let set = wgpu::DepthStencilState {
        format,
        depth_write_enabled: Some(false),
        depth_compare: Some(CompareFunction::Always),
        stencil: stencil(CompareFunction::Always, StencilOperation::Replace, StencilOperation::Replace, COUNT_MASK),
        bias: Default::default(),
    };
    Some(viewport_pipeline(device, t, "sc_skin_set", set))
}
