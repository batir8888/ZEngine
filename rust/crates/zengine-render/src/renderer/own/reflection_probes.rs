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

/// The cube array of the probes' cubemaps (RGBA16F, `size` x `size` faces with a full GGX-prefiltered mip chain),
/// an HDR staging cube for seamless cross-face filtering, a single HDR face target and a scratch mip chain.
pub(super) struct ProbeArray<B: OwnBackend> {
    texture: B::Texture,
    /// All the cubemaps, as the scene pass samples them (t20).
    pub(super) view: B::View,
    raw_cube: B::Texture,
    raw_cube_view: B::View,
    face_hdr: Arc<B::View>,
    chain: B::Texture,
    size: u32,
    mips: u32,
}

/// What the probes keep between frames.
pub(super) struct Probes<B: OwnBackend> {
    pub(super) array: Option<ProbeArray<B>>,
    pub(super) slots: ProbeSlots,
    /// The target providing depth when faces are drawn.
    target: Option<RenderTarget>,
    /// Seamless cube downsample, GGX prefilter and their sampler (linear, clamped), made on first use.
    filter: Option<(Program, Program, B::Sampler)>,
    /// Set while a probe's faces are drawn: they see no probes.
    in_probe: bool,
}

impl<B: OwnBackend> Default for Probes<B> {
    fn default() -> Self {
        Self { array: None, slots: ProbeSlots::default(), target: None, filter: None, in_probe: false }
    }
}

/// A view of mip `mip` of layer `layer` of `t`, in HDR linear RGBA16F.
fn level<B: OwnBackend>(device: &B::Device, t: &B::Texture, layer: u32, mip: u32) -> Result<B::View, String> {
    let dimension = if t.desc().layers > 1 { ViewDimension::D2Array } else { ViewDimension::D2 };
    let desc = ViewDesc { dimension, format: Some(HDR_FORMAT), mips: mip..mip + 1, layers: layer..layer + 1 };
    device.create_view(t, &desc)
}

