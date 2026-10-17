use std::any::TypeId;
use std::cell::{Cell, Ref, RefCell};
use std::ops::{Deref, DerefMut};
use std::sync::atomic::{AtomicU64, Ordering};

use zengine_core::{FastMap, FastSet, NULL_ID, ObjectId, log_warn};
use zengine_math::{Color, Mat4, Quat, Vec3};

use crate::{Component, ComponentRegistry, Transform};

/// Static editor flags of a GameObject (FR-SCN-02).
pub mod static_flags {
    pub const CONTRIBUTE_GI: i32 = 1;
    pub const OCCLUDER: i32 = 2;
    pub const BATCHING: i32 = 4;
    pub const NAVIGATION: i32 = 8;
    pub const OCCLUDEE: i32 = 16;
    pub const REFLECTION_PROBE: i32 = 32;
    pub const ALL: i32 = 63;
}

#[derive(Debug)]
pub struct GameObject {
    pub id: ObjectId,
    pub name: String,
    pub tag: String,
    pub layer: i32,
    /// [`static_flags`] bits (editor hints for baking/batching/navigation).
    pub static_flags: i32,

    /// Prefab link: GUID of the prefab asset (empty when the object is not part of a prefab instance).
    pub prefab_asset: String,
    /// Id of the corresponding object inside the prefab file.
    pub prefab_source: ObjectId,
    pub prefab_root: bool,
    /// "Type.property", "GameObject.name", "-Type" (removed component).
    pub prefab_overrides: Vec<String>,
    /// Root only: prefab objects that were deleted from this instance.
    pub prefab_removed: Vec<ObjectId>,

    pub transform: Transform,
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
            prefab_asset: String::new(),
            prefab_source: NULL_ID,
            prefab_root: false,
            prefab_overrides: Vec::new(),
            prefab_removed: Vec::new(),
            transform: Transform::default(),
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
    /// Position of this object in [`Scene::objects`] order: smaller = created earlier.
    pub fn creation_index(&self) -> u64 {
        self.seq
    }
}

/// A component and its bookkeeping.
pub struct ComponentEntry {
    pub id: ObjectId,
    pub owner: ObjectId,
    pub enabled: bool,
    pub data: Box<dyn Component>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SceneSettings {
    pub ambient: Color,
    pub sky_top: Color,
    pub sky_horizon: Color,
    pub sky_ground: Color,
    pub ambient_intensity: f32,
    /// Equirectangular panorama (texture asset reference), empty = gradient sky.
    pub sky_texture: String,
    pub sky_exposure: f32,
    /// 0 off, 1 linear, 2 exponential squared.
    pub fog_mode: i32,
    pub fog_color: Color,
    pub fog_density: f32,
    pub fog_start: f32,
    pub fog_end: f32,
}

impl Default for SceneSettings {
    fn default() -> Self {
        Self {
            ambient: Color::rgba(0.25, 0.27, 0.30, 1.0),
            sky_top: Color::rgba(0.30, 0.45, 0.70, 1.0),
            sky_horizon: Color::rgba(0.70, 0.75, 0.80, 1.0),
            sky_ground: Color::rgba(0.25, 0.24, 0.23, 1.0),
            ambient_intensity: 1.0,
            sky_texture: String::new(),
            sky_exposure: 1.0,
            fog_mode: 0,
            fog_color: Color::rgba(0.72, 0.77, 0.82, 1.0),
            fog_density: 0.02,
            fog_start: 20.0,
            fog_end: 120.0,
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

#[derive(Default)]
struct Views {
    /// Components grouped by exact type, each list in object order (owner creation order, then position in
    /// the owner). Updated incrementally; `dirty` asks for a rebuild.
    buckets: FastMap<TypeId, Vec<ObjectId>>,
    dirty: bool,
    /// Family name -> (structure version, merged list).
    families: FastMap<&'static str, (u64, Vec<ObjectId>)>,
}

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

pub struct Scene {
    pub name: String,
    /// Project-relative path, empty if unsaved.
    pub path: String,
    pub settings: SceneSettings,

    objects: FastMap<ObjectId, GameObject>,
    components: FastMap<ObjectId, ComponentEntry>,
    /// Transform component id -> owner.
    transforms: FastMap<ObjectId, ObjectId>,
    order: Vec<ObjectId>,
    roots: Vec<ObjectId>,
    pending_destroy: Vec<ObjectId>,
    views: RefCell<Views>,
    structure_version: u64,
    active_version: u64,
    change_logs: FastMap<TypeId, ChangeLog>,
    change_stamp: u64,
    uid: u64,
    next_id: ObjectId,
    next_seq: u64,
    listener: Option<Box<dyn SceneListener>>,
}

impl Default for Scene {
    fn default() -> Self {
        Self::new()
    }
}

/// Mutable access to a Transform; marks the subtree dirty when dropped.
pub struct TransformMut<'a> {
    scene: &'a mut Scene,
    go: ObjectId,
}

impl Deref for TransformMut<'_> {
    type Target = Transform;
    fn deref(&self) -> &Transform {
        &self.scene.objects[&self.go].transform
    }
}
impl DerefMut for TransformMut<'_> {
    fn deref_mut(&mut self) -> &mut Transform {
        &mut self.scene.objects.get_mut(&self.go).expect("live object").transform
    }
}
impl Drop for TransformMut<'_> {
    fn drop(&mut self) {
        self.scene.mark_dirty(self.go);
    }
}

