//! Canvas UI components (C++ UI.h): canvases, rect transforms, images, text, buttons, toggles and sliders.
//! Layout, drawing and interaction live in zengine-ui (`UiSystem`).

use zengine_core::{Json, ObjectId};
use zengine_math::{Color, Vec2};

use super::ref_id;
use crate::{Component, ComponentRegistry, describe_fields, p, p_asset, p_range};

/// C++ `CanvasScaleMode`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(i32)]
pub enum CanvasScaleMode {
    ConstantPixelSize = 0,
    ScaleWithScreenSize = 1,
}

/// How a [`Canvas`] is projected and rendered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(i32)]
pub enum CanvasRenderMode {
    ScreenSpaceOverlay = 0,
    ScreenSpaceCamera = 1,
    WorldSpace = 2,
}

/// How `ScaleWithScreenSize` fits the reference resolution to the screen aspect ratio.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(i32)]
pub enum CanvasScreenMatchMode {
    MatchWidthOrHeight = 0,
    Expand = 1,
    Shrink = 2,
}

#[derive(Clone, Debug)]
pub struct Canvas {
    pub render_mode: i32,
    /// Camera GameObject used when `render_mode == ScreenSpaceCamera` or `WorldSpace` (0 = main camera).
    pub world_camera: ObjectId,
    /// Distance in front of `world_camera` for `ScreenSpaceCamera`.
    pub plane_distance: f32,
    pub sorting_layer: String,
    pub sort_order: i32,
    /// [`CanvasScaleMode`] as an int.
    pub scale_mode: i32,
    pub scale_factor: f32,
    pub reference_resolution: Vec2,
    /// [`CanvasScreenMatchMode`] as an int.
    pub screen_match_mode: i32,
    /// 0 = match width, 1 = match height (used when `screen_match_mode == MatchWidthOrHeight`).
    pub match_: f32,
}

impl Default for Canvas {
    fn default() -> Self {
        Self {
            render_mode: CanvasRenderMode::ScreenSpaceOverlay as i32,
            world_camera: 0,
            plane_distance: 100.0,
            sorting_layer: "Default".to_owned(),
            sort_order: 0,
            scale_mode: CanvasScaleMode::ConstantPixelSize as i32,
            scale_factor: 1.0,
            reference_resolution: Vec2::new(1920.0, 1080.0),
            screen_match_mode: CanvasScreenMatchMode::MatchWidthOrHeight as i32,
            match_: 0.5,
        }
    }
}

impl Component for Canvas {
    fn type_name(&self) -> &'static str {
        "Canvas"
    }
    describe_fields!(self, ar => {
        const RENDER_MODES: &[&str] = &["ScreenSpaceOverlay", "ScreenSpaceCamera", "WorldSpace"];
        const MODES: &[&str] = &["ConstantPixelSize", "ScaleWithScreenSize"];
        const MATCH_MODES: &[&str] = &["MatchWidthOrHeight", "Expand", "Shrink"];
        choice(p("renderMode"), self.render_mode, RENDER_MODES);
        object_ref(p("worldCamera"), self.world_camera);
        float(p("planeDistance"), self.plane_distance);
        text(p("sortingLayer").sorting_layer(), self.sorting_layer);
        int(p("sortOrder"), self.sort_order);
        choice(p("scaleMode"), self.scale_mode, MODES);
        float(p_range("scaleFactor", 0.1, 8.0), self.scale_factor);
        vector2(p("referenceResolution"), self.reference_resolution);
        choice(p("screenMatchMode"), self.screen_match_mode, MATCH_MODES);
        float(p_range("match", 0.0, 1.0), self.match_);
    });
    fn remap_object_refs(&mut self, map: &dyn Fn(ObjectId) -> ObjectId) {
        self.world_camera = map(self.world_camera);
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
    describe_fields!(self, ar => {
        vector2(p("anchorMin"), self.anchor_min);
        vector2(p("anchorMax"), self.anchor_max);
        vector2(p("pivot"), self.pivot);
        vector2(p("anchoredPosition"), self.anchored_position);
        vector2(p("sizeDelta"), self.size_delta);
        float(p("rotation"), self.rotation);
        vector2(p("scale"), self.scale);
    });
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
    describe_fields!(self, ar => {
        asset_ref(p_asset("sprite", "Texture"), self.sprite);
        colour(p("color"), self.color);
        bool(p("raycastTarget"), self.raycast_target);
        choice(p("type"), self.image_type, &["Simple", "Sliced", "Tiled", "Filled"]);
        bool(p("fillCenter"), self.fill_center);
        float(p_range("pixelsPerUnitMultiplier", 0.01, 100.0), self.pixels_per_unit_multiplier);
        float(p_range("fillAmount", 0.0, 1.0), self.fill_amount);
    });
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
    /// Enables Unity-style rich text tags (`<b>`, `<i>`, `<color=...>`, `<size=...>`, `<sprite=...>`).
    pub rich_text: bool,
    pub outline_enabled: bool,
    pub outline_color: Color,
    pub outline_distance: Vec2,
    pub shadow_enabled: bool,
    pub shadow_color: Color,
    pub shadow_distance: Vec2,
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
            rich_text: true,
            outline_enabled: false,
            outline_color: Color::rgba(0.0, 0.0, 0.0, 0.8),
            outline_distance: Vec2::new(1.0, 1.0),
            shadow_enabled: false,
            shadow_color: Color::rgba(0.0, 0.0, 0.0, 0.5),
            shadow_distance: Vec2::new(1.0, -1.0),
        }
    }
}

