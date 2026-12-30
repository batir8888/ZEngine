//! Port of tests/smoke_navigation.cpp (FR-WLD-04): baking, paths around walls, raycasts, sampling, multi-level
//! floors, area costs, off-mesh links, carving obstacles, agents and save/load.

use zengine_assets::AssetDatabase;
use zengine_core::ObjectId;
use zengine_math::Vec3;
use zengine_nav::{
    NavArea, NavMeshAgent, NavMeshModifierVolume, NavMeshObstacle, NavMeshSurface, NavPath, NavPathStatus,
    NavigationSystem, OffMeshLink, bake, default_nav_areas, load, nav_area_from_name, save, set_surface_data,
    surface_data,
};
use zengine_scene::Scene;
use zengine_scene::components::{BoxCollider, MeshRenderer, register_builtin_components};

fn setup() -> (Scene, AssetDatabase) {
    register_builtin_components();
    (Scene::new(), AssetDatabase::new())
}

fn add_box(s: &mut Scene, name: &str, pos: Vec3, size: Vec3) -> ObjectId {
    let go = s.create(name, None);
    s.transform_mut(go).local_position = pos;
    let b = s.add_component(go, "BoxCollider").unwrap();
    s.get_as_mut::<BoxCollider>(b).unwrap().size = size;
    go
}

fn path_length(p: &NavPath) -> f32 {
    p.corners.array_windows().map(|&[a, b]| (b - a).length()).sum()
}

/// Adds a NavMeshSurface baking physics colliders (or render meshes), bakes it and stores the data on it.
fn bake_surface(db: &mut AssetDatabase, s: &mut Scene, colliders: bool, report: Option<&mut String>) -> ObjectId {
    let go = s.create("Surface", None);
    let id = s.add_component(go, "NavMeshSurface").unwrap();
    s.get_as_mut::<NavMeshSurface>(id).unwrap().use_geometry = if colliders { 1 } else { 0 };
    let data = bake(db, s, id, report);
    set_surface_data(s.get_as_mut::<NavMeshSurface>(id).unwrap(), data);
    id
}

fn data_of(s: &Scene, surface: ObjectId) -> Option<std::sync::Arc<zengine_nav::NavMeshData>> {
    surface_data(s.get_as::<NavMeshSurface>(surface).unwrap())
}

