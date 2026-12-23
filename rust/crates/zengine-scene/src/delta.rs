//! Incremental scene snapshots and deltas for Undo/Redo and Play-mode restore.
//!
//! Instead of serializing the entire scene to JSON on every edit or when entering Play mode, [`Scene`] keeps a
//! lightweight stack of copy-on-write recorders. The first mutation to any object captures its pre-mutation
//! [`ObjectRecord`] (native metadata and transform plus compact per-component JSON). Untouched objects are never
//! serialized, copied, destroyed, or recreated.

use std::any::TypeId;

use serde_json::Map;
use zengine_core::{FastMap, FastSet, Json, NULL_ID, ObjectId};
use zengine_math::{Quat, Vec3};

use crate::{ComponentRegistry, JsonReader, Scene, SceneSettings};

fn vec3_bits_eq(a: Vec3, b: Vec3) -> bool {
    a.x.to_bits() == b.x.to_bits() && a.y.to_bits() == b.y.to_bits() && a.z.to_bits() == b.z.to_bits()
}

fn quat_bits_eq(a: Quat, b: Quat) -> bool {
    a.x.to_bits() == b.x.to_bits()
        && a.y.to_bits() == b.y.to_bits()
        && a.z.to_bits() == b.z.to_bits()
        && a.w.to_bits() == b.w.to_bits()
}

/// Serialized state of a single component on a [`GameObject`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ComponentRecord {
    pub id: ObjectId,
    pub type_name: &'static str,
    pub enabled: bool,
    /// Compact JSON of the component's properties (`serde_json` with `float_roundtrip`).
    pub props: Box<str>,
}

/// Complete state of a single [`GameObject`], its [`Transform`], hierarchy links, and components.
#[derive(Clone, Debug)]
pub struct ObjectRecord {
    pub id: ObjectId,
    pub transform_id: ObjectId,
    pub name: String,
    pub active: bool,
    pub tag: String,
    pub layer: i32,
    pub static_flags: i32,
    pub parent: Option<ObjectId>,
    pub children: Vec<ObjectId>,
    pub prefab_asset: String,
    pub prefab_source: ObjectId,
    pub prefab_root: bool,
    pub prefab_overrides: Vec<String>,
    pub prefab_removed: Vec<ObjectId>,
    pub local_position: Vec3,
    pub local_rotation: Quat,
    pub local_scale: Vec3,
    pub components: Vec<ComponentRecord>,
}

impl PartialEq for ObjectRecord {
    fn eq(&self, o: &Self) -> bool {
        self.id == o.id
            && self.transform_id == o.transform_id
            && self.name == o.name
            && self.active == o.active
            && self.tag == o.tag
            && self.layer == o.layer
            && self.static_flags == o.static_flags
            && self.parent == o.parent
            && self.children == o.children
            && self.prefab_asset == o.prefab_asset
            && self.prefab_source == o.prefab_source
            && self.prefab_root == o.prefab_root
            && self.prefab_overrides == o.prefab_overrides
            && self.prefab_removed == o.prefab_removed
            && vec3_bits_eq(self.local_position, o.local_position)
            && quat_bits_eq(self.local_rotation, o.local_rotation)
            && vec3_bits_eq(self.local_scale, o.local_scale)
            && self.components == o.components
    }
}

impl ObjectRecord {
    /// Approximate heap bytes held by this record (for diagnostics and tests).
    pub fn approx_bytes(&self) -> usize {
        std::mem::size_of::<Self>()
            + self.name.capacity()
            + self.tag.capacity()
            + self.children.len() * std::mem::size_of::<ObjectId>()
            + self.prefab_asset.capacity()
            + self.prefab_overrides.iter().map(|s| s.capacity() + std::mem::size_of::<String>()).sum::<usize>()
            + self.prefab_removed.len() * std::mem::size_of::<ObjectId>()
            + self.components.iter().map(|c| std::mem::size_of::<ComponentRecord>() + c.props.len()).sum::<usize>()
    }
}

/// Reason two [`SceneDelta`] steps do not commute for selective out-of-order undo/redo.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DeltaConflict {
    pub scene_name: bool,
    pub scene_settings: bool,
    pub objects: Vec<ObjectId>,
}

impl DeltaConflict {
    pub fn is_empty(&self) -> bool {
        !self.scene_name && !self.scene_settings && self.objects.is_empty()
    }
}

