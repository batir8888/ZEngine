//! Sparse vertex deformers of skinned renderers: scripts move a few nodes, each vertex follows some of them.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use zengine_math::Vec3;

/// Most nodes a deformer takes.
pub const MAX_DEFORMER_NODES: usize = 1 << 16;

/// Numbers every state of every deformer, so equal versions mean equal offsets.
static VERSION: AtomicU64 = AtomicU64::new(1);

fn next_version() -> u64 {
    VERSION.fetch_add(1, Ordering::Relaxed)
}

/// Which nodes each vertex follows and by how much: the influences of vertex `v` are
/// `influences[starts[v]..starts[v + 1]]`.
#[derive(Debug)]
struct Binding {
    starts: Vec<u32>,
    influences: Vec<(u32, f32)>,
    /// The largest sum of absolute weights of a vertex.
    max_weight: f32,
}

/// A renderer's deformer: a vertex moves by the sum of its nodes' offsets times their weights, added to the rest
/// pose after the blend shapes and before the bones. A runtime state of the renderer (scripts bind it): scenes do not
/// store it.
#[derive(Clone, Debug)]
pub struct VertexDeformer {
    /// The mesh reference it was bound to.
    mesh: String,
    binding: Arc<Binding>,
    /// One per node.
    positions: Vec<Vec3>,
    /// One per node once a script set any; empty before.
    normals: Vec<Vec3>,
    version: u64,
    /// No offset moves anything.
    rest: bool,
    reach: f32,
}

