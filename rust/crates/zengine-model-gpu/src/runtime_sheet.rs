//! PBR preview of an isolated player instance. Share the camera framing and
//! coordinates of the modelling sheets, and keep the open scene untouched.
use image::RgbaImage;
use serde::Deserialize;
use zengine_anim::{character::Binding, instantiate_model, load_model, resolve_animation_path};
use zengine_assets::AssetDatabase;
use zengine_cloth::{ClothSystem, Environment};
use zengine_core::{FastMap, ObjectId};
use zengine_math::{Aabb, Color, Mat4, Quat, Vec3};
use zengine_model::{
    ModelError, Result,
    render_sheet::{SheetOpts, ViewSpec, resolve_view},
    surface_tools::v,
};
use zengine_render::{Renderer, ViewParams};
use zengine_scene::{
    Scene,
    components::{Light, MeshRenderer, SkinnedMeshRenderer},
};

#[derive(Default, Deserialize)]
#[serde(default)]
pub struct Options {
    #[serde(flatten)]
    pub sheet: SheetOpts,
    pub simulate: bool,
    pub shadows: bool,
}
fn bounds(db: &mut AssetDatabase, scene: &Scene) -> Result<Aabb> {
    let mut bb = Aabb::default();
    for &go in scene.objects() {
        let mut palette = Vec::new();
        let (mesh, weights, cloth) = if let Some(r) = scene.get_component::<SkinnedMeshRenderer>(go) {
            let mesh = db.load_mesh(&r.mesh).ok_or_else(|| ModelError::not_found("missing preview skin"))?;
            let bones = r.bone_objects(scene);
            for (i, &bind) in mesh.bind_poses.iter().enumerate() {
                palette
                    .push(bones.get(i).copied().flatten().map_or(Mat4::IDENTITY, |id| bind * scene.local_to_world(id)));
            }
            (mesh, &r.blend_shape_weights, &r.cloth_deformer)
        } else if let Some(r) = scene.get_component::<MeshRenderer>(go) {
            let mesh = db.load_mesh(&r.mesh).ok_or_else(|| ModelError::not_found("missing preview mesh"))?;
            (mesh, &r.blend_shape_weights, &r.cloth_deformer)
        } else {
            continue;
        };
        let mut points = mesh.vertices.iter().map(|v| v.position).collect::<Vec<_>>();
        for (m, &weight) in mesh.blend_shapes.iter().zip(weights) {
            if weight == 0. {
                continue;
            }
            for (&i, &d) in m.vertices.iter().zip(&m.positions) {
                if let Some(p) = points.get_mut(i as usize) {
                    *p += d * weight;
                }
            }
        }
        if let Some(c) = cloth {
            c.offsets(|i, d, _| {
                if let Some(p) = points.get_mut(i) {
                    *p += d;
                }
            });
        }
        let world = scene.local_to_world(go);
        for (i, p) in points.into_iter().enumerate() {
            let q = if !palette.is_empty()
                && let Some(s) = mesh.skin.get(i)
            {
                let mut out = Vec3::ZERO;
                for (&j, &w) in s.joints.iter().zip(&s.weights) {
                    if let Some(m) = palette.get(j as usize) {
                        out += m.transform_point(p) * w;
                    }
                }
                out
            } else {
                world.transform_point(p)
            };
            bb.encapsulate_point(q);
        }
    }
    if !bb.is_valid() {
        return Err(ModelError::invalid("empty preview bounds"));
    }
    Ok(bb)
}
fn overrides(db: &mut AssetDatabase, scene: &mut Scene, opts: &SheetOpts) -> Result<()> {
    if opts.morph_weights.is_empty() {
        return Ok(());
    }
    let mut requested = opts.morph_weights.keys().collect::<std::collections::BTreeSet<_>>();
    for go in scene.objects().to_vec() {
        let (key, weights) = if let Some(r) = scene.get_component_mut::<SkinnedMeshRenderer>(go) {
            (&r.mesh, &mut r.blend_shape_weights)
        } else if let Some(r) = scene.get_component_mut::<MeshRenderer>(go) {
            (&r.mesh, &mut r.blend_shape_weights)
        } else {
            continue;
        };
        if let Some(mesh) = db.load_mesh(key) {
            weights.resize(mesh.blend_shapes.len(), 0.);
            for (m, dst) in mesh.blend_shapes.iter().zip(weights) {
                if let Some(&v) = opts.morph_weights.get(&m.name) {
                    *dst = v;
                    requested.remove(&m.name);
                }
            }
        }
    }
    if let Some(s) = requested.first() {
        return Err(ModelError::not_found(format!("missing preview morph '{s}'")));
    }
    Ok(())
}
fn pose(db: &mut AssetDatabase, scene: &mut Scene, guid: &str, root: ObjectId, options: &Options) -> Result<()> {
    let opts = &options.sheet;
    let model = load_model(db, guid).ok_or_else(|| ModelError::not_found("missing preview model"))?;
    let mut binding = Binding::new(&model);
    let controls = opts.controls.iter().map(|(s, &v)| (s.clone(), v)).collect::<FastMap<_, _>>();
    if binding.is_none() && !controls.is_empty() {
        return Err(ModelError::invalid("controls require a character rig"));
    }
    let clip = opts
        .clip
        .as_ref()
        .map(|name| {
            model
                .clips
                .iter()
                .flatten()
                .find(|c| &c.name == name)
                .ok_or_else(|| ModelError::not_found(format!("unknown preview clip '{name}'")))
        })
        .transpose()?;
    let mut rotations = Vec::new();
    for (name, &angles) in &opts.pose {
        let id = model
            .nodes
            .iter()
            .position(|n| &n.name == name)
            .and_then(|i| resolve_animation_path(scene, root, &model.node_path(i)))
            .ok_or_else(|| ModelError::not_found(format!("missing joint '{name}'")))?;
        rotations.push((id, Quat::euler(v(angles))));
    }
    let frames = if options.simulate { (opts.time * 60.).ceil() as usize } else { 0 };
    if frames > 1800 || !opts.time.is_finite() || opts.time < 0. {
        return Err(ModelError::invalid("use nonnegative time, up to 30 seconds for simulation"));
    }
    let mut cloth = ClothSystem::new();
    for i in 0..=frames {
        if options.simulate {
            cloth.restore(scene);
        }
        if let Some(b) = &mut binding {
            b.restore(scene);
        }
        let t = if frames == 0 { opts.time } else { opts.time * i as f32 / frames as f32 };
        if let Some(c) = clip {
            zengine_anim::sample(scene, root, c, t.min(c.length));
        }
        for &(id, r) in &rotations {
            scene.transform_mut(id).local_rotation = r;
        }
        overrides(db, scene, opts)?;
        if let Some(b) = &mut binding {
            b.apply(scene, root, &controls);
        }
        if options.simulate {
            let env = Environment { gravity: Vec3::new(0., -9.81, 0.), wind: &[], time: t, camera: None };
            cloth.update(db, scene, &env, if i == 0 { 0. } else { opts.time / frames as f32 });
        }
    }
    Ok(())
}

