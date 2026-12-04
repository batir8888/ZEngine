//! Extensible scriptable command buffers (`CommandBuffer`, `CameraEvent`, backlog A-5): recorded in Rust or C# scripts,
//! attached to cameras or executed immediately through [`super::Renderer`].

use serde_json::{Map, json};
use zengine_core::Json;
use zengine_math::{Color, Mat4};

use super::graph::PassStage;

/// Camera injection points where attached [`CommandBuffer`] instances run during scene rendering.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(i32)]
pub enum CameraEvent {
    BeforeShadowMap = 0,
    AfterShadowMap = 1,
    BeforeForwardOpaque = 2,
    AfterForwardOpaque = 3,
    BeforeSkybox = 4,
    AfterSkybox = 5,
    BeforeForwardAlpha = 6,
    AfterForwardAlpha = 7,
    BeforeImageEffects = 8,
    AfterImageEffects = 9,
    AfterEverything = 10,
}

impl CameraEvent {
    pub fn from_i32(value: i32) -> Option<Self> {
        Some(match value {
            0 => Self::BeforeShadowMap,
            1 => Self::AfterShadowMap,
            2 => Self::BeforeForwardOpaque,
            3 => Self::AfterForwardOpaque,
            4 => Self::BeforeSkybox,
            5 => Self::AfterSkybox,
            6 => Self::BeforeForwardAlpha,
            7 => Self::AfterForwardAlpha,
            8 => Self::BeforeImageEffects,
            9 => Self::AfterImageEffects,
            10 => Self::AfterEverything,
            _ => return None,
        })
    }

    /// Corresponding ordered [`PassStage`] in [`super::graph::RenderGraph`].
    pub fn pass_stage(self) -> PassStage {
        match self {
            Self::BeforeShadowMap => PassStage::BeforeShadowMap,
            Self::AfterShadowMap => PassStage::AfterShadowMap,
            Self::BeforeForwardOpaque => PassStage::BeforeForwardOpaque,
            Self::AfterForwardOpaque => PassStage::AfterForwardOpaque,
            Self::BeforeSkybox => PassStage::BeforeSkybox,
            Self::AfterSkybox => PassStage::AfterSkybox,
            Self::BeforeForwardAlpha => PassStage::BeforeForwardAlpha,
            Self::AfterForwardAlpha => PassStage::AfterForwardAlpha,
            Self::BeforeImageEffects => PassStage::BeforeImageEffects,
            Self::AfterImageEffects => PassStage::AfterImageEffects,
            Self::AfterEverything => PassStage::AfterEverything,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::BeforeShadowMap => "BeforeShadowMap",
            Self::AfterShadowMap => "AfterShadowMap",
            Self::BeforeForwardOpaque => "BeforeForwardOpaque",
            Self::AfterForwardOpaque => "AfterForwardOpaque",
            Self::BeforeSkybox => "BeforeSkybox",
            Self::AfterSkybox => "AfterSkybox",
            Self::BeforeForwardAlpha => "BeforeForwardAlpha",
            Self::AfterForwardAlpha => "AfterForwardAlpha",
            Self::BeforeImageEffects => "BeforeImageEffects",
            Self::AfterImageEffects => "AfterImageEffects",
            Self::AfterEverything => "AfterEverything",
        }
    }
}

/// Identifies a render target inside a [`CommandBuffer`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RenderTargetId {
    CurrentActive,
    CameraTarget,
    /// Asset GUID or runtime `"rt:<n>"` reference.
    Texture(String),
    /// Temporary target allocated by [`RenderCommand::GetTemporaryRT`].
    Temporary(i32),
}

impl RenderTargetId {
    pub fn to_json(&self) -> Json {
        match self {
            Self::CurrentActive => json!({ "kind": "current" }),
            Self::CameraTarget => json!({ "kind": "camera" }),
            Self::Texture(s) => json!({ "kind": "texture", "ref": s }),
            Self::Temporary(id) => json!({ "kind": "temp", "id": id }),
        }
    }

    pub fn from_json(j: &Json) -> Option<Self> {
        let kind = j.get("kind")?.as_str()?;
        match kind {
            "current" => Some(Self::CurrentActive),
            "camera" => Some(Self::CameraTarget),
            "texture" => Some(Self::Texture(j.get("ref")?.as_str()?.to_owned())),
            "temp" => Some(Self::Temporary(j.get("id")?.as_i64()? as i32)),
            _ => None,
        }
    }
}

