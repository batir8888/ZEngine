//! The frame's preparation every backend shares (backlog G-1): which lights and draws, in which order, with which
//! constants. Plain data in, plain data out; the backends only record their commands from it.

use super::light_clusters::{self, LightGrid};
use super::*;
use zengine_scene::SceneSettings;

/// The frame debugger's event of an object of the main pass, in pass `transparent` or not; `overlay`: an object of the
/// wireframe overlay.
#[allow(clippy::too_many_arguments)]
pub(super) fn object_event(
    name: &str,
    mesh: &Mesh,
    index_count: u32,
    mat: &Material,
    shader: Option<&ShaderAsset>,
    skinned: bool,
    lod_fading: bool,
    transparent: bool,
    overlay: bool,
    overdraw: bool,
    draw_mode: DrawMode,
) -> FrameEvent {
    let pass = if overlay {
        "Wireframe overlay"
    } else if transparent {
        "Transparent"
    } else {
        "Opaque"
    };
    const BLENDS: [&str; 3] = ["Opaque", "Cutout (alpha test)", "Alpha blend"];
    let blend = if overdraw { "Additive" } else { BLENDS[mat.blend_mode.clamp(0, 2) as usize] };
    let depth = if mat.blend_mode == 2 || overdraw { "Test, no write" } else { "Less, write" };
    let mut raster = if overdraw || overlay {
        "Forced (debug mode)".to_owned()
    } else if draw_mode == DrawMode::Wireframe {
        "Wireframe".to_owned()
    } else if mat.double_sided {
        "No cull".to_owned()
    } else {
        "Back-face cull".to_owned()
    };
    if lod_fading {
        raster += ", LOD dither";
    }
    let mut shader_name = format!("{}{}", mat.shader, if skinned { " (skinned)" } else { "" });
    let passes = shader.map_or(1, |s| s.forward_passes().count());
    if passes > 1 {
        shader_name += &format!(" ({passes} passes)");
    }
    FrameEvent {
        pass: pass.into(),
        name: name.to_owned(),
        mesh: mesh.name.clone(),
        material: mat.name.clone(),
        shader: shader_name,
        blend: blend.into(),
        depth: depth.into(),
        raster,
        triangles: (index_count / 3) as i32,
        vertices: mesh.vertices.len() as i32,
        ..Default::default()
    }
}

/// The name of the post-processing event: what the view asks for.
pub(super) fn post_effect_names(post: &PostSettings, lit: bool, gi: bool, ssr: bool) -> String {
    let mut effects = "tonemap".to_owned();
    for (on, name) in [
        (post.bloom, ", bloom"),
        (post.ssao && !gi, ", AO"),
        (gi, ", SSRTGI"),
        (post.dof, ", depth of field"),
        (post.motion_blur, ", motion blur"),
        (lit && ssr, ", SSR"),
        (lit && post.contact_shadows, ", contact shadows"),
        (lit && post.volumetric_lighting, ", volumetric lighting"),
    ] {
        if on {
            effects += name;
        }
    }
    effects
}

/// The camera's axes the billboards of particle systems turn along.
pub(super) fn billboard_cb(vp: &ViewParams<'_>) -> cb::BillboardCb {
    cb::BillboardCb {
        right: [vp.view.m[0][0], vp.view.m[1][0], vp.view.m[2][0], 0.0],
        up: [vp.view.m[0][1], vp.view.m[1][1], vp.view.m[2][1], 0.0],
    }
}

/// Appends one instance per visible particle of `sys`, whose object is at `world` (frustum-culled, backlog G-15.1).
pub(super) fn append_particles(
    particles: &[zengine_scene::components::Particle],
    size_end: f32,
    world_space: bool,
    world: &Mat4,
    frustum: &Frustum,
    out: &mut Vec<cb::ParticleInstance>,
) {
    out.reserve(particles.len());
    for p in particles {
        let t = clamp(p.age / p.lifetime, 0.0, 1.0);
        let half = 0.5 * p.size * lerp(1.0, size_end, t);
        let centre = if world_space { p.position } else { world.transform_point(p.position) };
        if !frustum.intersects_sphere(centre, half.abs() * 1.42) {
            continue;
        }
        let r = lerp(p.color0.r, p.color1.r, t);
        let g = lerp(p.color0.g, p.color1.g, t);
        let b = lerp(p.color0.b, p.color1.b, t);
        let a = lerp(p.color0.a, p.color1.a, t);
        out.push(cb::ParticleInstance {
            centre: [centre.x, centre.y, centre.z, half],
            color: [cb::gamma_to_linear(r), cb::gamma_to_linear(g), cb::gamma_to_linear(b), a],
            angle: p.rotation * DEG2RAD,
        });
    }
}

/// The camera and scene colours of the frame constants.
pub(super) fn view_constants(f: &mut FrameCb, vp: &ViewParams<'_>, st: &SceneSettings) {
    let view_proj = vp.view * vp.proj;
    f.view_proj = cb::mat(&view_proj);
    f.inv_view_proj = cb::mat(&view_proj.inverse());
    let fwd = vp.view.inverse().transform_dir(Vec3::FORWARD).normalize();
    f.camera_fwd = [fwd.x, fwd.y, fwd.z, 0.0];
    f.camera_pos = [vp.camera_pos.x, vp.camera_pos.y, vp.camera_pos.z, 1.0];
    f.ambient = cb::color_linear(st.ambient);
    f.sky_top = cb::color_sqrt_linear(st.sky_top);
    f.sky_horizon = cb::color_sqrt_linear(st.sky_horizon);
    f.sky_ground = cb::color_sqrt_linear(st.sky_ground);
}

