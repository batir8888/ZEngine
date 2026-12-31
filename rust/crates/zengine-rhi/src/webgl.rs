//! WebGL 2 backend: web builds where the browser gives the page no WebGPU device, with the same interface as
//! `webgpu.rs`, directly over Emscripten's OpenGL ES 3.0 (`webgl/gl.rs`, the page canvas's WebGL 2 context):
//! command lists, textures with views, samplers, uploads, clears, read-back and draws of programs linked from the
//! GLSL ES 3.00 the build made of every stage ([`crate::glsl`]), and the canvas as a swap chain. No compute: the
//! renderer runs in its mode without compute ([`crate::program::set_no_compute`]).
//!
//! GLSL ES 3.00 has no binding qualifiers: after linking, each uniform block goes to the binding point of the constant
//! buffer register it stands for and each combined sampler to a texture unit of its own, which a draw fills with the
//! view of its texture register and the sampler object of its sampler register (a NEAREST one for textures only
//! loaded from). naga's GLSL flips Y in clip space and maps depth to OpenGL's -1..1: images keep D3D's rows (the first
//! at the top, at offset 0), so viewports, scissors and fragment coordinates are D3D's numbers, and D3D's clockwise
//! front faces are counter-clockwise here. Presenting flips the back buffer onto the canvas.
//!
//! WebGL has no views of a texture in another format: a texture also viewed in its sRGB or linear twin is stored in
//! its sRGB form, and its linear views read it decoded ([`View::decoded`]; the UI pass encodes what it draws from
//! them). Whether a texture is 2D, an array, a cube or 3D is fixed when it is made; a draw whose shader samples it as
//! another kind reads a blank texture instead (logged once).
//!
//! Lists record commands and play them at submit: a list's constants and vertex data go to the GPU in one upload
//! each, and the state a list sets is applied at each draw against what the context has bound. A fence follows every
//! list; [`Device::reached`] polls them (a browser cannot wait for the GPU). A [`BufferUsage::MAP_READ`] buffer a list
//! copied into is read with `getBufferSubData` once the list is done ([`Device::read_buffer_now`]).

use std::collections::{HashMap, HashSet};
use std::ffi::{CStr, c_char, c_int};
use std::hash::{Hash, Hasher};
use std::ops::{Deref, Range};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

mod gl;
use self::gl as glow;
use smallvec::SmallVec;

use crate::dxc::MAX_CB_SLOTS;
use crate::glsl::{GlslStage, SamplerDim, SamplerKind};
use crate::program::{PipelineKey, RenderStates};
use crate::rhi::{
    Address, BlendFactor, BlendOp, BlendState, BufferUsage, ColorTarget, Compare, Cull, DepthState, Dimension, Filter,
    Format, PipelineDesc, SamplerDesc, StencilOp, TextureDesc, Topology, Usage, VertexBufferLayout, VertexFormat,
    ViewDesc, ViewDimension,
};

/// Bytes past the end of a list's constants: a uniform block binding shows the shader its whole block, which may be
/// longer than the constants written last.
const CHUNK_TAIL: usize = 65536;
/// Texture registers `t0..` a draw can use.
pub const SRV_SLOTS: u32 = 48;
/// Sampler registers `s0..`.
pub const SAMPLER_SLOTS: u32 = 16;
/// Storage registers `u0..` (WebGL 2 has no storage: bindings there are ignored).
pub const UAV_SLOTS: u32 = 16;
/// Vertex attribute locations (WebGL 2 guarantees 16).
const ATTRIBUTES: usize = 16;
/// Texture units a program may use (WebGL 2 guarantees 32 for both stages together).
const UNITS: usize = 32;

/// The API's name, for users.
pub const NAME: &str = "WebGL 2";
/// WebGL 2 has no render bundles.
pub const SUPPORTS_BUNDLES: bool = false;
pub type RenderBundle = ();

/// A render program's code as [`PipelineCache`] takes it.
pub type Program = GlslProgram;

const NO_WAIT: &str = "WebGL 2: a browser page cannot wait for the GPU";

/// `EmscriptenWebGLContextAttributes` (`html5_webgl.h`).
#[repr(C)]
struct ContextAttributes {
    alpha: bool,
    depth: bool,
    stencil: bool,
    antialias: bool,
    premultiplied_alpha: bool,
    preserve_drawing_buffer: bool,
    power_preference: c_int,
    fail_if_major_performance_caveat: bool,
    major_version: c_int,
    minor_version: c_int,
    enable_extensions_by_default: bool,
    explicit_swap_control: bool,
    proxy_context_to_main_thread: c_int,
    render_via_offscreen_back_buffer: bool,
    desynchronized: bool,
}

unsafe extern "C" {
    fn emscripten_webgl_init_context_attributes(attributes: *mut ContextAttributes);
    fn emscripten_webgl_create_context(target: *const c_char, attributes: *const ContextAttributes) -> isize;
    fn emscripten_webgl_make_context_current(context: isize) -> c_int;
    fn emscripten_webgl_enable_extension(context: isize, extension: *const c_char) -> bool;
    fn emscripten_webgl_get_drawing_buffer_size(context: isize, width: *mut c_int, height: *mut c_int) -> c_int;
    fn emscripten_run_script_int(script: *const c_char) -> c_int;
    fn emscripten_run_script_string(script: *const c_char) -> *const c_char;
    /// `EXT_polygon_offset_clamp`.
    fn glPolygonOffsetClampEXT(factor: f32, units: f32, clamp: f32);
}

/// `EXT_texture_filter_anisotropic`.
const TEXTURE_MAX_ANISOTROPY: u32 = 0x84FE;
/// `WEBGL_compressed_texture_s3tc` (+ `_srgb`), `EXT_texture_compression_rgtc`, `EXT_texture_compression_bptc`,
/// `WEBGL_compressed_texture_etc`, `WEBGL_compressed_texture_astc`.
const RGBA_S3TC_DXT1: u32 = 0x83F1;
const RGBA_S3TC_DXT5: u32 = 0x83F3;
const SRGB_ALPHA_S3TC_DXT1: u32 = 0x8C4D;
const SRGB_ALPHA_S3TC_DXT5: u32 = 0x8C4F;
const RED_RGTC1: u32 = 0x8DBB;
const RG_RGTC2: u32 = 0x8DBD;
const RGBA_BPTC_UNORM: u32 = 0x8E8C;
const SRGB_ALPHA_BPTC_UNORM: u32 = 0x8E8D;
const RGB_BPTC_UNSIGNED_FLOAT: u32 = 0x8E8F;
const R11_EAC: u32 = 0x9270;
const RG11_EAC: u32 = 0x9272;
const RGB8_ETC2: u32 = 0x9274;
const SRGB8_ETC2: u32 = 0x9275;
const RGBA8_ETC2_EAC: u32 = 0x9278;
const SRGB8_ALPHA8_ETC2_EAC: u32 = 0x9279;
const RGBA_ASTC_4X4: u32 = 0x93B0;
const SRGB8_ALPHA8_ASTC_4X4: u32 = 0x93D0;

/// A stage as pipelines take it: the GLSL the build made of it ([`crate::glsl`]) with DXC's listing of the same stage
/// as DXIL, which is what the renderer reflects on every backend. Both compiled with [`crate::program::WEBGL_DEFINES`].
pub fn compile_stage(
    source: &str,
    entry: &str,
    stage: crate::dxc::Stage,
    defines: &[String],
) -> Result<(Vec<u8>, String), String> {
    let defines = crate::program::webgl_defines(defines);
    let code = crate::program::shipped_glsl(source, entry, stage, &defines)?;
    let listing = crate::program::shipped_reflection(source, entry, stage, &defines)?;
    Ok((code, listing))
}

/// [`compile_stage`] keyed by precomputed [`crate::program::source_hash`].
pub fn compile_stage_hashed(
    source_hash: u64,
    entry: &str,
    stage: crate::dxc::Stage,
    defines: &[String],
) -> Result<(Vec<u8>, String), String> {
    let defines = crate::program::webgl_defines(defines);
    let code = crate::program::shipped_glsl_hashed(source_hash, entry, stage, &defines)?;
    let listing = crate::program::shipped_reflection_hashed(source_hash, entry, stage, &defines)?;
    Ok((code, listing))
}

/// Browsers have no ray queries.
pub fn compile_ray_kernel(_source: &str, _entry: &str, _defines: &[String]) -> Result<(Vec<u8>, String), String> {
    Err("WebGL 2 has no ray queries".into())
}

/// GL's internal format, and the format and type of uploads, of a format as stored (`None` for compressed formats).
fn gl_format(f: Format) -> (u32, Option<(u32, u32)>) {
    let plain = |internal, format, ty| (internal, Some((format, ty)));
    match f {
        Format::R8Unorm => plain(glow::R8, glow::RED, glow::UNSIGNED_BYTE),
        Format::Rg8Unorm => plain(glow::RG8, glow::RG, glow::UNSIGNED_BYTE),
        Format::Rgba8Unorm | Format::Bgra8Unorm => plain(glow::RGBA8, glow::RGBA, glow::UNSIGNED_BYTE),
        Format::Rgba8UnormSrgb | Format::Bgra8UnormSrgb => plain(glow::SRGB8_ALPHA8, glow::RGBA, glow::UNSIGNED_BYTE),
        Format::R16Float => plain(glow::R16F, glow::RED, glow::HALF_FLOAT),
        Format::Rg16Float => plain(glow::RG16F, glow::RG, glow::HALF_FLOAT),
        Format::Rgba16Float => plain(glow::RGBA16F, glow::RGBA, glow::HALF_FLOAT),
        Format::R11G11B10Float => plain(glow::R11F_G11F_B10F, glow::RGB, glow::UNSIGNED_INT_10F_11F_11F_REV),
        Format::Rgb9e5 => plain(glow::RGB9_E5, glow::RGB, glow::UNSIGNED_INT_5_9_9_9_REV),
        Format::R32Float => plain(glow::R32F, glow::RED, glow::FLOAT),
        Format::Rg32Float => plain(glow::RG32F, glow::RG, glow::FLOAT),
        Format::Rgba32Float => plain(glow::RGBA32F, glow::RGBA, glow::FLOAT),
        Format::R32Uint => plain(glow::R32UI, glow::RED_INTEGER, glow::UNSIGNED_INT),
        Format::Depth32Float => plain(glow::DEPTH_COMPONENT32F, glow::DEPTH_COMPONENT, glow::FLOAT),
        Format::Depth24Stencil8 => plain(glow::DEPTH24_STENCIL8, glow::DEPTH_STENCIL, glow::UNSIGNED_INT_24_8),
        Format::Depth32FloatStencil8 => {
            plain(glow::DEPTH32F_STENCIL8, glow::DEPTH_STENCIL, glow::FLOAT_32_UNSIGNED_INT_24_8_REV)
        }
        Format::Bc1 => (RGBA_S3TC_DXT1, None),
        Format::Bc1Srgb => (SRGB_ALPHA_S3TC_DXT1, None),
        Format::Bc3 => (RGBA_S3TC_DXT5, None),
        Format::Bc3Srgb => (SRGB_ALPHA_S3TC_DXT5, None),
        Format::Bc4 => (RED_RGTC1, None),
        Format::Bc5 => (RG_RGTC2, None),
        Format::Bc6h => (RGB_BPTC_UNSIGNED_FLOAT, None),
        Format::Bc7 => (RGBA_BPTC_UNORM, None),
        Format::Bc7Srgb => (SRGB_ALPHA_BPTC_UNORM, None),
        Format::Etc2Rgb => (RGB8_ETC2, None),
        Format::Etc2RgbSrgb => (SRGB8_ETC2, None),
        Format::Etc2Rgba => (RGBA8_ETC2_EAC, None),
        Format::Etc2RgbaSrgb => (SRGB8_ALPHA8_ETC2_EAC, None),
        Format::EacR => (R11_EAC, None),
        Format::EacRg => (RG11_EAC, None),
        Format::Astc4x4 => (RGBA_ASTC_4X4, None),
        Format::Astc4x4Srgb => (SRGB8_ALPHA8_ASTC_4X4, None),
    }
}

fn is_bgra(f: Format) -> bool {
    matches!(f, Format::Bgra8Unorm | Format::Bgra8UnormSrgb)
}

/// Formats sampled without filtering: depth without a comparison, integers, and 32-bit floats unless the context
/// filters them (`OES_texture_float_linear`).
fn unfilterable(f: Format, float_linear: bool) -> bool {
    f.is_depth()
        || f == Format::R32Uint
        || (!float_linear && matches!(f, Format::R32Float | Format::Rg32Float | Format::Rgba32Float))
}

fn compare(c: Compare) -> u32 {
    match c {
        Compare::Never => glow::NEVER,
        Compare::Less => glow::LESS,
        Compare::Equal => glow::EQUAL,
        Compare::LessEqual => glow::LEQUAL,
        Compare::Greater => glow::GREATER,
        Compare::NotEqual => glow::NOTEQUAL,
        Compare::GreaterEqual => glow::GEQUAL,
        Compare::Always => glow::ALWAYS,
    }
}

fn address(a: Address) -> i32 {
    // WebGL has no border colours: the edge texels stand in (a shadow map's edge reads its own depth).
    (match a {
        Address::Repeat => glow::REPEAT,
        Address::Mirror => glow::MIRRORED_REPEAT,
        Address::Clamp | Address::Border | Address::BorderWhite => glow::CLAMP_TO_EDGE,
    }) as i32
}

fn blend_factor(f: BlendFactor) -> u32 {
    match f {
        BlendFactor::Zero => glow::ZERO,
        BlendFactor::One => glow::ONE,
        BlendFactor::SrcAlpha => glow::SRC_ALPHA,
        BlendFactor::OneMinusSrcAlpha => glow::ONE_MINUS_SRC_ALPHA,
        BlendFactor::DstAlpha => glow::DST_ALPHA,
        BlendFactor::OneMinusDstAlpha => glow::ONE_MINUS_DST_ALPHA,
        BlendFactor::SrcColor => glow::SRC_COLOR,
        BlendFactor::OneMinusSrcColor => glow::ONE_MINUS_SRC_COLOR,
        BlendFactor::DstColor => glow::DST_COLOR,
        BlendFactor::OneMinusDstColor => glow::ONE_MINUS_DST_COLOR,
    }
}

fn blend_op(o: BlendOp) -> u32 {
    match o {
        BlendOp::Add => glow::FUNC_ADD,
        BlendOp::Subtract => glow::FUNC_SUBTRACT,
        BlendOp::ReverseSubtract => glow::FUNC_REVERSE_SUBTRACT,
        BlendOp::Min => glow::MIN,
        BlendOp::Max => glow::MAX,
    }
}

fn stencil_op(o: StencilOp) -> u32 {
    match o {
        StencilOp::Keep => glow::KEEP,
        StencilOp::Zero => glow::ZERO,
        StencilOp::Replace => glow::REPLACE,
        StencilOp::IncrementClamp => glow::INCR,
        StencilOp::DecrementClamp => glow::DECR,
        StencilOp::Invert => glow::INVERT,
        StencilOp::IncrementWrap => glow::INCR_WRAP,
        StencilOp::DecrementWrap => glow::DECR_WRAP,
    }
}

fn topology(t: Topology) -> u32 {
    match t {
        Topology::TriangleList => glow::TRIANGLES,
        Topology::TriangleStrip => glow::TRIANGLE_STRIP,
        Topology::LineList => glow::LINES,
        Topology::LineStrip => glow::LINE_STRIP,
        Topology::PointList => glow::POINTS,
    }
}

