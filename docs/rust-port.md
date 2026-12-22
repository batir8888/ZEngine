# Rust port

> **Note (2026-11-24+):** This document describes the state at the end of the Rust port. Later, `wgpu` was removed
> in favor of custom D3D12, Vulkan, WebGPU, and WebGL 2 backends (`renderer/own`), and `naga` moved into
> `zengine-shader-web` (editor/build-time only). See [ARCHITECTURE.md](ARCHITECTURE.md) and [BACKLOG.md](BACKLOG.md).

ZEngine was rewritten in Rust (toolchain pinned to **1.100.0** in `rust/rust-toolchain.toml`); the
code lives in the `rust/` cargo workspace. Every module is ported (engine, player and editor) and the C++
tree has been removed from `main`: the last C++ version is the `cpp-deprecated` branch. C++ file names
below and in the crates' docs (`engine/src/...`, `editor/src/...`, `tests/smoke_*.cpp`) refer to that
branch.

**Compatibility with the C++ version is no longer a requirement** (decided 2026-11-06, `docs/BACKLOG.md`).
Where this page says that something keeps the C++ format, layout, convention or structure, it describes the
state at the end of the port, not a promise: file formats, the import cache, the C# bridge conventions and the
code structure may change. Projects saved by the C++ editor still open; a format change goes through the
project's migration steps (`ProjectVersion`) instead of keeping the old bytes.

Decisions:

- **New workspace, module by module** — no C++/Rust FFI bridge; each crate is ported with its tests
  (C++ smoke tests become `cargo test` integration tests).
- **Rendering on wgpu** (D3D12 on Windows, Vulkan on Linux, WebGL 2 in web builds until WebGPU replaces it). The D3D11 renderer and the D3D11-on-Vulkan shim
  (`engine/src/gpu`) are not ported. HLSL stays the only shader language: DXC compiles it to SPIR-V,
  naga reads that into wgpu (see "Shaders" below).
- **Physics on Rapier** (rapier3d / rapier2d, pure Rust) instead of Box3D / Box2D. The API and the
  scene-side rules (layers, triggers, events, joints, character controllers, queries) are kept;
  solver details differ, and that is accepted.
- **C# scripting stays.** .NET is hosted from Rust through hostfxr; `managed/` and the packages are
  kept, `ScriptBridge` / `Interop.h` become a Rust `extern "C"` surface with the same layout.
- Data formats (scenes, prefabs, `.meta`, project settings) stayed byte-compatible during the
  transition, so existing projects opened in both engines. That requirement ended with the port (see above).