/// Computes normalized cascade split fractions in `(0, 1]` for `count` cascades spanning `[d0, max_d]`.
/// When `lambda <= 0.0`, uses backward-compatible preset splits for `max_d <= 250.0` and automatically switches to
/// open-world PSSM (`lambda = 0.92`) beyond `250.0` so 1+ km worlds keep crisp near shadows.
pub(super) fn cascade_split_fractions(count: usize, d0: f32, max_d: f32, lambda: f32) -> SmallVec<[f32; 4]> {
    let count = count.clamp(1, SHADOW_CASCADES);
    if count == 1 {
        return smallvec![1.0];
    }
    let effective_lambda = if lambda > 0.0 {
        Some(lambda.clamp(0.0, 1.0))
    } else if max_d > 250.0 {
        Some(0.92)
    } else {
        None
    };
    let Some(l) = effective_lambda else {
        let presets: &[f32] = match count {
            2 => &[0.333, 1.0],
            3 => &[0.15, 0.4, 1.0],
            _ => &[0.067, 0.2, 0.467, 1.0],
        };
        return SmallVec::from_slice(presets);
    };
    let span = (max_d - d0).max(1e-4);
    let near = d0.max(span * 0.004).min(max_d * 0.5).max(1e-3);
    let ratio = (max_d / near).max(1.0);
    let mut out = SmallVec::with_capacity(count);
    for i in 1..=count {
        let p = i as f32 / count as f32;
        let log_d = near * ratio.powf(p);
        let lin_d = d0 + span * p;
        let d = log_d * l + lin_d * (1.0 - l);
        out.push(((d - d0) / span).clamp(0.0, 1.0));
    }
    if let Some(last) = out.last_mut() {
        *last = 1.0;
    }
    out
}

/// The directional shadow cascades of `vp` for a light shining along `light_dir` (normalized): the view-projection of
/// each, with the cascade constants of `f` filled. One map fitted to the whole scene when the view is not split.
pub(super) fn cascades(vp: &ViewParams<'_>, light_dir: Vec3, scene_bounds: &Aabb, f: &mut FrameCb) -> Vec<Mat4> {
    let count = vp.shadow_cascades.clamp(1, SHADOW_CASCADES as i32) as usize;
    let up = if light_dir.y.abs() > 0.98 { Vec3::RIGHT } else { Vec3::UP };
    let scene_radius = scene_bounds.extents().length().max(1.0);
    // Camera frustum: the four corner rays from the near to the far plane, and the view direction.
    let inv_vp = (vp.view * vp.proj).inverse();
    let inv_proj = vp.proj.inverse();
    let mut near_c = [Vec3::ZERO; 4];
    let mut far_c = [Vec3::ZERO; 4];
    let mut view_near = [Vec3::ZERO; 4];
    let mut view_far = [Vec3::ZERO; 4];
    let reversed = vp.proj.m[2][2] <= 0.0;
    let (zn, zf) = if reversed { (1.0, 0.0) } else { (0.0, 1.0) };
    for i in 0..4 {
        let (x, y) = (if i & 1 != 0 { 1.0 } else { -1.0 }, if i & 2 != 0 { 1.0 } else { -1.0 });
        near_c[i] = inv_vp.project(Vec3::new(x, y, zn));
        far_c[i] = inv_vp.project(Vec3::new(x, y, zf));
        view_near[i] = inv_proj.project(Vec3::new(x, y, zn));
        view_far[i] = inv_proj.project(Vec3::new(x, y, zf));
    }
    let fwd =
        ((far_c[0] + far_c[1] + far_c[2] + far_c[3]) - (near_c[0] + near_c[1] + near_c[2] + near_c[3])).normalize();
    let d0 = (near_c[0] - vp.camera_pos).dot(fwd);
    let d1 = (far_c[0] - vp.camera_pos).dot(fwd);
    let max_d = vp.shadow_distance.min(d1);
    // Written so that NaN distances also take the single-map path.
    #[allow(clippy::neg_cmp_op_on_partial_ord)]
    let degenerate = !(d1 > d0 + 1e-4) || !(max_d > d0);
    if count == 1 || degenerate {
        // One map fitted to the whole scene.
        let center = scene_bounds.center();
        let r = scene_radius;
        let view = Mat4::look_at_lh(center - light_dir * (r * 2.0), center, up);
        let vpm = view * Mat4::ortho_lh(r * 2.0, r * 2.0, 0.1, r * 4.0);
        f.cascade_vp[0] = cb::mat(&vpm);
        f.cascade_splits[0] = 3.0e38;
        f.cascade_texel[0] = 0.02; // normal offset 0.03, as before
        f.cascade_params[0] = 1.0;
        f.cascade_extent[0] = r * 2.0;
        f.cascade_depth[0] = r * 4.0 - 0.1;
        f.light_view_proj = cb::mat(&vpm);
        return vec![vpm];
    }
    let fractions = cascade_split_fractions(count, d0, max_d, vp.shadow_split_lambda);
    let light_rot = Mat4::look_at_lh(Vec3::ZERO, light_dir, up); // light space without translation
    let light_rot_inv = light_rot.inverse();
    let stable_scene_r = (scene_radius / 32.0).ceil() * 32.0;
    let mut prev = d0;
    let mut out = Vec::with_capacity(fractions.len());
    for (c, &fraction) in fractions.iter().enumerate() {
        let slice_far = d0 + (max_d - d0) * fraction;
        let t0 = (prev - d0) / (d1 - d0);
        let t1 = (slice_far - d0) / (d1 - d0);
        let mut pts = [Vec3::ZERO; 8];
        let mut v_pts = [Vec3::ZERO; 8];
        for i in 0..4 {
            let ray = far_c[i] - near_c[i];
            pts[i] = near_c[i] + ray * t0;
            pts[i + 4] = near_c[i] + ray * t1;
            let v_ray = view_far[i] - view_near[i];
            v_pts[i] = view_near[i] + v_ray * t0;
            v_pts[i + 4] = view_near[i] + v_ray * t1;
        }
        let mut center = pts.iter().fold(Vec3::ZERO, |a, &p| a + p) * (1.0 / 8.0);
        // Compute cascade bounding sphere radius in view space so texel size never pops when rotating the camera.
        let v_center = v_pts.iter().fold(Vec3::ZERO, |a, &p| a + p) * (1.0 / 8.0);
        let mut r = v_pts.iter().map(|&p| (p - v_center).length()).fold(0.0, f32::max);
        r = (r * 16.0).ceil() / 16.0;
        let texel = 2.0 * r / vp.config.shadow_resolution.max(256) as f32;
        // Stable cascades: the centre moves in whole shadow texels across the light's view plane.
        let mut lc = light_rot.transform_point(center);
        lc.x = (lc.x / texel).floor() * texel;
        lc.y = (lc.y / texel).floor() * texel;
        center = light_rot_inv.transform_point(lc);
        // Casters between the light and the slice count too: pull back by one scene radius so every caster inside
        // `scene_bounds` is captured without wasting half the cascade depth range on empty space.
        let raw_back = r + stable_scene_r + (center - scene_bounds.center()).length();
        let back = (raw_back / 32.0).ceil() * 32.0;
        let view = Mat4::look_at_lh(center - light_dir * back, center, up);
        let vpm = view * Mat4::ortho_lh(r * 2.0, r * 2.0, 0.1, back + r);
        f.cascade_vp[c] = cb::mat(&vpm);
        f.cascade_splits[c] = slice_far;
        f.cascade_texel[c] = texel;
        f.cascade_extent[c] = r * 2.0;
        f.cascade_depth[c] = back + r - 0.1;
        out.push(vpm);
        prev = slice_far;
    }
    f.cascade_params[0] = count as f32;
    f.cascade_params[1] = vp.config.cascade_blend_fraction.clamp(0.0, 0.5);
    f.light_view_proj = f.cascade_vp[0];
    out
}

