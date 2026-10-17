//! CPU ray casting against scene geometry (mesh renderers, terrains, sprites, skinned meshes).

use std::collections::HashSet;

use zengine_core::ObjectId;
use zengine_math::{Aabb, Mat4, Ray, Vec3, ray_aabb, ray_plane, ray_triangle};
use zengine_scene::Scene;
use zengine_scene::components::{MeshRenderer, SkinnedMeshRenderer, SpriteRenderer, Terrain};

use crate::AssetDatabase;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RaycastHit {
    pub object: ObjectId,
    pub distance: f32,
    pub point: Vec3,
    pub normal: Vec3,
}

/// Size of a sprite quad in object space (world units before the object's scale).
fn sprite_local_size(db: &mut AssetDatabase, scene: &Scene, sprite_component: ObjectId) -> (f32, f32) {
    let Some(sp) = scene.get_as::<SpriteRenderer>(sprite_component) else { return (1.0, 1.0) };
    if sp.sprite.is_empty() {
        return (1.0, 1.0);
    }
    let (ppu, cols, rows) = (sp.pixels_per_unit.max(0.001), sp.columns.max(1) as f32, sp.rows.max(1) as f32);
    match db.load_texture(&sp.sprite) {
        Some(tex) => (tex.width as f32 / cols / ppu, tex.height as f32 / rows / ppu),
        None => (1.0, 1.0),
    }
}

fn first_enabled<T: zengine_scene::Component>(scene: &Scene, go: ObjectId) -> Option<(ObjectId, bool)> {
    let id = scene.find_component::<T>(go)?;
    Some((id, scene.component(id)?.enabled))
}

/// World-space bounds of an object's renderer (`None` when it has no geometry).
pub fn object_bounds(db: &mut AssetDatabase, scene: &mut Scene, go: ObjectId) -> Option<Aabb> {
    if let Some(sm) = scene.get_component::<SkinnedMeshRenderer>(go) {
        // Deformed vertices are not tracked on the CPU: use the bone positions padded by the mesh size.
        let (mesh_ref, bones) = (sm.mesh.clone(), sm.bone_objects(scene));
        let mesh = db.load_mesh(&mesh_ref).filter(|m| m.bounds.is_valid())?;
        let mut b = Aabb::default();
        for bone in bones.into_iter().flatten() {
            b.encapsulate_point(scene.position(bone));
        }
        if !b.is_valid() {
            return None;
        }
        let pad = (mesh.bounds.extents().length() * 0.35).max(0.05);
        let p = Vec3::new(pad, pad, pad);
        let (lo, hi) = (b.min - p, b.max + p);
        b.encapsulate_point(lo);
        b.encapsulate_point(hi);
        return Some(b);
    }
    if let Some(sid) = scene.find_component::<SpriteRenderer>(go) {
        let (w, h) = sprite_local_size(db, scene, sid);
        let mut local = Aabb::default();
        local.encapsulate_point(Vec3::new(-w * 0.5, -h * 0.5, -0.01));
        local.encapsulate_point(Vec3::new(w * 0.5, h * 0.5, 0.01));
        return Some(local.transformed(&scene.local_to_world(go)));
    }
    if let Some(tid) = scene.find_component::<Terrain>(go) {
        let world = scene.local_to_world(go);
        let terrain = scene.get_as_mut::<Terrain>(tid).expect("found");
        let m = db.terrain_mesh(tid, terrain);
        return m.bounds.is_valid().then(|| m.bounds.transformed(&world));
    }
    let mr = scene.get_component::<MeshRenderer>(go)?.mesh.clone();
    let mesh = db.load_mesh(&mr).filter(|m| m.bounds.is_valid())?;
    Some(mesh.bounds.transformed(&scene.local_to_world(go)))
}

/// Bounds of the object and all its descendants.
pub fn hierarchy_bounds(db: &mut AssetDatabase, scene: &mut Scene, go: ObjectId) -> Option<Aabb> {
    let mut out = Aabb::default();
    let mut any = false;
    if let Some(b) = object_bounds(db, scene, go) {
        out.encapsulate(&b);
        any = true;
    }
    for c in scene.transform(go).children().to_vec() {
        if let Some(b) = hierarchy_bounds(db, scene, c) {
            out.encapsulate(&b);
            any = true;
        }
    }
    any.then_some(out)
}

/// A world-space ray through a point in normalized device coordinates (-1..1, y up).
pub fn screen_ray(view: &Mat4, proj: &Mat4, nx: f32, ny: f32) -> Ray {
    let inv = (*view * *proj).inverse();
    let near = inv.project(Vec3::new(nx, ny, 0.0));
    let far = inv.project(Vec3::new(nx, ny, 1.0));
    Ray { origin: near, dir: (far - near).normalize() }
}

