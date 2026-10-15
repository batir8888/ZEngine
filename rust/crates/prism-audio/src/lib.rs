//! Prism Engine audio (port of Audio.h / Audio.cpp and the audio parts of the asset database): clip decoding
//! (symphonia) and caching per load type, the mixer (groups, volumes, effects, snapshots, exposed values), 3D
//! sources with rolloff, panning and Doppler, the listener, reverb zones and voice priorities. Output goes through
//! cpal; a headless mode renders without a device.

mod assets;
mod decode;
mod dsp;
mod graph;
mod mixer;
mod system;

pub use assets::{audio_import_settings, create_mixer_asset, load_mixer, save_mixer, set_audio_import_settings};
pub use decode::{Pcm, decode_file};
pub use mixer::{
    AudioEffect, AudioImportSettings, AudioMixerAsset, AudioMixerGroup, AudioSnapshot, LoadType, db_to_linear,
    linear_to_db,
};
pub use system::AudioSystem;
