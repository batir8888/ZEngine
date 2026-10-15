// Prism Engine — native <-> managed (CoreCLR) interop tables.
// The layout of these structs is mirrored in managed/PrismEngine/Interop/NativeApi.cs.
// Only append new members at the end; never reorder.
#pragma once

#include <cstddef>
#include <cstdint>

namespace prism {

constexpr uint64_t kInteropVersion = 1;

// Functions the engine exposes to managed code.
struct NativeApi {
    uint64_t size;

    // application
    void (*Log)(int level, const char* message);
    void (*Quit)();

    // time
    float (*TimeTime)();
    float (*TimeDeltaTime)();
    float (*TimeFixedDeltaTime)();
    int (*TimeFrameCount)();
    float (*TimeGetScale)();
    void (*TimeSetScale)(float scale);

    // input
    int (*InputKeyDown)(int key);
    int (*InputKeyPressed)(int key);
    int (*InputKeyReleased)(int key);
    int (*InputMouseDown)(int button);
    int (*InputMousePressed)(int button);
    int (*InputMouseReleased)(int button);
    void (*InputMousePosition)(float* xy);
    void (*InputMouseDelta)(float* xy);
    float (*InputMouseWheel)();
    void (*ScreenSize)(int* wh);

    // game objects
    uint32_t (*GoCreate)(const char* name, uint32_t parent);
    uint32_t (*GoCreatePrimitive)(int type);
    void (*GoDestroy)(uint32_t id);
    int (*GoExists)(uint32_t id);
    int (*GoGetName)(uint32_t id, char* buf, int cap);
    void (*GoSetName)(uint32_t id, const char* name);
    int (*GoGetTag)(uint32_t id, char* buf, int cap);
    void (*GoSetTag)(uint32_t id, const char* tag);
    int (*GoGetLayer)(uint32_t id);
    void (*GoSetLayer)(uint32_t id, int layer);
    int (*GoGetActiveSelf)(uint32_t id);
    int (*GoGetActiveInHierarchy)(uint32_t id);
    void (*GoSetActive)(uint32_t id, int active);
    uint32_t (*GoFind)(const char* name);
    uint32_t (*GoFindWithTag)(const char* tag);
    uint32_t (*GoInstantiate)(uint32_t id, uint32_t parent);
    int (*GoComponentCount)(uint32_t id);
    uint32_t (*GoComponentAt)(uint32_t id, int index);
    uint32_t (*GoAddComponent)(uint32_t id, const char* typeName);
    uint32_t (*GoAddScript)(uint32_t id, const char* scriptType);

    // components
    int (*CompGetType)(uint32_t comp, char* buf, int cap);
    int (*CompGetScriptType)(uint32_t comp, char* buf, int cap);
    uint32_t (*CompGetGameObject)(uint32_t comp);
    void (*CompDestroy)(uint32_t comp);
    int (*CompGetEnabled)(uint32_t comp);
    void (*CompSetEnabled)(uint32_t comp, int enabled);
    int (*PropGetFloat)(uint32_t comp, const char* name, float* value);
    int (*PropSetFloat)(uint32_t comp, const char* name, float value);
    int (*PropGetInt)(uint32_t comp, const char* name, int* value);
    int (*PropSetInt)(uint32_t comp, const char* name, int value);
    int (*PropGetBool)(uint32_t comp, const char* name, int* value);
    int (*PropSetBool)(uint32_t comp, const char* name, int value);
    int (*PropGetVec3)(uint32_t comp, const char* name, float* xyz);
    int (*PropSetVec3)(uint32_t comp, const char* name, const float* xyz);
    int (*PropGetColor)(uint32_t comp, const char* name, float* rgba);
    int (*PropSetColor)(uint32_t comp, const char* name, const float* rgba);
    int (*PropGetString)(uint32_t comp, const char* name, char* buf, int cap);
    int (*PropSetString)(uint32_t comp, const char* name, const char* value);

    // transform (addressed by owning game object)
    void (*TfGetPosition)(uint32_t go, float* xyz);
    void (*TfSetPosition)(uint32_t go, const float* xyz);
    void (*TfGetLocalPosition)(uint32_t go, float* xyz);
    void (*TfSetLocalPosition)(uint32_t go, const float* xyz);
    void (*TfGetRotation)(uint32_t go, float* xyzw);
    void (*TfSetRotation)(uint32_t go, const float* xyzw);
    void (*TfGetLocalRotation)(uint32_t go, float* xyzw);
    void (*TfSetLocalRotation)(uint32_t go, const float* xyzw);
    void (*TfGetLocalScale)(uint32_t go, float* xyz);
    void (*TfSetLocalScale)(uint32_t go, const float* xyz);
    void (*TfGetLossyScale)(uint32_t go, float* xyz);
    uint32_t (*TfGetParent)(uint32_t go);
    void (*TfSetParent)(uint32_t go, uint32_t parent, int keepWorld);
    int (*TfChildCount)(uint32_t go);
    uint32_t (*TfGetChild)(uint32_t go, int index);
    int (*TfSiblingIndex)(uint32_t go);

