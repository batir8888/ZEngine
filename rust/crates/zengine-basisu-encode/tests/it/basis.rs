//! Web builds' textures: the BC import cache re-encoded to an ETC1S KTX2 file
//! ([`zengine_basisu_encode::basis_texture_cache`]) and transcoded at load (`import::transcode_basis`).

use std::path::Path;

use zengine_assets::import::{self, GPU_ASTC, GPU_BC, GPU_BC_ALL, GPU_ETC2, GPU_RGTC};
use zengine_assets::*;
use zengine_basisu_encode::{basis_texture_cache, encode_bc, encode_bc6h, encode_uastc};

fn compressed_texture(alpha: bool) -> (tempfile::TempDir, AssetDatabase, import::TextureJob) {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("Assets")).unwrap();
    let px: Vec<u8> = (0..64 * 64)
        .flat_map(|i| [(i % 64 * 4) as u8, (i / 64 * 4) as u8, 90, if alpha && i % 64 >= 32 { 60 } else { 255 }])
        .collect();
    assert!(save_png(&dir.path().join("Assets/Grad.png"), 64, 64, &px));
    let mut db = AssetDatabase::new();
    db.set_project_root(dir.path());
    db.refresh();
    let mut s = db.texture_import_settings("Assets/Grad.png");
    s.compression = 1;
    assert!(db.set_texture_import_settings("Assets/Grad.png", &s));
    let tex = db.ref_from_path("Assets/Grad.png");
    assert!(
        db.load_texture(&tex).is_some_and(|t| t.format == if alpha { TextureFormat::Bc3 } else { TextureFormat::Bc1 })
    );
    let job = db.make_texture_job(&tex).unwrap();
    (dir, db, job)
}

fn read(file: &Path, job: &import::TextureJob) -> Option<Texture> {
    let mut job = import::TextureJob { cache: file.to_owned(), tex: None, ..job.clone() };
    import::read_texture_cache(&mut job, 0, 0).then(|| job.tex.unwrap())
}

#[test]
fn web_textures_go_as_etc1s_and_transcode_to_every_family() {
    let (dir, _db, job) = compressed_texture(false);
    let file = basis_texture_cache(&job).expect("a BC texture re-encodes");
    let staged = dir.path().join("texture.ptex");
    std::fs::write(&staged, &file).unwrap();
    assert_eq!(import::texture_cache_format(&staged), Some(TextureFormat::Basis));
    let settings = import::settings_hash(&job.settings);
    assert!(import::texture_cache_current(&staged, import::source_stamp(&job.file), settings));
    let bc = read(&job.cache, &job).unwrap();
    assert!(file.len() < bc.mips.iter().map(Vec::len).sum::<usize>(), "ETC1S is smaller than BC1");

    let t = read(&staged, &job).expect("the player reads it");
    assert_eq!((t.format, t.width, t.height, t.mips.len()), (TextureFormat::Bc1, 64, 64, 7));
    assert!(t.mips.iter().zip(&bc.mips).all(|(a, b)| a.len() == b.len()));
    assert!(t.rgba.is_empty());

    let basis = |families: u8| {
        let mut t = Texture { mips: vec![file[72 + 8..].to_vec()], format: TextureFormat::Basis, ..t.clone() };
        assert!(import::transcode_basis(&mut t, families), "families {families}");
        t
    };
    for (families, format, block) in [
        (GPU_BC | GPU_ETC2 | GPU_ASTC, TextureFormat::Bc1, 8),
        (GPU_ETC2 | GPU_ASTC, TextureFormat::Etc2Rgb, 8),
        (GPU_ASTC, TextureFormat::Astc4x4, 16),
    ] {
        let t = basis(families);
        assert_eq!((t.format, t.mips.len()), (format, 7));
        assert_eq!(t.mips[0].len(), 16 * 16 * block);
        assert_eq!(t.mips[6].len(), block, "1x1 is one block");
    }
    let t = basis(0);
    assert!(t.format == TextureFormat::Rgba8 && t.mips.is_empty() && t.rgba.len() == 64 * 64 * 4);
    let err = t.rgba.iter().zip(&bc_rgba(&bc)).map(|(a, b)| (*a as i32 - *b as i32).abs()).sum::<i32>() as f64;
    assert!(err / t.rgba.len() as f64 <= 4.0, "off by {} on average", err / t.rgba.len() as f64);
    let mut broken = Texture { mips: vec![file[72 + 8..200].to_vec()], format: TextureFormat::Basis, ..t.clone() };
    assert!(!import::transcode_basis(&mut broken, GPU_BC));
}

