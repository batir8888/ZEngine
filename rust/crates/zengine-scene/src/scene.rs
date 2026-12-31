use std::any::TypeId;
use std::cell::{Cell, Ref, RefCell};
use std::ops::{Deref, DerefMut};
use std::sync::atomic::{AtomicU64, Ordering};

use zengine_core::{FastMap, FastSet, NULL_ID, ObjectId, log_warn};
use zengine_math::{Color, Mat4, Quat, Vec3};

use crate::delta::{ChangeRecorder, SceneDelta, apply_records, capture_object, resolve_wanted_id};
use crate::storage::{Column, ComponentEntry, ComponentView, Entries, TypedColumn};
use crate::transform::{NO_SLOT, TransformRef, Transforms};
use crate::{Component, ComponentRegistry, JsonWriter, Transform};

/// Static editor flags of a GameObject (FR-SCN-02).
pub mod static_flags {
    pub const CONTRIBUTE_GI: i32 = 1;
    /// No effect: occlusion culling needs no marks. Kept as the bit of scene files that have it.
    pub const OCCLUDER: i32 = 2;
    pub const BATCHING: i32 = 4;
    pub const NAVIGATION: i32 = 8;
    /// No effect, like [`OCCLUDER`].
    pub const OCCLUDEE: i32 = 16;
    pub const REFLECTION_PROBE: i32 = 32;
    pub const ALL: i32 = 63;
}

/// Scene handle reserved for persistent `DontDestroyOnLoad` objects across single-scene loads.
pub const DONT_DESTROY_SCENE: i32 = -1;

#[derive(Debug)]
pub struct GameObject {
    pub id: ObjectId,
    pub name: String,
    pub tag: String,
    pub layer: i32,
    /// [`static_flags`] bits (editor hints for baking/batching/navigation).
    pub static_flags: i32,
    /// Runtime owning scene handle (`DONT_DESTROY_SCENE` for persistent objects; not serialized).
    pub scene_handle: i32,

    /// Prefab link: GUID of the prefab asset (empty when the object is not part of a prefab instance).
    pub prefab_asset: String,
    /// Id of the corresponding object inside the prefab file.
    pub prefab_source: ObjectId,
    pub prefab_root: bool,
    /// "Type.property", "GameObject.name", "-Type" (removed component).
    pub prefab_overrides: Vec<String>,
    /// Root only: prefab objects that were deleted from this instance.
    pub prefab_removed: Vec<ObjectId>,

    /// Index of this object's Transform in the scene's structure-of-arrays storage.
    slot: u32,
    /// Child objects in sibling order.
    children: Vec<ObjectId>,
    /// Component ids, not counting the Transform (which always comes first).
    components: Vec<ObjectId>,
    active_self: bool,
    /// (ActiveVersion the cached value belongs to, activeInHierarchy).
    active_cache: Cell<(u64, bool)>,
    pending_destroy: bool,
    /// Creation order inside the scene (Scene::objects() is sorted by it).
    seq: u64,
}

impl GameObject {
    fn new(id: ObjectId, name: &str, seq: u64) -> Self {
        Self {
            id,
            name: name.to_owned(),
            tag: "Untagged".into(),
            layer: 0,
            static_flags: 0,
            scene_handle: 0,
            prefab_asset: String::new(),
            prefab_source: NULL_ID,
            prefab_root: false,
            prefab_overrides: Vec::new(),
            prefab_removed: Vec::new(),
            slot: NO_SLOT,
            children: Vec::new(),
            components: Vec::new(),
            active_self: true,
            active_cache: Cell::new((u64::MAX, true)),
            pending_destroy: false,
            seq,
        }
    }

    pub fn active_self(&self) -> bool {
        self.active_self
    }
    /// Component ids in order, not counting the Transform.
    pub fn components(&self) -> &[ObjectId] {
        &self.components
    }
    /// Index of this object's Transform in the scene's transform arrays; stable while the object lives (see
    /// [`Scene::world_at_slot`]).
    pub fn transform_slot(&self) -> u32 {
        self.slot
    }
    /// Child objects in sibling order (also [`TransformRef::children`]).
    pub fn children(&self) -> &[ObjectId] {
        &self.children
    }
    /// Position of this object in [`Scene::objects`] order: smaller = created earlier.
    pub fn creation_index(&self) -> u64 {
        self.seq
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct SceneSettings {
    pub ambient: Color,
    pub sky_top: Color,
    pub sky_horizon: Color,
    pub sky_ground: Color,
    pub ambient_intensity: f32,
    /// Where sky and ambient light come from under the project's Automatic lighting: 0 an atmosphere over the
    /// directional light (or the panorama), 1 the colours of these settings.
    pub environment: i32,
    /// How point and spot lights fade with distance: 0 `(1 - d/r)^2` (scenes from before the setting), 1 by the inverse
    /// square of the distance, ending smoothly at the range: `(1 - (d/r)^4)^2 / d^2`, as Unity's URP.
    pub light_falloff: i32,
    /// Equirectangular panorama (texture asset reference), empty = gradient sky.
    pub sky_texture: String,
    pub sky_exposure: f32,
    /// 0 off, 1 linear, 2 exponential squared, 3 exponential height + aerial perspective.
    pub fog_mode: i32,
    pub fog_color: Color,
    pub fog_density: f32,
    pub fog_start: f32,
    pub fog_end: f32,
    /// Height fog density falloff per meter above `fog_base_height` (`0.0` = uniform height).
    pub fog_height_falloff: f32,
    /// World Y height where height fog density equals `fog_density`.
    pub fog_base_height: f32,
    /// Directional sun in-scattering intensity into fog (aerial perspective).
    pub fog_scatter_intensity: f32,
    /// Directional sun in-scattering phase exponent (higher = tighter glow around sun).
    pub fog_scatter_exponent: f32,
    /// Baked lighting of the scene (a `.lighting` asset reference; empty: none).
    pub lighting_data: String,
}

impl Default for SceneSettings {
    fn default() -> Self {
        Self {
            ambient: Color::rgba(0.25, 0.27, 0.30, 1.0),
            sky_top: Color::rgba(0.30, 0.45, 0.70, 1.0),
            sky_horizon: Color::rgba(0.70, 0.75, 0.80, 1.0),
            sky_ground: Color::rgba(0.25, 0.24, 0.23, 1.0),
            ambient_intensity: 1.0,
            environment: 0,
            light_falloff: 1,
            sky_texture: String::new(),
            sky_exposure: 1.0,
            fog_mode: 0,
            fog_color: Color::rgba(0.72, 0.77, 0.82, 1.0),
            fog_density: 0.02,
            fog_start: 20.0,
            fog_end: 120.0,
            fog_height_falloff: 0.025,
            fog_base_height: 0.0,
            fog_scatter_intensity: 0.85,
            fog_scatter_exponent: 6.0,
            lighting_data: String::new(),
        }
    }
}

/// Observer used by the script system to track component/object lifetime. Callbacks see the scene as it is
/// at that moment (the component or object is still present).
pub trait SceneListener {
    fn on_component_added(&mut self, _scene: &Scene, _component: ObjectId) {}
    fn on_component_removing(&mut self, _scene: &Scene, _component: ObjectId) {}
    fn on_object_destroying(&mut self, _scene: &Scene, _object: ObjectId) {}
}

/// Where a component lives: its type's column and its row in it.
#[derive(Clone, Copy)]
struct Slot {
    col: u32,
    row: u32,
}

/// [`Scene::track_changes`] key: objects created or destroyed, or whose components were added, removed or reordered.
pub struct StructureChange;
/// [`Scene::track_changes`] key: objects (de)activated or reparented. The object's whole subtree is affected
/// (activation in the hierarchy), but only the subtree root is logged.
pub struct SubtreeChange;

/// Ids changed since a stamp, for caches derived from the scene (see [`Scene::track_changes`]).
#[derive(Default)]
struct ChangeLog {
    /// (stamp, id) in stamp order; consecutive changes of one id share an entry.
    ids: Vec<(u64, ObjectId)>,
    /// Changes up to this stamp are no longer listed.
    lost: u64,
}

/// Entries a change log keeps; a reader that falls further behind gets `None` and rebuilds.
const CHANGE_LOG_CAP: usize = 1 << 16;

static NEXT_SCENE_UID: AtomicU64 = AtomicU64::new(1);
static NEXT_INSTANCES_VERSION: AtomicU64 = AtomicU64::new(1);

/// Instances of a batch per move stamp ([`Scene::instance_stamps`]).
pub const INSTANCE_CHUNK: usize = 256;

/// Impostor representation used by an [`InstanceLod`] level (matches `zengine-model` impostor metadata).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum InstanceImpostorMode {
    #[default]
    None,
    /// Orthogonal crossed cutout cards (front + side + optional horizontal canopy card).
    CrossCard,
    /// Upper-hemisphere octahedral atlas mapped onto a billboard quad.
    Octahedral,
}

/// One LOD level of an [`InstanceBatch`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct InstanceLod {
    /// Mesh asset reference for this LOD level (empty falls back to the batch's base `mesh`).
    pub mesh: String,
    /// Material asset reference for this LOD level (empty falls back to the batch's base `material`).
    pub material: String,
    /// Maximum camera distance (world units) for this LOD level (`<= 0`: unbounded fallback).
    pub max_distance: f32,
    /// Optional minimum projected screen height (`0..1`; `> 0` takes precedence over `max_distance`).
    pub min_screen_height: f32,
    /// Impostor representation for this LOD level.
    pub impostor: InstanceImpostorMode,
}

/// Maximum LOD levels evaluated on the GPU culling fast path (`CSInstanceCull`).
pub const MAX_INSTANCE_LODS: usize = 4;

/// Meshes drawn without game objects (ECS entities with a RenderMesh): one batch per mesh, material and settings, with
/// the world matrices of its instances. The scripts hand them over whenever they change ([`Scene::set_instances`]).
#[derive(Clone, Debug, Default)]
pub struct InstanceBatch {
    /// Asset references as in MeshRenderer: "builtin:<Name>" or an asset GUID (empty material: the default).
    pub mesh: String,
    pub material: String,
    pub matrices: Vec<Mat4>,
    /// Optional per-instance sRGB tint (empty: white for every instance; shorter than `matrices`: white for the rest).
    pub tints: Vec<Color>,
    /// Optional hierarchical LOD / impostor chain (empty: single-mesh backward-compatible rendering).
    pub lods: Vec<InstanceLod>,
    pub layer: i32,
    pub cast_shadows: bool,
    pub receive_shadows: bool,
    /// Optional per-batch shadow draw distance (`<= 0.0`: use the view's global shadow distance).
    pub shadow_distance: f32,
    /// Optional shadow-pass LOD bias (`> 0` shifts shadow casters toward coarser LODs).
    pub shadow_lod_bias: i32,
    /// Optional opaque simplified mesh used in shadow passes instead of two-sided `Cutout` alpha-test foliage.
    pub shadow_proxy_mesh: String,
}

impl InstanceBatch {
    /// Per-instance tint color (defaults to white when `tints` is empty or shorter than `matrices`).
    #[inline]
    pub fn tint_at(&self, index: usize) -> Color {
        self.tints.get(index).copied().unwrap_or(Color::WHITE)
    }