/// What of local light `l` decides its shadow, the start of a slice's signature.
pub(super) fn local_light_hash(l: &LightInfo) -> rustc_hash::FxHasher {
    use std::hash::{Hash, Hasher};
    let mut h = rustc_hash::FxHasher::default();
    l.light_type.hash(&mut h);
    h.write(bytemuck::cast_slice(&[l.pos.x, l.pos.y, l.pos.z, l.range, l.dir.x, l.dir.y, l.dir.z, l.spot_half]));
    h
}

/// Shadow slices a local light takes: six faces of a point light, one of a spot light.
pub(super) fn local_slices_of(l: &LightInfo) -> usize {
    if l.light_type == 1 { 6 } else { 1 }
}

/// The spot and point lights (indices into `lights`) that get local shadow slices, while slices last: those reaching
/// the view, the most significant first. `holders` are the lights that had slices: one keeps them against slightly
/// better ones, so that shadows do not come and go as lights trade places; they become the chosen ones.
pub(super) fn local_shadow_lights(
    lights: &[LightInfo],
    frustum: &Frustum,
    camera: Vec3,
    holders: &mut FastSet<ObjectId>,
    max_slices: usize,
) -> Vec<usize> {
    let cap = max_slices.clamp(1, LOCAL_SHADOW_SLICES);
    let mut candidates: Vec<usize> = (0..lights.len())
        .filter(|&i| {
            let l = &lights[i];
            l.light_type != 0
                && l.shadows
                && l.strength > 0.0
                && l.range > 0.0
                && frustum.intersects_sphere(l.pos, l.range)
        })
        .collect();
    let worth = |l: &LightInfo| {
        let held = l.id.is_some_and(|id| holders.contains(&id));
        light_clusters::significance(l, camera) * if held { 1.25 } else { 1.0 }
    };
    candidates.sort_by(|&a, &b| worth(&lights[b]).total_cmp(&worth(&lights[a])));
    let (mut held, mut chosen, mut budget) = (FastSet::default(), Vec::new(), 0);
    for i in candidates {
        let need = local_slices_of(&lights[i]);
        if budget + need > cap {
            continue;
        }
        budget += need;
        chosen.push(i);
        held.extend(lights[i].id);
    }
    *holders = held;
    chosen
}

/// Puts the `chosen` lights into slices of the local shadow map: each where it was before (`slices`: the light each
/// slice held) if it still can be (its shadow may not need drawing again), the others into the free slices. Returns
/// the slices in use.
pub(super) fn place_local_shadows(
    slices: &[Option<ObjectId>; LOCAL_SHADOW_SLICES],
    lights: &mut [LightInfo],
    chosen: &[usize],
) -> usize {
    let mut used = [false; LOCAL_SHADOW_SLICES];
    let mut rest = Vec::new();
    for &i in chosen {
        let (n, id) = (local_slices_of(&lights[i]), lights[i].id);
        let before = id.and_then(|id| slices.iter().position(|s| *s == Some(id)));
        match before {
            Some(s) if s + n <= LOCAL_SHADOW_SLICES && (s..s + n).all(|k| !used[k] && slices[k] == id) => {
                used[s..s + n].fill(true);
                lights[i].slice = s as i32;
            }
            _ => rest.push(i),
        }
    }
    for &i in &rest {
        let n = local_slices_of(&lights[i]);
        match (0..=LOCAL_SHADOW_SLICES - n).find(|&s| used[s..s + n].iter().all(|u| !u)) {
            Some(s) => {
                used[s..s + n].fill(true);
                lights[i].slice = s as i32;
            }
            None => {
                // Too scattered for this light: all of them in a row again.
                let mut s = 0;
                for &i in chosen {
                    lights[i].slice = s as i32;
                    s += local_slices_of(&lights[i]);
                }
                return s;
            }
        }
    }
    used.iter().rposition(|&u| u).map_or(0, |s| s + 1)
}

