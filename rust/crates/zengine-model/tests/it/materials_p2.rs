use image::{ImageBuffer, Rgba};
use zengine_math::Vec3;
use zengine_model::brush_builder::{
    BrushBuilderSpec, BrushMaskLayer, BrushPbrSet, BrushTip, MaskBlendOp, TipSelectionMode, TipShape,
    apply_build_brush, compile_brush_stamp, generate_csharp_brush,
};
use zengine_model::document::{EmbeddedTexture, ModelDocument, ModelPart, TextureSlot};
use zengine_model::library::{AssetLibrary, LibraryEntry, LibraryKind};
use zengine_model::photo_normal::{PhotoNormalOpts, apply_photo_normal};
use zengine_model::primitives;
use zengine_model::proc_tex::{ProcPattern, ProcTexOpts, apply_proc_texture, encode_rgba_png, eval_pattern};
use zengine_model::projection::{ProjectionMode, ProjectionOpts, apply_projection};
use zengine_model::smart_material::{SmartMaskKind, SmartMaterialOpts, apply_smart_material};
use zengine_model::trim_sheet::{TrimBand, TrimCap, TrimSheetAtlas, TrimStripOpts, apply_trim_strip};
use zengine_model::uv::{UnwrapMethod, unwrap};
use zengine_model::uv_ops::{UvOpKind, UvOpStep, apply_uv_op};

#[test]
fn m63_procedural_textures_tile_seamlessly_and_embed_normal() {
    let mut doc = ModelDocument::new("ProcTex");
    let patterns = [
        ProcPattern::Gradient { angle_deg: 0.0, color_a: [0.1, 0.2, 0.3], color_b: [0.9, 0.8, 0.7] },
        ProcPattern::Cellular {
            cells: 6,
            jitter: 0.8,
            edge_distance: true,
            seed: 1,
            color_a: [0.0; 3],
            color_b: [1.0; 3],
        },
        ProcPattern::FbmNoise { frequency: 4, octaves: 3, seed: 2, color_a: [0.1; 3], color_b: [0.9; 3] },
        ProcPattern::Wood { rings: 8.0, grain_freq: 4, seed: 3, color_a: [0.3, 0.2, 0.1], color_b: [0.6, 0.4, 0.2] },
        ProcPattern::Fabric { warp_threads: 16, weft_threads: 16, color_a: [0.2, 0.3, 0.5], color_b: [0.3, 0.4, 0.6] },
        ProcPattern::Brick {
            rows: 6,
            cols: 4,
            mortar_width: 0.06,
            color_brick: [0.6, 0.25, 0.15],
            color_mortar: [0.7, 0.7, 0.65],
            variation: 0.1,
            seed: 4,
        },
        ProcPattern::Stone {
            cells: 5,
            mortar_width: 0.06,
            seed: 5,
            color_a: [0.4, 0.4, 0.4],
            color_b: [0.6, 0.6, 0.6],
            color_mortar: [0.7, 0.7, 0.68],
        },
    ];
    for p in &patterns {
        // Verify exact periodicity at u=0 vs u=1 and v=0 vs v=1.
        let (a0, h0) = eval_pattern(p, 0.0, 0.35, 1.0);
        let (a1, h1) = eval_pattern(p, 1.0, 0.35, 1.0);
        assert!((a0[0] - a1[0]).abs() < 1e-4 && (h0 - h1).abs() < 1e-4);
    }

    let rep = apply_proc_texture(
        &mut doc,
        &ProcTexOpts {
            name: "bricks".into(),
            width: 64,
            height: 64,
            meters_per_tile: 0.5,
            pattern: patterns[5].clone(),
            material: Some(0),
            generate_normal: true,
            normal_strength: 2.0,
        },
    )
    .unwrap();
    assert!(rep.normal_texture_index.is_some());
    std::assert_matches!(doc.materials[0].albedo_texture, Some(TextureSlot::Embedded(0)));
    std::assert_matches!(doc.materials[0].normal_texture, Some(TextureSlot::Embedded(1)));
}

