//! Render targets: an RGBA8 colour texture rendered through its sRGB view (linear lighting, hardware gamma
//! encode) and read through its UNORM view (already encoded, ready for UI display; on OpenGL decoded, see
//! [`RenderTarget::unorm_format`]), plus a depth-stencil buffer whose depth post-processing can sample.

use zengine_math::Mat4;

use crate::resources::{BackendTexture, View};
use crate::rhi;

pub const COLOR_FORMAT: rhi::Format = rhi::Format::Rgba8Unorm;
pub const COLOR_SRGB: rhi::Format = rhi::Format::Rgba8UnormSrgb;
/// Depth and stencil (Stencil blocks of shader passes) of the views (Reversed-Z 32-bit float depth).
pub use rhi::DEPTH_FORMAT;

/// What the denoiser of screen-space global illumination accumulated for one camera in a target: two pairs of
/// textures, one read and one written per frame.
pub struct GiHistory {
    pub textures: [[View; 2]; 2],
    pub width: u32,
    pub height: u32,
    /// The pair written last.
    pub current: usize,
    /// The camera it belongs to (`ViewParams::history`).
    pub camera: u64,
    /// Frames traced into this history (varies the rays); 0 = nothing to read yet.
    pub frames: u32,
}

/// How bright one camera's view has been (automatic exposure): two textures of one pixel, one read and one written per
/// frame.
pub struct ExposureHistory {
    pub textures: [View; 2],
    /// The texture written last.
    pub current: usize,
    /// The camera it belongs to (`ViewParams::history`).
    pub camera: u64,
    pub last: Option<std::time::Instant>,
}

pub struct RenderTarget {
    pub width: u32,
    pub height: u32,
    pub color: BackendTexture,
    /// sRGB view: rendering target (linear lighting, hardware gamma encode).
    pub srgb_view: View,
    /// UNORM view: the encoded image (UI display, gamma-space UI drawing).
    pub unorm_view: View,
    /// The format of `unorm_view` (sRGB on OpenGL, which cannot view a texture in another format: reads there are
    /// decoded and writes encoded, so passes from one such view to another keep the colours).
    pub unorm_format: rhi::Format,
    pub depth: BackendTexture,
    /// The depth aspect, for sampling.
    pub depth_view: View,
    /// Depth and stencil: the attachment.
    pub depth_target: View,
    /// Last frame's camera (motion blur).
    pub prev_view_proj: Mat4,
    pub has_prev: bool,
    pub temporal: Option<Box<dyn std::any::Any + Send + Sync>>,
    pub fast_taa: Option<Box<dyn std::any::Any + Send + Sync>>,
    pub gi_history: Option<GiHistory>,
    pub restir: Option<Box<dyn std::any::Any + Send + Sync>>,
    pub rt_reflections: Option<Box<dyn std::any::Any + Send + Sync>>,
    pub volumetric: Option<Box<dyn std::any::Any + Send + Sync>>,
    pub exposure: Option<ExposureHistory>,
    /// The same on the engine's own backends: the views' state of the backend that draws into the target.
    pub occlusion_own: Option<Box<dyn std::any::Any + Send + Sync>>,
}

impl RenderTarget {
    /// A target of one of the engine's own backends, from its textures and views.
    pub fn from_own(
        (width, height): (u32, u32),
        color: BackendTexture,
        srgb_view: View,
        unorm_view: View,
        depth: BackendTexture,
        depth_view: View,
    ) -> RenderTarget {
        RenderTarget {
            width,
            height,
            color,
            srgb_view,
            // WebGL 2 cannot view the texture in another format: it is sRGB there, and the view reads it decoded.
            unorm_format: if unorm_view.decoded { COLOR_SRGB } else { COLOR_FORMAT },
            unorm_view,
            depth,
            depth_target: depth_view.clone(),
            depth_view,
            prev_view_proj: Mat4::IDENTITY,
            has_prev: false,
            temporal: None,
            fast_taa: None,
            gi_history: None,
            restir: None,
            rt_reflections: None,
            volumetric: None,
            exposure: None,
            occlusion_own: None,
        }
    }
}
