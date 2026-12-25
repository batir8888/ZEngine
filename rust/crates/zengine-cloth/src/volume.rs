//! A signed-volume constraint per closed shell of the simulation mesh.

use zengine_core::FastMap;
use zengine_math::Vec3;

use crate::solver::{Topology, Touch};

#[derive(Clone, Debug, Default)]
struct Shell {
    vertices: Vec<usize>,
    faces: Vec<[usize; 3]>,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Volumes {
    shells: Vec<Shell>,
    gradients: Vec<Vec3>,
}

impl Volumes {
    /// Partition once, after welding, reduction and pinning. Every undirected edge must occur
    /// exactly twice in opposite directions, including edges between two fixed particles.
    pub(crate) fn new(t: &Topology) -> Self {
        let mut incident = vec![Vec::new(); t.len()];
        for (i, face) in t.triangles.iter().enumerate() {
            for &v in face {
                incident[v as usize].push(i);
            }
        }
        let mut seen = vec![false; t.triangles.len()];
        let mut shells = Vec::new();
        let mut stack = Vec::new();
        let mut edges = FastMap::default();
        for first in 0..t.len() {
            if incident[first].is_empty() {
                continue;
            }
            let mut shell = Shell::default();
            edges.clear();
            stack.push(first);
            while let Some(i) = stack.pop() {
                if incident[i].is_empty() {
                    continue;
                }
                shell.vertices.push(i);
                for f in incident[i].drain(..) {
                    if std::mem::replace(&mut seen[f], true) {
                        continue;
                    }
                    let [a, b, c] = t.triangles[f].map(|v| v as usize);
                    shell.faces.push([a, b, c]);
                    stack.extend([a, b, c]);
                    for (u, v) in [(a, b), (b, c), (c, a)] {
                        let counts = edges.entry((u.min(v), u.max(v))).or_insert([0u32; 2]);
                        counts[usize::from(u < v)] += 1;
                    }
                }
            }
            if edges.values().all(|&counts| counts == [1, 1]) {
                shells.push(shell);
            }
        }
        let gradients = if shells.is_empty() { Vec::new() } else { vec![Vec3::ZERO; t.len()] };
        Self { shells, gradients }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.shells.is_empty()
    }

    pub(crate) fn vertex_count(&self) -> usize {
        self.shells.iter().map(|s| s.vertices.len()).sum()
    }

    pub(crate) fn solve(&mut self, positions: &mut [Vec3], base: &[Vec3], inv_mass: &[f32], touches: &[Touch], k: f32) {
        for shell in &self.shells {
            // Six times the volume. Local origins avoid cancellation far from the world origin.
            let origin = positions[shell.vertices[0]];
            let rest_origin = base[shell.vertices[0]];
            let mut current = 0.0f64;
            let mut rest = 0.0f64;
            for &i in &shell.vertices {
                self.gradients[i] = Vec3::ZERO;
            }
            for &[a, b, c] in &shell.faces {
                let area = (positions[b] - positions[a]).cross(positions[c] - positions[a]);
                current += (positions[a] - origin).dot(area) as f64;
                rest += (base[a] - rest_origin).dot((base[b] - base[a]).cross(base[c] - base[a])) as f64;
                // On a closed oriented fan the edge terms cancel, leaving the sum of face area vectors.
                for i in [a, b, c] {
                    self.gradients[i] += area;
                }
            }
            let error = (rest - current) as f32;
            let mut denom = 0.0;
            let mut max_sq = 0.0f32;
            for &i in &shell.vertices {
                // A contact can slide, but cannot expand into its support.
                let n = touches[i].normal;
                let into = self.gradients[i].dot(n);
                if into * error < 0.0 && n.dot(n) > 1e-12 {
                    self.gradients[i] -= n * (into / n.dot(n));
                }
                let g = self.gradients[i];
                let weighted = inv_mass[i] * g.dot(g);
                denom += weighted;
                max_sq = max_sq.max(inv_mass[i] * weighted);
            }
            if denom <= 1e-20 || rest.abs() <= 1e-12 {
                continue;
            }
            // Bound the displacement even if a shell collapses almost to a point.
            let limit = 0.1 * (rest.abs() as f32).cbrt() / max_sq.sqrt();
            let scale = (error * k / denom).clamp(-limit, limit);
            for &i in &shell.vertices {
                positions[i] += self.gradients[i] * (inv_mass[i] * scale);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::solver::Attribute;

    #[test]
    fn signed_shells_solve_independently_and_reject_bad_seams() {
        let mut t = Topology { attributes: vec![Attribute::Move; 16], ..Topology::default() };
        let mut base = Vec::new();
        for i in 0..4 {
            let origin = Vec3::new(500.0, 100.0, 4.0 * i as f32);
            base.extend([origin, origin + Vec3::RIGHT, origin + Vec3::UP, origin + Vec3::FORWARD]);
            let mut faces = [[0, 1, 2], [1, 3, 2], [2, 3, 0], [3, 1, 0]];
            match i {
                1 => faces.iter_mut().for_each(|f| f.swap(0, 1)),
                2 => faces[0].swap(0, 1),
                _ => {}
            }
            t.triangles.extend(faces.map(|f| f.map(|v| v + 4 * i)));
            if i == 3 {
                t.triangles.pop();
            }
        }
        let mut volumes = Volumes::new(&t);
        assert_eq!(volumes.shells.len(), 2);
        let mut p = base.clone();
        let mut masses = vec![0.0; 16];
        for i in [3, 7, 11, 15] {
            p[i].z -= 0.3;
            masses[i] = 1.0;
        }
        let before = p.clone();
        for _ in 0..5 {
            volumes.solve(&mut p, &base, &masses, &[Touch::default(); 16], 1.0);
        }
        assert_eq!(&p[..8], &base[..8]);
        assert_eq!(&p[8..], &before[8..]);
    }
}