/// Bidirectional delta between two scene states, storing only objects and scene-level fields that changed.
#[derive(Clone, Debug, Default)]
pub struct SceneDelta {
    /// `(before, after)` when `Scene::name` changed.
    pub name: Option<(String, String)>,
    /// `(before, after)` when `Scene::settings` changed.
    pub settings: Option<(SceneSettings, SceneSettings)>,
    /// `(before, after)` when `Scene::roots` changed.
    pub roots: Option<(Vec<ObjectId>, Vec<ObjectId>)>,
    /// `(id, before, after)` for every created (`None, Some`), deleted (`Some, None`), or modified (`Some, Some`)
    /// object.
    pub objects: Vec<(ObjectId, Option<ObjectRecord>, Option<ObjectRecord>)>,
}

impl SceneDelta {
    pub fn is_empty(&self) -> bool {
        self.name.is_none() && self.settings.is_none() && self.roots.is_none() && self.objects.is_empty()
    }

    /// Approximate heap bytes held by this delta (for diagnostics and tests).
    pub fn approx_bytes(&self) -> usize {
        let mut bytes = std::mem::size_of::<Self>();
        if let Some((a, b)) = &self.name {
            bytes += a.capacity() + b.capacity();
        }
        if let Some((a, b)) = &self.roots {
            bytes += (a.len() + b.len()) * std::mem::size_of::<ObjectId>();
        }
        for (_, before, after) in &self.objects {
            bytes += std::mem::size_of::<(ObjectId, Option<ObjectRecord>, Option<ObjectRecord>)>();
            if let Some(r) = before {
                bytes += r.approx_bytes();
            }
            if let Some(r) = after {
                bytes += r.approx_bytes();
            }
        }
        bytes
    }

    /// Computes whether `self` and `other` touch overlapping scene-level fields or [`ObjectId`]s.
    ///
    /// Root list additions/removals (`SceneDelta::roots`) are intentionally allowed to commute when the created or
    /// deleted root objects themselves are disjoint, because [`Scene::apply_delta_selective`] preserves other agents'
    /// root objects.
    pub fn conflict_with(&self, other: &SceneDelta) -> DeltaConflict {
        let mut objects = Vec::new();
        // Both `self.objects` and `other.objects` are sorted by ObjectId (from `Scene::take_delta`).
        let (mut i, mut j) = (0, 0);
        while i < self.objects.len() && j < other.objects.len() {
            let a = self.objects[i].0;
            let b = other.objects[j].0;
            match a.cmp(&b) {
                std::cmp::Ordering::Less => i += 1,
                std::cmp::Ordering::Greater => j += 1,
                std::cmp::Ordering::Equal => {
                    objects.push(a);
                    i += 1;
                    j += 1;
                }
            }
        }
        DeltaConflict {
            scene_name: self.name.is_some() && other.name.is_some(),
            scene_settings: self.settings.is_some() && other.settings.is_some(),
            objects,
        }
    }

    /// True when `self` and `other` can be applied or reverted in either order without clobbering each other.
    pub fn commutes_with(&self, other: &SceneDelta) -> bool {
        self.conflict_with(other).is_empty()
    }
}

/// Active copy-on-write recorder on a [`Scene`].
pub(crate) struct ChangeRecorder {
    pub(crate) base_name: String,
    pub(crate) base_settings: SceneSettings,
    /// Lazily cloned right before the first mutation of `Scene::roots`.
    pub(crate) base_roots: Option<Vec<ObjectId>>,
    /// Pre-mutation state of each touched object (`None`: created after the recorder started).
    pub(crate) before: FastMap<ObjectId, Option<ObjectRecord>>,
    /// Component types whose existing owners have already been snapshotted by `record_all_of_type_before`.
    pub(crate) recorded_full_types: FastSet<TypeId>,
}

impl ChangeRecorder {
    pub(crate) fn new(scene: &Scene) -> Self {
        Self {
            base_name: scene.name.clone(),
            base_settings: scene.settings.clone(),
            base_roots: None,
            before: FastMap::default(),
            recorded_full_types: FastSet::default(),
        }
    }

    pub(crate) fn reset(&mut self, scene: &Scene) {
        self.base_name.clone_from(&scene.name);
        self.base_settings = scene.settings.clone();
        self.base_roots = None;
        self.before.clear();
        self.recorded_full_types.clear();
    }
}