/// One GPU operation recorded in a [`CommandBuffer`].
#[derive(Clone, Debug, PartialEq)]
pub enum RenderCommand {
    SetRenderTarget { color: RenderTargetId },
    ClearRenderTarget { clear_depth: bool, clear_color: bool, color: Color, depth: f32 },
    Blit { src: RenderTargetId, dst: RenderTargetId, material: Option<String>, pass: i32 },
    DrawMesh { mesh: String, matrix: Mat4, material: String, submesh: i32, pass: i32, properties: Option<Json> },
    SetGlobalFloat { name: String, value: f32 },
    SetGlobalVector { name: String, value: [f32; 4] },
    SetGlobalColor { name: String, value: Color },
    EnableShaderKeyword { keyword: String },
    DisableShaderKeyword { keyword: String },
    GetTemporaryRT { name_id: i32, width: i32, height: i32 },
    ReleaseTemporaryRT { name_id: i32 },
    DispatchCompute { shader: String, kernel: i32, groups: [u32; 3] },
}

/// Sequence of rendering commands executed at a [`CameraEvent`] or via `Graphics.ExecuteCommandBuffer`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CommandBuffer {
    pub name: String,
    pub commands: Vec<RenderCommand>,
}

const _: () = {
    fn assert_send_sync<T: Send + Sync>() {}
    let _ = assert_send_sync::<CommandBuffer>;
};

impl CommandBuffer {
    pub fn new(name: impl Into<String>) -> Self {
        Self { name: name.into(), commands: Vec::new() }
    }

    pub fn clear(&mut self) {
        self.commands.clear();
    }

    pub fn is_empty(&self) -> bool {
        self.commands.is_empty()
    }

    pub fn len(&self) -> usize {
        self.commands.len()
    }

    pub fn set_render_target(&mut self, color: RenderTargetId) -> &mut Self {
        self.commands.push(RenderCommand::SetRenderTarget { color });
        self
    }

    pub fn clear_render_target(&mut self, clear_depth: bool, clear_color: bool, color: Color, depth: f32) -> &mut Self {
        self.commands.push(RenderCommand::ClearRenderTarget { clear_depth, clear_color, color, depth });
        self
    }

    pub fn blit(&mut self, src: RenderTargetId, dst: RenderTargetId) -> &mut Self {
        self.commands.push(RenderCommand::Blit { src, dst, material: None, pass: -1 });
        self
    }

    pub fn blit_material(
        &mut self,
        src: RenderTargetId,
        dst: RenderTargetId,
        material: impl Into<String>,
        pass: i32,
    ) -> &mut Self {
        self.commands.push(RenderCommand::Blit { src, dst, material: Some(material.into()), pass });
        self
    }

    pub fn draw_mesh(
        &mut self,
        mesh: impl Into<String>,
        matrix: Mat4,
        material: impl Into<String>,
        submesh: i32,
        pass: i32,
        properties: Option<Json>,
    ) -> &mut Self {
        self.commands.push(RenderCommand::DrawMesh {
            mesh: mesh.into(),
            matrix,
            material: material.into(),
            submesh,
            pass,
            properties,
        });
        self
    }

    pub fn set_global_float(&mut self, name: impl Into<String>, value: f32) -> &mut Self {
        self.commands.push(RenderCommand::SetGlobalFloat { name: name.into(), value });
        self
    }

    pub fn set_global_vector(&mut self, name: impl Into<String>, value: [f32; 4]) -> &mut Self {
        self.commands.push(RenderCommand::SetGlobalVector { name: name.into(), value });
        self
    }

    pub fn set_global_color(&mut self, name: impl Into<String>, value: Color) -> &mut Self {
        self.commands.push(RenderCommand::SetGlobalColor { name: name.into(), value });
        self
    }

    pub fn enable_shader_keyword(&mut self, keyword: impl Into<String>) -> &mut Self {
        self.commands.push(RenderCommand::EnableShaderKeyword { keyword: keyword.into() });
        self
    }

