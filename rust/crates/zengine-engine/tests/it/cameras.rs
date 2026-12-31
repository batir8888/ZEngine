//! The cameras of a game frame (FR-GFX-12): drawing order (render texture cameras first, then by depth), displays,
//! viewport rects, clear flags, Camera.Render requests and physical cameras.

use std::path::Path;
use std::rc::Rc;

use zengine_engine::{Engine, EngineConfig, camera_passes, create_project_on_disk, display_has_camera};
use zengine_math::Vec2;
use zengine_render::{Antialiasing, ViewParams};
use zengine_scene::components::{Camera, CameraClear, GateFit, focal_length_to_fov, fov_to_focal_length};

fn engine(root: &Path) -> Rc<Engine> {
    assert!(create_project_on_disk(root, "Cameras"));
    let e = Engine::new();
    let cfg = EngineConfig { project_root: root.to_path_buf(), audio: false, graphics: false, ..Default::default() };
    assert!(e.initialize(cfg));
    e.new_scene("Cameras");
    e
}

fn camera(e: &Engine, name: &str, set: impl FnOnce(&mut Camera)) -> u32 {
    let mut s = e.scene().borrow_mut();
    let go = s.create(name, None);
    let id = s.add_component(go, "Camera").unwrap();
    set(s.get_as_mut::<Camera>(id).unwrap());
    id
}

fn names(e: &Engine, display: i32) -> Vec<String> {
    let passes = camera_passes(e, 64, 32, display, &ViewParams::default());
    let s = e.scene().borrow();
    passes.iter().map(|p| s.get(p.go).unwrap().name.clone()).collect()
}

#[test]
fn cameras_draw_in_order_on_their_display() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("Cameras");
    let e = engine(&root);
    std::fs::write(root.join("Assets/View.renderTexture"), r#"{"width": 32, "height": 16}"#).unwrap();
    e.db().borrow_mut().refresh();
    let rt = e.db().borrow().ref_from_path("Assets/View.renderTexture");
    assert!(!rt.is_empty());

    camera(&e, "Top", |c| c.depth = 1);
    let overlay = camera(&e, "Base", |c| {
        c.depth = 0;
        c.clear_flags = CameraClear::Depth as i32;
    });
    camera(&e, "Mirror", |c| {
        c.depth = 5;
        c.target_texture = rt.clone();
    });
    camera(&e, "Second display", |c| c.target_display = 1);
    let off = camera(&e, "Off", |c| c.depth = -3);
    camera(&e, "Released", |c| c.target_texture = "rt:999".into());
    {
        let mut s = e.scene().borrow_mut();
        s.component_mut(off).unwrap().enabled = false;
    }

    // The render texture camera first (whatever its depth), then the display's cameras by depth.
    assert_eq!(names(&e, 0), ["Mirror", "Base", "Top"]);
    assert_eq!(names(&e, 1), ["Mirror", "Second display"]);
    assert!(display_has_camera(&e.scene().borrow(), 1) && !display_has_camera(&e.scene().borrow(), 2));

    let passes = camera_passes(&e, 64, 32, 0, &ViewParams::default());
    let mirror = &passes[0];
    assert_eq!(mirror.target.as_ref().map(|t| (t.width, t.height)), Some((32, 16)));
    assert!(!mirror.vp.draw_debug_lines, "gizmos belong to the game view");
    let base = &passes[1];
    assert_eq!(base.camera, overlay);
    assert!(base.vp.keep_color && !base.vp.keep_depth && !base.vp.use_skybox);
    assert!(passes[2].vp.use_skybox && !passes[2].vp.keep_color);

    // Camera.Render: a disabled camera draws once.
    e.camera_render_requests.borrow_mut().push(off);
    assert_eq!(names(&e, 0), ["Mirror", "Off", "Base", "Top"]);
    assert_eq!(names(&e, 0), ["Mirror", "Base", "Top"], "the request is used up");
}