#[test]
fn m64_smart_material_masks_and_preserves_manual_exclusions() {
    let mut doc = ModelDocument::new("SmartMat");
    let mut cube = primitives::cube(Vec3::new(1.0, 1.0, 1.0), Vec3::ZERO, 2);
    unwrap(&mut cube, UnwrapMethod::Box, 2, 256).unwrap();
    doc.parts.push(ModelPart::new("Crate", cube));

    // Create a full-white manual exclude mask covering the left half of the texture.
    let mut excl = ImageBuffer::from_pixel(64, 64, Rgba([0, 0, 0, 255]));
    for y in 0..64 {
        for x in 0..32 {
            excl.put_pixel(x, y, Rgba([255, 255, 255, 255]));
        }
    }
    doc.textures.push(EmbeddedTexture {
        name: "manual_excl".into(),
        mime: "image/png".into(),
        png_bytes: encode_rgba_png(&excl).unwrap(),
    });

    let rep = apply_smart_material(
        &mut doc,
        &SmartMaterialOpts {
            part: "Crate".into(),
            material: 0,
            kind: SmartMaskKind::Dust,
            resolution: 64,
            intensity: 1.0,
            threshold: 0.2,
            proximity_distance: 0.2,
            color: [0.8, 0.78, 0.7],
            manual_exclude_texture: Some(0),
            manual_include_texture: None,
        },
    )
    .unwrap();
    assert!(rep.active_pixels > 0);
    assert!(rep.excluded_pixels > 0, "manual exclusion mask must block smart mask pixels");
}

#[test]
fn m65_triplanar_projection_with_seam_preview() {
    let mut doc = ModelDocument::new("ProjTest");
    let mut cube = primitives::cube(Vec3::new(1.0, 1.0, 1.0), Vec3::ZERO, 1);
    unwrap(&mut cube, UnwrapMethod::Box, 2, 256).unwrap();
    doc.parts.push(ModelPart::new("Box", cube));

    apply_proc_texture(
        &mut doc,
        &ProcTexOpts {
            name: "src".into(),
            width: 32,
            height: 32,
            meters_per_tile: 1.0,
            pattern: ProcPattern::Fabric {
                warp_threads: 8,
                weft_threads: 8,
                color_a: [0.8, 0.2, 0.2],
                color_b: [0.2, 0.2, 0.8],
            },
            material: None,
            generate_normal: false,
            normal_strength: 1.0,
        },
    )
    .unwrap();

    let rep = apply_projection(
        &mut doc,
        &ProjectionOpts {
            part: "Box".into(),
            material: 0,
            source_texture: 0,
            mode: ProjectionMode::Triplanar { scale: 1.0, sharpness: 4.0 },
            stencil_angle_deg: 25.0,
            resolution: 64,
            preview_seams: true,
        },
    )
    .unwrap();
    assert!(rep.seam_preview_index.is_some());
    assert!(doc.textures.len() >= 3);
}

#[test]
fn m66_trim_sheet_strip_closed_loop_snaps_integer_repeats() {
    let mut doc = ModelDocument::new("TrimTest");
    let atlas = TrimSheetAtlas {
        name: "SciFiTrim".into(),
        width_m: 2.0,
        height_m: 2.0,
        bands: vec![TrimBand {
            name: "bevel_rail".into(),
            v_min: 0.25,
            v_max: 0.5,
            physical_width_m: 0.12,
            tile_length_m: 1.0,
        }],
    };
    let rep = apply_trim_strip(
        &mut doc,
        &TrimStripOpts {
            output_part: "Border".into(),
            atlas,
            band: "bevel_rail".into(),
            path: vec![[-1.0, 0.0, -1.0], [1.0, 0.0, -1.0], [1.0, 0.0, 1.0], [-1.0, 0.0, 1.0]],
            normal: [0.0, 1.0, 0.0],
            thickness: 0.03,
            closed: true,
            cap: TrimCap::Flat,
            material: 0,
        },
    )
    .unwrap();
    assert!((rep.uv_repeats - rep.uv_repeats.round()).abs() < 1e-4, "closed trim must snap integer UV repeats");
    assert!(rep.faces >= 12);
}

