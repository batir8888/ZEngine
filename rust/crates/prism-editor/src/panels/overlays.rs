//! Scene view overlays: their list, persistence and menus (C++ `Overlays.cpp`, 107 lines; the elements are in
//! `overlays_uitk`).
//!
//! STUB. To port: `EnsureOverlays`, `LoadOverlays`, `SaveOverlays`, `DrawOverlayMenu`, `OverlayContextItems`; C++
//! members `overlays_` (OverlayState list), `overlaysGen_`, `overlayDragging_`, `camSpeed_`. Automation:
//! `"overlay:<id>|<dock 0-4>"`.

use crate::app::EditorApp;

#[derive(Default)]
pub struct State {}

impl EditorApp {
    pub fn load_overlays(&mut self) {}

    pub fn overlay_test_command(&mut self, _c: &str) -> bool {
        false
    }
}
