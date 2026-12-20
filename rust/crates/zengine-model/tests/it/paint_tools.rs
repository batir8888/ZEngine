use serde_json::{Value, json};
use zengine_model::{
    ModelDocument,
    paint::{Channel, map_image},
    recipe::{execute_recipe, execute_step},
};
fn make() -> ModelDocument {
    let steps =
        json!([{"op":"patch","name":"Panel","controls":[[[-1,1,0],[1,1,0]],[[-1,-1,0],[1,-1,0]]],"resolution":[4,4]}]);
    execute_recipe(&serde_json::from_value(json!({"steps":steps})).unwrap()).unwrap().0
}
fn op(doc: &mut ModelDocument, json: Value) -> zengine_model::Result<zengine_model::recipe::StepReport> {
    execute_step(doc, 0, &serde_json::from_value(json).unwrap())
}
fn paint(doc: &mut ModelDocument, layers: Value) {
    op(
        doc,
        json!({"op":"project_paint","part":"Panel","frame":{"view":"front","tile_size":128},
        "paint":{"size":128,"layers":layers}}),
    )
    .unwrap();
}

#[test]
fn dynamics_control_pigment_size_orientation_and_scalar_flow_together() {
    let mut doc = make();
    let mut step = json!({"op":"pbr_paint","part":"Panel","size":128,"frame":{"view":"front","tile_size":128},
        "points":[[32,64,0],[96,64,0]],"radius":12,"hardness":1,"pressure":[0.5,1.],
        "albedo":[255,0,0],"occlusion":0,
        "stroke":{"mode":"repeat","step_px":32,"seed":44,"dynamics":{
            "color":[0,0,255],"rotation_deg":[0,90],"tilt_deg":[0,60],"time_s":[0,2],
            "curves":[{"input":"rotation","target":"angle","points":[[0,0],[90,90]]},
                {"input":"tilt","target":"aspect","points":[[0,1],[60,0.25]]},
                {"input":"speed","target":"flow","points":[[0,0],[32,1]]},
                {"input":"pressure","target":"size","points":[[0,0],[1,1]]},
                {"input":"time","target":"color","points":[[0,0],[2,1]]},
                {"input":"progress","target":"scatter","points":[[0,0],[1,0]]}]}}});
    op(&mut doc, step.clone()).unwrap();
    let img = map_image(&doc, 0, Channel::Albedo).unwrap();
    let ao = map_image(&doc, 0, Channel::Occlusion).unwrap();
    assert_eq!(ao.get_pixel(64, 64)[0], 64);
    assert_eq!(img.get_pixel(64, 64).0, [159, 64, 159]);
    assert_eq!(img.get_pixel(102, 64).0, [0, 0, 255]);
    assert_eq!(img.get_pixel(102, 74).0, [0, 0, 255]);
    assert_eq!(img.get_pixel(109, 64).0, [255; 3]);
    assert_eq!(img.get_pixel(26, 64).0, [255, 128, 128]);
    assert_eq!(img.get_pixel(26, 74).0, [255; 3]);
    let saved = doc.to_json_string().unwrap();
    for bad in [
        json!({"time_s":[1,1]}),
        json!({"taper":[0.6,0.6]}),
        json!({"tilt_deg":[0,91]}),
        json!({"curves":[{"input":"time","target":"flow","points":[[0,1]]}]}),
        json!({"curves":[{"input":"progress","target":"size","points":[[0.5,1],[0.2,0]]}]}),
    ] {
        step["stroke"]["dynamics"] = bad;
        assert!(op(&mut doc, step.clone()).is_err());
        assert_eq!(doc.to_json_string().unwrap(), saved);
    }
}

