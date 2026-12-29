use std::arch::x86_64::*;

pub(crate) type Four = [__m256; 4];

/// Two parallel 4x4 transposes. The low halves hold items 0..4 and the high halves items 4..8.
#[inline]
#[target_feature(enable = "avx2")]
pub(crate) fn transpose([a, b, c, d]: Four) -> Four {
    let (ab, cd) = (_mm256_unpacklo_ps(a, b), _mm256_unpacklo_ps(c, d));
    let (ef, gh) = (_mm256_unpackhi_ps(a, b), _mm256_unpackhi_ps(c, d));
    [
        _mm256_shuffle_ps::<0x44>(ab, cd),
        _mm256_shuffle_ps::<0xee>(ab, cd),
        _mm256_shuffle_ps::<0x44>(ef, gh),
        _mm256_shuffle_ps::<0xee>(ef, gh),
    ]
}
