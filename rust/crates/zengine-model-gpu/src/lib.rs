//! Optional renderer-backed services for the CLI and editor.
mod capture;
pub mod runtime_sheet;

/// Enable GPU capture in model checks, including checks run by recipes and reviews.
pub fn install() {
    zengine_model::profile::register_capture(capture::run);
}
