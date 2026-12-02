//! Benchmark project generator (port of tools/bench/bench_gen.cpp): writes a ZEngine project with stress scenes for
//! the player and editor benchmarks (see scripts/bench.cmd).
//!
//! ```text
//! zengine-bench-gen <projectDir>
//! ```
//!
//! Scenes (Assets/Scenes):
//!   Meshes5k      5000 mesh renderers, 20 materials (standard, transparent, custom shader, shader graph), 1
//!                 directional and 8 point lights with shadows
//!   Scripts2k     1000 objects moved by a C# Update + 1000 objects with an empty Update
//!   Skinned50     50 animated skinned characters (16-bone chain each)
//!   Physics500    500 dynamic rigidbodies falling onto a ground box
//!   TwoD          256x256 tilemap, 2000 sprites in 4 sorting layers, 10 particle systems
//!   UIHeavy       a canvas with 500 UI elements
//!   BigWorld      20000 static meshes over 2 km (32 mesh/material pairs), a directional light with shadows
//!   Kinds300      3000 renderers of 300 distinct meshes, 8 materials, 1 directional and 8 point lights with shadows
//!   Textures100   100 cubes, each with its own 1024x1024 PNG (texture loading, first frame, memory)
//!   Anim200       200 animators: transform and non-transform curves, an animation event per cycle
//!   Physics2D500  500 dynamic 2D bodies falling onto a ground
//!   Entities100k, Entities100kFew, Entities100kAll
//!                 100000 entities drawn by EntitiesGraphicsSystem (4 RenderMesh values); none, 1 % or all of them
//!                 move every frame
//!   EditorScripts 300 [ExecuteAlways] scripts with OnDrawGizmos and a custom editor, one logging every frame
//!                 (editor benchmark)
//!
//! The project is deterministic: the same scenes (and object ids) are generated on every run.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use serde::Serialize;
use serde_json::json;
use zengine_anim::{AnimState, AnimationClip, AnimationCurve, AnimationEvent, AnimatorController, KeyMode};
use zengine_assets::{AssetDatabase, Material, save_png};
use zengine_core::{Json, ObjectId, base64, files};
use zengine_engine::{BuildScene, ProjectSettings, create_project_on_disk};
use zengine_math::{Color, DEG2RAD, PI, Quat, RAD2DEG, Vec2, Vec3};
use zengine_render::shader::PropertyType;
use zengine_render::shadergraph::{SGProperty, ShaderGraph, no_subgraphs};
use zengine_scene::components::{
    Animator, BoxCollider2D, Camera, CameraClear, Canvas, CanvasScaleMode, Light, LightType, MeshRenderer,
    ParticleSystem, RectTransform, ScriptComponent, SpriteRenderer, Tilemap, TilemapRenderer, UIImage, UIText,
    add_primitive_collider, register_builtin_components,
};
use zengine_scene::{Scene, SceneSerializer, static_flags};
use zengine_tilemap::{TileAsset, TileCollider};

const GLOW_SHADER: &str = r#"Shader "Bench/Glow"
Properties {
    _Color ("Tint", Color) = (0.2, 0.5, 0.9, 1)
    _Boost ("Boost", Range(0, 4)) = 1.5
    _Mask ("Mask", 2D) = "black" {}
}
HLSLPROGRAM
#pragma vertex vert
#pragma fragment frag
#pragma multi_compile _ GLOW_ON
#pragma multi_compile_instancing
#include "ZEngine.hlsl"
struct V2F { float4 pos : SV_POSITION; float2 uv : TEXCOORD0; };
V2F vert(ZEngineAttributes v) {
    ZENGINE_SETUP_INSTANCE(v);
    V2F o;
    o.pos = ZEngineObjectToClip(v.positionOS);
    o.uv = TRANSFORM_TEX(v.uv, _Mask);
    return o;
}
float4 frag(V2F i) : SV_Target {
    float3 c = _Color.rgb * _Boost + _Mask.Sample(sampler_Mask, i.uv).rgb;
#ifdef GLOW_ON
    c *= 2.0;
#endif
    return float4(c, 1);
}
ENDHLSL
"#;

const MOVER_CS: &str = r#"using ZEngine;

public class BenchMover : MonoBehaviour
{
    public float speed = 45f;
    float3 start;

    void Start() { start = transform.position; }

    void Update()
    {
        transform.Rotate(0, speed * Time.deltaTime, 0);
        var p = start;
        p.y += math.sin(Time.time * 2f + start.x * 0.3f) * 0.5f;
        transform.position = p;
    }
}
"#;

const EMPTY_CS: &str = r#"using ZEngine;

public class BenchEmpty : MonoBehaviour
{
    void Update() { }
}
"#;

/// Entities100k*: the spawner (how many of the entities move) and the job moving them. Movers have their own
/// archetype, so a frame changes only their chunks.
const ENTITIES_CS: &str = r#"using ZEngine;
using ZEngine.Collections;
using ZEngine.Entities;
using ZEngine.Rendering;
using ZEngine.Transforms;

public struct BenchSway : IComponentData { public float3 Start; }

public struct BenchSwayJob : IJobEntity<RefRW<LocalTransform>, RefRO<BenchSway>>
{
    public float Time;
    public void Execute(RefRW<LocalTransform> t, RefRO<BenchSway> s)
    {
        var p = s.ValueRO.Start;
        p.y += math.sin(Time * 2f + p.x * 0.3f) * 0.5f;
        t.ValueRW.Position = p;
    }
}

public struct BenchSwaySystem : ISystem
{
    public void OnUpdate(ref SystemState state)
    {
        state.Dependency = SystemAPI.Query<RefRW<LocalTransform>, RefRO<BenchSway>>()
            .ScheduleParallel(new BenchSwayJob { Time = (float)SystemAPI.Time.ElapsedTime }, state.Dependency);
    }
}

public class BenchEntities : MonoBehaviour
{
    // Every how many entities one moves (0: none).
    protected virtual int MoveEvery => 0;

    void Start()
    {
        var em = World.DefaultGameObjectInjectionWorld.EntityManager;
        var still = em.CreateArchetype(typeof(LocalTransform), typeof(LocalToWorld), typeof(RenderMesh));
        var moving = em.CreateArchetype(typeof(LocalTransform), typeof(LocalToWorld), typeof(RenderMesh), typeof(BenchSway));
        string[] meshes = { "builtin:Cube", "builtin:Sphere" };
        string[] materials = { "builtin:Red", "builtin:Green" };
        for (int i = 0; i < 100000; i++)
        {
            bool moves = MoveEvery > 0 && i % MoveEvery == 0;
            var e = em.CreateEntity(moves ? moving : still);
            var p = new float3((i % 400 - 200) * 1.5f, 0f, (i / 400) * 1.5f);
            em.SetComponentData(e, LocalTransform.FromPositionRotationScale(p, quaternion.identity, 0.8f));
            em.SetSharedComponent(e, new RenderMesh(meshes[i / 400 % 2], materials[i % 400 / 200]));
            if (moves) em.SetComponentData(e, new BenchSway { Start = p });
        }
    }
}