#[test]
fn timed_spray_accumulates_at_rest_and_taper_leaves_the_endpoints_clear() {
    let mut doc = make();
    paint(
        &mut doc,
        json!([{"strokes":[{"points":[[64,64,0],[64,64,0]],"color":[0,0,0],"radius":10,"hardness":1,"opacity":0.5,
        "stroke":{"mode":"spray","step_s":0.25,"scatter":0,"flow":0.5,"accumulate":true,"dynamics":{"time_s":[0,0.5]}}}]}]),
    );
    // Three 50% passes give 87.5% coverage, then one 50% stroke opacity.
    assert_eq!(map_image(&doc, 0, Channel::Albedo).unwrap().get_pixel(64, 64)[0], 143);
    let mut doc = make();
    paint(
        &mut doc,
        json!([{"strokes":[{"points":[[32,64,0],[96,64,0]],"color":[0,0,0],"radius":9,"hardness":1,
        "stroke":{"mode":"repeat","step_px":32,"dynamics":{"taper":[0.2,0.2]}}}]}]),
    );
    let img = map_image(&doc, 0, Channel::Albedo).unwrap();
    assert_eq!(img.get_pixel(26, 64)[0], 255);
    assert_eq!(img.get_pixel(64, 64)[0], 0);
    assert_eq!(img.get_pixel(102, 64)[0], 255);
}

fn rings(points: Value, settings: Value) -> (usize, Vec<u8>) {
    let mut doc = make();
    let strokes = if points.is_null() {
        [28, 52, 76, 100]
            .map(|x| json!({"alpha":"ring","points":[[x,64,0]],"radius":10,"hardness":1,"color":[250,189,90]}))
            .to_vec()
    } else {
        vec![json!({"alpha":"ring","points":points,"radius":10,"hardness":1,"color":[250,189,90],"stroke":settings})]
    };
    let report = op(
        &mut doc,
        json!({"op":"project_paint","part":"Panel","frame":{"view":"front","tile_size":128},
        "paint":{"size":256,"base":[25,55,72],"layers":[{"strokes":strokes}]}}),
    )
    .unwrap();
    (report.details["painted_texels"], doc.textures.remove(0).png_bytes)
}

#[test]
fn repeat_matches_four_stamps_exactly_and_keeps_legacy_output() {
    let path = json!([[28, 64, 0], [100, 64, 0]]);
    let old = rings(json!([[28, 64, 0]]), Value::Null);
    assert_eq!(old.0, 670);
    assert!(old == rings(path.clone(), Value::Null));
    assert!(old == rings(path.clone(), json!({"mode":"single"})));
    let expected = rings(Value::Null, Value::Null);
    assert_eq!(expected.0, 2684);
    let repeat = json!({"mode":"repeat","step_px":24});
    for points in
        [path.clone(), json!([[28, 64, 0], [28, 64, 0], [39, 64, 0], [54, 64, 0], [100, 64, 0], [110, 64, 0]])]
    {
        assert!(expected == rings(points, repeat.clone()));
    }
    assert!(expected == rings(path, json!({"mode":"repeat","step_diameter":1.2})));
    assert!(old == rings(json!([[28, 64, 0], [28, 64, 0]]), repeat));
}

#[test]
fn pbr_stamps_turn_and_repeat_without_cross_channel_drift() {
    let mut doc = make();
    let mut step = json!({"op":"pbr_paint","part":"Panel","size":128,"frame":{"view":"front","tile_size":128},
        "points":[[32,32,0],[72,32,0],[72,74,0]],"radius":10,"hardness":1,"albedo":[0,0,0],"occlusion":0,
        "stroke":{"mode":"repeat","orientation":"tangent","aspect":0.3,"step_px":30}});
    op(&mut doc, step.clone()).unwrap();
    let img = map_image(&doc, 0, Channel::Albedo).unwrap();
    assert!(img == map_image(&doc, 0, Channel::Occlusion).unwrap());
    let mut reference = make();
    let strokes = [(32, 32, 0), (62, 32, 0), (72, 52, -90)].map(|(x, y, angle)| {
        json!({
            "points":[[x,y,0]],"color":[0,0,0],"radius":10,"hardness":1,
            "stroke":{"mode":"single","angle_deg":angle,"aspect":0.3}
        })
    });
    paint(&mut reference, json!([{"strokes":strokes}]));
    assert!(img == map_image(&reference, 0, Channel::Albedo).unwrap());
    let saved = doc.to_json_string().unwrap();
    for bad in [
        json!({"mode":"repeat"}),
        json!({"mode":"repeat","step_px":0}),
        json!({"mode":"repeat","step_m":0.2}),
        json!({"mode":"repeat","step_px":1,"step_diameter":1}),
        json!({"mode":"repeat","step_px":0.00001}),
        json!({"mode":"continuous","step_px":1}),
        json!({"mode":"single","aspect":0}),
    ] {
        step["stroke"] = bad;
        assert!(op(&mut doc, step.clone()).is_err());
        assert_eq!(doc.to_json_string().unwrap(), saved);
    }
}

