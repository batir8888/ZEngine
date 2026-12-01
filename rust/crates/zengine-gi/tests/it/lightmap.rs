//! Lightmap UVs and layout: charts in the unit square that do not overlap, every renderer a rectangle of an atlas
//! sized by its area, texels on its surface; lightmaps survive the JSON round trip.

use std::sync::Arc;

use zengine_assets::{AssetDatabase, create_builtin_mesh};
use zengine_gi::lightmap::layout;
use zengine_gi::unwrap::unwrap;
use zengine_gi::{
    BakeJob, BakeScene, BakeSettings, LightingData, Lightmap, LightmapTarget, ProbeSum, RayTracer, Texel, TexelSum,
    TracePass, TracerFactory,
};
use zengine_math::{Mat4, Vec3};

/// Twice the signed area of a 2D triangle.
fn area2(a: [f32; 2], b: [f32; 2], c: [f32; 2]) -> f32 {
    (b[0] - a[0]) * (c[1] - a[1]) - (c[0] - a[0]) * (b[1] - a[1])
}

#[test]
fn charts_fill_the_unit_square_without_overlapping() {
    for name in ["Cube", "Sphere", "Cylinder", "Plane"] {
        let mesh = create_builtin_mesh(name).unwrap();
        let u = unwrap(&mesh, 0.01);
        assert_eq!(u.indices.len(), mesh.indices.len(), "{name}: every triangle keeps its place");
        assert_eq!(u.remap.len(), u.uv2.len());
        assert!(u.remap.iter().all(|&v| (v as usize) < mesh.vertices.len()));
        assert!(u.uv2.iter().all(|p| (0.0..=1.0).contains(&p.x) && (0.0..=1.0).contains(&p.y)), "{name}");
        assert!(u.coverage > 0.2 && u.coverage <= 1.0, "{name}: coverage {}", u.coverage);
        // No two triangles cover the same point: sample a grid, count covering triangles.
        let uv: Vec<[f32; 2]> = u.uv2.iter().map(|p| [p.x, p.y]).collect();
        let mut overlaps = 0;
        for gy in 0..64 {
            for gx in 0..64 {
                let p = [(gx as f32 + 0.5) / 64.0, (gy as f32 + 0.5) / 64.0];
                let hits = u
                    .indices
                    .as_chunks::<3>()
                    .0
                    .iter()
                    .filter(|t| {
                        let (a, b, c) = (uv[t[0] as usize], uv[t[1] as usize], uv[t[2] as usize]);
                        let d = area2(a, b, c);
                        if d.abs() < 1e-12 {
                            return false;
                        }
                        let (w1, w2) = (area2(a, p, c) / d, area2(a, b, p) / d);
                        w1 > 1e-4 && w2 > 1e-4 && w1 + w2 < 1.0 - 1e-4
                    })
                    .count();
                if hits > 1 {
                    overlaps += 1;
                }
            }
        }
        assert_eq!(overlaps, 0, "{name}: charts overlap");
    }
}

#[test]
fn renderers_get_rectangles_by_area() {
    let cube = Arc::new(create_builtin_mesh("Cube").unwrap());
    let target = |object, scale: f32| LightmapTarget {
        object,
        mesh_ref: "builtin:Cube".into(),
        mesh: cube.clone(),
        world: Mat4::from_scale(Vec3::new(scale, scale, scale)),
        scale: 1.0,
    };
    let l = layout(&[target(1, 1.0), target(2, 4.0)], 8.0, 512);
    assert_eq!(l.entries.len(), 2);
    let side = |o| l.entries.iter().find(|e| e.object == o).unwrap().rect[2] as f32;
    // Four times the size: four times the texels along a side (within rounding).
    assert!((side(2) / side(1) - 4.0).abs() < 0.3, "{} vs {}", side(2), side(1));
    // Rectangles of an atlas do not overlap.
    let (a, b) = (&l.entries[0].rect, &l.entries[1].rect);
    let apart = a[0] + a[2] <= b[0] || b[0] + b[2] <= a[0] || a[1] + a[3] <= b[1] || b[1] + b[3] <= a[1];
    assert!(apart || l.entries[0].atlas != l.entries[1].atlas, "{a:?} {b:?}");
    // Every texel is on the cube's surface.
    for t in &l.texels {
        let half = if t.position.length() > 1.5 { 2.0 } else { 0.5 };
        let m = t.position.x.abs().max(t.position.y.abs()).max(t.position.z.abs());
        assert!((m - half).abs() < 0.05, "{:?}", t.position);
    }
    assert!(l.texels.len() > 100);
}