Build and test (the renderer needs DXC with SPIR-V output: `scripts/fetch-dxc.ps1` installs the
official release into `rust/.dxc`; the Windows SDK's dxc.exe has no SPIR-V code generation):

```bash
cd rust && cargo test && cargo clippy --all-targets
```

## Crates and status

| Crate | C++ sources | Status |
|---|---|---|
| `zengine-math` | Math | done |
| `zengine-core` | Core (Guid, Log, files, base64) | done |
| `zengine-platform` | Os, Platform, PlatformSDL, DirectoryWatcher, Crash, Jobs, Profiler, Http | done |
| `zengine-scene` | Scene, Archive, Components, SceneSerializer | done |
| `zengine-project` | ProjectLock, ProjectVersion, Vcs, Packages (package manager) | done |
| `zengine-assets` | Assets, ImageIO, Prefab, Primitives, Picking | done |
| `zengine-render` | Renderer, Shader, ShaderGraph (wgpu) | done |
| `zengine-physics` | Physics, Physics2D (Rapier) | done |
| `zengine-anim` | Animation, Model (glTF, FBX via ufbx) | done |
| `zengine-audio` | Audio (miniaudio -> cpal + symphonia) | done |
| `zengine-nav` | Navigation | done (project nav areas: with the engine) |
| `zengine-tilemap` | Tilemap | done |
| `zengine-ui` | UI, UIDocument, UITK* (UXML/USS), Font | done (UITKBridge: in zengine-engine) |
| `zengine-script` | ManagedRuntime, ScriptSystem, ScriptSolution, ScriptTemplates (hostfxr) | done (ScriptBridge: in zengine-engine) |
| `zengine-engine` | Engine, TestSession, Bench, ScriptBridge, UITKBridge | done |
| `zengine-player` | player/ | done |
| `zengine-editor` | editor/ | done |
| `zengine-bench` | tools/bench (benchmark project generator `zengine-bench-gen`) | done |

Order follows the dependency graph: render next, then the gameplay systems, scripting, and finally
the player and the editor. Prefab, Primitives and Picking live in the assets crate (they need the
asset database and meshes). Model import moves to `zengine-anim` (models carry animation clips and
add Animators), and Font moves to `zengine-ui`.

## How the C++ design maps to Rust

- **Platform.** One winit window replaces the Win32 and SDL3 layers, driven the same pump-per-frame
  way (`Window::pump_messages`). Input keeps Win32 virtual-key codes on every platform, so scripts
  and key bindings see the same numbers. Gamepads go through gilrs, the clipboard through arboard,
  file watching through notify, HTTP through ureq (rustls), and images through the `image` crate.
  Crash reports keep the C++ folder and crash.txt format: Rust panics go through the panic hook;
  on Windows unhandled SEH exceptions also write a minidump; on unix SIGSEGV, SIGBUS, SIGFPE, SIGILL
  and SIGABRT are caught on an alternate stack (stack overflows included), the report is written
  with write(2) (stack from glibc `backtrace` + `dladdr`), then the log tail and the last-chance
  callback run under a 10 s alarm, and the signal is raised again with the default disposition.
- **Scene.** The pointer graph becomes an arena owned by `Scene`, and everything is addressed by
  `ObjectId`. A GameObject's Transform lives inside the object, with its world matrix cached in
  `Cell`s; local changes go through `Scene::transform_mut`, whose guard marks the subtree dirty.
  Other components are `Box<dyn Component>`. C++ base classes (`Collider`, `Joint`) become
  families (`Component::family`, `Scene::view_family`). `SceneListener` callbacks get `&Scene`
  and ids instead of references.
- **Saving.** `SceneSerializer::save` takes `&mut Scene` because `describe` is shared between
  reading and writing (the C++ code used `const_cast`). At the end of the port saved JSON matched the
  C++ output byte for byte; `zengine-scene/tests/it/compat.rs` now checks that scenes written by the C++
  editor load with all their data and that saving is stable.

- **Assets.** `AssetDatabase` is a value the engine owns, not a singleton; functions that used it
  take `&mut AssetDatabase`. Prefab bookkeeping (what each asset looked like at the last sync) lives
  inside it. Asset kinds owned by later crates reach it through `SubAssetProvider` (model
  sub-assets "<guid>#...") and the generic importer-settings and file-stamp helpers. Shared assets
  are `Arc<Mesh>` / `Arc<Texture>` / `Arc<Material>`; GPU copies belong to the renderer. The import
  cache (`Library/Imported/<guid>/texture.ptex`, `mesh.pmesh`) was ported with the C++ binary layout
  and stamps, so during the transition the two engines reused each other's cache (checked against a
  cache written by the C++ editor). The layout may change now; a change must make old entries import
  again (`Library/` is always safe to delete).
- **Project.** `PackageManager` is caller-owned; `resolve` computes the mounts and the caller hands
  them to `AssetDatabase::set_package_mounts`. Archives are read with the `zip` / `tar` crates.

- **Shaders.** Built-in HLSL lives in `zengine-render/shaders/` (the C++ sources, unchanged apart from
  one line). DXC runs as a process (`ZENGINE_DXC`, next to the executable, `rust/.dxc`, PATH) with
  `-fvk-use-dx-layout`; its output is cached in `%LOCALAPPDATA%/ZEngine/ShaderCache`. D3D
  registers map to one bind group: `b`, `t`, `s`, `u` at bindings 0, 16, 64, 96. naga's SPIR-V
  front end must not flip Y (`adjust_coordinate_space: false`): DXC output is already in D3D/wgpu
  clip space. Layouts come from naga reflection; constant buffers are bound with dynamic offsets
  into a per-submission arena. Vertex inputs of `.shader` assets are matched by semantic (a second
  DXC run with `-fspv-reflect`), as the D3D input layout did.
- **Renderer.** Draws of a pass are prepared (pipeline, bind group, buffers) and then recorded. GPU
  copies of meshes and textures are keyed by the shared asset and dropped when it is gone; texture
  mip chains are built on the CPU (D3D had GenerateMips). The window is presented by drawing the
  back buffer into the surface. The smoke scene matches the C++ frame within 1.4/255 on average.

- **Physics.** `PhysicsWorld` and `Physics2DWorld` own a Rapier world and take the scene (and, in
  3D, the asset database for mesh colliders and terrains) per call. Layers are collision groups:
  membership `1 << layer`, filter `matrix[layer]`; queries filter by their own layer mask. Bodies are
  rebuilt when their signature (layer, colliders, rigidbody, scale) changes, keeping their velocity.
  Contact and trigger events are reference-counted per pair as in C++; the relative velocity of an
  impact uses the velocities from before the step.

