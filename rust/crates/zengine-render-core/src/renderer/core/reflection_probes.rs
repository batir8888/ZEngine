//! Reflection probes on the engine's own backends (backlog G-1 / G-15.5): cube array of GGX-prefiltered probe
//! cubemaps with pre-created slice views (zero per-redraw temporary views), direct rendering into cube/array faces
//! on D3D12/Vulkan/WebGPU (no intermediate face/mip copies), and 1-face-per-frame time-slicing for `EveryFrame`
//! probes without CPU fence stalls.

use super::post::Fullscreen;
use super::*;
use crate::cb::{FrameCb, PostCb};
use crate::renderer::probes::{self, ProbeRedraw, ProbeSlots, SLOTS};
use crate::rhi::ViewDimension;
use zengine_scene::components::ReflectionProbe;

/// The cube array of the probes' cubemaps (RGBA16F, `size` x `size` faces with a full GGX-prefiltered mip chain),
/// an HDR staging cube for seamless cross-face filtering, and all pre-cached slice/mip views.
pub(super) struct ProbeArray<B: RenderBackend> {
    /// All the cubemaps, as the scene pass samples them (t20).
    pub(super) view: B::View,
    raw_cube_view: B::View,
    /// Per-mip `Cube` views of `raw_cube` (`mips: m..m+1`) for seamless direct-to-cube downsampling without copies.
    raw_cube_mip_views: Vec<B::View>,
    /// Pre-cached single-slice views of `raw_cube`: `[face * mips + mip]`.
    raw_face_views: Vec<Arc<B::View>>,
    /// Pre-cached single-slice RTV views of the cube array `texture`: `[(slot * 6 + face) * mips + mip]`.
    array_face_views: Vec<Arc<B::View>>,
    /// Fallback single-face HDR target & scratch mip views used only on WebGL 2 (where cube textures cannot be RTVs).
    webgl_face_hdr: Option<Arc<B::View>>,
    webgl_chain_views: Vec<Arc<B::View>>,
    size: u32,
    mips: u32,
}

/// What the probes keep between frames.
pub(super) struct Probes<B: RenderBackend> {
    pub(super) array: Option<ProbeArray<B>>,
    pub(super) slots: ProbeSlots,
    /// The target providing depth when faces are drawn.
    target: Option<RenderTarget>,
    /// Seamless cube downsample, GGX prefilter and their sampler (linear, clamped), made on first use.
    filter: Option<(Program, Program, B::Sampler)>,
    /// Set while a probe's faces are drawn: they see no probes and skip main-frame `scene_fences` waits.
    pub(super) in_probe: bool,
    /// In-flight time-sliced `EveryFrame` probe `(cid, slot, next_face in 0..6)`.
    active_timeslice: Option<(ObjectId, usize, usize)>,
    timeslice_cursor: usize,
}

impl<B: RenderBackend> Default for Probes<B> {
    fn default() -> Self {
        Self {
            array: None,
            slots: ProbeSlots::default(),
            target: None,
            filter: None,
            in_probe: false,
            active_timeslice: None,
            timeslice_cursor: 0,
        }
    }
}

/// A single-slice 2D view of `(layer, mip)` of `t`, in HDR linear RGBA16F (usable as RTV or copy endpoint).
fn slice_view<B: RenderBackend>(
    device: &B::Device,
    t: &B::Texture,
    layer: u32,
    mip: u32,
) -> Result<Arc<B::View>, String> {
    let desc = ViewDesc {
        dimension: ViewDimension::D2,
        format: Some(HDR_FORMAT),
        mips: mip..mip + 1,
        layers: layer..layer + 1,
    };
    Ok(Arc::new(device.create_view(t, &desc)?))
}

