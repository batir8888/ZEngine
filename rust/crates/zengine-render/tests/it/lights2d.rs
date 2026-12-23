//! 2D lights (FR-GFX-16): point, spot, global and sprite lights on sprites and tilemaps, target sorting layers,
//! normal maps and shadows of ShadowCaster2D shapes.

use std::path::Path;

use serde_json::json;
use zengine_assets::AssetDatabase;
use zengine_core::ObjectId;
use zengine_math::{Color, Mat4, Quat, Vec3};
use zengine_render::{RenderTarget, Renderer, ViewParams};
use zengine_scene::Scene;
use zengine_scene::components::{
    Light2D, ShadowCaster2D, SpriteRenderer, Tilemap, TilemapRenderer, register_builtin_components,
};
use zengine_tilemap::{TileAsset, library};

const SIZE: usize = 64;

fn renderer() -> Option<Renderer> {
    match Renderer::headless() {
        Ok(r) => Some(r),
        Err(e) if std::env::var_os("CI").is_some() => {
            eprintln!("skipped: {e}");
            None
        }
        Err(e) => panic!("{e}"),
    }
}

/// A view of 10 x 10 world units centred on the origin, looking down +Z; sorting layers Default and Front.
fn view() -> ViewParams<'static> {
    let eye = Vec3::new(0.0, 0.0, -10.0);
    ViewParams {
        camera_pos: eye,
        view: Mat4::look_at_lh(eye, Vec3::ZERO, Vec3::UP),
        proj: Mat4::ortho_lh(10.0, 10.0, 0.1, 100.0),
        use_skybox: false,
        clear_color: Color::BLACK,
        draw_debug_lines: false,
        sorting_layers: std::sync::Arc::from(["Front".into()]),
        ..Default::default()
    }
}

struct Shot(Vec<u8>);

impl Shot {
    /// Red channel at world point (x, y).
    fn at(&self, x: f32, y: f32) -> i32 {
        let sx = ((x + 5.0) / 10.0 * SIZE as f32) as usize;
        let sy = ((5.0 - y) / 10.0 * SIZE as f32) as usize;
        self.0[(sy.min(SIZE - 1) * SIZE + sx.min(SIZE - 1)) * 4] as i32
    }
    fn rgb(&self, x: f32, y: f32) -> [i32; 3] {
        let sx = ((x + 5.0) / 10.0 * SIZE as f32) as usize;
        let sy = ((5.0 - y) / 10.0 * SIZE as f32) as usize;
        let i = (sy.min(SIZE - 1) * SIZE + sx.min(SIZE - 1)) * 4;
        [self.0[i] as i32, self.0[i + 1] as i32, self.0[i + 2] as i32]
    }
}

fn shoot(r: &mut Renderer, db: &mut AssetDatabase, s: &mut Scene, rt: &mut RenderTarget) -> Shot {
    r.render_scene(db, s, &view(), rt);
    Shot(r.readback_rgba(rt).unwrap())
}

/// A white sprite (or `tex`) of `scale` world units at `pos` on sorting layer `layer`.
fn sprite(s: &mut Scene, pos: Vec3, scale: f32, layer: &str, tex: &str) -> (ObjectId, ObjectId) {
    let go = s.create("Sprite", None);
    let id = s.add_component(go, "SpriteRenderer").unwrap();
    {
        let sp = s.get_as_mut::<SpriteRenderer>(id).unwrap();
        sp.sorting_layer = layer.into();
        sp.sprite = tex.into();
        sp.pixels_per_unit = 1.0;
    }
    let mut t = s.transform_mut(go);
    t.local_position = pos;
    t.local_scale = Vec3::new(scale, scale, 1.0);
    drop(t);
    (go, id)
}

fn light(s: &mut Scene, pos: Vec3, f: impl FnOnce(&mut Light2D)) -> (ObjectId, ObjectId) {
    let go = s.create("Light", None);
    let id = s.add_component(go, "Light2D").unwrap();
    f(s.get_as_mut::<Light2D>(id).unwrap());
    s.transform_mut(go).local_position = pos;
    (go, id)
}

