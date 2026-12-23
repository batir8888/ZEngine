//! Audio smoke test (port of tests/smoke_audio.cpp): renders the mixer graph without a device and measures the
//! output (FR-AUD-01/02, FR-AST-06).

use std::path::Path;

use serde_json::json;
use zengine_assets::AssetDatabase;
use zengine_audio::{
    AudioEffect, AudioImportSettings, AudioMixerAsset, AudioMixerGroup, AudioSnapshot, AudioSystem, LoadType,
    audio_import_settings, create_mixer_asset, load_mixer, save_mixer, set_audio_import_settings,
};
use zengine_core::ObjectId;
use zengine_math::Vec3;
use zengine_scene::Scene;
use zengine_scene::components::{AudioListener, AudioReverbZone, AudioSource, register_builtin_components};

/// 16-bit PCM WAV with a sine tone (mono or stereo).
fn write_tone(p: &Path, hz: f32, seconds: f32, channels: u16, amp: f32) {
    const SR: u32 = 48000;
    let frames = (seconds * SR as f32) as usize;
    let s: Vec<i16> = (0..frames)
        .flat_map(|i| {
            let v = ((std::f32::consts::TAU * hz * i as f32 / SR as f32).sin() * amp * 32767.0) as i16;
            std::iter::repeat_n(v, channels as usize)
        })
        .collect();
    let data = (s.len() * 2) as u32;
    let mut b: Vec<u8> = Vec::new();
    b.extend(b"RIFF");
    b.extend((36 + data).to_le_bytes());
    b.extend(b"WAVEfmt ");
    b.extend(16u32.to_le_bytes());
    b.extend(1u16.to_le_bytes());
    b.extend(channels.to_le_bytes());
    b.extend(SR.to_le_bytes());
    b.extend((SR * channels as u32 * 2).to_le_bytes());
    b.extend((channels * 2).to_le_bytes());
    b.extend(16u16.to_le_bytes());
    b.extend(b"data");
    b.extend(data.to_le_bytes());
    s.iter().for_each(|x| b.extend(x.to_le_bytes()));
    std::fs::write(p, b).unwrap();
}

/// RMS of `frames` stereo frames rendered after advancing the system once.
fn render(a: &mut AudioSystem, scene: &Scene, frames: usize) -> f32 {
    a.update(scene);
    let mut buf = vec![0.0f32; frames * 2];
    let n = a.read_frames(&mut buf);
    if n == 0 {
        return 0.0;
    }
    let sum: f64 = buf[..n * 2].iter().map(|&x| x as f64 * x as f64).sum();
    (sum / (n * 2) as f64).sqrt() as f32
}

fn src_mut(scene: &mut Scene, id: ObjectId) -> &mut AudioSource {
    scene.get_as_mut::<AudioSource>(id).unwrap()
}

