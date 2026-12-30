//! Shader cost analysis (`FR-DIA-05`): extracts real instruction, ALU, texture sample, branch, memory, register,
//! and resource-binding statistics from DXC DXIL listings and SPIR-V word streams.

use serde::{Deserialize, Serialize};

use crate::dxc::{self, Stage};

/// Static cost report for one compiled shader stage.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShaderStageReport {
    pub entry: String,
    pub stage: String,
    pub spirv_words: usize,
    pub dxil_bytes: usize,
    pub instructions: usize,
    pub alu_ops: usize,
    pub texture_samples: usize,
    pub branches: usize,
    pub memory_ops: usize,
    pub constants: usize,
    pub variables: usize,
    pub inputs: usize,
    pub outputs: usize,
    pub cbuffers: usize,
    pub resources: usize,
    pub estimated_temp_regs: usize,
    pub error: Option<String>,
}

/// Combined analysis of a shader asset (vertex/fragment/compute stages + variant count).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShaderCostReport {
    pub name: String,
    pub path: String,
    pub variant_count: usize,
    pub stages: Vec<ShaderStageReport>,
}

/// Analyzes a single HLSL stage using DXC (SPIR-V instruction census + DXIL resource/register listing).
pub fn analyze_stage(source: &str, entry: &str, stage: Stage, defines: &[String]) -> ShaderStageReport {
    let stage_name = match stage {
        Stage::Vertex => "vertex",
        Stage::Fragment => "fragment",
        Stage::Compute => "compute",
    };
    let mut rep = ShaderStageReport { entry: entry.to_owned(), stage: stage_name.to_owned(), ..Default::default() };
    if !dxc::found() {
        rep.error = Some("DXC compiler not found".into());
        return rep;
    }
    match dxc::compile(source, entry, stage, defines) {
        Ok(words) => {
            rep.spirv_words = words.len();
            parse_spirv_stats(&words, &mut rep);
        }
        Err(e) => {
            rep.error = Some(e);
        }
    }
    if let Ok((dxil, listing)) = dxc::compile_dxil_stage_listed(source, entry, stage, defines) {
        rep.dxil_bytes = dxil.len();
        parse_dxil_listing(&listing, &mut rep);
    }
    rep
}

/// Walks a compiled SPIR-V module (header is 5 words) and counts opcodes accurately.
pub fn parse_spirv_stats(words: &[u32], rep: &mut ShaderStageReport) {
    if words.len() < 5 || words[0] != 0x0723_0203 {
        return;
    }
    let mut pos = 5usize;
    let mut value_defs = 0usize;
    while pos < words.len() {
        let word = words[pos];
        let count = (word >> 16) as usize;
        let op = word & 0xffff;
        if count == 0 || pos + count > words.len() {
            break;
        }
        // Exclude metadata/annotation/debug ops (OpSource..OpName, OpDecorate, OpType*, etc.) from runtime count.
        let is_runtime = !matches!(op, 1..=17 | 19..=39 | 71..=74);
        if is_runtime {
            rep.instructions += 1;
        }
        match op {
            // OpVariable
            59 => {
                rep.variables += 1;
                if count >= 4 {
                    match words[pos + 3] {
                        1 => rep.inputs += 1,  // StorageClass::Input
                        3 => rep.outputs += 1, // StorageClass::Output
                        _ => {}
                    }
                }
            }
            // OpConstant / OpConstantComposite / OpSpecConstant...
            43 | 44 | 49 | 50 | 51 => rep.constants += 1,
            // ALU scalar/vector/matrix/conversion ops (OpFAdd..OpFRem, OpMatrixTimes*, OpConvert*, OpDot, etc.)
            109..=164 | 184..=191 => {
                rep.alu_ops += 1;
                value_defs += 1;
            }
            // Image sampling / fetch / gather / read / write ops
            87..=99 => {
                rep.texture_samples += 1;
                value_defs += 1;
            }
            // Control flow (OpBranch, OpBranchConditional, OpSwitch, OpLoopMerge, OpSelectionMerge)
            246..=251 => rep.branches += 1,
            // Memory ops (OpLoad, OpStore, OpAccessChain, OpAtomic*)
            61 | 62 | 65 | 227..=241 => rep.memory_ops += 1,
            _ => {}
        }
        pos += count;
    }
    // Heuristic register pressure estimate from SSA value density inside the shader body.
    rep.estimated_temp_regs = (value_defs / 6).max(usize::from(rep.instructions > 0)).min(256);
}

/// Counts cbuffers and SRVs/UAVs/samplers from either prebuilt `ZREFL1` reflection or a DXC `-Fc` listing.
pub fn parse_dxil_listing(listing: &str, rep: &mut ShaderStageReport) {
    if listing.starts_with(crate::dxil_reflect::PREBUILT_MAGIC) {
        if let Ok(r) = crate::dxil_reflect::reflect(listing) {
            for (_, _, kind) in &r.resources {
                if matches!(kind, crate::program::BindKind::Uniform { .. }) {
                    rep.cbuffers += 1;
                } else {
                    rep.resources += 1;
                }
            }
        }
        return;
    }
    let mut in_bindings = false;
    for line in listing.lines() {
        let t = line.trim();
        if t.contains("Resource Bindings:") {
            in_bindings = true;
            continue;
        }
        if in_bindings {
            let clean = t.trim_start_matches(';').trim();
            if clean.is_empty() || clean.starts_with("Name ") || clean.starts_with("----") {
                continue;
            }
            if !t.starts_with(';') {
                in_bindings = false;
                continue;
            }
            let cols: Vec<&str> = clean.split_whitespace().collect();
            if cols.len() >= 2 {
                match cols[1] {
                    "cbuffer" => rep.cbuffers += 1,
                    "texture" | "sampler" | "UAV" | "byte_address" | "structured" => rep.resources += 1,
                    _ => {}
                }
            }
        }
    }
}

/// Convenience helper for analyzing a `.shader` asset's passes (`vert`/`frag`).
pub fn analyze_shader_asset(
    name: &str,
    path: &str,
    source: &str,
    vert: &str,
    frag: &str,
    variants: usize,
) -> ShaderCostReport {
    let mut stages = Vec::new();
    let defines = vec!["ZENGINE=1".to_owned()];
    if !vert.is_empty() {
        stages.push(analyze_stage(source, vert, Stage::Vertex, &defines));
    }
    if !frag.is_empty() {
        stages.push(analyze_stage(source, frag, Stage::Fragment, &defines));
    }
    ShaderCostReport { name: name.to_owned(), path: path.to_owned(), variant_count: variants.max(1), stages }
}

/// Simple heuristic cost tier label ("low", "medium", "high") for UI chips and audit reports.
pub fn cost_tier(rep: &ShaderStageReport) -> &'static str {
    let score = rep.instructions + rep.texture_samples * 12 + rep.branches * 6;
    if score >= 250 {
        "high"
    } else if score >= 80 {
        "medium"
    } else {
        "low"
    }
}
