//! Constant buffer layouts shared with the HLSL (`shaders/zengine.hlsl`, `shaders/builtin.hlsl`). Matrices are
//! row-major (`row_major float4x4`), the engine's `Mat4` as it is in memory.

use bytemuck::{Pod, Zeroable};
use zengine_math::{Color, Mat4};

pub fn mat(m: &Mat4) -> [f32; 16] {
    bytemuck::cast(m.m)
}

/// True when all RGBA components of `c` are finite and lie in `[0, 1]` (losslessly packable to RGBA8).
#[inline]
pub fn tint_packable(c: Color) -> bool {
    c.r.is_finite()
        && c.g.is_finite()
        && c.b.is_finite()
        && c.a.is_finite()
        && (0.0..=1.0).contains(&c.r)
        && (0.0..=1.0).contains(&c.g)
        && (0.0..=1.0).contains(&c.b)
        && (0.0..=1.0).contains(&c.a)
}

/// Packs an RGBA8 tint into two exact finite IEEE-754 integers in `[0, 65535]`: `(RG, BA)`.
#[inline]
pub fn pack_tint_pair(c: Color) -> (f32, f32) {
    let q = |v: f32| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u32;
    let rg = (q(c.r) << 8) | q(c.g);
    let ba = (q(c.b) << 8) | q(c.a);
    (rg as f32, ba as f32)
}

/// Encodes an affine world matrix for GPU culling (`WorldMatrix`), packing a non-white tint into `r0.w` (flag),
/// `r1.w` (`RG`), and `r2.w` (`BA`) so `CSInstanceCull` / `CSOcclusionBatch*` expand it into `InstanceData`.
#[inline]
pub fn mat_with_tint(m: &Mat4, tint: Color) -> [f32; 16] {
    let mut out = mat(m);
    if tint != Color::WHITE {
        let (rg, ba) = pack_tint_pair(tint);
        out[3] = 1.0;
        out[7] = rg;
        out[11] = ba;
    }
    out
}

pub fn color(c: Color) -> [f32; 4] {
    [c.r, c.g, c.b, c.a]
}

/// Exact sRGB -> linear transfer matching HLSL `ToLinear` (used on CPU to pre-linearize FrameCb/MaterialCb colors).
#[inline]
pub fn srgb_to_linear(c: f32) -> f32 {
    let c = c.max(0.0);
    if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
}

/// Converts authored sRGB RGB channels to linear while preserving linear alpha.
#[inline]
pub fn color_linear(c: Color) -> [f32; 4] {
    [srgb_to_linear(c.r), srgb_to_linear(c.g), srgb_to_linear(c.b), c.a]
}

/// Converts authored sRGB RGB channels to `sqrt(linear)` so perceptual sky gradients interpolate accurately and
/// convert to linear with a single `c * c` multiply instead of `ToLinear` (`pow(..., 2.4)`).
#[inline]
pub fn color_sqrt_linear(c: Color) -> [f32; 4] {
    [srgb_to_linear(c.r).sqrt(), srgb_to_linear(c.g).sqrt(), srgb_to_linear(c.b).sqrt(), c.a]
}

pub const MAX_LIGHTS: usize = 8;
/// Slices of the point and spot lights' shadow map at most (grown to what a view needs).
pub const LOCAL_SHADOW_SLICES: usize = 64;
pub const SHADOW_CASCADES: usize = 4;
/// Reflection probes a view samples.
pub const VIEW_PROBES: usize = 4;
/// Baked light probe grids a view can use (`giMin` and the others in zengine.hlsl). WebGL builds visit exactly 8 slots
/// (`ZENGINE_EACH_LIGHT`).
pub const VIEW_GRIDS: usize = 8;

