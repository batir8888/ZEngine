//! Fast built-in CPU multi-view contact sheet renderer for AI agents:
//! renders 2x2 (or custom) orthographic & perspective views with studio clay/matcap/normals/UV/weights
//! shading, clean polygonal wireframe overlay (BMesh edges only — no triangulation diagonals),
//! tag highlighting, bbox close-up `focus`, side-by-side reference image tiling, axis triad,
//! scale bar, and crisp HUD labels without needing a GPU or editor window.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use image::{Rgb, RgbImage, imageops::FilterType};
use serde::{Deserialize, Serialize};
use zengine_math::{Aabb, DEG2RAD, Vec2, Vec3};

use crate::bmesh::{BMesh, EdgeId, FaceId, triangulate_polygon_indices};
use crate::document::{ModelDocument, PartRole, TextureSlot};
use crate::{ModelError, Result, review::SurfaceDelta};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SheetMode {
    /// Studio 3-point shaded clay with polygonal wireframe overlay.
    #[default]
    Clay,
    /// Studio lighting with material colours and embedded albedo maps.
    Color,
    /// Unlit tangent-space normal map, packed roughness channel or scalar height.
    NormalMap,
    Roughness,
    Height,
    /// High-contrast hidden-line polygonal wireframe on light background.
    Wireframe,
    /// World-space surface normals (instantly exposes inverted faces).
    Normals,
    /// 8x8 colored UV checkerboard (instantly exposes UV stretch and seams).
    UvChecker,
    /// Skinning bone weight heatmap (blue -> green -> yellow -> red).
    Weights,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(untagged)]
pub enum ViewSpec {
    /// Preset name: `"front"`, `"back"`, `"side"`/`"right"`, `"left"`, `"top"`, `"bottom"`, `"persp"`, `"persp_back"`.
    Named(String),
    Calibrated(crate::calibration::FixedView),
    Custom {
        label: String,
        azimuth_deg: f32,
        elevation_deg: f32,
        #[serde(default = "default_true")]
        ortho: bool,
    },
}

