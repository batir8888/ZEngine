use serde_json::Value;
use zengine_model::document::{AlphaMode, ModelDocument, PartRole, TextureSlot};
use zengine_model::foliage::{FoliageOpts, FoliagePreset, Season, apply_foliage};
use zengine_model::glb::export_glb_bytes;
use zengine_model::impostor::{ImpostorMode, ImpostorOpts, bake_impostor, hemi_octahedral_dir};
use zengine_model::pack::{PackOpts, pack_asset};

fn decode_glb_json(glb: &[u8]) -> Value {
    assert_eq!(&glb[0..4], b"glTF");
    let json_len = u32::from_le_bytes(glb[12..16].try_into().unwrap()) as usize;
    assert_eq!(&glb[16..20], b"JSON");
    serde_json::from_slice(&glb[20..20 + json_len]).unwrap()
}

fn alpha_stats(png_bytes: &[u8]) -> (usize, usize) {
    let img = image::load_from_memory(png_bytes).unwrap().to_rgba8();
    let transparent = img.pixels().filter(|p| p[3] == 0).count();
    let opaque = img.pixels().filter(|p| p[3] >= 200).count();
    (transparent, opaque)
}

#[test]
fn w5_foliage_uses_alpha_cutout_textures_and_conifer_presets() {
    for (preset, name, expected_mat) in [
        (FoliagePreset::Deciduous, "Oak", "Foliage"),
        (FoliagePreset::Spruce, "Spruce", "Foliage_Spruce"),
        (FoliagePreset::Pine, "Pine", "Foliage_Pine"),
    ] {
        let mut doc = ModelDocument::new(name);
        let rep = apply_foliage(
            &mut doc,
            &FoliageOpts {
                output_part: name.into(),
                preset,
                seed: 42,
                trunk_height: 4.5,
                trunk_radius: 0.24,
                leaf_size: 0.5,
                leaf_texture_size: 64,
                season: Season::Summer,
                lod_levels: 2,
                ..Default::default()
            },
        )
        .unwrap();
        assert!(rep.branches > 4, "{name}: expected branching structure");
        assert!(rep.leaf_cards > 8, "{name}: expected cutout leaf/needle cards, got {}", rep.leaf_cards);
        assert_eq!(rep.lods_created, 2);
        assert!(rep.foliage_texture_index.is_some());

        let mat = doc.materials.iter().find(|m| m.name == expected_mat).expect("cutout foliage material");
        assert_eq!(mat.alpha_mode, AlphaMode::Mask, "{name}: foliage must use AlphaMode::Mask");
        assert!(mat.double_sided, "{name}: foliage must be double_sided");
        assert!((0.05..=0.95).contains(&mat.alpha_cutoff));

        let Some(TextureSlot::Embedded(tid)) = mat.albedo_texture else {
            panic!("{name}: foliage material must embed procedural RGBA cutout texture");
        };
        let (transparent, opaque) = alpha_stats(&doc.textures[tid].png_bytes);
        assert!(transparent > 100, "{name}: cutout texture must have transparent margin/background");
        assert!(opaque > 100, "{name}: cutout texture must have opaque leaf/needle pixels");

        // Verify LOD heights are registered for glTF export.
        let heights = doc.designs.lod_heights.get(name).expect("lod_heights registered");
        assert_eq!(heights.len(), 3);
        assert!(doc.part(&format!("{name}_LOD1")).is_some_and(|p| p.role == PartRole::Lod(1)));
        assert!(doc.part(&format!("{name}_LOD2")).is_some_and(|p| p.role == PartRole::Lod(2)));
    }
}