#[test]
fn lightmaps_bake_and_round_trip() {
    let mut db = AssetDatabase::new();
    let s = zengine_scene::Scene::new();
    let cube = Arc::new(create_builtin_mesh("Cube").unwrap());
    let target =
        LightmapTarget { object: 7, mesh_ref: "builtin:Cube".into(), mesh: cube, world: Mat4::IDENTITY, scale: 1.0 };
    let mut scene = BakeScene::from_scene(&mut db, &s);
    scene.ambient = [0.5, 0.5, 0.5];
    struct ConstantTracer;
    impl RayTracer for ConstantTracer {
        fn trace_probes(&mut self, _: &[Vec3], _: &TracePass<'_>, _: &mut [ProbeSum]) -> Result<bool, String> {
            Ok(true)
        }
        fn trace_texels(&mut self, at: &[Texel], pass: &TracePass<'_>, sums: &mut [TexelSum]) -> Result<bool, String> {
            (pass.advance)(at.len());
            for s in sums.iter_mut() {
                for ch in &mut s.sum {
                    *ch += 0.4 * pass.rays as f64;
                }
                s.rays += pass.rays;
            }
            Ok(true)
        }
    }
    let tracer: TracerFactory = Box::new(|_| Ok(Box::new(ConstantTracer)));
    let mut job = BakeJob::start(
        scene,
        &[],
        &[target],
        BakeSettings { lightmap_samples: 16, passes: 1, texels_per_unit: 16.0, ..Default::default() },
        tracer,
    );
    job.wait();
    let data = job.take_result().unwrap();
    assert_eq!(data.renderers.len(), 1);
    assert_eq!(data.renderers[0].object, 7);
    let lm = &data.lightmaps[0];
    assert_eq!(lm.texels.len(), (lm.width * lm.height) as usize);
    // An open cube under the ambient light: every covered texel gets about the ambient light of its side.
    let lit = lm.texels.iter().filter(|t| t[0] > 0.2).count();
    assert!(lit > 100, "{lit} lit texels");
    assert!(lm.texels.iter().all(|t| t[0] <= 0.5 + 0.1));
    let back = LightingData::from_json(&data.to_json()).unwrap();
    assert_eq!(back, *data);
    // The packed form builds ship: the same data with the lightmaps rounded to half floats, as the GPU gets them.
    let packed = data.to_packed();
    assert!(packed.starts_with(zengine_gi::data::PACKED_MAGIC));
    let back = LightingData::from_bytes(&packed).unwrap();
    let mut halfs = (*data).clone();
    for t in halfs.lightmaps.iter_mut().flat_map(|l| l.texels.iter_mut()).flatten() {
        *t = zengine_math::f32_from_f16(zengine_math::f16_bits(*t));
    }
    assert_eq!(back, halfs);
    assert_eq!(LightingData::from_bytes(data.to_json().to_string().as_bytes()).unwrap(), *data);
    assert!(LightingData::from_bytes(&packed[..packed.len() / 2]).is_none());
    // What players read of it: the data without the texels, then the atlases from the file one at a time.
    let light = LightingData::from_reader_light(&packed[..]).unwrap();
    assert_eq!(
        (&light.probe_grids, &light.renderers, &light.mesh_uvs),
        (&back.probe_grids, &back.renderers, &back.mesh_uvs)
    );
    let sizes = |d: &LightingData| d.lightmaps.iter().map(|l| (l.width, l.height)).collect::<Vec<_>>();
    assert_eq!(sizes(&light), sizes(&back));
    assert!(light.lightmaps.iter().all(|l| l.texels.is_empty()));
    let atlases = |bytes: &[u8]| {
        let mut atlases = Vec::new();
        let read = LightingData::read_atlases(bytes, |width, height, halfs| {
            let texels: Vec<[f32; 3]> = halfs.texels().collect();
            let rgb9e5: Vec<u8> = texels.iter().flat_map(|t| zengine_math::rgb9e5(*t).to_le_bytes()).collect();
            assert_eq!(halfs.rgb9e5_bytes(), rgb9e5);
            atlases.push(Lightmap { width, height, texels });
            true
        });
        read.then_some(atlases)
    };
    assert_eq!(atlases(&packed).unwrap(), back.lightmaps);
    assert_eq!(atlases(data.to_json().to_string().as_bytes()).unwrap(), back.lightmaps, "the JSON form, in halfs");
    // Cut short: no data, and the atlas cut through is not handed over.
    assert!(LightingData::from_reader_light(&packed[..packed.len() - 1]).is_none());
    let cut = atlases(&packed[..packed.len() / 3]);
    assert!(cut.is_none(), "{:?}", cut.map(|a| a.len()));
}
