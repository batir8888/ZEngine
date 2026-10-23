//! `engine_call` services of the world systems: tilemaps ("tile."), 2D physics ("p2d."), animation playables
//! ("anim."), shaders and renderers ("shader.", "render.", "vfx."), navigation ("nav.").

use serde_json::json;
use zengine_core::{Json, ObjectId, log_info};
use zengine_math::{Color, Vec2, Vec3};
use zengine_nav::NavHit;
use zengine_physics::{ForceMode, RaycastHit2D};
use zengine_scene::Component;
use zengine_scene::components::{
    DistanceJoint2D, EdgeCollider2D, FixedJoint2D, Grid, HingeJoint2D, Joint2DBase, Light2D, MeshRenderer,
    NavMeshAgent, NavMeshSurface, NavPathStatus, PolygonCollider2D, ShadowCaster2D, SkinnedMeshRenderer, SliderJoint2D,
    SpringJoint2D, Tilemap, WheelJoint2D, grid_of,
};
use zengine_tilemap::TileAsset;

use super::services::{Reply, dump, stem};
use super::{atof, atoi, gf, id_of, scan_f32, scan_i32};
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
    let mut scene = e.scene().borrow_mut();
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
                let rest: Vec<&str> = v.split_whitespace().skip(2).collect();
                scan_f32(&rest.join(" "), &mut col);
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
        "tile.count" => r.num(tm.cell_count() as f32),
        "tile.bounds" => match tm.bounds() {
            Some((x0, y0, x1, y1)) => r.str(&format!("{x0} {y0} {x1} {y1}")),
            None => r.str(""),
        },
        _ => 0,
    }
}

// ---- 2D physics ------------------------------------------------------------------------------------------------

