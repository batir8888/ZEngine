//! Canvas UI components (C++ UI.h): canvases, rect transforms, images, text, buttons, toggles and sliders.
//! Layout, drawing and interaction live in zengine-ui (`UiSystem`).

use zengine_math::{Color, Vec2};

use crate::{Archive, Component, ComponentRegistry, p, p_asset, p_range};

/// C++ `CanvasScaleMode`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(i32)]
pub enum CanvasScaleMode {
    ConstantPixelSize = 0,
    ScaleWithScreenSize = 1,
}

#[derive(Clone, Debug)]
pub struct Canvas {
    pub sort_order: i32,
    /// [`CanvasScaleMode`] as an int.
    pub scale_mode: i32,
    pub scale_factor: f32,
    pub reference_resolution: Vec2,
    /// 0 = match width, 1 = match height.
    pub match_: f32,
}

impl Default for Canvas {
    fn default() -> Self {
        Self {
            sort_order: 0,
            scale_mode: CanvasScaleMode::ConstantPixelSize as i32,
            scale_factor: 1.0,
            reference_resolution: Vec2::new(1920.0, 1080.0),
            match_: 0.5,
        }
    }
}

impl Component for Canvas {
    fn type_name(&self) -> &'static str {
        "Canvas"
    }
    fn describe(&mut self, ar: &mut dyn Archive) {
        const MODES: &[&str] = &["ConstantPixelSize", "ScaleWithScreenSize"];
        ar.int(&p("sortOrder"), &mut self.sort_order);
        ar.choice(&p("scaleMode"), &mut self.scale_mode, MODES);
        ar.float(&p_range("scaleFactor", 0.1, 8.0), &mut self.scale_factor);
        ar.vector2(&p("referenceResolution"), &mut self.reference_resolution);
        ar.float(&p_range("match", 0.0, 1.0), &mut self.match_);
    }
}

#[derive(Clone, Debug)]
pub struct RectTransform {
    pub anchor_min: Vec2,
    pub anchor_max: Vec2,
    pub pivot: Vec2,
    pub anchored_position: Vec2,
    pub size_delta: Vec2,
    /// Degrees, counter-clockwise.
    pub rotation: f32,
    pub scale: Vec2,
}

impl Default for RectTransform {
    fn default() -> Self {
        Self {
            anchor_min: Vec2::new(0.5, 0.5),
            anchor_max: Vec2::new(0.5, 0.5),
            pivot: Vec2::new(0.5, 0.5),
            anchored_position: Vec2::new(0.0, 0.0),
            size_delta: Vec2::new(100.0, 100.0),
            rotation: 0.0,
            scale: Vec2::new(1.0, 1.0),
        }
    }
}

impl Component for RectTransform {
    fn type_name(&self) -> &'static str {
        "RectTransform"
    }
    fn describe(&mut self, ar: &mut dyn Archive) {
        ar.vector2(&p("anchorMin"), &mut self.anchor_min);
        ar.vector2(&p("anchorMax"), &mut self.anchor_max);
        ar.vector2(&p("pivot"), &mut self.pivot);
        ar.vector2(&p("anchoredPosition"), &mut self.anchored_position);
        ar.vector2(&p("sizeDelta"), &mut self.size_delta);
        ar.float(&p("rotation"), &mut self.rotation);
        ar.vector2(&p("scale"), &mut self.scale);
    }
    fn can_disable(&self) -> bool {
        false
    }
}

#[derive(Clone, Debug)]
pub struct UIImage {
    /// Texture asset reference, empty = solid colour.
    pub sprite: String,
    pub color: Color,
    pub raycast_target: bool,
    /// [`UIImage::SIMPLE`], [`UIImage::SLICED`], [`UIImage::TILED`] or [`UIImage::FILLED`] (Unity's `Image.Type`).
    pub image_type: i32,
    /// Sliced and tiled: draw the middle part (off = only the frame).
    pub fill_center: bool,
    /// Sliced and tiled: sprite pixels per canvas unit (2 = borders and tiles half as large).
    pub pixels_per_unit_multiplier: f32,
    /// Horizontal fill 0..1 (simple and filled images).
    pub fill_amount: f32,
}

