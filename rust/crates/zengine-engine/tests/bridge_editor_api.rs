//! Editor scripting API in a running engine (split from `bridge_assemblies` so nextest runs both CoreCLR halves in
//! parallel): menus, windows across reloads, custom inspectors and property drawers, gizmos and scene GUI, settings
//! providers, shortcuts, overlays, custom importers/postprocessors, and script templates.

mod common;

use std::path::Path;
use std::time::Duration;

use common::{log_count, managed_dir, write};
use serde_json::json;
use zengine_core::{Json, ObjectId};
use zengine_engine::{Engine, EngineConfig, TestSession, create_project_on_disk};
use zengine_scene::components::ScriptComponent;
use zengine_script::{create_from_template, script_templates};

fn rebuild(e: &Engine) {
    assert!(e.rebuild_scripts(), "{}", e.script_diagnostics());
}

fn call(e: &Engine, j: Json) -> Json {
    e.scripts().call(&j)
}

#[test]
fn editor_api_in_the_engine() {
    let Some(dir) = managed_dir() else { return };
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("editor_api_smoke_project");
    assert!(create_project_on_disk(&root, "EditorApiSmoke"));
    write(
        &root.join("Assets/Scripts/UsesCore.cs"),
        "using ZEngine;\npublic class UsesCore : MonoBehaviour { public int v = 1; }\n",
    );

    let engine = Engine::new();
    let cfg = EngineConfig { project_root: root.clone(), managed_dir: dir, audio: false, ..Default::default() };
    assert!(engine.initialize(cfg));
    rebuild(&engine);

    editor_api(&engine, &root);
    inspectors(&engine, &root);
    gizmos(&engine, &root);
    settings_providers(&engine, &root);
    importers(&engine, &root);
    templates(&engine, &root);

    engine.shutdown();
}