/// Components and type of a vertex format, and whether the shader reads it as integers.
fn vertex_format(f: VertexFormat) -> (i32, u32, bool) {
    match f {
        VertexFormat::Float32 => (1, glow::FLOAT, false),
        VertexFormat::Float32x2 => (2, glow::FLOAT, false),
        VertexFormat::Float32x3 => (3, glow::FLOAT, false),
        VertexFormat::Float32x4 => (4, glow::FLOAT, false),
        VertexFormat::Uint32 => (1, glow::UNSIGNED_INT, true),
        VertexFormat::Uint8x4 => (4, glow::UNSIGNED_BYTE, true),
    }
}

/// The texture target a sampler of `dim` reads.
fn dim_target(dim: SamplerDim) -> u32 {
    match dim {
        SamplerDim::D2 => glow::TEXTURE_2D,
        SamplerDim::D2Array => glow::TEXTURE_2D_ARRAY,
        SamplerDim::Cube => glow::TEXTURE_CUBE_MAP,
        SamplerDim::D3 => glow::TEXTURE_3D,
    }
}

/// The GL name of a texture's attachment point or of one face or layer of it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Attach {
    /// The texture's id (framebuffers with a texture that is gone are deleted).
    texture: u64,
    raw: glow::Texture,
    target: u32,
    mip: u32,
    layer: u32,
    format: Format,
}

type FramebufferKey = (SmallVec<[Attach; 4]>, Option<Attach>);

/// A vertex attribute as the context has it.
#[derive(Clone, Copy, PartialEq)]
struct Attribute {
    buffer: glow::Buffer,
    offset: i64,
    stride: i32,
    format: VertexFormat,
    divisor: u32,
}

/// Fixed-function state of a pipeline, with the stencil reference of the draw.
#[derive(Clone, Copy, PartialEq)]
struct Fixed {
    cull: Cull,
    blend: Option<BlendState>,
    write_mask: u8,
    depth: Option<DepthState>,
    stencil_reference: u32,
}

/// Cached WebGL VAO key for steady static-buffer draws with `base_vertex == 0 && first_instance == 0` (backlog G-13.4).
#[derive(Clone, PartialEq, Eq, Hash)]
struct VaoKey {
    pipeline: u64,
    buffers: SmallVec<[(u64, u64); 4]>,
    index: Option<u64>,
}

/// What the context has bound, so a draw sets only what changed.
struct Bound {
    program: Option<glow::Program>,
    framebuffer: Option<Option<glow::Framebuffer>>,
    fixed: Option<Fixed>,
    viewport: [i32; 4],
    depth_range: [f32; 2],
    scissor: Option<[i32; 4]>,
    active_unit: u32,
    /// Per unit: the target, the texture there and the sampler.
    units: [(u32, Option<glow::Texture>, Option<glow::Sampler>); UNITS],
    blocks: [Option<(glow::Buffer, i32, i32)>; MAX_CB_SLOTS as usize],
    vao: Option<glow::VertexArray>,
    attributes: [Option<Attribute>; ATTRIBUTES],
    enabled: u32,
    array_buffer: Option<glow::Buffer>,
    index: Option<glow::Buffer>,
}

impl Default for Bound {
    fn default() -> Bound {
        Bound {
            program: None,
            framebuffer: None,
            fixed: None,
            viewport: [-1; 4],
            depth_range: [-1.0; 2],
            scissor: None,
            active_unit: u32::MAX,
            units: [(0, None, None); UNITS],
            blocks: [None; MAX_CB_SLOTS as usize],
            vao: None,
            attributes: [None; ATTRIBUTES],
            enabled: 0,
            array_buffer: None,
            index: None,
        }
    }
}

/// Objects dropped since the last list was played: deleted then, and forgotten by [`Bound`] and the framebuffers.
#[derive(Default)]
struct Dead {
    textures: Vec<(u64, glow::Texture)>,
    buffers: Vec<(u64, glow::Buffer)>,
    programs: Vec<glow::Program>,
    shaders: Vec<glow::Shader>,
    pipelines: Vec<u64>,
}

/// The context's state behind one lock: lists play with it held.
struct Ctx {
    bound: Bound,
    /// Shared fallback VAO used for stream-uploaded vertices or non-zero base_vertex/first_instance.
    default_vao: glow::VertexArray,
    /// Cached VAOs keyed by pipeline + buffer IDs/offsets + index buffer ID (backlog G-13.4).
    vaos: HashMap<VaoKey, glow::VertexArray>,
    sampler_ids: HashMap<SamplerDesc, u32>,
    samplers: Vec<(SamplerDesc, glow::Sampler)>,
    /// Linked programs by the hash of their stages' code, with the pipelines' count of them.
    programs: HashMap<(u64, u64), std::sync::Weak<Linked>>,
    framebuffers: HashMap<FramebufferKey, glow::Framebuffer>,
    /// The colour attachments each framebuffer draws to (a bit per attachment): WebGL fails a draw whose program
    /// leaves an active draw buffer without an output.
    draw_buffers: HashMap<glow::Framebuffer, u32>,
    /// Blank textures for units whose view is missing or of another kind, by target and sampler kind.
    blanks: HashMap<(u32, SamplerKind), glow::Texture>,
    /// The buffers a list's constants and vertex data are uploaded to (grown geometrically, never reallocated per submit).
    constants: glow::Buffer,
    constants_cap: usize,
    vertices: glow::Buffer,
    vertices_cap: usize,
    /// Zeroes for constant buffers nothing was set for.
    zeros: glow::Buffer,
    /// Fences of the lists the GPU may not be done with, by value.
    fences: Vec<(u64, glow::Fence)>,
}

struct Inner {
    gl: glow::Context,
    context: isize,
    ids: AtomicU64,
    /// The fence value of the last submitted list, and of the last one the GPU is done with.
    submitted: AtomicU64,
    done: AtomicU64,
    ctx: Mutex<Ctx>,
    dead: Mutex<Dead>,
    /// What was reported once.
    warned: Mutex<HashSet<String>>,
    float_linear: bool,
    anisotropy: bool,
    bias_clamp: bool,
    parallel_compile: bool,
    compressed: [bool; 5],
    uniform_align: usize,
    /// `?glcheck` in the page's address: `getError` after every command a list plays, logged.
    check: bool,
    /// Live estimated GPU bytes held by textures and buffers created through this device.
    allocated_bytes: AtomicU64,
}

// SAFETY: web builds run on one thread; the context and its objects never leave it.
unsafe impl Send for Inner {}
// SAFETY: as above.
unsafe impl Sync for Inner {}

impl Inner {
    fn id(&self) -> u64 {
        self.ids.fetch_add(1, Ordering::Relaxed) + 1
    }

    /// Logs `message` the first time it comes.
    fn warn_once(&self, message: String) {
        let mut warned = self.warned.lock().unwrap_or_else(|e| e.into_inner());
        if warned.len() < 256 && warned.insert(message.clone()) {
            zengine_core::log_warn!("{NAME}: {message}");
        }
    }

    /// The id of the sampler object of `desc` (made once).
    fn sampler(&self, ctx: &mut Ctx, desc: &SamplerDesc) -> u32 {
        if let Some(&id) = ctx.sampler_ids.get(desc) {
            return id;
        }
        let gl = &self.gl;
        // SAFETY: plain calls on the current context with a sampler just made.
        let raw = unsafe {
            let s = gl.create_sampler().expect("a WebGL sampler");
            let mipmap = |linear_mip| match (desc.min, linear_mip) {
                (Filter::Nearest, false) => glow::NEAREST_MIPMAP_NEAREST,
                (Filter::Nearest, true) => glow::NEAREST_MIPMAP_LINEAR,
                (Filter::Linear, false) => glow::LINEAR_MIPMAP_NEAREST,
                (Filter::Linear, true) => glow::LINEAR_MIPMAP_LINEAR,
            };
            let min = mipmap(desc.mip == Filter::Linear);
            let mag = if desc.mag == Filter::Linear { glow::LINEAR } else { glow::NEAREST };
            gl.sampler_parameter_i32(s, glow::TEXTURE_MIN_FILTER, min as i32);
            gl.sampler_parameter_i32(s, glow::TEXTURE_MAG_FILTER, mag as i32);
            gl.sampler_parameter_i32(s, glow::TEXTURE_WRAP_S, address(desc.address[0]));
            gl.sampler_parameter_i32(s, glow::TEXTURE_WRAP_T, address(desc.address[1]));
            gl.sampler_parameter_i32(s, glow::TEXTURE_WRAP_R, address(desc.address[2]));
            if let Some(c) = desc.compare {
                gl.sampler_parameter_i32(s, glow::TEXTURE_COMPARE_MODE, glow::COMPARE_REF_TO_TEXTURE as i32);
                gl.sampler_parameter_i32(s, glow::TEXTURE_COMPARE_FUNC, compare(c) as i32);
            }
            let linear = [desc.min, desc.mag, desc.mip].iter().all(|f| *f == Filter::Linear);
            if self.anisotropy && linear && desc.anisotropy > 1 {
                gl.sampler_parameter_f32(s, TEXTURE_MAX_ANISOTROPY, desc.anisotropy as f32);
            }
            s
        };
        let id = ctx.samplers.len() as u32;
        ctx.samplers.push((*desc, raw));
        ctx.sampler_ids.insert(*desc, id);
        id
    }

    /// The sampler `id` without filtering (or comparing, unless `keep_compare`).
    fn nearest(&self, ctx: &mut Ctx, id: u32, keep_compare: bool) -> u32 {
        let mut desc = ctx.samplers[id as usize].0;
        desc.min = Filter::Nearest;
        desc.mag = Filter::Nearest;
        desc.mip = Filter::Nearest;
        desc.anisotropy = 1;
        if !keep_compare {
            desc.compare = None;
        }
        self.sampler(ctx, &desc)
    }

    /// A 1x1 texture of `target` reading 0 (`Shadow`: a depth of 1, lit), for units with nothing of their kind.
    fn blank(&self, ctx: &mut Ctx, target: u32, kind: SamplerKind) -> glow::Texture {
        if let Some(&t) = ctx.blanks.get(&(target, kind)) {
            return t;
        }
        let gl = &self.gl;
        let (internal, format, ty, texel): (u32, u32, u32, [u8; 4]) = match kind {
            SamplerKind::Float => (glow::RGBA8, glow::RGBA, glow::UNSIGNED_BYTE, [0; 4]),
            SamplerKind::Shadow => (glow::DEPTH_COMPONENT32F, glow::DEPTH_COMPONENT, glow::FLOAT, 1f32.to_le_bytes()),
            SamplerKind::Uint => (glow::R32UI, glow::RED_INTEGER, glow::UNSIGNED_INT, [0; 4]),
            SamplerKind::Sint => (glow::R32I, glow::RED_INTEGER, glow::INT, [0; 4]),
        };
        // SAFETY: plain calls on the current context with a texture just made; unit 0 is rebound by the next draw.
        let t = unsafe {
            let t = gl.create_texture().expect("a WebGL texture");
            self.unit(ctx, 0);
            gl.bind_texture(target, Some(t));
            ctx.bound.units[0].0 = target;
            ctx.bound.units[0].1 = Some(t);
            let data = glow::PixelUnpackData::Slice(Some(&texel));
            match target {
                glow::TEXTURE_2D_ARRAY | glow::TEXTURE_3D => {
                    gl.tex_storage_3d(target, 1, internal, 1, 1, 1);
                    gl.tex_sub_image_3d(target, 0, 0, 0, 0, 1, 1, 1, format, ty, data);
                }
                glow::TEXTURE_CUBE_MAP => {
                    gl.tex_storage_2d(target, 1, internal, 1, 1);
                    for face in 0..6 {
                        let data = glow::PixelUnpackData::Slice(Some(&texel));
                        gl.tex_sub_image_2d(glow::TEXTURE_CUBE_MAP_POSITIVE_X + face, 0, 0, 0, 1, 1, format, ty, data);
                    }
                }
                _ => {
                    gl.tex_storage_2d(target, 1, internal, 1, 1);
                    gl.tex_sub_image_2d(target, 0, 0, 0, 1, 1, format, ty, data);
                }
            }
            t
        };
        ctx.blanks.insert((target, kind), t);
        t
    }

    /// Makes texture unit `unit` the active one.
    fn unit(&self, ctx: &mut Ctx, unit: u32) {
        if ctx.bound.active_unit != unit {
            // SAFETY: a plain state call on the current context.
            unsafe { self.gl.active_texture(glow::TEXTURE0 + unit) };
            ctx.bound.active_unit = unit;
        }
    }

    /// Binds the framebuffer of `colors` and `depth` (made once) to `FRAMEBUFFER`.
    fn bind_framebuffer(&self, ctx: &mut Ctx, key: FramebufferKey) -> glow::Framebuffer {
        let gl = &self.gl;
        let fb = match ctx.framebuffers.get(&key) {
            Some(&fb) => fb,
            None => {
                // SAFETY: plain calls on the current context; the attachments are alive (the list keeps them).
                let fb = unsafe {
                    let fb = gl.create_framebuffer().expect("a WebGL framebuffer");
                    gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fb));
                    let attach = |point: u32, a: &Attach| match a.target {
                        glow::TEXTURE_2D => {
                            gl.framebuffer_texture_2d(glow::FRAMEBUFFER, point, a.target, Some(a.raw), a.mip as i32)
                        }
                        glow::TEXTURE_CUBE_MAP => gl.framebuffer_texture_2d(
                            glow::FRAMEBUFFER,
                            point,
                            glow::TEXTURE_CUBE_MAP_POSITIVE_X + a.layer,
                            Some(a.raw),
                            a.mip as i32,
                        ),
                        _ => gl.framebuffer_texture_layer(
                            glow::FRAMEBUFFER,
                            point,
                            Some(a.raw),
                            a.mip as i32,
                            a.layer as i32,
                        ),
                    };
                    for (i, a) in key.0.iter().enumerate() {
                        attach(glow::COLOR_ATTACHMENT0 + i as u32, a);
                    }
                    if let Some(d) = &key.1 {
                        let point = if d.format.has_stencil() {
                            glow::DEPTH_STENCIL_ATTACHMENT
                        } else {
                            glow::DEPTH_ATTACHMENT
                        };
                        attach(point, d);
                    }
                    let buffers: Vec<u32> = (0..key.0.len() as u32).map(|i| glow::COLOR_ATTACHMENT0 + i).collect();
                    gl.draw_buffers(if buffers.is_empty() { &[glow::NONE] } else { &buffers });
                    ctx.draw_buffers.insert(fb, (1u32 << buffers.len()) - 1);
                    gl.read_buffer(if buffers.is_empty() { glow::NONE } else { glow::COLOR_ATTACHMENT0 });
                    let status = gl.check_framebuffer_status(glow::FRAMEBUFFER);
                    if status != glow::FRAMEBUFFER_COMPLETE {
                        let formats: Vec<Format> = key.0.iter().chain(&key.1).map(|a| a.format).collect();
                        self.warn_once(format!("framebuffer of {formats:?} incomplete ({status:#x})"));
                    }
                    fb
                };
                ctx.framebuffers.insert(key, fb);
                ctx.bound.framebuffer = Some(Some(fb));
                return fb;
            }
        };
        if ctx.bound.framebuffer != Some(Some(fb)) {
            // SAFETY: a plain state call on the current context.
            unsafe { gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fb)) };
            ctx.bound.framebuffer = Some(Some(fb));
        }
        fb
    }

    /// Draws to the colour attachments of `mask` (of the `count` the bound framebuffer `fb` has) only.
    fn draw_buffers(&self, ctx: &mut Ctx, fb: glow::Framebuffer, count: usize, mask: u32) {
        let mask = mask & ((1u32 << count) - 1);
        if ctx.draw_buffers.get(&fb) == Some(&mask) {
            return;
        }
        let buffers: Vec<u32> = (0..count as u32)
            .map(|i| if mask >> i & 1 != 0 { glow::COLOR_ATTACHMENT0 + i } else { glow::NONE })
            .collect();
        // SAFETY: a plain state call on the current context; `fb` is bound.
        unsafe { self.gl.draw_buffers(if buffers.is_empty() { &[glow::NONE] } else { &buffers }) };
        ctx.draw_buffers.insert(fb, mask);
    }

    /// Deletes what was dropped since the last list, and forgets it.
    fn bury(&self, ctx: &mut Ctx) {
        let dead = std::mem::take(&mut *self.dead.lock().unwrap_or_else(|e| e.into_inner()));
        let gl = &self.gl;
        // SAFETY: the objects are no longer used by anything recorded; the context drops them once the GPU is done.
        unsafe {
            if !dead.textures.is_empty() {
                let ids: HashSet<u64> = dead.textures.iter().map(|t| t.0).collect();
                ctx.framebuffers.retain(|(colors, depth), fb| {
                    let gone = colors.iter().chain(depth).any(|a| ids.contains(&a.texture));
                    if gone {
                        gl.delete_framebuffer(*fb);
                        ctx.draw_buffers.remove(fb);
                    }
                    !gone
                });
                ctx.bound.framebuffer = None;
                for (_, t) in &dead.textures {
                    for u in &mut ctx.bound.units {
                        if u.1 == Some(*t) {
                            u.1 = None;
                        }
                    }
                    gl.delete_texture(*t);
                }
            }
            if !dead.buffers.is_empty() || !dead.pipelines.is_empty() {
                let dead_buf_ids: HashSet<u64> = dead.buffers.iter().map(|b| b.0).collect();
                let dead_pipe_ids: HashSet<u64> = dead.pipelines.iter().copied().collect();
                ctx.vaos.retain(|k, vao| {
                    let gone = dead_pipe_ids.contains(&k.pipeline)
                        || k.index.is_some_and(|id| dead_buf_ids.contains(&id))
                        || k.buffers.iter().any(|(id, _)| dead_buf_ids.contains(id));
                    if gone {
                        if ctx.bound.vao == Some(*vao) {
                            gl.bind_vertex_array(Some(ctx.default_vao));
                            ctx.bound.vao = Some(ctx.default_vao);
                        }
                        gl.delete_vertex_array(*vao);
                    }
                    !gone
                });
            }
            for (_, b) in &dead.buffers {
                let bound = &mut ctx.bound;
                for slot in &mut bound.blocks {
                    if slot.is_some_and(|s| s.0 == *b) {
                        *slot = None;
                    }
                }
                for a in &mut bound.attributes {
                    if a.is_some_and(|a| a.buffer == *b) {
                        *a = None;
                    }
                }
                if bound.index == Some(*b) {
                    bound.index = None;
                }
                if bound.array_buffer == Some(*b) {
                    bound.array_buffer = None;
                }
                gl.delete_buffer(*b);
            }
            for p in &dead.programs {
                if ctx.bound.program == Some(*p) {
                    ctx.bound.program = None;
                }
                gl.delete_program(*p);
            }
            for s in &dead.shaders {
                gl.delete_shader(*s);
            }
        }
    }
}

