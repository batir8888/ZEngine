//! Rigid bodies, 3D physics queries, character controllers, and 2D bodies and queries.

use zengine_core::ObjectId;
use zengine_math::{Quat, Ray, Vec2, Vec3};
use zengine_physics::{ForceMode, Hit, QueryShape, RaycastHit2D};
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

// ---- 2D bodies and queries ---------------------------------------------------------------------------------------

/// # Safety
/// `p` is null or points to 2 floats.
unsafe fn read2(p: *const f32) -> Vec2 {
    if p.is_null() {
        return Vec2::new(0.0, 0.0);
    }
    // SAFETY: see above.
    unsafe { Vec2::new(*p, *p.add(1)) }
}

unsafe extern "C" fn rb2d_get_velocity(go: u32, out: *mut f32) -> i32 {
    bridge("rb2d_get_velocity", 0, |e| {
        let found = e.physics_2d().borrow().velocity(go);
        let (v, a) = found.unwrap_or((Vec2::new(0.0, 0.0), 0.0));
        // SAFETY: three floats.
        unsafe { write(out, &[v.x, v.y, a]) };
        found.is_some() as i32
    })
}
unsafe extern "C" fn rb2d_set_velocity(go: u32, xy: *const f32) {
    // SAFETY: two floats.
    bridge("rb2d_set_velocity", (), |e| e.physics_2d().borrow_mut().set_velocity(go, unsafe { read2(xy) }))
}
unsafe extern "C" fn rb2d_set_angular_velocity(go: u32, degrees_per_second: f32) {
    bridge("rb2d_set_angular_velocity", (), |e| {
        e.physics_2d().borrow_mut().set_angular_velocity(go, degrees_per_second)
    })
}
unsafe extern "C" fn rb2d_add_force(go: u32, force: *const f32, at: *const f32, mode: i32) {
    bridge("rb2d_add_force", (), |e| {
        // SAFETY: two floats each (`at` may be null).
        let (f, mode) = (unsafe { read2(force) }, ForceMode::from_i32(mode));
        let mut w = e.physics_2d().borrow_mut();
        if at.is_null() {
            w.add_force(go, f, mode);
        } else {
            // SAFETY: as above.
            w.add_force_at_position(go, f, unsafe { read2(at) }, mode);
        }
    })
}
unsafe extern "C" fn rb2d_add_torque(go: u32, torque: f32, mode: i32) {
    bridge("rb2d_add_torque", (), |e| e.physics_2d().borrow_mut().add_torque(go, torque, ForceMode::from_i32(mode)))
}
unsafe extern "C" fn rb2d_move_position(go: u32, xy: *const f32) {
    // SAFETY: two floats.
    bridge("rb2d_move_position", (), |e| e.physics_2d().borrow_mut().move_position(go, unsafe { read2(xy) }))
}
unsafe extern "C" fn rb2d_move_rotation(go: u32, degrees: f32) {
    bridge("rb2d_move_rotation", (), |e| e.physics_2d().borrow_mut().move_rotation(go, degrees))
}

/// See [`zengine_script::interop::Phys2dQueryFn`].
unsafe extern "C" fn phys2d_query(
    kind: i32,
    args: *const f32,
    layer_mask: i32,
    triggers: i32,
    hits: *mut f32,
    ids: *mut u32,
    cap: i32,
) -> i32 {
    bridge("phys2d_query", 0, |e| {
        // Managed callers drain an oversized hit list immediately on the same thread.
        thread_local! {
            static OVERFLOW: std::cell::RefCell<Vec<RaycastHit2D>> = const { std::cell::RefCell::new(Vec::new()) };
        }
        // The number of floats in `args` per kind:
        // 0 raycast, 1 circle_cast, 2 box_cast, 3 raycast_all, 4 overlap_circle, 5 overlap_box, 6 overlap_point,
        // 7 circle_cast_all, 8 box_cast_all, 9 collider_cast (args: [collider_id_bits, dx, dy, dist, ignore_siblings]).
        const ARGS: [usize; 10] = [5, 6, 8, 5, 3, 5, 2, 6, 8, 5];
        let (mask, triggers, cap) = (layer_mask as u32, triggers != 0, cap.max(0) as usize);
        let hit_list = |list: &[RaycastHit2D]| {
            for (i, h) in list.iter().enumerate().take(cap) {
                // SAFETY: room for `cap` hits of 6 floats and 2 ids (or null).
                unsafe {
                    if !hits.is_null() {
                        write(hits.add(i * 6), &[h.point.x, h.point.y, h.normal.x, h.normal.y, h.distance, h.fraction]);
                    }
                    if !ids.is_null() {
                        *ids.add(i * 2) = h.game_object;
                        *ids.add(i * 2 + 1) = h.collider;
                    }
                }
            }
            list.len() as i32
        };
        if kind == 10 {
            return OVERFLOW.with(|slot| hit_list(&slot.take()));
        }
        let all_hits = |list: Vec<RaycastHit2D>| {
            let count = hit_list(&list);
            if list.len() > cap {
                OVERFLOW.with(|slot| slot.replace(list));
            }
            count
        };
        let Some(&n) = usize::try_from(kind).ok().and_then(|k| ARGS.get(k)) else { return 0 };
        if args.is_null() {
            return 0;
        }
        // SAFETY: `n` floats for this kind.
        let a = unsafe { std::slice::from_raw_parts(args, n) };
        let v = |i: usize| Vec2::new(a[i], a[i + 1]);
        let one = |h: RaycastHit2D| if h.hit { hit_list(std::slice::from_ref(&h)) } else { 0 };
        let objects = |list: Vec<ObjectId>| {
            if !ids.is_null() {
                for (i, id) in list.iter().enumerate().take(cap) {
                    // SAFETY: room for `cap` ids.
                    unsafe { *ids.add(i) = *id };
                }
            }
            list.len() as i32
        };
        let w = e.physics_2d().borrow();
        match kind {
            0 => one(w.raycast(v(0), v(2), a[4], mask, triggers)),
            1 => one(w.circle_cast(v(0), a[2], v(3), a[5], mask, triggers)),
            2 => one(w.box_cast(v(0), v(2), a[4], v(5), a[7], mask, triggers)),
            3 => {
                let mut all = w.raycast_all(v(0), v(2), a[4], mask, triggers);
                all.retain(|h| h.hit);
                all_hits(all)
            }
            4 => objects(w.overlap_circle(v(0), a[2], mask, triggers)),
            5 => objects(w.overlap_box(v(0), v(2), a[4], mask, triggers)),
            6 => objects(w.overlap_point(v(0), mask, triggers)),
            7 => all_hits(w.circle_cast_all(v(0), a[2], v(3), a[5], mask, triggers)),
            8 => all_hits(w.box_cast_all(v(0), v(2), a[4], v(5), a[7], mask, triggers)),
            _ => {
                let cid = a[0].to_bits();
                let ignore_siblings = a[4] != 0.0;
                all_hits(w.collider_cast(cid, v(1), a[3], mask, triggers, ignore_siblings))
            }
        }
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
    a.rb2d_get_velocity = Some(rb2d_get_velocity);
    a.rb2d_set_velocity = Some(rb2d_set_velocity);
    a.rb2d_set_angular_velocity = Some(rb2d_set_angular_velocity);
    a.rb2d_add_force = Some(rb2d_add_force);
    a.rb2d_add_torque = Some(rb2d_add_torque);
    a.rb2d_move_position = Some(rb2d_move_position);
    a.rb2d_move_rotation = Some(rb2d_move_rotation);
    a.phys2d_query = Some(phys2d_query);
}
