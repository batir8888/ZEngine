//! Reflection of DXIL from DXC's listing (`-Fc`) for the engine's own D3D12 backend (backlog G-1): a stage's
//! bindings, the members of its constant buffers and the thread group size of a kernel, without naga.
//!
//! The listing holds a "Buffer Definitions" section (each cbuffer's members with offsets, its size), a "Resource
//! Bindings" table (name, type, format, dimension, register) and the module's metadata, where comparison samplers
//! are told apart from plain ones. Member sizes follow HLSL's constant buffer packing: a row is 16 bytes, an array
//! element or matrix row starts a row, the last one takes only its own size.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Value, json};

use crate::dxc::{CB_BASE, SAMPLER_BASE, SRV_BASE, UAV_BASE};
use crate::passthrough::Reflection;
use crate::program::BindKind;
use crate::rhi;

/// Prefix of a prebuilt shader reflection file (`.refl`), replacing raw DXC listings in web builds.
pub const PREBUILT_MAGIC: &str = "ZREFL1\n";

struct PrebuiltReflection {
    reflection: Reflection,
    raw_buffers: BTreeSet<String>,
    input_semantics: Vec<(String, u32)>,
    output_targets: u32,
}

fn dim_code(dim: rhi::ViewDimension) -> &'static str {
    match dim {
        rhi::ViewDimension::D1 => "1d",
        rhi::ViewDimension::D2 => "2d",
        rhi::ViewDimension::D2Array => "2darray",
        rhi::ViewDimension::D3 => "3d",
        rhi::ViewDimension::Cube => "cube",
        rhi::ViewDimension::CubeArray => "cubearray",
    }
}

fn parse_dim(code: &str) -> Result<rhi::ViewDimension, String> {
    match code {
        "1d" => Ok(rhi::ViewDimension::D1),
        "2d" => Ok(rhi::ViewDimension::D2),
        "2darray" => Ok(rhi::ViewDimension::D2Array),
        "3d" => Ok(rhi::ViewDimension::D3),
        "cube" => Ok(rhi::ViewDimension::Cube),
        "cubearray" => Ok(rhi::ViewDimension::CubeArray),
        _ => Err(format!("prebuilt reflection: unknown texture dimension '{code}'")),
    }
}

fn sample_code(sample: rhi::SampleType) -> &'static str {
    match sample {
        rhi::SampleType::Float => "f",
        rhi::SampleType::Depth => "d",
        rhi::SampleType::Sint => "i",
        rhi::SampleType::Uint => "u",
    }
}

fn parse_sample(code: &str) -> Result<rhi::SampleType, String> {
    match code {
        "f" => Ok(rhi::SampleType::Float),
        "d" => Ok(rhi::SampleType::Depth),
        "i" => Ok(rhi::SampleType::Sint),
        "u" => Ok(rhi::SampleType::Uint),
        _ => Err(format!("prebuilt reflection: unknown sample type '{code}'")),
    }
}

/// Encodes structured reflection data directly into the compact `.refl` (`ZREFL1`) string.
pub fn pack_prebuilt(
    r: &Reflection,
    raw: &BTreeSet<String>,
    inputs: &[(String, u32)],
    outputs: u32,
) -> Result<String, String> {
    let res: Vec<Value> = r
        .resources
        .iter()
        .map(|(bind, name, kind)| match kind {
            BindKind::Uniform { size } => json!([bind, name, "u", size]),
            BindKind::Storage { read_only } => json!([bind, name, "s", read_only]),
            BindKind::Sampler { comparison } => json!([bind, name, "m", comparison]),
            BindKind::Texture { dim, sample } => json!([bind, name, "t", dim_code(*dim), sample_code(*sample)]),
            BindKind::AccelerationStructure => json!([bind, name, "a"]),
        })
        .collect();
    let mut members = serde_json::Map::new();
    for (cb, list) in &r.members {
        let items: Vec<Value> = list.iter().map(|(n, o, s)| json!([n, o, s])).collect();
        members.insert(cb.clone(), Value::Array(items));
    }
    let body = json!({
        "g": r.group,
        "r": res,
        "m": Value::Object(members),
        "raw": raw.iter().cloned().collect::<Vec<_>>(),
        "in": inputs.iter().map(|(s, l)| json!([s, l])).collect::<Vec<_>>(),
        "out": outputs,
    });
    let text = serde_json::to_string(&body).map_err(|e| format!("prebuilt reflection encode: {e}"))?;
    Ok(format!("{PREBUILT_MAGIC}{text}"))
}