impl Drop for Inner {
    fn drop(&mut self) {
        let ctx = self.ctx.get_mut().unwrap_or_else(|e| e.into_inner());
        // SAFETY: nothing uses the context any more.
        unsafe {
            for (_, s) in &ctx.samplers {
                self.gl.delete_sampler(*s);
            }
            for vao in ctx.vaos.values() {
                self.gl.delete_vertex_array(*vao);
            }
            self.gl.delete_vertex_array(ctx.default_vao);
            for fb in ctx.framebuffers.values() {
                self.gl.delete_framebuffer(*fb);
            }
            for t in ctx.blanks.values() {
                self.gl.delete_texture(*t);
            }
            for b in [ctx.constants, ctx.vertices, ctx.zeros] {
                self.gl.delete_buffer(b);
            }
        }
    }
}

/// The WebGL 2 context of the page's canvas.
pub struct Device {
    inner: Arc<Inner>,
    /// The GPU, as far as the browser tells it.
    pub name: String,
}

impl Device {
    /// A WebGL 2 context on the page's canvas (`#canvas`); an error when the browser gives none. `debug` is not used:
    /// browsers report errors in the console (`?glcheck` in the page's address checks after every command).
    pub fn new(_debug: bool) -> Result<Device, String> {
        // SAFETY: Emscripten's calls on the page's canvas, with attributes it initialised; glow loads the functions of
        // the context made current.
        unsafe {
            let mut a: ContextAttributes = std::mem::zeroed();
            emscripten_webgl_init_context_attributes(&mut a);
            a.alpha = false;
            a.depth = false;
            a.stencil = false;
            a.antialias = false;
            a.preserve_drawing_buffer = false;
            a.power_preference = 2; // EM_WEBGL_POWER_PREFERENCE_HIGH_PERFORMANCE
            a.major_version = 2;
            a.minor_version = 0;
            a.enable_extensions_by_default = true;
            let context = emscripten_webgl_create_context(c"#canvas".as_ptr(), &a);
            if context <= 0 {
                return Err(format!("the browser gave the canvas no WebGL 2 context ({context})"));
            }
            if emscripten_webgl_make_context_current(context) != 0 {
                return Err("the canvas's WebGL 2 context cannot be made current".into());
            }
            let has = |name: &CStr| emscripten_webgl_enable_extension(context, name.as_ptr());
            if !has(c"EXT_color_buffer_float") {
                return Err(
                    "WebGL 2 without EXT_color_buffer_float: the renderer draws into 16-bit float targets".into()
                );
            }
            let float_linear = has(c"OES_texture_float_linear");
            let anisotropy = has(c"EXT_texture_filter_anisotropic");
            let bias_clamp = has(c"EXT_polygon_offset_clamp");
            let parallel_compile = has(c"KHR_parallel_shader_compile");
            has(c"EXT_float_blend");
            let compressed = [
                has(c"WEBGL_compressed_texture_s3tc") && has(c"WEBGL_compressed_texture_s3tc_srgb"),
                has(c"WEBGL_compressed_texture_etc"),
                has(c"WEBGL_compressed_texture_astc"),
                has(c"EXT_texture_compression_bptc"),
                has(c"EXT_texture_compression_rgtc"),
            ];
            zengine_assets::import::set_gpu_compression(
                [
                    zengine_assets::import::GPU_BC,
                    zengine_assets::import::GPU_ETC2,
                    zengine_assets::import::GPU_ASTC,
                    zengine_assets::import::GPU_BPTC,
                    zengine_assets::import::GPU_RGTC,
                ]
                .into_iter()
                .zip(compressed)
                .filter(|&(_, on)| on)
                .fold(0, |families, (bit, _)| families | bit),
            );
            let gl = glow::Context::new();
            gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 1);
            gl.pixel_store_i32(glow::PACK_ALIGNMENT, 1);
            gl.enable(glow::SCISSOR_TEST);
            gl.front_face(glow::CCW);
            let vao = gl.create_vertex_array().map_err(|e| format!("WebGL 2: {e}"))?;
            gl.bind_vertex_array(Some(vao));
            let buffer = |size: usize| -> Result<glow::Buffer, String> {
                let b = gl.create_buffer().map_err(|e| format!("WebGL 2: {e}"))?;
                gl.bind_buffer(glow::UNIFORM_BUFFER, Some(b));
                gl.buffer_data_u8_slice(glow::UNIFORM_BUFFER, &vec![0; size], glow::STATIC_DRAW);
                Ok(b)
            };
            let (constants, vertices, zeros) = (buffer(4)?, buffer(4)?, buffer(CHUNK_TAIL)?);
            let uniform_align = gl.get_parameter_i32(glow::UNIFORM_BUFFER_OFFSET_ALIGNMENT).max(16) as usize;
            let check = emscripten_run_script_int(c"/[?&]glcheck/.test(location.search) ? 1 : 0".as_ptr()) != 0;
            let name = emscripten_run_script_string(
                c"(() => { const c = document.querySelector('#canvas').getContext('webgl2'); \
                  const e = c && c.getExtension('WEBGL_debug_renderer_info'); \
                  return c ? String(c.getParameter(e ? e.UNMASKED_RENDERER_WEBGL : c.RENDERER)) : ''; })()"
                    .as_ptr(),
            );
            let name = if name.is_null() { String::new() } else { CStr::from_ptr(name).to_string_lossy().into_owned() };
            let name = if name.is_empty() { "the browser's GPU".to_owned() } else { name };
            crate::program::set_no_compute();
            crate::program::set_no_shadow_maps();
            let inner = Inner {
                gl,
                context,
                ids: AtomicU64::new(0),
                submitted: AtomicU64::new(0),
                done: AtomicU64::new(0),
                ctx: Mutex::new(Ctx {
                    bound: Bound { vao: Some(vao), ..Bound::default() },
                    default_vao: vao,
                    vaos: HashMap::new(),
                    sampler_ids: HashMap::new(),
                    samplers: Vec::new(),
                    programs: HashMap::new(),
                    framebuffers: HashMap::new(),
                    draw_buffers: HashMap::new(),
                    blanks: HashMap::new(),
                    constants,
                    constants_cap: 4,
                    vertices,
                    vertices_cap: 4,
                    zeros,
                    fences: Vec::new(),
                }),
                dead: Mutex::new(Dead::default()),
                warned: Mutex::new(HashSet::new()),
                float_linear,
                anisotropy,
                bias_clamp,
                parallel_compile,
                compressed,
                uniform_align,
                check,
                allocated_bytes: AtomicU64::new(0),
            };
            Ok(Device { inner: Arc::new(inner), name })
        }
    }

    /// Whether depth bias can be clamped (`EXT_polygon_offset_clamp`).
    pub fn bias_clamp(&self) -> bool {
        self.inner.bias_clamp
    }

    /// Whether `KHR_parallel_shader_compile` is enabled on this WebGL 2 context.
    pub fn parallel_shader_compile(&self) -> bool {
        self.inner.parallel_compile
    }

    /// Non-blocking check whether a pipeline's WebGL 2 program has finished background compilation/linking.
    pub fn is_pipeline_ready(&self, p: &Pipeline) -> bool {
        if p.inner.program.bindings.get().is_some() {
            return true;
        }
        if !self.inner.parallel_compile {
            return true;
        }
        // SAFETY: `COMPLETION_STATUS_KHR` is supported when `parallel_compile` is true and does not stall.
        unsafe { self.inner.gl.is_program_complete(p.inner.program.raw) }
    }

    pub fn create_texture(&self, desc: &TextureDesc) -> Result<Texture, String> {
        let mut desc = desc.clone();
        desc.width = desc.width.max(1);
        desc.height = if desc.dimension == Dimension::D1 { 1 } else { desc.height.max(1) };
        desc.layers = desc.layers.max(1);
        let largest = desc.width.max(desc.height).max(if desc.dimension == Dimension::D3 { desc.layers } else { 1 });
        desc.mips = desc.mips.clamp(1, largest.bit_width());
        let f = desc.format;
        // A texture also viewed in its other format is stored as sRGB (WebGL cannot reinterpret).
        let stored = if desc.other_format { f.srgb() } else { f };
        let (internal, _) = gl_format(stored);
        let family = match f {
            Format::Bc1 | Format::Bc1Srgb | Format::Bc3 | Format::Bc3Srgb => Some(0),
            Format::Etc2Rgb
            | Format::Etc2RgbSrgb
            | Format::Etc2Rgba
            | Format::Etc2RgbaSrgb
            | Format::EacR
            | Format::EacRg => Some(1),
            Format::Astc4x4 | Format::Astc4x4Srgb => Some(2),
            Format::Bc6h | Format::Bc7 | Format::Bc7Srgb => Some(3),
            Format::Bc4 | Format::Bc5 => Some(4),
            _ => None,
        };
        if family.is_some_and(|i| !self.inner.compressed[i]) {
            return Err(format!("WebGL 2: the browser has no {f:?} textures"));
        }
        let cube = desc.dimension == Dimension::D2
            && desc.layers == 6
            && desc.width == desc.height
            && !desc.usage.contains(Usage::RENDER_TARGET)
            && !desc.usage.contains(Usage::DEPTH)
            && !desc.usage.contains(Usage::STORAGE);
        let target = match desc.dimension {
            Dimension::D3 => glow::TEXTURE_3D,
            _ if cube => glow::TEXTURE_CUBE_MAP,
            _ if desc.layers > 1 => glow::TEXTURE_2D_ARRAY,
            _ => glow::TEXTURE_2D,
        };
        let gl = &self.inner.gl;
        let mut ctx = self.inner.ctx.lock().unwrap_or_else(|e| e.into_inner());
        // SAFETY: plain calls on the current context with a texture just made.
        let raw = unsafe {
            let raw = gl.create_texture().map_err(|e| format!("WebGL 2: {e}"))?;
            self.inner.unit(&mut ctx, 0);
            gl.bind_texture(target, Some(raw));
            ctx.bound.units[0].0 = target;
            ctx.bound.units[0].1 = Some(raw);
            let (w, h, mips) = (desc.width as i32, desc.height as i32, desc.mips as i32);
            match target {
                glow::TEXTURE_2D | glow::TEXTURE_CUBE_MAP => gl.tex_storage_2d(target, mips, internal, w, h),
                _ => gl.tex_storage_3d(target, mips, internal, w, h, desc.layers as i32),
            }
            gl.tex_parameter_i32(target, glow::TEXTURE_MAX_LEVEL, desc.mips as i32 - 1);
            raw
        };
        let bytes = desc.format.texture_bytes(desc.width, desc.height, desc.layers, desc.mips, false);
        self.inner.allocated_bytes.fetch_add(bytes, Ordering::Relaxed);
        let shared = Arc::new(TextureResource {
            inner: self.inner.clone(),
            id: self.inner.id(),
            raw,
            target,
            desc,
            stored,
            levels: Mutex::new(None),
            has_custom_levels: AtomicBool::new(false),
            bytes,
        });
        let d = &shared.desc;
        let dimension = if cube { ViewDimension::Cube } else { d.view_dimension() };
        let full = ViewDesc { dimension, format: None, mips: 0..d.mips, layers: 0..d.layers };
        Ok(Texture { view: self.view(&shared, &full)? })
    }

    /// Another view of `t` (other mips or layers, the sRGB or linear twin). WebGL samples a texture as made: an
    /// array, cube or 3D texture whole (one layer of it only as an attachment).
    pub fn create_view(&self, t: &Texture, desc: &ViewDesc) -> Result<View, String> {
        self.view(&t.view.inner.texture, desc)
    }

    fn view(&self, tex: &Arc<TextureResource>, v: &ViewDesc) -> Result<View, String> {
        let d = &tex.desc;
        let format = v.format.unwrap_or(d.format);
        let (mips, layers) = (v.mips.clone(), v.layers.clone());
        assert!(mips.end <= d.mips && !mips.is_empty(), "view mips {mips:?} of {}", d.mips);
        let d3 = d.dimension == Dimension::D3;
        assert!(d3 || layers.end <= d.layers && !layers.is_empty(), "view layers {layers:?} of {}", d.layers);
        if format.is_srgb() && !tex.stored.is_srgb() {
            self.inner.warn_once(format!("an sRGB view of a linear {:?} texture reads it undecoded", d.format));
        }
        let (width, height) = d.mip_size(mips.start);
        let layers = if d3 { 0..(d.layers >> mips.start).max(1) } else { layers };
        let inner =
            ViewInner { texture: tex.clone(), mips, layers, decoded: tex.stored.is_srgb() && !format.is_srgb() };
        Ok(View { inner: Arc::new(inner), width, height })
    }

    pub fn create_render_texture(&self, width: u32, height: u32) -> Result<Texture, String> {
        let usage = Usage::RENDER_TARGET | Usage::SAMPLED;
        self.create_texture(&TextureDesc::d2(width, height, Format::Rgba8Unorm, usage))
    }

    pub fn create_sampler(&self, desc: &SamplerDesc) -> Result<Sampler, String> {
        let mut ctx = self.inner.ctx.lock().unwrap_or_else(|e| e.into_inner());
        Ok(Sampler { id: self.inner.sampler(&mut ctx, desc) })
    }

    /// The page's canvas as a swap chain, at the window's size: frames go to a texture of the chain that
    /// [`Device::present`] copies to the canvas.
    pub fn create_swapchain(&self, window: &zengine_platform::Window) -> Result<Swapchain, String> {
        let (w, h) = (window.width().max(1), window.height().max(1));
        Ok(Swapchain { back: Some(self.create_render_texture(w, h)?), wanted: None })
    }

    /// Plays `list`, then copies the chain's buffer to the canvas (upside down: the canvas's first row is at the
    /// bottom), which the browser shows when the page's frame returns. The fence value is the list's.
    pub fn present(&self, s: &mut Swapchain, mut list: CommandList, _vsync: bool) -> Result<u64, String> {
        let back = s.back.as_ref().ok_or("WebGL 2: a swap chain without buffers")?;
        list.cmds.push(Cmd::Present(back.view.inner.clone()));
        let value = self.submit(list);
        if let Some((w, h)) = s.wanted.take() {
            s.back = Some(self.create_render_texture(w, h)?);
        }
        value
    }

    /// Gives the chain's buffers a new size at the end of the next [`Device::present`].
    pub fn resize_swapchain(&self, s: &mut Swapchain, width: u32, height: u32) -> Result<(), String> {
        s.wanted = Some((width.max(1), height.max(1)));
        Ok(())
    }

    /// A pipeline drawing triangles into one RGBA8 target with vertex and pixel shader GLSL, without vertex buffers,
    /// depth, blending or culling.
    pub fn create_pipeline(&self, vs: &[u8], ps: &[u8]) -> Result<Pipeline, String> {
        let target = ColorTarget { format: Format::Rgba8Unorm, blend: None, write_mask: 15 };
        self.create_render_pipeline(&PipelineDesc {
            vs,
            ps: Some(ps),
            vertex: &[],
            semantics: &[],
            targets: &[target],
            depth: None,
            topology: Topology::TriangleList,
            cull: Cull::None,
            wireframe: false,
            msaa4: false,
            alpha_to_coverage: false,
        })
    }

    /// A pipeline of `d`: the program of its stages (linked once per pair of stages) and its fixed-function state.
    /// WebGL 2 blends and masks every target as the first.
    pub fn create_render_pipeline(&self, d: &PipelineDesc) -> Result<Pipeline, String> {
        let hash = |code: &[u8]| {
            let mut h = std::collections::hash_map::DefaultHasher::new();
            code.hash(&mut h);
            h.finish()
        };
        let key = (hash(d.vs), d.ps.map_or(0, hash));
        let program = {
            let mut ctx = self.inner.ctx.lock().unwrap_or_else(|e| e.into_inner());
            match ctx.programs.get(&key).and_then(std::sync::Weak::upgrade) {
                Some(p) => p,
                None => {
                    let p = Arc::new(self.link(&mut ctx, d.vs, d.ps)?);
                    ctx.programs.retain(|_, p| p.strong_count() > 0);
                    ctx.programs.insert(key, Arc::downgrade(&p));
                    p
                }
            }
        };
        let first = d.targets.first();
        if let Some(first) = first
            && d.targets.iter().any(|t| t.blend != first.blend || t.write_mask != first.write_mask)
        {
            self.inner.warn_once("targets blended or masked unlike the first: WebGL 2 does them all alike".into());
        }
        if d.wireframe {
            self.inner.warn_once("WebGL 2 draws no wireframes: triangles are filled".into());
        }
        let fixed = Fixed {
            cull: d.cull,
            blend: first.and_then(|t| t.blend),
            write_mask: first.map_or(0, |t| t.write_mask),
            depth: d.depth,
            stencil_reference: 0,
        };
        let inner = PipelineInner {
            inner: self.inner.clone(),
            id: self.inner.id(),
            program,
            vertex: d.vertex.to_vec(),
            mode: topology(d.topology),
            fixed,
        };
        Ok(Pipeline { inner: Arc::new(inner) })
    }

    /// Starts compiling and linking a program of the stages' GLSL (a depth-only pipeline gets an empty fragment stage)
    /// without stalling on `LINK_STATUS` or uniform queries so `KHR_parallel_shader_compile` can compile multiple
    /// programs in parallel. Status validation and binding lookup happen lazily on first draw ([`Linked::bindings`]).
    fn link(&self, _ctx: &mut Ctx, vs: &[u8], ps: Option<&[u8]>) -> Result<Linked, String> {
        let gl = &self.inner.gl;
        let vs = GlslStage::from_bytes(vs)?;
        let ps = match ps {
            Some(ps) => GlslStage::from_bytes(ps)?,
            None => GlslStage {
                entry: "depth only".into(),
                glsl: "#version 300 es\nvoid main() {}\n".into(),
                blocks: Vec::new(),
                samplers: Vec::new(),
            },
        };
        let outputs = fragment_outputs(&ps.glsl);
        // SAFETY: plain calls on the current context with objects made here.
        unsafe {
            let program = gl.create_program().map_err(|e| format!("WebGL 2: {e}"))?;
            let vs_shader = match gl.create_shader(glow::VERTEX_SHADER) {
                Ok(s) => s,
                Err(e) => {
                    gl.delete_program(program);
                    return Err(format!("WebGL 2: {e}"));
                }
            };
            let ps_shader = match gl.create_shader(glow::FRAGMENT_SHADER) {
                Ok(s) => s,
                Err(e) => {
                    gl.delete_shader(vs_shader);
                    gl.delete_program(program);
                    return Err(format!("WebGL 2: {e}"));
                }
            };
            gl.shader_source(vs_shader, &vs.glsl);
            gl.compile_shader(vs_shader);
            gl.attach_shader(program, vs_shader);
            gl.shader_source(ps_shader, &ps.glsl);
            gl.compile_shader(ps_shader);
            gl.attach_shader(program, ps_shader);
            gl.link_program(program);
            let mut blocks = vs.blocks;
            blocks.extend(ps.blocks);
            let mut samplers = vs.samplers;
            samplers.extend(ps.samplers);
            Ok(Linked {
                inner: self.inner.clone(),
                raw: program,
                outputs,
                instance_value: AtomicU32::new(0),
                pending: Mutex::new(Some(PendingLink {
                    vs_shader,
                    ps_shader,
                    vs_entry: vs.entry,
                    ps_entry: ps.entry,
                    blocks,
                    samplers,
                })),
                bindings: std::sync::OnceLock::new(),
            })
        }
    }

    /// WebGL 2 has no compute shaders.
    pub fn create_compute_pipeline(&self, _cs: &[u8]) -> Result<Pipeline, String> {
        Err("WebGL 2 has no compute shaders".into())
    }

    /// Live estimated bytes held by WebGL 2 buffers and textures created by this device.
    pub fn memory_used(&self) -> u64 {
        self.inner.allocated_bytes.load(Ordering::Relaxed)
    }

    /// Browsers do not expose adapter VRAM budgets.
    pub fn vram_budget(&self) -> u64 {
        0
    }

    /// Browsers have no timestamps between commands.
    pub fn create_timestamps(&self, _count: u32) -> Result<TimestampHeap, String> {
        Err("WebGL 2 has no timestamp queries".into())
    }

    pub fn timestamp_frequency(&self) -> Result<u64, String> {
        Err("WebGL 2 has no timestamp queries".into())
    }

    /// A buffer of `size` bytes (at least 4), zeroed. Index buffers are only ever index buffers in WebGL.
    pub fn create_buffer(&self, size: u64, usage: BufferUsage) -> Result<Buffer, String> {
        let size = size.max(4).next_multiple_of(4);
        let index = usage.contains(BufferUsage::INDEX);
        let gl = &self.inner.gl;
        let mut ctx = self.inner.ctx.lock().unwrap_or_else(|e| e.into_inner());
        // SAFETY: plain calls on the current context with a buffer just made. An index buffer is bound to the active
        // VAO's index binding, so switch to `default_vao` first to avoid mutating any cached VAO.
        let raw = unsafe {
            let raw = gl.create_buffer().map_err(|e| format!("WebGL 2: {e}"))?;
            let (target, hint) = if index {
                if ctx.bound.vao != Some(ctx.default_vao) {
                    gl.bind_vertex_array(Some(ctx.default_vao));
                    ctx.bound.vao = Some(ctx.default_vao);
                }
                ctx.bound.index = Some(raw);
                (glow::ELEMENT_ARRAY_BUFFER, glow::STATIC_DRAW)
            } else if usage.contains(BufferUsage::MAP_READ) {
                (glow::COPY_WRITE_BUFFER, glow::STREAM_READ)
            } else {
                ctx.bound.array_buffer = Some(raw);
                (glow::ARRAY_BUFFER, glow::DYNAMIC_DRAW)
            };
            gl.bind_buffer(target, Some(raw));
            gl.buffer_data_size(target, size as i32, hint);
            raw
        };
        self.inner.allocated_bytes.fetch_add(size, Ordering::Relaxed);
        let inner = BufferInner { inner: self.inner.clone(), id: self.inner.id(), raw, size };
        Ok(Buffer { inner: Arc::new(inner), size, usage })
    }

    /// Fails: a browser page cannot wait for the GPU ([`Device::read_buffer_now`] reads a finished copy).
    pub fn read_buffer(&self, _b: &Buffer) -> Result<Vec<u8>, String> {
        Err(NO_WAIT.into())
    }

    /// The contents of a [`BufferUsage::MAP_READ`] buffer as the last finished list left them.
    pub fn read_buffer_now(&self, b: &Buffer) -> Result<Vec<u8>, String> {
        if !b.usage.contains(BufferUsage::MAP_READ) {
            return Err("WebGL 2: reading a buffer that is not for reading".into());
        }
        let mut out = vec![0; b.size as usize];
        // SAFETY: the copy binding is for copies only; the buffer holds `out.len()` bytes.
        unsafe {
            self.inner.gl.bind_buffer(glow::COPY_READ_BUFFER, Some(b.inner.raw));
            self.inner.gl.get_buffer_sub_data(glow::COPY_READ_BUFFER, 0, &mut out);
        }
        Ok(out)
    }

    pub fn read_buffer_start(&self, _b: &Buffer, _len: u64) -> Result<Vec<u8>, String> {
        Err(NO_WAIT.into())
    }

    pub fn command_list(&self) -> Result<CommandList, String> {
        Ok(CommandList {
            inner: self.inner.clone(),
            cmds: Vec::new(),
            constants: Vec::new(),
            vertices: Vec::new(),
            bytes: Vec::new(),
            error: None,
        })
    }

    /// Plays `lists` in order (backlog G-12.2).
    pub fn submit_many(&self, lists: Vec<CommandList>) -> Result<u64, String> {
        let mut last = self.last_submitted_fence();
        for list in lists {
            last = self.submit(list)?;
        }
        Ok(last)
    }

    /// Plays `list` and fences it: the value [`Device::reached`] takes. An error the list met comes out here.
    pub fn submit(&self, mut list: CommandList) -> Result<u64, String> {
        if let Some(e) = list.error.take() {
            return Err(e);
        }
        let i = &self.inner;
        let value = i.submitted.fetch_add(1, Ordering::SeqCst) + 1;
        let mut ctx = i.ctx.lock().unwrap_or_else(|e| e.into_inner());
        i.bury(&mut ctx);
        let result = Player::new(i, &mut ctx, &list).play();
        // SAFETY: a plain call on the current context.
        match unsafe { i.gl.fence_sync(glow::SYNC_GPU_COMMANDS_COMPLETE, 0) } {
            Ok(fence) => ctx.fences.push((value, fence)),
            Err(e) => i.warn_once(format!("no fence: {e}")),
        }
        drop(ctx);
        // The commands drop what they kept only now: the lock is free for their objects to be buried.
        drop(list);
        result.map(|_| value)
    }

    pub fn compute_command_list(&self) -> Result<CommandList, String> {
        self.command_list()
    }

    pub fn submit_compute(&self, list: CommandList, _wait_direct: Option<u64>) -> Result<u64, String> {
        self.submit(list)
    }

    pub fn wait_compute(&self, _value: u64) -> Result<(), String> {
        Ok(())
    }

    pub fn supports_async_compute(&self) -> bool {
        false
    }

    /// Returns at once: a browser cannot wait for the GPU ([`Device::reached`] says when it is done).
    pub fn wait(&self, _value: u64) -> Result<(), String> {
        Ok(())
    }

    /// The GPU's time per frame is not measured on this backend (WebGPU measures it for dynamic resolution).
    pub fn take_gpu_time(&self) -> Option<(f32, u32)> {
        None
    }

    /// Fence value of the most recently submitted command list (0 if none submitted yet).
    pub fn last_submitted_fence(&self) -> u64 {
        self.inner.submitted.load(Ordering::SeqCst)
    }

    /// Whether the GPU is done with the list of fence `value`.
    pub fn reached(&self, value: u64) -> bool {
        let i = &self.inner;
        if i.done.load(Ordering::SeqCst) >= value {
            return true;
        }
        let mut ctx = i.ctx.lock().unwrap_or_else(|e| e.into_inner());
        while let Some(&(v, fence)) = ctx.fences.first() {
            // SAFETY: the fence is alive until deleted here.
            let signaled = unsafe { i.gl.get_sync_status(fence) } == glow::SIGNALED;
            if !signaled {
                break;
            }
            // SAFETY: as above.
            unsafe { i.gl.delete_sync(fence) };
            ctx.fences.remove(0);
            i.done.fetch_max(v, Ordering::SeqCst);
        }
        // Without fences (none made) a list counts as done once submitted.
        if ctx.fences.is_empty() {
            i.done.fetch_max(i.submitted.load(Ordering::SeqCst), Ordering::SeqCst);
        }
        i.done.load(Ordering::SeqCst) >= value
    }

    /// WebGL has no upload chunks of its own.
    pub fn upload_chunks_made(&self) -> u64 {
        0
    }

    pub fn wait_idle(&self) -> Result<(), String> {
        Ok(())
    }

    pub fn ray_queries(&self) -> bool {
        false
    }

    pub fn bindless(&self) -> bool {
        false
    }

    pub fn compact_storage(&self) -> bool {
        false
    }

    pub fn supports_indirect_first_instance(&self) -> bool {
        false
    }

    pub fn bindless_index(&self, _v: &View) -> Option<u32> {
        None
    }

    pub fn read_back(&self, _v: &View) -> Result<Vec<u8>, String> {
        Err(NO_WAIT.into())
    }

    /// Starts copying the view's first mip and layer (RGBA8) to memory; [`Device::read_back_take`] has the pixels
    /// once the GPU is done.
    pub fn read_back_start(&self, v: &View) -> Result<PendingReadBack, String> {
        let f = v.inner.texture.stored;
        if !matches!(f, Format::Rgba8Unorm | Format::Rgba8UnormSrgb | Format::Bgra8Unorm | Format::Bgra8UnormSrgb) {
            return Err(format!("WebGL 2 reads back RGBA8 textures only, not {f:?}"));
        }
        let buffer = self.create_buffer(v.width as u64 * v.height as u64 * 4, BufferUsage::MAP_READ)?;
        let mut list = self.command_list()?;
        list.cmds.push(Cmd::ReadPixels(v.inner.clone(), buffer.inner.clone()));
        let fence = self.submit(list)?;
        Ok(PendingReadBack { buffer, fence, bgra: is_bgra(v.desc().format) })
    }

    /// The pixels of a [`Device::read_back_start`] as tightly packed rows, top row first, once the GPU copied them.
    pub fn read_back_take(&self, r: &PendingReadBack) -> Option<Result<Vec<u8>, String>> {
        if !self.reached(r.fence) {
            return None;
        }
        Some(self.read_buffer_now(&r.buffer).map(|mut px| {
            if r.bgra {
                px.as_chunks_mut::<4>().0.iter_mut().for_each(|p| p.swap(0, 2));
            }
            px
        }))
    }

    /// Browsers print errors in the console.
    pub fn debug_messages(&self) -> Vec<String> {
        Vec::new()
    }
}