impl UIImage {
    pub const SIMPLE: i32 = 0;
    /// 9-slice: the corners keep their size, the edges stretch along one axis, the middle along both.
    pub const SLICED: i32 = 1;
    /// Like sliced, but the edges and the middle repeat at the sprite's size instead of stretching.
    pub const TILED: i32 = 2;
    pub const FILLED: i32 = 3;
}

impl Default for UIImage {
    fn default() -> Self {
        Self {
            sprite: String::new(),
            color: Color::rgba(1.0, 1.0, 1.0, 1.0),
            raycast_target: true,
            image_type: Self::SIMPLE,
            fill_center: true,
            pixels_per_unit_multiplier: 1.0,
            fill_amount: 1.0,
        }
    }
}

impl Component for UIImage {
    fn type_name(&self) -> &'static str {
        "UIImage"
    }
    fn describe(&mut self, ar: &mut dyn Archive) {
        ar.asset_ref(&p_asset("sprite", "Texture"), &mut self.sprite);
        ar.colour(&p("color"), &mut self.color);
        ar.bool(&p("raycastTarget"), &mut self.raycast_target);
        ar.choice(&p("type"), &mut self.image_type, &["Simple", "Sliced", "Tiled", "Filled"]);
        ar.bool(&p("fillCenter"), &mut self.fill_center);
        ar.float(&p_range("pixelsPerUnitMultiplier", 0.01, 100.0), &mut self.pixels_per_unit_multiplier);
        ar.float(&p_range("fillAmount", 0.0, 1.0), &mut self.fill_amount);
    }
}

/// C++ `TextAlign`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(i32)]
pub enum TextAlign {
    UpperLeft = 0,
    UpperCenter,
    UpperRight,
    MiddleLeft,
    MiddleCenter,
    MiddleRight,
    LowerLeft,
    LowerCenter,
    LowerRight,
}

#[derive(Clone, Debug)]
pub struct UIText {
    pub text: String,
    /// Font asset reference, empty = default font.
    pub font: String,
    /// Canvas units.
    pub font_size: f32,
    pub color: Color,
    /// [`TextAlign`] as an int.
    pub alignment: i32,
    pub wrap: bool,
    pub raycast_target: bool,
}

impl Default for UIText {
    fn default() -> Self {
        Self {
            text: "New Text".to_owned(),
            font: String::new(),
            font_size: 24.0,
            color: Color::rgba(1.0, 1.0, 1.0, 1.0),
            alignment: TextAlign::UpperLeft as i32,
            wrap: true,
            raycast_target: false,
        }
    }
}

impl Component for UIText {
    fn type_name(&self) -> &'static str {
        "UIText"
    }
    fn describe(&mut self, ar: &mut dyn Archive) {
        const ALIGN: &[&str] = &[
            "UpperLeft",
            "UpperCenter",
            "UpperRight",
            "MiddleLeft",
            "MiddleCenter",
            "MiddleRight",
            "LowerLeft",
            "LowerCenter",
            "LowerRight",
        ];
        ar.text(&p("text"), &mut self.text);
        ar.asset_ref(&p_asset("font", "Font"), &mut self.font);
        ar.float(&p("fontSize"), &mut self.font_size);
        ar.colour(&p("color"), &mut self.color);
        ar.choice(&p("alignment"), &mut self.alignment, ALIGN);
        ar.bool(&p("wrap"), &mut self.wrap);
        ar.bool(&p("raycastTarget"), &mut self.raycast_target);
    }
}

#[derive(Clone, Debug)]
pub struct UIButton {
    pub interactable: bool,
    pub normal_color: Color,
    pub hover_color: Color,
    pub pressed_color: Color,
    pub disabled_color: Color,
}

