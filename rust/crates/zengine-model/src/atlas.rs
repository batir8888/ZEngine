//! Merge export meshes without losing their skin or morph slots. Atlas packing
//! leaves chart orientation intact, so normal maps and woven directions retain
//! the original tangent frame. Padding is per chart, in output pixels.
use crate::{
    BMesh, EmbeddedTexture, FaceId, ModelDocument, ModelError, ModelMaterial, PartRole, Result,
    document::TextureSlot,
    pbr::{self, byte, srgb},
    surface_tools::insert,
    uv::{collect_seam_islands, face_uv_area, try_shelf_pack},
};
use image::{Rgb, RgbImage, Rgba, RgbaImage};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use zengine_math::Vec2;

fn size() -> u32 {
    1024
}
fn mips() -> u32 {
    3
}
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Atlas {
    pub name: String,
    pub parts: Vec<String>,
    /// Slots such as the face or transparent eyes stay independent.
    #[serde(default)]
    pub keep: Vec<u16>,
    #[serde(default = "size")]
    pub size: u32,
    #[serde(default = "mips")]
    pub mip_levels: u32,
    #[serde(default)]
    pub padding: u32,
    /// Omit for maximum common density within the requested dimensions.
    #[serde(default)]
    pub texels_per_meter: Option<f32>,
}
struct Chart {
    faces: Vec<FaceId>,
    slot: u16,
    min: Vec2,
    size: Vec2,
    scale: f32,
}
fn mark_seams(mesh: &mut BMesh) {
    for edge in mesh.edge_ids().collect::<Vec<_>>() {
        let &[a, b] = mesh.edge_faces(edge) else {
            continue;
        };
        let (a, b) = (mesh.face(a).unwrap(), mesh.face(b).unwrap());
        let mismatch = mesh.edge(edge).unwrap().verts.iter().any(|id| {
            let uv = |f: &crate::bmesh::Face| f.loops[f.verts.iter().position(|v| v == id).unwrap()].uv;
            uv(a) != uv(b)
        });
        if mismatch || a.material != b.material {
            mesh.edge_mut(edge).unwrap().seam = true;
        }
    }
}

fn slots_mut(m: &mut ModelMaterial) -> [&mut Option<TextureSlot>; 6] {
    [
        &mut m.albedo_texture,
        &mut m.normal_texture,
        &mut m.metallic_roughness_texture,
        &mut m.occlusion_texture,
        &mut m.height_texture,
        &mut m.emissive_texture,
    ]
}

/// Hidden sources remain editable in the document. Compact only the export
/// copy, keeping all visible and LOD materials and preserving shared textures
/// without cloning hidden source parts, unused textures, or edit history.
pub fn compact_export(doc: &ModelDocument) -> Result<ModelDocument> {
    let mut parts: Vec<_> = doc
        .parts
        .iter()
        .filter(|p| {
            p.visible && matches!(p.role, PartRole::Main | PartRole::Lowpoly) || matches!(p.role, PartRole::Lod(_))
        })
        .cloned()
        .collect();
    let mut used = BTreeSet::new();
    for p in &parts {
        used.extend(p.mesh.face_ids().map(|f| p.mesh.face(f).unwrap().material));
    }
    let mut mats = Vec::with_capacity(used.len());
    let mut textures = Vec::new();
    let mut slots = BTreeMap::new();
    let mut ids = BTreeMap::new();
    for index in used {
        let mut mat =
            doc.materials.get(index as usize).ok_or_else(|| ModelError::invalid("missing export slot"))?.clone();
        for slot in slots_mut(&mut mat).into_iter().flatten() {
            if let TextureSlot::Embedded(i) = slot {
                let t = doc.textures.get(*i).ok_or_else(|| ModelError::invalid("missing export map"))?;
                *i = *ids.entry(*i).or_insert_with(|| {
                    textures.push(t.clone());
                    textures.len() - 1
                });
            }
        }
        slots.insert(index, mats.len() as u16);
        mats.push(mat);
    }
    for p in &mut parts {
        for id in p.mesh.face_ids().collect::<Vec<_>>() {
            let face = p.mesh.face_mut(id).unwrap();
            face.material = slots[&face.material];
        }
    }
    let mut designs = doc.designs.clone();
    let mut impostors = BTreeMap::new();
    for (key, mut meta) in designs.impostors {
        if parts.iter().any(|p| p.name == meta.part)
            && let (Some(&mat), Some(&tex)) = (slots.get(&(meta.material as u16)), ids.get(&meta.texture))
        {
            meta.material = mat as usize;
            meta.texture = tex;
            impostors.insert(key, meta);
        }
    }
    designs.impostors = impostors;
    Ok(ModelDocument {
        history: Default::default(),
        version: doc.version,
        name: doc.name.clone(),
        auto_smooth_deg: doc.auto_smooth_deg,
        parts,
        materials: mats,
        textures,
        skeleton: doc.skeleton.clone(),
        motion: doc.motion.clone(),
        curves: doc.curves.clone(),
        designs,
        recipe: doc.recipe.clone(),
    })
}