public class BenchEntitiesFew : BenchEntities
{
    protected override int MoveEvery => 100;
}

public class BenchEntitiesAll : BenchEntities
{
    protected override int MoveEvery => 1;
}
"#;

/// Animation events land here (Anim200).
const STEP_CS: &str = r#"using ZEngine;

public class BenchStep : MonoBehaviour
{
    public int steps;
    void OnStep(float strength) { steps++; }
}
"#;

/// Edit-mode script with gizmos (EditorScripts) and its custom inspector.
const GIZMO_CS: &str = r#"using ZEngine;

[ExecuteAlways]
public class BenchGizmo : MonoBehaviour
{
    public float size = 1f;
    public Color tint = Color.cyan;
    void Update() { transform.Rotate(0, 30f * Time.deltaTime, 0); }
    void OnDrawGizmos() { Gizmos.color = tint; Gizmos.DrawWireCube(transform.position, new float3(1f) * size); }
    void OnDrawGizmosSelected() { Gizmos.DrawWireSphere(transform.position, size); }
}
"#;

const LOGGER_CS: &str = r#"using ZEngine;

[ExecuteAlways]
public class BenchLogEveryFrame : MonoBehaviour
{
    int n;
    void Update() { Debug.Log("frame " + n++); }
}
"#;

const GIZMO_EDITOR_CS: &str = r#"using ZEngine;
using ZEngineEditor;

[CustomEditor(typeof(BenchGizmo))]
public class BenchGizmoEditor : Editor
{
    public override void OnInspectorGUI()
    {
        serializedObject.Update();
        EditorGUILayout.LabelField("Bench gizmo");
        DrawDefaultInspector();
        serializedObject.ApplyModifiedProperties();
    }
}
"#;

const TEXTURE_COUNT: usize = 100;
const TEXTURE_SIZE: u32 = 1024;
const PRIMITIVES: [&str; 4] = ["builtin:Cube", "builtin:Sphere", "builtin:Cylinder", "builtin:Capsule"];

/// JSON with the given indentation (C++ `Json::dump(indent)`).
fn dump(j: &Json, indent: usize) -> String {
    let spaces = " ".repeat(indent);
    let mut out = Vec::new();
    let mut ser = serde_json::Serializer::with_formatter(
        &mut out,
        serde_json::ser::PrettyFormatter::with_indent(spaces.as_bytes()),
    );
    j.serialize(&mut ser).expect("JSON values always serialize");
    String::from_utf8(out).expect("serde_json writes UTF-8")
}

struct Gen {
    root: PathBuf,
    db: AssetDatabase,
}

/// Asset references the scenes use.
#[derive(Default)]
struct Assets {
    /// 20 materials.
    materials: Vec<String>,
    skinned_model: String,
    tiles: Vec<String>,
    sprite: String,
    /// Textures100: one material per texture.
    textured_materials: Vec<String>,
    /// Anim200.
    bob_controller: String,
}

impl Gen {
    fn write(&self, rel: &str, text: &str) -> bool {
        files::write_text_file(self.root.join(rel), text).is_ok()
    }

    fn reference(&self, rel: &str) -> String {
        self.db.ref_from_path(rel)
    }

    fn save_scene(&self, scene: &mut Scene, name: &str) -> bool {
        scene.name = name.into();
        let rel = format!("Assets/Scenes/{name}.scene");
        scene.path = rel.clone();
        let ok = self.write(&rel, &(dump(&SceneSerializer::save(scene), 1) + "\n"));
        println!("  {name:<12} {:>6} objects{}", scene.objects().len(), if ok { "" } else { "  (write failed)" });
        ok
    }

    fn write_png(&self, rel: &str, w: u32, h: u32, px: &[u8]) {
        let path = self.root.join(rel);
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if !save_png(&path, w, h, px) {
            println!("  could not write {rel}");
        }
    }

    fn write_texture(&self, rel: &str, w: u32, h: u32, cells: u32) {
        let mut px = vec![0u8; (w * h * 4) as usize];
        for y in 0..h {
            for x in 0..w {
                let cell = x * cells / w;
                let check = ((x / 4) + (y / 4)) & 1 == 1;
                let p = &mut px[((y * w + x) * 4) as usize..][..4];
                p[0] = (60 + cell * 50 + if check { 30 } else { 0 }) as u8;
                p[1] = (120 + if check { 40 } else { 0 }) as u8;
                p[2] = (200 - cell as i32 * 40) as u8;
                p[3] = 255;
            }
        }
        self.write_png(rel, w, h, &px);
    }

    /// A distinct, smoothly varying image per index (photo-like enough that PNG does not shrink it to nothing).
    fn write_noise_texture(&self, rel: &str, index: u32, size: u32) {
        let mut px = vec![0u8; (size * size * 4) as usize];
        let seed = 2166136261u32 ^ index.wrapping_mul(16777619);
        let fi = index as f32;
        for y in 0..size {
            for x in 0..size {
                let mut h = x.wrapping_mul(73856093) ^ y.wrapping_mul(19349663) ^ seed;
                h = (h ^ (h >> 13)).wrapping_mul(1274126177);
                let n = (h >> 28) as i32; // 0..15 grain
                let (fx, fy) = (x as f32 / size as f32, y as f32 / size as f32);
                let channel = |v: f32| ((128.0 + 100.0 * v) as i32 + n).clamp(0, 255) as u8;
                let p = &mut px[((y * size + x) * 4) as usize..][..4];
                p[0] = channel((fx * 9.0 + fi).sin());
                p[1] = channel((fy * 7.0 + fi * 0.7).sin());
                p[2] = channel(((fx + fy) * 5.0 + fi * 1.3).cos());
                p[3] = 255;
            }
        }
        self.write_png(rel, size, size, &px);
    }