fn default_true() -> bool {
    true
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SheetOpts {
    #[serde(default)]
    pub clip: Option<String>,
    #[serde(default)]
    pub time: f32,
    #[serde(default)]
    pub controls: crate::motion::Weights,
    #[serde(default)]
    pub ik: Vec<crate::rig_tools::TwoBoneIk>,
    #[serde(default)]
    pub compare: Option<crate::reference::Comparison>,
    /// Inspect a multires level without touching the stored layers or export resolution.
    #[serde(default)]
    pub level: Option<usize>,
    /// Absolute pixel coordinates in the output PNG. The origin is at top left.
    #[serde(default)]
    pub picks: Vec<[u32; 2]>,
    #[serde(default = "default_views")]
    pub views: Vec<ViewSpec>,
    #[serde(default = "default_tile_size")]
    pub tile_size: u32,
    #[serde(default)]
    pub mode: SheetMode,
    #[serde(default = "default_true")]
    pub wireframe: bool,
    #[serde(default = "default_true")]
    pub evaluated: bool,
    /// Optional world-space bounding box `[min, max]` for close-up inspection.
    #[serde(default)]
    pub focus: Option<([f32; 3], [f32; 3])>,
    /// Face or edge tags highlighted in vivid crimson.
    #[serde(default)]
    pub highlight: Vec<String>,
    /// Optional reference images tiled alongside the rendered views.
    #[serde(default)]
    pub refs: Vec<PathBuf>,
    /// Optional bone Euler pose (degrees) for verifying rigged characters.
    #[serde(default)]
    pub pose: BTreeMap<String, [f32; 3]>,
    /// Optional morph target weights (0..1) for verifying blend shapes.
    #[serde(default)]
    pub morph_weights: BTreeMap<String, f32>,
    /// Optional bone name to visualize in `SheetMode::Weights` (default: max weight across all bones).
    #[serde(default)]
    pub weight_bone: Option<String>,
}

impl Default for SheetOpts {
    fn default() -> Self {
        Self {
            clip: None,
            time: 0.,
            controls: Default::default(),
            ik: Vec::new(),
            compare: None,
            level: None,
            picks: Vec::new(),
            views: default_views(),
            tile_size: default_tile_size(),
            mode: SheetMode::Clay,
            wireframe: true,
            evaluated: true,
            focus: None,
            highlight: Vec::new(),
            refs: Vec::new(),
            pose: BTreeMap::new(),
            morph_weights: BTreeMap::new(),
            weight_bone: None,
        }
    }
}

fn default_views() -> Vec<ViewSpec> {
    vec![
        ViewSpec::Named("front".into()),
        ViewSpec::Named("side".into()),
        ViewSpec::Named("top".into()),
        ViewSpec::Named("persp".into()),
    ]
}

fn default_tile_size() -> u32 {
    512
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SheetReport {
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub solved_pose: BTreeMap<String, [f32; 3]>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub solved_morphs: crate::motion::Weights,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub comparisons: Vec<crate::reference::Score>,
    /// In request order. Background, reference tiles and out-of-bounds samples are null.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hits: Vec<Option<SurfaceHit>>,
    pub width: u32,
    pub height: u32,
    pub views: Vec<String>,
    pub refs_loaded: usize,
    pub verts: usize,
    pub faces: usize,
    pub quads: usize,
    pub tris: usize,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SurfaceHit {
    pub part: Option<String>,
    pub face: u32,
    pub material: u16,
    pub world: [f32; 3],
    pub normal: [f32; 3],
    pub local: Option<[f32; 3]>,
    pub local_normal: Option<[f32; 3]>,
    pub uv: [f32; 2],
}

fn xyz(p: Vec3) -> [f32; 3] {
    [p.x, p.y, p.z]
}

/// Renders a multi-view contact sheet of a `ModelDocument` and writes it to `out_png`.
pub fn render_document_sheet(doc: &ModelDocument, opts: &SheetOpts, out_png: &Path) -> Result<SheetReport> {
    let (report, image) = document_image(doc, opts, false)?;
    save(&image, out_png)?;
    Ok(report)
}

pub(crate) fn document_image(doc: &ModelDocument, opts: &SheetOpts, capture: bool) -> Result<(SheetReport, RgbImage)> {
    document_frame(doc, opts, capture, SurfaceDelta::default())
}

fn document_frame(
    doc: &ModelDocument,
    opts: &SheetOpts,
    capture: bool,
    delta: SurfaceDelta,
) -> Result<(SheetReport, RgbImage)> {
    let mut combined = BMesh::new();
    let mut owners = Vec::new();
    let mut tracks = BTreeMap::new();
    let mut configured = opts.clone();
    for (index, part) in doc.parts.iter().enumerate() {
        if !part.visible || !matches!(part.role, PartRole::Main | PartRole::Lowpoly) {
            continue;
        }
        let mut preview;
        let source = if let Some(level) = opts.level
            && crate::multires::stack(part).is_some()
        {
            if !opts.evaluated {
                return Err(ModelError::invalid("level is incompatible with raw preview"));
            }
            preview = part.clone();
            if let crate::Modifier::Multires { stack } = &mut preview.modifiers[0] {
                if level > stack.layers.len() {
                    return Err(ModelError::invalid("preview level out of range"));
                }
                stack.layers.truncate(level);
                stack.channels.retain(|l| l.level <= level);
                if level == 0 {
                    preview.modifiers.remove(0);
                }
            }
            &preview
        } else {
            part
        };
        let eval = doc.world_mesh(source, opts.evaluated);
        if !opts.picks.is_empty() {
            owners.extend(eval.face_ids().map(|fid| (index, fid)));
        }
        let ids = combined.append(&eval, 0);
        if let Some(cmp) = &opts.compare {
            for mark in cmp.regions.iter().flat_map(|r| &r.landmarks) {
                if let crate::reference::Location::Vertex { part: name, vertex } = &mark.source
                    && *name == part.name
                {
                    let id = eval
                        .vert_ids()
                        .nth(*vertex)
                        .ok_or_else(|| ModelError::selection("landmark vertex out of range"))?;
                    tracks.insert((name.clone(), *vertex), ids[&id]);
                }
            }
        }
    }
    let mut state = if let Some(name) = &opts.clip {
        doc.motion.clips.get(name).ok_or_else(|| ModelError::not_found("missing animation clip"))?.sample(opts.time)?
    } else {
        crate::motion::Pose::default()
    };
    state.pose.extend(opts.pose.clone());
    state.morph_weights.extend(opts.morph_weights.clone());
    state.controls.extend(opts.controls.clone());
    for ik in &opts.ik {
        ik.solve(&doc.skeleton, &mut state.pose)?;
    }
    let state = crate::motion::solve(doc, state)?;
    crate::motion::deform(&mut combined, &doc.skeleton, &state);
    if let Some(cmp) = &mut configured.compare {
        for mark in cmp.regions.iter_mut().flat_map(|r| &mut r.landmarks) {
            if let crate::reference::Location::Vertex { part, vertex } = &mark.source {
                let id = tracks
                    .get(&(part.clone(), *vertex))
                    .ok_or_else(|| ModelError::selection("missing or hidden landmark part"))?;
                mark.source = crate::reference::Location::World { world: xyz(combined.pos(*id)) };
            }
        }
    }
    let opts = &configured;
    let weight_bone_idx = opts.weight_bone.as_deref().and_then(|n| doc.skeleton.find_bone(n));
    let mut palette = Vec::new();
    if matches!(opts.mode, SheetMode::Color | SheetMode::NormalMap | SheetMode::Height | SheetMode::Roughness) {
        let mut images = BTreeMap::new();
        let mut load = |slot: &Option<TextureSlot>| -> Result<Atlas> {
            if let Some(TextureSlot::Embedded(i)) = *slot {
                if let std::collections::btree_map::Entry::Vacant(entry) = images.entry(i) {
                    let tex = doc.textures.get(i).ok_or_else(|| ModelError::invalid("missing embedded texture"))?;
                    let img = image::load_from_memory(&tex.png_bytes).map_err(|e| ModelError::io(e.to_string()))?;
                    entry.insert(std::sync::Arc::new(img.to_rgb8()));
                }
                Ok(Some(images[&i].clone()))
            } else {
                Ok(None)
            }
        };
        for mat in &doc.materials {
            palette.push(Swatch {
                base: mat.base_color,
                image: load(&mat.albedo_texture)?,
                roughness: mat.roughness,
                emissive: mat.emissive,
                emission: load(&mat.emissive_texture)?,
                normal: load(&mat.normal_texture)?,
                packed: load(&mat.metallic_roughness_texture)?,
                height: load(&mat.height_texture)?,
            });
        }
    }
    let (mut report, image) = render_sheet(&combined, opts, weight_bone_idx, palette, capture, delta)?;
    if !opts.ik.is_empty() || !doc.motion.is_empty() {
        report.solved_pose = state.pose.clone();
        report.solved_morphs = state.morph_weights.clone();
    }
    for hit in report.hits.iter_mut().flatten() {
        let (index, fid) = owners[hit.face as usize];
        let part = &doc.parts[index];
        hit.part = Some(part.name.clone());
        hit.face = fid.0;
        let (world, orientation) = doc.world_transform(part);
        if orientation == 0.0
            || !state.pose.is_empty()
            || !state.translations.is_empty()
            || !state.morph_weights.is_empty()
        {
            hit.local = None;
            hit.local_normal = None;
        } else {
            let [x, y, z] = hit.world;
            hit.local = Some(xyz(world.inverse().transform_point(Vec3::new(x, y, z))));
            let [x, y, z] = hit.normal;
            hit.local_normal = Some(xyz(world.transposed().transform_dir(Vec3::new(x, y, z)).normalize()));
        }
    }
    Ok((report, image))
}

/// Renders a multi-view contact sheet of a single `BMesh` and writes it to `out_png`.
pub fn render_mesh_sheet(
    mesh: &BMesh,
    opts: &SheetOpts,
    weight_bone_idx: Option<usize>,
    out_png: &Path,
) -> Result<SheetReport> {
    let (report, image) = render_sheet(mesh, opts, weight_bone_idx, Vec::new(), false, SurfaceDelta::default())?;
    save(&image, out_png)?;
    Ok(report)
}

fn render_sheet(
    mesh: &BMesh,
    opts: &SheetOpts,
    weight_bone_idx: Option<usize>,
    palette: Vec<Swatch>,
    capture: bool,
    delta: SurfaceDelta,
) -> Result<(SheetReport, RgbImage)> {
    let summary = mesh.describe();
    let tile = opts.tile_size.clamp(128, 2048);

    // Pre-build highlight sets.
    let mut hl_faces: BTreeSet<FaceId> = BTreeSet::new();
    let mut hl_edges: BTreeSet<EdgeId> = BTreeSet::new();
    for tag in &opts.highlight {
        if let Some(fs) = mesh.face_tags.get(tag) {
            hl_faces.extend(fs.iter().copied());
        }
        if let Some(es) = mesh.edge_tags.get(tag) {
            hl_edges.extend(es.iter().copied());
        }
    }

    // Build scene triangles and polygonal wireframe edges once.
    let mut scene = build_render_scene(mesh, &hl_faces, &hl_edges, weight_bone_idx);
    scene.palette = palette;
    scene.delta = delta;
    let mut hits = vec![None; opts.picks.len()];
    let focus_bb = if let Some((mn, mx)) = opts.focus {
        Aabb { min: Vec3::new(mn[0], mn[1], mn[2]), max: Vec3::new(mx[0], mx[1], mx[2]) }
    } else if mesh.vert_count() > 0 {
        mesh.bounds()
    } else {
        Aabb { min: Vec3::new(-0.5, -0.5, -0.5), max: Vec3::new(0.5, 0.5, 0.5) }
    };

    // Load optional reference images.
    let mut ref_tiles: Vec<(String, RgbImage)> = Vec::new();
    let mut masks = Vec::new();
    let mut comparisons = Vec::new();
    if let Some(opts_cmp) = &opts.compare
        && (opts.refs.len() != opts.views.len()
            || opts.refs.is_empty()
            || (!opts_cmp.crops.is_empty() && opts_cmp.crops.len() != opts.refs.len()))
    {
        return Err(ModelError::invalid("comparison requires one reference (and optional crop) per view"));
    }
    if let Some(c) = &opts.compare
        && (c.regions.len() > 256 || c.regions.iter().any(|r| r.view >= opts.views.len()))
    {
        return Err(ModelError::invalid("use up to 256 regions and valid view indices"));
    }
    for rp in &opts.refs {
        if let Ok(img) = image::open(rp) {
            let label = rp.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "ref".into());
            if let Some(cmp) = &opts.compare {
                masks.push(cmp.mask(img, masks.len())?);
                ref_tiles.push((label, RgbImage::new(1, 1)));
                continue;
            }
            let resized = fit_image_in_tile(&img.to_rgb8(), tile);
            ref_tiles.push((label, resized));
        } else if opts.compare.is_some() {
            return Err(ModelError::io(format!("cannot load reference {}", rp.display())));
        }
    }

    let total_tiles = opts.views.len() + ref_tiles.len();
    let cols = if opts.compare.is_some() && opts.views.len() <= 4 {
        opts.views.len()
    } else if total_tiles <= 1 {
        1
    } else if total_tiles <= 4 {
        2
    } else {
        3
    };
    let rows = total_tiles.div_ceil(cols).max(1);
    let hud_h = 32u32;
    let sheet_w = cols as u32 * tile;
    let sheet_h = rows as u32 * tile + hud_h;

    let mut sheet = RgbImage::from_pixel(sheet_w, sheet_h, Rgb([26, 28, 33]));

    // Render each requested view tile.
    let mut view_labels = Vec::with_capacity(opts.views.len());
    for (idx, vs) in opts.views.iter().enumerate() {
        let cam = resolve_view(vs, &focus_bb);
        view_labels.push(cam.label.clone());
        let gx = (idx % cols) as u32 * tile;
        let gy = (idx / cols) as u32 * tile;
        let mut samples = BTreeMap::new();
        for &[x, y] in &opts.picks {
            if (gx..gx + tile).contains(&x) && (gy..gy + tile).contains(&y) {
                samples.insert((y - gy) * tile + x - gx, None);
            }
        }
        let (mut tile_img, depth) = render_tile(&scene, &cam, tile, opts.mode, opts.wireframe, &mut samples, capture);
        if let Some(mask) = masks.get(idx) {
            let (diff, mut score) = mask.compare(&depth, tile, &cam.label)?;
            let config = opts.compare.as_ref().unwrap();
            let regions = config.regions.iter().filter(|r| r.view == idx);
            if config.overlay > 0. || regions.clone().next().is_some() {
                let target = mask.overlay(&mut tile_img, score.model_bounds, config.overlay);
                if regions.clone().next().is_some() {
                    score.measure_regions(regions.cloned(), &cam, &depth, &target, tile, &mut tile_img)?;
                }
            }
            ref_tiles[idx] = (format!("IOU {:.1}%", score.iou * 100.), diff);
            comparisons.push(score);
        }
        for (i, &[x, y]) in opts.picks.iter().enumerate() {
            if (gx..gx + tile).contains(&x) && (gy..gy + tile).contains(&y) {
                hits[i] = samples[&((y - gy) * tile + x - gx)].clone();
            }
        }
        blit_tile(&mut sheet, &tile_img, gx, gy);
        if !capture {
            draw_rect_outline(&mut sheet, gx, gy, tile, tile, Rgb([60, 64, 74]));
        }
    }

    // Blit reference tiles.
    for (r_idx, (label, ref_img)) in ref_tiles.iter().enumerate() {
        let idx = opts.views.len() + r_idx;
        let gx = (idx % cols) as u32 * tile;
        let gy = (idx / cols) as u32 * tile;
        blit_tile(&mut sheet, ref_img, gx, gy);
        if opts.compare.is_some() {
            draw_text(&mut sheet, gx + 8, gy + 8, label, if tile >= 256 { 2 } else { 1 }, Rgb([255, 230, 120]));
            if tile >= 256 {
                draw_text(&mut sheet, gx + 8, gy + tile - 17, "EXTRA", 1, Rgb([253, 91, 79]));
                draw_text(&mut sheet, gx + 51, gy + tile - 17, "MISSING", 1, Rgb([36, 190, 224]));
            }
        } else {
            draw_text(&mut sheet, gx + 10, gy + 10, &format!("REF: {label}"), 2, Rgb([255, 230, 120]));
        }
        draw_rect_outline(&mut sheet, gx, gy, tile, tile, Rgb([90, 80, 50]));
    }

    // Bottom HUD summary bar
    let dims = summary.dimensions;
    let hud_text = format!(
        "V:{} F:{} (Q:{} T:{} N:{}) | DIM:{:.3}x{:.3}x{:.3}m | BND:{} NM:{}",
        summary.verts,
        summary.faces,
        summary.quads,
        summary.tris,
        summary.ngons,
        dims[0],
        dims[1],
        dims[2],
        summary.boundary_edges,
        summary.non_manifold_edges
    );
    let scale = if hud_text.len() as u32 * 12 + 20 <= sheet_w { 2 } else { 1 };
    let text = if hud_text.len() as u32 * 6 + 20 <= sheet_w {
        hud_text
    } else {
        format!("V:{} F:{}", summary.verts, summary.faces)
    };
    draw_text(&mut sheet, 10, rows as u32 * tile + 16 - 3 * scale, &text, scale, Rgb([220, 226, 236]));

    Ok((
        SheetReport {
            solved_pose: BTreeMap::new(),
            solved_morphs: BTreeMap::new(),
            comparisons,
            hits,
            width: sheet_w,
            height: sheet_h,
            views: view_labels,
            refs_loaded: ref_tiles.len(),
            verts: summary.verts,
            faces: summary.faces,
            quads: summary.quads,
            tris: summary.tris,
        },
        sheet,
    ))
}

pub(crate) fn save(sheet: &RgbImage, out_png: &Path) -> Result<()> {
    if let Some(parent) = out_png.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent).map_err(|e| ModelError::io(e.to_string()))?;
    }
    sheet.save(out_png).map_err(|e| ModelError::io(e.to_string()))
}