#[test]
fn m67_uv_recipe_round_trips_all_kinds() {
    use serde_json::json;
    use zengine_model::recipe::{RecipeStep, execute_step};

    let mut doc = ModelDocument::new("UvRecipe");
    let mut cube = primitives::cube(Vec3::ONE, Vec3::ZERO, 1);
    unwrap(&mut cube, UnwrapMethod::Box, 2, 256).unwrap();
    doc.parts.push(ModelPart::new("Surface", cube.clone()));
    doc.parts.push(ModelPart::new("Source", cube));
    for kind in ["stitch", "straighten", "relax", "equalize_density", "pack_islands", "transfer_textures"] {
        let mut raw = json!({"op":"uv_op", "kind":kind, "part":"Surface"});
        if kind == "transfer_textures" {
            raw["source_part"] = json!("Source");
            raw["resolution"] = json!(32);
        }
        let step: RecipeStep = serde_json::from_value(raw).unwrap();
        let data = serde_json::to_string(&step).unwrap();
        assert_eq!(data.matches("\"op\"").count(), 1);
        let value: serde_json::Value = serde_json::from_str(&data).unwrap();
        assert_eq!(value["op"], "uv_op");
        assert_eq!(value["kind"], kind);
        let step = serde_json::from_value(value).unwrap();
        execute_step(&mut doc, 0, &step).unwrap();
    }
}

#[test]
fn m67_uv_ops_relax_pinned_pack_and_transfer_textures() {
    let mut doc = ModelDocument::new("UvOps");
    let mut cube = primitives::cube(Vec3::new(1.0, 1.0, 1.0), Vec3::ZERO, 1);
    unwrap(&mut cube, UnwrapMethod::Box, 2, 256).unwrap();
    doc.parts.push(ModelPart::new("OldUv", cube.clone()));
    doc.parts.push(ModelPart::new("NewUv", cube));

    apply_proc_texture(
        &mut doc,
        &ProcTexOpts {
            name: "paint".into(),
            width: 32,
            height: 32,
            meters_per_tile: 1.0,
            pattern: ProcPattern::Gradient { angle_deg: 0.0, color_a: [1.0, 0.0, 0.0], color_b: [0.0, 1.0, 0.0] },
            material: Some(0),
            generate_normal: false,
            normal_strength: 1.0,
        },
    )
    .unwrap();

    let rel = apply_uv_op(
        &mut doc,
        &UvOpStep {
            part: "NewUv".into(),
            kind: UvOpKind::Relax { iterations: 4, strength: 0.4, pinned_verts: vec![0, 1] },
        },
    )
    .unwrap();
    assert!(rel.modified_loops > 0);

    let pack = apply_uv_op(&mut doc, &UvOpStep { part: "NewUv".into(), kind: UvOpKind::PackIslands { padding: 0.02 } })
        .unwrap();
    assert!(pack.islands >= 1);

    let xfer = apply_uv_op(
        &mut doc,
        &UvOpStep {
            part: "NewUv".into(),
            kind: UvOpKind::TransferTextures { source_part: "OldUv".into(), material: 0, resolution: 32 },
        },
    )
    .unwrap();
    assert_eq!(xfer.transferred_maps, 1);
    assert!(xfer.coverage_pct > 50.0);
}

#[test]
fn m68_photo_normal_1to1_preserves_dimensions() {
    let mut doc = ModelDocument::new("PhotoNrm");
    apply_proc_texture(
        &mut doc,
        &ProcTexOpts {
            name: "photo".into(),
            width: 48,
            height: 32,
            meters_per_tile: 1.0,
            pattern: ProcPattern::Stone {
                cells: 4,
                mortar_width: 0.08,
                seed: 1,
                color_a: [0.3, 0.3, 0.3],
                color_b: [0.8, 0.8, 0.8],
                color_mortar: [0.1, 0.1, 0.1],
            },
            material: Some(0),
            generate_normal: false,
            normal_strength: 1.0,
        },
    )
    .unwrap();

    let rep = apply_photo_normal(
        &mut doc,
        &PhotoNormalOpts {
            source_texture: Some(0),
            source_path: None,
            output_name: "stone_nrm".into(),
            material: Some(0),
            strength: 3.0,
            detail: 0.5,
            blur_radius: 1,
            equalize_lighting: true,
            invert_y: false,
            tileable: true,
        },
    )
    .unwrap();
    assert_eq!((rep.width, rep.height), (48, 32));
    assert!(rep.mean_slope > 0.01);
}

