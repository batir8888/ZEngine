//! Universal game-asset packer (`model pack`, M-111):
//! merges multi-part props, environment assets, vegetation, or characters into a target draw-call and
//! texture-atlas budget while keeping `Opaque`, `Opaque` double-sided, `Cutout` (`AlphaMode::Mask`),
//! and `Blend` materials on separate slots and atlases (preserving cutout alpha channels), with
//! texel density control, automatic UV unwrap fallback, optional AO baking, LOD generation, and
//! optional impostor baking.

use std::collections::{BTreeMap, BTreeSet};

use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use smallvec::SmallVec;

use crate::atlas::{Atlas, compact_export};
use crate::bake::{BakeMapKind, BakeOpts, bake_maps, encode_png};
use crate::bmesh::{MorphTarget, VertId};
use crate::document::{AlphaMode, TextureSlot};
use crate::impostor::{ImpostorMode, ImpostorOpts, bake_impostor};
use crate::lod::{DecimateOpts, decimate};
use crate::uv::{UnwrapMethod, unwrap};
use crate::{BMesh, EmbeddedTexture, ModelDocument, ModelError, ModelPart, PartRole, Result};

fn default_name() -> String {
    "Packed".into()
}
fn default_one_usize() -> usize {
    1
}
fn default_size() -> u32 {
    1024
}
fn default_mips() -> u32 {
    3
}
fn default_true() -> bool {
    true
}
fn default_impostor_tile() -> u32 {
    64
}

/// Configuration for universal game-asset packing (`pack_asset` / `zengine model pack`).
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct PackOpts {
    /// Output packed part name (default `"Packed"`).
    #[serde(default = "default_name")]
    pub name: String,
    /// Optional subset of parts to pack; empty packs all visible `Main` and `Lowpoly` parts.
    #[serde(default)]
    pub parts: Vec<String>,
    /// Material slots kept independent (e.g. transparent glass or emissive screens).
    #[serde(default)]
    pub keep_materials: Vec<u16>,
    /// Maximum allowed draw calls (distinct materials on packed visible geometry, default `1`).
    #[serde(default = "default_one_usize")]
    pub max_draw_calls: usize,
    /// Maximum allowed texture atlases (default `1`).
    #[serde(default = "default_one_usize")]
    pub max_atlases: usize,
    /// Target atlas resolution in pixels (`32..=4096`, default `1024`).
    #[serde(default = "default_size")]
    pub atlas_size: u32,
    /// Target mip levels for automatic UV gutter padding (`1..=10`, default `3`).
    #[serde(default = "default_mips")]
    pub mip_levels: u32,
    /// Explicit UV gutter padding in pixels (`0` = derived from `mip_levels`).
    #[serde(default)]
    pub padding: u32,
    /// Optional target texel density (texels per meter). Omit to maximize uniform density inside the atlas.
    #[serde(default)]
    pub texels_per_meter: Option<f32>,
    /// Optional LOD triangle ratios generated on the packed mesh (e.g. `[0.5, 0.25]`).
    #[serde(default)]
    pub lod_ratios: Vec<f32>,
    /// Automatically unwrap parts lacking valid `[0, 1]` UVs before packing (default `true`).
    #[serde(default = "default_true")]
    pub auto_unwrap: bool,
    /// Bake an ambient occlusion map onto the packed opaque atlas if none exists yet.
    #[serde(default)]
    pub bake_ao: bool,
    /// Optional automatic impostor LOD baked after mesh LODs (`cross_card`, `octahedral`, or `grid`).
    #[serde(default)]
    pub impostor: Option<ImpostorMode>,
    /// Tile resolution in pixels for the optional automatic impostor atlas (`16..=512`, default `64`).
    #[serde(default = "default_impostor_tile")]
    pub impostor_tile_size: u32,
    /// Optional `[cols, rows]` grid override for the automatic impostor atlas.
    #[serde(default)]
    pub impostor_grid: Option<[u32; 2]>,
}

impl Default for PackOpts {
    fn default() -> Self {
        Self {
            name: default_name(),
            parts: Vec::new(),
            keep_materials: Vec::new(),
            max_draw_calls: 1,
            max_atlases: 1,
            atlas_size: default_size(),
            mip_levels: default_mips(),
            padding: 0,
            texels_per_meter: None,
            lod_ratios: Vec::new(),
            auto_unwrap: true,
            bake_ao: false,
            impostor: None,
            impostor_tile_size: default_impostor_tile(),
            impostor_grid: None,
        }
    }
}

