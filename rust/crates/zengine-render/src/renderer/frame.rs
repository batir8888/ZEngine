//! The frame's preparation every backend shares (backlog G-1): which lights and draws, in which order, with which
//! constants. Plain data in, plain data out; the backends only record their commands from it.

use super::light_clusters::{self, LightGrid};
use super::*;
use zengine_scene::SceneSettings;

/// The lights of `scene` that light `vp` in real time, directional ones first (the shadow-casting one first of
/// those); `shadows`: whether lights may cast shadows on this backend.
pub(super) fn gather_lights(scene: &Scene, vp: &ViewParams<'_>, shadows: bool) -> Vec<LightInfo> {
    let mut lights = Vec::new();
    for (id, l) in scene.iter::<Light>() {
        let go = scene.component_owner(id).expect("live component");
        // Baked lights (and area lights, which are always baked) light through baked lighting only.
        if !scene.component(id).is_some_and(|e| e.enabled)
            || !scene.active_in_hierarchy(go)
            || l.lightmapping == 2
            || l.light_type >= 3
        {
            continue;
        }
        let (cos_half, cos_inner) = l.spot_cosines();
        lights.push(LightInfo {
            id: Some(id),
            light_type: l.light_type,
            pos: scene.position(go),
            dir: scene.forward(go),
            color: Color::rgba(l.color.r * l.intensity, l.color.g * l.intensity, l.color.b * l.intensity, 1.0),
            range: l.range,
            cos_half,
            cos_inner,
            inverse_square: scene.settings.light_falloff == 1,
            shadows: l.shadows && shadows,
            strength: l.shadow_strength,
            bias: l.shadow_bias,
            spot_half: clamp(l.spot_angle * 0.5, 0.5, 85.0) * DEG2RAD,
            slice: -1,
            texel_per_dist: 0.0,
            soft: if l.light_type == 0 {
                (l.shadow_angle.clamp(0.0, 90.0) * 0.5 * DEG2RAD).tan()
            } else {
                l.shadow_radius.max(0.0)
            },
        });
    }
    if !vp.scene_lighting {
        // Scene view with lighting off: a default light that follows the camera.
        lights = vec![LightInfo {
            id: None,
            light_type: 0,
            pos: Vec3::ZERO,
            dir: vp.default_light_dir.normalize(),
            color: Color::WHITE,
            range: 0.0,
            cos_half: 0.0,
            cos_inner: 1.0,
            inverse_square: false,
            shadows: false,
            strength: 1.0,
            bias: 1.0,
            spot_half: 0.0,
            slice: -1,
            texel_per_dist: 0.0,
            soft: 0.0,
        }];
    }
    // Directional first, shadow-casting directional before the others.
    lights.sort_by_key(|l| (l.light_type != 0, !(l.light_type == 0 && l.shadows)));
    lights
}

/// The camera and scene colours of the frame constants.
pub(super) fn view_constants(f: &mut FrameCb, vp: &ViewParams<'_>, st: &SceneSettings) {
    let view_proj = vp.view * vp.proj;
    f.view_proj = cb::mat(&view_proj);
    f.inv_view_proj = cb::mat(&view_proj.inverse());
    let fwd = vp.view.inverse().transform_dir(Vec3::FORWARD).normalize();
    f.camera_fwd = [fwd.x, fwd.y, fwd.z, 0.0];
    f.camera_pos = [vp.camera_pos.x, vp.camera_pos.y, vp.camera_pos.z, 1.0];
    f.ambient = cb::color(st.ambient);
    f.sky_top = cb::color(st.sky_top);
    f.sky_horizon = cb::color(st.sky_horizon);
    f.sky_ground = cb::color(st.sky_ground);
}

