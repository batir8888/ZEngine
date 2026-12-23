//! The C# bridge (port of ScriptBridge.cpp and UITKBridge.cpp): the native functions managed code calls through
//! [`NativeApi`].
//!
//! Every function reaches the thread's current engine ([`Engine::current`]) and borrows what it needs (scene,
//! systems) only for the duration of its own call: managed code may call back into the bridge while another bridge
//! call or an engine update runs, and the engine never holds a borrow across a call into managed code. Calls that
//! run managed code themselves (instantiating scripts after `Instantiate` / `AddComponent`, UI Toolkit callbacks)
//! release every borrow first.
//!
//! Strings are UTF-8 and NUL-terminated both ways. A string result is copied into the caller's buffer (truncated to
//! `cap - 1` bytes and terminated); the return value tells the caller how long it was so it can retry with a bigger
//! buffer (the C++ conventions are kept per function: `len` for the object/component getters, `len + 1` for the
//! long `engine_call` replies, 1 for the short ones).
//!
//! A panic never unwinds into managed code: each function catches it at the boundary, logs it and returns a neutral
//! value (0, false, an empty result).

mod app;
mod ecs;
mod objects;
mod physics;
mod services;
mod systems;
pub mod uitk;
mod world;

use std::cell::{Cell, RefCell};
use std::ffi::{CStr, c_char};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::ptr::NonNull;
use std::rc::{Rc, Weak};

use zengine_core::log_error;
use zengine_math::{Color, Quat, Vec3};
use zengine_render::Renderer;
use zengine_script::NativeApi;

use crate::Engine;

/// The immediate-mode widget function of the editor (same signature as [`NativeApi::editor_gui`]).
pub type EditorGuiFn = unsafe extern "C" fn(
    op: i32,
    label: *const c_char,
    text: *const c_char,
    input: *const f32,
    count: i32,
    out: *mut f32,
    sbuf: *mut c_char,
    scap: i32,
) -> i32;

/// "editor.*" services of `engine_call`: (service, a1, a2, f, number result, text result) -> handled. The number
/// result starts as the caller's current value (or `f`).
pub type EditorServiceFn = dyn Fn(&str, &str, &str, f32, &mut f32, &mut String) -> bool;

/// What the editor plugs into the bridge (C++ `EditorHooks` / `SetEditorHooks`). Without hooks `editor_gui`
/// returns -1 and "editor.*" services are not handled.
#[derive(Clone, Default)]
pub struct EditorHooks {
    pub gui: Option<EditorGuiFn>,
    pub service: Option<Rc<EditorServiceFn>>,
}

type LazyRendererFn = dyn FnMut() -> Option<NonNull<Renderer>> + 'static;

thread_local! {
    static EDITOR_HOOKS: RefCell<EditorHooks> = RefCell::new(EditorHooks::default());
    static RENDERER: RefCell<Weak<RefCell<Renderer>>> = const { RefCell::new(Weak::new()) };
    /// The renderer a host lends to scripts during [`lend_renderer`] (taken out while a bridge call uses it).
    static LENT: Cell<Option<NonNull<Renderer>>> = const { Cell::new(None) };
    /// Optional on-demand acquirer installed by [`lend_renderer_lazy`]; called only if scripts touch the renderer.
    static LENT_LAZY: Cell<Option<NonNull<LazyRendererFn>>> = const { Cell::new(None) };
}

/// Installs the editor hooks for this thread (C++ `SetEditorHooks`).
pub fn set_editor_hooks(hooks: EditorHooks) {
    EDITOR_HOOKS.with(|h| *h.borrow_mut() = hooks);
}

pub(crate) fn editor_hooks() -> EditorHooks {
    EDITOR_HOOKS.with(|h| h.borrow().clone())
}

/// The renderer compute shaders run on (C++ `Renderer::Current()`): set by whoever owns it; `None` clears it.
/// Only a weak reference is kept.
pub fn set_renderer(renderer: Option<&Rc<RefCell<Renderer>>>) {
    RENDERER.with(|r| *r.borrow_mut() = renderer.map_or_else(Weak::new, Rc::downgrade));
}