/// Packs reflection data into a compact `.refl` string (pass-through when already `ZREFL1`).
pub fn pack_listing(listing: &str) -> Result<String, String> {
    if listing.starts_with(PREBUILT_MAGIC) {
        return Ok(listing.to_owned());
    }
    let r = reflect(listing)?;
    let raw = raw_buffers(listing)?;
    let inputs = input_semantics(listing)?;
    let outputs = output_targets(listing)?;
    pack_prebuilt(&r, &raw, &inputs, outputs)
}

fn parse_prebuilt(text: &str) -> Option<Result<PrebuiltReflection, String>> {
    let body = text.strip_prefix(PREBUILT_MAGIC)?;
    Some((|| {
        let v: Value = serde_json::from_str(body).map_err(|e| format!("prebuilt reflection decode: {e}"))?;
        let obj = v.as_object().ok_or("prebuilt reflection: expected JSON object")?;
        let g = obj.get("g").and_then(Value::as_array).ok_or("prebuilt reflection: missing group")?;
        if g.len() != 3 {
            return Err("prebuilt reflection: invalid group".into());
        }
        let group = [
            g[0].as_u64().ok_or("prebuilt reflection: group[0]")? as u32,
            g[1].as_u64().ok_or("prebuilt reflection: group[1]")? as u32,
            g[2].as_u64().ok_or("prebuilt reflection: group[2]")? as u32,
        ];
        let mut resources = Vec::new();
        for item in obj.get("r").and_then(Value::as_array).into_iter().flatten() {
            let a = item.as_array().ok_or("prebuilt reflection: resource row")?;
            let bind = a.first().and_then(Value::as_u64).ok_or("prebuilt reflection: binding")? as u32;
            let name = a.get(1).and_then(Value::as_str).ok_or("prebuilt reflection: resource name")?.to_owned();
            let tag = a.get(2).and_then(Value::as_str).ok_or("prebuilt reflection: resource kind")?;
            let kind = match tag {
                "u" => BindKind::Uniform {
                    size: a.get(3).and_then(Value::as_u64).ok_or("prebuilt reflection: uniform size")?,
                },
                "s" => BindKind::Storage {
                    read_only: a.get(3).and_then(Value::as_bool).ok_or("prebuilt reflection: storage rw")?,
                },
                "m" => BindKind::Sampler {
                    comparison: a.get(3).and_then(Value::as_bool).ok_or("prebuilt reflection: sampler cmp")?,
                },
                "t" => BindKind::Texture {
                    dim: parse_dim(a.get(3).and_then(Value::as_str).ok_or("prebuilt reflection: tex dim")?)?,
                    sample: parse_sample(a.get(4).and_then(Value::as_str).ok_or("prebuilt reflection: tex sample")?)?,
                },
                "a" => BindKind::AccelerationStructure,
                _ => return Err(format!("prebuilt reflection: unknown resource tag '{tag}'")),
            };
            resources.push((bind, name, kind));
        }
        let mut members = BTreeMap::new();
        for (cb, list) in obj.get("m").and_then(Value::as_object).into_iter().flatten() {
            let mut parsed = Vec::new();
            for item in list.as_array().into_iter().flatten() {
                let a = item.as_array().ok_or("prebuilt reflection: member row")?;
                let name = a.first().and_then(Value::as_str).ok_or("prebuilt reflection: member name")?.to_owned();
                let off = a.get(1).and_then(Value::as_u64).ok_or("prebuilt reflection: member offset")? as usize;
                let size = a.get(2).and_then(Value::as_u64).ok_or("prebuilt reflection: member size")? as usize;
                parsed.push((name, off, size));
            }
            members.insert(cb.clone(), parsed);
        }
        let raw_buffers: BTreeSet<String> = obj
            .get("raw")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(ToOwned::to_owned)
            .collect();
        let mut input_semantics = Vec::new();
        for item in obj.get("in").and_then(Value::as_array).into_iter().flatten() {
            let a = item.as_array().ok_or("prebuilt reflection: input row")?;
            let sem = a.first().and_then(Value::as_str).ok_or("prebuilt reflection: input semantic")?.to_owned();
            let loc = a.get(1).and_then(Value::as_u64).ok_or("prebuilt reflection: input location")? as u32;
            input_semantics.push((sem, loc));
        }
        let output_targets = obj.get("out").and_then(Value::as_u64).unwrap_or(0) as u32;
        Ok(PrebuiltReflection {
            reflection: Reflection { resources, members, group },
            raw_buffers,
            input_semantics,
            output_targets,
        })
    })())
}