/// The view-projections of the shadow faces of local light `l` (+X, -X, +Y, -Y, +Z, -Z of a point light; the cone of a
/// spot light), with its `texel_per_dist` set.
pub(super) fn local_faces(l: &mut LightInfo, local_shadow_size: u32) -> SmallVec<[Mat4; 6]> {
    let size = local_shadow_size.max(64) as f32;
    const MARGIN: f32 = 1.02; // faces overlap a little so that filtering stays inside them
    if l.light_type == 1 {
        const DIRS: [Vec3; 6] = [
            Vec3::RIGHT,
            Vec3::new(-1.0, 0.0, 0.0),
            Vec3::UP,
            Vec3::new(0.0, -1.0, 0.0),
            Vec3::FORWARD,
            Vec3::new(0.0, 0.0, -1.0),
        ];
        const UPS: [Vec3; 6] = [Vec3::UP, Vec3::UP, Vec3::new(0.0, 0.0, -1.0), Vec3::FORWARD, Vec3::UP, Vec3::UP];
        let proj = Mat4::perspective_fov_lh(2.0 * MARGIN.atan(), 1.0, 0.05, l.range);
        l.texel_per_dist = 2.0 * MARGIN / size;
        (0..6).map(|face| Mat4::look_at_lh(l.pos, l.pos + DIRS[face], UPS[face]) * proj).collect()
    } else {
        let dir = l.dir.normalize();
        let up = if dir.y.abs() > 0.98 { Vec3::RIGHT } else { Vec3::UP };
        let tan_half = l.spot_half.tan() * MARGIN;
        let proj = Mat4::perspective_fov_lh(2.0 * tan_half.atan(), 1.0, 0.05, l.range);
        l.texel_per_dist = 2.0 * tan_half / size;
        smallvec![Mat4::look_at_lh(l.pos, l.pos + dir, up) * proj]
    }
}

/// Full-size shader constants, retained per renderer. The inactive tail always reads as zero.
#[derive(Default)]
pub(super) struct LightRows {
    pub rows: Vec<[f32; 4]>,
    pub used: usize,
    cluster_lights: Vec<light_clusters::ClusterLight>,
}

impl LightRows {
    fn reset(&mut self) {
        self.rows.resize(light_clusters::LIGHT_ROWS_MAX, [0.; 4]);
        self.rows[..self.used].fill([0.; 4]);
        self.used = 0;
    }

    fn append(&mut self, data: &[[f32; 4]]) {
        let end = self.used + data.len();
        self.rows[self.used..end].copy_from_slice(data);
        self.used = end;
    }
}

/// A row per property of every light, and the first lights
/// with the light counts in the frame constants; `do_shadow`: the first light casts the directional shadow. `grid`:
/// the shaders find the point and spot lights in the light grid ([`light_grid`]) and visit only the directional ones
/// in a plain loop; without it (WebGL 2) the loop visits every light of the constants.
pub(super) fn light_rows(
    lights: &[LightInfo],
    do_shadow: bool,
    grid: bool,
    light_rows: &mut LightRows,
    shadow_size: u32,
    local_shadow_size: u32,
    f: &mut FrameCb,
) -> usize {
    let s_size = shadow_size.max(64) as f32;
    let ls_size = local_shadow_size.max(64) as f32;
    light_rows.reset();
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
            soft = [l.soft, 0.05, l.range, l.texel_per_dist * ls_size * 0.5];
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
        if grid {
            light_rows.append(&rows);
        }
        if i < cb::MAX_LIGHTS {
            [f.light_pos[i], f.light_color[i], f.light_dir[i], f.light_shadow[i], f.light_soft[i], f.light_cone[i]] =
                rows;
        }
    }
    let directional = lights.iter().filter(|l| l.light_type == 0).count();
    let visit = if grid { directional } else { lights.len() };
    f.params = [visit as f32, if do_shadow { 1.0 } else { 0.0 }, 1.0 / s_size, 0.0];
    for s in &mut f.light_shadow[lights.len().min(cb::MAX_LIGHTS)..] {
        s[0] = -1.0;
    }
    f.shadow_params[0] = 1.0 / ls_size;
    directional
}

/// The view-projections of the local shadow slices after `light_rows`, four rows each, and where they start.
pub(super) fn shadow_rows(local_vp: &[(Mat4, Option<usize>)], light_rows: &mut LightRows, f: &mut FrameCb) {
    f.light_grid[3] = light_rows.used as f32;
    for (m, _) in local_vp {
        light_rows.append(&bytemuck::cast::<[f32; 16], [[f32; 4]; 4]>(cb::mat(m)));
    }
}

/// The rest of the light buffer and the light grid: the view-projections of the local shadow slices go after the
/// lights' rows, the point and spot lights (after the `directional` ones) into `grid` for `vp`, with where they are
/// in the frame constants.
pub(super) fn light_grid(
    lights: &[LightInfo],
    directional: usize,
    local_vp: &[(Mat4, Option<usize>)],
    light_rows: &mut LightRows,
    grid: &mut LightGrid,
    vp: &ViewParams<'_>,
    f: &mut FrameCb,
) {
    shadow_rows(local_vp, light_rows, f);
    let cluster_lights = &mut light_rows.cluster_lights;
    cluster_lights.clear();
    cluster_lights.extend(
        lights.iter().enumerate().skip(directional).map(|(i, l)| light_clusters::ClusterLight::from_light(i as u32, l)),
    );
    let [first, per_doubling] = grid.build(cluster_lights, &vp.view, &vp.proj);
    (f.light_grid[0], f.light_grid[1]) = (first, per_doubling);
    f.light_grid[2] = cluster_lights.len() as f32;
}

/// A mesh draw of the main pass.
pub(super) struct Item<'a> {
    pub rec: usize,
    /// GPU mesh id, or a batch's for instance chunks (sort key).
    pub mesh: u64,
    /// The record's material (or the default one), borrowed: no reference count per draw and frame.
    pub mat: &'a Arc<Material>,
    pub dist: f32,
    /// Custom shader (None: built-in Standard/Unlit).
    pub shader: Option<Arc<ShaderAsset>>,
    /// Opaque built-in materials: rank of the record's group (queue, material, mesh) among the draw list's, kept
    /// across frames; [`NO_GROUP`] for the others.
    pub group: u32,
}

