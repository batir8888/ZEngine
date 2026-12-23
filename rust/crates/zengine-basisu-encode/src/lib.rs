//! Basis Universal encoders for ZEngine: ETC1S and UASTC LDR KTX2 for web builds, BC1/BC3/BC4/BC5 (SPMD) and
//! BC7 (`bc7e_scalar`) for desktop textures, and BC6H UF16 for desktop HDR lightmaps. Used by the editor and CLI;
//! players link only `zengine-basisu`'s transcoder.

use std::ffi::c_void;
use std::path::PathBuf;

use zengine_assets::import::{
    TextureJob, decode_texture_file, next_mip, next_mip_normal, settings_hash, source_stamp, texture_cache_bytes,
    texture_cache_format,
};
use zengine_assets::{TextureFormat, TextureImportSettings};

unsafe extern "C" {
    fn zb_encoder_init();
    fn zb_encode_etc1s(
        levels: *const *const u8,
        widths: *const u32,
        heights: *const u32,
        count: u32,
        srgb: u32,
        quality: i32,
        effort: i32,
        size: *mut usize,
    ) -> *mut c_void;
    fn zb_encode_uastc(
        levels: *const *const u8,
        widths: *const u32,
        heights: *const u32,
        count: u32,
        srgb: u32,
        pack_level: u32,
        rdo_quality: f32,
        size: *mut usize,
    ) -> *mut c_void;
    fn zb_encode_bc(
        format: u32,
        rgba: *const u8,
        width: u32,
        height: u32,
        srgb: u32,
        quality: u32,
        out_blocks: *mut u8,
    ) -> u32;
    fn zb_encode_bc6h(rgb_f32: *const f32, width: u32, height: u32, level: i32, out_blocks: *mut u8) -> u32;
    fn zb_free(p: *mut c_void);
}

/// Registers the desktop BC1/BC3/BC4/BC5 (SPMD) and BC7 (`bc7e_scalar`) encoders with `zengine-assets` so texture
/// imports use BC7/BC5/BC4 automatically. Safe to call multiple times.
pub fn register_encoders() {
    zengine_assets::import::set_block_encoder(encode_bc);
}

/// Encodes one RGBA8 image (`w` x `h`, edges clamped) to desktop GPU blocks (`Bc1`, `Bc3`, `Bc4`, `Bc5`, `Bc7`).
/// `high_quality` enables BC3/BC4/BC5 least-squares refit and uses BC7 `basic` mode instead of `fast`.
pub fn encode_bc(
    format: TextureFormat,
    rgba: &[u8],
    w: usize,
    h: usize,
    srgb: bool,
    high_quality: bool,
) -> Option<Vec<u8>> {
    if w == 0 || h == 0 || rgba.len() != w.checked_mul(h)?.checked_mul(4)? {
        return None;
    }
    let (code, block_bytes, quality) = match format {
        TextureFormat::Bc1 => (1u32, 8usize, 0u32),
        TextureFormat::Bc3 => (3, 16, u32::from(high_quality)),
        TextureFormat::Bc4 => (4, 8, u32::from(high_quality)),
        TextureFormat::Bc5 => (5, 16, u32::from(high_quality)),
        TextureFormat::Bc7 => (7, 16, if high_quality { 2 } else { 1 }),
        _ => return None,
    };
    let (bx, by) = (w.div_ceil(4), h.div_ceil(4));
    let total = bx.checked_mul(by)?.checked_mul(block_bytes)?;
    let mut out = Vec::with_capacity(total);
    // SAFETY: `rgba` holds `w * h * 4` bytes and `zb_encode_bc` writes all `total` bytes when returning non-zero.
    let ok = unsafe { zb_encode_bc(code, rgba.as_ptr(), w as u32, h as u32, srgb as u32, quality, out.as_mut_ptr()) };
    if ok == 0 {
        return None;
    }
    // SAFETY: every byte in `0..total` was initialized by `zb_encode_bc`.
    unsafe { out.set_len(total) };
    Some(out)
}

