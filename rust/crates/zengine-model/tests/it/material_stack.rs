use serde_json::json;
use zengine_math::Vec3;
use zengine_model::{
    ModelDocument, ModelPart, material_stack,
    paint::{Channel, map_image},
    primitives,
    recipe::{RecipeStep, execute_step},
};

fn panel_doc() -> ModelDocument {
    let mut doc = ModelDocument::new("StackTest");
    doc.parts.push(ModelPart::new("Panel", primitives::plane(2.0, 2.0, 4, 4, Vec3::ZERO)));
    doc
}

fn step(doc: &mut ModelDocument, v: serde_json::Value) -> zengine_model::Result<()> {
    let s: RecipeStep = serde_json::from_value(v).unwrap();
    execute_step(doc, 0, &s)?;
    Ok(())
}

#[test]
fn enamel_chip_reveals_metal_across_multiple_channels_and_survives_zmodel_roundtrip() {
    let mut doc = panel_doc();

    // Bottom layer: bare metal.
    step(
        &mut doc,
        json!({
            "op": "material_layer", "part": "Panel", "size": 128,
            "action": "add",
            "layer": {
                "name": "Metal",
                "kind": "fill",
                "albedo": [185, 190, 195],
                "metallic": 0.95,
                "roughness": 0.25,
                "height": 0.30
            }
        }),
    )
    .unwrap();

    // Top layer: glossy red enamel coat.
    step(
        &mut doc,
        json!({
            "op": "material_layer", "part": "Panel",
            "action": "add",
            "layer": {
                "name": "Enamel",
                "kind": "fill",
                "albedo": [200, 30, 30],
                "metallic": 0.0,
                "roughness": 0.15,
                "height": 0.75
            }
        }),
    )
    .unwrap();

    // Punch a chip through the Enamel mask at center [0,0,0].
    step(
        &mut doc,
        json!({
            "op": "material_layer", "part": "Panel",
            "action": "mask_paint",
            "name": "Enamel",
            "stroke": {
                "points": [[0.0, 0.0, 0.0]],
                "radius": 0.35,
                "hardness": 1.0,
                "value": 0.0
            }
        }),
    )
    .unwrap();

    let albedo = map_image(&doc, 0, Channel::Albedo).unwrap();
    let metallic = map_image(&doc, 0, Channel::Metallic).unwrap();
    let roughness = map_image(&doc, 0, Channel::Roughness).unwrap();
    let height = map_image(&doc, 0, Channel::Height).unwrap();

    // Center (64, 64) is inside the chip -> bare metal revealed across all 4 channels.
    let center_albedo = albedo.get_pixel(64, 64).0;
    let center_metal = metallic.get_pixel(64, 64).0[0];
    let center_rough = roughness.get_pixel(64, 64).0[0];
    let center_height = height.get_pixel(64, 64).0[0];
    assert!(center_albedo[0] > 160 && center_albedo[2] > 160, "expected gray metal at center, got {center_albedo:?}");
    assert!(center_metal > 220, "expected high metallic at chip center, got {center_metal}");
    assert!((center_rough as i32 - 64).abs() < 10, "expected metal roughness ~64, got {center_rough}");
    assert!((center_height as i32 - 77).abs() < 10, "expected metal height ~77, got {center_height}");

    // Corner (10, 10) is outside the chip -> red enamel intact.
    let corner_albedo = albedo.get_pixel(10, 10).0;
    let corner_metal = metallic.get_pixel(10, 10).0[0];
    let corner_height = height.get_pixel(10, 10).0[0];
    assert!(corner_albedo[0] > 180 && corner_albedo[2] < 50, "expected red enamel at corner, got {corner_albedo:?}");
    assert!(corner_metal < 15, "expected non-metallic enamel at corner, got {corner_metal}");
    assert!(corner_height > 175, "expected raised enamel height at corner, got {corner_height}");

    // Before/after comparison of Enamel reports differences across all 4 channels simultaneously.
    let cmp = material_stack::compare_layer(&doc, Some("Panel"), 0, "Enamel").unwrap();
    assert_eq!(cmp.channels.len(), 4);
    for ch in &cmp.channels {
        assert!(ch.changed_texels > 1000, "expected changed texels in {}, got {:?}", ch.channel, ch);
        assert!(ch.max_abs_diff > 20, "expected clear diff in {}, got {:?}", ch.channel, ch);
    }

    // Round-trip through .zmodel JSON preserves the editable layer stack.
    let saved = doc.to_json_string().unwrap();
    let restored = ModelDocument::from_json_str(&saved).unwrap();
    let stack = restored.materials[0].layers.as_ref().expect("layer stack must persist in .zmodel");
    assert_eq!(stack.layers.len(), 2);
    assert_eq!(stack.layers[1].name, "Enamel");
    assert_eq!(stack.layers[1].mask.as_ref().unwrap().strokes.len(), 1);
}

