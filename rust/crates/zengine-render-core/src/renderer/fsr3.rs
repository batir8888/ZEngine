//! The FSR 3.1.6 shader sources shared by the renderer and the game build.
#[cfg(not(target_os = "emscripten"))]
pub(super) const KERNELS: [&str; 11] = crate::builtin_hlsl::FSR3_KERNELS;

pub(super) fn phases(width: u32, display: u32) -> u32 {
    ((8.0 * (display as f32 / width as f32).powi(2)) as u32).max(1)
}

pub(super) fn jitter(frame: u32, phases: u32) -> [f32; 2] {
    fn halton(mut i: u32, base: u32) -> f32 {
        let mut weight = 1.0;
        let mut sum = 0.0;
        while i > 0 {
            weight /= base as f32;
            sum += (i % base) as f32 * weight;
            i /= base;
        }
        sum - 0.5
    }
    let i = frame % phases + 1;
    [halton(i, 2), halton(i, 3)]
}