- **Animation.** Clips, controllers and models are loaded through `zengine_anim::load_clip` /
  `load_controller` / `load_model`; their caches live in `AnimAssets`, the asset database's
  sub-asset provider (`zengine_anim::install`), which also serves model meshes, textures and
  materials ("<guid>#m0.0", "#tex0", "#mat0"). Crates reach their own provider through
  `AssetDatabase::with_provider_as`. The `Animator` component lives in zengine-scene. The
  `AnimationSystem` and the shared pose helpers (`sample`, `apply_layers`) take the scene and the
  asset database per call; resolved bindings are cached per system instead of in statics.

- **Audio.** Output goes through cpal; clips are decoded with symphonia (wav, ogg/vorbis, mp3). The
  mixing graph (voices -> groups -> effects -> master -> zone reverb) is shared with the output
  callback behind a mutex; a headless mode renders frames on demand for tests. 3D attenuation,
  panning and Doppler are computed on the main thread and handed to the graph as channel gains and a
  pitch factor (miniaudio computed them while mixing). Import settings and mixer assets are
  `zengine_audio::{audio_import_settings, set_audio_import_settings, load_mixer, save_mixer,
  create_mixer_asset}`.
- **Navigation.** Bake, paths and agents are in zengine-nav, the components in zengine-scene. A
  surface's baked data is stored type-erased on the component (`zengine_nav::surface_data` /
  `set_surface_data`). The project's navigation areas are passed in as `&[NavArea]` until the
  project settings are ported.

- **Tilemaps.** Grid, Tilemap (cell storage and editing), TilemapRenderer and TilemapCollider2D live
  in zengine-scene; tile and palette assets, the process-wide tile library, rule / animation resolution
  and collider shapes in zengine-tilemap. 2D physics reads a TilemapCollider2D's polygons from the
  component: `zengine_tilemap::update_tilemap_colliders(db, scene)` refreshes them before each 2D
  step (the C++ physics built them itself). The renderer draws tilemaps in the sprite pass with
  the C++ chunk cache.

- **Scripting.** `zengine-script` hosts CoreCLR through hostfxr (same lookup as C++) and keeps the
  `Interop.h` layout as `#[repr(C)]` tables (`NativeApi`, `ManagedApi`), checked against
  `managed/ZEngine/Interop/NativeApi.cs`. The engine fills `NativeApi` with its `extern "C"`
  bridge and passes it to `ScriptSystem::initialize`. Because bridge functions call back into the
  scene and the script system while C# runs, `ScriptSystem` takes `&self` (state in `RefCell`s never
  held across a managed call) and the scene is passed as `&RefCell<Scene>`. Removing a component
  while playing queues its OnDisable/OnDestroy until the next script entry point (the scene is
  borrowed while it notifies). Generated .csproj/.sln/.slnx files are byte-identical to C++.