impl<B: RenderBackend> Probes<B> {
    fn make_array(device: &B::Device, size: u32) -> Result<ProbeArray<B>, String> {
        let mips = size.ilog2() + 1;
        let is_webgl = B::NAME == "WebGL 2";
        // Cube array is rendered to directly during GGX prefiltering (all backends support 2D-array slice RTVs).
        let mut desc = TextureDesc::d2(size, size, HDR_FORMAT, Usage::SAMPLED | Usage::RENDER_TARGET);
        (desc.layers, desc.mips) = (6 * SLOTS as u32, mips);
        let texture = device.create_texture(&desc)?;
        let cubes = ViewDesc {
            dimension: ViewDimension::CubeArray,
            format: Some(HDR_FORMAT),
            mips: 0..mips,
            layers: 0..desc.layers,
        };
        let view = device.create_view(&texture, &cubes)?;
        let mut array_face_views = Vec::with_capacity(SLOTS * 6 * mips as usize);
        for layer in 0..desc.layers {
            for mip in 0..mips {
                array_face_views.push(slice_view::<B>(device, &texture, layer, mip)?);
            }
        }

        // On D3D12/Vulkan/WebGPU `raw_cube` is also a render target so faces and base mips render in place with 0
        // intermediate copies; WebGL 2 keeps `raw_cube` sampled-only so it allocates a GL_TEXTURE_CUBE_MAP.
        let raw_usage = if is_webgl { Usage::SAMPLED } else { Usage::SAMPLED | Usage::RENDER_TARGET };
        let mut raw_desc = TextureDesc::d2(size, size, HDR_FORMAT, raw_usage);
        (raw_desc.layers, raw_desc.mips) = (6, mips);
        let raw_cube = device.create_texture(&raw_desc)?;
        let raw_view_desc =
            ViewDesc { dimension: ViewDimension::Cube, format: Some(HDR_FORMAT), mips: 0..mips, layers: 0..6 };
        let raw_cube_view = device.create_view(&raw_cube, &raw_view_desc)?;
        let mut raw_face_views = Vec::with_capacity(6 * mips as usize);
        for face in 0..6u32 {
            for mip in 0..mips {
                raw_face_views.push(slice_view::<B>(device, &raw_cube, face, mip)?);
            }
        }
        let mut raw_cube_mip_views = Vec::new();
        let mut webgl_face_hdr = None;
        let mut webgl_chain_views = Vec::new();
        if !is_webgl {
            raw_cube_mip_views.reserve(mips as usize);
            for mip in 0..mips {
                let d = ViewDesc {
                    dimension: ViewDimension::Cube,
                    format: Some(HDR_FORMAT),
                    mips: mip..mip + 1,
                    layers: 0..6,
                };
                raw_cube_mip_views.push(device.create_view(&raw_cube, &d)?);
            }
        } else {
            let face_desc = TextureDesc::d2(size, size, HDR_FORMAT, Usage::SAMPLED | Usage::RENDER_TARGET);
            let face_tex = device.create_texture(&face_desc)?;
            webgl_face_hdr = Some(Arc::new(device.create_view(&face_tex, &whole(&face_desc))?));
            let mut chain_desc = TextureDesc::d2(size, size, HDR_FORMAT, Usage::SAMPLED | Usage::RENDER_TARGET);
            chain_desc.mips = mips;
            let chain = device.create_texture(&chain_desc)?;
            webgl_chain_views.reserve(mips as usize);
            for mip in 0..mips {
                webgl_chain_views.push(slice_view::<B>(device, &chain, 0, mip)?);
            }
        }
        Ok(ProbeArray {
            view,
            raw_cube_view,
            raw_cube_mip_views,
            raw_face_views,
            array_face_views,
            webgl_face_hdr,
            webgl_chain_views,
            size,
            mips,
        })
    }
}