fn hit_str(h: &RaycastHit2D) -> String {
    format!(
        "{} {} {} {} {} {} {} {} {}",
        h.hit as i32,
        h.game_object,
        h.collider,
        gf(h.point.x),
        gf(h.point.y),
        gf(h.normal.x),
        gf(h.normal.y),
        gf(h.distance),
        gf(h.fraction)
    )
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
    let go = id_of(k);
    let mut f = [0.0f32; 10];
    let mut read = |t: &str, n: usize| {
        f = [0.0; 10];
        scan_f32(t, &mut f[..n]);
        f
    };
    let id_list = |ids: &[ObjectId]| r.large(&ids.iter().map(|i| format!("{i} ")).collect::<String>());
    match s {
        "p2d.velocity" => {
            return match e.physics_2d().borrow().velocity(go) {
                Some((v, a)) => r.str(&format!("{} {} {}", gf(v.x), gf(v.y), gf(a))),
                None => r.str("0 0 0"),
            };
        }
        "p2d.setVelocity" => {
            let f = read(v, 2);
            e.physics_2d().borrow_mut().set_velocity(go, Vec2::new(f[0], f[1]));
            return r.num(1.0);
        }
        "p2d.setAngular" => {
            e.physics_2d().borrow_mut().set_angular_velocity(go, atof(v));
            return r.num(1.0);
        }
        "p2d.force" => {
            let f = read(v, 3);
            e.physics_2d().borrow_mut().add_force(go, Vec2::new(f[0], f[1]), ForceMode::from_i32(f[2] as i32));
            return r.num(1.0);
        }
        "p2d.forceAt" => {
            let f = read(v, 5);
            e.physics_2d().borrow_mut().add_force_at_position(
                go,
                Vec2::new(f[0], f[1]),
                Vec2::new(f[2], f[3]),
                ForceMode::from_i32(f[4] as i32),
            );
            return r.num(1.0);
        }
        "p2d.torque" => {
            let f = read(v, 2);
            e.physics_2d().borrow_mut().add_torque(go, f[0], ForceMode::from_i32(f[1] as i32));
            return r.num(1.0);
        }
        "p2d.move" => {
            let f = read(v, 2);
            e.physics_2d().borrow_mut().move_position(go, Vec2::new(f[0], f[1]));
            return r.num(1.0);
        }
        "p2d.rotate" => {
            e.physics_2d().borrow_mut().move_rotation(go, atof(v));
            return r.num(1.0);
        }
        "p2d.mass" => return r.num(e.physics_2d().borrow().mass(go)),
        "p2d.isAwake" => return r.num(if e.physics_2d().borrow().is_awake(go) { 1.0 } else { 0.0 }),
        "p2d.setAwake" => {
            e.physics_2d().borrow_mut().set_awake(go, v == "1");
            return r.num(1.0);
        }
        "p2d.gravity" => {
            let w = e.physics_2d().borrow();
            let g2 = if w.active() { w.gravity() } else { e.settings().gravity_2d };
            return r.str(&format!("{} {}", gf(g2.x), gf(g2.y)));
        }
        "p2d.setGravity" => {
            let f = read(v, 2);
            let g2 = Vec2::new(f[0], f[1]);
            e.physics_2d().borrow_mut().set_gravity(g2);
            e.settings_mut().gravity_2d = g2;
            return r.num(1.0);
        }
        _ => {}
    }
    // Queries: a1 = numbers, a2 = "mask triggers".
    let mut m = [-1i32, 0];
    scan_i32(v, &mut m);
    let (mask, trig) = (m[0] as u32, m[1] != 0);
    let w = e.physics_2d().borrow();
    match s {
        "p2d.raycast" => {
            let f = read(k, 5);
            r.str(&hit_str(&w.raycast(Vec2::new(f[0], f[1]), Vec2::new(f[2], f[3]), f[4], mask, trig)))
        }
        "p2d.raycastAll" => {
            let f = read(k, 5);
            let hits = w.raycast_all(Vec2::new(f[0], f[1]), Vec2::new(f[2], f[3]), f[4], mask, trig);
            r.large(&hits.iter().map(|h| hit_str(h) + ";").collect::<String>())
        }
        "p2d.overlapCircle" => {
            let f = read(k, 3);
            id_list(&w.overlap_circle(Vec2::new(f[0], f[1]), f[2], mask, trig))
        }
        "p2d.overlapBox" => {
            let f = read(k, 5);
            id_list(&w.overlap_box(Vec2::new(f[0], f[1]), Vec2::new(f[2], f[3]), f[4], mask, trig))
        }
        "p2d.overlapPoint" => {
            let f = read(k, 2);
            id_list(&w.overlap_point(Vec2::new(f[0], f[1]), mask, trig))
        }
        "p2d.circleCast" => {
            let f = read(k, 6);
            r.str(&hit_str(&w.circle_cast(Vec2::new(f[0], f[1]), f[2], Vec2::new(f[3], f[4]), f[5], mask, trig)))
        }
        "p2d.boxCast" => {
            let f = read(k, 8);
            r.str(&hit_str(&w.box_cast(
                Vec2::new(f[0], f[1]),
                Vec2::new(f[2], f[3]),
                f[4],
                Vec2::new(f[5], f[6]),
                f[7],
                mask,
                trig,
            )))
        }
        "p2d.connected" => {
            drop(w);
            let mut scene = e.scene().borrow_mut();
            let Some(j) = scene.component_mut(go).and_then(|c| joint_base_mut(&mut c.data)) else {
                return r.num(0.0);
            };
            if !v.is_empty() {
                j.connected_body = id_of(v);
            }
            r.num(j.connected_body as f32)
        }
        "p2d.points" => {
            // PolygonCollider2D / EdgeCollider2D points as "x y;x y;..."
            drop(w);
            let mut scene = e.scene().borrow_mut();
            let Some(pts) = scene.component_mut(go).and_then(|c| points_mut(&mut c.data)) else { return 0 };
            if !v.is_empty() {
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
            let mut out = String::new();
            for p in pts.as_array().map(Vec::as_slice).unwrap_or(&[]) {
                if let Some(a) = p.as_array().filter(|a| a.len() >= 2) {
                    let x = a[0].as_f64().unwrap_or(0.0) as f32;
                    let y = a[1].as_f64().unwrap_or(0.0) as f32;
                    out += &format!("{} {};", gf(x), gf(y));
                }
            }
            r.large(&out)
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
            let mut g = zengine_render::shader::shader_globals();
            let changed = if v == "1" { g.keywords.insert(k.to_owned()) } else { g.keywords.remove(k) };
            if changed {
                g.version += 1;
            }
            r.num(1.0)
        }
        "shader.isKeyword" => {
            r.num(if zengine_render::shader::shader_globals().keywords.contains(k) { 1.0 } else { 0.0 })
        }
        "shader.setGlobal" => {
            let mut x = [0.0f32; 4];
            scan_f32(v, &mut x);
            let mut g = zengine_render::shader::shader_globals();
            g.values.insert(k.to_owned(), zengine_math::Vec4::new(x[0], x[1], x[2], x[3]));
            g.version += 1;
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
            let db = e.db().borrow();
            let path = db.path_from_ref(&ve.visual_effect_asset);
            let graph = zengine_core::files::read_text_file(db.absolute_path(&path))
                .ok()
                .and_then(|t| serde_json::from_str::<Json>(&t).ok())
                .and_then(|j| zengine_render::vfx::VfxAsset::from_json(&j));
            let exposed = graph.as_ref().and_then(|g| g.properties.iter().find(|p| p.name == v));
            if s == "vfx.has" {
                return r.num(if exposed.is_some() { 1.0 } else { 0.0 });
            }
            let value = ve.overrides().get(v).copied().or(exposed.map(|p| p.value)).unwrap_or([0.0; 4]);
            r.str(&value.map(|f| f.to_string()).join(" "))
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
        "render.setBlock" | "render.getBlock" | "render.keyword" => {
            let mut scene = e.scene().borrow_mut();
            let Some(mr) = scene.get_as_mut::<MeshRenderer>(id_of(k)) else { return 0 };
            match s {
                "render.getBlock" => r.str(&dump(&mr.property_block)),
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
        _ => 0,
    }
}

// ---- navigation --------------------------------------------------------------------------------------------------

fn vec_n(t: &str, out: &mut [f32]) -> bool {
    scan_f32(t, out) == out.len()
}

fn mask_or_all(v: &str) -> i32 {
    if v.is_empty() { -1 } else { atoi(v) }
}

fn path_status(s: NavPathStatus) -> i32 {
    s as i32
}

fn corners_str(status: i32, corners: &[Vec3]) -> String {
    let mut out = status.to_string();
    out.extend(corners.iter().map(|c| format!(";{} {} {}", gf(c.x), gf(c.y), gf(c.z))));
    out
}

pub(super) fn navigation(e: &Engine, s: &str, k: &str, v: &str, r: &Reply) -> i32 {
    let id = id_of(k);
    let is_agent = e.scene().borrow().get_as::<NavMeshAgent>(id).is_some();
    match s {
        "nav.setDestination" => {
            let mut p = [0.0f32; 3];
            if !is_agent || !vec_n(v, &mut p) {
                return r.num(0.0);
            }
            let areas = e.settings().nav_areas.clone();
            let mut scene = e.scene().borrow_mut();
            let ok = e.navigation().borrow_mut().set_destination(&mut scene, id, Vec3::new(p[0], p[1], p[2]), &areas);
            r.num(if ok { 1.0 } else { 0.0 })
        }
        "nav.agent" => {
            if !is_agent {
                return 0;
            }
            let scene = e.scene().borrow();
            let a = scene.get_as::<NavMeshAgent>(id).expect("agent");
            let owner = scene.component_owner(id).unwrap_or(0);
            let corner = a.corner.max(0) as usize;
            let mut remaining = 0.0f32;
            if a.has_destination && (a.corner as i64) < a.corners.len() as i64 && a.corner >= 0 {
                let first = (a.corners[corner] - a.next_position).length();
                remaining = a.corners[corner..].windows(2).fold(first, |r, w| r + (w[1] - w[0]).length());
            } else if !a.has_destination {
                remaining = 1e30;
            }
            let pos = scene.position(owner) - Vec3::new(0.0, a.base_offset, 0.0);
            let on_mesh = e.navigation().borrow().sample_position(pos, a.height * 0.5, -1).is_some();
            let steer = if a.corner >= 0 && corner < a.corners.len() { a.corners[corner] } else { a.next_position };
            let b = |x: bool| x as i32;
            let out = format!(
                "{} {} {} {} {} {} {} {} {} {} {} {} {} {} {} {} {} {}",
                b(a.has_destination && !a.corners.is_empty()),
                gf(remaining),
                b(a.is_stopped),
                path_status(a.path_status),
                gf(a.velocity.x),
                gf(a.velocity.y),
                gf(a.velocity.z),
                b(a.on_link),
                b(on_mesh),
                gf(a.destination.x),
                gf(a.destination.y),
                gf(a.destination.z),
                gf(a.next_position.x),
                gf(a.next_position.y),
                gf(a.next_position.z),
                gf(steer.x),
                gf(steer.y),
                gf(steer.z)
            );
            r.str(&out)
        }
        "nav.agentPath" => {
            let scene = e.scene().borrow();
            let Some(a) = scene.get_as::<NavMeshAgent>(id) else { return 0 };
            r.large(&corners_str(path_status(a.path_status), &a.corners))
        }
        "nav.setStopped" => {
            if let Some(a) = e.scene().borrow_mut().get_as_mut::<NavMeshAgent>(id) {
                a.is_stopped = v == "1";
            }
            r.num(1.0)
        }
        "nav.resetPath" => {
            if let Some(a) = e.scene().borrow_mut().get_as_mut::<NavMeshAgent>(id) {
                a.has_destination = false;
                a.corners.clear();
                a.link_at.clear();
                a.path_status = NavPathStatus::Invalid;
            }
            r.num(1.0)
        }
        "nav.completeLink" => {
            let mut scene = e.scene().borrow_mut();
            let owner = scene.component_owner(id).unwrap_or(0);
            if let Some(a) = scene.get_as_mut::<NavMeshAgent>(id)
                && a.on_link
            {
                a.on_link = false;
                a.corner = (a.corner + 1).min(a.corners.len() as i32 - 1);
                let to = a.link_end + Vec3::new(0.0, a.base_offset, 0.0);
                scene.set_position(owner, to);
            }
            r.num(1.0)
        }
        "nav.warp" => {
            let mut p = [0.0f32; 3];
            if !is_agent || !vec_n(v, &mut p) {
                return r.num(0.0);
            }
            let mut scene = e.scene().borrow_mut();
            e.navigation().borrow_mut().warp(&mut scene, id, Vec3::new(p[0], p[1], p[2]));
            r.num(1.0)
        }
        "nav.move" => {
            let mut p = [0.0f32; 3];
            if !is_agent || !vec_n(v, &mut p) {
                return r.num(0.0);
            }
            let mut scene = e.scene().borrow_mut();
            let owner = scene.component_owner(id).unwrap_or(0);
            let (offset, mask) = {
                let a = scene.get_as::<NavMeshAgent>(id).expect("agent");
                (Vec3::new(0.0, a.base_offset, 0.0), a.area_mask)
            };
            let from = scene.position(owner);
            let mut to = from + Vec3::new(p[0], p[1], p[2]);
            let h = e.navigation().borrow().raycast(from - offset, to - offset, mask);
            if h.hit {
                to = h.position + offset;
            }
            scene.set_position(owner, to);
            r.num(1.0)
        }
        "nav.calculatePath" => {
            let mut p = [0.0f32; 6];
            if !vec_n(k, &mut p) {
                return 0;
            }
            let areas = e.settings().nav_areas.clone();
            let path = e.navigation().borrow().calculate_path(
                Vec3::new(p[0], p[1], p[2]),
                Vec3::new(p[3], p[4], p[5]),
                mask_or_all(v),
                &areas,
            );
            let out = match path {
                Some(path) => corners_str(path_status(path.status), &path.corners),
                None => corners_str(path_status(NavPathStatus::Invalid), &[]),
            };
            r.large(&out)
        }
        "nav.samplePosition" | "nav.raycast" => {
            let nav = e.navigation().borrow();
            let h = if s == "nav.samplePosition" {
                let mut p = [0.0f32; 4];
                if !vec_n(k, &mut p) {
                    return 0;
                }
                nav.sample_position(Vec3::new(p[0], p[1], p[2]), p[3], mask_or_all(v)).unwrap_or_default()
            } else {
                let mut p = [0.0f32; 6];
                if !vec_n(k, &mut p) {
                    return 0;
                }
                nav.raycast(Vec3::new(p[0], p[1], p[2]), Vec3::new(p[3], p[4], p[5]), mask_or_all(v))
            };
            r.str(&nav_hit_str(&h))
        }
        "nav.getAreaCost" => {
            let areas = e.settings().nav_areas.clone();
            r.num(e.navigation().borrow().area_cost(atoi(k), &areas))
        }
        "nav.setAreaCost" => {
            e.navigation().borrow_mut().set_area_cost(atoi(k), atof(v));
            r.num(1.0)
        }
        "nav.areaFromName" => r.num(e.settings().nav_area_from_name(k) as f32),
        "nav.build" | "nav.removeData" => {
            if e.scene().borrow().get_as::<NavMeshSurface>(id).is_none() {
                return r.num(0.0);
            }
            let built = {
                let mut db = e.db().borrow_mut();
                let mut scene = e.scene().borrow_mut();
                if s == "nav.build" {
                    let mut report = String::new();
                    let data = zengine_nav::bake(&mut db, &mut scene, id, Some(&mut report));
                    let name =
                        scene.component_owner(id).and_then(|g| scene.get(g)).map_or(String::new(), |g| g.name.clone());
                    log_info!("NavMeshSurface '{name}': {report}");
                    let surface = scene.get_as_mut::<NavMeshSurface>(id).expect("surface");
                    zengine_nav::set_surface_data(surface, data);
                } else {
                    let surface = scene.get_as_mut::<NavMeshSurface>(id).expect("surface");
                    zengine_nav::set_surface_data(surface, None);
                    surface.nav_mesh_data.clear();
                }
                if e.state() != PlayState::Edit {
                    e.navigation().borrow_mut().attach(&mut db, &mut scene);
                }
                scene.get_as::<NavMeshSurface>(id).is_some_and(|s| s.data.is_some())
            };
            r.num(if built { 1.0 } else { 0.0 })
        }
        _ => 0,
    }
}

fn nav_hit_str(h: &NavHit) -> String {
    format!(
        "{} {} {} {} {} {}",
        h.hit as i32,
        gf(h.position.x),
        gf(h.position.y),
        gf(h.position.z),
        gf(h.distance),
        h.area
    )
}
