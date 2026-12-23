//! Tilemaps drawn in the sprite pass: rectangle chunks (tints, cache invalidation), flips and rotations of a sprite
//! sheet cell, isometric aspect and back-to-front order, and 2D ordering against sprites.

use std::path::Path;

use zengine_assets::AssetDatabase;
use zengine_core::ObjectId;
use zengine_math::{Color, Mat4, Vec3};
use zengine_render::sprites::draw_2d_order;
use zengine_render::{RenderTarget, Renderer, ViewParams};
use zengine_scene::Scene;
use zengine_scene::components::{
    Grid, SpriteRenderer, TILE_FLIP_X, TILE_FLIP_Y, Tilemap, TilemapRenderer, register_builtin_components,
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

/// A Grid object with a Tilemap + TilemapRenderer on a child; returns (grid object, map object, tilemap id).
fn grid_scene(s: &mut Scene, layout: i32, cell: Vec3) -> (ObjectId, ObjectId, ObjectId) {
    let grid = s.create("Grid", None);
    let g = s.add_component(grid, "Grid").unwrap();
    {
        let g = s.get_as_mut::<Grid>(g).unwrap();
        g.cell_layout = layout;
        g.cell_size = cell;
    }
    let map = s.create("Ground", Some(grid));
    let tm = s.add_component(map, "Tilemap").unwrap();
    s.add_component(map, "TilemapRenderer").unwrap();
    (grid, map, tm)
}

/// An orthographic view of `w` x `w` world units centred on (cx, cy), looking down +Z.
fn view(cx: f32, cy: f32, w: f32) -> ViewParams<'static> {
    let eye = Vec3::new(cx, cy, -10.0);
    ViewParams {
        camera_pos: eye,
        view: Mat4::look_at_lh(eye, Vec3::new(cx, cy, 0.0), Vec3::UP),
        proj: Mat4::ortho_lh(w, w, 0.1, 100.0),
        use_skybox: false,
        clear_color: Color::BLACK,
        ..Default::default()
    }
}

struct Shot {
    px: Vec<u8>,
    cx: f32,
    cy: f32,
    w: f32,
}

impl Shot {
    /// The colour at world point (x, y).
    fn at(&self, x: f32, y: f32) -> [u8; 3] {
        let sx = ((x - (self.cx - self.w * 0.5)) / self.w * SIZE as f32) as usize;
        let sy = ((self.cy + self.w * 0.5 - y) / self.w * SIZE as f32) as usize;
        let i = (sy.min(SIZE - 1) * SIZE + sx.min(SIZE - 1)) * 4;
        [self.px[i], self.px[i + 1], self.px[i + 2]]
    }
}

fn shoot(
    r: &mut Renderer,
    db: &mut AssetDatabase,
    s: &mut Scene,
    rt: &mut RenderTarget,
    cx: f32,
    cy: f32,
    w: f32,
) -> Shot {
    r.render_scene(db, s, &view(cx, cy, w), rt);
    Shot { px: r.readback_rgba(rt).unwrap(), cx, cy, w }
}

#[track_caller]
fn near(got: [u8; 3], want: [u8; 3], what: &str) {
    let ok = got.iter().zip(want).all(|(&g, w)| (g as i32 - w as i32).abs() <= 8);
    assert!(ok, "{what}: got {got:?}, want {want:?}");
}

const RED: [u8; 3] = [255, 0, 0];
const GREEN: [u8; 3] = [0, 255, 0];
const BLUE: [u8; 3] = [0, 0, 255];
const WHITE: [u8; 3] = [255, 255, 255];
const BLACK: [u8; 3] = [0, 0, 0];

fn write_png(root: &Path, rel: &str, w: u32, h: u32, pixels: &[[u8; 4]]) {
    let mut img = image::RgbaImage::new(w, h);
    for (i, p) in pixels.iter().enumerate() {
        img.put_pixel(i as u32 % w, i as u32 / w, image::Rgba(*p));
    }
    let path = root.join(rel);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    img.save(path).unwrap();
}

