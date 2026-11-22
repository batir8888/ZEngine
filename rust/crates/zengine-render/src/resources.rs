//! GPU copies of meshes and textures (kept while the asset is alive), samplers, and fallback textures.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Weak};

#[cfg(target_os = "emscripten")]
use wgpu::util::DeviceExt;
use zengine_assets::{Mesh, Texture, TextureFormat};
use zengine_core::FastMap;

use crate::rhi;

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

pub fn next_id() -> u64 {
    NEXT_ID.fetch_add(1, Ordering::Relaxed)
}

#[cfg(target_os = "emscripten")]
pub struct GpuMesh {
    pub id: u64,
    pub vb: wgpu::Buffer,
    pub ib: wgpu::Buffer,
    pub skin_vb: Option<wgpu::Buffer>,
    /// Bone palette entries the skin vertices index (highest joint + 1; 0 for rigid meshes).
    pub skin_joints: u32,
    pub index_count: u32,
    pub vertex_count: u32,
}

/// A texture view with an id for bind group caching.
#[derive(Clone)]
pub struct View {
    pub id: u64,
    pub view: BackendView,
    /// It stands for an encoded image but reads decoded (`RenderTarget::unorm_view` on OpenGL).
    pub decoded: bool,
}

impl View {
    #[cfg(target_os = "emscripten")]
    pub fn new(view: wgpu::TextureView) -> Self {
        View { id: next_id(), view: BackendView::Wgpu(view), decoded: false }
    }

    /// A view of the engine's own D3D12 backend.
    #[cfg(windows)]
    pub fn d3d12(view: Arc<crate::d3d12::View>) -> Self {
        View { id: next_id(), view: BackendView::D3d12(view), decoded: false }
    }

    /// The D3D12 view (None: one of another backend).
    #[cfg(windows)]
    pub fn as_d3d12(&self) -> Option<&Arc<crate::d3d12::View>> {
        self.backend_view()
    }

    /// A view of one of the engine's own backends.
    pub(crate) fn own<V: OwnView>(view: Arc<V>) -> Self {
        View { id: next_id(), view: V::wrap(view), decoded: false }
    }

    /// The view of the engine's own backend `V` (None: one of another backend).
    pub(crate) fn backend_view<V: OwnView>(&self) -> Option<&Arc<V>> {
        V::of(&self.view)
    }
}

/// A view of one of the engine's own backends, as [`BackendView`] holds it: the renderer's state is built once per
/// backend and names its views through this.
pub(crate) trait OwnView: Sized {
    fn wrap(view: Arc<Self>) -> BackendView;
    fn of(view: &BackendView) -> Option<&Arc<Self>>;
}

#[cfg(windows)]
impl OwnView for crate::d3d12::View {
    fn wrap(view: Arc<Self>) -> BackendView {
        BackendView::D3d12(view)
    }
    fn of(view: &BackendView) -> Option<&Arc<Self>> {
        match view {
            BackendView::D3d12(v) => Some(v),
            _ => None,
        }
    }
}

#[cfg(not(target_os = "emscripten"))]
impl OwnView for crate::vulkan::View {
    fn wrap(view: Arc<Self>) -> BackendView {
        BackendView::Vulkan(view)
    }
    fn of(view: &BackendView) -> Option<&Arc<Self>> {
        match view {
            BackendView::Vulkan(v) => Some(v),
            #[allow(unreachable_patterns)]
            _ => None,
        }
    }
}

impl BackendTexture {
    pub(crate) fn own<T: OwnTexture>(texture: Arc<T>) -> Self {
        T::wrap(texture)
    }
}

/// A texture of one of the engine's own backends, as [`BackendTexture`] holds it.
pub(crate) trait OwnTexture: Sized {
    fn wrap(texture: Arc<Self>) -> BackendTexture;
}

#[cfg(windows)]
impl OwnTexture for crate::d3d12::Texture {
    fn wrap(texture: Arc<Self>) -> BackendTexture {
        BackendTexture::D3d12(texture)
    }
}

#[cfg(not(target_os = "emscripten"))]
impl OwnTexture for crate::vulkan::Texture {
    fn wrap(texture: Arc<Self>) -> BackendTexture {
        BackendTexture::Vulkan(texture)
    }
}