/// Editor API (FR-EXT-01/05, FR-UI-06): menu items, validation, context menus, windows across reloads.
fn editor_api(e: &Engine, root: &Path) {
    write(
        &root.join("Assets/Scripts/Editor/ToolsMenu.cs"),
        r#"using ZEngine;
using ZEngineEditor;
public static class ToolsMenu {
    static int count;
    [MenuItem("Tools/Count %#k", false, 10)] static void Count() { count++; Debug.Log("menu count=" + count); }
    [MenuItem("Tools/Count %#k", true)] static bool CountValid() => count < 2;
    [MenuItem("Tools/Sub/Make Cube")] static void Make() {
        var go = GameObject.CreatePrimitive(PrimitiveType.Cube);
        go.name = "MenuCube";
        Undo.RegisterCreatedObjectUndo(go, "Make Cube");
        Selection.activeGameObject = go;
    }
    [MenuItem("CONTEXT/Light/Dim")] static void Dim(MenuCommand c) => Debug.Log("ctx light=" + (c.context is Light));
    [MenuItem("Tools/Open Window")] static void Open() { var w = EditorWindow.GetWindow<MyWindow>("My Win"); w.counter = 41; }
    public static void Batch() { Debug.Log("batch ran"); EditorApplication.delayCall += () => Debug.Log("delayed ran"); }
    public static void Throws() => throw new System.InvalidOperationException("boom");
}
public class MyWindow : EditorWindow {
    public int counter;
    [SerializeField] string note = "hi";
    static int guiCalls;
    void OnEnable() => Debug.Log("window enabled");
    void OnDisable() => Debug.Log("window disabled");
    void OnGUI() {
        guiCalls++;
        counter = EditorGUILayout.IntField("Counter", counter);
        using (new EditorGUILayout.HorizontalScope()) {
            note = EditorGUILayout.TextField("Note", note);
            if (GUILayout.Button("+")) counter++;
        }
        EditorGUILayout.HelpBox("help", MessageType.Warning);
    }
    public static void Report() {
        var w = GetWindowIfOpen<MyWindow>();
        Debug.Log("window state " + (w == null ? "none" : w.counter + "/" + w.note + "/" + w.titleContent.text + "/gui=" + guiCalls));
    }
}
"#,
    );
    rebuild(e);
    let menus = call(e, json!({"cmd": "editorMenus"}));
    let (mut count, mut sub, mut ctx) = (false, false, false);
    for m in menus.as_array().unwrap() {
        if m["path"] == "Tools/Count" {
            count = m["shortcut"] == "%#k" && m["validate"] == true && m["priority"] == 10;
        }
        if m["path"] == "Tools/Sub/Make Cube" {
            sub = true;
        }
        if m["path"] == "CONTEXT/Light/Dim" {
            ctx = m["command"] == true;
        }
    }
    assert!(count && sub && ctx, "{menus}");
    let invoke = |path: &str, context: ObjectId| {
        let mut c = json!({"cmd": "menuInvoke", "path": path});
        if context != 0 {
            c["context"] = json!(context);
        }
        call(e, c)["ok"] == true
    };
    assert!(invoke("Tools/Count", 0) && invoke("Tools/Count %#k", 0));
    assert!(call(e, json!({"cmd": "menuValidate", "path": "Tools/Count"}))["ok"] != true);
    assert!(!invoke("Tools/Count", 0)); // disabled by the validate function
    assert!(log_count("menu count=2") == 1 && log_count("menu count=3") == 0);
    assert!(invoke("Tools/Sub/Make Cube", 0) && e.scene().borrow().find_by_name("MenuCube").is_some());
    let light = {
        let mut s = e.scene().borrow_mut();
        let lamp = s.create("Lamp", None);
        s.add_component(lamp, "Light").unwrap()
    };
    assert!(invoke("CONTEXT/Light/Dim", light) && log_count("ctx light=True") == 1);
    assert!(!invoke("Tools/Missing", 0));

    // Windows: opened by a menu, drawn (headless GUI returns the values passed in), kept across a code reload.
    assert!(invoke("Tools/Open Window", 0));
    let tick = call(e, json!({"cmd": "editorTick", "selectionChanged": true}));
    let w = &tick["windows"];
    assert!(w.as_array().is_some_and(|a| a.len() == 1) && w[0]["title"] == "My Win" && w[0]["focus"] == true, "{tick}");
    let wid = w[0]["id"].clone();
    for _ in 0..3 {
        call(e, json!({"cmd": "windowGUI", "id": wid, "rect": [10, 20, 300, 200], "focused": true}));
    }
    call(e, json!({"cmd": "executeMethod", "method": "MyWindow.Report"}));
    assert_eq!(log_count("window state 41/hi/My Win/gui=3"), 1);
    let state = call(e, json!({"cmd": "windowState"}));
    assert!(state["windows"].as_array().is_some_and(|a| a.len() == 1));
    assert!(state["windows"][0]["type"] == "MyWindow" && state["windows"][0]["fields"]["counter"] == 41);
    write(
        &root.join("Assets/Scripts/UsesCore.cs"),
        "using ZEngine;\npublic class UsesCore : MonoBehaviour { public int v = 2; }\n",
    );
    rebuild(e);
    assert!(log_count("window disabled") == 1 && log_count("window enabled") == 2);
    call(e, json!({"cmd": "executeMethod", "method": "MyWindow.Report"}));
    assert_eq!(log_count("window state 41/hi/My Win/gui=0"), 1); // fields restored, statics reset by the reload
    let tick = call(e, json!({"cmd": "editorTick"}));
    assert_eq!(tick["windows"].as_array().map(Vec::len), Some(1));
    call(e, json!({"cmd": "windowClose", "id": tick["windows"][0]["id"]}));
    let empty = call(e, json!({"cmd": "editorTick"}));
    assert!(empty["windows"].as_array().is_none_or(|a| a.is_empty()), "{empty}");

    // --execute-method entry points.
    assert_eq!(call(e, json!({"cmd": "executeMethod", "method": "ToolsMenu.Batch"}))["ok"], true);
    call(e, json!({"cmd": "editorTick"}));
    assert!(log_count("batch ran") == 1 && log_count("delayed ran") == 1);
    let bad = call(e, json!({"cmd": "executeMethod", "method": "ToolsMenu.Throws"}));
    assert!(bad["ok"] != true && bad["error"].as_str().unwrap_or("").contains("boom"));
    assert!(call(e, json!({"cmd": "executeMethod", "method": "Nope.Missing"}))["ok"] != true);
}