/// Keep both views in the same camera frame. In particular a translation or
/// scale edit must not disappear as a side effect of automatic framing.
pub(crate) fn pair(
    before: &ModelDocument,
    after: &ModelDocument,
    opts: &SheetOpts,
    scale: Option<f32>,
    out: &Path,
) -> Result<()> {
    if !out.extension().is_some_and(|s| s.eq_ignore_ascii_case("png")) {
        return Err(ModelError::invalid("use a .png output path for the comparison"));
    }
    if !(1..=8).contains(&opts.views.len()) || !opts.refs.is_empty() || opts.compare.is_some() {
        return Err(ModelError::invalid("comparison sheets need one to eight views and no external references"));
    }
    let distances = |doc: &ModelDocument, other: &ModelDocument| {
        scale.map(|s| SurfaceDelta::new(doc, other, s)).unwrap_or_default()
    };
    let (_, left) = document_frame(before, opts, false, distances(before, after))?;
    let (_, right) = document_frame(after, opts, false, distances(after, before))?;
    let w = left.width();
    let mut sheet = RgbImage::from_pixel(w * 2, left.height() + 32, Rgb([21, 24, 30]));
    image::imageops::replace(&mut sheet, &left, 0, 32);
    image::imageops::replace(&mut sheet, &right, w as i64, 32);
    for (x, label) in [(0, "BEFORE"), (w, "AFTER")] {
        draw_text(&mut sheet, x + 10, 9, label, 2, Rgb([226, 232, 240]));
        if let Some(max) = scale {
            let width = (w / 3).min(200);
            for i in 0..width {
                let [r, g, b] = weight_heatmap(i as f32 / width as f32);
                for y in 10..22 {
                    sheet.put_pixel(x + w - width - 10 + i, y, rgb_f(r, g, b));
                }
            }
            if w >= 320 {
                draw_text(&mut sheet, x + w - width - 113, 13, &format!("0-{max:.5} M"), 1, Rgb([226, 232, 240]));
            }
        }
    }
    save(&sheet, out)
}

// ------------------------------------------------------------------ scene data & software rasterizer

struct RenderTri {
    face: u32,
    material: u16,
    p: [Vec3; 3],
    n: [Vec3; 3],
    uv: [Vec2; 3],
    weight: [f32; 3],
    highlighted: bool,
    back_color_tint: f32,
}