/// Runs `f` (script code: an engine tick, entering Play mode) with `renderer` lent to the scripts' compute shaders
/// and ray tracing, for hosts that own their renderer (the player, the editor); [`set_renderer`] shares one instead.
pub fn lend_renderer<T>(renderer: &mut Renderer, f: impl FnOnce() -> T) -> T {
    struct Restore(Option<NonNull<Renderer>>, Option<NonNull<LazyRendererFn>>);
    impl Drop for Restore {
        fn drop(&mut self) {
            LENT.with(|l| l.set(self.0));
            LENT_LAZY.with(|z| z.set(self.1));
        }
    }
    let prev_lent = LENT.with(|l| l.replace(Some(NonNull::from(renderer))));
    let prev_lazy = LENT_LAZY.with(|z| z.replace(None));
    let _restore = Restore(prev_lent, prev_lazy);
    f()
}

/// Runs `f` with on-demand renderer acquisition (backlog A-1): `acquire` is invoked at most once per scope,
/// only if scripts actually invoke [`with_renderer`] (compute shaders, ray tracing, or `Graphics.ExecuteCommandBuffer`).
pub fn lend_renderer_lazy<T>(mut acquire: impl FnMut() -> Option<NonNull<Renderer>>, f: impl FnOnce() -> T) -> T {
    struct Restore(Option<NonNull<Renderer>>, Option<NonNull<LazyRendererFn>>);
    impl Drop for Restore {
        fn drop(&mut self) {
            LENT.with(|l| l.set(self.0));
            LENT_LAZY.with(|z| z.set(self.1));
        }
    }
    let dyn_ref: &mut (dyn FnMut() -> Option<NonNull<Renderer>> + '_) = &mut acquire;
    // SAFETY: `dyn_ref` lives on this stack frame for the entire `lend_renderer_lazy` call, and `_restore` resets
    // `LENT` and `LENT_LAZY` before `acquire` drops. `LENT_LAZY` is thread-local and never leaves this thread.
    let ptr: NonNull<LazyRendererFn> = unsafe {
        std::mem::transmute::<NonNull<dyn FnMut() -> Option<NonNull<Renderer>> + '_>, NonNull<LazyRendererFn>>(
            NonNull::from(dyn_ref),
        )
    };
    let prev_lent = LENT.with(|l| l.replace(None));
    let prev_lazy = LENT_LAZY.with(|z| z.replace(Some(ptr)));
    let _restore = Restore(prev_lent, prev_lazy);
    f()
}

/// Runs `f` on the renderer scripts may use: the lent one, lazily acquired one, else the shared one. None without one
/// (or while it is in use further up the stack).
pub(crate) fn with_renderer<T>(f: impl FnOnce(&mut Renderer) -> T) -> Option<T> {
    if LENT.with(|l| l.get()).is_none()
        && let Some(mut lazy) = LENT_LAZY.with(Cell::take)
    {
        // SAFETY: `lend_renderer_lazy` keeps the callback alive for the scope and taking it prevents reentrancy.
        let acquired = unsafe { lazy.as_mut()() };
        LENT.with(|l| l.set(acquired));
        if acquired.is_none() {
            LENT_LAZY.with(|z| z.set(Some(lazy)));
        }
    }
    if let Some(mut p) = LENT.with(Cell::take) {
        struct Back(NonNull<Renderer>);
        impl Drop for Back {
            fn drop(&mut self) {
                LENT.with(|l| l.set(Some(self.0)));
            }
        }
        let _back = Back(p);
        // SAFETY: `lend_renderer` holds the exclusive borrow while the pointer is lent, and the pointer is out of
        // LENT while this reference lives, so no other reference to the renderer exists.
        return Some(f(unsafe { p.as_mut() }));
    }
    let rc = RENDERER.with(|r| r.borrow().upgrade())?;
    let mut r = rc.try_borrow_mut().ok()?;
    Some(f(&mut r))
}

/// Releases what scripts created and did not hand to the engine (C++ `UITKBridgeReset`): called through the
/// engine's reset hooks when play mode ends and at shutdown.
pub fn reset() {
    uitk::reset();
}