/// [`Item::group`] of items grouped while sorting.
pub(super) const NO_GROUP: u32 = u32::MAX;

/// The render queue of a built-in material (Geometry, AlphaTest for cutout, Transparent).
pub(super) fn builtin_queue(mat: &Material) -> u64 {
    match mat.blend_mode {
        2 => 3000,
        1 => 2450,
        _ => 2000,
    }
}

/// Reusable scratch buffers for [`sort_items_with_scratch`] (avoids ~10 container allocations per view, G-14.4).
#[derive(Default)]
pub(super) struct SortScratch {
    opaque_spare: Vec<Item<'static>>,
    transparent_spare: Vec<Item<'static>>,
    trans_keys: Vec<u128>,
    of_rank: Vec<u32>,
    keys: Vec<(u64, usize, usize, u64)>,
    group_of: FastMap<(u64, usize, usize, u64), u32>,
    groups: Vec<u32>,
    sorted: Vec<((u64, usize, usize, u64), u32)>,
    rank: Vec<u32>,
    start: Vec<u32>,
    fill: Vec<u32>,
    order: Vec<u64>,
}

/// Swap the previous storage with the ordered output. Option lets the sort move
/// shader handles once without cloning or extending their lifetime.
fn permute<'a>(items: &mut Vec<Item<'a>>, order: impl Iterator<Item = usize>, spare: &mut Vec<Item<'static>>) {
    if items.len() < 2 {
        return;
    }
    let mut old: Vec<Option<Item<'a>>> = std::mem::take(items).into_iter().map(Some).collect();
    *items = std::mem::take(spare);
    items.extend(order.map(|k| old[k].take().expect("each position once")));
    *spare = cleared(old);
}

/// The main pass's order of the draws (allocating fresh scratch; tests and one-off callers).
#[cfg(test)]
pub(super) fn sort_items(opaque: &mut Vec<Item>, transparent: &mut Vec<Item>) {
    let mut scratch = SortScratch::default();
    sort_items_with_scratch(opaque, transparent, &mut scratch);
}

/// The main pass's order of the draws, reusing `scratch` buffers across views and frames (`G-14.4`).
pub(super) fn sort_items_with_scratch(opaque: &mut Vec<Item>, transparent: &mut Vec<Item>, s: &mut SortScratch) {
    // Render queues first, as in Unity (a shader's Queue; built-in materials: Geometry, AlphaTest for cutout,
    // Transparent). Sorted on packed keys that end with the list position: the order of a stable sort, no Item
    // moves while sorting. Transparent objects back to front within a queue.
    let queue = |i: &Item| match &i.shader {
        Some(sh) => sh.queue.clamp(0, 65535) as u64,
        None => builtin_queue(i.mat),
    };
    s.trans_keys.clear();
    s.trans_keys.extend(
        transparent
            .iter()
            .enumerate()
            .map(|(k, it)| (queue(it) as u128) << 64 | ((!order_bits(it.dist) as u128) << 32) | k as u128),
    );
    s.trans_keys.sort_unstable();
    permute(transparent, s.trans_keys.iter().map(|&k| k as u32 as usize), &mut s.transparent_spare);
    if opaque.is_empty() {
        return;
    }
    // Opaque objects grouped by queue, shader, material and mesh (fewer state changes; shaders and materials by
    // address), near to far within a group. Items of built-in materials bring their group's rank in the draw list
    // (looked up by rank: built-in groups sort first in their queue, in rank order); the others' groups through a map
    // (a few groups, often in runs). Then the groups in order, a counting sort by group, and each group by distance
    // and list position.
    let sp = |i: &Item| i.shader.as_ref().map_or(0, |sh| Arc::as_ptr(sh) as usize);
    let ranks = opaque.iter().map(|it| it.group).filter(|&g| g != NO_GROUP).max().map_or(0, |g| g as usize + 1);
    s.of_rank.clear();
    s.of_rank.resize(ranks, u32::MAX);
    s.keys.clear();
    s.group_of.clear();
    s.groups.clear();
    s.groups.reserve(opaque.len());
    let mut last = None;
    for it in opaque.iter() {
        let g = if it.group != NO_GROUP {
            let slot = &mut s.of_rank[it.group as usize];
            if *slot == u32::MAX {
                *slot = s.keys.len() as u32;
                s.keys.push((queue(it), 0, it.group as usize, 0));
            }
            *slot
        } else {
            // After the ranked ones of the queue (a custom shader that did not load has no address).
            let key = (queue(it), sp(it).max(1), Arc::as_ptr(it.mat) as usize, it.mesh);
            match last {
                Some((k, g)) if k == key => g,
                _ => {
                    let g = *s.group_of.entry(key).or_insert_with(|| {
                        s.keys.push(key);
                        s.keys.len() as u32 - 1
                    });
                    last = Some((key, g));
                    g
                }
            }
        };
        s.groups.push(g);
    }
    s.sorted.clear();
    s.sorted.extend(s.keys.iter().copied().zip(0u32..));
    s.sorted.sort_unstable();
    let n_groups = s.sorted.len();
    s.rank.clear();
    s.rank.resize(n_groups, 0);
    for (r, &(_, g)) in s.sorted.iter().enumerate() {
        s.rank[g as usize] = r as u32;
    }
    s.start.clear();
    s.start.resize(n_groups + 1, 0);
    for g in &mut s.groups {
        *g = s.rank[*g as usize];
        s.start[*g as usize + 1] += 1;
    }
    for r in 0..n_groups {
        s.start[r + 1] += s.start[r];
    }
    s.fill.clear();
    s.fill.extend_from_slice(&s.start);
    s.order.clear();
    s.order.resize(opaque.len(), 0);
    for (k, (&g, it)) in s.groups.iter().zip(opaque.iter()).enumerate() {
        let at = &mut s.fill[g as usize];
        s.order[*at as usize] = (order_bits(it.dist) as u64) << 32 | k as u64;
        *at += 1;
    }
    for &[start, end] in s.start.array_windows() {
        s.order[start as usize..end as usize].sort_unstable();
    }
    permute(opaque, s.order.iter().map(|&k| k as u32 as usize), &mut s.opaque_spare);
}

