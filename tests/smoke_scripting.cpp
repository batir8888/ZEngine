// Scripting smoke test: boots CoreCLR, compiles C# 14 scripts with Roslyn, runs play mode, hot-reloads.
#include <winsock2.h>
#include <windows.h>
#include <atomic>
#include <thread>
#pragma comment(lib, "ws2_32.lib")

#include <cstdio>

#include "prism/Engine.h"
#include "prism/Tilemap.h"
#include "prism/UIDocument.h"
#include "prism/UI.h"
#include "prism/UIToolkitControls.h"
#include "prism/Components.h"
#include "prism/ImageIO.h"
#include "prism/Renderer.h"
#include "prism/Shader.h"
#include "prism/Platform.h"
#include "prism/SceneSerializer.h"
#include "prism/ScriptSolution.h"

using namespace prism;

static int g_failures = 0;
#define CHECK(cond)                                                                                \
    do {                                                                                           \
        if (!(cond)) { std::printf("FAIL %s:%d  %s\n", __FILE__, __LINE__, #cond); ++g_failures; } \
    } while (0)

static fs::path ExeDir() {
    wchar_t buf[MAX_PATH];
    GetModuleFileNameW(nullptr, buf, MAX_PATH);
    return fs::path(buf).parent_path();
}

static bool Near(float a, float b, float eps = 1.0f) { return std::fabs(a - b) < eps; }

int main() {
    fs::path root = ExeDir() / "smoke_project";
    std::error_code ec;
    fs::remove_all(root, ec);
    CHECK(CreateProjectOnDisk(root, "SmokeProject"));

    // An extra script exercising much of the managed API (C# 14 features included).
    WriteTextFile(root / "Assets" / "Scripts" / "SmokeTest.cs",
                  R"(using System.Collections;
using PrismEngine;

public class SmokeTest : MonoBehaviour
{
    public int count = 3;
    public string label = "hello";
    public Color tint = Color.red;
    public GameObject target;

    int updates;

    // C# 14: the 'field' keyword in a property accessor.
    public int Score { get; set => field = Mathf.Max(0, value); }

    void Awake()
    {
        Debug.Log("SmokeTest.Awake");
        Debug.Log($"comp id={GetInstanceID()} gameObject is null: {ReferenceEquals(gameObject, null)}");
        var go = gameObject;
        Debug.Log($"go id={go?.GetInstanceID()} name={go?.name}");
        var t = go.transform;
        Debug.Log($"transform is null: {ReferenceEquals(t, null)}");
    }

    void Start()
    {
        Score = -5;                              // clamped to 0 by the C# 14 field-backed accessor
        var cube = GameObject.CreatePrimitive(PrimitiveType.Cube);
        cube.name = "SmokeCube";
        cube.transform.position = new Vector3(1, 2, 3);
        var clone = Instantiate(cube);
        clone.name = "SmokeClone";
        StartCoroutine(Routine());
        Debug.Log($"SmokeTest.Start count={count} label={label} score={Score} target={(target != null ? target.name : "none")}");
    }

    IEnumerator Routine()
    {
        yield return new WaitForSeconds(0.25f);
        var go = new GameObject("FromCoroutine");
        go.AddComponent<Light>().intensity = 2f;
    }

    void Update() { updates++; }

    void OnDestroy() { Debug.Log($"SmokeTest.OnDestroy after {updates} updates"); }
}
)");
    // Collections, nested [Serializable] types and display attributes (FR-SCR-05).
    WriteTextFile(root / "Assets" / "Scripts" / "Inventory.cs",
                  R"(using System;
using System.Collections.Generic;
using PrismEngine;

public enum Rarity { Common, Rare, Epic }

[Serializable]
public struct Item
{
    public string name;
    public int count;
    public Rarity rarity;
}

[Serializable]
public class Stats
{
    [Min(0)] public float health = 100f;
    public Vector3 spawn = new Vector3(1, 2, 3);
    public Transform anchor;
}

public class Inventory : MonoBehaviour
{
    [Space(12), Header("Items")] public Item[] items = { new Item { name = "sword", count = 1 } };
    public List<int> ids = new() { 4, 5 };
    public List<Transform> waypoints = new();
    public Stats stats = new();
    [TextArea(2, 5)] public string notes = "";
    [SerializeField] List<string> tags = new();
    public int totalCount;

    void Start()
    {
        foreach (var it in items) totalCount += it.count;
        foreach (int i in ids) totalCount += i;
        if (waypoints.Count == 2 && waypoints[1] != null && stats.anchor == waypoints[0]) totalCount += 1000;
        totalCount += tags.Count * 10000;
    }
}
)");
    // Attach it to the camera, with a serialized object reference to the Cube.
    {
        std::string text;
        ReadTextFile(root / "Assets" / "Scenes" / "Main.scene", text);
        Json doc = Json::parse(text);
        ObjectId cubeId = 0, camId = 0;
        for (auto& o : doc["objects"]) {
            if (o["name"] == "Cube") cubeId = o["id"].get<ObjectId>();
            if (o["name"] == "Main Camera") camId = o["id"].get<ObjectId>();
        }
        for (auto& o : doc["objects"]) {
            if (o["id"].get<ObjectId>() != camId) continue;
            Json comp = Json::object();
            comp["type"] = "Script";
            Json props = Json::object();
            props["scriptType"] = "SmokeTest";
            props["fields"] = Json::object({{"count", 7}, {"label", "from-scene"}, {"target", Json::object({{"$ref", cubeId}})}});
            comp["props"] = props;
            o["components"].push_back(comp);
        }
        for (auto& o : doc["objects"]) {
            if (o["id"].get<ObjectId>() != cubeId) continue;
            Json items = Json::array({Json::object({{"name", "bow"}, {"count", 2}, {"rarity", "Epic"}}),
                                      Json::object({{"name", "arrow"}, {"count", 30}, {"rarity", "Common"}})});
            Json fields = Json::object({{"items", items},
                                        {"ids", Json::array({100, 200})},
                                        {"waypoints", Json::array({Json::object({{"$ref", camId}}), Json::object({{"$ref", cubeId}})})},
                                        {"stats", Json::object({{"health", 55.5}, {"anchor", Json::object({{"$ref", camId}})}})},
                                        {"tags", Json::array({"a", "b"})}});
            Json comp = Json::object({{"type", "Script"}, {"props", Json::object({{"scriptType", "Inventory"}, {"fields", fields}})}});
            o["components"].push_back(comp);
        }
        WriteTextFile(root / "Assets" / "Scenes" / "Main.scene", doc.dump(2));
    }

    Engine::Config cfg;
    cfg.projectRoot = root;
    cfg.managedDir = ExeDir() / "managed";
    Engine& engine = Engine::Get();
    CHECK(engine.Initialize(cfg));
    CHECK(engine.Scripts().Ready());
    CHECK(engine.ScriptsOk());
    if (!engine.ScriptsOk()) std::printf("%s\n", engine.ScriptDiagnostics().c_str());

    // IDE project files: .sln + .slnx + .csproj, stable between calls, referencing the scripting API.
    {
        bool ok = false;
        ScriptSolutionFiles f = WriteScriptSolution(root, ExeDir() / "managed", &ok);
        CHECK(ok);
        CHECK(fs::exists(f.sln) && fs::exists(f.slnx) && fs::exists(f.csproj));
        CHECK(f.sln.extension() == ".sln" && f.slnx.extension() == ".slnx");
        std::string csproj, slnx, sln;
        CHECK(ReadTextFile(f.csproj, csproj) && ReadTextFile(f.slnx, slnx) && ReadTextFile(f.sln, sln));
        CHECK(csproj.find("PrismEngine.dll") != std::string::npos);
        CHECK(csproj.find("Assets\\**\\*.cs") != std::string::npos);
        CHECK(slnx.find("<Project Path=\"Assembly-CSharp.csproj\"") != std::string::npos);
        CHECK(sln.find("Assembly-CSharp.csproj") != std::string::npos);
        auto stamp = fs::last_write_time(f.csproj);
        WriteScriptSolution(root, ExeDir() / "managed");
        CHECK(fs::last_write_time(f.csproj) == stamp);   // unchanged content is not rewritten
    }

    auto& types = engine.Scripts().ScriptTypes();
    CHECK(engine.Scripts().HasType("Spinner"));
    CHECK(engine.Scripts().HasType("Bobbing"));
    CHECK(engine.Scripts().HasType("FlyCamera"));
    CHECK(engine.Scripts().HasType("SmokeTest"));
    std::printf("script types: %zu\n", types.size());

    // Inspector metadata.
    {
        auto& f = engine.Scripts().Describe("Bobbing");
        CHECK(f.size() == 2);
        if (f.size() == 2) {
            CHECK(f[0].name == "amplitude" && f[0].type == "float" && f[0].hasRange && Near(f[0].rangeMax, 3.0f, 0.01f));
            CHECK(f[1].name == "speed");
        }
        auto& s = engine.Scripts().Describe("SmokeTest");
        bool hasTarget = false;
        for (auto& x : s) if (x.name == "target") hasTarget = true;
        CHECK(hasTarget);

        auto& inv = engine.Scripts().Describe("Inventory");
        auto find = [&](const char* n) -> const ScriptFieldInfo* {
            for (auto& x : inv) if (x.name == n) return &x;
            return nullptr;
        };
        const ScriptFieldInfo* items = find("items");
        CHECK(items && items->type == "list" && items->element.size() == 1);
        if (items && items->element.size() == 1) {
            CHECK(items->element[0].type == "struct" && items->element[0].fields.size() == 3);
            CHECK(items->space > 11.0f && items->header == "Items");
            CHECK(items->value.is_array() && items->value.size() == 1 && items->value[0]["name"] == "sword");
            if (items->element[0].fields.size() == 3) CHECK(items->element[0].fields[2].enumNames.size() == 3);
        }
        const ScriptFieldInfo* stats = find("stats");
        CHECK(stats && stats->type == "struct" && stats->fields.size() == 3);
        if (stats && stats->fields.size() == 3) {
            CHECK(stats->fields[0].hasMin && Near(stats->value["health"].get<float>(), 100.0f, 0.01f));
            CHECK(stats->fields[2].type == "ref" && stats->fields[2].refType == "Transform");
        }
        CHECK(find("ids") && find("ids")->element.size() == 1 && find("ids")->element[0].type == "int");
        CHECK(find("waypoints") && find("waypoints")->element[0].type == "ref");
        CHECK(find("notes") && find("notes")->lines == 5);
        CHECK(find("tags") != nullptr);   // private [SerializeField] List<string>
    }

    CHECK(engine.OpenScene("Assets/Scenes/Main.scene"));
    Scene& scene = engine.GetScene();
    GameObject* cube = scene.FindByName("Cube");
    GameObject* sphere = scene.FindByName("Sphere");
    CHECK(cube && sphere);
    size_t objectsBefore = scene.Objects().size();
    float startY = sphere->transform->localPosition.y;

    CHECK(engine.EnterPlay());
    for (int i = 0; i < 60; ++i) engine.Tick(1.0f / 60.0f);

    // Spinner: 45 deg/s for one second about Y.
    float yaw = scene.FindByName("Cube")->transform->localRotation.ToEuler().y;
    std::printf("cube yaw after 1s: %.2f\n", yaw);
    CHECK(Near(yaw, 45.0f, 2.0f));
    // Bobbing moved the sphere.
    float y = scene.FindByName("Sphere")->transform->localPosition.y;
    std::printf("sphere y after 1s: %.3f (start %.3f)\n", y, startY);
    CHECK(std::fabs(y - startY) > 0.05f);
    // Script-created objects exist (primitive, instantiate, coroutine).
    CHECK(scene.FindByName("SmokeCube") != nullptr);
    CHECK(scene.FindByName("SmokeClone") != nullptr);
    CHECK(scene.FindByName("FromCoroutine") != nullptr);
    if (GameObject* sc = scene.FindByName("SmokeClone")) CHECK(Near(sc->transform->Position().y, 2.0f, 0.01f));
    CHECK(scene.Objects().size() > objectsBefore);

    // Live field values reflect serialized data.
    {
        GameObject* cam = scene.FindByName("Main Camera");
        ScriptComponent* st = nullptr;
        for (auto& c : cam->Components()) if (auto* s = dynamic_cast<ScriptComponent*>(c.get())) if (s->scriptType == "SmokeTest") st = s;
        CHECK(st != nullptr);
        if (st) {
            Json live = engine.Scripts().LiveFields(*st);
            CHECK(live.value("count", 0) == 7);
            CHECK(live.value("label", std::string()) == "from-scene");
            CHECK(live["target"]["$ref"].get<ObjectId>() == scene.FindByName("Cube")->id);
            // Inspector edits during play reach the running instance.
            engine.Scripts().ApplyLiveField(*st, "count", 42);
            CHECK(engine.Scripts().LiveFields(*st).value("count", 0) == 42);
        }

        ScriptComponent* inv = nullptr;
        for (auto& c : scene.FindByName("Cube")->Components())
            if (auto* s = dynamic_cast<ScriptComponent*>(c.get())) if (s->scriptType == "Inventory") inv = s;
        CHECK(inv != nullptr);
        if (inv) {
            Json live = engine.Scripts().LiveFields(*inv);
            // 2 + 30 items, 100 + 200 ids, +1000 for resolved component refs in a list and a nested class, +20000 for tags.
            std::printf("inventory total: %d\n", live.value("totalCount", 0));
            CHECK(live.value("totalCount", 0) == 21332);
            CHECK(live["items"].size() == 2 && live["items"][1]["name"] == "arrow" && live["items"][0]["rarity"] == "Epic");
            CHECK(live["stats"]["anchor"]["$ref"].get<ObjectId>() == cam->id);
            CHECK(Near(live["stats"]["health"].get<float>(), 55.5f, 0.001f));
            CHECK(live["stats"]["spawn"].size() == 3);   // missing nested values keep their defaults
            engine.Scripts().ApplyLiveField(*inv, "ids", Json::array({7, 8, 9}));
            CHECK(engine.Scripts().LiveFields(*inv)["ids"].size() == 3);
        }
    }

    engine.ExitPlay();
    // Edit state restored.
    CHECK(scene.Objects().size() == objectsBefore);
    CHECK(scene.FindByName("SmokeCube") == nullptr);
    CHECK(Near(scene.FindByName("Cube")->transform->localRotation.ToEuler().y, 0.0f, 0.01f));

    // Compile error handling.
    WriteTextFile(root / "Assets" / "Scripts" / "Broken.cs", "using PrismEngine;\npublic class Broken : MonoBehaviour { void Update() { int x = \"no\"; } }\n");
    CHECK(!engine.RebuildScripts());
    CHECK(engine.ScriptDiagnostics().find("CS0029") != std::string::npos);
    CHECK(!engine.EnterPlay());   // play is refused while there are compile errors
    std::printf("diagnostic: %s\n", engine.ScriptDiagnostics().c_str());

    // Fix -> hot reload.
    fs::remove(root / "Assets" / "Scripts" / "Broken.cs");
    CHECK(engine.RebuildScripts());
    CHECK(!engine.Scripts().HasType("Broken"));
    CHECK(engine.Scripts().HasType("Spinner"));

    // The sample from docs/SCRIPTING.md must compile as written.
    WriteTextFile(root / "Assets" / "Scripts" / "DocSample.cs",
                  R"(using PrismEngine;

public class Mover : MonoBehaviour
{
    [Header("Движение")]
    [Range(0f, 20f)] public float speed = 5f;
    public Vector3 direction = Vector3.forward;
    public GameObject target;
    [SerializeField] int hits;
    [HideInInspector] public float hidden;

    public int Score { get; set => field = Mathf.Max(0, value); }

    void Start() => Debug.Log($"{name} started");

    void Update()
    {
        transform.Translate(direction.normalized * (speed * Time.deltaTime), Space.World);
        if (Input.GetKeyDown(KeyCode.Space)) GetComponent<Rigidbody>()?.AddForce(Vector3.up * 5f, ForceMode.Impulse);
    }

    void OnCollisionEnter(Collision c) { hits++; Debug.Log($"hit {c.gameObject.name}"); }
    void OnTriggerEnter(Collider other) => Destroy(other.gameObject);

    System.Collections.IEnumerator Blink()
    {
        while (true)
        {
            GetComponent<MeshRenderer>().color = Color.red; yield return new WaitForSeconds(0.2f);
            GetComponent<MeshRenderer>().color = Color.white; yield return new WaitForSeconds(0.2f);
        }
    }
}
)");
    CHECK(engine.RebuildScripts());
    CHECK(engine.Scripts().HasType("Mover"));

    // ---- physics -------------------------------------------------------------------
    WriteTextFile(root / "Assets" / "Scripts" / "PhysicsProbe.cs",
                  R"(using PrismEngine;

public class PhysicsProbe : MonoBehaviour
{
    int hits;
    void Start()
    {
        RaycastHit hit;
        if (Physics.Raycast(new Vector3(0, 20, 3), Vector3.down, out hit))
        {
            var marker = new GameObject("RayHit:" + hit.gameObject.name);
            marker.transform.position = hit.point;
        }
    }
    void OnCollisionEnter(Collision c)
    {
        hits++;
        if (hits == 1) new GameObject("FirstHit:" + c.gameObject.name);
    }
}
)");
    // The "Launcher" pattern: create a body and push it in the same frame.
    WriteTextFile(root / "Assets" / "Scripts" / "LauncherProbe.cs",
                  R"(using PrismEngine;

public class LauncherProbe : MonoBehaviour
{
    public float force = 14f;
    void Start()
    {
        GameObject ball = GameObject.CreatePrimitive(PrimitiveType.Sphere);
        ball.name = "Shot";
        ball.transform.position = new Vector3(30, 5, 30);
        Rigidbody rb = ball.AddComponent<Rigidbody>();
        rb.mass = 2f;
        rb.AddForce(Vector3.forward * force, ForceMode.Impulse);
    }
}
)");
    // Extended queries: all-hits, box/capsule sweeps, capsule overlap, line casts, batches (FR-PHY-02).
    WriteTextFile(root / "Assets" / "Scripts" / "QueryProbe.cs",
                  R"(using PrismEngine;

public class QueryProbe : MonoBehaviour
{
    int frame;
    void Start()
    {
        var a = GameObject.CreatePrimitive(PrimitiveType.Cube);
        a.name = "QA";
        a.transform.position = new Vector3(100, 1, 0);
        var b = GameObject.CreatePrimitive(PrimitiveType.Cube);
        b.name = "QB";
        b.transform.position = new Vector3(105, 1, 0);
    }
    void Update()
    {
        if (++frame != 5) return;   // colliders created in Start join the simulation on the next step
        Vector3 o = new Vector3(95, 1, 0);
        RaycastHit[] all = Physics.RaycastAll(o, Vector3.right, 50f);
        bool box = Physics.BoxCast(o, new Vector3(0.2f, 0.2f, 0.2f), Vector3.right, out RaycastHit bh, null, 50f);
        bool cap = Physics.CapsuleCast(new Vector3(95, 0.8f, 0), new Vector3(95, 1.2f, 0), 0.2f, Vector3.right, out RaycastHit ch, 50f);
        RaycastHit[] caps = Physics.CapsuleCastAll(new Vector3(95, 0.8f, 0), new Vector3(95, 1.2f, 0), 0.2f, Vector3.right, 50f);
        Collider[] ov = Physics.OverlapCapsule(new Vector3(100, 0.8f, 0), new Vector3(100, 1.2f, 0), 0.3f);
        var cmds = new[] { new RaycastCommand(o, Vector3.right, 50f), new RaycastCommand(o, Vector3.up, 50f) };
        var res = new RaycastHit[2];
        Physics.RaycastBatch(cmds, res);
        bool line = Physics.Linecast(o, new Vector3(110, 1, 0)) && !Physics.Linecast(o, new Vector3(99, 1, 0));
        int bd = box ? (int)System.Math.Round(bh.distance * 10) : -1;
        int cd = cap ? (int)System.Math.Round(ch.distance * 10) : -1;
        string first = all.Length > 0 ? all[0].gameObject.name : "none";
        new GameObject($"Queries:{all.Length}:{first}:{bd}:{cd}:{caps.Length}:{ov.Length}:{res[0].gameObject?.name}:{res[1].gameObject == null}:{line}");
    }
}
)");
    // Math, camera, hierarchy and lookup API used by game mechanics.
    WriteTextFile(root / "Assets" / "Scripts" / "ApiProbe.cs",
                  R"API(using System.Text;
using PrismEngine;

public class ApiProbe : MonoBehaviour
{
    int frame, ticks;
    Camera cam;
    GameObject parent, childA, childB;
    readonly StringBuilder log = new StringBuilder();
    static bool Near(float a, float b, float eps = 1e-3f) => Mathf.Abs(a - b) <= eps;
    static bool Near(Vector3 a, Vector3 b, float eps = 1e-3f) => (a - b).magnitude <= eps;
    void Check(string name, bool ok) { log.Append(name).Append('=').Append(ok ? "1" : "0").Append(';'); }
    void Tick() { ticks++; }

    void Start()
    {
        var camGo = new GameObject("ApiCam");
        camGo.transform.position = new Vector3(60, 0, -10);
        cam = camGo.AddComponent<Camera>();
        cam.fieldOfView = 90f;
        cam.nearClipPlane = 1f;
        cam.farClipPlane = 100f;
        var cube = GameObject.CreatePrimitive(PrimitiveType.Cube);
        cube.name = "ApiCube";
        cube.transform.position = new Vector3(60, 0, 0);
        InvokeRepeating("Tick", 0.05f, 0.05f);
    }

    void Update()
    {
        frame++;
        if (frame == 5) Phase1();
        if (frame == 40) Phase2();
    }

    void Phase1()
    {
        int w = Screen.width, h = Screen.height;
        float asp = (float)w / h;
        Check("aspect", Near(cam.aspect, asp));
        Ray r = cam.ScreenPointToRay(new Vector3(w * 0.5f, h * 0.5f, 0));
        Check("rayOrigin", Near(r.origin, new Vector3(60, 0, -9)));
        Check("rayDir", Near(r.direction, Vector3.forward));
        Ray rc = cam.ScreenPointToRay(new Vector3(w, h, 0));
        Check("cornerDir", Near(rc.direction, new Vector3(asp, 1f, 1f).normalized));
        Vector3 wp = cam.ScreenToWorldPoint(new Vector3(w, h, 10));
        Check("s2w", Near(wp, new Vector3(60 + asp * 10, 10, 0)));
        Check("w2s", Near(cam.WorldToScreenPoint(wp), new Vector3(w, h, 10), 0.05f));
        Check("viewport", Near(cam.WorldToViewportPoint(new Vector3(60, 0, 0)), new Vector3(0.5f, 0.5f, 10f)));
        Check("behind", cam.WorldToScreenPoint(new Vector3(60, 0, -20)).z < 0f);
        Vector3 ndc = (cam.projectionMatrix * cam.worldToCameraMatrix).MultiplyPoint(wp);
        Check("matrix", Near(ndc.x, 1f, 0.01f) && Near(ndc.y, 1f, 0.01f));
        bool hit = Physics.Raycast(cam.ScreenPointToRay(new Vector3(w * 0.5f, h * 0.5f, 0)), out RaycastHit hh, 100f);
        Check("pick", hit && hh.gameObject.name == "ApiCube" && Near(hh.distance, 8.5f, 0.05f));

        cam.orthographic = true;
        cam.orthographicSize = 5f;
        Vector3 ow = cam.ScreenToWorldPoint(new Vector3(w * 0.75f, h * 0.5f, 3f));
        Check("ortho", Near(ow, new Vector3(60 + 0.5f * 5f * asp, 0, -7)));
        Ray orr = cam.ScreenPointToRay(new Vector3(w * 0.75f, h * 0.5f, 0));
        Check("orthoRay", Near(orr.direction, Vector3.forward) && Near(orr.origin.x, 60 + 0.5f * 5f * asp));
        Check("orthoM", Near(cam.projectionMatrix.m00, 1f / (5f * asp), 1e-4f));
        cam.orthographic = false;
        Check("allCameras", Camera.allCamerasCount >= 1);

        Vector3 a = new Vector3(1, 2, 3), b = new Vector3(4, 5, 6);
        Check("dot", Near(Vector3.Dot(a, b), 32f));
        Check("ops", Near(a + b, new Vector3(5, 7, 9)) && Near(a - b, new Vector3(-3, -3, -3)) && Near(a * 2f, new Vector3(2, 4, 6)));
        Check("norm", Near(new Vector3(3, 4, 0).normalized.magnitude, 1f) && Near(new Vector3(3, 4, 0).magnitude, 5f));
        Check("cross", Near(Vector3.Cross(Vector3.right, Vector3.up), Vector3.forward));
        Check("slerp", Near(Vector3.Slerp(Vector3.right, Vector3.up, 0.5f), new Vector3(0.7071f, 0.7071f, 0f), 0.01f));
        Check("signed", Near(Vector3.SignedAngle(Vector3.forward, Vector3.right, Vector3.up), 90f, 0.01f));
        Check("rot", Near(Quaternion.Euler(0, 90, 0) * Vector3.forward, Vector3.right));
        Check("fromTo", Near(Quaternion.FromToRotation(Vector3.up, Vector3.right) * Vector3.up, Vector3.right));
        Quaternion qa = Quaternion.AngleAxis(30, Vector3.up), qb = Quaternion.AngleAxis(60, Vector3.up);
        Check("qmul", Near((qa * qb) * Vector3.forward, Quaternion.AngleAxis(90, Vector3.up) * Vector3.forward));
        Check("qlerp", Near(Quaternion.Angle(Quaternion.Lerp(Quaternion.identity, qb, 0.5f), qa), 0f, 0.5f));
        Matrix4x4 m = Matrix4x4.TRS(new Vector3(1, 2, 3), Quaternion.Euler(0, 90, 0), new Vector3(2, 2, 2));
        Check("trs", Near(m.MultiplyPoint3x4(new Vector3(1, 0, 0)), new Vector3(1, 2, 1)));
        Check("inv", Near((m.inverse * m).MultiplyPoint3x4(new Vector3(4, 5, 6)), new Vector3(4, 5, 6)));
        var pts = new[] { new Vector3(1, 0, 0), new Vector3(0, 1, 0), new Vector3(0, 0, 1) };
        var outp = new Vector3[3];
        m.MultiplyPoints3x4(pts, outp);
        Check("batch", Near(outp[0], m.MultiplyPoint3x4(pts[0])) && Near(outp[2], m.MultiplyPoint3x4(pts[2])));
        Check("det", Near(m.determinant, 8f, 1e-3f) && m.ValidTRS());
        Plane pl = new Plane(Vector3.up, new Vector3(0, 2, 0));
        bool pr = pl.Raycast(new Ray(Vector3.zero, Vector3.up), out float en);
        Check("plane", pr && Near(en, 2f) && Near(pl.GetDistanceToPoint(new Vector3(0, 5, 0)), 3f));
        var bb = new Bounds(Vector3.zero, new Vector3(2, 2, 2));
        bool bi = bb.IntersectRay(new Ray(new Vector3(-5, 0, 0), Vector3.right), out float bd);
        Check("bounds", bi && Near(bd, 4f) && bb.Contains(Vector3.zero) && !bb.Contains(new Vector3(2.5f, 0, 0)));
        float vel = 0f, cur = 0f;
        for (int i = 0; i < 300; i++) cur = Mathf.SmoothDamp(cur, 10f, ref vel, 0.2f, float.PositiveInfinity, 0.016f);
        Check("smooth", Near(cur, 10f, 0.05f));
        float pn = Mathf.PerlinNoise(1.37f, 2.91f);
        Check("perlin", pn >= 0f && pn <= 1f);
        Color.RGBToHSV(Color.HSVToRGB(0.3f, 0.6f, 0.8f), out float hue, out float sat, out float val);
        Check("hsv", Near(hue, 0.3f) && Near(sat, 0.6f) && Near(val, 0.8f));
        Check("pow2", Mathf.NextPowerOfTwo(100) == 128 && Mathf.ClosestPowerOfTwo(100) == 128 && Mathf.IsPowerOfTwo(64));

        parent = new GameObject("ApiParent");
        childA = new GameObject("ApiA");
        childB = new GameObject("ApiB");
        childA.transform.SetParent(parent.transform);
        childB.transform.SetParent(parent.transform);
        childB.transform.SetAsFirstSibling();
        Check("sibling", parent.transform.GetChild(0).name == "ApiB" && childA.transform.GetSiblingIndex() == 1);
        Check("isChild", childA.transform.IsChildOf(parent.transform) && !parent.transform.IsChildOf(childA.transform));
        Check("find", parent.transform.Find("ApiA") != null);
        childA.AddComponent<Light>();
        Check("inChildren", parent.GetComponentsInChildren<Light>().Length == 1);
        childA.tag = "Player";
        Check("tagList", GameObject.FindGameObjectsWithTag("Player").Length >= 1);
        Check("layers", LayerMask.NameToLayer("Water") == 4 && LayerMask.LayerToName(5) == "UI" && LayerMask.GetMask("Default", "UI") == 33);
        Check("instantiate", Object.Instantiate(childA.GetComponent<Light>()) != null);
        Check("time", Time.fixedTime > 0f && Time.unscaledTime > 0f && Time.realtimeSinceStartup > 0f);
        Check("invoking", IsInvoking("Tick"));
    }

    void Phase2()
    {
        bool running = IsInvoking("Tick");
        CancelInvoke("Tick");
        int at = ticks;
        Check("repeat", running && ticks >= 6 && ticks <= 13);
        Check("cancelled", !IsInvoking("Tick"));
        new GameObject("Api:" + log + "ticks" + at);
    }
}
)API");
    CHECK(engine.RebuildScripts());
    CHECK(engine.Scripts().HasType("PhysicsProbe"));
    CHECK(engine.Scripts().HasType("ApiProbe"));
    CHECK(engine.Scripts().HasType("LauncherProbe"));
    CHECK(engine.Scripts().HasType("QueryProbe"));
    CHECK(engine.OpenScene("Assets/Scenes/Physics.scene"));
    {
        Scene& s = engine.GetScene();
        {
            GameObject* gun = s.Create("Gun");
            static_cast<ScriptComponent*>(gun->AddComponent("Script"))->scriptType = "LauncherProbe";
            GameObject* q = s.Create("Querier");
            static_cast<ScriptComponent*>(q->AddComponent("Script"))->scriptType = "QueryProbe";
            GameObject* api = s.Create("ApiHost");
            static_cast<ScriptComponent*>(api->AddComponent("Script"))->scriptType = "ApiProbe";
        }
        GameObject* ball = s.FindByName("Ball 1");
        CHECK(ball != nullptr);
        if (ball) static_cast<ScriptComponent*>(ball->AddComponent("Script"))->scriptType = "PhysicsProbe";
        GameObject* crate = s.FindByName("Crate 1");
        float crateStartY = crate ? crate->transform->Position().y : 0;
        float ballStartY = ball ? ball->transform->Position().y : 0;

        CHECK(engine.EnterPlay());
        CHECK(engine.Physics().Active());
        for (int i = 0; i < 240; ++i) engine.Tick(1.0f / 60.0f);   // 4 seconds

        ball = s.FindByName("Ball 1");
        crate = s.FindByName("Crate 1");
        float by = ball->transform->Position().y;
        std::printf("ball y: start %.2f -> %.2f ; crate y: start %.2f -> %.2f\n", ballStartY, by, crateStartY, crate->transform->Position().y);
        CHECK(by < ballStartY - 2.0f);            // it fell...
        CHECK(by > 0.2f);                         // ...but did not tunnel through the ground
        CHECK(std::fabs(crate->transform->Position().y - crateStartY) < 0.15f);   // stacked crates stay put
        CHECK(s.FindByName("FirstHit:Ground") != nullptr || s.FindByName("FirstHit:Ball 2") != nullptr ||
              s.FindByName("FirstHit:Crate 1") != nullptr);
        bool ray = false;
        for (GameObject* g : s.Objects()) if (g->name.rfind("RayHit:", 0) == 0) ray = true;
        CHECK(ray);
        std::string queries;
        for (GameObject* g : s.Objects()) if (g->name.rfind("Queries:", 0) == 0) queries = g->name;
        std::printf("%s\n", queries.c_str());
        CHECK(queries == "Queries:2:QA:43:43:2:1:QA:True:True");

        std::string apiLog;
        for (GameObject* g : s.Objects()) if (g->name.rfind("Api:", 0) == 0) apiLog = g->name;
        std::printf("%s\n", apiLog.c_str());
        CHECK(!apiLog.empty());
        CHECK(apiLog.find("=0") == std::string::npos);
        CHECK(apiLog.find("pick=1") != std::string::npos && apiLog.find("repeat=1") != std::string::npos);

        // The shot fired in Start() flew forward (+Z) instead of just dropping.
        GameObject* shot = s.FindByName("Shot");
        CHECK(shot != nullptr);
        if (shot) {
            std::printf("shot z: %.2f (started at 30)\n", shot->transform->Position().z);
            CHECK(shot->transform->Position().z > 33.0f);
        }

        // Impulse from script API through the native bridge.
        Vec3 v0;
        engine.Physics().GetVelocity(ball->id, v0);
        CHECK(engine.Physics().AddForce(ball->id, {5, 0, 0}, ForceMode::Impulse));
        for (int i = 0; i < 10; ++i) engine.Tick(1.0f / 60.0f);
        Vec3 v1;
        engine.Physics().GetVelocity(ball->id, v1);
        CHECK(v1.x > v0.x + 1.0f);
        engine.ExitPlay();
        CHECK(!engine.Physics().Active());
    }

    // ---- 2D physics through the script API (FR-PHY-03) ----------------------------------------
    {
        WriteTextFile(root / "Assets" / "Scripts" / "Physics2DProbe.cs",
                      R"(using PrismEngine;

public class Physics2DProbe : MonoBehaviour
{
    int frame, hits, triggers, exits;
    string first = "none";
    Rigidbody2D rb;
    void Start()
    {
        rb = GetComponent<Rigidbody2D>();
        rb.gravityScale = 1f;
        var box = GetComponent<BoxCollider2D>();
        box.size = new Vector2(1, 1);
        var hook = new GameObject("Hook");
        hook.transform.position = new Vector3(6, 6, 0);
        hook.AddComponent<CircleCollider2D>().radius = 0.25f;
        var hrb = hook.AddComponent<Rigidbody2D>();
        var hinge = hook.AddComponent<HingeJoint2D>();
        hinge.anchor = new Vector2(-1, 0);
        var poly = new GameObject("Poly").AddComponent<PolygonCollider2D>();
        poly.transform.position = new Vector3(-6, 0, 0);
        poly.points = new[] { new Vector2(-1, 0), new Vector2(1, 0), new Vector2(0, 2) };
    }
    void OnCollisionEnter2D(Collision2D c) { if (hits++ == 0) first = c.gameObject.name + ":" + (c.contactCount > 0 && c.GetContact(0).normal.y > 0.5f); }
    void OnTriggerEnter2D(Collider2D other) => triggers++;
    void OnTriggerExit2D(Collider2D other) => exits++;
    void FixedUpdate()
    {
        if (++frame == 90) rb.AddForce(new Vector2(3, 0), ForceMode2D.Impulse);   // after landing
        if (frame != 150) return;
        RaycastHit2D hit = Physics2D.Raycast(new Vector2(transform.position.x, 10), Vector2.down);
        int all = Physics2D.RaycastAll(new Vector2(transform.position.x, 10), Vector2.down, 50f).Length;
        Collider2D? over = Physics2D.OverlapCircle(new Vector2(transform.position.x, transform.position.y), 0.1f);
        RaycastHit2D cc = Physics2D.CircleCast(new Vector2(-6, 5), 0.2f, Vector2.down);
        Physics2D.queriesHitTriggers = true;
        RaycastHit2D trig = Physics2D.Raycast(new Vector2(0, 2.5f), Vector2.right, 1f);
        Physics2D.queriesHitTriggers = false;
        var hook = GameObject.Find("Hook");
        var hinge = hook.GetComponent<HingeJoint2D>();
        float r = (hook.transform.position - new Vector3(5, 6, 0)).magnitude;
        string pts = GameObject.Find("Poly").GetComponent<PolygonCollider2D>().points.Length.ToString();
        new GameObject($"P2D:{hits > 0}:{first}:{triggers}:{exits}:{(hit ? hit.transform.name : "miss")}:{Mathf.RoundToInt(hit.point.y * 10)}:{all}:" +
                       $"{over?.name}:{(cc ? Mathf.RoundToInt(cc.distance * 10) : -1)}:{(trig ? trig.collider.name : "none")}:{Mathf.RoundToInt(r * 10)}:" +
                       $"{hinge.connectedBody == null}:{pts}:{transform.position.x > 0.3f}:{Physics2D.gravity.y:0.00}:{rb.mass:0.0}");
    }
}
)");
        CHECK(engine.RebuildScripts());
        CHECK(engine.Scripts().HasType("Physics2DProbe"));
        engine.NewScene("Physics2D");
        Scene& s = engine.GetScene();
        GameObject* ground = s.Create("Floor");
        ground->transform->localPosition = {0, -0.5f, 0};
        static_cast<BoxCollider2D*>(ground->AddComponent("BoxCollider2D"))->size = {60, 1};
        GameObject* gate = s.Create("Gate");
        gate->transform->localPosition = {0, 2.5f, 0};
        auto* gc = static_cast<BoxCollider2D*>(gate->AddComponent("BoxCollider2D"));
        gc->size = {0.4f, 0.4f};
        gc->isTrigger = true;
        GameObject* hero = s.Create("Hero");
        hero->transform->localPosition = {0, 4, 0};
        hero->AddComponent("BoxCollider2D");
        hero->AddComponent("Rigidbody2D");
        static_cast<ScriptComponent*>(hero->AddComponent("Script"))->scriptType = "Physics2DProbe";
        CHECK(engine.EnterPlay());
        CHECK(engine.Physics2D().Active());
        for (int i = 0; i < 200; ++i) engine.Tick(1.0f / 60.0f);
        std::string p2d;
        for (GameObject* g : s.Objects()) if (g->name.rfind("P2D:", 0) == 0) p2d = g->name;
        std::printf("%s\n", p2d.c_str());
        // Hit the floor from above; passed through the gate trigger; ray hits the hero's top (y 1.0); hero + floor;
        // circle cast stops on the triangle's apex (5 - 2 - 0.2 = 2.8); the hinge keeps its 1 m radius; impulse moved it right.
        CHECK(p2d == "P2D:True:Floor:True:1:1:Hero:10:2:Hero:28:Gate:10:True:3:True:-9.81:1.0");
        engine.ExitPlay();
        CHECK(!engine.Physics2D().Active());
    }

    // ---- tilemaps through the script API (FR-2D-02) -------------------------------------------
    {
        auto& db = AssetDatabase::Get();
        fs::create_directories(root / "Assets" / "Tiles", ec);
        WriteTextFile(root / "Assets" / "Tiles" / "Wall.tile", R"({"format":"prism.tile","kind":"tile","frames":[2],"collider":"grid"})");
        db.Refresh();
        std::string wallRef = db.RefFromPath("Assets/Tiles/Wall.tile");
        CHECK(!wallRef.empty());
        WriteTextFile(root / "Assets" / "Scripts" / "TileProbe.cs",
                      R"(using PrismEngine;
using PrismEngine.Tilemaps;

public class TileProbe : MonoBehaviour
{
    public TileBase wall;
    public Tilemap map;
    int frame;
    void Start()
    {
        map.BoxFill(Vector3Int.zero, wall, -5, -1, 5, -1);                 // floor (-5..5, -1)
        Tile deco = Tile.Create("builtin:white", 1, 1, 0, Tile.ColliderType.None, Color.green);
        map.SetTile(new Vector3Int(0, 3, 0), deco);
        map.SetTiles(new[] { new Vector3Int(10, 0, 0), new Vector3Int(11, 0, 0) }, new TileBase[] { wall, wall });
        map.SetColor(new Vector3Int(10, 0, 0), Color.red);
        map.SetTileOrientation(new Vector3Int(11, 0, 0), 1, true);
        var ball = new GameObject("TileBall");
        ball.transform.position = new Vector3(0.5f, 4, 0);
        ball.AddComponent<CircleCollider2D>().radius = 0.25f;
        ball.AddComponent<Rigidbody2D>();
    }
    void FixedUpdate()
    {
        if (++frame != 60) return;
        var b = map.cellBounds;
        Vector3Int c = map.WorldToCell(new Vector3(-2.5f, -0.5f, 0));
        Vector3 w = map.GetCellCenterWorld(new Vector3Int(2, 3, 0));
        var o = map.GetTileOrientation(new Vector3Int(11, 0, 0));
        var g = map.GetTile(new Vector3Int(0, 3, 0)) as Tile;
        float y = GameObject.Find("TileBall").transform.position.y;
        string s = $"T:{map.GetTile(new Vector3Int(-5, -1, 0))?.name}:{map.HasTile(new Vector3Int(6, -1, 0))}:{map.GetUsedTilesCount()}:" +
                   $"{b.xMin},{b.yMin},{b.size.x},{b.size.y}:{c.x},{c.y}:{w.x:0.0},{w.y:0.0}:{map.GetColor(new Vector3Int(10, 0, 0)).g:0}:" +
                   $"{o.quarterTurns}{o.flipX}:{g?.colliderType}:{(wall as Tile)?.colliderType}:{layoutOk()}:{Mathf.RoundToInt(y * 100)}";
        map.FloodFill(new Vector3Int(0, 0, 0), wall);    // empty area inside the used bounds
        map.SwapTile(wall, g);
        s += $":{map.GetUsedTilesCount()}:{map.GetTile(new Vector3Int(-5, -1, 0))?.name}";
        new GameObject(s);
    }
    bool layoutOk() => map.layoutGrid != null && map.cellLayout == GridLayout.CellLayout.Rectangle && map.cellSize.x == 1f;
}
)");
        CHECK(engine.RebuildScripts());
        CHECK(engine.Scripts().HasType("TileProbe"));
        {
            auto& tf = engine.Scripts().Describe("TileProbe");
            CHECK(tf.size() == 2 && tf[0].type == "asset" && tf[0].assetType == "Tile" && tf[1].type == "ref");
        }
        engine.NewScene("Tiles");
        Scene& s = engine.GetScene();
        GameObject* gridGo = s.Create("Grid");
        gridGo->AddComponent("Grid");
        GameObject* mapGo = s.Create("Walls");
        mapGo->transform->SetParent(gridGo->transform, false);
        mapGo->AddComponent("Tilemap");
        mapGo->AddComponent("TilemapRenderer");
        mapGo->AddComponent("TilemapCollider2D");
        GameObject* probe = s.Create("Probe");
        auto* sc = static_cast<ScriptComponent*>(probe->AddComponent("Script"));
        sc->scriptType = "TileProbe";
        sc->fields = {{"wall", {{"$asset", wallRef}}}, {"map", {{"$ref", mapGo->id}}}};
        CHECK(engine.EnterPlay());
        for (int i = 0; i < 100; ++i) engine.Tick(1.0f / 60.0f);
        std::string t;
        for (GameObject* g : s.Objects()) if (g->name.rfind("T:", 0) == 0) t = g->name;
        std::printf("%s\n", t.c_str());
        // The ball rests on the floor: top of row -1 is y 0, radius 0.25. Flood fill covers (-6..12) x (-2..4) minus 14 painted.
        CHECK(t == "T:Wall:False:14:-5,-1,17,5:-3,-1:2.5,3.5:0:1True:None:Grid:True:25:133:Runtime Tile");
        engine.ExitPlay();
        GameObject* walls = engine.GetScene().FindByName("Walls");   // the scene was rebuilt from the play-mode snapshot
        CHECK(walls && walls->GetComponent<Tilemap>() && walls->GetComponent<Tilemap>()->CellCount() == 0);   // edits rolled back
    }

    // ---- UI Toolkit from scripts (FR-UIS-02): UIDocument, queries, events, controls built in code ---------------
    {
        auto& db = AssetDatabase::Get();
        fs::create_directories(root / "Assets" / "UI", ec);
        WriteTextFile(root / "Assets" / "UI" / "Menu.uss", ".menu { padding: 10px; } .card { border-radius: 4px; }");
        WriteTextFile(root / "Assets" / "UI" / "Menu.uxml", R"(<ui:UXML xmlns:ui="UnityEngine.UIElements">
    <ui:Style src="Menu.uss" />
    <ui:VisualElement name="menu" class="menu">
        <ui:Label name="title" text="Main menu" />
        <ui:Button name="play" text="Play" style="width: 120px; height: 30px;" />
        <ui:TextField name="player" label="Player" />
    </ui:VisualElement>
</ui:UXML>)");
        db.Refresh();
        std::string uxmlRef = db.RefFromPath("Assets/UI/Menu.uxml");
        CHECK(!uxmlRef.empty() && db.FindByPath("Assets/UI/Menu.uxml")->type == AssetType::VisualTreeAsset);
        WriteTextFile(root / "Assets" / "Scripts" / "UIProbe.cs", R"(using System.Collections.Generic;
using PrismEngine;
using PrismEngine.UIElements;

public class UIProbe : MonoBehaviour
{
    public UIDocument doc;
    int clicks, rootClicks, frame, trickles;
    string changed = "";
    void Start()
    {
        VisualElement root = doc.rootVisualElement;
        root.Q<Button>("play").clicked += () => clicks++;
        root.RegisterCallback<ClickEvent>(e => rootClicks++);                                   // the button stops propagation
        root.RegisterCallback<PointerDownEvent>(e => trickles++, TrickleDown.TrickleDown);     // trickle-down sees every press
        root.Q<TextField>("player").RegisterValueChangedCallback(e => changed = e.newValue);
        var box = new VisualElement { name = "box" };
        box.AddToClassList("card");
        box.style.width = 120;
        box.style.height = 40;
        box.style.backgroundColor = Color.red;
        root.Q("menu").Add(box);
        var items = new List<string> { "alpha", "beta", "gamma" };
        var list = new ListView(items, 20, () => new Label(), (e, i) => ((Label)e).text = "item " + items[i]);
        list.name = "list";
        list.style.height = 70;
        root.Q("menu").Add(list);
    }
    void Update()
    {
        if (++frame != 20) return;
        VisualElement root = doc.rootVisualElement;
        var labels = root.Q<ListView>("list").Query<Label>().ToList();
        string firstRow = labels.Count > 0 ? labels[0].text : "none";
        float boxW = root.Q("box").layout.width;
        var title = root.Q<Label>("title");
        bool hasCard = root.Q(className: "card") != null;
        new GameObject($"UI:{clicks}:{rootClicks}:{trickles}:{changed}:{boxW}:{firstRow}:{title.text}:{hasCard}:{root.Q<TextField>("player").value}");
    }
}
)");
        CHECK(engine.RebuildScripts());
        CHECK(engine.Scripts().HasType("UIProbe"));
        engine.NewScene("UIScene");
        Scene& s = engine.GetScene();
        GameObject* uiGo = s.Create("UI");
        auto* doc = static_cast<UIDocument*>(uiGo->AddComponent("UIDocument"));
        doc->sourceAsset = uxmlRef;
        doc->scaleMode = 0;
        GameObject* probe = s.Create("UIProbeHost");
        auto* sc = static_cast<ScriptComponent*>(probe->AddComponent("Script"));
        sc->scriptType = "UIProbe";
        sc->fields = {{"doc", {{"$ref", uiGo->id}}}};
        CHECK(engine.EnterPlay());
        for (int i = 0; i < 3; ++i) engine.Tick(1.0f / 60.0f);
        GameObject* uiNow = s.FindByName("UI");
        uitk::Panel* panel = uiNow ? engine.UI().Documents().PanelFor(uiNow->GetComponent<UIDocument>()->id) : nullptr;
        CHECK(panel != nullptr);
        if (panel) {
            uitk::VisualElement* play = panel->Root()->Q("play");
            uitk::VisualElement* player = panel->Root()->Q("player");
            CHECK(play && player);
            if (play && player) {
                uitk::Rect b = play->WorldBound();
                Vec2 c{b.x + b.w * 0.5f, b.y + b.h * 0.5f};
                panel->PointerMove(c);
                panel->PointerDown(c, 0);
                panel->PointerUp(c, 0);
                auto* tf = static_cast<uitk::TextField*>(player);
                uitk::Rect ib = tf->input->WorldBound();
                Vec2 ic{ib.x + 4, ib.y + ib.h * 0.5f};
                panel->PointerDown(ic, 0);
                panel->PointerUp(ic, 0);
                for (char ch : std::string("Ada")) panel->TextInput((uint32_t)ch);
            }
        }
        for (int i = 0; i < 20; ++i) engine.Tick(1.0f / 60.0f);
        std::string ui;
        for (GameObject* g : s.Objects()) if (g->name.rfind("UI:", 0) == 0) ui = g->name;
        std::printf("%s\n", ui.c_str());
        // The button click stops at the button; the root sees only the click on the text field. 2 presses trickled
        // through the root, typed text, the C#-built box and list.
        CHECK(ui == "UI:1:1:2:Ada:120:item alpha:Main menu:True:Ada");
        engine.ExitPlay();
        for (const char* n : {"UIProbeHost", "UI"})   // later sections reuse this scene
            if (GameObject* g = engine.GetScene().FindByName(n)) engine.GetScene().DestroyImmediate(g);
    }

    // ---- animation through the script API ---------------------------------------------------
    {
        auto& db = AssetDatabase::Get();
        fs::create_directories(root / "Assets" / "Anim", ec);
        auto clipJson = [](float y) {
            return Json::parse(R"({"format":"prism.animation","version":1,"loop":true,"curves":[
                {"path":"","component":"Transform","property":"localPosition.y","keys":[[0,)" + std::to_string(y) + R"(,2],[1,)" + std::to_string(y) + R"(,2]]}]})");
        };
        WriteTextFile(root / "Assets" / "Anim" / "IdleClip.anim", clipJson(0.0f).dump());
        WriteTextFile(root / "Assets" / "Anim" / "WalkClip.anim", clipJson(3.0f).dump());
        db.Refresh();
        std::string idle = db.RefFromPath("Assets/Anim/IdleClip.anim"), walk = db.RefFromPath("Assets/Anim/WalkClip.anim");
        Json ctl = Json::parse(R"({"format":"prism.controller","version":1,"defaultState":"Idle",
            "parameters":[{"name":"speed","type":"Float","default":0}],
            "states":[{"name":"Idle","clip":")" + idle + R"(","speed":1},{"name":"Walk","clip":")" + walk + R"(","speed":1}],
            "transitions":[{"from":"Idle","to":"Walk","hasExitTime":false,"duration":0.1,
                "conditions":[{"param":"speed","mode":"Greater","value":0.5}]}]})");
        WriteTextFile(root / "Assets" / "Anim" / "Hero.controller", ctl.dump());
        db.Refresh();
        std::string heroRef = db.RefFromPath("Assets/Anim/Hero.controller");

        WriteTextFile(root / "Assets" / "Scripts" / "AnimProbe.cs",
                      R"(using PrismEngine;

public class AnimProbe : MonoBehaviour
{
    Animator anim;
    bool reported;
    void Start()
    {
        anim = GetComponent<Animator>();
        anim.SetFloat("speed", 1f);
        Debug.Log("AnimProbe state at start: '" + anim.currentStateName + "'");
    }
    void Update()
    {
        if (!reported && anim.currentStateName == "Walk" && !anim.isInTransition)
        {
            reported = true;
            new GameObject("AnimState:Walk:" + anim.GetFloat("speed"));
        }
    }
}
)");
        CHECK(engine.RebuildScripts());
        CHECK(engine.Scripts().HasType("AnimProbe"));

        Scene& s = engine.GetScene();
        GameObject* hero = s.Create("AnimHero");
        auto* an = static_cast<Animator*>(hero->AddComponent("Animator"));
        an->controller = heroRef;
        static_cast<ScriptComponent*>(hero->AddComponent("Script"))->scriptType = "AnimProbe";

        CHECK(engine.EnterPlay());
        for (int i = 0; i < 40; ++i) engine.Tick(1.0f / 60.0f);
        {
            std::string st;
            float nt = 0, sp = -1;
            bool have = engine.Animation().CurrentState(an->id, st, nt);
            engine.Animation().GetFloat(an->id, "speed", sp);
            std::printf("animator id=%u: have=%d state=%s t=%.2f speed=%.2f transition=%d y=%.2f ctl=%s\n", an->id, have, st.c_str(), nt, sp,
                        engine.Animation().IsInTransition(an->id), hero->transform->localPosition.y, an->controller.c_str());
        }
        bool reported = false;
        for (GameObject* g : s.Objects()) if (g->name.rfind("AnimState:Walk", 0) == 0) reported = true;
        CHECK(reported);
        GameObject* h = s.FindByName("AnimHero");
        CHECK(h && Near(h->transform->localPosition.y, 3.0f, 0.01f));
        engine.ExitPlay();
        CHECK(Near(s.FindByName("AnimHero")->transform->localPosition.y, 0.0f, 0.01f));   // pose is not kept after Stop
        std::printf("animation: Animator script API verified\n");
    }

    // ---- UI through the script API --------------------------------------------------------------
    {
        WriteTextFile(root / "Assets" / "Scripts" / "UiProbe.cs",
                      R"(using PrismEngine;
using PrismEngine.UI;

public class UiProbe : MonoBehaviour
{
    int clicks;
    void Start()
    {
        var canvasGo = new GameObject("ProbeCanvas");
        canvasGo.AddComponent<Canvas>();

        var b = new GameObject("ProbeButton");
        b.transform.SetParent(canvasGo.transform);
        var rt = b.AddComponent<RectTransform>();
        rt.sizeDelta = new Vector2(200, 80);
        rt.anchoredPosition = new Vector2(0, 0);
        b.AddComponent<Image>().color = Color.red;
        var btn = b.AddComponent<Button>();
        btn.onClick += () => { clicks++; new GameObject("UiClick:" + clicks); };

        var t = new GameObject("ProbeLabel");
        t.transform.SetParent(b.transform);
        t.AddComponent<RectTransform>().sizeDelta = new Vector2(200, 80);
        var text = t.AddComponent<Text>();
        text.text = "Click me";
        text.alignment = TextAnchor.MiddleCenter;
    }

    void Update()
    {
        if (EventSystem.isPointerOverGameObject && GameObject.Find("OverUI") == null) new GameObject("OverUI");
    }
}
)");
        CHECK(engine.RebuildScripts());
        CHECK(engine.Scripts().HasType("UiProbe"));

        Scene& s = engine.GetScene();
        GameObject* host = s.Create("UiHost");
        static_cast<ScriptComponent*>(host->AddComponent("Script"))->scriptType = "UiProbe";

        engine.screenWidth = 800;
        engine.screenHeight = 600;
        engine.inputOrigin = {0, 0};
        engine.inputEnabled = true;
        CHECK(engine.EnterPlay());
        for (int i = 0; i < 3; ++i) engine.Tick(1.0f / 60.0f);
        CHECK(s.FindByName("ProbeButton") != nullptr);
        CHECK(s.FindByName("ProbeLabel") != nullptr);
        CHECK(s.FindByName("UiClick:1") == nullptr);

        // Real window messages: move onto the button (centre of an 800x600 canvas), press, release.
        auto lparam = [](int x, int y) { return (intptr_t)(((y & 0xFFFF) << 16) | (x & 0xFFFF)); };
        Input::OnMessage(WM_MOUSEMOVE, 0, lparam(400, 300));
        engine.Tick(1.0f / 60.0f);
        Input::NewFrame();
        Input::OnMessage(WM_LBUTTONDOWN, MK_LBUTTON, lparam(400, 300));
        engine.Tick(1.0f / 60.0f);
        Input::NewFrame();
        Input::OnMessage(WM_LBUTTONUP, 0, lparam(400, 300));
        engine.Tick(1.0f / 60.0f);
        Input::NewFrame();
        engine.Tick(1.0f / 60.0f);
        CHECK(s.FindByName("UiClick:1") != nullptr);
        CHECK(s.FindByName("OverUI") != nullptr);

        // A click on the empty area does nothing.
        Input::OnMessage(WM_MOUSEMOVE, 0, lparam(20, 20));
        engine.Tick(1.0f / 60.0f);
        Input::NewFrame();
        Input::OnMessage(WM_LBUTTONDOWN, MK_LBUTTON, lparam(20, 20));
        engine.Tick(1.0f / 60.0f);
        Input::NewFrame();
        Input::OnMessage(WM_LBUTTONUP, 0, lparam(20, 20));
        engine.Tick(1.0f / 60.0f);
        Input::NewFrame();
        CHECK(s.FindByName("UiClick:2") == nullptr);
        engine.ExitPlay();
        std::printf("ui: script events verified\n");
    }

    // ---- HTTP client (FR-NET-05): a local test server, file:// textures, coroutines and await -------------------
    {
        WSADATA wsa;
        WSAStartup(MAKEWORD(2, 2), &wsa);
        SOCKET listener = socket(AF_INET, SOCK_STREAM, IPPROTO_TCP);
        sockaddr_in addr{};
        addr.sin_family = AF_INET;
        addr.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
        addr.sin_port = 0;
        bind(listener, (sockaddr*)&addr, sizeof(addr));
        int alen = sizeof(addr);
        getsockname(listener, (sockaddr*)&addr, &alen);
        int port = ntohs(addr.sin_port);
        listen(listener, 8);
        std::atomic<bool> stop{false};
        std::thread server([&] {
            while (!stop) {
                fd_set set;
                FD_ZERO(&set);
                FD_SET(listener, &set);
                timeval tv{0, 50000};
                if (select(0, &set, nullptr, nullptr, &tv) <= 0) continue;
                SOCKET c = accept(listener, nullptr, nullptr);
                if (c == INVALID_SOCKET) continue;
                std::string req;
                char buf[4096];
                size_t headerEnd = std::string::npos, need = 0;
                while (true) {
                    int n = recv(c, buf, sizeof(buf), 0);
                    if (n <= 0) break;
                    req.append(buf, n);
                    if (headerEnd == std::string::npos && (headerEnd = req.find("\r\n\r\n")) != std::string::npos) {
                        size_t cl = req.find("Content-Length: ");
                        need = headerEnd + 4 + (cl != std::string::npos && cl < headerEnd ? std::strtoul(req.c_str() + cl + 16, nullptr, 10) : 0);
                    }
                    if (headerEnd != std::string::npos && req.size() >= need) break;
                }
                std::string path = req.substr(req.find(' ') + 1);
                path = path.substr(0, path.find(' '));
                std::string body = headerEnd != std::string::npos ? req.substr(headerEnd + 4) : "";
                std::string status = "200 OK", out, extra;
                if (path == "/hello") { out = "hi there"; extra = "X-Test: yes\r\n"; }
                else if (path == "/echo") {
                    size_t ct = req.find("Content-Type: ");
                    out = body + "|" + (ct != std::string::npos ? req.substr(ct + 14, req.find("\r\n", ct) - ct - 14) : "");
                }
                else { status = "404 Not Found"; out = "nope"; }
                std::string resp = "HTTP/1.1 " + status + "\r\nContent-Length: " + std::to_string(out.size()) + "\r\n" + extra + "Connection: close\r\n\r\n" + out;
                send(c, resp.data(), (int)resp.size(), 0);
                shutdown(c, SD_SEND);
                closesocket(c);
            }
        });
        // 2x2 image: top row red, bottom row green (textures store the bottom row first).
        uint8_t px[16] = {255, 0, 0, 255, 255, 0, 0, 255, 0, 255, 0, 255, 0, 255, 0, 255};
        fs::path png = root / "Library" / "web-test.png";
        SavePng(png, 2, 2, px);
        std::string base = "http://127.0.0.1:" + std::to_string(port);
        std::string pngUrl = "file:///" + Narrow(png.generic_wstring());
        WriteTextFile(root / "Assets" / "Scripts" / "WebProbe.cs", std::string(R"(using System.Collections;
using PrismEngine;
using PrismEngine.Networking;

public class WebProbe : MonoBehaviour
{
    const string Base = ")") + base + R"(";
    const string Png = ")" + pngUrl + R"(";
    void Start() { StartCoroutine(Run()); Await(); }

    IEnumerator Run()
    {
        var get = WebRequest.Get(Base + "/hello");
        yield return get.SendWebRequest();
        new GameObject("GET:" + get.result + ":" + get.responseCode + ":" + get.downloadHandler.text + ":" + get.GetResponseHeader("x-test"));
        var post = WebRequest.Post(Base + "/echo", "{\"a\":1}", "application/json");
        yield return post.SendWebRequest();
        new GameObject("POST:" + post.downloadHandler.text);
        var form = new WWWForm();
        form.AddField("name", "Ada Lovelace");
        form.AddField("n", 3);
        var fp = WebRequest.Post(Base + "/echo", form);
        yield return fp.SendWebRequest();
        new GameObject("FORM:" + fp.downloadHandler.text);
        var nf = WebRequest.Get(Base + "/missing");
        yield return nf.SendWebRequest();
        new GameObject("404:" + nf.result + ":" + nf.responseCode + ":" + nf.downloadHandler.text);
        var tex = WebRequestTexture.GetTexture(Png);
        yield return tex.SendWebRequest();
        Texture2D t = DownloadHandlerTexture.GetContent(tex);
        new GameObject("TEX:" + tex.result + ":" + t.width + "x" + t.height + ":" + (t.GetPixel(0, 0).g > 0.9f ? "bottomGreen" : "?") + ":" + (t.GetPixel(0, 1).r > 0.9f ? "topRed" : "?"));
        var bad = WebRequest.Get("http://127.0.0.1:1/");
        bad.timeout = 5;
        yield return bad.SendWebRequest();
        new GameObject("CONN:" + bad.result);
        var notImage = WebRequestTexture.GetTexture(Base + "/hello");
        yield return notImage.SendWebRequest();
        new GameObject("DATA:" + notImage.result);
    }

    async void Await()
    {
        var r = WebRequest.Get(Base + "/hello");
        await r.SendWebRequest();
        new GameObject("AWAIT:" + r.downloadHandler.text);
    }
}
)");
        CHECK(engine.RebuildScripts());
        Scene& s = engine.GetScene();
        GameObject* host = s.Create("WebHost");
        static_cast<ScriptComponent*>(host->AddComponent("Script"))->scriptType = "WebProbe";
        CHECK(engine.EnterPlay());
        for (int i = 0; i < 2000 && !s.FindByName("DATA:DataProcessingError") && !s.FindByName("DATA:Success"); ++i) {
            engine.Tick(1.0f / 60.0f);
            Sleep(2);
        }
        for (int i = 0; i < 20; ++i) engine.Tick(1.0f / 60.0f);
        CHECK(s.FindByName("GET:Success:200:hi there:yes") != nullptr);
        CHECK(s.FindByName("POST:{\"a\":1}|application/json") != nullptr);
        CHECK(s.FindByName("FORM:name=Ada%20Lovelace&n=3|application/x-www-form-urlencoded") != nullptr);
        CHECK(s.FindByName("404:ProtocolError:404:nope") != nullptr);
        CHECK(s.FindByName("TEX:Success:2x2:bottomGreen:topRed") != nullptr);
        CHECK(s.FindByName("CONN:ConnectionError") != nullptr);
        CHECK(s.FindByName("DATA:DataProcessingError") != nullptr);
        CHECK(s.FindByName("AWAIT:hi there") != nullptr);
        engine.ExitPlay();
        stop = true;
        server.join();
        closesocket(listener);
        WSACleanup();
        std::printf("http client: verified\n");
    }

    // ---- playables (FR-ANM-04): clip / mixer / layer mixer / script playables, outputs, time modes -------------
    {
        fs::create_directories(root / "Assets" / "Anim");
        WriteTextFile(root / "Assets" / "Anim" / "MoveX.anim", R"({"format": "prism.animation", "version": 1, "name": "MoveX", "loop": false,
  "curves": [{"path": "", "component": "Transform", "property": "localPosition.x", "keys": [[0, 0, 1], [1, 10, 1]]}]})");
        WriteTextFile(root / "Assets" / "Anim" / "MoveY.anim", R"({"format": "prism.animation", "version": 1, "name": "MoveY", "loop": true,
  "curves": [{"path": "", "component": "Transform", "property": "localPosition.y", "keys": [[0, 0, 1], [1, 4, 1]]}]})");
        AssetDatabase::Get().Refresh();
        WriteTextFile(root / "Assets" / "Scripts" / "PlayableProbe.cs", R"(using PrismEngine;
using PrismEngine.Playables;
using PrismEngine.Animations;

public class Counter : PlayableBehaviour
{
    public int plays, prepares, processes;
    public object data;
    public override void OnBehaviourPlay(Playable p, FrameData info) { plays++; }
    public override void PrepareFrame(Playable p, FrameData info) { prepares++; }
    public override void ProcessFrame(Playable p, FrameData info, object playerData) { processes++; data = playerData; }
}

public class PlayableProbe : MonoBehaviour
{
    PlayableGraph auto;
    AnimationClipPlayable autoClip;
    int frame;
    void Start()
    {
        var x = AnimationClip.Find("Assets/Anim/MoveX.anim");
        var y = AnimationClip.Find("Assets/Anim/MoveY.anim");
        new GameObject("Clips:" + x.length + ":" + x.isLooping + ":" + y.isLooping);
        var target = new GameObject("Puppet").AddComponent<Animator>();

        // Manual evaluation of a mixer: half of each clip at t = 0.5.
        var g = PlayableGraph.Create("Manual");
        g.SetTimeUpdateMode(DirectorUpdateMode.Manual);
        var mixer = AnimationMixerPlayable.Create(g, 2);
        var a = AnimationClipPlayable.Create(g, x);
        var b = AnimationClipPlayable.Create(g, y);
        g.Connect(a, 0, mixer, 0);
        g.Connect(b, 0, mixer, 1);
        mixer.SetInputWeight(0, 0.5f);
        mixer.SetInputWeight(1, 0.5f);
        a.SetTime(0.5);
        b.SetTime(0.5);
        var output = AnimationPlayableOutput.Create(g, "Anim", target);
        output.SetSourcePlayable(mixer);
        g.Evaluate();
        var p = target.transform.localPosition;
        new GameObject("Mix:" + Mathf.RoundToInt(p.x * 10) + ":" + Mathf.RoundToInt(p.y * 10));

        // Layer mixer: an additive layer adds MoveY on top of MoveX.
        target.transform.localPosition = Vector3.zero;
        var layers = AnimationLayerMixerPlayable.Create(g, 2);
        var a2 = AnimationClipPlayable.Create(g, x);
        var b2 = AnimationClipPlayable.Create(g, y);
        a2.SetTime(1.0);
        b2.SetTime(0.25);
        g.Connect(a2, 0, layers, 0);
        g.Connect(b2, 0, layers, 1);
        layers.SetInputWeight(0, 1f);
        layers.SetInputWeight(1, 1f);
        layers.SetLayerAdditive(1, true);
        output.SetSourcePlayable(layers);
        g.Evaluate();
        p = target.transform.localPosition;
        new GameObject("Layers:" + Mathf.RoundToInt(p.x * 10) + ":" + Mathf.RoundToInt(p.y * 10));

        // Script playable under a script output gets the output's user data.
        var script = ScriptPlayable<Counter>.Create(g);
        var so = ScriptPlayableOutput.Create(g, "Script");
        so.SetSourcePlayable(script);
        so.SetUserData("payload");
        g.Play();
        g.Evaluate(0.1f);
        g.Evaluate(0.1f);
        var c = script.GetBehaviour();
        new GameObject("Script:" + c.plays + ":" + c.prepares + ":" + c.processes + ":" + c.data);
        g.Destroy();
        new GameObject("Destroyed:" + g.IsValid());

        // Game-time graph: the clip plays by itself and stops at its end (non-looping).
        target.transform.localPosition = Vector3.zero;
        autoClip = AnimationPlayableUtilities.PlayClip(target, x, out auto);
    }

    void Update()
    {
        frame++;
        if (frame == 40)
        {
            var t = GameObject.Find("Puppet").transform.localPosition;
            new GameObject("Auto:" + Mathf.RoundToInt(t.x) + ":" + autoClip.IsDone() + ":" + auto.IsDone());
            auto.Destroy();
        }
    }
}
)");
        CHECK(engine.RebuildScripts());
        Scene& s = engine.GetScene();
        GameObject* host = s.Create("PlayableHost");
        static_cast<ScriptComponent*>(host->AddComponent("Script"))->scriptType = "PlayableProbe";
        CHECK(engine.EnterPlay());
        for (int i = 0; i < 45; ++i) engine.Tick(1.0f / 30.0f);
        CHECK(s.FindByName("Clips:1:False:True") != nullptr);
        CHECK(s.FindByName("Mix:25:10") != nullptr);       // x: 5 * 0.5, y: 2 * 0.5
        CHECK(s.FindByName("Layers:100:10") != nullptr);   // x: 10, y: +1 (additive, from 0 at t = 0)
        CHECK(s.FindByName("Script:1:2:2:payload") != nullptr);
        CHECK(s.FindByName("Destroyed:False") != nullptr);
        CHECK(s.FindByName("Auto:10:True:True") != nullptr);
        GameObject* puppet = s.FindByName("Puppet");
        CHECK(puppet && !engine.Animation().IsSuspended(puppet->id));   // destroying the graph releases the Animator
        engine.ExitPlay();
        std::printf("playables: verified\n");
    }

    // ---- timeline (FR-ANM-05): animation, activation, signal and custom tracks; edit-mode preview ----------------
    {
        std::string moveX = AssetDatabase::Get().RefFromPath("Assets/Anim/MoveX.anim");
        CHECK(!moveX.empty());
        WriteTextFile(root / "Assets" / "Anim" / "Intro.timeline", std::string(R"({"format": "prism.timeline", "version": 1, "frameRate": 60, "tracks": [
  {"id": 1, "type": "Animation", "name": "Move", "clips": [{"start": 0, "duration": 1, "asset": ")") + moveX + R"("}]},
  {"id": 2, "type": "Activation", "name": "Show", "postPlayback": "Inactive", "clips": [{"start": 0.5, "duration": 0.5}]},
  {"id": 3, "type": "Signal", "name": "Signals", "markers": [{"time": 0.75, "name": "Boom", "method": "OnBoom", "parameter": "bang"}]},
  {"id": 4, "type": "ScaleTrack", "name": "Scale", "clips": [{"start": 0, "duration": 2, "data": {"scale": 3}}]}
]})");
        AssetDatabase::Get().Refresh();
        WriteTextFile(root / "Assets" / "Scripts" / "TimelineProbe.cs", R"(using PrismEngine;
using PrismEngine.Playables;
using PrismEngine.Timeline;

public class ScaleClip : PlayableAsset
{
    public float scale = 1;
    public override Playable CreatePlayable(PlayableGraph g, GameObject owner)
    {
        var p = ScriptPlayable<ScaleBehaviour>.Create(g);
        p.GetBehaviour().scale = scale;
        return p;
    }
}
public class ScaleBehaviour : PlayableBehaviour
{
    public float scale;
    public override void ProcessFrame(Playable p, FrameData info, object data)
    {
        if (data is Transform t && info.weight > 0) t.localScale = Vector3.one * scale;
    }
}
[TrackClipType(typeof(ScaleClip))]
[TrackBindingType(typeof(Transform))]
public class ScaleTrack : TrackAsset { }

public class Receiver : MonoBehaviour
{
    void OnBoom(string p) { new GameObject("Boom:" + p + ":" + Mathf.RoundToInt((float)GameObject.Find("Director").GetComponent<PlayableDirector>().time * 100)); }
}

public class TimelineProbe : MonoBehaviour
{
    int frame;
    GameObject flag, puppet;
    void Start() { flag = GameObject.Find("Flag"); puppet = GameObject.Find("Puppet2"); }
    void Update()
    {
        frame++;
        var d = GameObject.Find("Director").GetComponent<PlayableDirector>();
        if (frame == 20)
        {
            float x = puppet.transform.localPosition.x;   // the timeline is at about 0.63 s here (it updates after Update)
            new GameObject("T20:" + (x > 5.5f && x < 7.5f) + ":" + (flag != null && flag.activeSelf) + ":" + puppet.transform.localScale.x + ":" + d.state + ":" + d.duration);
        }
        if (frame == 70)
            new GameObject("T70:" + flag.activeSelf + ":" + d.state + ":" + d.time);
    }
}
)");
        CHECK(engine.RebuildScripts());
        Scene& s = engine.GetScene();
        GameObject* puppet = s.Create("Puppet2");
        puppet->AddComponent("Animator");
        GameObject* flag = s.Create("Flag");
        flag->SetActive(false);
        GameObject* dirGo = s.Create("Director");
        auto* dir = static_cast<PlayableDirector*>(dirGo->AddComponent("PlayableDirector"));
        dir->timeline = AssetDatabase::Get().RefFromPath("Assets/Anim/Intro.timeline");
        dir->wrapMode = 2;   // None: stop at the end
        dir->bindings = Json::object({{"1", Json::object({{"$ref", puppet->id}})}, {"2", Json::object({{"$ref", flag->id}})},
                                      {"3", Json::object({{"$ref", dirGo->id}})}, {"4", Json::object({{"$ref", puppet->id}})}});
        static_cast<ScriptComponent*>(dirGo->AddComponent("Script"))->scriptType = "Receiver";
        GameObject* probe = s.Create("TimelineHost");
        static_cast<ScriptComponent*>(probe->AddComponent("Script"))->scriptType = "TimelineProbe";

        // Edit-mode preview at t = 0.75: half way through the move, flag shown.
        engine.Scripts().Call(Json::object({{"cmd", "timelinePreview"}, {"director", dir->id}, {"time", 0.75}}));
        CHECK(std::fabs(puppet->transform->localPosition.x - 7.5f) < 0.01f);
        CHECK(flag->ActiveSelf());
        CHECK(std::fabs(puppet->transform->localScale.x - 3.0f) < 0.01f);
        engine.Scripts().Call(Json::object({{"cmd", "timelinePreviewStop"}}));
        puppet->transform->localPosition = {0, 0, 0};
        puppet->transform->localScale = {1, 1, 1};
        puppet->transform->MarkDirty();
        flag->SetActive(true);   // the activation track hides it until its clip starts

        CHECK(engine.EnterPlay());
        for (int i = 0; i < 75; ++i) engine.Tick(1.0f / 30.0f);
        for (GameObject* g : s.Objects())
            if (g->name.rfind("T20:", 0) == 0 || g->name.rfind("T70:", 0) == 0 || g->name.rfind("Boom", 0) == 0) std::printf("timeline probe: %s\n", g->name.c_str());
        CHECK(s.FindByName("T20:True:True:3:Playing:2") != nullptr);
        bool boom = false;
        for (GameObject* g : s.Objects()) if (g->name.rfind("Boom:bang:", 0) == 0) boom = true;
        CHECK(boom);
        CHECK(s.FindByName("T70:False:Paused:0") != nullptr);   // stopped at the end; the activation track leaves Flag inactive
        engine.ExitPlay();
        std::printf("timeline: verified\n");
    }

    // ---- shaders from scripts (FR-GFX-04): compute shaders, property blocks, global keywords ------------------
    {
        Renderer gpu;
        CHECK(gpu.Init(nullptr, 0, 0));
        fs::create_directories(root / "Assets" / "Shaders");
        WriteTextFile(root / "Assets" / "Shaders" / "Square.compute", R"(#pragma kernel Square
RWStructuredBuffer<int> values;
int offset;
[numthreads(8, 1, 1)]
void Square(uint3 id : SV_DispatchThreadID) { values[id.x] = values[id.x] * values[id.x] + offset; }
)");
        AssetDatabase::Get().Refresh();
        WriteTextFile(root / "Assets" / "Scripts" / "GpuProbe.cs", R"(using PrismEngine;

public class GpuProbe : MonoBehaviour
{
    void Start()
    {
        new GameObject("Supported:" + SystemInfo.supportsComputeShaders);
        var cs = ComputeShader.Find("Assets/Shaders/Square.compute");
        int k = cs.FindKernel("Square");
        cs.GetKernelThreadGroupSizes(k, out uint gx, out _, out _);
        using var buf = new ComputeBuffer(16, sizeof(int));
        var data = new int[16];
        for (int i = 0; i < 16; i++) data[i] = i;
        buf.SetData(data);
        cs.SetInt("offset", 100);
        cs.SetBuffer(k, "values", buf);
        cs.Dispatch(k, 2, 1, 1);
        buf.GetData(data);
        new GameObject("Compute:" + gx + ":" + data[3] + ":" + data[15]);
        new GameObject("HasKernel:" + cs.HasKernel("Nope"));

        var r = GameObject.CreatePrimitive(PrimitiveType.Cube).GetComponent<MeshRenderer>();
        var block = new MaterialPropertyBlock();
        block.SetColor("_Color", new Color(1, 0, 0, 1));
        block.SetFloat("_Boost", 2.5f);
        r.SetPropertyBlock(block);
        var back = new MaterialPropertyBlock();
        r.GetPropertyBlock(back);
        new GameObject("Block:" + back.GetFloat("_Boost") + ":" + back.GetColor("_Color").r + ":" + r.HasPropertyBlock());
        Shader.EnableKeyword("FANCY_ON");
        bool on = Shader.IsKeywordEnabled("FANCY_ON");
        Shader.DisableKeyword("FANCY_ON");
        Shader.SetGlobalFloat("_GlobalWind", 0.5f);
        new GameObject("Keyword:" + on + ":" + Shader.IsKeywordEnabled("FANCY_ON"));
    }
}
)");
        CHECK(engine.RebuildScripts());
        Scene& s = engine.GetScene();
        GameObject* host = s.Create("GpuHost");
        static_cast<ScriptComponent*>(host->AddComponent("Script"))->scriptType = "GpuProbe";
        CHECK(engine.EnterPlay());
        for (int i = 0; i < 3; ++i) engine.Tick(1.0f / 60.0f);
        CHECK(s.FindByName("Supported:True") != nullptr);
        CHECK(s.FindByName("Compute:8:109:325") != nullptr);
        CHECK(s.FindByName("HasKernel:False") != nullptr);
        CHECK(s.FindByName("Block:2.5:1:True") != nullptr);
        CHECK(s.FindByName("Keyword:True:False") != nullptr);
        CHECK(ShaderGlobals::Values().contains("_GlobalWind") && ShaderGlobals::Values()["_GlobalWind"].x == 0.5f);
        engine.ExitPlay();
        if (GameObject* h = engine.GetScene().FindByName("GpuHost")) engine.GetScene().DestroyImmediate(h);   // later sections run without a GPU
        ShaderGlobals::Values().clear();
        gpu.Shutdown();
        std::printf("shaders from scripts: verified\n");
    }

    // ---- navigation from scripts (FR-WLD-04): runtime build, agents, queries -------------------------------
    {
        WriteTextFile(root / "Assets" / "Scripts" / "NavProbe.cs", R"(using PrismEngine;
using PrismEngine.AI;

public class NavProbe : MonoBehaviour
{
    NavMeshAgent agent;
    int frame;
    void Start()
    {
        var ground = GameObject.CreatePrimitive(PrimitiveType.Cube);
        ground.transform.position = new Vector3(0, -0.5f, 0);
        ground.transform.localScale = new Vector3(20, 1, 20);
        var wall = GameObject.CreatePrimitive(PrimitiveType.Cube);
        wall.transform.position = new Vector3(0, 1, 0);
        wall.transform.localScale = new Vector3(0.5f, 2, 12);
        var surface = gameObject.AddComponent<NavMeshSurface>();
        new GameObject("Built:" + surface.BuildNavMesh());
        var path = new NavMeshPath();
        bool ok = NavMesh.CalculatePath(new Vector3(-5, 0, 0), new Vector3(5, 0, 0), NavMesh.AllAreas, path);
        new GameObject("Path:" + ok + ":" + path.status + ":" + (path.corners.Length >= 3));
        NavMeshHit hit;
        new GameObject("Sample:" + NavMesh.SamplePosition(new Vector3(0, 0, 0), out hit, 2f, NavMesh.AllAreas) + ":" + (hit.distance > 0.5f));
        new GameObject("Ray:" + NavMesh.Raycast(new Vector3(-5, 0, 0), new Vector3(5, 0, 0), out hit, NavMesh.AllAreas));
        new GameObject("Area:" + NavMesh.GetAreaFromName("Jump"));
        var a = new GameObject("Walker");
        a.transform.position = new Vector3(-5, 0, 0);
        agent = a.AddComponent<NavMeshAgent>();
        agent.speed = 6;
        agent.acceleration = 30;
        new GameObject("Dest:" + agent.SetDestination(new Vector3(5, 0, 0)) + ":" + agent.hasPath);
    }
    void Update()
    {
        frame++;
        if (frame == 200)
            new GameObject("Arrived:" + (agent.remainingDistance < 0.3f) + ":" + (Vector3.Distance(agent.transform.position, new Vector3(5, 0, 0)) < 0.4f) +
                           ":" + agent.isOnNavMesh + ":" + agent.pathStatus);
    }
}
)");
        CHECK(engine.RebuildScripts());
        Scene& s = engine.GetScene();
        GameObject* host = s.Create("NavHost");
        static_cast<ScriptComponent*>(host->AddComponent("Script"))->scriptType = "NavProbe";
        CHECK(engine.EnterPlay());
        for (int i = 0; i < 210; ++i) engine.Tick(1.0f / 30.0f);
        CHECK(s.FindByName("Built:True") != nullptr);
        CHECK(s.FindByName("Path:True:PathComplete:True") != nullptr);
        CHECK(s.FindByName("Sample:True:True") != nullptr);
        CHECK(s.FindByName("Ray:True") != nullptr);
        CHECK(s.FindByName("Area:2") != nullptr);
        CHECK(s.FindByName("Dest:True:True") != nullptr);
        CHECK(s.FindByName("Arrived:True:True:True:PathComplete") != nullptr);
        engine.ExitPlay();
        std::printf("navigation scripting: verified\n");
    }

    // ---- touch and pen (FR-INP-02) --------------------------------------------------------------------------
    {
        WriteTextFile(root / "Assets" / "Scripts" / "TouchProbe.cs", R"(using PrismEngine;
using PrismEngine.InputSystem;

public class TouchProbe : MonoBehaviour
{
    InputAction press;
    void Start() { press = new InputAction("Press", InputActionType.Button, "<Touchscreen>/primaryTouch/press"); press.Enable(); }
    void Update()
    {
        for (int i = 0; i < Input.touchCount; i++)
        {
            Touch t = Input.GetTouch(i);
            new GameObject("T" + t.fingerId + ":" + t.phase + ":" + Mathf.RoundToInt(t.position.x) + "," + Mathf.RoundToInt(t.position.y) +
                           ":d" + Mathf.RoundToInt(t.deltaPosition.x) + ":tap" + t.tapCount);
        }
        if (press.WasPressedThisFrame()) new GameObject("ActionPressed");
        Pen p = Pen.current;
        if (p != null && p.tipPressedThisFrame) new GameObject("PenDown:" + Mathf.RoundToInt(p.pressure * 100) + ":" + Mathf.RoundToInt(p.tilt.x) + (p.barrelButton ? ":barrel" : ""));
        if (p != null && p.tipReleasedThisFrame) new GameObject("PenUp");
    }
}
)");
        CHECK(engine.RebuildScripts());
        Scene& s = engine.GetScene();
        GameObject* host = s.Create("TouchHost");
        static_cast<ScriptComponent*>(host->AddComponent("Script"))->scriptType = "TouchProbe";
        engine.screenWidth = 800;
        engine.screenHeight = 600;
        engine.inputOrigin = {0, 0};
        engine.inputScale = 1;
        engine.inputEnabled = true;
        CHECK(engine.EnterPlay());
        engine.Tick(1.0f / 60.0f);
        Input::NewFrame();
        // Two fingers down, one moves, both lift.
        PointerSample a;
        a.id = 11; a.position = {100, 500};
        Input::OnPointer(a);
        PointerSample b = a;
        b.id = 12; b.position = {300, 100};
        Input::OnPointer(b);
        engine.Tick(1.0f / 60.0f);
        Input::NewFrame();
        a.position = {130, 500};
        Input::OnPointer(a);
        engine.Tick(1.0f / 60.0f);
        Input::NewFrame();
        a.contact = false; b.contact = false;
        Input::OnPointer(a);
        Input::OnPointer(b);
        engine.Tick(1.0f / 60.0f);
        Input::NewFrame();
        engine.Tick(1.0f / 60.0f);
        CHECK(Input::Touches().empty());
        CHECK(s.FindByName("T0:Began:100,100:d0:tap1") != nullptr);   // y flipped: bottom-left origin
        CHECK(s.FindByName("T1:Began:300,500:d0:tap1") != nullptr);
        CHECK(s.FindByName("T0:Moved:130,100:d30:tap1") != nullptr);
        CHECK(s.FindByName("T1:Stationary:300,500:d0:tap1") != nullptr);
        CHECK(s.FindByName("T0:Ended:130,100:d0:tap1") != nullptr);
        CHECK(s.FindByName("ActionPressed") != nullptr);
        // A quick second tap where the last finger lifted counts as a double tap.
        a.contact = true; a.id = 13; a.position = b.position;
        Input::OnPointer(a);
        engine.Tick(1.0f / 60.0f);
        Input::NewFrame();
        CHECK(s.FindByName("T0:Began:300,500:d0:tap2") != nullptr);
        a.contact = false;
        Input::OnPointer(a);
        engine.Tick(1.0f / 60.0f);
        Input::NewFrame();
        // Pen: hover, touch down with pressure and tilt, lift.
        PointerSample pen;
        pen.type = 1; pen.id = 20; pen.position = {50, 50}; pen.contact = false; pen.inRange = true;
        Input::OnPointer(pen);
        engine.Tick(1.0f / 60.0f);
        Input::NewFrame();
        pen.contact = true; pen.pressure = 0.4f; pen.tiltX = 30; pen.barrel = true;
        Input::OnPointer(pen);
        engine.Tick(1.0f / 60.0f);
        Input::NewFrame();
        pen.contact = false;
        Input::OnPointer(pen);
        engine.Tick(1.0f / 60.0f);
        Input::NewFrame();
        CHECK(s.FindByName("PenDown:40:30:barrel") != nullptr);
        CHECK(s.FindByName("PenUp") != nullptr);
        pen.inRange = false;
        Input::OnPointer(pen);
        engine.ExitPlay();
        std::printf("touch and pen: verified\n");
    }

    // ---- runtime services: PlayerPrefs, debug lines, cursor, RequireComponent -----------------------------
    {
        WriteTextFile(root / "Assets" / "Scripts" / "ServiceProbe.cs",
                      R"(using PrismEngine;

[RequireComponent(typeof(Rigidbody))]
public class ServiceProbe : MonoBehaviour
{
    void Start()
    {
        PlayerPrefs.DeleteAll();
        PlayerPrefs.SetInt("score", 42);
        PlayerPrefs.SetString("name", "Ada Lovelace");
        PlayerPrefs.SetFloat("vol", 0.25f);
        PlayerPrefs.Save();
        Debug.DrawLine(Vector3.zero, new Vector3(1, 2, 3), Color.red, 5f);
        Application.targetFrameRate = 144;
        Cursor.visible = false;
        Cursor.lockState = CursorLockMode.Locked;
        new GameObject("Prefs:" + PlayerPrefs.GetInt("score") + ":" + PlayerPrefs.GetString("name") + ":" + PlayerPrefs.GetFloat("vol")
                       + ":" + PlayerPrefs.HasKey("nope") + ":" + PlayerPrefs.GetInt("nope", 7));
        new GameObject("Required:" + (GetComponent<Rigidbody>() != null));
        new GameObject("Product:" + Application.productName + ":" + (Application.persistentDataPath.Length > 0));
        var pad = Gamepad.isConnected;   // must not throw without a controller
    }
}
)");
        CHECK(engine.RebuildScripts());
        CHECK(engine.Scripts().HasType("ServiceProbe"));

        Scene& s = engine.GetScene();
        GameObject* host = s.Create("ServiceHost");
        static_cast<ScriptComponent*>(host->AddComponent("Script"))->scriptType = "ServiceProbe";
        CHECK(engine.EnterPlay());
        for (int i = 0; i < 3; ++i) engine.Tick(1.0f / 60.0f);
        CHECK(s.FindByName("Prefs:42:Ada Lovelace:0.25:False:7") != nullptr);
        CHECK(s.FindByName("Required:True") != nullptr);
        CHECK(s.FindByName("Product:SmokeProject:True") != nullptr);
        CHECK(!engine.DebugLines().empty());
        CHECK(engine.targetFrameRate == 144.0f);
        CHECK(engine.cursorVisible == 0 && engine.cursorLock == 1);
        fs::path prefsFile = engine.PersistentDataPath() / "prefs.json";
        CHECK(fs::exists(prefsFile));
        engine.ExitPlay();
        CHECK(engine.cursorVisible == 1 && engine.cursorLock == 0);   // reset when play stops
        CHECK(engine.DebugLines().empty());
        std::error_code pec;
        fs::remove_all(engine.PersistentDataPath(), pec);
        engine.targetFrameRate = -1;
        std::printf("services: verified\n");
    }

    // ---- audio -----------------------------------------------------------------------
    {
        // 1 s, 440 Hz, 16-bit mono WAV.
        std::vector<uint8_t> wav;
        auto put32 = [&](uint32_t v) { for (int i = 0; i < 4; ++i) wav.push_back((v >> (8 * i)) & 0xFF); };
        auto put16 = [&](uint16_t v) { for (int i = 0; i < 2; ++i) wav.push_back((v >> (8 * i)) & 0xFF); };
        const uint32_t rate = 22050, samples = rate;
        for (char c : std::string("RIFF")) wav.push_back((uint8_t)c);
        put32(36 + samples * 2);
        for (char c : std::string("WAVEfmt ")) wav.push_back((uint8_t)c);
        put32(16); put16(1); put16(1); put32(rate); put32(rate * 2); put16(2); put16(16);
        for (char c : std::string("data")) wav.push_back((uint8_t)c);
        put32(samples * 2);
        for (uint32_t i = 0; i < samples; ++i) put16((uint16_t)(int16_t)(std::sin(6.2831853f * 440.0f * i / rate) * 8000));
        fs::create_directories(root / "Assets" / "Audio", ec);
        WriteTextFile(root / "Assets" / "Audio" / "tone.wav", std::string_view((const char*)wav.data(), wav.size()));
        AssetDatabase::Get().Refresh();
        std::string ref = AssetDatabase::Get().RefFromPath("Assets/Audio/tone.wav");
        CHECK(!ref.empty());

        Scene& s = engine.GetScene();
        GameObject* speaker = s.Create("Speaker");
        auto* as = static_cast<AudioSource*>(speaker->AddComponent("AudioSource"));
        as->clip = ref;
        as->loop = true;
        if (engine.Audio().EnsureStarted()) {
            CHECK(engine.EnterPlay());
            for (int i = 0; i < 10; ++i) engine.Tick(1.0f / 60.0f);
            GameObject* sp = s.FindByName("Speaker");
            auto* src = sp ? sp->GetComponent<AudioSource>() : nullptr;
            CHECK(src && engine.Audio().IsPlaying(src->id));
            engine.ExitPlay();
            std::printf("audio: playback verified\n");
        } else {
            std::printf("audio: no device available, skipped\n");
        }
    }

    engine.Shutdown();
    if (g_failures == 0) std::printf("ALL OK\n");
    else std::printf("%d FAILURE(S)\n", g_failures);
    return g_failures == 0 ? 0 : 1;
}