pub fn render(renderer: &mut Renderer, db: &mut AssetDatabase, guid: &str, options: &Options) -> Result<RgbaImage> {
    let opts = &options.sheet;
    if !(1..=8).contains(&opts.views.len())
        || !(128..=1024).contains(&opts.tile_size)
        || opts.level.is_some()
        || !opts.ik.is_empty()
        || !opts.refs.is_empty()
        || !opts.highlight.is_empty()
        || opts.compare.is_some()
        || !opts.picks.is_empty()
        || !opts.evaluated
    {
        return Err(ModelError::invalid(
            "use 1..8 GPU views, tiles 128..1024, evaluated geometry and runtime controls; use CPU sheets for comparisons, level, IK handles and picks",
        ));
    }
    let mut scene = Scene::new();
    let root = instantiate_model(db, &mut scene, guid, None)
        .ok_or_else(|| ModelError::invalid("cannot instantiate preview model"))?;
    pose(db, &mut scene, guid, root, options)?;
    let bb = if let Some((lo, hi)) = opts.focus {
        let bb = Aabb { min: v(lo), max: v(hi) };
        if !bb.is_valid() || !(bb.max - bb.min).length().is_finite() {
            return Err(ModelError::invalid("invalid preview focus"));
        }
        bb
    } else {
        bounds(db, &scene)?
    };
    let radius = bb.extents().length().max(0.01);
    let light = |scene: &mut Scene, name: &str, color: Color, intensity: f32, shadows: bool| {
        let id = scene.create(name, None);
        scene.add(id, Light { light_type: 0, color, intensity, shadows, ..Default::default() });
        id
    };
    let key = light(&mut scene, "Studio key", Color::rgba(1., 0.97, 0.93, 1.), 1.08, options.shadows);
    let fill = light(&mut scene, "Studio fill", Color::rgba(0.75, 0.86, 1., 1.), 0.52, false);
    let size = opts.tile_size;
    let columns = (opts.views.len() as u32).min(2);
    let mut sheet = RgbaImage::from_pixel(
        size * columns,
        size * (opts.views.len() as u32).div_ceil(columns),
        image::Rgba([38, 42, 50, 255]),
    );
    let mut target = renderer.create_render_target(size, size);
    let keep = *renderer.stats();
    for (index, spec) in opts.views.iter().enumerate() {
        if let ViewSpec::Named(name) = spec
            && !matches!(
                name.to_lowercase().as_str(),
                "front" | "side" | "right" | "left" | "back" | "top" | "bottom" | "persp" | "persp_back"
            )
        {
            renderer.restore_stats(keep);
            return Err(ModelError::invalid("unknown GPU view name"));
        }
        let cam = resolve_view(spec, &bb);
        let basis = Quat::from_basis(cam.right, cam.up, cam.forward);
        scene.transform_mut(key).local_rotation = basis * Quat::euler(Vec3::new(34., -32., 0.));
        scene.transform_mut(fill).local_rotation = basis * Quat::euler(Vec3::new(14., 106., 0.));
        let near = radius * 0.001;
        let far = (cam.eye - cam.target).length() + radius * 4.;
        let projection = if cam.ortho {
            Mat4::ortho_lh(cam.half_extent * 2., cam.half_extent * 2., near, far)
        } else {
            Mat4::perspective_fov_lh(cam.fov_tan.atan() * 2., 1., near, far)
        };
        let view = ViewParams {
            camera_pos: cam.eye,
            view: Mat4::look_at_lh(cam.eye, cam.target, cam.up),
            proj: projection,
            shadows: options.shadows,
            clear_color: Color::rgba(0.16, 0.18, 0.21, 1.),
            use_skybox: false,
            draw_debug_lines: false,
            auto_lighting: false,
            antialiasing: zengine_render::Antialiasing::Smaa,
            time: opts.time,
            ..Default::default()
        };
        renderer.render_scene(db, &mut scene, &view, &mut target);
        let Some(pixels) = renderer.readback_rgba(&target).and_then(|p| RgbaImage::from_raw(size, size, p)) else {
            renderer.restore_stats(keep);
            return Err(ModelError::io("GPU preview readback failed"));
        };
        let idx = index as u32;
        image::imageops::replace(&mut sheet, &pixels, (idx % columns * size) as i64, (idx / columns * size) as i64);
    }
    renderer.restore_stats(keep);
    Ok(sheet)
}