/// A copy of a texture on its way to memory ([`Device::read_back_start`]).
pub struct PendingReadBack {
    buffer: Buffer,
    fence: u64,
    /// The texture is BGRA (stored as RGBA).
    bgra: bool,
}

/// A texture and what it is made as.
struct TextureResource {
    inner: Arc<Inner>,
    id: u64,
    raw: glow::Texture,
    target: u32,
    desc: TextureDesc,
    /// The format the texture is stored in (`desc.format` or its sRGB twin).
    stored: Format,
    /// The mips its views were last sampled through (`TEXTURE_BASE_LEVEL`, `TEXTURE_MAX_LEVEL`); None: all.
    levels: Mutex<Option<Range<u32>>>,
    /// True once a sub-mip view changed `TEXTURE_BASE_LEVEL`/`TEXTURE_MAX_LEVEL` (avoids locking `levels` per draw).
    has_custom_levels: AtomicBool,
    bytes: u64,
}

impl Drop for TextureResource {
    fn drop(&mut self) {
        self.inner.allocated_bytes.fetch_sub(self.bytes, Ordering::Relaxed);
        self.inner.dead.lock().unwrap_or_else(|e| e.into_inner()).textures.push((self.id, self.raw));
    }
}

struct ViewInner {
    texture: Arc<TextureResource>,
    mips: Range<u32>,
    layers: Range<u32>,
    decoded: bool,
}