/// Captures the full state of one live object without triggering change logs or recorders.
pub(crate) fn capture_object(scene: &mut Scene, id: ObjectId) -> Option<ObjectRecord> {
    let (
        transform_id,
        name,
        active,
        tag,
        layer,
        static_flags,
        parent,
        children,
        prefab_asset,
        prefab_source,
        prefab_root,
        prefab_overrides,
        prefab_removed,
        local_position,
        local_rotation,
        local_scale,
        comp_ids,
    ) = {
        let g = scene.get(id)?;
        let tf = scene.transform(id);
        (
            tf.id,
            g.name.clone(),
            g.active_self(),
            g.tag.clone(),
            g.layer,
            g.static_flags,
            tf.parent(),
            g.children().to_vec(),
            g.prefab_asset.clone(),
            g.prefab_source,
            g.prefab_root,
            g.prefab_overrides.clone(),
            g.prefab_removed.clone(),
            tf.local_position,
            tf.local_rotation,
            tf.local_scale,
            g.components().to_vec(),
        )
    };
    let mut components = Vec::with_capacity(comp_ids.len());
    for cid in comp_ids {
        if let Some((type_name, enabled, props_map)) = scene.describe_component_untracked(cid) {
            let props =
                serde_json::to_string(&Json::Object(props_map)).unwrap_or_else(|_| "{}".into()).into_boxed_str();
            components.push(ComponentRecord { id: cid, type_name, enabled, props });
        }
    }
    Some(ObjectRecord {
        id,
        transform_id,
        name,
        active,
        tag,
        layer,
        static_flags,
        parent,
        children,
        prefab_asset,
        prefab_source,
        prefab_root,
        prefab_overrides,
        prefab_removed,
        local_position,
        local_rotation,
        local_scale,
        components,
    })
}

/// Applies `entries` (`(id, other_side, target_state)`) and optional scene-level fields directly to `scene`.
/// Callers must suspend `scene.recorders` around this call.
pub(crate) fn apply_records<'a>(
    scene: &mut Scene,
    name: Option<&str>,
    settings: Option<&SceneSettings>,
    roots: Option<&[ObjectId]>,
    entries: impl Iterator<Item = (ObjectId, Option<&'a ObjectRecord>, Option<&'a ObjectRecord>)> + Clone,
    recreate_components: bool,
) {
    scene.cancel_pending_destroys();

    if let Some(n) = name {
        scene.name.clear();
        scene.name.push_str(n);
    }
    if let Some(s) = settings {
        scene.settings = s.clone();
    }

    // Reserve all ids we are about to recreate so fresh allocations never collide with them.
    let mut max_id: ObjectId = 0;
    let mut deleting: FastSet<ObjectId> = FastSet::default();
    for (id, _, target) in entries.clone() {
        match target {
            None => {
                deleting.insert(id);
            }
            Some(rec) => {
                max_id = max_id.max(rec.id).max(rec.transform_id);
                for c in &rec.components {
                    max_id = max_id.max(c.id);
                }
            }
        }
    }
    if max_id > 0 {
        scene.reserve_ids(max_id);
    }

    // Step 1: detach surviving objects whose current parent is changing or being deleted so destroying an old
    // parent cannot cascade-destroy a surviving child.
    for (id, _, target) in entries.clone() {
        if let Some(rec) = target
            && scene.is_alive(id)
        {
            let cur_parent = scene.transform(id).parent();
            if cur_parent != rec.parent || cur_parent.is_some_and(|p| deleting.contains(&p)) {
                scene.set_parent(id, None, false, None);
            }
        }
    }

    // Step 2: destroy removed objects in one batch (O(N + K) instead of O(K * N), backlog C-2.2).
    let to_destroy: Vec<ObjectId> =
        entries.clone().filter_map(|(id, _, target)| (target.is_none() && scene.is_alive(id)).then_some(id)).collect();
    scene.destroy_immediate_batch(&to_destroy);

    // Step 3: create missing objects with their original ids.
    for (id, _, target) in entries.clone() {
        if let Some(rec) = target
            && !scene.is_alive(id)
        {
            scene.create_with_ids(&rec.name, rec.id, rec.transform_id);
        }
    }

    // Step 4: restore object metadata, local transforms, and components.
    for (id, other, target) in entries.clone() {
        let Some(rec) = target else { continue };
        scene.set_active(id, rec.active);
        if let Some(g) = scene.get_mut(id) {
            g.name.clone_from(&rec.name);
            g.tag.clone_from(&rec.tag);
            g.layer = rec.layer;
            g.static_flags = rec.static_flags;
            g.prefab_asset.clone_from(&rec.prefab_asset);
            g.prefab_source = rec.prefab_source;
            g.prefab_root = rec.prefab_root;
            g.prefab_overrides.clone_from(&rec.prefab_overrides);
            g.prefab_removed.clone_from(&rec.prefab_removed);
        }
        let tf_differs = {
            let tf = scene.transform(id);
            !vec3_bits_eq(tf.local_position, rec.local_position)
                || !quat_bits_eq(tf.local_rotation, rec.local_rotation)
                || !vec3_bits_eq(tf.local_scale, rec.local_scale)
        };
        if tf_differs {
            let mut tf = scene.transform_mut(id);
            tf.local_position = rec.local_position;
            tf.local_rotation = rec.local_rotation;
            tf.local_scale = rec.local_scale;
        }
        restore_components(scene, id, other, rec, recreate_components);
    }

    // Step 5: restore parent links.
    for (id, _, target) in entries.clone() {
        if let Some(rec) = target
            && scene.transform(id).parent() != rec.parent
        {
            scene.set_parent(id, rec.parent, false, None);
        }
    }

    // Step 6: restore exact sibling order on affected parents and roots.
    for (id, _, target) in entries {
        if let Some(rec) = target
            && scene.transform(id).children() != rec.children.as_slice()
        {
            scene.set_children_order(Some(id), &rec.children);
        }
    }
    if let Some(target_roots) = roots
        && scene.roots() != target_roots
    {
        scene.set_children_order(None, target_roots);
    }
}