/// Closest hit among active renderers (triangle-accurate for meshes). `max_distance` <= 0 means unbounded.
/// Objects listed in `ignore` (editor: hidden / unpickable) are skipped.
pub fn raycast(
    db: &mut AssetDatabase,
    scene: &mut Scene,
    ray: &Ray,
    max_distance: f32,
    ignore: Option<&HashSet<ObjectId>>,
) -> Option<RaycastHit> {
    let mut best = if max_distance > 0.0 { max_distance } else { 1e30 };
    let mut hit = None;
    for go in scene.objects().to_vec() {
        if ignore.is_some_and(|i| i.contains(&go)) {
            continue;
        }
        if let Some((_, enabled)) = first_enabled::<SkinnedMeshRenderer>(scene, go) {
            // Skinned meshes are picked by their (padded) bone bounds.
            if enabled
                && scene.active_in_hierarchy(go)
                && let Some(wb) = object_bounds(db, scene, go)
                && let Some(tb) = ray_aabb(ray, &wb)
                && tb < best
            {
                best = tb;
                hit = Some(RaycastHit { object: go, distance: tb, point: ray.at(tb), normal: -ray.dir });
            }
            continue;
        }
        if let Some((sid, enabled)) = first_enabled::<SpriteRenderer>(scene, go) {
            if !enabled || !scene.active_in_hierarchy(go) {
                continue;
            }
            // Sprites are picked through their quad: intersect with the object's plane.
            let w = scene.local_to_world(go);
            let (pos, normal) = (w.translation(), w.transform_dir(Vec3::FORWARD).normalize());
            if let Some(t) = ray_plane(ray, pos, normal)
                && t > 0.0
                && t < best
            {
                let p = ray.at(t);
                let local = w.inverse().transform_point(p);
                let (sw, sh) = sprite_local_size(db, scene, sid);
                if local.x.abs() <= sw * 0.5 && local.y.abs() <= sh * 0.5 {
                    best = t;
                    let n = if normal.dot(ray.dir) > 0.0 { -normal } else { normal };
                    hit = Some(RaycastHit { object: go, distance: t, point: p, normal: n });
                }
            }
            continue;
        }
        let mesh = match first_enabled::<MeshRenderer>(scene, go) {
            Some((mid, true)) => {
                if !scene.active_in_hierarchy(go) {
                    continue;
                }
                let r = scene.get_as::<MeshRenderer>(mid).expect("found").mesh.clone();
                db.load_mesh(&r)
            }
            Some((_, false)) => continue,
            None => match first_enabled::<Terrain>(scene, go) {
                Some((tid, true)) if scene.active_in_hierarchy(go) => {
                    let t = scene.get_as_mut::<Terrain>(tid).expect("found");
                    Some(db.terrain_mesh(tid, t))
                }
                _ => continue,
            },
        };
        let Some(mesh) = mesh.filter(|m| !m.indices.is_empty()) else { continue };

        let world = scene.local_to_world(go);
        let wb = mesh.bounds.transformed(&world);
        match ray_aabb(ray, &wb) {
            Some(tb) if tb <= best => {}
            _ => continue,
        }

        // Triangle test in object space.
        let inv = world.inverse();
        let mut local = Ray { origin: inv.transform_point(ray.origin), dir: inv.transform_dir(ray.dir) };
        let scale = local.dir.length();
        if scale < 1e-12 {
            continue;
        }
        local.dir = local.dir / scale; // t is then in object-space units

        let mut best_local = 1e30f32;
        let mut best_n = Vec3::ZERO;
        let v = &mesh.vertices;
        for t in mesh.indices.as_chunks::<3>().0 {
            let (a, b, c) = (v[t[0] as usize].position, v[t[1] as usize].position, v[t[2] as usize].position);
            if let Some(tt) = ray_triangle(&local, a, b, c)
                && tt < best_local
            {
                best_local = tt;
                best_n = (b - a).cross(c - a).normalize();
            }
        }
        if best_local >= 1e29 {
            continue;
        }
        let world_point = world.transform_point(local.at(best_local));
        let dist = (world_point - ray.origin).length();
        if dist < best {
            best = dist;
            let mut wn = inv.transposed().transform_dir(best_n).normalize();
            if wn.dot(ray.dir) > 0.0 {
                wn = -wn; // face the ray origin
            }
            hit = Some(RaycastHit { object: go, distance: dist, point: world_point, normal: wn });
        }
    }
    hit
}