impl VertexDeformer {
    /// True when both deformers share the same immutable mesh binding (so offsets can be updated in place).
    pub fn same_binding(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.binding, &other.binding) && self.positions.len() == other.positions.len()
    }

    /// Copies offset state and version from `other` in place, reusing existing `Vec` allocations.
    pub fn copy_from(&mut self, other: &Self) {
        self.positions.clone_from(&other.positions);
        self.normals.clone_from(&other.normals);
        self.version = other.version;
        self.rest = other.rest;
        self.reach = other.reach;
    }

    /// A deformer of `nodes` nodes over the `vertex_count` vertices of `mesh`, at rest. Entry `i` makes vertex
    /// `vertices[i]` follow node `node[i]` by `weights[i]`; entries come in any order, a vertex without any stays and
    /// entries of one vertex and node add up. None: no or too many nodes, lists of different lengths, a vertex or a
    /// node out of range or a weight that is not finite.
    pub fn new(
        mesh: &str,
        vertex_count: usize,
        nodes: usize,
        vertices: &[i32],
        node: &[i32],
        weights: &[f32],
    ) -> Option<Self> {
        let n = vertices.len();
        if !(1..=MAX_DEFORMER_NODES).contains(&nodes) || node.len() != n || weights.len() != n {
            return None;
        }
        u32::try_from(n).ok()?;
        let inside = |i: i32, len: usize| usize::try_from(i).is_ok_and(|i| i < len);
        let mut starts = vec![0u32; vertex_count + 1];
        for i in 0..n {
            if !inside(vertices[i], vertex_count) || !inside(node[i], nodes) || !weights[i].is_finite() {
                return None;
            }
            starts[vertices[i] as usize + 1] += 1;
        }
        for v in 0..vertex_count {
            starts[v + 1] += starts[v];
        }
        let mut at = starts.clone();
        let mut influences = vec![(0u32, 0.0f32); n];
        for i in 0..n {
            let slot = &mut at[vertices[i] as usize];
            influences[*slot as usize] = (node[i] as u32, weights[i]);
            *slot += 1;
        }
        let max_weight = starts
            .array_windows()
            .map(|&[s, e]| influences[s as usize..e as usize].iter().map(|&(_, w)| w.abs()).sum::<f32>())
            .fold(0.0, f32::max);
        Some(Self {
            mesh: mesh.to_owned(),
            binding: Arc::new(Binding { starts, influences, max_weight }),
            positions: vec![Vec3::ZERO; nodes],
            normals: Vec::new(),
            version: next_version(),
            rest: true,
            reach: 0.0,
        })
    }

    /// Whether it deforms mesh `mesh` of `vertex_count` vertices: the one it was bound to.
    pub fn applies_to(&self, mesh: &str, vertex_count: usize) -> bool {
        self.mesh == mesh && self.vertex_count() == vertex_count
    }

    pub fn vertex_count(&self) -> usize {
        self.binding.starts.len() - 1
    }

    pub fn node_count(&self) -> usize {
        self.positions.len()
    }

    /// Changes with the offsets (and differs between deformers).
    pub fn version(&self) -> u64 {
        self.version
    }

    /// Every offset is zero.
    pub fn is_rest(&self) -> bool {
        self.rest
    }

    /// No vertex moves further than this in mesh space.
    pub fn reach(&self) -> f32 {
        self.reach
    }

    /// Sets the position offsets of the nodes from `start` on, and with `normals` (as many, or none to keep them) their
    /// normal offsets, x, y, z per node in mesh space; the nodes past the last are ignored. How many nodes were set.
    /// None (nothing changes): a value that is not finite, or normals of another length.
    pub fn set(&mut self, start: usize, positions: &[f32], normals: &[f32]) -> Option<usize> {
        if (!normals.is_empty() && normals.len() != positions.len())
            || positions.iter().chain(normals).any(|f| !f.is_finite())
        {
            return None;
        }
        let n = (positions.len() / 3).min(self.node_count().saturating_sub(start));
        if n == 0 {
            return Some(0);
        }
        let mut changed = write(&mut self.positions[start..start + n], positions);
        if !normals.is_empty() {
            self.normals.resize(self.positions.len(), Vec3::ZERO);
            changed |= write(&mut self.normals[start..start + n], normals);
        }
        if changed {
            self.version = next_version();
            self.rest = self.positions.iter().chain(&self.normals).all(|&o| o == Vec3::ZERO);
            let longest = self.positions.iter().map(|p| p.length()).fold(0.0, f32::max);
            self.reach = longest * self.binding.max_weight;
        }
        Some(n)
    }

    /// Calls `f` with every vertex that follows a node and its position and normal offsets (the normal one is zero
    /// until a script sets normals, and `normals_moved` says whether it has).
    pub fn offsets(&self, mut f: impl FnMut(usize, Vec3, Vec3)) {
        let Binding { starts, influences, .. } = &*self.binding;
        let normals = !self.normals.is_empty();
        for (v, &[s, e]) in starts.array_windows().enumerate() {
            let own = &influences[s as usize..e as usize];
            if own.is_empty() {
                continue;
            }
            let (mut p, mut n) = (Vec3::ZERO, Vec3::ZERO);
            for &(node, weight) in own {
                p += self.positions[node as usize] * weight;
                if normals {
                    n += self.normals[node as usize] * weight;
                }
            }
            f(v, p, n);
        }
    }

    pub fn moves_normals(&self) -> bool {
        !self.normals.is_empty()
    }

    /// Stable pointer key of the immutable vertex-to-node binding (for GPU CSR buffer caching, backlog G-14.2).
    pub fn binding_key(&self) -> usize {
        Arc::as_ptr(&self.binding) as usize
    }

    /// CSR vertex start offsets (`len == vertex_count + 1`).
    pub fn binding_starts(&self) -> &[u32] {
        &self.binding.starts
    }

    /// CSR `(node_index, weight)` influences indexed by [`Self::binding_starts`].
    pub fn binding_influences(&self) -> &[(u32, f32)] {
        &self.binding.influences
    }

    /// Per-node mesh-space position offsets.
    pub fn node_positions(&self) -> &[Vec3] {
        &self.positions
    }

    /// Per-node mesh-space normal offsets (empty when [`Self::moves_normals`] is false).
    pub fn node_normals(&self) -> &[Vec3] {
        &self.normals
    }

    /// The position and normal offsets of vertex `v` alone, as [`VertexDeformer::offsets`] gives them (zero for one
    /// that follows no node).
    pub fn offset_of(&self, v: usize) -> (Vec3, Vec3) {
        let Binding { starts, influences, .. } = &*self.binding;
        let (mut p, mut n) = (Vec3::ZERO, Vec3::ZERO);
        if let Some(&[from, to]) = starts.get(v..v + 2) {
            for &(node, weight) in &influences[from as usize..to as usize] {
                p += self.positions[node as usize] * weight;
                if !self.normals.is_empty() {
                    n += self.normals[node as usize] * weight;
                }
            }
        }
        (p, n)
    }
}