impl ViewInner {
    /// Layer `layer` of the view's first mip as an attachment.
    fn attach(&self, layer: u32) -> Attach {
        let t = &self.texture;
        Attach { texture: t.id, raw: t.raw, target: t.target, mip: self.mips.start, layer, format: t.stored }
    }
}

/// Part of a texture: mips and layers, in a format.
pub struct View {
    inner: Arc<ViewInner>,
    /// Of the first mip.
    pub width: u32,
    pub height: u32,
}

impl View {
    pub fn desc(&self) -> &TextureDesc {
        &self.inner.texture.desc
    }

    /// It stands for an encoded image but reads decoded: a linear view of a texture stored as sRGB.
    pub fn decoded(&self) -> bool {
        self.inner.decoded
    }
}

/// A texture, and its default view (every mip and layer) through `Deref`.
pub struct Texture {
    view: View,
}

impl Deref for Texture {
    type Target = View;
    fn deref(&self) -> &View {
        &self.view
    }
}

/// A sampler state, made once per description ([`Device::create_sampler`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Sampler {
    id: u32,
}

/// The page's canvas: frames are drawn into a texture of the chain and copied to the canvas by
/// [`Device::present`].
pub struct Swapchain {
    back: Option<Texture>,
    /// The size asked for by [`Device::resize_swapchain`], until the next [`Device::present`] gives it.
    wanted: Option<(u32, u32)>,
}

impl Swapchain {
    /// The buffer frames are drawn into.
    /// Prepares the current back buffer for presentation (no-op on WebGL 2).
    pub fn acquire(&mut self) -> Result<(), String> {
        Ok(())
    }

    pub fn back_buffer(&self) -> &Texture {
        self.back.as_ref().expect("a swap chain with buffers")
    }

    /// WebGL stores the back buffer as sRGB while the canvas target is linear RGBA8; blit via the UI shader to encode.
    pub fn can_copy_to_back_buffer(&self) -> bool {
        false
    }

    /// The size of the buffers, or the size they are about to get.
    pub fn size(&self) -> (u32, u32) {
        self.wanted.unwrap_or_else(|| {
            let back = self.back_buffer();
            (back.width, back.height)
        })
    }

    /// False once replacing the buffers failed: the chain cannot be used any more.
    pub fn has_buffers(&self) -> bool {
        self.back.is_some()
    }
}

/// A combined sampler of a linked program, on the texture unit of its position.
struct Unit {
    texture: u32,
    sampler: Option<u32>,
    dim: SamplerDim,
    kind: SamplerKind,
}

/// Uniform blocks, texture units and `first_instance` location resolved after a program finishes linking.
struct LinkedBindings {
    blocks: Vec<(u32, i32)>,
    units: Vec<Unit>,
    /// `naga_vs_first_instance`, and the value it has.
    first_instance: Option<glow::UniformLocation>,
}

/// Shader handles and reflection metadata retained until the program's first draw finalizes linking.
struct PendingLink {
    vs_shader: glow::Shader,
    ps_shader: glow::Shader,
    vs_entry: String,
    ps_entry: String,
    blocks: Vec<crate::glsl::Block>,
    samplers: Vec<crate::glsl::Sampler>,
}

/// A program whose compilation/linking starts asynchronously in [`Device::link`] and finalizes lazily on first draw.
struct Linked {
    inner: Arc<Inner>,
    raw: glow::Program,
    /// The colour outputs of the pixel stage (a bit per location).
    outputs: u32,
    instance_value: AtomicU32,
    pending: Mutex<Option<PendingLink>>,
    bindings: std::sync::OnceLock<Result<LinkedBindings, String>>,
}

impl Linked {
    fn bindings(&self, ctx: &mut Ctx) -> Result<&LinkedBindings, String> {
        if let Some(res) = self.bindings.get() {
            return res.as_ref().map_err(Clone::clone);
        }
        self.bindings.get_or_init(|| self.finalize(ctx)).as_ref().map_err(Clone::clone)
    }

    fn finalize(&self, ctx: &mut Ctx) -> Result<LinkedBindings, String> {
        let pending = self
            .pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
            .ok_or_else(|| "WebGL 2: program already finalized".to_owned())?;
        let gl = &self.inner.gl;
        let program = self.raw;
        // SAFETY: plain calls on the current context with live shader/program handles owned by `self`.
        unsafe {
            let linked = gl.get_program_link_status(program);
            let mut log = String::new();
            for (s, entry) in [(pending.vs_shader, &pending.vs_entry), (pending.ps_shader, &pending.ps_entry)] {
                if !linked && !gl.get_shader_compile_status(s) {
                    log += &format!("{entry}: {}\n", gl.get_shader_info_log(s).trim());
                }
                gl.detach_shader(program, s);
                gl.delete_shader(s);
            }
            if !linked {
                let link = gl.get_program_info_log(program);
                return Err(format!(
                    "WebGL 2: {} + {} do not link: {log}{}",
                    pending.vs_entry,
                    pending.ps_entry,
                    link.trim()
                ));
            }
            gl.use_program(Some(program));
            ctx.bound.program = Some(program);
            let mut blocks: Vec<(u32, i32)> = Vec::new();
            for b in &pending.blocks {
                let Some(index) = gl.get_uniform_block_index(program, &b.name) else { continue };
                gl.uniform_block_binding(program, index, b.register);
                let size = gl.get_active_uniform_block_parameter_i32(program, index, glow::UNIFORM_BLOCK_DATA_SIZE);
                match blocks.iter_mut().find(|x| x.0 == b.register) {
                    Some(x) => x.1 = x.1.max(size),
                    None => blocks.push((b.register, size)),
                }
            }
            let mut units = Vec::new();
            for s in &pending.samplers {
                let Some(location) = gl.get_uniform_location(program, &s.name) else { continue };
                if units.len() == UNITS {
                    return Err(format!(
                        "WebGL 2: {} + {} sample more than {UNITS} textures",
                        pending.vs_entry, pending.ps_entry
                    ));
                }
                gl.uniform_1_i32(Some(&location), units.len() as i32);
                units.push(Unit { texture: s.texture, sampler: s.sampler, dim: s.dim, kind: s.kind });
            }
            let first_instance = gl.get_uniform_location(program, crate::glsl::FIRST_INSTANCE);
            Ok(LinkedBindings { blocks, units, first_instance })
        }
    }
}

/// The locations of a GLSL pixel stage's outputs (`layout(location = N) out`), a bit each.
fn fragment_outputs(glsl: &str) -> u32 {
    glsl.match_indices("layout(location = ")
        .filter_map(|(i, m)| {
            let rest = &glsl[i + m.len()..];
            let (n, tail) = rest.split_once(')')?;
            tail.trim_start().starts_with("out ").then(|| n.trim().parse::<u32>().ok()).flatten()
        })
        .filter(|&n| n < 32)
        .fold(0, |mask, n| mask | 1 << n)
}

impl Drop for Linked {
    fn drop(&mut self) {
        let mut dead = self.inner.dead.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(pending) = self.pending.get_mut().unwrap_or_else(|e| e.into_inner()).take() {
            dead.shaders.push(pending.vs_shader);
            dead.shaders.push(pending.ps_shader);
        }
        dead.programs.push(self.raw);
    }
}

struct PipelineInner {
    inner: Arc<Inner>,
    id: u64,
    program: Arc<Linked>,
    vertex: Vec<VertexBufferLayout>,
    mode: u32,
    fixed: Fixed,
}

impl Drop for PipelineInner {
    fn drop(&mut self) {
        self.inner.dead.lock().unwrap_or_else(|e| e.into_inner()).pipelines.push(self.id);
    }
}

/// A program with fixed-function state ([`Device::create_render_pipeline`]).
#[derive(Clone)]
pub struct Pipeline {
    inner: Arc<PipelineInner>,
}

/// A render program for [`PipelineCache`]: the stages ([`compile_stage`]) and the colour targets the pixel stage
/// writes.
pub type GlslProgram = crate::rhi::Program;

/// Graphics pipelines by `program::PipelineKey`, built on first use: the fixed-function state comes from the same
/// `program::RenderStates` as on D3D12.
#[derive(Default)]
pub struct PipelineCache {
    pipelines: zengine_core::FastMap<PipelineKey, Pipeline>,
    created: usize,
}

impl PipelineCache {
    pub fn get(&mut self, device: &Device, program: &GlslProgram, key: &PipelineKey) -> Result<&Pipeline, String> {
        use std::collections::hash_map::Entry;
        match self.pipelines.entry(*key) {
            Entry::Occupied(e) => Ok(e.into_mut()),
            Entry::Vacant(e) => {
                if key.program != program.id {
                    return Err(format!("the key is of program {}, not {}", key.program, program.id));
                }
                let outputs = program.ps.as_ref().map(|_| program.outputs);
                let states = RenderStates::new(key, outputs, !device.bias_clamp());
                let vertex = key.vertex.buffers();
                let pipeline = device.create_render_pipeline(&PipelineDesc {
                    vs: &program.vs,
                    ps: program.ps.as_deref().filter(|_| states.fragment),
                    vertex: &vertex,
                    semantics: &[],
                    targets: &states.targets,
                    depth: states.depth,
                    topology: states.topology,
                    cull: states.cull,
                    wireframe: states.wireframe,
                    msaa4: key.msaa4,
                    alpha_to_coverage: states.alpha_to_coverage,
                })?;
                self.created += 1;
                Ok(e.insert(pipeline))
            }
        }
    }

    /// Pipelines created so far (a cleared cache keeps counting).
    pub fn created(&self) -> usize {
        self.created
    }

    pub fn clear(&mut self) {
        self.pipelines.clear();
    }
}

/// Timestamp queries: browsers have none between commands ([`Device::create_timestamps`] fails).
pub struct TimestampHeap {
    _never: !,
}

/// Ray tracing structures: WebGL has none.
pub struct AccelStructure {
    _never: !,
}

struct BufferInner {
    inner: Arc<Inner>,
    id: u64,
    raw: glow::Buffer,
    size: u64,
}

impl Drop for BufferInner {
    fn drop(&mut self) {
        self.inner.allocated_bytes.fetch_sub(self.size, Ordering::Relaxed);
        self.inner.dead.lock().unwrap_or_else(|e| e.into_inner()).buffers.push((self.id, self.raw));
    }
}

pub struct Buffer {
    inner: Arc<BufferInner>,
    pub size: u64,
    usage: BufferUsage,
}

/// What a register holds.
pub type Bind<'a> = crate::rhi::Bind<'a, View, Buffer, AccelStructure>;

/// Where constants or vertices of a draw come from: the list's upload (an offset in it) or a buffer.
#[derive(Clone)]
enum Source {
    Stream(u64),
    Buffer(Arc<BufferInner>, u64),
}

/// A recorded command. Views, buffers and pipelines are kept by the list until it is played.
enum Cmd {
    Clear(Arc<ViewInner>, [f32; 4]),
    ClearDepth(Arc<ViewInner>, f32, u8),
    Targets(Vec<Arc<ViewInner>>, Option<Arc<ViewInner>>),
    Pipeline(Arc<PipelineInner>),
    Constants(u32, Source),
    Textures(Vec<Option<Arc<ViewInner>>>),
    Samplers(Vec<u32>),
    Vertex(u32, Source),
    Index(Arc<BufferInner>, u64, bool),
    Stencil(u32),
    Scissor([u32; 4]),
    Viewport([f32; 4], [f32; 2]),
    /// `bytes` of the list's byte store at the offset.
    WriteBuffer(Arc<BufferInner>, u64, Range<usize>),
    ClearBuffer(Arc<BufferInner>, u64, u64),
    CopyBuffer(Arc<BufferInner>, u64, Arc<BufferInner>, u64, u64),
    CopyTexture {
        src: Arc<ViewInner>,
        from: [u32; 2],
        dst: Arc<ViewInner>,
        to: [u32; 2],
        size: [u32; 2],
    },
    WriteTexture {
        view: Arc<ViewInner>,
        mip: u32,
        layer: u32,
        origin: [u32; 3],
        size: [u32; 3],
        bytes: Range<usize>,
    },
    Draw {
        count: u32,
        instances: u32,
        first: u32,
        base_vertex: i32,
        first_instance: u32,
        indexed: bool,
    },
    ReadPixels(Arc<ViewInner>, Arc<BufferInner>),
    Present(Arc<ViewInner>),
}

impl Cmd {
    fn name(&self) -> &'static str {
        match self {
            Cmd::Clear(..) => "clear",
            Cmd::ClearDepth(..) => "clear_depth",
            Cmd::Targets(..) => "set_targets",
            Cmd::Pipeline(..) => "set_pipeline",
            Cmd::Constants(..) => "set_constants",
            Cmd::Textures(..) => "set_textures",
            Cmd::Samplers(..) => "set_samplers",
            Cmd::Vertex(..) => "set_vertex_buffer",
            Cmd::Index(..) => "set_index_buffer",
            Cmd::Stencil(..) => "set_stencil_reference",
            Cmd::Scissor(..) => "set_scissor",
            Cmd::Viewport(..) => "set_viewport",
            Cmd::WriteBuffer(..) => "write_buffer",
            Cmd::ClearBuffer(..) => "clear_buffer",
            Cmd::CopyBuffer(..) => "copy_buffer",
            Cmd::CopyTexture { .. } => "copy_texture",
            Cmd::WriteTexture { .. } => "write_texture",
            Cmd::Draw { .. } => "draw",
            Cmd::ReadPixels(..) => "read_back",
            Cmd::Present(..) => "present",
        }
    }
}

/// Commands recorded for [`Device::submit`], which plays them. Constants, textures and vertex buffers set apply to
/// the draws that follow.
pub struct CommandList {
    inner: Arc<Inner>,
    cmds: Vec<Cmd>,
    /// The list's constants and vertex data, uploaded when it is played.
    constants: Vec<u8>,
    vertices: Vec<u8>,
    /// Data of buffer and texture writes.
    bytes: Vec<u8>,
    /// The first error of a recorded command (they return nothing), for [`Device::submit`].
    error: Option<String>,
}

impl CommandList {
    pub fn wait_compute(&mut self, _value: u64) {}

    pub fn release_for_compute(&mut self, _v: &View) {}