    fn write_assets(&mut self) -> Assets {
        for d in ["Materials", "Shaders", "Models", "Sprites", "Tiles"] {
            let _ = std::fs::create_dir_all(self.root.join("Assets").join(d));
        }
        self.write("Assets/Shaders/Glow.shader", GLOW_SHADER);
        {
            let mut g = ShaderGraph::new_graph(false);
            g.target = "Unlit".into();
            g.properties.push(SGProperty {
                name: "_Tint".into(),
                display: "Tint".into(),
                prop_type: PropertyType::Color,
                value: [0.8, 0.3, 0.2, 1.0],
                ..Default::default()
            });
            let master = g.nodes[0].id;
            let tint = g.add_node("Property", 0.0, 0.0);
            g.find_mut(tint).expect("just added").params["property"] = json!("_Tint");
            let noise = g.add_node("Simple Noise", 0.0, 100.0);
            let mul = g.add_node("Multiply", 200.0, 0.0);
            g.connect(tint, 0, mul, 0, &no_subgraphs);
            g.connect(noise, 0, mul, 1, &no_subgraphs);
            g.connect(mul, 0, master, 0, &no_subgraphs);
            self.write("Assets/Shaders/Noise.shadergraph", &dump(&g.to_json(), 2));
        }
        self.write("Assets/Scripts/BenchMover.cs", MOVER_CS);
        self.write("Assets/Scripts/BenchEmpty.cs", EMPTY_CS);
        self.write("Assets/Scripts/BenchStep.cs", STEP_CS);
        self.write("Assets/Scripts/BenchGizmo.cs", GIZMO_CS);
        self.write("Assets/Scripts/BenchLogEveryFrame.cs", LOGGER_CS);
        self.write("Assets/Scripts/BenchEntities.cs", ENTITIES_CS);
        self.write("Assets/Scripts/Editor/BenchGizmoEditor.cs", GIZMO_EDITOR_CS);
        self.write("Assets/Models/Tube.gltf", &build_skinned_gltf());
        self.write_texture("Assets/Sprites/Sheet.png", 64, 16, 4);
        self.write_texture("Assets/Sprites/Character.png", 32, 32, 1);
        for i in 0..TEXTURE_COUNT {
            self.write_noise_texture(&format!("Assets/Textures/Noise{i}.png"), i as u32, TEXTURE_SIZE);
        }
        self.db.refresh();

        // 20 materials: 14 standard (two textured), 2 transparent, 2 custom shader (one with a keyword), 2 shader
        // graph.
        for i in 0..20 {
            let h = i as f32 / 20.0;
            let mut m = Material {
                color: Color::rgba(0.3 + 0.7 * h, 0.8 - 0.5 * h, 0.4 + 0.3 * (h * 6.0).sin(), 1.0),
                roughness: 0.2 + 0.6 * h,
                ..Default::default()
            };
            if i == 3 || i == 9 {
                m.albedo_map = "builtin:Checker".into();
            }
            if i == 14 || i == 15 {
                m.blend_mode = 2;
                m.color.a = 0.5;
            }
            if i == 16 || i == 17 {
                m.shader = self.reference("Assets/Shaders/Glow.shader");
                m.shader_properties = json!({"_Boost": 1.0 + i as f64 * 0.1});
                if i == 17 {
                    m.keywords.push("GLOW_ON".into());
                }
            }
            if i == 18 || i == 19 {
                m.shader = self.reference("Assets/Shaders/Noise.shadergraph");
            }
            self.write(&format!("Assets/Materials/Bench{i}.mat"), &dump(&m.to_json(), 2));
        }
        // Tiles: four cells of the sprite sheet.
        for i in 0..4 {
            let t = TileAsset {
                sprite: self.reference("Assets/Sprites/Sheet.png"),
                columns: 4,
                rows: 1,
                frames: vec![i],
                collider: TileCollider::None as i32,
                ..Default::default()
            };
            self.write(&format!("Assets/Tiles/T{i}.tile"), &dump(&t.to_json(), 2));
        }
        for i in 0..TEXTURE_COUNT {
            let m =
                Material { albedo_map: self.reference(&format!("Assets/Textures/Noise{i}.png")), ..Default::default() };
            self.write(&format!("Assets/Materials/Tex{i}.mat"), &dump(&m.to_json(), 2));
        }
        {
            // Bob: transform curves, a non-transform property (AudioSource.volume) and one event per second.
            let mut clip = AnimationClip { name: "Bob".into(), ..Default::default() };
            let curve = |keys: &[(f32, f32)]| {
                let mut c = AnimationCurve::default();
                for &(t, v) in keys {
                    c.set_key(t, v, KeyMode::Smooth, 1e-4);
                }
                c
            };
            clip.get_or_add("", "Transform", "localPosition.y").curve = curve(&[(0.0, 0.0), (0.5, 1.5), (1.0, 0.0)]);
            clip.get_or_add("", "Transform", "localEulerAngles.y").curve = curve(&[(0.0, 0.0), (1.0, 360.0)]);
            clip.get_or_add("", "Transform", "localScale.x").curve = curve(&[(0.0, 1.0), (0.5, 1.3), (1.0, 1.0)]);
            clip.get_or_add("", "Transform", "localScale.z").curve = curve(&[(0.0, 1.0), (0.5, 0.7), (1.0, 1.0)]);
            clip.get_or_add("", "AudioSource", "volume").curve = curve(&[(0.0, 0.2), (0.5, 1.0), (1.0, 0.2)]);
            clip.events.push(AnimationEvent {
                time: 0.5,
                function: "OnStep".into(),
                float_parameter: 1.0,
                ..Default::default()
            });
            clip.recalculate_length();
            self.write("Assets/Animation/Bob.anim", &dump(&clip.to_json(), 2));
        }
        self.db.refresh();
        {
            let state = AnimState {
                name: "Bob".into(),
                clip: self.reference("Assets/Animation/Bob.anim"),
                ..Default::default()
            };
            let ctrl = AnimatorController {
                name: "Bob".into(),
                states: vec![state],
                default_state: "Bob".into(),
                ..Default::default()
            };
            self.write("Assets/Animation/Bob.controller", &dump(&ctrl.to_json(), 2));
        }
        self.db.refresh();
        Assets {
            materials: (0..20).map(|i| self.reference(&format!("Assets/Materials/Bench{i}.mat"))).collect(),
            skinned_model: self.reference("Assets/Models/Tube.gltf"),
            tiles: (0..4).map(|i| self.reference(&format!("Assets/Tiles/T{i}.tile"))).collect(),
            sprite: self.reference("Assets/Sprites/Character.png"),
            textured_materials: (0..TEXTURE_COUNT)
                .map(|i| self.reference(&format!("Assets/Materials/Tex{i}.mat")))
                .collect(),
            bob_controller: self.reference("Assets/Animation/Bob.controller"),
        }
    }
}

