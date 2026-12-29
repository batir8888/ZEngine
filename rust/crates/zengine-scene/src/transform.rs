use std::cell::Cell;
use std::ops::Deref;

use zengine_core::{NULL_ID, ObjectId};
use zengine_math::{Mat4, Quat, Vec3};

use crate::{Archive, p};

#[cfg(target_arch = "x86_64")]
mod avx2;

/// The local values of a GameObject's Transform (a copy: the scene stores transforms as structure-of-arrays).
///
/// Change them through [`crate::Scene::transform_mut`]: the guard writes them back and marks the subtree dirty.
/// World values are computed by the scene ([`crate::Scene::local_to_world`] and friends).
#[derive(Clone, Copy, Debug)]
pub struct Transform {
    /// Component id of the Transform (distinct from the GameObject id).
    pub id: ObjectId,
    pub local_position: Vec3,
    pub local_rotation: Quat,
    pub local_scale: Vec3,
}

impl Default for Transform {
    fn default() -> Self {
        Self { id: NULL_ID, local_position: Vec3::ZERO, local_rotation: Quat::IDENTITY, local_scale: Vec3::ONE }
    }
}

impl Transform {
    pub const TYPE_NAME: &'static str = "Transform";

    pub fn local_matrix(&self) -> Mat4 {
        Mat4::trs(self.local_position, self.local_rotation, self.local_scale)
    }
    pub fn euler_angles(&self) -> Vec3 {
        self.local_rotation.to_euler()
    }

    /// The serialized properties as JSON (writing does not need `&mut`).
    pub fn props_json(&self) -> serde_json::Map<String, zengine_core::Json> {
        let mut props = serde_json::Map::new();
        let mut ar = crate::JsonWriter::new(&mut props);
        let (mut pos, mut rot, mut scale) = (self.local_position, self.local_rotation, self.local_scale);
        ar.vector(&p("position"), &mut pos);
        ar.rotation(&p("rotation"), &mut rot);
        ar.vector(&p("scale"), &mut scale);
        props
    }

    /// Serialized properties (the caller marks the transform dirty after reading).
    pub fn describe(&mut self, ar: &mut dyn Archive) {
        ar.vector(&p("position"), &mut self.local_position);
        ar.rotation(&p("rotation"), &mut self.local_rotation);
        ar.vector(&p("scale"), &mut self.local_scale);
    }
}

/// A GameObject's Transform as read from the scene: the local values plus its place in the hierarchy.
#[derive(Clone, Copy, Debug)]
pub struct TransformRef<'a> {
    pub(crate) values: Transform,
    pub(crate) parent: Option<ObjectId>,
    pub(crate) children: &'a [ObjectId],
    pub(crate) version: u32,
}

impl Deref for TransformRef<'_> {
    type Target = Transform;
    fn deref(&self) -> &Transform {
        &self.values
    }
}

impl<'a> TransformRef<'a> {
    /// The parent GameObject.
    pub fn parent(&self) -> Option<ObjectId> {
        self.parent
    }
    /// Child GameObjects in sibling order.
    pub fn children(&self) -> &'a [ObjectId] {
        self.children
    }
    /// Changes whenever this transform or an ancestor moves: lets systems skip objects that did not move.
    pub fn version(&self) -> u32 {
        self.version
    }
}

/// "No slot" in [`Transforms::parent`].
pub(crate) const NO_SLOT: u32 = u32::MAX;

/// Every Transform of a scene as structure-of-arrays, one array per field, indexed by the object's slot. Freed
/// slots are reused, so slots (and parent links between them) never move. World values are caches: `dirty`
/// says whether `world`/`world_rotation` must be recomputed from the parent chain.
#[derive(Default)]
pub(crate) struct Transforms {
    /// Owning GameObject (`NULL_ID`: free slot).
    pub owner: Vec<ObjectId>,
    pub id: Vec<ObjectId>,
    pub local_position: Vec<Vec3>,
    pub local_rotation: Vec<Quat>,
    pub local_scale: Vec<Vec3>,
    /// Parent slot, [`NO_SLOT`] for roots.
    pub parent: Vec<u32>,
    pub world: Vec<Cell<Mat4>>,
    pub world_rotation: Vec<Cell<Quat>>,
    pub normal: Vec<Cell<Mat4>>,
    pub normal_version: Vec<Cell<u32>>,
    pub dirty: Vec<Cell<bool>>,
    /// Fast summary flag: false when every slot's world matrix is clean (O(1) skip in `update_all`, backlog C-2.3).
    pub any_dirty: Cell<bool>,
    pub version: Vec<u32>,
    free: Vec<u32>,
    #[cfg(target_arch = "x86_64")]
    batches: std::cell::RefCell<avx2::Batches>,
}

impl Transforms {
    pub fn alloc(&mut self, owner: ObjectId, id: ObjectId) -> u32 {
        let t = Transform::default();
        self.any_dirty.set(true);
        if let Some(s) = self.free.pop() {
            let i = s as usize;
            self.owner[i] = owner;
            self.id[i] = id;
            self.local_position[i] = t.local_position;
            self.local_rotation[i] = t.local_rotation;
            self.local_scale[i] = t.local_scale;
            self.parent[i] = NO_SLOT;
            self.world[i].set(Mat4::IDENTITY);
            self.world_rotation[i].set(Quat::IDENTITY);
            self.normal[i].set(Mat4::IDENTITY);
            self.normal_version[i].set(u32::MAX);
            self.dirty[i].set(true);
            self.version[i] = 0;
            return s;
        }
        self.owner.push(owner);
        self.id.push(id);
        self.local_position.push(t.local_position);
        self.local_rotation.push(t.local_rotation);
        self.local_scale.push(t.local_scale);
        self.parent.push(NO_SLOT);
        self.world.push(Cell::new(Mat4::IDENTITY));
        self.world_rotation.push(Cell::new(Quat::IDENTITY));
        self.normal.push(Cell::new(Mat4::IDENTITY));
        self.normal_version.push(Cell::new(u32::MAX));
        self.dirty.push(Cell::new(true));
        self.version.push(0);
        (self.owner.len() - 1) as u32
    }