#[test]
fn spray_is_seeded_and_loop_closure_never_accumulates_a_second_dab() {
    let path = json!([[28, 64, 0], [100, 64, 0]]);
    let spray = json!({"mode":"spray","seed":44});
    let one = rings(path.clone(), spray.clone());
    assert!(one == rings(json!([[28, 64, 0], [50, 64, 0], [100, 64, 0]]), spray));
    assert!(one != rings(path, json!({"mode":"spray","seed":45})));
    let mut doc = make();
    paint(
        &mut doc,
        json!([{"strokes":[{"points":[[32,32,0],[64,32,0],[64,64,0],[32,64,0],[32,32,0]],
        "stroke":{"mode":"repeat","step_px":32,"flow":0.5,"accumulate":true},
        "radius":10,"hardness":1,"color":[0,0,0]}]}]),
    );
    let img = map_image(&doc, 0, Channel::Albedo).unwrap();
    assert_eq!(img.get_pixel(32, 32).0, [128; 3]);
    assert_eq!(img.get_pixel(64, 64).0, [128; 3]);
}
#[test]
fn gradients_named_clips_and_isolated_group_opacity() {
    let mut doc = make();
    paint(
        &mut doc,
        json!([
            {"name":"Stripe","strokes":[{"tool":"gradient","points":[[20,64,0],[108,64,0]],"color":[255,0,0],"end_color":[0,0,255],"radius":14,"hardness":1}]},
            {"clip":"Stripe","opacity":0.5,"layers":[
                {"strokes":[{"points":[[64,64,0]],"radius":50,"color":[255,255,255],"hardness":1}]},
                {"strokes":[{"points":[[64,64,0]],"radius":50,"color":[0,255,0],"hardness":1}]}
            ]}
        ]),
    );
    let img = map_image(&doc, 0, Channel::Albedo).unwrap();
    let a = img.get_pixel(28, 64);
    let b = img.get_pixel(99, 64);
    assert!(a[0] > 100 && a[2] < 30 && b[0] < 30 && b[2] > 100);
    assert_eq!(a[1], 128);
    assert_eq!(img.get_pixel(64, 27).0, [255; 3]);
    let saved = doc.to_json_string().unwrap();
    assert!(op(&mut doc,json!({"op":"paint","size":128,"layers":[{"clip":"missing","strokes":[{"points":[[0,0,0]],"radius":2,"color":[0,0,0]}]}]})).is_err());
    assert_eq!(saved, doc.to_json_string().unwrap());
}
#[test]
fn projected_copy_and_wet_stroke_read_prior_pixels_without_feedback() {
    let mut doc = make();
    paint(
        &mut doc,
        json!([{"strokes":[
            {"color":[240,0,0],"points":[[32,64,0]],"hardness":1,"radius":11},
            {"tool":"clone","source":[32,64,0],"points":[[96,64,0]],"hardness":1,"radius":11},
            {"tool":"smudge","points":[[32,64,0],[64,64,0]],"hardness":1,"pickup":1,"radius":6},
            {"tool":"mix","color":[0,0,240],"points":[[96,64,0]],"pickup":0.5,"radius":6,"hardness":1}
        ]}]),
    );
    let img = map_image(&doc, 0, Channel::Albedo).unwrap();
    assert_eq!(img.get_pixel(64, 64).0, [240, 0, 0]);
    assert_eq!(img.get_pixel(101, 64).0, [120, 0, 120]);
    for filter in ["blur", "sharpen", "invert", "desaturate"] {
        let old = map_image(&doc, 0, Channel::Albedo).unwrap();
        paint(&mut doc, json!([{"strokes":[{"tool":filter,"points":[[64,64,0]],"radius":63,"hardness":1}]}]));
        assert_ne!(map_image(&doc, 0, Channel::Albedo).unwrap(), old);
    }
}
#[test]
fn all_pbr_channels_share_one_material_and_fail_atomically() {
    let mut doc = make();
    let mut copy = doc.parts[0].clone();
    copy.name = "Other".into();
    copy.position.z = 0.25;
    doc.parts.push(copy);
    let mut edit = json!({"op":"pbr_paint","part":"Panel","size":64,"frame":{"view":"front","tile_size":128},
        "points":[[64,64,0]],"radius":42,"hardness":1,"metallic":0.8,"roughness":0.2,"albedo":[125,0,245],
        "normal":[0,0,1],"emissive":[11,99,167],"height":0.4,"occlusion":0.7});
    let report = op(&mut doc, edit.clone()).unwrap();
    assert_eq!(doc.materials.len(), 2);
    assert_eq!(report.details["material"], 1);
    assert_eq!(report.details["roughness"], report.details["metallic"]);
    assert_eq!(doc.textures.len(), 6);
    for (channel, expected) in [
        (Channel::Albedo, [125, 0, 245]),
        (Channel::Roughness, [51; 3]),
        (Channel::Metallic, [204; 3]),
        (Channel::Normal, [128, 128, 255]),
        (Channel::Height, [102; 3]),
        (Channel::Occlusion, [179; 3]),
        (Channel::Emissive, [11, 99, 167]),
    ] {
        assert_eq!(map_image(&doc, 1, channel).unwrap().get_pixel(32, 32).0, expected);
    }
    assert!(doc.materials[0].albedo_texture.is_none());
    let saved = doc.to_json_string().unwrap();
    edit["material"] = json!(1);
    edit["emissive"] = json!([255, 0, 0]);
    edit["height"] = json!(-1.);
    assert!(op(&mut doc, edit).is_err());
    assert_eq!(doc.to_json_string().unwrap(), saved);
}