/// Encodes a `width` x `height` HDR RGB f32 image (`width * height` texels, non-negative) to BC6H UF16 blocks
/// (16 bytes per 4x4 block). `level` is basisu's HDR quality level (0..=4; 0 fastest, 1 default).
pub fn encode_bc6h(rgb_f32: &[[f32; 3]], width: u32, height: u32, level: i32) -> Option<Vec<u8>> {
    let (w, h) = (width as usize, height as usize);
    if w == 0 || h == 0 || rgb_f32.len() != w.checked_mul(h)? {
        return None;
    }
    let (bx, by) = (w.div_ceil(4), h.div_ceil(4));
    let total = bx.checked_mul(by)?.checked_mul(16)?;
    let mut out = Vec::with_capacity(total);
    // SAFETY: `rgb_f32` is tightly packed `w * h * 3` floats and `zb_encode_bc6h` writes all `total` bytes on success.
    let ok =
        unsafe { zb_encode_bc6h(rgb_f32.as_ptr().cast::<f32>(), width, height, level.clamp(0, 4), out.as_mut_ptr()) };
    if ok == 0 {
        return None;
    }
    // SAFETY: every byte in `0..total` was initialized by `zb_encode_bc6h`.
    unsafe { out.set_len(total) };
    Some(out)
}

/// Encodes a mip chain of RGBA8 levels (`(pixels, width, height)`, the largest first) to an ETC1S KTX2 file.
/// `quality` is basisu's unified quality (1-100), `effort` its effort (0-10).
pub fn encode_etc1s(levels: &[(&[u8], u32, u32)], srgb: bool, quality: i32, effort: i32) -> Option<Vec<u8>> {
    if levels.is_empty() || levels.iter().any(|&(px, w, h)| w == 0 || h == 0 || px.len() != w as usize * h as usize * 4)
    {
        return None;
    }
    let ptrs: Vec<*const u8> = levels.iter().map(|l| l.0.as_ptr()).collect();
    let widths: Vec<u32> = levels.iter().map(|l| l.1).collect();
    let heights: Vec<u32> = levels.iter().map(|l| l.2).collect();
    let mut size = 0usize;
    // SAFETY: every level holds width * height * 4 bytes (checked above); the result is copied and freed.
    unsafe {
        zb_encoder_init();
        let p = zb_encode_etc1s(
            ptrs.as_ptr(),
            widths.as_ptr(),
            heights.as_ptr(),
            levels.len() as u32,
            srgb as u32,
            quality,
            effort,
            &mut size,
        );
        if p.is_null() {
            return None;
        }
        let out = std::slice::from_raw_parts(p as *const u8, size).to_vec();
        zb_free(p);
        Some(out)
    }
}

/// Encodes a mip chain of RGBA8 levels (`(pixels, width, height)`, the largest first) to a UASTC LDR 4x4 KTX2 file.
/// `pack_level` is 0..=3 (0 fastest, 1 faster, 2 default, 3 slower); `rdo_quality > 0.0` enables RDO post-processing
/// so deflate/zstd compresses the resulting KTX2 significantly smaller (typical default `1.0`).
pub fn encode_uastc(levels: &[(&[u8], u32, u32)], srgb: bool, pack_level: u32, rdo_quality: f32) -> Option<Vec<u8>> {
    if levels.is_empty() || levels.iter().any(|&(px, w, h)| w == 0 || h == 0 || px.len() != w as usize * h as usize * 4)
    {
        return None;
    }
    let ptrs: Vec<*const u8> = levels.iter().map(|l| l.0.as_ptr()).collect();
    let widths: Vec<u32> = levels.iter().map(|l| l.1).collect();
    let heights: Vec<u32> = levels.iter().map(|l| l.2).collect();
    let mut size = 0usize;
    // SAFETY: every level holds width * height * 4 bytes (checked above); the result is copied and freed.
    unsafe {
        zb_encoder_init();
        let p = zb_encode_uastc(
            ptrs.as_ptr(),
            widths.as_ptr(),
            heights.as_ptr(),
            levels.len() as u32,
            srgb as u32,
            pack_level.min(3),
            rdo_quality.max(0.0),
            &mut size,
        );
        if p.is_null() {
            return None;
        }
        let out = std::slice::from_raw_parts(p as *const u8, size).to_vec();
        zb_free(p);
        Some(out)
    }
}

/// basisu's quality and effort for web builds' ETC1S textures (quality barely changes the size or the look of
/// ETC1S; effort 2 takes a second or a few per texture). [`BASIS_PARAMS`] names them.
const BASIS_QUALITY: i32 = 75;
const BASIS_EFFORT: i32 = 2;
/// UASTC pack level (1 = faster: great quality/speed tradeoff) and RDO quality scalar (1.0 = default RDO).
const UASTC_LEVEL: u32 = 1;
const UASTC_RDO: f32 = 1.0;

/// The encoder settings a Basis texture cache was made with (web builds keep their caches in a folder of this
/// name: other settings make other files).
pub const BASIS_PARAMS: &str = "basis-v2-e2-u1-rdo1";