#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
pub struct FrameCb {
    pub view_proj: [f32; 16],
    pub inv_view_proj: [f32; 16],
    pub light_view_proj: [f32; 16],
    pub camera_pos: [f32; 4],
    pub ambient: [f32; 4],
    pub sky_top: [f32; 4],
    pub sky_horizon: [f32; 4],
    pub sky_ground: [f32; 4],
    pub light_pos: [[f32; 4]; MAX_LIGHTS],
    pub light_color: [[f32; 4]; MAX_LIGHTS],
    pub light_dir: [[f32; 4]; MAX_LIGHTS],
    pub params: [f32; 4],
    pub fog_color: [f32; 4],
    pub fog_params: [f32; 4],
    pub sky_params: [f32; 4],
    pub debug_params: [f32; 4],
    pub time_params: [f32; 4],
    pub light_shadow: [[f32; 4]; MAX_LIGHTS],
    pub shadow_params: [f32; 4],
    pub cascade_vp: [[f32; 16]; SHADOW_CASCADES],
    pub cascade_splits: [f32; 4],
    pub cascade_params: [f32; 4],
    pub cascade_texel: [f32; 4],
    pub camera_fwd: [f32; 4],
    /// Reflection probes: world box, capture position (w intensity), x cube array index, y blend distance,
    /// z box projection, w highest mip; probe_count.x is how many.
    pub probe_min: [[f32; 4]; VIEW_PROBES],
    pub probe_max: [[f32; 4]; VIEW_PROBES],
    pub probe_pos: [[f32; 4]; VIEW_PROBES],
    pub probe_params: [[f32; 4]; VIEW_PROBES],
    pub probe_count: [f32; 4],
    /// Baked light probe grids, finest first: box (min.w probe spacing), where the first probe is in the textures and
    /// how far from there the last one is, how far off a surface it is sampled per axis; gi_count.x is how many.
    /// gi_first.w: first column of what real-time grids know about walls in their cells (0: nothing).
    pub gi_min: [[f32; 4]; VIEW_GRIDS],
    pub gi_max: [[f32; 4]; VIEW_GRIDS],
    pub gi_first: [[f32; 4]; VIEW_GRIDS],
    pub gi_extent: [[f32; 4]; VIEW_GRIDS],
    pub gi_bias: [[f32; 4]; VIEW_GRIDS],
    pub gi_count: [f32; 4],
    /// Soft shadows per light: x the light's size (radius of a point / spot light, tan of half the angular diameter
    /// of a directional one; 0: hard), y z near and far plane of its shadow map, w tan of its half field of view.
    pub light_soft: [[f32; 4]; MAX_LIGHTS],
    /// Directional shadow cascades: world width and depth range of each.
    pub cascade_extent: [f32; 4],
    pub cascade_depth: [f32; 4],
    /// Ambient light from the sky per channel, as coefficients of (1, n), where sky_params.w > 0.
    pub sky_ambient: [[f32; 4]; 3],
    /// Spot edge and falloff per light: x y scale and offset of the cosine off the axis, z 1 by the inverse square.
    pub light_cone: [[f32; 4]; MAX_LIGHTS],
    /// The light grid (native builds): x depth its slices start from, y slices per doubling of depth, z point and spot
    /// lights, w row of the first shadow view-projection in the light buffer.
    pub light_grid: [f32; 4],
    /// Height fog & aerial perspective: x height falloff (0 = uniform), y base height, z sun scatter intensity,
    /// w scatter exponent.
    pub fog_height_params: [f32; 4],
    /// Screen-space contact shadows: x enabled (0/1), y length (world), z thickness (world), w strength.
    pub contact_shadow_params: [f32; 4],
}

#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
pub struct ObjectCb {
    pub world: [f32; 16],
    pub world_inv_t: [f32; 16],
    pub tint: [f32; 4],
    /// x part of the pixels kept (LOD cross-fade), y complementary pattern, z no shadows, w lightmapped.
    pub lod_fade: [f32; 4],
    /// Lightmap UV transform: lightmap UV * xy + zw.
    pub lightmap_st: [f32; 4],
}

#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
pub struct MaterialCb {
    pub color: [f32; 4],
    pub emission: [f32; 4],
    pub misc: [f32; 4],
    pub tiling: [f32; 4],
    pub misc2: [f32; 4],
    pub misc3: [f32; 4],
    pub misc4: [f32; 4],
    pub misc5: [f32; 4],
    pub style: [[f32; 4]; 4],
}

/// Entry of the GPU material table (`t34`) for bindless built-in draws (`ZENGINE_BINDLESS`).
#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
pub struct BindlessMaterial {
    pub cb: MaterialCb,
    /// Bindless SRV indices: albedo, normal, metallic-roughness, occlusion.
    pub tex0: [u32; 4],
    /// Bindless SRV indices: emission, detail albedo, detail normal, detail mask.
    pub tex1: [u32; 4],
}

const _: () = assert!(size_of::<BindlessMaterial>() == 224);

#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
pub struct PostCb {
    /// p0..p9
    pub v: [f32; 40],
    pub inv_view_proj: [f32; 16],
    pub view_proj: [f32; 16],
    pub prev_view_proj: [f32; 16],
    /// p10 (screen-space reflections)
    pub p10: [f32; 4],
    /// p11..p14 (screen-space ray-traced global illumination)
    pub gi: [f32; 16],
    /// p15 (lens distortion: intensity, scale, center.x, center.y)
    pub p15: [f32; 4],
    /// p16 (contact shadows: x enabled, y length, z thickness, w strength)
    pub p16: [f32; 4],
    /// p17 (primary directional light direction toward light, w = 1 if directional light present)
    pub p17: [f32; 4],
}

/// One instance of an instanced draw (VSMeshInst): world rows, then the first three rows of the inverse transpose.
/// `normal[3]` stores the bindless material id (bit-cast `u32`), while `normal[7]` and `normal[11]` store the
/// packed RGBA8 per-instance tint as exact finite integers (`RG` and `BA` in `[0, 65535]`, white = `65535.0`).
#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
pub struct InstanceData {
    pub world: [f32; 16],
    pub normal: [f32; 12],
}

impl InstanceData {
    pub fn new(world: &Mat4, normals: Option<&Mat4>) -> Self {
        Self::with_tint(world, normals, Color::WHITE)
    }

