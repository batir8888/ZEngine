//! Render targets: an RGBA8 colour texture rendered through its sRGB view (linear lighting, hardware gamma
//! encode) and read through its UNORM view (already encoded, ready for UI display; on OpenGL decoded, see
//! [`RenderTarget::unorm_format`]), plus a depth-stencil buffer whose depth post-processing can sample.

use zengine_math::Mat4;

use crate::resources::{BackendTexture, View};
#[cfg(windows)]
use crate::rhi;

/// A texture format in the terms of the platform's backend.
#[cfg(windows)]
pub type BackendFormat = rhi::Format;
#[cfg(not(windows))]
pub type BackendFormat = wgpu::TextureFormat;

#[cfg(windows)]
pub const COLOR_FORMAT: rhi::Format = rhi::Format::Rgba8Unorm;
#[cfg(not(windows))]
pub const COLOR_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
#[cfg(windows)]
pub const COLOR_SRGB: rhi::Format = rhi::Format::Rgba8UnormSrgb;
#[cfg(not(windows))]
pub const COLOR_SRGB: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;
/// Depth and stencil (Stencil blocks of shader passes) of the views.
#[cfg(windows)]
pub const DEPTH_FORMAT: rhi::Format = rhi::Format::Depth24Stencil8;
#[cfg(not(windows))]
pub const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth24PlusStencil8;

/// What the denoiser of screen-space global illumination accumulated for one camera in a target: two pairs of
/// textures, one read and one written per frame.
pub(crate) struct GiHistory {
    pub(crate) textures: [[View; 2]; 2],
    pub(crate) width: u32,
    pub(crate) height: u32,
    /// The pair written last.
    pub(crate) current: usize,
    /// The camera it belongs to (`ViewParams::history`).
    pub(crate) camera: u64,
    /// Frames traced into this history (varies the rays); 0 = nothing to read yet.
    pub(crate) frames: u32,
}

/// How bright one camera's view has been (automatic exposure): two textures of one pixel, one read and one written per
/// frame.
pub(crate) struct ExposureHistory {
    pub(crate) textures: [View; 2],
    /// The texture written last.
    pub(crate) current: usize,
    /// The camera it belongs to (`ViewParams::history`).
    pub(crate) camera: u64,
    pub(crate) last: Option<std::time::Instant>,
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
    pub unorm_format: BackendFormat,
    pub depth: BackendTexture,
    /// The depth aspect, for sampling.
    pub depth_view: View,
    /// Depth and stencil: the attachment.
    pub depth_target: View,
    /// Last frame's camera (motion blur).
    pub prev_view_proj: Mat4,
    pub has_prev: bool,
    pub(crate) gi_history: Option<GiHistory>,
    pub(crate) exposure: Option<ExposureHistory>,
    /// Occlusion culling of the cameras drawing into this target.
    #[cfg(not(windows))]
    pub(crate) occlusion: Vec<crate::renderer::occlusion::ViewCulling>,
    /// The same on the engine's own D3D12 backend.
    #[cfg(windows)]
    pub(crate) occlusion_d3d12: Vec<crate::renderer::D3d12ViewCulling>,
}

impl RenderTarget {
    #[cfg(not(windows))]
    pub fn new(device: &wgpu::Device, width: u32, height: u32) -> RenderTarget {
        let (w, h) = (width.max(1), height.max(1));
        let color_desc = |format, view_formats| wgpu::TextureDescriptor {
            label: Some("render target"),
            size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC
                | wgpu::TextureUsages::COPY_DST,
            view_formats,
        };
        // OpenGL has no reinterpreting views: there the texture is sRGB and both views read it decoded.
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let mut color = device.create_texture(&color_desc(COLOR_FORMAT, &[COLOR_SRGB]));
        let mut srgb_only = false;
        if pollster::block_on(scope.pop()).is_some() {
            color = device.create_texture(&color_desc(COLOR_SRGB, &[]));
            srgb_only = true;
        }
        let depth = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("depth"),
            size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: DEPTH_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        RenderTarget {
            width: w,
            height: h,
            srgb_view: View::new(
                color.create_view(&wgpu::TextureViewDescriptor { format: Some(COLOR_SRGB), ..Default::default() }),
            ),
            unorm_view: View {
                decoded: srgb_only,
                ..View::new(color.create_view(&wgpu::TextureViewDescriptor {
                    format: Some(if srgb_only { COLOR_SRGB } else { COLOR_FORMAT }),
                    ..Default::default()
                }))
            },
            unorm_format: if srgb_only { COLOR_SRGB } else { COLOR_FORMAT },
            color: BackendTexture::Wgpu(color),
            depth_view: View::new(depth.create_view(&wgpu::TextureViewDescriptor {
                aspect: wgpu::TextureAspect::DepthOnly,
                ..Default::default()
            })),
            depth_target: View::new(depth.create_view(&Default::default())),
            depth: BackendTexture::Wgpu(depth),
            prev_view_proj: Mat4::IDENTITY,
            has_prev: false,
            gi_history: None,
            exposure: None,
            #[cfg(not(windows))]
            occlusion: Vec::new(),
            #[cfg(windows)]
            occlusion_d3d12: Vec::new(),
        }
    }

