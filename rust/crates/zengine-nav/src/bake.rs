//! Baking (C++ `NavigationSystem::Bake` / `Save` / `Load`): collects the triangles of a surface's geometry,
//! rasterizes them into columns of solid spans, keeps the floors with enough head room, applies modifier volumes and
//! erodes the result by the agent radius.

use std::collections::VecDeque;
use std::f32::consts::{PI, TAU};
use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

use zengine_assets::{AssetDatabase, Mesh};
use zengine_core::files::{read_text_file, write_text_file};
use zengine_core::{Json, ObjectId};
use zengine_math::{Aabb, DEG2RAD, Mat4, Vec2, Vec3, cross};
use zengine_scene::components::{
    BoxCollider, BoxCollider2D, CapsuleCollider, CapsuleCollider2D, CircleCollider2D, EdgeCollider2D, MeshCollider,
    MeshRenderer, PolygonCollider2D, SphereCollider, SpriteRenderer, Terrain, TilemapCollider2D, points2d,
};
use zengine_scene::{Component, Scene};

use crate::{
    NAV_AREA_NOT_WALKABLE, NavMeshAgent, NavMeshData, NavMeshModifier, NavMeshModifierVolume, NavMeshSurface, NavSpan,
};

/// Floor "height" of a span with nothing above it.
const NO_CEILING: f32 = 1e9;

struct Tri {
    v: [Vec3; 3],
    area: i32,
}

/// The first component of type `T` on `go` when it is enabled (C++ `GetComponent<T>()` + `enabled`).
pub(crate) fn enabled_component<T: Component>(scene: &Scene, go: ObjectId) -> Option<(ObjectId, &T)> {
    let id = scene.find_component::<T>(go)?;
    if !scene.component(id)?.enabled {
        return None;
    }
    Some((id, scene.get_as::<T>(id)?))
}

fn add_mesh(mesh: &Mesh, m: &Mat4, area: i32, out: &mut Vec<Tri>) {
    for t in mesh.indices.as_chunks::<3>().0 {
        let v = |k: usize| m.transform_point(mesh.vertices[t[k] as usize].position);
        out.push(Tri { v: [v(0), v(1), v(2)], area });
    }
}

/// Corner `i` (bits: +x, +y, +z) of a box around `c` with half size `h`.
pub(crate) fn box_corner(c: Vec3, h: Vec3, i: usize) -> Vec3 {
    Vec3::new(
        c.x + if i & 1 != 0 { h.x } else { -h.x },
        c.y + if i & 2 != 0 { h.y } else { -h.y },
        c.z + if i & 4 != 0 { h.z } else { -h.z },
    )
}

fn add_box(c: Vec3, s: Vec3, m: &Mat4, area: i32, out: &mut Vec<Tri>) {
    const F: [[usize; 3]; 12] = [
        [0, 1, 3],
        [0, 3, 2],
        [4, 6, 7],
        [4, 7, 5],
        [0, 4, 5],
        [0, 5, 1],
        [2, 3, 7],
        [2, 7, 6],
        [0, 2, 6],
        [0, 6, 4],
        [1, 5, 7],
        [1, 7, 3],
    ];
    let p: [Vec3; 8] = std::array::from_fn(|i| m.transform_point(box_corner(c, s * 0.5, i)));
    out.extend(F.iter().map(|t| Tri { v: t.map(|k| p[k]), area }));
}

/// Sphere (stretch = 0) or capsule (the halves move apart by `stretch`).
fn add_round(c: Vec3, r: f32, stretch: f32, m: &Mat4, area: i32, out: &mut Vec<Tri>) {
    const SEG: i32 = 12;
    const RINGS: i32 = 8;
    let pt = |ring: i32, s: i32| {
        let (th, ph) = (ring as f32 / RINGS as f32 * PI, s as f32 / SEG as f32 * TAU);
        let mut p = Vec3::new(th.sin() * ph.cos() * r, th.cos() * r, th.sin() * ph.sin() * r);
        p.y += if ring <= RINGS / 2 { stretch } else { -stretch };
        m.transform_point(p + c)
    };
    for ring in 0..RINGS {
        for s in 0..SEG {
            let (a, b, cc, d) = (pt(ring, s), pt(ring + 1, s), pt(ring + 1, s + 1), pt(ring, s + 1));
            out.push(Tri { v: [a, b, cc], area });
            out.push(Tri { v: [a, cc, d], area });
        }
    }
}

fn is_under(scene: &Scene, go: ObjectId, root: ObjectId) -> bool {
    go == root || scene.is_descendant_of(go, root)
}