impl<B: OwnBackend> Probes<B> {
    fn make_array(device: &B::Device, size: u32) -> Result<ProbeArray<B>, String> {
        let mips = size.ilog2() + 1;
        let mut desc = TextureDesc::d2(size, size, HDR_FORMAT, Usage::SAMPLED);
        (desc.layers, desc.mips) = (6 * SLOTS as u32, mips);
        let texture = device.create_texture(&desc)?;
        let cubes = ViewDesc {
            dimension: ViewDimension::CubeArray,
            format: Some(HDR_FORMAT),
            mips: 0..mips,
            layers: 0..desc.layers,
        };
        let view = device.create_view(&texture, &cubes)?;
        let mut raw_desc = TextureDesc::d2(size, size, HDR_FORMAT, Usage::SAMPLED);
        (raw_desc.layers, raw_desc.mips) = (6, mips);
        let raw_cube = device.create_texture(&raw_desc)?;
        let raw_view_desc =
            ViewDesc { dimension: ViewDimension::Cube, format: Some(HDR_FORMAT), mips: 0..mips, layers: 0..6 };
        let raw_cube_view = device.create_view(&raw_cube, &raw_view_desc)?;
        let face_desc = TextureDesc::d2(size, size, HDR_FORMAT, Usage::SAMPLED | Usage::RENDER_TARGET);
        let face_tex = device.create_texture(&face_desc)?;
        let face_hdr = Arc::new(device.create_view(&face_tex, &whole(&face_desc))?);
        let mut chain = TextureDesc::d2(size, size, HDR_FORMAT, Usage::SAMPLED | Usage::RENDER_TARGET);
        chain.mips = mips;
        let chain = device.create_texture(&chain)?;
        Ok(ProbeArray { texture, view, raw_cube, raw_cube_view, face_hdr, chain, size, mips })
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

    /// Draws probe `p` at `pos` into array slot `slot`: six HDR faces into the staging cube, a seamless base mip
    /// chain, and GGX-prefiltered importance-sampled mips copied into the cube array.
    fn draw_probe(
        &mut self,
        db: &mut AssetDatabase,
        vp: &ViewParams<'_>,
        p: &ReflectionProbe,
        pos: Vec3,
        slot: usize,
    ) -> Result<(), String> {
        let _p = zengine_platform::profile!("Render.ReflectionProbe");
        let (size, face_hdr) = {
            let a = self.reflection.array.as_ref().expect("made");
            (a.size, a.face_hdr.clone())
        };
        let mut rt = match self.reflection.target.take().filter(|t| t.width == size) {
            Some(t) => t,
            None => render_target::<B>(&self.device, size, size)?,
        };
        if self.reflection.filter.is_none() {
            let sampler = self.device.create_sampler(&SamplerDesc::new(Filter::Linear, Address::Clamp))?;
            self.reflection.filter = Some((
                builtin_program::<B>("VSFull", Some("PSCubeDown"))?,
                builtin_program::<B>("VSFull", Some("PSPrefilterCube"))?,
                sampler,
            ));
        }
        self.reflection.in_probe = true;
        let capture_on = std::mem::take(&mut self.capture.on); // probe views are not part of a captured frame
        let mut drawn = Ok(());
        let empty_probe_cb = FrameCb::zeroed();
        for face in 0..6 {
            drawn = self
                .render_view(
                    db,
                    &probes::face_view(vp, p, pos, face),
                    &mut rt,
                    None,
                    None,
                    &empty_probe_cb,
                    Some(&face_hdr),
                )
                .map(|_| ());
            if drawn.is_ok() {
                let a = self.reflection.array.as_ref().expect("made");
                let mut list = self.device.command_list()?;
                list.copy_texture(&a.face_hdr, &level::<B>(&self.device, &a.raw_cube, face as u32, 0)?);
                drawn = self.device.submit(list).map(|_| ());
            }
            if drawn.is_err() {
                break;
            }
        }
        if drawn.is_ok() {
            drawn = self.prefilter_probe(slot);
        }
        self.capture.on = capture_on;
        self.reflection.in_probe = false;
        self.reflection.target = Some(rt);
        drawn
    }

    /// Builds a seamless base mip chain on `raw_cube`, then runs GGX filtered importance sampling into `slot`.
    fn prefilter_probe(&mut self, slot: usize) -> Result<(), String> {
        let State { device, pipelines, reflection: probes, .. } = self;
        let a = probes.array.as_ref().expect("made");
        let (cube_down, prefilter, sampler) = probes.filter.as_ref().expect("made");
        let mut list = device.command_list()?;
        list.bind_for_draws();
        let mut fs = Fullscreen::<B> { device, pipelines, sampler: *sampler };
        // Build seamless base mips (1..mips) from the HDR staging cube.
        for mip in 1..a.mips {
            let dst_size = (a.size >> mip).max(1) as f32;
            let to = level::<B>(device, &a.chain, 0, mip)?;
            for face in 0..6u32 {
                let mut cb = PostCb::zeroed();
                cb.v[0] = face as f32;
                cb.v[1] = (mip - 1) as f32;
                cb.v[2] = dst_size;
                fs.pass(&mut list, cube_down, &to, HDR_FORMAT, &cb, &[Some(&a.raw_cube_view)])?;
                list.copy_texture(&to, &level::<B>(device, &a.raw_cube, face, mip)?);
            }
        }
        // GGX prefilter into the probe array slot (mip 0 copies sharp base cube directly).
        let max_mip = (a.mips - 1).max(1) as f32;
        for face in 0..6u32 {
            let layer = (slot * 6) as u32 + face;
            let src0 = level::<B>(device, &a.raw_cube, face, 0)?;
            list.copy_texture(&src0, &level::<B>(device, &a.texture, layer, 0)?);
            for mip in 1..a.mips {
                let to = level::<B>(device, &a.chain, 0, mip)?;
                let mut cb = PostCb::zeroed();
                cb.v[0] = face as f32;
                cb.v[1] = mip as f32 / max_mip;
                cb.v[2] = a.size as f32;
                cb.v[3] = (a.mips - 1) as f32;
                fs.pass(&mut list, prefilter, &to, HDR_FORMAT, &cb, &[Some(&a.raw_cube_view)])?;
                list.copy_texture(&to, &level::<B>(device, &a.texture, layer, mip)?);
            }
        }
        device.submit(list)?;
        Ok(())
    }
}
