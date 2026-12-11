//! UI batching: consecutive UI batches share a draw across texture and clip changes (up to 8 textures per draw),
//! and the result matches per-batch drawing pixel for pixel (clip rectangles, textures, painter's order).

use std::sync::Arc;

use zengine_assets::Texture;
use zengine_render::{Renderer, UiBatch, UiDrawData, UiVertex};

const W: u32 = 200;
const H: u32 = 40;

fn renderer() -> Option<Renderer> {
    match Renderer::headless() {
        Ok(r) => Some(r),
        Err(e) if std::env::var_os("CI").is_some() => {
            eprintln!("renderer unavailable, skipping: {e}");
            None
        }
        Err(e) => panic!("{e}"),
    }
}

fn texel(i: usize) -> [u8; 4] {
    [30 + 20 * i as u8, 250 - 20 * i as u8, 60 + 10 * i as u8, 255]
}

const WHITE: [f32; 4] = [1.0; 4];
const BLACK: [f32; 4] = [0.0, 0.0, 0.0, 1.0];

#[allow(clippy::too_many_arguments)]
fn quad(
    ui: &mut UiDrawData,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    color: [f32; 4],
    texture: Option<Arc<Texture>>,
    clip: Option<[f32; 4]>,
) {
    let first = ui.vertices.len() as u32;
    let v = |px: f32, py: f32| UiVertex { pos: [px, py], uv: [0.5, 0.5], color };
    let (x1, y1) = (x + w, y + h);
    ui.vertices.extend([v(x, y), v(x1, y), v(x1, y1), v(x, y), v(x1, y1), v(x, y1)]);
    ui.batches.push(UiBatch { first, count: 6, texture, view: None, clip });
}

#[test]
fn texture_and_clip_changes_share_draws() {
    let Some(mut r) = renderer() else { return };
    let rt = r.create_render_target(W, H);
    let textures: Vec<Arc<Texture>> = (0..10)
        .map(|i| {
            Arc::new(Texture {
                name: format!("t{i}"),
                width: 1,
                height: 1,
                source_width: 1,
                source_height: 1,
                srgb: true,
                mipmaps: false,
                rgba: texel(i).to_vec(),
                ..Default::default()
            })
        })
        .collect();
    let mut ui = UiDrawData { width: W, height: H, ..Default::default() };
    // Black background, then per column: a textured quad clipped to its left half, and a white quad clipped to
    // its own column. Every batch differs from the previous one in texture or clip.
    quad(&mut ui, 0.0, 0.0, W as f32, H as f32, BLACK, None, None);
    for (i, t) in textures.iter().enumerate() {
        let x = i as f32 * 20.0;
        quad(&mut ui, x, 0.0, 16.0, 16.0, WHITE, Some(t.clone()), Some([x, 0.0, x + 8.0, H as f32]));
        quad(&mut ui, x, 20.0, 40.0, 16.0, WHITE, None, Some([x, 20.0, x + 16.0, H as f32]));
    }
    assert_eq!(ui.batches.len(), 21);

    let before = r.stats().draw_calls;
    r.draw_ui(&ui, &rt);
    // Eight textures fit one draw; the ninth starts the second.
    assert_eq!(r.stats().draw_calls - before, 2);

    let px = r.readback_rgba(&rt).unwrap();
    let at = |x: u32, y: u32| -> [u8; 4] {
        let o = ((y * W + x) * 4) as usize;
        [px[o], px[o + 1], px[o + 2], px[o + 3]]
    };
    let close = |a: [u8; 4], b: [u8; 4]| (0..3).all(|c| (a[c] as i32 - b[c] as i32).abs() <= 2);
    for i in 0..10u32 {
        let x = i * 20;
        assert!(close(at(x + 4, 8), texel(i as usize)), "column {i}: {:?}", at(x + 4, 8));
        assert!(close(at(x + 12, 8), [0, 0, 0, 255]), "column {i} clipped: {:?}", at(x + 12, 8));
        assert!(close(at(x + 8, 28), [255, 255, 255, 255]), "column {i} white: {:?}", at(x + 8, 28));
        assert!(close(at(x + 17, 28), [0, 0, 0, 255]), "column {i} white clipped: {:?}", at(x + 17, 28));
    }
}

