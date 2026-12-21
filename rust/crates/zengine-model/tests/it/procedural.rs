use zengine_math::Vec3;
use zengine_model::document::{ModelDocument, ModelPart};
use zengine_model::fields::{Field, FieldAction, FieldCombineOp, FieldStep, apply_field_step};
use zengine_model::geo_graph::{GeoGraph, GeoNode, GeoOp, eval_geo_graph};
use zengine_model::ops::Axis;
use zengine_model::primitives;
use zengine_model::scatter::{ScatterOpts, apply_scatter};

#[test]
fn m55_fields_displace_and_tag_faces() {
    let mut doc = ModelDocument::new("FieldTest");
    let cube = primitives::cube(Vec3::new(2.0, 2.0, 2.0), Vec3::ZERO, 2);
    let orig_bounds = cube.bounds();
    doc.parts.push(ModelPart::new("Box", cube));

    // Tag upward-facing faces using Normal field.
    let rep = apply_field_step(
        &mut doc,
        &FieldStep {
            part: "Box".into(),
            field: Field::Normal { direction: [0.0, 1.0, 0.0], power: 1.0 },
            action: FieldAction::TagFaces { tag: "top".into(), threshold: 0.9, below: false },
        },
    )
    .unwrap();
    assert!(rep.affected >= 4, "expected top faces tagged, got {}", rep.affected);

    // Displace vertices by Height * Noise combination.
    let combined = Field::Combine {
        op: FieldCombineOp::Mul,
        a: Box::new(Field::Height { axis: Axis::Y, min: -1.0, max: 1.0 }),
        b: Box::new(Field::Noise { scale: 2.0, octaves: 3, seed: 42 }),
        factor: 0.5,
    };
    let disp = apply_field_step(
        &mut doc,
        &FieldStep { part: "Box".into(), field: combined, action: FieldAction::Displace { amount: 0.5 } },
    )
    .unwrap();
    assert_eq!(disp.affected, doc.part("Box").unwrap().mesh.vert_count());
    let new_bounds = doc.part("Box").unwrap().mesh.bounds();
    assert!(new_bounds.max.y > orig_bounds.max.y, "expected upward displacement on top verts");
}

#[test]
fn m54_geo_graph_generates_transforms_filters_and_merges() {
    let mut doc = ModelDocument::new("GraphTest");
    let graph = GeoGraph {
        output_part: "Monument".into(),
        output_node: "final".into(),
        nodes: vec![
            GeoNode {
                id: "base".into(),
                op: GeoOp::Cube { size: [2.0, 0.4, 2.0], center: [0.0, 0.2, 0.0], subdivisions: 1 },
            },
            GeoNode { id: "pillar".into(), op: GeoOp::Cylinder { radius: 0.25, height: 2.0, segments: 12 } },
            GeoNode {
                id: "pillars".into(),
                op: GeoOp::Array {
                    input: "pillar".into(),
                    count: 2,
                    offset: [1.0, 0.0, 0.0],
                    rotate_deg: [0.0, 0.0, 0.0],
                },
            },
            GeoNode {
                id: "pillars_shifted".into(),
                op: GeoOp::Transform {
                    input: "pillars".into(),
                    translate: [-0.5, 1.2, 0.0],
                    rotate_deg: [0.0, 0.0, 0.0],
                    scale: [1.0, 1.0, 1.0],
                },
            },
            GeoNode { id: "final".into(), op: GeoOp::Merge { inputs: vec!["base".into(), "pillars_shifted".into()] } },
        ],
    };
    let rep = eval_geo_graph(&mut doc, &graph).unwrap();
    assert_eq!(rep.nodes_evaluated, 5);
    assert!(rep.verts > 30 && rep.faces > 20);
    let out = doc.part("Monument").expect("output part");
    assert!(out.mesh.bounds().max.y > 2.0);
}