#[test]
fn viewport_rects_and_clear_flags() {
    let tmp = tempfile::tempdir().unwrap();
    let e = engine(&tmp.path().join("Cameras"));
    camera(&e, "Right half", |c| {
        c.viewport_position = Vec2::new(0.5, 0.0);
        c.viewport_size = Vec2::new(0.5, 1.0);
        c.clear_flags = CameraClear::Nothing as i32;
    });
    let passes = camera_passes(&e, 64, 32, 0, &ViewParams::default());
    let vp = &passes[0].vp;
    assert_eq!(vp.viewport, Some([32, 0, 32, 32]));
    assert!(vp.keep_color && vp.keep_depth);
    // The aspect of the rect, not of the target: a square here.
    assert!((vp.proj.m[0][0] - vp.proj.m[1][1]).abs() < 1e-4, "{:?}", vp.proj);

    // The rect's origin is the bottom left; pixels count from the top.
    let c =
        Camera { viewport_position: Vec2::new(0.0, 0.75), viewport_size: Vec2::new(0.25, 0.25), ..Default::default() };
    assert_eq!(c.pixel_rect(400, 200), [0, 0, 100, 50]);
    let c =
        Camera { viewport_position: Vec2::new(-1.0, 0.0), viewport_size: Vec2::new(3.0, 0.5), ..Default::default() };
    assert_eq!(c.pixel_rect(400, 200), [0, 100, 400, 100]);
}

#[test]
fn a_disabled_post_process_turns_anti_aliasing_off() {
    let tmp = tempfile::tempdir().unwrap();
    let e = engine(&tmp.path().join("Cameras"));
    let id = camera(&e, "Main", |_| {});
    let smooth = |e: &Engine| {
        let base = ViewParams { auto_lighting: true, ..Default::default() };
        camera_passes(e, 64, 32, 0, &base)[0].vp.antialiasing == Antialiasing::Smaa
    };
    assert!(smooth(&e), "an automatically lit camera has SMAA");
    let post = {
        let mut s = e.scene().borrow_mut();
        let go = s.component_owner(id).unwrap();
        s.add_component(go, "PostProcess").unwrap()
    };
    assert!(smooth(&e), "its own post-processing keeps it");
    e.scene().borrow_mut().component_mut(post).unwrap().enabled = false;
    assert!(!smooth(&e), "switched off: no effects at all");
    // Whatever the camera or the pipeline ask for.
    e.mutate_active_pipeline(|p| p.antialiasing = 3);
    e.scene().borrow_mut().get_as_mut::<Camera>(id).unwrap().antialiasing = 4;
    assert_eq!(camera_passes(&e, 64, 32, 0, &ViewParams::default())[0].vp.antialiasing, Antialiasing::Off);
}

#[test]
fn anti_aliasing_comes_from_the_camera_or_the_pipeline() {
    let tmp = tempfile::tempdir().unwrap();
    let e = engine(&tmp.path().join("Cameras"));
    let id = camera(&e, "Main", |_| {});
    let mode = |e: &Engine, auto_lighting: bool| {
        e.mutate_active_pipeline(|p| p.auto_lighting = auto_lighting);
        camera_passes(e, 64, 32, 0, &ViewParams::default())[0].vp.antialiasing
    };
    let set = |e: &Engine, f: &dyn Fn(&mut Camera)| f(e.scene().borrow_mut().get_as_mut::<Camera>(id).unwrap());
    let sharpness = e.active_pipeline().fsr_sharpness;
    let taa = Antialiasing::Taa { sharpness };

    // Auto: SMAA with the automatic look only (not 2D, not with Automatic lighting off).
    assert_eq!(mode(&e, true), Antialiasing::Smaa);
    assert_eq!(mode(&e, false), Antialiasing::Off);
    set(&e, &|c| c.orthographic = true);
    assert_eq!(mode(&e, true), Antialiasing::Off);
    // The pipeline's choice reaches 2D cameras too (including MSAA4x).
    for (pipeline_aa, expected) in
        [(1, Antialiasing::Off), (2, Antialiasing::Fxaa), (3, Antialiasing::Smaa), (4, taa), (6, Antialiasing::Msaa4)]
    {
        e.mutate_active_pipeline(|p| p.antialiasing = pipeline_aa);
        assert_eq!(mode(&e, true), expected, "pipeline AA {pipeline_aa}");
    }
    // The camera's own choice wins.
    set(&e, &|c| c.antialiasing = 3);
    assert_eq!(mode(&e, true), Antialiasing::Smaa);
    set(&e, &|c| c.antialiasing = 1);
    assert_eq!(mode(&e, true), Antialiasing::Off);

    // Split-screen viewports keep their own temporal history and get TAA; a camera drawing over another uses composite FastTAA.
    set(&e, &|c| {
        c.antialiasing = 4;
        c.viewport_size = Vec2::new(0.5, 1.0);
    });
    assert_eq!(mode(&e, true), taa);
    set(&e, &|c| {
        c.viewport_size = Vec2::new(1.0, 1.0);
        c.clear_flags = CameraClear::Depth as i32;
    });
    assert_eq!(mode(&e, true), Antialiasing::FastTaa { sharpness });
    // A camera over another leaves the project's choice to the one below.
    set(&e, &|c| c.antialiasing = 0);
    assert_eq!(mode(&e, true), Antialiasing::Off);
}