/// A member of a constant buffer or struct: name, offset in the buffer, size in bytes.
type Member = (String, usize, usize);

/// Resource register map (`name -> (class, register)`).
pub type RegisterMap = BTreeMap<String, (char, u32)>;

/// Resource register map (`name -> (class, register)`) from a prebuilt `.refl` listing, or `None` for raw DXC text.
pub fn prebuilt_registers(listing: &str) -> Option<Result<RegisterMap, String>> {
    let parsed = parse_prebuilt(listing)?;
    Some(parsed.map(|p| {
        let mut out = BTreeMap::new();
        for (bind, name, kind) in p.reflection.resources {
            let (class, base) = match kind {
                BindKind::Uniform { .. } => ('b', CB_BASE),
                BindKind::Sampler { .. } => ('s', SAMPLER_BASE),
                BindKind::Storage { read_only: false } => ('u', UAV_BASE),
                BindKind::Texture { .. } | BindKind::AccelerationStructure | BindKind::Storage { read_only: true } => {
                    ('t', SRV_BASE)
                }
            };
            if let Some(reg) = bind.checked_sub(base) {
                out.insert(name, (class, reg));
            }
        }
        out
    }))
}

/// The bindings (engine binding numbers, see `dxc.rs`), cbuffer members and thread group size of DXC's listing.
pub fn reflect(listing: &str) -> Result<Reflection, String> {
    if let Some(prebuilt) = parse_prebuilt(listing) {
        return prebuilt.map(|p| p.reflection);
    }
    let lines: Vec<&str> =
        listing.lines().filter_map(|l| l.strip_prefix(';')).map(str::trim).filter(|l| !l.is_empty()).collect();
    let mut out = Reflection { group: group_size(&lines)?, ..Default::default() };
    let mut sizes = BTreeMap::new();
    if let Some(start) = lines.iter().position(|l| *l == "Buffer Definitions:") {
        let mut i = start + 1;
        while i < lines.len() && lines[i] != "Resource Bindings:" {
            if let Some(name) = lines[i].strip_prefix("cbuffer ") {
                let (members, size) = cbuffer(&lines, &mut i).map_err(|e| format!("cbuffer {name}: {e}"))?;
                sizes.insert(name.to_owned(), size);
                out.members.insert(name.to_owned(), members);
            } else {
                i += 1;
            }
        }
    }
    let comparison = comparison_samplers(listing)?;
    let mut has_bindings = false;
    for row in resource_rows(listing)? {
        has_bindings = true;
        let (name, ty, format, dim, bind, count) = row;
        if count != "1" {
            return Err(format!("'{name}': arrays of resources ({count}) are not supported"));
        }
        let (reg, space) = bind.split_once(",space").unwrap_or((bind, "0"));
        if space != "0" {
            return Err(format!("'{name}' is in register space {space}: use space 0"));
        }
        let class = if reg.starts_with("cb") { "cb" } else { &reg[..1] };
        let register: u32 =
            reg[class.len()..].parse().map_err(|_| format!("'{name}': register '{bind}' is not a number"))?;
        let (base, kind) = match (ty, class) {
            ("cbuffer", "cb") => {
                let size = *sizes.get(name).ok_or_else(|| format!("cbuffer '{name}' has no definition"))?;
                (CB_BASE, BindKind::Uniform { size: size as u64 })
            }
            ("sampler", "s") => (SAMPLER_BASE, BindKind::Sampler { comparison: comparison.contains(&register) }),
            ("texture", "t") => (SRV_BASE, resource(name, format, dim, true)?),
            ("UAV", "u") => (UAV_BASE, resource(name, format, dim, false)?),
            _ => return Err(format!("'{name}': {ty} in register {bind}")),
        };
        out.resources.push((base + register, name.to_owned(), kind));
    }
    if !has_bindings && (!sizes.is_empty() || listing.contains("!dx.resources")) {
        return Err("the listing has resources but no Resource Bindings table".into());
    }
    if out.resources.len() < sizes.len() {
        return Err("a cbuffer of Buffer Definitions is missing from Resource Bindings".into());
    }
    Ok(out)
}

