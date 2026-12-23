//! Bone cloth and spring bones: a particle per bone of the chains under the root bones (and one past the end of
//! each chain), read from the animated transforms and written back to them.

use zengine_core::{FastSet, ObjectId};
use zengine_math::{Mat4, Quat, Vec3};
use zengine_scene::Scene;
use zengine_scene::components::{
    CLOTH_LINES, CLOTH_LOOP, CLOTH_SPRING, Cloth, ClothCapsuleCollider, ClothPlaneCollider, ClothSphereCollider,
    MeshRenderer, ParticleSystem, SkinnedMeshRenderer, SpriteRenderer, VisualEffect,
};

use crate::math::{finite, from_to};
use crate::solver::{Attribute, Link, LinkKind, NONE, Pose, SimCloth, Topology};
use crate::system::Rig;

/// Length of the virtual particle of a bone that has no segment above it.
const LONE_TIP: f32 = 0.1;

#[derive(Debug)]
struct Node {
    /// The bone; 0: the virtual particle past the end of a chain.
    bone: ObjectId,
    /// The node above in the chain ([`NONE`]: a root).
    parent: u32,
    /// The transform parent the bone had when the rig was built (0: none).
    scene_parent: ObjectId,
    /// Virtual particles: where they are in their parent bone's space.
    tip: Vec3,
    children: Vec<u32>,
    /// Segments from the root of the chain.
    level: u32,
}

/// A bone's own values this frame, before the simulation replaces them.
#[derive(Clone, Copy, Debug, Default)]
struct Own {
    rotation: Quat,
    local_position: Vec3,
    local_rotation: Quat,
    parent_rotation: Quat,
    parent_world_inv: Mat4,
}

/// What was written to a bone and what it held before.
#[derive(Clone, Copy, Debug)]
struct Written {
    bone: ObjectId,
    position: (Vec3, Vec3),
    rotation: (Quat, Quat),
}

#[derive(Debug)]
pub(crate) struct Bones {
    nodes: Vec<Node>,
    own: Vec<Own>,
    written: Vec<Written>,
    /// Scratch of `write`: how far each node turned from its animated rotation.
    turns: Vec<Quat>,
}

fn parent_of(scene: &Scene, go: ObjectId) -> ObjectId {
    scene.transform(go).parent().unwrap_or(0)
}

/// Whether an object below a bone continues its chain. Objects that hold colliders do not, nor do things attached
/// to a bone (something drawn, with nothing below it): they ride along with it.
fn is_bone(scene: &Scene, go: ObjectId) -> bool {
    let collider = scene.find_component::<ClothSphereCollider>(go).is_some()
        || scene.find_component::<ClothCapsuleCollider>(go).is_some()
        || scene.find_component::<ClothPlaneCollider>(go).is_some();
    let drawn = || {
        scene.find_component::<MeshRenderer>(go).is_some()
            || scene.find_component::<SkinnedMeshRenderer>(go).is_some()
            || scene.find_component::<SpriteRenderer>(go).is_some()
            || scene.find_component::<ParticleSystem>(go).is_some()
            || scene.find_component::<VisualEffect>(go).is_some()
    };
    scene.get(go).is_some_and(|g| g.active_self())
        && !collider
        && !(scene.transform(go).children().is_empty() && drawn())
}

/// The root bones that exist and are not below another of them (those belong to that one's chain), in list order.
fn roots(scene: &Scene, listed: &[ObjectId]) -> Vec<ObjectId> {
    let all: FastSet<ObjectId> = listed.iter().copied().filter(|&id| id != 0 && scene.is_alive(id)).collect();
    let mut seen = FastSet::default();
    listed
        .iter()
        .copied()
        .filter(|id| all.contains(id) && seen.insert(*id))
        .filter(|&id| {
            let mut up = parent_of(scene, id);
            while up != 0 {
                if all.contains(&up) {
                    return false;
                }
                up = parent_of(scene, up);
            }
            true
        })
        .collect()
}

