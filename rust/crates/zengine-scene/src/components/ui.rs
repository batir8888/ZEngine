//! Canvas UI components (C++ UI.h): canvases, rect transforms, images, text, buttons, toggles and sliders.
//! Layout, drawing and interaction live in zengine-ui (`UiSystem`).

use zengine_core::{Json, ObjectId};
use zengine_math::{Color, Vec2};

use super::ref_id;
use crate::{Archive, Component, ComponentRegistry, p, p_asset, p_range};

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
    fn describe(&mut self, ar: &mut dyn Archive) {
        const RENDER_MODES: &[&str] = &["ScreenSpaceOverlay", "ScreenSpaceCamera", "WorldSpace"];
        const MODES: &[&str] = &["ConstantPixelSize", "ScaleWithScreenSize"];
        const MATCH_MODES: &[&str] = &["MatchWidthOrHeight", "Expand", "Shrink"];
        ar.choice(&p("renderMode"), &mut self.render_mode, RENDER_MODES);
        ar.object_ref(&p("worldCamera"), &mut self.world_camera);
        ar.float(&p("planeDistance"), &mut self.plane_distance);
        ar.text(&p("sortingLayer").sorting_layer(), &mut self.sorting_layer);
        ar.int(&p("sortOrder"), &mut self.sort_order);
        ar.choice(&p("scaleMode"), &mut self.scale_mode, MODES);
        ar.float(&p_range("scaleFactor", 0.1, 8.0), &mut self.scale_factor);
        ar.vector2(&p("referenceResolution"), &mut self.reference_resolution);
        ar.choice(&p("screenMatchMode"), &mut self.screen_match_mode, MATCH_MODES);
        ar.float(&p_range("match", 0.0, 1.0), &mut self.match_);
    }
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
        ar.bool(&p("richText"), &mut self.rich_text);
        ar.bool(&p("outlineEnabled"), &mut self.outline_enabled);
        ar.colour(&p("outlineColor"), &mut self.outline_color);
        ar.vector2(&p("outlineDistance"), &mut self.outline_distance);
        ar.bool(&p("shadowEnabled"), &mut self.shadow_enabled);
        ar.colour(&p("shadowColor"), &mut self.shadow_color);
        ar.vector2(&p("shadowDistance"), &mut self.shadow_distance);
    }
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
    fn describe(&mut self, ar: &mut dyn Archive) {
        const NAV: &[&str] = &["Automatic", "Horizontal", "Vertical", "Explicit", "None"];
        ar.bool(&p("interactable"), &mut self.interactable);
        ar.colour(&p("normalColor"), &mut self.normal_color);
        ar.colour(&p("hoverColor"), &mut self.hover_color);
        ar.colour(&p("pressedColor"), &mut self.pressed_color);
        ar.colour(&p("selectedColor"), &mut self.selected_color);
        ar.colour(&p("disabledColor"), &mut self.disabled_color);
        ar.choice(&p("navigationMode"), &mut self.navigation_mode, NAV);
        ar.object_ref(&p("selectOnUp"), &mut self.select_on_up);
        ar.object_ref(&p("selectOnDown"), &mut self.select_on_down);
        ar.object_ref(&p("selectOnLeft"), &mut self.select_on_left);
        ar.object_ref(&p("selectOnRight"), &mut self.select_on_right);
        ar.raw(&p("onClick").hidden(), &mut self.on_click);
    }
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
    fn describe(&mut self, ar: &mut dyn Archive) {
        ar.float(&p_range("alpha", 0.0, 1.0), &mut self.alpha);
        ar.bool(&p("interactable"), &mut self.interactable);
        ar.bool(&p("blocksRaycasts"), &mut self.blocks_raycasts);
        ar.bool(&p("ignoreParentGroups"), &mut self.ignore_parent_groups);
    }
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
        ar.float(&p("paddingLeft"), &mut self.padding_left);
        ar.float(&p("paddingRight"), &mut self.padding_right);
        ar.float(&p("paddingTop"), &mut self.padding_top);
        ar.float(&p("paddingBottom"), &mut self.padding_bottom);
        ar.float(&p("spacing"), &mut self.spacing);
        ar.choice(&p("childAlignment"), &mut self.child_alignment, ALIGN);
        ar.bool(&p("childControlWidth"), &mut self.child_control_width);
        ar.bool(&p("childControlHeight"), &mut self.child_control_height);
        ar.bool(&p("childForceExpandWidth"), &mut self.child_force_expand_width);
        ar.bool(&p("childForceExpandHeight"), &mut self.child_force_expand_height);
        ar.bool(&p("reverseArrangement"), &mut self.reverse_arrangement);
    }
}

