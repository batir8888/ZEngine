//! UI Toolkit in games (C++ UIDocument.h): the UIDocument component shows a UXML document (with USS) on screen,
//! scaled like Unity's PanelSettings. Its system (`zengine_ui::UiDocumentSystem`) draws it over the scene and
//! drives it with mouse and keyboard.

use zengine_math::Vec2;

use crate::{Archive, Component, ComponentRegistry, p, p_asset, p_range};

#[derive(Clone, Debug)]
pub struct UIDocument {
    /// .uxml
    pub source_asset: String,
    /// Optional extra .uss.
    pub style_sheet: String,
    /// Higher draws on top and gets input first.
    pub sorting_order: i32,
    /// 0 constant pixel size, 1 scale with screen size.
    pub scale_mode: i32,
    /// Constant pixel size.
    pub scale_factor: f32,
    pub reference_resolution: Vec2,
    /// 0 width, 1 height.
    pub match_: f32,
    /// 0 runtime (light), 1 dark.
    pub theme: i32,
}

impl Default for UIDocument {
    fn default() -> Self {
        Self {
            source_asset: String::new(),
            style_sheet: String::new(),
            sorting_order: 0,
            scale_mode: 1,
            scale_factor: 1.0,
            reference_resolution: Vec2::new(1920.0, 1080.0),
            match_: 0.5,
            theme: 0,
        }
    }
}

impl Component for UIDocument {
    fn type_name(&self) -> &'static str {
        "UIDocument"
    }
    fn describe(&mut self, ar: &mut dyn Archive) {
        ar.asset_ref(&p_asset("sourceAsset", "VisualTreeAsset"), &mut self.source_asset);
        ar.asset_ref(&p_asset("styleSheet", "StyleSheet"), &mut self.style_sheet);
        ar.int(&p("sortingOrder"), &mut self.sorting_order);
        const MODES: &[&str] = &["Constant Pixel Size", "Scale With Screen Size"];
        ar.choice(&p("scaleMode"), &mut self.scale_mode, MODES);
        ar.float(&p("scaleFactor"), &mut self.scale_factor);
        ar.vector2(&p("referenceResolution"), &mut self.reference_resolution);
        ar.float(&p_range("match", 0.0, 1.0), &mut self.match_);
        const THEMES: &[&str] = &["Runtime", "Dark"];
        ar.choice(&p("theme"), &mut self.theme, THEMES);
    }
}

/// C++ `RegisterUIDocumentComponents()`.
pub(crate) fn register_uidocument_components() {
    ComponentRegistry::register_type::<UIDocument>("UIDocument", true);
}