    /// Fills render target view `v` (every layer) with `rgba`.
    pub fn clear(&mut self, v: &View, rgba: [f32; 4]) {
        self.cmds.push(Cmd::Clear(v.inner.clone(), rgba));
    }

    /// Fills the depth view `v` with `depth` (and its stencil with `stencil`).
    pub fn clear_depth(&mut self, v: &View, depth: f32, stencil: u8) {
        self.cmds.push(Cmd::ClearDepth(v.inner.clone(), depth, stencil));
    }

    /// The next draws go to all of `t` (one mip).
    pub fn set_target(&mut self, t: &View) {
        self.set_targets(&[t], None);
    }

    /// The next draws go to `colors` and `depth` (views of one mip and one layer each, of one size), with the
    /// viewport and scissor covering them.
    pub fn set_targets(&mut self, colors: &[&View], depth: Option<&View>) {
        if colors.iter().chain(&depth).any(|v| v.inner.layers.len() > 1) {
            self.error.get_or_insert_with(|| "WebGL 2: draws into more than one layer at once".into());
        }
        let colors = colors.iter().map(|v| v.inner.clone()).collect();
        self.cmds.push(Cmd::Targets(colors, depth.map(|v| v.inner.clone())));
    }

    /// The pipeline of the next draws.
    pub fn set_pipeline(&mut self, p: &Pipeline) {
        self.cmds.push(Cmd::Pipeline(p.inner.clone()));
    }

    /// The bindings set from here on are for draws (WebGL 2 has nothing else).
    pub fn bind_for_draws(&mut self) {}

    pub fn use_texture(&mut self, _v: &View) {}

    /// Constant buffer `b<slot>` of the next draws reads a copy of `data`; other draws keep theirs.
    pub fn set_constants(&mut self, slot: u32, data: &[u8]) -> Result<(), String> {
        assert!(slot < MAX_CB_SLOTS, "constant buffer b{slot}");
        let at = self.constants.len().next_multiple_of(self.inner.uniform_align);
        self.constants.resize(at, 0);
        self.constants.extend_from_slice(data);
        self.cmds.push(Cmd::Constants(slot, Source::Stream(at as u64)));
        Ok(())
    }

    /// Constant buffer `b<slot>` reads `b` from `offset` (a multiple of 256).
    pub fn set_constant_buffer(&mut self, slot: u32, b: &Buffer, offset: u64) {
        assert!(slot < MAX_CB_SLOTS, "constant buffer b{slot}");
        self.cmds.push(Cmd::Constants(slot, Source::Buffer(b.inner.clone(), offset)));
    }

    pub fn begin_bundle(&mut self, _colors: &[Format], _depth: Option<Format>) -> Result<(), String> {
        Ok(())
    }

    pub fn finish_bundle(&mut self) -> Result<RenderBundle, String> {
        Ok(())
    }

    pub fn execute_bundle(&mut self, _bundle: &RenderBundle) {}

    /// Texture registers `t0..` of the next draws read `views` (None: nothing there).
    pub fn set_textures(&mut self, views: &[Option<&View>]) -> Result<(), String> {
        assert!(views.len() as u32 <= SRV_SLOTS, "{} textures", views.len());
        self.cmds.push(Cmd::Textures(views.iter().map(|v| v.map(|v| v.inner.clone())).collect()));
        Ok(())
    }

    /// Registers `t0..` of the next draws: textures (shaders see no buffers in WebGL 2).
    pub fn set_resources(&mut self, binds: &[Bind]) -> Result<(), String> {
        assert!(binds.len() as u32 <= SRV_SLOTS, "{} resources", binds.len());
        let views = binds
            .iter()
            .map(|b| match b {
                Bind::None => None,
                Bind::Texture(v) => Some(v.inner.clone()),
                Bind::Buffer(..) => {
                    self.inner.warn_once("buffers in texture registers are not seen by WebGL 2 shaders".into());
                    None
                }
                Bind::Accel(a) => match a._never {},
            })
            .collect();
        self.cmds.push(Cmd::Textures(views));
        Ok(())
    }

    /// Storage registers: WebGL 2 has none (ignored, logged once).
    pub fn set_storage(&mut self, binds: &[Bind]) -> Result<(), String> {
        self.set_unordered_storage(binds)
    }

    /// [`Self::set_storage`].
    pub fn set_unordered_storage(&mut self, binds: &[Bind]) -> Result<(), String> {
        if binds.iter().any(|b| !matches!(b, Bind::None)) {
            self.inner.warn_once("WebGL 2 has no storage bindings: they are ignored".into());
        }
        Ok(())
    }

    /// Sampler registers `s0..` of the next draws.
    pub fn set_samplers(&mut self, samplers: &[Sampler]) -> Result<(), String> {
        assert!(samplers.len() as u32 <= SAMPLER_SLOTS, "{} samplers", samplers.len());
        self.cmds.push(Cmd::Samplers(samplers.iter().map(|s| s.id).collect()));
        Ok(())
    }

    /// Vertex buffer `slot` of the next draws reads `b` from `offset`, at the stride of the pipeline's layout.
    pub fn set_vertex_buffer(&mut self, slot: u32, b: &Buffer, offset: u64) {
        self.cmds.push(Cmd::Vertex(slot, Source::Buffer(b.inner.clone(), offset)));
    }

    /// Vertex buffer `slot` of the next draws reads a copy of `data`.
    pub fn set_vertex_data(&mut self, slot: u32, data: &[u8]) -> Result<(), String> {
        let at = self.vertices.len().next_multiple_of(16);
        self.vertices.resize(at, 0);
        self.vertices.extend_from_slice(data);
        self.cmds.push(Cmd::Vertex(slot, Source::Stream(at as u64)));
        Ok(())
    }

    /// The index buffer of the next indexed draws: `b` from `offset`, 32-bit indices or 16-bit.
    pub fn set_index_buffer(&mut self, b: &Buffer, offset: u64, wide: bool) {
        if !b.usage.contains(BufferUsage::INDEX) {
            self.error.get_or_insert_with(|| "WebGL 2: an index buffer made without BufferUsage::INDEX".into());
        }
        self.cmds.push(Cmd::Index(b.inner.clone(), offset, wide));
    }

    /// The stencil reference value of the next draws.
    pub fn set_stencil_reference(&mut self, reference: u32) {
        self.cmds.push(Cmd::Stencil(reference));
    }

    /// Clips the next draws to a rectangle of the targets.
    pub fn set_scissor(&mut self, x: u32, y: u32, width: u32, height: u32) {
        self.cmds.push(Cmd::Scissor([x, y, width, height]));
    }

    /// Maps the next draws to part of the targets (and of the depth range).
    pub fn set_viewport(&mut self, x: f32, y: f32, width: f32, height: f32, depth: Range<f32>) {
        self.cmds.push(Cmd::Viewport([x, y, width, height], [depth.start, depth.end]));
    }

    /// Bytes of the list's store holding `data`.
    fn store(&mut self, data: &[u8]) -> Range<usize> {
        let at = self.bytes.len();
        self.bytes.extend_from_slice(data);
        at..self.bytes.len()
    }

    /// Copies `data` into `b` at `offset`.
    pub fn write_buffer(&mut self, b: &Buffer, offset: u64, data: &[u8]) -> Result<(), String> {
        let len = (data.len() as u64).min(b.size.saturating_sub(offset)) as usize;
        if len > 0 {
            let bytes = self.store(&data[..len]);
            self.cmds.push(Cmd::WriteBuffer(b.inner.clone(), offset, bytes));
        }
        Ok(())
    }

    /// Zeroes `size` bytes of `b` from `offset`.
    pub fn clear_buffer(&mut self, b: &Buffer, offset: u64, size: u64) -> Result<(), String> {
        let size = size.min(b.size.saturating_sub(offset));
        if size > 0 {
            self.cmds.push(Cmd::ClearBuffer(b.inner.clone(), offset, size));
        }
        Ok(())
    }

    pub fn begin_debug_event(&mut self, _name: &str) {}
    pub fn end_debug_event(&mut self) {}
    pub fn set_debug_marker(&mut self, _name: &str) {}
    pub fn write_timestamp(&mut self, heap: &TimestampHeap, _index: u32) {
        match heap._never {}
    }

    pub fn resolve_timestamps(&mut self, heap: &TimestampHeap, _count: u32, _dst: &Buffer) {
        match heap._never {}
    }

    /// Copies `size` bytes of `src` from `src_offset` to `dst` at `dst_offset`. A [`BufferUsage::MAP_READ`] `dst`
    /// is read once the list is done ([`Device::read_buffer_now`]).
    pub fn copy_buffer(&mut self, src: &Buffer, src_offset: u64, dst: &Buffer, dst_offset: u64, size: u64) {
        self.cmds.push(Cmd::CopyBuffer(src.inner.clone(), src_offset, dst.inner.clone(), dst_offset, size));
    }

    /// Copies the first mip and layer of `src` to those of `dst` (same size and format family).
    pub fn copy_texture(&mut self, src: &View, dst: &View) {
        self.copy_texture_rect(src, [0, 0], dst, [0, 0], [src.width, src.height]);
    }

    /// Copies the `size` rectangle of `src` at `from` to `dst` at `to` (the first mip and layer of each view).
    pub fn copy_texture_rect(&mut self, src: &View, from: [u32; 2], dst: &View, to: [u32; 2], size: [u32; 2]) {
        let (src, dst) = (src.inner.clone(), dst.inner.clone());
        self.cmds.push(Cmd::CopyTexture { src, from, dst, to, size });
    }

    /// Copies `data` (tightly packed rows of pixels or blocks, layer after layer of a 3D mip) into mip `mip` of layer
    /// `layer` of `t`.
    pub fn write_texture(&mut self, t: &Texture, mip: u32, layer: u32, data: &[u8]) -> Result<(), String> {
        let d = &t.view.inner.texture.desc;
        let d3 = d.dimension == Dimension::D3;
        let (w, h) = d.mip_size(mip);
        let slices = if d3 { (d.layers >> mip).max(1) } else { 1 };
        let view = t.view.inner.clone();
        self.write_region(view, mip, if d3 { 0 } else { layer }, [0; 3], [w, h, slices], data)
    }

    /// Copies `data` (tightly packed rows of pixels, slice after slice) into the box of `size` pixels at `origin` of the
    /// first mip and layer of the texture of `v` (not block-compressed).
    pub fn write_texture_box(&mut self, v: &View, origin: [u32; 3], size: [u32; 3], data: &[u8]) -> Result<(), String> {
        self.write_region(v.inner.clone(), 0, 0, origin, size, data)
    }

    fn write_region(
        &mut self,
        view: Arc<ViewInner>,
        mip: u32,
        layer: u32,
        origin: [u32; 3],
        size: [u32; 3],
        data: &[u8],
    ) -> Result<(), String> {
        let f = view.texture.desc.format;
        let (row, rows) = f.rows(size[0], size[1]);
        let need = row as usize * rows as usize * size[2] as usize;
        if data.len() < need {
            return Err(format!("WebGL 2: {} bytes for a texture region of {need}", data.len()));
        }
        let bytes = self.store(&data[..need]);
        if is_bgra(f) {
            self.bytes[bytes.clone()].as_chunks_mut::<4>().0.iter_mut().for_each(|p| p.swap(0, 2));
        }
        self.cmds.push(Cmd::WriteTexture { view, mip, layer, origin, size, bytes });
        Ok(())
    }

    /// Fails: browsers have no ray tracing.
    pub fn build_blas(&mut self, _positions: &[[f32; 3]], _indices: &[u32]) -> Result<Arc<AccelStructure>, String> {
        Err("WebGL 2 has no ray tracing".into())
    }

    pub fn build_blas_ex(
        &mut self,
        _positions: &[[f32; 3]],
        _indices: &[u32],
        _opaque: bool,
    ) -> Result<Arc<AccelStructure>, String> {
        Err("WebGL 2 has no ray tracing".into())
    }

    /// Fails: browsers have no ray tracing.
    pub fn build_tlas(
        &mut self,
        _instances: &[(&Arc<AccelStructure>, [f32; 12], u32, u8)],
    ) -> Result<Arc<AccelStructure>, String> {
        Err("WebGL 2 has no ray tracing".into())
    }

    /// Draws `vertices` vertices (`SV_VertexID` from 0) `instances` times.
    pub fn draw(&mut self, vertices: u32, instances: u32) {
        self.draw_from(vertices, instances, 0, 0);
    }

    /// Draws `vertices` vertices from `first_vertex`, `instances` times from `first_instance`.
    pub fn draw_from(&mut self, vertices: u32, instances: u32, first_vertex: u32, first_instance: u32) {
        let (count, first, base_vertex) = (vertices, first_vertex, 0);
        self.cmds.push(Cmd::Draw { count, instances, first, base_vertex, first_instance, indexed: false });
    }

    /// Draws `indices` indices of the index buffer from `first_index` (plus `base_vertex`), `instances` times from
    /// `first_instance`.
    pub fn draw_indexed(
        &mut self,
        indices: u32,
        instances: u32,
        first_index: u32,
        base_vertex: i32,
        first_instance: u32,
    ) {
        let (count, first) = (indices, first_index);
        self.cmds.push(Cmd::Draw { count, instances, first, base_vertex, first_instance, indexed: true });
    }

    /// WebGL 2 has no indirect draws: skipped (logged once). The renderer makes none without compute.
    pub fn draw_indexed_indirect(&mut self, _args: &Buffer, _offset: u64) {
        self.inner.warn_once("WebGL 2 has no indirect draws: skipped".into());
    }

    /// [`Self::draw_indexed_indirect`].
    pub fn draw_indexed_indirect_multi(&mut self, args: &Buffer, offset: u64, _count: u32, _stride: u32) {
        self.draw_indexed_indirect(args, offset);
    }

    /// Indexed draws of the bound buffers, each with its own index range, base vertex and instances: direct draws
    /// one by one (browsers have no multi-draw indirect).
    pub fn draw_indexed_multi(&mut self, draws: &[crate::rhi::DrawIndexed]) -> Result<(), String> {
        for d in draws {
            self.draw_indexed(d.indices, d.instances, d.first_index, d.base_vertex, d.first_instance);
        }
        Ok(())
    }

    /// WebGL 2 has no compute shaders: skipped (logged once).
    pub fn dispatch(&mut self, _x: u32, _y: u32, _z: u32) {
        self.inner.warn_once("WebGL 2 has no compute shaders: a dispatch is skipped".into());
    }

    /// [`Self::dispatch`].
    pub fn dispatch_indirect(&mut self, _args: &Buffer, _offset: u64) {
        self.dispatch(0, 0, 0);
    }
}