// ---- boundary ----------------------------------------------------------------------------------------------------

fn panic_message(p: &(dyn std::any::Any + Send)) -> String {
    if let Some(s) = p.downcast_ref::<&str>() {
        (*s).to_owned()
    } else if let Some(s) = p.downcast_ref::<String>() {
        s.clone()
    } else {
        "unknown panic".into()
    }
}

/// Runs `f` with the current engine; `default` without one or when `f` panics (the panic is logged).
#[inline]
pub(crate) fn bridge<R>(name: &str, default: R, f: impl FnOnce(&Engine) -> R) -> R {
    match catch_unwind(AssertUnwindSafe(|| Engine::with_current(f))) {
        Ok(Some(r)) => r,
        Ok(None) => default,
        Err(p) => {
            log_error!("Native bridge: {name} failed: {}", panic_message(p.as_ref()));
            default
        }
    }
}

/// Like [`bridge`] for functions that do not need the engine.
pub(crate) fn guard<R>(name: &str, default: R, f: impl FnOnce() -> R) -> R {
    match catch_unwind(AssertUnwindSafe(f)) {
        Ok(r) => r,
        Err(p) => {
            log_error!("Native bridge: {name} failed: {}", panic_message(p.as_ref()));
            default
        }
    }
}

// ---- marshalling -------------------------------------------------------------------------------------------------

/// A NUL-terminated UTF-8 argument (`None` for a null pointer; invalid UTF-8 is replaced).
///
/// # Safety
/// `p` is null or points to a NUL-terminated string that outlives the call.
pub(crate) unsafe fn arg<'a>(p: *const c_char) -> Option<std::borrow::Cow<'a, str>> {
    if p.is_null() {
        return None;
    }
    // SAFETY: see above.
    Some(unsafe { CStr::from_ptr(p) }.to_string_lossy())
}

/// Zero-allocation borrow of a NUL-terminated UTF-8 C string (falls back to owned lossy copy only for invalid UTF-8).
///
/// # Safety
/// `p` is null or points to a NUL-terminated string that outlives the call.
#[inline]
pub(crate) unsafe fn cstr_cow<'a>(p: *const c_char) -> std::borrow::Cow<'a, str> {
    if p.is_null() {
        return std::borrow::Cow::Borrowed("");
    }
    // SAFETY: caller guarantees `p` is a valid NUL-terminated string.
    unsafe { CStr::from_ptr(p) }.to_string_lossy()
}

/// [`arg`] with "" for null.
///
/// # Safety
/// As [`arg`].
pub(crate) unsafe fn text(p: *const c_char) -> String {
    // SAFETY: forwarded.
    unsafe { arg(p) }.map(|s| s.into_owned()).unwrap_or_default()
}

/// Copies `s` into `buf` (at most `cap - 1` bytes, NUL-terminated); returns the full length (C++ `CopyStr`).
///
/// # Safety
/// `buf` is null or holds `cap` bytes.
pub(crate) unsafe fn copy_str(s: &str, buf: *mut c_char, cap: i32) -> i32 {
    if !buf.is_null() && cap > 0 {
        let n = s.len().min(cap as usize - 1);
        // SAFETY: `buf` holds `cap` > n bytes.
        unsafe {
            std::ptr::copy_nonoverlapping(s.as_ptr(), buf.cast::<u8>(), n);
            *buf.add(n) = 0;
        }
    }
    s.len() as i32
}

/// [`copy_str`] returning the length plus the terminator (the long `engine_call` replies, C++ `CopyOut`).
///
/// # Safety
/// As [`copy_str`].
pub(crate) unsafe fn copy_out(s: &str, buf: *mut c_char, cap: i32) -> i32 {
    // SAFETY: forwarded.
    unsafe { copy_str(s, buf, cap) + 1 }
}

/// # Safety
/// `p` is null or points to 3 floats.
pub(crate) unsafe fn read3(p: *const f32) -> Vec3 {
    if p.is_null() {
        return Vec3::ZERO;
    }
    // SAFETY: see above.
    unsafe { Vec3::new(*p, *p.add(1), *p.add(2)) }
}