fn bc_rgba(t: &Texture) -> Vec<u8> {
    let mut out = vec![0u8; 64 * 64 * 4];
    texpresso::Format::Bc1.decompress(&t.mips[0], 64, 64, &mut out);
    out
}

#[test]
fn alpha_transcodes_to_the_alpha_formats() {
    let (_dir, _db, job) = compressed_texture(true);
    let file = basis_texture_cache(&job).unwrap();
    let ktx = file[72 + 8..].to_vec();
    for (families, format, block) in [
        (GPU_BC, TextureFormat::Bc3, 16),
        (GPU_ETC2, TextureFormat::Etc2Rgba, 16),
        (GPU_ASTC, TextureFormat::Astc4x4, 16),
    ] {
        let mut t = Texture {
            width: 64,
            height: 64,
            mips: vec![ktx.clone()],
            format: TextureFormat::Basis,
            ..Default::default()
        };
        assert!(import::transcode_basis(&mut t, families));
        assert_eq!((t.format, t.mips[0].len()), (format, 16 * 16 * block));
    }
    let mut t = Texture { width: 64, height: 64, mips: vec![ktx], format: TextureFormat::Basis, ..Default::default() };
    assert!(import::transcode_basis(&mut t, 0));
    assert!(t.rgba[3] > 240 && t.rgba[(40 * 4 + 3) as usize] < 90, "alpha {} and {}", t.rgba[3], t.rgba[40 * 4 + 3]);
}

#[test]
fn only_bc_textures_are_re_encoded() {
    let (dir, mut db, job) = compressed_texture(false);
    let mut s = db.texture_import_settings("Assets/Grad.png");
    s.compression = 0;
    assert!(db.set_texture_import_settings("Assets/Grad.png", &s));
    let tex = db.ref_from_path("Assets/Grad.png");
    assert!(db.load_texture(&tex).is_some_and(|t| t.format == TextureFormat::Rgba8));
    assert!(basis_texture_cache(&db.make_texture_job(&tex).unwrap()).is_none());
    let none = import::TextureJob { cache: dir.path().join("missing.ptex"), ..job };
    assert!(basis_texture_cache(&none).is_none());
}