#[cfg(target_os = "emscripten")]
impl OwnView for crate::webgpu::View {
    fn wrap(view: Arc<Self>) -> BackendView {
        BackendView::WebGpu(view)
    }
    fn of(view: &BackendView) -> Option<&Arc<Self>> {
        match view {
            BackendView::WebGpu(v) => Some(v),
            _ => None,
        }
    }
}

#[cfg(target_os = "emscripten")]
impl OwnTexture for crate::webgpu::Texture {
    fn wrap(texture: Arc<Self>) -> BackendTexture {
        BackendTexture::WebGpu(texture)
    }
}

/// A texture view of the backend that made it (backlog G-1). The renderer on wgpu reaches its views through `Deref`:
/// it only ever holds views it made, so a D3D12 view there is two renderers mixed up.
#[derive(Clone)]
pub enum BackendView {
    #[cfg(target_os = "emscripten")]
    Wgpu(wgpu::TextureView),
    #[cfg(windows)]
    D3d12(Arc<crate::d3d12::View>),
    /// Of the engine's own Vulkan backend (on Windows for now: backlog G-1, stage 2).
    #[cfg(not(target_os = "emscripten"))]
    Vulkan(Arc<crate::vulkan::View>),
    /// Of the engine's own WebGPU backend (web builds; WebGL 2 runs on wgpu).
    #[cfg(target_os = "emscripten")]
    WebGpu(Arc<crate::webgpu::View>),
}

#[cfg(target_os = "emscripten")]
impl std::ops::Deref for BackendView {
    type Target = wgpu::TextureView;
    fn deref(&self) -> &wgpu::TextureView {
        match self {
            #[cfg(target_os = "emscripten")]
            BackendView::Wgpu(v) => v,
            #[cfg(windows)]
            BackendView::D3d12(_) => panic!("a view of the D3D12 renderer given to the wgpu one"),
            BackendView::WebGpu(_) => panic!("a view of the WebGPU renderer given to the wgpu one"),
        }
    }
}

/// A texture of either backend (render targets); wgpu's through `Deref`, as [`BackendView`].
pub enum BackendTexture {
    #[cfg(target_os = "emscripten")]
    Wgpu(wgpu::Texture),
    #[cfg(windows)]
    D3d12(Arc<crate::d3d12::Texture>),
    #[cfg(not(target_os = "emscripten"))]
    Vulkan(Arc<crate::vulkan::Texture>),
    #[cfg(target_os = "emscripten")]
    WebGpu(Arc<crate::webgpu::Texture>),
}

#[cfg(target_os = "emscripten")]
impl std::ops::Deref for BackendTexture {
    type Target = wgpu::Texture;
    fn deref(&self) -> &wgpu::Texture {
        match self {
            #[cfg(target_os = "emscripten")]
            BackendTexture::Wgpu(t) => t,
            #[cfg(windows)]
            BackendTexture::D3d12(_) => panic!("a texture of the D3D12 renderer given to the wgpu one"),
            BackendTexture::WebGpu(_) => panic!("a texture of the WebGPU renderer given to the wgpu one"),
        }
    }
}

#[cfg(target_os = "emscripten")]
pub struct GpuTexture {
    pub texture: wgpu::Texture,
    /// Colour view (sRGB when the texture is colour data).
    pub view: View,
    /// Data view (normal maps etc.).
    pub view_linear: View,
}

#[derive(Clone)]
#[cfg(target_os = "emscripten")]
pub struct SamplerRef {
    pub id: u64,
    pub sampler: wgpu::Sampler,
}

/// Keyed by the address of the shared asset; the weak pointer tells when it was dropped.
pub struct Cache<A, G> {
    map: FastMap<usize, (Weak<A>, Arc<G>)>,
}

impl<A, G> Default for Cache<A, G> {
    fn default() -> Self {
        Cache { map: FastMap::default() }
    }
}