#[test]
fn rectangle_tilemap_tints_and_cache() {
    register_builtin_components();
    let Some(mut r) = renderer() else { return };
    let mut db = AssetDatabase::new();
    let mut s = Scene::new();
    let white = library::register_transient(&TileAsset::default());
    let (_, map, tm) = grid_scene(&mut s, 0, Vec3::new(1.0, 1.0, 0.0));
    {
        let t = s.get_as_mut::<Tilemap>(tm).unwrap();
        t.set_tile(0, 0, &white, 0);
        t.set_tile(1, 0, &white, 0);
        t.set_color(1, 0, Color::rgba(1.0, 0.0, 0.0, 1.0));
        t.set_tile(40, 40, &white, 0); // another chunk, outside the view
    }
    let mut rt = r.create_render_target(SIZE as u32, SIZE as u32);
    let shot = shoot(&mut r, &mut db, &mut s, &mut rt, 1.0, 1.0, 4.0);
    near(shot.at(0.5, 0.5), WHITE, "white cell");
    near(shot.at(1.5, 0.5), RED, "tinted cell");
    near(shot.at(0.5, 1.5), BLACK, "empty cell");
    near(shot.at(-0.5, 0.5), BLACK, "left of the map");
    assert_eq!(r.stats().draw_calls, 1, "one batch for the visible chunk");

    // Edits rebuild the cached chunks.
    s.get_as_mut::<Tilemap>(tm).unwrap().set_color(0, 0, Color::rgba(0.0, 1.0, 0.0, 1.0));
    let shot = shoot(&mut r, &mut db, &mut s, &mut rt, 1.0, 1.0, 4.0);
    near(shot.at(0.5, 0.5), GREEN, "recoloured cell");
    // So does moving the tilemap object, and the map colour.
    s.transform_mut(map).local_position = Vec3::new(1.0, 0.0, 0.0);
    s.get_as_mut::<Tilemap>(tm).unwrap().set_color(0, 0, Color::WHITE);
    let shot = shoot(&mut r, &mut db, &mut s, &mut rt, 1.0, 1.0, 4.0);
    near(shot.at(0.5, 0.5), BLACK, "moved away");
    near(shot.at(1.5, 0.5), WHITE, "moved cell");
    near(shot.at(2.5, 0.5), RED, "moved tinted cell");
    s.get_as_mut::<Tilemap>(tm).unwrap().color = Color::rgba(0.0, 0.0, 1.0, 1.0);
    let shot = shoot(&mut r, &mut db, &mut s, &mut rt, 1.0, 1.0, 4.0);
    near(shot.at(1.5, 0.5), BLUE, "white x blue");
    near(shot.at(2.5, 0.5), BLACK, "red x blue");
    s.get_as_mut::<Tilemap>(tm).unwrap().color = Color::WHITE;
    // An anchor of (0, 0) puts the tile's centre on the cell's corner.
    s.get_as_mut::<Tilemap>(tm).unwrap().tile_anchor = Vec3::ZERO;
    let shot = shoot(&mut r, &mut db, &mut s, &mut rt, 1.0, 1.0, 4.0);
    near(shot.at(0.75, -0.25), WHITE, "anchored cell");
    near(shot.at(1.75, 0.25), RED, "anchored tinted cell");
}

