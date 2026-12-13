//! UI Toolkit (FR-UIS-02): retained-mode UI for the game and the editor (port of UIToolkit.h /
//! UIToolkitControls.h and UITKElement / UITKStyle / UITKUxml / UITKTheme / UITKControls.cpp).
//!
//! A [`Panel`] owns a tree of elements. Elements are styled by USS style sheets (CSS-like: selectors by type,
//! .class, #name and :pseudo-state, variables, transitions), laid out with flexbox (a port of the Yoga algorithm
//! the C++ engine used) and built in code or from UXML documents. Events (pointer, keyboard, focus, change)
//! trickle down and bubble up the tree. A panel paints into a backend-neutral [`DrawList`], which converts to the
//! renderer's [`zengine_assets::UiDrawData`].
//!
//! Elements are addressed by copyable handles ([`Element`], [`Handle<T>`]); see `element` for the ownership
//! rules. Typed handles carry the control API (`Handle<Toggle>::set_value`, `Handle<ListView>::set_bind_item`,
//! ...); the C++ public fields of controls are `Cell` / `RefCell` fields of the kind (`h.kind().field`).

mod collections;
mod color_picker;
mod controls;
mod element;
mod events;
mod geometry;
mod layout;
mod menu;
mod paint;
mod panel;
mod style;
mod theme;
mod util;
mod uxml;

pub use collections::{
    ListView, ScrollMode, ScrollView, Scroller, ScrollerVisibility, SelectionType, TreeRow, TreeView,
};
pub use controls::{
    BaseField, BoxElement, Button, ColorField, DropdownField, FieldData, FloatField, Foldout, GroupBox, HelpBox,
    HelpBoxType, IMGUIContainer, Image, ImguiContainer, IntegerField, Label, NumericField, ProgressBar,
    RadioButtonGroup, Slider, SliderInt, Tab, TabView, TemplateContainer, TextData, TextElement, TextField, TextInput,
    Toggle, VectorField, field_set_attribute, init_base_field,
};
pub use element::{AsAny, Element, Handle, Kind, KindRef, Owned, VisualElement, create_element};
pub use events::{BindingSource, Event, EventType, Key, PickingMode, modifiers};
pub use geometry::{Affine, Rect};
pub use layout::MeasureMode;
pub use menu::{MenuItem, close_menus, on_menu_closed, show_menu};
pub use paint::{
    DrawCommand, DrawList, DrawVertex, Glyph, Painter, TextLayout, TextLine, layout_text, measure_text,
    set_font_resolver,
};
pub use panel::{Panel, PanelInner, all_panels, element_count};
pub use style::{
    Align, ComplexSelector, ComputedStyle, Cursor, Declaration, Ease, Length, MatchedRule, Prop, SimpleSelector,
    StyleRule, StyleSheet, TextAnchor, Token, TokenType, Unit, Variables, apply_property, compute_style, matched_rules,
    parse_declarations, prop_from_name, prop_inherited, prop_name, pseudo, selector_matches, token_to_color,
    token_to_length, tokens_text,
};
pub use theme::default_theme;
pub use uxml::{
    ElementFactory, UxmlNode, VisualTreeAsset, load_style_sheet, register_element, registered_element_types,
    resolve_asset_path,
};