impl Component for UIText {
    fn type_name(&self) -> &'static str {
        "UIText"
    }
    describe_fields!(self, ar => {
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
        text(p("text"), self.text);
        asset_ref(p_asset("font", "Font"), self.font);
        float(p("fontSize"), self.font_size);
        colour(p("color"), self.color);
        choice(p("alignment"), self.alignment, ALIGN);
        bool(p("wrap"), self.wrap);
        bool(p("raycastTarget"), self.raycast_target);
        bool(p("richText"), self.rich_text);
        bool(p("outlineEnabled"), self.outline_enabled);
        colour(p("outlineColor"), self.outline_color);
        vector2(p("outlineDistance"), self.outline_distance);
        bool(p("shadowEnabled"), self.shadow_enabled);
        colour(p("shadowColor"), self.shadow_color);
        vector2(p("shadowDistance"), self.shadow_distance);
    });
}

/// UI focus navigation mode for selectable controls.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(i32)]
pub enum UINavigationMode {
    Automatic = 0,
    Horizontal = 1,
    Vertical = 2,
    Explicit = 3,
    None = 4,
}

#[derive(Clone, Debug)]
pub struct UIButton {
    pub interactable: bool,
    pub normal_color: Color,
    pub hover_color: Color,
    pub pressed_color: Color,
    pub selected_color: Color,
    pub disabled_color: Color,
    /// [`UINavigationMode`] as an int.
    pub navigation_mode: i32,
    pub select_on_up: ObjectId,
    pub select_on_down: ObjectId,
    pub select_on_left: ObjectId,
    pub select_on_right: ObjectId,
    /// Serialized persistent click handlers: JSON array of
    /// `{"target": {"$ref": goId}, "method": "MethodName", "arg"?: int|bool|float|string, "argType"?: "int"|"bool"|"float"|"string"}`.
    pub on_click: Json,
}

impl Default for UIButton {
    fn default() -> Self {
        Self {
            interactable: true,
            normal_color: Color::rgba(1.0, 1.0, 1.0, 1.0),
            hover_color: Color::rgba(0.85, 0.85, 0.85, 1.0),
            pressed_color: Color::rgba(0.65, 0.65, 0.65, 1.0),
            selected_color: Color::rgba(0.92, 0.96, 1.0, 1.0),
            disabled_color: Color::rgba(0.5, 0.5, 0.5, 0.6),
            navigation_mode: UINavigationMode::Automatic as i32,
            select_on_up: 0,
            select_on_down: 0,
            select_on_left: 0,
            select_on_right: 0,
            on_click: Json::Array(Vec::new()),
        }
    }
}

