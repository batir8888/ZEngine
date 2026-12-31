//! New-project scaffolding (C++ `CreateProjectOnDisk`, `IsProjectDirectory`) and the default scene.

use std::path::Path;

use zengine_core::{ObjectId, files};
use zengine_math::Vec3;
use zengine_scene::components::{
    BoxCollider, MeshRenderer, Rigidbody, ScriptComponent, SphereCollider, register_builtin_components,
};
use zengine_scene::{Scene, SceneSerializer};

use crate::engine::euler;
use crate::settings::ProjectSettings;

const SPINNER_CS: &str = "using ZEngine;\n\n\
// Rotates the object continuously. Fields appear in the Inspector.\n\
public class Spinner : MonoBehaviour\n\
{\n\
\x20   public float3 degreesPerSecond = new float3(0f, 45f, 0f);\n\n\
\x20   void Update()\n\
\x20   {\n\
\x20       transform.Rotate(degreesPerSecond * Time.deltaTime);\n\
\x20   }\n\
}\n";

const BOBBING_CS: &str = "using ZEngine;\n\n\
// Moves the object up and down on a sine wave.\n\
public class Bobbing : MonoBehaviour\n\
{\n\
\x20   [Range(0f, 3f)] public float amplitude = 0.5f;\n\
\x20   public float speed = 2f;\n\n\
\x20   float3 start;\n\n\
\x20   void Start()\n\
\x20   {\n\
\x20       start = transform.position;\n\
\x20       Debug.Log($\"{gameObject.name} bobbing from {start}\");\n\
\x20   }\n\n\
\x20   void Update()\n\
\x20   {\n\
\x20       transform.position = start + math.up() * (math.sin(Time.time * speed) * amplitude);\n\
\x20   }\n\
}\n";

const LAUNCHER_CS: &str = "using ZEngine;\n\n\
// Press Space or click to shoot a ball from the camera.\n\
public class Launcher : MonoBehaviour\n\
{\n\
\x20   public float force = 14f;\n\
\x20   public float ballSize = 0.5f;\n\n\
\x20   void Update()\n\
\x20   {\n\
\x20       if (!Input.GetKeyDown(KeyCode.Space) && !Input.GetMouseButtonDown(0)) return;\n\n\
\x20       GameObject ball = GameObject.CreatePrimitive(PrimitiveType.Sphere);\n\
\x20       ball.name = \"Ball\";\n\
\x20       ball.transform.position = transform.position + transform.forward * 1.5f;\n\
\x20       ball.transform.localScale = new float3(ballSize);\n\
\x20       Rigidbody rb = ball.AddComponent<Rigidbody>();\n\
\x20       rb.mass = 2f;\n\
\x20       rb.AddForce(transform.forward * force, ForceMode.Impulse);\n\
\x20       Destroy(ball, 8f);\n\
\x20   }\n\
}\n";

const FLY_CAMERA_CS: &str = "using ZEngine;\n\n\
// WASD + mouse look while the right mouse button is held.\n\
public class FlyCamera : MonoBehaviour\n\
{\n\
\x20   public float moveSpeed = 5f;\n\
\x20   public float lookSensitivity = 0.15f;\n\n\
\x20   float yaw, pitch;\n\n\
\x20   void Start()\n\
\x20   {\n\
\x20       float3 e = transform.eulerAngles;\n\
\x20       pitch = e.x;\n\
\x20       yaw = e.y;\n\
\x20   }\n\n\
\x20   void Update()\n\
\x20   {\n\
\x20       if (Input.GetMouseButton(1))\n\
\x20       {\n\
\x20           yaw += Input.GetAxis(\"Mouse X\") * lookSensitivity * 10f;\n\
\x20           pitch -= Input.GetAxis(\"Mouse Y\") * lookSensitivity * 10f;\n\
\x20           pitch = math.clamp(pitch, -89f, 89f);\n\
\x20           transform.eulerAngles = new float3(pitch, yaw, 0f);\n\
\x20       }\n\
\x20       float3 move = transform.right * Input.GetAxisRaw(\"Horizontal\") + transform.forward * Input.GetAxisRaw(\"Vertical\");\n\
\x20       if (Input.GetKey(KeyCode.E)) move += math.up();\n\
\x20       if (Input.GetKey(KeyCode.Q)) move -= math.up();\n\
\x20       transform.position += move * (moveSpeed * Time.deltaTime);\n\
\x20   }\n\
}\n";

fn object(s: &mut Scene, name: &str, pos: Vec3) -> ObjectId {
    let go = s.create(name, None);
    s.transform_mut(go).local_position = pos;
    go
}

