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

fn reference_decode_bc3(blocks: &[u8], w: usize, h: usize) -> Vec<u8> {
    fn unpack565(c: u16) -> [u8; 3] {
        let r = ((c >> 11) & 0x1F) as u8;
        let g = ((c >> 5) & 0x3F) as u8;
        let b = (c & 0x1F) as u8;
        [(r << 3) | (r >> 2), (g << 2) | (g >> 4), (b << 3) | (b >> 2)]
    }
    let (bx, by) = (w.div_ceil(4), h.div_ceil(4));
    let mut out = vec![0u8; w * h * 4];
    for ty in 0..by {
        for tx in 0..bx {
            let b = &blocks[(ty * bx + tx) * 16..][..16];
            let (a0, a1) = (b[0] as u32, b[1] as u32);
            let mut ap = [a0 as u8, a1 as u8, 0, 0, 0, 0, 0, 0];
            if a0 > a1 {
                for i in 0..6u32 {
                    ap[2 + i as usize] = (((6 - i) * a0 + (1 + i) * a1) / 7) as u8;
                }
            } else {
                for i in 0..4u32 {
                    ap[2 + i as usize] = (((4 - i) * a0 + (1 + i) * a1) / 5) as u8;
                }
                ap[6] = 0;
                ap[7] = 255;
            }
            let mut abits = 0u64;
            for i in 0..6 {
                abits |= (b[2 + i] as u64) << (i * 8);
            }
            let c0 = u16::from_le_bytes([b[8], b[9]]);
            let c1 = u16::from_le_bytes([b[10], b[11]]);
            let p0 = unpack565(c0);
            let p1 = unpack565(c1);
            let lerp = |u: u8, v: u8, wu: u32, wv: u32| ((u as u32 * wu + v as u32 * wv) / (wu + wv)) as u8;
            let p2 = [lerp(p0[0], p1[0], 2, 1), lerp(p0[1], p1[1], 2, 1), lerp(p0[2], p1[2], 2, 1)];
            let p3 = [lerp(p0[0], p1[0], 1, 2), lerp(p0[1], p1[1], 1, 2), lerp(p0[2], p1[2], 1, 2)];
            let cp = [p0, p1, p2, p3];
            let cbits = u32::from_le_bytes([b[12], b[13], b[14], b[15]]);
            for j in 0..4 {
                for i in 0..4 {
                    let (px, py) = (tx * 4 + i, ty * 4 + j);
                    if px < w && py < h {
                        let k = j * 4 + i;
                        let rgb = cp[((cbits >> (k * 2)) & 3) as usize];
                        let a = ap[((abits >> (k * 3)) & 7) as usize];
                        let o = (py * w + px) * 4;
                        out[o..o + 4].copy_from_slice(&[rgb[0], rgb[1], rgb[2], a]);
                    }
                }
            }
        }
    }
    out
}

#[test]
fn bc_decodes_for_gpus_without_bc() {
    let (_dir, _db, job) = compressed_texture(true);
    let mut t = read(&job.cache, &job).unwrap();
    assert_eq!(t.format, TextureFormat::Bc3);
    let top = t.mips[0].clone();
    assert!(import::decode_bc(&mut t));
    assert!(t.format == TextureFormat::Rgba8 && t.mips.is_empty() && t.rgba.len() == 64 * 64 * 4);
    let want = reference_decode_bc3(&top, 64, 64);
    let max_diff = t.rgba.iter().zip(&want).map(|(&a, &b)| a.abs_diff(b)).max().unwrap_or(0);
    assert!(max_diff <= 1, "decoded BC3 diverged by {max_diff}");
    assert!(!import::decode_bc(&mut t), "RGBA8 is not BC");
}
