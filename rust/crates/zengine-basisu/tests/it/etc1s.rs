use zengine_basisu::{Ktx2, Target, encode_etc1s};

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
        // ETC1S is lossy, and an ETC1 block holds one hue per half, so the tiny levels of this colour field are
        // only right on average, and not at all below 8x8.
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