/// A row per property of every light (the light buffer has them all, `extra` more rows to come), and the first lights
/// with the light counts in the frame constants; `do_shadow`: the first light casts the directional shadow.
pub(super) fn light_rows(lights: &[LightInfo], do_shadow: bool, extra: usize, f: &mut FrameCb) -> Vec<[f32; 4]> {
    let mut light_rows: Vec<[f32; 4]> = Vec::with_capacity(lights.len() * light_clusters::LIGHT_ROWS + extra);
    for (i, l) in lights.iter().enumerate() {
        let d = l.dir.normalize();
        let pos = if l.light_type == 0 { [-d.x, -d.y, -d.z, 0.0] } else { [l.pos.x, l.pos.y, l.pos.z, l.range] };
        let mut shadow = [-1.0, 0.0, 0.0, 0.0];
        let mut soft = [0.0; 4];
        if i == 0 && do_shadow {
            shadow[1] = clamp(l.strength, 0.0, 1.0); // strength of the directional shadow
            soft[0] = l.soft;
        }
        if l.slice >= 0 {
            shadow = [
                l.slice as f32,
                clamp(l.strength, 0.0, 1.0),
                l.texel_per_dist * l.bias,
                if l.light_type == 1 { 6.0 } else { 1.0 },
            ];
            // Near plane 0.05 and the light's range, as the local shadow maps are drawn.
            soft = [l.soft, 0.05, l.range, l.texel_per_dist * LOCAL_SHADOW_SIZE as f32 * 0.5];
        }
        let scale = 1.0 / (l.cos_inner - l.cos_half).max(1e-3);
        let cone = [scale, -l.cos_half * scale, if l.inverse_square { 1.0 } else { 0.0 }, 0.0];
        let rows = [
            pos,
            [l.color.r, l.color.g, l.color.b, l.light_type as f32],
            [d.x, d.y, d.z, l.cos_half],
            shadow,
            soft,
            cone,
        ];
        light_rows.extend_from_slice(&rows);
        if i < cb::MAX_LIGHTS {
            [f.light_pos[i], f.light_color[i], f.light_dir[i], f.light_shadow[i], f.light_soft[i], f.light_cone[i]] =
                rows;
        }
    }
    let directional = lights.iter().filter(|l| l.light_type == 0).count();
    let visit = if light_clusters::LIGHT_BUFFER { directional } else { lights.len() };
    f.params = [visit as f32, if do_shadow { 1.0 } else { 0.0 }, 1.0 / SHADOW_SIZE as f32, 0.0];
    for s in &mut f.light_shadow[lights.len().min(cb::MAX_LIGHTS)..] {
        s[0] = -1.0;
    }
    f.shadow_params[0] = 1.0 / LOCAL_SHADOW_SIZE as f32;
    light_rows
}

/// The rest of the light buffer and the light grid: the view-projections of the local shadow slices go after the
/// lights' rows, the point and spot lights (after the `directional` ones) into `grid` for `vp`, with where they are
/// in the frame constants.
pub(super) fn light_grid(
    lights: &[LightInfo],
    directional: usize,
    local_vp: &[Mat4],
    light_rows: &mut Vec<[f32; 4]>,
    grid: &mut LightGrid,
    vp: &ViewParams<'_>,
    f: &mut FrameCb,
) {
    f.light_grid[3] = light_rows.len() as f32;
    for m in local_vp {
        light_rows.extend_from_slice(&bytemuck::cast::<[f32; 16], [[f32; 4]; 4]>(cb::mat(m)));
    }
    let spheres: Vec<(u32, Vec3, f32)> = lights
        .iter()
        .enumerate()
        .skip(directional)
        .map(|(i, l)| {
            let (c, r) = light_clusters::reach(l);
            (i as u32, c, r)
        })
        .collect();
    let [first, per_doubling] = grid.build(&spheres, &vp.view, &vp.proj);
    (f.light_grid[0], f.light_grid[1]) = (first, per_doubling);
    f.light_grid[2] = spheres.len() as f32;
}

/// A mesh draw of the main pass.
pub(super) struct Item {
    pub rec: usize,
    /// GPU mesh id, or a batch's for instance chunks (sort key).
    pub mesh: u64,
    pub mat: Arc<Material>,
    pub dist: f32,
    /// Custom shader (None: built-in Standard/Unlit).
    pub shader: Option<Arc<ShaderAsset>>,
}