#[test]
fn layer_reorder_visibility_lock_duplicate_group_and_filters() {
    let mut doc = panel_doc();

    step(
        &mut doc,
        json!({
            "op": "material_layer", "part": "Panel", "size": 64,
            "action": "add",
            "layer": { "name": "Base", "kind": "fill", "albedo": [20, 40, 220], "roughness": 0.8 }
        }),
    )
    .unwrap();
    step(
        &mut doc,
        json!({
            "op": "material_layer", "part": "Panel",
            "action": "add",
            "layer": { "name": "Top", "kind": "fill", "albedo": [220, 30, 30], "roughness": 0.2 }
        }),
    )
    .unwrap();

    // Initially Top (red) is on top.
    let p = map_image(&doc, 0, Channel::Albedo).unwrap().get_pixel(32, 32).0;
    assert!(p[0] > 200 && p[2] < 50);

    // Reorder Base above Top -> becomes blue.
    step(
        &mut doc,
        json!({"op": "material_layer", "part": "Panel", "action": "reorder", "name": "Base", "to_index": 1}),
    )
    .unwrap();
    let p = map_image(&doc, 0, Channel::Albedo).unwrap().get_pixel(32, 32).0;
    assert!(p[2] > 200 && p[0] < 50);

    // Hide Base -> becomes red again.
    step(&mut doc, json!({"op": "material_layer", "part": "Panel", "action": "set", "name": "Base", "visible": false}))
        .unwrap();
    let p = map_image(&doc, 0, Channel::Albedo).unwrap().get_pixel(32, 32).0;
    assert!(p[0] > 200 && p[2] < 50);

    // Lock Base -> editing opacity or removing fails; unlocking succeeds.
    step(&mut doc, json!({"op": "material_layer", "part": "Panel", "action": "set", "name": "Base", "locked": true}))
        .unwrap();
    assert!(
        step(
            &mut doc,
            json!({"op": "material_layer", "part": "Panel", "action": "set", "name": "Base", "opacity": 0.5})
        )
        .is_err()
    );
    assert!(
        step(&mut doc, json!({"op": "material_layer", "part": "Panel", "action": "remove", "name": "Base"})).is_err()
    );
    step(&mut doc, json!({"op": "material_layer", "part": "Panel", "action": "set", "name": "Base", "locked": false}))
        .unwrap();

    // Duplicate Top as TopCopy.
    step(
        &mut doc,
        json!({"op": "material_layer", "part": "Panel", "action": "duplicate", "name": "Top", "new_name": "TopCopy"}),
    )
    .unwrap();
    assert_eq!(doc.materials[0].layers.as_ref().unwrap().layers.len(), 3);

    // Add an Invert filter restricted ONLY to albedo (roughness must stay ~0.2 / 51).
    step(
        &mut doc,
        json!({
            "op": "material_layer", "part": "Panel",
            "action": "add",
            "layer": { "name": "InvAlbedo", "kind": "filter", "filter": "invert", "channels": ["albedo"] }
        }),
    )
    .unwrap();
    let inv_p = map_image(&doc, 0, Channel::Albedo).unwrap().get_pixel(32, 32).0;
    let rough_p = map_image(&doc, 0, Channel::Roughness).unwrap().get_pixel(32, 32).0[0];
    assert!(inv_p[0] < 50 && inv_p[1] > 200 && inv_p[2] > 200, "expected inverted red -> cyan, got {inv_p:?}");
    assert!((rough_p as i32 - 51).abs() < 8, "channel-restricted filter must leave roughness untouched, got {rough_p}");

    // Group + Paint layer inside group.
    step(
        &mut doc,
        json!({
            "op": "material_layer", "part": "Panel",
            "action": "add",
            "layer": { "name": "Details", "kind": "group", "children": [] }
        }),
    )
    .unwrap();
    step(
        &mut doc,
        json!({
            "op": "material_layer", "part": "Panel",
            "action": "add", "group": "Details",
            "layer": { "name": "Dabs", "kind": "paint", "strokes": [] }
        }),
    )
    .unwrap();
    step(
        &mut doc,
        json!({
            "op": "material_layer", "part": "Panel",
            "action": "paint", "name": "Dabs",
            "stroke": { "points": [[0.0, 0.0, 0.0]], "radius": 0.4, "hardness": 1.0, "albedo": [250, 240, 20] }
        }),
    )
    .unwrap();
    let dab_p = map_image(&doc, 0, Channel::Albedo).unwrap().get_pixel(32, 32).0;
    assert!(dab_p[0] > 220 && dab_p[1] > 210 && dab_p[2] < 50, "expected yellow dab in group, got {dab_p:?}");
}

