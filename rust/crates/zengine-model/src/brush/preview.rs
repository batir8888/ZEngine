//! Headless brush authoring and swatches. All sample strokes go through the
//! regular PBR compositing path and only ever touch an in-memory document.
use super::{Brush, Resolved, library, parse, path, read, tip};
use crate::{
    EmbeddedTexture, ModelDocument, ModelError, ModelPart, Result,
    bake::encode_png,
    document::TextureSlot,
    paint::{Channel, PbrPaint, map_image},
    primitives,
    render_sheet::{self, SheetMode, SheetOpts, ViewSpec},
    screen::Frame,
};
use image::{DynamicImage, Rgb, RgbImage};
use serde::Deserialize;
use serde_json::{Value, json};
use std::path::Path;
use zengine_math::Vec3;

pub(super) fn output<'a>(out: Option<&'a Path>, suffix: &str, dry: bool) -> Result<&'a Path> {
    let dest = out
        .filter(|p| p.to_string_lossy().to_ascii_lowercase().ends_with(suffix))
        .ok_or_else(|| ModelError::invalid(format!("brush output needs a {suffix} path")))?;
    if !dry && let Some(parent) = dest.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent).map_err(|e| ModelError::io(e.to_string()))?;
    }
    Ok(dest)
}

fn save(brush: &Brush, out: Option<&Path>, dry: bool) -> Result<Value> {
    brush.validate()?;
    let dest = output(out, ".zbrush.json", dry)?;
    if !dry {
        let data = serde_json::to_string_pretty(brush).map_err(|e| ModelError::invalid(e.to_string()))?;
        std::fs::write(dest, data + "\n").map_err(|e| ModelError::io(e.to_string()))?;
    }
    Ok(json!({"path":dest,"name":brush.name,"version":brush.version,"channels":brush.channels,
        "tags":brush.tags,"seed":brush.stroke.seed,"dryRun":dry}))
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Import {
    name: Option<String>,
    tags: Vec<String>,
    material: u16,
    map: Option<Channel>,
    part: Option<String>,
    view: Option<ViewSpec>,
    size: Option<u32>,
    stroke: Option<Value>,
    channels: Option<Value>,
    hardness: Option<f32>,
    opacity: Option<f32>,
    #[serde(flatten)]
    convert: tip::Convert,
}

fn image(doc: &ModelDocument, size: u32, view: ViewSpec, capture: bool) -> Result<RgbImage> {
    let opts = SheetOpts {
        views: vec![view],
        tile_size: size,
        mode: SheetMode::Color,
        wireframe: false,
        ..Default::default()
    };
    let (_, img) = render_sheet::document_image(doc, &opts, capture)?;
    Ok(image::imageops::crop_imm(&img, 0, 0, size, size).to_image())
}

fn import(root: &Path, src: &str, opts: Import, out: Option<&Path>, dry: bool) -> Result<Value> {
    let lower = src.to_ascii_lowercase();
    let input = if lower.ends_with(".png") {
        tip::png(&read(root, src)?)?
    } else if lower.ends_with(".zmodel") {
        let mut doc = ModelDocument::load_file(&path(root, src))?;
        let img = if let Some(map) = opts.map {
            map_image(&doc, opts.material, map)?
        } else {
            if let Some(part) = opts.part {
                doc.part_or_default(Some(&part))?;
                for p in &mut doc.parts {
                    p.visible = p.name == part;
                }
            }
            let size = opts.size.unwrap_or(512);
            if !(128..=2048).contains(&size) {
                return Err(ModelError::invalid("use capture size 128..2048"));
            }
            image(&doc, size, opts.view.unwrap_or_else(|| ViewSpec::Named("front".into())), true)?
        };
        DynamicImage::ImageRgb8(img)
    } else {
        let alpha = if src.starts_with("builtin:") || lower.ends_with(".zbrush.json") {
            Resolved::load(root, src, None)?.mask
        } else {
            serde_json::from_slice(&read(root, src)?).map_err(|e| ModelError::invalid(format!("brush matrix: {e}")))?
        };
        DynamicImage::ImageLuma8(tip::grid(&alpha)?)
    };
    let mask = opts.convert.process(&input)?;
    let name =
        opts.name.unwrap_or_else(|| Path::new(src).file_stem().unwrap_or_default().to_string_lossy().into_owned());
    let brush = Brush {
        version: 1,
        name,
        tags: opts.tags,
        tip: tip::Tip::Embedded(mask),
        stroke: parse(opts.stroke.unwrap_or_else(|| json!({"mode":"single"})), "stroke")?,
        channels: parse(opts.channels.unwrap_or_else(|| json!({"albedo":[225,171,91]})), "channels")?,
        opacity: opts.opacity.unwrap_or(1.),
        hardness: opts.hardness.unwrap_or(1.),
        variants: Default::default(),
    };
    save(&brush, out, dry)
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Preview {
    variant: Option<String>,
    path: Option<String>,
    surface: Option<String>,
    model: Option<String>,
    part: Option<String>,
    view: Option<ViewSpec>,
    size: Option<u32>,
    map_size: Option<u32>,
    material: u16,
    radius: Option<f32>,
    points: Option<Vec<[f32; 3]>>,
    color: Option<[u8; 3]>,
    base: Option<[u8; 3]>,
    stroke: Option<Value>,
}

fn canvas(shape: &str, size: u32, base: [u8; 3]) -> Result<ModelDocument> {
    let mut doc = ModelDocument::new("Swatch");
    let mesh = match shape {
        "sphere" => primitives::uv_sphere(0.05, 48, 32, Vec3::ZERO)?,
        "plane" => {
            let mut plane = primitives::plane(0.1, 0.1, 4, 4, Vec3::ZERO);
            for id in plane.vert_ids().collect::<Vec<_>>() {
                let p = plane.pos(id);
                plane.vert_mut(id).unwrap().pos = Vec3::new(p.x, -p.z, 0.);
            }
            for f in plane.face_ids().collect::<Vec<_>>() {
                plane.flip_face(f);
            }
            plane
        }
        _ => return Err(ModelError::invalid("brush surface must be plane or sphere")),
    };
    doc.parts.push(ModelPart::new("Canvas", mesh));
    doc.textures.push(EmbeddedTexture {
        name: "Background".into(),
        mime: "image/png".into(),
        png_bytes: encode_png(&RgbImage::from_pixel(size, size, Rgb(base)))?,
    });
    doc.materials[0].albedo_texture = Some(TextureSlot::Embedded(0));
    Ok(doc)
}

fn swatch(root: &Path, res: &Resolved, opts: Preview) -> Result<(RgbImage, Value)> {
    let size = opts.size.unwrap_or(256);
    let mut map_size = opts.map_size.unwrap_or(size);
    if !(128..=2048).contains(&size) || !(16..=4096).contains(&map_size) {
        return Err(ModelError::invalid("use brush preview size 128..2048 and map_size 16..4096"));
    }
    let surface = opts.surface.as_deref().unwrap_or("plane");
    let mut doc = match &opts.model {
        Some(asset) => ModelDocument::load_file(&path(root, asset))?,
        None => canvas(surface, map_size, opts.base.unwrap_or([23, 46, 61]))?,
    };
    if opts.model.is_some()
        && opts.map_size.is_none()
        && let Some(material) = doc.materials.get(opts.material as usize)
        && let Some(TextureSlot::Embedded(index)) = material.albedo_texture
        && let Some(texture) = doc.textures.get(index)
    {
        map_size = image::ImageReader::new(std::io::Cursor::new(&texture.png_bytes))
            .with_guessed_format()
            .map_err(|e| ModelError::io(e.to_string()))?
            .into_dimensions()
            .map_err(|e| ModelError::invalid(e.to_string()))?
            .0;
    }
    let part = doc.part_or_default(opts.part.as_deref())?.name.clone();
    let view = opts.view.unwrap_or_else(|| ViewSpec::Named("front".into()));
    let frame: Frame = parse(json!({"view":view,"tile_size":size}), "preview frame")?;
    let scale = size as f32;
    let points = if let Some(p) = opts.points {
        p
    } else {
        match opts.path.as_deref().unwrap_or(if matches!(res.brush.stroke.mode, crate::paint::Mode::Single) {
            "dot"
        } else {
            "curve"
        }) {
            "dot" => vec![[scale * 0.5, scale * 0.5, 0.]],
            "line" => vec![[scale * 0.16, scale * 0.5, 0.], [scale * 0.84, scale * 0.5, 0.]],
            "curve" => (0..=32)
                .map(|i| {
                    let t = i as f32 / 32.;
                    [scale * (0.16 + 0.68 * t), scale * (0.5 - 0.085 * (t * std::f32::consts::TAU).sin()), 0.]
                })
                .collect(),
            _ => return Err(ModelError::invalid("preview path must be dot, line or curve")),
        }
    };
    let mut raw = json!({"part":part,"frame":frame,"material":opts.material,"size":map_size,"points":points,
        "radius":opts.radius.unwrap_or(scale*0.076),"stroke":opts.stroke});
    if let Some(color) = opts.color {
        raw["albedo"] = json!(color);
    }
    res.apply(&mut raw, None)?;
    if raw.get("albedo").is_none() {
        raw["albedo"] = json!([232, 192, 132]);
    }
    let mut paint: PbrPaint = parse(raw, "brush preview")?;
    let placement = paint.stroke.as_mut().unwrap();
    // Translate a fixed physical step using the actual preview camera scale.
    if let Some(m) = placement.step_m.take().or_else(|| placement.step_mm.take().map(|mm| mm / 1000.)) {
        let camera = frame.prepare(&doc, &part)?.cam;
        if !camera.ortho {
            return Err(ModelError::invalid("use an orthographic preview for fixed physical steps"));
        }
        placement.step_px = Some(m * scale / (2. * camera.half_extent));
    }
    let settings = json!(placement);
    let report = paint.apply(&mut doc)?;
    let img = if opts.model.is_none() && surface == "plane" {
        let atlas = map_image(&doc, 0, Channel::Albedo)?;
        if map_size == size {
            atlas
        } else {
            image::imageops::resize(&atlas, size, size, image::imageops::FilterType::Lanczos3)
        }
    } else {
        image(&doc, size, view, false)?
    };
    Ok((
        img,
        json!({"name":res.brush.name,"channels":res.brush.channels,"stroke":settings,"report":report,"asset":res.link}),
    ))
}

fn gallery(root: &Path) -> Result<RgbImage> {
    let mut atlas = RgbImage::from_pixel(976, 804, Rgb([16, 29, 39]));
    render_sheet::draw_text(&mut atlas, 24, 23, "ZENGINE / BRUSH LIBRARY", 3, Rgb([222, 237, 242]));
    render_sheet::draw_text(&mut atlas, 712, 27, "100 MM  /  SEED 1701", 2, Rgb([126, 167, 186]));
    for (i, key) in library::NAMES.iter().enumerate() {
        let x = 24 + (i % 3) as u32 * 316;
        let y = 68 + (i / 3) as u32 * 184;
        let res = Resolved::load(root, &format!("builtin:{key}"), None)?;
        let (image, _) = swatch(root, &res, Preview { size: Some(296), radius: Some(16.0), ..Default::default() })?;
        let crop = image::imageops::crop_imm(&image, 0, 84, 296, 128).to_image();
        image::imageops::replace(&mut atlas, &crop, x as i64, y as i64);
        render_sheet::draw_text(&mut atlas, x + 2, y + 139, &res.brush.name, 2, Rgb([210, 230, 239]));
        let channels = res.brush.channels.keys().map(String::as_str).collect::<Vec<_>>().join("  /  ");
        render_sheet::draw_text(&mut atlas, x + 2, y + 161, &channels, 1, Rgb([132, 181, 201]));
    }
    Ok(atlas)
}

pub(super) fn discover(root: &Path, dir: &Path, suffix: &str, result: &mut Vec<String>) -> Result<()> {
    for entry in std::fs::read_dir(dir).map_err(|e| ModelError::io(e.to_string()))? {
        let entry = entry.map_err(|e| ModelError::io(e.to_string()))?;
        let ty = entry.file_type().map_err(|e| ModelError::io(e.to_string()))?;
        let p = entry.path();
        if ty.is_dir() {
            discover(root, &p, suffix, result)?;
        } else if ty.is_file() && p.to_string_lossy().to_ascii_lowercase().ends_with(suffix) {
            result.push(p.strip_prefix(root).unwrap_or(&p).to_string_lossy().replace('\\', "/"));
        }
    }
    Ok(())
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Search {
    query: String,
    tag: Option<String>,
    channel: Option<String>,
}

impl Search {
    fn accepts(&self, item: &Value) -> bool {
        let query = self.query.to_lowercase();
        let contains =
            |field: &str, needle: &str| item[field].as_array().is_some_and(|values| values.iter().any(|v| v == needle));
        self.tag.as_ref().is_none_or(|tag| contains("tags", tag))
            && self.channel.as_ref().is_none_or(|channel| contains("channels", channel))
            && (query.is_empty()
                || ["name", "source", "tags"].iter().any(|key| item[key].to_string().to_lowercase().contains(&query)))
    }
}

pub fn command(
    root: &Path,
    action: &str,
    source: Option<&str>,
    opts: Value,
    out: Option<&Path>,
    dry: bool,
) -> Result<Value> {
    if action == "create" {
        let bytes = serde_json::to_vec(&opts).map_err(|e| ModelError::invalid(e.to_string()))?;
        let res = Resolved::from_bytes(root, "new brush", None, &bytes)?;
        for name in res.brush.variants.keys() {
            Resolved::from_bytes(root, "new brush", Some(name), &bytes)?;
        }
        return save(&res.brush, out, dry);
    }
    if action == "list" {
        let search: Search = parse(opts, "brush search")?;
        let mut catalog = Vec::new();
        let mut files = Vec::new();
        let assets = root.join("Assets");
        if assets.is_dir() {
            discover(root, &assets, ".zbrush.json", &mut files)?;
        }
        files.sort();
        for key in library::NAMES.iter().map(|s| format!("builtin:{s}")).chain(files) {
            let item = match Resolved::load(root, &key, None) {
                Ok(r) => {
                    json!({"source":key,"name":r.brush.name,"tags":r.brush.tags,"channels":r.brush.channels.keys().collect::<Vec<_>>(),
                    "seed":r.brush.stroke.seed,"variants":r.brush.variants.keys().collect::<Vec<_>>()})
                }
                Err(e) => json!({"source":key,"error":e.message}),
            };
            if search.accepts(&item) {
                catalog.push(item);
            }
        }
        if out.is_some() {
            let dest = output(out, ".png", dry)?;
            if !dry {
                render_sheet::save(&gallery(root)?, dest)?;
            }
        }
        return Ok(json!({"brushes":catalog,"builtins":library::NAMES.len(),"gallery":out}));
    }
    let src = source.ok_or_else(|| ModelError::invalid("provide a brush source"))?;
    if action == "users" {
        return super::update::users(root, src);
    }
    if action == "update" {
        return super::update::refresh(root, src, opts, out, dry);
    }
    if matches!(action, "import" | "capture") {
        return import(root, src, parse(opts, "brush import")?, out, dry);
    }
    let opts: Preview = parse(opts, "brush options")?;
    let res = Resolved::load(root, src, opts.variant.as_deref())?;
    match action {
        "inspect" => {
            let grid = tip::grid(&res.mask)?;
            if out.is_some() {
                let dest = output(out, ".png", dry)?;
                if !dry {
                    grid.save(dest).map_err(|e| ModelError::io(e.to_string()))?;
                }
            }
            Ok(json!({"asset":res.link,"stroke":res.brush.stroke,"channels":res.brush.channels,
                "tags":res.brush.tags,"size":grid.dimensions(),"variants":res.brush.variants.keys().collect::<Vec<_>>() }))
        }
        "preview" => {
            let dest = output(out, ".png", dry)?;
            let (img, mut report) = swatch(root, &res, opts)?;
            if !dry {
                render_sheet::save(&img, dest)?;
            }
            report["path"] = json!(dest);
            Ok(report)
        }
        "export" => {
            let mut brush = res.brush;
            brush.tip = tip::Tip::Embedded(res.mask);
            if opts.variant.is_some() {
                brush.variants.clear();
            }
            for (name, changes) in &mut brush.variants {
                let variant = Resolved::load(root, src, Some(name))?;
                if changes.get("tip").is_some() {
                    changes["tip"] = json!(variant.mask);
                }
            }
            save(&brush, out, dry)
        }
        _ => Err(ModelError::invalid(
            "use brush list, create, inspect, import, capture, preview, export, users or update",
        )),
    }
}