/// Custom inspectors, SerializedObject, property drawers (FR-EXT-01/03).
fn inspectors(e: &Engine, root: &Path) {
    write(
        &root.join("Assets/Scripts/Mover.cs"),
        r#"using System.Collections.Generic;
using ZEngine;
public enum MoveMode { Walk, Run, Fly }
[System.Serializable] public struct MoveInner { public string label; public float3 offset; }
public class Mover : MonoBehaviour {
    public float speed = 1;
    public List<int> items = new();
    public MoveInner inner;
    public MoveMode mode;
    [HideInInspector] public int hidden;
}
public class Tag2Attribute : PropertyAttribute { }
public class Tagged : MonoBehaviour { [Tag2] public string tag2 = ""; public int other; }
"#,
    );
    write(
        &root.join("Assets/Scripts/Editor/MoverEditor.cs"),
        r#"using System.Collections.Generic;
using ZEngine;
using ZEngineEditor;
[CustomEditor(typeof(Mover)), CanEditMultipleObjects]
public class MoverEditor : Editor {
    static int step;
    void OnEnable() => Debug.Log("mover editor enabled");
    void OnDisable() => Debug.Log("mover editor disabled");
    public override void OnInspectorGUI() {
        serializedObject.Update();
        var names = new List<string>();
        var it = serializedObject.GetIterator();
        for (bool enter = true; it.NextVisible(enter); enter = false) names.Add(it.propertyPath);
        var all = new List<string>();
        it = serializedObject.GetIterator();
        while (it.Next(true)) all.Add(it.propertyPath);
        var speed = serializedObject.FindProperty("speed");
        if (step == 0) {
            Debug.Log("props " + string.Join(",", names) + " | all " + string.Join(",", all));
            Debug.Log("multi=" + serializedObject.isEditingMultipleObjects + " diff=" + speed.hasMultipleDifferentValues + " type=" + speed.propertyType);
            speed.floatValue = 7.5f;
            var items = serializedObject.FindProperty("items");
            items.arraySize = 3;
            items.GetArrayElementAtIndex(2).intValue = 9;
            serializedObject.FindProperty("inner.label").stringValue = "deep";
            serializedObject.FindProperty("inner").FindPropertyRelative("offset").vector3Value = new float3(1, 2, 3);
            serializedObject.FindProperty("mode").enumValueIndex = 2;
            Debug.Log("path " + items.GetArrayElementAtIndex(2).propertyPath + " found=" + (serializedObject.FindProperty("items.Array.data[2]") != null));
        }
        if (step == 1) ((Mover)target).speed = 1.25f;   // direct edits of the target are picked up too
        serializedObject.ApplyModifiedProperties();
        DrawDefaultInspector();
        step++;
    }
}
[CustomPropertyDrawer(typeof(Tag2Attribute))]
public class Tag2Drawer : PropertyDrawer {
    public override void OnGUI(Rect position, SerializedProperty property, GUIContent label) {
        EditorGUI.LabelField(position, label.text, property.stringValue);
        if (property.stringValue == "") property.stringValue = "drawn:" + fieldInfo.Name;
    }
}
"#,
    );
    rebuild(e);
    assert_eq!(call(e, json!({"cmd": "inspectorInfo", "type": "Mover"}))["custom"], true);
    assert_eq!(call(e, json!({"cmd": "inspectorInfo", "type": "Tagged"}))["custom"], true); // via the drawer
    assert_eq!(call(e, json!({"cmd": "inspectorInfo", "type": "UsesCore"}))["custom"], false);
    let mut f = [json!({"speed": 1}), json!({"speed": 2})];
    fn gui(e: &Engine, f: &mut [Json; 2]) -> Json {
        let targets = json!([{"comp": 501, "go": 0, "fields": f[0]}, {"comp": 502, "go": 0, "fields": f[1]}]);
        let r = call(e, json!({"cmd": "inspectorGUI", "type": "Mover", "targets": targets}));
        for ch in r["changes"].as_array().cloned().unwrap_or_default() {
            let target = if ch["comp"] == 501 { &mut f[0] } else { &mut f[1] };
            for (k, v) in ch["fields"].as_object().unwrap() {
                target[k] = v.clone();
            }
        }
        r
    }
    let r = gui(e, &mut f);
    assert_eq!(r["changes"].as_array().map(Vec::len), Some(2));
    assert_eq!(
        log_count("props speed,items,inner,mode | all speed,items,inner,inner.label,inner.offset,mode,hidden"),
        1
    );
    assert_eq!(log_count("multi=True diff=True type=Float"), 1);
    assert_eq!(log_count("path items.Array.data[2] found=True"), 1);
    println!("after edit: {} / {}", f[0], f[1]);
    assert!(f[0]["speed"] == 7.5 && f[1]["speed"] == 7.5);
    assert!(f[0]["items"] == json!([0, 0, 9]) && f[1]["items"] == json!([0, 0, 9]));
    assert!(f[0]["inner"]["label"] == "deep" && f[0]["inner"]["offset"] == json!([1, 2, 3]) && f[0]["mode"] == "Fly");
    let r = gui(e, &mut f);
    assert!(r["changes"].as_array().map(Vec::len) == Some(1) && f[0]["speed"] == 1.25 && f[1]["speed"] == 7.5);
    let r = gui(e, &mut f);
    assert!(r["changes"].as_array().is_none_or(|a| a.is_empty())); // nothing changed: nothing reported
    assert_eq!(log_count("mover editor enabled"), 1);
    for _ in 0..4 {
        call(e, json!({"cmd": "editorTick"}));
    }
    assert_eq!(log_count("mover editor disabled"), 1); // no longer shown
    let tagged =
        call(e, json!({"cmd": "inspectorGUI", "type": "Tagged", "targets": [{"comp": 600, "go": 0, "fields": {}}]}));
    assert!(
        tagged["changes"].as_array().is_some_and(|a| a.len() == 1)
            && tagged["changes"][0]["fields"]["tag2"] == "drawn:tag2"
    );
}