#[test]
fn brush_keeps_unpainted_imported_normals_and_occlusion_at_their_visible_strength() {
    let mut doc = make();
    let mut edit = json!({"op":"pbr_paint","part":"Panel","size":64,"frame":{"view":"front","tile_size":128},
        "points":[[64,64,0]],"radius":128,"hardness":1,"normal":[0.6,0,0.8],"occlusion":0.2});
    op(&mut doc, edit.clone()).unwrap();
    doc.materials[0].normal_scale = 0.5;
    doc.materials[0].occlusion_strength = 0.25;
    let sample = |d: &ModelDocument, c, x| map_image(d, 0, c).unwrap().get_pixel(x, 32).0;
    let normal = sample(&doc, Channel::Normal, 10);
    assert!((171..=174).contains(&normal[0]));
    assert_eq!(sample(&doc, Channel::Occlusion, 10), [204; 3]);
    edit["radius"] = json!(12.);
    op(&mut doc, edit).unwrap();
    assert_eq!((doc.materials[0].normal_scale, doc.materials[0].occlusion_strength), (1., 1.));
    assert_eq!(sample(&doc, Channel::Normal, 10), normal);
    assert_eq!(sample(&doc, Channel::Occlusion, 10), [204; 3]);
    assert_eq!(sample(&doc, Channel::Normal, 32), [204, 128, 230]);
    assert_eq!(sample(&doc, Channel::Occlusion, 32), [51; 3]);
}

