//! `engine_call` services of the world systems: tilemaps ("tile."), 2D physics ("p2d."), animation playables
//! ("anim."), shaders and renderers ("shader.", "render.", "vfx."), cloth ("cloth."), plus direct navigation FFI
//! (`NativeApi::nav_*`).

use std::cell::RefCell;
use std::ffi::{CStr, c_char};
use std::fmt::Write as _;

use serde_json::json;
use zengine_core::{FastMap, Json, ObjectId, log_info};
use zengine_math::{Color, Vec2, Vec3};
use zengine_scene::Component;
use zengine_scene::components::{
    Cloth, DistanceJoint2D, EdgeCollider2D, FixedJoint2D, Grid, HingeJoint2D, Joint2DBase, Light2D, MeshRenderer,
    NavMeshAgent, NavMeshSurface, NavPathStatus, PolygonCollider2D, ShadowCaster2D, SkinnedMeshRenderer, SliderJoint2D,
    SpringJoint2D, Tilemap, WheelJoint2D, grid_of,
};
use zengine_script::NativeApi;
use zengine_tilemap::TileAsset;

use super::services::{Reply, dump, stem};
use super::{atof, bridge, copy_str, gf, id_of, read3, scan_f32, scan_i32, write};
use crate::{Engine, PlayState};

// ---- tilemaps --------------------------------------------------------------------------------------------------

/// "x y flags ref" (a missing ref or "-" erases).
fn cell_args(t: &str) -> (i32, i32, i32, String) {
    let mut n = [0i32; 3];
    let read = scan_i32(t, &mut n);
    let r = if read == 3 { t.split_whitespace().nth(3).unwrap_or("") } else { "" };
    let r = if r == "-" { "" } else { r };
    (n[0], n[1], n[2], r.to_owned())
}

pub(super) fn tile(e: &Engine, s: &str, k: &str, v: &str, r: &Reply) -> i32 {
    if s == "tile.info" {
        // kind|collider|r g b a|sprite|columns rows|frames|name
        let db = e.db().borrow();
        let Some(t) = zengine_tilemap::library::load(&db, k) else { return 0 };
        let frames: String = t.frames.iter().map(|f| format!("{f} ")).collect();
        let path = db.path_from_ref(k);
        let c = t.color;
        let out = format!(
            "{}|{}|{} {} {} {}|{}|{} {}|{}|{}",
            t.kind,
            t.collider,
            gf(c.r),
            gf(c.g),
            gf(c.b),
            gf(c.a),
            t.sprite,
            t.columns,
            t.rows,
            frames,
            if path.is_empty() { "Runtime Tile".to_owned() } else { stem(&path) }
        );
        return r.large(&out);
    }
    if s == "tile.create" {
        let j: Json = serde_json::from_str(v).unwrap_or(Json::Null);
        let Some(t) = TileAsset::parse(&j) else { return 0 };
        return r.str(&zengine_tilemap::library::register_transient(&t));
    }
    let id = id_of(k);
    if matches!(
        s,
        "tile.grid" | "tile.toCell" | "tile.toWorld" | "tile.get" | "tile.cell" | "tile.count" | "tile.bounds"
    ) {
        let scene = e.scene().borrow();
        let Some(entry) = scene.component(id) else { return 0 };
        let owner = entry.owner;
        let is_map = entry.data.is::<Tilemap>();
        let grid = if entry.data.is::<Grid>() {
            Some(id)
        } else if is_map {
            grid_of(&scene, owner)
        } else {
            None
        };
        if s == "tile.grid" {
            return r.num(grid.map_or(0.0, |g| g as f32));
        }
        if s == "tile.toCell" || s == "tile.toWorld" {
            let Some(gr) = grid.and_then(|g| scene.get_as::<Grid>(g)) else { return 0 };
            let w = scene.local_to_world(owner);
            if s == "tile.toCell" {
                let mut p = [0.0f32; 3];
                scan_f32(v, &mut p);
                let (x, y) = gr.local_to_cell(w.inverse().transform_point(Vec3::new(p[0], p[1], p[2])));
                return r.str(&format!("{x} {y}"));
            }
            let mut c = [0i32; 2];
            scan_i32(v, &mut c);
            let p = w.transform_point(gr.cell_center_local(c[0], c[1]));
            return r.str(&format!("{} {} {}", gf(p.x), gf(p.y), gf(p.z)));
        }
        let Some(tm) = scene.get_as::<Tilemap>(id) else { return 0 };
        return match s {
            "tile.get" => {
                let mut c = [0i32; 2];
                scan_i32(v, &mut c);
                r.str(tm.tile(c[0], c[1]))
            }
            "tile.cell" => {
                let mut c = [0i32; 2];
                scan_i32(v, &mut c);
                match tm.cell(c[0], c[1]) {
                    Some(cell) => {
                        let col = cell.color;
                        r.str(&format!("{} {} {} {} {}", cell.flags, gf(col.r), gf(col.g), gf(col.b), gf(col.a)))
                    }
                    None => r.str(""),
                }
            }
            "tile.count" => r.num(tm.cell_count() as f32),
            "tile.bounds" => match tm.bounds() {
                Some((x0, y0, x1, y1)) => r.str(&format!("{x0} {y0} {x1} {y1}")),
                None => r.str(""),
            },
            _ => 0,
        };
    }
    let mut scene = e.scene().borrow_mut();
    let Some(tm) = scene.get_as_mut::<Tilemap>(id) else { return 0 };
    match s {
        "tile.set" => {
            let (x, y, flags, rf) = cell_args(v);
            tm.set_tile(x, y, &rf, flags as u8);
            r.num(1.0)
        }
        "tile.setMany" => {
            for item in v.split(';') {
                let (x, y, flags, rf) = cell_args(item);
                tm.set_tile(x, y, &rf, flags as u8);
            }
            r.num(1.0)
        }
        "tile.setFlags" => {
            let mut c = [0i32; 3];
            scan_i32(v, &mut c);
            tm.set_flags(c[0], c[1], c[2] as u8);
            r.num(1.0)
        }
        "tile.setColor" => {
            let mut c = [0i32; 2];
            let mut col = [0.0f32; 4];
            if scan_i32(v, &mut c) == 2 {
                for (slot, tok) in col.iter_mut().zip(v.split_whitespace().skip(2)) {
                    if let Some(x) = super::parse_float_prefix(tok) {
                        *slot = x;
                    } else {
                        break;
                    }
                }
            }
            tm.set_color(c[0], c[1], Color::rgba(col[0], col[1], col[2], col[3]));
            r.num(1.0)
        }
        "tile.box" => {
            let mut n = [0i32; 5];
            let read = scan_i32(v, &mut n);
            let rf = if read == 5 { v.split_whitespace().nth(5).unwrap_or("") } else { "" };
            tm.box_fill(n[0], n[1], n[2], n[3], rf, n[4] as u8);
            r.num(1.0)
        }
        "tile.flood" => {
            let (x, y, flags, rf) = cell_args(v);
            r.num(tm.flood_fill(x, y, &rf, flags as u8, 100000) as f32)
        }
        "tile.swap" => {
            let mut it = v.split_whitespace();
            let (from, to) = (it.next().unwrap_or(""), it.next().unwrap_or(""));
            r.num(tm.swap_tile(from, to) as f32)
        }
        "tile.clear" => {
            tm.clear_all();
            r.num(1.0)
        }
        _ => 0,
    }
}

// ---- 2D physics ------------------------------------------------------------------------------------------------

