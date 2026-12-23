//! Gizmos and debug lines: world-space line lists queued for the next scene pass that draws lines, the same for every
//! backend. Lines with depth testing come first, those over everything after them.

use zengine_math::{Aabb, Color, Mat4, Vec3};

use crate::cb::{self, LineVertex};

#[derive(Default)]
pub(crate) struct DebugLines {
    /// Line list vertices drawn with depth testing.
    pub depth: Vec<LineVertex>,
    /// Line list vertices drawn over everything.
    pub overlay: Vec<LineVertex>,
    /// What [`DebugLines::stash`] set aside.
    stash_depth: Vec<LineVertex>,
    stash_overlay: Vec<LineVertex>,
}

impl DebugLines {
    pub fn line(&mut self, a: Vec3, b: Vec3, c: Color, depth_test: bool) {
        let v = if depth_test { &mut self.depth } else { &mut self.overlay };
        let col = cb::color(c);
        v.push(LineVertex { pos: [a.x, a.y, a.z], color: col });
        v.push(LineVertex { pos: [b.x, b.y, b.z], color: col });
    }

    pub fn aabb(&mut self, b: &Aabb, c: Color, depth_test: bool) {
        if !b.is_valid() {
            return;
        }
        let p: [Vec3; 8] = std::array::from_fn(|i| {
            Vec3::new(
                if i & 1 != 0 { b.max.x } else { b.min.x },
                if i & 2 != 0 { b.max.y } else { b.min.y },
                if i & 4 != 0 { b.max.z } else { b.min.z },
            )
        });
        self.box_edges(&p, c, depth_test);
    }

    pub fn oriented_box(&mut self, world: &Mat4, center: Vec3, ext: Vec3, c: Color, depth_test: bool) {
        let p: [Vec3; 8] = std::array::from_fn(|i| {
            world.transform_point(Vec3::new(
                center.x + if i & 1 != 0 { ext.x } else { -ext.x },
                center.y + if i & 2 != 0 { ext.y } else { -ext.y },
                center.z + if i & 4 != 0 { ext.z } else { -ext.z },
            ))
        });
        self.box_edges(&p, c, depth_test);
    }

    fn box_edges(&mut self, p: &[Vec3; 8], c: Color, depth_test: bool) {
        const EDGES: [[usize; 2]; 12] =
            [[0, 1], [2, 3], [4, 5], [6, 7], [0, 2], [1, 3], [4, 6], [5, 7], [0, 4], [1, 5], [2, 6], [3, 7]];
        for e in EDGES {
            self.line(p[e[0]], p[e[1]], c, depth_test);
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn circle(&mut self, center: Vec3, u: Vec3, v: Vec3, r: f32, c: Color, depth_test: bool, segments: u32) {
        let mut prev = center + u * r;
        for i in 1..=segments {
            let a = i as f32 / segments as f32 * 2.0 * zengine_math::PI;
            let p = center + u * (a.cos() * r) + v * (a.sin() * r);
            self.line(prev, p, c, depth_test);
            prev = p;
        }
    }

    pub fn arrow_head(&mut self, tip: Vec3, dir: Vec3, length: f32, radius: f32, c: Color, depth_test: bool) {
        let d = dir.normalize();
        let base = tip - d * length;
        let u = d.cross(if d.y.abs() > 0.9 { Vec3::RIGHT } else { Vec3::UP }).normalize();
        let v = d.cross(u);
        for i in 0..8 {
            let a = i as f32 / 8.0 * 2.0 * zengine_math::PI;
            self.line(tip, base + u * (a.cos() * radius) + v * (a.sin() * radius), c, depth_test);
        }
        self.circle(base, u, v, radius, c, depth_test, 16);
    }

    /// Sets the queued lines aside (e.g. lines meant for another view) until [`DebugLines::restore`].
    pub fn stash(&mut self) {
        std::mem::swap(&mut self.stash_depth, &mut self.depth);
        std::mem::swap(&mut self.stash_overlay, &mut self.overlay);
        self.depth.clear();
        self.overlay.clear();
    }

    pub fn restore(&mut self) {
        self.depth.append(&mut self.stash_depth);
        self.overlay.append(&mut self.stash_overlay);
    }

    pub fn is_empty(&self) -> bool {
        self.depth.is_empty() && self.overlay.is_empty()
    }

    pub fn len(&self) -> usize {
        self.depth.len() + self.overlay.len()
    }

    pub fn clear(&mut self) {
        self.depth.clear();
        self.overlay.clear();
    }

    /// Moves the lines over everything behind those with depth testing, all in `depth` now; the count of the latter.
    pub fn join(&mut self) -> u32 {
        let depth_count = self.depth.len() as u32;
        self.depth.append(&mut self.overlay);
        depth_count
    }

    /// After a view: one with debug lines used them up; one without leaves them for the next view that draws them (a
    /// camera into a render texture before the game camera), unless too many piled up. Both lists keep their capacity.
    pub fn after_view(&mut self, draw_debug_lines: bool) {
        if draw_debug_lines || self.depth.len() + self.overlay.len() > 1 << 20 {
            self.depth.clear();
            self.overlay.clear();
        }
    }
}
