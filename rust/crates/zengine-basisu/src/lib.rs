//! Basis Universal transcoder and BC block decoder for ZEngine: players transcode ETC1S and UASTC KTX2 files at load
//! to whatever the GPU samples ([`Ktx2::transcode`]), and unpack BC1/BC3/BC4/BC5/BC7 blocks on the CPU when needed
//! ([`decode_bc_block`], [`decode_bc_image`]). Encoding lives in `zengine-basisu-encode`.

#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used))]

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
        is_uastc: *mut u32,
    ) -> *mut c_void;
    fn zb_ktx2_close(t: *mut c_void);
    fn zb_ktx2_level_size(t: *mut c_void, level: u32, format: u32) -> u32;
    fn zb_ktx2_transcode(t: *mut c_void, level: u32, format: u32, out: *mut u8, out_size: u32) -> u32;
    fn zb_ktx2_transcode_levels(
        t: *mut c_void,
        level_count: u32,
        format: u32,
        outs: *const *mut u8,
        out_sizes: *const u32,
    ) -> u32;
    fn zb_unpack_bc_block(format: u32, block: *const u8, out_rgba: *mut u8) -> u32;
    fn zb_unpack_block(format: u32, block: *const u8, out_rgba: *mut u8) -> u32;
    fn zb_unpack_image(format: u32, blocks: *const u8, width: u32, height: u32, stride: u32, out_rgba: *mut u8) -> u32;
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
    /// Single-channel BC4 (R).
    Bc4 = 4,
    /// Two-channel BC5 (RG, from color R and alpha).
    Bc5 = 5,
    /// High-quality BC7 (RGB or RGBA).
    Bc7 = 6,
    Astc4x4 = 10,
    /// Uncompressed RGBA8, for devices without any of the compressed families.
    Rgba8 = 13,
    /// Single-channel ETC2 EAC R11 unsigned.
    EacR = 20,
    /// Two-channel ETC2 EAC RG11 unsigned (R from color R, G from alpha; tangent-space normal maps).
    EacRg = 21,
    /// Unsigned HDR BC6H.
    Bc6h = 22,
}

impl Target {
    /// Bytes per 4x4 block, or per pixel for [`Target::Rgba8`].
    pub fn block_bytes(self) -> usize {
        match self {
            Target::Etc1 | Target::Bc1 | Target::Bc4 | Target::EacR => 8,
            Target::Etc2Rgba
            | Target::Bc3
            | Target::Bc5
            | Target::Bc7
            | Target::Astc4x4
            | Target::EacRg
            | Target::Bc6h => 16,
            Target::Rgba8 => 4,
        }
    }
}

/// A desktop BC block format that [`decode_bc_block`] / [`decode_bc_image`] unpack on the CPU.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u32)]
pub enum BcFormat {
    Bc1 = 1,
    Bc3 = 3,
    Bc4 = 4,
    Bc5 = 5,
    Bc7 = 7,
}

impl BcFormat {
    /// Bytes per 4x4 block.
    pub fn block_bytes(self) -> usize {
        match self {
            BcFormat::Bc1 | BcFormat::Bc4 => 8,
            BcFormat::Bc3 | BcFormat::Bc5 | BcFormat::Bc7 => 16,
        }
    }
}

/// Unpacks one 4x4 block of `format` into 16 RGBA8 pixels (row-major, 64 bytes).
/// None when `block` is shorter than `format.block_bytes()` or the block is invalid.
pub fn decode_bc_block(format: BcFormat, block: &[u8]) -> Option<[u8; 64]> {
    if block.len() < format.block_bytes() {
        return None;
    }
    let mut out = [0u8; 64];
    // SAFETY: `block` has at least `format.block_bytes()` bytes; `out` holds 64 bytes.
    let ok = unsafe { zb_unpack_bc_block(format as u32, block.as_ptr(), out.as_mut_ptr()) };
    (ok != 0).then_some(out)
}

/// Unpacks a `width` x `height` image of `format` blocks into tightly packed RGBA8 pixels.
/// None when `blocks` is smaller than the block grid or a block fails to decode.
pub fn decode_bc_image(format: BcFormat, blocks: &[u8], width: usize, height: usize) -> Option<Vec<u8>> {
    if width == 0 || height == 0 {
        return None;
    }
    let (bx, by) = (width.div_ceil(4), height.div_ceil(4));
    let stride = format.block_bytes();
    if blocks.len() < bx.checked_mul(by)?.checked_mul(stride)? {
        return None;
    }
    let total = width.checked_mul(height)?.checked_mul(4)?;
    let (w, h) = (u32::try_from(width).ok()?, u32::try_from(height).ok()?);
    let mut rgba = Vec::with_capacity(total);
    // SAFETY: `zb_unpack_image` writes all `width * height * 4` RGBA8 bytes when it returns non-zero.
    let ok = unsafe { zb_unpack_image(format as u32, blocks.as_ptr(), w, h, stride as u32, rgba.as_mut_ptr()) };
    if ok == 0 {
        return None;
    }
    // SAFETY: every byte in `0..total` was initialized by `zb_unpack_image`.
    unsafe { rgba.set_len(total) };
    Some(rgba)
}

/// A 4x4 compressed GPU block format that [`decode_block`] / [`decode_image`] unpack on the CPU.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u32)]
pub enum BlockFormat {
    Bc1 = 1,
    Bc3 = 3,
    Bc4 = 4,
    Bc5 = 5,
    Bc7 = 7,
    Etc2Rgb = 10,
    Etc2Rgba = 11,
    Astc4x4 = 12,
}