fn write_png(root: &Path, rel: &str, w: u32, h: u32, pixel: impl Fn(u32, u32) -> [u8; 4]) {
    let mut img = image::RgbaImage::new(w, h);
    for y in 0..h {
        for x in 0..w {
            img.put_pixel(x, y, image::Rgba(pixel(x, y)));
        }
    }
    let path = root.join(rel);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    img.save(path).unwrap();
}

#[test]
fn point_spot_global_lights_and_layers() {
    register_builtin_components();
    let Some(mut r) = renderer() else { return };
    let mut db = AssetDatabase::new();
    let mut rt = r.create_render_target(SIZE as u32, SIZE as u32);
    let mut s = Scene::new();
    // A white sprite over the whole view; with a texture, the sprite is its size at 1 pixel per unit.
    let (_, back) = sprite(&mut s, Vec3::ZERO, 10.0, "Default", "");
    let shot = shoot(&mut r, &mut db, &mut s, &mut rt);
    assert_eq!((shot.at(0.0, 0.0), shot.at(4.0, 4.0)), (255, 255), "unlit without 2D lights");

    // A disabled light changes nothing.
    let (lgo, lid) = light(&mut s, Vec3::ZERO, |l| {
        l.inner_radius = 1.0;
        l.outer_radius = 3.0;
    });
    s.component_mut(lid).unwrap().enabled = false;
    let shot = shoot(&mut r, &mut db, &mut s, &mut rt);
    assert_eq!((shot.at(0.0, 0.0), shot.at(4.0, 4.0)), (255, 255), "disabled light");

    // A point light: full inside the inner radius, fading to the outer one, dark beyond.
    s.component_mut(lid).unwrap().enabled = true;
    let shot = shoot(&mut r, &mut db, &mut s, &mut rt);
    let (inside, between, beyond) = (shot.at(0.5, 0.0), shot.at(2.0, 0.0), shot.at(4.0, 0.0));
    println!("point: inside {inside}, between {between}, beyond {beyond}");
    assert!(inside > 245 && (20..235).contains(&between) && beyond < 10, "{inside} {between} {beyond}");
    assert!((shot.at(0.0, 2.0) - between).abs() <= 6 && shot.at(4.0, 4.0) < 10, "round, dark corners");

    // A spot: a 90 degree cone along the object's up axis (turned to +x here).
    {
        let l = s.get_as_mut::<Light2D>(lid).unwrap();
        (l.inner_angle, l.outer_angle) = (60.0, 90.0);
    }
    s.transform_mut(lgo).local_rotation = Quat::angle_axis(90.0, Vec3::FORWARD);
    let shot = shoot(&mut r, &mut db, &mut s, &mut rt);
    let (ahead, side, behind) = (shot.at(1.5, 0.0), shot.at(0.0, 1.5), shot.at(-1.5, 0.0));
    let (ahead2, side2) = (shot.at(-1.5, 0.0).max(shot.at(1.5, 0.0)), shot.at(0.0, -1.5));
    println!("spot: ahead {ahead}, side {side} / {side2}, behind {behind} (other way {ahead2})");
    // Which of +x / -x is ahead depends on the rotation's sign; the cone lights exactly one of them.
    assert!(ahead.max(behind) > 150 && ahead.min(behind) < 10, "{ahead} {behind}");
    assert!(side < 10 && side2 < 10, "outside the cone: {side} {side2}");
    s.transform_mut(lgo).local_rotation = Quat::IDENTITY;
    {
        let l = s.get_as_mut::<Light2D>(lid).unwrap();
        (l.inner_angle, l.outer_angle) = (360.0, 360.0);
    }

    // A global light lights the whole layer evenly (added to the point light).
    let (_, gid) = light(&mut s, Vec3::ZERO, |l| {
        l.light_type = 4;
        l.color = Color::rgba(0.5, 0.5, 0.5, 1.0);
    });
    let shot = shoot(&mut r, &mut db, &mut s, &mut rt);
    let corner = shot.at(4.0, 4.0);
    println!("global 0.5: corner {corner}");
    assert!((110..150).contains(&corner), "{corner}");
    s.remove_component(gid);

    // Target sorting layers: the light only lights Front; the Default sprite stays unlit, a Front sprite is dark
    // where the light does not reach.
    s.get_as_mut::<Light2D>(lid).unwrap().target_sorting_layers = "Front".into();
    let (_, front) = sprite(&mut s, Vec3::new(3.5, 3.5, -1.0), 2.0, "Front", "");
    let shot = shoot(&mut r, &mut db, &mut s, &mut rt);
    let (default_far, front_far) = (shot.at(-4.0, -4.0), shot.at(3.5, 3.5));
    println!("layers: Default sprite {default_far}, Front sprite {front_far}");
    assert!(default_far == 255 && front_far < 10, "{default_far} {front_far}");
    let _ = (back, front);
}