/// A tube skinned to a chain of 16 bones that waves back and forth (rigid skinning, one ring per bone).
fn build_skinned_gltf() -> String {
    const JOINTS: usize = 16;
    const RING: usize = 8;
    const SEG: f32 = 0.25;
    const RADIUS: f32 = 0.15;
    let rings = JOINTS + 1;
    let verts = rings * RING;
    let mut buf: Vec<u8> = Vec::new();
    let mut views: Vec<(usize, usize)> = Vec::new();
    fn put_f(buf: &mut Vec<u8>, f: f32) {
        buf.extend_from_slice(&f.to_le_bytes());
    }
    fn begin(buf: &mut Vec<u8>) -> usize {
        while !buf.len().is_multiple_of(4) {
            buf.push(0);
        }
        buf.len()
    }
    let ring_angle = |k: usize| k as f32 / RING as f32 * 2.0 * PI;

    let o = begin(&mut buf); // 0 positions
    for r in 0..rings {
        for k in 0..RING {
            let a = ring_angle(k);
            put_f(&mut buf, a.cos() * RADIUS);
            put_f(&mut buf, r as f32 * SEG);
            put_f(&mut buf, a.sin() * RADIUS);
        }
    }
    views.push((o, buf.len() - o));
    let o = begin(&mut buf); // 1 normals
    for _ in 0..rings {
        for k in 0..RING {
            let a = ring_angle(k);
            put_f(&mut buf, a.cos());
            put_f(&mut buf, 0.0);
            put_f(&mut buf, a.sin());
        }
    }
    views.push((o, buf.len() - o));
    let o = begin(&mut buf); // 2 indices
    let mut index_count = 0;
    for r in 0..JOINTS {
        for k in 0..RING {
            let a = (r * RING + k) as u16;
            let b = (r * RING + (k + 1) % RING) as u16;
            let (c, d) = (a + RING as u16, b + RING as u16);
            for i in [a, c, b, b, c, d] {
                buf.extend_from_slice(&i.to_le_bytes());
            }
            index_count += 6;
        }
    }
    views.push((o, buf.len() - o));
    let o = begin(&mut buf); // 3 joints
    for r in 0..rings {
        for _ in 0..RING {
            buf.extend_from_slice(&[r.min(JOINTS - 1) as u8, 0, 0, 0]);
        }
    }
    views.push((o, buf.len() - o));
    let o = begin(&mut buf); // 4 weights
    for _ in 0..verts {
        for f in [1.0, 0.0, 0.0, 0.0] {
            put_f(&mut buf, f);
        }
    }
    views.push((o, buf.len() - o));
    let o = begin(&mut buf); // 5 inverse bind matrices (column-major translate(0, -j*seg, 0))
    for j in 0..JOINTS {
        let m = [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, -(j as f32) * SEG, 0.0, 1.0];
        for f in m {
            put_f(&mut buf, f);
        }
    }
    views.push((o, buf.len() - o));
    let o = begin(&mut buf); // 6 times
    for f in [0.0, 1.0, 2.0] {
        put_f(&mut buf, f);
    }
    views.push((o, buf.len() - o));
    let o = begin(&mut buf); // 7 rotations about Z: 0, +12 deg, 0... wave
    let (s, c) = ((6.0 * DEG2RAD).sin(), (6.0 * DEG2RAD).cos());
    for z in [-s, s, -s] {
        for f in [0.0, 0.0, z, c] {
            put_f(&mut buf, f);
        }
    }
    views.push((o, buf.len() - o));

    fn acc(view: usize, comp: i32, count: usize, ty: &str) -> Json {
        json!({"bufferView": view, "componentType": comp, "count": count, "type": ty})
    }
    let mut pos_acc = acc(0, 5126, verts, "VEC3");
    pos_acc["min"] = json!([-RADIUS, 0, -RADIUS]);
    pos_acc["max"] = json!([RADIUS, JOINTS as f32 * SEG, RADIUS]);
    let mut nodes = vec![json!({"name": "Armature", "children": [1, JOINTS + 1]})];
    for b in 0..JOINTS {
        let mut n = json!({"name": format!("Bone{b}")});
        if b > 0 {
            n["translation"] = json!([0, SEG, 0]);
        }
        if b + 1 < JOINTS {
            n["children"] = json!([b + 2]);
        }
        nodes.push(n);
    }
    nodes.push(json!({"name": "Body", "mesh": 0, "skin": 0}));
    let channels: Vec<Json> =
        (1..JOINTS).map(|b| json!({"sampler": 0, "target": {"node": 1 + b, "path": "rotation"}})).collect();
    let uri = format!("data:application/octet-stream;base64,{}", base64::encode(&buf));
    let buffer_views: Vec<Json> =
        views.iter().map(|&(off, len)| json!({"buffer": 0, "byteOffset": off, "byteLength": len})).collect();
    let j = json!({
        "asset": {"version": "2.0"},
        "buffers": [{"byteLength": buf.len(), "uri": uri}],
        "bufferViews": buffer_views,
        "accessors": [pos_acc, acc(1, 5126, verts, "VEC3"), acc(2, 5123, index_count, "SCALAR"),
                      acc(3, 5121, verts, "VEC4"), acc(4, 5126, verts, "VEC4"), acc(5, 5126, JOINTS, "MAT4"),
                      acc(6, 5126, 3, "SCALAR"), acc(7, 5126, 3, "VEC4")],
        "materials": [{"name": "Skin", "pbrMetallicRoughness": {"baseColorFactor": [0.9, 0.6, 0.4, 1]}}],
        "meshes": [{"name": "Tube", "primitives": [{
            "attributes": {"POSITION": 0, "NORMAL": 1, "JOINTS_0": 3, "WEIGHTS_0": 4},
            "indices": 2, "material": 0}]}],
        "skins": [{"joints": (1..=JOINTS).collect::<Vec<_>>(), "inverseBindMatrices": 5}],
        "nodes": nodes,
        "scenes": [{"nodes": [0]}],
        "scene": 0,
        "animations": [{"name": "Wave",
            "samplers": [{"input": 6, "output": 7, "interpolation": "LINEAR"}],
            "channels": channels}],
    });
    j.to_string()
}

// ---- scene helpers --------------------------------------------------------------------------------------------

fn add_camera(s: &mut Scene, pos: Vec3, target: Vec3, camera: Camera) {
    let go = s.create("Main Camera", None);
    s.get_mut(go).expect("just created").tag = "MainCamera".into();
    let d = (target - pos).normalize();
    let yaw = d.x.atan2(d.z) * RAD2DEG;
    let pitch = -d.y.clamp(-1.0, 1.0).asin() * RAD2DEG;
    let mut t = s.transform_mut(go);
    t.local_position = pos;
    t.local_rotation = Quat::euler(Vec3::new(pitch, yaw, 0.0));
    drop(t);
    s.add(go, camera);
    s.add_component(go, "AudioListener");
}

fn perspective() -> Camera {
    Camera { far_clip: 500.0, ..Default::default() }
}

/// An orthographic camera without a skybox (2D scenes).
fn orthographic(size: f32) -> Camera {
    Camera { orthographic: true, ortho_size: size, clear_flags: CameraClear::SolidColor as i32, ..perspective() }
}