/// Swizzles an RGBA8 normal map to RRRG (X in R/G/B, Y in Alpha), which is the layout Basis Universal expects when
/// transcoding to BC5 or ETC2 EAC RG11 (keeps X and Y in separate slices with no cross-channel bleed).
fn swizzle_normal_rrrg(rgba: &mut [u8]) {
    for px in rgba.as_chunks_mut::<4>().0 {
        let (x, y) = (px[0], px[1]);
        px[0] = x;
        px[1] = x;
        px[2] = x;
        px[3] = y;
    }
}

/// The texture cache of `job` as web builds ship it: its mip chain in an ETC1S or UASTC KTX2 file
/// ([`TextureFormat::Basis`], [`TextureFormat::BasisNormal`] or [`TextureFormat::BasisSingle`], one level), with
/// the stamp and settings of the source, so that the player takes it as it takes the BC cache.
/// - `High` compression or `NormalMap` (with `Normal`/`High`): UASTC LDR 4x4 + RDO (transcodes to BC7 / BC5 / ASTC 4x4).
/// - `Normal` / `Low` color & masks: ETC1S (smallest web download).
///
/// Requires an existing BC desktop import cache on disk (`job.cache`); returns `None` if `job.cache` is absent or
/// non-BC. Use [`basis_texture_cache_from_source`] to encode directly from the source image without a BC cache.
pub fn basis_texture_cache(job: &TextureJob) -> Option<Vec<u8>> {
    if !texture_cache_format(&job.cache).is_some_and(TextureFormat::is_bc) {
        return None;
    }
    basis_texture_cache_from_source(job)
}

/// Encodes `job`'s source image directly into a Basis Universal web cache (`ETC1S` or `UASTC` KTX2), without
/// requiring a pre-built desktop BC import cache on disk (so web builds can skip unused desktop BC compression).
/// Returns `None` when compression is disabled, when an existing cache is non-BC (e.g. non-4x4 fallback), or when
/// the source fails to decode / is not a multiple of 4 in size.
pub fn basis_texture_cache_from_source(job: &TextureJob) -> Option<Vec<u8>> {
    if job.settings.compression == TextureImportSettings::COMPRESSION_NONE {
        return None;
    }
    if let Some(fmt) = texture_cache_format(&job.cache)
        && !fmt.is_bc()
    {
        return None;
    }
    let (stamp, settings) = (source_stamp(&job.file), settings_hash(&job.settings));
    let mut plain = TextureJob { cache: PathBuf::new(), tex: None, ..job.clone() };
    plain.settings.max_size = job.settings.effective_web_max_size();
    plain.settings.compression = TextureImportSettings::COMPRESSION_NONE;
    if stamp == 0 || !decode_texture_file(&mut plain) {
        return None;
    }
    let mut t = plain.tex?;
    let (w, h) = (t.width as usize, t.height as usize);
    if w % 4 != 0 || h % 4 != 0 {
        return None;
    }
    let normal_map = job.settings.texture_type == TextureImportSettings::NORMAL_MAP;
    let single_channel = job.settings.texture_type == TextureImportSettings::SINGLE_CHANNEL;
    let use_uastc = job.settings.compression == TextureImportSettings::COMPRESSION_HIGH
        || (normal_map && job.settings.compression != TextureImportSettings::COMPRESSION_LOW);

    let mut levels = vec![(std::mem::take(&mut t.rgba), w, h)];
    while t.mipmaps && levels.last().is_some_and(|l| l.1 > 1 || l.2 > 1) {
        let (px, w, h) = levels.last()?;
        levels.push(if normal_map { next_mip_normal(px, *w, *h) } else { next_mip(px, *w, *h, t.srgb) });
    }
    if normal_map {
        for (px, _, _) in &mut levels {
            swizzle_normal_rrrg(px);
        }
    }
    let refs: Vec<(&[u8], u32, u32)> = levels.iter().map(|(px, w, h)| (px.as_slice(), *w as u32, *h as u32)).collect();
    let file = if use_uastc {
        encode_uastc(&refs, t.srgb, UASTC_LEVEL, UASTC_RDO)?
    } else {
        encode_etc1s(&refs, t.srgb, BASIS_QUALITY, BASIS_EFFORT)?
    };
    t.format = if normal_map {
        TextureFormat::BasisNormal
    } else if single_channel {
        TextureFormat::BasisSingle
    } else {
        TextureFormat::Basis
    };
    t.mips = vec![file];
    Some(texture_cache_bytes(&t, stamp, settings))
}
