use zengine_basisu::{Ktx2, Target};
use zengine_basisu_encode::encode_etc1s;

/// A smooth colour field with a hard edge, and its 2x2 box-filtered mip chain down to 1x1.
fn chain(size: u32, alpha: bool) -> Vec<(Vec<u8>, u32, u32)> {
    let mut px = Vec::new();
    for y in 0..size {
        for x in 0..size {
            let a = if alpha { if x < size / 2 { 255 } else { 64 } } else { 255 };
            px.extend_from_slice(&[(x * 255 / size) as u8, (y * 255 / size) as u8, if x > y { 200 } else { 40 }, a]);
        }
    }
    let mut levels = vec![(px, size, size)];
    while levels.last().unwrap().1 > 1 {
        let (src, w, _) = levels.last().unwrap();
        let n = w / 2;
        let mut dst = Vec::new();
        for y in 0..n {
            for x in 0..n {
                for c in 0..4 {
                    let at = |dx: u32, dy: u32| src[(((y * 2 + dy) * w + x * 2 + dx) * 4 + c) as usize] as u32;
                    dst.push(((at(0, 0) + at(1, 0) + at(0, 1) + at(1, 1) + 2) / 4) as u8);
                }
            }
        }
        levels.push((dst, n, n));
    }
    levels
}

fn encode(levels: &[(Vec<u8>, u32, u32)]) -> Vec<u8> {
    let refs: Vec<_> = levels.iter().map(|(p, w, h)| (p.as_slice(), *w, *h)).collect();
    encode_etc1s(&refs, true, 75, 2).expect("encoded")
}

fn mean_error(a: &[u8], b: &[u8]) -> f64 {
    a.iter().zip(b).map(|(x, y)| (*x as f64 - *y as f64).abs()).sum::<f64>() / a.len() as f64
}

#[test]
fn opaque_texture_transcodes_to_every_target() {
    let levels = chain(64, false);
    let file = encode(&levels);
    assert_eq!(&file[1..7], b"KTX 20", "a KTX2 file");
    let k = Ktx2::open(&file).expect("opens");
    assert_eq!((k.width, k.height, k.levels, k.alpha), (64, 64, 7, false));
    for target in [Target::Bc1, Target::Bc3, Target::Etc1, Target::Etc2Rgba, Target::Astc4x4] {
        for (level, (_, w, h)) in levels.iter().enumerate() {
            let blocks = w.div_ceil(4) as usize * h.div_ceil(4) as usize;
            let out = k.transcode(level as u32, target).expect("transcoded");
            assert_eq!(out.len(), blocks * target.block_bytes(), "{target:?} level {level}");
        }
    }
    for (level, (px, w, h)) in levels.iter().enumerate() {
        let rgba = k.transcode(level as u32, Target::Rgba8).expect("rgba");
        assert_eq!(rgba.len(), (*w * *h * 4) as usize);
        let err = mean_error(px, &rgba);
        assert!(level > 0 || err < 6.0, "level 0 is off by {err} on average");
        let mean =
            |p: &[u8], c: usize| p.iter().skip(c).step_by(4).map(|v| *v as f64).sum::<f64>() / (p.len() / 4) as f64;
        for c in (0..3).filter(|_| *w >= 8) {
            let (a, b) = (mean(px, c), mean(&rgba, c));
            assert!((a - b).abs() < 8.0, "level {level} channel {c}: {a} vs {b}");
        }
    }
}

#[test]
fn alpha_survives() {
    let levels = chain(32, true);
    let file = encode(&levels);
    let k = Ktx2::open(&file).expect("opens");
    assert!(k.alpha);
    let rgba = k.transcode(0, Target::Rgba8).expect("rgba");
    assert!(rgba[3] > 240 && rgba[(31 * 4 + 3) as usize] < 90, "alpha {} and {}", rgba[3], rgba[31 * 4 + 3]);
}