#[test]
fn physical_cameras_take_the_field_of_view_from_the_lens() {
    // A 50 mm lens on a 24 mm tall sensor: about 27 degrees.
    assert!((focal_length_to_fov(50.0, 24.0) - 26.99).abs() < 0.01);
    assert!((fov_to_focal_length(focal_length_to_fov(35.0, 24.0), 24.0) - 35.0).abs() < 1e-3);
    let cam = Camera { physical: true, focal_length: 50.0, gate_fit: GateFit::Vertical as i32, ..Default::default() };
    assert!((cam.effective_fov(2.0) - 26.99).abs() < 0.01);
    // Horizontal fit: the 36 mm width fills the screen's width.
    let h = Camera { gate_fit: GateFit::Horizontal as i32, ..cam.clone() };
    let fov = h.effective_fov(2.0);
    let width = 2.0 * (fov.to_radians() * 0.5).tan() * 2.0 * 50.0;
    assert!((width - 36.0).abs() < 1e-2, "{width}");
    // Fill: a 3:2 sensor on a 2:1 screen fits its width (the sensor is cropped top and bottom).
    let fill = Camera { gate_fit: GateFit::Fill as i32, ..cam.clone() };
    assert!((fill.effective_fov(2.0) - fov).abs() < 1e-4);
    let overscan = Camera { gate_fit: GateFit::Overscan as i32, ..cam.clone() };
    assert!((overscan.effective_fov(2.0) - 26.99).abs() < 0.01);
    // Lens shift moves the image centre; a non-physical camera ignores the lens.
    let shifted = Camera { lens_shift: Vec2::new(0.1, -0.2), ..cam.clone() };
    let p = shifted.projection(1.5);
    assert!((p.m[2][0] - 0.2).abs() < 1e-6 && (p.m[2][1] + 0.4).abs() < 1e-6);
    let plain = Camera { physical: false, ..shifted };
    assert_eq!(plain.effective_fov(1.5), 60.0);
    assert_eq!(plain.projection(1.5).m[2][0], 0.0);

    // Depth of field follows the focus distance and the aperture: wide open is shallower.
    let tmp = tempfile::tempdir().unwrap();
    let e = engine(&tmp.path().join("Cameras"));
    let id = camera(&e, "Lens", |c| {
        c.physical = true;
        c.focus_distance = 3.0;
        c.aperture = 16.0;
    });
    let range = |e: &Engine| {
        let p = camera_passes(e, 64, 32, 0, &ViewParams::default());
        (p[0].vp.post.focus_distance, p[0].vp.post.focus_range)
    };
    let (d, stopped_down) = range(&e);
    assert_eq!(d, 3.0);
    e.scene().borrow_mut().get_as_mut::<Camera>(id).unwrap().aperture = 1.4;
    let (_, wide_open) = range(&e);
    assert!(wide_open > 0.0 && wide_open < stopped_down * 0.2, "{wide_open} vs {stopped_down}");
}

#[test]
fn spatial_aa_resolves_once_per_stack_and_texture_cameras_own_their_history() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("Cameras");
    let e = engine(&root);
    std::fs::write(root.join("Assets/View.renderTexture"), r#"{"width": 32, "height": 16}"#).unwrap();
    e.db().borrow_mut().refresh();
    let rt = e.db().borrow().ref_from_path("Assets/View.renderTexture");
    camera(&e, "Mirror", |c| {
        c.target_texture = rt;
        c.antialiasing = 4;
    });
    camera(&e, "Base", |c| c.antialiasing = 2);
    camera(&e, "Overlay", |c| {
        c.depth = 1;
        c.clear_flags = CameraClear::Depth as i32;
    });
    let passes = camera_passes(&e, 64, 32, 0, &ViewParams::default());
    std::assert_matches!(passes[0].vp.antialiasing, Antialiasing::Taa { .. });
    assert_eq!(passes[1].vp.antialiasing, Antialiasing::Off);
    assert_eq!(passes[2].vp.antialiasing, Antialiasing::Fxaa);
}