impl<A, G> Cache<A, G> {
    /// The GPU copy of `asset`, if there is one.
    pub fn get(&self, asset: &Arc<A>) -> Option<Arc<G>> {
        self.map.get(&(Arc::as_ptr(asset) as usize)).filter(|(w, _)| w.strong_count() > 0).map(|(_, g)| g.clone())
    }
    /// Sets (or replaces) the GPU copy of `asset`.
    pub fn insert(&mut self, asset: &Arc<A>, g: Arc<G>) {
        self.map.insert(Arc::as_ptr(asset) as usize, (Arc::downgrade(asset), g));
    }
    /// Drops the GPU copy of the asset at address `key`.
    pub fn remove_key(&mut self, key: usize) {
        self.map.remove(&key);
    }
    pub fn contains_key(&self, key: usize) -> bool {
        self.map.get(&key).is_some_and(|(w, _)| w.strong_count() > 0)
    }
    /// The GPU copies by asset address.
    pub fn iter(&self) -> impl Iterator<Item = (usize, &Arc<G>)> {
        self.map.iter().map(|(k, (_, g))| (*k, g))
    }
    pub fn get_or(&mut self, asset: &Arc<A>, make: impl FnOnce() -> Option<G>) -> Option<Arc<G>> {
        let key = Arc::as_ptr(asset) as usize;
        if let Some((w, g)) = self.map.get(&key)
            && w.strong_count() > 0
        {
            return Some(g.clone());
        }
        let g = Arc::new(make()?);
        self.map.insert(key, (Arc::downgrade(asset), g.clone()));
        Some(g)
    }
    /// Drops GPU copies of assets that no longer exist.
    pub fn prune(&mut self) {
        self.map.retain(|_, (w, _)| w.strong_count() > 0);
    }
    /// Whether the GPU copy of `asset` exists.
    pub fn contains(&self, asset: &Arc<A>) -> bool {
        self.map.get(&(Arc::as_ptr(asset) as usize)).is_some_and(|(w, _)| w.strong_count() > 0)
    }
    pub fn len(&self) -> usize {
        self.map.len()
    }
    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }
    pub fn values(&self) -> impl Iterator<Item = &Arc<G>> {
        self.map.values().map(|(_, g)| g)
    }
}

/// The vertex stream of `mesh` on every backend: 32 bytes per vertex (position, normal, UV).
pub fn mesh_vertex_bytes(mesh: &Mesh) -> Vec<u8> {
    let mut vbytes = Vec::with_capacity(mesh.vertices.len() * 32);
    for v in &mesh.vertices {
        for f in [v.position.x, v.position.y, v.position.z, v.normal.x, v.normal.y, v.normal.z, v.uv.x, v.uv.y] {
            vbytes.extend_from_slice(&f.to_le_bytes());
        }
    }
    vbytes
}

/// The skin stream of a skinned mesh (20 bytes a vertex: four joint indices, four weights) and the joints its vertices
/// reference; None for a mesh without skin data for every vertex.
pub fn mesh_skin_bytes(mesh: &Mesh) -> Option<(Vec<u8>, u32)> {
    if !mesh.is_skinned() || mesh.skin.len() != mesh.vertices.len() {
        return None;
    }
    let joints = mesh.skin.iter().flat_map(|w| w.joints).max().map_or(0, |j| j as u32 + 1);
    let mut s = Vec::with_capacity(mesh.skin.len() * 20);
    for w in &mesh.skin {
        s.extend_from_slice(&w.joints);
        for f in w.weights {
            s.extend_from_slice(&f.to_le_bytes());
        }
    }
    Some((s, joints))
}

#[cfg(target_os = "emscripten")]
pub fn upload_mesh(device: &wgpu::Device, mesh: &Mesh) -> Option<GpuMesh> {
    if mesh.vertices.is_empty() || mesh.indices.is_empty() {
        return None;
    }
    let vbytes = mesh_vertex_bytes(mesh);
    let vb = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some(&mesh.name),
        contents: &vbytes,
        usage: wgpu::BufferUsages::VERTEX,
    });
    let ib = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some(&mesh.name),
        contents: bytemuck::cast_slice(&mesh.indices),
        usage: wgpu::BufferUsages::INDEX,
    });
    let skin = mesh_skin_bytes(mesh);
    let skin_joints = skin.as_ref().map_or(0, |s| s.1);
    let skin_vb = skin.map(|(s, _)| {
        device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("skin"),
            contents: &s,
            usage: wgpu::BufferUsages::VERTEX,
        })
    });
    Some(GpuMesh {
        id: next_id(),
        vb,
        ib,
        skin_vb,
        skin_joints,
        index_count: mesh.indices.len() as u32,
        vertex_count: mesh.vertices.len() as u32,
    })
}

