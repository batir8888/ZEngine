//! Reflection probes on the engine's own backends (backlog G-1): the cube array of the probes' cubemaps, each
//! face drawn by the scene pass into a target of its own and copied into the array. The mips are filtered in a
//! texture of their own and copied in, since a 2D view of an array reads its first layer only. Which probes a view
//! takes, their slots and when they are drawn again are decided by [`ProbeSlots`].

use super::post::Fullscreen;
use super::*;
use crate::cb::{FrameCb, PostCb};
use crate::renderer::probes::{self, ProbeSlots, SLOTS};
use crate::rhi::ViewDimension;
use zengine_scene::components::ReflectionProbe;

/// The cube array of the probes' cubemaps (RGBA8 viewed as sRGB, `size` x `size` faces with a full mip chain) and
/// the texture a face's mips are filtered in.
pub(super) struct ProbeArray<B: OwnBackend> {
    texture: B::Texture,
    /// All the cubemaps, as the scene pass samples them (t20).
    pub(super) view: B::View,
    chain: B::Texture,
    size: u32,
    mips: u32,
}

/// What the probes keep between frames.
pub(super) struct Probes<B: OwnBackend> {
    pub(super) array: Option<ProbeArray<B>>,
    pub(super) slots: ProbeSlots,
    /// The target the faces are drawn into.
    target: Option<RenderTarget>,
    /// The mip filter and its sampler (linear, clamped), made on first use.
    filter: Option<(Program, B::Sampler)>,
    /// Set while a probe's faces are drawn: they see no probes.
    in_probe: bool,
}

impl<B: OwnBackend> Default for Probes<B> {
    fn default() -> Self {
        Self { array: None, slots: ProbeSlots::default(), target: None, filter: None, in_probe: false }
    }
}

/// A view of mip `mip` of layer `layer` of `t`, as sRGB.
fn level<B: OwnBackend>(device: &B::Device, t: &B::Texture, layer: u32, mip: u32) -> Result<B::View, String> {
    let dimension = if t.desc().layers > 1 { ViewDimension::D2Array } else { ViewDimension::D2 };
    let desc =
        ViewDesc { dimension, format: Some(Format::Rgba8UnormSrgb), mips: mip..mip + 1, layers: layer..layer + 1 };
    device.create_view(t, &desc)
}

impl<B: OwnBackend> Probes<B> {
    fn make_array(device: &B::Device, size: u32) -> Result<ProbeArray<B>, String> {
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

impl<B: OwnBackend> State<B> {
    /// Draws the cubemaps of the probes view `vp` needs (see [`ProbeSlots::assign`]), and puts them into
    /// `f`. Views drawn for probes see only the sky.
    pub(super) fn update_probes(
        &mut self,
        db: &mut AssetDatabase,
        vp: &ViewParams<'_>,
        f: &mut FrameCb,
        upload_list: &mut Option<B::CommandList>,
    ) -> Result<(), String> {
        if self.reflection.in_probe || vp.draw_mode != DrawMode::Shaded {
            return Ok(());
        }
        let found = ProbeSlots::find(self.worlds.front(), vp, |go| vp.hidden.is_some_and(|h| h.contains(&go)));
        if found.is_empty() {
            return Ok(());
        }
        let size = ProbeSlots::face_size(&found);
        if self.reflection.array.as_ref().is_none_or(|a| a.size != size) {
            self.reflection.array = Some(Probes::<B>::make_array(&self.device, size)?);
            self.reflection.slots.clear();
        }
        let mips = self.reflection.array.as_ref().expect("made").mips;
        let slots = self.reflection.slots.assign(&found);
        if slots.iter().any(|&(_, redraw)| redraw)
            && let Some(list) = upload_list.take()
        {
            // Submit world uploads before probe faces sample newly uploaded meshes / lightmaps.
            self.device.submit(list)?;
        }
        for (p, &(slot, redraw)) in found.iter().zip(&slots) {
            if redraw {
                self.draw_probe(db, vp, &p.probe, p.pos, slot)?;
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
        vp: &ViewParams<'_>,
        p: &ReflectionProbe,
        pos: Vec3,
        slot: usize,
    ) -> Result<(), String> {
        let _p = zengine_platform::profile!("Render.ReflectionProbe");
        let size = self.reflection.array.as_ref().expect("made").size;
        let mut rt = match self.reflection.target.take().filter(|t| t.width == size) {
            Some(t) => t,
            None => render_target::<B>(&self.device, size, size)?,
        };
        if self.reflection.filter.is_none() {
            let sampler = self.device.create_sampler(&SamplerDesc::new(Filter::Linear, Address::Clamp))?;
            self.reflection.filter = Some((builtin_program::<B>("VSFull", Some("PSCopy"))?, sampler));
        }
        self.reflection.in_probe = true;
        let capture_on = std::mem::take(&mut self.capture.on); // probe views are not part of a captured frame
        let mut drawn = Ok(());
        let empty_probe_cb = FrameCb::zeroed();
        for face in 0..6 {
            drawn = self
                .render_view(db, &probes::face_view(vp, p, pos, face), &mut rt, None, None, &empty_probe_cb)
                .map(|_| ());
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
        let State { device, pipelines, reflection: probes, .. } = self;
        let a = probes.array.as_ref().expect("made");
        let (program, sampler) = probes.filter.as_ref().expect("made");
        let face = rt.unorm_view.as_own::<B>().ok_or("a target of another renderer")?;
        let mut list = device.command_list()?;
        list.copy_texture(face, &level::<B>(device, &a.texture, layer, 0)?);
        list.copy_texture(face, &level::<B>(device, &a.chain, 0, 0)?);
        list.bind_for_draws();
        let mut fs = Fullscreen::<B> { device, pipelines, sampler: *sampler };
        let mut above = level::<B>(device, &a.chain, 0, 0)?;
        for mip in 1..a.mips {
            let to = level::<B>(device, &a.chain, 0, mip)?;
            fs.pass(&mut list, program, &to, COLOR_SRGB, &PostCb::zeroed(), &[Some(&above)])?;
            list.copy_texture(&to, &level::<B>(device, &a.texture, layer, mip)?);
            above = to;
        }
        device.submit(list)?;
        Ok(())
    }
}
