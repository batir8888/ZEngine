//! The scene pass on the engine's own backends (backlog G-1, meshes, shadows and the sky): the mesh renderers lit
//! by the scene's lights (the directional ones and, through the light grid, point and spot lights) with the directional
//! light's cascades and the local lights' shadow slices, over the sky (a gradient, the scene's panorama or the
//! atmosphere of automatic lighting), cleared and depth-tested into the target or, with post-processing, into an HDR
//! image (and the g-buffer of reflections) that [`super::post`] finishes; with the ambient light of baked or
//! real-time light probes ([`super::light_probes`]), or of lightmaps for the objects baked with them, and the cubemaps
//! of reflection probes ([`super::reflection_probes`]); with screen-space global illumination, the indirect light and
//! what bounced light multiplies as targets of their own; terrains as meshes that follow their height edits, skinned
//! meshes with this frame's bone palettes (b4) and their skin stream, one draw each; sprites and tilemaps after the
//! meshes (lit by the view's 2D lights), then the billboards of particle systems and the visual effects; gizmos and
//! debug lines last: those with depth testing, then those over everything. The debug views:
//! wireframe, dark edges over the shaded image, overdraw (every object alone, added up without depth). Materials with
//! their own shaders draw their forward passes in the place of the built-in draw ([`super::custom`]).

use super::custom;
use super::instance_cull::{self, InstanceCull};
use super::light_probes::{OwnProbes, ProbeViews};
use super::mesh_pool;
use super::occlusion::ViewCulling;
use super::*;
use crate::cb::{InstanceData, ObjectCb};
use crate::renderer::custom_material;
use crate::renderer::draw_list::{self, DrawGpu, DrawKind, Rec};
use crate::renderer::environment::{self, AutoSky};
use crate::renderer::frame::{self, Item, NO_GROUP};
use crate::renderer::gi::{self, GiVolume};
use crate::renderer::light_clusters::{self, LightGrid};
use crate::renderer::lightmaps::{LightmapGpu, LightmapState, Lightmapped};
use crate::renderer::lights2d::{self, SHADOW_BINS};
use crate::renderer::occlusion::RECORD;
use crate::renderer::sprite_quads::LitQuads;
use crate::rhi::{self, BufferRange, BufferUsage, Compare};
use zengine_gi_data::SkyImage;

/// A mesh on the GPU: 32-byte vertices (position, normal, UV) and 32-bit indices; a skinned one with its skin stream
/// (joints and weights, the second vertex buffer) and the joints its vertices reference.
pub(in crate::renderer) struct OwnMesh<B: OwnBackend> {
    id: u64,
    /// The vertices and indices: a page of the mesh pool shared with other meshes ([`mesh_pool`]), or buffers of the
    /// mesh's own ([`NO_PAGE`]: lightmapped copies), from `first_vertex` and `first_index`.
    vb: Arc<B::Buffer>,
    ib: Arc<B::Buffer>,
    page: u32,
    first_vertex: u32,
    first_index: u32,
    indices: u32,
    skin: Option<B::Buffer>,
    skin_joints: u32,
    _slot: Option<mesh_pool::Slot<B>>,
}

/// [`OwnMesh::page`] of a mesh in buffers of its own.
const NO_PAGE: u32 = u32::MAX;

impl<B: OwnBackend> OwnMesh<B> {
    /// Where the mesh's vertices and indices start in its buffers, in bytes.
    fn vb_offset(&self) -> u64 {
        self.first_vertex as u64 * mesh_pool::VERTEX_BYTES
    }
    fn ib_offset(&self) -> u64 {
        self.first_index as u64 * mesh_pool::INDEX_BYTES
    }
}

/// A depth array the shadow passes draw into a layer at a time and the main pass samples whole.
struct ShadowMap<B: OwnBackend> {
    layers: Vec<B::View>,
    array: B::View,
}

impl<B: OwnBackend> ShadowMap<B> {
    fn new(device: &B::Device, size: u32, layers: usize) -> Result<ShadowMap<B>, String> {
        let mut desc = TextureDesc::d2(size, size, Format::Depth32Float, Usage::DEPTH | Usage::SAMPLED);
        desc.layers = layers as u32;
        let texture = device.create_texture(&desc)?;
        let layers = (0..desc.layers)
            .map(|l| device.create_view(&texture, &ViewDesc { layers: l..l + 1, ..whole(&desc) }))
            .collect::<Result<_, _>>()?;
        Ok(ShadowMap { layers, array: device.create_view(&texture, &whole(&desc))? })
    }
}

/// What the scene pass makes on first use and keeps.
pub(super) struct ScenePass<B: OwnBackend> {
    mesh: Program,
    /// Meshes writing the g-buffer too.
    mesh_g: Program,
    /// Runs of one mesh drawn instanced, without and with the g-buffer.
    mesh_inst: Program,
    mesh_inst_g: Program,
    /// Lightmapped meshes (the lightmap UVs as a second stream), without and with the g-buffer.
    mesh_lm: Program,
    mesh_lm_g: Program,
    /// The three with the targets of screen-space global illumination as well.
    mesh_gi: Program,
    mesh_inst_gi: Program,
    mesh_lm_gi: Program,
    /// Skinned meshes (the bone palette in b4, joints and weights as a second stream), plain, with the g-buffer and
    /// with the GI targets.
    skinned: Program,
    skinned_g: Program,
    skinned_gi: Program,
    /// Shadow casters: depth only, and with clip() for cutout materials; the same of skinned ones.
    shadow: Program,
    shadow_cutout: Program,
    shadow_skinned: Program,
    shadow_cutout_skinned: Program,
    sky: Program,
    /// Gizmos and debug lines.
    line: Program,
    /// Sprites and tilemaps without 2D lights.
    sprite: Program,
    /// Sprites and tilemaps under 2D lights.
    lit_sprite: Program,
    /// The rows of the 2D shadow maps (grown as needed) and how many fit.
    shadow_2d: Option<(View, u32)>,
    /// Particle systems: a quad per instance, turned to the camera.
    billboard: Program,
    /// Scratch: the instances of a view's particle systems.
    particle_instances: Vec<crate::cb::ParticleInstance>,
    /// s0 of materials without a texture and of the sky.
    linear: B::Sampler,
    /// s1: shadow map comparisons, lit outside the map.
    compare: B::Sampler,
    /// s3 (reflection probes) and the unused s2 and s4: linear, clamped.
    clamped: B::Sampler,
    /// s2: shadow maps read as values.
    point: B::Sampler,
    by_texture: TextureSamplers<B>,
    white: View,
    grid: LightGrid,
    /// The light grid's cells (t33), grown as needed.
    cells: Option<B::Buffer>,
    cascades: Option<ShadowMap<B>>,
    local: Option<ShadowMap<B>>,
    /// The lights that had local shadow slices, per GI view, and the light each slice held.
    holders: FastMap<u64, FastSet<ObjectId>>,
    slices: [Option<ObjectId>; LOCAL_SHADOW_SLICES],
    /// What each slice was last drawn from.
    drawn_slices: [crate::renderer::LocalSlice; LOCAL_SHADOW_SLICES],
    /// The sky of automatic lighting.
    auto_sky: Option<AutoSky>,
    /// The probe grids of the scene's baked lighting.
    baked: Option<GiVolume<ProbeViews<B>>>,
    /// The real-time light probes of automatic lighting.
    pub(super) probes: super::radiance_cascades::Cascades<B>,
    /// The lightmaps of baked lighting.
    lightmaps: LightmapState<OwnLightmapMesh<B>>,
    /// The last view-projection of each camera (`ViewParams::history`): motion blur.
    history: FastMap<u64, Mat4>,
    /// Big entity batches culled on the GPU.
    cull: InstanceCull<B>,
    /// Instance data of entity batches once written, kept for the next uploads (they are large).
    spare_instances: Vec<Vec<InstanceData>>,
    /// Orders of the draw list's records kept across frames.
    orders: ListOrders,
    /// Vertices of skinned renderers with blend shapes or a deformer.
    morphs: Morphs<B>,
}

/// What occlusion culling makes of a run of the main pass.
enum Culling {
    /// Drawn plainly: in the first part of the pass (opaque runs), or in its place.
    Plain,
    /// From the view's arguments at this offset, in the part of the pass the step says; with its instances from the
    /// view's output buffer.
    Indirect(u64, Step, bool),
    /// Chunks of a batch, each plain (None: the first part) or from the view's arguments at an offset (the second).
    Chunks(Vec<Option<u64>>),
}

/// The runs a replay of the main pass draws.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Part {
    /// All of them, in one go.
    All,
    /// The first part of a pass split by occlusion culling: the opaque runs seen lately.
    Early,
    /// The second part: the opaque runs the culling lets through, then the transparent ones.
    Late,
}

/// Samplers of a draw with a material's own shader: s0..s15.
const CUSTOM_SAMPLERS: usize = 16;
/// Registers of a mesh draw: t0..t33.
const MESH_SRVS: usize = 34;

/// Samplers of textures by their import settings: filter, wrap, anisotropy.
pub(super) struct TextureSamplers<B: OwnBackend>(FastMap<(i32, i32, i32), B::Sampler>);

impl<B: OwnBackend> Default for TextureSamplers<B> {
    fn default() -> Self {
        Self(FastMap::default())
    }
}

impl<B: OwnBackend> TextureSamplers<B> {
    /// The sampler for a texture's import settings.
    pub(super) fn get(&mut self, device: &B::Device, tex: &Texture) -> Result<B::Sampler, String> {
        let key = (tex.filter_mode.clamp(0, 2), tex.wrap_mode.clamp(0, 2), tex.aniso_level.clamp(1, 16));
        if let Some(s) = self.0.get(&key) {
            return Ok(*s);
        }
        let (filter, wrap, aniso) = key;
        let address = match wrap {
            1 => Address::Clamp,
            2 => Address::Mirror,
            _ => Address::Repeat,
        };
        let mut desc = SamplerDesc::new(if filter > 0 { Filter::Linear } else { Filter::Nearest }, address);
        desc.mip = if filter == 2 { Filter::Linear } else { Filter::Nearest };
        desc.anisotropy = if filter == 2 { aniso as u8 } else { 1 };
        let s = device.create_sampler(&desc)?;
        self.0.insert(key, s);
        Ok(s)
    }
}

/// What the mesh draws of a view read besides their material: the sky, reflection probes, light probes, shadow maps
/// and the light grid's cells.
struct SceneViews<'a, B: OwnBackend> {
    sky: Option<&'a B::View>,
    reflections: Option<&'a B::View>,
    probes: Option<&'a [B::View; 3]>,
    cascades: Option<&'a B::View>,
    local: Option<&'a B::View>,
    cells: Option<(&'a B::Buffer, BufferRange)>,
}

impl<'a, B: OwnBackend> SceneViews<'a, B> {
    fn bind(&self, binds: &mut [OwnBind<'a, B>; MESH_SRVS]) {
        if let Some(v) = self.sky {
            binds[3] = Bind::Texture(v);
        }
        if let Some(v) = self.reflections {
            binds[20] = Bind::Texture(v);
        }
        if let Some(g) = self.probes {
            (binds[21], binds[22], binds[23]) = (Bind::Texture(&g[0]), Bind::Texture(&g[1]), Bind::Texture(&g[2]));
        }
        if let Some(m) = self.cascades {
            (binds[1], binds[25]) = (Bind::Texture(m), Bind::Texture(m));
        }
        if let Some(m) = self.local {
            (binds[18], binds[26]) = (Bind::Texture(m), Bind::Texture(m));
        }
        if let Some((buffer, range)) = self.cells {
            binds[33] = Bind::Buffer(buffer, range);
        }
    }
}

/// A run of lit sprite quads: its textures and sampler, vertices, sorting layer and shadow caster id.
struct LitRun<B: OwnBackend> {
    /// The frame debugger's event, while capturing.
    event: Option<FrameEvent>,
    view: Option<View>,
    normal: Option<View>,
    sampler: B::Sampler,
    count: u32,
    layer: f32,
    caster: f32,
}

/// A material's constants, textures and sampler, once per view.
struct MaterialBinds<B: OwnBackend> {
    cb: MaterialCb,
    /// Texture registers and views: albedo, normal map, metallic-roughness, occlusion, emission.
    views: Vec<(usize, View)>,
    sampler: B::Sampler,
}

/// What the backend keeps of a draw list record: the mesh's buffers, a skinned one's pose of this frame and the
/// instance buffers of entity batches.
pub(in crate::renderer) struct OwnDraws<B: OwnBackend>(std::marker::PhantomData<fn() -> B>);

/// The pose of a skinned record this frame: its bone palette and, with its blend shapes or deformer applied, the
/// vertices it draws instead of the mesh's ([`Morphs`]).
pub(in crate::renderer) struct OwnPose<B: OwnBackend> {
    palette: Arc<Vec<[f32; 16]>>,
    vertices: Option<Arc<B::Buffer>>,
}

impl<B: OwnBackend> OwnPose<B> {
    /// The vertex buffer and offset the record draws from.
    fn vertices<'a>(&'a self, mesh: &'a OwnMesh<B>) -> (&'a B::Buffer, u64) {
        match &self.vertices {
            Some(b) => (b, 0),
            None => (&mesh.vb, mesh.vb_offset()),
        }
    }
}

/// The morphed and deformed vertices of a skinned renderer: written again when its weights, deformers or mesh change.
struct Morph<B: OwnBackend> {
    buffer: Option<Arc<B::Buffer>>,
    /// What the buffer holds: the mesh (its address and vertex count), the weights and the versions of the deformers
    /// that move anything (0 past the last).
    mesh: (usize, usize),
    weights: Vec<f32>,
    deformers: [u64; 2],
    /// The update that last drew it (unused ones are dropped).
    used: u64,
}

impl<B: OwnBackend> Default for Morph<B> {
    fn default() -> Self {
        Self { buffer: None, mesh: (0, 0), weights: Vec::new(), deformers: [0; 2], used: 0 }
    }
}

/// The vertices of the skinned renderers that draw their own, by scene and object, the count of updates and the
/// vertices to write this update.
struct Morphs<B: OwnBackend> {
    of: FastMap<(u64, ObjectId), Morph<B>>,
    update: u64,
    vertices: Vec<zengine_assets::Vertex>,
    writes: Vec<(Arc<B::Buffer>, Vec<u8>)>,
}

impl<B: OwnBackend> Default for Morphs<B> {
    fn default() -> Self {
        Self { of: FastMap::default(), update: 0, vertices: Vec::new(), writes: Vec::new() }
    }
}

impl<B: OwnBackend> Morphs<B> {
    /// The vertices of skinned renderer `sid` with its blend shape weights and its deformers applied to `mesh` (on
    /// the CPU before the GPU skinning), queued in `writes` when they change; None when neither moves anything or
    /// without memory for them (the mesh's own vertices).
    fn of(
        &mut self,
        device: &B::Device,
        scene: &Scene,
        sid: ObjectId,
        mesh: &Arc<zengine_assets::Mesh>,
    ) -> Option<Arc<B::Buffer>> {
        let renderer = scene.get_as::<SkinnedMeshRenderer>(sid)?;
        let weights = &renderer.blend_shape_weights;
        let weights = &weights[..weights.len().min(mesh.blend_shapes.len())];
        let moving = || renderer.deformers_of(mesh.vertices.len()).filter(|d| !d.is_rest());
        let mut versions = [0u64; 2];
        for (v, d) in versions.iter_mut().zip(moving()) {
            *v = d.version();
        }
        if versions[0] == 0 && weights.iter().all(|&w| w == 0.0) {
            return None;
        }
        let m = self.of.entry((scene.uid(), sid)).or_default();
        m.used = self.update;
        let key = (Arc::as_ptr(mesh) as usize, mesh.vertices.len());
        let same = m.mesh == key && m.weights == weights && m.deformers == versions;
        if let Some(b) = m.buffer.as_ref().filter(|_| same) {
            return Some(b.clone());
        }
        let size = mesh.vertices.len() as u64 * mesh_pool::VERTEX_BYTES;
        if m.buffer.as_ref().is_none_or(|b| b.size() < size) {
            // The lists that drew from the old buffer keep it until they finish.
            m.buffer = Some(Arc::new(device.create_buffer(size, BufferUsage::VERTEX).ok()?));
        }
        mesh.deformed_vertices(weights, moving(), &mut self.vertices);
        let buffer = m.buffer.clone().expect("made");
        self.writes.push((buffer.clone(), resources::vertex_bytes(&self.vertices)));
        (m.mesh, m.weights, m.deformers) = (key, weights.to_vec(), versions);
        Some(buffer)
    }
}

impl<B: OwnBackend> DrawGpu for OwnDraws<B> {
    type Mesh = Arc<OwnMesh<B>>;
    type Skin = Arc<OwnPose<B>>;
    type Instances = Arc<B::Buffer>;
    fn deformable(mesh: &Arc<OwnMesh<B>>) -> bool {
        mesh.skin.is_some()
    }
    fn skin_joints(mesh: &Arc<OwnMesh<B>>) -> u32 {
        mesh.skin_joints
    }
}

pub(in crate::renderer) type DrawList<B> = draw_list::List<OwnDraws<B>>;

/// What the main view draws of a run of the draw list: its draws, the items of those in the frustum (`rec` counted
/// from the run's first draw) and what the run adds to the view's totals.
struct Picked<'a, B: OwnBackend> {
    draws: Vec<Draw<'a, B>>,
    /// Items of opaque built-in materials.
    opaque: Vec<Item<'a>>,
    /// Transparent and custom shader ones (whose shaders are not looked up yet), in order.
    other: Vec<Item<'a>>,
    culled: i32,
    bounds: Aabb,
    cover: Cover,
}

impl<B: OwnBackend> Default for Picked<'_, B> {
    fn default() -> Self {
        Self {
            draws: Vec::new(),
            opaque: Vec::new(),
            other: Vec::new(),
            culled: 0,
            bounds: Aabb::default(),
            cover: Cover::default(),
        }
    }
}

/// Adds the CPU time since `at` to profiler track `track` (a stage of a `CPU.*` track) and starts the next stage.
fn lap(track: &'static str, at: &mut std::time::Instant) {
    let now = std::time::Instant::now();
    zengine_platform::profiler::Profiler::get().add(track, (now - *at).as_secs_f64() * 1000.0);
    *at = now;
}

/// From how many records of the draw list on the main view picks its draws on the worker threads too
/// (`ZENGINE_PARALLEL_ITEMS` sets it: 0 always, in runs as short as one record, a large number never).
fn parallel_items() -> usize {
    static AT: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *AT.get_or_init(|| {
        std::env::var("ZENGINE_PARALLEL_ITEMS").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(10_000)
    })
}