fn add_sun(s: &mut Scene, shadows: bool) {
    let go = s.create("Directional Light", None);
    s.transform_mut(go).local_rotation = Quat::euler(Vec3::new(50.0, -30.0, 0.0));
    s.add(go, Light { light_type: LightType::Directional as i32, shadows, ..Default::default() });
}

/// A MeshRenderer; an empty `material` keeps the default one.
fn mesh_renderer(s: &mut Scene, go: ObjectId, mesh: &str, material: &str) {
    let mut mr = MeshRenderer { mesh: mesh.into(), ..Default::default() };
    if !material.is_empty() {
        mr.material = material.into();
    }
    s.add(go, mr);
}

fn script(s: &mut Scene, go: ObjectId, ty: &str) {
    s.add(go, ScriptComponent { script_type: ty.into(), ..Default::default() });
}

// ---- scenes ---------------------------------------------------------------------------------------------------

fn scene_meshes(g: &Gen, a: &Assets) {
    let mut s = Scene::new();
    add_camera(&mut s, Vec3::new(0.0, 30.0, -70.0), Vec3::new(0.0, 0.0, 20.0), perspective());
    add_sun(&mut s, true);
    let mut n = 0;
    for z in 0..50 {
        for x in 0..100 {
            let go = s.create(&format!("Mesh{n}"), None);
            let mut t = s.transform_mut(go);
            t.local_position =
                Vec3::new((x - 50) as f32 * 2.0, 0.5 + ((x * 7 + z * 3) % 5) as f32 * 0.3, z as f32 * 2.0);
            t.local_rotation = Quat::euler(Vec3::new(0.0, ((x * 37 + z * 11) % 360) as f32, 0.0));
            drop(t);
            mesh_renderer(
                &mut s,
                go,
                PRIMITIVES[((x + z) % 4) as usize],
                &a.materials[((x * 3 + z * 7) % 20) as usize],
            );
            n += 1;
        }
    }
    let ground = s.create("Ground", None);
    let mut t = s.transform_mut(ground);
    t.local_position = Vec3::new(0.0, 0.0, 50.0);
    t.local_scale = Vec3::new(22.0, 1.0, 12.0);
    drop(t);
    mesh_renderer(&mut s, ground, "builtin:Plane", "");
    for i in 0..8 {
        let go = s.create(&format!("Point Light {i}"), None);
        s.transform_mut(go).local_position =
            Vec3::new(((i % 4) as f32 - 1.5) * 25.0, 4.0, 15.0 + (i / 4) as f32 * 40.0);
        let pick = |bit: i32, on: f32, off: f32| if i & bit != 0 { on } else { off };
        s.add(
            go,
            Light {
                light_type: LightType::Point as i32,
                range: 18.0,
                intensity: 2.0,
                color: Color::rgba(pick(1, 1.0, 0.6), pick(2, 1.0, 0.7), pick(4, 1.0, 0.6), 1.0),
                shadows: true,
                ..Default::default()
            },
        );
    }
    g.save_scene(&mut s, "Meshes5k");
}

fn scene_scripts(g: &Gen) {
    let mut s = Scene::new();
    add_camera(&mut s, Vec3::new(0.0, 25.0, -60.0), Vec3::new(0.0, 0.0, 10.0), perspective());
    add_sun(&mut s, false);
    for i in 0..2000 {
        let mover = i < 1000;
        let go = s.create(&format!("{}{i}", if mover { "Mover" } else { "Idle" }), None);
        let k = i % 1000;
        s.transform_mut(go).local_position =
            Vec3::new((k % 40 - 20) as f32 * 1.5, if mover { 1.0 } else { -2.0 }, (k / 40) as f32 * 1.5);
        if mover {
            mesh_renderer(&mut s, go, "builtin:Cube", "");
        }
        script(&mut s, go, if mover { "BenchMover" } else { "BenchEmpty" });
    }
    g.save_scene(&mut s, "Scripts2k");
}

fn scene_skinned(g: &mut Gen, a: &Assets) {
    let mut s = Scene::new();
    add_camera(&mut s, Vec3::new(0.0, 6.0, -22.0), Vec3::new(0.0, 2.0, 0.0), perspective());
    add_sun(&mut s, true);
    for i in 0..50 {
        let Some(root) = zengine_anim::instantiate_model(&mut g.db, &mut s, &a.skinned_model, None) else {
            println!("  skinned model failed to instantiate");
            return;
        };
        s.get_mut(root).expect("just created").name = format!("Tube{i}");
        s.transform_mut(root).local_position = Vec3::new(((i % 10) as f32 - 4.5) * 2.0, 0.0, (i / 10) as f32 * 2.0);
    }
    let ground = s.create("Ground", None);
    s.transform_mut(ground).local_scale = Vec3::new(4.0, 1.0, 4.0);
    mesh_renderer(&mut s, ground, "builtin:Plane", "");
    g.save_scene(&mut s, "Skinned50");
}

fn scene_physics(g: &Gen) {
    let mut s = Scene::new();
    add_camera(&mut s, Vec3::new(0.0, 18.0, -35.0), Vec3::new(0.0, 4.0, 0.0), perspective());
    add_sun(&mut s, true);
    let ground = s.create("Ground", None);
    let mut t = s.transform_mut(ground);
    t.local_position = Vec3::new(0.0, -0.5, 0.0);
    t.local_scale = Vec3::new(60.0, 1.0, 60.0);
    drop(t);
    mesh_renderer(&mut s, ground, "builtin:Cube", "");
    add_primitive_collider(&mut s, ground, "Cube");
    for i in 0..500 {
        let go = s.create(&format!("Body{i}"), None);
        let mut t = s.transform_mut(go);
        t.local_position = Vec3::new(
            ((i % 10) as f32 - 4.5) * 1.6,
            2.0 + (i / 100) as f32 * 2.5,
            (((i / 10) % 10) as f32 - 4.5) * 1.6,
        );
        t.local_rotation = Quat::euler(Vec3::new((i * 13 % 40) as f32, (i * 29 % 360) as f32, 0.0));
        drop(t);
        let sphere = i % 3 == 0;
        mesh_renderer(&mut s, go, if sphere { "builtin:Sphere" } else { "builtin:Cube" }, "");
        add_primitive_collider(&mut s, go, if sphere { "Sphere" } else { "Cube" });
        s.add_component(go, "Rigidbody");
    }
    g.save_scene(&mut s, "Physics500");
}