impl Component for UIButton {
    fn type_name(&self) -> &'static str {
        "UIButton"
    }
    describe_fields!(self, ar => {
        const NAV: &[&str] = &["Automatic", "Horizontal", "Vertical", "Explicit", "None"];
        bool(p("interactable"), self.interactable);
        colour(p("normalColor"), self.normal_color);
        colour(p("hoverColor"), self.hover_color);
        colour(p("pressedColor"), self.pressed_color);
        colour(p("selectedColor"), self.selected_color);
        colour(p("disabledColor"), self.disabled_color);
        choice(p("navigationMode"), self.navigation_mode, NAV);
        object_ref(p("selectOnUp"), self.select_on_up);
        object_ref(p("selectOnDown"), self.select_on_down);
        object_ref(p("selectOnLeft"), self.select_on_left);
        object_ref(p("selectOnRight"), self.select_on_right);
        raw(p("onClick").hidden(), self.on_click);
    });
    fn remap_object_refs(&mut self, map: &dyn Fn(ObjectId) -> ObjectId) {
        self.select_on_up = map(self.select_on_up);
        self.select_on_down = map(self.select_on_down);
        self.select_on_left = map(self.select_on_left);
        self.select_on_right = map(self.select_on_right);
        if let Some(arr) = self.on_click.as_array_mut() {
            for entry in arr {
                if let Some(target) = entry.get_mut("target") {
                    if let Some(id) = ref_id(target) {
                        target["$ref"] = Json::from(map(id));
                    } else if let Some(id) = target.as_u64() {
                        *target = Json::from(map(id as ObjectId));
                    }
                }
            }
        }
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
    describe_fields!(self, ar => {
        bool(p("isOn"), self.is_on);
        bool(p("interactable"), self.interactable);
        colour(p("backgroundColor"), self.background_color);
        colour(p("checkColor"), self.check_color);
    });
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
    describe_fields!(self, ar => {
        float(p("value"), self.value);
        float(p("minValue"), self.min_value);
        float(p("maxValue"), self.max_value);
        bool(p("wholeNumbers"), self.whole_numbers);
        bool(p("interactable"), self.interactable);
        colour(p("backgroundColor"), self.background_color);
        colour(p("fillColor"), self.fill_color);
        colour(p("handleColor"), self.handle_color);
    });
}

/// Controls alpha, interactability and raycast blocking for an entire UI subtree.
#[derive(Clone, Debug)]
pub struct CanvasGroup {
    pub alpha: f32,
    pub interactable: bool,
    pub blocks_raycasts: bool,
    pub ignore_parent_groups: bool,
}

impl Default for CanvasGroup {
    fn default() -> Self {
        Self { alpha: 1.0, interactable: true, blocks_raycasts: true, ignore_parent_groups: false }
    }
}

impl Component for CanvasGroup {
    fn type_name(&self) -> &'static str {
        "CanvasGroup"
    }
    describe_fields!(self, ar => {
        float(p_range("alpha", 0.0, 1.0), self.alpha);
        bool(p("interactable"), self.interactable);
        bool(p("blocksRaycasts"), self.blocks_raycasts);
        bool(p("ignoreParentGroups"), self.ignore_parent_groups);
    });
}

/// Shared properties for [`VerticalLayoutGroup`] and [`HorizontalLayoutGroup`].
#[derive(Clone, Debug)]
pub struct LayoutGroupBase {
    pub padding_left: f32,
    pub padding_right: f32,
    pub padding_top: f32,
    pub padding_bottom: f32,
    pub spacing: f32,
    /// [`TextAlign`] as an int.
    pub child_alignment: i32,
    pub child_control_width: bool,
    pub child_control_height: bool,
    pub child_force_expand_width: bool,
    pub child_force_expand_height: bool,
    pub reverse_arrangement: bool,
}

impl Default for LayoutGroupBase {
    fn default() -> Self {
        Self {
            padding_left: 0.0,
            padding_right: 0.0,
            padding_top: 0.0,
            padding_bottom: 0.0,
            spacing: 0.0,
            child_alignment: TextAlign::UpperLeft as i32,
            child_control_width: true,
            child_control_height: true,
            child_force_expand_width: true,
            child_force_expand_height: true,
            reverse_arrangement: false,
        }
    }
}

impl LayoutGroupBase {
    describe_fields!(self, ar => {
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
        float(p("paddingLeft"), self.padding_left);
        float(p("paddingRight"), self.padding_right);
        float(p("paddingTop"), self.padding_top);
        float(p("paddingBottom"), self.padding_bottom);
        float(p("spacing"), self.spacing);
        choice(p("childAlignment"), self.child_alignment, ALIGN);
        bool(p("childControlWidth"), self.child_control_width);
        bool(p("childControlHeight"), self.child_control_height);
        bool(p("childForceExpandWidth"), self.child_force_expand_width);
        bool(p("childForceExpandHeight"), self.child_force_expand_height);
        bool(p("reverseArrangement"), self.reverse_arrangement);
    });
}

