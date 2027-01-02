//! What the engine's own GPU backends take (backlog G-1): formats, textures, views and samplers, described on the
//! engine's terms (the register model of `dxc.rs`) rather than on any one API's. Backends map them to their own.

use std::ops::{BitOr, Range};

/// Pixel formats the renderer uses.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Format {
    R8Unorm,
    Rg8Unorm,
    Rgba8Unorm,
    Rgba8UnormSrgb,
    Bgra8Unorm,
    Bgra8UnormSrgb,
    R16Float,
    Rg16Float,
    Rgba16Float,
    /// Three 11/11/10-bit unsigned floats (no sign, no alpha): 4 B/px HDR targets and storage images.
    R11G11B10Float,
    /// Three 9-bit mantissas sharing a 5-bit exponent (no sign, no alpha): lightmaps, half of Rgba16Float.
    Rgb9e5,
    R32Float,
    Rg32Float,
    Rgba32Float,
    R32Uint,
    Bc1,
    Bc1Srgb,
    Bc3,
    Bc3Srgb,
    Bc4,
    Bc5,
    Bc6h,
    Bc7,
    Bc7Srgb,
    /// ETC2 / EAC and ASTC: web builds' textures on phones and tablets (transcoded from Basis at load).
    Etc2Rgb,
    Etc2RgbSrgb,
    Etc2Rgba,
    Etc2RgbaSrgb,
    EacR,
    EacRg,
    Astc4x4,
    Astc4x4Srgb,
    Depth32Float,
    Depth24Stencil8,
    Depth32FloatStencil8,
}

impl Format {
    /// Bytes of one block, and the block's width and height in pixels (1 for uncompressed formats).
    pub fn block(self) -> (u32, u32) {
        match self {
            Format::R8Unorm => (1, 1),
            Format::Rg8Unorm | Format::R16Float => (2, 1),
            Format::Rgba8Unorm
            | Format::Rgba8UnormSrgb
            | Format::Bgra8Unorm
            | Format::Bgra8UnormSrgb
            | Format::Rg16Float
            | Format::R11G11B10Float
            | Format::Rgb9e5
            | Format::R32Float
            | Format::R32Uint
            | Format::Depth32Float
            | Format::Depth24Stencil8 => (4, 1),
            Format::Rgba16Float | Format::Rg32Float | Format::Depth32FloatStencil8 => (8, 1),
            Format::Rgba32Float => (16, 1),
            Format::Bc1 | Format::Bc1Srgb | Format::Bc4 | Format::Etc2Rgb | Format::Etc2RgbSrgb | Format::EacR => {
                (8, 4)
            }
            Format::Bc3
            | Format::Bc3Srgb
            | Format::Bc5
            | Format::Bc6h
            | Format::Bc7
            | Format::Bc7Srgb
            | Format::Etc2Rgba
            | Format::Etc2RgbaSrgb
            | Format::EacRg
            | Format::Astc4x4
            | Format::Astc4x4Srgb => (16, 4),
        }
    }

    /// Tightly packed bytes of one row of blocks, and the rows of blocks, of a `width` x `height` image.
    pub fn rows(self, width: u32, height: u32) -> (u32, u32) {
        let (bytes, b) = self.block();
        (width.div_ceil(b) * bytes, height.div_ceil(b))
    }

    /// Estimated total byte size of a texture across all mips and layers/slices.
    pub fn texture_bytes(self, width: u32, height: u32, layers: u32, mips: u32, is_3d: bool) -> u64 {
        let mut total = 0u64;
        for mip in 0..mips.max(1) {
            let w = (width >> mip).max(1);
            let h = (height >> mip).max(1);
            let d = if is_3d { (layers >> mip).max(1) } else { layers.max(1) };
            let (row, rows) = self.rows(w, h);
            total = total.saturating_add(row as u64 * rows as u64 * d as u64);
        }
        total
    }

    pub fn is_depth(self) -> bool {
        matches!(self, Format::Depth32Float | Format::Depth24Stencil8 | Format::Depth32FloatStencil8)
    }

    pub fn has_stencil(self) -> bool {
        matches!(self, Format::Depth24Stencil8 | Format::Depth32FloatStencil8)
    }

