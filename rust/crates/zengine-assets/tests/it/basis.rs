//! BC texture CPU decoding fallback for GPUs without BC support (ETC1S encoding tests live in `zengine-basisu-encode`).

use std::path::Path;

use zengine_assets::import;
use zengine_assets::*;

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
