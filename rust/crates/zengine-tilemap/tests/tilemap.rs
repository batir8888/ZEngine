//! Tilemaps (port of tests/smoke_tilemap.cpp): grid layouts, editing and fills, rule / animated tiles, assets,
//! serialization and the TilemapCollider2D in the 2D physics world.

use zengine_assets::{AssetDatabase, AssetType};
use zengine_core::files;
use zengine_math::{Color, Vec2, Vec3};
use zengine_physics::Physics2DWorld;
use zengine_scene::components::{
    BoxCollider2D, Grid, TILE_FLIP_X, TILE_ROT_MASK, Tilemap, TilemapCollider2D, register_builtin_components,
};
use zengine_scene::{Scene, SceneSerializer};
use zengine_tilemap::{
    Neighbor, PaletteCell, RuleTransform, TileAsset, TileCollider, TileKind, TilePaletteAsset, TileRule,
    build_polygons, frame_at, library, resolve, shape_key, update_tilemap_colliders,
};

#[test]
fn layouts() {
    for layout in 0..4 {
        let g = Grid {
            cell_layout: layout,
            cell_size: if layout == 2 { Vec3::new(1.0, 0.5, 0.0) } else { Vec3::new(1.0, 1.0, 0.0) },
            ..Default::default()
        };
        for y in -4..=4 {
            for x in -4..=4 {
                let c = g.cell_center_local(x, y);
                // The centre and points part-way towards each corner of the cell shape map back to the cell.
                let corners = g
                    .cell_shape(x, y)
                    .into_iter()
                    .map(|v| Vec3::new(c.x + (v.x - c.x) * 0.8, c.y + (v.y - c.y) * 0.8, 0.0));
                for p in std::iter::once(c).chain(corners) {
                    assert_eq!(g.local_to_cell(p), (x, y), "layout {layout}: {p:?}");
                }
            }
        }
    }
    let rect = Grid::default();
    let c = rect.cell_center_local(2, -1);
    assert!(c.x == 2.5 && c.y == -0.5);
    let iso = Grid { cell_layout: 2, cell_size: Vec3::new(1.0, 0.5, 0.0), ..Default::default() };
    let c = iso.cell_center_local(1, 0);
    assert!(c.x == 0.5 && c.y == 0.5);
}

/// A Grid object with a Tilemap on a child object (or on the grid itself).
fn grid_scene(child: bool) -> (Scene, zengine_core::ObjectId, zengine_core::ObjectId) {
    register_builtin_components();
    let mut s = Scene::new();
    let grid = s.create("Grid", None);
    s.add_component(grid, "Grid");
    let map = if child { s.create("Ground", Some(grid)) } else { grid };
    let tm = s.add_component(map, "Tilemap").unwrap();
    (s, map, tm)
}

#[test]
fn editing() {
    let grass = TileAsset { collider: TileCollider::Grid as i32, ..Default::default() };
    let water = TileAsset { frames: vec![3], collider: TileCollider::None as i32, ..Default::default() };
    let (g, w) = (library::register_transient(&grass), library::register_transient(&water));

    let (mut s, map, tm_id) = grid_scene(true);
    assert!(zengine_scene::components::grid_of(&s, map).is_some());
    let tm = s.get_as_mut::<Tilemap>(tm_id).unwrap();
    tm.box_fill(0, 0, 9, 0, &g, 0);
    assert!(tm.cell_count() == 10 && tm.tile(5, 0) == g && !tm.has_tile(5, 1));
    let rev = tm.revision();
    tm.set_tile(5, 0, &g, 0); // no change
    assert_eq!(tm.revision(), rev);
    tm.set_tile(5, 0, "", 0);
    assert!(!tm.has_tile(5, 0) && tm.revision() != rev);
    // A closed 3x3 room: flood fill the inside only.
    tm.box_fill(20, 0, 24, 4, &w, 0);
    tm.box_fill(21, 1, 23, 3, "", 0);
    assert_eq!(tm.flood_fill(22, 2, &g, 0, 100000), 9);
    assert!(tm.tile(22, 2) == g && tm.tile(20, 0) == w);
    // Flooding the walls replaces the ring of water.
    assert_eq!(tm.flood_fill(20, 0, &g, 0, 100000), 16);
    assert_eq!(tm.bounds(), Some((0, 0, 24, 4)));
    let n = tm.cell_count();
    assert_eq!(tm.swap_tile(&g, &w), n);
    tm.set_flags(0, 0, TILE_FLIP_X | 1);
    tm.set_color(0, 0, Color::rgba(1.0, 0.0, 0.0, 1.0));
    assert!(tm.cell(0, 0).unwrap().flags == TILE_FLIP_X | 1 && tm.cell(0, 0).unwrap().color.g == 0.0);

    // Scene serialization round trip.
    let doc = SceneSerializer::save(&mut s);
    let mut s2 = Scene::new();
    assert!(SceneSerializer::load(&mut s2, &doc));
    let ground = s2.find_by_name("Ground").unwrap();
    let tm2 = s2.get_component::<Tilemap>(ground).unwrap();
    let tm = s.get_as::<Tilemap>(tm_id).unwrap();
    assert_eq!(tm2.cell_count(), tm.cell_count());
    assert!(tm2.tile(23, 4) == w && tm2.cell(0, 0).unwrap().flags == TILE_FLIP_X | 1);
    assert_eq!(tm2.cell(0, 0).unwrap().color.g, 0.0);
    let tm = s.get_as_mut::<Tilemap>(tm_id).unwrap();
    tm.clear_all();
    assert!(tm.cell_count() == 0 && tm.bounds().is_none());
}