impl Scene {
    pub fn new() -> Self {
        Self {
            name: "Untitled".into(),
            path: String::new(),
            settings: SceneSettings::default(),
            objects: FastMap::default(),
            components: FastMap::default(),
            transforms: FastMap::default(),
            order: Vec::new(),
            roots: Vec::new(),
            pending_destroy: Vec::new(),
            views: RefCell::new(Views::default()),
            structure_version: 0,
            active_version: 0,
            change_logs: FastMap::default(),
            change_stamp: 0,
            uid: NEXT_SCENE_UID.fetch_add(1, Ordering::Relaxed),
            next_id: 1,
            next_seq: 1,
            listener: None,
        }
    }

    // ------------------------------------------------------------------ ids and versions

    pub fn allocate_id(&mut self) -> ObjectId {
        let id = self.next_id;
        self.next_id += 1;
        id
    }
    /// Makes sure ids up to `up_to` are never handed out by [`Scene::allocate_id`].
    pub fn reserve_ids(&mut self, up_to: ObjectId) {
        if up_to >= self.next_id {
            self.next_id = up_to + 1;
        }
    }
    /// Incremented on any structural change (create/destroy/reparent/component add/remove).
    pub fn structure_version(&self) -> u64 {
        self.structure_version
    }
    /// Incremented when an object is activated or deactivated, and on structural changes.
    pub fn active_version(&self) -> u64 {
        self.active_version
    }
    pub fn bump_structure(&mut self) {
        self.structure_version += 1;
        self.active_version += 1;
    }
    /// Unique among the scenes of this process (keys caches derived from a scene).
    pub fn uid(&self) -> u64 {
        self.uid
    }

