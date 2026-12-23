//! UI geometry shared between `zengine-ui` (which builds quads and batches) and `zengine-render` (which draws them),
//! keeping `zengine-ui` independent of `zengine-render`.

use std::any::Any;
use std::sync::Arc;

use crate::Texture;

/// An opaque GPU texture view attached to a [`UiBatch`] (render targets shown in the editor).
///
/// `zengine-render` wraps and unwraps its backend view type through [`UiView::new`] and [`UiView::downcast_ref`].
#[derive(Clone)]
pub struct UiView(Arc<dyn Any + Send + Sync>);

impl UiView {
    pub fn new<T: Send + Sync + 'static>(view: T) -> Self {
        Self(Arc::new(view))
    }

    pub fn downcast_ref<T: 'static>(&self) -> Option<&T> {
        self.0.downcast_ref::<T>()
    }
}

/// UI geometry in pixel coordinates (gamma-space colours for the editor interface, linear for game UI).
#[derive(Clone, Copy, Debug)]
#[repr(C)]
pub struct UiVertex {
    pub pos: [f32; 2],
    pub uv: [f32; 2],
    pub color: [f32; 4],
}

#[derive(Clone)]
pub struct UiBatch {
    pub first: u32,
    pub count: u32,
    pub texture: Option<Arc<Texture>>,
    /// A ready view (render targets shown in the editor); wins over `texture`.
    pub view: Option<UiView>,
    /// Clip rectangle in UI pixels (x0, y0, x1, y1).
    pub clip: Option<[f32; 4]>,
}

#[derive(Clone, Default)]
pub struct UiDrawData {
    pub width: u32,
    pub height: u32,
    pub vertices: Vec<UiVertex>,
    /// Optional triangle index buffer. When empty, each [`UiBatch`] indexes `vertices[first..first + count]`
    /// directly; when non-empty, each batch indexes `indices[first..first + count]` into `vertices`.
    pub indices: Vec<u32>,
    pub batches: Vec<UiBatch>,
}