/// Summary of an exported material slot on the packed asset.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct PackMaterialSlot {
    pub index: usize,
    pub name: String,
    pub alpha_mode: AlphaMode,
    pub alpha_cutoff: f32,
    pub double_sided: bool,
    pub albedo_texture: Option<usize>,
}

/// Structured budget and quality report produced by `pack_asset`.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct PackReport {
    pub name: String,
    pub source_parts: usize,
    pub draw_calls: usize,
    pub atlases: usize,
    pub atlas_size: u32,
    pub total_tris: usize,
    pub lods: usize,
    pub texels_per_meter: f32,
    pub within_budget: bool,
    #[serde(default)]
    pub opaque_slots: usize,
    #[serde(default)]
    pub cutout_slots: usize,
    #[serde(default)]
    pub material_slots: Vec<PackMaterialSlot>,
    #[serde(default)]
    pub impostor_part: Option<String>,
    #[serde(default)]
    pub impostor_texture_index: Option<usize>,
}

/// Alpha/cull partitioning bucket so cutout foliage and double-sided materials are never merged
/// into an opaque single-sided atlas.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum AtlasBucket {
    Opaque,
    OpaqueDoubleSided,
    Cutout,
    Blend,
}

impl AtlasBucket {
    fn classify(alpha_mode: AlphaMode, double_sided: bool) -> Self {
        match alpha_mode {
            AlphaMode::Mask => Self::Cutout,
            AlphaMode::Blend => Self::Blend,
            AlphaMode::Opaque if double_sided => Self::OpaqueDoubleSided,
            AlphaMode::Opaque => Self::Opaque,
        }
    }

    fn suffix(self) -> &'static str {
        match self {
            Self::Opaque => "opaque",
            Self::OpaqueDoubleSided => "double_sided",
            Self::Cutout => "cutout",
            Self::Blend => "blend",
        }
    }
}

/// Extracts faces matching `keep` directly into a fresh `BMesh` without cloning and deleting
/// non-matching geometry.
fn extract_faces(src: &BMesh, keep: impl Fn(u16) -> bool) -> BMesh {
    const NO_VERT: VertId = VertId(u32::MAX);
    let mut out = BMesh::new();
    out.morphs = src
        .morphs
        .iter()
        .map(|m| MorphTarget { name: m.name.clone(), default_weight: m.default_weight, deltas: BTreeMap::new() })
        .collect();
    let mut vmap = vec![NO_VERT; src.vert_slots()];
    let mut face_tags_dense: Vec<SmallVec<[&str; 2]>> =
        if src.face_tags.is_empty() { Vec::new() } else { vec![SmallVec::new(); src.face_slots()] };
    for (tag, ids) in &src.face_tags {
        for &fid in ids {
            if let Some(slot) = face_tags_dense.get_mut(fid.0 as usize) {
                slot.push(tag.as_str());
            }
        }
    }
    let mut vbuf = SmallVec::<[VertId; 8]>::new();
    for fid in src.face_ids() {
        let face = src.face(fid).unwrap();
        if !keep(face.material) {
            continue;
        }
        vbuf.clear();
        for &vid in &face.verts {
            let vi = vid.0 as usize;
            let mapped = if vmap[vi] != NO_VERT {
                vmap[vi]
            } else {
                let sv = src.vert(vid).unwrap();
                let nv = out.add_vert_with_weights(sv.pos, sv.weights.clone());
                for (mi, morph) in src.morphs.iter().enumerate() {
                    if let Some(&d) = morph.deltas.get(&vid) {
                        out.morphs[mi].deltas.insert(nv, d);
                    }
                }
                vmap[vi] = nv;
                nv
            };
            vbuf.push(mapped);
        }
        if let Ok(nfid) = out.add_face(&vbuf, Some(&face.loops), face.material, face.smooth)
            && let Some(ftags) = face_tags_dense.get(fid.0 as usize)
        {
            for &tag in ftags {
                out.tag_faces(tag, &[nfid]);
            }
        }
    }
    if out.face_count() == 0 {
        return out;
    }
    for (tag, ids) in &src.vert_tags {
        let mapped: Vec<VertId> = ids
            .iter()
            .filter_map(|&v| {
                let mv = vmap[v.0 as usize];
                (mv != NO_VERT).then_some(mv)
            })
            .collect();
        if !mapped.is_empty() {
            out.tag_verts(tag, &mapped);
        }
    }
    let mut edge_tags_dense: Vec<SmallVec<[&str; 2]>> =
        if src.edge_tags.is_empty() { Vec::new() } else { vec![SmallVec::new(); src.edge_slots()] };
    for (tag, ids) in &src.edge_tags {
        for &eid in ids {
            if let Some(slot) = edge_tags_dense.get_mut(eid.0 as usize) {
                slot.push(tag.as_str());
            }
        }
    }
    for eid in src.edge_ids() {
        let se = src.edge(eid).unwrap();
        let a = vmap[se.verts[0].0 as usize];
        let b = vmap[se.verts[1].0 as usize];
        if a != NO_VERT
            && b != NO_VERT
            && let Some(de) = out.edge_between(a, b)
        {
            let e = out.edge_mut(de).unwrap();
            e.sharp |= se.sharp;
            e.seam |= se.seam;
            e.crease = e.crease.max(se.crease);
            if let Some(etags) = edge_tags_dense.get(eid.0 as usize) {
                for &tag in etags {
                    out.tag_edges(tag, &[de]);
                }
            }
        }
    }
    out
}