/// Gizmos and scene GUI (FR-SV-06/09).
fn gizmos(e: &Engine, root: &Path) {
    write(
        &root.join("Assets/Scripts/Beacon.cs"),
        r#"using ZEngine;
public class Beacon : MonoBehaviour {
    public float radius = 2;
    void OnDrawGizmos() { Gizmos.color = Color.red; Gizmos.DrawWireSphere(float3.zero, radius); }
    void OnDrawGizmosSelected() {
        Gizmos.matrix = float4x4.TRS(new float3(10, 0, 0), quaternion.RotateY(math.PIHALF), new float3(2f));
        Gizmos.DrawLine(float3.zero, math.forward());
    }
}
"#,
    );
    write(
        &root.join("Assets/Scripts/Editor/BeaconEditor.cs"),
        r#"using ZEngine;
using ZEngineEditor;
[CustomEditor(typeof(Beacon))]
public class BeaconEditor : Editor {
    void OnSceneGUI() {
        var b = (Beacon)target;
        float r = Handles.RadiusHandle(quaternion.identity, b.transform.position, b.radius);
        Handles.Label(b.transform.position, "beacon");
        b.radius = r + 0.5f;   // headless: handles return their input, so this is the only change
    }
}
public static class BeaconGizmos {
    [DrawGizmo(GizmoType.Selected | GizmoType.Active)]
    static void Draw(Beacon b, GizmoType type) => Gizmos.DrawRay(new float3(0, 5, 0), math.up());
}
"#,
    );
    rebuild(e);
    e.scene().borrow_mut().clear();
    let (go, comp) = {
        let mut s = e.scene().borrow_mut();
        let go = s.create("Beacon", None);
        let c = s.add_component(go, "Script").unwrap();
        let sc = s.get_as_mut::<ScriptComponent>(c).unwrap();
        sc.script_type = "Beacon".into();
        sc.fields = json!({"radius": 3});
        (go, c)
    };
    let types = call(e, json!({"cmd": "gizmoTypes"}));
    assert!(types.as_array().is_some_and(|a| a.contains(&json!("Beacon"))), "{types}");
    let draw = |selected: bool| {
        e.gizmo_lines().clear();
        call(
            e,
            json!({"cmd": "drawGizmos", "items": [{"comp": comp, "go": go, "selected": selected, "active": selected,
                "inSelection": selected}]}),
        );
        e.gizmo_lines().clone()
    };
    let lines = draw(false);
    assert_eq!(lines.len(), 96); // three 32-segment circles
    // The stored field value reached the edit-mode instance.
    assert!(lines.iter().any(|l| (l.a.length() - 3.0).abs() < 1e-3 && l.color.r == 1.0 && l.color.g == 0.0));
    let lines = draw(true);
    assert_eq!(lines.len(), 98); // + selected line + [DrawGizmo] ray
    let matrix_ok =
        lines.iter().any(|l| (l.a.x - 10.0).abs() < 1e-3 && (l.b.x - 12.0).abs() < 1e-3 && l.b.z.abs() < 1e-3);
    let ray_ok = lines.iter().any(|l| (l.a.y - 5.0).abs() < 1e-3 && (l.b.y - 6.0).abs() < 1e-3);
    assert!(matrix_ok && ray_ok); // TRS: +Z -> +X, scale 2
    let fields = e.scene().borrow().get_as::<ScriptComponent>(comp).unwrap().fields.clone();
    let sg =
        call(e, json!({"cmd": "sceneGUI", "comps": [{"comp": comp, "go": go, "type": "Beacon", "fields": fields}]}));
    assert!(
        sg["changes"].as_array().is_some_and(|a| a.len() == 1) && sg["changes"][0]["fields"]["radius"] == 3.5,
        "{sg}"
    );
    for f in
        ["Scripts/Beacon.cs", "Scripts/Editor/BeaconEditor.cs", "Scripts/Mover.cs", "Scripts/Editor/MoverEditor.cs"]
    {
        let _ = std::fs::remove_file(root.join("Assets").join(f));
    }
}

