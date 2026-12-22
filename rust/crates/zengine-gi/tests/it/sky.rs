//! The sky of the out-of-the-box lighting: an atmosphere looks like one and its numbers agree with each other.

use zengine_assets::Texture;
use zengine_gi::SkyImage;
use zengine_gi::sky::sun_transmittance;
use zengine_math::Vec3;

fn high_sun() -> Vec3 {
    Vec3::new(0.3, 0.8, 0.5).normalize()
}

#[test]
fn a_clear_sky_is_blue_and_brighter_towards_the_horizon() {
    let sky = SkyImage::atmosphere(high_sun(), [1.0; 3]);
    let up = sky.sample(Vec3::UP);
    assert!(up[2] > up[1] && up[1] > up[0], "the zenith is blue: {up:?}");
    let away = Vec3::new(-0.5, 0.02, -0.5).normalize();
    let horizon = sky.sample(away);
    assert!(horizon[0] > up[0] && horizon[1] > up[1], "more air by the horizon: {horizon:?} against {up:?}");
    assert!(up.iter().all(|v| *v > 0.0 && *v < 2.0), "of the order of the sun's light: {up:?}");
}

#[test]
fn the_ambient_light_comes_from_above_and_scales_with_the_sun() {
    let dim = SkyImage::atmosphere(high_sun(), [1.0; 3]);
    let bright = SkyImage::atmosphere(high_sun(), [2.0; 3]);
    let (up, down) = (dim.ambient_at(Vec3::UP), dim.ambient_at(Vec3::new(0.0, -1.0, 0.0)));
    assert!(up[2] > down[2], "{up:?} above {down:?}");
    // Clear daylight: a good deal weaker than the direct sun of intensity 1, yet well visible.
    assert!(up[1] > 0.05 && up[1] < 0.8, "{up:?}");
    let doubled = bright.ambient_at(Vec3::UP);
    for c in 0..3 {
        assert!((doubled[c] - 2.0 * up[c]).abs() < 1e-3 * doubled[c].max(1.0), "{doubled:?} against {up:?}");
    }
}

#[test]
fn a_low_sun_is_red_and_one_under_the_ground_is_gone() {
    let overhead = sun_transmittance(Vec3::UP);
    assert!(overhead.iter().all(|v| (*v - 1.0).abs() < 1e-3), "{overhead:?}");
    let low = sun_transmittance(Vec3::new(0.0, 0.05, 1.0));
    assert!(low[0] > low[1] && low[1] > low[2], "{low:?}");
    let night = sun_transmittance(Vec3::new(0.0, -0.3, 1.0));
    assert!(night.iter().all(|v| *v < 1e-3), "{night:?}");
    let dark = SkyImage::atmosphere(Vec3::new(0.0, -0.9, 0.4), [1.0; 3]);
    assert!(dark.ambient_at(Vec3::UP)[1] < 0.02, "{:?}", dark.ambient_at(Vec3::UP));
}

#[test]
fn the_image_has_a_full_chain_of_half_float_levels() {
    let sky = SkyImage::atmosphere(high_sun(), [1.0; 3]);
    let (mut w, mut h) = (sky.width as usize, sky.height as usize);
    for level in &sky.mips {
        assert_eq!(level.len(), w * h * 8);
        (w, h) = ((w / 2).max(1), (h / 2).max(1));
    }
    assert_eq!(sky.mips.len(), 10); // 512 x 256
}

#[test]
fn a_panorama_gives_what_it_shows() {
    // Sky bright white over a black ground, in linear values.
    let (w, h) = (64usize, 32usize);
    let mut rgba = vec![255u8; w * h * 4];
    rgba[w * h * 2..].iter_mut().enumerate().filter(|(i, _)| i % 4 != 3).for_each(|(_, v)| *v = 0);
    let t = Texture { width: w as i32, height: h as i32, srgb: false, rgba, ..Default::default() };
    let sky = SkyImage::panorama(&t, 2.0).unwrap();
    assert!(!sky.mips.is_empty(), "panorama builds GGX-prefiltered HDR mip chain");
    assert_eq!(sky.mips.len(), (w.max(h)).ilog2() as usize + 1);
    assert!((sky.sample(Vec3::UP)[0] - 2.0).abs() < 1e-3);
    assert!(sky.sample(Vec3::new(0.0, -1.0, 0.0))[0] < 1e-3);
    let (up, down) = (sky.ambient_at(Vec3::UP)[0], sky.ambient_at(Vec3::new(0.0, -1.0, 0.0))[0]);
    // The mean is 1, half a sphere of 2 shifts it by the mean of the height over the sphere: 2 * 2 * 1/4.
    assert!((up - 2.0).abs() < 0.1, "{up}");
    assert!(down.abs() < 0.1, "{down}");
}