#[test]
fn paint_path_double_stitch_closed_loop_ribbon_stretch_and_seams() {
    let mut doc = ModelDocument::new("Belt");
    let mut mesh = zengine_model::primitives::plane(2.0, 2.0, 4, 4, zengine_math::Vec3::ZERO);
    // Tag center 2x2 faces as "patch" and mark one horizontal seam line.
    let patch_faces: Vec<_> = mesh
        .face_ids()
        .filter(|&f| {
            let c = mesh.face_center(f);
            c.x.abs() < 0.5 && c.z.abs() < 0.5
        })
        .collect();
    mesh.tag_faces("patch", &patch_faces);
    for e in mesh.edge_ids().collect::<Vec<_>>() {
        let c = mesh.edge_center(e);
        if c.z.abs() < 1e-4 {
            mesh.edge_mut(e).unwrap().seam = true;
        }
    }
    doc.parts.push(zengine_model::ModelPart::new("Belt", mesh));

    // 1. Curved M-53 Bezier belt path with double stitch offsets [-0.08, 0.08] in Chain mode.
    op(
        &mut doc,
        json!({
            "op": "curve", "name": "BeltCurve",
            "splines": [{
                "points": [
                    {"co": [-0.7, 0.0, -0.2], "handle_right": [-0.3, 0.0, 0.3]},
                    {"co": [0.7, 0.0, -0.2], "handle_left": [0.3, 0.0, 0.3]}
                ],
                "closed": false
            }]
        }),
    )
    .unwrap();
    let rep = op(
        &mut doc,
        json!({
            "op": "paint_path", "part": "Belt", "size": 128,
            "source": "curve", "name": "BeltCurve",
            "offsets": [-0.08, 0.08],
            "radius": 0.03, "hardness": 1.0,
            "stroke": {"mode": "chain", "step_m": 0.12, "aspect": 0.4},
            "albedo": [220, 150, 40], "height": 0.8
        }),
    )
    .unwrap();
    assert_eq!(rep.details["paths"], 2);
    assert!(rep.details["painted_texels"] > 100);

    // 2. Closed contour via FaceBorder with Chain mode + accumulate=true: uniform spacing, no duplicate first dab!
    let mut loop_doc = ModelDocument::new("Loop");
    loop_doc.parts.push(doc.parts[0].clone());
    let border_rep = op(
        &mut loop_doc,
        json!({
            "op": "paint_path", "part": "Belt", "size": 128,
            "source": "face_border", "query": {"tag": "patch"},
            "radius": 0.05, "hardness": 1.0,
            "stroke": {"mode": "chain", "step_m": 0.5, "flow": 0.5, "accumulate": true},
            "albedo": [0, 0, 0]
        }),
    )
    .unwrap();
    assert!(border_rep.details["paths"] >= 1);
    let img = map_image(&loop_doc, 0, Channel::Albedo).unwrap();
    // On a 1x1 square border (perimeter 4.0, step 0.5 -> 8 evenly spaced dabs), no pixel should be double-hit (< 120).
    let min_val = img.pixels().map(|p| p[0]).min().unwrap();
    assert!(min_val >= 120, "closed chain must not double-stamp start vertex (min_val={min_val})");

    // 3. Ribbon & Stretch modes + Seams tracing.
    let mut rib_doc = ModelDocument::new("Ribbon");
    rib_doc.parts.push(doc.parts[0].clone());
    let r_rep = op(
        &mut rib_doc,
        json!({
            "op": "paint_path", "part": "Belt", "size": 128,
            "source": "seams",
            "radius": 0.08, "hardness": 0.8,
            "stroke": {"mode": "ribbon", "aspect": 0.5},
            "alpha": "ring",
            "albedo": [30, 180, 220]
        }),
    )
    .unwrap();
    assert!(r_rep.details["painted_texels"] > 200);

    let s_rep = op(
        &mut rib_doc,
        json!({
            "op": "paint_path", "part": "Belt", "size": 128,
            "source": "polyline", "points": [[-0.6, 0.0, 0.5], [0.6, 0.0, 0.5]],
            "radius": 0.1, "hardness": 0.9,
            "stroke": {"mode": "stretch"},
            "alpha": "star",
            "albedo": [240, 60, 160]
        }),
    )
    .unwrap();
    assert!(s_rep.details["painted_texels"] > 100);
}