#[test]
fn material_stack_integrates_with_branching_history() {
    let mut doc = panel_doc();
    doc.checkpoint("clean").unwrap();

    let s1: RecipeStep = serde_json::from_value(json!({
        "op": "material_layer", "part": "Panel", "size": 64,
        "action": "add",
        "layer": { "name": "Base", "kind": "fill", "albedo": [40, 180, 90] }
    }))
    .unwrap();
    execute_step(&mut doc, 0, &s1).unwrap();
    doc.record_edit("add_base", &[s1]).unwrap();

    let s2: RecipeStep = serde_json::from_value(json!({
        "op": "material_layer", "part": "Panel",
        "action": "add",
        "layer": { "name": "Invert", "kind": "filter", "filter": "invert", "channels": ["albedo"] }
    }))
    .unwrap();
    execute_step(&mut doc, 1, &s2).unwrap();
    doc.record_edit("add_invert", &[s2]).unwrap();
    let final_png = doc.textures[0].png_bytes.clone();

    doc.navigate("undo", None, None).unwrap();
    assert_eq!(doc.materials[0].layers.as_ref().unwrap().layers.len(), 1);
    doc.navigate("undo", None, None).unwrap();
    assert!(doc.materials[0].layers.is_none());

    doc.navigate("redo", None, None).unwrap();
    doc.navigate("redo", None, None).unwrap();
    assert_eq!(doc.textures[0].png_bytes, final_png);
}

