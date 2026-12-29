//! Ordered in-place projections. A change to the order of constraints incident
//! on a vertex changes Gauss-Seidel convergence and can change the final drape.

use zengine_math::Vec3;
use zengine_platform::JobSystem;

#[derive(Clone, Debug)]
struct Row<const N: usize> {
    index: u32,
    vertices: [u32; N],
}

#[derive(Clone, Debug, Default)]
pub(super) struct Plan<const N: usize> {
    lanes: Vec<Vec<Row<N>>>,
    tail: Vec<Row<N>>,
    particles: usize,
}

impl<const N: usize> Plan<N> {
    /// Build once for immutable mesh topology. Adjacent faces usually share
    /// vertices, so try consecutive strips. Defer a row that crosses strips
    /// AND all subsequent rows depending on its output to the ordered tail.
    pub fn build(particles: usize, rows: usize, grain: usize, vertices: impl Fn(usize) -> [u32; N]) -> Self {
        if cfg!(target_os = "emscripten") || rows < 2 * grain || rows > u32::MAX as usize {
            return Self::default();
        }
        let count = (rows / grain).min(4).min(JobSystem::get().worker_count() + 1);
        if count < 2 {
            return Self::default();
        }
        let strip = rows.div_ceil(count);
        let mut plan =
            Self { lanes: (0..count).map(|_| Vec::with_capacity(strip)).collect(), tail: Vec::new(), particles };
        let mut owner = vec![usize::MAX; particles];
        let mut next = 0;
        for i in 0..rows {
            let row = Row { index: i as u32, vertices: vertices(i) };
            // Continue a strip across a nominal cut if the next row depends
            // on it. Cutting a chain in half would serialize its entire suffix.
            let mut lane = usize::MAX;
            for v in row.vertices {
                let prior = owner[v as usize];
                if prior != usize::MAX {
                    if lane != usize::MAX && prior != lane {
                        lane = count;
                        break;
                    }
                    lane = prior;
                }
            }
            if lane == usize::MAX {
                if plan.lanes[next].len() >= strip / 2 {
                    next = (0..count).min_by_key(|&j| plan.lanes[j].len()).unwrap_or(0);
                }
                lane = next;
            }
            for v in row.vertices {
                owner[v as usize] = lane;
            }
            if lane == count {
                plan.tail.push(row);
            } else {
                plan.lanes[lane].push(row);
            }
        }
        let longest = plan.lanes.iter().map(Vec::len).max().unwrap_or_default();
        if rows - longest - plan.tail.len() < grain / 2 {
            // A long dependency chain is cheaper to solve directly.
            return Self::default();
        }
        // A connected strip can absorb another lane. Do not wake idle workers.
        plan.lanes.retain(|lane| !lane.is_empty());
        plan.lanes.sort_by_key(|lane| std::cmp::Reverse(lane.len()));
        plan
    }

    /// Returns false for the original, linear path. The row data is private
    /// and never re-read from a caller's possibly changed topology.
    #[inline]
    pub fn project(&self, positions: &mut [Vec3], project: impl Fn(usize, [u32; N], &mut [Vec3; N]) + Sync) -> bool {
        if self.lanes.is_empty() {
            return false;
        }
        assert_eq!(positions.len(), self.particles);
        let base = positions.as_mut_ptr() as usize;
        let run = |rows: &[Row<N>]| {
            for row in rows {
                // SAFETY: build bounds-checks all vertices against 'particles'.
                // Each referenced vertex belongs to at most one concurrent lane.
                // All loads finish before the stores, even for repeated corners.
                let ptr = base as *mut Vec3;
                let mut p = row.vertices.map(|i| unsafe { *ptr.add(i as usize) });
                project(row.index as usize, row.vertices, &mut p);
                for (i, v) in row.vertices.into_iter().zip(p) {
                    // SAFETY: same ownership as the loads. No slice references
                    // into positions exist during parallel_for.
                    unsafe { *ptr.add(i as usize) = v };
                }
            }
        };
        JobSystem::get().parallel_for(self.lanes.len(), |i| run(&self.lanes[i]));
        // parallel_for joins before returning, so shared boundaries are safe.
        run(&self.tail);
        true
    }
}