#[test]
fn audio_smoke() {
    register_builtin_components();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir_all(root.join("Assets")).unwrap();
    let mut db = AssetDatabase::new();
    db.set_project_root(root);
    write_tone(&root.join("Assets/hi.wav"), 5000.0, 2.0, 1, 0.5);
    write_tone(&root.join("Assets/low.wav"), 220.0, 2.0, 1, 0.5);
    write_tone(&root.join("Assets/blip.wav"), 440.0, 0.05, 1, 0.5);
    write_tone(&root.join("Assets/stereo.wav"), 330.0, 1.0, 2, 0.5);
    db.refresh();
    let hi = db.ref_from_path("Assets/hi.wav");
    let low = db.ref_from_path("Assets/low.wav");
    let blip = db.ref_from_path("Assets/blip.wav");

    let mut scene = Scene::new();
    let listener = scene.create("Listener", None);
    scene.add(listener, AudioListener).unwrap();
    let go = scene.create("Source", None);
    let src = scene
        .add(go, AudioSource { clip: hi.clone(), looping: true, group: "SFX".into(), ..Default::default() })
        .unwrap();

    let mut mixer = AudioMixerAsset::default();
    mixer.groups.push(AudioMixerGroup::new("Master", ""));
    let mut sfx = AudioMixerGroup::new("SFX", "Master");
    let mut lp =
        AudioEffect { effect_type: "Lowpass".into(), params: AudioMixerAsset::default_params("Lowpass"), bypass: true };
    lp.params.insert("cutoff".into(), 300.0);
    sfx.effects.push(lp);
    mixer.groups.push(sfx);
    mixer.snapshots.push(AudioSnapshot { name: "Quiet".into(), values: [("SFX.volume".into(), -20.0)].into() });
    mixer.snapshots.push(AudioSnapshot { name: "Normal".into(), values: [("SFX.volume".into(), 0.0)].into() });
    mixer.exposed.insert("SfxCutoff".into(), "SFX.0.cutoff".into());
    // Asset JSON round trip.
    let parsed = AudioMixerAsset::from_json(&mixer.to_json());
    assert!(
        parsed.groups.len() == 2
            && parsed.groups[1].effects.len() == 1
            && parsed.snapshots.len() == 2
            && parsed.exposed.len() == 1
    );
    assert!(parsed.groups[1].effects[0].params["cutoff"] == 300.0 && parsed.groups[1].effects[0].bypass);
    assert_eq!(parsed, mixer);

    let mut audio = AudioSystem::new();
    audio.set_headless(true);
    audio.set_mixer(&mixer);
    assert!(audio.ensure_started());
    assert_eq!(audio.sample_rate(), 48000);
    assert!(audio.play(&scene, &db, src));
    render(&mut audio, &scene, 2400);
    let dry = render(&mut audio, &scene, 9600);
    println!("5 kHz tone rms: {dry:.4}");
    assert!(dry > 0.1);

    // Lowpass at 300 Hz removes most of the 5 kHz tone.
    mixer.groups[1].effects[0].bypass = false;
    audio.set_mixer(&mixer); // rebuilds the graph (voices restart)
    assert!(!audio.is_playing(src));
    assert!(audio.play(&scene, &db, src));
    render(&mut audio, &scene, 2400);
    let filtered = render(&mut audio, &scene, 9600);
    println!("lowpass 300 Hz rms: {filtered:.4}");
    assert!(filtered < dry * 0.1);
    // Exposed parameter opens the filter again.
    assert!(audio.set_mixer_value("SfxCutoff", 20000.0));
    assert_eq!(audio.get_mixer_value("SfxCutoff"), Some(20000.0));
    render(&mut audio, &scene, 2400);
    let reopened = render(&mut audio, &scene, 9600);
    assert!(reopened > dry * 0.7);
    // Snapshot: -20 dB on the group.
    assert!(audio.transition_to_snapshot("Quiet", 0.0));
    render(&mut audio, &scene, 2400);
    let quiet = render(&mut audio, &scene, 9600);
    println!("snapshot Quiet rms: {quiet:.4} (ratio {:.3})", quiet / reopened);
    assert!(quiet > reopened * 0.07 && quiet < reopened * 0.13);
    assert!(audio.transition_to_snapshot("Normal", 0.0));
    assert!(!audio.transition_to_snapshot("Nope", 1.0));
    // Runtime group volume multiplies on top.
    audio.set_group_volume("SFX", 0.5);
    render(&mut audio, &scene, 2400);
    assert!((render(&mut audio, &scene, 9600) / reopened - 0.5).abs() < 0.05);
    audio.set_group_volume("SFX", 1.0);
    audio.stop(src);

    // Echo keeps sound going after a short blip; without it the output is silent.
    let tail_energy = |audio: &mut AudioSystem, scene: &mut Scene, m: &AudioMixerAsset| {
        audio.set_mixer(m);
        let s = src_mut(scene, src);
        s.clip = blip.clone();
        s.looping = false;
        audio.play(scene, &db, src);
        render(audio, scene, 4800); // 0..100 ms: the blip
        render(audio, scene, 9600); // 100..300 ms
        render(audio, scene, 4800) // 300..400 ms: the first echo
    };
    let mut echo_mix = mixer.clone();
    echo_mix.groups[1].effects = vec![AudioEffect::new("Echo", &[("delay", 300.0), ("decay", 0.5), ("wet", 0.8)])];
    let no_tail = tail_energy(&mut audio, &mut scene, &mixer);
    let echo_tail = tail_energy(&mut audio, &mut scene, &echo_mix);
    println!("tail rms: dry {no_tail:.5}, echo {echo_tail:.5}");
    assert!(no_tail < 1e-4 && echo_tail > 0.02);
    let mut rev_mix = mixer.clone();
    rev_mix.groups[1].effects = vec![AudioEffect::new("Reverb", &[("roomSize", 0.9), ("damping", 0.3), ("wet", 0.8)])];
    let rev_tail = tail_energy(&mut audio, &mut scene, &rev_mix);
    println!("reverb tail rms: {rev_tail:.5}");
    assert!(rev_tail > 0.001);
    // Distortion raises a quiet signal (tanh soft clipping normalized to full scale).
    {
        let s = src_mut(&mut scene, src);
        s.clip = low.clone();
        s.looping = true;
        s.volume = 0.2;
    }
    let mut dist_mix = mixer.clone();
    dist_mix.groups[1].effects.clear();
    audio.set_mixer(&dist_mix);
    audio.play(&scene, &db, src);
    render(&mut audio, &scene, 2400);
    let clean = render(&mut audio, &scene, 9600);
    dist_mix.groups[1].effects = vec![AudioEffect::new("Distortion", &[("drive", 8.0), ("mix", 1.0)])];
    audio.set_mixer(&dist_mix);
    audio.play(&scene, &db, src);
    render(&mut audio, &scene, 2400);
    let driven = render(&mut audio, &scene, 9600);
    println!("distortion: clean {clean:.4}, driven {driven:.4}");
    assert!(driven > clean * 2.0);
    audio.stop(src);
    src_mut(&mut scene, src).volume = 1.0;

    // 3D: logarithmic rolloff, then a custom curve that is silent past half the max distance.
    audio.set_mixer(&mixer);
    {
        let s = src_mut(&mut scene, src);
        s.group = String::new();
        s.spatial_blend = 1.0;
        s.min_distance = 1.0;
        s.max_distance = 50.0;
        s.clip = low.clone();
    }
    let at = |audio: &mut AudioSystem, scene: &mut Scene, d: f32| {
        scene.set_position(go, Vec3::new(0.0, 0.0, d));
        audio.play(scene, &db, src);
        render(audio, scene, 2400);
        let r = render(audio, scene, 9600);
        audio.stop(src);
        r
    };
    let near2 = at(&mut audio, &mut scene, 2.0);
    let far20 = at(&mut audio, &mut scene, 20.0);
    println!("logarithmic rolloff: 2 m {near2:.4}, 20 m {far20:.4}");
    assert!(far20 < near2 * 0.2);
    {
        let s = src_mut(&mut scene, src);
        s.rolloff_mode = 2;
        s.custom_rolloff = json!([[0.0, 1.0], [0.5, 0.0]]);
    }
    let custom10 = at(&mut audio, &mut scene, 10.0);
    let custom30 = at(&mut audio, &mut scene, 30.0);
    println!("custom rolloff: 10 m {custom10:.4}, 30 m {custom30:.4}");
    assert!(custom10 > 0.05 && custom30 < 1e-4);
    {
        let s = src_mut(&mut scene, src);
        s.rolloff_mode = 0;
        s.spatial_blend = 0.0;
    }

    // Voice limit: with one real voice, the lower-priority source keeps playing silently.
    let go2 = scene.create("Second", None);
    let src2 = scene.add(go2, AudioSource { clip: low.clone(), looping: true, ..Default::default() }).unwrap();
    src_mut(&mut scene, src).priority = 10;
    src_mut(&mut scene, src2).priority = 200;
    audio.set_max_real_voices(1);
    audio.play(&scene, &db, src);
    audio.play(&scene, &db, src2);
    render(&mut audio, &scene, 480);
    assert!(!audio.is_virtual(src) && audio.is_virtual(src2) && audio.is_playing(src2));
    src_mut(&mut scene, src2).priority = 0; // now the second one wins
    render(&mut audio, &scene, 480);
    assert!(audio.is_virtual(src) && !audio.is_virtual(src2));
    audio.stop(src);
    audio.stop(src2);
    audio.set_max_real_voices(32);

    // Reverb zone around the listener: a blip leaves a tail; outside the zone it does not.
    let zone_go = scene.create("Zone", None);
    scene.add(zone_go, AudioReverbZone { wet: 0.9, room_size: 0.9, ..Default::default() }).unwrap();
    let zone_tail = tail_energy(&mut audio, &mut scene, &mixer);
    scene.set_position(zone_go, Vec3::new(100.0, 0.0, 0.0));
    let outside_tail = tail_energy(&mut audio, &mut scene, &mixer);
    println!("reverb zone tail: inside {zone_tail:.5}, outside {outside_tail:.5}");
    assert!(zone_tail > 0.001 && outside_tail < 1e-4);

    // Import settings: every load type plays; force to mono averages the channels.
    {
        let s = src_mut(&mut scene, src);
        s.looping = true;
        s.clip = db.ref_from_path("Assets/stereo.wav");
    }
    for t in 0..3 {
        let s = AudioImportSettings {
            load_type: LoadType::from_index(t),
            force_to_mono: t == 1,
            load_in_background: false,
            ..Default::default()
        };
        assert!(set_audio_import_settings(&mut db, "Assets/stereo.wav", &s));
        assert_eq!(audio_import_settings(&db, "Assets/stereo.wav"), s);
        assert!(audio.play(&scene, &db, src));
        render(&mut audio, &scene, 2400);
        let r = render(&mut audio, &scene, 4800);
        println!("load type {t} rms {r:.4}");
        assert!(r > 0.1);
        audio.stop(src);
    }
    // Looping a stream past its end keeps it playing.
    assert!(audio.play(&scene, &db, src));
    for _ in 0..12 {
        render(&mut audio, &scene, 4800);
    }
    assert!(audio.is_playing(src) && render(&mut audio, &scene, 4800) > 0.1);
    audio.stop(src);
    assert!(!set_audio_import_settings(&mut db, "Assets/nope.wav", &AudioImportSettings::default()));

    audio.shutdown();
    assert_eq!(audio.sample_rate(), 0);
}

