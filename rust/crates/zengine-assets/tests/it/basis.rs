//! Web builds' textures: the BC import cache re-encoded to an ETC1S KTX2 file ([`import::basis_texture_cache`]) and
//! transcoded at load to what the GPU samples ([`import::transcode_basis`]).

use std::path::Path;

use zengine_assets::import::{self, GPU_ASTC, GPU_BC, GPU_ETC2};
use zengine_assets::*;

/// A project with a 64x64 compressed texture (`alpha`: one translucent half), its BC cache made; the job of it.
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

/// Reads the cache file `file` as a player build does (no source: stamp 0).
fn read(file: &Path, job: &import::TextureJob) -> Option<Texture> {
    let mut job = import::TextureJob { cache: file.to_owned(), tex: None, ..job.clone() };
    import::read_texture_cache(&mut job, 0, 0).then(|| job.tex.unwrap())
}

#[test]
fn web_textures_go_as_etc1s_and_transcode_to_every_family() {
    let (dir, _db, job) = compressed_texture(false);
    let file = import::basis_texture_cache(&job).expect("a BC texture re-encodes");
    let staged = dir.path().join("texture.ptex");
    std::fs::write(&staged, &file).unwrap();
    assert_eq!(import::texture_cache_format(&staged), Some(TextureFormat::Basis));
    // The stamp and settings of the source: an editor with the source takes it as current too.
    let settings = import::settings_hash(&job.settings);
    assert!(import::texture_cache_current(&staged, import::source_stamp(&job.file), settings));
    let bc = read(&job.cache, &job).unwrap();
    assert!(file.len() < bc.mips.iter().map(Vec::len).sum::<usize>(), "ETC1S is smaller than BC1");

    // The default (desktops, and browsers with BC): BC1 with the BC cache's mip chain.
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
    // No compressed family at all: the largest level in RGBA8 (the renderer makes the mips).
    let t = basis(0);
    assert!(t.format == TextureFormat::Rgba8 && t.mips.is_empty() && t.rgba.len() == 64 * 64 * 4);
    let err = t.rgba.iter().zip(&bc_rgba(&bc)).map(|(a, b)| (*a as i32 - *b as i32).abs()).sum::<i32>() as f64;
    assert!(err / t.rgba.len() as f64 <= 4.0, "off by {} on average", err / t.rgba.len() as f64);
    // A broken file is refused.
    let mut broken = Texture { mips: vec![file[72 + 8..200].to_vec()], format: TextureFormat::Basis, ..t.clone() };
    assert!(!import::transcode_basis(&mut broken, GPU_BC));
}

/// The BC1 cache's top level decoded to RGBA8.
fn bc_rgba(t: &Texture) -> Vec<u8> {
    let mut out = vec![0u8; 64 * 64 * 4];
    texpresso::Format::Bc1.decompress(&t.mips[0], 64, 64, &mut out);
    out
}

#[test]
fn alpha_transcodes_to_the_alpha_formats() {
    let (_dir, _db, job) = compressed_texture(true);
    let file = import::basis_texture_cache(&job).unwrap();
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
    // Uncompressed and odd-sized textures keep their RGBA8 cache.
    let mut s = db.texture_import_settings("Assets/Grad.png");
    s.compression = 0;
    assert!(db.set_texture_import_settings("Assets/Grad.png", &s));
    let tex = db.ref_from_path("Assets/Grad.png");
    assert!(db.load_texture(&tex).is_some_and(|t| t.format == TextureFormat::Rgba8));
    assert!(import::basis_texture_cache(&db.make_texture_job(&tex).unwrap()).is_none());
    // No cache at all: nothing to stand in for.
    let none = import::TextureJob { cache: dir.path().join("missing.ptex"), ..job };
    assert!(import::basis_texture_cache(&none).is_none());
}

#[test]
fn bc_decodes_for_gpus_without_bc() {
    let (_dir, _db, job) = compressed_texture(true);
    let mut t = read(&job.cache, &job).unwrap();
    assert_eq!(t.format, TextureFormat::Bc3);
    let top = t.mips[0].clone();
    assert!(import::decode_bc(&mut t));
    assert!(t.format == TextureFormat::Rgba8 && t.mips.is_empty() && t.rgba.len() == 64 * 64 * 4);
    let mut want = vec![0u8; 64 * 64 * 4];
    texpresso::Format::Bc3.decompress(&top, 64, 64, &mut want);
    assert_eq!(t.rgba, want);
    assert!(!import::decode_bc(&mut t), "RGBA8 is not BC");
}