impl Default for UIButton {
    fn default() -> Self {
        Self {
            interactable: true,
            normal_color: Color::rgba(1.0, 1.0, 1.0, 1.0),
            hover_color: Color::rgba(0.85, 0.85, 0.85, 1.0),
            pressed_color: Color::rgba(0.65, 0.65, 0.65, 1.0),
            disabled_color: Color::rgba(0.5, 0.5, 0.5, 0.6),
        }
    }
}

impl Component for UIButton {
    fn type_name(&self) -> &'static str {
        "UIButton"
    }
    fn describe(&mut self, ar: &mut dyn Archive) {
        ar.bool(&p("interactable"), &mut self.interactable);
        ar.colour(&p("normalColor"), &mut self.normal_color);
        ar.colour(&p("hoverColor"), &mut self.hover_color);
        ar.colour(&p("pressedColor"), &mut self.pressed_color);
        ar.colour(&p("disabledColor"), &mut self.disabled_color);
    }
}

#[derive(Clone, Debug)]
pub struct UIToggle {
    pub is_on: bool,
    pub interactable: bool,
    pub background_color: Color,
    pub check_color: Color,
}

impl Default for UIToggle {
    fn default() -> Self {
        Self {
            is_on: true,
            interactable: true,
            background_color: Color::rgba(0.25, 0.27, 0.32, 1.0),
            check_color: Color::rgba(0.35, 0.7, 1.0, 1.0),
        }
    }
}

impl Component for UIToggle {
    fn type_name(&self) -> &'static str {
        "UIToggle"
    }
    fn describe(&mut self, ar: &mut dyn Archive) {
        ar.bool(&p("isOn"), &mut self.is_on);
        ar.bool(&p("interactable"), &mut self.interactable);
        ar.colour(&p("backgroundColor"), &mut self.background_color);
        ar.colour(&p("checkColor"), &mut self.check_color);
    }
}

#[derive(Clone, Debug)]
pub struct UISlider {
    pub value: f32,
    pub min_value: f32,
    pub max_value: f32,
    pub whole_numbers: bool,
    pub interactable: bool,
    pub background_color: Color,
    pub fill_color: Color,
    pub handle_color: Color,
}

impl Default for UISlider {
    fn default() -> Self {
        Self {
            value: 0.5,
            min_value: 0.0,
            max_value: 1.0,
            whole_numbers: false,
            interactable: true,
            background_color: Color::rgba(0.2, 0.22, 0.27, 1.0),
            fill_color: Color::rgba(0.35, 0.7, 1.0, 1.0),
            handle_color: Color::rgba(0.95, 0.95, 0.97, 1.0),
        }
    }
}

impl Component for UISlider {
    fn type_name(&self) -> &'static str {
        "UISlider"
    }
    fn describe(&mut self, ar: &mut dyn Archive) {
        ar.float(&p("value"), &mut self.value);
        ar.float(&p("minValue"), &mut self.min_value);
        ar.float(&p("maxValue"), &mut self.max_value);
        ar.bool(&p("wholeNumbers"), &mut self.whole_numbers);
        ar.bool(&p("interactable"), &mut self.interactable);
        ar.colour(&p("backgroundColor"), &mut self.background_color);
        ar.colour(&p("fillColor"), &mut self.fill_color);
        ar.colour(&p("handleColor"), &mut self.handle_color);
    }
}

/// C++ `RegisterUIComponents()`.
pub(crate) fn register_ui_components() {
    ComponentRegistry::register_type::<Canvas>("Canvas", true);
    // Added through the UI menu / by Canvas children.
    ComponentRegistry::register_type::<RectTransform>("RectTransform", false);
    ComponentRegistry::register_type::<UIImage>("UIImage", true);
    ComponentRegistry::register_type::<UIText>("UIText", true);
    ComponentRegistry::register_type::<UIButton>("UIButton", true);
    ComponentRegistry::register_type::<UIToggle>("UIToggle", true);
    ComponentRegistry::register_type::<UISlider>("UISlider", true);
}