#[test]
fn masks_isolate_touching_sleeves_and_support_color_island_stencil_and_feather() {
    use zengine_math::Vec2;
    use zengine_model::{BMesh, LoopData};

    // Build two touching quads (Sleeve A on x in [-1, 0], Sleeve B on x in [0, 1]) that touch at x=0
    // with separate vertices (disconnected shells) and separate UV halves.
    let mut mesh = BMesh::new();
    let va0 = mesh.add_vert(Vec3::new(-1.0, 0.0, -0.5));
    let va1 = mesh.add_vert(Vec3::new(0.0, 0.0, -0.5));
    let va2 = mesh.add_vert(Vec3::new(0.0, 0.0, 0.5));
    let va3 = mesh.add_vert(Vec3::new(-1.0, 0.0, 0.5));
    mesh.add_face(
        &[va0, va3, va2, va1],
        Some(&[
            LoopData { uv: Vec2::new(0.05, 0.1), uv1: Vec2::default() },
            LoopData { uv: Vec2::new(0.05, 0.9), uv1: Vec2::default() },
            LoopData { uv: Vec2::new(0.45, 0.9), uv1: Vec2::default() },
            LoopData { uv: Vec2::new(0.45, 0.1), uv1: Vec2::default() },
        ]),
        0,
        true,
    )
    .unwrap();

    let vb0 = mesh.add_vert(Vec3::new(0.0, 0.0, -0.5));
    let vb1 = mesh.add_vert(Vec3::new(1.0, 0.0, -0.5));
    let vb2 = mesh.add_vert(Vec3::new(1.0, 0.0, 0.5));
    let vb3 = mesh.add_vert(Vec3::new(0.0, 0.0, 0.5));
    mesh.add_face(
        &[vb0, vb3, vb2, vb1],
        Some(&[
            LoopData { uv: Vec2::new(0.55, 0.1), uv1: Vec2::default() },
            LoopData { uv: Vec2::new(0.55, 0.9), uv1: Vec2::default() },
            LoopData { uv: Vec2::new(0.95, 0.9), uv1: Vec2::default() },
            LoopData { uv: Vec2::new(0.95, 0.1), uv1: Vec2::default() },
        ]),
        0,
        true,
    )
    .unwrap();

    let mut doc = ModelDocument::new("Sleeves");
    doc.parts.push(ModelPart::new("Jacket", mesh));

    // Base blue fabric on both sleeves.
    step(
        &mut doc,
        json!({
            "op": "material_layer", "part": "Jacket", "size": 64, "padding": 0,
            "action": "add",
            "layer": { "name": "Base", "kind": "fill", "albedo": [40, 80, 200] }
        }),
    )
    .unwrap();

    // Paint red ONLY on Sleeve A using Connected selector (despite touching Sleeve B at x = 0).
    step(
        &mut doc,
        json!({
            "op": "material_layer", "part": "Jacket", "padding": 0,
            "action": "add",
            "layer": {
                "name": "SleeveA", "kind": "fill", "albedo": [220, 40, 40],
                "mask": {
                    "base": 0.0,
                    "selectors": [{ "select": "connected", "seed": [-0.5, 0.0, 0.0] }]
                }
            }
        }),
    )
    .unwrap();

    let img = map_image(&doc, 0, Channel::Albedo).unwrap();
    let px_a = img.get_pixel(16, 32).0; // UV x = 0.25 -> Sleeve A
    let px_b = img.get_pixel(48, 32).0; // UV x = 0.75 -> Sleeve B
    assert!(px_a[0] > 200 && px_a[2] < 60, "Sleeve A must be red, got {px_a:?}");
    assert!(px_b[2] > 180 && px_b[0] < 60, "Touching Sleeve B must stay blue, got {px_b:?}");

    // Color selector: select red pixels (Sleeve A) and tint them green, plus feather_px=2.0.
    step(
        &mut doc,
        json!({
            "op": "material_layer", "part": "Jacket", "padding": 0,
            "action": "add",
            "layer": {
                "name": "ColorSelect", "kind": "fill", "albedo": [30, 210, 60],
                "mask": {
                    "base": 0.0,
                    "selectors": [{ "select": "color", "color": [220, 40, 40], "tolerance": 0.15 }],
                    "expand_px": 1,
                    "shrink_px": 1,
                    "feather_px": 1.5
                }
            }
        }),
    )
    .unwrap();
    let img2 = map_image(&doc, 0, Channel::Albedo).unwrap();
    let px_a2 = img2.get_pixel(16, 32).0;
    let px_b2 = img2.get_pixel(48, 32).0;
    assert!(px_a2[1] > 150, "Color-selected Sleeve A must turn green, got {px_a2:?}");
    assert!(px_b2[2] > 180, "Unselected Sleeve B must stay blue, got {px_b2:?}");

    // MaskMode::Subtract + Restore + Stencil selector.
    step(
        &mut doc,
        json!({
            "op": "material_layer", "part": "Jacket", "padding": 0,
            "action": "add",
            "layer": {
                "name": "StencilLayer", "kind": "fill", "albedo": [240, 240, 30],
                "mask": {
                    "base": 0.0,
                    "selectors": [{ "select": "stencil", "alpha": "ring", "center": [0.75, 0.5], "scale": 0.3 }],
                    "strokes": [
                        { "points": [[0.5, 0.0, 0.0]], "radius": 0.2, "hardness": 1.0, "mode": "add" },
                        { "points": [[0.5, 0.0, 0.0]], "radius": 0.1, "hardness": 1.0, "mode": "subtract" }
                    ]
                }
            }
        }),
    )
    .unwrap();
    let img3 = map_image(&doc, 0, Channel::Albedo).unwrap();
    // Center of subtract dab on Sleeve B restored to blue, ring around it is yellow.
    assert!(img3.get_pixel(48, 32).0[2] > 150, "subtract stroke must punch hole back to blue");
}
