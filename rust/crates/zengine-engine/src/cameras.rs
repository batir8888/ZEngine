//! A game frame through the scene's cameras (FR-GFX-12): every enabled camera draws, those with a target texture
//! first, then the cameras of the display in increasing depth, each into its viewport rect. Clear flags stack
//! them: a Depth Only camera draws over the image of the cameras before it.

use std::sync::Arc;

use zengine_assets::Texture;
use zengine_core::ObjectId;
use zengine_render::{Antialiasing, CameraEvent, CommandBuffer, RenderTarget, Renderer, ViewParams};
use zengine_scene::Scene;
use zengine_scene::components::{
    Camera, CameraClear, PostSettings, camera_view, post_process_disabled, resolve_camera_post,
};

use crate::Engine;

/// One camera's view of the frame.
pub struct CameraPass {
    /// The Camera component and its object.
    pub camera: ObjectId,
    pub go: ObjectId,
    /// The render texture the camera draws into (None: the display).
    pub target: Option<Arc<Texture>>,
    pub vp: ViewParams<'static>,
    /// Scriptable [`CommandBuffer`] entries attached to this camera (backlog A-5).
    pub command_buffers: Vec<(CameraEvent, Arc<CommandBuffer>)>,
}

/// The cameras that draw a frame of `width` x `height` on `display`, in drawing order, with their views built on
/// `base` (project settings, time, editor switches). Cameras scripts asked to render (Camera.Render) draw even when
/// disabled; the requests are used up.
pub fn camera_passes(
    engine: &Engine,
    width: u32,
    height: u32,
    display: i32,
    base: &ViewParams<'static>,
) -> Vec<CameraPass> {
    let requested = std::mem::take(&mut *engine.camera_render_requests.borrow_mut());
    let scene = engine.scene().borrow();
    let (pipeline_cfg, pipeline_features, pipeline_asset) = engine.effective_pipeline_with_asset();
    let mut db = engine.db().borrow_mut();
    let mut passes: Vec<(bool, i32, CameraPass)> = Vec::new();
    for &cid in scene.view::<Camera>().iter() {
        let Some(go) = scene.component_owner(cid) else { continue };
        let Some(entry) = scene.component(cid) else { continue };
        let Some(cam) = entry.data.downcast_ref::<Camera>() else { continue };
        if !requested.contains(&cid) && (!entry.enabled || !scene.active_in_hierarchy(go)) {
            continue;
        }
        let target = (!cam.target_texture.is_empty())
            .then(|| db.load_texture(&cam.target_texture))
            .flatten()
            .filter(|t| t.render_target);
        // A target texture that is gone (released, deleted) takes the camera off every display.
        if target.is_none() && (!cam.target_texture.is_empty() || cam.target_display != display) {
            continue;
        }
        let (tw, th) = target.as_ref().map_or((width, height), |t| (t.width as u32, t.height as u32));
        let rect = cam.pixel_rect(tw, th);
        let aspect = rect[2] as f32 / rect[3].max(1) as f32;
        let mut vp = base.clone();
        vp.config = pipeline_cfg;
        if let Some(a) = pipeline_asset.as_deref()
            && vp.shadow_split_lambda == 0.0
        {
            vp.shadow_split_lambda = a.shadow_split_lambda;
        } else {
            vp.shadow_split_lambda = engine.settings().shadow_split_lambda;
        }
        vp.temporal_upscale = target.is_none().then(|| engine.settings().temporal_upscale()).flatten();
        vp.view = camera_view(&scene, go);
        vp.proj = cam.projection(aspect);
        vp.camera_pos = scene.position(go);
        vp.clear_color = cam.background;
        let clear = cam.clear();
        vp.use_skybox = clear == CameraClear::Skybox;
        vp.keep_color = matches!(clear, CameraClear::Depth | CameraClear::Nothing);
        vp.keep_depth = clear == CameraClear::Nothing;
        vp.culling_mask = cam.culling_mask;
        vp.occlusion_culling = cam.use_occlusion_culling;
        // 2D stays as it was authored, and an image over another camera's has been tone mapped once already.
        vp.auto_lighting = base.auto_lighting && !cam.orthographic && !vp.keep_color;
        vp.gi_view = go as u64;
        vp.post = resolve_camera_post(&scene, Some(go), vp.camera_pos, vp.auto_lighting);
        if cam.physical {
            physical_focus(cam, &mut vp.post);
        }
        vp.viewport = (rect != [0, 0, tw, th]).then_some(rect);
        let mode = antialiasing_mode(&scene, go, cam, engine.settings().antialiasing, &vp);
        vp.antialiasing = match mode {
            2 => Antialiasing::Fxaa,
            3 => Antialiasing::Smaa,
            // TAA blends the frames of a camera that owns its colour output (including split-screen viewports).
            4 if !vp.keep_color => Antialiasing::Taa { sharpness: engine.settings().fsr_sharpness },
            // The overlay does not own the other camera's motion vectors.
            4 => Antialiasing::FastTaa { sharpness: engine.settings().fsr_sharpness },
            6 => Antialiasing::Msaa4,
            5 => Antialiasing::FastTaa { sharpness: engine.settings().fsr_sharpness },
            _ => Antialiasing::Off,
        };
        vp.history = cid as u64 | 1 << 32;
        // Debug lines and gizmos belong to the game view.
        vp.draw_debug_lines &= target.is_none();
        let mut command_buffers = pipeline_features.clone();
        command_buffers.extend(engine.camera_command_buffers_for(cid));
        passes.push((target.is_some(), cam.depth, CameraPass { camera: cid, go, target, vp, command_buffers }));
    }
    passes.sort_by_key(|(offscreen, depth, _)| (!offscreen, *depth)); // stable: scene order among equals
    // Resolve spatial AA once, after the last overlay covering the same rectangle.
    // Keep temporal histories, MSAA geometry and upscaling on their owning cameras.
    let mut result: Vec<CameraPass> = Vec::with_capacity(passes.len());
    for (_, _, mut pass) in passes {
        if pass.vp.keep_color
            && let Some(previous) = result.iter_mut().rev().find(|p| match (&p.target, &pass.target) {
                (None, None) => true,
                (Some(a), Some(b)) => Arc::ptr_eq(a, b),
                _ => false,
            })
            && previous.vp.viewport == pass.vp.viewport
            && matches!(previous.vp.antialiasing, Antialiasing::Fxaa | Antialiasing::Smaa)
            && previous.vp.temporal_upscale.is_none()
        {
            if pass.vp.antialiasing == Antialiasing::Off {
                pass.vp.antialiasing = previous.vp.antialiasing;
            }
            previous.vp.antialiasing = Antialiasing::Off;
        }
        result.push(pass);
    }
    result
}