/// Settings providers, script shortcuts, overlays (FR-EXT-01).
fn settings_providers(e: &Engine, root: &Path) {
    write(
        &root.join("Assets/Scripts/Editor/MySettings.cs"),
        r#"using ZEngine;
using ZEngineEditor;
using ZEngineEditor.Overlays;
static class MySettings {
    static float speed = 3;
    [SettingsProvider] static SettingsProvider Create() => new SettingsProvider("Project/My Game", SettingsScope.Project) {
        guiHandler = search => { speed = EditorGUILayout.FloatField("Speed", speed); Debug.Log("settings gui " + speed); } };
    [Shortcut("My Tools/Spawn", "Ctrl+Alt+S")] static void Spawn() => Debug.Log("spawn shortcut ran");
}
[Overlay(typeof(SceneView), "hello", "Hello")]
class HelloOverlay : IMGUIOverlay { public override void OnGUI() => Debug.Log("overlay gui"); }
"#,
    );
    rebuild(e);
    let sp = call(e, json!({"cmd": "settingsProviders"}));
    assert!(sp.as_array().is_some_and(|a| a.len() == 1) && sp[0]["label"] == "My Game" && sp[0]["scope"] == 1, "{sp}");
    call(e, json!({"cmd": "settingsGUI", "index": 0}));
    assert_eq!(log_count("settings gui 3"), 1);
    let sc = call(e, json!({"cmd": "scriptShortcuts"}));
    assert!(
        sc.as_array().is_some_and(|a| a.len() == 1) && sc[0]["id"] == "My Tools/Spawn" && sc[0]["key"] == "Ctrl+Alt+S"
    );
    assert_eq!(call(e, json!({"cmd": "runShortcut", "id": "My Tools/Spawn"}))["ok"], true);
    assert_eq!(log_count("spawn shortcut ran"), 1);
    let ov = call(e, json!({"cmd": "overlays"}));
    assert!(ov.as_array().is_some_and(|a| a.len() == 1) && ov[0]["id"] == "hello" && ov[0]["name"] == "Hello");
    call(e, json!({"cmd": "overlayGUI", "type": "HelloOverlay"}));
    assert_eq!(log_count("overlay gui"), 1);
    let _ = std::fs::remove_file(root.join("Assets/Scripts/Editor/MySettings.cs"));
}