#[test]
fn material_brush_channel_locks_normal_rotation_height_to_normal_and_alpha() {
    let mut doc = ModelDocument::new("MatBrush");
    doc.parts.push(zengine_model::ModelPart::new(
        "Panel",
        zengine_model::primitives::plane(2.0, 2.0, 4, 4, zengine_math::Vec3::ZERO),
    ));

    // 1. Seed initial green albedo across the panel.
    op(
        &mut doc,
        json!({
            "op": "pbr_paint", "part": "Panel", "size": 64,
            "points": [[0.0, 0.0, 0.0]], "radius": 2.0, "hardness": 1.0,
            "albedo": [40, 200, 60], "roughness": 0.5
        }),
    )
    .unwrap();
    let orig_albedo = map_image(&doc, 0, Channel::Albedo).unwrap().get_pixel(32, 32).0;
    assert_eq!(orig_albedo, [40, 200, 60]);

    // 2. Lock albedo while painting roughness + height + height_to_normal_scale:
    // albedo MUST remain untouched, roughness inverted (0.2 -> 0.8), normal synthesized from height.
    op(
        &mut doc,
        json!({
            "op": "pbr_paint", "part": "Panel", "size": 64,
            "points": [[0.0, 0.0, 0.0]], "radius": 0.35, "hardness": 0.5,
            "albedo": [250, 10, 10],
            "roughness": 0.2,
            "height": 0.9,
            "height_to_normal_scale": 3.0,
            "channel_opts": {
                "albedo": { "locked": true },
                "roughness": { "invert": true, "strength": 1.0 }
            }
        }),
    )
    .unwrap();
    assert_eq!(map_image(&doc, 0, Channel::Albedo).unwrap().get_pixel(32, 32).0, orig_albedo);
    let rough_center = map_image(&doc, 0, Channel::Roughness).unwrap().get_pixel(32, 32).0[0];
    assert!(rough_center > 180, "inverted roughness 0.2 -> 0.8 (~204), got {rough_center}");
    let norm_img = map_image(&doc, 0, Channel::Normal).unwrap();
    let has_tilted_normal = norm_img.pixels().any(|p| p[0].abs_diff(128) > 15 || p[1].abs_diff(128) > 15);
    assert!(has_tilted_normal, "height_to_normal_scale must generate tilted tangent normals along height slope");

    // 3. Tangent-normal rotation: angle_deg=90 rotates tangent normal [0.6, 0, 0.8] -> [0, 0.6, 0.8].
    let mut rot_doc = ModelDocument::new("RotNorm");
    rot_doc.parts.push(doc.parts[0].clone());
    op(
        &mut rot_doc,
        json!({
            "op": "pbr_paint", "part": "Panel", "size": 64,
            "points": [[0.0, 0.0, 0.0]], "radius": 0.4, "hardness": 1.0,
            "stroke": { "mode": "single", "angle_deg": 90.0 },
            "normal": [0.6, 0.0, 0.8]
        }),
    )
    .unwrap();
    let rn = map_image(&rot_doc, 0, Channel::Normal).unwrap().get_pixel(32, 32).0;
    assert!(rn[0].abs_diff(128) <= 2 && rn[1] > 190, "expected 90deg rotated normal ~[128,204,230], got {rn:?}");

    // 4. Separate transparency editing (`alpha_value`) preserves RGB albedo and writes RGBA alpha.
    op(
        &mut doc,
        json!({
            "op": "pbr_paint", "part": "Panel", "size": 64,
            "points": [[0.0, 0.0, 0.0]], "radius": 0.3, "hardness": 1.0,
            "alpha_value": 0.25
        }),
    )
    .unwrap();
    assert_eq!(doc.materials[0].alpha_mode, zengine_model::document::AlphaMode::Blend);
    let albedo_slot = match doc.materials[0].albedo_texture {
        Some(zengine_model::document::TextureSlot::Embedded(id)) => id,
        _ => panic!("expected embedded albedo"),
    };
    let rgba = image::load_from_memory(&doc.textures[albedo_slot].png_bytes).unwrap().to_rgba8();
    let center_rgba = rgba.get_pixel(32, 32).0;
    assert_eq!(&center_rgba[..3], &orig_albedo, "alpha_value must not disturb RGB albedo");
    assert!((center_rgba[3] as i32 - 64).abs() <= 2, "expected alpha ~64 (0.25), got {}", center_rgba[3]);
    assert_eq!(rgba.get_pixel(4, 4).0[3], 255, "outside brush alpha must stay opaque");

    // 5. Freckles scatter: deterministic spray changing only albedo without touching roughness.
    let before_rough = map_image(&doc, 0, Channel::Roughness).unwrap();
    op(
        &mut doc,
        json!({
            "op": "pbr_paint", "part": "Panel", "size": 64,
            "points": [[-0.5, 0.0, 0.0], [0.5, 0.0, 0.0]], "radius": 0.06, "hardness": 0.7,
            "stroke": { "mode": "spray", "seed": 77, "step_diameter": 0.5, "scatter": 2.0 },
            "albedo": [140, 90, 60]
        }),
    )
    .unwrap();
    assert_eq!(map_image(&doc, 0, Channel::Roughness).unwrap(), before_rough);
}