/// # Safety
/// `p` is null or points to 3 floats starting at element `at`.
pub(crate) unsafe fn read3_at(p: *const f32, at: usize) -> Vec3 {
    // SAFETY: forwarded.
    unsafe { read3(if p.is_null() { p } else { p.add(at) }) }
}

/// # Safety
/// `p` is null or points to 4 floats.
pub(crate) unsafe fn read_quat(p: *const f32) -> Quat {
    if p.is_null() {
        return Quat::IDENTITY;
    }
    // SAFETY: see above.
    unsafe { Quat::new(*p, *p.add(1), *p.add(2), *p.add(3)) }
}

/// # Safety
/// `p` is null or points to 4 floats.
pub(crate) unsafe fn read_color(p: *const f32) -> Color {
    if p.is_null() {
        return Color::WHITE;
    }
    // SAFETY: see above.
    unsafe { Color::rgba(*p, *p.add(1), *p.add(2), *p.add(3)) }
}

/// # Safety
/// `p` is null or holds `values.len()` floats.
pub(crate) unsafe fn write(p: *mut f32, values: &[f32]) {
    if p.is_null() {
        return;
    }
    for (i, v) in values.iter().enumerate() {
        // SAFETY: see above.
        unsafe { *p.add(i) = *v };
    }
}

/// # Safety
/// `p` is null or holds 3 floats.
pub(crate) unsafe fn write3(p: *mut f32, v: Vec3) {
    // SAFETY: forwarded.
    unsafe { write(p, &[v.x, v.y, v.z]) }
}

// ---- C formatting and parsing ------------------------------------------------------------------------------------

/// `printf("%g")`: 6 significant digits, trailing zeros removed, exponent form outside 1e-4 .. 1e6.
pub(crate) fn g(v: f64) -> String {
    if v.is_nan() {
        return if v.is_sign_negative() { "-nan".into() } else { "nan".into() };
    }
    if v.is_infinite() {
        return if v < 0.0 { "-inf".into() } else { "inf".into() };
    }
    if v == 0.0 {
        return if v.is_sign_negative() { "-0".into() } else { "0".into() };
    }
    let sci = format!("{v:.5e}");
    let Some((mantissa, exp)) = sci.split_once('e') else {
        return sci;
    };
    let Ok(x) = exp.parse::<i32>() else {
        return sci;
    };
    fn trim(s: &str) -> &str {
        if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.') } else { s }
    }
    if (-4..6).contains(&x) {
        let fixed = format!("{:.*}", (5 - x) as usize, v);
        trim(&fixed).to_owned()
    } else {
        format!("{}e{}{:02}", trim(mantissa), if x < 0 { '-' } else { '+' }, x.abs())
    }
}

/// `%g` of an `f32` (promoted to double, as varargs do).
pub(crate) fn gf(v: f32) -> String {
    g(v as f64)
}

/// Whitespace-separated numbers as `sscanf("%f %f ...")` / `istream >>` read them: stops at the first token that is
/// not a number. Returns how many were read; the rest of `out` keeps its values.
pub(crate) fn scan_f32(text: &str, out: &mut [f32]) -> usize {
    let mut n = 0;
    for (slot, tok) in out.iter_mut().zip(text.split_whitespace()) {
        match parse_float_prefix(tok) {
            Some(v) => *slot = v,
            None => break,
        }
        n += 1;
    }
    n
}

/// Like [`scan_f32`] for integers (`%d`).
pub(crate) fn scan_i32(text: &str, out: &mut [i32]) -> usize {
    let mut n = 0;
    for (slot, tok) in out.iter_mut().zip(text.split_whitespace()) {
        match parse_int_prefix(tok) {
            Some(v) => *slot = v as i32,
            None => break,
        }
        n += 1;
    }
    n
}