type ResourceRow<'a> = (&'a str, &'a str, &'a str, &'a str, &'a str, &'a str);

/// Parses rows of the `Resource Bindings:` table into `(name, ty, format, dim, bind, count)`.
/// DXC uses fixed-width columns, so long names/types can run `ty` and `format` together (`textureunorm_f32`).
fn resource_rows(listing: &str) -> Result<Vec<ResourceRow<'_>>, String> {
    let mut table =
        listing.lines().map(|l| l.strip_prefix(';').map(str::trim)).skip_while(|l| *l != Some("Resource Bindings:"));
    if table.next().is_none() {
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    for row in table.skip_while(|l| !l.is_some_and(|l| l.starts_with("---"))).skip(1) {
        let Some(row) = row.filter(|r| !r.is_empty()) else { break };
        let cols: Vec<&str> = row.split_whitespace().collect();
        match cols[..] {
            [name, ty, format, dim, _, bind, count] => out.push((name, ty, format, dim, bind, count)),
            [name, ty_fmt, dim, _, bind, count] => {
                let Some(prefix) = ["texture", "cbuffer", "sampler", "UAV"].into_iter().find(|p| ty_fmt.starts_with(p))
                else {
                    return Err(format!("unexpected Resource Bindings row '{row}'"));
                };
                out.push((name, prefix, &ty_fmt[prefix.len()..], dim, bind, count));
            }
            _ => return Err(format!("unexpected Resource Bindings row '{row}'")),
        }
    }
    Ok(out)
}

/// The buffers of the listing read or written as raw bytes (`ByteAddressBuffer`) rather than as structures: on D3D12
/// their views are raw.
pub fn raw_buffers(listing: &str) -> Result<BTreeSet<String>, String> {
    if let Some(prebuilt) = parse_prebuilt(listing) {
        return prebuilt.map(|p| p.raw_buffers);
    }
    let mut raw = BTreeSet::new();
    for (name, _, format, ..) in resource_rows(listing)? {
        if format == "byte" {
            raw.insert(name.to_owned());
        }
    }
    Ok(raw)
}

/// A texture or buffer row of the binding table: `srv` for `t` registers, else `u`.
fn resource(name: &str, format: &str, dim: &str, srv: bool) -> Result<BindKind, String> {
    let view = match dim {
        "r/o" | "r/w" => return Ok(BindKind::Storage { read_only: dim == "r/o" }),
        "ras" => return Ok(BindKind::AccelerationStructure),
        "1d" => rhi::ViewDimension::D1,
        "2d" => rhi::ViewDimension::D2,
        "2darray" => rhi::ViewDimension::D2Array,
        "3d" => rhi::ViewDimension::D3,
        "cube" => rhi::ViewDimension::Cube,
        "cubearray" => rhi::ViewDimension::CubeArray,
        _ => return Err(format!("'{name}': {dim} resources are not supported")),
    };
    // Storage textures (`u`) sample nothing: the kind only names the view, as naga's reflection does.
    let sample = match format {
        "u32" if srv => rhi::SampleType::Uint,
        "i32" if srv => rhi::SampleType::Sint,
        _ => rhi::SampleType::Float,
    };
    Ok(BindKind::Texture { dim: view, sample })
}

