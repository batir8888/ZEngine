//! Direct OpenGL ES 3.0 / WebGL 2 bindings over Emscripten's `-lGL` C symbols (replaces `glow`, avoiding
//! `wasm-bindgen` imports and undefined-symbol link flags on `wasm32-unknown-emscripten`).

use std::ffi::{CString, c_char, c_int, c_void};
use std::num::NonZeroU32;

// ------------------------------------------------------------------ GLES 3.0 constants

pub const NO_ERROR: u32 = 0x0000;
pub const ZERO: u32 = 0;
pub const ONE: u32 = 1;
pub const NONE: u32 = 0;

pub const POINTS: u32 = 0x0000;
pub const LINES: u32 = 0x0001;
pub const LINE_STRIP: u32 = 0x0003;
pub const TRIANGLES: u32 = 0x0004;
pub const TRIANGLE_STRIP: u32 = 0x0005;

pub const NEVER: u32 = 0x0200;
pub const LESS: u32 = 0x0201;
pub const EQUAL: u32 = 0x0202;
pub const LEQUAL: u32 = 0x0203;
pub const GREATER: u32 = 0x0204;
pub const NOTEQUAL: u32 = 0x0205;
pub const GEQUAL: u32 = 0x0206;
pub const ALWAYS: u32 = 0x0207;

pub const SRC_COLOR: u32 = 0x0300;
pub const ONE_MINUS_SRC_COLOR: u32 = 0x0301;
pub const SRC_ALPHA: u32 = 0x0302;
pub const ONE_MINUS_SRC_ALPHA: u32 = 0x0303;
pub const DST_ALPHA: u32 = 0x0304;
pub const ONE_MINUS_DST_ALPHA: u32 = 0x0305;
pub const DST_COLOR: u32 = 0x0306;
pub const ONE_MINUS_DST_COLOR: u32 = 0x0307;

pub const FRONT: u32 = 0x0404;
pub const BACK: u32 = 0x0405;
pub const CCW: u32 = 0x0901;

pub const CULL_FACE: u32 = 0x0B44;
pub const DEPTH_TEST: u32 = 0x0B71;
pub const STENCIL_TEST: u32 = 0x0B90;
pub const BLEND: u32 = 0x0BE2;
pub const SCISSOR_TEST: u32 = 0x0C11;
pub const POLYGON_OFFSET_FILL: u32 = 0x8037;

pub const DEPTH_BUFFER_BIT: u32 = 0x0000_0100;
pub const STENCIL_BUFFER_BIT: u32 = 0x0000_0400;
pub const COLOR_BUFFER_BIT: u32 = 0x0000_4000;

pub const UNPACK_ALIGNMENT: u32 = 0x0CF5;
pub const PACK_ALIGNMENT: u32 = 0x0D05;

pub const UNSIGNED_BYTE: u32 = 0x1401;
pub const UNSIGNED_SHORT: u32 = 0x1403;
pub const INT: u32 = 0x1404;
pub const UNSIGNED_INT: u32 = 0x1405;
pub const FLOAT: u32 = 0x1406;
pub const HALF_FLOAT: u32 = 0x140B;

pub const INVERT: u32 = 0x150A;
pub const COLOR: u32 = 0x1800;
pub const DEPTH: u32 = 0x1801;
pub const DEPTH_COMPONENT: u32 = 0x1902;
pub const RED: u32 = 0x1903;
pub const RGB: u32 = 0x1907;
pub const RGBA: u32 = 0x1908;

pub const KEEP: u32 = 0x1E00;
pub const REPLACE: u32 = 0x1E01;
pub const INCR: u32 = 0x1E02;
pub const DECR: u32 = 0x1E03;
pub const INCR_WRAP: u32 = 0x8507;
pub const DECR_WRAP: u32 = 0x8508;

pub const NEAREST: u32 = 0x2600;
pub const LINEAR: u32 = 0x2601;
pub const NEAREST_MIPMAP_NEAREST: u32 = 0x2700;
pub const LINEAR_MIPMAP_NEAREST: u32 = 0x2701;
pub const NEAREST_MIPMAP_LINEAR: u32 = 0x2702;
pub const LINEAR_MIPMAP_LINEAR: u32 = 0x2703;

pub const TEXTURE_MAG_FILTER: u32 = 0x2800;
pub const TEXTURE_MIN_FILTER: u32 = 0x2801;
pub const TEXTURE_WRAP_S: u32 = 0x2802;
pub const TEXTURE_WRAP_T: u32 = 0x2803;
pub const REPEAT: u32 = 0x2901;

pub const FUNC_ADD: u32 = 0x8006;
pub const MIN: u32 = 0x8007;
pub const MAX: u32 = 0x8008;
pub const FUNC_SUBTRACT: u32 = 0x800A;
pub const FUNC_REVERSE_SUBTRACT: u32 = 0x800B;