/// One mesh renderer of the view, in the camera's frustum or only casting shadows into it: its record, the record's
/// slot in the draw list and its material.
struct Draw<'a, B: OwnBackend> {
    r: &'a Rec<OwnDraws<B>>,
    slot: u32,
    /// The record's material (or the default one), borrowed.
    mat: &'a Arc<Material>,
}

/// A shadow caster among the view's draws, sorted once per frame for every shadow pass: plain casters by mesh and
/// sidedness, cutout ones by material and alpha (`group`), then mesh. Kept small: they are sorted every frame.
#[derive(Clone, Copy)]
struct Caster {
    draw: u32,
    slot: u32,
    mesh: u64,
    two_sided: bool,
    /// A chunk of an entity batch, drawn from the batch's instance buffer.
    chunk: bool,
    /// Skinned: drawn on its own with its bone palette.
    skin: bool,
    group: (usize, u32),
}

/// What only changes with the draw list's records ([`draw_list::List::structure`]), kept across frames instead of
/// grouped and sorted again for every view.
#[derive(Default)]
struct ListOrders {
    /// Structure of the list, asset epoch and default material they are for.
    key: (u64, u64, usize),
    /// By slot: the rank of the record's group of opaque built-in materials ([`Item::group`]), or [`NO_GROUP`].
    rank: Vec<u32>,
    /// The slots (renderers in order, then instance batches) in the order of plain and of cutout shadow casters
    /// (stable sorts by the keys of [`Casters::new`]), and the casters they make but for the draw (side by side:
    /// a view reads them in order instead of each record and material).
    plain: Vec<u32>,
    cut: Vec<u32>,
    plain_casters: Vec<Caster>,
    cut_casters: Vec<Caster>,
    /// By slot: [`CASTS`] and [`CUTOUT_BLEND`].
    flags: Vec<u8>,
}

/// [`ListOrders::flags`]: the record casts shadows.
const CASTS: u8 = 1;
/// [`ListOrders::flags`]: the record's material is cutout (a caster of the cutout pass when the view has its alpha).
const CUTOUT_BLEND: u8 = 2;

impl ListOrders {
    fn refresh<B: OwnBackend>(&mut self, list: &draw_list::List<OwnDraws<B>>, default: &Arc<Material>, epoch: u64) {
        let key = (list.structure(), epoch, Arc::as_ptr(default) as usize);
        if self.key == key && self.rank.len() == list.len() {
            return;
        }
        self.key = key;
        let slots: Vec<u32> = list.order().iter().copied().chain(list.tail_slots().map(|i| i as u32)).collect();
        let mat = |r: &Rec<OwnDraws<B>>| -> *const Material { Arc::as_ptr(r.mat.as_ref().unwrap_or(default)) };
        let mut groups: Vec<(u64, usize, u64, u32)> = (slots.iter())
            .filter_map(|&s| {
                let r = &list[s as usize];
                let m = r.mat.as_ref().unwrap_or(default);
                let builtin = m.blend_mode != 2 && !Material::is_custom_shader(&m.shader);
                builtin.then(|| (frame::builtin_queue(m), mat(r) as usize, r.gpu.id, s))
            })
            .collect();
        groups.sort_unstable();
        self.rank.clear();
        self.rank.resize(list.len(), NO_GROUP);
        let (mut rank, mut last) = (0, None);
        for (queue, m, mesh, slot) in groups {
            if last.is_some_and(|l| l != (queue, m, mesh)) {
                rank += 1;
            }
            last = Some((queue, m, mesh));
            self.rank[slot as usize] = rank;
        }
        let skinned = |r: &Rec<OwnDraws<B>>| matches!(r.kind, DrawKind::Skinned(_));
        let two_sided = |r: &Rec<OwnDraws<B>>| r.mat.as_ref().unwrap_or(default).double_sided;
        self.plain.clone_from(&slots);
        self.plain.sort_by_key(|&s| {
            let r = &list[s as usize];
            (r.gpu.id, two_sided(r), r.instances.is_some(), skinned(r))
        });
        self.cut = slots;
        self.cut.sort_by_key(|&s| {
            let r = &list[s as usize];
            ((mat(r) as usize, r.tint.a.to_bits()), r.gpu.id, r.instances.is_some(), skinned(r))
        });
        let caster = |s: u32, cutout: bool| {
            let r = &list[s as usize];
            Caster {
                draw: u32::MAX,
                slot: s,
                mesh: r.gpu.id,
                two_sided: two_sided(r),
                chunk: r.instances.is_some(),
                skin: skinned(r),
                group: if cutout { (mat(r) as usize, r.tint.a.to_bits()) } else { (0, 0) },
            }
        };
        self.plain_casters = self.plain.iter().map(|&s| caster(s, false)).collect();
        self.cut_casters = self.cut.iter().map(|&s| caster(s, true)).collect();
        self.flags.clear();
        self.flags.resize(list.len(), 0);
        for &s in &self.plain {
            let r = &list[s as usize];
            let cutout = r.mat.as_ref().unwrap_or(default).blend_mode == 1;
            self.flags[s as usize] = if r.cast_shadows { CASTS } else { 0 } | if cutout { CUTOUT_BLEND } else { 0 };
        }
    }
}

/// A caster drawn by the ShadowCaster pass of its shader.
struct OwnCaster<B: OwnBackend> {
    caster: Caster,
    run: custom::CustomRun<B>,
    /// Together with the others of its key.
    instanced: bool,
    tint: [u32; 4],
}

impl<B: OwnBackend> OwnCaster<B> {
    fn key(&self) -> (bool, usize, u64, [u32; 4]) {
        (self.instanced, Arc::as_ptr(&self.run.material) as usize, self.caster.mesh, self.tint)
    }
}

/// The view's shadow casters (see [`Caster`]).
struct Casters<B: OwnBackend> {
    plain: Vec<Caster>,
    cut: Vec<Caster>,
    own: Vec<OwnCaster<B>>,
}

impl<B: OwnBackend> Casters<B> {
    /// The plain, cutout and own casters, for [`seen_casters`] on other threads (`Caster`s hold no GPU objects; the
    /// own ones are copied out of their runs).
    fn lists(&self) -> (&[Caster], &[Caster], Vec<Caster>) {
        (&self.plain, &self.cut, self.own.iter().map(|o| o.caster).collect())
    }

    /// `own`: by draw, what a ShadowCaster pass draws and whether instanced; `none`: draws whose shaders cast nothing.
    /// Plain casters by mesh and sidedness, cutout ones by material and alpha: taken in the list's orders of them
    /// (`orders`, for a list of `slots` slots) instead of sorted.
    fn new(
        draws: &[Draw<'_, B>],
        cutouts: &FastMap<usize, (MaterialCb, Option<View>, B::Sampler)>,
        mut own: FastMap<u32, (custom::CustomRun<B>, bool)>,
        none: &FastSet<u32>,
        orders: &ListOrders,
        slots: usize,
    ) -> Casters<B> {
        const NONE: u8 = 0;
        const PLAIN: u8 = 1;
        const CUT: u8 = 2;
        let caster = |i: usize, cutout: bool| {
            let d = &draws[i];
            let mat = Arc::as_ptr(d.mat) as usize;
            Caster {
                draw: i as u32,
                slot: d.slot,
                mesh: d.r.gpu.id,
                two_sided: d.mat.double_sided,
                chunk: d.r.instances.is_some(),
                skin: d.r.skin.is_some(),
                group: if cutout { (mat, d.r.tint.a.to_bits()) } else { (0, 0) },
            }
        };
        // What each draw casts as, in draw order (from the list's flags: no record or material read but for cutout
        // ones); then the plain and cutout ones in the list's orders, from the casters kept with them.
        let mut class = vec![NONE; draws.len()];
        let mut at = vec![u32::MAX; slots];
        for (i, d) in draws.iter().enumerate() {
            at[d.slot as usize] = i as u32;
            let f = orders.flags[d.slot as usize];
            if f & CASTS != 0 {
                let cutout = f & CUTOUT_BLEND != 0 && cutouts.contains_key(&(Arc::as_ptr(d.mat) as usize));
                class[i] = if cutout { CUT } else { PLAIN };
            }
        }
        for &i in none {
            class[i as usize] = NONE;
        }
        // Own casters (by their shaders' passes; few) in draw order.
        let mut by_draw: Vec<u32> = own.keys().copied().collect();
        by_draw.sort_unstable();
        let mut owned = Vec::with_capacity(by_draw.len());
        for i in by_draw {
            let (run, instanced) = own.remove(&i).expect("listed");
            let d = &draws[i as usize];
            let t = d.r.tint;
            let c = caster(i as usize, class[i as usize] == CUT);
            owned.push(OwnCaster { caster: c, run, instanced, tint: [t.r, t.g, t.b, t.a].map(f32::to_bits) });
            class[i as usize] = NONE;
        }
        let take = |order: &[u32], kept: &[Caster], kind: u8| -> Vec<Caster> {
            (order.iter().zip(kept))
                .filter_map(|(&s, c)| {
                    let i = at[s as usize];
                    (i != u32::MAX && class[i as usize] == kind).then_some(Caster { draw: i, ..*c })
                })
                .collect()
        };
        let (plain, cut) =
            (take(&orders.plain, &orders.plain_casters, PLAIN), take(&orders.cut, &orders.cut_casters, CUT));
        // A debug build checks them against sorting the draws' casters.
        #[cfg(debug_assertions)]
        {
            let (class, caster) = (&class, &caster);
            let of =
                |kind: u8| (0..draws.len()).filter(move |&i| class[i] == kind).map(move |i| caster(i, kind == CUT));
            let mut p: Vec<Caster> = of(PLAIN).collect();
            p.sort_by_key(|c| (c.mesh, c.two_sided, c.chunk, c.skin));
            let mut c: Vec<Caster> = of(CUT).collect();
            c.sort_by_key(|c| (c.group, c.mesh, c.chunk, c.skin));
            let all = |c: &Caster| (c.draw, c.slot, c.mesh, c.two_sided, c.chunk, c.skin, c.group);
            assert!(p.iter().map(all).eq(plain.iter().map(all)), "plain casters");
            assert!(c.iter().map(all).eq(cut.iter().map(all)), "cutout casters");
        }
        owned.sort_by_cached_key(OwnCaster::key);
        Casters { plain, cut, own: owned }
    }
}

/// What the local shadow signatures of a frame read of its casters, made once for all its lights: the bounds of the
/// casters with shaders of their own, and (for the first light those do not reach) the plain and cutout casters'
/// bounds by coordinate (invalid ones as boxes holding everything) with a hash of how each draws (None: skinned, it
/// changes by itself).
struct CasterKeys<'a, B: OwnBackend> {
    draws: &'a [Draw<'a, B>],
    casters: &'a Casters<B>,
    tail_version: u64,
    bounds: std::cell::OnceCell<AabbSoa>,
    keys: std::cell::OnceCell<Vec<Option<u64>>>,
}

impl<'a, B: OwnBackend> CasterKeys<'a, B> {
    fn new(draws: &'a [Draw<'a, B>], casters: &'a Casters<B>, tail_version: u64) -> Self {
        CasterKeys { draws, casters, tail_version, bounds: Default::default(), keys: Default::default() }
    }

    fn bounds(&self) -> &AabbSoa {
        self.bounds.get_or_init(|| {
            let mut bounds = AabbSoa::default();
            for c in self.casters.plain.iter().chain(&self.casters.cut) {
                bounds.push(&self.draws[c.draw as usize].r.bounds);
            }
            bounds
        })
    }

    fn keys(&self) -> &[Option<u64>] {
        use std::hash::{Hash, Hasher};
        self.keys.get_or_init(|| {
            let casters = self.casters.plain.iter().chain(&self.casters.cut);
            casters
                .map(|c| {
                    (!c.skin).then(|| {
                        let d = &self.draws[c.draw as usize];
                        let mut h = rustc_hash::FxHasher::default();
                        c.mesh.hash(&mut h);
                        match &d.r.instances {
                            Some(i) => (self.tail_version, i.batch, i.first, i.count, i.stamp).hash(&mut h),
                            None => h.write(bytemuck::bytes_of(&d.r.world.m)),
                        }
                        (Arc::as_ptr(d.mat) as usize, d.r.tint.a.to_bits(), c.two_sided).hash(&mut h);
                        h.finish()
                    })
                })
                .collect()
        })
    }

    /// Whether light `l` reaches each box: [`seen_casters`]' test (an invalid box is always reached), by coordinate.
    fn reached(b: &AabbSoa, l: &LightInfo, out: &mut Vec<bool>) {
        let (p, r, n) = (l.pos, l.range, b.len());
        // clamp, without its check that lo <= hi (which keeps the loop from being vectorized)
        let axis = |lo: f32, hi: f32, c: f32| {
            let d = c.max(lo).min(hi) - c;
            d * d
        };
        out.clear();
        out.resize(n, false);
        let (lx, ly, lz) = (&b.min_x[..n], &b.min_y[..n], &b.min_z[..n]);
        let (hx, hy, hz) = (&b.max_x[..n], &b.max_y[..n], &b.max_z[..n]);
        for (i, o) in out.iter_mut().enumerate() {
            let d2 = axis(lx[i], hx[i], p.x) + axis(ly[i], hy[i], p.y) + axis(lz[i], hz[i], p.z);
            *o = d2.sqrt() <= r;
        }
        #[cfg(debug_assertions)]
        for (i, &o) in out.iter().enumerate() {
            let b = Aabb { min: Vec3::new(lx[i], ly[i], lz[i]), max: Vec3::new(hx[i], hy[i], hz[i]) };
            assert_eq!(o, !b.is_valid() || (clamp_point(p, &b) - p).length() <= r, "reached by the light");
        }
    }

    /// What local light `l` and the casters it reaches look like now: a slice drawn from the same signature
    /// is still right. None: casters that change by themselves, or that have shaders of their own.
    fn signature(&self, l: &LightInfo, scratch: &mut Vec<bool>) -> Option<u64> {
        use std::hash::Hasher;
        let reached = |c: &Caster| {
            let b = &self.draws[c.draw as usize].r.bounds;
            !b.is_valid() || (clamp_point(l.pos, b) - l.pos).length() <= l.range
        };
        if self.casters.own.iter().any(|o| reached(&o.caster)) {
            return None;
        }
        Self::reached(self.bounds(), l, scratch);
        let mut h = frame::local_light_hash(l);
        for (_, key) in scratch.iter().zip(self.keys()).filter(|(r, _)| **r) {
            h.write_u64((*key)?);
        }
        Some(h.finish() | 1)
    }
}

/// What a shadow pass draws with: programs, cutout materials, the time of the view.
struct ShadowContext<'a, B: OwnBackend> {
    shadow: &'a Program,
    shadow_cutout: &'a Program,
    shadow_skinned: &'a Program,
    shadow_cutout_skinned: &'a Program,
    white: &'a B::View,
    /// Constants, albedo and sampler of cutout materials by address.
    cutouts: &'a FastMap<usize, (MaterialCb, Option<View>, B::Sampler)>,
    custom_samplers: CustomSamplers<B>,
    black: &'a B::View,
    time: f32,
}

/// The samplers every custom shader can read.
struct CustomSamplers<B: OwnBackend> {
    linear: B::Sampler,
    compare: B::Sampler,
    point: B::Sampler,
    clamped: B::Sampler,
}

impl<B: OwnBackend> Clone for CustomSamplers<B> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<B: OwnBackend> Copy for CustomSamplers<B> {}

type CustomBindSet<'a, B> = ([OwnBind<'a, B>; MESH_SRVS], [<B as OwnBackend>::Sampler; CUSTOM_SAMPLERS]);

/// What a draw with a custom shader reads: black where no property writes, then the properties' `textures`.
fn custom_binds<'a, B: OwnBackend>(
    samplers: &CustomSamplers<B>,
    black: &'a B::View,
    textures: &'a custom::CustomTextures<B>,
) -> Result<CustomBindSet<'a, B>, String> {
    // Shadow comparisons in s1, shadow maps read as values in s2, reflection probes in s3.
    let mut table = [samplers.linear; CUSTOM_SAMPLERS];
    (table[1], table[2], table[3]) = (samplers.compare, samplers.point, samplers.clamped);
    let mut binds = [Bind::None; MESH_SRVS];
    for reg in [0, 2, 16, 17, 19].into_iter().chain(4..16) {
        binds[reg] = Bind::Texture(black);
    }
    for (reg, view, sampler) in textures {
        binds[*reg as usize] = Bind::Texture(view.as_own::<B>().ok_or("a texture of another renderer")?);
        table[*reg as usize] = *sampler;
    }
    Ok((binds, table))
}

impl<B: OwnBackend> ScenePass<B> {
    pub(super) fn new(device: &B::Device) -> Result<ScenePass<B>, String> {
        let mut linear = SamplerDesc::new(Filter::Linear, Address::Repeat);
        linear.anisotropy = 8;
        let mut compare = SamplerDesc::new(Filter::Linear, Address::BorderWhite);
        compare.mip = Filter::Nearest;
        compare.compare = Some(Compare::LessEqual);
        Ok(ScenePass {
            mesh: builtin_program::<B>("VSMesh", Some("PSMesh"))?,
            mesh_g: Program { outputs: 2, ..builtin_program::<B>("VSMesh", Some("PSMeshG"))? },
            mesh_inst: builtin_program::<B>("VSMeshInst", Some("PSMesh"))?,
            mesh_inst_g: Program { outputs: 2, ..builtin_program::<B>("VSMeshInst", Some("PSMeshG"))? },
            mesh_lm: builtin_program::<B>("VSMeshLM", Some("PSMesh"))?,
            mesh_lm_g: Program { outputs: 2, ..builtin_program::<B>("VSMeshLM", Some("PSMeshG"))? },
            mesh_gi: Program { outputs: 4, ..builtin_program::<B>("VSMesh", Some("PSMeshGI"))? },
            mesh_inst_gi: Program { outputs: 4, ..builtin_program::<B>("VSMeshInst", Some("PSMeshGI"))? },
            mesh_lm_gi: Program { outputs: 4, ..builtin_program::<B>("VSMeshLM", Some("PSMeshGI"))? },
            skinned: builtin_program::<B>("VSSkinned", Some("PSMesh"))?,
            skinned_g: Program { outputs: 2, ..builtin_program::<B>("VSSkinned", Some("PSMeshG"))? },
            skinned_gi: Program { outputs: 4, ..builtin_program::<B>("VSSkinned", Some("PSMeshGI"))? },
            shadow: builtin_program::<B>("VSMeshInst", None)?,
            shadow_cutout: builtin_program::<B>("VSMeshInst", Some("PSShadowCutout"))?,
            shadow_skinned: builtin_program::<B>("VSSkinned", None)?,
            shadow_cutout_skinned: builtin_program::<B>("VSSkinned", Some("PSShadowCutout"))?,
            sky: builtin_program::<B>("VSSky", Some("PSSky"))?,
            line: builtin_program::<B>("VSLine", Some("PSLine"))?,
            sprite: builtin_program::<B>("VSParticle", Some("PSParticle"))?,
            lit_sprite: builtin_program::<B>("VSSprite", Some("PSSprite"))?,
            shadow_2d: None,
            billboard: builtin_program::<B>("VSParticleBillboard", Some("PSParticle"))?,
            particle_instances: Vec::new(),
            linear: device.create_sampler(&linear)?,
            compare: device.create_sampler(&compare)?,
            clamped: device.create_sampler(&SamplerDesc::new(Filter::Linear, Address::Clamp))?,
            point: device.create_sampler(&SamplerDesc::new(Filter::Nearest, Address::Clamp))?,
            by_texture: TextureSamplers::default(),
            white: white_texture::<B>(device)?,
            grid: LightGrid::default(),
            cells: None,
            cascades: None,
            local: None,
            holders: FastMap::default(),
            slices: [None; LOCAL_SHADOW_SLICES],
            drawn_slices: [Default::default(); LOCAL_SHADOW_SLICES],
            auto_sky: None,
            baked: None,
            probes: Default::default(),
            lightmaps: LightmapState::default(),
            history: FastMap::default(),
            cull: InstanceCull::default(),
            spare_instances: Vec::new(),
            orders: ListOrders::default(),
            morphs: Morphs::default(),
        })
    }
}