/// The virtual particle past the leaf node `leaf`, in its bone's space.
fn tip_of(scene: &Scene, cloth: &Cloth, nodes: &[Node], leaf: usize) -> Vec3 {
    let node = &nodes[leaf];
    let bone = node.bone;
    let position = scene.position(bone);
    let world = scene.local_to_world(bone);
    let above = (node.parent != NONE).then(|| scene.position(nodes[node.parent as usize].bone));
    let from = above.or_else(|| (node.scene_parent != 0).then(|| scene.position(node.scene_parent)));
    let mut direction = world.transform_dir(cloth.tip_axis).normalize();
    if direction == Vec3::ZERO {
        direction = from.map_or(Vec3::ZERO, |from| (position - from).normalize());
    }
    if direction == Vec3::ZERO {
        direction = scene.up(bone);
    }
    let segment = above.map_or(0.0, |above| (position - above).length());
    let length = match cloth.tip_length {
        l if l > 0.0 => l,
        _ if segment > 1e-4 => segment,
        _ => LONE_TIP,
    };
    world.inverse().transform_point(position + direction * length)
}

/// The particles of the chains under the cloth's root bones; None without any.
pub(crate) fn build(scene: &Scene, cloth: &Cloth) -> Option<(Bones, Topology)> {
    let mut nodes: Vec<Node> = Vec::new();
    let mut chains = Vec::new();
    for root in roots(scene, &cloth.root_bones) {
        let start = nodes.len();
        let mut stack = vec![(root, NONE, 0u32)];
        while let Some((bone, parent, level)) = stack.pop() {
            let index = nodes.len() as u32;
            if parent != NONE {
                nodes[parent as usize].children.push(index);
            }
            let scene_parent = parent_of(scene, bone);
            nodes.push(Node { bone, parent, scene_parent, tip: Vec3::ZERO, children: Vec::new(), level });
            for &child in scene.transform(bone).children().iter().rev() {
                if is_bone(scene, child) {
                    stack.push((child, index, level + 1));
                }
            }
        }
        for leaf in start..nodes.len() {
            if nodes[leaf].children.is_empty() {
                let tip = tip_of(scene, cloth, &nodes, leaf);
                let index = nodes.len() as u32;
                let (bone, level) = (nodes[leaf].bone, nodes[leaf].level + 1);
                nodes[leaf].children.push(index);
                nodes.push(Node { bone: 0, parent: leaf as u32, scene_parent: bone, tip, children: Vec::new(), level });
            }
        }
        chains.push(start..nodes.len());
    }
    if nodes.is_empty() {
        return None;
    }
    let mut rig = Bones { own: vec![Own::default(); nodes.len()], written: Vec::new(), turns: Vec::new(), nodes };
    let mut pose = Pose::default();
    let sim = SimCloth::from_cloth(cloth);
    if !rig.read(scene, &sim, &mut pose) {
        return None;
    }
    let topology = topology(cloth, &rig.nodes, &chains, &pose.positions);
    Some((rig, topology))
}

fn topology(cloth: &Cloth, nodes: &[Node], chains: &[std::ops::Range<usize>], at: &[Vec3]) -> Topology {
    let spring = cloth.cloth_type == CLOTH_SPRING;
    let mut t = Topology::default();
    let mut lengths = vec![0.0f32; nodes.len()];
    for (i, node) in nodes.iter().enumerate() {
        if node.parent != NONE {
            let p = node.parent as usize;
            lengths[i] = lengths[p] + (at[i] - at[p]).length();
            t.links.push(Link { a: node.parent, b: i as u32, kind: LinkKind::Structural });
        }
        t.attributes.push(match node.parent {
            NONE if spring => Attribute::Spring,
            NONE => Attribute::Fixed,
            _ => Attribute::Move,
        });
        t.parents.push(node.parent);
    }
    for chain in chains {
        let longest = chain.clone().map(|i| lengths[i]).fold(0.0, f32::max);
        for i in chain.clone() {
            let root = nodes[i].parent == NONE;
            t.anchors.push(if root { NONE } else { chain.start as u32 });
            t.depths.push(match () {
                () if root => 0.0,
                () if longest > 1e-6 => lengths[i] / longest,
                () => 1.0,
            });
        }
    }
    if cloth.connection != CLOTH_LINES && !spring {
        tie_chains(cloth.connection == CLOTH_LOOP, nodes, chains, at, &mut t);
    }
    t.edges = t.links.iter().map(|l| [l.a, l.b]).collect();
    t
}