fn scene_two_d(g: &Gen, a: &Assets) {
    let mut s = Scene::new();
    add_camera(&mut s, Vec3::new(0.0, 0.0, -10.0), Vec3::ZERO, orthographic(20.0));
    let grid = s.create("Grid", None);
    s.add_component(grid, "Grid");
    let layer = s.create("Ground", Some(grid));
    s.transform_mut(layer).local_position = Vec3::new(-128.0, -128.0, 0.0);
    let mut tm = Tilemap::default();
    for y in 0..256 {
        for x in 0..256 {
            tm.set_tile(x, y, &a.tiles[(((x / 3) + (y / 5)) % 4) as usize], 0);
        }
    }
    s.add(layer, tm);
    s.add(layer, TilemapRenderer { sorting_layer: "Background".into(), ..Default::default() });
    let layers = ["Background", "Default", "Characters", "FX"];
    for i in 0..2000 {
        let go = s.create(&format!("Sprite{i}"), None);
        s.transform_mut(go).local_position = Vec3::new((i % 50 - 25) as f32 * 1.4, (i / 50 - 20) as f32, 0.0);
        s.add(
            go,
            SpriteRenderer {
                sprite: a.sprite.clone(),
                pixels_per_unit: 32.0,
                sorting_layer: layers[(i % 4) as usize].into(),
                sorting_order: i % 7,
                ..Default::default()
            },
        );
    }
    for i in 0..10 {
        let go = s.create(&format!("Particles{i}"), None);
        let mut t = s.transform_mut(go);
        t.local_position = Vec3::new((i as f32 - 4.5) * 7.0, -10.0, 0.0);
        t.local_rotation = Quat::euler(Vec3::new(-90.0, 0.0, 0.0));
        drop(t);
        s.add(go, ParticleSystem { rate: 300.0, max_particles: 1000, ..Default::default() });
    }
    g.save_scene(&mut s, "TwoD");
}

fn scene_ui(g: &Gen) {
    let mut s = Scene::new();
    add_camera(&mut s, Vec3::new(0.0, 1.0, -10.0), Vec3::new(0.0, 1.0, 0.0), perspective());
    add_sun(&mut s, false);
    let canvas = s.create("Canvas", None);
    s.get_mut(canvas).expect("just created").layer = 5;
    s.add(canvas, Canvas { scale_mode: CanvasScaleMode::ScaleWithScreenSize as i32, ..Default::default() });
    s.add(
        canvas,
        RectTransform { anchor_min: Vec2::new(0.0, 0.0), anchor_max: Vec2::new(1.0, 1.0), ..Default::default() },
    );
    for i in 0..500 {
        let (col, row) = (i % 25, i / 25);
        let go = s.create(&format!("Element{i}"), Some(canvas));
        s.get_mut(go).expect("just created").layer = 5;
        s.add(
            go,
            RectTransform {
                anchor_min: Vec2::new(0.0, 1.0),
                anchor_max: Vec2::new(0.0, 1.0),
                pivot: Vec2::new(0.0, 1.0),
                anchored_position: Vec2::new(10.0 + col as f32 * 76.0, -10.0 - row as f32 * 52.0),
                size_delta: Vec2::new(70.0, 46.0),
                ..Default::default()
            },
        );
        match i % 4 {
            0 => {
                s.add(go, UIImage { color: Color::rgba(0.2, 0.4, 0.8, 0.9), ..Default::default() });
            }
            1 => {
                s.add(go, UIText { text: format!("Label {i}"), font_size: 16.0, ..Default::default() });
            }
            2 => {
                s.add_component(go, "UIImage");
                s.add_component(go, "UIButton");
            }
            _ => {
                s.add_component(go, "UISlider");
            }
        }
    }
    g.save_scene(&mut s, "UIHeavy");
}

fn scene_big_world(g: &Gen, a: &Assets) {
    let mut s = Scene::new();
    let camera = Camera { far_clip: 1500.0, ..perspective() };
    add_camera(&mut s, Vec3::new(0.0, 25.0, -1000.0), Vec3::new(0.0, 0.0, -600.0), camera);
    add_sun(&mut s, true);
    // 4 meshes x 8 standard materials; a jittered 200 x 100 grid over 2 km x 2 km.
    for i in 0..20000u32 {
        let (gx, gz) = (i % 200, i / 200);
        let h = i.wrapping_mul(2654435761);
        let jx = ((h >> 8) & 255) as f32 / 255.0 - 0.5;
        let jz = ((h >> 16) & 255) as f32 / 255.0 - 0.5;
        let scale = 2.0 + ((h >> 24) & 7) as f32;
        let go = s.create(&format!("Prop{i}"), None);
        s.get_mut(go).expect("just created").static_flags = static_flags::ALL;
        let mut t = s.transform_mut(go);
        t.local_position = Vec3::new((gx as f32 - 100.0 + jx) * 10.0, scale * 0.5, (gz as f32 - 50.0 + jz) * 20.0);
        t.local_rotation = Quat::euler(Vec3::new(0.0, (h % 360) as f32, 0.0));
        t.local_scale = Vec3::new(scale, scale, scale);
        drop(t);
        mesh_renderer(&mut s, go, PRIMITIVES[(i % 4) as usize], &a.materials[((i / 4) % 8) as usize]);
    }
    let ground = s.create("Ground", None);
    s.get_mut(ground).expect("just created").static_flags = static_flags::ALL;
    s.transform_mut(ground).local_scale = Vec3::new(220.0, 1.0, 220.0);
    mesh_renderer(&mut s, ground, "builtin:Plane", "");
    g.save_scene(&mut s, "BigWorld");
}

/// Distinct meshes of Kinds300 (backlog G-3: shadow passes that switch meshes a lot).
const KINDS: u32 = 300;

/// A rock as OBJ text: a UV sphere of `seed`'s own segment counts with its radius pushed in and out by a hash, so
/// that every seed is a mesh of its own (52-342 vertices).
fn rock_obj(seed: u32) -> String {
    let hash = |a: u32, b: u32| {
        let h = (a.wrapping_mul(73856093) ^ b.wrapping_mul(19349663) ^ seed.wrapping_mul(83492791))
            .wrapping_mul(2654435761);
        (h >> 8) as f32 / (1u32 << 24) as f32
    };
    let (around, rings) = (6 + seed % 13, 4 + (seed / 13) % 9);
    let mut obj = String::new();
    let mut ring_points = Vec::new();
    for r in 0..=rings {
        let phi = PI * r as f32 / rings as f32;
        for a in 0..=around {
            // The seam column repeats the first: the same radius, its own UV.
            let theta = 2.0 * PI * (a % around) as f32 / around as f32;
            let k = if r == 0 || r == rings { 0 } else { a % around };
            let radius = 0.35 + 0.25 * hash(r, k);
            let n = Vec3::new(phi.sin() * theta.cos(), phi.cos(), phi.sin() * theta.sin());
            ring_points.push((n * radius, n, a as f32 / around as f32, r as f32 / rings as f32));
        }
    }
    for (p, n, u, v) in &ring_points {
        obj += &format!("v {} {} {}\nvn {} {} {}\nvt {u} {v}\n", p.x, p.y + 0.5, p.z, n.x, n.y, n.z);
    }
    let at = |r: u32, a: u32| r * (around + 1) + a + 1;
    for r in 0..rings {
        for a in 0..around {
            let (i0, i1, i2, i3) = (at(r, a), at(r, a + 1), at(r + 1, a + 1), at(r + 1, a));
            obj += &format!(
                "f {i0}/{i0}/{i0} {i1}/{i1}/{i1} {i2}/{i2}/{i2}\nf {i0}/{i0}/{i0} {i2}/{i2}/{i2} {i3}/{i3}/{i3}\n"
            );
        }
    }
    obj
}

