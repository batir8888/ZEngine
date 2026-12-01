//! Basis Universal ETC1S KTX2 encoder for web builds (used by the editor; players link only `zengine-basisu`'s
//! transcoder).

use std::ffi::c_void;
use std::path::PathBuf;

use zengine_assets::TextureFormat;
use zengine_assets::import::{
    TextureJob, decode_texture_file, next_mip, settings_hash, source_stamp, texture_cache_bytes, texture_cache_format,
};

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
    fn zb_free(p: *mut c_void);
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

/// basisu's quality and effort for web builds' ETC1S textures (quality barely changes the size or the look of
/// ETC1S; effort 2 takes a second or a few per texture). [`BASIS_PARAMS`] names them.
const BASIS_QUALITY: i32 = 75;
const BASIS_EFFORT: i32 = 2;

/// The encoder settings a Basis texture cache was made with (web builds keep their caches in a folder of this
/// name: other settings make other files).
pub const BASIS_PARAMS: &str = "etc1s-q75-e2";

/// The texture cache of `job` as web builds ship it: its mip chain in an ETC1S KTX2 file ([`TextureFormat::Basis`],
/// one level), with the stamp and settings of the source, so that the player takes it as it takes the BC cache.
/// Only for the textures whose import cache is BC (compressed textures of sizes that are multiples of 4); None for
/// the others and when the source does not decode.
pub fn basis_texture_cache(job: &TextureJob) -> Option<Vec<u8>> {
    if !matches!(texture_cache_format(&job.cache), Some(TextureFormat::Bc1 | TextureFormat::Bc3)) {
        return None;
    }
    let (stamp, settings) = (source_stamp(&job.file), settings_hash(&job.settings));
    let mut plain = TextureJob { cache: PathBuf::new(), tex: None, ..job.clone() };
    plain.settings.compression = 0;
    if stamp == 0 || !decode_texture_file(&mut plain) {
        return None;
    }
    let mut t = plain.tex?;
    let (w, h) = (t.width as usize, t.height as usize);
    if w % 4 != 0 || h % 4 != 0 {
        return None;
    }
    let mut levels = vec![(std::mem::take(&mut t.rgba), w, h)];
    while t.mipmaps && levels.last().is_some_and(|l| l.1 > 1 || l.2 > 1) {
        let (px, w, h) = levels.last()?;
        levels.push(next_mip(px, *w, *h, t.srgb));
    }
    let refs: Vec<(&[u8], u32, u32)> = levels.iter().map(|(px, w, h)| (px.as_slice(), *w as u32, *h as u32)).collect();
    let file = encode_etc1s(&refs, t.srgb, BASIS_QUALITY, BASIS_EFFORT)?;
    t.format = TextureFormat::Basis;
    t.mips = vec![file];
    Some(texture_cache_bytes(&t, stamp, settings))
}