#[test]
fn floor_with_wall_paths_agents_and_carving() {
    let (mut scene, mut db) = setup();
    let settings = default_nav_areas();
    // ---- a floor with a wall in the middle ---------------------------------------------------------------
    add_box(&mut scene, "Ground", Vec3::new(0.0, -0.5, 0.0), Vec3::new(20.0, 1.0, 20.0));
    add_box(&mut scene, "Wall", Vec3::new(0.0, 1.0, 0.0), Vec3::new(0.5, 2.0, 12.0));
    let mut report = String::new();
    let surface = bake_surface(&mut db, &mut scene, true, Some(&mut report));
    println!("bake: {report}");
    let d = data_of(&scene, surface).expect("baked");
    assert!(d.span_at(Vec3::new(-5.0, 0.0, 0.0), 0.5) >= 0);
    assert!(d.span_at(Vec3::new(0.0, 0.0, 0.0), 0.5) < 0); // inside the wall
    assert!(d.span_at(Vec3::new(0.55, 0.0, 0.0), 0.5) < 0); // eroded by the agent radius next to the wall
    assert!(d.span_at(Vec3::new(1.2, 0.0, 0.0), 0.5) >= 0);
    assert!(d.span_at(Vec3::new(9.8, 0.0, 0.0), 0.5) < 0); // eroded at the floor's edge
    assert!(d.spans[d.span_at(Vec3::new(-5.0, 0.0, 0.0), 0.5) as usize].y.abs() < 0.06);

    let mut nav = NavigationSystem::new();
    nav.attach(&mut db, &mut scene);
    assert_eq!(nav.meshes().len(), 1);
    let path = nav.calculate_path(Vec3::new(-5.0, 0.0, 0.0), Vec3::new(5.0, 0.0, 0.0), -1, &settings).expect("path");
    assert_eq!(path.status, NavPathStatus::Complete);
    let around = path.corners.iter().any(|c| c.z.abs() >= 6.0);
    assert!(around && path.corners.len() >= 3 && path.corners.len() <= 8, "{:?}", path.corners);
    assert!(path_length(&path) > 12.0 && path_length(&path) < 20.0, "{}", path_length(&path));
    assert!((*path.corners.last().unwrap() - Vec3::new(5.0, 0.0, 0.0)).length() < 0.1);
    // A straight path needs only start and end.
    let straight = nav.calculate_path(Vec3::new(-5.0, 0.0, 8.0), Vec3::new(5.0, 0.0, 8.0), -1, &settings);
    assert!(straight.is_some_and(|p| p.corners.len() == 2));

    let hit = nav.raycast(Vec3::new(-5.0, 0.0, 0.0), Vec3::new(5.0, 0.0, 0.0), -1);
    assert!(hit.hit && hit.position.x > -1.5 && hit.position.x < -0.4, "{hit:?}");
    assert!(!nav.raycast(Vec3::new(-5.0, 0.0, 8.0), Vec3::new(5.0, 0.0, 8.0), -1).hit);
    let sample = nav.sample_position(Vec3::ZERO, 2.0, -1);
    assert!(sample.is_some_and(|h| h.distance > 0.5 && h.distance < 1.2), "{sample:?}");
    assert!(nav.sample_position(Vec3::ZERO, 0.3, -1).is_none());

    // Save / load.
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("nav_smoke.navmesh");
    assert!(save(&d, &file));
    let loaded = load(&file).expect("loaded");
    assert!(loaded.spans.len() == d.spans.len() && loaded.links == d.links);

    // ---- agents: walk around the wall; a carving obstacle forces a detour ------------------------------------
    let agent_go = scene.create("Agent", None);
    scene.transform_mut(agent_go).local_position = Vec3::new(-5.0, 0.0, 0.0);
    let agent = scene.add_component(agent_go, "NavMeshAgent").unwrap();
    {
        let a = scene.get_as_mut::<NavMeshAgent>(agent).unwrap();
        a.speed = 5.0;
        a.acceleration = 20.0;
    }
    assert!(nav.set_destination(&mut scene, agent, Vec3::new(5.0, 0.0, 0.0), &settings));
    for _ in 0..400 {
        nav.update(&mut scene, 0.05, &settings);
    }
    let p = scene.position(agent_go);
    assert!(Vec3::new(p.x - 5.0, 0.0, p.z).length() < 0.3, "{p:?}");
    assert!(p.y.abs() < 0.06);
    assert!(scene.get_as::<NavMeshAgent>(agent).unwrap().velocity.length() < 0.5);

    // Block the gap at z > 6 with a carving obstacle: the path now goes around the other end.
    let obs = add_box(&mut scene, "Gate", Vec3::new(0.0, 1.0, 8.0), Vec3::new(0.1, 1.0, 0.1));
    let bc = scene.find_component::<BoxCollider>(obs).unwrap();
    scene.remove_component(bc);
    let o = scene.add_component(obs, "NavMeshObstacle").unwrap();
    {
        let o = scene.get_as_mut::<NavMeshObstacle>(o).unwrap();
        o.carve = true;
        o.size = Vec3::new(1.0, 2.0, 5.0);
    }
    nav.update(&mut scene, 0.0, &settings);
    let p2 = nav.calculate_path(Vec3::new(5.0, 0.0, 3.0), Vec3::new(-5.0, 0.0, 3.0), -1, &settings).expect("path");
    assert!(p2.corners.iter().any(|c| c.z < -5.5), "{:?}", p2.corners);
    scene.destroy_immediate(obs);
    nav.update(&mut scene, 0.0, &settings);
    scene.destroy_immediate(agent_go);
}

