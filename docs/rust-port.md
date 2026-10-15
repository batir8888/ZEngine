# Rust port

PrismEngine is being rewritten in Rust (toolchain pinned to **1.99.1** in `rust/rust-toolchain.toml`).
The Rust code lives in the `rust/` cargo workspace next to the C++ tree; the C++ engine stays the
shipping build until the Rust side reaches parity, then it is removed.

Decisions:

- **New workspace, module by module** — no C++/Rust FFI bridge; each crate is ported with its tests
  (C++ smoke tests become `cargo test` integration tests).
- **Rendering on wgpu** (D3D12 / Vulkan / Metal). The D3D11 renderer and the D3D11-on-Vulkan shim
  (`engine/src/gpu`) are not ported. HLSL shaders go through naga or are rewritten in WGSL.
- **C# scripting stays.** .NET is hosted from Rust through hostfxr; `managed/` and the packages are
  kept, `ScriptBridge` / `Interop.h` become a Rust `extern "C"` surface with the same layout.
- Data formats (scenes, prefabs, `.meta`, project settings) stay byte-compatible, so existing
  projects open in both engines during the transition.

Build and test:

```bash
cd rust && cargo test && cargo clippy --all-targets
```

## Crates and status

| Crate | C++ sources | Status |
|---|---|---|
| `prism-math` | Math | done |
| `prism-core` | Core (Guid, Log, files, base64) | done |
| `prism-platform` | Os, Platform, PlatformSDL, DirectoryWatcher, Crash, Jobs, Profiler, Http | done |
| `prism-scene` | Scene, Archive, Components, SceneSerializer | done |
| `prism-project` | ProjectLock, ProjectVersion, Vcs, Packages (package manager) | done |
| `prism-assets` | Assets, ImageIO, Prefab, Primitives, Picking | done |
| `prism-render` | Renderer, Shader, ShaderGraph (wgpu) | |
| `prism-physics` | Physics, Physics2D | |
| `prism-anim` | Animation, Model (glTF) | |
| `prism-audio` | Audio (miniaudio -> cpal) | |
| `prism-nav` | Navigation | |
| `prism-tilemap` | Tilemap | |
| `prism-ui` | UI, UIDocument, UITK* (UXML/USS), Font | |
| `prism-script` | ManagedRuntime, ScriptBridge, ScriptSystem, ScriptSolution, ScriptTemplates (hostfxr) | |
| `prism-engine` | Engine, TestSession, Bench | |
| `prism-player` | player/ | |
| `prism-editor` | editor/ | |

Order follows the dependency graph: render next, then the gameplay systems, scripting, and finally
the player and the editor. Prefab, Primitives and Picking live in the assets crate (they need the
asset database and meshes). Model import moves to `prism-anim` (models carry animation clips and
add Animators), and Font moves to `prism-ui`.

## How the C++ design maps to Rust

- **Platform.** One winit window replaces the Win32 and SDL3 layers, driven the same pump-per-frame
  way (`Window::pump_messages`). Input keeps Win32 virtual-key codes on every platform, so scripts
  and key bindings see the same numbers. Gamepads go through gilrs, the clipboard through arboard,
  file watching through notify, HTTP through ureq (rustls), and images through the `image` crate.
- **Scene.** The pointer graph becomes an arena owned by `Scene`, and everything is addressed by
  `ObjectId`. A GameObject's Transform lives inside the object, with its world matrix cached in
  `Cell`s; local changes go through `Scene::transform_mut`, whose guard marks the subtree dirty.
  Other components are `Box<dyn Component>`. C++ base classes (`Collider`, `Joint`) become
  families (`Component::family`, `Scene::view_family`). `SceneListener` callbacks get `&Scene`
  and ids instead of references.
- **Saving.** `SceneSerializer::save` takes `&mut Scene` because `describe` is shared between
  reading and writing (the C++ code used `const_cast`). Saved JSON matches the C++ output byte for
  byte; `prism-scene/tests/compat.rs` checks this on scenes written by the C++ editor.

- **Assets.** `AssetDatabase` is a value the engine owns, not a singleton; functions that used it
  take `&mut AssetDatabase`. Prefab bookkeeping (what each asset looked like at the last sync) lives
  inside it. Asset kinds owned by later crates reach it through `SubAssetProvider` (model
  sub-assets "<guid>#...") and the generic importer-settings and file-stamp helpers. Shared assets
  are `Arc<Mesh>` / `Arc<Texture>` / `Arc<Material>`; GPU copies belong to the renderer. The import
  cache (`Library/Imported/<guid>/texture.ptex`, `mesh.pmesh`) keeps the C++ binary layout and
  stamps, so the two engines reuse each other's cache. This was checked against a cache written by
  the C++ editor.
- **Project.** `PackageManager` is caller-owned; `resolve` computes the mounts and the caller hands
  them to `AssetDatabase::set_package_mounts`. Archives are read with the `zip` / `tar` crates.

## Known gaps

- On Linux, native crashes (signals) are left to the default handler. Rust panics are reported, and
  on Windows SEH exceptions are reported with a minidump.
- winit 0.30 does not report pen input separately: pens arrive as touches. The pen state API is
  there, and the C++ pointer bookkeeping is ported and tested.
- `os::tick_count_ms` counts from process start on Linux (the C++ version counted from boot).
- BC1/BC3 compression uses `texpresso` instead of stb_dxt: same formats and mip chain, but the
  encoded blocks are not bit-identical. Images are decoded with the `image` crate instead of
  stb_image.
- Not ported with the asset database yet, because they belong to later crates: model, animation,
  controller, audio-settings, mixer and shader loading, and `CreateScriptAsset` (script templates).