- **C# bridge.** `zengine_engine::bridge` (ScriptBridge.cpp + UITKBridge.cpp) fills every slot of
  `NativeApi` (`zengine_engine::native_api()`, the engine's default table). Each function reaches
  `Engine::current()` and borrows the scene or a system only for its own call; calls that run C#
  themselves (`Instantiate`, `AddComponent<Script>`, UI Toolkit events and ListView callbacks)
  release every borrow first. Panics are caught at the boundary (logged, neutral result). Strings,
  buffers, return conventions and the `engine_call` services keep the C++ formats (`%g` numbers
  included). The editor installs its GUI and "editor.*" services with `bridge::set_editor_hooks`;
  compute shaders run on the renderer registered with `bridge::set_renderer`. Element handles of
  script-created UI Toolkit elements live in a per-thread table released by the engine's reset
  hook.

- **UI.** Canvas components (Canvas, RectTransform, UIImage, ...) live in zengine-scene; their system
  (`zengine_ui::canvas::UiSystem`) builds `zengine_render::UiDrawData`. Fonts use ab_glyph with stb's
  metric formulas (same ascent/descent/line height; coverage pixels differ slightly) and a shelf
  packer. The UI Toolkit (`zengine_ui::uitk`) keeps the C++ structure: `Element` is a copyable handle
  (C++ `VisualElement*`), constructors return `Owned<T>` (the `unique_ptr`), virtual methods are the
  `Kind` trait, and layout is a port of Yoga 3.2.1 (no gap / aspect ratio / RTL, which USS cannot
  express). UXML/USS loading takes the asset database explicitly; elements, panels and caches are
  per thread (`Rc`), so panels are not `Send`. Fonts referenced by project path or GUID resolve
  through `uitk::set_font_resolver`, installed by whoever owns the asset database.

- **Engine.** `Engine::new()` returns an `Rc<Engine>`; every method takes `&self` and each system
  (scene, asset database, physics, audio, animation, navigation, UI, packages) sits behind its own
  `RefCell`, never borrowed across a call into C#. Time, input and screen fields are `Cell`s.
  `Engine::current()` (a thread-local weak pointer) replaces `Engine::Get()` for the C# bridge, and
  `add_reset_hook` replaces the UITK bridge reset. `ProjectSettings` files round-trip byte for byte.
  UIDocument panels hang off the canvas `UiSystem`; their callbacks run with no borrows held.

- **Editor.** `zengine-editor` keeps the C++ structure: the window layer (`gui`), UI Toolkit hosting,
  ImTk and forms, docking, the shell and menus, with one module per C++ panel file under
  `src/panels/`. `EditorApp` holds the shared state in public fields named as in C++; each panel
  module keeps its own `State` in `app.<module>`. C# editor code reaches the editor through
  `bridge::set_editor_hooks`: queries read a per-thread mirror and changes are deferred to the next
  frame, because the editor is borrowed while scripts run. Editor files (dock layouts, shortcut
  profiles, preferences, gizmo/overlay/game-view settings, timeline and input-action assets) keep
  the C++ formats. The editor's per-user data folder can be redirected per thread
  (`platform::set_thread_user_data_dir`), which the tests use.
  GPU objects must not outlive the process in thread-locals: on Windows, thread-locals of the main
  thread are destroyed inside `ExitProcess`, where dropping the last reference to the device crashes
  in the Vulkan driver. `EditorApp::shutdown` releases the window layer's views and drops the
  renderer first; `tests/exit.rs` runs the editor binary and checks its exit code.

- **Frame debugger.** While capture is on, `render_scene` (and `draw_ui` of the same view) record
  one `FrameEvent` per draw as it is prepared; with a limit, the draws after that event are not
  queued, so the target shows the frame up to it (a stop before post-processing renders straight
  into the target, as in C++). Captured frames draw every object on its own (no instanced runs),
  in shadow passes too. Render passes are timed with timestamp queries read back a few frames later
  without waiting, and land in the profiler as "GPU.<pass>".

## Known gaps

- winit 0.30 does not report pen input separately: pens arrive as touches. The pen state API is
  there, and the C++ pointer bookkeeping is ported and tested.
- `os::tick_count_ms` counts from process start on Linux (the C++ version counted from boot).
- Outside Windows, `Input.touchSupported` / the pen's "supported" flag report whether a touch / pen
  was seen (SDL asked the touch devices); Windows asks the digitizer as C++ did.
- BC1/BC3 compression uses `texpresso` instead of stb_dxt: same formats and mip chain, but the
  encoded blocks are not bit-identical. Images are decoded with the `image` crate instead of
  stb_image.
- `CalculateLevelOfDetail` (debug Mipmaps draw mode) has no naga path: the LOD is estimated from
  derivatives. The `.shader` property header pads scalars with `float` + `float2` instead of
  `float3` (same bytes; naga rejects a misaligned vec3).
- Wireframe draw modes need `POLYGON_MODE_LINE` (desktop GPUs have it); BC textures need
  `TEXTURE_COMPRESSION_BC` (otherwise they are not drawn).
- GPU pass timings come from timestamp queries. The parts of the main pass ("GPU.Opaque",
  "GPU.Transparent", "GPU.Lines", as the C++ markers) need `TIMESTAMP_QUERY_INSIDE_PASSES`; without
  it only the whole pass is timed ("GPU.Main", also reported when the parts are). "CPU.<pass>"
  tracks time the preparation and recording of each pass (C++: the D3D11 calls between markers).
  Adapters without timestamp queries report no GPU timings.
- Physics behaves like Rapier, not Box3D/Box2D: friction is averaged (Box: geometric mean),
  restitution takes the maximum, sleeping and contact softness follow Rapier, and the 3D character
  controller is Rapier's kinematic controller (collide and slide, autostep) with the C++ ground test
  and flags. Mesh convex hulls are not reduced to 40 vertices.
- 2D specifics: enter/exit events come from comparing touching collider pairs between steps (one
  per collider pair, no exit/enter when a collider is rebuilt); two triggers never see each other;
  one-way platforms keep a contact disabled until the bodies separate (Box2D re-checked each step);
  `move_position` of a kinematic body reaches the target in one step; ray casts starting inside a
  shape hit at distance 0; convex polygons are not cut to 8 vertices.
- Audio: stereo panning approximates miniaudio's spatializer (speakers at +-45 degrees, 0.2 floor);
  mixer groups are not spatialized; PCM is decoded at the file's rate and resampled at playback;
  sound cones are not ported (the C++ never used them).
- Editor: native file dialogs and message boxes use `rfd` (on Linux through the XDG desktop portal
  instead of SDL's dialogs); a headless editor shows none (pickers return nothing, message boxes log
  and answer No/Cancel). The custom title bar replaces the system caption on Windows only, as in
  C++.
