//! A hash grid over boxes, rebuilt whenever its contents move: which of them lie near a box.

use zengine_math::Vec3;

/// A box: its least and greatest corner.
pub(crate) type Bounds = (Vec3, Vec3);

/// Boxes spanning more cells than this are kept aside and tested against every query.
const MOST_CELLS: i64 = 64;

pub(crate) fn overlap(a: &Bounds, b: &Bounds) -> bool {
    a.0.x <= b.1.x && a.1.x >= b.0.x && a.0.y <= b.1.y && a.1.y >= b.0.y && a.0.z <= b.1.z && a.1.z >= b.0.z
}

#[derive(Default, Debug)]
pub(crate) struct Grid {
    boxes: Vec<Bounds>,
    /// The first cell of each box.
    firsts: Vec<[i32; 3]>,
    /// Precomputed `(low, high, cell_count)` per box, avoiding 3x repeated `cells()` calls in `build`.
    ranges: Vec<([i32; 3], [i32; 3], i64)>,
    cell: f32,
    inv_cell: f32,
    mask: u32,
    strides: [u32; 2],
    /// Where each bucket's entries start in `entries` (one more than there are buckets).
    starts: Vec<u32>,
    /// A box in a cell.
    entries: Vec<([i32; 3], u32)>,
    big: Vec<u32>,
}

/// The first and last cell of a box, and how many cells that is.
#[inline]
fn cells_inv(b: &Bounds, inv_cell: f32) -> ([i32; 3], [i32; 3], i64) {
    #[cfg(target_arch = "x86_64")]
    let at = |v| crate::simd::cell(v, inv_cell);
    #[cfg(not(target_arch = "x86_64"))]
    let at = |v: Vec3| [v.x, v.y, v.z].map(|x| (x * inv_cell).floor().clamp(-1.0e9, 1.0e9) as i32);
    let (low, high) = (at(b.0), at(b.1));
    let count = (0..3).map(|i| i64::from(high[i]) - i64::from(low[i]) + 1).fold(1i64, i64::saturating_mul);
    (low, high, count)
}

fn each_cell(low: [i32; 3], high: [i32; 3], mut f: impl FnMut([i32; 3])) {
    for x in low[0]..=high[0] {
        for y in low[1]..=high[1] {
            for z in low[2]..=high[2] {
                f([x, y, z]);
            }
        }
    }
}

#[inline]
fn bucket(c: [i32; 3], strides: [u32; 2], mask: u32) -> usize {
    // Linear addressing keeps spatial neighbours close in cache. Taking
    // the low bits handles negative origins and sparse or unbounded worlds.
    // The full cell key is still checked in query.
    let index = (c[0] as u32)
        .wrapping_mul(strides[0])
        .wrapping_add((c[1] as u32).wrapping_mul(strides[1]))
        .wrapping_add(c[2] as u32);
    (index & mask) as usize
}

