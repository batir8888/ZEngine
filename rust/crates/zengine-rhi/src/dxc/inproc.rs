//! In-process HLSL compilation and binary DXIL reflection via `dxcompiler.dll` (`IDxcCompiler3` + `IDxcUtils` +
//! `ID3D12ShaderReflection`): avoids spawning `dxc.exe`, writing temporary files, and parsing `-Fc` text listings.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{CStr, c_void};
use std::path::Path;
use std::sync::OnceLock;

use libloading::Library;
use windows::Win32::Graphics::Direct3D::Dxc::{
    CLSID_DxcCompiler, CLSID_DxcUtils, DXC_CP_UTF8, DXC_OUT_ERRORS, DXC_OUT_OBJECT, DXC_OUT_REFLECTION, DxcBuffer,
    IDxcBlob, IDxcBlobUtf8, IDxcCompiler3, IDxcIncludeHandler, IDxcResult, IDxcUtils,
};
use windows::Win32::Graphics::Direct3D::{
    D3D_CT_CBUFFER, D3D_NAME_TARGET, D3D_NAME_UNDEFINED, D3D_RETURN_TYPE_SINT, D3D_RETURN_TYPE_UINT,
    D3D_SIF_COMPARISON_SAMPLER, D3D_SIT_BYTEADDRESS, D3D_SIT_CBUFFER, D3D_SIT_RTACCELERATIONSTRUCTURE, D3D_SIT_SAMPLER,
    D3D_SIT_STRUCTURED, D3D_SIT_TEXTURE, D3D_SIT_UAV_APPEND_STRUCTURED, D3D_SIT_UAV_CONSUME_STRUCTURED,
    D3D_SIT_UAV_RWBYTEADDRESS, D3D_SIT_UAV_RWSTRUCTURED, D3D_SIT_UAV_RWSTRUCTURED_WITH_COUNTER, D3D_SIT_UAV_RWTYPED,
    D3D_SRV_DIMENSION_BUFFER, D3D_SRV_DIMENSION_BUFFEREX, D3D_SRV_DIMENSION_TEXTURE1D, D3D_SRV_DIMENSION_TEXTURE2D,
    D3D_SRV_DIMENSION_TEXTURE2DARRAY, D3D_SRV_DIMENSION_TEXTURE3D, D3D_SRV_DIMENSION_TEXTURECUBE,
    D3D_SRV_DIMENSION_TEXTURECUBEARRAY,
};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_SHADER_BUFFER_DESC, D3D12_SHADER_DESC, D3D12_SHADER_INPUT_BIND_DESC, D3D12_SHADER_VARIABLE_DESC,
    D3D12_SIGNATURE_PARAMETER_DESC, ID3D12ShaderReflection,
};
use windows_core::{GUID, HRESULT, Interface, PCWSTR};

use super::{CB_BASE, DXIL_FLAGS, MAX_CB_SLOTS, SAMPLER_BASE, SRV_BASE, Stage, UAV_BASE, dxc_path};
use crate::dxil_reflect;
use crate::passthrough::Reflection;
use crate::program::BindKind;
use crate::rhi;

type DxcCreateInstanceFn =
    unsafe extern "system" fn(rclsid: *const GUID, riid: *const GUID, ppv: *mut *mut c_void) -> HRESULT;

struct DxcDll {
    _lib: Library,
    create_instance: DxcCreateInstanceFn,
}

// SAFETY: `DxcCreateInstance` in `dxcompiler.dll` is safe to invoke from multiple threads; each call creates its own
// `IDxcCompiler3` / `IDxcUtils` instances and never shares mutable COM state across threads.
unsafe impl Send for DxcDll {}
unsafe impl Sync for DxcDll {}

static DLL: OnceLock<Option<DxcDll>> = OnceLock::new();

fn load_dll() -> Option<&'static DxcDll> {
    DLL.get_or_init(|| {
        let exe = dxc_path();
        if exe.as_os_str().is_empty() {
            return None;
        }
        let dll_path = exe.parent().filter(|p| !p.as_os_str().is_empty()).map(|p| p.join("dxcompiler.dll"))?;
        if !dll_path.is_file() {
            return None;
        }
        // SAFETY: `dll_path` is a verified `dxcompiler.dll` alongside `dxc.exe`.
        unsafe {
            let lib = Library::new(&dll_path).ok()?;
            let sym = lib.get::<DxcCreateInstanceFn>(b"DxcCreateInstance\0").ok()?;
            let create_instance = *sym;
            Some(DxcDll { _lib: lib, create_instance })
        }
    })
    .as_ref()
}