#[test]
fn garbage_is_refused() {
    assert!(Ktx2::open(b"not a ktx2 file at all").is_none());
    assert!(Ktx2::open(&[]).is_none());
    assert!(encode_etc1s(&[(&[0u8; 12], 2, 2)], true, 75, 2).is_none(), "pixels do not match the size");
    let file = encode(&chain(16, false));
    assert!(Ktx2::open(&file[..file.len() / 2]).is_none_or(|k| k.transcode(0, Target::Rgba8).is_none()));
}

#[test]
fn basis_texture_cache_respects_web_max_size() {
    use zengine_assets::import::{
        TextureJob, read_texture_cache, run_texture_job, settings_hash, source_stamp, texture_cache_format,
    };
    use zengine_assets::{TextureFormat, TextureImportSettings};
    use zengine_basisu_encode::basis_texture_cache;

    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("tex.bmp");
    let px_len = 64 * 64 * 4;
    let mut bmp = vec![0u8; 54 + px_len];
    bmp[0..2].copy_from_slice(b"BM");
    bmp[2..6].copy_from_slice(&((54 + px_len) as u32).to_le_bytes());
    bmp[10..14].copy_from_slice(&54u32.to_le_bytes());
    bmp[14..18].copy_from_slice(&40u32.to_le_bytes());
    bmp[18..22].copy_from_slice(&64i32.to_le_bytes());
    bmp[22..26].copy_from_slice(&64i32.to_le_bytes());
    bmp[26..28].copy_from_slice(&1u16.to_le_bytes());
    bmp[28..30].copy_from_slice(&32u16.to_le_bytes());
    for i in 0..64 * 64 {
        let base = 54 + i * 4;
        bmp[base] = (i % 64 * 4) as u8;
        bmp[base + 1] = (i / 64 * 4) as u8;
        bmp[base + 2] = 128;
        bmp[base + 3] = 255;
    }
    std::fs::write(&src, &bmp).unwrap();

    let mut settings = TextureImportSettings {
        max_size: 64,
        web_max_size: 32,
        compression: TextureImportSettings::COMPRESSION_LOW,
        ..Default::default()
    };
    let stamp = source_stamp(&src);
    assert_ne!(stamp, 0);

    let cache_path = dir.path().join("desktop.ptex");
    let mut job = TextureJob { file: src.clone(), cache: cache_path.clone(), settings, ..Default::default() };
    run_texture_job(&mut job);
    assert!(cache_path.exists(), "desktop cache was not written: {}", job.error);

    let web_bytes = basis_texture_cache(&job).expect("basis_texture_cache should encode web cache");
    let web_cache = dir.path().join("web.ptex");
    std::fs::write(&web_cache, &web_bytes).unwrap();
    assert_eq!(texture_cache_format(&web_cache), Some(TextureFormat::Basis));
    let mut out_job = TextureJob { cache: web_cache, ..Default::default() };
    assert!(read_texture_cache(&mut out_job, stamp, settings_hash(&settings)));
    let tex = out_job.tex.expect("decoded web texture cache");
    assert_eq!((tex.width, tex.height), (32, 32));
    assert!(!tex.mips.is_empty());

    // When web_max_size is 0, effective_web_max_size falls back to max_size (64).
    settings.web_max_size = 0;
    let fallback_job = TextureJob { file: src, cache: cache_path, settings, ..Default::default() };
    let fallback_bytes = basis_texture_cache(&fallback_job).expect("fallback encode");
    let fallback_cache = dir.path().join("web_fallback.ptex");
    std::fs::write(&fallback_cache, &fallback_bytes).unwrap();
    assert_eq!(texture_cache_format(&fallback_cache), Some(TextureFormat::Basis));
    let mut fb_out = TextureJob { cache: fallback_cache, ..Default::default() };
    assert!(read_texture_cache(&mut fb_out, stamp, settings_hash(&settings)));
    let fb_tex = fb_out.tex.unwrap();
    assert_eq!((fb_tex.width, fb_tex.height), (64, 64));
}