#[test]
fn active_pipeline_controls_camera_geometry_across_asset_refreshes() {
    use zengine_render::{GeometryMode, RenderPipelineAsset};
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("Geometry");
    let e = engine(&root);
    camera(&e, "Main", |_| {});
    let mode = || camera_passes(&e, 64, 32, 0, &ViewParams::default())[0].vp.config.geometry_mode;
    assert_eq!(mode(), GeometryMode::Auto);
    let rel = "Assets/View.rpipeline";
    let mut asset = RenderPipelineAsset::default();
    asset.config.geometry_mode = GeometryMode::WorkGraph;
    std::fs::write(root.join(rel), asset.to_json().to_string()).unwrap();
    e.db().borrow_mut().refresh();
    e.settings_mut().render_pipeline = rel.into();
    assert_eq!(mode(), GeometryMode::WorkGraph);
    std::fs::write(root.join("Assets/Other.txt"), "updated").unwrap();
    e.db().borrow_mut().refresh();
    assert_eq!(mode(), GeometryMode::WorkGraph);
    asset.config.geometry_mode = GeometryMode::Standard;
    std::fs::write(root.join(rel), asset.to_json().to_string()).unwrap();
    e.invalidate_pipeline_cache();
    assert_eq!(mode(), GeometryMode::Standard);
}

#[test]
fn quality_levels_switch_active_pipeline_and_all_pipeline_fields_apply() {
    use zengine_engine::QualityLevel;
    use zengine_render::RenderPipelineAsset;

    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("QualityPipelines");
    let e = engine(&root);
    camera(&e, "Main", |_| {});

    let low_path = "Assets/Settings/Low.rpipeline";
    let mut low = RenderPipelineAsset {
        auto_lighting: false,
        shadow_cascades: 2,
        shadow_distance: 45.0,
        shadow_split_lambda: 0.6,
        antialiasing: 2, // FXAA
        upscaling: 3,    // FSR 3.1
        render_scale: 0.67,
        fsr_sharpness: 0.75,
        occlusion_culling: false,
        ..Default::default()
    };
    low.config.shadow_resolution = 1024;
    std::fs::write(root.join(low_path), low.to_json().to_string()).unwrap();

    let high_path = "Assets/Settings/High.rpipeline";
    let mut high = RenderPipelineAsset {
        shadow_cascades: 4,
        shadow_distance: 220.0,
        antialiasing: 6, // MSAA4x
        ..Default::default()
    };
    high.config.shadow_resolution = 4096;
    std::fs::write(root.join(high_path), high.to_json().to_string()).unwrap();

    e.db().borrow_mut().refresh();
    {
        let mut s = e.settings_mut();
        s.quality_levels = vec![
            QualityLevel { name: "Low".into(), render_pipeline: low_path.into() },
            QualityLevel { name: "High".into(), render_pipeline: high_path.into() },
        ];
    }

    e.set_runtime_quality_level(0);
    let vp_low = &camera_passes(&e, 64, 32, 0, &ViewParams::default())[0].vp;
    assert!(!vp_low.auto_lighting);
    assert_eq!(vp_low.shadow_cascades, 2);
    assert_eq!(vp_low.shadow_distance, 45.0);
    assert!((vp_low.shadow_split_lambda - 0.6).abs() < 1e-5);
    assert_eq!(vp_low.antialiasing, Antialiasing::Fxaa);
    assert_eq!(vp_low.temporal_upscale, Some((0.67, 0.75)));
    assert!(!vp_low.occlusion_culling);
    assert_eq!(vp_low.config.shadow_resolution, 1024);

    e.set_runtime_quality_level(1);
    let vp_high = &camera_passes(&e, 64, 32, 0, &ViewParams::default())[0].vp;
    assert!(vp_high.auto_lighting);
    assert_eq!(vp_high.shadow_cascades, 4);
    assert_eq!(vp_high.shadow_distance, 220.0);
    assert_eq!(vp_high.antialiasing, Antialiasing::Msaa4);
    assert_eq!(vp_high.temporal_upscale, None);
    assert!(vp_high.occlusion_culling);
    assert_eq!(vp_high.config.shadow_resolution, 4096);
}