/// The triangles a surface bakes, and (for `collect_objects == 1`) its volume in world space.
fn collect_geometry(
    db: &mut AssetDatabase,
    scene: &mut Scene,
    surface: &NavMeshSurface,
    root: ObjectId,
    out: &mut Vec<Tri>,
) -> Aabb {
    let mut volume = Aabb::default();
    if surface.collect_objects == 1 {
        let m = scene.local_to_world(root);
        for i in 0..8 {
            volume.encapsulate_point(m.transform_point(box_corner(surface.center, surface.size * 0.5, i)));
        }
    }
    let objects = scene.objects().to_vec();
    for go in objects {
        if !scene.active_in_hierarchy(go) {
            continue;
        }
        let layer = scene.get(go).map_or(0, |o| o.layer);
        if (surface.layer_mask as u32) & (1u32 << (layer & 31)) == 0 {
            continue;
        }
        if surface.collect_objects == 2 && !is_under(scene, go, root) {
            continue;
        }
        // Agents move; they are not walkable geometry.
        if scene.find_component::<NavMeshAgent>(go).is_some() {
            continue;
        }
        let mut area = surface.default_area;
        let mut ignore = false;
        let mut t = Some(go);
        while let Some(o) = t {
            t = scene.transform(o).parent();
            let Some((_, m)) = enabled_component::<NavMeshModifier>(scene, o) else { continue };
            if o != go && !m.apply_to_children {
                continue;
            }
            ignore |= m.ignore_from_build;
            if m.override_area {
                area = m.area;
            }
            break;
        }
        if ignore {
            continue;
        }
        let before = out.len();
        let m = scene.local_to_world(go);
        if surface.use_geometry == 0 {
            if let Some((_, mr)) = enabled_component::<MeshRenderer>(scene, go)
                && let Some(mesh) = db.load_mesh(&mr.mesh)
            {
                add_mesh(&mesh, &m, area, out);
            }
        } else {
            if let Some((_, c)) = enabled_component::<BoxCollider>(scene, go)
                && !c.base.is_trigger
            {
                add_box(c.base.center, c.size, &m, area, out);
            }
            if let Some((_, c)) = enabled_component::<SphereCollider>(scene, go)
                && !c.base.is_trigger
            {
                add_round(c.base.center, c.radius, 0.0, &m, area, out);
            }
            if let Some((_, c)) = enabled_component::<CapsuleCollider>(scene, go)
                && !c.base.is_trigger
            {
                add_round(c.base.center, c.radius, (c.height * 0.5 - c.radius).max(0.0), &m, area, out);
            }
            if let Some((_, c)) = enabled_component::<MeshCollider>(scene, go)
                && !c.base.is_trigger
            {
                let mut r = c.mesh.clone();
                if r.is_empty()
                    && let Some(mr) = scene.get_component::<MeshRenderer>(go)
                {
                    r = mr.mesh.clone();
                }
                if let Some(mesh) = db.load_mesh(&r) {
                    add_mesh(&mesh, &m, area, out);
                }
            }
        }
        if let Some(tid) = enabled_component::<Terrain>(scene, go).map(|(id, _)| id)
            && let Some(terrain) = scene.get_as_mut::<Terrain>(tid)
        {
            let mesh = db.terrain_mesh(tid, terrain);
            add_mesh(&mesh, &m, area, out);
        }
        if surface.collect_objects == 1 {
            // Keep triangles touching the volume.
            let kept: Vec<Tri> = out
                .drain(before..)
                .filter(|t| {
                    let mut b = Aabb::default();
                    t.v.iter().for_each(|v| b.encapsulate_point(*v));
                    !(b.max.x < volume.min.x
                        || b.min.x > volume.max.x
                        || b.max.y < volume.min.y
                        || b.min.y > volume.max.y
                        || b.max.z < volume.min.z
                        || b.min.z > volume.max.z)
                })
                .collect();
            out.extend(kept);
        }
    }
    volume
}

/// Splits a convex polygon by the plane coord[axis] = d into the part below and the part above (axis 0 = x,
/// otherwise z).
fn divide_poly(input: &[Vec3], below: &mut Vec<Vec3>, above: &mut Vec<Vec3>, d: f32, axis: usize) {
    below.clear();
    above.clear();
    let coord = |v: &Vec3| if axis == 0 { v.x } else { v.z };
    let n = input.len();
    let mut j = n - 1;
    for i in 0..n {
        let (di, dj) = (d - coord(&input[i]), d - coord(&input[j]));
        let (ina, inb) = (dj >= 0.0, di >= 0.0);
        if ina != inb {
            let s = dj / (dj - di);
            let p = input[j] + (input[i] - input[j]) * s;
            below.push(p);
            above.push(p);
            if di > 0.0 {
                below.push(input[i]);
            } else if di < 0.0 {
                above.push(input[i]);
            }
        } else {
            if di >= 0.0 {
                below.push(input[i]);
                if di != 0.0 {
                    j = i;
                    continue;
                }
            }
            above.push(input[i]);
        }
        j = i;
    }
}

#[derive(Clone, Copy)]
struct Solid {
    smin: i32,
    smax: i32,
    /// 0 = not walkable, else area id + 1.
    area: u8,
}

/// Inserts a solid span into a sorted column in place, merging the ones it overlaps without allocating a new `Vec`.
fn add_solid(col: &mut Vec<Solid>, mut n: Solid, merge_threshold: i32) {
    let mut first = 0usize;
    while first < col.len() && col[first].smax < n.smin {
        first += 1;
    }
    if first == col.len() {
        col.push(n);
        return;
    }
    if col[first].smin > n.smax {
        col.insert(first, n);
        return;
    }
    let mut last = first;
    while last < col.len() && col[last].smin <= n.smax {
        let s = col[last];
        // Overlap: merge, keeping the walkable flag of the higher top (both when the tops are close).
        if (s.smax - n.smax).abs() <= merge_threshold {
            n.area = n.area.max(s.area);
        } else if s.smax > n.smax {
            n.area = s.area;
        }
        n.smin = n.smin.min(s.smin);
        n.smax = n.smax.max(s.smax);
        last += 1;
    }
    col[first] = n;
    if last > first + 1 {
        col.drain(first + 1..last);
    }
}