/// Ties each chain to the next (and, in a loop, the last to the first): every particle to the nearest one of the
/// neighbouring chain at its level, and across to the levels above and below.
fn tie_chains(ring: bool, nodes: &[Node], chains: &[std::ops::Range<usize>], at: &[Vec3], t: &mut Topology) {
    let count = chains.len();
    let pairs = if ring && count > 2 { count } else { count.saturating_sub(1) };
    let mut tied = FastSet::default();
    for k in 0..pairs {
        let (one, other) = (&chains[k], &chains[(k + 1) % count]);
        for (from, to) in [(one, other), (other, one)] {
            for a in from.clone() {
                // Level by level from `one`; only the diagonals from `other`.
                let first = if from == one { 0 } else { 1 };
                for step in first..=1 {
                    let level = nodes[a].level + step;
                    let nearest = to
                        .clone()
                        .filter(|&b| nodes[b].level == level)
                        .min_by(|&x, &y| (at[x] - at[a]).length().total_cmp(&(at[y] - at[a]).length()));
                    let Some(b) = nearest else { continue };
                    if (nodes[a].parent == NONE && nodes[b].parent == NONE) || !tied.insert((a.min(b), a.max(b))) {
                        continue;
                    }
                    t.links.push(Link { a: a as u32, b: b as u32, kind: LinkKind::Lateral });
                }
            }
        }
    }
    span_quads(nodes, &tied, t);
}

/// The surface between tied chains: two triangles for every pair of ties across them one level apart.
fn span_quads(nodes: &[Node], tied: &FastSet<(usize, usize)>, t: &mut Topology) {
    let across = |a: usize, b: usize| nodes[a].level == nodes[b].level;
    let mut pairs: Vec<(usize, usize)> = tied.iter().copied().filter(|&(a, b)| across(a, b)).collect();
    pairs.sort_unstable();
    for (a, b) in pairs {
        let (pa, pb) = (nodes[a].parent, nodes[b].parent);
        if pa == NONE || pb == NONE {
            continue;
        }
        let (pa, pb) = (pa as usize, pb as usize);
        // Roots are not tied to each other, but the surface starts at them.
        let roots = nodes[pa].parent == NONE && nodes[pb].parent == NONE;
        if pa != pb && (roots || tied.contains(&(pa.min(pb), pa.max(pb)))) {
            let [a, b, pa, pb] = [a, b, pa, pb].map(|i| i as u32);
            t.triangles.extend([[pa, pb, a], [pb, b, a]]);
        }
    }
}

impl Rig for Bones {
    fn is_valid(&self, scene: &Scene, _check_bones: bool) -> bool {
        self.nodes.iter().all(|n| n.bone == 0 || (scene.is_alive(n.bone) && parent_of(scene, n.bone) == n.scene_parent))
    }