impl Atlas {
    pub fn apply(&self, doc: &mut ModelDocument) -> Result<BTreeMap<String, usize>> {
        if self.parts.is_empty()
            || self.parts.iter().collect::<BTreeSet<_>>().len() != self.parts.len()
            || !(32..=4096).contains(&self.size)
            || !(1..=10).contains(&self.mip_levels)
            || self.texels_per_meter.is_some_and(|x| !x.is_finite() || x <= 0.)
            || doc.part(&self.name).is_some()
        {
            return Err(ModelError::invalid(
                "use unique parts, size 32..4096, 1..10 mip levels and a positive optional density",
            ));
        }
        let pad = (1 << (self.mip_levels - 1)).max(self.padding);
        if pad >= self.size / 4 {
            return Err(ModelError::invalid("mip margin too wide for atlas"));
        }
        let mut merged = BMesh::new();
        let mut vertices = 0;
        let mut primitives = 0;
        let mut slots = BTreeSet::new();
        let mut weighted = None;
        let bind = doc.skeleton.bind_poses();
        let stats = |m: &BMesh| {
            let parts = m.to_render_meshes("atlas", doc.auto_smooth_deg, &bind);
            (parts.len(), parts.iter().map(|p| p.1.vertices.len()).sum::<usize>())
        };
        for name in &self.parts {
            let part = doc.part_or_default(Some(name))?;
            if !part.visible || !matches!(part.role, PartRole::Main | PartRole::Lowpoly) {
                return Err(ModelError::invalid("atlas needs visible main or lowpoly parts"));
            }
            if doc.parts.iter().any(|p| p.visible && p.parent.as_ref() == Some(name) && !self.parts.contains(&p.name)) {
                return Err(ModelError::invalid("include all visible descendants of merged parents"));
            }
            let mut mesh = doc.world_mesh(part, true);
            for v in mesh.vert_ids() {
                let weights = &mesh.vert(v).unwrap().weights;
                let bound = weights.iter().any(|&(_, w)| w > 0.);
                if weighted.replace(bound).is_some_and(|x| x != bound)
                    || weights.iter().any(|&(i, _)| i as usize >= bind.len() || i >= 256)
                {
                    return Err(ModelError::invalid("atlas parts need a single valid skeleton or all rigid geometry"));
                }
            }
            for shape in &mesh.morphs {
                if merged.morphs.iter().any(|s| s.name == shape.name && s.default_weight != shape.default_weight) {
                    return Err(ModelError::invalid("incompatible default morph weights"));
                }
            }
            let faces = mesh.face_ids().collect::<Vec<_>>();
            slots.extend(faces.iter().map(|&f| mesh.face(f).unwrap().material));
            mesh.tag_faces(name, &faces);
            let (p, v) = stats(&mesh);
            primitives += p;
            vertices += v;
            merged.append(&mesh, 0);
        }
        if self.keep.iter().any(|i| !slots.contains(i)) || slots.iter().any(|&i| i as usize >= doc.materials.len()) {
            return Err(ModelError::invalid("missing source or separate material"));
        }
        mark_seams(&mut merged);
        let mut charts = Vec::new();
        for faces in collect_seam_islands(&merged) {
            let slot = merged.face(faces[0]).unwrap().material;
            if self.keep.contains(&slot) {
                continue;
            }
            let mut min = Vec2::new(f32::MAX, f32::MAX);
            let mut max = Vec2::new(f32::MIN, f32::MIN);
            let (mut area, mut uv) = (0., 0.);
            for &id in &faces {
                let f = merged.face(id).unwrap();
                for l in &f.loops {
                    min.x = min.x.min(l.uv.x);
                    min.y = min.y.min(l.uv.y);
                    max.x = max.x.max(l.uv.x);
                    max.y = max.y.max(l.uv.y);
                }
                area += merged.face_area(id);
                uv += face_uv_area(&merged, id);
            }
            if uv <= 1e-12 || area <= 1e-12 || !uv.is_finite() || !area.is_finite() {
                return Err(ModelError::invalid("unwrap zero-area islands before packing the atlas"));
            }
            let scale = (area / uv).sqrt();
            charts.push(Chart { faces, slot, min, size: max - min, scale });
        }
        if charts.is_empty() {
            return Err(ModelError::selection("no charts to pack"));
        }
        charts.sort_by(|a, b| (b.size.y * b.scale).total_cmp(&(a.size.y * a.scale)));
        let pixels = self.size as f32;
        let layout = |density: f32| {
            // Pack whole texel cells. A tiny tip can occupy a fraction of a
            // pixel in UV space while still owning that pixel and its gutter.
            let sizes = charts
                .iter()
                .map(|c| {
                    let v = c.size * (density * c.scale);
                    Vec2::new(v.x.ceil().max(1.), v.y.ceil().max(1.))
                })
                .collect::<Vec<_>>();
            try_shelf_pack(&sizes, pixels, pad as f32 * 2.)
        };
        let density = if let Some(value) = self.texels_per_meter {
            value
        } else {
            let bound = charts.iter().map(|c| pixels / (c.size.x.max(c.size.y) * c.scale)).fold(f32::MAX, f32::min);
            let (mut lo, mut hi) = (0., bound);
            for _ in 0..24 {
                let mid = (lo + hi) * 0.5;
                if layout(mid).is_some() {
                    lo = mid;
                } else {
                    hi = mid;
                }
            }
            lo
        };
        let origins = layout(density)
            .filter(|_| density > 0.)
            .ok_or_else(|| ModelError::invalid("atlas too small for chart density and margins"))?;
        let used = charts.iter().map(|c| c.slot).collect::<BTreeSet<_>>();
        let source = pbr::Sources::new(doc, used.iter().copied())?;
        let emissive = used.iter().flat_map(|&i| doc.materials[i as usize].emissive).fold(1., f32::max);
        let height = used.iter().any(|&i| doc.materials[i as usize].height_texture.is_some());
        let has_normal = used.iter().any(|&i| doc.materials[i as usize].normal_texture.is_some());
        let glow = used.iter().any(|&i| doc.materials[i as usize].emissive != [0.; 3]);
        let ao = used.iter().any(|&i| doc.materials[i as usize].occlusion_texture.is_some());
        let size = self.size;
        let mut color = RgbaImage::new(size, size);
        let mut normal = has_normal.then(|| RgbImage::from_pixel(size, size, Rgb([128, 128, 255])));
        let mut packed = RgbImage::from_pixel(size, size, Rgb([255, 255, 0]));
        let mut emission = glow.then(|| RgbImage::new(size, size));
        let mut relief = height.then(|| RgbImage::new(size, size));
        let mut groups = Vec::<u16>::new();
        let mut subpixel = 0;
        for (c, cell) in charts.iter().zip(origins) {
            let scale = c.scale * density;
            let extent = c.size * scale;
            if !scale.is_finite() || !(extent.x > 0. && extent.y > 0.) {
                return Err(ModelError::invalid("atlas chart has an invalid extent"));
            }
            subpixel += usize::from(extent.x < 1. || extent.y < 1.);
            let size_px = Vec2::new(extent.x.ceil(), extent.y.ceil());
            let origin = cell + (size_px - extent) * 0.5;
            let material = &doc.materials[c.slot as usize];
            let group =
                groups.iter().position(|&i| compatible(&doc.materials[i as usize], material)).unwrap_or_else(|| {
                    groups.push(c.slot);
                    groups.len() - 1
                });
            let new_slot = u16::try_from(doc.materials.len() + group)
                .map_err(|_| ModelError::invalid("too many material slots"))?;
            for &fid in &c.faces {
                let face = merged.face_mut(fid).unwrap();
                face.material = new_slot;
                for l in &mut face.loops {
                    l.uv = (origin + (l.uv - c.min) * scale) * (1. / pixels);
                }
            }
            // Duplicate edge pixels into each chart's gutter. Using the source
            // chart directly avoids averaging in colours from the next island.
            let span = |a: f32, d: f32| {
                (a.floor().max(0.0) as u32).saturating_sub(pad)..((a + d).ceil() as u32 + pad).min(size)
            };
            let offset = |texel: u32, origin: f32, width: f32| {
                if width < 1. { width * 0.5 } else { (texel as f32 + 0.5 - origin).clamp(0.5, width - 0.5) }
            };
            for y in span(cell.y, size_px.y) {
                for x in span(cell.x, size_px.x) {
                    let rel = Vec2::new(offset(x, origin.x, extent.x), offset(y, origin.y, extent.y));
                    let value = source.sample(c.slot, c.min + rel * (1. / scale));
                    let [r, g, b, a] = value.color;
                    color.put_pixel(x, y, Rgba([srgb(r), srgb(g), srgb(b), byte(a)]));
                    packed.put_pixel(x, y, Rgb([byte(value.occlusion), byte(value.roughness), byte(value.metallic)]));
                    if let Some(img) = &mut normal {
                        img.put_pixel(
                            x,
                            y,
                            Rgb([value.normal.x, value.normal.y, value.normal.z].map(|x| byte(0.5 + 0.5 * x))),
                        );
                    }
                    if let Some(img) = &mut emission {
                        img.put_pixel(x, y, Rgb(value.emission.map(|x| srgb(x / emissive))));
                    }
                    if let Some(img) = &mut relief {
                        img.put_pixel(x, y, Rgb([byte(value.height); 3]));
                    }
                }
            }
        }
        // Encode all atlas maps to PNG in parallel across CPU cores.
        let mut jobs: Vec<(&str, image::DynamicImage)> = vec![("albedo", color.into()), ("orm", packed.into())];
        let normal_pos = normal.map(|img| {
            let p = jobs.len();
            jobs.push(("normal", img.into()));
            p
        });
        let emission_pos = emission.map(|img| {
            let p = jobs.len();
            jobs.push(("emission", img.into()));
            p
        });
        let relief_pos = relief.map(|img| {
            let p = jobs.len();
            jobs.push(("height", img.into()));
            p
        });
        let atlas_name = &self.name;
        let textures: Result<Vec<EmbeddedTexture>> = jobs
            .into_par_iter()
            .map(|(name, img)| {
                let mut raw = Vec::new();
                img.write_to(&mut std::io::Cursor::new(&mut raw), image::ImageFormat::Png)
                    .map_err(|e| ModelError::io(e.to_string()))?;
                Ok(EmbeddedTexture { name: format!("{atlas_name}_{name}"), mime: "image/png".into(), png_bytes: raw })
            })
            .collect();
        let textures = textures?;
        let base_idx = doc.textures.len();
        let albedo = Some(TextureSlot::Embedded(base_idx));
        let packed = Some(TextureSlot::Embedded(base_idx + 1));
        let normal = normal_pos.map(|p| TextureSlot::Embedded(base_idx + p));
        let emission = emission_pos.map(|p| TextureSlot::Embedded(base_idx + p));
        let relief = relief_pos.map(|p| TextureSlot::Embedded(base_idx + p));
        let materials = groups
            .iter()
            .enumerate()
            .map(|(index, &slot)| {
                let mut m = doc.materials[slot as usize].clone();
                m.name = format!("{}_atlas_{index}", self.name);
                m.base_color = [1.; 4];
                m.metallic = 1.;
                m.roughness = 1.;
                m.normal_scale = 1.;
                m.occlusion_strength = 1.;
                m.emissive = if glow { [emissive; 3] } else { [0.; 3] };
                m.albedo_texture = albedo.clone();
                m.normal_texture = normal.clone();
                m.metallic_roughness_texture = packed.clone();
                m.occlusion_texture = if ao { packed.clone() } else { None };
                m.height_texture = relief.clone();
                m.emissive_texture = emission.clone();
                m
            })
            .collect::<Vec<_>>();
        let (after, v) = stats(&merged);
        insert(doc, &self.name, merged)?;
        for p in &self.parts {
            doc.part_mut(p).unwrap().visible = false;
        }
        doc.materials.extend(materials);
        doc.textures.extend(textures);
        doc.designs.atlases.insert(self.name.clone());
        Ok(BTreeMap::from([
            ("charts".into(), charts.len()),
            ("subpixel_charts".into(), subpixel),
            ("primitives_before".into(), primitives),
            ("primitives_after".into(), after),
            ("vertices_before".into(), vertices),
            ("vertices_after".into(), v),
            ("materials_before".into(), slots.len()),
            ("materials_after".into(), groups.len() + self.keep.iter().collect::<BTreeSet<_>>().len()),
            ("padding_px".into(), pad as usize),
            ("texels_per_meter".into(), density.round() as usize),
        ]))
    }
}
fn compatible(a: &ModelMaterial, b: &ModelMaterial) -> bool {
    a.double_sided == b.double_sided
        && a.style == b.style
        && a.alpha_mode == b.alpha_mode
        && (a.alpha_mode != crate::document::AlphaMode::Mask || a.alpha_cutoff == b.alpha_cutoff)
}