    pub fn disable_shader_keyword(&mut self, keyword: impl Into<String>) -> &mut Self {
        self.commands.push(RenderCommand::DisableShaderKeyword { keyword: keyword.into() });
        self
    }

    pub fn get_temporary_rt(&mut self, name_id: i32, width: i32, height: i32) -> &mut Self {
        self.commands.push(RenderCommand::GetTemporaryRT { name_id, width, height });
        self
    }

    pub fn release_temporary_rt(&mut self, name_id: i32) -> &mut Self {
        self.commands.push(RenderCommand::ReleaseTemporaryRT { name_id });
        self
    }

    pub fn dispatch_compute(&mut self, shader: impl Into<String>, kernel: i32, groups: [u32; 3]) -> &mut Self {
        self.commands.push(RenderCommand::DispatchCompute { shader: shader.into(), kernel, groups });
        self
    }

    pub fn to_json(&self) -> Json {
        let cmds: Vec<Json> = self.commands.iter().map(command_to_json).collect();
        json!({ "name": self.name, "commands": cmds })
    }

    pub fn from_json(j: &Json) -> Option<Self> {
        let name = j.get("name").and_then(Json::as_str).unwrap_or("").to_owned();
        let arr = j.get("commands").and_then(Json::as_array)?;
        let mut commands = Vec::with_capacity(arr.len());
        for item in arr {
            commands.push(command_from_json(item)?);
        }
        Some(Self { name, commands })
    }
}

fn vec4_json(v: [f32; 4]) -> Json {
    json!([v[0], v[1], v[2], v[3]])
}

fn color_json(c: Color) -> Json {
    json!([c.r, c.g, c.b, c.a])
}

fn f4_from_json(j: &Json) -> Option<[f32; 4]> {
    let a = j.as_array()?;
    if a.len() < 4 {
        return None;
    }
    Some([a[0].as_f64()? as f32, a[1].as_f64()? as f32, a[2].as_f64()? as f32, a[3].as_f64()? as f32])
}

fn color_from_json(j: &Json) -> Option<Color> {
    let [r, g, b, a] = f4_from_json(j)?;
    Some(Color::rgba(r, g, b, a))
}

fn mat4_from_json(j: &Json) -> Option<Mat4> {
    let a = j.as_array()?;
    if a.len() < 16 {
        return None;
    }
    let mut m = [[0.0f32; 4]; 4];
    for r in 0..4 {
        for c in 0..4 {
            m[r][c] = a[r * 4 + c].as_f64()? as f32;
        }
    }
    Some(Mat4 { m })
}

fn command_to_json(cmd: &RenderCommand) -> Json {
    match cmd {
        RenderCommand::SetRenderTarget { color } => json!({ "op": "setRT", "target": color.to_json() }),
        RenderCommand::ClearRenderTarget { clear_depth, clear_color, color, depth } => json!({
            "op": "clearRT",
            "depth": clear_depth,
            "color": clear_color,
            "rgba": color_json(*color),
            "z": depth,
        }),
        RenderCommand::Blit { src, dst, material, pass } => {
            let mut m = Map::new();
            m.insert("op".into(), "blit".into());
            m.insert("src".into(), src.to_json());
            m.insert("dst".into(), dst.to_json());
            if let Some(mat) = material {
                m.insert("mat".into(), mat.clone().into());
            }
            m.insert("pass".into(), (*pass).into());
            Json::Object(m)
        }
        RenderCommand::DrawMesh { mesh, matrix, material, submesh, pass, properties } => {
            let flat: Vec<f32> = matrix.m.iter().flatten().copied().collect();
            let mut m = Map::new();
            m.insert("op".into(), "drawMesh".into());
            m.insert("mesh".into(), mesh.clone().into());
            m.insert("mat".into(), material.clone().into());
            m.insert("matrix".into(), Json::from(flat));
            m.insert("submesh".into(), (*submesh).into());
            m.insert("pass".into(), (*pass).into());
            if let Some(props) = properties {
                m.insert("props".into(), props.clone());
            }
            Json::Object(m)
        }
        RenderCommand::SetGlobalFloat { name, value } => {
            json!({ "op": "setFloat", "name": name, "value": value })
        }
        RenderCommand::SetGlobalVector { name, value } => {
            json!({ "op": "setVec", "name": name, "value": vec4_json(*value) })
        }
        RenderCommand::SetGlobalColor { name, value } => {
            json!({ "op": "setColor", "name": name, "value": color_json(*value) })
        }
        RenderCommand::EnableShaderKeyword { keyword } => json!({ "op": "enableKw", "kw": keyword }),
        RenderCommand::DisableShaderKeyword { keyword } => json!({ "op": "disableKw", "kw": keyword }),
        RenderCommand::GetTemporaryRT { name_id, width, height } => {
            json!({ "op": "getTempRT", "id": name_id, "w": width, "h": height })
        }
        RenderCommand::ReleaseTemporaryRT { name_id } => json!({ "op": "relTempRT", "id": name_id }),
        RenderCommand::DispatchCompute { shader, kernel, groups } => {
            json!({ "op": "dispatch", "shader": shader, "kernel": kernel, "groups": groups })
        }
    }
}