fn joint_base_ref(c: &dyn Component) -> Option<&Joint2DBase> {
    if let Some(j) = c.downcast_ref::<HingeJoint2D>() {
        return Some(&j.base);
    }
    if let Some(j) = c.downcast_ref::<DistanceJoint2D>() {
        return Some(&j.base);
    }
    if let Some(j) = c.downcast_ref::<SpringJoint2D>() {
        return Some(&j.base);
    }
    if let Some(j) = c.downcast_ref::<SliderJoint2D>() {
        return Some(&j.base);
    }
    if let Some(j) = c.downcast_ref::<WheelJoint2D>() {
        return Some(&j.base);
    }
    c.downcast_ref::<FixedJoint2D>().map(|j| &j.base)
}

fn joint_base_mut(c: &mut dyn Component) -> Option<&mut Joint2DBase> {
    if c.is::<HingeJoint2D>() {
        return c.downcast_mut::<HingeJoint2D>().map(|j| &mut j.base);
    }
    if c.is::<DistanceJoint2D>() {
        return c.downcast_mut::<DistanceJoint2D>().map(|j| &mut j.base);
    }
    if c.is::<SpringJoint2D>() {
        return c.downcast_mut::<SpringJoint2D>().map(|j| &mut j.base);
    }
    if c.is::<SliderJoint2D>() {
        return c.downcast_mut::<SliderJoint2D>().map(|j| &mut j.base);
    }
    if c.is::<WheelJoint2D>() {
        return c.downcast_mut::<WheelJoint2D>().map(|j| &mut j.base);
    }
    c.downcast_mut::<FixedJoint2D>().map(|j| &mut j.base)
}

fn points_ref(c: &dyn Component) -> Option<&Json> {
    if let Some(p) = c.downcast_ref::<PolygonCollider2D>() {
        return Some(&p.points);
    }
    if let Some(l) = c.downcast_ref::<Light2D>() {
        return Some(&l.shape_path);
    }
    if let Some(s) = c.downcast_ref::<ShadowCaster2D>() {
        return Some(&s.shape_path);
    }
    c.downcast_ref::<EdgeCollider2D>().map(|p| &p.points)
}

/// The point list of a polygon / edge collider or the shape path of a 2D light or shadow caster.
fn points_mut(c: &mut dyn Component) -> Option<&mut Json> {
    if c.is::<PolygonCollider2D>() {
        return c.downcast_mut::<PolygonCollider2D>().map(|p| &mut p.points);
    }
    if c.is::<Light2D>() {
        return c.downcast_mut::<Light2D>().map(|l| &mut l.shape_path);
    }
    if c.is::<ShadowCaster2D>() {
        return c.downcast_mut::<ShadowCaster2D>().map(|s| &mut s.shape_path);
    }
    c.downcast_mut::<EdgeCollider2D>().map(|p| &mut p.points)
}

pub(super) fn physics_2d(e: &Engine, s: &str, k: &str, v: &str, r: &Reply) -> i32 {
    // Velocities, forces, moves and queries are direct functions (`NativeApi::rb2d_*`, `phys2d_query`).
    let go = id_of(k);
    match s {
        "p2d.mass" => r.num(e.physics_2d().borrow().mass(go)),
        "p2d.isAwake" => r.num(if e.physics_2d().borrow().is_awake(go) { 1.0 } else { 0.0 }),
        "p2d.setAwake" => {
            e.physics_2d().borrow_mut().set_awake(go, v == "1");
            r.num(1.0)
        }
        "p2d.setPosition" => {
            let mut f = [0.0f32; 2];
            scan_f32(v, &mut f);
            e.physics_2d().borrow_mut().set_position(go, Vec2::new(f[0], f[1]));
            r.num(1.0)
        }
        "p2d.setRotation" => {
            let deg = v.trim().parse::<f32>().unwrap_or(0.0);
            e.physics_2d().borrow_mut().set_rotation(go, deg);
            r.num(1.0)
        }
        "p2d.gravity" => {
            let w = e.physics_2d().borrow();
            let g2 = if w.active() { w.gravity() } else { e.settings().gravity_2d };
            r.str(&format!("{} {}", gf(g2.x), gf(g2.y)))
        }
        "p2d.setGravity" => {
            let mut f = [0.0f32; 2];
            scan_f32(v, &mut f);
            let g2 = Vec2::new(f[0], f[1]);
            e.physics_2d().borrow_mut().set_gravity(g2);
            e.settings_mut().gravity_2d = g2;
            r.num(1.0)
        }
        "p2d.connected" => {
            if v.is_empty() {
                let scene = e.scene().borrow();
                let Some(j) = scene.component(go).and_then(|c| joint_base_ref(&c.data)) else {
                    return r.num(0.0);
                };
                return r.num(j.connected_body as f32);
            }
            let mut scene = e.scene().borrow_mut();
            let Some(j) = scene.component_mut(go).and_then(|c| joint_base_mut(&mut c.data)) else {
                return r.num(0.0);
            };
            j.connected_body = id_of(v);
            r.num(j.connected_body as f32)
        }
        "p2d.points" => {
            // PolygonCollider2D / EdgeCollider2D points as "x y;x y;..."
            if !v.is_empty() {
                let mut scene = e.scene().borrow_mut();
                let Some(pts) = scene.component_mut(go).and_then(|c| points_mut(&mut c.data)) else { return 0 };
                let mut arr = Vec::new();
                for item in v.split(';') {
                    let mut p = [0.0f32; 2];
                    if scan_f32(item, &mut p) == 2 {
                        arr.push(json!([p[0], p[1]]));
                    }
                }
                *pts = Json::Array(arr);
                return r.num(1.0);
            }
            let scene = e.scene().borrow();
            let Some(pts) = scene.component(go).and_then(|c| points_ref(&c.data)) else { return 0 };
            let slice = pts.as_array().map(Vec::as_slice).unwrap_or(&[]);
            let mut out = String::with_capacity(slice.len() * 16);
            for p in slice {
                if let Some(a) = p.as_array().filter(|a| a.len() >= 2) {
                    let x = a[0].as_f64().unwrap_or(0.0) as f32;
                    let y = a[1].as_f64().unwrap_or(0.0) as f32;
                    let _ = write!(out, "{} {};", gf(x), gf(y));
                }
            }
            r.large(&out)
        }
        "p2d.bounds" => {
            let scene = e.scene().borrow();
            let Some((lo, hi)) = e.physics_2d().borrow().collider_bounds(&scene, go) else {
                return r.str("");
            };
            let z = scene.component_owner(go).map_or(0.0, |owner| scene.position(owner).z);
            let cx = (lo.x + hi.x) * 0.5;
            let cy = (lo.y + hi.y) * 0.5;
            let sx = (hi.x - lo.x).max(0.0);
            let sy = (hi.y - lo.y).max(0.0);
            r.str(&format!("{} {} {} {} {} 0", gf(cx), gf(cy), gf(z), gf(sx), gf(sy)))
        }
        "p2d.closestPoint" => {
            let mut p = [0.0f32; 2];
            scan_f32(v, &mut p);
            let scene = e.scene().borrow();
            let pt = e.physics_2d().borrow().closest_point(&scene, go, Vec2::new(p[0], p[1]));
            r.str(&format!("{} {}", gf(pt.x), gf(pt.y)))
        }
        "p2d.ignoreLayerCollision" => {
            let mut it = v.split_whitespace();
            let l1 = it.next().and_then(|s| s.parse::<i32>().ok()).unwrap_or(-1);
            let l2 = it.next().and_then(|s| s.parse::<i32>().ok()).unwrap_or(-1);
            let ignore = it.next().and_then(|s| s.parse::<i32>().ok()).unwrap_or(1) != 0;
            if (0..32).contains(&l1) && (0..32).contains(&l2) {
                let mut st = e.settings_mut();
                if ignore {
                    st.collision_matrix[l1 as usize] &= !(1u32 << l2 as usize);
                    st.collision_matrix[l2 as usize] &= !(1u32 << l1 as usize);
                } else {
                    st.collision_matrix[l1 as usize] |= 1u32 << l2 as usize;
                    st.collision_matrix[l2 as usize] |= 1u32 << l1 as usize;
                }
                let m = st.collision_matrix;
                drop(st);
                e.physics_2d().borrow_mut().set_collision_matrix(m);
            }
            r.num(1.0)
        }
        "p2d.getIgnoreLayerCollision" => {
            let mut it = v.split_whitespace();
            let l1 = it.next().and_then(|s| s.parse::<i32>().ok()).unwrap_or(-1);
            let l2 = it.next().and_then(|s| s.parse::<i32>().ok()).unwrap_or(-1);
            let ignored = e.physics_2d().borrow().get_ignore_layer_collision(l1, l2).unwrap_or_else(|| {
                if (0..32).contains(&l1) && (0..32).contains(&l2) {
                    (e.settings().collision_matrix[l1 as usize] & (1u32 << l2 as usize)) == 0
                } else {
                    false
                }
            });
            r.num(if ignored { 1.0 } else { 0.0 })
        }
        "p2d.getLayerCollisionMask" => {
            let l = k.trim().parse::<i32>().unwrap_or(-1);
            let mask =
                e.physics_2d().borrow().get_layer_collision_mask(l).unwrap_or_else(|| {
                    if (0..32).contains(&l) { e.settings().collision_matrix[l as usize] } else { 0 }
                });
            r.str(&(mask as i32).to_string())
        }
        "p2d.ignoreCollision" => {
            let mut it = v.split_whitespace();
            let c1 = it.next().map_or(0, id_of);
            let c2 = it.next().map_or(0, id_of);
            let ignore = it.next().and_then(|s| s.parse::<i32>().ok()).unwrap_or(1) != 0;
            e.physics_2d().borrow_mut().ignore_collision(c1, c2, ignore);
            r.num(1.0)
        }
        _ => 0,
    }
}