#[test]
fn retouch_erase_dodge_burn_huesat_heal_and_fixed_vs_aligned_clone() {
    let mut doc = make();
    // 1. Base mid-gray + Erase on top layer reveals underlying blue layer.
    paint(
        &mut doc,
        json!([
            { "name": "Under", "strokes": [{ "points": [[64, 64, 0]], "radius": 80, "hardness": 1, "color": [30, 80, 220] }] },
            { "name": "Over", "strokes": [
                { "points": [[64, 64, 0]], "radius": 80, "hardness": 1, "color": [220, 40, 40] },
                { "tool": "erase", "points": [[64, 64, 0]], "radius": 20, "hardness": 1 }
            ]}
        ]),
    );
    let img = map_image(&doc, 0, Channel::Albedo).unwrap();
    assert!(img.get_pixel(64, 64).0[2] > 180, "erase must expose underlying blue layer");
    assert!(img.get_pixel(20, 20).0[0] > 180, "outside erase red top layer remains");

    // 2. Dodge, Burn, and HueSat on mid-tone patch.
    let mut rdoc = make();
    paint(
        &mut rdoc,
        json!([{ "strokes": [
            { "points": [[64, 64, 0]], "radius": 90, "hardness": 1, "color": [120, 60, 60] },
            { "tool": "dodge", "points": [[32, 64, 0]], "radius": 12, "hardness": 1, "value": 0.5 },
            { "tool": "burn", "points": [[96, 64, 0]], "radius": 12, "hardness": 1, "value": 0.5 },
            { "tool": "hue_sat", "points": [[64, 32, 0]], "radius": 12, "hardness": 1, "hue_deg": 120.0, "saturation": 1.0 }
        ]}]),
    );
    let rimg = map_image(&rdoc, 0, Channel::Albedo).unwrap();
    assert!(rimg.get_pixel(32, 64).0[0] > 170, "dodge must lighten");
    assert!(rimg.get_pixel(96, 64).0[0] < 70, "burn must darken");
    assert!(
        rimg.get_pixel(64, 32).0[1] > 100 && rimg.get_pixel(64, 32).0[0] < 80,
        "hue_sat +120deg shifts red -> green"
    );

    // 3. Fixed vs Aligned Clone + Heal (tone-matched healing).
    let mut cdoc = make();
    paint(
        &mut cdoc,
        json!([{ "strokes": [
            { "points": [[32, 64, 0]], "radius": 14, "hardness": 1, "color": [240, 200, 160] },
            { "points": [[96, 64, 0]], "radius": 14, "hardness": 1, "color": [120, 90, 70] },
            { "tool": "clone", "clone_aligned": false, "source": [32, 64, 0], "points": [[64, 96, 0], [80, 96, 0]], "radius": 8, "hardness": 1 },
            { "tool": "heal", "source": [32, 64, 0], "points": [[96, 64, 0]], "radius": 10, "hardness": 1 }
        ]}]),
    );
    let cimg = map_image(&cdoc, 0, Channel::Albedo).unwrap();
    // Fixed clone paints the exact source color along the whole stroke.
    assert_eq!(cimg.get_pixel(64, 96).0, [240, 200, 160]);
    assert_eq!(cimg.get_pixel(80, 96).0, [240, 200, 160]);
    // Heal preserves destination's darker local tone rather than overwriting with bright 240.
    assert!(cimg.get_pixel(96, 64).0[0] < 200, "heal must match destination local tone");
}

