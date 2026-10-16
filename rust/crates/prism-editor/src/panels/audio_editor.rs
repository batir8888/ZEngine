//! Audio assets in the Inspector (C++ `AudioEditor.cpp`, 187 lines): the Audio Mixer inspector (groups, effects,
//! snapshots) and the Audio Clip import settings (`prism_audio::audio_import_settings` / `load_mixer` ...).
//!
//! STUB. To port: `DrawAudioMixerInspector`, `DrawAudioClipInspector`; C++ members `mixerPath_`, `mixerEdit_`,
//! `audioSettingsPath_`, `audioSettings_`, `audioSettingsApplied_`.

use crate::app::EditorApp;

#[derive(Default)]
pub struct State {}

/// Entry points other modules call (Inspector).
impl EditorApp {
    /// The inspector of an Audio Mixer asset (immediate-mode items).
    pub fn draw_audio_mixer_inspector(&mut self, _path: &str) {}

    /// The import settings of an audio clip (immediate-mode items).
    pub fn draw_audio_clip_inspector(&mut self, _path: &str) {}
}