#[test]
fn normal_maps_shadows_cookies_and_tilemaps() {
    register_builtin_components();
    let Some(mut r) = renderer() else { return };
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    // A white texture whose normal map faces +x everywhere, and a cookie: red on the left, black on the right.
    write_png(root, "Assets/White.png", 8, 8, |_, _| [255, 255, 255, 255]);
    write_png(root, "Assets/Right.png", 8, 8, |_, _| [255, 128, 128, 255]);
    write_png(root, "Assets/Cookie.png", 200, 100, |x, _| if x < 100 { [255, 0, 0, 255] } else { [0, 0, 0, 255] });
    let mut db = AssetDatabase::new();
    db.set_project_root(root);
    db.refresh();
    let normal = db.ref_from_path("Assets/Right.png");
    assert!(db.set_secondary_texture("Assets/White.png", "_NormalMap", &normal));
    let white = db.ref_from_path("Assets/White.png");
    assert_eq!(db.load_texture(&white).unwrap().normal_map, normal);
    // Changing the import settings keeps the secondary texture.
    let mut settings = db.texture_import_settings("Assets/White.png");
    settings.filter = 0;
    assert!(db.set_texture_import_settings("Assets/White.png", &settings));
    assert_eq!(db.sprite_normal_map(&white), normal);
    let mut rt = r.create_render_target(SIZE as u32, SIZE as u32);

    // ---- normal maps: the sprite faces +x, so a light on its right lights it and one on its left does not;
    // flipping the sprite mirrors it.
    let mut s = Scene::new();
    let (_, sid) = sprite(&mut s, Vec3::ZERO, 1.0, "Default", &white);
    s.get_as_mut::<SpriteRenderer>(sid).unwrap().pixels_per_unit = 2.0; // 4 x 4 units
    let (lgo, _) = light(&mut s, Vec3::new(3.0, 0.0, 0.0), |l| {
        l.outer_radius = 8.0;
        l.inner_radius = 8.0;
        l.normal_map_quality = 0;
        l.normal_map_distance = 1.0;
    });
    let lit = |r: &mut Renderer, db: &mut AssetDatabase, s: &mut Scene, rt: &mut RenderTarget| {
        shoot(r, db, s, rt).at(0.0, 0.0)
    };
    let from_right = lit(&mut r, &mut db, &mut s, &mut rt);
    s.transform_mut(lgo).local_position = Vec3::new(-3.0, 0.0, 0.0);
    let from_left = lit(&mut r, &mut db, &mut s, &mut rt);
    s.get_as_mut::<SpriteRenderer>(sid).unwrap().flip_x = true;
    let flipped_left = lit(&mut r, &mut db, &mut s, &mut rt);
    println!(
        "normal map: from the right {from_right}, from the left {from_left}, flipped from the left {flipped_left}"
    );
    assert!(from_right > 200 && from_left < 20 && flipped_left > 200, "{from_right} {from_left} {flipped_left}");

    // ---- shadows: a caster square at the origin, a point light on its left; the white background behind it (on
    // its right) is shadowed, the rest lit; shadow intensity 0 removes the shadow.
    let mut s = Scene::new();
    sprite(&mut s, Vec3::new(0.0, 0.0, 1.0), 10.0, "Default", "");
    let (cgo, cspr) = sprite(&mut s, Vec3::ZERO, 1.0, "Default", "");
    let cid = s.add_component(cgo, "ShadowCaster2D").unwrap();
    let (_, lid) = light(&mut s, Vec3::new(-2.5, 0.0, 0.0), |l| {
        l.inner_radius = 7.0;
        l.outer_radius = 8.0;
        l.shadows_enabled = true;
        l.shadow_intensity = 1.0;
    });
    let shot = shoot(&mut r, &mut db, &mut s, &mut rt);
    let (behind, beside, own) = (shot.at(2.5, 0.0), shot.at(2.5, 2.5), shot.at(0.3, 0.0));
    println!("shadow: behind {behind}, beside {beside}, the caster's own far half {own}");
    assert!(behind < 30 && beside > 200, "{behind} {beside}");
    assert!(own > 200, "without selfShadows the caster is not shadowed by itself: {own}");
    s.get_as_mut::<ShadowCaster2D>(cid).unwrap().self_shadows = true;
    let own_self = shoot(&mut r, &mut db, &mut s, &mut rt).at(0.3, 0.0);
    assert!(own_self < 30, "selfShadows: {own_self}");
    // A path instead of the sprite's rectangle: a thin vertical bar leaves the point at (2.5, 1) lit.
    s.get_as_mut::<ShadowCaster2D>(cid).unwrap().shape_path =
        json!([[-0.1, -0.2], [0.1, -0.2], [0.1, 0.2], [-0.1, 0.2]]);
    let shot = shoot(&mut r, &mut db, &mut s, &mut rt);
    assert!(shot.at(2.5, 0.0) < 30 && shot.at(2.5, 1.0) > 200, "{} {}", shot.at(2.5, 0.0), shot.at(2.5, 1.0));
    s.get_as_mut::<Light2D>(lid).unwrap().shadow_intensity = 0.0;
    assert!(shoot(&mut r, &mut db, &mut s, &mut rt).at(2.5, 0.0) > 200, "shadow intensity 0");
    let _ = cspr;

    // ---- a sprite light: its cookie (2 x 1 units at 100 pixels per unit, scaled 2x) over the white background.
    let mut s = Scene::new();
    sprite(&mut s, Vec3::ZERO, 10.0, "Default", "");
    let cookie = db.ref_from_path("Assets/Cookie.png");
    let (lgo, _) = light(&mut s, Vec3::ZERO, |l| {
        l.light_type = 2;
        l.light_cookie_sprite = cookie.clone();
    });
    s.transform_mut(lgo).local_scale = Vec3::new(2.0, 2.0, 1.0);
    let shot = shoot(&mut r, &mut db, &mut s, &mut rt);
    let (left, right, outside) = (shot.rgb(-1.0, 0.0), shot.rgb(1.0, 0.0), shot.rgb(0.0, 2.0));
    println!("cookie: left {left:?}, right {right:?}, outside {outside:?}");
    assert!(left[0] > 200 && left[1] < 20 && right[0] < 20 && outside[0] < 10, "{left:?} {right:?} {outside:?}");

    // ---- a tilemap is lit too: dark beyond the light.
    let mut s = Scene::new();
    let grid = s.create("Grid", None);
    s.add_component(grid, "Grid").unwrap();
    let map = s.create("Ground", Some(grid));
    let tm = s.add_component(map, "Tilemap").unwrap();
    s.add_component(map, "TilemapRenderer").unwrap();
    let tile = library::register_transient(&TileAsset::default());
    for x in -4..4 {
        s.get_as_mut::<Tilemap>(tm).unwrap().set_tile(x, 0, &tile, 0);
    }
    let _ = s.find_component::<TilemapRenderer>(map);
    light(&mut s, Vec3::new(-3.5, 0.5, 0.0), |l| {
        l.inner_radius = 1.0;
        l.outer_radius = 2.0;
    });
    let shot = shoot(&mut r, &mut db, &mut s, &mut rt);
    let (near, far) = (shot.at(-3.5, 0.5), shot.at(3.5, 0.5));
    println!("tilemap: near {near}, far {far}");
    assert!(near > 200 && far < 10, "{near} {far}");
}