    pub fn release(&mut self, slot: u32) {
        self.owner[slot as usize] = NULL_ID;
        self.parent[slot as usize] = NO_SLOT;
        self.free.push(slot);
    }

    pub fn values(&self, slot: u32) -> Transform {
        let i = slot as usize;
        Transform {
            id: self.id[i],
            local_position: self.local_position[i],
            local_rotation: self.local_rotation[i],
            local_scale: self.local_scale[i],
        }
    }

    pub fn set_values(&mut self, slot: u32, t: &Transform) {
        let i = slot as usize;
        self.local_position[i] = t.local_position;
        self.local_rotation[i] = t.local_rotation;
        self.local_scale[i] = t.local_scale;
    }

    pub fn parent_owner(&self, slot: u32) -> Option<ObjectId> {
        let p = self.parent[slot as usize];
        (p != NO_SLOT).then(|| self.owner[p as usize])
    }

    /// The world matrix of `slot`, recomputed (with any dirty ancestors first) when stale.
    pub fn world_of(&self, slot: u32) -> Mat4 {
        let i = slot as usize;
        if self.dirty[i].get() {
            let pos = self.local_position[i];
            let rot = self.local_rotation[i];
            let scale = self.local_scale[i];
            let is_identity_rot = rot == Quat::IDENTITY;
            let local = if is_identity_rot && scale == Vec3::ONE {
                Mat4::from_translation(pos)
            } else {
                Mat4::trs(pos, rot, scale)
            };
            match self.parent[i] {
                NO_SLOT => {
                    self.world[i].set(local);
                    self.world_rotation[i].set(rot);
                }
                p => {
                    let pw = self.world_of(p);
                    self.world[i].set(local * pw);
                    let pr = self.world_rotation[p as usize].get();
                    // Pure translation/scale preserves parent rotation without quaternion mul/sqrt (backlog C-2.3).
                    let wr = if is_identity_rot { pr } else { (pr * rot).normalized() };
                    self.world_rotation[i].set(wr);
                }
            }
            self.dirty[i].set(false);
        }
        self.world[i].get()
    }

    /// O(1) when clean. AVX2 processes independent roots and joints eight at a time; the portable
    /// path splits large sets of dirty roots between workers.
    pub fn update_all(&self) {
        if !self.any_dirty.get() {
            return;
        }
        let n = self.dirty.len();
        #[cfg(target_arch = "x86_64")]
        if n >= 8 && std::arch::is_x86_feature_detected!("avx2") {
            // SAFETY: the CPU supports AVX2. Only the scene thread accesses these caches.
            unsafe { self.batches.borrow_mut().update(self) };
            self.any_dirty.set(false);
            return;
        }
        if n >= 512 {
            let mut dirty_roots: Vec<u32> = Vec::new();
            let mut dirty_children: Vec<u32> = Vec::new();
            for s in 0..n {
                if self.dirty[s].get() && self.owner[s] != NULL_ID {
                    if self.parent[s] == NO_SLOT {
                        dirty_roots.push(s as u32);
                    } else {
                        dirty_children.push(s as u32);
                    }
                }
            }
            if dirty_roots.len() >= 256 {
                let mut mats = vec![Mat4::IDENTITY; dirty_roots.len()];
                let pos = &self.local_position;
                let rot = &self.local_rotation;
                let scale = &self.local_scale;
                let roots = &dirty_roots;
                let chunks = 64usize;
                let num_chunks = roots.len().div_ceil(chunks);
                // SAFETY: each worker writes exclusively to its disjoint chunk of `mats`.
                let mats_ptr = mats.as_mut_ptr() as usize;
                let mats_len = mats.len();
                zengine_platform::JobSystem::get().parallel_for(num_chunks, move |ci| {
                    let start = ci * chunks;
                    let end = (start + chunks).min(mats_len);
                    let out = mats_ptr as *mut Mat4;
                    for (offset, &slot) in roots[start..end].iter().enumerate() {
                        let i = slot as usize;
                        let r = rot[i];
                        let s = scale[i];
                        let m = if r == Quat::IDENTITY && s == Vec3::ONE {
                            Mat4::from_translation(pos[i])
                        } else {
                            Mat4::trs(pos[i], r, s)
                        };
                        // SAFETY: `start + offset` is unique across all parallel tasks and `< mats_len`.
                        unsafe { out.add(start + offset).write(m) };
                    }
                });
                for (&slot, m) in dirty_roots.iter().zip(mats) {
                    let i = slot as usize;
                    self.world[i].set(m);
                    self.world_rotation[i].set(self.local_rotation[i]);
                    self.dirty[i].set(false);
                }
            } else {
                for slot in dirty_roots {
                    self.world_of(slot);
                }
            }
            for slot in dirty_children {
                self.world_of(slot);
            }
        } else {
            for (s, d) in self.dirty.iter().enumerate() {
                if d.get() && self.owner[s] != NULL_ID {
                    self.world_of(s as u32);
                }
            }
        }
        self.any_dirty.set(false);
    }
}