// ---- animation playables ---------------------------------------------------------------------------------------

pub(super) fn animation(e: &Engine, s: &str, k: &str, v: &str, r: &Reply) -> i32 {
    match s {
        "anim.clipInfo" => {
            let Some(clip) = zengine_anim::load_clip(&mut e.db().borrow_mut(), k) else { return 0 };
            r.str(&format!("{} {}", gf(clip.length), clip.looping as i32))
        }
        "anim.suspend" => {
            e.animation().borrow_mut().suspend(id_of(k), v == "1");
            r.num(1.0)
        }
        "anim.applyLayers" => {
            // a1: GameObject id; a2: "outputWeight\n" then one line per layer:
            // "weight additive mask;mask|ref time weight,ref time weight"
            let go = id_of(k);
            if !e.scene().borrow().is_alive(go) {
                return r.num(0.0);
            }
            let mut lines = v.split('\n');
            let output_weight = lines.next().map_or(1.0, atof);
            let mut layers = Vec::new();
            {
                let mut db = e.db().borrow_mut();
                for line in lines {
                    let (head, list) = match line.find('|') {
                        Some(b) => (&line[..b], Some(&line[b + 1..])),
                        None => (line, None),
                    };
                    let mut l = zengine_anim::PlayableLayer::default();
                    let mut hv = [0.0f32; 2];
                    scan_f32(head, &mut hv);
                    l.weight = hv[0];
                    l.additive = hv[1] as i32 != 0;
                    let masks = head.split_whitespace().skip(2).collect::<Vec<_>>().join(" ");
                    l.mask.extend(
                        masks
                            .split(';')
                            .filter(|m| !m.is_empty())
                            .map(|m| if m == "<root>" { String::new() } else { m.to_owned() }),
                    );
                    for item in list.unwrap_or("").split(',') {
                        let mut it = item.split_whitespace();
                        let (Some(rf), Some(t), Some(w)) = (it.next(), it.next(), it.next()) else { continue };
                        let (Some(t), Some(w)) = (super::parse_float_prefix(t), super::parse_float_prefix(w)) else {
                            continue;
                        };
                        if let Some(clip) = zengine_anim::load_clip(&mut db, rf) {
                            l.samples.push(zengine_anim::PlayableSample { clip: Some(clip), time: t, weight: w });
                        }
                    }
                    layers.push(l);
                }
            }
            zengine_anim::apply_layers(&mut e.scene().borrow_mut(), go, &layers, output_weight);
            r.num(1.0)
        }
        _ => 0,
    }
}

// ---- shaders and renderers -------------------------------------------------------------------------------------