#[test]
fn area_costs_and_masks() {
    // ---- area costs: an expensive strip is avoided when there is a cheaper way ---------------------------
    let (mut s, mut db) = setup();
    let settings = default_nav_areas();
    add_box(&mut s, "Ground", Vec3::new(0.0, -0.5, 0.0), Vec3::new(20.0, 1.0, 10.0));
    let mud = s.create("Mud", None);
    let vol = s.add_component(mud, "NavMeshModifierVolume").unwrap();
    {
        let v = s.get_as_mut::<NavMeshModifierVolume>(vol).unwrap();
        v.size = Vec3::new(4.0, 2.0, 8.0); // covers z -4..4, leaves a cheap lane near z = 4.5
        v.area = 3;
    }
    let sf = bake_surface(&mut db, &mut s, true, None);
    let d = data_of(&s, sf).expect("baked");
    assert_eq!(d.spans[d.span_at(Vec3::ZERO, 0.5) as usize].area, 3);
    let mut ps = default_nav_areas();
    ps.push(NavArea::new("Mud", 1.0));
    let mut n2 = NavigationSystem::new();
    n2.attach(&mut db, &mut s);
    let (from, to) = (Vec3::new(-6.0, 0.0, 0.0), Vec3::new(6.0, 0.0, 0.0));
    let cheap = n2.calculate_path(from, to, -1, &ps).expect("path");
    assert!(path_length(&cheap) < 12.5); // mud costs the same as walking: straight through
    ps[3].cost = 20.0;
    let costly = n2.calculate_path(from, to, -1, &ps).expect("path");
    assert!(path_length(&costly) > 13.0); // detour around the mud
    // Excluding the area with the mask also works.
    let masked = n2.calculate_path(from, to, !(1 << 3), &settings).expect("path");
    assert_eq!(masked.status, NavPathStatus::Complete);
    assert!(path_length(&masked) > 13.0);
    assert_eq!(nav_area_from_name(&ps, "Mud"), 3);
}

#[test]
fn multi_level_and_off_mesh_links() {
    // ---- multi-level: a bridge above the floor; off-mesh links join separate islands -------------------
    let (mut s, mut db) = setup();
    let settings = default_nav_areas();
    add_box(&mut s, "Ground", Vec3::new(0.0, -0.5, 0.0), Vec3::new(10.0, 1.0, 10.0));
    add_box(&mut s, "Bridge", Vec3::new(0.0, 3.0, 0.0), Vec3::new(10.0, 0.5, 3.0));
    add_box(&mut s, "IslandA", Vec3::new(20.0, -0.5, 0.0), Vec3::new(6.0, 1.0, 6.0));
    add_box(&mut s, "IslandB", Vec3::new(30.0, -0.5, 0.0), Vec3::new(6.0, 1.0, 6.0));
    let la = s.create("LinkStart", None);
    s.transform_mut(la).local_position = Vec3::new(22.0, 0.0, 0.0);
    let lb = s.create("LinkEnd", None);
    s.transform_mut(lb).local_position = Vec3::new(28.0, 0.0, 0.0);
    let sf = bake_surface(&mut db, &mut s, true, None);
    let md = data_of(&s, sf).expect("baked");
    assert!(md.span_at(Vec3::ZERO, 0.5) >= 0); // under the bridge
    assert!(md.span_at(Vec3::new(0.0, 3.25, 0.0), 0.5) >= 0); // on the bridge
    let mut n3 = NavigationSystem::new();
    n3.attach(&mut db, &mut s);
    let none = n3.calculate_path(Vec3::new(20.0, 0.0, 0.0), Vec3::new(30.0, 0.0, 0.0), -1, &settings);
    assert!(none.is_none_or(|p| p.status != NavPathStatus::Complete));
    let link = s.add_component(la, "OffMeshLink").unwrap();
    s.get_as_mut::<OffMeshLink>(link).unwrap().end_transform = lb;
    n3.update(&mut s, 0.0, &settings);
    let jump = n3.calculate_path(Vec3::new(19.0, 0.0, 0.0), Vec3::new(31.0, 0.0, 0.0), -1, &settings).expect("path");
    assert_eq!(jump.status, NavPathStatus::Complete);
    assert!(jump.link_at.iter().any(|&l| l >= 0));
    // An agent crosses the link.
    let ag = s.create("Jumper", None);
    s.transform_mut(ag).local_position = Vec3::new(19.0, 0.0, 0.0);
    let agent = s.add_component(ag, "NavMeshAgent").unwrap();
    s.get_as_mut::<NavMeshAgent>(agent).unwrap().speed = 6.0;
    assert!(n3.set_destination(&mut s, agent, Vec3::new(31.0, 0.0, 0.0), &settings));
    let mut saw_link = false;
    for _ in 0..400 {
        n3.update(&mut s, 0.05, &settings);
        saw_link |= s.get_as::<NavMeshAgent>(agent).unwrap().on_link;
    }
    assert!(saw_link);
    let p = s.position(ag);
    assert!((p - Vec3::new(31.0, 0.0, 0.0)).length() < 0.4, "{p:?}");
}