fn mesh(s: &mut Scene, go: ObjectId, mesh: Option<&str>, material: &str) {
    let mut mr = MeshRenderer { material: material.into(), ..Default::default() };
    if let Some(m) = mesh {
        mr.mesh = m.into();
    }
    s.add(go, mr);
}

fn script(s: &mut Scene, go: ObjectId, ty: &str) {
    s.add(go, ScriptComponent { script_type: ty.into(), ..Default::default() });
}

/// Camera, light, ground, cube, sphere and capsule (C++ `BuildDefaultScene`); `scripts` attaches the template
/// scripts of a new project (FlyCamera, Spinner, Bobbing).
pub(crate) fn populate_default_scene(s: &mut Scene, scripts: bool) {
    camera_and_light(s, scripts);
    primitives(s, scripts);
}

fn camera_and_light(s: &mut Scene, scripts: bool) {
    let cam = object(s, "Main Camera", Vec3::new(0.0, 2.5, -7.0));
    if let Some(obj) = s.get_mut(cam) {
        obj.tag = "MainCamera".into();
    }
    s.transform_mut(cam).local_rotation = euler(15.0, 0.0, 0.0);
    s.add_component(cam, "Camera");
    if scripts {
        script(s, cam, "FlyCamera");
    }

    let sun = s.create("Directional Light", None);
    s.transform_mut(sun).local_rotation = euler(50.0, -30.0, 0.0);
    s.add_component(sun, "Light");
}

fn primitives(s: &mut Scene, scripts: bool) {
    let ground = s.create("Ground", None);
    s.transform_mut(ground).local_scale = Vec3::new(2.0, 1.0, 2.0);
    mesh(s, ground, Some("builtin:Plane"), "builtin:Checker");

    let cube = object(s, "Cube", Vec3::new(-2.0, 0.5, 0.0));
    mesh(s, cube, None, "builtin:Red");
    if scripts {
        script(s, cube, "Spinner");
    }

    let sphere = object(s, "Sphere", Vec3::new(0.0, 0.5, 0.0));
    mesh(s, sphere, Some("builtin:Sphere"), "builtin:Blue");
    if scripts {
        script(s, sphere, "Bobbing");
    }

    let capsule = object(s, "Capsule", Vec3::new(2.0, 1.0, 0.0));
    mesh(s, capsule, Some("builtin:Capsule"), "builtin:Green");
}

fn physics_scene() -> Scene {
    let mut phys = Scene::new();
    phys.name = "Physics".into();
    let s = &mut phys;
    let cam = object(s, "Main Camera", Vec3::new(0.0, 3.5, -11.0));
    if let Some(obj) = s.get_mut(cam) {
        obj.tag = "MainCamera".into();
    }
    s.transform_mut(cam).local_rotation = euler(10.0, 0.0, 0.0);
    s.add_component(cam, "Camera");
    script(s, cam, "Launcher");

    let sun = s.create("Directional Light", None);
    s.transform_mut(sun).local_rotation = euler(50.0, -30.0, 0.0);
    s.add_component(sun, "Light");

    let ground = s.create("Ground", None);
    s.transform_mut(ground).local_scale = Vec3::new(3.0, 1.0, 3.0);
    mesh(s, ground, Some("builtin:Plane"), "builtin:Checker");
    let mut gc = BoxCollider { size: Vec3::new(10.0, 0.2, 10.0), ..Default::default() };
    gc.base.center = Vec3::new(0.0, -0.1, 0.0);
    s.add(ground, gc);

    let mats = ["builtin:Red", "builtin:Blue", "builtin:Green", "builtin:Yellow"];
    let mut n = 0;
    for y in 0..5 {
        for x in 0..4 {
            n += 1;
            let c = object(s, &format!("Crate {n}"), Vec3::new(-1.5 + x as f32, 0.5 + y as f32, 3.0));
            mesh(s, c, None, mats[(x + y) % 4]);
            s.add_component(c, "BoxCollider");
            s.add(c, Rigidbody { mass: 1.0, ..Default::default() });
        }
    }
    for i in 0..3 {
        let b = object(s, &format!("Ball {}", i + 1), Vec3::new(-2.5 + i as f32 * 2.5, 6.0 + i as f32, -1.0));
        mesh(s, b, Some("builtin:Sphere"), "builtin:Yellow");
        let mut sc = SphereCollider::default();
        sc.base.bounciness = 0.6;
        s.add(b, sc);
        s.add_component(b, "Rigidbody");
    }
    phys
}

