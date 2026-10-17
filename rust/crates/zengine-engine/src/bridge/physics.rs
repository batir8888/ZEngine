//! Rigid bodies, 3D physics queries and character controllers.

use zengine_core::ObjectId;
use zengine_math::{Quat, Ray, Vec3};
use zengine_physics::{ForceMode, Hit, QueryShape};
use zengine_script::NativeApi;

use super::{bridge, read_quat, read3, read3_at, write, write3};
use crate::Engine;

unsafe extern "C" fn rb_get_velocity(go: u32, out: *mut f32) -> i32 {
    bridge("rb_get_velocity", 0, |e| match e.physics().borrow().velocity(go) {
        Some(v) => {
            // SAFETY: three floats.
            unsafe { write3(out, v) };
            1
        }
        None => 0,
    })
}
unsafe extern "C" fn rb_set_velocity(go: u32, v: *const f32) -> i32 {
    // SAFETY: three floats.
    bridge("rb_set_velocity", 0, |e| e.physics().borrow_mut().set_velocity(go, unsafe { read3(v) }) as i32)
}
unsafe extern "C" fn rb_get_angular_velocity(go: u32, out: *mut f32) -> i32 {
    bridge("rb_get_angular_velocity", 0, |e| match e.physics().borrow().angular_velocity(go) {
        Some(v) => {
            // SAFETY: three floats.
            unsafe { write3(out, v) };
            1
        }
        None => 0,
    })
}
unsafe extern "C" fn rb_set_angular_velocity(go: u32, v: *const f32) -> i32 {
    bridge("rb_set_angular_velocity", 0, |e| {
        // SAFETY: three floats.
        e.physics().borrow_mut().set_angular_velocity(go, unsafe { read3(v) }) as i32
    })
}
unsafe extern "C" fn rb_add_force(go: u32, v: *const f32, mode: i32) -> i32 {
    bridge("rb_add_force", 0, |e| {
        // SAFETY: three floats.
        e.physics().borrow_mut().add_force(go, unsafe { read3(v) }, ForceMode::from_i32(mode)) as i32
    })
}
unsafe extern "C" fn rb_add_torque(go: u32, v: *const f32, mode: i32) -> i32 {
    bridge("rb_add_torque", 0, |e| {
        // SAFETY: three floats.
        e.physics().borrow_mut().add_torque(go, unsafe { read3(v) }, ForceMode::from_i32(mode)) as i32
    })
}

/// distance, point(3), normal(3).
///
/// # Safety
/// `out` is null or holds 7 floats.
unsafe fn write_hit(out: *mut f32, h: &Hit) {
    // SAFETY: forwarded.
    unsafe {
        write(out, &[h.distance, h.point.x, h.point.y, h.point.z, h.normal.x, h.normal.y, h.normal.z]);
    }
}

/// Edit mode: triangle-accurate picking against the renderers of the scene.
fn pick(e: &Engine, origin: Vec3, dir: Vec3, max_distance: f32) -> Option<Hit> {
    let mut db = e.db().borrow_mut();
    let mut scene = e.scene().borrow_mut();
    let ray = Ray { origin, dir: dir.normalize() };
    zengine_assets::raycast(&mut db, &mut scene, &ray, max_distance, None).map(|h| Hit {
        object: h.object,
        distance: h.distance,
        point: h.point,
        normal: h.normal,
    })
}

unsafe extern "C" fn phys_raycast(
    origin: *const f32,
    dir: *const f32,
    max_distance: f32,
    out: *mut f32,
    go_id: *mut u32,
) -> i32 {
    bridge("phys_raycast", 0, |e| {
        // SAFETY: three floats each.
        let (o, d) = unsafe { (read3(origin), read3(dir)) };
        let hit = if e.physics().borrow().active() {
            e.physics().borrow().raycast(o, d, max_distance, -1, false)
        } else {
            pick(e, o, d, max_distance)
        };
        let Some(h) = hit else { return 0 };
        // SAFETY: 7 floats and one id.
        unsafe {
            write_hit(out, &h);
            if !go_id.is_null() {
                *go_id = h.object;
            }
        }
        1
    })
}

unsafe extern "C" fn phys_get_gravity(out: *mut f32) {
    // SAFETY: three floats.
    bridge("phys_get_gravity", (), |e| unsafe { write3(out, e.physics().borrow().gravity) })
}
unsafe extern "C" fn phys_set_gravity(v: *const f32) {
    // SAFETY: three floats.
    bridge("phys_set_gravity", (), |e| e.physics().borrow_mut().gravity = unsafe { read3(v) })
}