/// Bakes the geometry of a NavMeshSurface (`surface` is the component id). Returns `None` when there is nothing
/// walkable; `report` receives a one-line summary. The result is not stored on the component (see
/// [`crate::set_surface_data`]).
pub fn bake(
    db: &mut AssetDatabase,
    scene: &mut Scene,
    surface: ObjectId,
    report: Option<&mut String>,
) -> Option<Arc<NavMeshData>> {
    let t0 = Instant::now();
    let mut report = report;
    let surf = scene.get_as::<NavMeshSurface>(surface)?.clone();
    let root = scene.component_owner(surface)?;
    if surf.build.is_2d {
        return bake_2d(db, scene, &surf, root, report, t0);
    }
    let mut tris = Vec::new();
    let volume = collect_geometry(db, scene, &surf, root, &mut tris);
    if tris.is_empty() {
        if let Some(r) = report {
            *r = "No geometry to bake".into();
        }
        return None;
    }
    let mut bs = surf.build;
    bs.agent_radius = bs.agent_radius.max(0.01);
    let mut data = NavMeshData::new();
    data.settings = bs;
    let mut cs = if bs.cell_size > 0.0 { bs.cell_size } else { (bs.agent_radius / 3.0).max(0.05) };
    let ch = bs.cell_height.max(0.01);
    let mut b = Aabb::default();
    for t in &tris {
        t.v.iter().for_each(|v| b.encapsulate_point(*v));
    }
    if surf.collect_objects == 1 {
        b.min = b.min.max(volume.min);
        b.max = b.max.min(volume.max);
    }
    b.min -= Vec3::new(cs, ch, cs);
    b.max += Vec3::new(cs, ch, cs);
    // Keep grids reasonable: coarser cells for huge levels.
    while (b.max.x - b.min.x) / cs * (b.max.z - b.min.z) / cs > 4.0e6 {
        cs *= 1.5;
    }
    let w = (((b.max.x - b.min.x) / cs).ceil() as i32).max(1);
    let d = (((b.max.z - b.min.z) / cs).ceil() as i32).max(1);
    let hmax = (((b.max.y - b.min.y) / ch).ceil() as i32).max(1);
    let mut cols: Vec<Vec<Solid>> = vec![Vec::new(); (w * d) as usize];
    let walkable_y = (bs.max_slope * DEG2RAD).cos();
    let merge = ((bs.step_height / ch).floor() as i32).max(1);

    // Pre-filter triangles and compute Z-band ranges once so rasterization can run in parallel across Z-bands.
    struct PrepTri {
        v: [Vec3; 3],
        area: u8,
        z0: i32,
        z1: i32,
    }
    let mut prep: Vec<PrepTri> = Vec::with_capacity(tris.len());
    for t in &tris {
        let n = cross(t.v[1] - t.v[0], t.v[2] - t.v[0]);
        let len = n.length();
        if len < 1e-12 {
            continue;
        }
        let walkable = (n.y / len).abs() >= walkable_y && t.area != NAV_AREA_NOT_WALKABLE;
        let area = if walkable { (t.area + 1) as u8 } else { 0 };
        let min_z = t.v[0].z.min(t.v[1].z).min(t.v[2].z);
        let max_z = t.v[0].z.max(t.v[1].z).max(t.v[2].z);
        let z0 = (((min_z - b.min.z) / cs).floor() as i32).clamp(0, d - 1);
        let z1 = (((max_z - b.min.z) / cs).floor() as i32).clamp(0, d - 1);
        prep.push(PrepTri { v: t.v, area, z0, z1 });
    }

    let rasterize_band = |z_begin: i32, z_end: i32, band_cols: &mut [Vec<Solid>]| {
        let (mut poly, mut row, mut rest, mut cell_poly, mut row_rest) =
            (Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new());
        let z_min_plane = b.min.z + z_begin as f32 * cs;
        for t in &prep {
            if t.z1 < z_begin || t.z0 >= z_end {
                continue;
            }
            poly.clear();
            poly.extend_from_slice(&t.v);
            let start_z = t.z0.max(z_begin);
            let stop_z = t.z1.min(z_end - 1);
            if t.z0 < z_begin {
                // Clip off the portion below `z_begin`.
                divide_poly(&poly, &mut row, &mut rest, z_min_plane, 2);
                std::mem::swap(&mut poly, &mut rest);
            }
            for z in start_z..=stop_z {
                if poly.len() < 3 {
                    break;
                }
                divide_poly(&poly, &mut row, &mut rest, b.min.z + (z + 1) as f32 * cs, 2);
                std::mem::swap(&mut poly, &mut rest);
                if row.len() < 3 {
                    continue;
                }
                let (mut rmin_x, mut rmax_x) = (f32::MAX, -f32::MAX);
                for v in &row {
                    rmin_x = rmin_x.min(v.x);
                    rmax_x = rmax_x.max(v.x);
                }
                let x0 = (((rmin_x - b.min.x) / cs).floor() as i32).clamp(0, w - 1);
                let x1 = (((rmax_x - b.min.x) / cs).floor() as i32).clamp(0, w - 1);
                let row_offset = ((z - z_begin) * w) as usize;
                for x in x0..=x1 {
                    if row.len() < 3 {
                        break;
                    }
                    divide_poly(&row, &mut cell_poly, &mut row_rest, b.min.x + (x + 1) as f32 * cs, 0);
                    std::mem::swap(&mut row, &mut row_rest);
                    if cell_poly.len() < 3 {
                        continue;
                    }
                    let (mut ymin, mut ymax) = (f32::MAX, -f32::MAX);
                    for v in &cell_poly {
                        ymin = ymin.min(v.y);
                        ymax = ymax.max(v.y);
                    }
                    let smin = (((ymin - b.min.y) / ch).floor() as i32).clamp(0, hmax);
                    let smax = (((ymax - b.min.y) / ch).ceil() as i32).clamp(smin + 1, hmax + 1);
                    add_solid(&mut band_cols[row_offset + x as usize], Solid { smin, smax, area: t.area }, merge);
                }
            }
        }
    };

    if d >= 16 && prep.len() >= 128 && !cfg!(target_os = "emscripten") {
        let threads = zengine_platform::JobSystem::get().worker_count().max(1) as i32;
        let bands = (threads * 2).min(d).max(1);
        let rows_per_band = (d + bands - 1) / bands;
        let num_bands = ((d + rows_per_band - 1) / rows_per_band) as usize;
        let cols_ptr = cols.as_mut_ptr() as usize;
        zengine_platform::JobSystem::get().parallel_for(num_bands, |bi| {
            let z_begin = bi as i32 * rows_per_band;
            let z_end = (z_begin + rows_per_band).min(d);
            if z_begin >= z_end {
                return;
            }
            let start = (z_begin * w) as usize;
            let len = ((z_end - z_begin) * w) as usize;
            // SAFETY: each band owns a disjoint slice of `cols`.
            let slice = unsafe { std::slice::from_raw_parts_mut((cols_ptr as *mut Vec<Solid>).add(start), len) };
            rasterize_band(z_begin, z_end, slice);
        });
    } else {
        rasterize_band(0, d, &mut cols);
    }

    // Floors with enough head room.
    let ncols = (w * d) as usize;
    data.origin = b.min;
    data.width = w;
    data.depth = d;
    data.cell = cs;
    data.columns = vec![0; ncols + 1];
    for (c, v) in cols.iter().enumerate() {
        data.columns[c] = data.spans.len() as u32;
        for (i, s) in v.iter().enumerate() {
            if s.area == 0 {
                continue;
            }
            let y = b.min.y + s.smax as f32 * ch;
            let top = v.get(i + 1).map_or(NO_CEILING, |n| b.min.y + n.smin as f32 * ch);
            if top - y < bs.agent_height {
                continue;
            }
            data.spans.push(NavSpan { y, top, area: s.area - 1 });
        }
    }
    data.columns[ncols] = data.spans.len() as u32;

    // Modifier volumes paint areas (Not Walkable removes the cells), culled to each volume's grid AABB.
    let mut keep = vec![true; data.spans.len()];
    for (vid, mv) in scene.iter::<NavMeshModifierVolume>() {
        let Some(e) = scene.component(vid) else { continue };
        if !e.enabled || !scene.active_in_hierarchy(e.owner) {
            continue;
        }
        let world = scene.local_to_world(e.owner);
        let inv = world.inverse();
        let h = mv.size * 0.5;
        let mut vmin = Vec3::new(f32::MAX, f32::MAX, f32::MAX);
        let mut vmax = Vec3::new(-f32::MAX, -f32::MAX, -f32::MAX);
        for i in 0..8 {
            let corner = world.transform_point(box_corner(mv.center, h, i));
            vmin = vmin.min(corner);
            vmax = vmax.max(corner);
        }
        let x0 = (((vmin.x - data.origin.x) / cs).floor() as i32).clamp(0, w - 1);
        let x1 = (((vmax.x - data.origin.x) / cs).floor() as i32).clamp(0, w - 1);
        let z0 = (((vmin.z - data.origin.z) / cs).floor() as i32).clamp(0, d - 1);
        let z1 = (((vmax.z - data.origin.z) / cs).floor() as i32).clamp(0, d - 1);
        if vmin.x > data.origin.x + w as f32 * cs
            || vmax.x < data.origin.x
            || vmin.z > data.origin.z + d as f32 * cs
            || vmax.z < data.origin.z
        {
            continue;
        }
        for z in z0..=z1 {
            let wz = data.origin.z + (z as f32 + 0.5) * cs;
            for x in x0..=x1 {
                let wx = data.origin.x + (x as f32 + 0.5) * cs;
                let c = data.column(x, z);
                for s in data.columns[c] as usize..data.columns[c + 1] as usize {
                    let wy = data.spans[s].y;
                    if wy < vmin.y || wy > vmax.y {
                        continue;
                    }
                    let p = inv.transform_point(Vec3::new(wx, wy, wz));
                    if (p.x - mv.center.x).abs() > h.x
                        || (p.y - mv.center.y).abs() > h.y
                        || (p.z - mv.center.z).abs() > h.z
                    {
                        continue;
                    }
                    if mv.area == NAV_AREA_NOT_WALKABLE {
                        keep[s] = false;
                    } else {
                        data.spans[s].area = mv.area as u8;
                    }
                }
            }
        }
    }
    // Erode by the agent radius: radius-bounded BFS using orthogonal links only (avoids double full `build_links`).
    let max_erode_steps = ((bs.agent_radius / cs) - 0.5).ceil() as i32;
    if max_erode_steps > 0 && !data.spans.is_empty() {
        let ortho = data.build_ortho_links();
        let n = data.spans.len();
        let mut dist = vec![i32::MAX; n];
        let mut q = VecDeque::new();
        for s in 0..n {
            if !keep[s] {
                continue;
            }
            let boundary = ortho[s].iter().any(|&t| t < 0 || !keep[t as usize]);
            if boundary {
                dist[s] = 0;
                if max_erode_steps > 1 {
                    q.push_back(s);
                }
            }
        }
        while let Some(s) = q.pop_front() {
            let next_d = dist[s] + 1;
            if next_d >= max_erode_steps {
                continue;
            }
            for &t in &ortho[s] {
                if t < 0 || !keep[t as usize] || dist[t as usize] <= next_d {
                    continue;
                }
                dist[t as usize] = next_d;
                if next_d + 1 < max_erode_steps {
                    q.push_back(t as usize);
                }
            }
        }
        for s in 0..n {
            if keep[s] && dist[s] < max_erode_steps {
                keep[s] = false;
            }
        }
    }
    // Compact and build full 8-direction links once.
    {
        let mut spans = Vec::new();
        let mut columns = vec![0u32; ncols + 1];
        for (c, col) in columns.iter_mut().take(ncols).enumerate() {
            *col = spans.len() as u32;
            for s in data.columns[c]..data.columns[c + 1] {
                if keep[s as usize] {
                    spans.push(data.spans[s as usize]);
                }
            }
        }
        columns[ncols] = spans.len() as u32;
        data.spans = spans;
        data.columns = columns;
        data.build_links();
    }
    data.surface = root;
    let ms = t0.elapsed().as_secs_f64() * 1000.0;
    if let Some(r) = report.as_deref_mut() {
        *r = format!(
            "{} triangles -> {} walkable cells ({w}x{d} grid, {cs:.2} m cells) in {ms:.0} ms",
            tris.len(),
            data.spans.len()
        );
    }
    if data.spans.is_empty() {
        if let Some(r) = report {
            r.push_str(" - nothing walkable");
        }
        return None;
    }
    Some(Arc::new(data))
}