#[test]
fn bc7_bc5_bc4_and_bc6h_encoders_round_trip() {
    let rgba: Vec<u8> = (0..64 * 64)
        .flat_map(|i| {
            let (x, y) = (i % 64, i / 64);
            [(x * 4) as u8, (y * 4) as u8, 180, if x >= 32 { 110 } else { 255 }]
        })
        .collect();
    // BC7 (normal and high quality) preserves color and alpha accurately.
    for hq in [false, true] {
        let blocks = encode_bc(TextureFormat::Bc7, &rgba, 64, 64, true, hq).unwrap();
        assert_eq!(blocks.len(), 16 * 16 * 16);
        let decoded = zengine_basisu::decode_bc_image(zengine_basisu::BcFormat::Bc7, &blocks, 64, 64).unwrap();
        let err: i64 = rgba.iter().zip(&decoded).map(|(&a, &b)| (a as i64 - b as i64).abs()).sum();
        assert!(err as f64 / rgba.len() as f64 <= 2.5, "BC7 avg error {}", err as f64 / rgba.len() as f64);
    }

    // BC5 encodes tangent-space normal maps in two independent 8-bit channels and reconstructs Z on CPU decode.
    let normals: Vec<u8> = (0..32 * 32)
        .flat_map(|i| {
            let (x, y) = ((i % 32) as f32 / 31.0 * 1.4 - 0.7, (i / 32) as f32 / 31.0 * 1.4 - 0.7);
            let z = (1.0 - x * x - y * y).max(0.0).sqrt();
            let p = |v: f32| ((v * 0.5 + 0.5) * 255.0).round().clamp(0.0, 255.0) as u8;
            [p(x), p(y), p(z), 255]
        })
        .collect();
    let bc5 = encode_bc(TextureFormat::Bc5, &normals, 32, 32, false, true).unwrap();
    assert_eq!(bc5.len(), 8 * 8 * 16);
    let dec5 = zengine_basisu::decode_bc_image(zengine_basisu::BcFormat::Bc5, &bc5, 32, 32).unwrap();
    let err_rg: i64 = normals
        .as_chunks::<4>()
        .0
        .iter()
        .zip(dec5.as_chunks::<4>().0)
        .map(|(a, b)| (a[0] as i64 - b[0] as i64).abs() + (a[1] as i64 - b[1] as i64).abs())
        .sum();
    assert!(err_rg as f64 / (32 * 32 * 2) as f64 <= 2.0);
    // Reconstructed Z matches the source normal Z closely.
    let err_b: i64 = normals
        .as_chunks::<4>()
        .0
        .iter()
        .zip(dec5.as_chunks::<4>().0)
        .map(|(a, b)| (a[2] as i64 - b[2] as i64).abs())
        .sum();
    assert!(err_b as f64 / (32 * 32) as f64 <= 3.0);

    // BC4 encodes single-channel masks accurately.
    let bc4 = encode_bc(TextureFormat::Bc4, &rgba, 64, 64, false, true).unwrap();
    assert_eq!(bc4.len(), 16 * 16 * 8);
    let dec4 = zengine_basisu::decode_bc_image(zengine_basisu::BcFormat::Bc4, &bc4, 64, 64).unwrap();
    let err_r: i64 = rgba
        .as_chunks::<4>()
        .0
        .iter()
        .zip(dec4.as_chunks::<4>().0)
        .map(|(a, b)| (a[0] as i64 - b[0] as i64).abs())
        .sum();
    assert!(err_r as f64 / (64 * 64) as f64 <= 1.5);

    // BC6H encodes HDR RGB f32 lightmaps (including >1.0 HDR values and negative/NaN sanitization).
    let mut hdr: Vec<[f32; 3]> = (0..16 * 16).map(|i| [(i % 16) as f32 * 0.5, (i / 16) as f32 * 0.25, 2.5]).collect();
    hdr[0] = [-1.0, f32::NAN, f32::INFINITY];
    let bc6h = encode_bc6h(&hdr, 16, 16, 0).unwrap();
    assert_eq!(bc6h.len(), 4 * 4 * 16);
}

