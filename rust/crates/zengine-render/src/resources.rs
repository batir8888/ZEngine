//! GPU copies of meshes and textures (kept while the asset is alive), samplers, and fallback textures.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Weak};

use zengine_assets::{Mesh, Texture, TextureFormat, Vertex};
use zengine_core::FastMap;

use crate::rhi;

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

pub fn next_id() -> u64 {
    NEXT_ID.fetch_add(1, Ordering::Relaxed)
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
        let decoded = view.decoded();
        View { id: next_id(), view: V::wrap(view), decoded }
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
    /// It stands for an encoded image but reads decoded ([`View::decoded`]).
    fn decoded(&self) -> bool {
        false
    }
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

#[cfg(target_os = "emscripten")]
impl OwnView for crate::webgl::View {
    fn wrap(view: Arc<Self>) -> BackendView {
        BackendView::WebGl(view)
    }
    fn of(view: &BackendView) -> Option<&Arc<Self>> {
        match view {
            BackendView::WebGl(v) => Some(v),
            _ => None,
        }
    }
    fn decoded(&self) -> bool {
        crate::webgl::View::decoded(self)
    }
}

#[cfg(target_os = "emscripten")]
impl OwnTexture for crate::webgl::Texture {
    fn wrap(texture: Arc<Self>) -> BackendTexture {
        BackendTexture::WebGl(texture)
    }
}

/// A texture view of the backend that made it (backlog G-1).
#[derive(Clone)]
pub enum BackendView {
    #[cfg(windows)]
    D3d12(Arc<crate::d3d12::View>),
    /// Of the engine's own Vulkan backend (on Windows for now: backlog G-1, stage 2).
    #[cfg(not(target_os = "emscripten"))]
    Vulkan(Arc<crate::vulkan::View>),
    /// Of the engine's own WebGPU backend (web builds).
    #[cfg(target_os = "emscripten")]
    WebGpu(Arc<crate::webgpu::View>),
    /// Of the engine's own WebGL 2 backend (web builds without WebGPU).
    #[cfg(target_os = "emscripten")]
    WebGl(Arc<crate::webgl::View>),
}

/// A texture of the backend that made it (render targets), as [`BackendView`].
pub enum BackendTexture {
    #[cfg(windows)]
    D3d12(Arc<crate::d3d12::Texture>),
    #[cfg(not(target_os = "emscripten"))]
    Vulkan(Arc<crate::vulkan::Texture>),
    #[cfg(target_os = "emscripten")]
    WebGpu(Arc<crate::webgpu::Texture>),
    #[cfg(target_os = "emscripten")]
    WebGl(Arc<crate::webgl::Texture>),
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
    /// Live source assets currently mirrored on the GPU.
    pub fn iter_live_assets(&self) -> impl Iterator<Item = Arc<A>> + '_ {
        self.map.values().filter_map(|(w, _)| w.upgrade())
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

/// The vertex stream of `mesh` on every backend: 48 bytes per vertex (position, normal, UV, tangent xyz + sign w).
pub fn mesh_vertex_bytes(mesh: &Mesh) -> Vec<u8> {
    let mut scratch = MeshVertexScratch::default();
    scratch.pack(mesh);
    scratch.bytes
}

/// Renderer-owned staging for frequently replaced meshes. No asset references survive the copy.
#[derive(Default)]
pub(crate) struct MeshVertexScratch {
    accum: Vec<[zengine_math::Vec3; 2]>,
    bytes: Vec<u8>,
}

impl MeshVertexScratch {
    pub(crate) fn pack(&mut self, mesh: &Mesh) -> &[u8] {
        if mesh.tangents.len() == mesh.vertices.len() {
            pack_vertices(&mut self.bytes, &mesh.vertices, mesh.tangents.iter().copied());
        } else {
            pack_vertices(&mut self.bytes, &mesh.vertices, mesh.tangent_iter(&mut self.accum));
        }
        &self.bytes
    }
}

/// The vertex stream of `vertices` paired with `tangents` ([`mesh_vertex_bytes`]).
pub fn vertex_bytes_with_tangents(vertices: &[Vertex], tangents: &[[f32; 4]]) -> Vec<u8> {
    let mut bytes = Vec::new();
    pack_vertices(&mut bytes, vertices, tangents.iter().copied());
    bytes
}

fn pack_vertices(bytes: &mut Vec<u8>, vertices: &[Vertex], tangents: impl Iterator<Item = [f32; 4]>) {
    bytes.clear();
    bytes.reserve(vertices.len() * 48);
    for (v, t) in vertices.iter().zip(tangents) {
        let floats = [
            v.position.x,
            v.position.y,
            v.position.z,
            v.normal.x,
            v.normal.y,
            v.normal.z,
            v.uv.x,
            v.uv.y,
            t[0],
            t[1],
            t[2],
            t[3],
        ];
        bytes.extend_from_slice(bytemuck::bytes_of(&floats.map(|f| f.to_bits().to_le())));
    }
    bytes.resize(vertices.len() * 48, 0);
}

/// The vertex stream of `vertices` with default tangents (for dynamic deformers without recomputed tangents).
pub fn vertex_bytes(vertices: &[Vertex]) -> Vec<u8> {
    let mut vbytes = vec![0; vertices.len() * 48];
    for (out, v) in vbytes.as_chunks_mut::<48>().0.iter_mut().zip(vertices) {
        let n = v.normal;
        let ref_axis = if n.y.abs() < 0.99 { zengine_math::Vec3::UP } else { zengine_math::Vec3::RIGHT };
        let t_raw = ref_axis.cross(n);
        let t = if t_raw.dot(t_raw) > 1e-12 { t_raw.normalize() } else { zengine_math::Vec3::RIGHT };
        let floats = [v.position.x, v.position.y, v.position.z, n.x, n.y, n.z, v.uv.x, v.uv.y, t.x, t.y, t.z, 1.0];
        for (o, f) in out.as_chunks_mut::<4>().0.iter_mut().zip(floats) {
            *o = f.to_le_bytes();
        }
    }
    vbytes
}

/// The skin stream of a skinned mesh (28 bytes a vertex: four joint indices, four weights, the second UV set or the
/// first when it has none) and the joints its vertices reference; None for a mesh without skin data for every vertex.
/// Bytes a vertex of [`mesh_skin_bytes`].
pub use rhi::SKIN_STRIDE;

pub fn mesh_skin_bytes(mesh: &Mesh) -> Option<(Vec<u8>, u32)> {
    if !mesh.is_skinned() || mesh.skin.len() != mesh.vertices.len() {
        return None;
    }
    let joints = mesh.skin.iter().flat_map(|w| w.joints).max().map_or(0, |j| j as u32 + 1);
    let material_uvs = mesh.material_uvs();
    let uv1 = material_uvs.len() == mesh.vertices.len();
    let mut s = Vec::with_capacity(mesh.skin.len() * SKIN_STRIDE as usize);
    for (i, w) in mesh.skin.iter().enumerate() {
        s.extend_from_slice(&w.joints);
        let uv = if uv1 { material_uvs[i] } else { mesh.vertices[i].uv };
        for f in w.weights.into_iter().chain([uv.x, uv.y]) {
            s.extend_from_slice(&f.to_le_bytes());
        }
    }
    Some((s, joints))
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
        TextureFormat::Bc4 => Some(rhi::Format::Bc4),
        TextureFormat::Bc5 => Some(rhi::Format::Bc5),
        TextureFormat::Bc7 => Some(rhi::Format::Bc7),
        TextureFormat::Etc2Rgb => Some(rhi::Format::Etc2Rgb),
        TextureFormat::Etc2Rgba => Some(rhi::Format::Etc2Rgba),
        TextureFormat::EacR => Some(rhi::Format::EacR),
        TextureFormat::EacRg => Some(rhi::Format::EacRg),
        TextureFormat::Astc4x4 => Some(rhi::Format::Astc4x4),
        TextureFormat::Rgba16Float => Some(rhi::Format::Rgba16Float),
        TextureFormat::R8 => Some(rhi::Format::R8Unorm),
        TextureFormat::Basis | TextureFormat::BasisNormal | TextureFormat::BasisSingle => None,
    }
}

/// Number of mip levels an RGBA8 texture has (`1` when mipmaps are disabled or invalid dimensions).
pub fn rgba8_mip_count(tex: &Texture) -> u32 {
    let (w, h) = (tex.width.max(0) as u32, tex.height.max(0) as u32);
    if is_compressed(tex) || !tex.mipmaps || w == 0 || h == 0 || tex.rgba.len() < (w * h * 4) as usize {
        return 1;
    }
    w.max(h).ilog2() + 1
}

/// Byte sizes of each mip level `0..mips` for an uncompressed RGBA8 texture of `w x h`.
pub fn rgba8_level_bytes(w: u32, h: u32, mips: u32) -> Vec<u64> {
    (0..mips).map(|l| ((w >> l).max(1) as u64) * ((h >> l).max(1) as u64) * 4).collect()
}

/// Generates only the single RGBA8 mip level `target_level` on the CPU (used when a streamed RGBA8 texture first
/// loads at a coarse level `top > 0` without a resident GPU copy; remaining coarser mips are generated on the GPU).
pub fn generate_mip_level(tex: &Texture, target_level: u32) -> Option<Vec<u8>> {
    let (w, h) = (tex.width.max(0) as usize, tex.height.max(0) as usize);
    if is_compressed(tex) || target_level == 0 || tex.rgba.len() < w * h * 4 {
        return None;
    }
    let (mut lw, mut lh) = (w, h);
    let mut cur: Vec<u8> = Vec::new();
    for lvl in 1..=target_level {
        let src = if lvl == 1 { tex.rgba.as_slice() } else { cur.as_slice() };
        let (next, nw, nh) = zengine_assets::import::next_mip(src, lw, lh, tex.srgb);
        cur = next;
        lw = nw;
        lh = nh;
        if lw == 1 && lh == 1 {
            break;
        }
    }
    Some(cur)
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

impl Fallbacks {}

pub use zengine_math::f16_bits;

#[test]
fn vertex_staging_reuses_storage_and_does_not_leak_previous_tangents() {
    use zengine_math::{Vec2, Vec3};
    let mut mesh = Mesh {
        vertices: vec![
            Vertex { position: Vec3::ZERO, normal: Vec3::UP, uv: Vec2::new(0., 0.) },
            Vertex { position: Vec3::RIGHT, normal: Vec3::UP, uv: Vec2::new(1., 0.) },
            Vertex { position: Vec3::new(0., 0., 1.), normal: Vec3::UP, uv: Vec2::new(0., 1.) },
        ],
        indices: vec![0, 1, 2],
        ..Default::default()
    };
    let mut scratch = MeshVertexScratch::default();
    let bytes = scratch.pack(&mesh);
    let addr = bytes.as_ptr();
    assert_eq!(bytes.len(), 3 * 48);
    for row in bytes.as_chunks::<48>().0 {
        assert_eq!(&row[32..], &[1_f32, 0., 0., -1.].map(f32::to_le_bytes).concat());
    }
    mesh.tangents = vec![[0., 0., 1., 1.]; 3];
    assert_eq!(scratch.pack(&mesh), vertex_bytes_with_tangents(&mesh.vertices, &mesh.tangents));
    mesh.tangents.clear();
    mesh.indices.clear();
    mesh.vertices.truncate(1);
    let fallback = scratch.pack(&mesh);
    assert_eq!(fallback.as_ptr(), addr);
    assert_eq!(&fallback[32..], &[0_f32, 0., 1., 1.].map(f32::to_le_bytes).concat());
    assert_eq!(vertex_bytes_with_tangents(&mesh.vertices, &[]), vec![0; 48]);
}