#[test]
fn m56_scatter_respects_spacing_boundary_and_density_field() {
    let mut doc = ModelDocument::new("ScatterTest");
    // 4x4 flat ground via GeoGraph Grid.
    eval_geo_graph(
        &mut doc,
        &GeoGraph {
            output_part: "Ground".into(),
            output_node: "g".into(),
            nodes: vec![GeoNode {
                id: "g".into(),
                op: GeoOp::Grid { width: 4.0, depth: 4.0, subdivisions_x: 4, subdivisions_z: 4 },
            }],
        },
    )
    .unwrap();
    let rock = primitives::cube(Vec3::new(0.1, 0.1, 0.1), Vec3::new(0.0, 0.05, 0.0), 1);
    let rock_faces = rock.face_count();
    doc.parts.push(ModelPart::new("Rock", rock));

    let rep = apply_scatter(
        &mut doc,
        &ScatterOpts {
            target_part: "Ground".into(),
            source_part: "Rock".into(),
            output_part: "Rocks".into(),
            count: 20,
            seed: 7,
            min_spacing: 0.45,
            boundary_margin: 0.3,
            align_to_normal: true,
            normal_blend: 1.0,
            random_yaw: true,
            max_tilt_deg: 5.0,
            scale_min: 0.8,
            scale_max: 1.2,
            surface_offset: 0.0,
            density_field: Some(Field::Distance { origin: [0.0, 0.0, 0.0], max_dist: 2.0, invert: true }),
            scale_field: None,
        },
    )
    .unwrap();
    assert!(rep.placed >= 8, "expected scattered instances, got {}", rep.placed);
    assert!(rep.rejected_boundary > 0 || rep.rejected_spacing > 0);
    let scattered = doc.part("Rocks").unwrap();
    assert_eq!(scattered.mesh.face_count(), rep.placed * rock_faces);
    let b = scattered.mesh.bounds();
    assert!(b.min.x > -1.85 && b.max.x < 1.85, "boundary margin violated: {:?}", b);
}

#[test]
fn m57_panelize_creates_seams_grooves_and_frames() {
    use zengine_model::panelize::{PanelizeOpts, apply_panelize};

    let mut doc = ModelDocument::new("PanelTest");
    doc.parts.push(ModelPart::new("Hull", primitives::cube(Vec3::new(2.0, 2.0, 2.0), Vec3::ZERO, 2)));
    let rep = apply_panelize(
        &mut doc,
        &PanelizeOpts {
            part: "Hull".into(),
            faces: None,
            gap: 0.03,
            groove_depth: 0.02,
            frame_width: 0.04,
            frame_depth: -0.01,
            panel_tag: "panel".into(),
            seam_tag: "seam".into(),
            frame_tag: "frame".into(),
        },
    )
    .unwrap();
    assert_eq!(rep.panels, 24);
    assert!(rep.seam_faces > 0 && rep.frame_faces > 0);
}

#[test]
fn m58_architecture_builds_multistory_with_openings_roof_and_stairs() {
    use zengine_model::arch::{ArchOpts, OpeningKind, RoofStyle, StairSpec, WallOpening, apply_architecture};

    let mut doc = ModelDocument::new("ArchTest");
    let rep = apply_architecture(
        &mut doc,
        &ArchOpts {
            output_part: "House".into(),
            footprint: vec![[-3.0, -2.0], [3.0, -2.0], [3.0, 2.0], [-3.0, 2.0]],
            floors: 2,
            floor_height: 3.0,
            wall_thickness: 0.25,
            cornice_depth: 0.12,
            openings: vec![
                WallOpening {
                    wall_index: 0,
                    floor: 0,
                    kind: OpeningKind::Door,
                    position_t: 0.5,
                    width: 1.0,
                    height: 2.1,
                    sill_height: 0.0,
                },
                WallOpening {
                    wall_index: 0,
                    floor: 1,
                    kind: OpeningKind::Window,
                    position_t: 0.5,
                    width: 1.2,
                    height: 1.3,
                    sill_height: 0.9,
                },
            ],
            roof: RoofStyle::Gable { pitch_deg: 30.0, overhang: 0.3 },
            stairs: Some(StairSpec {
                origin: [0.0, 0.0, 2.2],
                yaw_deg: 0.0,
                width: 1.2,
                total_rise: 3.0,
                total_run: 3.0,
                steps: 10,
                railings: true,
            }),
        },
    )
    .unwrap();
    assert_eq!(rep.floors, 2);
    assert_eq!(rep.openings, 2);
    assert!(rep.faces > 100);
    let b = doc.part("House").unwrap().mesh.bounds();
    assert!(b.max.y > 6.5, "expected 2 floors + gable roof, got max.y={}", b.max.y);
}