#[derive(Clone, Debug, Default)]
pub struct VerticalLayoutGroup {
    pub base: LayoutGroupBase,
}

impl Component for VerticalLayoutGroup {
    fn type_name(&self) -> &'static str {
        "VerticalLayoutGroup"
    }
    describe_fields!(self, ar => {
        nested(self.base);
    });
}

#[derive(Clone, Debug, Default)]
pub struct HorizontalLayoutGroup {
    pub base: LayoutGroupBase,
}

impl Component for HorizontalLayoutGroup {
    fn type_name(&self) -> &'static str {
        "HorizontalLayoutGroup"
    }
    describe_fields!(self, ar => {
        nested(self.base);
    });
}

/// Fit mode for [`ContentSizeFitter`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(i32)]
pub enum FitMode {
    Unconstrained = 0,
    MinSize = 1,
    PreferredSize = 2,
}

#[derive(Clone, Debug, Default)]
pub struct ContentSizeFitter {
    /// [`FitMode`] as an int.
    pub horizontal_fit: i32,
    /// [`FitMode`] as an int.
    pub vertical_fit: i32,
}

impl Component for ContentSizeFitter {
    fn type_name(&self) -> &'static str {
        "ContentSizeFitter"
    }
    describe_fields!(self, ar => {
        const FIT: &[&str] = &["Unconstrained", "MinSize", "PreferredSize"];
        choice(p("horizontalFit"), self.horizontal_fit, FIT);
        choice(p("verticalFit"), self.vertical_fit, FIT);
    });
}

/// Explicit sizing hints for layout groups and [`ContentSizeFitter`]. Negative values mean "unset".
#[derive(Clone, Debug)]
pub struct LayoutElement {
    pub ignore_layout: bool,
    pub min_width: f32,
    pub min_height: f32,
    pub preferred_width: f32,
    pub preferred_height: f32,
    pub flexible_width: f32,
    pub flexible_height: f32,
}

impl Default for LayoutElement {
    fn default() -> Self {
        Self {
            ignore_layout: false,
            min_width: -1.0,
            min_height: -1.0,
            preferred_width: -1.0,
            preferred_height: -1.0,
            flexible_width: -1.0,
            flexible_height: -1.0,
        }
    }
}

impl Component for LayoutElement {
    fn type_name(&self) -> &'static str {
        "LayoutElement"
    }
    describe_fields!(self, ar => {
        bool(p("ignoreLayout"), self.ignore_layout);
        float(p("minWidth"), self.min_width);
        float(p("minHeight"), self.min_height);
        float(p("preferredWidth"), self.preferred_width);
        float(p("preferredHeight"), self.preferred_height);
        float(p("flexibleWidth"), self.flexible_width);
        float(p("flexibleHeight"), self.flexible_height);
    });
}

/// Clips all descendant UI elements to this element's rectangle (minus optional padding).
#[derive(Clone, Debug, Default)]
pub struct RectMask2D {
    pub padding_left: f32,
    pub padding_bottom: f32,
    pub padding_right: f32,
    pub padding_top: f32,
}

impl Component for RectMask2D {
    fn type_name(&self) -> &'static str {
        "RectMask2D"
    }
    describe_fields!(self, ar => {
        float(p("paddingLeft"), self.padding_left);
        float(p("paddingBottom"), self.padding_bottom);
        float(p("paddingRight"), self.padding_right);
        float(p("paddingTop"), self.padding_top);
    });
}

/// Clips descendant UI elements to this element's graphic shape/rect and optionally hides the mask graphic itself.
#[derive(Clone, Debug)]
pub struct Mask {
    pub show_mask_graphic: bool,
}

impl Default for Mask {
    fn default() -> Self {
        Self { show_mask_graphic: true }
    }
}

impl Component for Mask {
    fn type_name(&self) -> &'static str {
        "Mask"
    }
    describe_fields!(self, ar => {
        bool(p("showMaskGraphic"), self.show_mask_graphic);
    });
}

/// Movement mode for [`ScrollRect`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(i32)]
pub enum ScrollMovementType {
    Unrestricted = 0,
    Elastic = 1,
    Clamped = 2,
}