    /// Selects the LOD level for an instance at `distance` (with optional viewport-relative `screen_height`),
    /// returning `None` when the instance lies beyond all LOD thresholds.
    pub fn select_lod(&self, distance: f32, screen_height: Option<f32>) -> Option<usize> {
        if self.lods.is_empty() {
            return Some(0);
        }
        for (i, lod) in self.lods.iter().enumerate() {
            if lod.min_screen_height > 0.0
                && let Some(sh) = screen_height
            {
                if sh >= lod.min_screen_height {
                    return Some(i);
                }
            } else if lod.max_distance > 0.0 {
                if distance <= lod.max_distance {
                    return Some(i);
                }
            } else {
                return Some(i);
            }
        }
        None
    }
}

pub struct Scene {
    pub name: String,
    /// Project-relative path, empty if unsaved.
    pub path: String,
    pub settings: SceneSettings,
    /// Runtime handle stamped on newly created root objects (set by the engine scene manager).
    pub active_scene_handle: i32,
    /// Double-precision floating-origin offset (`world_pos = world_origin + local_pos`) for large worlds (backlog #9).
    world_origin: [f64; 3],

    objects: FastMap<ObjectId, GameObject>,
    /// Component id -> location in `columns`.
    components: FastMap<ObjectId, Slot>,
    /// One dense array per component type, each in object order (owner creation order, then position in the
    /// owner).
    columns: Vec<Box<dyn Column>>,
    /// Parallel to `columns`: each column's optional `Component::family()` (avoids probing `entry(0)`).
    column_families: Vec<Option<&'static str>>,
    /// Parallel to `columns`: monotonic version bumped on any structural or mutable access to components in that column.
    column_versions: Vec<u64>,
    column_of: FastMap<TypeId, u32>,
    /// Component `type_name()` -> column index for O(1) lookup in `component_ids_by_name` (backlog C-2.3).
    column_by_name: FastMap<&'static str, u32>,
    /// Transform component id -> owner.
    transforms: FastMap<ObjectId, ObjectId>,
    /// Every object's Transform, one array per field.
    tf: Transforms,
    order: Vec<ObjectId>,
    roots: Vec<ObjectId>,
    pending_destroy: Vec<ObjectId>,
    /// Per-family version bumped only when a component of that family changes (backlog C-2.3).
    family_versions: FastMap<&'static str, u64>,
    /// Family name -> (family version, merged list in `OrderKey` order).
    families: RefCell<FastMap<&'static str, (u64, Vec<ObjectId>)>>,
    /// Monotonic version bumped whenever objects are created/destroyed or mutated via `get_mut` (for lazy name/tag indices).
    meta_version: u64,
    /// Lazy name -> object ids in creation order (built when `order.len() > 32`, backlog C-2.3).
    name_index: RefCell<(u64, FastMap<String, Vec<ObjectId>>)>,
    /// Lazy tag -> object ids in creation order (built when `order.len() > 32`, backlog C-2.3).
    tag_index: RefCell<(u64, FastMap<String, Vec<ObjectId>>)>,
    structure_version: u64,
    active_version: u64,
    /// Monotonic version bumped on any scene content edit (structure, active, meta, transform, component mutation).
    content_version: u64,
    /// Monotonic revision incremented on structural edits and explicit [`Scene::bump_revision`] calls
    /// (used for optimistic concurrency checks by multi-agent RPC clients).
    revision: u64,
    change_logs: FastMap<TypeId, ChangeLog>,
    change_stamp: u64,
    uid: u64,
    next_id: ObjectId,
    /// Active agent namespace prefix (`0x1000_0000 | (hash12 << 16)`) for collision-free ID allocation.
    id_namespace: Option<u32>,
    /// Next 16-bit local counter per agent namespace.
    namespace_next: FastMap<u32, u16>,
    next_seq: u64,
    next_comp_order: u64,
    listener: Option<Box<dyn SceneListener>>,
    /// Scratch for [`Scene::mark_dirty`].
    dirty_stack: Vec<ObjectId>,
    instances: Vec<InstanceBatch>,
    instances_version: u64,
    /// By batch, per [`INSTANCE_CHUNK`] instances: the stamp of the last move of those (0: none since the batches
    /// were set), and the latest of them.
    instance_stamps: Vec<Vec<u64>>,
    instances_moved: u64,
    /// Copy-on-write change recorders (Undo in edit mode, Play-mode restore on top while playing).
    recorders: Vec<ChangeRecorder>,
}

impl Default for Scene {
    fn default() -> Self {
        Self::new()
    }
}

/// Mutable access to a Transform's local values; writes them back and marks the subtree dirty only if mutated
/// when dropped (backlog C-2.3).
pub struct TransformMut<'a> {
    scene: &'a mut Scene,
    go: ObjectId,
    slot: u32,
    values: Transform,
    orig: Transform,
}

impl Deref for TransformMut<'_> {
    type Target = Transform;
    fn deref(&self) -> &Transform {
        &self.values
    }
}
impl DerefMut for TransformMut<'_> {
    fn deref_mut(&mut self) -> &mut Transform {
        &mut self.values
    }
}
impl Drop for TransformMut<'_> {
    fn drop(&mut self) {
        let same_v3 = |a: Vec3, b: Vec3| {
            a.x.to_bits() == b.x.to_bits() && a.y.to_bits() == b.y.to_bits() && a.z.to_bits() == b.z.to_bits()
        };
        let same_q = |a: Quat, b: Quat| {
            a.x.to_bits() == b.x.to_bits()
                && a.y.to_bits() == b.y.to_bits()
                && a.z.to_bits() == b.z.to_bits()
                && a.w.to_bits() == b.w.to_bits()
        };
        if same_v3(self.values.local_position, self.orig.local_position)
            && same_q(self.values.local_rotation, self.orig.local_rotation)
            && same_v3(self.values.local_scale, self.orig.local_scale)
        {
            return;
        }
        self.scene.tf.set_values(self.slot, &self.values);
        self.scene.mark_dirty(self.go);
    }
}

impl Scene {
    pub fn new() -> Self {
        Self {
            name: "Untitled".into(),
            path: String::new(),
            settings: SceneSettings::default(),
            active_scene_handle: 0,
            world_origin: [0.0; 3],
            objects: FastMap::default(),
            components: FastMap::default(),
            columns: Vec::new(),
            column_families: Vec::new(),
            column_versions: Vec::new(),
            column_of: FastMap::default(),
            column_by_name: FastMap::default(),
            transforms: FastMap::default(),
            tf: Transforms::default(),
            order: Vec::new(),
            roots: Vec::new(),
            pending_destroy: Vec::new(),
            family_versions: FastMap::default(),
            families: RefCell::new(FastMap::default()),
            meta_version: 1,
            name_index: RefCell::new((0, FastMap::default())),
            tag_index: RefCell::new((0, FastMap::default())),
            structure_version: 0,
            active_version: 0,
            content_version: 1,
            revision: 0,
            change_logs: FastMap::default(),
            change_stamp: 0,
            uid: NEXT_SCENE_UID.fetch_add(1, Ordering::Relaxed),
            next_id: 1,
            id_namespace: None,
            namespace_next: FastMap::default(),
            next_seq: 1,
            next_comp_order: 1,
            listener: None,
            dirty_stack: Vec::new(),
            instances: Vec::new(),
            instances_version: 0,
            instance_stamps: Vec::new(),
            instances_moved: 0,
            recorders: Vec::new(),
        }
    }

    /// Current double-precision world origin offset (`world = world_origin + local`).
    #[inline]
    pub fn world_origin(&self) -> [f64; 3] {
        self.world_origin
    }

    /// Sets the double-precision world origin offset without moving existing local transforms.
    pub fn set_world_origin(&mut self, origin: [f64; 3]) {
        self.world_origin = origin;
    }

    /// Converts a local single-precision scene position to double-precision world coordinates.
    #[inline]
    pub fn local_to_world_f64(&self, local: Vec3) -> [f64; 3] {
        [
            self.world_origin[0] + local.x as f64,
            self.world_origin[1] + local.y as f64,
            self.world_origin[2] + local.z as f64,
        ]
    }

    /// Converts a double-precision world position into local single-precision scene coordinates.
    #[inline]
    pub fn world_to_local_f64(&self, world: [f64; 3]) -> Vec3 {
        Vec3::new(
            (world[0] - self.world_origin[0]) as f32,
            (world[1] - self.world_origin[1]) as f32,
            (world[2] - self.world_origin[2]) as f32,
        )
    }

    /// Rebases the floating origin by `shift`: adds `shift` to `world_origin` (in `f64`), subtracts `shift` from
    /// every root object's local position, shifts all ECS `InstanceBatch` world translations, and updates every
    /// [`crate::components::WorldStreamer`]'s chunk bounds. Returns the updated double-precision world origin.
    pub fn rebase_origin(&mut self, shift: Vec3) -> [f64; 3] {
        if shift.x == 0.0 && shift.y == 0.0 && shift.z == 0.0 {
            return self.world_origin;
        }
        self.world_origin[0] += shift.x as f64;
        self.world_origin[1] += shift.y as f64;
        self.world_origin[2] += shift.z as f64;
        let roots = self.roots.clone();
        for r in roots {
            if self.is_alive(r) {
                self.transform_mut(r).local_position -= shift;
            }
        }
        if !self.instances.is_empty() {
            for batch in &mut self.instances {
                for m in &mut batch.matrices {
                    m.m[3][0] -= shift.x;
                    m.m[3][1] -= shift.y;
                    m.m[3][2] -= shift.z;
                }
            }
            self.instances_version = NEXT_INSTANCES_VERSION.fetch_add(1, Ordering::Relaxed);
        }
        let streamers = self.view::<crate::components::WorldStreamer>().to_vec();
        for cid in streamers {
            if let Some(ws) = self.get_as_mut::<crate::components::WorldStreamer>(cid) {
                ws.shift_origin(shift);
            }
        }
        self.world_origin
    }

    /// The instance batches to draw (see [`InstanceBatch`]).
    pub fn instances(&self) -> &[InstanceBatch] {
        &self.instances
    }
    /// Changes with every [`Scene::set_instances`], unique across scenes (0: never set).
    pub fn instances_version(&self) -> u64 {
        self.instances_version
    }
    /// Replaces the instance batches; returns the previous ones (their buffers can be reused).
    pub fn set_instances(&mut self, batches: Vec<InstanceBatch>) -> Vec<InstanceBatch> {
        self.instances_version = NEXT_INSTANCES_VERSION.fetch_add(1, Ordering::Relaxed);
        self.instance_stamps.resize_with(batches.len(), Vec::new);
        for (stamps, b) in self.instance_stamps.iter_mut().zip(&batches) {
            stamps.clear();
            stamps.resize(b.matrices.len().div_ceil(INSTANCE_CHUNK), 0);
        }
        std::mem::replace(&mut self.instances, batches)
    }
    /// Rebuild the batches in place, retaining matrix storage and resetting the stamps exactly as
    /// with `set_instances`. Use `move_instances` instead for a transform-only update.
    pub fn rebuild_instances(&mut self, rebuild: impl FnOnce(&mut Vec<InstanceBatch>)) {
        let mut batches = std::mem::take(&mut self.instances);
        rebuild(&mut batches);
        self.set_instances(batches);
    }