pub const TEXTURE_2D: u32 = 0x0DE1;
pub const TEXTURE_3D: u32 = 0x806F;
pub const TEXTURE_WRAP_R: u32 = 0x8072;
pub const RGBA8: u32 = 0x8058;
pub const CLAMP_TO_EDGE: u32 = 0x812F;
pub const TEXTURE_BASE_LEVEL: u32 = 0x813C;
pub const TEXTURE_MAX_LEVEL: u32 = 0x813D;
pub const DEPTH_STENCIL_ATTACHMENT: u32 = 0x821A;
pub const RG: u32 = 0x8227;
pub const R8: u32 = 0x8229;
pub const RG8: u32 = 0x822B;
pub const R16F: u32 = 0x822D;
pub const R32F: u32 = 0x822E;
pub const RG16F: u32 = 0x822F;
pub const RG32F: u32 = 0x8230;
pub const R32I: u32 = 0x8235;
pub const R32UI: u32 = 0x8236;
pub const MIRRORED_REPEAT: u32 = 0x8370;
pub const TEXTURE0: u32 = 0x84C0;
pub const DEPTH_STENCIL: u32 = 0x84F9;
pub const UNSIGNED_INT_24_8: u32 = 0x84FA;
pub const TEXTURE_CUBE_MAP: u32 = 0x8513;
pub const TEXTURE_CUBE_MAP_POSITIVE_X: u32 = 0x8515;
pub const RGBA32F: u32 = 0x8814;
pub const RGBA16F: u32 = 0x881A;
pub const TEXTURE_COMPARE_MODE: u32 = 0x884C;
pub const TEXTURE_COMPARE_FUNC: u32 = 0x884D;
pub const COMPARE_REF_TO_TEXTURE: u32 = 0x884E;
pub const ARRAY_BUFFER: u32 = 0x8892;
pub const ELEMENT_ARRAY_BUFFER: u32 = 0x8893;
pub const STREAM_DRAW: u32 = 0x88E0;
pub const STREAM_READ: u32 = 0x88E1;
pub const STATIC_DRAW: u32 = 0x88E4;
pub const DYNAMIC_DRAW: u32 = 0x88E8;
pub const PIXEL_PACK_BUFFER: u32 = 0x88EB;
pub const DEPTH24_STENCIL8: u32 = 0x88F0;
pub const UNIFORM_BUFFER: u32 = 0x8A11;
pub const UNIFORM_BUFFER_OFFSET_ALIGNMENT: u32 = 0x8A34;
pub const UNIFORM_BLOCK_DATA_SIZE: u32 = 0x8A40;
pub const FRAGMENT_SHADER: u32 = 0x8B30;
pub const VERTEX_SHADER: u32 = 0x8B31;
pub const COMPILE_STATUS: u32 = 0x8B81;
pub const LINK_STATUS: u32 = 0x8B82;
pub const INFO_LOG_LENGTH: u32 = 0x8B84;
pub const TEXTURE_2D_ARRAY: u32 = 0x8C1A;
pub const R11F_G11F_B10F: u32 = 0x8C3A;
pub const UNSIGNED_INT_10F_11F_11F_REV: u32 = 0x8C3B;
pub const RGB9_E5: u32 = 0x8C3D;
pub const UNSIGNED_INT_5_9_9_9_REV: u32 = 0x8C3E;
pub const SRGB8_ALPHA8: u32 = 0x8C43;
pub const READ_FRAMEBUFFER: u32 = 0x8CA8;
pub const DRAW_FRAMEBUFFER: u32 = 0x8CA9;
pub const DEPTH_COMPONENT32F: u32 = 0x8CAC;
pub const DEPTH32F_STENCIL8: u32 = 0x8CAD;
pub const FRAMEBUFFER_COMPLETE: u32 = 0x8CD5;
pub const COLOR_ATTACHMENT0: u32 = 0x8CE0;
pub const DEPTH_ATTACHMENT: u32 = 0x8D00;
pub const FRAMEBUFFER: u32 = 0x8D40;
pub const RED_INTEGER: u32 = 0x8D94;
pub const FLOAT_32_UNSIGNED_INT_24_8_REV: u32 = 0x8DAD;
pub const COPY_READ_BUFFER: u32 = 0x8F36;
pub const COPY_WRITE_BUFFER: u32 = 0x8F37;
pub const SYNC_STATUS: u32 = 0x9114;
pub const SYNC_GPU_COMMANDS_COMPLETE: u32 = 0x9117;
pub const SIGNALED: u32 = 0x9119;
/// `KHR_parallel_shader_compile` non-blocking completion query for shaders and programs.
pub const COMPLETION_STATUS_KHR: u32 = 0x91B1;
const INVALID_INDEX: u32 = 0xFFFF_FFFF;

// ------------------------------------------------------------------ strongly typed GL handles

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Buffer(pub NonZeroU32);
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Texture(pub NonZeroU32);
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Sampler(pub NonZeroU32);
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Framebuffer(pub NonZeroU32);
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct VertexArray(pub NonZeroU32);
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Program(pub NonZeroU32);
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Shader(pub NonZeroU32);
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct UniformLocation(pub i32);
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Fence(pub *mut c_void);