impl<B: RenderBackend> State<B> {
    /// Draws the cubemaps of the probes view `vp` needs (see [`ProbeSlots::assign`]), and puts them into
    /// `f`. Immediate probes (first frame, changed, baked, scripting) capture all 6 faces at once; already-captured
    /// `EveryFrame` probes time-slice 1 face per frame into `raw_cube` and prefilter on face 5 (backlog G-15.5).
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
            self.reflection.active_timeslice = None;
        }
        let mips = self.reflection.array.as_ref().expect("made").mips;
        let slots = self.reflection.slots.assign(&found);
        let any_immediate = slots.iter().any(|&(_, r)| r == ProbeRedraw::Immediate);
        let any_timeslice = slots.iter().any(|&(_, r)| r == ProbeRedraw::TimeSlice);
        if (any_immediate || any_timeslice)
            && let Some(list) = upload_list.take()
        {
            // Submit world uploads before probe faces sample newly uploaded meshes / lightmaps.
            self.device.submit(list)?;
        }
        if any_immediate {
            // Immediate redraws use `raw_cube`, so cancel any interrupted partial time-slice cycle cleanly.
            self.reflection.active_timeslice = None;
            for (p, &(slot, redraw)) in found.iter().zip(&slots) {
                if redraw == ProbeRedraw::Immediate {
                    self.draw_probe_faces(db, vp, &p.probe, p.pos, slot, 0..6, true)?;
                }
            }
        } else if any_timeslice {
            // Advance one face per frame on the active `EveryFrame` probe (6x lower per-frame cost).
            let active = self.reflection.active_timeslice.and_then(|(cid, slot, face)| {
                found
                    .iter()
                    .zip(&slots)
                    .find(|(p, (s, r))| p.cid == cid && *s == slot && *r == ProbeRedraw::TimeSlice)
                    .map(|(p, _)| (p, slot, face))
            });
            let chosen = match active {
                Some(a) => Some(a),
                None => {
                    let candidates: Vec<_> =
                        found.iter().zip(&slots).filter(|(_, (_, r))| *r == ProbeRedraw::TimeSlice).collect();
                    if candidates.is_empty() {
                        None
                    } else {
                        let pick = self.reflection.timeslice_cursor % candidates.len();
                        self.reflection.timeslice_cursor = self.reflection.timeslice_cursor.wrapping_add(1);
                        let (p, &(slot, _)) = candidates[pick];
                        Some((p, slot, 0usize))
                    }
                }
            };
            if let Some((p, slot, face)) = chosen {
                let finish = face == 5;
                self.draw_probe_faces(db, vp, &p.probe, p.pos, slot, face..face + 1, finish)?;
                self.reflection.active_timeslice = if finish { None } else { Some((p.cid, slot, face + 1)) };
            }
        }
        ProbeSlots::fill(&found, &slots, mips, f);
        Ok(())
    }

    /// Renders `faces` of probe `p` at `pos` directly into `raw_cube` (or via `webgl_face_hdr` on WebGL 2), and
    /// runs GGX prefiltering into `slot` when `prefilter` is true.
    #[allow(clippy::too_many_arguments)]
    fn draw_probe_faces(
        &mut self,
        db: &mut AssetDatabase,
        vp: &ViewParams<'_>,
        p: &ReflectionProbe,
        pos: Vec3,
        slot: usize,
        faces: std::ops::Range<usize>,
        prefilter: bool,
    ) -> Result<(), String> {
        let _p = zengine_platform::profile!("Render.ReflectionProbe");
        let (size, mips, webgl_hdr) = {
            let a = self.reflection.array.as_ref().expect("made");
            (a.size, a.mips as usize, a.webgl_face_hdr.clone())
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
        for face in faces {
            let direct_target = match &webgl_hdr {
                Some(h) => h.clone(),
                None => self.reflection.array.as_ref().expect("made").raw_face_views[face * mips].clone(),
            };
            drawn = self
                .render_view(
                    db,
                    &probes::face_view(vp, p, pos, face),
                    &mut rt,
                    None,
                    None,
                    &empty_probe_cb,
                    Some(&direct_target),
                )
                .map(|_| ());
            if drawn.is_ok()
                && let Some(src) = &webgl_hdr
            {
                let dst = &self.reflection.array.as_ref().expect("made").raw_face_views[face * mips];
                let mut list = self.device.command_list()?;
                list.copy_texture(src, dst);
                drawn = self.device.submit(list).map(|_| ());
            }
            if drawn.is_err() {
                break;
            }
        }
        if drawn.is_ok() && prefilter {
            drawn = self.prefilter_probe(slot);
        }
        self.capture.on = capture_on;
        self.reflection.in_probe = false;
        self.reflection.target = Some(rt);
        drawn
    }

    /// Builds a seamless base mip chain on `raw_cube`, then runs GGX filtered importance sampling directly into
    /// `slot` using pre-cached slice views (0 temporary views, 0 intermediate mip copies on native/WebGPU).
    fn prefilter_probe(&mut self, slot: usize) -> Result<(), String> {
        let State { device, pipelines, reflection: probes, .. } = self;
        let a = probes.array.as_ref().expect("made");
        let (cube_down, prefilter, sampler) = probes.filter.as_ref().expect("made");
        let mips = a.mips as usize;
        let mut list = device.command_list()?;
        list.bind_for_draws();
        let mut fs = Fullscreen::<B> { device, pipelines, sampler: *sampler };
        // Build seamless base mips (1..mips) on the HDR staging cube.
        for mip in 1..a.mips {
            let dst_size = (a.size >> mip).max(1) as f32;
            let mip_u = mip as usize;
            if a.webgl_chain_views.is_empty() {
                // Direct-to-cube mip rendering: sample per-mip Cube view (mip - 1) and render directly into face mip.
                let src_mip_view = &a.raw_cube_mip_views[mip_u - 1];
                for face in 0..6u32 {
                    let to = &a.raw_face_views[face as usize * mips + mip_u];
                    let mut cb = PostCb::zeroed();
                    cb.v[0] = face as f32;
                    cb.v[1] = 0.0; // `src_mip_view` already selects `mip - 1` as its base mip 0
                    cb.v[2] = dst_size;
                    fs.pass(&mut list, cube_down, to, HDR_FORMAT, &cb, &[Some(src_mip_view)])?;
                }
            } else {
                let to = &a.webgl_chain_views[mip_u];
                for face in 0..6u32 {
                    let mut cb = PostCb::zeroed();
                    cb.v[0] = face as f32;
                    cb.v[1] = (mip - 1) as f32;
                    cb.v[2] = dst_size;
                    fs.pass(&mut list, cube_down, to, HDR_FORMAT, &cb, &[Some(&a.raw_cube_view)])?;
                    list.copy_texture(to, &a.raw_face_views[face as usize * mips + mip_u]);
                }
            }
        }
        // GGX prefilter directly into the probe array slot (mip 0 copies sharp base cube directly).
        let max_mip = (a.mips - 1).max(1) as f32;
        for face in 0..6u32 {
            let face_u = face as usize;
            let layer = slot * 6 + face_u;
            list.copy_texture(&a.raw_face_views[face_u * mips], &a.array_face_views[layer * mips]);
            for mip in 1..a.mips {
                let to = &a.array_face_views[layer * mips + mip as usize];
                let mut cb = PostCb::zeroed();
                cb.v[0] = face as f32;
                cb.v[1] = mip as f32 / max_mip;
                cb.v[2] = a.size as f32;
                cb.v[3] = (a.mips - 1) as f32;
                fs.pass(&mut list, prefilter, to, HDR_FORMAT, &cb, &[Some(&a.raw_cube_view)])?;
            }
        }
        device.submit(list)?;
        Ok(())
    }
}