#[test]
fn render_meshes_as_geometry() {
    let (mut s, mut db) = setup();
    let g = s.create("Floor", None);
    s.transform_mut(g).local_scale = Vec3::new(10.0, 1.0, 10.0);
    let mr = s.add_component(g, "MeshRenderer").unwrap();
    s.get_as_mut::<MeshRenderer>(mr).unwrap().mesh = "builtin:Plane".into();
    let sf = bake_surface(&mut db, &mut s, false, None);
    let d = data_of(&s, sf).expect("baked");
    assert!(d.span_at(Vec3::ZERO, 0.5) >= 0);
}

#[test]
fn navmesh_json_layout() {
    // The .navmesh document keeps the C++ key order and packing.
    let mut d = zengine_nav::NavMeshData::new();
    d.width = 1;
    d.depth = 1;
    d.columns = vec![0, 1];
    d.spans = vec![zengine_nav::NavSpan { y: 1.0, top: 1e9, area: 2 }];
    d.build_links();
    let j = d.to_json();
    let keys: Vec<&str> = j.as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(keys, ["format", "version", "settings", "origin", "width", "depth", "cell", "columns", "spans"]);
    assert_eq!(j["columns"], "AAAAAAEAAAA=");
    let back = zengine_nav::NavMeshData::from_json(&j).expect("parsed");
    assert_eq!(back.spans, d.spans);
    assert_eq!(back.links, vec![-1; 8]);
}

#[test]
fn many_agents_navigate_in_parallel() {
    let (mut scene, mut db) = setup();
    let settings = default_nav_areas();
    add_box(&mut scene, "Ground", Vec3::new(0.0, -0.5, 0.0), Vec3::new(24.0, 1.0, 24.0));
    bake_surface(&mut db, &mut scene, true, None);
    let mut nav = NavigationSystem::new();
    nav.attach(&mut db, &mut scene);

    let count = 16;
    let mut agents = Vec::with_capacity(count);
    let mut goals = Vec::with_capacity(count);
    for i in 0..count {
        let angle = (i as f32 / count as f32) * std::f32::consts::TAU;
        let start = Vec3::new(angle.cos() * 7.0, 0.0, angle.sin() * 7.0);
        let goal = Vec3::new(-start.x, 0.0, -start.z);
        let go = scene.create(&format!("Agent{i}"), None);
        scene.transform_mut(go).local_position = start;
        let aid = scene.add_component(go, "NavMeshAgent").unwrap();
        {
            let a = scene.get_as_mut::<NavMeshAgent>(aid).unwrap();
            a.speed = 5.0;
            a.acceleration = 20.0;
            a.radius = 0.35;
        }
        assert!(nav.set_destination(&mut scene, aid, goal, &settings));
        agents.push(go);
        goals.push(goal);
    }

    for _ in 0..240 {
        nav.update(&mut scene, 0.05, &settings);
    }
    for (&go, &goal) in agents.iter().zip(&goals) {
        let p = scene.position(go);
        let dist = Vec3::new(p.x - goal.x, 0.0, p.z - goal.z).length();
        assert!(dist < 1.0, "agent at {p:?} did not reach {goal:?} (dist={dist})");
    }
    for i in 0..count {
        for j in (i + 1)..count {
            let d = (scene.position(agents[i]) - scene.position(agents[j])).length();
            assert!(d > 0.2, "agents {i} and {j} overlapped (d={d})");
        }
    }
}