/// The constants of material `mat` but for those its textures set (which maps it has).
pub(super) fn material_cb(mat: &Material) -> MaterialCb {
    let mut m = MaterialCb::zeroed();
    if let Some(style) = mat.style {
        m.style = style.uniforms();
    }
    m.color = cb::color_linear(mat.color);
    m.emission = cb::color_linear(mat.emission);
    m.misc = [mat.specular, 0.0, if mat.shader == "Unlit" { 1.0 } else { 0.0 }, 0.0];
    m.tiling = [mat.tiling.x, mat.tiling.y, mat.detail_tiling.x, mat.detail_tiling.y];
    m.misc2 = [mat.blend_mode as f32, mat.cutoff, mat.uv1_maps as f32, 0.0];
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
        let has_morphs =
            !mr.blend_shape_weights.is_empty() && mesh.as_ref().is_some_and(|m| !m.blend_shapes.is_empty());
        let kind = if mr.deformer.is_some() || mr.cloth_deformer.is_some() || has_morphs {
            DrawKind::DeformedMesh(mid)
        } else {
            DrawKind::Mesh
        };
        (kind, mesh?, db.load_material(&mr.material), mr.tint, mr.cast_shadows, mr.receive_shadows)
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
        // The draw list resolves each visible primitive's material and tint separately.
        (DrawKind::Skinned(sid), mesh, None, sm.tint, sm.cast_shadows, sm.receive_shadows)
    } else if let Some(tid) = scene.find_component::<Terrain>(go)
        && enabled(scene, tid)
    {
        let terrain = scene.get_as_mut::<Terrain>(tid).expect("found");
        let mat_ref = terrain.material.clone();
        let splat_mat = if !terrain.splatmap.is_empty() {
            let mut props = serde_json::Map::new();
            props.insert("_SplatMap".into(), serde_json::json!(terrain.splatmap));
            for i in 0..4 {
                if !terrain.layer_albedo[i].is_empty() {
                    props.insert(format!("_Layer{i}Albedo"), serde_json::json!(terrain.layer_albedo[i]));
                }
                if !terrain.layer_normal[i].is_empty() {
                    props.insert(format!("_Layer{i}Normal"), serde_json::json!(terrain.layer_normal[i]));
                }
            }
            props.insert("_LayerTile".into(), serde_json::json!(terrain.layer_tile));
            props.insert("_LayerRoughness".into(), serde_json::json!(terrain.layer_roughness));
            props.insert("_LayerMetallic".into(), serde_json::json!(terrain.layer_metallic));
            props.insert("_UvRepeat".into(), serde_json::json!(terrain.uv_repeat.max(1e-4)));
            props.insert(
                "_AntiTilingParams".into(),
                serde_json::json!([
                    terrain.anti_tiling.clamp(0.0, 1.0),
                    terrain.macro_scale.max(1e-3),
                    terrain.macro_strength.clamp(0.0, 1.0),
                    0.0
                ]),
            );
            props.insert(
                "_SlopeParams".into(),
                serde_json::json!([
                    terrain.slope_blend.clamp(0.0, 1.0),
                    terrain.slope_start.clamp(0.0, 1.0),
                    terrain.slope_end.clamp(0.0, 1.0),
                    terrain.slope_layer.clamp(0, 3) as f32
                ]),
            );
            props.insert(
                "_HeightParams".into(),
                serde_json::json!([
                    terrain.height_blend.clamp(0.0, 1.0),
                    terrain.height_start.clamp(0.0, 1.0),
                    terrain.height_end.clamp(0.0, 1.0),
                    terrain.height_layer.clamp(0, 3) as f32
                ]),
            );
            props.insert("_TerrainHeight".into(), serde_json::json!(terrain.size.y.max(1e-4)));
            Some(Arc::new(Material {
                name: "TerrainSplat".into(),
                shader: crate::shaders::BUILTIN_TERRAIN_SPLAT_REF.into(),
                shader_properties: serde_json::Value::Object(props),
                ..Default::default()
            }))
        } else {
            None
        };
        let mesh = db.terrain_mesh(tid, terrain);
        let mat = splat_mat.or_else(|| db.load_material(&mat_ref));
        (DrawKind::Terrain(tid), mesh, mat, Color::WHITE, true, true)
    } else {
        return None;
    };
    let cast = cast && !mat.as_ref().is_some_and(|m| m.blend_mode == 2);
    Some(DrawSource { kind, layer, slot, mesh, mat, tint, cast, receive, block, keywords, bones })
}