pub(super) fn rendering(e: &Engine, s: &str, k: &str, v: &str, r: &Reply) -> i32 {
    match s {
        "shader.keyword" => {
            shader_set_keyword(k, v == "1");
            r.num(1.0)
        }
        "shader.isKeyword" => r.num(if shader_is_keyword(k) { 1.0 } else { 0.0 }),
        "shader.setGlobal" => {
            let mut x = [0.0f32; 4];
            scan_f32(v, &mut x);
            shader_set_global_vec4(k, x);
            r.num(1.0)
        }
        "shader.setGlobalTexture" => {
            shader_set_global_texture(k, v);
            r.num(1.0)
        }
        // RenderTexture made by a script: "width height filterMode wrapMode" -> its texture reference.
        "render.rtCreate" => {
            static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1);
            let mut a = [0.0f32; 4];
            scan_f32(k, &mut a);
            let name = format!("rt:{}", NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
            let t = zengine_assets::Texture::render_texture(
                "RenderTexture",
                a[0] as i32,
                a[1] as i32,
                a[2] as i32,
                a[3] as i32,
            );
            e.db().borrow_mut().register_transient_texture(&name, Some(std::sync::Arc::new(t)));
            r.str(&name)
        }
        "render.rtRelease" => {
            if k.starts_with("rt:") {
                e.db().borrow_mut().register_transient_texture(k, None);
            }
            r.num(1.0)
        }
        // Runtime GPU mesh created/updated by C# `ZEngine.Mesh.UploadMeshData()`.
        // k = "<existingRef>|<name>|<vCount>|<iCount>|<flags>" (flags: 1=normals, 2=uv, 4=uv2)
        // v = base64 of tightly packed little-endian f32/u32 arrays.
        "render.meshUpload" => {
            let mut parts = k.split('|');
            let existing = parts.next().unwrap_or("");
            let mesh_name = parts.next().unwrap_or("RuntimeMesh");
            let vcount: usize = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
            let icount: usize = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
            let flags: u32 = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
            let raw = zengine_core::base64::decode(v);
            match upload_runtime_mesh(e, existing, mesh_name, vcount, icount, flags, &raw) {
                Some(key) => r.str(&key),
                None => 0,
            }
        }
        "render.meshRelease" => {
            if k.starts_with("mesh:") {
                e.db().borrow_mut().register_transient_mesh(k, None);
            }
            r.num(1.0)
        }
        // Runtime 3D texture created/updated by C# `ZEngine.Texture3D.Apply()`.
        // k = "<existingRef>|<name>|<w>|<h>|<d>|<format>|<flags>" (flags: bit0=srgb, bit1..2=wrap, bit3..4=filter)
        "render.tex3dUpload" => {
            let mut parts = k.split('|');
            let existing = parts.next().unwrap_or("");
            let tex_name = parts.next().unwrap_or("Texture3D");
            let w: i32 = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
            let h: i32 = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
            let d: i32 = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
            let fmt: i32 = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
            let flags: u32 = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
            let raw = zengine_core::base64::decode(v);
            match upload_runtime_tex3d(e, existing, tex_name, w, h, d, fmt, flags, &raw) {
                Some(key) => r.str(&key),
                None => 0,
            }
        }
        "render.tex3dRelease" => {
            if k.starts_with("tex3d:") {
                e.db().borrow_mut().register_transient_texture(k, None);
            }
            r.num(1.0)
        }
        // "width height" of a render texture (asset or made by a script); nothing for other references.
        "render.rtSize" => match e.db().borrow_mut().load_texture(k).filter(|t| t.render_target) {
            Some(t) => r.str(&format!("{} {}", t.width, t.height)),
            None => 0,
        },
        // Camera.Render: the camera draws into its target with the next frame (even when disabled).
        "render.cameraRender" => {
            let id = id_of(k);
            let mut q = e.camera_render_requests.borrow_mut();
            if !q.contains(&id) {
                q.push(id);
            }
            r.num(1.0)
        }
        // Camera.AddCommandBuffer(CameraEvent, CommandBuffer): k = "<cameraId> <event>", v = CommandBuffer JSON.
        "render.camAddCmdBuf" => {
            let mut parts = k.split_whitespace();
            let cid: ObjectId = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
            let ev = parts.next().and_then(|s| s.parse::<i32>().ok()).and_then(zengine_render::CameraEvent::from_i32);
            let cb = serde_json::from_str::<Json>(v).ok().and_then(|j| zengine_render::CommandBuffer::from_json(&j));
            match (cid, ev, cb) {
                (id, Some(ev), Some(cb)) if id != 0 => {
                    e.add_camera_command_buffer(id, ev, std::sync::Arc::new(cb));
                    r.num(1.0)
                }
                _ => 0,
            }
        }
        // Camera.RemoveCommandBuffer(CameraEvent, CommandBuffer): k = "<cameraId> <event>", v = buffer name.
        "render.camRemoveCmdBuf" => {
            let mut parts = k.split_whitespace();
            let cid: ObjectId = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
            let ev = parts.next().and_then(|s| s.parse::<i32>().ok()).and_then(zengine_render::CameraEvent::from_i32);
            match (cid, ev) {
                (id, Some(ev)) if id != 0 => r.num(e.remove_camera_command_buffer(id, ev, v) as f32),
                _ => 0,
            }
        }
        // Camera.RemoveCommandBuffers(CameraEvent) / RemoveAllCommandBuffers(): k = "<cameraId>", v = optional event.
        "render.camRemoveAllCmdBufs" => {
            let cid = id_of(k);
            if cid == 0 {
                return 0;
            }
            let ev = if v.trim().is_empty() {
                None
            } else {
                let Some(ev) = v.trim().parse::<i32>().ok().and_then(zengine_render::CameraEvent::from_i32) else {
                    return 0;
                };
                Some(ev)
            };
            e.remove_all_camera_command_buffers(cid, ev);
            r.num(1.0)
        }
        // Count of attached command buffers: k = "<cameraId> [event]", optional v = event.
        "render.camCmdBufCount" => {
            let mut parts = k.split_whitespace();
            let cid: ObjectId = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
            if cid == 0 {
                return r.num(0.0);
            }
            let ev_token = parts.next().filter(|s| !s.is_empty()).or_else(|| (!v.trim().is_empty()).then(|| v.trim()));
            let list = e.camera_command_buffers_for(cid);
            let count = match ev_token {
                None => list.len(),
                Some(tok) => match tok.parse::<i32>().ok().and_then(zengine_render::CameraEvent::from_i32) {
                    Some(ev) => list.iter().filter(|(e, _)| *e == ev).count(),
                    None => 0,
                },
            };
            r.num(count as f32)
        }
        // Graphics.ExecuteCommandBuffer / Graphics.Blit: v = CommandBuffer JSON.
        "render.execCmdBuf" => {
            let Some(cb) =
                serde_json::from_str::<Json>(v).ok().and_then(|j| zengine_render::CommandBuffer::from_json(&j))
            else {
                return 0;
            };
            match crate::bridge::with_renderer(|rend| {
                let mut db = e.db().borrow_mut();
                rend.execute_command_buffer(&mut db, &cb, None)
            }) {
                Some(Ok(())) => r.num(1.0),
                Some(Err(err)) => {
                    zengine_core::log_error!("Graphics.ExecuteCommandBuffer: {err}");
                    0
                }
                None => 0,
            }
        }
        // VisualEffect: events (SendEvent, Play, Stop), Reinit, and exposed property values ("x y z w"; get falls back
        // to the graph's default; has answers whether the graph exposes the property).
        "vfx.event" | "vfx.reinit" | "vfx.set" | "vfx.reset" => {
            let mut scene = e.scene().borrow_mut();
            let Some(ve) = scene.get_as_mut::<zengine_scene::components::VisualEffect>(id_of(k)) else { return 0 };
            match s {
                "vfx.event" => ve.send_event(v),
                "vfx.reinit" => ve.reinits += 1,
                "vfx.set" => {
                    let (prop, rest) = v.split_once(' ').unwrap_or((v, ""));
                    let mut x = [0.0f32; 4];
                    scan_f32(rest, &mut x);
                    if !ve.property_overrides.is_object() {
                        ve.property_overrides = Json::Object(Default::default());
                    }
                    ve.property_overrides[prop] = Json::from(x.map(|f| f as f64).to_vec());
                }
                _ => {
                    if let Some(o) = ve.property_overrides.as_object_mut() {
                        o.remove(v);
                    }
                }
            }
            r.num(1.0)
        }
        "vfx.get" | "vfx.has" => {
            let scene = e.scene().borrow();
            let Some(ve) = scene.get_as::<zengine_scene::components::VisualEffect>(id_of(k)) else { return 0 };
            let abs = {
                let db = e.db().borrow();
                let path = db.path_from_ref(&ve.visual_effect_asset);
                if path.is_empty() { std::path::PathBuf::new() } else { db.absolute_path(&path) }
            };
            let exposed = vfx_exposed_property(&abs, v);
            if s == "vfx.has" {
                return r.num(if exposed.is_some() { 1.0 } else { 0.0 });
            }
            let value = ve.overrides().get(v).copied().or(exposed).unwrap_or([0.0; 4]);
            r.str(&format!("{} {} {} {}", value[0], value[1], value[2], value[3]))
        }
        // ReflectionProbe.RenderProbe: a Via Scripting probe draws its cubemap again; the request count.
        "render.probeRender" => {
            let mut scene = e.scene().borrow_mut();
            let Some(p) = scene.get_as_mut::<zengine_scene::components::ReflectionProbe>(id_of(k)) else { return 0 };
            p.render_requests += 1;
            r.num(p.render_requests as f32)
        }
        // A skinned renderer's bone objects as space-separated ids (0 where one is gone).
        "render.getBones" => {
            let scene = e.scene().borrow();
            let Some(sm) = scene.get_as::<SkinnedMeshRenderer>(id_of(k)) else { return 0 };
            let ids: Vec<String> = sm.bone_objects(&scene).iter().map(|b| b.unwrap_or(0).to_string()).collect();
            r.large(&ids.join(" "))
        }
        "render.setBones" => {
            let mut scene = e.scene().borrow_mut();
            let Some(sm) = scene.get_as_mut::<SkinnedMeshRenderer>(id_of(k)) else { return 0 };
            sm.bones =
                Json::Array(v.split_whitespace().map(|b| json!({"$ref": b.parse::<u32>().unwrap_or(0)})).collect());
            r.num(1.0)
        }
        "render.getBlock" => {
            let scene = e.scene().borrow();
            let Some(mr) = scene.get_as::<MeshRenderer>(id_of(k)) else { return 0 };
            r.str(&dump(&mr.property_block))
        }
        "render.setBlock" | "render.keyword" => {
            let mut scene = e.scene().borrow_mut();
            let Some(mr) = scene.get_as_mut::<MeshRenderer>(id_of(k)) else { return 0 };
            match s {
                "render.setBlock" => {
                    mr.property_block = match serde_json::from_str::<Json>(v) {
                        Ok(j @ Json::Object(_)) => j,
                        _ => json!({}),
                    };
                    r.num(1.0)
                }
                _ => {
                    let (kw, on) = match v.find('|') {
                        Some(b) => (&v[..b], &v[b + 1..] == "1"),
                        None => (v, false),
                    };
                    let at = mr.keywords.iter().position(|x| x == kw);
                    match (on, at) {
                        (true, None) => mr.keywords.push(kw.to_owned()),
                        (false, Some(i)) => {
                            mr.keywords.remove(i);
                        }
                        _ => {}
                    }
                    r.num(1.0)
                }
            }
        }
        "render.objectBounds" => {
            let go = id_of(k);
            let mut db = e.db().borrow_mut();
            let mut scene = e.scene().borrow_mut();
            let Some(b) = zengine_assets::object_bounds(&mut db, &mut scene, go) else {
                return r.str("");
            };
            let c = b.center();
            let s = b.max - b.min;
            r.str(&format!("{} {} {} {} {} {}", c.x, c.y, c.z, s.x, s.y, s.z))
        }
        "render.sortingLayerIndex" => {
            let layers = &e.settings().sorting_layers;
            let idx = layers.iter().position(|n| n == k).unwrap_or(0);
            r.num(idx as f32)
        }
        "render.sortingLayerName" => {
            let layers = &e.settings().sorting_layers;
            let name = k.trim().parse::<usize>().ok().and_then(|i| layers.get(i)).map_or("Default", String::as_str);
            r.str(name)
        }
        _ => 0,
    }
}

