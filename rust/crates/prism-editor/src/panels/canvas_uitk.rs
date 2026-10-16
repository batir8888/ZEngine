//! `UITKCanvas` (C++ `CanvasUITK.h` / `.cpp`, 505 lines): an immediate-mode drawing canvas element for the
//! editor's graph and scene views (Scene / Game view images, Animator and Shader Graph canvases, Timeline lanes,
//! dope sheet): lines, rects, text, images in canvas coordinates, its own input state (hover, drags, wheel, keys)
//! and keyboard focus (`AnyHasKeyboard` makes plain-key shortcuts yield to a focused canvas).
//!
//! STUB. To port: the `UITKCanvas` class (a `Kind` with a `Painter` command list) and `any_has_keyboard`.

#[derive(Default)]
pub struct State {}

/// A canvas has the keyboard (dope sheet, graph, timeline): plain-key shortcuts (W, E, R, F ...) yield to it.
pub fn any_has_keyboard() -> bool {
    false
}