#[test]
fn m59_foliage_generates_seasonal_tree_and_lods() {
    use zengine_model::foliage::{FoliageOpts, Season, apply_foliage};

    let mut doc = ModelDocument::new("TreeTest");
    let rep = apply_foliage(
        &mut doc,
        &FoliageOpts {
            output_part: "Oak".into(),
            seed: 12,
            trunk_height: 3.5,
            trunk_radius: 0.22,
            taper: 0.62,
            branch_levels: 2,
            branches_per_node: 3,
            branch_angle_deg: 35.0,
            droop: 0.12,
            roots: 4,
            leaf_size: 0.45,
            season: Season::Autumn,
            lod_levels: 2,
            ..Default::default()
        },
    )
    .unwrap();
    assert!(rep.branches > 4 && rep.leaf_cards > 0);
    assert_eq!(rep.lods_created, 2);
    assert!(doc.part("Oak_LOD1").is_some());
    assert!(doc.part("Oak_LOD2").is_some());
}

#[test]
fn m60_routing_avoids_obstacle_and_adds_brackets() {
    use zengine_model::routing::{RoutingOpts, RoutingStyle, apply_routing};

    let mut doc = ModelDocument::new("RouteTest");
    // Obstacle box directly in the middle of the cable span.
    doc.parts.push(ModelPart::new("Pillar", primitives::cube(Vec3::new(0.8, 2.0, 0.8), Vec3::new(0.0, 1.0, 0.0), 1)));
    let rep = apply_routing(
        &mut doc,
        &RoutingOpts {
            output_part: "PowerCable".into(),
            waypoints: vec![[-2.0, 1.0, 0.0], [2.0, 1.0, 0.0]],
            obstacle_parts: vec!["Pillar".into()],
            style: RoutingStyle::Cable,
            radius: 0.03,
            segments: 8,
            subdivisions_per_span: 12,
            sag: 0.15,
            clearance: 0.05,
            brackets: true,
            bracket_spacing: 1.0,
        },
    )
    .unwrap();
    assert!(rep.obstacle_pushes > 0, "expected BVH obstacle avoidance push-out");
    assert!(rep.brackets >= 2);
    assert!(rep.faces > 50);
}

#[test]
fn m61_damage_applies_chips_cracks_dents_and_fracture_shards() {
    use zengine_model::damage::{DamageOpts, apply_damage};

    let mut doc = ModelDocument::new("DamageTest");
    doc.parts.push(ModelPart::new("Concrete", primitives::cube(Vec3::new(2.0, 2.0, 2.0), Vec3::ZERO, 3)));
    let rep = apply_damage(
        &mut doc,
        &DamageOpts {
            part: "Concrete".into(),
            output_part: Some("ConcreteDamaged".into()),
            seed: 99,
            chips: 4,
            chip_depth: 0.05,
            cracks: 2,
            crack_depth: 0.04,
            crack_width: 0.12,
            dents: 2,
            dent_radius: 0.4,
            dent_depth: 0.08,
            fracture_pieces: 4,
            explode_distance: 0.25,
        },
    )
    .unwrap();
    assert!(rep.verts_displaced > 0);
    assert_eq!(rep.shards_created, 4);
    assert!(doc.part("Concrete").is_some(), "original part preserved");
    assert!(doc.part("ConcreteDamaged_shard_0").is_some());
    assert!(doc.part("ConcreteDamaged_shard_3").is_some());
}