    /// Writes `matrices` over the instances of batch `batch` from `first` on, keeping the batches' version: the
    /// chunks of [`INSTANCE_CHUNK`] instances whose matrices differ get a new stamp. Returns whether any did; nothing
    /// is written past the batch's instances (false).
    pub fn move_instances(&mut self, batch: usize, first: usize, matrices: &[Mat4]) -> bool {
        let (Some(b), Some(stamps)) = (self.instances.get_mut(batch), self.instance_stamps.get_mut(batch)) else {
            return false;
        };
        let Some(old) = b.matrices.get_mut(first..first + matrices.len()) else { return false };
        let mut stamp = None;
        let mut at = 0;
        while at < matrices.len() {
            // To the end of the chunk of instance `first + at`.
            let k = (first + at) / INSTANCE_CHUNK;
            let end = ((k + 1) * INSTANCE_CHUNK - first).min(matrices.len());
            if old[at..end] != matrices[at..end] {
                old[at..end].copy_from_slice(&matrices[at..end]);
                stamps[k] = *stamp.get_or_insert_with(|| NEXT_INSTANCES_VERSION.fetch_add(1, Ordering::Relaxed));
            }
            at = end;
        }
        if let Some(stamp) = stamp {
            self.instances_moved = stamp;
        }
        stamp.is_some()
    }
    /// Of batch `batch`, per [`INSTANCE_CHUNK`] instances: the stamp of their last [`Scene::move_instances`] (0: not
    /// moved since the batches were set). Stamps are unique across scenes and grow.
    pub fn instance_stamps(&self, batch: usize) -> &[u64] {
        self.instance_stamps.get(batch).map_or(&[], Vec::as_slice)
    }
    /// The latest of the [`Scene::instance_stamps`] (0: none).
    pub fn instances_moved(&self) -> u64 {
        self.instances_moved
    }

    // ------------------------------------------------------------------ ids and versions

    /// Range `[0x1000_0000, 0x1FFF_FFFF]` reserved for agent-scoped non-colliding `ObjectId` allocation
    /// (4096 namespaces × 65,535 local IDs; never overlaps with sequential `1..0x0FFF_FFFF` IDs).
    const AGENT_ID_MIN: ObjectId = 0x1000_0000;
    const AGENT_ID_MAX: ObjectId = 0x1FFF_FFFF;

    /// Computes a deterministic 12-bit namespace prefix in `[0x1000_0000, 0x1FFF_0000]` for `agent_id`.
    pub fn agent_id_namespace(agent_id: &str) -> u32 {
        let mut h: u32 = 2_166_136_261;
        for b in agent_id.as_bytes() {
            h ^= *b as u32;
            h = h.wrapping_mul(16_777_619);
        }
        Self::AGENT_ID_MIN | (((h ^ (h >> 12) ^ (h >> 24)) & 0x0FFF) << 16)
    }

    /// Sets the active ID allocation namespace for `agent_id` (`None` restores sequential allocation).
    /// Returns the previous namespace so callers can restore it with [`Scene::restore_id_namespace`].
    pub fn set_id_namespace(&mut self, agent_id: Option<&str>) -> Option<u32> {
        let next = agent_id.filter(|s| !s.is_empty()).map(Self::agent_id_namespace);
        std::mem::replace(&mut self.id_namespace, next)
    }

    /// Restores a namespace previously returned by [`Scene::set_id_namespace`].
    pub fn restore_id_namespace(&mut self, prev: Option<u32>) {
        self.id_namespace = prev;
    }

    /// Whether `id` is already assigned to any object, component, or transform (or is [`NULL_ID`]).
    pub fn id_in_use(&self, id: ObjectId) -> bool {
        id == NULL_ID
            || self.objects.contains_key(&id)
            || self.components.contains_key(&id)
            || self.transforms.contains_key(&id)
    }

    pub fn allocate_id(&mut self) -> ObjectId {
        if let Some(base) = self.id_namespace {
            let start = *self.namespace_next.get(&base).unwrap_or(&1);
            let mut c = if start == 0 { 1 } else { start };
            for _ in 0..u16::MAX {
                let candidate = base | (c as u32);
                c = if c == u16::MAX { 1 } else { c + 1 };
                if !self.id_in_use(candidate) {
                    self.namespace_next.insert(base, c);
                    return candidate;
                }
            }
        }
        loop {
            let id = self.next_id;
            self.next_id = self.next_id.wrapping_add(1).max(1);
            if !self.id_in_use(id) {
                return id;
            }
        }
    }
    /// Makes sure ids up to `up_to` are never handed out by [`Scene::allocate_id`].
    pub fn reserve_ids(&mut self, up_to: ObjectId) {
        if (Self::AGENT_ID_MIN..=Self::AGENT_ID_MAX).contains(&up_to) {
            let base = up_to & 0xFFFF_0000;
            let next = ((up_to & 0xFFFF) as u16).saturating_add(1).max(1);
            let entry = self.namespace_next.entry(base).or_insert(1);
            if next > *entry {
                *entry = next;
            }
            return;
        }
        if up_to >= self.next_id {
            self.next_id = up_to.saturating_add(1);
        }
    }
    /// Incremented on any structural change (create/destroy/reparent/component add/remove).
    pub fn structure_version(&self) -> u64 {
        self.structure_version
    }
    /// Incremented when object metadata (names, tags, layers) or structure changes.
    pub fn meta_version(&self) -> u64 {
        self.meta_version
    }
    /// Incremented when an object is activated or deactivated, and on structural changes.
    pub fn active_version(&self) -> u64 {
        self.active_version
    }
    /// Monotonic version incremented on any scene edit (structure, metadata, active state, transform, or component).
    #[inline]
    pub fn content_version(&self) -> u64 {
        self.content_version
    }
    /// Monotonic revision of the scene (incremented on structural edits and explicit [`Scene::bump_revision`]).
    pub fn revision(&self) -> u64 {
        self.revision
    }
    /// Advances and returns [`Scene::revision`] (for property-only edits such as `component.set`).
    pub fn bump_revision(&mut self) -> u64 {
        self.revision += 1;
        self.content_version = self.content_version.wrapping_add(1).max(1);
        self.revision
    }
    /// For structural changes made without the scene's knowledge: caches derived from the scene rebuild (the
    /// [`StructureChange`] and [`SubtreeChange`] logs restart).
    pub fn bump_structure(&mut self) {
        self.bump();
        self.meta_version = self.meta_version.wrapping_add(1).max(1);
        for v in self.family_versions.values_mut() {
            *v = v.wrapping_add(1).max(1);
        }
        for v in &mut self.column_versions {
            *v = v.wrapping_add(1).max(1);
        }
        self.note_all_changed(TypeId::of::<StructureChange>());
        self.note_all_changed(TypeId::of::<SubtreeChange>());
    }
    fn bump(&mut self) {
        self.structure_version += 1;
        self.active_version += 1;
        self.revision += 1;
        self.content_version = self.content_version.wrapping_add(1).max(1);
    }
    #[inline]
    fn bump_family(&mut self, family: Option<&'static str>) {
        if let Some(f) = family {
            let entry = self.family_versions.entry(f).or_insert(0);
            *entry = entry.wrapping_add(1).max(1);
        }
    }
    /// Unique among the scenes of this process (keys caches derived from a scene).
    pub fn uid(&self) -> u64 {
        self.uid
    }

    /// Monotonic version of component family `family` (bumped only when components of that family change or on
    /// `bump_structure`).
    pub fn family_version(&self, family: &'static str) -> u64 {
        self.family_versions.get(family).copied().unwrap_or(0)
    }

    /// Monotonic version of component type `T` (bumped on add, remove, mutable access, or `bump_structure`).
    #[inline]
    pub fn component_type_version<T: Component>(&self) -> u64 {
        self.column_of.get(&TypeId::of::<T>()).and_then(|&c| self.column_versions.get(c as usize)).copied().unwrap_or(0)
    }

    /// Monotonic version of a specific component's type column (or a Transform's version when `id` is a Transform id).
    #[inline]
    pub fn component_version(&self, id: ObjectId) -> u64 {
        if let Some(s) = self.components.get(&id) {
            return self.column_versions.get(s.col as usize).copied().unwrap_or(0);
        }
        if let Some(&go) = self.transforms.get(&id)
            && let Some(g) = self.objects.get(&go)
        {
            return u64::from(self.tf.version[g.slot as usize]);
        }
        0
    }

    /// Monotonic transform version of `go` (bumped when `go` or any ancestor transform changes).
    #[inline]
    pub fn transform_version(&self, go: ObjectId) -> u64 {
        self.objects.get(&go).map_or(0, |g| u64::from(self.tf.version[g.slot as usize]))
    }

    #[inline]
    fn bump_column(&mut self, col: u32) {
        if let Some(v) = self.column_versions.get_mut(col as usize) {
            *v = v.wrapping_add(1).max(1);
        }
        self.content_version = self.content_version.wrapping_add(1).max(1);
    }

