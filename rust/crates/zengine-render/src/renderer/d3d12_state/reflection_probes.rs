//! Reflection probes on the engine's own D3D12 backend (backlog G-1): the cube array of the probes' cubemaps, each
//! face drawn by the scene pass into a target of its own and copied into the array. The mips are filtered in a
//! texture of their own and copied in, since a 2D view of an array reads its first layer only. Which probes a view
//! takes, their slots and when they are drawn again are shared with wgpu ([`ProbeSlots`]).

use super::post::Fullscreen;
use super::*;
use crate::cb::{FrameCb, PostCb};
use crate::renderer::probes::{self, ProbeSlots, SLOTS};
use crate::rhi::ViewDimension;
use zengine_scene::components::ReflectionProbe;

/// The cube array of the probes' cubemaps (RGBA8 viewed as sRGB, `size` x `size` faces with a full mip chain) and
/// the texture a face's mips are filtered in.
pub(super) struct ProbeArray {
    texture: d3d12::Texture,
    /// All the cubemaps, as the scene pass samples them (t20).
    pub(super) view: d3d12::View,
    chain: d3d12::Texture,
    size: u32,
    mips: u32,
}

/// What the probes keep between frames.
#[derive(Default)]
pub(super) struct Probes {
    pub(super) array: Option<ProbeArray>,
    pub(super) slots: ProbeSlots,
    /// The target the faces are drawn into.
    target: Option<RenderTarget>,
    /// The mip filter and its sampler (linear, clamped), made on first use.
    filter: Option<(DxilProgram, d3d12::Sampler)>,
    /// Set while a probe's faces are drawn: they see no probes.
    in_probe: bool,
}

/// A view of mip `mip` of layer `layer` of `t`, as sRGB.
fn level(device: &d3d12::Device, t: &d3d12::Texture, layer: u32, mip: u32) -> Result<d3d12::View, String> {
    let dimension = if t.desc().layers > 1 { ViewDimension::D2Array } else { ViewDimension::D2 };
    let desc =
        ViewDesc { dimension, format: Some(Format::Rgba8UnormSrgb), mips: mip..mip + 1, layers: layer..layer + 1 };
    device.create_view(t, &desc)
}

impl Probes {
    fn make_array(device: &d3d12::Device, size: u32) -> Result<ProbeArray, String> {
        let mips = size.ilog2() + 1;
        let mut desc = TextureDesc::d2(size, size, Format::Rgba8Unorm, Usage::SAMPLED);
        (desc.layers, desc.mips, desc.other_format) = (6 * SLOTS as u32, mips, true);
        let texture = device.create_texture(&desc)?;
        let cubes = ViewDesc {
            dimension: ViewDimension::CubeArray,
            format: Some(Format::Rgba8UnormSrgb),
            mips: 0..mips,
            layers: 0..desc.layers,
        };
        let view = device.create_view(&texture, &cubes)?;
        let mut chain = TextureDesc::d2(size, size, Format::Rgba8Unorm, Usage::SAMPLED | Usage::RENDER_TARGET);
        (chain.mips, chain.other_format) = (mips, true);
        let chain = device.create_texture(&chain)?;
        Ok(ProbeArray { texture, view, chain, size, mips })
    }
}

impl D3d12State {
    /// Draws the cubemaps of the probes view `vp` needs, as on wgpu (see [`ProbeSlots::assign`]), and puts them into
    /// `f`. Views drawn for probes see only the sky.
    pub(super) fn update_probes(
        &mut self,
        db: &mut AssetDatabase,
        scene: &mut Scene,
        vp: &ViewParams<'_>,
        f: &mut FrameCb,
    ) -> Result<(), String> {
        if self.reflection.in_probe || vp.draw_mode != DrawMode::Shaded {
            return Ok(());
        }
        let found = ProbeSlots::find(scene, vp, |go| vp.hidden.is_some_and(|h| h.contains(&go)));
        if found.is_empty() {
            return Ok(());
        }
        let size = ProbeSlots::face_size(&found);
        if self.reflection.array.as_ref().is_none_or(|a| a.size != size) {
            self.reflection.array = Some(Probes::make_array(&self.device, size)?);
            self.reflection.slots.clear();
        }
        let mips = self.reflection.array.as_ref().expect("made").mips;
        let slots = self.reflection.slots.assign(&found);
        for (p, &(slot, redraw)) in found.iter().zip(&slots) {
            if redraw {
                self.draw_probe(db, scene, vp, &p.probe, p.pos, slot)?;
            }
        }
        ProbeSlots::fill(&found, &slots, mips, f);
        Ok(())
    }

    /// Draws probe `p` at `pos` into array slot `slot`: each face, then its mips, each a filtered half of the one
    /// above (rough surfaces read the blurrier ones).
    fn draw_probe(
        &mut self,
        db: &mut AssetDatabase,
        scene: &mut Scene,
        vp: &ViewParams<'_>,
        p: &ReflectionProbe,
        pos: Vec3,
        slot: usize,
    ) -> Result<(), String> {
        let _p = zengine_platform::profile!("Render.ReflectionProbe");
        let size = self.reflection.array.as_ref().expect("made").size;
        let mut rt = match self.reflection.target.take().filter(|t| t.width == size) {
            Some(t) => t,
            None => RenderTarget::new_d3d12(&self.device, size, size)?,
        };
        if self.reflection.filter.is_none() {
            let sampler = self.device.create_sampler(&SamplerDesc::new(Filter::Linear, Address::Clamp))?;
            self.reflection.filter = Some((builtin_program("VSFull", Some("PSCopy"))?, sampler));
        }
        self.reflection.in_probe = true;
        let capture_on = std::mem::take(&mut self.capture.on); // probe views are not part of a captured frame
        let mut drawn = Ok(());
        for face in 0..6 {
            drawn = self.try_render_scene(db, scene, &probes::face_view(vp, p, pos, face), &mut rt);
            if drawn.is_ok() {
                drawn = self.copy_face(&rt, (slot * 6 + face) as u32);
            }
            if drawn.is_err() {
                break;
            }
        }
        self.capture.on = capture_on;
        self.reflection.in_probe = false;
        self.reflection.target = Some(rt);
        drawn
    }

    /// The face drawn into `rt` and its mips into layer `layer` of the array.
    fn copy_face(&mut self, rt: &RenderTarget, layer: u32) -> Result<(), String> {
        let D3d12State { device, pipelines, reflection: probes, .. } = self;
        let a = probes.array.as_ref().expect("made");
        let (program, sampler) = probes.filter.as_ref().expect("made");
        let face = rt.unorm_view.as_d3d12().ok_or("a target of another renderer")?;
        let mut list = device.command_list()?;
        list.copy_texture(face, &level(device, &a.texture, layer, 0)?);
        list.copy_texture(face, &level(device, &a.chain, 0, 0)?);
        list.bind_for_draws();
        let mut fs = Fullscreen { device, pipelines, sampler: *sampler };
        let mut above = level(device, &a.chain, 0, 0)?;
        for mip in 1..a.mips {
            let to = level(device, &a.chain, 0, mip)?;
            fs.pass(&mut list, program, &to, COLOR_SRGB, &PostCb::zeroed(), &[Some(&above)])?;
            list.copy_texture(&to, &level(device, &a.texture, layer, mip)?);
            above = to;
        }
        device.submit(list)?;
        Ok(())
    }
}
