//! ZEngine UI: canvas UI components (UI.h), the UI Toolkit (UXML/USS, controls), UIDocument and fonts.

#![cfg_attr(not(test), deny(clippy::unwrap_used))]

pub mod canvas;
pub mod font;
pub mod uidocument;
pub mod uitk;

pub use canvas::{UiEvent, UiEventKind, UiInput, UiSystem};
pub use font::{FontAtlas, FontLibrary, GlyphInfo, TextMetrics, next_codepoint};
pub use uidocument::{
    UiDocumentSystem, clear_asset_fonts, document_root, install_asset_font_resolver, resolve_asset_fonts,
};