/// The longest numeric prefix of `s` as a float (`strtof`).
pub(crate) fn parse_float_prefix(s: &str) -> Option<f32> {
    let s = s.trim_start();
    let b = s.as_bytes();
    let mut end = 0;
    let mut best = None;
    // Grow the candidate while it still parses (handles "1.5e3", "-2", ".5", "3.", "1e").
    while end < b.len() {
        end += 1;
        if !s.is_char_boundary(end) {
            break;
        }
        if let Ok(v) = s[..end].parse::<f32>() {
            best = Some(v);
        } else if !matches!(b[end - 1], b'+' | b'-' | b'.' | b'e' | b'E' | b'0'..=b'9') {
            break;
        }
    }
    best
}

/// The longest integer prefix of `s` (`strtol`).
pub(crate) fn parse_int_prefix(s: &str) -> Option<i64> {
    let s = s.trim_start();
    let b = s.as_bytes();
    let mut end = 0;
    if end < b.len() && (b[end] == b'-' || b[end] == b'+') {
        end += 1;
    }
    let digits = end;
    while end < b.len() && b[end].is_ascii_digit() {
        end += 1;
    }
    if end == digits {
        return None;
    }
    s[..end].parse::<i64>().ok().or_else(|| Some(if b[0] == b'-' { i64::MIN } else { i64::MAX }))
}

/// `atoi`: the integer prefix, 0 when there is none.
pub(crate) fn atoi(s: &str) -> i32 {
    parse_int_prefix(s).map_or(0, |v| v.clamp(i32::MIN as i64, i32::MAX as i64) as i32)
}

/// `strtoul(s, nullptr, 10)` for object ids (negative values wrap as in C).
pub(crate) fn id_of(s: &str) -> u32 {
    parse_int_prefix(s).map_or(0, |v| v as u32)
}

/// `atof`.
pub(crate) fn atof(s: &str) -> f32 {
    parse_float_prefix(s).unwrap_or(0.0)
}

// ---- the table ---------------------------------------------------------------------------------------------------

/// The complete native function table (C++ `MakeNativeApi`): every slot of [`NativeApi`] is filled.
pub fn native_api() -> NativeApi {
    let mut a = NativeApi::new();
    app::fill(&mut a);
    objects::fill(&mut a);
    physics::fill(&mut a);
    systems::fill(&mut a);
    services::fill(&mut a);
    world::fill(&mut a);
    ecs::fill(&mut a);
    a
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn printf_g() {
        assert_eq!(g(0.0), "0");
        assert_eq!(g(1.0), "1");
        assert_eq!(g(-9.81), "-9.81");
        assert_eq!(g(0.5), "0.5");
        assert_eq!(g(1e30), "1e+30");
        assert_eq!(g(123456.0), "123456");
        assert_eq!(g(1234567.0), "1.23457e+06");
        assert_eq!(g(0.0001), "0.0001");
        assert_eq!(g(0.00001234), "1.234e-05");
        assert_eq!(g(2.8000000476837), "2.8");
        assert_eq!(g(100.0), "100");
        assert_eq!(gf(0.1), "0.1");
    }

    #[test]
    fn scanning() {
        let mut f = [0.0f32; 3];
        assert_eq!(scan_f32("1 2.5 x", &mut f), 2);
        assert_eq!(f, [1.0, 2.5, 0.0]);
        assert_eq!(parse_float_prefix("1.5e3abc"), Some(1500.0));
        assert_eq!(parse_float_prefix("-.5"), Some(-0.5));
        assert_eq!(parse_float_prefix("abc"), None);
        assert_eq!(atoi("12|3"), 12);
        assert_eq!(atoi(""), 0);
        assert_eq!(id_of("42 "), 42);
        let mut i = [-1i32; 2];
        assert_eq!(scan_i32("7", &mut i), 1);
        assert_eq!(i, [7, -1]);
    }

    #[test]
    fn table_is_complete() {
        let api = native_api();
        let words = size_of::<NativeApi>() / size_of::<usize>();
        let p = (&api as *const NativeApi).cast::<usize>();
        for i in 1..words {
            // SAFETY: the table is `words` pointer-sized members.
            assert_ne!(unsafe { *p.add(i) }, 0, "slot {i} is empty");
        }
    }
}