#[test]
fn navmesh_2d_xy_baking_and_agent_without_tilt() {
    let (mut scene, mut db) = setup();
    let settings = default_nav_areas();

    // Central wall obstacle in XY plane from y=-2..2, x=-0.5..0.5.
    let wall = scene.create("Wall2D", None);
    scene.transform_mut(wall).local_position = Vec3::new(0.0, 0.0, 0.0);
    let bc = scene.add_component(wall, "BoxCollider2D").unwrap();
    scene.get_as_mut::<zengine_scene::components::BoxCollider2D>(bc).unwrap().size = zengine_math::Vec2::new(1.0, 4.0);

    // 2D NavMeshSurface covering XY [-6..6, -6..6].
    let surf_go = scene.create("Surface2D", None);
    let surf = scene.add_component(surf_go, "NavMeshSurface").unwrap();
    {
        let sf = scene.get_as_mut::<NavMeshSurface>(surf).unwrap();
        sf.build.is_2d = true;
        sf.build.cell_size = 0.25;
        sf.build.agent_radius = 0.3;
        sf.collect_objects = 1; // Volume
        sf.center = Vec3::new(0.0, 0.0, 0.0);
        sf.size = Vec3::new(12.0, 12.0, 2.0);
    }
    let data = zengine_nav::bake(&mut db, &mut scene, surf, None).expect("2D bake succeeded");
    set_surface_data(scene.get_as_mut::<NavMeshSurface>(surf).unwrap(), Some(data.clone()));
    assert!(!data.spans.is_empty());
    assert!(data.is_2d());
    assert!(data.span_at(Vec3::new(-3.0, 0.0, 0.0), 1.0) >= 0, "left side walkable");
    assert!(data.span_at(Vec3::new(0.0, 0.0, 0.0), 1.0) < 0, "wall blocked");

    let mut nav = NavigationSystem::new();
    nav.attach(&mut db, &mut scene);
    let path = nav
        .calculate_path(Vec3::new(-3.0, 0.0, 0.0), Vec3::new(3.0, 0.0, 0.0), -1, &settings)
        .expect("2D path around wall");
    assert_eq!(path.status, NavPathStatus::Complete);
    assert!(path.corners.len() >= 3, "path detours around wall: {:?}", path.corners);

    // 2D agent moves in XY and never tilts around X or Y.
    let ag = scene.create("Enemy2D", None);
    scene.transform_mut(ag).local_position = Vec3::new(-3.0, 0.0, 0.0);
    let aid = scene.add_component(ag, "NavMeshAgent").unwrap();
    {
        let a = scene.get_as_mut::<NavMeshAgent>(aid).unwrap();
        a.speed = 6.0;
        a.acceleration = 24.0;
        a.update_up_axis = false;
    }
    assert!(nav.set_destination(&mut scene, aid, Vec3::new(3.0, 0.0, 0.0), &settings));
    for _ in 0..240 {
        nav.update(&mut scene, 0.05, &settings);
        let q = scene.rotation(ag);
        assert!(q.x.abs() < 1e-4 && q.y.abs() < 1e-4, "2D agent must not tilt around X/Y: {q:?}");
    }
    let end = scene.position(ag);
    assert!(Vec3::new(end.x - 3.0, end.y, 0.0).length() < 0.5, "reached 2D goal: {end:?}");
}
