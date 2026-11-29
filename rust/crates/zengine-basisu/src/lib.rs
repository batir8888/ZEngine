//! Basis Universal for ZEngine: web builds store compressed textures as ETC1S KTX2 files ([`encode_etc1s`], the
//! `encoder` feature, used by the editor), and the player transcodes them at load to whatever the GPU samples
//! ([`Ktx2::transcode`]).

use std::ffi::c_void;
use std::marker::PhantomData;

unsafe extern "C" {
    fn zb_transcoder_init();
    fn zb_ktx2_open(
        data: *const u8,
        len: u32,
        width: *mut u32,
        height: *mut u32,
        levels: *mut u32,
        alpha: *mut u32,
    ) -> *mut c_void;
    fn zb_ktx2_close(t: *mut c_void);
    fn zb_ktx2_level_size(t: *mut c_void, level: u32, format: u32) -> u32;
    fn zb_ktx2_transcode(t: *mut c_void, level: u32, format: u32, out: *mut u8, out_size: u32) -> u32;
}

#[cfg(feature = "encoder")]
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

/// What a Basis texture is transcoded to (basisu's `transcoder_texture_format` values).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u32)]
pub enum Target {
    /// ETC1 blocks, which every ETC2 sampler reads as ETC2 RGB8 (opaque textures; ETC1S → ETC1 is lossless).
    Etc1 = 0,
    /// ETC2 RGBA8 (EAC alpha).
    Etc2Rgba = 1,
    Bc1 = 2,
    Bc3 = 3,
    Astc4x4 = 10,
    /// Uncompressed RGBA8, for devices without any of the compressed families.
    Rgba8 = 13,
}

impl Target {
    /// Bytes per 4x4 block, or per pixel for [`Target::Rgba8`].
    pub fn block_bytes(self) -> usize {
        match self {
            Target::Etc1 | Target::Bc1 => 8,
            Target::Etc2Rgba | Target::Bc3 | Target::Astc4x4 => 16,
            Target::Rgba8 => 4,
        }
    }
}

/// An opened KTX2 file, borrowing its bytes.
pub struct Ktx2<'a> {
    handle: *mut c_void,
    pub width: u32,
    pub height: u32,
    pub levels: u32,
    /// Whether the file has an alpha slice.
    pub alpha: bool,
    _data: PhantomData<&'a [u8]>,
}

impl<'a> Ktx2<'a> {
    /// Opens `data` as a Basis KTX2 file; None when it is not one.
    pub fn open(data: &'a [u8]) -> Option<Self> {
        let len = u32::try_from(data.len()).ok()?;
        let (mut width, mut height, mut levels, mut alpha) = (0, 0, 0, 0);
        // SAFETY: the shim only reads `len` bytes of `data`, which outlives the handle (`'a`).
        let handle = unsafe {
            zb_transcoder_init();
            zb_ktx2_open(data.as_ptr(), len, &mut width, &mut height, &mut levels, &mut alpha)
        };
        (!handle.is_null()).then_some(Ktx2 { handle, width, height, levels, alpha: alpha != 0, _data: PhantomData })
    }

    /// Mip level `level` transcoded to `target`.
    pub fn transcode(&self, level: u32, target: Target) -> Option<Vec<u8>> {
        // SAFETY: the handle is open; the output buffer is the size the transcoder asks for.
        unsafe {
            let size = zb_ktx2_level_size(self.handle, level, target as u32);
            if size == 0 {
                return None;
            }
            let mut out = vec![0u8; size as usize];
            (zb_ktx2_transcode(self.handle, level, target as u32, out.as_mut_ptr(), size) != 0).then_some(out)
        }
    }
}

impl Drop for Ktx2<'_> {
    fn drop(&mut self) {
        // SAFETY: opened by zb_ktx2_open and closed once.
        unsafe { zb_ktx2_close(self.handle) }
    }
}

/// Encodes a mip chain of RGBA8 levels (`(pixels, width, height)`, the largest first) to an ETC1S KTX2 file.
/// `quality` is basisu's unified quality (1-100), `effort` its effort (0-10).
#[cfg(feature = "encoder")]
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