/// The main pass's order of the draws.
pub(super) fn sort_items(opaque: &mut Vec<Item>, transparent: &mut Vec<Item>) {
    // Render queues first, as in Unity (a shader's Queue; built-in materials: Geometry, AlphaTest for cutout,
    // Transparent). Sorted on packed keys that end with the list position: the order of a stable sort, no Item
    // moves while sorting. Transparent objects back to front within a queue.
    let queue = |i: &Item| match &i.shader {
        Some(s) => s.queue.clamp(0, 65535) as u64,
        None if i.mat.blend_mode == 2 => 3000,
        None if i.mat.blend_mode == 1 => 2450,
        None => 2000,
    };
    let mut keys: Vec<u128> = transparent
        .iter()
        .enumerate()
        .map(|(k, it)| (queue(it) as u128) << 64 | ((!order_bits(it.dist) as u128) << 32) | k as u128)
        .collect();
    keys.sort_unstable();
    permute(transparent, &keys);
    // Opaque objects grouped by shader, material and mesh (fewer state changes; by address and id, through
    // their ranks), near to far within a group.
    let sp = |i: &Item| i.shader.as_ref().map_or(0, |s| Arc::as_ptr(s) as u64);
    let queue_ranks = Ranks::new(opaque.iter().map(queue));
    let shader_ranks = Ranks::new(opaque.iter().map(sp));
    let mat_ranks = Ranks::new(opaque.iter().map(|i| Arc::as_ptr(&i.mat) as u64));
    let mesh_ranks = Ranks::new(opaque.iter().map(|i| i.mesh));
    if queue_ranks.fits(4) && shader_ranks.fits(12) && mat_ranks.fits(24) && mesh_ranks.fits(24) {
        keys.clear();
        keys.extend(opaque.iter().enumerate().map(|(k, it)| {
            let group = queue_ranks.of(queue(it)) << 60
                | shader_ranks.of(sp(it)) << 48
                | mat_ranks.of(Arc::as_ptr(&it.mat) as u64) << 24
                | mesh_ranks.of(it.mesh);
            (group as u128) << 64 | (order_bits(it.dist) as u128) << 32 | k as u128
        }));
        keys.sort_unstable();
        permute(opaque, &keys);
    } else {
        opaque.sort_by(|a, b| {
            queue(a)
                .cmp(&queue(b))
                .then(sp(a).cmp(&sp(b)))
                .then((Arc::as_ptr(&a.mat) as usize).cmp(&(Arc::as_ptr(&b.mat) as usize)))
                .then(a.mesh.cmp(&b.mesh))
                .then(a.dist.total_cmp(&b.dist))
        });
    }
}

/// The constants of material `mat` but for those its textures set (which maps it has).
pub(super) fn material_cb(mat: &Material) -> MaterialCb {
    let mut m = MaterialCb::zeroed();
    m.color = cb::color(mat.color);
    m.emission = cb::color(mat.emission);
    m.misc = [mat.specular, mat.shininess, if mat.shader == "Unlit" { 1.0 } else { 0.0 }, 0.0];
    m.tiling = [mat.tiling.x, mat.tiling.y, 0.0, 0.0];
    m.misc2 = [mat.blend_mode as f32, mat.cutoff, 0.0, 0.0];
    m.misc4 =
        [clamp(mat.metallic, 0.0, 1.0), clamp(mat.roughness, 0.0, 1.0), clamp(mat.occlusion_strength, 0.0, 1.0), 0.0];
    m
}