    /// Starts logging changes for [`Scene::changes_since`]: mutable access to components of type `T`, or with
    /// `T` = [`GameObject`] mutable access to objects, with `T` = [`Transform`] objects whose world transform
    /// changed (the object ids, children included), and with [`StructureChange`] / [`SubtreeChange`] structural
    /// edits.
    pub fn track_changes<T: 'static>(&mut self) {
        let lost = self.change_stamp;
        self.change_logs.entry(TypeId::of::<T>()).or_insert_with(|| ChangeLog { ids: Vec::new(), lost });
    }
    /// Stamp of the latest logged change.
    pub fn change_stamp(&self) -> u64 {
        self.change_stamp
    }
    /// Ids changed after stamp `since` (see [`Scene::track_changes`]), oldest first. `None` when the log does not
    /// reach back that far or `T` is not tracked: the caller rebuilds instead. Component data written through
    /// `&mut` references obtained earlier is not seen.
    pub fn changes_since<T: 'static>(&self, since: u64) -> Option<&[(u64, ObjectId)]> {
        let log = self.change_logs.get(&TypeId::of::<T>())?;
        if since < log.lost {
            return None;
        }
        Some(&log.ids[log.ids.partition_point(|&(s, _)| s <= since)..])
    }

    fn note_change(&mut self, ty: TypeId, id: ObjectId) {
        if self.change_logs.is_empty() {
            return;
        }
        let Some(log) = self.change_logs.get_mut(&ty) else { return };
        self.change_stamp += 1;
        let stamp = self.change_stamp;
        if let Some(last) = log.ids.last_mut()
            && last.1 == id
        {
            last.0 = stamp;
            return;
        }
        if log.ids.len() >= CHANGE_LOG_CAP {
            let half = CHANGE_LOG_CAP / 2;
            log.lost = log.ids[half - 1].0;
            log.ids.drain(..half);
        }
        log.ids.push((stamp, id));
    }

    /// Every component of type `ty` may have changed: readers of its log rebuild.
    fn note_all_changed(&mut self, ty: TypeId) {
        if let Some(log) = self.change_logs.get_mut(&ty) {
            self.change_stamp += 1;
            log.lost = self.change_stamp;
            log.ids.clear();
        }
    }

    // ------------------------------------------------------------------ incremental change recording

    /// Pushes a copy-on-write change recorder onto the scene (used by Play mode and Undo). Only the top recorder
    /// records mutations until popped or reset.
    pub fn begin_recording(&mut self) {
        let rec = ChangeRecorder::new(self);
        self.recorders.push(rec);
    }

    /// Resets the top change recorder to the current scene state (or pushes one if none is active).
    pub fn reset_recording(&mut self) {
        if self.recorders.is_empty() {
            self.begin_recording();
        } else {
            let rec = ChangeRecorder::new(self);
            if let Some(last) = self.recorders.last_mut() {
                *last = rec;
            }
        }
    }

    /// Pops the top change recorder without restoring the scene.
    pub fn discard_recording(&mut self) {
        self.recorders.pop();
    }

    /// Pops the top change recorder and merges its pre-mutation entries into the recorder beneath it (if any), so
    /// a nested transaction (such as a remote command rollback guard) preserves the parent's earliest `before`
    /// snapshot for every touched object.
    pub fn merge_recording(&mut self) {
        let Some(top) = self.recorders.pop() else { return };
        let Some(parent) = self.recorders.last_mut() else { return };
        if parent.base_roots.is_none() {
            parent.base_roots = top.base_roots;
        }
        for (id, before) in top.before {
            parent.before.entry(id).or_insert(before);
        }
    }

    /// Drops every active recorder (e.g. before replacing the whole scene when opening another scene in Edit mode).
    pub fn clear_recordings(&mut self) {
        self.recorders.clear();
    }

    /// True when any object touched since the top recorder started belongs to a prefab instance.
    pub fn has_recorded_prefab_changes(&self) -> bool {
        let Some(rec) = self.recorders.last() else { return false };
        rec.before.iter().any(|(&id, before)| {
            before.as_ref().is_some_and(|r| !r.prefab_asset.is_empty())
                || self.objects.get(&id).is_some_and(|g| !g.prefab_asset.is_empty())
        })
    }

    /// Collects all changes recorded by the top recorder into a [`SceneDelta`] and resets the top recorder to the
    /// current scene state.
    pub fn take_delta(&mut self) -> SceneDelta {
        let Some(mut rec) = self.recorders.pop() else {
            return SceneDelta::default();
        };
        let mut delta = SceneDelta::default();
        if self.name != rec.base_name {
            delta.name = Some((rec.base_name.clone(), self.name.clone()));
        }
        if self.settings != rec.base_settings {
            delta.settings = Some((rec.base_settings.clone(), self.settings.clone()));
        }
        if let Some(base_roots) = rec.base_roots.take()
            && base_roots != self.roots
        {
            delta.roots = Some((base_roots, self.roots.clone()));
        }
        // Sort by object id for deterministic deltas.
        let mut touched: Vec<(ObjectId, Option<crate::delta::ObjectRecord>)> = rec.before.drain().collect();
        touched.sort_by_key(|(id, _)| *id);
        for (id, before) in touched {
            let after = capture_object(self, id);
            if before != after {
                delta.objects.push((id, before, after));
            }
        }
        rec.reset(self);
        self.recorders.push(rec);
        delta
    }

    /// Applies `delta` in-place (`forward`: redo; `!forward`: undo) without recording the restoration itself,
    /// then resets the top recorder (if any) to the restored state.
    pub fn apply_delta(&mut self, delta: &SceneDelta, forward: bool) {
        self.apply_delta_inner(delta, forward, true);
    }

    /// Applies `delta` out-of-order for selective per-agent undo/redo, preserving concurrent root additions or
    /// removals made by other agents.
    pub fn apply_delta_selective(&mut self, delta: &SceneDelta, forward: bool) {
        self.apply_delta_inner(delta, forward, false);
    }

    fn apply_delta_inner(&mut self, delta: &SceneDelta, forward: bool, apply_roots: bool) {
        let saved = std::mem::take(&mut self.recorders);
        let name = delta.name.as_ref().map(|(b, a)| if forward { a.as_str() } else { b.as_str() });
        let settings = delta.settings.as_ref().map(|(b, a)| if forward { a } else { b });
        let roots = if apply_roots {
            delta.roots.as_ref().map(|(b, a)| if forward { a.as_slice() } else { b.as_slice() })
        } else {
            None
        };
        let entries = delta
            .objects
            .iter()
            .map(|(id, b, a)| if forward { (*id, b.as_ref(), a.as_ref()) } else { (*id, a.as_ref(), b.as_ref()) });
        apply_records(self, name, settings, roots, entries, false);
        self.revision += 1;
        self.recorders = saved;
        if !self.recorders.is_empty() {
            let fresh = ChangeRecorder::new(self);
            if let Some(last) = self.recorders.last_mut() {
                *last = fresh;
            }
        }
    }

    /// Pops the top recorder and restores the scene in-place to the state when recording began. With
    /// `recreate_components`, modified components are freshly constructed so unserialized runtime state is reset
    /// (used when exiting Play mode).
    pub fn end_recording_and_restore(&mut self, recreate_components: bool) -> bool {
        let Some(rec) = self.recorders.pop() else {
            return false;
        };
        let saved = std::mem::take(&mut self.recorders);
        let name = (self.name != rec.base_name).then_some(rec.base_name.as_str());
        let settings = (self.settings != rec.base_settings).then_some(&rec.base_settings);
        let roots = rec.base_roots.as_deref();
        let entries = rec.before.iter().map(|(&id, before)| (id, None, before.as_ref()));
        apply_records(self, name, settings, roots, entries, recreate_components);
        self.recorders = saved;
        true
    }

    /// Reads a component's type name, enabled flag, and serialized properties without mutating the scene.
    pub(crate) fn describe_component(
        &self,
        cid: ObjectId,
    ) -> Option<(&'static str, bool, serde_json::Map<String, zengine_core::Json>)> {
        let s = *self.components.get(&cid)?;
        let e = self.columns[s.col as usize].entry(s.row as usize);
        let mut props = serde_json::Map::new();
        e.data.describe_read(&mut JsonWriter::new(&mut props));
        Some((e.data.type_name(), e.enabled, props))
    }

    /// Replaces a component's data in-place with `data` of the exact same concrete type (O(1), no column shift).
    pub(crate) fn replace_component_in_place(&mut self, id: ObjectId, data: Box<dyn Component>) -> bool {
        let Some(&slot) = self.components.get(&id) else { return false };
        let tid = data.as_ref().type_id_dyn();
        if self.column_of.get(&tid).copied() != Some(slot.col) {
            return false;
        }
        let col = self.columns[slot.col as usize].as_mut();
        data.replace_at(col, slot.row as usize);
        self.note_change(tid, id);
        true
    }

    /// Reads a component's serialized properties as JSON.
    pub fn describe_component_json(&self, cid: ObjectId) -> Option<serde_json::Map<String, zengine_core::Json>> {
        self.describe_component(cid).map(|(_, _, props)| props)
    }

    #[inline]
    fn record_before(&mut self, id: ObjectId) {
        if self.recorders.is_empty() {
            return;
        }
        if self.recorders.last().is_some_and(|r| r.before.contains_key(&id)) {
            return;
        }
        let snap = capture_object(self, id);
        if let Some(rec) = self.recorders.last_mut() {
            rec.before.insert(id, snap);
        }
    }

    #[inline]
    fn record_created(&mut self, id: ObjectId) {
        if let Some(rec) = self.recorders.last_mut() {
            rec.before.entry(id).or_insert(None);
        }
    }

    #[inline]
    fn record_roots_before(&mut self) {
        if self.recorders.is_empty() {
            return;
        }
        if self.recorders.last().is_some_and(|r| r.base_roots.is_none()) {
            let roots = self.roots.clone();
            if let Some(rec) = self.recorders.last_mut() {
                rec.base_roots = Some(roots);
            }
        }
    }

    fn record_subtree_before(&mut self, id: ObjectId) {
        if self.recorders.is_empty() || !self.objects.contains_key(&id) {
            return;
        }
        match self.parent_of(id) {
            Some(p) => self.record_before(p),
            None => self.record_roots_before(),
        }
        let mut stack = vec![id];
        while let Some(o) = stack.pop() {
            self.record_before(o);
            if let Some(g) = self.objects.get(&o) {
                stack.extend(g.children.iter().copied());
            }
        }
    }

    fn record_all_before(&mut self) {
        if self.recorders.is_empty() {
            return;
        }
        self.record_roots_before();
        let all: Vec<ObjectId> = self.order.clone();
        for id in all {
            self.record_before(id);
        }
    }

    fn record_all_of_type_before<T: Component>(&mut self) {
        if self.recorders.is_empty() {
            return;
        }
        let tid = TypeId::of::<T>();
        if self.recorders.iter().all(|r| r.recorded_full_types.contains(&tid)) {
            return;
        }
        let owners: Vec<ObjectId> =
            self.column::<T>().map_or_else(Vec::new, |c| c.entries.iter().map(|e| e.owner).collect());
        for owner in owners {
            self.record_before(owner);
        }
        for r in &mut self.recorders {
            r.recorded_full_types.insert(tid);
        }
    }

    pub(crate) fn cancel_pending_destroys(&mut self) {
        let ids = std::mem::take(&mut self.pending_destroy);
        for id in ids {
            if let Some(g) = self.objects.get_mut(&id) {
                g.pending_destroy = false;
            }
        }
    }

    pub(crate) fn set_children_order(&mut self, parent: Option<ObjectId>, desired: &[ObjectId]) {
        let list = match parent {
            Some(p) => match self.objects.get_mut(&p) {
                Some(g) => &mut g.children,
                None => return,
            },
            None => &mut self.roots,
        };
        // O(M) reordering using hash sets instead of O(M^2) Vec::contains (backlog C-2.2).
        let present: FastSet<ObjectId> = list.iter().copied().collect();
        let mut added: FastSet<ObjectId> = FastSet::with_capacity_and_hasher(list.len(), Default::default());
        let mut ordered = Vec::with_capacity(list.len());
        for &id in desired {
            if present.contains(&id) && added.insert(id) {
                ordered.push(id);
            }
        }
        for &id in list.iter() {
            if added.insert(id) {
                ordered.push(id);
            }
        }
        *list = ordered;
        self.bump();
    }

    pub fn set_listener(&mut self, l: Option<Box<dyn SceneListener>>) -> Option<Box<dyn SceneListener>> {
        std::mem::replace(&mut self.listener, l)
    }

    fn notify(&mut self, f: impl FnOnce(&mut dyn SceneListener, &Scene)) {
        if let Some(mut l) = self.listener.take() {
            f(l.as_mut(), self);
            if self.listener.is_none() {
                self.listener = Some(l);
            }
        }
    }

    // ------------------------------------------------------------------ objects

    pub fn create(&mut self, name: &str, parent: Option<ObjectId>) -> ObjectId {
        let id = self.create_with_id(name, NULL_ID);
        if let Some(p) = parent {
            self.set_parent(id, Some(p), false, None);
        }
        id
    }

    /// Creates an object with a specific id (restoring a scene keeps ids stable). Falls back to a fresh id if
    /// `wanted` is zero or already in use.
    pub fn create_with_id(&mut self, name: &str, wanted: ObjectId) -> ObjectId {
        self.create_with_ids(name, wanted, NULL_ID)
    }

    /// Creates an object with specific object and transform ids (delta restore).
    pub(crate) fn create_with_ids(&mut self, name: &str, wanted: ObjectId, wanted_tid: ObjectId) -> ObjectId {
        let id = self.create_unattached(name, wanted, wanted_tid);
        self.roots.push(id);
        id
    }

    /// Creates an object without inserting it into `self.roots` yet; caller MUST call
    /// [`Self::attach_initial_parent`] on it before finishing bulk construction (eliminates O(N^2) `roots.retain`
    /// during scene loading and cloning, backlog C-2.1).
    pub(crate) fn create_unattached(&mut self, name: &str, wanted: ObjectId, wanted_tid: ObjectId) -> ObjectId {
        self.record_roots_before();
        let id = resolve_wanted_id(self, wanted);
        let seq = self.next_seq;
        self.next_seq += 1;
        let mut go = GameObject::new(id, name, seq);
        go.scene_handle = self.active_scene_handle;
        let tid = if wanted_tid != NULL_ID && wanted_tid != id && !self.is_id_used(wanted_tid) {
            self.reserve_ids(wanted_tid);
            wanted_tid
        } else {
            self.allocate_id()
        };
        go.slot = self.tf.alloc(id, tid);
        self.transforms.insert(tid, id);
        self.objects.insert(id, go);
        self.order.push(id);
        self.meta_version = self.meta_version.wrapping_add(1).max(1);
        self.record_created(id);
        self.bump();
        self.note_change(TypeId::of::<StructureChange>(), id);
        id
    }

    /// Attaches a freshly created unattached object (`create_unattached`) to `new_parent` (or `self.roots`) in O(1),
    /// bypassing `self.roots.retain` (backlog C-2.1).
    pub(crate) fn attach_initial_parent(&mut self, go: ObjectId, new_parent: Option<ObjectId>) {
        let valid_parent =
            new_parent.filter(|&np| np != go && self.objects.contains_key(&np) && !self.is_descendant_of(np, go));
        match valid_parent {
            Some(p) => {
                self.record_before(p);
                let slot = self.slot(go) as usize;
                let p_slot = self.slot(p);
                self.tf.parent[slot] = p_slot;
                if let Some(parent) = self.objects.get_mut(&p) {
                    parent.children.push(go);
                }
                self.tf.dirty[slot].set(false);
                self.mark_dirty(go);
                self.bump();
                self.note_change(TypeId::of::<SubtreeChange>(), go);
            }
            None => {
                self.roots.push(go);
            }
        }
    }

    pub(crate) fn is_id_used(&self, id: ObjectId) -> bool {
        self.objects.contains_key(&id) || self.components.contains_key(&id) || self.transforms.contains_key(&id)
    }

    pub fn get(&self, id: ObjectId) -> Option<&GameObject> {
        self.objects.get(&id)
    }
    pub fn get_mut(&mut self, id: ObjectId) -> Option<&mut GameObject> {
        self.record_before(id);
        self.meta_version = self.meta_version.wrapping_add(1).max(1);
        self.content_version = self.content_version.wrapping_add(1).max(1);
        self.note_change(TypeId::of::<GameObject>(), id);
        self.objects.get_mut(&id)
    }
    pub fn is_alive(&self, id: ObjectId) -> bool {
        self.objects.contains_key(&id)
    }
    /// The first active object with this name, in creation order (lazily indexed for >32 objects, backlog C-2.3).
    pub fn find_by_name(&self, name: &str) -> Option<ObjectId> {
        if self.order.len() <= 32 {
            return self
                .order
                .iter()
                .copied()
                .find(|&id| self.objects[&id].name == name && self.active_in_hierarchy(id));
        }
        {
            let mut idx = self.name_index.borrow_mut();
            if idx.0 != self.meta_version {
                idx.1.clear();
                for &id in &self.order {
                    if let Some(g) = self.objects.get(&id) {
                        idx.1.entry(g.name.clone()).or_default().push(id);
                    }
                }
                idx.0 = self.meta_version;
            }
        }
        let idx = self.name_index.borrow();
        let list = idx.1.get(name)?;
        list.iter().copied().find(|&id| self.active_in_hierarchy(id))
    }
    pub fn roots(&self) -> &[ObjectId] {
        &self.roots
    }
    /// Objects in creation order (stable; used by systems).
    pub fn objects(&self) -> &[ObjectId] {
        &self.order
    }

    pub fn set_active(&mut self, id: ObjectId, active: bool) {
        if self.objects.get(&id).is_some_and(|go| go.active_self != active) {
            self.record_before(id);
            if let Some(go) = self.objects.get_mut(&id) {
                go.active_self = active;
            }
            self.active_version += 1;
            self.content_version = self.content_version.wrapping_add(1).max(1);
            self.note_change(TypeId::of::<SubtreeChange>(), id);
        }
    }

    /// Active and every ancestor active. Cached until an object is (de)activated or the hierarchy changes.
    pub fn active_in_hierarchy(&self, id: ObjectId) -> bool {
        self.objects.get(&id).is_some_and(|go| self.active_in_hierarchy_of(go))
    }

    /// [`Scene::active_in_hierarchy`] for an object already looked up (saves the id lookup in hot loops).
    pub fn active_in_hierarchy_of(&self, go: &GameObject) -> bool {
        let (stamp, value) = go.active_cache.get();
        if stamp == self.active_version {
            return value;
        }
        let v = go.active_self && self.tf.parent_owner(go.slot).is_none_or(|p| self.active_in_hierarchy(p));
        go.active_cache.set((self.active_version, v));
        v
    }

    /// Deferred until [`Scene::flush_destroyed`].
    pub fn destroy(&mut self, id: ObjectId) {
        if let Some(go) = self.objects.get_mut(&id)
            && !go.pending_destroy
        {
            go.pending_destroy = true;
            self.pending_destroy.push(id);
        }
    }

    pub fn destroy_immediate(&mut self, id: ObjectId) {
        if self.objects.contains_key(&id) {
            self.record_subtree_before(id);
            let mut removed = Vec::new();
            let mut seen = FastSet::default();
            self.unlink(id, &mut removed, &mut seen, false, true);
            self.free_unlinked(&removed);
        }
    }

    /// Destroys a batch of objects immediately with a single `roots`/`children`/`order`/column compaction pass
    /// (eliminates O(K * N) loops of `destroy_immediate`, backlog C-2.2).
    pub fn destroy_immediate_batch(&mut self, ids: &[ObjectId]) {
        if ids.is_empty() {
            return;
        }
        if ids.len() == 1 {
            self.destroy_immediate(ids[0]);
            return;
        }
        self.destroy_batch_inner(ids);
    }

    pub fn flush_destroyed(&mut self) {
        let ids = std::mem::take(&mut self.pending_destroy);
        if ids.is_empty() {
            return;
        }
        self.destroy_batch_inner(&ids);
    }

    fn destroy_batch_inner(&mut self, ids: &[ObjectId]) {
        for &id in ids {
            if self.objects.contains_key(&id) {
                self.record_subtree_before(id);
            }
        }
        let mut removed = Vec::with_capacity(ids.len());
        let mut seen = FastSet::default();
        let mut detach_roots = false;
        let mut dirty_parents: FastSet<ObjectId> = FastSet::default();
        for &id in ids {
            if self.objects.contains_key(&id) && !seen.contains(&id) {
                let parent = self.tf.parent_owner(self.objects[&id].slot);
                match parent {
                    Some(p) => {
                        dirty_parents.insert(p);
                    }
                    None => detach_roots = true,
                }
                self.unlink(id, &mut removed, &mut seen, true, false);
            }
        }
        if detach_roots {
            self.roots.retain(|r| !seen.contains(r));
        }
        for p in dirty_parents {
            if !seen.contains(&p)
                && let Some(pg) = self.objects.get_mut(&p)
            {
                pg.children.retain(|c| !seen.contains(c));
            }
        }
        self.free_unlinked(&removed);
    }

    /// Detaches `id` and its subtree (children first, listeners notified) and appends them to `out`.
    fn unlink(
        &mut self,
        id: ObjectId,
        out: &mut Vec<ObjectId>,
        seen: &mut FastSet<ObjectId>,
        clearing: bool,
        detach_parent: bool,
    ) {
        if self.listener.is_some() {
            let kids = self.objects[&id].children.clone();
            for k in kids {
                if self.objects.contains_key(&k) && !seen.contains(&k) {
                    self.unlink(k, out, seen, clearing, false);
                }
            }
            let comps = self.objects[&id].components.clone();
            let tid = self.tf.id[self.objects[&id].slot as usize];
            self.notify(|l, s| {
                l.on_component_removing(s, tid);
                for c in comps {
                    l.on_component_removing(s, c);
                }
                l.on_object_destroying(s, id);
            });
        } else {
            // Fast path without listener: avoid cloning `children`/`components` per node (backlog C-2.2).
            let mut stack: Vec<(ObjectId, bool)> = vec![(id, false)];
            while let Some((cur, visited)) = stack.pop() {
                if visited {
                    if seen.insert(cur) {
                        out.push(cur);
                    }
                    continue;
                }
                if seen.contains(&cur) || !self.objects.contains_key(&cur) {
                    continue;
                }
                stack.push((cur, true));
                let kids = &self.objects[&cur].children;
                for &k in kids.iter().rev() {
                    if !seen.contains(&k) {
                        stack.push((k, false));
                    }
                }
            }
            if detach_parent && let Some(g) = self.objects.get(&id) {
                let parent = self.tf.parent_owner(g.slot);
                match parent {
                    Some(p) => {
                        if let Some(pg) = self.objects.get_mut(&p) {
                            pg.children.retain(|&c| c != id);
                        }
                    }
                    None if !clearing => self.roots.retain(|&r| r != id),
                    None => {}
                }
            }
            return;
        }
        if detach_parent {
            let parent = self.tf.parent_owner(self.objects[&id].slot);
            match parent {
                Some(p) => {
                    if let Some(pg) = self.objects.get_mut(&p) {
                        pg.children.retain(|&c| c != id);
                    }
                }
                None if !clearing => self.roots.retain(|&r| r != id),
                None => {}
            }
        }
        seen.insert(id);
        out.push(id);
    }

    fn free_unlinked(&mut self, removed: &[ObjectId]) {
        if removed.is_empty() {
            return;
        }
        let gone: FastSet<ObjectId> = removed.iter().copied().collect();
        self.order.retain(|id| !gone.contains(id));
        if !self.pending_destroy.is_empty() {
            self.pending_destroy.retain(|id| !gone.contains(id));
        }
        let mut dirty_families: FastSet<&'static str> = FastSet::default();
        if removed.len() <= 32 {
            for id in removed {
                let Some(go) = self.objects.remove(id) else { continue };
                self.transforms.remove(&self.tf.id[go.slot as usize]);
                self.tf.release(go.slot);
                for c in go.components {
                    if let Some(s) = self.components.remove(&c) {
                        if let Some(fam) = self.column_families[s.col as usize] {
                            dirty_families.insert(fam);
                        }
                        if let Some(moved) = self.columns[s.col as usize].swap_remove(s.row as usize)
                            && let Some(ms) = self.components.get_mut(&moved)
                        {
                            ms.row = s.row;
                        }
                    }
                }
            }
        } else {
            let mut dead: FastSet<ObjectId> = FastSet::default();
            let mut cols: Vec<u32> = Vec::new();
            for id in removed {
                let Some(go) = self.objects.remove(id) else { continue };
                self.transforms.remove(&self.tf.id[go.slot as usize]);
                self.tf.release(go.slot);
                for c in go.components {
                    if let Some(s) = self.components.remove(&c) {
                        dead.insert(c);
                        if !cols.contains(&s.col) {
                            cols.push(s.col);
                            if let Some(fam) = self.column_families[s.col as usize] {
                                dirty_families.insert(fam);
                            }
                        }
                    }
                }
            }
            // One compaction pass per affected column.
            for col in cols {
                self.columns[col as usize].retain(&mut |c| !dead.contains(&c));
                self.reindex_column(col);
            }
        }
        for fam in dirty_families {
            self.bump_family(Some(fam));
        }
        self.meta_version = self.meta_version.wrapping_add(1).max(1);
        for &id in removed {
            self.note_change(TypeId::of::<StructureChange>(), id);
        }
        self.bump();
    }

    pub fn clear(&mut self) {
        self.record_all_before();
        let roots = std::mem::take(&mut self.roots);
        let mut removed = Vec::with_capacity(self.order.len());
        let mut seen = FastSet::default();
        for r in roots {
            if self.objects.contains_key(&r) && !seen.contains(&r) {
                self.unlink(r, &mut removed, &mut seen, true, false);
            }
        }
        self.free_unlinked(&removed);
        self.pending_destroy.clear();
        self.namespace_next.clear();
        self.settings = SceneSettings::default();
        self.active_scene_handle = 0;
        self.world_origin = [0.0; 3];
        for v in &mut self.column_versions {
            *v = v.wrapping_add(1).max(1);
        }
        self.bump();
    }

    /// Assigns `scene_handle` to `root` and all its descendants.
    pub fn set_scene_handle_recursive(&mut self, root: ObjectId, handle: i32) {
        if !self.is_alive(root) {
            return;
        }
        let mut stack = vec![root];
        while let Some(id) = stack.pop() {
            if let Some(go) = self.objects.get_mut(&id) {
                go.scene_handle = handle;
                stack.extend(go.children.iter().copied());
            }
        }
    }

    /// Marks the top-level root subtree containing `go` as persistent across single-scene loads.
    pub fn set_dont_destroy_on_load(&mut self, go: ObjectId) {
        if !self.is_alive(go) {
            return;
        }
        let mut root = go;
        while let Some(parent) = self.transform(root).parent() {
            if !self.is_alive(parent) {
                break;
            }
            root = parent;
        }
        self.set_scene_handle_recursive(root, DONT_DESTROY_SCENE);
    }

    /// Returns whether any alive root object is marked `DontDestroyOnLoad`.
    pub fn has_dont_destroy(&self) -> bool {
        self.roots.iter().any(|id| self.objects.get(id).is_some_and(|g| g.scene_handle == DONT_DESTROY_SCENE))
    }

    /// Immediately destroys all root subtrees belonging to scene `handle`.
    pub fn destroy_scene_objects(&mut self, handle: i32) {
        let targets: Vec<ObjectId> = self
            .roots
            .iter()
            .copied()
            .filter(|id| self.objects.get(id).is_some_and(|g| g.scene_handle == handle))
            .collect();
        self.destroy_roots_batch(&targets);
    }

    /// Immediately destroys all root subtrees except persistent (`DontDestroyOnLoad`) objects.
    pub fn destroy_non_persistent(&mut self) {
        let targets: Vec<ObjectId> = self
            .roots
            .iter()
            .copied()
            .filter(|id| self.objects.get(id).is_some_and(|g| g.scene_handle != DONT_DESTROY_SCENE))
            .collect();
        self.destroy_roots_batch(&targets);
    }

    fn destroy_roots_batch(&mut self, targets: &[ObjectId]) {
        if targets.is_empty() {
            return;
        }
        for &id in targets {
            if self.objects.contains_key(&id) {
                self.record_subtree_before(id);
            }
        }
        let mut removed = Vec::with_capacity(targets.len());
        let mut seen = FastSet::default();
        for &id in targets {
            if self.objects.contains_key(&id) && !seen.contains(&id) {
                self.unlink(id, &mut removed, &mut seen, true, false);
            }
        }
        self.roots.retain(|r| !seen.contains(r));
        self.free_unlinked(&removed);
    }

    // ------------------------------------------------------------------ components

    /// Adds a component by type name ("Transform" returns the existing Transform id).
    /// UI components (`UIImage`, `UIText`, `UIButton`, `UIToggle`, `UISlider`) ensure the object has a `RectTransform`
    /// first so the editor, CLI, remote RPC and scripts create renderable UI elements alike.
    pub fn add_component(&mut self, go: ObjectId, type_name: &str) -> Option<ObjectId> {
        if type_name == Transform::TYPE_NAME {
            return self.objects.get(&go).map(|g| self.tf.id[g.slot as usize]);
        }
        let Some(c) = ComponentRegistry::create(type_name) else {
            log_warn!("Unknown component type '{type_name}'");
            return None;
        };
        let needs_rect = matches!(type_name, "UIImage" | "UIText" | "UIButton" | "UIToggle" | "UISlider");
        if needs_rect
            && self.objects.contains_key(&go)
            && self.find_component_by_name(go, "RectTransform").is_none()
            && let Some(rt) = ComponentRegistry::create("RectTransform")
        {
            self.add_component_boxed(go, rt);
        }
        self.add_component_boxed(go, c)
    }

    /// Adds a typed component directly into its dense column without heap boxing (backlog C-2.3).
    pub fn add<T: Component>(&mut self, go: ObjectId, c: T) -> Option<ObjectId> {
        let seq = self.objects.get(&go)?.seq;
        self.record_before(go);
        let id = resolve_wanted_id(self, NULL_ID);
        let tid = TypeId::of::<T>();
        let fam = c.family();
        let col = match self.column_of.get(&tid) {
            Some(&col) => col,
            None => {
                let col = self.columns.len() as u32;
                let tname = c.type_name();
                self.columns.push(Box::new(TypedColumn::<T>::new()));
                self.column_families.push(fam);
                self.column_versions.push(1);
                self.column_of.insert(tid, col);
                self.column_by_name.insert(tname, col);
                col
            }
        };
        let comp_order = self.next_comp_order;
        self.next_comp_order += 1;
        let row = self.columns[col as usize]
            .as_any_mut()
            .downcast_mut::<TypedColumn<T>>()
            .expect("column type matches TypeId")
            .push_value(id, go, (seq, comp_order), c);
        self.components.insert(id, Slot { col, row });
        if let Some(obj) = self.objects.get_mut(&go) {
            obj.components.push(id);
        }
        self.bump_column(col);
        self.bump_family(fam);
        self.bump();
        self.note_change(TypeId::of::<StructureChange>(), go);
        self.notify(|l, s| l.on_component_added(s, id));
        Some(id)
    }

    pub fn add_component_boxed(&mut self, go: ObjectId, data: Box<dyn Component>) -> Option<ObjectId> {
        self.add_component_with_id(go, NULL_ID, data)
    }

    /// Adds a component with a specific id (delta restore); falls back to a fresh id if zero or in use.
    pub fn add_component_with_id(
        &mut self,
        go: ObjectId,
        wanted: ObjectId,
        data: Box<dyn Component>,
    ) -> Option<ObjectId> {
        let seq = self.objects.get(&go)?.seq;
        self.record_before(go);
        let id = resolve_wanted_id(self, wanted);
        let tid = data.as_ref().type_id_dyn();
        let fam = data.family();
        let col = match self.column_of.get(&tid) {
            Some(&c) => c,
            None => {
                let c = self.columns.len() as u32;
                let tname = data.type_name();
                self.columns.push(data.new_column());
                self.column_families.push(fam);
                self.column_versions.push(1);
                self.column_of.insert(tid, c);
                self.column_by_name.insert(tname, c);
                c
            }
        };
        let column = self.columns[col as usize].as_mut();
        let comp_order = self.next_comp_order;
        self.next_comp_order += 1;
        let row = data.push_into(column, id, go, (seq, comp_order));
        self.components.insert(id, Slot { col, row });
        if let Some(obj) = self.objects.get_mut(&go) {
            obj.components.push(id);
        }
        self.bump_column(col);
        self.bump_family(fam);
        self.bump();
        self.note_change(TypeId::of::<StructureChange>(), go);
        self.notify(|l, s| l.on_component_added(s, id));
        Some(id)
    }

    /// Immediate (the Transform cannot be removed).
    pub fn remove_component(&mut self, id: ObjectId) {
        let Some(slot) = self.components.get(&id).copied() else {
            return;
        };
        let owner = self.columns[slot.col as usize].entry(slot.row as usize).owner;
        self.record_before(owner);
        self.notify(|l, s| l.on_component_removing(s, id));
        let Some(slot) = self.components.remove(&id) else { return };
        let fam = self.column_families[slot.col as usize];
        let owner = self.columns[slot.col as usize].entry(slot.row as usize).owner;
        if let Some(moved) = self.columns[slot.col as usize].swap_remove(slot.row as usize)
            && let Some(ms) = self.components.get_mut(&moved)
        {
            ms.row = slot.row;
        }
        if let Some(obj) = self.objects.get_mut(&owner) {
            obj.components.retain(|&c| c != id);
        }
        self.bump_column(slot.col);
        self.bump_family(fam);
        self.bump();
        self.note_change(TypeId::of::<StructureChange>(), owner);
    }

    /// Moves a component up (-1) or down (+1) in its object's list; the Transform always stays first.
    pub fn move_component(&mut self, id: ObjectId, delta: i32) -> bool {
        let Some(slot) = self.components.get(&id).copied() else { return false };
        let owner = self.columns[slot.col as usize].entry(slot.row as usize).owner;
        let (i, j) = {
            let list = &self.objects[&owner].components;
            let Some(i) = list.iter().position(|&c| c == id) else { return false };
            let j = i as i64 + delta as i64;
            if j < 0 || j >= list.len() as i64 {
                return false;
            }
            (i, j as usize)
        };
        self.record_before(owner);
        let Some(owner_obj) = self.objects.get_mut(&owner) else { return false };
        owner_obj.components.swap(i, j);
        let owner_seq = owner_obj.seq;
        // Reassign monotonic keys for this owner's components in the affected column(s) in O(k log n).
        let same_col_rows: Vec<(u32, usize)> = owner_obj
            .components
            .iter()
            .filter_map(|&cid| {
                let s = self.components.get(&cid)?;
                (s.col == slot.col).then_some((s.col, s.row as usize))
            })
            .collect();
        let other_id = owner_obj.components[i];
        let other_col = self.components.get(&other_id).map(|s| s.col);
        let other_col_rows: Vec<(u32, usize)> = if let Some(oc) = other_col.filter(|&c| c != slot.col) {
            owner_obj
                .components
                .iter()
                .filter_map(|&cid| {
                    let s = self.components.get(&cid)?;
                    (s.col == oc).then_some((s.col, s.row as usize))
                })
                .collect()
        } else {
            Vec::new()
        };
        for (col, row) in same_col_rows.into_iter().chain(other_col_rows) {
            let k = self.next_comp_order;
            self.next_comp_order += 1;
            self.columns[col as usize].set_key(row, (owner_seq, k));
        }
        self.bump_family(self.column_families[slot.col as usize]);
        if let Some(oc) = other_col {
            self.bump_family(self.column_families[oc as usize]);
        }
        self.bump();
        self.note_change(TypeId::of::<StructureChange>(), owner);
        true
    }

    pub fn component(&self, id: ObjectId) -> Option<&ComponentEntry> {
        let s = self.components.get(&id)?;
        Some(self.columns[s.col as usize].entry(s.row as usize))
    }
    pub fn component_mut(&mut self, id: ObjectId) -> Option<&mut ComponentEntry> {
        let s = *self.components.get(&id)?;
        if !self.recorders.is_empty() {
            let owner = self.columns[s.col as usize].entry(s.row as usize).owner;
            self.record_before(owner);
        }
        self.bump_column(s.col);
        if !self.change_logs.is_empty() {
            let ty = self.columns[s.col as usize].entry(s.row as usize).data.type_id_dyn();
            self.note_change(ty, id);
        }
        Some(self.columns[s.col as usize].entry_mut(s.row as usize))
    }
    /// The owner of a component or Transform id.
    pub fn component_owner(&self, id: ObjectId) -> Option<ObjectId> {
        self.component(id).map(|e| e.owner).or_else(|| self.transforms.get(&id).copied())
    }
    pub fn get_as<T: Component>(&self, id: ObjectId) -> Option<&T> {
        let s = self.components.get(&id)?;
        let col = self.columns[s.col as usize].as_any().downcast_ref::<TypedColumn<T>>()?;
        Some(&col.entries[s.row as usize].data)
    }
    pub fn get_as_mut<T: Component>(&mut self, id: ObjectId) -> Option<&mut T> {
        let s = *self.components.get(&id)?;
        if !self.recorders.is_empty() {
            let owner = self.columns[s.col as usize].entry(s.row as usize).owner;
            self.record_before(owner);
        }
        self.bump_column(s.col);
        self.note_change(TypeId::of::<T>(), id);
        let col = self.columns[s.col as usize].as_any_mut().downcast_mut::<TypedColumn<T>>()?;
        Some(&mut col.entries[s.row as usize].data)
    }
    /// The first component of type `T` on `go`.
    pub fn find_component<T: Component>(&self, go: ObjectId) -> Option<ObjectId> {
        let col = *self.column_of.get(&TypeId::of::<T>())?;
        self.objects.get(&go)?.components.iter().copied().find(|c| self.components[c].col == col)
    }
    pub fn find_component_by_name(&self, go: ObjectId, type_name: &str) -> Option<ObjectId> {
        let g = self.objects.get(&go)?;
        if type_name == Transform::TYPE_NAME {
            return Some(self.tf.id[g.slot as usize]);
        }
        g.components.iter().copied().find(|&c| self.component(c).is_some_and(|e| e.data.type_name() == type_name))
    }

    /// Component ids of exact built-in type `type_name` (or `"Transform"`) in object order, optionally filtering to
    /// active-in-hierarchy owners. O(1) column lookup via `column_by_name` (backlog C-2.3).
    pub fn component_ids_by_name(&self, type_name: &str, include_inactive: bool) -> Vec<ObjectId> {
        if type_name == Transform::TYPE_NAME {
            return self
                .order
                .iter()
                .filter_map(|&go| {
                    let g = self.objects.get(&go)?;
                    if !include_inactive && !self.active_in_hierarchy_of(g) {
                        return None;
                    }
                    Some(self.tf.id[g.slot as usize])
                })
                .collect();
        }
        let Some(&col_idx) = self.column_by_name.get(type_name) else {
            return Vec::new();
        };
        let col = &self.columns[col_idx as usize];
        if col.is_empty() {
            return Vec::new();
        }
        let ids = col.ordered_ids();
        if include_inactive {
            return ids.to_vec();
        }
        let mut out = Vec::with_capacity(ids.len());
        for &cid in ids.iter() {
            if let Some(slot) = self.components.get(&cid) {
                let owner = col.entry(slot.row as usize).owner;
                if self.active_in_hierarchy(owner) {
                    out.push(cid);
                }
            }
        }
        out
    }

    /// First component id of exact built-in type `type_name` (or `"Transform"`) in object order.
    pub fn first_component_id_by_name(&self, type_name: &str, include_inactive: bool) -> Option<ObjectId> {
        if type_name == Transform::TYPE_NAME {
            for &go in &self.order {
                let Some(g) = self.objects.get(&go) else { continue };
                if include_inactive || self.active_in_hierarchy_of(g) {
                    return Some(self.tf.id[g.slot as usize]);
                }
            }
            return None;
        }
        let &col_idx = self.column_by_name.get(type_name)?;
        let col = &self.columns[col_idx as usize];
        if col.is_empty() {
            return None;
        }
        let ids = col.ordered_ids();
        if include_inactive {
            return ids.first().copied();
        }
        for &cid in ids.iter() {
            if let Some(slot) = self.components.get(&cid) {
                let owner = col.entry(slot.row as usize).owner;
                if self.active_in_hierarchy(owner) {
                    return Some(cid);
                }
            }
        }
        None
    }

    /// Active-in-hierarchy object ids matching `tag`, in scene order (lazily indexed for >32 objects, backlog C-2.3).
    pub fn object_ids_by_tag(&self, tag: &str) -> Vec<ObjectId> {
        if self.order.len() <= 32 {
            let mut out = Vec::new();
            for &go in &self.order {
                if let Some(g) = self.objects.get(&go)
                    && g.tag == tag
                    && self.active_in_hierarchy_of(g)
                {
                    out.push(go);
                }
            }
            return out;
        }
        {
            let mut idx = self.tag_index.borrow_mut();
            if idx.0 != self.meta_version {
                idx.1.clear();
                for &id in &self.order {
                    if let Some(g) = self.objects.get(&id) {
                        idx.1.entry(g.tag.clone()).or_default().push(id);
                    }
                }
                idx.0 = self.meta_version;
            }
        }
        let idx = self.tag_index.borrow();
        let Some(list) = idx.1.get(tag) else {
            return Vec::new();
        };
        list.iter().copied().filter(|&id| self.active_in_hierarchy(id)).collect()
    }
    pub fn get_component<T: Component>(&self, go: ObjectId) -> Option<&T> {
        self.get_as(self.find_component::<T>(go)?)
    }
    pub fn get_component_mut<T: Component>(&mut self, go: ObjectId) -> Option<&mut T> {
        let id = self.find_component::<T>(go)?;
        self.get_as_mut(id)
    }

    // ------------------------------------------------------------------ per-type storage

    fn column<T: Component>(&self) -> Option<&TypedColumn<T>> {
        let c = *self.column_of.get(&TypeId::of::<T>())?;
        self.columns[c as usize].as_any().downcast_ref()
    }

    /// Points the slots of every row in `col` at its current physical row.
    fn reindex_column(&mut self, col: u32) {
        let components = &mut self.components;
        self.columns[col as usize].for_each_row(&mut |id, row| {
            if let Some(s) = components.get_mut(&id) {
                s.row = row;
            }
        });
    }

    /// Every component of exact type `T` with its bookkeeping, in object order.
    pub fn entries<T: Component>(&self) -> Entries<'_, T> {
        self.column::<T>().map_or_else(Entries::empty, TypedColumn::entries_iter)
    }
    /// Mutable [`Scene::entries`] in object order; the set and order of components cannot change through it.
    pub fn entries_mut<T: Component>(&mut self) -> &mut [ComponentEntry<T>] {
        self.record_all_of_type_before::<T>();
        self.note_all_changed(TypeId::of::<T>());
        let Some(&c) = self.column_of.get(&TypeId::of::<T>()) else {
            return &mut [];
        };
        self.bump_column(c);
        if self.columns[c as usize].sync_order() {
            self.reindex_column(c);
        }
        self.columns[c as usize].as_any_mut().downcast_mut::<TypedColumn<T>>().map_or(&mut [], |col| &mut col.entries)
    }

    /// Ids of every component of exact type `T` in object order.
    pub fn view<T: Component>(&self) -> ComponentView<'_> {
        let Some(&c) = self.column_of.get(&TypeId::of::<T>()) else {
            return ComponentView::empty();
        };
        ComponentView::borrowed(self.columns[c as usize].ordered_ids())
    }

    /// `(object, component)` for every object with a `T`, its first one (what [`Scene::find_component`] returns), in
    /// object order. Costs the number of `T` components, not a walk over every object.
    pub fn first_of_each<T: Component>(&self) -> Vec<(ObjectId, ObjectId)> {
        let mut out: Vec<(ObjectId, ObjectId)> = Vec::new();
        for e in self.entries::<T>() {
            // A column lists an object's components together, in their order on the object.
            if out.last().is_none_or(|&(o, _)| o != e.owner) {
                out.push((e.owner, e.id));
            }
        }
        out
    }

    /// Every component of type `T` with its id, in object order.
    pub fn iter<T: Component>(&self) -> impl Iterator<Item = (ObjectId, &T)> + '_ {
        self.entries::<T>().map(|e| (e.id, &e.data))
    }

    /// Ids of every component whose [`Component::family`] is `family` ("Collider", "Joint", ...), in object order.
    /// Invalidated only when a component of `family` changes, and sorted directly by pre-stored `OrderKey` without
    /// hash lookups or linear scans (backlog C-2.3).
    pub fn view_family(&self, family: &'static str) -> Ref<'_, [ObjectId]> {
        let fam_ver = self.family_versions.get(family).copied().unwrap_or(0);
        {
            let mut fams = self.families.borrow_mut();
            let fresh = fams.get(family).is_some_and(|(ver, _)| *ver == fam_ver);
            if !fresh {
                let mut keyed: Vec<(crate::storage::OrderKey, ObjectId)> = Vec::new();
                for (c, &cfam) in self.columns.iter().zip(&self.column_families) {
                    if cfam == Some(family) && !c.is_empty() {
                        c.for_each_key_id(&mut |key, id| keyed.push((key, id)));
                    }
                }
                keyed.sort_unstable_by_key(|&(k, _)| k);
                let items: Vec<ObjectId> = keyed.into_iter().map(|(_, id)| id).collect();
                fams.insert(family, (fam_ver, items));
            }
        }
        Ref::map(self.families.borrow(), |f| f[family].1.as_slice())
    }

    // ------------------------------------------------------------------ transforms

    pub fn transform(&self, go: ObjectId) -> TransformRef<'_> {
        let g = &self.objects[&go];
        TransformRef {
            values: self.tf.values(g.slot),
            parent: self.tf.parent_owner(g.slot),
            children: &g.children,
            version: self.tf.version[g.slot as usize],
        }
    }

    /// Mutable local values; written back and the subtree marked dirty only if modified when the guard drops.
    pub fn transform_mut(&mut self, go: ObjectId) -> TransformMut<'_> {
        self.record_before(go);
        let slot = self.objects.get(&go).expect("transform_mut on a dead object").slot;
        let values = self.tf.values(slot);
        TransformMut { scene: self, go, slot, values, orig: values }
    }

    fn slot(&self, go: ObjectId) -> u32 {
        self.objects[&go].slot
    }
    fn parent_of(&self, go: ObjectId) -> Option<ObjectId> {
        self.tf.parent_owner(self.slot(go))
    }

    pub fn mark_dirty(&mut self, go: ObjectId) {
        let Some(g) = self.objects.get(&go) else { return };
        let s = g.slot as usize;
        self.content_version = self.content_version.wrapping_add(1).max(1);
        self.tf.any_dirty.set(true);
        self.tf.version[s] = self.tf.version[s].wrapping_add(1);
        // A dirty transform's descendants are dirty already (cleaned only after their parent), and logged
        // since they were last read.
        if self.tf.dirty[s].replace(true) || g.children.is_empty() {
            self.note_change(TypeId::of::<Transform>(), go); // the usual case: nothing below to mark
            return;
        }
        // Depth first, parents before children, without recursion or copying child lists (the stack is reused).
        let mut stack = std::mem::take(&mut self.dirty_stack);
        stack.extend(g.children.iter().rev());
        self.note_change(TypeId::of::<Transform>(), go);
        while let Some(go) = stack.pop() {
            let Some(g) = self.objects.get(&go) else { continue };
            let s = g.slot as usize;
            self.tf.version[s] = self.tf.version[s].wrapping_add(1);
            if !self.tf.dirty[s].replace(true) {
                stack.extend(g.children.iter().rev());
            }
            self.note_change(TypeId::of::<Transform>(), go);
        }
        self.dirty_stack = stack;
    }

    pub fn local_to_world(&self, go: ObjectId) -> Mat4 {
        self.tf.world_of(self.slot(go))
    }

    /// Brings every stale world matrix up to date in one pass over the transform arrays (systems that read many
    /// world matrices call this first, so the per-object reads afterwards find them clean).
    pub fn update_world_matrices(&self) {
        self.tf.update_all();
    }

    pub fn world_to_local(&self, go: ObjectId) -> Mat4 {
        self.local_to_world(go).inverse()
    }

    /// Inverse transpose of the world matrix (normals), cached until the transform moves.
    pub fn normal_matrix(&self, go: ObjectId) -> Mat4 {
        self.normal_at_slot(self.slot(go))
    }

    /// [`Scene::local_to_world`] by transform slot ([`GameObject::transform_slot`]): no id lookup.
    pub fn world_at_slot(&self, slot: u32) -> Mat4 {
        self.tf.world_of(slot)
    }

    /// [`Scene::normal_matrix`] by transform slot ([`GameObject::transform_slot`]): no id lookup.
    pub fn normal_at_slot(&self, s: u32) -> Mat4 {
        let w = self.tf.world_of(s);
        let i = s as usize;
        if self.tf.normal_version[i].get() != self.tf.version[i] {
            self.tf.normal[i].set(w.inverse().transposed());
            self.tf.normal_version[i].set(self.tf.version[i]);
        }
        self.tf.normal[i].get()
    }

    pub fn position(&self, go: ObjectId) -> Vec3 {
        self.local_to_world(go).translation()
    }
    /// World position, rotation and X scale (mirroring folded in, like [`Scene::lossy_scale`]) by transform slot: one
    /// world matrix update and no id lookups (bulk transform reads).
    pub fn world_pose_at_slot(&self, s: u32) -> (Vec3, Quat, f32) {
        let w = self.tf.world_of(s);
        let m = &w.m;
        let (r0, r1, r2) = (
            Vec3::new(m[0][0], m[0][1], m[0][2]),
            Vec3::new(m[1][0], m[1][1], m[1][2]),
            Vec3::new(m[2][0], m[2][1], m[2][2]),
        );
        let sx = if r0.cross(r1).dot(r2) < 0.0 { -r0.length() } else { r0.length() };
        (w.translation(), self.tf.world_rotation[s as usize].get(), sx)
    }
    pub fn rotation(&self, go: ObjectId) -> Quat {
        let s = self.slot(go);
        self.tf.world_of(s);
        self.tf.world_rotation[s as usize].get()
    }
    pub fn lossy_scale(&self, go: ObjectId) -> Vec3 {
        self.local_to_world(go).decompose().2
    }
    pub fn forward(&self, go: ObjectId) -> Vec3 {
        self.rotation(go).rotate(Vec3::FORWARD)
    }
    pub fn right(&self, go: ObjectId) -> Vec3 {
        self.rotation(go).rotate(Vec3::RIGHT)
    }
    pub fn up(&self, go: ObjectId) -> Vec3 {
        self.rotation(go).rotate(Vec3::UP)
    }

    pub fn set_position(&mut self, go: ObjectId, p: Vec3) {
        let local = match self.parent_of(go) {
            Some(parent) => self.local_to_world(parent).inverse().transform_point(p),
            None => p,
        };
        self.transform_mut(go).local_position = local;
    }

    pub fn set_rotation(&mut self, go: ObjectId, q: Quat) {
        let local = match self.parent_of(go) {
            Some(parent) => (self.rotation(parent).inverse() * q).normalized(),
            None => q,
        };
        self.transform_mut(go).local_rotation = local;
    }

    /// World position and rotation together (one update of the children instead of two).
    pub fn set_world_pose(&mut self, go: ObjectId, p: Vec3, q: Quat) {
        let (lp, lq) = match self.parent_of(go) {
            Some(parent) => (
                self.local_to_world(parent).inverse().transform_point(p),
                (self.rotation(parent).inverse() * q).normalized(),
            ),
            None => (p, q),
        };
        let mut t = self.transform_mut(go);
        t.local_position = lp;
        t.local_rotation = lq;
    }

    pub fn set_euler_angles(&mut self, go: ObjectId, deg: Vec3) {
        self.transform_mut(go).local_rotation = Quat::euler(deg);
    }

    pub fn is_descendant_of(&self, go: ObjectId, other: ObjectId) -> bool {
        let mut t = self.parent_of(go);
        while let Some(p) = t {
            if p == other {
                return true;
            }
            t = self.parent_of(p);
        }
        false
    }

    pub fn sibling_index(&self, go: ObjectId) -> Option<usize> {
        let list = match self.parent_of(go) {
            Some(p) => &self.objects[&p].children,
            None => &self.roots,
        };
        list.iter().position(|&c| c == go)
    }

    /// Reparents `go`. `index` `None` appends. With `keep_world` the world pose is preserved.
    pub fn set_parent(&mut self, go: ObjectId, new_parent: Option<ObjectId>, keep_world: bool, index: Option<usize>) {
        if let Some(np) = new_parent
            && (np == go || !self.objects.contains_key(&np) || self.is_descendant_of(np, go))
        {
            return; // cycle
        }
        let old_parent = self.parent_of(go);
        self.record_before(go);
        match old_parent {
            Some(p) => self.record_before(p),
            None => self.record_roots_before(),
        }
        match new_parent {
            Some(p) => self.record_before(p),
            None => self.record_roots_before(),
        }
        let world = keep_world.then(|| self.local_to_world(go));
        match old_parent {
            Some(p) => {
                if let Some(parent) = self.objects.get_mut(&p) {
                    let ch = &mut parent.children;
                    if ch.last() == Some(&go) {
                        ch.pop();
                    } else {
                        ch.retain(|&c| c != go);
                    }
                }
            }
            None => {
                if self.roots.last() == Some(&go) {
                    self.roots.pop();
                } else {
                    self.roots.retain(|&r| r != go);
                }
            }
        }
        let slot = self.slot(go) as usize;
        self.tf.parent[slot] = new_parent.map_or(NO_SLOT, |p| self.slot(p));
        let list = match new_parent.and_then(|p| self.objects.get_mut(&p)) {
            Some(parent) => &mut parent.children,
            None => &mut self.roots,
        };
        let at = index.filter(|&i| i <= list.len()).unwrap_or(list.len());
        list.insert(at, go);
        if let Some(world) = world {
            let local = match new_parent {
                Some(p) => world * self.local_to_world(p).inverse(),
                None => world,
            };
            let (t, r, s) = local.decompose();
            self.tf.local_position[slot] = t;
            self.tf.local_rotation[slot] = r;
            self.tf.local_scale[slot] = s;
        }
        // Force the subtree dirty even if this transform was dirty already (its parent changed).
        self.tf.dirty[slot].set(false);
        self.mark_dirty(go);
        self.bump();
        self.note_change(TypeId::of::<SubtreeChange>(), go);
    }
}