/// A vertex stage's input semantics from the listing's "Input signature", as `program::input_semantics` gives them
/// from SPIR-V: (semantic in upper case with its index, location). DXC numbers the locations of SPIR-V in the order
/// the inputs are declared, leaving out system values, and so does this; system values (`SV_VertexID`) are left out.
pub fn input_semantics(listing: &str) -> Result<Vec<(String, u32)>, String> {
    if let Some(prebuilt) = parse_prebuilt(listing) {
        return prebuilt.map(|p| p.input_semantics);
    }
    let mut rows =
        listing.lines().map(|l| l.strip_prefix(';').map(str::trim)).skip_while(|l| *l != Some("Input signature:"));
    if rows.next().is_none() {
        return Ok(Vec::new());
    }
    // Name, Index, Mask, Register, SysValue, Format, Used (empty when unused) after a header and dashes.
    let mut inputs = Vec::new();
    for row in rows.skip_while(|l| !l.is_some_and(|l| l.starts_with("---"))).skip(1) {
        let Some(row) = row.filter(|r| !r.is_empty()) else { break };
        if row == "no parameters" {
            break;
        }
        let cols: Vec<&str> = row.split_whitespace().collect();
        let (&[name, index, _mask, register, system, ..], 6..) = (&cols[..], cols.len()) else {
            return Err(format!("unexpected Input signature row '{row}'"));
        };
        let parse = |s: &str| s.parse::<u32>().map_err(|_| format!("unexpected Input signature row '{row}'"));
        if system == "NONE" && !name.to_ascii_uppercase().starts_with("SV_") {
            inputs.push((parse(register)?, format!("{}{}", name.to_ascii_uppercase(), parse(index)?)));
        }
    }
    inputs.sort_by_key(|i| i.0);
    Ok(inputs.into_iter().enumerate().map(|(location, (_, semantic))| (semantic, location as u32)).collect())
}

/// The colour targets a fragment stage writes, from the listing's "Output signature" (the highest `SV_Target` + 1).
pub fn output_targets(listing: &str) -> Result<u32, String> {
    if let Some(prebuilt) = parse_prebuilt(listing) {
        return prebuilt.map(|p| p.output_targets);
    }
    let mut rows =
        listing.lines().map(|l| l.strip_prefix(';').map(str::trim)).skip_while(|l| *l != Some("Output signature:"));
    if rows.next().is_none() {
        return Ok(0);
    }
    let mut targets = 0;
    for row in rows.skip_while(|l| !l.is_some_and(|l| l.starts_with("---"))).skip(1) {
        let Some(row) = row.filter(|r| !r.is_empty()) else { break };
        if row == "no parameters" {
            break;
        }
        let cols: Vec<&str> = row.split_whitespace().collect();
        let (&[_name, index, _mask, _register, system, ..], 6..) = (&cols[..], cols.len()) else {
            return Err(format!("unexpected Output signature row '{row}'"));
        };
        if system == "TARGET" {
            let index = index.parse::<u32>().map_err(|_| format!("unexpected Output signature row '{row}'"))?;
            targets = targets.max(index + 1);
        }
    }
    Ok(targets)
}

/// `NumThreads=(x,y,z)` of a compute stage, else 1 x 1 x 1.
fn group_size(lines: &[&str]) -> Result<[u32; 3], String> {
    let Some(n) = lines.iter().find_map(|l| l.strip_prefix("NumThreads=(")) else { return Ok([1, 1, 1]) };
    let v: Vec<u32> = n.trim_end_matches(')').split(',').filter_map(|x| x.trim().parse().ok()).collect();
    v.try_into().map_err(|_| format!("NumThreads=({n} is not three numbers"))
}

/// The registers of `SamplerComparisonState` resources in the module's metadata
/// (`!{i32 id, %struct.SamplerComparisonState* undef, !"name", i32 space, i32 register, ...}`).
fn comparison_samplers(listing: &str) -> Result<BTreeSet<u32>, String> {
    let mut out = BTreeSet::new();
    for line in listing.lines().filter(|l| l.contains("%struct.SamplerComparisonState* undef")) {
        let fields: Vec<&str> = line.split(", ").collect();
        let register = fields.get(4).and_then(|f| f.strip_prefix("i32 ")).and_then(|r| r.parse().ok());
        out.insert(register.ok_or_else(|| format!("unexpected sampler metadata: {line}"))?);
    }
    Ok(out)
}

