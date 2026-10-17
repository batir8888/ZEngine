//! Audio assets in the asset database: import settings of clips and mixer assets. Port of the AssetDatabase
//! functions GetAudioImportSettings / SetAudioImportSettings / LoadMixer / SaveMixer / CreateMixerAsset.

use zengine_assets::{AssetDatabase, AssetType};
use zengine_core::{Json, files};

use crate::mixer::{AudioImportSettings, AudioMixerAsset, AudioMixerGroup, AudioSnapshot};

fn pretty(j: &Json) -> String {
    serde_json::to_string_pretty(j).unwrap_or_default() + "\n"
}

/// Import settings of an audio clip (defaults when its .meta has none).
pub fn audio_import_settings(db: &AssetDatabase, path: &str) -> AudioImportSettings {
    db.importer_settings(path).map(|j| AudioImportSettings::from_json(&j)).unwrap_or_default()
}

/// Rewrites the clip's .meta. The database version changes, so the audio system reads the settings again on the
/// next play (decoded PCM stays cached per file and channel layout).
pub fn set_audio_import_settings(db: &mut AssetDatabase, path: &str, s: &AudioImportSettings) -> bool {
    db.set_importer_settings(path, AssetType::Audio, s.to_json())
}

/// The mixer asset `r` refers to (empty when it is missing or not valid JSON).
pub fn load_mixer(db: &AssetDatabase, r: &str) -> AudioMixerAsset {
    let path = db.path_from_ref(r);
    if path.is_empty() {
        return AudioMixerAsset::default();
    }
    match files::read_text_file(db.absolute_path(&path)) {
        Ok(text) => AudioMixerAsset::from_json(&serde_json::from_str(&text).unwrap_or(Json::Null)),
        Err(_) => AudioMixerAsset::default(),
    }
}

pub fn save_mixer(db: &AssetDatabase, r: &str, mixer: &AudioMixerAsset) -> bool {
    let path = db.path_from_ref(r);
    !path.is_empty() && files::write_text_file(db.absolute_path(&path), &pretty(&mixer.to_json())).is_ok()
}

/// A new mixer with Master, Music and SFX groups and one snapshot of their values; returns its path.
pub fn create_mixer_asset(db: &mut AssetDatabase, folder: &str, name: &str) -> String {
    let rel = db.unique_path(folder, name, ".mixer");
    let mut m = AudioMixerAsset::default();
    m.groups.push(AudioMixerGroup::new("Master", ""));
    m.groups.push(AudioMixerGroup::new("Music", "Master"));
    m.groups.push(AudioMixerGroup::new("SFX", "Master"));
    m.snapshots.push(AudioSnapshot { name: "Snapshot".into(), values: m.values() });
    let _ = files::write_text_file(db.absolute_path(&rel), &pretty(&m.to_json()));
    db.refresh();
    rel
}
