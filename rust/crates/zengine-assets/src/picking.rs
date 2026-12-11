//! CPU ray casting against scene geometry (mesh renderers, terrains, sprites, skinned meshes).

use zengine_core::{FastSet, ObjectId};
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

/// Local bounding rectangle `[x0, y0, x1, y1]` of a sprite quad in object space (world units before scale).
fn sprite_local_rect(db: &mut AssetDatabase, scene: &Scene, sprite_component: ObjectId) -> [f32; 4] {
    let Some(sp) = scene.get_as::<SpriteRenderer>(sprite_component).cloned() else {
        return [-0.5, -0.5, 0.5, 0.5];
    };
    let tex = if sp.sprite.is_empty() { None } else { db.load_texture(&sp.sprite) };
    crate::resolve_sprite_metrics(tex.as_deref(), &sp).local_rect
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
        let [x0, y0, x1, y1] = sprite_local_rect(db, scene, sid);
        let mut local = Aabb::default();
        local.encapsulate_point(Vec3::new(x0, y0, -0.01));
        local.encapsulate_point(Vec3::new(x1, y1, 0.01));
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
    ignore: Option<&FastSet<ObjectId>>,
) -> Option<RaycastHit> {
    let mut best = if max_distance > 0.0 { max_distance } else { 1e30 };
    let mut hit = None;
    let mut seen_objects: FastSet<ObjectId> = FastSet::default();

    // 1. SkinnedMeshRenderer: picked by (padded) bone bounds.
    let skinned: Vec<ObjectId> = scene
        .entries::<SkinnedMeshRenderer>()
        .iter()
        .filter(|e| e.enabled && !ignore.is_some_and(|i| i.contains(&e.owner)))
        .map(|e| e.owner)
        .collect();
    for go in skinned {
        if !seen_objects.insert(go) || !scene.active_in_hierarchy(go) {
            continue;
        }
        if let Some(wb) = object_bounds(db, scene, go)
            && let Some(tb) = ray_aabb(ray, &wb)
            && tb < best
        {
            best = tb;
            hit = Some(RaycastHit { object: go, distance: tb, point: ray.at(tb), normal: -ray.dir });
        }
    }

    // 2. SpriteRenderer: picked through quad plane intersection.
    let sprites: Vec<(ObjectId, ObjectId)> = scene
        .entries::<SpriteRenderer>()
        .iter()
        .filter(|e| e.enabled && !ignore.is_some_and(|i| i.contains(&e.owner)))
        .map(|e| (e.owner, e.id))
        .collect();
    for (go, sid) in sprites {
        if !seen_objects.insert(go) || !scene.active_in_hierarchy(go) {
            continue;
        }
        let w = scene.local_to_world(go);
        let (pos, normal) = (w.translation(), w.transform_dir(Vec3::FORWARD).normalize());
        if let Some(t) = ray_plane(ray, pos, normal)
            && t > 0.0
            && t < best
        {
            let p = ray.at(t);
            let local = w.inverse().transform_point(p);
            let [x0, y0, x1, y1] = sprite_local_rect(db, scene, sid);
            if local.x >= x0 && local.x <= x1 && local.y >= y0 && local.y <= y1 {
                best = t;
                let n = if normal.dot(ray.dir) > 0.0 { -normal } else { normal };
                hit = Some(RaycastHit { object: go, distance: t, point: p, normal: n });
            }
        }
    }

    // 3. MeshRenderer + Terrain: triangle-accurate object-space test.
    let mut mesh_targets: Vec<(ObjectId, Option<String>, Option<ObjectId>)> = Vec::new();
    for e in scene.entries::<MeshRenderer>() {
        if e.enabled && !ignore.is_some_and(|i| i.contains(&e.owner)) && seen_objects.insert(e.owner) {
            mesh_targets.push((e.owner, Some(e.data.mesh.clone()), None));
        }
    }
    for e in scene.entries::<Terrain>() {
        if e.enabled && !ignore.is_some_and(|i| i.contains(&e.owner)) && seen_objects.insert(e.owner) {
            mesh_targets.push((e.owner, None, Some(e.id)));
        }
    }
    for (go, mesh_ref, terrain_id) in mesh_targets {
        if !scene.active_in_hierarchy(go) {
            continue;
        }
        let mesh = match (mesh_ref, terrain_id) {
            (Some(r), _) => db.load_mesh(&r),
            (None, Some(tid)) => {
                let t = scene.get_as_mut::<Terrain>(tid).expect("found");
                Some(db.terrain_mesh(tid, t))
            }
            _ => continue,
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