#[test]
fn rules_and_animation() {
    let db = AssetDatabase::new();
    let rule = |n: &[(usize, Neighbor)], frames: Vec<i32>| {
        let mut r = TileRule { frames, ..Default::default() };
        for &(i, v) in n {
            r.neighbors[i] = v as i32;
        }
        r
    };
    // Platform rule tile: ends and middle of a horizontal run; a lone tile keeps the default.
    let plat = TileAsset {
        kind: TileKind::Rule as i32,
        frames: vec![0],
        rules: vec![
            rule(&[(3, Neighbor::NotThis), (4, Neighbor::This)], vec![1]),
            rule(&[(3, Neighbor::This), (4, Neighbor::NotThis)], vec![3]),
            rule(&[(3, Neighbor::This), (4, Neighbor::This)], vec![2]),
        ],
        ..Default::default()
    };
    let p = library::register_transient(&plat);
    // Corner rule with rotation: matches "neighbours up and right" in any of the 4 orientations.
    let mut cr =
        rule(&[(1, Neighbor::This), (4, Neighbor::This), (3, Neighbor::NotThis), (6, Neighbor::NotThis)], vec![7]);
    cr.transform = RuleTransform::Rotated as i32;
    let corner = TileAsset { kind: TileKind::Rule as i32, rules: vec![cr], ..Default::default() };
    let c = library::register_transient(&corner);
    let anim = TileAsset { kind: TileKind::Animated as i32, frames: vec![4, 5, 6], speed: 2.0, ..Default::default() };
    let a = library::register_transient(&anim);

    let (mut s, _, tm_id) = grid_scene(false);
    let tm = s.get_as_mut::<Tilemap>(tm_id).unwrap();
    tm.box_fill(0, 0, 3, 0, &p, 0);
    tm.set_tile(10, 0, &p, 0);
    let frame = |tm: &mut Tilemap, x: i32, y: i32, t: f32| {
        resolve(&db, tm, x, y).map_or(-1, |r| frame_at(&r, t, tm.animation_frame_rate))
    };
    assert_eq!([0, 1, 2, 3].map(|x| frame(tm, x, 0, 0.0)), [1, 2, 2, 3]);
    assert_eq!(frame(tm, 10, 0, 0.0), 0);
    // Removing a cell re-evaluates its neighbours.
    tm.set_tile(2, 0, "", 0);
    assert!(frame(tm, 1, 0, 0.0) == 3 && frame(tm, 3, 0, 0.0) == 0);

    // An L of corner tiles: (20,20) has up + right -> rotation 0; (20,22) has down + right -> rotated.
    for i in 0..3 {
        tm.set_tile(20, 20 + i, &c, 0);
        tm.set_tile(20 + i, 20, &c, 0);
    }
    let r0 = resolve(&db, tm, 20, 20).unwrap();
    assert!(r0.frames()[0] == 7 && r0.flags & TILE_ROT_MASK == 0);
    tm.set_tile(21, 22, &c, 0); // (20,22): up empty, right filled, down filled -> matches rotated by 270 degrees
    let r1 = resolve(&db, tm, 20, 22).unwrap();
    assert!(r1.frames()[0] == 7 && r1.flags & TILE_ROT_MASK == 3);

    tm.set_tile(30, 0, &a, 0);
    assert_eq!([0.0, 0.6, 1.2, 1.6].map(|t| frame(tm, 30, 0, t)), [4, 5, 6, 4]);
    tm.animation_frame_rate = 2.0;
    assert_eq!(frame(tm, 30, 0, 0.3), 5);
}