#[test]
fn clip_edges_match_scissor_rounding() {
    let Some(mut r) = renderer() else { return };
    let rt = r.create_render_target(W, H);
    let mut ui = UiDrawData { width: W, height: H, ..Default::default() };
    quad(&mut ui, 0.0, 0.0, W as f32, H as f32, BLACK, None, None);
    // Fractional clip: floor/ceil outward, like the scissor rectangle it replaces ([10, 5] .. [21, 13]).
    quad(&mut ui, 0.0, 0.0, W as f32, H as f32, WHITE, None, Some([10.4, 5.6, 20.2, 12.1]));
    // Fully clipped batches draw nothing.
    quad(&mut ui, 0.0, 0.0, W as f32, H as f32, WHITE, None, Some([50.0, 0.0, 50.0, 40.0]));
    r.draw_ui(&ui, &rt);
    let px = r.readback_rgba(&rt).unwrap();
    let lit = |x: u32, y: u32| px[((y * W + x) * 4) as usize] > 128;
    for y in 0..H {
        for x in 0..60 {
            let inside = (10..21).contains(&x) && (5..13).contains(&y);
            assert_eq!(lit(x, y), inside, "({x}, {y})");
        }
    }
}

#[test]
fn ui_point_filter_keeps_sharp_texels_and_batches_with_linear() {
    let Some(mut r) = renderer() else { return };
    let rt = r.create_render_target(W, H);
    let make = |name: &str, filter_mode: i32| {
        Arc::new(Texture {
            name: name.into(),
            width: 2,
            height: 1,
            source_width: 2,
            source_height: 1,
            srgb: false,
            mipmaps: false,
            wrap_mode: 1,
            filter_mode,
            aniso_level: 1,
            rgba: vec![0, 0, 0, 255, 255, 255, 255, 255],
            ..Default::default()
        })
    };
    let point_tex = make("point2x1", 0);
    let linear_tex = make("linear2x1", 1);
    let mut ui = UiDrawData { width: W, height: H, ..Default::default() };
    let mut uv_quad = |x: f32, y: f32, w: f32, h: f32, texture: Arc<Texture>| {
        let first = ui.vertices.len() as u32;
        let (x1, y1) = (x + w, y + h);
        ui.vertices.extend([
            UiVertex { pos: [x, y], uv: [0.0, 0.0], color: WHITE },
            UiVertex { pos: [x1, y], uv: [1.0, 0.0], color: WHITE },
            UiVertex { pos: [x1, y1], uv: [1.0, 1.0], color: WHITE },
            UiVertex { pos: [x, y], uv: [0.0, 0.0], color: WHITE },
            UiVertex { pos: [x1, y1], uv: [1.0, 1.0], color: WHITE },
            UiVertex { pos: [x, y1], uv: [0.0, 1.0], color: WHITE },
        ]);
        ui.batches.push(UiBatch { first, count: 6, texture: Some(texture), view: None, clip: None });
    };
    let point_tex2 = make("point2x1_b", 0);
    uv_quad(0.0, 0.0, 40.0, 40.0, point_tex);
    uv_quad(80.0, 0.0, 40.0, 40.0, point_tex2);
    uv_quad(40.0, 0.0, 40.0, 40.0, linear_tex);

    let before = r.stats().draw_calls;
    r.draw_ui(&ui, &rt);
    assert_eq!(r.stats().draw_calls - before, 2, "consecutive point quads batch into 1 draw, linear splits into 2nd");

    let px = r.readback_rgba(&rt).unwrap();
    let r_at = |x: u32, y: u32| px[((y * W + x) * 4) as usize];
    // Point-filtered quad (x = 0..40): sharp black/white edge at x = 20, no grey bleed.
    assert!(r_at(18, 20) <= 2, "point left of edge should be black, got {}", r_at(18, 20));
    assert!(r_at(21, 20) >= 253, "point right of edge should be white, got {}", r_at(21, 20));
    // Bilinear-filtered quad (x = 40..80): smooth grey transition across x = 60.
    let bl_left = r_at(58, 20);
    let bl_right = r_at(61, 20);
    assert!(
        (20..=235).contains(&bl_left) && (20..=235).contains(&bl_right),
        "bilinear edge should blend, got left={bl_left} right={bl_right}"
    );
}
