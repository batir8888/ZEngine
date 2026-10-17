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
use zengine_math::{Aabb, DEG2RAD, Mat4, Vec3, cross};
use zengine_scene::components::{BoxCollider, CapsuleCollider, MeshCollider, MeshRenderer, SphereCollider, Terrain};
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
    for t in &F {
        out.push(Tri { v: [p[t[0]], p[t[1]], p[t[2]]], area });
    }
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

/// Inserts a solid span into a sorted column, merging the ones it overlaps.
fn add_solid(col: &mut Vec<Solid>, mut n: Solid, merge_threshold: i32) {
    let mut out = Vec::with_capacity(col.len() + 1);
    let mut placed = false;
    for s in col.iter() {
        if s.smax < n.smin {
            out.push(*s);
            continue;
        }
        if s.smin > n.smax {
            if !placed {
                out.push(n);
                placed = true;
            }
            out.push(*s);
            continue;
        }
        // Overlap: merge, keeping the walkable flag of the higher top (both when the tops are close).
        if (s.smax - n.smax).abs() <= merge_threshold {
            n.area = n.area.max(s.area);
        } else if s.smax > n.smax {
            n.area = s.area;
        }
        n.smin = n.smin.min(s.smin);
        n.smax = n.smax.max(s.smax);
    }
    if !placed {
        out.push(n);
    }
    *col = out;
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

    let (mut poly, mut row, mut rest, mut cell_poly, mut row_rest) =
        (Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new());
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
        poly.clear();
        poly.extend_from_slice(&t.v);
        for z in z0..=z1 {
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
                add_solid(&mut cols[(z * w + x) as usize], Solid { smin, smax, area }, merge);
            }
        }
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

    // Modifier volumes paint areas (Not Walkable removes the cells).
    let mut keep = vec![true; data.spans.len()];
    data.build_links();
    let objects = scene.objects().to_vec();
    for go in objects {
        let Some((_, mv)) = enabled_component::<NavMeshModifierVolume>(scene, go) else { continue };
        if !scene.active_in_hierarchy(go) {
            continue;
        }
        let inv = scene.local_to_world(go).inverse();
        let h = mv.size * 0.5;
        for (s, k) in keep.iter_mut().enumerate() {
            let p = inv.transform_point(data.span_position(s as i32));
            if (p.x - mv.center.x).abs() > h.x || (p.y - mv.center.y).abs() > h.y || (p.z - mv.center.z).abs() > h.z {
                continue;
            }
            if mv.area == NAV_AREA_NOT_WALKABLE {
                *k = false;
            } else {
                data.spans[s].area = mv.area as u8;
            }
        }
    }
    // Erode by the agent radius: cells closer than the radius to an edge are removed.
    {
        let n = data.spans.len();
        let mut dist = vec![i32::MAX; n];
        let mut q = VecDeque::new();
        for s in 0..n {
            if !keep[s] {
                continue;
            }
            let boundary = (0..8).step_by(2).any(|dd| {
                let t = data.links[s * 8 + dd];
                t < 0 || !keep[t as usize]
            });
            if boundary {
                dist[s] = 0;
                q.push_back(s);
            }
        }
        while let Some(s) = q.pop_front() {
            for dd in (0..8).step_by(2) {
                let t = data.links[s * 8 + dd];
                if t < 0 || !keep[t as usize] || dist[t as usize] <= dist[s] + 1 {
                    continue;
                }
                dist[t as usize] = dist[s] + 1;
                q.push_back(t as usize);
            }
        }
        for s in 0..n {
            if keep[s] && (dist[s] as f32 + 0.5) * cs < bs.agent_radius {
                keep[s] = false;
            }
        }
    }
    // Compact.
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