fn needs_uv_unwrap(mesh: &BMesh) -> bool {
    let mut has_nonzero = false;
    for fid in mesh.face_ids() {
        let face = mesh.face(fid).unwrap();
        let n = face.verts.len();
        if n < 3 {
            continue;
        }
        let mut area = 0.0f32;
        for i in 0..n {
            let a = face.loops[i].uv;
            let b = face.loops[(i + 1) % n].uv;
            if a.x < -0.001 || a.x > 1.001 || a.y < -0.001 || a.y > 1.001 || !a.x.is_finite() || !a.y.is_finite() {
                return true;
            }
            area += a.x * b.y - a.y * b.x;
        }
        if area.abs() > 1e-7 {
            has_nonzero = true;
        }
    }
    !has_nonzero
}

fn measure_texels_per_meter(mesh: &BMesh, atlas_size: u32) -> f32 {
    let mut area_uv = 0.0f64;
    let mut area_3d = 0.0f64;
    for fid in mesh.face_ids() {
        let face = mesh.face(fid).unwrap();
        let n = face.verts.len();
        if n < 3 {
            continue;
        }
        area_3d += mesh.face_area(fid) as f64;
        let mut uv_sum = 0.0f64;
        for i in 0..n {
            let a = face.loops[i].uv;
            let b = face.loops[(i + 1) % n].uv;
            uv_sum += (a.x as f64) * (b.y as f64) - (a.y as f64) * (b.x as f64);
        }
        area_uv += uv_sum.abs() * 0.5;
    }
    if area_3d < 1e-9 || area_uv < 1e-12 {
        return 0.0;
    }
    ((area_uv / area_3d).sqrt() * atlas_size as f64) as f32
}

fn default_lod_heights(total_levels: usize) -> Vec<f32> {
    (0..total_levels).map(|i| (0.5f32).powi(i as i32)).collect()
}

