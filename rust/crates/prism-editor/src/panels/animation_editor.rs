//! The Animation (dope sheet / curves, recording, preview) and Animator (state machine graph, parameters,
//! layers) windows (C++ `AnimationEditor.cpp`, 1588 lines).
//!
//! STUB. To port: `DrawAnimationWindow`, `DrawAnimatorWindow`, `UpdateAnimationPreview`, `StopAnimationPreview`,
//! `AnimationPreviewPlaying`, `OpenClipInEditor`, `OpenControllerInEditor`, `AnimationAutomation`,
//! `BuildAnimationToolbarUI`, `BuildAnimationPropertiesUI`, `AnimationStripHeight`, `BuildAnimatorToolbarUI`,
//! `BuildAnimatorParamsUI`, `BuildAnimatorDetailsUI`, `Anim()` (the `AnimEdit` state: this module's `State`);
//! C++ member `animAddProperty_`.

use prism_math::Vec2;

use crate::app::EditorApp;

#[derive(Default)]
pub struct State {}

impl EditorApp {
    pub fn draw_animation_window(&mut self) {
        self.dock_window(
            "Animation",
            Vec2::default(),
            |a| &mut a.show.animation,
            |app| app.placeholder_content("Animation"),
        );
    }

    pub fn draw_animator_window(&mut self) {
        self.dock_window(
            "Animator",
            Vec2::default(),
            |a| &mut a.show.animator,
            |app| app.placeholder_content("Animator"),
        );
    }

    /// Edit mode: the previewed clip poses the scene (and plays while previewing).
    pub fn update_animation_preview(&mut self) {}

    /// Restores the scene posed by a preview (before saving, playing, opening scenes).
    pub fn stop_animation_preview(&mut self) {}

    pub fn animation_preview_playing(&self) -> bool {
        false
    }

    pub fn open_clip_in_editor(&mut self, _path: &str) {
        self.show.animation = true;
    }

    pub fn open_controller_in_editor(&mut self, _path: &str) {
        self.show.animator = true;
    }

    /// Automation commands of the animation windows ("anim-*").
    pub fn animation_automation(&mut self, _c: &str) -> bool {
        false
    }
}