// ---- cloth -------------------------------------------------------------------------------------------------------

/// The object lists of a Cloth: "cloth.getRefs" answers their ids, "cloth.setRefs" takes "list|id id ...".
pub(super) fn cloth(e: &Engine, s: &str, k: &str, v: &str, r: &Reply) -> i32 {
    let (list, ids) = v.split_once('|').unwrap_or((v, ""));
    if s == "cloth.getRefs" {
        let scene = e.scene().borrow();
        let Some(c) = scene.get_as::<Cloth>(id_of(k)) else { return 0 };
        let refs = match list {
            "rootBones" => &c.root_bones,
            "colliders" => &c.colliders,
            "fixedBones" => &c.fixed_bones,
            "additionalRenderers" => &c.additional_renderers,
            _ => return 0,
        };
        let mut out = String::with_capacity(refs.len() * 11);
        for (idx, id) in refs.iter().enumerate() {
            if idx > 0 {
                out.push(' ');
            }
            let _ = write!(out, "{id}");
        }
        return r.large(&out);
    }
    if s == "cloth.setRefs" {
        let mut scene = e.scene().borrow_mut();
        let Some(c) = scene.get_as_mut::<Cloth>(id_of(k)) else { return 0 };
        let refs = match list {
            "rootBones" => &mut c.root_bones,
            "colliders" => &mut c.colliders,
            "fixedBones" => &mut c.fixed_bones,
            "additionalRenderers" => &mut c.additional_renderers,
            _ => return 0,
        };
        *refs = ids.split_whitespace().map(|id| id.parse().unwrap_or(0)).collect();
        return r.num(1.0);
    }
    0
}

thread_local! {
    static VFX_CACHE: RefCell<FastMap<std::path::PathBuf, (u64, Option<zengine_render::vfx::VfxAsset>)>> =
        RefCell::new(FastMap::default());
}

fn vfx_exposed_property(abs: &std::path::Path, prop: &str) -> Option<[f32; 4]> {
    if abs.as_os_str().is_empty() {
        return None;
    }
    let stamp = zengine_core::files::file_stamp(abs);
    VFX_CACHE.with(|cell| {
        let mut cache = cell.borrow_mut();
        if let Some((cached_stamp, graph)) = cache.get(abs)
            && *cached_stamp == stamp
        {
            return graph.as_ref().and_then(|g| g.properties.iter().find(|p| p.name == prop).map(|p| p.value));
        }
        let graph = zengine_core::files::read_text_file(abs)
            .ok()
            .and_then(|t| serde_json::from_str::<Json>(&t).ok())
            .and_then(|j| zengine_render::vfx::VfxAsset::from_json(&j));
        let val = graph.as_ref().and_then(|g| g.properties.iter().find(|p| p.name == prop).map(|p| p.value));
        if cache.len() > 256 {
            cache.clear();
        }
        cache.insert(abs.to_path_buf(), (stamp, graph));
        val
    })
}

/// Shared raw binary uploader for runtime GPU meshes (`render.meshUpload` and `binary_op(1)`).
pub(super) fn upload_runtime_mesh(
    e: &Engine,
    existing: &str,
    mesh_name: &str,
    vcount: usize,
    icount: usize,
    flags: u32,
    raw: &[u8],
) -> Option<String> {
    static NEXT_MESH: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1);
    let has_n = (flags & 1) != 0;
    let has_uv = (flags & 2) != 0;
    let has_uv2 = (flags & 4) != 0;
    let need = vcount
        .saturating_mul(12 + if has_n { 12 } else { 0 } + if has_uv { 8 } else { 0 } + if has_uv2 { 8 } else { 0 })
        .saturating_add(icount.saturating_mul(4));
    if vcount == 0 || raw.len() < need {
        return None;
    }
    let read_f32 = |off: &mut usize| -> f32 {
        let b = [raw[*off], raw[*off + 1], raw[*off + 2], raw[*off + 3]];
        *off += 4;
        f32::from_le_bytes(b)
    };
    let read_u32 = |off: &mut usize| -> u32 {
        let b = [raw[*off], raw[*off + 1], raw[*off + 2], raw[*off + 3]];
        *off += 4;
        u32::from_le_bytes(b)
    };
    let mut off = 0usize;
    let mut mesh = e.db().borrow_mut().runtime_mesh_storage(vcount, icount);
    mesh.name.push_str(if mesh_name.is_empty() { "RuntimeMesh" } else { mesh_name });
    let vertices = &mut mesh.vertices;
    vertices.reserve(vcount);
    for _ in 0..vcount {
        let x = read_f32(&mut off);
        let y = read_f32(&mut off);
        let z = read_f32(&mut off);
        vertices.push(zengine_assets::Vertex {
            position: zengine_math::Vec3::new(x, y, z),
            normal: Vec3::ZERO,
            uv: zengine_math::Vec2::new(0.0, 0.0),
        });
    }
    if has_n {
        for vtx in vertices.iter_mut() {
            vtx.normal = zengine_math::Vec3::new(read_f32(&mut off), read_f32(&mut off), read_f32(&mut off));
        }
    }
    if has_uv {
        for vtx in vertices.iter_mut() {
            vtx.uv = zengine_math::Vec2::new(read_f32(&mut off), read_f32(&mut off));
        }
    }
    if has_uv2 {
        let uv1 = &mut mesh.uv1;
        uv1.reserve(vcount);
        for _ in 0..vcount {
            uv1.push(zengine_math::Vec2::new(read_f32(&mut off), read_f32(&mut off)));
        }
    }
    let indices = &mut mesh.indices;
    indices.reserve(icount);
    for _ in 0..icount {
        let index = read_u32(&mut off);
        if index as usize >= vcount {
            return None;
        }
        indices.push(index);
    }
    if !has_n {
        for tri in indices.as_chunks::<3>().0 {
            let [a, b, c] = tri.map(|i| i as usize);
            let normal =
                (vertices[b].position - vertices[a].position).cross(vertices[c].position - vertices[a].position);
            vertices[a].normal += normal;
            vertices[b].normal += normal;
            vertices[c].normal += normal;
        }
        for vtx in vertices {
            let n = vtx.normal;
            vtx.normal = if n.dot(n) > 1e-12 { n.normalize() } else { Vec3::UP };
        }
    }
    mesh.recalculate_bounds();
    let key = if existing.starts_with("mesh:") {
        existing.to_owned()
    } else {
        format!("mesh:{}", NEXT_MESH.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
    };
    e.db().borrow_mut().register_transient_mesh(&key, Some(std::sync::Arc::new(mesh)));
    Some(key)
}