/// `TypeId` of the concrete type behind a `dyn Component`.
trait TypeIdDyn {
    fn type_id_dyn(&self) -> TypeId;
}
impl TypeIdDyn for dyn Component {
    fn type_id_dyn(&self) -> TypeId {
        (self as &dyn std::any::Any).type_id()
    }
}

#[cfg(test)]
mod multi_agent_tests {
    use super::*;

    #[test]
    fn agent_namespaces_do_not_collide_with_each_other_or_sequential_ids() {
        let mut s = Scene::new();
        let seq = s.create("Seq", None);
        assert!(seq < Scene::AGENT_ID_MIN);

        let prev = s.set_id_namespace(Some("agent-alpha"));
        let a1 = s.create("A1", None);
        let a2 = s.create("A2", None);
        assert!((Scene::AGENT_ID_MIN..=Scene::AGENT_ID_MAX).contains(&a1));
        assert_eq!(a1 & 0xFFFF_0000, Scene::agent_id_namespace("agent-alpha"));
        assert_ne!(a1, a2);

        s.set_id_namespace(Some("agent-beta"));
        let b1 = s.create("B1", None);
        assert_eq!(b1 & 0xFFFF_0000, Scene::agent_id_namespace("agent-beta"));
        assert_ne!(a1 & 0xFFFF_0000, b1 & 0xFFFF_0000);

        s.restore_id_namespace(prev);
        let seq2 = s.create("Seq2", None);
        assert!(seq2 < Scene::AGENT_ID_MIN);
        assert!(s.revision() >= 5);

        // Reloading / reserving agent-scoped IDs does not inflate sequential next_id.
        let mut s2 = Scene::new();
        s2.reserve_ids(a2);
        let seq_after = s2.allocate_id();
        assert_eq!(seq_after, 1);
        s2.set_id_namespace(Some("agent-alpha"));
        let a3 = s2.allocate_id();
        assert!(a3 > a2);
    }
}