/// Mixer assets in the database: create, load, save.
#[test]
fn mixer_assets() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("Assets")).unwrap();
    let mut db = AssetDatabase::new();
    db.set_project_root(dir.path());
    db.refresh();
    let path = create_mixer_asset(&mut db, "Assets", "Main");
    assert_eq!(path, "Assets/Main.mixer");
    let r = db.ref_from_path(&path);
    let mut m = load_mixer(&db, &r);
    assert_eq!(m.groups.iter().map(|g| g.name.as_str()).collect::<Vec<_>>(), ["Master", "Music", "SFX"]);
    assert_eq!(m.snapshots.len(), 1);
    assert_eq!(m.snapshots[0].values.len(), 3);
    m.groups[2].effects.push(AudioEffect::new("Echo", &[("delay", 120.0)]));
    assert!(save_mixer(&db, &r, &m));
    let back = load_mixer(&db, &r);
    assert_eq!(back.groups[2].effects[0].params["delay"], 120.0);
    assert_eq!(back.groups[2].effects[0].params["decay"], 0.5);
    assert_eq!(load_mixer(&db, ""), AudioMixerAsset::default());
    assert!(!save_mixer(&db, "", &m));
}

/// Without a device (or with one), starting never panics; a failed start keeps sound off.
#[test]
fn device_start_does_not_panic() {
    let mut audio = AudioSystem::new();
    let started = audio.ensure_started();
    assert_eq!(audio.ensure_started(), started);
    let mut buf = [0.0f32; 64];
    assert_eq!(audio.read_frames(&mut buf), 0);
    audio.shutdown();
}