/// Writes the `.navmesh` file (creating its folder).
pub fn save(data: &NavMeshData, file: &Path) -> bool {
    write_text_file(file, &(data.to_json().to_string() + "\n")).is_ok()
}

pub fn load(file: &Path) -> Option<Arc<NavMeshData>> {
    let text = read_text_file(file).ok()?;
    let j: Json = serde_json::from_str(&text).ok()?;
    NavMeshData::from_json(&j).map(Arc::new)
}

// ---- 2D XY navmesh baking (backlog 2D-5) ---------------------------------------------------------------

enum Shape2d {
    Polygon(Vec<Vec2>),
    Circle(Vec2, f32),
    Capsule(Vec2, Vec2, f32),
}

struct Obstacle2d {
    shape: Shape2d,
    area: i32,
}

fn shape_bounds_2d(s: &Shape2d) -> (Vec2, Vec2) {
    match s {
        Shape2d::Polygon(pts) => {
            let (mut lo, mut hi) = (Vec2::new(f32::MAX, f32::MAX), Vec2::new(-f32::MAX, -f32::MAX));
            for &p in pts {
                lo = Vec2::new(lo.x.min(p.x), lo.y.min(p.y));
                hi = Vec2::new(hi.x.max(p.x), hi.y.max(p.y));
            }
            (lo, hi)
        }
        Shape2d::Circle(c, r) => (Vec2::new(c.x - r, c.y - r), Vec2::new(c.x + r, c.y + r)),
        Shape2d::Capsule(a, b, r) => {
            (Vec2::new(a.x.min(b.x) - r, a.y.min(b.y) - r), Vec2::new(a.x.max(b.x) + r, a.y.max(b.y) + r))
        }
    }
}