fn create_instance<T: Interface>(dll: &DxcDll, clsid: &GUID) -> Result<T, String> {
    let mut raw: *mut c_void = std::ptr::null_mut();
    // SAFETY: `clsid` and `T::IID` are valid GUIDs; `raw` receives a newly ref-counted COM interface on success.
    let hr = unsafe { (dll.create_instance)(clsid, &T::IID, &mut raw) };
    hr.ok().map_err(|e| format!("DxcCreateInstance failed: {e}"))?;
    if raw.is_null() {
        return Err("DxcCreateInstance returned null".into());
    }
    // SAFETY: `raw` is a non-null owned pointer to `T`.
    Ok(unsafe { T::from_raw(raw) })
}

fn utf16z(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn compile_raw(dll: &DxcDll, source: &str, args: &[String]) -> Result<IDxcResult, String> {
    let compiler: IDxcCompiler3 = create_instance(dll, &CLSID_DxcCompiler)?;
    let wide: Vec<Vec<u16>> = args.iter().map(|a| utf16z(a)).collect();
    let ptrs: Vec<PCWSTR> = wide.iter().map(|w| PCWSTR(w.as_ptr())).collect();
    let buf = DxcBuffer { Ptr: source.as_ptr() as *const c_void, Size: source.len(), Encoding: DXC_CP_UTF8.0 };
    // SAFETY: `buf` points to `source` for the duration of `Compile`; `ptrs` stay alive for the call.
    let result: IDxcResult = unsafe { compiler.Compile(&buf, Some(&ptrs), None::<&IDxcIncludeHandler>) }
        .map_err(|e| format!("dxcompiler Compile failed: {e}"))?;
    Ok(result)
}

fn extract_errors(result: &IDxcResult) -> String {
    let mut err_blob: Option<IDxcBlobUtf8> = None;
    // SAFETY: `GetOutput` writes an owned COM pointer when `DXC_OUT_ERRORS` is present.
    let ok = unsafe { result.GetOutput(DXC_OUT_ERRORS, std::ptr::null_mut(), &mut err_blob) }.is_ok();
    if !ok {
        return String::new();
    }
    let Some(blob) = err_blob else { return String::new() };
    // SAFETY: `IDxcBlobUtf8` holds UTF-8 bytes of length `GetStringLength`.
    unsafe {
        let len = blob.GetStringLength();
        let ptr = blob.GetStringPointer().as_ptr();
        if ptr.is_null() || len == 0 {
            return String::new();
        }
        let bytes = std::slice::from_raw_parts(ptr, len);
        String::from_utf8_lossy(bytes).replace("shader.hlsl", "shader").trim().to_owned()
    }
}

fn extract_blob(result: &IDxcResult, kind: windows::Win32::Graphics::Direct3D::Dxc::DXC_OUT_KIND) -> Option<Vec<u8>> {
    let mut blob: Option<IDxcBlob> = None;
    // SAFETY: `GetOutput` writes an owned `IDxcBlob` when `kind` is present.
    unsafe { result.GetOutput(kind, std::ptr::null_mut(), &mut blob) }.ok()?;
    let blob = blob?;
    // SAFETY: `GetBufferPointer` / `GetBufferSize` describe the blob's backing memory while `blob` is alive.
    unsafe {
        let ptr = blob.GetBufferPointer() as *const u8;
        let len = blob.GetBufferSize();
        if ptr.is_null() || len == 0 {
            return None;
        }
        Some(std::slice::from_raw_parts(ptr, len).to_vec())
    }
}

fn cstr(p: windows_core::PCSTR) -> String {
    if p.is_null() {
        return String::new();
    }
    // SAFETY: COM reflection strings are NUL-terminated UTF-8/ASCII pointers valid while the reflection lives.
    unsafe { CStr::from_ptr(p.as_ptr() as *const i8) }.to_string_lossy().into_owned()
}

fn reflect_binary(dll: &DxcDll, refl_bytes: &[u8]) -> Result<String, String> {
    let utils: IDxcUtils = create_instance(dll, &CLSID_DxcUtils)?;
    let buf = DxcBuffer { Ptr: refl_bytes.as_ptr() as *const c_void, Size: refl_bytes.len(), Encoding: 0 };
    let mut raw: *mut c_void = std::ptr::null_mut();
    // SAFETY: `buf` points to the binary reflection blob returned by DXC.
    unsafe { utils.CreateReflection(&buf, &ID3D12ShaderReflection::IID, &mut raw) }
        .map_err(|e| format!("DXC CreateReflection failed: {e}"))?;
    if raw.is_null() {
        return Err("DXC CreateReflection returned null".into());
    }
    // SAFETY: `raw` is a valid owned `ID3D12ShaderReflection` COM pointer.
    let refl = unsafe { ID3D12ShaderReflection::from_raw(raw) };

    let mut desc = D3D12_SHADER_DESC::default();
    // SAFETY: valid COM call on `refl`.
    unsafe { refl.GetDesc(&mut desc) }.map_err(|e| format!("ID3D12ShaderReflection::GetDesc failed: {e}"))?;

    let (mut gx, mut gy, mut gz) = (0u32, 0u32, 0u32);
    // SAFETY: valid COM call on `refl`.
    unsafe { refl.GetThreadGroupSize(Some(&mut gx), Some(&mut gy), Some(&mut gz)) };
    let group = if gx == 0 && gy == 0 && gz == 0 { [1, 1, 1] } else { [gx.max(1), gy.max(1), gz.max(1)] };

    let mut cb_sizes: BTreeMap<String, usize> = BTreeMap::new();
    let mut members: BTreeMap<String, Vec<(String, usize, usize)>> = BTreeMap::new();
    for i in 0..desc.ConstantBuffers {
        // SAFETY: `i < desc.ConstantBuffers`.
        let Some(cb) = (unsafe { refl.GetConstantBufferByIndex(i) }) else { continue };
        let mut cb_desc = D3D12_SHADER_BUFFER_DESC::default();
        if unsafe { cb.GetDesc(&mut cb_desc) }.is_err() || cb_desc.Type != D3D_CT_CBUFFER {
            continue;
        }
        let name = cstr(cb_desc.Name);
        let mut vars = Vec::with_capacity(cb_desc.Variables as usize);
        for j in 0..cb_desc.Variables {
            let Some(var) = (unsafe { cb.GetVariableByIndex(j) }) else { continue };
            let mut vdesc = D3D12_SHADER_VARIABLE_DESC::default();
            if unsafe { var.GetDesc(&mut vdesc) }.is_err() {
                continue;
            }
            vars.push((cstr(vdesc.Name), vdesc.StartOffset as usize, vdesc.Size as usize));
        }
        let unpadded = vars.iter().map(|m| m.1 + m.2).max().unwrap_or(cb_desc.Size as usize);
        cb_sizes.insert(name.clone(), unpadded);
        members.insert(name, vars);
    }

    let mut resources = Vec::with_capacity(desc.BoundResources as usize);
    let mut raw_buffers = BTreeSet::new();
    for i in 0..desc.BoundResources {
        let mut b = D3D12_SHADER_INPUT_BIND_DESC::default();
        // SAFETY: `i < desc.BoundResources`.
        unsafe { refl.GetResourceBindingDesc(i, &mut b) }
            .map_err(|e| format!("GetResourceBindingDesc({i}) failed: {e}"))?;
        let name = cstr(b.Name);
        if b.BindCount != 1 {
            return Err(format!("'{name}': arrays of resources ({}) are not supported", b.BindCount));
        }
        if b.Space != 0 {
            return Err(format!("'{name}' is in register space {}: use space 0", b.Space));
        }
        let (base, kind) = match b.Type {
            D3D_SIT_CBUFFER => {
                let size = *cb_sizes.get(&name).ok_or_else(|| format!("cbuffer '{name}' has no definition"))?;
                (CB_BASE, BindKind::Uniform { size: size as u64 })
            }
            D3D_SIT_SAMPLER => {
                let comparison = (b.uFlags & D3D_SIF_COMPARISON_SAMPLER.0 as u32) != 0;
                (SAMPLER_BASE, BindKind::Sampler { comparison })
            }
            D3D_SIT_RTACCELERATIONSTRUCTURE => (SRV_BASE, BindKind::AccelerationStructure),
            D3D_SIT_STRUCTURED => (SRV_BASE, BindKind::Storage { read_only: true }),
            D3D_SIT_BYTEADDRESS => {
                raw_buffers.insert(name.clone());
                (SRV_BASE, BindKind::Storage { read_only: true })
            }
            D3D_SIT_UAV_RWSTRUCTURED
            | D3D_SIT_UAV_APPEND_STRUCTURED
            | D3D_SIT_UAV_CONSUME_STRUCTURED
            | D3D_SIT_UAV_RWSTRUCTURED_WITH_COUNTER => (UAV_BASE, BindKind::Storage { read_only: false }),
            D3D_SIT_UAV_RWBYTEADDRESS => {
                raw_buffers.insert(name.clone());
                (UAV_BASE, BindKind::Storage { read_only: false })
            }
            D3D_SIT_TEXTURE => (SRV_BASE, srv_uav_resource(&name, b.Dimension, b.ReturnType, true)?),
            D3D_SIT_UAV_RWTYPED => (UAV_BASE, srv_uav_resource(&name, b.Dimension, b.ReturnType, false)?),
            other => return Err(format!("'{name}': unsupported resource type {:?}", other)),
        };
        resources.push((base + b.BindPoint, name, kind));
    }

    let mut inputs = Vec::new();
    for i in 0..desc.InputParameters {
        let mut p = D3D12_SIGNATURE_PARAMETER_DESC::default();
        if unsafe { refl.GetInputParameterDesc(i, &mut p) }.is_err() {
            continue;
        }
        let sem = cstr(p.SemanticName).to_ascii_uppercase();
        if p.SystemValueType == D3D_NAME_UNDEFINED && !sem.starts_with("SV_") {
            inputs.push((p.Register, format!("{sem}{}", p.SemanticIndex)));
        }
    }
    inputs.sort_by_key(|x| x.0);
    let input_semantics: Vec<(String, u32)> =
        inputs.into_iter().enumerate().map(|(loc, (_, sem))| (sem, loc as u32)).collect();

    let mut output_targets = 0u32;
    for i in 0..desc.OutputParameters {
        let mut p = D3D12_SIGNATURE_PARAMETER_DESC::default();
        if unsafe { refl.GetOutputParameterDesc(i, &mut p) }.is_err() {
            continue;
        }
        if p.SystemValueType == D3D_NAME_TARGET {
            output_targets = output_targets.max(p.SemanticIndex + 1);
        }
    }

    let reflection = Reflection { resources, members, group };
    dxil_reflect::pack_prebuilt(&reflection, &raw_buffers, &input_semantics, output_targets)
}

fn srv_uav_resource(
    name: &str,
    dim: windows::Win32::Graphics::Direct3D::D3D_SRV_DIMENSION,
    ret: windows::Win32::Graphics::Direct3D::D3D_RESOURCE_RETURN_TYPE,
    srv: bool,
) -> Result<BindKind, String> {
    if dim == D3D_SRV_DIMENSION_BUFFER || dim == D3D_SRV_DIMENSION_BUFFEREX {
        return Ok(BindKind::Storage { read_only: srv });
    }
    let view = match dim {
        D3D_SRV_DIMENSION_TEXTURE1D => rhi::ViewDimension::D1,
        D3D_SRV_DIMENSION_TEXTURE2D => rhi::ViewDimension::D2,
        D3D_SRV_DIMENSION_TEXTURE2DARRAY => rhi::ViewDimension::D2Array,
        D3D_SRV_DIMENSION_TEXTURE3D => rhi::ViewDimension::D3,
        D3D_SRV_DIMENSION_TEXTURECUBE => rhi::ViewDimension::Cube,
        D3D_SRV_DIMENSION_TEXTURECUBEARRAY => rhi::ViewDimension::CubeArray,
        other => return Err(format!("'{name}': {:?} resources are not supported", other)),
    };
    let sample = if srv {
        match ret {
            D3D_RETURN_TYPE_UINT => rhi::SampleType::Uint,
            D3D_RETURN_TYPE_SINT => rhi::SampleType::Sint,
            _ => rhi::SampleType::Float,
        }
    } else {
        rhi::SampleType::Float
    };
    Ok(BindKind::Texture { dim: view, sample })
}

/// Compiles `source` to DXIL + binary `ZREFL1` reflection in-process via `dxcompiler.dll`.
/// Returns `None` if `dxcompiler.dll` is not available alongside `dxc.exe`.
pub(super) fn compile_dxil(
    source: &str,
    entry: &str,
    profile: &str,
    defines: &[String],
    extra: &[&str],
) -> Option<Result<(Vec<u8>, String), String>> {
    let dll = load_dll()?;
    let mut args = vec!["shader.hlsl".to_owned(), "-T".to_owned(), profile.to_owned()];
    if !profile.starts_with("lib_") {
        args.extend(["-E".to_owned(), entry.to_owned()]);
    }
    args.extend(DXIL_FLAGS.iter().chain(extra).map(|s| (*s).to_owned()));
    args.extend(defines.iter().map(|d| format!("-D{d}")));
    let res = match compile_raw(dll, source, &args) {
        Ok(r) => r,
        Err(e) => return Some(Err(e)),
    };
    // SAFETY: valid COM call on `res`.
    let status = unsafe { res.GetStatus() };
    let failed = status.map(|hr| hr.is_err()).unwrap_or(true);
    let code = if failed { None } else { extract_blob(&res, DXC_OUT_OBJECT) };
    let Some(code) = code else {
        let diag = extract_errors(&res);
        return Some(Err(if diag.is_empty() { "dxcompiler failed".into() } else { diag }));
    };
    if profile.starts_with("lib_") {
        return Some(Ok((code, String::new())));
    }
    let refl = match extract_blob(&res, DXC_OUT_REFLECTION) {
        Some(blob) => match reflect_binary(dll, &blob) {
            Ok(packed) => packed,
            Err(e) => return Some(Err(e)),
        },
        None => match reflect_binary(dll, &code) {
            Ok(packed) => packed,
            Err(e) => return Some(Err(e)),
        },
    };
    Some(Ok((code, refl)))
}

/// Compiles `source` to SPIR-V words in-process via `dxcompiler.dll`.
/// Returns `None` if `dxcompiler.dll` is not available alongside `dxc.exe`.
pub(super) fn compile_spirv(
    source: &str,
    entry: &str,
    stage: Stage,
    defines: &[String],
    extra: &[&str],
    env: &str,
) -> Option<Result<Vec<u32>, String>> {
    let dll = load_dll()?;
    let mut args: Vec<String> = [
        "shader.hlsl",
        "-spirv",
        "-T",
        stage.profile(),
        "-E",
        entry,
        &format!("-fspv-target-env={env}"),
        "-fvk-use-dx-layout",
        "-HV",
        "2018",
        "-O3",
    ]
    .iter()
    .map(|s| (*s).to_owned())
    .collect();
    args.extend(
        [
            ("-fvk-b-shift", CB_BASE),
            ("-fvk-t-shift", SRV_BASE),
            ("-fvk-s-shift", SAMPLER_BASE),
            ("-fvk-u-shift", UAV_BASE),
        ]
        .into_iter()
        .flat_map(|(flag, base)| [flag.to_owned(), base.to_string(), "0".to_owned()]),
    );
    args.extend(["-fvk-bind-globals".into(), (CB_BASE + MAX_CB_SLOTS - 1).to_string(), "0".into()]);
    args.extend(defines.iter().map(|d| format!("-D{d}")));
    args.extend(extra.iter().map(|s| (*s).to_owned()));
    let res = match compile_raw(dll, source, &args) {
        Ok(r) => r,
        Err(e) => return Some(Err(e)),
    };
    // SAFETY: valid COM call on `res`.
    let status = unsafe { res.GetStatus() };
    let failed = status.map(|hr| hr.is_err()).unwrap_or(true);
    let bytes = if failed { None } else { extract_blob(&res, DXC_OUT_OBJECT) };
    match bytes {
        Some(b) if b.len() % 4 == 0 && !b.is_empty() => {
            Some(Ok(b.as_chunks::<4>().0.iter().map(|w| u32::from_le_bytes([w[0], w[1], w[2], w[3]])).collect()))
        }
        _ => {
            let diag = extract_errors(&res);
            Some(Err(if diag.is_empty() { "dxcompiler SPIR-V failed".into() } else { diag }))
        }
    }
}

/// Checks whether `dxcompiler.dll` sits next to `exe` (used by `dxc::found`).
pub(super) fn dll_next_to(exe: &Path) -> bool {
    exe.parent().filter(|p| !p.as_os_str().is_empty()).is_some_and(|p| p.join("dxcompiler.dll").is_file())
}