impl<B: OwnBackend> State<B> {
    /// The scene pass: see the module's documentation.
    pub(super) fn try_render_scene(
        &mut self,
        db: &mut AssetDatabase,
        scene: &mut Scene,
        vp: &ViewParams<'_>,
        rt: &mut RenderTarget,
        mut temporal_frame: Option<(&mut super::temporal::History<B>, &mut RenderTarget, &ViewParams<'_>)>,
    ) -> Result<(), String> {
        let (Some(color), Some(depth)) = (rt.srgb_view.as_own::<B>().cloned(), rt.depth_target.as_own::<B>().cloned())
        else {
            return Err("a target of another renderer".into());
        };
        let depth_sampled = rt.depth_view.as_own::<B>().cloned().ok_or("a target of another renderer")?;
        // Reflection probes first: their cubemaps are drawn with this same pass.
        let mut probe_cb = FrameCb::zeroed();
        self.update_probes(db, scene, vp, &mut probe_cb)?;
        if self.scene.is_none() {
            self.scene = Some(ScenePass::new(&self.device)?);
        }
        let temporal = temporal_frame.is_some();
        let spatial_aa = vp.antialiasing != Antialiasing::Off;
        if (vp.post.enabled || spatial_aa || temporal) && self.post.is_none() {
            self.post = Some(super::post::PostPass::new(&self.device)?);
        }
        self.stats = RendererStats::default();
        self.capture.capturing = self.capture.on;
        let capture_view = self.capture.begin_view();
        self.meshes.prune();
        self.mesh_pool.seal(&self.device)?;
        self.update_streaming()?;
        self.virtual_textures.update(&self.device)?;

        let view_proj = vp.view * vp.proj;
        let frustum = Frustum::from_view_proj(&view_proj);
        let mut all_lights = frame::gather_lights(scene, vp, true);
        // Without compute the lights are those of the frame constants, as on WebGL 2.
        let no_compute = crate::program::no_compute();
        let most = if no_compute { cb::MAX_LIGHTS } else { light_clusters::BUFFER_LIGHTS };
        let mut lights = light_clusters::view_lights(&all_lights, &frustum, vp.camera_pos, Some(most));
        if crate::renderer::passes_off::is_off("local-lights") {
            lights.retain(|l| l.light_type == 0);
        }
        self.stats.lights = lights.len() as i32;
        // LOD levels for this view (kept on the LodGroups, and terrain bounds are made on the way: before the view).
        let lod = crate::sprites::compute_lods(db, scene, vp);
        let State {
            device,
            pipelines,
            textures,
            scene: pass,
            post,
            meshes,
            mesh_pool,
            stats,
            occlusion,
            draws: draw_list,
            other_draws,
            gathers,
            visible,
            reflection,
            lines,
            sprites,
            effects,
            shaders,
            shader_errors,
            custom: customs_state,
            timers,
            capture,
            virtual_textures,
            temporal: temporal_programs,
            ..
        } = self;
        let pass = pass.as_mut().expect("made");
        timers.harvest(device, false);
        if vp.history != 0 {
            match pass.history.get(&vp.history) {
                Some(m) => (rt.prev_view_proj, rt.has_prev) = (*m, true),
                None => rt.has_prev = false,
            }
        }

        // ---- the view's mesh renderers, from the scene's draw list (kept across frames, and in its
        // order); those outside the frustum cast shadows
        let items_start = std::time::Instant::now();
        let mut stage = items_start;
        let mut list = device.command_list()?;
        let default_mat = db.load_material("builtin:Default").ok_or("no default material")?;
        draw_list::select_list(draw_list, other_draws, gathers, scene.uid());
        let mut upload_failed = None;
        let mut gpu_mesh = |m: &Arc<Mesh>| {
            if let Some(g) = meshes.get(m) {
                return Some(g);
            }
            match upload_mesh::<B>(device, mesh_pool, &mut list, m) {
                Ok(g) => g.map(|g| {
                    let g = Arc::new(g);
                    meshes.insert(m, g.clone());
                    g
                }),
                Err(e) => {
                    upload_failed = Some(e);
                    None
                }
            }
        };
        draw_list.update(db, scene, &mut gpu_mesh);
        lap("CPU.Items.Update", &mut stage);
        // Terrains: their meshes follow height edits. Skinned meshes: this frame's bone palettes, and bounds around
        // their bones. A terrain whose mesh is not on the GPU and a skinned mesh without bones are left out.
        let deformed = draw_list.deformed();
        let mut left_out = Vec::new();
        let mut palette = Vec::new();
        pass.morphs.update += 1;
        for (i, kind) in deformed {
            let drawn = match kind {
                DrawKind::Terrain(tid) => draw_list.update_terrain(db, scene, i, tid, &mut gpu_mesh),
                DrawKind::Skinned(sid) => match draw_list.pose(scene, i, sid, &mut palette) {
                    Some(bounds) => {
                        // Blend shapes move the vertices within the padding of the bounds around the bones; the
                        // padding grows by as far as the deformer reaches.
                        let vertices = pass.morphs.of(device, scene, sid, &draw_list[i].mesh);
                        draw_list.posed(i, Arc::new(OwnPose { palette: Arc::new(palette.clone()), vertices }), bounds);
                        true
                    }
                    None => false,
                },
                DrawKind::Mesh => true,
            };
            if !drawn {
                left_out.push(draw_list[i].go);
            }
        }
        let update = pass.morphs.update;
        pass.morphs.of.retain(|_, m| m.used == update);
        lap("CPU.Items.Deformed", &mut stage);
        // Entities: batches of built-in opaque materials in chunks of instances, their instance data in a buffer per
        // batch (written below by the list the meshes' uploads hold), the others a record per instance.
        let mut written: Vec<(Arc<B::Buffer>, Vec<InstanceData>)> = Vec::new();
        let spare = &mut pass.spare_instances;
        let mut upload_chunks = |buffers: &mut Vec<Arc<B::Buffer>>,
                                 data: &mut Vec<InstanceData>,
                                 k: usize,
                                 matrices: &[Mat4],
                                 mesh: &Aabb,
                                 bounds: &mut Vec<Aabb>| {
            let size = (matrices.len() * std::mem::size_of::<InstanceData>()) as u64;
            if buffers.get(k).is_none_or(|b| b.size() < size) {
                // Grown to a power of two; the lists that drew from the old buffer keep it until they finish.
                // Without memory for it the batch's instances become plain records.
                let usage = BufferUsage::VERTEX | BufferUsage::READ;
                let buffer = Arc::new(device.create_buffer(size.next_power_of_two(), usage).ok()?);
                match buffers.get_mut(k) {
                    Some(b) => *b = buffer,
                    None => buffers.push(buffer),
                }
            }
            draw_list::chunk_instances(matrices, mesh, data, bounds);
            written.push((buffers[k].clone(), std::mem::replace(data, spare.pop().unwrap_or_default())));
            Some(buffers[k].clone())
        };
        draw_list.update_tail(db, scene, &mut gpu_mesh, Some(&mut upload_chunks));
        for (buffer, mut data) in written {
            list.write_buffer(&buffer, 0, bytemuck::cast_slice(&data))?;
            data.clear();
            pass.spare_instances.push(data);
        }
        for (buffer, first, data) in draw_list.moved_instances() {
            let at = first as u64 * std::mem::size_of::<InstanceData>() as u64;
            list.write_buffer(buffer, at, bytemuck::cast_slice(data))?;
        }
        for (buffer, bytes) in pass.morphs.writes.drain(..) {
            list.write_buffer(&buffer, 0, &bytes)?;
        }
        if let Some(e) = upload_failed {
            draw_list.invalidate(); // its records without a mesh are made again
            return Err(e);
        }
        pass.orders.refresh(draw_list, &default_mat, db.resolve_epoch());
        let mut lightmap_gpu = OwnLightmaps { device, list: &mut list, failed: None };
        pass.lightmaps.update(&mut lightmap_gpu, db, scene);
        if let Some(e) = lightmap_gpu.failed {
            return Err(e);
        }
        crate::tilemaps::resolve_tilemaps(db, scene);
        // That was the update of the render world (the draw list, terrains, poses, entities, lightmaps, tilemap
        // cells): the view reads the scene from here on, it does not change it (backlog A-7).
        let scene: &Scene = scene;
        lap("CPU.Items.Tail", &mut stage);
        frustum.cull(draw_list.bounds(), visible);
        lap("CPU.Items.Cull", &mut stage);
        let hidden = vp.hidden.filter(|h| !h.is_empty());
        let (streaming, height) = (textures.streaming.settings.is_some(), rt.height);
        // The renderers, then the entities (none in views of static objects, such as probe bakes).
        let order = draw_list.order();
        let tail = if vp.static_flags == 0 { draw_list.tail_slots() } else { 0..0 };
        let count = order.len() + tail.len();
        let slot_at = |i: usize| if i < order.len() { order[i] } else { (tail.start + i - order.len()) as u32 };
        // What the view draws of a run of the list (custom shaders are looked up after, in order: that needs `&mut`).
        let rank = &pass.orders.rank;
        let pick = |run: std::ops::Range<usize>| {
            let n = run.len();
            let mut p = Picked { draws: Vec::with_capacity(n), opaque: Vec::with_capacity(n), ..Default::default() };
            for slot in run.map(slot_at) {
                let r = &draw_list[slot as usize];
                if ((vp.culling_mask >> (r.layer & 31)) & 1) == 0
                    || hidden.is_some_and(|h| h.contains(&r.go))
                    || (r.static_flags & vp.static_flags) != vp.static_flags
                    || (!lod.hidden.is_empty() && lod.hidden.contains(&r.go))
                    || left_out.contains(&r.go)
                {
                    continue;
                }
                p.bounds.encapsulate(&r.bounds);
                let mat = r.mat.as_ref().unwrap_or(&default_mat);
                if visible[slot as usize] {
                    let dist = (r.world.translation() - vp.camera_pos).length();
                    if streaming {
                        p.cover.note(mat, &r.bounds, dist, vp, height);
                    }
                    let group = rank[slot as usize];
                    let item = Item { rec: p.draws.len(), mesh: r.gpu.id, mat, dist, shader: None, group };
                    if mat.blend_mode == 2 || Material::is_custom_shader(&mat.shader) {
                        p.other.push(item);
                    } else {
                        p.opaque.push(item);
                    }
                } else {
                    p.culled += r.instances.as_ref().map_or(1, |c| c.count as i32);
                    if !r.cast_shadows {
                        continue;
                    }
                }
                p.draws.push(Draw { r, slot, mat });
            }
            p
        };
        // Long lists in runs on the workers too: BigWorld's 20 000 records take 0.23-0.33 ms on one thread, 0.13-0.16
        // in 16 runs (and 0.06 more to join them); Meshes5k's 5 000 gain nothing.
        let jobs = zengine_platform::JobSystem::get();
        let at = parallel_items();
        let forced = at == 0;
        let runs = match count >= at {
            true => (jobs.worker_count() + 1).min(count / if forced { 1 } else { 1024 }).max(1),
            false => 1,
        };
        let picked: Vec<Picked<'_, B>> = if runs > 1 {
            let out: Vec<std::sync::Mutex<Picked<'_, B>>> = (0..runs).map(|_| Default::default()).collect();
            jobs.parallel_for(runs, |i| {
                let run = pick(count * i / runs..count * (i + 1) / runs);
                *out[i].lock().unwrap_or_else(|e| e.into_inner()) = run;
            });
            out.into_iter().map(|m| m.into_inner().unwrap_or_else(|e| e.into_inner())).collect()
        } else {
            vec![pick(0..count)]
        };
        lap("CPU.Items.Pick", &mut stage);
        let mut draws = Vec::with_capacity(picked.iter().map(|p| p.draws.len()).sum());
        let mut opaque = Vec::with_capacity(picked.iter().map(|p| p.opaque.len()).sum());
        let mut transparent = Vec::new();
        let (mut scene_bounds, mut cover) = (Aabb::default(), Cover::default());
        // The shader asset of each material with its own shader, looked up once per view.
        let mut shader_of: FastMap<usize, Option<Arc<ShaderAsset>>> = FastMap::default();
        let picked_one = picked.len() == 1;
        for mut p in picked {
            let first = draws.len();
            if picked_one {
                draws = p.draws;
            } else {
                draws.append(&mut p.draws);
            }
            scene_bounds.encapsulate(&p.bounds);
            stats.culled += p.culled;
            cover.merge(p.cover);
            if first != 0 {
                p.opaque.iter_mut().for_each(|it| it.rec += first);
            }
            if picked_one {
                opaque = p.opaque;
            } else {
                opaque.append(&mut p.opaque);
            }
            for mut item in p.other {
                item.rec += first;
                if Material::is_custom_shader(&item.mat.shader) {
                    let key = Arc::as_ptr(item.mat) as usize;
                    item.shader = shader_of.entry(key).or_insert_with(|| shaders.load(db, &item.mat.shader)).clone();
                }
                if item.mat.blend_mode == 2 || item.shader.as_ref().is_some_and(|s| s.transparent()) {
                    transparent.push(item)
                } else {
                    opaque.push(item)
                }
            }
        }
        // Forced runs (tests): a debug build checks them against one pass over the list.
        #[cfg(debug_assertions)]
        if runs > 1 && forced {
            let one = pick(0..count);
            assert!(one.draws.iter().map(|d| d.slot).eq(draws.iter().map(|d| d.slot)), "draws of the runs");
            let recs = |items: &mut dyn Iterator<Item = usize>| {
                let mut v: Vec<usize> = items.collect();
                v.sort_unstable();
                v
            };
            let (a, b) = (one.opaque.iter().chain(&one.other), opaque.iter().chain(&transparent));
            assert_eq!(recs(&mut a.map(|i| i.rec)), recs(&mut b.map(|i| i.rec)), "items of the runs");
        }
        lap("CPU.Items.Merge", &mut stage);
        frame::sort_items(&mut opaque, &mut transparent);
        lap("CPU.Items.Sort", &mut stage);
        cpu_track("CPU.Items", items_start);

        // ---- shadows: the directional light's cascades, then the local lights' slices
        let mut f = FrameCb::zeroed();
        let shadows = vp.shadows && !crate::program::no_shadow_maps();
        let do_shadow =
            shadows && lights.first().is_some_and(|l| l.light_type == 0 && l.shadows) && scene_bounds.is_valid();
        let cascades =
            if do_shadow { frame::cascades(vp, lights[0].dir.normalize(), &scene_bounds, &mut f) } else { Vec::new() };
        let mut local_vp = Vec::new();
        let mut slice_count = 0;
        if shadows && scene_bounds.is_valid() {
            let holders = pass.holders.entry(vp.gi_view).or_default();
            let chosen = frame::local_shadow_lights(&lights, &frustum, vp.camera_pos, holders);
            slice_count = frame::place_local_shadows(&pass.slices, &mut lights, &chosen);
            local_vp = vec![(Mat4::IDENTITY, None); slice_count];
            for (i, l) in lights.iter_mut().enumerate().filter(|(_, l)| l.slice >= 0) {
                let s = l.slice as usize;
                for (face, m) in frame::local_faces(l).into_iter().enumerate() {
                    local_vp[s + face] = (m, Some(i));
                    pass.slices[s + face] = l.id;
                }
            }
        }
        if !cascades.is_empty() && pass.cascades.is_none() {
            pass.cascades = Some(ShadowMap::new(device, SHADOW_SIZE, SHADOW_CASCADES)?);
        }
        if slice_count > 0 && pass.local.as_ref().is_none_or(|s| s.layers.len() < slice_count) {
            // The map grows with what views ask for: 16 slices are 64 MB.
            let layers = slice_count.next_power_of_two().clamp(16, LOCAL_SHADOW_SLICES);
            pass.local = Some(ShadowMap::new(device, LOCAL_SHADOW_SIZE, layers)?);
            pass.slices = [None; LOCAL_SHADOW_SLICES];
            pass.drawn_slices = [Default::default(); LOCAL_SHADOW_SLICES];
            for l in lights.iter().filter(|l| l.slice >= 0) {
                let s = l.slice as usize;
                pass.slices[s..s + frame::local_slices_of(l)].fill(l.id);
            }
        }

        // ---- lights and frame constants
        let st = &scene.settings;
        frame::view_constants(&mut f, vp, st);
        // The sky of automatic lighting, which also colours the sun.
        let mut sky_failed = None;
        let mut upload_sky = |image: &SkyImage| match sky_texture::<B>(device, image) {
            Ok(v) => v,
            Err(e) => {
                sky_failed = Some(e);
                None
            }
        };
        let atmosphere =
            environment::update_environment(&mut pass.auto_sky, &mut upload_sky, db, scene, vp, &mut lights, &mut f);
        if let Some(e) = sky_failed {
            return Err(e);
        }
        // Real-time probes see the sun as the view does. Both lists start with the directional lights.
        for (a, l) in all_lights.iter_mut().zip(&lights).take_while(|(_, l)| l.light_type == 0) {
            *a = l.clone();
        }
        // The own backends have the light buffer and grid (WebGPU too: its stages are not WebGL's); without compute
        // the light rows hold only the view-projections of the local shadow slices.
        let mut light_rows = frame::light_rows(&lights, do_shadow, !no_compute, slice_count * 4, &mut f);
        let directional = lights.iter().filter(|l| l.light_type == 0).count();
        let grid = !lights.is_empty() && !no_compute;
        let slices: Vec<Mat4> = local_vp.iter().map(|(m, _)| *m).collect();
        if grid {
            frame::light_grid(&lights, directional, &slices, &mut light_rows, &mut pass.grid, vp, &mut f);
        } else if no_compute {
            light_rows.clear();
            frame::shadow_rows(&slices, &mut light_rows, &mut f);
        }
        f.fog_color = cb::color(st.fog_color);
        f.fog_params = [if vp.fog { st.fog_mode as f32 } else { 0.0 }, st.fog_density, st.fog_start, st.fog_end];
        for a in &mut f.ambient[..3] {
            *a *= st.ambient_intensity;
        }
        let sky_tex = if st.sky_texture.is_empty() { None } else { db.load_texture(&st.sky_texture.clone()) };
        let sky = match &sky_tex {
            Some(t) => upload::<B>(device, textures, t)?.map(|(v, _)| v),
            None => None,
        }
        .or(atmosphere);
        f.sky_params = [if sky.is_some() { 1.0 } else { 0.0 }, st.sky_exposure, st.ambient_intensity, f.sky_params[3]];
        let draw_mode = if vp.wireframe { DrawMode::Wireframe } else { vp.draw_mode };
        f.debug_params[0] = draw_mode as i32 as f32;
        if let Some((history, _, _)) = &temporal_frame {
            f.debug_params[3] = (rt.width as f32 / history.size[2] as f32).log2();
        }
        f.time_params = time_params(vp.time);
        (f.probe_min, f.probe_max, f.probe_pos) = (probe_cb.probe_min, probe_cb.probe_max, probe_cb.probe_pos);
        (f.probe_params, f.probe_count) = (probe_cb.probe_params, probe_cb.probe_count);
        let reflections = reflection.array.as_ref().filter(|_| probe_cb.probe_count[0] > 0.0).map(|a| &a.view);
        // The ambient light of probes: baked ones, else those of automatic lighting.
        let mut probe_gpu = OwnProbes::<B> { device, list: &mut list, failed: None };
        let baked = gi::update_gi(&mut pass.baked, &mut probe_gpu, db, scene, vp, &mut f);
        if let Some(e) = probe_gpu.failed {
            return Err(e);
        }
        let probes = match baked {
            Some(baked) => Some(baked),
            // The cascades are compute kernels.
            None if no_compute => None,
            None => {
                let auto_sky = pass.auto_sky.as_ref();
                let (cascades, all) = (&mut pass.probes, &all_lights);
                cascades.update(device, &mut list, timers, draw_list, auto_sky, db, scene, vp, all, &mut f)?
            }
        };

        // Material constants and textures, once per material per view.
        let mut materials: FastMap<usize, MaterialBinds<B>> = FastMap::default();
        for it in opaque.iter().chain(&transparent) {
            let key = Arc::as_ptr(it.mat) as usize;
            if materials.contains_key(&key) {
                continue;
            }
            let mat = &it.mat;
            textures.streaming.hint = cover.hint(mat);
            let mut cb = frame::material_cb(mat);
            let mut views = Vec::new();
            let mut sampler = pass.linear;
            let mut tex = |r: &str| -> Result<Option<(View, View, Arc<Texture>)>, String> {
                if r.is_empty() {
                    return Ok(None);
                }
                let Some(t) = db.load_texture(r) else { return Ok(None) };
                Ok(upload::<B>(device, textures, &t)?.map(|(v, linear)| (v, linear, t)))
            };
            if let Some((v, _, t)) = tex(&mat.albedo_map)? {
                views.push((0, v));
                cb.misc[3] = 1.0;
                sampler = pass.by_texture.get(device, &t)?;
            }
            if let Some((_, v, _)) = tex(&mat.metallic_roughness_map)? {
                views.push((16, v));
                cb.misc5[0] = 1.0;
            }
            if let Some((_, v, _)) = tex(&mat.occlusion_map)? {
                views.push((17, v));
                cb.misc5[1] = 1.0;
            }
            if let Some((v, _, _)) = tex(&mat.emission_map)? {
                views.push((19, v));
                cb.misc5[2] = 1.0;
            }
            if let Some((_, v, _)) = tex(&mat.normal_map)? {
                views.push((2, v));
                cb.misc3[..2].copy_from_slice(&[1.0, mat.normal_scale]);
            }
            // Detail maps, read raw: the colour's 0.5 grey is neutral.
            if let Some((_, v, _)) = tex(&mat.detail_albedo_map)? {
                views.push((8, v));
                cb.misc5[3] = 1.0;
            }
            if let Some((_, v, _)) = tex(&mat.detail_normal_map)? {
                views.push((9, v));
                cb.misc3[2..].copy_from_slice(&[1.0, mat.detail_normal_scale]);
            }
            materials.insert(key, MaterialBinds { cb, views, sampler });
        }
        // Cutout casters drop the pixels their albedo's alpha drops, with the levels the visible objects ask for.
        textures.streaming.hint = StreamHint::Ignore;
        let mut cutouts = FastMap::default();
        if !cascades.is_empty() || slice_count > 0 {
            for d in draws.iter().filter(|d| d.r.cast_shadows && d.mat.blend_mode == 1) {
                let key = Arc::as_ptr(d.mat) as usize;
                if cutouts.contains_key(&key) {
                    continue;
                }
                // A shader that can be used has its own caster or the built-in one for solid objects.
                if Material::is_custom_shader(&d.mat.shader)
                    && let Some(s) = shader_of.entry(key).or_insert_with(|| shaders.load(db, &d.mat.shader))
                    && s.errors.is_empty()
                {
                    continue;
                }
                let mut cb = frame::material_cb(d.mat);
                let (mut albedo, mut sampler) = (None, pass.linear);
                if !d.mat.albedo_map.is_empty()
                    && let Some(t) = db.load_texture(&d.mat.albedo_map)
                    && let Some((v, _)) = upload::<B>(device, textures, &t)?
                {
                    albedo = Some(v);
                    cb.misc[3] = 1.0;
                    sampler = pass.by_texture.get(device, &t)?;
                }
                cutouts.insert(key, (cb, albedo, sampler));
            }
        }
        textures.streaming.hint = StreamHint::Full;

        // The quads of sprites and tilemaps, and what each run of them draws with.
        let sprites_start = std::time::Instant::now();
        let cam_fwd = Vec3::new(vp.view.m[0][2], vp.view.m[1][2], vp.view.m[2][2]);
        let order = crate::sprites::draw_2d_order(scene, vp.camera_pos, cam_fwd, vp);
        sprites.begin_view(db, order.len());
        let mut cookie_error = None;
        let lights_2d = if order.is_empty() {
            None
        } else {
            let cookie = |t: &Arc<Texture>| match upload::<B>(device, textures, t) {
                Ok(views) => views.map(|(view, _)| view),
                Err(e) => {
                    cookie_error = Some(e);
                    None
                }
            };
            lights2d::gather_lights2d(db, scene, vp, &frustum, sprites, cookie)
        };
        if let Some(e) = cookie_error {
            return Err(e);
        }
        let sprite_hidden = |scene: &Scene, go: ObjectId| {
            let layer = scene.get(go).map_or(0, |g| g.layer);
            ((vp.culling_mask >> (layer & 31)) & 1) == 0
                || hidden.is_some_and(|h| h.contains(&go))
                || (!lod.hidden.is_empty() && lod.hidden.contains(&go))
        };
        let mut lit = lights_2d.as_ref().map(|l| LitQuads::new(&l.no_self_shadow));
        sprites.gather(db, scene, vp, order, &frustum, sprite_hidden, lit.as_mut());
        let (lit_verts, lit_batches) = lit.map_or_else(Default::default, |l| (l.verts, l.batches));
        let mut lights_2d = lights_2d.filter(|_| !lit_verts.is_empty());
        let mut sprite_runs = Vec::with_capacity(sprites.batches.len());
        let mut lit_runs: Vec<LitRun<B>> = Vec::with_capacity(lit_batches.len());
        if let Some(l) = &mut lights_2d {
            for b in lit_batches {
                let view = match &b.tex {
                    Some(t) => upload::<B>(device, textures, t)?.map(|(view, _)| view),
                    None => None,
                };
                // Normal maps hold directions: read without the sRGB curve.
                let normal = match (!b.normal.is_empty()).then(|| db.load_texture(&b.normal)).flatten() {
                    Some(t) => upload::<B>(device, textures, &t)?.map(|(_, view)| view),
                    None => None,
                };
                let point = b.point || b.tex.as_ref().is_some_and(|t| t.filter_mode == 0);
                let sampler = if point { pass.point } else { pass.clamped };
                let event = capture.capturing.then(|| {
                    let name = b.tex.as_ref().map_or_else(|| "untextured".to_owned(), |t| t.name.clone());
                    crate::capture::sprite_event("Sprite (2D lights)", &name, b.count)
                });
                lit_runs.push(LitRun {
                    event,
                    view,
                    normal,
                    sampler,
                    count: b.count,
                    layer: b.layer,
                    caster: b.caster,
                });
            }
            if !l.rows.is_empty() {
                let n = l.rows.len() as u32;
                if pass.shadow_2d.as_ref().is_none_or(|(_, rows)| *rows < n) {
                    let rows = n.next_power_of_two().max(4);
                    let desc = TextureDesc::d2(SHADOW_BINS, rows, Format::Rg32Float, Usage::SAMPLED);
                    let texture = device.create_texture(&desc)?;
                    pass.shadow_2d = Some((View::own(Arc::new(device.create_view(&texture, &whole(&desc))?)), rows));
                }
                let view = pass.shadow_2d.as_ref().expect("made").0.clone();
                let target = view.as_own::<B>().expect("made here");
                list.write_texture_box(target, [0; 3], [SHADOW_BINS, n, 1], bytemuck::cast_slice(&l.rows.concat()))?;
                l.shadow = Some(view);
            }
        } else {
            for (tex, point, count) in sprites.batches.drain(..) {
                let view = match &tex {
                    Some(t) => upload::<B>(device, textures, t)?.map(|(view, _)| view),
                    None => None,
                };
                let point = point || tex.as_ref().is_some_and(|t| t.filter_mode == 0);
                let event = capture.capturing.then(|| {
                    let name = tex.as_ref().map_or_else(|| "untextured".to_owned(), |t| t.name.clone());
                    crate::capture::sprite_event("Particle/Sprite", &name, count)
                });
                sprite_runs.push((view, if point { pass.point } else { pass.clamped }, count, event));
            }
        }
        cpu_track("CPU.Sprites", sprites_start);

        // The instances of the particle systems (all in one stream) and what each system draws with.
        let particles_start = std::time::Instant::now();
        let mut particle_instances = std::mem::take(&mut pass.particle_instances);
        particle_instances.clear();
        let mut particle_runs = Vec::new();
        if vp.particles {
            for &id in scene.view::<ParticleSystem>() {
                let go = scene.component_owner(id).expect("live");
                if !scene.component(id).is_some_and(|e| e.enabled)
                    || !scene.active_in_hierarchy(go)
                    || sprite_hidden(scene, go)
                {
                    continue;
                }
                let sys = scene.get_as::<ParticleSystem>(id).expect("found");
                if sys.particles.is_empty() {
                    continue;
                }
                let first = particle_instances.len() as u32;
                frame::append_particles(sys, &scene.local_to_world(go), &mut particle_instances);
                let texture = if sys.texture.is_empty() { "builtin:Soft" } else { sys.texture.as_str() };
                let view = match db.load_texture(texture) {
                    Some(t) => upload::<B>(device, textures, &t)?.map(|(view, _)| view),
                    None => None,
                };
                let count = particle_instances.len() as u32 - first;
                let event = capture.capturing.then(|| {
                    let name = scene.get(go).map_or_else(String::new, |g| g.name.clone());
                    let shown = if sys.texture.is_empty() { "Soft (builtin)" } else { sys.texture.as_str() };
                    crate::capture::particles_event(&name, shown, sys.blend == 1, count as i32 * 6)
                });
                particle_runs.push((view, sys.blend == 1, first, count, event));
            }
        }
        // Visual effects (simulated by `update_effects`): what each draws with.
        let effect_runs = if vp.particles {
            let mesh_of = |m: &Arc<Mesh>| -> Result<Option<Arc<OwnMesh<B>>>, String> {
                if let Some(g) = meshes.get(m) {
                    return Ok(Some(g));
                }
                let Some(g) = upload_mesh::<B>(device, mesh_pool, &mut list, m)? else { return Ok(None) };
                let g = Arc::new(g);
                meshes.insert(m, g.clone());
                Ok(Some(g))
            };
            effects.runs(device, db, scene, vp, capture.capturing, textures, mesh_of, sprite_hidden)?
        } else {
            Vec::new()
        };
        cpu_track("CPU.Particles", particles_start);

        // ---- record
        super::effects::sort_runs(&mut list, &effect_runs)?;
        let shadows_start = std::time::Instant::now();
        let mut stage = shadows_start;
        customs_state.begin_view();
        let custom_black = customs_state.black(device)?;
        // Casters with their shaders' ShadowCaster passes, and those whose shaders cast nothing.
        let (mut own_casters, mut no_shadow) = (FastMap::default(), FastSet::default());
        if !cascades.is_empty() || slice_count > 0 {
            let mut context = custom::Context {
                device,
                db: &mut *db,
                shaders: &mut *shaders,
                errors: &mut *shader_errors,
                textures: &mut *textures,
                customs: &mut *customs_state,
                samplers: &mut pass.by_texture,
                linear: pass.linear,
                list: &mut list,
                virtual_textures: &mut *virtual_textures,
            };
            context.textures.streaming.hint = StreamHint::Ignore;
            for (i, d) in draws.iter().enumerate().filter(|(_, d)| d.r.cast_shadows) {
                if !Material::is_custom_shader(&d.mat.shader) {
                    continue;
                }
                let key = Arc::as_ptr(d.mat) as usize;
                let loaded = shader_of.entry(key).or_insert_with(|| context.shaders.load(context.db, &d.mat.shader));
                let Some(s) = loaded.clone().filter(|s| s.errors.is_empty()) else { continue };
                if !s.casts_shadows() {
                    no_shadow.insert(i as u32);
                    continue;
                }
                let Some((_, caster)) = s.shadow_caster().filter(|_| d.r.skin.is_none()) else {
                    continue;
                };
                let instanced = d.r.block.is_none() && caster.instancing;
                if let Some(run) = context.caster(&s, d.mat, d.r, instanced)? {
                    own_casters.insert(i as u32, (run, instanced));
                }
            }
        }
        let custom_samplers =
            CustomSamplers { linear: pass.linear, compare: pass.compare, point: pass.point, clamped: pass.clamped };
        let white = pass.white.as_own::<B>().expect("white");
        let shadows = ShadowContext::<B> {
            shadow: &pass.shadow,
            shadow_cutout: &pass.shadow_cutout,
            shadow_skinned: &pass.shadow_skinned,
            shadow_cutout_skinned: &pass.shadow_cutout_skinned,
            white: white.as_ref(),
            cutouts: &cutouts,
            custom_samplers,
            black: custom_black.as_own::<B>().ok_or("a texture of another renderer")?.as_ref(),
            time: vp.time,
        };
        let casters = (!cascades.is_empty() || slice_count > 0)
            .then(|| Casters::new(&draws, &cutouts, own_casters, &no_shadow, &pass.orders, draw_list.len()));
        lap("CPU.Shadows.Casters", &mut stage);
        // A slice drawn for the same light and casters as they are now is kept (the frame debugger records every pass).
        let mut kept = [false; LOCAL_SHADOW_SLICES];
        if let Some(casters) = casters.as_ref().filter(|_| slice_count > 0) {
            let keys = (!capture.capturing).then(|| CasterKeys::new(&draws, casters, draw_list.tail_version()));
            let mut reached = Vec::new();
            for l in lights.iter().filter(|l| l.slice >= 0) {
                let signature = keys.as_ref().and_then(|k| k.signature(l, &mut reached));
                for (slice, kept) in kept.iter_mut().enumerate().skip(l.slice as usize).take(frame::local_slices_of(l))
                {
                    let held = crate::renderer::LocalSlice {
                        light: l.id,
                        signature: signature.map_or(0, |h| h ^ slice as u64),
                    };
                    *kept = signature.is_some() && pass.drawn_slices[slice] == held;
                    pass.drawn_slices[slice] = held;
                }
            }
        }
        let views =
            cascades.iter().enumerate().map(|(c, m)| (m, &pass.cascades.as_ref().expect("made").layers[c], None));
        let local_views = local_vp.iter().enumerate().filter(|(s, _)| !kept[*s]).filter_map(|(s, (m, light))| {
            let l = &lights[(*light)?];
            Some((m, &pass.local.as_ref().expect("made").layers[s], Some((l.pos, l.range))))
        });
        let views: Vec<_> = views.chain(local_views).collect();
        lap("CPU.Shadows.Signatures", &mut stage);
        let mut seen_lists = Vec::with_capacity(views.len());
        if let Some(casters) = casters.as_ref().filter(|_| !views.is_empty()) {
            let (plain, cut, own) = casters.lists();
            let lists = [plain, cut, &own[..]];
            // The draws' bounds only for maps of local lights (cascades take every caster in their frustum).
            let reach = views.iter().any(|v| v.2.is_some());
            let bounds: Vec<Aabb> = draws.iter().filter(|_| reach).map(|d| d.r.bounds).collect();
            let frustum_bounds = draw_list.bounds();
            if capture.capturing {
                // In the frame debugger's order: map by map, every caster recorded as an event.
                let mut recorded = |c: &Caster| {
                    capture.record(|| {
                        let r = draws[c.draw as usize].r;
                        let name = scene.get(r.go).map_or_else(String::new, |g| g.name.clone());
                        let (triangles, vertices) = ((r.mesh.indices.len() / 3) as i32, r.mesh.vertices.len() as i32);
                        crate::capture::shadow_event(&name, &r.mesh.name, triangles, vertices)
                    })
                };
                for &(m, _, reach) in &views {
                    seen_lists.push(seen_casters(&lists, &bounds, frustum_bounds, visible, m, reach, &mut recorded));
                }
            } else {
                // Which casters each map sees is most of the CPU's part of drawing it: on the workers, every map at
                // once (Meshes5k has 52 maps a frame: 4 cascades and 8 point lights' cubes).
                let at: Vec<(Mat4, Option<(Vec3, f32)>)> = views.iter().map(|&(m, _, reach)| (*m, reach)).collect();
                let out: Vec<std::sync::Mutex<SeenCasters>> = at.iter().map(|_| Default::default()).collect();
                zengine_platform::JobSystem::get().parallel_for(at.len(), |i| {
                    SHADOW_VISIBLE.with_borrow_mut(|visible| {
                        let (m, reach) = &at[i];
                        let seen = seen_casters(&lists, &bounds, frustum_bounds, visible, m, *reach, &mut |_| true);
                        *out[i].lock().unwrap_or_else(|e| e.into_inner()) = seen;
                    })
                });
                seen_lists.extend(out.into_iter().map(|m| m.into_inner().unwrap_or_else(|e| e.into_inner())));
            }
        }
        lap("CPU.Shadows.Seen", &mut stage);
        for (&(m, target, reach), seen_casters) in views.iter().zip(&seen_lists) {
            let casters = casters.as_ref().expect("made");
            let seen = ShadowView { view_proj: m, target };
            let cull = &mut pass.cull;
            let span = timers.begin(&mut list, if reach.is_none() { "GPU.Shadows" } else { "GPU.Local shadows" });
            let context = (&shadows, &draws[..], casters, seen_casters);
            shadow_pass(&mut list, device, pipelines, context, draw_list, cull, &seen)?;
            timers.end(&mut list, span);
            stats.shadow_passes += 1;
        }
        lap("CPU.Shadows.Record", &mut stage);
        cpu_track("CPU.Shadows", shadows_start);
        let cells = if grid {
            let words: &[u8] = bytemuck::cast_slice(&pass.grid.words);
            if pass.cells.as_ref().is_none_or(|c| c.size() < words.len() as u64) {
                let size = (words.len() as u64).next_power_of_two().max(4096);
                pass.cells = Some(device.create_buffer(size, BufferUsage::READ)?);
            }
            let cells = pass.cells.as_ref().expect("made");
            list.write_buffer(cells, 0, words)?;
            Some((cells, BufferRange { offset: 0, size: words.len() as u64, stride: 4 }))
        } else {
            None
        };
        // With post-processing the scene is drawn into an HDR image (and the g-buffer of reflections and global
        // illumination, which also needs the indirect light apart and what bounced light multiplies).
        let post_on = (vp.post.enabled || temporal) && !capture.stop_before_post(capture_view);
        let shaded = draw_mode == DrawMode::Shaded;
        // The overdraw view adds up every object alone, without culling them on the GPU.
        let overdraw = draw_mode == DrawMode::Overdraw;
        let gi_on = post_on && shaded && vp.post.ssrtgi;
        let (hdr, gbuffer, gi_targets) = match post.as_mut().filter(|_| post_on) {
            Some(p) => {
                let (hdr, g, gi) = p.targets(device, rt, shaded && vp.post.ssr, gi_on)?;
                if vp.keep_color {
                    p.copy_in(&mut list, device, pipelines, rt, &hdr)?;
                }
                (Some(hdr), g, gi)
            }
            None => (None, None, None),
        };
        let main_format = if post_on { HDR_FORMAT } else { COLOR_SRGB };
        let target = hdr.as_ref().unwrap_or(&color);
        // The target is sRGB, so the clear colour is linear: convert from authored sRGB.
        let lin = |c: f32| c.max(0.0).powf(2.2);
        let cc = vp.clear_color;
        if !vp.keep_color {
            list.clear(target, [lin(cc.r), lin(cc.g), lin(cc.b), 1.0]);
        }
        for g in gbuffer.iter().chain(gi_targets.iter().flatten()) {
            list.clear(g, [0.0; 4]);
        }
        if !vp.keep_depth {
            list.clear_depth(&depth, 1.0, 0);
        }
        // Occlusion culling of this camera's main pass: when the frustum leaves enough triangles.
        let triangles: u64 = opaque
            .iter()
            .chain(&transparent)
            .map(|it| {
                let r = draws[it.rec].r;
                (r.gpu.indices / 3) as u64 * r.instances.as_ref().map_or(1, |c| c.count as u64)
            })
            .sum();
        let capturing = capture.capturing;
        let mut occluding = if vp.occlusion_culling
            && draw_mode == DrawMode::Shaded
            && !capturing
            && triangles >= occlusion.min_triangles
        {
            let draws = opaque.len() + transparent.len();
            Some(occlusion.begin(device, &mut list, vp.history, rt, draws, draw_list.len())?)
        } else {
            None
        };
        // The opaque objects from this one on are drawn after the culling, in their order and without it.
        let unculled_item = match occluding {
            Some(_) => crate::renderer::occlusion::unculled_from(opaque.iter().map(|i| i.shader.as_deref())),
            None => usize::MAX,
        };
        // Big entity batches: their instances culled on the GPU for this view (after the shadow maps, which use the same
        // buffers), a batch once; with occlusion culling, by its kernels.
        let mut culled: SmallVec<[(u32, instance_cull::Culled<B>); 4]> = SmallVec::new();
        for (i, it) in opaque.iter().enumerate().filter(|_| !overdraw) {
            let r = draws[it.rec].r;
            if let Some(c) = r.instances.as_ref().filter(|_| !capturing && instance_cull::on_gpu(r))
                && !culled.iter().any(|x| x.0 == c.batch)
            {
                let buffers = match occluding.as_mut().filter(|_| i < unculled_item) {
                    Some(v) => v.batch(device, &mut list, &mut pass.cull, r, r.gpu.indices, &view_proj)?,
                    None => pass.cull.cull(&mut list, device, r, r.gpu.indices, &view_proj)?,
                };
                culled.push((c.batch, buffers));
            }
        }
        // Instanced runs: consecutive opaque items with the same mesh, material, tint and shadow
        // receiving, none skinned, fading between LOD levels or lightmapped. Transparent ones one at a time, back to
        // front.
        let lightmaps = &pass.lightmaps;
        let same = |a: &Item, b: &Item| {
            let (ra, rb) = (draws[a.rec].r, draws[b.rec].r);
            match (&ra.instances, &rb.instances) {
                (Some(x), Some(y)) => return !capturing && x.batch == y.batch, // chunks of one batch: its runs
                (None, None) => {}
                _ => return false,
            }
            !capturing
                && custom_material::share_run(a, b, ra, rb)
                && ra.gpu.id == rb.gpu.id
                && ra.skin.is_none()
                && rb.skin.is_none()
                && Arc::ptr_eq(a.mat, b.mat)
                && ra.receive_shadows == rb.receive_shadows
                && ra.tint == rb.tint
                && !lod.fade.contains_key(&ra.go)
                && !lod.fade.contains_key(&rb.go)
                && !lightmaps.is_lightmapped(ra.go)
                && !lightmaps.is_lightmapped(rb.go)
        };
        let opaque_runs: Vec<&[Item]> =
            if overdraw { opaque.chunks(1).collect() } else { opaque.chunk_by(same).collect() };
        // The run that starts at `unculled_item` (shaders that end the culling are never in the middle of one).
        let unculled = opaque_runs
            .iter()
            .scan(0, |start, run| {
                *start += run.len();
                Some(*start - run.len())
            })
            .position(|start| start == unculled_item)
            .unwrap_or(usize::MAX);
        let runs: Vec<(&[Item], bool)> = opaque_runs
            .into_iter()
            .map(|run| (run, false))
            .chain(transparent.chunks(1).map(|run| (run, true)))
            .collect();
        // Objects baked with lightmaps: shaded, one at a time (each has its own lightmap rectangle), with
        // their lightmap meshes.
        let mut lightmap_gpu = OwnLightmaps::<B> { device, list: &mut list, failed: None };
        let mut lightmapped: Vec<Option<Lightmapped<OwnLightmapMesh<B>>>> = runs
            .iter()
            .map(|&(run, _)| {
                let r = draws[run[0].rec].r;
                let single =
                    run.len() == 1 && r.instances.is_none() && r.skin.is_none() && draw_mode == DrawMode::Shaded;
                single.then(|| pass.lightmaps.lightmap_of(&mut lightmap_gpu, db, r.go, &r.mesh)).flatten()
            })
            .collect();
        if let Some(e) = lightmap_gpu.failed {
            return Err(e);
        }
        // Runs with their own shaders: not in the views of geometry (there the built-in path draws them, as it does
        // shaders that cannot be used and skinned renderers with shaders that do not skin).
        let main_targets = custom::MainTargets {
            color: main_format,
            gbuffer: gbuffer.as_ref().map(|_| GBUFFER_FORMAT),
            gi: gi_on,
            grab: (
                if post_on { Format::Rgba16Float } else { Format::Rgba8UnormSrgb },
                target.desc().width,
                target.desc().height,
            ),
        };
        let mut custom_context = custom::Context {
            device,
            db,
            shaders,
            errors: shader_errors,
            textures,
            customs: customs_state,
            samplers: &mut pass.by_texture,
            linear: pass.linear,
            list: &mut list,
            virtual_textures: &mut *virtual_textures,
        };
        let customs: Vec<Option<custom::CustomRun<B>>> = runs
            .iter()
            .zip(&lightmapped)
            .map(|(&(run, _), lightmap)| {
                let (it, r) = (&run[0], draws[run[0].rec].r);
                match it.shader.as_ref().filter(|_| !overdraw && draw_mode != DrawMode::Wireframe) {
                    Some(s) => {
                        let lightmap = lightmap.as_ref().map(|lm| lm.scale_offset);
                        custom_context.textures.streaming.hint = cover.hint(it.mat);
                        custom_context.run(&main_targets, s, it.mat, r, run.len() > 1, lightmap)
                    }
                    None => Ok(None),
                }
            })
            .collect::<Result<_, String>>()?;
        custom_context.textures.streaming.hint = StreamHint::Full;
        for (lightmap, custom) in lightmapped.iter_mut().zip(&customs) {
            if custom.as_ref().is_some_and(|c| !c.lightmap) {
                *lightmap = None;
            }
        }
        // Instanced runs of built-in materials whose meshes lie in the pool: drawn from its page, so that neighbouring
        // runs of a material go by one multi-draw ([`PooledRuns`], backlog G-3).
        let multi = multi_draw_casters() && !capturing && !overdraw;
        let pooled: Vec<bool> = (runs.iter().zip(&lightmapped).zip(&customs))
            .map(|((&(run, transparent), lightmap), custom)| {
                let r = draws[run[0].rec].r;
                multi
                    && !transparent
                    && run.len() > 1
                    && r.instances.is_none()
                    && r.skin.is_none()
                    && lightmap.is_none()
                    && custom.is_none()
                    && r.gpu.page != NO_PAGE
            })
            .collect();
        let batch_of = |run: &[Item]| {
            let batch = draws[run[0].rec].r.instances.as_ref().map(|c| c.batch);
            culled.iter().find(|c| Some(c.0) == batch).map(|c| &c.1)
        };
        // What culling makes of each run (none without it), and its kernels before the first part of the pass.
        let plans: Vec<Culling> = match occluding.as_mut() {
            Some(v) => runs
                .iter()
                .zip(&lightmapped)
                .zip(&customs)
                .enumerate()
                .map(|(k, ((&(run, transparent), lightmap), custom))| {
                    let r = draws[run[0].rec].r;
                    if batch_of(run).is_some() {
                        return Culling::Plain; // drawn from the batch's buffers
                    }
                    // Not culled: what comes after a shader that ends the culling, and shaders whose order or depth
                    // states matter.
                    if (!transparent && k >= unculled)
                        || custom.as_ref().is_some_and(|c| !c.shader.occludable(transparent))
                    {
                        return Culling::Plain;
                    }
                    let gather = &mut v.gather;
                    if r.instances.is_some() {
                        let chunks = run.iter().map(|it| {
                            let d = &draws[it.rec];
                            let count = d.r.instances.as_ref().expect("a chunk").count;
                            gather.add_object(d.slot as usize, d.r, count, r.gpu.indices, false).map(|i| i.0)
                        });
                        return Culling::Chunks(chunks.collect());
                    }
                    let recs = run.iter().map(|it| (draws[it.rec].slot as usize, draws[it.rec].r));
                    let indices = lightmap.as_ref().map_or(r.gpu.indices, |lm| lm.mesh.mesh.indices);
                    let geometry = if pooled[k] { (r.gpu.first_index, r.gpu.first_vertex as i32) } else { (0, 0) };
                    match gather.add_run(recs, indices, geometry, transparent) {
                        Some((offset, step, stream)) => Culling::Indirect(offset, step, stream),
                        None => Culling::Plain,
                    }
                })
                .collect(),
            None => Vec::new(),
        };
        let span = timers.begin(&mut list, "GPU.Occlusion");
        let split = match occluding.as_mut() {
            Some(v) => occlusion.early(v, &mut list, &view_proj)?,
            None => false,
        };
        timers.end(&mut list, span);
        list.bind_for_draws();
        let set_targets = |list: &mut B::CommandList| match (&gbuffer, &gi_targets) {
            (Some(g), Some([indirect, diffuse])) => list.set_targets(&[target, g, indirect, diffuse], Some(&depth)),
            (Some(g), None) => list.set_targets(&[target, g], Some(&depth)),
            _ => list.set_targets(&[target], Some(&depth)),
        };
        set_targets(&mut list);
        let main_span = timers.begin(&mut list, "GPU.Main");
        // Every draw of a pass with the g-buffer has its second target, masked unless the draw writes it.
        let g_format = gbuffer.as_ref().map(|_| GBUFFER_FORMAT);
        list.set_constants(0, bytemuck::bytes_of(&f))?;
        debug_assert!(light_rows.len() <= light_clusters::LIGHT_ROWS_MAX);
        light_rows.resize(light_clusters::LIGHT_ROWS_MAX, [0.0; 4]);
        list.set_constants(7, bytemuck::cast_slice(&light_rows))?;
        let cascade_map = pass.cascades.as_ref().filter(|_| do_shadow).map(|m| &m.array);
        let local_map = pass.local.as_ref().filter(|_| slice_count > 0).map(|m| &m.array);
        let sky = sky.as_ref().map(|v| v.as_own::<B>().ok_or("a texture of another renderer")).transpose()?;
        if vp.use_skybox && !vp.keep_color && capture.record(|| crate::capture::sky_event(sky.is_some())) {
            // A fullscreen triangle at the far plane, under everything.
            let mut key = PipelineKey::with_id(pass.sky.id, VertexKind::None, Some(main_format), Some(DEPTH_FORMAT));
            (key.gbuffer, key.gbuffer_gi) = (g_format, gi_on);
            key.depth_mode = DepthMode::Off;
            key.cull = rhi::Cull::None;
            list.set_pipeline(pipelines.get(device, &pass.sky, &key)?);
            let mut binds: [OwnBind<'_, B>; 4] = [Bind::None; 4];
            if let Some(v) = sky {
                binds[3] = Bind::Texture(v);
            }
            list.set_resources(&binds)?;
            list.set_samplers(&[pass.linear])?;
            list.draw(3, 1);
        }
        let (single, inst, lit, skinned) = if gi_on {
            (&pass.mesh_gi, &pass.mesh_inst_gi, &pass.mesh_lm_gi, &pass.skinned_gi)
        } else if gbuffer.is_some() {
            (&pass.mesh_g, &pass.mesh_inst_g, &pass.mesh_lm_g, &pass.skinned_g)
        } else {
            (&pass.mesh, &pass.mesh_inst, &pass.mesh_lm, &pass.skinned)
        };
        let scene_views = SceneViews::<B> {
            sky: sky.map(|v| &**v),
            reflections,
            probes: probes.as_deref(),
            cascades: cascade_map,
            local: local_map,
            cells: cells.as_ref().map(|(buffer, range)| (*buffer, *range)),
        };
        let (mut instances, mut chunk_runs): (Vec<InstanceData>, Vec<(usize, u32, u32)>) = (Vec::new(), Vec::new());
        // The runs of a part of the pass (see `Part`), with the view's culling; with `overlay`, `these` instead, as the
        // dark edges of the shaded wireframe view (without culling, lightmaps or statistics).
        let opaque_snapshot = temporal_frame.as_ref().map(|(h, _, _)| h.opaque.clone());
        let mut grabbed: Vec<String> = Vec::new();
        let mut draw_runs = |list: &mut B::CommandList,
                             timers: &mut super::timers::Timers<B>,
                             capture: &mut Capture,
                             part: Part,
                             view: Option<&ViewCulling<B>>,
                             these: &[(&[Item], bool)],
                             overlay: bool| {
            let counted = *stats;
            // The draws come sorted by material: its state is bound when it changes, a mesh's buffers when that does.
            let (mut bound_mat, mut bound_mesh) = (None, None);
            let (mut section, mut started) = (timers.begin(list, "GPU.Opaque"), std::time::Instant::now());
            let mut blending = false;
            let mut waiting: Option<PooledRuns<'_, B>> = None;
            for (k, &(run, transparent_pass)) in these.iter().enumerate() {
                if (transparent_pass || k >= unculled) && part == Part::Early {
                    break;
                }
                if transparent_pass && let Some(w) = waiting.take() {
                    w.draw(list)?;
                }
                if transparent_pass && !blending {
                    if let Some(snapshot) = &opaque_snapshot {
                        list.copy_texture(target, snapshot);
                        set_targets(list);
                    }
                    blending = true;
                    timers.end(list, section);
                    section = timers.begin(list, "GPU.Transparent");
                    cpu_track("CPU.Opaque", started);
                    started = std::time::Instant::now();
                }
                if capture.capturing {
                    // Frame debugger only: every object is a run of its own while capturing.
                    let r = draws[run[0].rec].r;
                    let name = scene.get(r.go).map_or_else(String::new, |g| g.name.clone());
                    let fading = lod.fade.get(&r.go).is_some_and(|f| f.0 < 0.999);
                    let shader = run[0].shader.as_deref();
                    let skinned = r.skin.is_some();
                    let ev = frame::object_event(
                        &name,
                        &r.mesh,
                        run[0].mat,
                        shader,
                        skinned,
                        fading,
                        transparent_pass,
                        overlay,
                        overdraw,
                        draw_mode,
                    );
                    if !capture.record(|| ev) {
                        continue;
                    }
                }
                // The second part of a split pass: what the culling lets through, then what it does not touch.
                let late = part == Part::Late && !transparent_pass && k < unculled;
                let chunked = draws[run[0].rec].r.instances.is_some();
                let batch = batch_of(run).filter(|_| !overlay);
                // Chunks after a shader that ends the culling are drawn as without it.
                let plan = plans.get(k).filter(|_| !overlay && (!chunked || batch.is_some() || k < unculled));
                let custom = customs.get(k).and_then(Option::as_ref).filter(|_| !overlay);
                let (it, instanced) = (&run[0], run.len() > 1 || chunked);
                let d = &draws[it.rec];
                let lightmap = if overlay { None } else { lightmapped[k].as_ref() };
                let r = d.r;
                let tris = (r.gpu.indices / 3) as i32;
                let mesh: &OwnMesh<B> = lightmap.map_or(&*r.gpu, |lm| &lm.mesh.mesh);
                // A custom shader's passes are draws of their own.
                let passes = custom.map_or(1, |c| c.material.passes.len() as i32);
                // The statistics count a run once (opaque ones before the culling decides).
                if !late && plan.is_some() {
                    let counts = run.iter().map(|it| draws[it.rec].r.instances.as_ref().map_or(1, |c| c.count as i32));
                    let (calls, objects) = if batch.is_some() {
                        (1, counts.sum())
                    } else if chunked {
                        (run.len() as i32, counts.sum())
                    } else {
                        (1, run.len() as i32)
                    };
                    stats.draw_calls += calls * passes;
                    stats.objects += objects;
                    stats.triangles += tris * objects * passes;
                }
                let drawn = match (plan, batch) {
                    (_, Some(_)) | (None, _) => true,
                    (Some(Culling::Plain), _) => !late,
                    (Some(Culling::Indirect(_, step, _)), _) => late || *step != Step::Late,
                    (Some(Culling::Chunks(c)), _) => c.iter().any(|i| i.is_some() == late),
                };
                if !drawn {
                    continue;
                }
                // A pooled run joins the ones waiting when it shares their state; else they are drawn first.
                let pool = !overlay
                    && pooled.get(k).copied().unwrap_or(false)
                    && matches!(plan, None | Some(Culling::Plain | Culling::Indirect(_, Step::Both, true)));
                let pool_object =
                    frame::object_cb(true, &r.world, &r.normal, r.tint, (1.0, false), r.receive_shadows, None);
                let pool_args = match plan {
                    Some(Culling::Indirect(offset, Step::Both, true)) => {
                        Some((view.expect("culling on"), if late { offset + RECORD } else { *offset }))
                    }
                    _ => None,
                };
                let pool_key = (Arc::as_ptr(it.mat) as usize, Arc::as_ptr(&mesh.vb) as usize);
                if let Some(w) = waiting.take() {
                    if pool && w.joins(pool_key, &pool_object, pool_args) {
                        waiting = Some(w);
                    } else {
                        w.draw(list)?;
                        bound_mesh = None;
                    }
                }
                if let Some(w) = waiting.as_mut() {
                    w.add(mesh, run.iter().map(|it| draws[it.rec].r), pool_args.is_some());
                    if plan.is_none() {
                        stats.draw_calls += 1;
                        stats.objects += run.len() as i32;
                        stats.triangles += tris * run.len() as i32;
                    }
                    continue;
                }
                if let Some(c) = custom {
                    list.set_constants(1, bytemuck::bytes_of(&c.object))?;
                    let props = c.props.as_deref().unwrap_or(&c.material.props);
                    list.set_constants(2, bytemuck::cast_slice(props))?;
                    let textures = c.textures.as_ref().unwrap_or(&c.material.textures);
                    let black = custom_black.as_own::<B>().ok_or("a texture of another renderer")?;
                    let (mut binds, mut samplers) = custom_binds::<B>(&custom_samplers, black, textures)?;
                    scene_views.bind(&mut binds);
                    for (i, grab) in c.material.grab_views.iter().enumerate() {
                        let reg = crate::shader::GRAB_REGISTER as usize + i;
                        binds[reg] = Bind::Texture(grab);
                        samplers[reg] = pass.clamped;
                    }
                    if let Some(lm) = lightmap {
                        binds[24] = Bind::Texture(lm.atlas.as_own::<B>().ok_or("a texture of another renderer")?);
                        list.set_vertex_buffer(1, &lm.mesh.uv2, 0);
                    }
                    list.set_samplers(&samplers)?;
                    list.set_resources(&binds)?;
                    if let Some(feedback) = &c.material.feedback {
                        super::virtual_textures::bind_feedback::<B>(list, feedback)?;
                    }
                    // A skinned renderer's own vertices (blend shapes, deformer), joints and weights, bone palette.
                    let pose = r.skin.as_ref();
                    let (vb, offset) = pose.map_or((&*mesh.vb, mesh.vb_offset()), |p| p.vertices(mesh));
                    list.set_vertex_buffer(0, vb, offset);
                    list.set_index_buffer(&mesh.ib, mesh.ib_offset(), true);
                    if let Some(pose) = pose {
                        list.set_vertex_buffer(1, mesh.skin.as_ref().ok_or("a skinned mesh without skin data")?, 0);
                        list.set_constants(4, bytemuck::cast_slice(&pose.palette))?;
                    }
                    let n = run.len() as u32;
                    let mut indirect = None;
                    if let Some(Culling::Indirect(offset, step, stream)) = plan {
                        let view = view.expect("culling on");
                        indirect = Some((view, if late && *step == Step::Both { offset + RECORD } else { *offset }));
                        if *stream {
                            list.set_vertex_buffer(1, view.output(), 0);
                        }
                    }
                    if instanced && !matches!(plan, Some(Culling::Indirect(_, _, true))) {
                        instances.clear();
                        instances.extend(run.iter().map(|it| {
                            let r = draws[it.rec].r;
                            InstanceData::new(&r.world, Some(&r.normal))
                        }));
                        list.set_vertex_data(1, bytemuck::cast_slice(&instances))?;
                    }
                    for (k, p) in c.material.passes.iter().enumerate() {
                        // The view so far is copied before this pass (named grabs: for the first object only).
                        let mut copied = false;
                        for grab in c.material.grabs.iter().filter(|g| g.before == k) {
                            if grab.each || !grabbed.contains(&grab.name) {
                                grabbed.push(grab.name.clone());
                                list.copy_texture(target, &grab.texture);
                                copied = true;
                            }
                        }
                        if copied {
                            set_targets(list);
                            list.set_resources(&binds)?;
                        }
                        list.set_pipeline(pipelines.get(device, &p.program.program, &p.key)?);
                        list.set_stencil_reference(p.stencil);
                        match indirect {
                            Some((view, offset)) => list.draw_indexed_indirect(view.args(), offset),
                            None => list.draw_indexed(mesh.indices, n, 0, 0, 0),
                        }
                    }
                    if plan.is_none() {
                        stats.draw_calls += passes;
                        stats.objects += n as i32;
                        stats.triangles += tris * n as i32 * passes;
                    }
                    (bound_mat, bound_mesh) = (None, None);
                    continue;
                }
                let mat_key = Arc::as_ptr(it.mat) as usize;
                // Between single and instanced draws of one material only the pipeline changes; a lightmapped draw
                // binds its lightmap too.
                let rebind =
                    lightmap.is_some() || bound_mat.is_none_or(|(m, t, _)| (m, t) != (mat_key, transparent_pass));
                let pose = r.skin.as_ref().filter(|_| lightmap.is_none());
                let kind = if lightmap.is_some() {
                    2
                } else if pose.is_some() {
                    3
                } else {
                    instanced as u8
                };
                if bound_mat != Some((mat_key, transparent_pass, kind)) {
                    bound_mat = Some((mat_key, transparent_pass, kind));
                    let (program, vertex) = match kind {
                        3 => (skinned, VertexKind::Skinned),
                        2 => (lit, VertexKind::MeshLightmapped),
                        1 => (inst, VertexKind::MeshInstanced),
                        _ => (single, VertexKind::Mesh),
                    };
                    let mut key = PipelineKey::with_id(program.id, vertex, Some(main_format), Some(DEPTH_FORMAT));
                    (key.gbuffer, key.gbuffer_gi) = (g_format, gi_on);
                    key.cull = if it.mat.double_sided { rhi::Cull::None } else { rhi::Cull::Back };
                    if overdraw {
                        key.blend = Blend::Additive;
                        key.depth_mode = DepthMode::Off;
                        key.cull = rhi::Cull::None;
                    } else if overlay {
                        key.wireframe = true;
                        key.depth_mode = DepthMode::Test;
                        key.depth_bias = -200;
                        key.slope_bias_milli = -1000;
                    } else {
                        if transparent_pass {
                            key.blend = Blend::Alpha;
                            key.depth_mode = DepthMode::Test; // depth test, no depth write
                        }
                        key.wireframe = draw_mode == DrawMode::Wireframe;
                    }
                    list.set_pipeline(pipelines.get(device, program, &key)?);
                }
                if rebind {
                    let mb = &materials[&mat_key];
                    list.set_constants(2, bytemuck::bytes_of(&mb.cb))?;
                    let [clamped, compare, point] = [pass.clamped, pass.compare, pass.point];
                    list.set_samplers(&[mb.sampler, compare, point, clamped])?;
                    let mut binds: [OwnBind<'_, B>; MESH_SRVS] = [Bind::None; MESH_SRVS];
                    for reg in [0, 16, 17, 19] {
                        binds[reg] = Bind::Texture(white);
                    }
                    for (reg, v) in &mb.views {
                        binds[*reg] = Bind::Texture(v.as_own::<B>().ok_or("a texture of another renderer")?);
                    }
                    scene_views.bind(&mut binds);
                    if let Some(lm) = lightmap {
                        binds[24] = Bind::Texture(lm.atlas.as_own::<B>().ok_or("a texture of another renderer")?);
                    }
                    list.set_resources(&binds)?;
                }
                let (fade, invert) =
                    if instanced { (1.0, false) } else { lod.fade.get(&r.go).copied().unwrap_or((1.0, false)) };
                let st = lightmap.map(|lm| lm.scale_offset);
                let o = frame::object_cb(instanced, &r.world, &r.normal, r.tint, (fade, invert), r.receive_shadows, st);
                list.set_constants(1, bytemuck::bytes_of(&o))?;
                if pool {
                    // The first of pooled runs: its state is bound, its draw waits for the next runs.
                    let mut w = PooledRuns::new(pool_key, pool_object, mesh, pool_args);
                    w.add(mesh, run.iter().map(|it| draws[it.rec].r), pool_args.is_some());
                    waiting = Some(w);
                    bound_mesh = None;
                    if plan.is_none() {
                        stats.draw_calls += 1;
                        stats.objects += run.len() as i32;
                        stats.triangles += tris * run.len() as i32;
                    }
                    continue;
                }
                // Morphed vertices are the renderer's own: the next draw binds the mesh's again.
                let morphed = pose.is_some_and(|p| p.vertices.is_some());
                if bound_mesh != Some(mesh.id) || morphed {
                    bound_mesh = if morphed { None } else { Some(mesh.id) };
                    let (vb, offset) = pose.map_or((&*mesh.vb, mesh.vb_offset()), |p| p.vertices(mesh));
                    list.set_vertex_buffer(0, vb, offset);
                    list.set_index_buffer(&mesh.ib, mesh.ib_offset(), true);
                }
                if let Some(lm) = lightmap {
                    list.set_vertex_buffer(1, &lm.mesh.uv2, 0);
                }
                if let Some(pose) = pose {
                    // Vertices skinned into world space: the bone palette and the joints and weights.
                    list.set_vertex_buffer(1, mesh.skin.as_ref().ok_or("a skinned mesh without skin data")?, 0);
                    list.set_constants(4, bytemuck::cast_slice(&pose.palette))?;
                }
                if let Some((visible, args)) = batch {
                    // A big batch: all its instances, culled on the GPU (with occlusion culling, a record per part).
                    list.set_vertex_buffer(1, visible, 0);
                    list.draw_indexed_indirect(args, if late { RECORD } else { 0 });
                    if plan.is_none() {
                        let count: i32 = run
                            .iter()
                            .filter_map(|it| draws[it.rec].r.instances.as_ref())
                            .map(|c| c.count as i32)
                            .sum();
                        stats.draw_calls += 1;
                        stats.objects += count;
                        stats.triangles += tris * count;
                    }
                    continue;
                }
                match plan {
                    None if chunked => {
                        // Instance chunks: the runs of their batch's buffer.
                        draw_list.chunk_runs(run.iter().map(|it| draws[it.rec].slot as usize), &mut chunk_runs);
                        for &(rec, first, count) in &chunk_runs {
                            let buffer = &draw_list[rec].instances.as_ref().expect("chunk").buffer;
                            list.set_vertex_buffer(
                                1,
                                buffer,
                                first as u64 * std::mem::size_of::<InstanceData>() as u64,
                            );
                            list.draw_indexed(mesh.indices, count, 0, 0, 0);
                            stats.draw_calls += 1;
                            stats.objects += count as i32;
                            stats.triangles += tris * count as i32;
                        }
                    }
                    Some(Culling::Chunks(chunks)) => {
                        // Each chunk on its own: plainly when seen lately, else as the culling decides.
                        for (it, indirect) in run.iter().zip(chunks).filter(|c| c.1.is_some() == late) {
                            let c = draws[it.rec].r.instances.as_ref().expect("a chunk");
                            list.set_vertex_buffer(
                                1,
                                &c.buffer,
                                c.first as u64 * std::mem::size_of::<InstanceData>() as u64,
                            );
                            match (indirect, view) {
                                (Some(offset), Some(view)) => list.draw_indexed_indirect(view.args(), *offset),
                                _ => list.draw_indexed(mesh.indices, c.count, 0, 0, 0),
                            }
                        }
                    }
                    Some(Culling::Indirect(offset, step, stream)) => {
                        let view = view.expect("culling on");
                        if *stream {
                            list.set_vertex_buffer(1, view.output(), 0);
                        }
                        let offset = if late && *step == Step::Both { offset + RECORD } else { *offset };
                        list.draw_indexed_indirect(view.args(), offset);
                    }
                    _ => {
                        if instanced {
                            instances.clear();
                            instances.extend(run.iter().map(|it| {
                                let r = draws[it.rec].r;
                                InstanceData::new(&r.world, Some(&r.normal))
                            }));
                            list.set_vertex_data(1, bytemuck::cast_slice(&instances))?;
                        }
                        let n = run.len() as i32;
                        list.draw_indexed(mesh.indices, n as u32, 0, 0, 0);
                        if plan.is_none() {
                            stats.draw_calls += 1;
                            stats.objects += n;
                            stats.triangles += tris * n;
                        }
                    }
                }
            }
            if let Some(w) = waiting.take() {
                w.draw(list)?;
            }
            timers.end(list, section);
            cpu_track(if blending { "CPU.Transparent" } else { "CPU.Opaque" }, started);
            if overlay {
                *stats = counted;
            }
            Ok::<_, String>(())
        };
        if split {
            // Occlusion culling: first what was seen last frame, then what its depth does not hide.
            draw_runs(&mut list, timers, capture, Part::Early, occluding.as_ref(), &runs, false)?;
            let v = occluding.as_mut().expect("culling on");
            let span = timers.begin(&mut list, "GPU.Occlusion");
            occlusion.late(v, &mut list, device, &depth_sampled, &view_proj)?;
            timers.end(&mut list, span);
            set_targets(&mut list);
            draw_runs(&mut list, timers, capture, Part::Late, occluding.as_ref(), &runs, false)?;
        } else {
            draw_runs(&mut list, timers, capture, Part::All, occluding.as_ref(), &runs, false)?;
        }
        if draw_mode == DrawMode::ShadedWireframe {
            // Dark edges over the shaded result: the opaque objects one at a time, with the overlay's frame block.
            let mut edges = f;
            edges.debug_params[0] = 9.0;
            list.set_constants(0, bytemuck::bytes_of(&edges))?;
            let each: Vec<(&[Item], bool)> = opaque.chunks(1).map(|run| (run, false)).collect();
            draw_runs(&mut list, timers, capture, Part::All, None, &each, true)?;
            list.set_constants(0, bytemuck::bytes_of(&f))?;
        }
        if transparent.is_empty()
            && let Some(snapshot) = &opaque_snapshot
        {
            list.copy_texture(target, snapshot);
            set_targets(&mut list);
        }
        let record_start = std::time::Instant::now();
        // Sprites and tilemaps by batches, alpha blended, depth tested but not written: with the sprite program under
        // 2D lights, as plain quads without.
        if let Some(l) = &lights_2d {
            list.set_vertex_data(0, bytemuck::cast_slice(&lit_verts))?;
            let mut key =
                PipelineKey::with_id(pass.lit_sprite.id, VertexKind::Sprite, Some(main_format), Some(DEPTH_FORMAT));
            (key.gbuffer, key.gbuffer_gi) = (g_format, gi_on);
            key.cull = rhi::Cull::None;
            key.depth_mode = DepthMode::Test;
            key.blend = Blend::Alpha;
            list.set_pipeline(pipelines.get(device, &pass.lit_sprite, &key)?);
            list.set_constants(5, bytemuck::bytes_of(&l.cb))?;
            const ALBEDO: usize = 0;
            const NORMAL: usize = 2;
            const SHADOW: usize = 27;
            const COOKIES: usize = 28;
            let foreign = "a texture of another renderer";
            let mut first = 0;
            for run in &lit_runs {
                if let Some(e) = &run.event
                    && !capture.record(|| e.clone())
                {
                    continue;
                }
                let mut o = ObjectCb::zeroed();
                o.tint = [run.layer, run.caster, if run.normal.is_some() { 1.0 } else { 0.0 }, 0.0];
                list.set_constants(1, bytemuck::bytes_of(&o))?;
                let mut binds: [OwnBind<'_, B>; COOKIES + 4] = [Bind::None; COOKIES + 4];
                binds[ALBEDO] = Bind::Texture(run.view.as_ref().map_or(Some(white), View::as_own::<B>).ok_or(foreign)?);
                if let Some(n) = &run.normal {
                    binds[NORMAL] = Bind::Texture(n.as_own::<B>().ok_or(foreign)?);
                }
                if let Some(s) = &l.shadow {
                    binds[SHADOW] = Bind::Texture(s.as_own::<B>().ok_or(foreign)?);
                }
                for (i, c) in l.cookies.iter().enumerate() {
                    if let Some(c) = c {
                        binds[COOKIES + i] = Bind::Texture(c.as_own::<B>().ok_or(foreign)?);
                    }
                }
                list.set_resources(&binds)?;
                // The shader's sampler is `s2`.
                list.set_samplers(&[run.sampler; 3])?;
                list.draw_from(run.count, 1, first, 0);
                stats.draw_calls += 1;
                first += run.count;
            }
        } else if !sprites.verts.is_empty() {
            list.set_vertex_data(0, bytemuck::cast_slice(&sprites.verts))?;
            let mut key =
                PipelineKey::with_id(pass.sprite.id, VertexKind::Particle, Some(main_format), Some(DEPTH_FORMAT));
            (key.gbuffer, key.gbuffer_gi) = (g_format, gi_on);
            key.cull = rhi::Cull::None;
            key.depth_mode = DepthMode::Test;
            key.blend = Blend::Alpha;
            list.set_pipeline(pipelines.get(device, &pass.sprite, &key)?);
            let mut first = 0;
            for (view, sampler, count, event) in &sprite_runs {
                if let Some(e) = event
                    && !capture.record(|| e.clone())
                {
                    continue;
                }
                let view =
                    view.as_ref().map_or(Some(white), View::as_own::<B>).ok_or("a texture of another renderer")?;
                list.set_resources(&[Bind::Texture(view)])?;
                // The shader's sampler is `s2`.
                list.set_samplers(&[*sampler; 3])?;
                list.draw_from(*count, 1, first, 0);
                stats.draw_calls += 1;
                first += count;
            }
        }
        // Particle systems: a billboard per instance, depth tested but not written.
        if !particle_runs.is_empty() {
            list.set_constants(6, bytemuck::bytes_of(&frame::billboard_cb(vp)))?;
            list.set_vertex_data(0, bytemuck::cast_slice(&particle_instances))?;
            list.set_samplers(&[pass.clamped; 3])?;
            for (view, additive, first, count, event) in &particle_runs {
                if let Some(e) = event
                    && !capture.record(|| e.clone())
                {
                    continue;
                }
                let mut key = PipelineKey::with_id(
                    pass.billboard.id,
                    VertexKind::ParticleInstance,
                    Some(main_format),
                    Some(DEPTH_FORMAT),
                );
                (key.gbuffer, key.gbuffer_gi) = (g_format, gi_on);
                key.cull = rhi::Cull::None;
                key.depth_mode = DepthMode::Test;
                key.blend = if *additive { Blend::Additive } else { Blend::Alpha };
                list.set_pipeline(pipelines.get(device, &pass.billboard, &key)?);
                let view =
                    view.as_ref().map_or(Some(white), View::as_own::<B>).ok_or("a texture of another renderer")?;
                list.set_resources(&[Bind::Texture(view)])?;
                list.draw_from(6, *count, 0, *first);
                stats.draw_calls += 1;
            }
        }
        pass.particle_instances = particle_instances;
        // Visual effects, after the particle systems: quads from the particle buffer, or a mesh per particle.
        for run in &effect_runs {
            if let Some(e) = &run.event
                && !capture.record(|| e.clone())
            {
                continue;
            }
            let (program, vertex) = match &run.mesh {
                Some(_) => (&run.programs.draw_mesh, VertexKind::Mesh),
                None => (&run.programs.draw, VertexKind::None),
            };
            let mut key = PipelineKey::with_id(program.id, vertex, Some(main_format), Some(DEPTH_FORMAT));
            (key.gbuffer, key.gbuffer_gi) = (g_format, gi_on);
            key.cull = if run.mesh.is_some() { rhi::Cull::Back } else { rhi::Cull::None };
            (key.blend, key.depth_mode) = crate::renderer::effects::effect_states(&run.programs.asset);
            list.set_pipeline(pipelines.get(device, program, &key)?);
            list.set_constants(6, bytemuck::bytes_of(&run.cb))?;
            let mut binds: [OwnBind<'_, B>; 8] = [Bind::None; 8];
            binds[5] = Bind::Buffer(&run.buffer, super::effects::particle_range(run.capacity));
            let view =
                run.view.as_ref().map_or(Some(white), View::as_own::<B>).ok_or("a texture of another renderer")?;
            binds[6] = Bind::Texture(view);
            if let Some((sort, entries)) = &run.sort {
                binds[7] = Bind::Buffer(sort, super::effects::sort_range(*entries));
            }
            list.set_resources(&binds)?;
            // The effect's sampler is `s6`.
            list.set_samplers(&[pass.clamped; 7])?;
            match &run.mesh {
                Some(m) => {
                    list.set_vertex_buffer(0, &m.vb, m.vb_offset());
                    list.set_index_buffer(&m.ib, m.ib_offset(), true);
                    list.draw_indexed(m.indices, run.capacity, 0, 0, 0);
                }
                None => list.draw_from(run.capacity * 6, 1, 0, 0),
            }
            stats.draw_calls += 1;
        }
        cpu_track("CPU.Record", record_start);
        let lines_start = std::time::Instant::now();
        // Gizmos and debug lines, alpha blended: those with depth testing, then those over everything.
        let mut draw_lines = |list: &mut B::CommandList,
                              pipelines: &mut B::PipelineCache,
                              capture: &mut Capture,
                              line_format: Format,
                              g_formats: (Option<Format>, bool)|
         -> Result<(), String> {
            if vp.draw_debug_lines
                && !lines.is_empty()
                && capture.record(|| crate::capture::lines_event((lines.depth.len() + lines.overlay.len()) as i32))
            {
                let depth_count = lines.join();
                let all = &lines.depth;
                list.set_vertex_data(0, bytemuck::cast_slice(all))?;
                let all_count = all.len() as u32;
                for (first, count, depth) in
                    [(0, depth_count, DepthMode::Test), (depth_count, all_count - depth_count, DepthMode::Off)]
                {
                    if count == 0 {
                        continue;
                    }
                    let mut key =
                        PipelineKey::with_id(pass.line.id, VertexKind::Line, Some(line_format), Some(DEPTH_FORMAT));
                    (key.gbuffer, key.gbuffer_gi) = g_formats;
                    key.topology = rhi::Topology::LineList;
                    key.cull = rhi::Cull::None;
                    key.blend = Blend::Alpha;
                    key.depth_mode = depth;
                    list.set_pipeline(pipelines.get(device, &pass.line, &key)?);
                    list.draw_from(count, 1, first, 0);
                }
            }
            lines.after_view(vp.draw_debug_lines);
            Ok(())
        };
        if temporal_frame.is_none() {
            draw_lines(&mut list, pipelines, capture, main_format, (g_format, gi_on))?;
        }
        if vp.particles {
            // Depth collisions of visual effects use what this view saw.
            effects.depth = Some((rt.depth_view.clone(), view_proj, rt.width, rt.height));
        }
        timers.end(&mut list, main_span);
        cpu_track("CPU.Lines", lines_start);
        let mut keep_post = true;
        if vp.post.enabled {
            // What the view asks for, not what this frame ran: a frame debugger stop before this event turns them off.
            let lit = draw_mode == DrawMode::Shaded;
            let names = || frame::post_effect_names(&vp.post, lit, lit && vp.post.ssrtgi, vp.post.ssr);
            let index = capture.next_index();
            keep_post = capture.record(|| crate::capture::post_event(&names()));
            if capture.capturing {
                capture.posts[capture_view] = index;
            }
        }
        let post_start = std::time::Instant::now();
        let span = (hdr.is_some() || vp.antialiasing != Antialiasing::Off)
            .then(|| timers.begin(&mut list, "GPU.PostProcess"))
            .flatten();
        if keep_post && let (Some(p), Some(hdr)) = (post.as_mut(), &hdr) {
            let gi = gi_targets.as_ref().map(|[indirect, diffuse]| super::post::GiInputs::<B> {
                indirect: indirect.as_ref(),
                diffuse: diffuse.as_ref(),
                frame: &f,
                probes: probes.as_deref(),
            });
            if let Some((history, dst, original)) = temporal_frame.take() {
                let programs = temporal_programs.as_ref().expect("temporal pipelines");
                let original_vp = original.view * original.proj;
                let mut cb = motion(
                    &mut list,
                    device,
                    pipelines,
                    programs,
                    history,
                    scene,
                    &draws,
                    &opaque,
                    &f,
                    original_vp,
                    &depth,
                    &depth_sampled,
                    pass.clamped,
                )?;
                let corrected = match gbuffer.as_deref().zip(gi.as_ref()) {
                    Some((g, inputs)) => {
                        Some(p.global_illumination(&mut list, device, pipelines, vp, rt, hdr, g, inputs)?)
                    }
                    None => None,
                };
                let output = history.resolve(
                    &mut list,
                    programs,
                    corrected.as_deref().unwrap_or(hdr),
                    hdr,
                    &depth_sampled,
                    &original.proj,
                )?;
                let full = dst.srgb_view.as_own::<B>().cloned().ok_or("invalid temporal target")?;
                let full_depth = dst.depth_target.as_own::<B>().cloned().ok_or("invalid depth target")?;
                cb.v[0] = history.jitter[0] / rt.width as f32;
                cb.v[1] = history.jitter[1] / rt.height as f32;
                list.set_targets(&[], Some(&full_depth));
                let mut key = PipelineKey::with_id(programs.depth.id, VertexKind::None, None, Some(DEPTH_FORMAT));
                key.depth_mode = DepthMode::AlwaysWrite;
                key.depth_only_fragment = true;
                key.cull = rhi::Cull::None;
                list.set_pipeline(pipelines.get(device, &programs.depth, &key)?);
                list.set_resources(&[Bind::None, Bind::None, Bind::Texture(&depth_sampled)])?;
                list.set_constants(3, bytemuck::bytes_of(&cb))?;
                list.draw(3, 1);
                dst.prev_view_proj = history.prev_vp;
                dst.has_prev = history.frame > 1;
                history.prev_vp = original_vp;
                if original.post.enabled {
                    let mut post_view = original.clone();
                    if gi.is_some() {
                        post_view.post.ssao = false;
                    }
                    p.run(
                        &mut list,
                        device,
                        pipelines,
                        &post_view,
                        dst,
                        &output,
                        gbuffer.as_deref(),
                        None,
                        [cb.v[0], cb.v[1]],
                    )?;
                } else {
                    let mut fs = super::post::Fullscreen::<B> { device, pipelines, sampler: pass.clamped };
                    fs.pass(&mut list, &programs.copy, &full, COLOR_SRGB, &cb, &[Some(&output)])?;
                }
                list.set_targets(&[&full], Some(&full_depth));
                let mut stable = f;
                stable.view_proj = crate::cb::mat(&original_vp);
                list.set_constants(0, bytemuck::bytes_of(&stable))?;
                draw_lines(&mut list, pipelines, capture, COLOR_SRGB, (None, false))?;
            } else {
                p.run(&mut list, device, pipelines, vp, rt, hdr, gbuffer.as_deref(), gi.as_ref(), [0.0; 2])?;
            }
        }
        // A temporal frame is already smooth; temporal anti-aliasing that could not run falls back to SMAA.
        if !temporal {
            match vp.antialiasing {
                Antialiasing::Off => {}
                Antialiasing::Fxaa => post.as_mut().expect("made").fxaa(&mut list, device, pipelines, rt)?,
                Antialiasing::Smaa | Antialiasing::Taa { .. } => {
                    post.as_mut().expect("made").smaa(&mut list, device, pipelines, rt)?
                }
            }
        }
        timers.end(&mut list, span);
        cpu_track("CPU.PostProcess", post_start);
        let submit_start = std::time::Instant::now();
        timers.resolve(&mut list);
        let fence = device.submit(list)?;
        timers.submitted(fence);
        cpu_track("CPU.Submit", submit_start);
        if let Some(v) = occluding {
            v.end(rt, fence);
        }
        rt.prev_view_proj = view_proj;
        rt.has_prev = true;
        if vp.history != 0 {
            if pass.history.len() > 256 {
                pass.history.clear(); // ids of cameras that are gone
            }
            pass.history.insert(vp.history, view_proj);
        }
        Ok(())
    }
}

/// Depth supplies camera motion. Replay only meshes whose vertices moved against the final opaque depth,
/// including the original instances of GPU-culled chunks and the previous pose of each skinned mesh.
#[allow(clippy::too_many_arguments)]
fn motion<B: OwnBackend>(
    list: &mut B::CommandList,
    device: &B::Device,
    pipelines: &mut B::PipelineCache,
    shaders: &super::temporal::Programs<B>,
    h: &mut super::temporal::History<B>,
    scene: &Scene,
    draws: &[Draw<'_, B>],
    opaque: &[Item],
    frame: &FrameCb,
    vp: Mat4,
    depth: &B::View,
    sampled: &B::View,
    sampler: B::Sampler,
) -> Result<crate::cb::PostCb, String> {
    let mut cb = crate::cb::PostCb::zeroed();
    let jittered = Mat4 { m: bytemuck::cast(frame.view_proj) };
    cb.inv_view_proj = crate::cb::mat(&jittered.inverse());
    cb.view_proj = crate::cb::mat(&vp);
    cb.prev_view_proj = crate::cb::mat(&h.prev_vp);
    cb.v[36..38].copy_from_slice(&[h.size[0] as f32, h.size[1] as f32]);
    let mut fs = super::post::Fullscreen::<B> { device, pipelines, sampler };
    fs.pass(list, &shaders.camera, &h.motion, HDR_FORMAT, &cb, &[None, None, Some(sampled)])?;
    list.set_targets(&[&h.motion], Some(depth));
    list.set_constants(0, bytemuck::bytes_of(frame))?;
    let mut current = FastMap::default();
    let mut data: Vec<[[f32; 4]; 6]> = Vec::new();
    let instance = |now: &Mat4, last: &Mat4| {
        let a = now.transposed().m;
        let b = last.transposed().m;
        [a[0], a[1], a[2], b[0], b[1], b[2]]
    };
    for item in opaque {
        let draw = &draws[item.rec];
        let r = draw.r;
        let mesh = &r.gpu;
        let id = (r.go, if r.go == 0 { draw.slot } else { 0 });
        let old = h.objects.get(&id).filter(|entry| entry.0 == mesh.id);
        data.clear();
        let skin = if let Some(chunk) = &r.instances {
            let batch = &scene.instances()[chunk.source].matrices;
            // New batches, or the same with this chunk moved since the last frame.
            let moved = h.batch_version != scene.instances_version()
                || (scene.instance_stamps(chunk.source).get(chunk.first as usize / zengine_scene::INSTANCE_CHUNK))
                    .is_some_and(|&s| s > h.batch_moved);
            if moved && let Some(last) = h.batches.get(chunk.source).filter(|b| b.len() == batch.len()) {
                let range = chunk.first as usize..(chunk.first + chunk.count) as usize;
                for (a, b) in batch[range.clone()].iter().zip(&last[range]) {
                    if a != b {
                        data.push(instance(a, b));
                    }
                }
            }
            None
        } else {
            current.insert(id, (mesh.id, r.world, r.skin.as_ref().map(|p| p.palette.clone())));
            if let Some(pose) = &r.skin {
                // Changed weights or deformer offsets alone leave no motion (backlog, debts).
                old.and_then(|v| v.2.as_ref())
                    .filter(|p| p.len() == pose.palette.len() && ***p != *pose.palette)
                    .map(|p| (pose, p))
            } else {
                if let Some((_, previous, _)) = old
                    && *previous != r.world
                {
                    data.push(instance(&r.world, previous));
                }
                None
            }
        };
        let mut vertices = (&*mesh.vb, mesh.vb_offset());
        let (program, vertex, count) = if let Some((now, old)) = skin {
            vertices = now.vertices(mesh);
            list.set_constants(4, bytemuck::cast_slice(&now.palette))?;
            list.set_constants(6, bytemuck::cast_slice(old))?;
            list.set_vertex_buffer(1, mesh.skin.as_ref().expect("skinned mesh"), 0);
            (&shaders.skin, VertexKind::MotionSkinned, 1)
        } else if !data.is_empty() {
            list.set_vertex_data(1, bytemuck::cast_slice(&data))?;
            (&shaders.rigid, VertexKind::MotionInstanced, data.len() as u32)
        } else {
            continue;
        };
        let mut key = PipelineKey::with_id(program.id, vertex, Some(HDR_FORMAT), Some(DEPTH_FORMAT));
        key.depth_mode = DepthMode::Compare(Compare::Equal, false);
        if draw.mat.double_sided {
            key.cull = rhi::Cull::None;
        }
        list.set_pipeline(pipelines.get(device, program, &key)?);
        list.set_vertex_buffer(0, vertices.0, vertices.1);
        list.set_index_buffer(&mesh.ib, mesh.ib_offset(), true);
        list.draw_indexed(mesh.indices, count, 0, 0, 0);
    }
    h.objects = current;
    if h.batch_version != scene.instances_version() {
        h.batches = scene.instances().iter().map(|b| b.matrices.clone()).collect();
        h.batch_version = scene.instances_version();
    } else if h.batch_moved != scene.instances_moved() {
        // Only the moved chunks.
        const CHUNK: usize = zengine_scene::INSTANCE_CHUNK;
        for (k, (b, last)) in scene.instances().iter().zip(&mut h.batches).enumerate() {
            if last.len() == b.matrices.len() {
                for (c, _) in scene.instance_stamps(k).iter().enumerate().filter(|(_, s)| **s > h.batch_moved) {
                    let range = c * CHUNK..((c + 1) * CHUNK).min(last.len());
                    last[range.clone()].copy_from_slice(&b.matrices[range]);
                }
            }
        }
    }
    h.batch_moved = scene.instances_moved();
    Ok(cb)
}

/// A shadow map's view: what it sees and where it draws.
struct ShadowView<'a, B: OwnBackend> {
    view_proj: &'a Mat4,
    target: &'a B::View,
}

/// The shadow programs and casters of a view, and which of those it sees ([`seen_casters`]).
type ShadowInputs<'a, B> = (&'a ShadowContext<'a, B>, &'a [Draw<'a, B>], &'a Casters<B>, &'a SeenCasters);

thread_local! {
    /// The frustum's answer per draw-list slot, for [`seen_casters`] on each worker.
    static SHADOW_VISIBLE: std::cell::RefCell<Vec<bool>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// The casters a shadow map sees: indices into the plain, cutout and own lists of [`Casters`].
#[derive(Default)]
struct SeenCasters {
    plain: Vec<u32>,
    cut: Vec<u32>,
    own: Vec<u32>,
}

/// Which of the casters (`lists`: [`Casters::lists`]) the map of `view_proj` sees: the frustum culls the draw list's
/// `frustum_bounds` four at a time into `visible`; with `reach`, only casters whose `bounds` (by draw) touch that
/// sphere. `recorded` answers whether a caster is drawn (the frame debugger's limit).
fn seen_casters(
    lists: &[&[Caster]; 3],
    bounds: &[Aabb],
    frustum_bounds: &AabbSoa,
    visible: &mut Vec<bool>,
    view_proj: &Mat4,
    reach: Option<(Vec3, f32)>,
    recorded: &mut dyn FnMut(&Caster) -> bool,
) -> SeenCasters {
    Frustum::from_view_proj(view_proj).cull(frustum_bounds, visible);
    let visible = &*visible;
    let casts = |c: &Caster| {
        visible[c.slot as usize]
            && reach.is_none_or(|(p, r)| {
                let b = &bounds[c.draw as usize];
                !b.is_valid() || (clamp_point(p, b) - p).length() <= r
            })
    };
    let mut seen = |list: &[Caster]| -> Vec<u32> {
        let it = list.iter().enumerate().filter(|(_, c)| casts(c) && recorded(c));
        it.map(|(i, _)| i as u32).collect()
    };
    SeenCasters { plain: seen(lists[0]), cut: seen(lists[1]), own: seen(lists[2]) }
}

/// Neighbouring instanced runs of the main pass with one material and object state whose meshes lie in one page of the
/// mesh pool (backlog G-3): the page bound once, the runs drawn by one multi-draw, from instances of the list's
/// own or, with occlusion culling, from the view's arguments (the runs' records follow each other, two per draw).
struct PooledRuns<'a, B: OwnBackend> {
    /// Material and page.
    key: (usize, usize),
    object: ObjectCb,
    page: &'a OwnMesh<B>,
    /// The view and the first run's record (the others follow it).
    args: Option<(&'a ViewCulling<B>, u64)>,
    runs: u32,
    commands: Vec<rhi::DrawIndexed>,
    instances: Vec<InstanceData>,
}

impl<'a, B: OwnBackend> PooledRuns<'a, B> {
    fn new(
        key: (usize, usize),
        object: ObjectCb,
        page: &'a OwnMesh<B>,
        args: Option<(&'a ViewCulling<B>, u64)>,
    ) -> Self {
        PooledRuns { key, object, page, args, runs: 0, commands: Vec::new(), instances: Vec::new() }
    }

    /// Whether a run of material and page `key`, `object` constants and arguments `args` is drawn with these.
    fn joins(&self, key: (usize, usize), object: &ObjectCb, args: Option<(&ViewCulling<B>, u64)>) -> bool {
        let next = match (self.args, args) {
            (Some((v, first)), Some((w, at))) => std::ptr::eq(v, w) && at == first + self.runs as u64 * 2 * RECORD,
            (None, None) => true,
            _ => false,
        };
        next && key == self.key && bytemuck::bytes_of(object) == bytemuck::bytes_of(&self.object)
    }

    /// A run of `mesh` (in the page) and its records: its instances and command, or (`indirect`) only counted.
    fn add<'r>(&mut self, mesh: &OwnMesh<B>, recs: impl Iterator<Item = &'r Rec<OwnDraws<B>>>, indirect: bool) {
        self.runs += 1;
        if indirect {
            return;
        }
        let first_instance = self.instances.len() as u32;
        self.instances.extend(recs.map(|r| InstanceData::new(&r.world, Some(&r.normal))));
        self.commands.push(rhi::DrawIndexed {
            indices: mesh.indices,
            instances: self.instances.len() as u32 - first_instance,
            first_index: mesh.first_index,
            base_vertex: mesh.first_vertex as i32,
            first_instance,
        });
    }

    fn draw(self, list: &mut B::CommandList) -> Result<(), String> {
        list.set_vertex_buffer(0, &self.page.vb, 0);
        list.set_index_buffer(&self.page.ib, 0, true);
        match self.args {
            Some((view, first)) => {
                list.set_vertex_buffer(1, view.output(), 0);
                list.draw_indexed_indirect_multi(view.args(), first, self.runs, 2 * RECORD as u32);
            }
            None => {
                list.set_vertex_data(1, bytemuck::cast_slice(&self.instances))?;
                list.draw_indexed_multi(&self.commands)?;
            }
        }
        Ok(())
    }
}

/// Whether the plain shadow casters of meshes in the pool are drawn by multi-draws (backlog G-3); `ZENGINE_MDI=0`
/// draws them a mesh at a time, as before (A/B measurements).
fn multi_draw_casters() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("ZENGINE_MDI").map_or(true, |v| v != "0"))
}

/// The depth of the `casters` among `draws` that `view` sees (`seen`): one instanced draw per mesh, cutout casters
/// per material and alpha. Big entity batches the map sees enough of are culled on the GPU.
fn shadow_pass<B: OwnBackend>(
    list: &mut B::CommandList,
    device: &B::Device,
    pipelines: &mut B::PipelineCache,
    (cx, draws, casters, seen): ShadowInputs<'_, B>,
    draw_list: &DrawList<B>,
    cull: &mut InstanceCull<B>,
    view: &ShadowView<'_, B>,
) -> Result<(), String> {
    list.clear_depth(view.target, 1.0, 0);
    list.set_targets(&[], Some(view.target));
    let mut frame = FrameCb::zeroed();
    frame.view_proj = cb::mat(view.view_proj);
    frame.time_params = time_params(cx.time);
    list.set_constants(0, bytemuck::bytes_of(&frame))?;
    let key_of = |program: &Program, vertex: VertexKind, two_sided: bool| {
        let mut key = PipelineKey::with_id(program.id, vertex, None, Some(SHADOW_FORMAT));
        key.depth_bias = SHADOW_BIAS;
        key.slope_bias_milli = SHADOW_SLOPE_BIAS_MILLI;
        key.depth_only_fragment = true;
        if two_sided {
            key.cull = rhi::Cull::None;
        }
        key
    };
    // Runs of one mesh (and sidedness) drawn instanced; chunks of entity batches from their batch's buffer; skinned
    // casters one at a time with their bone palettes (`programs`: for meshes, for skinned ones). With `multi`, the
    // plain runs of meshes in the pool go together: a multi-draw per sidedness and page.
    let (mut instances, mut chunk_runs): (Vec<InstanceData>, Vec<(usize, u32, u32)>) = (Vec::new(), Vec::new());
    let mut commands: Vec<rhi::DrawIndexed> = Vec::new();
    let mut draw_runs = |list: &mut B::CommandList, programs: [&Program; 2], run: &[&Caster], multi: bool| {
        let key = |c: &&Caster| (c.mesh, c.two_sided, c.chunk, c.skin);
        let mut pooled: Vec<(bool, u32, &[&Caster])> = Vec::new();
        for same in run.chunk_by(|a, b| key(a) == key(b)) {
            let (mesh, two_sided) = (&draws[same[0].draw as usize].r.gpu, same[0].two_sided);
            if multi && !same[0].skin && !same[0].chunk && mesh.page != NO_PAGE {
                pooled.push((two_sided, mesh.page, same));
                continue;
            }
            if same[0].skin {
                let program = programs[1];
                list.set_pipeline(pipelines.get(device, program, &key_of(program, VertexKind::Skinned, two_sided))?);
                list.set_vertex_buffer(1, mesh.skin.as_ref().ok_or("a skinned mesh without skin data")?, 0);
                list.set_index_buffer(&mesh.ib, mesh.ib_offset(), true);
                for c in same {
                    let pose = draws[c.draw as usize].r.skin.as_ref().ok_or("a skinned caster without bones")?;
                    let (vb, offset) = pose.vertices(mesh);
                    list.set_vertex_buffer(0, vb, offset);
                    list.set_constants(4, bytemuck::cast_slice(&pose.palette))?;
                    list.draw_indexed(mesh.indices, 1, 0, 0, 0);
                }
                continue;
            }
            let program = programs[0];
            // Big batches: all their instances culled on the GPU (before the pipeline of the draws), a draw each.
            let big = if same[0].chunk {
                instance_cull::big_in_view(draw_list, same.iter().map(|c| c.slot as usize))
            } else {
                SmallVec::new()
            };
            let mut culled: SmallVec<[_; 4]> = SmallVec::new();
            for &(_, slot) in &big {
                culled.push(cull.cull(list, device, &draw_list[slot], mesh.indices, view.view_proj)?);
            }
            list.set_pipeline(pipelines.get(
                device,
                program,
                &key_of(program, VertexKind::MeshInstanced, two_sided),
            )?);
            list.set_vertex_buffer(0, &mesh.vb, mesh.vb_offset());
            list.set_index_buffer(&mesh.ib, mesh.ib_offset(), true);
            for (visible, args) in &culled {
                list.set_vertex_buffer(1, visible, 0);
                list.draw_indexed_indirect(args, 0);
            }
            if same[0].chunk {
                let small = |c: &&&Caster| {
                    let batch = draw_list[c.slot as usize].instances.as_ref().map(|r| r.batch);
                    !big.iter().any(|b| Some(b.0) == batch)
                };
                draw_list.chunk_runs(same.iter().filter(small).map(|c| c.slot as usize), &mut chunk_runs);
                for &(rec, first, count) in &chunk_runs {
                    let buffer = &draw_list[rec].instances.as_ref().expect("chunk").buffer;
                    list.set_vertex_buffer(1, buffer, first as u64 * std::mem::size_of::<InstanceData>() as u64);
                    list.draw_indexed(mesh.indices, count, 0, 0, 0);
                }
                continue;
            }
            instances.clear();
            instances.extend(same.iter().map(|c| InstanceData::new(&draws[c.draw as usize].r.world, None)));
            list.set_vertex_data(1, bytemuck::cast_slice(&instances))?;
            list.draw_indexed(mesh.indices, same.len() as u32, 0, 0, 0);
        }
        // The pooled runs: one page bound, the instances of all runs in one stream, a command per run.
        pooled.sort_by_key(|&(two_sided, page, _)| (two_sided, page));
        let program = programs[0];
        for group in pooled.chunk_by(|a, b| (a.0, a.1) == (b.0, b.1)) {
            let (two_sided, page) = (group[0].0, &draws[group[0].2[0].draw as usize].r.gpu);
            list.set_pipeline(pipelines.get(
                device,
                program,
                &key_of(program, VertexKind::MeshInstanced, two_sided),
            )?);
            list.set_vertex_buffer(0, &page.vb, 0);
            list.set_index_buffer(&page.ib, 0, true);
            instances.clear();
            commands.clear();
            for &(_, _, same) in group {
                let mesh = &draws[same[0].draw as usize].r.gpu;
                commands.push(rhi::DrawIndexed {
                    indices: mesh.indices,
                    instances: same.len() as u32,
                    first_index: mesh.first_index,
                    base_vertex: mesh.first_vertex as i32,
                    first_instance: instances.len() as u32,
                });
                instances.extend(same.iter().map(|c| InstanceData::new(&draws[c.draw as usize].r.world, None)));
            }
            list.set_vertex_data(1, bytemuck::cast_slice(&instances))?;
            list.draw_indexed_multi(&commands)?;
        }
        Ok::<(), String>(())
    };
    let plain: Vec<&Caster> = seen.plain.iter().map(|&i| &casters.plain[i as usize]).collect();
    draw_runs(list, [cx.shadow, cx.shadow_skinned], &plain, multi_draw_casters())?;
    // Cutout casters per material and alpha of the tint (what the pixels are dropped by), by mesh within.
    let cut: Vec<&Caster> = seen.cut.iter().map(|&i| &casters.cut[i as usize]).collect();
    for group in cut.chunk_by(|a, b| a.group == b.group) {
        let (cb, albedo, sampler) = &cx.cutouts[&group[0].group.0];
        let mut o = ObjectCb::zeroed();
        o.world = cb::mat(&Mat4::IDENTITY);
        o.tint = cb::color(draws[group[0].draw as usize].r.tint);
        list.set_constants(1, bytemuck::bytes_of(&o))?;
        list.set_constants(2, bytemuck::bytes_of(cb))?;
        let albedo = albedo.as_ref().and_then(View::as_own::<B>).map_or(cx.white, |v| v.as_ref());
        list.set_resources(&[Bind::Texture(albedo)])?;
        list.set_samplers(&[*sampler])?;
        draw_runs(list, [cx.shadow_cutout, cx.shadow_cutout_skinned], group, false)?;
    }
    // Casters with a ShadowCaster pass: one draw each with their own program, properties and textures; instanced ones
    // together, of one pass, mesh and tint.
    let own: Vec<&OwnCaster<B>> = seen.own.iter().map(|&i| &casters.own[i as usize]).collect();
    for same in own.chunk_by(|a, b| a.instanced && a.key() == b.key()) {
        let (first, run) = (same[0], &same[0].run);
        let mesh = &draws[first.caster.draw as usize].r.gpu;
        list.set_constants(1, bytemuck::bytes_of(&run.object))?;
        list.set_constants(2, bytemuck::cast_slice(run.props.as_deref().unwrap_or(&run.material.props)))?;
        let textures = run.textures.as_ref().unwrap_or(&run.material.textures);
        let (binds, samplers) = custom_binds::<B>(&cx.custom_samplers, cx.black, textures)?;
        list.set_samplers(&samplers)?;
        list.set_resources(&binds)?;
        if let Some(feedback) = &run.material.feedback {
            super::virtual_textures::bind_feedback::<B>(list, feedback)?;
        }
        list.set_vertex_buffer(0, &mesh.vb, mesh.vb_offset());
        list.set_index_buffer(&mesh.ib, mesh.ib_offset(), true);
        if first.instanced {
            instances.clear();
            instances.extend(same.iter().map(|o| {
                let r = draws[o.caster.draw as usize].r;
                InstanceData::new(&r.world, Some(&r.normal))
            }));
            list.set_vertex_data(1, bytemuck::cast_slice(&instances))?;
        }
        for p in &run.material.passes {
            list.set_pipeline(pipelines.get(device, &p.program.program, &p.key)?);
            list.draw_indexed(mesh.indices, same.len() as u32, 0, 0, 0);
        }
    }
    Ok(())
}

/// A sky image as a texture with its mips; None for an empty one.
fn sky_texture<B: OwnBackend>(device: &B::Device, image: &SkyImage) -> Result<Option<View>, String> {
    if image.mips.is_empty() {
        return Ok(None);
    }
    let mut desc = TextureDesc::d2(image.width, image.height, Format::Rgba16Float, Usage::SAMPLED);
    desc.mips = image.mips.len() as u32;
    let texture = device.create_texture(&desc)?;
    let mut list = device.command_list()?;
    for (level, bytes) in image.mips.iter().enumerate() {
        list.write_texture(&texture, level as u32, 0, bytes)?;
    }
    device.submit(list)?;
    Ok(Some(View::own(Arc::new(device.create_view(&texture, &whole(&desc))?))))
}

/// A lightmapped renderer's mesh on the GPU: the split vertices and the lightmap UVs (the second stream).
pub(in crate::renderer) struct OwnLightmapMesh<B: OwnBackend> {
    mesh: OwnMesh<B>,
    uv2: B::Buffer,
}

/// [`LightmapGpu`] here, through the frame's list; the first failure kept for the pass to return.
struct OwnLightmaps<'a, B: OwnBackend> {
    device: &'a B::Device,
    list: &'a mut B::CommandList,
    failed: Option<String>,
}

impl<B: OwnBackend> OwnLightmaps<'_, B> {
    fn try_atlas(&mut self, width: u32, height: u32, texels: &[u8]) -> Result<View, String> {
        let desc = TextureDesc::d2(width, height, Format::Rgb9e5, Usage::SAMPLED);
        let texture = self.device.create_texture(&desc)?;
        self.list.write_texture(&texture, 0, 0, texels)?;
        Ok(View::own(Arc::new(self.device.create_view(&texture, &whole(&desc))?)))
    }

    fn try_mesh(&mut self, vertices: &[u8], indices: &[u32], uv2: &[u8]) -> Result<OwnLightmapMesh<B>, String> {
        let index_bytes: &[u8] = bytemuck::cast_slice(indices);
        let vb = self.device.create_buffer(vertices.len() as u64, BufferUsage::VERTEX)?;
        let ib = self.device.create_buffer(index_bytes.len() as u64, BufferUsage::INDEX)?;
        let uv = self.device.create_buffer(uv2.len() as u64, BufferUsage::VERTEX)?;
        self.list.write_buffer(&vb, 0, vertices)?;
        self.list.write_buffer(&ib, 0, index_bytes)?;
        self.list.write_buffer(&uv, 0, uv2)?;
        let mesh = OwnMesh {
            id: resources::next_id(),
            vb: Arc::new(vb),
            ib: Arc::new(ib),
            page: NO_PAGE,
            first_vertex: 0,
            first_index: 0,
            indices: indices.len() as u32,
            skin: None,
            skin_joints: 0,
            _slot: None,
        };
        Ok(OwnLightmapMesh { mesh, uv2: uv })
    }
}

impl<B: OwnBackend> LightmapGpu for OwnLightmaps<'_, B> {
    type Mesh = OwnLightmapMesh<B>;

    fn atlas(&mut self, width: u32, height: u32, texels: &[u8]) -> Option<View> {
        self.try_atlas(width, height, texels).inspect_err(|e| _ = self.failed.get_or_insert_with(|| e.clone())).ok()
    }

    fn mesh(&mut self, vertices: &[u8], indices: &[u32], uv2: &[u8]) -> Option<OwnLightmapMesh<B>> {
        self.try_mesh(vertices, indices, uv2).inspect_err(|e| _ = self.failed.get_or_insert_with(|| e.clone())).ok()
    }
}

/// `mesh` on the GPU, in a page of `pool`, written by `list`; None without vertices or indices.
fn upload_mesh<B: OwnBackend>(
    device: &B::Device,
    pool: &mesh_pool::MeshPool<B>,
    list: &mut B::CommandList,
    mesh: &Mesh,
) -> Result<Option<OwnMesh<B>>, String> {
    if mesh.vertices.is_empty() || mesh.indices.is_empty() {
        return Ok(None);
    }
    let vertices = resources::mesh_vertex_bytes(mesh);
    let placed = pool.place(device, list, &vertices, bytemuck::cast_slice(&mesh.indices))?;
    let (skin, skin_joints) = match resources::mesh_skin_bytes(mesh) {
        Some((bytes, joints)) => {
            let skin = device.create_buffer(bytes.len() as u64, BufferUsage::VERTEX)?;
            list.write_buffer(&skin, 0, &bytes)?;
            (Some(skin), joints)
        }
        None => (None, 0),
    };
    Ok(Some(OwnMesh {
        id: resources::next_id(),
        vb: placed.vb,
        ib: placed.ib,
        page: placed.page,
        first_vertex: placed.first_vertex,
        first_index: placed.first_index,
        indices: mesh.indices.len() as u32,
        skin,
        skin_joints,
        _slot: Some(placed.slot),
    }))
}