#[test]
fn seamless_3d_cylinder_uv_space_paint_radial_symmetry_and_diagnostics() {
    // 1. Cylinder seam test: 3D stroke crossing the UV seam (x = +0.5, y = 0, z = 0) paints both UV halves seamlessly!
    let mut doc = ModelDocument::new("Cyl");
    let cyl = zengine_model::primitives::cylinder(
        0.5,
        0.5,
        1.0,
        16,
        2,
        zengine_model::primitives::CapMode::Open,
        zengine_model::primitives::CapMode::Open,
        zengine_math::Vec3::ZERO,
    )
    .unwrap();
    doc.parts.push(zengine_model::ModelPart::new("Barrel", cyl));

    let diag = zengine_model::paint::diagnose_uv_paint(&doc.parts[0].mesh, 0, 128, 3);
    assert!(diag.seam_edges > 0, "cylinder barrel must report its UV seam");
    assert!(!diag.mirrored_overlap_warning, "unwrapped cylinder has no overlapping UVs");

    // Paint directly across the seam in 3D surface space with 4-way radial symmetry around Y!
    op(
        &mut doc,
        json!({
            "op": "pbr_paint", "part": "Barrel", "size": 128,
            "points": [[0.5, 0.0, -0.05], [0.5, 0.0, 0.05]],
            "radius": 0.14, "hardness": 1.0,
            "radial_symmetry": { "axis": "y", "count": 4 },
            "albedo": [240, 40, 40]
        }),
    )
    .unwrap();
    let img = map_image(&doc, 0, Channel::Albedo).unwrap();
    // Both left (u ~ 0.0) and right (u ~ 1.0) halves of the UV seam must show the red stroke,
    // plus the 4 radial copies around the barrel!
    let left_hit = (0..6).any(|x| img.get_pixel(x, 64).0[0] > 200 && img.get_pixel(x, 64).0[2] < 80);
    let right_hit = (122..128).any(|x| img.get_pixel(x, 64).0[0] > 200 && img.get_pixel(x, 64).0[2] < 80);
    let mid_hit = (60..68).any(|x| img.get_pixel(x, 64).0[0] > 200 && img.get_pixel(x, 64).0[2] < 80);
    assert!(left_hit && right_hit, "3D stroke across cylinder seam must paint both UV halves");
    assert!(mid_hit, "4-way radial symmetry must paint opposite side at u=0.5");

    // 2. Direct 2D UV-space painting (`space: "uv"`).
    op(
        &mut doc,
        json!({
            "op": "pbr_paint", "part": "Barrel", "size": 128,
            "space": "uv",
            "points": [[0.25, 0.25, 0.0]],
            "radius": 0.08, "hardness": 1.0,
            "albedo": [20, 220, 40]
        }),
    )
    .unwrap();
    let img2 = map_image(&doc, 0, Channel::Albedo).unwrap();
    let uv_px = img2.get_pixel(32, 32).0;
    assert!(uv_px[1] > 200 && uv_px[0] < 60, "UV-space paint must hit exact texel (32,32), got {uv_px:?}");

    // 3. Mirrored / stacked UV islands diagnostic warns upfront that both sides will be modified.
    let mut mirrored = zengine_model::BMesh::new();
    let v0 = mirrored.add_vert(zengine_math::Vec3::new(-1.0, 0.0, 0.0));
    let v1 = mirrored.add_vert(zengine_math::Vec3::new(0.0, 0.0, 0.0));
    let v2 = mirrored.add_vert(zengine_math::Vec3::new(0.0, 1.0, 0.0));
    let v3 = mirrored.add_vert(zengine_math::Vec3::new(-1.0, 1.0, 0.0));
    let v4 = mirrored.add_vert(zengine_math::Vec3::new(1.0, 0.0, 0.0));
    let v5 = mirrored.add_vert(zengine_math::Vec3::new(1.0, 1.0, 0.0));
    let uvs = [
        zengine_model::LoopData { uv: zengine_math::Vec2::new(0.1, 0.1), uv1: zengine_math::Vec2::default() },
        zengine_model::LoopData { uv: zengine_math::Vec2::new(0.9, 0.1), uv1: zengine_math::Vec2::default() },
        zengine_model::LoopData { uv: zengine_math::Vec2::new(0.9, 0.9), uv1: zengine_math::Vec2::default() },
        zengine_model::LoopData { uv: zengine_math::Vec2::new(0.1, 0.9), uv1: zengine_math::Vec2::default() },
    ];
    mirrored.add_face(&[v0, v1, v2, v3], Some(&uvs), 0, true).unwrap();
    mirrored.add_face(&[v1, v4, v5, v2], Some(&uvs), 0, true).unwrap();
    let mdiag = zengine_model::paint::diagnose_uv_paint(&mirrored, 0, 128, 3);
    assert!(mdiag.mirrored_overlap_warning, "stacked/mirrored UV islands must trigger overlap warning");
    assert!(mdiag.overlapping_texels > 100);
    assert!(!mdiag.warnings.is_empty());
}
