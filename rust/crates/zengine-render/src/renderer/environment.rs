//! Sky and ambient light of the out-of-the-box lighting (`ViewParams::auto_lighting`): an atmosphere over the scene's
//! directional light, or the scene's panorama, as a [`SkyImage`] made on the CPU. A sun that moves makes a new one on a
//! thread of its own, while the old one stays in use. The backends only upload the image.

use std::sync::{Arc, Mutex};

use zengine_assets::AssetDatabase;
use zengine_gi::SkyImage;
use zengine_gi::scene::Rgb;
use zengine_gi::sky::sun_transmittance;
use zengine_math::{Color, Vec3};
use zengine_scene::Scene;

#[cfg(target_os = "emscripten")]
use super::WgpuState;
use super::{LightInfo, ViewParams};
use crate::cb::FrameCb;
use crate::resources::View;

/// What a sky depends on, compared bitwise: the sun's direction and colour, or the panorama and its exposure.
#[derive(Clone, Copy, PartialEq, Eq)]
enum SkyKey {
    Sun([i32; 3], [u32; 3]),
    Panorama(usize, u32),
}

/// The sky in use.
pub(super) struct AutoSky {
    key: SkyKey,
    pub(super) image: Arc<SkyImage>,
    /// The atmosphere as a texture (a panorama has its own).
    view: Option<View>,
    /// Being made on a thread: its key, and the result when there is one.
    making: Option<(SkyKey, Arc<Mutex<Option<SkyImage>>>)>,
}

fn sun_key(to_sun: Vec3, sun: Rgb) -> SkyKey {
    // A thousandth of a radian is well below what the sky shows.
    let quantized = [to_sun.x, to_sun.y, to_sun.z].map(|v| (v * 1000.0).round() as i32);
    SkyKey::Sun(quantized, sun.map(f32::to_bits))
}

#[cfg(target_os = "emscripten")]
impl WgpuState {
    /// [`update_environment`] with the sky uploaded as a wgpu texture.
    #[cfg(target_os = "emscripten")]
    pub(super) fn update_environment(
        &mut self,
        db: &mut AssetDatabase,
        scene: &Scene,
        vp: &ViewParams<'_>,
        lights: &mut [LightInfo],
        f: &mut FrameCb,
    ) -> Option<View> {
        let gpu = &self.gpu;
        update_environment(&mut self.auto_sky, &mut |image| upload_sky(gpu, image), db, scene, vp, lights, f)
    }
}

/// A sky image as a wgpu texture with its mips; None for an empty one.
#[cfg(target_os = "emscripten")]
fn upload_sky(gpu: &crate::gpu::Gpu, image: &SkyImage) -> Option<View> {
    if image.mips.is_empty() {
        return None;
    }
    let levels = image.mips.len() as u32;
    let t = gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("atmosphere"),
        size: wgpu::Extent3d { width: image.width, height: image.height, depth_or_array_layers: 1 },
        mip_level_count: levels,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba16Float,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    for (level, bytes) in image.mips.iter().enumerate() {
        let (w, h) = ((image.width >> level).max(1), (image.height >> level).max(1));
        gpu.queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &t,
                mip_level: level as u32,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            bytes,
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(w * 8), rows_per_image: Some(h) },
            wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        );
    }
    Some(View::new(t.create_view(&Default::default())))
}

/// The sky of this view, up to date as far as one has been made (in `auto_sky`, its images uploaded by `upload`), its
/// ambient light in `f` and the colour of the sun through the air in `lights`. The texture to draw it from when that is
/// not the panorama's.
pub(super) fn update_environment(
    auto_sky: &mut Option<AutoSky>,
    upload: &mut dyn FnMut(&SkyImage) -> Option<View>,
    db: &mut AssetDatabase,
    scene: &Scene,
    vp: &ViewParams<'_>,
    lights: &mut [LightInfo],
    f: &mut FrameCb,
) -> Option<View> {
    let st = &scene.settings;
    if !vp.auto_lighting || !vp.scene_lighting || st.environment != 0 {
        return None;
    }
    let sun = lights.iter().position(|l| l.light_type == 0);
    let panorama = if st.sky_texture.is_empty() { None } else { db.load_texture(&st.sky_texture.clone()) };
    let key = match (&panorama, sun) {
        (Some(t), _) => SkyKey::Panorama(Arc::as_ptr(t) as usize, st.sky_exposure.to_bits()),
        (None, Some(i)) => {
            let (d, c) = (lights[i].dir.normalize() * -1.0, lights[i].color);
            sun_key(d, [c.r, c.g, c.b])
        }
        (None, None) => return None, // nothing to light an atmosphere
    };
    let exposure = st.sky_exposure;
    let make = move |panorama: Option<Arc<zengine_assets::Texture>>, to_sun: Vec3, color: Rgb| match panorama {
        Some(t) => SkyImage::panorama(&t, exposure).unwrap_or_else(|| SkyImage::atmosphere(to_sun, color)),
        None => SkyImage::atmosphere(to_sun, color),
    };
    let (to_sun, color) = sun.map_or((Vec3::UP, [1.0; 3]), |i| {
        let c = lights[i].color;
        (lights[i].dir.normalize() * -1.0, [c.r, c.g, c.b])
    });

    if let Some(mut sky) = auto_sky.take() {
        // A finished image comes into use first.
        let made = sky.making.as_ref().and_then(|(made_key, slot)| {
            let image = slot.lock().unwrap_or_else(|e| e.into_inner()).take()?;
            Some((*made_key, image))
        });
        if let Some((made_key, image)) = made {
            sky.view = upload(&image);
            sky.image = Arc::new(image);
            sky.key = made_key;
            sky.making = None;
        }
        if sky.key != key && sky.making.is_none() {
            let slot = Arc::new(Mutex::new(None));
            sky.making = Some((key, slot.clone()));
            let job = panorama.clone();
            #[cfg(not(target_os = "emscripten"))]
            std::thread::spawn(move || {
                let image = make(job, to_sun, color);
                *slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(image);
            });
            #[cfg(target_os = "emscripten")]
            {
                *slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(make(job, to_sun, color));
            }
        }
        *auto_sky = Some(sky);
    } else {
        // The first sky of a renderer is waited for: no frame shows the wrong one.
        let image = make(panorama.clone(), to_sun, color);
        let view = upload(&image);
        *auto_sky = Some(AutoSky { key, image: Arc::new(image), view, making: None });
    }
    let sky = auto_sky.as_ref()?;
    let intensity = st.ambient_intensity;
    f.sky_ambient = sky.image.ambient.map(|c| c.map(|v| v * intensity));
    if panorama.is_none()
        && let Some(i) = sun
    {
        let t = sun_transmittance(to_sun);
        let c = lights[i].color;
        lights[i].color = Color::rgba(c.r * t[0], c.g * t[1], c.b * t[2], c.a);
    }
    f.sky_params[3] = if panorama.is_none() { 2.0 } else { 1.0 };
    if panorama.is_some() { None } else { sky.view.clone() }
}