struct RenderEdge {
    a: Vec3,
    b: Vec3,
    highlighted: bool,
    boundary: bool,
    sharp: bool,
}

pub(crate) struct RenderScene {
    delta: SurfaceDelta,
    palette: Vec<Swatch>,
    tris: Vec<RenderTri>,
    edges: Vec<RenderEdge>,
}

type Atlas = Option<std::sync::Arc<RgbImage>>;

struct Swatch {
    base: [f32; 4],
    image: Atlas,
    normal: Atlas,
    packed: Atlas,
    height: Atlas,
    roughness: f32,
    emissive: [f32; 3],
    emission: Atlas,
}

fn sample_map(img: &Atlas, uv: Vec2, default: [u8; 3]) -> [u8; 3] {
    img.as_ref().map_or(default, |img| {
        let texel = |a: f32, size: u32| ((a.rem_euclid(1.0) * size as f32) as u32).min(size - 1);
        img.get_pixel(texel(uv.x, img.width()), texel(uv.y, img.height())).0
    })
}

impl Swatch {
    fn mapped_normal(&self, tri: &RenderTri, uv: Vec2, n: Vec3) -> Vec3 {
        if self.normal.is_none() {
            return n;
        }
        let [a, b, c] = tri.uv;
        let du = b - a;
        let dv = c - a;
        let det = du.x * dv.y - du.y * dv.x;
        if det.abs() < 1e-12 {
            return n;
        }
        let [a, b, c] = tri.p;
        let tangent = ((b - a) * dv.y - (c - a) * du.y) / det;
        let tangent = (tangent - n * tangent.dot(n)).normalize();
        let bitangent = n.cross(tangent) * det.signum();
        let [x, y, z] = sample_map(&self.normal, uv, [128, 128, 255]).map(|v| v as f32 / 127.5 - 1.0);
        (tangent * x + bitangent * y + n * z).normalize()
    }

    fn rough(&self, uv: Vec2) -> f32 {
        (self.roughness * sample_map(&self.packed, uv, [255; 3])[1] as f32 / 255.0).clamp(0.0, 1.0)
    }

    fn shade(&self, uv: Vec2, light: f32, gloss: f32) -> Rgb<u8> {
        let rgb = sample_map(&self.image, uv, [255; 3]);
        let roughness = self.rough(uv);
        let spec = gloss.powf(8.0 + 96.0 * (1.0 - roughness)) * (0.32 - 0.28 * roughness);
        let emission = sample_map(&self.emission, uv, [255; 3]);
        let channel = |i: usize| {
            let linear = (rgb[i] as f32 / 255.0).powf(2.2) * self.base[i];
            (linear * light + spec + self.emissive[i] * (emission[i] as f32 / 255.).powf(2.2)).max(0.0).powf(1.0 / 2.2)
        };
        rgb_f(channel(0), channel(1), channel(2))
    }
}

fn build_render_scene(
    mesh: &BMesh,
    hl_faces: &BTreeSet<FaceId>,
    hl_edges: &BTreeSet<EdgeId>,
    weight_bone: Option<usize>,
) -> RenderScene {
    let mut vnormals = vec![Vec3::ZERO; mesh.vert_slots()];
    let mut vweights = vec![0.0f32; mesh.vert_slots()];
    for vid in mesh.vert_ids() {
        vnormals[vid.0 as usize] = mesh.vert_normal(vid);
        let v = mesh.vert(vid).unwrap();
        vweights[vid.0 as usize] = match weight_bone {
            Some(bi) => v.weights.iter().find(|&&(b, _)| b as usize == bi).map_or(0.0, |&(_, w)| w),
            None => v.weights.iter().map(|&(_, w)| w).fold(0.0f32, f32::max),
        };
    }

    let mut tris = Vec::with_capacity(mesh.face_count() * 2);
    for fid in mesh.face_ids() {
        let face = mesh.face(fid).unwrap();
        let fn_ = mesh.face_normal(fid);
        if fn_.length() < 1e-8 {
            continue;
        }
        let hl = hl_faces.contains(&fid);
        let tint = 1.0 - (face.material as f32 * 0.08).min(0.4);
        for [a, b, c] in triangulate_polygon_indices(mesh, &face.verts, fn_) {
            let ids = [face.verts[a], face.verts[b], face.verts[c]];
            let p = [mesh.pos(ids[0]), mesh.pos(ids[1]), mesh.pos(ids[2])];
            let n = if face.smooth {
                [
                    pick_n(vnormals[ids[0].0 as usize], fn_),
                    pick_n(vnormals[ids[1].0 as usize], fn_),
                    pick_n(vnormals[ids[2].0 as usize], fn_),
                ]
            } else {
                [fn_, fn_, fn_]
            };
            tris.push(RenderTri {
                face: fid.0,
                material: face.material,
                p,
                n,
                uv: [face.loops[a].uv, face.loops[b].uv, face.loops[c].uv],
                weight: [vweights[ids[0].0 as usize], vweights[ids[1].0 as usize], vweights[ids[2].0 as usize]],
                highlighted: hl,
                back_color_tint: tint,
            });
        }
    }

    let mut edges = Vec::with_capacity(mesh.edge_count());
    for eid in mesh.edge_ids() {
        let e = mesh.edge(eid).unwrap();
        edges.push(RenderEdge {
            a: mesh.pos(e.verts[0]),
            b: mesh.pos(e.verts[1]),
            highlighted: hl_edges.contains(&eid),
            boundary: mesh.is_boundary_edge(eid),
            sharp: e.sharp || e.crease > 0.01,
        });
    }
    RenderScene { tris, edges, palette: Vec::new(), delta: Default::default() }
}

#[inline]
fn pick_n(vn: Vec3, fn_: Vec3) -> Vec3 {
    if vn.length() > 1e-6 { vn } else { fn_ }
}

pub(crate) struct Camera {
    pub(crate) lens: crate::calibration::Lens,
    pub(crate) label: String,
    pub(crate) eye: Vec3,
    pub(crate) target: Vec3,
    pub(crate) right: Vec3,
    pub(crate) up: Vec3,
    pub(crate) forward: Vec3,
    pub(crate) ortho: bool,
    pub(crate) half_extent: f32,
    pub(crate) fov_tan: f32,
}

impl Camera {
    /// Shared pixel centres, depth and perspective-correct interpolation for
    /// inspection sheets, projected correspondence and the silhouette solver.
    pub(crate) fn rasterize(
        &self,
        points: [Vec3; 3],
        size: u32,
        zbuf: &mut [f32],
        mut fragment: impl FnMut(usize, [f32; 3]),
    ) {
        let sz_f = size as f32;
        let (Some(s0), Some(s1), Some(s2)) =
            (self.project(points[0], sz_f), self.project(points[1], sz_f), self.project(points[2], sz_f))
        else {
            return;
        };

        let area = edge_fn(s0, s1, s2);
        if area.abs() < 1e-4 {
            return;
        }
        let inv_area = 1.0 / area;

        let min_x = s0[0].min(s1[0]).min(s2[0]).floor().max(0.0) as i32;
        let max_x = s0[0].max(s1[0]).max(s2[0]).ceil().min(sz_f - 1.0) as i32;
        let min_y = s0[1].min(s1[1]).min(s2[1]).floor().max(0.0) as i32;
        let max_y = s0[1].max(s1[1]).max(s2[1]).ceil().min(sz_f - 1.0) as i32;

        for py in min_y..=max_y {
            for px in min_x..=max_x {
                let pt = [px as f32 + 0.5, py as f32 + 0.5, 0.0];
                let w0 = edge_fn(s1, s2, pt) * inv_area;
                let w1 = edge_fn(s2, s0, pt) * inv_area;
                let w2 = 1.0 - w0 - w1;
                if w0 < -1e-4 || w1 < -1e-4 || w2 < -1e-4 {
                    continue;
                }
                let (w0, w1, w2, depth) = if self.ortho {
                    (w0, w1, w2, s0[2] * w0 + s1[2] * w1 + s2[2] * w2)
                } else {
                    let (a, b, c) = (w0 / s0[2], w1 / s1[2], w2 / s2[2]);
                    let z = (a + b + c).recip();
                    (a * z, b * z, c * z, z)
                };
                let idx = (py as u32 * size + px as u32) as usize;
                if depth >= zbuf[idx] {
                    continue;
                }
                zbuf[idx] = depth;

                fragment(idx, [w0, w1, w2]);
            }
        }
    }