/// The constants of a post-processing pass: `flags` say whether bloom, ambient occlusion and depth of field are on,
/// `blur` is the source's texel size and the blur direction, `time` advances per frame (film grain) and `ssr` says
/// whether the composite blends reflections.
pub(super) fn post_constants(
    vp: &ViewParams<'_>,
    rt: &RenderTarget,
    flags: (bool, bool, bool),
    blur: (f32, f32, f32, f32),
    time: f32,
    ssr: bool,
) -> cb::PostCb {
    let post = &vp.post;
    let (bloom, ao, dof) = flags;
    let (tx, ty, dx, dy) = blur;
    let view_proj = vp.view * vp.proj;
    let prev = if rt.has_prev { rt.prev_view_proj } else { view_proj };
    let fwd = Vec3::new(vp.view.m[0][2], vp.view.m[1][2], vp.view.m[2][2]).normalize();
    let flag = |b: bool| if b { 1.0 } else { 0.0 };
    let mut p = cb::PostCb::zeroed();
    p.v = [
        post.exposure,
        post.bloom_intensity,
        post.vignette,
        post.tonemap as f32,
        post.saturation,
        post.contrast,
        post.bloom_threshold,
        flag(bloom),
        tx,
        ty,
        dx,
        dy,
        flag(dof),
        post.focus_distance,
        post.focus_range.max(0.01),
        post.dof_max_blur,
        if post.motion_blur && rt.has_prev { post.motion_blur_intensity } else { 0.0 },
        flag(ao),
        post.ssao_intensity,
        post.ssao_radius,
        post.chromatic_aberration,
        post.grain,
        time,
        post.hue_shift,
        post.color_filter.r,
        post.color_filter.g,
        post.color_filter.b,
        post.temperature,
        post.tint,
        vp.camera_pos.x,
        vp.camera_pos.y,
        vp.camera_pos.z,
        fwd.x,
        fwd.y,
        fwd.z,
        flag(ssr),
        rt.width as f32,
        rt.height as f32,
        flag(post.auto_exposure),
        flag(post.ssr_half),
    ];
    p.inv_view_proj = cb::mat(&view_proj.inverse());
    p.view_proj = cb::mat(&view_proj);
    p.prev_view_proj = cb::mat(&prev);
    let ssr_base = vp.config.ssr_steps.clamp(8, 128) as f32;
    let ssr_steps = if post.ssr_half { (ssr_base * (2.0 / 3.0)).round().max(8.0) } else { ssr_base };
    p.p10 = [post.ssr_intensity, post.ssr_max_distance.max(0.1), post.ssr_thickness.max(0.001), ssr_steps];
    p.p15 = [
        post.lens_distortion,
        post.lens_distortion_scale.max(0.01),
        post.lens_distortion_center.x,
        post.lens_distortion_center.y,
    ];
    p.p16 = [
        flag(post.contact_shadows),
        post.contact_shadow_length.max(0.05),
        vp.config.contact_shadow_thickness.clamp(0.005, 1.0),
        post.contact_shadow_strength.clamp(0.0, 1.0),
    ];
    p
}

/// One frame of screen-space global illumination's history (see [`gi_frame`]).
pub(super) struct GiFrame {
    /// Frames traced before (varies the rays).
    pub(super) frame: u32,
    /// Whether last frame's result can be read.
    pub(super) usable: bool,
    /// The pairs of textures read and written.
    pub(super) read: [View; 2],
    pub(super) write: [View; 2],
}

/// The next frame of the history in `slot` of a trace of `size` (made with `make` at another size): its result is only
/// good for the camera it was accumulated from, and only with last frame's view (`has_prev`).
pub(super) fn gi_frame<E>(
    slot: &mut Option<crate::target::GiHistory>,
    vp: &ViewParams<'_>,
    has_prev: bool,
    (w, h): (u32, u32),
    mut make: impl FnMut() -> Result<View, E>,
) -> Result<GiFrame, E> {
    let history = match slot {
        Some(history) if (history.width, history.height) == (w, h) => history,
        slot => slot.insert(crate::target::GiHistory {
            textures: [[make()?, make()?], [make()?, make()?]],
            width: w,
            height: h,
            current: 0,
            camera: vp.history,
            frames: 0,
        }),
    };
    if history.camera != vp.history {
        history.camera = vp.history;
        history.frames = 0;
    }
    let usable = vp.post.ssrtgi_denoise && has_prev && history.frames > 0;
    let frame = history.frames;
    history.frames = history.frames.wrapping_add(1).max(1);
    let read = history.current;
    let write = 1 - read;
    history.current = write;
    let [read, write] = [read, write].map(|k| history.textures[k].clone());
    Ok(GiFrame { frame, usable, read, write })
}