/// Writes the first `out.len()` triples of `values` into `out`; whether any differed.
fn write(out: &mut [Vec3], values: &[f32]) -> bool {
    let mut changed = false;
    for (o, v) in out.iter_mut().zip(values.as_chunks::<3>().0) {
        let new = Vec3::new(v[0], v[1], v[2]);
        changed |= *o != new;
        *o = new;
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deformer_moves_vertices_by_their_nodes() {
        // Vertex 0 follows node 1 whole, vertex 2 both by halves (node 0 in two entries), vertex 1 none.
        let mut d = VertexDeformer::new("m", 3, 2, &[2, 0, 2, 2], &[0, 1, 1, 0], &[0.25, 1.0, 0.5, 0.25]).unwrap();
        assert!(d.applies_to("m", 3) && !d.applies_to("other", 3) && !d.applies_to("m", 4));
        assert!(d.is_rest() && d.reach() == 0.0);
        let bound = d.version();
        assert_eq!(d.set(0, &[2.0, 0.0, 0.0, 0.0, 4.0, 0.0, 9.0, 9.0, 9.0], &[]), Some(2));
        assert!(!d.is_rest() && d.version() != bound);
        assert_eq!(d.reach(), 4.0);
        let moved = |d: &VertexDeformer| {
            let mut out = Vec::new();
            d.offsets(|v, p, n| out.push((v, p, n)));
            out
        };
        let (up, both) = (Vec3::new(0.0, 4.0, 0.0), Vec3::new(1.0, 2.0, 0.0));
        assert_eq!(moved(&d), [(0, up, Vec3::ZERO), (2, both, Vec3::ZERO)]);
        let one = |v: usize| d.offset_of(v).0;
        assert_eq!([one(0), one(1), one(2), one(3), one(9)], [up, Vec3::ZERO, both, Vec3::ZERO, Vec3::ZERO]);

        // The same values again change nothing; normals come with their own offsets.
        let set = d.version();
        assert_eq!(d.set(1, &[0.0, 4.0, 0.0], &[]), Some(1));
        assert_eq!(d.version(), set);
        assert_eq!(d.set(1, &[0.0, 4.0, 0.0], &[0.0, 0.0, 1.0]), Some(1));
        assert!(d.version() != set && d.moves_normals());
        assert_eq!(moved(&d)[0].2, Vec3::new(0.0, 0.0, 1.0));

        assert_eq!(d.set(2, &[1.0, 1.0, 1.0], &[]), Some(0));
        assert_eq!(d.set(0, &[f32::NAN, 0.0, 0.0], &[]), None);
        assert_eq!(d.set(0, &[0.0; 3], &[0.0; 6]), None);
        d.set(0, &[0.0; 6], &[0.0; 6]);
        assert!(d.is_rest() && d.reach() == 0.0);
    }

    #[test]
    fn deformer_refuses_entries_out_of_range() {
        let bad = |nodes, v: &[i32], n: &[i32], w: &[f32]| VertexDeformer::new("m", 2, nodes, v, n, w).is_none();
        assert!(bad(0, &[], &[], &[]));
        assert!(bad(MAX_DEFORMER_NODES + 1, &[], &[], &[]));
        assert!(bad(1, &[2], &[0], &[1.0]));
        assert!(bad(1, &[-1], &[0], &[1.0]));
        assert!(bad(1, &[0], &[1], &[1.0]));
        assert!(bad(1, &[0], &[0], &[f32::INFINITY]));
        assert!(bad(1, &[0], &[0, 0], &[1.0]));
        assert!(!bad(1, &[], &[], &[]));
    }
}