    pub(crate) fn ray(&self, pixel: Vec2, size: f32) -> (Vec3, Vec3) {
        let film = self.lens.unproject(pixel * (1. / size)).unwrap_or_default();
        let offset = self.right * film.x + self.up * film.y;
        if self.ortho {
            (self.eye + offset * self.half_extent, self.forward)
        } else {
            (self.eye, (self.forward + offset * self.fov_tan).normalize())
        }
    }

    /// Projects a world point into `(px, py, depth)` in pixel coordinates `[0..size]`, returning `None` if behind near plane.
    #[inline]
    pub(crate) fn project(&self, p: Vec3, size: f32) -> Option<[f32; 3]> {
        let rel = p - self.eye;
        let z = rel.dot(self.forward);
        if !self.ortho && z <= 1e-4 {
            return None;
        }
        let x = rel.dot(self.right);
        let y = rel.dot(self.up);
        let (ndc_x, ndc_y) = if self.ortho {
            (x / self.half_extent, y / self.half_extent)
        } else {
            let s = z * self.fov_tan;
            (x / s, y / s)
        };
        let pixel = self.lens.project(ndc_x, ndc_y) * size;
        Some([pixel.x, pixel.y, z])
    }
}

pub(crate) fn resolve_view(spec: &ViewSpec, bb: &Aabb) -> Camera {
    let (label, az_deg, el_deg, ortho) = match spec {
        ViewSpec::Calibrated(view) => return view.camera(),
        ViewSpec::Named(name) => match name.to_ascii_lowercase().as_str() {
            "front" => ("FRONT".to_owned(), 0.0f32, 0.0f32, true),
            "back" => ("BACK".to_owned(), 180.0, 0.0, true),
            "side" | "right" => ("SIDE (+X)".to_owned(), 90.0, 0.0, true),
            "left" => ("LEFT (-X)".to_owned(), -90.0, 0.0, true),
            "top" => ("TOP (+Y)".to_owned(), 0.0, 89.9, true),
            "bottom" => ("BOTTOM (-Y)".to_owned(), 0.0, -89.9, true),
            "persp_back" => ("PERSP BACK".to_owned(), 215.0, 24.0, false),
            _ => ("PERSP".to_owned(), 35.0, 24.0, false),
        },
        ViewSpec::Custom { label, azimuth_deg, elevation_deg, ortho } => {
            (label.to_uppercase(), *azimuth_deg, *elevation_deg, *ortho)
        }
    };

    let center = (bb.min + bb.max) * 0.5;
    let ext = (bb.max - bb.min).max(Vec3::ONE * 0.01);
    let radius = (ext.length() * 0.5).max(0.01);

    let az = az_deg * DEG2RAD;
    let el = el_deg * DEG2RAD;
    // Camera sits at `center + dir * dist`, looking toward `center`.
    // In ZEngine LH Y-up: front faces look toward -Z or +Z; az=0 places camera at +Z looking toward -Z (or -Z?):
    // az=0 -> dir = (0, 0, -1) -> camera at -Z looking +Z (standard front in LH D3D/Unity where +X is right, +Y up, +Z forward?
    // Wait: if camera is at (0,0,-d) looking +Z, then `forward = +Z`, `up = +Y`, `right = up x forward`? In LH: `Y x Z = +X`!
    // Yes! Camera at -Z looking +Z has +X on screen right and +Y on screen up!
    // Let's place az=0 at +Z? If camera at +Z looking -Z, `right = Y x (-Z) = -X`. Putting az=0 at `-Z` looking `+Z`
    // puts `+X` on the right of the FRONT view and `+Y` up — intuitive for left-handed coordinates!
    let cam_dir = Vec3::new(el.cos() * az.sin(), el.sin(), -el.cos() * az.cos()).normalize();
    let fov_deg = 36.0f32;
    let fov_tan = (fov_deg * 0.5 * DEG2RAD).tan();
    let dist = if ortho { radius * 4.0 } else { (radius * 1.25) / fov_tan };
    let eye = center + cam_dir * dist;
    let forward = (center - eye).normalize();
    let world_up = if forward.y.abs() > 0.98 { Vec3::FORWARD } else { Vec3::UP };
    let right = world_up.cross(forward).normalize();
    let up = forward.cross(right).normalize();

    // Compute exact projected half-extent of the focus bbox for tight framing in ortho views.
    let half_ext = if ortho {
        let corners = bbox_corners(bb);
        let mut max_xy = 0.01f32;
        for c in corners {
            let d = c - center;
            max_xy = max_xy.max(d.dot(right).abs()).max(d.dot(up).abs());
        }
        max_xy * 1.18
    } else {
        radius * 1.2
    };

    Camera {
        lens: Default::default(),
        label,
        eye,
        target: center,
        right,
        up,
        forward,
        ortho,
        half_extent: half_ext,
        fov_tan,
    }
}

fn bbox_corners(bb: &Aabb) -> [Vec3; 8] {
    let (a, b) = (bb.min, bb.max);
    [
        Vec3::new(a.x, a.y, a.z),
        Vec3::new(b.x, a.y, a.z),
        Vec3::new(a.x, b.y, a.z),
        Vec3::new(b.x, b.y, a.z),
        Vec3::new(a.x, a.y, b.z),
        Vec3::new(b.x, a.y, b.z),
        Vec3::new(a.x, b.y, b.z),
        Vec3::new(b.x, b.y, b.z),
    ]
}