    pub fn with_tint(world: &Mat4, normals: Option<&Mat4>, tint: Color) -> Self {
        let mut d = InstanceData { world: mat(world), normal: [0.0; 12] };
        if let Some(n) = normals {
            for r in 0..3 {
                d.normal[r * 4..r * 4 + 4].copy_from_slice(&n.m[r]);
            }
        }
        let (rg, ba) = pack_tint_pair(tint);
        d.normal[7] = rg;
        d.normal[11] = ba;
        d
    }

    pub fn with_material(world: &Mat4, normals: Option<&Mat4>, material: u32) -> Self {
        Self::with_material_tint(world, normals, material, Color::WHITE)
    }

    pub fn with_material_tint(world: &Mat4, normals: Option<&Mat4>, material: u32, tint: Color) -> Self {
        let mut d = Self::with_tint(world, normals, tint);
        d.normal[3] = f32::from_bits(material);
        d
    }
}

/// One instance of a bindless lightmapped instanced draw (`VSMeshLMInst`): world rows, inverse-transpose rows
/// (packing material id in `normal[3]` and lightmap atlas bindless index in `normal[7]`), and lightmap UV transform.
#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
pub struct LmInstanceData {
    pub world: [f32; 16],
    pub normal: [f32; 12],
    pub lightmap_st: [f32; 4],
}

const _: () = assert!(size_of::<LmInstanceData>() == 128);

impl LmInstanceData {
    pub fn new(world: &Mat4, normals: &Mat4, material: u32, lm_atlas: u32, lightmap_st: [f32; 4]) -> Self {
        let mut normal = [0.0; 12];
        for r in 0..3 {
            normal[r * 4..r * 4 + 4].copy_from_slice(&normals.m[r]);
        }
        normal[3] = f32::from_bits(material);
        normal[7] = f32::from_bits(lm_atlas);
        LmInstanceData { world: mat(world), normal, lightmap_st }
    }
}

#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
pub struct LineVertex {
    pub pos: [f32; 3],
    pub color: [f32; 4],
}

#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
pub struct SpriteVertex {
    pub pos: [f32; 3],
    pub uv: [f32; 2],
    pub color: [f32; 4],
}

/// A particle drawn as a camera-facing quad (the vertex shader makes its corners).
#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
pub struct ParticleInstance {
    /// World position, w: half the quad's size.
    pub centre: [f32; 4],
    /// Linear colour and alpha.
    pub color: [f32; 4],
    /// Rotation in the view plane (radians).
    pub angle: f32,
}

/// The camera's right and up axes in the world (`BillboardCB`, b6).
#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
pub struct BillboardCb {
    pub right: [f32; 4],
    pub up: [f32; 4],
}

/// A sprite or tile vertex lit by 2D lights: the sprite's world x axis (xy) and its flips (z, w: -1 flipped).
#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
pub struct SpriteLitVertex {
    pub pos: [f32; 3],
    pub uv: [f32; 2],
    pub color: [f32; 4],
    pub axis: [f32; 4],
}

/// Texels per 2D light in the `l2dData` Rgba32Float data texture (pos, color, shape, dir, layers, vol/bounds).
pub const LIGHT2D_TEXELS_PER_LIGHT: u32 = 6;
/// Width of the `l2dPolyTex` Rg32Float polygon-points texture (points packed row-major, no hard cap).
pub const LIGHT2D_POLY_TEX_WIDTH: u32 = 256;
/// Distinct cookie texture slots bound in a single 2D-lit pass (lights sharing a cookie reuse one slot).
pub const LIGHT2D_COOKIE_SLOTS: usize = 8;

/// Header constant buffer for the 2D light list (b5); per-light records live in `l2dData` (t25) and
/// freeform polygon points live in `l2dPolyTex` (t26), removing the old 16-light / 256-point limits.
#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
pub struct Light2dCb {
    /// x: light count, y: shadow map bins, z: shadow rows, w: cookie slots
    pub count: [f32; 4],
    /// Sorting layers targeted by at least one light (8 bits per float, layers 0..31).
    pub lit_layers: [f32; 4],
    /// x: 1 when screen-space 2D Radiance Cascades GI (`l2dRcGi`, t36) is active, y/z/w reserved.
    pub rc2d: [f32; 4],
}

/// pow(c, 2.2) for vertex colours (sprites, tiles, particles): a table with linear interpolation over [0, 1]
/// (error far below one 8-bit step), the exact function outside it.
pub fn gamma_to_linear(c: f32) -> f32 {
    use std::sync::LazyLock;
    const STEPS: usize = 4096;
    static TABLE: LazyLock<Vec<f32>> =
        LazyLock::new(|| (0..=STEPS + 1).map(|i| (i.min(STEPS) as f32 / STEPS as f32).powf(2.2)).collect());
    if c.is_nan() || c <= 0.0 {
        return 0.0;
    }
    if c == 1.0 {
        return 1.0;
    }
    if c > 1.0 {
        return c.powf(2.2);
    }
    let x = c * STEPS as f32;
    let i = x as usize;
    let f = x - i as f32;
    TABLE[i] + (TABLE[i + 1] - TABLE[i]) * f
}