/// 3000 renderers of 300 distinct meshes (ten each) and 8 standard materials, lit like Meshes5k: a directional and 8
/// point lights with shadows.
fn scene_kinds(g: &mut Gen, a: &Assets) {
    let _ = std::fs::create_dir_all(g.root.join("Assets/Models/Rocks"));
    for k in 0..KINDS {
        g.write(&format!("Assets/Models/Rocks/Rock{k}.obj"), &rock_obj(k));
    }
    g.db.refresh();
    let rocks: Vec<String> = (0..KINDS).map(|k| g.reference(&format!("Assets/Models/Rocks/Rock{k}.obj"))).collect();
    if rocks.iter().any(String::is_empty) {
        println!("  rock import failed");
        return;
    }
    let mut s = Scene::new();
    add_camera(&mut s, Vec3::new(0.0, 30.0, -70.0), Vec3::new(0.0, 0.0, 20.0), perspective());
    add_sun(&mut s, true);
    for i in 0..KINDS * 10 {
        let (x, z) = (i % 60, i / 60);
        let h = i.wrapping_mul(2654435761);
        let go = s.create(&format!("Rock{i}"), None);
        let mut t = s.transform_mut(go);
        t.local_position = Vec3::new((x as f32 - 30.0) * 3.0, 0.0, z as f32 * 2.0);
        t.local_rotation = Quat::euler(Vec3::new(0.0, (h % 360) as f32, 0.0));
        let size = 1.0 + ((h >> 12) & 3) as f32 * 0.4;
        t.local_scale = Vec3::new(size, size, size);
        drop(t);
        // Neighbours of one row are different meshes: mesh i * 7 mod 300 walks all of them in steps of seven.
        mesh_renderer(&mut s, go, &rocks[(i * 7 % KINDS) as usize], &a.materials[(i % 8) as usize]);
    }
    let ground = s.create("Ground", None);
    let mut t = s.transform_mut(ground);
    t.local_position = Vec3::new(0.0, 0.0, 50.0);
    t.local_scale = Vec3::new(20.0, 1.0, 12.0);
    drop(t);
    mesh_renderer(&mut s, ground, "builtin:Plane", "");
    for i in 0..8 {
        let go = s.create(&format!("Point Light {i}"), None);
        s.transform_mut(go).local_position =
            Vec3::new(((i % 4) as f32 - 1.5) * 25.0, 4.0, 15.0 + (i / 4) as f32 * 40.0);
        s.add(
            go,
            Light {
                light_type: LightType::Point as i32,
                range: 18.0,
                intensity: 2.0,
                shadows: true,
                ..Default::default()
            },
        );
    }
    g.save_scene(&mut s, "Kinds300");
}

/// 3000 renderers sharing 10 rock meshes across 300 distinct textured built-in materials (backlog G-3: bindless
/// material table + multi-draw across materials).
fn scene_mats(g: &mut Gen) {
    let _ = std::fs::create_dir_all(g.root.join("Assets/Textures/Mats"));
    let _ = std::fs::create_dir_all(g.root.join("Assets/Materials/Mats"));
    for i in 0..KINDS {
        g.write_noise_texture(&format!("Assets/Textures/Mats/Mat{i}.png"), i + 1000, 32);
    }
    g.db.refresh();
    for i in 0..KINDS {
        let h = i as f32 / KINDS as f32;
        let m = Material {
            color: Color::rgba(0.3 + 0.7 * h, 0.8 - 0.5 * h, 0.4 + 0.3 * (h * 12.0).sin(), 1.0),
            roughness: 0.2 + 0.6 * ((i * 7) % 11) as f32 / 10.0,
            metallic: if i % 5 == 0 { 0.8 } else { 0.1 },
            albedo_map: g.reference(&format!("Assets/Textures/Mats/Mat{i}.png")),
            ..Default::default()
        };
        g.write(&format!("Assets/Materials/Mats/Mat{i}.mat"), &dump(&m.to_json(), 2));
    }
    g.db.refresh();
    let rocks: Vec<String> = (0..10).map(|k| g.reference(&format!("Assets/Models/Rocks/Rock{k}.obj"))).collect();
    let mats: Vec<String> = (0..KINDS).map(|i| g.reference(&format!("Assets/Materials/Mats/Mat{i}.mat"))).collect();
    if rocks.iter().any(String::is_empty) || mats.iter().any(String::is_empty) {
        println!("  Mats300 asset import failed");
        return;
    }
    let mut s = Scene::new();
    add_camera(&mut s, Vec3::new(0.0, 30.0, -70.0), Vec3::new(0.0, 0.0, 20.0), perspective());
    add_sun(&mut s, true);
    for i in 0..KINDS * 10 {
        let (x, z) = (i % 60, i / 60);
        let h = i.wrapping_mul(2654435761);
        let go = s.create(&format!("MatRock{i}"), None);
        let mut t = s.transform_mut(go);
        t.local_position = Vec3::new((x as f32 - 30.0) * 3.0, 0.0, z as f32 * 2.0);
        t.local_rotation = Quat::euler(Vec3::new(0.0, (h % 360) as f32, 0.0));
        let size = 1.0 + ((h >> 12) & 3) as f32 * 0.4;
        t.local_scale = Vec3::new(size, size, size);
        drop(t);
        mesh_renderer(&mut s, go, &rocks[(i % 10) as usize], &mats[((i * 7) % KINDS) as usize]);
    }
    let ground = s.create("Ground", None);
    let mut t = s.transform_mut(ground);
    t.local_position = Vec3::new(0.0, 0.0, 50.0);
    t.local_scale = Vec3::new(20.0, 1.0, 12.0);
    drop(t);
    mesh_renderer(&mut s, ground, "builtin:Plane", "");
    g.save_scene(&mut s, "Mats300");
}

fn scene_entities(g: &Gen) {
    for (name, spawner) in [
        ("Entities100k", "BenchEntities"),
        ("Entities100kFew", "BenchEntitiesFew"),
        ("Entities100kAll", "BenchEntitiesAll"),
    ] {
        let mut s = Scene::new();
        add_camera(&mut s, Vec3::new(0.0, 60.0, -60.0), Vec3::new(0.0, 0.0, 120.0), perspective());
        add_sun(&mut s, true);
        let go = s.create("Spawner", None);
        script(&mut s, go, spawner);
        g.save_scene(&mut s, name);
    }
}