/// What the commands played so far have set, borrowing slices directly from the list without cloning (backlog G-13.4).
#[derive(Default)]
struct Logical<'a> {
    colors: &'a [Arc<ViewInner>],
    depth: Option<&'a ViewInner>,
    /// Cached framebuffer for `(colors, depth)` at layer 0; invalidated by `Cmd::Targets`.
    fb: Option<glow::Framebuffer>,
    pipeline: Option<&'a PipelineInner>,
    constants: [Option<&'a Source>; MAX_CB_SLOTS as usize],
    textures: &'a [Option<Arc<ViewInner>>],
    samplers: &'a [u32],
    vertex: SmallVec<[Option<&'a Source>; 8]>,
    index: Option<(&'a BufferInner, u64, bool)>,
    stencil: u32,
    viewport: [i32; 4],
    depth_range: [f32; 2],
    scissor: [i32; 4],
}

/// Plays a list on the context.
struct Player<'a> {
    i: &'a Inner,
    ctx: &'a mut Ctx,
    list: &'a CommandList,
    state: Logical<'a>,
}

impl<'a> Player<'a> {
    fn new(i: &'a Inner, ctx: &'a mut Ctx, list: &'a CommandList) -> Player<'a> {
        Player { i, ctx, list, state: Logical::default() }
    }

    fn play(mut self) -> Result<(), String> {
        let gl = &self.i.gl;
        // SAFETY: plain calls on the current context; stream buffers grow geometrically to avoid per-submit reallocs.
        unsafe {
            if !self.list.constants.is_empty() {
                let need = self.list.constants.len() + CHUNK_TAIL;
                gl.bind_buffer(glow::UNIFORM_BUFFER, Some(self.ctx.constants));
                if need > self.ctx.constants_cap {
                    let cap = need.next_power_of_two();
                    gl.buffer_data_size(glow::UNIFORM_BUFFER, cap as i32, glow::STREAM_DRAW);
                    self.ctx.constants_cap = cap;
                }
                gl.buffer_sub_data_u8_slice(glow::UNIFORM_BUFFER, 0, &self.list.constants);
            }
            if !self.list.vertices.is_empty() {
                let need = self.list.vertices.len();
                gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.ctx.vertices));
                if need > self.ctx.vertices_cap {
                    let cap = need.next_power_of_two();
                    gl.buffer_data_size(glow::ARRAY_BUFFER, cap as i32, glow::STREAM_DRAW);
                    self.ctx.vertices_cap = cap;
                }
                gl.buffer_sub_data_u8_slice(glow::ARRAY_BUFFER, 0, &self.list.vertices);
                self.ctx.bound.array_buffer = Some(self.ctx.vertices);
            }
        }
        let list = self.list;
        for cmd in &list.cmds {
            self.command(cmd)?;
            if self.i.check {
                // SAFETY: a plain call on the current context.
                let e = unsafe { gl.get_error() };
                if e != glow::NO_ERROR {
                    zengine_core::log_error!("{NAME}: {} left error {e:#x}", cmd.name());
                }
            }
        }
        Ok(())
    }

    fn command(&mut self, cmd: &'a Cmd) -> Result<(), String> {
        let (i, list) = (self.i, self.list);
        let gl = &i.gl;
        let s = &mut self.state;
        match cmd {
            Cmd::Clear(v, rgba) => self.clear_color(v, *rgba),
            Cmd::ClearDepth(v, depth, stencil) => self.clear_depth(v, *depth, *stencil),
            Cmd::Targets(colors, depth) => {
                s.colors = colors.as_slice();
                s.depth = depth.as_deref();
                s.fb = None;
                let first = colors.first().map(|v| &**v).or(s.depth);
                let (w, h) = first.map_or((1, 1), |v| v.texture.desc.mip_size(v.mips.start));
                s.viewport = [0, 0, w as i32, h as i32];
                s.depth_range = [0.0, 1.0];
                s.scissor = [0, 0, w as i32, h as i32];
            }
            Cmd::Pipeline(p) => s.pipeline = Some(p),
            Cmd::Constants(slot, source) => s.constants[*slot as usize] = Some(source),
            Cmd::Textures(views) => s.textures = views.as_slice(),
            Cmd::Samplers(ids) => s.samplers = ids.as_slice(),
            Cmd::Vertex(slot, source) => {
                let slot = *slot as usize;
                if s.vertex.len() <= slot {
                    s.vertex.resize(slot + 1, None);
                }
                s.vertex[slot] = Some(source);
            }
            Cmd::Index(b, offset, wide) => s.index = Some((b, *offset, *wide)),
            Cmd::Stencil(reference) => s.stencil = *reference,
            Cmd::Scissor([x, y, w, h]) => s.scissor = [*x as i32, *y as i32, *w as i32, *h as i32],
            Cmd::Viewport([x, y, w, h], range) => {
                s.viewport = [x.round() as i32, y.round() as i32, w.round() as i32, h.round() as i32];
                s.depth_range = *range;
            }
            // SAFETY: the buffer is alive (the list keeps it); the range lies inside it.
            Cmd::WriteBuffer(b, offset, bytes) => unsafe {
                gl.bind_buffer(glow::COPY_WRITE_BUFFER, Some(b.raw));
                gl.buffer_sub_data_u8_slice(glow::COPY_WRITE_BUFFER, *offset as i32, &list.bytes[bytes.clone()]);
            },
            // SAFETY: as above.
            Cmd::ClearBuffer(b, offset, size) => unsafe {
                gl.bind_buffer(glow::COPY_WRITE_BUFFER, Some(b.raw));
                gl.buffer_sub_data_u8_slice(glow::COPY_WRITE_BUFFER, *offset as i32, &vec![0; *size as usize]);
            },
            // SAFETY: both buffers are alive; the ranges lie inside them.
            Cmd::CopyBuffer(src, so, dst, d, size) => unsafe {
                let size = (*size).min(src.size.saturating_sub(*so)).min(dst.size.saturating_sub(*d));
                gl.bind_buffer(glow::COPY_READ_BUFFER, Some(src.raw));
                gl.bind_buffer(glow::COPY_WRITE_BUFFER, Some(dst.raw));
                gl.copy_buffer_sub_data(
                    glow::COPY_READ_BUFFER,
                    glow::COPY_WRITE_BUFFER,
                    *so as i32,
                    *d as i32,
                    size as i32,
                );
            },
            Cmd::CopyTexture { src, from, dst, to, size } => self.copy_texture(src, *from, dst, *to, *size),
            Cmd::WriteTexture { view, mip, layer, origin, size, bytes } => {
                self.write_texture(view, *mip, *layer, *origin, *size, &list.bytes[bytes.clone()])
            }
            Cmd::Draw { count, instances, first, base_vertex, first_instance, indexed } => {
                if *count > 0 && *instances > 0 {
                    self.draw(*count, *instances, *first, *base_vertex, *first_instance, *indexed)?;
                }
            }
            Cmd::ReadPixels(v, b) => self.read_pixels(v, b),
            Cmd::Present(v) => self.present(v),
        }
        Ok(())
    }

    /// Binds the framebuffer of the views (layer `layer` of each) for drawing and reading.
    fn framebuffer(&mut self, colors: &[&ViewInner], depth: Option<&ViewInner>, layer: u32) -> glow::Framebuffer {
        let at = |v: &ViewInner| v.attach(v.layers.start + layer);
        let key = (colors.iter().map(|v| at(v)).collect(), depth.map(at));
        self.i.bind_framebuffer(self.ctx, key)
    }

    /// Binds and caches the layer-0 framebuffer for the current `self.state.colors` and `self.state.depth`.
    fn target_framebuffer(&mut self) -> glow::Framebuffer {
        if let Some(fb) = self.state.fb {
            if self.ctx.bound.framebuffer != Some(Some(fb)) {
                // SAFETY: `fb` was made for the current live targets and stays valid for this list.
                unsafe { self.i.gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fb)) };
                self.ctx.bound.framebuffer = Some(Some(fb));
            }
            return fb;
        }
        let at = |v: &ViewInner| v.attach(v.layers.start);
        let key = (self.state.colors.iter().map(|v| at(v)).collect(), self.state.depth.map(at));
        let fb = self.i.bind_framebuffer(self.ctx, key);
        self.state.fb = Some(fb);
        fb
    }

    /// Clears with nothing masked or scissored; the next draw sets its state again.
    fn unmasked(&mut self, clear: impl FnOnce(&glow::Context)) {
        let gl = &self.i.gl;
        // SAFETY: plain state calls on the current context.
        unsafe {
            gl.disable(glow::SCISSOR_TEST);
            gl.color_mask(true, true, true, true);
            gl.depth_mask(true);
            gl.stencil_mask(0xFF);
            clear(gl);
            gl.enable(glow::SCISSOR_TEST);
        }
        self.ctx.bound.fixed = None;
    }

    fn clear_color(&mut self, v: &ViewInner, rgba: [f32; 4]) {
        let f = v.texture.stored;
        for layer in 0..v.layers.len() as u32 {
            let fb = self.framebuffer(&[v], None, layer);
            self.i.draw_buffers(self.ctx, fb, 1, 1);
            // SAFETY: a clear of the bound framebuffer's first colour buffer.
            self.unmasked(|gl| unsafe {
                match f {
                    Format::R32Uint => gl.clear_buffer_u32_slice(glow::COLOR, 0, &rgba.map(|c| c as u32)),
                    _ => gl.clear_buffer_f32_slice(glow::COLOR, 0, &rgba),
                }
            });
        }
    }

    fn clear_depth(&mut self, v: &ViewInner, depth: f32, stencil: u8) {
        let has_stencil = v.texture.stored.has_stencil();
        for layer in 0..v.layers.len() as u32 {
            self.framebuffer(&[], Some(v), layer);
            // SAFETY: a clear of the bound framebuffer's depth buffer.
            self.unmasked(|gl| unsafe {
                if has_stencil {
                    gl.clear_buffer_depth_stencil(glow::DEPTH_STENCIL, 0, depth, stencil as i32);
                } else {
                    gl.clear_buffer_f32_slice(glow::DEPTH, 0, &[depth]);
                }
            });
        }
    }

    /// Copies with `blitFramebuffer` (WebGL 2 copies no textures otherwise): renderable formats only.
    fn copy_texture(&mut self, src: &ViewInner, from: [u32; 2], dst: &ViewInner, to: [u32; 2], size: [u32; 2]) {
        let f = src.texture.stored;
        if gl_format(f).1.is_none() {
            self.i.warn_once(format!("WebGL 2 cannot copy {f:?} textures: skipped"));
            return;
        }
        let depth = f.is_depth();
        let fb = |player: &mut Player, v: &ViewInner| {
            let a = v.attach(v.layers.start);
            let key = if depth { (SmallVec::new(), Some(a)) } else { (smallvec::smallvec![a], None) };
            player.i.bind_framebuffer(player.ctx, key);
            player.ctx.bound.framebuffer.flatten()
        };
        let read = fb(self, src);
        let draw = fb(self, dst);
        let gl = &self.i.gl;
        let mask = match (depth, f.has_stencil()) {
            (false, _) => glow::COLOR_BUFFER_BIT,
            (true, false) => glow::DEPTH_BUFFER_BIT,
            (true, true) => glow::DEPTH_BUFFER_BIT | glow::STENCIL_BUFFER_BIT,
        };
        let ([x, y], [u, v], [w, h]) = (from.map(|c| c as i32), to.map(|c| c as i32), size.map(|c| c as i32));
        // SAFETY: both framebuffers were just made of live textures.
        unsafe {
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, read);
            gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, draw);
            gl.disable(glow::SCISSOR_TEST);
            gl.blit_framebuffer(x, y, x + w, y + h, u, v, u + w, v + h, mask, glow::NEAREST);
            gl.enable(glow::SCISSOR_TEST);
        }
        self.ctx.bound.framebuffer = None;
    }

    fn write_texture(&mut self, v: &ViewInner, mip: u32, layer: u32, origin: [u32; 3], size: [u32; 3], data: &[u8]) {
        let t = &v.texture;
        let gl = &self.i.gl;
        self.i.unit(self.ctx, 0);
        let (internal, plain) = gl_format(t.stored);
        let [x, y, z] = origin.map(|c| c as i32);
        let [w, h, d] = size.map(|c| c as i32);
        let mip = mip as i32;
        // SAFETY: the texture is alive; `data` holds the region (checked when recorded).
        unsafe {
            gl.bind_texture(t.target, Some(t.raw));
            self.ctx.bound.units[0] = (t.target, Some(t.raw), self.ctx.bound.units[0].2);
            match (t.target, plain) {
                (glow::TEXTURE_2D, Some((format, ty))) => {
                    let data = glow::PixelUnpackData::Slice(Some(data));
                    gl.tex_sub_image_2d(t.target, mip, x, y, w, h, format, ty, data);
                }
                (glow::TEXTURE_CUBE_MAP, Some((format, ty))) => {
                    let face = glow::TEXTURE_CUBE_MAP_POSITIVE_X + layer;
                    gl.tex_sub_image_2d(face, mip, x, y, w, h, format, ty, glow::PixelUnpackData::Slice(Some(data)));
                }
                (glow::TEXTURE_3D, Some((format, ty))) => {
                    let data = glow::PixelUnpackData::Slice(Some(data));
                    gl.tex_sub_image_3d(t.target, mip, x, y, z, w, h, d, format, ty, data);
                }
                (_, Some((format, ty))) => {
                    let data = glow::PixelUnpackData::Slice(Some(data));
                    gl.tex_sub_image_3d(t.target, mip, x, y, layer as i32, w, h, 1, format, ty, data);
                }
                (glow::TEXTURE_2D, None) => {
                    let data = glow::CompressedPixelUnpackData::Slice(data);
                    gl.compressed_tex_sub_image_2d(t.target, mip, x, y, w, h, internal, data);
                }
                (glow::TEXTURE_CUBE_MAP, None) => {
                    let face = glow::TEXTURE_CUBE_MAP_POSITIVE_X + layer;
                    let data = glow::CompressedPixelUnpackData::Slice(data);
                    gl.compressed_tex_sub_image_2d(face, mip, x, y, w, h, internal, data);
                }
                (glow::TEXTURE_3D, None) => {
                    let data = glow::CompressedPixelUnpackData::Slice(data);
                    gl.compressed_tex_sub_image_3d(t.target, mip, x, y, z, w, h, d, internal, data);
                }
                (_, None) => {
                    let data = glow::CompressedPixelUnpackData::Slice(data);
                    gl.compressed_tex_sub_image_3d(t.target, mip, x, y, layer as i32, w, h, 1, internal, data);
                }
            }
        }
    }

    fn read_pixels(&mut self, v: &ViewInner, b: &BufferInner) {
        self.framebuffer(&[v], None, 0);
        let (w, h) = v.texture.desc.mip_size(v.mips.start);
        let gl = &self.i.gl;
        // SAFETY: the buffer holds `w * h * 4` bytes (made for it); the framebuffer reads the view.
        unsafe {
            gl.bind_buffer(glow::PIXEL_PACK_BUFFER, Some(b.raw));
            let at = glow::PixelPackData::BufferOffset(0);
            gl.read_pixels(0, 0, w as i32, h as i32, glow::RGBA, glow::UNSIGNED_BYTE, at);
            gl.bind_buffer(glow::PIXEL_PACK_BUFFER, None);
        }
    }

    /// Copies the view to the canvas, upside down (the canvas's first row is at the bottom), scaled to its size.
    fn present(&mut self, v: &ViewInner) {
        self.framebuffer(&[v], None, 0);
        let (w, h) = v.texture.desc.mip_size(v.mips.start);
        let (mut cw, mut ch) = (0, 0);
        // SAFETY: Emscripten's call on the context made in `Device::new`.
        unsafe { emscripten_webgl_get_drawing_buffer_size(self.i.context, &mut cw, &mut ch) };
        let (cw, ch) = if cw > 0 && ch > 0 { (cw, ch) } else { (w as i32, h as i32) };
        let filter = if (cw, ch) == (w as i32, h as i32) { glow::NEAREST } else { glow::LINEAR };
        let gl = &self.i.gl;
        // SAFETY: the view's framebuffer is bound for reading; the canvas is the default framebuffer.
        unsafe {
            gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, None);
            gl.disable(glow::SCISSOR_TEST);
            gl.blit_framebuffer(0, 0, w as i32, h as i32, 0, ch, cw, 0, glow::COLOR_BUFFER_BIT, filter);
            gl.enable(glow::SCISSOR_TEST);
        }
        self.ctx.bound.framebuffer = None;
    }

    /// Sets what the draw needs that the context does not have, then draws.
    fn draw(
        &mut self,
        count: u32,
        instances: u32,
        first: u32,
        base_vertex: i32,
        first_instance: u32,
        indexed: bool,
    ) -> Result<(), String> {
        let Some(p) = self.state.pipeline else {
            return Err("WebGL 2: a draw without a pipeline".into());
        };
        if self.state.colors.is_empty() && self.state.depth.is_none() {
            return Err("WebGL 2: a draw without targets".into());
        }
        let idx_buf = if indexed {
            let Some((buffer, offset, wide)) = self.state.index else {
                return Err("WebGL 2: an indexed draw without an index buffer".into());
            };
            Some((buffer, offset, wide))
        } else {
            None
        };
        let fb = self.target_framebuffer();
        let i = self.i;
        let gl = &i.gl;
        let linked = &p.program;
        let bindings = linked.bindings(self.ctx)?;
        i.draw_buffers(self.ctx, fb, self.state.colors.len(), linked.outputs);
        // SAFETY: plain state calls on the current context with objects the list keeps alive.
        unsafe {
            if self.ctx.bound.program != Some(linked.raw) {
                gl.use_program(Some(linked.raw));
                self.ctx.bound.program = Some(linked.raw);
            }
            if let Some(loc) = &bindings.first_instance
                && linked.instance_value.swap(first_instance, Ordering::Relaxed) != first_instance
            {
                gl.uniform_1_u32(Some(loc), first_instance);
            }
            self.fixed(Fixed { stencil_reference: self.state.stencil, ..p.fixed });
            let b = &mut self.ctx.bound;
            if b.viewport != self.state.viewport {
                let [x, y, w, h] = self.state.viewport;
                gl.viewport(x, y, w, h);
                b.viewport = self.state.viewport;
            }
            if b.depth_range != self.state.depth_range {
                gl.depth_range_f32(self.state.depth_range[0], self.state.depth_range[1]);
                b.depth_range = self.state.depth_range;
            }
            if b.scissor != Some(self.state.scissor) {
                let [x, y, w, h] = self.state.scissor;
                gl.scissor(x, y, w, h);
                b.scissor = Some(self.state.scissor);
            }
            self.blocks(bindings);
            self.units(bindings);
            // Use a cached VAO for static buffer draws with base_vertex == 0 && first_instance == 0 (backlog G-13.4).
            let cached_vao = base_vertex == 0
                && first_instance == 0
                && !p.vertex.is_empty()
                && (0..p.vertex.len())
                    .all(|slot| matches!(self.state.vertex.get(slot), Some(Some(Source::Buffer(..)))));
            if cached_vao {
                let mut buffers: SmallVec<[(u64, u64); 4]> = SmallVec::with_capacity(p.vertex.len());
                for slot in 0..p.vertex.len() {
                    if let Some(Some(Source::Buffer(buf, off))) = self.state.vertex.get(slot) {
                        buffers.push((buf.id, *off));
                    }
                }
                let key = VaoKey { pipeline: p.id, buffers, index: idx_buf.map(|(buf, _, _)| buf.id) };
                if let Some(&vao) = self.ctx.vaos.get(&key) {
                    if self.ctx.bound.vao != Some(vao) {
                        gl.bind_vertex_array(Some(vao));
                        self.ctx.bound.vao = Some(vao);
                    }
                } else {
                    if self.ctx.vaos.len() >= 512 {
                        gl.bind_vertex_array(Some(self.ctx.default_vao));
                        self.ctx.bound.vao = Some(self.ctx.default_vao);
                        for vao in self.ctx.vaos.drain().map(|(_, v)| v) {
                            gl.delete_vertex_array(vao);
                        }
                    }
                    let vao = gl.create_vertex_array().map_err(|e| format!("WebGL 2: {e}"))?;
                    gl.bind_vertex_array(Some(vao));
                    self.ctx.bound.vao = Some(vao);
                    for (slot, layout) in p.vertex.iter().enumerate() {
                        let Some(Some(Source::Buffer(buf, offset))) = self.state.vertex.get(slot) else {
                            continue;
                        };
                        if self.ctx.bound.array_buffer != Some(buf.raw) {
                            gl.bind_buffer(glow::ARRAY_BUFFER, Some(buf.raw));
                            self.ctx.bound.array_buffer = Some(buf.raw);
                        }
                        for a in &layout.attributes {
                            let (size, ty, integer) = vertex_format(a.format);
                            let at = (*offset + a.offset as u64) as i32;
                            if integer {
                                gl.vertex_attrib_pointer_i32(a.location, size, ty, layout.stride as i32, at);
                            } else {
                                gl.vertex_attrib_pointer_f32(a.location, size, ty, false, layout.stride as i32, at);
                            }
                            if layout.instance {
                                gl.vertex_attrib_divisor(a.location, 1);
                            }
                            gl.enable_vertex_attrib_array(a.location);
                        }
                    }
                    if let Some((buf, _, _)) = idx_buf {
                        gl.bind_buffer(glow::ELEMENT_ARRAY_BUFFER, Some(buf.raw));
                    }
                    self.ctx.vaos.insert(key, vao);
                }
            } else {
                if self.ctx.bound.vao != Some(self.ctx.default_vao) {
                    gl.bind_vertex_array(Some(self.ctx.default_vao));
                    self.ctx.bound.vao = Some(self.ctx.default_vao);
                }
                self.attributes(p, base_vertex, first_instance)?;
                if let Some((buffer, _, _)) = idx_buf
                    && self.ctx.bound.index != Some(buffer.raw)
                {
                    gl.bind_buffer(glow::ELEMENT_ARRAY_BUFFER, Some(buffer.raw));
                    self.ctx.bound.index = Some(buffer.raw);
                }
            }
            if let Some((_, offset, wide)) = idx_buf {
                let (ty, size) = if wide { (glow::UNSIGNED_INT, 4) } else { (glow::UNSIGNED_SHORT, 2) };
                let at = offset + first as u64 * size;
                gl.draw_elements_instanced(p.mode, count as i32, ty, at as i32, instances as i32);
            } else {
                gl.draw_arrays_instanced(p.mode, first as i32, count as i32, instances as i32);
            }
        }
        Ok(())
    }

    /// Sets the fixed-function state of `f` where it differs from what the context has.
    fn fixed(&mut self, f: Fixed) {
        if self.ctx.bound.fixed == Some(f) {
            return;
        }
        let gl = &self.i.gl;
        let toggle = |cap, on: bool| {
            // SAFETY: plain state calls.
            unsafe { if on { gl.enable(cap) } else { gl.disable(cap) } }
        };
        // SAFETY: plain state calls on the current context.
        unsafe {
            toggle(glow::CULL_FACE, f.cull != Cull::None);
            match f.cull {
                Cull::Front => gl.cull_face(glow::FRONT),
                Cull::Back => gl.cull_face(glow::BACK),
                Cull::None => {}
            }
            toggle(glow::BLEND, f.blend.is_some());
            if let Some(b) = f.blend {
                gl.blend_func_separate(
                    blend_factor(b.color.src),
                    blend_factor(b.color.dst),
                    blend_factor(b.alpha.src),
                    blend_factor(b.alpha.dst),
                );
                gl.blend_equation_separate(blend_op(b.color.op), blend_op(b.alpha.op));
            }
            let m = f.write_mask;
            gl.color_mask(m & 1 != 0, m & 2 != 0, m & 4 != 0, m & 8 != 0);
            toggle(glow::DEPTH_TEST, f.depth.is_some());
            let stencil = f.depth.and_then(|d| d.stencil);
            toggle(glow::STENCIL_TEST, stencil.is_some());
            let bias = f.depth.filter(|d| d.bias != 0 || d.slope_bias != 0.0);
            toggle(glow::POLYGON_OFFSET_FILL, bias.is_some());
            if let Some(d) = f.depth {
                gl.depth_func(compare(d.compare));
                gl.depth_mask(d.write);
            }
            if let Some(s) = stencil {
                gl.stencil_func(compare(s.compare), f.stencil_reference as i32, s.read_mask as u32);
                gl.stencil_op(stencil_op(s.fail), stencil_op(s.depth_fail), stencil_op(s.pass));
                gl.stencil_mask(s.write_mask as u32);
            }
            if let Some(d) = bias {
                if self.i.bias_clamp && d.bias_clamp != 0.0 {
                    glPolygonOffsetClampEXT(d.slope_bias, d.bias as f32, d.bias_clamp);
                } else {
                    gl.polygon_offset(d.slope_bias, d.bias as f32);
                }
            }
        }
        self.ctx.bound.fixed = Some(f);
    }

    /// Binds the uniform blocks of the program: each register's constants, or zeroes.
    fn blocks(&mut self, linked: &LinkedBindings) {
        let gl = &self.i.gl;
        for &(register, size) in &linked.blocks {
            let want = match &self.state.constants[register as usize] {
                Some(Source::Stream(offset)) => (self.ctx.constants, *offset as i32, size),
                Some(Source::Buffer(b, offset)) => (b.raw, *offset as i32, size.min(b.size as i32 - *offset as i32)),
                None => (self.ctx.zeros, 0, size),
            };
            let slot = &mut self.ctx.bound.blocks[register as usize];
            if *slot != Some(want) {
                // SAFETY: the buffer is alive and holds the range (stream uploads end in a zeroed tail).
                unsafe { gl.bind_buffer_range(glow::UNIFORM_BUFFER, register, Some(want.0), want.1, want.2) };
                *slot = Some(want);
            }
        }
    }

    /// Fills the program's texture units: the view of each sampler's texture register (a blank one where there is
    /// none of the sampler's kind, or where the view is also drawn into) and the sampler object for it.
    fn units(&mut self, linked: &LinkedBindings) {
        let i = self.i;
        let gl = &i.gl;
        let colors = self.state.colors;
        let depth = self.state.depth;
        for (unit, u) in linked.units.iter().enumerate() {
            let target = dim_target(u.dim);
            let view = self.state.textures.get(u.texture as usize).and_then(|v| v.as_deref());
            let view = view.filter(|v| {
                let t = &v.texture;
                let drawn = colors.iter().map(|c| &**c).chain(depth).any(|a| a.texture.id == t.id);
                let kind_fits = match u.kind {
                    SamplerKind::Shadow => t.stored.is_depth(),
                    SamplerKind::Uint => t.stored == Format::R32Uint,
                    SamplerKind::Sint => false,
                    SamplerKind::Float => t.stored != Format::R32Uint,
                };
                if t.target != target || !kind_fits {
                    i.warn_once(format!(
                        "t{} holds a {:?} texture of {:?} where the shader samples {:?} {:?}: it reads a blank one",
                        u.texture, t.target, t.stored, u.dim, u.kind
                    ));
                    false
                } else if drawn {
                    i.warn_once(format!("t{} is sampled while drawn into: it reads a blank one", u.texture));
                    false
                } else {
                    true
                }
            });
            let (raw, sampler) = match &view {
                Some(v) => {
                    let t = &v.texture;
                    let id = match u.sampler.and_then(|s| self.state.samplers.get(s as usize)) {
                        Some(&id) if u.kind == SamplerKind::Shadow => id,
                        Some(&id) if unfilterable(t.stored, i.float_linear) => i.nearest(self.ctx, id, false),
                        Some(&id) if self.ctx.samplers[id as usize].0.compare.is_some() => {
                            i.nearest(self.ctx, id, false)
                        }
                        Some(&id) => id,
                        None => i.sampler(self.ctx, &SamplerDesc::new(Filter::Nearest, Address::Clamp)),
                    };
                    (t.raw, id)
                }
                None => {
                    let blank = i.blank(self.ctx, target, u.kind);
                    let mut desc = SamplerDesc::new(Filter::Nearest, Address::Clamp);
                    if u.kind == SamplerKind::Shadow {
                        desc.compare = Some(Compare::LessEqual);
                    }
                    (blank, i.sampler(self.ctx, &desc))
                }
            };
            let sampler = self.ctx.samplers[sampler as usize].1;
            let unit = unit as u32;
            let bound = self.ctx.bound.units[unit as usize];
            // SAFETY: plain state calls on the current context with live objects.
            unsafe {
                if bound.0 != target || bound.1 != Some(raw) {
                    i.unit(self.ctx, unit);
                    if bound.0 != target && bound.0 != 0 && bound.1.is_some() {
                        gl.bind_texture(bound.0, None);
                    }
                    gl.bind_texture(target, Some(raw));
                    self.ctx.bound.units[unit as usize].0 = target;
                    self.ctx.bound.units[unit as usize].1 = Some(raw);
                }
                if let Some(v) = &view {
                    let t = &v.texture;
                    let whole = v.mips.start == 0 && v.mips.end == t.desc.mips;
                    if !whole || t.has_custom_levels.load(Ordering::Acquire) {
                        let want = if whole { None } else { Some(v.mips.clone()) };
                        let mut levels = t.levels.lock().unwrap_or_else(|e| e.into_inner());
                        if *levels != want {
                            i.unit(self.ctx, unit);
                            gl.tex_parameter_i32(target, glow::TEXTURE_BASE_LEVEL, v.mips.start as i32);
                            gl.tex_parameter_i32(target, glow::TEXTURE_MAX_LEVEL, v.mips.end as i32 - 1);
                            *levels = want;
                            t.has_custom_levels.store(!whole, Ordering::Release);
                        }
                    }
                }
                if bound.2 != Some(sampler) {
                    gl.bind_sampler(unit, Some(sampler));
                    self.ctx.bound.units[unit as usize].2 = Some(sampler);
                }
            }
        }
    }

    /// Points the pipeline's vertex attributes at the buffers set (shifted by the base vertex or first instance,
    /// which WebGL 2 draws do not take), and turns the others off.
    fn attributes(&mut self, p: &PipelineInner, base_vertex: i32, first_instance: u32) -> Result<(), String> {
        let gl = &self.i.gl;
        let mut enabled = 0u32;
        for (slot, layout) in p.vertex.iter().enumerate() {
            let Some(source) = self.state.vertex.get(slot).and_then(|s| s.as_ref()) else {
                return Err(format!("WebGL 2: a draw without vertex buffer {slot}"));
            };
            let (buffer, offset) = match source {
                Source::Stream(offset) => (self.ctx.vertices, *offset as i64),
                Source::Buffer(b, offset) => (b.raw, *offset as i64),
            };
            let shift = if layout.instance { first_instance as i64 } else { base_vertex as i64 };
            for a in &layout.attributes {
                let want = Attribute {
                    buffer,
                    offset: offset + a.offset as i64 + shift * layout.stride as i64,
                    stride: layout.stride as i32,
                    format: a.format,
                    divisor: layout.instance as u32,
                };
                if want.offset < 0 {
                    return Err(format!("WebGL 2: vertex attribute {} before its buffer", a.location));
                }
                let location = a.location as usize;
                enabled |= 1 << location;
                let bound = &mut self.ctx.bound;
                // SAFETY: plain state calls on the current context with a live buffer.
                unsafe {
                    if bound.attributes[location] != Some(want) {
                        if bound.array_buffer != Some(buffer) {
                            gl.bind_buffer(glow::ARRAY_BUFFER, Some(buffer));
                            bound.array_buffer = Some(buffer);
                        }
                        let (size, ty, integer) = vertex_format(a.format);
                        let (stride, at) = (want.stride, want.offset as i32);
                        if integer {
                            gl.vertex_attrib_pointer_i32(a.location, size, ty, stride, at);
                        } else {
                            gl.vertex_attrib_pointer_f32(a.location, size, ty, false, stride, at);
                        }
                        if bound.attributes[location].is_none_or(|b| b.divisor != want.divisor) {
                            gl.vertex_attrib_divisor(a.location, want.divisor);
                        }
                        bound.attributes[location] = Some(want);
                    }
                }
            }
        }
        let bound = &mut self.ctx.bound;
        let changed = bound.enabled ^ enabled;
        for location in 0..ATTRIBUTES as u32 {
            if changed & (1 << location) != 0 {
                // SAFETY: plain state calls.
                unsafe {
                    if enabled & (1 << location) != 0 {
                        gl.enable_vertex_attrib_array(location);
                    } else {
                        gl.disable_vertex_attrib_array(location);
                    }
                }
            }
        }
        bound.enabled = enabled;
        Ok(())
    }
}