struct DrawRanges {
    faces: Vec<std::ops::Range<usize>>,
    edges: Vec<usize>,
}
/// Contour editing never changes connectivity. Keep one set of draw
/// primitives and refit only changed faces and their shading neighbours.
pub(crate) struct PreviewCache {
    scene: RenderScene,
    parts: BTreeMap<String, DrawRanges>,
}
impl PreviewCache {
    pub(crate) fn new(doc: &ModelDocument) -> Self {
        let mut scene = RenderScene { tris: vec![], edges: vec![], palette: vec![], delta: Default::default() };
        let mut parts = BTreeMap::new();
        for p in doc.parts.iter().filter(|p| p.visible && matches!(p.role, PartRole::Main | PartRole::Lowpoly)) {
            let source = build_render_scene(&p.mesh, &BTreeSet::new(), &BTreeSet::new(), None);
            let world = doc.world_transform(p).0;
            let normal = world.inverse().transposed();
            let mut faces = vec![0..0; p.mesh.face_slots()];
            for mut t in source.tris {
                let range = &mut faces[t.face as usize];
                if range.start == range.end {
                    range.start = scene.tris.len();
                }
                range.end = scene.tris.len() + 1;
                t.p = t.p.map(|x| world.transform_point(x));
                t.n = t.n.map(|x| normal.transform_dir(x).normalize());
                scene.tris.push(t);
            }
            let mut edges = vec![0; p.mesh.edge_slots()];
            for (id, mut e) in p.mesh.edge_ids().zip(source.edges) {
                edges[id.0 as usize] = scene.edges.len();
                e.a = world.transform_point(e.a);
                e.b = world.transform_point(e.b);
                scene.edges.push(e);
            }
            parts.insert(p.name.clone(), DrawRanges { faces, edges });
        }
        Self { scene, parts }
    }
    pub(crate) fn refit(&mut self, doc: &ModelDocument, name: &str, ids: impl Iterator<Item = crate::VertId>) {
        let Some(p) = doc.part(name) else { return };
        let Some(ranges) = self.parts.get(name) else { return };
        let m = &p.mesh;
        let world = doc.world_transform(p).0;
        let normal = world.inverse().transposed();
        let mut touched = BTreeSet::new();
        for id in ids {
            for &eid in m.vert_edges(id) {
                let edge = &mut self.scene.edges[ranges.edges[eid.0 as usize]];
                let [a, b] = m.edge(eid).unwrap().verts;
                edge.a = world.transform_point(m.pos(a));
                edge.b = world.transform_point(m.pos(b));
            }
            for &f in m.vert_faces(id) {
                for &i in &m.face(f).unwrap().verts {
                    touched.extend(m.vert_faces(i).iter().copied());
                }
            }
        }
        let mut normals = zengine_core::FastMap::default();
        for id in touched {
            let range = ranges.faces[id.0 as usize].clone();
            let face = m.face(id).unwrap();
            let flat = m.face_normal(id);
            let triangles = triangulate_polygon_indices(m, &face.verts, flat);
            if flat.length() < 1e-8 || triangles.len() != range.len() {
                *self = Self::new(doc);
                return;
            }
            for (tri, corners) in self.scene.tris[range].iter_mut().zip(triangles) {
                let ids = corners.map(|i| face.verts[i]);
                tri.p = ids.map(|i| world.transform_point(m.pos(i)));
                tri.n = ids.map(|i| {
                    let local = if face.smooth {
                        pick_n(*normals.entry(i).or_insert_with(|| m.vert_normal(i)), flat)
                    } else {
                        flat
                    };
                    normal.transform_dir(local).normalize()
                });
            }
        }
    }

    pub(crate) fn preview(&self, cam: &Camera, tile: u32, wire: bool) -> (RgbImage, Vec<f32>) {
        render_tile(&self.scene, cam, tile, SheetMode::Clay, wire, &mut BTreeMap::new(), false)
    }
}

fn render_tile(
    scene: &RenderScene,
    cam: &Camera,
    size: u32,
    mode: SheetMode,
    wireframe: bool,
    samples: &mut BTreeMap<u32, Option<SurfaceHit>>,
    capture: bool,
) -> (RgbImage, Vec<f32>) {
    let bg = match mode {
        SheetMode::Wireframe => Rgb([242, 244, 248]),
        _ => Rgb([42, 46, 54]),
    };
    let mut img = RgbImage::from_pixel(size, size, if capture { Rgb([0; 3]) } else { bg });
    let mut zbuf = vec![f32::INFINITY; (size * size) as usize];
    let sz_f = size as f32;

    // Studio 3-point lighting attached to camera frame so silhouettes & creases always pop.
    let key_dir = (cam.right * 0.45 + cam.up * 0.65 - cam.forward * 0.65).normalize();
    let fill_dir = (-cam.right * 0.7 + cam.up * 0.25 - cam.forward * 0.4).normalize();
    let rim_dir = (cam.up * 0.5 + cam.forward * 0.85).normalize();

    // Rasterize filled triangles
    for tri in &scene.tris {
        cam.rasterize(tri.p, size, &mut zbuf, |idx, [w0, w1, w2]| {
            let n = (tri.n[0] * w0 + tri.n[1] * w1 + tri.n[2] * w2).normalize();
            let uv = tri.uv[0] * w0 + tri.uv[1] * w1 + tri.uv[2] * w2;
            if !samples.is_empty()
                && let Some(slot) = samples.get_mut(&(idx as u32))
            {
                let world = xyz(tri.p[0] * w0 + tri.p[1] * w1 + tri.p[2] * w2);
                *slot = Some(SurfaceHit {
                    part: None,
                    face: tri.face,
                    material: tri.material,
                    world,
                    normal: xyz(n),
                    local: Some(world),
                    local_normal: Some(xyz(n)),
                    uv: [uv.x, uv.y],
                });
            }
            let swatch = scene.palette.get(tri.material as usize);
            let color = if tri.highlighted {
                let ndl = n.dot(key_dir).abs().max(0.25);
                rgb_f(0.92 * ndl + 0.08, 0.16 * ndl, 0.16 * ndl)
            } else {
                match mode {
                    SheetMode::Wireframe => Rgb([232, 236, 242]),
                    SheetMode::NormalMap => {
                        Rgb(swatch.map_or([128, 128, 255], |s| sample_map(&s.normal, uv, [128, 128, 255])))
                    }
                    SheetMode::Height => Rgb(swatch.map_or([128; 3], |s| sample_map(&s.height, uv, [128; 3]))),
                    SheetMode::Roughness => Rgb([swatch.map_or(128, |s| (s.rough(uv) * 255.0).round() as u8); 3]),
                    SheetMode::Color => {
                        let n = swatch.map_or(n, |s| s.mapped_normal(tri, uv, n));
                        let sn = if n.dot(cam.forward) > 0.0 { -n } else { n };
                        let light = 0.27
                            + 0.68 * sn.dot(key_dir).max(0.0)
                            + 0.22 * sn.dot(fill_dir).max(0.0)
                            + 0.22 * sn.dot(rim_dir).max(0.0);
                        let gloss = sn.dot((key_dir - cam.forward).normalize()).max(0.0);
                        swatch.map_or_else(|| rgb_f(light, light, light), |s| s.shade(uv, light, gloss))
                    }
                    SheetMode::Clay => {
                        let is_back = n.dot(-cam.forward) < 0.0;
                        let sn = if is_back { -n } else { n };
                        let key = sn.dot(key_dir).max(0.0);
                        let fill = sn.dot(fill_dir).max(0.0);
                        let rim = sn.dot(rim_dir).max(0.0).powf(2.0);
                        let h = (key_dir - cam.forward).normalize();
                        let spec = sn.dot(h).max(0.0).powf(24.0) * 0.18;
                        let lum = (0.18 + 0.62 * key + 0.22 * fill + 0.18 * rim + spec) * tri.back_color_tint;
                        if is_back {
                            // Subtle warm tint for backfaces so flipped/open insides are immediately obvious
                            rgb_f(lum * 0.95, lum * 0.62, lum * 0.58)
                        } else {
                            rgb_f(lum * 0.88, lum * 0.90, lum * 0.94)
                        }
                    }
                    SheetMode::Normals => rgb_f(n.x * 0.5 + 0.5, n.y * 0.5 + 0.5, n.z * 0.5 + 0.5),
                    SheetMode::UvChecker => {
                        let cx = (uv.x * 8.0).floor() as i32;
                        let cy = (uv.y * 8.0).floor() as i32;
                        let check = (cx + cy) & 1 == 0;
                        let key = n.dot(key_dir).abs().max(0.35);
                        if check {
                            rgb_f(
                                (0.25 + 0.6 * uv.x.rem_euclid(1.0)) * key,
                                (0.25 + 0.6 * uv.y.rem_euclid(1.0)) * key,
                                0.75 * key,
                            )
                        } else {
                            rgb_f(0.18 * key, 0.20 * key, 0.24 * key)
                        }
                    }
                    SheetMode::Weights => {
                        let position = tri.p[0] * w0 + tri.p[1] * w1 + tri.p[2] * w2;
                        let w = scene.delta.sample(tri.face, position).unwrap_or_else(|| {
                            (tri.weight[0] * w0 + tri.weight[1] * w1 + tri.weight[2] * w2).clamp(0.0, 1.0)
                        });
                        let shade = 0.55 + 0.45 * n.dot(key_dir).abs();
                        let c = weight_heatmap(w);
                        rgb_f(c[0] * shade, c[1] * shade, c[2] * shade)
                    }
                }
            };
            img.put_pixel(idx as u32 % size, idx as u32 / size, color);
        });
    }

    // Draw clean polygonal wireframe edges using z-buffer with slight depth bias!
    if wireframe || mode == SheetMode::Wireframe {
        let depth_bias = (cam.half_extent * 0.008).max(1e-4);
        for edge in &scene.edges {
            let (Some(pa), Some(pb)) = (cam.project(edge.a, sz_f), cam.project(edge.b, sz_f)) else {
                continue;
            };
            let color = if edge.highlighted {
                Rgb([255, 45, 45])
            } else if edge.boundary {
                Rgb([255, 165, 35]) // Orange highlights open holes/boundaries!
            } else if edge.sharp {
                Rgb([70, 210, 255]) // Cyan highlights sharp/creased edges!
            } else if mode == SheetMode::Wireframe {
                Rgb([24, 28, 36])
            } else {
                Rgb([24, 28, 34])
            };
            draw_line_z(&mut img, &zbuf, size, pa, pb, depth_bias, color);
        }
    }

    // A captured brush must not include labels, the scale bar or an axis triad.
    if capture {
        return (img, zbuf);
    }
    // View label + axis triad
    draw_text(&mut img, 10, 10, &cam.label, 2, Rgb([235, 240, 248]));
    draw_axis_triad(&mut img, cam, size);
    if cam.ortho {
        draw_scale_bar(&mut img, cam.half_extent * 2.0, size);
    }
    let _ = cam.target;
    (img, zbuf)
}