// SAFETY: WebGL 2 runs on the owning browser thread; the handle is only touched while holding the context lock.
unsafe impl Send for Fence {}
unsafe impl Sync for Fence {}

pub enum PixelUnpackData<'a> {
    Slice(Option<&'a [u8]>),
}

pub enum CompressedPixelUnpackData<'a> {
    Slice(&'a [u8]),
}

pub enum PixelPackData {
    BufferOffset(u32),
}

// ------------------------------------------------------------------ raw Emscripten GLES 3.0 FFI

unsafe extern "C" {
    fn glActiveTexture(texture: u32);
    fn glAttachShader(program: u32, shader: u32);
    fn glBindBuffer(target: u32, buffer: u32);
    fn glBindBufferRange(target: u32, index: u32, buffer: u32, offset: isize, size: isize);
    fn glBindFramebuffer(target: u32, framebuffer: u32);
    fn glBindSampler(unit: u32, sampler: u32);
    fn glBindTexture(target: u32, texture: u32);
    fn glBindVertexArray(array: u32);
    fn glBlendEquationSeparate(mode_rgb: u32, mode_alpha: u32);
    fn glBlendFuncSeparate(src_rgb: u32, dst_rgb: u32, src_alpha: u32, dst_alpha: u32);
    fn glBlitFramebuffer(
        src_x0: i32,
        src_y0: i32,
        src_x1: i32,
        src_y1: i32,
        dst_x0: i32,
        dst_y0: i32,
        dst_x1: i32,
        dst_y1: i32,
        mask: u32,
        filter: u32,
    );
    fn glBufferData(target: u32, size: isize, data: *const c_void, usage: u32);
    fn glBufferSubData(target: u32, offset: isize, size: isize, data: *const c_void);
    fn glCheckFramebufferStatus(target: u32) -> u32;
    fn glClearBufferfi(buffer: u32, drawbuffer: i32, depth: f32, stencil: i32);
    fn glClearBufferfv(buffer: u32, drawbuffer: i32, value: *const f32);
    fn glClearBufferuiv(buffer: u32, drawbuffer: i32, value: *const u32);
    fn glColorMask(red: u8, green: u8, blue: u8, alpha: u8);
    fn glCompileShader(shader: u32);
    fn glCompressedTexSubImage2D(
        target: u32,
        level: i32,
        xoffset: i32,
        yoffset: i32,
        width: i32,
        height: i32,
        format: u32,
        image_size: i32,
        data: *const c_void,
    );
    fn glCompressedTexSubImage3D(
        target: u32,
        level: i32,
        xoffset: i32,
        yoffset: i32,
        zoffset: i32,
        width: i32,
        height: i32,
        depth: i32,
        format: u32,
        image_size: i32,
        data: *const c_void,
    );
    fn glCopyBufferSubData(read_target: u32, write_target: u32, read_offset: isize, write_offset: isize, size: isize);
    fn glCreateProgram() -> u32;
    fn glCreateShader(kind: u32) -> u32;
    fn glCullFace(mode: u32);
    fn glDeleteBuffers(n: i32, buffers: *const u32);
    fn glDeleteFramebuffers(n: i32, framebuffers: *const u32);
    fn glDeleteProgram(program: u32);
    fn glDeleteSamplers(count: i32, samplers: *const u32);
    fn glDeleteShader(shader: u32);
    fn glDeleteSync(sync: *mut c_void);
    fn glDeleteTextures(n: i32, textures: *const u32);
    fn glDeleteVertexArrays(n: i32, arrays: *const u32);
    fn glDepthFunc(func: u32);
    fn glDepthMask(flag: u8);
    fn glDepthRangef(n: f32, f: f32);
    fn glDetachShader(program: u32, shader: u32);
    fn glDisable(cap: u32);
    fn glDisableVertexAttribArray(index: u32);
    fn glDrawArraysInstanced(mode: u32, first: i32, count: i32, instancecount: i32);
    fn glDrawBuffers(n: i32, bufs: *const u32);
    fn glDrawElementsInstanced(mode: u32, count: i32, ty: u32, indices: *const c_void, instancecount: i32);
    fn glEnable(cap: u32);
    fn glEnableVertexAttribArray(index: u32);
    fn glFenceSync(condition: u32, flags: u32) -> *mut c_void;
    fn glFramebufferTexture2D(target: u32, attachment: u32, textarget: u32, texture: u32, level: i32);
    fn glFramebufferTextureLayer(target: u32, attachment: u32, texture: u32, level: i32, layer: i32);
    fn glFrontFace(mode: u32);
    fn glGenBuffers(n: i32, buffers: *mut u32);
    fn glGenFramebuffers(n: i32, framebuffers: *mut u32);
    fn glGenSamplers(count: i32, samplers: *mut u32);
    fn glGenTextures(n: i32, textures: *mut u32);
    fn glGenVertexArrays(n: i32, arrays: *mut u32);
    fn glGetActiveUniformBlockiv(program: u32, uniform_block_index: u32, pname: u32, params: *mut i32);
    fn glGetBufferSubData(target: u32, offset: isize, size: isize, data: *mut c_void);
    fn glGetError() -> u32;
    fn glGetIntegerv(pname: u32, data: *mut i32);
    fn glGetProgramInfoLog(program: u32, buf_size: i32, length: *mut i32, info_log: *mut c_char);
    fn glGetProgramiv(program: u32, pname: u32, params: *mut i32);
    fn glGetShaderInfoLog(shader: u32, buf_size: i32, length: *mut i32, info_log: *mut c_char);
    fn glGetShaderiv(shader: u32, pname: u32, params: *mut i32);
    fn glGetSynciv(sync: *mut c_void, pname: u32, count: i32, length: *mut i32, values: *mut i32);
    fn glGetUniformBlockIndex(program: u32, uniform_block_name: *const c_char) -> u32;
    fn glGetUniformLocation(program: u32, name: *const c_char) -> i32;
    fn glLinkProgram(program: u32);
    fn glPixelStorei(pname: u32, param: i32);
    fn glPolygonOffset(factor: f32, units: f32);
    fn glReadBuffer(src: u32);
    fn glReadPixels(x: i32, y: i32, width: i32, height: i32, format: u32, ty: u32, pixels: *mut c_void);
    fn glSamplerParameterf(sampler: u32, pname: u32, param: f32);
    fn glSamplerParameteri(sampler: u32, pname: u32, param: i32);
    fn glScissor(x: i32, y: i32, width: i32, height: i32);
    fn glShaderSource(shader: u32, count: i32, string: *const *const c_char, length: *const i32);
    fn glStencilFunc(func: u32, ref_: i32, mask: u32);
    fn glStencilMask(mask: u32);
    fn glStencilOp(fail: u32, zfail: u32, zpass: u32);
    fn glTexParameteri(target: u32, pname: u32, param: i32);
    fn glTexStorage2D(target: u32, levels: i32, internalformat: u32, width: i32, height: i32);
    fn glTexStorage3D(target: u32, levels: i32, internalformat: u32, width: i32, height: i32, depth: i32);
    fn glTexSubImage2D(
        target: u32,
        level: i32,
        xoffset: i32,
        yoffset: i32,
        width: i32,
        height: i32,
        format: u32,
        ty: u32,
        pixels: *const c_void,
    );
    fn glTexSubImage3D(
        target: u32,
        level: i32,
        xoffset: i32,
        yoffset: i32,
        zoffset: i32,
        width: i32,
        height: i32,
        depth: i32,
        format: u32,
        ty: u32,
        pixels: *const c_void,
    );
    fn glUniform1i(location: i32, v0: i32);
    fn glUniform1ui(location: i32, v0: u32);
    fn glUniformBlockBinding(program: u32, uniform_block_index: u32, uniform_block_binding: u32);
    fn glUseProgram(program: u32);
    fn glVertexAttribDivisor(index: u32, divisor: u32);
    fn glVertexAttribIPointer(index: u32, size: i32, ty: u32, stride: i32, pointer: *const c_void);
    fn glVertexAttribPointer(index: u32, size: i32, ty: u32, normalized: u8, stride: i32, pointer: *const c_void);
    fn glViewport(x: i32, y: i32, width: i32, height: i32);
}