/// The constants of one mesh draw: `instanced` ones take their matrices from the instance stream; `fade`: the LOD
/// cross-fade and whether it is inverted; `lightmap_st`: the scale and offset of the object's lightmap rectangle.
pub(super) fn object_cb(
    instanced: bool,
    world: &Mat4,
    normal: &Mat4,
    tint: Color,
    (fade, invert): (f32, bool),
    receive: bool,
    lightmap_st: Option<[f32; 4]>,
) -> ObjectCb {
    let mut o = ObjectCb::zeroed();
    if instanced {
        o.world = cb::mat(&Mat4::IDENTITY);
        o.world_inv_t = cb::mat(&Mat4::IDENTITY);
    } else {
        o.world = cb::mat(world);
        o.world_inv_t = cb::mat(normal);
    }
    o.tint = cb::color(tint);
    o.lod_fade = [
        fade,
        if invert { 1.0 } else { 0.0 },
        if receive { 0.0 } else { 1.0 },
        if lightmap_st.is_some() { 1.0 } else { 0.0 },
    ];
    if let Some(st) = lightmap_st {
        o.lightmap_st = st;
    }
    o
}

/// What an object draws, as a mesh, skinned mesh or terrain renderer.
pub(super) struct DrawSource {
    pub kind: DrawKind,
    pub layer: i32,
    pub slot: u32,
    pub mesh: Arc<Mesh>,
    /// None: the default material.
    pub mat: Option<Arc<Material>>,
    pub tint: Color,
    /// Alpha-blended objects cast no shadows.
    pub cast: bool,
    pub receive: bool,
    pub block: Option<Json>,
    pub keywords: Vec<String>,
    pub bones: Vec<ObjectId>,
}

/// What object `go` draws (None: nothing, or it is inactive).
pub(super) fn draw_source(db: &mut AssetDatabase, scene: &mut Scene, go: ObjectId) -> Option<DrawSource> {
    if !scene.active_in_hierarchy(go) {
        return None;
    }
    let (layer, slot) = scene.get(go).map(|g| (g.layer, g.transform_slot()))?;
    let enabled = |scene: &Scene, c: ObjectId| scene.component(c).is_some_and(|e| e.enabled);
    let mut block = None;
    let mut keywords = Vec::new();
    let mut bones = Vec::new();
    let (kind, mesh, mat, tint, cast, receive) = if let Some(mid) = scene.find_component::<MeshRenderer>(go)
        && enabled(scene, mid)
    {
        let mr = scene.get_as::<MeshRenderer>(mid).expect("found");
        if mr.property_block.as_object().is_some_and(|o| !o.is_empty()) {
            block = Some(mr.property_block.clone());
        }
        keywords = mr.keywords.clone();
        let mesh = db.load_mesh(&mr.mesh);
        (DrawKind::Mesh, mesh?, db.load_material(&mr.material), mr.tint, mr.cast_shadows, mr.receive_shadows)
    } else if let Some(sid) = scene.find_component::<SkinnedMeshRenderer>(go)
        && enabled(scene, sid)
    {
        let sm = scene.get_as::<SkinnedMeshRenderer>(sid).expect("found");
        // Bone references (`{"$ref": id}`), resolved once: an edit of the renderer makes the record again.
        let ref_id = |j: &Json| {
            let r = j.as_object()?.get("$ref")?;
            r.as_u64().map(|u| u as ObjectId).or_else(|| r.as_i64().map(|i| i as ObjectId))
        };
        bones = sm.bones.as_array().map_or_else(Vec::new, |a| a.iter().map(|b| ref_id(b).unwrap_or(0)).collect());
        let mesh = db.load_mesh(&sm.mesh)?;
        if mesh.bind_poses.is_empty() {
            return None;
        }
        let mat = db.load_material(&sm.material);
        (DrawKind::Skinned(sid), mesh, mat, sm.tint, sm.cast_shadows, sm.receive_shadows)
    } else if let Some(tid) = scene.find_component::<Terrain>(go)
        && enabled(scene, tid)
    {
        let terrain = scene.get_as_mut::<Terrain>(tid).expect("found");
        let mat_ref = terrain.material.clone();
        let mesh = db.terrain_mesh(tid, terrain);
        (DrawKind::Terrain(tid), mesh, db.load_material(&mat_ref), Color::WHITE, true, true)
    } else {
        return None;
    };
    let cast = cast && !mat.as_ref().is_some_and(|m| m.blend_mode == 2);
    Some(DrawSource { kind, layer, slot, mesh, mat, tint, cast, receive, block, keywords, bones })
}