#[test]
fn assets_and_collider() {
    let dir = tempfile::tempdir().unwrap();
    let tiles = dir.path().join("Assets").join("Tiles");
    std::fs::create_dir_all(&tiles).unwrap();
    let solid =
        TileAsset { columns: 4, rows: 2, frames: vec![5], collider: TileCollider::Sprite as i32, ..Default::default() };
    let pretty = |j| serde_json::to_string_pretty(&j).unwrap();
    files::write_text_file(tiles.join("Solid.tile"), &pretty(solid.to_json())).unwrap();
    let pal = TilePaletteAsset {
        cells: vec![PaletteCell { x: 0, y: 0, tile: String::new() }, PaletteCell { x: 1, y: 0, tile: String::new() }],
        ..Default::default()
    };
    files::write_text_file(tiles.join("Main.palette"), &pretty(pal.to_json())).unwrap();
    let mut db = AssetDatabase::new();
    db.set_project_root(dir.path());
    db.refresh();
    let r = db.ref_from_path("Assets/Tiles/Solid.tile");
    assert!(!r.is_empty() && db.find_by_path("Assets/Tiles/Solid.tile").unwrap().asset_type == AssetType::Tile);
    assert_eq!(db.find_by_path("Assets/Tiles/Main.palette").unwrap().asset_type, AssetType::TilePalette);
    let t = library::load(&db, &r).unwrap();
    assert!(t.columns == 4 && t.frames == [5] && t.collider == TileCollider::Sprite as i32);
    // Saving through the library updates every user.
    let edited = TileAsset { collider: TileCollider::None as i32, ..(*t).clone() };
    let generation = library::generation();
    assert!(library::save(&db, &r, &edited));
    assert!(
        library::generation() != generation && library::load(&db, &r).unwrap().collider == TileCollider::None as i32
    );
    assert!(library::save(&db, &r, &solid));
    let p = library::load_palette(&db, &db.ref_from_path("Assets/Tiles/Main.palette")).unwrap();
    assert_eq!(p.cells.len(), 2);

    // A floor of solid tiles with a gap; a ladder of non-colliding tiles.
    let deco = library::register_transient(&TileAsset { collider: TileCollider::None as i32, ..Default::default() });
    let (mut s, level, tm_id) = grid_scene(true);
    s.add_component(level, "TilemapRenderer");
    let col = s.add_component(level, "TilemapCollider2D").unwrap();
    {
        let tm = s.get_as_mut::<Tilemap>(tm_id).unwrap();
        tm.box_fill(-10, -2, 10, -1, &r, 0); // 21 x 2 floor
        tm.box_fill(3, -2, 4, -1, "", 0); // pit
        tm.box_fill(-5, 0, -5, 5, &deco, 0);
    }
    assert_eq!(build_polygons(&db, &mut s, level).len(), 2); // two merged rectangles either side of the pit
    let key = shape_key(&s, level);

    let bx = s.create("Box", None);
    s.transform_mut(bx).local_position = Vec3::new(0.0, 3.0, 0.0);
    s.add_component(bx, "BoxCollider2D");
    s.add_component(bx, "Rigidbody2D");
    let faller = s.create("Faller", None);
    s.transform_mut(faller).local_position = Vec3::new(4.0, 3.0, 0.0);
    let fc = s.add_component(faller, "BoxCollider2D").unwrap();
    s.get_as_mut::<BoxCollider2D>(fc).unwrap().size = Vec2::new(0.8, 0.8);
    s.add_component(faller, "Rigidbody2D");

    let mut w = Physics2DWorld::default();
    update_tilemap_colliders(&db, &mut s);
    w.begin_play(&s, Vec2::new(0.0, -9.81), &[u32::MAX; 32]);
    let run = |w: &mut Physics2DWorld, s: &mut Scene| {
        let mut ev = Vec::new();
        for _ in 0..120 {
            update_tilemap_colliders(&db, s);
            w.step(s, 1.0 / 60.0, &mut ev);
        }
    };
    run(&mut w, &mut s);
    let (by, fy) = (s.position(bx).y, s.position(faller).y);
    assert!((by - 0.5).abs() < 0.05, "box y {by}"); // on the floor (top at y 0)
    assert!(fy < -2.5, "faller y {fy}"); // through the pit
    // Filling the pit at runtime rebuilds the collider.
    s.get_as_mut::<Tilemap>(tm_id).unwrap().box_fill(3, -2, 4, -1, &r, 0);
    assert_ne!(shape_key(&s, level), key);
    s.transform_mut(faller).local_position = Vec3::new(3.5, 3.0, 0.0);
    run(&mut w, &mut s);
    let fy = s.position(faller).y;
    assert!((fy - 0.4).abs() < 0.05, "faller y after filling {fy}");
    assert_eq!(s.get_as::<TilemapCollider2D>(col).unwrap().polygons.len(), 1);
    let h = w.raycast(Vec2::new(-5.0, 10.0), Vec2::new(0.0, -1.0), 50.0, u32::MAX, false);
    assert!(h.hit && h.game_object == level && h.point.y.abs() < 0.01, "{h:?}"); // the ladder does not collide
    w.shutdown();
}