#[inline]
fn edge_fn(a: [f32; 3], b: [f32; 3], c: [f32; 3]) -> f32 {
    (c[0] - a[0]) * (b[1] - a[1]) - (c[1] - a[1]) * (b[0] - a[0])
}

#[inline]
fn rgb_f(r: f32, g: f32, b: f32) -> Rgb<u8> {
    Rgb([(r.clamp(0.0, 1.0) * 255.0) as u8, (g.clamp(0.0, 1.0) * 255.0) as u8, (b.clamp(0.0, 1.0) * 255.0) as u8])
}

fn weight_heatmap(w: f32) -> [f32; 3] {
    if w < 0.25 {
        let t = w / 0.25;
        [0.12, 0.2 + 0.6 * t, 0.85]
    } else if w < 0.5 {
        let t = (w - 0.25) / 0.25;
        [0.12, 0.85, 0.85 * (1.0 - t)]
    } else if w < 0.75 {
        let t = (w - 0.5) / 0.25;
        [0.12 + 0.85 * t, 0.85, 0.05]
    } else {
        let t = (w - 0.75) / 0.25;
        [0.97, 0.85 * (1.0 - t), 0.05]
    }
}

fn draw_line_z(img: &mut RgbImage, zbuf: &[f32], size: u32, a: [f32; 3], b: [f32; 3], bias: f32, color: Rgb<u8>) {
    let dx = b[0] - a[0];
    let dy = b[1] - a[1];
    let steps = dx.abs().max(dy.abs()).ceil().min(size as f32 * 2.0) as i32;
    if steps <= 0 {
        return;
    }
    let sz_i = size as i32;
    for s in 0..=steps {
        let t = s as f32 / steps as f32;
        let x = (a[0] + dx * t).round() as i32;
        let y = (a[1] + dy * t).round() as i32;
        if x < 0 || y < 0 || x >= sz_i || y >= sz_i {
            continue;
        }
        let z = a[2] + (b[2] - a[2]) * t;
        let idx = (y as u32 * size + x as u32) as usize;
        if z <= zbuf[idx] + bias {
            img.put_pixel(x as u32, y as u32, color);
        }
    }
}

pub(crate) fn draw_line_2d(img: &mut RgbImage, x0: i32, y0: i32, x1: i32, y1: i32, color: Rgb<u8>) {
    let (w, h) = (img.width() as i32, img.height() as i32);
    let dx = (x1 - x0) as f32;
    let dy = (y1 - y0) as f32;
    let steps = dx.abs().max(dy.abs()).ceil() as i32;
    if steps <= 0 {
        return;
    }
    for s in 0..=steps {
        let t = s as f32 / steps as f32;
        let x = (x0 as f32 + dx * t).round() as i32;
        let y = (y0 as f32 + dy * t).round() as i32;
        if x >= 0 && y >= 0 && x < w && y < h {
            img.put_pixel(x as u32, y as u32, color);
        }
    }
}

fn draw_axis_triad(img: &mut RgbImage, cam: &Camera, size: u32) {
    let ox = 36i32;
    let oy = size as i32 - 36;
    let len = 22.0f32;
    let axes = [
        (Vec3::RIGHT, Rgb([235, 75, 75]), "X"),
        (Vec3::UP, Rgb([85, 220, 95]), "Y"),
        (Vec3::FORWARD, Rgb([85, 145, 245]), "Z"),
    ];
    for (dir, col, lbl) in axes {
        let sx = dir.dot(cam.right) * len;
        let sy = -dir.dot(cam.up) * len;
        let ex = ox + sx.round() as i32;
        let ey = oy + sy.round() as i32;
        draw_line_2d(img, ox, oy, ex, ey, col);
        if ex >= 4 && ey >= 4 {
            draw_text(img, (ex + 2) as u32, (ey - 3) as u32, lbl, 1, col);
        }
    }
}

fn draw_scale_bar(img: &mut RgbImage, world_width: f32, size: u32) {
    // Pick a clean round scale length (1, 2, 5 * 10^k) occupying ~15-30% of the tile width.
    let target = world_width * 0.22;
    let pow10 = 10.0f32.powf(target.log10().floor());
    let nice = if target / pow10 >= 5.0 {
        5.0 * pow10
    } else if target / pow10 >= 2.0 {
        2.0 * pow10
    } else {
        pow10
    };
    let px_len = ((nice / world_width) * size as f32).round().clamp(16.0, size as f32 * 0.45) as i32;
    let x1 = size as i32 - 14;
    let x0 = x1 - px_len;
    let y = size as i32 - 16;
    let col = Rgb([210, 218, 230]);
    draw_line_2d(img, x0, y, x1, y, col);
    draw_line_2d(img, x0, y - 4, x0, y + 4, col);
    draw_line_2d(img, x1, y - 4, x1, y + 4, col);
    let label = if nice >= 1.0 {
        format!("{nice:.2}m")
    } else if nice >= 0.01 {
        format!("{:.1}cm", nice * 100.0)
    } else {
        format!("{:.1}mm", nice * 1000.0)
    };
    draw_text(img, x0.max(4) as u32, (y - 14).max(4) as u32, &label, 1, col);
}

