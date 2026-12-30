//! What both renderers decide alike about a material's own shader: the passes drawn, the variant of each (keywords,
//! virtual textures, instancing, lightmap and g-buffer targets), the fixed-function states of a pass, the object
//! constants and which draws share an instanced run.

use super::draw_list::{DrawGpu, Rec};
use super::*;
use crate::rhi;

/// Where and how the passes of a material are drawn.
pub(super) struct VariantOptions {
    /// Into the main pass (false: into shadow maps).
    pub main: bool,
    pub instanced: bool,
    pub lightmapped: bool,
    /// A skinned renderer, drawn into the main pass.
    pub skinned: bool,
    /// The main pass writes the g-buffer, and with `gi` the targets of screen-space global illumination.
    pub gbuffer: bool,
    pub gi: bool,
    /// The device can do virtual texturing.
    pub virtual_textures: bool,
}

/// Indices of the passes drawn: the forward passes in the main pass, the ShadowCaster pass in shadow maps.
pub(super) fn pass_indices(s: &ShaderAsset, main: bool) -> Vec<usize> {
    match main {
        true => s.forward_passes().map(|(i, _)| i).collect(),
        false => s.shadow_caster().map(|(i, _)| i).into_iter().collect(),
    }
}

/// GrabPasses of the passes `indices`: (index into `indices` they come before, texture, for every object).
pub(super) fn grabs_of(s: &ShaderAsset, indices: &[usize], main: bool) -> Vec<(usize, String, bool)> {
    if !main {
        return Vec::new();
    }
    let grabs = s.passes.iter().enumerate().filter(|(_, p)| !p.grab.is_empty());
    grabs.map(|(i, p)| (indices.iter().filter(|&&f| f < i).count(), p.grab.clone(), p.grab_each)).collect()
}

/// The program of variant `key` from `cache`, made by `build` on first use. What did not build stays None; the errors
/// of a variant all draws need go to the log and `errors` (by shader file, for the editor).
pub(super) fn cached_program<P>(
    cache: &mut zengine_core::FastMap<String, Option<Arc<P>>>,
    errors: &mut HashMap<String, String>,
    key: String,
    s: &ShaderAsset,
    active: &[String],
    build: impl FnOnce() -> Result<P, String>,
) -> Option<Arc<P>> {
    if let Some(p) = cache.get(&key) {
        return p.clone();
    }
    let targets = active.iter().any(|k| k == custom::GBUFFER_TARGETS);
    let lightmap = active.iter().any(|k| k == custom::LIGHTMAP);
    let built = match build() {
        Ok(p) => {
            if !targets {
                errors.remove(&s.path);
            }
            Some(Arc::new(p))
        }
        // The g-buffer variants are optional: draws without one take the plain variant.
        Err(e) if targets => {
            if e != custom::NO_GBUFFER_VARIANT {
                log_warn!("Shader '{}' is drawn without its g-buffer targets:\n{e}", s.name);
            }
            None
        }
        // So are the lightmap variants: lightmapped objects then take the probes' light.
        Err(e) if lightmap => {
            log_warn!("Shader '{}' draws lightmapped objects without their lightmaps:\n{e}", s.name);
            None
        }
        Err(e) => {
            log_error!("Shader '{}' failed to compile:\n{e}", s.name);
            errors.insert(s.path.clone(), e);
            None
        }
    };
    cache.insert(key, built.clone());
    built
}

/// The program of pass `pass` for draws with renderer keywords `keywords`; `program` gives the one of a keyword list
/// (see [`cached_program`]). None when the shader cannot be used.
pub(super) fn pick_variant<P>(
    s: &ShaderAsset,
    mat: &Material,
    keywords: &[String],
    pass: usize,
    options: &VariantOptions,
    mut program: impl FnMut(&[String]) -> Option<Arc<P>>,
) -> Option<Arc<P>> {
    // A build's player draws with the variants it shipped (the closest one for stripped keywords).
    let mut active =
        zengine_rhi::manifest::shipped_variant(&s.path, pass, custom::active_keywords(s, pass, mat, keywords));
    // Virtual texture properties as ordinary textures where the device cannot do virtual texturing.
    if !options.virtual_textures && s.properties.iter().any(|p| p.virtual_texture) {
        active.push("ZE_VT_FALLBACK".into());
    }
    if options.instanced {
        active.push(custom::INSTANCING.into());
    }
    if options.skinned {
        active.push(custom::SKINNED.into());
    }
    let p = &s.passes[pass];
    // A lightmapped object: the lightmap variant, the plain one when it does not build.
    let tries: &[bool] =
        if options.lightmapped && options.main && custom::takes_lightmap(s, p) { &[true, false] } else { &[false] };
    for &lightmap in tries {
        let mut base = active.clone();
        if lightmap {
            base.push(custom::LIGHTMAP.into());
        }
        // Into the main pass: the variant that writes the surface's g-buffer targets where the pass has one.
        let mut chosen = None;
        if options.main && options.gbuffer && custom::takes_gbuffer(p) {
            let mut with = base.clone();
            with.push(custom::GBUFFER_TARGETS.into());
            if options.gi {
                with.push(custom::GI_TARGETS.into());
            }
            chosen = program(&with);
        }
        if chosen.is_none() {
            chosen = program(&base);
        }
        if chosen.is_some() {
            return chosen;
        }
    }
    None
}