/// RGBA8 (mip chain made here on the CPU, like D3D GenerateMips: averaged in the view's colour space) or the
/// imported BC1/BC3 chain. `None` when the data is empty or block compression is unsupported.
/// A texture of the asset on the GPU. `view_formats`: the device can view it as sRGB and linear (without, OpenGL,
/// both views read it in the asset's own encoding).
#[cfg(target_os = "emscripten")]
pub fn upload_texture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    tex: &Texture,
    view_formats: bool,
) -> Option<GpuTexture> {
    if tex.width <= 0 || tex.height <= 0 {
        return None;
    }
    let generated = generate_mips(tex);
    upload_levels(device, queue, tex, &texture_levels(tex, &generated), 0, view_formats)
}

fn is_compressed(tex: &Texture) -> bool {
    tex.format != TextureFormat::Rgba8 && !tex.mips.is_empty()
}

/// The GPU format of a texture's levels, read without sRGB decoding (its [`rhi::Format::srgb`] twin for sRGB
/// textures); None for a Basis file, which loading transcodes (never drawn as one).
pub fn level_format(tex: &Texture) -> Option<rhi::Format> {
    if !is_compressed(tex) {
        return Some(rhi::Format::Rgba8Unorm);
    }
    match tex.format {
        TextureFormat::Rgba8 => Some(rhi::Format::Rgba8Unorm),
        TextureFormat::Bc1 => Some(rhi::Format::Bc1),
        TextureFormat::Bc3 => Some(rhi::Format::Bc3),
        TextureFormat::Etc2Rgb => Some(rhi::Format::Etc2Rgb),
        TextureFormat::Etc2Rgba => Some(rhi::Format::Etc2Rgba),
        TextureFormat::Astc4x4 => Some(rhi::Format::Astc4x4),
        TextureFormat::Basis => None,
    }
}

/// The mipmaps made for an RGBA8 texture, levels 1.. (none for compressed textures, which carry theirs, or without
/// mipmaps).
pub fn generate_mips(tex: &Texture) -> Vec<Vec<u8>> {
    let (w, h) = (tex.width.max(0) as usize, tex.height.max(0) as usize);
    let mut out: Vec<Vec<u8>> = Vec::new();
    if is_compressed(tex) || !tex.mipmaps || tex.rgba.len() < w * h * 4 {
        return out;
    }
    let (mut lw, mut lh) = (w, h);
    while lw > 1 || lh > 1 {
        let (next, nw, nh) = zengine_assets::import::next_mip(out.last().unwrap_or(&tex.rgba), lw, lh, tex.srgb);
        out.push(next);
        lw = nw;
        lh = nh;
    }
    out
}

/// The mip chain of `tex`, level 0 first: its compressed levels, or the image and `generated` ([`generate_mips`]).
pub fn texture_levels<'a>(tex: &'a Texture, generated: &'a [Vec<u8>]) -> Vec<&'a [u8]> {
    if is_compressed(tex) {
        tex.mips.iter().map(Vec::as_slice).collect()
    } else {
        std::iter::once(tex.rgba.as_slice()).chain(generated.iter().map(Vec::as_slice)).collect()
    }
}

/// GPU memory of a texture with all its mip levels.
#[cfg(target_os = "emscripten")]
pub fn texture_bytes(t: &wgpu::Texture) -> u64 {
    let f = t.format();
    let (bw, bh) = f.block_dimensions();
    let block = f.block_copy_size(None).unwrap_or(4) as u64;
    (0..t.mip_level_count())
        .map(|l| {
            let (w, h) = ((t.width() >> l).max(1), (t.height() >> l).max(1));
            w.div_ceil(bw) as u64 * h.div_ceil(bh) as u64 * block * t.depth_or_array_layers() as u64
        })
        .sum()
}