fn write(path: &Path, text: &str) -> bool {
    files::write_text_file(path, text).is_ok()
}

fn save(scene: &mut Scene, path: &Path) -> bool {
    let doc = SceneSerializer::save(scene);
    write(path, &(serde_json::to_string_pretty(&doc).unwrap_or_default() + "\n"))
}

/// Whether `root` holds a project (ProjectSettings/ProjectSettings.json and Assets/).
pub fn is_project_directory(root: &Path) -> bool {
    root.join("ProjectSettings").join("ProjectSettings.json").exists() && root.join("Assets").exists()
}

/// Creates a new project: folders, settings, version, package manifest, .gitignore, template scripts and two
/// scenes (Main with scripts attached, Physics with rigid bodies).
pub fn create_project_on_disk(root: &Path, name: &str) -> bool {
    create_project_from_template(root, name, true)
}

/// Creates a new project. `demo` adds the template scripts (attached in Main) and the Physics scene; without it the
/// project has an empty Scripts folder and a Main scene with a camera, a light and a few primitives.
pub fn create_project_from_template(root: &Path, name: &str, demo: bool) -> bool {
    create_project(root, name, demo, false)
}

/// A dedicated server and client sharing the fixed-step simulation. Embed the tested sample in the CLI.
pub fn create_multiplayer_project(root: &Path, name: &str) -> bool {
    create_project(root, name, false, true)
}

fn create_project(root: &Path, name: &str, demo: bool, multiplayer: bool) -> bool {
    for d in [
        root.join("Assets").join("Scenes"),
        root.join("Assets").join("Scripts"),
        root.join("Assets").join("Materials"),
        root.join("Assets").join("Settings"),
        root.join("ProjectSettings"),
        root.join("Packages"),
    ] {
        if std::fs::create_dir_all(&d).is_err() {
            return false;
        }
    }
    let default_pipeline = "Assets/Settings/DefaultPipeline.rpipeline";
    let pipeline_json = serde_json::to_string_pretty(&zengine_render::RenderPipelineAsset::default().to_json())
        .unwrap_or_default()
        + "\n";
    if !write(&root.join(default_pipeline), &pipeline_json) {
        return false;
    }
    let ps =
        ProjectSettings { product_name: name.into(), render_pipeline: default_pipeline.into(), ..Default::default() };
    let settings = serde_json::to_string_pretty(&ps.to_json()).unwrap_or_default() + "\n";
    if !write(&root.join("ProjectSettings").join("ProjectSettings.json"), &settings) {
        return false;
    }
    zengine_project::write_project_version(root);
    write(&root.join("Packages").join("manifest.json"), "{\n  \"dependencies\": {}\n}\n");
    write(&root.join(".gitignore"), "/Library/\n/Logs/\n/Temp/\n/UserSettings/\n/Build/\n*.sln\n*.slnx\n*.csproj\n");
    let scripts = root.join("Assets").join("Scripts");
    if demo {
        write(&scripts.join("Spinner.cs"), SPINNER_CS);
        write(&scripts.join("Bobbing.cs"), BOBBING_CS);
        write(&scripts.join("FlyCamera.cs"), FLY_CAMERA_CS);
    }

    register_builtin_components();
    let mut scene = Scene::new();
    scene.name = "Main".into();
    if multiplayer {
        camera_and_light(&mut scene, false);
        macro_rules! sample {
            ($file:literal) => {
                ($file, include_str!(concat!("../../../../tools/samples/Multiplayer/Assets/", $file)))
            };
        }
        for (path, code) in [
            sample!("Shared/Arena.Shared.asmdef"),
            sample!("Shared/Runner.cs"),
            sample!("Shared/ArenaSimulation.cs"),
            sample!("Client/Arena.Client.asmdef"),
            sample!("Client/ArenaClient.cs"),
            sample!("Server/Arena.Server.asmdef"),
            sample!("Server/ArenaServer.cs"),
        ] {
            let file = root.join("Assets").join(path);
            if std::fs::create_dir_all(file.parent().unwrap_or(root)).is_err() || !write(&file, code) {
                return false;
            }
        }
    } else {
        populate_default_scene(&mut scene, demo);
    }
    if !save(&mut scene, &root.join("Assets").join("Scenes").join("Main.scene")) {
        return false;
    }
    if !demo {
        return true;
    }
    write(&scripts.join("Launcher.cs"), LAUNCHER_CS);
    save(&mut physics_scene(), &root.join("Assets").join("Scenes").join("Physics.scene"))
}