/// A `cbuffer` block from its header at `i`: the top level members and the buffer's size. `i` ends past the block.
fn cbuffer(lines: &[&str], i: &mut usize) -> Result<(Vec<Member>, usize), String> {
    *i += 1;
    expect(lines, i, "{")?;
    let header = lines.get(*i).copied().unwrap_or_default();
    if !header.starts_with("struct ") {
        return Err(format!("expected the buffer's struct, found '{header}'"));
    }
    *i += 1;
    expect(lines, i, "{")?;
    let (members, closing) = members(lines, i)?;
    let size = closing.split_once("Size:").and_then(|(_, s)| s.trim().parse().ok());
    let size = size.ok_or_else(|| format!("no size in '{closing}'"))?;
    expect(lines, i, "}")?;
    Ok((members, size))
}

fn expect(lines: &[&str], i: &mut usize, want: &str) -> Result<(), String> {
    match lines.get(*i) {
        Some(&l) if l == want => {
            *i += 1;
            Ok(())
        }
        l => Err(format!("expected '{want}', found '{}'", l.unwrap_or(&"the end"))),
    }
}

/// The members of a struct body (after its `{`) up to its closing line `} name; ; Offset: n ...`, which is returned.
fn members<'a>(lines: &[&'a str], i: &mut usize) -> Result<(Vec<Member>, &'a str), String> {
    let mut out = Vec::new();
    loop {
        let line = *lines.get(*i).ok_or("the struct does not end")?;
        *i += 1;
        if line.starts_with('}') {
            return Ok((out, line));
        }
        if line.starts_with("struct ") {
            expect(lines, i, "{")?;
            let (inner, closing) = members(lines, i)?;
            let (decl, offset) = declaration(closing.trim_start_matches('}'))?;
            // Inner offsets are those of the first element; the struct ends where its last member does.
            let end = inner.iter().map(|m| m.1 + m.2).max().unwrap_or(offset);
            let (name, count) = array(decl)?;
            out.push((name.to_owned(), offset, packed_array(end.saturating_sub(offset), count)));
            continue;
        }
        let (decl, offset) = declaration(line)?;
        let (ty, name) = decl.rsplit_once(' ').ok_or_else(|| format!("no type in '{line}'"))?;
        let (name, count) = array(name)?;
        out.push((name.to_owned(), offset, packed_array(type_size(ty)?, count)));
    }
}

/// `decl; ; Offset: n [Size: m]` -> (decl, n).
fn declaration(line: &str) -> Result<(&str, usize), String> {
    let (decl, rest) = line.split_once(';').ok_or_else(|| format!("no ';' in '{line}'"))?;
    let offset = rest.split_once("Offset:").and_then(|(_, o)| o.split_whitespace().next()?.parse().ok());
    Ok((decl.trim(), offset.ok_or_else(|| format!("no offset in '{line}'"))?))
}

/// `name[2][3]` -> ("name", 6); `name` -> ("name", 1).
fn array(decl: &str) -> Result<(&str, usize), String> {
    let decl = decl.trim();
    let Some((name, dims)) = decl.split_once('[') else { return Ok((decl, 1)) };
    let mut count = 1;
    for d in dims.split('[') {
        count *= d.trim_end_matches(']').parse::<usize>().map_err(|_| format!("bad array size in '{decl}'"))?;
    }
    Ok((name, count))
}

/// `count` elements of `size` bytes in a constant buffer: every element but the last fills whole 16-byte rows.
fn packed_array(size: usize, count: usize) -> usize {
    if count <= 1 { size } else { (count - 1) * size.next_multiple_of(16) + size }
}