/// Makes a depth texture readable by shaders without a sampler (`Load`, `texelFetch` in GLSL). OpenGL ES 3.0 counts
/// a depth texture whose own filters are not NEAREST as incomplete when no comparison is set, and an incomplete
/// texture reads 0; wgpu's GL backend leaves a new texture's filters at the GL defaults (linear) and resets them only
/// for unfilterable colour formats. Post-processing, Hi-Z and soft particles read the depth buffer with `Load`, so
/// on WebGL they all saw a depth of 0 (on ANGLE over Vulkan or OpenGL, as on Linux, SSAO then darkened everything).
/// Sampler objects, which comparisons and filtered reads bind, override these filters.
#[cfg(target_os = "emscripten")]
pub fn nearest_depth_filters(device: &wgpu::Device, texture: &wgpu::Texture) {
    use glow::HasContext;
    use wgpu::hal::gles::TextureInner;
    // SAFETY: the raw texture is only given filters, on the device's own context, and left unbound.
    unsafe {
        let (Some(device), Some(texture)) =
            (device.as_hal::<wgpu::hal::api::Gles>(), texture.as_hal::<wgpu::hal::api::Gles>())
        else {
            return;
        };
        let TextureInner::Texture { raw, target } = texture.inner else { return };
        let gl = device.context().lock();
        gl.bind_texture(target, Some(raw));
        gl.tex_parameter_i32(target, glow::TEXTURE_MIN_FILTER, glow::NEAREST as i32);
        gl.tex_parameter_i32(target, glow::TEXTURE_MAG_FILTER, glow::NEAREST as i32);
        gl.bind_texture(target, None);
    }
}

/// Uploads levels `top..` of `tex` (`levels` starts at level `top`): a texture the size of level `top` (mipmap
/// streaming).
#[cfg(target_os = "emscripten")]
pub fn upload_levels(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    tex: &Texture,
    levels: &[&[u8]],
    top: u32,
    view_formats: bool,
) -> Option<GpuTexture> {
    if tex.width <= 0 || tex.height <= 0 || levels.is_empty() {
        return None;
    }
    let (w, h) = (((tex.width as u32) >> top).max(1), ((tex.height as u32) >> top).max(1));
    let compressed = is_compressed(tex);
    let linear = level_format(tex)?;
    let feature = match linear {
        rhi::Format::Bc1 | rhi::Format::Bc3 => wgpu::Features::TEXTURE_COMPRESSION_BC,
        rhi::Format::Etc2Rgb | rhi::Format::Etc2Rgba => wgpu::Features::TEXTURE_COMPRESSION_ETC2,
        rhi::Format::Astc4x4 => wgpu::Features::TEXTURE_COMPRESSION_ASTC,
        _ => wgpu::Features::empty(),
    };
    if !device.features().contains(feature) || !compressed && levels[0].len() < (w * h * 4) as usize {
        return None;
    }
    let (format, srgb_format) = (crate::program::wgpu_format(linear), crate::program::wgpu_format(linear.srgb()));
    let own = if tex.srgb { srgb_format } else { format };
    let (format, srgb_format) = if view_formats { (format, srgb_format) } else { (own, own) };
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(&tex.name),
        size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        mip_level_count: levels.len() as u32,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: if view_formats { format } else { own },
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: if view_formats { std::slice::from_ref(&srgb_format) } else { &[] },
    });
    for (level, data) in levels.iter().enumerate() {
        let (lw, lh) = ((w >> level).max(1), (h >> level).max(1));
        let (bytes_per_row, rows, extent) = if compressed {
            let block = linear.block().0;
            let (bw, bh) = (lw.div_ceil(4), lh.div_ceil(4));
            (bw * block, bh, wgpu::Extent3d { width: bw * 4, height: bh * 4, depth_or_array_layers: 1 })
        } else {
            (lw * 4, lh, wgpu::Extent3d { width: lw, height: lh, depth_or_array_layers: 1 })
        };
        if data.len() < (bytes_per_row * rows) as usize {
            return None;
        }
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &texture,
                mip_level: level as u32,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            data,
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(bytes_per_row), rows_per_image: Some(rows) },
            extent,
        );
    }
    let view_srgb = texture.create_view(&wgpu::TextureViewDescriptor {
        format: Some(if tex.srgb { srgb_format } else { format }),
        ..Default::default()
    });
    let view_linear = texture.create_view(&wgpu::TextureViewDescriptor { format: Some(format), ..Default::default() });
    Some(GpuTexture { texture, view: View::new(view_srgb), view_linear: View::new(view_linear) })
}