    /// Starts logging changes for [`Scene::changes_since`]: mutable access to components of type `T`, or with
    /// `T` = [`GameObject`] mutable access to objects, or with `T` = [`Transform`] objects whose world transform
    /// changed (the object ids, children included).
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
        let id = if wanted != NULL_ID && !self.is_id_used(wanted) {
            self.reserve_ids(wanted);
            wanted
        } else {
            self.allocate_id()
        };
        let seq = self.next_seq;
        self.next_seq += 1;
        let mut go = GameObject::new(id, name, seq);
        go.transform.id = self.allocate_id();
        self.transforms.insert(go.transform.id, id);
        self.objects.insert(id, go);
        self.order.push(id);
        self.roots.push(id);
        self.bump_structure();
        id
    }

    fn is_id_used(&self, id: ObjectId) -> bool {
        self.objects.contains_key(&id) || self.components.contains_key(&id) || self.transforms.contains_key(&id)
    }

    pub fn get(&self, id: ObjectId) -> Option<&GameObject> {
        self.objects.get(&id)
    }
    pub fn get_mut(&mut self, id: ObjectId) -> Option<&mut GameObject> {
        self.note_change(TypeId::of::<GameObject>(), id);
        self.objects.get_mut(&id)
    }
    pub fn is_alive(&self, id: ObjectId) -> bool {
        self.objects.contains_key(&id)
    }
    /// The first active object with this name, in creation order.
    pub fn find_by_name(&self, name: &str) -> Option<ObjectId> {
        self.order.iter().copied().find(|&id| self.objects[&id].name == name && self.active_in_hierarchy(id))
    }
    pub fn roots(&self) -> &[ObjectId] {
        &self.roots
    }
    /// Objects in creation order (stable; used by systems).
    pub fn objects(&self) -> &[ObjectId] {
        &self.order
    }

    pub fn set_active(&mut self, id: ObjectId, active: bool) {
        if let Some(go) = self.objects.get_mut(&id)
            && go.active_self != active
        {
            go.active_self = active;
            self.active_version += 1;
        }
    }

    /// Active and every ancestor active. Cached until an object is (de)activated or the hierarchy changes.
    pub fn active_in_hierarchy(&self, id: ObjectId) -> bool {
        let Some(go) = self.objects.get(&id) else { return false };
        let (stamp, value) = go.active_cache.get();
        if stamp == self.active_version {
            return value;
        }
        let v = go.active_self && go.transform.parent.is_none_or(|p| self.active_in_hierarchy(p));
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
            let mut removed = Vec::new();
            self.unlink(id, &mut removed, false);
            self.free_unlinked(&removed);
        }
    }

    pub fn flush_destroyed(&mut self) {
        let ids = std::mem::take(&mut self.pending_destroy);
        let mut removed = Vec::new();
        for id in ids {
            if self.objects.contains_key(&id) && !removed.contains(&id) {
                self.unlink(id, &mut removed, false);
            }
        }
        self.free_unlinked(&removed);
    }

    /// Detaches `id` and its subtree (children first, listeners notified) and appends them to `out`.
    fn unlink(&mut self, id: ObjectId, out: &mut Vec<ObjectId>, clearing: bool) {
        let kids = self.objects[&id].transform.children.clone();
        for k in kids {
            if self.objects.contains_key(&k) && !out.contains(&k) {
                self.unlink(k, out, clearing);
            }
        }
        if self.listener.is_some() {
            let comps = self.objects[&id].components.clone();
            let tid = self.objects[&id].transform.id;
            self.notify(|l, s| {
                l.on_component_removing(s, tid);
                for c in comps {
                    l.on_component_removing(s, c);
                }
                l.on_object_destroying(s, id);
            });
        }
        let parent = self.objects[&id].transform.parent;
        match parent {
            Some(p) => {
                if let Some(pg) = self.objects.get_mut(&p) {
                    pg.transform.children.retain(|&c| c != id);
                }
            }
            None if !clearing => self.roots.retain(|&r| r != id),
            None => {}
        }
        out.push(id);
    }

    fn free_unlinked(&mut self, removed: &[ObjectId]) {
        if removed.is_empty() {
            return;
        }
        let gone: FastSet<ObjectId> = removed.iter().copied().collect();
        self.order.retain(|id| !gone.contains(id));
        self.pending_destroy.retain(|id| !gone.contains(id));
        let rebuild = removed.len() > 16;
        for id in removed {
            let Some(go) = self.objects.remove(id) else { continue };
            self.transforms.remove(&go.transform.id);
            for c in go.components {
                if let Some(e) = self.components.remove(&c)
                    && !rebuild
                {
                    self.unindex(&e, go.seq);
                }
            }
        }
        // The per-type lists drop the components; a big batch rebuilds them in one pass instead.
        if rebuild {
            self.views.get_mut().dirty = true;
        }
        self.bump_structure();
    }

    pub fn clear(&mut self) {
        let roots = std::mem::take(&mut self.roots);
        let mut removed = Vec::with_capacity(self.order.len());
        for r in roots {
            self.unlink(r, &mut removed, true);
        }
        self.free_unlinked(&removed);
        self.pending_destroy.clear();
        self.settings = SceneSettings::default();
        self.bump_structure();
    }

    // ------------------------------------------------------------------ components

    /// Adds a component by type name ("Transform" returns the existing Transform id).
    pub fn add_component(&mut self, go: ObjectId, type_name: &str) -> Option<ObjectId> {
        if type_name == Transform::TYPE_NAME {
            return self.objects.get(&go).map(|g| g.transform.id);
        }
        match ComponentRegistry::create(type_name) {
            Some(c) => self.add_component_boxed(go, c),
            None => {
                log_warn!("Unknown component type '{type_name}'");
                None
            }
        }
    }

    pub fn add<T: Component>(&mut self, go: ObjectId, c: T) -> Option<ObjectId> {
        self.add_component_boxed(go, Box::new(c))
    }

    pub fn add_component_boxed(&mut self, go: ObjectId, data: Box<dyn Component>) -> Option<ObjectId> {
        if !self.objects.contains_key(&go) {
            return None;
        }
        let id = self.allocate_id();
        let entry = ComponentEntry { id, owner: go, enabled: true, data };
        let seq = self.objects[&go].seq;
        self.index(&entry, seq);
        self.components.insert(id, entry);
        self.objects.get_mut(&go).expect("checked").components.push(id);
        self.bump_structure();
        self.notify(|l, s| l.on_component_added(s, id));
        Some(id)
    }

    /// Immediate (the Transform cannot be removed).
    pub fn remove_component(&mut self, id: ObjectId) {
        let Some(owner) = self.components.get(&id).map(|e| e.owner) else { return };
        self.notify(|l, s| l.on_component_removing(s, id));
        let seq = self.objects[&owner].seq;
        if let Some(e) = self.components.remove(&id) {
            self.unindex(&e, seq);
        }
        self.objects.get_mut(&owner).expect("owner alive").components.retain(|&c| c != id);
        self.bump_structure();
    }

    /// Moves a component up (-1) or down (+1) in its object's list; the Transform always stays first.
    pub fn move_component(&mut self, id: ObjectId, delta: i32) -> bool {
        let Some(owner) = self.components.get(&id).map(|e| e.owner) else { return false };
        let list = &mut self.objects.get_mut(&owner).expect("owner alive").components;
        let Some(i) = list.iter().position(|&c| c == id) else { return false };
        let j = i as i64 + delta as i64;
        if j < 0 || j >= list.len() as i64 {
            return false;
        }
        list.swap(i, j as usize);
        self.views.get_mut().dirty = true; // the order of same-typed components of this object changed
        self.bump_structure();
        true
    }

    pub fn component(&self, id: ObjectId) -> Option<&ComponentEntry> {
        self.components.get(&id)
    }
    pub fn component_mut(&mut self, id: ObjectId) -> Option<&mut ComponentEntry> {
        if !self.change_logs.is_empty()
            && let Some(e) = self.components.get(&id)
        {
            self.note_change(e.data.as_ref().type_id_dyn(), id);
        }
        self.components.get_mut(&id)
    }
    /// The owner of a component or Transform id.
    pub fn component_owner(&self, id: ObjectId) -> Option<ObjectId> {
        self.components.get(&id).map(|e| e.owner).or_else(|| self.transforms.get(&id).copied())
    }
    pub fn get_as<T: Component>(&self, id: ObjectId) -> Option<&T> {
        self.components.get(&id)?.data.downcast_ref()
    }
    pub fn get_as_mut<T: Component>(&mut self, id: ObjectId) -> Option<&mut T> {
        self.note_change(TypeId::of::<T>(), id);
        self.components.get_mut(&id)?.data.downcast_mut()
    }
    /// The first component of type `T` on `go`.
    pub fn find_component<T: Component>(&self, go: ObjectId) -> Option<ObjectId> {
        self.objects.get(&go)?.components.iter().copied().find(|c| self.components[c].data.is::<T>())
    }
    pub fn find_component_by_name(&self, go: ObjectId, type_name: &str) -> Option<ObjectId> {
        let g = self.objects.get(&go)?;
        if type_name == Transform::TYPE_NAME {
            return Some(g.transform.id);
        }
        g.components.iter().copied().find(|c| self.components[c].data.type_name() == type_name)
    }
    pub fn get_component<T: Component>(&self, go: ObjectId) -> Option<&T> {
        self.get_as(self.find_component::<T>(go)?)
    }
    pub fn get_component_mut<T: Component>(&mut self, go: ObjectId) -> Option<&mut T> {
        let id = self.find_component::<T>(go)?;
        self.get_as_mut(id)
    }

    // ------------------------------------------------------------------ views

    fn index(&mut self, e: &ComponentEntry, seq: u64) {
        let views = self.views.get_mut();
        if views.dirty {
            return; // the pending rebuild picks it up
        }
        let objects = &self.objects;
        let list = views.buckets.entry(e.data.as_ref().type_id_dyn()).or_default();
        // New objects append; a component added to an older object goes after that object's earlier ones.
        let at = list.partition_point(|c| {
            let owner = self.components.get(c).map_or(e.owner, |x| x.owner);
            objects.get(&owner).map_or(0, |g| g.seq) <= seq
        });
        list.insert(at, e.id);
    }

    fn unindex(&mut self, e: &ComponentEntry, _seq: u64) {
        let views = self.views.get_mut();
        if views.dirty {
            return;
        }
        match views.buckets.get_mut(&e.data.as_ref().type_id_dyn()) {
            Some(list) => match list.iter().position(|&c| c == e.id) {
                Some(i) => {
                    list.remove(i);
                }
                None => views.dirty = true,
            },
            None => views.dirty = true,
        }
    }

    fn ensure_buckets(&self) {
        let mut v = self.views.borrow_mut();
        if !v.dirty {
            return;
        }
        v.buckets.clear();
        for go in &self.order {
            for c in &self.objects[go].components {
                v.buckets.entry(self.components[c].data.as_ref().type_id_dyn()).or_default().push(*c);
            }
        }
        v.dirty = false;
    }

    /// Ids of every component of exact type `T` in object order. Borrowed until the next structural change.
    pub fn view<T: Component>(&self) -> Ref<'_, [ObjectId]> {
        self.ensure_buckets();
        Ref::map(self.views.borrow(), |v| v.buckets.get(&TypeId::of::<T>()).map_or(&[][..], |l| l.as_slice()))
    }

    /// `(object, component)` for every object with a `T`, its first one (what [`Scene::find_component`] returns), in
    /// object order. Costs the number of `T` components, not a walk over every object.
    pub fn first_of_each<T: Component>(&self) -> Vec<(ObjectId, ObjectId)> {
        let mut out: Vec<(ObjectId, ObjectId)> = Vec::new();
        for &c in self.view::<T>().iter() {
            let owner = self.components[&c].owner;
            // A view lists an object's components together, in their order on the object.
            if out.last().is_none_or(|&(o, _)| o != owner) {
                out.push((owner, c));
            }
        }
        out
    }

    /// Every component of type `T` with its id, in object order.
    pub fn iter<T: Component>(&self) -> impl Iterator<Item = (ObjectId, &T)> + '_ {
        let ids: Vec<ObjectId> = self.view::<T>().to_vec();
        ids.into_iter().filter_map(move |id| Some((id, self.get_as::<T>(id)?)))
    }

    /// Ids of every component whose [`Component::family`] is `family` ("Collider", "Joint", ...), in object order.
    pub fn view_family(&self, family: &'static str) -> Ref<'_, [ObjectId]> {
        self.ensure_buckets();
        {
            let mut v = self.views.borrow_mut();
            let fresh = v.families.get(family).is_some_and(|(ver, _)| *ver == self.structure_version);
            if !fresh {
                let mut items: Vec<ObjectId> = v
                    .buckets
                    .values()
                    .filter(|l| l.first().is_some_and(|c| self.components[c].data.family() == Some(family)))
                    .flatten()
                    .copied()
                    .collect();
                items.sort_by_key(|c| self.component_order_key(*c));
                v.families.insert(family, (self.structure_version, items));
            }
        }
        Ref::map(self.views.borrow(), |v| v.families[family].1.as_slice())
    }

    /// Object order: the owner's creation order, then the component's position in its owner.
    fn component_order_key(&self, c: ObjectId) -> (u64, usize) {
        let owner = &self.objects[&self.components[&c].owner];
        (owner.seq, owner.components.iter().position(|&x| x == c).unwrap_or(0))
    }

    // ------------------------------------------------------------------ transforms

    pub fn transform(&self, go: ObjectId) -> &Transform {
        &self.objects[&go].transform
    }

    /// Mutable local values; the subtree is marked dirty when the guard drops.
    pub fn transform_mut(&mut self, go: ObjectId) -> TransformMut<'_> {
        assert!(self.objects.contains_key(&go), "transform_mut on a dead object");
        TransformMut { scene: self, go }
    }

    pub fn mark_dirty(&mut self, go: ObjectId) {
        let Some(g) = self.objects.get_mut(&go) else { return };
        let t = &mut g.transform;
        t.version = t.version.wrapping_add(1);
        // A dirty transform's descendants are dirty already (cleaned only after their parent), and logged
        // since they were last read.
        let kids = if t.dirty.replace(true) { None } else { Some(t.children.clone()) };
        self.note_change(TypeId::of::<Transform>(), go);
        for k in kids.into_iter().flatten() {
            self.mark_dirty(k);
        }
    }

    pub fn local_to_world(&self, go: ObjectId) -> Mat4 {
        let t = &self.objects[&go].transform;
        if t.dirty.get() {
            let local = t.local_matrix();
            match t.parent {
                Some(p) => {
                    let pw = self.local_to_world(p);
                    t.world.set(local * pw);
                    let pr = self.objects[&p].transform.world_rotation.get();
                    t.world_rotation.set((pr * t.local_rotation).normalized());
                }
                None => {
                    t.world.set(local);
                    t.world_rotation.set(t.local_rotation);
                }
            }
            t.dirty.set(false);
        }
        t.world.get()
    }

    pub fn world_to_local(&self, go: ObjectId) -> Mat4 {
        self.local_to_world(go).inverse()
    }

    /// Inverse transpose of the world matrix (normals), cached until the transform moves.
    pub fn normal_matrix(&self, go: ObjectId) -> Mat4 {
        let w = self.local_to_world(go);
        let t = &self.objects[&go].transform;
        if t.normal_version.get() != t.version {
            t.normal.set(w.inverse().transposed());
            t.normal_version.set(t.version);
        }
        t.normal.get()
    }

    pub fn position(&self, go: ObjectId) -> Vec3 {
        self.local_to_world(go).translation()
    }
    pub fn rotation(&self, go: ObjectId) -> Quat {
        self.local_to_world(go);
        self.objects[&go].transform.world_rotation.get()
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
        let local = match self.objects[&go].transform.parent {
            Some(parent) => self.local_to_world(parent).inverse().transform_point(p),
            None => p,
        };
        self.transform_mut(go).local_position = local;
    }

    pub fn set_rotation(&mut self, go: ObjectId, q: Quat) {
        let local = match self.objects[&go].transform.parent {
            Some(parent) => (self.rotation(parent).inverse() * q).normalized(),
            None => q,
        };
        self.transform_mut(go).local_rotation = local;
    }

    /// World position and rotation together (one update of the children instead of two).
    pub fn set_world_pose(&mut self, go: ObjectId, p: Vec3, q: Quat) {
        let (lp, lq) = match self.objects[&go].transform.parent {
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
        let mut t = self.objects[&go].transform.parent;
        while let Some(p) = t {
            if p == other {
                return true;
            }
            t = self.objects[&p].transform.parent;
        }
        false
    }

    pub fn sibling_index(&self, go: ObjectId) -> Option<usize> {
        let list = match self.objects[&go].transform.parent {
            Some(p) => &self.objects[&p].transform.children,
            None => &self.roots,
        };
        list.iter().position(|&c| c == go)
    }

    /// Reparents `go`. `index` `None` appends. With `keep_world` the world pose is preserved.
    pub fn set_parent(&mut self, go: ObjectId, new_parent: Option<ObjectId>, keep_world: bool, index: Option<usize>) {
        if let Some(np) = new_parent
            && (np == go || self.is_descendant_of(np, go) || !self.objects.contains_key(&np))
        {
            return; // cycle
        }
        let world = self.local_to_world(go);
        match self.objects[&go].transform.parent {
            Some(p) => self.objects.get_mut(&p).expect("parent alive").transform.children.retain(|&c| c != go),
            None => self.roots.retain(|&r| r != go),
        }
        self.objects.get_mut(&go).expect("alive").transform.parent = new_parent;
        let list = match new_parent {
            Some(p) => &mut self.objects.get_mut(&p).expect("checked").transform.children,
            None => &mut self.roots,
        };
        let at = index.filter(|&i| i <= list.len()).unwrap_or(list.len());
        list.insert(at, go);
        if keep_world {
            let local = match new_parent {
                Some(p) => world * self.local_to_world(p).inverse(),
                None => world,
            };
            let (t, r, s) = local.decompose();
            let tr = &mut self.objects.get_mut(&go).expect("alive").transform;
            tr.local_position = t;
            tr.local_rotation = r;
            tr.local_scale = s;
        }
        // Force the subtree dirty even if this transform was dirty already (its parent changed).
        self.objects.get_mut(&go).expect("alive").transform.dirty.set(false);
        self.mark_dirty(go);
        self.bump_structure();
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