#[test]
fn uastc_high_quality_and_normal_maps_transcode_to_modern_targets() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("Assets")).unwrap();
    let rgba: Vec<u8> = (0..64 * 64)
        .flat_map(|i| [(i % 64 * 4) as u8, (i / 64 * 4) as u8, 140, if i % 64 >= 32 { 80 } else { 255 }])
        .collect();
    let normal_px: Vec<u8> = (0..64 * 64)
        .flat_map(|i| {
            let x = (i % 64) as f32 / 63.0 * 1.2 - 0.6;
            let y = (i / 64) as f32 / 63.0 * 1.2 - 0.6;
            let z = (1.0 - x * x - y * y).max(0.0).sqrt();
            let p = |v: f32| ((v * 0.5 + 0.5) * 255.0).round().clamp(0.0, 255.0) as u8;
            [p(x), p(y), p(z), 255]
        })
        .collect();
    assert!(save_png(&dir.path().join("Assets/Hero.png"), 64, 64, &rgba));
    assert!(save_png(&dir.path().join("Assets/Bump.png"), 64, 64, &normal_px));
    assert!(save_png(&dir.path().join("Assets/Mask.png"), 64, 64, &rgba));

    let mut db = AssetDatabase::new();
    db.set_project_root(dir.path());
    db.refresh();

    // High quality color -> UASTC KTX2 -> BC7 (desktop BPTC) / ASTC 4x4 (mobile).
    let mut s_hi = db.texture_import_settings("Assets/Hero.png");
    s_hi.compression = TextureImportSettings::COMPRESSION_HIGH;
    assert!(db.set_texture_import_settings("Assets/Hero.png", &s_hi));
    let hero_ref = db.ref_from_path("Assets/Hero.png");
    assert!(db.load_texture(&hero_ref).is_some());
    let hero_job = db.make_texture_job(&hero_ref).unwrap();
    let hero_file = basis_texture_cache(&hero_job).expect("High quality color goes as UASTC");
    let hero_ktx = hero_file[72 + 8..].to_vec();
    let k = zengine_basisu::Ktx2::open(&hero_ktx).unwrap();
    assert!(k.is_uastc, "High compression must encode UASTC");
    for (families, expected, block) in [
        (GPU_BC_ALL, TextureFormat::Bc7, 16),
        (GPU_ASTC | GPU_ETC2, TextureFormat::Astc4x4, 16),
        (GPU_BC, TextureFormat::Bc3, 16),
    ] {
        let mut t = Texture {
            width: 64,
            height: 64,
            mips: vec![hero_ktx.clone()],
            format: TextureFormat::Basis,
            ..Default::default()
        };
        assert!(import::transcode_basis(&mut t, families));
        assert_eq!((t.format, t.mips[0].len()), (expected, 16 * 16 * block));
    }

    // Normal map -> BC5 on desktop, BasisNormal (RRRG UASTC) in web -> BC5 / EAC RG11 / unswizzled RGBA8.
    let mut s_nrm = db.texture_import_settings("Assets/Bump.png");
    s_nrm.texture_type = TextureImportSettings::NORMAL_MAP;
    s_nrm.compression = TextureImportSettings::COMPRESSION_NORMAL;
    assert!(db.set_texture_import_settings("Assets/Bump.png", &s_nrm));
    let bump_ref = db.ref_from_path("Assets/Bump.png");
    let bump_desktop = db.load_texture(&bump_ref).unwrap();
    assert_eq!(bump_desktop.format, TextureFormat::Bc5);
    assert!(!bump_desktop.srgb);
    let bump_job = db.make_texture_job(&bump_ref).unwrap();
    let bump_file = basis_texture_cache(&bump_job).expect("NormalMap goes as BasisNormal");
    let bump_ktx = bump_file[72 + 8..].to_vec();
    assert!(zengine_basisu::Ktx2::open(&bump_ktx).unwrap().is_uastc);
    for (families, expected, block) in [
        (GPU_BC_ALL, TextureFormat::Bc5, 16),
        (GPU_RGTC, TextureFormat::Bc5, 16),
        (GPU_ETC2 | GPU_ASTC, TextureFormat::EacRg, 16),
    ] {
        let mut t = Texture {
            width: 64,
            height: 64,
            mips: vec![bump_ktx.clone()],
            format: TextureFormat::BasisNormal,
            ..Default::default()
        };
        assert!(import::transcode_basis(&mut t, families));
        assert_eq!((t.format, t.mips[0].len()), (expected, 16 * 16 * block));
    }
    let mut t_rgba = Texture {
        width: 64,
        height: 64,
        mips: vec![bump_ktx],
        format: TextureFormat::BasisNormal,
        ..Default::default()
    };
    assert!(import::transcode_basis(&mut t_rgba, 0));
    assert_eq!(t_rgba.format, TextureFormat::Rgba8);
    let err_nrm: i64 = normal_px
        .as_chunks::<4>()
        .0
        .iter()
        .zip(t_rgba.rgba.as_chunks::<4>().0)
        .map(|(a, b)| {
            (a[0] as i64 - b[0] as i64).abs() + (a[1] as i64 - b[1] as i64).abs() + (a[2] as i64 - b[2] as i64).abs()
        })
        .sum();
    assert!(err_nrm as f64 / (64 * 64 * 3) as f64 <= 3.5);

    // SingleChannel -> BC4 on desktop, BasisSingle in web -> BC4 / EAC R11.
    let mut s_ch = db.texture_import_settings("Assets/Mask.png");
    s_ch.texture_type = TextureImportSettings::SINGLE_CHANNEL;
    s_ch.compression = TextureImportSettings::COMPRESSION_NORMAL;
    assert!(db.set_texture_import_settings("Assets/Mask.png", &s_ch));
    let mask_ref = db.ref_from_path("Assets/Mask.png");
    assert_eq!(db.load_texture(&mask_ref).unwrap().format, TextureFormat::Bc4);
    let mask_job = db.make_texture_job(&mask_ref).unwrap();
    let mask_file = basis_texture_cache(&mask_job).expect("SingleChannel goes as BasisSingle");
    let mask_ktx = mask_file[72 + 8..].to_vec();
    for (families, expected, block) in [(GPU_RGTC, TextureFormat::Bc4, 8), (GPU_ETC2, TextureFormat::EacR, 8)] {
        let mut t = Texture {
            width: 64,
            height: 64,
            mips: vec![mask_ktx.clone()],
            format: TextureFormat::BasisSingle,
            ..Default::default()
        };
        assert!(import::transcode_basis(&mut t, families));
        assert_eq!((t.format, t.mips[0].len()), (expected, 16 * 16 * block));
    }

    // Direct encode_uastc helper smoke check.
    let uastc = encode_uastc(&[(&rgba, 64, 64)], true, 1, 1.0).unwrap();
    assert!(zengine_basisu::Ktx2::open(&uastc).unwrap().is_uastc);
}

