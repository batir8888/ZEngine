//! Ogg clips: Vorbis (symphonia) and Opus (opus-decoder) decode to the encoded tone at the right length, and both
//! play through the mixer with every load type. The fixtures are 0.5 s, 440 Hz sines made with ffmpeg at -30 dB RMS
//! (libopus mono at 48 kHz) and -33 dB per channel (libvorbis, upmixed to stereo at 44.1 kHz).

use std::path::Path;

use zengine_assets::AssetDatabase;
use zengine_audio::{AudioImportSettings, AudioSystem, LoadType, decode_file, set_audio_import_settings};
use zengine_scene::Scene;
use zengine_scene::components::{AudioListener, AudioSource, register_builtin_components};

fn fixture(name: &str) -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data").join(name)
}

/// Frequency of the first channel from its rising zero crossings, and its RMS (edges left out).
fn analyze(samples: &[f32], channels: usize, rate: u32) -> (f32, f32) {
    let mono: Vec<f32> = samples.chunks_exact(channels).map(|f| f[0]).collect();
    let body = &mono[mono.len() / 10..mono.len() * 9 / 10];
    let crossings: Vec<usize> = (1..body.len()).filter(|&i| body[i - 1] < 0.0 && body[i] >= 0.0).collect();
    let span = (crossings[crossings.len() - 1] - crossings[0]) as f32 / rate as f32;
    let hz = (crossings.len() - 1) as f32 / span;
    let rms = (body.iter().map(|x| x * x).sum::<f32>() / body.len() as f32).sqrt();
    (hz, rms)
}

#[test]
fn ogg_decode() {
    let vorbis = decode_file(&fixture("tone440_vorbis.ogg"), false).expect("vorbis");
    assert_eq!((vorbis.channels, vorbis.sample_rate), (2, 44100));
    assert_eq!(vorbis.frames(), 22050);
    let (hz, rms) = analyze(&vorbis.samples, 2, 44100);
    assert!((hz - 440.0).abs() < 4.0 && (rms - 0.0314).abs() < 0.003, "vorbis tone at {hz} Hz, rms {rms}");

    let opus = decode_file(&fixture("tone440_opus.ogg"), false).expect("opus");
    assert_eq!((opus.channels, opus.sample_rate), (1, 48000));
    // The encoder's pre-skip and end padding are trimmed: exactly the encoded length.
    assert_eq!(opus.frames(), 24000);
    let (hz, rms) = analyze(&opus.samples, 1, 48000);
    assert!((hz - 440.0).abs() < 4.0 && (rms - 0.0443).abs() < 0.004, "opus tone at {hz} Hz, rms {rms}");

    // Force to mono averages the channels; the stereo fixture has the same tone in both.
    let mono = decode_file(&fixture("tone440_vorbis.ogg"), true).expect("mono");
    assert_eq!((mono.channels, mono.frames()), (1, 22050));
    let up = decode_file(&fixture("tone440_opus.ogg"), true).expect("opus mono");
    assert_eq!((up.channels, up.frames()), (1, 24000));
}

#[test]
fn ogg_playback() {
    register_builtin_components();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir_all(root.join("Assets")).unwrap();
    for f in ["tone440_vorbis.ogg", "tone440_opus.ogg"] {
        std::fs::copy(fixture(f), root.join("Assets").join(f)).unwrap();
    }
    let mut db = AssetDatabase::new();
    db.set_project_root(root);
    db.refresh();

    let mut scene = Scene::new();
    let listener = scene.create("Listener", None);
    scene.add(listener, AudioListener).unwrap();
    let go = scene.create("Source", None);
    let src = scene.add(go, AudioSource { looping: true, ..Default::default() }).unwrap();

    let mut audio = AudioSystem::new();
    audio.set_headless(true);
    assert!(audio.ensure_started());
    for f in ["tone440_vorbis.ogg", "tone440_opus.ogg"] {
        let path = format!("Assets/{f}");
        scene.get_as_mut::<AudioSource>(src).unwrap().clip = db.ref_from_path(&path);
        for t in 0..3 {
            let s = AudioImportSettings { load_type: LoadType::from_index(t), ..Default::default() };
            assert!(set_audio_import_settings(&mut db, &path, &s));
            assert!(audio.play(&scene, &db, src), "{f} load type {t}");
            // Longer than the clip: streaming and compressed clips loop back to the start.
            let mut rms = Vec::new();
            for _ in 0..8 {
                audio.update(&scene);
                let mut buf = vec![0.0f32; 4800 * 2];
                let n = audio.read_frames(&mut buf);
                let sum: f32 = buf[..n * 2].iter().map(|x| x * x).sum();
                rms.push((sum / (n * 2).max(1) as f32).sqrt());
            }
            assert!(rms[1..].iter().all(|&r| r > 0.005), "{f} load type {t}: {rms:?}");
        }
    }
}

#[test]
fn ogg_info() {
    let v = zengine_audio::clip_info(&fixture("tone440_vorbis.ogg")).expect("vorbis");
    assert_eq!((v.codec, v.channels, v.sample_rate), ("Vorbis", 2, 44100));
    let o = zengine_audio::clip_info(&fixture("tone440_opus.ogg")).expect("opus");
    assert_eq!((o.codec, o.channels, o.sample_rate), ("Opus", 1, 48000));
    for i in [v, o] {
        assert!(i.duration.is_some_and(|d| (d - 0.5).abs() < 1e-4), "{i:?}");
    }
    assert!(zengine_audio::clip_info(&fixture("missing.ogg")).is_none());
}