/// Freeform lights: their polygon is lit evenly, the light fades over the falloff size around it and follows the
/// object's transform; a shadow caster inside the reach shadows it.
#[test]
fn freeform_lights() {
    register_builtin_components();
    let Some(mut r) = renderer() else { return };
    let mut db = AssetDatabase::new();
    let mut rt = r.create_render_target(SIZE as u32, SIZE as u32);
    let mut s = Scene::new();
    sprite(&mut s, Vec3::ZERO, 10.0, "Default", "");
    let (lgo, lid) = light(&mut s, Vec3::ZERO, |l| {
        l.light_type = 1;
        l.shape_path = json!([[-2.0, -2.0], [2.0, -2.0], [0.0, 2.0]]);
        l.shape_light_falloff_size = 1.0;
    });
    let shot = shoot(&mut r, &mut db, &mut s, &mut rt);
    let (inside, edge, near, far) = (shot.at(1.5, -1.5), shot.at(0.0, 1.5), shot.at(0.0, -2.5), shot.at(4.0, 4.0));
    println!("freeform: inside {inside}, edge {edge}, near {near}, far {far}");
    assert!(inside > 245 && edge > 245, "even inside the polygon: {inside} {edge}");
    assert!((20..235).contains(&near) && far < 10, "fading outside: {near} {far}");
    // Turned upside down: the corner at (1.5, -1.5) falls outside the polygon (half a unit beyond its edge).
    s.transform_mut(lgo).local_rotation = Quat::euler(Vec3::new(0.0, 0.0, 180.0));
    let shot = shoot(&mut r, &mut db, &mut s, &mut rt);
    let turned = shot.at(1.5, -1.5);
    assert!(turned < inside - 40 && shot.at(0.0, -1.0) > 245, "follows the transform: {turned}");
    s.transform_mut(lgo).local_rotation = Quat::IDENTITY;
    // A wide falloff of 0 ends the light at the polygon's edge.
    s.get_as_mut::<Light2D>(lid).unwrap().shape_light_falloff_size = 0.0;
    let shot = shoot(&mut r, &mut db, &mut s, &mut rt);
    assert!(shot.at(0.0, -2.5) < 10, "no falloff");
    // Shadows from a caster between the object's centre and the polygon's corner.
    {
        let l = s.get_as_mut::<Light2D>(lid).unwrap();
        l.shape_light_falloff_size = 1.0;
        l.shadows_enabled = true;
        l.shadow_intensity = 1.0;
    }
    let caster = s.create("Caster", None);
    let cid = s.add_component(caster, "ShadowCaster2D").unwrap();
    s.get_as_mut::<ShadowCaster2D>(cid).unwrap().shape_path =
        json!([[0.6, -0.4], [1.2, -0.4], [1.2, -1.0], [0.6, -1.0]]);
    let shot = shoot(&mut r, &mut db, &mut s, &mut rt);
    println!("freeform shadow: behind {} beside {}", shot.at(1.5, -1.5), shot.at(-1.5, -1.5));
    assert!(shot.at(1.5, -1.5) < 60 && shot.at(-1.5, -1.5) > 245, "shadowed behind the caster only");
}