/// The vertex streams of a variant with these input locations (`instance`: of an instanced draw, `skin`: of a
/// skinned one).
pub(super) fn vertex_kind(
    inputs: [u8; 3],
    instance: Option<[u8; 7]>,
    lightmap: Option<u8>,
    skin: Option<[u8; 3]>,
) -> VertexKind {
    match (instance, lightmap, skin) {
        (_, _, Some(skin)) => VertexKind::MeshMappedSkinned(inputs, skin),
        (Some(rows), _, None) => VertexKind::MeshMappedInstanced(inputs, rows),
        (None, Some(uv), None) => VertexKind::MeshMappedLightmapped(inputs, uv),
        (None, None, None) => VertexKind::MeshMapped(inputs),
    }
}

/// Sets the states of pass `pass` of `s` for material `mat` in `key`; the stencil reference value goes with each draw.
pub(super) fn set_pass_states(key: &mut PipelineKey, s: &ShaderAsset, mat: &Material, pass: usize, main: bool) -> u32 {
    let p = &s.passes[pass];
    key.cull = match p.cull {
        0 => rhi::Cull::None,
        1 => rhi::Cull::Front,
        _ => rhi::Cull::Back,
    };
    key.blend = match p.blend {
        1 => Blend::Alpha,
        2 => Blend::Additive,
        3 => Blend::Premultiplied,
        _ => Blend::Opaque,
    };
    key.depth_mode = match (p.ztest, p.zwrite) {
        (0, true) => DepthMode::TestWrite,
        (0, false) => DepthMode::Test,
        (1, true) => DepthMode::AlwaysWrite,
        (1, false) => DepthMode::Off,
        (z, write) => DepthMode::Compare(ZTEST_COMPARE[z.clamp(0, 7) as usize], write),
    };
    key.color_mask = p.color_mask;
    // Stencil: numbers or material properties.
    let mut stencil_ref = 0;
    if let (Some(st), true) = (&p.stencil, main) {
        let n = |v: &crate::shader::StencilValue| custom::stencil_number(s, mat, v);
        stencil_ref = n(&st.reference) & 255;
        if n(&st.comp) != 0 {
            key.stencil = Some(crate::program::StencilKey::from_unity(
                n(&st.comp),
                n(&st.pass),
                n(&st.fail),
                n(&st.zfail),
                n(&st.read_mask),
                n(&st.write_mask),
            ));
        }
    }
    key.depth_bias = p.offset[1] as i32;
    key.slope_bias_milli = (p.offset[0] * 1000.0) as i32;
    if !main {
        // Shadow maps: the casters' bias on top, the fragment stage kept for clip().
        key.blend = Blend::Opaque;
        key.depth_bias += SHADOW_BIAS;
        key.slope_bias_milli += SHADOW_SLOPE_BIAS_MILLI;
        key.depth_only_fragment = true;
    }
    stencil_ref
}

/// The object constants of a draw of its own (`lightmap`: the rectangle of a lightmapped one).
pub(super) fn object_constants<G: DrawGpu>(r: &Rec<G>, lightmap: Option<[f32; 4]>) -> ObjectCb {
    let mut o = ObjectCb::zeroed();
    o.world = cb::mat(&r.world);
    o.world_inv_t = cb::mat(&r.normal);
    o.tint = cb::color(r.tint);
    o.lod_fade = [1.0, 0.0, if r.receive_shadows { 0.0 } else { 1.0 }, if lightmap.is_some() { 1.0 } else { 0.0 }];
    if let Some(st) = lightmap {
        o.lightmap_st = st;
    }
    o
}

/// The object constants an instanced run shares (`r`: one of its draws).
pub(super) fn run_object_constants<G: DrawGpu>(r: &Rec<G>) -> ObjectCb {
    let mut o = ObjectCb::zeroed();
    o.tint = cb::color(r.tint);
    o.lod_fade = [1.0, 0.0, if r.receive_shadows { 0.0 } else { 1.0 }, 0.0];
    o
}

/// Whether the shaders of two draws let them share an instanced run: none, or one that declares instancing, without a
/// renderer's own properties.
pub(super) fn share_run<G: DrawGpu>(a: &Item, b: &Item, ra: &Rec<G>, rb: &Rec<G>) -> bool {
    match (&a.shader, &b.shader) {
        (None, None) => true,
        (Some(x), Some(y)) => {
            Arc::ptr_eq(x, y)
                && x.instanced_forward()
                && ra.block.is_none()
                && rb.block.is_none()
                && ra.keywords == rb.keywords
        }
        _ => false,
    }
}