#[test]
fn etc2_and_astc_decode_on_cpu_for_paint_maps() {
    let mut px = vec![0u8; 16 * 16 * 4];
    for y in 0..16 {
        for x in 0..16 {
            let i = (y * 16 + x) * 4;
            let (r, g, a) = match (x < 8, y < 8) {
                (true, true) => (255, 0, 255),
                (false, true) => (0, 255, 255),
                (true, false) => (0, 0, 128),
                (false, false) => (255, 0, 64),
            };
            px[i..i + 4].copy_from_slice(&[r, g, 0, a]);
        }
    }
    let ktx = encode_uastc(&[(&px, 16, 16)], true, 2, 1.0).unwrap();
    let k = zengine_basisu::Ktx2::open(&ktx).unwrap();
    for (target, fmt) in [
        (zengine_basisu::Target::Etc1, TextureFormat::Etc2Rgb),
        (zengine_basisu::Target::Etc2Rgba, TextureFormat::Etc2Rgba),
        (zengine_basisu::Target::Astc4x4, TextureFormat::Astc4x4),
    ] {
        let blocks = k.transcode(0, target).unwrap();
        let mut tex = Texture { width: 16, height: 16, mips: vec![blocks], format: fmt, ..Default::default() };
        assert!(import::decode_compressed(&mut tex), "{fmt:?}");
        assert_eq!(tex.format, TextureFormat::Rgba8);
        assert_eq!(tex.rgba.len(), 16 * 16 * 4);
        let at = |x: usize, y: usize| {
            let i = (y * 16 + x) * 4;
            [tex.rgba[i], tex.rgba[i + 1], tex.rgba[i + 2], tex.rgba[i + 3]]
        };
        let red = at(2, 2);
        let green = at(10, 2);
        let black = at(2, 10);
        assert!(red[0] > 200 && red[1] < 50, "{fmt:?} red={red:?}");
        assert!(green[1] > 200 && green[0] < 50, "{fmt:?} green={green:?}");
        assert!(black[0] < 40 && black[1] < 40, "{fmt:?} black={black:?}");
        if fmt != TextureFormat::Etc2Rgb {
            let alpha_mid = at(2, 10)[3];
            let alpha_low = at(10, 10)[3];
            assert!((alpha_mid as i32 - 128).abs() < 20, "{fmt:?} alpha_mid={alpha_mid}");
            assert!((alpha_low as i32 - 64).abs() < 20, "{fmt:?} alpha_low={alpha_low}");
        }
    }
}