/// Scrollable viewport moving a `content` [`RectTransform`] via mouse wheel or drag.
#[derive(Clone, Debug)]
pub struct ScrollRect {
    pub content: ObjectId,
    /// Viewport RectTransform (0 = this GameObject).
    pub viewport: ObjectId,
    pub horizontal: bool,
    pub vertical: bool,
    /// [`ScrollMovementType`] as an int.
    pub movement_type: i32,
    pub elasticity: f32,
    pub scroll_sensitivity: f32,
    /// Normalized scroll position in `[0..1]` (`x`: 0 = left, 1 = right; `y`: 0 = bottom, 1 = top).
    pub normalized_position: Vec2,
}

impl Default for ScrollRect {
    fn default() -> Self {
        Self {
            content: 0,
            viewport: 0,
            horizontal: true,
            vertical: true,
            movement_type: ScrollMovementType::Clamped as i32,
            elasticity: 0.1,
            scroll_sensitivity: 25.0,
            normalized_position: Vec2::new(0.0, 1.0),
        }
    }
}

impl Component for ScrollRect {
    fn type_name(&self) -> &'static str {
        "ScrollRect"
    }
    describe_fields!(self, ar => {
        const MOVE: &[&str] = &["Unrestricted", "Elastic", "Clamped"];
        object_ref(p("content"), self.content);
        object_ref(p("viewport"), self.viewport);
        bool(p("horizontal"), self.horizontal);
        bool(p("vertical"), self.vertical);
        choice(p("movementType"), self.movement_type, MOVE);
        float(p_range("elasticity", 0.0, 1.0), self.elasticity);
        float(p("scrollSensitivity"), self.scroll_sensitivity);
        vector2(p("normalizedPosition"), self.normalized_position);
    });
    fn remap_object_refs(&mut self, map: &dyn Fn(ObjectId) -> ObjectId) {
        self.content = map(self.content);
        self.viewport = map(self.viewport);
    }
}

/// Outline effect component for [`UIText`] (alternative to `UIText.outline_enabled`).
#[derive(Clone, Debug)]
pub struct UIOutline {
    pub effect_color: Color,
    pub effect_distance: Vec2,
}

impl Default for UIOutline {
    fn default() -> Self {
        Self { effect_color: Color::rgba(0.0, 0.0, 0.0, 0.8), effect_distance: Vec2::new(1.0, 1.0) }
    }
}

impl Component for UIOutline {
    fn type_name(&self) -> &'static str {
        "UIOutline"
    }
    describe_fields!(self, ar => {
        colour(p("effectColor"), self.effect_color);
        vector2(p("effectDistance"), self.effect_distance);
    });
}

/// Drop shadow effect component for [`UIText`] (alternative to `UIText.shadow_enabled`).
#[derive(Clone, Debug)]
pub struct UIShadow {
    pub effect_color: Color,
    pub effect_distance: Vec2,
}

impl Default for UIShadow {
    fn default() -> Self {
        Self { effect_color: Color::rgba(0.0, 0.0, 0.0, 0.5), effect_distance: Vec2::new(1.0, -1.0) }
    }
}

impl Component for UIShadow {
    fn type_name(&self) -> &'static str {
        "UIShadow"
    }
    describe_fields!(self, ar => {
        colour(p("effectColor"), self.effect_color);
        vector2(p("effectDistance"), self.effect_distance);
    });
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
    ComponentRegistry::register_type::<CanvasGroup>("CanvasGroup", true);
    ComponentRegistry::register_type::<VerticalLayoutGroup>("VerticalLayoutGroup", true);
    ComponentRegistry::register_type::<HorizontalLayoutGroup>("HorizontalLayoutGroup", true);
    ComponentRegistry::register_type::<ContentSizeFitter>("ContentSizeFitter", true);
    ComponentRegistry::register_type::<LayoutElement>("LayoutElement", true);
    ComponentRegistry::register_type::<RectMask2D>("RectMask2D", true);
    ComponentRegistry::register_type::<Mask>("Mask", true);
    ComponentRegistry::register_type::<ScrollRect>("ScrollRect", true);
    ComponentRegistry::register_type::<UIOutline>("UIOutline", true);
    ComponentRegistry::register_type::<UIShadow>("UIShadow", true);
}