    // scene
    void (*SceneLoad)(const char* projectRelativePath);
    int (*SceneObjectCount)();
    uint32_t (*SceneObjectAt)(int index);

    // physics
    int (*RbGetVelocity)(uint32_t go, float* xyz);
    int (*RbSetVelocity)(uint32_t go, const float* xyz);
    int (*RbGetAngularVelocity)(uint32_t go, float* xyz);
    int (*RbSetAngularVelocity)(uint32_t go, const float* xyz);
    int (*RbAddForce)(uint32_t go, const float* xyz, int mode);
    int (*RbAddTorque)(uint32_t go, const float* xyz, int mode);
    // out: distance, point(3), normal(3). Returns 1 on hit and writes the object id.
    int (*PhysRaycast)(const float* origin, const float* dir, float maxDistance, float* out, uint32_t* goId);
    void (*PhysGetGravity)(float* xyz);
    void (*PhysSetGravity)(const float* xyz);

    // audio (addressed by AudioSource component id)
    int (*AudioPlay)(uint32_t comp);
    void (*AudioStop)(uint32_t comp);
    int (*AudioIsPlaying)(uint32_t comp);

    // generic component methods (Animator.Play, SetFloat, ...). Returns 1 when handled.
    int (*CompCall)(uint32_t comp, const char* method, const char* sarg, float farg, float* result);
    int (*CompQueryString)(uint32_t comp, const char* method, char* buf, int cap);

    // UI: 1 when the pointer is over an interactive UI element
    int (*UiPointerOver)();

    // physics queries. kind: 0 raycast, 1 sphere cast, 2 overlap sphere, 3 overlap box.
    // p0/p1: ray origin+direction or box centre+half extents; rot: optional quaternion for boxes.
    // hit receives distance, point(3), normal(3). Casts return 1 and fill objects[0]; overlaps return the count.
    int (*PhysQuery)(int kind, const float* p0, const float* p1, const float* rot, float radius, float maxDistance, int layerMask,
                     int triggers, float* hit, uint32_t* objects, int cap);

    // character controller (addressed by game object)
    int (*CcMove)(uint32_t go, const float* motion);   // returns collision flags, -1 if the object has no controller
    int (*CcIsGrounded)(uint32_t go);
    void (*CcGetVelocity)(uint32_t go, float* xyz);