/// Shared raw binary uploader for runtime GPU 3D textures (`render.tex3dUpload` and `binary_op(10)`).
#[allow(clippy::too_many_arguments)]
pub(super) fn upload_runtime_tex3d(
    e: &Engine,
    existing: &str,
    tex_name: &str,
    w: i32,
    h: i32,
    d: i32,
    fmt: i32,
    flags: u32,
    raw: &[u8],
) -> Option<String> {
    static NEXT_TEX3D: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1);
    if w <= 0 || h <= 0 || d <= 0 || w > 2048 || h > 2048 || d > 2048 {
        return None;
    }
    let format = zengine_assets::TextureFormat::from_i32(fmt);
    let srgb = (flags & 1) != 0;
    let wrap = ((flags >> 1) & 3) as i32;
    let filter = ((flags >> 3) & 3) as i32;
    let name = if tex_name.is_empty() { "Texture3D" } else { tex_name };
    let tex = zengine_assets::Texture::volume_3d(name, w, h, d, format, srgb, filter, wrap, raw.to_vec());
    let key = if existing.starts_with("tex3d:") {
        existing.to_owned()
    } else {
        format!("tex3d:{}", NEXT_TEX3D.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
    };
    e.db().borrow_mut().register_transient_texture(&key, Some(std::sync::Arc::new(tex)));
    Some(key)
}

// ---- navigation --------------------------------------------------------------------------------------------------

fn path_status(s: NavPathStatus) -> i32 {
    s as i32
}

/// Copies up to `cap` corner positions into `out` (3 floats each) and writes `st` to `status`. Returns total corners.
///
/// # Safety
/// `out` is null or holds `cap * 3` floats; `status` is null or points to one `i32`.
unsafe fn write_corners(st: NavPathStatus, corners: &[Vec3], out: *mut f32, cap: i32, status: *mut i32) -> i32 {
    if !status.is_null() {
        // SAFETY: caller guarantees `status` points to one writable i32.
        unsafe { *status = path_status(st) };
    }
    if !out.is_null() && cap > 0 {
        let n = corners.len().min(cap as usize);
        for (i, c) in corners[..n].iter().enumerate() {
            // SAFETY: caller guarantees `out` holds `cap * 3` floats.
            unsafe {
                let p = out.add(i * 3);
                *p = c.x;
                *p.add(1) = c.y;
                *p.add(2) = c.z;
            }
        }
    }
    corners.len() as i32
}

/// What `NativeApi::nav_agent_state` returns for a NavMeshAgent component.
fn agent_state(e: &Engine, id: ObjectId, field: Option<i32>) -> Option<[f32; 18]> {
    let scene = e.scene().borrow();
    let a = scene.get_as::<NavMeshAgent>(id)?;
    let corner = a.corner.max(0) as usize;
    let remaining = if field.is_none_or(|f| f == 1) { a.remaining_distance() } else { 0. };
    let on_mesh = field.is_none_or(|f| f == 8) && {
        let owner = scene.component_owner(id)?;
        let raw_pos = scene.position(owner);
        let nav = e.navigation().borrow();
        let pos = if nav.is_2d_at(raw_pos) {
            raw_pos - Vec3::new(0.0, 0.0, a.base_offset)
        } else {
            raw_pos - Vec3::new(0.0, a.base_offset, 0.0)
        };
        nav.sample_position(pos, a.height * 0.5, -1).is_some()
    };
    let steer = if a.corner >= 0 && corner < a.corners.len() { a.corners[corner] } else { a.next_position };
    let b = |x: bool| if x { 1.0 } else { 0.0 };
    let (v, d, n) = (a.velocity, a.destination, a.next_position);
    Some([
        b(a.has_destination && !a.corners.is_empty()),
        remaining,
        b(a.is_stopped),
        path_status(a.path_status) as f32,
        v.x,
        v.y,
        v.z,
        b(a.on_link),
        b(on_mesh),
        d.x,
        d.y,
        d.z,
        n.x,
        n.y,
        n.z,
        steer.x,
        steer.y,
        steer.z,
    ])
}

unsafe extern "C" fn nav_agent_state(comp: u32, out: *mut f32) -> i32 {
    bridge("nav_agent_state", 0, |e| {
        let Some(state) = agent_state(e, comp, None) else { return 0 };
        // SAFETY: 18 floats.
        unsafe { write(out, &state) };
        1
    })
}

#[allow(clippy::too_many_arguments)]
unsafe extern "C" fn nav_query(
    kind: i32,
    p0: *const f32,
    p1: *const f32,
    max_distance: f32,
    area_mask: i32,
    out: *mut f32,
    cap: i32,
    status: *mut i32,
) -> i32 {
    bridge("nav_query", 0, |e| match kind {
        0 | 1 => {
            // SAFETY: 3 floats each (or null).
            let src = unsafe { read3(p0) };
            let nav = e.navigation().borrow();
            let h = if kind == 0 {
                nav.sample_position(src, max_distance, area_mask).unwrap_or_default()
            } else {
                // SAFETY: 3 floats (or null).
                let dst = unsafe { read3(p1) };
                nav.raycast(src, dst, area_mask)
            };
            // SAFETY: room for 4 floats (or null).
            unsafe { write(out, &[h.position.x, h.position.y, h.position.z, h.distance]) };
            if !status.is_null() {
                // SAFETY: one i32.
                unsafe { *status = h.area };
            }
            h.hit as i32
        }
        2 => {
            // SAFETY: 3 floats each (or null).
            let (src, dst) = unsafe { (read3(p0), read3(p1)) };
            let settings = e.settings();
            let path = e.navigation().borrow().calculate_path(src, dst, area_mask, &settings.nav_areas);
            match path {
                // SAFETY: caller provides `cap * 3` floats in `out` and one i32 in `status`.
                Some(p) => unsafe { write_corners(p.status, &p.corners, out, cap, status) },
                None => unsafe { write_corners(NavPathStatus::Invalid, &[], out, cap, status) },
            }
        }
        _ => 0,
    })
}

