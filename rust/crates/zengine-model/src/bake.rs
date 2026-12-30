//! Highpoly -> Lowpoly texture map baking and document material transfer.

use std::collections::{BTreeMap, BTreeSet};

use image::{Rgb, RgbImage};
use serde::{Deserialize, Serialize};
use zengine_math::Vec3;

use crate::bmesh_bvh::TriBvh;
use crate::{ModelDocument, ModelError, Result, VertId, document::TextureSlot, pbr};
pub use zengine_model_tex::bake::{BakeMapKind, BakeOpts, BakeReport, bake_maps, encode_png, save_baked_maps};
pub(crate) use zengine_model_tex::bake::{
    Projection, bake, dilate_channel_subregion, dilate_image, dilate_image_subregion, texture,
};

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Cage {
    pub source: String,
    #[serde(default)]
    pub target_faces: Option<String>,
    #[serde(default)]
    pub source_faces: Option<String>,
    /// An artist-authored shell in matching vertex order. A scalar offset
    /// along target normals is used when no shell is supplied.
    #[serde(default)]
    pub shell: Option<String>,
    #[serde(default)]
    pub offset: Option<f32>,
    #[serde(default)]
    pub distance: Option<f32>,
    #[serde(default)]
    pub fallback: bool,
}

fn pbr_maps() -> Vec<BakeMapKind> {
    use BakeMapKind::*;
    vec![Albedo, Normal, Roughness, Metallic, Emissive]
}

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Transfer {
    pub part: String,
    pub cages: Vec<Cage>,
    #[serde(default = "pbr_maps")]
    pub maps: Vec<BakeMapKind>,
    #[serde(default)]
    pub options: BakeOpts,
    #[serde(default)]
    pub material: u16,
    #[serde(default)]
    pub allow_misses: bool,
}
impl Transfer {
    pub fn apply(&self, doc: &mut ModelDocument) -> Result<BTreeMap<String, usize>> {
        let (images, report) =
            bake_document(doc, &self.part, Some(self.material), &self.cages, &self.maps, &self.options)?;
        if report.missed > 0 && !self.allow_misses {
            return Err(ModelError::selection(format!("{} projection misses; check the cages", report.missed)));
        }
        let slot = embed(doc, &self.part, self.material, &images, report.emissive_scale)?;
        Ok(BTreeMap::from([
            ("material".into(), slot as usize),
            ("texels".into(), report.texels_baked),
            ("missed".into(), report.missed),
            ("ray_hits".into(), report.ray_hits),
            ("fallback_hits".into(), report.fallback_hits),
        ]))
    }
}

/// Each target triangle belongs to exactly one projection group, with an
/// independent source BVH. A nearest-point fallback never crosses groups.
pub fn bake_document(
    doc: &ModelDocument,
    part: &str,
    slot: Option<u16>,
    cages: &[Cage],
    maps: &[BakeMapKind],
    opts: &BakeOpts,
) -> Result<(Vec<(BakeMapKind, RgbImage)>, BakeReport)> {
    if !(1..=64).contains(&cages.len()) || opts.padding_px > 64 || maps.len() > 16 {
        return Err(ModelError::invalid("use 1..64 cages, padding <=64 and up to 16 maps"));
    }
    let low = doc.world_mesh(doc.part_or_default(Some(part))?, true);
    let active =
        low.face_ids().filter(|&id| slot.is_none_or(|s| low.face(id).unwrap().material == s)).collect::<BTreeSet<_>>();
    if active.is_empty() {
        return Err(ModelError::selection("no target faces for material"));
    }
    let mut selected = BTreeSet::new();
    let mut projections = Vec::new();
    let mut slots = BTreeSet::new();
    for c in cages {
        let src = doc.world_mesh(doc.part_or_default(Some(&c.source))?, true);
        let mut bvh = TriBvh::build(&src);
        if let Some(tag) = &c.source_faces {
            let set = src.face_tags.get(tag).ok_or_else(|| ModelError::selection("unknown highpoly face tag"))?;
            bvh = TriBvh::from_tris(bvh.tris.into_iter().filter(|t| set.contains(&t.face)).collect());
        }
        slots.extend(bvh.tris.iter().map(|t| t.material));
        let faces = if let Some(tag) = &c.target_faces {
            low.face_tags
                .get(tag)
                .ok_or_else(|| ModelError::selection("unknown lowpoly face tag"))?
                .intersection(&active)
                .copied()
                .collect()
        } else {
            active.clone()
        };
        if faces.is_empty() || faces.iter().any(|&id| !selected.insert(id)) {
            return Err(ModelError::selection("projection groups must be nonempty and disjoint"));
        }
        let cage = if let Some(name) = &c.shell {
            let shell = doc.world_mesh(doc.part_or_default(Some(name))?, true);
            if shell.vert_count() != low.vert_count() || shell.face_count() != low.face_count() || c.offset.is_some() {
                return Err(ModelError::invalid("shell must match the target topology and replaces offset"));
            }
            let mut points = vec![Vec3::ZERO; low.vert_slots()];
            let mut order = vec![VertId(0); low.vert_slots()];
            for (a, b) in low.vert_ids().zip(shell.vert_ids()) {
                points[a.0 as usize] = shell.pos(b);
                order[a.0 as usize] = b;
            }
            for (a, b) in low.face_ids().zip(shell.face_ids()) {
                if !low.face(a).unwrap().verts.iter().map(|i| order[i.0 as usize]).eq(shell
                    .face(b)
                    .unwrap()
                    .verts
                    .iter()
                    .copied())
                {
                    return Err(ModelError::topology("shell vertex order must agree with the target"));
                }
            }
            Some(points)
        } else {
            None
        };
        let distance = c.distance.unwrap_or(opts.max_ray_dist);
        let offset = c.offset.unwrap_or(opts.cage_offset);
        if !offset.is_finite() || !distance.is_finite() || distance <= 0. {
            return Err(ModelError::invalid("invalid projection shell limits"));
        }
        projections.push(Projection { bvh, faces: Some(faces), cage, offset, distance, fallback: c.fallback });
    }
    if selected != active {
        return Err(ModelError::selection("every target face needs a projection group"));
    }
    let emissive_scale =
        slots.iter().filter_map(|&i| doc.materials.get(i as usize)).flat_map(|m| m.emissive).fold(1., f32::max);
    let sources = pbr::sources(doc, slots)?;
    let result = bake(&low, maps, opts, &projections, Some(&sources), emissive_scale)?;
    if result.1.texels_baked == 0 {
        return Err(ModelError::selection("no hits inside the projection cages"));
    }
    Ok(result)
}