// ------------------------------------------------------------------ thin zero-sized context wrapper

pub struct Context;

impl Context {
    pub fn new() -> Self {
        Self
    }

    pub unsafe fn active_texture(&self, unit: u32) {
        unsafe { glActiveTexture(unit) };
    }
    pub unsafe fn attach_shader(&self, program: Program, shader: Shader) {
        unsafe { glAttachShader(program.0.get(), shader.0.get()) };
    }
    pub unsafe fn bind_buffer(&self, target: u32, buffer: Option<Buffer>) {
        unsafe { glBindBuffer(target, buffer.map_or(0, |b| b.0.get())) };
    }
    pub unsafe fn bind_buffer_range(&self, target: u32, index: u32, buffer: Option<Buffer>, offset: i32, size: i32) {
        unsafe { glBindBufferRange(target, index, buffer.map_or(0, |b| b.0.get()), offset as isize, size as isize) };
    }
    pub unsafe fn bind_framebuffer(&self, target: u32, fb: Option<Framebuffer>) {
        unsafe { glBindFramebuffer(target, fb.map_or(0, |f| f.0.get())) };
    }
    pub unsafe fn bind_sampler(&self, unit: u32, sampler: Option<Sampler>) {
        unsafe { glBindSampler(unit, sampler.map_or(0, |s| s.0.get())) };
    }
    pub unsafe fn bind_texture(&self, target: u32, texture: Option<Texture>) {
        unsafe { glBindTexture(target, texture.map_or(0, |t| t.0.get())) };
    }
    pub unsafe fn bind_vertex_array(&self, vao: Option<VertexArray>) {
        unsafe { glBindVertexArray(vao.map_or(0, |v| v.0.get())) };
    }
    pub unsafe fn blend_equation_separate(&self, mode_rgb: u32, mode_alpha: u32) {
        unsafe { glBlendEquationSeparate(mode_rgb, mode_alpha) };
    }
    pub unsafe fn blend_func_separate(&self, src_rgb: u32, dst_rgb: u32, src_alpha: u32, dst_alpha: u32) {
        unsafe { glBlendFuncSeparate(src_rgb, dst_rgb, src_alpha, dst_alpha) };
    }
    #[allow(clippy::too_many_arguments)]
    pub unsafe fn blit_framebuffer(
        &self,
        src_x0: i32,
        src_y0: i32,
        src_x1: i32,
        src_y1: i32,
        dst_x0: i32,
        dst_y0: i32,
        dst_x1: i32,
        dst_y1: i32,
        mask: u32,
        filter: u32,
    ) {
        unsafe { glBlitFramebuffer(src_x0, src_y0, src_x1, src_y1, dst_x0, dst_y0, dst_x1, dst_y1, mask, filter) };
    }
    pub unsafe fn buffer_data_size(&self, target: u32, size: i32, usage: u32) {
        unsafe { glBufferData(target, size as isize, std::ptr::null(), usage) };
    }
    pub unsafe fn buffer_data_u8_slice(&self, target: u32, data: &[u8], usage: u32) {
        unsafe { glBufferData(target, data.len() as isize, data.as_ptr() as *const c_void, usage) };
    }
    pub unsafe fn buffer_sub_data_u8_slice(&self, target: u32, offset: i32, data: &[u8]) {
        unsafe { glBufferSubData(target, offset as isize, data.len() as isize, data.as_ptr() as *const c_void) };
    }
    pub unsafe fn check_framebuffer_status(&self, target: u32) -> u32 {
        unsafe { glCheckFramebufferStatus(target) }
    }
    pub unsafe fn clear_buffer_depth_stencil(&self, buffer: u32, draw_buffer: u32, depth: f32, stencil: i32) {
        unsafe { glClearBufferfi(buffer, draw_buffer as i32, depth, stencil) };
    }
    pub unsafe fn clear_buffer_f32_slice(&self, buffer: u32, draw_buffer: u32, values: &[f32]) {
        unsafe { glClearBufferfv(buffer, draw_buffer as i32, values.as_ptr()) };
    }
    pub unsafe fn clear_buffer_u32_slice(&self, buffer: u32, draw_buffer: u32, values: &[u32]) {
        unsafe { glClearBufferuiv(buffer, draw_buffer as i32, values.as_ptr()) };
    }
    pub unsafe fn color_mask(&self, r: bool, g: bool, b: bool, a: bool) {
        unsafe { glColorMask(u8::from(r), u8::from(g), u8::from(b), u8::from(a)) };
    }
    pub unsafe fn compile_shader(&self, shader: Shader) {
        unsafe { glCompileShader(shader.0.get()) };
    }
    #[allow(clippy::too_many_arguments)]
    pub unsafe fn compressed_tex_sub_image_2d(
        &self,
        target: u32,
        level: i32,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        format: u32,
        data: CompressedPixelUnpackData<'_>,
    ) {
        let CompressedPixelUnpackData::Slice(s) = data;
        unsafe {
            glCompressedTexSubImage2D(target, level, x, y, w, h, format, s.len() as i32, s.as_ptr() as *const c_void)
        };
    }
    #[allow(clippy::too_many_arguments)]
    pub unsafe fn compressed_tex_sub_image_3d(
        &self,
        target: u32,
        level: i32,
        x: i32,
        y: i32,
        z: i32,
        w: i32,
        h: i32,
        d: i32,
        format: u32,
        data: CompressedPixelUnpackData<'_>,
    ) {
        let CompressedPixelUnpackData::Slice(s) = data;
        unsafe {
            glCompressedTexSubImage3D(
                target,
                level,
                x,
                y,
                z,
                w,
                h,
                d,
                format,
                s.len() as i32,
                s.as_ptr() as *const c_void,
            )
        };
    }
    pub unsafe fn copy_buffer_sub_data(
        &self,
        src_target: u32,
        dst_target: u32,
        src_offset: i32,
        dst_offset: i32,
        size: i32,
    ) {
        unsafe { glCopyBufferSubData(src_target, dst_target, src_offset as isize, dst_offset as isize, size as isize) };
    }
    pub unsafe fn create_buffer(&self) -> Result<Buffer, String> {
        let mut id = 0;
        unsafe { glGenBuffers(1, &mut id) };
        NonZeroU32::new(id).map(Buffer).ok_or_else(|| "glGenBuffers returned 0".into())
    }
    pub unsafe fn create_framebuffer(&self) -> Result<Framebuffer, String> {
        let mut id = 0;
        unsafe { glGenFramebuffers(1, &mut id) };
        NonZeroU32::new(id).map(Framebuffer).ok_or_else(|| "glGenFramebuffers returned 0".into())
    }
    pub unsafe fn create_program(&self) -> Result<Program, String> {
        let id = unsafe { glCreateProgram() };
        NonZeroU32::new(id).map(Program).ok_or_else(|| "glCreateProgram returned 0".into())
    }
    pub unsafe fn create_sampler(&self) -> Result<Sampler, String> {
        let mut id = 0;
        unsafe { glGenSamplers(1, &mut id) };
        NonZeroU32::new(id).map(Sampler).ok_or_else(|| "glGenSamplers returned 0".into())
    }
    pub unsafe fn create_shader(&self, shader_type: u32) -> Result<Shader, String> {
        let id = unsafe { glCreateShader(shader_type) };
        NonZeroU32::new(id).map(Shader).ok_or_else(|| "glCreateShader returned 0".into())
    }
    pub unsafe fn create_texture(&self) -> Result<Texture, String> {
        let mut id = 0;
        unsafe { glGenTextures(1, &mut id) };
        NonZeroU32::new(id).map(Texture).ok_or_else(|| "glGenTextures returned 0".into())
    }
    pub unsafe fn create_vertex_array(&self) -> Result<VertexArray, String> {
        let mut id = 0;
        unsafe { glGenVertexArrays(1, &mut id) };
        NonZeroU32::new(id).map(VertexArray).ok_or_else(|| "glGenVertexArrays returned 0".into())
    }
    pub unsafe fn cull_face(&self, mode: u32) {
        unsafe { glCullFace(mode) };
    }
    pub unsafe fn delete_buffer(&self, buffer: Buffer) {
        let id = buffer.0.get();
        unsafe { glDeleteBuffers(1, &id) };
    }
    pub unsafe fn delete_framebuffer(&self, fb: Framebuffer) {
        let id = fb.0.get();
        unsafe { glDeleteFramebuffers(1, &id) };
    }
    pub unsafe fn delete_program(&self, program: Program) {
        unsafe { glDeleteProgram(program.0.get()) };
    }
    pub unsafe fn delete_sampler(&self, sampler: Sampler) {
        let id = sampler.0.get();
        unsafe { glDeleteSamplers(1, &id) };
    }
    pub unsafe fn delete_shader(&self, shader: Shader) {
        unsafe { glDeleteShader(shader.0.get()) };
    }
    pub unsafe fn delete_sync(&self, fence: Fence) {
        unsafe { glDeleteSync(fence.0) };
    }
    pub unsafe fn delete_texture(&self, texture: Texture) {
        let id = texture.0.get();
        unsafe { glDeleteTextures(1, &id) };
    }
    pub unsafe fn delete_vertex_array(&self, vao: VertexArray) {
        let id = vao.0.get();
        unsafe { glDeleteVertexArrays(1, &id) };
    }
    pub unsafe fn depth_func(&self, func: u32) {
        unsafe { glDepthFunc(func) };
    }
    pub unsafe fn depth_mask(&self, flag: bool) {
        unsafe { glDepthMask(u8::from(flag)) };
    }
    pub unsafe fn depth_range_f32(&self, near: f32, far: f32) {
        unsafe { glDepthRangef(near, far) };
    }
    pub unsafe fn detach_shader(&self, program: Program, shader: Shader) {
        unsafe { glDetachShader(program.0.get(), shader.0.get()) };
    }
    pub unsafe fn disable(&self, cap: u32) {
        unsafe { glDisable(cap) };
    }
    pub unsafe fn disable_vertex_attrib_array(&self, index: u32) {
        unsafe { glDisableVertexAttribArray(index) };
    }
    pub unsafe fn draw_arrays_instanced(&self, mode: u32, first: i32, count: i32, instances: i32) {
        unsafe { glDrawArraysInstanced(mode, first, count, instances) };
    }
    pub unsafe fn draw_buffers(&self, buffers: &[u32]) {
        unsafe { glDrawBuffers(buffers.len() as i32, buffers.as_ptr()) };
    }
    pub unsafe fn draw_elements_instanced(&self, mode: u32, count: i32, ty: u32, offset: i32, instances: i32) {
        unsafe { glDrawElementsInstanced(mode, count, ty, offset as usize as *const c_void, instances) };
    }
    pub unsafe fn enable(&self, cap: u32) {
        unsafe { glEnable(cap) };
    }
    pub unsafe fn enable_vertex_attrib_array(&self, index: u32) {
        unsafe { glEnableVertexAttribArray(index) };
    }
    pub unsafe fn fence_sync(&self, condition: u32, flags: u32) -> Result<Fence, String> {
        let sync = unsafe { glFenceSync(condition, flags) };
        if sync.is_null() { Err("glFenceSync returned null".into()) } else { Ok(Fence(sync)) }
    }
    pub unsafe fn framebuffer_texture_2d(
        &self,
        target: u32,
        attachment: u32,
        textarget: u32,
        texture: Option<Texture>,
        level: i32,
    ) {
        unsafe { glFramebufferTexture2D(target, attachment, textarget, texture.map_or(0, |t| t.0.get()), level) };
    }
    pub unsafe fn framebuffer_texture_layer(
        &self,
        target: u32,
        attachment: u32,
        texture: Option<Texture>,
        level: i32,
        layer: i32,
    ) {
        unsafe { glFramebufferTextureLayer(target, attachment, texture.map_or(0, |t| t.0.get()), level, layer) };
    }
    pub unsafe fn front_face(&self, mode: u32) {
        unsafe { glFrontFace(mode) };
    }
    pub unsafe fn get_active_uniform_block_parameter_i32(&self, program: Program, index: u32, pname: u32) -> i32 {
        let mut v = 0;
        unsafe { glGetActiveUniformBlockiv(program.0.get(), index, pname, &mut v) };
        v
    }
    pub unsafe fn get_buffer_sub_data(&self, target: u32, offset: i32, data: &mut [u8]) {
        unsafe { glGetBufferSubData(target, offset as isize, data.len() as isize, data.as_mut_ptr() as *mut c_void) };
    }
    pub unsafe fn get_error(&self) -> u32 {
        unsafe { glGetError() }
    }
    pub unsafe fn get_parameter_i32(&self, pname: u32) -> i32 {
        let mut v = 0;
        unsafe { glGetIntegerv(pname, &mut v) };
        v
    }
    pub unsafe fn get_program_info_log(&self, program: Program) -> String {
        let mut len = 0;
        unsafe { glGetProgramiv(program.0.get(), INFO_LOG_LENGTH, &mut len) };
        if len <= 0 {
            return String::new();
        }
        let mut buf = vec![0u8; len as usize];
        let mut written = 0;
        unsafe { glGetProgramInfoLog(program.0.get(), len, &mut written, buf.as_mut_ptr() as *mut c_char) };
        buf.truncate(written.max(0) as usize);
        String::from_utf8_lossy(&buf).into_owned()
    }
    pub unsafe fn get_program_link_status(&self, program: Program) -> bool {
        let mut status = 0;
        unsafe { glGetProgramiv(program.0.get(), LINK_STATUS, &mut status) };
        status != 0
    }
    pub unsafe fn is_program_complete(&self, program: Program) -> bool {
        let mut status = 0;
        unsafe { glGetProgramiv(program.0.get(), COMPLETION_STATUS_KHR, &mut status) };
        status != 0
    }
    pub unsafe fn get_shader_compile_status(&self, shader: Shader) -> bool {
        let mut status = 0;
        unsafe { glGetShaderiv(shader.0.get(), COMPILE_STATUS, &mut status) };
        status != 0
    }
    pub unsafe fn get_shader_info_log(&self, shader: Shader) -> String {
        let mut len = 0;
        unsafe { glGetShaderiv(shader.0.get(), INFO_LOG_LENGTH, &mut len) };
        if len <= 0 {
            return String::new();
        }
        let mut buf = vec![0u8; len as usize];
        let mut written = 0;
        unsafe { glGetShaderInfoLog(shader.0.get(), len, &mut written, buf.as_mut_ptr() as *mut c_char) };
        buf.truncate(written.max(0) as usize);
        String::from_utf8_lossy(&buf).into_owned()
    }
    pub unsafe fn get_sync_status(&self, fence: Fence) -> u32 {
        let mut status = 0;
        let mut len = 0;
        unsafe { glGetSynciv(fence.0, SYNC_STATUS, 1, &mut len, &mut status) };
        status as u32
    }
    pub unsafe fn get_uniform_block_index(&self, program: Program, name: &str) -> Option<u32> {
        let c = CString::new(name).ok()?;
        let idx = unsafe { glGetUniformBlockIndex(program.0.get(), c.as_ptr()) };
        (idx != INVALID_INDEX).then_some(idx)
    }
    pub unsafe fn get_uniform_location(&self, program: Program, name: &str) -> Option<UniformLocation> {
        let c = CString::new(name).ok()?;
        let loc = unsafe { glGetUniformLocation(program.0.get(), c.as_ptr()) };
        (loc >= 0).then_some(UniformLocation(loc))
    }
    pub unsafe fn link_program(&self, program: Program) {
        unsafe { glLinkProgram(program.0.get()) };
    }
    pub unsafe fn pixel_store_i32(&self, pname: u32, param: i32) {
        unsafe { glPixelStorei(pname, param) };
    }
    pub unsafe fn polygon_offset(&self, factor: f32, units: f32) {
        unsafe { glPolygonOffset(factor, units) };
    }
    pub unsafe fn read_buffer(&self, src: u32) {
        unsafe { glReadBuffer(src) };
    }
    #[allow(clippy::too_many_arguments)]
    pub unsafe fn read_pixels(&self, x: i32, y: i32, w: i32, h: i32, format: u32, ty: u32, dst: PixelPackData) {
        let PixelPackData::BufferOffset(off) = dst;
        unsafe { glReadPixels(x, y, w, h, format, ty, off as usize as *mut c_void) };
    }
    pub unsafe fn sampler_parameter_f32(&self, sampler: Sampler, pname: u32, param: f32) {
        unsafe { glSamplerParameterf(sampler.0.get(), pname, param) };
    }
    pub unsafe fn sampler_parameter_i32(&self, sampler: Sampler, pname: u32, param: i32) {
        unsafe { glSamplerParameteri(sampler.0.get(), pname, param) };
    }
    pub unsafe fn scissor(&self, x: i32, y: i32, w: i32, h: i32) {
        unsafe { glScissor(x, y, w, h) };
    }
    pub unsafe fn shader_source(&self, shader: Shader, source: &str) {
        let ptr = source.as_ptr() as *const c_char;
        let len = source.len() as c_int;
        unsafe { glShaderSource(shader.0.get(), 1, &ptr, &len) };
    }
    pub unsafe fn stencil_func(&self, func: u32, reference: i32, mask: u32) {
        unsafe { glStencilFunc(func, reference, mask) };
    }
    pub unsafe fn stencil_mask(&self, mask: u32) {
        unsafe { glStencilMask(mask) };
    }
    pub unsafe fn stencil_op(&self, fail: u32, zfail: u32, zpass: u32) {
        unsafe { glStencilOp(fail, zfail, zpass) };
    }
    pub unsafe fn tex_parameter_i32(&self, target: u32, pname: u32, param: i32) {
        unsafe { glTexParameteri(target, pname, param) };
    }
    pub unsafe fn tex_storage_2d(&self, target: u32, levels: i32, internal: u32, w: i32, h: i32) {
        unsafe { glTexStorage2D(target, levels, internal, w, h) };
    }
    pub unsafe fn tex_storage_3d(&self, target: u32, levels: i32, internal: u32, w: i32, h: i32, d: i32) {
        unsafe { glTexStorage3D(target, levels, internal, w, h, d) };
    }
    #[allow(clippy::too_many_arguments)]
    pub unsafe fn tex_sub_image_2d(
        &self,
        target: u32,
        level: i32,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        format: u32,
        ty: u32,
        data: PixelUnpackData<'_>,
    ) {
        let ptr = match data {
            PixelUnpackData::Slice(Some(s)) => s.as_ptr() as *const c_void,
            PixelUnpackData::Slice(None) => std::ptr::null(),
        };
        unsafe { glTexSubImage2D(target, level, x, y, w, h, format, ty, ptr) };
    }
    #[allow(clippy::too_many_arguments)]
    pub unsafe fn tex_sub_image_3d(
        &self,
        target: u32,
        level: i32,
        x: i32,
        y: i32,
        z: i32,
        w: i32,
        h: i32,
        d: i32,
        format: u32,
        ty: u32,
        data: PixelUnpackData<'_>,
    ) {
        let ptr = match data {
            PixelUnpackData::Slice(Some(s)) => s.as_ptr() as *const c_void,
            PixelUnpackData::Slice(None) => std::ptr::null(),
        };
        unsafe { glTexSubImage3D(target, level, x, y, z, w, h, d, format, ty, ptr) };
    }
    pub unsafe fn uniform_1_i32(&self, loc: Option<&UniformLocation>, v: i32) {
        if let Some(l) = loc {
            unsafe { glUniform1i(l.0, v) };
        }
    }
    pub unsafe fn uniform_1_u32(&self, loc: Option<&UniformLocation>, v: u32) {
        if let Some(l) = loc {
            unsafe { glUniform1ui(l.0, v) };
        }
    }
    pub unsafe fn uniform_block_binding(&self, program: Program, index: u32, binding: u32) {
        unsafe { glUniformBlockBinding(program.0.get(), index, binding) };
    }
    pub unsafe fn use_program(&self, program: Option<Program>) {
        unsafe { glUseProgram(program.map_or(0, |p| p.0.get())) };
    }
    pub unsafe fn vertex_attrib_divisor(&self, index: u32, divisor: u32) {
        unsafe { glVertexAttribDivisor(index, divisor) };
    }
    pub unsafe fn vertex_attrib_pointer_i32(&self, index: u32, size: i32, ty: u32, stride: i32, offset: i32) {
        unsafe { glVertexAttribIPointer(index, size, ty, stride, offset as usize as *const c_void) };
    }
    pub unsafe fn vertex_attrib_pointer_f32(
        &self,
        index: u32,
        size: i32,
        ty: u32,
        normalized: bool,
        stride: i32,
        offset: i32,
    ) {
        unsafe {
            glVertexAttribPointer(index, size, ty, u8::from(normalized), stride, offset as usize as *const c_void)
        };
    }
    pub unsafe fn viewport(&self, x: i32, y: i32, w: i32, h: i32) {
        unsafe { glViewport(x, y, w, h) };
    }
}