fn scene_textures(g: &Gen, a: &Assets) {
    let mut s = Scene::new();
    add_camera(&mut s, Vec3::new(0.0, 14.0, -26.0), Vec3::new(0.0, 0.0, 4.0), perspective());
    add_sun(&mut s, false);
    for (i, material) in a.textured_materials.iter().enumerate() {
        let go = s.create(&format!("Textured{i}"), None);
        s.transform_mut(go).local_position = Vec3::new(((i % 10) as f32 - 4.5) * 2.4, 0.5, (i / 10) as f32 * 2.4 - 6.0);
        mesh_renderer(&mut s, go, "builtin:Cube", material);
    }
    g.save_scene(&mut s, "Textures100");
}

fn scene_anim(g: &Gen, a: &Assets) {
    let mut s = Scene::new();
    add_camera(&mut s, Vec3::new(0.0, 20.0, -40.0), Vec3::new(0.0, 0.0, 10.0), perspective());
    add_sun(&mut s, false);
    for i in 0..200 {
        let go = s.create(&format!("Bob{i}"), None);
        s.transform_mut(go).local_position = Vec3::new(((i % 20) as f32 - 9.5) * 2.0, 0.0, (i / 20) as f32 * 2.0);
        mesh_renderer(&mut s, go, "builtin:Cube", "");
        s.add_component(go, "AudioSource");
        script(&mut s, go, "BenchStep");
        s.add(
            go,
            Animator { controller: a.bob_controller.clone(), speed: 0.8 + (i % 5) as f32 * 0.1, ..Default::default() },
        );
    }
    g.save_scene(&mut s, "Anim200");
}

fn scene_physics_2d(g: &Gen, a: &Assets) {
    let mut s = Scene::new();
    add_camera(&mut s, Vec3::new(0.0, 10.0, -10.0), Vec3::new(0.0, 10.0, 0.0), orthographic(14.0));
    let ground = s.create("Ground", None);
    s.transform_mut(ground).local_position = Vec3::new(0.0, -1.0, 0.0);
    s.add(ground, BoxCollider2D { size: Vec2::new(60.0, 1.0), ..Default::default() });
    for i in 0..500 {
        let go = s.create(&format!("Body{i}"), None);
        s.transform_mut(go).local_position =
            Vec3::new((i % 25 - 12) as f32 * 1.1 + (i / 25 % 2) as f32 * 0.5, 2.0 + (i / 25) as f32 * 1.2, 0.0);
        s.add(go, SpriteRenderer { sprite: a.sprite.clone(), pixels_per_unit: 32.0, ..Default::default() });
        s.add_component(go, "Rigidbody2D");
        s.add_component(go, if i % 3 == 0 { "CircleCollider2D" } else { "BoxCollider2D" });
    }
    g.save_scene(&mut s, "Physics2D500");
}

fn scene_editor_scripts(g: &Gen) {
    let mut s = Scene::new();
    add_camera(&mut s, Vec3::new(0.0, 20.0, -40.0), Vec3::new(0.0, 0.0, 10.0), perspective());
    add_sun(&mut s, false);
    for i in 0..300 {
        let go = s.create(&format!("Gizmo{i}"), None);
        s.transform_mut(go).local_position = Vec3::new(((i % 20) as f32 - 9.5) * 2.0, 0.5, (i / 20) as f32 * 2.0);
        mesh_renderer(&mut s, go, "builtin:Sphere", "");
        let fields = json!({"size": 1.0 + (i % 3) as f64 * 0.25});
        s.add(go, ScriptComponent { script_type: "BenchGizmo".into(), fields, ..Default::default() });
    }
    let logger = s.create("Logger", None);
    script(&mut s, logger, "BenchLogEveryFrame");
    g.save_scene(&mut s, "EditorScripts");
}

fn generate(root: &Path) -> Result<(), String> {
    if root.exists() {
        let _ = std::fs::remove_dir_all(root);
    }
    if !create_project_on_disk(root, "ZEngineBench") {
        return Err(format!("could not create the project at {}", root.display()));
    }
    register_builtin_components();
    let mut g = Gen { root: root.to_path_buf(), db: AssetDatabase::new() };
    g.db.set_project_root(root);
    zengine_anim::install(&mut g.db);
    println!("Generating benchmark project in {}", root.display());
    let a = g.write_assets();
    if a.skinned_model.is_empty() || a.materials.iter().any(String::is_empty) {
        return Err("asset import failed".into());
    }

    scene_meshes(&g, &a);
    scene_scripts(&g);
    scene_skinned(&mut g, &a);
    scene_physics(&g);
    scene_two_d(&g, &a);
    scene_ui(&g);
    scene_big_world(&g, &a);
    scene_kinds(&mut g, &a);
    scene_mats(&mut g);
    scene_textures(&g, &a);
    scene_anim(&g, &a);
    scene_physics_2d(&g, &a);
    scene_editor_scripts(&g);
    scene_entities(&g);

    // Project settings: sorting layers for the 2D scene, every scene in the build.
    let settings = root.join("ProjectSettings").join("ProjectSettings.json");
    let text = files::read_text_file(&settings).map_err(|e| format!("{}: {e}", settings.display()))?;
    let mut ps = ProjectSettings::from_json(&serde_json::from_str(&text).map_err(|e| e.to_string())?);
    ps.product_name = "ZEngineBench".into();
    ps.sorting_layers = ["Background", "Characters", "FX"].map(String::from).to_vec();
    ps.start_scene = "Assets/Scenes/Meshes5k.scene".into();
    ps.build_scenes = [
        "Meshes5k",
        "Scripts2k",
        "Skinned50",
        "Physics500",
        "TwoD",
        "UIHeavy",
        "BigWorld",
        "Kinds300",
        "Mats300",
        "Textures100",
        "Anim200",
        "Physics2D500",
        "Entities100k",
        "Entities100kFew",
        "Entities100kAll",
    ]
    .iter()
    .map(|s| BuildScene { path: format!("Assets/Scenes/{s}.scene"), enabled: true })
    .collect();
    g.write("ProjectSettings/ProjectSettings.json", &(dump(&ps.to_json(), 2) + "\n"));
    g.db.refresh();
    println!("done");
    Ok(())
}

fn main() -> ExitCode {
    let Some(dir) = std::env::args_os().nth(1) else {
        println!("usage: zengine-bench-gen <projectDir>");
        return ExitCode::from(2);
    };
    let root = std::path::absolute(&dir).unwrap_or_else(|_| PathBuf::from(&dir));
    match generate(&root) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            println!("{e}");
            ExitCode::FAILURE
        }
    }
}