/// kind: 0 raycast, 1 sphere cast, 2 overlap sphere, 3 overlap box, 4 box cast (p0 centre, p1 = [dir, half
/// extents], rot), 5 capsule cast (p0 = [point1, point2], p1 dir, radius), 6 overlap capsule (p0 = [point1,
/// point2], radius). `kind | 0x100`: every hit of a cast (7 floats each in `hit`, ids in `objects`). Casts return 1
/// and fill `hit` / `objects[0]`; the "all" variants and overlaps return the count.
#[allow(clippy::too_many_arguments)]
unsafe extern "C" fn phys_query(
    kind: i32,
    p0: *const f32,
    p1: *const f32,
    rot: *const f32,
    radius: f32,
    max_distance: f32,
    mask: i32,
    triggers: i32,
    hit: *mut f32,
    objects: *mut u32,
    cap: i32,
) -> i32 {
    bridge("phys_query", 0, |e| {
        let triggers = triggers != 0;
        // SAFETY: the float counts each kind uses (see above).
        let a = unsafe { read3(p0) };
        let fill = |h: &Hit| {
            // SAFETY: 7 floats; `objects` holds `cap` ids.
            unsafe {
                write_hit(hit, h);
                if !objects.is_null() && cap > 0 {
                    *objects = h.object;
                }
            }
        };
        let rotation = || if rot.is_null() { Quat::IDENTITY } else { unsafe { read_quat(rot) }.normalized() };
        if kind == 0 || kind == 1 {
            // SAFETY: three floats.
            let d = unsafe { read3(p1) };
            let active = e.physics().borrow().active();
            if active {
                let ph = e.physics().borrow();
                let h = if kind == 0 {
                    ph.raycast(a, d, max_distance, mask, triggers)
                } else {
                    ph.sphere_cast(a, d, radius, max_distance, mask, triggers)
                };
                return h.map_or(0, |h| {
                    fill(&h);
                    1
                });
            }
            if kind != 0 {
                return 0;
            }
            return pick(e, a, d, if max_distance > 0.0 { max_distance } else { 1e5 }).map_or(0, |h| {
                fill(&h);
                1
            });
        }
        let ph = e.physics().borrow();
        if !ph.active() {
            return 0;
        }
        let all = kind & 0x100 != 0;
        let base = kind & 0xFF;
        if matches!(base, 0 | 1 | 4 | 5) {
            let mut origin = a;
            // SAFETY: three floats.
            let dir = unsafe { read3(p1) };
            let shape = match base {
                1 => QueryShape::Sphere { radius },
                4 => QueryShape::Box {
                    // SAFETY: p1 holds direction + half extents.
                    half_extents: unsafe { read3_at(p1, 3) },
                    rotation: rotation(),
                },
                5 => {
                    // SAFETY: p0 holds both capsule points.
                    let (q1, q2) = (a, unsafe { read3_at(p0, 3) });
                    origin = (q1 + q2) * 0.5;
                    QueryShape::Capsule { p1: q1 - origin, p2: q2 - origin, radius }
                }
                _ => QueryShape::Ray,
            };
            if !all {
                return ph.cast(origin, &shape, dir, max_distance, mask, triggers).map_or(0, |h| {
                    fill(&h);
                    1
                });
            }
            let hits = ph.cast_all(origin, &shape, dir, max_distance, mask, triggers);
            for (i, h) in hits.iter().enumerate().take(cap.max(0) as usize) {
                // SAFETY: room for `cap` hits of 7 floats and `cap` ids.
                unsafe {
                    write_hit(if hit.is_null() { hit } else { hit.add(i * 7) }, h);
                    if !objects.is_null() {
                        *objects.add(i) = h.object;
                    }
                }
            }
            return hits.len() as i32;
        }
        let out: Vec<ObjectId> = match kind {
            6 => {
                // SAFETY: p0 holds both capsule points.
                let (q1, q2) = (a, unsafe { read3_at(p0, 3) });
                let c = (q1 + q2) * 0.5;
                ph.overlap(c, &QueryShape::Capsule { p1: q1 - c, p2: q2 - c, radius }, mask, triggers)
            }
            2 => ph.overlap_sphere(a, radius, mask, triggers),
            // SAFETY: three floats.
            3 => ph.overlap_box(a, unsafe { read3(p1) }, rotation(), mask, triggers),
            _ => Vec::new(),
        };
        if !objects.is_null() {
            for (i, id) in out.iter().enumerate().take(cap.max(0) as usize) {
                // SAFETY: room for `cap` ids.
                unsafe { *objects.add(i) = *id };
            }
        }
        out.len() as i32
    })
}

// ---- character controllers ---------------------------------------------------------------------------------------

/// Collision flags, -1 without a controller.
unsafe extern "C" fn cc_move(go: u32, motion: *const f32) -> i32 {
    bridge("cc_move", -1, |e| {
        // SAFETY: three floats.
        let m = unsafe { read3(motion) };
        let mut scene = e.scene().borrow_mut();
        e.physics().borrow_mut().move_character(&mut scene, go, m)
    })
}
unsafe extern "C" fn cc_is_grounded(go: u32) -> i32 {
    bridge("cc_is_grounded", 0, |e| e.physics().borrow().character_grounded(go) as i32)
}
unsafe extern "C" fn cc_get_velocity(go: u32, out: *mut f32) {
    bridge("cc_get_velocity", (), |e| {
        let v = e.physics().borrow().character_velocity(go).unwrap_or(Vec3::ZERO);
        // SAFETY: three floats.
        unsafe { write3(out, v) };
    })
}

pub(super) fn fill(a: &mut NativeApi) {
    a.rb_get_velocity = Some(rb_get_velocity);
    a.rb_set_velocity = Some(rb_set_velocity);
    a.rb_get_angular_velocity = Some(rb_get_angular_velocity);
    a.rb_set_angular_velocity = Some(rb_set_angular_velocity);
    a.rb_add_force = Some(rb_add_force);
    a.rb_add_torque = Some(rb_add_torque);
    a.phys_raycast = Some(phys_raycast);
    a.phys_get_gravity = Some(phys_get_gravity);
    a.phys_set_gravity = Some(phys_set_gravity);
    a.phys_query = Some(phys_query);
    a.cc_move = Some(cc_move);
    a.cc_is_grounded = Some(cc_is_grounded);
    a.cc_get_velocity = Some(cc_get_velocity);
}