#[test]
fn w5_pack_keeps_opaque_and_cutout_slots_and_atlases_separate_with_alpha_preserved() {
    let mut doc = ModelDocument::new("SpruceAsset");
    apply_foliage(
        &mut doc,
        &FoliageOpts {
            output_part: "Spruce".into(),
            preset: FoliagePreset::Spruce,
            seed: 7,
            trunk_height: 4.0,
            trunk_radius: 0.22,
            leaf_size: 0.45,
            leaf_texture_size: 64,
            season: Season::Summer,
            ..Default::default()
        },
    )
    .unwrap();

    // Budget of 1 draw call / 1 atlas must FAIL rather than merging Cutout foliage into the Opaque atlas.
    let too_tight = PackOpts {
        name: "SprucePacked".into(),
        max_draw_calls: 1,
        max_atlases: 1,
        atlas_size: 128,
        ..Default::default()
    };
    assert!(pack_asset(&mut doc.clone(), &too_tight).is_err());

    // Packing with budget 2/2 keeps separate Opaque and Cutout material slots and atlases.
    let rep = pack_asset(
        &mut doc,
        &PackOpts {
            name: "SprucePacked".into(),
            max_draw_calls: 2,
            max_atlases: 2,
            atlas_size: 256,
            lod_ratios: vec![0.5, 0.25],
            bake_ao: true,
            impostor: Some(ImpostorMode::Octahedral),
            impostor_tile_size: 32,
            impostor_grid: Some([4, 4]),
            ..Default::default()
        },
    )
    .unwrap();
    assert!(rep.within_budget);
    assert_eq!(rep.draw_calls, 2);
    assert_eq!(rep.atlases, 2);
    assert_eq!(rep.opaque_slots, 1);
    assert_eq!(rep.cutout_slots, 1);
    assert_eq!(rep.lods, 2);
    assert_eq!(rep.impostor_part.as_deref(), Some("SprucePacked_LOD3"));

    let opaque_mat = doc.materials.iter().find(|m| m.alpha_mode == AlphaMode::Opaque).expect("opaque slot");
    let cutout_mat = doc
        .materials
        .iter()
        .find(|m| m.alpha_mode == AlphaMode::Mask && m.name.contains("cutout"))
        .expect("cutout slot");
    assert!(!opaque_mat.double_sided);
    assert!(cutout_mat.double_sided);
    assert!(opaque_mat.occlusion_texture.is_some(), "AO should bake onto opaque slot");

    let (Some(TextureSlot::Embedded(op_tex)), Some(TextureSlot::Embedded(cu_tex))) =
        (&opaque_mat.albedo_texture, &cutout_mat.albedo_texture)
    else {
        panic!("packed opaque and cutout slots must reference embedded atlases");
    };
    assert_ne!(op_tex, cu_tex, "opaque and cutout must NOT share one texture atlas");

    let (transparent, opaque) = alpha_stats(&doc.textures[*cu_tex].png_bytes);
    assert!(transparent > 100, "packed cutout atlas must preserve transparent alpha pixels");
    assert!(opaque > 50, "packed cutout atlas must preserve opaque needle pixels");

    // Verify GLB export preserves alphaMode, alphaCutoff, doubleSided, LOD groups, and impostor metadata.
    let glb = export_glb_bytes(&doc).unwrap();
    let json = decode_glb_json(&glb);
    let mats = json["materials"].as_array().unwrap();
    assert!(mats.iter().any(|m| m["alphaMode"] == "MASK" && m["doubleSided"] == true && m["alphaCutoff"].is_number()));
    assert!(mats.iter().any(|m| m.get("alphaMode").is_none() && m["doubleSided"] == false));

    let lod_groups = json["extras"]["ZENGINE_lodGroups"].as_array().expect("ZENGINE_lodGroups");
    assert_eq!(lod_groups[0]["nodes"].as_array().unwrap().len(), 4); // LOD0 + LOD1 + LOD2 + Impostor LOD3

    let imp = &json["extras"]["ZENGINE_impostors"]["SprucePacked_LOD3"];
    assert_eq!(imp["mode"], "octahedral");
    assert_eq!(imp["grid_cols"], 4);
    assert_eq!(imp["grid_rows"], 4);
    assert!(imp["node"].is_u64());
}

#[test]
fn w5_cross_card_and_octahedral_impostors_preserve_cutout_and_main_materials() {
    let mut doc = ModelDocument::new("PineAsset");
    apply_foliage(
        &mut doc,
        &FoliageOpts {
            output_part: "Pine".into(),
            preset: FoliagePreset::Pine,
            seed: 99,
            trunk_height: 5.0,
            trunk_radius: 0.25,
            leaf_size: 0.5,
            leaf_texture_size: 64,
            season: Season::Summer,
            impostor: Some(ImpostorMode::CrossCard),
            impostor_tile_size: 32,
            ..Default::default()
        },
    )
    .unwrap();

    // Main bark material must remain untextured opaque (not overwritten by impostor atlas).
    let bark = doc.materials.iter().find(|m| m.name == "Bark").unwrap();
    assert_eq!(bark.alpha_mode, AlphaMode::Opaque);
    assert!(bark.albedo_texture.is_none(), "impostor must not clobber bark material");

    let cc_part = doc.part("Pine_LOD1").expect("cross-card impostor LOD");
    assert_eq!(cc_part.role, PartRole::Lod(1));
    assert_eq!(cc_part.mesh.face_count(), 3, "cross-card should contain front, side, and horizontal canopy quads");
    let cc_meta = doc.designs.impostors.get("Pine_LOD1").expect("cross-card metadata");
    assert_eq!(cc_meta.mode, ImpostorMode::CrossCard);
    let (cc_t, cc_o) = alpha_stats(&doc.textures[cc_meta.texture].png_bytes);
    assert!(cc_t > 100 && cc_o > 50, "cross-card atlas must contain cutout silhouette");

    // Bake an explicit octahedral impostor onto the same pine.
    let oct = bake_impostor(
        &mut doc,
        &ImpostorOpts {
            mode: ImpostorMode::Octahedral,
            grid_cols: 4,
            grid_rows: 4,
            tile_size: 32,
            output_part: "Pine_Octa".into(),
            lod_level: Some(2),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(oct.mode, ImpostorMode::Octahedral);
    assert_eq!(oct.views, 16);
    assert_eq!((oct.atlas_width, oct.atlas_height), (128, 128));
    assert!(oct.filled_pixels > 200);
    let oct_meta = doc.designs.impostors.get("Pine_Octa").expect("octahedral metadata");
    assert_eq!(oct_meta.mode, ImpostorMode::Octahedral);

    // Check hemi-octahedral direction mapping covers upper hemisphere.
    let zenith = hemi_octahedral_dir(0.5, 0.5);
    assert!(zenith.y > 0.99);
    let horizon = hemi_octahedral_dir(0.99, 0.01);
    assert!(horizon.y < 0.05 && horizon.z > 0.95);
}