    // Generic engine services addressed by name ("prefs.getFloat", "cursor.set", "app.query", ...).
    // Returns 1 when the service exists. `result` receives a number, `sbuf` a string (up to `scap` bytes).
    int (*EngineCall)(const char* service, const char* a1, const char* a2, float f, float* result, char* sbuf, int scap);
    void (*DebugDrawLine)(const float* a, const float* b, const float* rgba, float duration);
    // Gamepad: axis 0..5, button 0..15. Returns 0 when no controller is connected.
    float (*GamepadAxis)(int axis);
    int (*GamepadButton)(int button);
    int (*GamepadConnected)();
    // Editor GUI (EditorWindow.OnGUI, custom inspectors): one immediate-mode widget per call, drawn by the editor.
    // `in`/`out` carry `count` floats; text results go to `sbuf`. Returns the widget result (clicked/changed/open),
    // -1 outside the editor.
    int (*EditorGui)(int op, const char* label, const char* text, const float* in, int count, float* out, char* sbuf, int scap);
    // Gizmo lines of the current editor frame: `count` x (a.xyz, b.xyz, rgba).
    void (*GizmoLines)(const float* data, int count);
    // HTTP (PrismEngine.Networking). `spec`: {"method","url","headers":[[k,v]],"timeout","redirects"}.
    int (*HttpBegin)(const char* spec, const uint8_t* body, int bodyLen);
    // 0 running, 1 done, -1 unknown; progress = [download 0..1 or -1, upload 0..1, downloaded bytes].
    int (*HttpPoll)(int id, float* progress);
    // Done requests: `info` gets {"status","kind","error","headers":[[k,v]]}; the body goes to `data` when it fits.
    // Returns the body length (-1 while running or unknown).
    int (*HttpResult)(int id, char* info, int infoCap, uint8_t* data, int dataCap);
    void (*HttpRelease)(int id);
    // PNG/JPEG/TGA/BMP/... -> RGBA8 (top row first). Returns w*h*4 (`out` filled when it fits) or -1.
    int (*DecodeImage)(const uint8_t* data, int len, int* wh, uint8_t* out, int cap);
    // Compute shaders. op: 0 find kernel (s1 shader ref or path, s2 kernel), 1 set floats (s2 name), 2 set ints,
    // 3 set buffer (ints: kernel, buffer; s2 name), 4 dispatch (ints: kernel, x, y, z), 5 create buffer (ints: count,
    // stride), 6 set data (ints: buffer, offset), 7 get data, 8 release buffer, 9 supported, 10 thread group size
    // (ints: kernel; out[3]). Returns a result value (-1/0 on failure).
    int (*ComputeCall)(int op, const char* s1, const char* s2, const int* ints, int nInts, const float* floats, int nFloats, void* data, int bytes, int* out);
};

// Physics event kinds delivered to scripts.
enum class PhysicsMessage : int {
    CollisionEnter = 0,
    CollisionExit = 1,
    TriggerEnter = 2,
    TriggerExit = 3,
};

// Messages sent from native to managed script instances.
enum class ScriptMessage : int {
    Awake = 0,
    OnEnable = 1,
    Start = 2,
    Update = 3,
    LateUpdate = 4,
    FixedUpdate = 5,
    OnDisable = 6,
    OnDestroy = 7,
};

// Functions managed code exposes to the engine (filled in by PrismEngine.dll at startup).
struct ManagedApi {
    uint64_t size;

    // Creates the managed instance for a script component; returns an opaque handle (0 on failure).
    intptr_t (*CreateScript)(uint32_t goId, uint32_t compId, const char* typeName);
    void (*ApplyFields)(intptr_t handle, const char* json);
    int (*Invoke)(intptr_t handle, int message);
    void (*DestroyScript)(intptr_t handle);
    int (*GetFields)(intptr_t handle, char* buf, int cap);

    int (*LoadScripts)(const char* dllPath);
    void (*UnloadScripts)();
    // Compiles every .cs under `sourceDir` into `outDll`. Returns 1 on success.
    int (*CompileScripts)(const char* sourceDir, const char* outDll, char* diagnostics, int diagnosticsCap);
    int (*ListScriptTypes)(char* buf, int cap);
    int (*DescribeType)(const char* typeName, char* buf, int cap);
    void (*Shutdown)();

    // data: normal(3), point(3), relativeVelocity(3)
    int (*InvokeCollision)(intptr_t handle, int kind, uint32_t otherGo, const float* data);

    // UI events: kind 0 = click, 1 = value changed (value carries the new value)
    int (*InvokeEvent)(uint32_t comp, int kind, float value);

    // Compiles all script assemblies of a project (asmdef-aware). optionsJson:
    // {"projectRoot", "outDir", "platform": "Editor" | "WindowsStandalone64", "defines": [...]}. Returns 1 on success.
    int (*CompileProject)(const char* optionsJson, char* diagnostics, int diagnosticsCap);

    // Test runner: JSON command in, JSON reply out (returns the reply length; re-read with {"cmd":"fetch"} if it
    // did not fit). Commands: list, start, step, cancel, report.
    int (*TestCommand)(const char* json, char* reply, int replyCap);

    // Generic JSON commands (typeInfo, runtimeInit, editorInit); returns the reply length.
    int (*Call)(const char* json, char* reply, int replyCap);

    // Per-frame work of the managed runtime without a JSON round trip: phase 0 = input actions (before Update),
    // 1 = timelines and playable graphs (dt = scaled delta time).
    void (*FrameUpdate)(int phase, float dt);

    // Bit (1 << ScriptMessage) per message the instance's class implements (Update is always set: coroutines and
    // scheduled calls run with it).
    int (*MessageMask)(intptr_t handle);
    // An animation event on the scripts of `go` (parameter chosen by the method signature). Returns 1 when a method ran.
    int (*AnimationEvent)(uint32_t go, const char* function, const char* stringParameter, float floatParameter, int intParameter, float time);
    // Editor frame (the "editorTick" command without JSON). flags: 1 selection, 2 hierarchy, 4 project changed.
    // Writes {"windows":[...]} to reply and returns its length; 0 when no script windows are open.
    int (*EditorTick)(int flags, char* reply, int replyCap);
};

}  // namespace prism