fn restore_components(
    scene: &mut Scene,
    go: ObjectId,
    other: Option<&ObjectRecord>,
    rec: &ObjectRecord,
    recreate_components: bool,
) {
    let existing_matches = {
        let cur = scene.get(go).map_or(&[][..], |g| g.components());
        cur.len() == rec.components.len()
            && cur
                .iter()
                .zip(&rec.components)
                .all(|(&cid, c)| cid == c.id && scene.component(cid).is_some_and(|e| e.data.type_name() == c.type_name))
    };
    if existing_matches {
        for (idx, c) in rec.components.iter().enumerate() {
            if recreate_components {
                if let Some(fresh) = ComponentRegistry::create(c.type_name) {
                    scene.replace_component_in_place(c.id, fresh);
                }
                if let Some(e) = scene.component_mut(c.id) {
                    e.enabled = c.enabled;
                    let val: Json = serde_json::from_str(&c.props).unwrap_or(Json::Object(Map::new()));
                    e.data.describe(&mut JsonReader::new(&val));
                }
                continue;
            }
            let prev = other.and_then(|o| o.components.get(idx)).filter(|p| p.id == c.id && p.type_name == c.type_name);
            let props_changed = prev.is_none_or(|p| p.props != c.props);
            let enabled_changed = prev.is_none_or(|p| p.enabled != c.enabled);
            if !props_changed && !enabled_changed {
                continue;
            }
            if let Some(e) = scene.component_mut(c.id) {
                e.enabled = c.enabled;
                if props_changed {
                    let val: Json = serde_json::from_str(&c.props).unwrap_or(Json::Object(Map::new()));
                    e.data.describe(&mut JsonReader::new(&val));
                }
            }
        }
        return;
    }

    // Structural change (or Play exit): rebuild the object's components in exact order with original ids.
    let existing: Vec<ObjectId> = scene.get(go).map_or_else(Vec::new, |g| g.components().to_vec());
    for cid in existing {
        scene.remove_component(cid);
    }
    for c in &rec.components {
        let Some(comp) = ComponentRegistry::create(c.type_name) else { continue };
        let Some(cid) = scene.add_component_with_id(go, c.id, comp) else { continue };
        if let Some(e) = scene.component_mut(cid) {
            e.enabled = c.enabled;
            let val: Json = serde_json::from_str(&c.props).unwrap_or(Json::Object(Map::new()));
            e.data.describe(&mut JsonReader::new(&val));
        }
    }
}

/// Ensures `wanted` is valid (or allocates fresh) without colliding with existing ids.
pub(crate) fn resolve_wanted_id(scene: &mut Scene, wanted: ObjectId) -> ObjectId {
    if wanted != NULL_ID && !scene.is_id_used(wanted) {
        scene.reserve_ids(wanted);
        wanted
    } else {
        scene.allocate_id()
    }
}
