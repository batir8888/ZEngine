//! Compact cell lists shared by probe lighting and 2D light seeding. The first list
//! is global. Each following list contains the lights that overlap one grid cell.
#[derive(Clone, Copy)]
pub(super) struct LightRange {
    pub id: u32,
    pub lo: [usize; 3],
    pub hi: [usize; 3],
    pub global: bool,
}

impl LightRange {
    fn visit(&self, dims: [usize; 3], mut f: impl FnMut(usize)) {
        if self.global {
            f(0);
            return;
        }
        for z in self.lo[2]..=self.hi[2] {
            for y in self.lo[1]..=self.hi[1] {
                let row = 1 + (z * dims[1] + y) * dims[0];
                for x in self.lo[0]..=self.hi[0] {
                    f(row + x);
                }
            }
        }
    }
}

/// Scratch for one view. Offset pairs delimit slices in the same word buffer.
#[derive(Default)]
pub(super) struct LightLists {
    pub ranges: Vec<LightRange>,
    pub words: Vec<u32>,
}

impl LightLists {
    pub fn pack(&mut self, dims: [usize; 3]) {
        let n = 1 + dims.iter().product::<usize>();
        let words = &mut self.words;
        words.clear();
        words.resize(n + 1, 0);
        for light in &self.ranges {
            light.visit(dims, |cell| words[cell] += 1);
        }
        let mut end = n as u32 + 1;
        for count in &mut words[..n] {
            end += *count;
            *count = end;
        }
        words[n] = end;
        words.resize(end as usize, 0);
        // Fill backward from the exclusive ends. This preserves the input order and leaves
        // the start offsets in place, without a second per-cell cursor array.
        for light in self.ranges.iter().rev() {
            light.visit(dims, |cell| {
                words[cell] -= 1;
                let dst = words[cell] as usize;
                words[dst] = light.id;
            });
        }
    }
}

#[test]
fn packed_cells_keep_original_order_and_drop_stale_indices() {
    let mut grid = LightLists::default();
    for (id, x, global) in [(7, 0, true), (2, 1, false), (9, 0, false), (4, 0, true)] {
        grid.ranges.push(LightRange { id, lo: [x, 0, 0], hi: [1, 0, 0], global });
    }
    grid.pack([2, 1, 1]);
    assert_eq!(grid.words, [4, 6, 7, 9, 7, 4, 9, 2, 9]);
    let ptr = grid.words.as_ptr();
    grid.ranges.clear();
    grid.pack([1, 1, 1]);
    assert_eq!(grid.words.as_ptr(), ptr);
    assert_eq!(grid.words, [3, 3, 3]);
}