unsafe extern "C" fn nav_agent_op(
    comp: u32,
    op: i32,
    flag: i32,
    vec: *const f32,
    out: *mut f32,
    cap: i32,
    status: *mut i32,
) -> i32 {
    bridge("nav_agent_op", 0, |e| match op {
        0 => {
            if e.scene().borrow().get_as::<NavMeshAgent>(comp).is_none() || vec.is_null() {
                return 0;
            }
            // SAFETY: 3 floats.
            let target = unsafe { read3(vec) };
            let settings = e.settings();
            let mut scene = e.scene().borrow_mut();
            e.navigation().borrow_mut().set_destination(&mut scene, comp, target, &settings.nav_areas) as i32
        }
        1 => {
            if let Some(a) = e.scene().borrow_mut().get_as_mut::<NavMeshAgent>(comp) {
                a.has_destination = false;
                a.replace_corners(Vec::new());
                a.link_at.clear();
                a.path_status = NavPathStatus::Invalid;
            }
            1
        }
        2 => {
            if e.scene().borrow().get_as::<NavMeshAgent>(comp).is_none() || vec.is_null() {
                return 0;
            }
            // SAFETY: 3 floats.
            let pos = unsafe { read3(vec) };
            let mut scene = e.scene().borrow_mut();
            e.navigation().borrow_mut().warp(&mut scene, comp, pos);
            1
        }
        3 => {
            if e.scene().borrow().get_as::<NavMeshAgent>(comp).is_none() || vec.is_null() {
                return 0;
            }
            // SAFETY: 3 floats.
            let delta = unsafe { read3(vec) };
            let mut scene = e.scene().borrow_mut();
            let owner = scene.component_owner(comp).unwrap_or(0);
            let (base_off, mask) = {
                let Some(a) = scene.get_as::<NavMeshAgent>(comp) else { return 0 };
                (a.base_offset, a.area_mask)
            };
            let from = scene.position(owner);
            let nav = e.navigation().borrow();
            let offset = if nav.is_2d_at(from) { Vec3::new(0.0, 0.0, base_off) } else { Vec3::new(0.0, base_off, 0.0) };
            let mut to = from + delta;
            let h = nav.raycast(from - offset, to - offset, mask);
            if h.hit {
                to = h.position + offset;
            }
            scene.set_position(owner, to);
            1
        }
        4 => {
            let mut scene = e.scene().borrow_mut();
            let owner = scene.component_owner(comp).unwrap_or(0);
            if let Some(a) = scene.get_as_mut::<NavMeshAgent>(comp)
                && a.on_link
            {
                a.on_link = false;
                a.corner = (a.corner + 1).min(a.corners.len() as i32 - 1);
                let is_2d = e.navigation().borrow().is_2d_at(a.link_end);
                let offset =
                    if is_2d { Vec3::new(0.0, 0.0, a.base_offset) } else { Vec3::new(0.0, a.base_offset, 0.0) };
                let to = a.link_end + offset;
                scene.set_position(owner, to);
            }
            1
        }
        5 => {
            if let Some(a) = e.scene().borrow_mut().get_as_mut::<NavMeshAgent>(comp) {
                a.is_stopped = flag != 0;
            }
            1
        }
        6 => {
            let scene = e.scene().borrow();
            let Some(a) = scene.get_as::<NavMeshAgent>(comp) else { return -1 };
            // SAFETY: caller provides `cap * 3` floats in `out` and one i32 in `status`.
            unsafe { write_corners(a.path_status, &a.corners, out, cap, status) }
        }
        9 if cap >= 18 && !out.is_null() => {
            let Some(state) = agent_state(e, comp, Some(flag)) else { return 0 };
            // SAFETY: the managed State holds 18 floats.
            unsafe { write(out, &state) };
            1
        }
        7 | 8 => {
            if e.scene().borrow().get_as::<NavMeshSurface>(comp).is_none() {
                return 0;
            }
            let mut db = e.db().borrow_mut();
            let mut scene = e.scene().borrow_mut();
            if op == 7 {
                let mut report = String::new();
                let data = zengine_nav::bake(&mut db, &mut scene, comp, Some(&mut report));
                let name =
                    scene.component_owner(comp).and_then(|g| scene.get(g)).map_or(String::new(), |g| g.name.clone());
                log_info!("NavMeshSurface '{name}': {report}");
                if let Some(surface) = scene.get_as_mut::<NavMeshSurface>(comp) {
                    zengine_nav::set_surface_data(surface, data);
                }
            } else if let Some(surface) = scene.get_as_mut::<NavMeshSurface>(comp) {
                zengine_nav::set_surface_data(surface, None);
                surface.nav_mesh_data.clear();
            }
            if e.state() != PlayState::Edit {
                e.navigation().borrow_mut().attach(&mut db, &mut scene);
            }
            scene.get_as::<NavMeshSurface>(comp).is_some_and(|s| s.data.is_some()) as i32
        }
        _ => 0,
    })
}

unsafe extern "C" fn nav_area(op: i32, index: i32, name: *const c_char, value: *mut f32) -> i32 {
    bridge("nav_area", if op == 0 { -1 } else { 0 }, |e| match op {
        0 => {
            let s = if name.is_null() {
                ""
            } else {
                // SAFETY: NUL-terminated UTF-8 from managed code.
                unsafe { CStr::from_ptr(name) }.to_str().unwrap_or("")
            };
            e.settings().nav_area_from_name(s)
        }
        1 => {
            let settings = e.settings();
            let cost = e.navigation().borrow().area_cost(index, &settings.nav_areas);
            // SAFETY: one float or null.
            unsafe { write(value, &[cost]) };
            1
        }
        2 => {
            if value.is_null() {
                return 0;
            }
            // SAFETY: one float.
            let cost = unsafe { *value };
            e.navigation().borrow_mut().set_area_cost(index, cost);
            1
        }
        _ => 0,
    })
}