#[derive(Clone, Debug, Default)]
pub struct VerticalLayoutGroup {
    pub base: LayoutGroupBase,
}

impl Component for VerticalLayoutGroup {
    fn type_name(&self) -> &'static str {
        "VerticalLayoutGroup"
    }
    fn describe(&mut self, ar: &mut dyn Archive) {
        self.base.describe(ar);
    }
}

#[derive(Clone, Debug, Default)]
pub struct HorizontalLayoutGroup {
    pub base: LayoutGroupBase,
}

impl Component for HorizontalLayoutGroup {
    fn type_name(&self) -> &'static str {
        "HorizontalLayoutGroup"
    }
    fn describe(&mut self, ar: &mut dyn Archive) {
        self.base.describe(ar);
    }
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
    fn describe(&mut self, ar: &mut dyn Archive) {
        const FIT: &[&str] = &["Unconstrained", "MinSize", "PreferredSize"];
        ar.choice(&p("horizontalFit"), &mut self.horizontal_fit, FIT);
        ar.choice(&p("verticalFit"), &mut self.vertical_fit, FIT);
    }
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
    fn describe(&mut self, ar: &mut dyn Archive) {
        ar.bool(&p("ignoreLayout"), &mut self.ignore_layout);
        ar.float(&p("minWidth"), &mut self.min_width);
        ar.float(&p("minHeight"), &mut self.min_height);
        ar.float(&p("preferredWidth"), &mut self.preferred_width);
        ar.float(&p("preferredHeight"), &mut self.preferred_height);
        ar.float(&p("flexibleWidth"), &mut self.flexible_width);
        ar.float(&p("flexibleHeight"), &mut self.flexible_height);
    }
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
    fn describe(&mut self, ar: &mut dyn Archive) {
        ar.float(&p("paddingLeft"), &mut self.padding_left);
        ar.float(&p("paddingBottom"), &mut self.padding_bottom);
        ar.float(&p("paddingRight"), &mut self.padding_right);
        ar.float(&p("paddingTop"), &mut self.padding_top);
    }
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
    fn describe(&mut self, ar: &mut dyn Archive) {
        ar.bool(&p("showMaskGraphic"), &mut self.show_mask_graphic);
    }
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
    fn describe(&mut self, ar: &mut dyn Archive) {
        const MOVE: &[&str] = &["Unrestricted", "Elastic", "Clamped"];
        ar.object_ref(&p("content"), &mut self.content);
        ar.object_ref(&p("viewport"), &mut self.viewport);
        ar.bool(&p("horizontal"), &mut self.horizontal);
        ar.bool(&p("vertical"), &mut self.vertical);
        ar.choice(&p("movementType"), &mut self.movement_type, MOVE);
        ar.float(&p_range("elasticity", 0.0, 1.0), &mut self.elasticity);
        ar.float(&p("scrollSensitivity"), &mut self.scroll_sensitivity);
        ar.vector2(&p("normalizedPosition"), &mut self.normalized_position);
    }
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
    fn describe(&mut self, ar: &mut dyn Archive) {
        ar.colour(&p("effectColor"), &mut self.effect_color);
        ar.vector2(&p("effectDistance"), &mut self.effect_distance);
    }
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
    fn describe(&mut self, ar: &mut dyn Archive) {
        ar.colour(&p("effectColor"), &mut self.effect_color);
        ar.vector2(&p("effectDistance"), &mut self.effect_distance);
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