#[test]
fn m69_asset_library_search_verify_and_bundle_transfer() {
    let root = std::env::temp_dir().join(format!("zengine_m69_lib_{}", std::process::id()));
    let bundle = std::env::temp_dir().join(format!("zengine_m69_bundle_{}", std::process::id()));
    let clean = std::env::temp_dir().join(format!("zengine_m69_clean_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let _ = std::fs::remove_dir_all(&bundle);
    let _ = std::fs::remove_dir_all(&clean);
    std::fs::create_dir_all(root.join("brushes")).unwrap();
    std::fs::create_dir_all(root.join("masks")).unwrap();
    std::fs::write(root.join("brushes/chisel.json"), "{}").unwrap();
    std::fs::write(root.join("masks/grunge.png"), "png").unwrap();

    let mut lib = AssetLibrary::new("StudioLib");
    lib.add_entry(LibraryEntry {
        id: "mask_grunge".into(),
        name: "Grunge Mask".into(),
        kind: LibraryKind::Mask,
        tags: vec!["wear".into(), "grunge".into()],
        path: "masks/grunge.png".into(),
        variant_of: None,
        dependencies: vec![],
        metadata: Default::default(),
    });
    lib.add_entry(LibraryEntry {
        id: "brush_chisel".into(),
        name: "Chisel Brush".into(),
        kind: LibraryKind::Brush,
        tags: vec!["hard_surface".into()],
        path: "brushes/chisel.json".into(),
        variant_of: None,
        dependencies: vec!["mask_grunge".into()],
        metadata: Default::default(),
    });

    assert_eq!(lib.search(Some("chisel"), Some(LibraryKind::Brush), None).len(), 1);
    let ver = lib.verify(&root);
    assert!(ver.ok, "verify failed: {:?}", ver);

    let exp = lib.export_bundle(&root, &["brush_chisel"], &bundle).unwrap();
    assert_eq!(exp.entries_copied, 2, "transitive dependency must be included");

    let mut clean_lib = AssetLibrary::new("CleanProject");
    let imp = clean_lib.import_bundle(&bundle, &clean).unwrap();
    assert_eq!(imp.entries_copied, 2);
    assert!(clean_lib.verify(&clean).ok);

    let _ = std::fs::remove_dir_all(&root);
    let _ = std::fs::remove_dir_all(&bundle);
    let _ = std::fs::remove_dir_all(&clean);
}

#[test]
fn m107_brush_builder_compiles_tips_masks_palette_and_csharp() {
    let spec = BrushBuilderSpec {
        name: "OilBristle".into(),
        size_px: 32,
        tips: vec![
            BrushTip {
                name: "round".into(),
                shape: TipShape::Circle,
                weight: 2.0,
                hardness: 0.6,
                aspect: 1.0,
                angle_deg: 0.0,
            },
            BrushTip {
                name: "bristle".into(),
                shape: TipShape::Bristle,
                weight: 1.0,
                hardness: 0.4,
                aspect: 1.4,
                angle_deg: 30.0,
            },
        ],
        tip_selection: TipSelectionMode::Sequential,
        masks: vec![BrushMaskLayer { frequency: 4, octaves: 2, seed: 7, strength: 0.5, op: MaskBlendOp::Multiply }],
        grain: Some(ProcPattern::FbmNoise { frequency: 8, octaves: 2, seed: 3, color_a: [0.2; 3], color_b: [1.0; 3] }),
        grain_strength: 0.4,
        palette: vec![[0.9, 0.2, 0.1], [0.1, 0.4, 0.8]],
        pbr: BrushPbrSet { roughness: 0.35, metallic: 0.0, height: 0.6, normal_strength: 1.2 },
        seed: 42,
    };
    let s0 = compile_brush_stamp(&spec, 0).unwrap();
    let s1 = compile_brush_stamp(&spec, 1).unwrap();
    assert_eq!(s0.tip_name, "round");
    assert_eq!(s1.tip_name, "bristle");
    assert_ne!(s0.color, s1.color);

    let cs = generate_csharp_brush(&spec);
    assert!(cs.contains("public static class OilBristlePreset"));
    assert!(cs.contains("ToRecipeJson()"));

    let mut doc = ModelDocument::new("BrushDoc");
    let rep = apply_build_brush(&mut doc, &spec).unwrap();
    assert_eq!(rep.size_px, 32);
    assert_eq!(doc.textures.len(), 1);
}