unsafe extern "C" fn p2d_op(op: i32, a: u32, b: u32, f: f32, p: *const f32, out: *mut f32) -> i32 {
    bridge("p2d_op", 0, |e| match op {
        0 => e.physics_2d().borrow().is_awake(a) as i32,
        1 => {
            e.physics_2d().borrow_mut().set_awake(a, b != 0);
            1
        }
        2 => {
            let m = e.physics_2d().borrow().mass(a);
            // SAFETY: one float or null.
            unsafe { write(out, &[m]) };
            1
        }
        3 => {
            if p.is_null() {
                return 0;
            }
            // SAFETY: two floats.
            let xy = unsafe { std::slice::from_raw_parts(p, 2) };
            e.physics_2d().borrow_mut().set_position(a, Vec2::new(xy[0], xy[1]));
            1
        }
        4 => {
            e.physics_2d().borrow_mut().set_rotation(a, f);
            1
        }
        5 => {
            let w = e.physics_2d().borrow();
            let g2 = if w.active() { w.gravity() } else { e.settings().gravity_2d };
            // SAFETY: two floats or null.
            unsafe { write(out, &[g2.x, g2.y]) };
            1
        }
        6 => {
            if p.is_null() {
                return 0;
            }
            // SAFETY: two floats.
            let xy = unsafe { std::slice::from_raw_parts(p, 2) };
            let g2 = Vec2::new(xy[0], xy[1]);
            e.physics_2d().borrow_mut().set_gravity(g2);
            e.settings_mut().gravity_2d = g2;
            1
        }
        7 => {
            if f == 0.0 {
                let scene = e.scene().borrow();
                let Some(j) = scene.component(a).and_then(|c| joint_base_ref(&c.data)) else {
                    return 0;
                };
                return j.connected_body as i32;
            }
            let mut scene = e.scene().borrow_mut();
            let Some(j) = scene.component_mut(a).and_then(|c| joint_base_mut(&mut c.data)) else {
                return 0;
            };
            j.connected_body = b;
            j.connected_body as i32
        }
        8 => {
            let scene = e.scene().borrow();
            let Some((lo, hi)) = e.physics_2d().borrow().collider_bounds(&scene, a) else {
                return 0;
            };
            let z = scene.component_owner(a).map_or(0.0, |owner| scene.position(owner).z);
            let vals =
                [(lo.x + hi.x) * 0.5, (lo.y + hi.y) * 0.5, z, (hi.x - lo.x).max(0.0), (hi.y - lo.y).max(0.0), 0.0];
            // SAFETY: six floats or null.
            unsafe { write(out, &vals) };
            1
        }
        9 => {
            if p.is_null() {
                return 0;
            }
            // SAFETY: two floats.
            let xy = unsafe { std::slice::from_raw_parts(p, 2) };
            let scene = e.scene().borrow();
            let pt = e.physics_2d().borrow().closest_point(&scene, a, Vec2::new(xy[0], xy[1]));
            // SAFETY: two floats or null.
            unsafe { write(out, &[pt.x, pt.y]) };
            1
        }
        10 => {
            let (l1, l2) = (a as i32, b as i32);
            let ignore = f != 0.0;
            if (0..32).contains(&l1) && (0..32).contains(&l2) {
                let mut st = e.settings_mut();
                if ignore {
                    st.collision_matrix[l1 as usize] &= !(1u32 << l2 as usize);
                    st.collision_matrix[l2 as usize] &= !(1u32 << l1 as usize);
                } else {
                    st.collision_matrix[l1 as usize] |= 1u32 << l2 as usize;
                    st.collision_matrix[l2 as usize] |= 1u32 << l1 as usize;
                }
                let m = st.collision_matrix;
                drop(st);
                e.physics_2d().borrow_mut().set_collision_matrix(m);
            }
            1
        }
        11 => {
            let (l1, l2) = (a as i32, b as i32);
            let ignored = e.physics_2d().borrow().get_ignore_layer_collision(l1, l2).unwrap_or_else(|| {
                if (0..32).contains(&l1) && (0..32).contains(&l2) {
                    (e.settings().collision_matrix[l1 as usize] & (1u32 << l2 as usize)) == 0
                } else {
                    false
                }
            });
            ignored as i32
        }
        12 => {
            let l = a as i32;
            let mask =
                e.physics_2d().borrow().get_layer_collision_mask(l).unwrap_or_else(|| {
                    if (0..32).contains(&l) { e.settings().collision_matrix[l as usize] } else { 0 }
                });
            mask as i32
        }
        13 => {
            e.physics_2d().borrow_mut().ignore_collision(a, b, f != 0.0);
            1
        }
        _ => 0,
    })
}

unsafe extern "C" fn sorting_layer_op(op: i32, index: i32, name: *const c_char, buf: *mut c_char, cap: i32) -> i32 {
    bridge("sorting_layer_op", 0, |e| match op {
        0 => {
            let key = if name.is_null() {
                ""
            } else {
                // SAFETY: NUL-terminated UTF-8 from managed code.
                unsafe { CStr::from_ptr(name) }.to_str().unwrap_or("")
            };
            let layers = &e.settings().sorting_layers;
            layers.iter().position(|n| n == key).unwrap_or(0) as i32
        }
        1 => {
            let layers = &e.settings().sorting_layers;
            let s = usize::try_from(index).ok().and_then(|i| layers.get(i)).map_or("Default", String::as_str);
            // SAFETY: caller provides `cap` bytes.
            unsafe { copy_str(s, buf, cap) }
        }
        _ => 0,
    })
}

fn shader_set_keyword(name: &str, enable: bool) {
    let mut g = zengine_render::shader::shader_globals();
    let changed = if enable {
        if g.keywords.contains(name) { false } else { g.keywords.insert(name.to_owned()) }
    } else {
        g.keywords.remove(name)
    };
    if changed {
        g.version += 1;
    }
}

fn shader_is_keyword(name: &str) -> bool {
    zengine_render::shader::shader_globals().keywords.contains(name)
}

fn shader_set_global_vec4(name: &str, x: [f32; 4]) {
    let mut g = zengine_render::shader::shader_globals();
    let val = zengine_math::Vec4::new(x[0], x[1], x[2], x[3]);
    if let Some(slot) = g.values.get_mut(name) {
        if *slot == val {
            return;
        }
        *slot = val;
    } else {
        g.values.insert(name.to_owned(), val);
    }
    g.version += 1;
}

fn shader_set_global_texture(name: &str, tex: &str) {
    let mut g = zengine_render::shader::shader_globals();
    if tex.is_empty() {
        if g.textures.remove(name).is_some() {
            g.version += 1;
        }
        return;
    }
    if let Some(slot) = g.textures.get_mut(name) {
        if slot == tex {
            return;
        }
        slot.clear();
        slot.push_str(tex);
    } else {
        g.textures.insert(name.to_owned(), tex.to_owned());
    }
    g.version += 1;
}

unsafe extern "C" fn shader_op(op: i32, name: *const c_char, v: *const f32, tex: *const c_char, _out: *mut f32) -> i32 {
    let name_str = if name.is_null() {
        ""
    } else {
        // SAFETY: NUL-terminated name.
        unsafe { CStr::from_ptr(name) }.to_str().unwrap_or("")
    };
    match op {
        0 => {
            let x = if v.is_null() {
                0.0
            } else {
                // SAFETY: one float.
                unsafe { *v }
            };
            shader_set_global_vec4(name_str, [x, 0.0, 0.0, 0.0]);
            1
        }
        1 | 2 => {
            let x = if v.is_null() {
                [0.0; 4]
            } else {
                // SAFETY: four floats.
                let s = unsafe { std::slice::from_raw_parts(v, 4) };
                [s[0], s[1], s[2], s[3]]
            };
            shader_set_global_vec4(name_str, x);
            1
        }
        3 => {
            let tex_str = if tex.is_null() {
                ""
            } else {
                // SAFETY: NUL-terminated texture ref.
                unsafe { CStr::from_ptr(tex) }.to_str().unwrap_or("")
            };
            shader_set_global_texture(name_str, tex_str);
            1
        }
        4 => {
            shader_set_keyword(name_str, true);
            1
        }
        5 => {
            shader_set_keyword(name_str, false);
            1
        }
        6 => i32::from(shader_is_keyword(name_str)),
        _ => 0,
    }
}

pub(super) fn fill(a: &mut NativeApi) {
    a.nav_agent_state = Some(nav_agent_state);
    a.nav_query = Some(nav_query);
    a.nav_agent_op = Some(nav_agent_op);
    a.nav_area = Some(nav_area);
    a.p2d_op = Some(p2d_op);
    a.sorting_layer_op = Some(sorting_layer_op);
    a.shader_op = Some(shader_op);
}