#[test]
fn flips_rotation_isometric_and_order() {
    register_builtin_components();
    let Some(mut r) = renderer() else { return };
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    // 2x2 sheet: red, green / blue, white.
    let (rd, gr, bl, wh) = ([255, 0, 0, 255], [0, 255, 0, 255], [0, 0, 255, 255], [255, 255, 255, 255]);
    write_png(root, "Assets/Quad.png", 2, 2, &[rd, gr, bl, wh]);
    write_png(root, "Assets/Red.png", 2, 2, &[rd; 4]);
    write_png(root, "Assets/Green.png", 2, 2, &[gr; 4]);
    let mut db = AssetDatabase::new();
    db.set_project_root(root);
    db.refresh();
    let tile = |db: &AssetDatabase, path: &str| {
        let sprite = db.ref_from_path(path);
        assert!(!sprite.is_empty(), "{path}");
        library::register_transient(&TileAsset { sprite, ..Default::default() })
    };
    let (quad, red, green) = (tile(&db, "Assets/Quad.png"), tile(&db, "Assets/Red.png"), tile(&db, "Assets/Green.png"));
    let mut rt = r.create_render_target(SIZE as u32, SIZE as u32);

    // Flips and rotation of the cell's image.
    let mut s = Scene::new();
    let (_, _, tm) = grid_scene(&mut s, 0, Vec3::new(1.0, 1.0, 0.0));
    {
        let t = s.get_as_mut::<Tilemap>(tm).unwrap();
        t.set_tile(0, 0, &quad, 0);
        t.set_tile(1, 0, &quad, TILE_FLIP_X);
        t.set_tile(2, 0, &quad, TILE_FLIP_Y);
        t.set_tile(3, 0, &quad, 1); // a quarter turn counter-clockwise
    }
    let shot = shoot(&mut r, &mut db, &mut s, &mut rt, 2.0, 0.5, 4.0);
    // Per cell: top-left, top-right, bottom-left, bottom-right.
    let expect =
        [[RED, GREEN, BLUE, WHITE], [GREEN, RED, WHITE, BLUE], [BLUE, WHITE, RED, GREEN], [GREEN, WHITE, RED, BLUE]];
    for (x, want) in expect.iter().enumerate() {
        let x0 = x as f32;
        near(shot.at(x0 + 0.25, 0.75), want[0], &format!("cell {x} top-left"));
        near(shot.at(x0 + 0.75, 0.75), want[1], &format!("cell {x} top-right"));
        near(shot.at(x0 + 0.25, 0.25), want[2], &format!("cell {x} bottom-left"));
        near(shot.at(x0 + 0.75, 0.25), want[3], &format!("cell {x} bottom-right"));
    }

    // Isometric: square sprites on 1 x 0.5 cells stand on the cell's bottom corner, drawn back (top) to front.
    let mut s = Scene::new();
    let (_, _, tm) = grid_scene(&mut s, 2, Vec3::new(1.0, 0.5, 0.0));
    {
        let t = s.get_as_mut::<Tilemap>(tm).unwrap();
        t.set_tile(0, 0, &green, 0); // quad x -0.5..0.5, y 0..1
        t.set_tile(1, 1, &red, 0); // quad x -0.5..0.5, y 0.5..1.5
    }
    let shot = shoot(&mut r, &mut db, &mut s, &mut rt, 0.0, 0.75, 2.0);
    near(shot.at(0.0, 0.1), GREEN, "front tile");
    near(shot.at(0.0, 0.75), GREEN, "front tile over the back one");
    near(shot.at(0.0, 1.3), RED, "back tile above the front one");
    near(shot.at(0.0, -0.1), BLACK, "below the front tile");

    // Ordering against a sprite by sorting order.
    let mut s = Scene::new();
    let (_, _, tm) = grid_scene(&mut s, 0, Vec3::new(1.0, 1.0, 0.0));
    s.get_as_mut::<Tilemap>(tm).unwrap().set_tile(0, 0, &quad, 0);
    let sprite = s.create("Sprite", None);
    s.transform_mut(sprite).local_position = Vec3::new(0.5, 0.5, 0.0);
    let sp = s.add_component(sprite, "SpriteRenderer").unwrap();
    {
        let sp = s.get_as_mut::<SpriteRenderer>(sp).unwrap();
        sp.color = Color::rgba(1.0, 0.0, 1.0, 1.0);
        sp.sorting_order = 1;
    }
    let shot = shoot(&mut r, &mut db, &mut s, &mut rt, 0.5, 0.5, 2.0);
    near(shot.at(0.25, 0.75), [255, 0, 255], "sprite over the tilemap");
    let tr = s.view::<TilemapRenderer>()[0];
    s.get_as_mut::<TilemapRenderer>(tr).unwrap().sorting_order = 2;
    let shot = shoot(&mut r, &mut db, &mut s, &mut rt, 0.5, 0.5, 2.0);
    near(shot.at(0.25, 0.75), RED, "tilemap over the sprite");
    near(shot.at(0.75, 0.25), WHITE, "tilemap over the sprite");
}

#[test]
fn tilemaps_in_2d_order() {
    register_builtin_components();
    let mut s = Scene::new();
    let vp = ViewParams {
        sorting_layers: std::sync::Arc::from(["Background".into(), "Foreground".into()]),
        ..Default::default()
    };
    let (_, map, _) = grid_scene(&mut s, 0, Vec3::new(1.0, 1.0, 0.0));
    let tr = s.find_component::<TilemapRenderer>(map).unwrap();
    s.get_as_mut::<TilemapRenderer>(tr).unwrap().sorting_layer = "Background".into();
    let sprite = |s: &mut Scene, name: &str, layer: &str, order: i32| {
        let go = s.create(name, None);
        let id = s.add_component(go, "SpriteRenderer").unwrap();
        let sp = s.get_as_mut::<SpriteRenderer>(id).unwrap();
        sp.sorting_layer = layer.into();
        sp.sorting_order = order;
        go
    };
    sprite(&mut s, "fg", "Foreground", 0);
    sprite(&mut s, "default", "Default", 0);
    sprite(&mut s, "bgHigh", "Background", 5);
    // A TilemapRenderer without a Tilemap is not drawn.
    let lone = s.create("lone", None);
    s.add_component(lone, "TilemapRenderer").unwrap();
    let names = |s: &Scene, order: &[ObjectId]| -> Vec<String> {
        order.iter().map(|&c| s.get(s.component_owner(c).unwrap()).unwrap().name.clone()).collect()
    };
    let order = draw_2d_order(&s, Vec3::new(0.0, 0.0, -10.0), Vec3::FORWARD, &vp);
    assert_eq!(names(&s, &order), ["default", "Ground", "bgHigh", "fg"]);
    // A sprite on the tilemap's object wins over the TilemapRenderer.
    let id = s.add_component(map, "SpriteRenderer").unwrap();
    s.get_as_mut::<SpriteRenderer>(id).unwrap().sorting_layer = "Foreground".into();
    let order = draw_2d_order(&s, Vec3::new(0.0, 0.0, -10.0), Vec3::FORWARD, &vp);
    assert_eq!(names(&s, &order), ["default", "bgHigh", "Ground", "fg"]);
    assert!(s.get_as::<SpriteRenderer>(order[2]).is_some());
}
