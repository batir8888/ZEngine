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

/// Offset pairs delimit slices in the same word buffer. No per-cell allocation or truncation.
pub(super) fn pack(dims: [usize; 3], lights: &[LightRange]) -> Vec<u32> {
    let n = 1 + dims.iter().product::<usize>();
    let mut at = vec![0u32; n];
    for light in lights {
        light.visit(dims, |cell| at[cell] += 1);
    }
    let mut end = n as u32 + 1;
    for count in &mut at {
        let start = end;
        end += *count;
        *count = start;
    }
    let mut words = vec![0; end as usize];
    words[..n].copy_from_slice(&at);
    words[n] = end;
    for light in lights {
        light.visit(dims, |cell| {
            words[at[cell] as usize] = light.id;
            at[cell] += 1;
        });
    }
    words
}