/// Verifies `load_in_background`, i16 PCM footprint + LRU eviction, and zero-alloc `AudioMixerAsset::get`.
#[test]
fn background_load_i16_lru_and_mixer_get() {
    register_builtin_components();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir_all(root.join("Assets")).unwrap();
    write_tone(&root.join("Assets/a.wav"), 440.0, 0.5, 1, 0.5);
    write_tone(&root.join("Assets/b.wav"), 660.0, 0.5, 1, 0.5);
    let mut db = AssetDatabase::new();
    db.set_project_root(root);
    db.refresh();

    let bg_pcm =
        AudioImportSettings { load_type: LoadType::DecompressOnLoad, load_in_background: true, ..Default::default() };
    assert!(set_audio_import_settings(&mut db, "Assets/a.wav", &bg_pcm));
    assert_eq!(audio_import_settings(&db, "Assets/a.wav"), bg_pcm);
    let bg_stream =
        AudioImportSettings { load_type: LoadType::Streaming, load_in_background: true, ..Default::default() };
    assert!(set_audio_import_settings(&mut db, "Assets/b.wav", &bg_stream));

    let mut scene = Scene::new();
    let listener = scene.create("Listener", None);
    scene.add(listener, AudioListener).unwrap();
    let go = scene.create("Src", None);
    let src = scene
        .add(go, AudioSource { clip: db.ref_from_path("Assets/a.wav"), looping: true, ..Default::default() })
        .unwrap();

    let mut audio = AudioSystem::new();
    audio.set_headless(true);
    assert!(audio.ensure_started());

    // Play with `load_in_background` (DecompressOnLoad): wait briefly until worker finishes, then verify sound.
    assert!(audio.play(&scene, &db, src));
    for _ in 0..100 {
        if !audio.has_pending_background_loads() {
            break;
        }
        audio.poll_background_loads();
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    assert!(!audio.has_pending_background_loads());
    assert!(render(&mut audio, &scene, 4800) > 0.1, "background PCM clip produced sound");

    // 0.5 s @ 48 kHz mono in i16 is 48_000 bytes (half of f32's 96_000 bytes).
    let stats = audio.stats();
    assert_eq!(stats.pcm_bytes, 48_000, "i16 PCM storage expected 48000 bytes, got {}", stats.pcm_bytes);

    // LRU eviction enforces PCM cache budget.
    audio.stop(src);
    audio.read_frames(&mut vec![0.0; 256 * 2]); // flush garbage so Arc strong count drops to 1
    audio.set_pcm_cache_budget(1024);
    assert!(audio.stats().pcm_bytes <= 1024, "pcm_bytes={}", audio.stats().pcm_bytes);

    // Streaming with `load_in_background`.
    src_mut(&mut scene, src).clip = db.ref_from_path("Assets/b.wav");
    assert!(audio.play(&scene, &db, src));
    for _ in 0..100 {
        if !audio.has_pending_background_loads() {
            break;
        }
        audio.poll_background_loads();
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    assert!(!audio.has_pending_background_loads());
    assert!(render(&mut audio, &scene, 4800) > 0.1, "background streaming clip produced sound");

    // `AudioMixerAsset::get` matches `AudioMixerAsset::values()` without building a BTreeMap.
    let mut mixer = AudioMixerAsset::default();
    let mut sfx = AudioMixerGroup::new("SFX", "Master");
    sfx.volume_db = -3.5;
    sfx.effects.push(AudioEffect::new("Lowpass", &[("cutoff", 1200.0), ("order", 4.0)]));
    mixer.groups.push(sfx);
    for (k, v) in mixer.values() {
        assert_eq!(mixer.get(&k), Some(v), "key={k}");
    }
    assert_eq!(mixer.get("Missing.volume"), None);
    assert_eq!(mixer.get("SFX.5.cutoff"), None);
}