fn fit_image_in_tile(src: &RgbImage, tile: u32) -> RgbImage {
    let mut canvas = RgbImage::from_pixel(tile, tile, Rgb([28, 30, 36]));
    let (sw, sh) = (src.width().max(1), src.height().max(1));
    let scale = (tile as f32 / sw as f32).min(tile as f32 / sh as f32);
    let nw = ((sw as f32 * scale).round() as u32).clamp(1, tile);
    let nh = ((sh as f32 * scale).round() as u32).clamp(1, tile);
    let resized = image::imageops::resize(src, nw, nh, FilterType::Triangle);
    let ox = (tile - nw) / 2;
    let oy = (tile - nh) / 2;
    blit_tile(&mut canvas, &resized, ox, oy);
    canvas
}

fn blit_tile(dst: &mut RgbImage, src: &RgbImage, ox: u32, oy: u32) {
    let (dw, dh) = (dst.width(), dst.height());
    for y in 0..src.height() {
        if oy + y >= dh {
            break;
        }
        for x in 0..src.width() {
            if ox + x >= dw {
                break;
            }
            dst.put_pixel(ox + x, oy + y, *src.get_pixel(x, y));
        }
    }
}

fn draw_rect_outline(img: &mut RgbImage, x: u32, y: u32, w: u32, h: u32, col: Rgb<u8>) {
    let (iw, ih) = (img.width(), img.height());
    for dx in 0..w {
        if x + dx < iw {
            if y < ih {
                img.put_pixel(x + dx, y, col);
            }
            if y + h > 0 && y + h - 1 < ih {
                img.put_pixel(x + dx, y + h - 1, col);
            }
        }
    }
    for dy in 0..h {
        if y + dy < ih {
            if x < iw {
                img.put_pixel(x, y + dy, col);
            }
            if x + w > 0 && x + w - 1 < iw {
                img.put_pixel(x + w - 1, y + dy, col);
            }
        }
    }
}

// ------------------------------------------------------------------ compact 5x7 ASCII pixel font

pub(crate) fn draw_text(img: &mut RgbImage, mut x: u32, y: u32, text: &str, scale: u32, col: Rgb<u8>) {
    let (iw, ih) = (img.width(), img.height());
    let sc = scale.max(1);
    for ch in text.chars() {
        let glyph = glyph_5x7(ch.to_ascii_uppercase());
        for (row, &bits) in glyph.iter().enumerate() {
            for col_i in 0..5u32 {
                if (bits >> (4 - col_i)) & 1 != 0 {
                    for sy in 0..sc {
                        for sx in 0..sc {
                            let px = x + col_i * sc + sx;
                            let py = y + row as u32 * sc + sy;
                            if px < iw && py < ih {
                                img.put_pixel(px, py, col);
                            }
                        }
                    }
                }
            }
        }
        x += 6 * sc;
        if x >= iw {
            break;
        }
    }
}

fn glyph_5x7(c: char) -> [u8; 7] {
    match c {
        '0' => [0b01110, 0b10001, 0b10011, 0b10101, 0b11001, 0b10001, 0b01110],
        '1' => [0b00100, 0b01100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110],
        '2' => [0b01110, 0b10001, 0b00001, 0b00110, 0b01000, 0b10000, 0b11111],
        '3' => [0b11110, 0b00001, 0b00001, 0b01110, 0b00001, 0b00001, 0b11110],
        '4' => [0b00010, 0b00110, 0b01010, 0b10010, 0b11111, 0b00010, 0b00010],
        '5' => [0b11111, 0b10000, 0b11110, 0b00001, 0b00001, 0b10001, 0b01110],
        '6' => [0b01110, 0b10000, 0b11110, 0b10001, 0b10001, 0b10001, 0b01110],
        '7' => [0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b01000, 0b01000],
        '8' => [0b01110, 0b10001, 0b10001, 0b01110, 0b10001, 0b10001, 0b01110],
        '9' => [0b01110, 0b10001, 0b10001, 0b01111, 0b00001, 0b00001, 0b01110],
        'A' => [0b01110, 0b10001, 0b10001, 0b11111, 0b10001, 0b10001, 0b10001],
        'B' => [0b11110, 0b10001, 0b10001, 0b11110, 0b10001, 0b10001, 0b11110],
        'C' => [0b01110, 0b10001, 0b10000, 0b10000, 0b10000, 0b10001, 0b01110],
        'D' => [0b11100, 0b10010, 0b10001, 0b10001, 0b10001, 0b10010, 0b11100],
        'E' => [0b11111, 0b10000, 0b10000, 0b11110, 0b10000, 0b10000, 0b11111],
        'F' => [0b11111, 0b10000, 0b10000, 0b11110, 0b10000, 0b10000, 0b10000],
        'G' => [0b01110, 0b10001, 0b10000, 0b10111, 0b10001, 0b10001, 0b01110],
        'H' => [0b10001, 0b10001, 0b10001, 0b11111, 0b10001, 0b10001, 0b10001],
        'I' => [0b01110, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110],
        'J' => [0b00111, 0b00010, 0b00010, 0b00010, 0b10010, 0b10010, 0b01100],
        'K' => [0b10001, 0b10010, 0b10100, 0b11000, 0b10100, 0b10010, 0b10001],
        'L' => [0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b11111],
        'M' => [0b10001, 0b11011, 0b10101, 0b10001, 0b10001, 0b10001, 0b10001],
        'N' => [0b10001, 0b11001, 0b10101, 0b10011, 0b10001, 0b10001, 0b10001],
        'O' => [0b01110, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110],
        'P' => [0b11110, 0b10001, 0b10001, 0b11110, 0b10000, 0b10000, 0b10000],
        'Q' => [0b01110, 0b10001, 0b10001, 0b10001, 0b10101, 0b10010, 0b01101],
        'R' => [0b11110, 0b10001, 0b10001, 0b11110, 0b10100, 0b10010, 0b10001],
        'S' => [0b01111, 0b10000, 0b10000, 0b01110, 0b00001, 0b00001, 0b11110],
        'T' => [0b11111, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100],
        'U' => [0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110],
        'V' => [0b10001, 0b10001, 0b10001, 0b10001, 0b01010, 0b01010, 0b00100],
        'W' => [0b10001, 0b10001, 0b10001, 0b10001, 0b10101, 0b11011, 0b10001],
        'X' => [0b10001, 0b01010, 0b00100, 0b00100, 0b00100, 0b01010, 0b10001],
        'Y' => [0b10001, 0b01010, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100],
        'Z' => [0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b10000, 0b11111],
        ':' => [0b00000, 0b00100, 0b00100, 0b00000, 0b00100, 0b00100, 0b00000],
        '.' => [0b00000, 0b00000, 0b00000, 0b00000, 0b00000, 0b01100, 0b01100],
        '-' => [0b00000, 0b00000, 0b00000, 0b11111, 0b00000, 0b00000, 0b00000],
        '+' => [0b00000, 0b00100, 0b00100, 0b11111, 0b00100, 0b00100, 0b00000],
        '(' => [0b00010, 0b00100, 0b01000, 0b01000, 0b01000, 0b00100, 0b00010],
        ')' => [0b01000, 0b00100, 0b00010, 0b00010, 0b00010, 0b00100, 0b01000],
        '%' => [0b11001, 0b11001, 0b00010, 0b00100, 0b01000, 0b10011, 0b10011],
        '|' => [0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100],
        '/' => [0b00001, 0b00010, 0b00100, 0b00100, 0b01000, 0b10000, 0b00000],
        _ => [0; 7],
    }
}