const IMPORTER_CS: &str = r#"using System.IO;
using ZEngine;
using ZEngineEditor.AssetImporters;
[ScriptedImporter(VERSION, "cubedesc")]
public class CubeDescImporter : ScriptedImporter {
    public override void OnImportAsset(AssetImportContext ctx) {
        float size = float.Parse(File.ReadAllText(ctx.fullPath).Split('=')[1], System.Globalization.CultureInfo.InvariantCulture);
        string palettePath = "Assets/Data/palette.txt";
        ctx.DependsOnSourceAsset(palettePath);
        string[] c = File.ReadAllText(Path.Combine(Path.GetDirectoryName(ctx.fullPath)!, "palette.txt")).Split(',');
        var mesh = new Mesh { name = "Box" };
        float h = size * 0.5f;
        mesh.vertices = new[] { new float3(-h,-h,-h), new float3(h,-h,-h), new float3(h,h,-h), new float3(-h,h,-h) };
        mesh.uv = new[] { new float2(0,0), new float2(1,0), new float2(1,1), new float2(0,1) };
        mesh.triangles = new[] { 0, 2, 1, 0, 3, 2 };
        mesh.RecalculateNormals();
        var tex = new Texture2D(2, 2);
        tex.SetPixel(0, 0, Color.red); tex.SetPixel(1, 0, Color.green); tex.SetPixel(0, 1, Color.blue); tex.SetPixel(1, 1, Color.white);
        var mat = new Material { color = new Color(float.Parse(c[0]), float.Parse(c[1]), float.Parse(c[2]), 1), mainTexture = tex };
        ctx.AddObjectToAsset("mesh", mesh);
        ctx.AddObjectToAsset("tex", tex);
        ctx.AddObjectToAsset("mat", mat);
        ctx.SetMainObject(mesh);
        Debug.Log("imported " + ctx.assetPath + " v" + VERSION);
    }
}
public class NormalMapNaming : AssetPostprocessor {
    void OnPreprocessTexture() {
        if (assetPath.Contains("_nrm")) ((TextureImporter)assetImporter).textureType = TextureImporterType.NormalMap;
    }
    static void OnPostprocessAllAssets(string[] imported, string[] deleted, string[] moved, string[] movedFrom) {
        Debug.Log($"postprocess imported={imported.Length} deleted={deleted.Length} moved={moved.Length}");
    }
}
"#;