#[test]
fn custom_tile_physics_shapes_and_concave_triangulation() {
    let db = AssetDatabase::new();
    // Thin vertical wall on the left 20% of the tile + concave L-shape tile.
    let thin = library::register_transient(&TileAsset {
        collider: TileCollider::Sprite as i32,
        physics_shapes: vec![vec![Vec2::new(0.0, 0.0), Vec2::new(0.2, 0.0), Vec2::new(0.2, 1.0), Vec2::new(0.0, 1.0)]],
        ..Default::default()
    });
    let l_shape = library::register_transient(&TileAsset {
        collider: TileCollider::Sprite as i32,
        physics_shapes: vec![vec![
            Vec2::new(0.0, 0.0),
            Vec2::new(1.0, 0.0),
            Vec2::new(1.0, 0.3),
            Vec2::new(0.3, 0.3),
            Vec2::new(0.3, 1.0),
            Vec2::new(0.0, 1.0),
        ]],
        ..Default::default()
    });

    let (mut s, level, tm_id) = grid_scene(true);
    let col = s.add_component(level, "TilemapCollider2D").unwrap();
    {
        let tm = s.get_as_mut::<Tilemap>(tm_id).unwrap();
        tm.set_tile(0, 0, &thin, 0);
        // Flip X moves the thin wall from x=[0..0.2] to x=[0.8..1.0] in cell (2, 0).
        tm.set_tile(2, 0, &thin, TILE_FLIP_X);
        tm.set_tile(5, 0, &l_shape, 0);
    }
    update_tilemap_colliders(&db, &mut s);
    let polys = &s.get_as::<TilemapCollider2D>(col).unwrap().polygons;
    assert_eq!(polys.len(), 3, "three custom-shaped tiles emit exact polygons");

    let mut w = Physics2DWorld::default();
    w.begin_play(&s, Vec2::new(0.0, 0.0), &[u32::MAX; 32]);
    // Cell (0,0): thin wall at x=0.1 hits, open right side at x=0.7 misses.
    assert!(w.raycast(Vec2::new(0.1, 2.0), Vec2::new(0.0, -1.0), 5.0, u32::MAX, false).hit);
    assert!(!w.raycast(Vec2::new(0.7, 2.0), Vec2::new(0.0, -1.0), 5.0, u32::MAX, false).hit);
    // Cell (2,0) flipped X: x=2.2 misses, x=2.9 hits.
    assert!(!w.raycast(Vec2::new(2.2, 2.0), Vec2::new(0.0, -1.0), 5.0, u32::MAX, false).hit);
    assert!(w.raycast(Vec2::new(2.9, 2.0), Vec2::new(0.0, -1.0), 5.0, u32::MAX, false).hit);
    // Concave L-shape at cell (5,0): upper-right notch (5.7, 0.7) is empty, bottom arm (5.7, 0.15) is solid!
    assert!(w.overlap_point(Vec2::new(5.7, 0.7), u32::MAX, false).is_empty(), "concave notch must stay open");
    assert!(!w.overlap_point(Vec2::new(5.7, 0.15), u32::MAX, false).is_empty(), "L-shape lower arm must be solid");
    w.shutdown();
}