/// Samplers by import settings (filter, wrap, anisotropy), plus the fixed ones of the renderer.
#[cfg(target_os = "emscripten")]
pub struct Samplers {
    cache: FastMap<(i32, i32, i32), SamplerRef>,
    pub linear: SamplerRef,
    pub shadow: SamplerRef,
    pub ui: SamplerRef,
    pub point: SamplerRef,
}

#[cfg(target_os = "emscripten")]
fn make(device: &wgpu::Device, desc: &wgpu::SamplerDescriptor<'_>) -> SamplerRef {
    SamplerRef { id: next_id(), sampler: device.create_sampler(desc) }
}

#[cfg(target_os = "emscripten")]
impl Samplers {
    #[cfg(target_os = "emscripten")]
    pub fn new(device: &wgpu::Device) -> Self {
        let border = device.features().contains(wgpu::Features::ADDRESS_MODE_CLAMP_TO_BORDER);
        let shadow_mode = if border { wgpu::AddressMode::ClampToBorder } else { wgpu::AddressMode::ClampToEdge };
        Samplers {
            cache: FastMap::default(),
            linear: make(
                device,
                &wgpu::SamplerDescriptor {
                    label: Some("linear"),
                    address_mode_u: wgpu::AddressMode::Repeat,
                    address_mode_v: wgpu::AddressMode::Repeat,
                    address_mode_w: wgpu::AddressMode::Repeat,
                    mag_filter: wgpu::FilterMode::Linear,
                    min_filter: wgpu::FilterMode::Linear,
                    mipmap_filter: wgpu::MipmapFilterMode::Linear,
                    anisotropy_clamp: 8,
                    ..Default::default()
                },
            ),
            shadow: make(
                device,
                &wgpu::SamplerDescriptor {
                    label: Some("shadow"),
                    address_mode_u: shadow_mode,
                    address_mode_v: shadow_mode,
                    address_mode_w: shadow_mode,
                    mag_filter: wgpu::FilterMode::Linear,
                    min_filter: wgpu::FilterMode::Linear,
                    mipmap_filter: wgpu::MipmapFilterMode::Nearest,
                    compare: Some(wgpu::CompareFunction::LessEqual),
                    border_color: border.then_some(wgpu::SamplerBorderColor::OpaqueWhite),
                    ..Default::default()
                },
            ),
            ui: make(
                device,
                &wgpu::SamplerDescriptor {
                    label: Some("ui"),
                    mag_filter: wgpu::FilterMode::Linear,
                    min_filter: wgpu::FilterMode::Linear,
                    mipmap_filter: wgpu::MipmapFilterMode::Linear,
                    ..Default::default()
                },
            ),
            point: make(device, &wgpu::SamplerDescriptor { label: Some("point"), ..Default::default() }),
        }
    }

    /// The sampler for a texture's import settings.
    #[cfg(target_os = "emscripten")]
    pub fn for_texture(&mut self, device: &wgpu::Device, tex: &Texture) -> SamplerRef {
        let filter = tex.filter_mode.clamp(0, 2);
        let wrap = tex.wrap_mode.clamp(0, 2);
        let aniso = tex.aniso_level.clamp(1, 16);
        self.cache
            .entry((filter, wrap, aniso))
            .or_insert_with(|| {
                let mode = match wrap {
                    1 => wgpu::AddressMode::ClampToEdge,
                    2 => wgpu::AddressMode::MirrorRepeat,
                    _ => wgpu::AddressMode::Repeat,
                };
                let linear = filter > 0;
                make(
                    device,
                    &wgpu::SamplerDescriptor {
                        label: Some("texture"),
                        address_mode_u: mode,
                        address_mode_v: mode,
                        address_mode_w: mode,
                        mag_filter: if linear { wgpu::FilterMode::Linear } else { wgpu::FilterMode::Nearest },
                        min_filter: if linear { wgpu::FilterMode::Linear } else { wgpu::FilterMode::Nearest },
                        mipmap_filter: if filter == 2 {
                            wgpu::MipmapFilterMode::Linear
                        } else {
                            wgpu::MipmapFilterMode::Nearest
                        },
                        anisotropy_clamp: if filter == 2 { aniso as u16 } else { 1 },
                        ..Default::default()
                    },
                )
            })
            .clone()
    }
}