/// The anti-aliasing of the camera on `go` as a value of
/// [`ANTIALIASING_NAMES`](crate::ANTIALIASING_NAMES) (1 off .. 6 MSAA4x): its own choice, else the project's. A switched
/// off PostProcess turns it off with the other effects.
fn antialiasing_mode(scene: &Scene, go: ObjectId, cam: &Camera, project: i32, vp: &ViewParams<'_>) -> i32 {
    if post_process_disabled(scene, go) {
        return 1;
    }
    match (cam.antialiasing, project) {
        // Auto: what the automatic look includes.
        (0, 0) if vp.auto_lighting => 3,
        // The project's choice is for the image: not again for a camera drawing over another's.
        (0, mode) if mode != 0 && !vp.keep_color => mode,
        (0, _) => 1,
        (own, _) => own,
    }
}

/// Depth of field of a physical camera: in focus at its focus distance, as deep as its lens, aperture and a 35 mm
/// circle of confusion (0.03 mm) give.
fn physical_focus(cam: &Camera, post: &mut PostSettings) {
    let f = cam.focal_length.max(1.0); // mm
    let u = (cam.focus_distance * 1000.0).max(f * 1.01);
    let hyper = f * f / (cam.aperture.max(0.1) * 0.03) + f;
    let near = u * (hyper - f) / (hyper + u - 2.0 * f);
    let far = if u < hyper { u * (hyper - f) / (hyper - u) } else { 1e7 };
    post.focus_distance = cam.focus_distance;
    post.focus_range = ((far.min(1e7) - near) * 0.5 / 1000.0).max(0.01);
}

/// Draws `passes` in order: render texture cameras into their textures, the others into `rt`. Returns whether a
/// camera drew into `rt` (without one the host shows its fallback). Renderer statistics are the frame's totals.
pub fn draw_camera_passes(
    renderer: &mut Renderer,
    engine: &Engine,
    passes: &[CameraPass],
    rt: &mut RenderTarget,
) -> bool {
    let mut stats = zengine_render::RendererStats::default();
    let mut on_screen = false;
    for p in passes {
        let mut db = engine.db().borrow_mut();
        let mut scene = engine.scene().borrow_mut();
        let mut vp = p.vp.clone();
        vp.command_buffers = &p.command_buffers;
        match &p.target {
            Some(t) => renderer.render_to_texture(&mut db, &mut scene, &vp, t),
            None => {
                renderer.render_scene(&mut db, &mut scene, &vp, rt);
                on_screen = true;
            }
        }
        stats += *renderer.stats();
    }
    renderer.restore_stats(stats);
    on_screen
}

/// Whether an enabled camera of `scene` draws on `display` (one without a target texture).
pub fn display_has_camera(scene: &zengine_scene::Scene, display: i32) -> bool {
    scene.view::<Camera>().iter().any(|&cid| {
        let Some(go) = scene.component_owner(cid) else { return false };
        let Some(entry) = scene.component(cid) else { return false };
        entry.enabled
            && scene.active_in_hierarchy(go)
            && entry
                .data
                .downcast_ref::<Camera>()
                .is_some_and(|c| c.target_texture.is_empty() && c.target_display == display)
    })
}
