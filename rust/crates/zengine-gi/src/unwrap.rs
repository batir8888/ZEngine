//! Lightmap UVs (a second UV set): charts of connected triangles facing the same major axis, each projected flat
//! onto that axis, packed into the unit square with gaps between them.

use zengine_assets::Mesh;
use zengine_core::FastMap;
use zengine_math::{Vec2, Vec3};

/// A mesh with lightmap UVs: vertices split where charts meet (`remap`: original vertex of each new one),
/// triangles over the new vertices, UVs in 0..1.
#[derive(Clone, Debug, PartialEq)]
pub struct Unwrap {
    pub remap: Vec<u32>,
    pub indices: Vec<u32>,
    pub uv2: Vec<Vec2>,
    /// Part of the unit square the charts cover (their area over the square's).
    pub coverage: f32,
}

/// Disjoint sets of triangles.
fn find(p: &mut [u32], mut x: u32) -> u32 {
    while p[x as usize] != x {
        p[x as usize] = p[p[x as usize] as usize];
        x = p[x as usize];
    }
    x
}

/// Positions as integer keys (vertices split for normals or UVs still join charts).
fn key(p: Vec3) -> [i64; 3] {
    [p.x, p.y, p.z].map(|c| (c * 1e4).round() as i64)
}

/// Which of the six axis directions a normal faces most.
fn axis_of(n: Vec3) -> usize {
    let a = [n.x.abs(), n.y.abs(), n.z.abs()];
    let i = if a[0] >= a[1] && a[0] >= a[2] {
        0
    } else if a[1] >= a[2] {
        1
    } else {
        2
    };
    i * 2 + usize::from(n[i] < 0.0)
}

/// A point on the plane of axis direction `axis` (seen from outside, not mirrored).
fn project(p: Vec3, axis: usize) -> Vec2 {
    match axis {
        0 => Vec2::new(-p.z, p.y),
        1 => Vec2::new(p.z, p.y),
        2 => Vec2::new(p.x, -p.z),
        3 => Vec2::new(p.x, p.z),
        4 => Vec2::new(p.x, p.y),
        _ => Vec2::new(-p.x, p.y),
    }
}

struct Chart {
    tris: Vec<u32>,
    axis: usize,
    min: Vec2,
    size: Vec2,
}

/// Lightmap UVs of `mesh` (one chart per connected, similarly facing group of triangles). `padding` is the gap
/// around each chart as a part of the square's side.
pub fn unwrap(mesh: &Mesh, padding: f32) -> Unwrap {
    let tris = mesh.indices.as_chunks::<3>().0;
    let pos = |i: u32| mesh.vertices[i as usize].position;
    let axes: Vec<usize> = tris.iter().map(|t| axis_of((pos(t[1]) - pos(t[0])).cross(pos(t[2]) - pos(t[0])))).collect();
    // Join triangles of the same axis that share an edge.
    let mut parent: Vec<u32> = (0..tris.len() as u32).collect();
    let mut edges: FastMap<([i64; 3], [i64; 3], usize), u32> =
        FastMap::with_capacity_and_hasher(tris.len() * 3, Default::default());
    for (ti, t) in tris.iter().enumerate() {
        for e in 0..3 {
            let (a, b) = (key(pos(t[e])), key(pos(t[(e + 1) % 3])));
            let k = if a < b { (a, b, axes[ti]) } else { (b, a, axes[ti]) };
            match edges.get(&k) {
                Some(&other) => {
                    let (x, y) = (find(&mut parent, ti as u32), find(&mut parent, other));
                    parent[x as usize] = y;
                }
                None => {
                    edges.insert(k, ti as u32);
                }
            }
        }
    }
    let mut by_root: FastMap<u32, usize> = FastMap::default();
    let mut charts: Vec<Chart> = Vec::new();
    for ti in 0..tris.len() as u32 {
        let r = find(&mut parent, ti);
        let c = *by_root.entry(r).or_insert_with(|| {
            charts.push(Chart {
                tris: Vec::new(),
                axis: axes[ti as usize],
                min: Vec2::new(0.0, 0.0),
                size: Vec2::new(0.0, 0.0),
            });
            charts.len() - 1
        });
        charts[c].tris.push(ti);
    }
    let mut area = 0.0f32;
    for c in &mut charts {
        let (mut lo, mut hi) = (Vec2::new(f32::MAX, f32::MAX), Vec2::new(f32::MIN, f32::MIN));
        for &t in &c.tris {
            for &v in &tris[t as usize] {
                let q = project(pos(v), c.axis);
                lo = Vec2::new(lo.x.min(q.x), lo.y.min(q.y));
                hi = Vec2::new(hi.x.max(q.x), hi.y.max(q.y));
            }
            let t = &tris[t as usize];
            let (a, b, cc) = (project(pos(t[0]), c.axis), project(pos(t[1]), c.axis), project(pos(t[2]), c.axis));
            area += (((b.x - a.x) * (cc.y - a.y) - (cc.x - a.x) * (b.y - a.y)) * 0.5).abs();
        }
        c.min = lo;
        c.size = Vec2::new((hi.x - lo.x).max(1e-6), (hi.y - lo.y).max(1e-6));
    }
    // Shelves of charts, tallest first, in a square that grows until they fit.
    let mut order: Vec<usize> = (0..charts.len()).collect();
    order.sort_by(|&a, &b| charts[b].size.y.total_cmp(&charts[a].size.y));
    let boxes: f32 = charts.iter().map(|c| c.size.x * c.size.y).sum();
    let widest = charts.iter().map(|c| c.size.x.max(c.size.y)).fold(0.0f32, f32::max);
    let mut side = boxes.sqrt().max(widest) * 1.05;
    let placed = loop {
        let pad = side * padding;
        let mut at = Vec::with_capacity(charts.len());
        let (mut x, mut y, mut shelf) = (pad, pad, 0.0f32);
        let mut fits = true;
        for &c in &order {
            let s = charts[c].size;
            if x + s.x + pad > side {
                x = pad;
                y += shelf + pad;
                shelf = 0.0;
            }
            if x + s.x + pad > side || y + s.y + pad > side {
                fits = false;
                break;
            }
            at.push((c, Vec2::new(x, y)));
            x += s.x + pad;
            shelf = shelf.max(s.y);
        }
        if fits {
            break at;
        }
        side *= 1.08;
    };
    let mut out = Unwrap {
        remap: Vec::new(),
        indices: Vec::with_capacity(mesh.indices.len()),
        uv2: Vec::new(),
        coverage: area / (side * side),
    };
    let mut tri_uv: Vec<[u32; 3]> = vec![[0; 3]; tris.len()];
    for (c, offset) in placed {
        let chart = &charts[c];
        let mut vmap: FastMap<u32, u32> = FastMap::default();
        for &t in &chart.tris {
            for (k, &v) in tris[t as usize].iter().enumerate() {
                let n = *vmap.entry(v).or_insert_with(|| {
                    let q = project(pos(v), chart.axis);
                    out.remap.push(v);
                    out.uv2
                        .push(Vec2::new((q.x - chart.min.x + offset.x) / side, (q.y - chart.min.y + offset.y) / side));
                    (out.remap.len() - 1) as u32
                });
                tri_uv[t as usize][k] = n;
            }
        }
    }
    for t in tri_uv {
        out.indices.extend(t);
    }
    out
}