fn point_in_poly_2d(p: Vec2, poly: &[Vec2]) -> bool {
    if poly.len() < 3 {
        return false;
    }
    let mut inside = false;
    let mut j = poly.len() - 1;
    for i in 0..poly.len() {
        let (a, b) = (poly[i], poly[j]);
        if (a.y > p.y) != (b.y > p.y) && p.x < (b.x - a.x) * (p.y - a.y) / (b.y - a.y) + a.x {
            inside = !inside;
        }
        j = i;
    }
    inside
}

fn dist_sq_point_segment_2d(p: Vec2, a: Vec2, b: Vec2) -> f32 {
    let ab = b - a;
    let len_sq = ab.x * ab.x + ab.y * ab.y;
    let t = if len_sq > 1e-12 { ((p.x - a.x) * ab.x + (p.y - a.y) * ab.y) / len_sq } else { 0.0 };
    let t = t.clamp(0.0, 1.0);
    let dx = p.x - (a.x + ab.x * t);
    let dy = p.y - (a.y + ab.y * t);
    dx * dx + dy * dy
}

fn segment_intersects_aabb_2d(a: Vec2, b: Vec2, lo: Vec2, hi: Vec2) -> bool {
    let d = b - a;
    let (mut tmin, mut tmax) = (0.0f32, 1.0f32);
    for (o, dir, mn, mx) in [(a.x, d.x, lo.x, hi.x), (a.y, d.y, lo.y, hi.y)] {
        if dir.abs() < 1e-9 {
            if o < mn || o > mx {
                return false;
            }
        } else {
            let inv = 1.0 / dir;
            let (mut t1, mut t2) = ((mn - o) * inv, (mx - o) * inv);
            if t1 > t2 {
                std::mem::swap(&mut t1, &mut t2);
            }
            tmin = tmin.max(t1);
            tmax = tmax.min(t2);
            if tmin > tmax {
                return false;
            }
        }
    }
    true
}

fn cell_hits_shape_2d(s: &Shape2d, lo: Vec2, hi: Vec2) -> bool {
    let center = Vec2::new((lo.x + hi.x) * 0.5, (lo.y + hi.y) * 0.5);
    let half = (hi.x - lo.x) * 0.5;
    match s {
        Shape2d::Circle(c, r) => {
            let cx = c.x.clamp(lo.x, hi.x);
            let cy = c.y.clamp(lo.y, hi.y);
            let (dx, dy) = (c.x - cx, c.y - cy);
            dx * dx + dy * dy <= r * r
        }
        Shape2d::Capsule(a, b, r) => {
            segment_intersects_aabb_2d(*a, *b, lo, hi)
                || dist_sq_point_segment_2d(center, *a, *b) <= (r + half) * (r + half)
        }
        Shape2d::Polygon(pts) => {
            if point_in_poly_2d(center, pts) {
                return true;
            }
            for i in 0..pts.len() {
                let a = pts[i];
                let b = pts[(i + 1) % pts.len()];
                if segment_intersects_aabb_2d(a, b, lo, hi) {
                    return true;
                }
            }
            false
        }
    }
}