fn command_from_json(j: &Json) -> Option<RenderCommand> {
    let op = j.get("op")?.as_str()?;
    Some(match op {
        "setRT" => RenderCommand::SetRenderTarget { color: RenderTargetId::from_json(j.get("target")?)? },
        "clearRT" => RenderCommand::ClearRenderTarget {
            clear_depth: j.get("depth").and_then(Json::as_bool).unwrap_or(false),
            clear_color: j.get("color").and_then(Json::as_bool).unwrap_or(false),
            color: j.get("rgba").and_then(color_from_json).unwrap_or(Color::BLACK),
            depth: j.get("z").and_then(Json::as_f64).unwrap_or(1.0) as f32,
        },
        "blit" => RenderCommand::Blit {
            src: RenderTargetId::from_json(j.get("src")?)?,
            dst: RenderTargetId::from_json(j.get("dst")?)?,
            material: j.get("mat").and_then(Json::as_str).map(str::to_owned),
            pass: j.get("pass").and_then(Json::as_i64).unwrap_or(-1) as i32,
        },
        "drawMesh" => RenderCommand::DrawMesh {
            mesh: j.get("mesh")?.as_str()?.to_owned(),
            matrix: mat4_from_json(j.get("matrix")?)?,
            material: j.get("mat").and_then(Json::as_str).unwrap_or("builtin:Default").to_owned(),
            submesh: j.get("submesh").and_then(Json::as_i64).unwrap_or(0) as i32,
            pass: j.get("pass").and_then(Json::as_i64).unwrap_or(-1) as i32,
            properties: j.get("props").cloned(),
        },
        "setFloat" => RenderCommand::SetGlobalFloat {
            name: j.get("name")?.as_str()?.to_owned(),
            value: j.get("value")?.as_f64()? as f32,
        },
        "setVec" => RenderCommand::SetGlobalVector {
            name: j.get("name")?.as_str()?.to_owned(),
            value: f4_from_json(j.get("value")?)?,
        },
        "setColor" => RenderCommand::SetGlobalColor {
            name: j.get("name")?.as_str()?.to_owned(),
            value: color_from_json(j.get("value")?)?,
        },
        "enableKw" => RenderCommand::EnableShaderKeyword { keyword: j.get("kw")?.as_str()?.to_owned() },
        "disableKw" => RenderCommand::DisableShaderKeyword { keyword: j.get("kw")?.as_str()?.to_owned() },
        "getTempRT" => RenderCommand::GetTemporaryRT {
            name_id: j.get("id")?.as_i64()? as i32,
            width: j.get("w")?.as_i64()? as i32,
            height: j.get("h")?.as_i64()? as i32,
        },
        "relTempRT" => RenderCommand::ReleaseTemporaryRT { name_id: j.get("id")?.as_i64()? as i32 },
        "dispatch" => {
            let g = j.get("groups")?.as_array()?;
            if g.len() < 3 {
                return None;
            }
            RenderCommand::DispatchCompute {
                shader: j.get("shader")?.as_str()?.to_owned(),
                kernel: j.get("kernel")?.as_i64()? as i32,
                groups: [g[0].as_u64()? as u32, g[1].as_u64()? as u32, g[2].as_u64()? as u32],
            }
        }
        _ => return None,
    })
}
