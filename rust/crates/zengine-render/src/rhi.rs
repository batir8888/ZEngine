//! What the engine's own GPU backends take (backlog G-1): formats, textures, views and samplers, described on the
//! engine's terms (the register model of `dxc.rs`) rather than on any one API's. Backends map them to their own.

use std::ops::{BitOr, Range};

/// Pixel formats the renderer uses.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Format {
    R8Unorm,
    Rgba8Unorm,
    Rgba8UnormSrgb,
    Bgra8Unorm,
    Bgra8UnormSrgb,
    Rgba16Float,
    R32Float,
    Rg32Float,
    R32Uint,
    Bc1,
    Bc1Srgb,
    Bc3,
    Bc3Srgb,
    Depth32Float,
    Depth24Stencil8,
}

impl Format {
    /// Bytes of one block, and the block's width and height in pixels (1 for uncompressed formats).
    pub fn block(self) -> (u32, u32) {
        match self {
            Format::R8Unorm => (1, 1),
            Format::Rgba8Unorm
            | Format::Rgba8UnormSrgb
            | Format::Bgra8Unorm
            | Format::Bgra8UnormSrgb
            | Format::R32Float
            | Format::R32Uint
            | Format::Depth32Float
            | Format::Depth24Stencil8 => (4, 1),
            Format::Rgba16Float | Format::Rg32Float => (8, 1),
            Format::Bc1 | Format::Bc1Srgb => (8, 4),
            Format::Bc3 | Format::Bc3Srgb => (16, 4),
        }
    }

    /// Tightly packed bytes of one row of blocks, and the rows of blocks, of a `width` x `height` image.
    pub fn rows(self, width: u32, height: u32) -> (u32, u32) {
        let (bytes, b) = self.block();
        (width.div_ceil(b) * bytes, height.div_ceil(b))
    }

    pub fn is_depth(self) -> bool {
        matches!(self, Format::Depth32Float | Format::Depth24Stencil8)
    }

    pub fn has_stencil(self) -> bool {
        self == Format::Depth24Stencil8
    }

    pub fn is_srgb(self) -> bool {
        matches!(self, Format::Rgba8UnormSrgb | Format::Bgra8UnormSrgb | Format::Bc1Srgb | Format::Bc3Srgb)
    }

    /// The same memory read without sRGB decoding.
    pub fn linear(self) -> Format {
        match self {
            Format::Rgba8UnormSrgb => Format::Rgba8Unorm,
            Format::Bgra8UnormSrgb => Format::Bgra8Unorm,
            Format::Bc1Srgb => Format::Bc1,
            Format::Bc3Srgb => Format::Bc3,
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
}

impl SamplerDesc {
    pub fn new(filter: Filter, address: Address) -> SamplerDesc {
        SamplerDesc { min: filter, mag: filter, mip: filter, address: [address; 3], compare: None, anisotropy: 1 }
    }
}