/// Size of a numeric type of the listing: `float`, `uint3`, `column_major float4x3`, `row_major int2x2`, `bool`.
fn type_size(ty: &str) -> Result<usize, String> {
    let (major, base) = match ty.split_once(' ') {
        Some((m @ ("row_major" | "column_major"), b)) => (m, b),
        _ => ("", ty),
    };
    let digits = base.find(|c: char| c.is_ascii_digit()).unwrap_or(base.len());
    let (scalar, shape) = base.split_at(digits);
    let es = match scalar {
        "float" | "int" | "uint" | "bool" | "dword" | "half" | "min16float" | "min16int" | "min16uint" => 4,
        "double" | "int64_t" | "uint64_t" => 8,
        _ => return Err(format!("unknown type '{ty}'")),
    };
    let parse = |s: &str| s.parse::<usize>().map_err(|_| format!("unknown type '{ty}'"));
    Ok(match shape.split_once('x') {
        None if shape.is_empty() => es,
        None => parse(shape)? * es,
        // A row-major matrix stores rows, a column-major one columns, each starting a 16-byte row.
        Some((r, c)) => {
            let (rows, cols) = (parse(r)?, parse(c)?);
            let (lines, len) = if major == "row_major" { (rows, cols) } else { (cols, rows) };
            (lines - 1) * 16 + len * es
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packing() {
        assert_eq!(type_size("float3").unwrap(), 12);
        assert_eq!(type_size("column_major float4x4").unwrap(), 64);
        assert_eq!(type_size("row_major float3x4").unwrap(), 48);
        assert_eq!(type_size("column_major float2x3").unwrap(), 40);
        assert_eq!(packed_array(4, 3), 36);
        assert_eq!(packed_array(16, 2), 32);
        assert_eq!(array("lights[2][3]").unwrap(), ("lights", 6));
    }

    #[test]
    fn input_signature() {
        // A system value between two inputs, an unused input (no Used column) and registers out of order.
        let listing = "; Input signature:\n;\n; Name Index Mask Register SysValue Format Used\n\
            ; -------------------- ----- ------ -------- -------- ------- ------\n\
            ; TEXCOORD 1 xyzw 2 NONE float xyzw\n\
            ; position 0 xyz 0 NONE float xyz\n\
            ; SV_VertexID 0 x 1 VERTID uint x\n\
            ; COLOR 0 xyzw 3 NONE float\n;\n; Output signature:\n";
        let want = [("POSITION0", 0), ("TEXCOORD1", 1), ("COLOR0", 2)].map(|(s, l)| (s.to_owned(), l));
        assert_eq!(input_semantics(listing).unwrap(), want);
        assert!(input_semantics("; Input signature:\n; ---\n; X 0\n").is_err());
        assert!(input_semantics("no signature").unwrap().is_empty());
    }

    #[test]
    fn prebuilt_registers_and_shader_compression_roundtrip() {
        let listing = "\
; Buffer Definitions:\n\
;\n\
; cbuffer FrameCB\n\
; {\n\
;   struct FrameCB\n\
;   {\n\
;     float4 color; // Offset: 0\n\
;   } FrameCB; // Offset: 0 Size: 16\n\
; }\n\
;\n\
; Resource Bindings:\n\
;\n\
; Name Type Format Dim ID HLSL Bind Count\n\
; ---- ---- ------ --- -- --------- -----\n\
; FrameCB cbuffer NA NA CB0 cb0 1\n\
; MainTex texture f32 2d T0 t2 1\n\
; MainSamp sampler NA NA S0 s1 1\n\
; OutBuf UAV u32 r/w U0 u3 1\n\
;\n";
        let packed = pack_listing(listing).unwrap();
        assert!(packed.starts_with(PREBUILT_MAGIC));
        let regs = crate::passthrough::dxil_registers(&packed).unwrap();
        assert_eq!(regs.get("FrameCB"), Some(&('b', 0)));
        assert_eq!(regs.get("MainTex"), Some(&('t', 2)));
        assert_eq!(regs.get("MainSamp"), Some(&('s', 1)));
        assert_eq!(regs.get("OutBuf"), Some(&('u', 3)));

        let dir = tempfile::tempdir().unwrap();
        let big = packed.repeat(4);
        let z = crate::program::compress_shader_cache_bytes(big.as_bytes()).expect("should compress");
        assert!(z.starts_with(crate::program::SHADER_ZLIB_MAGIC));
        assert!(z.len() < big.len());
        let f = dir.path().join("test.refl");
        std::fs::write(&f, &z).unwrap();
        assert_eq!(crate::program::read_cache_file(&f).unwrap(), big.as_bytes());
    }
}