/// 1x1 (or 1x1x1 array) fallback textures for bindings a draw leaves empty.
pub struct Fallbacks {
    pub white: View,
    pub black: View,
    pub gray: View,
    pub bump: View,
    pub white_array: View,
    pub depth_array: View,
    pub depth: View,
    /// A black cube array (no reflection probes).
    pub cube_array: View,
    /// A black 3D texture (no light probe grid).
    pub volume: View,
}

impl Fallbacks {
    #[cfg(target_os = "emscripten")]
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Self {
        let solid = |rgba: [u8; 4], srgb: bool| {
            let t = device.create_texture_with_data(
                queue,
                &wgpu::TextureDescriptor {
                    label: Some("fallback"),
                    size: wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: if srgb { wgpu::TextureFormat::Rgba8UnormSrgb } else { wgpu::TextureFormat::Rgba8Unorm },
                    usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                    view_formats: &[],
                },
                wgpu::util::TextureDataOrder::LayerMajor,
                &rgba,
            );
            View::new(t.create_view(&Default::default()))
        };
        let white_array = {
            let t = device.create_texture_with_data(
                queue,
                &wgpu::TextureDescriptor {
                    label: Some("fallback array"),
                    size: wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: wgpu::TextureFormat::Rgba8Unorm,
                    usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                    view_formats: &[],
                },
                wgpu::util::TextureDataOrder::LayerMajor,
                &[255; 4],
            );
            View::new(t.create_view(&wgpu::TextureViewDescriptor {
                dimension: Some(wgpu::TextureViewDimension::D2Array),
                ..Default::default()
            }))
        };
        let cube_array = {
            let t = device.create_texture_with_data(
                queue,
                &wgpu::TextureDescriptor {
                    label: Some("fallback cube array"),
                    size: wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 6 },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: wgpu::TextureFormat::Rgba8Unorm,
                    usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                    view_formats: &[],
                },
                wgpu::util::TextureDataOrder::LayerMajor,
                &[0; 24],
            );
            // WebGL 2 has no cube map arrays (and web shaders none to bind it to).
            let dimension = if cfg!(target_os = "emscripten") {
                wgpu::TextureViewDimension::Cube
            } else {
                wgpu::TextureViewDimension::CubeArray
            };
            View::new(t.create_view(&wgpu::TextureViewDescriptor { dimension: Some(dimension), ..Default::default() }))
        };
        let volume = {
            let t = device.create_texture_with_data(
                queue,
                &wgpu::TextureDescriptor {
                    label: Some("fallback volume"),
                    size: wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D3,
                    format: wgpu::TextureFormat::Rgba8Unorm,
                    usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                    view_formats: &[],
                },
                wgpu::util::TextureDataOrder::LayerMajor,
                &[0; 4],
            );
            View::new(t.create_view(&Default::default()))
        };
        let depth_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("fallback depth"),
            size: wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Depth32Float,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        nearest_depth_filters(device, &depth_tex);
        // Cleared to 1 (far) once, so comparisons with it pass (lit).
        {
            let view = depth_tex.create_view(&Default::default());
            let mut enc = device.create_command_encoder(&Default::default());
            enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("clear fallback depth"),
                color_attachments: &[],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &view,
                    depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(1.0), store: wgpu::StoreOp::Store }),
                    stencil_ops: None,
                }),
                ..Default::default()
            });
            queue.submit([enc.finish()]);
        }
        Fallbacks {
            white: solid([255, 255, 255, 255], false),
            black: solid([0, 0, 0, 255], false),
            gray: solid([128, 128, 128, 255], false),
            bump: solid([128, 128, 255, 255], false),
            white_array,
            depth_array: View::new(depth_tex.create_view(&wgpu::TextureViewDescriptor {
                dimension: Some(wgpu::TextureViewDimension::D2Array),
                ..Default::default()
            })),
            depth: View::new(depth_tex.create_view(&Default::default())),
            cube_array,
            volume,
        }
    }
}

pub use zengine_math::f16_bits;