    pub fn is_srgb(self) -> bool {
        matches!(
            self,
            Format::Rgba8UnormSrgb
                | Format::Bgra8UnormSrgb
                | Format::Bc1Srgb
                | Format::Bc3Srgb
                | Format::Bc7Srgb
                | Format::Etc2RgbSrgb
                | Format::Etc2RgbaSrgb
                | Format::Astc4x4Srgb
        )
    }

    /// The same memory read without sRGB decoding.
    pub fn linear(self) -> Format {
        match self {
            Format::Rgba8UnormSrgb => Format::Rgba8Unorm,
            Format::Bgra8UnormSrgb => Format::Bgra8Unorm,
            Format::Bc1Srgb => Format::Bc1,
            Format::Bc3Srgb => Format::Bc3,
            Format::Bc7Srgb => Format::Bc7,
            Format::Etc2RgbSrgb => Format::Etc2Rgb,
            Format::Etc2RgbaSrgb => Format::Etc2Rgba,
            Format::Astc4x4Srgb => Format::Astc4x4,
            f => f,
        }
    }

    /// The same memory read with sRGB decoding (the format itself when it has no sRGB twin).
    pub fn srgb(self) -> Format {
        match self {
            Format::Rgba8Unorm => Format::Rgba8UnormSrgb,
            Format::Bgra8Unorm => Format::Bgra8UnormSrgb,
            Format::Bc1 => Format::Bc1Srgb,
            Format::Bc3 => Format::Bc3Srgb,
            Format::Bc7 => Format::Bc7Srgb,
            Format::Etc2Rgb => Format::Etc2RgbSrgb,
            Format::Etc2Rgba => Format::Etc2RgbaSrgb,
            Format::Astc4x4 => Format::Astc4x4Srgb,
            f => f,
        }
    }
}

/// How a texture may be used (combine with `|`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub struct Usage(u32);

impl Usage {
    /// Read by shaders (`t` registers).
    pub const SAMPLED: Usage = Usage(1);
    /// Drawn into as a colour target.
    pub const RENDER_TARGET: Usage = Usage(2);
    /// A depth (and stencil) target.
    pub const DEPTH: Usage = Usage(4);
    /// Written by shaders (`u` registers).
    pub const STORAGE: Usage = Usage(8);
    /// Four samples on a single-mip 2D color or depth attachment.
    pub const MSAA4: Usage = Usage(16);

    pub fn contains(self, other: Usage) -> bool {
        self.0 & other.0 == other.0
    }
}

impl BitOr for Usage {
    type Output = Usage;
    fn bitor(self, rhs: Usage) -> Usage {
        Usage(self.0 | rhs.0)
    }
}

/// The shape of a texture.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Dimension {
    D1,
    /// 2D, with `layers` array layers (6 per cube for cube maps).
    D2,
    D3,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct TextureDesc {
    pub width: u32,
    pub height: u32,
    /// Array layers (D1, D2) or depth (D3).
    pub layers: u32,
    pub mips: u32,
    pub format: Format,
    pub dimension: Dimension,
    pub usage: Usage,
    /// Also viewed through the format's sRGB or linear twin ([`Format::srgb`], [`Format::linear`]).
    pub other_format: bool,
}

impl TextureDesc {
    /// A 2D texture of one layer and one mip.
    pub fn d2(width: u32, height: u32, format: Format, usage: Usage) -> TextureDesc {
        TextureDesc { width, height, layers: 1, mips: 1, format, dimension: Dimension::D2, usage, other_format: false }
    }

    /// A 3D volume texture of `width x height x depth` and one mip.
    pub fn d3(width: u32, height: u32, depth: u32, format: Format, usage: Usage) -> TextureDesc {
        TextureDesc {
            width,
            height,
            layers: depth,
            mips: 1,
            format,
            dimension: Dimension::D3,
            usage,
            other_format: false,
        }
    }

    /// The default view: every mip and layer as the texture's dimension (an array when it has layers).
    pub fn view_dimension(&self) -> ViewDimension {
        match (self.dimension, self.layers) {
            (Dimension::D1, _) => ViewDimension::D1,
            (Dimension::D2, 1) => ViewDimension::D2,
            (Dimension::D2, _) => ViewDimension::D2Array,
            (Dimension::D3, _) => ViewDimension::D3,
        }
    }