impl BlockFormat {
    /// Bytes per 4x4 block.
    pub fn block_bytes(self) -> usize {
        match self {
            BlockFormat::Bc1 | BlockFormat::Bc4 | BlockFormat::Etc2Rgb => 8,
            BlockFormat::Bc3 | BlockFormat::Bc5 | BlockFormat::Bc7 | BlockFormat::Etc2Rgba | BlockFormat::Astc4x4 => 16,
        }
    }
}

/// Unpacks one 4x4 block of `format` into 16 RGBA8 pixels (row-major, 64 bytes).
pub fn decode_block(format: BlockFormat, block: &[u8]) -> Option<[u8; 64]> {
    if block.len() < format.block_bytes() {
        return None;
    }
    let mut out = [0u8; 64];
    // SAFETY: `block` has at least `format.block_bytes()` bytes; `out` holds 64 bytes.
    let ok = unsafe { zb_unpack_block(format as u32, block.as_ptr(), out.as_mut_ptr()) };
    (ok != 0).then_some(out)
}

/// Unpacks a `width` x `height` image of `format` blocks into tightly packed RGBA8 pixels.
pub fn decode_image(format: BlockFormat, blocks: &[u8], width: usize, height: usize) -> Option<Vec<u8>> {
    if width == 0 || height == 0 {
        return None;
    }
    let (bx, by) = (width.div_ceil(4), height.div_ceil(4));
    let stride = format.block_bytes();
    if blocks.len() < bx.checked_mul(by)?.checked_mul(stride)? {
        return None;
    }
    let total = width.checked_mul(height)?.checked_mul(4)?;
    let (w, h) = (u32::try_from(width).ok()?, u32::try_from(height).ok()?);
    let mut rgba = Vec::with_capacity(total);
    // SAFETY: `zb_unpack_image` writes all `width * height * 4` RGBA8 bytes when it returns non-zero.
    let ok = unsafe { zb_unpack_image(format as u32, blocks.as_ptr(), w, h, stride as u32, rgba.as_mut_ptr()) };
    if ok == 0 {
        return None;
    }
    // SAFETY: every byte in `0..total` was initialized by `zb_unpack_image`.
    unsafe { rgba.set_len(total) };
    Some(rgba)
}

/// An opened KTX2 file, borrowing its bytes.
pub struct Ktx2<'a> {
    handle: *mut c_void,
    pub width: u32,
    pub height: u32,
    pub levels: u32,
    /// Whether the file has an alpha slice.
    pub alpha: bool,
    /// True for UASTC LDR 4x4, false for ETC1S (or other formats).
    pub is_uastc: bool,
    _data: PhantomData<&'a [u8]>,
}

impl<'a> Ktx2<'a> {
    /// Opens `data` as a Basis KTX2 file; None when it is not one.
    pub fn open(data: &'a [u8]) -> Option<Self> {
        let len = u32::try_from(data.len()).ok()?;
        let (mut width, mut height, mut levels, mut alpha, mut is_uastc) = (0, 0, 0, 0, 0);
        // SAFETY: the shim only reads `len` bytes of `data`, which outlives the handle (`'a`).
        let handle = unsafe {
            zb_transcoder_init();
            zb_ktx2_open(data.as_ptr(), len, &mut width, &mut height, &mut levels, &mut alpha, &mut is_uastc)
        };
        (!handle.is_null()).then_some(Ktx2 {
            handle,
            width,
            height,
            levels,
            alpha: alpha != 0,
            is_uastc: is_uastc != 0,
            _data: PhantomData,
        })
    }

    /// Mip level `level` transcoded to `target`.
    pub fn transcode(&self, level: u32, target: Target) -> Option<Vec<u8>> {
        // SAFETY: the handle is open; the output buffer is the size the transcoder asks for.
        unsafe {
            let size = zb_ktx2_level_size(self.handle, level, target as u32);
            if size == 0 {
                return None;
            }
            let mut out = Vec::with_capacity(size as usize);
            if zb_ktx2_transcode(self.handle, level, target as u32, out.as_mut_ptr(), size) != 0 {
                out.set_len(size as usize);
                Some(out)
            } else {
                None
            }
        }
    }

    /// Transcodes mip levels `0..count` to `target`, parallelizing across mip levels on native targets (backlog I-1.2).
    pub fn transcode_levels(&self, count: u32, target: Target) -> Option<Vec<Vec<u8>>> {
        if count == 0 || count > self.levels {
            return None;
        }
        if count == 1 {
            return Some(vec![self.transcode(0, target)?]);
        }
        let n = count as usize;
        let mut sizes = Vec::with_capacity(n);
        let mut bufs: Vec<Vec<u8>> = Vec::with_capacity(n);
        let mut ptrs: Vec<*mut u8> = Vec::with_capacity(n);
        // SAFETY: the handle is open; each buffer is allocated to the exact byte size requested by basisu.
        unsafe {
            for level in 0..count {
                let size = zb_ktx2_level_size(self.handle, level, target as u32);
                if size == 0 {
                    return None;
                }
                let mut buf = Vec::with_capacity(size as usize);
                ptrs.push(buf.as_mut_ptr());
                sizes.push(size);
                bufs.push(buf);
            }
            if zb_ktx2_transcode_levels(self.handle, count, target as u32, ptrs.as_ptr(), sizes.as_ptr()) == 0 {
                return None;
            }
            for (buf, &size) in bufs.iter_mut().zip(&sizes) {
                buf.set_len(size as usize);
            }
        }
        Some(bufs)
    }
}

impl Drop for Ktx2<'_> {
    fn drop(&mut self) {
        // SAFETY: opened by zb_ktx2_open and closed once.
        unsafe { zb_ktx2_close(self.handle) }
    }
}