/// The constants of screen-space global illumination's passes (`PostCb::gi`) for frame `g` of a trace of `size`, the
/// spatial filter reaching `spread` texels.
pub(super) fn gi_constants(vp: &ViewParams<'_>, g: &GiFrame, (w, h): (u32, u32), spread: f32) -> [f32; 16] {
    let post = &vp.post;
    let (_, rays, steps) = post.ssrtgi_quality();
    let m = &vp.proj.m;
    let flag = |b: bool| if b { 1.0 } else { 0.0 };
    [
        m[2][2],
        m[3][2],
        flag(m[2][3] == 0.0),
        g.frame as f32,
        post.ssrtgi_radius.max(0.01),
        post.ssrtgi_thickness.max(0.001),
        rays as f32,
        steps as f32,
        post.ssrtgi_ao_intensity.max(0.0),
        post.ssrtgi_gi_intensity.max(0.0),
        flag(post.ssrtgi_bent_normals),
        flag(g.usable),
        w as f32,
        h as f32,
        spread,
        if vp.auto_lighting { vp.config.gi_brightest_clamp.clamp(0.5, 64.0) } else { 0.0 },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The opaque order is that of a stable sort by queue, shader, material, mesh and distance.
    #[test]
    fn shrinking_light_buffers_clear_unused_rows_without_reallocating() {
        let mut rows = LightRows::default();
        rows.reset();
        rows.append(&[[1.; 4]; 18]);
        let ptr = rows.rows.as_ptr();
        rows.reset();
        rows.append(&[[2.; 4]; 6]);
        assert_eq!(rows.rows.as_ptr(), ptr);
        assert_eq!(rows.used, 6);
        assert_eq!(&rows.rows[..6], &[[2.; 4]; 6]);
        assert!(rows.rows[6..].iter().all(|r| *r == [0.; 4]));
    }

    #[test]
    fn sort_items_groups_then_near_to_far() {
        let mats: Vec<Arc<Material>> =
            (0..3).map(|i| Arc::new(Material { blend_mode: i % 2, ..Default::default() })).collect();
        let mut seed = 7u32;
        let mut next = || {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            seed >> 8
        };
        let mut opaque: Vec<Item> = (0..2000)
            .map(|rec| {
                let mat = &mats[next() as usize % 3];
                Item { rec, mesh: next() as u64 % 5, mat, dist: (next() % 50) as f32, shader: None, group: NO_GROUP }
            })
            .collect();
        let queue = |i: &Item| if i.mat.blend_mode == 1 { 2450 } else { 2000 };
        let mut expected: Vec<&Item> = opaque.iter().collect();
        expected.sort_by(|a, b| {
            queue(a)
                .cmp(&queue(b))
                .then((Arc::as_ptr(a.mat) as usize).cmp(&(Arc::as_ptr(b.mat) as usize)))
                .then(a.mesh.cmp(&b.mesh))
                .then(a.dist.total_cmp(&b.dist))
        });
        let expected: Vec<usize> = expected.iter().map(|i| i.rec).collect();
        // The same with the groups' ranks of a draw list (dense, in the groups' order).
        let mut ranked: Vec<Item> = opaque.iter().map(|i| Item { shader: None, ..*i }).collect();
        let key = |i: &Item| (queue(i), Arc::as_ptr(i.mat) as usize, i.mesh);
        let mut all: Vec<_> = ranked.iter().map(key).collect();
        all.sort_unstable();
        all.dedup();
        for it in &mut ranked {
            it.group = all.binary_search(&key(it)).expect("listed") as u32;
        }
        sort_items(&mut opaque, &mut Vec::new());
        assert_eq!(opaque.iter().map(|i| i.rec).collect::<Vec<_>>(), expected);
        sort_items(&mut ranked, &mut Vec::new());
        assert_eq!(ranked.iter().map(|i| i.rec).collect::<Vec<_>>(), expected, "with ranks");
    }

    #[test]
    fn cascades_texel_size_is_invariant_to_camera_rotation() {
        let proj = Mat4::perspective_fov_lh(60.0_f32.to_radians(), 16.0 / 9.0, 0.1, 200.0);
        let bounds = Aabb { min: Vec3::new(-40.0, -40.0, -40.0), max: Vec3::new(40.0, 40.0, 40.0) };
        let light_dir = Vec3::new(0.4, -0.8, 0.4).normalize();
        let make_frame = |yaw: f32, pitch: f32, pos: Vec3| {
            let dir = Vec3::new(yaw.sin() * pitch.cos(), pitch.sin(), yaw.cos() * pitch.cos());
            let vp = ViewParams {
                view: Mat4::look_at_lh(pos, pos + dir, Vec3::UP),
                proj,
                camera_pos: pos,
                shadow_cascades: 4,
                shadow_distance: 80.0,
                ..Default::default()
            };
            let mut f: FrameCb = bytemuck::Zeroable::zeroed();
            cascades(&vp, light_dir, &bounds, &mut f);
            f
        };
        let base = make_frame(0.0, -0.2, Vec3::new(0.0, 5.0, -10.0));
        for step in 1..20 {
            let angle = step as f32 * 0.31;
            let moved = make_frame(angle, -0.15 + 0.05 * angle.sin(), Vec3::new(angle, 5.0, -10.0));
            assert_eq!(base.cascade_texel, moved.cascade_texel, "texel size changed at step {step}");
            assert_eq!(base.cascade_extent, moved.cascade_extent, "extent changed at step {step}");
        }
    }

    #[test]
    fn cascade_splits_1km_open_world_are_monotonic_and_crisp() {
        // Small scene keeps backward-compatible preset fractions.
        assert_eq!(cascade_split_fractions(4, 0.1, 150.0, 0.0).as_slice(), &[0.067, 0.2, 0.467, 1.0]);
        assert_eq!(cascade_split_fractions(3, 0.1, 80.0, 0.0).as_slice(), &[0.15, 0.4, 1.0]);
        assert_eq!(cascade_split_fractions(2, 0.1, 80.0, 0.0).as_slice(), &[0.333, 1.0]);

        // 1 km open world switches to PSSM automatically for crisp near shadows.
        let far = cascade_split_fractions(4, 0.1, 1000.0, 0.0);
        assert_eq!(far.len(), 4);
        assert!((far[3] - 1.0).abs() < 1e-6);
        for &[a, b] in far.array_windows() {
            assert!(a > 0.0 && a < b, "non-monotonic splits: {far:?}");
        }
        let c0_meters = 0.1 + (1000.0 - 0.1) * far[0];
        assert!(c0_meters < 50.0, "expected crisp near cascade (< 50 m), got {c0_meters:.2} m ({far:?})");

        // Explicit lambda works across any distance (lambda = 1.0 tighter than lambda = 0.5).
        let tight = cascade_split_fractions(4, 0.1, 500.0, 1.0);
        let even = cascade_split_fractions(4, 0.1, 500.0, 0.5);
        assert!(tight[0] < even[0], "expected lambda=1.0 ({tight:?}) tighter than lambda=0.5 ({even:?})");
        assert!((tight[3] - 1.0).abs() < 1e-6);
        assert!((even[3] - 1.0).abs() < 1e-6);
    }

    #[test]
    fn opaque_draws_before_cutout_in_sort_items() {
        let opaque_mat = Arc::new(Material { blend_mode: 0, ..Default::default() });
        let cutout_mat = Arc::new(Material { blend_mode: 1, double_sided: true, ..Default::default() });
        let mut opaque = vec![
            Item { rec: 0, mesh: 1, mat: &cutout_mat, dist: 1.0, shader: None, group: NO_GROUP },
            Item { rec: 1, mesh: 2, mat: &opaque_mat, dist: 50.0, shader: None, group: NO_GROUP },
            Item { rec: 2, mesh: 3, mat: &cutout_mat, dist: 2.0, shader: None, group: NO_GROUP },
            Item { rec: 3, mesh: 4, mat: &opaque_mat, dist: 10.0, shader: None, group: NO_GROUP },
        ];
        sort_items(&mut opaque, &mut Vec::new());
        let modes: Vec<i32> = opaque.iter().map(|it| it.mat.blend_mode).collect();
        assert_eq!(modes, vec![0, 0, 1, 1], "opaque must draw before cutout for Early-Z");
    }
}