    /// A target of the engine's own D3D12 backend: the same formats and views as on wgpu (the colour texture viewed
    /// as sRGB to draw into and as UNORM to read; the depth one sampled and drawn into).
    #[cfg(windows)]
    pub fn new_d3d12(device: &crate::d3d12::Device, width: u32, height: u32) -> Result<RenderTarget, String> {
        use crate::rhi::{Format, TextureDesc, Usage, ViewDesc, ViewDimension};
        use std::sync::Arc;
        let (w, h) = (width.max(1), height.max(1));
        let mut desc = TextureDesc::d2(w, h, Format::Rgba8Unorm, Usage::RENDER_TARGET | Usage::SAMPLED);
        desc.other_format = true;
        let color = Arc::new(device.create_texture(&desc)?);
        let view = |format| ViewDesc { dimension: ViewDimension::D2, format: Some(format), mips: 0..1, layers: 0..1 };
        let srgb_view = View::d3d12(Arc::new(device.create_view(&color, &view(Format::Rgba8UnormSrgb))?));
        let unorm_view = View::d3d12(Arc::new(device.create_view(&color, &view(Format::Rgba8Unorm))?));
        let depth = TextureDesc::d2(w, h, Format::Depth24Stencil8, Usage::DEPTH | Usage::SAMPLED);
        let depth = Arc::new(device.create_texture(&depth)?);
        let depth_view = View::d3d12(Arc::new(device.create_view(&depth, &view(Format::Depth24Stencil8))?));
        Ok(RenderTarget {
            width: w,
            height: h,
            color: BackendTexture::D3d12(color),
            srgb_view,
            unorm_view,
            unorm_format: COLOR_FORMAT,
            depth: BackendTexture::D3d12(depth),
            depth_target: depth_view.clone(),
            depth_view,
            prev_view_proj: Mat4::IDENTITY,
            has_prev: false,
            gi_history: None,
            exposure: None,
            #[cfg(not(windows))]
            occlusion: Vec::new(),
            #[cfg(windows)]
            occlusion_d3d12: Vec::new(),
        })
    }

    #[cfg(not(windows))]
    pub fn resize(&mut self, device: &wgpu::Device, width: u32, height: u32) {
        if (width.max(1), height.max(1)) != (self.width, self.height) {
            *self = RenderTarget::new(device, width, height);
        }
    }

    /// The colour contents as RGBA8 rows (top row first). Waits for the GPU.
    #[cfg(not(windows))]
    pub fn readback(&self, device: &wgpu::Device, queue: &wgpu::Queue) -> Option<Vec<u8>> {
        readback_texture(device, queue, &self.color, self.width, self.height)
    }
}

/// Copies a 4-byte-per-pixel texture to the CPU.
#[cfg(not(windows))]
pub fn readback_texture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    tex: &wgpu::Texture,
    width: u32,
    height: u32,
) -> Option<Vec<u8>> {
    let row = width * 4;
    let padded = row.next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("readback"),
        size: (padded * height) as u64,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut enc = device.create_command_encoder(&Default::default());
    enc.copy_texture_to_buffer(
        tex.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(padded),
                rows_per_image: Some(height),
            },
        },
        wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
    );
    queue.submit([enc.finish()]);
    let slice = buffer.slice(..);
    let (tx, rx) = std::sync::mpsc::channel();
    slice.map_async(wgpu::MapMode::Read, move |r| {
        let _ = tx.send(r);
    });
    let _ = device.poll(wgpu::PollType::wait_indefinitely());
    rx.recv().ok()?.ok()?;
    let data = slice.get_mapped_range().ok()?;
    let mut out = Vec::with_capacity((row * height) as usize);
    for y in 0..height {
        let start = (y * padded) as usize;
        out.extend_from_slice(&data[start..start + row as usize]);
    }
    drop(data);
    buffer.unmap();
    Some(out)
}
