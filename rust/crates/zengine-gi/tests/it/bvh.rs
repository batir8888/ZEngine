//! The BVH finds what a brute-force test of every triangle finds.

use zengine_gi::bvh::{Bvh, Triangle};
use zengine_gi::trace::{Rng, sphere};
use zengine_math::Vec3;

fn brute(tris: &[Triangle], o: Vec3, d: Vec3) -> Option<(f32, u32)> {
    let mut best: Option<(f32, u32)> = None;
    for (i, t) in tris.iter().enumerate() {
        let e1 = t.p[1] - t.p[0];
        let e2 = t.p[2] - t.p[0];
        let p = d.cross(e2);
        let det = e1.dot(p);
        if det.abs() < 1e-12 {
            continue;
        }
        let s = o - t.p[0];
        let u = s.dot(p) / det;
        let q = s.cross(e1);
        let v = d.dot(q) / det;
        let dist = e2.dot(q) / det;
        if (0.0..=1.0).contains(&u) && v >= 0.0 && u + v <= 1.0 && dist > 1e-5 && best.is_none_or(|b| dist < b.0) {
            best = Some((dist, i as u32));
        }
    }
    best
}

#[test]
fn closest_and_any_hit_match_brute_force() {
    let mut rng = Rng::new(7);
    let mut r = |s: f32| (rng.float() - 0.5) * s;
    let tris: Vec<Triangle> = (0..2000)
        .map(|_| {
            let c = Vec3::new(r(40.0), r(40.0), r(40.0));
            Triangle {
                p: [
                    c + Vec3::new(r(3.0), r(3.0), r(3.0)),
                    c + Vec3::new(r(3.0), r(3.0), r(3.0)),
                    c + Vec3::new(r(3.0), r(3.0), r(3.0)),
                ],
            }
        })
        .collect();
    let bvh = Bvh::new(tris.clone());
    let mut rng = Rng::new(11);
    let mut hits = 0;
    for _ in 0..500 {
        let o = Vec3::new((rng.float() - 0.5) * 50.0, (rng.float() - 0.5) * 50.0, (rng.float() - 0.5) * 50.0);
        let d = sphere(rng.float(), rng.float());
        let a = bvh.closest(o, d, f32::MAX).map(|h| (h.t, h.tri));
        let b = brute(&tris, o, d);
        match (a, b) {
            (Some(a), Some(b)) => {
                assert!((a.0 - b.0).abs() < 1e-3, "{a:?} vs {b:?}");
                hits += 1;
                assert!(bvh.occluded(o, d, b.0 + 0.01));
                assert!(!bvh.occluded(o, d, b.0 * 0.99), "nothing is nearer than the closest hit");
            }
            (None, None) => assert!(!bvh.occluded(o, d, f32::MAX)),
            _ => panic!("bvh {a:?}, brute force {b:?}"),
        }
    }
    assert!(hits > 50, "only {hits} rays hit anything");
}