/// Packs a multi-part `.zmodel` document into a target draw-call and texture-atlas budget.
///
/// Materials are partitioned by alpha mode and culling state so `Opaque`, `Opaque` double-sided,
/// `Cutout` (`AlphaMode::Mask`), and `Blend` geometry receive separate material slots and separate
/// texture atlases (preserving alpha channels on cutout/blend atlases).
pub fn pack_asset(doc: &mut ModelDocument, opts: &PackOpts) -> Result<PackReport> {
    if opts.name.trim().is_empty() {
        return Err(ModelError::invalid("pack name must be non-empty"));
    }
    if opts.max_draw_calls == 0 || opts.max_atlases == 0 {
        return Err(ModelError::invalid("max_draw_calls and max_atlases must be >= 1"));
    }
    if !(32..=4096).contains(&opts.atlas_size) || !(1..=10).contains(&opts.mip_levels) {
        return Err(ModelError::invalid("atlas_size must be 32..=4096 and mip_levels 1..=10"));
    }
    for &r in &opts.lod_ratios {
        if !r.is_finite() || !(0.01..1.0).contains(&r) {
            return Err(ModelError::invalid("lod_ratios entries must be in (0.01, 1.0)"));
        }
    }

    let part_names: Vec<String> = if opts.parts.is_empty() {
        doc.parts
            .iter()
            .filter(|p| p.visible && matches!(p.role, PartRole::Main | PartRole::Lowpoly))
            .map(|p| p.name.clone())
            .collect()
    } else {
        opts.parts.clone()
    };
    if part_names.is_empty() {
        return Err(ModelError::selection("pack_asset found no visible parts to pack"));
    }

    let history = std::mem::take(&mut doc.history);
    let mut staged = doc.clone();
    doc.history = history;

    // 1. Ensure valid UVs on every source part if auto_unwrap is enabled.
    if opts.auto_unwrap {
        for pname in &part_names {
            let p = staged
                .part_mut(pname)
                .ok_or_else(|| ModelError::not_found(format!("pack_asset part '{pname}' not found")))?;
            if needs_uv_unwrap(&p.mesh) {
                unwrap(&mut p.mesh, UnwrapMethod::Box, opts.padding.max(2), opts.atlas_size)?;
            }
        }
    }

    // 2. Partition all selected source geometry into alpha/cull buckets (+ optional keep_materials).
    let keep_set: BTreeSet<u16> = opts.keep_materials.iter().copied().collect();
    let mut bucket_meshes: BTreeMap<AtlasBucket, BMesh> = BTreeMap::new();
    let mut kept_mesh = BMesh::new();
    let mut seen_slots = BTreeSet::new();

    for pname in &part_names {
        let part =
            staged.part(pname).ok_or_else(|| ModelError::not_found(format!("pack_asset part '{pname}' not found")))?;
        if !part.visible || !matches!(part.role, PartRole::Main | PartRole::Lowpoly) {
            return Err(ModelError::invalid("pack_asset needs visible main or lowpoly parts"));
        }
        let world = staged.world_mesh(part, true);
        let mut part_buckets = BTreeSet::new();
        let mut has_kept = false;
        for fid in world.face_ids() {
            let slot = world.face(fid).unwrap().material;
            seen_slots.insert(slot);
            if keep_set.contains(&slot) {
                has_kept = true;
                continue;
            }
            let mat = staged
                .materials
                .get(slot as usize)
                .ok_or_else(|| ModelError::invalid(format!("material {slot} missing")))?;
            part_buckets.insert(AtlasBucket::classify(mat.alpha_mode, mat.double_sided));
        }

        if part_buckets.len() == 1 && !has_kept {
            let bucket = *part_buckets.iter().next().unwrap();
            bucket_meshes.entry(bucket).or_default().append(&world, 0);
            continue;
        }
        if part_buckets.is_empty() && has_kept {
            kept_mesh.append(&world, 0);
            continue;
        }

        if has_kept {
            let sub = extract_faces(&world, |slot| keep_set.contains(&slot));
            if sub.face_count() > 0 {
                kept_mesh.append(&sub, 0);
            }
        }

        for bucket in part_buckets {
            let sub = extract_faces(&world, |slot| {
                if keep_set.contains(&slot) {
                    return false;
                }
                staged
                    .materials
                    .get(slot as usize)
                    .is_some_and(|m| AtlasBucket::classify(m.alpha_mode, m.double_sided) == bucket)
            });
            if sub.face_count() > 0 {
                bucket_meshes.entry(bucket).or_default().append(&sub, 0);
            }
        }
    }

    if keep_set.iter().any(|s| !seen_slots.contains(s)) {
        return Err(ModelError::invalid("missing keep_materials slot on source parts"));
    }
    if bucket_meshes.is_empty() && kept_mesh.face_count() == 0 {
        return Err(ModelError::selection("no faces to pack"));
    }

    // Hide original source parts before packing temporary bucket parts.
    for pname in &part_names {
        if let Some(p) = staged.part_mut(pname) {
            p.visible = false;
        }
    }

    // 3. Pack each alpha/cull bucket into its own separate texture atlas.
    let single_bucket = bucket_meshes.len() == 1;
    let mut atlas_count = 0usize;
    let mut packed_bucket_parts = Vec::new();
    for (bucket, mesh) in bucket_meshes {
        let src_name = format!("__pack_src_{}_{}", opts.name, bucket.suffix());
        let dst_name = if single_bucket && kept_mesh.face_count() == 0 {
            opts.name.clone()
        } else {
            format!("{}_{}", opts.name, bucket.suffix())
        };
        staged.parts.push(ModelPart::new(src_name.clone(), mesh));
        let atlas = Atlas {
            name: dst_name.clone(),
            parts: vec![src_name.clone()],
            keep: Vec::new(),
            size: opts.atlas_size,
            mip_levels: opts.mip_levels,
            padding: opts.padding,
            texels_per_meter: opts.texels_per_meter,
        };
        let _ = atlas.apply(&mut staged)?;
        staged.parts.retain(|p| p.name != src_name);
        packed_bucket_parts.push(dst_name);
        atlas_count += 1;
    }

    // Combine packed bucket parts (+ any kept independent material faces) into `opts.name`.
    if !(single_bucket && kept_mesh.face_count() == 0) {
        let mut combined = BMesh::new();
        for bname in &packed_bucket_parts {
            if let Some(bp) = staged.part_mut(bname) {
                combined.append(&bp.mesh, 0);
                bp.visible = false;
            }
        }
        if kept_mesh.face_count() > 0 {
            combined.append(&kept_mesh, 0);
        }
        if let Some(existing) = staged.part_mut(&opts.name) {
            existing.mesh = combined;
            existing.visible = true;
            existing.role = PartRole::Main;
        } else {
            staged.parts.push(ModelPart::new(opts.name.clone(), combined));
        }
        staged.designs.atlases.insert(opts.name.clone());
    }

    // 4. Optional AO baking on the packed opaque material slot (without overwriting cutout foliage).
    if opts.bake_ao {
        let ao_result = if let Some(packed_part) = staged.part(&opts.name) {
            let opaque_mat = packed_part
                .mesh
                .face_ids()
                .filter_map(|f| packed_part.mesh.face(f).map(|fc| fc.material as usize))
                .find(|&mi| {
                    staged.materials.get(mi).is_some_and(|m| {
                        m.alpha_mode == AlphaMode::Opaque && !m.double_sided && m.occlusion_texture.is_none()
                    })
                });
            if let Some(mat_idx) = opaque_mat {
                let target_mesh = extract_faces(&packed_part.mesh, |m| m as usize == mat_idx);
                let ao_size = opts.atlas_size.min(1024);
                let (baked, _) = bake_maps(
                    &target_mesh,
                    &packed_part.mesh,
                    &[BakeMapKind::AmbientOcclusion],
                    &BakeOpts {
                        width: ao_size,
                        height: ao_size,
                        padding_px: opts.padding.max(2),
                        ao_samples: 16,
                        ..Default::default()
                    },
                )?;
                baked
                    .into_iter()
                    .next()
                    .map(|(_, ao_img)| encode_png(&ao_img).map(|bytes| (mat_idx, bytes)))
                    .transpose()?
            } else {
                None
            }
        } else {
            None
        };
        if let Some((mat_idx, png_bytes)) = ao_result {
            let tid = staged.textures.len();
            staged.textures.push(EmbeddedTexture {
                name: format!("{}_ao", opts.name),
                mime: "image/png".into(),
                png_bytes,
            });
            staged.materials[mat_idx].occlusion_texture = Some(TextureSlot::Embedded(tid));
            staged.materials[mat_idx].occlusion_strength = 1.0;
        }
    }

    // 5. Optional LOD generation in parallel on the packed part (without cloning the base mesh).
    let mut lods = 0usize;
    if !opts.lod_ratios.is_empty() {
        let lod_meshes: Vec<BMesh> = {
            let base_mesh = &staged.part(&opts.name).ok_or_else(|| ModelError::not_found("packed part missing"))?.mesh;
            opts.lod_ratios
                .par_iter()
                .map(|&ratio| {
                    decimate(
                        base_mesh,
                        &DecimateOpts {
                            ratio,
                            target_tris: None,
                            preserve_boundaries: true,
                            preserve_uv_seams: true,
                            preserve_sharp: true,
                        },
                    )
                })
                .collect()
        };
        for (i, lod_mesh) in lod_meshes.into_iter().enumerate() {
            let mut lod_part = ModelPart::new(format!("{}_LOD{}", opts.name, i + 1), lod_mesh);
            lod_part.role = PartRole::Lod((i + 1) as u8);
            lod_part.visible = false;
            staged.parts.push(lod_part);
            lods += 1;
        }
    }

    // 6. Compact export copy to remove hidden source parts/unused materials and verify budgets.
    let mut compacted = compact_export(&staged)?;
    let mut used_mats = BTreeSet::new();
    let mut total_tris = 0usize;
    let mut tpm = 0.0f32;
    for p in &compacted.parts {
        if !p.visible || matches!(p.role, PartRole::Lod(_)) {
            continue;
        }
        let d = p.mesh.describe();
        total_tris += d.estimated_tris;
        for f in p.mesh.face_ids() {
            used_mats.insert(p.mesh.face(f).unwrap().material);
        }
        if p.name == opts.name {
            tpm = measure_texels_per_meter(&p.mesh, opts.atlas_size);
        }
    }

    let draw_calls = used_mats.len();
    let atlases = atlas_count.max(1);
    let within_budget = draw_calls <= opts.max_draw_calls && atlases <= opts.max_atlases;
    if !within_budget {
        return Err(ModelError::invalid(format!(
            "pack_asset exceeded budget: draw_calls={draw_calls} (max {}), atlases={atlases} (max {})",
            opts.max_draw_calls, opts.max_atlases
        )));
    }

    let mut opaque_slots = 0usize;
    let mut cutout_slots = 0usize;
    let mut material_slots = Vec::with_capacity(used_mats.len());
    for &slot in &used_mats {
        if let Some(m) = compacted.materials.get(slot as usize) {
            match m.alpha_mode {
                AlphaMode::Opaque => opaque_slots += 1,
                AlphaMode::Mask => cutout_slots += 1,
                AlphaMode::Blend => {}
            }
            let albedo_texture = match m.albedo_texture {
                Some(TextureSlot::Embedded(idx)) => Some(idx),
                _ => None,
            };
            material_slots.push(PackMaterialSlot {
                index: slot as usize,
                name: m.name.clone(),
                alpha_mode: m.alpha_mode,
                alpha_cutoff: m.alpha_cutoff,
                double_sided: m.double_sided,
                albedo_texture,
            });
        }
    }

    // 7. Optional automatic impostor LOD baked on the compacted asset (so material/texture indices are final).
    let mut impostor_part = None;
    let mut impostor_texture_index = None;
    let mut total_lod_levels = lods;
    if let Some(mode) = opts.impostor {
        let next_lod = (lods + 1) as u8;
        let imp_name = format!("{}_LOD{next_lod}", opts.name);
        let [cols, rows] = opts.impostor_grid.unwrap_or(match mode {
            ImpostorMode::Octahedral => [4, 4],
            ImpostorMode::CrossCard => [2, 2],
            ImpostorMode::Grid => [4, 2],
        });
        let prev_vis: Vec<(usize, bool)> = compacted.parts.iter().enumerate().map(|(i, p)| (i, p.visible)).collect();
        for p in &mut compacted.parts {
            p.visible = p.name == opts.name;
        }
        let imp_res = bake_impostor(
            &mut compacted,
            &ImpostorOpts {
                mode,
                grid_cols: cols,
                grid_rows: rows,
                tile_size: opts.impostor_tile_size.clamp(16, 512),
                output_part: imp_name.clone(),
                lod_level: Some(next_lod),
                ..Default::default()
            },
        );
        for (i, vis) in prev_vis {
            if let Some(p) = compacted.parts.get_mut(i) {
                p.visible = vis;
            }
        }
        let imp_rep = imp_res?;
        if let Some(p) = compacted.part_mut(&imp_name) {
            p.visible = false;
        }
        impostor_part = Some(imp_name);
        impostor_texture_index = Some(imp_rep.atlas_texture_index);
        total_lod_levels += 1;
    }

    if total_lod_levels > 0 {
        compacted.designs.lod_heights.insert(opts.name.clone(), default_lod_heights(total_lod_levels + 1));
    }

    compacted.history = std::mem::take(&mut doc.history);
    *doc = compacted;
    Ok(PackReport {
        name: opts.name.clone(),
        source_parts: part_names.len(),
        draw_calls,
        atlases,
        atlas_size: opts.atlas_size,
        total_tris,
        lods,
        texels_per_meter: tpm,
        within_budget,
        opaque_slots,
        cutout_slots,
        material_slots,
        impostor_part,
        impostor_texture_index,
    })
}