    /// Width and height of mip `level`.
    pub fn mip_size(&self, level: u32) -> (u32, u32) {
        ((self.width >> level).max(1), (self.height >> level).max(1))
    }
}

/// What sampling a texture binding returns.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SampleType {
    Float,
    Depth,
    Sint,
    Uint,
}

/// How shaders see a view, as the HLSL type declares it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ViewDimension {
    D1,
    D2,
    D2Array,
    Cube,
    CubeArray,
    D3,
}

/// Part of a texture seen by shaders or drawn into.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ViewDesc {
    pub dimension: ViewDimension,
    /// None: the texture's.
    pub format: Option<Format>,
    pub mips: Range<u32>,
    pub layers: Range<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Filter {
    Nearest,
    Linear,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Address {
    Repeat,
    Mirror,
    Clamp,
    /// Transparent black outside.
    Border,
    /// Opaque white outside: a shadow map compares as lit.
    BorderWhite,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Compare {
    Never,
    Less,
    Equal,
    LessEqual,
    Greater,
    NotEqual,
    GreaterEqual,
    Always,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SamplerDesc {
    pub min: Filter,
    pub mag: Filter,
    pub mip: Filter,
    /// U, V, W.
    pub address: [Address; 3],
    /// A comparison sampler (`SamplerComparisonState`).
    pub compare: Option<Compare>,
    /// 1: off.
    pub anisotropy: u8,
    /// Mipmap LOD bias in thousandths of a mip level (integer so `SamplerDesc` stays `Eq + Hash`).
    pub mip_lod_bias_milli: i16,
}

impl SamplerDesc {
    pub fn new(filter: Filter, address: Address) -> SamplerDesc {
        SamplerDesc {
            min: filter,
            mag: filter,
            mip: filter,
            address: [address; 3],
            compare: None,
            anisotropy: 1,
            mip_lod_bias_milli: 0,
        }
    }
}

/// One indexed draw of a multi-draw (`CommandList::draw_indexed_multi` of the backends), laid out as the indirect
/// arguments of D3D12 and Vulkan: index count, instance count, first index, base vertex, first instance.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct DrawIndexed {
    pub indices: u32,
    pub instances: u32,
    pub first_index: u32,
    pub base_vertex: i32,
    pub first_instance: u32,
}

/// Bytes from one record of a [`DrawIndexed`] multi-draw read from a buffer
/// (`CommandList::draw_indexed_indirect_multi`) to the next: records side by side, or every second one (the occlusion
/// culling keeps two per draw, for its two steps).
pub const DRAW_INDEXED_STRIDES: [u32; 2] = [20, 40];

/// How a buffer may be used (combine with `|`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub struct BufferUsage(u32);

impl BufferUsage {
    pub const VERTEX: BufferUsage = BufferUsage(1);
    pub const INDEX: BufferUsage = BufferUsage(2);
    /// Read by shaders (`t` registers).
    pub const READ: BufferUsage = BufferUsage(4);
    /// Written by shaders (`u` registers).
    pub const STORAGE: BufferUsage = BufferUsage(8);
    /// Arguments of indirect draws and dispatches.
    pub const INDIRECT: BufferUsage = BufferUsage(16);
    /// Read back by the CPU (only a copy destination on the GPU).
    pub const MAP_READ: BufferUsage = BufferUsage(32);

    pub fn contains(self, other: BufferUsage) -> bool {
        self.0 & other.0 == other.0
    }

    /// `self | other`, in constants.
    pub const fn union(self, other: BufferUsage) -> BufferUsage {
        BufferUsage(self.0 | other.0)
    }
}

impl BitOr for BufferUsage {
    type Output = BufferUsage;
    fn bitor(self, rhs: BufferUsage) -> BufferUsage {
        BufferUsage(self.0 | rhs.0)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum VertexFormat {
    Float32,
    Float32x2,
    Float32x3,
    Float32x4,
    Uint32,
    Uint8x4,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct VertexAttribute {
    /// The shader input's location (SPIR-V) or the position of its semantic in the program's inputs (D3D).
    pub location: u32,
    pub format: VertexFormat,
    pub offset: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct VertexBufferLayout {
    pub stride: u32,
    /// Advances per instance rather than per vertex.
    pub instance: bool,
    pub attributes: Vec<VertexAttribute>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BlendFactor {
    Zero,
    One,
    SrcAlpha,
    OneMinusSrcAlpha,
    DstAlpha,
    OneMinusDstAlpha,
    SrcColor,
    OneMinusSrcColor,
    DstColor,
    OneMinusDstColor,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BlendOp {
    Add,
    Subtract,
    ReverseSubtract,
    Min,
    Max,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct BlendComponent {
    pub src: BlendFactor,
    pub dst: BlendFactor,
    pub op: BlendOp,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct BlendState {
    pub color: BlendComponent,
    pub alpha: BlendComponent,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ColorTarget {
    pub format: Format,
    pub blend: Option<BlendState>,
    /// Channels written: R 1, G 2, B 4, A 8.
    pub write_mask: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum StencilOp {
    Keep,
    Zero,
    Replace,
    IncrementClamp,
    DecrementClamp,
    Invert,
    IncrementWrap,
    DecrementWrap,
}

/// The stencil test and writes, front and back faces alike; the reference value is set per draw.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct StencilState {
    pub compare: Compare,
    pub fail: StencilOp,
    pub depth_fail: StencilOp,
    pub pass: StencilOp,
    pub read_mask: u8,
    pub write_mask: u8,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DepthState {
    pub format: Format,
    pub write: bool,
    pub compare: Compare,
    pub stencil: Option<StencilState>,
    /// Constant depth bias, in units of the format's smallest step.
    pub bias: i32,
    pub slope_bias: f32,
    pub bias_clamp: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Topology {
    TriangleList,
    TriangleStrip,
    LineList,
    LineStrip,
    PointList,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Cull {
    None,
    /// Clockwise faces are the front (D3D's order).
    Front,
    Back,
}

/// A graphics pipeline: shader code in the backend's own form (DXIL for D3D12) and fixed-function state.
#[derive(Clone, Debug)]
pub struct PipelineDesc<'a> {
    pub vs: &'a [u8],
    /// None: depth only.
    pub ps: Option<&'a [u8]>,
    pub vertex: &'a [VertexBufferLayout],
    /// The vertex shader's input semantics by location (`program::input_semantics`); a location left out is read
    /// as `TEXCOORD<location>`.
    pub semantics: &'a [(String, u32)],
    pub targets: &'a [ColorTarget],
    pub depth: Option<DepthState>,
    pub topology: Topology,
    pub cull: Cull,
    pub wireframe: bool,
    /// Enable hardware alpha-to-coverage for MSAA cutout foliage (ignored when sample count is 1).
    pub alpha_to_coverage: bool,
    /// Four raster samples per pixel on the main forward attachments.
    pub msaa4: bool,
}

/// A part of a buffer bound to a register: `stride` 0 is a `ByteAddressBuffer` (raw), any other a
/// `StructuredBuffer` of elements of that size (the offset a multiple of it).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct BufferRange {
    pub offset: u64,
    pub size: u64,
    pub stride: u32,
}

/// A render program's compiled stages for a backend's `PipelineCache`, the vertex stage's input semantics
/// (`program::input_semantics`) and the colour targets the pixel stage writes.
pub struct Program {
    /// The program's id: the key's `program`.
    pub id: u64,
    pub vs: Vec<u8>,
    pub ps: Option<Vec<u8>>,
    pub semantics: Vec<(String, u32)>,
    pub outputs: u32,
}

/// What a register of a table holds, generic over the backend's view, buffer and acceleration structure types.
pub enum Bind<'a, V, B, A> {
    None,
    Texture(&'a V),
    Buffer(&'a B, BufferRange),
    /// A top level acceleration structure (texture registers only).
    Accel(&'a A),
}

impl<V, B, A> Clone for Bind<'_, V, B, A> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<V, B, A> Copy for Bind<'_, V, B, A> {}

/// Bytes per packed skin vertex in the renderer's vertex stream.
pub const SKIN_STRIDE: u32 = 28;
/// Reversed-Z format shared by view depth attachments and graphics pipelines.
pub const DEPTH_FORMAT: Format = Format::Depth32FloatStencil8;