/// Embed the new maps in a private material if the target shares its source
/// slot. Pack metallic and roughness only once, preserving an untouched channel.
pub fn embed(
    doc: &mut ModelDocument,
    part: &str,
    material: u16,
    images: &[(BakeMapKind, RgbImage)],
    emissive_scale: f32,
) -> Result<u16> {
    let mut mat =
        doc.materials.get(material as usize).ok_or_else(|| ModelError::invalid("missing output material"))?.clone();
    let target = doc.part_or_default(Some(part))?;
    if !target.mesh.face_ids().any(|f| target.mesh.face(f).unwrap().material == material) {
        return Err(ModelError::selection("bake material not assigned to lowpoly mesh"));
    }
    let shared = doc
        .parts
        .iter()
        .any(|p| p.name != part && p.mesh.face_ids().any(|i| p.mesh.face(i).unwrap().material == material));
    let out = if shared {
        u16::try_from(doc.materials.len()).map_err(|_| ModelError::invalid("too many material slots"))?
    } else {
        material
    };
    let diagnostic = |kind: &BakeMapKind| {
        matches!(
            kind,
            BakeMapKind::ObjectNormal | BakeMapKind::Thickness | BakeMapKind::Curvature | BakeMapKind::MaterialId
        )
    };
    if images.iter().all(|(kind, _)| diagnostic(kind)) {
        return Err(ModelError::invalid("no material channels to embed; save diagnostic maps to files"));
    }
    let mut pending = Vec::new();
    let mut packed: Option<RgbImage> = None;
    for (kind, img) in images {
        if matches!(kind, BakeMapKind::Metallic | BakeMapKind::Roughness) {
            if packed.is_none() {
                let (w, h) = img.dimensions();
                let source = if let Some(TextureSlot::Embedded(i)) = mat.metallic_roughness_texture {
                    let bytes = &doc
                        .textures
                        .get(i)
                        .ok_or_else(|| ModelError::invalid("missing source metallic map"))?
                        .png_bytes;
                    let old = image::load_from_memory(bytes).map_err(|e| ModelError::io(e.to_string()))?.to_rgb8();
                    image::imageops::resize(&old, w, h, image::imageops::FilterType::Triangle)
                } else {
                    RgbImage::from_pixel(w, h, Rgb([255; 3]))
                };
                packed = Some(source);
            }
            let idx = if *kind == BakeMapKind::Metallic {
                mat.metallic = 1.;
                2
            } else {
                mat.roughness = 1.;
                1
            };
            let output = packed.as_mut().unwrap();
            if output.dimensions() != img.dimensions() {
                return Err(ModelError::invalid("packed map size mismatch"));
            }
            for (dst, s) in output.pixels_mut().zip(img.pixels()) {
                dst[idx] = s[0];
            }
            continue;
        }
        if diagnostic(kind) {
            continue;
        }
        let id = Some(TextureSlot::Embedded(doc.textures.len() + pending.len()));
        pending.push(texture(format!("{part}_{kind:?}"), img)?);
        match kind {
            BakeMapKind::Normal => {
                mat.normal_texture = id;
                mat.normal_scale = 1.;
            }
            BakeMapKind::Height => mat.height_texture = id,
            BakeMapKind::AmbientOcclusion => {
                mat.occlusion_texture = id;
                mat.occlusion_strength = 1.;
            }
            BakeMapKind::Albedo => {
                mat.albedo_texture = id;
                mat.base_color[..3].fill(1.);
            }
            BakeMapKind::Emissive => {
                mat.emissive_texture = id;
                mat.emissive = [emissive_scale; 3];
            }
            _ => {}
        }
    }
    if let Some(img) = packed {
        mat.metallic_roughness_texture = Some(TextureSlot::Embedded(doc.textures.len() + pending.len()));
        pending.push(texture(format!("{part}_metallic_roughness"), &img)?);
    }
    if shared {
        mat.name = format!("{}_{}", mat.name, part);
        doc.materials.push(mat);
        let mesh = &mut doc.part_mut(part).unwrap().mesh;
        for fid in mesh.face_ids().collect::<Vec<_>>() {
            let face = mesh.face_mut(fid).unwrap();
            if face.material == material {
                face.material = out;
            }
        }
    } else {
        doc.materials[out as usize] = mat;
    }
    doc.textures.extend(pending);
    Ok(out)
}