    fn gather_scene(&mut self, scene: &Scene, cloth: &SimCloth, pose: &mut Pose) -> bool {
        pose.positions.clear();
        pose.normals.clear();
        pose.axes.clear();
        let spring = cloth.cloth_type == CLOTH_SPRING;
        let axis = cloth.spring_axis.normalize();
        for (i, node) in self.nodes.iter().enumerate() {
            let position = if node.bone == 0 {
                let above = self.nodes[node.parent as usize].bone;
                scene.local_to_world(above).transform_point(node.tip)
            } else {
                let t = scene.transform(node.bone);
                let (parent_rotation, parent_world_inv) = if node.parent == NONE && node.scene_parent != 0 {
                    (
                        scene.rotation(node.scene_parent),
                        if spring { scene.local_to_world(node.scene_parent).inverse() } else { Mat4::IDENTITY },
                    )
                } else {
                    (Quat::IDENTITY, Mat4::IDENTITY)
                };
                self.own[i] = Own {
                    rotation: scene.rotation(node.bone),
                    local_position: t.local_position,
                    local_rotation: t.local_rotation,
                    parent_rotation,
                    parent_world_inv,
                };
                scene.position(node.bone)
            };
            pose.positions.push(position);
            if spring {
                let root = node.parent == NONE;
                pose.axes.push(if root { self.own[i].rotation.rotate(axis) } else { Vec3::ZERO });
            }
        }
        pose.positions.iter().all(|&p| finite(p))
    }

    fn build_pose(&mut self, _cloth: &SimCloth, _pose: &mut Pose) -> bool {
        true
    }

    fn compute_write(&mut self, cloth: &SimCloth, pose: &Pose, positions: &[Vec3]) {
        let blend = cloth.blend_weight.clamp(0.0, 1.0);
        self.written.clear();
        if blend <= 0.0 {
            return;
        }
        self.turns.clear();
        self.turns.resize(self.nodes.len(), Quat::IDENTITY);
        for (i, node) in self.nodes.iter().enumerate() {
            if node.bone == 0 {
                continue;
            }
            let own = self.own[i];
            let above = if node.parent == NONE { Quat::IDENTITY } else { self.turns[node.parent as usize] };
            let (mut animated, mut simulated) = (Vec3::ZERO, Vec3::ZERO);
            for &c in &node.children {
                animated += pose.positions[c as usize] - pose.positions[i];
                simulated += positions[c as usize] - positions[i];
            }
            self.turns[i] = (from_to(above.rotate(animated), simulated) * above).normalized();
            let parent_rotation = match node.parent {
                NONE => own.parent_rotation,
                p => self.turns[p as usize] * self.own[p as usize].rotation,
            };
            let local = (parent_rotation.inverse() * (self.turns[i] * own.rotation)).normalized();
            let rotation = Quat::slerp(own.local_rotation, local, blend);
            let mut position = own.local_position;
            if node.parent == NONE && cloth.cloth_type == CLOTH_SPRING {
                let moved = if node.scene_parent == 0 {
                    positions[i]
                } else {
                    own.parent_world_inv.transform_point(positions[i])
                };
                position = own.local_position.lerp(moved, blend);
            }
            self.written.push(Written {
                bone: node.bone,
                position: (own.local_position, position),
                rotation: (own.local_rotation, rotation),
            });
        }
    }

    fn commit_write(&mut self, scene: &mut Scene, _cloth: &SimCloth, _pose: &Pose, _positions: &[Vec3]) {
        for w in &self.written {
            let mut t = scene.transform_mut(w.bone);
            t.local_position = w.position.1;
            t.local_rotation = w.rotation.1;
        }
    }

    fn restore(&mut self, scene: &mut Scene) {
        for w in self.written.drain(..) {
            if !scene.is_alive(w.bone) {
                continue;
            }
            // A value something else set since the write stays: it is the bone's own pose now.
            let now = *scene.transform(w.bone);
            let position = now.local_position == w.position.1 && w.position.0 != w.position.1;
            let rotation = now.local_rotation == w.rotation.1 && w.rotation.0 != w.rotation.1;
            if position || rotation {
                let mut t = scene.transform_mut(w.bone);
                if position {
                    t.local_position = w.position.0;
                }
                if rotation {
                    t.local_rotation = w.rotation.0;
                }
            }
        }
    }
}