/// Custom importers and asset postprocessors (FR-AST-08).
fn importers(e: &Engine, root: &Path) {
    let assets = root.join("Assets");
    write(&assets.join("Data/palette.txt"), "1,0,0");
    write(&assets.join("Data/box.cubedesc"), "size=2");
    let write_importer = |version: i32| {
        write(&assets.join("Scripts/Editor/CubeDescImporter.cs"), &IMPORTER_CS.replace("VERSION", &version.to_string()))
    };
    let refresh = || {
        e.db().borrow_mut().refresh();
    };
    write_importer(1);
    refresh();
    rebuild(e);
    let g = {
        let db = e.db().borrow();
        let rec = db.find_by_path("Assets/Data/box.cubedesc").expect("record");
        assert_eq!(rec.asset_type, zengine_assets::AssetType::Custom);
        rec.guid.to_string()
    };
    assert_eq!(log_count("imported Assets/Data/box.cubedesc v1"), 1);
    let mesh = e.db().borrow_mut().load_mesh(&format!("{g}#mesh")).expect("mesh");
    assert!(mesh.vertices.len() == 4 && mesh.indices.len() == 6 && (mesh.bounds.max.x - 1.0).abs() < 1e-4);
    let mat = e.db().borrow_mut().load_material(&format!("{g}#mat")).expect("material");
    assert!(mat.color.r == 1.0 && mat.color.g == 0.0 && mat.albedo_map == format!("{g}#tex"));
    let tex = e.db().borrow_mut().load_texture(&format!("{g}#tex")).expect("texture");
    // Top row first in the engine: (0,1) blue, (1,1) white; bottom row red, green.
    assert!(tex.width == 2 && tex.rgba[2] == 255 && tex.rgba[4 * 2] == 255 && tex.rgba[4 * 2 + 1] == 0);

    std::thread::sleep(Duration::from_millis(30));
    write(&assets.join("Data/box.cubedesc"), "size=4"); // source changed
    refresh();
    assert_eq!(log_count("imported Assets/Data/box.cubedesc v1"), 2);
    let mesh = e.db().borrow_mut().load_mesh(&format!("{g}#mesh")).expect("mesh");
    assert!((mesh.bounds.max.x - 2.0).abs() < 1e-4);
    std::thread::sleep(Duration::from_millis(30));
    write(&assets.join("Data/palette.txt"), "0,1,0"); // dependency changed
    refresh();
    assert_eq!(log_count("imported Assets/Data/box.cubedesc v1"), 3);
    let mat = e.db().borrow_mut().load_material(&format!("{g}#mat")).expect("material");
    assert!(mat.color.g == 1.0 && mat.color.r == 0.0);
    refresh();
    assert_eq!(log_count("imported Assets/Data/box.cubedesc v1"), 3); // nothing changed: no import
    write_importer(2); // importer version changed
    rebuild(e);
    assert_eq!(log_count("imported Assets/Data/box.cubedesc v2"), 1);
    assert_eq!(e.db().borrow().import_manifest(&g).and_then(|m| m["version"].as_i64()), Some(2));

    // Postprocessors: a new texture named *_nrm becomes a normal map before it loads.
    assert!(zengine_assets::save_png(&assets.join("Data/wall_nrm.png"), 1, 1, &[128, 128, 255, 255]));
    refresh();
    assert_eq!(e.db().borrow().texture_import_settings("Assets/Data/wall_nrm.png").texture_type, 1);
    assert!(log_count("postprocess imported=1 deleted=0 moved=0") >= 1);
    let _ = std::fs::remove_file(assets.join("Scripts/Editor/CubeDescImporter.cs"));
    let _ = std::fs::remove_dir_all(assets.join("Data"));
    refresh();
    rebuild(e);
}

/// Every built-in template compiles; project templates are picked up; the test framework finds template tests
/// (FR-SCR-08).
fn templates(e: &Engine, root: &Path) {
    let assets = root.join("Assets");
    write(
        &assets.join("ScriptTemplates/80-Health Component-NewHealth.cs.txt"),
        "using ZEngine;\n#NOTRIM#\npublic class #SCRIPTNAME# : MonoBehaviour { public int hp = 100; }\n",
    );
    e.db().borrow_mut().refresh();
    let templates = script_templates(root);
    let custom = templates.iter().find(|t| t.custom && t.menu == "Health Component").expect("custom template");
    assert!(custom.default_name == "NewHealth" && custom.extension == ".cs");
    std::fs::create_dir_all(assets.join("Generated/EditorTests")).unwrap();
    e.db().borrow_mut().refresh();
    for t in &templates {
        if t.extension == ".asmref" || t.menu == "Assembly Definition" {
            continue; // needs a target / would split the folder off; covered by the layout tests
        }
        let folder = if t.menu.contains("Test") { "Assets/Generated/EditorTests" } else { "Assets/Generated" };
        let name = if t.menu == "Test Assembly" { "Generated.EditorTests" } else { "" };
        let p = create_from_template(&mut e.db().borrow_mut(), t, folder, name);
        assert!(e.db().borrow().absolute_path(&p).exists(), "{p}");
    }
    rebuild(e);
    assert!(e.scripts().has_type("NewBehaviour") && e.scripts().has_type("NewHealth"));
    let list = TestSession::list(e);
    let found = list
        .as_array()
        .unwrap()
        .iter()
        .any(|t| t["id"] == "Generated.EditorTests::NewEditModeTests.Passes" && t["mode"] == "edit");
    assert!(found, "{list}");
    let _ = std::fs::remove_dir_all(assets.join("Generated"));
    let _ = std::fs::remove_dir_all(assets.join("ScriptTemplates"));
    e.db().borrow_mut().refresh();
    rebuild(e);
}