impl Grid {
    /// Takes `boxes` (numbered from zero) into cells of size `cell`.
    pub(crate) fn build(&mut self, cell: f32, boxes: impl Iterator<Item = Bounds>) {
        self.cell = cell.max(1e-4);
        self.inv_cell = 1.0 / self.cell;
        self.boxes.clear();
        self.boxes.extend(boxes);
        self.big.clear();
        self.firsts.clear();
        self.ranges.clear();
        self.firsts.reserve(self.boxes.len());
        self.ranges.reserve(self.boxes.len());
        let mut wanted = 0i64;
        let mut min_yz = [i32::MAX; 2];
        let mut max_yz = [i32::MIN; 2];
        for (i, b) in self.boxes.iter().enumerate() {
            let (low, high, count) = cells_inv(b, self.inv_cell);
            self.firsts.push(low);
            self.ranges.push((low, high, count));
            if count > MOST_CELLS {
                self.big.push(i as u32);
            } else {
                wanted += count;
                for k in 0..2 {
                    min_yz[k] = min_yz[k].min(low[k + 1]);
                    max_yz[k] = max_yz[k].max(high[k + 1]);
                }
            }
        }
        let buckets = (wanted.max(1) as usize).next_power_of_two().max(64);
        self.mask = buckets as u32 - 1;
        // Very sparse grids can exceed the bucket count. Use odd
        // multipliers there to avoid mapping entire columns to one bucket.
        let stride = |k: usize| (max_yz[k].saturating_sub(min_yz[k]).max(0) as u32 + 1) | 1;
        self.strides = [stride(0).wrapping_mul(stride(1)), stride(1)];
        self.starts.clear();
        self.starts.resize(buckets + 1, 0);
        // Count each bucket from precomputed ranges, turn counts into ends, then fill backwards.
        for &(low, high, count) in &self.ranges {
            if count > MOST_CELLS {
                continue;
            }
            each_cell(low, high, |c| self.starts[bucket(c, self.strides, self.mask)] += 1);
        }
        let mut sum = 0;
        for s in &mut self.starts {
            sum += *s;
            *s = sum;
        }
        self.entries.clear();
        self.entries.resize(sum as usize, ([0; 3], 0));
        for (i, &(low, high, count)) in self.ranges.iter().enumerate() {
            if count > MOST_CELLS {
                continue;
            }
            each_cell(low, high, |c| {
                let slot = &mut self.starts[bucket(c, self.strides, self.mask)];
                *slot -= 1;
                self.entries[*slot as usize] = (c, i as u32);
            });
        }
    }

    /// Reports each overlapping box numbered at least `first_index` once.
    pub(crate) fn query(&self, query: &Bounds, first_index: u32, mut found: impl FnMut(u32)) {
        if self.boxes.is_empty() {
            return;
        }
        let (low, high, count) = cells_inv(query, self.inv_cell);
        if count > MOST_CELLS {
            (first_index..self.boxes.len() as u32).filter(|&i| overlap(query, &self.boxes[i as usize])).for_each(found);
            return;
        }
        each_cell(low, high, |c| {
            let bucket = bucket(c, self.strides, self.mask);
            for &(cell, i) in &self.entries[self.starts[bucket] as usize..self.starts[bucket + 1] as usize] {
                if i < first_index || cell != c {
                    continue;
                }
                // A pair shares several cells: test it only in the first of them.
                let first = self.firsts[i as usize];
                if (0..3).all(|k| c[k] == first[k].max(low[k])) && overlap(query, &self.boxes[i as usize]) {
                    found(i);
                }
            }
        });
        for &i in &self.big {
            if i >= first_index && overlap(query, &self.boxes[i as usize]) {
                found(i);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Boxes of all sizes scattered by a fixed generator.
    fn scattered(count: usize, mut seed: u32) -> Vec<Bounds> {
        let mut next = move || {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 8) as f32 / (1u32 << 24) as f32
        };
        (0..count)
            .map(|i| {
                let at = Vec3::new(next() * 4.0 - 2.0, next() * 4.0 - 2.0, next() * 4.0 - 2.0);
                let size = if i % 17 == 0 { 3.0 } else { 0.3 };
                (at, at + Vec3::new(next() * size, next() * size, next() * size))
            })
            .collect()
    }

    #[test]
    fn queries_find_exactly_the_overlapping_boxes_once() {
        let boxes = scattered(300, 7);
        let mut grid = Grid::default();
        for cell in [0.05, 0.25, 2.0] {
            grid.build(cell, boxes.iter().copied());
            for query in scattered(60, 99).iter().chain([&(Vec3::new(-9.0, -9.0, -9.0), Vec3::new(9.0, 9.0, 9.0))]) {
                let mut found = Vec::new();
                grid.query(query, 0, |i| found.push(i));
                found.sort_unstable();
                let expected: Vec<u32> =
                    (0..boxes.len() as u32).filter(|&i| overlap(query, &boxes[i as usize])).collect();
                assert_eq!(found, expected, "cell {cell}");
                found.clear();
                grid.query(query, 137, |i| found.push(i));
                found.sort_unstable();
                assert!(found.into_iter().eq(expected.into_iter().filter(|&i| i >= 137)));
            }
        }
        grid.build(1.0, std::iter::empty());
        grid.query(&boxes[0], 0, |_| panic!("empty"));
    }
}
