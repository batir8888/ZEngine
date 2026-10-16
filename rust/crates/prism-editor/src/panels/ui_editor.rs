//! Canvas UI in the editor (C++ `UIEditor.cpp`, 161 lines): creating UI elements (GameObject > UI > Canvas,
//! Panel, Text, Image, Button, Toggle, Slider with a Canvas parent), moving and resizing RectTransforms in the Game
//! view in edit mode.
//!
//! STUB. To port: `CreateUIElement`, `UpdateUIEditing`; C++ members `uiDragMode_`, `uiHandleX_`, `uiHandleY_`.

use prism_core::ObjectId;

use crate::app::EditorApp;

#[derive(Default)]
pub struct State {}

impl EditorApp {
    /// GameObject > UI > `kind`. Stub: an object with the element's component (no Canvas parent, no layout).
    pub fn create_ui_element(&mut self, kind: &str) -> Option<ObjectId> {
        let component = match kind {
            "Canvas" => "Canvas",
            "Text" => "UIText",
            "Image" | "Panel" => "UIImage",
            "Button" => "UIButton",
            "Toggle" => "UIToggle",
            "Slider" => "UISlider",
            _ => return None,
        };
        let go = self.create_object(kind, None);
        self.scene_mut().add_component(go, component);
        Some(go)
    }
}

/// Entry points other modules call (Game view).
impl EditorApp {
    /// Edit mode: moving and resizing RectTransforms in the Game view image (`img_min`: its screen position,
    /// `iw` x `ih` pixels, `scale`: image pixels per screen pixel).
    pub fn update_ui_editing(&mut self, _img_min: prism_math::Vec2, _iw: i32, _ih: i32, _scale: f32) {}
}