fn bake_2d(
    db: &mut AssetDatabase,
    scene: &mut Scene,
    surf: &NavMeshSurface,
    root: ObjectId,
    mut report: Option<&mut String>,
    t0: Instant,
) -> Option<Arc<NavMeshData>> {
    // Ensure TilemapCollider2D polygons are up to date (works in Edit mode and uses Custom Physics Shapes).
    zengine_tilemap::update_tilemap_colliders(db, scene);

    let plane_z = scene.position(root).z;
    let mut volume_lo = Vec2::new(f32::MAX, f32::MAX);
    let mut volume_hi = Vec2::new(-f32::MAX, -f32::MAX);
    if surf.collect_objects == 1 {
        let m = scene.local_to_world(root);
        for i in 0..8 {
            let p = m.transform_point(box_corner(surf.center, surf.size * 0.5, i));
            volume_lo = Vec2::new(volume_lo.x.min(p.x), volume_lo.y.min(p.y));
            volume_hi = Vec2::new(volume_hi.x.max(p.x), volume_hi.y.max(p.y));
        }
    }

    let mut obstacles: Vec<Obstacle2d> = Vec::new();
    let mut geo_lo = Vec2::new(f32::MAX, f32::MAX);
    let mut geo_hi = Vec2::new(-f32::MAX, -f32::MAX);
    let mut grow = |p: Vec2| {
        geo_lo = Vec2::new(geo_lo.x.min(p.x), geo_lo.y.min(p.y));
        geo_hi = Vec2::new(geo_hi.x.max(p.x), geo_hi.y.max(p.y));
    };

    let objects = scene.objects().to_vec();
    for go in objects {
        if !scene.active_in_hierarchy(go) {
            continue;
        }
        let layer = scene.get(go).map_or(0, |o| o.layer);
        if (surf.layer_mask as u32) & (1u32 << (layer & 31)) == 0 {
            continue;
        }
        if surf.collect_objects == 2 && !is_under(scene, go, root) {
            continue;
        }
        if scene.find_component::<NavMeshAgent>(go).is_some() {
            continue;
        }
        let mut area = NAV_AREA_NOT_WALKABLE;
        let mut ignore = false;
        let mut cur = Some(go);
        while let Some(g) = cur {
            if let Some((_, m)) = enabled_component::<NavMeshModifier>(scene, g)
                && (g == go || m.apply_to_children)
            {
                if m.ignore_from_build {
                    ignore = true;
                }
                if m.override_area {
                    area = m.area;
                }
                break;
            }
            cur = scene.transform(g).parent();
        }
        if ignore {
            continue;
        }
        let m = scene.local_to_world(go);
        let to_world = |p: Vec2| -> Vec2 {
            let w = m.transform_point(Vec3::new(p.x, p.y, 0.0));
            Vec2::new(w.x, w.y)
        };
        let scale_xy = || -> (f32, f32) {
            let o = m.transform_point(Vec3::ZERO);
            let rx = m.transform_point(Vec3::RIGHT) - o;
            let ry = m.transform_point(Vec3::UP) - o;
            ((rx.x * rx.x + rx.y * rx.y).sqrt(), (ry.x * ry.x + ry.y * ry.y).sqrt())
        };
        // Include SpriteRenderer extents in auto-bounds even without colliders (floors/backgrounds).
        if let Some((_, sp)) = enabled_component::<SpriteRenderer>(scene, go) {
            let tex = if sp.sprite.is_empty() { None } else { db.load_texture(&sp.sprite) };
            let [x0, y0, x1, y1] = zengine_assets::resolve_sprite_metrics(tex.as_deref(), sp).local_rect;
            for pt in [Vec2::new(x0, y0), Vec2::new(x1, y0), Vec2::new(x1, y1), Vec2::new(x0, y1)] {
                grow(to_world(pt));
            }
        }
        let mut push_shape = |shape: Shape2d| {
            let (lo, hi) = shape_bounds_2d(&shape);
            grow(lo);
            grow(hi);
            obstacles.push(Obstacle2d { shape, area });
        };
        if let Some((_, b)) = enabled_component::<BoxCollider2D>(scene, go)
            && !b.base.is_trigger
        {
            let h = b.size * 0.5;
            let o = b.base.offset;
            let pts = vec![
                to_world(Vec2::new(o.x - h.x, o.y - h.y)),
                to_world(Vec2::new(o.x + h.x, o.y - h.y)),
                to_world(Vec2::new(o.x + h.x, o.y + h.y)),
                to_world(Vec2::new(o.x - h.x, o.y + h.y)),
            ];
            push_shape(Shape2d::Polygon(pts));
        }
        if let Some((_, c)) = enabled_component::<CircleCollider2D>(scene, go)
            && !c.base.is_trigger
        {
            let (sx, sy) = scale_xy();
            let r = c.radius.max(0.01) * sx.max(sy).max(1e-4);
            push_shape(Shape2d::Circle(to_world(c.base.offset), r));
        }
        if let Some((_, c)) = enabled_component::<CapsuleCollider2D>(scene, go)
            && !c.base.is_trigger
        {
            let (sx, sy) = scale_xy();
            let vertical = c.direction == 0;
            let (w, h) = (c.size.x * sx, c.size.y * sy);
            let r = (if vertical { w } else { h } * 0.5).max(0.01);
            let half = ((if vertical { h } else { w }) * 0.5 - r).max(0.0);
            let center = to_world(c.base.offset);
            let axis = if vertical {
                let d = to_world(Vec2::new(0.0, 1.0)) - to_world(Vec2::new(0.0, 0.0));
                let l = (d.x * d.x + d.y * d.y).sqrt().max(1e-6);
                Vec2::new(d.x / l, d.y / l)
            } else {
                let d = to_world(Vec2::new(1.0, 0.0)) - to_world(Vec2::new(0.0, 0.0));
                let l = (d.x * d.x + d.y * d.y).sqrt().max(1e-6);
                Vec2::new(d.x / l, d.y / l)
            };
            push_shape(Shape2d::Capsule(center - axis * half, center + axis * half, r));
        }
        if let Some((_, poly)) = enabled_component::<PolygonCollider2D>(scene, go)
            && !poly.base.is_trigger
        {
            let pts: Vec<Vec2> = points2d(&poly.points).into_iter().map(|p| to_world(p + poly.base.offset)).collect();
            if pts.len() >= 3 {
                push_shape(Shape2d::Polygon(pts));
            }
        }
        if let Some((_, e)) = enabled_component::<EdgeCollider2D>(scene, go)
            && !e.base.is_trigger
        {
            let (sx, sy) = scale_xy();
            let r = (e.edge_radius * sx.max(sy)).max(0.01);
            let pts: Vec<Vec2> = points2d(&e.points).into_iter().map(|p| to_world(p + e.base.offset)).collect();
            for w in pts.windows(2) {
                push_shape(Shape2d::Capsule(w[0], w[1], r));
            }
        }
        if let Some((_, tc)) = enabled_component::<TilemapCollider2D>(scene, go)
            && !tc.base.is_trigger
        {
            let off = tc.base.offset;
            for poly in &tc.polygons {
                if poly.len() >= 3 {
                    let pts: Vec<Vec2> = poly.iter().map(|&p| to_world(p + off)).collect();
                    push_shape(Shape2d::Polygon(pts));
                }
            }
        }
    }

    let mut bs = surf.build;
    bs.agent_radius = bs.agent_radius.max(0.01);
    bs.is_2d = true;
    let mut cs = if bs.cell_size > 0.0 { bs.cell_size } else { (bs.agent_radius / 3.0).max(0.05) };

    let (min_x, min_y, max_x, max_y) = if surf.collect_objects == 1 {
        (volume_lo.x, volume_lo.y, volume_hi.x, volume_hi.y)
    } else if geo_lo.x < geo_hi.x && geo_lo.y < geo_hi.y {
        let pad = (bs.agent_radius * 2.0).max(cs * 2.0);
        (geo_lo.x - pad, geo_lo.y - pad, geo_hi.x + pad, geo_hi.y + pad)
    } else {
        if let Some(r) = report {
            *r = "No 2D geometry or volume to bake".into();
        }
        return None;
    };

    if max_x <= min_x || max_y <= min_y {
        if let Some(r) = report {
            *r = "Empty 2D bake bounds".into();
        }
        return None;
    }
    while (max_x - min_x) / cs * (max_y - min_y) / cs > 4.0e6 {
        cs *= 1.5;
    }
    let w = (((max_x - min_x) / cs).ceil() as i32).max(1);
    let d = (((max_y - min_y) / cs).ceil() as i32).max(1);
    let ncols = (w * d) as usize;
    // Grid stores (area + 1), where 0 = blocked / not walkable.
    let def_cell = if surf.default_area == NAV_AREA_NOT_WALKABLE { 0u8 } else { (surf.default_area + 1) as u8 };
    let mut grid = vec![def_cell; ncols];

    // Rasterize 2D collider obstacles (and walkable modifier overrides), parallelized across Y-bands when large.
    struct PrepOb2d {
        x0: i32,
        x1: i32,
        y0: i32,
        y1: i32,
        cell_val: u8,
        idx: usize,
    }
    let prep_obs: Vec<PrepOb2d> = obstacles
        .iter()
        .enumerate()
        .map(|(idx, ob)| {
            let (lo, hi) = shape_bounds_2d(&ob.shape);
            PrepOb2d {
                x0: (((lo.x - min_x) / cs).floor() as i32 - 1).clamp(0, w - 1),
                x1: (((hi.x - min_x) / cs).floor() as i32 + 1).clamp(0, w - 1),
                y0: (((lo.y - min_y) / cs).floor() as i32 - 1).clamp(0, d - 1),
                y1: (((hi.y - min_y) / cs).floor() as i32 + 1).clamp(0, d - 1),
                cell_val: if ob.area == NAV_AREA_NOT_WALKABLE { 0u8 } else { (ob.area + 1) as u8 },
                idx,
            }
        })
        .collect();
    if d >= 16 && ncols >= 4096 && !prep_obs.is_empty() && !cfg!(target_os = "emscripten") {
        let threads = zengine_platform::JobSystem::get().worker_count().max(1) as i32;
        let bands = (threads * 2).min(d).max(1);
        let rows_per_band = (d + bands - 1) / bands;
        let num_bands = ((d + rows_per_band - 1) / rows_per_band) as usize;
        let grid_ptr = grid.as_mut_ptr() as usize;
        let obs_ref = &obstacles;
        let prep_ref = &prep_obs;
        zengine_platform::JobSystem::get().parallel_for(num_bands, |bi| {
            let y_begin = bi as i32 * rows_per_band;
            let y_end = (y_begin + rows_per_band).min(d);
            if y_begin >= y_end {
                return;
            }
            let start = (y_begin * w) as usize;
            let len = ((y_end - y_begin) * w) as usize;
            let slice = unsafe { std::slice::from_raw_parts_mut((grid_ptr as *mut u8).add(start), len) };
            for p in prep_ref {
                if p.y1 < y_begin || p.y0 >= y_end {
                    continue;
                }
                let shape = &obs_ref[p.idx].shape;
                for gy in p.y0.max(y_begin)..=p.y1.min(y_end - 1) {
                    let cy0 = min_y + gy as f32 * cs;
                    let cy1 = cy0 + cs;
                    let row_off = ((gy - y_begin) * w) as usize;
                    for gx in p.x0..=p.x1 {
                        let cx0 = min_x + gx as f32 * cs;
                        let cx1 = cx0 + cs;
                        if cell_hits_shape_2d(shape, Vec2::new(cx0, cy0), Vec2::new(cx1, cy1)) {
                            slice[row_off + gx as usize] = p.cell_val;
                        }
                    }
                }
            }
        });
    } else {
        for p in &prep_obs {
            let shape = &obstacles[p.idx].shape;
            for gy in p.y0..=p.y1 {
                let cy0 = min_y + gy as f32 * cs;
                let cy1 = cy0 + cs;
                for gx in p.x0..=p.x1 {
                    let cx0 = min_x + gx as f32 * cs;
                    let cx1 = cx0 + cs;
                    if cell_hits_shape_2d(shape, Vec2::new(cx0, cy0), Vec2::new(cx1, cy1)) {
                        grid[(gy * w + gx) as usize] = p.cell_val;
                    }
                }
            }
        }
    }

    // Apply NavMeshModifierVolume components in XY, culled to each volume's grid AABB.
    for (vid, v) in scene.iter::<NavMeshModifierVolume>() {
        let Some(e) = scene.component(vid) else { continue };
        if !e.enabled || !scene.active_in_hierarchy(e.owner) {
            continue;
        }
        let world = scene.local_to_world(e.owner);
        let inv = world.inverse();
        let half = v.size * 0.5;
        let mut vmin = Vec3::new(f32::MAX, f32::MAX, f32::MAX);
        let mut vmax = Vec3::new(-f32::MAX, -f32::MAX, -f32::MAX);
        for i in 0..8 {
            let corner = world.transform_point(box_corner(v.center, half, i));
            vmin = vmin.min(corner);
            vmax = vmax.max(corner);
        }
        if vmin.x > max_x || vmax.x < min_x || vmin.y > max_y || vmax.y < min_y {
            continue;
        }
        let x0 = (((vmin.x - min_x) / cs).floor() as i32).clamp(0, w - 1);
        let x1 = (((vmax.x - min_x) / cs).floor() as i32).clamp(0, w - 1);
        let y0 = (((vmin.y - min_y) / cs).floor() as i32).clamp(0, d - 1);
        let y1 = (((vmax.y - min_y) / cs).floor() as i32).clamp(0, d - 1);
        let cell_val = if v.area == NAV_AREA_NOT_WALKABLE { 0u8 } else { (v.area + 1) as u8 };
        for gy in y0..=y1 {
            let wy = min_y + (gy as f32 + 0.5) * cs;
            for gx in x0..=x1 {
                let wx = min_x + (gx as f32 + 0.5) * cs;
                let loc = inv.transform_point(Vec3::new(wx, wy, plane_z)) - v.center;
                if loc.x.abs() <= half.x && loc.y.abs() <= half.y {
                    grid[(gy * w + gx) as usize] = cell_val;
                }
            }
        }
    }

    // Erode walkable cells within agent_radius of any blocked cell (or grid border) via radius-bounded BFS.
    let max_erode_steps = ((bs.agent_radius / cs) - 0.5).ceil() as i32;
    if max_erode_steps > 0 {
        let mut dist = vec![i32::MAX; ncols];
        let mut q = VecDeque::new();
        for gy in 0..d {
            for gx in 0..w {
                let idx = (gy * w + gx) as usize;
                if grid[idx] == 0 {
                    continue;
                }
                let border = gx == 0
                    || gy == 0
                    || gx == w - 1
                    || gy == d - 1
                    || grid[(gy * w + (gx - 1)) as usize] == 0
                    || grid[(gy * w + (gx + 1)) as usize] == 0
                    || grid[((gy - 1) * w + gx) as usize] == 0
                    || grid[((gy + 1) * w + gx) as usize] == 0;
                if border {
                    dist[idx] = 0;
                    if max_erode_steps > 1 {
                        q.push_back((gx, gy));
                    }
                }
            }
        }
        while let Some((gx, gy)) = q.pop_front() {
            let next_d = dist[(gy * w + gx) as usize] + 1;
            if next_d >= max_erode_steps {
                continue;
            }
            for (dx, dy) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
                let (nx, ny) = (gx + dx, gy + dy);
                if nx < 0 || ny < 0 || nx >= w || ny >= d {
                    continue;
                }
                let nidx = (ny * w + nx) as usize;
                if grid[nidx] != 0 && dist[nidx] > next_d {
                    dist[nidx] = next_d;
                    if next_d + 1 < max_erode_steps {
                        q.push_back((nx, ny));
                    }
                }
            }
        }
        for i in 0..ncols {
            if grid[i] != 0 && dist[i] < max_erode_steps {
                grid[i] = 0;
            }
        }
    }

    // Pack walkable cells into NavMeshData.
    let mut data = NavMeshData::new();
    data.settings = bs;
    data.origin = Vec3::new(min_x, min_y, plane_z);
    data.width = w;
    data.depth = d;
    data.cell = cs;
    data.columns = vec![0u32; ncols + 1];
    for i in 0..ncols {
        data.columns[i] = data.spans.len() as u32;
        if grid[i] != 0 {
            data.spans.push(NavSpan { y: plane_z, top: NO_CEILING, area: grid[i] - 1 });
        }
    }
    data.columns[ncols] = data.spans.len() as u32;
    data.build_links();
    data.surface = root;

    let ms = t0.elapsed().as_secs_f64() * 1000.0;
    if let Some(r) = report.as_deref_mut() {
        *r = format!(
            "{} 2D shapes -> {} walkable cells ({w}x{d} XY grid, {cs:.2} m cells) in {ms:.0} ms",
            obstacles.len(),
            data.spans.len()
        );
    }
    if data.spans.is_empty() {
        if let Some(r) = report {
            r.push_str(" - nothing walkable");
        }
        return None;
    }
    Some(Arc::new(data))
}
